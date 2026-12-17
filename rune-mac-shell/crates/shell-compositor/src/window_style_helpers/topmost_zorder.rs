//! Topmost Z-order verification (`GW_HWNDPREV` walk) and zero-churn raise helpers.

use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
use windows::Win32::UI::WindowsAndMessaging::{
    GW_HWNDPREV, GWL_EXSTYLE, GetWindow, GetWindowLongPtrW, GetWindowThreadProcessId,
    HWND_BOTTOM, HWND_NOTOPMOST, HWND_TOP, HWND_TOPMOST, IsWindow, IsWindowVisible,
    SET_WINDOW_POS_FLAGS, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER,
    SWP_NOSIZE, SetWindowLongPtrW, SetWindowPos, WS_EX_LAYERED, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
};

use crate::{CompositorError, Result};

use super::{record_set_window_pos, strip_window_transparent_ex_style};

/// Maximum number of `GW_HWNDPREV` hops inspected by [`needs_topmost_raise_with`] before stopping
/// to guard against malformed or cyclic Z-order chains.
pub const MAX_TOPMOST_ZORDER_WALK_STEPS: usize = 512;

static OVERLAY_TOPMOST_DRAG_PAUSED: AtomicBool = AtomicBool::new(false);
static OVERLAY_SCREENSHOT_YIELDED: AtomicBool = AtomicBool::new(false);

#[cfg(test)]
thread_local! {
    static TEST_SCREENSHOT_YIELD_OVERRIDE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
pub(crate) fn set_test_thread_screenshot_yield_override(override_val: Option<bool>) {
    TEST_SCREENSHOT_YIELD_OVERRIDE.with(|slot| slot.set(override_val));
}

/// Returns `flags | SWP_ASYNCWINDOWPOS` whenever `hwnd` or a non-pseudo `insert_after` window
/// belongs to another thread/process so `SetWindowPos` cannot synchronously block on external UI
/// threads (e.g., an initializing screen recorder).
#[inline]
pub(crate) fn with_async_swp_if_cross_thread(
    hwnd: HWND,
    insert_after: Option<HWND>,
    flags: SET_WINDOW_POS_FLAGS,
) -> SET_WINDOW_POS_FLAGS {
    if (flags.0 & SWP_ASYNCWINDOWPOS.0) != 0 {
        return flags;
    }
    let is_real_hwnd = |h: HWND| {
        !h.0.is_null()
            && h != HWND_TOP
            && h != HWND_BOTTOM
            && h != HWND_TOPMOST
            && h != HWND_NOTOPMOST
    };
    // SAFETY: `GetCurrentThreadId` and `GetWindowThreadProcessId` read kernel/TEB thread IDs
    // without sending synchronous messages across threads.
    unsafe {
        let cur_tid = GetCurrentThreadId();
        let hwnd_tid = if hwnd.0.is_null() {
            0
        } else {
            GetWindowThreadProcessId(hwnd, None)
        };
        let after_tid = insert_after
            .filter(|&h| is_real_hwnd(h))
            .map_or(0, |h| GetWindowThreadProcessId(h, None));
        if (hwnd_tid != 0 && hwnd_tid != cur_tid) || (after_tid != 0 && after_tid != cur_tid) {
            flags | SWP_ASYNCWINDOWPOS
        } else {
            flags
        }
    }
}

/// Pauses or resumes global `SetWindowPos(HWND_TOPMOST)` re-assertions on shell overlays while
/// Stage Manager tracks an external window drag (`MOVESIZESTART..MOVESIZEEND`).
#[inline]
pub fn set_shell_overlay_topmost_drag_paused(paused: bool) {
    OVERLAY_TOPMOST_DRAG_PAUSED.store(paused, Ordering::Release);
}

/// Returns `true` while shell overlay Z-order re-assertions are paused during an active window drag.
#[inline]
pub fn is_shell_overlay_topmost_drag_paused() -> bool {
    OVERLAY_TOPMOST_DRAG_PAUSED.load(Ordering::Acquire)
}

/// Marks whether an external fullscreen screenshot overlay is currently active, suppressing
/// `SetWindowPos(HWND_TOPMOST)` raises across all shell overlays so capture drags remain unobstructed.
#[inline]
pub fn set_shell_overlay_screenshot_yielded(yielded: bool) {
    OVERLAY_SCREENSHOT_YIELDED.store(yielded, Ordering::Release);
}

/// Returns `true` while shell overlays are temporarily yielding Z-order below an active
/// screenshot overlay.
#[inline]
pub fn is_shell_overlay_screenshot_yielded() -> bool {
    #[cfg(test)]
    if let Some(val) = TEST_SCREENSHOT_YIELD_OVERRIDE.with(|slot| slot.get()) {
        return val;
    }
    OVERLAY_SCREENSHOT_YIELDED.load(Ordering::Acquire)
}

/// Raw Win32 `WS_EX_TOPMOST` bitmask (`0x0000_0008`), re-exported for mock [`TopmostZOrderOps`]
/// tests in downstream crates without requiring direct Win32 constant imports.
pub const WS_EX_TOPMOST_FLAG: u32 = WS_EX_TOPMOST.0;

/// Injectable Win32 Z-order and window-style operations backing [`needs_topmost_raise`] and
/// [`ensure_shell_overlay_topmost`].
///
/// Using `&self` enables zero-overhead static dispatch with [`Win32TopmostZOrderOps`] in
/// production as well as lock-free mock implementations (`AtomicUsize` / `RwLock`) in unit tests
/// across `shell-compositor` and `shell-app`.
pub trait TopmostZOrderOps {
    /// Returns the current process ID (`GetCurrentProcessId()`).
    fn current_process_id(&self) -> u32;

    /// Returns `true` if `hwnd` is a valid live window (`hwnd != 0 && IsWindow(hwnd)`).
    fn is_window(&self, hwnd: isize) -> bool;

    /// Returns `GWL_EXSTYLE` for `hwnd` (`GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32`).
    fn window_ex_style(&self, hwnd: isize) -> u32;

    /// Returns the owning process ID for `hwnd` (`GetWindowThreadProcessId`), or `0` if unavailable.
    fn window_process_id(&self, hwnd: isize) -> u32;

    /// Returns `true` if `hwnd` carries `WS_VISIBLE` (`IsWindowVisible`).
    fn is_window_visible(&self, hwnd: isize) -> bool;

    /// Returns `true` if `hwnd` is DWM-cloaked (`DWMWA_CLOAKED != 0`), e.g. closed Windows 11
    /// UWP/Shell surfaces (Start Menu, SearchHost, TextInputHost) sitting in elevated ZBID bands.
    ///
    /// Defaults to `false` so simple mocks only need to override when testing cloaked windows.
    fn is_window_cloaked(&self, _hwnd: isize) -> bool {
        false
    }

    /// Returns the next window higher in Z-order (`GetWindow(hwnd, GW_HWNDPREV)`), or `None` when
    /// `hwnd` is already at the top of the Z-order chain.
    fn prev_z_order_window(&self, hwnd: isize) -> Option<isize>;

    /// Strips any stray `WS_EX_TRANSPARENT` bit on non-layered overlays (`MenuBar` / `Spotlight`)
    /// before checking or raising Z-order.
    fn strip_stray_transparent_if_non_layered(&self, _hwnd: isize) {}

    /// Executes `SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE |
    /// SWP_NOACTIVATE | SWP_NOOWNERZORDER)` to re-assert topmost Z-order.
    fn set_window_topmost(&self, hwnd: isize) -> Result<()>;
}

/// Default live Win32 implementation of [`TopmostZOrderOps`].
#[derive(Debug, Default, Clone, Copy)]
pub struct Win32TopmostZOrderOps;

impl TopmostZOrderOps for Win32TopmostZOrderOps {
    #[inline]
    fn current_process_id(&self) -> u32 {
        // SAFETY: `GetCurrentProcessId` is a lock-free read of the current process TEB/PEB.
        unsafe { GetCurrentProcessId() }
    }

    #[inline]
    fn is_window(&self, hwnd: isize) -> bool {
        hwnd != 0 && unsafe { IsWindow(Some(HWND(hwnd as *mut _))).as_bool() }
    }

    #[inline]
    fn window_ex_style(&self, hwnd: isize) -> u32 {
        // SAFETY: Caller validates `hwnd` via `is_window` before reading styles.
        unsafe { GetWindowLongPtrW(HWND(hwnd as *mut _), GWL_EXSTYLE) as u32 }
    }

    #[inline]
    fn window_process_id(&self, hwnd: isize) -> u32 {
        let mut pid: u32 = 0;
        // SAFETY: `GetWindowThreadProcessId` safely reads owning PID into stack `u32`.
        unsafe {
            let _ = GetWindowThreadProcessId(HWND(hwnd as *mut _), Some(&mut pid));
        }
        pid
    }

    #[inline]
    fn is_window_visible(&self, hwnd: isize) -> bool {
        // SAFETY: `IsWindowVisible` is a read-only user32 style query.
        unsafe { IsWindowVisible(HWND(hwnd as *mut _)).as_bool() }
    }

    #[inline]
    fn is_window_cloaked(&self, hwnd: isize) -> bool {
        if hwnd == 0 {
            return false;
        }
        let mut cloaked: u32 = 0;
        // SAFETY: `DwmGetWindowAttribute(DWMWA_CLOAKED)` writes a 4-byte `u32` cloak mask.
        let hr = unsafe {
            DwmGetWindowAttribute(
                HWND(hwnd as *mut _),
                DWMWA_CLOAKED,
                (&raw mut cloaked).cast(),
                size_of::<u32>() as u32,
            )
        };
        hr.is_ok() && cloaked != 0
    }

    #[inline]
    fn prev_z_order_window(&self, hwnd: isize) -> Option<isize> {
        // SAFETY: `GetWindow(..., GW_HWNDPREV)` walks user32's in-memory Z-order sibling link.
        match unsafe { GetWindow(HWND(hwnd as *mut _), GW_HWNDPREV) } {
            Ok(prev) if !prev.0.is_null() => Some(prev.0 as isize),
            _ => None,
        }
    }

    fn strip_stray_transparent_if_non_layered(&self, hwnd: isize) {
        let hwnd_win = HWND(hwnd as *mut _);
        // SAFETY: Caller validated `hwnd` via `is_window`.
        unsafe {
            let ex_style = GetWindowLongPtrW(hwnd_win, GWL_EXSTYLE) as u32;
            if (ex_style & WS_EX_LAYERED.0) == 0 && (ex_style & WS_EX_TRANSPARENT.0) != 0 {
                let cleaned = ex_style & !WS_EX_TRANSPARENT.0;
                SetWindowLongPtrW(hwnd_win, GWL_EXSTYLE, cleaned as isize);
            }
        }
    }

    fn set_window_topmost(&self, hwnd: isize) -> Result<()> {
        let hwnd_win = HWND(hwnd as *mut _);
        let flags = with_async_swp_if_cross_thread(
            hwnd_win,
            Some(HWND_TOPMOST),
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
        );
        record_set_window_pos(hwnd);
        // SAFETY: Caller validated `hwnd` via `is_window`.
        unsafe {
            SetWindowPos(hwnd_win, Some(HWND_TOPMOST), 0, 0, 0, 0, flags).map_err(|e| {
                CompositorError::win32("SetWindowPos(ensure_shell_overlay_topmost)", e.to_string())
            })
        }
    }
}

/// Pure, testable Z-order pre-check determining whether `shell_hwnd` needs a
/// `SetWindowPos(HWND_TOPMOST)` call.
///
/// Returns `false` (`0` DWM/Win32 churn) when:
/// - `shell_hwnd` is null/invalid (`0` or `!IsWindow`), OR
/// - `shell_hwnd` still holds `WS_EX_TOPMOST` AND walking upward via `GW_HWNDPREV` (bounded by
///   [`MAX_TOPMOST_ZORDER_WALK_STEPS`] = 512) encounters **no** visible, uncloaked external
///   non-topmost window above `shell_hwnd`.
///
/// Entries skipped while walking upward (`GW_HWNDPREV`):
/// - Invalid handles (`!IsWindow`, e.g. destroyed concurrently mid-walk);
/// - Same-process windows (`pid == GetCurrentProcessId()`, e.g. our own MenuBar / Dock / Popover /
///   Spotlight / AppsLauncher overlays);
/// - Legitimate external topmost overlays (`(GWL_EXSTYLE & WS_EX_TOPMOST) != 0`);
/// - Invisible windows (`!IsWindowVisible`): never composited by DWM, and Windows 11 keeps hidden
///   IME / system helper windows permanently in elevated ZBID bands above `ZBID_DESKTOP` topmost
///   windows — failing to skip them would falsely trigger `true` on every call;
/// - DWM-cloaked windows (`DWMWA_CLOAKED != 0`): Windows 11 keeps closed UWP/Shell surfaces
///   (Start Menu, SearchHost, TextInputHost) in elevated ZBID bands with `WS_VISIBLE` set and
///   `DWMWA_CLOAKED != 0`; `SetWindowPos(HWND_TOPMOST)` can never place a desktop topmost window
///   above them and they do not render on screen. Note `is_window_cloaked` is only queried for
///   visible non-topmost external windows, so steady-state walks make zero DWM calls.
///
/// Returns `true` when:
/// - `shell_hwnd` is valid but has lost `WS_EX_TOPMOST`, OR
/// - Any visible, uncloaked external non-topmost window sits above `shell_hwnd` in Z-order.
pub fn needs_topmost_raise_with(
    shell_hwnd: isize,
    ops: &(impl TopmostZOrderOps + ?Sized),
) -> bool {
    if shell_hwnd == 0 || !ops.is_window(shell_hwnd) {
        return false;
    }
    let self_ex = ops.window_ex_style(shell_hwnd);
    if (self_ex & WS_EX_TOPMOST.0) == 0 {
        return true;
    }

    let self_pid = ops.current_process_id();
    let mut cur = shell_hwnd;
    for _ in 0..MAX_TOPMOST_ZORDER_WALK_STEPS {
        let Some(prev) = ops.prev_z_order_window(cur) else {
            break;
        };
        if prev == 0 || prev == cur || prev == shell_hwnd {
            break;
        }
        cur = prev;

        if !ops.is_window(prev) {
            continue;
        }
        let prev_pid = ops.window_process_id(prev);
        if prev_pid != 0 && prev_pid == self_pid {
            continue;
        }
        let prev_ex = ops.window_ex_style(prev);
        if (prev_ex & WS_EX_TOPMOST.0) != 0 {
            continue;
        }
        if !ops.is_window_visible(prev) {
            continue;
        }
        if ops.is_window_cloaked(prev) {
            continue;
        }
        return true;
    }

    false
}

/// Lightweight (`< 2 µs` in-memory `GW_HWNDPREV` walk) Z-order pre-check returning `true` only if
/// `shell_hwnd` has lost `WS_EX_TOPMOST` or a visible, uncloaked external non-topmost window has
/// climbed above it in Z-order.
///
/// See [`needs_topmost_raise_with`] for the complete filtering contract.
#[inline]
pub fn needs_topmost_raise(shell_hwnd: isize) -> bool {
    needs_topmost_raise_with(shell_hwnd, &Win32TopmostZOrderOps)
}

/// Testable implementation of [`ensure_shell_overlay_topmost`] backed by [`TopmostZOrderOps`].
///
/// Validates `hwnd`, strips any stray `WS_EX_TRANSPARENT` bit on non-layered overlays, then runs
/// [`needs_topmost_raise_with`]. When `hwnd` is already `WS_EX_TOPMOST` above all visible
/// uncloaked external non-topmost windows, returns `Ok(false)` with **0** `SetWindowPos` calls and
/// **0** DWM visual-tree perturbation.
///
/// Returns `Ok(true)` when `ops.set_window_topmost(hwnd)` was invoked.
pub fn ensure_shell_overlay_topmost_with(
    hwnd: isize,
    ops: &(impl TopmostZOrderOps + ?Sized),
) -> Result<bool> {
    if hwnd == 0 || !ops.is_window(hwnd) {
        return Err(CompositorError::InvalidHwnd(hwnd));
    }
    ops.strip_stray_transparent_if_non_layered(hwnd);
    if !needs_topmost_raise_with(hwnd, ops) {
        return Ok(false);
    }
    ops.set_window_topmost(hwnd)?;
    Ok(true)
}

/// Re-asserts `HWND_TOPMOST` on a visible shell overlay (`MenuBar`, `Dock`, or HUD) without moving,
/// resizing, or stealing keyboard focus (`SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE |
/// SWP_NOOWNERZORDER`).
///
/// Guarded by [`needs_topmost_raise`]: when `hwnd` already carries `WS_EX_TOPMOST` and no visible
/// uncloaked external normal window sits above it, returns `Ok(())` immediately with **0**
/// `SetWindowPos` calls (eliminating redundant DWM visual-tree churn during focus/minimize/restore
/// bursts).
///
/// For non-layered overlays (`MenuBar` / `Spotlight`), still strips any stray `WS_EX_TRANSPARENT`
/// bit so visible MenuBars can never click-through.
pub fn ensure_shell_overlay_topmost(hwnd: isize) -> Result<()> {
    if is_shell_overlay_topmost_drag_paused() || is_shell_overlay_screenshot_yielded() {
        return Ok(());
    }
    let _ = ensure_shell_overlay_topmost_with(hwnd, &Win32TopmostZOrderOps)?;
    Ok(())
}

/// Enforces that a visible primary or secondary `MenuBar` `HWND` carries zero `WS_EX_TRANSPARENT`
/// and sits firmly at `HWND_TOPMOST` without moving, resizing, or activating (skipping
/// `SetWindowPos(HWND_TOPMOST)` whenever [`needs_topmost_raise`] is `false` or drag-freeze is active).
pub fn ensure_menubar_overlay_topmost_interactive(hwnd: isize) -> Result<()> {
    if is_shell_overlay_topmost_drag_paused() || is_shell_overlay_screenshot_yielded() {
        return Ok(());
    }
    let _ = strip_window_transparent_ex_style(hwnd)?;
    ensure_shell_overlay_topmost(hwnd)
}

/// Demotes a shell overlay `HWND` out of the `HWND_TOPMOST` band (and optionally directly beneath
/// `non_topmost_target_hwnd` when a screenshot tool uses a borderless non-topmost fullscreen mask),
/// falling back to `HWND_BOTTOM` if Win32 rejects placement relative to an elevated process window.
pub fn yield_shell_overlay_below_screenshot(
    hwnd: isize,
    non_topmost_target_hwnd: Option<isize>,
) -> Result<()> {
    if hwnd == 0 {
        return Ok(());
    }
    let hwnd_win = HWND(hwnd as *mut _);
    // SAFETY: Validate handle before mutating Z-order.
    if unsafe { !IsWindow(Some(hwnd_win)).as_bool() } {
        return Ok(());
    }
    if non_topmost_target_hwnd.is_none() {
        // SAFETY: `hwnd_win` passed `IsWindow`; skip redundant `HWND_NOTOPMOST` transitions.
        let ex_style = unsafe { GetWindowLongPtrW(hwnd_win, GWL_EXSTYLE) } as u32;
        if (ex_style & WS_EX_TOPMOST.0) == 0 {
            return Ok(());
        }
    }
    let base_flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER;
    let notopmost_flags = with_async_swp_if_cross_thread(hwnd_win, Some(HWND_NOTOPMOST), base_flags);
    record_set_window_pos(hwnd);
    // SAFETY: `hwnd_win` is a validated live window; `HWND_NOTOPMOST` strips topmost band cleanly
    // (async when called off the UI thread so cross-thread `SetWindowPos` never blocks).
    unsafe {
        SetWindowPos(hwnd_win, Some(HWND_NOTOPMOST), 0, 0, 0, 0, notopmost_flags).map_err(|e| {
            CompositorError::win32(
                "SetWindowPos(yield_shell_overlay_below_screenshot:notopmost)",
                e.to_string(),
            )
        })?;
    }
    if let Some(target) = non_topmost_target_hwnd
        && target != 0
        && target != hwnd
    {
        let target_win = HWND(target as *mut _);
        // SAFETY: Target window liveness verified via `IsWindow`. Force `SWP_ASYNCWINDOWPOS` when
        // placing beneath an external recorder/screenshot window so its UI thread can never stall ours.
        if unsafe { IsWindow(Some(target_win)).as_bool() } {
            let async_flags = base_flags | SWP_ASYNCWINDOWPOS;
            record_set_window_pos(hwnd);
            let inserted = unsafe { SetWindowPos(hwnd_win, Some(target_win), 0, 0, 0, 0, async_flags) };
            if inserted.is_err() {
                record_set_window_pos(hwnd);
                unsafe {
                    let _ = SetWindowPos(hwnd_win, Some(HWND_BOTTOM), 0, 0, 0, 0, async_flags);
                }
            }
        }
    }
    Ok(())
}

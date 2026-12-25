//! Native Windows 11 DWM Live Preview (`DwmpActivateLivePreview`, `dwmapi.dll` ordinal `#113`)
//! session state machine, non-activating hover-wake for minimized windows, silent re-minimize on
//! leave, and fail-safe restoration hook for Dock `WindowFan` card hover Aero Peek.

use std::ffi::c_void;
use std::mem::size_of;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicIsize, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HMODULE, HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute};
use windows::Win32::System::LibraryLoader::{
    GetModuleHandleW, GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowPlacement, HWND_BOTTOM, IsHungAppWindow, IsIconic, IsWindow, PostMessageW, SC_RESTORE,
    SW_RESTORE, SW_SHOWMINNOACTIVE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SetWindowPos, ShowWindowAsync, WINDOWPLACEMENT, WM_SYSCOMMAND, WPF_RESTORETOMAXIMIZED,
};
use windows_core::{PCSTR, w};

/// Export ordinal for `DwmpActivateLivePreview` inside `dwmapi.dll`.
pub const DWM_LIVE_PREVIEW_ORDINAL: usize = 113;

/// `peekType = 3` (`WINDOW`): native taskbar thumbnail window live preview mode.
///
/// Fades out non-excluded desktop windows while keeping `hwnd_peek` (when non-minimized) and
/// `DWMWA_EXCLUDED_FROM_PEEK` shell chrome crisp on screen, cross-fading smoothly when switching
/// directly between candidate `HWND`s.
pub const DWM_LIVE_PREVIEW_PEEK_TYPE_WINDOW: u32 = 3;

const SILENT_REMINIMIZE_SUPPRESS_MS: u64 = 1200;
const PEEK_SETTLE_TIMEOUT: Duration = Duration::from_millis(160);
const PEEK_SETTLE_POLL: Duration = Duration::from_millis(4);

/// Verified 5-parameter x64 ABI for `DwmpActivateLivePreview` on Windows 8.1 / 10 / 11:
/// `(f_activate, hwnd_peek, hwnd_topmost, peek_type, prc_clip_or_null) -> HRESULT`.
///
/// Note: The 5th parameter is an optional per-HWND clip `RECT*` pointer dereferenced by `dwmapi.dll`
/// when non-null; it MUST always be passed as `0` (`NULL`).
type DwmpActivateLivePreviewFn = unsafe extern "system" fn(
    f_activate: i32,
    hwnd_peek: isize,
    hwnd_topmost: isize,
    peek_type: u32,
    prc_clip_or_null: usize,
) -> i32;

/// Process-wide latch recording the currently peeked `HWND` (`0` when inactive) so emergency
/// teardown (`ExplorerGuard` panic / Ctrl+C / Drop / Escape hotkey) can deactivate DWM Live Preview
/// lock-free without allocating or taking mutexes.
static ACTIVE_LIVE_PEEK_HWND: AtomicIsize = AtomicIsize::new(0);
static ACTIVE_TEMPORARY_WAKE_HWND: AtomicIsize = AtomicIsize::new(0);
static RECENT_SILENT_REMINIMIZE_HWND: AtomicIsize = AtomicIsize::new(0);
static RECENT_SILENT_REMINIMIZE_UNTIL_MS: AtomicU64 = AtomicU64::new(0);
static PEEK_WAKE_EPOCH: AtomicU64 = AtomicU64::new(0);

#[inline]
fn now_tick_ms() -> u64 {
    unsafe { GetTickCount64() }
}

/// Returns `true` while `hwnd` is temporarily woken for `WindowFan` hover-peek or inside the
/// silent re-minimize suppression window (`1200 ms`), so `GenieMinimizeHook` and `StageManager`
/// never capture mid-transition frames or hijack the window.
#[inline]
pub fn is_temporary_peek_wake_or_reminimizing(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    if ACTIVE_TEMPORARY_WAKE_HWND.load(Ordering::Acquire) == hwnd {
        return true;
    }
    RECENT_SILENT_REMINIMIZE_HWND.load(Ordering::Acquire) == hwnd
        && now_tick_ms() <= RECENT_SILENT_REMINIMIZE_UNTIL_MS.load(Ordering::Acquire)
}

fn set_dwm_transitions_disabled(hwnd: HWND, disabled: bool) {
    let val = u32::from(disabled);
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&val as *const u32).cast(),
            size_of::<u32>() as u32,
        );
    }
}

fn resolve_dwmp_activate_live_preview() -> Option<DwmpActivateLivePreviewFn> {
    static ENTRY: OnceLock<Option<DwmpActivateLivePreviewFn>> = OnceLock::new();
    *ENTRY.get_or_init(|| unsafe {
        let hmod: HMODULE = match GetModuleHandleW(w!("dwmapi.dll")) {
            Ok(h) if !h.is_invalid() && !h.0.is_null() => h,
            _ => LoadLibraryExW(w!("dwmapi.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?,
        };
        let proc = GetProcAddress(hmod, PCSTR(DWM_LIVE_PREVIEW_ORDINAL as *const u8))?;
        // SAFETY: Ordinal `#113` in `dwmapi.dll` is `DwmpActivateLivePreview` with the verified
        // 5-argument `extern "system"` x64 signature above.
        Some(std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            DwmpActivateLivePreviewFn,
        >(proc))
    })
}

/// Pluggable backend for [`LivePeekSession`] enabling 100% deterministic unit & integration tests
/// without invoking live DWM composition changes during `cargo gc test`.
pub trait LivePeekOps {
    /// Returns `true` when `hwnd` still refers to a live Win32 window.
    fn is_live_window(&self, hwnd: isize) -> bool;

    /// Returns `true` when `hwnd` is currently minimized (or silently re-minimizing after peek).
    fn is_window_minimized(&self, hwnd: isize) -> bool;

    /// Requests DWM to activate (or seamlessly retarget) Window Live Preview onto `target_hwnd`,
    /// keeping `topmost_hwnd` and `DWMWA_EXCLUDED_FROM_PEEK` windows visible.
    fn activate_window_peek(&self, target_hwnd: isize, topmost_hwnd: isize) -> bool;

    /// Requests DWM to exit Live Preview and restore standard desktop window visibility.
    fn deactivate_peek(&self) -> bool;

    /// Temporarily wakes a minimized window without stealing focus or playing animations so both
    /// DWM Aero Peek and live WGC thumbnails reflect live activity.
    fn wake_minimized_for_peek(&self, hwnd: isize, topmost_hwnd: isize) -> bool;

    /// Silently re-minimizes a previously peek-woken window without animations or Genie triggers.
    fn reminimize_after_peek(&self, hwnd: isize);

    /// Claims ownership of a peek-woken window on card click so it stays restored in place.
    fn commit_woken_for_restore(&self, hwnd: isize);
}

/// Production Win32 / DWM implementation of [`LivePeekOps`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Win32LivePeekOps;

impl LivePeekOps for Win32LivePeekOps {
    #[inline]
    fn is_live_window(&self, hwnd: isize) -> bool {
        hwnd != 0 && unsafe { IsWindow(Some(HWND(hwnd as *mut c_void))).as_bool() }
    }

    #[inline]
    fn is_window_minimized(&self, hwnd: isize) -> bool {
        if crate::controls::is_window_minimized(hwnd) {
            return true;
        }
        RECENT_SILENT_REMINIMIZE_HWND.load(Ordering::Acquire) == hwnd
            && now_tick_ms() <= RECENT_SILENT_REMINIMIZE_UNTIL_MS.load(Ordering::Acquire)
    }

    #[inline]
    fn activate_window_peek(&self, target_hwnd: isize, topmost_hwnd: isize) -> bool {
        activate_live_window_peek(target_hwnd, topmost_hwnd)
    }

    #[inline]
    fn deactivate_peek(&self) -> bool {
        deactivate_live_window_peek()
    }

    fn wake_minimized_for_peek(&self, hwnd: isize, topmost_hwnd: isize) -> bool {
        let h = HWND(hwnd as *mut c_void);
        if hwnd == 0
            || !unsafe { IsWindow(Some(h)).as_bool() }
            || unsafe { IsHungAppWindow(h).as_bool() }
        {
            return false;
        }
        let epoch = PEEK_WAKE_EPOCH.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        let _ = RECENT_SILENT_REMINIMIZE_HWND.compare_exchange(
            hwnd,
            0,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
        ACTIVE_TEMPORARY_WAKE_HWND.store(hwnd, Ordering::Release);
        set_dwm_transitions_disabled(h, true);
        let min_sup = crate::genie_guards::MinAnimateSuppressor::acquire();

        let mut wp = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        let restore_to_max = unsafe { GetWindowPlacement(h, &mut wp) }.is_ok()
            && (wp.flags.0 & WPF_RESTORETOMAXIMIZED.0) != 0;

        if crate::is_window_uipi_elevated(hwnd) {
            let _ = unsafe {
                PostMessageW(
                    Some(h),
                    WM_SYSCOMMAND,
                    WPARAM(SC_RESTORE as usize),
                    LPARAM(0),
                )
            };
        } else if restore_to_max {
            let _ = unsafe { ShowWindowAsync(h, SW_RESTORE) };
        } else {
            let _ = unsafe { ShowWindowAsync(h, SW_SHOWNOACTIVATE) };
        }

        let _ = std::thread::Builder::new()
            .name("rune-peek-wake".into())
            .spawn(move || {
                let _min_sup = min_sup;
                let target = HWND(hwnd as *mut c_void);
                let deadline = Instant::now() + PEEK_SETTLE_TIMEOUT;
                while Instant::now() < deadline {
                    if PEEK_WAKE_EPOCH.load(Ordering::Acquire) != epoch
                        || !unsafe { IsWindow(Some(target)).as_bool() }
                    {
                        return;
                    }
                    if !unsafe { IsIconic(target).as_bool() } {
                        break;
                    }
                    std::thread::sleep(PEEK_SETTLE_POLL);
                }
                if PEEK_WAKE_EPOCH.load(Ordering::Acquire) != epoch
                    || !unsafe { IsWindow(Some(target)).as_bool() }
                    || unsafe { IsIconic(target).as_bool() }
                {
                    return;
                }
                if !restore_to_max {
                    unsafe {
                        let _ = SetWindowPos(
                            target,
                            Some(HWND_BOTTOM),
                            0,
                            0,
                            0,
                            0,
                            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                        );
                    }
                }
                if ACTIVE_LIVE_PEEK_HWND.load(Ordering::Acquire) == hwnd {
                    let _ = activate_live_window_peek(hwnd, topmost_hwnd);
                }
            });
        true
    }

    fn reminimize_after_peek(&self, hwnd: isize) {
        if hwnd == 0 {
            return;
        }
        let epoch = PEEK_WAKE_EPOCH.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        RECENT_SILENT_REMINIMIZE_HWND.store(hwnd, Ordering::Release);
        RECENT_SILENT_REMINIMIZE_UNTIL_MS.store(
            now_tick_ms().saturating_add(SILENT_REMINIMIZE_SUPPRESS_MS),
            Ordering::Release,
        );
        let _ = ACTIVE_TEMPORARY_WAKE_HWND.compare_exchange(
            hwnd,
            0,
            Ordering::AcqRel,
            Ordering::Acquire,
        );

        let h = HWND(hwnd as *mut c_void);
        if !unsafe { IsWindow(Some(h)).as_bool() } {
            return;
        }
        set_dwm_transitions_disabled(h, true);
        let min_sup = crate::genie_guards::MinAnimateSuppressor::acquire();
        if !unsafe { IsIconic(h).as_bool() } {
            if crate::is_window_uipi_elevated(hwnd) {
                let _ = crate::controls::minimize_window(hwnd);
            } else {
                let _ = unsafe { ShowWindowAsync(h, SW_SHOWMINNOACTIVE) };
            }
        }
        let _ = std::thread::Builder::new()
            .name("rune-peek-remin".into())
            .spawn(move || {
                let _min_sup = min_sup;
                let target = HWND(hwnd as *mut c_void);
                let deadline = Instant::now() + PEEK_SETTLE_TIMEOUT;
                while Instant::now() < deadline {
                    if PEEK_WAKE_EPOCH.load(Ordering::Acquire) != epoch
                        || !unsafe { IsWindow(Some(target)).as_bool() }
                    {
                        return;
                    }
                    if unsafe { IsIconic(target).as_bool() } {
                        break;
                    }
                    std::thread::sleep(PEEK_SETTLE_POLL);
                }
                if PEEK_WAKE_EPOCH.load(Ordering::Acquire) == epoch
                    && unsafe { IsWindow(Some(target)).as_bool() }
                {
                    set_dwm_transitions_disabled(target, false);
                }
            });
    }

    fn commit_woken_for_restore(&self, hwnd: isize) {
        PEEK_WAKE_EPOCH.fetch_add(1, Ordering::AcqRel);
        let _ = ACTIVE_TEMPORARY_WAKE_HWND.compare_exchange(
            hwnd,
            0,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
        let _ = RECENT_SILENT_REMINIMIZE_HWND.compare_exchange(
            hwnd,
            0,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
        let h = HWND(hwnd as *mut c_void);
        if hwnd != 0 && unsafe { IsWindow(Some(h)).as_bool() } {
            set_dwm_transitions_disabled(h, false);
        }
    }
}

/// State transition outcome produced by [`LivePeekSession`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LivePeekTransition {
    /// Desired target matches current session state (no DWM IPC issued).
    Unchanged,
    /// Activated or seamlessly cross-faded DWM Live Preview onto `hwnd`.
    Activated(isize),
    /// Deactivated DWM Live Preview and restored normal desktop visibility.
    Deactivated,
}

/// Stateful deduplicating controller driving DWM Window Live Preview during `WindowFan` hover:
///
/// - Suppresses redundant `DwmpActivateLivePreview` IPC calls while pointer motion stays on the
///   same card.
/// - Switches directly from Card A (`Some(a)`) to Card B (`Some(b)`) via a single `activate` call
///   (zero intermediate `deactivate`), preserving native DWM cross-fade transitions.
/// - Temporarily wakes minimized windows on hover, silently re-minimizes them on switch/leave,
///   and commits woken windows in place on card click.
/// - Automatically deactivates when `target_hwnd` becomes `None` or fails `is_live_window`.
#[derive(Debug, Default)]
pub struct LivePeekSession {
    active_hwnd: Option<isize>,
    woken_minimized_hwnd: Option<isize>,
}

impl LivePeekSession {
    /// Creates an idle [`LivePeekSession`].
    #[inline]
    pub const fn new() -> Self {
        Self {
            active_hwnd: None,
            woken_minimized_hwnd: None,
        }
    }

    /// Returns the currently peeked `HWND`, if active.
    #[inline]
    pub const fn active_hwnd(&self) -> Option<isize> {
        self.active_hwnd
    }

    /// Returns the minimized `HWND` currently woken for live hover-peek, if any.
    #[inline]
    pub const fn woken_minimized_hwnd(&self) -> Option<isize> {
        self.woken_minimized_hwnd
    }

    /// Resets in-memory session state without issuing Win32 calls (used in headless mode).
    #[inline]
    pub fn reset_local(&mut self) {
        self.active_hwnd = None;
        self.woken_minimized_hwnd = None;
    }

    /// Headless equivalent of [`Self::commit_woken_target`].
    #[inline]
    pub fn commit_woken_local(&mut self, hwnd: isize) -> bool {
        let committed = self.woken_minimized_hwnd == Some(hwnd);
        self.woken_minimized_hwnd = None;
        self.active_hwnd = None;
        committed
    }

    /// Synchronizes live DWM Aero Peek to `target_hwnd` using [`Win32LivePeekOps`].
    pub fn sync_target(
        &mut self,
        target_hwnd: Option<isize>,
        topmost_hwnd: isize,
    ) -> LivePeekTransition {
        self.sync_target_with(target_hwnd, topmost_hwnd, &Win32LivePeekOps)
    }

    /// Deactivates any active DWM Aero Peek session using [`Win32LivePeekOps`].
    pub fn clear(&mut self) -> LivePeekTransition {
        self.sync_target_with(None, 0, &Win32LivePeekOps)
    }

    /// Claims a peek-woken minimized window on card click using [`Win32LivePeekOps`], exiting
    /// Aero Peek without re-minimizing `hwnd`.
    pub fn commit_woken_target(&mut self, hwnd: isize) -> bool {
        self.commit_woken_target_with(hwnd, &Win32LivePeekOps)
    }

    /// Testable backend-injected transition driver for [`Self::commit_woken_target`].
    pub fn commit_woken_target_with(&mut self, hwnd: isize, ops: &dyn LivePeekOps) -> bool {
        let mut committed = false;
        if let Some(woken) = self.woken_minimized_hwnd.take() {
            if woken == hwnd {
                ops.commit_woken_for_restore(hwnd);
                committed = true;
            } else {
                ops.reminimize_after_peek(woken);
            }
        }
        if self.active_hwnd.take().is_some() {
            let _ = ops.deactivate_peek();
        }
        committed
    }

    /// Testable backend-injected transition driver for [`Self::sync_target`].
    pub fn sync_target_with(
        &mut self,
        target_hwnd: Option<isize>,
        topmost_hwnd: isize,
        ops: &dyn LivePeekOps,
    ) -> LivePeekTransition {
        let valid_target = target_hwnd.filter(|&h| h != 0 && ops.is_live_window(h));
        match valid_target {
            Some(next_hwnd) => {
                if self.active_hwnd == Some(next_hwnd) {
                    return LivePeekTransition::Unchanged;
                }
                let need_wake = self.woken_minimized_hwnd != Some(next_hwnd)
                    && ops.is_window_minimized(next_hwnd);
                if ops.activate_window_peek(next_hwnd, topmost_hwnd) {
                    self.active_hwnd = Some(next_hwnd);
                    if let Some(prev_woken) = self.woken_minimized_hwnd.take() {
                        if prev_woken == next_hwnd {
                            self.woken_minimized_hwnd = Some(prev_woken);
                        } else {
                            ops.reminimize_after_peek(prev_woken);
                        }
                    }
                    if need_wake && ops.wake_minimized_for_peek(next_hwnd, topmost_hwnd) {
                        self.woken_minimized_hwnd = Some(next_hwnd);
                    }
                    LivePeekTransition::Activated(next_hwnd)
                } else {
                    if let Some(prev_woken) = self.woken_minimized_hwnd.take() {
                        ops.reminimize_after_peek(prev_woken);
                    }
                    if self.active_hwnd.take().is_some() {
                        let _ = ops.deactivate_peek();
                        LivePeekTransition::Deactivated
                    } else {
                        LivePeekTransition::Unchanged
                    }
                }
            }
            None => {
                if let Some(prev_woken) = self.woken_minimized_hwnd.take() {
                    ops.reminimize_after_peek(prev_woken);
                }
                if self.active_hwnd.take().is_some() {
                    let _ = ops.deactivate_peek();
                    LivePeekTransition::Deactivated
                } else {
                    LivePeekTransition::Unchanged
                }
            }
        }
    }
}

/// Returns the process-wide currently active DWM Live Preview `HWND` (`0` when inactive).
#[inline]
pub fn active_live_peek_hwnd() -> isize {
    ACTIVE_LIVE_PEEK_HWND.load(Ordering::Acquire)
}

/// Activates (or retargets) native DWM Window Live Preview onto `target_hwnd` (`peekType = 3`),
/// passing `topmost_hwnd` (when valid) so the calling overlay stays above the peek layer.
pub fn activate_live_window_peek(target_hwnd: isize, topmost_hwnd: isize) -> bool {
    if target_hwnd == 0
        || !unsafe { IsWindow(Some(HWND(target_hwnd as *mut c_void))).as_bool() }
    {
        return false;
    }
    let Some(dwmp_activate) = resolve_dwmp_activate_live_preview() else {
        return false;
    };
    let valid_topmost = if topmost_hwnd != 0
        && unsafe { IsWindow(Some(HWND(topmost_hwnd as *mut c_void))).as_bool() }
    {
        topmost_hwnd
    } else {
        0
    };
    ACTIVE_LIVE_PEEK_HWND.store(target_hwnd, Ordering::Release);
    // SAFETY: `target_hwnd` and `valid_topmost` were validated via `IsWindow`, and the 5th optional
    // clip-rect pointer argument is explicitly `0` (`NULL`).
    let hr = unsafe {
        dwmp_activate(
            1,
            target_hwnd,
            valid_topmost,
            DWM_LIVE_PREVIEW_PEEK_TYPE_WINDOW,
            0,
        )
    };
    if hr >= 0 {
        true
    } else {
        let _ = ACTIVE_LIVE_PEEK_HWND.compare_exchange(
            target_hwnd,
            0,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
        false
    }
}

/// Deactivates native DWM Window Live Preview and restores standard desktop window visibility.
pub fn deactivate_live_window_peek() -> bool {
    ACTIVE_LIVE_PEEK_HWND.store(0, Ordering::Release);
    let Some(dwmp_activate) = resolve_dwmp_activate_live_preview() else {
        return false;
    };
    // SAFETY: Passing `(0, 0, 0, 3, 0)` cleanly exits DWM Live Preview mode.
    let hr = unsafe { dwmp_activate(0, 0, 0, DWM_LIVE_PREVIEW_PEEK_TYPE_WINDOW, 0) };
    hr >= 0
}

/// Lock-free emergency restoration hook safe for panic handlers, Ctrl+C console handlers, `Drop`,
/// and `Ctrl + Alt + Shift + Q` escape teardown: calls `DwmpActivateLivePreview(0, ...)` strictly
/// when a live peek session was active in this process, and clears `DWMWA_TRANSITIONS_FORCEDISABLED`
/// on any temporarily woken window.
pub fn emergency_deactivate_live_peek() {
    if ACTIVE_LIVE_PEEK_HWND.swap(0, Ordering::AcqRel) != 0
        && let Some(dwmp_activate) = resolve_dwmp_activate_live_preview()
    {
        // SAFETY: Lock-free DWM Live Preview teardown with all pointer arguments nulled (`0`).
        unsafe {
            let _ = dwmp_activate(0, 0, 0, DWM_LIVE_PREVIEW_PEEK_TYPE_WINDOW, 0);
        }
    }
    let woken = ACTIVE_TEMPORARY_WAKE_HWND.swap(0, Ordering::AcqRel);
    if woken != 0 {
        PEEK_WAKE_EPOCH.fetch_add(1, Ordering::AcqRel);
        let h = HWND(woken as *mut c_void);
        if unsafe { IsWindow(Some(h)).as_bool() } {
            set_dwm_transitions_disabled(h, false);
        }
    }
}

#[cfg(test)]
mod tests;

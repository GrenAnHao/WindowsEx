//! Win32 overlay window styling, Z-order, positioning, and per-window DPI helpers.
//!
//! Designed to be called inside Rune's `WindowSpec::on_created` callback with the raw `HWND`
//! extracted from `handle.with_raw_handle(...)`.

use std::mem::size_of;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicIsize, AtomicU64, Ordering};

use windows::Win32::Foundation::{COLORREF, HWND};
use windows_version::OsVersion;
use windows::Win32::Graphics::Dwm::{
    DWM_WINDOW_CORNER_PREFERENCE, DWMWA_EXCLUDED_FROM_PEEK, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_DONOTROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::ValidateRect;
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GWL_STYLE, GetWindowLongPtrW, HWND_NOTOPMOST, HWND_TOPMOST, IsWindow, LWA_ALPHA,
    RegisterWindowMessageW, SW_HIDE, SWP_FRAMECHANGED, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOOWNERZORDER, SWP_NOSENDCHANGING, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW,
    SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos, ShowWindow, WS_BORDER, WS_CAPTION,
    WS_DLGFRAME, WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU,
    WS_THICKFRAME, WS_VISIBLE,
};
use windows_core::w;

use crate::backdrop::{BackdropRegion, HostBackdropController};
use crate::hit_test::{RectPx, RepositionGuard};
use crate::{CompositorError, Result};

#[path = "window_style_helpers/dpi_sync.rs"]
mod dpi_sync;
#[path = "window_style_helpers/topmost_zorder.rs"]
mod topmost_zorder;

pub use dpi_sync::{
    get_hwnd_dpi_scale, notify_window_geometry_sync, notify_window_geometry_sync_at,
    should_reconcile_post_dpi_rect, sync_window_dpi_scale,
};
pub use topmost_zorder::{
    MAX_TOPMOST_ZORDER_WALK_STEPS, TopmostZOrderOps, WS_EX_TOPMOST_FLAG, Win32TopmostZOrderOps,
    ensure_menubar_overlay_topmost_interactive, ensure_shell_overlay_topmost,
    ensure_shell_overlay_topmost_with, is_shell_overlay_screenshot_yielded,
    is_shell_overlay_topmost_drag_paused, needs_topmost_raise, needs_topmost_raise_with,
    set_shell_overlay_screenshot_yielded, set_shell_overlay_topmost_drag_paused,
    yield_shell_overlay_below_screenshot,
};
pub(crate) use topmost_zorder::with_async_swp_if_cross_thread;

/// Maximum physical window extent (width or height in pixels) permitted by
/// [`reposition_window_px_atomic`] and [`notify_window_geometry_sync`] (matches D3D11/DX12 max
/// 2D texture dimension `16384`).
pub const MAX_SAFE_WINDOW_EXTENT_PX: i32 = 16_384;

/// Minimum Windows build number for Windows 11 21H2 (`22000`), which introduced Win11-exclusive
/// DWM attributes such as `DWMWA_WINDOW_CORNER_PREFERENCE` and `DWMWA_USE_HOSTBACKDROPBRUSH`.
pub const WIN11_BUILD_MIN: u32 = 22_000;

/// Minimum Windows build number for Windows 11 22H2 (`22621`), which introduced
/// `DWMWA_SYSTEMBACKDROP_TYPE`.
pub const WIN11_22H2_BUILD_MIN: u32 = 22_621;

/// Process-wide registered window message allowing cross-thread `Drop` of a `Send` subclass guard
/// to detach `comctl32::RemoveWindowSubclass` safely on the HWND's owning UI thread.
pub(crate) fn subclass_detach_msg() -> u32 {
    static MSG: OnceLock<u32> = OnceLock::new();
    *MSG.get_or_init(|| unsafe {
        RegisterWindowMessageW(w!("RuneMacShell.Compositor.DetachSubclass.v1"))
    })
}

/// Pure predicate checking whether `version` represents Windows 11 or newer (`build >= 22000`).
#[inline]
pub const fn is_os_version_win11_or_newer(version: OsVersion) -> bool {
    version.major > 10 || (version.major == 10 && version.build >= WIN11_BUILD_MIN)
}

/// Pure predicate checking whether `version` represents Windows 11 22H2 or newer
/// (`build >= 22621`).
#[inline]
pub const fn is_os_version_win11_22h2_or_newer(version: OsVersion) -> bool {
    version.major > 10 || (version.major == 10 && version.build >= WIN11_22H2_BUILD_MIN)
}

/// Returns the cached current Windows [`OsVersion`] queried via `windows_version::OsVersion::current()`.
#[inline]
pub fn current_os_version() -> OsVersion {
    static OS_VERSION: OnceLock<OsVersion> = OnceLock::new();
    *OS_VERSION.get_or_init(OsVersion::current)
}

/// Returns `true` on Windows 11 or newer (`build >= 22000`), where Win11-exclusive DWM attributes
/// (`DWMWA_WINDOW_CORNER_PREFERENCE`, `DWMWA_USE_HOSTBACKDROPBRUSH`) are supported.
#[inline]
pub fn is_win11_or_newer() -> bool {
    is_os_version_win11_or_newer(current_os_version())
}

/// Returns `true` on Windows 11 22H2 or newer (`build >= 22621`), where
/// `DWMWA_SYSTEMBACKDROP_TYPE` is supported.
#[inline]
pub fn is_win11_22h2_or_newer() -> bool {
    is_os_version_win11_22h2_or_newer(current_os_version())
}

/// Tracked Dock `HWND` used by `SetWindowPos` telemetry to assert `0` calls during Dock hover/slide.
static TRACKED_DOCK_HWND: AtomicIsize = AtomicIsize::new(0);
static DOCK_SET_WINDOW_POS_COUNT: AtomicU64 = AtomicU64::new(0);
static TOTAL_SET_WINDOW_POS_COUNT: AtomicU64 = AtomicU64::new(0);

/// Registers the live Dock `HWND` whose `SetWindowPos` calls are counted by
/// [`dock_set_window_pos_count`]. Passing `0` clears tracking.
#[inline]
pub fn register_tracked_dock_hwnd(hwnd: isize) {
    TRACKED_DOCK_HWND.store(hwnd, Ordering::Release);
}

/// Returns the cumulative number of `SetWindowPos` calls routed through `shell-compositor` for the
/// currently tracked Dock `HWND`.
#[inline]
pub fn dock_set_window_pos_count() -> u64 {
    DOCK_SET_WINDOW_POS_COUNT.load(Ordering::Acquire)
}

/// Resets [`dock_set_window_pos_count`] to `0` (useful for deterministic hover-sweep assertions).
#[inline]
pub fn reset_dock_set_window_pos_count() {
    DOCK_SET_WINDOW_POS_COUNT.store(0, Ordering::Release);
}

/// Returns the cumulative number of `SetWindowPos` calls routed through `shell-compositor` across
/// all windows.
#[inline]
pub fn total_set_window_pos_count() -> u64 {
    TOTAL_SET_WINDOW_POS_COUNT.load(Ordering::Acquire)
}

#[inline]
pub(crate) fn record_set_window_pos(hwnd: isize) {
    TOTAL_SET_WINDOW_POS_COUNT.fetch_add(1, Ordering::Relaxed);
    if hwnd != 0 && hwnd == TRACKED_DOCK_HWND.load(Ordering::Acquire) {
        DOCK_SET_WINDOW_POS_COUNT.fetch_add(1, Ordering::Release);
    }
}

/// Configures a Rune shell overlay window (Dock) for borderless, non-activating, always-on-top
/// composition with zero DWM window chrome/shadow artifacts:
///
/// - Enforces `WS_POPUP | WS_VISIBLE` (stripping titlebar/border frame bits).
/// - Enforces `WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED` (stripping
///   `WS_EX_APPWINDOW` so the shell window never appears in Alt+Tab or the Windows taskbar).
///   `WS_EX_LAYERED` is retained because `WS_EX_TRANSPARENT` cross-process click-through across
///   the Dock's transparent air regions requires a layered window on Win32.
/// - Applies `SetWindowPos(..., HWND_TOPMOST, ..., SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE |
///   SWP_FRAMECHANGED | SWP_NOOWNERZORDER)`.
/// - Sets `DWMWA_WINDOW_CORNER_PREFERENCE = DWMWCP_DONOTROUND` so Windows 11 DWM never adds a
///   rectangular drop shadow or outer rounded border around the full-width transparent canvas.
pub fn configure_shell_overlay_window(hwnd: isize) -> Result<()> {
    apply_overlay_styles(
        hwnd,
        true,
        true,
        true,
        false,
        true,
        "SetWindowPos(configure_shell_overlay_window)",
    )
}

/// Configures the MenuBar shell overlay window for pure DirectComposition + `HostBackdrop`
/// composition without `WS_EX_LAYERED`:
///
/// - Enforces `WS_POPUP | WS_VISIBLE` (stripping titlebar/border frame bits).
/// - Enforces `WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE` while explicitly stripping
///   `WS_EX_APPWINDOW`, `WS_EX_TRANSPARENT`, and `WS_EX_LAYERED` (and skipping
///   `SetLayeredWindowAttributes`) to avoid DWM `WS_EX_NOREDIRECTIONBITMAP` + `HostBackdrop`
///   dual-slot composition corruption. MenuBar never uses `WS_EX_TRANSPARENT` click-through.
/// - Applies `SetWindowPos(..., HWND_TOPMOST, ..., SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE |
///   SWP_FRAMECHANGED | SWP_NOOWNERZORDER)` and `DWMWCP_DONOTROUND`.
pub fn configure_menubar_overlay_window(hwnd: isize) -> Result<()> {
    apply_overlay_styles(
        hwnd,
        true,
        true,
        false,
        false,
        true,
        "SetWindowPos(configure_menubar_overlay_window)",
    )
}

/// Configures a floating MenuBar/Dock popover window (Control Center, dropdowns, context menus,
/// Window Fan, Downloads Stack, and MenuBar system-tray tooltips — Dock hover tooltips render
/// inline inside the fixed-capacity Dock canvas):
///
/// - Enforces `WS_POPUP` and strips `WS_VISIBLE` so the window remains hidden until shown.
/// - Enforces `WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED` (stripping
///   `WS_EX_APPWINDOW`) so opening a popover never steals keyboard focus from the user's active
///   application. `WS_EX_LAYERED` is retained because passive Tooltip mode toggles
///   `WS_EX_TRANSPARENT` for cross-process click-through.
/// - Sets `DWMWA_WINDOW_CORNER_PREFERENCE = DWMWCP_DONOTROUND` so Rune + `HostBackdrop` own the
///   exact continuous corner silhouette with zero DWM shadow artifacts.
pub fn configure_popover_window(hwnd: isize) -> Result<()> {
    apply_overlay_styles(
        hwnd,
        false,
        true,
        true,
        false,
        true,
        "SetWindowPos(configure_popover_window)",
    )
}

/// Configures a Spotlight search overlay window:
///
/// - Enforces `WS_POPUP` and strips `WS_VISIBLE` so Spotlight stays hidden until summoned.
/// - Enforces `WS_EX_TOPMOST | WS_EX_TOOLWINDOW` and explicitly strips `WS_EX_NOACTIVATE`,
///   `WS_EX_APPWINDOW`, and `WS_EX_LAYERED` (skipping `SetLayeredWindowAttributes`) so Spotlight
///   accepts immediate keyboard input and avoids `WS_EX_NOREDIRECTIONBITMAP` + `HostBackdrop`
///   layered-window composition conflicts (Spotlight never uses `WS_EX_TRANSPARENT`).
/// - Sets `DWMWA_WINDOW_CORNER_PREFERENCE = DWMWCP_DONOTROUND`.
pub fn configure_spotlight_window(hwnd: isize) -> Result<()> {
    apply_overlay_styles(
        hwnd,
        false,
        false,
        false,
        false,
        false,
        "SetWindowPos(configure_spotlight_window)",
    )
}

/// Configures a passive HUD overlay window (such as the Tahoe Mini Volume HUD):
///
/// - Enforces `WS_POPUP` and strips `WS_VISIBLE` so the HUD stays hidden until triggered.
/// - Enforces `WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED |
///   WS_EX_TRANSPARENT` (stripping `WS_EX_APPWINDOW`) so the HUD floats above all windows without
///   ever stealing keyboard focus or intercepting mouse clicks (`WS_EX_TRANSPARENT` cross-process
///   click-through requires `WS_EX_LAYERED`).
/// - Sets `DWMWA_WINDOW_CORNER_PREFERENCE = DWMWCP_DONOTROUND`.
pub fn configure_hud_overlay_window(hwnd: isize) -> Result<()> {
    apply_overlay_styles(
        hwnd,
        false,
        true,
        true,
        true,
        true,
        "SetWindowPos(configure_hud_overlay_window)",
    )
}

/// Configures a top-right floating desktop Toast Banner overlay window:
///
/// - Enforces `WS_POPUP` and strips `WS_VISIBLE` so the window stays hidden when 0 banners are
///   active (0 fps idle).
/// - Enforces `WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE` and strips `WS_EX_APPWINDOW`,
///   `WS_EX_LAYERED`, and `WS_EX_TRANSPARENT` so DirectComposition `HostBackdrop` compositing
///   never hits layered-window alpha conflicts while `ClickThroughSubclass` routes transparent
///   shadow margins and inter-card gaps to `HTTRANSPARENT` and card bodies to `HTCLIENT`.
/// - Sets `DWMWA_WINDOW_CORNER_PREFERENCE = DWMWCP_DONOTROUND`.
pub fn configure_toast_banner_window(hwnd: isize) -> Result<()> {
    apply_overlay_styles(
        hwnd,
        false,
        true,
        false,
        false,
        true,
        "SetWindowPos(configure_toast_banner_window)",
    )
}

/// Configures a lightweight multi-monitor bottom Home Indicator host window (`180 x 20 DIP`):
///
/// - Enforces `WS_POPUP` and strips `WS_VISIBLE` so the indicator starts hidden (`0 fps`).
/// - Enforces `WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE` and strips `WS_EX_APPWINDOW`,
///   `WS_EX_LAYERED`, and `WS_EX_TRANSPARENT` so `ClickThroughSubclass` routes strictly the
///   centered `168 x 16 DIP` trigger rect to `HTCLIENT` (while outer sides are `HTTRANSPARENT`).
/// - Sets `DWMWA_WINDOW_CORNER_PREFERENCE = DWMWCP_DONOTROUND`.
pub fn configure_home_indicator_window(hwnd: isize) -> Result<()> {
    apply_overlay_styles(
        hwnd,
        false,
        true,
        false,
        false,
        true,
        "SetWindowPos(configure_home_indicator_window)",
    )
}

/// Shows and positions a non-activating topmost Home Indicator HWND at physical `rect`
/// (`SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOOWNERZORDER`) guarded by [`RepositionGuard`].
pub fn show_home_indicator_window(hwnd: isize, rect: RectPx) -> Result<()> {
    let hwnd_win = validate_hwnd(hwnd)?;
    let w = rect.width();
    let h = rect.height();
    if w <= 0 || h <= 0 {
        return Ok(());
    }
    let _reposition_guard = RepositionGuard::enter(hwnd);
    record_set_window_pos(hwnd);
    let z_insert = if is_shell_overlay_screenshot_yielded() {
        HWND_NOTOPMOST
    } else {
        HWND_TOPMOST
    };
    unsafe {
        SetWindowPos(
            hwnd_win,
            Some(z_insert),
            rect.left,
            rect.top,
            w,
            h,
            SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOOWNERZORDER,
        )
        .map_err(|e| {
            CompositorError::win32("SetWindowPos(show_home_indicator_window)", e.to_string())
        })?;
    }
    Ok(())
}

/// Hides a Home Indicator HWND (`SW_HIDE`) and validates its client region so `0` background
/// `WM_PAINT` storms occur while idle or hidden.
pub fn hide_home_indicator_window(hwnd: isize) -> Result<()> {
    let hwnd_win = validate_hwnd(hwnd)?;
    unsafe {
        let _ = ShowWindow(hwnd_win, SW_HIDE);
        let _ = ValidateRect(Some(hwnd_win), None);
    }
    Ok(())
}

/// Marks or unmarks `hwnd` as excluded from DWM Aero Peek / Live Preview (`DWMWA_EXCLUDED_FROM_PEEK`)
/// so persistent shell chrome (`Dock`, `MenuBar`, `PopoverWindow`, `DesktopWidgets`) stays visible
/// while hovering Window Fan thumbnail cards.
pub fn set_window_excluded_from_peek(hwnd: isize, excluded: bool) -> Result<()> {
    let hwnd_win = validate_hwnd(hwnd)?;
    let val: u32 = u32::from(excluded);
    // SAFETY: `hwnd_win` passed `IsWindow`; `val` is a 4-byte Win32 `BOOL` (`u32`).
    unsafe {
        DwmSetWindowAttribute(
            hwnd_win,
            DWMWA_EXCLUDED_FROM_PEEK,
            (&raw const val).cast(),
            size_of::<u32>() as u32,
        )
        .map_err(|e| {
            CompositorError::win32(
                "DwmSetWindowAttribute(DWMWA_EXCLUDED_FROM_PEEK)",
                e.to_string(),
            )
        })
    }
}

fn apply_overlay_styles(
    hwnd: isize,
    initially_visible: bool,
    no_activate: bool,
    layered: bool,
    transparent: bool,
    exclude_from_peek: bool,
    swp_context: &'static str,
) -> Result<()> {
    let hwnd_win = validate_hwnd(hwnd)?;

    // SAFETY: `hwnd_win` is validated via `IsWindow`. Updating standard style bits before
    // `SetWindowPos(..., SWP_FRAMECHANGED)` is the documented Win32 pattern.
    unsafe {
        let style = GetWindowLongPtrW(hwnd_win, GWL_STYLE) as u32;
        let strip_style = (WS_CAPTION
            | WS_THICKFRAME
            | WS_MINIMIZEBOX
            | WS_MAXIMIZEBOX
            | WS_SYSMENU
            | WS_BORDER
            | WS_DLGFRAME)
            .0;
        let mut new_style = (style & !strip_style) | WS_POPUP.0;
        if initially_visible {
            new_style |= WS_VISIBLE.0;
        } else {
            new_style &= !WS_VISIBLE.0;
        }
        SetWindowLongPtrW(hwnd_win, GWL_STYLE, new_style as isize);

        let ex_style = GetWindowLongPtrW(hwnd_win, GWL_EXSTYLE) as u32;
        let mut new_ex_style = (ex_style & !WS_EX_APPWINDOW.0)
            | WS_EX_TOPMOST.0
            | WS_EX_TOOLWINDOW.0;
        if layered {
            new_ex_style |= WS_EX_LAYERED.0;
        } else {
            new_ex_style &= !WS_EX_LAYERED.0;
        }
        if transparent {
            new_ex_style |= WS_EX_TRANSPARENT.0;
        } else {
            new_ex_style &= !WS_EX_TRANSPARENT.0;
        }
        if no_activate {
            new_ex_style |= WS_EX_NOACTIVATE.0;
        } else {
            new_ex_style &= !WS_EX_NOACTIVATE.0;
        }
        SetWindowLongPtrW(hwnd_win, GWL_EXSTYLE, new_ex_style as isize);
        if layered {
            let _ = SetLayeredWindowAttributes(hwnd_win, COLORREF(0), 255, LWA_ALPHA);
        }

        let mut flags =
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_NOOWNERZORDER;
        if !initially_visible {
            flags |= SWP_HIDEWINDOW;
        }
        record_set_window_pos(hwnd);
        SetWindowPos(hwnd_win, Some(HWND_TOPMOST), 0, 0, 0, 0, flags)
            .map_err(|e| CompositorError::win32(swp_context, e.to_string()))?;

        // Windows 11 (Build 22000+) only: disable automatic DWM rounded corners so Rune +
        // `HostBackdrop` own the exact continuous corner silhouette. Skipped on older Windows
        // builds where `DWMWA_WINDOW_CORNER_PREFERENCE` returns `E_INVALIDARG`.
        if is_win11_or_newer() {
            let corner_pref: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_DONOTROUND;
            let _ = DwmSetWindowAttribute(
                hwnd_win,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&raw const corner_pref).cast(),
                size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
            );
        }

        let peek_excluded: u32 = u32::from(exclude_from_peek);
        let _ = DwmSetWindowAttribute(
            hwnd_win,
            DWMWA_EXCLUDED_FROM_PEEK,
            (&raw const peek_excluded).cast(),
            size_of::<u32>() as u32,
        );
    }

    Ok(())
}

/// Positions and resizes a shell window in physical screen pixels at `HWND_TOPMOST` without
/// activating or stealing keyboard focus (`SWP_NOACTIVATE`).
pub fn position_window_px(hwnd: isize, x: i32, y: i32, width: i32, height: i32) -> Result<()> {
    let hwnd_win = validate_hwnd(hwnd)?;
    let w = width.max(0);
    let h = height.max(0);

    // SAFETY: `hwnd_win` is validated via `IsWindow`.
    record_set_window_pos(hwnd);
    unsafe {
        SetWindowPos(
            hwnd_win,
            Some(HWND_TOPMOST),
            x,
            y,
            w,
            h,
            SWP_NOACTIVATE | SWP_NOOWNERZORDER,
        )
        .map_err(|e| CompositorError::win32("SetWindowPos(position_window_px)", e.to_string()))?;
    }

    Ok(())
}

/// Relocates and resizes a persistent shell overlay across displays without altering Z-order or
/// activating (`SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOSENDCHANGING`), wrapped in a lock-free
/// [`RepositionGuard`] so synchronous `WM_DPICHANGED` / `WM_WINDOWPOSCHANGED` / `WM_SIZE` /
/// `WM_MOVE` reentrancy is deferred to the next clean frame.
pub fn position_window_px_no_zorder(
    hwnd: isize,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
) -> Result<()> {
    let hwnd_win = validate_hwnd(hwnd)?;
    let w = width.max(0);
    let h = height.max(0);

    let _reposition_guard = RepositionGuard::enter(hwnd);
    // SAFETY: `hwnd_win` is validated via `IsWindow`.
    record_set_window_pos(hwnd);
    unsafe {
        SetWindowPos(
            hwnd_win,
            None,
            x,
            y,
            w,
            h,
            SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOSENDCHANGING,
        )
        .map_err(|e| {
            CompositorError::win32("SetWindowPos(position_window_px_no_zorder)", e.to_string())
        })?;
    }

    Ok(())
}

/// Atomically relocates and resizes a persistent shell overlay (such as the singleton migrating
/// Dock) across monitors using [`RepositionGuard`] + `SWP_NOACTIVATE | SWP_NOZORDER |
/// SWP_NOSENDCHANGING`, rejecting non-positive or out-of-range (`> 16384 px`) dimensions before
/// calling `SetWindowPos`.
///
/// Follow up on the next clean UI frame (after `RepositionGuard` has exited and no state locks are
/// held) with [`notify_window_geometry_sync`] so winit/Rune updates its DPI scale and swapchain
/// dimensions cleanly without cross-monitor `WM_DPICHANGED` bounce-back storms.
pub fn reposition_window_px_atomic(
    hwnd: isize,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
) -> Result<()> {
    let hwnd_win = validate_hwnd(hwnd)?;
    if width <= 0
        || height <= 0
        || width > MAX_SAFE_WINDOW_EXTENT_PX
        || height > MAX_SAFE_WINDOW_EXTENT_PX
    {
        return Err(CompositorError::win32(
            "reposition_window_px_atomic(bounds)",
            format!(
                "invalid physical window extent ({width}x{height}); must be in 1..={MAX_SAFE_WINDOW_EXTENT_PX}"
            ),
        ));
    }

    let _reposition_guard = RepositionGuard::enter(hwnd);
    record_set_window_pos(hwnd);
    // SAFETY: `hwnd_win` is validated via `IsWindow`; `RepositionGuard` suppresses synchronous
    // cross-DPI bounce-back until this call returns.
    unsafe {
        SetWindowPos(
            hwnd_win,
            None,
            x,
            y,
            width,
            height,
            SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOSENDCHANGING,
        )
        .map_err(|e| {
            CompositorError::win32("SetWindowPos(reposition_window_px_atomic)", e.to_string())
        })?;
    }
    Ok(())
}

/// Suspends or restores a persistent shell overlay window (MenuBar or Dock) around fullscreen
/// applications (games, fullscreen video players, F11 browsers):
///
/// - When `hidden == true`: hides `backdrop` (`backdrop.hide()`), hides `hwnd` via
///   `ShowWindow(hwnd, SW_HIDE)`, and calls `ValidateRect(Some(hwnd), None)` so no stale invalid
///   region lingers while hidden.
/// - When `hidden == false`: reveals `hwnd` and re-asserts `HWND_TOPMOST` without moving,
///   resizing, or stealing focus (`SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW`),
///   and if `restore_region` is `Some((region, scale))`, calls `backdrop.update_region(region, scale)`
///   so `HostBackdrop` glass reappears immediately.
pub fn set_shell_overlay_fullscreen_hidden(
    hwnd: isize,
    hidden: bool,
    backdrop: Option<&mut HostBackdropController>,
    restore_region: Option<(BackdropRegion, f32)>,
) -> Result<()> {
    let hwnd_win = validate_hwnd(hwnd)?;

    if hidden {
        if let Some(bd) = backdrop {
            bd.hide()?;
        }
        // SAFETY: `hwnd_win` is validated via `IsWindow`. Clearing any pending update region
        // prevents lingering `WM_PAINT` delivery on hidden overlays.
        unsafe {
            let _ = ShowWindow(hwnd_win, SW_HIDE);
            let _ = ValidateRect(Some(hwnd_win), None);
        }
    } else {
        // SAFETY: `hwnd_win` is validated via `IsWindow`. Non-layered shell overlays (`MenuBar`,
        // `Spotlight`) must NEVER retain `WS_EX_TRANSPARENT` once restored to visible state.
        unsafe {
            let ex_style = GetWindowLongPtrW(hwnd_win, GWL_EXSTYLE) as u32;
            if (ex_style & WS_EX_LAYERED.0) == 0 && (ex_style & WS_EX_TRANSPARENT.0) != 0 {
                let cleaned = ex_style & !WS_EX_TRANSPARENT.0;
                SetWindowLongPtrW(hwnd_win, GWL_EXSTYLE, cleaned as isize);
            }
        }
        // Re-asserts `HWND_TOPMOST` (or `HWND_NOTOPMOST` when screenshot yield is active) and
        // reveals the window without activating or altering its position/size.
        record_set_window_pos(hwnd);
        let z_insert = if is_shell_overlay_screenshot_yielded() {
            HWND_NOTOPMOST
        } else {
            HWND_TOPMOST
        };
        unsafe {
            SetWindowPos(
                hwnd_win,
                Some(z_insert),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
            .map_err(|e| {
                CompositorError::win32(
                    "SetWindowPos(set_shell_overlay_fullscreen_hidden)",
                    e.to_string(),
                )
            })?;
        }
        if let (Some(bd), Some((region, scale))) = (backdrop, restore_region) {
            bd.update_region(region, scale)?;
        }
    }

    Ok(())
}

/// Suspends or restores a primary/secondary `MenuBar` overlay around true fullscreen applications,
/// unconditionally stripping `WS_EX_TRANSPARENT` (and verifying removal) before revealing so a
/// visible MenuBar can never click-through onto underlying maximized windows.
pub fn set_menubar_fullscreen_hidden(
    hwnd: isize,
    hidden: bool,
    backdrop: Option<&mut HostBackdropController>,
    restore_region: Option<(BackdropRegion, f32)>,
) -> Result<()> {
    if !hidden {
        let _ = strip_window_transparent_ex_style(hwnd)?;
    }
    set_shell_overlay_fullscreen_hidden(hwnd, hidden, backdrop, restore_region)
}

/// Synchronizes `WS_EX_TRANSPARENT` on a Dock overlay window without stealing focus, enabling
/// cross-process click-through across transparent air regions while keeping cursor polling alive.
pub fn sync_window_click_through_ex_style(hwnd: isize, click_through: bool) -> Result<()> {
    let hwnd_win = validate_hwnd(hwnd)?;
    unsafe {
        let ex_style = GetWindowLongPtrW(hwnd_win, GWL_EXSTYLE) as u32;
        let has_transparent = (ex_style & WS_EX_TRANSPARENT.0) != 0;
        if has_transparent == click_through {
            return Ok(());
        }
        let next = if click_through {
            ex_style | WS_EX_TRANSPARENT.0
        } else {
            ex_style & !WS_EX_TRANSPARENT.0
        };
        SetWindowLongPtrW(hwnd_win, GWL_EXSTYLE, next as isize);
    }
    Ok(())
}

/// Synchronizes `WS_EX_NOACTIVATE` on a desktop-widgets surface so inline scratchpad text
/// editors can acquire Win32 keyboard & IME focus on click while non-editable regions stay
/// non-activating.
pub fn sync_window_noactivate_ex_style(hwnd: isize, no_activate: bool) -> Result<()> {
    let hwnd_win = validate_hwnd(hwnd)?;
    unsafe {
        let ex_style = GetWindowLongPtrW(hwnd_win, GWL_EXSTYLE) as u32;
        let has_noact = (ex_style & WS_EX_NOACTIVATE.0) != 0;
        if has_noact == no_activate {
            return Ok(());
        }
        let next = if no_activate {
            ex_style | WS_EX_NOACTIVATE.0
        } else {
            ex_style & !WS_EX_NOACTIVATE.0
        };
        SetWindowLongPtrW(hwnd_win, GWL_EXSTYLE, next as isize);
    }
    Ok(())
}

/// Returns `true` if `hwnd` is a live window currently carrying `WS_EX_TRANSPARENT`.
///
/// Visible primary and secondary `MenuBar` overlays MUST always return `false`.
pub fn has_window_transparent_ex_style(hwnd: isize) -> bool {
    let Ok(hwnd_win) = validate_hwnd(hwnd) else {
        return false;
    };
    // SAFETY: `hwnd_win` passed `IsWindow`.
    let ex_style = unsafe { GetWindowLongPtrW(hwnd_win, GWL_EXSTYLE) } as u32;
    (ex_style & WS_EX_TRANSPARENT.0) != 0
}

/// Unconditionally clears `WS_EX_TRANSPARENT` from `hwnd`'s `GWL_EXSTYLE` (verifying removal via
/// readback). Returns `Ok(true)` if `WS_EX_TRANSPARENT` was present and stripped, or `Ok(false)`
/// if it was already absent.
pub fn strip_window_transparent_ex_style(hwnd: isize) -> Result<bool> {
    let hwnd_win = validate_hwnd(hwnd)?;
    // SAFETY: `hwnd_win` passed `IsWindow`.
    let ex_style = unsafe { GetWindowLongPtrW(hwnd_win, GWL_EXSTYLE) } as u32;
    if (ex_style & WS_EX_TRANSPARENT.0) == 0 {
        return Ok(false);
    }
    let cleaned = ex_style & !WS_EX_TRANSPARENT.0;
    unsafe {
        SetWindowLongPtrW(hwnd_win, GWL_EXSTYLE, cleaned as isize);
    }
    let after = unsafe { GetWindowLongPtrW(hwnd_win, GWL_EXSTYLE) } as u32;
    if (after & WS_EX_TRANSPARENT.0) != 0 {
        return Err(CompositorError::win32(
            "SetWindowLongPtrW(strip_window_transparent_ex_style)",
            format!("WS_EX_TRANSPARENT persisted on HWND 0x{hwnd:x}"),
        ));
    }
    Ok(true)
}

/// Returns `true` if `hwnd` is a live window carrying `WS_EX_TOPMOST`.
pub fn is_window_topmost(hwnd: isize) -> bool {
    let Ok(hwnd_win) = validate_hwnd(hwnd) else {
        return false;
    };
    // SAFETY: `hwnd_win` passed `IsWindow`.
    let ex_style = unsafe { GetWindowLongPtrW(hwnd_win, GWL_EXSTYLE) } as u32;
    (ex_style & WS_EX_TOPMOST.0) != 0
}

/// Returns `true` if `hwnd` is a live window carrying `WS_EX_NOACTIVATE`.
pub fn has_window_no_activate_ex_style(hwnd: isize) -> bool {
    let Ok(hwnd_win) = validate_hwnd(hwnd) else {
        return false;
    };
    // SAFETY: `hwnd_win` passed `IsWindow`.
    let ex_style = unsafe { GetWindowLongPtrW(hwnd_win, GWL_EXSTYLE) } as u32;
    (ex_style & WS_EX_NOACTIVATE.0) != 0
}

pub(crate) fn validate_hwnd(hwnd: isize) -> Result<HWND> {
    if hwnd == 0 {
        return Err(CompositorError::InvalidHwnd(hwnd));
    }
    let hwnd_win = HWND(hwnd as *mut _);
    // SAFETY: `IsWindow` safely validates any HWND value.
    if unsafe { !IsWindow(Some(hwnd_win)).as_bool() } {
        return Err(CompositorError::InvalidHwnd(hwnd));
    }
    Ok(hwnd_win)
}

#[cfg(test)]
mod tests;

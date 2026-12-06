//! Win32 overlay window styling, Z-order, positioning, and per-window DPI helpers.
//!
//! Designed to be called inside Rune's `WindowSpec::on_created` callback with the raw `HWND`
//! extracted from `handle.with_raw_handle(...)`.

use std::mem::size_of;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicIsize, AtomicU64, Ordering};

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, RECT, WPARAM};
use windows_version::OsVersion;
use windows::Win32::Graphics::Dwm::{
    DWM_WINDOW_CORNER_PREFERENCE, DWMWA_CLOAKED, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_DONOTROUND, DwmGetWindowAttribute, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow, ValidateRect};
use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    GW_HWNDPREV, GWL_EXSTYLE, GWL_STYLE, GetWindow, GetWindowLongPtrW, GetWindowRect,
    GetWindowThreadProcessId, HWND_TOPMOST, IsWindow, IsWindowVisible, LWA_ALPHA, SIZE_RESTORED,
    SMTO_ABORTIFHUNG, SMTO_NORMAL, SW_HIDE, SWP_FRAMECHANGED, SWP_HIDEWINDOW, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSENDCHANGING, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW,
    SendMessageTimeoutW, SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    WM_DPICHANGED, WM_SIZE, WS_BORDER, WS_CAPTION, WS_DLGFRAME, WS_EX_APPWINDOW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_MAXIMIZEBOX,
    WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_THICKFRAME, WS_VISIBLE,
};

use crate::backdrop::{BackdropRegion, HostBackdropController};
use crate::hit_test::{DpiSyncGuard, RectPx, RepositionGuard, is_repositioning_hwnd};
use crate::{CompositorError, Result};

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
    unsafe {
        SetWindowPos(
            hwnd_win,
            Some(HWND_TOPMOST),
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

fn apply_overlay_styles(
    hwnd: isize,
    initially_visible: bool,
    no_activate: bool,
    layered: bool,
    transparent: bool,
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
        // Re-asserts `HWND_TOPMOST` and reveals the window without activating or altering its
        // position/size.
        record_set_window_pos(hwnd);
        unsafe {
            SetWindowPos(
                hwnd_win,
                Some(HWND_TOPMOST),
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

/// Returns the live monitor DPI scale factor (`dpi / 96.0`) for `hwnd`.
///
/// Prefers `GetDpiForMonitor(MonitorFromWindow(..., MONITOR_DEFAULTTONEAREST), MDT_EFFECTIVE_DPI)`
/// so windows that never processed their own `WM_DPICHANGED` still observe the live monitor scale;
/// falls back to `GetDpiForWindow`, then `1.0`. Returns `1.0` when `hwnd == 0` or `!IsWindow`.
pub fn get_hwnd_dpi_scale(hwnd: isize) -> f32 {
    if hwnd == 0 {
        return 1.0;
    }
    let hwnd_win = HWND(hwnd as *mut _);
    // SAFETY: `IsWindow` safely validates any HWND value.
    if unsafe { !IsWindow(Some(hwnd_win)).as_bool() } {
        return 1.0;
    }
    // SAFETY: `hwnd_win` passed `IsWindow`; `MonitorFromWindow` & `GetDpiForMonitor` read display DPI.
    let monitor = unsafe { MonitorFromWindow(hwnd_win, MONITOR_DEFAULTTONEAREST) };
    if !monitor.is_invalid() {
        let mut dpi_x = 96u32;
        let mut dpi_y = 96u32;
        if unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) }.is_ok()
            && dpi_x > 0
        {
            return dpi_x as f32 / 96.0;
        }
    }
    // SAFETY: `hwnd_win` passed `IsWindow`.
    let dpi = unsafe { GetDpiForWindow(hwnd_win) };
    if dpi == 0 {
        1.0
    } else {
        dpi as f32 / 96.0
    }
}

/// Synchronizes winit/Rune's cached per-window DPI scale factor by delivering a synchronous,
/// same-thread `WM_DPICHANGED` carrying the window's current `GetWindowRect` and `dpi`.
///
/// Must be called on the UI thread owning `hwnd`; rejects cross-thread calls so the stack `RECT`
/// pointer passed in `lParam` never outlives a timed-out send. Because winit returns early when its
/// cached scale already matches `dpi`, repeated calls are idempotent.
pub fn sync_window_dpi_scale(hwnd: isize, dpi: u32) -> Result<()> {
    let hwnd_win = validate_hwnd(hwnd)?;
    let owner_tid = unsafe { GetWindowThreadProcessId(hwnd_win, None) };
    let current_tid = unsafe { GetCurrentThreadId() };
    if owner_tid == 0 || owner_tid != current_tid {
        return Err(CompositorError::Win32 {
            context: "sync_window_dpi_scale(thread_check)",
            detail: format!(
                "must be called on UI thread owning hwnd=0x{hwnd:x} (owner_tid={owner_tid}, current_tid={current_tid})"
            ),
        });
    }

    let mut rect = RECT::default();
    // SAFETY: `hwnd_win` is a validated live window owned by the current thread.
    unsafe { GetWindowRect(hwnd_win, &mut rect) }
        .map_err(|e| CompositorError::win32("GetWindowRect(sync_window_dpi_scale)", e.to_string()))?;

    let clamped_dpi = dpi.clamp(48, 960);
    let packed_dpi = (((clamped_dpi & 0xFFFF) << 16) | (clamped_dpi & 0xFFFF)) as usize;
    let mut out: usize = 0;
    let _dpi_sync_guard = DpiSyncGuard::enter(hwnd);
    // SAFETY: Same-thread `SendMessageTimeoutW` invokes the window procedure synchronously while
    // `rect` remains valid on the stack frame. `DpiSyncGuard` lets subclasses forward cleanly to
    // winit without re-dirtying `PendingDpiSlot`.
    let sent = unsafe {
        SendMessageTimeoutW(
            hwnd_win,
            WM_DPICHANGED,
            WPARAM(packed_dpi),
            LPARAM(&rect as *const RECT as isize),
            SMTO_NORMAL | SMTO_ABORTIFHUNG,
            250,
            Some(&mut out),
        )
    };
    if sent.0 == 0 {
        return Err(CompositorError::win32(
            "SendMessageTimeoutW(WM_DPICHANGED)",
            windows::core::Error::from_thread().to_string(),
        ));
    }
    Ok(())
}

/// Returns `true` when the OS `HWND` rectangle drifted away from `expected` during a synthetic
/// `WM_DPICHANGED` rescale (e.g. winit multiplying an already-100%-sized Dock `HWND` by
/// `1.0 / 1.5 = 0.667` when migrating `150% -> 100%`, or `1.5 / 1.0 = 1.5` when migrating
/// `100% -> 150%`).
///
/// When `strict_expected` is `false`, reconciliation triggers only if `post != pre` (the base
/// `WndProc` actively mutated the window rect during `WM_DPICHANGED`), preserving callers that
/// deliver synthetic `WM_SIZE` to test/placeholder windows without repositioning them. When
/// `strict_expected` is `true`, any mismatch against `expected` is reconciled atomically.
#[inline]
pub const fn should_reconcile_post_dpi_rect(
    pre: (i32, i32, i32, i32),
    post: (i32, i32, i32, i32),
    expected: (i32, i32, i32, i32),
    strict_expected: bool,
) -> bool {
    let drifted_from_expected =
        post.0 != expected.0 || post.1 != expected.1 || post.2 != expected.2 || post.3 != expected.3;
    if strict_expected {
        drifted_from_expected
    } else {
        let mutated_by_wm_dpichanged =
            post.0 != pre.0 || post.1 != pre.1 || post.2 != pre.2 || post.3 != pre.3;
        mutated_by_wm_dpichanged && drifted_from_expected
    }
}

fn notify_window_geometry_sync_impl(
    hwnd: isize,
    explicit_origin: Option<(i32, i32)>,
    width: i32,
    height: i32,
    dpi: Option<u32>,
) -> Result<()> {
    let hwnd_win = validate_hwnd(hwnd)?;
    let owner_tid = unsafe { GetWindowThreadProcessId(hwnd_win, None) };
    let current_tid = unsafe { GetCurrentThreadId() };
    if owner_tid == 0 || owner_tid != current_tid {
        return Err(CompositorError::Win32 {
            context: "notify_window_geometry_sync(thread_check)",
            detail: format!(
                "must be called on UI thread owning hwnd=0x{hwnd:x} (owner_tid={owner_tid}, current_tid={current_tid})"
            ),
        });
    }
    if is_repositioning_hwnd(hwnd) {
        return Err(CompositorError::win32(
            "notify_window_geometry_sync(reentrant)",
            format!("cannot sync geometry while RepositionGuard is still active on hwnd=0x{hwnd:x}"),
        ));
    }
    if width <= 0
        || height <= 0
        || width > MAX_SAFE_WINDOW_EXTENT_PX
        || height > MAX_SAFE_WINDOW_EXTENT_PX
    {
        return Err(CompositorError::win32(
            "notify_window_geometry_sync(bounds)",
            format!(
                "invalid physical geometry ({width}x{height}); must be in 1..={MAX_SAFE_WINDOW_EXTENT_PX}"
            ),
        ));
    }

    let mut pre_rect = RECT::default();
    let have_pre_rect = unsafe { GetWindowRect(hwnd_win, &mut pre_rect) }.is_ok();
    let pre_tuple = (
        pre_rect.left,
        pre_rect.top,
        pre_rect.right,
        pre_rect.bottom,
    );
    let target_origin = explicit_origin.or_else(|| have_pre_rect.then_some((pre_rect.left, pre_rect.top)));

    if let Some(target_dpi) = dpi {
        sync_window_dpi_scale(hwnd, target_dpi)?;
    }

    // Winit's `WM_DPICHANGED` handler rescales the live HWND client area by `new_scale / old_scale`
    // relative to its ALREADY-resized physical rect (shrinking a 100% Dock HWND to 66.7% after
    // `150% -> 100%` migration, or expanding a 150% Dock HWND to 150% after `100% -> 150%`).
    // Immediately restore the exact `(x, y, width, height)` atomically under `DpiSyncGuard` +
    // `RepositionGuard` (now that winit's cached `scale_factor` matches `target_dpi`) BEFORE
    // sending `WM_SIZE(width, height)` so Win32 HWND, wgpu SwapChain, and DirectComposition clip
    // match 1:1 with zero horizontal/vertical clipping and zero `PendingDpiSlot` self-echo.
    if let Some((tx, ty)) = target_origin {
        let expected = (
            tx,
            ty,
            tx.saturating_add(width),
            ty.saturating_add(height),
        );
        let strict_expected = explicit_origin.is_some();
        if strict_expected || (dpi.is_some() && have_pre_rect) {
            let mut post_rect = RECT::default();
            let post_tuple = if unsafe { GetWindowRect(hwnd_win, &mut post_rect) }.is_ok() {
                (
                    post_rect.left,
                    post_rect.top,
                    post_rect.right,
                    post_rect.bottom,
                )
            } else {
                (
                    expected.0.wrapping_add(1),
                    expected.1,
                    expected.2,
                    expected.3,
                )
            };
            if should_reconcile_post_dpi_rect(pre_tuple, post_tuple, expected, strict_expected) {
                let _dpi_sync_guard = DpiSyncGuard::enter(hwnd);
                reposition_window_px_atomic(hwnd, tx, ty, width, height)?;
            }
        }
    }

    let packed_size = (((height as u32 & 0xFFFF) << 16) | (width as u32 & 0xFFFF)) as isize;
    let mut out: usize = 0;
    // SAFETY: Same-thread `SendMessageTimeoutW` notifies winit/Rune of the reconciled physical size.
    let sent = unsafe {
        SendMessageTimeoutW(
            hwnd_win,
            WM_SIZE,
            WPARAM(SIZE_RESTORED as usize),
            LPARAM(packed_size),
            SMTO_NORMAL | SMTO_ABORTIFHUNG,
            250,
            Some(&mut out),
        )
    };
    if sent.0 == 0 {
        return Err(CompositorError::win32(
            "SendMessageTimeoutW(WM_SIZE)",
            windows::core::Error::from_thread().to_string(),
        ));
    }
    Ok(())
}

/// Synchronizes winit/Rune's DPI scale and physical swapchain dimensions on the next clean UI
/// frame after a [`RepositionGuard`]-guarded cross-monitor move ([`reposition_window_px_atomic`]
/// or [`position_window_px_no_zorder`]).
///
/// Must be called on the UI thread owning `hwnd` with no active [`RepositionGuard`] and no
/// contended compositor mutexes held. Validates `width` and `height` in `1..=16384`, optionally
/// delivers a clean `WM_DPICHANGED` via [`sync_window_dpi_scale`], restores the exact physical
/// `HWND` bounds if winit's `WM_DPICHANGED` handler rescaled/nudged the window, and delivers a
/// same-thread `WM_SIZE(SIZE_RESTORED, MAKELPARAM(width, height))` via `SendMessageTimeoutW`.
pub fn notify_window_geometry_sync(
    hwnd: isize,
    width: i32,
    height: i32,
    dpi: Option<u32>,
) -> Result<()> {
    notify_window_geometry_sync_impl(hwnd, None, width, height, dpi)
}

/// Strict target-rect variant of [`notify_window_geometry_sync`] that guarantees the live OS
/// `HWND` sits at exact `(x, y, width, height)` physical pixels after optional `WM_DPICHANGED`
/// delivery (e.g. preserving Dock's `y + height == mon.bottom` hard wall across mixed-DPI
/// `150% <-> 100%` migrations) before sending `WM_SIZE(SIZE_RESTORED, width, height)`.
pub fn notify_window_geometry_sync_at(
    hwnd: isize,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    dpi: Option<u32>,
) -> Result<()> {
    notify_window_geometry_sync_impl(hwnd, Some((x, y)), width, height, dpi)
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

/// Maximum number of `GW_HWNDPREV` hops inspected by [`needs_topmost_raise_with`] before stopping
/// to guard against malformed or cyclic Z-order chains.
pub const MAX_TOPMOST_ZORDER_WALK_STEPS: usize = 512;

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
        record_set_window_pos(hwnd);
        // SAFETY: Caller validated `hwnd` via `is_window`.
        unsafe {
            SetWindowPos(
                hwnd_win,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            )
            .map_err(|e| {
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
    let _ = ensure_shell_overlay_topmost_with(hwnd, &Win32TopmostZOrderOps)?;
    Ok(())
}

/// Enforces that a visible primary or secondary `MenuBar` `HWND` carries zero `WS_EX_TRANSPARENT`
/// and sits firmly at `HWND_TOPMOST` without moving, resizing, or activating (skipping
/// `SetWindowPos(HWND_TOPMOST)` whenever [`needs_topmost_raise`] is `false`).
pub fn ensure_menubar_overlay_topmost_interactive(hwnd: isize) -> Result<()> {
    let _ = strip_window_transparent_ex_style(hwnd)?;
    ensure_shell_overlay_topmost(hwnd)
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

//! Multi-surface overlay controllers for `PopoverWindow` and `SpotlightWindow`.
//!
//! Provides smart monitor-clamped placement math, non-activating (`PopoverWindow`) and
//! focus-acquiring (`SpotlightWindow`) show/hide lifecycles synchronized with
//! [`HostBackdropController`], plus zero-idle-cost auto-dismiss mechanisms:
//!
//! - [`FocusDismissSubclass`] — `SetWindowSubclass` intercepting `WM_ACTIVATE` (`WA_INACTIVE`)
//!   for focus-bearing windows (`SpotlightWindow`).
//! - [`OutsideClickDismissGuard`] — on-demand dedicated-thread `WH_MOUSE_LL` (and optional
//!   `WH_KEYBOARD_LL` `VK_ESCAPE`) hook active strictly while a `WS_EX_NOACTIVATE` popover is
//!   visible, immediately unhooking on `Drop` for 0% idle hook/CPU cost.

use std::cell::RefCell;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, RwLock, mpsc};
use std::thread::{self, JoinHandle};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, ValidateRect,
};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SetFocus, VIRTUAL_KEY, VK_ESCAPE, VK_LBUTTON, VK_LMENU, VK_MENU, VK_RBUTTON,
    VK_RMENU,
};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, CallNextHookEx, GetCursorPos, GetForegroundWindow, GetWindowRect,
    GetWindowThreadProcessId, HHOOK, HOOKPROC, HWND_TOPMOST, IsWindow, KBDLLHOOKSTRUCT, MSG,
    MSLLHOOKSTRUCT, MsgWaitForMultipleObjects, PM_NOREMOVE, PM_REMOVE, PeekMessageW,
    PostThreadMessageW, QS_ALLINPUT, SW_HIDE, SWP_NOACTIVATE, SWP_NOOWNERZORDER, SWP_SHOWWINDOW,
    SetForegroundWindow, SetWindowPos, SetWindowsHookExW, ShowWindow, UnhookWindowsHookEx,
    WA_INACTIVE, WH_KEYBOARD_LL, WH_MOUSE_LL, WINDOWS_HOOK_ID, WM_ACTIVATE, WM_APP, WM_DPICHANGED,
    WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOVE, WM_NCDESTROY, WM_PAINT, WM_QUIT,
    WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SIZE, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_USER,
    WM_WINDOWPOSCHANGED,
};

use crate::backdrop::{BackdropRegion, HostBackdropController};
use crate::hit_test::{RectPx, is_repositioning_hwnd, validate_and_complete_paint};
use crate::window_style::{
    configure_hud_overlay_window, get_hwnd_dpi_scale, validate_hwnd,
};
use crate::{CompositorError, Result};

pub use crate::window_style::{configure_popover_window, configure_spotlight_window};

/// Minimum inset (in DIPs) kept between any popover/overlay edge and its monitor's perimeter.
pub const POPOVER_EDGE_MARGIN_DIP: f32 = 6.0;

/// Vertical breathing gap (in DIPs) between a popover and its MenuBar or Dock anchor.
pub const POPOVER_ANCHOR_GAP_DIP: f32 = 6.0;

/// Unique monotonically increasing subclass ID generator (`"SHFD"` base) for [`FocusDismissSubclass`].
static NEXT_FOCUS_SUBCLASS_ID: AtomicUsize = AtomicUsize::new(0x5348_4644);

/// Private thread message posted from the low-level hook callback to its own hook thread loop so
/// user dismiss callbacks execute completely outside the OS low-level hook budget.
const WM_DISMISS_TRIGGERED: u32 = WM_APP + 0x41;

/// Private thread message posted on `WM_LBUTTONUP` / `WM_RBUTTONUP` so the hook thread wakes
/// immediately after `CallNextHookEx` completes to sample live `GetAsyncKeyState` high bits.
const WM_SYNC_BUTTON_STATE: u32 = WM_APP + 0x42;

/// Private thread message posted when `VK_MENU` (`Alt`) transitions in `WH_KEYBOARD_LL` while a
/// popover is open so live Option/Alt alternate menu labels refresh immediately.
const WM_ALT_STATE_CHANGED: u32 = WM_APP + 0x43;

/// Physical-pixel screen bounds of a display monitor (`[left, right) x [top, bottom)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MonitorBoundsPx {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl MonitorBoundsPx {
    /// Constructs monitor bounds in physical screen pixels.
    #[inline]
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    /// Width in physical pixels (clamped to `>= 0`).
    #[inline]
    pub const fn width(&self) -> i32 {
        if self.right > self.left {
            self.right - self.left
        } else {
            0
        }
    }

    /// Height in physical pixels (clamped to `>= 0`).
    #[inline]
    pub const fn height(&self) -> i32 {
        if self.bottom > self.top {
            self.bottom - self.top
        } else {
            0
        }
    }

    /// Returns `true` if the monitor bounds have zero or negative area.
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.right <= self.left || self.bottom <= self.top
    }
}

/// Queries the physical-pixel screen bounds of the primary Windows display monitor.
pub fn get_primary_monitor_bounds_px() -> MonitorBoundsPx {
    // SAFETY: `MonitorFromPoint` with `MONITOR_DEFAULTTOPRIMARY` always returns the primary monitor
    // handle, and `MONITORINFO::cbSize` is initialized before calling `GetMonitorInfoW`.
    unsafe {
        let hmonitor = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        if !hmonitor.is_invalid() {
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(hmonitor, &mut info).as_bool() {
                let rc = info.rcMonitor;
                if rc.right > rc.left && rc.bottom > rc.top {
                    return MonitorBoundsPx::new(rc.left, rc.top, rc.right, rc.bottom);
                }
            }
        }

        MonitorBoundsPx::new(0, 0, 1920, 1080)
    }
}

/// Anchor specification for placing a floating popover window relative to the MenuBar or Dock.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PopoverAnchor {
    /// Opens below the MenuBar, left-aligned at `anchor_x_dip` (measured from monitor left).
    BelowMenuBar {
        anchor_x_dip: f32,
        menubar_height_dip: f32,
    },
    /// Opens above the Dock, horizontally centered over `anchor_x_dip` (measured from monitor left)
    /// and vertically positioned above `dock_top_y_dip` (measured from monitor top).
    AboveDock {
        anchor_x_dip: f32,
        dock_top_y_dip: f32,
    },
    /// Opens below the MenuBar near the top-right corner (e.g., Control Center), inset by
    /// `margin_right_dip` from the monitor's right edge.
    TopRight {
        margin_right_dip: f32,
        menubar_height_dip: f32,
    },
}

#[inline]
fn sanitize_dpi_scale(dpi_scale: f32) -> f32 {
    if dpi_scale.is_finite() && dpi_scale > 0.0 {
        dpi_scale
    } else {
        1.0
    }
}

#[inline]
fn sanitize_non_neg(v: f32) -> f32 {
    if v.is_finite() { v.max(0.0) } else { 0.0 }
}

#[inline]
fn sanitize_finite(v: f32) -> f32 {
    if v.is_finite() { v } else { 0.0 }
}

/// Computes the exact physical-pixel screen rectangle for a popover anchored by `anchor`, clamped
/// inside `monitor` with a `6 DIP` edge margin so popovers never clip off any screen edge.
pub fn compute_popover_rect_px(
    anchor: PopoverAnchor,
    size_dip: (f32, f32),
    monitor: MonitorBoundsPx,
    dpi_scale: f32,
) -> RectPx {
    let scale = sanitize_dpi_scale(dpi_scale);
    let w_px = (sanitize_non_neg(size_dip.0) * scale).round().max(1.0) as i32;
    let h_px = (sanitize_non_neg(size_dip.1) * scale).round().max(1.0) as i32;
    let margin_px = (POPOVER_EDGE_MARGIN_DIP * scale).round() as i32;
    let gap_px = (POPOVER_ANCHOR_GAP_DIP * scale).round() as i32;

    let (raw_x, raw_y) = match anchor {
        PopoverAnchor::BelowMenuBar {
            anchor_x_dip,
            menubar_height_dip,
        } => {
            let x = monitor.left + (sanitize_finite(anchor_x_dip) * scale).round() as i32;
            let y = monitor.top
                + (sanitize_non_neg(menubar_height_dip) * scale).round() as i32
                + gap_px;
            (x, y)
        }
        PopoverAnchor::AboveDock {
            anchor_x_dip,
            dock_top_y_dip,
        } => {
            let center_x = monitor.left + (sanitize_finite(anchor_x_dip) * scale).round() as i32;
            let x = center_x - (w_px / 2);
            let y = monitor.top + (sanitize_finite(dock_top_y_dip) * scale).round() as i32
                - gap_px
                - h_px;
            (x, y)
        }
        PopoverAnchor::TopRight {
            margin_right_dip,
            menubar_height_dip,
        } => {
            let right_inset = (sanitize_finite(margin_right_dip) * scale).round() as i32;
            let x = monitor.right - right_inset - w_px;
            let y = monitor.top
                + (sanitize_non_neg(menubar_height_dip) * scale).round() as i32
                + gap_px;
            (x, y)
        }
    };

    let min_x = monitor.left + margin_px;
    let max_x = (monitor.right - margin_px - w_px).max(min_x);
    let min_y = monitor.top + margin_px;
    let max_y = (monitor.bottom - margin_px - h_px).max(min_y);

    let x = raw_x.clamp(min_x, max_x);
    let y = raw_y.clamp(min_y, max_y);

    RectPx::new(x, y, x + w_px, y + h_px)
}

/// Expands a card screen rectangle `card_rect_px` symmetrically by
/// `ceil(shadow_margin_dip * scale)` physical pixels on all four sides, returning
/// `(outer_window_rect_px, inner_card_client_rect_px)`.
///
/// `outer_window_rect_px` is in physical screen coordinates for positioning the expanded
/// `PopoverWindow`, and `inner_card_client_rect_px` is in client-relative physical pixels for
/// restricting `WM_NCHITTEST` `HTCLIENT` to the visible card body (leaving the 20 DIP shadow
/// margin click-through `HTTRANSPARENT`).
pub fn expand_card_rect_with_shadow_margin_px(
    card_rect_px: RectPx,
    shadow_margin_dip: f32,
    dpi_scale: f32,
) -> (RectPx, RectPx) {
    let scale = sanitize_dpi_scale(dpi_scale);
    let margin_px = (sanitize_non_neg(shadow_margin_dip) * scale).ceil() as i32;
    let outer_window_rect_px = RectPx::new(
        card_rect_px.left - margin_px,
        card_rect_px.top - margin_px,
        card_rect_px.right + margin_px,
        card_rect_px.bottom + margin_px,
    );
    let inner_card_client_rect_px = RectPx::new(
        margin_px,
        margin_px,
        margin_px + card_rect_px.width(),
        margin_px + card_rect_px.height(),
    );
    (outer_window_rect_px, inner_card_client_rect_px)
}

/// Computes the exact physical-pixel screen rectangle for Spotlight: centered horizontally and
/// positioned with its top edge at `20%` down from `monitor.top`, clamped with a `6 DIP` edge
/// margin so tall result lists never clip off screen.
pub fn compute_spotlight_rect_px(
    size_dip: (f32, f32),
    monitor: MonitorBoundsPx,
    dpi_scale: f32,
) -> RectPx {
    let scale = sanitize_dpi_scale(dpi_scale);
    let w_px = (sanitize_non_neg(size_dip.0) * scale).round().max(1.0) as i32;
    let h_px = (sanitize_non_neg(size_dip.1) * scale).round().max(1.0) as i32;
    let margin_px = (POPOVER_EDGE_MARGIN_DIP * scale).round() as i32;

    let raw_x = monitor.left + (monitor.width() - w_px) / 2;
    let raw_y = monitor.top + ((monitor.height() as f32) * 0.20).round() as i32;

    let min_x = monitor.left + margin_px;
    let max_x = (monitor.right - margin_px - w_px).max(min_x);
    let min_y = monitor.top + margin_px;
    let max_y = (monitor.bottom - margin_px - h_px).max(min_y);

    let x = raw_x.clamp(min_x, max_x);
    let y = raw_y.clamp(min_y, max_y);

    RectPx::new(x, y, x + w_px, y + h_px)
}

/// Positions and shows a non-activating popover window at `rect_px` and synchronizes its
/// [`HostBackdropController`] continuous squircle clip before revealing the window.
pub fn show_popover_window(
    hwnd: isize,
    rect_px: RectPx,
    corner_radius_dip: f32,
    dpi_scale: f32,
    backdrop: Option<&mut HostBackdropController>,
) -> Result<()> {
    let hwnd_win = validate_hwnd(hwnd)?;
    let scale = sanitize_dpi_scale(dpi_scale);
    let w_px = rect_px.width();
    let h_px = rect_px.height();

    if let Some(bd) = backdrop {
        let region = BackdropRegion::new(
            0.0,
            0.0,
            w_px as f32 / scale,
            h_px as f32 / scale,
            corner_radius_dip,
        );
        bd.update_region(region, scale)?;
    }

    // SAFETY: `hwnd_win` is validated via `IsWindow`. `SWP_NOACTIVATE` guarantees the popover
    // never steals focus from the user's foreground application.
    crate::window_style::record_set_window_pos(hwnd);
    unsafe {
        SetWindowPos(
            hwnd_win,
            Some(HWND_TOPMOST),
            rect_px.left,
            rect_px.top,
            w_px,
            h_px,
            SWP_SHOWWINDOW | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
        )
        .map_err(|e| CompositorError::win32("SetWindowPos(show_popover_window)", e.to_string()))?;
    }

    Ok(())
}

/// Positions and shows a non-activating popover window using an expanded `outer_window_rect_px`
/// (preserving transparent shadow margin headroom around the inner card) and updates its
/// [`HostBackdropController`] with a circular (`n = 2`) rounded-rectangle clip inset by
/// `0.5` physical pixels inside the card perimeter so DComp glass never protrudes past Rune's 1px
/// outer bezel.
pub fn show_popover_window_with_margin(
    hwnd: isize,
    backdrop: &mut Option<HostBackdropController>,
    outer_window_rect_px: RectPx,
    card_offset_dip: (f32, f32),
    card_size_dip: (f32, f32),
    corner_radius_dip: f32,
    dpi_scale: f32,
) -> Result<()> {
    let hwnd_win = validate_hwnd(hwnd)?;
    let scale = sanitize_dpi_scale(dpi_scale);
    let w_px = outer_window_rect_px.width();
    let h_px = outer_window_rect_px.height();

    if let Some(bd) = backdrop.as_mut() {
        let inset_px = 0.5 / scale;
        let region = BackdropRegion::new(
            sanitize_finite(card_offset_dip.0) + inset_px,
            sanitize_finite(card_offset_dip.1) + inset_px,
            (sanitize_non_neg(card_size_dip.0) - 2.0 * inset_px).max(0.0),
            (sanitize_non_neg(card_size_dip.1) - 2.0 * inset_px).max(0.0),
            (sanitize_non_neg(corner_radius_dip) - inset_px).max(0.0),
        );
        bd.update_circular_rounded_region(region, scale)?;
    }

    // SAFETY: `hwnd_win` is validated via `IsWindow`. `SWP_NOACTIVATE` guarantees the popover
    // never steals focus from the user's foreground application.
    crate::window_style::record_set_window_pos(hwnd);
    unsafe {
        SetWindowPos(
            hwnd_win,
            Some(HWND_TOPMOST),
            outer_window_rect_px.left,
            outer_window_rect_px.top,
            w_px,
            h_px,
            SWP_SHOWWINDOW | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
        )
        .map_err(|e| {
            CompositorError::win32(
                "SetWindowPos(show_popover_window_with_margin)",
                e.to_string(),
            )
        })?;
    }

    Ok(())
}

/// Positions and shows the Spotlight overlay window at `rect_px`, synchronizes its
/// [`HostBackdropController`] squircle clip, and acquires foreground keyboard focus (with safe
/// `AttachThreadInput` fallback if Windows foreground lock rejects a direct `SetForegroundWindow`).
pub fn show_spotlight_window(
    hwnd: isize,
    rect_px: RectPx,
    corner_radius_dip: f32,
    dpi_scale: f32,
    backdrop: Option<&mut HostBackdropController>,
) -> Result<()> {
    let hwnd_win = validate_hwnd(hwnd)?;
    let scale = sanitize_dpi_scale(dpi_scale);
    let w_px = rect_px.width();
    let h_px = rect_px.height();

    if let Some(bd) = backdrop {
        let region = BackdropRegion::new(
            0.0,
            0.0,
            w_px as f32 / scale,
            h_px as f32 / scale,
            corner_radius_dip,
        );
        bd.update_region(region, scale)?;
    }

    // SAFETY: `hwnd_win` is validated via `IsWindow`. Intentionally omits `SWP_NOACTIVATE` so
    // Spotlight receives immediate keyboard focus.
    crate::window_style::record_set_window_pos(hwnd);
    unsafe {
        SetWindowPos(
            hwnd_win,
            Some(HWND_TOPMOST),
            rect_px.left,
            rect_px.top,
            w_px,
            h_px,
            SWP_SHOWWINDOW | SWP_NOOWNERZORDER,
        )
        .map_err(|e| {
            CompositorError::win32("SetWindowPos(show_spotlight_window)", e.to_string())
        })?;

        acquire_foreground_focus(hwnd_win);
    }

    Ok(())
}

/// Positions and shows the Spotlight overlay window using an expanded `outer_window_rect_px`
/// (preserving transparent outer shadow headroom around the inner card), synchronizes its
/// [`HostBackdropController`] continuous squircle (`n = 4.0`) clip inset by `0.5` physical
/// pixels around `card_offset_dip` + `card_size_dip`, and acquires foreground keyboard focus.
pub fn show_spotlight_window_with_margin(
    hwnd: isize,
    backdrop: &mut Option<HostBackdropController>,
    outer_window_rect_px: RectPx,
    card_offset_dip: (f32, f32),
    card_size_dip: (f32, f32),
    corner_radius_dip: f32,
    dpi_scale: f32,
) -> Result<()> {
    let hwnd_win = validate_hwnd(hwnd)?;
    let scale = sanitize_dpi_scale(dpi_scale);
    let w_px = outer_window_rect_px.width();
    let h_px = outer_window_rect_px.height();

    if let Some(bd) = backdrop.as_mut() {
        let inset_px = 0.5 / scale;
        let region = BackdropRegion::new(
            sanitize_finite(card_offset_dip.0) + inset_px,
            sanitize_finite(card_offset_dip.1) + inset_px,
            (sanitize_non_neg(card_size_dip.0) - 2.0 * inset_px).max(0.0),
            (sanitize_non_neg(card_size_dip.1) - 2.0 * inset_px).max(0.0),
            (sanitize_non_neg(corner_radius_dip) - inset_px).max(0.0),
        );
        bd.update_region(region, scale)?;
    }

    // SAFETY: `hwnd_win` is validated via `IsWindow`. Intentionally omits `SWP_NOACTIVATE` so
    // Spotlight receives immediate keyboard focus.
    crate::window_style::record_set_window_pos(hwnd);
    unsafe {
        SetWindowPos(
            hwnd_win,
            Some(HWND_TOPMOST),
            outer_window_rect_px.left,
            outer_window_rect_px.top,
            w_px,
            h_px,
            SWP_SHOWWINDOW | SWP_NOOWNERZORDER,
        )
        .map_err(|e| {
            CompositorError::win32(
                "SetWindowPos(show_spotlight_window_with_margin)",
                e.to_string(),
            )
        })?;

        acquire_foreground_focus(hwnd_win);
    }

    Ok(())
}

/// Best-effort foreground focus acquisition with paired `AttachThreadInput` fallback.
///
/// # Safety
/// `hwnd_win` must be a valid window handle.
unsafe fn acquire_foreground_focus(hwnd_win: HWND) {
    // SAFETY: Caller guarantees `hwnd_win` is valid.
    unsafe {
        if SetForegroundWindow(hwnd_win).as_bool() {
            let _ = SetFocus(Some(hwnd_win));
            return;
        }

        let fg = GetForegroundWindow();
        let cur_tid = GetCurrentThreadId();
        let fg_tid = if !fg.0.is_null() {
            GetWindowThreadProcessId(fg, None)
        } else {
            0
        };

        let attached = if fg_tid != 0 && fg_tid != cur_tid {
            AttachThreadInput(cur_tid, fg_tid, true).as_bool()
        } else {
            false
        };

        let _ = BringWindowToTop(hwnd_win);
        let _ = SetForegroundWindow(hwnd_win);
        let _ = SetFocus(Some(hwnd_win));

        if attached {
            let _ = AttachThreadInput(cur_tid, fg_tid, false);
        }
    }
}

/// Hides a popover or Spotlight overlay window and hides its synchronized [`HostBackdropController`].
pub fn hide_overlay_window(
    hwnd: isize,
    backdrop: Option<&mut HostBackdropController>,
) -> Result<()> {
    let hwnd_win = validate_hwnd(hwnd)?;
    if let Some(bd) = backdrop {
        bd.atomic_clear_and_hide()?;
    }
    // SAFETY: `hwnd_win` is validated via `IsWindow`. Clearing any pending update rect prevents
    // lingering `WM_PAINT` reposts on hidden overlays.
    unsafe {
        let _ = ShowWindow(hwnd_win, SW_HIDE);
        let _ = ValidateRect(Some(hwnd_win), None);
    }
    Ok(())
}

/// Computes the exact physical-pixel screen rectangle for the Tahoe Mini Volume HUD positioned
/// directly beneath the top-right Control Center area, clamped within `monitor` by
/// [`POPOVER_EDGE_MARGIN_DIP`].
pub fn compute_volume_hud_rect_px(
    margin_right_dip: f32,
    menubar_height_dip: f32,
    size_dip: (f32, f32),
    monitor: MonitorBoundsPx,
    dpi_scale: f32,
) -> RectPx {
    compute_popover_rect_px(
        PopoverAnchor::TopRight {
            margin_right_dip,
            menubar_height_dip,
        },
        size_dip,
        monitor,
        dpi_scale,
    )
}

/// Positions and shows the non-activating, click-through Tahoe Mini Volume HUD overlay window at
/// `rect_px` (`WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT | WS_EX_TOPMOST`) with
/// synchronized continuous squircle [`HostBackdropController`] glass, never stealing keyboard focus.
pub fn show_volume_hud_window(
    hwnd: isize,
    rect_px: RectPx,
    corner_radius_dip: f32,
    dpi_scale: f32,
    backdrop: Option<&mut HostBackdropController>,
) -> Result<()> {
    configure_hud_overlay_window(hwnd)?;
    show_popover_window(hwnd, rect_px, corner_radius_dip, dpi_scale, backdrop)
}

/// Positions and shows the non-activating, click-through Tahoe Mini Volume HUD overlay window
/// using an expanded `outer_window_rect_px` and a circular (`n = 2`) rounded
/// [`HostBackdropController`] clip around the inner HUD card so its 2-layer shadow fades smoothly
/// without rectangular cutoff.
pub fn show_volume_hud_window_with_margin(
    hwnd: isize,
    backdrop: &mut Option<HostBackdropController>,
    outer_window_rect_px: RectPx,
    card_offset_dip: (f32, f32),
    card_size_dip: (f32, f32),
    corner_radius_dip: f32,
    dpi_scale: f32,
) -> Result<()> {
    configure_hud_overlay_window(hwnd)?;
    show_popover_window_with_margin(
        hwnd,
        backdrop,
        outer_window_rect_px,
        card_offset_dip,
        card_size_dip,
        corner_radius_dip,
        dpi_scale,
    )
}

/// Hides the Tahoe Mini Volume HUD overlay window and its synchronized [`HostBackdropController`].
pub fn hide_volume_hud_window(
    hwnd: isize,
    backdrop: Option<&mut HostBackdropController>,
) -> Result<()> {
    let hwnd_win = validate_hwnd(hwnd)?;
    if let Some(bd) = backdrop {
        bd.atomic_clear_and_hide()?;
    }
    // SAFETY: `hwnd_win` is validated via `IsWindow`. Clearing any pending update rect prevents
    // lingering `WM_PAINT` reposts on hidden HUD overlays.
    unsafe {
        let _ = ShowWindow(hwnd_win, SW_HIDE);
        let _ = ValidateRect(Some(hwnd_win), None);
    }
    Ok(())
}

/// Result of cross-surface press-drag-release hit-testing across `MenuBar` and an open
/// `PopoverWindow` using physical screen coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MenuDragTarget {
    /// Cursor lies inside `MenuBar` bounds.
    MenuBar {
        client_px: (i32, i32),
        client_dip: (f32, f32),
    },
    /// Cursor lies inside the open `PopoverWindow` bounds.
    Popover {
        client_px: (i32, i32),
        client_dip: (f32, f32),
    },
    /// Cursor lies outside both `MenuBar` and `PopoverWindow`.
    Outside,
}

/// Pure rect hit-test mapping physical screen `(screen_x, screen_y)` onto `MenuBar` or
/// `PopoverWindow` local physical pixels and DIPs.
///
/// Always checks `menubar_rect_px` before `popover_rect_px` so an expanded `PopoverWindow`'s
/// `HTTRANSPARENT` top shadow margin overlapping `MenuBar` never steals MenuBar hits.
pub fn hit_test_menubar_and_popover_rects(
    screen_x: i32,
    screen_y: i32,
    menubar_rect_px: Option<(RectPx, f32)>,
    popover_rect_px: Option<(RectPx, f32)>,
) -> MenuDragTarget {
    if let Some((rc, scale)) = menubar_rect_px
        && rc.contains(screen_x, screen_y)
    {
        let s = sanitize_dpi_scale(scale);
        let cx = screen_x - rc.left;
        let cy = screen_y - rc.top;
        return MenuDragTarget::MenuBar {
            client_px: (cx, cy),
            client_dip: (cx as f32 / s, cy as f32 / s),
        };
    }
    if let Some((rc, scale)) = popover_rect_px
        && rc.contains(screen_x, screen_y)
    {
        let s = sanitize_dpi_scale(scale);
        let cx = screen_x - rc.left;
        let cy = screen_y - rc.top;
        return MenuDragTarget::Popover {
            client_px: (cx, cy),
            client_dip: (cx as f32 / s, cy as f32 / s),
        };
    }
    MenuDragTarget::Outside
}

/// Queries live `GetWindowRect` and DPI scales for `menubar_hwnd` and `popover_hwnd` and
/// hit-tests physical screen `(screen_x, screen_y)` across both surfaces.
pub fn hit_test_menubar_and_popover_screen_pt(
    screen_x: i32,
    screen_y: i32,
    menubar_hwnd: isize,
    popover_hwnd: isize,
) -> MenuDragTarget {
    let popover_info =
        get_window_rect_px(popover_hwnd).map(|rc| (rc, get_hwnd_dpi_scale(popover_hwnd)));
    let menubar_info =
        get_window_rect_px(menubar_hwnd).map(|rc| (rc, get_hwnd_dpi_scale(menubar_hwnd)));
    hit_test_menubar_and_popover_rects(screen_x, screen_y, menubar_info, popover_info)
}

/// Queries live `GetWindowRect` and DPI scales for `menubar_hwnd` and `popover_hwnd`, checking
/// `menubar_hwnd` first and classifying hits on `popover_hwnd` as [`MenuDragTarget::Popover`]
/// only when `(screen_x, screen_y)` lies inside `popover_card_rect_px` (or `popover_win_rect`
/// when `None`), with `client_px`/`client_dip` computed relative to `popover_hwnd`'s outer window
/// origin.
pub fn hit_test_menubar_and_popover_with_card_px(
    screen_x: i32,
    screen_y: i32,
    menubar_hwnd: isize,
    popover_hwnd: isize,
    popover_card_rect_px: Option<RectPx>,
) -> MenuDragTarget {
    if let Some(bar_rc) = get_window_rect_px(menubar_hwnd)
        && bar_rc.contains(screen_x, screen_y)
    {
        let s = sanitize_dpi_scale(get_hwnd_dpi_scale(menubar_hwnd));
        let cx = screen_x - bar_rc.left;
        let cy = screen_y - bar_rc.top;
        return MenuDragTarget::MenuBar {
            client_px: (cx, cy),
            client_dip: (cx as f32 / s, cy as f32 / s),
        };
    }
    if let Some(pop_win_rc) = get_window_rect_px(popover_hwnd) {
        let hit_rc = popover_card_rect_px.unwrap_or(pop_win_rc);
        if hit_rc.contains(screen_x, screen_y) {
            let s = sanitize_dpi_scale(get_hwnd_dpi_scale(popover_hwnd));
            let cx = screen_x - pop_win_rc.left;
            let cy = screen_y - pop_win_rc.top;
            return MenuDragTarget::Popover {
                client_px: (cx, cy),
                client_dip: (cx as f32 / s, cy as f32 / s),
            };
        }
    }
    MenuDragTarget::Outside
}

// ---------------------------------------------------------------------------
// FocusDismissSubclass (Spotlight auto-dismiss on WM_ACTIVATE -> WA_INACTIVE)
// ---------------------------------------------------------------------------

struct FocusDismissState {
    on_dismiss: Arc<dyn Fn() + Send + Sync>,
    enabled: AtomicBool,
    detached: AtomicBool,
}

/// RAII guard for a `comctl32` `SetWindowSubclass` that invokes `on_dismiss` whenever its window
/// loses activation (`WM_ACTIVATE` with `(wParam & 0xFFFF) == WA_INACTIVE`).
///
/// Reclaims its callback `Arc` exactly once across `WM_NCDESTROY` and `Drop`.
pub struct FocusDismissSubclass {
    hwnd: HWND,
    subclass_id: usize,
    state: Arc<FocusDismissState>,
    raw_ref_ptr: *const FocusDismissState,
}

// SAFETY: `FocusDismissSubclass` holds an opaque `HWND`, numeric ID, and `Arc<FocusDismissState>`.
unsafe impl Send for FocusDismissSubclass {}

impl FocusDismissSubclass {
    /// Installs the `WM_ACTIVATE` focus-loss dismiss subclass on `hwnd`.
    pub fn install(hwnd: isize, on_dismiss: Arc<dyn Fn() + Send + Sync>) -> Result<Self> {
        let hwnd_win = validate_hwnd(hwnd)?;
        let subclass_id = NEXT_FOCUS_SUBCLASS_ID.fetch_add(1, Ordering::Relaxed);
        let state = Arc::new(FocusDismissState {
            on_dismiss,
            enabled: AtomicBool::new(true),
            detached: AtomicBool::new(false),
        });
        let raw_ref_ptr = Arc::into_raw(Arc::clone(&state));

        // SAFETY: `hwnd_win` is a live window and `raw_ref_ptr` stays alive until either
        // `WM_NCDESTROY` or `Drop` calls `RemoveWindowSubclass` and reclaims the `Arc`.
        let installed = unsafe {
            SetWindowSubclass(
                hwnd_win,
                Some(focus_dismiss_proc),
                subclass_id,
                raw_ref_ptr as usize,
            )
            .as_bool()
        };

        if !installed {
            // SAFETY: `SetWindowSubclass` failed so `focus_dismiss_proc` will never observe `raw_ref_ptr`.
            unsafe {
                drop(Arc::from_raw(raw_ref_ptr));
            }
            return Err(CompositorError::win32(
                "SetWindowSubclass(FocusDismissSubclass)",
                format!("failed to install focus-dismiss subclass on HWND 0x{hwnd:x}"),
            ));
        }

        Ok(Self {
            hwnd: hwnd_win,
            subclass_id,
            state,
            raw_ref_ptr,
        })
    }

    /// Enables or pauses `WA_INACTIVE` dismissal callbacks without removing the subclass.
    pub fn set_enabled(&self, enabled: bool) {
        self.state.enabled.store(enabled, Ordering::Release);
    }

    /// Returns `true` if `WA_INACTIVE` dismissal callbacks are currently enabled.
    pub fn is_enabled(&self) -> bool {
        self.state.enabled.load(Ordering::Acquire)
    }

    /// Returns the raw `HWND` as `isize`.
    pub fn hwnd(&self) -> isize {
        self.hwnd.0 as isize
    }
}

impl Drop for FocusDismissSubclass {
    fn drop(&mut self) {
        if self.state.detached.load(Ordering::Acquire) {
            return;
        }
        // SAFETY: Checking `IsWindow` avoids calling into comctl32 on an already-destroyed HWND.
        let removed = unsafe {
            if IsWindow(Some(self.hwnd)).as_bool() {
                RemoveWindowSubclass(self.hwnd, Some(focus_dismiss_proc), self.subclass_id)
                    .as_bool()
            } else {
                true
            }
        };

        if removed && !self.state.detached.swap(true, Ordering::AcqRel) {
            // SAFETY: Subclass is removed (or window destroyed) and `detached` transitioned
            // `false -> true` exactly once, so we own the sole callback strong ref.
            unsafe {
                drop(Arc::from_raw(self.raw_ref_ptr));
            }
        }
    }
}

unsafe extern "system" fn focus_dismiss_proc(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    uid_subclass: usize,
    dw_ref_data: usize,
) -> LRESULT {
    match umsg {
        WM_PAINT if is_repositioning_hwnd(hwnd.0 as isize) => {
            validate_and_complete_paint(hwnd);
            LRESULT(0)
        }
        WM_DPICHANGED | WM_WINDOWPOSCHANGED | WM_SIZE | WM_MOVE
            if is_repositioning_hwnd(hwnd.0 as isize) =>
        {
            LRESULT(0)
        }
        WM_ACTIVATE => {
            let callback = if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE
                && dw_ref_data != 0
                && !is_repositioning_hwnd(hwnd.0 as isize)
            {
                // SAFETY: `dw_ref_data` is a live `Arc::into_raw` pointer owned by this subclass.
                let state = unsafe { &*(dw_ref_data as *const FocusDismissState) };
                if state.enabled.load(Ordering::Acquire) {
                    Some(Arc::clone(&state.on_dismiss))
                } else {
                    None
                }
            } else {
                None
            };
            // SAFETY: Forward `WM_ACTIVATE` before invoking user callback so Win32 deactivation
            // finishes cleanly even if the callback hides or destroys the window.
            let result = unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) };
            if let Some(on_dismiss) = callback {
                on_dismiss();
            }
            result
        }
        WM_NCDESTROY => {
            // SAFETY: Uninstall subclass cleanly before HWND destruction completes.
            unsafe {
                let _ = RemoveWindowSubclass(hwnd, Some(focus_dismiss_proc), uid_subclass);
            }
            if dw_ref_data != 0 {
                let state_ptr = dw_ref_data as *const FocusDismissState;
                // SAFETY: `state_ptr` was produced by `Arc::into_raw` in `install`.
                let already_detached =
                    unsafe { (*state_ptr).detached.swap(true, Ordering::AcqRel) };
                if !already_detached {
                    // SAFETY: `detached` transitioned `false -> true` exactly once.
                    unsafe {
                        drop(Arc::from_raw(state_ptr));
                    }
                }
            }
            // SAFETY: Forward `WM_NCDESTROY` down the subclass chain.
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        _ => {
            // SAFETY: Forward all other messages untouched.
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
    }
}

// ---------------------------------------------------------------------------
// OutsideClickDismissGuard + PopoverDismissTracker (strict rising-edge SM)
// ---------------------------------------------------------------------------

/// Samples live high-bit physical key state (`0x8000`) for `vk`.
///
/// NEVER checks LSB `0x0001` ("pressed since previous call") which can fire stale events.
#[inline]
fn is_vk_high_bit_down(vk: VIRTUAL_KEY) -> bool {
    // SAFETY: `GetAsyncKeyState` is read-only and thread-safe.
    unsafe { (GetAsyncKeyState(i32::from(vk.0)) as u16 & 0x8000) != 0 }
}

/// Queries the current live physical screen bounding box of `hwnd` via `GetWindowRect`.
pub fn get_window_rect_px(hwnd: isize) -> Option<RectPx> {
    if hwnd == 0 {
        return None;
    }
    let hwnd_win = HWND(hwnd as *mut _);
    let mut rc = RECT::default();
    // SAFETY: `IsWindow` validates `hwnd_win` before calling `GetWindowRect`.
    unsafe {
        if IsWindow(Some(hwnd_win)).as_bool() && GetWindowRect(hwnd_win, &mut rc).is_ok() {
            let rect = RectPx::new(rc.left, rc.top, rc.right, rc.bottom);
            if !rect.is_empty() {
                return Some(rect);
            }
        }
    }
    None
}

/// Converts a logical DIP rectangle (`[x, y, width, height]`) relative to an owner window's
/// physical screen rectangle (`GetWindowRect(owner_hwnd)`) into a physical screen [`RectPx`].
#[inline]
pub fn local_dip_rect_to_screen_px(
    owner_window_rect_px: RectPx,
    local_dip: [f32; 4],
    dpi_scale: f32,
) -> RectPx {
    let local_px = RectPx::from_dip(
        local_dip[0],
        local_dip[1],
        local_dip[2],
        local_dip[3],
        dpi_scale,
    );
    RectPx::new(
        owner_window_rect_px.left + local_px.left,
        owner_window_rect_px.top + local_px.top,
        owner_window_rect_px.left + local_px.right,
        owner_window_rect_px.top + local_px.bottom,
    )
}

/// Pure hit-test helper deciding whether a click at physical screen coordinate `(screen_x, screen_y)`
/// should dismiss a popover bounded by `popover_rect_px` (ignoring clicks inside an optional
/// `grace_rect_px` such as the active MenuBar or Dock trigger button).
#[inline]
pub const fn should_dismiss_outside_click(
    screen_x: i32,
    screen_y: i32,
    popover_rect_px: RectPx,
    grace_rect_px: Option<RectPx>,
) -> bool {
    if popover_rect_px.contains(screen_x, screen_y) {
        return false;
    }
    if let Some(grace) = grace_rect_px
        && grace.contains(screen_x, screen_y)
    {
        return false;
    }
    true
}

/// Pure hit-test helper deciding whether a click at physical screen coordinate `(screen_x, screen_y)`
/// lies strictly outside both `popover_rect_px` and every active trigger button rect in
/// `active_trigger_rects_px`.
#[inline]
pub fn should_dismiss_outside_click_rects(
    screen_x: i32,
    screen_y: i32,
    popover_rect_px: RectPx,
    active_trigger_rects_px: &[RectPx],
) -> bool {
    if popover_rect_px.contains(screen_x, screen_y) {
        return false;
    }
    if active_trigger_rects_px
        .iter()
        .any(|rect| rect.contains(screen_x, screen_y))
    {
        return false;
    }
    true
}

/// Decision returned by [`PopoverDismissTracker::evaluate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopoverDismissAction {
    /// Keep the popover open (still awaiting initial release, no new rising edge, or click
    /// landed inside `PopoverWindow` or its active trigger button).
    KeepOpen,
    /// A new press rising edge landed strictly outside both `PopoverWindow` and its active
    /// trigger button(s).
    Dismiss,
}

/// Strict rising-edge ("release then press again") state machine for `PopoverWindow` dismissal.
///
/// - On open, `wait_initial_release` starts `true` with the live high-bit (`0x8000`) states of
///   `VK_LBUTTON` and `VK_RBUTTON`.
/// - While `wait_initial_release == true`, NEVER dismisses — ONLY when BOTH left and right
///   buttons are observed released (`!left_down && !right_down`) does `wait_initial_release`
///   transition to `false` (syncing `prev_left_down = false`, `prev_right_down = false`).
/// - Once `wait_initial_release == false`, ONLY a genuine new rising edge
///   (`(left_down && !prev_left_down) || (right_down && !prev_right_down)`) tests cursor bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PopoverDismissTracker {
    pub wait_initial_release: bool,
    pub prev_left_down: bool,
    pub prev_right_down: bool,
}

impl PopoverDismissTracker {
    /// Initializes a new tracker on popover open from live high-bit (`0x8000`) button states.
    #[inline]
    pub const fn new(initial_left_down: bool, initial_right_down: bool) -> Self {
        Self {
            wait_initial_release: true,
            prev_left_down: initial_left_down,
            prev_right_down: initial_right_down,
        }
    }

    /// Initializes a new tracker by sampling live `GetAsyncKeyState` high bits (`0x8000` only).
    pub fn from_live_buttons() -> Self {
        Self::new(
            is_vk_high_bit_down(VK_LBUTTON),
            is_vk_high_bit_down(VK_RBUTTON),
        )
    }

    /// Returns `true` while still awaiting full release of the opening press.
    #[inline]
    pub const fn is_waiting_initial_release(&self) -> bool {
        self.wait_initial_release
    }

    /// Evaluates one live button-state observation against `popover_rect_px` and
    /// `active_trigger_rects_px`.
    ///
    /// Pass `cursor_px = Some((x, y))` from physical `GetCursorPos` whenever a rising edge may
    /// occur (or `None` during pure release-sync transitions).
    pub fn evaluate(
        &mut self,
        left_down: bool,
        right_down: bool,
        cursor_px: Option<(i32, i32)>,
        popover_rect_px: RectPx,
        active_trigger_rects_px: &[RectPx],
    ) -> PopoverDismissAction {
        if self.wait_initial_release {
            if !left_down && !right_down {
                self.wait_initial_release = false;
                self.prev_left_down = false;
                self.prev_right_down = false;
            } else {
                self.prev_left_down = left_down;
                self.prev_right_down = right_down;
            }
            return PopoverDismissAction::KeepOpen;
        }

        let rising_edge =
            (left_down && !self.prev_left_down) || (right_down && !self.prev_right_down);
        self.prev_left_down = left_down;
        self.prev_right_down = right_down;

        if !rising_edge {
            return PopoverDismissAction::KeepOpen;
        }

        let Some((screen_x, screen_y)) = cursor_px else {
            return PopoverDismissAction::KeepOpen;
        };

        if should_dismiss_outside_click_rects(
            screen_x,
            screen_y,
            popover_rect_px,
            active_trigger_rects_px,
        ) {
            PopoverDismissAction::Dismiss
        } else {
            PopoverDismissAction::KeepOpen
        }
    }

    /// Convenience wrapper for a single optional active trigger rectangle.
    #[inline]
    pub fn evaluate_single_trigger(
        &mut self,
        left_down: bool,
        right_down: bool,
        cursor_px: Option<(i32, i32)>,
        popover_rect_px: RectPx,
        active_trigger_rect_px: Option<RectPx>,
    ) -> PopoverDismissAction {
        match active_trigger_rect_px {
            Some(trigger) => {
                self.evaluate(left_down, right_down, cursor_px, popover_rect_px, &[trigger])
            }
            None => self.evaluate(left_down, right_down, cursor_px, popover_rect_px, &[]),
        }
    }
}

/// Live HWND and button-geometry target resolved dynamically via `GetWindowRect` on each rising edge.
#[derive(Debug, Clone)]
pub struct PopoverDismissTarget {
    /// `PopoverWindow` HWND queried live via `GetWindowRect` (falls back to `fallback_popover_rect_px`).
    pub popover_hwnd: isize,
    /// Cached physical screen rect used if `popover_hwnd == 0` or `GetWindowRect` fails.
    pub fallback_popover_rect_px: RectPx,
    /// `MenuBar` or `Dock` HWND queried live via `GetWindowRect` to compute active trigger screen rects.
    pub trigger_owner_hwnd: isize,
    /// Active trigger button rect(s) in `trigger_owner_hwnd`'s logical DIPs (`[x, y, w, h]`).
    pub trigger_local_rects_dip: Vec<[f32; 4]>,
    /// Cached physical screen trigger rect(s) used when `trigger_owner_hwnd == 0` or `GetWindowRect` fails.
    pub fallback_trigger_rects_px: Vec<RectPx>,
}

impl PopoverDismissTarget {
    /// Creates a fallback-only target from static physical rectangles (useful in unit tests).
    pub fn from_rects(popover_rect_px: RectPx, grace_rect_px: Option<RectPx>) -> Self {
        Self {
            popover_hwnd: 0,
            fallback_popover_rect_px: popover_rect_px,
            trigger_owner_hwnd: 0,
            trigger_local_rects_dip: Vec::new(),
            fallback_trigger_rects_px: grace_rect_px.into_iter().collect(),
        }
    }

    /// Resolves live physical screen rects from `GetWindowRect(popover_hwnd)` and
    /// `GetWindowRect(trigger_owner_hwnd)` with safe fallbacks.
    pub fn resolve_physical_rects(&self) -> (RectPx, Vec<RectPx>) {
        let popover_rect =
            get_window_rect_px(self.popover_hwnd).unwrap_or(self.fallback_popover_rect_px);

        let trigger_rects = if !self.trigger_local_rects_dip.is_empty()
            && let Some(owner_rect) = get_window_rect_px(self.trigger_owner_hwnd)
        {
            let scale = get_hwnd_dpi_scale(self.trigger_owner_hwnd);
            self.trigger_local_rects_dip
                .iter()
                .map(|&local_dip| local_dip_rect_to_screen_px(owner_rect, local_dip, scale))
                .collect()
        } else {
            self.fallback_trigger_rects_px.clone()
        };

        (popover_rect, trigger_rects)
    }
}

struct OutsideHookShared {
    target: RwLock<PopoverDismissTarget>,
    dismissed: AtomicBool,
    stopped: AtomicBool,
    alt_down: AtomicBool,
    paused: Arc<AtomicBool>,
    rearm_generation: AtomicUsize,
    rearm_left_down: AtomicBool,
    rearm_right_down: AtomicBool,
}

impl OutsideHookShared {
    fn request_rearm(&self) {
        let left = is_vk_high_bit_down(VK_LBUTTON);
        let right = is_vk_high_bit_down(VK_RBUTTON);
        self.rearm_left_down.store(left, Ordering::Release);
        self.rearm_right_down.store(right, Ordering::Release);
        self.rearm_generation.fetch_add(1, Ordering::AcqRel);
    }
}

/// Options configuring [`OutsideClickDismissGuard::start_with_callbacks`].
#[derive(Clone)]
pub struct OutsideClickDismissOptions {
    /// Dismiss when `Escape` is pressed (`true` by default).
    pub dismiss_on_escape: bool,
    /// Start with outside-click trigger checks paused (`false` by default).
    pub initially_paused: bool,
    /// Optional callback notified immediately whenever `VK_MENU` (`Alt`) state changes while
    /// the popover is open so live Option/Alt alternate menu labels refresh instantaneously.
    pub on_alt_changed: Option<Arc<dyn Fn(bool) + Send + Sync>>,
}

impl Default for OutsideClickDismissOptions {
    fn default() -> Self {
        Self {
            dismiss_on_escape: true,
            initially_paused: false,
            on_alt_changed: None,
        }
    }
}

struct HookThreadContext {
    thread_id: u32,
    shared: Arc<OutsideHookShared>,
    tracker: RefCell<PopoverDismissTracker>,
    dismiss_on_escape: bool,
    /// Guards against the brief (<1ms) window where `WH_MOUSE_LL` delivers `WM_*BUTTONDOWN`
    /// slightly before Windows updates `GetAsyncKeyState` high bit. Cleared as soon as
    /// `GetAsyncKeyState` confirms down, `WM_*BUTTONUP` arrives, or one poll interval elapses.
    pending_hook_left: std::cell::Cell<bool>,
    pending_hook_right: std::cell::Cell<bool>,
    /// Optional pending Alt (`VK_MENU`) transition reported by `WH_KEYBOARD_LL`.
    pending_hook_alt: std::cell::Cell<Option<bool>>,
    /// Tracks the latest `shared.rearm_generation` already applied to `tracker`.
    last_rearm_gen: std::cell::Cell<usize>,
}

thread_local! {
    static HOOK_THREAD_CTX: RefCell<Option<HookThreadContext>> = const { RefCell::new(None) };
}

fn sync_rearm_if_needed(ctx: &HookThreadContext) {
    let rearm_gen = ctx.shared.rearm_generation.load(Ordering::Acquire);
    if rearm_gen != ctx.last_rearm_gen.replace(rearm_gen) {
        let left = ctx.shared.rearm_left_down.load(Ordering::Acquire);
        let right = ctx.shared.rearm_right_down.load(Ordering::Acquire);
        ctx.pending_hook_left.set(false);
        ctx.pending_hook_right.set(false);
        let mut tracker = ctx.tracker.borrow_mut();
        *tracker = PopoverDismissTracker::new(left, right);
        if !left && !right {
            let _ = tracker.evaluate(false, false, None, RectPx::default(), &[]);
        }
    }
}

/// On-demand low-level input hook guard that dismisses a non-activating `PopoverWindow` strictly
/// on a post-release rising-edge press outside its physical `GetWindowRect` and outside its active
/// trigger button's physical screen rect, or on `Escape`, and optionally tracks live `VK_MENU`
/// (`Alt`) transitions for alternate menu labels.
///
/// Spawned strictly while a popover is visible and immediately unhooked + joined on `Drop`,
/// incurring **0% idle hook/CPU cost** when no popover is open.
pub struct OutsideClickDismissGuard {
    thread_id: u32,
    shared: Arc<OutsideHookShared>,
    paused: Arc<AtomicBool>,
    join_handle: Option<JoinHandle<()>>,
}

impl OutsideClickDismissGuard {
    /// Installs an active `WH_MOUSE_LL` + `WH_KEYBOARD_LL` (`VK_ESCAPE`) dismiss guard for the
    /// popover at `popover_rect_px`, ignoring clicks inside optional `grace_rect_px`.
    pub fn start(
        popover_rect_px: RectPx,
        grace_rect_px: Option<RectPx>,
        on_dismiss: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self> {
        Self::start_for_target(
            PopoverDismissTarget::from_rects(popover_rect_px, grace_rect_px),
            true,
            on_dismiss,
        )
    }

    /// Installs an active `WH_MOUSE_LL` dismiss guard, optionally also watching `VK_ESCAPE` via
    /// `WH_KEYBOARD_LL`.
    pub fn start_with_options(
        popover_rect_px: RectPx,
        grace_rect_px: Option<RectPx>,
        dismiss_on_escape: bool,
        on_dismiss: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self> {
        Self::start_for_target(
            PopoverDismissTarget::from_rects(popover_rect_px, grace_rect_px),
            dismiss_on_escape,
            on_dismiss,
        )
    }

    /// Installs an active dismiss guard backed by live `GetWindowRect(popover_hwnd)` and
    /// `GetWindowRect(trigger_owner_hwnd)` queries and a strict [`PopoverDismissTracker`].
    pub fn start_for_target(
        target: PopoverDismissTarget,
        dismiss_on_escape: bool,
        on_dismiss: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self> {
        Self::start_with_callbacks(
            target,
            OutsideClickDismissOptions {
                dismiss_on_escape,
                initially_paused: false,
                on_alt_changed: None,
            },
            on_dismiss,
        )
    }

    /// Installs an active dismiss guard with full [`OutsideClickDismissOptions`], including live
    /// `VK_MENU` (`Alt`) change notifications while `PopoverWindow` is open.
    pub fn start_with_callbacks(
        target: PopoverDismissTarget,
        options: OutsideClickDismissOptions,
        on_dismiss: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self> {
        // Sample live high-bit (`0x8000`) states synchronously on open BEFORE spawning the hook
        // thread so fast opening presses are captured accurately.
        let initial_tracker = PopoverDismissTracker::from_live_buttons();
        let initial_alt = is_vk_high_bit_down(VK_MENU);
        let paused = Arc::new(AtomicBool::new(options.initially_paused));

        let shared = Arc::new(OutsideHookShared {
            target: RwLock::new(target),
            dismissed: AtomicBool::new(false),
            stopped: AtomicBool::new(false),
            alt_down: AtomicBool::new(initial_alt),
            paused: Arc::clone(&paused),
            rearm_generation: AtomicUsize::new(0),
            rearm_left_down: AtomicBool::new(false),
            rearm_right_down: AtomicBool::new(false),
        });
        let thread_shared = Arc::clone(&shared);
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<u32>>(1);

        let join_handle = thread::Builder::new()
            .name("shell-popover-dismiss-hook".to_string())
            .spawn(move || {
                run_dismiss_hook_thread(
                    thread_shared,
                    initial_tracker,
                    initial_alt,
                    options,
                    on_dismiss,
                    ready_tx,
                );
            })
            .map_err(|e| {
                CompositorError::win32("spawn(OutsideClickDismissGuard)", e.to_string())
            })?;

        match ready_rx.recv() {
            Ok(Ok(thread_id)) => Ok(Self {
                thread_id,
                shared,
                paused,
                join_handle: Some(join_handle),
            }),
            Ok(Err(err)) => {
                let _ = join_handle.join();
                Err(err)
            }
            Err(_) => {
                let _ = join_handle.join();
                Err(CompositorError::win32(
                    "OutsideClickDismissGuard",
                    "hook thread exited before initialization completed",
                ))
            }
        }
    }

    /// Returns `true` if `VK_MENU` (`Alt`) is currently held down as observed by the guard.
    pub fn is_alt_down(&self) -> bool {
        self.shared.alt_down.load(Ordering::Acquire)
    }

    /// Atomically updates the active popover and optional grace rectangles without reinstalling
    /// the hook (e.g., when a popover dynamically resizes while open).
    pub fn update_rects(&self, popover_rect_px: RectPx, grace_rect_px: Option<RectPx>) {
        let mut guard = self
            .shared
            .target
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.fallback_popover_rect_px = popover_rect_px;
        guard.fallback_trigger_rects_px = grace_rect_px.into_iter().collect();
    }

    /// Atomically replaces the full [`PopoverDismissTarget`] without reinstalling the hook.
    pub fn update_target(&self, target: PopoverDismissTarget) {
        let mut guard = self
            .shared
            .target
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = target;
    }

    /// Returns `true` if an outside click or `Escape` key press has already triggered dismissal.
    pub fn is_dismissed(&self) -> bool {
        self.shared.dismissed.load(Ordering::Acquire)
    }

    /// Pauses or resumes outside-click trigger checks (e.g. during active slider or menu drag).
    ///
    /// When unpausing (`true -> false`), samples live mouse-button state and re-arms
    /// [`PopoverDismissTracker`] so a button held during drag and released outside never misfires
    /// a stale outside dismiss.
    pub fn set_paused(&self, paused: bool) {
        if paused {
            self.paused.store(true, Ordering::Release);
            return;
        }
        if self.paused.load(Ordering::Acquire) {
            self.shared.request_rearm();
            if self.paused.swap(false, Ordering::AcqRel) {
                // SAFETY: `self.thread_id` had its message queue initialized via
                // `PeekMessageW` before `start_with_callbacks()` returned.
                unsafe {
                    let _ = PostThreadMessageW(
                        self.thread_id,
                        WM_SYNC_BUTTON_STATE,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
        }
    }

    /// Returns `true` if outside-click trigger checks are currently paused.
    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Acquire)
    }
}

impl Drop for OutsideClickDismissGuard {
    fn drop(&mut self) {
        self.shared.stopped.store(true, Ordering::Release);
        // SAFETY: `self.thread_id` had its message queue initialized via `PeekMessageW` before
        // `start()` returned.
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        if let Some(handle) = self.join_handle.take()
            && handle.thread().id() != thread::current().id()
        {
            let _ = handle.join();
        }
    }
}

fn query_live_cursor_px() -> Option<(i32, i32)> {
    let mut pt = POINT::default();
    // SAFETY: `GetCursorPos` writes physical screen coordinates into `pt`.
    if unsafe { GetCursorPos(&mut pt) }.is_ok() {
        Some((pt.x, pt.y))
    } else {
        None
    }
}

/// RAII guard for a Win32 hook handle (`HHOOK`) that unconditionally unhooks on drop.
struct OwnedHook(HHOOK);

impl OwnedHook {
    /// Installs a Win32 hook via `SetWindowsHookExW` and owns its handle until drop.
    unsafe fn install(
        id_hook: WINDOWS_HOOK_ID,
        lpfn: HOOKPROC,
        context: &'static str,
    ) -> Result<Self> {
        // SAFETY: Caller supplies a valid Win32 hook ID and matching callback procedure.
        unsafe { SetWindowsHookExW(id_hook, lpfn, None, 0) }
            .map(Self)
            .map_err(|err| CompositorError::win32(context, err.to_string()))
    }
}

impl Drop for OwnedHook {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: `self.0` was installed on this thread via `SetWindowsHookExW` and is
            // unhooked exactly once here.
            unsafe {
                let _ = UnhookWindowsHookEx(self.0);
            }
        }
    }
}

/// RAII guard clearing `HOOK_THREAD_CTX` after all installed hooks have been unhooked.
struct HookThreadCtxGuard;

impl Drop for HookThreadCtxGuard {
    fn drop(&mut self) {
        let _ = HOOK_THREAD_CTX.try_with(|cell| *cell.borrow_mut() = None);
    }
}

fn run_dismiss_hook_thread(
    shared: Arc<OutsideHookShared>,
    initial_tracker: PopoverDismissTracker,
    initial_alt: bool,
    options: OutsideClickDismissOptions,
    on_dismiss: Arc<dyn Fn() + Send + Sync>,
    ready_tx: mpsc::SyncSender<Result<u32>>,
) {
    // SAFETY: Win32 thread-local message pump and low-level hook installation/teardown.
    unsafe {
        let thread_id = GetCurrentThreadId();
        // Force creation of this thread's Win32 message queue before exposing `thread_id`.
        let mut msg = MSG::default();
        let _ = PeekMessageW(&mut msg, None, WM_USER, WM_USER, PM_NOREMOVE);

        let install_key_hook = options.dismiss_on_escape || options.on_alt_changed.is_some();

        HOOK_THREAD_CTX.with(|cell| {
            *cell.borrow_mut() = Some(HookThreadContext {
                thread_id,
                shared: Arc::clone(&shared),
                tracker: RefCell::new(initial_tracker),
                dismiss_on_escape: options.dismiss_on_escape,
                pending_hook_left: std::cell::Cell::new(false),
                pending_hook_right: std::cell::Cell::new(false),
                pending_hook_alt: std::cell::Cell::new(None),
                last_rearm_gen: std::cell::Cell::new(0),
            });
        });
        // Declared before hooks so drop order is strictly `_key_hook` -> `_mouse_hook` ->
        // `_ctx_guard`, guaranteeing zero leaks and zero callbacks against a cleared context.
        let _ctx_guard = HookThreadCtxGuard;

        let _mouse_hook = match OwnedHook::install(
            WH_MOUSE_LL,
            Some(low_level_mouse_proc),
            "SetWindowsHookExW(WH_MOUSE_LL)",
        ) {
            Ok(hook) => hook,
            Err(err) => {
                drop(_ctx_guard);
                let _ = ready_tx.send(Err(err));
                return;
            }
        };

        let _key_hook: Option<OwnedHook> = if install_key_hook {
            match OwnedHook::install(
                WH_KEYBOARD_LL,
                Some(low_level_keyboard_proc),
                "SetWindowsHookExW(WH_KEYBOARD_LL)",
            ) {
                Ok(hook) => Some(hook),
                Err(err) => {
                    drop(_mouse_hook);
                    drop(_ctx_guard);
                    let _ = ready_tx.send(Err(err));
                    return;
                }
            }
        } else {
            None
        };

        if ready_tx.send(Ok(thread_id)).is_err() {
            return;
        }

        // Immediate tick-0 button sync: if opened after button release (e.g. Dock right-click
        // `on_secondary_press`), transition `wait_initial_release: true -> false` cleanly before
        // blocking, without ever dismissing.
        HOOK_THREAD_CTX.with(|cell| {
            if let Some(ctx) = cell.borrow().as_ref() {
                let left_down = is_vk_high_bit_down(VK_LBUTTON);
                let right_down = is_vk_high_bit_down(VK_RBUTTON);
                let mut tracker = ctx.tracker.borrow_mut();
                let _ = tracker.evaluate(left_down, right_down, None, RectPx::default(), &[]);
            }
        });

        let mut fired_callback = false;
        let mut quit = false;
        let mut last_alt = initial_alt;

        while !quit && !shared.stopped.load(Ordering::Acquire) {
            let _ = MsgWaitForMultipleObjects(None, false, 16, QS_ALLINPUT);
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    quit = true;
                    break;
                }
                if msg.message == WM_DISMISS_TRIGGERED
                    && !fired_callback
                    && !shared.stopped.load(Ordering::Acquire)
                {
                    fired_callback = true;
                    on_dismiss();
                }
                if msg.message == WM_ALT_STATE_CHANGED
                    && !shared.stopped.load(Ordering::Acquire)
                {
                    let alt_now = HOOK_THREAD_CTX.with(|cell| {
                        cell.borrow()
                            .as_ref()
                            .and_then(|ctx| ctx.pending_hook_alt.take())
                            .unwrap_or_else(|| is_vk_high_bit_down(VK_MENU))
                    });
                    if alt_now != last_alt {
                        last_alt = alt_now;
                        shared.alt_down.store(alt_now, Ordering::Release);
                        if let Some(ref on_alt) = options.on_alt_changed {
                            on_alt(alt_now);
                        }
                    }
                }
                // `WM_SYNC_BUTTON_STATE` intentionally wakes the loop to sample live key state below.
            }

            if quit || fired_callback || shared.stopped.load(Ordering::Acquire) {
                continue;
            }

            // Poll `GetAsyncKeyState(VK_MENU)` on every wakeup/tick as a fail-safe so Alt release
            // outside hook focus or initial held-Alt state never stays stale.
            let async_alt = is_vk_high_bit_down(VK_MENU);
            if async_alt != last_alt {
                last_alt = async_alt;
                shared.alt_down.store(async_alt, Ordering::Release);
                if let Some(ref on_alt) = options.on_alt_changed {
                    on_alt(async_alt);
                }
            }

            let should_fire = HOOK_THREAD_CTX.with(|cell| {
                let borrow = cell.borrow();
                let Some(ctx) = borrow.as_ref() else {
                    return false;
                };
                if ctx.shared.dismissed.load(Ordering::Acquire) {
                    return false;
                }
                sync_rearm_if_needed(ctx);
                if ctx.shared.paused.load(Ordering::Acquire) {
                    ctx.pending_hook_left.set(false);
                    ctx.pending_hook_right.set(false);
                    return false;
                }

                let async_left = is_vk_high_bit_down(VK_LBUTTON);
                let async_right = is_vk_high_bit_down(VK_RBUTTON);

                // Reconcile the sub-ms lag where `WH_MOUSE_LL` observed DOWN just before
                // `GetAsyncKeyState` updated; clear pending flag after one check either way.
                let left_down = if async_left {
                    ctx.pending_hook_left.set(false);
                    true
                } else {
                    ctx.pending_hook_left.replace(false)
                };
                let right_down = if async_right {
                    ctx.pending_hook_right.set(false);
                    true
                } else {
                    ctx.pending_hook_right.replace(false)
                };

                let mut tracker = ctx.tracker.borrow_mut();
                let needs_hit_test = !tracker.is_waiting_initial_release()
                    && ((left_down && !tracker.prev_left_down)
                        || (right_down && !tracker.prev_right_down));

                let action = if needs_hit_test {
                    let cursor_px = query_live_cursor_px();
                    if let Ok(target) = ctx.shared.target.try_read() {
                        let (popover_rect, trigger_rects) = target.resolve_physical_rects();
                        tracker.evaluate(
                            left_down,
                            right_down,
                            cursor_px,
                            popover_rect,
                            &trigger_rects,
                        )
                    } else {
                        tracker.evaluate(left_down, right_down, None, RectPx::default(), &[])
                    }
                } else {
                    tracker.evaluate(left_down, right_down, None, RectPx::default(), &[])
                };

                action == PopoverDismissAction::Dismiss
                    && !ctx.shared.dismissed.swap(true, Ordering::AcqRel)
            });

            if should_fire {
                fired_callback = true;
                on_dismiss();
            }
        }
    }
}

unsafe extern "system" fn low_level_mouse_proc(
    ncode: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if ncode >= 0 {
        let msg = wparam.0 as u32;
        if msg == WM_LBUTTONUP || msg == WM_RBUTTONUP {
            HOOK_THREAD_CTX.with(|cell| {
                if let Some(ctx) = cell.borrow().as_ref()
                    && !ctx.shared.stopped.load(Ordering::Acquire)
                {
                    sync_rearm_if_needed(ctx);
                    if msg == WM_LBUTTONUP {
                        ctx.pending_hook_left.set(false);
                    } else {
                        ctx.pending_hook_right.set(false);
                    }
                    if !ctx.shared.paused.load(Ordering::Acquire) {
                        // Wake our own hook loop right after `CallNextHookEx` finishes so
                        // `GetAsyncKeyState` is sampled cleanly after the OS updates button state.
                        // SAFETY: Non-blocking post to our own hook thread queue.
                        unsafe {
                            let _ = PostThreadMessageW(
                                ctx.thread_id,
                                WM_SYNC_BUTTON_STATE,
                                WPARAM(0),
                                LPARAM(0),
                            );
                        }
                    }
                }
            });
        } else if (msg == WM_LBUTTONDOWN || msg == WM_RBUTTONDOWN) && lparam.0 != 0 {
            // SAFETY: For `WH_MOUSE_LL` with `ncode >= 0`, `lparam` points to `MSLLHOOKSTRUCT`.
            let hook_pt = unsafe { (*(lparam.0 as *const MSLLHOOKSTRUCT)).pt };
            HOOK_THREAD_CTX.with(|cell| {
                if let Some(ctx) = cell.borrow().as_ref()
                    && !ctx.shared.stopped.load(Ordering::Acquire)
                    && !ctx.shared.dismissed.load(Ordering::Acquire)
                {
                    sync_rearm_if_needed(ctx);
                    if ctx.shared.paused.load(Ordering::Acquire) {
                        return;
                    }
                    let mut tracker = ctx.tracker.borrow_mut();
                    // NEVER allow outside-click dismissal while awaiting initial release!
                    if tracker.is_waiting_initial_release() {
                        if msg == WM_LBUTTONDOWN {
                            tracker.prev_left_down = true;
                        } else {
                            tracker.prev_right_down = true;
                        }
                        return;
                    }

                    let next_left = if msg == WM_LBUTTONDOWN {
                        ctx.pending_hook_left.set(true);
                        true
                    } else {
                        tracker.prev_left_down
                    };
                    let next_right = if msg == WM_RBUTTONDOWN {
                        ctx.pending_hook_right.set(true);
                        true
                    } else {
                        tracker.prev_right_down
                    };

                    let cursor_px = query_live_cursor_px().or(Some((hook_pt.x, hook_pt.y)));
                    let action = if let Ok(target) = ctx.shared.target.try_read() {
                        let (popover_rect, trigger_rects) = target.resolve_physical_rects();
                        tracker.evaluate(
                            next_left,
                            next_right,
                            cursor_px,
                            popover_rect,
                            &trigger_rects,
                        )
                    } else {
                        PopoverDismissAction::KeepOpen
                    };

                    if action == PopoverDismissAction::Dismiss
                        && !ctx.shared.dismissed.swap(true, Ordering::AcqRel)
                    {
                        // SAFETY: Non-blocking post to our own hook thread so user callback runs
                        // outside the OS low-level hook callback.
                        unsafe {
                            let _ = PostThreadMessageW(
                                ctx.thread_id,
                                WM_DISMISS_TRIGGERED,
                                WPARAM(0),
                                LPARAM(0),
                            );
                        }
                    }
                }
            });
        }
    }
    // SAFETY: Always pass through immediately so system mouse input never lags.
    unsafe { CallNextHookEx(None, ncode, wparam, lparam) }
}

unsafe extern "system" fn low_level_keyboard_proc(
    ncode: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if ncode >= 0 && lparam.0 != 0 {
        let msg = wparam.0 as u32;
        // SAFETY: For `WH_KEYBOARD_LL` with `ncode >= 0`, `lparam` points to `KBDLLHOOKSTRUCT`.
        let vk = unsafe { (*(lparam.0 as *const KBDLLHOOKSTRUCT)).vkCode };
        let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        let is_up = msg == WM_KEYUP || msg == WM_SYSKEYUP;

        if is_down && vk == u32::from(VK_ESCAPE.0) {
            HOOK_THREAD_CTX.with(|cell| {
                if let Some(ctx) = cell.borrow().as_ref()
                    && ctx.dismiss_on_escape
                    && !ctx.shared.stopped.load(Ordering::Acquire)
                    && !ctx.shared.dismissed.swap(true, Ordering::AcqRel)
                {
                    // SAFETY: Non-blocking post to our own hook thread.
                    unsafe {
                        let _ = PostThreadMessageW(
                            ctx.thread_id,
                            WM_DISMISS_TRIGGERED,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
            });
        } else if (is_down || is_up)
            && (vk == u32::from(VK_MENU.0)
                || vk == u32::from(VK_LMENU.0)
                || vk == u32::from(VK_RMENU.0))
        {
            let next_alt = if is_down {
                true
            } else if vk == u32::from(VK_LMENU.0) {
                is_vk_high_bit_down(VK_RMENU)
            } else if vk == u32::from(VK_RMENU.0) {
                is_vk_high_bit_down(VK_LMENU)
            } else {
                false
            };
            HOOK_THREAD_CTX.with(|cell| {
                if let Some(ctx) = cell.borrow().as_ref()
                    && !ctx.shared.stopped.load(Ordering::Acquire)
                {
                    ctx.pending_hook_alt.set(Some(next_alt));
                    unsafe {
                        let _ = PostThreadMessageW(
                            ctx.thread_id,
                            WM_ALT_STATE_CHANGED,
                            WPARAM(usize::from(next_alt)),
                            LPARAM(0),
                        );
                    }
                }
            });
        }
    }
    // SAFETY: Always pass through immediately so system keyboard input never lags.
    unsafe { CallNextHookEx(None, ncode, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popover_rect_below_menubar_normal_and_edge_clamping() {
        let monitor = MonitorBoundsPx::new(0, 0, 1920, 1080);

        // Normal placement below 28 DIP MenuBar at 1.0x DPI.
        let r = compute_popover_rect_px(
            PopoverAnchor::BelowMenuBar {
                anchor_x_dip: 140.0,
                menubar_height_dip: 28.0,
            },
            (240.0, 320.0),
            monitor,
            1.0,
        );
        assert_eq!(r, RectPx::new(140, 34, 380, 354));

        // Left-edge clamp: anchor near 0 clamps to 6 DIP margin.
        let left_clamped = compute_popover_rect_px(
            PopoverAnchor::BelowMenuBar {
                anchor_x_dip: -50.0,
                menubar_height_dip: 28.0,
            },
            (220.0, 180.0),
            monitor,
            1.5,
        );
        // 6 DIP * 1.5 = 9 px margin; 220 * 1.5 = 330 px wide.
        assert_eq!(left_clamped.left, 9);
        assert_eq!(left_clamped.width(), 330);

        // Right-edge clamp: anchor near right monitor edge pulls popover left to keep 6 DIP margin.
        let right_clamped = compute_popover_rect_px(
            PopoverAnchor::BelowMenuBar {
                anchor_x_dip: 1850.0,
                menubar_height_dip: 28.0,
            },
            (300.0, 200.0),
            monitor,
            1.0,
        );
        assert_eq!(right_clamped.right, 1920 - 6);
        assert_eq!(right_clamped.left, 1920 - 6 - 300);

        // Bottom-edge clamp: oversized height pulls top up so bottom stays inside 6 DIP margin.
        let bottom_clamped = compute_popover_rect_px(
            PopoverAnchor::BelowMenuBar {
                anchor_x_dip: 200.0,
                menubar_height_dip: 900.0,
            },
            (260.0, 300.0),
            monitor,
            1.0,
        );
        assert_eq!(bottom_clamped.bottom, 1080 - 6);
        assert_eq!(bottom_clamped.top, 1080 - 6 - 300);
    }

    #[test]
    fn popover_rect_above_dock_centered_and_clamped() {
        let monitor = MonitorBoundsPx::new(0, 0, 2560, 1440);

        // Centered above Dock icon at 1.5x DPI.
        let r = compute_popover_rect_px(
            PopoverAnchor::AboveDock {
                anchor_x_dip: 800.0,
                dock_top_y_dip: 890.0,
            },
            (200.0, 160.0),
            monitor,
            1.5,
        );
        // center_x = 1200, w = 300 -> left = 1050, right = 1350.
        // dock_top = 1335, gap = 9, h = 240 -> top = 1086, bottom = 1326.
        assert_eq!(r, RectPx::new(1050, 1086, 1350, 1326));

        // Top-edge clamp when dock_top_y_dip is very small.
        let top_clamped = compute_popover_rect_px(
            PopoverAnchor::AboveDock {
                anchor_x_dip: 800.0,
                dock_top_y_dip: 40.0,
            },
            (200.0, 300.0),
            monitor,
            1.0,
        );
        assert_eq!(top_clamped.top, 6);
        assert_eq!(top_clamped.bottom, 306);

        // Left-edge clamp when icon is near left monitor edge.
        let left_clamped = compute_popover_rect_px(
            PopoverAnchor::AboveDock {
                anchor_x_dip: 20.0,
                dock_top_y_dip: 890.0,
            },
            (220.0, 140.0),
            monitor,
            1.0,
        );
        assert_eq!(left_clamped.left, 6);
    }

    #[test]
    fn popover_rect_top_right_and_negative_monitor_origin() {
        let monitor = MonitorBoundsPx::new(-1920, 0, 0, 1080);

        // TopRight with 10 DIP right margin on secondary left monitor.
        let r = compute_popover_rect_px(
            PopoverAnchor::TopRight {
                margin_right_dip: 10.0,
                menubar_height_dip: 28.0,
            },
            (300.0, 420.0),
            monitor,
            1.0,
        );
        assert_eq!(r, RectPx::new(-310, 34, -10, 454));

        // Right margin smaller than 6 DIP clamps to 6 DIP margin.
        let clamped = compute_popover_rect_px(
            PopoverAnchor::TopRight {
                margin_right_dip: 0.0,
                menubar_height_dip: 28.0,
            },
            (300.0, 420.0),
            monitor,
            1.0,
        );
        assert_eq!(clamped.right, -6);
        assert_eq!(clamped.left, -306);
    }

    #[test]
    fn spotlight_rect_centers_horizontally_at_20_percent_from_top() {
        let monitor = MonitorBoundsPx::new(0, 0, 1920, 1080);
        let r = compute_spotlight_rect_px((620.0, 460.0), monitor, 1.0);
        assert_eq!(r.left, (1920 - 620) / 2);
        assert_eq!(r.right, r.left + 620);
        assert_eq!(r.top, 216); // 20% of 1080 = 216
        assert_eq!(r.bottom, 216 + 460);

        // HiDPI 1.5x on 2560x1440.
        let hi = MonitorBoundsPx::new(0, 0, 2560, 1440);
        let r_hi = compute_spotlight_rect_px((620.0, 400.0), hi, 1.5);
        assert_eq!(r_hi.width(), 930);
        assert_eq!(r_hi.height(), 600);
        assert_eq!(r_hi.left, (2560 - 930) / 2);
        assert_eq!(r_hi.top, 288); // 20% of 1440 = 288

        // Tall Spotlight on a short screen clamps cleanly to bottom margin.
        let short = MonitorBoundsPx::new(0, 0, 1280, 600);
        let r_short = compute_spotlight_rect_px((620.0, 520.0), short, 1.0);
        assert_eq!(r_short.bottom, 600 - 6);
        assert_eq!(r_short.top, 600 - 6 - 520);
    }

    #[test]
    fn popover_and_spotlight_px_sizes_match_rune_round_at_fractional_scales() {
        let monitor = MonitorBoundsPx::new(0, 0, 2560, 1440);
        let scales = [1.0_f32, 1.25, 1.5, 1.75, 2.0];
        let sizes = [
            (225.0_f32, 212.0_f32),
            (388.0, 294.0),
            (320.0, 338.0),
            (680.0, 52.0),
        ];

        for s in scales {
            for (w, h) in sizes {
                let pop = compute_popover_rect_px(
                    PopoverAnchor::BelowMenuBar {
                        anchor_x_dip: 100.0,
                        menubar_height_dip: 28.0,
                    },
                    (w, h),
                    monitor,
                    s,
                );
                assert_eq!(pop.width(), (w * s).round() as i32, "popover w @ {s}");
                assert_eq!(pop.height(), (h * s).round() as i32, "popover h @ {s}");

                let spot = compute_spotlight_rect_px((w, h), monitor, s);
                assert_eq!(spot.width(), (w * s).round() as i32, "spotlight w @ {s}");
                assert_eq!(spot.height(), (h * s).round() as i32, "spotlight h @ {s}");
            }
        }

        // Explicitly verify 225 DIP at 125% rounds to 281 px (matching Rune's swapchain rounding, not 282 ceil).
        let exact = compute_popover_rect_px(
            PopoverAnchor::BelowMenuBar {
                anchor_x_dip: 100.0,
                menubar_height_dip: 28.0,
            },
            (225.0, 212.0),
            monitor,
            1.25,
        );
        assert_eq!(exact.width(), 281);
    }

    #[test]
    fn outside_click_predicate_respects_popover_and_grace_rect() {
        let popover = RectPx::new(100, 34, 400, 454);
        let trigger = RectPx::new(100, 0, 180, 28);

        // Inside popover -> never dismiss.
        assert!(!should_dismiss_outside_click(100, 34, popover, Some(trigger)));
        assert!(!should_dismiss_outside_click(250, 200, popover, Some(trigger)));

        // Inside trigger grace rect -> ignore so button toggle doesn't immediately reopen.
        assert!(!should_dismiss_outside_click(140, 14, popover, Some(trigger)));

        // Outside both -> dismiss!
        assert!(should_dismiss_outside_click(50, 200, popover, Some(trigger)));
        assert!(should_dismiss_outside_click(250, 14, popover, Some(trigger)));
        assert!(should_dismiss_outside_click(400, 200, popover, None));
    }

    #[test]
    fn primary_monitor_bounds_are_valid() {
        let bounds = get_primary_monitor_bounds_px();
        assert!(!bounds.is_empty(), "monitor bounds should be non-empty: {bounds:?}");
        assert!(bounds.width() > 0 && bounds.height() > 0);
    }

    #[test]
    fn live_hwnd_configure_popover_and_spotlight_styles() {
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, GWL_EXSTYLE, GWL_STYLE, GetWindowLongPtrW,
            WS_CAPTION, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
            WS_OVERLAPPEDWINDOW, WS_POPUP, WS_VISIBLE,
        };
        use windows_core::w;

        let create_temp = || unsafe {
            let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
            CreateWindowExW(
                WS_EX_APPWINDOW,
                w!("STATIC"),
                w!("shell-compositor-test-style"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                320,
                240,
                None,
                None,
                Some(hinstance.into()),
                None,
            )
            .expect("CreateWindowExW")
        };

        // Popover: WS_POPUP, NOT visible, TOPMOST | TOOLWINDOW | NOACTIVATE, no APPWINDOW.
        let pop_hwnd = create_temp();
        configure_popover_window(pop_hwnd.0 as isize).expect("configure_popover_window");
        unsafe {
            let style = GetWindowLongPtrW(pop_hwnd, GWL_STYLE) as u32;
            let ex = GetWindowLongPtrW(pop_hwnd, GWL_EXSTYLE) as u32;
            assert_ne!(style & WS_POPUP.0, 0);
            assert_eq!(style & WS_VISIBLE.0, 0);
            assert_eq!(style & WS_CAPTION.0, 0);
            assert_ne!(ex & WS_EX_TOPMOST.0, 0);
            assert_ne!(ex & WS_EX_TOOLWINDOW.0, 0);
            assert_ne!(ex & WS_EX_NOACTIVATE.0, 0);
            assert_eq!(ex & WS_EX_APPWINDOW.0, 0);
            let _ = DestroyWindow(pop_hwnd);
        }

        // Spotlight: WS_POPUP, NOT visible, TOPMOST | TOOLWINDOW, NO WS_EX_NOACTIVATE!
        let spot_hwnd = create_temp();
        // Pre-set WS_EX_NOACTIVATE to verify configure_spotlight_window strips it.
        configure_popover_window(spot_hwnd.0 as isize).expect("pre-configure");
        configure_spotlight_window(spot_hwnd.0 as isize).expect("configure_spotlight_window");
        unsafe {
            let style = GetWindowLongPtrW(spot_hwnd, GWL_STYLE) as u32;
            let ex = GetWindowLongPtrW(spot_hwnd, GWL_EXSTYLE) as u32;
            assert_ne!(style & WS_POPUP.0, 0);
            assert_eq!(style & WS_VISIBLE.0, 0);
            assert_ne!(ex & WS_EX_TOPMOST.0, 0);
            assert_ne!(ex & WS_EX_TOOLWINDOW.0, 0);
            assert_eq!(
                ex & WS_EX_NOACTIVATE.0,
                0,
                "Spotlight must strip WS_EX_NOACTIVATE for keyboard input"
            );
            assert_eq!(ex & WS_EX_APPWINDOW.0, 0);
            let _ = DestroyWindow(spot_hwnd);
        }
    }

    #[test]
    fn live_hwnd_focus_dismiss_subclass_triggers_on_wa_inactive_and_tears_down_cleanly() {
        use std::sync::atomic::AtomicUsize;
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, SendMessageW, WA_ACTIVE, WS_EX_TOOLWINDOW, WS_POPUP,
        };
        use windows_core::w;

        let hwnd = unsafe {
            let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!("shell-compositor-test-focus-dismiss"),
                WS_POPUP,
                100,
                100,
                620,
                400,
                None,
                None,
                Some(hinstance.into()),
                None,
            )
            .expect("CreateWindowExW")
        };

        let dismiss_count = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&dismiss_count);
        let subclass = FocusDismissSubclass::install(
            hwnd.0 as isize,
            Arc::new(move || {
                counter.fetch_add(1, Ordering::SeqCst);
            }),
        )
        .expect("FocusDismissSubclass::install");

        // WA_ACTIVE must NOT trigger dismiss.
        unsafe {
            let _ = SendMessageW(
                hwnd,
                WM_ACTIVATE,
                Some(WPARAM(WA_ACTIVE as usize)),
                Some(LPARAM(0)),
            );
        }
        assert_eq!(dismiss_count.load(Ordering::SeqCst), 0);

        // WA_INACTIVE must trigger dismiss exactly once.
        unsafe {
            let _ = SendMessageW(
                hwnd,
                WM_ACTIVATE,
                Some(WPARAM(WA_INACTIVE as usize)),
                Some(LPARAM(0)),
            );
        }
        assert_eq!(dismiss_count.load(Ordering::SeqCst), 1);

        // Pausing suppresses callbacks.
        subclass.set_enabled(false);
        assert!(!subclass.is_enabled());
        unsafe {
            let _ = SendMessageW(
                hwnd,
                WM_ACTIVATE,
                Some(WPARAM(WA_INACTIVE as usize)),
                Some(LPARAM(0)),
            );
        }
        assert_eq!(dismiss_count.load(Ordering::SeqCst), 1);

        // Destroy HWND while subclass is live -> exercises WM_NCDESTROY single-reclaim, then Drop.
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        drop(subclass);
    }

    #[test]
    fn live_hwnd_show_popover_window_backdrop_squircle_hide_and_reshow() {
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, IsWindowVisible, WS_EX_NOACTIVATE,
            WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_POPUP,
        };
        use windows_core::w;

        let hwnd = unsafe {
            let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!("shell-compositor-test-popover-backdrop"),
                WS_POPUP,
                0,
                0,
                300,
                400,
                None,
                None,
                Some(hinstance.into()),
                None,
            )
            .expect("CreateWindowExW")
        };

        configure_popover_window(hwnd.0 as isize).expect("configure_popover_window");
        assert!(unsafe { !IsWindowVisible(hwnd).as_bool() });

        let mut backdrop =
            HostBackdropController::attach(hwnd.0 as isize).expect("HostBackdropController::attach");
        assert!(
            backdrop.uses_effect_brush(),
            "expected D2D1 effect brush, fallback={:?}",
            backdrop.last_fallback_reason()
        );

        let monitor = MonitorBoundsPx::new(0, 0, 1920, 1080);
        let rect = compute_popover_rect_px(
            PopoverAnchor::TopRight {
                margin_right_dip: 8.0,
                menubar_height_dip: 28.0,
            },
            (300.0, 420.0),
            monitor,
            1.5,
        );

        show_popover_window(hwnd.0 as isize, rect, 14.0, 1.5, Some(&mut backdrop))
            .expect("show_popover_window");
        assert!(backdrop.uses_effect_brush());
        assert!(
            backdrop.uses_squircle_clip(),
            "expected n=4.0 squircle clip, fallback={:?}",
            backdrop.last_fallback_reason()
        );
        assert!(backdrop.is_visible());
        assert!(backdrop.last_fallback_reason().is_none());
        assert!(unsafe { IsWindowVisible(hwnd).as_bool() });

        // Clean hide turns off both window and HostBackdrop visual.
        hide_overlay_window(hwnd.0 as isize, Some(&mut backdrop)).expect("hide_overlay_window");
        assert!(!backdrop.is_visible());
        assert!(unsafe { !IsWindowVisible(hwnd).as_bool() });

        // Re-showing with the exact same rect/radius must re-enable backdrop visibility!
        show_popover_window(hwnd.0 as isize, rect, 14.0, 1.5, Some(&mut backdrop))
            .expect("re-show popover window");
        assert!(backdrop.is_visible());
        assert!(backdrop.uses_squircle_clip());

        hide_overlay_window(hwnd.0 as isize, Some(&mut backdrop)).expect("final hide");
        drop(backdrop);
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }

    #[test]
    fn outside_click_dismiss_guard_starts_updates_and_unhooks_cleanly() {
        let guard = OutsideClickDismissGuard::start(
            RectPx::new(100, 34, 400, 454),
            Some(RectPx::new(100, 0, 180, 28)),
            Arc::new(|| {}),
        )
        .expect("OutsideClickDismissGuard::start");

        assert!(!guard.is_dismissed());
        guard.update_rects(RectPx::new(120, 34, 420, 454), None);
        drop(guard);
    }

    #[test]
    fn dismiss_tracker_fast_50ms_click_and_500ms_hold_stay_open_until_new_outside_press() {
        let popover = RectPx::new(100, 42, 420, 384);
        let trigger = RectPx::new(100, 0, 160, 42);

        // --- Scenario A: Fast ~50ms click (opened on WM_LBUTTONDOWN, 3 ticks @ 16ms held, then released) ---
        let mut fast = PopoverDismissTracker::new(true, false);
        assert!(fast.is_waiting_initial_release());
        for _ in 0..3 {
            // Even if cursor wanders outside while opening press is held, NEVER dismiss!
            assert_eq!(
                fast.evaluate_single_trigger(true, false, Some((900, 600)), popover, Some(trigger)),
                PopoverDismissAction::KeepOpen
            );
            assert!(fast.is_waiting_initial_release());
        }
        // Release at ~50ms -> arms tracker cleanly without dismissing!
        assert_eq!(
            fast.evaluate_single_trigger(false, false, Some((130, 14)), popover, Some(trigger)),
            PopoverDismissAction::KeepOpen
        );
        assert!(!fast.is_waiting_initial_release());
        assert!(!fast.prev_left_down && !fast.prev_right_down);

        // Stays open across idle polls after release.
        for _ in 0..10 {
            assert_eq!(
                fast.evaluate_single_trigger(false, false, Some((900, 600)), popover, Some(trigger)),
                PopoverDismissAction::KeepOpen
            );
        }

        // New rising edge strictly outside both rects -> Dismiss!
        assert_eq!(
            fast.evaluate_single_trigger(true, false, Some((900, 600)), popover, Some(trigger)),
            PopoverDismissAction::Dismiss
        );

        // --- Scenario B: Long ~500ms hold (32 ticks @ 16ms held, including accidental right press) ---
        let mut hold = PopoverDismissTracker::new(true, false);
        for tick in 0..32 {
            let r_down = tick == 15; // secondary button pressed while primary still held
            assert_eq!(
                hold.evaluate_single_trigger(true, r_down, Some((900, 600)), popover, Some(trigger)),
                PopoverDismissAction::KeepOpen
            );
            assert!(hold.is_waiting_initial_release());
        }
        // Primary released while right still held -> STILL waiting until BOTH are up!
        assert_eq!(
            hold.evaluate_single_trigger(false, true, Some((900, 600)), popover, Some(trigger)),
            PopoverDismissAction::KeepOpen
        );
        assert!(hold.is_waiting_initial_release());

        // Both buttons released at ~500ms -> arms cleanly and stays open!
        assert_eq!(
            hold.evaluate_single_trigger(false, false, Some((130, 14)), popover, Some(trigger)),
            PopoverDismissAction::KeepOpen
        );
        assert!(!hold.is_waiting_initial_release());

        // Subsequent new press outside -> Dismiss!
        assert_eq!(
            hold.evaluate_single_trigger(true, false, Some((50, 500)), popover, Some(trigger)),
            PopoverDismissAction::Dismiss
        );
    }

    #[test]
    fn dismiss_tracker_allows_inside_popover_slider_drag_and_active_trigger_clicks() {
        let popover = RectPx::new(1500, 42, 1912, 492);
        let volume_btn = RectPx::new(1650, 0, 1710, 42);
        let mem_btn = RectPx::new(1712, 0, 1790, 42);
        let cc_btn = RectPx::new(1792, 0, 1830, 42);
        let triggers = [volume_btn, mem_btn, cc_btn];

        // Open on pointer-down, then release to arm.
        let mut tracker = PopoverDismissTracker::new(true, false);
        assert_eq!(
            tracker.evaluate(false, false, None, popover, &triggers),
            PopoverDismissAction::KeepOpen
        );
        assert!(!tracker.is_waiting_initial_release());

        // 1. Click inside Popover (Control Center volume slider) -> KeepOpen.
        assert_eq!(
            tracker.evaluate(true, false, Some((1620, 240)), popover, &triggers),
            PopoverDismissAction::KeepOpen
        );
        // Dragging slider while holding left button — even if cursor temporarily leaves popover
        // bounds during drag — is NOT a rising edge, so MUST KeepOpen!
        assert_eq!(
            tracker.evaluate(true, false, Some((1400, 240)), popover, &triggers),
            PopoverDismissAction::KeepOpen
        );
        assert_eq!(
            tracker.evaluate(true, false, Some((1950, 240)), popover, &triggers),
            PopoverDismissAction::KeepOpen
        );
        // Releasing drag outside popover -> NOT a rising edge -> KeepOpen!
        assert_eq!(
            tracker.evaluate(false, false, Some((1400, 240)), popover, &triggers),
            PopoverDismissAction::KeepOpen
        );

        // 2. Click inside active MenuBar trigger button (CC, MEM %, or Volume) -> KeepOpen
        //    (defers cleanly to MenuBar's own WM_LBUTTONDOWN toggle-off with zero race).
        for pt in [(1810, 20), (1750, 20), (1680, 20)] {
            assert_eq!(
                tracker.evaluate(true, false, Some(pt), popover, &triggers),
                PopoverDismissAction::KeepOpen
            );
            assert_eq!(
                tracker.evaluate(false, false, Some(pt), popover, &triggers),
                PopoverDismissAction::KeepOpen
            );
        }

        // 3. Click on MenuBar empty space (outside active trigger rects AND outside popover) -> Dismiss!
        assert_eq!(
            tracker.evaluate(true, false, Some((800, 20)), popover, &triggers),
            PopoverDismissAction::Dismiss
        );
    }

    #[test]
    fn dismiss_tracker_dock_right_click_context_menu_lifecycle() {
        let popover = RectPx::new(600, 700, 860, 950);
        let dock_icon_trigger = RectPx::new(700, 980, 766, 1066);

        // Case 1: Opened while right mouse button is still held down.
        let mut held_open = PopoverDismissTracker::new(false, true);
        assert_eq!(
            held_open.evaluate_single_trigger(false, true, Some((100, 100)), popover, Some(dock_icon_trigger)),
            PopoverDismissAction::KeepOpen
        );
        assert!(held_open.is_waiting_initial_release());
        // Right button released -> arms without dismissing.
        assert_eq!(
            held_open.evaluate_single_trigger(false, false, Some((730, 1020)), popover, Some(dock_icon_trigger)),
            PopoverDismissAction::KeepOpen
        );
        assert!(!held_open.is_waiting_initial_release());
        // Right-clicking same Dock icon again -> inside active trigger -> KeepOpen (let Dock toggle).
        assert_eq!(
            held_open.evaluate_single_trigger(false, true, Some((730, 1020)), popover, Some(dock_icon_trigger)),
            PopoverDismissAction::KeepOpen
        );
        assert_eq!(
            held_open.evaluate_single_trigger(false, false, Some((730, 1020)), popover, Some(dock_icon_trigger)),
            PopoverDismissAction::KeepOpen
        );
        // Right-clicking desktop outside popover and Dock icon -> Dismiss!
        assert_eq!(
            held_open.evaluate_single_trigger(false, true, Some((120, 120)), popover, Some(dock_icon_trigger)),
            PopoverDismissAction::Dismiss
        );

        // Case 2: Opened after right-button release (`on_secondary_press` on WM_RBUTTONUP).
        let mut post_release = PopoverDismissTracker::new(false, false);
        assert!(post_release.is_waiting_initial_release());
        // Initial tick-0 sync sees both buttons released -> transitions to armed with KeepOpen.
        assert_eq!(
            post_release.evaluate_single_trigger(false, false, None, popover, Some(dock_icon_trigger)),
            PopoverDismissAction::KeepOpen
        );
        assert!(!post_release.is_waiting_initial_release());
        // Left-clicking inside menu item -> KeepOpen (item action handles close).
        assert_eq!(
            post_release.evaluate_single_trigger(true, false, Some((700, 800)), popover, Some(dock_icon_trigger)),
            PopoverDismissAction::KeepOpen
        );
        assert_eq!(
            post_release.evaluate_single_trigger(false, false, Some((700, 800)), popover, Some(dock_icon_trigger)),
            PopoverDismissAction::KeepOpen
        );
        // Left-clicking strictly outside -> Dismiss!
        assert_eq!(
            post_release.evaluate_single_trigger(true, false, Some((400, 400)), popover, Some(dock_icon_trigger)),
            PopoverDismissAction::Dismiss
        );
    }

    #[test]
    fn live_hwnd_dismiss_target_resolves_physical_window_rects() {
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
        };
        use windows_core::w;

        let create_win = |x: i32, y: i32, w_px: i32, h_px: i32| unsafe {
            let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!("shell-compositor-test-dismiss-target"),
                WS_POPUP,
                x,
                y,
                w_px,
                h_px,
                None,
                None,
                Some(hinstance.into()),
                None,
            )
            .expect("CreateWindowExW")
        };

        let menubar_hwnd = create_win(0, 0, 1920, 28);
        let popover_hwnd = create_win(120, 34, 240, 280);

        let pop_rc = get_window_rect_px(popover_hwnd.0 as isize).expect("popover GetWindowRect");
        assert_eq!(pop_rc, RectPx::new(120, 34, 360, 314));

        let bar_rc = get_window_rect_px(menubar_hwnd.0 as isize).expect("menubar GetWindowRect");
        let scale = get_hwnd_dpi_scale(menubar_hwnd.0 as isize);
        let expected_btn = local_dip_rect_to_screen_px(bar_rc, [100.0, 3.0, 52.0, 22.0], scale);

        let target = PopoverDismissTarget {
            popover_hwnd: popover_hwnd.0 as isize,
            fallback_popover_rect_px: RectPx::default(),
            trigger_owner_hwnd: menubar_hwnd.0 as isize,
            trigger_local_rects_dip: vec![[100.0, 3.0, 52.0, 22.0]],
            fallback_trigger_rects_px: Vec::new(),
        };
        let (resolved_pop, resolved_triggers) = target.resolve_physical_rects();
        assert_eq!(resolved_pop, pop_rc);
        assert_eq!(resolved_triggers, vec![expected_btn]);

        unsafe {
            let _ = DestroyWindow(popover_hwnd);
            let _ = DestroyWindow(menubar_hwnd);
        }
    }

    #[test]
    fn phase2_handles_meet_thread_safety_bounds() {
        fn assert_send<T: Send>() {}
        assert_send::<FocusDismissSubclass>();
        assert_send::<OutsideClickDismissGuard>();
    }

    #[test]
    fn volume_hud_placement_and_non_activating_show_hide() {
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, GWL_EXSTYLE, GetWindowLongPtrW, IsWindowVisible,
            WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
            WS_EX_TRANSPARENT, WS_POPUP,
        };
        use windows_core::w;

        let monitor = MonitorBoundsPx::new(0, 0, 1920, 1080);
        let hud_rc = compute_volume_hud_rect_px(12.0, 28.0, (240.0, 64.0), monitor, 1.5);
        // 12 * 1.5 = 18 right inset; 240 * 1.5 = 360 wide; 28 * 1.5 + 6 * 1.5 = 51 top; 64 * 1.5 = 96 tall.
        assert_eq!(hud_rc, RectPx::new(1920 - 18 - 360, 51, 1920 - 18, 51 + 96));

        let hwnd = unsafe {
            let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!("shell-compositor-test-volume-hud"),
                WS_POPUP,
                0,
                0,
                240,
                64,
                None,
                None,
                Some(hinstance.into()),
                None,
            )
            .expect("CreateWindowExW")
        };

        let mut backdrop =
            HostBackdropController::attach(hwnd.0 as isize).expect("HostBackdropController::attach");
        show_volume_hud_window(hwnd.0 as isize, hud_rc, 16.0, 1.5, Some(&mut backdrop))
            .expect("show_volume_hud_window");

        let ex = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
        assert_ne!(ex & WS_EX_NOACTIVATE.0, 0);
        assert_ne!(ex & WS_EX_TOOLWINDOW.0, 0);
        assert_ne!(ex & WS_EX_TRANSPARENT.0, 0);
        assert_ne!(ex & WS_EX_TOPMOST.0, 0);
        assert!(unsafe { IsWindowVisible(hwnd).as_bool() });
        assert!(backdrop.is_visible());
        assert!(backdrop.uses_squircle_clip());
        assert_ne!(unsafe { GetForegroundWindow() }, hwnd);

        hide_volume_hud_window(hwnd.0 as isize, Some(&mut backdrop)).expect("hide_volume_hud_window");
        assert!(unsafe { !IsWindowVisible(hwnd).as_bool() });
        assert!(!backdrop.is_visible());

        drop(backdrop);
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }

    #[test]
    fn hit_test_menubar_and_popover_rects_maps_cross_surface_drag() {
        let bar = Some((RectPx::new(0, 0, 1920, 42), 1.5));
        let pop = Some((RectPx::new(150, 51, 510, 501), 1.5));

        assert_eq!(
            hit_test_menubar_and_popover_rects(240, 21, bar, pop),
            MenuDragTarget::MenuBar {
                client_px: (240, 21),
                client_dip: (160.0, 14.0),
            }
        );
        assert_eq!(
            hit_test_menubar_and_popover_rects(300, 201, bar, pop),
            MenuDragTarget::Popover {
                client_px: (150, 150),
                client_dip: (100.0, 100.0),
            }
        );
        assert_eq!(
            hit_test_menubar_and_popover_rects(300, 45, bar, pop),
            MenuDragTarget::Outside
        );
        assert_eq!(
            hit_test_menubar_and_popover_rects(700, 250, bar, pop),
            MenuDragTarget::Outside
        );
    }

    #[test]
    fn outside_click_dismiss_guard_with_alt_callback_starts_and_drops_cleanly() {
        let guard = OutsideClickDismissGuard::start_with_callbacks(
            PopoverDismissTarget::from_rects(RectPx::new(100, 34, 400, 454), None),
            OutsideClickDismissOptions {
                dismiss_on_escape: true,
                initially_paused: false,
                on_alt_changed: Some(Arc::new(|_| {})),
            },
            Arc::new(|| {}),
        )
        .expect("start_with_callbacks");

        assert!(!guard.is_dismissed());
        let _ = guard.is_alt_down();
        drop(guard);
    }

    #[test]
    fn dismiss_guard_pause_and_unpause_rearms_tracker_cleanly() {
        let paused = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(OutsideHookShared {
            target: RwLock::new(PopoverDismissTarget::from_rects(
                RectPx::new(100, 40, 420, 440),
                None,
            )),
            dismissed: AtomicBool::new(false),
            stopped: AtomicBool::new(false),
            alt_down: AtomicBool::new(false),
            paused: Arc::clone(&paused),
            rearm_generation: AtomicUsize::new(0),
            rearm_left_down: AtomicBool::new(false),
            rearm_right_down: AtomicBool::new(false),
        });
        let ctx = HookThreadContext {
            thread_id: 1,
            shared: Arc::clone(&shared),
            tracker: RefCell::new(PopoverDismissTracker::new(false, false)),
            dismiss_on_escape: true,
            pending_hook_left: std::cell::Cell::new(true),
            pending_hook_right: std::cell::Cell::new(false),
            pending_hook_alt: std::cell::Cell::new(None),
            last_rearm_gen: std::cell::Cell::new(0),
        };

        // Case 1: unpausing while left button is still held (`rearm_left_down = true`) must put
        // `tracker` into `wait_initial_release = true` so releasing outside never misfires dismiss.
        shared.rearm_left_down.store(true, Ordering::Release);
        shared.rearm_right_down.store(false, Ordering::Release);
        shared.rearm_generation.fetch_add(1, Ordering::AcqRel);
        sync_rearm_if_needed(&ctx);
        assert!(!ctx.pending_hook_left.get());
        assert!(ctx.tracker.borrow().is_waiting_initial_release());

        let pop_rect = RectPx::new(100, 40, 420, 440);
        assert_eq!(
            ctx.tracker
                .borrow_mut()
                .evaluate(false, false, Some((900, 900)), pop_rect, &[]),
            PopoverDismissAction::KeepOpen
        );
        assert!(!ctx.tracker.borrow().is_waiting_initial_release());

        // Case 2: unpausing when both buttons are already released (`rearm_left_down = false`)
        // must immediately re-arm (`wait_initial_release = false`) and clear stale pending flags.
        ctx.pending_hook_left.set(true);
        shared.rearm_left_down.store(false, Ordering::Release);
        shared.rearm_right_down.store(false, Ordering::Release);
        shared.rearm_generation.fetch_add(1, Ordering::AcqRel);
        sync_rearm_if_needed(&ctx);
        assert!(!ctx.pending_hook_left.get());
        assert!(!ctx.tracker.borrow().is_waiting_initial_release());
        assert_eq!(
            ctx.tracker
                .borrow_mut()
                .evaluate(true, false, Some((900, 900)), pop_rect, &[]),
            PopoverDismissAction::Dismiss
        );
    }
}

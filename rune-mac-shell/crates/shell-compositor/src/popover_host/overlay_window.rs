//! Show/hide lifecycle and `HostBackdropController` synchronization for Popover, Spotlight, and Volume HUD overlays.

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::ValidateRect;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, HWND_NOTOPMOST,
    HWND_TOPMOST, SW_HIDE, SWP_NOACTIVATE, SWP_NOOWNERZORDER, SWP_SHOWWINDOW, SetForegroundWindow,
    SetWindowPos, ShowWindow,
};

use crate::backdrop::{BackdropRegion, HostBackdropController};
use crate::hit_test::RectPx;
use crate::window_style::{
    configure_hud_overlay_window, is_shell_overlay_screenshot_yielded, validate_hwnd,
};
use crate::{CompositorError, Result};

use super::placement::{
    MonitorBoundsPx, PopoverAnchor, compute_popover_rect_px, sanitize_dpi_scale, sanitize_finite,
    sanitize_non_neg,
};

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
    let z_insert = if is_shell_overlay_screenshot_yielded() {
        HWND_NOTOPMOST
    } else {
        HWND_TOPMOST
    };
    unsafe {
        SetWindowPos(
            hwnd_win,
            Some(z_insert),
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
    let z_insert = if is_shell_overlay_screenshot_yielded() {
        HWND_NOTOPMOST
    } else {
        HWND_TOPMOST
    };
    unsafe {
        SetWindowPos(
            hwnd_win,
            Some(z_insert),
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

/// Positions and shows a non-activating popover window using an expanded `outer_window_rect_px`
/// and updates its [`HostBackdropController`] with one or more circular (`n = 2`) rounded-rectangle
/// regions `(left_dip, top_dip, width_dip, height_dip, corner_radius_dip)` inset by `0.5`
/// physical pixels per card so parent + cascading submenu cards each receive crisp frosted glass
/// with zero double-alpha fill in the gap between them.
pub fn show_popover_window_with_regions(
    hwnd: isize,
    backdrop: &mut Option<HostBackdropController>,
    outer_window_rect_px: RectPx,
    card_regions_dip: &[(f32, f32, f32, f32, f32)],
    dpi_scale: f32,
) -> Result<()> {
    let hwnd_win = validate_hwnd(hwnd)?;
    let scale = sanitize_dpi_scale(dpi_scale);
    let w_px = outer_window_rect_px.width();
    let h_px = outer_window_rect_px.height();

    if let Some(bd) = backdrop.as_mut() {
        let inset_px = 0.5 / scale;
        let regions: Vec<BackdropRegion> = card_regions_dip
            .iter()
            .filter_map(|&(x, y, w, h, r)| {
                let cw = (sanitize_non_neg(w) - 2.0 * inset_px).max(0.0);
                let ch = (sanitize_non_neg(h) - 2.0 * inset_px).max(0.0);
                if cw <= 0.0 || ch <= 0.0 {
                    return None;
                }
                Some(BackdropRegion::new(
                    sanitize_finite(x) + inset_px,
                    sanitize_finite(y) + inset_px,
                    cw,
                    ch,
                    (sanitize_non_neg(r) - inset_px).max(0.0),
                ))
            })
            .collect();
        bd.update_regions_with_smoothing(&regions, scale, 0.0)?;
    }

    // SAFETY: `hwnd_win` is validated via `IsWindow`. `SWP_NOACTIVATE` guarantees the popover
    // never steals focus from the user's foreground application.
    crate::window_style::record_set_window_pos(hwnd);
    let z_insert = if is_shell_overlay_screenshot_yielded() {
        HWND_NOTOPMOST
    } else {
        HWND_TOPMOST
    };
    unsafe {
        SetWindowPos(
            hwnd_win,
            Some(z_insert),
            outer_window_rect_px.left,
            outer_window_rect_px.top,
            w_px,
            h_px,
            SWP_SHOWWINDOW | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
        )
        .map_err(|e| {
            CompositorError::win32(
                "SetWindowPos(show_popover_window_with_regions)",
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
    let z_insert = if is_shell_overlay_screenshot_yielded() {
        HWND_NOTOPMOST
    } else {
        HWND_TOPMOST
    };
    unsafe {
        SetWindowPos(
            hwnd_win,
            Some(z_insert),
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
    let z_insert = if is_shell_overlay_screenshot_yielded() {
        HWND_NOTOPMOST
    } else {
        HWND_TOPMOST
    };
    unsafe {
        SetWindowPos(
            hwnd_win,
            Some(z_insert),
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
/// [`super::placement::POPOVER_EDGE_MARGIN_DIP`].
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

//! Monitor-clamped placement geometry for PopoverWindow, Spotlight, and floating cards.

use std::mem::size_of;

use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint,
};

use crate::hit_test::RectPx;

/// Minimum inset (in DIPs) kept between any popover/overlay edge and its monitor's perimeter.
pub const POPOVER_EDGE_MARGIN_DIP: f32 = 6.0;

/// Vertical breathing gap (in DIPs) between a popover and its MenuBar or Dock anchor.
pub const POPOVER_ANCHOR_GAP_DIP: f32 = 6.0;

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
pub(super) fn sanitize_dpi_scale(dpi_scale: f32) -> f32 {
    if dpi_scale.is_finite() && dpi_scale > 0.0 {
        dpi_scale
    } else {
        1.0
    }
}

#[inline]
pub(super) fn sanitize_non_neg(v: f32) -> f32 {
    if v.is_finite() { v.max(0.0) } else { 0.0 }
}

#[inline]
pub(super) fn sanitize_finite(v: f32) -> f32 {
    if v.is_finite() { v } else { 0.0 }
}

#[inline]
fn scaled_round_i64(v: f32, scale: f32, min_px: i64) -> i64 {
    let prod_f32 = v * scale;
    let px = if prod_f32.is_finite() {
        f64::from(prod_f32).round()
    } else {
        (f64::from(v) * f64::from(scale)).round()
    };
    let capped = if px.is_finite() {
        px.clamp(i32::MIN as f64, i32::MAX as f64) as i64
    } else if v < 0.0 {
        i64::from(i32::MIN)
    } else {
        i64::from(i32::MAX)
    };
    capped.max(min_px)
}

#[inline]
fn scaled_ceil_non_neg_i64(v: f32, scale: f32) -> i64 {
    let safe_v = sanitize_non_neg(v);
    let prod_f32 = safe_v * scale;
    let px = if prod_f32.is_finite() {
        f64::from(prod_f32).ceil()
    } else {
        (f64::from(safe_v) * f64::from(scale)).ceil()
    };
    if px.is_finite() {
        px.clamp(0.0, i32::MAX as f64) as i64
    } else {
        i64::from(i32::MAX)
    }
}

#[inline]
fn non_inverted_rect_from_i64(left: i64, top: i64, w_px: i64, h_px: i64) -> RectPx {
    let i32_min = i64::from(i32::MIN);
    let i32_max = i64::from(i32::MAX);
    let l = left.clamp(i32_min, i32_max);
    let t = top.clamp(i32_min, i32_max);
    let r = left.saturating_add(w_px.max(0)).clamp(l, i32_max);
    let b = top.saturating_add(h_px.max(0)).clamp(t, i32_max);
    RectPx::new(l as i32, t as i32, r as i32, b as i32)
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
    let w_px = scaled_round_i64(sanitize_non_neg(size_dip.0), scale, 1);
    let h_px = scaled_round_i64(sanitize_non_neg(size_dip.1), scale, 1);
    let margin_px = scaled_round_i64(POPOVER_EDGE_MARGIN_DIP, scale, 0);
    let gap_px = scaled_round_i64(POPOVER_ANCHOR_GAP_DIP, scale, 0);

    let mon_left = i64::from(monitor.left);
    let mon_top = i64::from(monitor.top);
    let mon_right = i64::from(monitor.right).max(mon_left);
    let mon_bottom = i64::from(monitor.bottom).max(mon_top);

    let (raw_x, raw_y) = match anchor {
        PopoverAnchor::BelowMenuBar {
            anchor_x_dip,
            menubar_height_dip,
        } => {
            let x = mon_left.saturating_add(scaled_round_i64(
                sanitize_finite(anchor_x_dip),
                scale,
                i64::from(i32::MIN),
            ));
            let y = mon_top
                .saturating_add(scaled_round_i64(
                    sanitize_non_neg(menubar_height_dip),
                    scale,
                    0,
                ))
                .saturating_add(gap_px);
            (x, y)
        }
        PopoverAnchor::AboveDock {
            anchor_x_dip,
            dock_top_y_dip,
        } => {
            let center_x = mon_left.saturating_add(scaled_round_i64(
                sanitize_finite(anchor_x_dip),
                scale,
                i64::from(i32::MIN),
            ));
            let x = center_x.saturating_sub(w_px / 2);
            let y = mon_top
                .saturating_add(scaled_round_i64(
                    sanitize_finite(dock_top_y_dip),
                    scale,
                    i64::from(i32::MIN),
                ))
                .saturating_sub(gap_px)
                .saturating_sub(h_px);
            (x, y)
        }
        PopoverAnchor::TopRight {
            margin_right_dip,
            menubar_height_dip,
        } => {
            let right_inset = scaled_round_i64(
                sanitize_finite(margin_right_dip),
                scale,
                i64::from(i32::MIN),
            );
            let x = mon_right.saturating_sub(right_inset).saturating_sub(w_px);
            let y = mon_top
                .saturating_add(scaled_round_i64(
                    sanitize_non_neg(menubar_height_dip),
                    scale,
                    0,
                ))
                .saturating_add(gap_px);
            (x, y)
        }
    };

    let min_x = mon_left.saturating_add(margin_px);
    let max_x = mon_right
        .saturating_sub(margin_px)
        .saturating_sub(w_px)
        .max(min_x);
    let min_y = mon_top.saturating_add(margin_px);
    let max_y = mon_bottom
        .saturating_sub(margin_px)
        .saturating_sub(h_px)
        .max(min_y);

    let x = raw_x.clamp(min_x, max_x);
    let y = raw_y.clamp(min_y, max_y);

    non_inverted_rect_from_i64(x, y, w_px, h_px)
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
    let margin_px = scaled_ceil_non_neg_i64(shadow_margin_dip, scale);
    let i32_min = i64::from(i32::MIN);
    let i32_max = i64::from(i32::MAX);

    let left = i64::from(card_rect_px.left);
    let top = i64::from(card_rect_px.top);
    let right = i64::from(card_rect_px.right).max(left);
    let bottom = i64::from(card_rect_px.bottom).max(top);

    let out_l = left.saturating_sub(margin_px).clamp(i32_min, i32_max);
    let out_t = top.saturating_sub(margin_px).clamp(i32_min, i32_max);
    let out_r = right.saturating_add(margin_px).clamp(out_l, i32_max);
    let out_b = bottom.saturating_add(margin_px).clamp(out_t, i32_max);
    let outer_window_rect_px = RectPx::new(out_l as i32, out_t as i32, out_r as i32, out_b as i32);

    let card_w = right.saturating_sub(left);
    let card_h = bottom.saturating_sub(top);
    let inner_l = margin_px.clamp(0, i32_max);
    let inner_t = margin_px.clamp(0, i32_max);
    let inner_r = inner_l.saturating_add(card_w).clamp(inner_l, i32_max);
    let inner_b = inner_t.saturating_add(card_h).clamp(inner_t, i32_max);
    let inner_card_client_rect_px =
        RectPx::new(inner_l as i32, inner_t as i32, inner_r as i32, inner_b as i32);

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
    let w_px = scaled_round_i64(sanitize_non_neg(size_dip.0), scale, 1);
    let h_px = scaled_round_i64(sanitize_non_neg(size_dip.1), scale, 1);
    let margin_px = scaled_round_i64(POPOVER_EDGE_MARGIN_DIP, scale, 0);

    let mon_left = i64::from(monitor.left);
    let mon_top = i64::from(monitor.top);
    let mon_right = i64::from(monitor.right).max(mon_left);
    let mon_bottom = i64::from(monitor.bottom).max(mon_top);
    let mon_w = mon_right.saturating_sub(mon_left);
    let mon_h = mon_bottom.saturating_sub(mon_top);

    let raw_x = mon_left.saturating_add(mon_w.saturating_sub(w_px) / 2);
    let top_offset = (mon_h as f64 * 0.20).round() as i64;
    let raw_y = mon_top.saturating_add(top_offset);

    let min_x = mon_left.saturating_add(margin_px);
    let max_x = mon_right
        .saturating_sub(margin_px)
        .saturating_sub(w_px)
        .max(min_x);
    let min_y = mon_top.saturating_add(margin_px);
    let max_y = mon_bottom
        .saturating_sub(margin_px)
        .saturating_sub(h_px)
        .max(min_y);

    let x = raw_x.clamp(min_x, max_x);
    let y = raw_y.clamp(min_y, max_y);

    non_inverted_rect_from_i64(x, y, w_px, h_px)
}

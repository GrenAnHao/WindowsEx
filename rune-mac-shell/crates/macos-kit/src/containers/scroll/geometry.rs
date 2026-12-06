use rune::{ScrollPos, Spring};

use crate::tokens::glass::{SCROLL_EDGE_SOFT_FEATHER_DIP, ScrollEdgeStyle};
use crate::tokens::sizes::{
    SCROLLBAR_INSET_DIP, SCROLLBAR_THUMB_REST_WIDTH_DIP, SCROLLBAR_TRACK_WIDTH_DIP,
};

use super::controller::MacScrollbarAxis;

/// Minimum thumb length in DIPs (official Figma `497:6519` / `497:6576` `800%` on `64 DIP` track).
pub const SCROLLBAR_MIN_THUMB_DIP: f32 = 8.0;

/// Expanded thumb thickness in DIPs on hover/drag (`interactions.md` §4.1: `6pt -> 10pt`).
pub const SCROLLBAR_THUMB_EXPANDED_WIDTH_DIP: f32 = 10.0;

/// Trailing/edge inset when the thumb is expanded to `10pt` inside the `12pt` track (`1.0 DIP`).
pub(super) const SCROLLBAR_EXPANDED_INSET_DIP: f32 = 1.0;

/// Border-wall inset (in DIPs) separating a framed scroll container's outer border from its inner
/// concentric rounded clip rectangle `(box.x + 1, box.y + 1, box.w - 2, box.h - 2, r - 1)`.
pub const SCROLL_INNER_CLIP_INSET_DIP: f32 = 1.0;

/// Scroll offset deadzone (in DIPs) required before `ScrollEdgeStyle::Soft` top/bottom feathering
/// activates (`scroll_y > 0.5` for top, `scroll_y < max_scroll - 0.5` for bottom).
pub const SCROLL_SOFT_FEATHER_EPSILON_DIP: f32 = 0.5;

/// Horizontal clearance (in DIPs) from the container's right inner wall (or bottom inner wall for
/// horizontal scrollbars) to the overlay scrollbar track & resting thumb.
pub const OVERLAY_SCROLLBAR_EDGE_MARGIN_DIP: f32 = 3.0;

/// Vertical clearance (in DIPs) at both top and bottom ends of a vertical overlay scrollbar track
/// (or left/right ends of a horizontal overlay scrollbar track) so the thumb never collides with
/// rounded corners at scroll extremes.
pub const OVERLAY_SCROLLBAR_END_MARGIN_DIP: f32 = 4.0;

/// Edge hover hit-zone width in DIPs that expands an overlay scrollbar (`interactions.md` §4.1).
pub const SCROLLBAR_HOVER_ZONE_DIP: f32 = 14.0;

/// Idle auto-hide timeout in milliseconds before `OverlayThin -> Hidden` (`interactions.md` §4.1).
pub const SCROLLBAR_HIDE_DELAY_MS: u64 = 750;

/// `0.18s` critically-damped spring driving `6pt <-> 10pt` scrollbar expansion (`interactions.md` §4.1).
pub const SCROLLBAR_EXPAND_SPRING: Spring = Spring::new(0.18, 0.0);

/// `0.10s` fade spring for scrollbar reveal (`interactions.md` §4.1).
pub const SCROLLBAR_REVEAL_SPRING: Spring = Spring::new(0.10, 0.0);

/// Strict concentric inner-wall rounded clip geometry `(x + inset, y + inset, w - 2*inset, h - 2*inset, r - inset)`
/// for a framed scroll container.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollInnerClipGeometry {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub radius: f32,
}

impl ScrollInnerClipGeometry {
    /// Returns `[x, y, width, height]` in DIPs.
    #[inline]
    pub const fn rect(self) -> [f32; 4] {
        [self.x, self.y, self.width, self.height]
    }
}

/// Computes the strict concentric inner-wall clip geometry for an outer scroll container
/// `[x, y, w, h]` with outer radius `outer_radius_dip` using the canonical `1.0 DIP` inset:
/// `(x + 1.0, y + 1.0, (w - 2.0).max(0.0), (h - 2.0).max(0.0), (outer_radius_dip - 1.0).max(0.0))`.
#[inline]
pub fn compute_inner_clip_rect(
    outer_rect: [f32; 4],
    outer_radius_dip: f32,
) -> ScrollInnerClipGeometry {
    compute_inner_clip_rect_with_inset(outer_rect, outer_radius_dip, SCROLL_INNER_CLIP_INSET_DIP)
}

/// Variant of [`compute_inner_clip_rect`] with an explicit wall `inset_dip`.
#[inline]
pub fn compute_inner_clip_rect_with_inset(
    outer_rect: [f32; 4],
    outer_radius_dip: f32,
    inset_dip: f32,
) -> ScrollInnerClipGeometry {
    let inset = if inset_dip.is_finite() {
        inset_dip.max(0.0)
    } else {
        0.0
    };
    let r = if outer_radius_dip.is_finite() {
        (outer_radius_dip - inset).max(0.0)
    } else {
        0.0
    };
    ScrollInnerClipGeometry {
        x: outer_rect[0] + inset,
        y: outer_rect[1] + inset,
        width: (outer_rect[2] - inset * 2.0).max(0.0),
        height: (outer_rect[3] - inset * 2.0).max(0.0),
        radius: r,
    }
}

/// Effective top and bottom vertical edge-feathering state for a [`MacScrollArea`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollEdgeFadeState {
    pub top_active: bool,
    pub bottom_active: bool,
    pub top_feather_dip: f32,
    pub bottom_feather_dip: f32,
}

/// Evaluates effective top and bottom edge feathering for `edge_style` at `(scroll_y, max_scroll_y)`:
/// - [`ScrollEdgeStyle::Hard`] ("清晰边缘"): 100% disabled (`false / false / 0.0 / 0.0`).
/// - [`ScrollEdgeStyle::Soft`] ("柔和羽化"): top active iff `scroll_y > 0.5`, bottom active iff
///   `scroll_y < max_scroll_y - 0.5`, feathering `0..=18.0 DIP` strictly inside the viewport.
pub fn compute_scroll_edge_fade_state(
    edge_style: ScrollEdgeStyle,
    scroll_y: f32,
    max_scroll_y: f32,
) -> ScrollEdgeFadeState {
    if edge_style != ScrollEdgeStyle::Soft
        || !scroll_y.is_finite()
        || !max_scroll_y.is_finite()
        || max_scroll_y <= SCROLL_SOFT_FEATHER_EPSILON_DIP
    {
        return ScrollEdgeFadeState {
            top_active: false,
            bottom_active: false,
            top_feather_dip: 0.0,
            bottom_feather_dip: 0.0,
        };
    }
    let clamped_y = scroll_y.clamp(0.0, max_scroll_y);
    let top_active = clamped_y > SCROLL_SOFT_FEATHER_EPSILON_DIP;
    let remaining = (max_scroll_y - clamped_y).max(0.0);
    let bottom_active = clamped_y < max_scroll_y - SCROLL_SOFT_FEATHER_EPSILON_DIP;
    ScrollEdgeFadeState {
        top_active,
        bottom_active,
        top_feather_dip: if top_active {
            clamped_y.min(SCROLL_EDGE_SOFT_FEATHER_DIP)
        } else {
            0.0
        },
        bottom_feather_dip: if bottom_active {
            remaining.min(SCROLL_EDGE_SOFT_FEATHER_DIP)
        } else {
            0.0
        },
    }
}

/// Resolved overlay scrollbar track layout relative to the container's inner clip rectangle
/// `[0, 0, inner_w, inner_h]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverlayScrollbarLayout {
    pub edge_margin_dip: f32,
    pub start_margin_dip: f32,
    pub end_margin_dip: f32,
    pub track_rect: [f32; 4],
}

/// Computes the overlay scrollbar track placement inside `inner_size = [inner_w, inner_h]`,
/// enforcing `3.0 DIP` horizontal/edge clearance and `4.0 DIP` top/bottom (or left/right) end
/// clearance.
pub fn compute_overlay_scrollbar_layout(
    axis: MacScrollbarAxis,
    inner_size: [f32; 2],
    top_inset: f32,
    corner_inset: f32,
) -> OverlayScrollbarLayout {
    let safe_top = if top_inset.is_finite() {
        top_inset.max(0.0)
    } else {
        0.0
    };
    let safe_corner = if corner_inset.is_finite() {
        corner_inset.max(0.0)
    } else {
        0.0
    };
    let edge = OVERLAY_SCROLLBAR_EDGE_MARGIN_DIP;
    let end_pad = OVERLAY_SCROLLBAR_END_MARGIN_DIP;
    match axis {
        MacScrollbarAxis::Vertical => {
            let start = safe_top + end_pad;
            let end = safe_corner + end_pad;
            let x = (inner_size[0] - edge - SCROLLBAR_TRACK_WIDTH_DIP).max(0.0);
            let h = (inner_size[1] - start - end).max(0.0);
            OverlayScrollbarLayout {
                edge_margin_dip: edge,
                start_margin_dip: start,
                end_margin_dip: end,
                track_rect: [x, start, SCROLLBAR_TRACK_WIDTH_DIP, h],
            }
        }
        MacScrollbarAxis::Horizontal => {
            let start = end_pad;
            let end = safe_corner + end_pad;
            let y = (inner_size[1] - edge - SCROLLBAR_TRACK_WIDTH_DIP).max(0.0);
            let w = (inner_size[0] - start - end).max(0.0);
            OverlayScrollbarLayout {
                edge_margin_dip: edge,
                start_margin_dip: start,
                end_margin_dip: end,
                track_rect: [start, y, w, SCROLLBAR_TRACK_WIDTH_DIP],
            }
        }
    }
}

/// Computes the squished visual thumb length during rubber-band overscroll (`interactions.md` §4.1):
/// `visual_len = (base_len - overscroll_px * 0.6).max(thumb_width * 2.0)` (capped at `base_len` so
/// short viewports never grow while overscrolling).
#[inline]
pub fn compute_overscroll_thumb_length(
    base_len: f32,
    overscroll_px: f32,
    thumb_width: f32,
) -> f32 {
    let base = base_len.max(0.0);
    let over = if overscroll_px.is_finite() {
        overscroll_px.abs()
    } else {
        0.0
    };
    if over <= 0.0 {
        return base;
    }
    let min_floor = (thumb_width.max(1.0) * 2.0).min(base);
    (base - over * 0.6).max(min_floor).min(base)
}

/// Computes `(thumb_start_dip, thumb_length_dip, travel_span_dip)` along `axis`, accounting for
/// `inset_dip`, `min_thumb_dip`, and overscroll rubber-band squish for `thumb_width_dip`.
/// Returns `None` when content fits without overflowing along `axis`.
pub fn compute_mac_scrollbar_thumb_metrics_axis_with_width(
    pos: ScrollPos,
    axis: MacScrollbarAxis,
    inset_dip: f32,
    min_thumb_dip: f32,
    thumb_width_dip: f32,
) -> Option<(f32, f32, f32)> {
    let idx = axis.index();
    let max_scroll = pos.max[idx];
    let viewport_len = if pos.drawn[idx] > 1.0 {
        pos.drawn[idx]
    } else {
        pos.viewport[idx]
    };
    if !max_scroll.is_finite()
        || !viewport_len.is_finite()
        || max_scroll <= 0.5
        || viewport_len <= inset_dip * 2.0 + 4.0
    {
        return None;
    }
    let track_len = (viewport_len - inset_dip * 2.0).max(1.0);
    let content_len = (viewport_len + max_scroll).max(viewport_len);
    let base_len =
        ((viewport_len / content_len) * track_len).clamp(min_thumb_dip.min(track_len), track_len);
    let offset = if pos.offset[idx].is_finite() {
        pos.offset[idx]
    } else {
        0.0
    };

    if offset < 0.0 {
        let visual_len = compute_overscroll_thumb_length(base_len, -offset, thumb_width_dip);
        let travel = (track_len - visual_len).max(0.0);
        return Some((inset_dip, visual_len, travel));
    }
    if offset > max_scroll {
        let visual_len =
            compute_overscroll_thumb_length(base_len, offset - max_scroll, thumb_width_dip);
        let travel = (track_len - visual_len).max(0.0);
        return Some((inset_dip + travel, visual_len, travel));
    }

    let travel = (track_len - base_len).max(0.0);
    let progress = (offset / max_scroll).clamp(0.0, 1.0);
    let thumb_start = inset_dip + progress * travel;
    Some((thumb_start, base_len, travel))
}

/// Computes `(thumb_start_dip, thumb_length_dip, travel_span_dip)` along `axis` (`Vertical` or
/// `Horizontal`) using the resting `6pt` thumb width for overscroll compression.
pub fn compute_mac_scrollbar_thumb_metrics_axis(
    pos: ScrollPos,
    axis: MacScrollbarAxis,
    inset_dip: f32,
    min_thumb_dip: f32,
) -> Option<(f32, f32, f32)> {
    compute_mac_scrollbar_thumb_metrics_axis_with_width(
        pos,
        axis,
        inset_dip,
        min_thumb_dip,
        SCROLLBAR_THUMB_REST_WIDTH_DIP,
    )
}

/// Computes `(thumb_top_dip, thumb_height_dip, travel_span_dip)` inside a vertical scrollbar
/// track for `pos`, returning `None` when the content fits without overflowing.
pub fn compute_mac_scrollbar_thumb_metrics(
    pos: ScrollPos,
    inset_dip: f32,
    min_thumb_dip: f32,
) -> Option<(f32, f32, f32)> {
    compute_mac_scrollbar_thumb_metrics_axis(
        pos,
        MacScrollbarAxis::Vertical,
        inset_dip,
        min_thumb_dip,
    )
}

#[inline]
pub(super) fn scrollbar_thumb_rect_for_axis_mode(
    axis: MacScrollbarAxis,
    start: f32,
    length: f32,
    expanded: bool,
    overlay_pinned: bool,
) -> [f32; 4] {
    let thickness = if expanded {
        SCROLLBAR_THUMB_EXPANDED_WIDTH_DIP
    } else {
        SCROLLBAR_THUMB_REST_WIDTH_DIP
    };
    let trailing_inset = if expanded {
        SCROLLBAR_EXPANDED_INSET_DIP
    } else if overlay_pinned {
        // The overlay track itself is already inset by `OVERLAY_SCROLLBAR_EDGE_MARGIN_DIP` (`3.0 DIP`)
        // from the container's inner wall; flush-aligning the resting `6pt` thumb to the track's
        // trailing edge keeps both track and thumb at exact `3.0 DIP` clearance from the inner wall.
        0.0
    } else {
        SCROLLBAR_INSET_DIP
    };
    let cross_pos = (SCROLLBAR_TRACK_WIDTH_DIP - trailing_inset - thickness).max(0.0);
    match axis {
        MacScrollbarAxis::Vertical => [cross_pos, start, thickness, length],
        MacScrollbarAxis::Horizontal => [start, cross_pos, length, thickness],
    }
}

#[cfg(test)]
#[inline]
pub(super) fn scrollbar_thumb_rect_for_axis(
    axis: MacScrollbarAxis,
    start: f32,
    length: f32,
    expanded: bool,
) -> [f32; 4] {
    scrollbar_thumb_rect_for_axis_mode(axis, start, length, expanded, false)
}

//! macOS 27.0.2 Scroll Area and Adaptive Overlay Scrollbars (`MacScrollArea`, `MacScrollbar`,
//! `MacScrollState`, `MacScrollbarAxis`, `MacScrollAxes`, `MacScrollbarState`,
//! `MacScrollbarController`).
//!
//! Enforces official macOS 27 Liquid Glass specs (`track-2-glass-controls.md` §6 & `interactions.md` §4.1):
//! - Full vertical & horizontal scrollbar geometry (`12pt` track, `3pt` inset, `6pt` rest / `10pt`
//!   expanded capsule thumb, `r = 1000`, `8.0 DIP` minimum thumb length for short `64 DIP` viewports).
//! - Preserves native `theme.palette().scrollbar` token opacities (Light `0.50`, Dark `0.55`) and
//!   honors `theme.reduce_transparency` (`>= 0.95` opaque matte) and `theme.reduce_motion`.
//! - Implements the 3-state adaptive state machine (`Hidden` after `750ms` idle, `OverlayThin 6pt`
//!   on scroll, `HoverExpanded 10pt` via `0.18s` spring inside the `14pt` edge hover zone with
//!   frosted track groove + inner hairline).
//! - Computes overscroll thumb squish `(base_len - overscroll_px * 0.6).max(thumb_w * 2.0)`.
//! - Default track click pages via `HoldRepeater` (`400ms -> 90ms -> 35ms`); `Option + Click` jumps
//!   proportionally and begins live dragging immediately.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rune::{
    Color, Drag, El, Live, Phase, ScrollFade, ScrollPos, ScrollSpec, Spring, Tx, col, el,
};

use crate::interaction::{
    HOLD_INITIAL_DELAY_MS, HOLD_REPEAT_INTERVAL_MS, HOLD_TURBO_INTERVAL_MS,
    HOLD_TURBO_THRESHOLD_MS, HoldRepeater,
};
use crate::theme::MacTheme;
use crate::tokens::colors::srgb_rgba;
use crate::tokens::glass::{SCROLL_EDGE_SOFT_FEATHER_DIP, ScrollEdgeStyle};
use crate::tokens::sizes::{
    CAPSULE_RADIUS_DIP, SCROLLBAR_INSET_DIP, SCROLLBAR_THUMB_REST_WIDTH_DIP,
    SCROLLBAR_TRACK_WIDTH_DIP,
};

/// Minimum thumb length in DIPs (official Figma `497:6519` / `497:6576` `800%` on `64 DIP` track).
pub const SCROLLBAR_MIN_THUMB_DIP: f32 = 8.0;

/// Expanded thumb thickness in DIPs on hover/drag (`interactions.md` §4.1: `6pt -> 10pt`).
pub const SCROLLBAR_THUMB_EXPANDED_WIDTH_DIP: f32 = 10.0;

/// Trailing/edge inset when the thumb is expanded to `10pt` inside the `12pt` track (`1.0 DIP`).
const SCROLLBAR_EXPANDED_INSET_DIP: f32 = 1.0;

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

const MAX_CACHED_SCROLL_TRACKERS: usize = 256;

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

/// Scrollbar orientation (`Vertical` right-edge or `Horizontal` bottom-edge).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum MacScrollbarAxis {
    #[default]
    Vertical,
    Horizontal,
}

impl MacScrollbarAxis {
    #[inline]
    const fn index(self) -> usize {
        match self {
            Self::Horizontal => 0,
            Self::Vertical => 1,
        }
    }
}

/// Enabled scroll axes for [`MacScrollArea`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum MacScrollAxes {
    #[default]
    Vertical,
    Horizontal,
    Both,
}

impl MacScrollAxes {
    #[inline]
    pub const fn has_vertical(self) -> bool {
        matches!(self, Self::Vertical | Self::Both)
    }

    #[inline]
    pub const fn has_horizontal(self) -> bool {
        matches!(self, Self::Horizontal | Self::Both)
    }
}

/// Three-state adaptive overlay scrollbar mode (`interactions.md` §4.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum MacScrollbarState {
    /// Completely hidden (`opacity = 0.0`, zero space taken) after `750ms` idle.
    Hidden,
    /// Thin `6pt` floating pill thumb with transparent track groove during active scrolling.
    #[default]
    OverlayThin,
    /// Expanded `10pt` thumb (`0.18s` spring) over a translucent frosted track groove + edge hairline.
    HoverExpanded,
}

/// Deterministic 3-state overlay scrollbar visibility & expansion state machine
/// (`interactions.md` §4.1).
#[derive(Clone, Copy, Debug)]
pub struct MacScrollbarController {
    auto_hide: bool,
    state: MacScrollbarState,
    hovered: bool,
    dragging: bool,
    last_activity_secs: Option<f64>,
}

impl MacScrollbarController {
    /// Creates a scrollbar state machine. When `auto_hide` is `true`, the scrollbar begins
    /// `Hidden` and fades back to `Hidden` `750ms` after the last scroll/pointer activity; when
    /// `false`, overflowing scrollbars rest in `OverlayThin` and expand to `HoverExpanded` on hover.
    pub const fn new(auto_hide: bool) -> Self {
        Self {
            auto_hide,
            state: if auto_hide {
                MacScrollbarState::Hidden
            } else {
                MacScrollbarState::OverlayThin
            },
            hovered: false,
            dragging: false,
            last_activity_secs: None,
        }
    }

    #[inline]
    pub const fn state(&self) -> MacScrollbarState {
        self.state
    }

    #[inline]
    pub const fn auto_hide(&self) -> bool {
        self.auto_hide
    }

    #[inline]
    pub fn set_auto_hide(&mut self, auto_hide: bool) {
        self.auto_hide = auto_hide;
        if !auto_hide && self.state == MacScrollbarState::Hidden {
            self.state = MacScrollbarState::OverlayThin;
        }
    }

    /// Notifies the controller that viewport scroll activity occurred at `now_secs`.
    pub fn on_scroll(&mut self, now_secs: f64) {
        self.last_activity_secs = Some(now_secs);
        if self.hovered || self.dragging {
            self.state = MacScrollbarState::HoverExpanded;
        } else {
            self.state = MacScrollbarState::OverlayThin;
        }
    }

    /// Notifies the controller that pointer hover over the `14pt` edge zone changed.
    pub fn on_hover_change(&mut self, inside: bool, now_secs: f64) {
        self.hovered = inside;
        self.last_activity_secs = Some(now_secs);
        self.refresh_state();
    }

    /// Evaluates edge proximity against `SCROLLBAR_HOVER_ZONE_DIP` (`14.0 DIP`).
    pub fn on_pointer_distance_from_edge(&mut self, distance_dip: f32, now_secs: f64) {
        let inside = distance_dip.is_finite() && distance_dip <= SCROLLBAR_HOVER_ZONE_DIP;
        if inside != self.hovered {
            self.on_hover_change(inside, now_secs);
        }
    }

    /// Notifies the controller that a thumb drag or track page hold started or ended.
    pub fn on_drag_change(&mut self, dragging: bool, now_secs: f64) {
        self.dragging = dragging;
        self.last_activity_secs = Some(now_secs);
        self.refresh_state();
    }

    fn refresh_state(&mut self) {
        if self.hovered || self.dragging {
            self.state = MacScrollbarState::HoverExpanded;
        } else {
            self.state = MacScrollbarState::OverlayThin;
        }
    }

    /// Advances the `750ms` auto-hide timer at `now_secs` (returns the updated state).
    pub fn tick(&mut self, now_secs: f64) -> MacScrollbarState {
        if !self.auto_hide || self.hovered || self.dragging {
            return self.state;
        }
        if self.state == MacScrollbarState::OverlayThin {
            let delay_secs = SCROLLBAR_HIDE_DELAY_MS as f64 / 1000.0;
            if let Some(last) = self.last_activity_secs {
                if now_secs - last >= delay_secs {
                    self.state = MacScrollbarState::Hidden;
                }
            } else {
                self.state = MacScrollbarState::Hidden;
            }
        }
        self.state
    }

    /// Returns the wall-clock deadline when `OverlayThin` should transition to `Hidden` (so the
    /// caller can schedule a single `tx.wake_at(due)` with zero idle polling).
    pub fn hide_deadline_secs(&self) -> Option<f64> {
        if !self.auto_hide
            || self.hovered
            || self.dragging
            || self.state != MacScrollbarState::OverlayThin
        {
            return None;
        }
        self.last_activity_secs
            .map(|t| t + (SCROLLBAR_HIDE_DELAY_MS as f64 / 1000.0))
    }

    /// Target opacity (`0.0` when non-overflowing or `Hidden`, `1.0` otherwise).
    #[inline]
    pub const fn target_opacity(&self, overflowing: bool) -> f32 {
        if !overflowing || matches!(self.state, MacScrollbarState::Hidden) {
            0.0
        } else {
            1.0
        }
    }

    /// Target thumb cross-axis thickness (`6.0` thin vs `10.0` expanded).
    #[inline]
    pub const fn target_thumb_width(&self) -> f32 {
        match self.state {
            MacScrollbarState::HoverExpanded => SCROLLBAR_THUMB_EXPANDED_WIDTH_DIP,
            MacScrollbarState::Hidden | MacScrollbarState::OverlayThin => {
                SCROLLBAR_THUMB_REST_WIDTH_DIP
            }
        }
    }

    /// Whether the frosted track background groove & inner hairline are visible.
    #[inline]
    pub const fn target_track_visible(&self) -> bool {
        matches!(self.state, MacScrollbarState::HoverExpanded)
    }
}

impl Default for MacScrollbarController {
    fn default() -> Self {
        Self::new(false)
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
fn scrollbar_thumb_rect_for_axis_mode(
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
fn scrollbar_thumb_rect_for_axis(
    axis: MacScrollbarAxis,
    start: f32,
    length: f32,
    expanded: bool,
) -> [f32; 4] {
    scrollbar_thumb_rect_for_axis_mode(axis, start, length, expanded, false)
}

#[inline]
fn scrollbar_thumb_color(theme: &MacTheme, hovered: bool, dragging: bool) -> Color {
    let base = theme.palette().scrollbar;
    if theme.reduce_transparency {
        return if theme.dark {
            if dragging {
                srgb_rgba(232, 234, 240, 0.99)
            } else if hovered {
                srgb_rgba(212, 214, 222, 0.98)
            } else {
                srgb_rgba(186, 188, 196, 0.96)
            }
        } else if dragging {
            srgb_rgba(44, 46, 52, 0.99)
        } else if hovered {
            srgb_rgba(68, 70, 78, 0.98)
        } else {
            srgb_rgba(92, 94, 102, 0.96)
        };
    }
    if theme.high_contrast {
        let a = if dragging {
            0.95
        } else if hovered {
            0.85
        } else {
            base.a.max(0.68)
        };
        return base.alpha(a);
    }
    // Preserve native `Miscellaneous/Scrollbar` (`4336:13186`) resting opacity verbatim:
    // Light `#000000@0.50` / Dark `#FFFFFF@0.55`.
    if !hovered && !dragging {
        return base;
    }
    let alpha = if theme.dark {
        if dragging { 0.80 } else { 0.68 }
    } else if dragging {
        0.74
    } else {
        0.62
    };
    base.alpha(alpha)
}

#[inline]
fn scrollbar_track_color(theme: &MacTheme, expanded: bool) -> Color {
    if !expanded {
        return Color::TRANSPARENT;
    }
    if theme.reduce_transparency {
        return if theme.dark {
            srgb_rgba(44, 46, 52, 0.96)
        } else {
            srgb_rgba(232, 234, 238, 0.96)
        };
    }
    if theme.dark {
        Color::WHITE.alpha(if theme.high_contrast { 0.14 } else { 0.08 })
    } else {
        Color::BLACK.alpha(if theme.high_contrast { 0.12 } else { 0.06 })
    }
}

#[inline]
fn scrollbar_track_edge_color(theme: &MacTheme) -> Color {
    if theme.reduce_transparency {
        return if theme.dark {
            Color::WHITE.alpha(0.28)
        } else {
            Color::BLACK.alpha(0.24)
        };
    }
    if theme.dark {
        Color::WHITE.alpha(if theme.high_contrast { 0.24 } else { 0.10 })
    } else {
        Color::BLACK.alpha(if theme.high_contrast { 0.22 } else { 0.08 })
    }
}

#[derive(Clone, Debug)]
struct TrackPageHold {
    direction: i32,
    pointer_axis_dip: f32,
    repeater: HoldRepeater,
}

#[derive(Clone, Debug)]
enum ScrollDragMode {
    None,
    Thumb { grab_dip: f32 },
    TrackPage(TrackPageHold),
}

struct AxisScrollTrack {
    axis: MacScrollbarAxis,
    last_thumb_rect: Mutex<[f32; 4]>,
    drag_mode: Mutex<ScrollDragMode>,
    controller: Mutex<MacScrollbarController>,
    overlay_pinned: AtomicBool,
    hovered: AtomicBool,
    dragging: AtomicBool,
    overflowing: AtomicBool,
    thumb_rect: Live<[f32; 4]>,
    thumb_fill: Live<Color>,
    track_fill: Live<Color>,
    track_edge_opacity: Live<f32>,
    opacity: Live<f32>,
}

impl AxisScrollTrack {
    fn new(axis: MacScrollbarAxis) -> Self {
        let default_theme = MacTheme::light();
        Self {
            axis,
            last_thumb_rect: Mutex::new([0.0; 4]),
            drag_mode: Mutex::new(ScrollDragMode::None),
            controller: Mutex::new(MacScrollbarController::new(false)),
            overlay_pinned: AtomicBool::new(false),
            hovered: AtomicBool::new(false),
            dragging: AtomicBool::new(false),
            overflowing: AtomicBool::new(false),
            thumb_rect: Live::new([0.0; 4]),
            thumb_fill: Live::new(scrollbar_thumb_color(&default_theme, false, false)),
            track_fill: Live::new(Color::TRANSPARENT),
            track_edge_opacity: Live::new(0.0),
            opacity: Live::new(0.0),
        }
    }

    #[inline]
    fn is_overlay_pinned(&self) -> bool {
        self.overlay_pinned.load(Ordering::Relaxed)
    }

    #[inline]
    fn thumb_main_inset(&self) -> f32 {
        if self.is_overlay_pinned() {
            // The overlay track itself already pins `OVERLAY_SCROLLBAR_END_MARGIN_DIP` (`4.0 DIP`)
            // on both leading and trailing ends, so the thumb travels the full pinned track span.
            0.0
        } else {
            SCROLLBAR_INSET_DIP
        }
    }

    fn set_auto_hide(&self, auto_hide: bool) {
        if let Ok(mut ctrl) = self.controller.lock() {
            ctrl.set_auto_hide(auto_hide);
        }
    }

    fn state(&self) -> MacScrollbarState {
        self.controller
            .lock()
            .map(|c| c.state())
            .unwrap_or(MacScrollbarState::OverlayThin)
    }

    fn thumb_rect_snapshot(&self) -> [f32; 4] {
        *self
            .last_thumb_rect
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    fn sync_visuals(&self, pos: ScrollPos, theme: &MacTheme, instant: bool) {
        let hovered = self.hovered.load(Ordering::Relaxed);
        let dragging = self.dragging.load(Ordering::Relaxed);
        let overlay_pinned = self.is_overlay_pinned();
        let main_inset = self.thumb_main_inset();
        let (expanded, target_op_when_overflow, thumb_w) = {
            let ctrl = self.controller.lock().unwrap_or_else(|e| e.into_inner());
            (
                ctrl.target_track_visible(),
                ctrl.target_opacity(true),
                ctrl.target_thumb_width(),
            )
        };
        let thumb_color = scrollbar_thumb_color(theme, hovered, dragging);
        let track_color = scrollbar_track_color(theme, expanded);
        let edge_op = if expanded { 1.0 } else { 0.0 };

        if instant || theme.reduce_motion {
            self.thumb_fill.snap(thumb_color);
            self.track_fill.snap(track_color);
            self.track_edge_opacity.snap(edge_op);
        } else {
            self.thumb_fill.set(thumb_color);
            self.track_fill.set(track_color);
            self.track_edge_opacity.set(edge_op);
        }

        if let Some((start, len, _)) = compute_mac_scrollbar_thumb_metrics_axis_with_width(
            pos,
            self.axis,
            main_inset,
            SCROLLBAR_MIN_THUMB_DIP,
            thumb_w,
        ) {
            let rect = scrollbar_thumb_rect_for_axis_mode(
                self.axis,
                start,
                len,
                expanded,
                overlay_pinned,
            );
            self.overflowing.store(true, Ordering::Relaxed);
            if let Ok(mut last) = self.last_thumb_rect.lock() {
                *last = rect;
            }
            if instant || theme.reduce_motion {
                self.thumb_rect.snap(rect);
                self.opacity.snap(target_op_when_overflow);
            } else {
                self.thumb_rect.set(rect);
                self.opacity.set(target_op_when_overflow);
            }
        } else {
            self.overflowing.store(false, Ordering::Relaxed);
            if let Ok(mut last) = self.last_thumb_rect.lock() {
                *last = [0.0; 4];
            }
            self.opacity.snap(0.0);
            self.track_edge_opacity.snap(0.0);
            self.thumb_rect.snap([0.0; 4]);
        }
    }

    fn on_viewport_scroll(&self, pos: ScrollPos, theme: &MacTheme, now_secs: f64) {
        let overlay_pinned = self.is_overlay_pinned();
        let main_inset = self.thumb_main_inset();
        let (expanded, target_op, thumb_w, auto_hide) = {
            let mut ctrl = self.controller.lock().unwrap_or_else(|e| e.into_inner());
            if pos.offset[self.axis.index()].abs() > 0.01 || !ctrl.auto_hide() {
                ctrl.on_scroll(now_secs);
            }
            (
                ctrl.target_track_visible(),
                ctrl.target_opacity(true),
                ctrl.target_thumb_width(),
                ctrl.auto_hide(),
            )
        };
        if let Some((start, len, _)) = compute_mac_scrollbar_thumb_metrics_axis_with_width(
            pos,
            self.axis,
            main_inset,
            SCROLLBAR_MIN_THUMB_DIP,
            thumb_w,
        ) {
            let rect = scrollbar_thumb_rect_for_axis_mode(
                self.axis,
                start,
                len,
                expanded,
                overlay_pinned,
            );
            self.overflowing.store(true, Ordering::Relaxed);
            if let Ok(mut last) = self.last_thumb_rect.lock() {
                *last = rect;
            }
            // Snap thumb position during active scrolling for 1:1 tracking with zero lag.
            self.thumb_rect.snap(rect);
            if !auto_hide || theme.reduce_motion {
                self.opacity.snap(target_op);
            } else {
                self.opacity.set(target_op);
            }
        } else {
            self.overflowing.store(false, Ordering::Relaxed);
            if let Ok(mut last) = self.last_thumb_rect.lock() {
                *last = [0.0; 4];
            }
            self.opacity.snap(0.0);
            self.thumb_rect.snap([0.0; 4]);
        }
    }
}

/// Internal live-binding state shared between a [`MacScrollArea`] viewport and its vertical and/or
/// horizontal [`MacScrollbar`]s.
#[derive(Clone)]
pub struct MacScrollState {
    inner: Arc<MacScrollTracker>,
}

impl Default for MacScrollState {
    fn default() -> Self {
        Self::new()
    }
}

impl MacScrollState {
    /// Creates a new reactive scroll state handle.
    pub fn new() -> Self {
        Self {
            inner: Arc::new(MacScrollTracker::new()),
        }
    }

    /// Current vertical scroll offset in DIPs reported by Rune's scroll viewport.
    pub fn current_offset_y(&self) -> f32 {
        self.inner.current_offset_y()
    }

    /// Current horizontal scroll offset in DIPs reported by Rune's scroll viewport.
    pub fn current_offset_x(&self) -> f32 {
        self.inner.current_offset_x()
    }

    /// Maximum vertical scroll offset in DIPs (`> 0.0` when content overflows vertically).
    pub fn max_scroll_y(&self) -> f32 {
        self.inner.scroll_pos().max[1].max(0.0)
    }

    /// Maximum horizontal scroll offset in DIPs (`> 0.0` when content overflows horizontally).
    pub fn max_scroll_x(&self) -> f32 {
        self.inner.scroll_pos().max[0].max(0.0)
    }

    /// Returns `true` when the viewport currently overflows vertically.
    pub fn is_overflowing(&self) -> bool {
        self.inner.vertical.overflowing.load(Ordering::Relaxed)
    }

    /// Returns `true` when the viewport currently overflows horizontally.
    pub fn is_overflowing_x(&self) -> bool {
        self.inner.horizontal.overflowing.load(Ordering::Relaxed)
    }

    /// Latest [`ScrollPos`] reported by Rune.
    pub fn scroll_pos(&self) -> ScrollPos {
        self.inner.scroll_pos()
    }

    /// Latest vertical thumb rectangle `[x, y, w, h]` inside the `12pt` scrollbar track.
    pub fn thumb_rect(&self) -> [f32; 4] {
        self.inner.vertical.thumb_rect_snapshot()
    }

    /// Latest horizontal thumb rectangle `[x, y, w, h]` inside the `12pt` scrollbar track.
    pub fn thumb_rect_x(&self) -> [f32; 4] {
        self.inner.horizontal.thumb_rect_snapshot()
    }

    /// Current 3-state visibility/morph state of the vertical scrollbar.
    pub fn scrollbar_state(&self) -> MacScrollbarState {
        self.inner.vertical.state()
    }

    /// Current 3-state visibility/morph state of the horizontal scrollbar.
    pub fn scrollbar_state_x(&self) -> MacScrollbarState {
        self.inner.horizontal.state()
    }

    /// Advances the `750ms` auto-hide timer on both axes at `now_secs` (no-op unless `auto_hide`
    /// is enabled).
    pub fn tick_auto_hide(&self, now_secs: f64) {
        self.inner.tick_auto_hide(now_secs);
    }

    /// Evaluates the effective top/bottom edge-feather state for `edge_style` at the current
    /// scroll offset (`Hard` always disables both; `Soft` enables top iff `scroll_y > 0.5` and
    /// bottom iff `scroll_y < max_scroll - 0.5`).
    pub fn edge_fade_state(&self, edge_style: ScrollEdgeStyle) -> ScrollEdgeFadeState {
        compute_scroll_edge_fade_state(edge_style, self.current_offset_y(), self.max_scroll_y())
    }

    /// Synchronizes the cached vertical offset snapshot (clamped to `[0.0, max_scroll_y]`) and
    /// overlay thumb geometry immediately alongside programmatic `Tx::scroll_to_y` /
    /// `Tx::scroll_to_bottom_instant` calls so offset badges update on the same frame.
    pub fn sync_offset_y_hint(&self, offset_y: f32) {
        self.inner.sync_offset_y_hint(offset_y);
    }
}

struct MacScrollTracker {
    pos: Mutex<ScrollPos>,
    theme_snapshot: Mutex<MacTheme>,
    v_top_inset: Mutex<f32>,
    corner_inset: Mutex<f32>,
    started_at: Instant,
    vertical: AxisScrollTrack,
    horizontal: AxisScrollTrack,
}

impl MacScrollTracker {
    fn new() -> Self {
        Self {
            pos: Mutex::new(ScrollPos::default()),
            theme_snapshot: Mutex::new(MacTheme::light()),
            v_top_inset: Mutex::new(0.0),
            corner_inset: Mutex::new(0.0),
            started_at: Instant::now(),
            vertical: AxisScrollTrack::new(MacScrollbarAxis::Vertical),
            horizontal: AxisScrollTrack::new(MacScrollbarAxis::Horizontal),
        }
    }

    fn set_v_top_inset(&self, inset: f32) {
        if let Ok(mut slot) = self.v_top_inset.lock() {
            *slot = if inset.is_finite() { inset.max(0.0) } else { 0.0 };
        }
    }

    fn set_corner_inset(&self, inset: f32) {
        if let Ok(mut slot) = self.corner_inset.lock() {
            *slot = if inset.is_finite() { inset.max(0.0) } else { 0.0 };
        }
    }

    fn set_overlay_pinned(&self, axes: MacScrollAxes, overlay: bool) {
        if axes.has_vertical() {
            self.vertical.overlay_pinned.store(overlay, Ordering::Relaxed);
        }
        if axes.has_horizontal() {
            self.horizontal.overlay_pinned.store(overlay, Ordering::Relaxed);
        }
    }

    fn adjusted_pos_for_axis(&self, mut pos: ScrollPos, axis: MacScrollbarAxis) -> ScrollPos {
        let overlay = self.axis_track(axis).is_overlay_pinned();
        let corner = *self.corner_inset.lock().unwrap_or_else(|e| e.into_inner());
        let trim = match axis {
            MacScrollbarAxis::Vertical => {
                let top = *self.v_top_inset.lock().unwrap_or_else(|e| e.into_inner());
                if overlay {
                    top + corner + OVERLAY_SCROLLBAR_END_MARGIN_DIP * 2.0
                } else {
                    top
                }
            }
            MacScrollbarAxis::Horizontal => {
                if overlay {
                    corner + OVERLAY_SCROLLBAR_END_MARGIN_DIP * 2.0
                } else {
                    0.0
                }
            }
        };
        if trim > 0.0 {
            let idx = axis.index();
            if pos.drawn[idx] > trim + 12.0 {
                pos.drawn[idx] -= trim;
            }
            if pos.viewport[idx] > trim + 12.0 {
                pos.viewport[idx] -= trim;
            }
        }
        pos
    }

    #[inline]
    fn now_secs(&self) -> f64 {
        self.started_at.elapsed().as_secs_f64()
    }

    #[inline]
    fn axis_track(&self, axis: MacScrollbarAxis) -> &AxisScrollTrack {
        match axis {
            MacScrollbarAxis::Vertical => &self.vertical,
            MacScrollbarAxis::Horizontal => &self.horizontal,
        }
    }

    fn scroll_pos(&self) -> ScrollPos {
        *self.pos.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn theme(&self) -> MacTheme {
        *self
            .theme_snapshot
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    fn current_offset_y(&self) -> f32 {
        self.scroll_pos().offset[1].max(0.0)
    }

    fn current_offset_x(&self) -> f32 {
        self.scroll_pos().offset[0].max(0.0)
    }

    fn set_auto_hide(&self, auto_hide: bool) {
        self.vertical.set_auto_hide(auto_hide);
        self.horizontal.set_auto_hide(auto_hide);
    }

    fn set_theme(&self, theme: &MacTheme) {
        if let Ok(mut slot) = self.theme_snapshot.lock() {
            *slot = *theme;
        }
        let pos = self.scroll_pos();
        self.vertical.sync_visuals(
            self.adjusted_pos_for_axis(pos, MacScrollbarAxis::Vertical),
            theme,
            true,
        );
        self.horizontal.sync_visuals(
            self.adjusted_pos_for_axis(pos, MacScrollbarAxis::Horizontal),
            theme,
            true,
        );
    }

    fn sync_axis(&self, axis: MacScrollbarAxis, instant: bool) {
        let theme = self.theme();
        let pos = self.adjusted_pos_for_axis(self.scroll_pos(), axis);
        self.axis_track(axis).sync_visuals(pos, &theme, instant);
    }

    fn sync_offset_y_hint(&self, offset_y: f32) {
        let updated = {
            let mut slot = self.pos.lock().unwrap_or_else(|e| e.into_inner());
            let max_y = slot.max[1].max(0.0);
            let clamped = if offset_y.is_finite() {
                offset_y.clamp(0.0, max_y)
            } else {
                0.0
            };
            slot.offset[1] = clamped;
            *slot
        };
        let theme = self.theme();
        let now = self.now_secs();
        self.vertical.on_viewport_scroll(
            self.adjusted_pos_for_axis(updated, MacScrollbarAxis::Vertical),
            &theme,
            now,
        );
    }

    fn tick_auto_hide(&self, now_secs: f64) {
        let theme = self.theme();
        let raw_pos = self.scroll_pos();
        for axis_track in [&self.vertical, &self.horizontal] {
            let changed = {
                let mut ctrl = axis_track
                    .controller
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let prev = ctrl.state();
                ctrl.tick(now_secs) != prev
            };
            if changed {
                let pos = self.adjusted_pos_for_axis(raw_pos, axis_track.axis);
                axis_track.sync_visuals(pos, &theme, false);
            }
        }
    }

    fn on_viewport_scroll(&self, pos: ScrollPos) {
        if let Ok(mut slot) = self.pos.lock() {
            *slot = pos;
        }
        let theme = self.theme();
        let now = self.now_secs();
        self.vertical.on_viewport_scroll(
            self.adjusted_pos_for_axis(pos, MacScrollbarAxis::Vertical),
            &theme,
            now,
        );
        self.horizontal.on_viewport_scroll(
            self.adjusted_pos_for_axis(pos, MacScrollbarAxis::Horizontal),
            &theme,
            now,
        );
    }
}

type ScrollTrackerCache = Vec<((u64, String), Arc<MacScrollTracker>)>;

thread_local! {
    static AUTO_SCROLL_TRACKERS: RefCell<ScrollTrackerCache> =
        const { RefCell::new(Vec::new()) };
}

fn cached_scroll_tracker(area_path: &str) -> Arc<MacScrollTracker> {
    let key = (rune::current_runtime_id(), area_path.to_owned());
    AUTO_SCROLL_TRACKERS.with(|cache| {
        let mut entries = cache.borrow_mut();
        if let Some((_, existing)) = entries.iter().find(|(k, _)| *k == key) {
            return Arc::clone(existing);
        }
        if entries.len() >= MAX_CACHED_SCROLL_TRACKERS {
            entries.retain(|(_, t)| Arc::strong_count(t) > 1);
            if entries.len() >= MAX_CACHED_SCROLL_TRACKERS {
                entries.clear();
            }
        }
        let tracker = Arc::new(MacScrollTracker::new());
        entries.push((key, Arc::clone(&tracker)));
        tracker
    })
}

/// Interactive `12pt` wide (or tall when horizontal) macOS 27 adaptive overlay scrollbar paired
/// with a scroll viewport.
///
/// Uses `SCROLLBAR_TRACK_WIDTH_DIP` (`12.0`), `SCROLLBAR_INSET_DIP` (`3.0`), `6.0 DIP` thin /
/// `10.0 DIP` hover-expanded capsule thumb, `8.0 DIP` minimum thumb length, native `0.50 / 0.55`
/// token opacities, `HoldRepeater` track paging, and `Option + Click` direct jump-and-drag.
pub struct MacScrollbar {
    key: String,
    target_viewport: String,
    state: MacScrollState,
    axis: MacScrollbarAxis,
    auto_hide: bool,
}

impl MacScrollbar {
    /// Creates a draggable vertical scrollbar targeting the scroll viewport at `target_viewport`.
    pub fn new(target_viewport: impl Into<String>, state: &MacScrollState) -> Self {
        Self {
            key: "mac-scrollbar".into(),
            target_viewport: target_viewport.into(),
            state: state.clone(),
            axis: MacScrollbarAxis::Vertical,
            auto_hide: false,
        }
    }

    /// Creates a draggable horizontal scrollbar targeting the scroll viewport at `target_viewport`.
    pub fn horizontal(target_viewport: impl Into<String>, state: &MacScrollState) -> Self {
        Self::new(target_viewport, state)
            .key("mac-scrollbar-x")
            .axis(MacScrollbarAxis::Horizontal)
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = key.into();
        self
    }

    /// Chooses `Vertical` (default) or `Horizontal` orientation.
    pub fn axis(mut self, axis: MacScrollbarAxis) -> Self {
        self.axis = axis;
        self
    }

    /// Enables `750ms` idle auto-hide (`Hidden <-> OverlayThin <-> HoverExpanded`).
    pub fn auto_hide(mut self, auto_hide: bool) -> Self {
        self.auto_hide = auto_hide;
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let tracker = Arc::clone(&self.state.inner);
        tracker
            .axis_track(self.axis)
            .overlay_pinned
            .store(false, Ordering::Relaxed);
        tracker.set_auto_hide(self.auto_hide);
        tracker.set_theme(theme);
        tracker.sync_axis(self.axis, true);
        build_scrollbar_track(
            self.key,
            self.target_viewport,
            tracker,
            theme,
            self.axis,
            false,
            0.0,
            0.0,
        )
    }
}

fn emit_page_step(
    axis: MacScrollbarAxis,
    target: &str,
    pos: ScrollPos,
    direction: i32,
    tx: &mut Tx,
) {
    match axis {
        MacScrollbarAxis::Vertical => {
            tx.scroll_bar_page(target, direction);
        }
        MacScrollbarAxis::Horizontal => {
            let vp_w = if pos.drawn[0] > 1.0 {
                pos.drawn[0]
            } else {
                pos.viewport[0]
            };
            let page = (vp_w * 0.90).max(16.0);
            let next_x = (pos.offset[0] + direction as f32 * page).clamp(0.0, pos.max[0].max(0.0));
            tx.scroll_bar_to(target, next_x, pos.offset[1]);
        }
    }
}

fn emit_scroll_axis_to(
    axis: MacScrollbarAxis,
    target: &str,
    pos: ScrollPos,
    value: f32,
    tx: &mut Tx,
) {
    match axis {
        MacScrollbarAxis::Vertical => tx.scroll_bar_to(target, pos.offset[0], value),
        MacScrollbarAxis::Horizontal => tx.scroll_bar_to(target, value, pos.offset[1]),
    }
}

#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_lines)]
fn build_scrollbar_track(
    key: String,
    target_viewport: String,
    tracker: Arc<MacScrollTracker>,
    theme: &MacTheme,
    axis: MacScrollbarAxis,
    overlay_pinned: bool,
    corner_inset: f32,
    top_inset: f32,
) -> El {
    let tint_spring = if theme.reduce_motion {
        Spring::NONE
    } else {
        Spring::new(0.14, 0.0)
    };
    let expand_spring = if theme.reduce_motion {
        Spring::NONE
    } else {
        SCROLLBAR_EXPAND_SPRING
    };
    let reveal_spring = if theme.reduce_motion {
        Spring::NONE
    } else {
        SCROLLBAR_REVEAL_SPRING
    };

    let hover_tracker = Arc::clone(&tracker);
    let drag_tracker = Arc::clone(&tracker);
    let drag_target = target_viewport.clone();

    let mut track = el().key(key);
    match (axis, overlay_pinned) {
        (MacScrollbarAxis::Vertical, true) => {
            track = track
                .pin(
                    None,
                    Some(top_inset + OVERLAY_SCROLLBAR_END_MARGIN_DIP),
                    Some(OVERLAY_SCROLLBAR_EDGE_MARGIN_DIP),
                    Some(corner_inset + OVERLAY_SCROLLBAR_END_MARGIN_DIP),
                )
                .w(SCROLLBAR_TRACK_WIDTH_DIP);
        }
        (MacScrollbarAxis::Vertical, false) => {
            track = track.h_full().w(SCROLLBAR_TRACK_WIDTH_DIP);
        }
        (MacScrollbarAxis::Horizontal, true) => {
            track = track
                .pin(
                    Some(OVERLAY_SCROLLBAR_END_MARGIN_DIP),
                    None,
                    Some(corner_inset + OVERLAY_SCROLLBAR_END_MARGIN_DIP),
                    Some(OVERLAY_SCROLLBAR_EDGE_MARGIN_DIP),
                )
                .h(SCROLLBAR_TRACK_WIDTH_DIP);
        }
        (MacScrollbarAxis::Horizontal, false) => {
            track = track.w_full().h(SCROLLBAR_TRACK_WIDTH_DIP);
        }
    }

    let axis_state = tracker.axis_track(axis);
    let edge_color = scrollbar_track_edge_color(theme);
    let edge_line = match axis {
        MacScrollbarAxis::Vertical => el()
            .key("mac-scroll-track-edge")
            .pin(Some(0.0), Some(0.0), None, Some(0.0))
            .w(theme.hairline_dip())
            .fill(edge_color)
            .live_opacity(axis_state.track_edge_opacity.smooth(tint_spring))
            .a11y_hidden(),
        MacScrollbarAxis::Horizontal => el()
            .key("mac-scroll-track-edge")
            .pin(Some(0.0), Some(0.0), Some(0.0), None)
            .h(theme.hairline_dip())
            .fill(edge_color)
            .live_opacity(axis_state.track_edge_opacity.smooth(tint_spring))
            .a11y_hidden(),
    };

    track
        .radius(SCROLLBAR_TRACK_WIDTH_DIP * 0.5)
        .live_fill(axis_state.track_fill.smooth(tint_spring))
        .live_opacity(axis_state.opacity.smooth(reveal_spring))
        .wheel_scrolls(target_viewport)
        .a11y_hidden()
        .hit()
        .on_hover_change_any(move |inside: bool, tx: &mut Tx| {
            tx.live_only();
            let now = hover_tracker.now_secs();
            let axis_tr = hover_tracker.axis_track(axis);
            axis_tr.hovered.store(inside, Ordering::Relaxed);
            if let Ok(mut ctrl) = axis_tr.controller.lock() {
                ctrl.on_hover_change(inside, now);
                if let Some(due) = ctrl.hide_deadline_secs() {
                    let wait = (due - now).max(0.0);
                    tx.wake_at(tx.clock() + wait);
                }
            }
            hover_tracker.sync_axis(axis, false);
        })
        .on_drag_any(move |d: &mut Drag, tx: &mut Tx| {
            tx.live_only();
            let pos = drag_tracker.adjusted_pos_for_axis(drag_tracker.scroll_pos(), axis);
            let axis_tr = drag_tracker.axis_track(axis);
            let thumb_w = axis_tr
                .controller
                .lock()
                .map(|c| c.target_thumb_width())
                .unwrap_or(SCROLLBAR_THUMB_EXPANDED_WIDTH_DIP);
            let main_inset = axis_tr.thumb_main_inset();
            let Some((thumb_start, thumb_len, travel)) =
                compute_mac_scrollbar_thumb_metrics_axis_with_width(
                    pos,
                    axis,
                    main_inset,
                    SCROLLBAR_MIN_THUMB_DIP,
                    thumb_w,
                )
            else {
                axis_tr.dragging.store(false, Ordering::Relaxed);
                if let Ok(mut mode) = axis_tr.drag_mode.lock() {
                    *mode = ScrollDragMode::None;
                }
                return;
            };

            let ptr_axis = match axis {
                MacScrollbarAxis::Vertical => d.y,
                MacScrollbarAxis::Horizontal => d.x,
            };
            let max_scroll = pos.max[axis.index()].max(0.0);
            let now_secs = drag_tracker.now_secs();

            match d.phase {
                Phase::Down => {
                    axis_tr.dragging.store(true, Ordering::Relaxed);
                    if let Ok(mut ctrl) = axis_tr.controller.lock() {
                        ctrl.on_drag_change(true, now_secs);
                    }
                    let on_thumb =
                        ptr_axis >= thumb_start - 6.0 && ptr_axis <= thumb_start + thumb_len + 6.0;
                    if on_thumb {
                        if let Ok(mut mode) = axis_tr.drag_mode.lock() {
                            *mode = ScrollDragMode::Thumb {
                                grab_dip: (ptr_axis - thumb_start).clamp(0.0, thumb_len),
                            };
                        }
                        drag_tracker.sync_axis(axis, false);
                        return;
                    }

                    // `Option + Click` (`interactions.md` §4.1): proportional jump centering the
                    // thumb on the pointer and immediately switching into live thumb drag.
                    if tx.mods().alt {
                        let half_thumb = thumb_len * 0.5;
                        if let Ok(mut mode) = axis_tr.drag_mode.lock() {
                            *mode = ScrollDragMode::Thumb {
                                grab_dip: half_thumb,
                            };
                        }
                        let target_start =
                            (ptr_axis - half_thumb).clamp(main_inset, main_inset + travel);
                        let frac = if travel > 0.0 {
                            ((target_start - main_inset) / travel).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        emit_scroll_axis_to(axis, &drag_target, pos, frac * max_scroll, tx);
                        drag_tracker.sync_axis(axis, false);
                        return;
                    }

                    // Default blank-track click: page step driven by `HoldRepeater`
                    // (`400ms -> 90ms -> 35ms`).
                    let direction = if ptr_axis < thumb_start { -1 } else { 1 };
                    let mut repeater = HoldRepeater::new();
                    let _ = repeater.start_at(Instant::now());
                    if let Ok(mut mode) = axis_tr.drag_mode.lock() {
                        *mode = ScrollDragMode::TrackPage(TrackPageHold {
                            direction,
                            pointer_axis_dip: ptr_axis,
                            repeater,
                        });
                    }
                    emit_page_step(axis, &drag_target, pos, direction, tx);
                    tx.drag_repeat_after(Duration::from_millis(HOLD_INITIAL_DELAY_MS as u64));
                    drag_tracker.sync_axis(axis, false);
                }
                Phase::Move => {
                    if !axis_tr.dragging.load(Ordering::Relaxed) {
                        return;
                    }
                    let mut mode_guard = axis_tr
                        .drag_mode
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    match &mut *mode_guard {
                        ScrollDragMode::Thumb { grab_dip } => {
                            let target_start =
                                (ptr_axis - *grab_dip).clamp(main_inset, main_inset + travel);
                            let frac = if travel > 0.0 {
                                ((target_start - main_inset) / travel).clamp(0.0, 1.0)
                            } else {
                                0.0
                            };
                            emit_scroll_axis_to(axis, &drag_target, pos, frac * max_scroll, tx);
                        }
                        ScrollDragMode::TrackPage(hold) => {
                            hold.pointer_axis_dip = ptr_axis;
                            let still_beyond = if hold.direction < 0 {
                                hold.pointer_axis_dip < thumb_start
                            } else {
                                hold.pointer_axis_dip > thumb_start + thumb_len
                            };
                            let now_inst = Instant::now();
                            hold.repeater.set_armed_inside_at(now_inst, still_beyond);
                            if tx.drag_repeat() {
                                if hold.repeater.tick_at(now_inst) && still_beyond {
                                    emit_page_step(axis, &drag_target, pos, hold.direction, tx);
                                }
                                let next_ms = if hold.repeater.held_active_ms()
                                    >= HOLD_TURBO_THRESHOLD_MS
                                {
                                    HOLD_TURBO_INTERVAL_MS
                                } else {
                                    HOLD_REPEAT_INTERVAL_MS
                                };
                                tx.drag_repeat_after(Duration::from_millis(next_ms as u64));
                            }
                        }
                        ScrollDragMode::None => {}
                    }
                }
                Phase::Up => {
                    axis_tr.dragging.store(false, Ordering::Relaxed);
                    if let Ok(mut mode) = axis_tr.drag_mode.lock() {
                        if let ScrollDragMode::TrackPage(hold) = &mut *mode {
                            hold.repeater.stop();
                        }
                        *mode = ScrollDragMode::None;
                    }
                    if let Ok(mut ctrl) = axis_tr.controller.lock() {
                        ctrl.on_drag_change(false, now_secs);
                        if let Some(due) = ctrl.hide_deadline_secs() {
                            let wait = (due - now_secs).max(0.0);
                            tx.wake_at(tx.clock() + wait);
                        }
                    }
                    drag_tracker.sync_axis(axis, false);
                }
            }
        })
        .child(edge_line)
        .child(
            el().key("mac-scroll-thumb")
                .absolute(0.0, 0.0)
                .live_rect(axis_state.thumb_rect.smooth(expand_spring))
                .radius(CAPSULE_RADIUS_DIP)
                .live_fill(axis_state.thumb_fill.smooth(tint_spring)),
        )
}

/// macOS 27 scrollable container pairing Rune's native [`ScrollSpec`] viewport,
/// [`ScrollEdgeStyle`] (`Soft` `18pt` in-viewport feather vs `Hard` strict concentric rounded
/// hard clip with zero blur overlays), optional inner-wall concentric rounded clipping
/// `(box.x + 1, box.y + 1, box.w - 2, box.h - 2, r - 1)`, and interactive vertical and/or
/// horizontal `12pt` [`MacScrollbar`]s with `3.0 DIP` edge and `4.0 DIP` end safe margins.
pub struct MacScrollArea {
    key: String,
    content: El,
    state: Option<MacScrollState>,
    axes: MacScrollAxes,
    edge_style: ScrollEdgeStyle,
    stick_bottom: bool,
    reserve_gutter: bool,
    show_scrollbar: bool,
    auto_hide: bool,
    width: Option<f32>,
    height: Option<f32>,
    max_height: Option<f32>,
    grow: Option<f32>,
    corner_radius: Option<f32>,
    inner_clip_inset: Option<f32>,
    scrollbar_top_inset: f32,
    on_scroll: Option<Rc<dyn Fn(ScrollPos)>>,
}

impl MacScrollArea {
    /// Creates a vertical scroll area wrapping `content` under `key`.
    pub fn new(key: impl Into<String>, content: El) -> Self {
        Self {
            key: key.into(),
            content,
            state: None,
            axes: MacScrollAxes::Vertical,
            edge_style: ScrollEdgeStyle::Soft,
            stick_bottom: false,
            reserve_gutter: true,
            show_scrollbar: true,
            auto_hide: false,
            width: None,
            height: None,
            max_height: None,
            grow: None,
            corner_radius: None,
            inner_clip_inset: None,
            scrollbar_top_inset: 0.0,
            on_scroll: None,
        }
    }

    /// Attaches an explicit [`MacScrollState`] handle for inspecting offsets or sharing state.
    pub fn state(mut self, state: &MacScrollState) -> Self {
        self.state = Some(state.clone());
        self
    }

    /// Configures scrolling along `Vertical` (default), `Horizontal`, or `Both` axes.
    pub fn axes(mut self, axes: MacScrollAxes) -> Self {
        self.axes = axes;
        self
    }

    /// Chooses `Soft` (`ScrollFade::feather(18.0)` inside the viewport) or `Hard` (strict
    /// concentric rounded hard clip with 100% disabled fade masks and edge blur bars).
    pub fn edge_style(mut self, style: ScrollEdgeStyle) -> Self {
        self.edge_style = style;
        self
    }

    /// Follows content growth at the bottom (`ScrollSpec::stick_bottom`).
    pub fn stick_bottom(mut self, stick: bool) -> Self {
        self.stick_bottom = stick;
        self
    }

    /// Reserves `SCROLLBAR_TRACK_WIDTH_DIP + OVERLAY_SCROLLBAR_EDGE_MARGIN_DIP` (`15pt`) trailing
    /// padding inside the viewport so the overlay scrollbar thumb never covers row content.
    pub fn reserve_gutter(mut self, reserve: bool) -> Self {
        self.reserve_gutter = reserve;
        self
    }

    /// Shows or hides the interactive edge [`MacScrollbar`]s.
    pub fn show_scrollbar(mut self, show: bool) -> Self {
        self.show_scrollbar = show;
        self
    }

    /// Enables `750ms` idle auto-hide (`Hidden <-> OverlayThin <-> HoverExpanded`).
    pub fn auto_hide(mut self, auto_hide: bool) -> Self {
        self.auto_hide = auto_hide;
        self
    }

    pub fn w(mut self, width: f32) -> Self {
        self.width = Some(width.max(0.0));
        self
    }

    pub fn h(mut self, height: f32) -> Self {
        self.height = Some(height.max(0.0));
        self
    }

    pub fn size(self, width: f32, height: f32) -> Self {
        self.w(width).h(height)
    }

    pub fn max_h(mut self, max_height: f32) -> Self {
        self.max_height = Some(max_height.max(0.0));
        self
    }

    pub fn grow(mut self, factor: f32) -> Self {
        self.grow = Some(factor.max(0.0));
        self
    }

    /// Configures the outer container's corner radius (in DIPs) so scrolled content, soft edge
    /// feathering, and overlay scrollbars are strictly clipped inside the concentric inner-wall
    /// continuous rounded rectangle `(box.x + inset, box.y + inset, box.w - 2*inset, box.h - 2*inset, r - inset)`
    /// (default `inset = 1.0 DIP`).
    pub fn corner_radius(mut self, radius_dip: f32) -> Self {
        if radius_dip.is_finite() && radius_dip > 0.0 {
            self.corner_radius = Some(radius_dip);
        } else {
            self.corner_radius = None;
        }
        self
    }

    /// Overrides the inner-wall clip inset (in DIPs). Defaults to `SCROLL_INNER_CLIP_INSET_DIP`
    /// (`1.0 DIP`) when [`Self::corner_radius`] is set, or `0.0 DIP` for frameless scroll areas.
    pub fn inner_clip_inset(mut self, inset_dip: f32) -> Self {
        self.inner_clip_inset = if inset_dip.is_finite() {
            Some(inset_dip.max(0.0))
        } else {
            Some(0.0)
        };
        self
    }

    /// Retained builder compatibility no-op: `ScrollEdgeStyle::Hard` ("清晰边缘") performs crisp
    /// concentric rounded viewport hard clipping without painting floating blur bars.
    pub fn hard_edge_height(self, _height: f32) -> Self {
        self
    }

    /// Top inset (in DIPs) for the vertical overlay scrollbar when the scroll viewport extends
    /// underneath a floating translucent top toolbar for live scroll-under blur penetration.
    pub fn scrollbar_top_inset(mut self, inset_dip: f32) -> Self {
        self.scrollbar_top_inset = if inset_dip.is_finite() {
            inset_dip.max(0.0)
        } else {
            0.0
        };
        self
    }

    /// Chains a read-only scroll-offset observer invoked in-frame as the viewport scrolls.
    pub fn on_scroll_offset(mut self, f: impl Fn(ScrollPos) + 'static) -> Self {
        self.on_scroll = Some(Rc::new(f));
        self
    }

    #[allow(clippy::too_many_lines)]
    pub fn build(self, theme: &MacTheme) -> El {
        let scroll_key = self.key.clone();
        let area_key = format!("{}-area", self.key);
        let clip_key = format!("{}-clip", self.key);
        let v_scrollbar_key = format!("{}-scrollbar", self.key);
        let h_scrollbar_key = format!("{}-scrollbar-x", self.key);
        let axes = self.axes;
        let auto_hide = self.auto_hide;

        let clip_inset = self.inner_clip_inset.unwrap_or(if self.corner_radius.is_some() {
            SCROLL_INNER_CLIP_INSET_DIP
        } else {
            0.0
        });
        let inner_radius = self.corner_radius.map(|r| (r - clip_inset).max(0.0));
        let uses_inner_clip_host = inner_radius.is_some() || clip_inset > 0.0;

        let mut viewport = col()
            .key(scroll_key.clone())
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .min_w(0.0);
        viewport = match axes {
            MacScrollAxes::Vertical => viewport.scroll(ScrollSpec {
                stick_bottom: self.stick_bottom,
            }),
            MacScrollAxes::Horizontal => viewport.scroll_x(),
            MacScrollAxes::Both => viewport.scroll_xy(),
        };

        let overlay_reserve = SCROLLBAR_TRACK_WIDTH_DIP + OVERLAY_SCROLLBAR_EDGE_MARGIN_DIP;
        let gutter_right = if self.show_scrollbar && self.reserve_gutter && axes.has_vertical() {
            overlay_reserve
        } else {
            0.0
        };
        let gutter_bottom = if self.show_scrollbar && self.reserve_gutter && axes.has_horizontal() {
            overlay_reserve
        } else {
            0.0
        };
        if gutter_right > 0.0 {
            viewport = viewport.pr(gutter_right);
        }
        if gutter_bottom > 0.0 {
            viewport = viewport.pb(gutter_bottom);
        }

        // Completely decouple `ScrollEdgeStyle::Hard` ("清晰边缘") from `ScrollEdgeStyle::Soft`
        // ("柔和羽化"):
        // - `Soft`: uses Rune's native in-viewport `ScrollFade::feather(18.0)` constrained to the
        //   inner clip box, with zero external blur strips.
        // - `Hard`: 100% disables `ScrollFade` and any edge blur overlays, leaving a razor-clean
        //   inner-wall concentric rounded hard clip.
        if self.edge_style == ScrollEdgeStyle::Soft && axes.has_vertical() {
            viewport = viewport.scroll_fade(ScrollFade::feather(SCROLL_EDGE_SOFT_FEATHER_DIP));
        }
        viewport = viewport.child(self.content);

        let mut outer = col().key(area_key).min_h(0.0).min_w(0.0);
        outer = match self.width {
            Some(w) => outer.w(w),
            None => outer.w_full(),
        };
        if let Some(h) = self.height {
            outer = outer.h(h);
        } else if let Some(g) = self.grow {
            outer = outer.grow(g);
        } else {
            outer = outer.grow(1.0);
        }
        if let Some(mh) = self.max_height {
            outer = outer.max_h(mh);
        }
        if clip_inset > 0.0 {
            outer = outer.padding(clip_inset);
        }

        let corner_inset = if axes == MacScrollAxes::Both {
            overlay_reserve
        } else {
            0.0
        };
        let v_top_inset = self.scrollbar_top_inset;
        let show_scrollbar = self.show_scrollbar;
        let user_cb = self.on_scroll;

        // Build the direct host of `viewport` and overlay scrollbars: when rounded/inset clipping
        // is enabled, `clip_host` enforces `(box.x + inset, box.y + inset, box.w - 2*inset,
        // box.h - 2*inset, (r - inset).max(0))` with continuous squircle corners so 0 pixels of
        // scrolled content, feather mask, or scrollbar can escape the container inner wall.
        let (outer_wrapper, mut host) = if uses_inner_clip_host {
            let mut inner = col()
                .key(clip_key)
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .min_w(0.0);
            if let Some(ir) = inner_radius {
                inner = inner.radius(ir).continuous_corners().clip_rounded(ir);
            }
            (Some(outer), inner)
        } else {
            (None, outer)
        };

        if let Some(explicit) = self.state {
            let tracker = Arc::clone(&explicit.inner);
            tracker.set_v_top_inset(v_top_inset);
            tracker.set_corner_inset(corner_inset);
            tracker.set_overlay_pinned(axes, show_scrollbar);
            tracker.set_auto_hide(auto_hide);
            tracker.set_theme(theme);
            let vp_tracker = Arc::clone(&tracker);
            viewport = viewport.on_scroll_offset(move |pos: ScrollPos| {
                vp_tracker.on_viewport_scroll(pos);
                if let Some(ref cb) = user_cb {
                    cb(pos);
                }
            });
            host = host.child(viewport);
            if show_scrollbar {
                let theme_copy = *theme;
                let scroll_key_for_path = scroll_key.clone();
                let track_tracker = Arc::clone(&tracker);
                host = host.bind_path(move |host_path, patch| {
                    let target = rune::child_path(host_path, &scroll_key_for_path);
                    if axes.has_vertical() {
                        let bar = build_scrollbar_track(
                            v_scrollbar_key.clone(),
                            target.clone(),
                            Arc::clone(&track_tracker),
                            &theme_copy,
                            MacScrollbarAxis::Vertical,
                            true,
                            corner_inset,
                            v_top_inset,
                        );
                        patch.child(bar);
                    }
                    if axes.has_horizontal() {
                        let bar_x = build_scrollbar_track(
                            h_scrollbar_key.clone(),
                            target,
                            Arc::clone(&track_tracker),
                            &theme_copy,
                            MacScrollbarAxis::Horizontal,
                            true,
                            corner_inset,
                            0.0,
                        );
                        patch.child(bar_x);
                    }
                });
            }
            return match outer_wrapper {
                Some(wrapper) => wrapper.child(host),
                None => host,
            };
        }

        let vp_cb = user_cb;
        viewport = viewport.bind_path(move |vp_path, patch| {
            let host_path = vp_path.rsplit_once('/').map_or("", |(p, _)| p);
            let tracker = cached_scroll_tracker(host_path);
            tracker.set_v_top_inset(v_top_inset);
            tracker.set_corner_inset(corner_inset);
            tracker.set_overlay_pinned(axes, show_scrollbar);
            tracker.set_auto_hide(auto_hide);
            let cb = vp_cb.clone();
            patch.on_scroll_offset(move |pos: ScrollPos| {
                tracker.on_viewport_scroll(pos);
                if let Some(ref user) = cb {
                    user(pos);
                }
            });
        });
        host = host.child(viewport);

        if show_scrollbar {
            let theme_copy = *theme;
            let scroll_key_for_path = scroll_key;
            host = host.bind_path(move |host_path, patch| {
                let tracker = cached_scroll_tracker(host_path);
                tracker.set_v_top_inset(v_top_inset);
                tracker.set_corner_inset(corner_inset);
                tracker.set_overlay_pinned(axes, true);
                tracker.set_auto_hide(auto_hide);
                tracker.set_theme(&theme_copy);
                let target = rune::child_path(host_path, &scroll_key_for_path);
                if axes.has_vertical() {
                    let bar = build_scrollbar_track(
                        v_scrollbar_key.clone(),
                        target.clone(),
                        Arc::clone(&tracker),
                        &theme_copy,
                        MacScrollbarAxis::Vertical,
                        true,
                        corner_inset,
                        v_top_inset,
                    );
                    patch.child(bar);
                }
                if axes.has_horizontal() {
                    let bar_x = build_scrollbar_track(
                        h_scrollbar_key.clone(),
                        target,
                        tracker,
                        &theme_copy,
                        MacScrollbarAxis::Horizontal,
                        true,
                        corner_inset,
                        0.0,
                    );
                    patch.child(bar_x);
                }
            });
        }

        match outer_wrapper {
            Some(wrapper) => wrapper.child(host),
            None => host,
        }
    }
}

#[cfg(test)]
mod tests;

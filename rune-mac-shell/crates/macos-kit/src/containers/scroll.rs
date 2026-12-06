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

mod area;
mod controller;
mod geometry;
mod track;
mod tracker;

#[cfg(test)]
use rune::{Color, El, ScrollPos, col, el};
#[cfg(test)]
use crate::theme::MacTheme;
#[cfg(test)]
use crate::tokens::colors::srgb_rgba;
#[cfg(test)]
use crate::tokens::glass::{SCROLL_EDGE_SOFT_FEATHER_DIP, ScrollEdgeStyle};
#[cfg(test)]
use crate::tokens::sizes::{
    SCROLLBAR_INSET_DIP, SCROLLBAR_THUMB_REST_WIDTH_DIP, SCROLLBAR_TRACK_WIDTH_DIP,
};

#[cfg(test)]
use geometry::scrollbar_thumb_rect_for_axis;
#[cfg(test)]
use tracker::{scrollbar_thumb_color, scrollbar_track_color};

#[cfg(test)]
mod tests;

pub use area::MacScrollArea;
pub use controller::{MacScrollAxes, MacScrollbarAxis, MacScrollbarController, MacScrollbarState};
pub use geometry::{
    OVERLAY_SCROLLBAR_EDGE_MARGIN_DIP, OVERLAY_SCROLLBAR_END_MARGIN_DIP, OverlayScrollbarLayout,
    SCROLL_INNER_CLIP_INSET_DIP, SCROLL_SOFT_FEATHER_EPSILON_DIP, SCROLLBAR_EXPAND_SPRING,
    SCROLLBAR_HIDE_DELAY_MS, SCROLLBAR_HOVER_ZONE_DIP, SCROLLBAR_MIN_THUMB_DIP,
    SCROLLBAR_REVEAL_SPRING, SCROLLBAR_THUMB_EXPANDED_WIDTH_DIP, ScrollEdgeFadeState,
    ScrollInnerClipGeometry, compute_inner_clip_rect, compute_inner_clip_rect_with_inset,
    compute_mac_scrollbar_thumb_metrics, compute_mac_scrollbar_thumb_metrics_axis,
    compute_mac_scrollbar_thumb_metrics_axis_with_width, compute_overlay_scrollbar_layout,
    compute_overscroll_thumb_length, compute_scroll_edge_fade_state,
};
pub use track::MacScrollbar;
pub use tracker::MacScrollState;

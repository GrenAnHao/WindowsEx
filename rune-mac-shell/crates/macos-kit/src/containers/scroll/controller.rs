use super::geometry::{
    SCROLLBAR_HIDE_DELAY_MS, SCROLLBAR_HOVER_ZONE_DIP, SCROLLBAR_THUMB_EXPANDED_WIDTH_DIP,
};
use crate::tokens::sizes::SCROLLBAR_THUMB_REST_WIDTH_DIP;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum MacScrollbarAxis {
    #[default]
    Vertical,
    Horizontal,
}

impl MacScrollbarAxis {
    #[inline]
    pub(super) const fn index(self) -> usize {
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

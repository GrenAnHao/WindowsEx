use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use rune::{Color, Live, ScrollPos};

use crate::interaction::HoldRepeater;
use crate::theme::MacTheme;
use crate::tokens::colors::srgb_rgba;
use crate::tokens::glass::ScrollEdgeStyle;
use crate::tokens::sizes::SCROLLBAR_INSET_DIP;

use super::controller::{MacScrollAxes, MacScrollbarAxis, MacScrollbarController, MacScrollbarState};
use super::geometry::{
    OVERLAY_SCROLLBAR_END_MARGIN_DIP, SCROLLBAR_MIN_THUMB_DIP,
    ScrollEdgeFadeState, compute_mac_scrollbar_thumb_metrics_axis_with_width,
    compute_scroll_edge_fade_state, scrollbar_thumb_rect_for_axis_mode,
};

const MAX_CACHED_SCROLL_TRACKERS: usize = 256;

#[inline]
pub(super) fn scrollbar_thumb_color(theme: &MacTheme, hovered: bool, dragging: bool) -> Color {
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
pub(super) fn scrollbar_track_color(theme: &MacTheme, expanded: bool) -> Color {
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
pub(super) fn scrollbar_track_edge_color(theme: &MacTheme) -> Color {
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
pub(super) struct TrackPageHold {
    pub(super) direction: i32,
    pub(super) pointer_axis_dip: f32,
    pub(super) repeater: HoldRepeater,
}

#[derive(Clone, Debug)]
pub(super) enum ScrollDragMode {
    None,
    Thumb { grab_dip: f32 },
    TrackPage(TrackPageHold),
}

pub(super) struct AxisScrollTrack {
    axis: MacScrollbarAxis,
    last_thumb_rect: Mutex<[f32; 4]>,
    pub(super) drag_mode: Mutex<ScrollDragMode>,
    pub(super) controller: Mutex<MacScrollbarController>,
    pub(super) overlay_pinned: AtomicBool,
    pub(super) hovered: AtomicBool,
    pub(super) dragging: AtomicBool,
    overflowing: AtomicBool,
    pub(super) thumb_rect: Live<[f32; 4]>,
    pub(super) thumb_fill: Live<Color>,
    pub(super) track_fill: Live<Color>,
    pub(super) track_edge_opacity: Live<f32>,
    pub(super) opacity: Live<f32>,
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
    pub(super) fn thumb_main_inset(&self) -> f32 {
        if self.is_overlay_pinned() {
            // The overlay track itself already pins `OVERLAY_SCROLLBAR_END_MARGIN_DIP` (`4.0 DIP`)
            // on both leading and trailing ends, so the thumb travels the full pinned track span.
            0.0
        } else {
            SCROLLBAR_INSET_DIP
        }
    }

    pub(super) fn set_auto_hide(&self, auto_hide: bool) {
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

    pub(super) fn on_viewport_scroll(&self, pos: ScrollPos, theme: &MacTheme, now_secs: f64) {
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
    pub(super) inner: Arc<MacScrollTracker>,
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

pub(super) struct MacScrollTracker {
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

    pub(super) fn set_v_top_inset(&self, inset: f32) {
        if let Ok(mut slot) = self.v_top_inset.lock() {
            *slot = if inset.is_finite() { inset.max(0.0) } else { 0.0 };
        }
    }

    pub(super) fn set_corner_inset(&self, inset: f32) {
        if let Ok(mut slot) = self.corner_inset.lock() {
            *slot = if inset.is_finite() { inset.max(0.0) } else { 0.0 };
        }
    }

    pub(super) fn set_overlay_pinned(&self, axes: MacScrollAxes, overlay: bool) {
        if axes.has_vertical() {
            self.vertical.overlay_pinned.store(overlay, Ordering::Relaxed);
        }
        if axes.has_horizontal() {
            self.horizontal.overlay_pinned.store(overlay, Ordering::Relaxed);
        }
    }

    pub(super) fn adjusted_pos_for_axis(&self, mut pos: ScrollPos, axis: MacScrollbarAxis) -> ScrollPos {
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
    pub(super) fn now_secs(&self) -> f64 {
        self.started_at.elapsed().as_secs_f64()
    }

    #[inline]
    pub(super) fn axis_track(&self, axis: MacScrollbarAxis) -> &AxisScrollTrack {
        match axis {
            MacScrollbarAxis::Vertical => &self.vertical,
            MacScrollbarAxis::Horizontal => &self.horizontal,
        }
    }

    pub(super) fn scroll_pos(&self) -> ScrollPos {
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

    pub(super) fn set_auto_hide(&self, auto_hide: bool) {
        self.vertical.set_auto_hide(auto_hide);
        self.horizontal.set_auto_hide(auto_hide);
    }

    pub(super) fn set_theme(&self, theme: &MacTheme) {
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

    pub(super) fn sync_axis(&self, axis: MacScrollbarAxis, instant: bool) {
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

    pub(super) fn on_viewport_scroll(&self, pos: ScrollPos) {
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

pub(super) fn cached_scroll_tracker(area_path: &str) -> Arc<MacScrollTracker> {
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

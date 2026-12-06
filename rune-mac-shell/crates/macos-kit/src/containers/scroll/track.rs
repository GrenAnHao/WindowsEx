use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use rune::{Color, Drag, El, Live, Phase, ScrollPos, Spring, Tx, el};

use crate::interaction::{
    HOLD_INITIAL_DELAY_MS, HOLD_REPEAT_INTERVAL_MS, HOLD_TURBO_INTERVAL_MS,
    HOLD_TURBO_THRESHOLD_MS, HoldRepeater,
};
use crate::theme::MacTheme;
use crate::tokens::sizes::{CAPSULE_RADIUS_DIP, SCROLLBAR_TRACK_WIDTH_DIP};

use super::controller::MacScrollbarAxis;
use super::geometry::{
    OVERLAY_SCROLLBAR_EDGE_MARGIN_DIP, OVERLAY_SCROLLBAR_END_MARGIN_DIP, SCROLLBAR_EXPAND_SPRING,
    SCROLLBAR_MIN_THUMB_DIP, SCROLLBAR_REVEAL_SPRING, SCROLLBAR_THUMB_EXPANDED_WIDTH_DIP,
    compute_mac_scrollbar_thumb_metrics_axis_with_width,
};
use super::tracker::{
    AxisScrollTrack, MacScrollState, MacScrollTracker, ScrollDragMode, TrackPageHold,
    scrollbar_track_edge_color,
};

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


#[derive(Clone, Copy)]
struct DragTrackMetrics {
    ptr_axis: f32,
    thumb_start: f32,
    thumb_len: f32,
    main_inset: f32,
    travel: f32,
    max_scroll: f32,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_scrollbar_track(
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

    let track = configure_track_layout(key, axis, overlay_pinned, corner_inset, top_inset);
    let axis_state = tracker.axis_track(axis);
    let edge_line = build_track_edge_line(
        axis,
        scrollbar_track_edge_color(theme),
        &axis_state.track_edge_opacity,
        tint_spring,
        theme.hairline_dip(),
    );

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

            let m = DragTrackMetrics {
                ptr_axis: match axis {
                    MacScrollbarAxis::Vertical => d.y,
                    MacScrollbarAxis::Horizontal => d.x,
                },
                thumb_start,
                thumb_len,
                main_inset,
                travel,
                max_scroll: pos.max[axis.index()].max(0.0),
            };
            let now_secs = drag_tracker.now_secs();

            match d.phase {
                Phase::Down => {
                    handle_track_drag_down(axis, &drag_target, &drag_tracker, axis_tr, pos, m, now_secs, tx);
                }
                Phase::Move => {
                    handle_track_drag_move(axis, &drag_target, axis_tr, pos, m, tx);
                }
                Phase::Up => {
                    handle_track_drag_up(axis, &drag_tracker, axis_tr, now_secs, tx);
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

fn configure_track_layout(
    key: String,
    axis: MacScrollbarAxis,
    overlay_pinned: bool,
    corner_inset: f32,
    top_inset: f32,
) -> El {
    let track = el().key(key);
    match (axis, overlay_pinned) {
        (MacScrollbarAxis::Vertical, true) => track
            .pin(
                None,
                Some(top_inset + OVERLAY_SCROLLBAR_END_MARGIN_DIP),
                Some(OVERLAY_SCROLLBAR_EDGE_MARGIN_DIP),
                Some(corner_inset + OVERLAY_SCROLLBAR_END_MARGIN_DIP),
            )
            .w(SCROLLBAR_TRACK_WIDTH_DIP),
        (MacScrollbarAxis::Vertical, false) => track.h_full().w(SCROLLBAR_TRACK_WIDTH_DIP),
        (MacScrollbarAxis::Horizontal, true) => track
            .pin(
                Some(OVERLAY_SCROLLBAR_END_MARGIN_DIP),
                None,
                Some(corner_inset + OVERLAY_SCROLLBAR_END_MARGIN_DIP),
                Some(OVERLAY_SCROLLBAR_EDGE_MARGIN_DIP),
            )
            .h(SCROLLBAR_TRACK_WIDTH_DIP),
        (MacScrollbarAxis::Horizontal, false) => track.w_full().h(SCROLLBAR_TRACK_WIDTH_DIP),
    }
}

fn build_track_edge_line(
    axis: MacScrollbarAxis,
    edge_color: Color,
    track_edge_opacity: &Live<f32>,
    tint_spring: Spring,
    hairline: f32,
) -> El {
    match axis {
        MacScrollbarAxis::Vertical => el()
            .key("mac-scroll-track-edge")
            .pin(Some(0.0), Some(0.0), None, Some(0.0))
            .w(hairline)
            .fill(edge_color)
            .live_opacity(track_edge_opacity.smooth(tint_spring))
            .a11y_hidden(),
        MacScrollbarAxis::Horizontal => el()
            .key("mac-scroll-track-edge")
            .pin(Some(0.0), Some(0.0), Some(0.0), None)
            .h(hairline)
            .fill(edge_color)
            .live_opacity(track_edge_opacity.smooth(tint_spring))
            .a11y_hidden(),
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_track_drag_down(
    axis: MacScrollbarAxis,
    drag_target: &str,
    drag_tracker: &Arc<MacScrollTracker>,
    axis_tr: &AxisScrollTrack,
    pos: ScrollPos,
    m: DragTrackMetrics,
    now_secs: f64,
    tx: &mut Tx,
) {
    axis_tr.dragging.store(true, Ordering::Relaxed);
    if let Ok(mut ctrl) = axis_tr.controller.lock() {
        ctrl.on_drag_change(true, now_secs);
    }
    let on_thumb =
        m.ptr_axis >= m.thumb_start - 6.0 && m.ptr_axis <= m.thumb_start + m.thumb_len + 6.0;
    if on_thumb {
        if let Ok(mut mode) = axis_tr.drag_mode.lock() {
            *mode = ScrollDragMode::Thumb {
                grab_dip: (m.ptr_axis - m.thumb_start).clamp(0.0, m.thumb_len),
            };
        }
        drag_tracker.sync_axis(axis, false);
        return;
    }

    // `Option + Click` (`interactions.md` §4.1): proportional jump centering the
    // thumb on the pointer and immediately switching into live thumb drag.
    if tx.mods().alt {
        let half_thumb = m.thumb_len * 0.5;
        if let Ok(mut mode) = axis_tr.drag_mode.lock() {
            *mode = ScrollDragMode::Thumb { grab_dip: half_thumb };
        }
        let target_start = (m.ptr_axis - half_thumb).clamp(m.main_inset, m.main_inset + m.travel);
        let frac = if m.travel > 0.0 {
            ((target_start - m.main_inset) / m.travel).clamp(0.0, 1.0)
        } else {
            0.0
        };
        emit_scroll_axis_to(axis, drag_target, pos, frac * m.max_scroll, tx);
        drag_tracker.sync_axis(axis, false);
        return;
    }

    // Default blank-track click: page step driven by `HoldRepeater` (`400ms -> 90ms -> 35ms`).
    let direction = if m.ptr_axis < m.thumb_start { -1 } else { 1 };
    let mut repeater = HoldRepeater::new();
    let _ = repeater.start_at(Instant::now());
    if let Ok(mut mode) = axis_tr.drag_mode.lock() {
        *mode = ScrollDragMode::TrackPage(TrackPageHold {
            direction,
            pointer_axis_dip: m.ptr_axis,
            repeater,
        });
    }
    emit_page_step(axis, drag_target, pos, direction, tx);
    tx.drag_repeat_after(Duration::from_millis(HOLD_INITIAL_DELAY_MS as u64));
    drag_tracker.sync_axis(axis, false);
}

fn handle_track_drag_move(
    axis: MacScrollbarAxis,
    drag_target: &str,
    axis_tr: &AxisScrollTrack,
    pos: ScrollPos,
    m: DragTrackMetrics,
    tx: &mut Tx,
) {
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
                (m.ptr_axis - *grab_dip).clamp(m.main_inset, m.main_inset + m.travel);
            let frac = if m.travel > 0.0 {
                ((target_start - m.main_inset) / m.travel).clamp(0.0, 1.0)
            } else {
                0.0
            };
            emit_scroll_axis_to(axis, drag_target, pos, frac * m.max_scroll, tx);
        }
        ScrollDragMode::TrackPage(hold) => {
            hold.pointer_axis_dip = m.ptr_axis;
            let still_beyond = if hold.direction < 0 {
                hold.pointer_axis_dip < m.thumb_start
            } else {
                hold.pointer_axis_dip > m.thumb_start + m.thumb_len
            };
            let now_inst = Instant::now();
            hold.repeater.set_armed_inside_at(now_inst, still_beyond);
            if tx.drag_repeat() {
                if hold.repeater.tick_at(now_inst) && still_beyond {
                    emit_page_step(axis, drag_target, pos, hold.direction, tx);
                }
                let next_ms = if hold.repeater.held_active_ms() >= HOLD_TURBO_THRESHOLD_MS {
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

fn handle_track_drag_up(
    axis: MacScrollbarAxis,
    drag_tracker: &Arc<MacScrollTracker>,
    axis_tr: &AxisScrollTrack,
    now_secs: f64,
    tx: &mut Tx,
) {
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

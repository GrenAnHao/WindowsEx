use crate::window_tracker::ScreenRectPx;

use super::edge_seam::{
    DOCK_FISHEYE_HEADROOM_DIP, PEEK_HIDE_DELAY_MS, PEEK_KEEP_OPEN_BUFFER_DIP, PEEK_WAKE_DWELL_MS,
};

/// Computes the physical screen-space expanded interactive bounding box for keeping a peeked Dock
/// open: covers `(resting_x, resting_y, resting_w, resting_h)` union live `animated_x_span_dip`,
/// upward fisheye headroom (`26 DIP`), plus `12 DIP` buffer margin on left/right/top and
/// extends flush to `monitor_bottom`.
pub fn compute_expanded_dock_keep_open_rect_px(
    dock_window_origin_px: (i32, i32),
    monitor_bottom_px: i32,
    resting_pill_dip: (f32, f32, f32, f32),
    animated_x_span_dip: (f32, f32),
    scale: f32,
) -> ScreenRectPx {
    compute_expanded_dock_keep_open_rect_px_with_margin(
        dock_window_origin_px,
        monitor_bottom_px,
        resting_pill_dip,
        animated_x_span_dip,
        scale,
        PEEK_KEEP_OPEN_BUFFER_DIP,
    )
}

/// Configurable version of [`compute_expanded_dock_keep_open_rect_px`] using explicit `margin_dip`
/// (e.g., [`super::edge_seam::HOME_INDICATOR_KEEP_OPEN_MARGIN_DIP`] = `14.0 DIP`) while clamping
/// bottom strictly to `monitor_bottom_px`.
pub fn compute_expanded_dock_keep_open_rect_px_with_margin(
    dock_window_origin_px: (i32, i32),
    monitor_bottom_px: i32,
    resting_pill_dip: (f32, f32, f32, f32),
    animated_x_span_dip: (f32, f32),
    scale: f32,
    margin_dip: f32,
) -> ScreenRectPx {
    let s = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let margin = if margin_dip.is_finite() && margin_dip >= 0.0 {
        margin_dip
    } else {
        PEEK_KEEP_OPEN_BUFFER_DIP
    };
    let (rx, ry, rw, _) = resting_pill_dip;
    let min_x_dip = rx.min(animated_x_span_dip.0) - margin;
    let max_x_dip = (rx + rw).max(animated_x_span_dip.1) + margin;
    let min_y_dip = (ry - DOCK_FISHEYE_HEADROOM_DIP - margin).max(0.0);

    let left = dock_window_origin_px
        .0
        .saturating_add((min_x_dip * s).floor() as i32);
    let right = dock_window_origin_px
        .0
        .saturating_add((max_x_dip * s).ceil() as i32);
    let top = dock_window_origin_px
        .1
        .saturating_add((min_y_dip * s).floor() as i32);
    let bottom = monitor_bottom_px.max(top.saturating_add(1));
    ScreenRectPx::new(left, top, right.max(left.saturating_add(1)), bottom)
}

/// Per-tick inputs to [`DockAutoHideMachine`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DockAutoHideInput {
    /// Monotonic timestamp in milliseconds.
    pub now_ms: u64,
    /// User's "Always Auto-Hide Dock" setting (`ShellSettings::dock_auto_hide`).
    pub user_auto_hide: bool,
    /// Read-only Smart Dodge detection result (`query_should_dodge_windows`).
    pub should_dodge_windows: bool,
    /// Whether cursor is within the physical `4 DIP` bottom-edge wake strip.
    pub cursor_at_bottom_edge: bool,
    /// Whether cursor is inside the expanded Dock capsule interactive bounding box.
    pub cursor_in_expanded_dock: bool,
    /// Whether a Dock context menu (`PopoverWindow`) is currently open.
    pub dock_popover_open: bool,
}

/// Output of one [`DockAutoHideMachine::update`] evaluation step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DockAutoHideDecision {
    /// Whether Dock is currently in Dodge / Auto-Hide mode (`user_auto_hide || should_dodge_windows`).
    pub dodge_mode: bool,
    /// Whether Bottom-Edge Peek (or open Dock popover) is actively holding the Dock visible.
    pub dock_peek_active: bool,
    /// Final visibility command: `true` = slid out below screen edge & 100% click-through;
    /// `false` = visible (`HWND_TOPMOST`).
    pub should_hide: bool,
}

/// Deterministic hysteresis anti-jitter state machine governing macOS Smart Auto-Hide & Peek:
///
/// - **Hidden -> Peek Shown:** requires continuous `60ms` cursor dwell at the bottom `4 DIP` edge.
/// - **Peek Shown -> Hide:** stays open while cursor is in the expanded capsule + fisheye + `12 DIP`
///   buffer (or on the bottom wake edge), OR while a Dock context menu (`PopoverWindow`) is open;
///   only hides after cursor stays outside that zone for **`> 180ms`**.
#[derive(Debug, Default, Clone)]
pub struct DockAutoHideMachine {
    has_ticked: bool,
    prev_dodge_mode: bool,
    dock_peek_active: bool,
    edge_dwell_since_ms: Option<u64>,
    leave_since_ms: Option<u64>,
}

impl DockAutoHideMachine {
    pub const fn new() -> Self {
        Self {
            has_ticked: false,
            prev_dodge_mode: false,
            dock_peek_active: false,
            edge_dwell_since_ms: None,
            leave_since_ms: None,
        }
    }

    /// Resets peek/dwell timers (e.g., when entering true exclusive fullscreen).
    pub fn reset_peek(&mut self) {
        self.dock_peek_active = false;
        self.edge_dwell_since_ms = None;
        self.leave_since_ms = None;
    }

    /// Immediately primes peek-open state (used when woken from bottom Home Indicator).
    pub fn force_peek_open(&mut self) {
        self.dock_peek_active = true;
        self.edge_dwell_since_ms = None;
        self.leave_since_ms = None;
        self.has_ticked = true;
        self.prev_dodge_mode = true;
    }

    /// Advances the hysteresis state machine for `input` using default [`PEEK_WAKE_DWELL_MS`].
    pub fn update(&mut self, input: DockAutoHideInput) -> DockAutoHideDecision {
        self.update_with_delay(input, PEEK_WAKE_DWELL_MS)
    }

    /// Advances the hysteresis state machine for `input` with a configurable `wake_dwell_ms`
    /// (e.g. `200ms` default or `0ms` instant wake) and legacy `> 180ms` hide delay.
    pub fn update_with_delay(
        &mut self,
        input: DockAutoHideInput,
        wake_dwell_ms: u64,
    ) -> DockAutoHideDecision {
        self.update_with_delays(input, wake_dwell_ms, PEEK_HIDE_DELAY_MS + 1)
    }

    /// Advances the hysteresis state machine with explicit `wake_dwell_ms` and inclusive
    /// `hide_delay_ms` (`now_ms - left_at >= hide_delay_ms`).
    pub fn update_with_delays(
        &mut self,
        input: DockAutoHideInput,
        wake_dwell_ms: u64,
        hide_delay_ms: u64,
    ) -> DockAutoHideDecision {
        let dodge_mode = input.user_auto_hide || input.should_dodge_windows;

        if !dodge_mode {
            self.dock_peek_active = false;
            self.edge_dwell_since_ms = None;
            self.leave_since_ms = None;
            self.has_ticked = true;
            self.prev_dodge_mode = false;
            return DockAutoHideDecision {
                dodge_mode: false,
                dock_peek_active: false,
                should_hide: false,
            };
        }

        if self.has_ticked
            && !self.prev_dodge_mode
            && (input.cursor_in_expanded_dock || input.dock_popover_open)
        {
            self.dock_peek_active = true;
            self.edge_dwell_since_ms = None;
            self.leave_since_ms = None;
        }

        if input.dock_popover_open {
            self.dock_peek_active = true;
            self.edge_dwell_since_ms = None;
            self.leave_since_ms = None;
        } else if !self.dock_peek_active {
            self.leave_since_ms = None;
            if input.cursor_at_bottom_edge {
                let start = *self.edge_dwell_since_ms.get_or_insert(input.now_ms);
                if input.now_ms.saturating_sub(start) >= wake_dwell_ms {
                    self.dock_peek_active = true;
                    self.edge_dwell_since_ms = None;
                }
            } else {
                self.edge_dwell_since_ms = None;
            }
        } else {
            self.edge_dwell_since_ms = None;
            let keep_open = input.cursor_in_expanded_dock || input.cursor_at_bottom_edge;
            if keep_open {
                self.leave_since_ms = None;
            } else {
                let left_at = *self.leave_since_ms.get_or_insert(input.now_ms);
                if input.now_ms.saturating_sub(left_at) >= hide_delay_ms {
                    self.dock_peek_active = false;
                    self.leave_since_ms = None;
                }
            }
        }

        self.has_ticked = true;
        self.prev_dodge_mode = true;

        DockAutoHideDecision {
            dodge_mode: true,
            dock_peek_active: self.dock_peek_active,
            should_hide: !self.dock_peek_active,
        }
    }
}

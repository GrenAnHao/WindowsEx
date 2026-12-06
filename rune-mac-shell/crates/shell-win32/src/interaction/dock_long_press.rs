// ---------------------------------------------------------------------------
// Dock 450ms Long-Press Detector
// ---------------------------------------------------------------------------

/// Default macOS Dock icon press-and-hold duration to open the Dock context menu (`450ms`).
pub const DOCK_LONG_PRESS_MS: u64 = 450;
/// Pointer drag tolerance in DIPs before a held press cancels long-press detection.
pub const DOCK_LONG_PRESS_DRAG_TOLERANCE_DIP: f32 = 8.0;

/// Tracks press-and-hold gestures on a Dock icon so holding for `>= 450ms` without dragging
/// triggers the Dock context menu even with left-click only.
#[derive(Debug, Clone)]
pub struct DockLongPressTracker {
    threshold_ms: u64,
    drag_tolerance_dip: f32,
    pressed_index: Option<usize>,
    down_time_ms: u64,
    down_pos_dip: (f32, f32),
    cancelled_by_drag: bool,
    triggered: bool,
}

impl Default for DockLongPressTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl DockLongPressTracker {
    pub const fn new() -> Self {
        Self {
            threshold_ms: DOCK_LONG_PRESS_MS,
            drag_tolerance_dip: DOCK_LONG_PRESS_DRAG_TOLERANCE_DIP,
            pressed_index: None,
            down_time_ms: 0,
            down_pos_dip: (0.0, 0.0),
            cancelled_by_drag: false,
            triggered: false,
        }
    }

    pub const fn with_config(threshold_ms: u64, drag_tolerance_dip: f32) -> Self {
        Self {
            threshold_ms,
            drag_tolerance_dip,
            pressed_index: None,
            down_time_ms: 0,
            down_pos_dip: (0.0, 0.0),
            cancelled_by_drag: false,
            triggered: false,
        }
    }

    pub fn on_pointer_down(&mut self, index: usize, pos_dip: (f32, f32), now_ms: u64) {
        self.pressed_index = Some(index);
        self.down_time_ms = now_ms;
        self.down_pos_dip = pos_dip;
        self.cancelled_by_drag = false;
        self.triggered = false;
    }

    /// Updates pointer position while held. Returns `true` if movement exceeded drag tolerance
    /// and cancelled long-press tracking.
    pub fn on_pointer_move(&mut self, pos_dip: (f32, f32)) -> bool {
        if self.pressed_index.is_none() || self.cancelled_by_drag || self.triggered {
            return self.cancelled_by_drag;
        }
        let dx = pos_dip.0 - self.down_pos_dip.0;
        let dy = pos_dip.1 - self.down_pos_dip.1;
        if (dx * dx + dy * dy).sqrt() > self.drag_tolerance_dip {
            self.cancelled_by_drag = true;
        }
        self.cancelled_by_drag
    }

    /// Polls at `now_ms`. Emits `Some(index)` once when hold reaches `threshold_ms` (`450ms`).
    pub fn poll(&mut self, now_ms: u64) -> Option<usize> {
        let idx = self.pressed_index?;
        if self.cancelled_by_drag || self.triggered {
            return None;
        }
        if now_ms.saturating_sub(self.down_time_ms) >= self.threshold_ms {
            self.triggered = true;
            return Some(idx);
        }
        None
    }

    /// Completes the gesture on pointer release and returns whether long-press already fired
    /// (so callers suppress the normal left-click activation).
    pub fn on_pointer_up(&mut self) -> bool {
        let was_triggered = self.triggered;
        self.reset();
        was_triggered
    }

    pub fn is_active(&self) -> bool {
        self.pressed_index.is_some()
    }

    pub fn reset(&mut self) {
        self.pressed_index = None;
        self.down_time_ms = 0;
        self.down_pos_dip = (0.0, 0.0);
        self.cancelled_by_drag = false;
        self.triggered = false;
    }
}

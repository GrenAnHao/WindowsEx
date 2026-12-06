use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Pointer displacement threshold (in DIPs/px) separating a click from a drag gesture.
pub const DRAG_SLOP_PX: f32 = 3.0;

/// Sliding window duration (ms) for [`VelocityTracker`] flick inertia estimation.
pub const VELOCITY_WINDOW_MS: u64 = 80;

/// Active phase of a pointer capture session (`interactions.md` §0.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum PointerPhase {
    /// No active pointer capture.
    #[default]
    Idle,
    /// Pointer pressed and currently within the control's hit zone (active press feedback).
    ArmedInside,
    /// Pointer pressed and moved outside the control's hit zone (feedback retracted; release cancels).
    ArmedOutside,
    /// Pointer moved past [`DRAG_SLOP_PX`] and is actively scrubbing/dragging.
    Dragging,
}

/// Terminal outcome emitted when a [`PointerSession`] finishes via `end()` or `cancel()`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PointerEndOutcome {
    /// Session was already `Idle`.
    None,
    /// Released inside hit zone without crossing drag slop -> fire click/toggle action.
    Clicked,
    /// Finished an active drag gesture -> settle with flick velocity from [`VelocityTracker`].
    DragEnded,
    /// Released outside hit zone or aborted via `Escape` / `WindowLostFocus`.
    Cancelled,
}

/// `80ms` sliding-window 2D pointer velocity estimator for Switch / Slider / Scrollbar / Sheet flicks.
#[derive(Clone, Debug, Default)]
pub struct VelocityTracker {
    samples: VecDeque<(Instant, [f32; 2])>,
}

impl VelocityTracker {
    /// Creates an empty velocity tracker.
    #[inline]
    pub fn new() -> Self {
        Self::default()
    }

    /// Clears all samples and seeds the tracker with `pos` at `Instant::now()`.
    #[inline]
    pub fn reset(&mut self, pos: [f32; 2]) {
        self.reset_at(Instant::now(), pos);
    }

    /// Deterministic variant of [`Self::reset`] accepting an explicit timestamp.
    pub fn reset_at(&mut self, now: Instant, pos: [f32; 2]) {
        self.samples.clear();
        self.samples.push_back((now, pos));
    }

    /// Records a pointer position sample at `Instant::now()`, pruning entries older than `80ms`.
    #[inline]
    pub fn push(&mut self, pos: [f32; 2]) {
        self.push_at(Instant::now(), pos);
    }

    /// Deterministic variant of [`Self::push`] accepting an explicit timestamp.
    pub fn push_at(&mut self, now: Instant, pos: [f32; 2]) {
        self.samples.push_back((now, pos));
        let window = Duration::from_millis(VELOCITY_WINDOW_MS);
        while self.samples.len() > 2 {
            if let Some(&(oldest_t, _)) = self.samples.front()
                && now.saturating_duration_since(oldest_t) > window
            {
                self.samples.pop_front();
                continue;
            }
            break;
        }
    }

    /// Clears all buffered velocity samples.
    #[inline]
    pub fn clear(&mut self) {
        self.samples.clear();
    }

    /// Number of retained samples in the sliding window.
    #[inline]
    pub fn len(&self) -> usize {
        self.samples.len()
    }

    /// Returns `true` when no samples are buffered.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    /// Computes smoothed pointer velocity `[vx, vy]` in pixels per second.
    pub fn velocity_px_per_sec(&self) -> [f32; 2] {
        if self.samples.len() < 2 {
            return [0.0, 0.0];
        }
        let Some(&(t0, p0)) = self.samples.front() else {
            return [0.0, 0.0];
        };
        let Some(&(t1, p1)) = self.samples.back() else {
            return [0.0, 0.0];
        };
        let dt = t1.saturating_duration_since(t0).as_secs_f32();
        if dt < 0.001 {
            [0.0, 0.0]
        } else {
            [(p1[0] - p0[0]) / dt, (p1[1] - p0[1]) / dt]
        }
    }
}

/// Window-level pointer capture & hit-zone enter/leave state machine (`interactions.md` §0.1).
#[derive(Clone, Debug)]
pub struct PointerSession {
    phase: PointerPhase,
    down_pos: [f32; 2],
    current_pos: [f32; 2],
    down_at: Option<Instant>,
    drag_slop_px: f32,
    velocity: VelocityTracker,
}

impl Default for PointerSession {
    fn default() -> Self {
        Self::new()
    }
}

impl PointerSession {
    /// Creates an idle pointer session using the default [`DRAG_SLOP_PX`] (`3.0`).
    #[inline]
    pub fn new() -> Self {
        Self::with_drag_slop(DRAG_SLOP_PX)
    }

    /// Creates an idle pointer session with a custom drag slop threshold in pixels.
    #[inline]
    pub fn with_drag_slop(drag_slop_px: f32) -> Self {
        Self {
            phase: PointerPhase::Idle,
            down_pos: [0.0, 0.0],
            current_pos: [0.0, 0.0],
            down_at: None,
            drag_slop_px: drag_slop_px.max(0.0),
            velocity: VelocityTracker::new(),
        }
    }

    /// Current pointer capture phase.
    #[inline]
    pub const fn phase(&self) -> PointerPhase {
        self.phase
    }

    /// Returns `true` while pointer capture is active (`ArmedInside`, `ArmedOutside`, or `Dragging`).
    #[inline]
    pub const fn is_active(&self) -> bool {
        !matches!(self.phase, PointerPhase::Idle)
    }

    /// Returns `true` when pressed and inside the interactive hit zone.
    #[inline]
    pub const fn is_armed_inside(&self) -> bool {
        matches!(self.phase, PointerPhase::ArmedInside)
    }

    /// Returns `true` when the gesture has crossed [`DRAG_SLOP_PX`] into `Dragging`.
    #[inline]
    pub const fn is_dragging(&self) -> bool {
        matches!(self.phase, PointerPhase::Dragging)
    }

    /// Pointer coordinates at `MouseDown`.
    #[inline]
    pub const fn down_pos(&self) -> [f32; 2] {
        self.down_pos
    }

    /// Most recent pointer coordinates.
    #[inline]
    pub const fn current_pos(&self) -> [f32; 2] {
        self.current_pos
    }

    /// Displacement vector `[current.x - down.x, current.y - down.y]`.
    #[inline]
    pub const fn delta(&self) -> [f32; 2] {
        [
            self.current_pos[0] - self.down_pos[0],
            self.current_pos[1] - self.down_pos[1],
        ]
    }

    /// Current smoothed velocity `[vx, vy]` in px/s from the internal `80ms` [`VelocityTracker`].
    #[inline]
    pub fn velocity_px_per_sec(&self) -> [f32; 2] {
        self.velocity.velocity_px_per_sec()
    }

    /// Elapsed duration since `begin()`, if active.
    #[inline]
    pub fn press_duration(&self) -> Option<Duration> {
        self.press_duration_at(Instant::now())
    }

    /// Deterministic elapsed press duration at `now`.
    #[inline]
    pub fn press_duration_at(&self, now: Instant) -> Option<Duration> {
        self.down_at.map(|t0| now.saturating_duration_since(t0))
    }

    /// Starts pointer capture on `MouseDown(Left)` inside the control hit zone.
    #[inline]
    pub fn begin(&mut self, pos: [f32; 2]) {
        self.begin_at(Instant::now(), pos);
    }

    /// Deterministic variant of [`Self::begin`] accepting an explicit timestamp.
    pub fn begin_at(&mut self, now: Instant, pos: [f32; 2]) {
        self.phase = PointerPhase::ArmedInside;
        self.down_pos = pos;
        self.current_pos = pos;
        self.down_at = Some(now);
        self.velocity.reset_at(now, pos);
    }

    /// Updates an active session on `MouseMove` (transitions to `Dragging` once displacement
    /// exceeds `drag_slop_px`; otherwise tracks `ArmedInside` / `ArmedOutside`).
    #[inline]
    pub fn update(&mut self, pos: [f32; 2], inside_hit_zone: bool) -> PointerPhase {
        self.update_at(Instant::now(), pos, inside_hit_zone, true)
    }

    /// Updates a click-only button session on `MouseMove` (toggles `ArmedInside` <-> `ArmedOutside`
    /// without latching into `Dragging`).
    #[inline]
    pub fn update_button(&mut self, pos: [f32; 2], inside_hit_zone: bool) -> PointerPhase {
        self.update_at(Instant::now(), pos, inside_hit_zone, false)
    }

    /// Deterministic variant of [`Self::update`] accepting `now` and `allow_drag`.
    pub fn update_at(
        &mut self,
        now: Instant,
        pos: [f32; 2],
        inside_hit_zone: bool,
        allow_drag: bool,
    ) -> PointerPhase {
        if self.phase == PointerPhase::Idle {
            return PointerPhase::Idle;
        }
        self.current_pos = pos;
        self.velocity.push_at(now, pos);
        if self.phase == PointerPhase::Dragging {
            return PointerPhase::Dragging;
        }
        if allow_drag {
            let dx = pos[0] - self.down_pos[0];
            let dy = pos[1] - self.down_pos[1];
            if dx.hypot(dy) > self.drag_slop_px {
                self.phase = PointerPhase::Dragging;
                return PointerPhase::Dragging;
            }
        }
        self.phase = if inside_hit_zone {
            PointerPhase::ArmedInside
        } else {
            PointerPhase::ArmedOutside
        };
        self.phase
    }

    /// Completes pointer capture on `MouseUp`, returning [`PointerEndOutcome`] while preserving the
    /// final velocity sample for immediate flick handoff.
    #[inline]
    pub fn end(&mut self, pos: [f32; 2], inside_hit_zone: bool) -> PointerEndOutcome {
        self.end_at(Instant::now(), pos, inside_hit_zone)
    }

    /// Deterministic variant of [`Self::end`] accepting an explicit timestamp.
    pub fn end_at(
        &mut self,
        now: Instant,
        pos: [f32; 2],
        inside_hit_zone: bool,
    ) -> PointerEndOutcome {
        let prev = self.phase;
        if prev == PointerPhase::Idle {
            return PointerEndOutcome::None;
        }
        self.current_pos = pos;
        self.velocity.push_at(now, pos);
        self.phase = PointerPhase::Idle;
        self.down_at = None;
        match prev {
            PointerPhase::Dragging => PointerEndOutcome::DragEnded,
            PointerPhase::ArmedInside | PointerPhase::ArmedOutside => {
                if inside_hit_zone {
                    PointerEndOutcome::Clicked
                } else {
                    PointerEndOutcome::Cancelled
                }
            }
            PointerPhase::Idle => PointerEndOutcome::None,
        }
    }

    /// Cancels an active session (e.g. `WindowLostFocus` or `Escape`).
    pub fn cancel(&mut self) -> PointerEndOutcome {
        if self.phase == PointerPhase::Idle {
            return PointerEndOutcome::None;
        }
        self.phase = PointerPhase::Idle;
        self.down_at = None;
        self.velocity.clear();
        PointerEndOutcome::Cancelled
    }
}

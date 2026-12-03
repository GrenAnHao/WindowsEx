//! Shared macOS 27 (Liquid Glass) interaction state machines & gesture physics primitives
//! (`.agents/skills/macos27-rune-spec/interactions.md` §0 & `SKILL.md` §4).
//!
//! Provides the 5 foundational primitives shared across Switch, Slider, Dial, Segmented Control,
//! Stepper, Button, Menu, Popover, and Scrollbar without duplicating physics code:
//! 1. [`PointerSession`] + [`VelocityTracker`] (`DRAG_SLOP_PX = 3.0`, `80ms` sliding window)
//! 2. [`Spring1D`] & [`Spring2D`] (Apple SwiftUI `response / dampingFraction`, zero-hitch momentum inheritance)
//! 3. [`rubber_band`] & [`rubber_band_signed`] (Apple asymptotic overscroll damping)
//! 4. [`HoldRepeater`] (immediate first fire -> `400ms` delay -> `90ms` -> `1500ms` turbo `35ms`, pauses outside)
//! 5. [`TransientGlassDriver`] (continuous Rest <-> MagnifyLens refraction, frost, rim, overhang & velocity stretch)

use std::collections::VecDeque;
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// 1. PointerSession & VelocityTracker
// ---------------------------------------------------------------------------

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

// ---------------------------------------------------------------------------
// 2. Momentum-Inheriting Springs (`Spring1D` & `Spring2D`)
// ---------------------------------------------------------------------------

/// Apple SwiftUI `response / dampingFraction` spring preset (`SKILL.md` §4.2).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpringPreset {
    pub response: f32,
    pub damping_fraction: f32,
}

impl SpringPreset {
    /// Interactive press swell, drag tracking, and velocity-stretch recovery (`0.15s / 0.860`).
    pub const INTERACTIVE: Self = Self {
        response: 0.15,
        damping_fraction: 0.860,
    };

    /// Switch snap, Segmented pill glide, and Popover entrance (`0.28s / 0.840`).
    pub const SNAPPY_CONTROL: Self = Self {
        response: 0.28,
        damping_fraction: 0.840,
    };

    /// Window / Sheet expand and Sidebar collapse (`0.55s / 0.825`).
    pub const DEFAULT_SYSTEM: Self = Self {
        response: 0.55,
        damping_fraction: 0.825,
    };

    /// Critically damped tactile press engagement (`0.10s / 1.00`, zero bounce).
    pub const CRITICALLY_DAMPED_PRESS: Self = Self {
        response: 0.10,
        damping_fraction: 1.00,
    };

    /// Critically damped tactile release return (`0.14s / 1.00`, zero bounce, settles `<= 180ms`).
    pub const CRITICALLY_DAMPED_RELEASE: Self = Self {
        response: 0.14,
        damping_fraction: 1.00,
    };
}

/// Settling tolerance for position error (`|value - target|`).
const SPRING_POS_EPS: f32 = 0.0005;
/// Settling tolerance for velocity (`|velocity|`).
const SPRING_VEL_EPS: f32 = 0.005;
/// Maximum integration delta per frame (`1/30s`) preventing numerical divergence on frame hitch.
const SPRING_MAX_DT: f32 = 1.0 / 30.0;

/// Second-order damped harmonic spring supporting zero-hitch momentum-inheriting retargeting
/// (`SKILL.md` §4.2 & `interactions.md` §0.2).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spring1D {
    pub value: f32,
    pub velocity: f32,
    pub target: f32,
    pub stiffness: f32,
    pub damping: f32,
    pub mass: f32,
}

impl Spring1D {
    /// Constructs a settled spring from Apple SwiftUI `(response, damping_fraction)` parameters:
    /// `omega = 2*pi / response`, `stiffness = omega^2`, `damping = 2 * damping_fraction * omega`, `mass = 1.0`.
    #[inline]
    pub fn from_apple(initial: f32, response: f32, damping_fraction: f32) -> Self {
        let omega = std::f32::consts::TAU / response.max(0.01);
        Self {
            value: initial,
            velocity: 0.0,
            target: initial,
            stiffness: omega * omega,
            damping: 2.0 * damping_fraction.max(0.0) * omega,
            mass: 1.0,
        }
    }

    /// Constructs a settled spring from an explicit [`SpringPreset`].
    #[inline]
    pub fn from_preset(initial: f32, preset: SpringPreset) -> Self {
        Self::from_apple(initial, preset.response, preset.damping_fraction)
    }

    /// Convenience constructor for [`SpringPreset::INTERACTIVE`] (`0.15s / 0.860`).
    #[inline]
    pub fn interactive(initial: f32) -> Self {
        Self::from_preset(initial, SpringPreset::INTERACTIVE)
    }

    /// Convenience constructor for [`SpringPreset::SNAPPY_CONTROL`] (`0.28s / 0.840`).
    #[inline]
    pub fn snappy(initial: f32) -> Self {
        Self::from_preset(initial, SpringPreset::SNAPPY_CONTROL)
    }

    /// Convenience constructor for [`SpringPreset::DEFAULT_SYSTEM`] (`0.55s / 0.825`).
    #[inline]
    pub fn default_system(initial: f32) -> Self {
        Self::from_preset(initial, SpringPreset::DEFAULT_SYSTEM)
    }

    /// Convenience constructor for a critically damped (`ζ = 1.00`, zero bounce) spring.
    #[inline]
    pub fn critically_damped(initial: f32, response: f32) -> Self {
        Self::from_apple(initial, response, 1.0)
    }

    /// Reconfigures stiffness/damping from Apple SwiftUI `(response, damping_fraction)` while
    /// preserving instantaneous `value`, `velocity`, and `target`.
    #[inline]
    pub fn set_apple_params(&mut self, response: f32, damping_fraction: f32) {
        let omega = std::f32::consts::TAU / response.max(0.01);
        self.stiffness = omega * omega;
        self.damping = 2.0 * damping_fraction.max(0.0) * omega;
        self.mass = 1.0;
    }

    /// Constructs a spring with raw physical `(stiffness, damping, mass)` parameters.
    #[inline]
    pub fn with_params(initial: f32, stiffness: f32, damping: f32, mass: f32) -> Self {
        Self {
            value: initial,
            velocity: 0.0,
            target: initial,
            stiffness: stiffness.max(0.0),
            damping: damping.max(0.0),
            mass: mass.max(1e-4),
        }
    }

    /// Updates `target` without resetting `value` or clearing `velocity` (zero-hitch interruption).
    #[inline]
    pub fn set_target(&mut self, target: f32) {
        if target.is_finite() {
            self.target = target;
        }
    }

    /// Retargets normally, or snaps immediately to `target` when `reduce_motion` is enabled.
    #[inline]
    pub fn set_target_with_motion(&mut self, target: f32, reduce_motion: bool) {
        if reduce_motion {
            self.snap(target);
        } else {
            self.set_target(target);
        }
    }

    /// Injects instantaneous pointer/flick velocity directly into the spring without moving `value`.
    #[inline]
    pub fn set_velocity(&mut self, velocity: f32) {
        if velocity.is_finite() {
            self.velocity = velocity;
        }
    }

    /// Immediately settles `value` and `target` at `value` with zero velocity.
    #[inline]
    pub fn snap(&mut self, value: f32) {
        if value.is_finite() {
            self.value = value;
            self.target = value;
            self.velocity = 0.0;
        }
    }

    /// Immediately snaps `value` and `target` to `target` and zeroes `velocity` (Snap-and-Freeze).
    #[inline]
    pub fn snap_to(&mut self, target: f32) {
        self.snap(target);
    }

    /// Advances the spring by `dt` seconds (`dt.min(1/30)`).
    ///
    /// Uses exact closed-form analytic integration for critically damped (`ζ ≈ 1.0`) and
    /// overdamped (`ζ > 1.0`) springs so there is zero Euler sluggishness or numerical overshoot,
    /// and preserves 2-substep semi-implicit Euler for underdamped springs.
    pub fn step(&mut self, dt: f32) -> f32 {
        if !dt.is_finite() || dt <= 0.0 || !self.is_animating() {
            return self.value;
        }
        let dt = dt.min(SPRING_MAX_DT);
        let mass = self.mass.max(1e-4);
        let omega_sq = self.stiffness / mass;
        if omega_sq > 0.0 {
            let omega = omega_sq.sqrt();
            let zeta = self.damping / (2.0 * omega * mass);
            if (zeta - 1.0).abs() <= 1e-3 {
                // Exact closed-form critically damped response (`ζ = 1.0`):
                // x(t) = target + (a + b*t) * e^{-ωt}, v(t) = (v0 - ω*b*t) * e^{-ωt}.
                let a = self.value - self.target;
                let v0 = self.velocity;
                let b = v0 + omega * a;
                let e = (-omega * dt).exp();
                self.value = self.target + (a + b * dt) * e;
                self.velocity = (v0 - omega * b * dt) * e;
            } else if zeta > 1.0 + 1e-3 {
                // Exact closed-form overdamped response (`ζ > 1.0`).
                let root = (zeta * zeta - 1.0).sqrt();
                let r1 = -omega * (zeta - root);
                let r2 = -omega * (zeta + root);
                let a = self.value - self.target;
                let c1 = (self.velocity - r2 * a) / (r1 - r2);
                let c2 = a - c1;
                let e1 = (r1 * dt).exp();
                let e2 = (r2 * dt).exp();
                self.value = self.target + c1 * e1 + c2 * e2;
                self.velocity = c1 * r1 * e1 + c2 * r2 * e2;
            } else {
                let substeps = 2;
                let h = dt / substeps as f32;
                for _ in 0..substeps {
                    let force =
                        -self.stiffness * (self.value - self.target) - self.damping * self.velocity;
                    self.velocity += (force / mass) * h;
                    self.value += self.velocity * h;
                }
            }
        } else {
            let substeps = 2;
            let h = dt / substeps as f32;
            for _ in 0..substeps {
                let force = -self.damping * self.velocity;
                self.velocity += (force / mass) * h;
                self.value += self.velocity * h;
            }
        }
        if (self.value - self.target).abs() < SPRING_POS_EPS
            && self.velocity.abs() < SPRING_VEL_EPS
        {
            self.snap_to(self.target);
        }
        self.value
    }

    /// Advances a `[0.0, 1.0]` normalized progress spring with strict range clamping and
    /// Snap-and-Freeze deadzone locking (zero negative overshoot, zero `.abs()` re-wake).
    pub fn step_unit_clamped(&mut self, dt: f32) -> f32 {
        let target = self.target.clamp(0.0, 1.0);
        self.target = target;
        if !dt.is_finite() || dt <= 0.0 || !self.is_animating() {
            self.value = self.value.clamp(0.0, 1.0);
            if !self.is_animating() {
                self.snap_to(target);
            }
            return self.value;
        }
        self.step(dt);
        if self.value <= 0.0 {
            self.value = 0.0;
            if self.velocity < 0.0 {
                self.velocity = 0.0;
            }
        } else if self.value >= 1.0 {
            self.value = 1.0;
            if self.velocity > 0.0 {
                self.velocity = 0.0;
            }
        }
        if (self.target == 0.0 && self.value < 0.003 && self.velocity <= 0.0)
            || ((self.value - self.target).abs() < 0.002 && self.velocity.abs() < 0.01)
        {
            self.snap_to(self.target);
        }
        self.value
    }

    /// Steps normally, or snaps immediately to `self.target` when `reduce_motion` is enabled.
    #[inline]
    pub fn step_with_motion(&mut self, dt: f32, reduce_motion: bool) -> f32 {
        if reduce_motion {
            self.value = self.target;
            self.velocity = 0.0;
            return self.value;
        }
        self.step(dt)
    }

    /// Returns `true` while the spring has not yet converged to `target` at rest.
    #[inline]
    pub fn is_animating(&self) -> bool {
        (self.value - self.target).abs() >= SPRING_POS_EPS
            || self.velocity.abs() >= SPRING_VEL_EPS
    }

    /// Current instantaneous position (never named `.get()`).
    #[inline]
    pub const fn value(&self) -> f32 {
        self.value
    }

    /// Current target position.
    #[inline]
    pub const fn target(&self) -> f32 {
        self.target
    }

    /// Current instantaneous velocity.
    #[inline]
    pub const fn velocity(&self) -> f32 {
        self.velocity
    }
}

/// Paired 2D momentum-inheriting spring (e.g. Popover origin, Segmented pill `(x, w)`, Dock hover).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spring2D {
    pub x: Spring1D,
    pub y: Spring1D,
}

impl Spring2D {
    /// Constructs a settled 2D spring from Apple SwiftUI `(response, damping_fraction)` parameters.
    #[inline]
    pub fn from_apple(initial: [f32; 2], response: f32, damping_fraction: f32) -> Self {
        Self {
            x: Spring1D::from_apple(initial[0], response, damping_fraction),
            y: Spring1D::from_apple(initial[1], response, damping_fraction),
        }
    }

    /// Constructs a settled 2D spring from a [`SpringPreset`].
    #[inline]
    pub fn from_preset(initial: [f32; 2], preset: SpringPreset) -> Self {
        Self::from_apple(initial, preset.response, preset.damping_fraction)
    }

    /// Convenience constructor for [`SpringPreset::INTERACTIVE`].
    #[inline]
    pub fn interactive(initial: [f32; 2]) -> Self {
        Self::from_preset(initial, SpringPreset::INTERACTIVE)
    }

    /// Convenience constructor for [`SpringPreset::SNAPPY_CONTROL`].
    #[inline]
    pub fn snappy(initial: [f32; 2]) -> Self {
        Self::from_preset(initial, SpringPreset::SNAPPY_CONTROL)
    }

    /// Convenience constructor for [`SpringPreset::DEFAULT_SYSTEM`].
    #[inline]
    pub fn default_system(initial: [f32; 2]) -> Self {
        Self::from_preset(initial, SpringPreset::DEFAULT_SYSTEM)
    }

    /// Zero-hitch velocity-preserving retarget for `[x, y]`.
    #[inline]
    pub fn set_target(&mut self, target: [f32; 2]) {
        self.x.set_target(target[0]);
        self.y.set_target(target[1]);
    }

    /// Retargets normally, or snaps immediately under `reduce_motion`.
    #[inline]
    pub fn set_target_with_motion(&mut self, target: [f32; 2], reduce_motion: bool) {
        self.x.set_target_with_motion(target[0], reduce_motion);
        self.y.set_target_with_motion(target[1], reduce_motion);
    }

    /// Hands off 2D pointer velocity `[vx, vy]` directly to both axes.
    #[inline]
    pub fn set_velocity(&mut self, velocity: [f32; 2]) {
        self.x.set_velocity(velocity[0]);
        self.y.set_velocity(velocity[1]);
    }

    /// Immediately settles both axes at `value` with zero velocity.
    #[inline]
    pub fn snap(&mut self, value: [f32; 2]) {
        self.x.snap(value[0]);
        self.y.snap(value[1]);
    }

    /// Advances both axes by `dt` seconds.
    #[inline]
    pub fn step(&mut self, dt: f32) -> [f32; 2] {
        [self.x.step(dt), self.y.step(dt)]
    }

    /// Steps both axes normally, or snaps to target when `reduce_motion` is enabled.
    #[inline]
    pub fn step_with_motion(&mut self, dt: f32, reduce_motion: bool) -> [f32; 2] {
        [
            self.x.step_with_motion(dt, reduce_motion),
            self.y.step_with_motion(dt, reduce_motion),
        ]
    }

    /// Returns `true` if either axis is still animating.
    #[inline]
    pub fn is_animating(&self) -> bool {
        self.x.is_animating() || self.y.is_animating()
    }

    /// Current instantaneous `[x, y]` position.
    #[inline]
    pub const fn value(&self) -> [f32; 2] {
        [self.x.value(), self.y.value()]
    }

    /// Current target `[x, y]` position.
    #[inline]
    pub const fn target(&self) -> [f32; 2] {
        [self.x.target(), self.y.target()]
    }

    /// Current instantaneous `[vx, vy]` velocity.
    #[inline]
    pub const fn velocity(&self) -> [f32; 2] {
        [self.x.velocity(), self.y.velocity()]
    }
}

// ---------------------------------------------------------------------------
// 3. Apple Asymptotic Rubber-Band Damping (`rubber_band`)
// ---------------------------------------------------------------------------

/// Standard control-level asymptotic over-travel ceiling (`9%` of normalized track).
pub const RUBBER_BAND_CONTROL_LIMIT: f32 = 0.09;
/// Standard control-level rubber-band stiffness coefficient (`0.25` for Switch / Slider / Segmented).
pub const RUBBER_BAND_CONTROL_COEFF: f32 = 0.25;
/// Standard Apple UIScrollView / NSScrollView overscroll rubber-band coefficient (`0.55`).
pub const RUBBER_BAND_SCROLL_COEFF: f32 = 0.55;

/// Apple asymptotic rubber-band damping formula (`interactions.md` §0.3):
/// `rubber_band(over, limit, coeff) = (over * limit * coeff) / (limit + coeff * over)`.
///
/// Returns `0.0` for non-positive or non-finite inputs, and strictly approaches `limit` as `over -> +inf`.
#[inline]
pub fn rubber_band(over: f32, limit: f32, coeff: f32) -> f32 {
    if !over.is_finite()
        || !limit.is_finite()
        || !coeff.is_finite()
        || over <= 0.0
        || limit <= 0.0
        || coeff <= 0.0
    {
        0.0
    } else {
        (over * limit * coeff) / (limit + coeff * over)
    }
}

/// Applies symmetric [`rubber_band`] damping whenever `value` overshoots `[min, max]`.
#[inline]
pub fn rubber_band_signed(value: f32, min: f32, max: f32, limit: f32, coeff: f32) -> f32 {
    if value < min {
        min - rubber_band(min - value, limit, coeff)
    } else if value > max {
        max + rubber_band(value - max, limit, coeff)
    } else {
        value
    }
}

// ---------------------------------------------------------------------------
// 4. Two-Stage Accelerating HoldRepeater
// ---------------------------------------------------------------------------

/// Initial dwell before hold-repeat starts (`400ms`).
pub const HOLD_INITIAL_DELAY_MS: u128 = 400;
/// Stage-1 steady repeat interval (`90ms`).
pub const HOLD_REPEAT_INTERVAL_MS: u128 = 90;
/// Accumulated active hold duration required to enter Stage-2 turbo repeat (`1500ms`).
pub const HOLD_TURBO_THRESHOLD_MS: u128 = 1500;
/// Stage-2 turbo repeat interval (`35ms`).
pub const HOLD_TURBO_INTERVAL_MS: u128 = 35;

/// Accelerating press-and-hold repeater for `Stepper`, Scrollbar track paging, and spin buttons
/// (`interactions.md` §0.4):
/// - `start()` fires immediately (`true`)
/// - `400ms` initial delay -> `90ms` repeat -> `1500ms` turbo `35ms` repeat
/// - Pauses elapsed hold accumulation and firing while `!armed_inside`, resuming cleanly on re-entry.
#[derive(Clone, Debug, Default)]
pub struct HoldRepeater {
    active: bool,
    last_observed_at: Option<Instant>,
    held_active_ms: u128,
    since_last_fire_ms: u128,
    fired_post_delay: bool,
    pub armed_inside: bool,
}

impl HoldRepeater {
    /// Creates an idle hold repeater.
    #[inline]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns `true` if a hold session is currently active (even if temporarily paused outside).
    #[inline]
    pub const fn is_active(&self) -> bool {
        self.active
    }

    /// Accumulated active milliseconds spent while `armed_inside == true`.
    #[inline]
    pub const fn held_active_ms(&self) -> u128 {
        self.held_active_ms
    }

    /// Starts hold-repeat at `Instant::now()` and immediately fires the first step (`true`).
    #[inline]
    pub fn start(&mut self) -> bool {
        self.start_at(Instant::now())
    }

    /// Deterministic variant of [`Self::start`] accepting an explicit timestamp.
    pub fn start_at(&mut self, now: Instant) -> bool {
        self.active = true;
        self.last_observed_at = Some(now);
        self.held_active_ms = 0;
        self.since_last_fire_ms = 0;
        self.fired_post_delay = false;
        self.armed_inside = true;
        true
    }

    /// Updates `armed_inside` at `Instant::now()`, pausing hold accumulation when leaving the hit zone.
    #[inline]
    pub fn set_armed_inside(&mut self, inside: bool) {
        self.set_armed_inside_at(Instant::now(), inside);
    }

    /// Deterministic variant of [`Self::set_armed_inside`] accepting an explicit timestamp.
    pub fn set_armed_inside_at(&mut self, now: Instant, inside: bool) {
        if !self.active {
            self.armed_inside = false;
            return;
        }
        if self.armed_inside
            && !inside
            && let Some(prev) = self.last_observed_at
        {
            let dt_ms = now.saturating_duration_since(prev).as_millis();
            self.held_active_ms = self.held_active_ms.saturating_add(dt_ms);
            self.since_last_fire_ms = self.since_last_fire_ms.saturating_add(dt_ms);
        }
        self.last_observed_at = Some(now);
        self.armed_inside = inside;
    }

    /// Polls at `Instant::now()`; returns `true` whenever a repeat step should fire.
    #[inline]
    pub fn tick(&mut self) -> bool {
        self.tick_at(Instant::now())
    }

    /// Deterministic variant of [`Self::tick`] accepting an explicit timestamp.
    pub fn tick_at(&mut self, now: Instant) -> bool {
        if !self.active {
            return false;
        }
        if !self.armed_inside {
            self.last_observed_at = Some(now);
            return false;
        }
        let dt_ms = self
            .last_observed_at
            .map_or(0, |prev| now.saturating_duration_since(prev).as_millis());
        self.last_observed_at = Some(now);
        self.held_active_ms = self.held_active_ms.saturating_add(dt_ms);

        if self.held_active_ms < HOLD_INITIAL_DELAY_MS {
            return false;
        }

        if !self.fired_post_delay {
            self.fired_post_delay = true;
            self.since_last_fire_ms = 0;
            return true;
        }

        self.since_last_fire_ms = self.since_last_fire_ms.saturating_add(dt_ms);
        let interval_ms = if self.held_active_ms >= HOLD_TURBO_THRESHOLD_MS {
            HOLD_TURBO_INTERVAL_MS
        } else {
            HOLD_REPEAT_INTERVAL_MS
        };
        if self.since_last_fire_ms >= interval_ms {
            self.since_last_fire_ms = 0;
            true
        } else {
            false
        }
    }

    /// Stops the hold repeater and resets all timers.
    pub fn stop(&mut self) {
        self.active = false;
        self.last_observed_at = None;
        self.held_active_ms = 0;
        self.since_last_fire_ms = 0;
        self.fired_post_delay = false;
        self.armed_inside = false;
    }
}

// ---------------------------------------------------------------------------
// 5. TransientGlassDriver (Rest <-> MagnifyLens Continuous Optical Driver)
// ---------------------------------------------------------------------------

/// Evaluated frame snapshot emitted by [`TransientGlassDriver`] for WGSL Liquid Glass uniforms
/// and knob overhang / velocity-stretch geometry.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TransientGlassSample {
    /// Continuous activation factor in `[0.0, 1.0]` (`0.0 = Rest`, `1.0 = Active MagnifyLens`).
    pub presence: f32,
    /// Continuous Snell refraction intensity (`0.0` at rest -> `active_refraction` when pressed).
    pub refraction: f32,
    /// Continuous frost/opacity mix (`rest_frost_mix` -> `active_frost_mix` when liquefied).
    pub frost_mix: f32,
    /// Continuous clear-coat specular rim intensity (`rest_rim` -> `active_rim`).
    pub rim_intensity: f32,
    /// Continuous clicked overhang interpolation factor in `[0.0, 1.0]`.
    pub overhang_factor: f32,
    /// Area-preserving horizontal drag stretch (`1.0..=1.14`; locked to `1.0` under `reduce_motion`).
    pub scale_x: f32,
    /// Area-preserving vertical companion scale (`1.0 / sqrt(scale_x)`; `1.0` under `reduce_motion`).
    pub scale_y: f32,
    /// Local normalized pointer coordinate `[u, v]` in `[0.0, 1.0]^2` driving Fresnel rim tracking.
    pub local_pointer_uv: [f32; 2],
}

/// Shared continuous optical & morph driver transitioning controls between Rest solid/frosted
/// knobs and Active transparent `MagnifyLens` droplets (`interactions.md` §0.5 & `SKILL.md` §4.1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TransientGlassDriver {
    pub active_spring: Spring1D,
    pub local_pointer_uv: [f32; 2],
    stretch_spring: Spring1D,
    rest_frost_mix: f32,
    active_frost_mix: f32,
    active_refraction: f32,
    rest_rim_intensity: f32,
    active_rim_intensity: f32,
}

impl Default for TransientGlassDriver {
    fn default() -> Self {
        Self::new()
    }
}

impl TransientGlassDriver {
    /// Creates a default driver tuned for `MagnifyLens` (`0.0 -> 0.90` refraction, `1.0 -> 0.0` frost).
    #[inline]
    pub fn new() -> Self {
        Self::with_profile(1.0, 0.0, 0.90, 0.12, 0.50)
    }

    /// Creates a driver calibrated for `MacSwitch` `Lip Bezel` MagnifyLens (`interactions.md` §1.1:
    /// `refraction -> 0.90`, `frost_mix 1.0 -> 0.20`, `rim_intensity 0.12 -> 0.50`).
    #[inline]
    pub fn switch_lens() -> Self {
        Self::with_profile(1.0, 0.20, 0.90, 0.12, 0.50)
    }

    /// Creates a driver calibrated for `MacSlider` `Convex Squircle` MagnifyLens (`interactions.md` §1.3:
    /// `refraction -> 0.90`, `frost_mix 1.0 -> 0.0` crystal-clear center, `rim_intensity 0.12 -> 0.45`).
    #[inline]
    pub fn slider_lens() -> Self {
        Self::with_profile(1.0, 0.0, 0.90, 0.12, 0.45)
    }

    /// Creates a driver calibrated for `MacSegmentedControl` Press & Scrub roaming lens (`interactions.md` §1.4).
    #[inline]
    pub fn segmented_lens() -> Self {
        Self::with_profile(1.0, 0.10, 0.75, 0.15, 0.45)
    }

    /// Creates a custom transient glass driver with explicit optical endpoints.
    #[inline]
    pub fn with_profile(
        rest_frost_mix: f32,
        active_frost_mix: f32,
        active_refraction: f32,
        rest_rim_intensity: f32,
        active_rim_intensity: f32,
    ) -> Self {
        Self {
            active_spring: Spring1D::interactive(0.0),
            local_pointer_uv: [0.5, 0.5],
            stretch_spring: Spring1D::interactive(1.0),
            rest_frost_mix: rest_frost_mix.clamp(0.0, 1.0),
            active_frost_mix: active_frost_mix.clamp(0.0, 1.0),
            active_refraction: active_refraction.clamp(0.0, 1.0),
            rest_rim_intensity: rest_rim_intensity.clamp(0.0, 1.0),
            active_rim_intensity: active_rim_intensity.clamp(0.0, 1.0),
        }
    }

    /// Computes horizontal drag velocity stretch `scale_x = 1.0 + clamp(|vx| * 0.00018, 0.0, 0.14)`
    /// (`SKILL.md` §4.1 & `interactions.md` §1.1).
    #[inline]
    pub fn stretch_x(vx_px_per_sec: f32) -> f32 {
        if !vx_px_per_sec.is_finite() {
            return 1.0;
        }
        1.0 + (vx_px_per_sec.abs() * 0.00018).clamp(0.0, 0.14)
    }

    /// Computes area-preserving `[scale_x, scale_y]` (`scale_y = 1 / sqrt(scale_x)`), collapsing
    /// cleanly to `[1.0, 1.0]` when `reduce_motion` is enabled.
    #[inline]
    pub fn stretch_xy(vx_px_per_sec: f32, reduce_motion: bool) -> [f32; 2] {
        if reduce_motion {
            return [1.0, 1.0];
        }
        let sx = Self::stretch_x(vx_px_per_sec);
        [sx, 1.0 / sx.sqrt()]
    }

    /// Retargets active lens liquefaction (`0.0 <-> 1.0`), snapping immediately under `reduce_motion`.
    #[inline]
    pub fn set_active(&mut self, active: bool, reduce_motion: bool) {
        let target = if active { 1.0 } else { 0.0 };
        self.active_spring.set_target_with_motion(target, reduce_motion);
        if !active {
            self.stretch_spring.set_target_with_motion(1.0, reduce_motion);
        }
    }

    /// Updates local pointer tracking UV (`[0.0..=1.0, 0.0..=1.0]`).
    #[inline]
    pub fn set_pointer_uv(&mut self, uv: [f32; 2]) {
        let u = if uv[0].is_finite() {
            uv[0].clamp(0.0, 1.0)
        } else {
            0.5
        };
        let v = if uv[1].is_finite() {
            uv[1].clamp(0.0, 1.0)
        } else {
            0.5
        };
        self.local_pointer_uv = [u, v];
    }

    /// Feeds horizontal drag speed (`px/s`) into the velocity-stretch spring (suppressed under `reduce_motion`).
    #[inline]
    pub fn set_drag_velocity(&mut self, vx_px_per_sec: f32, reduce_motion: bool) {
        if reduce_motion {
            self.stretch_spring.snap(1.0);
        } else {
            self.stretch_spring.set_target(Self::stretch_x(vx_px_per_sec));
        }
    }

    /// Advances internal springs by `dt` seconds (honoring `reduce_motion`) and returns the
    /// interpolated optical snapshot.
    #[inline]
    pub fn step(&mut self, dt: f32, reduce_motion: bool) -> TransientGlassSample {
        self.active_spring.step_with_motion(dt, reduce_motion);
        if reduce_motion {
            self.stretch_spring.snap(1.0);
        } else {
            self.stretch_spring.step(dt);
        }
        self.sample(reduce_motion)
    }

    /// Evaluates current continuous optical parameters without stepping time.
    #[inline]
    pub fn sample(&self, reduce_motion: bool) -> TransientGlassSample {
        let t = self.active_spring.value().clamp(0.0, 1.0);
        let scale_x = if reduce_motion {
            1.0
        } else {
            self.stretch_spring.value().clamp(1.0, 1.14)
        };
        let scale_y = if reduce_motion {
            1.0
        } else {
            1.0 / scale_x.sqrt()
        };
        TransientGlassSample {
            presence: t,
            refraction: self.active_refraction * t,
            frost_mix: self.rest_frost_mix + (self.active_frost_mix - self.rest_frost_mix) * t,
            rim_intensity: self.rest_rim_intensity
                + (self.active_rim_intensity - self.rest_rim_intensity) * t,
            overhang_factor: t,
            scale_x,
            scale_y,
            local_pointer_uv: self.local_pointer_uv,
        }
    }

    /// Current activation progress in `[0.0, 1.0]`.
    #[inline]
    pub fn presence(&self) -> f32 {
        self.active_spring.value().clamp(0.0, 1.0)
    }

    /// Returns `true` while any internal spring needs subsequent animation frames.
    #[inline]
    pub fn is_animating(&self) -> bool {
        self.active_spring.is_animating() || self.stretch_spring.is_animating()
    }
}

// ---------------------------------------------------------------------------
// 6. Breathing Caret Curve & 3-State Input Surface Transition Physics
// ---------------------------------------------------------------------------

/// Duration (`0.50 s`) after typing, deletion, arrow movement, or click focus during which the
/// insertion caret remains locked solid (`alpha = 1.0`) before entering smooth cosine breathing.
pub const CARET_TYPING_SOLID_SECS: f32 = 0.50;

/// Full breathing cycle period (`1.00 s`) for an idle focused macOS insertion caret.
pub const CARET_BREATHE_PERIOD_SECS: f32 = 1.0;

/// Minimum ember opacity (`0.06`) at the trough of the cosine breathing curve (never harsh binary off).
pub const CARET_BREATHE_ALPHA_MIN: f32 = 0.06;

/// Opacity amplitude (`0.94`, spanning `0.06..=1.00`) of the cosine breathing curve.
pub const CARET_BREATHE_ALPHA_SPAN: f32 = 0.94;

/// Smooth hover transition duration (`120 ms`) for the 3-state Liquid Glass input surface.
pub const INPUT_HOVER_TRANSITION_SECS: f32 = 0.12;

/// Snappy focus spring response (`150 ms`) for focused input backing & single-layer `#007AFF` focus ring.
pub const INPUT_FOCUS_SPRING_SECS: f32 = 0.15;

/// Starting outer focus ring expansion factor (`1.04x -> 1.00x`) on focus entry.
pub const INPUT_FOCUS_RING_START_SCALE: f32 = 1.04;

/// Evaluates the native macOS cosine breathing caret opacity in `[0.0, 1.0]`:
/// - Unfocused (`!focused`) -> `0.0` (hidden).
/// - Focused under `reduce_motion` or `!os_blink_enabled` -> `1.0` (solid, zero animation redraws).
/// - Focused with `dt_secs < 0.50s` -> `1.0` (solid hold while actively typing/moving).
/// - Focused with `dt_secs >= 0.50s` -> `0.06 + 0.94 * (0.5 + 0.5 * cos(phase))`,
///   where `phase = ((dt_secs - 0.50) % 1.0) * TAU`.
#[inline]
pub fn caret_breathing_alpha(
    dt_secs: f32,
    focused: bool,
    os_blink_enabled: bool,
    reduce_motion: bool,
) -> f32 {
    if !focused {
        return 0.0;
    }
    if reduce_motion
        || !os_blink_enabled
        || !dt_secs.is_finite()
        || dt_secs < CARET_TYPING_SOLID_SECS
    {
        return 1.0;
    }
    let cycle_t = (dt_secs - CARET_TYPING_SOLID_SECS).rem_euclid(CARET_BREATHE_PERIOD_SECS);
    let phase = (cycle_t / CARET_BREATHE_PERIOD_SECS) * std::f32::consts::TAU;
    (CARET_BREATHE_ALPHA_MIN + CARET_BREATHE_ALPHA_SPAN * (0.5 + 0.5 * phase.cos()))
        .clamp(CARET_BREATHE_ALPHA_MIN, 1.0)
}

/// Returns `true` strictly while a focused input's caret requires local redraw ticks (`false`
/// immediately when unfocused, under `reduce_motion`, or when OS caret blink is disabled).
#[inline]
pub const fn caret_needs_redraw(
    focused: bool,
    os_blink_enabled: bool,
    reduce_motion: bool,
) -> bool {
    focused && os_blink_enabled && !reduce_motion
}

/// Momentum-inheriting `Rest <-> Hovered (120 ms) <-> Focused (150 ms)` input surface transition
/// controller driving backing contrast lift and `1.04x -> 1.00x` outer focus ring contraction.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InputSurfaceTransition {
    pub hover_spring: Spring1D,
    pub focus_spring: Spring1D,
}

impl Default for InputSurfaceTransition {
    fn default() -> Self {
        Self::new()
    }
}

impl InputSurfaceTransition {
    /// Creates a settled resting input surface transition (`hover = 0.0`, `focus = 0.0`).
    #[inline]
    pub fn new() -> Self {
        Self {
            hover_spring: Spring1D::from_apple(0.0, INPUT_HOVER_TRANSITION_SECS, 1.0),
            focus_spring: Spring1D::from_apple(0.0, INPUT_FOCUS_SPRING_SECS, 0.92),
        }
    }

    /// Retargets hover/focus endpoints while preserving instantaneous spring velocity.
    #[inline]
    pub fn set_state(&mut self, hovered: bool, focused: bool, reduce_motion: bool) {
        self.hover_spring
            .set_target_with_motion(if hovered && !focused { 1.0 } else { 0.0 }, reduce_motion);
        self.focus_spring
            .set_target_with_motion(if focused { 1.0 } else { 0.0 }, reduce_motion);
    }

    /// Immediately releases focus (e.g. on global single-responder handoff to another control or
    /// canvas click), leaving hover intact only when `hovered == true`.
    #[inline]
    pub fn blur(&mut self, hovered: bool, reduce_motion: bool) {
        self.set_state(hovered, false, reduce_motion);
    }

    /// Advances both springs by `dt` seconds (or snaps immediately under `reduce_motion`).
    #[inline]
    pub fn step(&mut self, dt: f32, reduce_motion: bool) {
        self.hover_spring.step_with_motion(dt, reduce_motion);
        self.focus_spring.step_with_motion(dt, reduce_motion);
    }

    /// Hover blend factor in `[0.0, 1.0]`.
    #[inline]
    pub fn hover_factor(&self) -> f32 {
        self.hover_spring.value().clamp(0.0, 1.0)
    }

    /// Focus blend factor in `[0.0, 1.0]`.
    #[inline]
    pub fn focus_factor(&self) -> f32 {
        self.focus_spring.value().clamp(0.0, 1.0)
    }

    /// Outer focus ring contraction scale (`1.04x -> 1.00x` as focus settles; `1.00x` under `reduce_motion`).
    #[inline]
    pub fn focus_ring_scale(&self, reduce_motion: bool) -> f32 {
        if reduce_motion {
            return 1.0;
        }
        let f = self.focus_factor();
        INPUT_FOCUS_RING_START_SCALE + (1.0 - INPUT_FOCUS_RING_START_SCALE) * f
    }

    /// Returns `true` while either hover or focus spring still requires animation frames.
    #[inline]
    pub fn is_animating(&self) -> bool {
        self.hover_spring.is_animating() || self.focus_spring.is_animating()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointer_session_and_velocity_tracker_cover_armed_cancel_drag_and_flick() {
        let t0 = Instant::now();
        let mut s = PointerSession::new();
        assert_eq!(s.phase(), PointerPhase::Idle);
        assert!(!s.is_active());

        // Press -> leave hit zone -> re-enter -> click.
        s.begin_at(t0, [10.0, 10.0]);
        assert_eq!(s.phase(), PointerPhase::ArmedInside);
        assert!(s.is_armed_inside());

        let p1 = s.update_at(t0 + Duration::from_millis(10), [11.0, 10.5], false, true);
        assert_eq!(p1, PointerPhase::ArmedOutside);
        let p2 = s.update_at(t0 + Duration::from_millis(20), [10.5, 10.5], true, true);
        assert_eq!(p2, PointerPhase::ArmedInside);
        assert_eq!(
            s.end_at(t0 + Duration::from_millis(30), [10.5, 10.5], true),
            PointerEndOutcome::Clicked
        );
        assert_eq!(s.phase(), PointerPhase::Idle);

        // Press -> release outside -> Cancelled.
        s.begin_at(t0, [10.0, 10.0]);
        assert_eq!(
            s.update_at(t0 + Duration::from_millis(10), [12.0, 10.0], false, false),
            PointerPhase::ArmedOutside
        );
        assert_eq!(
            s.end_at(t0 + Duration::from_millis(20), [50.0, 10.0], false),
            PointerEndOutcome::Cancelled
        );

        // Drag past DRAG_SLOP_PX (3.0) + 80ms sliding window velocity pruning.
        s.begin_at(t0, [0.0, 0.0]);
        s.update_at(t0 + Duration::from_millis(20), [10.0, 0.0], true, true);
        assert!(s.is_dragging());
        s.update_at(t0 + Duration::from_millis(120), [60.0, 0.0], true, true);
        s.update_at(t0 + Duration::from_millis(160), [100.0, 20.0], true, true);
        // Samples at t0 and t0+20ms are >80ms older than t0+160ms and pruned;
        // remaining window spans 40ms from (60, 0) -> (100, 20) => vx = 1000 px/s, vy = 500 px/s.
        let vel = s.velocity_px_per_sec();
        assert!((vel[0] - 1000.0).abs() < 1.0, "expected vx=1000, got {}", vel[0]);
        assert!((vel[1] - 500.0).abs() < 1.0, "expected vy=500, got {}", vel[1]);
        assert_eq!(
            s.end_at(t0 + Duration::from_millis(160), [100.0, 20.0], true),
            PointerEndOutcome::DragEnded
        );

        // Cancel aborts active session cleanly.
        s.begin_at(t0, [5.0, 5.0]);
        assert_eq!(s.cancel(), PointerEndOutcome::Cancelled);
        assert_eq!(s.cancel(), PointerEndOutcome::None);
    }

    #[test]
    fn spring1d_and_spring2d_verify_apple_constants_zero_hitch_and_reduce_motion() {
        // Verify exact Apple SwiftUI physics conversion (SKILL.md §4.2):
        // INTERACTIVE: 0.15s / 0.860 -> k ≈ 1754.6, c ≈ 72.05
        let interactive = Spring1D::interactive(0.0);
        assert!((interactive.stiffness - 1754.6).abs() < 0.2);
        assert!((interactive.damping - 72.05).abs() < 0.1);

        // SNAPPY_CONTROL: 0.28s / 0.840 -> k ≈ 503.7, c ≈ 37.70
        let snappy = Spring1D::snappy(0.0);
        assert!((snappy.stiffness - 503.55).abs() < 0.3);
        assert!((snappy.damping - 37.70).abs() < 0.1);

        // DEFAULT_SYSTEM: 0.55s / 0.825 -> k ≈ 130.5, c ≈ 18.85
        let system = Spring1D::default_system(0.0);
        assert!((system.stiffness - 130.51).abs() < 0.2);
        assert!((system.damping - 18.85).abs() < 0.1);

        // Zero-hitch velocity-inheriting interruption: reversing target mid-flight preserves momentum.
        let mut s = Spring1D::snappy(0.0);
        s.set_target(1.0);
        assert!(s.is_animating());
        for _ in 0..5 {
            s.step(1.0 / 60.0);
        }
        let mid_v = s.value();
        let mid_vel = s.velocity();
        assert!(mid_v > 0.1 && mid_v < 1.0);
        assert!(mid_vel > 1.0);

        s.set_target(0.0);
        assert_eq!(s.value(), mid_v);
        assert_eq!(s.velocity(), mid_vel);
        for _ in 0..180 {
            s.step(1.0 / 60.0);
        }
        assert!(!s.is_animating());
        assert_eq!(s.value(), 0.0);
        assert_eq!(s.velocity(), 0.0);

        // Clamped dt (e.g. 5.0s hitch) never diverges.
        let mut s_hitch = Spring1D::interactive(0.0);
        s_hitch.set_target(1.0);
        let after_hitch = s_hitch.step(5.0);
        assert!(after_hitch.is_finite() && after_hitch > 0.0 && after_hitch < 2.0);

        // Spring2D + Reduce Motion instant snap.
        let mut s2 = Spring2D::snappy([0.0, 0.0]);
        s2.set_target([100.0, 40.0]);
        s2.set_velocity([250.0, -50.0]);
        assert!(s2.is_animating());
        let snapped = s2.step_with_motion(1.0 / 60.0, true);
        assert_eq!(snapped, [100.0, 40.0]);
        assert!(!s2.is_animating());
    }

    #[test]
    fn rubber_band_is_monotonic_asymptotic_and_clamps_non_positive() {
        assert_eq!(rubber_band(0.0, RUBBER_BAND_CONTROL_LIMIT, RUBBER_BAND_CONTROL_COEFF), 0.0);
        assert_eq!(rubber_band(-0.5, RUBBER_BAND_CONTROL_LIMIT, RUBBER_BAND_CONTROL_COEFF), 0.0);

        let a = rubber_band(0.1, RUBBER_BAND_CONTROL_LIMIT, RUBBER_BAND_CONTROL_COEFF);
        let b = rubber_band(1.0, RUBBER_BAND_CONTROL_LIMIT, RUBBER_BAND_CONTROL_COEFF);
        let c = rubber_band(100.0, RUBBER_BAND_CONTROL_LIMIT, RUBBER_BAND_CONTROL_COEFF);
        assert!(a > 0.0 && a < b && b < c && c < RUBBER_BAND_CONTROL_LIMIT);

        let clamped_hi = rubber_band_signed(1.5, 0.0, 1.0, RUBBER_BAND_CONTROL_LIMIT, RUBBER_BAND_CONTROL_COEFF);
        let clamped_lo = rubber_band_signed(-0.5, 0.0, 1.0, RUBBER_BAND_CONTROL_LIMIT, RUBBER_BAND_CONTROL_COEFF);
        assert!(clamped_hi > 1.0 && clamped_hi < 1.0 + RUBBER_BAND_CONTROL_LIMIT);
        assert!(clamped_lo < 0.0 && clamped_lo > -RUBBER_BAND_CONTROL_LIMIT);
        assert_eq!(rubber_band_signed(0.4, 0.0, 1.0, 0.09, 0.25), 0.4);
    }

    #[test]
    fn hold_repeater_follows_400ms_90ms_1500ms_35ms_and_pauses_outside() {
        let t0 = Instant::now();
        let mut rep = HoldRepeater::new();

        // Immediate first fire on MouseDown.
        assert!(rep.start_at(t0));
        assert!(rep.is_active());

        // Silent during 400ms initial delay.
        assert!(!rep.tick_at(t0 + Duration::from_millis(200)));
        assert!(!rep.tick_at(t0 + Duration::from_millis(399)));

        // Fires once 400ms delay elapses.
        assert!(rep.tick_at(t0 + Duration::from_millis(400)));
        // Silent before 90ms repeat interval.
        assert!(!rep.tick_at(t0 + Duration::from_millis(489)));
        assert!(rep.tick_at(t0 + Duration::from_millis(490)));

        // Leaving hit zone pauses both firing and held accumulation.
        rep.set_armed_inside_at(t0 + Duration::from_millis(500), false);
        assert!(!rep.tick_at(t0 + Duration::from_millis(2500)));
        // Re-entering resumes without jumping prematurely into turbo.
        rep.set_armed_inside_at(t0 + Duration::from_millis(2500), true);
        assert!(rep.held_active_ms() < HOLD_TURBO_THRESHOLD_MS);
        assert!(!rep.tick_at(t0 + Duration::from_millis(2540)));
        assert!(rep.tick_at(t0 + Duration::from_millis(2590)));

        // Advance active hold past 1500ms -> enters 35ms turbo mode.
        assert!(rep.tick_at(t0 + Duration::from_millis(3600)));
        assert!(rep.held_active_ms() >= HOLD_TURBO_THRESHOLD_MS);
        assert!(!rep.tick_at(t0 + Duration::from_millis(3634)));
        assert!(rep.tick_at(t0 + Duration::from_millis(3635)));

        rep.stop();
        assert!(!rep.is_active());
        assert!(!rep.tick_at(t0 + Duration::from_millis(4000)));
    }

    #[test]
    fn transient_glass_driver_interpolates_optics_velocity_stretch_and_honors_reduce_motion() {
        let mut drv = TransientGlassDriver::switch_lens();
        let rest = drv.sample(false);
        assert_eq!(rest.presence, 0.0);
        assert_eq!(rest.refraction, 0.0);
        assert_eq!(rest.frost_mix, 1.0);
        assert_eq!(rest.overhang_factor, 0.0);
        assert_eq!((rest.scale_x, rest.scale_y), (1.0, 1.0));

        // Activate lens + drag velocity + pointer tracking UV.
        drv.set_active(true, false);
        drv.set_pointer_uv([0.25, 0.80]);
        drv.set_drag_velocity(500.0, false);
        assert!(drv.is_animating());

        // Mid-flight continuous interpolation.
        let mid = drv.step(1.0 / 60.0, false);
        assert!(mid.presence > 0.0 && mid.presence < 1.0);
        assert!(mid.refraction > 0.0 && mid.refraction < 0.90);
        assert!(mid.frost_mix < 1.0 && mid.frost_mix > 0.20);
        assert!(mid.overhang_factor > 0.0 && mid.overhang_factor < 1.0);
        assert_eq!(mid.local_pointer_uv, [0.25, 0.80]);

        // Settle active lens + verify velocity stretch cap (1.14 max) & area conservation.
        drv.set_drag_velocity(2000.0, false);
        assert!((TransientGlassDriver::stretch_x(2000.0) - 1.14).abs() < 1e-6);
        let [sx, sy] = TransientGlassDriver::stretch_xy(500.0, false);
        assert!((sx - 1.09).abs() < 1e-6);
        assert!((sx * sy * sy - 1.0).abs() < 1e-5);

        for _ in 0..60 {
            drv.step(1.0 / 60.0, false);
        }
        let settled = drv.sample(false);
        assert!((settled.presence - 1.0).abs() < 1e-4);
        assert!((settled.refraction - 0.90).abs() < 1e-4);
        assert!((settled.frost_mix - 0.20).abs() < 1e-4);
        assert!((settled.rim_intensity - 0.50).abs() < 1e-4);
        assert!((settled.scale_x - 1.14).abs() < 1e-4);

        // Reduce Motion snaps immediately and suppresses velocity stretch.
        drv.set_active(false, true);
        let rm = drv.step(1.0 / 60.0, true);
        assert_eq!(rm.presence, 0.0);
        assert_eq!(rm.refraction, 0.0);
        assert_eq!((rm.scale_x, rm.scale_y), (1.0, 1.0));
        assert!(!drv.is_animating());
    }

    #[test]
    fn caret_breathing_alpha_and_input_surface_transition_match_contract() {
        // Unfocused hides caret and requests zero redraws.
        assert_eq!(caret_breathing_alpha(0.0, false, true, false), 0.0);
        assert_eq!(caret_breathing_alpha(0.75, false, true, false), 0.0);
        assert!(!caret_needs_redraw(false, true, false));

        // Solid typing hold for dt < 0.50s.
        assert_eq!(caret_breathing_alpha(0.0, true, true, false), 1.0);
        assert_eq!(caret_breathing_alpha(0.499, true, true, false), 1.0);
        assert!(caret_needs_redraw(true, true, false));

        // Cosine breathing after 0.50s:
        // dt = 0.50 -> 1.00, dt = 0.75 -> 0.53, dt = 1.00 -> 0.06, dt = 1.25 -> 0.53, dt = 1.50 -> 1.00
        assert!((caret_breathing_alpha(0.50, true, true, false) - 1.0).abs() < 1e-5);
        assert!((caret_breathing_alpha(0.75, true, true, false) - 0.53).abs() < 1e-4);
        assert!((caret_breathing_alpha(1.00, true, true, false) - 0.06).abs() < 1e-5);
        assert!((caret_breathing_alpha(1.25, true, true, false) - 0.53).abs() < 1e-4);
        assert!((caret_breathing_alpha(1.50, true, true, false) - 1.0).abs() < 1e-5);

        // Reduce motion or OS blink disabled locks solid 1.0 with zero redraws.
        assert_eq!(caret_breathing_alpha(1.00, true, false, false), 1.0);
        assert_eq!(caret_breathing_alpha(1.00, true, true, true), 1.0);
        assert!(!caret_needs_redraw(true, false, false));
        assert!(!caret_needs_redraw(true, true, true));

        // 3-state InputSurfaceTransition contracts outer ring 1.04x -> 1.00x and settles to idle.
        let mut tr = InputSurfaceTransition::new();
        assert!(!tr.is_animating());
        assert!((tr.focus_ring_scale(false) - 1.04).abs() < 1e-5);
        tr.set_state(false, true, false);
        assert!(tr.is_animating());
        for _ in 0..60 {
            tr.step(1.0 / 60.0, false);
        }
        assert!(!tr.is_animating());
        assert!((tr.focus_factor() - 1.0).abs() < 1e-4);
        assert!((tr.focus_ring_scale(false) - 1.0).abs() < 1e-4);

        // Exclusive focus blur settles cleanly back to 0.0 (zero idle frames after convergence).
        tr.blur(false, false);
        assert!(tr.is_animating());
        for _ in 0..60 {
            tr.step(1.0 / 60.0, false);
        }
        assert!(!tr.is_animating());
        assert_eq!(tr.focus_factor(), 0.0);
    }
}

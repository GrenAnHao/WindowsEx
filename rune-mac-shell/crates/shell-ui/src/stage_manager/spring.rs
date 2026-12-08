//! Interruptible 2nd-order near-critically-damped 1D spring preserving instantaneous velocity.

use super::fsm_types::StageSpringPreset;

/// Sub-step size (`8 ms`) keeping semi-implicit Euler integration unconditionally stable even
/// under large frame hitches (`dt` clamped to `64 ms`).
const MAX_SUBSTEP_SECS: f32 = 0.008;
/// Maximum delta time processed in a single tick (`64 ms`).
const MAX_FRAME_DT_SECS: f32 = 0.064;
/// Settling position threshold.
const SETTLE_POS_EPS: f32 = 0.0005;
/// Settling velocity threshold.
const SETTLE_VEL_EPS: f32 = 0.005;
/// Sub-pixel target deadzone preventing floating-point layout jitter from waking settled springs.
pub const STAGE_SPRING_TARGET_DEADZONE_PX: f32 = 0.05;

/// Interruptible 2nd-order damped spring (`damping = 2 * zeta * sqrt(stiffness)`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spring1D {
    pub value: f32,
    pub velocity: f32,
    pub target: f32,
    pub stiffness: f32,
    pub damping: f32,
}

impl Spring1D {
    /// Creates a spring with explicit `stiffness` and `damping_ratio` (`zeta`), settled at `initial`.
    #[inline]
    pub fn with_ratio(initial: f32, stiffness: f32, damping_ratio: f32) -> Self {
        let k = stiffness.max(1.0);
        let c = 2.0 * damping_ratio.max(0.0) * k.sqrt();
        Self {
            value: initial,
            velocity: 0.0,
            target: initial,
            stiffness: k,
            damping: c,
        }
    }

    /// Hover spring preset (`stiffness = 400.0`, `zeta = 0.90`, `damping = 36.0`).
    #[inline]
    pub fn hover(initial: f32) -> Self {
        Self::with_ratio(initial, 400.0, 0.90)
    }

    /// Hover spring driven by the selected [`StageSpringPreset`].
    #[inline]
    pub fn hover_for_preset(initial: f32, preset: StageSpringPreset) -> Self {
        let (k, z) = preset.hover_params();
        Self::with_ratio(initial, k, z)
    }

    /// Group fan-out spring (`0.92 * k, zeta`).
    #[inline]
    pub fn fan_for_preset(initial: f32, preset: StageSpringPreset) -> Self {
        let (k, z) = preset.fan_params();
        Self::with_ratio(initial, k, z)
    }

    /// Magnetic drag-target hover spring (`k = 460.0`, `zeta = 0.86`).
    #[inline]
    pub fn mag(initial: f32) -> Self {
        Self::with_ratio(initial, 460.0, 0.86)
    }

    /// Individual card lift spring when hovered inside a fanned group (`k = 460.0`, `zeta = 0.88`).
    #[inline]
    pub fn pick(initial: f32) -> Self {
        Self::with_ratio(initial, 460.0, 0.88)
    }

    /// Drop-release positional settling spring (`k = 440.0`, `zeta = 0.90`).
    #[inline]
    pub fn drop_pos(initial: f32) -> Self {
        Self::with_ratio(initial, 440.0, 0.90)
    }

    /// Drop-release scale settling spring (`k = 420.0`, `zeta = 0.90`).
    #[inline]
    pub fn drop_scale(initial: f32) -> Self {
        Self::with_ratio(initial, 420.0, 0.90)
    }

    /// Per-card flight spring preset (`k_i = max(320 - 22 * i, 250)`, `zeta = 0.92`) producing
    /// natural `15..25 ms` trailing stagger across multi-window groups without timers.
    #[inline]
    pub fn flight(initial: f32, card_index: usize) -> Self {
        let k = (320.0 - 22.0 * (card_index as f32)).max(250.0);
        Self::with_ratio(initial, k, 0.92)
    }

    /// Per-card flight spring driven by [`StageSpringPreset`] & transition direction.
    #[inline]
    pub fn flight_for_preset(
        initial: f32,
        card_index: usize,
        is_incoming: bool,
        is_single_extract: bool,
        preset: StageSpringPreset,
    ) -> Self {
        let (k, z) = if is_incoming {
            if is_single_extract {
                preset.incoming_single_flight_params()
            } else {
                preset.incoming_group_flight_params(card_index)
            }
        } else {
            preset.outgoing_flight_params(card_index)
        };
        Self::with_ratio(initial, k, z)
    }

    /// Sidebar slide / occlusion auto-hide spring preset (`k = 340.0`, `zeta = 0.92`).
    #[inline]
    pub fn sidebar_slide(initial: f32) -> Self {
        Self::with_ratio(initial, 340.0, 0.92)
    }

    /// Sidebar vertical slot reflow spring preset (`k = 380.0`, `zeta = 0.92`).
    #[inline]
    pub fn slot_y(initial: f32) -> Self {
        Self::with_ratio(initial, 380.0, 0.92)
    }

    /// Updates ONLY `self.target`, strictly preserving instantaneous `self.velocity` so rapid
    /// hover sweeps or mid-flight reversals brake and reverse smoothly without snapping.
    #[inline]
    pub fn set_target(&mut self, target: f32) {
        self.target = target;
    }

    /// Updates `(stiffness, damping)` cleanly while keeping live position and velocity intact.
    #[inline]
    pub fn set_params(&mut self, stiffness: f32, damping_ratio: f32) {
        let k = stiffness.max(1.0);
        self.stiffness = k;
        self.damping = 2.0 * damping_ratio.max(0.0) * k.sqrt();
    }

    /// Injects instantaneous velocity impulse (used for preset preview & merge settle bounce).
    #[inline]
    pub fn impulse(&mut self, velocity: f32) {
        self.velocity = velocity;
    }

    /// Updates `self.target` ONLY when `|target - self.target| > deadzone`, returning `true` when
    /// changed so `< 0.05 px` layout micro-jitter never wakes a settled `0 fps` spring.
    #[inline]
    pub fn set_target_with_deadzone(&mut self, target: f32, deadzone: f32) -> bool {
        if !target.is_finite() || (target - self.target).abs() <= deadzone.max(0.0) {
            return false;
        }
        self.target = target;
        true
    }

    /// Immediately snaps `value`, `target`, and clears `velocity = 0.0`.
    #[inline]
    pub fn snap(&mut self, value: f32) {
        self.value = value;
        self.target = value;
        self.velocity = 0.0;
    }

    /// Returns `true` when the spring has converged within settling tolerances.
    #[inline]
    pub fn is_settled(&self) -> bool {
        (self.value - self.target).abs() < SETTLE_POS_EPS && self.velocity.abs() < SETTLE_VEL_EPS
    }

    /// Advances simulation by `dt` seconds. Returns `true` if still animating (another VSync
    /// frame should be requested), or `false` once converged cleanly at `target`.
    pub fn tick(&mut self, dt: f32, reduce_motion: bool) -> bool {
        if reduce_motion {
            self.value = self.target;
            self.velocity = 0.0;
            return false;
        }
        if self.is_settled() {
            self.value = self.target;
            self.velocity = 0.0;
            return false;
        }
        if !dt.is_finite() || dt <= 0.0 {
            return true;
        }

        let mut remaining = dt.clamp(0.0, MAX_FRAME_DT_SECS);
        while remaining > 1e-6 {
            let h = remaining.min(MAX_SUBSTEP_SECS);
            let accel = -self.stiffness * (self.value - self.target) - self.damping * self.velocity;
            self.velocity += accel * h;
            self.value += self.velocity * h;
            remaining -= h;
        }

        if self.is_settled() {
            self.value = self.target;
            self.velocity = 0.0;
            false
        } else {
            true
        }
    }
}

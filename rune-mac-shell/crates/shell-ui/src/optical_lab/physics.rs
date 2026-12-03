//! Momentum-inheriting `OpticalSpring1D`, asymptotic Apple rubber-band damping, `Auto Flick`
//! synthetic gesture injector, and `2.5s @ 120Hz` Dual-Spring Oscilloscope with strict
//! zero-idle-redraw settling (`|val - target| < 0.0005 && |vel| < 0.005`).

use std::collections::VecDeque;
use std::f32::consts::TAU;

use macos_kit::area_preserving_jelly_scales;

use super::spec::PhysicsTuning;

/// Position settling threshold matching Dimension A3 (`|val - target| < 0.0005`).
pub const SPRING_SETTLE_POS_EPS: f32 = 0.0005;
/// Velocity settling threshold matching Dimension A3 (`|vel| < 0.005`).
pub const SPRING_SETTLE_VEL_EPS: f32 = 0.005;
/// Fixed integration microstep (`1/240s`) guaranteeing deterministic `time_scale` linearity and
/// calibrated `SNAPPY_CONTROL` (`0.28s, 0.84`) overshoot inside `[1.008, 1.028]`.
const SPRING_MICROSTEP_S: f32 = 1.0 / 240.0;
/// Oscilloscope sample rate (`120Hz`) and rolling window (`2.5s` -> `300` samples).
pub const OSCILLOSCOPE_HZ: f32 = 120.0;
pub const OSCILLOSCOPE_WINDOW_SECS: f32 = 2.5;
pub const OSCILLOSCOPE_CAPACITY: usize = 300;
/// Maximum `Reduce Motion` snap transition window (`<= 80ms`, `0%` overshoot).
pub const REDUCE_MOTION_SNAP_SECS: f32 = 0.065;
/// Fixed stage-local anchor droplet center `[x, y]` in DIPs for `Free Lens` liquid-bridge merge.
pub const FREE_LENS_ANCHOR_ORB_CENTER_DIP: [f32; 2] = [292.0, 276.0];
/// Radius (in DIPs) of the companion anchor droplet orb on the `Free Lens` stage.
pub const FREE_LENS_ANCHOR_ORB_RADIUS_DIP: f32 = 26.0;
/// Symmetric horizontal/vertical roam clamp (relative to stage center) inside which `Free Lens`
/// rubber-bands smoothly against stage borders.
pub const FREE_LENS_ROAM_LIMIT_DIP: f32 = 92.0;

/// Second-order damped spring preserving exact instantaneous `(value, velocity)` on mid-flight
/// retargets and guaranteeing zero idle GPU wakeups once settled.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OpticalSpring1D {
    pub value: f32,
    pub velocity: f32,
    pub target: f32,
    pub response_s: f32,
    pub damping: f32,
    accum_s: f32,
    reduce_motion_start: f32,
    reduce_motion_elapsed: f32,
    reduce_motion_active: bool,
}

impl OpticalSpring1D {
    /// Creates a settled spring at `initial` with Apple SwiftUI `(response_s, damping)`.
    #[inline]
    pub const fn new(initial: f32, response_s: f32, damping: f32) -> Self {
        Self {
            value: initial,
            velocity: 0.0,
            target: initial,
            response_s,
            damping,
            accum_s: 0.0,
            reduce_motion_start: initial,
            reduce_motion_elapsed: 0.0,
            reduce_motion_active: false,
        }
    }

    /// Official `SNAPPY_CONTROL` preset (`response = 0.28s, damping = 0.84`).
    #[inline]
    pub const fn snappy(initial: f32) -> Self {
        Self::new(initial, 0.28, 0.84)
    }

    /// Official `INTERACTIVE` press preset (`response = 0.15s, damping = 0.86`).
    #[inline]
    pub const fn interactive(initial: f32) -> Self {
        Self::new(initial, 0.15, 0.86)
    }

    /// Updates `(response_s, damping)` live without disturbing current `(value, velocity)`.
    #[inline]
    pub fn set_tuning(&mut self, response_s: f32, damping: f32) {
        self.response_s = response_s.clamp(0.04, 1.50);
        self.damping = damping.clamp(0.15, 1.50);
    }

    /// Retargets without clearing `velocity` or jumping `value` (Dimension C1: `|Δx|==0`, `|Δv|==0`).
    #[inline]
    pub fn set_target(&mut self, target: f32) {
        if target.is_finite() {
            self.target = target;
            self.reduce_motion_active = false;
        }
    }

    /// Retargets honoring `reduce_motion` (`<= 80ms` monotonic zero-overshoot ramp when enabled).
    #[inline]
    pub fn set_target_with_motion(&mut self, target: f32, reduce_motion: bool) {
        if !target.is_finite() {
            return;
        }
        if reduce_motion {
            if (target - self.value).abs() < SPRING_SETTLE_POS_EPS {
                self.snap(target);
            } else {
                self.reduce_motion_start = self.value;
                self.reduce_motion_elapsed = 0.0;
                self.reduce_motion_active = true;
                self.target = target;
                self.velocity = 0.0;
                self.accum_s = 0.0;
            }
        } else {
            self.set_target(target);
        }
    }

    /// Immediately snaps `value = target`, `velocity = 0.0` (settled).
    #[inline]
    pub fn snap(&mut self, value: f32) {
        if value.is_finite() {
            self.value = value;
            self.target = value;
            self.velocity = 0.0;
            self.accum_s = 0.0;
            self.reduce_motion_active = false;
        }
    }

    /// Injects flick velocity without disturbing `value`.
    #[inline]
    pub fn set_velocity(&mut self, velocity: f32) {
        if velocity.is_finite() {
            self.velocity = velocity;
        }
    }

    /// Returns `true` when strictly settled (`|val - target| < 0.0005 && |vel| < 0.005`).
    #[inline]
    pub fn is_settled(&self) -> bool {
        !self.reduce_motion_active
            && (self.value - self.target).abs() < SPRING_SETTLE_POS_EPS
            && self.velocity.abs() < SPRING_SETTLE_VEL_EPS
    }

    #[inline]
    pub fn is_animating(&self) -> bool {
        !self.is_settled()
    }

    fn step_microstep(&mut self, h: f32) {
        let omega = TAU / self.response_s.max(0.04);
        let k = omega * omega;
        let c = 2.0 * self.damping.max(0.05) * omega;
        // Stability guard for extreme user-dialed stiffness/damping; normal Apple presets stay
        // far below 0.90 and integrate cleanly via fixed 240Hz forward Euler.
        if c * h <= 0.95 && k * h * h <= 0.50 {
            let accel = -k * (self.value - self.target) - c * self.velocity;
            self.value += self.velocity * h;
            self.velocity += accel * h;
        } else {
            // Unconditionally stable closed-form fallback for extreme slider settings.
            let x0 = self.value - self.target;
            let v0 = self.velocity;
            let zeta = self.damping.max(0.05);
            if zeta < 0.9999 {
                let wd = omega * (1.0 - zeta * zeta).sqrt();
                let exp_t = (-zeta * omega * h).exp();
                let cos_t = (wd * h).cos();
                let sin_t = (wd * h).sin();
                let a = x0;
                let b = (v0 + zeta * omega * x0) / wd;
                let dx = exp_t * (a * cos_t + b * sin_t);
                let dv = exp_t
                    * ((-zeta * omega * a + wd * b) * cos_t + (-zeta * omega * b - wd * a) * sin_t);
                self.value = self.target + dx;
                self.velocity = dv;
            } else {
                let exp_t = (-omega * h).exp();
                let b = v0 + omega * x0;
                self.value = self.target + exp_t * (x0 + b * h);
                self.velocity = exp_t * (v0 - omega * b * h);
            }
        }
    }

    /// Advances the spring by `dt_secs` scaled by `time_scale` (honoring `reduce_motion`).
    pub fn step_scaled(&mut self, dt_secs: f32, time_scale: f32, reduce_motion: bool) -> f32 {
        if !dt_secs.is_finite() || dt_secs <= 0.0 || self.is_settled() {
            return self.value;
        }
        let ts = if time_scale.is_finite() {
            time_scale.clamp(0.0, 4.0)
        } else {
            1.0
        };
        if ts <= 0.0 {
            return self.value;
        }

        if reduce_motion || self.reduce_motion_active {
            self.reduce_motion_elapsed += dt_secs * ts;
            let u = (self.reduce_motion_elapsed / REDUCE_MOTION_SNAP_SECS).clamp(0.0, 1.0);
            self.value = self.reduce_motion_start + (self.target - self.reduce_motion_start) * u;
            self.velocity = 0.0;
            if u >= 1.0 {
                self.value = self.target;
                self.reduce_motion_active = false;
            }
            return self.value;
        }

        self.accum_s += dt_secs.min(0.1) * ts;
        while self.accum_s >= SPRING_MICROSTEP_S {
            self.step_microstep(SPRING_MICROSTEP_S);
            self.accum_s -= SPRING_MICROSTEP_S;
            if (self.value - self.target).abs() < SPRING_SETTLE_POS_EPS
                && self.velocity.abs() < SPRING_SETTLE_VEL_EPS
            {
                self.value = self.target;
                self.velocity = 0.0;
                self.accum_s = 0.0;
                return self.value;
            }
        }
        self.value
    }
}

/// Apple asymptotic rubber-band overscroll formula strictly bounded below `max_val + limit` and
/// above `min_val - limit` for arbitrary overscroll distance (`excess -> +inf`).
#[inline]
pub fn rubber_band_asymptotic(
    raw_t: f32,
    min_t: f32,
    max_t: f32,
    limit: f32,
    coeff: f32,
) -> f32 {
    let lim = limit.max(1e-4);
    let c = coeff.max(1e-4);
    if raw_t > max_t {
        let excess = raw_t - max_t;
        max_t + (lim * excess * c) / (lim + excess * c)
    } else if raw_t < min_t {
        let excess = min_t - raw_t;
        min_t - (lim * excess * c) / (lim + excess * c)
    } else {
        raw_t
    }
}

/// One sample point stored in the 120Hz rolling 2.5s oscilloscope buffer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OscilloscopeSample {
    pub time_s: f32,
    pub pos: f32,
    pub active: f32,
    pub target: f32,
}

/// Synthetic standard flick gesture sequence triggered by `[ ▶ Auto Flick ]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AutoFlickSequence {
    pub active: bool,
    pub elapsed_s: f32,
    pub from_pos: f32,
    pub to_pos: f32,
    pub released: bool,
}

impl Default for AutoFlickSequence {
    fn default() -> Self {
        Self {
            active: false,
            elapsed_s: 0.0,
            from_pos: 0.0,
            to_pos: 1.0,
            released: false,
        }
    }
}

/// Live dual-spring oscilloscope and gesture physics state for the Optical & Physics Lab.
#[derive(Clone, Debug)]
pub struct DualSpringOscilloscope {
    pub pos_spring: OpticalSpring1D,
    pub active_spring: OpticalSpring1D,
    pub samples: VecDeque<OscilloscopeSample>,
    pub clock_s: f32,
    sample_accum_s: f32,
    /// Last gesture step metrics shown in monospace corner telemetry.
    pub peak_overshoot_pct: f32,
    pub settling_time_ms: f32,
    step_start_s: f32,
    step_origin: f32,
    step_target: f32,
    step_peak_overshoot: f32,
    step_measuring: bool,
    pub flick: AutoFlickSequence,
}

impl Default for DualSpringOscilloscope {
    fn default() -> Self {
        Self::new(0.0, 1.0)
    }
}

impl DualSpringOscilloscope {
    pub fn new(initial_pos: f32, initial_active: f32) -> Self {
        let mut samples = VecDeque::with_capacity(OSCILLOSCOPE_CAPACITY);
        for i in 0..60 {
            let t = -((59 - i) as f32) / OSCILLOSCOPE_HZ;
            samples.push_back(OscilloscopeSample {
                time_s: t,
                pos: initial_pos,
                active: initial_active,
                target: initial_pos,
            });
        }
        Self {
            pos_spring: OpticalSpring1D::snappy(initial_pos),
            active_spring: OpticalSpring1D::interactive(initial_active),
            samples,
            clock_s: 0.0,
            sample_accum_s: 0.0,
            peak_overshoot_pct: 0.0,
            settling_time_ms: 0.0,
            step_start_s: 0.0,
            step_origin: initial_pos,
            step_target: initial_pos,
            step_peak_overshoot: 0.0,
            step_measuring: false,
            flick: AutoFlickSequence::default(),
        }
    }

    /// Triggers `[ ▶ Auto Flick ]`: synthetic press swell (`0..55ms`) -> flick velocity handoff ->
    /// damped settle across `0.0 <-> 1.0` (or `<= 80ms` zero-overshoot snap under `reduce_motion`).
    pub fn trigger_auto_flick(&mut self, tuning: &PhysicsTuning, reduce_motion: bool) {
        self.pos_spring
            .set_tuning(tuning.settle_response_s, tuning.settle_damping);
        self.active_spring
            .set_tuning(tuning.press_response_s, tuning.press_damping);
        let from = if self.pos_spring.target >= 0.5 {
            1.0
        } else {
            0.0
        };
        let to = if from >= 0.5 { 0.0 } else { 1.0 };
        self.pos_spring.snap(from);
        if tuning.active_lock.is_none() {
            self.active_spring.snap(0.0);
        }

        self.step_start_s = self.clock_s;
        self.step_origin = from;
        self.step_target = to;
        self.step_peak_overshoot = 0.0;
        self.peak_overshoot_pct = 0.0;
        self.settling_time_ms = 0.0;
        self.step_measuring = true;

        // Reset rolling buffer to a crisp 35ms pre-trigger baseline so the oscilloscope wave fills
        // the plot cleanly from left to right when Auto Flick begins.
        self.samples.clear();
        let active0 = tuning.active_lock.unwrap_or(0.0);
        for i in (1..=4).rev() {
            self.samples.push_back(OscilloscopeSample {
                time_s: self.clock_s - (i as f32) / OSCILLOSCOPE_HZ,
                pos: from,
                active: active0,
                target: from,
            });
        }

        if reduce_motion {
            self.flick.active = false;
            self.pos_spring.set_target_with_motion(to, true);
            if let Some(lock) = tuning.active_lock {
                self.active_spring.snap(lock);
            } else {
                self.active_spring.set_target_with_motion(0.0, true);
            }
        } else {
            self.flick = AutoFlickSequence {
                active: true,
                elapsed_s: 0.0,
                from_pos: from,
                to_pos: to,
                released: false,
            };
            if tuning.active_lock.is_none() {
                self.active_spring.set_target(1.0);
            }
            // Pre-press micro-retraction mimicking physical finger down.
            let pre = from + (to - from) * 0.06;
            self.pos_spring.set_target(pre);
        }
        self.push_sample();
    }

    /// Starts a live manual step/target change and arms peak overshoot / settling telemetry.
    pub fn set_position_target(
        &mut self,
        target: f32,
        tuning: &PhysicsTuning,
        reduce_motion: bool,
    ) {
        self.pos_spring
            .set_tuning(tuning.settle_response_s, tuning.settle_damping);
        self.step_start_s = self.clock_s;
        self.step_origin = self.pos_spring.value;
        self.step_target = target;
        self.step_peak_overshoot = 0.0;
        self.step_measuring = (target - self.pos_spring.value).abs() > 0.01;
        self.pos_spring.set_target_with_motion(target, reduce_motion);
    }

    /// Drives an immediate click-toggle spring transition with a subtle momentum kick and
    /// transient `active_spring -> 1.0` lens bloom when `active_lock` is `None`.
    pub fn trigger_click_transit(
        &mut self,
        target: f32,
        tuning: &PhysicsTuning,
        reduce_motion: bool,
    ) {
        self.flick.active = false;
        self.pos_spring
            .set_tuning(tuning.settle_response_s, tuning.settle_damping);
        self.active_spring
            .set_tuning(tuning.press_response_s, tuning.press_damping);
        let from = self.pos_spring.value;
        self.step_start_s = self.clock_s;
        self.step_origin = from;
        self.step_target = target;
        self.step_peak_overshoot = 0.0;
        self.peak_overshoot_pct = 0.0;
        self.settling_time_ms = 0.0;
        self.step_measuring = (target - from).abs() > 0.01;
        if !reduce_motion && (target - from).abs() > 0.01 {
            let dir = (target - from).signum();
            self.pos_spring.set_velocity(dir * 1.4);
        }
        self.pos_spring.set_target_with_motion(target, reduce_motion);
        if tuning.active_lock.is_none() && !reduce_motion {
            self.active_spring.set_target(1.0);
        } else if let Some(lock) = tuning.active_lock {
            self.active_spring.set_target_with_motion(lock, reduce_motion);
        }
        self.push_sample();
    }

    /// Returns `true` when zero animation or synthetic gesture frames remain (Dimension A3: `0 fps`).
    #[inline]
    pub fn is_idle_settled(&self) -> bool {
        !self.flick.active && self.pos_spring.is_settled() && self.active_spring.is_settled()
    }

    /// Advances springs & oscilloscope by `dt_secs`. Returns `true` ONLY when visual state changed.
    pub fn step(&mut self, dt_secs: f32, tuning: &PhysicsTuning, reduce_motion: bool) -> bool {
        self.pos_spring
            .set_tuning(tuning.settle_response_s, tuning.settle_damping);
        self.active_spring
            .set_tuning(tuning.press_response_s, tuning.press_damping);

        if let Some(locked) = tuning.active_lock
            && (self.active_spring.value - locked).abs() >= SPRING_SETTLE_POS_EPS
        {
            self.active_spring.set_target_with_motion(locked, reduce_motion);
        }

        if self.is_idle_settled() {
            return false;
        }

        let dt = dt_secs.clamp(0.0, 0.05);
        let eff_dt = dt * tuning.time_scale.clamp(0.0, 4.0);
        if eff_dt <= 0.0 {
            return false;
        }

        if self.flick.active {
            self.flick.elapsed_s += eff_dt;
            if !self.flick.released && self.flick.elapsed_s >= 0.055 {
                // Flick release handoff with realistic swipe impulse.
                let dir = (self.flick.to_pos - self.flick.from_pos).signum();
                self.pos_spring.set_velocity(dir * 2.2);
                self.pos_spring
                    .set_target_with_motion(self.flick.to_pos, reduce_motion);
                if tuning.active_lock.is_none() {
                    self.active_spring.set_target_with_motion(0.0, reduce_motion);
                }
                self.step_start_s = self.clock_s;
                self.flick.released = true;
            }
            if self.flick.released && self.pos_spring.is_settled() && self.active_spring.is_settled() {
                self.flick.active = false;
            }
        }

        self.pos_spring
            .step_scaled(dt, tuning.time_scale, reduce_motion);
        self.active_spring
            .step_scaled(dt, tuning.time_scale, reduce_motion);
        self.clock_s += eff_dt;

        if self.step_measuring {
            let span = (self.step_target - self.step_origin).abs().max(1e-4);
            let dir = (self.step_target - self.step_origin).signum();
            let over = ((self.pos_spring.value - self.step_target) * dir).max(0.0) / span;
            if over > self.step_peak_overshoot {
                self.step_peak_overshoot = over;
                self.peak_overshoot_pct = over * 100.0;
            }
            let elapsed_ms = ((self.clock_s - self.step_start_s).max(0.0)) * 1000.0;
            self.settling_time_ms = elapsed_ms;
            if self.pos_spring.is_settled() {
                self.step_measuring = false;
            }
        }

        self.sample_accum_s += eff_dt;
        let sample_dt = 1.0 / OSCILLOSCOPE_HZ;
        while self.sample_accum_s >= sample_dt {
            self.sample_accum_s -= sample_dt;
            self.push_sample();
        }
        if self.is_idle_settled() {
            self.push_sample();
        }
        true
    }

    /// Resets rolling telemetry for custom 120Hz specimen waveforms (e.g. `Free Lens` jelly strain).
    pub fn reset_for_custom_telemetry(&mut self, v_pos: f32, v_active: f32, v_target: f32) {
        self.flick.active = false;
        self.step_measuring = false;
        self.peak_overshoot_pct = 0.0;
        self.settling_time_ms = 0.0;
        self.samples.clear();
        for i in (1..=4).rev() {
            self.samples.push_back(OscilloscopeSample {
                time_s: self.clock_s - (i as f32) / OSCILLOSCOPE_HZ,
                pos: v_pos,
                active: v_active,
                target: v_target,
            });
        }
        self.samples.push_back(OscilloscopeSample {
            time_s: self.clock_s,
            pos: v_pos,
            active: v_active,
            target: v_target,
        });
    }

    /// Appends custom 3-trace 120Hz samples (e.g. `FreeLens` `[stretchX, press, stretchY]`).
    #[allow(clippy::too_many_arguments)]
    pub fn record_custom_sample(
        &mut self,
        dt_secs: f32,
        time_scale: f32,
        v_pos: f32,
        v_active: f32,
        v_target: f32,
        peak_over_pct: f32,
        settled_now: bool,
    ) {
        let dt = dt_secs.clamp(0.0, 0.05) * time_scale.clamp(0.0, 4.0);
        if dt <= 0.0 {
            return;
        }
        self.clock_s += dt;
        self.sample_accum_s += dt;
        if peak_over_pct > self.peak_overshoot_pct {
            self.peak_overshoot_pct = peak_over_pct;
        }
        self.settling_time_ms += dt * 1000.0;

        let sample_dt = 1.0 / OSCILLOSCOPE_HZ;
        let mut pushed = false;
        while self.sample_accum_s >= sample_dt {
            self.sample_accum_s -= sample_dt;
            if self.samples.len() >= OSCILLOSCOPE_CAPACITY {
                self.samples.pop_front();
            }
            self.samples.push_back(OscilloscopeSample {
                time_s: self.clock_s,
                pos: v_pos,
                active: v_active,
                target: v_target,
            });
            pushed = true;
        }
        if settled_now && !pushed {
            if self.samples.len() >= OSCILLOSCOPE_CAPACITY {
                self.samples.pop_front();
            }
            self.samples.push_back(OscilloscopeSample {
                time_s: self.clock_s,
                pos: v_pos,
                active: v_active,
                target: v_target,
            });
        }
    }

    fn push_sample(&mut self) {
        if self.samples.len() >= OSCILLOSCOPE_CAPACITY {
            self.samples.pop_front();
        }
        self.samples.push_back(OscilloscopeSample {
            time_s: self.clock_s,
            pos: self.pos_spring.value,
            active: self.active_spring.value,
            target: self.pos_spring.target,
        });
    }
}

/// 3-stage diagonal toss choreography triggered by `[ ▶ Auto Flick ]` in `Free Lens` mode:
/// 1. Brief press anticipation (`0..0.06s`)
/// 2. Diagonal swipe toward `(292, 276)` anchor orb entering the `smin_quad` liquid bridge (`0.06..0.30s`)
/// 3. Breakaway release & snap-back to origin with under-damped jelly wobble (`0.30s..settle`)
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AutoJellyTossSequence {
    pub active: bool,
    pub elapsed_s: f32,
    pub phase: u8,
}

/// Authentic 2D elastic jelly droplet physics controller for `Free Lens`:
/// - Spring-damped 2D pointer follow (`pos_x`, `pos_y`) with asymptotic stage-wall rubber-band
/// - 3-DOF area-preserving log-strain jelly wobble (`deform_x`, `deform_y`, `shear`)
/// - Transient finger press volume swell & release bounce (`press_scale`)
/// - Velocity-coupled clear-coat glare tilt (`tilt_rad`)
/// - Wall-squish & `smin_quad` liquid-bridge snap breakaway impulses
/// - Strict `0 fps` idle settle (`is_idle_settled()`) & `Reduce Motion` zero-wobble compliance.
#[derive(Clone, Debug)]
pub struct FreeLensJelly2D {
    pub pos_x: OpticalSpring1D,
    pub pos_y: OpticalSpring1D,
    pub deform_x: OpticalSpring1D,
    pub deform_y: OpticalSpring1D,
    pub shear: OpticalSpring1D,
    pub press_scale: OpticalSpring1D,
    pub tilt_rad: OpticalSpring1D,
    pub dragging: bool,
    drag_start_offset: [f32; 2],
    was_merged: bool,
    pub toss: AutoJellyTossSequence,
}

impl Default for FreeLensJelly2D {
    fn default() -> Self {
        Self::new()
    }
}

impl FreeLensJelly2D {
    /// Creates a completely settled centered droplet at rest (`[0, 0]`, `scale = 1.0`).
    pub fn new() -> Self {
        Self {
            pos_x: OpticalSpring1D::snappy(0.0),
            pos_y: OpticalSpring1D::snappy(0.0),
            deform_x: OpticalSpring1D::new(0.0, 0.28, 0.36),
            deform_y: OpticalSpring1D::new(0.0, 0.28, 0.36),
            shear: OpticalSpring1D::new(0.0, 0.28, 0.36),
            press_scale: OpticalSpring1D::new(1.0, 0.16, 0.58),
            tilt_rad: OpticalSpring1D::new(0.0, 0.18, 0.72),
            dragging: false,
            drag_start_offset: [0.0, 0.0],
            was_merged: false,
            toss: AutoJellyTossSequence::default(),
        }
    }

    /// Snaps all 7 DOFs back to settled origin immediately.
    pub fn reset(&mut self) {
        self.pos_x.snap(0.0);
        self.pos_y.snap(0.0);
        self.deform_x.snap(0.0);
        self.deform_y.snap(0.0);
        self.shear.snap(0.0);
        self.press_scale.snap(1.0);
        self.tilt_rad.snap(0.0);
        self.dragging = false;
        self.drag_start_offset = [0.0, 0.0];
        self.was_merged = false;
        self.toss = AutoJellyTossSequence::default();
    }

    /// Current stage-centered `[dx, dy]` offset in DIPs.
    #[inline]
    pub const fn offset_dip(&self) -> [f32; 2] {
        [self.pos_x.value, self.pos_y.value]
    }

    /// Returns `true` when zero motion or gesture remains (Dimension A3: `0 fps` idle).
    #[inline]
    pub fn is_idle_settled(&self) -> bool {
        !self.toss.active
            && !self.dragging
            && self.pos_x.is_settled()
            && self.pos_y.is_settled()
            && self.deform_x.is_settled()
            && self.deform_y.is_settled()
            && self.shear.is_settled()
            && self.press_scale.is_settled()
            && self.tilt_rad.is_settled()
    }

    /// Begins interactive pointer capture on `Free Lens`, triggering subtle volume compression.
    pub fn pointer_down(&mut self, tuning: &PhysicsTuning, reduce_motion: bool) {
        self.toss = AutoJellyTossSequence::default();
        self.dragging = true;
        self.drag_start_offset = self.offset_dip();
        self.pos_x.set_target_with_motion(self.drag_start_offset[0], reduce_motion);
        self.pos_y.set_target_with_motion(self.drag_start_offset[1], reduce_motion);

        if reduce_motion {
            self.press_scale.snap(1.0);
            self.deform_x.snap(0.0);
            self.deform_y.snap(0.0);
            self.shear.snap(0.0);
            self.tilt_rad.snap(0.0);
        } else {
            self.press_scale
                .set_tuning(tuning.press_response_s, (tuning.jelly_damping + 0.12).clamp(0.32, 1.0));
            self.press_scale.set_target(1.07);
            self.deform_x.set_velocity(0.75);
            self.deform_y.set_velocity(-0.75);
        }
    }

    /// Updates continuous 2D spring target with asymptotic stage-border rubber-banding and wall squish.
    pub fn set_drag_target(
        &mut self,
        dx_dip: f32,
        dy_dip: f32,
        tuning: &PhysicsTuning,
        reduce_motion: bool,
    ) {
        let rx = self.drag_start_offset[0] + dx_dip;
        let ry = self.drag_start_offset[1] + dy_dip;
        let (tx, ty) = if reduce_motion {
            (
                rx.clamp(-FREE_LENS_ROAM_LIMIT_DIP, FREE_LENS_ROAM_LIMIT_DIP),
                ry.clamp(-FREE_LENS_ROAM_LIMIT_DIP, FREE_LENS_ROAM_LIMIT_DIP),
            )
        } else {
            (
                rubber_band_asymptotic(
                    rx,
                    -FREE_LENS_ROAM_LIMIT_DIP,
                    FREE_LENS_ROAM_LIMIT_DIP,
                    18.0,
                    tuning.rubber_coeff,
                ),
                rubber_band_asymptotic(
                    ry,
                    -FREE_LENS_ROAM_LIMIT_DIP,
                    FREE_LENS_ROAM_LIMIT_DIP,
                    18.0,
                    tuning.rubber_coeff,
                ),
            )
        };
        self.pos_x.set_target_with_motion(tx, reduce_motion);
        self.pos_y.set_target_with_motion(ty, reduce_motion);

        if !reduce_motion {
            if rx.abs() > FREE_LENS_ROAM_LIMIT_DIP {
                self.deform_x.set_target(-0.14);
                self.deform_y.set_target(0.14);
            } else if ry.abs() > FREE_LENS_ROAM_LIMIT_DIP {
                self.deform_x.set_target(0.14);
                self.deform_y.set_target(-0.14);
            }
        }
    }

    /// Releases pointer capture, clamping rubber-band overscroll cleanly inside stage walls and
    /// injecting under-damped deceleration jelly rebound.
    pub fn pointer_up(&mut self, cancelled: bool, tuning: &PhysicsTuning, reduce_motion: bool) {
        self.dragging = false;
        let (final_x, final_y) = if cancelled {
            (self.drag_start_offset[0], self.drag_start_offset[1])
        } else {
            (
                self.pos_x
                    .target
                    .clamp(-FREE_LENS_ROAM_LIMIT_DIP, FREE_LENS_ROAM_LIMIT_DIP),
                self.pos_y
                    .target
                    .clamp(-FREE_LENS_ROAM_LIMIT_DIP, FREE_LENS_ROAM_LIMIT_DIP),
            )
        };
        self.pos_x.set_target_with_motion(final_x, reduce_motion);
        self.pos_y.set_target_with_motion(final_y, reduce_motion);

        if reduce_motion {
            self.press_scale.set_target_with_motion(1.0, true);
            self.deform_x.set_target_with_motion(0.0, true);
            self.deform_y.set_target_with_motion(0.0, true);
            self.shear.set_target_with_motion(0.0, true);
            self.tilt_rad.set_target_with_motion(0.0, true);
        } else {
            self.press_scale.set_target(1.0);
            self.press_scale.set_velocity(-0.65);
            let gain = 0.0045 * (1.0 + tuning.velocity_stretch * 3.0);
            self.deform_x
                .set_velocity((-self.pos_x.velocity * gain).clamp(-2.6, 2.6));
            self.deform_y
                .set_velocity((-self.pos_y.velocity * gain).clamp(-2.6, 2.6));
            let shear_sign = (self.pos_x.velocity * self.pos_y.velocity).signum();
            self.shear.set_velocity(-shear_sign * 0.40);
        }
    }

    /// Launches the droplet autonomously to a clicked stage-centered offset `(target_x_dip, target_y_dip)`
    /// with responsive spring velocity & directional jelly deformation (no dragging required).
    pub fn click_leap_to(
        &mut self,
        target_x_dip: f32,
        target_y_dip: f32,
        tuning: &PhysicsTuning,
        reduce_motion: bool,
    ) {
        self.toss = AutoJellyTossSequence::default();
        self.dragging = false;
        let tx = if target_x_dip.is_finite() {
            target_x_dip.clamp(-FREE_LENS_ROAM_LIMIT_DIP, FREE_LENS_ROAM_LIMIT_DIP)
        } else {
            0.0
        };
        let ty = if target_y_dip.is_finite() {
            target_y_dip.clamp(-FREE_LENS_ROAM_LIMIT_DIP, FREE_LENS_ROAM_LIMIT_DIP)
        } else {
            0.0
        };
        let dx = tx - self.pos_x.value;
        let dy = ty - self.pos_y.value;
        self.pos_x
            .set_tuning(tuning.settle_response_s, tuning.settle_damping);
        self.pos_y
            .set_tuning(tuning.settle_response_s, tuning.settle_damping);
        self.pos_x.set_target_with_motion(tx, reduce_motion);
        self.pos_y.set_target_with_motion(ty, reduce_motion);

        if reduce_motion {
            self.press_scale.set_target_with_motion(1.0, true);
            self.deform_x.set_target_with_motion(0.0, true);
            self.deform_y.set_target_with_motion(0.0, true);
            self.shear.set_target_with_motion(0.0, true);
            self.tilt_rad.set_target_with_motion(0.0, true);
        } else {
            let vx = (dx * 3.2).clamp(-380.0, 380.0);
            let vy = (dy * 3.2).clamp(-380.0, 380.0);
            self.pos_x.set_velocity(vx);
            self.pos_y.set_velocity(vy);
            self.press_scale.set_target(1.0);
            self.press_scale.set_velocity(0.85);
            let strain_kick = ((vx.abs() - vy.abs()) * 0.008).clamp(-1.8, 1.8);
            self.deform_x.set_velocity(strain_kick);
            self.deform_y.set_velocity(-strain_kick);
            self.shear
                .set_velocity(((vx * vy).signum() * 1.15).clamp(-1.6, 1.6));
        }
    }

    /// Releases pointer capture with inertial toss velocity `(vx_dip_s, vy_dip_s)` projecting a
    /// brief damped glide + wall-squish impact & under-damped jelly oscillation.
    pub fn pointer_up_with_velocity(
        &mut self,
        cancelled: bool,
        vx_dip_s: f32,
        vy_dip_s: f32,
        tuning: &PhysicsTuning,
        reduce_motion: bool,
    ) {
        if cancelled || reduce_motion {
            self.pointer_up(cancelled, tuning, reduce_motion);
            return;
        }
        self.dragging = false;
        let vx = if vx_dip_s.is_finite() {
            vx_dip_s.clamp(-520.0, 520.0) * 0.65
        } else {
            0.0
        };
        let vy = if vy_dip_s.is_finite() {
            vy_dip_s.clamp(-520.0, 520.0) * 0.65
        } else {
            0.0
        };
        let proj_x = self.pos_x.value + vx * 0.14;
        let proj_y = self.pos_y.value + vy * 0.14;
        let final_x = proj_x.clamp(-FREE_LENS_ROAM_LIMIT_DIP, FREE_LENS_ROAM_LIMIT_DIP);
        let final_y = proj_y.clamp(-FREE_LENS_ROAM_LIMIT_DIP, FREE_LENS_ROAM_LIMIT_DIP);

        self.pos_x
            .set_tuning(tuning.settle_response_s, tuning.settle_damping);
        self.pos_y
            .set_tuning(tuning.settle_response_s, tuning.settle_damping);
        self.pos_x.set_target_with_motion(final_x, false);
        self.pos_y.set_target_with_motion(final_y, false);
        self.pos_x.set_velocity(vx);
        self.pos_y.set_velocity(vy);

        self.press_scale.set_target(1.0);
        self.press_scale.set_velocity(-0.65);

        let hit_wall_x = proj_x.abs() > FREE_LENS_ROAM_LIMIT_DIP;
        let hit_wall_y = proj_y.abs() > FREE_LENS_ROAM_LIMIT_DIP;
        if hit_wall_x || hit_wall_y {
            let sq = if hit_wall_x { -1.65 } else { 1.65 };
            self.deform_x.set_velocity(sq);
            self.deform_y.set_velocity(-sq);
        } else {
            let gain = 0.0045 * (1.0 + tuning.velocity_stretch * 3.0);
            self.deform_x.set_velocity((-vx * gain).clamp(-2.6, 2.6));
            self.deform_y.set_velocity((-vy * gain).clamp(-2.6, 2.6));
        }
        let shear_sign = (vx * vy).signum();
        self.shear.set_velocity(-shear_sign * 0.55);
    }

    /// Triggers `[ ▶ Auto Flick ]` diagonal toss into the anchor droplet merge bridge + elastic snap-back.
    pub fn trigger_auto_toss(&mut self, tuning: &PhysicsTuning, reduce_motion: bool) {
        self.dragging = false;
        self.was_merged = false;
        if reduce_motion {
            self.toss = AutoJellyTossSequence::default();
            self.deform_x.snap(0.0);
            self.deform_y.snap(0.0);
            self.shear.snap(0.0);
            self.press_scale.snap(1.0);
            self.tilt_rad.snap(0.0);
            // Brief non-overshooting translation that settles in <= 80ms (`REDUCE_MOTION_SNAP_SECS`).
            self.pos_x.snap(-12.0);
            self.pos_y.snap(-10.0);
            self.pos_x.set_target_with_motion(0.0, true);
            self.pos_y.set_target_with_motion(0.0, true);
            return;
        }

        self.reset();
        self.press_scale
            .set_tuning(tuning.press_response_s, (tuning.jelly_damping + 0.12).clamp(0.32, 1.0));
        self.deform_x.set_tuning(0.28, tuning.jelly_damping);
        self.deform_y.set_tuning(0.28, tuning.jelly_damping);
        self.shear.set_tuning(0.28, tuning.jelly_damping);

        self.toss = AutoJellyTossSequence {
            active: true,
            elapsed_s: 0.0,
            phase: 0,
        };
        // Phase 0: quick finger anticipation pull back & press volume swell.
        self.press_scale.set_target(1.08);
        self.pos_x.set_target(-10.0);
        self.pos_y.set_target(-8.0);
        self.deform_x.set_velocity(-0.95);
        self.deform_y.set_velocity(0.95);
    }

    /// Steps all 7 elastic jelly DOFs + optional synthetic toss choreography. Returns `true` ONLY
    /// while motion is ongoing (`false` when settled -> 0 fps idle GPU work).
    pub fn step(&mut self, dt_secs: f32, tuning: &PhysicsTuning, reduce_motion: bool) -> bool {
        if self.dragging {
            let follow_t = (tuning.press_response_s * 0.90).clamp(0.07, 0.28);
            self.pos_x.set_tuning(follow_t, 0.78);
            self.pos_y.set_tuning(follow_t, 0.78);
        } else {
            self.pos_x
                .set_tuning(tuning.settle_response_s, tuning.settle_damping);
            self.pos_y
                .set_tuning(tuning.settle_response_s, tuning.settle_damping);
        }
        let jd = tuning.jelly_damping.clamp(0.22, 1.00);
        self.deform_x.set_tuning(0.28, jd);
        self.deform_y.set_tuning(0.28, jd);
        self.shear.set_tuning(0.28, jd);
        self.press_scale
            .set_tuning(tuning.press_response_s, (jd + 0.12).clamp(0.32, 1.00));
        self.tilt_rad.set_tuning(0.18, 0.72);

        if self.is_idle_settled() {
            return false;
        }

        let dt = dt_secs.clamp(0.0, 0.05);
        let eff_dt = dt * tuning.time_scale.clamp(0.0, 4.0);
        if eff_dt <= 0.0 {
            return false;
        }

        if self.toss.active && !reduce_motion {
            self.toss.elapsed_s += eff_dt;
            if self.toss.phase == 0 && self.toss.elapsed_s >= 0.06 {
                self.toss.phase = 1;
                // Swipe diagonally into anchor droplet `(292, 276)` (`dx=+42, dy=+36` puts lens
                // right cap at `222+60=282` facing orb at `292` -> vivid liquid neck!).
                self.pos_x.set_target(42.0);
                self.pos_y.set_target(36.0);
                self.pos_x.set_velocity(245.0);
                self.pos_y.set_velocity(210.0);
                self.deform_x.set_velocity(1.9);
                self.deform_y.set_velocity(-1.5);
                self.shear.set_velocity(1.7);
            } else if self.toss.phase == 1 && self.toss.elapsed_s >= 0.30 {
                self.toss.phase = 2;
                // Snap back to rest with release deceleration wobble & shear oscillation.
                self.press_scale.set_target(1.0);
                self.press_scale.set_velocity(-1.35);
                self.pos_x.set_target(0.0);
                self.pos_y.set_target(0.0);
                self.pos_x.set_velocity(-310.0);
                self.pos_y.set_velocity(-260.0);
                self.deform_x.set_velocity(-3.4);
                self.deform_y.set_velocity(3.4);
                self.shear.set_velocity(-2.6);
            }
        }

        if reduce_motion {
            self.deform_x.set_target_with_motion(0.0, true);
            self.deform_y.set_target_with_motion(0.0, true);
            self.shear.set_target_with_motion(0.0, true);
            self.press_scale.set_target_with_motion(1.0, true);
            self.tilt_rad.set_target_with_motion(0.0, true);
        } else {
            let vx = self.pos_x.velocity;
            let vy = self.pos_y.velocity;
            let speed = vx.hypot(vy);
            let v_gain = (0.00055 * (1.0 + tuning.velocity_stretch * 5.0)).clamp(0.0002, 0.0022);
            let strain_x = ((vx.abs() - vy.abs()) * v_gain).clamp(-0.26, 0.26);
            let strain_y = -strain_x;
            let target_shear = if speed > 15.0 {
                ((vx * vy) / (speed * speed + 2500.0) * (speed * v_gain * 1.45)).clamp(-0.28, 0.28)
            } else {
                0.0
            };
            let target_tilt = (vx * 0.0009 - vy * 0.0006).clamp(-0.32, 0.32);

            // Breakaway surface-tension snap impulse when separating from the anchor orb bridge.
            let lens_cap_x = 180.0 + self.pos_x.value + 30.0;
            let lens_y = 180.0 + self.pos_y.value;
            let dist = (lens_cap_x - FREE_LENS_ANCHOR_ORB_CENTER_DIP[0])
                .hypot(lens_y - FREE_LENS_ANCHOR_ORB_CENTER_DIP[1]);
            let merged_now = tuning.liquid_merge_px > 4.0
                && dist < 44.0 + FREE_LENS_ANCHOR_ORB_RADIUS_DIP + tuning.liquid_merge_px * 0.75;
            if self.was_merged && !merged_now {
                self.deform_x.set_velocity(self.deform_x.velocity - 0.9);
                self.deform_y.set_velocity(self.deform_y.velocity + 0.9);
            }
            self.was_merged = merged_now;

            self.deform_x.set_target(strain_x);
            self.deform_y.set_target(strain_y);
            self.shear.set_target(target_shear);
            self.tilt_rad.set_target(target_tilt);
        }

        self.pos_x
            .step_scaled(dt, tuning.time_scale, reduce_motion);
        self.pos_y
            .step_scaled(dt, tuning.time_scale, reduce_motion);
        self.deform_x
            .step_scaled(dt, tuning.time_scale, reduce_motion);
        self.deform_y
            .step_scaled(dt, tuning.time_scale, reduce_motion);
        self.shear
            .step_scaled(dt, tuning.time_scale, reduce_motion);
        self.press_scale
            .step_scaled(dt, tuning.time_scale, reduce_motion);
        self.tilt_rad
            .step_scaled(dt, tuning.time_scale, reduce_motion);

        if self.toss.active
            && (self.toss.phase >= 2 || reduce_motion)
            && self.pos_x.is_settled()
            && self.pos_y.is_settled()
            && self.deform_x.is_settled()
            && self.deform_y.is_settled()
            && self.shear.is_settled()
            && self.press_scale.is_settled()
        {
            self.toss.active = false;
        }
        true
    }

    /// Packs current area-preserving `[sx, sy, shear, glare_tilt_rad]` for WGSL / GPU upload.
    #[inline]
    pub fn deform_uniform(&self, reduce_motion: bool) -> [f32; 4] {
        if reduce_motion {
            return [1.0, 1.0, 0.0, 0.0];
        }
        let (sx, sy) = area_preserving_jelly_scales(
            self.deform_x.value,
            self.deform_y.value,
            self.press_scale.value,
        );
        [
            sx,
            sy,
            self.shear.value.clamp(-0.32, 0.32),
            self.tilt_rad.value.clamp(-0.35, 0.35),
        ]
    }

    /// Returns the companion anchor orb `[cx_dip, cy_dip, radius_dip, merge_k_dip]` when enabled.
    #[inline]
    pub fn anchor_orb_dip(&self, tuning: &PhysicsTuning) -> Option<[f32; 4]> {
        if tuning.liquid_merge_px > 0.5 {
            Some([
                FREE_LENS_ANCHOR_ORB_CENTER_DIP[0],
                FREE_LENS_ANCHOR_ORB_CENTER_DIP[1],
                FREE_LENS_ANCHOR_ORB_RADIUS_DIP,
                tuning.liquid_merge_px.clamp(0.0, 48.0),
            ])
        } else {
            None
        }
    }
}

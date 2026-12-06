use std::collections::VecDeque;

use super::super::spec::PhysicsTuning;
use super::spring::{OpticalSpring1D, SPRING_SETTLE_POS_EPS};

/// Oscilloscope sample rate (`120Hz`) and rolling window (`2.5s` -> `300` samples).
pub const OSCILLOSCOPE_HZ: f32 = 120.0;
pub const OSCILLOSCOPE_WINDOW_SECS: f32 = 2.5;
pub const OSCILLOSCOPE_CAPACITY: usize = 300;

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

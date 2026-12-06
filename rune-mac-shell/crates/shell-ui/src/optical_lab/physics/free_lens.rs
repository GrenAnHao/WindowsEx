use macos_kit::area_preserving_jelly_scales;

use super::super::spec::PhysicsTuning;
use super::spring::{OpticalSpring1D, rubber_band_asymptotic};

/// Fixed stage-local anchor droplet center `[x, y]` in DIPs for `Free Lens` liquid-bridge merge.
pub const FREE_LENS_ANCHOR_ORB_CENTER_DIP: [f32; 2] = [292.0, 276.0];
/// Radius (in DIPs) of the companion anchor droplet orb on the `Free Lens` stage.
pub const FREE_LENS_ANCHOR_ORB_RADIUS_DIP: f32 = 26.0;
/// Symmetric horizontal/vertical roam clamp (relative to stage center) inside which `Free Lens`
/// rubber-bands smoothly against stage borders.
pub const FREE_LENS_ROAM_LIMIT_DIP: f32 = 92.0;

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
        self.pos_x
            .set_target_with_motion(self.drag_start_offset[0], reduce_motion);
        self.pos_y
            .set_target_with_motion(self.drag_start_offset[1], reduce_motion);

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

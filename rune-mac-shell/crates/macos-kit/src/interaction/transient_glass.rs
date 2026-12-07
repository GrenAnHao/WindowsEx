use super::spring::Spring1D;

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

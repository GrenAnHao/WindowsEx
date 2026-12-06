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

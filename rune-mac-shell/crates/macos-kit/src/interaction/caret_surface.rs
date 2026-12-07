use super::spring::Spring1D;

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

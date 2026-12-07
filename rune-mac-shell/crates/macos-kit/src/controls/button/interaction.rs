//! Button interaction & keyboard-pulse state machine (`interactions.md` §2.1).

use crate::interaction::{PointerEndOutcome, PointerPhase, PointerSession, Spring1D};
use crate::theme::ControlState;

/// Armed-inside button press shrink factor (`interactions.md` §2.1: `0.97` inside, `1.0` outside).
pub const BUTTON_ARMED_PRESS_SCALE: f32 = 0.97;

/// Visual press-rebound pulse duration in milliseconds when `Return` or `Escape` activates a button
/// (`interactions.md` §2.1: `90ms`).
pub const BUTTON_KEY_PULSE_MS: u32 = 90;

/// Critically damped press engagement response (`0.10s`, `ζ = 1.00`, zero bounce).
const BUTTON_PRESS_ENGAGE_RESPONSE_S: f32 = 0.10;
/// Critically damped release response (`0.14s`, `ζ = 1.00`, zero bounce): crosses `< 0.003`
/// Snap-and-Freeze lock in `~178ms` (`<= 180ms <= 200ms`) from full saturation.
const BUTTON_PRESS_RELEASE_RESPONSE_S: f32 = 0.14;

/// Button interaction & keyboard-pulse state machine (`interactions.md` §2.1).
///
/// Tracks `PointerSession` hit-zone enter/leave (`ArmedInside` `0.97` shrink vs `ArmedOutside`
/// `1.0` escape), critically damped (`ζ = 1.00`, zero bounce) unit-progress `press_progress` and
/// `hover_progress` springs with Snap-and-Freeze deadzone locking (`<= 180ms <= 200ms`), local
/// pointer UV for Fresnel edge highlights on Glass/Prominent buttons, and `90ms` visual
/// press-rebound feedback for `Return` (default button) / `Escape` (cancel button).
#[derive(Clone, Debug)]
pub struct MacButtonInteractionState {
    pointer: PointerSession,
    press_progress: Spring1D,
    hover_progress: Spring1D,
    hovered: bool,
    local_pointer_uv: [f32; 2],
    key_pulse_remaining_secs: f32,
}

impl Default for MacButtonInteractionState {
    fn default() -> Self {
        Self::new()
    }
}

impl MacButtonInteractionState {
    /// Creates an idle button interaction controller settled at `press_progress = 0.0` (`scale = 1.0`).
    #[inline]
    pub fn new() -> Self {
        Self {
            pointer: PointerSession::new(),
            press_progress: Spring1D::critically_damped(0.0, BUTTON_PRESS_ENGAGE_RESPONSE_S),
            hover_progress: Spring1D::critically_damped(0.0, BUTTON_PRESS_ENGAGE_RESPONSE_S),
            hovered: false,
            local_pointer_uv: [0.5, 0.5],
            key_pulse_remaining_secs: 0.0,
        }
    }

    #[inline]
    fn engage_press(&mut self, reduce_motion: bool) {
        self.press_progress
            .set_apple_params(BUTTON_PRESS_ENGAGE_RESPONSE_S, 1.0);
        self.press_progress
            .set_target_with_motion(1.0, reduce_motion);
    }

    #[inline]
    fn release_press(&mut self, reduce_motion: bool) {
        self.press_progress
            .set_apple_params(BUTTON_PRESS_RELEASE_RESPONSE_S, 1.0);
        // Clamp upward velocity to <= 0.0 on release so `press_progress` is strictly monotonically
        // non-increasing (`p[i+1] <= p[i]`) for ALL hold durations, including 1-frame taps.
        if self.press_progress.velocity > 0.0 {
            self.press_progress.velocity = 0.0;
        }
        self.press_progress
            .set_target_with_motion(0.0, reduce_motion);
    }

    /// Current pointer capture phase (`Idle`, `ArmedInside`, or `ArmedOutside`).
    #[inline]
    pub const fn pointer_phase(&self) -> PointerPhase {
        self.pointer.phase()
    }

    /// Last normalized local pointer coordinate `[u, v]` in `[0.0, 1.0]^2` for Fresnel highlights.
    #[inline]
    pub const fn local_pointer_uv(&self) -> [f32; 2] {
        self.local_pointer_uv
    }

    /// Updates local pointer tracking UV (`[0.0..=1.0, 0.0..=1.0]`) on hover or drag.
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

    /// Normalized critically damped press progress strictly in `[0.0, 1.0]` (zero overshoot).
    #[inline]
    pub fn press_progress(&self) -> f32 {
        self.press_progress.value().clamp(0.0, 1.0)
    }

    /// Normalized critically damped hover progress strictly in `[0.0, 1.0]` (zero overshoot).
    #[inline]
    pub fn hover_progress(&self) -> f32 {
        self.hover_progress.value().clamp(0.0, 1.0)
    }

    /// Updates hover state with critically damped engagement (`0.10s`) / release (`0.14s`).
    pub fn set_hovered(&mut self, hovered: bool, reduce_motion: bool) {
        self.hovered = hovered;
        let response = if hovered {
            BUTTON_PRESS_ENGAGE_RESPONSE_S
        } else {
            BUTTON_PRESS_RELEASE_RESPONSE_S
        };
        self.hover_progress.set_apple_params(response, 1.0);
        if !hovered && self.hover_progress.velocity > 0.0 {
            self.hover_progress.velocity = 0.0;
        }
        self.hover_progress
            .set_target_with_motion(if hovered { 1.0 } else { 0.0 }, reduce_motion);
    }

    /// Returns `true` when visually depressed (`ArmedInside` or active `Return`/`Escape` pulse).
    #[inline]
    pub fn is_visually_pressed(&self) -> bool {
        self.pointer.is_armed_inside() || self.key_pulse_remaining_secs > 0.0
    }

    /// Current visual press scale (`0.97` when armed inside, `1.0` outside or under `reduce_motion`).
    /// Strictly bounded in `[BUTTON_ARMED_PRESS_SCALE, 1.0]` with zero rebound overshoot.
    #[inline]
    pub fn press_scale(&self, reduce_motion: bool) -> f32 {
        if reduce_motion {
            1.0
        } else {
            1.0 - (1.0 - BUTTON_ARMED_PRESS_SCALE) * self.press_progress()
        }
    }

    /// Returns `true` while any button progress spring or keyboard visual pulse requires ticks.
    #[inline]
    pub fn is_animating(&self) -> bool {
        self.press_progress.is_animating()
            || self.hover_progress.is_animating()
            || self.key_pulse_remaining_secs > 0.0
    }

    /// Starts pointer capture on `MouseDown(Left)` inside the button hit zone.
    pub fn on_pointer_down(&mut self, pos: [f32; 2], reduce_motion: bool) {
        self.pointer.begin(pos);
        self.engage_press(reduce_motion);
    }

    /// Updates armed state on `MouseMove`: shrinks to `0.97` inside, recovers to `1.0` outside.
    pub fn on_pointer_move(
        &mut self,
        pos: [f32; 2],
        inside_hit_zone: bool,
        reduce_motion: bool,
    ) -> PointerPhase {
        let phase = self.pointer.update_button(pos, inside_hit_zone);
        if phase == PointerPhase::ArmedInside {
            self.engage_press(reduce_motion);
        } else {
            self.release_press(reduce_motion);
        }
        phase
    }

    /// Completes pointer capture on `MouseUp`: fires `Clicked` inside, `Cancelled` outside.
    pub fn on_pointer_up(
        &mut self,
        pos: [f32; 2],
        inside_hit_zone: bool,
        reduce_motion: bool,
    ) -> PointerEndOutcome {
        let outcome = self.pointer.end(pos, inside_hit_zone);
        self.release_press(reduce_motion);
        outcome
    }

    /// Aborts capture on `WindowLostFocus` or `Escape`.
    pub fn cancel(&mut self, reduce_motion: bool) -> PointerEndOutcome {
        let outcome = self.pointer.cancel();
        self.release_press(reduce_motion);
        outcome
    }

    /// Plays the `90ms` visual press-rebound pulse triggered by `Return` (default button) or
    /// `Escape` (cancel button). Collapses cleanly under `reduce_motion`.
    pub fn trigger_key_pulse(&mut self, reduce_motion: bool) {
        if reduce_motion {
            self.key_pulse_remaining_secs = 0.0;
            self.press_progress.snap_to(0.0);
        } else {
            self.key_pulse_remaining_secs = BUTTON_KEY_PULSE_MS as f32 / 1000.0;
            self.engage_press(false);
        }
    }

    /// Convenience alias for `Return` key activation on a default button.
    #[inline]
    pub fn trigger_return_pulse(&mut self, reduce_motion: bool) {
        self.trigger_key_pulse(reduce_motion);
    }

    /// Convenience alias for `Escape` key activation on a cancel button.
    #[inline]
    pub fn trigger_escape_pulse(&mut self, reduce_motion: bool) {
        self.trigger_key_pulse(reduce_motion);
    }

    /// Advances the springs and keyboard pulse timer by `dt` seconds with Snap-and-Freeze locking.
    pub fn step(&mut self, dt: f32, reduce_motion: bool) -> f32 {
        if self.key_pulse_remaining_secs > 0.0 && dt.is_finite() && dt > 0.0 {
            self.key_pulse_remaining_secs = (self.key_pulse_remaining_secs - dt).max(0.0);
            if self.key_pulse_remaining_secs <= 0.0 && !self.pointer.is_armed_inside() {
                self.release_press(reduce_motion);
            }
        }
        if reduce_motion {
            let pt = self.press_progress.target().clamp(0.0, 1.0);
            let ht = self.hover_progress.target().clamp(0.0, 1.0);
            self.press_progress.snap_to(pt);
            self.hover_progress.snap_to(ht);
        } else {
            self.press_progress.step_unit_clamped(dt);
            self.hover_progress.step_unit_clamped(dt);
        }
        self.press_scale(reduce_motion)
    }

    /// Maps the current interaction state onto an effective [`ControlState`] for declarative views.
    #[inline]
    pub fn effective_visual_state(&self, base_state: ControlState) -> ControlState {
        if base_state == ControlState::Disabled {
            return ControlState::Disabled;
        }
        if self.is_visually_pressed() {
            ControlState::Pressed
        } else {
            base_state
        }
    }
}

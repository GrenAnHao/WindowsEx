use std::time::Instant;

use crate::interaction::{
    PointerEndOutcome, PointerPhase, PointerSession, RUBBER_BAND_CONTROL_COEFF,
    RUBBER_BAND_CONTROL_LIMIT, Spring1D, SpringPreset, TransientGlassDriver, rubber_band_signed,
};

use super::shared::{
    SWITCH_FLICK_PROJECTION_SECS, SWITCH_PRE_PRESS_INSET, SWITCH_TAP_MAX_DURATION_MS,
    TOGGLE_ARMED_PRESS_SCALE,
};

// ---------------------------------------------------------------------------
// Continuous Switch Interaction Physics (`interactions.md` §1.1)
// ---------------------------------------------------------------------------

/// Evaluated frame snapshot from [`MacSwitchInteraction`] for live rendering and tests.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SwitchFrameSample {
    /// Continuous normalized knob position (may rubber-band slightly outside `[0.0, 1.0]`).
    pub position: f32,
    /// Clamped `[0.0, 1.0]` track color blend progress.
    pub track_blend: f32,
    /// Continuous `MagnifyLens` activation presence (`0.0` rest -> `1.0` full lens).
    pub lens_presence: f32,
    /// Area-preserving horizontal velocity stretch `[1.0..=1.14]`.
    pub scale_x: f32,
    /// Area-preserving vertical companion scale `1 / sqrt(scale_x)`.
    pub scale_y: f32,
    /// Whether any internal spring still requires animation frames.
    pub is_animating: bool,
}

/// Stateful macOS 27 continuous physics controller for [`MacSwitch`] (`interactions.md` §1.1):
/// - `MouseDown`: `active_spring -> 1.0` (`0.15s` `MagnifyLens` swell) + `0.06 / 0.94` pre-press.
/// - `Dragging` (`|dx| > 3px`): continuous relative tracking + `rubber_band(..., 0.09, 0.25)` +
///   area-preserving velocity stretch `scale_x = 1 + clamp(|vx| * 0.00018, 0, 0.14)`.
/// - `MouseUp`: tap (`< 350ms`, no drag, inside) flips `!checked`; drag commits
///   `projected_t = pos + (vx / travel) * 0.12 >= 0.5` with momentum handoff to `0.28s` spring.
#[derive(Clone, Debug)]
pub struct MacSwitchInteraction {
    pub session: PointerSession,
    pub position: Spring1D,
    pub glass: TransientGlassDriver,
    checked: bool,
    start_t: f32,
    travel_px: f32,
}

impl Default for MacSwitchInteraction {
    fn default() -> Self {
        Self::new(false)
    }
}

impl MacSwitchInteraction {
    /// Creates a settled switch interaction controller for initial `checked` state.
    pub fn new(checked: bool) -> Self {
        let t = if checked { 1.0 } else { 0.0 };
        Self {
            session: PointerSession::new(),
            position: Spring1D::from_preset(t, SpringPreset::SNAPPY_CONTROL),
            glass: TransientGlassDriver::switch_lens(),
            checked,
            start_t: t,
            travel_px: 18.0,
        }
    }

    /// Synchronizes external checked state when no pointer gesture is in progress.
    pub fn sync_checked(&mut self, checked: bool, reduce_motion: bool) {
        self.checked = checked;
        if !self.session.is_active() {
            let target = if checked { 1.0 } else { 0.0 };
            self.position.set_target_with_motion(target, reduce_motion);
        }
    }

    /// Begins a pointer press at `(x, y)` with normalized knob `travel_px`.
    #[inline]
    pub fn pointer_down(
        &mut self,
        pos: [f32; 2],
        travel_px: f32,
        checked: bool,
        reduce_motion: bool,
    ) {
        self.pointer_down_at(Instant::now(), pos, travel_px, checked, reduce_motion);
    }

    /// Deterministic timestamped variant of [`Self::pointer_down`].
    pub fn pointer_down_at(
        &mut self,
        now: Instant,
        pos: [f32; 2],
        travel_px: f32,
        checked: bool,
        reduce_motion: bool,
    ) {
        self.checked = checked;
        self.travel_px = travel_px.max(1.0);
        self.start_t = if checked { 1.0 } else { 0.0 };
        self.session.begin_at(now, pos);
        self.glass.set_active(true, reduce_motion);
        let pre_target = if reduce_motion {
            self.start_t
        } else if checked {
            1.0 - SWITCH_PRE_PRESS_INSET
        } else {
            SWITCH_PRE_PRESS_INSET
        };
        self.position.set_target_with_motion(pre_target, reduce_motion);
    }

    /// Updates an active pointer press/drag at `(x, y)` (`inside_hit_zone` controls armed retract).
    #[inline]
    pub fn pointer_move(
        &mut self,
        pos: [f32; 2],
        inside_hit_zone: bool,
        reduce_motion: bool,
    ) -> PointerPhase {
        self.pointer_move_at(Instant::now(), pos, inside_hit_zone, reduce_motion)
    }

    /// Deterministic timestamped variant of [`Self::pointer_move`].
    pub fn pointer_move_at(
        &mut self,
        now: Instant,
        pos: [f32; 2],
        inside_hit_zone: bool,
        reduce_motion: bool,
    ) -> PointerPhase {
        let phase = self.session.update_at(now, pos, inside_hit_zone, true);
        match phase {
            PointerPhase::Dragging => {
                let dx = self.session.delta()[0];
                let raw_t = self.start_t + dx / self.travel_px;
                let damped_t = rubber_band_signed(
                    raw_t,
                    0.0,
                    1.0,
                    RUBBER_BAND_CONTROL_LIMIT,
                    RUBBER_BAND_CONTROL_COEFF,
                );
                let vx = self.session.velocity_px_per_sec()[0];
                self.glass.set_active(true, reduce_motion);
                self.glass.set_drag_velocity(vx, reduce_motion);
                self.position.snap(damped_t);
            }
            PointerPhase::ArmedInside => {
                self.glass.set_active(true, reduce_motion);
                self.glass.set_drag_velocity(0.0, reduce_motion);
                let pre = if reduce_motion {
                    self.start_t
                } else if self.checked {
                    1.0 - SWITCH_PRE_PRESS_INSET
                } else {
                    SWITCH_PRE_PRESS_INSET
                };
                self.position.set_target_with_motion(pre, reduce_motion);
            }
            PointerPhase::ArmedOutside => {
                self.glass.set_active(false, reduce_motion);
                self.glass.set_drag_velocity(0.0, reduce_motion);
                self.position
                    .set_target_with_motion(self.start_t, reduce_motion);
            }
            PointerPhase::Idle => {}
        }
        phase
    }

    /// Finishes the pointer gesture, returning `Some(new_checked)` when the gesture resolves to a
    /// committed state (or `None` when cancelled outside the hit zone).
    #[inline]
    pub fn pointer_up(
        &mut self,
        pos: [f32; 2],
        inside_hit_zone: bool,
        reduce_motion: bool,
    ) -> Option<bool> {
        self.pointer_up_at(Instant::now(), pos, inside_hit_zone, reduce_motion)
    }

    /// Deterministic timestamped variant of [`Self::pointer_up`].
    pub fn pointer_up_at(
        &mut self,
        now: Instant,
        pos: [f32; 2],
        inside_hit_zone: bool,
        reduce_motion: bool,
    ) -> Option<bool> {
        let held_ms = self
            .session
            .press_duration_at(now)
            .map_or(0, |d| d.as_millis());
        let outcome = self.session.end_at(now, pos, inside_hit_zone);
        let vx = self.session.velocity_px_per_sec()[0];
        self.glass.set_active(false, reduce_motion);
        self.glass.set_drag_velocity(0.0, reduce_motion);

        match outcome {
            PointerEndOutcome::Clicked => {
                let next = if held_ms <= SWITCH_TAP_MAX_DURATION_MS || inside_hit_zone {
                    !self.checked
                } else {
                    self.checked
                };
                self.checked = next;
                self.position
                    .set_target_with_motion(if next { 1.0 } else { 0.0 }, reduce_motion);
                Some(next)
            }
            PointerEndOutcome::DragEnded => {
                let vt = vx / self.travel_px;
                let projected_t = self.position.value() + vt * SWITCH_FLICK_PROJECTION_SECS;
                let next = projected_t >= 0.5;
                self.checked = next;
                if !reduce_motion {
                    self.position.set_velocity(vt.clamp(-14.0, 14.0));
                }
                self.position
                    .set_target_with_motion(if next { 1.0 } else { 0.0 }, reduce_motion);
                Some(next)
            }
            PointerEndOutcome::Cancelled | PointerEndOutcome::None => {
                self.position
                    .set_target_with_motion(if self.checked { 1.0 } else { 0.0 }, reduce_motion);
                None
            }
        }
    }

    /// Aborts an active gesture (e.g. `Escape` or focus loss) and reverts smoothly.
    pub fn cancel(&mut self, reduce_motion: bool) {
        self.session.cancel();
        self.glass.set_active(false, reduce_motion);
        self.glass.set_drag_velocity(0.0, reduce_motion);
        self.position
            .set_target_with_motion(if self.checked { 1.0 } else { 0.0 }, reduce_motion);
    }

    /// Advances all internal springs by `dt` seconds and returns the evaluated frame snapshot.
    pub fn step(&mut self, dt: f32, reduce_motion: bool) -> SwitchFrameSample {
        let pos = self.position.step_with_motion(dt, reduce_motion);
        let glass = self.glass.step(dt, reduce_motion);
        SwitchFrameSample {
            position: pos,
            track_blend: pos.clamp(0.0, 1.0),
            lens_presence: glass.presence,
            scale_x: glass.scale_x,
            scale_y: glass.scale_y,
            is_animating: self.is_animating(),
        }
    }

    /// Evaluates the current frame snapshot without advancing time.
    pub fn sample(&self, reduce_motion: bool) -> SwitchFrameSample {
        let pos = self.position.value();
        let glass = self.glass.sample(reduce_motion);
        SwitchFrameSample {
            position: pos,
            track_blend: pos.clamp(0.0, 1.0),
            lens_presence: glass.presence,
            scale_x: glass.scale_x,
            scale_y: glass.scale_y,
            is_animating: self.is_animating(),
        }
    }

    /// Returns `true` when any spring needs further frames (zero idle GPU work when `false`).
    #[inline]
    pub fn is_animating(&self) -> bool {
        self.position.is_animating() || self.glass.is_animating()
    }
}

/// Armed-inside press shrink & escape-cancel state machine shared by [`MacCheckbox`] & [`MacRadio`]
/// (`interactions.md` §1.2).
#[derive(Clone, Debug)]
pub struct MacPressArmInteraction {
    pub session: PointerSession,
    pub scale: Spring1D,
    pub check_reveal: Spring1D,
}

impl Default for MacPressArmInteraction {
    fn default() -> Self {
        Self::new(false)
    }
}

impl MacPressArmInteraction {
    /// Creates a settled armed-press controller (`check_reveal` seeded to `1.0` when `checked`).
    pub fn new(checked: bool) -> Self {
        Self {
            session: PointerSession::new(),
            scale: Spring1D::interactive(1.0),
            check_reveal: Spring1D::from_apple(if checked { 1.0 } else { 0.0 }, 0.14, 1.0),
        }
    }

    /// Starts press capture inside the hit zone (shrinks to `0.94` unless `reduce_motion`).
    pub fn pointer_down(&mut self, pos: [f32; 2], reduce_motion: bool) {
        self.session.begin(pos);
        let target = if reduce_motion {
            1.0
        } else {
            TOGGLE_ARMED_PRESS_SCALE
        };
        self.scale.set_target_with_motion(target, reduce_motion);
    }

    /// Updates armed state as the pointer enters/exits the hit zone (`ArmedOutside` restores `1.0`).
    pub fn pointer_move(&mut self, pos: [f32; 2], inside_hit_zone: bool, reduce_motion: bool) {
        let phase = self.session.update_button(pos, inside_hit_zone);
        let target = if !reduce_motion && phase == PointerPhase::ArmedInside {
            TOGGLE_ARMED_PRESS_SCALE
        } else {
            1.0
        };
        self.scale.set_target_with_motion(target, reduce_motion);
    }

    /// Ends press capture, returning `true` only when released inside the hit zone.
    pub fn pointer_up(&mut self, pos: [f32; 2], inside_hit_zone: bool, reduce_motion: bool) -> bool {
        let outcome = self.session.end(pos, inside_hit_zone);
        self.scale.set_target_with_motion(1.0, reduce_motion);
        outcome == PointerEndOutcome::Clicked
    }

    /// Cancels an active press (`Escape` or focus loss), restoring `1.0` without triggering.
    pub fn cancel(&mut self, reduce_motion: bool) {
        self.session.cancel();
        self.scale.set_target_with_motion(1.0, reduce_motion);
    }

    /// Updates checkmark reveal target (`140ms` stroke growth, instant under `reduce_motion`).
    pub fn set_checked(&mut self, checked: bool, reduce_motion: bool) {
        self.check_reveal
            .set_target_with_motion(if checked { 1.0 } else { 0.0 }, reduce_motion);
    }

    /// Advances springs by `dt` seconds and returns `(scale, check_reveal)`.
    pub fn step(&mut self, dt: f32, reduce_motion: bool) -> (f32, f32) {
        (
            self.scale.step_with_motion(dt, reduce_motion),
            self.check_reveal.step_with_motion(dt, reduce_motion),
        )
    }

    /// Current press scale (`1.0` at rest, `0.94` while armed inside).
    #[inline]
    pub const fn current_scale(&self) -> f32 {
        self.scale.value()
    }

    /// Current checkmark reveal progress in `[0.0, 1.0]`.
    #[inline]
    pub fn current_check_reveal(&self) -> f32 {
        self.check_reveal.value().clamp(0.0, 1.0)
    }

    /// Returns `true` while any animation spring is active.
    #[inline]
    pub fn is_animating(&self) -> bool {
        self.scale.is_animating() || self.check_reveal.is_animating()
    }
}

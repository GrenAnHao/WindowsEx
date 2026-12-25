use crate::motion::{REDUCE_MOTION_MAX_FADE_MS, SPRING_DOCK_ENTER, SPRING_DOCK_EXIT};

use super::super::dock::{DockDragPhase, DockState};

impl DockState {
    /// Returns whether the Dock fisheye envelope, horizontal hover smoothing, hide slide, or
    /// reduce-motion fade is still animating.
    pub fn is_pill_animating(&self) -> bool {
        !self.envelope_spring.settled
            || (self.is_hovering && self.effective_hover_x_smoothing() && !self.u_c_spring.settled)
            || !self.hide_spring_y.settled
            || !self.hide_fade_spring.settled
    }

    /// Returns whether any Dock animation (fisheye envelope, horizontal hover smoothing, auto-hide
    /// y slide/fade, launch bounce, slot `presence` entrance/exit, or sibling drag slide) is
    /// currently active.
    pub fn is_animating(&self) -> bool {
        !self.envelope_spring.settled
            || (self.envelope_spring.pos - self.envelope_spring.target).abs() > 0.001
            || self.envelope_spring.vel.abs() > 0.001
            || (self.is_hovering && self.effective_hover_x_smoothing() && !self.u_c_spring.settled)
            || !self.hide_spring_y.settled
            || !self.hide_fade_spring.settled
            || self.has_active_bounce()
            || self.has_active_presence_transitions()
            || self.has_active_drag_slide()
    }

    pub(in crate::state) fn prune_leaving_slots_immediately(&mut self) -> bool {
        let mut pruned = false;
        let mut idx = 0usize;
        while idx < self.items.len() {
            let should_prune = self
                .slots
                .get(idx)
                .is_some_and(|slot| slot.leaving && (self.reduce_motion || slot.presence < 0.02));
            if should_prune {
                self.items.remove(idx);
                self.slots.remove(idx);
                pruned = true;
                if let Some(h) = self.hovered_index {
                    if h == idx {
                        self.hovered_index = None;
                    } else if h > idx {
                        self.hovered_index = Some(h - 1);
                    }
                }
                if let Some(d) = self.drag_drop_hover_index {
                    if d == idx {
                        self.drag_drop_hover_index = None;
                    } else if d > idx {
                        self.drag_drop_hover_index = Some(d - 1);
                    }
                }
                if let DockDragPhase::Active {
                    ref mut current_index,
                    ..
                } = self.drag.phase
                {
                    if *current_index > idx {
                        *current_index -= 1;
                    } else if *current_index == idx {
                        self.drag.phase = DockDragPhase::Idle;
                        if let Some(cb) = &self.callbacks.on_drag_capture_changed {
                            cb(false);
                        }
                    }
                }
            } else {
                idx += 1;
            }
        }
        pruned
    }

    /// Steps all animations and returns `(still_animating, needs_view_rebuild)`.
    pub(crate) fn step_animations_detailed(&mut self, dt: f32, now: f64) -> (bool, bool) {
        self.clock_now = now;
        self.sync_slot_count();

        let presence_changed = self.step_slot_presence(dt);
        let prev_pinned_vis = self.last_divider_pinned_weight > 0.001;
        let prev_trailing_vis = self.last_divider_trailing_weight > 0.001;
        let pruned = self.prune_leaving_slots_immediately();

        let drag_slide_changed = self.step_slot_drag_slides(dt);
        let bounce_changed = self.step_slot_bounces(now);
        let (moved_env, moved_y, moved_hide_fade) = self.step_envelope_and_hide_springs(dt);
        let moved_u_c = if self.is_hovering
            && self.effective_hover_x_smoothing()
            && !self.u_c_spring.settled
        {
            let moved = self
                .u_c_spring
                .step(crate::motion::SPRING_DOCK_REMOTE_HOVER_X, dt);
            self.active_u_c = Some(self.u_c_spring.pos);
            self.last_u_c = Some(self.u_c_spring.pos);
            moved
        } else {
            false
        };

        if moved_env
            || moved_u_c
            || moved_y
            || moved_hide_fade
            || bounce_changed
            || presence_changed
            || pruned
            || drag_slide_changed
        {
            let _ = self.refresh_live_transforms();
        }
        let divider_vis_changed = (self.last_divider_pinned_weight > 0.001) != prev_pinned_vis
            || (self.last_divider_trailing_weight > 0.001) != prev_trailing_vis;
        let needs_rebuild = pruned || divider_vis_changed;

        if moved_env
            || moved_u_c
            || moved_y
            || moved_hide_fade
            || bounce_changed
            || presence_changed
            || pruned
            || drag_slide_changed
        {
            let current = self.current_animated_bounds();
            self.pill_rect
                .set([current.x, current.y, current.width, current.height]);
            self.hide_offset_y.set([0.0, self.hide_spring_y.pos]);
            let force_settled_report = (moved_env && self.envelope_spring.settled)
                || (moved_u_c && self.u_c_spring.settled)
                || (moved_y && self.hide_spring_y.settled)
                || (moved_hide_fade && self.hide_fade_spring.settled)
                || ((presence_changed || pruned) && !self.has_active_presence_transitions());
            if force_settled_report {
                self.notify_bounds_exact(current);
            } else {
                self.notify_bounds_if_changed(current);
            }
        }

        self.sync_animation_active();
        (self.is_animating(), needs_rebuild)
    }

    fn step_slot_presence(&mut self, dt: f32) -> bool {
        let mut presence_changed = false;
        let app_count = self.items.len();
        let presence_factor = if dt > 0.0 {
            1.0 - (-dt * 9.0).exp()
        } else {
            0.0
        };
        for slot in self.slots.iter_mut().take(app_count) {
            let target = if slot.leaving { 0.0 } else { 1.0 };
            if self.reduce_motion {
                if slot.leaving {
                    slot.presence = 0.0;
                    presence_changed = true;
                } else if (slot.presence - 1.0).abs() > 0.0 {
                    slot.presence = 1.0;
                    presence_changed = true;
                }
            } else if slot.leaving || (slot.presence - target).abs() > 0.0 {
                let next = slot.presence + (target - slot.presence) * presence_factor;
                if slot.leaving && next < 0.02 {
                    slot.presence = 0.0;
                } else if (next - target).abs() <= 0.002 {
                    slot.presence = target;
                } else {
                    slot.presence = next.clamp(0.0, 1.0);
                }
                presence_changed = true;
            }
        }
        presence_changed
    }

    fn step_slot_drag_slides(&mut self, dt: f32) -> bool {
        let mut drag_slide_changed = false;
        let slide_factor = if dt > 0.0 {
            1.0 - (-dt * 18.0).exp()
        } else {
            0.0
        };
        for slot in &mut self.slots {
            if slot.drag_shift_x.abs() > 0.0 {
                if self.reduce_motion {
                    slot.drag_shift_x = 0.0;
                } else {
                    slot.drag_shift_x *= 1.0 - slide_factor;
                    if slot.drag_shift_x.abs() <= 0.15 {
                        slot.drag_shift_x = 0.0;
                    }
                }
                drag_slide_changed = true;
            }
        }
        drag_slide_changed
    }

    fn step_slot_bounces(&mut self, now: f64) -> bool {
        let mut bounce_changed = false;
        for slot in &mut self.slots {
            if let Some(mut b) = slot.bounce_phase {
                bounce_changed = true;
                if self.reduce_motion {
                    slot.bounce_phase = None;
                } else {
                    let start = *b.started_at.get_or_insert(now);
                    if now - start >= b.total_duration {
                        slot.bounce_phase = None;
                    } else {
                        slot.bounce_phase = Some(b);
                    }
                }
            }
        }
        bounce_changed
    }

    fn step_envelope_and_hide_springs(&mut self, dt: f32) -> (bool, bool, bool) {
        let envelope_spring_curve = if self.envelope_spring.target >= 0.5 {
            self.motion_config.dock_fisheye_enter_spring()
        } else {
            self.motion_config.dock_fisheye_exit_spring()
        };
        let moved_env = self
            .envelope_spring
            .step_with_motion(envelope_spring_curve, dt, self.reduce_motion);
        self.envelope_spring.pos = self.envelope_spring.pos.clamp(0.0, 1.0);
        let default_hide_spring = if self.auto_hidden {
            SPRING_DOCK_EXIT
        } else {
            SPRING_DOCK_ENTER
        };
        let hide_spring = self.hide_spring_override.unwrap_or(default_hide_spring);
        let moved_y = if self.reduce_motion {
            false
        } else {
            self.hide_spring_y.step(hide_spring, dt)
        };
        let moved_hide_fade = if self.reduce_motion && !self.hide_fade_spring.settled {
            let fade_secs =
                (f32::from(self.motion_config.effective_reduce_motion_fade_ms() as u16) / 1000.0)
                    .clamp(0.01, REDUCE_MOTION_MAX_FADE_MS as f32 / 1000.0);
            let moved = self
                .hide_fade_spring
                .step(super::DOCK_REDUCE_MOTION_FADE_BASE_SPRING.with_duration(fade_secs), dt);
            if self.hide_fade_spring.settled && self.auto_hidden {
                self.hide_spring_y.snap(self.auto_hide_hidden_offset_y());
            }
            moved
        } else {
            false
        };
        if self.hide_spring_y.settled {
            self.hide_spring_override = None;
        }
        if self.envelope_spring.settled
            && self.envelope_spring.target == 0.0
            && !self.is_hovering
        {
            self.last_u_c = None;
            self.last_pointer_x_in_pill = None;
        }
        (moved_env, moved_y, moved_hide_fade)
    }
}

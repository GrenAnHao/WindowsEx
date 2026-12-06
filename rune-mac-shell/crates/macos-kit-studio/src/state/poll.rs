use rune::Tx;
use shell_ui::optical_lab::LabSpecimenKind;

use super::model::StudioState;
use super::types::{OverlayKind, StudioPageId};

impl StudioState {
    /// Returns `true` when any Studio animation or timer still requires display-refresh wakeups.
    pub fn has_active_animations(&self) -> bool {
        self.theme_toggle_transition.is_active()
            || !self.lab_osc.is_idle_settled()
            || !self.lab_jelly.is_idle_settled()
            || self.lab_click_pulse_rem_s > 0.0
            || (self.lab_player_playing
                && self.active_page == StudioPageId::MotionLab
                && self.lab_specimen == LabSpecimenKind::FloatingBar)
            || self.overlay_menu_flash.is_some()
            || (self.tooltip_hovered && self.tooltip_pool.visible_target().is_none())
            || !self.overlay_sheet_motion.is_settled()
            || !self.motion_menubar_polarity.is_settled()
            || self.container_split_state.is_animating()
            || !self.motion_dock.is_settled()
            || !self.motion_spring_probe.settled
            || self.notification_lane.needs_poll()
            || self.system_hud_slot.needs_poll()
            || (self.progress_auto && self.active_page == StudioPageId::Progress)
    }

    fn poll_optical_lab(&mut self, raw_dt: f32) -> bool {
        let mut changed = false;
        if self.lab_click_pulse_rem_s > 0.0 {
            let pulse_dt = raw_dt * self.lab_spec.physics.time_scale.clamp(0.0, 4.0);
            if pulse_dt > 0.0 {
                self.lab_click_pulse_rem_s = (self.lab_click_pulse_rem_s - pulse_dt).max(0.0);
                if self.lab_click_pulse_rem_s <= 0.0
                    && self.lab_spec.physics.active_lock.is_none()
                    && !self.lab_dragging
                {
                    self.lab_osc
                        .active_spring
                        .set_target_with_motion(0.0, self.theme.reduce_motion);
                }
                changed = true;
            }
        }

        // Optical & Physics Lab dual-spring + FreeLens 2D jelly + 120Hz oscilloscope polling:
        // Strictly returns `false` once all springs & gestures settle (Dimension A3: 0 fps idle).
        if self
            .lab_osc
            .step(raw_dt, &self.lab_spec.physics, self.theme.reduce_motion)
        {
            changed = true;
            if self.lab_osc.flick.active {
                match self.lab_specimen {
                    LabSpecimenKind::Switch => {
                        self.lab_switch_on = self.lab_osc.pos_spring.target >= 0.5;
                    }
                    LabSpecimenKind::Slider => {
                        self.lab_slider_val = self.lab_osc.pos_spring.value.clamp(0.0, 1.0);
                    }
                    LabSpecimenKind::CenterSlider => {
                        self.lab_center_slider_val = self.lab_osc.pos_spring.value.clamp(-1.0, 1.0);
                    }
                    _ => {}
                }
            }
        }
        if self
            .lab_jelly
            .step(raw_dt, &self.lab_spec.physics, self.theme.reduce_motion)
        {
            changed = true;
            self.lab_free_lens_offset = self.lab_jelly.offset_dip();
            if self.lab_specimen == LabSpecimenKind::FreeLens {
                let [sx, sy, _, _] = self.lab_jelly.deform_uniform(self.theme.reduce_motion);
                let press = if self.theme.reduce_motion {
                    1.0
                } else {
                    self.lab_jelly.press_scale.value
                };
                let over_pct = ((sx - 1.0).abs().max((sy - 1.0).abs())) * 100.0;
                self.lab_osc.record_custom_sample(
                    raw_dt,
                    self.lab_spec.physics.time_scale,
                    sx,
                    press,
                    sy,
                    over_pct,
                    self.lab_jelly.is_idle_settled(),
                );
            }
        }

        if self.lab_player_playing
            && self.active_page == StudioPageId::MotionLab
            && self.lab_specimen == LabSpecimenKind::FloatingBar
            && raw_dt > 0.0
        {
            let ts = self.lab_spec.physics.time_scale.clamp(0.0, 4.0);
            if ts > 0.0 {
                self.lab_player_progress = (self.lab_player_progress + raw_dt * 0.07 * ts) % 1.0;
                self.lab_osc.pos_spring.snap(self.lab_player_progress);
                changed = true;
            }
        }
        changed
    }

    fn poll_menus_and_tooltip(&mut self, dt: f32) -> (bool, bool, bool) {
        let mut changed = false;
        if let Some(mut flash) = self.overlay_menu_flash.take() {
            if let Some(done_id) = flash.advance(self.scaled_clock_secs) {
                self.overlay_menu_last_action = format!("Committed: {done_id}");
                self.active_overlay = OverlayKind::None;
                changed = true;
            } else {
                self.overlay_menu_flash = Some(flash);
                if dt > 0.0 {
                    changed = true;
                }
            }
        }

        // Advance isolated top popup MacMenu (`140ms` submenu dwell + `60ms` leaf confirmation blink).
        let (popup_active, popup_done) = self.popup_menu.poll(self.scaled_clock_secs);
        if let Some(done_id) = popup_done {
            self.overlay_menu_last_action = done_id;
            if self.active_overlay == OverlayKind::Menu {
                self.active_overlay = OverlayKind::None;
            }
            self.popup_menu.reset_transient();
            changed = true;
        } else if popup_active && dt > 0.0 {
            changed = true;
        }

        // Advance isolated persistent inline MacMenu (`140ms` dwell + blink; stays mounted!).
        let (inline_active, inline_done) = self.inline_menu.poll(self.scaled_clock_secs);
        if let Some(done_id) = inline_done {
            self.overlay_menu_last_action = done_id;
            changed = true;
        } else if inline_active && dt > 0.0 {
            changed = true;
        }

        // Advance `650ms` hover tooltip warmup pool.
        if self.tooltip_hovered {
            let prev_vis = self.tooltip_pool.visible_target().is_some();
            let now_ms = self.clock_ms();
            let now_vis = self.tooltip_pool.tick(now_ms).is_some();
            if now_vis != prev_vis {
                changed = true;
            }
        }

        (changed, popup_active, inline_active)
    }

    fn poll_motions_and_progress(&mut self, dt: f32) -> bool {
        let mut changed = false;
        if self
            .overlay_sheet_motion
            .step(dt, self.theme.reduce_motion)
        {
            changed = true;
        }
        if self.notification_lane.step(dt, self.theme.reduce_motion) {
            changed = true;
        }
        if self.system_hud_slot.step(dt, self.theme.reduce_motion) {
            changed = true;
        }
        if self
            .motion_menubar_polarity
            .step(dt, self.theme.reduce_motion)
        {
            changed = true;
        }
        if self.container_split_state.is_animating() {
            self.container_split_state.step(dt, self.theme.reduce_motion);
            changed = true;
        }
        if self.motion_dock.step(dt, self.theme.reduce_motion) {
            changed = true;
        }

        let custom = self.custom_spring();
        if self
            .motion_spring_probe
            .step_with_motion(custom, dt, self.theme.reduce_motion)
        {
            changed = true;
        }

        if self.progress_auto && self.active_page == StudioPageId::Progress && dt > 0.0 {
            self.progress_value += dt * 0.35;
            if self.progress_value > 1.0 {
                self.progress_value = 0.0;
            }
            changed = true;
        }

        // Decrement the atomic route-switch hard-cut window (`2 -> 1` on same-frame follow-up poll
        // so `studio-stage` keeps `.instant_changes()` during commit, then `1 -> 0` on the next
        // frame without calling `tx.instant()` so the sidebar selection pill spring runs freely).
        if self.route_cut_frames > 0 {
            self.route_cut_frames -= 1;
        }
        changed
    }

    fn poll_caret_blink(&mut self) -> (bool, Option<std::time::Duration>) {
        // Caret solid -> cosine-breathing handoff (`0.50 s` solid hold after typing/focus, then
        // Rune's GPU `Cycle` takes over with zero per-frame view rebuilds; strictly 0 wakeups when
        // unfocused, under `Reduce Motion`, or under deterministic `--snap` caret override).
        let text_focused = self.is_any_text_field_focused();
        let mut caret_wake: Option<std::time::Duration> = None;
        let mut changed = false;
        if text_focused && self.caret_blink.needs_redraw(true, self.theme.reduce_motion) {
            let now_inst = std::time::Instant::now();
            let is_solid = self.caret_blink.is_solid_at(now_inst);
            if self.caret_was_solid && !is_solid {
                self.caret_was_solid = false;
                changed = true;
            } else if is_solid {
                self.caret_was_solid = true;
                caret_wake = self.caret_blink.next_wake_delay_for_focus(
                    now_inst,
                    true,
                    self.theme.reduce_motion,
                );
            }
        } else {
            self.caret_was_solid = true;
        }
        (changed, caret_wake)
    }

    /// Advances all custom `AnalyticSpring1D` physics and confirmation flashes with time scaling.
    pub fn poll(&mut self, now_secs: f64, tx: &mut Tx) -> bool {
        let prev = self.last_poll_secs.replace(now_secs);
        let raw_dt = match prev {
            Some(p) if now_secs >= p => (now_secs - p).min(0.05) as f32,
            _ => 0.0,
        };
        self.wall_clock_secs = now_secs;
        let scale = self.effective_time_scale();
        let dt = raw_dt * scale;
        self.scaled_clock_secs += f64::from(dt);

        let mut changed = self
            .theme_toggle_transition
            .step(raw_dt, self.theme.reduce_motion);
        if self.poll_optical_lab(raw_dt) {
            changed = true;
        }
        let (menu_changed, popup_active, inline_active) = self.poll_menus_and_tooltip(dt);
        if menu_changed {
            changed = true;
        }
        if self.poll_motions_and_progress(dt) {
            changed = true;
        }
        let (caret_changed, caret_wake) = self.poll_caret_blink();
        if caret_changed {
            changed = true;
        }

        // Keep Rune's display-refresh loop awake ONLY while animations/timers are active;
        // reset `last_poll_secs = None` when settled so the window returns strictly to 0 fps idle.
        let still_active =
            self.has_active_animations() || popup_active || inline_active || self.route_cut_frames > 0;
        if still_active {
            tx.wake_after(std::time::Duration::ZERO);
        } else if let Some(delay) = caret_wake {
            self.last_poll_secs = None;
            tx.wake_after(delay);
        } else {
            self.last_poll_secs = None;
        }

        if changed {
            tx.instant();
        }
        changed
    }
}

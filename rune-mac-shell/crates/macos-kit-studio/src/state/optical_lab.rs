use macos_kit::OpticalComponentKind;
use shell_ui::MotionConfig;
use shell_ui::optical_lab::{
    ComponentTuningSpec, DualSpringOscilloscope, LabParamId, LabRenderRequest, LabSpecimenKind,
};

use super::model::StudioState;

impl StudioState {
    /// Default resting position for each Optical Lab specimen so lenses sit cleanly on-stage.
    #[inline]
    pub fn lab_default_position(kind: LabSpecimenKind) -> f32 {
        match kind {
            LabSpecimenKind::Switch => 1.0,
            LabSpecimenKind::Slider => 0.68,
            LabSpecimenKind::CenterSlider => 0.36,
            LabSpecimenKind::Segmented => 1.0,
            LabSpecimenKind::SearchField
            | LabSpecimenKind::TextField
            | LabSpecimenKind::GlassButton
            | LabSpecimenKind::Popover12Way
            | LabSpecimenKind::FloatingBar
            | LabSpecimenKind::FreeLens => 0.5,
        }
    }

    /// Current normalized position matching the active real interactive specimen on stage.
    #[inline]
    pub fn lab_live_specimen_pos(&self, kind: LabSpecimenKind) -> f32 {
        match kind {
            LabSpecimenKind::Switch => if self.lab_switch_on { 1.0 } else { 0.0 },
            LabSpecimenKind::Slider => self.lab_slider_val.clamp(0.0, 1.0),
            LabSpecimenKind::CenterSlider => self.lab_center_slider_val.clamp(-1.0, 1.0),
            LabSpecimenKind::Segmented => (self.lab_segmented_idx.min(2)) as f32,
            LabSpecimenKind::FloatingBar => self.lab_player_progress.clamp(0.0, 1.0),
            LabSpecimenKind::SearchField
            | LabSpecimenKind::TextField
            | LabSpecimenKind::GlassButton
            | LabSpecimenKind::Popover12Way
            | LabSpecimenKind::FreeLens => 0.5,
        }
    }

    /// Pushes `self.lab_spec` immediately into `self.lab_specs_by_kind` and `self.optical_bank`
    /// so every live `macos-kit` component renders with the Optical Lab's parameters in real time.
    pub fn sync_lab_spec_to_kit(&mut self) {
        self.lab_specs_by_kind[self.lab_specimen.index()] = self.lab_spec;
        self.optical_bank.set(self.lab_spec);
    }

    /// Loads persisted `%APPDATA%\rune-mac-shell\motion_config.json` optical presets on interactive
    /// GUI startup (kept strictly out of deterministic headless `StudioState::new()`).
    pub fn load_saved_optical_presets_from_disk(&mut self) {
        let Some(path) = MotionConfig::default_config_path() else {
            return;
        };
        if !path.is_file() {
            return;
        }
        let cfg = MotionConfig::load_from_disk_or_default(&path);
        for (slug, saved) in &cfg.optical_presets {
            if let Some(kind) = OpticalComponentKind::from_slug(slug) {
                self.lab_specs_by_kind[kind.index()] = *saved;
                self.optical_bank.set(*saved);
                if kind == self.lab_specimen {
                    let prev_lock = self.lab_spec.physics.active_lock;
                    let mut cur = *saved;
                    cur.physics.active_lock = prev_lock;
                    self.lab_spec = cur;
                }
            }
        }
    }

    /// Switches the Optical & Physics Lab specimen while preserving prior edits per component
    /// family and inheriting the user's current `active_lock` & `time_scale`.
    pub fn select_lab_specimen(&mut self, kind: LabSpecimenKind) {
        if self.lab_specimen != kind {
            self.lab_specs_by_kind[self.lab_specimen.index()] = self.lab_spec;
        }
        let prev_lock = self.lab_spec.physics.active_lock;
        let prev_ts = self.lab_spec.physics.time_scale;
        let mut preset = self.lab_specs_by_kind[kind.index()];
        preset.kind = kind;
        preset.physics.active_lock = prev_lock;
        preset.physics.time_scale = prev_ts;
        self.lab_specimen = kind;
        self.lab_spec = preset;
        let pos = self.lab_live_specimen_pos(kind);
        let active = prev_lock.unwrap_or(0.0);
        self.lab_osc = DualSpringOscilloscope::new(pos, active);
        if kind == LabSpecimenKind::FreeLens {
            self.lab_osc.reset_for_custom_telemetry(1.0, 1.0, 1.0);
        }
        self.lab_jelly.reset();
        self.lab_free_lens_offset = [0.0, 0.0];
        self.lab_free_lens_last_drag = None;
        self.lab_free_lens_drag_vel = [0.0, 0.0];
        self.lab_loupe_focus = None;
        self.lab_dragging = false;
        self.lab_slider_dragging = false;
        self.lab_center_slider_dragging = false;
        self.lab_click_pulse_rem_s = 0.0;
        self.lab_backdrop_menu_open = false;
    }

    /// Resets every optical & physics parameter of the active specimen back to its official preset
    /// and clears its live override in `macos-kit`'s registry.
    pub fn reset_lab_to_preset(&mut self) {
        let prev_lock = self.lab_spec.physics.active_lock;
        let mut preset =
            ComponentTuningSpec::official_preset(self.lab_specimen, self.theme.control_size);
        preset.physics.active_lock = prev_lock;
        self.lab_spec = preset;
        self.lab_specs_by_kind[self.lab_specimen.index()] = preset;
        self.optical_bank.reset(self.lab_specimen, self.theme.control_size);
        self.lab_jelly.reset();
        self.lab_loupe_focus = None;
        self.lab_free_lens_offset = [0.0, 0.0];
        if self.lab_specimen == LabSpecimenKind::FreeLens {
            self.lab_osc.reset_for_custom_telemetry(1.0, 1.0, 1.0);
        }
        let msg = self
            .theme
            .tr("Reset to official preset", "已重置为原厂预设")
            .to_owned();
        self.set_lab_toast(msg);
    }

    /// Sets `Active Lens Lock` (`None = Auto`, `Some(0.5)`, `Some(1.0)`) and drives `active_spring`.
    pub fn set_lab_active_lock(&mut self, lock: Option<f32>) {
        self.lab_spec.physics.active_lock = lock;
        self.lab_specs_by_kind[self.lab_specimen.index()] = self.lab_spec;
        let target = lock.unwrap_or(if self.lab_dragging { 1.0 } else { 0.0 });
        self.lab_osc
            .active_spring
            .set_target_with_motion(target, self.theme.reduce_motion);
    }

    /// Triggers immediate interactive `MacSwitch` click toggle + autonomous spring & lens pulse.
    pub fn trigger_lab_switch_toggle(&mut self, next_on: bool) {
        self.lab_switch_on = next_on;
        let target = if next_on { 1.0 } else { 0.0 };
        self.lab_osc
            .trigger_click_transit(target, &self.lab_spec.physics, self.theme.reduce_motion);
        if self.lab_spec.physics.active_lock.is_none() && !self.theme.reduce_motion {
            self.lab_click_pulse_rem_s = 0.14;
        }
    }

    /// Triggers immediate interactive `MacSegmentedControl` selection + autonomous spring & lens pulse.
    pub fn trigger_lab_segmented_select(&mut self, idx: usize) {
        let clamped = idx.min(2);
        self.lab_segmented_idx = clamped;
        self.lab_osc.trigger_click_transit(
            clamped as f32,
            &self.lab_spec.physics,
            self.theme.reduce_motion,
        );
        if self.lab_spec.physics.active_lock.is_none() && !self.theme.reduce_motion {
            self.lab_click_pulse_rem_s = 0.14;
        }
    }

    /// Triggers immediate interactive Glass Button / Field submit pulse + autonomous lens bloom.
    pub fn trigger_lab_button_pulse(&mut self) {
        self.lab_button_clicks = self.lab_button_clicks.saturating_add(1);
        let target = if self.lab_osc.pos_spring.target >= 0.5 {
            0.0
        } else {
            1.0
        };
        self.lab_osc
            .trigger_click_transit(target, &self.lab_spec.physics, self.theme.reduce_motion);
        if self.lab_spec.physics.active_lock.is_none() && !self.theme.reduce_motion {
            self.lab_click_pulse_rem_s = 0.14;
        }
    }

    /// Triggers `[ ▶ Auto Flick ]` standard synthetic flick or 2D jelly toss test.
    pub fn trigger_lab_auto_flick(&mut self) {
        match self.lab_specimen {
            LabSpecimenKind::FreeLens => {
                self.lab_jelly
                    .trigger_auto_toss(&self.lab_spec.physics, self.theme.reduce_motion);
                self.lab_free_lens_offset = self.lab_jelly.offset_dip();
                self.lab_osc.reset_for_custom_telemetry(1.0, 1.0, 1.0);
            }
            LabSpecimenKind::Switch => {
                self.lab_osc
                    .trigger_auto_flick(&self.lab_spec.physics, self.theme.reduce_motion);
                self.lab_switch_on = self.lab_osc.flick.to_pos >= 0.5;
            }
            LabSpecimenKind::Segmented => {
                let next = (self.lab_segmented_idx + 1) % 3;
                self.trigger_lab_segmented_select(next);
            }
            LabSpecimenKind::FloatingBar => {
                self.lab_player_playing = true;
                self.lab_osc
                    .trigger_auto_flick(&self.lab_spec.physics, self.theme.reduce_motion);
            }
            _ => {
                self.lab_osc
                    .trigger_auto_flick(&self.lab_spec.physics, self.theme.reduce_motion);
            }
        }
    }

    /// Records a click on a single tuning rack row and resets that single param on double-click
    /// (`<= 420ms` between clicks — Dimension D2).
    pub fn handle_lab_param_row_click(&mut self, param: LabParamId) -> bool {
        let now = self.wall_clock_secs;
        let is_double = matches!(
            self.lab_last_param_click,
            Some((prev, prev_t)) if prev == param && (now - prev_t).abs() <= 0.42
        );
        if is_double {
            self.lab_spec
                .reset_param_to_preset(param, self.theme.control_size);
            self.sync_lab_spec_to_kit();
            self.lab_last_param_click = None;
            let msg = self
                .theme
                .tr("Parameter reset to default", "单项参数已复位默认值")
                .to_owned();
            self.set_lab_toast(msg);
            true
        } else {
            self.lab_last_param_click = Some((param, now));
            false
        }
    }

    /// Shows a lightweight inline checkmark toast in the Optical Lab bar.
    pub fn set_lab_toast(&mut self, msg: String) {
        self.lab_toast = Some((msg, self.wall_clock_secs));
    }

    /// Persists `self.lab_spec` cleanly into `%APPDATA%\rune-mac-shell\motion_config.json`.
    pub fn save_lab_preset_to_motion_config(&mut self) -> Result<std::path::PathBuf, String> {
        let path = MotionConfig::default_config_path()
            .ok_or_else(|| "APPDATA path unavailable".to_owned())?;
        MotionConfig::upsert_optical_preset_to_disk(&path, &self.lab_spec)?;
        let msg = self
            .theme
            .tr("Saved to motion_config.json", "已热写入 motion_config.json")
            .to_owned();
        self.set_lab_toast(msg);
        Ok(path)
    }

    /// Builds the 2-pass offscreen GPU [`LabRenderRequest`] representing the live Optical Lab frame.
    pub fn lab_render_request(&self) -> LabRenderRequest {
        let transient_lens_only = matches!(
            self.lab_specimen,
            LabSpecimenKind::Switch
                | LabSpecimenKind::Slider
                | LabSpecimenKind::CenterSlider
                | LabSpecimenKind::Segmented
        );
        let active_presence = self
            .lab_spec
            .physics
            .active_lock
            .unwrap_or(if transient_lens_only {
                self.lab_osc.active_spring.value
            } else {
                1.0
            })
            .clamp(0.0, 1.0);
        let is_free = self.lab_specimen == LabSpecimenKind::FreeLens;
        let vel_stretch = if is_free || self.theme.reduce_motion {
            1.0
        } else {
            1.0 + (self.lab_osc.pos_spring.velocity.abs()
                * 0.08
                * self.lab_spec.physics.velocity_stretch)
                .clamp(0.0, 0.16)
        };
        let (free_offset, jelly_deform, merge_orb_dip) = if is_free {
            (
                self.lab_jelly.offset_dip(),
                self.lab_jelly.deform_uniform(self.theme.reduce_motion),
                self.lab_jelly.anchor_orb_dip(&self.lab_spec.physics),
            )
        } else {
            (
                self.lab_free_lens_offset,
                [1.0, 1.0, 0.0, 0.0],
                None,
            )
        };
        LabRenderRequest {
            specimen: self.lab_specimen,
            backdrop: self.lab_backdrop,
            optical: self.lab_spec.optical,
            debug_view: self.lab_debug_view,
            dark_mode: self.theme.dark,
            reduce_transparency: self.theme.reduce_transparency,
            position: self.lab_osc.pos_spring.value,
            active_presence,
            lens_expand_scale: self.lab_spec.physics.lens_expand_scale,
            velocity_stretch_x: vel_stretch,
            free_lens_offset_dip: free_offset,
            jelly_deform,
            merge_orb_dip,
            loupe_focus_dip: self.lab_loupe_focus,
            popover_side: self.lab_popover_side,
            popover_align: self.lab_popover_align,
            scale: 1,
        }
    }
}

use macos_kit::chrome::ToolbarIslandIconOverlay;
use macos_kit::icons::MacIcon;
use macos_kit::motion::MacMotion;
use macos_kit::overlays::{MenuBarPolarity, MenuConfirmFlashState};
use macos_kit::MacTheme;
use rune::{Spring, Tx};

use super::model::StudioState;
use super::types::{
    INSPECTOR_AUTO_COLLAPSE_WIDTH_DIP, OverlayKind, STUDIO_TOPBAR_HEIGHT_DIP, StudioBackdrop,
    StudioPageId, TIME_SCALE_PRESETS,
};

impl StudioState {
    /// Returns the effective `El::time_scale` multiplier honoring `theme.reduce_motion`.
    #[inline]
    pub fn effective_time_scale(&self) -> f32 {
        MacMotion::effective_time_scale(self.time_scale, self.theme.reduce_motion)
    }

    /// Index inside [`TIME_SCALE_PRESETS`] matching `self.time_scale` (`0.25/0.5/1.0/0.0`).
    pub fn time_scale_preset_index(&self) -> Option<usize> {
        TIME_SCALE_PRESETS
            .iter()
            .position(|&p| (p - self.time_scale).abs() < 0.01)
    }

    /// Sets a time-scale preset index (`0..4`).
    pub fn select_time_scale_preset(&mut self, index: usize) {
        if index < TIME_SCALE_PRESETS.len() {
            self.time_scale = TIME_SCALE_PRESETS[index];
        }
    }

    /// Custom Motion Lab [`Spring`] built from `motion_spring_duration` (`T`) and `motion_spring_zeta` (`ζ`).
    #[inline]
    pub fn custom_spring(&self) -> Spring {
        let t = self.motion_spring_duration.clamp(0.06, 0.85);
        let zeta = self.motion_spring_zeta.clamp(0.35, 1.25);
        let bounce = 1.0 - zeta;
        MacMotion::resolve(Spring::new(t, bounce), self.theme.reduce_motion)
    }

    /// Immediately dismisses every transient overlay, dropdown menu, popover, tooltip, and color
    /// well before rendering a new page (Module 4 route-switch hygiene).
    pub fn dismiss_all_page_overlays(&mut self) {
        if self.active_overlay == OverlayKind::Sheet {
            self.overlay_sheet_motion.set_open(false, true);
        }
        self.active_overlay = OverlayKind::None;
        self.overlay_menu_flash = None;
        self.popup_menu.reset_transient();
        self.inline_menu.reset_transient();
        self.modal_save_dialog.close_popup();
        self.inline_save_dialog.close_popup();
        self.tooltip_demo_open = false;
        self.tooltip_hovered = false;
        let now_ms = self.clock_ms();
        self.tooltip_pool.leave_target(now_ms);
        self.combo_open = false;
        self.popup_open = false;
        self.popup_chevron_open = false;
        self.pulldown_open = false;
        self.well_open = false;
        self.lab_backdrop_menu_open = false;
        self.notification_lane.clear_immediate();
        self.system_hud_slot.clear_immediate();
    }

    /// Switches active workbench page atomically (`0 ms` stage hard cut), dismisses all transient
    /// overlays, clears focus, and invalidates GPU/CPU optical backdrop caches so stale page pixels
    /// can never ghost inside glass surfaces on the next frame.
    pub fn select_page(&mut self, page: StudioPageId) {
        if self.active_page != page {
            let prev = self.active_page;
            self.active_page = page;
            if prev == StudioPageId::MotionLab {
                self.lab_player_playing = false;
                self.lab_click_pulse_rem_s = 0.0;
                self.lab_dragging = false;
                self.lab_free_lens_last_drag = None;
                shell_ui::optical_lab::release_lab_gpu_resources();
                crate::pages::motion_lab::clear_plot_caches();
            } else if prev == StudioPageId::Overview {
                crate::bench::clear_bench_caches();
            }
            self.dismiss_all_page_overlays();
            self.focus.blur();
            self.sync_all_focus();
            // Keep `studio-stage` under `El::instant_changes()` for this route-switch commit so
            // `stage-body-{prev}` unmounts immediately (0 exiting nodes, 0 cross-fade, 0 icon ghost)
            // while the left sidebar selection pill outside `studio-stage` keeps its smooth spring.
            self.route_cut_frames = 2;
            let _ = macos_kit::optical::invalidate_backdrop_caches();
            self.backdrop_invalidation_epoch =
                shell_ui::optical_lab::invalidate_optical_backdrop_caches(self.theme.dark);
        }
    }

    /// Interactive sidebar route-switch handler: performs an atomic `0 ms` right-stage switch,
    /// immediately resets stage scroll (`scroll_y = 0.0`), clears focus & transient overlays,
    /// invalidates optical backdrop caches, and schedules a one-shot wake to re-enable in-page
    /// springs after the cut frame.
    pub fn select_page_tx(&mut self, page: StudioPageId, tx: &mut Tx) {
        tx.stop_scroll("studio-stage-scroll");
        tx.scroll_to_y("studio-stage-scroll", 0.0);
        self.set_widget_focus_tx(None, tx);
        if self.active_page != page {
            self.select_page(page);
            tx.wake_after(std::time::Duration::ZERO);
        }
    }

    /// Records live window dimensions (`width_dip × height_dip`), auto-collapses the right
    /// Inspector below `1360pt`, and syncs active (non-dismissing) viewport anchors for both
    /// [`Self::notification_lane`] and [`Self::system_hud_slot`].
    pub fn on_window_size_changed(&mut self, width_dip: f32, height_dip: f32) -> bool {
        if !width_dip.is_finite() || width_dip <= 100.0 {
            return false;
        }
        let next_h = if height_dip.is_finite() && height_dip > 100.0 {
            height_dip
        } else {
            self.window_height
        };
        let size_changed = (self.window_width - width_dip).abs() > 0.25
            || (self.window_height - next_h).abs() > 0.25;
        self.window_width = width_dip;
        self.window_height = next_h;
        if size_changed {
            self.notification_lane.sync_viewport(
                self.window_width,
                self.window_height,
                STUDIO_TOPBAR_HEIGHT_DIP,
            );
            self.system_hud_slot.sync_viewport(
                self.window_width,
                self.window_height,
                STUDIO_TOPBAR_HEIGHT_DIP,
            );
        }
        if width_dip < INSPECTOR_AUTO_COLLAPSE_WIDTH_DIP
            && self.inspector_user_override.is_none()
            && self.inspector_open
        {
            self.inspector_open = false;
            return true;
        }
        size_changed
    }

    /// Toggles the right Inspector explicitly from the topbar button.
    pub fn toggle_inspector(&mut self) {
        self.inspector_open = !self.inspector_open;
        self.inspector_user_override = Some(self.inspector_open);
    }

    /// Toggles Dark/Light mode programmatically and keeps swatch/preview states coherent without
    /// spawning off-page animations.
    pub fn set_dark(&mut self, dark: bool) {
        self.theme.dark = dark;
        self.theme_toggle_transition.snap_idle();
        let polarity = if dark {
            MenuBarPolarity::OverDark
        } else {
            MenuBarPolarity::OverLight
        };
        // Snap off-page MenuBar polarity preview immediately so toggling theme never triggers a
        // phantom ~500ms background GPU wake loop when no MenuBar polarity preview is mounted.
        self.motion_menubar_polarity.set_polarity(polarity, true);
    }

    /// Interactive click handler for `"tb-theme-toggle"`: toggles Dark/Light mode immediately,
    /// snaps Rune theme color interpolation via `tx.color_motion(Spring::NONE)` (zero grey fade),
    /// and starts the deterministic two-phase `80ms + 80ms` (`160ms`) Sun/Moon swap.
    pub fn toggle_dark_with_transition(&mut self, tx: &mut Tx) {
        let from_dark = self.theme.dark;
        let to_dark = !from_dark;
        self.set_dark(to_dark);
        self.theme_toggle_transition
            .start(from_dark, to_dark, self.theme.reduce_motion);
        tx.color_motion(Spring::NONE);
        if self.theme_toggle_transition.is_active() {
            self.last_poll_secs = Some(self.wall_clock_secs);
            tx.wake_after(std::time::Duration::ZERO);
        }
    }

    /// Resolves the topmost isolated Sun/Moon icon overlay for `"tb-theme-toggle"` at the current
    /// phase of [`Self::theme_toggle_transition`].
    pub fn theme_toggle_icon_overlay(&self) -> ToolbarIslandIconOverlay {
        let sample = self.theme_toggle_transition.sample(self.theme.dark);
        let glyph = if sample.glyph_dark {
            &MacIcon::SUN
        } else {
            &MacIcon::MOON
        };
        let polarity_palette = MacTheme::light()
            .with_dark(sample.color_dark)
            .with_high_contrast(self.theme.high_contrast)
            .palette();
        let color = if self.window_active {
            polarity_palette.label_primary
        } else {
            polarity_palette.label_tertiary
        };
        ToolbarIslandIconOverlay {
            glyph,
            color,
            opacity: sample.opacity,
            scale: sample.scale,
        }
    }

    /// Switches stage backdrop (`Vivid / White / Dark / Split`).
    pub fn set_backdrop(&mut self, backdrop: StudioBackdrop) {
        self.backdrop = backdrop;
    }

    /// Returns whether `Option/Alt` alternate menu items are currently active.
    #[inline]
    pub fn menu_alt_active(&self) -> bool {
        self.option_alt_held || self.overlay_menu_alt_override
    }

    /// Triggers a `MacMenu` 190ms click-confirmation flash for `action_id`.
    pub fn trigger_menu_flash(&mut self, action_id: &str) {
        let mut flash = MenuConfirmFlashState::start(action_id, self.theme.reduce_motion);
        let _ = flash.advance(self.scaled_clock_secs);
        self.overlay_menu_flash = Some(flash);
    }
}

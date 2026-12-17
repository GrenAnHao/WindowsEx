//! Persisted v6 shell appearance, MenuBar tray spacing/hover/backdrop, and Launchpad
//! configuration getters, live setters, and reset helpers on `ShellRuntime`.

use std::sync::atomic::Ordering;

use shell_win32::{
    MAX_GLASS_REFRACTION_STRENGTH, MAX_LAUNCHPAD_COLUMNS, MAX_LAUNCHPAD_ROWS,
    MAX_MENUBAR_TRAY_SPACING_DIP, MIN_GLASS_REFRACTION_STRENGTH, MIN_LAUNCHPAD_COLUMNS,
    MIN_LAUNCHPAD_ROWS, MIN_MENUBAR_TRAY_SPACING_DIP, MonitorWindowMode,
};

use crate::multi_monitor::resolve_menubar_backdrop_mode_with_frosted;

use super::types::ShellRuntime;

impl ShellRuntime {
    /// Returns the live Liquid Glass edge refraction intensity percentage (`0..=150`).
    #[inline]
    pub fn glass_refraction_strength(&self) -> u32 {
        self.shell_prefs
            .glass_refraction_strength
            .load(Ordering::Acquire)
            .clamp(MIN_GLASS_REFRACTION_STRENGTH, MAX_GLASS_REFRACTION_STRENGTH)
    }

    /// Persists and applies a new Liquid Glass edge refraction intensity percentage (`0..=150`).
    pub fn set_glass_refraction_strength(&self, strength: u32) {
        let clamped = strength.clamp(MIN_GLASS_REFRACTION_STRENGTH, MAX_GLASS_REFRACTION_STRENGTH);
        self.shell_prefs
            .glass_refraction_strength
            .store(clamped, Ordering::Release);
        let _ = self.persist_settings_mutation("glass_refraction_strength", |store| {
            store.set_glass_refraction_strength(clamped)
        });
        self.sync_visual_appearance_to_surfaces();
    }

    /// Returns horizontal System Tray icon spacing in DIPs (`1..=14`).
    #[inline]
    pub fn menubar_tray_spacing_dip(&self) -> u32 {
        self.shell_prefs
            .menubar_tray_spacing_dip
            .load(Ordering::Acquire)
            .clamp(MIN_MENUBAR_TRAY_SPACING_DIP, MAX_MENUBAR_TRAY_SPACING_DIP)
    }

    /// Persists and applies horizontal System Tray icon spacing (`1..=14 DIP`) across all MenuBars.
    pub fn set_menubar_tray_spacing_dip(&self, spacing_dip: u32) {
        let clamped = spacing_dip.clamp(MIN_MENUBAR_TRAY_SPACING_DIP, MAX_MENUBAR_TRAY_SPACING_DIP);
        self.shell_prefs
            .menubar_tray_spacing_dip
            .store(clamped, Ordering::Release);
        let _ = self.persist_settings_mutation("menubar_tray_spacing_dip", |store| {
            store.set_menubar_tray_spacing_dip(clamped)
        });
        self.sync_menubar_preferences_to_bars();
    }

    /// Returns whether hovering System Tray icons renders a hover focus highlight (`true` by default).
    #[inline]
    pub fn menubar_tray_hover_bg(&self) -> bool {
        self.shell_prefs
            .menubar_tray_hover_bg
            .load(Ordering::Acquire)
    }

    /// Persists and toggles rounded hover background pills behind System Tray icons across all MenuBars.
    pub fn set_menubar_tray_hover_bg(&self, enabled: bool) {
        self.shell_prefs
            .menubar_tray_hover_bg
            .store(enabled, Ordering::Release);
        let _ = self.persist_settings_mutation("menubar_tray_hover_bg", |store| {
            store.set_menubar_tray_hover_bg(enabled)
        });
        self.sync_menubar_preferences_to_bars();
    }

    /// Returns whether MenuBar always uses the frosted/glass bar instead of Tahoe transparent mode.
    #[inline]
    pub fn menubar_frosted_bar(&self) -> bool {
        self.shell_prefs.menubar_frosted_bar.load(Ordering::Acquire)
    }

    /// Persists and applies the MenuBar always-frosted bar preference across all monitors.
    pub fn set_menubar_frosted_bar(&self, frosted: bool) {
        let prev = self
            .shell_prefs
            .menubar_frosted_bar
            .swap(frosted, Ordering::AcqRel);
        let _ = self.persist_settings_mutation("menubar_frosted_bar", |store| {
            store.set_menubar_frosted_bar(frosted)
        });
        if prev != frosted {
            shell_win32::log_event("settings", format!("menubar_frosted_bar={frosted}"));
        }
        self.sync_menubar_preferences_to_bars();
        self.mark_window_event_dirty();
        self.notify_autohide_poller();
    }

    /// Returns whether Launchpad uses the classic fullscreen paged grid (`true`) or compact card (`false`).
    #[inline]
    pub fn launchpad_fullscreen(&self) -> bool {
        self.shell_prefs
            .launchpad_fullscreen
            .load(Ordering::Acquire)
    }

    /// Persists and updates Launchpad presentation mode (`true` = fullscreen, `false` = compact).
    pub fn set_launchpad_fullscreen(&self, fullscreen: bool) {
        self.shell_prefs
            .launchpad_fullscreen
            .store(fullscreen, Ordering::Release);
        let _ = self.persist_settings_mutation("launchpad_fullscreen", |store| {
            store.set_launchpad_fullscreen(fullscreen)
        });
    }

    /// Returns configured fullscreen Launchpad grid column count (`5..=9`).
    #[inline]
    pub fn launchpad_columns(&self) -> u32 {
        u32::from(self.shell_prefs.launchpad_columns.load(Ordering::Acquire))
            .clamp(MIN_LAUNCHPAD_COLUMNS, MAX_LAUNCHPAD_COLUMNS)
    }

    /// Returns configured fullscreen Launchpad grid row count (`3..=6`).
    #[inline]
    pub fn launchpad_rows(&self) -> u32 {
        u32::from(self.shell_prefs.launchpad_rows.load(Ordering::Acquire))
            .clamp(MIN_LAUNCHPAD_ROWS, MAX_LAUNCHPAD_ROWS)
    }

    /// Persists and updates fullscreen Launchpad grid `(columns, rows)`.
    pub fn set_launchpad_grid(&self, columns: u32, rows: u32) {
        let cols = columns.clamp(MIN_LAUNCHPAD_COLUMNS, MAX_LAUNCHPAD_COLUMNS);
        let rws = rows.clamp(MIN_LAUNCHPAD_ROWS, MAX_LAUNCHPAD_ROWS);
        self.shell_prefs
            .launchpad_columns
            .store(cols as u8, Ordering::Release);
        self.shell_prefs
            .launchpad_rows
            .store(rws as u8, Ordering::Release);
        let _ = self.persist_settings_mutation("launchpad grid", |store| {
            store.set_launchpad_grid(cols, rws)
        });
    }

    /// Returns whether Game Mode keeps MenuBar, Dock, and Home Indicator hidden without edge-peek
    /// while a fullscreen game/app holds foreground focus.
    #[inline]
    pub fn game_mode_enabled(&self) -> bool {
        self.shell_prefs.game_mode.load(Ordering::Acquire)
    }

    /// Persists and applies the Game Mode preference immediately, waking the autohide/fullscreen
    /// poller to enforce or release surface locks.
    pub fn set_game_mode(&self, enabled: bool) {
        let prev = self.shell_prefs.game_mode.swap(enabled, Ordering::AcqRel);
        let _ = self.persist_settings_mutation("game_mode", |store| store.set_game_mode(enabled));
        if prev != enabled {
            shell_win32::log_event("settings", format!("game_mode={enabled}"));
        }
        self.mark_window_event_dirty();
        self.notify_autohide_poller();
        self.sync_settings_window_state();
    }

    /// Resets shell preferences back to defaults while preserving the active UI language,
    /// then reapplies everything live across all windows.
    pub fn reset_shell_preferences_to_defaults(&self) {
        let Some(next_settings) = self.persist_settings_mutation("reset shell settings", |store| {
            store.reset_to_defaults_preserving_language()?;
            Ok(store.settings().clone())
        }) else {
            return;
        };
        shell_win32::log_event("settings", "reset_defaults");
        self.apply_live_dock_settings_from_struct(&next_settings);
        self.sync_visual_appearance_to_surfaces();
        self.sync_settings_window_state();
    }

    /// Broadcasts MenuBar tray spacing, hover background flag, and forced frosted-bar backdrop mode
    /// across both the primary MenuBar and all live secondary monitor MenuBars.
    pub fn sync_menubar_preferences_to_bars(&self) {
        let gap_dip = self.menubar_tray_spacing_dip() as f32;
        let hover_bg = self.menubar_tray_hover_bg();
        let frosted_bar = self.menubar_frosted_bar();
        let reduce_transparency = self.effective_reduce_transparency();
        let primary_hmon = self.primary_monitor_id();
        let primary_mode = if primary_hmon != 0 {
            self.monitor_window_mode(primary_hmon)
        } else {
            MonitorWindowMode::NormalFloating
        };
        let primary_backdrop = resolve_menubar_backdrop_mode_with_frosted(
            primary_mode,
            primary_mode,
            reduce_transparency,
            frosted_bar,
        );

        self.menubar_handle.update_if(move |state, _| {
            let mut changed = false;
            if (state.effective_tray_item_gap_dip() - gap_dip).abs() > 1e-3 {
                state.set_tray_item_gap_dip(gap_dip);
                changed = true;
            }
            if state.tray_hover_bg != hover_bg {
                state.set_tray_hover_bg(hover_bg);
                changed = true;
            }
            if state.backdrop_mode != primary_backdrop {
                state.backdrop_mode = primary_backdrop;
                changed = true;
            }
            changed
        });
        for (sec_hmon, handle, wake, _) in self.snapshot_secondary_menubar_handles() {
            let sec_mode = self.monitor_window_mode(sec_hmon);
            let sec_backdrop = resolve_menubar_backdrop_mode_with_frosted(
                primary_mode,
                sec_mode,
                reduce_transparency,
                frosted_bar,
            );
            handle.update_if(move |state, _| {
                let mut changed = false;
                if (state.effective_tray_item_gap_dip() - gap_dip).abs() > 1e-3 {
                    state.set_tray_item_gap_dip(gap_dip);
                    changed = true;
                }
                if state.tray_hover_bg != hover_bg {
                    state.set_tray_hover_bg(hover_bg);
                    changed = true;
                }
                if state.backdrop_mode != sec_backdrop {
                    state.backdrop_mode = sec_backdrop;
                    changed = true;
                }
                changed
            });
            wake();
        }
        self.sync_settings_window_state();
        self.wake_menubar_surface();
    }
}

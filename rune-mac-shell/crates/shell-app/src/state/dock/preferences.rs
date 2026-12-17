//! Dock layout/behavior preferences, live settings synchronization, and layout reconfiguration.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use shell_win32::{
    MAX_DOCK_ICON_SIZE_DIP, MAX_DOCK_MAGNIFY_PERCENT, MIN_DOCK_ICON_SIZE_DIP,
    MIN_DOCK_MAGNIFY_PERCENT, ShellSettings,
};

use super::drag_and_pins::sync_apps_launcher_pin;
use super::hit_test::write_dock_live_hit_snapshot;
use crate::state::runtime::ShellRuntime;

impl ShellRuntime {
    #[inline]
    pub fn show_recents_enabled(&self) -> bool {
        self.show_recents.load(Ordering::Acquire)
    }

    #[inline]
    pub fn downloads_stack_enabled(&self) -> bool {
        self.downloads_stack.load(Ordering::Acquire)
    }

    pub fn downloads_folder_override(&self) -> Option<String> {
        self.downloads_folder
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    #[inline]
    pub fn icon_tiles_enabled(&self) -> bool {
        self.icon_tiles.load(Ordering::Acquire)
    }

    #[inline]
    pub fn dock_icon_size_dip(&self) -> u32 {
        self.dock_icon_size_dip
            .load(Ordering::Acquire)
            .clamp(MIN_DOCK_ICON_SIZE_DIP, MAX_DOCK_ICON_SIZE_DIP)
    }

    #[inline]
    pub fn dock_magnify_percent(&self) -> u32 {
        self.dock_magnify_percent
            .load(Ordering::Acquire)
            .clamp(MIN_DOCK_MAGNIFY_PERCENT, MAX_DOCK_MAGNIFY_PERCENT)
    }

    #[allow(dead_code)]
    #[inline]
    pub fn use_dark_running_dots(&self) -> bool {
        self.use_dark_running_dots.load(Ordering::Acquire)
    }

    #[inline]
    pub fn dodge_maximized_enabled(&self) -> bool {
        self.dodge_maximized_enabled.load(Ordering::Acquire)
    }

    /// Updates Smart Dodge for maximized windows, persists to `settings.json`, and wakes the
    /// autohide poller immediately so an open maximized window reflects the change right away.
    pub fn set_dodge_maximized(&self, enabled: bool) {
        let prev = self.dodge_maximized_enabled.swap(enabled, Ordering::AcqRel);
        let _ = self.persist_settings_mutation("dodge_maximized", |store| {
            store.set_dodge_maximized(enabled)
        });
        if prev != enabled {
            shell_win32::log_event("settings", format!("dodge_maximized={enabled}"));
            self.notify_autohide_poller();
        }
    }

    /// Single source of truth for whether maximized / bottom-snapped windows on the Dock monitor
    /// should trigger Smart Dodge. Automatically disabled when the Dock already reserves a
    /// dedicated bottom work area so maximized windows never overlap the Dock.
    #[inline]
    pub fn effective_dock_smart_dodge(&self, policy: shell_ui::MaximizedDockPolicy) -> bool {
        self.dodge_maximized_enabled()
            && !self.reserve_dock_workarea()
            && policy == shell_ui::MaximizedDockPolicy::SmartDodge
    }

    /// Toggles Recent Apps display, persists to `settings.json`, and updates the Dock immediately.
    pub fn set_show_recents(&self, enabled: bool) {
        self.show_recents.store(enabled, Ordering::Release);
        let _ = self.persist_settings_mutation("show_recents", |store| {
            store.set_show_recents(enabled)
        });
        self.rebuild_and_push_dock_items();
    }

    /// Toggles Downloads Stack visibility left of Recycle Bin, persists to `settings.json`, and
    /// updates layout / `DockState` immediately.
    pub fn set_downloads_stack_enabled(&self, enabled: bool) {
        self.downloads_stack.store(enabled, Ordering::Release);
        let _ = self.persist_settings_mutation("downloads_stack", |store| {
            store.set_downloads_stack(enabled)
        });
        self.apply_dock_layout_preferences_now();
    }

    /// Toggles offline `n = 4.0` squircle icon tile normalization, persists to `settings.json`,
    /// invalidates all cached Dock icon textures, and hot-reloads them immediately.
    pub fn set_icon_tiles_enabled(&self, enabled: bool) {
        let prev = self.icon_tiles.swap(enabled, Ordering::AcqRel);
        let _ = self.persist_settings_mutation("icon_tiles", |store| {
            store.set_icon_tiles(enabled)
        });
        if prev != enabled {
            self.icon_store.invalidate_all_dock_icons();
            self.rebuild_and_push_dock_items();
        }
    }

    /// Updates configured resting Dock icon size (`32..=72 DIP`), persists to `settings.json`, and
    /// reconfigures `ShellWindowLayout`, `DockState`, `HostBackdropController`, and hit regions live.
    pub fn set_dock_icon_size_dip(&self, size_dip: u32) {
        let clamped = size_dip.clamp(MIN_DOCK_ICON_SIZE_DIP, MAX_DOCK_ICON_SIZE_DIP);
        self.dock_icon_size_dip.store(clamped, Ordering::Release);
        let _ = self.persist_settings_mutation("dock_icon_size_dip", |store| {
            store.set_dock_icon_size_dip(clamped)
        });
        self.apply_dock_layout_preferences_now();
    }

    /// Updates configured Dock hover magnification (`100..=200%`), persists to `settings.json`, and
    /// reconfigures `ShellWindowLayout` and `DockState` live.
    pub fn set_dock_magnify_percent(&self, percent: u32) {
        let clamped = percent.clamp(MIN_DOCK_MAGNIFY_PERCENT, MAX_DOCK_MAGNIFY_PERCENT);
        self.dock_magnify_percent.store(clamped, Ordering::Release);
        let _ = self.persist_settings_mutation("dock_magnify_percent", |store| {
            store.set_dock_magnify_percent(clamped)
        });
        self.apply_dock_layout_preferences_now();
    }

    /// Applies Shell preferences, appearance parameters, and menu bar toggles from a normalized
    /// [`ShellSettings`] snapshot.
    fn apply_shell_prefs_and_appearance(&self, norm: &ShellSettings) {
        self.genie_enabled
            .store(norm.genie_enabled, Ordering::Release);
        self.shell_prefs
            .window_animation_style
            .store(norm.window_animation_style.to_u8(), Ordering::Release);
        let prev_glass = self
            .shell_prefs
            .glass_effect_style
            .swap(norm.glass_effect_style.to_u8(), Ordering::AcqRel);
        let prev_blur = self
            .shell_prefs
            .glass_blur_strength
            .swap(norm.glass_blur_strength, Ordering::AcqRel);
        let prev_refract = self
            .shell_prefs
            .glass_refraction_strength
            .swap(norm.glass_refraction_strength, Ordering::AcqRel);
        let prev_tray_gap = self
            .shell_prefs
            .menubar_tray_spacing_dip
            .swap(norm.menubar_tray_spacing_dip, Ordering::AcqRel);
        let prev_tray_hover = self
            .shell_prefs
            .menubar_tray_hover_bg
            .swap(norm.menubar_tray_hover_bg, Ordering::AcqRel);
        let prev_frosted_bar = self
            .shell_prefs
            .menubar_frosted_bar
            .swap(norm.menubar_frosted_bar, Ordering::AcqRel);
        self.shell_prefs
            .launchpad_fullscreen
            .store(norm.launchpad_fullscreen, Ordering::Release);
        self.shell_prefs
            .launchpad_columns
            .store(norm.launchpad_columns as u8, Ordering::Release);
        self.shell_prefs
            .launchpad_rows
            .store(norm.launchpad_rows as u8, Ordering::Release);
        let prev_game_mode = self
            .shell_prefs
            .game_mode
            .swap(norm.game_mode, Ordering::AcqRel);
        if prev_game_mode != norm.game_mode {
            self.mark_window_event_dirty();
            self.notify_autohide_poller();
        }
        if let Some(client) = self.genie_client() {
            client.set_animation_style(norm.window_animation_style);
        }
        self.recompute_window_animations_disabled();
        if prev_glass != norm.glass_effect_style.to_u8()
            || prev_blur != norm.glass_blur_strength
            || prev_refract != norm.glass_refraction_strength
        {
            self.sync_visual_appearance_to_surfaces();
        }
        if prev_tray_gap != norm.menubar_tray_spacing_dip
            || prev_tray_hover != norm.menubar_tray_hover_bg
            || prev_frosted_bar != norm.menubar_frosted_bar
        {
            self.sync_menubar_preferences_to_bars();
        }
    }

    /// Applies an externally hot-reloaded [`ShellSettings`] v4 snapshot immediately across
    /// `ShellRuntime`, `ShellWindowLayout`, `UiIconStore`, and `DockState`.
    pub fn apply_live_dock_settings_from_struct(&self, settings: &ShellSettings) {
        let norm = settings.clone().normalized();
        let prev_tiles = self.icon_tiles.swap(norm.icon_tiles, Ordering::AcqRel);
        let prev_recents = self.show_recents.swap(norm.show_recents, Ordering::AcqRel);
        let prev_dl = self
            .downloads_stack
            .swap(norm.downloads_stack, Ordering::AcqRel);
        let prev_folder = {
            let mut guard = self
                .downloads_folder
                .write()
                .unwrap_or_else(|e| e.into_inner());
            let prev = guard.clone();
            *guard = norm.downloads_folder.clone();
            prev
        };
        let prev_size = self
            .dock_icon_size_dip
            .swap(norm.dock_icon_size_dip, Ordering::AcqRel);
        let prev_mag = self
            .dock_magnify_percent
            .swap(norm.dock_magnify_percent, Ordering::AcqRel);
        let prev_apps_pin = self
            .show_apps_launcher
            .swap(norm.show_apps_launcher, Ordering::AcqRel);
        let prev_separate_spaces = self
            .separate_spaces
            .swap(norm.separate_spaces, Ordering::AcqRel);
        let prev_dock_pos = {
            let mut guard = self
                .dock_position
                .write()
                .unwrap_or_else(|e| e.into_inner());
            let prev = *guard;
            *guard = norm.dock_position;
            prev
        };
        let prev_dock_auto_hide = self
            .dock_auto_hide_enabled
            .swap(norm.dock_auto_hide, Ordering::AcqRel);
        let prev_reserve_top = self
            .workarea_state
            .reserve_menubar_workarea
            .swap(norm.reserve_menubar_workarea, Ordering::AcqRel);
        let prev_reserve_dock = self
            .workarea_state
            .reserve_dock_workarea
            .swap(norm.reserve_dock_workarea, Ordering::AcqRel);
        let prev_dodge_maximized = self
            .dodge_maximized_enabled
            .swap(norm.dodge_maximized, Ordering::AcqRel);
        self.apply_shell_prefs_and_appearance(&norm);

        if prev_apps_pin != norm.show_apps_launcher {
            let locale = self.locale();
            let pin_changed = {
                let mut pins = self.pin_store.lock().unwrap_or_else(|e| e.into_inner());
                sync_apps_launcher_pin(&mut pins, norm.show_apps_launcher, locale)
            };
            if pin_changed {
                self.sync_raw_apps_from_pins();
                self.request_tracker_refresh(true);
            }
        }
        if prev_tiles != norm.icon_tiles {
            self.icon_store.invalidate_all_dock_icons();
        }
        if prev_tiles != norm.icon_tiles
            || prev_recents != norm.show_recents
            || prev_apps_pin != norm.show_apps_launcher
        {
            self.rebuild_and_push_dock_items();
        }
        if prev_dl != norm.downloads_stack
            || prev_folder != norm.downloads_folder
            || prev_size != norm.dock_icon_size_dip
            || prev_mag != norm.dock_magnify_percent
        {
            self.apply_dock_layout_preferences_now();
        }
        if prev_separate_spaces != norm.separate_spaces || prev_dock_pos != norm.dock_position {
            self.mark_display_dirty();
            self.schedule_multi_monitor_reconcile_immediate();
        }
        if prev_dock_auto_hide != norm.dock_auto_hide
            || prev_reserve_top != norm.reserve_menubar_workarea
            || prev_reserve_dock != norm.reserve_dock_workarea
        {
            self.request_workarea_setup_if_active();
        }
        if prev_dock_auto_hide != norm.dock_auto_hide
            || prev_reserve_dock != norm.reserve_dock_workarea
            || prev_dodge_maximized != norm.dodge_maximized
        {
            self.notify_autohide_poller();
        }
        self.sync_settings_window_state();
    }

    /// Recomputes `ShellWindowLayout` for the current `DockLayoutConfig` (size, magnification,
    /// Downloads Stack, pinned divider), reconfigures the Dock HWND & `HostBackdrop` on the UI
    /// thread if size changed (synchronously in headless unit tests), and pushes updated
    /// sizing/Downloads Stack state into `DockState`.
    pub fn apply_dock_layout_preferences_now(&self) {
        let entries = self
            .dock_entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let cfg = self.current_dock_layout_config(&entries);
        let cur_layout = self.current_dock_layout();
        let next_layout = cur_layout.with_dock_layout_config(entries.len(), cfg);
        let window_changed = next_layout.dock_size_px != cur_layout.dock_size_px
            || next_layout.dock_pos_px != cur_layout.dock_pos_px;
        self.update_active_dock_layout(self.active_dock_monitor(), next_layout);
        let reconfigure_cb = if window_changed {
            self.dock_layout_reconfigure_cb
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .cloned()
        } else {
            None
        };
        if self.is_headless
            && let Some(ref cb) = reconfigure_cb
        {
            cb(next_layout);
        }
        let ui_reconfigure_cb = if self.is_headless {
            None
        } else {
            reconfigure_cb
        };

        let dl_view = self.build_current_downloads_stack_view();
        let base_icon_dip = cfg.base_icon_dip;
        let max_scale = cfg.max_scale;
        let mw = next_layout.monitor_width_dip();
        let (dw, dh) = next_layout.dock_size_dip;
        let live_hit = Arc::clone(&self.dock_live_hit);
        let pill_h_bits = Arc::clone(&self.dock_pill_height_dip_bits);
        self.dock_handle.update(move |state, _| {
            state.set_monitor_width_dip(mw);
            state.set_base_icon_size_dip(base_icon_dip);
            state.set_max_scale(max_scale);
            state.set_downloads_stack(dl_view);
            state.set_window_size(dw, dh);
            write_dock_live_hit_snapshot(&live_hit, &pill_h_bits, state);
        });
        if let Some(cb) = ui_reconfigure_cb {
            cb(next_layout);
        }
        if next_layout.dock_resting_bar_height_px() != cur_layout.dock_resting_bar_height_px()
            && self.reserve_dock_workarea()
            && !self.dock_auto_hide_enabled.load(Ordering::Acquire)
        {
            self.request_workarea_setup_if_active();
        }
        self.wake_dock_surface();
    }
}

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

    /// Toggles Recent Apps display, persists to `settings.json`, and updates the Dock immediately.
    pub fn set_show_recents(&self, enabled: bool) {
        self.show_recents.store(enabled, Ordering::Release);
        if !self.is_headless
            && let Ok(mut store) = self.settings_store.lock()
            && let Err(err) = store.set_show_recents(enabled)
        {
            eprintln!("[shell-app] ShellSettingsStore::set_show_recents failed: {err}");
        }
        self.record_self_settings_write();
        self.rebuild_and_push_dock_items();
    }

    /// Toggles Downloads Stack visibility left of Recycle Bin, persists to `settings.json`, and
    /// updates layout / `DockState` immediately.
    pub fn set_downloads_stack_enabled(&self, enabled: bool) {
        self.downloads_stack.store(enabled, Ordering::Release);
        if !self.is_headless
            && let Ok(mut store) = self.settings_store.lock()
            && let Err(err) = store.set_downloads_stack(enabled)
        {
            eprintln!("[shell-app] ShellSettingsStore::set_downloads_stack failed: {err}");
        }
        self.record_self_settings_write();
        self.apply_dock_layout_preferences_now();
    }

    /// Toggles offline `n = 4.0` squircle icon tile normalization, persists to `settings.json`,
    /// invalidates all cached Dock icon textures, and hot-reloads them immediately.
    pub fn set_icon_tiles_enabled(&self, enabled: bool) {
        let prev = self.icon_tiles.swap(enabled, Ordering::AcqRel);
        if !self.is_headless
            && let Ok(mut store) = self.settings_store.lock()
            && let Err(err) = store.set_icon_tiles(enabled)
        {
            eprintln!("[shell-app] ShellSettingsStore::set_icon_tiles failed: {err}");
        }
        self.record_self_settings_write();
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
        if !self.is_headless
            && let Ok(mut store) = self.settings_store.lock()
            && let Err(err) = store.set_dock_icon_size_dip(clamped)
        {
            eprintln!("[shell-app] ShellSettingsStore::set_dock_icon_size_dip failed: {err}");
        }
        self.record_self_settings_write();
        self.apply_dock_layout_preferences_now();
    }

    /// Updates configured Dock hover magnification (`100..=200%`), persists to `settings.json`, and
    /// reconfigures `ShellWindowLayout` and `DockState` live.
    pub fn set_dock_magnify_percent(&self, percent: u32) {
        let clamped = percent.clamp(MIN_DOCK_MAGNIFY_PERCENT, MAX_DOCK_MAGNIFY_PERCENT);
        self.dock_magnify_percent.store(clamped, Ordering::Release);
        if !self.is_headless
            && let Ok(mut store) = self.settings_store.lock()
            && let Err(err) = store.set_dock_magnify_percent(clamped)
        {
            eprintln!("[shell-app] ShellSettingsStore::set_dock_magnify_percent failed: {err}");
        }
        self.record_self_settings_write();
        self.apply_dock_layout_preferences_now();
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
        self.dock_auto_hide_enabled
            .store(norm.dock_auto_hide, Ordering::Release);
        self.dodge_maximized_enabled
            .store(norm.dodge_maximized, Ordering::Release);
        self.genie_enabled
            .store(norm.genie_enabled, Ordering::Release);
        self.recompute_window_animations_disabled();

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
        self.wake_dock_surface();
    }
}

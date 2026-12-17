//! Global Settings window handle coordination, open trigger, and live state sync.

use std::sync::atomic::Ordering;

use rune::AppHandle;
use shell_ui::SettingsWindowState;
use shell_win32::MonitorMetrics;

use crate::state::runtime::{AppsLauncherToggleFn, ShellRuntime, SurfaceWakeFn};

impl ShellRuntime {
    /// Binds the dedicated `"settings"` Rune `AppHandle<SettingsWindowState>` once constructed.
    #[allow(dead_code)]
    pub fn set_settings_handle(&self, handle: AppHandle<SettingsWindowState>) {
        *self
            .settings_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(handle);
    }

    /// Installs the UI-thread callback opening the global Settings window on an optional monitor.
    #[allow(dead_code)]
    pub fn set_settings_open_callback(&self, cb: AppsLauncherToggleFn) {
        *self
            .settings_open_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(cb);
    }

    /// Opens or focuses the global Settings window on `monitor`.
    pub fn open_settings_window(&self, monitor: Option<MonitorMetrics>) {
        let cb = self
            .settings_open_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .cloned();
        if let Some(cb) = cb {
            cb(monitor);
        }
    }

    /// Registers MenuBar/Popover callbacks that export the full diagnostic bundle or copy the
    /// redacted GitHub Issue Markdown summary.
    #[allow(dead_code)]
    pub fn set_issue_diagnostics_callbacks(
        &self,
        export_cb: SurfaceWakeFn,
        copy_cb: SurfaceWakeFn,
    ) {
        *self
            .core_callbacks
            .issue_log_export_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(export_cb);
        *self
            .core_callbacks
            .issue_summary_copy_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(copy_cb);
    }

    /// Triggers the registered asynchronous diagnostic bundle export and Explorer reveal action.
    pub fn trigger_issue_log_export(&self) {
        let cb = self
            .core_callbacks
            .issue_log_export_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(cb) = cb {
            cb();
        }
    }

    /// Triggers the registered asynchronous redacted GitHub Issue summary clipboard copy action.
    pub fn trigger_issue_summary_copy(&self) {
        let cb = self
            .core_callbacks
            .issue_summary_copy_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(cb) = cb {
            cb();
        }
    }

    /// Registers the active Settings HWND in `own_hwnds` so Stage Manager skips our own dialog.
    #[inline]
    pub fn set_settings_hwnd(&self, hwnd: isize) {
        let prev = self
            .core_flags
            .settings_hwnd
            .swap(hwnd, Ordering::AcqRel);
        if prev != 0 && prev != hwnd {
            self.unregister_own_hwnd(prev);
        }
        self.register_own_hwnd(hwnd);
    }

    /// Returns the live Win32 `HWND` of the Settings window (`0` when released/unopened).
    #[inline]
    pub fn settings_hwnd(&self) -> isize {
        self.core_flags.settings_hwnd.load(Ordering::Acquire)
    }

    /// Queues a state update onto the `"settings"` Rune window handle if bound.
    pub fn update_settings_window<F>(&self, f: F)
    where
        F: FnOnce(&mut SettingsWindowState) + Send + 'static,
    {
        let handle = self
            .settings_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(h) = handle {
            h.update(move |state, _| f(state));
        }
    }

    /// Updates the transient diagnostics action status banner displayed in the Settings sidebar footer.
    pub fn set_settings_diag_status(&self, msg: Option<String>) {
        self.update_settings_window(move |st| st.diag_status_text = msg);
    }

    #[allow(dead_code)]
    pub fn open_settings_window_raw(&self) {
        if let Some(h) = self
            .settings_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            h.open();
        }
    }

    #[allow(dead_code)]
    pub fn open_settings_window_at(&self, pos_px: (i32, i32)) {
        if let Some(h) = self
            .settings_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            h.set_position(pos_px);
            h.open();
        }
    }

    #[allow(dead_code)]
    pub fn hide_settings_window_raw(&self) {
        if let Some(h) = self
            .settings_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            h.hide();
        }
    }

    /// Pushes every live setting on [`ShellRuntime`] into `SettingsWindowState`.
    pub fn sync_settings_window_state(&self) {
        let dark = self.effective_dark_theme();
        let reduce_transparency = self.effective_reduce_transparency();
        let reduce_motion = self.effective_reduce_motion();
        let locale = self.locale();
        let glass_style = crate::state::win32_to_ui_glass_style(self.glass_effect_style());
        let blur_strength = self.glass_blur_strength();
        let refraction_strength = self.glass_refraction_strength();
        let window_anim = crate::state::win32_to_ui_anim_style(self.window_animation_style());
        let dock_auto_hide = self.dock_auto_hide_enabled.load(Ordering::Acquire);
        let dodge_maximized = self.dodge_maximized_enabled();
        let dock_icon_size = self.dock_icon_size_dip();
        let dock_magnify = self.dock_magnify_percent();
        let show_recents = self.show_recents_enabled();
        let downloads_stack = self.downloads_stack_enabled();
        let show_apps_launcher = self.show_apps_launcher_enabled();
        let icon_tiles = self.icon_tiles_enabled();
        let separate_spaces = self.separate_spaces_enabled();
        let tray_spacing = self.menubar_tray_spacing_dip();
        let tray_hover_bg = self.menubar_tray_hover_bg();
        let frosted_bar = self.menubar_frosted_bar();
        let launchpad_fullscreen = self.launchpad_fullscreen();
        let launchpad_columns = self.launchpad_columns();
        let launchpad_rows = self.launchpad_rows();
        let reserve_menubar = self.reserve_menubar_workarea();
        let reserve_dock = self.reserve_dock_workarea();
        let stage_manager_enabled = self
            .stage_manager_handle()
            .is_some_and(|sm| sm.current_config().enabled);
        let desktop_icons_visible = self.desktop_icons_visible.load(Ordering::Acquire);
        let desktop_widgets_visible = self
            .widget_summary
            .read()
            .map(|w| w.show_desktop_widgets)
            .unwrap_or(true);
        let game_mode = self.game_mode_enabled();

        self.update_settings_window(move |st| {
            st.dark = dark;
            st.reduce_transparency = reduce_transparency;
            st.reduce_motion = reduce_motion;
            st.locale = locale;
            st.glass_effect_style = glass_style;
            st.glass_blur_strength = blur_strength;
            st.glass_refraction_strength = refraction_strength;
            st.window_animation_style = window_anim;
            st.dock_auto_hide = dock_auto_hide;
            st.dodge_maximized = dodge_maximized;
            st.dock_icon_size_dip = dock_icon_size;
            st.dock_magnify_percent = dock_magnify;
            st.show_recents = show_recents;
            st.downloads_stack = downloads_stack;
            st.show_apps_launcher = show_apps_launcher;
            st.icon_tiles = icon_tiles;
            st.separate_spaces = separate_spaces;
            st.menubar_tray_spacing_dip = tray_spacing;
            st.menubar_tray_hover_bg = tray_hover_bg;
            st.menubar_frosted_bar = frosted_bar;
            st.launchpad_fullscreen = launchpad_fullscreen;
            st.launchpad_columns = launchpad_columns;
            st.launchpad_rows = launchpad_rows;
            st.reserve_menubar_workarea = reserve_menubar;
            st.reserve_dock_workarea = reserve_dock;
            st.stage_manager_enabled = stage_manager_enabled;
            st.desktop_icons_visible = desktop_icons_visible;
            st.desktop_widgets_visible = desktop_widgets_visible;
            st.game_mode = game_mode;
        });
    }
}

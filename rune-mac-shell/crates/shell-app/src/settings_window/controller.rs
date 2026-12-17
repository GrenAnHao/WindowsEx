//! Controller and live callback wiring for the global Settings window.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use rune::WindowHandle;
use shell_compositor::{HostBackdropController, MenuSurfaceSubclass};
use shell_ui::{GlassEffectStyle, SettingsWindowCallbacks, UiLocale, WindowAnimationStyle};
use shell_win32::{MonitorMetrics, set_desktop_icons_visible};

use crate::popovers::{PopoverController, apply_locale_everywhere};
use crate::spotlight::SpotlightController;
use crate::state::{ShellRuntime, ui_to_win32_anim_style, ui_to_win32_glass_style};
use crate::watchdog::{UiStage, enter_ui_stage};

/// Live controller managing lifecycle, monitor placement, and backdrop for the Settings window.
pub struct SettingsWindowController {
    pub(super) window_handle: Option<WindowHandle>,
    pub(super) hwnd: isize,
    pub(super) dpi_scale: f32,
    pub(super) surface_subclass: Option<MenuSurfaceSubclass>,
    pub(super) backdrop: Option<HostBackdropController>,
    pub(super) is_open: bool,
    pub(super) is_open_flag: Arc<AtomicBool>,
    pub(super) reduce_transparency: bool,
    pub(super) release_on_close: bool,
    pub(super) pending_open: bool,
    pub(super) target_monitor: Option<MonitorMetrics>,
}

impl SettingsWindowController {
    pub fn new(release_on_close: bool) -> Self {
        Self {
            window_handle: None,
            hwnd: 0,
            dpi_scale: 1.0,
            surface_subclass: None,
            backdrop: None,
            is_open: false,
            is_open_flag: Arc::new(AtomicBool::new(false)),
            reduce_transparency: false,
            release_on_close,
            pending_open: false,
            target_monitor: None,
        }
    }

    #[allow(dead_code)]
    pub fn is_open(&self) -> bool {
        self.is_open
    }

    pub(super) fn set_open_state(&mut self, open: bool) {
        self.is_open = open;
        self.is_open_flag.store(open, Ordering::Release);
    }

    pub(super) fn resolved_monitor(&self, runtime: &ShellRuntime) -> MonitorMetrics {
        self.target_monitor
            .unwrap_or_else(|| runtime.current_dock_monitor_metrics())
    }

    /// Opens or brings to front the global Settings window on `monitor`.
    pub fn open(
        &mut self,
        monitor: Option<MonitorMetrics>,
        runtime: &Arc<ShellRuntime>,
        popovers: &Arc<Mutex<PopoverController>>,
    ) {
        let _stage = enter_ui_stage(UiStage::SpotlightToggle);
        if self.hwnd == 0 && !self.release_on_close {
            return;
        }
        if let Ok(mut pop) = popovers.lock() {
            pop.close(runtime);
        }
        if monitor.is_some() {
            self.target_monitor = monitor;
        }
        self.reduce_transparency = runtime.effective_backdrop_disabled();
        if let (Some(bd), Some(style)) = (
            self.backdrop.as_mut(),
            runtime.resolved_backdrop_style(shell_compositor::BackdropStyle::popover()),
        ) {
            let _ = bd.set_style(style);
        }
        runtime.set_settings_diag_status(None);
        runtime.sync_settings_window_state();
        self.show_or_request_open(runtime);
    }

    /// Closes and GPU-releases the Settings window.
    pub fn close(&mut self, runtime: &ShellRuntime) {
        let _stage = enter_ui_stage(UiStage::SpotlightToggle);
        self.pending_open = false;
        if !self.is_open {
            return;
        }
        self.set_open_state(false);
        self.hide_and_release_native(runtime);
    }
}

/// Builds live [`SettingsWindowCallbacks`] reading/updating [`ShellRuntime`] and persisting changes.
pub fn build_settings_window_callbacks(
    runtime: Arc<ShellRuntime>,
    settings_ctrl: Arc<Mutex<SettingsWindowController>>,
    popovers: Arc<Mutex<PopoverController>>,
    spotlight: Arc<Mutex<SpotlightController>>,
) -> SettingsWindowCallbacks {
    let mut cb = SettingsWindowCallbacks::default();
    wire_chrome_callbacks(&mut cb, &runtime, &settings_ctrl);
    wire_appearance_callbacks(&mut cb, &runtime, &popovers, &spotlight);
    wire_dock_and_menubar_callbacks(&mut cb, &runtime);
    wire_launchpad_and_workspace_callbacks(&mut cb, &runtime);
    cb
}

fn wire_chrome_callbacks(
    cb: &mut SettingsWindowCallbacks,
    runtime: &Arc<ShellRuntime>,
    settings_ctrl: &Arc<Mutex<SettingsWindowController>>,
) {
    let rt_close = Arc::clone(runtime);
    let ctrl_close = Arc::clone(settings_ctrl);
    cb.on_close = Some(Arc::new(move || {
        if let Ok(mut ctrl) = ctrl_close.lock() {
            ctrl.close(&rt_close);
        }
    }));

    let ctrl_drag = Arc::clone(settings_ctrl);
    cb.on_drag_titlebar = Some(Arc::new(move || {
        if let Ok(ctrl) = ctrl_drag.lock() {
            ctrl.begin_titlebar_drag();
        }
    }));

    let rt_reset = Arc::clone(runtime);
    cb.on_reset_defaults = Some(Arc::new(move || {
        rt_reset.reset_shell_preferences_to_defaults();
    }));
}

fn wire_appearance_callbacks(
    cb: &mut SettingsWindowCallbacks,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
    spotlight: &Arc<Mutex<SpotlightController>>,
) {
    let rt_lang = Arc::clone(runtime);
    let pop_lang = Arc::clone(popovers);
    let sp_lang = Arc::clone(spotlight);
    cb.on_set_locale = Some(Arc::new(move |loc: UiLocale| {
        if rt_lang.locale() != loc {
            apply_locale_everywhere(loc, &rt_lang, &pop_lang, &sp_lang);
        }
        rt_lang.sync_settings_window_state();
    }));

    let rt_glass = Arc::clone(runtime);
    cb.on_set_glass_style = Some(Arc::new(move |style: GlassEffectStyle| {
        rt_glass.set_glass_effect_style(ui_to_win32_glass_style(style));
    }));

    let rt_blur = Arc::clone(runtime);
    cb.on_set_blur_strength = Some(Arc::new(move |strength: u32| {
        rt_blur.set_glass_blur_strength(strength);
    }));

    let rt_refr = Arc::clone(runtime);
    cb.on_set_refraction_strength = Some(Arc::new(move |strength: u32| {
        rt_refr.set_glass_refraction_strength(strength);
    }));

    let rt_anim = Arc::clone(runtime);
    cb.on_set_window_anim_style = Some(Arc::new(move |style: WindowAnimationStyle| {
        rt_anim.set_window_animation_style(ui_to_win32_anim_style(style));
        rt_anim.sync_settings_window_state();
    }));

    let rt_rm = Arc::clone(runtime);
    cb.on_toggle_reduce_motion = Some(Arc::new(move || {
        let _ = rt_rm.toggle_reduce_motion_override();
    }));
}

fn wire_dock_and_menubar_callbacks(cb: &mut SettingsWindowCallbacks, runtime: &Arc<ShellRuntime>) {
    let rt_ah = Arc::clone(runtime);
    cb.on_toggle_dock_autohide = Some(Arc::new(move || {
        let _ = rt_ah.toggle_dock_auto_hide();
        rt_ah.sync_settings_window_state();
    }));

    let rt_dm = Arc::clone(runtime);
    cb.on_toggle_dodge_maximized = Some(Arc::new(move || {
        rt_dm.set_dodge_maximized(!rt_dm.dodge_maximized_enabled());
        rt_dm.sync_settings_window_state();
    }));

    let rt_sz = Arc::clone(runtime);
    cb.on_set_dock_icon_size = Some(Arc::new(move |sz: u32| {
        rt_sz.set_dock_icon_size_dip(sz);
        rt_sz.sync_settings_window_state();
    }));

    let rt_mag = Arc::clone(runtime);
    cb.on_set_dock_magnify_percent = Some(Arc::new(move |pct: u32| {
        rt_mag.set_dock_magnify_percent(pct);
        rt_mag.sync_settings_window_state();
    }));

    let rt_rec = Arc::clone(runtime);
    cb.on_toggle_show_recents = Some(Arc::new(move || {
        rt_rec.set_show_recents(!rt_rec.show_recents_enabled());
        rt_rec.sync_settings_window_state();
    }));

    let rt_dl = Arc::clone(runtime);
    cb.on_toggle_downloads_stack = Some(Arc::new(move || {
        rt_dl.set_downloads_stack_enabled(!rt_dl.downloads_stack_enabled());
        rt_dl.sync_settings_window_state();
    }));

    let rt_lp = Arc::clone(runtime);
    cb.on_toggle_show_apps_launcher = Some(Arc::new(move || {
        rt_lp.set_show_apps_launcher(!rt_lp.show_apps_launcher_enabled());
        rt_lp.sync_settings_window_state();
    }));

    let rt_tiles = Arc::clone(runtime);
    cb.on_toggle_icon_tiles = Some(Arc::new(move || {
        rt_tiles.set_icon_tiles_enabled(!rt_tiles.icon_tiles_enabled());
        rt_tiles.sync_settings_window_state();
    }));

    let rt_sec = Arc::clone(runtime);
    cb.on_toggle_secondary_docks = Some(Arc::new(move || {
        rt_sec.set_separate_spaces_enabled(!rt_sec.separate_spaces_enabled());
        rt_sec.sync_settings_window_state();
    }));

    let rt_sp = Arc::clone(runtime);
    cb.on_set_tray_spacing_dip = Some(Arc::new(move |gap: u32| {
        rt_sp.set_menubar_tray_spacing_dip(gap);
    }));

    let rt_hv = Arc::clone(runtime);
    cb.on_toggle_tray_hover_bg = Some(Arc::new(move || {
        rt_hv.set_menubar_tray_hover_bg(!rt_hv.menubar_tray_hover_bg());
    }));

    let rt_fr = Arc::clone(runtime);
    cb.on_toggle_menubar_frosted_bar = Some(Arc::new(move || {
        rt_fr.set_menubar_frosted_bar(!rt_fr.menubar_frosted_bar());
    }));
}

fn wire_launchpad_and_workspace_callbacks(
    cb: &mut SettingsWindowCallbacks,
    runtime: &Arc<ShellRuntime>,
) {
    let rt_lpf = Arc::clone(runtime);
    cb.on_set_launchpad_fullscreen = Some(Arc::new(move |full: bool| {
        rt_lpf.set_launchpad_fullscreen(full);
        rt_lpf.sync_settings_window_state();
    }));

    let rt_lpg = Arc::clone(runtime);
    cb.on_set_launchpad_grid = Some(Arc::new(move |cols: u32, rows: u32| {
        rt_lpg.set_launchpad_grid(cols, rows);
        rt_lpg.sync_settings_window_state();
    }));

    let rt_rmb = Arc::clone(runtime);
    cb.on_toggle_reserve_menubar_workarea = Some(Arc::new(move || {
        rt_rmb.set_reserve_menubar_workarea(!rt_rmb.reserve_menubar_workarea());
        rt_rmb.sync_settings_window_state();
    }));

    let rt_rdk = Arc::clone(runtime);
    cb.on_toggle_reserve_dock_workarea = Some(Arc::new(move || {
        rt_rdk.set_reserve_dock_workarea(!rt_rdk.reserve_dock_workarea());
        rt_rdk.sync_settings_window_state();
    }));

    let rt_sm = Arc::clone(runtime);
    cb.on_toggle_stage_manager = Some(Arc::new(move || {
        if let Some(sm) = rt_sm.stage_manager_handle() {
            let mut cfg = sm.current_config();
            cfg.enabled = !cfg.enabled;
            sm.update_config(cfg);
        }
        rt_sm.sync_settings_window_state();
    }));

    let rt_di = Arc::clone(runtime);
    cb.on_toggle_desktop_icons = Some(Arc::new(move || {
        let cur = rt_di.desktop_icons_visible.load(Ordering::Acquire);
        let target = !cur;
        rt_di.desktop_icons_visible.store(target, Ordering::Release);
        rt_di.sync_settings_window_state();
        let rt = Arc::clone(&rt_di);
        crate::os_services::thread_pool::submit_mta(move || {
            match set_desktop_icons_visible(target) {
                Ok(now_vis) => rt.desktop_icons_visible.store(now_vis, Ordering::Release),
                Err(err) => {
                    eprintln!("[shell-app] Settings set_desktop_icons_visible failed: {err}");
                    rt.desktop_icons_visible.store(cur, Ordering::Release);
                }
            }
            rt.sync_settings_window_state();
        });
    }));

    let rt_dw = Arc::clone(runtime);
    cb.on_toggle_desktop_widgets = Some(Arc::new(move || {
        if let Some(ctrl_arc) = crate::widgets::resolve_widgets_controller(&rt_dw)
            && let Ok(mut ctrl) = ctrl_arc.lock()
        {
            ctrl.toggle_desktop_widgets(&rt_dw);
        }
        rt_dw.sync_settings_window_state();
    }));

    let rt_gm = Arc::clone(runtime);
    cb.on_toggle_game_mode = Some(Arc::new(move || {
        rt_gm.set_game_mode(!rt_gm.game_mode_enabled());
    }));

    let rt_exp = Arc::clone(runtime);
    cb.on_export_diagnostics = Some(Arc::new(move || {
        crate::diag_report::trigger_issue_log_export_async(&rt_exp);
    }));

    let rt_copy = Arc::clone(runtime);
    cb.on_copy_issue_summary = Some(Arc::new(move || {
        crate::diag_report::trigger_issue_summary_copy_async(&rt_copy);
    }));

    cb.on_open_log_folder = Some(Arc::new(move || {
        crate::os_services::thread_pool::submit_mta(move || {
            shell_win32::flush_shell_logger();
            let path = shell_win32::log_file_path();
            crate::diag_report::reveal_file_in_explorer(&path);
        });
    }));
}

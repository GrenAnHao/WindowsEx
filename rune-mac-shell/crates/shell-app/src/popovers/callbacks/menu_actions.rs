//! MenuBar, Window, Workspace, Recycle Bin, Downloads Stack, and Dock config action dispatch.

use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::thread;

use shell_ui::{
    DownloadsStackAction, ShellAction, UiLocale, parse_downloads_stack_action,
    parse_window_fan_action,
};
use shell_win32::{
    DesktopWindowPlacement, DockModifiers, MinAnimateSuppressor, MonitorMetrics,
    Win32WindowActionOps, capture_window_bgra, close_all_windows_for_app_hwnd, close_window,
    empty_recycle_bin, execute_dock_click, force_quit_app_by_hwnd, force_quit_window_process,
    lock_workstation, log_warn, minimize_all_windows_for_app_hwnd, minimize_window,
    open_computer_management, open_device_manager, open_disk_management, open_event_viewer,
    open_file_explorer, open_installed_apps, open_network_adapters_cpl, open_network_connections,
    open_path_safely, open_power_options, open_recycle_bin, open_run_dialog,
    open_system_about_settings, open_system_information, open_system_settings, open_task_manager,
    open_terminal, open_windows_search, resolve_downloads_folder, restart_system,
    set_desktop_icons_visible, shutdown_system, sign_out_user, sleep_system, toggle_show_desktop,
    toggle_window_topmost,
};

use crate::spotlight::SpotlightController;
use crate::state::ShellRuntime;

use super::super::control_center::apply_locale_everywhere;
use super::super::controller::PopoverController;
use super::super::window_fan::handle_window_fan_select_action;
use super::dock_actions::dispatch_dock_context_action;
use super::window_placement::animate_window_placement;

fn dispatch_shell_power_or_window_action(
    shell_action: &ShellAction,
    runtime: &Arc<ShellRuntime>,
) -> bool {
    match shell_action {
        ShellAction::OpenSystemInfo => {
            thread::spawn(|| {
                if let Err(err) = open_system_information() {
                    eprintln!("[shell-app] open_system_information failed: {err}");
                }
            });
        }
        ShellAction::LockScreen { .. } => {
            crate::os_services::thread_pool::submit_mta(|| {
                if let Err(err) = lock_workstation() {
                    eprintln!("[shell-app] lock_workstation failed: {err}");
                }
            });
        }
        ShellAction::Sleep { .. } => {
            crate::os_services::thread_pool::submit_mta(|| {
                if let Err(err) = sleep_system() {
                    eprintln!("[shell-app] sleep_system failed: {err}");
                }
            });
        }
        ShellAction::Restart { .. } => {
            thread::spawn(|| {
                if let Err(err) = restart_system() {
                    eprintln!("[shell-app] restart_system failed: {err}");
                }
            });
        }
        ShellAction::ShutDown { .. } => {
            thread::spawn(|| {
                if let Err(err) = shutdown_system() {
                    eprintln!("[shell-app] shutdown_system failed: {err}");
                }
            });
        }
        ShellAction::SignOut { .. } => {
            thread::spawn(|| {
                if let Err(err) = sign_out_user() {
                    eprintln!("[shell-app] sign_out_user failed: {err}");
                }
            });
        }
        ShellAction::CloseAllWindows { app_id: None } => {
            if let Some(hwnd) = runtime.active_foreground_target_hwnd() {
                crate::os_services::thread_pool::submit_mta(move || {
                    if let Err(err) = close_all_windows_for_app_hwnd(hwnd) {
                        eprintln!("[shell-app] close_all_windows_for_app_hwnd failed: {err}");
                    }
                });
            }
        }
        ShellAction::MinimizeAllWindows { app_id: None } => {
            if let Some(hwnd) = runtime.active_foreground_target_hwnd() {
                let animations_disabled = runtime.are_window_animations_disabled();
                crate::os_services::thread_pool::submit_mta(move || {
                    let _suppress = animations_disabled.then(MinAnimateSuppressor::suppress);
                    if let Err(err) = minimize_all_windows_for_app_hwnd(hwnd) {
                        eprintln!("[shell-app] minimize_all_windows_for_app_hwnd failed: {err}");
                    }
                });
            }
        }
        ShellAction::ForceQuitApp { app_id: None } => {
            if let Some(hwnd) = runtime.active_foreground_target_hwnd() {
                crate::os_services::thread_pool::submit_mta(move || {
                    if let Err(err) = force_quit_app_by_hwnd(hwnd) {
                        eprintln!("[shell-app] force_quit_app_by_hwnd failed: {err}");
                    }
                });
            }
        }
        _ => return false,
    }
    true
}

fn dispatch_shell_action(shell_action: ShellAction, runtime: &Arc<ShellRuntime>) -> bool {
    if dispatch_shell_power_or_window_action(&shell_action, runtime) {
        return true;
    }
    match shell_action {
        ShellAction::ToggleDoNotDisturb => {
            let _ = runtime.toggle_do_not_disturb();
            true
        }
        ShellAction::ToggleReduceMotion => {
            let _ = runtime.toggle_reduce_motion_override();
            true
        }
        ShellAction::HideOtherApps {
            target_app_id: Some(ref app_id),
        } => {
            if let Some((_, mut input)) =
                runtime.build_dock_click_input(app_id, DockModifiers::default())
            {
                input.modifiers = DockModifiers {
                    alt: true,
                    ctrl: true,
                    win: false,
                    shift: false,
                };
                let rt_hide = Arc::clone(runtime);
                thread::spawn(move || {
                    let mut ops = Win32WindowActionOps;
                    if let Err(err) = execute_dock_click(&mut ops, &input) {
                        log_warn(format!(
                            "[shell-app] hide_others via execute_dock_click failed: {err}"
                        ));
                        eprintln!("[shell-app] hide_others via execute_dock_click failed: {err}");
                    }
                    rt_hide.request_tracker_refresh(false);
                });
            }
            true
        }
        _ => false,
    }
}

fn dispatch_apple_system_tool_action(action_id: &str) -> bool {
    match action_id {
        "apple:settings" | "ws:settings" => {
            thread::spawn(|| {
                if let Err(err) = open_system_settings() {
                    eprintln!("[shell-app] open_system_settings failed: {err}");
                }
            });
        }
        "apple:installed_apps" => {
            thread::spawn(|| {
                if let Err(err) = open_installed_apps() {
                    eprintln!("[shell-app] open_installed_apps failed: {err}");
                }
            });
        }
        "apple:power_options" => {
            thread::spawn(|| {
                if let Err(err) = open_power_options() {
                    eprintln!("[shell-app] open_power_options failed: {err}");
                }
            });
        }
        "apple:system_about" => {
            thread::spawn(|| {
                if let Err(err) = open_system_about_settings() {
                    eprintln!("[shell-app] open_system_about_settings failed: {err}");
                }
            });
        }
        "apple:network_connections" => {
            thread::spawn(|| {
                if let Err(err) = open_network_connections() {
                    eprintln!("[shell-app] open_network_connections failed: {err}");
                }
            });
        }
        "apple:network_adapters" => {
            thread::spawn(|| {
                if let Err(err) = open_network_adapters_cpl() {
                    eprintln!("[shell-app] open_network_adapters_cpl failed: {err}");
                }
            });
        }
        "apple:device_manager" => {
            thread::spawn(|| {
                if let Err(err) = open_device_manager() {
                    eprintln!("[shell-app] open_device_manager failed: {err}");
                }
            });
        }
        "apple:disk_management" => {
            thread::spawn(|| {
                if let Err(err) = open_disk_management() {
                    eprintln!("[shell-app] open_disk_management failed: {err}");
                }
            });
        }
        "apple:event_viewer" => {
            thread::spawn(|| {
                if let Err(err) = open_event_viewer() {
                    eprintln!("[shell-app] open_event_viewer failed: {err}");
                }
            });
        }
        "apple:computer_management" => {
            thread::spawn(|| {
                if let Err(err) = open_computer_management() {
                    eprintln!("[shell-app] open_computer_management failed: {err}");
                }
            });
        }
        "apple:taskmgr" | "ws:taskmgr" => {
            thread::spawn(|| {
                if let Err(err) = open_task_manager() {
                    eprintln!("[shell-app] open_task_manager failed: {err}");
                }
            });
        }
        "apple:explorer" => {
            thread::spawn(|| {
                if let Err(err) = open_file_explorer() {
                    eprintln!("[shell-app] open_file_explorer failed: {err}");
                }
            });
        }
        "apple:terminal" => {
            thread::spawn(|| {
                if let Err(err) = open_terminal(false) {
                    eprintln!("[shell-app] open_terminal failed: {err}");
                }
            });
        }
        "apple:terminal_admin" => {
            thread::spawn(|| {
                if let Err(err) = open_terminal(true) {
                    eprintln!("[shell-app] open_terminal(admin) failed: {err}");
                }
            });
        }
        "apple:win_search" => {
            thread::spawn(|| {
                if let Err(err) = open_windows_search() {
                    eprintln!("[shell-app] open_windows_search failed: {err}");
                }
            });
        }
        "apple:run" => {
            thread::spawn(|| {
                if let Err(err) = open_run_dialog() {
                    eprintln!("[shell-app] open_run_dialog failed: {err}");
                }
            });
        }
        "apple:desktop" => {
            thread::spawn(|| {
                if let Err(err) = toggle_show_desktop() {
                    eprintln!("[shell-app] toggle_show_desktop failed: {err}");
                }
            });
        }
        _ => return false,
    }
    true
}

fn toggle_desktop_icons_async(runtime: &Arc<ShellRuntime>) {
    let cur = runtime.desktop_icons_visible.load(Ordering::Acquire);
    let target = !cur;
    runtime.desktop_icons_visible.store(target, Ordering::Release);
    runtime.sync_settings_window_state();
    let rt = Arc::clone(runtime);
    crate::os_services::thread_pool::submit_mta(move || {
        match set_desktop_icons_visible(target) {
            Ok(vis) => rt.desktop_icons_visible.store(vis, Ordering::Release),
            Err(err) => {
                eprintln!("[shell-app] set_desktop_icons_visible failed: {err}");
                rt.desktop_icons_visible.store(cur, Ordering::Release);
            }
        }
        rt.sync_settings_window_state();
    });
}

fn dispatch_settings_menu_action(
    action_id: &str,
    trigger_monitor: Option<MonitorMetrics>,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
    spotlight: &Arc<Mutex<SpotlightController>>,
) -> bool {
    match action_id {
        "settings_menu:open_full" => runtime.open_settings_window(trigger_monitor),
        "settings_menu:reduce_motion" => {
            let _ = runtime.toggle_reduce_motion_override();
            runtime.sync_settings_window_state();
        }
        "settings_menu:dock_autohide" => {
            let _ = runtime.toggle_dock_auto_hide();
            runtime.sync_settings_window_state();
        }
        "settings_menu:dock_magnify" => {
            let next = if runtime.dock_magnify_percent() > 100 {
                100
            } else {
                148
            };
            runtime.set_dock_magnify_percent(next);
            runtime.sync_settings_window_state();
        }
        "settings_menu:launchpad_fullscreen" => {
            runtime.set_launchpad_fullscreen(!runtime.launchpad_fullscreen());
            runtime.sync_settings_window_state();
        }
        "settings_menu:menubar_frosted" => {
            runtime.set_menubar_frosted_bar(!runtime.menubar_frosted_bar());
            runtime.sync_settings_window_state();
        }
        "settings_menu:stage_manager" => {
            if let Some(sm) = runtime.stage_manager_handle() {
                let mut cfg = sm.current_config();
                cfg.enabled = !cfg.enabled;
                sm.update_config(cfg);
            }
            runtime.sync_settings_window_state();
        }
        "settings_menu:desktop_icons" => toggle_desktop_icons_async(runtime),
        "settings_menu:game_mode" => runtime.set_game_mode(!runtime.game_mode_enabled()),
        "settings_menu:export_issue_log" => runtime.trigger_issue_log_export(),
        "settings_menu:copy_issue_summary" => runtime.trigger_issue_summary_copy(),
        _ => {
            if let Some(raw_lang) = action_id.strip_prefix("settings_menu:lang:")
                && let Some(target_locale) = UiLocale::from_code(raw_lang)
            {
                apply_locale_everywhere(target_locale, runtime, popovers, spotlight);
                runtime.sync_settings_window_state();
                return true;
            }
            return false;
        }
    }
    true
}

fn dispatch_apple_power_and_workspace_action(
    action_id: &str,
    trigger_monitor: Option<MonitorMetrics>,
    trigger_monitor_id: Option<isize>,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
    spotlight: &Arc<Mutex<SpotlightController>>,
) -> bool {
    match action_id {
        "apple:shell_settings" => {
            runtime.open_settings_window(trigger_monitor);
        }
        "apple:search" | "ws:spotlight" => {
            let _ = runtime.advance_focus_intent_gen();
            let _ = SpotlightController::open_on_monitor(
                spotlight,
                trigger_monitor_id,
                runtime,
                popovers,
            );
        }
        "apple:lock" => {
            crate::os_services::thread_pool::submit_mta(|| {
                if let Err(err) = lock_workstation() {
                    eprintln!("[shell-app] lock_workstation failed: {err}");
                }
            });
        }
        "apple:sleep" => {
            crate::os_services::thread_pool::submit_mta(|| {
                if let Err(err) = sleep_system() {
                    eprintln!("[shell-app] sleep_system failed: {err}");
                }
            });
        }
        "apple:restart" | "apple:restart_direct" => {
            thread::spawn(|| {
                if let Err(err) = restart_system() {
                    eprintln!("[shell-app] restart_system failed: {err}");
                }
            });
        }
        "apple:shutdown" | "apple:shutdown_direct" => {
            thread::spawn(|| {
                if let Err(err) = shutdown_system() {
                    eprintln!("[shell-app] shutdown_system failed: {err}");
                }
            });
        }
        "apple:sign_out" | "apple:sign_out_direct" => {
            thread::spawn(|| {
                if let Err(err) = sign_out_user() {
                    eprintln!("[shell-app] sign_out_user failed: {err}");
                }
            });
        }
        "apple:autohide" | "ws:autohide" => {
            let _ = runtime.toggle_dock_auto_hide();
        }
        "apple:toggle_lang" | "ws:toggle_lang" => {
            let next = runtime.locale().toggle();
            apply_locale_everywhere(next, runtime, popovers, spotlight);
        }
        "apple:export_issue_log" => runtime.trigger_issue_log_export(),
        "apple:copy_issue_summary" => runtime.trigger_issue_summary_copy(),
        "apple:quit" => {
            runtime.quit_shell();
        }
        "ws:desktop_icons" => {
            toggle_desktop_icons_async(runtime);
        }
        _ => {
            if let Some(raw_lang) = action_id
                .strip_prefix("apple:lang:")
                .or_else(|| action_id.strip_prefix("ws:lang:"))
                && let Some(target_locale) = UiLocale::from_code(raw_lang)
            {
                apply_locale_everywhere(target_locale, runtime, popovers, spotlight);
                return true;
            }
            return false;
        }
    }
    true
}

fn dispatch_window_action(action_id: &str, runtime: &Arc<ShellRuntime>) -> bool {
    match action_id {
        "win:tile_left" => {
            if let Some(hwnd) = runtime.active_foreground_target_hwnd() {
                animate_window_placement(hwnd, DesktopWindowPlacement::LeftHalf, runtime);
            }
        }
        "win:tile_right" => {
            if let Some(hwnd) = runtime.active_foreground_target_hwnd() {
                animate_window_placement(hwnd, DesktopWindowPlacement::RightHalf, runtime);
            }
        }
        "win:center_75" => {
            if let Some(hwnd) = runtime.active_foreground_target_hwnd() {
                animate_window_placement(hwnd, DesktopWindowPlacement::Center75Percent, runtime);
            }
        }
        "win:maximize" => {
            if let Some(hwnd) = runtime.active_foreground_target_hwnd() {
                animate_window_placement(hwnd, DesktopWindowPlacement::Fill, runtime);
            }
        }
        "win:minimize" => {
            if let Some(hwnd) = runtime.active_foreground_target_hwnd() {
                let _ = runtime.advance_focus_intent_gen();
                let animations_disabled = runtime.are_window_animations_disabled();
                if !animations_disabled && let Some(client) = runtime.genie_client() {
                    let icon_rect = runtime.dock_slot_screen_rect_px(None, hwnd);
                    let dock_hwnd = runtime.dock_hwnd();
                    let duration_ms = runtime.current_motion_config().measured.minimize_genie_ms;
                    crate::os_services::thread_pool::submit_mta(move || {
                        if client.are_animations_disabled() {
                            let _suppress = MinAnimateSuppressor::suppress();
                            if let Err(err) = minimize_window(hwnd) {
                                eprintln!("[shell-app] minimize_window failed: {err}");
                            }
                            return;
                        }
                        let snap = capture_window_bgra(hwnd);
                        client.minimize_explicit(
                            hwnd,
                            vec![hwnd],
                            snap,
                            icon_rect,
                            dock_hwnd,
                            duration_ms,
                            false,
                        );
                    });
                } else {
                    crate::os_services::thread_pool::submit_mta(move || {
                        let _suppress = animations_disabled.then(MinAnimateSuppressor::suppress);
                        if let Err(err) = minimize_window(hwnd) {
                            eprintln!("[shell-app] minimize_window failed: {err}");
                        }
                    });
                }
            }
        }
        "win:topmost" => {
            if let Some(hwnd) = runtime.active_foreground_target_hwnd() {
                crate::os_services::thread_pool::submit_mta(move || {
                    if let Err(err) = toggle_window_topmost(hwnd) {
                        eprintln!("[shell-app] toggle_window_topmost failed: {err}");
                    }
                });
            }
        }
        "win:close" => {
            if let Some(hwnd) = runtime.active_foreground_target_hwnd() {
                crate::os_services::thread_pool::submit_mta(move || {
                    if let Err(err) = close_window(hwnd) {
                        eprintln!("[shell-app] close_window failed: {err}");
                    }
                });
            }
        }
        "win:force_quit" => {
            if let Some(hwnd) = runtime.active_foreground_target_hwnd() {
                crate::os_services::thread_pool::submit_mta(move || {
                    if let Err(err) = force_quit_window_process(hwnd) {
                        eprintln!("[shell-app] force_quit_window_process failed: {err}");
                    }
                });
            }
        }
        _ => return false,
    }
    true
}

fn dispatch_dock_config_and_special_action(
    action_id: &str,
    trigger_monitor: Option<MonitorMetrics>,
    runtime: &Arc<ShellRuntime>,
) -> bool {
    match action_id {
        "trash:open" => {
            thread::spawn(|| {
                if let Err(err) = open_recycle_bin() {
                    eprintln!("[shell-app] open_recycle_bin failed: {err}");
                }
            });
        }
        "trash:empty" => {
            let rt = Arc::clone(runtime);
            thread::spawn(move || {
                if let Err(err) = empty_recycle_bin() {
                    eprintln!("[shell-app] empty_recycle_bin failed: {err}");
                }
                rt.refresh_recycle_bin_with_followup();
            });
        }
        "downloads:open" => {
            let folder_override = runtime.downloads_folder_override();
            thread::spawn(move || {
                if let Some(dir) = resolve_downloads_folder(folder_override.as_deref())
                    && let Err(err) = open_path_safely(&dir)
                {
                    eprintln!("[shell-app] open Downloads folder failed: {err}");
                }
            });
        }
        "downloads:remove" => runtime.set_downloads_stack_enabled(false),
        "apps:open" => {
            let _ = runtime.advance_focus_intent_gen();
            runtime.toggle_apps_launcher(trigger_monitor);
        }
        "apps:remove" => runtime.set_show_apps_launcher(false),
        "dock_cfg:open_settings" => {
            runtime.open_settings_window(trigger_monitor);
        }
        "dock_cfg:autohide" => {
            let _ = runtime.toggle_dock_auto_hide();
        }
        "dock_cfg:show_recents" => {
            runtime.set_show_recents(!runtime.show_recents_enabled());
        }
        "dock_cfg:downloads_stack" => {
            runtime.set_downloads_stack_enabled(!runtime.downloads_stack_enabled());
        }
        "dock_cfg:show_apps_launcher" => {
            runtime.set_show_apps_launcher(!runtime.show_apps_launcher_enabled());
        }
        "dock_cfg:separate_spaces" | "dock_cfg:secondary_docks" => {
            runtime.set_separate_spaces_enabled(!runtime.separate_spaces_enabled());
        }
        "dock_cfg:icon_tiles" => {
            runtime.set_icon_tiles_enabled(!runtime.icon_tiles_enabled());
        }
        _ => return false,
    }
    true
}

pub(super) fn dispatch_menu_action(
    action_id: &str,
    trigger_monitor: Option<MonitorMetrics>,
    trigger_monitor_id: Option<isize>,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
    spotlight: &Arc<Mutex<SpotlightController>>,
) {
    if (action_id.starts_with("widgets:") || action_id.starts_with("wcard:"))
        && let Some(ctrl_arc) = crate::widgets::resolve_widgets_controller(runtime)
        && let Ok(mut ctrl) = ctrl_arc.lock()
    {
        let eff_mon_id = trigger_monitor_id.or_else(|| {
            trigger_monitor.and_then(|m| {
                let cx = m.origin_phys.0 + m.size_phys.0 / 2;
                let cy = m.origin_phys.1 + m.size_phys.1 / 2;
                runtime
                    .current_monitor_topology()
                    .monitor_at_point(cx, cy)
                    .map(|d| d.hmonitor)
            })
        });
        let handled = if action_id.starts_with("widgets:") {
            ctrl.handle_widgets_menu_action_on_monitor(action_id, eff_mon_id, runtime, popovers)
        } else {
            ctrl.handle_card_menu_action_on_monitor(action_id, eff_mon_id, runtime, popovers)
        };
        if handled {
            return;
        }
    }

    if let Some(shell_action) =
        ShellAction::from_menu_action_id(action_id, runtime.is_option_alt_held())
        && dispatch_shell_action(shell_action, runtime)
    {
        return;
    }

    if dispatch_apple_system_tool_action(action_id)
        || dispatch_apple_power_and_workspace_action(
            action_id,
            trigger_monitor,
            trigger_monitor_id,
            runtime,
            popovers,
            spotlight,
        )
        || dispatch_settings_menu_action(
            action_id,
            trigger_monitor,
            runtime,
            popovers,
            spotlight,
        )
        || dispatch_window_action(action_id, runtime)
        || dispatch_dock_config_and_special_action(action_id, trigger_monitor, runtime)
    {
        return;
    }

    if let Some(fan_action) = parse_window_fan_action(action_id) {
        let _ = runtime.advance_focus_intent_gen();
        handle_window_fan_select_action(fan_action.hwnd, fan_action.is_minimized, runtime);
        return;
    }
    if let Some(stack_action) = parse_downloads_stack_action(action_id) {
        match stack_action {
            DownloadsStackAction::OpenItem(path) | DownloadsStackAction::OpenFolder(path) => {
                if !path.trim().is_empty() {
                    thread::spawn(move || {
                        if let Err(err) = open_path_safely(Path::new(&path)) {
                            eprintln!("[shell-app] open_path_safely failed: {err}");
                        }
                    });
                }
            }
        }
        return;
    }
    if let Some(sz_str) = action_id.strip_prefix("dock_cfg:size:") {
        if let Ok(sz) = sz_str.parse::<u32>() {
            runtime.set_dock_icon_size_dip(sz);
        }
        return;
    }
    if let Some(mag_str) = action_id.strip_prefix("dock_cfg:magnify:") {
        if let Ok(pct) = mag_str.parse::<u32>() {
            runtime.set_dock_magnify_percent(pct);
        }
        return;
    }
    if let Some(anim_str) = action_id.strip_prefix("dock_cfg:win_anim:") {
        let style = match anim_str {
            "genie" => Some(shell_win32::WindowAnimationStyle::Genie),
            "scale" => Some(shell_win32::WindowAnimationStyle::Scale),
            "fade" => Some(shell_win32::WindowAnimationStyle::Fade),
            "off" => Some(shell_win32::WindowAnimationStyle::Off),
            _ => None,
        };
        if let Some(style) = style {
            runtime.set_window_animation_style(style);
            runtime.sync_settings_window_state();
        }
        return;
    }
    if let Some(glass_str) = action_id.strip_prefix("dock_cfg:glass:") {
        let style = match glass_str {
            "liquid_glass" => Some(shell_win32::GlassEffectStyle::LiquidGlass),
            "light_blur" => Some(shell_win32::GlassEffectStyle::LightBlur),
            "translucent" => Some(shell_win32::GlassEffectStyle::Translucent),
            "solid" => Some(shell_win32::GlassEffectStyle::Solid),
            _ => None,
        };
        if let Some(style) = style {
            runtime.set_glass_effect_style(style);
            runtime.sync_settings_window_state();
        }
        return;
    }
    dispatch_dock_context_action(action_id, runtime);
}

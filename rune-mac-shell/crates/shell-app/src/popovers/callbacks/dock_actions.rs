//! Dock application context menu action dispatch (`dock:*`).

use std::sync::Arc;
use std::thread;
use std::time::Duration;

use shell_win32::{
    DockAppEntry, DockModifiers, MinAnimateSuppressor, PinnedShortcut, Win32WindowActionOps,
    WindowActionOps, close_all_windows, focus_specific_hwnd, force_quit_app, hidden_app_hwnds,
    is_hwnd_app_hidden, log_warn, pick_icon_file, quit_app, restore_or_reopen_hwnd,
    reveal_in_explorer,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{IsIconic, IsWindow};

use crate::state::ShellRuntime;

fn handle_dock_focus_action(hwnd_str: &str, runtime: &Arc<ShellRuntime>) {
    let Ok(hwnd) = hwnd_str.parse::<isize>() else {
        return;
    };
    let focus_gen = runtime.advance_focus_intent_gen();
    let is_minimized = unsafe { IsIconic(HWND(hwnd as *mut _)) }.as_bool();
    let relaunch_path = runtime.relaunch_path_for_app(None, hwnd);
    let animations_disabled = runtime.are_window_animations_disabled();
    if is_minimized && !animations_disabled && let Some(client) = runtime.genie_client() {
        let icon_rect = runtime.dock_slot_screen_rect_px(None, hwnd);
        let dock_hwnd = runtime.dock_hwnd();
        let duration_ms = runtime
            .current_motion_config()
            .measured
            .unminimize_genie_ms;
        client.restore_with_focus_gen(
            hwnd,
            relaunch_path,
            icon_rect,
            dock_hwnd,
            duration_ms,
            false,
            focus_gen,
        );
        return;
    }
    thread::spawn(move || {
        if is_minimized {
            let _suppress = animations_disabled.then(MinAnimateSuppressor::suppress);
            if shell_win32::is_focus_intent_current(focus_gen) {
                if let Err(err) = restore_or_reopen_hwnd(hwnd, relaunch_path.as_deref()) {
                    eprintln!("[shell-app] restore_or_reopen_hwnd failed: {err}");
                }
            } else {
                crate::genie_actor::restore_window_no_activate(hwnd);
            }
        } else if shell_win32::is_focus_intent_current(focus_gen)
            && let Err(err) = focus_specific_hwnd(hwnd)
        {
            eprintln!("[shell-app] focus_specific_hwnd failed: {err}");
        }
    });
}

fn handle_dock_entry_action(action_id: &str, runtime: &Arc<ShellRuntime>) -> bool {
    let lookup_entry =
        |app_id: &str| -> Option<DockAppEntry> { runtime.find_dock_entry_by_app_id(app_id) };

    if let Some(app_id) = action_id.strip_prefix("dock:show_main:") {
        if let Some(entry) = lookup_entry(app_id) {
            let _ = runtime.advance_focus_intent_gen();
            let target = crate::os_services::AppTargetSpec {
                app_id: entry.app_id.clone(),
                title: entry.title.clone(),
                exe_path: entry.exe_path.clone(),
                launch_path: entry.launch_path.clone(),
                ..Default::default()
            };
            crate::os_services::activate_or_launch_from_runtime(
                "DockMenu-ShowMain",
                Arc::clone(runtime),
                target,
                false,
                None,
            );
        }
    } else if let Some(app_id) = action_id.strip_prefix("dock:new_window:") {
        if let Some(entry) = lookup_entry(app_id) {
            let _ = runtime.advance_focus_intent_gen();
            let target = crate::os_services::AppTargetSpec {
                app_id: entry.app_id.clone(),
                title: entry.title.clone(),
                exe_path: entry.exe_path.clone(),
                launch_path: entry.launch_path.clone(),
                ..Default::default()
            };
            crate::os_services::launch_new_instance_from_runtime(
                "DockMenu-NewWindow",
                Arc::clone(runtime),
                target,
                None,
                None,
            );
        }
    } else if let Some(app_id) = action_id.strip_prefix("dock:pin:") {
        if let Some(entry) = lookup_entry(app_id)
            && let Some(launch_path) = shell_win32::safe_dock_launch_path(
                &entry.app_id,
                entry.exe_path.as_deref(),
                entry.launch_path.as_deref(),
            )
        {
            let shortcut = PinnedShortcut {
                app_id: entry.app_id.clone(),
                title: entry.title.clone(),
                exe_path: entry.exe_path.clone(),
                launch_path,
                profile_directory: None,
            };
            if let Ok(mut store) = runtime.pin_store.lock()
                && let Err(err) = store.pin_app(shortcut)
            {
                eprintln!("[shell-app] PinStore::pin_app failed: {err}");
            }
            runtime.prune_recents_matching_pins();
            runtime.request_tracker_refresh(true);
        }
    } else if let Some(app_id) = action_id.strip_prefix("dock:remove_recent:") {
        runtime.remove_recent_app(app_id);
    } else if let Some(app_id) = action_id.strip_prefix("dock:change_icon:") {
        let app_id_owned = app_id.to_string();
        let rt_pick = Arc::clone(runtime);
        let _ = thread::Builder::new()
            .name("shell-app-icon-picker".into())
            .spawn(move || {
                if let Some(chosen) = pick_icon_file(0) {
                    rt_pick.apply_custom_icon_override(&app_id_owned, chosen);
                }
            });
    } else if let Some(app_id) = action_id.strip_prefix("dock:reset_icon:") {
        runtime.reset_custom_icon_override(app_id);
    } else if let Some(app_id) = action_id.strip_prefix("dock:unpin:") {
        if let Ok(mut store) = runtime.pin_store.lock()
            && let Err(err) = store.unpin_app(app_id)
        {
            eprintln!("[shell-app] PinStore::unpin_app failed: {err}");
        }
        runtime.request_tracker_refresh(true);
    } else if let Some(app_id) = action_id.strip_prefix("dock:reveal:") {
        if let Some(entry) = lookup_entry(app_id)
            && let Some(path) = entry.exe_path.or(entry.launch_path)
        {
            thread::spawn(move || {
                if let Err(err) = reveal_in_explorer(&path) {
                    eprintln!("[shell-app] reveal_in_explorer failed: {err}");
                }
            });
        }
    } else {
        return false;
    }
    true
}

fn handle_dock_visibility_action(action_id: &str, runtime: &Arc<ShellRuntime>) -> bool {
    if let Some(app_id) = action_id.strip_prefix("dock:unhide:") {
        if let Some(entry) = runtime.find_dock_entry_by_app_id(app_id) {
            let hidden = hidden_app_hwnds(&entry.app_id);
            let rt_unhide = Arc::clone(runtime);
            crate::os_services::thread_pool::submit_mta(move || {
                let mut ops = Win32WindowActionOps;
                if let Err(err) = ops.unhide_windows(&hidden) {
                    log_warn(format!("[shell-app] unhide_windows failed: {err}"));
                    eprintln!("[shell-app] unhide_windows failed: {err}");
                } else if let Some(&top_hwnd) = hidden.first() {
                    let _ = focus_specific_hwnd(top_hwnd);
                }
                rt_unhide.request_tracker_refresh(false);
            });
        }
        return true;
    }
    let Some(app_id) = action_id.strip_prefix("dock:hide:") else {
        return false;
    };
    if let Some(entry) = runtime.find_dock_entry_by_app_id(app_id) {
        let mut target_hwnds = Vec::with_capacity(entry.windows.len() + entry.hwnds.len());
        for w in &entry.windows {
            if w.hwnd != 0
                && !w.is_minimized
                && !is_hwnd_app_hidden(w.hwnd)
                && !target_hwnds.contains(&w.hwnd)
            {
                target_hwnds.push(w.hwnd);
            }
        }
        for &raw in &entry.hwnds {
            if raw != 0 && !is_hwnd_app_hidden(raw) && !target_hwnds.contains(&raw) {
                let h = HWND(raw as *mut _);
                if unsafe { IsWindow(Some(h)) }.as_bool() && !unsafe { IsIconic(h) }.as_bool() {
                    target_hwnds.push(raw);
                }
            }
        }
        if target_hwnds.is_empty() {
            for &raw in &entry.hwnds {
                if raw != 0 && !is_hwnd_app_hidden(raw) && !target_hwnds.contains(&raw) {
                    target_hwnds.push(raw);
                }
            }
        }
        runtime.set_last_dock_activated_app(None);
        runtime.mark_dock_app_inactive(&entry.app_id);
        let app_key = entry.app_id;
        let rt_hide = Arc::clone(runtime);
        crate::os_services::thread_pool::submit_mta(move || {
            let mut ops = Win32WindowActionOps;
            if let Err(err) = ops.hide_app_windows(&app_key, &target_hwnds) {
                log_warn(format!(
                    "[shell-app] hide_app_windows('{app_key}') failed: {err}"
                ));
                eprintln!("[shell-app] hide_app_windows('{app_key}') failed: {err}");
            }
            rt_hide.request_tracker_refresh(false);
        });
    }
    true
}

fn handle_dock_terminate_action(action_id: &str, runtime: &Arc<ShellRuntime>) {
    if let Some(app_id) = action_id.strip_prefix("dock:close_all:") {
        if let Some(entry) = runtime.find_dock_entry_by_app_id(app_id) {
            let rt_close = Arc::clone(runtime);
            crate::os_services::thread_pool::submit_mta(move || {
                if let Err(err) = close_all_windows(&entry) {
                    log_warn(format!(
                        "[shell-app] close_all_windows('{}') failed: {err}",
                        entry.title
                    ));
                    eprintln!("[shell-app] close_all_windows failed: {err}");
                }
                rt_close.request_tracker_refresh(false);
                thread::sleep(Duration::from_millis(250));
                rt_close.request_tracker_refresh(false);
            });
        }
    } else if let Some(app_id) = action_id.strip_prefix("dock:quit:") {
        if let Some(entry) = runtime.find_dock_entry_by_app_id(app_id) {
            runtime.set_last_dock_activated_app(None);
            runtime.mark_dock_app_inactive(&entry.app_id);
            if !entry.is_running && entry.hwnds.is_empty() && entry.windows.is_empty() {
                crate::os_services::quit_background_resident_app_async(
                    Arc::clone(runtime),
                    entry,
                    false,
                );
            } else {
                let rt_quit = Arc::clone(runtime);
                crate::os_services::thread_pool::submit_mta(move || {
                    if let Err(err) = quit_app(&entry) {
                        log_warn(format!(
                            "[shell-app] quit_app('{}') failed: {err}",
                            entry.title
                        ));
                        eprintln!("[shell-app] dock quit_app failed: {err}");
                    }
                    rt_quit.request_tracker_refresh(false);
                    thread::sleep(Duration::from_millis(250));
                    rt_quit.request_tracker_refresh(false);
                });
            }
        }
    } else if let Some(app_id) = action_id.strip_prefix("dock:force_quit:")
        && let Some(entry) = runtime.find_dock_entry_by_app_id(app_id)
    {
        runtime.set_last_dock_activated_app(None);
        runtime.mark_dock_app_inactive(&entry.app_id);
        if !entry.is_running && entry.hwnds.is_empty() && entry.windows.is_empty() {
            crate::os_services::quit_background_resident_app_async(
                Arc::clone(runtime),
                entry,
                true,
            );
        } else {
            let rt_fq = Arc::clone(runtime);
            crate::os_services::thread_pool::submit_mta(move || {
                if let Err(err) = force_quit_app(&entry) {
                    log_warn(format!(
                        "[shell-app] force_quit_app('{}') failed: {err}",
                        entry.title
                    ));
                    eprintln!("[shell-app] force_quit_app failed: {err}");
                }
                rt_fq.request_tracker_refresh(false);
                thread::sleep(Duration::from_millis(250));
                rt_fq.request_tracker_refresh(false);
            });
        }
    }
}

pub(super) fn dispatch_dock_context_action(action_id: &str, runtime: &Arc<ShellRuntime>) {
    if let Some(hwnd_str) = action_id.strip_prefix("dock:focus:") {
        handle_dock_focus_action(hwnd_str, runtime);
        return;
    }
    if handle_dock_entry_action(action_id, runtime) {
        return;
    }
    if handle_dock_visibility_action(action_id, runtime) {
        return;
    }
    handle_dock_terminate_action(action_id, runtime);
}

#[allow(dead_code)]
fn _dock_modifiers_type_check(_: DockModifiers) {}

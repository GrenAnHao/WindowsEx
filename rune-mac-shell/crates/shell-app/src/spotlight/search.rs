// Spotlight UI callbacks, activated-entry dispatch, ranked search merging, and built-in commands.

use std::sync::{Arc, Mutex};
use std::thread;

use shell_ui::{SPOTLIGHT_MAX_VISIBLE_RESULTS, SpotlightCallbacks};
use shell_win32::{
    AppCategory, CMD_EMPTY_RECYCLE_BIN, CMD_LOCK_SCREEN, CMD_QUIT_SHELL, CMD_SLEEP,
    CMD_SYSTEM_SETTINGS, CMD_TASK_MANAGER, CMD_TOGGLE_DOCK_AUTOHIDE, CMD_TOGGLE_LANGUAGE,
    SpotlightEntry, SpotlightItemKind, allow_set_foreground_window_any, copy_text_to_clipboard,
    empty_recycle_bin, evaluate_calculator, filter_and_rank_apps, lock_workstation, log_warn,
    open_system_settings, open_task_manager, restore_or_reopen_hwnd, sleep_system,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_SHIFT};

use crate::popovers::{PopoverController, apply_locale_everywhere};
use crate::state::{ShellRuntime, launch_app_entry_async, merge_shortcut_and_uwp_entries};

use super::controller::SpotlightController;
/// Builds [`SpotlightCallbacks`] connected to [`SpotlightController`].
pub fn build_spotlight_callbacks(
    runtime: Arc<ShellRuntime>,
    popovers: Arc<Mutex<PopoverController>>,
    spotlight: Arc<Mutex<SpotlightController>>,
) -> SpotlightCallbacks {
    let rt_q = Arc::clone(&runtime);
    let sp_q = Arc::clone(&spotlight);
    let on_query_change_sync = Arc::new(move |query: &str| {
        SpotlightController::handle_query_change_sync_arc(&sp_q, query, &rt_q)
    });

    let rt_act = Arc::clone(&runtime);
    let pop_act = Arc::clone(&popovers);
    let sp_act = Arc::clone(&spotlight);
    let on_activate_result = Arc::new(move |id: &str| {
        let entry_opt = sp_act
            .lock()
            .ok()
            .and_then(|ctrl| ctrl.resolve_entry_by_id(id, &rt_act));
        allow_set_foreground_window_any();
        if let Some(entry) = entry_opt {
            dispatch_activated_spotlight_entry(entry, &rt_act, &pop_act, &sp_act);
        } else {
            SpotlightController::close_arc(&sp_act, &rt_act);
            let msg = format!("Spotlight on_activate_result unresolved id='{id}'");
            log_warn(&msg);
            eprintln!("[shell-app] {msg}");
        }
    });

    let rt_calc = Arc::clone(&runtime);
    let sp_calc = Arc::clone(&spotlight);
    let on_copy_calculator = Arc::new(move |value: &str| {
        SpotlightController::close_arc(&sp_calc, &rt_calc);
        if let Err(err) = copy_text_to_clipboard(value) {
            eprintln!("[shell-app] copy_text_to_clipboard failed: {err}");
        }
    });

    let rt_dismiss = Arc::clone(&runtime);
    let sp_dismiss = Arc::clone(&spotlight);
    let on_dismiss = Arc::new(move || {
        SpotlightController::close_arc(&sp_dismiss, &rt_dismiss);
    });

    SpotlightCallbacks {
        on_query_change: None,
        on_query_change_sync: Some(on_query_change_sync),
        on_activate_result: Some(on_activate_result),
        on_copy_calculator: Some(on_copy_calculator),
        on_dismiss: Some(on_dismiss),
    }
}

fn schedule_spotlight_close_on_ui(
    spotlight: Arc<Mutex<SpotlightController>>,
    runtime: Arc<ShellRuntime>,
) {
    let rt_ui = Arc::clone(&runtime);
    runtime.spotlight_handle.update(move |state, _| {
        SpotlightController::close_if_open_with_state(&spotlight, state, &rt_ui);
    });
}

fn dispatch_activated_spotlight_entry(
    entry: SpotlightEntry,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
    spotlight: &Arc<Mutex<SpotlightController>>,
) {
    match entry.kind {
        SpotlightItemKind::Calculator => {
            SpotlightController::close_arc(spotlight, runtime);
            if let Some(val) = entry.command_id {
                let _ = copy_text_to_clipboard(&val);
            }
        }
        SpotlightItemKind::OpenWindow => {
            if let Some(hwnd) = entry.hwnd {
                let fallback_path = entry.launch_path.clone();
                let fallback_aumid = entry.aumid.clone();
                let sp_close = Arc::clone(spotlight);
                let rt_close = Arc::clone(runtime);
                let spawn_res = thread::Builder::new()
                    .name("shell-spotlight-focus".into())
                    .spawn(move || {
                        allow_set_foreground_window_any();
                        if let Err(err) = restore_or_reopen_hwnd(hwnd, fallback_path.as_deref()) {
                            let msg = format!(
                                "Spotlight restore_or_reopen_hwnd(0x{hwnd:x}) failed: {err}"
                            );
                            log_warn(&msg);
                            eprintln!("[shell-app] {msg}");
                            if fallback_aumid.is_some() {
                                launch_app_entry_async(
                                    "Spotlight-OpenWindow",
                                    None,
                                    fallback_aumid,
                                );
                            }
                        }
                        schedule_spotlight_close_on_ui(sp_close, rt_close);
                    });
                if let Err(err) = spawn_res {
                    SpotlightController::close_arc(spotlight, runtime);
                    let msg = format!("Spotlight spawn shell-spotlight-focus failed: {err}");
                    log_warn(&msg);
                    eprintln!("[shell-app] {msg}");
                }
            } else {
                SpotlightController::close_arc(spotlight, runtime);
            }
        }
        SpotlightItemKind::Application => {
            let shift_held = unsafe { GetAsyncKeyState(i32::from(VK_SHIFT.0)) < 0 };
            let target = crate::os_services::AppTargetSpec {
                app_id: entry.id,
                title: entry.title,
                exe_path: None,
                launch_path: entry.launch_path,
                aumid: entry.aumid,
                ..Default::default()
            };
            // Keep Spotlight holding Windows' foreground lock until the worker finishes
            // `AllowSetForegroundWindow` + `ShellExecuteExW`/`ActivateApplication`, then dismiss
            // cleanly on Rune's UI thread via `on_launch_dispatched`.
            allow_set_foreground_window_any();
            let tx_id = runtime.begin_launch_transaction(&target);
            let sp_close = Arc::clone(spotlight);
            let rt_close = Arc::clone(runtime);
            let on_launch_dispatched: Box<dyn FnOnce() + Send + 'static> = Box::new(move || {
                schedule_spotlight_close_on_ui(sp_close, rt_close);
            });
            crate::os_services::activate_or_launch_from_runtime_with_tx(
                "Spotlight",
                Arc::clone(runtime),
                target,
                shift_held,
                Some(tx_id),
                None,
                Some(on_launch_dispatched),
            );
        }
        SpotlightItemKind::Command => {
            if let Some(cmd) = entry.command_id {
                if matches!(cmd.as_str(), CMD_SYSTEM_SETTINGS | CMD_TASK_MANAGER) {
                    execute_spotlight_command_with_deferred_close(&cmd, runtime, spotlight);
                } else {
                    SpotlightController::close_arc(spotlight, runtime);
                    execute_spotlight_command(&cmd, runtime, popovers, spotlight);
                }
            } else {
                SpotlightController::close_arc(spotlight, runtime);
            }
        }
    }
}

fn execute_spotlight_command_with_deferred_close(
    cmd_id: &str,
    runtime: &Arc<ShellRuntime>,
    spotlight: &Arc<Mutex<SpotlightController>>,
) {
    let sp_close = Arc::clone(spotlight);
    let rt_close = Arc::clone(runtime);
    let is_settings = cmd_id == CMD_SYSTEM_SETTINGS;
    let spawn_res = thread::Builder::new()
        .name("shell-spotlight-cmd".into())
        .spawn(move || {
            allow_set_foreground_window_any();
            if is_settings {
                if let Err(err) = open_system_settings() {
                    eprintln!("[shell-app] Spotlight open_system_settings failed: {err}");
                }
            } else if let Err(err) = open_task_manager() {
                eprintln!("[shell-app] Spotlight open_task_manager failed: {err}");
            }
            schedule_spotlight_close_on_ui(sp_close, rt_close);
        });
    if spawn_res.is_err() {
        SpotlightController::close_arc(spotlight, runtime);
    }
}

pub(super) fn compute_ranked_entries(
    query: &str,
    runtime: &Arc<ShellRuntime>,
) -> (Vec<SpotlightEntry>, Option<String>) {
    runtime.ensure_uwp_discovery_started();
    let calc = evaluate_calculator(query);
    let is_zh = runtime.is_zh();
    let mut entries: Vec<SpotlightEntry> = if let Some(ref indexer) = runtime.spotlight_indexer {
        indexer.ensure_scan_started();
        let dock_apps = runtime
            .dock_entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        // Exclude SpotlightItemKind::Calculator from the list rows because SpotlightView renders
        // its dedicated calculator result banner above the results list.
        indexer
            .search_with_dock_apps_for_locale(
                query,
                &dock_apps,
                SPOTLIGHT_MAX_VISIBLE_RESULTS + 1,
                runtime.system_locale(),
            )
            .into_iter()
            .filter(|e| e.kind != SpotlightItemKind::Calculator)
            .take(SPOTLIGHT_MAX_VISIBLE_RESULTS)
            .collect()
    } else {
        Vec::new()
    };

    // Merge WinRT UWP/MSIX apps into Spotlight search results (deduplicated against `.lnk` and
    // open-window matches) whenever the user types a query or room remains in top results.
    let uwp_apps = runtime.discovered_uwp_apps_snapshot();
    if !uwp_apps.is_empty() && !query.trim().is_empty() {
        let uwp_entries = merge_shortcut_and_uwp_entries(Vec::new(), uwp_apps, runtime.locale());
        let uwp_ranked = filter_and_rank_apps(&uwp_entries, query, AppCategory::All, is_zh);
        for candidate in uwp_ranked {
            if entries.len() >= SPOTLIGHT_MAX_VISIBLE_RESULTS {
                break;
            }
            let cand_aumid = candidate
                .aumid
                .as_deref()
                .map(|a| a.trim().to_ascii_lowercase());
            let cand_title = candidate.title.trim().to_ascii_lowercase();
            let dup = entries.iter().any(|e| {
                let same_aumid = cand_aumid.as_ref().is_some_and(|ca| {
                    e.aumid
                        .as_deref()
                        .is_some_and(|ea| ea.trim().to_ascii_lowercase() == *ca)
                });
                let same_title = e.kind == SpotlightItemKind::Application
                    && e.title.trim().to_ascii_lowercase() == cand_title;
                same_aumid || same_title
            });
            if !dup {
                entries.push(candidate);
            }
        }
    }

    (entries, calc)
}

fn execute_spotlight_command(
    cmd_id: &str,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
    spotlight: &Arc<Mutex<SpotlightController>>,
) {
    match cmd_id {
        CMD_LOCK_SCREEN => {
            crate::os_services::thread_pool::submit_mta(|| {
                if let Err(err) = lock_workstation() {
                    eprintln!("[shell-app] Spotlight lock_workstation failed: {err}");
                }
            });
        }
        CMD_SLEEP => {
            crate::os_services::thread_pool::submit_mta(|| {
                if let Err(err) = sleep_system() {
                    eprintln!("[shell-app] Spotlight sleep_system failed: {err}");
                }
            });
        }
        CMD_EMPTY_RECYCLE_BIN => {
            let rt = Arc::clone(runtime);
            thread::spawn(move || {
                if let Err(err) = empty_recycle_bin() {
                    eprintln!("[shell-app] Spotlight empty_recycle_bin failed: {err}");
                }
                rt.refresh_recycle_bin_with_followup();
            });
        }
        CMD_SYSTEM_SETTINGS => {
            thread::spawn(|| {
                if let Err(err) = open_system_settings() {
                    eprintln!("[shell-app] Spotlight open_system_settings failed: {err}");
                }
            });
        }
        CMD_TASK_MANAGER => {
            thread::spawn(|| {
                if let Err(err) = open_task_manager() {
                    eprintln!("[shell-app] Spotlight open_task_manager failed: {err}");
                }
            });
        }
        CMD_TOGGLE_DOCK_AUTOHIDE => {
            let _ = runtime.toggle_dock_auto_hide();
        }
        CMD_TOGGLE_LANGUAGE => {
            let next = runtime.locale().toggle();
            apply_locale_everywhere(next, runtime, popovers, spotlight);
        }
        CMD_QUIT_SHELL => {
            runtime.quit_shell();
        }
        _ => {}
    }
}

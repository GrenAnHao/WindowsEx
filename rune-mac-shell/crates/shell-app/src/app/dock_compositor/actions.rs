use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use shell_compositor::current_pointer_modifiers;
use shell_ui::{DockState, is_virtual_apps_launcher_id};
use shell_win32::{
    DockClickAction, DockClickInput, DockModifiers, MinAnimateSuppressor, MonitorMetrics,
    Win32WindowActionOps, allow_set_foreground_window_any, cancel_previous_tray_menu_owner,
    capture_window_bgra, decide_dock_click, execute_dock_click, restore_or_reopen_hwnd,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_LWIN, VK_RWIN, VK_SHIFT,
};

use crate::genie_actor::{GenieActorClient, minimize_hwnd_group_direct, restore_window_no_activate};
use crate::popovers::PopoverController;
use crate::state::ShellRuntime;

fn read_dock_click_modifiers() -> DockModifiers {
    let mods_raw = current_pointer_modifiers();
    let win_down = unsafe {
        GetAsyncKeyState(i32::from(VK_LWIN.0)) < 0 || GetAsyncKeyState(i32::from(VK_RWIN.0)) < 0
    };
    let shift_down =
        mods_raw.shift || unsafe { GetAsyncKeyState(i32::from(VK_SHIFT.0)) < 0 };
    DockModifiers {
        alt: mods_raw.alt,
        ctrl: mods_raw.ctrl,
        win: win_down,
        shift: shift_down,
    }
}

fn execute_shift_new_instance_click(
    app_id: &str,
    rt_click: &Arc<ShellRuntime>,
    dock_handle: &rune::AppHandle<DockState>,
    wake_surface: &dyn Fn(),
) {
    let _ = rt_click.advance_focus_intent_gen();
    let entry_opt = rt_click.find_dock_entry_by_app_id(app_id);
    let (title, exe_path, launch_path, is_running) = match entry_opt {
        Some(ref e) => (
            e.title.clone(),
            e.exe_path.clone(),
            e.launch_path.clone(),
            e.is_running,
        ),
        None => (app_id.to_string(), None, None, false),
    };
    let target = crate::os_services::AppTargetSpec {
        app_id: app_id.to_string(),
        title,
        exe_path,
        launch_path,
        ..Default::default()
    };
    allow_set_foreground_window_any();
    let tx_id = rt_click.begin_launch_transaction(&target);
    if !is_running && !rt_click.effective_reduce_motion() {
        let bounce_id = app_id.to_string();
        rt_click.mark_app_launch_bouncing(&bounce_id, true);
        dock_handle.update_if(move |state, tx| {
            if let Some(live_idx) = state.find_live_app_index(&bounce_id) {
                state.trigger_launch_bounce(live_idx);
                tx.live_only();
                tx.wake_after(Duration::ZERO);
            }
            false
        });
        wake_surface();
    }
    crate::os_services::launch_new_instance_from_runtime(
        "Dock-ShiftClick",
        Arc::clone(rt_click),
        target,
        Some(tx_id),
        None,
    );
}

fn try_reverse_active_genie_session(app_id: &str, rt_click: &Arc<ShellRuntime>) -> bool {
    if rt_click.are_window_animations_disabled() {
        return false;
    }
    let hwnds = rt_click.dock_app_hwnds(app_id);
    let Some(&primary) = hwnds.first() else {
        return false;
    };
    let cfg = rt_click.current_motion_config();
    let intent = shell_win32::resolve_dock_click_genie_intent_with_clock(
        shell_win32::global_genie_registry(),
        &hwnds,
        Duration::from_millis(u64::from(cfg.measured.minimize_genie_ms)),
        Duration::from_millis(u64::from(cfg.measured.unminimize_genie_ms)),
        Some(rt_click.dock_slot_screen_rect_px(Some(app_id), primary)),
        shell_win32::global_focus_intent_clock(),
    );
    if let Some(flip) = intent.flip() {
        // Dock indicator bookkeeping mirrors the new logical target.
        if flip.new_target == shell_win32::GenieTarget::Minimized {
            rt_click.set_last_dock_activated_app(None);
            rt_click.mark_dock_app_inactive(app_id);
        } else {
            rt_click.set_last_dock_activated_app(Some(app_id));
        }
        return true;
    }
    false
}

fn launch_dock_app_or_reopen(
    input: &DockClickInput,
    rt_click: &Arc<ShellRuntime>,
    dock_handle: &rune::AppHandle<DockState>,
) {
    let _ = rt_click.advance_focus_intent_gen();
    let entry_opt = rt_click.find_dock_entry_by_app_id(&input.app_id);
    let title = entry_opt
        .as_ref()
        .map(|e| e.title.clone())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| input.app_id.clone());
    let target = crate::os_services::AppTargetSpec {
        app_id: input.app_id.clone(),
        title,
        exe_path: input.exe_path.clone(),
        launch_path: input.launch_path.clone(),
        ..Default::default()
    };
    allow_set_foreground_window_any();
    let tx_id = rt_click.begin_launch_transaction(&target);
    let on_cold_launch = (input.launch_anim_enabled && !input.is_foreground_app).then(|| {
        let rt_cold = Arc::clone(rt_click);
        let dh_cold = dock_handle.clone();
        let id_cold = input.app_id.clone();
        let cb: Box<dyn FnOnce() + Send + 'static> = Box::new(move || {
            rt_cold.mark_app_launch_bouncing(&id_cold, true);
            let id_ui = id_cold.clone();
            dh_cold.update_if(move |state, tx| {
                if let Some(live_idx) = state.find_live_app_index(&id_ui) {
                    state.trigger_launch_bounce(live_idx);
                    tx.live_only();
                    tx.wake_after(Duration::ZERO);
                }
                false
            });
            rt_cold.wake_dock_surface();
        });
        cb
    });
    crate::os_services::activate_or_launch_from_runtime_with_tx(
        "Dock",
        Arc::clone(rt_click),
        target,
        false,
        Some(tx_id),
        on_cold_launch,
        None,
    );
}

fn dispatch_dock_click_with_genie(
    action: &DockClickAction,
    app_id: &str,
    client: &GenieActorClient,
    relaunch_path: Option<&Path>,
    rt_click: &Arc<ShellRuntime>,
    focus_gen: u64,
    pre_hide_hwnds: &mut Vec<isize>,
) -> bool {
    let dock_hwnd = rt_click.dock_hwnd();
    match action {
        DockClickAction::MinimizeForegroundApp {
            primary_hwnd,
            all_hwnds,
        } if *primary_hwnd != 0 => {
            rt_click.set_last_dock_activated_app(None);
            rt_click.mark_dock_app_inactive(app_id);
            let p_hwnd = *primary_hwnd;
            let hwnds = all_hwnds.clone();
            let icon_rect = rt_click.dock_slot_screen_rect_px(Some(app_id), p_hwnd);
            let duration_ms = rt_click.current_motion_config().measured.minimize_genie_ms;
            // Claim the FSM synchronously on the UI thread before spawning the async
            // PrintWindow capture so a rapid second click on this same icon reverses cleanly,
            // while clicks on other apps launch concurrently without waiting on this capture.
            shell_win32::global_genie_registry().begin_session(
                p_hwnd,
                shell_win32::GenieTarget::Minimized,
                shell_win32::GENIE_U_RESTORED,
                Duration::from_millis(u64::from(duration_ms.max(80))),
            );
            let client_min = client.clone();
            crate::os_services::thread_pool::submit_mta(move || {
                if client_min.are_animations_disabled() {
                    let _suppress = MinAnimateSuppressor::suppress();
                    minimize_hwnd_group_direct(p_hwnd, &hwnds);
                    shell_win32::global_genie_registry().settle(p_hwnd, Instant::now());
                    return;
                }
                let snap = capture_window_bgra(p_hwnd);
                client_min.minimize_explicit(
                    p_hwnd,
                    hwnds,
                    snap,
                    icon_rect,
                    dock_hwnd,
                    duration_ms,
                    false,
                );
            });
            true
        }
        DockClickAction::RestoreMostRecentlyMinimized { hwnd } => {
            rt_click.set_last_dock_activated_app(Some(app_id));
            let icon_rect = rt_click.dock_slot_screen_rect_px(Some(app_id), *hwnd);
            let duration_ms = rt_click
                .current_motion_config()
                .measured
                .unminimize_genie_ms;
            client.restore_with_focus_gen(
                *hwnd,
                relaunch_path.map(Path::to_path_buf),
                icon_rect,
                dock_hwnd,
                duration_ms,
                false,
                focus_gen,
            );
            true
        }
        DockClickAction::ActivateAppPreservingZOrder {
            unhide_hwnds,
            z_order_back_to_front,
            focus_hwnd,
        } if !unhide_hwnds.is_empty() => {
            rt_click.set_last_dock_activated_app(Some(app_id));
            let icon_rect = rt_click.dock_slot_screen_rect_px(Some(app_id), *focus_hwnd);
            let duration_ms = rt_click
                .current_motion_config()
                .measured
                .unminimize_genie_ms;
            client.unhide_and_focus_with_focus_gen(
                *focus_hwnd,
                unhide_hwnds.clone(),
                z_order_back_to_front.clone(),
                icon_rect,
                dock_hwnd,
                duration_ms,
                false,
                focus_gen,
            );
            true
        }
        DockClickAction::ActivateAppPreservingZOrder { .. } => {
            rt_click.set_last_dock_activated_app(Some(app_id));
            false
        }
        DockClickAction::HideForegroundAndSwitchPrevious { hide_hwnds, .. } => {
            pre_hide_hwnds.extend_from_slice(hide_hwnds);
            false
        }
        DockClickAction::SingleAppFocus { hide_others, .. } => {
            for (_, hwnds) in hide_others {
                pre_hide_hwnds.extend_from_slice(hwnds);
            }
            false
        }
        _ => false,
    }
}

fn dispatch_dock_click_bypass(
    action: &DockClickAction,
    app_id: &str,
    animations_disabled: bool,
    rt_click: &Arc<ShellRuntime>,
) -> bool {
    // 100% physical bypass path (window animations disabled or Genie inactive):
    // ZERO Genie overlay, ZERO thumbnail capture, ZERO WS_EX_LAYERED/SetLayeredWindowAttributes.
    match action {
        DockClickAction::MinimizeForegroundApp {
            primary_hwnd,
            all_hwnds,
        } if *primary_hwnd != 0 => {
            rt_click.set_last_dock_activated_app(None);
            rt_click.mark_dock_app_inactive(app_id);
            let p_hwnd = *primary_hwnd;
            let hwnds = all_hwnds.clone();
            crate::os_services::thread_pool::submit_mta(move || {
                let _suppress = animations_disabled.then(MinAnimateSuppressor::suppress);
                minimize_hwnd_group_direct(p_hwnd, &hwnds);
            });
            true
        }
        DockClickAction::RestoreMostRecentlyMinimized { .. }
        | DockClickAction::ActivateAppPreservingZOrder { .. } => {
            rt_click.set_last_dock_activated_app(Some(app_id));
            false
        }
        _ => false,
    }
}

fn try_route_dock_click_to_stage_manager(
    modifiers: DockModifiers,
    input: &DockClickInput,
    action: &DockClickAction,
    rt_click: &Arc<ShellRuntime>,
) -> bool {
    let Some(sm) = (!modifiers.ctrl && !modifiers.win && !modifiers.shift)
        .then(|| rt_click.stage_manager_handle())
        .flatten()
        .filter(|sm| sm.is_enabled())
    else {
        return false;
    };
    let Some(first_win) = input.windows.first() else {
        return false;
    };
    let mut active_mon = None;
    let mut bg_mon = None;
    let mut fallback_mon = None;
    let mut resolved_key = String::new();
    for w in &input.windows {
        let hwnd = windows::Win32::Foundation::HWND(w.hwnd as *mut std::ffi::c_void);
        let mon = sm
            .monitor_for_tracked_hwnd(w.hwnd)
            .unwrap_or_else(|| crate::os_services::stage_manager::filter::query_monitor_device_name(hwnd));
        let key = crate::os_services::stage_manager::filter::resolve_window_app_key(hwnd);
        if resolved_key.is_empty() && !key.is_empty() {
            resolved_key = key.clone();
        }
        if sm.is_app_in_active_stage(&mon, &key) {
            active_mon = Some((mon, key));
            break;
        }
        if bg_mon.is_none() && sm.is_app_in_background_sidebar(&mon, &key) {
            bg_mon = Some((mon, key));
        } else if fallback_mon.is_none() {
            fallback_mon = Some((mon, key));
        }
    }
    let (monitor, app_key) = active_mon
        .or(bg_mon)
        .or(fallback_mon)
        .unwrap_or_else(|| {
            let hwnd = windows::Win32::Foundation::HWND(first_win.hwnd as *mut std::ffi::c_void);
            (
                sm.monitor_for_tracked_hwnd(first_win.hwnd).unwrap_or_else(|| {
                    crate::os_services::stage_manager::filter::query_monitor_device_name(hwnd)
                }),
                resolved_key,
            )
        });
    let is_fg_min_intent = matches!(action, DockClickAction::MinimizeForegroundApp { .. });
    let is_active = sm.is_app_in_active_stage(&monitor, &app_key)
        || (is_fg_min_intent && input.windows.iter().any(|w| sm.is_enabled_and_manages(w.hwnd)));
    let is_bg = sm.is_app_in_background_sidebar(&monitor, &app_key);
    match crate::os_services::stage_manager::process_watch::decide_stage_dock_click_route(
        true,
        modifiers.alt,
        is_active,
        is_bg,
        is_fg_min_intent,
    ) {
        crate::os_services::stage_manager::process_watch::StageDockRoute::StageStashActiveApp => {
            rt_click.set_last_dock_activated_app(None);
            rt_click.mark_dock_app_inactive(&input.app_id);
            sm.eject_or_stash_active_app(&monitor, &app_key);
            true
        }
        crate::os_services::stage_manager::process_watch::StageDockRoute::StageActivateOrPull {
            alt_held,
        } => {
            rt_click.set_last_dock_activated_app(Some(&input.app_id));
            sm.on_dock_app_click(&monitor, &app_key, alt_held);
            true
        }
        crate::os_services::stage_manager::process_watch::StageDockRoute::PassThroughToDock => {
            false
        }
    }
}

/// Shared macOS Dock app-icon click executor used by both the primary Dock and floating
/// multi-monitor secondary Docks (routes virtual `rune:apps` to the monitor-aware Apps Launcher,
/// dismisses any open Window Fan, and dispatches Genie minimize/restore or `decide_dock_click`).
pub(crate) fn execute_dock_app_click(
    app_id: &str,
    trigger_monitor: Option<MonitorMetrics>,
    rt_click: &Arc<ShellRuntime>,
    pop_for_dock_click: &Arc<Mutex<PopoverController>>,
    dock_handle: &rune::AppHandle<DockState>,
    wake_surface: &dyn Fn(),
) {
    rt_click.dismiss_window_fan_visit();
    // A Dock click closes the menu the previous tray owner may still be showing (Steam / CEF
    // custom menus do not observe `WM_ACTIVATE`).
    cancel_previous_tray_menu_owner();
    if rt_click.take_dock_long_press_consumed()
        || rt_click.is_dock_drag_active()
        || rt_click.take_dock_drag_click_suppressed()
    {
        rt_click.clear_dock_press_snapshot();
        dock_handle.update(|state, _| {
            let _ = state.take_suppressed_click();
        });
        return;
    }
    let press_snapshot = rt_click
        .take_dock_press_snapshot()
        .filter(|snap| snap.pressed_app_id.as_deref().is_none_or(|id| id == app_id));
    if let Ok(mut ctrl) = pop_for_dock_click.lock() {
        ctrl.close_deferred(rt_click);
    }
    if is_virtual_apps_launcher_id(app_id) {
        let _ = rt_click.advance_focus_intent_gen();
        rt_click.toggle_apps_launcher(trigger_monitor);
        return;
    }
    // Hardware micro-switch bounce (< 45 ms on the same icon) never reaches the Genie FSM.
    if !shell_win32::global_genie_click_bounce_filter_accept(app_id, Instant::now()) {
        return;
    }
    let modifiers = read_dock_click_modifiers();
    // Shift + Left Click explicitly requests a fresh instance (multi-instance escape hatch),
    // skipping Genie minimize/restore and Single-Instance Reuse wake checks.
    if modifiers.shift && !modifiers.ctrl && !modifiers.win && !modifiers.alt {
        execute_shift_new_instance_click(app_id, rt_click, dock_handle, wake_surface);
        return;
    }
    // Genie FSM FIRST: a live session for any window of this app is reversed in place without
    // consulting the lagging IsIconic / GetForegroundWindow (which already flipped the instant the
    // previous SC_RESTORE was posted). Only an Idle HWND falls through to the Win32 PointerDown
    // snapshot decision below.
    if try_reverse_active_genie_session(app_id, rt_click) {
        return;
    }
    let Some((_slot_idx, input)) = rt_click.build_dock_click_input_with_press_snapshot(
        app_id,
        modifiers,
        press_snapshot.as_ref(),
    ) else {
        return;
    };
    let action = decide_dock_click(&input);
    if try_route_dock_click_to_stage_manager(modifiers, &input, &action, rt_click) {
        return;
    }
    if matches!(
        action,
        DockClickAction::LaunchApp { .. } | DockClickAction::ReopenEmptyRunningApp { .. }
    ) {
        launch_dock_app_or_reopen(&input, rt_click, dock_handle);
        return;
    }

    let focus_gen = rt_click.advance_focus_intent_gen();
    let mut pre_hide_hwnds: Vec<isize> = Vec::new();
    let animations_disabled = rt_click.are_window_animations_disabled();
    let genie_client = (!animations_disabled).then(|| rt_click.genie_client()).flatten();
    let relaunch_path = input.effective_launch_path().map(Path::to_path_buf);
    let handled = if let Some(ref client) = genie_client {
        dispatch_dock_click_with_genie(
            &action,
            &input.app_id,
            client,
            relaunch_path.as_deref(),
            rt_click,
            focus_gen,
            &mut pre_hide_hwnds,
        )
    } else {
        dispatch_dock_click_bypass(&action, &input.app_id, animations_disabled, rt_click)
    };
    if handled {
        return;
    }

    let non_genie_restore_hwnd = match action {
        DockClickAction::RestoreMostRecentlyMinimized { hwnd } => Some(hwnd),
        _ => None,
    };
    let is_pure_activate_without_unhide = matches!(
        action,
        DockClickAction::ActivateAppPreservingZOrder {
            ref unhide_hwnds,
            ..
        } if unhide_hwnds.is_empty()
    );
    thread::spawn(move || {
        if !animations_disabled
            && let Some(ref client) = genie_client
        {
            for h in pre_hide_hwnds {
                if let Some(snap) = capture_window_bgra(h) {
                    client.cache_pre_capture(h, snap);
                }
            }
        }
        if let Some(hwnd) = non_genie_restore_hwnd {
            let _suppress = animations_disabled.then(MinAnimateSuppressor::suppress);
            if shell_win32::is_focus_intent_current(focus_gen) {
                if let Err(err) = restore_or_reopen_hwnd(hwnd, relaunch_path.as_deref()) {
                    eprintln!("[shell-app] restore_or_reopen_hwnd failed: {err}");
                }
            } else {
                restore_window_no_activate(hwnd);
            }
            return;
        }
        if is_pure_activate_without_unhide && !shell_win32::is_focus_intent_current(focus_gen) {
            return;
        }
        let _suppress = animations_disabled.then(MinAnimateSuppressor::suppress);
        let mut ops = Win32WindowActionOps;
        if let Err(err) = execute_dock_click(&mut ops, &input) {
            eprintln!("[shell-app] execute_dock_click failed: {err}");
        }
    });
}

/// Handles a middle-button (scroll-wheel) press on a Dock icon: enforces the `300 ms` debounce
/// guard and spawns a fresh application instance without hiding or toggling existing windows.
pub(crate) fn execute_dock_app_middle_click(
    app_id: &str,
    rt_click: &Arc<ShellRuntime>,
    pop_for_dock_click: &Arc<Mutex<PopoverController>>,
    dock_handle: &rune::AppHandle<DockState>,
    wake_surface: &dyn Fn(),
) {
    rt_click.dismiss_window_fan_visit();
    cancel_previous_tray_menu_owner();
    if rt_click.is_dock_drag_active() || is_virtual_apps_launcher_id(app_id) {
        return;
    }
    if let Ok(mut ctrl) = pop_for_dock_click.lock() {
        ctrl.close_deferred(rt_click);
    }

    let entry_opt = rt_click.find_dock_entry_by_app_id(app_id);
    let (title, exe_path, launch_path, is_running, is_bg_resident) = match entry_opt {
        Some(ref e) => (
            e.title.clone(),
            e.exe_path.clone(),
            e.launch_path.clone(),
            e.is_running,
            rt_click.is_entry_background_tray_resident(e),
        ),
        None => (app_id.to_string(), None, None, false, false),
    };
    let target = crate::os_services::AppTargetSpec::from_dock_fields(
        app_id.to_string(),
        title,
        exe_path,
        launch_path,
        None,
    );
    let keys = crate::os_services::target_lookup_keys(&target);
    if !rt_click.accept_middle_click_for_app(&keys, Instant::now()) {
        return;
    }
    let _ = rt_click.advance_focus_intent_gen();
    allow_set_foreground_window_any();
    let tx_id = rt_click.begin_launch_transaction(&target);
    if !is_running && !is_bg_resident && !rt_click.effective_reduce_motion() {
        let bounce_id = app_id.to_string();
        rt_click.mark_app_launch_bouncing(&bounce_id, true);
        dock_handle.update_if(move |state, tx| {
            if let Some(live_idx) = state.find_live_app_index(&bounce_id) {
                state.trigger_launch_bounce(live_idx);
                tx.live_only();
                tx.wake_after(Duration::ZERO);
            }
            false
        });
        wake_surface();
    }
    crate::os_services::launch_new_instance_from_runtime(
        "Dock-MiddleClick",
        Arc::clone(rt_click),
        target,
        Some(tx_id),
        None,
    );
}

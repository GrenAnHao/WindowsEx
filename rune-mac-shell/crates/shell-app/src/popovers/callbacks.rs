//! `PopoverCallbacks` wiring, smooth window placement animation, and Win32 menu/Dock action
//! dispatch.

use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use shell_ui::{
    ControlCenterSheetKind, ControlCenterState, DownloadsStackAction, NetworkMenuTab,
    PopoverCallbacks, PopoverContent, ShellAction, UiLocale, parse_downloads_stack_action,
    parse_window_fan_action,
};
use shell_win32::{
    DesktopWindowPlacement, DockAppEntry, DockModifiers, MinAnimateSuppressor, MonitorMetrics,
    PinnedShortcut, Win32WindowActionOps, WindowActionOps, WindowResizeAnimator,
    capture_window_bgra, close_all_windows, close_all_windows_for_app_hwnd, close_window,
    compute_usable_desktop_window_rect, compute_window_resize_duration_ms_from_rects,
    copy_text_to_clipboard, empty_recycle_bin, execute_dock_click, focus_specific_hwnd,
    force_quit_app, force_quit_app_by_hwnd, force_quit_window_process, hidden_app_hwnds,
    is_hwnd_app_hidden, lock_workstation, log_warn, minimize_all_windows_for_app_hwnd,
    minimize_window, open_computer_management, open_device_manager, open_disk_management,
    open_event_viewer, open_file_explorer, open_installed_apps, open_network_adapters_cpl,
    open_network_connections, open_path_safely, open_power_options, open_recycle_bin,
    open_run_dialog, open_settings_uri, open_system_about_settings, open_system_information,
    open_system_settings, open_task_manager, open_terminal, open_windows_search, pick_icon_file,
    query_monitor_metrics_for_hwnd, query_usable_desktop_rect_for_hwnd_on_active_dock, quit_app,
    resolve_downloads_folder, restart_system, restore_or_reopen_hwnd, reveal_in_explorer,
    set_desktop_icons_visible, shutdown_system, sign_out_user, sleep_system, toggle_show_desktop,
    toggle_window_topmost,
};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, IsIconic, IsWindow, IsZoomed, SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_NOZORDER,
    SetWindowPos, ShowWindow,
};

use crate::layout::{dock_resting_reserve_px_for_pill_height, menubar_height_px_for_scale};
use crate::spotlight::SpotlightController;
use crate::state::ShellRuntime;

use super::control_center::{apply_locale_everywhere, build_control_center_state};
use super::controller::PopoverController;
use super::notification_center::build_notification_center_state;
use super::window_fan::handle_window_fan_select_action;

fn push_control_center_if_changed(runtime: &ShellRuntime, next_cc: ControlCenterState) {
    runtime.popover_handle.update_if(move |state, _| match &state.content {
        PopoverContent::ControlCenter(cur) if *cur != next_cc => {
            state.update_control_center(next_cc);
            true
        }
        _ => false,
    });
}

/// Builds the full [`PopoverCallbacks`] wired to all MenuBar menus, Dock context menus,
/// Recycle Bin actions, Control Center controls, and one-click `中文 | EN` language switching.
#[allow(clippy::too_many_lines)]
pub fn build_popover_callbacks(
    runtime: Arc<ShellRuntime>,
    popovers: Arc<Mutex<PopoverController>>,
    spotlight: Arc<Mutex<SpotlightController>>,
) -> PopoverCallbacks {
    // 1. Unified menu item dispatch
    let rt_menu = Arc::clone(&runtime);
    let pop_menu = Arc::clone(&popovers);
    let sp_menu = Arc::clone(&spotlight);
    let on_menu_action = Arc::new(move |action_id: &str| {
        if action_id == "apple:about" {
            if let Ok(mut ctrl) = pop_menu.lock() {
                ctrl.switch_to_about_pc(&rt_menu, &pop_menu);
            }
            return;
        }

        // Capture monitor context before closing so monitor-aware actions (e.g. "apps:open",
        // "ws:spotlight") open on the triggering display.
        let (trigger_monitor, trigger_monitor_id) = pop_menu
            .lock()
            .ok()
            .map(|ctrl| (ctrl.active_monitor_metrics(), ctrl.active_monitor_id()))
            .unwrap_or((None, None));

        // Dismiss popover cleanly before executing the selected menu action.
        if let Ok(mut ctrl) = pop_menu.lock() {
            ctrl.close(&rt_menu);
        }

        dispatch_menu_action(
            action_id,
            trigger_monitor,
            trigger_monitor_id,
            &rt_menu,
            &pop_menu,
            &sp_menu,
        );
    });

    // 2. Control Center volume slider (routes non-blocking through persistent `AUDIO_ACTOR` + 300ms override)
    let rt_vol = Arc::clone(&runtime);
    let on_volume_change = Arc::new(move |vol: u8| {
        let scalar = (vol.min(100) as f32) / 100.0;
        rt_vol.apply_user_volume_input(scalar, true);
    });

    // 2b. Control Center Display brightness slider (routes non-blocking via `\\.\LCD` IOCTL actor)
    let rt_bright = Arc::clone(&runtime);
    let on_brightness_change = Arc::new(move |pct: u8| {
        rt_bright.apply_user_brightness_input(pct);
    });

    // 3. Control Center mute toggle (non-blocking `AUDIO_ACTOR` + 300ms override)
    let rt_mute = Arc::clone(&runtime);
    let on_toggle_mute = Arc::new(move || {
        let _ = rt_mute.apply_user_mute_toggle();
    });

    // 3b. Control Center Sound output device floating sheet refresh + `IPolicyConfig` select
    let rt_out_tog = Arc::clone(&runtime);
    let on_toggle_sound_outputs = Arc::new(move || {
        if !rt_out_tog.is_headless
            && let Some(hub) = rt_out_tog.os_services_hub()
        {
            hub.refresh_audio_outputs_async();
        }
    });

    let rt_out_sel = Arc::clone(&runtime);
    let on_select_audio_output = Arc::new(move |device_id: &str| {
        rt_out_sel.select_audio_output_device(device_id.to_string());
    });

    // 4. Control Center WinRT GSMTC media buttons (event-driven via `OsServicesHub`, 0 polling)
    let rt_prev = Arc::clone(&runtime);
    let on_media_prev = Arc::new(move || rt_prev.media_skip_previous());

    let rt_pp = Arc::clone(&runtime);
    let on_media_play_pause = Arc::new(move || rt_pp.media_toggle_play_pause());

    let rt_next = Arc::clone(&runtime);
    let on_media_next = Arc::new(move || rt_next.media_skip_next());

    // 5. Control Center Dock Auto-Hide toggle (persisted to settings.json)
    let rt_auto = Arc::clone(&runtime);
    let on_toggle_autohide = Arc::new(move || {
        let _ = rt_auto.toggle_dock_auto_hide();
        let next_cc = build_control_center_state(&rt_auto);
        push_control_center_if_changed(&rt_auto, next_cc);
    });

    // 6. Control Center Desktop Icons toggle (`0ms` optimistic UI + MTA reconciliation)
    let rt_desk = Arc::clone(&runtime);
    let on_toggle_desktop_icons = Arc::new(move || {
        let current = rt_desk.desktop_icons_visible.load(Ordering::Acquire);
        let target = !current;
        rt_desk.desktop_icons_visible.store(target, Ordering::Release);
        let optimistic_cc = build_control_center_state(&rt_desk);
        push_control_center_if_changed(&rt_desk, optimistic_cc);
        let rt = Arc::clone(&rt_desk);
        crate::os_services::thread_pool::submit_mta(move || match set_desktop_icons_visible(target) {
            Ok(now_visible) => {
                rt.desktop_icons_visible
                    .store(now_visible, Ordering::Release);
                let next_cc = build_control_center_state(&rt);
                push_control_center_if_changed(&rt, next_cc);
            }
            Err(err) => {
                eprintln!("[shell-app] set_desktop_icons_visible failed: {err}");
                rt.desktop_icons_visible.store(current, Ordering::Release);
                let revert_cc = build_control_center_state(&rt);
                push_control_center_if_changed(&rt, revert_cc);
            }
        });
    });

    // 7. Control Center Independent Wired / Wi-Fi / Bluetooth toggles & Floating Sheet callbacks.
    // Primary Bento view NEVER opens `ms-settings:`; settings URIs live strictly on sheet footers!
    let rt_wired_tog = Arc::clone(&runtime);
    let on_toggle_wired = Arc::new(move |if_index: u32, enable: bool| {
        let rt = Arc::clone(&rt_wired_tog);
        if let Some(hub) = rt.os_services_hub() {
            let rt_done = Arc::clone(&rt);
            hub.set_ethernet_adapter_enabled_async(if_index, enable, move |res| match res {
                crate::os_services::EthernetToggleResult::Success(snap) => {
                    {
                        let mut guard = rt_done
                            .last_ethernet_status
                            .write()
                            .unwrap_or_else(|e| e.into_inner());
                        *guard = snap;
                    }
                    rt_done.sync_menubar_network_icon();
                    *rt_done
                        .cc_wired_permission_hint
                        .write()
                        .unwrap_or_else(|e| e.into_inner()) = None;
                    let next_cc = build_control_center_state(&rt_done);
                    rt_done.popover_handle.update(move |state, _| {
                        state.update_control_center(next_cc.clone());
                        state.update_network_menu(next_cc);
                    });
                }
                crate::os_services::EthernetToggleResult::PermissionDenied
                | crate::os_services::EthernetToggleResult::Failed(_) => {
                    let hint = rt_done.locale().strings().cc_wired_admin_hint.to_string();
                    *rt_done
                        .cc_wired_permission_hint
                        .write()
                        .unwrap_or_else(|e| e.into_inner()) = Some(hint);
                    let next_cc = build_control_center_state(&rt_done);
                    rt_done.popover_handle.update(move |state, tx| {
                        if matches!(state.content, PopoverContent::NetworkMenu(_)) {
                            state.update_network_menu(next_cc);
                            state.switch_cc_network_sheet(ControlCenterSheetKind::Wired);
                        } else {
                            state.update_control_center(next_cc);
                            state.open_cc_floating_sheet(ControlCenterSheetKind::Wired, Some(tx));
                        }
                    });
                }
            });
        }
    });

    let on_copy_ip = Arc::new(move |ip: &str| {
        if let Err(err) = copy_text_to_clipboard(ip) {
            eprintln!("[shell-app] copy_text_to_clipboard failed: {err}");
        }
    });

    let rt_wifi_tog = Arc::clone(&runtime);
    let on_toggle_wifi = Arc::new(move || {
        let next = !rt_wifi_tog.last_wifi_radio_on.load(Ordering::Acquire);
        rt_wifi_tog.set_wifi_radio_enabled(next);
    });

    let rt_bt_tog = Arc::clone(&runtime);
    let on_toggle_bluetooth = Arc::new(move || {
        let next = {
            let bt = rt_bt_tog
                .last_bluetooth_status
                .read()
                .unwrap_or_else(|e| e.into_inner());
            !bt.enabled
        };
        rt_bt_tog.set_bluetooth_radio_enabled(next);
    });

    let rt_sheet = Arc::clone(&runtime);
    let pop_sheet = Arc::clone(&popovers);
    let on_cc_sheet_changed = Arc::new(move |sheet: Option<ControlCenterSheetKind>| {
        if let Some(next_tab) = match sheet {
            Some(ControlCenterSheetKind::Wifi) => Some(NetworkMenuTab::Wifi),
            Some(ControlCenterSheetKind::Wired) => Some(NetworkMenuTab::Wired),
            _ => None,
        } && let Ok(mut ctrl) = pop_sheet.try_lock()
            && let Some(PopoverContent::NetworkMenu(ref mut nm)) = ctrl.active_content
        {
            nm.active_tab = next_tab;
        }
        let Some(hub) = rt_sheet.os_services_hub() else {
            return;
        };
        match sheet {
            Some(ControlCenterSheetKind::Wired) => {
                hub.stop_bluetooth_nearby_scan();
                rt_sheet.cc_bt_scanning_nearby.store(false, Ordering::Release);
                hub.refresh_ethernet_async();
            }
            Some(ControlCenterSheetKind::Wifi) => {
                hub.stop_bluetooth_nearby_scan();
                rt_sheet.cc_bt_scanning_nearby.store(false, Ordering::Release);
                rt_sheet.cc_wifi_scanning.store(true, Ordering::Release);
                let next_cc = build_control_center_state(&rt_sheet);
                rt_sheet.popover_handle.update(move |state, _| {
                    state.update_control_center(next_cc.clone());
                    state.update_network_menu(next_cc);
                });
                hub.open_wifi_sheet_scan_async();
            }
            Some(ControlCenterSheetKind::Bluetooth) => {
                rt_sheet.cc_bt_scanning_nearby.store(true, Ordering::Release);
                let next_cc = build_control_center_state(&rt_sheet);
                rt_sheet.popover_handle.update(move |state, _| {
                    state.update_control_center(next_cc);
                });
                hub.refresh_bluetooth_devices_async();
                hub.start_bluetooth_nearby_scan();
            }
            Some(ControlCenterSheetKind::Sound) | None => {
                hub.stop_bluetooth_nearby_scan();
                rt_sheet.clear_cc_transient_sheet_state();
            }
        }
    });

    let rt_wifi_saved = Arc::clone(&runtime);
    let on_wifi_connect_saved = Arc::new(move |ssid: &str, guid: u128| {
        *rt_wifi_saved
            .cc_wifi_connecting_ssid
            .write()
            .unwrap_or_else(|e| e.into_inner()) = Some(ssid.to_string());
        *rt_wifi_saved
            .cc_wifi_status_error
            .write()
            .unwrap_or_else(|e| e.into_inner()) = None;
        if let Some(hub) = rt_wifi_saved.os_services_hub() {
            let rt_done = Arc::clone(&rt_wifi_saved);
            let adapter_guid = (guid != 0).then_some(guid);
            hub.connect_wifi_saved_async(ssid.to_string(), adapter_guid, move |res| {
                *rt_done
                    .cc_wifi_connecting_ssid
                    .write()
                    .unwrap_or_else(|e| e.into_inner()) = None;
                if let Err(err) = res {
                    *rt_done
                        .cc_wifi_status_error
                        .write()
                        .unwrap_or_else(|e| e.into_inner()) = Some(err);
                }
                let next_cc = build_control_center_state(&rt_done);
                rt_done.popover_handle.update(move |state, _| {
                    state.update_control_center(next_cc.clone());
                    state.update_network_menu(next_cc);
                });
            });
        }
    });

    let rt_wifi_pw = Arc::clone(&runtime);
    let on_wifi_connect_password = Arc::new(
        move |ssid: &str, pw_bytes: &[u8], sec_tag: &str, cipher_tag: &str, guid: u128| {
            *rt_wifi_pw
                .cc_wifi_connecting_ssid
                .write()
                .unwrap_or_else(|e| e.into_inner()) = Some(ssid.to_string());
            *rt_wifi_pw
                .cc_wifi_status_error
                .write()
                .unwrap_or_else(|e| e.into_inner()) = None;
            let tkip = cipher_tag.eq_ignore_ascii_case("TKIP");
            let security = match sec_tag {
                "WPA3" => crate::os_services::WifiSecurity::Wpa3,
                "WPA" => crate::os_services::WifiSecurity::Wpa { tkip },
                "Open" => crate::os_services::WifiSecurity::Open,
                "WEP" => crate::os_services::WifiSecurity::Wep { shared: false },
                _ => crate::os_services::WifiSecurity::Wpa2 { tkip },
            };
            let raw_ssid = rt_wifi_pw
                .last_wifi_networks
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .find(|n| n.ssid == ssid)
                .map(|n| n.raw_ssid.clone())
                .unwrap_or_else(|| ssid.as_bytes().to_vec());
            let mut key_bytes = pw_bytes.to_vec();
            if let Some(hub) = rt_wifi_pw.os_services_hub() {
                let rt_done = Arc::clone(&rt_wifi_pw);
                let adapter_guid = (guid != 0).then_some(guid);
                hub.connect_wifi_personal_async(
                    ssid.to_string(),
                    raw_ssid,
                    security,
                    key_bytes,
                    adapter_guid,
                    move |res| {
                        *rt_done
                            .cc_wifi_connecting_ssid
                            .write()
                            .unwrap_or_else(|e| e.into_inner()) = None;
                        if let Err(err) = res {
                            *rt_done
                                .cc_wifi_status_error
                                .write()
                                .unwrap_or_else(|e| e.into_inner()) = Some(err);
                        }
                        let next_cc = build_control_center_state(&rt_done);
                        rt_done.popover_handle.update(move |state, _| {
                            state.update_control_center(next_cc.clone());
                            state.update_network_menu(next_cc);
                        });
                    },
                );
            } else {
                key_bytes.fill(0);
            }
        },
    );

    let rt_wifi_disc = Arc::clone(&runtime);
    let on_wifi_disconnect = Arc::new(move || {
        if let Some(hub) = rt_wifi_disc.os_services_hub() {
            hub.disconnect_wifi_async();
        }
    });

    let pop_pw_focus = Arc::clone(&popovers);
    let on_wifi_password_focus_changed = Arc::new(move |wants_focus: bool| {
        if let Ok(ctrl) = pop_pw_focus.lock() {
            ctrl.set_keyboard_focusable(wants_focus);
        }
    });

    let rt_bt_dev = Arc::clone(&runtime);
    let on_bt_toggle_device = Arc::new(
        move |device_id: &str, container_id: Option<&str>, currently_connected: bool| {
            rt_bt_dev
                .cc_bt_connecting_ids
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .insert(device_id.to_string());
            if let Some(hub) = rt_bt_dev.os_services_hub() {
                let rt_done = Arc::clone(&rt_bt_dev);
                let id_done = device_id.to_string();
                let target_connect = !currently_connected;
                hub.toggle_bluetooth_audio_async(
                    device_id.to_string(),
                    container_id.map(str::to_string),
                    target_connect,
                    move |res| {
                        rt_done
                            .cc_bt_connecting_ids
                            .write()
                            .unwrap_or_else(|e| e.into_inner())
                            .remove(&id_done);
                        if let Err(err) = res {
                            *rt_done
                                .cc_bt_status_hint
                                .write()
                                .unwrap_or_else(|e| e.into_inner()) = Some(err);
                        } else {
                            *rt_done
                                .cc_bt_status_hint
                                .write()
                                .unwrap_or_else(|e| e.into_inner()) = None;
                        }
                        if let Some(h) = rt_done.os_services_hub() {
                            h.refresh_bluetooth_devices_async();
                        }
                        let next_cc = build_control_center_state(&rt_done);
                        rt_done.popover_handle.update(move |state, _| {
                            state.update_control_center(next_cc);
                        });
                    },
                );
            }
        },
    );

    let rt_bt_pair = Arc::clone(&runtime);
    let on_bt_pair_device = Arc::new(move |device_id: &str| {
        rt_bt_pair
            .cc_bt_connecting_ids
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(device_id.to_string());
        if let Some(hub) = rt_bt_pair.os_services_hub() {
            let rt_done = Arc::clone(&rt_bt_pair);
            let id_done = device_id.to_string();
            hub.pair_bluetooth_device_async(device_id.to_string(), None, move |outcome| {
                rt_done
                    .cc_bt_connecting_ids
                    .write()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&id_done);
                if !outcome.paired && !outcome.message.trim().is_empty() {
                    *rt_done
                        .cc_bt_status_hint
                        .write()
                        .unwrap_or_else(|e| e.into_inner()) = Some(outcome.message);
                } else {
                    *rt_done
                        .cc_bt_status_hint
                        .write()
                        .unwrap_or_else(|e| e.into_inner()) = None;
                }
                let next_cc = build_control_center_state(&rt_done);
                rt_done.popover_handle.update(move |state, _| {
                    state.update_control_center(next_cc);
                });
            });
        }
    });

    // Floating-sheet bottom footer ONLY settings launchers:
    let make_settings_opener = |uri: &'static str| {
        let rt_s = Arc::clone(&runtime);
        let pop_s = Arc::clone(&popovers);
        Arc::new(move || {
            if let Ok(mut ctrl) = pop_s.lock() {
                ctrl.close(&rt_s);
            }
            thread::spawn(move || {
                if let Err(err) = open_settings_uri(uri) {
                    eprintln!("[shell-app] open {uri} failed: {err}");
                }
            });
        })
    };
    let on_open_ethernet_settings = make_settings_opener("ms-settings:network-ethernet");
    let on_open_wifi_settings = make_settings_opener("ms-settings:network-wifi");
    let on_open_bluetooth_settings = make_settings_opener("ms-settings:bluetooth");
    let on_open_sound_settings = make_settings_opener("ms-settings:sound");

    // 8. One-click `中文 | EN` segmented switch in Control Center
    let rt_lang = Arc::clone(&runtime);
    let pop_lang = Arc::clone(&popovers);
    let sp_lang = Arc::clone(&spotlight);
    let on_set_locale = Arc::new(move |next_locale: UiLocale| {
        if rt_lang.locale() != next_locale {
            apply_locale_everywhere(next_locale, &rt_lang, &pop_lang, &sp_lang);
        }
    });

    // 8b. Control Center Reduce Motion Bento toggle
    let rt_rm = Arc::clone(&runtime);
    let on_toggle_reduce_motion = Arc::new(move || {
        let _ = rt_rm.toggle_reduce_motion_override();
        let next_cc = build_control_center_state(&rt_rm);
        push_control_center_if_changed(&rt_rm, next_cc);
    });

    // 8c. Control Center / Notification Center Do Not Disturb toggle
    let rt_dnd = Arc::clone(&runtime);
    let on_toggle_do_not_disturb = Arc::new(move || {
        let _ = rt_dnd.toggle_do_not_disturb();
        let next_cc = build_control_center_state(&rt_dnd);
        let next_nc = build_notification_center_state(&rt_dnd);
        rt_dnd.popover_handle.update_if(move |state, _| match &state.content {
            PopoverContent::ControlCenter(cur) if *cur != next_cc => {
                state.update_control_center(next_cc);
                true
            }
            PopoverContent::NotificationCenter(cur)
                if cur.do_not_disturb != next_nc.do_not_disturb
                    || cur.items != next_nc.items
                    || cur.locale != next_nc.locale
                    || (!next_nc.expanded_groups.is_empty()
                        && cur.expanded_groups != next_nc.expanded_groups) =>
            {
                state.update_notification_center(next_nc);
                true
            }
            _ => false,
        });
    });

    // 8d. Control Center Night Light (CloudStore) & Energy Saver (`powrprof.dll` overlay) toggles
    let rt_nl = Arc::clone(&runtime);
    let on_toggle_night_light = Arc::new(move || {
        rt_nl.toggle_night_light();
    });

    let rt_es = Arc::clone(&runtime);
    let on_toggle_energy_saver = Arc::new(move || {
        rt_es.toggle_energy_saver();
    });

    // 8e. Notification Center activate, single-dismiss, group-dismiss, group-toggle, clear-all,
    // and system notification settings
    let rt_nc_activate = Arc::clone(&runtime);
    let pop_nc_activate = Arc::clone(&popovers);
    let on_activate_notification = Arc::new(move |id: u32| {
        if let Ok(mut ctrl) = pop_nc_activate.lock() {
            ctrl.close(&rt_nc_activate);
        }
        rt_nc_activate.activate_notification(id);
    });

    let rt_nc_dismiss = Arc::clone(&runtime);
    let pop_nc_dismiss = Arc::clone(&popovers);
    let on_dismiss_notification = Arc::new(move |id: u32| {
        rt_nc_dismiss.dismiss_notification(id);
        if let Ok(mut ctrl) = pop_nc_dismiss.lock() {
            ctrl.refresh_open_notification_center_in_place(&rt_nc_dismiss, &pop_nc_dismiss);
        }
    });

    let rt_nc_dismiss_group = Arc::clone(&runtime);
    let pop_nc_dismiss_group = Arc::clone(&popovers);
    let on_dismiss_notification_group = Arc::new(move |group_key: &str| {
        rt_nc_dismiss_group.dismiss_notification_group(group_key);
        if let Ok(mut ctrl) = pop_nc_dismiss_group.lock() {
            ctrl.refresh_open_notification_center_in_place(
                &rt_nc_dismiss_group,
                &pop_nc_dismiss_group,
            );
        }
    });

    let rt_nc_toggle_group = Arc::clone(&runtime);
    let pop_nc_toggle_group = Arc::clone(&popovers);
    let on_toggle_notification_group = Arc::new(move |group_key: &str| {
        rt_nc_toggle_group.toggle_notification_group_expanded(group_key);
        if let Ok(mut ctrl) = pop_nc_toggle_group.lock() {
            ctrl.refresh_open_notification_center_in_place(
                &rt_nc_toggle_group,
                &pop_nc_toggle_group,
            );
        }
    });

    let rt_nc_clear = Arc::clone(&runtime);
    let pop_nc_clear = Arc::clone(&popovers);
    let on_clear_all_notifications = Arc::new(move || {
        rt_nc_clear.clear_all_notifications();
        if let Ok(mut ctrl) = pop_nc_clear.lock() {
            ctrl.refresh_open_notification_center_in_place(&rt_nc_clear, &pop_nc_clear);
        }
    });

    let rt_nc_settings = Arc::clone(&runtime);
    let pop_nc_settings = Arc::clone(&popovers);
    let on_open_notification_settings = Arc::new(move || {
        if let Ok(mut ctrl) = pop_nc_settings.lock() {
            ctrl.close(&rt_nc_settings);
        }
        thread::spawn(|| {
            if let Err(err) = open_settings_uri("ms-settings:notifications") {
                eprintln!("[shell-app] open Notification settings failed: {err}");
            }
        });
    });

    // 9. Dismiss callback (Escape / Done inside Rune view)
    let rt_dismiss = Arc::clone(&runtime);
    let pop_dismiss = Arc::clone(&popovers);
    let on_dismiss = Arc::new(move || {
        if let Ok(mut ctrl) = pop_dismiss.lock() {
            ctrl.close(&rt_dismiss);
        }
    });

    PopoverCallbacks {
        on_menu_action: Some(on_menu_action),
        on_volume_change: Some(on_volume_change),
        on_brightness_change: Some(on_brightness_change),
        on_toggle_mute: Some(on_toggle_mute),
        on_toggle_sound_outputs: Some(on_toggle_sound_outputs),
        on_select_audio_output: Some(on_select_audio_output),
        on_media_prev: Some(on_media_prev),
        on_media_play_pause: Some(on_media_play_pause),
        on_media_next: Some(on_media_next),
        on_toggle_autohide: Some(on_toggle_autohide),
        on_toggle_desktop_icons: Some(on_toggle_desktop_icons),
        on_toggle_reduce_motion: Some(on_toggle_reduce_motion),
        on_toggle_do_not_disturb: Some(on_toggle_do_not_disturb),
        on_toggle_night_light: Some(on_toggle_night_light),
        on_toggle_energy_saver: Some(on_toggle_energy_saver),
        on_toggle_wired: Some(on_toggle_wired),
        on_copy_ip: Some(on_copy_ip),
        on_toggle_wifi: Some(on_toggle_wifi),
        on_toggle_bluetooth: Some(on_toggle_bluetooth),
        on_open_bluetooth: None,
        on_open_network: None,
        on_cc_sheet_changed: Some(on_cc_sheet_changed),
        on_wifi_connect_saved: Some(on_wifi_connect_saved),
        on_wifi_connect_password: Some(on_wifi_connect_password),
        on_wifi_disconnect: Some(on_wifi_disconnect),
        on_wifi_password_focus_changed: Some(on_wifi_password_focus_changed),
        on_bt_toggle_device: Some(on_bt_toggle_device),
        on_bt_pair_device: Some(on_bt_pair_device),
        on_open_ethernet_settings: Some(on_open_ethernet_settings),
        on_open_wifi_settings: Some(on_open_wifi_settings),
        on_open_bluetooth_settings: Some(on_open_bluetooth_settings),
        on_open_sound_settings: Some(on_open_sound_settings),
        on_activate_notification: Some(on_activate_notification),
        on_dismiss_notification: Some(on_dismiss_notification),
        on_dismiss_notification_group: Some(on_dismiss_notification_group),
        on_toggle_notification_group: Some(on_toggle_notification_group),
        on_clear_all_notifications: Some(on_clear_all_notifications),
        on_open_notification_settings: Some(on_open_notification_settings),
        on_set_locale: Some(on_set_locale),
        on_dismiss: Some(on_dismiss),
    }
}

fn query_dwm_frame_insets(hwnd: HWND) -> (i32, i32, i32, i32) {
    let mut win = RECT::default();
    let mut ext = RECT::default();
    unsafe {
        if GetWindowRect(hwnd, &mut win).is_err() {
            return (0, 0, 0, 0);
        }
        let hr = DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut ext as *mut RECT).cast(),
            std::mem::size_of::<RECT>() as u32,
        );
        if hr.is_err() {
            return (0, 0, 0, 0);
        }
    }
    (
        (ext.left - win.left).max(0),
        (ext.top - win.top).max(0),
        (win.right - ext.right).max(0),
        (win.bottom - ext.bottom).max(0),
    )
}

fn set_window_rect_px(hwnd: HWND, rect: RECT) {
    let w = (rect.right - rect.left).max(1);
    let h = (rect.bottom - rect.top).max(1);
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            None,
            rect.left,
            rect.top,
            w,
            h,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

/// Animates `target_hwnd` cleanly into one of the macOS 3-state usable-desktop window placements
/// (`Fill`, `LeftHalf`, `RightHalf`, `Center75Percent`) using `MotionConfig` timing (`0ms` snap
/// under `Reduce Motion`).
pub fn animate_window_placement(
    target_hwnd: isize,
    placement: DesktopWindowPlacement,
    runtime: &Arc<ShellRuntime>,
) {
    if target_hwnd == 0 || runtime.is_own_hwnd(target_hwnd) {
        return;
    }
    let cfg = runtime.current_motion_config();
    let reduce_motion =
        runtime.effective_reduce_motion() || runtime.are_window_animations_disabled();
    let dock_auto_hide = runtime.dock_auto_hide_enabled.load(Ordering::Acquire);
    let dock_pill_height_dip = runtime.current_dock_pill_height_dip();
    let active_dock_hmon = runtime.active_dock_monitor();
    crate::os_services::thread_pool::submit_mta(move || {
        let hwnd = HWND(target_hwnd as *mut std::ffi::c_void);
        if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
            return;
        }
        if unsafe { IsIconic(hwnd) }.as_bool() {
            let _suppress = reduce_motion.then(MinAnimateSuppressor::suppress);
            let _ = restore_or_reopen_hwnd(target_hwnd, None);
        } else if unsafe { IsZoomed(hwnd) }.as_bool() {
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            }
        }
        let mut from_rect = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut from_rect) }.is_err() {
            return;
        }
        let insets = query_dwm_frame_insets(hwnd);
        let metrics = query_monitor_metrics_for_hwnd(target_hwnd);
        let scale = f64::from(metrics.scale);
        let menubar_h = menubar_height_px_for_scale(scale);
        let dock_reserve = dock_resting_reserve_px_for_pill_height(dock_pill_height_dip, scale);
        let usable = query_usable_desktop_rect_for_hwnd_on_active_dock(
            target_hwnd,
            active_dock_hmon,
            menubar_h,
            dock_reserve,
            dock_auto_hide,
        );
        let to_rect = compute_usable_desktop_window_rect(usable, placement, insets);
        let duration_ms = compute_window_resize_duration_ms_from_rects(
            from_rect,
            to_rect,
            metrics.dpi,
            cfg.official.window_resize_sec_per_150px,
            cfg.official.window_resize_min_ms,
            cfg.official.window_resize_max_ms,
            reduce_motion,
        );
        if duration_ms == 0 {
            set_window_rect_px(hwnd, to_rect);
            return;
        }
        let start = Instant::now();
        let animator = WindowResizeAnimator::new(from_rect, to_rect, duration_ms, 0);
        loop {
            let elapsed_ms = start.elapsed().as_millis() as u64;
            let (step_rect, done) = animator.sample(elapsed_ms);
            set_window_rect_px(hwnd, step_rect);
            if done {
                break;
            }
            thread::sleep(Duration::from_millis(8));
        }
    });
}

#[allow(clippy::too_many_lines)]
fn dispatch_menu_action(
    action_id: &str,
    trigger_monitor: Option<MonitorMetrics>,
    trigger_monitor_id: Option<isize>,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
    spotlight: &Arc<Mutex<SpotlightController>>,
) {
    if let Some(shell_action) =
        ShellAction::from_menu_action_id(action_id, runtime.is_option_alt_held())
    {
        match shell_action {
            ShellAction::OpenSystemInfo => {
                thread::spawn(|| {
                    if let Err(err) = open_system_information() {
                        eprintln!("[shell-app] open_system_information failed: {err}");
                    }
                });
                return;
            }
            ShellAction::LockScreen { .. } => {
                crate::os_services::thread_pool::submit_mta(|| {
                    if let Err(err) = lock_workstation() {
                        eprintln!("[shell-app] lock_workstation failed: {err}");
                    }
                });
                return;
            }
            ShellAction::Sleep { .. } => {
                crate::os_services::thread_pool::submit_mta(|| {
                    if let Err(err) = sleep_system() {
                        eprintln!("[shell-app] sleep_system failed: {err}");
                    }
                });
                return;
            }
            ShellAction::Restart { .. } => {
                thread::spawn(|| {
                    if let Err(err) = restart_system() {
                        eprintln!("[shell-app] restart_system failed: {err}");
                    }
                });
                return;
            }
            ShellAction::ShutDown { .. } => {
                thread::spawn(|| {
                    if let Err(err) = shutdown_system() {
                        eprintln!("[shell-app] shutdown_system failed: {err}");
                    }
                });
                return;
            }
            ShellAction::SignOut { .. } => {
                thread::spawn(|| {
                    if let Err(err) = sign_out_user() {
                        eprintln!("[shell-app] sign_out_user failed: {err}");
                    }
                });
                return;
            }
            ShellAction::CloseAllWindows { app_id: None } => {
                if let Some(hwnd) = runtime.active_foreground_target_hwnd() {
                    crate::os_services::thread_pool::submit_mta(move || {
                        if let Err(err) = close_all_windows_for_app_hwnd(hwnd) {
                            eprintln!("[shell-app] close_all_windows_for_app_hwnd failed: {err}");
                        }
                    });
                }
                return;
            }
            ShellAction::MinimizeAllWindows { app_id: None } => {
                if let Some(hwnd) = runtime.active_foreground_target_hwnd() {
                    let animations_disabled = runtime.are_window_animations_disabled();
                    crate::os_services::thread_pool::submit_mta(move || {
                        let _suppress = animations_disabled.then(MinAnimateSuppressor::suppress);
                        if let Err(err) = minimize_all_windows_for_app_hwnd(hwnd) {
                            eprintln!(
                                "[shell-app] minimize_all_windows_for_app_hwnd failed: {err}"
                            );
                        }
                    });
                }
                return;
            }
            ShellAction::ForceQuitApp { app_id: None } => {
                if let Some(hwnd) = runtime.active_foreground_target_hwnd() {
                    crate::os_services::thread_pool::submit_mta(move || {
                        if let Err(err) = force_quit_app_by_hwnd(hwnd) {
                            eprintln!("[shell-app] force_quit_app_by_hwnd failed: {err}");
                        }
                    });
                }
                return;
            }
            ShellAction::ToggleDoNotDisturb => {
                let _ = runtime.toggle_do_not_disturb();
                return;
            }
            ShellAction::ToggleReduceMotion => {
                let _ = runtime.toggle_reduce_motion_override();
                return;
            }
            ShellAction::HideOtherApps {
                target_app_id: Some(ref app_id),
            } => {
                let target_id = app_id.clone();
                if let Some((_, mut input)) =
                    runtime.build_dock_click_input(&target_id, DockModifiers::default())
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
                return;
            }
            _ => {}
        }
    }

    match action_id {
        // Apple Menu & Win+X Power User / System actions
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
        "apple:search" => {
            let _ = SpotlightController::open_on_monitor(
                spotlight,
                trigger_monitor_id,
                runtime,
                popovers,
            );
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
        "apple:quit" => {
            runtime.quit_shell();
        }
        "ws:spotlight" => {
            let _ = SpotlightController::open_on_monitor(
                spotlight,
                trigger_monitor_id,
                runtime,
                popovers,
            );
        }
        "ws:desktop_icons" => {
            let target = !runtime.desktop_icons_visible.load(Ordering::Acquire);
            let rt = Arc::clone(runtime);
            crate::os_services::thread_pool::submit_mta(move || match set_desktop_icons_visible(target) {
                Ok(vis) => rt.desktop_icons_visible.store(vis, Ordering::Release),
                Err(err) => eprintln!("[shell-app] set_desktop_icons_visible failed: {err}"),
            });
        }

        // MenuBar Window actions (applied ONLY when an external manageable window is foreground)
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

        // Recycle Bin & Downloads Stack actions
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
        "downloads:remove" => {
            runtime.set_downloads_stack_enabled(false);
        }
        "apps:open" => {
            runtime.toggle_apps_launcher(trigger_monitor);
        }
        "apps:remove" => {
            runtime.set_show_apps_launcher(false);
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

        // Dock, Downloads Stack Popover, Window Fan, & Tray fallback Context Menu dynamic actions
        _ => {
            if let Some(fan_action) = parse_window_fan_action(action_id) {
                handle_window_fan_select_action(fan_action.hwnd, fan_action.is_minimized, runtime);
                return;
            }
            if let Some(stack_action) = parse_downloads_stack_action(action_id) {
                match stack_action {
                    DownloadsStackAction::OpenItem(path)
                    | DownloadsStackAction::OpenFolder(path) => {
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
            dispatch_dock_context_action(action_id, runtime);
        }
    }
}

#[allow(clippy::too_many_lines)]
fn dispatch_dock_context_action(action_id: &str, runtime: &Arc<ShellRuntime>) {
    if let Some(hwnd_str) = action_id.strip_prefix("dock:focus:") {
        if let Ok(hwnd) = hwnd_str.parse::<isize>() {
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
                client.restore(
                    hwnd,
                    relaunch_path,
                    icon_rect,
                    dock_hwnd,
                    duration_ms,
                    false,
                );
                return;
            }
            thread::spawn(move || {
                if is_minimized {
                    let _suppress = animations_disabled.then(MinAnimateSuppressor::suppress);
                    if let Err(err) = restore_or_reopen_hwnd(hwnd, relaunch_path.as_deref()) {
                        eprintln!("[shell-app] restore_or_reopen_hwnd failed: {err}");
                    }
                } else if let Err(err) = focus_specific_hwnd(hwnd) {
                    eprintln!("[shell-app] focus_specific_hwnd failed: {err}");
                }
            });
        }
        return;
    }

    let lookup_entry =
        |app_id: &str| -> Option<DockAppEntry> { runtime.find_dock_entry_by_app_id(app_id) };

    if let Some(app_id) = action_id.strip_prefix("dock:show_main:") {
        if let Some(entry) = lookup_entry(app_id) {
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
            let target = crate::os_services::AppTargetSpec {
                app_id: entry.app_id.clone(),
                title: entry.title.clone(),
                exe_path: entry.exe_path.clone(),
                launch_path: entry.launch_path.clone(),
                ..Default::default()
            };
            crate::os_services::launch_new_instance_async("DockMenu-NewWindow", target);
        }
    } else if let Some(app_id) = action_id.strip_prefix("dock:pin:") {
        if let Some(entry) = lookup_entry(app_id)
            && let Some(launch_path) = entry.launch_path.clone().or(entry.exe_path.clone())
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
    } else if let Some(app_id) = action_id.strip_prefix("dock:unhide:") {
        if let Some(entry) = lookup_entry(app_id) {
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
    } else if let Some(app_id) = action_id.strip_prefix("dock:hide:") {
        if let Some(entry) = lookup_entry(app_id) {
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
                    if unsafe { IsWindow(Some(h)) }.as_bool()
                        && !unsafe { IsIconic(h) }.as_bool()
                    {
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
    } else if let Some(app_id) = action_id.strip_prefix("dock:close_all:") {
        if let Some(entry) = lookup_entry(app_id) {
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
        if let Some(entry) = lookup_entry(app_id) {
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
        && let Some(entry) = lookup_entry(app_id)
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


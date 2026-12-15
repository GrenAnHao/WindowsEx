//! Control Center independent Wired, Wi-Fi, Bluetooth, sheet-change, and settings callbacks.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::thread;

use shell_ui::{ControlCenterSheetKind, NetworkMenuTab, PopoverCallbacks, PopoverContent};
use shell_win32::{DragTarget, MenuSessionEvent, copy_text_to_clipboard, open_settings_uri};

use crate::state::ShellRuntime;

use super::super::control_center::build_control_center_state;
use super::super::controller::PopoverController;

pub(super) fn wire_wired_callbacks(
    callbacks: &mut PopoverCallbacks,
    runtime: &Arc<ShellRuntime>,
) {
    let rt_wired_tog = Arc::clone(runtime);
    callbacks.on_toggle_wired = Some(Arc::new(move |if_index: u32, enable: bool| {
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
    }));

    callbacks.on_copy_ip = Some(Arc::new(move |ip: &str| {
        if let Err(err) = copy_text_to_clipboard(ip) {
            eprintln!("[shell-app] copy_text_to_clipboard failed: {err}");
        }
    }));
}

pub(super) fn wire_wifi_callbacks(
    callbacks: &mut PopoverCallbacks,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    let rt_wifi_tog = Arc::clone(runtime);
    callbacks.on_toggle_wifi = Some(Arc::new(move || {
        let next = !rt_wifi_tog.last_wifi_radio_on.load(Ordering::Acquire);
        rt_wifi_tog.set_wifi_radio_enabled(next);
    }));

    let rt_wifi_saved = Arc::clone(runtime);
    callbacks.on_wifi_connect_saved = Some(Arc::new(move |ssid: &str, guid: u128| {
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
    }));

    let rt_wifi_pw = Arc::clone(runtime);
    callbacks.on_wifi_connect_password = Some(Arc::new(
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
    ));

    let rt_wifi_disc = Arc::clone(runtime);
    callbacks.on_wifi_disconnect = Some(Arc::new(move || {
        if let Some(hub) = rt_wifi_disc.os_services_hub() {
            hub.disconnect_wifi_async();
        }
    }));

    let pop_pw_focus = Arc::clone(popovers);
    callbacks.on_wifi_password_focus_changed = Some(Arc::new(move |wants_focus: bool| {
        if let Ok(ctrl) = pop_pw_focus.lock() {
            ctrl.set_keyboard_focusable(wants_focus);
        }
    }));
}

pub(super) fn wire_bluetooth_callbacks(
    callbacks: &mut PopoverCallbacks,
    runtime: &Arc<ShellRuntime>,
) {
    let rt_bt_tog = Arc::clone(runtime);
    callbacks.on_toggle_bluetooth = Some(Arc::new(move || {
        let next = {
            let bt = rt_bt_tog
                .last_bluetooth_status
                .read()
                .unwrap_or_else(|e| e.into_inner());
            !bt.enabled
        };
        rt_bt_tog.set_bluetooth_radio_enabled(next);
    }));

    let rt_bt_dev = Arc::clone(runtime);
    callbacks.on_bt_toggle_device = Some(Arc::new(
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
    ));

    let rt_bt_pair = Arc::clone(runtime);
    callbacks.on_bt_pair_device = Some(Arc::new(move |device_id: &str| {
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
    }));
}

pub(super) fn wire_sheet_and_settings_callbacks(
    callbacks: &mut PopoverCallbacks,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    let rt_sheet = Arc::clone(runtime);
    let pop_sheet = Arc::clone(popovers);
    callbacks.on_cc_sheet_changed = Some(Arc::new(move |sheet: Option<ControlCenterSheetKind>| {
        rt_sheet.set_cc_floating_sheet_open(sheet.is_some());
        if sheet.is_none() {
            if rt_sheet.menu_session_active_drag() == Some(DragTarget::VolumeSlider) {
                let _ = rt_sheet.handle_menu_session(MenuSessionEvent::EndDrag);
            }
            if let Ok(mut ctrl) = pop_sheet.try_lock() {
                ctrl.resume_dismiss_guard_after_sheet(&rt_sheet, &pop_sheet);
            }
        }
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
            Some(ControlCenterSheetKind::Sound)
            | Some(ControlCenterSheetKind::StageManager)
            | Some(ControlCenterSheetKind::VisualEffects)
            | None => {
                hub.stop_bluetooth_nearby_scan();
                rt_sheet.clear_cc_transient_sheet_state();
            }
        }
    }));

    // Floating-sheet bottom footer ONLY settings launchers:
    let make_settings_opener = |uri: &'static str| {
        let rt_s = Arc::clone(runtime);
        let pop_s = Arc::clone(popovers);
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
    callbacks.on_open_ethernet_settings = Some(make_settings_opener("ms-settings:network-ethernet"));
    callbacks.on_open_wifi_settings = Some(make_settings_opener("ms-settings:network-wifi"));
    callbacks.on_open_bluetooth_settings = Some(make_settings_opener("ms-settings:bluetooth"));
    callbacks.on_open_sound_settings = Some(make_settings_opener("ms-settings:sound"));

    let rt_shell_s = Arc::clone(runtime);
    let pop_shell_s = Arc::clone(popovers);
    callbacks.on_open_settings = Some(Arc::new(move || {
        let mon = pop_shell_s
            .lock()
            .ok()
            .and_then(|ctrl| ctrl.active_monitor_metrics());
        if let Ok(mut ctrl) = pop_shell_s.lock() {
            ctrl.close(&rt_shell_s);
        }
        rt_shell_s.open_settings_window(mon);
    }));
}

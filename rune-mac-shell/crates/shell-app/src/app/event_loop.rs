//! Background OS services hub bridge, status/media poller, display/DPI relayout helpers,
//! and unified autohide/fullscreen/multi-monitor/window-fan poller loop.

use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rune::WindowHandle;
use shell_compositor::{
    ensure_menubar_overlay_topmost_interactive, get_window_rect_px, is_alt_key_down,
    is_any_mouse_button_down, sync_cursor_screen_point, sync_window_click_through_ex_style,
    sync_window_dpi_scale,
};
use shell_ui::{
    MaximizedDockPolicy, MenuBarBackdropMode, MenuBarState, UiLocale,
    compute_dock_pill_bounds_for_layout_with_metrics, is_virtual_apps_launcher_id,
};
use shell_win32::interaction::{
    CoveredSeamRecallConfig, EdgeSummonSeamInput, compute_cursor_velocity_dip_per_sec,
};
use shell_win32::{
    ComGuard, DisplayDescriptor, DockMigrationAction, DockMigrationConfig,
    DockMigrationController, DockMigrationInput, EdgeSummonConfig, EdgeSummonGate,
    EdgeSummonInput, EdgeSummonScenario, FullscreenOverlayPeek, FullscreenOverlayPeekInput,
    FullscreenTransitionEvent, FullscreenTransitionMachine, HOME_INDICATOR_DOCK_HIDE_DELAY_MS,
    HOME_INDICATOR_KEEP_OPEN_MARGIN_DIP, ImmersiveHideInput, MonitorTopology, MonitorWindowMode,
    SubOverlayHoldLock, compute_expanded_dock_keep_open_rect_px_with_margin,
    enumerate_all_monitor_metrics, evaluate_immersive_hide, format_macos_datetime_localized,
    get_system_status_localized, is_cursor_at_top_wake_edge, is_foreground_location_dirty,
    is_native_popup_menu_open, is_window_movesize_active, log_info, probe_foreground_window_mode,
    query_active_focus_monitor, query_immersive_hide_snapshot, query_monitor_metrics_for_hwnd,
    query_monitor_window_modes, take_external_foreground_zorder_dirty,
    take_foreground_location_dirty, trim_process_working_set,
};

use crate::apps_launcher::AppsLauncherController;
use crate::layout::{compute_shell_layout_from_metrics, monitor_changed};
use crate::multi_monitor::{
    ForegroundLocationTracker, ForegroundLocationUpdate, compute_monitor_shell_layout,
    resolve_menubar_backdrop_mode,
};
use crate::popovers::{
    PopoverController, PopoverMonitorContext, VolumeHudController, open_window_fan_on_monitor,
};
use crate::spotlight::SpotlightController;
use crate::state::{
    DockAutoHideInput, DockAutoHideMachine, DockSlotHit, ShellRuntime,
    TopmostReassertCoalescer, WindowFanAction, WindowFanHoveredSlot, WindowFanTickInput,
    is_cursor_at_bottom_wake_edge,
};
use crate::watchdog::{UiStage, enter_ui_stage, monotonic_now_ms};

use super::bootstrap::{
    apply_system_status, enqueue_volume_hud_show, push_control_center_update_if_open,
    push_notification_center_update_if_open,
};
use super::dock_compositor::{
    DOCK_VSYNC_ENTER_HINT, DockCompositorState, PendingDockPostAction, PendingDockReposition,
    enqueue_dock_reposition, is_escape_key_down, keep_open_popover_above_dock,
    publish_live_dock_monitor_width_dip, reassert_non_fullscreen_menubars_topmost,
    reassert_visible_home_indicators_topmost,
};
use super::home_indicator_host::HomeIndicatorHost;
use super::menubar_compositor::{MenuBarCompositorState, SecondaryMenuBarHost};

/// Starts the event-driven [`crate::os_services::OsServicesHub`] (0 Hz idle polling for Audio,
/// Output Devices, Power, Network + Wi-Fi ACM, Bluetooth/Wi-Fi Radios, GSMTC Media, Night Light,
/// Energy Saver, Hotspot, Personalize, and UWP discovery).
#[allow(clippy::too_many_lines)]
pub(crate) fn start_os_services_hub(
    runtime: Arc<ShellRuntime>,
    volume_hud: Arc<Mutex<VolumeHudController>>,
    popovers: Arc<Mutex<PopoverController>>,
) -> Arc<crate::os_services::OsServicesHub> {
    let rt = Arc::clone(&runtime);
    let hud = Arc::clone(&volume_hud);
    let pop = Arc::clone(&popovers);
    let hub = Arc::new(crate::os_services::OsServicesHub::start(move |event| {
        match event {
            crate::os_services::OsServiceEvent::AudioChanged(evt) => {
                let prev_audio = {
                    let guard = rt
                        .last_system_status
                        .read()
                        .unwrap_or_else(|e| e.into_inner());
                    (guard.volume_percent, guard.is_muted)
                };
                if !rt.accept_polled_system_volume(evt.volume_percent, evt.muted) {
                    return;
                }
                let changed =
                    prev_audio.0 != Some(evt.volume_percent) || prev_audio.1 != evt.muted;
                if prev_audio.0.is_some() && changed && !rt.is_control_center_open() {
                    enqueue_volume_hud_show(&rt, &hud, evt.volume_percent, evt.muted);
                }
                if changed || prev_audio.0.is_none() {
                    let vol = evt.volume_percent;
                    let muted = evt.muted;
                    rt.broadcast_to_all_menubars_if(move |state| {
                        let _stage = enter_ui_stage(UiStage::StatusApply);
                        if state.volume_percent != vol || state.is_muted != muted {
                            state.volume_percent = vol;
                            state.is_muted = muted;
                            true
                        } else {
                            false
                        }
                    });
                    rt.wake_all_menubar_surfaces();
                    push_control_center_update_if_open(&rt, &pop);
                }
            }
            crate::os_services::OsServiceEvent::AudioOutputsChanged(devices) => {
                {
                    let mut guard = rt
                        .last_audio_outputs
                        .write()
                        .unwrap_or_else(|e| e.into_inner());
                    *guard = devices;
                }
                push_control_center_update_if_open(&rt, &pop);
            }
            crate::os_services::OsServiceEvent::PowerChanged(pwr) => {
                let battery_pct = if pwr.has_battery {
                    pwr.battery_percent
                } else {
                    None
                };
                // Plugged in counts as "on power" for the glyph: a full battery on AC reports
                // `BatteryStatus::Idle`, yet macOS keeps the green fill + lightning bolt.
                let charging = pwr.has_battery && pwr.power_plugged_or_charging;
                {
                    let mut guard = rt
                        .last_system_status
                        .write()
                        .unwrap_or_else(|e| e.into_inner());
                    guard.has_battery = pwr.has_battery;
                    guard.battery_percent = battery_pct;
                    guard.is_charging = charging;
                }
                rt.broadcast_to_all_menubars_if(move |state| {
                    let _stage = enter_ui_stage(UiStage::StatusApply);
                    if state.battery_percent != battery_pct || state.is_charging != charging {
                        state.battery_percent = battery_pct;
                        state.is_charging = charging;
                        true
                    } else {
                        false
                    }
                });
                rt.wake_all_menubar_surfaces();
            }
            crate::os_services::OsServiceEvent::NetworkChanged(net) => {
                let wifi_radio_on = net.wifi_radio_on || net.wifi_connected;
                rt.last_wifi_radio_on.store(wifi_radio_on, Ordering::Release);
                {
                    let mut guard = rt
                        .last_network_status
                        .write()
                        .unwrap_or_else(|e| e.into_inner());
                    *guard = net.clone();
                }
                {
                    let mut legacy = rt
                        .last_wifi_status
                        .write()
                        .unwrap_or_else(|e| e.into_inner());
                    legacy.connected = net.wifi_connected;
                    legacy.has_adapter = net.has_wifi_adapter || wifi_radio_on;
                    legacy.radio_on = wifi_radio_on;
                    legacy.ssid = if net.wifi_connected {
                        net.ssid.unwrap_or_default()
                    } else {
                        String::new()
                    };
                    legacy.signal_percent = net
                        .signal_quality
                        .unwrap_or_else(|| {
                            net.signal_bars
                                .map(|b| b.saturating_mul(33).min(100))
                                .unwrap_or(0)
                        });
                }
                rt.sync_menubar_network_icon();
                push_control_center_update_if_open(&rt, &pop);
            }
            crate::os_services::OsServiceEvent::EthernetChanged(eth) => {
                {
                    let mut guard = rt
                        .last_ethernet_status
                        .write()
                        .unwrap_or_else(|e| e.into_inner());
                    *guard = eth;
                }
                rt.sync_menubar_network_icon();
                push_control_center_update_if_open(&rt, &pop);
            }
            crate::os_services::OsServiceEvent::WifiNetworksChanged(nets) => {
                rt.cc_wifi_scanning.store(false, Ordering::Release);
                {
                    let mut guard = rt
                        .last_wifi_networks
                        .write()
                        .unwrap_or_else(|e| e.into_inner());
                    *guard = nets;
                }
                push_control_center_update_if_open(&rt, &pop);
            }
            crate::os_services::OsServiceEvent::WifiAcmNotification(acm) => match acm {
                crate::os_services::WifiAcmEvent::ConnectionSucceeded { .. } => {
                    *rt.cc_wifi_connecting_ssid
                        .write()
                        .unwrap_or_else(|e| e.into_inner()) = None;
                    *rt.cc_wifi_status_error
                        .write()
                        .unwrap_or_else(|e| e.into_inner()) = None;
                    push_control_center_update_if_open(&rt, &pop);
                }
                crate::os_services::WifiAcmEvent::ConnectionFailed {
                    profile_name,
                    message,
                    deleted_new_profile,
                    ..
                } => {
                    shell_win32::log_warn(format!(
                        "wifi connection failed profile='{profile_name}' deleted_profile={deleted_new_profile}: {message}"
                    ));
                    *rt.cc_wifi_connecting_ssid
                        .write()
                        .unwrap_or_else(|e| e.into_inner()) = None;
                    let err_msg = match rt.locale() {
                        UiLocale::ZhCn => {
                            if deleted_new_profile {
                                format!("无法加入“{profile_name}”，密码可能不正确")
                            } else {
                                format!("无法连接到“{profile_name}”：{message}")
                            }
                        }
                        UiLocale::EnUs => {
                            if deleted_new_profile {
                                format!("Could not join \"{profile_name}\". Check the password and try again.")
                            } else {
                                format!("Could not join \"{profile_name}\": {message}")
                            }
                        }
                    };
                    *rt.cc_wifi_status_error
                        .write()
                        .unwrap_or_else(|e| e.into_inner()) = Some(err_msg);
                    push_control_center_update_if_open(&rt, &pop);
                }
                _ => {}
            },
            crate::os_services::OsServiceEvent::BluetoothChanged(bt) => {
                {
                    let mut guard = rt
                        .last_bluetooth_status
                        .write()
                        .unwrap_or_else(|e| e.into_inner());
                    *guard = bt;
                }
                push_control_center_update_if_open(&rt, &pop);
            }
            crate::os_services::OsServiceEvent::BluetoothDevicesChanged(snap) => {
                {
                    let mut guard = rt
                        .last_bluetooth_devices
                        .write()
                        .unwrap_or_else(|e| e.into_inner());
                    *guard = snap;
                }
                rt.cc_bt_connecting_ids
                    .write()
                    .unwrap_or_else(|e| e.into_inner())
                    .clear();
                push_control_center_update_if_open(&rt, &pop);
            }
            crate::os_services::OsServiceEvent::BluetoothNearbyChanged(devs) => {
                {
                    let mut guard = rt
                        .last_bluetooth_nearby
                        .write()
                        .unwrap_or_else(|e| e.into_inner());
                    *guard = devs;
                }
                push_control_center_update_if_open(&rt, &pop);
            }
            crate::os_services::OsServiceEvent::MediaChanged(media) => {
                {
                    let mut guard = rt
                        .last_media_playback
                        .write()
                        .unwrap_or_else(|e| e.into_inner());
                    *guard = media.clone();
                }
                {
                    let mut legacy = rt
                        .last_media_status
                        .write()
                        .unwrap_or_else(|e| e.into_inner());
                    legacy.has_session = media.active;
                    legacy.title = media.title;
                    legacy.artist = media.artist;
                    legacy.is_playing = media.is_playing;
                    legacy.can_prev = media.can_prev;
                    legacy.can_next = media.can_next;
                }
                push_control_center_update_if_open(&rt, &pop);
            }
            crate::os_services::OsServiceEvent::PersonalizeChanged(p) => {
                rt.apply_personalize_snapshot(p);
            }
            crate::os_services::OsServiceEvent::NightLightChanged(nl) => {
                {
                    let mut guard = rt
                        .last_night_light
                        .write()
                        .unwrap_or_else(|e| e.into_inner());
                    *guard = nl;
                }
                push_control_center_update_if_open(&rt, &pop);
            }
            crate::os_services::OsServiceEvent::EnergySaverChanged(es) => {
                {
                    let mut guard = rt
                        .last_energy_saver
                        .write()
                        .unwrap_or_else(|e| e.into_inner());
                    *guard = es;
                }
                push_control_center_update_if_open(&rt, &pop);
            }
            crate::os_services::OsServiceEvent::HotspotChanged(hs) => {
                let mut guard = rt
                    .last_hotspot
                    .write()
                    .unwrap_or_else(|e| e.into_inner());
                *guard = hs;
            }
            crate::os_services::OsServiceEvent::NotificationsChanged(mut notifs) => {
                crate::os_services::filter_dismissed_notifications(&mut notifs.items);
                let badge_items = notifs.items.clone();
                {
                    let mut guard = rt
                        .last_notifications
                        .write()
                        .unwrap_or_else(|e| e.into_inner());
                    *guard = notifs;
                }
                rt.sync_dock_badges_from_notifications(&badge_items);
                push_notification_center_update_if_open(&rt, &pop);
            }
            crate::os_services::OsServiceEvent::UwpAppsDiscovered(apps) => {
                rt.set_discovered_uwp_apps(apps);
            }
        }
    }));
    runtime.set_os_services_hub(Some(Arc::clone(&hub)));
    let initial_snap = hub.snapshot();
    {
        *runtime
            .last_network_status
            .write()
            .unwrap_or_else(|e| e.into_inner()) = initial_snap.network.clone();
        *runtime
            .last_ethernet_status
            .write()
            .unwrap_or_else(|e| e.into_inner()) = initial_snap.ethernet.clone();
        *runtime
            .last_bluetooth_status
            .write()
            .unwrap_or_else(|e| e.into_inner()) = initial_snap.bluetooth.clone();
        *runtime
            .last_bluetooth_devices
            .write()
            .unwrap_or_else(|e| e.into_inner()) = initial_snap.bluetooth_devices.clone();
        runtime.last_wifi_radio_on.store(
            initial_snap.network.wifi_radio_on || initial_snap.network.wifi_connected,
            Ordering::Release,
        );
    }
    runtime.sync_menubar_network_icon();
    hub.refresh_uwp_apps_async();
    hub
}

pub(crate) fn spawn_status_and_media_poller(
    stop_flag: Arc<AtomicBool>,
    runtime: Arc<ShellRuntime>,
    popovers: Arc<Mutex<PopoverController>>,
) -> JoinHandle<()> {
    thread::Builder::new()
        .name("shell-app-status-ticker".into())
        .spawn(move || {
            let _com = ComGuard::init_mta();
            // Sync desktop icon visibility off the Frame-0 critical path immediately on startup.
            runtime.sync_desktop_icons_visible_from_os();

            let mut last_clock_sig: Option<(UiLocale, String)> = None;
            let mut tick_count: u64 = 0;
            while !stop_flag.load(Ordering::Acquire) {
                if tick_count == 1 {
                    runtime.refresh_brightness_only();
                } else if tick_count == 2 {
                    runtime.warm_about_pc_cache();
                }
                let locale = runtime.locale();
                let cc_open = runtime.is_control_center_open();
                let _media_woken = runtime.take_media_refresh_requested();

                if runtime.take_due_tooltip_release()
                    && runtime
                        .tooltip_release_ui_pending
                        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok()
                {
                    let rt_tip = Arc::clone(&runtime);
                    let pop_tip = Arc::clone(&popovers);
                    runtime.popover_handle.update(move |_, _| {
                        let _stage = enter_ui_stage(UiStage::WindowLifecycle);
                        rt_tip
                            .tooltip_release_ui_pending
                            .store(false, Ordering::Release);
                        if let Ok(mut p) = pop_tip.try_lock() {
                            p.poll_deferred_release(&rt_tip);
                        }
                    });
                }

                // Lightweight local clock tick (`GetLocalTime`, < 0.05 ms; zero hardware audio,
                // battery, Wi-Fi, Bluetooth, or GSMTC polling — all driven by `OsServicesHub`).
                let formatted_datetime = format_macos_datetime_localized(locale == UiLocale::ZhCn);
                let next_clock_sig = (locale, formatted_datetime.clone());
                let clock_dirty = last_clock_sig.as_ref() != Some(&next_clock_sig);
                if clock_dirty {
                    {
                        let mut guard = runtime
                            .last_system_status
                            .write()
                            .unwrap_or_else(|e| e.into_inner());
                        guard.formatted_datetime = formatted_datetime;
                    }
                    if runtime
                        .status_ui_pending
                        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok()
                    {
                        last_clock_sig = Some(next_clock_sig);
                        runtime.status_ui_pending.store(false, Ordering::Release);
                        let active_locale = runtime.locale();
                        let latest = runtime
                            .last_system_status
                            .read()
                            .unwrap_or_else(|e| e.into_inner())
                            .clone();
                        runtime.broadcast_to_all_menubars_if(move |state| {
                            let _stage = enter_ui_stage(UiStage::StatusApply);
                            apply_system_status(state, &latest, active_locale)
                        });
                        runtime.wake_all_menubar_surfaces();
                    }
                }

                // On-demand lightweight CPU / Memory telemetry strictly while Control Center is
                // open (brightness is probed asynchronously per triggering `HMONITOR` on open so
                // external DDC/CI I2C buses are never hammered at 1 Hz).
                if cc_open {
                    let telemetry = get_system_status_localized(locale == UiLocale::ZhCn);
                    {
                        let mut guard = runtime
                            .last_system_status
                            .write()
                            .unwrap_or_else(|e| e.into_inner());
                        guard.memory_load_percent = telemetry.memory_load_percent;
                        guard.memory_used_mb = telemetry.memory_used_mb;
                        guard.memory_total_mb = telemetry.memory_total_mb;
                        guard.cpu_usage_percent = telemetry.cpu_usage_percent;
                    }
                    push_control_center_update_if_open(&runtime, &popovers);
                }

                // Action Center toasts & Dock unread badges are event-driven via `WpnEvent`
                // (0 Hz idle polling; no periodic `wpndatabase.db` polling loop).

                // One-shot post-startup working-set trim (~4s after launch once initial GPU
                // shaders, DirectWrite tables, and background Start Menu indexing settle).
                if tick_count == 4 {
                    let _ = trim_process_working_set();
                }

                tick_count = tick_count.wrapping_add(1);
                runtime.wait_status_tick(Duration::from_millis(1000));
            }
        })
        .expect("spawn shell-app-status-ticker")
}

pub(crate) fn hwnd_rect_drifted(hwnd: isize, expected: (i32, i32, i32, i32)) -> bool {
    if hwnd == 0 {
        return false;
    }
    let Some(r) = get_window_rect_px(hwnd) else {
        return false;
    };
    (r.left - expected.0).abs() > 2
        || (r.top - expected.1).abs() > 2
        || (r.right - expected.2).abs() > 2
        || (r.bottom - expected.3).abs() > 2
}

pub(crate) fn display_layout_needs_refresh(runtime: &ShellRuntime) -> bool {
    let menu_hwnd = runtime.menubar_hwnd();
    if menu_hwnd == 0 {
        return false;
    }
    // Derive primary and active Dock monitor geometry strictly from `MonitorTopology` + explicit
    // `active_dock_monitor` state — NEVER infer or overwrite `active_dock_monitor` from
    // `MonitorFromWindow(dock_hwnd, ...)`!
    let topo = MonitorTopology::from_descriptors(enumerate_all_monitor_metrics());
    let prev = runtime.current_layout();
    let primary_metrics = topo
        .primary()
        .map(|d| d.metrics)
        .unwrap_or_else(|| query_monitor_metrics_for_hwnd(menu_hwnd));
    let base = compute_shell_layout_from_metrics(primary_metrics);
    if monitor_changed(&prev, &base) || hwnd_rect_drifted(menu_hwnd, prev.menubar_rect_px()) {
        return true;
    }
    let dock_hwnd = runtime.dock_hwnd();
    if dock_hwnd != 0 {
        let prev_dock = runtime.current_dock_layout();
        let active_dock_hmon = runtime.active_dock_monitor();
        if let Some(resolved) = topo.resolve_active_dock_monitor(
            active_dock_hmon,
            runtime.dock_position(),
            runtime.separate_spaces_enabled(),
        ) {
            if active_dock_hmon != 0 && resolved.hmonitor != active_dock_hmon {
                return true;
            }
            let dock_base = compute_shell_layout_from_metrics(resolved.metrics);
            if monitor_changed(&prev_dock, &dock_base) {
                return true;
            }
        }
        if hwnd_rect_drifted(dock_hwnd, prev_dock.dock_rect_px()) {
            return true;
        }
    }
    false
}

/// Synchronizes Rune/winit's cached scale factor for an overlay window when it disagrees with
/// `target_scale`. Must only be called on the UI thread with NO compositor/controller locks held.
pub(crate) fn sync_rune_window_scale(
    label: &str,
    handle: Option<&WindowHandle>,
    hwnd: isize,
    target_scale: f64,
) {
    if hwnd == 0 {
        return;
    }
    let Some(cur) = handle.and_then(WindowHandle::scale) else {
        return;
    };
    if (cur - target_scale).abs() <= 1e-3 {
        return;
    }
    let dpi = (target_scale * 96.0).round() as u32;
    log_info(format!(
        "dpi resync window={label} rune_scale={cur} target_scale={target_scale} dpi={dpi}"
    ));
    if let Err(err) = sync_window_dpi_scale(hwnd, dpi) {
        eprintln!("[shell-app] sync_window_dpi_scale({label}) failed: {err}");
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_live_display_layout(
    mb_state: &mut MenuBarState,
    hwnd: isize,
    rt_ui: &Arc<ShellRuntime>,
    mc_ui: &Arc<Mutex<MenuBarCompositorState>>,
    dc_ui: &Arc<Mutex<DockCompositorState>>,
    pop_ui: &Arc<Mutex<PopoverController>>,
    sp_ui: &Arc<Mutex<SpotlightController>>,
    apps_ui: &Arc<Mutex<AppsLauncherController>>,
    reason: &str,
) {
    let topo = rt_ui.refresh_monitor_topology(enumerate_all_monitor_metrics());
    let dock_pos = rt_ui.dock_position();
    let separate_spaces = rt_ui.separate_spaces_enabled();

    let prev_layout = rt_ui.current_layout();
    let (cur_apps, cur_dock_cfg) = {
        let guard = rt_ui.dock_entries.read().unwrap_or_else(|e| e.into_inner());
        (guard.len(), rt_ui.current_dock_layout_config(&guard))
    };
    let new_metrics = topo
        .primary()
        .map(|d| d.metrics)
        .unwrap_or_else(|| query_monitor_metrics_for_hwnd(hwnd));
    let base_layout = compute_shell_layout_from_metrics(new_metrics);
    let mon_changed = monitor_changed(&prev_layout, &base_layout);
    let new_layout = if mon_changed {
        base_layout.with_dock_layout_config(cur_apps, cur_dock_cfg)
    } else {
        prev_layout
    };
    let menubar_drift = hwnd_rect_drifted(hwnd, new_layout.menubar_rect_px());

    let cur_dock_hmon = rt_ui.active_dock_monitor();
    let resolved_dock_desc = topo.resolve_active_dock_monitor(cur_dock_hmon, dock_pos, separate_spaces);
    let next_dock_hmon = resolved_dock_desc.map_or(cur_dock_hmon, |d| d.hmonitor);
    let target_dock_metrics = resolved_dock_desc.map_or(new_metrics, |d| d.metrics);
    let prev_dock_layout = rt_ui.current_dock_layout();
    let next_dock_layout = compute_monitor_shell_layout(target_dock_metrics, cur_apps, cur_dock_cfg);
    let dock_monitor_switched = next_dock_hmon != cur_dock_hmon && next_dock_hmon != 0;
    let dock_mon_changed = dock_monitor_switched || monitor_changed(&prev_dock_layout, &next_dock_layout);
    let dock_drift = hwnd_rect_drifted(rt_ui.dock_hwnd(), next_dock_layout.dock_rect_px());

    if !mon_changed && !menubar_drift && !dock_mon_changed && !dock_drift {
        return;
    }

    if mon_changed {
        rt_ui.update_layout(new_layout);
        rt_ui.request_workarea_setup_for_topology_if_changed(None);
    }

    if dock_mon_changed || dock_drift {
        publish_live_dock_monitor_width_dip(next_dock_layout.monitor_width_dip());
        rt_ui.update_active_dock_layout(next_dock_hmon, next_dock_layout);
    }

    mb_state.window_width_dip = new_layout.menubar_size_dip.0;
    log_info(format!(
        "relayout reason={reason} mon_changed={mon_changed} menubar_drift={menubar_drift} dock_mon_changed={dock_mon_changed} dock_drift={dock_drift} dpi={} scale={} monitor_phys={:?} bar_px={:?} dock_px={:?}",
        new_metrics.dpi,
        new_metrics.scale,
        new_metrics.size_phys,
        new_layout.menubar_size_px,
        next_dock_layout.dock_size_px
    ));
    // Defer both MenuBar and Dock `SetWindowPos` + `sync_window_dpi_scale` to top-level
    // `WM_APP_STATE_UPDATED` ticks outside all Rune borrows and compositor Mutexes.
    if (mon_changed || menubar_drift)
        && let Ok(mut mc) = mc_ui.lock()
    {
        mc.enqueue_reconfigure_layout(new_layout);
    }
    if dock_mon_changed || dock_drift {
        let post_action = if dock_monitor_switched {
            Some(PendingDockPostAction::SnapHidden {
                remain_hidden: rt_ui.dock_auto_hide_enabled.load(Ordering::Acquire),
            })
        } else {
            None
        };
        enqueue_dock_reposition(
            PendingDockReposition {
                layout: next_dock_layout,
                preserve_zorder: true,
                post_action,
            },
            Some(dc_ui),
            rt_ui,
        );
    }
    if mon_changed || dock_mon_changed {
        if let Ok(mut pop) = pop_ui.lock() {
            pop.close(rt_ui);
        }
        SpotlightController::close_arc(sp_ui, rt_ui);
        if let Ok(mut apps) = apps_ui.lock() {
            apps.close(rt_ui);
        }
        let pop_sync = pop_ui.lock().ok().map(|pop| pop.window_handle_and_hwnd());
        if let Some((wh, pop_hwnd)) = pop_sync {
            sync_rune_window_scale("popover", wh.as_ref(), pop_hwnd, new_layout.scale);
        }
        let sp_sync = sp_ui.lock().ok().map(|sp| sp.window_handle_and_hwnd());
        if let Some((wh, sp_hwnd)) = sp_sync {
            sync_rune_window_scale("spotlight", wh.as_ref(), sp_hwnd, new_layout.scale);
        }
        let apps_sync = apps_ui.lock().ok().map(|a| a.window_handle_and_hwnd());
        if let Some((wh, apps_hwnd)) = apps_sync {
            sync_rune_window_scale(
                "apps_launcher",
                wh.as_ref(),
                apps_hwnd,
                next_dock_layout.scale,
            );
        }
        rt_ui.schedule_multi_monitor_reconcile();
    }
}

fn dispatch_dock_reposition_with_post_action(
    target: DisplayDescriptor,
    post_action: Option<PendingDockPostAction>,
    next_hidden: bool,
    runtime: &Arc<ShellRuntime>,
    dock_compositor: &Arc<Mutex<DockCompositorState>>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    let (app_count, dock_cfg) = {
        let guard = runtime
            .dock_entries
            .read()
            .unwrap_or_else(|e| e.into_inner());
        (guard.len(), runtime.current_dock_layout_config(&guard))
    };
    let next_layout = compute_monitor_shell_layout(target.metrics, app_count, dock_cfg);
    publish_live_dock_monitor_width_dip(next_layout.monitor_width_dip());
    runtime.update_active_dock_layout(target.hmonitor, next_layout);
    runtime
        .dock_currently_hidden
        .store(next_hidden, Ordering::Release);
    if next_hidden {
        runtime.dock_peek_active.store(false, Ordering::Release);
    }

    if runtime.is_dock_popover_open() {
        let rt_close = Arc::clone(runtime);
        let pop_ui = Arc::clone(popovers);
        runtime.dock_handle.update(move |_, _| {
            if rt_close.is_dock_popover_open()
                && let Ok(mut ctrl) = pop_ui.try_lock()
            {
                ctrl.close(&rt_close);
            }
        });
    }

    enqueue_dock_reposition(
        PendingDockReposition {
            layout: next_layout,
            preserve_zorder: true,
            post_action,
        },
        Some(dock_compositor),
        runtime,
    );
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn dispatch_dock_reposition_to_target(
    target: DisplayDescriptor,
    animate_present: bool,
    present_duration_ms: u64,
    reduce_motion: bool,
    remain_hidden_if_snap: bool,
    runtime: &Arc<ShellRuntime>,
    dock_compositor: &Arc<Mutex<DockCompositorState>>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    let next_hidden = !animate_present && remain_hidden_if_snap;
    let fade_ms = if reduce_motion { 75 } else { 0 };
    let post_action = if animate_present {
        Some(PendingDockPostAction::AnimatePresent {
            duration_ms: present_duration_ms.min(u64::from(u32::MAX)) as u32,
            fade_ms,
        })
    } else {
        Some(PendingDockPostAction::SnapHidden {
            remain_hidden: remain_hidden_if_snap,
        })
    };
    dispatch_dock_reposition_with_post_action(
        target,
        post_action,
        next_hidden,
        runtime,
        dock_compositor,
        popovers,
    );
}

pub(crate) fn dispatch_dock_wake_from_home_indicator_to_target(
    target: DisplayDescriptor,
    runtime: &Arc<ShellRuntime>,
    dock_compositor: &Arc<Mutex<DockCompositorState>>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    dispatch_dock_reposition_with_post_action(
        target,
        Some(PendingDockPostAction::WakeFromHomeIndicator),
        false,
        runtime,
        dock_compositor,
        popovers,
    );
}

#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_lines)]
pub(crate) fn spawn_autohide_and_fullscreen_poller(
    stop_flag: Arc<AtomicBool>,
    runtime: Arc<ShellRuntime>,
    menubar_compositor: Arc<Mutex<MenuBarCompositorState>>,
    dock_compositor: Arc<Mutex<DockCompositorState>>,
    popovers: Arc<Mutex<PopoverController>>,
    spotlight: Arc<Mutex<SpotlightController>>,
    apps_launcher: Arc<Mutex<AppsLauncherController>>,
    secondary_menubar_host: Arc<Mutex<SecondaryMenuBarHost>>,
    home_indicator_host: Arc<Mutex<HomeIndicatorHost>>,
    volume_hud: Arc<Mutex<VolumeHudController>>,
    volume_hud_visible: Arc<AtomicBool>,
) -> JoinHandle<()> {
    thread::Builder::new()
        .name("shell-app-fullscreen-autohide".into())
        .spawn(move || {
            let _com = ComGuard::init_mta();
            // Pure event-driven window ecology via discrete `WindowTracker` events
            // (`EVENT_SYSTEM_FOREGROUND`, `EVENT_SYSTEM_MOVESIZEEND`, `EVENT_SYSTEM_MINIMIZESTART/END`)
            // + `>= 120 ms` coalesced single-window foreground `F11` probe (`0 Hz` EnumWindows at idle).
            const FOREGROUND_LOCATION_COOLDOWN_MS: u64 = 120;
            const CURSOR_ACTIVE_TICK_MS: u64 = 20;
            const CURSOR_IDLE_TICK_MS: u64 = 60;

            let started_at = Instant::now();
            let mut machine = DockAutoHideMachine::new();
            let mut mb_fs_machine = FullscreenTransitionMachine::new();
            let mut mb_fs_peek = FullscreenOverlayPeek::new();
            let mut dock_fs_machine = FullscreenTransitionMachine::new();
            let mut dock_fs_peek = FullscreenOverlayPeek::new();
            let mut migration_ctrl = DockMigrationController::new(runtime.active_dock_monitor());
            let mut same_mon_edge_gate = EdgeSummonGate::new();
            let mut sub_overlay_hold = SubOverlayHoldLock::new();
            let mut topmost_coalescer = TopmostReassertCoalescer::new();
            let mut fs_menubar_peeking = false;
            let mut fs_dock_peeking = false;
            let mut initial_modes_seeded = false;
            let mut last_fg_location_probe_ms: Option<u64> = None;
            let mut fg_location_tracker = ForegroundLocationTracker::new();
            let mut display_burst_until_ms: u64 = 0;
            let mut last_cursor: Option<(i32, i32)> = None;
            let mut prev_cursor_speed: Option<(i32, i32, u64)> = None;
            let mut cached_monitor_modes: BTreeMap<isize, MonitorWindowMode> = BTreeMap::new();
            let mut cached_primary_mode = MonitorWindowMode::NormalFloating;
            let mut cached_dock_mode = MonitorWindowMode::NormalFloating;
            let mut cached_primary_fs = false;
            let mut cached_dock_fs = false;
            let mut cached_fs_vec: Vec<isize> = Vec::new();
            let mut cached_fs_monitors: HashSet<isize> = HashSet::new();
            let mut cached_menubar_mode = MenuBarBackdropMode::TahoeTransparent;
            let mut was_cursor_hitting_dock = false;
            let mut cached_immersive_snap: Option<ImmersiveHideInput> = None;
            let mut last_immersive_probe_ms: Option<u64> = None;

            while !stop_flag.load(Ordering::Acquire) {
                let now_ms = started_at.elapsed().as_millis() as u64;

                // 0. Event-driven `WM_DISPLAYCHANGE` / `WM_DPICHANGED` relayout + DirChangeWatcher
                //    `motion_config.json` hot-reload (0 Hz Win32 syscalls when idle).
                let _ = runtime.poll_motion_config_reload();
                let display_dirty = runtime.take_display_dirty();
                if display_dirty || now_ms < display_burst_until_ms {
                    if display_dirty {
                        display_burst_until_ms = now_ms.saturating_add(1500);
                    }
                    let menu_hwnd = runtime.menubar_hwnd();
                    if menu_hwnd != 0 && display_layout_needs_refresh(&runtime) {
                        display_burst_until_ms = now_ms.saturating_add(1500);
                        let rt_ui = Arc::clone(&runtime);
                        let mc_ui = Arc::clone(&menubar_compositor);
                        let dc_ui = Arc::clone(&dock_compositor);
                        let pop_ui = Arc::clone(&popovers);
                        let sp_ui = Arc::clone(&spotlight);
                        let apps_ui = Arc::clone(&apps_launcher);
                        runtime.menubar_handle.update(move |mb_state, _| {
                            let _stage = enter_ui_stage(UiStage::DisplayChange);
                            apply_live_display_layout(
                                mb_state,
                                menu_hwnd,
                                &rt_ui,
                                &mc_ui,
                                &dc_ui,
                                &pop_ui,
                                &sp_ui,
                                &apps_ui,
                                "wm_display_burst",
                            );
                        });
                    }
                }

                // Keep Option/Alt live for open popovers and Clock DND.
                if runtime.is_popover_open() || runtime.is_option_alt_held() {
                    runtime.set_option_alt_held(is_alt_key_down());
                }

                // Cancel active Dock drag immediately if Escape is pressed (Dock uses
                // WS_EX_NOACTIVATE so WM_KEYDOWN is not routed to the Dock HWND).
                if runtime.is_dock_drag_active() && is_escape_key_down() {
                    runtime.cancel_active_dock_drag();
                }

                // Wake idle 0-FPS primary Dock once a 400 ms debounced multi-monitor reconcile
                // comes due (strictly 1 atomic Acquire load when nothing is pending).
                let pending_mm_reconcile = runtime.has_pending_multi_monitor_reconcile();
                if pending_mm_reconcile
                    && runtime.has_due_multi_monitor_reconcile(monotonic_now_ms())
                {
                    runtime.dock_handle.wake();
                    runtime.wake_dock_surface();
                }

                // Clear Tahoe mini Volume HUD immediately on expiry (atomic clear & hide; no
                // 250ms translucent fade-out leaving an empty glass box).
                let hud_visible = volume_hud_visible.load(Ordering::Acquire);
                if hud_visible {
                    let now_mono = monotonic_now_ms();
                    let hud_ref = Arc::clone(&volume_hud);
                    runtime.menubar_handle.update_if(move |state, _| {
                        let expired = now_mono >= state.volume_hud_deadline_ms
                            || !state.tick_volume_hud(now_mono);
                        if expired {
                            state.volume_hud_deadline_ms = 0;
                            if let Ok(mut hud) = hud_ref.lock() {
                                hud.hide();
                            }
                            true
                        } else {
                            false
                        }
                    });
                }

                let layout = runtime.current_layout();
                let monitor = layout.monitor_bounds_px();
                let primary_scale = (layout.scale as f32).max(0.5);
                let dock_layout = runtime.current_dock_layout();
                let dock_scale = (dock_layout.scale as f32).max(0.5);
                let app_count = runtime.dock_entries.read().map(|g| g.len()).unwrap_or(0);
                let dock_metrics = dock_layout.dock_scale_metrics();
                let resting_pill = compute_dock_pill_bounds_for_layout_with_metrics(
                    dock_layout.dock_size_dip.0,
                    dock_layout.dock_size_dip.1,
                    app_count,
                    &dock_layout.dock_layout_config,
                    &dock_metrics,
                );

                let cursor_opt = sync_cursor_screen_point();
                let mono_now_ms = monotonic_now_ms();
                if let Some((cx, cy)) = cursor_opt {
                    runtime.publish_cursor_sample(cx, cy, mono_now_ms);
                }
                let motion_cfg = runtime.current_motion_config();
                let wake_dwell_ms = u64::from(motion_cfg.measured.dock_autohide_delay_ms);
                let mb_fs_exit_delay_ms = if runtime.effective_reduce_motion() {
                    0
                } else {
                    u64::from(motion_cfg.measured.menubar_fullscreen_exit_delay_ms)
                };
                let reduce_motion = runtime.effective_reduce_motion();
                let user_auto_hide = runtime.dock_auto_hide_enabled.load(Ordering::Acquire);
                let raw_mouse_dy_px = runtime.take_raw_mouse_dy_px();
                let raw_mouse_is_absolute = runtime.raw_mouse_is_absolute();
                let mouse_button_down = is_any_mouse_button_down();
                let window_movesize_active = is_window_movesize_active();
                let (dock_horiz_speed_dip_per_sec, dock_vert_speed_dip_per_sec) =
                    match (cursor_opt, prev_cursor_speed) {
                        (Some(curr_px), Some((px, py, pms))) => {
                            let (vx, vy) = compute_cursor_velocity_dip_per_sec(
                                (px, py),
                                pms,
                                curr_px,
                                now_ms,
                                dock_scale.max(0.5),
                            );
                            (vx.abs(), vy)
                        }
                        _ => (0.0, 0.0),
                    };
                if let Some((cx, cy)) = cursor_opt {
                    prev_cursor_speed = Some((cx, cy, now_ms));
                }

                // 1. Read-only 6-gate per-HMONITOR Win11 window ecology strictly on discrete
                //    low-frequency events (`EVENT_SYSTEM_FOREGROUND`, `EVENT_SYSTEM_MOVESIZEEND`,
                //    `EVENT_SYSTEM_MINIMIZESTART/END`, `WM_DISPLAYCHANGE`) + `>= 120 ms` coalesced
                //    single-window foreground `F11` rect probe (0 EnumWindows at idle!).
                let dirty = runtime.take_window_event_dirty();
                let discrete_due = !initial_modes_seeded || dirty || display_dirty;
                let mut modes_refreshed = false;

                if discrete_due {
                    initial_modes_seeded = true;
                    last_fg_location_probe_ms = Some(now_ms);
                    let _ = take_foreground_location_dirty();
                    let own_hwnds = runtime.own_hwnds_vec();
                    let mode_map = query_monitor_window_modes(&own_hwnds);
                    let fs_vec: Vec<isize> = mode_map
                        .iter()
                        .filter_map(|(&hmon, &mode)| mode.is_fullscreen().then_some(hmon))
                        .collect();
                    cached_fs_monitors = fs_vec.iter().copied().collect();
                    runtime.set_fullscreen_monitors(fs_vec.clone());
                    runtime.set_monitor_window_modes(&mode_map);
                    cached_fs_vec = fs_vec;
                    cached_monitor_modes = mode_map;

                    let focus_hmon = query_active_focus_monitor(&own_hwnds, cursor_opt);
                    if focus_hmon != 0 {
                        runtime.set_active_focus_monitor(focus_hmon);
                    }
                    fg_location_tracker.seed_focus_monitor(focus_hmon);
                    modes_refreshed = true;
                } else if is_foreground_location_dirty()
                    && last_fg_location_probe_ms.is_none_or(|prev| {
                        now_ms.saturating_sub(prev) >= FOREGROUND_LOCATION_COOLDOWN_MS
                    })
                    && take_foreground_location_dirty()
                {
                    last_fg_location_probe_ms = Some(now_ms);
                    let own_hwnds = runtime.own_hwnds_vec();
                    if let Some((fg_hwnd, fg_hmon, next_mode)) =
                        probe_foreground_window_mode(&own_hwnds)
                    {
                        runtime.set_active_focus_monitor(fg_hmon);
                        match fg_location_tracker.on_probe(fg_hwnd, fg_hmon, next_mode) {
                            ForegroundLocationUpdate::SingleMonitor { hmonitor, mode } => {
                                if cached_monitor_modes.get(&hmonitor).copied() != Some(mode) {
                                    cached_monitor_modes.insert(hmonitor, mode);
                                    if mode.is_fullscreen() {
                                        cached_fs_monitors.insert(hmonitor);
                                        if !cached_fs_vec.contains(&hmonitor) {
                                            cached_fs_vec.push(hmonitor);
                                        }
                                    } else {
                                        cached_fs_monitors.remove(&hmonitor);
                                        cached_fs_vec.retain(|&m| m != hmonitor);
                                    }
                                    runtime.update_single_monitor_window_mode(hmonitor, mode);
                                    modes_refreshed = true;
                                }
                            }
                            ForegroundLocationUpdate::RelocatedAcrossMonitors { .. } => {
                                let mode_map = query_monitor_window_modes(&own_hwnds);
                                let fs_vec: Vec<isize> = mode_map
                                    .iter()
                                    .filter_map(|(&hmon, &mode)| {
                                        mode.is_fullscreen().then_some(hmon)
                                    })
                                    .collect();
                                cached_fs_monitors = fs_vec.iter().copied().collect();
                                runtime.set_fullscreen_monitors(fs_vec.clone());
                                runtime.set_monitor_window_modes(&mode_map);
                                cached_fs_vec = fs_vec;
                                cached_monitor_modes = mode_map;
                                modes_refreshed = true;
                            }
                        }
                    }
                }

                if modes_refreshed {
                    let primary_hmon = runtime.primary_monitor_id();
                    let dock_hmon = runtime.active_dock_monitor();
                    let primary_mode = cached_monitor_modes
                        .get(&primary_hmon)
                        .copied()
                        .unwrap_or_else(|| {
                            if primary_hmon == 0 {
                                cached_monitor_modes
                                    .values()
                                    .copied()
                                    .find(|m| m.is_fullscreen())
                                    .unwrap_or(MonitorWindowMode::NormalFloating)
                            } else {
                                MonitorWindowMode::NormalFloating
                            }
                        });
                    cached_primary_mode = primary_mode;
                    cached_dock_mode = cached_monitor_modes
                        .get(&dock_hmon)
                        .copied()
                        .unwrap_or(primary_mode);
                    cached_primary_fs = primary_mode.is_fullscreen();
                    cached_dock_fs = cached_dock_mode.is_fullscreen();

                    let desired_menubar_mode = resolve_menubar_backdrop_mode(
                        primary_mode,
                        primary_mode,
                        runtime.effective_reduce_transparency(),
                    );
                    if desired_menubar_mode != cached_menubar_mode {
                        cached_menubar_mode = desired_menubar_mode;
                        runtime.menubar_handle.update_if(move |state, _| {
                            if state.backdrop_mode != desired_menubar_mode {
                                state.backdrop_mode = desired_menubar_mode;
                                true
                            } else {
                                false
                            }
                        });
                        if let Ok(comp) = menubar_compositor.lock() {
                            let _ = comp.post_state_updated();
                        }
                    }
                }

                // Coalesce bursts of `EVENT_SYSTEM_FOREGROUND` / `EVENT_SYSTEM_MINIMIZESTART` /
                // `EVENT_SYSTEM_MINIMIZEEND` arriving within `< 16 ms` into a single topmost check.
                // Each call passes through `shell_compositor::needs_topmost_raise` (`0` SetWindowPos
                // when already above all non-Topmost external windows).
                if take_external_foreground_zorder_dirty() || dirty {
                    topmost_coalescer.note_event(now_ms);
                }
                if topmost_coalescer.take_due(now_ms) {
                    reassert_non_fullscreen_menubars_topmost(&runtime);
                    reassert_visible_home_indicators_topmost(&runtime);
                    keep_open_popover_above_dock(&runtime);
                }

                let immersive_probe_due = cached_immersive_snap.is_none()
                    || discrete_due
                    || last_immersive_probe_ms
                        .is_none_or(|prev| now_ms.saturating_sub(prev) >= 180)
                    || (cursor_opt != last_cursor
                        && cached_immersive_snap.is_some_and(evaluate_immersive_hide));
                if immersive_probe_due {
                    let own_hwnds = runtime.own_hwnds_vec();
                    cached_immersive_snap = Some(query_immersive_hide_snapshot(&own_hwnds));
                    last_immersive_probe_ms = Some(now_ms);
                }
                let immersive_hidden = cached_immersive_snap.is_some_and(evaluate_immersive_hide);

                let effective_smart_dodge = runtime.dodge_maximized_enabled.load(Ordering::Acquire)
                    && motion_cfg.tunables.dock_maximized_policy == MaximizedDockPolicy::SmartDodge;
                let mut cached_should_dodge = cached_dock_fs
                    || (effective_smart_dodge
                        && cached_dock_mode == MonitorWindowMode::Win11MaximizedOrBottomSnap);
                runtime
                    .dock_dodge_active
                    .store(cached_should_dodge, Ordering::Release);
                let _ = (&dock_metrics, &resting_pill, &monitor);

                // 2. Primary MenuBar fullscreen suspension (with 25 ms exit follow delay) & 2 DIP top-edge peek.
                for event in mb_fs_machine.update_with_show_delay(
                    now_ms,
                    cached_primary_fs,
                    mb_fs_exit_delay_ms,
                ) {
                    match event {
                        FullscreenTransitionEvent::BeginHide => {
                            fs_menubar_peeking = false;
                            mb_fs_peek.reset();
                            let pop_fs = Arc::clone(&popovers);
                            let rt_fs = Arc::clone(&runtime);
                            runtime.popover_handle.update(move |state, _| {
                                if !rt_fs.is_dock_popover_open()
                                    && let Ok(mut pop) = pop_fs.lock()
                                {
                                    pop.close_with_state(state, &rt_fs);
                                }
                            });
                            let menu_comp_ui = Arc::clone(&menubar_compositor);
                            runtime.menubar_handle.update(move |state, _| {
                                let _stage = enter_ui_stage(UiStage::WindowLifecycle);
                                state.set_fullscreen_hidden(true);
                                if let Ok(mut comp) = menu_comp_ui.lock() {
                                    comp.begin_fullscreen_hide();
                                }
                            });
                        }
                        FullscreenTransitionEvent::FinishHide => {
                            let menu_comp_ui = Arc::clone(&menubar_compositor);
                            runtime.menubar_handle.update(move |_state, _| {
                                let _stage = enter_ui_stage(UiStage::WindowLifecycle);
                                if let Ok(mut comp) = menu_comp_ui.lock() {
                                    comp.finish_fullscreen_hide();
                                }
                            });
                        }
                        FullscreenTransitionEvent::BeginShow => {
                            mb_fs_peek.reset();
                            fs_menubar_peeking = false;
                            let menu_comp_ui = Arc::clone(&menubar_compositor);
                            runtime.menubar_handle.update(move |state, _| {
                                let _stage = enter_ui_stage(UiStage::WindowLifecycle);
                                if let Ok(mut comp) = menu_comp_ui.lock() {
                                    comp.begin_fullscreen_show();
                                }
                                state.set_fullscreen_hidden(false);
                            });
                        }
                        FullscreenTransitionEvent::FinishShow => {
                            let menu_comp_ui = Arc::clone(&menubar_compositor);
                            runtime.menubar_handle.update(move |_state, _| {
                                let _stage = enter_ui_stage(UiStage::WindowLifecycle);
                                if let Ok(mut comp) = menu_comp_ui.lock() {
                                    comp.finish_fullscreen_show();
                                }
                            });
                        }
                    }
                }
                if cached_primary_fs && !mb_fs_machine.is_transitioning() {
                    let cursor_at_top_2dip = cursor_opt.is_some_and(|pt| {
                        is_cursor_at_top_wake_edge(
                            pt,
                            monitor.left,
                            monitor.right,
                            monitor.top,
                            primary_scale,
                        )
                    });
                    let cursor_in_menubar = fs_menubar_peeking
                        && cursor_opt.is_some_and(|(cx, cy)| {
                            cx >= monitor.left
                                && cx < monitor.right
                                && cy >= monitor.top
                                && cy <= monitor.top + layout.menubar_height_px() + 4
                        });
                    let primary_hmon = runtime.primary_monitor_id();
                    let primary_popover_open = runtime.is_menubar_popover_open()
                        && (primary_hmon == 0 || runtime.active_focus_monitor() == primary_hmon);
                    let peek_dec = mb_fs_peek.update(FullscreenOverlayPeekInput {
                        now_ms,
                        is_fullscreen: true,
                        cursor_at_top_2dip,
                        cursor_in_menubar,
                        menubar_popover_open: primary_popover_open,
                        cursor_at_bottom_4dip: false,
                        cursor_in_dock: false,
                        dock_popover_open: false,
                        dock_autohide_delay_ms: wake_dwell_ms,
                    });
                    if peek_dec.show_menubar_overlay != fs_menubar_peeking {
                        fs_menubar_peeking = peek_dec.show_menubar_overlay;
                        let show = fs_menubar_peeking;
                        let mb_hwnd = runtime.menubar_hwnd();
                        let mc_ui = Arc::clone(&menubar_compositor);
                        runtime.menubar_handle.update(move |state, _| {
                            state.set_fullscreen_hidden(!show);
                            if let Ok(mut comp) = mc_ui.lock() {
                                if show {
                                    comp.begin_fullscreen_show();
                                    comp.finish_fullscreen_show();
                                } else {
                                    comp.finish_fullscreen_hide();
                                }
                            }
                            if show && mb_hwnd != 0 {
                                let _ = ensure_menubar_overlay_topmost_interactive(mb_hwnd);
                            }
                        });
                    }
                }

                // 3. Cross-monitor singleton Dock summon & hot-unplug migration controller.
                let topology = runtime.current_monitor_topology();
                let rt_active_dock = runtime.active_dock_monitor();
                if !migration_ctrl.is_migrating()
                    && rt_active_dock != 0
                    && rt_active_dock != migration_ctrl.active_dock_monitor()
                {
                    migration_ctrl = DockMigrationController::new(rt_active_dock);
                }
                let edge_cfg = EdgeSummonConfig {
                    max_horizontal_sweep_dip_per_sec: 500.0,
                    autohide_overpush_dip: motion_cfg.tunables.dock_autohide_overpush_dip,
                    autohide_touch_ms: u64::from(motion_cfg.tunables.dock_autohide_touch_ms),
                    autohide_static_dwell_ms: u64::from(
                        motion_cfg.tunables.dock_autohide_static_dwell_ms,
                    ),
                    cross_monitor_overpush_dip: motion_cfg.tunables.dock_monitor_overpush_dip,
                    cross_monitor_overpush_max_ms: 80,
                    cross_monitor_static_dwell_ms: u64::from(
                        motion_cfg.tunables.dock_monitor_summon_dwell_ms,
                    ),
                    fullscreen_overpush_dip: motion_cfg.tunables.dock_fullscreen_overpush_dip,
                    fullscreen_static_dwell_ms: u64::from(
                        motion_cfg.measured.dock_fullscreen_peek_delay_ms,
                    ),
                };
                let mig_cfg = DockMigrationConfig {
                    edge: runtime.dock_position(),
                    separate_spaces: runtime.separate_spaces_enabled(),
                    summon_dwell_ms: u64::from(motion_cfg.tunables.dock_monitor_summon_dwell_ms),
                    fullscreen_summon_dwell_ms: u64::from(
                        motion_cfg.measured.dock_fullscreen_peek_delay_ms,
                    ),
                    push_threshold_px: motion_cfg.tunables.dock_monitor_push_threshold_px as i32,
                    push_dwell_ms: u64::from(motion_cfg.tunables.dock_monitor_push_dwell_ms),
                    overpush_threshold_dip: motion_cfg.tunables.dock_monitor_overpush_dip,
                    overpush_window_ms: 80,
                    fullscreen_overpush_threshold_dip: motion_cfg
                        .tunables
                        .dock_fullscreen_overpush_dip,
                    max_horizontal_sweep_dip_per_sec: 500.0,
                    retract_ms: u64::from(motion_cfg.tunables.dock_monitor_retract_ms),
                    present_ms: u64::from(motion_cfg.tunables.dock_monitor_present_ms),
                    reduce_motion,
                    reduce_motion_fade_ms: 75,
                };
                let mig_input = DockMigrationInput {
                    now_ms,
                    cursor_px: cursor_opt,
                    raw_mouse_dy_px,
                    raw_mouse_is_absolute,
                    mouse_button_down,
                    window_movesize_active,
                    dock_currently_visible: !runtime.dock_currently_hidden.load(Ordering::Acquire),
                    fullscreen_monitors: &cached_fs_vec,
                };
                for action in migration_ctrl.tick(&topology, &mig_cfg, mig_input) {
                    match action {
                        DockMigrationAction::CloseTransientOverlays => {
                            runtime.cancel_active_dock_drag();
                            let rt_close = Arc::clone(&runtime);
                            let pop_close = Arc::clone(&popovers);
                            let apps_close = Arc::clone(&apps_launcher);
                            runtime.dock_handle.update(move |_, _| {
                                if let Ok(mut ctrl) = pop_close.try_lock()
                                    && rt_close.is_dock_popover_open()
                                {
                                    ctrl.close(&rt_close);
                                }
                                if let Ok(mut apps) = apps_close.try_lock()
                                    && apps.is_open()
                                {
                                    apps.close(&rt_close);
                                }
                            });
                        }
                        DockMigrationAction::BeginRetractOld { duration_ms, .. } => {
                            runtime.dock_currently_hidden.store(true, Ordering::Release);
                            runtime.dock_peek_active.store(false, Ordering::Release);
                            let dc_ui = Arc::clone(&dock_compositor);
                            runtime.dock_handle.update(move |state, _| {
                                state.start_migration_retract(duration_ms as u32);
                                if let Ok(mut dc) = dc_ui.lock() {
                                    dc.set_auto_hidden(true);
                                }
                            });
                            runtime.wake_dock_surface();
                        }
                        DockMigrationAction::RepositionToMonitor {
                            target,
                            animate_present,
                            present_duration_ms,
                            reduce_motion: act_rm,
                        } => {
                            dock_fs_machine = FullscreenTransitionMachine::new();
                            dock_fs_peek.reset();
                            fs_dock_peeking = false;
                            machine.reset_peek();
                            let target_is_fs = cached_fs_monitors.contains(&target.hmonitor);
                            cached_dock_fs = target_is_fs;
                            runtime.fullscreen_active.store(target_is_fs, Ordering::Release);
                            let remain_hidden = user_auto_hide || target_is_fs;
                            if animate_present && user_auto_hide && !target_is_fs {
                                // Prime `DockAutoHideMachine` peek immediately on summoned presentation.
                                let _ = machine.update_with_delay(
                                    DockAutoHideInput {
                                        now_ms,
                                        user_auto_hide: true,
                                        should_dodge_windows: false,
                                        cursor_at_bottom_edge: true,
                                        cursor_in_expanded_dock: true,
                                        dock_popover_open: false,
                                    },
                                    0,
                                );
                            } else if animate_present && target_is_fs {
                                fs_dock_peeking = true;
                                let _ = dock_fs_peek.update(FullscreenOverlayPeekInput {
                                    now_ms,
                                    is_fullscreen: true,
                                    cursor_at_top_2dip: false,
                                    cursor_in_menubar: false,
                                    menubar_popover_open: false,
                                    cursor_at_bottom_4dip: true,
                                    cursor_in_dock: true,
                                    dock_popover_open: false,
                                    dock_autohide_delay_ms: 0,
                                });
                            }
                            dispatch_dock_reposition_to_target(
                                target,
                                animate_present,
                                present_duration_ms,
                                act_rm,
                                remain_hidden,
                                &runtime,
                                &dock_compositor,
                                &popovers,
                            );
                        }
                        DockMigrationAction::FinishPresent { .. } => {}
                    }
                }

                // Consume instant pure-WM_MOUSEMOVE Home Indicator wake or cross-monitor recall.
                if let Some(wake_req) = runtime.take_pending_home_indicator_dock_wake() {
                    let current_dock_hmon = runtime.active_dock_monitor();
                    same_mon_edge_gate.reset();
                    if wake_req.monitor_id == current_dock_hmon {
                        if cached_dock_fs {
                            dock_fs_peek.force_dock_peek_open();
                            fs_dock_peeking = true;
                        } else {
                            machine.force_peek_open();
                        }
                        runtime.dock_currently_hidden.store(false, Ordering::Release);
                        runtime.dock_peek_active.store(true, Ordering::Release);
                        runtime.set_dock_hide_progress(0.0);
                        let dc_ui = Arc::clone(&dock_compositor);
                        let suppress_topmost = cached_dock_mode.is_exclusive_d3d();
                        let fs_now = cached_dock_fs;
                        runtime.dock_handle.update(move |state, _| {
                            let _stage = enter_ui_stage(UiStage::DockSync);
                            let resting = state.current_resting_bounds();
                            if let Ok(mut comp) = dc_ui.lock() {
                                if fs_now {
                                    comp.set_fullscreen_hidden(false, false, resting);
                                    comp.set_auto_hidden(false);
                                } else {
                                    comp.set_auto_hidden_with_topmost(false, !suppress_topmost);
                                }
                            }
                            state.wake_from_home_indicator();
                        });
                        runtime.wake_dock_surface();
                    } else if let Some(target) = topology.find_by_hmonitor(wake_req.monitor_id) {
                        runtime.cancel_active_dock_drag();
                        if runtime.is_dock_popover_open() {
                            let rt_close = Arc::clone(&runtime);
                            let pop_close = Arc::clone(&popovers);
                            runtime.dock_handle.update(move |_, _| {
                                if rt_close.is_dock_popover_open()
                                    && let Ok(mut ctrl) = pop_close.try_lock()
                                {
                                    ctrl.close(&rt_close);
                                }
                            });
                        }
                        if apps_launcher.try_lock().is_ok_and(|a| a.is_open()) {
                            let rt_close = Arc::clone(&runtime);
                            let apps_close = Arc::clone(&apps_launcher);
                            runtime.dock_handle.update(move |_, _| {
                                if let Ok(mut apps) = apps_close.try_lock()
                                    && apps.is_open()
                                {
                                    apps.close(&rt_close);
                                }
                            });
                        }

                        migration_ctrl.set_active_dock_monitor(target.hmonitor);
                        dock_fs_machine = FullscreenTransitionMachine::new();
                        dock_fs_peek.reset();
                        fs_dock_peeking = false;
                        machine.reset_peek();

                        cached_dock_mode = cached_monitor_modes
                            .get(&target.hmonitor)
                            .copied()
                            .unwrap_or(MonitorWindowMode::NormalFloating);
                        let target_is_fs = cached_fs_monitors.contains(&target.hmonitor)
                            || cached_dock_mode.is_fullscreen();
                        cached_dock_fs = target_is_fs;
                        cached_should_dodge = target_is_fs
                            || (effective_smart_dodge
                                && cached_dock_mode == MonitorWindowMode::Win11MaximizedOrBottomSnap);
                        runtime
                            .dock_dodge_active
                            .store(cached_should_dodge, Ordering::Release);
                        runtime
                            .fullscreen_active
                            .store(target_is_fs, Ordering::Release);
                        runtime.dock_currently_hidden.store(false, Ordering::Release);
                        runtime.dock_peek_active.store(true, Ordering::Release);
                        runtime.set_dock_hide_progress(0.0);

                        if target_is_fs {
                            let _ = dock_fs_machine.update(now_ms, true);
                            let _ = dock_fs_machine.update(now_ms.saturating_add(1_000), true);
                            fs_dock_peeking = true;
                            dock_fs_peek.force_dock_peek_open();
                        } else if user_auto_hide || cached_should_dodge {
                            machine.force_peek_open();
                        }

                        dispatch_dock_wake_from_home_indicator_to_target(
                            *target,
                            &runtime,
                            &dock_compositor,
                            &popovers,
                        );
                    }
                }

                // Refresh active Dock monitor geometry after possible migration reposition above.
                let dock_layout = runtime.current_dock_layout();
                let dock_monitor = dock_layout.monitor_bounds_px();
                let dock_scale = (dock_layout.scale as f32).max(0.5);
                let dock_metrics = dock_layout.dock_scale_metrics();
                let resting_pill = compute_dock_pill_bounds_for_layout_with_metrics(
                    dock_layout.dock_size_dip.0,
                    dock_layout.dock_size_dip.1,
                    app_count,
                    &dock_layout.dock_layout_config,
                    &dock_metrics,
                );
                let anim_x_span = runtime.dock_anim_x_span_dip(resting_pill);
                let expanded_keep_open = compute_expanded_dock_keep_open_rect_px_with_margin(
                    dock_layout.dock_pos_px,
                    dock_monitor.bottom,
                    (
                        resting_pill.x,
                        resting_pill.y,
                        resting_pill.width,
                        resting_pill.height,
                    ),
                    anim_x_span,
                    dock_scale,
                    HOME_INDICATOR_KEEP_OPEN_MARGIN_DIP,
                );

                let dock_popover_open = runtime.is_dock_popover_open();
                let dock_drag_active = runtime.is_dock_drag_active();
                let apps_launcher_open = apps_launcher.try_lock().is_ok_and(|a| a.is_open());
                let hold_probe_needed = !runtime.dock_currently_hidden.load(Ordering::Acquire)
                    || sub_overlay_hold.is_holding()
                    || dock_popover_open
                    || apps_launcher_open;
                let native_or_tray_open = hold_probe_needed && is_native_popup_menu_open();
                let dock_hold_visible = sub_overlay_hold.update(
                    now_ms,
                    dock_popover_open || apps_launcher_open || native_or_tray_open,
                    u64::from(motion_cfg.tunables.dock_sub_overlay_hold_grace_ms),
                );
                let active_dock_hmon = runtime.active_dock_monitor();
                let exposed_dock_bottom = cursor_opt.is_some_and(|(cx, _)| {
                    active_dock_hmon == 0 || topology.is_exposed_bottom_edge(active_dock_hmon, cx)
                });
                let in_covered_dock_seam = cursor_opt.is_some_and(|pt| {
                    active_dock_hmon != 0
                        && !exposed_dock_bottom
                        && topology.is_cursor_in_monitor_covered_seam(active_dock_hmon, pt)
                });
                let seam_recall_cfg = CoveredSeamRecallConfig::default();

                // 4. Singleton Dock fullscreen suspension & dual-channel bottom-edge peek on `active_dock_monitor`.
                let mut any_active_motion = migration_ctrl.is_migrating()
                    || mb_fs_machine.has_delayed_show()
                    || mb_fs_machine.is_transitioning();
                if !migration_ctrl.is_migrating() {
                    for event in dock_fs_machine.update(now_ms, cached_dock_fs) {
                        match event {
                            FullscreenTransitionEvent::BeginHide => {
                                runtime.fullscreen_active.store(true, Ordering::Release);
                                dock_fs_peek.reset();
                                fs_dock_peeking = false;
                                machine.reset_peek();
                                runtime.dock_peek_active.store(false, Ordering::Release);
                                let pop_fs = Arc::clone(&popovers);
                                let rt_fs = Arc::clone(&runtime);
                                runtime.popover_handle.update(move |state, _| {
                                    if rt_fs.is_dock_popover_open()
                                        && let Ok(mut pop) = pop_fs.lock()
                                    {
                                        pop.close_with_state(state, &rt_fs);
                                    }
                                });
                                runtime.dock_currently_hidden.store(true, Ordering::Release);
                                runtime.set_dock_drag_active(false);
                                runtime.set_dock_drag_click_suppressed(false);
                                let dock_comp_ui = Arc::clone(&dock_compositor);
                                runtime.dock_handle.update(move |state, _| {
                                    let _stage = enter_ui_stage(UiStage::WindowLifecycle);
                                    state.cancel_drag();
                                    state.set_auto_hidden(true);
                                    if let Ok(mut comp) = dock_comp_ui.lock() {
                                        comp.set_auto_hidden(true);
                                    }
                                });
                            }
                            FullscreenTransitionEvent::FinishHide => {
                                runtime.set_dock_hide_progress(1.0);
                                runtime.set_dock_drag_active(false);
                                runtime.set_dock_drag_click_suppressed(false);
                                let dock_comp_ui = Arc::clone(&dock_compositor);
                                runtime.dock_handle.update(move |state, _| {
                                    let _stage = enter_ui_stage(UiStage::WindowLifecycle);
                                    state.cancel_drag();
                                    state.snap_auto_hidden(true);
                                    let resting = state.current_resting_bounds();
                                    if let Ok(mut comp) = dock_comp_ui.lock() {
                                        comp.set_fullscreen_hidden(true, true, resting);
                                    }
                                });
                            }
                            FullscreenTransitionEvent::BeginShow => {
                                runtime.fullscreen_active.store(false, Ordering::Release);
                                dock_fs_peek.reset();
                                fs_dock_peeking = false;
                                let dock_remain_hidden = user_auto_hide || cached_should_dodge;
                                runtime
                                    .dock_currently_hidden
                                    .store(dock_remain_hidden, Ordering::Release);
                                if !dock_remain_hidden {
                                    runtime.set_dock_hide_progress(0.0);
                                } else {
                                    runtime.set_dock_hide_progress(1.0);
                                }
                                let dock_comp_ui = Arc::clone(&dock_compositor);
                                runtime.dock_handle.update(move |state, _| {
                                    let _stage = enter_ui_stage(UiStage::WindowLifecycle);
                                    let resting = state.current_resting_bounds();
                                    let mut was_os_hidden = true;
                                    if let Ok(mut comp) = dock_comp_ui.lock() {
                                        was_os_hidden = comp.is_fullscreen_hidden();
                                        comp.set_fullscreen_hidden(false, true, resting);
                                    }
                                    if dock_remain_hidden {
                                        state.snap_auto_hidden(true);
                                    } else {
                                        if was_os_hidden {
                                            state.snap_auto_hidden(true);
                                        }
                                        state.set_auto_hidden(false);
                                        if let Ok(mut comp) = dock_comp_ui.lock() {
                                            comp.set_auto_hidden(false);
                                        }
                                    }
                                });
                            }
                            FullscreenTransitionEvent::FinishShow => {}
                        }
                    }

                    if cached_dock_fs || dock_fs_machine.target_fullscreen() {
                        if cached_dock_fs && !dock_fs_machine.is_transitioning() {
                            let at_bottom_4dip = cursor_opt.is_some_and(|pt| {
                                is_cursor_at_bottom_wake_edge(
                                    pt,
                                    dock_monitor.left,
                                    dock_monitor.right,
                                    dock_monitor.bottom,
                                    dock_scale,
                                )
                            });
                            let gate_res = if fs_dock_peeking {
                                same_mon_edge_gate.reset();
                                None
                            } else {
                                Some(same_mon_edge_gate.update_with_seam(
                                    &edge_cfg,
                                    &seam_recall_cfg,
                                    EdgeSummonSeamInput {
                                        base: EdgeSummonInput {
                                            now_ms,
                                            scenario: EdgeSummonScenario::FullscreenPeek,
                                            at_bottom_edge: at_bottom_4dip,
                                            exposed_bottom_edge: exposed_dock_bottom,
                                            mouse_button_down,
                                            window_movesize_active,
                                            horizontal_speed_dip_per_sec:
                                                dock_horiz_speed_dip_per_sec,
                                            raw_mouse_dy_px,
                                            raw_mouse_is_absolute,
                                            dpi_scale: dock_scale,
                                        },
                                        in_covered_seam_band: in_covered_dock_seam,
                                        vertical_speed_dip_per_sec: dock_vert_speed_dip_per_sec,
                                    },
                                ))
                            };
                            let cursor_at_bottom_4dip =
                                gate_res.map_or(at_bottom_4dip && exposed_dock_bottom, |r| {
                                    r.triggered
                                });
                            let cursor_in_dock = fs_dock_peeking
                                && cursor_opt.is_some_and(|(cx, cy)| {
                                    expanded_keep_open.contains_point(cx, cy)
                                });

                            let peek_dec = dock_fs_peek.update_with_hide_delay(
                                FullscreenOverlayPeekInput {
                                    now_ms,
                                    is_fullscreen: true,
                                    cursor_at_top_2dip: false,
                                    cursor_in_menubar: false,
                                    menubar_popover_open: false,
                                    cursor_at_bottom_4dip,
                                    cursor_in_dock,
                                    dock_popover_open: dock_hold_visible || dock_drag_active,
                                    dock_autohide_delay_ms: 0,
                                },
                                HOME_INDICATOR_DOCK_HIDE_DELAY_MS,
                            );

                            if peek_dec.show_dock_overlay != fs_dock_peeking {
                                fs_dock_peeking = peek_dec.show_dock_overlay;
                                let show = fs_dock_peeking;
                                runtime.dock_currently_hidden.store(!show, Ordering::Release);
                                runtime.dock_peek_active.store(show, Ordering::Release);
                                runtime.set_dock_hide_progress(if show { 0.0 } else { 1.0 });
                                if !show {
                                    runtime.set_dock_drag_active(false);
                                    runtime.set_dock_drag_click_suppressed(false);
                                }
                                let dc_ui = Arc::clone(&dock_compositor);
                                runtime.dock_handle.update(move |state, _| {
                                    let resting = state.current_resting_bounds();
                                    if show {
                                        state.snap_auto_hidden(true);
                                        state.set_auto_hidden(false);
                                        if let Ok(mut comp) = dc_ui.lock() {
                                            comp.set_fullscreen_hidden(false, false, resting);
                                            comp.set_auto_hidden(false);
                                        }
                                    } else {
                                        state.cancel_drag();
                                        state.snap_auto_hidden(true);
                                        if let Ok(mut comp) = dc_ui.lock() {
                                            comp.set_fullscreen_hidden(true, true, resting);
                                        }
                                    }
                                });
                            }

                            let dock_hwnd = runtime.dock_hwnd();
                            if dock_hwnd != 0 {
                                let hits = fs_dock_peeking
                                    && (dock_drag_active
                                        || cursor_opt.is_some_and(|(cx, cy)| {
                                            runtime.dock_hit_contains_screen_point(cx, cy)
                                        }));
                                let want_ct = !hits;
                                if runtime.should_apply_dock_click_through(want_ct) {
                                    let _ = sync_window_click_through_ex_style(dock_hwnd, want_ct);
                                }
                            }
                        }

                        if dock_fs_machine.is_transitioning() || fs_dock_peeking || dock_drag_active {
                            any_active_motion = true;
                        }
                    } else {
                        // Normal Smart Auto-Hide / Maximized SmartDodge & Dual-Channel Bottom-Edge Peek.
                        let strip_2dip_px = (2.0 * dock_scale).round().max(1.0) as i32;
                        let at_bottom_2dip = cursor_opt.is_some_and(|(cx, cy)| {
                            cx >= dock_monitor.left
                                && cx < dock_monitor.right
                                && cy >= dock_monitor.bottom - strip_2dip_px
                                && cy <= dock_monitor.bottom
                        });
                        let cursor_at_bottom_edge = if runtime
                            .dock_currently_hidden
                            .load(Ordering::Acquire)
                        {
                            same_mon_edge_gate
                                .update_with_seam(
                                    &edge_cfg,
                                    &seam_recall_cfg,
                                    EdgeSummonSeamInput {
                                        base: EdgeSummonInput {
                                            now_ms,
                                            scenario: EdgeSummonScenario::AutoHideOrDodge,
                                            at_bottom_edge: at_bottom_2dip,
                                            exposed_bottom_edge: exposed_dock_bottom,
                                            mouse_button_down,
                                            window_movesize_active,
                                            horizontal_speed_dip_per_sec:
                                                dock_horiz_speed_dip_per_sec,
                                            raw_mouse_dy_px,
                                            raw_mouse_is_absolute,
                                            dpi_scale: dock_scale,
                                        },
                                        in_covered_seam_band: in_covered_dock_seam,
                                        vertical_speed_dip_per_sec: dock_vert_speed_dip_per_sec,
                                    },
                                )
                                .triggered
                        } else {
                            same_mon_edge_gate.reset();
                            at_bottom_2dip && exposed_dock_bottom
                        };
                        let cursor_in_expanded_dock = cursor_opt
                            .is_some_and(|(cx, cy)| expanded_keep_open.contains_point(cx, cy));

                        let decision = machine.update_with_delays(
                            DockAutoHideInput {
                                now_ms,
                                user_auto_hide,
                                should_dodge_windows: cached_should_dodge,
                                cursor_at_bottom_edge,
                                cursor_in_expanded_dock,
                                dock_popover_open: dock_hold_visible || dock_drag_active,
                            },
                            0,
                            HOME_INDICATOR_DOCK_HIDE_DELAY_MS,
                        );
                        runtime
                            .dock_peek_active
                            .store(decision.dock_peek_active, Ordering::Release);

                        let currently_hidden =
                            runtime.dock_currently_hidden.load(Ordering::Acquire);
                        if decision.should_hide != currently_hidden {
                            runtime
                                .dock_currently_hidden
                                .store(decision.should_hide, Ordering::Release);
                            let next_hidden = decision.should_hide;
                            if next_hidden {
                                runtime.set_dock_drag_active(false);
                                runtime.set_dock_drag_click_suppressed(false);
                            }
                            let dock_comp_ui = Arc::clone(&dock_compositor);
                            let suppress_topmost = cached_dock_mode.is_exclusive_d3d();
                            runtime.dock_handle.update(move |state, _| {
                                let _stage = enter_ui_stage(UiStage::DockSync);
                                if next_hidden {
                                    state.cancel_drag();
                                }
                                state.set_auto_hidden(next_hidden);
                                if let Ok(mut comp) = dock_comp_ui.lock() {
                                    comp.set_auto_hidden_with_topmost(
                                        next_hidden,
                                        !suppress_topmost,
                                    );
                                }
                            });
                        }

                        let dock_hwnd = runtime.dock_hwnd();
                        let cursor_hits_dock = if dock_hwnd != 0 {
                            !decision.should_hide
                                && (dock_drag_active
                                    || cursor_opt.is_some_and(|(cx, cy)| {
                                        runtime.dock_hit_contains_screen_point(cx, cy)
                                    }))
                        } else {
                            false
                        };
                        if dock_hwnd != 0 {
                            let want_click_through = !cursor_hits_dock;
                            if runtime.should_apply_dock_click_through(want_click_through) {
                                let _ =
                                    sync_window_click_through_ex_style(dock_hwnd, want_click_through);
                            }
                        }
                        if !was_cursor_hitting_dock && cursor_hits_dock && !dock_drag_active {
                            DOCK_VSYNC_ENTER_HINT.store(true, Ordering::Release);
                            runtime.wake_dock_surface();
                        }
                        if was_cursor_hitting_dock && !cursor_hits_dock && !dock_drag_active {
                            runtime.dock_handle.update_if(|state, _| {
                                if state.is_hovering() || state.hovered_index.is_some() {
                                    state.on_pointer_leave();
                                    true
                                } else {
                                    false
                                }
                            });
                            runtime.wake_dock_surface();
                        }
                        was_cursor_hitting_dock = cursor_hits_dock;

                        if decision.dock_peek_active
                            || at_bottom_2dip
                            || in_covered_dock_seam
                            || cursor_in_expanded_dock
                            || dock_hold_visible
                            || dock_popover_open
                        {
                            any_active_motion = true;
                        }
                    }
                }

                // 5. Independent per-monitor fullscreen isolation & top 2 DIP peek for all
                //    non-primary `MenuBar` instances.
                let sec_menubars = secondary_menubar_host
                    .try_lock()
                    .map(|h| h.snapshot_instances())
                    .unwrap_or_default();
                for (sec_rt, sec_comp) in &sec_menubars {
                    let sec_layout = sec_rt.current_layout();
                    let sec_mon = sec_layout.monitor_bounds_px();
                    let sec_scale = (sec_layout.scale as f32).max(0.5);
                    let sec_mode = cached_monitor_modes
                        .get(&sec_rt.hmonitor)
                        .copied()
                        .unwrap_or(MonitorWindowMode::NormalFloating);
                    let sec_fs = sec_mode.is_fullscreen();

                    if modes_refreshed {
                        let desired_mode = resolve_menubar_backdrop_mode(
                            cached_primary_mode,
                            sec_mode,
                            runtime.effective_reduce_transparency(),
                        );
                        if desired_mode != sec_rt.current_backdrop_mode() {
                            sec_rt.set_backdrop_mode(desired_mode);
                            sec_rt.app_handle.update_if(move |state, _| {
                                if state.backdrop_mode != desired_mode {
                                    state.backdrop_mode = desired_mode;
                                    true
                                } else {
                                    false
                                }
                            });
                            if let Ok(c) = sec_comp.lock() {
                                let _ = c.post_state_updated();
                            }
                            sec_rt.app_handle.wake();
                        }
                    }

                    let (fs_events, sec_has_delayed_show) = {
                        let mut fsm = sec_rt.fs_machine.lock().unwrap_or_else(|e| e.into_inner());
                        let evs = fsm.update_with_show_delay(now_ms, sec_fs, mb_fs_exit_delay_ms);
                        (evs, fsm.has_delayed_show() || fsm.is_transitioning())
                    };
                    if sec_has_delayed_show {
                        any_active_motion = true;
                    }
                    for ev in fs_events {
                        match ev {
                            FullscreenTransitionEvent::BeginHide => {
                                sec_rt.fullscreen_active.store(true, Ordering::Release);
                                sec_rt.fullscreen_peeking.store(false, Ordering::Release);
                                if let Ok(mut pk) = sec_rt.fs_peek.lock() {
                                    pk.reset();
                                }
                                let comp_ui = Arc::clone(sec_comp);
                                sec_rt.app_handle.update(move |state, _| {
                                    state.set_fullscreen_hidden(true);
                                    if let Ok(mut c) = comp_ui.lock() {
                                        c.begin_fullscreen_hide();
                                    }
                                });
                            }
                            FullscreenTransitionEvent::FinishHide => {
                                let comp_ui = Arc::clone(sec_comp);
                                sec_rt.app_handle.update(move |_, _| {
                                    if let Ok(mut c) = comp_ui.lock() {
                                        c.finish_fullscreen_hide();
                                    }
                                });
                            }
                            FullscreenTransitionEvent::BeginShow => {
                                sec_rt.fullscreen_active.store(false, Ordering::Release);
                                sec_rt.fullscreen_peeking.store(false, Ordering::Release);
                                if let Ok(mut pk) = sec_rt.fs_peek.lock() {
                                    pk.reset();
                                }
                                let comp_ui = Arc::clone(sec_comp);
                                sec_rt.app_handle.update(move |state, _| {
                                    if let Ok(mut c) = comp_ui.lock() {
                                        c.begin_fullscreen_show();
                                    }
                                    state.set_fullscreen_hidden(false);
                                });
                            }
                            FullscreenTransitionEvent::FinishShow => {
                                let comp_ui = Arc::clone(sec_comp);
                                sec_rt.app_handle.update(move |_, _| {
                                    if let Ok(mut c) = comp_ui.lock() {
                                        c.finish_fullscreen_show();
                                    }
                                });
                            }
                        }
                    }

                    let sec_target_fs = sec_rt
                        .fs_machine
                        .lock()
                        .map(|m| m.target_fullscreen())
                        .unwrap_or(false);
                    if sec_fs || sec_target_fs {
                        let transitioning = sec_rt
                            .fs_machine
                            .lock()
                            .map(|m| m.is_transitioning())
                            .unwrap_or(false);
                        if sec_fs && !transitioning {
                            let at_top_2dip = cursor_opt.is_some_and(|pt| {
                                is_cursor_at_top_wake_edge(
                                    pt,
                                    sec_mon.left,
                                    sec_mon.right,
                                    sec_mon.top,
                                    sec_scale,
                                )
                            });
                            let prev_peek = sec_rt.fullscreen_peeking.load(Ordering::Acquire);
                            let in_mb = prev_peek
                                && cursor_opt.is_some_and(|(cx, cy)| {
                                    cx >= sec_mon.left
                                        && cx < sec_mon.right
                                        && cy >= sec_mon.top
                                        && cy <= sec_mon.top + sec_layout.menubar_height_px() + 4
                                });
                            let sec_popover_open = runtime.is_menubar_popover_open()
                                && runtime.active_focus_monitor() == sec_rt.hmonitor;
                            let peek_dec = sec_rt
                                .fs_peek
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .update(FullscreenOverlayPeekInput {
                                    now_ms,
                                    is_fullscreen: true,
                                    cursor_at_top_2dip: at_top_2dip,
                                    cursor_in_menubar: in_mb,
                                    menubar_popover_open: sec_popover_open,
                                    cursor_at_bottom_4dip: false,
                                    cursor_in_dock: false,
                                    dock_popover_open: false,
                                    dock_autohide_delay_ms: wake_dwell_ms,
                                });
                            if peek_dec.show_menubar_overlay != prev_peek {
                                let show = peek_dec.show_menubar_overlay;
                                sec_rt.fullscreen_peeking.store(show, Ordering::Release);
                                let comp_ui = Arc::clone(sec_comp);
                                let sec_hwnd = sec_rt.menubar_hwnd.load(Ordering::Acquire);
                                sec_rt.app_handle.update(move |state, _| {
                                    state.set_fullscreen_hidden(!show);
                                    if let Ok(mut c) = comp_ui.lock() {
                                        if show {
                                            c.begin_fullscreen_show();
                                            c.finish_fullscreen_show();
                                        } else {
                                            c.finish_fullscreen_hide();
                                        }
                                    }
                                    if show && sec_hwnd != 0 {
                                        let _ = ensure_menubar_overlay_topmost_interactive(sec_hwnd);
                                    }
                                });
                            }
                            if sec_rt.fullscreen_peeking.load(Ordering::Acquire) || at_top_2dip {
                                any_active_motion = true;
                            }
                        }
                    }
                }

                // 5b. Multi-monitor Home Indicator visibility, immersive suppression & 28 ms recheck.
                let hi_fast_tick = HomeIndicatorHost::sync_visibility_and_rechecks_unlocked(
                    &home_indicator_host,
                    &runtime,
                    mono_now_ms,
                    cursor_opt,
                    immersive_hidden,
                    &cached_fs_monitors,
                );

                // 6. Window Fan hover-dwell (`400 ms`) & `150 ms` seam-crossing grace on the
                //    single global Dock (strictly non-activating & suppressed on drag/menu).
                let mut hovered_fan_target: Option<(WindowFanHoveredSlot, PopoverMonitorContext)> =
                    None;
                if let Some((cx, cy)) = cursor_opt {
                    let dock_hidden = runtime.dock_currently_hidden.load(Ordering::Acquire);
                    let dock_hwnd = runtime.dock_hwnd();
                    if !dock_hidden && dock_hwnd != 0 && !migration_ctrl.is_migrating() {
                        let (wx, wy) = dock_layout.dock_pos_px;
                        let (ww, wh) = (
                            dock_layout.dock_size_px.0 as i32,
                            dock_layout.dock_size_px.1 as i32,
                        );
                        if cx >= wx && cx < wx + ww && cy >= wy && cy < wy + wh {
                            let lx = (cx - wx) as f32 / dock_scale;
                            let ly = (cy - wy) as f32 / dock_scale;
                            if let Some(DockSlotHit::App {
                                entry,
                                anchor_x_dip,
                                ..
                            }) = runtime.hit_test_dock_slot_dip(lx, ly)
                                && !is_virtual_apps_launcher_id(&entry.app_id)
                            {
                                hovered_fan_target = Some((
                                    WindowFanHoveredSlot {
                                        monitor_hmonitor: runtime.active_dock_monitor(),
                                        app_id: entry.app_id,
                                        window_count: entry.windows.len(),
                                        anchor_x_dip,
                                    },
                                    PopoverMonitorContext::active_dock(&runtime),
                                ));
                            }
                        }
                    }
                }
                let (non_fan_open, fan_card_rect) = popovers
                    .try_lock()
                    .map(|p| {
                        (
                            p.is_non_fan_popover_open(),
                            p.is_window_fan_open()
                                .then(|| p.active_card_rect_px())
                                .flatten(),
                        )
                    })
                    .unwrap_or((false, None));
                let cursor_in_fan_card = fan_card_rect
                    .is_some_and(|r| cursor_opt.is_some_and(|(cx, cy)| r.contains(cx, cy)));
                let fan_dwell_ms =
                    u64::from(motion_cfg.tunables.dock_window_fan_dwell_ms);
                let fan_mon_ctx = hovered_fan_target.as_ref().map(|(_, ctx)| *ctx);
                let fan_slot = hovered_fan_target.map(|(slot, _)| slot);
                let fan_hover_active = fan_slot.as_ref().is_some_and(|s| s.window_count >= 2)
                    || cursor_in_fan_card
                    || fan_card_rect.is_some();
                let fan_action = runtime.tick_window_fan(WindowFanTickInput {
                    now_ms,
                    dwell_ms: fan_dwell_ms,
                    hovered_slot: fan_slot,
                    cursor_in_fan_card,
                    suppressed_by_ui: dock_drag_active || non_fan_open || is_escape_key_down(),
                });
                match fan_action {
                    WindowFanAction::Open {
                        monitor_hmonitor,
                        app_id,
                        anchor_x_dip,
                    } => {
                        if let Some(mon_ctx) = fan_mon_ctx {
                            runtime.mark_window_fan_opened(monitor_hmonitor, app_id.clone());
                            let rt_ui = Arc::clone(&runtime);
                            let pop_ui = Arc::clone(&popovers);
                            runtime.menubar_handle.update(move |_, _| {
                                if !open_window_fan_on_monitor(
                                    &app_id,
                                    anchor_x_dip,
                                    mon_ctx,
                                    &rt_ui,
                                    &pop_ui,
                                ) {
                                    rt_ui.dismiss_window_fan_visit();
                                }
                            });
                            runtime.wake_menubar_surface();
                        }
                    }
                    WindowFanAction::Close => {
                        let rt_ui = Arc::clone(&runtime);
                        let pop_ui = Arc::clone(&popovers);
                        runtime.menubar_handle.update(move |_, _| {
                            if let Ok(mut ctrl) = pop_ui.lock() {
                                ctrl.close_window_fan_only(&rt_ui);
                            }
                        });
                        runtime.wake_menubar_surface();
                    }
                    WindowFanAction::None => {}
                }

                let cursor_moved = cursor_opt != last_cursor;
                last_cursor = cursor_opt;
                let sleep_ms = if hi_fast_tick {
                    10
                } else if cursor_moved
                    || dirty
                    || topmost_coalescer.has_pending()
                    || any_active_motion
                    || dock_drag_active
                    || dock_hold_visible
                    || fan_hover_active
                    || pending_mm_reconcile
                    || cached_primary_fs
                    || cached_dock_fs
                {
                    CURSOR_ACTIVE_TICK_MS
                } else {
                    CURSOR_IDLE_TICK_MS
                };
                runtime.wait_autohide_poller_tick(Duration::from_millis(sleep_ms));
            }
        })
        .expect("spawn shell-app-fullscreen-autohide")
}


//! Event-driven [`crate::os_services::OsServicesHub`] bridge and per-subsystem dispatchers.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use crate::os_services::{
    AudioVolumeEvent, MediaPlaybackSnapshot, NetworkStatusSnapshot, OsServiceEvent, OsServicesHub,
    PowerStatusSnapshot, SystemNotificationsSnapshot, WifiAcmEvent,
    filter_dismissed_notifications,
};
use crate::popovers::{PopoverController, VolumeHudController};
use crate::state::ShellRuntime;
use crate::watchdog::{UiStage, enter_ui_stage};

use super::super::bootstrap::{
    enqueue_volume_hud_show, push_control_center_update_if_open,
    push_notification_center_update_if_open,
};

/// Starts the event-driven [`OsServicesHub`] (0 Hz idle polling for Audio, Output Devices, Power,
/// Network + Wi-Fi ACM, Bluetooth/Wi-Fi Radios, GSMTC Media, Night Light, Energy Saver, Hotspot,
/// Personalize, and UWP discovery).
pub(crate) fn start_os_services_hub(
    runtime: Arc<ShellRuntime>,
    volume_hud: Arc<Mutex<VolumeHudController>>,
    popovers: Arc<Mutex<PopoverController>>,
) -> Arc<OsServicesHub> {
    let rt = Arc::clone(&runtime);
    let hud = Arc::clone(&volume_hud);
    let pop = Arc::clone(&popovers);
    let hub = Arc::new(OsServicesHub::start(move |event| {
        dispatch_os_service_event(event, &rt, &hud, &pop);
    }));
    runtime.set_os_services_hub(Some(Arc::clone(&hub)));
    seed_initial_os_hub_snapshot(&runtime, &hub);
    runtime.sync_menubar_network_icon();
    hub.refresh_uwp_apps_async();
    hub
}

fn seed_initial_os_hub_snapshot(runtime: &ShellRuntime, hub: &OsServicesHub) {
    let initial_snap = hub.snapshot();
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

fn dispatch_os_service_event(
    event: OsServiceEvent,
    rt: &Arc<ShellRuntime>,
    hud: &Arc<Mutex<VolumeHudController>>,
    pop: &Arc<Mutex<PopoverController>>,
) {
    match event {
        OsServiceEvent::AudioChanged(evt) => handle_audio_changed(evt, rt, hud, pop),
        OsServiceEvent::AudioOutputsChanged(devices) => {
            *rt.last_audio_outputs
                .write()
                .unwrap_or_else(|e| e.into_inner()) = devices;
            push_control_center_update_if_open(rt, pop);
        }
        OsServiceEvent::PowerChanged(pwr) => handle_power_changed(pwr, rt, pop),
        OsServiceEvent::NetworkChanged(net) => handle_network_changed(net, rt, pop),
        OsServiceEvent::EthernetChanged(eth) => {
            *rt.last_ethernet_status
                .write()
                .unwrap_or_else(|e| e.into_inner()) = eth;
            rt.sync_menubar_network_icon();
            push_control_center_update_if_open(rt, pop);
        }
        OsServiceEvent::WifiNetworksChanged(nets) => {
            rt.cc_wifi_scanning.store(false, Ordering::Release);
            *rt.last_wifi_networks
                .write()
                .unwrap_or_else(|e| e.into_inner()) = nets;
            push_control_center_update_if_open(rt, pop);
        }
        OsServiceEvent::WifiAcmNotification(acm) => handle_wifi_acm_notification(acm, rt, pop),
        OsServiceEvent::BluetoothChanged(bt) => {
            *rt.last_bluetooth_status
                .write()
                .unwrap_or_else(|e| e.into_inner()) = bt;
            push_control_center_update_if_open(rt, pop);
        }
        OsServiceEvent::BluetoothDevicesChanged(snap) => {
            *rt.last_bluetooth_devices
                .write()
                .unwrap_or_else(|e| e.into_inner()) = snap;
            rt.cc_bt_connecting_ids
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .clear();
            push_control_center_update_if_open(rt, pop);
        }
        OsServiceEvent::BluetoothNearbyChanged(devs) => {
            *rt.last_bluetooth_nearby
                .write()
                .unwrap_or_else(|e| e.into_inner()) = devs;
            push_control_center_update_if_open(rt, pop);
        }
        OsServiceEvent::MediaChanged(media) => handle_media_changed(media, rt, pop),
        OsServiceEvent::PersonalizeChanged(p) => rt.apply_personalize_snapshot(p),
        OsServiceEvent::NightLightChanged(nl) => {
            *rt.last_night_light
                .write()
                .unwrap_or_else(|e| e.into_inner()) = nl;
            push_control_center_update_if_open(rt, pop);
        }
        OsServiceEvent::EnergySaverChanged(es) => {
            *rt.last_energy_saver
                .write()
                .unwrap_or_else(|e| e.into_inner()) = es;
            push_control_center_update_if_open(rt, pop);
        }
        OsServiceEvent::HotspotChanged(hs) => {
            *rt.last_hotspot
                .write()
                .unwrap_or_else(|e| e.into_inner()) = hs;
        }
        OsServiceEvent::NotificationsChanged(notifs) => {
            handle_notifications_changed(notifs, rt, pop);
        }
        OsServiceEvent::UwpAppsDiscovered(apps) => {
            rt.set_discovered_uwp_apps(apps);
            crate::apps_launcher::prewarm_discovered_uwp_launcher_icons(rt);
        }
    }
}

fn handle_audio_changed(
    evt: AudioVolumeEvent,
    rt: &Arc<ShellRuntime>,
    hud: &Arc<Mutex<VolumeHudController>>,
    pop: &Arc<Mutex<PopoverController>>,
) {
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
    let changed = prev_audio.0 != Some(evt.volume_percent) || prev_audio.1 != evt.muted;
    if prev_audio.0.is_some() && changed && !rt.is_control_center_open() {
        enqueue_volume_hud_show(rt, hud, evt.volume_percent, evt.muted);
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
        push_control_center_update_if_open(rt, pop);
        if let Some(ctrl_arc) = crate::widgets::resolve_widgets_controller(rt) {
            let sample = crate::widgets::telemetry_bridge::sample_os_telemetry_background(rt, None);
            if let Ok(mut ctrl) = ctrl_arc.try_lock() {
                ctrl.apply_telemetry_sample(sample, false);
            }
        }
    }
}

fn handle_power_changed(
    pwr: PowerStatusSnapshot,
    rt: &Arc<ShellRuntime>,
    pop: &Arc<Mutex<PopoverController>>,
) {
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
    if rt.is_battery_popover_open() {
        crate::popovers::kickoff_battery_popover_refresh(rt, pop);
    }
}

fn handle_network_changed(
    net: NetworkStatusSnapshot,
    rt: &Arc<ShellRuntime>,
    pop: &Arc<Mutex<PopoverController>>,
) {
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
        legacy.signal_percent = net.signal_quality.unwrap_or_else(|| {
            net.signal_bars
                .map(|b| b.saturating_mul(33).min(100))
                .unwrap_or(0)
        });
    }
    rt.sync_menubar_network_icon();
    push_control_center_update_if_open(rt, pop);
}

fn handle_wifi_acm_notification(
    acm: WifiAcmEvent,
    rt: &Arc<ShellRuntime>,
    pop: &Arc<Mutex<PopoverController>>,
) {
    match acm {
        WifiAcmEvent::ConnectionSucceeded { .. } => {
            *rt.cc_wifi_connecting_ssid
                .write()
                .unwrap_or_else(|e| e.into_inner()) = None;
            *rt.cc_wifi_status_error
                .write()
                .unwrap_or_else(|e| e.into_inner()) = None;
            push_control_center_update_if_open(rt, pop);
        }
        WifiAcmEvent::ConnectionFailed {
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
            let err_msg = rt
                .locale()
                .format_wifi_join_error(&profile_name, &message, deleted_new_profile);
            *rt.cc_wifi_status_error
                .write()
                .unwrap_or_else(|e| e.into_inner()) = Some(err_msg);
            push_control_center_update_if_open(rt, pop);
        }
        _ => {}
    }
}

fn handle_media_changed(
    media: MediaPlaybackSnapshot,
    rt: &Arc<ShellRuntime>,
    pop: &Arc<Mutex<PopoverController>>,
) {
    let artwork = if media.active {
        media.thumbnail_rgba.clone()
    } else {
        None
    };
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
    crate::popovers::sync_popover_media_artwork_from_runtime(rt);
    push_control_center_update_if_open(rt, pop);
    if let Some(ctrl_arc) = crate::widgets::resolve_widgets_controller(rt) {
        let sample = crate::widgets::telemetry_bridge::sample_os_telemetry_background(rt, None);
        if let Ok(mut ctrl) = ctrl_arc.lock() {
            ctrl.broadcast_media_artwork(artwork);
            ctrl.apply_telemetry_sample(sample, false);
        }
    }
}

fn handle_notifications_changed(
    mut notifs: SystemNotificationsSnapshot,
    rt: &Arc<ShellRuntime>,
    pop: &Arc<Mutex<PopoverController>>,
) {
    filter_dismissed_notifications(&mut notifs.items);
    let badge_items = notifs.items.clone();
    {
        let mut guard = rt
            .last_notifications
            .write()
            .unwrap_or_else(|e| e.into_inner());
        *guard = notifs;
    }
    rt.sync_dock_badges_from_notifications(&badge_items);
    push_notification_center_update_if_open(rt, pop);
}

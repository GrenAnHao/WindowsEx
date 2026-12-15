//! Control Center, Network Menu, and About This PC state builders, locale propagation,
//! volume slider drag finalization, and async OS probe kickoffs.

use std::collections::HashSet;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use shell_compositor::MenuSurfaceSubclass;
use shell_ui::{
    AboutPcState, AudioOutputDeviceItem, BluetoothDeviceViewItem, ControlCenterNetworkKind,
    ControlCenterState, EthernetAdapterViewItem, NetworkMenuState, NetworkMenuTab, RgbaImage,
    UiLocale, WifiNetworkViewItem,
};
use shell_win32::{MenuSessionEvent, PopoverReleaseHit};

use crate::os_services::{
    BluetoothDeviceEntry, NetworkLinkState, WifiNetworkEntry, WifiSecurity,
    format_link_speed_compact,
};
use crate::spotlight::SpotlightController;
use crate::state::ShellRuntime;

use super::controller::PopoverController;

/// Applies `locale` across `ShellRuntime` (`settings.json` persistence, `MenuBar`, `Dock`,
/// `SpotlightIndexer`), `SpotlightController`, and any currently open `PopoverWindow`.
pub fn apply_locale_everywhere(
    locale: UiLocale,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
    spotlight: &Arc<Mutex<SpotlightController>>,
) {
    runtime.set_locale(locale);

    if let Some(wc) = crate::widgets::resolve_widgets_controller(runtime)
        && let Ok(mut ctrl) = wc.lock()
    {
        ctrl.refresh_locale(locale, runtime);
    }

    SpotlightController::refresh_locale_arc(spotlight, locale, runtime);

    if let Ok(mut pop) = popovers.lock() {
        pop.refresh_open_for_locale(locale, runtime, popovers);
    }
    runtime.sync_settings_window_state();
}

/// Maps `window_x_dip` across a cached Control Center slider rect `(x, y, w, h)` into `[0.0, 1.0]`
/// matching [`shell_ui::PopoverState::volume_scalar_from_window_x_dip`].
pub fn volume_scalar_from_slider_rect_x_dip(
    rect: (f32, f32, f32, f32),
    window_x_dip: f32,
) -> f32 {
    let (rx, _ry, rw, _rh) = rect;
    let thumb_size = 20.0_f32;
    let thumb_inset = 2.0_f32;
    let min_center = rx + thumb_inset + thumb_size * 0.5;
    let span = (rw - thumb_size - thumb_inset * 2.0).max(1.0);
    ((window_x_dip - min_center) / span).clamp(0.0, 1.0)
}

pub(super) fn finish_volume_slider_drag(
    runtime: &Arc<ShellRuntime>,
    popovers: Option<&Arc<Mutex<PopoverController>>>,
    subclass: Option<&Arc<Mutex<MenuSurfaceSubclass>>>,
) {
    if let Some(subclass) = subclass
        && let Ok(sub) = subclass.lock()
    {
        sub.end_drag_capture();
    }
    runtime.popover_handle.update(|st, _| {
        st.set_active_slider_drag(false);
    });
    let _ = runtime.handle_menu_session(MenuSessionEvent::ReleasePointer {
        on_menubar_trigger: None,
        in_menubar: false,
        popover_hit: Some(PopoverReleaseHit::DisabledOrStaticArea),
    });
    if let Some(popovers) = popovers
        && let Ok(pop) = popovers.lock()
    {
        pop.sync_dismiss_guard_paused(runtime);
    }
}


struct EthernetControlSection {
    adapters: Vec<EthernetAdapterViewItem>,
    connected: bool,
    admin_enabled: bool,
    speed_label: Option<String>,
    tun_proxy_active: bool,
    tun_proxy_name: Option<String>,
    wired_permission_hint: Option<String>,
}

fn build_ethernet_section(runtime: &ShellRuntime) -> EthernetControlSection {
    let eth = runtime
        .last_ethernet_status
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let adapters: Vec<EthernetAdapterViewItem> = eth
        .adapters
        .iter()
        .map(|a| EthernetAdapterViewItem {
            interface_index: a.interface_index,
            name: a.display_name.clone(),
            friendly_name: a.friendly_name.clone(),
            connected: a.connected,
            admin_enabled: a.admin_enabled,
            link_speed_bps: a.link_speed_bps,
            speed_compact: a.format_compact_speed().unwrap_or_default(),
            speed_detail: a.format_detail_speed().unwrap_or_default(),
            ipv4_address: a.ipv4_address.clone(),
            gateway_ipv4: a.default_gateway.clone(),
            dns_servers: a.dns_servers.clone(),
            dhcp_enabled: a.dhcp_enabled,
        })
        .collect();
    let admin_enabled = if eth.adapters.is_empty() {
        true
    } else {
        eth.any_admin_enabled
    };
    let wired_permission_hint = runtime
        .cc_wired_permission_hint
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    EthernetControlSection {
        adapters,
        connected: eth.any_connected,
        admin_enabled,
        speed_label: eth.primary_speed_bps.and_then(format_link_speed_compact),
        tun_proxy_active: eth.tun_proxy_active,
        tun_proxy_name: eth.tun_proxy_name,
        wired_permission_hint,
    }
}

struct WifiControlSection {
    adapter_present: bool,
    connected: bool,
    radio_on: bool,
    ssid: Option<String>,
    signal_bars: Option<u8>,
    networks: Vec<WifiNetworkViewItem>,
    scanning: bool,
    connecting_ssid: Option<String>,
    status_error: Option<String>,
    network_kind: ControlCenterNetworkKind,
}

fn map_wifi_network_item(n: WifiNetworkEntry) -> WifiNetworkViewItem {
    let signal_bars = match n.signal_quality {
        0..=35 => 1,
        36..=70 => 2,
        _ => 3,
    };
    let (security_tag, cipher_tag) = match n.security {
        Some(WifiSecurity::Wpa3) => ("WPA3", "AES"),
        Some(WifiSecurity::Wpa2 { tkip }) => ("WPA2", if tkip { "TKIP" } else { "AES" }),
        Some(WifiSecurity::Wpa { tkip }) => ("WPA", if tkip { "TKIP" } else { "AES" }),
        Some(WifiSecurity::Open) | Some(WifiSecurity::Owe) => ("Open", "None"),
        Some(WifiSecurity::Wep { .. }) => ("WEP", "WEP"),
        None if n.enterprise.is_some() => ("Enterprise", "AES"),
        None => ("WPA2", "AES"),
    };
    WifiNetworkViewItem {
        ssid: n.ssid,
        signal_quality: n.signal_quality,
        signal_bars,
        secured: n.secured,
        security_tag: security_tag.to_string(),
        cipher_tag: cipher_tag.to_string(),
        phy_generation: n.phy_generation,
        connected: n.connected,
        has_profile: n.profile_name.is_some(),
        interface_guid_u128: n.adapter_guid_u128,
    }
}

fn build_wifi_section(runtime: &ShellRuntime, ethernet_connected: bool) -> WifiControlSection {
    let wifi_legacy = runtime
        .last_wifi_status
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let net = runtime
        .last_network_status
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let wifi_nets_raw = runtime
        .last_wifi_networks
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();

    // Strictly decoupled Wireless (WLAN) state — NEVER polluted by Ethernet!
    let adapter_present = net.has_wifi_adapter || !wifi_nets_raw.is_empty();
    let connected = adapter_present && (net.wifi_connected || wifi_legacy.connected);
    let radio_on = adapter_present
        && (runtime.last_wifi_radio_on.load(Ordering::Acquire) || net.wifi_radio_on || connected);
    let ssid = if connected {
        net.ssid
            .filter(|s| !s.is_empty())
            .or_else(|| (!wifi_legacy.ssid.is_empty()).then_some(wifi_legacy.ssid))
    } else {
        None
    };
    let networks = wifi_nets_raw.into_iter().map(map_wifi_network_item).collect();
    let scanning = runtime.cc_wifi_scanning.load(Ordering::Acquire);
    let connecting_ssid = runtime
        .cc_wifi_connecting_ssid
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let status_error = runtime
        .cc_wifi_status_error
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let network_kind = if connected {
        match net.link_state {
            NetworkLinkState::NoInternet(_) => ControlCenterNetworkKind::WifiNoInternet,
            _ => ControlCenterNetworkKind::Wifi,
        }
    } else if ethernet_connected {
        ControlCenterNetworkKind::Ethernet
    } else {
        ControlCenterNetworkKind::Offline
    };
    WifiControlSection {
        adapter_present,
        connected,
        radio_on,
        ssid,
        signal_bars: if connected { net.signal_bars } else { None },
        networks,
        scanning,
        connecting_ssid,
        status_error,
        network_kind,
    }
}

fn is_likely_bt_audio(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("airpods")
        || lower.contains("buds")
        || lower.contains("headphone")
        || lower.contains("headset")
        || lower.contains("earbud")
        || lower.contains("speaker")
        || lower.contains("audio")
        || lower.contains("wh-")
        || lower.contains("wf-")
        || lower.contains("bose")
        || lower.contains("beats")
        || lower.contains("jbl")
        || lower.contains("marshall")
        || name.contains("耳机")
        || name.contains("音箱")
        || name.contains("耳機")
        || name.contains("喇叭")
}

fn map_bt_device_item(
    d: BluetoothDeviceEntry,
    is_paired: bool,
    is_connected: bool,
    connecting_ids: &HashSet<String>,
) -> BluetoothDeviceViewItem {
    let is_connecting = connecting_ids.contains(&d.id);
    let is_audio = is_likely_bt_audio(&d.name);
    BluetoothDeviceViewItem {
        id: d.id,
        container_id: d.container_id,
        name: d.name,
        is_paired,
        is_connected,
        is_audio,
        is_connecting,
        battery_percent: None,
    }
}

struct BluetoothControlSection {
    available: bool,
    enabled: bool,
    paired_devices: Vec<BluetoothDeviceViewItem>,
    nearby_devices: Vec<BluetoothDeviceViewItem>,
    scanning_nearby: bool,
    status_hint: Option<String>,
}

fn build_bluetooth_section(runtime: &ShellRuntime) -> BluetoothControlSection {
    let bt = runtime
        .last_bluetooth_status
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let bt_devices_snap = runtime
        .last_bluetooth_devices
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let bt_nearby_raw = runtime
        .last_bluetooth_nearby
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let bt_connecting_ids = runtime
        .cc_bt_connecting_ids
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();

    let paired_devices = bt_devices_snap
        .paired
        .into_iter()
        .map(|d| {
            let connected = d.connected;
            map_bt_device_item(d, true, connected, &bt_connecting_ids)
        })
        .collect();
    let nearby_devices = bt_nearby_raw
        .into_iter()
        .map(|d| map_bt_device_item(d, false, false, &bt_connecting_ids))
        .collect();
    let scanning_nearby = runtime.cc_bt_scanning_nearby.load(Ordering::Acquire);
    let status_hint = runtime
        .cc_bt_status_hint
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    BluetoothControlSection {
        available: bt.available,
        enabled: bt.available && bt.enabled,
        paired_devices,
        nearby_devices,
        scanning_nearby,
        status_hint,
    }
}

struct MediaPlaybackSection {
    title: Option<String>,
    artist: Option<String>,
    artwork: Option<RgbaImage>,
    is_playing: bool,
    can_prev: bool,
    can_next: bool,
}

fn build_media_playback_section(runtime: &ShellRuntime) -> MediaPlaybackSection {
    let media_legacy = runtime
        .last_media_status
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let media_live = runtime
        .last_media_playback
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    if media_live.active {
        let artwork = media_live
            .thumbnail_rgba
            .and_then(|(w, h, rgba)| RgbaImage::new(w, h, rgba));
        MediaPlaybackSection {
            title: (!media_live.title.is_empty()).then_some(media_live.title),
            artist: (!media_live.artist.is_empty()).then_some(media_live.artist),
            artwork,
            is_playing: media_live.is_playing,
            can_prev: media_live.can_prev,
            can_next: media_live.can_next,
        }
    } else if media_legacy.has_session {
        MediaPlaybackSection {
            title: (!media_legacy.title.is_empty()).then_some(media_legacy.title),
            artist: (!media_legacy.artist.is_empty()).then_some(media_legacy.artist),
            artwork: None,
            is_playing: media_legacy.is_playing,
            can_prev: media_legacy.can_prev,
            can_next: media_legacy.can_next,
        }
    } else {
        MediaPlaybackSection {
            title: None,
            artist: None,
            artwork: None,
            is_playing: false,
            can_prev: false,
            can_next: false,
        }
    }
}

/// Synchronizes `MEDIA_ARTWORK_PHOTO_KEY` inside `runtime.popover_handle` from
/// `runtime.last_media_playback` so Notification Center and Widget Gallery show live cover art.
pub fn sync_popover_media_artwork_from_runtime(runtime: &ShellRuntime) {
    let artwork = {
        let guard = runtime
            .last_media_playback
            .read()
            .unwrap_or_else(|e| e.into_inner());
        guard.active.then(|| guard.thumbnail_rgba.clone()).flatten()
    };
    runtime.popover_handle.update(move |st, tx| {
        if let Some((w, h, rgba)) = artwork {
            st.set_photo_rgba(
                shell_widget_ir::MEDIA_ARTWORK_PHOTO_KEY.to_string(),
                w,
                h,
                rgba,
            );
        } else {
            st.remove_photo_rgba(shell_widget_ir::MEDIA_ARTWORK_PHOTO_KEY);
        }
        if st.is_open {
            tx.wake_after(std::time::Duration::ZERO);
        }
    });
}

/// Generates a deterministic 128×128 straight-alpha RGBA8 album cover for offline `--snap` scenes.
pub fn sample_media_artwork_for_snap() -> RgbaImage {
    const SIDE: u32 = 128;
    let mut rgba = vec![0u8; (SIDE * SIDE * 4) as usize];
    let cx = 64.0_f32;
    let cy = 54.0_f32;
    for y in 0..SIDE {
        let v = y as f32 / (SIDE - 1) as f32;
        for x in 0..SIDE {
            let u = x as f32 / (SIDE - 1) as f32;
            let mut r = 24.0 + v * 92.0 + (1.0 - u) * 28.0;
            let mut g = 28.0 + (1.0 - v) * 32.0 + u * 26.0;
            let mut b = 88.0 + (1.0 - v) * 110.0 + v * 36.0;

            let dx = x as f32 - cx;
            let dy = y as f32 - cy;
            let dist = dx.hypot(dy);
            if dist <= 34.0 {
                let glow = (1.0 - dist / 34.0).powf(0.45);
                let ring = if (23.0..=26.0).contains(&dist) { 0.80 } else { 1.0 };
                r = (252.0 * ring) * glow + r * (1.0 - glow);
                g = (206.0 * ring - dy * 0.4).clamp(0.0, 255.0) * glow + g * (1.0 - glow);
                b = (128.0 * ring) * glow + b * (1.0 - glow);
            }
            if v > 0.72 {
                let wave = 0.74 + 0.04 * (u * std::f32::consts::TAU * 1.5).sin();
                if v > wave {
                    r *= 0.24;
                    g *= 0.22;
                    b *= 0.34;
                }
            }
            let idx = ((y * SIDE + x) * 4) as usize;
            rgba[idx] = r.clamp(0.0, 255.0) as u8;
            rgba[idx + 1] = g.clamp(0.0, 255.0) as u8;
            rgba[idx + 2] = b.clamp(0.0, 255.0) as u8;
            rgba[idx + 3] = 255;
        }
    }
    RgbaImage {
        width: SIDE,
        height: SIDE,
        rgba,
    }
}

/// Builds the live [`ControlCenterState`] from shared runtime snapshots.
pub fn build_control_center_state(runtime: &ShellRuntime) -> ControlCenterState {
    let sys = runtime
        .last_system_status
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let audio_output_devices: Vec<AudioOutputDeviceItem> = runtime
        .last_audio_outputs
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|d| AudioOutputDeviceItem {
            id: d.id.clone(),
            name: d.name.clone(),
            is_default: d.is_default,
        })
        .collect();
    let sound_outputs_expanded = runtime.cc_sound_outputs_expanded.load(Ordering::Acquire);
    let night_light_enabled = *runtime
        .last_night_light
        .read()
        .unwrap_or_else(|e| e.into_inner());
    let energy_saver_enabled = *runtime
        .last_energy_saver
        .read()
        .unwrap_or_else(|e| e.into_inner());
    let brightness_raw = runtime.last_brightness.load(Ordering::Acquire);

    let ethernet = build_ethernet_section(runtime);
    let wifi = build_wifi_section(runtime, ethernet.connected);
    let bt = build_bluetooth_section(runtime);
    let media = build_media_playback_section(runtime);

    ControlCenterState {
        volume_percent: sys.volume_percent.unwrap_or(0),
        is_muted: sys.is_muted,
        audio_output_devices,
        sound_outputs_expanded,
        ethernet_adapters: ethernet.adapters,
        ethernet_connected: ethernet.connected,
        ethernet_admin_enabled: ethernet.admin_enabled,
        ethernet_speed_label: ethernet.speed_label,
        ethernet_tun_proxy_active: ethernet.tun_proxy_active,
        ethernet_tun_proxy_name: ethernet.tun_proxy_name,
        wired_permission_hint: ethernet.wired_permission_hint,
        wifi_adapter_present: wifi.adapter_present,
        wifi_connected: wifi.connected,
        wifi_ssid: wifi.ssid,
        wifi_radio_on: wifi.radio_on,
        wifi_signal_bars: wifi.signal_bars,
        wifi_networks: wifi.networks,
        wifi_scanning: wifi.scanning,
        wifi_connecting_ssid: wifi.connecting_ssid,
        wifi_status_error: wifi.status_error,
        network_is_ethernet: ethernet.connected && !wifi.connected,
        network_kind: wifi.network_kind,
        bluetooth_available: bt.available,
        bluetooth_enabled: bt.enabled,
        // Never leak the local radio name ("蓝牙") into subtitle; real connected devices come from
        // `bluetooth_paired_devices`!
        bluetooth_name: None,
        bluetooth_paired_devices: bt.paired_devices,
        bluetooth_nearby_devices: bt.nearby_devices,
        bluetooth_scanning_nearby: bt.scanning_nearby,
        bluetooth_status_hint: bt.status_hint,
        brightness_percent: (brightness_raw <= 100).then_some(brightness_raw),
        night_light_enabled,
        energy_saver_enabled,
        media_title: media.title,
        media_artist: media.artist,
        media_artwork: media.artwork,
        media_is_playing: media.is_playing,
        media_can_prev: media.can_prev,
        media_can_next: media.can_next,
        cpu_percent: sys
            .cpu_usage_percent
            .map(|c| c.clamp(0.0, 100.0).round() as u8)
            .unwrap_or(0),
        memory_percent: sys.memory_load_percent.min(100) as u8,
        dock_auto_hide: runtime.dock_auto_hide_enabled.load(Ordering::Acquire),
        desktop_icons_visible: runtime.desktop_icons_visible.load(Ordering::Acquire),
        reduce_motion: runtime.effective_reduce_motion(),
        do_not_disturb: runtime.is_do_not_disturb(),
        window_animation_style: crate::state::win32_to_ui_anim_style(
            runtime.window_animation_style(),
        ),
        glass_effect_style: crate::state::win32_to_ui_glass_style(runtime.glass_effect_style()),
        glass_blur_strength: runtime.glass_blur_strength(),
        glass_refraction_strength: runtime.glass_refraction_strength(),
        dock_magnify_enabled: runtime.dock_magnify_percent() > 100,
        locale: runtime.locale(),
        stage_manager: runtime.stage_manager_handle().map(|sm| sm.current_config()),
    }
}

/// Builds the initial standalone MenuBar Network Switcher state (`[ Wireless | Wired ]`),
/// selecting `Wired` automatically when Ethernet is connected and Wi-Fi is not, otherwise `Wifi`.
pub fn build_network_menu_state(runtime: &ShellRuntime) -> NetworkMenuState {
    let cc = build_control_center_state(runtime);
    let active_tab = if cc.ethernet_connected && !cc.wifi_connected {
        NetworkMenuTab::Wired
    } else {
        NetworkMenuTab::Wifi
    };
    NetworkMenuState { active_tab, cc }
}


/// Builds the localized About This PC summary card payload using cached Win32/Registry/DXGI
/// telemetry (pre-warmed off the UI thread).
pub fn build_about_pc_state(locale: UiLocale, runtime: &ShellRuntime) -> AboutPcState {
    let info = runtime.cached_about_pc_info();
    let ram_summary = info.ram_summary();
    AboutPcState {
        os_name: info.os_name,
        os_build: locale.format_os_build(&info.os_build),
        cpu_name: locale.format_cpu_with_cores(&info.cpu_name, info.logical_cores),
        ram_summary,
        gpu_name: info.gpu_name,
        locale,
    }
}


/// Triggers non-blocking background probes on the OS MTA thread pool whenever Control Center
/// opens on `target_hmon`: audio output endpoints, Night Light + Energy Saver status, and
/// monitor-targeted display brightness (`\\.\LCD` -> WMI -> `dxva2.dll` DDC/CI).
pub(super) fn kickoff_control_center_async_probes(
    target_hmon: isize,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    if runtime.is_headless {
        return;
    }
    if let Some(hub) = runtime.os_services_hub() {
        hub.refresh_audio_outputs_async();
        hub.refresh_night_light_and_power_mode_async();
        hub.refresh_bluetooth_devices_async();
    }
    let rt_br = Arc::clone(runtime);
    let pop_br = Arc::clone(popovers);
    crate::os_services::display_brightness::probe_display_brightness_async(
        target_hmon,
        move |snap| {
            // Only apply if Control Center is still targeting this monitor (or not superseded).
            let current_hmon = rt_br.control_center_active_hmonitor();
            if current_hmon != 0 && target_hmon != 0 && current_hmon != target_hmon {
                return;
            }
            let encoded = snap.map(|s| s.percent.min(100)).unwrap_or(u8::MAX);
            let prev = rt_br.last_brightness.swap(encoded, Ordering::AcqRel);
            if prev != encoded && rt_br.is_control_center_open() {
                let rt_ui = Arc::clone(&rt_br);
                let pop_ui = Arc::clone(&pop_br);
                rt_br.popover_handle.update(move |state, _| {
                    if let Ok(mut ctrl) = pop_ui.try_lock() {
                        ctrl.refresh_open_control_center_in_place_with_state(
                            Some(state),
                            &rt_ui,
                            &pop_ui,
                        );
                    } else {
                        let next_cc = build_control_center_state(&rt_ui);
                        state.update_control_center(next_cc);
                    }
                });
            }
        },
    );
}


/// Triggers non-blocking background Ethernet + WLAN scan refreshes on MTA whenever the standalone
/// MenuBar Network Switcher opens or switches into view.
pub(super) fn kickoff_network_menu_async_refresh(runtime: &Arc<ShellRuntime>) {
    if runtime.is_headless {
        return;
    }
    let Some(hub) = runtime.os_services_hub() else {
        return;
    };
    hub.refresh_ethernet_async();
    let wifi_scan_ready = {
        let net = runtime
            .last_network_status
            .read()
            .unwrap_or_else(|e| e.into_inner());
        net.has_wifi_adapter
            && (net.wifi_radio_on
                || net.wifi_connected
                || runtime.last_wifi_radio_on.load(Ordering::Acquire))
    };
    if wifi_scan_ready {
        runtime.cc_wifi_scanning.store(true, Ordering::Release);
        let next_cc = build_control_center_state(runtime);
        runtime.popover_handle.update(move |state, _| {
            state.update_network_menu(next_cc);
        });
        hub.open_wifi_sheet_scan_async();
    }
}


use super::content::RgbaImage;
use crate::appearance::{GlassEffectStyle, WindowAnimationStyle};
use crate::i18n::UiLocale;

/// macOS 27 Control Center resting horizontal stadium capsule thumb width (`28.0 DIP`, Track 2 `T2-P1-05`).
pub const CC_SLIDER_THUMB_REST_W_DIP: f32 = 28.0;
/// macOS 27 Control Center resting horizontal stadium capsule thumb height (`18.0 DIP`, Track 2 `T2-P1-05`).
pub const CC_SLIDER_THUMB_REST_H_DIP: f32 = 18.0;
/// macOS 27 Control Center active press/drag `MagnifyLens` capsule width (`36.0 DIP`, Track 2 `T2-P1-05`).
pub const CC_SLIDER_LENS_W_DIP: f32 = 36.0;
/// macOS 27 Control Center active press/drag `MagnifyLens` capsule height (`26.0 DIP`, Track 2 `T2-P1-05`).
pub const CC_SLIDER_LENS_H_DIP: f32 = 26.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ControlCenterSliderKind {
    Volume,
    Brightness,
}

/// Maximum number of active playback devices displayed inline in the expanded Sound card.
pub const CC_SOUND_OUTPUT_MAX_VISIBLE: usize = 5;
/// Row height (DIPs) of each audio output device item inside the expanded Sound card.
pub const CC_SOUND_OUTPUT_ROW_HEIGHT_DIP: f32 = 28.0;

/// Four-state network connectivity classification mirrored from Win11 24H2-safe Native Wifi +
/// `GetNetworkConnectivityHint`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ControlCenterNetworkKind {
    Wifi,
    WifiNoInternet,
    Ethernet,
    #[default]
    Offline,
}

/// Active independent iOS-style morphing floating sheet inside Control Center.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ControlCenterSheetKind {
    Wired,
    Wifi,
    Bluetooth,
    Sound,
    StageManager,
    VisualEffects,
}

/// Control Center view model for Stage Manager settings (`crate::stage_manager::StageManagerConfig`).
pub type StageManagerCcState = crate::stage_manager::StageManagerConfig;

/// Interactive hotzone inside an iOS-style Control Center connectivity/audio row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ControlCenterHitZone {
    /// Left `32×32 DIP` circular power toggle button (click toggles switch only).
    CircleToggleZone,
    /// Outer capsule area (title/subtitle/trailing space — click or pull-down opens floating sheet).
    OuterExpandZone,
}

/// Pure-Rust view model for a physical/USB wired Ethernet adapter (zero `windows*` dependencies).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EthernetAdapterViewItem {
    pub interface_index: u32,
    pub name: String,
    pub friendly_name: String,
    pub connected: bool,
    pub admin_enabled: bool,
    pub link_speed_bps: u64,
    pub speed_compact: String,
    pub speed_detail: String,
    pub ipv4_address: Option<String>,
    pub gateway_ipv4: Option<String>,
    pub dns_servers: Vec<String>,
    pub dhcp_enabled: bool,
}

/// Pure-Rust view model for a scanned Wi-Fi network (zero `windows*` dependencies).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WifiNetworkViewItem {
    pub ssid: String,
    pub signal_quality: u8,
    pub signal_bars: u8,
    pub secured: bool,
    pub security_tag: String,
    pub cipher_tag: String,
    pub phy_generation: String,
    pub connected: bool,
    pub has_profile: bool,
    pub interface_guid_u128: u128,
}

/// Pure-Rust view model for a paired or nearby Bluetooth device (zero `windows*` dependencies).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BluetoothDeviceViewItem {
    pub id: String,
    pub container_id: Option<String>,
    pub name: String,
    pub is_paired: bool,
    pub is_connected: bool,
    pub is_audio: bool,
    pub is_connecting: bool,
    pub battery_percent: Option<u8>,
}

/// Pure-Rust active audio playback output device entry rendered inside the Control Center Sound
/// secondary switcher (zero `windows::*` types).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioOutputDeviceItem {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

/// Live state for the `320 DIP` macOS / iOS Bento Control Center popover.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControlCenterState {
    pub volume_percent: u8,
    pub is_muted: bool,
    pub audio_output_devices: Vec<AudioOutputDeviceItem>,
    pub sound_outputs_expanded: bool,
    // Independent Wired (Ethernet) state
    pub ethernet_adapters: Vec<EthernetAdapterViewItem>,
    pub ethernet_connected: bool,
    pub ethernet_admin_enabled: bool,
    pub ethernet_speed_label: Option<String>,
    pub ethernet_tun_proxy_active: bool,
    pub ethernet_tun_proxy_name: Option<String>,
    pub wired_permission_hint: Option<String>,
    // Independent Wireless (WLAN) state
    pub wifi_adapter_present: bool,
    pub wifi_connected: bool,
    pub wifi_ssid: Option<String>,
    pub wifi_radio_on: bool,
    pub wifi_signal_bars: Option<u8>,
    pub wifi_networks: Vec<WifiNetworkViewItem>,
    pub wifi_scanning: bool,
    pub wifi_connecting_ssid: Option<String>,
    pub wifi_status_error: Option<String>,
    // Legacy compatibility mirrors (synced from Ethernet/Wi-Fi)
    pub network_is_ethernet: bool,
    pub network_kind: ControlCenterNetworkKind,
    // Independent Bluetooth state
    pub bluetooth_available: bool,
    pub bluetooth_enabled: bool,
    pub bluetooth_name: Option<String>,
    pub bluetooth_paired_devices: Vec<BluetoothDeviceViewItem>,
    pub bluetooth_nearby_devices: Vec<BluetoothDeviceViewItem>,
    pub bluetooth_scanning_nearby: bool,
    pub bluetooth_status_hint: Option<String>,
    // Display, Power, Media & Shell Toggles
    pub brightness_percent: Option<u8>,
    pub night_light_enabled: Option<bool>,
    pub energy_saver_enabled: Option<bool>,
    pub stage_manager: Option<StageManagerCcState>,
    pub media_title: Option<String>,
    pub media_artist: Option<String>,
    pub media_artwork: Option<RgbaImage>,
    pub media_is_playing: bool,
    pub media_can_prev: bool,
    pub media_can_next: bool,
    pub cpu_percent: u8,
    pub memory_percent: u8,
    pub dock_auto_hide: bool,
    pub desktop_icons_visible: bool,
    pub reduce_motion: bool,
    pub do_not_disturb: bool,
    pub window_animation_style: WindowAnimationStyle,
    pub glass_effect_style: GlassEffectStyle,
    pub glass_blur_strength: u32,
    pub glass_refraction_strength: u32,
    pub dock_magnify_enabled: bool,
    pub locale: UiLocale,
}

impl Default for ControlCenterState {
    fn default() -> Self {
        Self {
            volume_percent: 0,
            is_muted: false,
            audio_output_devices: Vec::new(),
            sound_outputs_expanded: false,
            ethernet_adapters: Vec::new(),
            ethernet_connected: false,
            ethernet_admin_enabled: true,
            ethernet_speed_label: None,
            ethernet_tun_proxy_active: false,
            ethernet_tun_proxy_name: None,
            wired_permission_hint: None,
            wifi_adapter_present: true,
            wifi_connected: false,
            wifi_ssid: None,
            wifi_radio_on: false,
            wifi_signal_bars: None,
            wifi_networks: Vec::new(),
            wifi_scanning: false,
            wifi_connecting_ssid: None,
            wifi_status_error: None,
            network_is_ethernet: false,
            network_kind: ControlCenterNetworkKind::Offline,
            bluetooth_available: false,
            bluetooth_enabled: false,
            bluetooth_name: None,
            bluetooth_paired_devices: Vec::new(),
            bluetooth_nearby_devices: Vec::new(),
            bluetooth_scanning_nearby: false,
            bluetooth_status_hint: None,
            brightness_percent: None,
            night_light_enabled: None,
            energy_saver_enabled: None,
            stage_manager: None,
            media_title: None,
            media_artist: None,
            media_artwork: None,
            media_is_playing: false,
            media_can_prev: false,
            media_can_next: false,
            cpu_percent: 0,
            memory_percent: 0,
            dock_auto_hide: false,
            desktop_icons_visible: true,
            reduce_motion: false,
            do_not_disturb: false,
            window_animation_style: WindowAnimationStyle::Genie,
            glass_effect_style: GlassEffectStyle::LiquidGlass,
            glass_blur_strength: 100,
            glass_refraction_strength: 100,
            dock_magnify_enabled: true,
            locale: UiLocale::default(),
        }
    }
}

/// Formats the independent Wired Ethernet row subtitle (`已连接 · 2.5 Gbps` / `已连接 · 1 Gbps` /
/// `已连接` / `未插网线` / `已禁用`).
pub fn format_wired_subtitle(cc: &ControlCenterState) -> String {
    let strings = cc.locale.strings();
    let any_connected =
        cc.ethernet_connected || cc.ethernet_adapters.iter().any(|adapter| adapter.connected);
    if any_connected {
        let speed = cc
            .ethernet_speed_label
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                cc.ethernet_adapters
                    .iter()
                    .find(|a| a.connected)
                    .map(|a| a.speed_compact.as_str())
                    .filter(|s| !s.trim().is_empty())
            });
        return match speed {
            Some(sp) => cc.locale.format_wired_connected_speed(sp),
            None => strings.cc_connected.to_string(),
        };
    }
    let all_disabled = !cc.ethernet_admin_enabled
        || (!cc.ethernet_adapters.is_empty()
            && cc.ethernet_adapters.iter().all(|a| !a.admin_enabled));
    if all_disabled {
        strings.cc_disabled.to_string()
    } else {
        strings.cc_unplugged.to_string()
    }
}

/// Formats the independent Wireless (WLAN) row subtitle (`<SSID>` / `未连接` / `已关闭` / `无无线网卡`).
pub fn format_wifi_subtitle(cc: &ControlCenterState) -> String {
    let strings = cc.locale.strings();
    if !cc.wifi_adapter_present {
        return strings.cc_no_wifi_adapter.to_string();
    }
    if cc.wifi_connected {
        return cc
            .wifi_ssid
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(strings.cc_connected)
            .to_string();
    }
    if cc.wifi_radio_on {
        strings.cc_disconnected.to_string()
    } else {
        strings.cc_bluetooth_off.to_string()
    }
}

/// Formats the independent Bluetooth row subtitle:
/// - 1 connected device -> device name
/// - N > 1 connected devices -> `已连接 N 台`
/// - On with 0 connected devices -> strictly `已开启` (NEVER repeats `"蓝牙"` / `"Bluetooth"`!)
/// - Off -> `已关闭`; unavailable -> `不可用`.
pub fn format_bluetooth_subtitle(cc: &ControlCenterState) -> String {
    let strings = cc.locale.strings();
    if !cc.bluetooth_available {
        return strings.cc_bluetooth_unavailable.to_string();
    }
    if !cc.bluetooth_enabled {
        return strings.cc_bluetooth_off.to_string();
    }
    let connected_names: Vec<&str> = cc
        .bluetooth_paired_devices
        .iter()
        .filter(|d| d.is_connected && !d.name.trim().is_empty())
        .map(|d| d.name.as_str())
        .collect();
    match connected_names.len() {
        1 => connected_names[0].to_string(),
        n if n > 1 => cc.locale.format_bt_connected_count(n),
        _ => {
            if let Some(raw) = cc.bluetooth_name.as_deref().map(str::trim)
                && !raw.is_empty()
                && raw != "蓝牙"
                && raw != "藍牙"
                && !raw.eq_ignore_ascii_case("bluetooth")
                && !raw.to_ascii_lowercase().contains("generic bluetooth")
            {
                raw.to_string()
            } else {
                strings.cc_bluetooth_on.to_string()
            }
        }
    }
}

/// Computes the extra vertical height (DIPs) required inside `cc-sound-card` when the secondary
/// audio output device switcher is expanded (`0.0` when collapsed).
#[inline]
pub fn control_center_sound_outputs_extra_height_dip(cc: &ControlCenterState) -> f32 {
    if !cc.sound_outputs_expanded {
        return 0.0;
    }
    let rows = cc
        .audio_output_devices
        .len()
        .clamp(1, CC_SOUND_OUTPUT_MAX_VISIBLE);
    // Card gap (7) + separator (7) + header (16) + rows * 28 + (rows + 1) * 2
    30.0 + (rows as f32) * CC_SOUND_OUTPUT_ROW_HEIGHT_DIP + ((rows + 1) as f32) * 2.0
}

/// Active network section displayed inside the standalone MenuBar Network Switcher popover.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum NetworkMenuTab {
    #[default]
    Wifi,
    Wired,
}

/// Live state rendered inside the standalone MenuBar Network Switcher popover
/// (`306 × 418 DIP` Liquid Glass card anchored beneath the MenuBar network status icon).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct NetworkMenuState {
    pub active_tab: NetworkMenuTab,
    pub cc: ControlCenterState,
}

#[derive(Clone, Debug)]
pub(crate) struct CcRowGestureState {
    pub target: ControlCenterSheetKind,
    pub start_zone: ControlCenterHitZone,
    pub moved_max: f32,
    pub promoted_to_pull: bool,
    pub triggered_sheet: bool,
}

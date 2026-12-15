//! Pure-Rust snapshot & event DTOs for the OS services layer (zero `windows::*` types).

use std::path::PathBuf;

use super::audio_endpoint::AudioOutputDevice;
use super::bluetooth::{BluetoothDeviceEntry, BluetoothDevicesSnapshot};
use super::ethernet::EthernetStatusSnapshot;
use super::hotspot::HotspotStatusSnapshot;
use super::notifications::SystemNotificationsSnapshot;
use super::wifi::{NetworkLinkState, WifiAcmEvent, WifiNetworkEntry};

/// Master output volume and mute notification emitted by CoreAudio.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AudioVolumeEvent {
    pub volume_percent: u8,
    pub muted: bool,
    pub device_changed: bool,
}

/// Battery, charging, AC/DC, and Energy Saver status snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PowerStatusSnapshot {
    pub has_battery: bool,
    pub battery_percent: Option<u8>,
    /// `true` only while electrons are actually flowing (`BatteryStatus::Charging` or
    /// `BatteryFlag & BATTERY_FLAG_CHARGING`). A battery parked at 100 % on AC reports `Idle`.
    pub is_charging: bool,
    pub on_ac_power: bool,
    /// macOS-style "on power": plugged into AC **or** actively charging. This is what the MenuBar
    /// battery glyph keys its green fill + lightning bolt on, so a laptop that is plugged in and
    /// full (WinRT `BatteryStatus::Idle`, `BatteryFlag == 0`) still shows the charging mark.
    pub power_plugged_or_charging: bool,
    pub energy_saver: bool,
}

impl Default for PowerStatusSnapshot {
    fn default() -> Self {
        Self {
            has_battery: false,
            battery_percent: None,
            is_charging: false,
            on_ac_power: true,
            power_plugged_or_charging: true,
            energy_saver: false,
        }
    }
}

/// Active internet/network adapter connectivity snapshot (Win11 24H2 location-safe).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NetworkStatusSnapshot {
    pub connected: bool,
    /// Strictly `true` iff a physical WLAN interface is connected (never polluted by Ethernet).
    pub wifi_connected: bool,
    pub is_wifi: bool,
    pub is_ethernet: bool,
    pub has_wifi_adapter: bool,
    pub wifi_radio_on: bool,
    pub signal_bars: Option<u8>,
    pub signal_quality: Option<u8>,
    pub link_state: NetworkLinkState,
    pub ssid: Option<String>,
    pub profile_name: Option<String>,
}

/// Bluetooth adapter hardware availability and radio power state.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BluetoothStatusSnapshot {
    pub available: bool,
    pub enabled: bool,
    pub radio_name: Option<String>,
}

/// Active Global System Media Transport Controls (GSMTC) playback snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MediaPlaybackSnapshot {
    pub active: bool,
    pub is_playing: bool,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub app_id: String,
    pub can_prev: bool,
    pub can_next: bool,
    pub can_toggle: bool,
    /// Optional decoded premultiplied RGBA8 album art (`width`, `height`, `pixels`).
    pub thumbnail_rgba: Option<(u32, u32, Vec<u8>)>,
    /// Soda Music-inspired 180-degree `(bg_top, bg_bottom)` sRGB gradient extracted from cover art.
    pub cover_bg_top: Option<[u8; 3]>,
    pub cover_bg_bottom: Option<[u8; 3]>,
    /// Playback position relative to `StartTime` in milliseconds (`0` when unavailable).
    pub timeline_position_ms: u64,
    /// Total track duration (`EndTime - StartTime`) in milliseconds (`0` when unavailable).
    pub timeline_duration_ms: u64,
    /// Unix epoch timestamp (ms) when `timeline_position_ms` was last read from GSMTC.
    pub timeline_updated_unix_ms: i64,
}

/// Windows Personalization theme and transparency preference snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PersonalizeSnapshot {
    pub enable_transparency: bool,
    pub apps_use_light_theme: bool,
    pub system_uses_light_theme: bool,
}

impl Default for PersonalizeSnapshot {
    fn default() -> Self {
        Self {
            enable_transparency: true,
            apps_use_light_theme: false,
            system_uses_light_theme: false,
        }
    }
}

/// Aggregated pure-Rust snapshot across all real-time OS status services.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SystemStatusSnapshot {
    pub audio: AudioVolumeEvent,
    pub audio_outputs: Vec<AudioOutputDevice>,
    pub power: PowerStatusSnapshot,
    pub network: NetworkStatusSnapshot,
    pub ethernet: EthernetStatusSnapshot,
    pub wifi_networks: Vec<WifiNetworkEntry>,
    pub bluetooth: BluetoothStatusSnapshot,
    pub bluetooth_devices: BluetoothDevicesSnapshot,
    pub bluetooth_nearby: Vec<BluetoothDeviceEntry>,
    pub media: MediaPlaybackSnapshot,
    pub personalize: PersonalizeSnapshot,
    pub night_light: Option<bool>,
    pub energy_saver: Option<bool>,
    pub hotspot: HotspotStatusSnapshot,
    pub notifications: SystemNotificationsSnapshot,
}

/// Discovered packaged UWP/MSIX application entry ready for catalog merging and activation.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AppLaunchEntry {
    /// Canonical Application User Model ID (`PackageFamilyName!AppId`).
    pub aumid: String,
    /// Localized display name from `AppDisplayInfo::DisplayName()`.
    pub display_name: String,
    /// Localized description from `AppDisplayInfo::Description()`.
    pub description: String,
    /// Owning package family name (e.g. `Microsoft.WindowsTerminal_8wekyb3d8bbwe`).
    pub package_family_name: String,
    /// On-disk installation directory (`Package::InstalledPath()`), if available.
    pub install_dir: Option<PathBuf>,
    /// Shell parsing launch path (`shell:AppsFolder\<AUMID>`) compatible with `PinStore`.
    pub shell_launch_path: PathBuf,
    /// Optional pre-decoded squircle RGBA8 icon (`width`, `height`, `pixels`).
    pub logo_rgba: Option<(u32, u32, Vec<u8>)>,
}

/// Unified event stream pushed by [`super::OsServicesHub`] whenever OS state changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OsServiceEvent {
    AudioChanged(AudioVolumeEvent),
    AudioOutputsChanged(Vec<AudioOutputDevice>),
    PowerChanged(PowerStatusSnapshot),
    NetworkChanged(NetworkStatusSnapshot),
    EthernetChanged(EthernetStatusSnapshot),
    WifiNetworksChanged(Vec<WifiNetworkEntry>),
    WifiAcmNotification(WifiAcmEvent),
    BluetoothChanged(BluetoothStatusSnapshot),
    BluetoothDevicesChanged(BluetoothDevicesSnapshot),
    BluetoothNearbyChanged(Vec<BluetoothDeviceEntry>),
    MediaChanged(MediaPlaybackSnapshot),
    PersonalizeChanged(PersonalizeSnapshot),
    NightLightChanged(Option<bool>),
    EnergySaverChanged(Option<bool>),
    HotspotChanged(HotspotStatusSnapshot),
    NotificationsChanged(SystemNotificationsSnapshot),
    UwpAppsDiscovered(Vec<AppLaunchEntry>),
}

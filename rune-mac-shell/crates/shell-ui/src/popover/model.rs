use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use rune::{Drag, Live, Phase, Pixels, TextEdit, Tx, WheelEvent};

use crate::i18n::UiLocale;
use crate::motion::{
    AnalyticSpring1D, PANEL_POP_INITIAL_SCALE, POPOVER_DISMISS_CONTENT_LEAD_RATIO,
    set_live_with_motion,
};
use crate::motion_config::MotionConfig;
use crate::state::load_straight_rgba;
use crate::tokens::{
    CC_GESTURE_CLICK_SLOP_DIP, CC_PULL_DOWN_OPEN_THRESHOLD_DIP,
    POPOVER_CORNER_RADIUS_DIP, POPOVER_MENU_CORNER_RADIUS_DIP, POPOVER_TOOLTIP_CORNER_RADIUS_DIP,
    VOLUME_HUD_CORNER_RADIUS_DIP, WINDOW_FAN_CORNER_RADIUS_DIP, WINDOW_FAN_MAX_CARDS,
};

use super::hit_test::{hit_test_menu_with_submenu_at, hit_test_window_fan_card_at};
use super::layout::{
    compute_menu_submenu_layout_dip, compute_popover_size_dip, default_cc_sheet_origin_rect,
};
use super::notification::{NotificationCenterState, group_notification_items};
use super::window_fan::{
    WINDOW_FAN_SELECT_PREFIX, WindowFanCard, WindowFanCardHit, WindowFanSelectCallback,
};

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

/// Single entry inside a [`PopoverContent::Menu`] dropdown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PopoverMenuItem {
    Action {
        id: String,
        label: String,
        shortcut: Option<String>,
        checked: bool,
        destructive: bool,
        enabled: bool,
        alt_id: Option<String>,
        alt_label: Option<String>,
        alt_destructive: Option<bool>,
    },
    Submenu {
        id: String,
        label: String,
        items: Vec<PopoverMenuItem>,
        enabled: bool,
    },
    Header(String),
    Separator,
}

impl PopoverMenuItem {
    /// Creates an enabled standard menu action item.
    pub fn action(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self::Action {
            id: id.into(),
            label: label.into(),
            shortcut: None,
            checked: false,
            destructive: false,
            enabled: true,
            alt_id: None,
            alt_label: None,
            alt_destructive: None,
        }
    }

    /// Creates an enabled cascading submenu trigger row owning child `items`.
    pub fn submenu(
        id: impl Into<String>,
        label: impl Into<String>,
        items: Vec<PopoverMenuItem>,
    ) -> Self {
        Self::Submenu {
            id: id.into(),
            label: label.into(),
            items,
            enabled: true,
        }
    }

    /// Sets the right-aligned muted keyboard shortcut hint on an [`Action`](Self::Action).
    pub fn shortcut(mut self, shortcut: impl Into<String>) -> Self {
        if let Self::Action {
            shortcut: ref mut s,
            ..
        } = self
        {
            *s = Some(shortcut.into());
        }
        self
    }

    /// Sets the checkmark state on an [`Action`](Self::Action).
    pub fn checked(mut self, checked: bool) -> Self {
        if let Self::Action {
            checked: ref mut c, ..
        } = self
        {
            *c = checked;
        }
        self
    }

    /// Marks an [`Action`](Self::Action) as destructive (tinted `#FF5F57`).
    pub fn destructive(mut self, destructive: bool) -> Self {
        if let Self::Action {
            destructive: ref mut d,
            ..
        } = self
        {
            *d = destructive;
        }
        self
    }

    /// Sets whether an [`Action`](Self::Action) or [`Submenu`](Self::Submenu) item is enabled.
    pub fn enabled(mut self, enabled: bool) -> Self {
        match &mut self {
            Self::Action { enabled: e, .. } | Self::Submenu { enabled: e, .. } => *e = enabled,
            Self::Header(_) | Self::Separator => {}
        }
        self
    }

    /// Configures an `Option/Alt` alternate `(id, label)` for live modifier switching.
    pub fn alt(mut self, alt_id: impl Into<String>, alt_label: impl Into<String>) -> Self {
        if let Self::Action {
            alt_id: ref mut aid,
            alt_label: ref mut alabel,
            ..
        } = self
        {
            *aid = Some(alt_id.into());
            *alabel = Some(alt_label.into());
        }
        self
    }

    /// Overrides whether the `Option/Alt` alternate variant is rendered in destructive red.
    pub fn alt_destructive(mut self, destructive: bool) -> Self {
        if let Self::Action {
            alt_destructive: ref mut ad,
            ..
        } = self
        {
            *ad = Some(destructive);
        }
        self
    }

    /// Resolves the active action/submenu ID for `option_alt_held`.
    pub fn effective_id(&self, option_alt_held: bool) -> Option<&str> {
        match self {
            Self::Action { id, alt_id, .. } => Some(if option_alt_held {
                alt_id.as_deref().unwrap_or(id.as_str())
            } else {
                id.as_str()
            }),
            Self::Submenu { id, .. } => Some(id.as_str()),
            Self::Header(_) | Self::Separator => None,
        }
    }

    /// Resolves the active display label for `option_alt_held`.
    pub fn effective_label(&self, option_alt_held: bool) -> Option<&str> {
        match self {
            Self::Action {
                label, alt_label, ..
            } => Some(if option_alt_held {
                alt_label.as_deref().unwrap_or(label.as_str())
            } else {
                label.as_str()
            }),
            Self::Submenu { label, .. } => Some(label.as_str()),
            Self::Header(_) | Self::Separator => None,
        }
    }

    /// Resolves whether the item is destructive for `option_alt_held`.
    pub fn effective_destructive(&self, option_alt_held: bool) -> bool {
        match self {
            Self::Action {
                destructive,
                alt_destructive,
                ..
            } => {
                if option_alt_held {
                    alt_destructive.unwrap_or(*destructive)
                } else {
                    *destructive
                }
            }
            Self::Submenu { .. } | Self::Header(_) | Self::Separator => false,
        }
    }
}

/// Preferred horizontal expansion direction for cascading submenus inside [`PopoverContent::Menu`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum MenuSubmenuSide {
    #[default]
    Right,
    Left,
}

/// Card-local DIP layout geometry for a dropdown menu and its optional open cascading submenu.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MenuSubmenuLayoutDip {
    pub parent_rect: [f32; 4],
    pub submenu_rect: Option<[f32; 4]>,
    pub bridge_rect: Option<[f32; 4]>,
    pub total_size: (f32, f32),
    pub trigger_row_y: f32,
    pub side: MenuSubmenuSide,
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
}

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
    pub media_title: Option<String>,
    pub media_artist: Option<String>,
    pub media_is_playing: bool,
    pub media_can_prev: bool,
    pub media_can_next: bool,
    pub cpu_percent: u8,
    pub memory_percent: u8,
    pub dock_auto_hide: bool,
    pub desktop_icons_visible: bool,
    pub reduce_motion: bool,
    pub do_not_disturb: bool,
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
            media_title: None,
            media_artist: None,
            media_is_playing: false,
            media_can_prev: false,
            media_can_next: false,
            cpu_percent: 0,
            memory_percent: 0,
            dock_auto_hide: false,
            desktop_icons_visible: true,
            reduce_motion: false,
            do_not_disturb: false,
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

/// Hardware & OS summary rendered inside the About This PC popover card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AboutPcState {
    pub os_name: String,
    pub os_build: String,
    pub cpu_name: String,
    pub ram_summary: String,
    pub gpu_name: String,
    pub locale: UiLocale,
}

impl Default for AboutPcState {
    fn default() -> Self {
        Self {
            os_name: "Windows 11 Pro".to_string(),
            os_build: "Build 26100".to_string(),
            cpu_name: "Unknown Processor".to_string(),
            ram_summary: "32 GB".to_string(),
            gpu_name: "DirectX 12 GPU".to_string(),
            locale: UiLocale::default(),
        }
    }
}

/// Canonical action ID prefix emitted when a file or folder inside [`PopoverContent::DownloadsStack`] is clicked.
pub const DOWNLOADS_STACK_OPEN_ITEM_PREFIX: &str = "downloads_stack:open:";
/// Canonical action ID prefix emitted when the "Open in Explorer" footer inside [`PopoverContent::DownloadsStack`] is clicked.
pub const DOWNLOADS_STACK_OPEN_FOLDER_PREFIX: &str = "downloads_stack:open_folder:";

/// Parsed action emitted by clicking a row or footer in [`PopoverContent::DownloadsStack`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DownloadsStackAction {
    OpenItem(String),
    OpenFolder(String),
}

/// Parses a canonical Downloads Stack popover action ID into a typed [`DownloadsStackAction`].
pub fn parse_downloads_stack_action(action_id: &str) -> Option<DownloadsStackAction> {
    if let Some(path) = action_id.strip_prefix(DOWNLOADS_STACK_OPEN_ITEM_PREFIX) {
        Some(DownloadsStackAction::OpenItem(path.to_string()))
    } else {
        action_id
            .strip_prefix(DOWNLOADS_STACK_OPEN_FOLDER_PREFIX)
            .map(|path| DownloadsStackAction::OpenFolder(path.to_string()))
    }
}

/// Single recent file or folder row rendered inside [`PopoverContent::DownloadsStack`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DownloadsStackItem {
    pub name: String,
    pub full_path: String,
    pub is_dir: bool,
    pub relative_time: String,
}

impl DownloadsStackItem {
    /// Creates a new [`DownloadsStackItem`].
    pub fn new(
        name: impl Into<String>,
        full_path: impl Into<String>,
        is_dir: bool,
        relative_time: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            full_path: full_path.into(),
            is_dir,
            relative_time: relative_time.into(),
        }
    }
}

/// Self-contained straight-alpha sRGB RGBA8 bitmap image (used for Window Fan downscaled
/// thumbnails and fallback application icons without introducing extra crate dependencies).
#[derive(Clone, PartialEq, Eq)]
pub struct RgbaImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl fmt::Debug for RgbaImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RgbaImage")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("bytes", &self.rgba.len())
            .finish()
    }
}

impl RgbaImage {
    /// Creates a validated straight-alpha RGBA8 image (`width > 0`, `height > 0`,
    /// `rgba.len() == width * height * 4`).
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Option<Self> {
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(4));
        if width == 0 || height == 0 || expected != Some(rgba.len()) {
            return None;
        }
        Some(Self {
            width,
            height,
            rgba,
        })
    }

    /// Returns `true` when dimensions are positive and `rgba.len() == width * height * 4`.
    #[inline]
    pub fn is_valid(&self) -> bool {
        let expected = (self.width as usize)
            .checked_mul(self.height as usize)
            .and_then(|px| px.checked_mul(4));
        self.width > 0 && self.height > 0 && expected == Some(self.rgba.len())
    }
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

/// Payload variants rendered inside the shared frosted-glass [`popover_view`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub enum PopoverContent {
    Menu {
        title: Option<String>,
        items: Vec<PopoverMenuItem>,
    },
    ControlCenter(ControlCenterState),
    /// Standalone MenuBar Network Switcher popover (`[ Wireless | Wired ]` switcher, live Wi-Fi
    /// scanning/connect/password drawer, physical Ethernet details, and bottom settings footer).
    NetworkMenu(NetworkMenuState),
    /// MenuBar Clock Notification Center panel (toast list, DND toggle, single/all dismiss).
    NotificationCenter(NotificationCenterState),
    AboutPc(AboutPcState),
    /// Lightweight macOS-style floating tooltip bubble (e.g. MenuBar system tray hover tooltip).
    Tooltip(String),
    /// Tahoe top-right mini Volume HUD capsule rendered directly beneath Control Center anchor.
    VolumeHud {
        level: u8,
        muted: bool,
        locale: UiLocale,
    },
    /// Frosted-glass Downloads folder stack listing up to 15 recent files/folders plus Explorer handoff.
    DownloadsStack {
        folder_title: String,
        folder_path: String,
        items: Vec<DownloadsStackItem>,
        error_or_empty_hint: Option<String>,
        is_zh: bool,
    },
    /// Hover-dwell multi-window preview card flyout (`<= 8` horizontal cards) anchored above
    /// multi-window Dock icons without stealing foreground focus.
    WindowFan {
        app_id: String,
        app_name: String,
        windows: Vec<WindowFanCard>,
        is_zh: bool,
    },
}

impl Default for PopoverContent {
    fn default() -> Self {
        Self::Menu {
            title: None,
            items: Vec::new(),
        }
    }
}

/// Returns the corner radius (in DIPs) for `content`:
/// `20.0` for Control Center & About This PC, `16.0` for Window Fan, `12.0` for dropdown menus &
/// Downloads Stack (concentric `12/8`), `7.0` for tooltips, `14.0` for Tahoe mini Volume HUD.
#[inline]
pub fn popover_corner_radius_dip(content: &PopoverContent) -> f32 {
    match content {
        PopoverContent::Menu { .. } | PopoverContent::DownloadsStack { .. } => {
            POPOVER_MENU_CORNER_RADIUS_DIP
        }
        PopoverContent::Tooltip(_) => POPOVER_TOOLTIP_CORNER_RADIUS_DIP,
        PopoverContent::VolumeHud { .. } => VOLUME_HUD_CORNER_RADIUS_DIP,
        PopoverContent::WindowFan { .. } => WINDOW_FAN_CORNER_RADIUS_DIP,
        PopoverContent::ControlCenter(_)
        | PopoverContent::NetworkMenu(_)
        | PopoverContent::NotificationCenter(_)
        | PopoverContent::AboutPc(_) => POPOVER_CORNER_RADIUS_DIP,
    }
}

/// Callback receiving a string identifier (e.g., menu action id).
pub type PopoverMenuActionCallback = Arc<dyn Fn(&str) + Send + Sync>;
/// Callback receiving a `0..=100` volume percentage.
pub type PopoverVolumeCallback = Arc<dyn Fn(u8) + Send + Sync>;
/// Callback receiving the newly selected [`UiLocale`].
pub type PopoverLocaleCallback = Arc<dyn Fn(UiLocale) + Send + Sync>;
/// Callback receiving a `u32` notification identifier to dismiss.
pub type PopoverNotificationIdCallback = Arc<dyn Fn(u32) + Send + Sync>;
/// Zero-argument popover action callback.
pub type PopoverSimpleCallback = Arc<dyn Fn() + Send + Sync>;

/// Callback receiving `(interface_index, enable)` for Wired Ethernet adapter toggle.
pub type PopoverWiredToggleCallback = Arc<dyn Fn(u32, bool) + Send + Sync>;
/// Callback notifying `shell-app` whenever the active Control Center floating sheet changes.
pub type PopoverSheetChangedCallback =
    Arc<dyn Fn(Option<ControlCenterSheetKind>) + Send + Sync>;
/// Callback receiving `(ssid, interface_guid_u128)` to connect to a saved Wi-Fi profile.
pub type PopoverWifiConnectSavedCallback = Arc<dyn Fn(&str, u128) + Send + Sync>;
/// Callback receiving `(ssid, password_bytes, security_tag, cipher_tag, interface_guid_u128)`
/// to connect to a secured/open Wi-Fi network.
pub type PopoverWifiConnectPasswordCallback =
    Arc<dyn Fn(&str, &[u8], &str, &str, u128) + Send + Sync>;
/// Callback notifying `shell-app` whether the inline Wi-Fi password input needs keyboard focus.
pub type PopoverBoolCallback = Arc<dyn Fn(bool) + Send + Sync>;
/// Callback receiving `(device_id, container_id, currently_connected)` to connect/disconnect a
/// paired Bluetooth device.
pub type PopoverBtToggleDeviceCallback =
    Arc<dyn Fn(&str, Option<&str>, bool) + Send + Sync>;

/// Action callbacks emitted by [`popover_view`].
#[derive(Clone, Default)]
pub struct PopoverCallbacks {
    pub on_menu_action: Option<PopoverMenuActionCallback>,
    pub on_volume_change: Option<PopoverVolumeCallback>,
    pub on_brightness_change: Option<PopoverVolumeCallback>,
    pub on_toggle_mute: Option<PopoverSimpleCallback>,
    pub on_toggle_sound_outputs: Option<PopoverSimpleCallback>,
    pub on_select_audio_output: Option<PopoverMenuActionCallback>,
    pub on_media_prev: Option<PopoverSimpleCallback>,
    pub on_media_play_pause: Option<PopoverSimpleCallback>,
    pub on_media_next: Option<PopoverSimpleCallback>,
    pub on_toggle_autohide: Option<PopoverSimpleCallback>,
    pub on_toggle_desktop_icons: Option<PopoverSimpleCallback>,
    pub on_toggle_reduce_motion: Option<PopoverSimpleCallback>,
    pub on_toggle_do_not_disturb: Option<PopoverSimpleCallback>,
    pub on_toggle_night_light: Option<PopoverSimpleCallback>,
    pub on_toggle_energy_saver: Option<PopoverSimpleCallback>,
    pub on_toggle_wired: Option<PopoverWiredToggleCallback>,
    pub on_copy_ip: Option<PopoverMenuActionCallback>,
    pub on_toggle_wifi: Option<PopoverSimpleCallback>,
    pub on_toggle_bluetooth: Option<PopoverSimpleCallback>,
    /// Legacy unused field retained for struct-literal compatibility; primary grid NEVER invokes it.
    pub on_open_bluetooth: Option<PopoverSimpleCallback>,
    /// Legacy unused field retained for struct-literal compatibility; primary grid NEVER invokes it.
    pub on_open_network: Option<PopoverSimpleCallback>,
    pub on_cc_sheet_changed: Option<PopoverSheetChangedCallback>,
    pub on_wifi_connect_saved: Option<PopoverWifiConnectSavedCallback>,
    pub on_wifi_connect_password: Option<PopoverWifiConnectPasswordCallback>,
    pub on_wifi_disconnect: Option<PopoverSimpleCallback>,
    pub on_wifi_password_focus_changed: Option<PopoverBoolCallback>,
    pub on_bt_toggle_device: Option<PopoverBtToggleDeviceCallback>,
    pub on_bt_pair_device: Option<PopoverMenuActionCallback>,
    /// Floating-sheet bottom footer ONLY (`ms-settings:network-ethernet`).
    pub on_open_ethernet_settings: Option<PopoverSimpleCallback>,
    /// Floating-sheet bottom footer ONLY (`ms-settings:network-wifi`).
    pub on_open_wifi_settings: Option<PopoverSimpleCallback>,
    /// Floating-sheet bottom footer ONLY (`ms-settings:bluetooth`).
    pub on_open_bluetooth_settings: Option<PopoverSimpleCallback>,
    /// Floating-sheet bottom footer ONLY (`ms-settings:sound`).
    pub on_open_sound_settings: Option<PopoverSimpleCallback>,
    pub on_activate_notification: Option<PopoverNotificationIdCallback>,
    pub on_dismiss_notification: Option<PopoverNotificationIdCallback>,
    pub on_dismiss_notification_group: Option<PopoverMenuActionCallback>,
    pub on_toggle_notification_group: Option<PopoverMenuActionCallback>,
    pub on_clear_all_notifications: Option<PopoverSimpleCallback>,
    pub on_open_notification_settings: Option<PopoverSimpleCallback>,
    pub on_set_locale: Option<PopoverLocaleCallback>,
    pub on_dismiss: Option<PopoverSimpleCallback>,
}

/// Hit-test result for a dropdown / context menu item in DIPs.
#[derive(Clone, Debug, PartialEq)]
pub struct MenuItemHit {
    pub index: usize,
    pub id: String,
    pub enabled: bool,
    pub destructive: bool,
    pub rect_dip: [f32; 4],
    pub is_submenu: bool,
    pub submenu_parent_index: Option<usize>,
}

/// Callback invoked whenever a cascading [`PopoverMenuItem::Submenu`] expands (`Some(idx)`) or
/// collapses (`None`) inside [`PopoverContent::Menu`].
pub type PopoverSubmenuChangedCallback = Arc<dyn Fn(Option<usize>) + Send + Sync>;

/// Active visual phase of a clicked menu item's macOS confirmation flash
/// (`45ms off -> 45ms on -> 100ms fadeout`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuConfirmFlashPhase {
    Off,
    On,
    FadeOut,
}

#[derive(Clone, Debug)]
pub(crate) struct MenuConfirmFlash {
    pub action_id: String,
    /// Anchored lazily on the first `advance_confirm_flash(now_secs)` tick so clicking after
    /// an idle 0-FPS pause never skips the confirmation blink due to a stale `clock_now`.
    pub started_at: Option<f64>,
    pub phase: MenuConfirmFlashPhase,
}

#[derive(Clone, Debug)]
pub(crate) struct CcRowGestureState {
    pub target: ControlCenterSheetKind,
    pub start_zone: ControlCenterHitZone,
    pub moved_max: f32,
    pub promoted_to_pull: bool,
    pub triggered_sheet: bool,
}

/// Complete state owned by the shared `PopoverWindow` Rune surface.
pub struct PopoverState {
    pub content: PopoverContent,
    pub is_open: bool,
    pub dark: bool,
    pub locale: UiLocale,
    pub reduce_motion: bool,
    pub reduce_transparency: bool,
    pub option_alt_held: bool,
    pub motion_config: MotionConfig,
    pub hovered_menu_index: Option<usize>,
    pub open_submenu_index: Option<usize>,
    pub hovered_submenu_item_index: Option<usize>,
    pub submenu_side: MenuSubmenuSide,
    pub shadow_margin_dip: f32,
    pub active_slider_drag: bool,
    pub volume_slider_card_rect_dip: Option<(f32, f32, f32, f32)>,
    pub callbacks: PopoverCallbacks,
    /// Currently open iOS-style morphing floating sheet inside Control Center (`None` = Bento grid).
    pub active_floating_sheet: Option<ControlCenterSheetKind>,
    pub(crate) sheet_render_kind: Option<ControlCenterSheetKind>,
    pub(crate) sheet_origin_rect_dip: [f32; 4],
    pub(crate) sheet_anim: AnalyticSpring1D,
    pub(crate) sheet_last_step_now: f64,
    pub(crate) sheet_push_up_dy: f32,
    pub(crate) cc_row_rects_dip: HashMap<ControlCenterSheetKind, [f32; 4]>,
    pub(crate) cc_hovered_circle: Option<ControlCenterSheetKind>,
    pub(crate) cc_hovered_outer: Option<ControlCenterSheetKind>,
    pub(crate) cc_pressed_circle: Option<ControlCenterSheetKind>,
    pub(crate) cc_row_gesture: Option<CcRowGestureState>,
    pub(crate) cc_pull_preview: Option<(ControlCenterSheetKind, f32)>,
    pub(crate) cc_copied_ip_flash: Option<(String, f64)>,
    pub(crate) wifi_password_target_ssid: Option<String>,
    pub(crate) wifi_password_target_security: String,
    pub(crate) wifi_password_target_cipher: String,
    pub(crate) wifi_password_target_guid: u128,
    pub(crate) wifi_password_edit: TextEdit,
    pub(crate) wifi_password_revealed: bool,
    pub(crate) wifi_password_error: Option<String>,
    pub(crate) active_slider_target: Option<ControlCenterSliderKind>,
    pub(crate) open_generation: u64,
    pub(crate) hover_switch_instant: bool,
    pub(crate) confirm_flash: Option<MenuConfirmFlash>,
    pub(crate) clock_now: f64,
    pub(crate) enter_scale: Live<f32>,
    pub(crate) enter_opacity: Live<f32>,
    pub(crate) content_opacity: Live<f32>,
    pub(crate) on_downloads_stack_action: Option<PopoverMenuActionCallback>,
    pub(crate) on_window_fan_select: Option<WindowFanSelectCallback>,
    pub(crate) on_submenu_changed: Option<PopoverSubmenuChangedCallback>,
    pub(crate) window_fan_thumbs: HashMap<isize, Pixels>,
    pub(crate) window_fan_icons: HashMap<isize, Pixels>,
    pub(crate) notification_icons: HashMap<String, Pixels>,
}

impl Default for PopoverState {
    fn default() -> Self {
        Self::new(PopoverContent::default(), PopoverCallbacks::default())
    }
}

impl PopoverState {
    /// Creates a new `PopoverState` initially closed (settled at rest).
    pub fn new(content: PopoverContent, callbacks: PopoverCallbacks) -> Self {
        let locale = match &content {
            PopoverContent::ControlCenter(cc) => cc.locale,
            PopoverContent::NetworkMenu(net) => net.cc.locale,
            PopoverContent::NotificationCenter(nc) => nc.locale,
            PopoverContent::AboutPc(about) => about.locale,
            PopoverContent::VolumeHud { locale, .. } => *locale,
            PopoverContent::DownloadsStack { is_zh, .. }
            | PopoverContent::WindowFan { is_zh, .. } => {
                if *is_zh {
                    UiLocale::ZhCn
                } else {
                    UiLocale::EnUs
                }
            }
            PopoverContent::Menu { .. } | PopoverContent::Tooltip(_) => UiLocale::default(),
        };
        let mut pw_edit = TextEdit::default();
        pw_edit.set_single_line(true);
        pw_edit.set_secure(true);
        let mut st = Self {
            content,
            is_open: false,
            dark: true,
            locale,
            reduce_motion: false,
            reduce_transparency: false,
            option_alt_held: false,
            motion_config: MotionConfig::default(),
            hovered_menu_index: None,
            open_submenu_index: None,
            hovered_submenu_item_index: None,
            submenu_side: MenuSubmenuSide::Right,
            shadow_margin_dip: 0.0,
            active_slider_drag: false,
            volume_slider_card_rect_dip: None,
            callbacks,
            active_floating_sheet: None,
            sheet_render_kind: None,
            sheet_origin_rect_dip: [14.0, 14.0, 138.0, 54.0],
            sheet_anim: AnalyticSpring1D::with_tolerance(0.0, 0.005, 0.05),
            sheet_last_step_now: 0.0,
            sheet_push_up_dy: 0.0,
            cc_row_rects_dip: HashMap::new(),
            cc_hovered_circle: None,
            cc_hovered_outer: None,
            cc_pressed_circle: None,
            cc_row_gesture: None,
            cc_pull_preview: None,
            cc_copied_ip_flash: None,
            wifi_password_target_ssid: None,
            wifi_password_target_security: String::new(),
            wifi_password_target_cipher: String::new(),
            wifi_password_target_guid: 0,
            wifi_password_edit: pw_edit,
            wifi_password_revealed: false,
            wifi_password_error: None,
            active_slider_target: None,
            open_generation: 0,
            hover_switch_instant: false,
            confirm_flash: None,
            clock_now: 0.0,
            enter_scale: Live::new(1.0),
            enter_opacity: Live::new(1.0),
            content_opacity: Live::new(1.0),
            on_downloads_stack_action: None,
            on_window_fan_select: None,
            on_submenu_changed: None,
            window_fan_thumbs: HashMap::new(),
            window_fan_icons: HashMap::new(),
            notification_icons: HashMap::new(),
        };
        st.sync_window_fan_textures();
        st.sync_notification_icons();
        st
    }

    /// Registers an optional dedicated callback invoked when a file/folder or "Open in Explorer"
    /// inside [`PopoverContent::DownloadsStack`] is clicked (falls back to
    /// `callbacks.on_menu_action` when unset, preserving full [`PopoverCallbacks`] struct-literal
    /// compatibility).
    pub fn set_on_downloads_stack_action(&mut self, cb: Option<PopoverMenuActionCallback>) {
        self.on_downloads_stack_action = cb;
    }

    /// Registers an optional dedicated callback invoked with `(hwnd, is_minimized)` when a card
    /// inside [`PopoverContent::WindowFan`] is clicked (falls back to `callbacks.on_menu_action`
    /// with `"window_fan:select:<hwnd>:<0|1>"` when unset).
    pub fn set_on_window_fan_select(&mut self, cb: Option<WindowFanSelectCallback>) {
        self.on_window_fan_select = cb;
    }

    /// Registers an optional callback notified whenever a cascading menu submenu opens or closes.
    pub fn set_on_submenu_changed(&mut self, cb: Option<PopoverSubmenuChangedCallback>) {
        self.on_submenu_changed = cb;
    }

    /// Sets the preferred horizontal cascade side (`Right` / `Left`) for [`PopoverContent::Menu`]
    /// submenus so screens near the right monitor edge expand cleanly leftward.
    pub fn set_submenu_side(&mut self, side: MenuSubmenuSide) {
        self.submenu_side = side;
    }

    /// Returns the active parent + optional cascading submenu card layout geometry in card-local DIPs.
    pub fn active_menu_layout_dip(&self) -> Option<MenuSubmenuLayoutDip> {
        compute_menu_submenu_layout_dip(&self.content, self.open_submenu_index, self.submenu_side)
    }

    /// Expands the enabled [`PopoverMenuItem::Submenu`] at `index`, notifying `on_submenu_changed`
    /// only when the active submenu actually changes.
    pub fn open_submenu(&mut self, index: usize) {
        let valid = matches!(
            &self.content,
            PopoverContent::Menu { items, .. }
                if matches!(
                    items.get(index),
                    Some(PopoverMenuItem::Submenu { items: sub, enabled: true, .. }) if !sub.is_empty()
                )
        );
        if !valid {
            self.close_submenu();
            return;
        }
        if self.open_submenu_index != Some(index) {
            self.open_submenu_index = Some(index);
            self.hovered_submenu_item_index = None;
            if let Some(cb) = &self.on_submenu_changed {
                cb(Some(index));
            }
        }
    }

    /// Collapses any currently open cascading submenu, notifying `on_submenu_changed(None)`.
    pub fn close_submenu(&mut self) {
        if self.open_submenu_index.take().is_some() {
            self.hovered_submenu_item_index = None;
            if let Some(cb) = &self.on_submenu_changed {
                cb(None);
            }
        }
    }

    /// Deterministically snaps the menu settled open with submenu `index` expanded (for headless
    /// visual snapshot tests and deterministic UI specs).
    pub fn snap_submenu_open(&mut self, index: usize) {
        self.snap_open_settled();
        self.open_submenu(index);
    }

    pub(crate) fn emit_downloads_stack_action(&self, action_id: &str) {
        if let Some(cb) = &self.on_downloads_stack_action {
            cb(action_id);
        } else if let Some(cb) = &self.callbacks.on_menu_action {
            cb(action_id);
        }
        if let Some(cb) = &self.callbacks.on_dismiss {
            cb();
        }
    }

    pub(crate) fn emit_window_fan_select(&self, hwnd: isize, is_minimized: bool) {
        if let Some(cb) = &self.on_window_fan_select {
            cb(hwnd, is_minimized);
        } else if let Some(cb) = &self.callbacks.on_menu_action {
            let id = format!(
                "{WINDOW_FAN_SELECT_PREFIX}{hwnd}:{}",
                u8::from(is_minimized)
            );
            cb(&id);
        }
        if let Some(cb) = &self.callbacks.on_dismiss {
            cb();
        }
    }

    /// Hydrates or replaces a single Window Fan card's thumbnail texture in place (zero reopen
    /// animation or generation bump) when the background capture worker completes.
    /// Returns `true` if a matching card was found and updated.
    pub fn update_window_fan_thumbnail(&mut self, hwnd: isize, thumbnail: RgbaImage) -> bool {
        if !thumbnail.is_valid() {
            return false;
        }
        let PopoverContent::WindowFan {
            ref mut windows, ..
        } = self.content
        else {
            return false;
        };
        let Some(card) = windows.iter_mut().find(|c| c.hwnd == hwnd) else {
            return false;
        };
        let px = self.window_fan_thumbs.entry(hwnd).or_default();
        px.set(thumbnail.width, thumbnail.height, thumbnail.rgba.clone());
        card.thumbnail = Some(thumbnail);
        true
    }

    /// Replaces the card list of an already-open [`PopoverContent::WindowFan`] in place while
    /// preserving active textures and avoiding entrance re-animation.
    pub fn update_window_fan_cards(&mut self, next_windows: Vec<WindowFanCard>) -> bool {
        let PopoverContent::WindowFan {
            ref mut windows, ..
        } = self.content
        else {
            return false;
        };
        *windows = next_windows;
        self.sync_window_fan_textures();
        true
    }

    /// Hit-tests `(local_x_dip, local_y_dip)` in popover-window DIPs against any active
    /// [`PopoverContent::WindowFan`] cards after subtracting [`Self::shadow_margin_dip`].
    pub fn hit_test_window_fan_card_at(
        &self,
        local_x_dip: f32,
        local_y_dip: f32,
    ) -> Option<WindowFanCardHit> {
        let m = self.shadow_margin_dip.max(0.0);
        hit_test_window_fan_card_at(&self.content, local_x_dip - m, local_y_dip - m)
    }

    fn sync_window_fan_textures(&mut self) {
        let PopoverContent::WindowFan { ref windows, .. } = self.content else {
            self.window_fan_thumbs.clear();
            self.window_fan_icons.clear();
            return;
        };
        let visible = &windows[..windows.len().min(WINDOW_FAN_MAX_CARDS)];
        let live_hwnds: std::collections::HashSet<isize> = visible.iter().map(|c| c.hwnd).collect();
        self.window_fan_thumbs
            .retain(|hwnd, _| live_hwnds.contains(hwnd));
        self.window_fan_icons
            .retain(|hwnd, _| live_hwnds.contains(hwnd));

        for card in visible {
            if let Some(ref thumb) = card.thumbnail
                && thumb.is_valid()
            {
                let px = self.window_fan_thumbs.entry(card.hwnd).or_default();
                px.set(thumb.width, thumb.height, thumb.rgba.clone());
            } else {
                self.window_fan_thumbs.remove(&card.hwnd);
            }

            if let Some(ref icon_img) = card.app_icon
                && icon_img.is_valid()
            {
                let px = self.window_fan_icons.entry(card.hwnd).or_default();
                let _ = load_straight_rgba(
                    px,
                    icon_img.width,
                    icon_img.height,
                    icon_img.rgba.clone(),
                );
            } else {
                self.window_fan_icons.remove(&card.hwnd);
            }
        }
    }

    fn sync_notification_icons(&mut self) {
        let PopoverContent::NotificationCenter(ref nc) = self.content else {
            self.notification_icons.clear();
            return;
        };
        let mut live_keys: std::collections::HashSet<&str> = std::collections::HashSet::new();
        for item in &nc.items {
            if !item.icon_key.is_empty() && item.icon.as_ref().is_some_and(RgbaImage::is_valid) {
                live_keys.insert(item.icon_key.as_str());
            }
        }
        self.notification_icons
            .retain(|k, _| live_keys.contains(k.as_str()));

        for item in &nc.items {
            if item.icon_key.is_empty() {
                continue;
            }
            if let Some(ref img) = item.icon
                && img.is_valid()
                && !self.notification_icons.contains_key(&item.icon_key)
            {
                let px = Pixels::new();
                if load_straight_rgba(&px, img.width, img.height, img.rgba.clone()) {
                    self.notification_icons.insert(item.icon_key.clone(), px);
                }
            }
        }
    }

    /// Updates `reduce_motion` and snaps any spatial scale to `1.0` if active.
    pub fn set_reduce_motion(&mut self, reduce_motion: bool) {
        self.reduce_motion = reduce_motion;
        if reduce_motion {
            self.enter_scale.snap(1.0);
            self.content_opacity.snap(1.0);
        }
    }

    /// Updates `reduce_transparency` (Windows Transparency Effects Off / High Contrast).
    pub fn set_reduce_transparency(&mut self, reduce_transparency: bool) {
        self.reduce_transparency = reduce_transparency;
    }

    /// Updates live `Option/Alt` modifier state for alternate menu labels & destructive styling.
    pub fn set_option_alt_held(&mut self, held: bool) {
        self.option_alt_held = held;
    }

    /// Updates the 3-tier [`MotionConfig`] controlling confirmation flash pulses & fade timing.
    pub fn set_motion_config(&mut self, cfg: MotionConfig) {
        self.motion_config = cfg;
    }

    /// Opens the popover with `content` and arms the calibrated entrance transition
    /// (`SPRING_PANEL_POP` `0.96 -> 1.0` for Control Center / About PC, `TRANSITION_MENU_OPEN`
    /// `0.08s` for dropdown menus, or pure opacity fade without spatial scale when `reduce_motion` is true).
    pub fn open(&mut self, content: PopoverContent) {
        match &content {
            PopoverContent::ControlCenter(cc) => self.locale = cc.locale,
            PopoverContent::NetworkMenu(net) => self.locale = net.cc.locale,
            PopoverContent::NotificationCenter(nc) => self.locale = nc.locale,
            PopoverContent::AboutPc(about) => self.locale = about.locale,
            PopoverContent::VolumeHud { locale, .. } => self.locale = *locale,
            PopoverContent::DownloadsStack { is_zh, .. }
            | PopoverContent::WindowFan { is_zh, .. } => {
                self.locale = if *is_zh {
                    UiLocale::ZhCn
                } else {
                    UiLocale::EnUs
                };
            }
            PopoverContent::Menu { .. } | PopoverContent::Tooltip(_) => {}
        }
        self.hover_switch_instant = false;
        self.confirm_flash = None;
        self.hovered_menu_index = None;
        self.open_submenu_index = None;
        self.hovered_submenu_item_index = None;
        self.active_slider_drag = false;
        self.active_slider_target = None;
        self.volume_slider_card_rect_dip = None;
        self.reset_cc_sheet_state(false);
        self.content = content;
        self.sync_window_fan_textures();
        self.sync_notification_icons();
        self.is_open = true;
        self.open_generation = self.open_generation.wrapping_add(1);
        let init_scale = if self.reduce_motion {
            1.0
        } else {
            match self.content {
                PopoverContent::ControlCenter(_)
                | PopoverContent::NetworkMenu(_)
                | PopoverContent::NotificationCenter(_)
                | PopoverContent::AboutPc(_) => PANEL_POP_INITIAL_SCALE,
                PopoverContent::Menu { .. }
                | PopoverContent::Tooltip(_)
                | PopoverContent::VolumeHud { .. }
                | PopoverContent::DownloadsStack { .. }
                | PopoverContent::WindowFan { .. } => 1.0,
            }
        };
        self.enter_scale.snap(init_scale);
        self.enter_opacity.snap(0.0);
        self.content_opacity
            .snap(if self.reduce_motion { 1.0 } else { 0.0 });
    }

    /// Seamlessly replaces the popover's content in-place while already open (e.g. macOS MenuBar
    /// Hover-to-Switch or moving between tray tooltips) with `0.00s` instant cut.
    pub fn switch_content(&mut self, content: PopoverContent) {
        match &content {
            PopoverContent::ControlCenter(cc) => self.locale = cc.locale,
            PopoverContent::NetworkMenu(net) => self.locale = net.cc.locale,
            PopoverContent::NotificationCenter(nc) => self.locale = nc.locale,
            PopoverContent::AboutPc(about) => self.locale = about.locale,
            PopoverContent::VolumeHud { locale, .. } => self.locale = *locale,
            PopoverContent::DownloadsStack { is_zh, .. }
            | PopoverContent::WindowFan { is_zh, .. } => {
                self.locale = if *is_zh {
                    UiLocale::ZhCn
                } else {
                    UiLocale::EnUs
                };
            }
            PopoverContent::Menu { .. } | PopoverContent::Tooltip(_) => {}
        }
        self.hover_switch_instant = true;
        self.confirm_flash = None;
        self.hovered_menu_index = None;
        self.open_submenu_index = None;
        self.hovered_submenu_item_index = None;
        self.active_slider_drag = false;
        self.active_slider_target = None;
        if !matches!(content, PopoverContent::ControlCenter(_)) {
            self.volume_slider_card_rect_dip = None;
            self.reset_cc_sheet_state(true);
        }
        self.content = content;
        self.sync_window_fan_textures();
        self.sync_notification_icons();
        self.is_open = true;
        self.enter_scale.snap(1.0);
        self.enter_opacity.snap(1.0);
        self.content_opacity.snap(1.0);
    }

    /// Closes the popover and resets entrance/flash state.
    pub fn close(&mut self) {
        self.is_open = false;
        self.hover_switch_instant = false;
        self.confirm_flash = None;
        self.hovered_menu_index = None;
        self.open_submenu_index = None;
        self.hovered_submenu_item_index = None;
        self.active_slider_drag = false;
        self.active_slider_target = None;
        self.volume_slider_card_rect_dip = None;
        self.reset_cc_sheet_state(true);
        let target_scale = if self.reduce_motion {
            1.0
        } else {
            PANEL_POP_INITIAL_SCALE
        };
        set_live_with_motion(&self.enter_scale, target_scale, self.reduce_motion);
        self.enter_opacity.set(0.0);
        if self.reduce_motion {
            self.content_opacity.snap(1.0);
        } else {
            self.content_opacity.set(0.0);
        }
    }

    /// Hard-hides the popover in `0 ms` on the current frame (`is_open = false`,
    /// `enter_opacity = 0.0`, `content_opacity = 0.0`, `enter_scale = 1.0`) without triggering
    /// any `80/90 ms` close fade-out animation.
    pub fn hard_hide(&mut self) {
        self.is_open = false;
        self.hover_switch_instant = false;
        self.confirm_flash = None;
        self.hovered_menu_index = None;
        self.open_submenu_index = None;
        self.hovered_submenu_item_index = None;
        self.active_slider_drag = false;
        self.active_slider_target = None;
        self.volume_slider_card_rect_dip = None;
        self.reset_cc_sheet_state(true);
        self.enter_scale.snap(1.0);
        self.enter_opacity.snap(0.0);
        self.content_opacity.snap(0.0);
    }

    /// Read-only accessor returning the current `enter_opacity` scalar (`0.0..=1.0`).
    #[inline]
    pub fn enter_opacity_value(&self) -> f32 {
        self.enter_opacity.get()
    }

    /// Returns `true` when the popover is currently open displaying a [`PopoverContent::Tooltip`].
    #[inline]
    pub fn is_tooltip_visible(&self) -> bool {
        self.is_open && matches!(self.content, PopoverContent::Tooltip(_))
    }

    /// Snaps the entrance spring directly to its settled pose (`scale = 1.0`, `opacity = 1.0`).
    pub fn snap_open_settled(&mut self) {
        self.is_open = true;
        self.confirm_flash = None;
        self.hovered_menu_index = None;
        self.open_submenu_index = None;
        self.hovered_submenu_item_index = None;
        self.active_slider_drag = false;
        self.active_slider_target = None;
        self.enter_scale.snap(1.0);
        self.enter_opacity.snap(1.0);
        self.content_opacity.snap(1.0);
    }

    /// Hit-tests `(local_x_dip, local_y_dip)` in popover-window DIPs against the active menu items
    /// (including any open cascading submenu card) after subtracting [`Self::shadow_margin_dip`].
    pub fn hit_test_menu_item_at(&self, local_x_dip: f32, local_y_dip: f32) -> Option<MenuItemHit> {
        let m = self.shadow_margin_dip.max(0.0);
        hit_test_menu_with_submenu_at(
            &self.content,
            self.open_submenu_index,
            self.submenu_side,
            local_x_dip - m,
            local_y_dip - m,
            self.option_alt_held,
        )
    }

    /// Updates live pointer-drag hover state for Press-Drag-Release, automatically expanding/closing
    /// cascading submenus and highlighting ONLY enabled action or submenu items.
    pub fn set_drag_hover_point(&mut self, point_dip: Option<(f32, f32)>) -> Option<MenuItemHit> {
        let hit = point_dip.and_then(|(x, y)| self.hit_test_menu_item_at(x, y));
        match hit.as_ref() {
            Some(h) if h.submenu_parent_index.is_some() => {
                self.hovered_menu_index = None;
                self.hovered_submenu_item_index = h.enabled.then_some(h.index);
            }
            Some(h) => {
                self.hovered_submenu_item_index = None;
                self.hovered_menu_index = h.enabled.then_some(h.index);
                if h.enabled {
                    if h.is_submenu {
                        self.open_submenu(h.index);
                    } else {
                        self.close_submenu();
                    }
                }
            }
            None => {
                self.hovered_menu_index = None;
                self.hovered_submenu_item_index = None;
            }
        }
        hit
    }

    /// Begins the menu confirmation flash for a hit-tested enabled item (expanding a submenu row
    /// in-place and returning `false` so parent triggers never close the menu).
    pub fn execute_menu_hit_with_flash(&mut self, hit: &MenuItemHit) -> bool {
        if !hit.enabled {
            return false;
        }
        if hit.is_submenu {
            self.open_submenu(hit.index);
            return false;
        }
        self.begin_menu_confirm_flash(hit.id.clone());
        true
    }

    /// Starts the menu confirmation flash (`menu_confirm_flash_pulses` pulses + fadeout, or
    /// pure `<= 80ms` fade under Reduce Motion) for `action_id`.
    pub fn begin_menu_confirm_flash(&mut self, action_id: impl Into<String>) {
        self.hovered_menu_index = None;
        self.hovered_submenu_item_index = None;
        let initial_phase =
            if self.reduce_motion || self.motion_config.tunables.menu_confirm_flash_pulses == 0 {
                MenuConfirmFlashPhase::FadeOut
            } else {
                MenuConfirmFlashPhase::Off
            };
        self.confirm_flash = Some(MenuConfirmFlash {
            action_id: action_id.into(),
            started_at: None,
            phase: initial_phase,
        });
        self.enter_opacity.snap(1.0);
        self.content_opacity.snap(1.0);
    }

    /// Returns the active confirmation flash `(action_id, phase)` if currently running.
    pub fn active_confirm_flash(&self) -> Option<(&str, MenuConfirmFlashPhase)> {
        self.confirm_flash
            .as_ref()
            .map(|f| (f.action_id.as_str(), f.phase))
    }

    /// Immediately finishes any in-flight menu confirmation flash and dispatches its committed
    /// `on_menu_action` callback (preventing outside-click dismissal during the 190ms flash from
    /// silently dropping an already-clicked menu item). Returns `true` if a pending action ran.
    pub fn flush_confirm_flash_action(&mut self) -> bool {
        let Some(flash) = self.confirm_flash.take() else {
            return false;
        };
        self.enter_opacity.snap(0.0);
        self.content_opacity.snap(0.0);
        if let Some(cb) = &self.callbacks.on_menu_action {
            cb(&flash.action_id);
        }
        true
    }

    /// Advances an active menu confirmation flash to monotonic timestamp `now_secs`.
    /// Returns `true` if the flash is still in flight (caller should continue polling), or `false`
    /// once complete or idle.
    pub fn advance_confirm_flash(&mut self, now_secs: f64) -> bool {
        self.clock_now = now_secs;
        let Some(ref mut flash) = self.confirm_flash else {
            return false;
        };
        let started_at = *flash.started_at.get_or_insert(now_secs);
        let elapsed_ms = ((now_secs - started_at).max(0.0) * 1000.0) as u64;
        if self.reduce_motion {
            let fade_ms = u64::from(self.motion_config.effective_reduce_motion_fade_ms());
            if elapsed_ms < fade_ms && fade_ms > 0 {
                flash.phase = MenuConfirmFlashPhase::FadeOut;
                let alpha = (1.0 - elapsed_ms as f32 / fade_ms as f32).clamp(0.0, 1.0);
                self.enter_opacity.set(alpha);
                self.content_opacity.snap(1.0);
                return true;
            }
            let action_id = flash.action_id.clone();
            self.confirm_flash = None;
            self.enter_opacity.snap(0.0);
            self.content_opacity.snap(0.0);
            if let Some(cb) = &self.callbacks.on_menu_action {
                cb(&action_id);
            }
            return false;
        }

        let pulses = u64::from(self.motion_config.tunables.menu_confirm_flash_pulses);
        let pulse_ms = u64::from(self.motion_config.tunables.menu_confirm_pulse_ms.max(1));
        let fadeout_ms = u64::from(self.motion_config.tunables.menu_confirm_fadeout_ms);
        let cycle_ms = pulse_ms * 2;
        let flash_total_ms = pulses * cycle_ms;
        let total_ms = flash_total_ms + fadeout_ms;

        if elapsed_ms < flash_total_ms {
            let in_cycle = elapsed_ms % cycle_ms;
            flash.phase = if in_cycle < pulse_ms {
                MenuConfirmFlashPhase::Off
            } else {
                MenuConfirmFlashPhase::On
            };
            self.enter_opacity.set(1.0);
            self.content_opacity.set(1.0);
            true
        } else if elapsed_ms < total_ms && fadeout_ms > 0 {
            flash.phase = MenuConfirmFlashPhase::FadeOut;
            let fade_elapsed = (elapsed_ms - flash_total_ms) as f32;
            let fade_progress = (fade_elapsed / (fadeout_ms as f32)).clamp(0.0, 1.0);
            let shell_alpha = (1.0 - fade_progress).clamp(0.0, 1.0);
            let content_alpha =
                (1.0 - fade_progress / POPOVER_DISMISS_CONTENT_LEAD_RATIO).clamp(0.0, 1.0);
            self.enter_opacity.set(shell_alpha);
            self.content_opacity.set(content_alpha);
            true
        } else {
            let action_id = flash.action_id.clone();
            self.confirm_flash = None;
            self.enter_opacity.snap(0.0);
            self.content_opacity.snap(0.0);
            if let Some(cb) = &self.callbacks.on_menu_action {
                cb(&action_id);
            }
            false
        }
    }

    pub(crate) fn control_center_ref(&self) -> Option<&ControlCenterState> {
        match &self.content {
            PopoverContent::ControlCenter(cc) => Some(cc),
            PopoverContent::NetworkMenu(net) => Some(&net.cc),
            _ => None,
        }
    }

    pub(crate) fn control_center_mut(&mut self) -> Option<&mut ControlCenterState> {
        match &mut self.content {
            PopoverContent::ControlCenter(cc) => Some(cc),
            PopoverContent::NetworkMenu(net) => Some(&mut net.cc),
            _ => None,
        }
    }

    /// Updates Control Center metrics/media in-place when Control Center is already open without
    /// re-triggering the entrance spring.
    pub fn update_control_center(&mut self, next: ControlCenterState) {
        if matches!(self.content, PopoverContent::ControlCenter(_)) {
            self.locale = next.locale;
            self.content = PopoverContent::ControlCenter(next);
        }
    }

    /// Updates the standalone MenuBar Network Switcher state in-place while preserving the
    /// user's selected `[ Wireless | Wired ]` tab and any active inline password drawer.
    pub fn update_network_menu(&mut self, next_cc: ControlCenterState) {
        if let PopoverContent::NetworkMenu(ref mut net) = self.content {
            self.locale = next_cc.locale;
            net.cc = next_cc;
        }
    }

    /// Updates Notification Center items/DND state in-place when Notification Center is already
    /// open without re-triggering the entrance spring (preserving expanded group state across
    /// refreshes for groups that still contain notifications).
    pub fn update_notification_center(&mut self, mut next: NotificationCenterState) {
        if let PopoverContent::NotificationCenter(ref current) = self.content {
            if next.expanded_groups.is_empty() && !current.expanded_groups.is_empty() {
                let live_groups: std::collections::HashSet<String> = group_notification_items(&next.items)
                    .into_iter()
                    .map(|g| g.group_key)
                    .collect();
                next.expanded_groups = current
                    .expanded_groups
                    .iter()
                    .filter(|k| live_groups.contains(*k))
                    .cloned()
                    .collect();
            }
            self.locale = next.locale;
            self.content = PopoverContent::NotificationCenter(next);
            self.sync_notification_icons();
        }
    }

    /// Updates `self.locale` and synchronizes any open Control Center, Network Menu,
    /// Notification Center, About PC, or Volume HUD payload in-place.
    pub fn set_locale(&mut self, locale: UiLocale) {
        self.locale = locale;
        match &mut self.content {
            PopoverContent::ControlCenter(cc) => cc.locale = locale,
            PopoverContent::NetworkMenu(net) => net.cc.locale = locale,
            PopoverContent::NotificationCenter(nc) => nc.locale = locale,
            PopoverContent::AboutPc(about) => about.locale = locale,
            PopoverContent::VolumeHud { locale: loc, .. } => *loc = locale,
            PopoverContent::DownloadsStack { is_zh, .. }
            | PopoverContent::WindowFan { is_zh, .. } => {
                *is_zh = matches!(locale, UiLocale::ZhCn);
            }
            PopoverContent::Menu { .. } | PopoverContent::Tooltip(_) => {}
        }
    }

    /// Sets the transparent outer shadow margin (in DIPs) wrapped around the popover card.
    pub fn set_shadow_margin_dip(&mut self, margin_dip: f32) {
        self.shadow_margin_dip = if margin_dip.is_finite() {
            margin_dip.max(0.0)
        } else {
            0.0
        };
    }

    /// Returns the logical `(width_dip, height_dip)` of the popover glass card itself.
    pub fn card_size_dip(&self) -> (f32, f32) {
        if let Some(layout) = self.active_menu_layout_dip() {
            return layout.total_size;
        }
        compute_popover_size_dip(&self.content)
    }

    /// Returns the exact logical `(width_dip, height_dip)` needed to host the current content.
    pub fn size_dip(&self) -> (f32, f32) {
        self.card_size_dip()
    }

    /// Returns the full host-window logical `(width_dip, height_dip)` including
    /// symmetric [`Self::shadow_margin_dip`] padding on every side.
    pub fn window_size_dip(&self) -> (f32, f32) {
        let (cw, ch) = self.card_size_dip();
        let m = self.shadow_margin_dip.max(0.0);
        (cw + 2.0 * m, ch + 2.0 * m)
    }

    /// Returns `true` when `(window_x_dip, window_y_dip)` in Popover-window DIPs falls inside
    /// the inner card bounds (or open cascading submenu/bridge rects, excluding transparent margins).
    pub fn is_point_in_card_dip(&self, window_x_dip: f32, window_y_dip: f32) -> bool {
        if !window_x_dip.is_finite() || !window_y_dip.is_finite() {
            return false;
        }
        let m = self.shadow_margin_dip.max(0.0);
        let lx = window_x_dip - m;
        let ly = window_y_dip - m;
        if let Some(layout) = self.active_menu_layout_dip()
            && let Some(sr) = layout.submenu_rect
        {
            let in_r = |r: [f32; 4]| {
                lx >= r[0] && lx <= r[0] + r[2] && ly >= r[1] && ly <= r[1] + r[3]
            };
            return in_r(layout.parent_rect)
                || in_r(sr)
                || layout.bridge_rect.is_some_and(in_r);
        }
        let (cw, ch) = self.card_size_dip();
        lx >= 0.0 && lx <= cw && ly >= 0.0 && ly <= ch
    }

    /// Marks whether an active Control Center volume-slider pointer drag is locking all other controls.
    pub fn set_active_slider_drag(&mut self, active: bool) {
        self.active_slider_drag = active;
        if active {
            if self.active_slider_target.is_none() {
                self.active_slider_target = Some(ControlCenterSliderKind::Volume);
            }
        } else {
            self.active_slider_target = None;
        }
    }

    /// Returns the laid-out Control Center Volume slider rect `(x, y, w, h)` in window DIPs
    /// (offset by [`Self::shadow_margin_dip`]), or `None` when not showing Control Center or not laid out.
    pub fn volume_slider_rect_in_window_dip(&self) -> Option<(f32, f32, f32, f32)> {
        if !matches!(self.content, PopoverContent::ControlCenter(_)) {
            return None;
        }
        let (x, y, w, h) = self.volume_slider_card_rect_dip?;
        let m = self.shadow_margin_dip.max(0.0);
        Some((x + m, y + m, w, h))
    }

    /// Maps `window_x_dip` across the Control Center Volume slider track into `[0.0, 1.0]`.
    pub fn volume_scalar_from_window_x_dip(&self, window_x_dip: f32) -> Option<f32> {
        if !window_x_dip.is_finite() {
            return None;
        }
        let (rx, _ry, rw, _rh) = self.volume_slider_rect_in_window_dip()?;
        let thumb_size = 20.0_f32;
        let thumb_inset = 2.0_f32;
        let min_center = rx + thumb_inset + thumb_size * 0.5;
        let span = (rw - thumb_size - thumb_inset * 2.0).max(1.0);
        Some(((window_x_dip - min_center) / span).clamp(0.0, 1.0))
    }

    /// Returns the corner radius (in DIPs) for the current content.
    pub fn corner_radius_dip(&self) -> f32 {
        popover_corner_radius_dip(&self.content)
    }

    pub(super) fn apply_volume_from_fraction(&mut self, fraction: f32) {
        let vol = (fraction.clamp(0.0, 1.0) * 100.0).round() as u8;
        let mut changed = true;
        if let PopoverContent::ControlCenter(cc) = &mut self.content {
            if cc.volume_percent == vol && cc.is_muted == (vol == 0) {
                changed = false;
            } else {
                cc.volume_percent = vol;
                cc.is_muted = vol == 0;
            }
        }
        if changed && let Some(cb) = &self.callbacks.on_volume_change {
            cb(vol);
        }
    }

    pub(super) fn apply_brightness_from_fraction(&mut self, fraction: f32) {
        let pct = (fraction.clamp(0.0, 1.0) * 100.0).round() as u8;
        let mut changed = true;
        if let PopoverContent::ControlCenter(cc) = &mut self.content {
            if cc.brightness_percent == Some(pct) {
                changed = false;
            } else {
                cc.brightness_percent = Some(pct);
            }
        }
        if changed && let Some(cb) = &self.callbacks.on_brightness_change {
            cb(pct);
        }
    }

    pub(crate) fn reset_cc_sheet_state(&mut self, notify_callbacks: bool) {
        let had_sheet = self.active_floating_sheet.is_some();
        let had_pw = self.wifi_password_target_ssid.is_some();
        self.active_floating_sheet = None;
        self.sheet_render_kind = None;
        self.sheet_anim.snap_to(0.0);
        self.sheet_last_step_now = 0.0;
        self.sheet_push_up_dy = 0.0;
        self.cc_hovered_circle = None;
        self.cc_hovered_outer = None;
        self.cc_pressed_circle = None;
        self.cc_row_gesture = None;
        self.cc_pull_preview = None;
        self.cc_copied_ip_flash = None;
        self.wifi_password_target_ssid = None;
        self.wifi_password_target_security.clear();
        self.wifi_password_target_cipher.clear();
        self.wifi_password_target_guid = 0;
        self.wifi_password_edit.clear();
        self.wifi_password_revealed = false;
        self.wifi_password_error = None;
        if notify_callbacks {
            if had_pw && let Some(cb) = &self.callbacks.on_wifi_password_focus_changed {
                cb(false);
            }
            if had_sheet && let Some(cb) = &self.callbacks.on_cc_sheet_changed {
                cb(None);
            }
        }
    }

    /// Returns `true` when Control Center currently has an inline Wi-Fi password input open.
    #[inline]
    pub fn is_wifi_password_open(&self) -> bool {
        self.wifi_password_target_ssid.is_some()
    }

    /// Opens an iOS-style morphing floating sheet (`Wired` / `Wifi` / `Bluetooth` / `Sound`)
    /// anchored from its Bento row rect with spring `response = 0.22s, zeta = 0.94`.
    pub fn open_cc_floating_sheet(&mut self, kind: ControlCenterSheetKind, tx: Option<&mut Tx>) {
        let origin = self
            .cc_row_rects_dip
            .get(&kind)
            .copied()
            .unwrap_or_else(|| default_cc_sheet_origin_rect(kind));
        self.sheet_origin_rect_dip = origin;
        self.sheet_render_kind = Some(kind);
        self.sheet_push_up_dy = 0.0;
        self.cc_hovered_circle = None;
        self.cc_hovered_outer = None;
        self.cc_pressed_circle = None;
        self.cc_pull_preview = None;
        let prev = self.active_floating_sheet;
        self.active_floating_sheet = Some(kind);
        if kind != ControlCenterSheetKind::Wifi {
            self.close_wifi_password(true);
        }
        self.sheet_anim.retarget(1.0);
        self.sheet_last_step_now = 0.0;
        if let Some(t) = tx {
            t.instant();
            t.wake_after(Duration::from_millis(16));
        }
        if prev != Some(kind)
            && let Some(cb) = &self.callbacks.on_cc_sheet_changed
        {
            cb(Some(kind));
        }
    }

    /// Switches directly between `[ 无线网络 | 有线网络 ]` inside the open network floating sheet
    /// or standalone MenuBar Network Switcher without closing or flickering.
    pub fn switch_cc_network_sheet(&mut self, kind: ControlCenterSheetKind) {
        if !matches!(
            kind,
            ControlCenterSheetKind::Wired | ControlCenterSheetKind::Wifi
        ) {
            return;
        }
        if let PopoverContent::NetworkMenu(ref mut net) = self.content {
            let next_tab = match kind {
                ControlCenterSheetKind::Wired => NetworkMenuTab::Wired,
                ControlCenterSheetKind::Wifi => NetworkMenuTab::Wifi,
                _ => return,
            };
            let changed = net.active_tab != next_tab;
            net.active_tab = next_tab;
            if kind != ControlCenterSheetKind::Wifi {
                self.close_wifi_password(true);
            }
            if changed
                && let Some(cb) = &self.callbacks.on_cc_sheet_changed
            {
                cb(Some(kind));
            }
            return;
        }
        if let Some(origin) = self.cc_row_rects_dip.get(&kind).copied() {
            self.sheet_origin_rect_dip = origin;
        }
        let prev = self.active_floating_sheet;
        self.active_floating_sheet = Some(kind);
        self.sheet_render_kind = Some(kind);
        if kind != ControlCenterSheetKind::Wifi {
            self.close_wifi_password(true);
        }
        if prev != Some(kind)
            && let Some(cb) = &self.callbacks.on_cc_sheet_changed
        {
            cb(Some(kind));
        }
    }

    /// Smoothly collapses the active iOS floating sheet back to the Control Center Bento grid.
    pub fn close_cc_floating_sheet(&mut self, tx: Option<&mut Tx>) {
        self.close_wifi_password(true);
        let prev = self.active_floating_sheet.take();
        self.sheet_push_up_dy = 0.0;
        self.cc_pull_preview = None;
        self.sheet_anim.retarget(0.0);
        self.sheet_last_step_now = 0.0;
        if let Some(t) = tx {
            t.instant();
            t.wake_after(Duration::from_millis(16));
        }
        if prev.is_some()
            && let Some(cb) = &self.callbacks.on_cc_sheet_changed
        {
            cb(None);
        }
    }

    /// Immediately opens and settles a Control Center floating sheet (`pos = 1.0`, zero in-flight
    /// spring) for deterministic headless `--snap` exports and unit tests.
    pub fn snap_cc_floating_sheet_settled(&mut self, kind: ControlCenterSheetKind) {
        self.sheet_origin_rect_dip = self
            .cc_row_rects_dip
            .get(&kind)
            .copied()
            .unwrap_or_else(|| default_cc_sheet_origin_rect(kind));
        self.active_floating_sheet = Some(kind);
        self.sheet_render_kind = Some(kind);
        self.sheet_push_up_dy = 0.0;
        self.sheet_anim.snap_to(1.0);
        self.sheet_last_step_now = 0.0;
    }

    /// Opens the inline Wi-Fi password input drawer beneath `ssid`.
    pub fn open_wifi_password_for(
        &mut self,
        ssid: String,
        security_tag: String,
        cipher_tag: String,
        interface_guid_u128: u128,
        tx: Option<&mut Tx>,
    ) {
        self.wifi_password_target_ssid = Some(ssid);
        self.wifi_password_target_security = security_tag;
        self.wifi_password_target_cipher = cipher_tag;
        self.wifi_password_target_guid = interface_guid_u128;
        self.wifi_password_edit.clear();
        self.wifi_password_edit.set_single_line(true);
        self.wifi_password_edit.set_secure(true);
        self.wifi_password_revealed = false;
        self.wifi_password_error = None;
        if let Some(t) = tx {
            t.focus("cc-wifi-password-input", true);
        }
        if let Some(cb) = &self.callbacks.on_wifi_password_focus_changed {
            cb(true);
        }
    }

    /// Pre-populates the inline Wi-Fi password drawer for deterministic `--snap` snapshots.
    pub fn snap_wifi_password_drawer_open(
        &mut self,
        ssid: impl Into<String>,
        security_tag: impl Into<String>,
        cipher_tag: impl Into<String>,
        sample_password: &str,
        error_hint: Option<String>,
    ) {
        self.wifi_password_target_ssid = Some(ssid.into());
        self.wifi_password_target_security = security_tag.into();
        self.wifi_password_target_cipher = cipher_tag.into();
        self.wifi_password_target_guid = 0;
        self.wifi_password_edit = TextEdit::new(sample_password);
        self.wifi_password_edit.set_single_line(true);
        self.wifi_password_edit.set_secure(true);
        self.wifi_password_revealed = false;
        self.wifi_password_error = error_hint;
    }

    /// Closes the inline Wi-Fi password input drawer and wipes its memory buffer cleanly.
    pub fn close_wifi_password(&mut self, notify_focus: bool) {
        let was_open = self.wifi_password_target_ssid.is_some();
        self.wifi_password_target_ssid = None;
        self.wifi_password_target_security.clear();
        self.wifi_password_target_cipher.clear();
        self.wifi_password_target_guid = 0;
        self.wifi_password_edit.clear();
        self.wifi_password_revealed = false;
        self.wifi_password_error = None;
        if notify_focus
            && was_open
            && let Some(cb) = &self.callbacks.on_wifi_password_focus_changed
        {
            cb(false);
        }
    }

    /// Submits the inline Wi-Fi password, immediately zeroizing temporary secret buffers.
    pub fn submit_wifi_password(&mut self) {
        let Some(ssid) = self.wifi_password_target_ssid.clone() else {
            return;
        };
        let mut pw_bytes = self.wifi_password_edit.text.as_bytes().to_vec();
        if pw_bytes.len() < 8
            && !self.wifi_password_target_security.eq_ignore_ascii_case("open")
        {
            pw_bytes.fill(0);
            self.wifi_password_error = Some(match self.locale {
                UiLocale::ZhCn => "无线密码长度至少为 8 位".to_string(),
                UiLocale::EnUs => "Wi-Fi password must be at least 8 characters".to_string(),
            });
            return;
        }
        let security = self.wifi_password_target_security.clone();
        let cipher = self.wifi_password_target_cipher.clone();
        let guid = self.wifi_password_target_guid;
        if let Some(inner) = self.control_center_mut() {
            inner.wifi_connecting_ssid = Some(ssid.clone());
            inner.wifi_status_error = None;
        }
        if let Some(cb) = &self.callbacks.on_wifi_connect_password {
            cb(&ssid, &pw_bytes, &security, &cipher, guid);
        }
        pw_bytes.fill(0);
        self.close_wifi_password(true);
    }

    /// Handles `Escape` with strict layered priority:
    /// 1. Open cascading menu submenu -> collapse submenu first (`true`).
    /// 2. Control Center / NetworkMenu inline Wi-Fi password drawer -> close drawer (`true`).
    /// 3. Control Center iOS floating sheet -> collapse back to Bento grid (`true`).
    /// 4. Otherwise returns `false` so caller dismisses the entire popover.
    pub fn handle_escape_key(&mut self, tx: Option<&mut Tx>) -> bool {
        if matches!(self.content, PopoverContent::Menu { .. })
            && self.open_submenu_index.is_some()
        {
            self.close_submenu();
            if let Some(t) = tx {
                t.instant();
            }
            return true;
        }
        if matches!(
            self.content,
            PopoverContent::ControlCenter(_) | PopoverContent::NetworkMenu(_)
        ) && self.wifi_password_target_ssid.is_some()
        {
            self.close_wifi_password(true);
            return true;
        }
        if matches!(self.content, PopoverContent::ControlCenter(_))
            && self.active_floating_sheet.is_some()
        {
            self.close_cc_floating_sheet(tx);
            return true;
        }
        false
    }

    pub(crate) fn trigger_wired_circle_toggle(&mut self, tx: Option<&mut Tx>) {
        let (if_index, target_enable) = match self.control_center_ref() {
            Some(inner) => {
                if let Some(primary) = inner
                    .ethernet_adapters
                    .iter()
                    .find(|a| a.connected)
                    .or_else(|| inner.ethernet_adapters.first())
                {
                    (primary.interface_index, !primary.admin_enabled)
                } else {
                    (0, !inner.ethernet_admin_enabled)
                }
            }
            None => return,
        };
        if let Some(cb) = &self.callbacks.on_toggle_wired {
            cb(if_index, target_enable);
        } else {
            // Standard-user or unit fallback without elevated toggle callback:
            // show admin hint inside the Wired view (never jump directly to Settings!).
            if let Some(inner) = self.control_center_mut() {
                let strings = inner.locale.strings();
                inner.wired_permission_hint = Some(strings.cc_wired_admin_hint.to_string());
            }
            if matches!(self.content, PopoverContent::NetworkMenu(_)) {
                self.switch_cc_network_sheet(ControlCenterSheetKind::Wired);
            } else {
                self.open_cc_floating_sheet(ControlCenterSheetKind::Wired, tx);
            }
        }
    }

    pub(crate) fn trigger_wifi_circle_toggle(&mut self) {
        let adapter_present = self
            .control_center_ref()
            .is_some_and(|inner| inner.wifi_adapter_present);
        if !adapter_present {
            // Desktop without physical WLAN adapter: damped press feedback only, zero jump/open.
            return;
        }
        if let Some(inner) = self.control_center_mut() {
            inner.wifi_radio_on = !inner.wifi_radio_on;
            if !inner.wifi_radio_on {
                inner.wifi_connected = false;
                inner.wifi_signal_bars = None;
                inner.wifi_connecting_ssid = None;
            }
        }
        if let Some(cb) = &self.callbacks.on_toggle_wifi {
            cb();
        }
    }

    pub(crate) fn trigger_bluetooth_circle_toggle(&mut self) {
        let available = matches!(
            &self.content,
            PopoverContent::ControlCenter(inner) if inner.bluetooth_available
        );
        if !available {
            return;
        }
        if let PopoverContent::ControlCenter(inner) = &mut self.content {
            inner.bluetooth_enabled = !inner.bluetooth_enabled;
            if !inner.bluetooth_enabled {
                for dev in &mut inner.bluetooth_paired_devices {
                    dev.is_connected = false;
                    dev.is_connecting = false;
                }
            }
        }
        if let Some(cb) = &self.callbacks.on_toggle_bluetooth {
            cb();
        }
    }

    pub(crate) fn handle_cc_row_drag(
        &mut self,
        kind: ControlCenterSheetKind,
        start_zone: ControlCenterHitZone,
        d: &mut Drag,
        tx: &mut Tx,
    ) {
        if self.active_slider_drag || self.active_floating_sheet.is_some() {
            return;
        }
        match d.phase {
            Phase::Down => {
                if start_zone == ControlCenterHitZone::CircleToggleZone {
                    self.cc_pressed_circle = Some(kind);
                }
                self.cc_row_gesture = Some(CcRowGestureState {
                    target: kind,
                    start_zone,
                    moved_max: 0.0,
                    promoted_to_pull: false,
                    triggered_sheet: false,
                });
                self.cc_pull_preview = None;
            }
            Phase::Move => {
                let dist = d.dx.hypot(d.dy);
                let mut should_open = false;
                if let Some(ref mut g) = self.cc_row_gesture
                    && g.target == kind
                {
                    g.moved_max = g.moved_max.max(dist);
                    if d.dy > 0.0 {
                        if d.dy >= CC_PULL_DOWN_OPEN_THRESHOLD_DIP && !g.triggered_sheet {
                            g.promoted_to_pull = true;
                            g.triggered_sheet = true;
                            self.cc_pressed_circle = None;
                            self.cc_pull_preview = None;
                            should_open = true;
                        } else if d.dy > 1.5 {
                            g.promoted_to_pull = true;
                            self.cc_pressed_circle = None;
                            self.cc_pull_preview =
                                Some((kind, d.dy.clamp(0.0, CC_PULL_DOWN_OPEN_THRESHOLD_DIP)));
                        }
                    } else if g.moved_max >= CC_GESTURE_CLICK_SLOP_DIP {
                        self.cc_pressed_circle = None;
                    }
                }
                if should_open {
                    self.open_cc_floating_sheet(kind, Some(tx));
                }
            }
            Phase::Up => {
                self.cc_pressed_circle = None;
                self.cc_pull_preview = None;
                let gesture = self.cc_row_gesture.take();
                if d.cancelled() {
                    return;
                }
                let (zone, moved_max, promoted, triggered) = match gesture {
                    Some(g) if g.target == kind => (
                        g.start_zone,
                        g.moved_max.max(d.dx.hypot(d.dy)),
                        g.promoted_to_pull,
                        g.triggered_sheet,
                    ),
                    _ => (start_zone, d.dx.hypot(d.dy), false, false),
                };
                if triggered {
                    return;
                }
                if d.dy >= CC_PULL_DOWN_OPEN_THRESHOLD_DIP {
                    self.open_cc_floating_sheet(kind, Some(tx));
                    return;
                }
                if !promoted && moved_max < CC_GESTURE_CLICK_SLOP_DIP {
                    match zone {
                        ControlCenterHitZone::CircleToggleZone => match kind {
                            ControlCenterSheetKind::Wired => {
                                self.trigger_wired_circle_toggle(Some(tx));
                            }
                            ControlCenterSheetKind::Wifi => {
                                self.trigger_wifi_circle_toggle();
                            }
                            ControlCenterSheetKind::Bluetooth => {
                                self.trigger_bluetooth_circle_toggle();
                            }
                            ControlCenterSheetKind::Sound => {
                                if let PopoverContent::ControlCenter(inner) = &mut self.content {
                                    inner.is_muted = !inner.is_muted;
                                }
                                if let Some(cb) = &self.callbacks.on_toggle_mute {
                                    cb();
                                }
                            }
                        },
                        ControlCenterHitZone::OuterExpandZone => {
                            self.open_cc_floating_sheet(kind, Some(tx));
                        }
                    }
                }
            }
        }
    }

    pub(crate) fn handle_cc_row_wheel(
        &mut self,
        kind: ControlCenterSheetKind,
        ev: WheelEvent,
        tx: &mut Tx,
    ) -> bool {
        if self.active_slider_drag || self.active_floating_sheet.is_some() {
            return false;
        }
        // Negative `WheelEvent::dy` = downward scroll/trackpad pull gesture.
        if ev.dy <= -8.0 {
            self.open_cc_floating_sheet(kind, Some(tx));
            return true;
        }
        false
    }
}

use std::fmt;
use std::sync::Arc;

use crate::i18n::UiLocale;
use crate::tokens::{
    POPOVER_CORNER_RADIUS_DIP, POPOVER_MENU_CORNER_RADIUS_DIP, POPOVER_TOOLTIP_CORNER_RADIUS_DIP,
    VOLUME_HUD_CORNER_RADIUS_DIP, WINDOW_FAN_CORNER_RADIUS_DIP,
};

use super::super::battery::BatteryPopoverState;
use super::super::notification::NotificationCenterState;
use super::super::window_fan::WindowFanCard;
use super::control_center::{ControlCenterSheetKind, ControlCenterState, NetworkMenuState};
use super::menu_items::PopoverMenuItem;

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

/// Payload variants rendered inside the shared frosted-glass [`super::super::render::popover_view`].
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
    /// MenuBar Battery power flow & hardware telemetry popover card.
    Battery(BatteryPopoverState),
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
        locale: UiLocale,
    },
    /// Hover-dwell multi-window preview card flyout (`<= 8` horizontal cards) anchored above
    /// multi-window Dock icons without stealing foreground focus.
    WindowFan {
        app_id: String,
        app_name: String,
        windows: Vec<WindowFanCard>,
        locale: UiLocale,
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
        | PopoverContent::Battery(_)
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
/// Callback selecting Stage Manager sidebar group expansion animation mode.
pub type PopoverStageAnimModeCallback = Arc<dyn Fn(crate::StageAnimMode) + Send + Sync>;
/// Callback selecting Stage Manager 2nd-order spring physics preset.
pub type PopoverStageSpringPresetCallback = Arc<dyn Fn(crate::StageSpringPreset) + Send + Sync>;
/// Callback receiving `(device_id, container_id, currently_connected)` to connect/disconnect a
/// paired Bluetooth device.
pub type PopoverBtToggleDeviceCallback =
    Arc<dyn Fn(&str, Option<&str>, bool) + Send + Sync>;

/// Action callbacks emitted by [`super::super::render::popover_view`].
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
    pub on_toggle_stage_manager: Option<PopoverSimpleCallback>,
    pub on_toggle_stage_sidebar: Option<PopoverSimpleCallback>,
    pub on_toggle_stage_wallpaper_reveal: Option<PopoverSimpleCallback>,
    pub on_toggle_stage_group_same_app: Option<PopoverSimpleCallback>,
    pub on_toggle_stage_force_left_all: Option<PopoverSimpleCallback>,
    pub on_set_stage_anim_mode: Option<PopoverStageAnimModeCallback>,
    pub on_set_stage_spring_preset: Option<PopoverStageSpringPresetCallback>,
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

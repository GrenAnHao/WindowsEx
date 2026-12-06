//! Modular OS services layer for `rune-mac-shell` (Wave 2B + API Layer Hardening).
//!
//! Exposes **pure-Rust value DTOs**, lock-free event streams (`mpsc` or `Arc<dyn Fn>`), and
//! non-blocking control commands while confining all Windows Registry, OS version, thread pool,
//! RAII handle, CoreAudio + `IPolicyConfig`, Native Wifi (`wlanapi`), Bluetooth batch enum,
//! Mobile Hotspot, DDC/CI + LCD/WMI Brightness, Night Light CloudStore, Power Overlay,
//! UserNotificationListener, UWP/MSIX, and WinRT event-subscription details inside this tree.
//!
//! # Threading & Architecture Guarantees
//! - Zero `windows::*` types leak into `shell-ui` or into any public DTO struct in this module.
//! - Zero idle polling (0 Hz) for Audio, Power, Network, Bluetooth/Wi-Fi Radios, and GSMTC Media.
//! - Every WinRT async `.join()` executes strictly inside the Windows MTA thread pool
//!   ([`thread_pool::submit_mta`] / [`thread_pool::run_mta_blocking`]) with explicit idempotent
//!   `CoInitializeEx(None, COINIT_MULTITHREADED)` on entry — never on the UI/STA thread.
//! - Refresh/scan paths are protected by RAII single-flight [`SingleFlightGuard`]s.

pub mod app_activator;
pub mod app_discovery;
pub mod audio_endpoint;
pub mod bluetooth;
pub mod display_brightness;
pub mod ethernet;
pub mod hotspot;
pub mod live_window_capture;
pub mod night_light;
pub mod notifications;
pub mod power_mode;
pub mod raii_handles;
pub mod registry;
pub mod system_status;
pub mod thread_pool;
pub mod version;
pub mod wifi;
pub mod wpn;

use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock, mpsc};

#[allow(unused_imports)]
pub use app_activator::{
    ActivationOutcome, AppActivationBackend, AppExemption, AppIdentityKey, AppTargetSpec,
    HiddenWindowCandidate, MIDDLE_CLICK_DEBOUNCE, MULTI_INSTANCE_IM_BLOCKLIST, MainWindowMemory,
    MainWindowRecord, MiddleClickDebounceGuard, PENDING_LAUNCH_DEBOUNCE, PendingLaunchGuard,
    ProcessRecord, ShowWindowCmd, TrayWakeTarget, WindowPlacementInfo,
    activate_or_launch_from_runtime, canonical_app_identity_key, classify_app_exemption,
    entry_matches_live_tray_icon, execute_activate_or_launch, is_excluded_auxiliary_exe,
    is_multi_instance_im_blocklisted, is_safe_hidden_main_window_candidate,
    is_tray_left_click_non_window_utility, is_verified_main_window_hwnd,
    launch_new_instance_async, match_running_app_pids, quit_background_resident_app_async,
    snapshot_current_session_processes, target_lookup_keys,
};
#[allow(unused_imports)]
pub use app_discovery::{
    ActivationCallback, CatalogCandidate, DecodedRgbaLogo, MergedAppEntry, activate_application,
    activate_application_async, activate_application_with_args, deduplicate_app_catalog,
    discover_uwp_apps_async, discover_uwp_apps_blocking, extract_uwp_logo_on_mta,
    extract_uwp_logo_rgba, extract_uwp_logo_rgba_sized, hydrate_uwp_logos_parallel,
    strip_aumid_prefix,
};
#[allow(unused_imports)]
pub use audio_endpoint::{
    AudioEndpointWatcher, AudioOutputDevice, adjust_master_volume_scalar, enumerate_output_devices,
    enumerate_output_devices_async, invalidate_cached_audio_endpoint, percent_to_scalar,
    read_current_audio, request_master_volume_async, request_master_volume_with_mute_async,
    request_mute_async, scalar_to_percent, set_default_output_device,
    set_default_output_device_async, set_master_mute, set_master_volume_scalar,
    set_master_volume_with_mute, toggle_master_mute,
};
#[allow(unused_imports)]
pub use bluetooth::{
    AirplaneRadioClass, BluetoothDeviceEntry, BluetoothDevicesSnapshot, BluetoothNearbyScanner,
    BluetoothPairOutcome, airplane_mode_target_for_radio,
    enumerate_bluetooth_devices_batch_on_mta, merge_and_sort_bluetooth_devices,
    pair_bluetooth_device_async, read_bluetooth_snapshot_on_mta, refresh_bluetooth_snapshot_async,
    set_airplane_mode_async, set_bluetooth_enabled_async,
    toggle_bluetooth_audio_connection_async, unpair_bluetooth_device_async,
};
#[allow(unused_imports)]
pub use display_brightness::{
    BrightnessBackend, DDC_BRIGHTNESS_THROTTLE_MS, DisplayBrightnessSnapshot,
    denormalize_ddc_brightness_raw, normalize_ddc_brightness_percent,
    probe_display_brightness_async, probe_display_brightness_for_monitor,
    set_display_brightness_async,
};
#[allow(unused_imports)]
pub use ethernet::{
    EthernetAdapterEntry, EthernetStatusSnapshot, EthernetToggleResult, EthernetWatcher,
    RawEthernetAdapterCandidate, classify_ethernet_adapters, format_link_speed_compact,
    format_link_speed_detail, is_excluded_virtual_or_tunnel_adapter, is_tun_proxy_candidate,
    read_ethernet_status, refresh_ethernet_status_async, set_ethernet_adapter_enabled_async,
};
#[allow(unused_imports)]
pub use hotspot::{
    HotspotStatusSnapshot, read_hotspot_status_on_mta, refresh_hotspot_status_async,
    set_hotspot_enabled_async,
};
#[allow(unused_imports)]
pub use live_window_capture::{
    AcquiredWgcFrame, LiveWindowCapture, capture_single_bgra_frame,
    capture_single_bgra_frame_with_device, check_frame_has_visible_content, compute_visible_crop,
};
#[allow(unused_imports)]
pub use night_light::{
    NIGHT_LIGHT_CLOUDSTORE_SUBKEY, NIGHT_LIGHT_VALUE_NAME, parse_night_light_enabled,
    patch_night_light_blob, read_night_light_enabled, set_night_light_enabled,
    set_night_light_enabled_async,
};
#[allow(unused_imports)]
pub use notifications::{
    MAX_NOTIFICATION_ITEMS, NOTIFICATION_ICON_PX, NotificationDataSource,
    NotificationDismissStore, SystemNotificationItem, SystemNotificationsSnapshot,
    activate_system_notification_on_mta, apply_wpn_event_to_history,
    clear_all_system_notifications_async, current_notification_mutation_epoch,
    dismiss_system_notification_async, dismiss_system_notification_group_async,
    filter_dismissed_notifications, looks_like_activation_uri, read_system_notifications_on_mta,
    read_system_notifications_snapshot_on_mta, record_wpn_event_in_history,
    refresh_system_notifications_async, wpn_notification_to_system_item,
    wpn_notification_to_system_item_on_mta,
};
#[allow(unused_imports)]
pub use power_mode::{
    POWER_OVERLAY_BALANCED, POWER_OVERLAY_EFFICIENCY, read_active_overlay_scheme,
    read_energy_saver_enabled, set_energy_saver_enabled, set_energy_saver_enabled_async,
};
#[allow(unused_imports)]
pub use raii_handles::{
    OwnedKernelHandle, OwnedLocalPwstr, is_process_shutting_down, query_thread_win32_start_address,
};
#[allow(unused_imports)]
pub use registry::{
    NOTIFY_ICON_SETTINGS_REG_PATH, NotifyIconSettingRecord, PERSONALIZE_REG_PATH,
    enumerate_notify_icon_settings, read_hkcu_u32, read_hklm_string, read_personalize_snapshot,
    set_notify_icon_promoted,
};
#[allow(unused_imports)]
pub use system_status::{
    MediaTransportAction, MediaWatcher, NetworkWatcher, PowerWatcher, RadioToggleCallback,
    RadioWatcher, SMTC_POST_ACTION_RECALIBRATE_MS, SystemRadioKind,
    read_bluetooth_status_blocking, read_network_status, read_power_status,
    read_wifi_radio_enabled_on_mta, set_radio_enabled, set_radio_enabled_with_callback, skip_next,
    skip_previous, toggle_play_pause,
};
#[allow(unused_imports)]
pub use thread_pool::{
    MtaComGuard, SingleFlightGuard, StaticSingleFlightGuard, ensure_mta_com, for_each_iter_mta,
    for_each_mta, for_each_mut_mta, submit_mta, submit_mta_single_flight,
};
#[allow(unused_imports)]
pub use version::{OsBuildInfo, WIN11_21H2_BUILD, WIN11_22H2_BUILD, WIN11_24H2_BUILD};
#[allow(unused_imports)]
pub use wifi::{
    NetworkLinkState, WIFI_CONNECT_TIMEOUT, WifiAcmEvent, WifiAcmWatcher, WifiConnectionDetails,
    WifiEnterpriseAuth, WifiNetworkEntry, WifiSecurity, WifiSummarySnapshot, WlanClientHandle,
    WlanMemGuard, add_and_connect_enterprise_wifi, add_and_connect_personal_wifi,
    build_eap_peap_profile_xml, build_eap_peap_user_xml, build_personal_profile_xml,
    build_personal_profile_xml_wide_and_wipe_key, classify_network_link_state,
    connect_saved_wifi_profile, disconnect_wifi, forget_wifi_profile, format_wlan_reason,
    list_available_wifi_networks, list_available_wifi_networks_async,
    merge_and_sort_wifi_networks, query_has_internet_hint, read_wifi_summary,
    refresh_wifi_summary_async, set_wifi_radio_enabled_async, set_wifi_radio_enabled_on_mta,
    trigger_wifi_scan_once_async, zeroize_bytes, zeroize_utf16,
};
#[allow(unused_imports)]
pub use wpn::{
    ActivationPlan, ActivationTarget, TrayBalloon, TrayBalloonAction, TrayBalloonCallbackTarget,
    WpnEvent, WpnNotification, WpnServiceConfig, WpnServiceHandle, WpnSourceMode,
    activate_notification_async, check_and_restore_stale_marker, convert_tray_balloon,
    install_badges_db_hooks, post_balloon_show, post_balloon_user_click,
    query_user_notification_state, restore_from_backup,
};

// ---------------------------------------------------------------------------
// Pure-Rust Snapshot & Event DTOs (Zero `windows::*` Types)
// ---------------------------------------------------------------------------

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

/// Unified event stream pushed by [`OsServicesHub`] whenever OS state changes.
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

// ---------------------------------------------------------------------------
// OsServicesHub — Unified Lifecycle & Non-Blocking Control Facade
// ---------------------------------------------------------------------------

/// Central coordinator owning all event-driven OS service watchers (Audio + Output Devices,
/// Power, Network + Physical Ethernet + Wi-Fi ACM, Bluetooth/Wi-Fi Radios, GSMTC Media) plus
/// cached [`SystemStatusSnapshot`] state and non-blocking control APIs with post-write reconciliation.
pub struct OsServicesHub {
    snapshot: Arc<RwLock<SystemStatusSnapshot>>,
    on_event: Arc<dyn Fn(OsServiceEvent) + Send + Sync>,
    _audio: AudioEndpointWatcher,
    _power: PowerWatcher,
    _network: NetworkWatcher,
    _ethernet: EthernetWatcher,
    _wifi_acm: WifiAcmWatcher,
    _radio: RadioWatcher,
    media: MediaWatcher,
    bt_nearby_scanner: Mutex<Option<BluetoothNearbyScanner>>,
}

impl OsServicesHub {
    /// Starts all event-driven OS watchers and pushes every [`OsServiceEvent`] to `on_event`.
    ///
    /// Returns immediately without blocking the UI thread: all COM/WinRT registrations execute on
    /// the OS MTA thread pool.
    #[allow(clippy::too_many_lines)]
    pub fn start_with_callback(on_event: Arc<dyn Fn(OsServiceEvent) + Send + Sync>) -> Self {
        let initial_personalize = registry::read_personalize_snapshot();
        let initial_night_light = night_light::read_night_light_enabled();
        let initial_energy_saver = power_mode::read_energy_saver_enabled();
        let snapshot = Arc::new(RwLock::new(SystemStatusSnapshot {
            personalize: initial_personalize,
            night_light: initial_night_light,
            energy_saver: initial_energy_saver,
            ..SystemStatusSnapshot::default()
        }));

        // Emit immediate local-registry snapshots (zero WinRT blocking).
        (on_event)(OsServiceEvent::PersonalizeChanged(initial_personalize));
        (on_event)(OsServiceEvent::NightLightChanged(initial_night_light));
        (on_event)(OsServiceEvent::EnergySaverChanged(initial_energy_saver));

        // 1. CoreAudio endpoint volume + default render device + active output list watcher.
        let audio_watcher = {
            let snap_vol = Arc::clone(&snapshot);
            let emit_vol = Arc::clone(&on_event);
            let snap_dev = Arc::clone(&snapshot);
            let emit_dev = Arc::clone(&on_event);
            AudioEndpointWatcher::start_with_devices(
                Arc::new(move |evt| {
                    if let Ok(mut guard) = snap_vol.write() {
                        guard.audio = evt;
                    }
                    (emit_vol)(OsServiceEvent::AudioChanged(evt));
                }),
                Some(Arc::new(move |devices| {
                    if let Ok(mut guard) = snap_dev.write() {
                        guard.audio_outputs = devices.clone();
                    }
                    (emit_dev)(OsServiceEvent::AudioOutputsChanged(devices));
                })),
            )
        };

        // 2. WinRT PowerManager watcher (also reconciles Energy Saver overlay scheme).
        let power_watcher = {
            let snap = Arc::clone(&snapshot);
            let emit = Arc::clone(&on_event);
            PowerWatcher::start(Arc::new(move |pwr| {
                let saver = power_mode::read_energy_saver_enabled().or(Some(pwr.energy_saver));
                if let Ok(mut guard) = snap.write() {
                    guard.power = pwr;
                    guard.energy_saver = saver;
                }
                (emit)(OsServiceEvent::PowerChanged(pwr));
                (emit)(OsServiceEvent::EnergySaverChanged(saver));
            }))
        };

        // 3. WinRT NetworkInformation watcher (unified with Win11 24H2-safe `wifi::read_wifi_summary`).
        let network_watcher = {
            let snap = Arc::clone(&snapshot);
            let emit = Arc::clone(&on_event);
            NetworkWatcher::start(Arc::new(move |net| {
                if let Ok(mut guard) = snap.write() {
                    guard.network = net.clone();
                }
                (emit)(OsServiceEvent::NetworkChanged(net));
            }))
        };

        // 3a. Event-driven physical Ethernet watcher (`NotifyIpInterfaceChange`, 0 Hz idle).
        let ethernet_watcher = {
            let snap = Arc::clone(&snapshot);
            let emit = Arc::clone(&on_event);
            EthernetWatcher::start(Arc::new(move |eth| {
                if let Ok(mut guard) = snap.write() {
                    guard.ethernet = eth.clone();
                }
                (emit)(OsServiceEvent::EthernetChanged(eth));
            }))
        };

        // 3b. Native Wifi ACM notification watcher (connection complete / scan complete / wrong password cleanup).
        let wifi_acm_watcher = {
            let snap = Arc::clone(&snapshot);
            let emit = Arc::clone(&on_event);
            WifiAcmWatcher::start(Arc::new(move |acm_evt| {
                let should_refresh_net = matches!(
                    acm_evt,
                    WifiAcmEvent::ConnectionSucceeded { .. }
                        | WifiAcmEvent::ConnectionFailed { .. }
                        | WifiAcmEvent::Disconnected
                        | WifiAcmEvent::InterfaceChanged
                );
                let should_refresh_list = matches!(
                    acm_evt,
                    WifiAcmEvent::ScanComplete
                        | WifiAcmEvent::ConnectionSucceeded { .. }
                        | WifiAcmEvent::Disconnected
                        | WifiAcmEvent::InterfaceChanged
                );
                (emit)(OsServiceEvent::WifiAcmNotification(acm_evt));
                if should_refresh_net {
                    let net = system_status::read_network_status();
                    if let Ok(mut guard) = snap.write() {
                        guard.network = net.clone();
                    }
                    (emit)(OsServiceEvent::NetworkChanged(net));
                }
                if should_refresh_list {
                    let list = wifi::list_available_wifi_networks();
                    if let Ok(mut guard) = snap.write() {
                        guard.wifi_networks = list.clone();
                    }
                    (emit)(OsServiceEvent::WifiNetworksChanged(list));
                }
            }))
        };

        // 4. WinRT Wi-Fi Radio watcher + initial Bluetooth snapshot (Bluetooth avoids idle StateChanged polling).
        let radio_watcher = {
            let snap_bt = Arc::clone(&snapshot);
            let emit_bt = Arc::clone(&on_event);
            let snap_wifi = Arc::clone(&snapshot);
            let emit_wifi = Arc::clone(&on_event);
            RadioWatcher::start(
                Arc::new(move |bt| {
                    if let Ok(mut guard) = snap_bt.write() {
                        guard.bluetooth = bt.clone();
                    }
                    (emit_bt)(OsServiceEvent::BluetoothChanged(bt.clone()));
                    if bt.available {
                        let snap_dev = Arc::clone(&snap_bt);
                        let emit_dev = Arc::clone(&emit_bt);
                        let _ = bluetooth::refresh_bluetooth_snapshot_async(move |bt_full| {
                            commit_bluetooth_devices_snapshot(
                                &snap_dev,
                                &*emit_dev,
                                bt_full,
                                false,
                            );
                        });
                    }
                }),
                Arc::new(move || {
                    let net = system_status::read_network_status();
                    if let Ok(mut guard) = snap_wifi.write() {
                        guard.network = net.clone();
                    }
                    (emit_wifi)(OsServiceEvent::NetworkChanged(net));

                    let snap_bt_refresh = Arc::clone(&snap_wifi);
                    let emit_bt_refresh = Arc::clone(&emit_wifi);
                    let _ = bluetooth::refresh_bluetooth_snapshot_async(move |bt_full| {
                        commit_bluetooth_devices_snapshot(
                            &snap_bt_refresh,
                            &*emit_bt_refresh,
                            bt_full,
                            true,
                        );
                    });
                }),
            )
        };

        // 5. WinRT GSMTC Media session watcher (with 300ms post-action recalibration).
        let media_watcher = {
            let snap = Arc::clone(&snapshot);
            let emit = Arc::clone(&on_event);
            MediaWatcher::start(Arc::new(move |media| {
                if let Ok(mut guard) = snap.write() {
                    guard.media = media.clone();
                }
                (emit)(OsServiceEvent::MediaChanged(media));
            }))
        };

        Self {
            snapshot,
            on_event,
            _audio: audio_watcher,
            _power: power_watcher,
            _network: network_watcher,
            _ethernet: ethernet_watcher,
            _wifi_acm: wifi_acm_watcher,
            _radio: radio_watcher,
            media: media_watcher,
            bt_nearby_scanner: Mutex::new(None),
        }
    }

    /// Closure convenience wrapper around [`Self::start_with_callback`].
    pub fn start(on_event: impl Fn(OsServiceEvent) + Send + Sync + 'static) -> Self {
        Self::start_with_callback(Arc::new(on_event))
    }

    /// Starts all event-driven OS watchers backed by an unbounded lock-free `mpsc` event channel.
    pub fn start_channel() -> (Self, mpsc::Receiver<OsServiceEvent>) {
        let (tx, rx) = mpsc::channel::<OsServiceEvent>();
        let hub = Self::start_with_callback(Arc::new(move |evt| {
            let _ = tx.send(evt);
        }));
        (hub, rx)
    }

    /// Returns a cloned snapshot of the latest cached OS state without touching COM/WinRT.
    pub fn snapshot(&self) -> SystemStatusSnapshot {
        self.snapshot
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Asynchronously sets the master audio volume percentage (`0..=100`) on the MTA thread pool.
    pub fn set_volume_percent(&self, percent: u8) {
        self.set_volume_scalar(audio_endpoint::percent_to_scalar(percent));
    }

    /// Asynchronously sets the master audio volume scalar (`0.0..=1.0`) on the MTA thread pool
    /// (latest-value-wins coalesced, self-healing endpoint rebind, automatic unmute when positive).
    pub fn set_volume_scalar(&self, scalar: f32) {
        let clamped = if scalar.is_finite() {
            scalar.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let muted = (clamped > 0.0).then_some(false);
        audio_endpoint::request_master_volume_with_mute_async(clamped, muted);
    }

    /// Asynchronously sets the master audio volume scalar (`0.0..=1.0`) and optional mute state
    /// via the coalesced MTA audio writer.
    pub fn set_volume_with_mute(&self, scalar: f32, muted: Option<bool>) {
        audio_endpoint::request_master_volume_with_mute_async(scalar, muted);
    }

    /// Asynchronously sets the master audio mute state on the MTA thread pool.
    pub fn set_muted(&self, muted: bool) {
        audio_endpoint::request_mute_async(muted);
    }

    /// Triggers a single-flight asynchronous refresh of active CoreAudio playback endpoints.
    pub fn refresh_audio_outputs_async(&self) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        let _ = audio_endpoint::enumerate_output_devices_async(move |devices| {
            if let Ok(mut guard) = snap.write() {
                guard.audio_outputs = devices.clone();
            }
            (emit)(OsServiceEvent::AudioOutputsChanged(devices));
        });
    }

    /// Switches the Windows default audio playback endpoint across all 3 roles (`eConsole`,
    /// `eMultimedia`, `eCommunications`) via `IPolicyConfig` on MTA and reconciles both device
    /// list and volume state.
    pub fn set_default_audio_output(&self, device_id: String) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        audio_endpoint::set_default_output_device_async(device_id, move |_ok, devices, vol| {
            if let Ok(mut guard) = snap.write() {
                guard.audio_outputs = devices.clone();
                if let Some(v) = vol {
                    guard.audio = v;
                }
            }
            (emit)(OsServiceEvent::AudioOutputsChanged(devices));
            if let Some(v) = vol {
                (emit)(OsServiceEvent::AudioChanged(v));
            }
        });
    }

    /// Asynchronously toggles the Wi-Fi radio using the two-step unlock (WinRT `Radio` ->
    /// `WlanSetInterface` fallback) on MTA, then reconciles the real network snapshot and list.
    pub fn set_wifi_enabled(&self, enabled: bool) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        wifi::set_wifi_radio_enabled_async(
            enabled,
            Some(Box::new(move |_res, _summary| {
                let net = system_status::read_network_status();
                let list = if net.wifi_radio_on {
                    wifi::list_available_wifi_networks()
                } else {
                    Vec::new()
                };
                if let Ok(mut guard) = snap.write() {
                    guard.network = net.clone();
                    guard.wifi_networks = list.clone();
                }
                (emit)(OsServiceEvent::NetworkChanged(net));
                (emit)(OsServiceEvent::WifiNetworksChanged(list));
            })),
        );
    }

    /// Triggers a single-flight asynchronous physical Ethernet snapshot refresh on MTA.
    pub fn refresh_ethernet_async(&self) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        let _ = ethernet::refresh_ethernet_status_async(move |eth| {
            if let Ok(mut guard) = snap.write() {
                guard.ethernet = eth.clone();
            }
            (emit)(OsServiceEvent::EthernetChanged(eth));
        });
    }

    /// Attempts to toggle a physical Ethernet adapter via `SetIfEntry` on MTA, pushing the
    /// reconciled [`EthernetStatusSnapshot`] on success and forwarding [`EthernetToggleResult`]
    /// to `on_done` (so non-elevated permission errors smoothly expand the Wired floating sheet).
    pub fn set_ethernet_adapter_enabled_async(
        &self,
        interface_index: u32,
        enable: bool,
        on_done: impl FnOnce(EthernetToggleResult) + Send + 'static,
    ) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        ethernet::set_ethernet_adapter_enabled_async(interface_index, enable, move |res| {
            if let EthernetToggleResult::Success(ref eth) = res {
                if let Ok(mut guard) = snap.write() {
                    guard.ethernet = eth.clone();
                }
                (emit)(OsServiceEvent::EthernetChanged(eth.clone()));
            }
            on_done(res);
        });
    }

    /// Triggers ONE on-demand `WlanScan` + immediate cached network-list hydration when the Wi-Fi
    /// floating sheet opens (`WifiAcmEvent::ScanComplete` automatically emits the refreshed list).
    pub fn open_wifi_sheet_scan_async(&self) {
        let _ = wifi::trigger_wifi_scan_once_async();
        self.refresh_wifi_networks_async();
    }

    /// Triggers a single-flight asynchronous Wi-Fi available/known network list refresh on MTA.
    pub fn refresh_wifi_networks_async(&self) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        let _ = wifi::list_available_wifi_networks_async(move |list| {
            if let Ok(mut guard) = snap.write() {
                guard.wifi_networks = list.clone();
            }
            (emit)(OsServiceEvent::WifiNetworksChanged(list));
        });
    }

    /// Connects to a saved Wi-Fi profile asynchronously on MTA and reconciles status afterwards.
    pub fn connect_wifi_saved_async(
        &self,
        profile_name: String,
        adapter_guid: Option<u128>,
        on_done: impl FnOnce(Result<(), String>) + Send + 'static,
    ) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        submit_mta(move || {
            let _com = MtaComGuard::enter();
            let ok = wifi::connect_saved_wifi_profile(&profile_name, adapter_guid);
            let net = system_status::read_network_status();
            let list = wifi::list_available_wifi_networks();
            if let Ok(mut guard) = snap.write() {
                guard.network = net.clone();
                guard.wifi_networks = list.clone();
            }
            (emit)(OsServiceEvent::NetworkChanged(net));
            (emit)(OsServiceEvent::WifiNetworksChanged(list));
            if ok {
                on_done(Ok(()));
            } else {
                on_done(Err(format!("无法连接到“{profile_name}”")));
            }
        });
    }

    /// Adds a personal/open `WLANProfile` (immediately wiping `key_bytes` with `.fill(0)`),
    /// starts `WlanConnect` on MTA, and arms ACM wrong-password auto-deletion.
    pub fn connect_wifi_personal_async(
        &self,
        ssid: String,
        raw_ssid: Vec<u8>,
        security: WifiSecurity,
        mut key_bytes: Vec<u8>,
        adapter_guid: Option<u128>,
        on_done: impl FnOnce(Result<(), String>) + Send + 'static,
    ) {
        let emit = Arc::clone(&self.on_event);
        submit_mta(move || {
            let _com = MtaComGuard::enter();
            let timeout_emit = Arc::clone(&emit);
            let res = wifi::add_and_connect_personal_wifi(
                &ssid,
                &raw_ssid,
                security,
                &mut key_bytes,
                false,
                adapter_guid,
                Some(Arc::new(move |ev| {
                    (timeout_emit)(OsServiceEvent::WifiAcmNotification(ev));
                })),
            );
            wifi::zeroize_bytes(&mut key_bytes);
            on_done(res.map(|_| ()));
        });
    }

    /// Disconnects active Wi-Fi adapters asynchronously on MTA and reconciles status.
    pub fn disconnect_wifi_async(&self) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        submit_mta(move || {
            let _com = MtaComGuard::enter();
            let _ = wifi::disconnect_wifi();
            let net = system_status::read_network_status();
            let list = wifi::list_available_wifi_networks();
            if let Ok(mut guard) = snap.write() {
                guard.network = net.clone();
                guard.wifi_networks = list.clone();
            }
            (emit)(OsServiceEvent::NetworkChanged(net));
            (emit)(OsServiceEvent::WifiNetworksChanged(list));
        });
    }

    /// Asynchronously toggles the Bluetooth radio on MTA, then reconciles Bluetooth status +
    /// batch-enumerated paired devices (short-circuiting when turned off).
    pub fn set_bluetooth_enabled(&self, enabled: bool) {
        if !enabled {
            self.stop_bluetooth_nearby_scan();
        }
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        bluetooth::set_bluetooth_enabled_async(enabled, move |_res, bt_full| {
            commit_bluetooth_devices_snapshot(&snap, &*emit, bt_full, true);
        });
    }

    /// Triggers a single-flight asynchronous Bluetooth paired-device batch refresh on MTA.
    pub fn refresh_bluetooth_devices_async(&self) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        let _ = bluetooth::refresh_bluetooth_snapshot_async(move |bt_full| {
            commit_bluetooth_devices_snapshot(&snap, &*emit, bt_full, true);
        });
    }

    /// Starts on-demand nearby unpaired Bluetooth device scanning (strictly while the Bluetooth
    /// floating sheet is open).
    pub fn start_bluetooth_nearby_scan(&self) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        let scanner = BluetoothNearbyScanner::start(Arc::new(move |nearby| {
            if let Ok(mut guard) = snap.write() {
                guard.bluetooth_nearby = nearby.clone();
            }
            (emit)(OsServiceEvent::BluetoothNearbyChanged(nearby));
        }));
        let mut guard = self
            .bt_nearby_scanner
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *guard = Some(scanner);
    }

    /// Stops any active nearby unpaired Bluetooth device scanner immediately (`0 Hz` idle).
    pub fn stop_bluetooth_nearby_scan(&self) {
        let prev = self
            .bt_nearby_scanner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        drop(prev);
        if let Ok(mut guard) = self.snapshot.write() {
            guard.bluetooth_nearby.clear();
        }
    }

    /// Connects or disconnects a paired Bluetooth audio device via `KSPROPSETID_BtAudio` on MTA.
    pub fn toggle_bluetooth_audio_async(
        &self,
        device_id: String,
        container_id: Option<String>,
        connect: bool,
        on_done: impl FnOnce(Result<(), String>) + Send + 'static,
    ) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        bluetooth::toggle_bluetooth_audio_connection_async(
            device_id,
            container_id,
            connect,
            move |res, bt_full| {
                let bt_basic = BluetoothStatusSnapshot {
                    available: bt_full.available,
                    enabled: bt_full.enabled,
                    radio_name: bt_full.radio_name.clone(),
                };
                if let Ok(mut guard) = snap.write() {
                    guard.bluetooth = bt_basic.clone();
                    guard.bluetooth_devices = bt_full.clone();
                }
                (emit)(OsServiceEvent::BluetoothChanged(bt_basic));
                (emit)(OsServiceEvent::BluetoothDevicesChanged(bt_full));
                on_done(res);
            },
        );
    }

    /// Initiates inline WinRT `PairAsync` pairing for a nearby unpaired Bluetooth device on MTA.
    pub fn pair_bluetooth_device_async(
        &self,
        device_id: String,
        on_pin_prompt: Option<Arc<dyn Fn(String) + Send + Sync>>,
        on_done: impl FnOnce(BluetoothPairOutcome) + Send + 'static,
    ) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        bluetooth::pair_bluetooth_device_async(device_id, on_pin_prompt, move |outcome, bt_full| {
            let bt_basic = BluetoothStatusSnapshot {
                available: bt_full.available,
                enabled: bt_full.enabled,
                radio_name: bt_full.radio_name.clone(),
            };
            if let Ok(mut guard) = snap.write() {
                guard.bluetooth = bt_basic.clone();
                guard.bluetooth_devices = bt_full.clone();
            }
            (emit)(OsServiceEvent::BluetoothChanged(bt_basic));
            (emit)(OsServiceEvent::BluetoothDevicesChanged(bt_full));
            on_done(outcome);
        });
    }

    /// Asynchronously toggles Airplane Mode (Off = all radios off; On->Off = restore only Wi-Fi
    /// & Bluetooth) on MTA and reconciles Bluetooth + Network snapshots.
    pub fn set_airplane_mode(&self, enabled: bool) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        bluetooth::set_airplane_mode_async(enabled, move |bt_full| {
            let bt_basic = BluetoothStatusSnapshot {
                available: bt_full.available,
                enabled: bt_full.enabled,
                radio_name: bt_full.radio_name.clone(),
            };
            let net = system_status::read_network_status();
            if let Ok(mut guard) = snap.write() {
                guard.bluetooth = bt_basic.clone();
                guard.bluetooth_devices = bt_full.clone();
                guard.network = net.clone();
            }
            (emit)(OsServiceEvent::BluetoothChanged(bt_basic));
            (emit)(OsServiceEvent::BluetoothDevicesChanged(bt_full));
            (emit)(OsServiceEvent::NetworkChanged(net));
        });
    }

    /// Asynchronously toggles Windows Night Light via CloudStore binary patch (falling back to
    /// `ms-settings:nightlight` if unrecognized) and reconciles the real registry state.
    pub fn set_night_light_enabled(&self, enabled: bool) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        night_light::set_night_light_enabled_async(enabled, move |reconciled| {
            if let Ok(mut guard) = snap.write() {
                guard.night_light = reconciled;
            }
            (emit)(OsServiceEvent::NightLightChanged(reconciled));
        });
    }

    /// Re-reads Windows Night Light & Energy Saver states on demand (e.g., when Control Center opens).
    pub fn refresh_night_light_and_power_mode_async(&self) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        submit_mta(move || {
            let nl = night_light::read_night_light_enabled();
            let es = power_mode::read_energy_saver_enabled();
            if let Ok(mut guard) = snap.write() {
                guard.night_light = nl;
                guard.energy_saver = es;
            }
            (emit)(OsServiceEvent::NightLightChanged(nl));
            (emit)(OsServiceEvent::EnergySaverChanged(es));
        });
    }

    /// Asynchronously toggles Windows Energy Saver (`PowerSetActiveOverlayScheme`) on MTA and
    /// reconciles the live power mode afterwards.
    pub fn set_energy_saver_enabled(&self, enabled: bool) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        power_mode::set_energy_saver_enabled_async(enabled, move |reconciled| {
            if let Ok(mut guard) = snap.write() {
                guard.energy_saver = reconciled;
            }
            (emit)(OsServiceEvent::EnergySaverChanged(reconciled));
        });
    }

    /// Asynchronously toggles Mobile Hotspot on MTA and reconciles status afterwards.
    pub fn set_hotspot_enabled(&self, enabled: bool) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        hotspot::set_hotspot_enabled_async(enabled, move |_res, hs| {
            if let Ok(mut guard) = snap.write() {
                guard.hotspot = hs.clone();
            }
            (emit)(OsServiceEvent::HotspotChanged(hs));
        });
    }

    /// Triggers a single-flight asynchronous Notification Center refresh on MTA (`UserNotificationListener`
    /// with automatic unpackaged Action Center DB fallback).
    pub fn refresh_notifications_async(&self) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        let _ = notifications::refresh_system_notifications_async(move |notifs| {
            if let Ok(mut guard) = snap.write() {
                guard.notifications = notifs.clone();
            }
            (emit)(OsServiceEvent::NotificationsChanged(notifs));
        });
    }

    /// Dismisses a single notification by `id` asynchronously on MTA and reconciles the list.
    pub fn dismiss_notification_async(&self, id: u32) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        notifications::dismiss_system_notification_async(id, move |notifs| {
            if let Ok(mut guard) = snap.write() {
                guard.notifications = notifs.clone();
            }
            (emit)(OsServiceEvent::NotificationsChanged(notifs));
        });
    }

    /// Dismisses all notifications belonging to `group_key` asynchronously on MTA and reconciles.
    pub fn dismiss_notification_group_async(
        &self,
        group_key: String,
        ids: Vec<u32>,
        max_filetime: i64,
    ) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        notifications::dismiss_system_notification_group_async(
            group_key,
            ids,
            max_filetime,
            move |notifs| {
                if let Ok(mut guard) = snap.write() {
                    guard.notifications = notifs.clone();
                }
                (emit)(OsServiceEvent::NotificationsChanged(notifs));
            },
        );
    }

    /// Clears all currently visible notifications asynchronously on MTA (recording all known IDs
    /// and max FILETIME watermark in `NotificationDismissStore` to prevent any bounce-back).
    pub fn clear_all_notifications_async(&self, current_ids: Vec<u32>, max_filetime: i64) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        notifications::clear_all_system_notifications_async(
            current_ids,
            max_filetime,
            move |notifs| {
                if let Ok(mut guard) = snap.write() {
                    guard.notifications = notifs.clone();
                }
                (emit)(OsServiceEvent::NotificationsChanged(notifs));
            },
        );
    }

    /// Asynchronously toggles play/pause on the active GSMTC session (with 300ms recalibration).
    pub fn media_toggle_play_pause(&self) {
        self.media.toggle_play_pause();
    }

    /// Asynchronously skips to the next track on the active GSMTC session (with 300ms recalibration).
    pub fn media_skip_next(&self) {
        self.media.skip_next();
    }

    /// Asynchronously skips to the previous track on the active GSMTC session (with 300ms recalibration).
    pub fn media_skip_previous(&self) {
        self.media.skip_previous();
    }

    /// Re-reads `HKCU\...\Themes\Personalize` (e.g., on `WM_SETTINGCHANGE("ImmersiveColorSet")`),
    /// updates the cached snapshot, emits [`OsServiceEvent::PersonalizeChanged`], and returns the
    /// fresh [`PersonalizeSnapshot`].
    pub fn refresh_personalize(&self) -> PersonalizeSnapshot {
        let fresh = registry::read_personalize_snapshot();
        if let Ok(mut guard) = self.snapshot.write() {
            guard.personalize = fresh;
        }
        (self.on_event)(OsServiceEvent::PersonalizeChanged(fresh));
        fresh
    }

    /// Triggers an asynchronous UWP/MSIX catalog scan on the MTA thread pool, pushing
    /// [`OsServiceEvent::UwpAppsDiscovered`] when complete.
    pub fn refresh_uwp_apps_async(&self) {
        let emit = Arc::clone(&self.on_event);
        app_discovery::discover_uwp_apps_async(move |apps| {
            (emit)(OsServiceEvent::UwpAppsDiscovered(apps));
        });
    }

    /// Launches a packaged application asynchronously by AUMID via `IApplicationActivationManager`.
    pub fn activate_app_async(&self, aumid: String) {
        app_discovery::activate_application_async(aumid, None);
    }
}

/// Updates cached Bluetooth radio + device state in `snapshot` and emits `BluetoothChanged` and
/// `BluetoothDevicesChanged` consistently across initial hydration and on-demand refreshes.
fn commit_bluetooth_devices_snapshot(
    snapshot: &RwLock<SystemStatusSnapshot>,
    on_event: &dyn Fn(OsServiceEvent),
    bt_full: BluetoothDevicesSnapshot,
    clear_nearby_when_off: bool,
) {
    let bt_basic = BluetoothStatusSnapshot {
        available: bt_full.available,
        enabled: bt_full.enabled,
        radio_name: bt_full.radio_name.clone(),
    };
    if let Ok(mut guard) = snapshot.write() {
        guard.bluetooth = bt_basic.clone();
        guard.bluetooth_devices = bt_full.clone();
        if clear_nearby_when_off && !bt_full.enabled {
            guard.bluetooth_nearby.clear();
        }
    }
    on_event(OsServiceEvent::BluetoothChanged(bt_basic));
    on_event(OsServiceEvent::BluetoothDevicesChanged(bt_full));
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn os_services_hub_channel_starts_emits_initial_events_and_drops_cleanly() {
        let (hub, rx) = OsServicesHub::start_channel();
        let initial_snap = hub.snapshot();
        let refreshed = hub.refresh_personalize();
        assert_eq!(refreshed, initial_snap.personalize);

        // Drain initial events emitted by Personalize + Power + Network + Radio + Media (+ Audio).
        let mut saw_personalize = false;
        let mut saw_power = false;
        let mut saw_network = false;
        let mut saw_bluetooth = false;
        let mut saw_media = false;

        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline
            && !(saw_personalize && saw_power && saw_network && saw_bluetooth && saw_media)
        {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            match rx.recv_timeout(remaining) {
                Ok(OsServiceEvent::PersonalizeChanged(_)) => saw_personalize = true,
                Ok(OsServiceEvent::PowerChanged(_)) => saw_power = true,
                Ok(OsServiceEvent::NetworkChanged(_)) => saw_network = true,
                Ok(OsServiceEvent::BluetoothChanged(_)) => saw_bluetooth = true,
                Ok(OsServiceEvent::MediaChanged(_)) => saw_media = true,
                Ok(
                    OsServiceEvent::AudioChanged(_)
                    | OsServiceEvent::AudioOutputsChanged(_)
                    | OsServiceEvent::EthernetChanged(_)
                    | OsServiceEvent::WifiNetworksChanged(_)
                    | OsServiceEvent::WifiAcmNotification(_)
                    | OsServiceEvent::BluetoothDevicesChanged(_)
                    | OsServiceEvent::BluetoothNearbyChanged(_)
                    | OsServiceEvent::NightLightChanged(_)
                    | OsServiceEvent::EnergySaverChanged(_)
                    | OsServiceEvent::HotspotChanged(_)
                    | OsServiceEvent::NotificationsChanged(_)
                    | OsServiceEvent::UwpAppsDiscovered(_),
                ) => {}
                Err(_) => break,
            }
        }

        assert!(saw_personalize, "hub must emit initial PersonalizeChanged");
        assert!(saw_power, "hub must emit initial PowerChanged");
        assert!(saw_network, "hub must emit initial NetworkChanged");
        assert!(saw_bluetooth, "hub must emit initial BluetoothChanged");
        assert!(saw_media, "hub must emit initial MediaChanged");

        drop(hub);
    }
}

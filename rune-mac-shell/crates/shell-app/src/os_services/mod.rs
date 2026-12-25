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
pub mod hub;
pub mod launch_tx;
pub mod live_window_capture;
pub mod night_light;
pub mod notifications;
pub mod power_meter;
pub mod power_mode;
pub mod raii_handles;
pub mod registry;
pub mod stage_manager;
pub mod system_status;
pub mod thread_pool;
pub mod types;
pub mod version;
pub mod wifi;
pub mod wpn;

#[allow(unused_imports)]
pub use app_activator::{
    ActivationOutcome, AppActivationBackend, AppExemption, AppIdentityKey, AppTargetSpec,
    HiddenWindowCandidate, MIDDLE_CLICK_DEBOUNCE, MULTI_INSTANCE_IM_BLOCKLIST, MainWindowMemory,
    MainWindowRecord, MiddleClickDebounceGuard, PENDING_LAUNCH_DEBOUNCE, PendingLaunchGuard,
    ProcessRecord, ShowWindowCmd, TrayWakeTarget, WindowPlacementInfo,
    activate_or_launch_from_runtime, activate_or_launch_from_runtime_with_tx,
    canonical_app_identity_key, classify_app_exemption, entry_matches_live_tray_icon,
    execute_activate_or_launch, is_excluded_auxiliary_exe, is_multi_instance_im_blocklisted,
    is_safe_hidden_main_window_candidate, is_tray_left_click_non_window_utility,
    is_verified_main_window_hwnd, launch_new_instance_async, launch_new_instance_from_runtime,
    match_running_app_pids, quit_background_resident_app_async,
    resolve_shortcut_target_meta_cached, snapshot_current_session_processes, target_lookup_keys,
};
#[allow(unused_imports)]
pub use app_discovery::{
    ActivationCallback, CatalogCandidate, DecodedRgbaLogo, MergedAppEntry, activate_application,
    activate_application_async, activate_application_with_args, deduplicate_app_catalog,
    discover_uwp_apps_async, discover_uwp_apps_blocking, extract_uwp_logo_on_mta,
    extract_uwp_logo_rgba, extract_uwp_logo_rgba_sized, hydrate_uwp_logos_parallel,
    resolve_uwp_aumid_for_package_family, strip_aumid_prefix,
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
pub use hub::OsServicesHub;
#[allow(unused_imports)]
pub use launch_tx::{
    DEFAULT_LAUNCH_TX_TTL, LaunchPromotionDecision, LaunchTransactionManager, SPLASH_GRACE_WINDOW,
    build_launch_tx_keys,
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
pub use power_meter::{
    PowerMeterSample, flush_power_meter_async, read_power_meter_async, recent_power_meter_sample,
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
    RadioWatcher, SMTC_POST_ACTION_RECALIBRATE_MS, SystemRadioKind, extract_soda_cover_palette,
    friendly_media_app_name, read_bluetooth_status_blocking, read_network_status, read_power_status,
    read_wifi_radio_enabled_on_mta, set_radio_enabled, set_radio_enabled_with_callback, skip_next,
    skip_previous, toggle_play_pause,
};
#[allow(unused_imports)]
pub use thread_pool::{
    MtaComGuard, SingleFlightGuard, StaticSingleFlightGuard, ensure_mta_com, for_each_iter_mta,
    for_each_mta, for_each_mut_mta, submit_mta, submit_mta_single_flight,
};
#[allow(unused_imports)]
pub use types::{
    AppLaunchEntry, AudioVolumeEvent, BluetoothStatusSnapshot, MediaPlaybackSnapshot,
    NetworkStatusSnapshot, OsServiceEvent, PersonalizeSnapshot, PowerStatusSnapshot,
    SystemStatusSnapshot,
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

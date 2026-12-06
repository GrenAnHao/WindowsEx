//! Core `ShellRuntime` definition, initialization, settings/motion hot-reload, foreground
//! tracking, own-HWND registry, and OS services / UWP catalog integration.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock};
use std::time::{Duration, SystemTime};

use rune::AppHandle;
use shell_compositor::{DockDragCaptureHandle, InteractiveHitRegions};
use shell_ui::{
    AppsLauncherState, DockItemState, DockState, MenuBarState, MotionConfig, PopoverState,
    SpotlightState, ToastBannerState, UiLocale,
};
use shell_win32::tray::TrayLayoutStore;
use shell_win32::{
    AboutPcInfo, ActionCenterToast, AppsRecentStore, BadgeSeenStore, DirChangeWatcher,
    DisplayDescriptor, DockAppEntry, DockEdge, DockSnapshot, IconOverrideStore, MediaStatus,
    MenuSessionFsm, MonitorMetrics, MonitorTopology, MonitorWindowMode, PinStore, RecentAppStore,
    RecycleBinStatus, ShellSettingsStore, SpotlightEntry, SpotlightIndexer, SystemStatus,
    TrayIconEntry, TrayProxyMode, TrayScreenRectMap, WifiStatus, are_desktop_icons_visible,
    decode_settings_json, format_macos_datetime_localized, get_about_pc_summary,
    get_foreground_info, initial_recycle_bin_status, is_manageable_foreground_window,
    query_recycle_bin, query_system_min_animate, query_system_reduce_motion,
    query_system_reduce_transparency,
};

use crate::layout::ShellWindowLayout;

use super::dock::{DockLiveHitSnapshot, DockPressSnapshot, DockWindowSeqTracker};
use super::icons::{UiIconStore, merge_shortcut_and_uwp_entries};
use super::menubar::VolumeOverrideTracker;
use super::monitors::WorkAreaTopologySig;
use super::overlays::WindowFanHoverMachine;
use super::tray::{TrayClickNotifyFn, TrayLocalLayoutSyncFn, TrayUiSlotSig};

/// Callback hook invoked to ask `WindowTracker` to reload pins & refresh the Dock immediately.
pub type RefreshTrackerFn = Arc<dyn Fn(bool) + Send + Sync>;
/// Zero-arg callback hook used to wake sleeping `0 FPS` Win32 surfaces or trigger immediate tray rescans.
pub type SurfaceWakeFn = Arc<dyn Fn() + Send + Sync>;
/// Callback synchronizing `DockCompositorState::set_auto_hidden` when Auto-Hide is toggled at runtime.
pub type DockAutoHideSyncFn = Arc<dyn Fn(bool) + Send + Sync>;

/// Returns the default persistent path `%APPDATA%\rune-mac-shell\motion_config.json`.
pub fn default_motion_config_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA")
        .filter(|v| !v.is_empty())
        .map(|appdata| PathBuf::from(appdata).join("rune-mac-shell").join("motion_config.json"))
}

/// Loads [`MotionConfig`] from `path` if it exists; when absent and `write_if_missing` is `true`,
/// creates parent directories and writes default JSON cleanly.
pub fn load_or_init_motion_config_at(
    path: Option<&Path>,
    write_if_missing: bool,
) -> (MotionConfig, Option<SystemTime>) {
    let Some(p) = path else {
        return (MotionConfig::default(), None);
    };
    match fs::read_to_string(p) {
        Ok(raw) => {
            let mtime = fs::metadata(p).ok().and_then(|m| m.modified().ok());
            match MotionConfig::load_from_json_str(&raw) {
                Ok(cfg) => (cfg, mtime),
                Err(err) => {
                    eprintln!(
                        "[shell-app] invalid motion_config.json ({}): {err}; using defaults",
                        p.display()
                    );
                    (MotionConfig::default(), mtime)
                }
            }
        }
        Err(_) => {
            let cfg = MotionConfig::default();
            if write_if_missing {
                let mtime = persist_motion_config_at(Some(p), &cfg);
                return (cfg, mtime);
            }
            (cfg, None)
        }
    }
}

/// Writes `cfg` to `path` cleanly and returns the resulting file mtime (if readable).
pub fn persist_motion_config_at(path: Option<&Path>, cfg: &MotionConfig) -> Option<SystemTime> {
    let p = path?;
    if let Some(parent) = p.parent() {
        let _ = fs::create_dir_all(parent);
    }
    match cfg.to_json_string_pretty() {
        Ok(json) => {
            if let Err(err) = fs::write(p, json) {
                eprintln!("[shell-app] write motion_config.json failed ({}): {err}", p.display());
            }
        }
        Err(err) => eprintln!("[shell-app] serialize MotionConfig failed: {err}"),
    }
    fs::metadata(p).ok().and_then(|m| m.modified().ok())
}


/// Callback invoked when live Dock preference changes (`dock_icon_size_dip`, `dock_magnify_percent`,
/// `downloads_stack`, `show_recents`) require reconfiguring the Dock Win32 HWND / `HostBackdrop`.
pub type DockLayoutReconfigureFn = Arc<dyn Fn(ShellWindowLayout) + Send + Sync>;


/// Pure predicate determining whether window minimize/restore animations are disabled.
///
/// Returns `true` whenever **any** of the following conditions holds:
/// 1. Shell-side configuration disabled window animations (`!genie_enabled`,
///    `reduce_motion_override == Some(true)`, or `effective_reduce_motion`),
/// 2. Windows `SPI_GETCLIENTAREAANIMATION` is `false` (`!os_client_area_animation`),
/// 3. Windows `SPI_GETANIMATION` has `ANIMATIONINFO.iMinAnimate == 0` (`!os_min_animate`).
#[inline]
pub const fn compute_window_animations_disabled(
    genie_enabled: bool,
    reduce_motion_override: Option<bool>,
    effective_reduce_motion: bool,
    os_client_area_animation: bool,
    os_min_animate: bool,
) -> bool {
    !genie_enabled
        || matches!(reduce_motion_override, Some(true))
        || effective_reduce_motion
        || !os_client_area_animation
        || !os_min_animate
}


pub(super) type PendingDockUiItems = (Option<ShellWindowLayout>, Vec<DockItemState>, Vec<String>);
pub(super) type AppsLauncherToggleFn = Arc<dyn Fn(Option<MonitorMetrics>) + Send + Sync>;
pub(super) type SecondaryMenuBarHandleEntry = (AppHandle<MenuBarState>, SurfaceWakeFn, isize);

/// Shared runtime hub connecting all Rune shell windows (`menubar` + per-monitor secondary
/// MenuBars, singleton migrating `dock`, `popover`, `spotlight`, `apps_launcher`, `volume_hud`)
/// and Win32 backend services.
pub struct ShellRuntime {
    pub(super) layout: RwLock<ShellWindowLayout>,
    pub(super) monitor_topology: RwLock<MonitorTopology>,
    pub(super) primary_monitor_id: AtomicIsize,
    pub(super) active_dock_monitor: AtomicIsize,
    pub(super) active_focus_monitor: AtomicIsize,
    pub(super) active_dock_layout: RwLock<ShellWindowLayout>,
    pub(super) fullscreen_monitors: RwLock<Vec<isize>>,
    pub(super) monitor_window_modes: RwLock<HashMap<isize, MonitorWindowMode>>,
    pub(super) post_frame0_handoff_done: AtomicBool,
    pub(super) enforce_menubar_workarea: AtomicBool,
    pub(super) hide_native_taskbars: AtomicBool,
    pub(super) workarea_topology_epoch: AtomicU64,
    pub(super) last_applied_workarea_sig: Mutex<Option<WorkAreaTopologySig>>,
    pub(crate) workarea_setup_in_flight: AtomicBool,
    pub(crate) workarea_setup_dirty: AtomicBool,
    pub(super) workarea_stop_flag: Mutex<Option<Arc<AtomicBool>>>,
    pub(super) workarea_setup_thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    pub(super) shell_quitting: Arc<AtomicBool>,
    pub is_headless: bool,
    pub icon_store: Arc<UiIconStore>,

    pub menubar_handle: AppHandle<MenuBarState>,
    pub dock_handle: AppHandle<DockState>,
    pub popover_handle: AppHandle<PopoverState>,
    pub spotlight_handle: AppHandle<SpotlightState>,

    pub dock_entries: RwLock<Vec<DockAppEntry>>,
    pub tray_entries: RwLock<Vec<TrayIconEntry>>,
    pub tray_screen_rects: RwLock<TrayScreenRectMap>,
    pub(super) tray_tracker_rects: Mutex<Option<Arc<RwLock<TrayScreenRectMap>>>>,
    pub tray_layout_store: Mutex<TrayLayoutStore>,
    pub pin_store: Mutex<PinStore>,
    pub recent_store: Mutex<RecentAppStore>,
    pub icon_override_store: Mutex<IconOverrideStore>,
    pub apps_recent_store: Mutex<AppsRecentStore>,
    pub settings_store: Mutex<ShellSettingsStore>,
    pub spotlight_indexer: Option<SpotlightIndexer>,
    pub(super) apps_launcher_handle: Mutex<Option<AppHandle<AppsLauncherState>>>,
    pub(super) apps_launcher_toggle_cb: Mutex<Option<AppsLauncherToggleFn>>,
    pub(super) toast_banner_handle: Mutex<Option<AppHandle<ToastBannerState>>>,
    pub(super) wpn_notifications: RwLock<HashMap<u32, crate::os_services::wpn::WpnNotification>>,
    pub(super) wpn_user_originally_disabled: AtomicBool,
    pub(super) secondary_menubar_handles: RwLock<HashMap<isize, SecondaryMenuBarHandleEntry>>,
    pub(super) multi_monitor_reconcile_due_ms: AtomicU64,
    pub(super) raw_mouse_dy_handle: Mutex<Option<Arc<AtomicI32>>>,
    pub(super) raw_mouse_abs_handle: Mutex<Option<Arc<AtomicBool>>>,
    pub(super) window_fan_machine: Mutex<WindowFanHoverMachine>,
    pub(super) fan_request_id: AtomicU64,
    pub(super) raw_tracker_apps: RwLock<Vec<DockAppEntry>>,
    pub(super) prev_unpinned_running: Mutex<HashMap<String, DockAppEntry>>,

    pub last_system_status: RwLock<SystemStatus>,
    pub last_media_status: RwLock<MediaStatus>,
    pub last_recycle_status: RwLock<RecycleBinStatus>,
    pub last_wifi_status: RwLock<WifiStatus>,
    pub last_network_status: RwLock<crate::os_services::NetworkStatusSnapshot>,
    pub last_ethernet_status: RwLock<crate::os_services::EthernetStatusSnapshot>,
    pub last_wifi_networks: RwLock<Vec<crate::os_services::WifiNetworkEntry>>,
    pub last_wifi_radio_on: AtomicBool,
    pub last_bluetooth_status: RwLock<crate::os_services::BluetoothStatusSnapshot>,
    pub last_bluetooth_devices: RwLock<crate::os_services::BluetoothDevicesSnapshot>,
    pub last_bluetooth_nearby: RwLock<Vec<crate::os_services::BluetoothDeviceEntry>>,
    pub cc_wifi_scanning: AtomicBool,
    pub cc_bt_scanning_nearby: AtomicBool,
    pub cc_wifi_connecting_ssid: RwLock<Option<String>>,
    pub cc_wifi_status_error: RwLock<Option<String>>,
    pub cc_wired_permission_hint: RwLock<Option<String>>,
    pub cc_bt_status_hint: RwLock<Option<String>>,
    pub cc_bt_connecting_ids: RwLock<HashSet<String>>,
    pub last_audio_outputs: RwLock<Vec<crate::os_services::AudioOutputDevice>>,
    pub last_night_light: RwLock<Option<bool>>,
    pub last_energy_saver: RwLock<Option<bool>>,
    pub last_hotspot: RwLock<crate::os_services::HotspotStatusSnapshot>,
    pub last_notifications: RwLock<crate::os_services::SystemNotificationsSnapshot>,
    pub nc_expanded_groups: RwLock<Vec<String>>,
    pub(super) nc_icon_warm_busy: AtomicBool,
    pub last_media_playback: RwLock<crate::os_services::MediaPlaybackSnapshot>,
    pub last_personalize: RwLock<crate::os_services::PersonalizeSnapshot>,
    pub discovered_uwp_apps: RwLock<Vec<crate::os_services::AppLaunchEntry>>,
    pub(super) uwp_discovery_started: AtomicBool,
    pub(super) os_services_hub: Mutex<Option<Arc<crate::os_services::OsServicesHub>>>,
    pub last_brightness: AtomicU8,
    pub cc_sound_outputs_expanded: AtomicBool,
    pub cc_active_hmonitor: AtomicIsize,

    /// Currently focused real external (non-shell) foreground HWND (`0` when Desktop/taskbar focused).
    pub active_foreground_hwnd: AtomicIsize,
    /// Last known real external (non-shell) foreground HWND (kept separately from Desktop focus).
    pub last_target_hwnd: AtomicIsize,
    /// Live top MenuBar window `HWND` (registered on window creation).
    pub menubar_hwnd: AtomicIsize,
    /// Live bottom Dock window `HWND` (registered on window creation).
    pub dock_hwnd: AtomicIsize,
    /// Set of our own 4 shell window HWNDs so we never treat our own overlays as target windows.
    pub(super) own_hwnds: Mutex<HashSet<isize>>,

    /// Active UI locale (`true` = `ZhCn`, `false` = `EnUs`).
    pub(super) locale_is_zh: AtomicBool,
    /// Always Auto-Hide preference (persisted in `ShellSettingsStore`) and live Dock dodge/peek state.
    pub dock_auto_hide_enabled: AtomicBool,
    pub dock_currently_hidden: AtomicBool,
    /// Live read-only Smart Dodge state (`true` when a primary-monitor window is maximized,
    /// fullscreen, or overlaps the resting bottom Dock safe zone).
    pub dock_dodge_active: AtomicBool,
    /// Live Bottom-Edge Peek state (`true` while cursor dwell or open Dock popover holds Dock up).
    pub dock_peek_active: AtomicBool,
    /// Lock-free popover open indicators synced by `PopoverController`.
    #[allow(dead_code)]
    pub popover_open: AtomicBool,
    pub dock_popover_open: AtomicBool,
    pub is_control_center_open: Arc<AtomicBool>,
    pub is_network_menu_open: AtomicBool,
    pub is_notification_center_open: AtomicBool,
    /// Monotonic deadline (ms) for debounced tray-tooltip GPU release (`0` = none scheduled).
    pub tooltip_release_deadline_ms: AtomicU64,
    /// Shared lock-free Dock hit regions read directly by `WM_NCHITTEST` and the autohide poller.
    pub dock_hit_regions: InteractiveHitRegions,
    pub(super) dock_window_pos_x_px: AtomicI32,
    pub(super) dock_window_pos_y_px: AtomicI32,
    pub(super) dock_anim_x_min_bits: AtomicU32,
    pub(super) dock_anim_x_max_bits: AtomicU32,
    pub(super) dock_anim_valid: AtomicBool,
    pub(super) dock_click_through_applied: AtomicBool,
    /// Coalescing flags preventing background threads from flooding Rune's `WakeEvent::App`.
    pub status_ui_pending: AtomicBool,
    pub cc_ui_pending: AtomicBool,
    pub dock_ui_pending: AtomicBool,
    pub tooltip_release_ui_pending: AtomicBool,
    pub(super) media_refresh_requested: AtomicBool,
    pub(super) status_wake: Arc<(Mutex<bool>, Condvar)>,
    pub(super) pending_ui_dock_items: Mutex<Option<PendingDockUiItems>>,
    pub(super) last_tray_ui_sig: Mutex<Option<Vec<TrayUiSlotSig>>>,
    pub(super) about_pc_cache: OnceLock<AboutPcInfo>,
    /// Live fullscreen suspension state (`true` while MenuBar + Dock are hidden for fullscreen).
    pub fullscreen_active: AtomicBool,
    /// Live desktop icon visibility state.
    pub desktop_icons_visible: AtomicBool,
    /// Signaled by `WindowTracker` on foreground/window transitions to wake an immediate read-only
    /// Smart Dodge re-evaluation on the next 20ms poller tick.
    pub(super) window_event_dirty: AtomicBool,
    /// Signaled on `WM_DPICHANGED`/`WM_DISPLAYCHANGE` so the poller wakes an immediate display
    /// relayout and runs a short burst check to catch late per-window DPI arrivals.
    pub(super) display_dirty: AtomicBool,

    pub(super) tracker_refresh_cb: Mutex<Option<RefreshTrackerFn>>,
    pub(super) tray_refresh_cb: Mutex<Option<SurfaceWakeFn>>,
    pub(super) tray_local_layout_sync_cb: Mutex<Option<TrayLocalLayoutSyncFn>>,
    pub(super) tray_click_notify_cb: Mutex<Option<TrayClickNotifyFn>>,
    pub(super) dock_wake_cb: Mutex<Option<SurfaceWakeFn>>,
    pub(super) menubar_wake_cb: Mutex<Option<SurfaceWakeFn>>,
    pub(super) recycle_bin_change_cb: Mutex<Option<SurfaceWakeFn>>,
    pub(super) dock_autohide_cb: Mutex<Option<DockAutoHideSyncFn>>,
    pub(super) dock_layout_reconfigure_cb: Mutex<Option<DockLayoutReconfigureFn>>,

    /// 3-tier `MotionConfig` (`%APPDATA%\rune-mac-shell\motion_config.json`) + event-driven
    /// directory change watcher (zero `fs::metadata` I/O while idle), shared with `settings.json`.
    pub(super) motion_config: RwLock<MotionConfig>,
    pub(super) motion_config_mtime: Mutex<Option<SystemTime>>,
    pub(super) settings_file_mtime: Mutex<Option<SystemTime>>,
    pub(super) motion_config_watcher: Mutex<Option<DirChangeWatcher>>,
    pub(super) motion_config_watcher_inited: AtomicBool,
    pub(super) show_recents: AtomicBool,
    pub(super) downloads_stack: AtomicBool,
    pub(super) downloads_folder: RwLock<Option<String>>,
    pub(super) icon_tiles: AtomicBool,
    pub(super) show_apps_launcher: AtomicBool,
    pub(super) separate_spaces: AtomicBool,
    pub(super) dock_position: RwLock<DockEdge>,
    pub(super) dock_icon_size_dip: AtomicU32,
    pub(super) dock_magnify_percent: AtomicU32,
    pub(super) use_dark_running_dots: AtomicBool,
    pub(super) menubar_light_wallpaper: AtomicBool,
    pub(super) flash_debounce_ms: Mutex<HashMap<String, u64>>,
    pub(super) dock_attention_peek_until_ms: AtomicU64,
    pub(super) os_reduce_motion: AtomicBool,
    pub(super) os_min_animate: AtomicBool,
    pub(super) effective_reduce_motion: AtomicBool,
    pub(super) window_animations_disabled: Arc<AtomicBool>,
    pub(super) os_reduce_transparency: AtomicBool,
    pub do_not_disturb: AtomicBool,
    pub dodge_maximized_enabled: AtomicBool,
    pub option_alt_held: AtomicBool,
    pub popover_hwnd: AtomicIsize,
    pub volume_hud_hwnd: AtomicIsize,
    pub menubar_popover_open: AtomicBool,
    pub(super) dock_long_press_consumed: AtomicBool,
    pub(super) dock_drag_capture_handle: Mutex<Option<DockDragCaptureHandle>>,
    pub(super) dock_drag_active: AtomicBool,
    pub(super) dock_drag_click_suppressed: AtomicBool,
    pub(super) dock_pill_height_dip_bits: Arc<AtomicU32>,
    pub(super) dock_live_hit: Arc<RwLock<Option<DockLiveHitSnapshot>>>,
    pub(super) pending_bounce_apps: Mutex<HashSet<String>>,
    pub(super) window_seq_tracker: Mutex<DockWindowSeqTracker>,
    pub(super) menu_session: Mutex<MenuSessionFsm>,
    pub(super) volume_override: Mutex<VolumeOverrideTracker>,
    pub(super) badge_seen: Mutex<BadgeSeenStore>,
    pub(super) latest_toasts: RwLock<Vec<ActionCenterToast>>,
    pub(super) dock_badges_enabled: AtomicBool,
    pub(super) tray_proxy_on_demand: AtomicBool,
    pub(super) genie_enabled: AtomicBool,
    pub(super) genie_client_slot: Mutex<Option<crate::genie_actor::GenieActorClient>>,
    pub(super) last_dock_activated_app: Mutex<Option<String>>,
    pub(super) pending_dock_press: Mutex<Option<DockPressSnapshot>>,
    pub(super) last_known_main_windows:
        RwLock<crate::os_services::app_activator::MainWindowMemory>,
    pub(super) pending_launch_guard:
        Mutex<crate::os_services::app_activator::PendingLaunchGuard>,
    pub(super) tray_single_click_hijacked: Mutex<HashSet<String>>,
    pub(super) middle_click_debounce:
        Mutex<crate::os_services::app_activator::MiddleClickDebounceGuard>,
    pub(super) dock_hide_progress_bits: AtomicU32,
    pub(super) home_indicator_hwnds: RwLock<HashMap<isize, isize>>,
    pub(super) last_cursor_sample_valid: AtomicBool,
    pub(super) last_cursor_sample_x: AtomicI32,
    pub(super) last_cursor_sample_y: AtomicI32,
    pub(super) last_cursor_sample_ms: AtomicU64,
    pub(super) pending_home_indicator_wake: Mutex<Option<HomeIndicatorWakeRequest>>,
    pub(super) autohide_wake: Arc<(Mutex<bool>, Condvar)>,
}


impl ShellRuntime {
    #[allow(clippy::too_many_arguments)]
    #[allow(clippy::too_many_lines)]
    pub fn new(
        layout: ShellWindowLayout,
        is_headless: bool,
        icon_store: Arc<UiIconStore>,
        menubar_handle: AppHandle<MenuBarState>,
        dock_handle: AppHandle<DockState>,
        popover_handle: AppHandle<PopoverState>,
        spotlight_handle: AppHandle<SpotlightState>,
        initial_entries: Vec<DockAppEntry>,
        pin_store: PinStore,
        settings_store: ShellSettingsStore,
        initial_locale: UiLocale,
        initial_dock_auto_hide: bool,
        spotlight_indexer: Option<SpotlightIndexer>,
    ) -> Self {
        let is_zh = initial_locale == UiLocale::ZhCn;
        // Zero synchronous Win32/COM/Wlan/LCD/SHQueryRecycleBinW calls during `ShellRuntime::new`
        // so MenuBar & Dock Frame 0 render immediately (`< 500ms` cold-start budget). Live values
        // are populated asynchronously by background services right after Dock Frame 0 presents.
        let initial_fg = 0isize;
        let initial_status = SystemStatus {
            battery_percent: None,
            is_charging: false,
            has_battery: false,
            volume_percent: None,
            is_muted: false,
            memory_load_percent: 0,
            memory_used_mb: 0,
            memory_total_mb: 0,
            cpu_usage_percent: None,
            formatted_datetime: format_macos_datetime_localized(is_zh),
        };
        let initial_recycle = initial_recycle_bin_status();
        let desktop_visible = true;
        let normalized_settings = settings_store.settings().clone().normalized();
        let dodge_maximized = normalized_settings.dodge_maximized;
        let tray_proxy_on_demand = normalized_settings.tray_proxy_on_demand;
        let dock_badges_enabled = normalized_settings.dock_badges_enabled;
        let genie_enabled = normalized_settings.genie_enabled;
        let show_recents = normalized_settings.show_recents;
        let downloads_stack = normalized_settings.downloads_stack;
        let downloads_folder = normalized_settings.downloads_folder.clone();
        let icon_tiles = normalized_settings.icon_tiles;
        let show_apps_launcher = normalized_settings.show_apps_launcher;
        let separate_spaces = normalized_settings.separate_spaces;
        let dock_position = normalized_settings.dock_position;
        let dock_icon_size_dip = normalized_settings.dock_icon_size_dip;
        let dock_magnify_percent = normalized_settings.dock_magnify_percent;
        let init_mon_metrics = MonitorMetrics::from_raw(
            layout.monitor_origin.0,
            layout.monitor_origin.1,
            layout.monitor_origin.0 + layout.monitor_size_px.0 as i32,
            layout.monitor_origin.1 + layout.monitor_size_px.1 as i32,
            (layout.scale * 96.0).round() as u32,
        );
        let initial_topology = MonitorTopology::from_descriptors(vec![DisplayDescriptor {
            hmonitor: 0,
            is_primary: true,
            metrics: init_mon_metrics,
        }]);
        let settings_mtime = if is_headless {
            None
        } else {
            fs::metadata(settings_store.path())
                .ok()
                .and_then(|m| m.modified().ok())
        };
        let recent_store = if is_headless {
            let p = std::env::temp_dir().join(format!(
                "rune_shell_headless_recents_{}.json",
                std::process::id()
            ));
            RecentAppStore::load_or_empty_at(p)
        } else {
            RecentAppStore::load_or_empty()
        };
        let icon_override_store = if is_headless {
            let p = std::env::temp_dir().join(format!(
                "rune_shell_headless_icon_overrides_{}.json",
                std::process::id()
            ));
            IconOverrideStore::load_or_empty_at(p)
        } else {
            IconOverrideStore::load_or_empty()
        };
        let tray_layout_store = if is_headless {
            let p = std::env::temp_dir().join(format!(
                "rune_shell_headless_tray_layout_{}.json",
                std::process::id()
            ));
            TrayLayoutStore::load_at(p)
        } else {
            TrayLayoutStore::load_default()
        };
        let apps_recent_store = if is_headless {
            let p = std::env::temp_dir().join(format!(
                "rune_shell_headless_apps_recent_{}.json",
                std::process::id()
            ));
            AppsRecentStore::load_or_empty_at(p)
        } else {
            AppsRecentStore::load_or_empty()
        };
        let initial_raw_apps: Vec<DockAppEntry> = initial_entries
            .iter()
            .filter(|e| e.is_pinned || e.is_running)
            .cloned()
            .collect();
        let initial_unpinned_running: HashMap<String, DockAppEntry> = initial_entries
            .iter()
            .filter(|e| !e.is_pinned && e.is_running)
            .map(|e| (e.app_id.trim().to_ascii_lowercase(), e.clone()))
            .collect();
        let badge_seen = if is_headless {
            BadgeSeenStore::default()
        } else {
            BadgeSeenStore::load_or_init()
        };
        let (motion_cfg, motion_mtime) =
            load_or_init_motion_config_at(default_motion_config_path().as_deref(), !is_headless);
        let os_reduce_motion = query_system_reduce_motion();
        let os_min_animate = query_system_min_animate();
        let effective_reduce_motion = motion_cfg.resolve_effective_reduce_motion(os_reduce_motion);
        let window_animations_disabled = compute_window_animations_disabled(
            genie_enabled,
            motion_cfg.reduce_motion_override,
            effective_reduce_motion,
            !os_reduce_motion,
            os_min_animate,
        );
        let initial_personalize = if is_headless {
            crate::os_services::PersonalizeSnapshot::default()
        } else {
            crate::os_services::registry::read_personalize_snapshot()
        };
        let os_reduce_transparency = if is_headless {
            false
        } else {
            !initial_personalize.enable_transparency || query_system_reduce_transparency()
        };

        if let Some(ref idx) = spotlight_indexer {
            idx.set_locale_is_zh(is_zh);
        }

        // Populated asynchronously after Dock Frame 0 (`WlanOpenHandle` & `\\.\LCD` must never run
        // synchronously on the Frame-0 critical path).
        let initial_wifi = WifiStatus::default();
        let initial_brightness = u8::MAX;

        let dock_pos_x = layout.dock_pos_px.0;
        let dock_pos_y = layout.dock_pos_px.1;
        let initial_dock_pill_h_bits = layout.current_dock_pill_height_dip().to_bits();

        Self {
            layout: RwLock::new(layout),
            monitor_topology: RwLock::new(initial_topology),
            primary_monitor_id: AtomicIsize::new(0),
            active_dock_monitor: AtomicIsize::new(0),
            active_focus_monitor: AtomicIsize::new(0),
            active_dock_layout: RwLock::new(layout),
            fullscreen_monitors: RwLock::new(Vec::new()),
            monitor_window_modes: RwLock::new(HashMap::new()),
            post_frame0_handoff_done: AtomicBool::new(false),
            enforce_menubar_workarea: AtomicBool::new(false),
            hide_native_taskbars: AtomicBool::new(false),
            workarea_topology_epoch: AtomicU64::new(0),
            last_applied_workarea_sig: Mutex::new(None),
            workarea_setup_in_flight: AtomicBool::new(false),
            workarea_setup_dirty: AtomicBool::new(false),
            workarea_stop_flag: Mutex::new(None),
            workarea_setup_thread: Mutex::new(None),
            shell_quitting: Arc::new(AtomicBool::new(false)),
            is_headless,
            icon_store,
            menubar_handle,
            dock_handle,
            popover_handle,
            spotlight_handle,
            dock_entries: RwLock::new(initial_entries),
            tray_entries: RwLock::new(Vec::new()),
            tray_screen_rects: RwLock::new(TrayScreenRectMap::default()),
            tray_tracker_rects: Mutex::new(None),
            tray_layout_store: Mutex::new(tray_layout_store),
            pin_store: Mutex::new(pin_store),
            recent_store: Mutex::new(recent_store),
            icon_override_store: Mutex::new(icon_override_store),
            apps_recent_store: Mutex::new(apps_recent_store),
            settings_store: Mutex::new(settings_store),
            spotlight_indexer,
            apps_launcher_handle: Mutex::new(None),
            apps_launcher_toggle_cb: Mutex::new(None),
            toast_banner_handle: Mutex::new(None),
            wpn_notifications: RwLock::new(HashMap::new()),
            wpn_user_originally_disabled: AtomicBool::new(false),
            secondary_menubar_handles: RwLock::new(HashMap::new()),
            multi_monitor_reconcile_due_ms: AtomicU64::new(0),
            raw_mouse_dy_handle: Mutex::new(None),
            raw_mouse_abs_handle: Mutex::new(None),
            window_fan_machine: Mutex::new(WindowFanHoverMachine::new()),
            fan_request_id: AtomicU64::new(0),
            raw_tracker_apps: RwLock::new(initial_raw_apps),
            prev_unpinned_running: Mutex::new(initial_unpinned_running),
            last_system_status: RwLock::new(initial_status),
            last_media_status: RwLock::new(MediaStatus::default()),
            last_recycle_status: RwLock::new(initial_recycle),
            last_wifi_status: RwLock::new(initial_wifi),
            last_network_status: RwLock::new(crate::os_services::NetworkStatusSnapshot::default()),
            last_ethernet_status: RwLock::new(
                crate::os_services::EthernetStatusSnapshot::default(),
            ),
            last_wifi_networks: RwLock::new(Vec::new()),
            last_wifi_radio_on: AtomicBool::new(false),
            last_bluetooth_status: RwLock::new(
                crate::os_services::BluetoothStatusSnapshot::default(),
            ),
            last_bluetooth_devices: RwLock::new(
                crate::os_services::BluetoothDevicesSnapshot::default(),
            ),
            last_bluetooth_nearby: RwLock::new(Vec::new()),
            cc_wifi_scanning: AtomicBool::new(false),
            cc_bt_scanning_nearby: AtomicBool::new(false),
            cc_wifi_connecting_ssid: RwLock::new(None),
            cc_wifi_status_error: RwLock::new(None),
            cc_wired_permission_hint: RwLock::new(None),
            cc_bt_status_hint: RwLock::new(None),
            cc_bt_connecting_ids: RwLock::new(HashSet::new()),
            last_audio_outputs: RwLock::new(Vec::new()),
            last_night_light: RwLock::new(None),
            last_energy_saver: RwLock::new(None),
            last_hotspot: RwLock::new(crate::os_services::HotspotStatusSnapshot::default()),
            last_notifications: RwLock::new(
                crate::os_services::SystemNotificationsSnapshot::default(),
            ),
            nc_expanded_groups: RwLock::new(Vec::new()),
            nc_icon_warm_busy: AtomicBool::new(false),
            last_media_playback: RwLock::new(crate::os_services::MediaPlaybackSnapshot::default()),
            last_personalize: RwLock::new(initial_personalize),
            discovered_uwp_apps: RwLock::new(Vec::new()),
            uwp_discovery_started: AtomicBool::new(false),
            os_services_hub: Mutex::new(None),
            last_brightness: AtomicU8::new(initial_brightness),
            cc_sound_outputs_expanded: AtomicBool::new(false),
            cc_active_hmonitor: AtomicIsize::new(0),
            active_foreground_hwnd: AtomicIsize::new(initial_fg),
            last_target_hwnd: AtomicIsize::new(initial_fg),
            menubar_hwnd: AtomicIsize::new(0),
            dock_hwnd: AtomicIsize::new(0),
            own_hwnds: Mutex::new(HashSet::new()),
            locale_is_zh: AtomicBool::new(is_zh),
            dock_auto_hide_enabled: AtomicBool::new(initial_dock_auto_hide),
            dock_currently_hidden: AtomicBool::new(false),
            dock_dodge_active: AtomicBool::new(false),
            dock_peek_active: AtomicBool::new(false),
            popover_open: AtomicBool::new(false),
            dock_popover_open: AtomicBool::new(false),
            is_control_center_open: Arc::new(AtomicBool::new(false)),
            is_network_menu_open: AtomicBool::new(false),
            is_notification_center_open: AtomicBool::new(false),
            tooltip_release_deadline_ms: AtomicU64::new(0),
            dock_hit_regions: InteractiveHitRegions::new(),
            dock_window_pos_x_px: AtomicI32::new(dock_pos_x),
            dock_window_pos_y_px: AtomicI32::new(dock_pos_y),
            dock_anim_x_min_bits: AtomicU32::new(0),
            dock_anim_x_max_bits: AtomicU32::new(0),
            dock_anim_valid: AtomicBool::new(false),
            dock_click_through_applied: AtomicBool::new(false),
            status_ui_pending: AtomicBool::new(false),
            cc_ui_pending: AtomicBool::new(false),
            dock_ui_pending: AtomicBool::new(false),
            tooltip_release_ui_pending: AtomicBool::new(false),
            media_refresh_requested: AtomicBool::new(false),
            status_wake: Arc::new((Mutex::new(false), Condvar::new())),
            pending_ui_dock_items: Mutex::new(None),
            last_tray_ui_sig: Mutex::new(None),
            about_pc_cache: OnceLock::new(),
            fullscreen_active: AtomicBool::new(false),
            desktop_icons_visible: AtomicBool::new(desktop_visible),
            window_event_dirty: AtomicBool::new(true),
            display_dirty: AtomicBool::new(false),
            tracker_refresh_cb: Mutex::new(None),
            tray_refresh_cb: Mutex::new(None),
            tray_local_layout_sync_cb: Mutex::new(None),
            tray_click_notify_cb: Mutex::new(None),
            dock_wake_cb: Mutex::new(None),
            menubar_wake_cb: Mutex::new(None),
            recycle_bin_change_cb: Mutex::new(None),
            dock_autohide_cb: Mutex::new(None),
            dock_layout_reconfigure_cb: Mutex::new(None),
            motion_config: RwLock::new(motion_cfg),
            motion_config_mtime: Mutex::new(motion_mtime),
            settings_file_mtime: Mutex::new(settings_mtime),
            motion_config_watcher: Mutex::new(None),
            motion_config_watcher_inited: AtomicBool::new(false),
            show_recents: AtomicBool::new(show_recents),
            downloads_stack: AtomicBool::new(downloads_stack),
            downloads_folder: RwLock::new(downloads_folder),
            icon_tiles: AtomicBool::new(icon_tiles),
            show_apps_launcher: AtomicBool::new(show_apps_launcher),
            separate_spaces: AtomicBool::new(separate_spaces),
            dock_position: RwLock::new(dock_position),
            dock_icon_size_dip: AtomicU32::new(dock_icon_size_dip),
            dock_magnify_percent: AtomicU32::new(dock_magnify_percent),
            use_dark_running_dots: AtomicBool::new(false),
            menubar_light_wallpaper: AtomicBool::new(false),
            flash_debounce_ms: Mutex::new(HashMap::new()),
            dock_attention_peek_until_ms: AtomicU64::new(0),
            os_reduce_motion: AtomicBool::new(os_reduce_motion),
            os_min_animate: AtomicBool::new(os_min_animate),
            effective_reduce_motion: AtomicBool::new(effective_reduce_motion),
            window_animations_disabled: Arc::new(AtomicBool::new(window_animations_disabled)),
            os_reduce_transparency: AtomicBool::new(os_reduce_transparency),
            do_not_disturb: AtomicBool::new(false),
            dodge_maximized_enabled: AtomicBool::new(dodge_maximized),
            option_alt_held: AtomicBool::new(false),
            popover_hwnd: AtomicIsize::new(0),
            volume_hud_hwnd: AtomicIsize::new(0),
            menubar_popover_open: AtomicBool::new(false),
            dock_long_press_consumed: AtomicBool::new(false),
            dock_drag_capture_handle: Mutex::new(None),
            dock_drag_active: AtomicBool::new(false),
            dock_drag_click_suppressed: AtomicBool::new(false),
            dock_pill_height_dip_bits: Arc::new(AtomicU32::new(initial_dock_pill_h_bits)),
            dock_live_hit: Arc::new(RwLock::new(None)),
            pending_bounce_apps: Mutex::new(HashSet::new()),
            window_seq_tracker: Mutex::new(DockWindowSeqTracker::default()),
            menu_session: Mutex::new(MenuSessionFsm::new()),
            volume_override: Mutex::new(VolumeOverrideTracker::default()),
            badge_seen: Mutex::new(badge_seen),
            latest_toasts: RwLock::new(Vec::new()),
            dock_badges_enabled: AtomicBool::new(dock_badges_enabled),
            tray_proxy_on_demand: AtomicBool::new(tray_proxy_on_demand),
            genie_enabled: AtomicBool::new(genie_enabled),
            genie_client_slot: Mutex::new(None),
            last_dock_activated_app: Mutex::new(None),
            pending_dock_press: Mutex::new(None),
            last_known_main_windows: RwLock::new(
                crate::os_services::app_activator::MainWindowMemory::default(),
            ),
            pending_launch_guard: Mutex::new(
                crate::os_services::app_activator::PendingLaunchGuard::default(),
            ),
            tray_single_click_hijacked: Mutex::new(HashSet::new()),
            middle_click_debounce: Mutex::new(
                crate::os_services::app_activator::MiddleClickDebounceGuard::default(),
            ),
            dock_hide_progress_bits: AtomicU32::new(0.0f32.to_bits()),
            home_indicator_hwnds: RwLock::new(HashMap::new()),
            last_cursor_sample_valid: AtomicBool::new(false),
            last_cursor_sample_x: AtomicI32::new(0),
            last_cursor_sample_y: AtomicI32::new(0),
            last_cursor_sample_ms: AtomicU64::new(0),
            pending_home_indicator_wake: Mutex::new(None),
            autohide_wake: Arc::new((Mutex::new(false), Condvar::new())),
        }
    }

    /// Returns the configured [`TrayProxyMode`] (honoring `RUNE_SHELL_TRAY_PROXY_MODE=ondemand`).
    pub fn tray_proxy_mode(&self) -> TrayProxyMode {
        let env_ondemand = std::env::var("RUNE_SHELL_TRAY_PROXY_MODE")
            .ok()
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("ondemand"));
        if env_ondemand || self.tray_proxy_on_demand.load(Ordering::Acquire) {
            TrayProxyMode::OnDemand
        } else {
            TrayProxyMode::Persistent
        }
    }

    /// Returns `true` when Dock unread red notification badges are enabled.
    #[inline]
    pub fn dock_badges_enabled(&self) -> bool {
        self.dock_badges_enabled.load(Ordering::Acquire)
    }

    /// Returns `true` when GPU VSync Genie minimize/restore transitions are enabled.
    #[inline]
    pub fn genie_enabled(&self) -> bool {
        self.genie_enabled.load(Ordering::Acquire)
    }

    /// Updates Shell's `genie_enabled` switch and refreshes [`Self::are_window_animations_disabled`].
    #[allow(dead_code)]
    pub fn set_genie_enabled(&self, enabled: bool) {
        self.genie_enabled.store(enabled, Ordering::Release);
        self.recompute_window_animations_disabled();
    }

    /// Returns `true` when window minimize/restore animations are disabled by ANY of:
    /// 1. Shell configuration (`!genie_enabled`, `reduce_motion_override == Some(true)`, or
    ///    `effective_reduce_motion()`),
    /// 2. Windows `SPI_GETCLIENTAREAANIMATION == false`,
    /// 3. Windows `SPI_GETANIMATION` `ANIMATIONINFO.iMinAnimate == 0`.
    ///
    /// Synchronized dynamically via `WM_SETTINGCHANGE` and config reloads (zero polling).
    #[inline]
    pub fn are_window_animations_disabled(&self) -> bool {
        self.window_animations_disabled.load(Ordering::Acquire)
    }

    /// Returns the shared lock-free [`Arc<AtomicBool>`] mirrored to `GenieMinimizeHook` and
    /// `GenieActorGuard` so capture/overlay bypass reacts instantaneously without polling.
    #[inline]
    pub fn window_animations_disabled_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.window_animations_disabled)
    }

    /// Returns the cached OS `SPI_GETANIMATION` `ANIMATIONINFO.iMinAnimate != 0` state.
    #[allow(dead_code)]
    #[inline]
    pub fn os_min_animate_enabled(&self) -> bool {
        self.os_min_animate.load(Ordering::Acquire)
    }

    pub(super) fn recompute_window_animations_disabled(&self) -> bool {
        let cfg = self.current_motion_config();
        let disabled = compute_window_animations_disabled(
            self.genie_enabled.load(Ordering::Acquire),
            cfg.reduce_motion_override,
            self.effective_reduce_motion.load(Ordering::Acquire),
            !self.os_reduce_motion.load(Ordering::Acquire),
            self.os_min_animate.load(Ordering::Acquire),
        );
        self.window_animations_disabled
            .store(disabled, Ordering::Release);
        disabled
    }

    /// Registers or clears the shared live GPU [`crate::genie_actor::GenieActorClient`].
    pub fn set_genie_client(&self, client: Option<crate::genie_actor::GenieActorClient>) {
        if let Ok(mut guard) = self.genie_client_slot.lock() {
            *guard = client;
        }
    }

    /// Returns a cloned handle to the live GPU [`crate::genie_actor::GenieActorClient`], if active.
    pub fn genie_client(&self) -> Option<crate::genie_actor::GenieActorClient> {
        self.genie_client_slot
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
    }


    /// Returns the active [`UiLocale`].
    #[inline]
    pub fn locale(&self) -> UiLocale {
        if self.is_zh() {
            UiLocale::ZhCn
        } else {
            UiLocale::EnUs
        }
    }


    /// Returns `true` when the active [`UiLocale`] is Simplified Chinese (`ZhCn`).
    #[inline]
    pub fn is_zh(&self) -> bool {
        self.locale_is_zh.load(Ordering::Acquire)
    }

    /// Atomically updates the active [`UiLocale`], persists to `settings.json` (in live mode),
    /// updates `SpotlightIndexer`, and pushes the new locale to `MenuBar`, `Dock`, and `Popover`.
    pub fn set_locale(&self, locale: UiLocale) {
        let is_zh = locale == UiLocale::ZhCn;
        self.locale_is_zh.store(is_zh, Ordering::Release);

        if !self.is_headless
            && let Ok(mut store) = self.settings_store.lock()
            && let Err(err) = store.set_language(locale.code())
        {
            eprintln!("[shell-app] ShellSettingsStore::set_language failed: {err}");
        }

        if let Some(ref idx) = self.spotlight_indexer {
            idx.set_locale_is_zh(is_zh);
        }

        let clock_text = format_macos_datetime_localized(is_zh);
        {
            let mut sys = self
                .last_system_status
                .write()
                .unwrap_or_else(|e| e.into_inner());
            sys.formatted_datetime = clock_text.clone();
        }

        let clock_sec = clock_text.clone();
        self.broadcast_to_all_menubars(move |state| {
            state.locale = locale;
            state.clock_text = clock_sec.clone();
        });
        self.dock_handle.update(move |state, _| {
            state.set_locale(locale);
        });
        self.popover_handle.update(move |state, _| {
            state.set_locale(locale);
        });
        self.update_apps_launcher(move |state| {
            state.set_locale(locale);
        });
        self.update_toast_banner(move |state| {
            state.set_locale(locale);
        });
        self.sync_menubar_network_icon();
        self.wake_all_menubar_surfaces();
        self.wake_dock_surface();
    }

    /// Registers one of our 4 own shell window HWNDs so `Window` menu actions never target it.
    pub fn register_own_hwnd(&self, hwnd: isize) {
        if hwnd == 0 {
            return;
        }
        self.own_hwnds
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(hwnd);
    }

    /// Removes a released/destroyed shell window HWND from `own_hwnds`.
    pub fn unregister_own_hwnd(&self, hwnd: isize) {
        if hwnd == 0 {
            return;
        }
        self.own_hwnds
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&hwnd);
    }

    /// Records the live top MenuBar window `HWND` and registers it in `own_hwnds`.
    pub fn set_menubar_hwnd(&self, hwnd: isize) {
        self.menubar_hwnd.store(hwnd, Ordering::Release);
        self.register_own_hwnd(hwnd);
    }

    /// Returns the live top MenuBar window `HWND` (`0` if not yet created / headless).
    #[allow(dead_code)]
    #[inline]
    pub fn menubar_hwnd(&self) -> isize {
        self.menubar_hwnd.load(Ordering::Acquire)
    }

    /// Records the live bottom Dock window `HWND` and registers it in `own_hwnds`.
    pub fn set_dock_hwnd(&self, hwnd: isize) {
        self.dock_hwnd.store(hwnd, Ordering::Release);
        self.register_own_hwnd(hwnd);
    }

    /// Returns the live bottom Dock window `HWND` (`0` if not yet created / headless).
    #[allow(dead_code)]
    #[inline]
    pub fn dock_hwnd(&self) -> isize {
        self.dock_hwnd.load(Ordering::Acquire)
    }

    /// Publishes the latest Dock hide progress (`0.0 = expanded .. 1.0 = retracted`) from `DockState`.
    #[inline]
    pub fn set_dock_hide_progress(&self, progress: f32) {
        let clamped = if progress.is_finite() {
            progress.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.dock_hide_progress_bits
            .store(clamped.to_bits(), Ordering::Release);
    }

    /// Returns the latest published Dock hide progress (`0.0 = expanded .. 1.0 = retracted`).
    #[inline]
    pub fn dock_hide_progress(&self) -> f32 {
        f32::from_bits(self.dock_hide_progress_bits.load(Ordering::Acquire))
    }

    /// Registers a per-monitor `HomeIndicator` overlay `HWND` and includes it in `own_hwnds`.
    pub fn register_home_indicator_hwnd(&self, monitor_id: isize, hwnd: isize) {
        if hwnd == 0 {
            return;
        }
        self.register_own_hwnd(hwnd);
        self.home_indicator_hwnds
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(monitor_id, hwnd);
    }

    /// Unregisters a per-monitor `HomeIndicator` overlay `HWND` from tracking and `own_hwnds`.
    pub fn unregister_home_indicator_hwnd(&self, monitor_id: isize, hwnd: isize) {
        let mut guard = self
            .home_indicator_hwnds
            .write()
            .unwrap_or_else(|e| e.into_inner());
        if guard.get(&monitor_id).copied() == Some(hwnd) || hwnd == 0 {
            guard.remove(&monitor_id);
        }
        drop(guard);
        if hwnd != 0 {
            self.unregister_own_hwnd(hwnd);
        }
    }

    /// Returns a snapshot of `(monitor_id, hwnd)` for all mounted `HomeIndicator` windows.
    pub fn all_home_indicator_hwnds_with_monitors(&self) -> Vec<(isize, isize)> {
        self.home_indicator_hwnds
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(&hmon, &hwnd)| (hmon, hwnd))
            .collect()
    }

    /// Publishes the latest physical cursor sample `(x_px, y_px, monotonic_ms)` for velocity checks.
    pub fn publish_cursor_sample(&self, x_px: i32, y_px: i32, now_ms: u64) {
        self.last_cursor_sample_x.store(x_px, Ordering::Relaxed);
        self.last_cursor_sample_y.store(y_px, Ordering::Relaxed);
        self.last_cursor_sample_ms.store(now_ms, Ordering::Release);
        self.last_cursor_sample_valid.store(true, Ordering::Release);
    }

    /// Returns the latest published cursor sample `(x_px, y_px, monotonic_ms)` if initialized.
    pub fn last_cursor_sample(&self) -> Option<(i32, i32, u64)> {
        if !self.last_cursor_sample_valid.load(Ordering::Acquire) {
            return None;
        }
        let ms = self.last_cursor_sample_ms.load(Ordering::Acquire);
        let x = self.last_cursor_sample_x.load(Ordering::Relaxed);
        let y = self.last_cursor_sample_y.load(Ordering::Relaxed);
        Some((x, y, ms))
    }

    /// Queues an immediate Home Indicator Dock wake/cross-monitor recall request and wakes the
    /// background poller immediately.
    pub fn request_home_indicator_dock_wake(&self, monitor_id: isize, now_ms: u64) {
        *self
            .pending_home_indicator_wake
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(HomeIndicatorWakeRequest { monitor_id, now_ms });
        self.notify_autohide_poller();
    }

    /// Consumes the pending Home Indicator Dock wake/cross-monitor recall request, if any.
    pub fn take_pending_home_indicator_dock_wake(&self) -> Option<HomeIndicatorWakeRequest> {
        self.pending_home_indicator_wake
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    /// Wakes the auto-hide / fullscreen poller early (e.g. on instant `HomeIndicator` hit or shutdown).
    pub fn notify_autohide_poller(&self) {
        let (lock, cv) = &*self.autohide_wake;
        if let Ok(mut woken) = lock.lock() {
            *woken = true;
            cv.notify_all();
        }
    }

    /// Sleeps up to `timeout` on the auto-hide poller `Condvar` until woken by an instant trigger.
    pub fn wait_autohide_poller_tick(&self, timeout: Duration) {
        let (lock, cv) = &*self.autohide_wake;
        if let Ok(mut woken) = lock.lock() {
            if !*woken {
                let (guard, _) = cv
                    .wait_timeout(woken, timeout)
                    .unwrap_or_else(|e| e.into_inner());
                woken = guard;
            }
            *woken = false;
        }
    }


    /// Wakes the status worker early (e.g. during shutdown).
    pub fn notify_status_worker(&self) {
        let (lock, cv) = &*self.status_wake;
        if let Ok(mut woken) = lock.lock() {
            *woken = true;
            cv.notify_all();
        }
    }

    /// Sleeps up to `timeout` on the status worker `Condvar` until woken by
    /// `request_media_refresh` or `notify_status_worker`.
    pub fn wait_status_tick(&self, timeout: Duration) {
        let (lock, cv) = &*self.status_wake;
        if let Ok(mut woken) = lock.lock() {
            if !*woken {
                let (guard, _) = cv
                    .wait_timeout(woken, timeout)
                    .unwrap_or_else(|e| e.into_inner());
                woken = guard;
            }
            *woken = false;
        }
    }


    /// Pre-warms static OS/CPU/RAM/DXGI GPU telemetry off the UI thread.
    pub fn warm_about_pc_cache(&self) {
        let _ = self.about_pc_cache.get_or_init(get_about_pc_summary);
    }

    /// Returns cached About This PC hardware info without blocking the UI thread on DXGI.
    pub fn cached_about_pc_info(&self) -> AboutPcInfo {
        self.about_pc_cache
            .get_or_init(get_about_pc_summary)
            .clone()
    }


    /// Marks window state dirty so the read-only Smart Dodge poller refreshes immediately.
    #[inline]
    pub fn mark_window_event_dirty(&self) {
        self.window_event_dirty.store(true, Ordering::Release);
    }

    /// Atomically consumes the window-event dirty flag.
    #[inline]
    pub fn take_window_event_dirty(&self) -> bool {
        self.window_event_dirty.swap(false, Ordering::AcqRel)
    }

    /// Marks display/DPI state dirty so the poller wakes an immediate display check and burst.
    #[inline]
    pub fn mark_display_dirty(&self) {
        self.display_dirty.store(true, Ordering::Release);
    }

    /// Atomically consumes the display-dirty flag.
    #[inline]
    pub fn take_display_dirty(&self) -> bool {
        self.display_dirty.swap(false, Ordering::AcqRel)
    }

    /// Returns a snapshot of all registered own shell window HWNDs.
    pub fn own_hwnds_vec(&self) -> Vec<isize> {
        self.own_hwnds
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .copied()
            .collect()
    }

    /// Returns `true` if `hwnd` belongs to one of our 4 own Rune shell windows.
    pub fn is_own_hwnd(&self, hwnd: isize) -> bool {
        if hwnd == 0 {
            return false;
        }
        self.own_hwnds
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&hwnd)
    }

    /// Updates `active_foreground_hwnd` and `last_target_hwnd` from a [`DockSnapshot`].
    ///
    /// - When a non-shell external manageable window is focused, updates BOTH
    ///   `active_foreground_hwnd = Some(hwnd)` and `last_target_hwnd = Some(hwnd)`.
    /// - When Desktop / taskbar / `0` / ineligible background tool (e.g. `Snow_shot` 0x0 client
    ///   rect or minimized Terminal) is foreground, clears `active_foreground_hwnd = None` while
    ///   preserving `last_target_hwnd` separately.
    /// - When our own shell overlay (`Popover`, `MenuBar`, `Dock`, `Spotlight`, `VolumeHud`) is
    ///   foreground, preserves the tracked target untouched.
    pub fn update_from_snapshot(&self, snap: &DockSnapshot) {
        self.update_foreground_with(snap, is_manageable_foreground_window);
    }

    /// Testable core for [`Self::update_from_snapshot`] allowing deterministic foreground HWND
    /// injection without needing live Win32 `IsWindow` handles.
    pub fn update_foreground_with<F>(&self, snap: &DockSnapshot, is_manageable: F)
    where
        F: Fn(isize) -> bool,
    {
        let fg = snap.foreground.hwnd;
        if fg != 0 && self.is_own_hwnd(fg) {
            return;
        }
        if fg != 0 && is_manageable(fg) {
            self.active_foreground_hwnd.store(fg, Ordering::Release);
            self.last_target_hwnd.store(fg, Ordering::Release);
        } else {
            self.active_foreground_hwnd.store(0, Ordering::Release);
        }
    }

    /// Resolves the MenuBar `(active_app_name, active_window_title)` pair for an incoming
    /// [`shell_win32::ForegroundInfo`]:
    /// - Returns `None` when `snap_fg.hwnd` belongs to one of our own shell overlays (preserving
    ///   the current MenuBar app label while interacting with menus/popovers).
    /// - Returns `Some(("", ""))` when foreground is Desktop (`hwnd == 0`), an ineligible window
    ///   (minimized Terminal, `Snow_shot` 0x0 helper, cloaked/toolwindow/noactivate), or has an
    ///   empty app name — causing MenuBar to cleanly render localized `"桌面"` / `"Desktop"`.
    /// - Returns `Some((app_name, window_title))` for a valid external application window.
    pub fn resolve_menubar_foreground_labels(
        snap_fg: &shell_win32::ForegroundInfo,
        is_own_hwnd: bool,
        is_manageable: bool,
    ) -> Option<(String, String)> {
        if snap_fg.hwnd != 0 && is_own_hwnd {
            return None;
        }
        if snap_fg.hwnd == 0 || !is_manageable || snap_fg.app_name.trim().is_empty() {
            return Some((String::new(), String::new()));
        }
        Some((snap_fg.app_name.clone(), snap_fg.window_title.clone()))
    }

    /// Returns the currently focused external non-shell window HWND (`None` when Desktop,
    /// native taskbar, or no user window is foreground).
    pub fn active_foreground_target_hwnd(&self) -> Option<isize> {
        let active = self.active_foreground_hwnd.load(Ordering::Acquire);
        if active == 0 || self.is_own_hwnd(active) {
            if active != 0 {
                self.active_foreground_hwnd.store(0, Ordering::Release);
            }
            return None;
        }
        if !self.is_headless && !is_manageable_foreground_window(active) {
            self.active_foreground_hwnd.store(0, Ordering::Release);
            return None;
        }
        Some(active)
    }

    /// Updates `active_foreground_hwnd` & `last_target_hwnd` if `hwnd` is a valid, manageable
    /// non-shell application window.
    #[allow(dead_code)]
    pub fn record_external_foreground(&self, hwnd: isize) {
        if hwnd != 0 && !self.is_own_hwnd(hwnd) && is_manageable_foreground_window(hwnd) {
            self.active_foreground_hwnd.store(hwnd, Ordering::Release);
            self.last_target_hwnd.store(hwnd, Ordering::Release);
        }
    }

    /// Returns the best external target HWND for MenuBar `Window` actions (re-validating liveness
    /// and rejecting `Progman` / `WorkerW` / shell surfaces).
    #[allow(dead_code)]
    pub fn target_window_hwnd(&self) -> isize {
        if let Some(active) = self.active_foreground_target_hwnd() {
            return active;
        }
        let recorded = self.last_target_hwnd.load(Ordering::Acquire);
        if recorded != 0 && !self.is_own_hwnd(recorded) && is_manageable_foreground_window(recorded)
        {
            return recorded;
        }
        if recorded != 0 {
            self.last_target_hwnd.store(0, Ordering::Release);
        }
        let fg = get_foreground_info().hwnd;
        if fg != 0 && !self.is_own_hwnd(fg) && is_manageable_foreground_window(fg) {
            self.active_foreground_hwnd.store(fg, Ordering::Release);
            self.last_target_hwnd.store(fg, Ordering::Release);
            return fg;
        }
        0
    }

    /// Installs the `DockCompositorState::set_auto_hidden` synchronization hook.
    pub fn set_dock_autohide_sync(&self, cb: DockAutoHideSyncFn) {
        *self
            .dock_autohide_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(cb);
    }

    /// Installs the `DockCompositorState::reconfigure_layout` synchronization hook so live Dock
    /// sizing / magnification / utility slot changes resize the HWND & `HostBackdrop` immediately.
    pub fn set_dock_layout_reconfigure(&self, cb: DockLayoutReconfigureFn) {
        *self
            .dock_layout_reconfigure_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(cb);
    }

    /// Installs the `WindowTracker::refresh_now` callback once the live tracker starts.
    pub fn set_tracker_refresh(&self, cb: RefreshTrackerFn) {
        *self
            .tracker_refresh_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(cb);
    }

    /// Requests `WindowTracker` to refresh immediately (optionally reloading `PinStore`).
    pub fn request_tracker_refresh(&self, reload_pinned: bool) {
        if let Some(cb) = self
            .tracker_refresh_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .cloned()
        {
            cb(reload_pinned);
        }
    }

    /// Installs the `TrayTracker::refresh_now` callback once the live tray tracker starts.
    pub fn set_tray_refresh(&self, cb: SurfaceWakeFn) {
        *self
            .tray_refresh_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(cb);
    }

    /// Installs the `TrayTracker::apply_local_layout_sync` callback once the live tray tracker starts.
    pub fn set_tray_local_layout_sync(&self, cb: TrayLocalLayoutSyncFn) {
        *self
            .tray_local_layout_sync_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(cb);
    }

    /// Installs the lock-free `TrayTracker` click-clear hook once the live tray tracker starts.
    pub fn set_tray_click_notify(&self, cb: TrayClickNotifyFn) {
        *self
            .tray_click_notify_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(cb);
    }

    /// Requests `TrayTracker` to rescan process liveness and tray icons immediately.
    pub fn request_tray_refresh(&self) {
        if let Some(cb) = self
            .tray_refresh_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .cloned()
        {
            cb();
        }
    }

    /// Installs the `DockCompositorState::post_state_updated` wakeup hook.
    pub fn set_dock_wake(&self, cb: SurfaceWakeFn) {
        *self
            .dock_wake_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(cb);
    }

    /// Wakes an idle `0 FPS` Dock window so queued `dock_handle.update(...)` mutations present immediately.
    pub fn wake_dock_surface(&self) {
        if let Some(cb) = self
            .dock_wake_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .cloned()
        {
            cb();
        }
    }

    /// Installs the `MenuBarCompositorState::post_state_updated` wakeup hook.
    pub fn set_menubar_wake(&self, cb: SurfaceWakeFn) {
        *self
            .menubar_wake_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(cb);
    }

    /// Wakes an idle `0 FPS` MenuBar window so queued `menubar_handle.update(...)` mutations present immediately.
    pub fn wake_menubar_surface(&self) {
        if let Some(cb) = self
            .menubar_wake_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .cloned()
        {
            cb();
        }
    }

    /// Installs a hook notified whenever [`Self::refresh_recycle_bin`] commits a status change
    /// (e.g. refreshing an open `DockRecycleBin` context menu in place).
    pub fn set_recycle_bin_change(&self, cb: SurfaceWakeFn) {
        *self
            .recycle_bin_change_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(cb);
    }

    /// Applies an already-queried [`RecycleBinStatus`] (from async background `SHQueryRecycleBinW`)
    /// to `last_recycle_status` and updates the Dock Recycle Bin view only when changed, waking
    /// the `0 FPS` Dock window immediately on change.
    pub fn apply_recycle_bin_status(&self, status: RecycleBinStatus) {
        let changed = {
            let mut guard = self
                .last_recycle_status
                .write()
                .unwrap_or_else(|e| e.into_inner());
            if *guard == status {
                false
            } else {
                *guard = status;
                true
            }
        };
        if !changed {
            return;
        }
        let view = self
            .icon_store
            .build_recycle_bin_view(status, self.locale());
        self.dock_handle.update(move |state, _| {
            state.set_recycle_bin(view);
        });
        self.wake_dock_surface();
        if let Some(cb) = self
            .recycle_bin_change_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .cloned()
        {
            cb();
        }
    }

    /// Refreshes `desktop_icons_visible` off the UI startup critical path.
    pub fn sync_desktop_icons_visible_from_os(&self) {
        self.desktop_icons_visible
            .store(are_desktop_icons_visible(), Ordering::Release);
    }

    /// Queries the live Recycle Bin status & updates the Dock Recycle Bin view only when changed,
    /// waking the `0 FPS` Dock window immediately on change.
    pub fn refresh_recycle_bin(&self) {
        self.apply_recycle_bin_status(query_recycle_bin());
    }

    /// Refreshes the Recycle Bin immediately and schedules multi-step follow-up checks (`60ms`,
    /// `180ms`, `450ms`, `900ms`) to catch asynchronous `$Recycle.Bin\$I*` metadata flushes after
    /// `SHFileOperationW` or `SHEmptyRecycleBinW`.
    pub fn refresh_recycle_bin_with_followup(&self) {
        self.refresh_recycle_bin();
        for delay_ms in [60u64, 120, 270, 450] {
            std::thread::sleep(Duration::from_millis(delay_ms));
            self.refresh_recycle_bin();
        }
    }

    /// Toggles Smart Auto-Hide mode on/off, persists to `ShellSettingsStore`, and returns the new state.
    pub fn toggle_dock_auto_hide(&self) -> bool {
        let next = !self.dock_auto_hide_enabled.load(Ordering::Acquire);
        self.dock_auto_hide_enabled.store(next, Ordering::Release);

        if !self.is_headless
            && let Ok(mut store) = self.settings_store.lock()
            && let Err(err) = store.set_dock_auto_hide(next)
        {
            eprintln!("[shell-app] ShellSettingsStore::set_dock_auto_hide failed: {err}");
        }

        if !next && !self.dock_dodge_active.load(Ordering::Acquire) {
            self.dock_currently_hidden.store(false, Ordering::Release);
            let sync_cb = self
                .dock_autohide_cb
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            self.dock_handle.update(move |state, _| {
                state.set_auto_hidden(false);
                if let Some(ref cb) = sync_cb {
                    cb(false);
                }
            });
        }
        next
    }

    /// Cleanly restores Explorer & quits the entire multi-window Rune shell.
    pub fn quit_shell(&self) {
        self.shell_quitting.store(true, Ordering::SeqCst);
        self.enforce_menubar_workarea.store(false, Ordering::SeqCst);
        if let Some(flag) = self.workarea_stop_flag() {
            flag.store(true, Ordering::SeqCst);
        }
        if !self.is_headless {
            shell_win32::emergency_restore_all();
        }
        self.menubar_handle.quit();
        self.wake_menubar_surface();
    }

    /// Returns a cloned snapshot of the active 3-tier [`MotionConfig`].
    pub fn current_motion_config(&self) -> MotionConfig {
        self.motion_config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Returns the live effective `Reduce Motion` state (`reduce_motion_override` merged over OS).
    #[inline]
    pub fn effective_reduce_motion(&self) -> bool {
        self.effective_reduce_motion.load(Ordering::Acquire)
    }

    /// Returns the live OS `Reduce Transparency` state (Windows Transparency Effects Off or High Contrast).
    #[inline]
    pub fn effective_reduce_transparency(&self) -> bool {
        self.os_reduce_transparency.load(Ordering::Acquire)
    }

    /// Returns the live `Do Not Disturb` toggle state.
    #[inline]
    pub fn is_do_not_disturb(&self) -> bool {
        self.do_not_disturb.load(Ordering::Acquire)
    }

    /// Sets `Do Not Disturb` and synchronizes `MenuBarState` (all displays) + Control Center if open.
    pub fn set_do_not_disturb(&self, enabled: bool) {
        self.do_not_disturb.store(enabled, Ordering::Release);
        self.broadcast_to_all_menubars_if(move |state| {
            if state.do_not_disturb != enabled {
                state.do_not_disturb = enabled;
                true
            } else {
                false
            }
        });
        self.popover_handle.update_if(move |state, _| {
            if let shell_ui::PopoverContent::ControlCenter(ref mut cc) = state.content
                && cc.do_not_disturb != enabled
            {
                cc.do_not_disturb = enabled;
                return true;
            }
            false
        });
    }

    /// Flips `Do Not Disturb` and returns the new value.
    pub fn toggle_do_not_disturb(&self) -> bool {
        let next = !self.is_do_not_disturb();
        self.set_do_not_disturb(next);
        next
    }

    /// Synchronizes live `Option/Alt` modifier state into `MenuBarState` (all displays),
    /// `DockState`, and `PopoverState`.
    pub fn set_option_alt_held(&self, held: bool) {
        let prev = self.option_alt_held.swap(held, Ordering::AcqRel);
        if prev == held {
            return;
        }
        self.broadcast_to_all_menubars_if(move |state| {
            if state.option_alt_held != held {
                state.option_alt_held = held;
                true
            } else {
                false
            }
        });
        self.dock_handle.update_if(move |state, _| {
            if state.option_alt_held != held {
                state.option_alt_held = held;
                true
            } else {
                false
            }
        });
        self.popover_handle.update_if(move |state, _| {
            if state.option_alt_held != held {
                state.set_option_alt_held(held);
                true
            } else {
                false
            }
        });
    }

    #[inline]
    pub fn is_option_alt_held(&self) -> bool {
        self.option_alt_held.load(Ordering::Acquire)
    }

    #[inline]
    pub fn set_popover_hwnd(&self, hwnd: isize) {
        self.popover_hwnd.store(hwnd, Ordering::Release);
        self.register_own_hwnd(hwnd);
    }

    #[inline]
    pub fn popover_hwnd(&self) -> isize {
        self.popover_hwnd.load(Ordering::Acquire)
    }

    #[inline]
    pub fn set_volume_hud_hwnd(&self, hwnd: isize) {
        self.volume_hud_hwnd.store(hwnd, Ordering::Release);
        self.register_own_hwnd(hwnd);
    }

    #[inline]
    pub fn set_menubar_popover_open(&self, open: bool) {
        self.menubar_popover_open.store(open, Ordering::Release);
    }

    #[inline]
    pub fn is_menubar_popover_open(&self) -> bool {
        self.menubar_popover_open.load(Ordering::Acquire)
    }

    /// Pushes a new [`MotionConfig`] to `ShellRuntime`, `DockState`, `MenuBarState`, and `PopoverState`.
    pub fn apply_motion_config(&self, cfg: MotionConfig) {
        let os_rm = self.os_reduce_motion.load(Ordering::Acquire);
        let effective_rm = cfg.resolve_effective_reduce_motion(os_rm);
        {
            let mut guard = self
                .motion_config
                .write()
                .unwrap_or_else(|e| e.into_inner());
            *guard = cfg.clone();
        }
        self.effective_reduce_motion
            .store(effective_rm, Ordering::Release);
        self.recompute_window_animations_disabled();
        self.push_motion_into_windows(cfg, effective_rm);
    }

    /// Updates cached OS `SPI_GETCLIENTAREAANIMATION` (`os_reduce_motion = !enabled`) and
    /// `SPI_GETANIMATION` (`os_min_animate = iMinAnimate != 0`) preferences (`WM_SETTINGCHANGE`,
    /// zero polling), refreshing `are_window_animations_disabled()` and propagating effective
    /// `Reduce Motion` when not overridden.
    pub fn sync_os_animation_settings(&self, os_reduce_motion: bool, os_min_animate: bool) {
        self.os_reduce_motion
            .store(os_reduce_motion, Ordering::Release);
        self.os_min_animate.store(os_min_animate, Ordering::Release);
        let cfg = self.current_motion_config();
        let effective_rm = cfg.resolve_effective_reduce_motion(os_reduce_motion);
        let prev = self
            .effective_reduce_motion
            .swap(effective_rm, Ordering::AcqRel);
        self.recompute_window_animations_disabled();
        if prev != effective_rm {
            self.push_motion_into_windows(cfg, effective_rm);
        }
    }

    /// Updates the cached OS `SPI_GETCLIENTAREAANIMATION` preference (`WM_SETTINGCHANGE`) and
    /// propagates effective `Reduce Motion` when not overridden.
    #[allow(dead_code)]
    pub fn sync_os_reduce_motion(&self, os_reduce_motion: bool) {
        let os_min_animate = self.os_min_animate.load(Ordering::Acquire);
        self.sync_os_animation_settings(os_reduce_motion, os_min_animate);
    }

    /// Updates cached OS `Reduce Transparency` state (`WM_SETTINGCHANGE`) and propagates to all
    /// live shell surfaces (singleton Dock, primary & secondary MenuBars, Popover, Spotlight, Apps Launcher).
    pub fn sync_os_reduce_transparency(&self, reduce_transparency: bool) {
        let prev = self
            .os_reduce_transparency
            .swap(reduce_transparency, Ordering::AcqRel);
        if prev == reduce_transparency {
            return;
        }
        self.dock_handle.update(move |state, _| {
            state.set_reduce_transparency(reduce_transparency);
        });
        self.update_apps_launcher(move |state| {
            state.set_reduce_transparency(reduce_transparency);
        });
        self.broadcast_to_all_menubars(move |state| {
            state.set_reduce_transparency(reduce_transparency);
        });
        self.popover_handle.update(move |state, _| {
            state.set_reduce_transparency(reduce_transparency);
        });
        self.spotlight_handle.update(move |state, _| {
            state.set_reduce_transparency(reduce_transparency);
        });
        self.update_toast_banner(move |state| {
            state.set_reduce_transparency(reduce_transparency);
        });
        self.wake_dock_surface();
    }

    /// Toggles `Reduce Motion` via Control Center Bento tile (`reduce_motion_override = Some(next)`),
    /// persists to `motion_config.json` (in live mode), and returns the new effective state.
    pub fn toggle_reduce_motion_override(&self) -> bool {
        let next = !self.effective_reduce_motion();
        let mut cfg = self.current_motion_config();
        cfg.reduce_motion_override = Some(next);
        if !self.is_headless {
            let path = default_motion_config_path();
            let mtime = persist_motion_config_at(path.as_deref(), &cfg);
            if let Ok(mut guard) = self.motion_config_mtime.lock() {
                *guard = mtime;
            }
            // Drain self-write notification so the next idle check stays zero-I/O.
            if let Ok(mut wguard) = self.motion_config_watcher.lock()
                && let Some(ref mut watcher) = *wguard
            {
                let _ = watcher.take_changed();
            }
        }
        self.apply_motion_config(cfg);
        next
    }

    /// Checks `%APPDATA%\rune-mac-shell\{motion_config.json, settings.json}` via a single zero-I/O
    /// Win32 directory notification handle (`FindFirstChangeNotificationW`) and hot-reloads any
    /// externally edited motion or Dock settings without idle filesystem polling.
    pub fn poll_motion_config_reload(&self) -> bool {
        if self.is_headless {
            return false;
        }
        let Some(motion_path) = default_motion_config_path() else {
            return false;
        };
        if !self.motion_config_watcher_inited.swap(true, Ordering::AcqRel)
            && let Some(dir) = motion_path.parent()
            && let Some(watcher) = DirChangeWatcher::new(dir)
            && let Ok(mut guard) = self.motion_config_watcher.lock()
        {
            *guard = Some(watcher);
        }
        if let Ok(mut guard) = self.motion_config_watcher.lock()
            && let Some(ref mut watcher) = *guard
            && !watcher.take_changed()
        {
            return false;
        }
        let motion_reloaded = self.poll_motion_config_reload_from(&motion_path);
        let settings_path = self
            .settings_store
            .lock()
            .ok()
            .map(|s| s.path().to_path_buf());
        let settings_reloaded = settings_path
            .as_deref()
            .is_some_and(|p| self.poll_settings_reload_from(p));
        motion_reloaded || settings_reloaded
    }

    /// Hot-reloads `settings.json` from `path` when its mtime changes, applying updated v4 Dock
    /// preferences (`show_recents`, `downloads_stack`, `downloads_folder`, `icon_tiles`,
    /// `dock_icon_size_dip`, `dock_magnify_percent`, `dock_auto_hide`) immediately.
    pub fn poll_settings_reload_from(&self, path: &Path) -> bool {
        let Ok(meta) = fs::metadata(path) else {
            return false;
        };
        let Ok(mtime) = meta.modified() else {
            return false;
        };
        let changed = {
            let guard = self
                .settings_file_mtime
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            guard.is_none_or(|prev| prev != mtime)
        };
        if !changed {
            return false;
        }
        let Ok(raw) = fs::read_to_string(path) else {
            return false;
        };
        let Ok(decoded) = decode_settings_json(&raw) else {
            return false;
        };
        let normalized = decoded.normalized();
        {
            let mut guard = self
                .settings_file_mtime
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            *guard = Some(mtime);
        }
        if let Ok(mut store) = self.settings_store.lock() {
            *store.settings_mut() = normalized.clone();
        }
        self.apply_live_dock_settings_from_struct(&normalized);
        true
    }

    pub(super) fn record_self_settings_write(&self) {
        if self.is_headless {
            return;
        }
        if let Ok(store) = self.settings_store.lock()
            && let Ok(meta) = fs::metadata(store.path())
            && let Ok(mtime) = meta.modified()
            && let Ok(mut guard) = self.settings_file_mtime.lock()
        {
            *guard = Some(mtime);
        }
        if let Ok(mut wguard) = self.motion_config_watcher.lock()
            && let Some(ref mut watcher) = *wguard
        {
            let _ = watcher.take_changed();
        }
    }

    pub fn poll_motion_config_reload_from(&self, path: &Path) -> bool {
        let Ok(meta) = fs::metadata(path) else {
            return false;
        };
        let Ok(mtime) = meta.modified() else {
            return false;
        };
        let changed = {
            let guard = self
                .motion_config_mtime
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            guard.is_none_or(|prev| prev != mtime)
        };
        if !changed {
            return false;
        }
        let Ok(raw) = fs::read_to_string(path) else {
            return false;
        };
        let Ok(cfg) = MotionConfig::load_from_json_str(&raw) else {
            return false;
        };
        {
            let mut guard = self
                .motion_config_mtime
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            *guard = Some(mtime);
        }
        self.apply_motion_config(cfg);
        true
    }

    fn push_motion_into_windows(&self, cfg: MotionConfig, effective_rm: bool) {
        let cfg_dock = cfg.clone();
        self.dock_handle.update(move |state, _| {
            state.set_motion_config(cfg_dock);
            state.set_reduce_motion(effective_rm);
        });
        let cfg_apps = cfg.clone();
        self.update_apps_launcher(move |state| {
            state.set_motion_config(cfg_apps);
            state.set_reduce_motion(effective_rm);
        });
        let cfg_menu = cfg.clone();
        self.broadcast_to_all_menubars(move |state| {
            state.motion_config = cfg_menu.clone();
            state.reduce_motion = effective_rm;
        });
        let cfg_toast = cfg.clone();
        self.update_toast_banner(move |state| {
            state.set_motion_config(cfg_toast);
            state.set_reduce_motion(effective_rm);
        });
        self.popover_handle.update(move |state, _| {
            state.set_motion_config(cfg);
            state.set_reduce_motion(effective_rm);
            if let shell_ui::PopoverContent::ControlCenter(ref mut cc) = state.content {
                cc.reduce_motion = effective_rm;
            }
        });
    }

    /// Registers or clears the desktop Toast Notification Banner Rune [`AppHandle`].
    pub fn set_toast_banner_handle(&self, handle: Option<AppHandle<ToastBannerState>>) {
        *self
            .toast_banner_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = handle;
    }

    /// Dispatches a state mutation closure onto the desktop Toast Notification Banner surface if
    /// registered (no-op in headless mode).
    pub fn update_toast_banner(&self, f: impl FnOnce(&mut ToastBannerState) + Send + 'static) {
        let handle = self
            .toast_banner_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(h) = handle {
            h.update(move |state, _| f(state));
        }
    }

    /// Records whether the user's pre-takeover `NOC_GLOBAL_SETTING_TOASTS_ENABLED` value was `0`.
    pub fn set_wpn_user_originally_disabled(&self, disabled: bool) {
        self.wpn_user_originally_disabled
            .store(disabled, Ordering::Release);
    }

    /// Returns whether the user originally had Windows native toast banners disabled (`0`).
    #[inline]
    pub fn wpn_user_originally_disabled(&self) -> bool {
        self.wpn_user_originally_disabled.load(Ordering::Acquire)
    }

    /// Returns `true` when the shell's active visual theme is Dark Mode (derived from Windows
    /// Personalization `SystemUsesLightTheme`, defaulting to dark).
    #[inline]
    pub fn effective_dark_theme(&self) -> bool {
        !self
            .last_personalize
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .system_uses_light_theme
    }

    /// Looks up the captured [`crate::os_services::wpn::WpnNotification`] metadata for `id`.
    pub fn lookup_wpn_notification(&self, id: u32) -> Option<crate::os_services::wpn::WpnNotification> {
        self.wpn_notifications
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(&id)
            .cloned()
    }

    /// Finds all tracked notification IDs matching `(aumid, tag)` (used for tray balloon withdrawal).
    pub fn find_wpn_notification_ids_by_tag(&self, aumid: &str, tag: &str) -> Vec<u32> {
        if aumid.is_empty() || tag.is_empty() {
            return Vec::new();
        }
        self.wpn_notifications
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .filter(|n| n.aumid.eq_ignore_ascii_case(aumid) && n.tag == tag)
            .map(|n| n.id)
            .collect()
    }


    /// Registers or clears the live event-driven [`crate::os_services::OsServicesHub`] handle.
    pub fn set_os_services_hub(&self, hub: Option<Arc<crate::os_services::OsServicesHub>>) {
        *self
            .os_services_hub
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = hub;
    }

    /// Clones the live [`crate::os_services::OsServicesHub`] handle if started.
    pub fn os_services_hub(&self) -> Option<Arc<crate::os_services::OsServicesHub>> {
        self.os_services_hub
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Stores the latest Windows Personalization snapshot and synchronizes `Reduce Transparency`
    /// while preserving the shell's default dark visual baseline.
    pub fn apply_personalize_snapshot(&self, snap: crate::os_services::PersonalizeSnapshot) {
        {
            let mut guard = self
                .last_personalize
                .write()
                .unwrap_or_else(|e| e.into_inner());
            *guard = snap;
        }
        let reduce_tp = if self.is_headless {
            !snap.enable_transparency
        } else {
            !snap.enable_transparency || query_system_reduce_transparency()
        };
        let dark = !snap.system_uses_light_theme;
        self.update_toast_banner(move |state| {
            state.set_dark(dark);
        });
        self.sync_os_reduce_transparency(reduce_tp);
    }

    /// Re-reads `HKCU\...\Themes\Personalize` (e.g., on `WM_SETTINGCHANGE`) and applies updates.
    pub fn refresh_personalize_from_os(&self) -> crate::os_services::PersonalizeSnapshot {
        if self.is_headless {
            return *self
                .last_personalize
                .read()
                .unwrap_or_else(|e| e.into_inner());
        }
        if let Some(hub) = self.os_services_hub() {
            hub.refresh_personalize()
        } else {
            let fresh = crate::os_services::registry::read_personalize_snapshot();
            self.apply_personalize_snapshot(fresh);
            fresh
        }
    }

    /// Returns the latest cached [`crate::os_services::PersonalizeSnapshot`].
    #[allow(dead_code)]
    pub fn personalize_snapshot(&self) -> crate::os_services::PersonalizeSnapshot {
        *self
            .last_personalize
            .read()
            .unwrap_or_else(|e| e.into_inner())
    }


    /// Stores the latest WinRT `PackageManager` UWP/MSIX app catalog discovered on MTA.
    pub fn set_discovered_uwp_apps(&self, apps: Vec<crate::os_services::AppLaunchEntry>) {
        self.uwp_discovery_started.store(true, Ordering::Release);
        *self
            .discovered_uwp_apps
            .write()
            .unwrap_or_else(|e| e.into_inner()) = apps;
    }

    /// Ensures asynchronous MTA UWP/MSIX discovery has been kicked off at least once without
    /// blocking the UI thread or cold startup.
    pub fn ensure_uwp_discovery_started(self: &Arc<Self>) {
        if self.is_headless {
            return;
        }
        if self
            .uwp_discovery_started
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        if let Some(hub) = self.os_services_hub() {
            hub.refresh_uwp_apps_async();
        } else {
            let rt = Arc::clone(self);
            crate::os_services::discover_uwp_apps_async(move |apps| {
                rt.set_discovered_uwp_apps(apps);
            });
        }
    }

    /// Returns a cloned snapshot of discovered UWP/MSIX applications.
    pub fn discovered_uwp_apps_snapshot(&self) -> Vec<crate::os_services::AppLaunchEntry> {
        self.discovered_uwp_apps
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Merges the 4-source shortcut catalog with discovered UWP/MSIX packages via 3-tier
    /// deduplication (zero disk/WinRT I/O on the UI thread).
    pub fn merged_launcher_catalog(&self, shortcuts: Vec<SpotlightEntry>) -> Vec<SpotlightEntry> {
        let uwp = self.discovered_uwp_apps_snapshot();
        merge_shortcut_and_uwp_entries(shortcuts, uwp, self.is_zh())
    }

}

/// Pending Home Indicator wake signal emitted on `WM_MOUSEMOVE` or 28 ms seam recheck.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HomeIndicatorWakeRequest {
    pub monitor_id: isize,
    pub now_ms: u64,
}

//! Core `ShellRuntime` type definitions and subsystem state containers.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, AtomicU8, AtomicU32, AtomicU64};
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock, Weak};
use std::time::SystemTime;

use rune::AppHandle;
use shell_compositor::{DockDragCaptureHandle, InteractiveHitRegions};
use shell_ui::widget_renderer::DesktopWidgetItemView;
use shell_ui::{
    AppsLauncherState, DockItemState, DockState, MenuBarState, MotionConfig, PopoverState,
    SettingsWindowState, SpotlightState, ToastBannerState, UiLocale,
};
use shell_widget_ir::WidgetAppearancePolicy;
use shell_win32::tray::TrayLayoutStore;
use shell_win32::{
    AboutPcInfo, ActionCenterToast, AppsRecentStore, BadgeSeenStore, DirChangeWatcher, DockAppEntry,
    DockEdge, IconOverrideStore, MediaStatus, MenuSessionFsm, MonitorMetrics, MonitorTopology,
    MonitorWindowMode, PinStore, RecentAppStore, RecycleBinStatus, ShellSettingsStore,
    SpotlightIndexer, SystemStatus, TrayIconEntry, TrayScreenRectMap, WifiStatus,
};

use crate::layout::ShellWindowLayout;
use crate::state::dock::{DockLiveHitSnapshot, DockPressSnapshot, DockWindowSeqTracker};
use crate::state::icons::UiIconStore;
use crate::state::menubar::VolumeOverrideTracker;
use crate::state::monitors::WorkAreaTopologySig;
use crate::state::overlays::WindowFanHoverMachine;
use crate::state::tray::{TrayClickNotifyFn, TrayLocalLayoutSyncFn, TrayUiSlotSig};

/// Callback hook invoked to ask `WindowTracker` to reload pins & refresh the Dock immediately.
pub type RefreshTrackerFn = Arc<dyn Fn(bool) + Send + Sync>;
/// Zero-arg callback hook used to wake sleeping `0 FPS` Win32 surfaces or trigger immediate tray rescans.
pub type SurfaceWakeFn = Arc<dyn Fn() + Send + Sync>;
/// Callback synchronizing `DockCompositorState::set_auto_hidden` when Auto-Hide is toggled at runtime.
pub type DockAutoHideSyncFn = Arc<dyn Fn(bool) + Send + Sync>;
/// Callback invoked when live Dock preference changes (`dock_icon_size_dip`, `dock_magnify_percent`,
/// `downloads_stack`, `show_recents`) require reconfiguring the Dock Win32 HWND / `HostBackdrop`.
pub type DockLayoutReconfigureFn = Arc<dyn Fn(ShellWindowLayout) + Send + Sync>;

pub(in crate::state) type PendingDockUiItems = (
    Option<ShellWindowLayout>,
    Vec<DockItemState>,
    Vec<String>,
    Vec<String>,
    Option<String>,
);
pub(in crate::state) type AppsLauncherToggleFn = Arc<dyn Fn(Option<MonitorMetrics>) + Send + Sync>;
pub(in crate::state) type OverlayBackdropSyncFn = Arc<dyn Fn(bool) + Send + Sync>;
pub(in crate::state) type SecondaryMenuBarHandleEntry =
    (AppHandle<MenuBarState>, SurfaceWakeFn, isize);
pub(crate) type SecondaryDesktopWidgetsSurfaceEntry = (
    shell_compositor::DesktopWidgetsSurfaceWakeHandle,
    AppHandle<shell_ui::widget_renderer::DesktopWidgetsState>,
    isize,
);

/// Read-only snapshot of live desktop widget settings and Notification Center Accessory items.
#[derive(Clone, Debug, Default)]
pub struct WidgetRuntimeSummary {
    pub appearance_policy: WidgetAppearancePolicy,
    pub show_desktop_widgets: bool,
    pub has_visible_desktop_widgets: bool,
    pub dev_mode: bool,
    pub aod_mode: bool,
    pub accessory_items: Vec<DesktopWidgetItemView>,
}

/// Pending Home Indicator wake signal emitted on `WM_MOUSEMOVE` or 28 ms seam recheck.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HomeIndicatorWakeRequest {
    pub monitor_id: isize,
    pub now_ms: u64,
}

#[derive(Default)]
pub(in crate::state) struct RuntimeCoreCallbacks {
    pub(in crate::state) tracker_refresh_cb: Mutex<Option<RefreshTrackerFn>>,
    pub(in crate::state) tray_refresh_cb: Mutex<Option<SurfaceWakeFn>>,
    pub(in crate::state) dock_wake_cb: Mutex<Option<SurfaceWakeFn>>,
    pub(in crate::state) menubar_wake_cb: Mutex<Option<SurfaceWakeFn>>,
    pub(in crate::state) recycle_bin_change_cb: Mutex<Option<SurfaceWakeFn>>,
    pub(in crate::state) dock_autohide_cb: Mutex<Option<DockAutoHideSyncFn>>,
    pub(in crate::state) dismiss_popovers_cb: Mutex<Option<SurfaceWakeFn>>,
    pub(in crate::state) apps_launcher_close_cb: Mutex<Option<SurfaceWakeFn>>,
    pub(in crate::state) overlay_backdrop_sync_cb: Mutex<Option<OverlayBackdropSyncFn>>,
    pub(in crate::state) issue_log_export_cb: Mutex<Option<SurfaceWakeFn>>,
    pub(in crate::state) issue_summary_copy_cb: Mutex<Option<SurfaceWakeFn>>,
}

pub(in crate::state) struct RuntimeCoreFlags {
    pub(in crate::state) toast_banner_handle: Mutex<Option<AppHandle<ToastBannerState>>>,
    pub(in crate::state) volume_hud_handle: Mutex<Option<AppHandle<PopoverState>>>,
    pub(in crate::state) wpn_user_originally_disabled: AtomicBool,
    pub(in crate::state) uwp_discovery_started: AtomicBool,
    pub(in crate::state) own_hwnds: Mutex<HashSet<isize>>,
    pub(in crate::state) locale_code: AtomicU8,
    pub(in crate::state) about_pc_cache: OnceLock<AboutPcInfo>,
    pub(in crate::state) window_event_dirty: AtomicBool,
    pub(in crate::state) display_dirty: AtomicBool,
    pub(in crate::state) tray_proxy_on_demand: AtomicBool,
    pub(in crate::state) cc_floating_sheet_open: AtomicBool,
    pub(in crate::state) screenshot_yield_active: AtomicBool,
    pub(in crate::state) spotlight_hwnd: AtomicIsize,
    pub(in crate::state) toast_banner_hwnd: AtomicIsize,
    pub(in crate::state) apps_launcher_hwnd: AtomicIsize,
    pub(in crate::state) settings_hwnd: AtomicIsize,
    pub(in crate::state) desktop_widgets_hwnd: AtomicIsize,
    pub(in crate::state) genie_client_slot: Mutex<Option<crate::genie_actor::GenieActorClient>>,
    pub(in crate::state) stage_manager_slot:
        Mutex<Option<crate::os_services::stage_manager::service::StageManagerHandle>>,
}

impl RuntimeCoreFlags {
    pub(super) fn new(
        locale: UiLocale,
        tray_proxy_on_demand: bool,
    ) -> Self {
        Self {
            toast_banner_handle: Mutex::new(None),
            volume_hud_handle: Mutex::new(None),
            wpn_user_originally_disabled: AtomicBool::new(false),
            uwp_discovery_started: AtomicBool::new(false),
            own_hwnds: Mutex::new(HashSet::new()),
            locale_code: AtomicU8::new(locale.to_u8()),
            about_pc_cache: OnceLock::new(),
            window_event_dirty: AtomicBool::new(true),
            display_dirty: AtomicBool::new(false),
            tray_proxy_on_demand: AtomicBool::new(tray_proxy_on_demand),
            cc_floating_sheet_open: AtomicBool::new(false),
            screenshot_yield_active: AtomicBool::new(false),
            spotlight_hwnd: AtomicIsize::new(0),
            toast_banner_hwnd: AtomicIsize::new(0),
            apps_launcher_hwnd: AtomicIsize::new(0),
            settings_hwnd: AtomicIsize::new(0),
            desktop_widgets_hwnd: AtomicIsize::new(0),
            genie_client_slot: Mutex::new(None),
            stage_manager_slot: Mutex::new(None),
        }
    }
}

pub(in crate::state) struct MotionRuntimeState {
    pub(in crate::state) motion_config: RwLock<MotionConfig>,
    pub(in crate::state) motion_config_mtime: Mutex<Option<(SystemTime, u64)>>,
    pub(in crate::state) settings_file_mtime: Mutex<Option<(SystemTime, u64)>>,
    pub(in crate::state) motion_config_watcher: Mutex<Option<DirChangeWatcher>>,
    pub(in crate::state) motion_config_watcher_inited: AtomicBool,
    pub(in crate::state) os_reduce_motion: AtomicBool,
    pub(in crate::state) os_min_animate: AtomicBool,
    pub(in crate::state) effective_reduce_motion: AtomicBool,
    pub(in crate::state) window_animations_disabled: Arc<AtomicBool>,
    pub(in crate::state) os_reduce_transparency: AtomicBool,
    pub(in crate::state) remote_rdp_session: AtomicBool,
}

pub(in crate::state) struct HomeIndicatorRuntimeState {
    pub(in crate::state) dock_hide_progress_bits: AtomicU32,
    pub(in crate::state) home_indicator_hwnds: RwLock<HashMap<isize, isize>>,
    pub(in crate::state) last_cursor_sample_valid: AtomicBool,
    pub(in crate::state) last_cursor_sample_x: AtomicI32,
    pub(in crate::state) last_cursor_sample_y: AtomicI32,
    pub(in crate::state) last_cursor_sample_ms: AtomicU64,
    pub(in crate::state) pending_home_indicator_wake: Mutex<Option<HomeIndicatorWakeRequest>>,
    pub(in crate::state) autohide_wake: Arc<(Mutex<bool>, Condvar)>,
}

impl Default for HomeIndicatorRuntimeState {
    fn default() -> Self {
        Self {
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
}

pub(in crate::state) struct DockSurfaceMetricsState {
    pub(in crate::state) dock_window_pos_x_px: AtomicI32,
    pub(in crate::state) dock_window_pos_y_px: AtomicI32,
    pub(in crate::state) dock_anim_x_min_bits: AtomicU32,
    pub(in crate::state) dock_anim_x_max_bits: AtomicU32,
    pub(in crate::state) dock_anim_valid: AtomicBool,
    pub(in crate::state) dock_click_through_applied: AtomicBool,
}

impl DockSurfaceMetricsState {
    pub(super) fn new(dock_pos_px: (i32, i32)) -> Self {
        Self {
            dock_window_pos_x_px: AtomicI32::new(dock_pos_px.0),
            dock_window_pos_y_px: AtomicI32::new(dock_pos_px.1),
            dock_anim_x_min_bits: AtomicU32::new(0),
            dock_anim_x_max_bits: AtomicU32::new(0),
            dock_anim_valid: AtomicBool::new(false),
            dock_click_through_applied: AtomicBool::new(false),
        }
    }
}

#[derive(Default)]
pub(in crate::state) struct DockDragRuntimeState {
    pub(in crate::state) dock_long_press_consumed: AtomicBool,
    pub(in crate::state) dock_drag_capture_handle: Mutex<Option<DockDragCaptureHandle>>,
    pub(in crate::state) dock_drag_active: AtomicBool,
    pub(in crate::state) dock_drag_click_suppressed: AtomicBool,
}

#[derive(Default)]
pub(in crate::state) struct DockClickGuardState {
    pub(in crate::state) last_dock_activated_app: Mutex<Option<String>>,
    pub(in crate::state) pending_dock_press: Mutex<Option<DockPressSnapshot>>,
    pub(in crate::state) last_known_main_windows:
        RwLock<crate::os_services::app_activator::MainWindowMemory>,
    pub(in crate::state) pending_launch_guard:
        Mutex<crate::os_services::app_activator::PendingLaunchGuard>,
    pub(in crate::state) tray_single_click_hijacked: Mutex<HashSet<String>>,
    pub(in crate::state) middle_click_debounce:
        Mutex<crate::os_services::app_activator::MiddleClickDebounceGuard>,
    pub(in crate::state) launch_tx: crate::os_services::launch_tx::LaunchTransactionManager,
}

#[derive(Default)]
pub(in crate::state) struct DockAttentionState {
    pub(in crate::state) flash_debounce_ms: Mutex<HashMap<String, u64>>,
    pub(in crate::state) dock_attention_peek_until_ms: AtomicU64,
    pub(in crate::state) pending_bounce_apps: Mutex<HashSet<String>>,
}

pub(in crate::state) struct WindowFanRuntimeState {
    pub(in crate::state) window_fan_machine: Mutex<WindowFanHoverMachine>,
    pub(in crate::state) live_peek: Mutex<shell_win32::LivePeekSession>,
    pub(in crate::state) fan_request_id: AtomicU64,
    pub(in crate::state) hovered_fan_hwnd: AtomicIsize,
    pub(in crate::state) fan_stream_wake: Arc<(Mutex<u64>, Condvar)>,
    pub(in crate::state) preview_cache: Arc<crate::state::overlays::WindowPreviewCache>,
    pub(in crate::state) preview_capturer: crate::state::overlays::WindowPreviewBackgroundCapturer,
    pub(in crate::state) preview_warmed_once: AtomicBool,
}

impl Default for WindowFanRuntimeState {
    fn default() -> Self {
        Self {
            window_fan_machine: Mutex::new(WindowFanHoverMachine::new()),
            live_peek: Mutex::new(shell_win32::LivePeekSession::new()),
            fan_request_id: AtomicU64::new(0),
            hovered_fan_hwnd: AtomicIsize::new(0),
            fan_stream_wake: Arc::new((Mutex::new(0), Condvar::new())),
            preview_cache: Arc::new(crate::state::overlays::WindowPreviewCache::default()),
            preview_capturer: crate::state::overlays::WindowPreviewBackgroundCapturer::default(),
            preview_warmed_once: AtomicBool::new(false),
        }
    }
}

#[derive(Default)]
pub(in crate::state) struct WorkareaRuntimeState {
    pub(in crate::state) post_frame0_handoff_done: AtomicBool,
    pub(in crate::state) enforce_menubar_workarea: AtomicBool,
    pub(in crate::state) hide_native_taskbars: AtomicBool,
    pub(in crate::state) reserve_menubar_workarea: AtomicBool,
    pub(in crate::state) reserve_dock_workarea: AtomicBool,
    pub(in crate::state) workarea_topology_epoch: AtomicU64,
    pub(in crate::state) last_applied_workarea_sig: Mutex<Option<WorkAreaTopologySig>>,
    pub(in crate::state) workarea_stop_flag: Mutex<Option<Arc<AtomicBool>>>,
    pub(in crate::state) workarea_setup_thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    pub(in crate::state) runtime_weak: Mutex<Option<Weak<ShellRuntime>>>,
}

pub(in crate::state) struct MonitorTrackingState {
    pub(in crate::state) monitor_topology: RwLock<MonitorTopology>,
    pub(in crate::state) fullscreen_monitors: RwLock<Vec<isize>>,
    pub(in crate::state) focused_fullscreen_monitor: AtomicIsize,
    pub(in crate::state) monitor_window_modes: RwLock<HashMap<isize, MonitorWindowMode>>,
    pub(in crate::state) occluded_monitors: RwLock<HashSet<isize>>,
    pub(in crate::state) multi_monitor_reconcile_due_ms: AtomicU64,
    pub(in crate::state) multi_monitor_reconcile_gen: AtomicU64,
    pub(in crate::state) raw_mouse_dy_handle: Mutex<Option<Arc<AtomicI32>>>,
    pub(in crate::state) raw_mouse_abs_handle: Mutex<Option<Arc<AtomicBool>>>,
}

impl MonitorTrackingState {
    pub(super) fn new(initial_topology: MonitorTopology) -> Self {
        Self {
            monitor_topology: RwLock::new(initial_topology),
            fullscreen_monitors: RwLock::new(Vec::new()),
            focused_fullscreen_monitor: AtomicIsize::new(0),
            monitor_window_modes: RwLock::new(HashMap::new()),
            occluded_monitors: RwLock::new(HashSet::new()),
            multi_monitor_reconcile_due_ms: AtomicU64::new(0),
            multi_monitor_reconcile_gen: AtomicU64::new(0),
            raw_mouse_dy_handle: Mutex::new(None),
            raw_mouse_abs_handle: Mutex::new(None),
        }
    }
}

pub(in crate::state) struct RuntimeShellPrefs {
    pub(in crate::state) window_animation_style: AtomicU8,
    pub(in crate::state) glass_effect_style: AtomicU8,
    pub(in crate::state) glass_blur_strength: AtomicU32,
    pub(in crate::state) glass_refraction_strength: AtomicU32,
    pub(in crate::state) menubar_tray_spacing_dip: AtomicU32,
    pub(in crate::state) menubar_tray_hover_bg: AtomicBool,
    pub(in crate::state) menubar_frosted_bar: AtomicBool,
    pub(in crate::state) launchpad_fullscreen: AtomicBool,
    pub(in crate::state) launchpad_columns: AtomicU8,
    pub(in crate::state) launchpad_rows: AtomicU8,
    pub(in crate::state) game_mode: AtomicBool,
}

impl RuntimeShellPrefs {
    pub(in crate::state) fn from_settings(cfg: &shell_win32::ShellSettings) -> Self {
        Self {
            window_animation_style: AtomicU8::new(cfg.window_animation_style.to_u8()),
            glass_effect_style: AtomicU8::new(cfg.glass_effect_style.to_u8()),
            glass_blur_strength: AtomicU32::new(cfg.glass_blur_strength),
            glass_refraction_strength: AtomicU32::new(cfg.glass_refraction_strength),
            menubar_tray_spacing_dip: AtomicU32::new(cfg.menubar_tray_spacing_dip),
            menubar_tray_hover_bg: AtomicBool::new(cfg.menubar_tray_hover_bg),
            menubar_frosted_bar: AtomicBool::new(cfg.menubar_frosted_bar),
            launchpad_fullscreen: AtomicBool::new(cfg.launchpad_fullscreen),
            launchpad_columns: AtomicU8::new(cfg.launchpad_columns as u8),
            launchpad_rows: AtomicU8::new(cfg.launchpad_rows as u8),
            game_mode: AtomicBool::new(cfg.game_mode),
        }
    }
}

/// Shared runtime hub connecting all Rune shell windows (`menubar` + per-monitor secondary
/// MenuBars, singleton migrating `dock`, `popover`, `spotlight`, `apps_launcher`, `volume_hud`)
/// and Win32 backend services.
pub struct ShellRuntime {
    pub(in crate::state) layout: RwLock<ShellWindowLayout>,
    pub(in crate::state) primary_monitor_id: AtomicIsize,
    pub(in crate::state) active_dock_monitor: AtomicIsize,
    pub(in crate::state) active_focus_monitor: AtomicIsize,
    pub(in crate::state) active_dock_layout: RwLock<ShellWindowLayout>,
    pub(in crate::state) monitor_tracking: MonitorTrackingState,
    pub(in crate::state) workarea_state: WorkareaRuntimeState,
    pub(crate) workarea_setup_in_flight: AtomicBool,
    pub(crate) workarea_setup_dirty: AtomicBool,
    pub(in crate::state) shell_quitting: Arc<AtomicBool>,
    pub is_headless: bool,
    pub icon_store: Arc<UiIconStore>,

    pub menubar_handle: AppHandle<MenuBarState>,
    pub dock_handle: AppHandle<DockState>,
    pub popover_handle: AppHandle<PopoverState>,
    pub spotlight_handle: AppHandle<SpotlightState>,

    pub dock_entries: RwLock<Vec<DockAppEntry>>,
    pub tray_entries: RwLock<Vec<TrayIconEntry>>,
    pub tray_screen_rects: RwLock<TrayScreenRectMap>,
    pub(in crate::state) tray_tracker_rects: Mutex<Option<Arc<RwLock<TrayScreenRectMap>>>>,
    pub tray_layout_store: Mutex<TrayLayoutStore>,
    pub pin_store: Mutex<PinStore>,
    pub recent_store: Mutex<RecentAppStore>,
    pub icon_override_store: Mutex<IconOverrideStore>,
    pub apps_recent_store: Mutex<AppsRecentStore>,
    pub settings_store: Mutex<ShellSettingsStore>,
    pub spotlight_indexer: Option<SpotlightIndexer>,
    pub(in crate::state) apps_launcher_handle: Mutex<Option<AppHandle<AppsLauncherState>>>,
    pub(in crate::state) apps_launcher_toggle_cb: Mutex<Option<AppsLauncherToggleFn>>,
    pub(in crate::state) settings_handle: Mutex<Option<AppHandle<SettingsWindowState>>>,
    pub(in crate::state) settings_open_cb: Mutex<Option<AppsLauncherToggleFn>>,
    pub(in crate::state) wpn_notifications:
        RwLock<HashMap<u32, crate::os_services::wpn::WpnNotification>>,
    pub(in crate::state) secondary_menubar_handles:
        RwLock<HashMap<isize, SecondaryMenuBarHandleEntry>>,
    pub(in crate::state) window_fan: WindowFanRuntimeState,
    pub(in crate::state) raw_tracker_apps: RwLock<Vec<DockAppEntry>>,
    pub(in crate::state) prev_unpinned_running: Mutex<HashMap<String, DockAppEntry>>,

    pub last_system_status: RwLock<SystemStatus>,
    pub last_battery_sample: RwLock<Option<crate::os_services::PowerMeterSample>>,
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
    pub(in crate::state) nc_icon_warm_busy: AtomicBool,
    pub last_media_playback: RwLock<crate::os_services::MediaPlaybackSnapshot>,
    pub last_personalize: RwLock<crate::os_services::PersonalizeSnapshot>,
    pub discovered_uwp_apps: RwLock<Vec<crate::os_services::AppLaunchEntry>>,
    pub(in crate::state) os_services_hub: Mutex<Option<Arc<crate::os_services::OsServicesHub>>>,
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
    pub is_battery_popover_open: AtomicBool,
    pub is_window_fan_open: AtomicBool,
    /// Monotonic deadline (ms) for debounced tray-tooltip GPU release (`0` = none scheduled).
    pub tooltip_release_deadline_ms: AtomicU64,
    /// Shared lock-free Dock hit regions read directly by `WM_NCHITTEST` and the autohide poller.
    pub dock_hit_regions: InteractiveHitRegions,
    pub(in crate::state) dock_surface: DockSurfaceMetricsState,
    /// Coalescing flags preventing background threads from flooding Rune's `WakeEvent::App`.
    pub status_ui_pending: AtomicBool,
    pub cc_ui_pending: AtomicBool,
    pub dock_ui_pending: AtomicBool,
    pub tooltip_release_ui_pending: AtomicBool,
    pub(in crate::state) media_refresh_requested: AtomicBool,
    pub(in crate::state) status_wake: Arc<(Mutex<bool>, Condvar)>,
    pub(in crate::state) pending_ui_dock_items: Mutex<Option<PendingDockUiItems>>,
    pub(in crate::state) last_tray_ui_sig: Mutex<Option<Vec<TrayUiSlotSig>>>,
    /// Live fullscreen suspension state (`true` while MenuBar + Dock are hidden for fullscreen).
    pub fullscreen_active: AtomicBool,
    /// Live desktop icon visibility state.
    pub desktop_icons_visible: AtomicBool,

    pub(in crate::state) core_callbacks: RuntimeCoreCallbacks,
    pub(in crate::state) tray_local_layout_sync_cb: Mutex<Option<TrayLocalLayoutSyncFn>>,
    pub(in crate::state) tray_click_notify_cb: Mutex<Option<TrayClickNotifyFn>>,
    pub(in crate::state) dock_layout_reconfigure_cb: Mutex<Option<DockLayoutReconfigureFn>>,

    /// 3-tier `MotionConfig` (`%APPDATA%\rune-mac-shell\motion_config.json`) + event-driven
    /// directory change watcher (zero `fs::metadata` I/O while idle), shared with `settings.json`.
    pub(in crate::state) motion_state: MotionRuntimeState,
    pub(in crate::state) show_recents: AtomicBool,
    pub(in crate::state) downloads_stack: AtomicBool,
    pub(in crate::state) downloads_folder: RwLock<Option<String>>,
    pub(in crate::state) icon_tiles: AtomicBool,
    pub(in crate::state) show_apps_launcher: AtomicBool,
    pub(in crate::state) separate_spaces: AtomicBool,
    pub(in crate::state) dock_position: RwLock<DockEdge>,
    pub(in crate::state) dock_icon_size_dip: AtomicU32,
    pub(in crate::state) dock_magnify_percent: AtomicU32,
    pub(in crate::state) use_dark_running_dots: AtomicBool,
    pub(in crate::state) menubar_light_wallpaper: AtomicBool,
    pub(in crate::state) dock_attention: DockAttentionState,
    pub do_not_disturb: AtomicBool,
    pub dodge_maximized_enabled: AtomicBool,
    pub option_alt_held: AtomicBool,
    pub popover_hwnd: AtomicIsize,
    pub volume_hud_hwnd: AtomicIsize,
    pub menubar_popover_open: AtomicBool,
    pub(in crate::state) dock_drag: DockDragRuntimeState,
    pub(in crate::state) dock_pill_height_dip_bits: Arc<AtomicU32>,
    pub(in crate::state) dock_live_hit: Arc<RwLock<Option<DockLiveHitSnapshot>>>,
    pub(in crate::state) window_seq_tracker: Mutex<DockWindowSeqTracker>,
    pub(in crate::state) menu_session: Mutex<MenuSessionFsm>,
    pub(in crate::state) volume_override: Mutex<VolumeOverrideTracker>,
    pub(in crate::state) badge_seen: Mutex<BadgeSeenStore>,
    pub(in crate::state) latest_toasts: RwLock<Vec<ActionCenterToast>>,
    pub(in crate::state) dock_badges_enabled: AtomicBool,
    pub(in crate::state) genie_enabled: AtomicBool,
    pub(in crate::state) shell_prefs: RuntimeShellPrefs,
    pub(in crate::state) click_guards: DockClickGuardState,
    pub(in crate::state) core_flags: RuntimeCoreFlags,
    pub(in crate::state) home_indicator: HomeIndicatorRuntimeState,
    pub(crate) widget_summary: RwLock<WidgetRuntimeSummary>,
    pub(crate) desktop_widgets_ctrl: Mutex<Option<Weak<dyn std::any::Any + Send + Sync>>>,
    pub(crate) desktop_widgets_surface_wake:
        OnceLock<shell_compositor::DesktopWidgetsSurfaceWakeHandle>,
    pub(crate) desktop_widgets_handle:
        OnceLock<AppHandle<shell_ui::widget_renderer::DesktopWidgetsState>>,
    pub(crate) secondary_desktop_widgets_surfaces:
        RwLock<HashMap<isize, SecondaryDesktopWidgetsSurfaceEntry>>,
    pub(crate) diag_counters: RuntimeDiagCounters,
}

/// Atomic diagnostic counters tracking runtime reconciliation and popover lifecycle events.
#[derive(Default)]
pub(crate) struct RuntimeDiagCounters {
    pub(crate) mm_reconcile_runs: AtomicU64,
    pub(crate) display_relayout_runs: AtomicU64,
    pub(crate) popover_opens: AtomicU64,
    pub(crate) popover_blank_recoveries: AtomicU64,
}

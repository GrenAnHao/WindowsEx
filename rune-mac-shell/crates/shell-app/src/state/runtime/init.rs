//! `ShellRuntime::new`, store/motion boot helpers, locale switching, auto-hide toggle,
//! genie flag management, and clean shutdown (`quit_shell`).

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock};

use rune::AppHandle;
use shell_compositor::InteractiveHitRegions;
use shell_ui::{DockState, MenuBarState, PopoverState, SpotlightState, UiLocale};
use shell_win32::tray::TrayLayoutStore;
use shell_win32::{
    AppsRecentStore, BadgeSeenStore, DisplayDescriptor, DockAppEntry, GlassEffectStyle,
    IconOverrideStore, MediaStatus, MenuSessionFsm, MonitorMetrics, MonitorTopology, PinStore,
    RecentAppStore, ShellSettingsStore, SpotlightIndexer, SystemLocale, SystemStatus,
    TrayProxyMode, WifiStatus, WindowAnimationStyle, format_macos_datetime_for_locale,
    initial_recycle_bin_status, query_system_min_animate, query_system_reduce_motion,
    query_system_reduce_transparency,
};

use super::motion::{
    compute_window_animations_disabled, default_motion_config_path, load_or_init_motion_config_at,
};
use super::types::{
    DockAttentionState, DockClickGuardState, DockDragRuntimeState, DockSurfaceMetricsState,
    HomeIndicatorRuntimeState, MonitorTrackingState, MotionRuntimeState, RuntimeCoreCallbacks,
    RuntimeCoreFlags, RuntimeDiagCounters, RuntimeShellPrefs, ShellRuntime, WidgetRuntimeSummary,
    WindowFanRuntimeState, WorkareaRuntimeState,
};

/// Maps a [`UiLocale`] from `shell-ui` to its corresponding [`SystemLocale`] in `shell-win32`.
#[inline]
pub const fn ui_to_system_locale(locale: UiLocale) -> SystemLocale {
    match locale {
        UiLocale::ZhCn => SystemLocale::ZhCn,
        UiLocale::ZhTw => SystemLocale::ZhTw,
        UiLocale::ZhHk => SystemLocale::ZhHk,
        UiLocale::EnUs => SystemLocale::EnUs,
    }
}

/// Maps a [`SystemLocale`] from `shell-win32` to its corresponding [`UiLocale`] in `shell-ui`.
#[inline]
pub const fn system_to_ui_locale(locale: SystemLocale) -> UiLocale {
    match locale {
        SystemLocale::ZhCn => UiLocale::ZhCn,
        SystemLocale::ZhTw => UiLocale::ZhTw,
        SystemLocale::ZhHk => UiLocale::ZhHk,
        SystemLocale::EnUs => UiLocale::EnUs,
    }
}
use crate::layout::ShellWindowLayout;
use crate::os_services::{
    BluetoothDevicesSnapshot, BluetoothStatusSnapshot, EthernetStatusSnapshot,
    HotspotStatusSnapshot, MediaPlaybackSnapshot, NetworkStatusSnapshot, PersonalizeSnapshot,
    SystemNotificationsSnapshot,
};
use crate::state::dock::DockWindowSeqTracker;
use crate::state::icons::UiIconStore;
use crate::state::menubar::VolumeOverrideTracker;

struct RuntimeBootStores {
    recent_store: RecentAppStore,
    icon_override_store: IconOverrideStore,
    tray_layout_store: TrayLayoutStore,
    apps_recent_store: AppsRecentStore,
    badge_seen: BadgeSeenStore,
}

fn headless_store_path(stem: &str) -> PathBuf {
    std::env::temp_dir().join(format!("{stem}_{}.json", std::process::id()))
}

fn init_runtime_stores(is_headless: bool) -> RuntimeBootStores {
    if is_headless {
        RuntimeBootStores {
            recent_store: RecentAppStore::load_or_empty_at(headless_store_path(
                "rune_shell_headless_recents",
            )),
            icon_override_store: IconOverrideStore::load_or_empty_at(headless_store_path(
                "rune_shell_headless_icon_overrides",
            )),
            tray_layout_store: TrayLayoutStore::load_at(headless_store_path(
                "rune_shell_headless_tray_layout",
            )),
            apps_recent_store: AppsRecentStore::load_or_empty_at(headless_store_path(
                "rune_shell_headless_apps_recent",
            )),
            badge_seen: BadgeSeenStore::default(),
        }
    } else {
        RuntimeBootStores {
            recent_store: RecentAppStore::load_or_empty(),
            icon_override_store: IconOverrideStore::load_or_empty(),
            tray_layout_store: TrayLayoutStore::load_default(),
            apps_recent_store: AppsRecentStore::load_or_empty(),
            badge_seen: BadgeSeenStore::load_or_init(),
        }
    }
}

fn init_motion_and_personalize(
    genie_enabled: bool,
    is_headless: bool,
    initial_locale: UiLocale,
    settings_store: &ShellSettingsStore,
    spotlight_indexer: &Option<SpotlightIndexer>,
) -> (MotionRuntimeState, PersonalizeSnapshot) {
    let settings_mtime = if is_headless {
        None
    } else {
        fs::metadata(settings_store.path())
            .ok()
            .and_then(|m| Some((m.modified().ok()?, m.len())))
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
        PersonalizeSnapshot::default()
    } else {
        crate::os_services::registry::read_personalize_snapshot()
    };
    let os_reduce_transparency = if is_headless {
        false
    } else {
        !initial_personalize.enable_transparency || query_system_reduce_transparency()
    };
    let remote_rdp_session = if is_headless {
        false
    } else {
        shell_win32::query_is_remote_rdp_session()
    };
    super::motion::publish_remote_rdp_session_global(remote_rdp_session);
    if let Some(ref idx) = *spotlight_indexer {
        idx.set_locale(ui_to_system_locale(initial_locale));
    }
    let motion_state = MotionRuntimeState {
        motion_config: RwLock::new(motion_cfg),
        motion_config_mtime: Mutex::new(motion_mtime),
        settings_file_mtime: Mutex::new(settings_mtime),
        motion_config_watcher: Mutex::new(None),
        motion_config_watcher_inited: AtomicBool::new(false),
        os_reduce_motion: AtomicBool::new(os_reduce_motion),
        os_min_animate: AtomicBool::new(os_min_animate),
        effective_reduce_motion: AtomicBool::new(effective_reduce_motion),
        window_animations_disabled: Arc::new(AtomicBool::new(window_animations_disabled)),
        os_reduce_transparency: AtomicBool::new(os_reduce_transparency),
        remote_rdp_session: AtomicBool::new(remote_rdp_session),
    };
    (motion_state, initial_personalize)
}

fn initial_monitor_topology(layout: ShellWindowLayout) -> MonitorTopology {
    let init_mon_metrics = MonitorMetrics::from_raw(
        layout.monitor_origin.0,
        layout.monitor_origin.1,
        layout.monitor_origin.0 + layout.monitor_size_px.0 as i32,
        layout.monitor_origin.1 + layout.monitor_size_px.1 as i32,
        (layout.scale * 96.0).round() as u32,
    );
    MonitorTopology::from_descriptors(vec![DisplayDescriptor {
        hmonitor: 0,
        is_primary: true,
        metrics: init_mon_metrics,
    }])
}

struct RuntimeBootContext {
    cfg: shell_win32::ShellSettings,
    stores: RuntimeBootStores,
    motion_state: MotionRuntimeState,
    workarea_state: WorkareaRuntimeState,
    monitor_tracking: MonitorTrackingState,
    dock_surface: DockSurfaceMetricsState,
    dock_pill_height_dip_bits: Arc<AtomicU32>,
    core_flags: RuntimeCoreFlags,
    shell_prefs: RuntimeShellPrefs,
    initial_personalize: PersonalizeSnapshot,
    initial_status: SystemStatus,
    initial_raw_apps: Vec<DockAppEntry>,
    initial_unpinned_running: HashMap<String, DockAppEntry>,
}

fn prepare_runtime_boot_context(
    layout: ShellWindowLayout,
    is_headless: bool,
    initial_locale: UiLocale,
    settings_store: &ShellSettingsStore,
    spotlight_indexer: &Option<SpotlightIndexer>,
    initial_entries: &[DockAppEntry],
) -> RuntimeBootContext {
    let cfg = settings_store.settings().clone().normalized();
    // Zero synchronous Win32/COM/Wlan/LCD/SHQueryRecycleBinW calls during `ShellRuntime::new`
    // so MenuBar & Dock Frame 0 render immediately (`< 500ms` cold-start budget). Live values
    // are populated asynchronously by background services right after Dock Frame 0 presents.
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
        formatted_datetime: format_macos_datetime_for_locale(ui_to_system_locale(initial_locale)),
    };
    let stores = init_runtime_stores(is_headless);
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
    let (motion_state, initial_personalize) = init_motion_and_personalize(
        cfg.genie_enabled,
        is_headless,
        initial_locale,
        settings_store,
        spotlight_indexer,
    );
    let workarea_state = WorkareaRuntimeState::default();
    workarea_state
        .reserve_menubar_workarea
        .store(cfg.reserve_menubar_workarea, Ordering::Release);
    workarea_state
        .reserve_dock_workarea
        .store(cfg.reserve_dock_workarea, Ordering::Release);
    let shell_prefs = RuntimeShellPrefs::from_settings(&cfg);
    RuntimeBootContext {
        dock_pill_height_dip_bits: Arc::new(AtomicU32::new(
            layout.current_dock_pill_height_dip().to_bits(),
        )),
        dock_surface: DockSurfaceMetricsState::new(layout.dock_pos_px),
        monitor_tracking: MonitorTrackingState::new(initial_monitor_topology(layout)),
        core_flags: RuntimeCoreFlags::new(initial_locale, cfg.tray_proxy_on_demand),
        cfg,
        stores,
        motion_state,
        workarea_state,
        shell_prefs,
        initial_personalize,
        initial_status,
        initial_raw_apps,
        initial_unpinned_running,
    }
}

impl ShellRuntime {
    #[allow(clippy::too_many_arguments)]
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
        let b = prepare_runtime_boot_context(
            layout,
            is_headless,
            initial_locale,
            &settings_store,
            &spotlight_indexer,
            &initial_entries,
        );
        Self {
            layout: RwLock::new(layout),
            primary_monitor_id: AtomicIsize::new(0),
            active_dock_monitor: AtomicIsize::new(0),
            active_focus_monitor: AtomicIsize::new(0),
            active_dock_layout: RwLock::new(layout),
            monitor_tracking: b.monitor_tracking,
            workarea_state: b.workarea_state,
            workarea_setup_in_flight: AtomicBool::new(false),
            workarea_setup_dirty: AtomicBool::new(false),
            shell_quitting: Arc::new(AtomicBool::new(false)),
            is_headless,
            icon_store,
            menubar_handle,
            dock_handle,
            popover_handle,
            spotlight_handle,
            dock_entries: RwLock::new(initial_entries),
            tray_entries: RwLock::new(Vec::new()),
            tray_screen_rects: RwLock::new(Default::default()),
            tray_tracker_rects: Mutex::new(None),
            tray_layout_store: Mutex::new(b.stores.tray_layout_store),
            pin_store: Mutex::new(pin_store),
            recent_store: Mutex::new(b.stores.recent_store),
            icon_override_store: Mutex::new(b.stores.icon_override_store),
            apps_recent_store: Mutex::new(b.stores.apps_recent_store),
            settings_store: Mutex::new(settings_store),
            spotlight_indexer,
            apps_launcher_handle: Mutex::new(None),
            apps_launcher_toggle_cb: Mutex::new(None),
            settings_handle: Mutex::new(None),
            settings_open_cb: Mutex::new(None),
            wpn_notifications: RwLock::new(HashMap::new()),
            secondary_menubar_handles: RwLock::new(HashMap::new()),
            window_fan: WindowFanRuntimeState::default(),
            raw_tracker_apps: RwLock::new(b.initial_raw_apps),
            prev_unpinned_running: Mutex::new(b.initial_unpinned_running),
            last_system_status: RwLock::new(b.initial_status),
            last_battery_sample: RwLock::new(None),
            last_media_status: RwLock::new(MediaStatus::default()),
            last_recycle_status: RwLock::new(initial_recycle_bin_status()),
            // Populated asynchronously after Dock Frame 0 (`WlanOpenHandle` & `\\.\LCD`).
            last_wifi_status: RwLock::new(WifiStatus::default()),
            last_network_status: RwLock::new(NetworkStatusSnapshot::default()),
            last_ethernet_status: RwLock::new(EthernetStatusSnapshot::default()),
            last_wifi_networks: RwLock::new(Vec::new()),
            last_wifi_radio_on: AtomicBool::new(false),
            last_bluetooth_status: RwLock::new(BluetoothStatusSnapshot::default()),
            last_bluetooth_devices: RwLock::new(BluetoothDevicesSnapshot::default()),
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
            last_hotspot: RwLock::new(HotspotStatusSnapshot::default()),
            last_notifications: RwLock::new(SystemNotificationsSnapshot::default()),
            nc_expanded_groups: RwLock::new(Vec::new()),
            nc_icon_warm_busy: AtomicBool::new(false),
            last_media_playback: RwLock::new(MediaPlaybackSnapshot::default()),
            last_personalize: RwLock::new(b.initial_personalize),
            discovered_uwp_apps: RwLock::new(Vec::new()),
            os_services_hub: Mutex::new(None),
            last_brightness: AtomicU8::new(u8::MAX),
            cc_sound_outputs_expanded: AtomicBool::new(false),
            cc_active_hmonitor: AtomicIsize::new(0),
            active_foreground_hwnd: AtomicIsize::new(0),
            last_target_hwnd: AtomicIsize::new(0),
            menubar_hwnd: AtomicIsize::new(0),
            dock_hwnd: AtomicIsize::new(0),
            dock_auto_hide_enabled: AtomicBool::new(initial_dock_auto_hide),
            dock_currently_hidden: AtomicBool::new(false),
            dock_dodge_active: AtomicBool::new(false),
            dock_peek_active: AtomicBool::new(false),
            popover_open: AtomicBool::new(false),
            dock_popover_open: AtomicBool::new(false),
            is_control_center_open: Arc::new(AtomicBool::new(false)),
            is_network_menu_open: AtomicBool::new(false),
            is_notification_center_open: AtomicBool::new(false),
            is_battery_popover_open: AtomicBool::new(false),
            is_window_fan_open: AtomicBool::new(false),
            tooltip_release_deadline_ms: AtomicU64::new(0),
            dock_hit_regions: InteractiveHitRegions::new(),
            dock_surface: b.dock_surface,
            status_ui_pending: AtomicBool::new(false),
            cc_ui_pending: AtomicBool::new(false),
            dock_ui_pending: AtomicBool::new(false),
            tooltip_release_ui_pending: AtomicBool::new(false),
            media_refresh_requested: AtomicBool::new(false),
            status_wake: Arc::new((Mutex::new(false), Condvar::new())),
            pending_ui_dock_items: Mutex::new(None),
            last_tray_ui_sig: Mutex::new(None),
            fullscreen_active: AtomicBool::new(false),
            desktop_icons_visible: AtomicBool::new(true),
            core_callbacks: RuntimeCoreCallbacks::default(),
            tray_local_layout_sync_cb: Mutex::new(None),
            tray_click_notify_cb: Mutex::new(None),
            dock_layout_reconfigure_cb: Mutex::new(None),
            motion_state: b.motion_state,
            show_recents: AtomicBool::new(b.cfg.show_recents),
            downloads_stack: AtomicBool::new(b.cfg.downloads_stack),
            downloads_folder: RwLock::new(b.cfg.downloads_folder),
            icon_tiles: AtomicBool::new(b.cfg.icon_tiles),
            show_apps_launcher: AtomicBool::new(b.cfg.show_apps_launcher),
            separate_spaces: AtomicBool::new(b.cfg.separate_spaces),
            dock_position: RwLock::new(b.cfg.dock_position),
            dock_icon_size_dip: AtomicU32::new(b.cfg.dock_icon_size_dip),
            dock_magnify_percent: AtomicU32::new(b.cfg.dock_magnify_percent),
            use_dark_running_dots: AtomicBool::new(false),
            menubar_light_wallpaper: AtomicBool::new(false),
            dock_attention: DockAttentionState::default(),
            do_not_disturb: AtomicBool::new(false),
            dodge_maximized_enabled: AtomicBool::new(b.cfg.dodge_maximized),
            option_alt_held: AtomicBool::new(false),
            popover_hwnd: AtomicIsize::new(0),
            volume_hud_hwnd: AtomicIsize::new(0),
            menubar_popover_open: AtomicBool::new(false),
            dock_drag: DockDragRuntimeState::default(),
            dock_pill_height_dip_bits: b.dock_pill_height_dip_bits,
            dock_live_hit: Arc::new(RwLock::new(None)),
            window_seq_tracker: Mutex::new(DockWindowSeqTracker::default()),
            menu_session: Mutex::new(MenuSessionFsm::new()),
            volume_override: Mutex::new(VolumeOverrideTracker::default()),
            badge_seen: Mutex::new(b.stores.badge_seen),
            latest_toasts: RwLock::new(Vec::new()),
            dock_badges_enabled: AtomicBool::new(b.cfg.dock_badges_enabled),
            genie_enabled: AtomicBool::new(b.cfg.genie_enabled),
            shell_prefs: b.shell_prefs,
            click_guards: DockClickGuardState::default(),
            core_flags: b.core_flags,
            home_indicator: HomeIndicatorRuntimeState::default(),
            widget_summary: RwLock::new(WidgetRuntimeSummary::default()),
            desktop_widgets_ctrl: Mutex::new(None),
            desktop_widgets_surface_wake: OnceLock::new(),
            desktop_widgets_handle: OnceLock::new(),
            secondary_desktop_widgets_surfaces: RwLock::new(HashMap::new()),
            diag_counters: RuntimeDiagCounters::default(),
        }
    }

    /// Records one completed multi-monitor reconcile pass and returns the updated counter.
    #[inline]
    pub fn record_mm_reconcile_run(&self) -> u64 {
        self.diag_counters.mm_reconcile_runs.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// Returns total completed multi-monitor reconcile passes since startup.
    #[inline]
    pub fn mm_reconcile_run_count(&self) -> u64 {
        self.diag_counters.mm_reconcile_runs.load(Ordering::Relaxed)
    }

    /// Records one live display-layout relocation pass and returns the updated counter.
    #[inline]
    pub fn record_display_relayout_run(&self) -> u64 {
        self.diag_counters.display_relayout_runs.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// Returns total live display-layout relocation passes since startup.
    #[inline]
    pub fn display_relayout_run_count(&self) -> u64 {
        self.diag_counters.display_relayout_runs.load(Ordering::Relaxed)
    }

    /// Records one popover open/show transition and returns the updated counter.
    #[inline]
    pub fn record_popover_open(&self) -> u64 {
        self.diag_counters.popover_opens.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// Returns total popover opens recorded since startup.
    #[inline]
    pub fn popover_open_count(&self) -> u64 {
        self.diag_counters.popover_opens.load(Ordering::Relaxed)
    }

    /// Records a blank-popover guard recovery and returns the updated counter.
    #[inline]
    pub fn record_popover_blank_recovery(&self) -> u64 {
        self.diag_counters.popover_blank_recoveries.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// Returns total blank-popover guard recoveries recorded since startup.
    #[inline]
    pub fn popover_blank_recovery_count(&self) -> u64 {
        self.diag_counters.popover_blank_recoveries.load(Ordering::Relaxed)
    }

    /// Returns the number of live Home Indicator overlay windows across monitors.
    pub fn home_indicator_surface_count(&self) -> usize {
        self.home_indicator
            .home_indicator_hwnds
            .read()
            .map(|m| m.len())
            .unwrap_or(0)
    }

    /// Returns the number of live secondary-monitor desktop-widgets SwapChain surfaces.
    pub fn secondary_desktop_widgets_surface_count(&self) -> usize {
        self.secondary_desktop_widgets_surfaces
            .read()
            .map(|m| m.len())
            .unwrap_or(0)
    }

    /// Returns the configured [`TrayProxyMode`] (honoring `RUNE_SHELL_TRAY_PROXY_MODE=ondemand`).
    pub fn tray_proxy_mode(&self) -> TrayProxyMode {
        let env_ondemand = std::env::var("RUNE_SHELL_TRAY_PROXY_MODE")
            .ok()
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("ondemand"));
        if env_ondemand || self.core_flags.tray_proxy_on_demand.load(Ordering::Acquire) {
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

    /// Resolves `shell_win32::GlassEffectStyle` for [`ShellRuntime`].
    #[inline]
    pub fn glass_effect_style(&self) -> GlassEffectStyle {
        GlassEffectStyle::from_u8(self.shell_prefs.glass_effect_style.load(Ordering::Acquire))
    }

    /// Returns the configured backdrop blur strength percentage (`25..=150`).
    #[inline]
    pub fn glass_blur_strength(&self) -> u32 {
        self.shell_prefs.glass_blur_strength.load(Ordering::Acquire)
    }

    /// Updates Shell's `genie_enabled` switch, synchronizes [`Self::window_animation_style`], and
    /// refreshes [`Self::are_window_animations_disabled`].
    #[allow(dead_code)]
    pub fn set_genie_enabled(&self, enabled: bool) {
        self.genie_enabled.store(enabled, Ordering::Release);
        let next_style = if !enabled {
            WindowAnimationStyle::Off
        } else {
            let cur = self.window_animation_style();
            if cur == WindowAnimationStyle::Off {
                WindowAnimationStyle::Genie
            } else {
                cur
            }
        };
        self.shell_prefs
            .window_animation_style
            .store(next_style.to_u8(), Ordering::Release);
        if let Some(client) = self.genie_client() {
            client.set_animation_style(next_style);
        }
        self.recompute_window_animations_disabled();
        let ui_anim = super::motion::win32_to_ui_anim_style(next_style);
        self.popover_handle.update(move |state, _| {
            if let shell_ui::PopoverContent::ControlCenter(ref mut cc) = state.content {
                cc.window_animation_style = ui_anim;
            }
        });
    }

    /// Returns the active [`WindowAnimationStyle`].
    #[inline]
    pub fn window_animation_style(&self) -> WindowAnimationStyle {
        WindowAnimationStyle::from_u8(
            self.shell_prefs
                .window_animation_style
                .load(Ordering::Acquire),
        )
    }

    /// Persists and applies a new [`WindowAnimationStyle`] immediately across runtime & GPU actor.
    pub fn set_window_animation_style(&self, style: WindowAnimationStyle) {
        self.shell_prefs
            .window_animation_style
            .store(style.to_u8(), Ordering::Release);
        self.genie_enabled
            .store(style != WindowAnimationStyle::Off, Ordering::Release);
        if let Some(client) = self.genie_client() {
            client.set_animation_style(style);
        }
        let _ = self.persist_settings_mutation("window_animation_style", |store| {
            store.set_window_animation_style(style)
        });
        self.recompute_window_animations_disabled();
        let ui_anim = super::motion::win32_to_ui_anim_style(style);
        self.popover_handle.update(move |state, _| {
            if let shell_ui::PopoverContent::ControlCenter(ref mut cc) = state.content {
                cc.window_animation_style = ui_anim;
            }
        });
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
        self.motion_state
            .window_animations_disabled
            .load(Ordering::Acquire)
    }

    /// Returns the shared lock-free [`Arc<AtomicBool>`] mirrored to `GenieMinimizeHook` and
    /// `GenieActorGuard` so capture/overlay bypass reacts instantaneously without polling.
    #[inline]
    pub fn window_animations_disabled_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.motion_state.window_animations_disabled)
    }

    /// Returns the cached OS `SPI_GETANIMATION` `ANIMATIONINFO.iMinAnimate != 0` state.
    #[allow(dead_code)]
    #[inline]
    pub fn os_min_animate_enabled(&self) -> bool {
        self.motion_state.os_min_animate.load(Ordering::Acquire)
    }

    pub(in crate::state) fn recompute_window_animations_disabled(&self) -> bool {
        let cfg = self.current_motion_config();
        let disabled = compute_window_animations_disabled(
            self.genie_enabled.load(Ordering::Acquire),
            cfg.reduce_motion_override,
            self.motion_state
                .effective_reduce_motion
                .load(Ordering::Acquire),
            !self.motion_state.os_reduce_motion.load(Ordering::Acquire),
            self.motion_state.os_min_animate.load(Ordering::Acquire),
        );
        self.motion_state
            .window_animations_disabled
            .store(disabled, Ordering::Release);
        disabled
    }

    /// Registers or clears the shared live GPU [`crate::genie_actor::GenieActorClient`].
    pub fn set_genie_client(&self, client: Option<crate::genie_actor::GenieActorClient>) {
        if let Some(ref c) = client {
            c.set_animation_style(self.window_animation_style());
        }
        if let Ok(mut guard) = self.core_flags.genie_client_slot.lock() {
            *guard = client;
        }
    }

    /// Returns a cloned handle to the live GPU [`crate::genie_actor::GenieActorClient`], if active.
    pub fn genie_client(&self) -> Option<crate::genie_actor::GenieActorClient> {
        self.core_flags
            .genie_client_slot
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
    }

    /// Registers or clears the shared live [`crate::os_services::stage_manager::service::StageManagerHandle`].
    pub fn set_stage_manager_handle(
        &self,
        handle: Option<crate::os_services::stage_manager::service::StageManagerHandle>,
    ) {
        if let Ok(mut guard) = self.core_flags.stage_manager_slot.lock() {
            *guard = handle;
        }
    }

    /// Returns a cloned handle to the live Stage Manager service, if active.
    pub fn stage_manager_handle(
        &self,
    ) -> Option<crate::os_services::stage_manager::service::StageManagerHandle> {
        self.core_flags
            .stage_manager_slot
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
    }

    /// Synchronously advances the global focus-intent generation at the moment of a user
    /// window-switch / launch / restore / minimize action so any older in-flight Genie restore
    /// animation cannot steal foreground focus upon completion.
    #[inline]
    pub fn advance_focus_intent_gen(&self) -> u64 {
        shell_win32::next_focus_intent_gen()
    }

    /// Reads the current global focus-intent generation without advancing it.
    #[inline]
    #[allow(dead_code)]
    pub fn current_focus_intent_gen(&self) -> u64 {
        shell_win32::current_focus_intent_gen()
    }

    /// Returns the active [`UiLocale`].
    #[inline]
    pub fn locale(&self) -> UiLocale {
        UiLocale::from_u8(self.core_flags.locale_code.load(Ordering::Acquire))
    }

    /// Returns the active [`SystemLocale`].
    #[inline]
    pub fn system_locale(&self) -> SystemLocale {
        ui_to_system_locale(self.locale())
    }

    /// Returns `true` when the active [`UiLocale`] is Simplified or Traditional Chinese.
    #[inline]
    pub fn is_zh(&self) -> bool {
        self.locale().is_chinese()
    }

    /// Atomically updates the active [`UiLocale`], persists to `settings.json` (in live mode),
    /// updates `SpotlightIndexer`, and pushes the new locale to `MenuBar`, `Dock`, and `Popover`.
    pub fn set_locale(&self, locale: UiLocale) {
        self.core_flags
            .locale_code
            .store(locale.to_u8(), Ordering::Release);

        let _ = self.persist_settings_mutation("language", |store| {
            store.set_language(locale.code())
        });

        let sys_locale = ui_to_system_locale(locale);
        if let Some(ref idx) = self.spotlight_indexer {
            idx.set_locale(sys_locale);
        }

        let clock_text = format_macos_datetime_for_locale(sys_locale);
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

    /// Enables/disables Dock Always Auto-Hide explicitly, persists to settings, updates Dock
    /// visibility, and immediately refreshes system WorkArea so hidden Dock never wastes bottom space.
    pub fn set_dock_auto_hide(&self, next: bool) -> bool {
        let prev = self.dock_auto_hide_enabled.swap(next, Ordering::AcqRel);
        let _ = self.persist_settings_mutation("dock_auto_hide", |store| {
            store.set_dock_auto_hide(next)
        });

        if !next && !self.dock_dodge_active.load(Ordering::Acquire) {
            self.dock_currently_hidden.store(false, Ordering::Release);
            let sync_cb = self
                .core_callbacks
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
        if prev != next {
            shell_win32::log_event("settings", format!("dock_auto_hide={next}"));
            self.request_workarea_setup_if_active();
            self.notify_autohide_poller();
        }
        next
    }

    /// Toggles Smart Auto-Hide mode on/off, persists to `ShellSettingsStore`, and returns the new state.
    pub fn toggle_dock_auto_hide(&self) -> bool {
        let next = !self.dock_auto_hide_enabled.load(Ordering::Acquire);
        self.set_dock_auto_hide(next)
    }

    /// Returns `true` once [`Self::quit_shell`] has initiated shell shutdown.
    #[inline]
    pub fn is_shell_quitting(&self) -> bool {
        self.shell_quitting.load(Ordering::Acquire)
    }

    /// Cleanly restores Explorer & quits the entire multi-window Rune shell.
    pub fn quit_shell(&self) {
        self.shell_quitting.store(true, Ordering::SeqCst);
        let _ = self.invalidate_fan_requests();
        self.workarea_state
            .enforce_menubar_workarea
            .store(false, Ordering::SeqCst);
        if let Some(flag) = self.workarea_stop_flag() {
            flag.store(true, Ordering::SeqCst);
        }
        if let Ok(store) = self.recent_store.lock() {
            let _ = store.flush();
        }
        if !self.is_headless {
            shell_win32::emergency_restore_all();
        }
        self.menubar_handle.quit();
        self.wake_menubar_surface();
    }
}

//! Batch 3 (P2 — `dock-p2-fan-apps-multimonitor`) & multi-monitor integration tests + GPU probes:
//! - Window Fan hover-dwell (`400 ms`), once-per-visit, `150 ms` seam-crossing grace, drag/menu
//!   suppression, monotonic `fan_request_id` cancellation, and frame-0 icon-fallback cards (`<= 8`).
//! - Dock Apps Launcher virtual `rune:apps` pin lifecycle, non-empty search overriding category
//!   chips (`#40`), `AppsRecentStore` (max 6 MRU), live Pin/Unpin sync, and monitor-aware placement.
//! - Multi-monitor macOS cardinality (`N` MenuBars + `1` global singleton migrating Dock):
//!   per-monitor MenuBar reconcile/debounce/dimming (`0.55`), horizontal mixed-DPI summon/push
//!   migration, per-monitor `usable_desktop_rect_for_monitor`, vertical stacked/overhang bottom-edge
//!   detection, drag/sweep suppression, hot-unplug primary fallback, and `dock_cfg:separate_spaces`.
//! - Headless GPU visual snapshot probes for mixed-DPI singleton Dock, active vs `0.55`-dimmed
//!   MenuBar foreground polarity, Window Fan flyout, and Apps Launcher grid.

#[allow(dead_code)]
#[path = "../../src/apps_launcher.rs"]
mod apps_launcher;
#[allow(dead_code)]
#[path = "../../src/genie_actor/mod.rs"]
mod genie_actor;
#[allow(dead_code)]
#[path = "../../src/layout/mod.rs"]
mod layout;
#[allow(dead_code)]
#[path = "../../src/multi_monitor.rs"]
mod multi_monitor;
#[allow(dead_code)]
#[path = "../../src/os_services/mod.rs"]
mod os_services;
#[allow(dead_code)]
#[path = "../../src/popovers/mod.rs"]
mod popovers;
#[allow(dead_code)]
#[path = "../../src/spotlight.rs"]
mod spotlight;
#[allow(dead_code)]
#[path = "../../src/widgets/mod.rs"]
mod widgets;
#[allow(dead_code)]
#[path = "../../src/state/mod.rs"]
mod state;
#[allow(dead_code)]
#[path = "../../src/watchdog.rs"]
mod watchdog;

pub(crate) use std::collections::HashMap;
pub(crate) use std::fs;
pub(crate) use std::path::PathBuf;
pub(crate) use std::sync::Arc;

pub(crate) use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};
pub(crate) use rune::{App, AppSpec, Env, Runtime};
pub(crate) use shell_compositor::PopoverAnchor;
pub(crate) use shell_ui::{
    APPS_LAUNCHER_HEIGHT_DIP, APPS_LAUNCHER_WIDTH_DIP, AppsLauncherCallbacks,
    AppsLauncherCategory, AppsLauncherItem, AppsLauncherState, CONTROL_CENTER_TOTAL_HEIGHT_DIP,
    CONTROL_CENTER_WIDTH_DIP, DOCK_WINDOW_HEIGHT_DIP, DockCallbacks, DockItemState,
    DockLayoutConfig, DockState, DownloadsStackViewState, MENUBAR_HEIGHT_DIP,
    MENUBAR_INACTIVE_FOREGROUND_ALPHA, MenuBarBackdropMode, MenuBarState,
    POPOVER_SHADOW_MARGIN_DIP, PopoverCallbacks, PopoverContent, PopoverMenuItem, PopoverState,
    RecycleBinViewState, RgbaImage, SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP, SPOTLIGHT_WIDTH_DIP,
    SpotlightState, UiLocale, WINDOW_FAN_MAX_CARDS, WindowFanCard, apps_launcher_view,
    build_dock_settings_menu_full, compute_popover_size_dip, dock_view, is_virtual_apps_launcher_id,
    menubar_view, parse_window_fan_action, popover_view, spotlight_view,
};
pub(crate) use shell_win32::{
    APPS_LAUNCHER_APP_ID, AppCategory, AppsRecentRecord, AppsRecentStore, DisplayDescriptor,
    DockAppEntry, DockEdge, DockMigrationAction, DockMigrationConfig, DockMigrationController,
    DockMigrationInput, DockWindowItem, IconOverrideStore, IconRgba, MonitorMetrics,
    MonitorTopology, PinStore, PinnedShortcut, RecentAppStore, ShellSettings,
    ShellSettingsStore, SpotlightEntry, SpotlightItemKind, apply_squircle_tile,
    build_apps_launcher_icon, encode_rgba_png_wic,
};

pub(crate) use apps_launcher::{
    compute_apps_launcher_card_rect_px, filter_apps_for_launcher,
    resolve_pinned_launcher_item_ids,
};
pub(crate) use layout::compute_shell_layout;
pub(crate) use multi_monitor::{
    MULTI_MONITOR_RECONCILE_DEBOUNCE_MS, MultiMonitorReconcileScheduler, MultiMonitorSurfaceCounts,
    compute_monitor_shell_layout, filter_fullscreen_monitors, format_secondary_menubar_window_key,
    plan_secondary_menubar_reconciliation,
};
pub(crate) use popovers::{build_window_fan_content, compute_dock_popover_rects_px};
pub(crate) use state::{
    ShellRuntime, UiIconStore, WINDOW_FAN_SEAM_GRACE_MS, WindowFanAction, WindowFanHoveredSlot,
    WindowFanTickInput, sync_apps_launcher_pin,
};

mod apps_launcher_tests;
mod gpu_snapshots;
mod multi_monitor_tests;
mod window_fan;

struct TempPathsGuard {
    files: Vec<PathBuf>,
}

impl TempPathsGuard {
    fn new() -> Self {
        Self { files: Vec::new() }
    }

    fn push_file(&mut self, p: PathBuf) {
        self.files.push(p);
    }
}

impl Drop for TempPathsGuard {
    fn drop(&mut self) {
        for f in &self.files {
            let _ = fs::remove_file(f);
        }
    }
}

pub(crate) fn make_pin(id: &str, title: &str) -> PinnedShortcut {
    PinnedShortcut {
        app_id: id.to_string(),
        title: title.to_string(),
        exe_path: Some(PathBuf::from(format!("C:\\Apps\\{id}.exe"))),
        launch_path: PathBuf::from(format!("C:\\Apps\\{id}.exe")),
        profile_directory: None,
    }
}

pub(crate) fn make_multi_window_entry(
    id: &str,
    title: &str,
    is_pinned: bool,
    window_count: usize,
) -> DockAppEntry {
    let windows: Vec<DockWindowItem> = (0..window_count)
        .map(|i| DockWindowItem {
            hwnd: 5000 + i as isize,
            title: format!("{title} — Window {}", i + 1),
            is_active: i == 0,
            is_minimized: i % 2 == 1,
        })
        .collect();
    let hwnds: Vec<isize> = windows.iter().map(|w| w.hwnd).collect();
    DockAppEntry {
        app_id: id.to_string(),
        title: title.to_string(),
        exe_path: Some(PathBuf::from(format!("C:\\Apps\\{id}.exe"))),
        launch_path: Some(PathBuf::from(format!("C:\\Apps\\{id}.exe"))),
        hwnds,
        windows,
        is_pinned,
        is_running: window_count > 0,
        is_active: window_count > 0,
        is_flashing: false,
        unread_count: 0,
        first_seen_seq: 1,
    }
}

pub(crate) struct TestP2Fixture {
    pub(crate) runtime: Arc<ShellRuntime>,
    _guard: TempPathsGuard,
}

pub(crate) fn build_p2_runtime(
    tag: &str,
    pins: Vec<PinnedShortcut>,
    entries: Vec<DockAppEntry>,
) -> TestP2Fixture {
    let mut guard = TempPathsGuard::new();
    let temp = std::env::temp_dir();
    let pid = std::process::id();
    let settings_path = temp.join(format!("rune_shell_p2_{tag}_{pid}_settings.json"));
    let pins_path = temp.join(format!("rune_shell_p2_{tag}_{pid}_pins.json"));
    let recents_path = temp.join(format!("rune_shell_p2_{tag}_{pid}_recents.json"));
    let overrides_path = temp.join(format!("rune_shell_p2_{tag}_{pid}_overrides.json"));
    let apps_recent_path = temp.join(format!("rune_shell_p2_{tag}_{pid}_apps_recent.json"));
    for p in [
        &settings_path,
        &pins_path,
        &recents_path,
        &overrides_path,
        &apps_recent_path,
    ] {
        let _ = fs::remove_file(p);
        guard.push_file(p.clone());
    }

    let settings_store = ShellSettingsStore::load_or_default_at(settings_path);
    let pin_store = PinStore::load_or_seed_at(pins_path, move || pins);
    let recent_store = RecentAppStore::load_or_empty_at(recents_path);
    let override_store = IconOverrideStore::load_or_empty_at(overrides_path);
    let apps_recent_store = AppsRecentStore::load_or_empty_at(apps_recent_path);

    let pinned_count = entries.iter().filter(|e| e.is_pinned).count();
    let layout = compute_shell_layout((0, 0), (1920, 1080), 1.0).with_dock_layout_config(
        entries.len(),
        DockLayoutConfig {
            base_icon_dip: 44.0,
            max_scale: 1.48,
            pinned_count,
            trailing_utility_count: 2,
        },
    );

    let menubar_app = App::new(AppSpec::new(
        "Test MenuBar P2",
        (layout.menubar_size_dip.0, MENUBAR_HEIGHT_DIP),
        MenuBarState::default,
        menubar_view,
    ));
    let dock_app = App::new(AppSpec::new(
        "Test Dock P2",
        layout.dock_size_dip,
        DockState::default,
        dock_view,
    ));
    let popover_app = App::new(AppSpec::new(
        "Test Popover P2",
        (CONTROL_CENTER_WIDTH_DIP, CONTROL_CENTER_TOTAL_HEIGHT_DIP),
        PopoverState::default,
        popover_view,
    ));
    let spotlight_app = App::new(AppSpec::new(
        "Test Spotlight P2",
        (SPOTLIGHT_WIDTH_DIP, SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP + 2.0),
        SpotlightState::default,
        spotlight_view,
    ));

    let runtime = Arc::new(ShellRuntime::new(
        layout,
        true,
        Arc::new(UiIconStore::default()),
        menubar_app.handle(),
        dock_app.handle(),
        popover_app.handle(),
        spotlight_app.handle(),
        entries,
        pin_store,
        settings_store,
        UiLocale::EnUs,
        false,
        None,
    ));
    runtime.set_recent_store(recent_store);
    runtime.set_icon_override_store(override_store);
    runtime.set_apps_recent_store(apps_recent_store);

    TestP2Fixture {
        runtime,
        _guard: guard,
    }
}


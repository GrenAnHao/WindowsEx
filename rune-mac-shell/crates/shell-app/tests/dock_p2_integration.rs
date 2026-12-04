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
#[path = "../src/apps_launcher.rs"]
mod apps_launcher;
#[allow(dead_code)]
#[path = "../src/genie_actor/mod.rs"]
mod genie_actor;
#[allow(dead_code)]
#[path = "../src/layout/mod.rs"]
mod layout;
#[allow(dead_code)]
#[path = "../src/multi_monitor.rs"]
mod multi_monitor;
#[allow(dead_code)]
#[path = "../src/os_services/mod.rs"]
mod os_services;
#[allow(dead_code)]
#[path = "../src/popovers/mod.rs"]
mod popovers;
#[allow(dead_code)]
#[path = "../src/spotlight.rs"]
mod spotlight;
#[allow(dead_code)]
#[path = "../src/state/mod.rs"]
mod state;
#[allow(dead_code)]
#[path = "../src/watchdog.rs"]
mod watchdog;

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};
use rune::{App, AppSpec, Env, Runtime};
use shell_compositor::PopoverAnchor;
use shell_ui::{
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
use shell_win32::{
    APPS_LAUNCHER_APP_ID, AppCategory, AppsRecentRecord, AppsRecentStore, DisplayDescriptor,
    DockAppEntry, DockEdge, DockMigrationAction, DockMigrationConfig, DockMigrationController,
    DockMigrationInput, DockWindowItem, IconOverrideStore, IconRgba, MonitorMetrics,
    MonitorTopology, PinStore, PinnedShortcut, RecentAppStore, ShellSettings,
    ShellSettingsStore, SpotlightEntry, SpotlightItemKind, apply_squircle_tile,
    build_apps_launcher_icon, encode_rgba_png_wic,
};

use apps_launcher::{
    compute_apps_launcher_card_rect_px, filter_apps_for_launcher,
    resolve_pinned_launcher_item_ids,
};
use layout::compute_shell_layout;
use multi_monitor::{
    MULTI_MONITOR_RECONCILE_DEBOUNCE_MS, MultiMonitorReconcileScheduler, MultiMonitorSurfaceCounts,
    compute_monitor_shell_layout, filter_fullscreen_monitors, format_secondary_menubar_window_key,
    plan_secondary_menubar_reconciliation,
};
use popovers::{build_window_fan_content, compute_dock_popover_rects_px};
use state::{
    ShellRuntime, UiIconStore, WINDOW_FAN_SEAM_GRACE_MS, WindowFanAction, WindowFanHoveredSlot,
    WindowFanTickInput, sync_apps_launcher_pin,
};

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

fn make_pin(id: &str, title: &str) -> PinnedShortcut {
    PinnedShortcut {
        app_id: id.to_string(),
        title: title.to_string(),
        exe_path: Some(PathBuf::from(format!("C:\\Apps\\{id}.exe"))),
        launch_path: PathBuf::from(format!("C:\\Apps\\{id}.exe")),
        profile_directory: None,
    }
}

fn make_multi_window_entry(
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

struct TestP2Fixture {
    runtime: Arc<ShellRuntime>,
    _guard: TempPathsGuard,
}

fn build_p2_runtime(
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

#[test]
fn window_fan_hover_dwell_seam_grace_suppression_cancellation_and_cards() {
    let entries = vec![
        make_multi_window_entry("app.single", "SingleApp", true, 1),
        make_multi_window_entry("app.code", "VS Code", true, 10),
    ];
    let pins = vec![
        make_pin("app.single", "SingleApp"),
        make_pin("app.code", "VS Code"),
    ];
    let fx = build_p2_runtime("window_fan", pins, entries);

    // 1. Frame-0 card builder: `< 2` windows and virtual `rune:apps` return `None`; 10 windows cap at 8.
    assert!(build_window_fan_content("app.single", UiLocale::EnUs, &fx.runtime).is_none());
    assert!(build_window_fan_content(APPS_LAUNCHER_APP_ID, UiLocale::EnUs, &fx.runtime).is_none());

    let (fan_content, targets) =
        build_window_fan_content("app.code", UiLocale::ZhCn, &fx.runtime).expect("WindowFan built");
    assert_eq!(targets.len(), WINDOW_FAN_MAX_CARDS);
    match fan_content {
        PopoverContent::WindowFan {
            app_id,
            windows,
            is_zh,
            ..
        } => {
            assert_eq!(app_id, "app.code");
            assert!(is_zh);
            assert_eq!(windows.len(), WINDOW_FAN_MAX_CARDS);
            assert!(windows.iter().all(|w| w.thumbnail.is_none()));
        }
        other => panic!("expected PopoverContent::WindowFan, got {other:?}"),
    }

    // Parse fallback Window Fan selection action IDs cleanly.
    let parsed = parse_window_fan_action("window_fan:select:5001:1").expect("parsed");
    assert_eq!(parsed.hwnd, 5001);
    assert!(parsed.is_minimized);

    // 2. Single-window icon NEVER opens Window Fan even after 1000 ms dwell.
    let single_slot = WindowFanHoveredSlot {
        monitor_hmonitor: 0,
        app_id: "app.single".to_string(),
        window_count: 1,
        anchor_x_dip: 100.0,
    };
    for t in [0, 400, 1000] {
        assert_eq!(
            fx.runtime.tick_window_fan(WindowFanTickInput {
                now_ms: t,
                dwell_ms: 400,
                hovered_slot: Some(single_slot.clone()),
                cursor_in_fan_card: false,
                suppressed_by_ui: false,
            }),
            WindowFanAction::None
        );
    }

    // 3. Multi-window icon opens strictly after `400 ms` dwell, at most once per visit.
    let multi_slot = WindowFanHoveredSlot {
        monitor_hmonitor: 0,
        app_id: "app.code".to_string(),
        window_count: 10,
        anchor_x_dip: 240.0,
    };
    assert_eq!(
        fx.runtime.tick_window_fan(WindowFanTickInput {
            now_ms: 1000,
            dwell_ms: 400,
            hovered_slot: Some(multi_slot.clone()),
            cursor_in_fan_card: false,
            suppressed_by_ui: false,
        }),
        WindowFanAction::None
    );
    assert_eq!(
        fx.runtime.tick_window_fan(WindowFanTickInput {
            now_ms: 1399,
            dwell_ms: 400,
            hovered_slot: Some(multi_slot.clone()),
            cursor_in_fan_card: false,
            suppressed_by_ui: false,
        }),
        WindowFanAction::None
    );
    assert_eq!(
        fx.runtime.tick_window_fan(WindowFanTickInput {
            now_ms: 1400,
            dwell_ms: 400,
            hovered_slot: Some(multi_slot.clone()),
            cursor_in_fan_card: false,
            suppressed_by_ui: false,
        }),
        WindowFanAction::Open {
            monitor_hmonitor: 0,
            app_id: "app.code".to_string(),
            anchor_x_dip: 240.0,
        }
    );
    fx.runtime.mark_window_fan_opened(0, "app.code".to_string());

    // 4. `150 ms` seam-crossing grace: moving into the gap stays open < 150 ms, stays alive on
    //    card entry, and closes at >= 150 ms outside both slot and card.
    assert_eq!(
        fx.runtime.tick_window_fan(WindowFanTickInput {
            now_ms: 1500,
            dwell_ms: 400,
            hovered_slot: None,
            cursor_in_fan_card: false,
            suppressed_by_ui: false,
        }),
        WindowFanAction::None
    );
    assert_eq!(
        fx.runtime.tick_window_fan(WindowFanTickInput {
            now_ms: 1500 + WINDOW_FAN_SEAM_GRACE_MS - 10,
            dwell_ms: 400,
            hovered_slot: None,
            cursor_in_fan_card: false,
            suppressed_by_ui: false,
        }),
        WindowFanAction::None
    );
    // Entering card cancels seam-leave timer!
    assert_eq!(
        fx.runtime.tick_window_fan(WindowFanTickInput {
            now_ms: 1700,
            dwell_ms: 400,
            hovered_slot: None,
            cursor_in_fan_card: true,
            suppressed_by_ui: false,
        }),
        WindowFanAction::None
    );
    // Leaving card and staying outside >= 150 ms closes!
    assert_eq!(
        fx.runtime.tick_window_fan(WindowFanTickInput {
            now_ms: 1800,
            dwell_ms: 400,
            hovered_slot: None,
            cursor_in_fan_card: false,
            suppressed_by_ui: false,
        }),
        WindowFanAction::None
    );
    assert_eq!(
        fx.runtime.tick_window_fan(WindowFanTickInput {
            now_ms: 1800 + WINDOW_FAN_SEAM_GRACE_MS,
            dwell_ms: 400,
            hovered_slot: None,
            cursor_in_fan_card: false,
            suppressed_by_ui: false,
        }),
        WindowFanAction::Close
    );

    // 5. Monotonic `fan_request_id` cancellation + visit suppression after click/dismiss.
    let r1 = fx.runtime.next_fan_request_id();
    let r2 = fx.runtime.next_fan_request_id();
    assert!(r2 > r1);
    fx.runtime.dismiss_window_fan_visit();
    assert!(fx.runtime.current_fan_request_id() > r2);

    // Re-entering and dismissing while staying on the slot suppresses reopen until leaving.
    let _ = fx.runtime.tick_window_fan(WindowFanTickInput {
        now_ms: 2100,
        dwell_ms: 400,
        hovered_slot: Some(multi_slot.clone()),
        cursor_in_fan_card: false,
        suppressed_by_ui: false,
    });
    fx.runtime.dismiss_window_fan_visit();
    assert_eq!(
        fx.runtime.tick_window_fan(WindowFanTickInput {
            now_ms: 3000,
            dwell_ms: 400,
            hovered_slot: Some(multi_slot),
            cursor_in_fan_card: false,
            suppressed_by_ui: false,
        }),
        WindowFanAction::None,
        "dismissed Window Fan must not reopen while pointer remains on the same slot"
    );
}

#[test]
fn apps_launcher_virtual_pin_search_override_recents_and_live_pin_sync() {
    let pins = vec![make_pin("app.edge", "Edge"), make_pin("app.term", "Terminal")];
    let entries = vec![
        make_multi_window_entry("app.edge", "Edge", true, 1),
        make_multi_window_entry("app.term", "Terminal", true, 0),
    ];
    let fx = build_p2_runtime("apps_launcher", pins, entries);

    // 1. Virtual `rune:apps` seeding at index 0, preserving drag-reordered position, and toggling off.
    {
        let mut ps = fx.runtime.pin_store.lock().unwrap();
        assert!(sync_apps_launcher_pin(&mut ps, true, UiLocale::ZhCn));
        assert_eq!(ps.pins()[0].app_id, APPS_LAUNCHER_APP_ID);
        // Drag-reorder `rune:apps` to index 2 and re-sync -> index 2 must be preserved!
        assert!(ps.move_pin(0, 2).unwrap());
        assert!(!sync_apps_launcher_pin(&mut ps, true, UiLocale::ZhCn));
        assert_eq!(ps.pins()[2].app_id, APPS_LAUNCHER_APP_ID);
    }
    fx.runtime.sync_raw_apps_from_pins();
    fx.runtime.rebuild_and_push_dock_items();

    // Virtual `rune:apps` renders with built-in 3x3 icon and forces running/active/unread off.
    let built = fx.runtime.build_dock_items_for_entries(
        &fx.runtime.dock_entries.read().unwrap().clone(),
    );
    let apps_item = built
        .iter()
        .find(|i| is_virtual_apps_launcher_id(&i.app_id))
        .expect("rune:apps in Dock items");
    assert!(apps_item.has_icon);
    assert!(!apps_item.is_running);
    assert!(!apps_item.is_active);
    assert_eq!(apps_item.unread_count, 0);

    // Dragging out `rune:apps` unpins it AND disables `show_apps_launcher`.
    fx.runtime.unpin_dock_app_from_drag(APPS_LAUNCHER_APP_ID);
    assert!(!fx.runtime.show_apps_launcher_enabled());
    assert!(
        !fx.runtime
            .pin_store
            .lock()
            .unwrap()
            .is_pinned(APPS_LAUNCHER_APP_ID)
    );
    // Turning `show_apps_launcher` back ON restores it at index 0.
    fx.runtime.set_show_apps_launcher(true);
    assert!(fx.runtime.show_apps_launcher_enabled());
    assert_eq!(
        fx.runtime.pin_store.lock().unwrap().pins()[0].app_id,
        APPS_LAUNCHER_APP_ID
    );

    // 2. Search-overrides-category rule (`#40`): non-empty query overrides active category chip!
    let catalog = vec![
        SpotlightEntry {
            id: "dev.vscode".into(),
            title: "Visual Studio Code".into(),
            subtitle: "Developer".into(),
            kind: SpotlightItemKind::Application,
            category: AppCategory::Developer,
            launch_path: Some(PathBuf::from("C:\\Apps\\Code.exe")),
            hwnd: None,
            command_id: None,
            icon_path: None,
            aumid: None,
        },
        SpotlightEntry {
            id: "social.wechat".into(),
            title: "微信".into(),
            subtitle: "Social".into(),
            kind: SpotlightItemKind::Application,
            category: AppCategory::Social,
            launch_path: Some(PathBuf::from("C:\\Apps\\WeChat.exe")),
            hwnd: None,
            command_id: None,
            icon_path: None,
            aumid: None,
        },
        SpotlightEntry {
            id: "media.spotify".into(),
            title: "Spotify".into(),
            subtitle: "Media".into(),
            kind: SpotlightItemKind::Application,
            category: AppCategory::Media,
            launch_path: Some(PathBuf::from("C:\\Apps\\Spotify.exe")),
            hwnd: None,
            command_id: None,
            icon_path: None,
            aumid: None,
        },
    ];
    let dev_only = filter_apps_for_launcher(
        &fx.runtime,
        &catalog,
        "",
        AppsLauncherCategory::Developer,
        true,
    );
    assert_eq!(dev_only.len(), 1);
    assert_eq!(dev_only[0].id, "dev.vscode");

    // Non-empty Pinyin query "wx" while Developer chip is selected MUST still find "微信" (Social)!
    let cross_cat = filter_apps_for_launcher(
        &fx.runtime,
        &catalog,
        "wx",
        AppsLauncherCategory::Developer,
        true,
    );
    assert_eq!(
        cross_cat.len(),
        1,
        "non-empty search query must override active category chip across all installed apps"
    );
    assert_eq!(cross_cat[0].id, "social.wechat");

    // 3. `AppsRecentStore` MRU launch history caps at 6 and promotes duplicates to index 0.
    for i in 0..8 {
        fx.runtime.record_apps_launcher_launch(AppsRecentRecord {
            id: format!("app.{i}"),
            title: format!("App {i}"),
            launch_path: Some(PathBuf::from(format!("C:\\Apps\\app_{i}.exe"))),
            icon_path: None,
            aumid: None,
        });
    }
    let recents = fx.runtime.apps_recent_records();
    assert_eq!(recents.len(), 6);
    assert_eq!(recents[0].id, "app.7");
    fx.runtime.record_apps_launcher_launch(AppsRecentRecord {
        id: "app.3".into(),
        title: "App 3".into(),
        launch_path: Some(PathBuf::from("C:\\Apps\\app_3.exe")),
        icon_path: None,
        aumid: None,
    });
    assert_eq!(fx.runtime.apps_recent_records()[0].id, "app.3");

    // 4. Live Pin / Unpin from Apps Launcher updates `PinStore` and `pinned_app_id_set`, and
    //    `resolve_pinned_launcher_item_ids` preserves mixed-case IDs AND pre-existing Dock pins
    //    matched solely by `launch_path` when syncing `AppsLauncherState::set_pinned_app_ids`.
    assert!(fx.runtime.pin_app_from_apps_launcher(make_pin("Dev.VSCode", "VS Code")));
    assert!(fx.runtime.pinned_app_id_set().contains("dev.vscode"));

    let mixed_catalog = vec![
        // Pre-existing Dock pin `app.edge` has launch_path `C:\Apps\app.edge.exe`, while Start
        // Menu catalog uses a different mixed-case ID `StartMenu.MicrosoftEdge` with same path!
        SpotlightEntry {
            id: "StartMenu.MicrosoftEdge".into(),
            title: "Microsoft Edge".into(),
            subtitle: "Productivity".into(),
            kind: SpotlightItemKind::Application,
            category: AppCategory::Productivity,
            launch_path: Some(PathBuf::from("C:\\Apps\\app.edge.exe")),
            hwnd: None,
            command_id: None,
            icon_path: None,
            aumid: None,
        },
        // Mixed-case catalog ID matching pinned `Dev.VSCode`
        SpotlightEntry {
            id: "Dev.VSCode".into(),
            title: "Visual Studio Code".into(),
            subtitle: "Developer".into(),
            kind: SpotlightItemKind::Application,
            category: AppCategory::Developer,
            launch_path: Some(PathBuf::from("C:\\Apps\\Dev.VSCode.exe")),
            hwnd: None,
            command_id: None,
            icon_path: None,
            aumid: None,
        },
        // Unpinned app
        SpotlightEntry {
            id: "Media.Spotify".into(),
            title: "Spotify".into(),
            subtitle: "Media".into(),
            kind: SpotlightItemKind::Application,
            category: AppCategory::Media,
            launch_path: Some(PathBuf::from("C:\\Apps\\Spotify.exe")),
            hwnd: None,
            command_id: None,
            icon_path: None,
            aumid: None,
        },
    ];
    let mixed_recents = vec![AppsRecentRecord {
        id: "Recent.EdgeTile".into(),
        title: "Edge".into(),
        launch_path: Some(PathBuf::from("C:\\Apps\\app.edge.exe")),
        icon_path: None,
        aumid: None,
    }];
    let normalized_pins = fx.runtime.pinned_app_id_set();
    let matched_ids =
        resolve_pinned_launcher_item_ids(&mixed_catalog, &mixed_recents, &normalized_pins);
    let mut ui_launcher = AppsLauncherState::new(AppsLauncherCallbacks::default());
    ui_launcher.set_all_apps(vec![
        AppsLauncherItem::new(
            "StartMenu.MicrosoftEdge",
            "Microsoft Edge",
            AppsLauncherCategory::Productivity,
        ),
        AppsLauncherItem::new("Dev.VSCode", "VS Code", AppsLauncherCategory::Developer),
        AppsLauncherItem::new("Media.Spotify", "Spotify", AppsLauncherCategory::Media),
    ]);
    ui_launcher.set_recent_apps(vec![AppsLauncherItem::new(
        "Recent.EdgeTile",
        "Edge",
        AppsLauncherCategory::Productivity,
    )]);
    ui_launcher.set_pinned_app_ids(&matched_ids);
    assert!(
        ui_launcher
            .all_apps
            .iter()
            .find(|i| i.id == "StartMenu.MicrosoftEdge")
            .unwrap()
            .is_pinned,
        "pre-existing Dock pin matched by launch_path must keep is_pinned=true after live toggle"
    );
    assert!(
        ui_launcher
            .all_apps
            .iter()
            .find(|i| i.id == "Dev.VSCode")
            .unwrap()
            .is_pinned,
        "mixed-case app ID must keep is_pinned=true after live toggle"
    );
    assert!(
        !ui_launcher
            .all_apps
            .iter()
            .find(|i| i.id == "Media.Spotify")
            .unwrap()
            .is_pinned
    );
    assert!(
        ui_launcher.recent_apps[0].is_pinned,
        "recent tile matched by launch_path must keep is_pinned=true"
    );

    assert!(fx.runtime.unpin_app_from_apps_launcher("Dev.VSCode", None));
    assert!(!fx.runtime.pinned_app_id_set().contains("dev.vscode"));

    // 5. Mixed-DPI Apps Launcher card placement (150% primary + negative-origin 100% secondary).
    let primary_mon = MonitorMetrics {
        origin_phys: (0, 0),
        size_phys: (2880, 1800),
        work_rect_px: (0, 0, 2880, 1800),
        dpi: 144,
        scale: 1.5,
        size_dip: (1920.0, 1200.0),
    };
    let card_primary = compute_apps_launcher_card_rect_px(primary_mon, 64.0);
    assert!(card_primary.left >= 0 && card_primary.right <= 2880);
    assert!(card_primary.top >= 0 && card_primary.bottom < 1800);
    assert_eq!(
        card_primary.width(),
        (APPS_LAUNCHER_WIDTH_DIP * 1.5).round() as i32
    );

    let sec_mon = MonitorMetrics {
        origin_phys: (-1920, 0),
        size_phys: (1920, 1080),
        work_rect_px: (-1920, 0, 0, 1080),
        dpi: 96,
        scale: 1.0,
        size_dip: (1920.0, 1080.0),
    };
    let card_sec = compute_apps_launcher_card_rect_px(sec_mon, 64.0);
    assert!(card_sec.left >= -1920 && card_sec.right <= 0);
    assert!(card_sec.top >= 0 && card_sec.bottom < 1080);
    assert_eq!(card_sec.width(), APPS_LAUNCHER_WIDTH_DIP.round() as i32);
}

fn make_monitor_desc(
    hmonitor: isize,
    is_primary: bool,
    origin_phys: (i32, i32),
    size_phys: (u32, u32),
    dpi: u32,
) -> DisplayDescriptor {
    DisplayDescriptor {
        hmonitor,
        is_primary,
        metrics: MonitorMetrics::from_raw(
            origin_phys.0,
            origin_phys.1,
            origin_phys.0 + size_phys.0 as i32,
            origin_phys.1 + size_phys.1 as i32,
            dpi,
        ),
    }
}

fn default_test_migration_config(edge: DockEdge, separate_spaces: bool) -> DockMigrationConfig {
    DockMigrationConfig {
        edge,
        separate_spaces,
        summon_dwell_ms: 180,
        fullscreen_summon_dwell_ms: 330,
        push_threshold_px: 28,
        push_dwell_ms: 90,
        overpush_threshold_dip: 20.0,
        overpush_window_ms: 100,
        fullscreen_overpush_threshold_dip: 26.0,
        max_horizontal_sweep_dip_per_sec: 500.0,
        retract_ms: 110,
        present_ms: 180,
        reduce_motion: false,
        reduce_motion_fade_ms: 75,
    }
}

#[test]
fn multi_monitor_menubar_cardinality_debounce_and_focus_dimming() {
    let mon_a = make_monitor_desc(0x1001, true, (0, 0), (2560, 1440), 144);
    let mon_b = make_monitor_desc(0x2002, false, (2560, 0), (1920, 1080), 96);
    let mon_b_dpi125 = make_monitor_desc(0x2002, false, (2560, 0), (1920, 1080), 120);
    let mon_c = make_monitor_desc(0x3003, false, (4480, 0), (2560, 1440), 120);

    // 1. Independent per-monitor MenuBar reconciliation diff (`add` / `update` / `remove`).
    let mut existing: HashMap<isize, MonitorMetrics> = HashMap::new();
    let p1 = plan_secondary_menubar_reconciliation(&[mon_a, mon_b], &existing);
    assert_eq!(p1.add.len(), 1);
    assert_eq!(p1.add[0].hmonitor, mon_b.hmonitor);
    assert!(p1.update.is_empty() && p1.remove.is_empty());

    existing.insert(mon_b.hmonitor, mon_b.metrics);
    let p_noop = plan_secondary_menubar_reconciliation(&[mon_a, mon_b], &existing);
    assert!(p_noop.add.is_empty() && p_noop.update.is_empty() && p_noop.remove.is_empty());

    // DPI change on B -> `update: [B]`
    let p_dpi = plan_secondary_menubar_reconciliation(&[mon_a, mon_b_dpi125], &existing);
    assert!(p_dpi.add.is_empty() && p_dpi.remove.is_empty());
    assert_eq!(p_dpi.update.len(), 1);
    assert_eq!(p_dpi.update[0].metrics.dpi, 120);

    // Disconnect B & attach C -> `add: [C]`, `remove: [B]`
    let p_swap = plan_secondary_menubar_reconciliation(&[mon_a, mon_c], &existing);
    assert_eq!(p_swap.add.len(), 1);
    assert_eq!(p_swap.add[0].hmonitor, mon_c.hmonitor);
    assert_eq!(p_swap.remove, vec![mon_b.hmonitor]);

    // Unique monotonic window keys prevent disconnect/reconnect collisions.
    let k1 = format_secondary_menubar_window_key(mon_b.hmonitor, 1);
    let k2 = format_secondary_menubar_window_key(mon_b.hmonitor, 2);
    assert_ne!(k1, k2);
    assert!(k1.starts_with("menubar_secondary_"));

    // 2. `400 ms` debounce scheduler coalesces bursts cleanly.
    let mut sched = MultiMonitorReconcileScheduler::new();
    sched.schedule_at(1000);
    assert!(!sched.take_due_at(1000 + MULTI_MONITOR_RECONCILE_DEBOUNCE_MS - 1));
    sched.schedule_at(1200);
    assert!(!sched.take_due_at(1400));
    assert!(sched.take_due_at(1200 + MULTI_MONITOR_RECONCILE_DEBOUNCE_MS));
    assert!(!sched.take_due_at(2000));

    // 3. Per-monitor fullscreen isolation: fullscreen on Monitor B leaves Monitor A untouched.
    let fs_set = filter_fullscreen_monitors(&[mon_a, mon_b], &[mon_b.hmonitor]);
    assert!(!fs_set.contains(&mon_a.hmonitor));
    assert!(fs_set.contains(&mon_b.hmonitor));

    // 4. Strictly 1 global Dock + N per-monitor MenuBars cardinality & focus dimming (`0.55`).
    assert!((MENUBAR_INACTIVE_FOREGROUND_ALPHA - 0.55).abs() < 1e-4);
    let fx = build_p2_runtime("mb_card", vec![make_pin("app.a", "App A")], vec![]);
    fx.runtime.refresh_monitor_topology(vec![mon_a, mon_b]);
    fx.runtime.surface_counts().assert_macos_cardinality(1);

    let sec_mb_app = App::new(AppSpec::new(
        "Test Sec MenuBar P2",
        (1920.0, MENUBAR_HEIGHT_DIP),
        MenuBarState::default,
        menubar_view,
    ));
    fx.runtime
        .register_secondary_menubar_handle(mon_b.hmonitor, sec_mb_app.handle(), Arc::new(|| {}), 0);
    let counts = fx.runtime.surface_counts();
    assert_eq!(
        counts,
        MultiMonitorSurfaceCounts {
            dock_surfaces: 1,
            menubar_surfaces: 2,
        }
    );
    counts.assert_macos_cardinality(2);

    fx.runtime.set_active_focus_monitor(mon_b.hmonitor);
    assert_eq!(fx.runtime.active_focus_monitor(), mon_b.hmonitor);

    fx.runtime.unregister_secondary_menubar_handle(mon_b.hmonitor);
    fx.runtime.surface_counts().assert_macos_cardinality(1);

    // 5. Non-consuming 400 ms runtime reconcile scheduler probe.
    assert!(!fx.runtime.has_pending_multi_monitor_reconcile());
    assert!(!fx.runtime.has_due_multi_monitor_reconcile(5000));
    fx.runtime.schedule_multi_monitor_reconcile_at(1000);
    assert!(fx.runtime.has_pending_multi_monitor_reconcile());
    assert!(!fx.runtime.has_due_multi_monitor_reconcile(1399));
    assert!(fx.runtime.has_due_multi_monitor_reconcile(1400));
    assert!(fx.runtime.has_due_multi_monitor_reconcile(1420));
    assert!(fx.runtime.take_due_multi_monitor_reconcile(1420));
    assert!(!fx.runtime.has_pending_multi_monitor_reconcile());
}

#[test]
fn multi_monitor_singleton_dock_horizontal_mixed_dpi_migration() {
    let mon_a = make_monitor_desc(0x1001, true, (0, 0), (2560, 1440), 144);
    let mon_b = make_monitor_desc(0x2002, false, (2560, 0), (1920, 1080), 96);
    let topology = MonitorTopology::from_descriptors(vec![mon_a, mon_b]);
    let cfg_mig = default_test_migration_config(DockEdge::Bottom, true);

    // 1. Cross-monitor 180 ms dwell summon onto horizontal mixed-DPI monitor B.
    let mut ctrl = DockMigrationController::new(mon_a.hmonitor);
    let mut now = 1000_u64;
    let early = ctrl.tick(
        &topology,
        &cfg_mig,
        DockMigrationInput {
            now_ms: now,
            cursor_px: Some((3520, 1078)),
            raw_mouse_dy_px: 0,
            raw_mouse_is_absolute: false,
            mouse_button_down: false,
            window_movesize_active: false,
            dock_currently_visible: true,
            fullscreen_monitors: &[],
        },
    );
    assert!(early.is_empty());

    now = 1100;
    assert!(
        ctrl.tick(
            &topology,
            &cfg_mig,
            DockMigrationInput {
                now_ms: now,
                cursor_px: Some((3520, 1078)),
                raw_mouse_dy_px: 0,
                raw_mouse_is_absolute: false,
                mouse_button_down: false,
                window_movesize_active: false,
                dock_currently_visible: true,
                fullscreen_monitors: &[],
            },
        )
        .is_empty()
    );

    now = 1185;
    let start_actions = ctrl.tick(
        &topology,
        &cfg_mig,
        DockMigrationInput {
            now_ms: now,
            cursor_px: Some((3520, 1078)),
            raw_mouse_dy_px: 0,
            raw_mouse_is_absolute: false,
            mouse_button_down: false,
            window_movesize_active: false,
            dock_currently_visible: true,
            fullscreen_monitors: &[],
        },
    );
    assert!(
        start_actions
            .iter()
            .any(|a| matches!(a, DockMigrationAction::CloseTransientOverlays))
    );
    assert!(
        start_actions
            .iter()
            .any(|a| matches!(a, DockMigrationAction::BeginRetractOld { .. }))
    );

    let repo_actions = ctrl.tick(
        &topology,
        &cfg_mig,
        DockMigrationInput {
            now_ms: 1300,
            cursor_px: Some((3520, 1078)),
            raw_mouse_dy_px: 0,
            raw_mouse_is_absolute: false,
            mouse_button_down: false,
            window_movesize_active: false,
            dock_currently_visible: true,
            fullscreen_monitors: &[],
        },
    );
    assert!(repo_actions.iter().any(|a| matches!(
        a,
        DockMigrationAction::RepositionToMonitor { target, animate_present: true, .. }
            if target.hmonitor == mon_b.hmonitor
    )));

    let finish_actions = ctrl.tick(
        &topology,
        &cfg_mig,
        DockMigrationInput {
            now_ms: 1500,
            cursor_px: Some((3520, 1078)),
            raw_mouse_dy_px: 0,
            raw_mouse_is_absolute: false,
            mouse_button_down: false,
            window_movesize_active: false,
            dock_currently_visible: true,
            fullscreen_monitors: &[],
        },
    );
    assert!(
        finish_actions
            .iter()
            .any(|a| matches!(a, DockMigrationAction::FinishPresent { .. }))
    );
    assert_eq!(ctrl.active_dock_monitor(), mon_b.hmonitor);

    // 2. Downward raw mouse push fast-trigger (28 px over 90 ms < 180 ms).
    let mut push_ctrl = DockMigrationController::new(mon_a.hmonitor);
    let _ = push_ctrl.tick(
        &topology,
        &cfg_mig,
        DockMigrationInput {
            now_ms: 2000,
            cursor_px: Some((3520, 1078)),
            raw_mouse_dy_px: 16,
            raw_mouse_is_absolute: false,
            mouse_button_down: false,
            window_movesize_active: false,
            dock_currently_visible: true,
            fullscreen_monitors: &[],
        },
    );
    let push_actions = push_ctrl.tick(
        &topology,
        &cfg_mig,
        DockMigrationInput {
            now_ms: 2095,
            cursor_px: Some((3520, 1079)),
            raw_mouse_dy_px: 16,
            raw_mouse_is_absolute: false,
            mouse_button_down: false,
            window_movesize_active: false,
            dock_currently_visible: true,
            fullscreen_monitors: &[],
        },
    );
    assert!(
        push_actions
            .iter()
            .any(|a| matches!(a, DockMigrationAction::BeginRetractOld { .. })),
        "28px downward push over 90ms should trigger fast migration before 180ms dwell"
    );

    // 3. Per-monitor usable_desktop_rect_for_monitor, Genie slot rect, & AboveDock popover clamping.
    let entry_a = make_multi_window_entry("app.a", "App A", true, 1);
    let fx = build_p2_runtime("mig_layout", vec![make_pin("app.a", "App A")], vec![entry_a]);
    fx.runtime.refresh_monitor_topology(vec![mon_a, mon_b]);
    let cfg = DockLayoutConfig {
        base_icon_dip: 44.0,
        max_scale: 1.48,
        pinned_count: 1,
        trailing_utility_count: 2,
    };

    // Initially active Dock on mon_a: mon_a deducts Dock reserve, mon_b keeps full bottom.
    assert_eq!(fx.runtime.active_dock_monitor(), mon_a.hmonitor);
    let usa_a_before = fx.runtime.usable_desktop_rect_for_monitor(&mon_a);
    let usa_b_before = fx.runtime.usable_desktop_rect_for_monitor(&mon_b);
    assert!(usa_a_before.bottom < 1440);
    assert_eq!(usa_b_before.bottom, 1080);

    // Migrate active Dock to mon_b: Dock reserve moves strictly to mon_b.
    let layout_b = compute_monitor_shell_layout(mon_b.metrics, 1, cfg);
    assert!(layout_b.dock_pos_px.0 >= 2560 && layout_b.dock_pos_px.0 < 4480);
    assert_eq!(layout_b.dock_pos_px.1 + layout_b.dock_size_px.1 as i32, 1080);
    fx.runtime.update_active_dock_layout(mon_b.hmonitor, layout_b);

    assert_eq!(fx.runtime.active_dock_monitor(), mon_b.hmonitor);
    let usa_a_after = fx.runtime.usable_desktop_rect_for_monitor(&mon_a);
    let usa_b_after = fx.runtime.usable_desktop_rect_for_monitor(&mon_b);
    assert_eq!(
        usa_a_after.bottom, 1440,
        "previous primary monitor must release Dock bottom reserve after migration"
    );
    assert!(
        usa_b_after.bottom < 1080,
        "migrated target monitor must reserve bottom space for singleton Dock"
    );

    let (slot_l, slot_t, slot_r, slot_b) = fx.runtime.dock_slot_screen_rect_px(Some("app.a"), 0);
    assert!(
        slot_l >= 2560.0 && slot_r <= 4480.0 && slot_t > 800.0 && slot_b <= 1080.0,
        "Genie dock slot rect must move to migrated monitor B, got ({slot_l}, {slot_t}, {slot_r}, {slot_b})"
    );

    let fan_size = compute_popover_size_dip(&PopoverContent::WindowFan {
        app_id: "app.a".into(),
        app_name: "App A".into(),
        windows: vec![
            WindowFanCard::new(1, "Win 1", true, false),
            WindowFanCard::new(2, "Win 2", false, true),
        ],
        is_zh: false,
    });
    let (card_b, outer_b, _) = compute_dock_popover_rects_px(
        PopoverAnchor::AboveDock {
            anchor_x_dip: layout_b.dock_offset_x_dip() + layout_b.dock_size_dip.0 * 0.5,
            dock_top_y_dip: layout_b.dock_top_y_dip(),
        },
        fan_size,
        mon_b.metrics,
        POPOVER_SHADOW_MARGIN_DIP,
    );
    assert!(
        card_b.left >= 2560 && card_b.right <= 4480,
        "migrated monitor popover must remain inside [2560, 4480], got {card_b:?}"
    );
    assert!(
        outer_b.width() > card_b.width() && outer_b.height() > card_b.height(),
        "outer popover window must include shadow margin"
    );
}

#[test]
fn multi_monitor_vertical_stack_guards_hot_unplug_and_settings() {
    let mon_a = make_monitor_desc(0x1001, true, (0, 0), (1920, 1080), 96);
    let mon_b = make_monitor_desc(0x2002, false, (1920, 0), (1920, 1080), 96);

    // 1. Vertical stacked aligned: upper bottom edge covered by lower monitor.
    let upper_aligned = make_monitor_desc(0x4001, true, (0, 0), (1920, 1080), 96);
    let lower_aligned = make_monitor_desc(0x4002, false, (0, 1080), (1920, 1080), 96);
    let stacked_topo = MonitorTopology::from_descriptors(vec![upper_aligned, lower_aligned]);
    assert!(!stacked_topo.is_exposed_bottom_edge(upper_aligned.hmonitor, 960));
    assert!(stacked_topo.is_exposed_bottom_edge(lower_aligned.hmonitor, 960));

    // 1a. Fast downward pass-through across the interior seam (`vy > 100 DIP/s`) must stay silent
    //     and never misfire a Dock summon or drag Dock down.
    let mut stack_ctrl = DockMigrationController::new(lower_aligned.hmonitor);
    let cfg_mig = default_test_migration_config(DockEdge::Bottom, true);
    for (t, y) in [(1000_u64, 1068_i32), (1020, 1076), (1040, 1079), (1060, 1088)] {
        let actions = stack_ctrl.tick(
            &stacked_topo,
            &cfg_mig,
            DockMigrationInput {
                now_ms: t,
                cursor_px: Some((960, y)),
                raw_mouse_dy_px: 0,
                raw_mouse_is_absolute: false,
                mouse_button_down: false,
                window_movesize_active: false,
                dock_currently_visible: true,
                fullscreen_monitors: &[],
            },
        );
        assert!(
            actions.is_empty(),
            "fast downward traversal across seam at t={t} y={y} must stay silent"
        );
    }
    assert_eq!(stack_ctrl.active_dock_monitor(), lower_aligned.hmonitor);

    // 1b. Deliberate slow hover/dwell inside the covered seam band `[mon.bottom - 5 DIP, mon.bottom)`
    //     (`|vy| <= 75 DIP/s`, `|vx| <= 320 DIP/s`, >= 220 ms, no buttons down) allows recalling
    //     Dock back onto the upper primary display (not trapped forever on another monitor).
    let mut recall_actions = Vec::new();
    for t in [2000_u64, 2100, 2200, 2250] {
        recall_actions.extend(stack_ctrl.tick(
            &stacked_topo,
            &cfg_mig,
            DockMigrationInput {
                now_ms: t,
                cursor_px: Some((960, 1078)),
                raw_mouse_dy_px: 0,
                raw_mouse_is_absolute: false,
                mouse_button_down: false,
                window_movesize_active: false,
                dock_currently_visible: true,
                fullscreen_monitors: &[],
            },
        ));
    }
    assert!(
        recall_actions.iter().any(|a| matches!(
            a,
            DockMigrationAction::BeginRetractOld { to_hmonitor, .. }
                if *to_hmonitor == upper_aligned.hmonitor
        ) || matches!(
            a,
            DockMigrationAction::RepositionToMonitor { target: DisplayDescriptor { hmonitor, .. }, .. }
                if *hmonitor == upper_aligned.hmonitor
        )),
        "deliberate 220ms slow dwell in covered seam band must recall Dock to upper primary, got {recall_actions:?}"
    );

    // 2. Vertical stacked overhang (3440-wide upper above 1920-wide lower).
    let upper_wide = make_monitor_desc(0x5001, true, (0, 0), (3440, 1440), 96);
    let lower_narrow = make_monitor_desc(0x5002, false, (0, 1440), (1920, 1080), 96);
    let overhang_topo = MonitorTopology::from_descriptors(vec![upper_wide, lower_narrow]);
    assert!(!overhang_topo.is_exposed_bottom_edge(upper_wide.hmonitor, 1000));
    assert!(overhang_topo.is_exposed_bottom_edge(upper_wide.hmonitor, 2500));

    // 3. Mouse-button-down drag guard suppresses summon past 500 ms.
    let horiz_topo = MonitorTopology::from_descriptors(vec![mon_a, mon_b]);
    let mut drag_ctrl = DockMigrationController::new(mon_a.hmonitor);
    for t in [1000_u64, 1200, 1400, 1600] {
        let actions = drag_ctrl.tick(
            &horiz_topo,
            &cfg_mig,
            DockMigrationInput {
                now_ms: t,
                cursor_px: Some((2800, 1078)),
                raw_mouse_dy_px: 35,
                raw_mouse_is_absolute: false,
                mouse_button_down: true,
                window_movesize_active: false,
                dock_currently_visible: true,
                fullscreen_monitors: &[],
            },
        );
        assert!(actions.is_empty());
    }
    assert_eq!(drag_ctrl.active_dock_monitor(), mon_a.hmonitor);

    // 4. Horizontal fast sweep (> 500 DIP/s) suppresses summon.
    let mut sweep_ctrl = DockMigrationController::new(mon_a.hmonitor);
    let _ = sweep_ctrl.tick(
        &horiz_topo,
        &cfg_mig,
        DockMigrationInput {
            now_ms: 1000,
            cursor_px: Some((2000, 1078)),
            raw_mouse_dy_px: 0,
            raw_mouse_is_absolute: false,
            mouse_button_down: false,
            window_movesize_active: false,
            dock_currently_visible: true,
            fullscreen_monitors: &[],
        },
    );
    let sweep_actions = sweep_ctrl.tick(
        &horiz_topo,
        &cfg_mig,
        DockMigrationInput {
            now_ms: 1200,
            cursor_px: Some((2800, 1078)), // 800 DIP in 0.2s = 4000 DIP/s > 500 DIP/s
            raw_mouse_dy_px: 0,
            raw_mouse_is_absolute: false,
            mouse_button_down: false,
            window_movesize_active: false,
            dock_currently_visible: true,
            fullscreen_monitors: &[],
        },
    );
    assert!(sweep_actions.is_empty());
    assert_eq!(sweep_ctrl.active_dock_monitor(), mon_a.hmonitor);

    // 5. Edge locks (Left/Right) and separate_spaces = false lock.
    let mon_left = make_monitor_desc(0x6001, false, (-1920, 0), (1920, 1080), 96);
    let three_topo = MonitorTopology::from_descriptors(vec![mon_left, mon_a, mon_b]);
    assert_eq!(
        three_topo
            .resolve_active_dock_monitor(mon_b.hmonitor, DockEdge::Left, true)
            .map(|d| d.hmonitor),
        Some(mon_left.hmonitor)
    );
    assert_eq!(
        three_topo
            .resolve_active_dock_monitor(mon_a.hmonitor, DockEdge::Right, true)
            .map(|d| d.hmonitor),
        Some(mon_b.hmonitor)
    );
    assert_eq!(
        three_topo
            .resolve_active_dock_monitor(mon_b.hmonitor, DockEdge::Bottom, false)
            .map(|d| d.hmonitor),
        Some(mon_a.hmonitor)
    );

    // 6. Hot-unplugging active secondary display falls back immediately (0 ms) to primary.
    let mut unplug_ctrl = DockMigrationController::new(mon_b.hmonitor);
    let primary_only = MonitorTopology::from_descriptors(vec![mon_a]);
    let unplug_actions = unplug_ctrl.tick(
        &primary_only,
        &cfg_mig,
        DockMigrationInput {
            now_ms: 3000,
            cursor_px: Some((960, 540)),
            raw_mouse_dy_px: 0,
            raw_mouse_is_absolute: false,
            mouse_button_down: false,
            window_movesize_active: false,
            dock_currently_visible: true,
            fullscreen_monitors: &[],
        },
    );
    assert!(unplug_actions.iter().any(|a| matches!(
        a,
        DockMigrationAction::RepositionToMonitor { target, animate_present: false, .. }
            if target.hmonitor == mon_a.hmonitor
    )));
    assert_eq!(unplug_ctrl.active_dock_monitor(), mon_a.hmonitor);

    // 7. Dock Settings menu exposes `dock_cfg:separate_spaces` and hot-reload updates it cleanly.
    let menu_items = build_dock_settings_menu_full(
        UiLocale::ZhCn,
        true,
        true,
        true,
        true,
        true,
        true,
        44,
        148,
    );
    let has_action = |target: &str| {
        menu_items.iter().any(|item| match item {
            PopoverMenuItem::Action { id, .. } => id == target,
            _ => false,
        })
    };
    assert!(has_action("dock_cfg:show_apps_launcher"));
    assert!(has_action("dock_cfg:separate_spaces"));

    let fx = build_p2_runtime("sep_toggle", vec![make_pin("app.a", "App A")], vec![]);
    assert!(fx.runtime.separate_spaces_enabled());
    fx.runtime.apply_live_dock_settings_from_struct(&ShellSettings {
        show_apps_launcher: false,
        separate_spaces: false,
        ..Default::default()
    });
    assert!(!fx.runtime.show_apps_launcher_enabled());
    assert!(!fx.runtime.separate_spaces_enabled());
    assert!(fx.runtime.take_due_multi_monitor_reconcile(100));
}

fn make_synthetic_rgba(w: u32, h: u32, top_rgb: [u8; 3], bot_rgb: [u8; 3]) -> Vec<u8> {
    let mut out = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        let t = y as f32 / (h.max(2) - 1) as f32;
        let r = (top_rgb[0] as f32 * (1.0 - t) + bot_rgb[0] as f32 * t).round() as u8;
        let g = (top_rgb[1] as f32 * (1.0 - t) + bot_rgb[1] as f32 * t).round() as u8;
        let b = (top_rgb[2] as f32 * (1.0 - t) + bot_rgb[2] as f32 * t).round() as u8;
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            out[i] = r;
            out[i + 1] = g;
            out[i + 2] = b;
            out[i + 3] = 255;
        }
    }
    out
}

fn assert_outer_1px_transparent(px: &[u8], pw: u32, ph: u32, label: &str) {
    for x in 0..pw {
        assert_eq!(px[(x * 4 + 3) as usize], 0, "{label}: top alpha!=0 at x={x}");
        assert_eq!(
            px[(((ph - 1) * pw + x) * 4 + 3) as usize],
            0,
            "{label}: bottom alpha!=0 at x={x}"
        );
    }
    for y in 0..ph {
        assert_eq!(px[(y * pw * 4 + 3) as usize], 0, "{label}: left alpha!=0 at y={y}");
        assert_eq!(
            px[((y * pw + (pw - 1)) * 4 + 3) as usize],
            0,
            "{label}: right alpha!=0 at y={y}"
        );
    }
}

#[test]
fn headless_gpu_p2_secondary_mixed_dpi_window_fan_and_apps_launcher_snapshots() {
    let Some(gpu) = Gpu::test_headless() else {
        eprintln!("shell-app: skipping headless GPU P2 probes (no GPU adapter)");
        return;
    };

    let visual_dir = std::env::var("DOCK_P0_VISUAL_DIR")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from);
    if let Some(ref dir) = visual_dir {
        fs::create_dir_all(dir).expect("create DOCK_P0_VISUAL_DIR");
    }

    // 1. Mixed-DPI Singleton Migrating Dock (`100%` vs `150%`) with virtual `rune:apps` 3x3 icon at index 0.
    let apps_icon = build_apps_launcher_icon(128);
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);

    for (tag, scale, monitor_w) in [("100", 1.0_f32, 1920.0_f32), ("150", 1.5_f32, 1920.0_f32)] {
        let mut apps_slot = DockItemState::with_straight_rgba(
            APPS_LAUNCHER_APP_ID,
            "应用",
            apps_icon.width,
            apps_icon.height,
            apps_icon.to_straight_rgba(),
        );
        apps_slot.is_pinned = true;
        apps_slot.is_running = false;
        apps_slot.is_active = false;

        let mut code_slot = DockItemState::with_straight_rgba(
            "app.code",
            "VS Code",
            64,
            64,
            make_synthetic_rgba(64, 64, [38, 128, 244], [24, 82, 186]),
        );
        code_slot.is_pinned = true;
        code_slot.is_running = true;
        code_slot.is_active = true;

        let mut term_slot = DockItemState::with_straight_rgba(
            "app.term",
            "Terminal",
            64,
            64,
            make_synthetic_rgba(64, 64, [52, 58, 70], [28, 32, 40]),
        );
        term_slot.is_pinned = false;
        term_slot.is_running = true;

        let canvas_w = 520.0_f32;
        let canvas_h = DOCK_WINDOW_HEIGHT_DIP;
        let mut state = DockState::new(
            vec![apps_slot, code_slot, term_slot],
            DockCallbacks::default(),
            (canvas_w, canvas_h),
        );
        state.set_monitor_width_dip(monitor_w);
        state.set_pixel_scale(scale);
        state.set_locale(UiLocale::ZhCn);
        state.set_downloads_stack(DownloadsStackViewState {
            enabled: true,
            ..Default::default()
        });
        state.set_recycle_bin(RecycleBinViewState::default());

        let mut rt = Runtime::new(state, dock_view, (canvas_w, canvas_h), Env::new(true, scale));
        rt.set_transparent(true);
        rt.frame(0.0);

        let pw = (canvas_w * scale).round() as u32;
        let ph = (canvas_h * scale).round() as u32;
        let target = Offscreen::new(&gpu.device, pw, ph);
        macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
        let px = target.read(&gpu.device);
        assert_outer_1px_transparent(&px, pw, ph, &format!("singleton_dock_{tag}"));

        if let Some(ref dir) = visual_dir {
            let png = encode_rgba_png_wic(pw, ph, &px).expect("encode singleton dock PNG");
            fs::write(dir.join(format!("vb_dock_p2_singleton_{tag}.png")), png)
                .expect("write singleton dock PNG");
        }
    }

    // 1b. Active (`1.0`) vs Inactive (`0.55` dimmed) per-monitor MenuBar offscreen GPU snapshots.
    let mut make_menubar_probe = |active: bool| -> Vec<u8> {
        let mut mb = MenuBarState {
            window_width_dip: 1280.0,
            dark: true,
            backdrop_mode: MenuBarBackdropMode::TahoeTransparent,
            light_wallpaper_top: false,
            locale: UiLocale::ZhCn,
            active_app_name: "Xcode".into(),
            active_window_title: "WindowsEx".into(),
            clock_text: "11月30日 周一 18:55".into(),
            battery_percent: Some(92),
            memory_percent: 48,
            volume_percent: 65,
            reduce_motion: true,
            ..MenuBarState::default()
        };
        mb.set_active_monitor(active);

        let mut rt = Runtime::new(
            mb,
            menubar_view,
            (1280.0, MENUBAR_HEIGHT_DIP),
            Env::new(true, 1.0),
        );
        rt.set_transparent(true);
        rt.frame(0.0);

        let target = Offscreen::new(&gpu.device, 1280, MENUBAR_HEIGHT_DIP as u32);
        macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
        target.read(&gpu.device)
    };

    let mb_active_px = make_menubar_probe(true);
    let mb_inactive_px = make_menubar_probe(false);
    let fg_luma_sum = |px: &[u8]| -> u64 {
        px.as_chunks::<4>()
            .0
            .iter()
            .map(|c| {
                // Highlighted text/icons have substantially brighter RGB than dark tint backdrop.
                let max_c = c[0].max(c[1]).max(c[2]) as u64;
                if max_c >= 40 {
                    c[0] as u64 + c[1] as u64 + c[2] as u64
                } else {
                    0
                }
            })
            .sum()
    };
    let active_fg_luma = fg_luma_sum(&mb_active_px);
    let inactive_fg_luma = fg_luma_sum(&mb_inactive_px);
    assert!(
        active_fg_luma > 0 && inactive_fg_luma > 0 && inactive_fg_luma < active_fg_luma * 8 / 10,
        "inactive MenuBar foreground opacity (0.55) must visibly dim below active bar: active={active_fg_luma}, inactive={inactive_fg_luma}"
    );
    if let Some(ref dir) = visual_dir {
        let active_png = encode_rgba_png_wic(1280, MENUBAR_HEIGHT_DIP as u32, &mb_active_px)
            .expect("encode active menubar PNG");
        fs::write(dir.join("vb_menubar_active_100.png"), active_png)
            .expect("write vb_menubar_active_100.png");
        let inactive_png = encode_rgba_png_wic(1280, MENUBAR_HEIGHT_DIP as u32, &mb_inactive_px)
            .expect("encode inactive menubar PNG");
        fs::write(
            dir.join("vb_menubar_inactive_dimmed_100.png"),
            inactive_png,
        )
        .expect("write vb_menubar_inactive_dimmed_100.png");
    }

    // 2. Window Fan Hover Flyout (`scale = 2.0`, 3 cards: active thumbnail, minimized preview, fallback).
    let thumb_a = RgbaImage::new(220, 140, make_synthetic_rgba(220, 140, [48, 92, 168], [22, 34, 62]));
    let thumb_b = RgbaImage::new(220, 140, make_synthetic_rgba(220, 140, [68, 128, 98], [26, 48, 42]));
    let app_icon_img = RgbaImage::new(
        apps_icon.width,
        apps_icon.height,
        apps_icon.to_straight_rgba(),
    );
    let fan_content = PopoverContent::WindowFan {
        app_id: "app.code".into(),
        app_name: "Visual Studio Code".into(),
        windows: vec![
            WindowFanCard::new(101, "main.rs — WindowsEx", true, false)
                .with_thumbnail(thumb_a)
                .with_app_icon(app_icon_img.clone()),
            WindowFanCard::new(102, "popovers.rs (已最小化)", false, true)
                .with_thumbnail(thumb_b)
                .with_app_icon(app_icon_img.clone()),
            WindowFanCard::new(103, "Terminal — cargo test", false, false)
                .with_app_icon(app_icon_img),
        ],
        is_zh: true,
    };
    let (fw, fh) = compute_popover_size_dip(&fan_content);
    let f_canvas_w = fw + POPOVER_SHADOW_MARGIN_DIP * 2.0;
    let f_canvas_h = fh + POPOVER_SHADOW_MARGIN_DIP * 2.0;
    let mut fan_state = PopoverState::new(fan_content.clone(), PopoverCallbacks::default());
    fan_state.set_locale(UiLocale::ZhCn);
    fan_state.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
    fan_state.set_reduce_motion(true);
    fan_state.open(fan_content);

    let f_scale = 2.0_f32;
    let mut fan_rt = Runtime::new(
        fan_state,
        popover_view,
        (f_canvas_w, f_canvas_h),
        Env::new(true, f_scale),
    );
    fan_rt.set_transparent(true);
    fan_rt.frame(0.1);
    let fpw = (f_canvas_w * f_scale).round() as u32;
    let fph = (f_canvas_h * f_scale).round() as u32;
    let fan_target = Offscreen::new(&gpu.device, fpw, fph);
    macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &fan_target, &mut fan_rt);
    let fan_px = fan_target.read(&gpu.device);
    assert_outer_1px_transparent(&fan_px, fpw, fph, "window_fan_200");
    if let Some(ref dir) = visual_dir {
        let png = encode_rgba_png_wic(fpw, fph, &fan_px).expect("encode window fan PNG");
        fs::write(dir.join("vb_dock_p2_window_fan_200.png"), png)
            .expect("write vb_dock_p2_window_fan_200.png");
    }

    // 3. Apps Launcher Floating Frosted-Glass Grid (`scale = 1.5`, zh-CN, recent row + 24 mixed-shape
    //    normalized squircle tiles overflowing viewport so uniform icon sizing & scrollbar render).
    let a_canvas_w = APPS_LAUNCHER_WIDTH_DIP + POPOVER_SHADOW_MARGIN_DIP * 2.0;
    let a_canvas_h = APPS_LAUNCHER_HEIGHT_DIP + POPOVER_SHADOW_MARGIN_DIP * 2.0;
    let mut apps_state = AppsLauncherState::new(AppsLauncherCallbacks::default());
    apps_state.set_locale(UiLocale::ZhCn);
    apps_state.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
    apps_state.set_reduce_motion(true);

    // Synthesize 3 radically different source icon shapes (tiny centered 32px legacy glyph inside
    // 256px canvas, full-bleed sharp 90° square, and irregular circle glyph) and pass every one
    // through `apply_squircle_tile(&raw, 128)` to verify 100% uniform visual size on screen.
    let make_normalized_tile = |kind: usize, rgb: [u8; 3]| -> (u32, u32, Vec<u8>) {
        let sz = 256usize;
        let mut premul = vec![0u8; sz * sz * 4];
        for y in 0..sz {
            for x in 0..sz {
                let inside = match kind % 3 {
                    // Full-bleed sharp 90° square (like AMD Software / Bug Report)
                    0 => true,
                    // Tiny centered 44px legacy glyph with huge transparent padding (like 7-Zip Help)
                    1 => (106..150).contains(&x) && (106..150).contains(&y),
                    // Irregular circular transparent silhouette (like Chrome / WeChat)
                    _ => {
                        let dx = x as f32 - 128.0;
                        let dy = y as f32 - 128.0;
                        dx * dx + dy * dy <= 92.0 * 92.0
                    }
                };
                if inside {
                    let i = (y * sz + x) * 4;
                    premul[i] = rgb[0];
                    premul[i + 1] = rgb[1];
                    premul[i + 2] = rgb[2];
                    premul[i + 3] = 255;
                }
            }
        }
        let tile = apply_squircle_tile(
            &IconRgba {
                width: sz as u32,
                height: sz as u32,
                pixels: premul,
            },
            128,
        );
        (tile.width, tile.height, tile.to_straight_rgba())
    };

    let defs = [
        ("app.argus", "Argus", AppsLauncherCategory::Developer, true, [44, 134, 248], true),
        ("app.7zip", "7-Zip", AppsLauncherCategory::Utilities, false, [246, 196, 62], true),
        ("app.wx", "微信", AppsLauncherCategory::Social, true, [42, 196, 98], true),
        ("app.amd", "AMD Software", AppsLauncherCategory::System, false, [230, 56, 56], true),
        ("app.clash", "Clash Verge", AppsLauncherCategory::Utilities, true, [118, 92, 244], true),
        ("app.fallback", "备忘录", AppsLauncherCategory::Productivity, false, [132, 140, 156], false),
        ("app.vs", "Visual Studio", AppsLauncherCategory::Developer, false, [154, 86, 232], true),
        ("app.chrome", "Google Chrome", AppsLauncherCategory::Productivity, false, [66, 133, 244], true),
        ("app.edge", "Microsoft Edge", AppsLauncherCategory::Productivity, false, [24, 168, 212], true),
        ("app.steam", "Steam", AppsLauncherCategory::Games, false, [36, 64, 118], true),
        ("app.todesk", "ToDesk", AppsLauncherCategory::Utilities, false, [52, 142, 235], true),
        ("app.huorong", "火绒安全软件", AppsLauncherCategory::System, false, [240, 148, 42], true),
        ("app.git", "Git Bash", AppsLauncherCategory::Developer, false, [238, 86, 52], true),
        ("app.py", "Python 3.14", AppsLauncherCategory::Developer, false, [56, 118, 178], true),
        ("app.node", "Node.js", AppsLauncherCategory::Developer, false, [84, 172, 68], true),
        ("app.excel", "Excel", AppsLauncherCategory::Productivity, false, [34, 138, 72], true),
        ("app.word", "Word", AppsLauncherCategory::Productivity, false, [40, 96, 192], true),
        ("app.ppt", "PowerPoint", AppsLauncherCategory::Productivity, false, [218, 78, 44], true),
        ("app.logi", "Logi Options+", AppsLauncherCategory::Utilities, false, [92, 102, 116], true),
        ("app.ghub", "Logitech G HUB", AppsLauncherCategory::Games, false, [32, 184, 242], true),
        ("app.vmware", "VMware Pro", AppsLauncherCategory::Developer, false, [236, 134, 34], true),
        ("app.uu", "UU加速器", AppsLauncherCategory::Games, false, [44, 176, 224], true),
        ("app.everything", "Everything", AppsLauncherCategory::Utilities, false, [242, 162, 36], true),
        ("app.np3", "Notepad3", AppsLauncherCategory::Utilities, false, [76, 132, 196], true),
    ];
    let sample_tiles: Vec<AppsLauncherItem> = defs
        .into_iter()
        .enumerate()
        .map(|(idx, (id, title, cat, pinned, rgb, with_icon))| {
            let mut it = AppsLauncherItem::new(id, title, cat).with_pinned(pinned);
            if with_icon {
                let (w, h, rgba) = make_normalized_tile(idx, rgb);
                it.set_straight_rgba(w, h, rgba);
            }
            it
        })
        .collect();
    apps_state.set_recent_apps(sample_tiles[..4].to_vec());
    apps_state.set_all_apps(sample_tiles);
    apps_state.reset_for_open();
    apps_state.snap_open_settled();

    let a_scale = 1.5_f32;
    let mut apps_rt = Runtime::new(
        apps_state,
        apps_launcher_view,
        (a_canvas_w, a_canvas_h),
        Env::new(true, a_scale),
    );
    apps_rt.set_transparent(true);
    apps_rt.frame(0.1);
    apps_rt.frame(0.2);
    let apw = (a_canvas_w * a_scale).round() as u32;
    let aph = (a_canvas_h * a_scale).round() as u32;
    let apps_target = Offscreen::new(&gpu.device, apw, aph);
    macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &apps_target, &mut apps_rt);
    let apps_px = apps_target.read(&gpu.device);
    assert_outer_1px_transparent(&apps_px, apw, aph, "apps_launcher_150");
    if let Some(ref dir) = visual_dir {
        let png = encode_rgba_png_wic(apw, aph, &apps_px).expect("encode apps launcher PNG");
        fs::write(dir.join("vb_dock_p2_apps_launcher_150.png"), png)
            .expect("write vb_dock_p2_apps_launcher_150.png");
    }
}

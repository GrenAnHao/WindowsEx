use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use shell_ui::{
    AppsLauncherCallbacks, AppsLauncherCategory, AppsLauncherItem, AppsLauncherState, UiLocale,
};
use shell_win32::{AppCategory, MonitorMetrics, SpotlightEntry};

use crate::state::ShellRuntime;

use super::*;

#[test]
fn closing_apps_launcher_releases_catalog_and_ui_item_vectors_and_reopens_cleanly() {
    let mut ctrl = AppsLauncherController::new(true);
    ctrl.catalog = (0..12)
        .map(|i| SpotlightEntry {
            id: format!("app-{i}"),
            title: format!("App {i}"),
            subtitle: String::new(),
            kind: shell_win32::SpotlightItemKind::Application,
            category: AppCategory::Utilities,
            launch_path: Some(PathBuf::from(format!("C:\\Apps\\app-{i}.exe"))),
            hwnd: None,
            command_id: None,
            icon_path: None,
            aumid: None,
        })
        .collect();
    assert_eq!(ctrl.catalog.len(), 12);

    let mut state = AppsLauncherState::new(AppsLauncherCallbacks::default());
    let mut item = AppsLauncherItem::new("app-0", "App 0", AppsLauncherCategory::Utilities);
    item.set_straight_rgba(4, 4, vec![255u8; 4 * 4 * 4]);
    state.set_all_apps(vec![item.clone()]);
    state.set_recent_apps(vec![item.clone()]);
    state.set_filtered_apps(vec![item]);
    assert!(state.is_open);
    assert_eq!(state.all_apps.len(), 1);
    assert_eq!(state.recent_apps.len(), 1);
    assert!(state.filtered_apps.is_some());
    assert!(state.external_filtering);

    ctrl.clear_closed_catalog();
    clear_closed_launcher_state(&mut state);

    assert!(ctrl.catalog.is_empty());
    assert_eq!(ctrl.catalog.capacity(), 0);
    assert!(!state.is_open);
    assert!(state.all_apps.is_empty());
    assert!(state.recent_apps.is_empty());
    assert!(state.filtered_apps.is_none());
    assert!(!state.external_filtering);

    // Reopening repopulates cleanly without stale external filtering flags.
    state.reset_for_open();
    state.set_all_apps(vec![AppsLauncherItem::new(
        "app-reopened",
        "Reopened App",
        AppsLauncherCategory::Productivity,
    )]);
    assert!(state.is_open);
    assert_eq!(state.visible_apps().len(), 1);
    assert_eq!(state.visible_apps()[0].id, "app-reopened");
}

#[test]
fn hydrator_priority_serves_recents_then_scrolled_viewport_then_all_176_items() {
    let mut pending: Vec<LauncherIconMiss> = (0..176)
        .map(|i| LauncherIconMiss {
            grid_idx: Some(i),
            app_id: format!("app-{i}"),
            icon_path: None,
            launch_path: None,
            aumid: None,
        })
        .collect();
    pending.push(LauncherIconMiss {
        grid_idx: None,
        app_id: "recent-0".into(),
        icon_path: None,
        launch_path: None,
        aumid: None,
    });

    // 1. Recent item always wins even when scrolled to bottom (index 162).
    let (pos, prio) = pick_next_hydration_index(&pending, 162).expect("recent item");
    assert!(prio);
    assert_eq!(pending.remove(pos).app_id, "recent-0");

    // 2. While scrolled to bottom (`visible_start = 162`), all 14 bottom items (162..176)
    //    are prioritized immediately ahead of offscreen items 0..161!
    let mut bottom_order = Vec::new();
    for _ in 0..14 {
        let (p, is_prio) = pick_next_hydration_index(&pending, 162).expect("bottom item");
        assert!(is_prio);
        bottom_order.push(pending.remove(p).app_id);
    }
    assert_eq!(bottom_order.first().map(String::as_str), Some("app-162"));
    assert_eq!(bottom_order.last().map(String::as_str), Some("app-175"));

    // 3. Remaining 162 offscreen items still drain completely (zero truncation at 36).
    let mut rest = 0usize;
    while let Some((p, is_prio)) = pick_next_hydration_index(&pending, 162) {
        assert!(!is_prio);
        pending.remove(p);
        rest += 1;
    }
    assert_eq!(rest, 162);
    assert!(pending.is_empty());
}

#[test]
fn apps_launcher_sync_filter_increments_query_gen_and_resolves_stale_catalog_and_uwp() {
    use shell_ui::{DockState, MenuBarState, PopoverState, SpotlightState};
    use shell_win32::{PinStore, ShellSettingsStore, SpotlightIndexer};

    let pid = std::process::id();
    let base = std::env::temp_dir().join(format!("rune_apps_launcher_test_{pid}"));
    let pin_path = base.with_extension("pins.json");
    let settings_path = base.with_extension("settings.json");
    let _ = std::fs::remove_file(&pin_path);
    let _ = std::fs::remove_file(&settings_path);

    let layout = crate::layout::compute_shell_layout_from_metrics(MonitorMetrics::from_raw(
        0, 0, 1920, 1080, 96,
    ));
    let mb_app = rune::App::new(rune::AppSpec::new(
        "Test MB",
        layout.menubar_size_dip,
        MenuBarState::default,
        shell_ui::menubar_view,
    ));
    let dock_app = rune::App::new(rune::AppSpec::new(
        "Test Dock",
        layout.dock_size_dip,
        DockState::default,
        shell_ui::dock_view,
    ));
    let pop_app = rune::App::new(rune::AppSpec::new(
        "Test Pop",
        (320.0, 240.0),
        PopoverState::default,
        shell_ui::popover_view,
    ));
    let sp_app = rune::App::new(rune::AppSpec::new(
        "Test Spotlight",
        (640.0, 64.0),
        SpotlightState::default,
        shell_ui::spotlight_view,
    ));

    let indexed_app = SpotlightEntry {
        id: "app:c:\\apps\\alpha.exe".into(),
        title: "AlphaTool".into(),
        subtitle: "Application".into(),
        kind: shell_win32::SpotlightItemKind::Application,
        category: AppCategory::Utilities,
        launch_path: Some(PathBuf::from(r"C:\Apps\alpha.exe")),
        hwnd: None,
        command_id: None,
        icon_path: None,
        aumid: None,
    };
    let indexer = SpotlightIndexer::with_preloaded_apps(vec![indexed_app.clone()]);
    let runtime = Arc::new(ShellRuntime::new(
        layout,
        true,
        Arc::new(crate::state::UiIconStore::default()),
        mb_app.handle(),
        dock_app.handle(),
        pop_app.handle(),
        sp_app.handle(),
        Vec::new(),
        PinStore::load_or_seed_at(pin_path.clone(), Vec::new),
        ShellSettingsStore::load_or_default_at(settings_path.clone()),
        UiLocale::EnUs,
        false,
        Some(indexer),
    ));

    // Inject a UWP app into `discovered_uwp_apps` AFTER `ctrl.catalog` is empty/stale.
    runtime.set_discovered_uwp_apps(vec![crate::os_services::AppLaunchEntry {
        aumid: "Microsoft.WindowsTerminal_8wekyb3d8bbwe!App".into(),
        display_name: "Terminal".into(),
        description: "Modern Terminal".into(),
        package_family_name: "Microsoft.WindowsTerminal_8wekyb3d8bbwe".into(),
        install_dir: None,
        shell_launch_path: PathBuf::from(
            r"shell:AppsFolder\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App",
        ),
        logo_rgba: None,
    }]);

    let mut ctrl = AppsLauncherController::new(true);
    assert!(ctrl.catalog.is_empty());
    let gen0 = ctrl.query_gen.load(Ordering::Acquire);

    // Filtering with 0 icon misses (already cached or iconless) still increments `query_gen`.
    let filtered =
        ctrl.apply_query_or_category_sync("terminal", AppsLauncherCategory::All, &runtime);
    let gen1 = ctrl.query_gen.load(Ordering::Acquire);
    assert!(gen1 > gen0, "0-miss filter must increment query_gen");
    assert_eq!(filtered.len(), 1);
    assert_eq!(
        filtered[0].id,
        "uwp:microsoft.windowsterminal_8wekyb3d8bbwe!app"
    );

    // Even with empty `ctrl.catalog` AND empty `last_ranked_entries`, `resolve_entry_by_id`
    // finds both the live UWP entry and synthesized `uwp:<AUMID>`.
    ctrl.catalog.clear();
    ctrl.last_ranked_entries.clear();
    let resolved_uwp = ctrl
        .resolve_entry_by_id("uwp:microsoft.windowsterminal_8wekyb3d8bbwe!app", &runtime)
        .expect("live merged UWP entry");
    assert_eq!(
        resolved_uwp.aumid.as_deref(),
        Some("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App")
    );

    let synth_uwp = ctrl
        .resolve_entry_by_id("uwp:Microsoft.WindowsCalculator_8wekyb3d8bbwe!App", &runtime)
        .expect("synthesized uwp fallback");
    assert_eq!(
        synth_uwp.launch_path.as_deref(),
        Some(std::path::Path::new(
            r"shell:AppsFolder\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"
        ))
    );
    assert_eq!(
        ctrl.resolve_entry_by_id(&indexed_app.id, &runtime)
            .map(|e| e.id),
        Some(indexed_app.id)
    );

    let _ = std::fs::remove_file(pin_path);
    let _ = std::fs::remove_file(settings_path);
}

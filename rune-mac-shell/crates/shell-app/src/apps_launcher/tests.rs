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

#[test]
fn hydrator_page_priority_covers_full_7x5_page_then_next_and_prev_page_lookahead() {
    let mut pending: Vec<LauncherIconMiss> = (0..140)
        .map(|i| LauncherIconMiss {
            grid_idx: Some(i),
            app_id: format!("app-{i:03}"),
            icon_path: None,
            launch_path: None,
            aumid: None,
        })
        .collect();

    // Fullscreen Launchpad 7x5 = 35 tiles/page. Standing on page 2 (`visible_start = 70`),
    // current page `70..105` must be selected first with `is_priority = true`.
    let (wave_cur, prio_cur) = take_hydration_wave(&mut pending, 70, 35, 40, 48);
    assert!(prio_cur);
    assert_eq!(wave_cur.len(), 35);
    assert_eq!(wave_cur.first().map(|m| m.app_id.as_str()), Some("app-070"));
    assert_eq!(wave_cur.last().map(|m| m.app_id.as_str()), Some("app-104"));

    // Next priority tier must be adjacent next page (`105..140`, 35 items) ahead of earlier pages.
    let (next_pos, next_prio) =
        pick_next_hydration_index_with_window(&pending, 70, 35).expect("next page lookahead");
    assert!(!next_prio);
    assert_eq!(pending[next_pos].app_id, "app-105");
    let (wave_next, prio_next) = take_hydration_wave(&mut pending, 70, 35, 40, 35);
    assert!(!prio_next);
    assert_eq!(wave_next.len(), 35);
    assert_eq!(wave_next.first().map(|m| m.app_id.as_str()), Some("app-105"));
    assert_eq!(wave_next.last().map(|m| m.app_id.as_str()), Some("app-139"));

    // Next tier must be adjacent previous page (`35..70`) ahead of page 0 (`0..35`).
    let (prev_pos, prev_prio) =
        pick_next_hydration_index_with_window(&pending, 70, 35).expect("prev page lookahead");
    assert!(!prev_prio);
    assert_eq!(pending[prev_pos].app_id, "app-035");

    // `take_priority_hydration_items` isolates recents + current visible page before offscreen.
    let mut mixed = vec![
        LauncherIconMiss {
            grid_idx: Some(50),
            app_id: "offscreen-50".into(),
            icon_path: None,
            launch_path: None,
            aumid: None,
        },
        LauncherIconMiss {
            grid_idx: Some(10),
            app_id: "page0-10".into(),
            icon_path: None,
            launch_path: None,
            aumid: None,
        },
        LauncherIconMiss {
            grid_idx: None,
            app_id: "recent-0".into(),
            icon_path: None,
            launch_path: None,
            aumid: None,
        },
    ];
    let prio_only = take_priority_hydration_items(&mut mixed, 0, 35);
    assert_eq!(
        prio_only
            .iter()
            .map(|m| m.app_id.as_str())
            .collect::<Vec<_>>(),
        vec!["recent-0", "page0-10"]
    );
    assert_eq!(mixed.len(), 1);
    assert_eq!(mixed[0].app_id, "offscreen-50");
}

fn make_prewarm_test_runtime(
    dir: &std::path::Path,
    cache: shell_win32::DiskIconCache,
    entries: Vec<SpotlightEntry>,
    capacity: usize,
) -> Arc<ShellRuntime> {
    use shell_ui::{DockState, MenuBarState, PopoverState, SpotlightState};
    use shell_win32::{PinStore, ShellSettingsStore, SpotlightIndexer};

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
    let store = Arc::new(
        crate::state::UiIconStore::with_launcher_disk_cache_and_capacity(cache, capacity),
    );
    Arc::new(ShellRuntime::new(
        layout,
        true,
        store,
        mb_app.handle(),
        dock_app.handle(),
        pop_app.handle(),
        sp_app.handle(),
        Vec::new(),
        PinStore::load_or_seed_at(dir.join("pins.json"), Vec::new),
        ShellSettingsStore::load_or_default_at(dir.join("settings.json")),
        UiLocale::ZhCn,
        false,
        Some(SpotlightIndexer::with_preloaded_apps(entries)),
    ))
}

fn make_cached_shortcut_entry(
    dir: &std::path::Path,
    cache: &shell_win32::DiskIconCache,
    idx: usize,
) -> SpotlightEntry {
    use shell_win32::{IconCacheKey, StraightIconRgba};

    let lnk = dir.join(format!("app-{idx:02}.lnk"));
    std::fs::write(&lnk, format!("stub-{idx}")).expect("write lnk stub");
    let app_id = format!("app:{idx:02}");
    let rgba = StraightIconRgba {
        width: 4,
        height: 4,
        pixels: vec![0xCC; 4 * 4 * 4],
    };
    let key = IconCacheKey::for_launcher_shortcut(
        &app_id,
        Some(&lnk),
        Some(&lnk),
        crate::state::LAUNCHER_ICON_TARGET_PX,
    );
    cache
        .write_straight(key, &rgba)
        .expect("write shortcut disk cache");
    SpotlightEntry {
        id: app_id,
        title: format!("App {idx:02}"),
        subtitle: "Application".into(),
        kind: shell_win32::SpotlightItemKind::Application,
        category: AppCategory::Utilities,
        launch_path: Some(lnk.clone()),
        hwnd: None,
        command_id: None,
        icon_path: Some(lnk),
        aumid: None,
    }
}

fn make_cached_uwp_entry(
    cache: &shell_win32::DiskIconCache,
    aumid: &str,
    title: &str,
) -> SpotlightEntry {
    use shell_win32::{IconCacheKey, StraightIconRgba};

    let app_id = format!("uwp:{}", aumid.to_ascii_lowercase());
    let rgba = StraightIconRgba {
        width: 4,
        height: 4,
        pixels: vec![0xBB; 4 * 4 * 4],
    };
    let key = IconCacheKey::for_launcher_uwp(aumid, crate::state::LAUNCHER_ICON_TARGET_PX);
    cache
        .write_straight(key, &rgba)
        .expect("write uwp disk cache");
    SpotlightEntry {
        id: app_id,
        title: title.into(),
        subtitle: "Application".into(),
        kind: shell_win32::SpotlightItemKind::Application,
        category: AppCategory::Productivity,
        launch_path: Some(PathBuf::from(format!(r"shell:AppsFolder\{aumid}"))),
        hwnd: None,
        command_id: None,
        icon_path: None,
        aumid: Some(aumid.into()),
    }
}

#[test]
fn prewarm_warms_disk_cached_shortcut_and_uwp_pages_for_zero_miss_first_open() {
    use shell_win32::{AppsRecentRecord, DiskIconCache};
    use std::collections::{HashMap, HashSet};
    use std::sync::Mutex;
    use std::sync::atomic::AtomicBool;

    let dir = std::env::temp_dir().join(format!(
        "rune_apps_launcher_prewarm_test_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");

    let cache = DiskIconCache::new(dir.join("icon_cache"));
    let mut entries: Vec<SpotlightEntry> = (0..38)
        .map(|i| make_cached_shortcut_entry(&dir, &cache, i))
        .collect();
    for i in 0..2usize {
        entries.push(make_cached_uwp_entry(
            &cache,
            &format!("Contoso.TestApp{i}_8wekyb3d8bbwe!App"),
            &format!("UWP App {i}"),
        ));
    }

    let runtime = make_prewarm_test_runtime(&dir, cache, entries.clone(), 512);
    let recents = vec![AppsRecentRecord {
        id: entries[39].id.clone(),
        title: entries[39].title.clone(),
        launch_path: entries[39].launch_path.clone(),
        icon_path: entries[39].icon_path.clone(),
        aumid: entries[39].aumid.clone(),
    }];

    let plan = collect_prewarm_plan(&recents, &entries, &runtime.icon_store);
    assert_eq!(plan.misses.len(), 40);
    assert!(plan.misses[0].grid_idx.is_none());
    assert_eq!(plan.misses[0].app_id, entries[39].id);

    let stop = Arc::new(AtomicBool::new(false));
    let warmed = prewarm_launcher_plan_blocking(plan, &runtime, &stop);
    assert_eq!(warmed, 40);

    let session = Mutex::new(HashMap::new());
    let (ui_items, open_misses) = catalog::build_apps_launcher_items_cached_only(
        &entries,
        &HashSet::new(),
        &runtime,
        &session,
    );
    assert!(
        open_misses.is_empty(),
        "first open after prewarm must have 0 misses across all pages"
    );
    assert_eq!(ui_items.len(), 40);
    assert!(
        ui_items
            .iter()
            .all(|it| it.has_icon && it.gpu_icon.generation() > 0)
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn prewarm_respects_lru_capacity_and_preserves_recents_and_page_one() {
    use shell_win32::{AppsRecentRecord, DiskIconCache};
    use std::sync::atomic::AtomicBool;

    let dir = std::env::temp_dir().join(format!(
        "rune_apps_launcher_prewarm_cap_test_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");

    let cache = DiskIconCache::new(dir.join("icon_cache"));
    let entries: Vec<SpotlightEntry> = (0..20)
        .map(|i| make_cached_shortcut_entry(&dir, &cache, i))
        .collect();
    let recents = vec![
        AppsRecentRecord {
            id: entries[18].id.clone(),
            title: entries[18].title.clone(),
            launch_path: entries[18].launch_path.clone(),
            icon_path: entries[18].icon_path.clone(),
            aumid: None,
        },
        AppsRecentRecord {
            id: entries[19].id.clone(),
            title: entries[19].title.clone(),
            launch_path: entries[19].launch_path.clone(),
            icon_path: entries[19].icon_path.clone(),
            aumid: None,
        },
    ];

    // Bounded capacity (12) smaller than catalog (20): recents (2) + Page 1 (first 10) must stay
    // resident without being evicted by tail items `10..18`.
    let runtime = make_prewarm_test_runtime(&dir, cache.clone(), entries.clone(), 12);
    let plan = collect_prewarm_plan(&recents, &entries, &runtime.icon_store);
    assert_eq!(plan.priority_ids.len(), 12);
    assert_eq!(plan.misses.len(), 12);

    let stop = Arc::new(AtomicBool::new(false));
    let warmed = prewarm_launcher_plan_blocking(plan, &runtime, &stop);
    assert_eq!(warmed, 12);
    assert!(runtime.icon_store.has_cached_launcher_icon("app:18"));
    assert!(runtime.icon_store.has_cached_launcher_icon("app:19"));
    for i in 0..10 {
        assert!(
            runtime
                .icon_store
                .has_cached_launcher_icon(&format!("app:{i:02}")),
            "page-1 item app:{i:02} must remain resident"
        );
    }
    assert!(!runtime.icon_store.has_cached_launcher_icon("app:10"));

    // Late UWP discovery merging 2 high-priority apps at catalog head must evict only tail slots
    // (`app:08`, `app:09`), never recents (`app:18`, `app:19`) or Page 1 head (`app:00..app:07`).
    let mut merged = vec![
        make_cached_uwp_entry(&cache, "Contoso.FrontA_8wekyb3d8bbwe!App", "Front A"),
        make_cached_uwp_entry(&cache, "Contoso.FrontB_8wekyb3d8bbwe!App", "Front B"),
    ];
    merged.extend(entries);
    let uwp_plan = collect_prewarm_plan(&recents, &merged, &runtime.icon_store);
    assert_eq!(uwp_plan.misses.len(), 2);
    let warmed_uwp = prewarm_launcher_plan_blocking(uwp_plan, &runtime, &stop);
    assert_eq!(warmed_uwp, 2);
    assert!(runtime.icon_store.has_cached_launcher_icon("app:18"));
    assert!(runtime.icon_store.has_cached_launcher_icon("app:19"));
    assert!(
        runtime
            .icon_store
            .has_cached_launcher_icon("uwp:contoso.fronta_8wekyb3d8bbwe!app")
    );
    assert!(
        runtime
            .icon_store
            .has_cached_launcher_icon("uwp:contoso.frontb_8wekyb3d8bbwe!app")
    );
    for i in 0..8 {
        assert!(
            runtime
                .icon_store
                .has_cached_launcher_icon(&format!("app:{i:02}")),
            "head item app:{i:02} must not be evicted by late UWP prewarm"
        );
    }

    // Setting shell quitting aborts subsequent prewarm passes cleanly.
    runtime.quit_shell();
    let tail_plan = collect_prewarm_plan(&[], &merged[10..], &runtime.icon_store);
    assert!(!tail_plan.misses.is_empty());
    assert_eq!(prewarm_launcher_plan_blocking(tail_plan, &runtime, &stop), 0);

    let _ = std::fs::remove_dir_all(&dir);
}

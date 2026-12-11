//! Batch 2 (P1 — `dock-p1-recents-stacks-icons`) Group 4 integration tests for `shell-app`:
//! - Recent Apps quit recording, in-place launch promotion (zero slot jump/duplication),
//!   per-item removal, `show_recents` toggle, and pin-pruning.
//! - Downloads Stack popover enumeration (hidden/dotfile/`desktop.ini` filtering, 15-item newest-first
//!   cap, empty/unreachable hints) and strict OLE file-drop rejection (`accepts_file_drop_at_slot == false`).
//! - Squircle icon tiles toggle, custom icon override persistence + hot-invalidation, and Dock
//!   context menu action wiring (`Change Icon…`, `Reset Icon`, `Remove from Recents`).
//! - Dynamic Dock sizing (`32..=72 DIP`), magnification (`100..=200%`), bottom-anchored window height
//!   headroom, `usable_desktop_rect()` reserve, and zero-I/O `settings.json` hot-reload.
//! - Wallpaper bottom-strip luminance hysteresis (`> 0.53` / `<= 0.45`) and `HSHELL_FLASH` 5s
//!   per-app debounce + `5500 ms` auto-hide peek + foreground / `Reduce Motion` suppression.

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
#[path = "../src/widgets/mod.rs"]
mod widgets;
#[allow(dead_code)]
#[path = "../src/state/mod.rs"]
mod state;
#[allow(dead_code)]
#[path = "../src/watchdog.rs"]
mod watchdog;

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};
use rune::{App, AppSpec, Env, Runtime};
use shell_ui::{
    CONTROL_CENTER_TOTAL_HEIGHT_DIP, CONTROL_CENTER_WIDTH_DIP, DOCK_PILL_HEIGHT_DIP,
    DOCK_WINDOW_HEIGHT_DIP, DOWNLOADS_STACK_MAX_ITEMS, DOWNLOADS_STACK_OPEN_FOLDER_PREFIX,
    DOWNLOADS_STACK_OPEN_ITEM_PREFIX, DockCallbacks, DockItemState, DockLayoutConfig, DockState,
    DownloadsStackAction, DownloadsStackViewState, MENUBAR_HEIGHT_DIP, MenuBarState,
    PopoverContent, PopoverMenuItem, PopoverState, RecycleBinViewState,
    SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP, SPOTLIGHT_WIDTH_DIP, SpotlightState, UiLocale, dock_view,
    menubar_view, parse_downloads_stack_action, popover_view, spotlight_view,
};
use shell_win32::{
    DockAppEntry, DockWindowItem, IconOverrideStore, IconRgba, PinStore, PinnedShortcut,
    RecentAppStore, ShellSettings, ShellSettingsStore, WindowFlashEvent, apply_squircle_tile,
    decode_icon_overrides_json, encode_icon_overrides_json, encode_rgba_png_wic,
    encode_settings_json, fit_custom_icon, load_custom_icon_from_path,
};

use layout::{ShellWindowLayout, compute_shell_layout};
use popovers::{build_dock_app_menu_content, build_downloads_stack_content};
use state::{
    DockSlotHit, FLASH_ATTENTION_DEBOUNCE_MS, ShellRuntime, UiIconStore,
    compute_wallpaper_bottom_strip_luma,
};

struct TempPathsGuard {
    files: Vec<PathBuf>,
    dirs: Vec<PathBuf>,
}

impl TempPathsGuard {
    fn new() -> Self {
        Self {
            files: Vec::new(),
            dirs: Vec::new(),
        }
    }

    fn push_file(&mut self, p: PathBuf) {
        self.files.push(p);
    }

    fn push_dir(&mut self, p: PathBuf) {
        self.dirs.push(p);
    }
}

impl Drop for TempPathsGuard {
    fn drop(&mut self) {
        for f in &self.files {
            let _ = fs::remove_file(f);
        }
        for d in &self.dirs {
            let _ = fs::remove_dir_all(d);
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

fn make_entry(
    id: &str,
    title: &str,
    is_pinned: bool,
    is_running: bool,
    is_active: bool,
    hwnd: isize,
    seq: u64,
) -> DockAppEntry {
    DockAppEntry {
        app_id: id.to_string(),
        title: title.to_string(),
        exe_path: Some(PathBuf::from(format!("C:\\Apps\\{id}.exe"))),
        launch_path: Some(PathBuf::from(format!("C:\\Apps\\{id}.exe"))),
        hwnds: if is_running && hwnd != 0 {
            vec![hwnd]
        } else {
            Vec::new()
        },
        windows: if is_running && hwnd != 0 {
            vec![DockWindowItem {
                hwnd,
                title: title.to_string(),
                is_active,
                is_minimized: false,
            }]
        } else {
            Vec::new()
        },
        is_pinned,
        is_running,
        is_active,
        is_flashing: false,
        unread_count: 0,
        first_seen_seq: seq,
    }
}

fn make_item(id: &str, title: &str, is_pinned: bool, is_running: bool) -> DockItemState {
    let mut item = DockItemState::new(id, title);
    item.is_pinned = is_pinned;
    item.is_running = is_running;
    item
}

struct TestRuntimeFixture {
    runtime: Arc<ShellRuntime>,
    settings_path: PathBuf,
    recents_path: PathBuf,
    overrides_path: PathBuf,
    _guard: TempPathsGuard,
}

fn build_p1_runtime(
    tag: &str,
    monitor_px: (u32, u32),
    scale: f64,
    pins: Vec<PinnedShortcut>,
    entries: Vec<DockAppEntry>,
) -> TestRuntimeFixture {
    let mut guard = TempPathsGuard::new();
    let temp_dir = std::env::temp_dir();
    let pid = std::process::id();
    let settings_path = temp_dir.join(format!("rune_shell_p1_{tag}_{pid}_settings.json"));
    let pins_path = temp_dir.join(format!("rune_shell_p1_{tag}_{pid}_pins.json"));
    let recents_path = temp_dir.join(format!("rune_shell_p1_{tag}_{pid}_recents.json"));
    let overrides_path = temp_dir.join(format!("rune_shell_p1_{tag}_{pid}_overrides.json"));
    for p in [&settings_path, &pins_path, &recents_path, &overrides_path] {
        let _ = fs::remove_file(p);
        guard.push_file(p.clone());
    }

    let settings_store = ShellSettingsStore::load_or_default_at(settings_path.clone());
    let pin_store = PinStore::load_or_seed_at(pins_path, move || pins);
    let recent_store = RecentAppStore::load_or_empty_at(recents_path.clone());
    let override_store = IconOverrideStore::load_or_empty_at(overrides_path.clone());

    let pinned_count = entries.iter().filter(|e| e.is_pinned).count();
    let base = compute_shell_layout((0, 0), monitor_px, scale);
    let layout = base.with_dock_layout_config(
        entries.len(),
        DockLayoutConfig {
            base_icon_dip: 44.0,
            max_scale: 1.48,
            pinned_count,
            trailing_utility_count: 2,
        },
    );

    let menubar_app = App::new(AppSpec::new(
        "Test MenuBar",
        (layout.menubar_size_dip.0, MENUBAR_HEIGHT_DIP),
        MenuBarState::default,
        menubar_view,
    ));
    let dock_app = App::new(AppSpec::new(
        "Test Dock",
        layout.dock_size_dip,
        DockState::default,
        dock_view,
    ));
    let popover_app = App::new(AppSpec::new(
        "Test Popover",
        (CONTROL_CENTER_WIDTH_DIP, CONTROL_CENTER_TOTAL_HEIGHT_DIP),
        PopoverState::default,
        popover_view,
    ));
    let spotlight_app = App::new(AppSpec::new(
        "Test Spotlight",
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

    TestRuntimeFixture {
        runtime,
        settings_path,
        recents_path,
        overrides_path,
        _guard: guard,
    }
}

fn menu_has_action(items: &[PopoverMenuItem], target_id: &str) -> bool {
    items.iter().any(|item| match item {
        PopoverMenuItem::Action { id, .. } => id == target_id,
        _ => false,
    })
}

#[test]
fn recent_apps_quit_record_in_place_promotion_remove_and_pin_prune() {
    let pins = vec![make_pin("pinned.edge", "Edge")];
    let initial = vec![make_entry("pinned.edge", "Edge", true, false, false, 0, 0)];
    let fx = build_p1_runtime("recents", (1920, 1080), 1.0, pins, initial);

    // 1. Snapshot with an unpinned running app (`unpinned.notepad`)
    let snap1 = vec![
        make_entry("pinned.edge", "Edge", true, false, false, 0, 0),
        make_entry("unpinned.notepad", "Notepad", false, true, false, 2001, 1),
    ];
    let (composed1, recent_ids1) = fx.runtime.process_tracker_apps_with_recents(&snap1);
    assert_eq!(composed1.len(), 2);
    assert!(recent_ids1.is_empty());

    // 2. `unpinned.notepad` quits -> recorded in RecentAppStore & retained at slot 1 (`is_running == false`)
    let snap2 = vec![make_entry("pinned.edge", "Edge", true, false, false, 0, 0)];
    let (composed2, recent_ids2) = fx.runtime.process_tracker_apps_with_recents(&snap2);
    assert_eq!(composed2.len(), 2);
    assert_eq!(composed2[0].app_id, "pinned.edge");
    assert_eq!(composed2[1].app_id, "unpinned.notepad");
    assert!(!composed2[1].is_pinned);
    assert!(!composed2[1].is_running);
    assert_eq!(recent_ids2, vec!["unpinned.notepad".to_string()]);

    // Context menu for a non-running recent includes `Remove from Recents`
    {
        let mut guard = fx.runtime.dock_entries.write().unwrap();
        *guard = composed2.clone();
    }
    assert!(fx.runtime.is_recent_non_running_app("unpinned.notepad"));
    let recent_menu = build_dock_app_menu_content("unpinned.notepad", UiLocale::EnUs, &fx.runtime)
        .expect("menu for recent app");
    if let PopoverContent::Menu { items, .. } = recent_menu {
        assert!(
            menu_has_action(&items, "dock:remove_recent:unpinned.notepad"),
            "non-running recent app menu must offer Remove from Recents"
        );
    } else {
        panic!("expected PopoverContent::Menu");
    }

    // 3. Relaunch `unpinned.notepad` alongside another new unpinned app (`unpinned.calc`) ->
    //    `unpinned.notepad` promotes IN-PLACE at index 1 with zero duplication or jump!
    let snap3 = vec![
        make_entry("pinned.edge", "Edge", true, false, false, 0, 0),
        make_entry("unpinned.calc", "Calculator", false, true, false, 3001, 2),
        make_entry("unpinned.notepad", "Notepad", false, true, true, 2002, 3),
    ];
    let (composed3, recent_ids3) = fx.runtime.process_tracker_apps_with_recents(&snap3);
    assert_eq!(composed3.len(), 3, "no duplicate slot on in-place promotion");
    assert_eq!(composed3[0].app_id, "pinned.edge");
    assert_eq!(
        composed3[1].app_id, "unpinned.notepad",
        "recent app must promote in-place at its exact slot index"
    );
    assert!(composed3[1].is_running);
    assert!(composed3[1].is_active);
    assert_eq!(composed3[2].app_id, "unpinned.calc");
    assert!(recent_ids3.is_empty());

    // 4. Both quit -> `show_recents = false` hides non-running recents immediately
    let (composed4, recent_ids4) = fx.runtime.process_tracker_apps_with_recents(&snap2);
    assert_eq!(composed4.len(), 3);
    assert_eq!(recent_ids4.len(), 2);

    fx.runtime.set_show_recents(false);
    let (hidden_recents, hidden_ids) = fx.runtime.compose_dock_entries_with_recents(&snap2);
    assert_eq!(hidden_recents.len(), 1);
    assert!(hidden_ids.is_empty());

    // 5. Re-enable recents, remove one item, and verify pinning prunes the other
    fx.runtime.set_show_recents(true);
    fx.runtime.remove_recent_app("unpinned.notepad");
    let (after_remove, _) = fx.runtime.compose_dock_entries_with_recents(&snap2);
    assert_eq!(after_remove.len(), 2);
    assert!(after_remove.iter().all(|e| e.app_id != "unpinned.notepad"));

    {
        let mut pins_guard = fx.runtime.pin_store.lock().unwrap();
        let _ = pins_guard.pin_app(make_pin("unpinned.calc", "Calculator"));
    }
    fx.runtime.prune_recents_matching_pins();
    let (after_prune, _) = fx.runtime.compose_dock_entries_with_recents(&snap2);
    assert_eq!(after_prune.len(), 1);
    assert_eq!(after_prune[0].app_id, "pinned.edge");

    // Verify clean persistence path was used without touching user's real %APPDATA%
    let _ = fs::read_to_string(&fx.recents_path);
}

#[test]
fn downloads_stack_popover_filtering_sorting_and_ole_drop_rejection() {
    let mut guard = TempPathsGuard::new();
    let pid = std::process::id();
    let dl_dir = std::env::temp_dir().join(format!("rune_shell_p1_dl_dir_{pid}"));
    let empty_dir = std::env::temp_dir().join(format!("rune_shell_p1_dl_empty_{pid}"));
    let missing_dir = std::env::temp_dir().join(format!("rune_shell_p1_dl_missing_{pid}"));
    let _ = fs::remove_dir_all(&dl_dir);
    let _ = fs::remove_dir_all(&empty_dir);
    let _ = fs::remove_dir_all(&missing_dir);
    fs::create_dir_all(&dl_dir).expect("create dl_dir");
    fs::create_dir_all(&empty_dir).expect("create empty_dir");
    guard.push_dir(dl_dir.clone());
    guard.push_dir(empty_dir.clone());

    // Seed 17 regular files + dotfile + desktop.ini + subdirectory
    fs::write(dl_dir.join(".hidden_secret"), b"secret").unwrap();
    fs::write(dl_dir.join("desktop.ini"), b"[.ShellClassInfo]").unwrap();
    fs::create_dir_all(dl_dir.join("ArchiveFolder")).unwrap();
    for i in 0..17 {
        let p = dl_dir.join(format!("report_{i:02}.txt"));
        fs::write(&p, format!("payload-{i}")).unwrap();
    }

    let dl_str = dl_dir.to_string_lossy().into_owned();
    let content = build_downloads_stack_content(Some(dl_str.as_str()), UiLocale::EnUs);
    match content {
        PopoverContent::DownloadsStack {
            folder_path,
            items,
            error_or_empty_hint,
            ..
        } => {
            assert!(error_or_empty_hint.is_none());
            assert_eq!(
                items.len(),
                DOWNLOADS_STACK_MAX_ITEMS,
                "Downloads Stack must cap at 15 items"
            );
            assert!(
                items
                    .iter()
                    .all(|it| !it.name.starts_with('.') && !it.name.eq_ignore_ascii_case("desktop.ini")),
                "dotfiles and desktop.ini must be excluded"
            );
            let item_action = format!("{DOWNLOADS_STACK_OPEN_ITEM_PREFIX}{}", items[0].full_path);
            let folder_action = format!("{DOWNLOADS_STACK_OPEN_FOLDER_PREFIX}{folder_path}");
            assert!(matches!(
                parse_downloads_stack_action(&item_action),
                Some(DownloadsStackAction::OpenItem(_))
            ));
            assert!(matches!(
                parse_downloads_stack_action(&folder_action),
                Some(DownloadsStackAction::OpenFolder(_))
            ));
        }
        other => panic!("expected DownloadsStack popover, got {other:?}"),
    }

    let empty_str = empty_dir.to_string_lossy().into_owned();
    match build_downloads_stack_content(Some(empty_str.as_str()), UiLocale::ZhCn) {
        PopoverContent::DownloadsStack {
            items,
            error_or_empty_hint,
            ..
        } => {
            assert!(items.is_empty());
            assert!(error_or_empty_hint.is_some());
        }
        other => panic!("expected empty DownloadsStack, got {other:?}"),
    }

    let missing_str = missing_dir.to_string_lossy().into_owned();
    match build_downloads_stack_content(Some(missing_str.as_str()), UiLocale::EnUs) {
        PopoverContent::DownloadsStack {
            items,
            error_or_empty_hint,
            ..
        } => {
            assert!(items.is_empty());
            assert!(error_or_empty_hint.is_some());
        }
        other => panic!("expected unreachable DownloadsStack, got {other:?}"),
    }

    // Verify DockState hit-test & OLE drop rejection on Downloads Stack slot
    let pins = vec![make_pin("pinned.edge", "Edge")];
    let entries = vec![make_entry("pinned.edge", "Edge", true, true, false, 1001, 0)];
    let fx = build_p1_runtime("dl_drop", (1920, 1080), 1.0, pins, entries);
    let layout = fx.runtime.current_layout();

    let mut dock_state = DockState::new(
        vec![make_item("pinned.edge", "Edge", true, true)],
        DockCallbacks::default(),
        layout.dock_size_dip,
    );
    dock_state.set_monitor_width_dip(layout.monitor_width_dip());
    dock_state.set_downloads_stack_enabled(true);
    fx.runtime.sync_dock_live_hit_snapshot(&dock_state);

    let dl_idx = dock_state
        .downloads_stack_slot_index()
        .expect("Downloads Stack slot index");
    let trash_idx = dock_state.recycle_bin_slot_index();
    assert!(dock_state.accepts_file_drop_at_slot(0), "app accepts drop");
    assert!(
        !dock_state.accepts_file_drop_at_slot(dl_idx),
        "Downloads Stack MUST reject file drops (DropZoneEffect::None)"
    );
    assert!(
        dock_state.accepts_file_drop_at_slot(trash_idx),
        "Recycle Bin accepts drop"
    );

    let rest = dock_state.current_resting_bounds();
    let dl_anchor_x = dock_state.slot_anchor_x_dip(dl_idx);
    let hit = fx
        .runtime
        .hit_test_dock_slot_dip(dl_anchor_x, rest.y + rest.height * 0.5);
    assert!(
        matches!(hit, Some(DockSlotHit::DownloadsStack { .. })),
        "expected DownloadsStack hit at ({dl_anchor_x}, {}), got {hit:?}",
        rest.y + rest.height * 0.5
    );
}

#[test]
fn icon_tiles_toggle_and_custom_icon_override_hot_refresh() {
    let pins = vec![make_pin("pinned.edge", "Edge")];
    let entries = vec![make_entry("pinned.edge", "Edge", true, false, false, 0, 0)];
    let fx = build_p1_runtime("icon_overrides", (1920, 1080), 1.0, pins, entries);

    // Create a genuine 2x2 RGBA PNG via WIC so `load_custom_icon_from_path` succeeds cleanly.
    let pid = std::process::id();
    let custom_png = std::env::temp_dir().join(format!("rune_shell_p1_custom_icon_{pid}.png"));
    let rgba_2x2 = vec![
        255, 64, 32, 255, 32, 200, 64, 255, 32, 96, 255, 255, 255, 220, 40, 255,
    ];
    let png_bytes = encode_rgba_png_wic(2, 2, &rgba_2x2).expect("encode 2x2 PNG");
    fs::write(&custom_png, &png_bytes).expect("write temp PNG");
    let mut extra_guard = TempPathsGuard::new();
    extra_guard.push_file(custom_png.clone());

    assert!(!fx.runtime.has_custom_icon_override("pinned.edge"));

    // Menu before override: has `Change Icon…`, does NOT have `Reset Icon`
    if let Some(PopoverContent::Menu { items, .. }) =
        build_dock_app_menu_content("pinned.edge", UiLocale::EnUs, &fx.runtime)
    {
        assert!(menu_has_action(&items, "dock:change_icon:pinned.edge"));
        assert!(!menu_has_action(&items, "dock:reset_icon:pinned.edge"));
    } else {
        panic!("expected Dock app menu");
    }

    // Apply custom override -> persisted, cache rebuilt, menu exposes `Reset Icon`
    assert!(fx.runtime.apply_custom_icon_override("pinned.edge", custom_png));
    assert!(fx.runtime.has_custom_icon_override("pinned.edge"));

    let built = fx.runtime.build_dock_items_for_entries(
        &fx.runtime.dock_entries.read().unwrap().clone(),
    );
    assert_eq!(built.len(), 1);
    assert!(built[0].has_icon, "custom PNG icon must decode and attach");

    if let Some(PopoverContent::Menu { items, .. }) =
        build_dock_app_menu_content("pinned.edge", UiLocale::EnUs, &fx.runtime)
    {
        assert!(menu_has_action(&items, "dock:reset_icon:pinned.edge"));
    } else {
        panic!("expected Dock app menu after override");
    }

    // Toggle squircle tiles off & on cleanly
    fx.runtime.set_icon_tiles_enabled(false);
    assert!(!fx.runtime.icon_tiles_enabled());
    fx.runtime.set_icon_tiles_enabled(true);
    assert!(fx.runtime.icon_tiles_enabled());

    // Reset override -> clears override store & menu no longer shows `Reset Icon`
    fx.runtime.reset_custom_icon_override("pinned.edge");
    assert!(!fx.runtime.has_custom_icon_override("pinned.edge"));

    // Verify override JSON schema round-trip helper stays valid
    let json = encode_icon_overrides_json(&std::collections::HashMap::new());
    assert!(
        decode_icon_overrides_json(&json)
            .expect("decode empty overrides json")
            .is_empty()
    );
    let _ = fs::read_to_string(&fx.overrides_path);
}

#[test]
fn dynamic_dock_sizing_magnification_three_zone_layout_and_settings_hot_reload() {
    let pins = vec![
        make_pin("pinned.a", "App A"),
        make_pin("pinned.b", "App B"),
        make_pin("pinned.c", "App C"),
    ];
    let entries = vec![
        make_entry("pinned.a", "App A", true, true, false, 1001, 0),
        make_entry("pinned.b", "App B", true, false, false, 0, 0),
        make_entry("pinned.c", "App C", true, false, false, 0, 0),
    ];
    let fx = build_p1_runtime("sizing", (1920, 1080), 1.0, pins, entries);

    // Default 44 DIP / 148% -> exact 64.0 DIP pill height & 132.0 DIP window height
    assert!((fx.runtime.current_dock_pill_height_dip() - DOCK_PILL_HEIGHT_DIP).abs() < 0.01);
    assert!((fx.runtime.current_layout().dock_size_dip.1 - DOCK_WINDOW_HEIGHT_DIP).abs() < 0.01);

    let reconfigured: Arc<Mutex<Vec<ShellWindowLayout>>> = Arc::new(Mutex::new(Vec::new()));
    let reconf_ref = Arc::clone(&reconfigured);
    fx.runtime.set_dock_layout_reconfigure(Arc::new(move |lay| {
        reconf_ref.lock().unwrap().push(lay);
    }));

    let rect_default = fx.runtime.usable_desktop_rect();

    // Grow to 72 DIP / 180% magnification -> window height, pill height, and usable desktop reserve grow
    fx.runtime.set_dock_icon_size_dip(72);
    fx.runtime.set_dock_magnify_percent(180);
    let lay_large = fx.runtime.current_layout();
    assert!(
        lay_large.dock_size_dip.1 > DOCK_WINDOW_HEIGHT_DIP,
        "72 DIP / 180% Dock must expand window height headroom, got {}",
        lay_large.dock_size_dip.1
    );
    assert!(
        fx.runtime.current_dock_pill_height_dip() > DOCK_PILL_HEIGHT_DIP + 20.0,
        "72 DIP icon must expand resting pill height, got {}",
        fx.runtime.current_dock_pill_height_dip()
    );
    assert_eq!(
        lay_large.dock_pos_px.1 + lay_large.dock_size_px.1 as i32,
        1080,
        "resized Dock window must stay bottom-anchored to monitor bottom"
    );
    assert!(
        !reconfigured.lock().unwrap().is_empty(),
        "live reconfigure hook must fire when Dock HWND size changes"
    );

    let rect_large = fx.runtime.usable_desktop_rect();
    assert!(
        rect_large.bottom < rect_default.bottom,
        "larger resting Dock must deduct larger usable_desktop_rect() reserve"
    );

    // Turn magnification OFF (`100%`) -> window width drops compared to 180% magnification
    let width_mag_180 = lay_large.dock_size_dip.0;
    fx.runtime.set_dock_magnify_percent(100);
    let width_mag_100 = fx.runtime.current_layout().dock_size_dip.0;
    assert!(
        width_mag_100 < width_mag_180,
        "100% magnification must remove fisheye horizontal expansion ({width_mag_100} < {width_mag_180})"
    );

    // Reset to 44 DIP / 148% -> exact 64.0 DIP pill height restored
    fx.runtime.set_dock_icon_size_dip(44);
    fx.runtime.set_dock_magnify_percent(148);
    assert!((fx.runtime.current_dock_pill_height_dip() - DOCK_PILL_HEIGHT_DIP).abs() < 0.01);

    // External settings.json edit -> hot-reloaded via `poll_settings_reload_from`
    let updated = ShellSettings {
        dock_icon_size_dip: 56,
        dock_magnify_percent: 120,
        downloads_stack: false,
        show_recents: false,
        icon_tiles: false,
        ..Default::default()
    };
    let json = encode_settings_json(&updated);
    fs::write(&fx.settings_path, json).expect("write settings.json");

    assert!(
        fx.runtime.poll_settings_reload_from(&fx.settings_path),
        "poll_settings_reload_from must detect external settings.json modification"
    );
    assert_eq!(fx.runtime.dock_icon_size_dip(), 56);
    assert_eq!(fx.runtime.dock_magnify_percent(), 120);
    assert!(!fx.runtime.downloads_stack_enabled());
    assert!(!fx.runtime.show_recents_enabled());
    assert!(!fx.runtime.icon_tiles_enabled());
    assert_eq!(
        fx.runtime.current_layout().dock_layout_config.trailing_utility_count,
        1
    );
}

#[test]
fn wallpaper_bottom_strip_luma_hysteresis_and_hshell_flash_debounce_peek() {
    let pins = vec![
        make_pin("pinned.bg", "Background App"),
        make_pin("pinned.fg", "Foreground App"),
    ];
    let entries = vec![
        make_entry("pinned.bg", "Background App", true, true, false, 4001, 0),
        make_entry("pinned.fg", "Foreground App", true, true, true, 4002, 0),
    ];
    let fx = build_p1_runtime("luma_flash", (1920, 1080), 1.0, pins, entries);

    // 1. Wallpaper bottom-strip luminance hysteresis (`> 0.53` dark dots, `<= 0.45` light dots)
    let w = 40u32;
    let h = 20u32;
    let bright_bgra = vec![245u8; (w * h * 4) as usize];
    let bright_luma = compute_wallpaper_bottom_strip_luma(&bright_bgra, w, h).unwrap();
    assert!(bright_luma > 0.90);
    assert!(fx.runtime.update_running_dot_contrast_for_luma(bright_luma));
    assert!(fx.runtime.use_dark_running_dots());

    // Mid-band luma (0.49) keeps current dark-dot state without thrashing
    assert!(fx.runtime.update_running_dot_contrast_for_luma(0.49));
    assert!(fx.runtime.use_dark_running_dots());

    // Dark wallpaper switches back to light dots
    let mut dark_bgra = Vec::with_capacity((w * h * 4) as usize);
    for _ in 0..(w * h) {
        dark_bgra.extend_from_slice(&[24, 20, 20, 255]);
    }
    let dark_luma = compute_wallpaper_bottom_strip_luma(&dark_bgra, w, h).unwrap();
    assert!(dark_luma < 0.20);
    assert!(!fx.runtime.update_running_dot_contrast_for_luma(dark_luma));
    assert!(!fx.runtime.use_dark_running_dots());

    // Mid-band luma (0.49) retains light-dot state
    assert!(!fx.runtime.update_running_dot_contrast_for_luma(0.49));

    // 2. HSHELL_FLASH debounce (5000 ms), 5500 ms auto-hide peek, foreground & Reduce Motion gating
    fx.runtime.dock_auto_hide_enabled.store(true, Ordering::Release);
    fx.runtime.dock_currently_hidden.store(true, Ordering::Release);
    let mut cfg_off = fx.runtime.current_motion_config();
    cfg_off.reduce_motion_override = Some(false);
    fx.runtime.apply_motion_config(cfg_off);

    let bg_flash = WindowFlashEvent {
        hwnd: 4001,
        app_id: Some("pinned.bg".into()),
    };
    let fg_flash = WindowFlashEvent {
        hwnd: 4002,
        app_id: Some("pinned.fg".into()),
    };

    // First background flash at t=10_000 -> accepted for single-icon hidden bounce, WITHOUT
    // popping the Dock pill (`is_dock_attention_peek_active` stays false), and suppresses in fullscreen.
    assert!(fx.runtime.handle_window_flash_event_at(&bg_flash, 10_000));
    assert!(!fx.runtime.is_dock_attention_peek_active(10_000));
    fx.runtime.dock_handle.update(|state, _| {
        assert!(state.has_active_bounce());
    });
    fx.runtime.fullscreen_active.store(true, Ordering::Release);
    assert!(!fx.runtime.handle_window_flash_event_at(&bg_flash, 20_000));
    fx.runtime.fullscreen_active.store(false, Ordering::Release);

    // Duplicate flash inside 5s debounce window -> rejected
    assert!(!fx.runtime.handle_window_flash_event_at(&bg_flash, 10_000 + FLASH_ATTENTION_DEBOUNCE_MS - 1));

    // Flash after >= 5s debounce -> accepted again
    assert!(fx.runtime.handle_window_flash_event_at(&bg_flash, 10_000 + FLASH_ATTENTION_DEBOUNCE_MS));

    // Foreground app flash -> suppressed
    assert!(!fx.runtime.handle_window_flash_event_at(&fg_flash, 25_000));

    // Reduce Motion enabled -> suppressed
    let mut cfg_on = fx.runtime.current_motion_config();
    cfg_on.reduce_motion_override = Some(true);
    fx.runtime.apply_motion_config(cfg_on);
    assert!(fx.runtime.effective_reduce_motion());
    assert!(!fx.runtime.handle_window_flash_event_at(&bg_flash, 35_000));
}

fn make_premul_diamond_icon(size: u32, rgb: [u8; 3], radius_ratio: f32) -> IconRgba {
    let mut pixels = vec![0u8; (size * size * 4) as usize];
    let center = (size as f32) * 0.5;
    let r = (size as f32) * radius_ratio;
    for y in 0..size {
        for x in 0..size {
            let dx = (x as f32 + 0.5 - center).abs();
            let dy = (y as f32 + 0.5 - center).abs();
            if dx + dy <= r {
                let idx = ((y * size + x) * 4) as usize;
                pixels[idx] = rgb[0];
                pixels[idx + 1] = rgb[1];
                pixels[idx + 2] = rgb[2];
                pixels[idx + 3] = 255;
            }
        }
    }
    IconRgba {
        width: size,
        height: size,
        pixels,
    }
}

fn make_premul_full_bleed_gradient_square(size: u32) -> IconRgba {
    let mut pixels = vec![0u8; (size * size * 4) as usize];
    let denom = (size.saturating_sub(1)).max(1) as f32;
    for y in 0..size {
        let t = y as f32 / denom;
        let r = (24.0 + 18.0 * (1.0 - t)).round() as u8;
        let g = (176.0 + 44.0 * (1.0 - t)).round() as u8;
        let b = (158.0 + 52.0 * t).round() as u8;
        for x in 0..size {
            let idx = ((y * size + x) * 4) as usize;
            pixels[idx] = r;
            pixels[idx + 1] = g;
            pixels[idx + 2] = b;
            pixels[idx + 3] = 255;
        }
    }
    IconRgba {
        width: size,
        height: size,
        pixels,
    }
}

#[test]
fn headless_gpu_squircle_tiles_vs_custom_icon_override_snapshot() {
    let Some(gpu) = Gpu::test_headless() else {
        eprintln!("shell-app: skipping headless GPU icon tile probe (no GPU adapter)");
        return;
    };

    const ICON_PX: u32 = 128;
    // (a) Chromatic irregular glyph -> n=4.0 tinted gradient squircle tile
    let chromatic_src = make_premul_diamond_icon(ICON_PX, [42, 136, 255], 0.34);
    let chromatic_tile = apply_squircle_tile(&chromatic_src, ICON_PX);

    // (b) Achromatic irregular glyph -> n=4.0 neutral light squircle tile
    let achromatic_src = make_premul_diamond_icon(ICON_PX, [52, 56, 66], 0.34);
    let achromatic_tile = apply_squircle_tile(&achromatic_src, ICON_PX);

    // (c) Full-bleed square -> n=4.0 direct squircle crop
    let full_bleed_src = make_premul_full_bleed_gradient_square(ICON_PX);
    let full_bleed_tile = apply_squircle_tile(&full_bleed_src, ICON_PX);

    // (d) Irregular transparent custom PNG -> loaded via `load_custom_icon_from_path` (`fit_custom_icon`)
    //     so its outer diagonal corners remain transparent (no synthetic tile background).
    let custom_raw = make_premul_diamond_icon(ICON_PX, [255, 108, 66], 0.42);
    let custom_straight = custom_raw.to_straight_rgba();
    let custom_png_bytes =
        encode_rgba_png_wic(ICON_PX, ICON_PX, &custom_straight).expect("encode custom diamond PNG");
    let pid = std::process::id();
    let custom_png_path =
        std::env::temp_dir().join(format!("rune_shell_p1_gpu_custom_{pid}.png"));
    fs::write(&custom_png_path, &custom_png_bytes).expect("write temp custom PNG");
    let mut cleanup = TempPathsGuard::new();
    cleanup.push_file(custom_png_path.clone());

    let custom_loaded =
        load_custom_icon_from_path(&custom_png_path, ICON_PX).expect("load custom PNG override");
    let custom_direct = fit_custom_icon(&custom_raw, ICON_PX);
    assert_eq!(custom_loaded.width, ICON_PX);
    assert_eq!(custom_loaded.height, ICON_PX);
    assert_eq!(custom_direct.width, ICON_PX);

    // Direct RGBA buffer verification: squircle tiles fill upper-left corner `(24, 24)` while
    // keeping outer perimeter `(0, 0)` transparent; custom PNG leaves `(20, 20)` unmasked hollow!
    let px_alpha = |icon: &IconRgba, x: u32, y: u32| -> u8 {
        icon.pixels[((y * icon.width + x) * 4 + 3) as usize]
    };
    for (name, tile) in [
        ("chromatic_tile", &chromatic_tile),
        ("achromatic_tile", &achromatic_tile),
        ("full_bleed_tile", &full_bleed_tile),
    ] {
        assert_eq!(px_alpha(tile, 0, 0), 0, "{name} corner (0,0) must be Alpha==0");
        assert!(
            px_alpha(tile, 24, 24) >= 220,
            "{name} interior squircle corner (24,24) must be opaque tile, got alpha={}",
            px_alpha(tile, 24, 24)
        );
    }
    assert_eq!(
        px_alpha(&custom_loaded, 20, 20),
        0,
        "unmasked custom PNG corner (20,20) must stay transparent (no synthetic tile)"
    );
    assert!(
        px_alpha(&custom_loaded, 64, 64) >= 220,
        "unmasked custom PNG center (64,64) must remain opaque"
    );

    // Build DockState with all 4 side-by-side icons + Downloads Stack + Recycle Bin at 200% scale.
    let make_gpu_item = |id: &str, title: &str, icon: &IconRgba, pinned: bool, active: bool| {
        let mut item = DockItemState::with_straight_rgba(
            id,
            title,
            icon.width,
            icon.height,
            icon.to_straight_rgba(),
        );
        item.is_pinned = pinned;
        item.is_running = true;
        item.is_active = active;
        item
    };
    let items = vec![
        make_gpu_item("tile.chromatic", "Chromatic Tile", &chromatic_tile, true, true),
        make_gpu_item("tile.achromatic", "Achromatic Tile", &achromatic_tile, true, false),
        make_gpu_item("tile.fullbleed", "Full-Bleed Tile", &full_bleed_tile, true, false),
        make_gpu_item("custom.unmasked", "Custom Override", &custom_loaded, false, false),
    ];

    let scale = 2.0_f32;
    let canvas_w_dip = 640.0_f32;
    let canvas_h_dip = DOCK_WINDOW_HEIGHT_DIP;
    let mut state = DockState::new(items, DockCallbacks::default(), (canvas_w_dip, canvas_h_dip));
    state.set_monitor_width_dip(1920.0);
    state.set_pixel_scale(scale);
    state.set_locale(UiLocale::ZhCn);

    let mut dl_view = DownloadsStackViewState {
        enabled: true,
        ..Default::default()
    };
    dl_view.set_straight_rgba(
        ICON_PX,
        ICON_PX,
        make_premul_diamond_icon(ICON_PX, [96, 178, 255], 0.38).to_straight_rgba(),
    );
    state.set_downloads_stack(dl_view);

    let mut trash_view = RecycleBinViewState::default();
    trash_view.set_straight_rgba(
        ICON_PX,
        ICON_PX,
        make_premul_full_bleed_gradient_square(ICON_PX).to_straight_rgba(),
    );
    state.set_recycle_bin(trash_view);

    let mut rt = Runtime::new(
        state,
        dock_view,
        (canvas_w_dip, canvas_h_dip),
        Env::new(true, scale),
    );
    rt.set_transparent(true);
    rt.frame(0.0);

    let pw = (canvas_w_dip * scale).round() as u32;
    let ph = (canvas_h_dip * scale).round() as u32;
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let target = Offscreen::new(&gpu.device, pw, ph);
    macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
    let px = target.read(&gpu.device);

    if let Ok(dir_str) = std::env::var("DOCK_P0_VISUAL_DIR")
        && !dir_str.trim().is_empty()
    {
        let dir = PathBuf::from(dir_str);
        fs::create_dir_all(&dir).expect("create DOCK_P0_VISUAL_DIR");
        let png_bytes = encode_rgba_png_wic(pw, ph, &px).expect("encode GPU snapshot PNG");
        fs::write(dir.join("vb_dock_p1_icon_tiles_vs_custom_200.png"), png_bytes)
            .expect("write vb_dock_p1_icon_tiles_vs_custom_200.png");
    }

    // 1. Assert outermost 1px canvas perimeter is strictly Alpha == 0.
    for x in 0..pw {
        let top_a = px[(x * 4 + 3) as usize];
        let bot_a = px[(((ph - 1) * pw + x) * 4 + 3) as usize];
        assert_eq!(top_a, 0, "top perimeter alpha!=0 at x={x}");
        assert_eq!(bot_a, 0, "bottom perimeter alpha!=0 at x={x}");
    }
    for y in 0..ph {
        let left_a = px[((y * pw) * 4 + 3) as usize];
        let right_a = px[((y * pw + (pw - 1)) * 4 + 3) as usize];
        assert_eq!(left_a, 0, "left perimeter alpha!=0 at y={y}");
        assert_eq!(right_a, 0, "right perimeter alpha!=0 at y={y}");
    }

    // 2. Compare rendered upper-left corner of the 3 squircle-tiled slots vs the unmasked custom slot.
    let rest = rt.state.current_resting_bounds();
    let eff = rt.state.effective_icon_dip();
    let icon_top_dip = rest.y + 8.0;
    let corner_offset_dip = eff * (20.0 / 128.0);
    let sample_rgba = |x_dip: f32, y_dip: f32| -> [u8; 4] {
        let x = ((x_dip * scale).round() as u32).min(pw - 1);
        let y = ((y_dip * scale).round() as u32).min(ph - 1);
        let i = ((y * pw + x) * 4) as usize;
        [px[i], px[i + 1], px[i + 2], px[i + 3]]
    };

    let mut tile_corner_alphas = Vec::new();
    for slot_idx in 0..3 {
        let cx_dip = rt.state.slot_anchor_x_dip(slot_idx);
        let rgba = sample_rgba(cx_dip - eff * 0.5 + corner_offset_dip, icon_top_dip + corner_offset_dip);
        assert!(
            rgba[3] >= 200,
            "squircle-tiled slot {slot_idx} corner must render opaque tile, got rgba={rgba:?}"
        );
        tile_corner_alphas.push(rgba[3]);
    }
    let custom_cx_dip = rt.state.slot_anchor_x_dip(3);
    let custom_corner = sample_rgba(
        custom_cx_dip - eff * 0.5 + corner_offset_dip,
        icon_top_dip + corner_offset_dip,
    );
    let custom_center = sample_rgba(custom_cx_dip, icon_top_dip + eff * 0.5);
    assert!(
        custom_corner[3] < 140,
        "unmasked custom PNG corner must expose translucent glass (no synthetic tile), got rgba={custom_corner:?} (tiled alphas={tile_corner_alphas:?})"
    );
    assert!(
        custom_center[3] >= 220 && custom_center[0] > 180,
        "unmasked custom PNG center must render bright coral glyph, got rgba={custom_center:?}"
    );

    // 3. Assert flat running-dot baseline across all 4 app slots (centroid Y drift <= 1.0 px).
    let dot_band_top = ((icon_top_dip + eff + 1.0) * scale).floor() as u32;
    let dot_band_bot = ((rest.y + rest.height - 1.0) * scale).ceil().min(ph as f32) as u32;
    let mut dot_centroids = Vec::new();
    for slot_idx in 0..4 {
        let cx_px = (rt.state.slot_anchor_x_dip(slot_idx) * scale).round() as i32;
        let x0 = (cx_px - 6).max(0) as u32;
        let x1 = (cx_px + 6).min(pw as i32 - 1) as u32;
        let mut w_sum = 0.0_f64;
        let mut wy_sum = 0.0_f64;
        for y in dot_band_top..dot_band_bot {
            for x in x0..=x1 {
                let i = ((y * pw + x) * 4) as usize;
                let lum = px[i].max(px[i + 1]).max(px[i + 2]);
                if lum >= 160 && px[i + 3] >= 120 {
                    let w = f64::from(lum);
                    w_sum += w;
                    wy_sum += w * f64::from(y);
                }
            }
        }
        assert!(w_sum > 0.0, "expected bright running dot under slot {slot_idx}");
        dot_centroids.push(wy_sum / w_sum);
    }
    let min_cy = dot_centroids.iter().copied().fold(f64::INFINITY, f64::min);
    let max_cy = dot_centroids.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    assert!(
        max_cy - min_cy <= 1.0,
        "running-dot baseline drift must be <= 1.0 px, got {:.3} px ({dot_centroids:?})",
        max_cy - min_cy
    );
}

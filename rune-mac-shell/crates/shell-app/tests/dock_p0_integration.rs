//! Batch 1 (P0) Task 3.3 integration tests for `shell-app`:
//! - Drag-reorder atomic `PinStore::move_pin` commit & cancel rollback (zero disk mutation).
//! - Drag-out above Dock unpin (`PinStore::unpin_app`) for non-running & running apps.
//! - Tombstone-safe hit-testing & launch-bounce stopping via stable `app_id`.
//! - Auto-shrink end-to-end propagation across `DockState`, `ShellWindowLayout`, `usable_desktop_rect()`,
//!   and `PopoverAnchor::AboveDock` (`current_dock_top_y_dip()`).
//! - Drop-to-launch bounce gating (`!is_running && !reduce_motion`).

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

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use rune::{App, AppSpec};
use shell_ui::{
    CONTROL_CENTER_TOTAL_HEIGHT_DIP, CONTROL_CENTER_WIDTH_DIP, DOCK_BOTTOM_MARGIN_DIP,
    DOCK_DRAG_OUT_THRESHOLD_DIP, DOCK_PILL_HEIGHT_DIP, DOCK_WINDOW_HEIGHT_DIP, DockCallbacks,
    DockDragOutcome, DockItemState, DockLayoutConfig, DockState, MENUBAR_HEIGHT_DIP, MenuBarState,
    PopoverState, SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP, SPOTLIGHT_WIDTH_DIP, SpotlightState, UiLocale,
    compute_dock_pill_bounds_for_layout_with_metrics, dock_view, menubar_view, popover_view,
    spotlight_view,
};
use shell_win32::{
    DockAppEntry, DockSnapshot, DockWindowItem, ForegroundInfo, PinStore, PinnedShortcut,
    ShellSettingsStore,
};

use layout::compute_shell_layout;
use state::{DockSlotHit, ShellRuntime, UiIconStore, should_trigger_drop_launch_bounce};

struct TempFilesGuard(Vec<PathBuf>);

impl Drop for TempFilesGuard {
    fn drop(&mut self) {
        for p in &self.0 {
            let _ = std::fs::remove_file(p);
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

fn make_entry(id: &str, title: &str, is_pinned: bool, is_running: bool, seq: u64) -> DockAppEntry {
    DockAppEntry {
        app_id: id.to_string(),
        title: title.to_string(),
        exe_path: Some(PathBuf::from(format!("C:\\Apps\\{id}.exe"))),
        launch_path: Some(PathBuf::from(format!("C:\\Apps\\{id}.exe"))),
        hwnds: if is_running { vec![1000 + seq as isize] } else { Vec::new() },
        windows: if is_running {
            vec![DockWindowItem {
                hwnd: 1000 + seq as isize,
                title: title.to_string(),
                is_active: false,
                is_minimized: false,
            }]
        } else {
            Vec::new()
        },
        is_pinned,
        is_running,
        is_active: false,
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

fn build_runtime_with_pins(
    tag: &str,
    monitor_px: (u32, u32),
    scale: f64,
    pins: Vec<PinnedShortcut>,
    entries: Vec<DockAppEntry>,
) -> (Arc<ShellRuntime>, PathBuf, TempFilesGuard) {
    let base = compute_shell_layout((0, 0), monitor_px, scale);
    let pinned_count = entries.iter().filter(|e| e.is_pinned).count();
    let layout = base.with_dock_layout_config(
        entries.len(),
        DockLayoutConfig {
            pinned_count,
            trailing_utility_count: 1,
            ..DockLayoutConfig::default()
        },
    );
    let temp_dir = std::env::temp_dir();
    let pid = std::process::id();
    let settings_path = temp_dir.join(format!("rune_shell_p0_{tag}_{pid}_settings.json"));
    let pins_path = temp_dir.join(format!("rune_shell_p0_{tag}_{pid}_pins.json"));
    let _ = std::fs::remove_file(&settings_path);
    let _ = std::fs::remove_file(&pins_path);

    let settings_store = ShellSettingsStore::load_or_default_at(settings_path.clone());
    let pin_store = PinStore::load_or_seed_at(pins_path.clone(), move || pins);

    let menubar_app = App::new(AppSpec::new(
        "Test MenuBar",
        (layout.menubar_size_dip.0, MENUBAR_HEIGHT_DIP),
        MenuBarState::default,
        menubar_view,
    ));
    let dock_app = App::new(AppSpec::new(
        "Test Dock",
        (layout.dock_size_dip.0, DOCK_WINDOW_HEIGHT_DIP),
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

    (
        runtime,
        pins_path.clone(),
        TempFilesGuard(vec![settings_path, pins_path]),
    )
}

#[test]
fn dock_drag_reorder_unpin_and_cancel_callbacks_persist_atomically() {
    let pins = vec![
        make_pin("pin-a", "Alpha"),
        make_pin("pin-b", "Beta"),
        make_pin("pin-c", "Gamma"),
    ];
    let entries = vec![
        make_entry("pin-a", "Alpha", true, true, 0),
        make_entry("pin-b", "Beta", true, false, 0),
        make_entry("pin-c", "Gamma", true, false, 0),
        make_entry("run-d", "Delta", false, true, 1),
    ];
    let (runtime, pins_path, _cleanup) =
        build_runtime_with_pins("drag_ops", (1920, 1080), 1.0, pins, entries);

    let capture_events: Arc<Mutex<Vec<bool>>> = Arc::new(Mutex::new(Vec::new()));
    let rt_reorder = Arc::clone(&runtime);
    let rt_unpin = Arc::clone(&runtime);
    let rt_cap = Arc::clone(&runtime);
    let cap_log = Arc::clone(&capture_events);

    let callbacks = DockCallbacks {
        on_reorder_pin: Some(Arc::new(move |from_idx, to_idx, app_id| {
            rt_reorder.reorder_pinned_dock_app(from_idx, to_idx, app_id);
        })),
        on_unpin_drag_out: Some(Arc::new(move |app_id| {
            rt_unpin.unpin_dock_app_from_drag(app_id);
        })),
        on_drag_capture_changed: Some(Arc::new(move |active| {
            rt_cap.set_dock_drag_active(active);
            cap_log.lock().unwrap().push(active);
        })),
        ..Default::default()
    };

    let layout = runtime.current_layout();
    let mut dock_state = DockState::new(
        vec![
            make_item("pin-a", "Alpha", true, true),
            make_item("pin-b", "Beta", true, false),
            make_item("pin-c", "Gamma", true, false),
            make_item("run-d", "Delta", false, true),
        ],
        callbacks,
        layout.dock_size_dip,
    );
    dock_state.set_monitor_width_dip(layout.monitor_width_dip());

    let rest = dock_state.current_resting_bounds();
    let mid_y = rest.y + rest.height * 0.5;
    let ax = dock_state.slot_anchor_x_dip(0);
    let bx = dock_state.slot_anchor_x_dip(1);

    // 1. Drag `pin-a` horizontally past `pin-b`'s midpoint and release -> atomic PinStore::move_pin(0, 1).
    assert!(dock_state.on_pointer_down_drag(ax, mid_y));
    assert!(dock_state.on_pointer_move_drag(bx + 12.0, mid_y));
    assert!(runtime.is_dock_drag_active());
    let outcome = dock_state.on_pointer_up_drag();
    assert_eq!(
        outcome,
        DockDragOutcome::Reordered {
            app_id: "pin-a".to_string(),
            from_index: 0,
            to_index: 1,
        }
    );
    assert!(!runtime.is_dock_drag_active());
    assert!(dock_state.take_suppressed_click(), "click after active drag must be suppressed once");
    assert!(!dock_state.take_suppressed_click());
    assert_eq!(*capture_events.lock().unwrap(), vec![true, false]);

    let reloaded = PinStore::load_or_seed_at(pins_path.clone(), Vec::new);
    let persisted_ids: Vec<&str> = reloaded.pins().iter().map(|p| p.app_id.as_str()).collect();
    assert_eq!(persisted_ids, vec!["pin-b", "pin-a", "pin-c"]);
    let runtime_ids: Vec<String> = runtime
        .dock_entries
        .read()
        .unwrap()
        .iter()
        .map(|e| e.app_id.clone())
        .collect();
    assert_eq!(runtime_ids, vec!["pin-b", "pin-a", "pin-c", "run-d"]);

    // 2. Start dragging `pin-b` past `pin-a`, then cancel (Escape / WM_CAPTURECHANGED / fullscreen hide)
    //    -> restores visual order AND performs zero disk writes.
    let bx_now = dock_state.slot_anchor_x_dip(0);
    let ax_now = dock_state.slot_anchor_x_dip(1);
    assert!(dock_state.on_pointer_down_drag(bx_now, mid_y));
    assert!(dock_state.on_pointer_move_drag(ax_now + 12.0, mid_y));
    assert!(runtime.is_dock_drag_active());
    dock_state.cancel_drag();
    assert!(!runtime.is_dock_drag_active());
    let live_ids_after_cancel: Vec<&str> = dock_state
        .live_items()
        .into_iter()
        .map(|it| it.app_id.as_str())
        .collect();
    assert_eq!(live_ids_after_cancel, vec!["pin-b", "pin-a", "pin-c", "run-d"]);
    let reloaded_after_cancel = PinStore::load_or_seed_at(pins_path.clone(), Vec::new);
    let persisted_after_cancel: Vec<&str> = reloaded_after_cancel
        .pins()
        .iter()
        .map(|p| p.app_id.as_str())
        .collect();
    assert_eq!(persisted_after_cancel, vec!["pin-b", "pin-a", "pin-c"]);

    // 3. Drag non-running `pin-c` > 60 DIP above pill top -> unpins atomically and removes from dock_entries.
    let cx_now = dock_state.slot_anchor_x_dip(2);
    let above_unpin_y = rest.y - DOCK_DRAG_OUT_THRESHOLD_DIP - 12.0;
    assert!(dock_state.on_pointer_down_drag(cx_now, mid_y));
    assert!(dock_state.on_pointer_move_drag(cx_now, above_unpin_y));
    assert!(dock_state.is_drag_pending_unpin());
    let unpin_non_running = dock_state.on_pointer_up_drag();
    assert_eq!(
        unpin_non_running,
        DockDragOutcome::Unpinned {
            app_id: "pin-c".to_string(),
            origin_index: 2,
        }
    );
    let reloaded_after_unpin1 = PinStore::load_or_seed_at(pins_path.clone(), Vec::new);
    assert_eq!(
        reloaded_after_unpin1
            .pins()
            .iter()
            .map(|p| p.app_id.as_str())
            .collect::<Vec<_>>(),
        vec!["pin-b", "pin-a"]
    );
    assert!(runtime.find_dock_entry_by_app_id("pin-c").is_none());

    // 4. Drag running `pin-a` > 60 DIP above pill top -> unpins from PinStore while transitioning
    //    into the unpinned running zone in `dock_entries`.
    dock_state.set_reduce_motion(true);
    dock_state.set_items(vec![
        make_item("pin-b", "Beta", true, false),
        make_item("pin-a", "Alpha", true, true),
        make_item("run-d", "Delta", false, true),
    ]);
    let ax_run = dock_state.slot_anchor_x_dip(1);
    assert!(dock_state.on_pointer_down_drag(ax_run, mid_y));
    assert!(dock_state.on_pointer_move_drag(ax_run, above_unpin_y));
    assert!(dock_state.is_drag_pending_unpin());
    let unpin_running = dock_state.on_pointer_up_drag();
    assert_eq!(
        unpin_running,
        DockDragOutcome::Unpinned {
            app_id: "pin-a".to_string(),
            origin_index: 1,
        }
    );
    let reloaded_after_unpin2 = PinStore::load_or_seed_at(pins_path, Vec::new);
    assert_eq!(
        reloaded_after_unpin2
            .pins()
            .iter()
            .map(|p| p.app_id.as_str())
            .collect::<Vec<_>>(),
        vec!["pin-b"]
    );
    let unpinned_entry = runtime
        .find_dock_entry_by_app_id("pin-a")
        .expect("running app must remain on Dock as unpinned entry");
    assert!(!unpinned_entry.is_pinned);
    assert!(unpinned_entry.is_running);
}

#[test]
fn leaving_tombstone_never_shifts_hit_test_or_bounce_reconciliation() {
    let entries = vec![
        make_entry("app-b", "Bravo", true, false, 0),
        make_entry("app-c", "Charlie", true, false, 0),
    ];
    let (runtime, _pins_path, _cleanup) = build_runtime_with_pins(
        "tombstone_routing",
        (1920, 1080),
        1.0,
        vec![make_pin("app-b", "Bravo"), make_pin("app-c", "Charlie")],
        entries,
    );
    let layout = runtime.current_layout();
    let mut dock_state = DockState::new(
        vec![
            make_item("app-a", "Alpha", false, true),
            make_item("app-b", "Bravo", true, false),
            make_item("app-c", "Charlie", true, false),
        ],
        DockCallbacks::default(),
        layout.dock_size_dip,
    );
    dock_state.set_monitor_width_dip(layout.monitor_width_dip());
    dock_state.set_reduce_motion(false);

    // Removing `app-a` keeps it in place as a `leaving == true` tombstone at visual index 0,
    // while live apps `app-b` and `app-c` sit at visual indices 1 and 2.
    dock_state.set_items(vec![
        make_item("app-b", "Bravo", true, false),
        make_item("app-c", "Charlie", true, false),
    ]);
    assert!(dock_state.is_slot_leaving(0));
    assert_eq!(dock_state.find_live_app_index("app-b"), Some(1));
    assert_eq!(dock_state.find_live_app_index("app-c"), Some(2));

    runtime.sync_dock_live_hit_snapshot(&dock_state);
    let rest = dock_state.current_resting_bounds();
    let mid_y = rest.y + rest.height * 0.5;

    let bx = dock_state.slot_anchor_x_dip(1);
    let cx = dock_state.slot_anchor_x_dip(2);
    let tx = dock_state.slot_anchor_x_dip(dock_state.recycle_bin_slot_index());

    assert_eq!(dock_state.hit_test_app_id_dip(bx, mid_y), Some("app-b"));
    assert_eq!(dock_state.hit_test_app_id_dip(cx, mid_y), Some("app-c"));
    match runtime.hit_test_dock_slot_dip(bx, mid_y) {
        Some(DockSlotHit::App { index, entry, .. }) => {
            assert_eq!(index, 1);
            assert_eq!(entry.app_id, "app-b");
        }
        other => panic!("expected live app-b hit, got {other:?}"),
    }
    match runtime.hit_test_dock_slot_dip(cx, mid_y) {
        Some(DockSlotHit::App { index, entry, .. }) => {
            assert_eq!(index, 2);
            assert_eq!(entry.app_id, "app-c");
        }
        other => panic!("expected live app-c hit, got {other:?}"),
    }
    assert!(matches!(
        runtime.hit_test_dock_slot_dip(tx, mid_y),
        Some(DockSlotHit::RecycleBin { .. })
    ));

    // Tombstone-safe launch-bounce stop resolves `app-c` by stable `app_id` -> visual index 2.
    runtime.mark_app_launch_bouncing("app-c", true);
    let snap = DockSnapshot {
        apps: vec![
            make_entry("app-b", "Bravo", true, false, 0),
            make_entry("app-c", "Charlie", true, true, 0),
        ],
        foreground: ForegroundInfo::default(),
        revision: 2,
    };
    let stop_ids = runtime.reconcile_dock_snapshot_app_ids(&snap);
    assert_eq!(stop_ids, vec!["app-c".to_string()]);
    assert_eq!(dock_state.find_live_app_index(&stop_ids[0]), Some(2));
}

#[test]
fn auto_shrink_propagates_across_dock_state_layout_usable_rect_and_above_dock() {
    let entries: Vec<DockAppEntry> = (0..32)
        .map(|i| make_entry(&format!("app-{i}"), &format!("App {i}"), i < 8, i >= 8, i as u64))
        .collect();
    let (runtime, _pins_path, _cleanup) =
        build_runtime_with_pins("autoshrink_e2e", (1920, 1080), 1.5, Vec::new(), entries.clone());

    let layout = runtime.current_layout();
    let items: Vec<DockItemState> = entries
        .iter()
        .map(|e| make_item(&e.app_id, &e.title, e.is_pinned, e.is_running))
        .collect();
    let mut dock_state = DockState::new(items, DockCallbacks::default(), layout.dock_size_dip);
    dock_state.set_monitor_width_dip(layout.monitor_width_dip());
    runtime.sync_dock_live_hit_snapshot(&dock_state);

    let metrics = layout.dock_scale_metrics();
    assert!(metrics.is_shrunk);
    assert!((dock_state.effective_icon_dip() - metrics.effective_icon_dip).abs() < 1e-3);
    assert!((dock_state.current_pill_height_dip() - layout.current_dock_pill_height_dip()).abs() < 1e-3);
    assert!((runtime.current_dock_pill_height_dip() - dock_state.current_pill_height_dip()).abs() < 1e-3);

    // DockState resting pill matches `compute_dock_pill_bounds_for_layout_with_metrics` within <= 1px.
    let state_rest = dock_state.current_resting_bounds();
    let layout_rest = compute_dock_pill_bounds_for_layout_with_metrics(
        layout.dock_size_dip.0,
        layout.dock_size_dip.1,
        entries.len(),
        &layout.dock_layout_config,
        &metrics,
    );
    assert!((state_rest.x - layout_rest.x).abs() <= 1.0);
    assert!((state_rest.y - layout_rest.y).abs() <= 1.0);
    assert!((state_rest.width - layout_rest.width).abs() <= 1.0);
    assert!((state_rest.height - layout_rest.height).abs() <= 1.0);
    assert!((state_rest.radius - layout_rest.radius).abs() <= 1.0);

    // `PopoverAnchor::AboveDock` top Y & `usable_desktop_rect()` reflect shrunk pill height.
    let expected_top_y =
        (layout.monitor_height_dip() - dock_state.current_pill_height_dip() - DOCK_BOTTOM_MARGIN_DIP)
            .max(0.0);
    assert!((runtime.current_dock_top_y_dip() - expected_top_y).abs() <= 1e-3);
    let usable_visible = runtime.usable_desktop_rect();
    assert_eq!(usable_visible.top, layout.menubar_height_px());
    assert_eq!(
        usable_visible.bottom,
        1080 - layout.dock_resting_bar_height_px()
    );
    runtime.dock_auto_hide_enabled.store(true, Ordering::Release);
    assert_eq!(runtime.usable_desktop_rect().bottom, 1080);

    // Restoring to 6 apps returns to exact `44.0 DIP` icons and `64.0 DIP` pill height.
    let restored_layout = layout.with_dock_app_count(6);
    runtime.update_layout(restored_layout);
    assert_eq!(restored_layout.dock_scale_metrics().effective_icon_dip, 44.0);
    assert_eq!(runtime.current_dock_pill_height_dip(), DOCK_PILL_HEIGHT_DIP);
}

#[test]
fn drop_to_launch_bounce_gating_respects_running_and_reduce_motion() {
    assert!(should_trigger_drop_launch_bounce(false, false));
    assert!(!should_trigger_drop_launch_bounce(true, false));
    assert!(!should_trigger_drop_launch_bounce(false, true));
    assert!(!should_trigger_drop_launch_bounce(true, true));

    let mut dock_state = DockState::new(
        vec![
            make_item("cold-app", "Cold App", true, false),
            make_item("warm-app", "Warm App", true, true),
        ],
        DockCallbacks::default(),
        (800.0, DOCK_WINDOW_HEIGHT_DIP),
    );
    dock_state.set_monitor_width_dip(1920.0);
    dock_state.set_reduce_motion(false);

    // Dropping onto already-running app must not trigger cold-launch bounce.
    if should_trigger_drop_launch_bounce(true, false) {
        dock_state.trigger_launch_bounce(1);
    }
    assert!(!dock_state.has_active_bounce());

    // Dropping onto non-running app with Reduce Motion off triggers launch bounce immediately.
    if should_trigger_drop_launch_bounce(false, false)
        && let Some(idx) = dock_state.find_live_app_index("cold-app")
    {
        dock_state.trigger_launch_bounce(idx);
    }
    assert!(dock_state.has_active_bounce());
    dock_state.stop_bounce(0);
    assert!(!dock_state.has_active_bounce());

    // Dropping onto non-running app with Reduce Motion enabled suppresses bounce completely.
    dock_state.set_reduce_motion(true);
    if should_trigger_drop_launch_bounce(false, true)
        && let Some(idx) = dock_state.find_live_app_index("cold-app")
    {
        dock_state.trigger_launch_bounce(idx);
    }
    assert!(!dock_state.has_active_bounce());
}

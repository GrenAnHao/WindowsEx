use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use shell_ui::{POPOVER_SHADOW_MARGIN_DIP, SPOTLIGHT_TOP_RATIO, SPOTLIGHT_WIDTH_DIP, UiLocale};
use shell_win32::{
    AppCategory, CMD_TASK_MANAGER, DisplayDescriptor, MonitorMetrics, MonitorTopology,
    SpotlightEntry, SpotlightItemKind,
};

use crate::state::ShellRuntime;

use super::*;
const HMON_RIGHT_PRIMARY: isize = 0x1001;
const HMON_LEFT_SECONDARY: isize = 0x2002;
const HMON_BOTTOM_SECONDARY: isize = 0x3003;

fn three_monitor_topology() -> (
    MonitorTopology,
    DisplayDescriptor,
    DisplayDescriptor,
    DisplayDescriptor,
) {
    let right_primary =
        DisplayDescriptor::from_raw(HMON_RIGHT_PRIMARY, 0, 0, 2560, 1440, 144, true);
    let left_secondary =
        DisplayDescriptor::from_raw(HMON_LEFT_SECONDARY, -1920, 0, 0, 1080, 96, false);
    let bottom_secondary =
        DisplayDescriptor::from_raw(HMON_BOTTOM_SECONDARY, 0, 1440, 1920, 2520, 96, false);
    let topo = MonitorTopology::from_descriptors(vec![
        left_secondary,
        bottom_secondary,
        right_primary,
    ]);
    (topo, right_primary, left_secondary, bottom_secondary)
}

#[test]
fn spotlight_resolves_target_monitor_and_centers_across_three_monitors_mixed_dpi() {
    let (topo, primary, left, bottom) = three_monitor_topology();
    let card_h_dip = exact_spotlight_height_dip(false, 4);
    let card_size = (SPOTLIGHT_WIDTH_DIP, card_h_dip);

    // 1. Cursor at (-800, 500) on Left Secondary [-1920, 0, 0, 1080] @ 100% DPI.
    let hit_left = resolve_spotlight_target_monitor(None, Some((-800, 500)), &topo)
        .expect("left secondary hit");
    assert_eq!(hit_left.hmonitor, left.hmonitor);
    let pl_left =
        compute_spotlight_placement_for_monitor(card_size, POPOVER_SHADOW_MARGIN_DIP, hit_left);
    assert!((pl_left.dpi_scale - 1.0).abs() < 1e-4);
    assert_eq!(pl_left.dpi, 96);
    let expected_left_win_w =
        (SPOTLIGHT_WIDTH_DIP * 1.0).round() as i32 + 2 * (POPOVER_SHADOW_MARGIN_DIP * 1.0).ceil() as i32;
    assert_eq!(pl_left.outer_rect_px.width(), expected_left_win_w);
    assert_eq!(
        pl_left.outer_rect_px.left,
        -1920 + (1920 - expected_left_win_w) / 2
    );
    assert_eq!(
        pl_left.outer_rect_px.top,
        ((1080.0 * SPOTLIGHT_TOP_RATIO).round() as i32) - pl_left.shadow_margin_px
    );
    assert!(pl_left.outer_rect_px.left >= -1920 && pl_left.outer_rect_px.right <= 0);
    assert_eq!(pl_left.inner_card_client_rect_px.left, pl_left.shadow_margin_px);
    assert_eq!(pl_left.inner_card_client_rect_px.top, pl_left.shadow_margin_px);

    // 2. Cursor at (600, 1800) on Bottom Secondary [0, 1440, 1920, 2520] @ 100% DPI.
    let hit_bottom = resolve_spotlight_target_monitor(None, Some((600, 1800)), &topo)
        .expect("bottom secondary hit");
    assert_eq!(hit_bottom.hmonitor, bottom.hmonitor);
    let pl_bottom = compute_spotlight_placement_for_monitor(
        card_size,
        POPOVER_SHADOW_MARGIN_DIP,
        hit_bottom,
    );
    assert!((pl_bottom.dpi_scale - 1.0).abs() < 1e-4);
    assert_eq!(
        pl_bottom.outer_rect_px.left,
        (1920 - expected_left_win_w) / 2
    );
    assert_eq!(
        pl_bottom.outer_rect_px.top,
        1440 + ((1080.0 * SPOTLIGHT_TOP_RATIO).round() as i32) - pl_bottom.shadow_margin_px
    );
    assert!(pl_bottom.outer_rect_px.top >= 1440 && pl_bottom.outer_rect_px.bottom <= 2520);
    assert_eq!(
        pl_bottom.inner_card_client_rect_px.top,
        pl_bottom.shadow_margin_px
    );

    // 3. Cursor at (1200, 700) on Right Primary [0, 0, 2560, 1440] @ 150% DPI.
    let hit_primary = resolve_spotlight_target_monitor(None, Some((1200, 700)), &topo)
        .expect("primary hit");
    assert_eq!(hit_primary.hmonitor, primary.hmonitor);
    let pl_primary = compute_spotlight_placement_for_monitor(
        card_size,
        POPOVER_SHADOW_MARGIN_DIP,
        hit_primary,
    );
    assert!((pl_primary.dpi_scale - 1.5).abs() < 1e-4);
    assert_eq!(pl_primary.dpi, 144);
    let expected_pri_win_w =
        (SPOTLIGHT_WIDTH_DIP * 1.5).round() as i32 + 2 * (POPOVER_SHADOW_MARGIN_DIP * 1.5).ceil() as i32;
    assert_eq!(pl_primary.outer_rect_px.width(), expected_pri_win_w);
    assert_eq!(
        pl_primary.outer_rect_px.left,
        (2560 - expected_pri_win_w) / 2
    );
    assert_eq!(
        pl_primary.outer_rect_px.top,
        ((1440.0 * SPOTLIGHT_TOP_RATIO).round() as i32) - pl_primary.shadow_margin_px
    );
}

#[test]
fn spotlight_trigger_fsm_relocates_across_monitors_and_closes_only_on_same_monitor() {
    let (topo, primary, left, bottom) = three_monitor_topology();

    // Explicit MenuBar HMONITOR always overrides cursor position.
    let explicit_hit = resolve_spotlight_target_monitor(
        Some(bottom.hmonitor),
        Some((-800, 500)),
        &topo,
    )
    .expect("explicit menubar monitor");
    assert_eq!(explicit_hit.hmonitor, bottom.hmonitor);

    // Fallback to foreground monitor ONLY when cursor_pos is unavailable.
    let fg_hit = resolve_spotlight_target_monitor_with_fallback(
        None,
        None,
        Some(left.hmonitor),
        &topo,
    )
    .expect("foreground fallback");
    assert_eq!(fg_hit.hmonitor, left.hmonitor);

    // Open on primary -> trigger on left -> RelocateTo(left) -> trigger on left -> Close.
    assert_eq!(
        decide_spotlight_trigger_action(false, None, primary.hmonitor),
        SpotlightTriggerAction::OpenOn(primary.hmonitor)
    );
    assert_eq!(
        decide_spotlight_trigger_action(true, Some(primary.hmonitor), left.hmonitor),
        SpotlightTriggerAction::RelocateTo(left.hmonitor)
    );
    assert_eq!(
        decide_spotlight_trigger_action(true, Some(left.hmonitor), left.hmonitor),
        SpotlightTriggerAction::Close
    );
}

#[test]
fn spotlight_zero_miss_query_increments_query_gen_and_resolves_fallback_entries() {
    use shell_ui::{DockState, MenuBarState, PopoverState, SpotlightState};
    use shell_win32::{PinStore, ShellSettingsStore, SpotlightIndexer};

    let pid = std::process::id();
    let base = std::env::temp_dir().join(format!("rune_sp_test_{pid}"));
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

    let preloaded = SpotlightEntry {
        id: "app:c:\\apps\\demo.exe".into(),
        title: "DemoApp".into(),
        subtitle: "Application".into(),
        kind: SpotlightItemKind::Application,
        category: AppCategory::Utilities,
        launch_path: Some(PathBuf::from(r"C:\Apps\demo.exe")),
        hwnd: None,
        command_id: None,
        icon_path: None,
        aumid: None,
    };
    let indexer = SpotlightIndexer::with_preloaded_apps(vec![preloaded.clone()]);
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

    let sp = Arc::new(Mutex::new(SpotlightController::new(true)));
    let gen_before = sp.lock().unwrap().query_gen.load(Ordering::Acquire);
    let (items, calc) = SpotlightController::handle_query_change_sync_arc(&sp, "1+2", &runtime);
    let gen_after_1 = sp.lock().unwrap().query_gen.load(Ordering::Acquire);
    assert_eq!(calc.as_deref(), Some("3"));
    assert!(items.is_empty());
    assert!(
        gen_after_1 > gen_before,
        "even a 0-miss calculator query must increment query_gen"
    );

    let (items_demo, _) =
        SpotlightController::handle_query_change_sync_arc(&sp, "demo", &runtime);
    let gen_after_2 = sp.lock().unwrap().query_gen.load(Ordering::Acquire);
    assert!(gen_after_2 > gen_after_1);
    assert_eq!(items_demo.len(), 1);
    assert_eq!(items_demo[0].id, preloaded.id);

    // Even after clearing current_entries (e.g. stale state), resolve_entry_by_id recovers
    // indexed apps, built-in commands, and `uwp:<AUMID>` entries.
    let mut ctrl = sp.lock().unwrap();
    ctrl.current_entries.clear();
    assert_eq!(
        ctrl.resolve_entry_by_id(&preloaded.id, &runtime)
            .map(|e| e.id),
        Some(preloaded.id)
    );
    assert_eq!(
        ctrl.resolve_entry_by_id("cmd:task_manager", &runtime)
            .and_then(|e| e.command_id),
        Some(CMD_TASK_MANAGER.to_string())
    );
    let uwp_entry = ctrl
        .resolve_entry_by_id("uwp:Microsoft.WindowsStore_8wekyb3d8bbwe!App", &runtime)
        .expect("synthesized uwp entry");
    assert_eq!(
        uwp_entry.aumid.as_deref(),
        Some("Microsoft.WindowsStore_8wekyb3d8bbwe!App")
    );
    assert_eq!(
        uwp_entry.launch_path.as_deref(),
        Some(std::path::Path::new(
            r"shell:AppsFolder\Microsoft.WindowsStore_8wekyb3d8bbwe!App"
        ))
    );

    let _ = std::fs::remove_file(pin_path);
    let _ = std::fs::remove_file(settings_path);
}

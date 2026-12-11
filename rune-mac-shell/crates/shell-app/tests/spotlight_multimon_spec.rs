//! Module 5.3 Multi-Monitor Spotlight Specification Tests.
//!
//! Verifies realistic three-monitor mixed-DPI topology:
//! - Right Primary: `[0, 0, 2560, 1440]` @ 150% DPI (`144 DPI`, `scale = 1.5`)
//! - Left Secondary: `[-1920, 0, 0, 1080]` @ 100% DPI (`96 DPI`, `scale = 1.0`)
//! - Bottom Secondary: `[0, 1440, 1920, 2520]` @ 100% DPI (`96 DPI`, `scale = 1.0`)
//!
//! Covers:
//! 1. Path A (explicit MenuBar `HMONITOR`) priority over cursor position.
//! 2. Path B (live cursor coordinates including negative X left secondary & positive Y bottom
//!    secondary, nearest-monitor fallback, and foreground-window fallback strictly when cursor
//!    lookup fails).
//! 3. Signed `i32` centering (`x = left + (w - win_w)/2`), 20% golden visual top line minus
//!    shadow margin (`y = top + (h * 0.20) - shadow_top_px`), mixed-DPI scaling, local `(0, 0)`
//!    interactive client rect, and safe clamping on compact negative-origin monitors.
//! 4. Cross-monitor re-trigger FSM (`OpenOn` -> `RelocateTo` without closing -> `Close` only on
//!    same-monitor repeat trigger) both as pure transitions and end-to-end through
//!    [`spotlight::SpotlightController`].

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
use std::sync::{Arc, Mutex};

use rune::{App, AppSpec};
use shell_compositor::RectPx;
use shell_ui::{
    CONTROL_CENTER_TOTAL_HEIGHT_DIP, CONTROL_CENTER_WIDTH_DIP, DOCK_WINDOW_HEIGHT_DIP, DockState,
    MENUBAR_HEIGHT_DIP, MenuBarState, POPOVER_SHADOW_MARGIN_DIP, PopoverState,
    SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP, SPOTLIGHT_TOP_RATIO, SPOTLIGHT_WIDTH_DIP, SpotlightState,
    UiLocale, dock_view, menubar_view, popover_view, spotlight_view,
};
use shell_win32::{
    DisplayDescriptor, DockAppEntry, MonitorTopology, PinStore, ShellSettingsStore,
};

use layout::compute_shell_layout;
use popovers::PopoverController;
use spotlight::{
    SpotlightController, SpotlightTriggerAction, compute_spotlight_placement_for_monitor,
    decide_spotlight_trigger_action, exact_spotlight_height_dip,
    resolve_spotlight_target_monitor, resolve_spotlight_target_monitor_with_fallback,
};
use state::{ShellRuntime, UiIconStore};

const HMON_RIGHT_PRIMARY: isize = 0x1001;
const HMON_LEFT_SECONDARY: isize = 0x2002;
const HMON_BOTTOM_SECONDARY: isize = 0x3003;

fn build_three_monitor_topology() -> (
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
    let topology = MonitorTopology::from_descriptors(vec![
        left_secondary,
        bottom_secondary,
        right_primary,
    ]);
    (topology, right_primary, left_secondary, bottom_secondary)
}

struct TempFilesGuard(Vec<PathBuf>);

impl Drop for TempFilesGuard {
    fn drop(&mut self) {
        for p in &self.0 {
            let _ = std::fs::remove_file(p);
        }
    }
}

struct SpotlightTestHarness {
    runtime: Arc<ShellRuntime>,
    popovers: Arc<Mutex<PopoverController>>,
    spotlight: Arc<Mutex<SpotlightController>>,
    _cleanup: TempFilesGuard,
}

fn build_spotlight_harness(tag: &str) -> SpotlightTestHarness {
    let (_, primary, left, bottom) = build_three_monitor_topology();
    let layout = compute_shell_layout((0, 0), (2560, 1440), 1.5);
    let temp_dir = std::env::temp_dir();
    let pid = std::process::id();
    let settings_path = temp_dir.join(format!("rune_spotlight_mm_{tag}_{pid}_settings.json"));
    let pins_path = temp_dir.join(format!("rune_spotlight_mm_{tag}_{pid}_pins.json"));
    let _ = std::fs::remove_file(&settings_path);
    let _ = std::fs::remove_file(&pins_path);

    let settings_store = ShellSettingsStore::load_or_default_at(settings_path.clone());
    let pin_store = PinStore::load_or_seed_at(pins_path.clone(), Vec::new);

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
        Vec::<DockAppEntry>::new(),
        pin_store,
        settings_store,
        UiLocale::ZhCn,
        false,
        None,
    ));
    runtime.refresh_monitor_topology(vec![left, bottom, primary]);

    let popovers = Arc::new(Mutex::new(PopoverController::new("Alt+Space".into(), false)));
    // Use `release_on_close = true` so lazy-open state & POPOVER_SHADOW_MARGIN_DIP mirror live mode.
    let spotlight = Arc::new(Mutex::new(SpotlightController::new(true)));

    SpotlightTestHarness {
        runtime,
        popovers,
        spotlight,
        _cleanup: TempFilesGuard(vec![settings_path, pins_path]),
    }
}

#[test]
fn cursor_on_left_bottom_and_primary_centers_spotlight_with_exact_mixed_dpi_geometry() {
    let (topo, primary, left, bottom) = build_three_monitor_topology();
    let card_h_dip = exact_spotlight_height_dip(false, 0);
    let card_size = (SPOTLIGHT_WIDTH_DIP, card_h_dip);

    // 1. Cursor at (-800, 500) -> Left Secondary [-1920, 0, 0, 1080] @ 100% DPI.
    let hit_left = resolve_spotlight_target_monitor(None, Some((-800, 500)), &topo)
        .expect("cursor (-800, 500) must resolve left secondary monitor");
    assert_eq!(hit_left.hmonitor, left.hmonitor);
    let pl_left =
        compute_spotlight_placement_for_monitor(card_size, POPOVER_SHADOW_MARGIN_DIP, hit_left);
    assert_eq!(pl_left.dpi, 96);
    assert!((pl_left.dpi_scale - 1.0).abs() < 1e-4);
    assert_eq!(pl_left.shadow_margin_px, 36);
    assert_eq!(pl_left.card_rect_px.width(), 680);
    assert_eq!(pl_left.outer_rect_px.width(), 680 + 72);
    assert_eq!(pl_left.outer_rect_px.left, -1920 + (1920 - 752) / 2);
    assert_eq!(
        (pl_left.outer_rect_px.left + pl_left.outer_rect_px.right) / 2,
        -960
    );
    let expected_left_golden_y = (1080.0 * SPOTLIGHT_TOP_RATIO).round() as i32;
    assert_eq!(pl_left.card_rect_px.top, expected_left_golden_y);
    assert_eq!(
        pl_left.outer_rect_px.top,
        expected_left_golden_y - pl_left.shadow_margin_px
    );
    assert!(pl_left.outer_rect_px.left >= -1920 && pl_left.outer_rect_px.right <= 0);
    assert!(pl_left.outer_rect_px.top >= 0 && pl_left.outer_rect_px.bottom <= 1080);
    // Interactive client rect MUST be strictly local (no -1920 screen offset).
    assert_eq!(
        pl_left.inner_card_client_rect_px,
        RectPx::new(
            36,
            36,
            36 + pl_left.card_rect_px.width(),
            36 + pl_left.card_rect_px.height()
        )
    );

    // 2. Cursor at (600, 1800) -> Bottom Secondary [0, 1440, 1920, 2520] @ 100% DPI.
    let hit_bottom = resolve_spotlight_target_monitor(None, Some((600, 1800)), &topo)
        .expect("cursor (600, 1800) must resolve bottom secondary monitor");
    assert_eq!(hit_bottom.hmonitor, bottom.hmonitor);
    let pl_bottom =
        compute_spotlight_placement_for_monitor(card_size, POPOVER_SHADOW_MARGIN_DIP, hit_bottom);
    assert_eq!(pl_bottom.dpi, 96);
    assert!((pl_bottom.dpi_scale - 1.0).abs() < 1e-4);
    assert_eq!(pl_bottom.shadow_margin_px, 36);
    assert_eq!(pl_bottom.outer_rect_px.width(), 752);
    assert_eq!(pl_bottom.outer_rect_px.left, (1920 - 752) / 2);
    assert_eq!(
        (pl_bottom.outer_rect_px.left + pl_bottom.outer_rect_px.right) / 2,
        960
    );
    let expected_bottom_golden_y = 1440 + (1080.0 * SPOTLIGHT_TOP_RATIO).round() as i32;
    assert_eq!(pl_bottom.card_rect_px.top, expected_bottom_golden_y);
    assert_eq!(
        pl_bottom.outer_rect_px.top,
        expected_bottom_golden_y - pl_bottom.shadow_margin_px
    );
    assert!(pl_bottom.outer_rect_px.left >= 0 && pl_bottom.outer_rect_px.right <= 1920);
    assert!(pl_bottom.outer_rect_px.top >= 1440 && pl_bottom.outer_rect_px.bottom <= 2520);
    // Interactive client rect MUST be strictly local (no +1440 screen offset).
    assert_eq!(
        pl_bottom.inner_card_client_rect_px,
        RectPx::new(
            36,
            36,
            36 + pl_bottom.card_rect_px.width(),
            36 + pl_bottom.card_rect_px.height()
        )
    );

    // 3. Cursor at (1200, 700) -> Right Primary [0, 0, 2560, 1440] @ 150% DPI.
    let hit_primary = resolve_spotlight_target_monitor(None, Some((1200, 700)), &topo)
        .expect("cursor (1200, 700) must resolve right primary monitor");
    assert_eq!(hit_primary.hmonitor, primary.hmonitor);
    let pl_primary = compute_spotlight_placement_for_monitor(
        card_size,
        POPOVER_SHADOW_MARGIN_DIP,
        hit_primary,
    );
    assert_eq!(pl_primary.dpi, 144);
    assert!((pl_primary.dpi_scale - 1.5).abs() < 1e-4);
    assert_eq!(pl_primary.shadow_margin_px, 54);
    assert_eq!(pl_primary.card_rect_px.width(), 1020);
    assert_eq!(pl_primary.outer_rect_px.width(), 1020 + 108);
    assert_eq!(pl_primary.outer_rect_px.left, (2560 - 1128) / 2);
    assert_eq!(
        (pl_primary.outer_rect_px.left + pl_primary.outer_rect_px.right) / 2,
        1280
    );
    let expected_primary_golden_y = (1440.0 * SPOTLIGHT_TOP_RATIO).round() as i32;
    assert_eq!(pl_primary.card_rect_px.top, expected_primary_golden_y);
    assert_eq!(
        pl_primary.outer_rect_px.top,
        expected_primary_golden_y - pl_primary.shadow_margin_px
    );
    assert!(pl_primary.outer_rect_px.left >= 0 && pl_primary.outer_rect_px.right <= 2560);
    assert!(pl_primary.outer_rect_px.top >= 0 && pl_primary.outer_rect_px.bottom <= 1440);
    assert_eq!(
        pl_primary.inner_card_client_rect_px,
        RectPx::new(
            54,
            54,
            54 + pl_primary.card_rect_px.width(),
            54 + pl_primary.card_rect_px.height()
        )
    );
}

#[test]
fn explicit_menubar_monitor_overrides_cursor_and_foreground_fallback_applies_only_without_cursor() {
    let (topo, primary, left, bottom) = build_three_monitor_topology();

    // Path A: Clicking Search on Left Secondary MenuBar while cursor reports primary coordinates.
    let explicit_left =
        resolve_spotlight_target_monitor(Some(left.hmonitor), Some((1200, 700)), &topo)
            .expect("explicit left monitor");
    assert_eq!(explicit_left.hmonitor, left.hmonitor);

    // Path A: Clicking Search on Bottom Secondary MenuBar while cursor reports left coordinates.
    let explicit_bottom =
        resolve_spotlight_target_monitor(Some(bottom.hmonitor), Some((-800, 500)), &topo)
            .expect("explicit bottom monitor");
    assert_eq!(explicit_bottom.hmonitor, bottom.hmonitor);

    // Path B: Cursor on empty Left Secondary desktop MUST beat foreground app on Right Primary.
    let cursor_over_fg = resolve_spotlight_target_monitor_with_fallback(
        None,
        Some((-800, 500)),
        Some(primary.hmonitor),
        &topo,
    )
    .expect("cursor over foreground");
    assert_eq!(cursor_over_fg.hmonitor, left.hmonitor);

    // Path B fallback: Only when cursor_pos is None (GetCursorPos failed) use foreground monitor.
    let fg_fallback = resolve_spotlight_target_monitor_with_fallback(
        None,
        None,
        Some(bottom.hmonitor),
        &topo,
    )
    .expect("foreground fallback");
    assert_eq!(fg_fallback.hmonitor, bottom.hmonitor);

    // Final fallback: Primary monitor when explicit, cursor, and foreground are all missing.
    let primary_fallback =
        resolve_spotlight_target_monitor_with_fallback(None, None, None, &topo)
            .expect("primary fallback");
    assert_eq!(primary_fallback.hmonitor, primary.hmonitor);

    // Out-of-bounds cursor resolves nearest monitor (`MONITOR_DEFAULTTONEAREST` semantics).
    let nearest_left = resolve_spotlight_target_monitor(None, Some((-2200, 500)), &topo)
        .expect("nearest left");
    assert_eq!(nearest_left.hmonitor, left.hmonitor);
    let nearest_bottom = resolve_spotlight_target_monitor(None, Some((500, 2700)), &topo)
        .expect("nearest bottom");
    assert_eq!(nearest_bottom.hmonitor, bottom.hmonitor);
}

#[test]
fn cross_monitor_retrigger_fsm_relocates_without_closing_and_closes_on_same_monitor() {
    let (_, primary, left, bottom) = build_three_monitor_topology();

    // Closed -> trigger on right primary -> OpenOn(primary).
    assert_eq!(
        decide_spotlight_trigger_action(false, None, primary.hmonitor),
        SpotlightTriggerAction::OpenOn(primary.hmonitor)
    );

    // Open on right primary -> cursor moves to left secondary -> RelocateTo(left), NEVER Close.
    assert_eq!(
        decide_spotlight_trigger_action(true, Some(primary.hmonitor), left.hmonitor),
        SpotlightTriggerAction::RelocateTo(left.hmonitor)
    );

    // Open on left secondary -> cursor moves to bottom secondary -> RelocateTo(bottom).
    assert_eq!(
        decide_spotlight_trigger_action(true, Some(left.hmonitor), bottom.hmonitor),
        SpotlightTriggerAction::RelocateTo(bottom.hmonitor)
    );

    // Open on bottom secondary -> repeat trigger on bottom secondary -> Close.
    assert_eq!(
        decide_spotlight_trigger_action(true, Some(bottom.hmonitor), bottom.hmonitor),
        SpotlightTriggerAction::Close
    );

    // Open on left secondary -> repeat trigger on left secondary -> Close.
    assert_eq!(
        decide_spotlight_trigger_action(true, Some(left.hmonitor), left.hmonitor),
        SpotlightTriggerAction::Close
    );
}

#[test]
fn compact_negative_origin_monitor_clamps_safely_without_overflow_or_panic() {
    let tiny_left = DisplayDescriptor::from_raw(0x4004, -800, 0, 0, 480, 96, false);
    let max_card_h_dip = exact_spotlight_height_dip(true, 8);
    let pl = compute_spotlight_placement_for_monitor(
        (SPOTLIGHT_WIDTH_DIP, max_card_h_dip),
        POPOVER_SHADOW_MARGIN_DIP,
        tiny_left,
    );

    assert!(pl.outer_rect_px.left >= -800);
    assert!(pl.outer_rect_px.right <= 0);
    assert!(pl.outer_rect_px.top >= 0);
    assert_eq!(pl.inner_card_client_rect_px.left, pl.shadow_margin_px);
    assert_eq!(pl.inner_card_client_rect_px.top, pl.shadow_margin_px);

    // Pathologically narrow monitor (smaller than Spotlight width) must also clamp without panic.
    let ultra_tiny = DisplayDescriptor::from_raw(0x5005, -600, -400, -100, -100, 144, false);
    let pl_tiny = compute_spotlight_placement_for_monitor(
        (SPOTLIGHT_WIDTH_DIP, max_card_h_dip),
        POPOVER_SHADOW_MARGIN_DIP,
        ultra_tiny,
    );
    assert_eq!(pl_tiny.outer_rect_px.left, -600);
    assert_eq!(pl_tiny.outer_rect_px.top, -400);
}

#[test]
fn controller_lifecycle_opens_relocates_resizes_in_place_and_closes_across_three_monitors() {
    let h = build_spotlight_harness("controller_lifecycle");
    let (_, primary, left, bottom) = build_three_monitor_topology();
    let mut ui_state = SpotlightState::default();
    ui_state.close();

    // 1. Trigger on Right Primary -> OpenOn(primary) at 150% DPI.
    let a1 = SpotlightController::trigger_with_state(
        &h.spotlight,
        Some(primary.hmonitor),
        &mut ui_state,
        &h.runtime,
        &h.popovers,
    );
    assert_eq!(a1, SpotlightTriggerAction::OpenOn(primary.hmonitor));
    assert!(ui_state.is_open);
    assert!(ui_state.query.focused);
    {
        let ctrl = h.spotlight.lock().unwrap();
        assert!(ctrl.is_open());
        assert_eq!(ctrl.active_monitor(), Some(primary.hmonitor));
        let pl = ctrl.last_placement().expect("primary placement");
        assert_eq!(pl.dpi, 144);
        assert_eq!(pl.outer_rect_px.left, (2560 - pl.outer_rect_px.width()) / 2);
        assert_eq!(
            pl.outer_rect_px.top,
            (1440.0 * SPOTLIGHT_TOP_RATIO).round() as i32 - pl.shadow_margin_px
        );
    }

    // User types a query while open on primary.
    ui_state.set_query("2+2");
    SpotlightController::handle_query_change_arc(&h.spotlight, "2+2", &h.runtime);

    // 2. Trigger on Left Secondary while already open on Right Primary -> RelocateTo(left) (NOT Close!),
    //    rescaled to 100% DPI on [-1920..0], keeping query & search focus intact.
    let a2 = SpotlightController::trigger_with_state(
        &h.spotlight,
        Some(left.hmonitor),
        &mut ui_state,
        &h.runtime,
        &h.popovers,
    );
    assert_eq!(a2, SpotlightTriggerAction::RelocateTo(left.hmonitor));
    assert!(ui_state.is_open);
    assert!(ui_state.query.focused);
    assert_eq!(ui_state.query_text(), "2+2");
    {
        let ctrl = h.spotlight.lock().unwrap();
        assert!(ctrl.is_open());
        assert_eq!(ctrl.active_monitor(), Some(left.hmonitor));
        let pl = ctrl.last_placement().expect("left placement");
        assert_eq!(pl.dpi, 96);
        assert!((pl.dpi_scale - 1.0).abs() < 1e-4);
        assert_eq!(
            pl.outer_rect_px.left,
            -1920 + (1920 - pl.outer_rect_px.width()) / 2
        );
        assert_eq!(
            pl.outer_rect_px.top,
            (1080.0 * SPOTLIGHT_TOP_RATIO).round() as i32 - pl.shadow_margin_px
        );
        assert!(pl.outer_rect_px.left >= -1920 && pl.outer_rect_px.right <= 0);
        assert_eq!(pl.inner_card_client_rect_px.left, pl.shadow_margin_px);
    }

    // 3. Typing a new query on Left Secondary MUST resize in place on Left Secondary (never snap to primary!).
    SpotlightController::handle_query_change_arc(&h.spotlight, "", &h.runtime);
    {
        let ctrl = h.spotlight.lock().unwrap();
        assert_eq!(ctrl.active_monitor(), Some(left.hmonitor));
        let pl = ctrl.last_placement().expect("resized left placement");
        assert_eq!(pl.dpi, 96);
        assert!(pl.outer_rect_px.left >= -1920 && pl.outer_rect_px.right <= 0);
    }

    // 4. Trigger via `trigger_on_monitor` (MenuBar Search click path) on Bottom Secondary -> RelocateTo(bottom).
    let a3 = SpotlightController::trigger_on_monitor(
        &h.spotlight,
        Some(bottom.hmonitor),
        &h.runtime,
        &h.popovers,
    );
    assert_eq!(a3, SpotlightTriggerAction::RelocateTo(bottom.hmonitor));
    {
        let ctrl = h.spotlight.lock().unwrap();
        assert!(ctrl.is_open());
        assert_eq!(ctrl.active_monitor(), Some(bottom.hmonitor));
        let pl = ctrl.last_placement().expect("bottom placement");
        assert_eq!(pl.dpi, 96);
        assert_eq!(pl.outer_rect_px.left, (1920 - pl.outer_rect_px.width()) / 2);
        assert_eq!(
            pl.outer_rect_px.top,
            1440 + (1080.0 * SPOTLIGHT_TOP_RATIO).round() as i32 - pl.shadow_margin_px
        );
        assert!(pl.outer_rect_px.top >= 1440 && pl.outer_rect_px.bottom <= 2520);
    }

    // 5. Explicit `open_on_monitor` on the same Bottom Secondary keeps it open (RelocateTo).
    let a4 = SpotlightController::open_on_monitor(
        &h.spotlight,
        Some(bottom.hmonitor),
        &h.runtime,
        &h.popovers,
    );
    assert_eq!(a4, SpotlightTriggerAction::RelocateTo(bottom.hmonitor));
    assert!(h.spotlight.lock().unwrap().is_open());

    // 6. Repeat toggle trigger on the SAME Bottom Secondary -> Close!
    let a5 = SpotlightController::trigger_with_state(
        &h.spotlight,
        Some(bottom.hmonitor),
        &mut ui_state,
        &h.runtime,
        &h.popovers,
    );
    assert_eq!(a5, SpotlightTriggerAction::Close);
    assert!(!ui_state.is_open);
    {
        let ctrl = h.spotlight.lock().unwrap();
        assert!(!ctrl.is_open());
        assert_eq!(ctrl.active_monitor(), None);
        assert_eq!(ctrl.last_placement(), None);
    }
}

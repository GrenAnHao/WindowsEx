//! Three-monitor regression test suite covering the real physical topology:
//! - Right primary:    `[0, 0, 2560, 1440]` @ 150% DPI (`144`)
//! - Left secondary:   `[-1920, 0, 0, 1080]` @ 100% DPI (`96`)
//! - Bottom secondary: `[0, 1440, 1920, 2520]` @ 100% DPI (`96`)
//!
//! Verifies:
//! 1. Right primary Dock hard bottom wall (`hwnd.bottom == 1440`, `0 px` intrusion into `[1440..2520]`)
//!    in both visible resting state and hidden/retracted state.
//! 2. Left secondary Dock negative-X bounds (`[-1920..0]`, `hwnd.bottom == 1080`) & DX12 surface limits.
//! 3. Secondary MenuBar local client interactive rects `(0, 0, w, h)` with zero monitor origin offset.
//! 4. Primary monitor sacred anchoring, `N = 3` MenuBar cardinality + `all_menubar_hwnds_with_monitors`,
//!    and fast seam pass-through suppression vs deliberate 220 ms slow-dwell recall.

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
#[path = "../src/state/mod.rs"]
mod state;
#[allow(dead_code)]
#[path = "../src/watchdog.rs"]
mod watchdog;

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use rune::{App, AppSpec};
use shell_compositor::RectPx;
use shell_ui::{
    DOCK_AUTO_HIDE_OFFSET_Y_DIP, DockLayoutConfig, DockState, MenuBarBackdropMode, MenuBarState,
    PopoverState, SpotlightState, UiLocale, dock_view, menubar_view, popover_view, spotlight_view,
};
use shell_win32::interaction::{
    CoveredSeamRecallConfig, EdgeSummonSeamInput, compute_cursor_velocity_dip_per_sec,
};
use shell_win32::{
    AbnPosChangedDecision, AbnPosChangedGuard, DisplayDescriptor, DockEdge, DockMigrationAction,
    DockMigrationConfig, DockMigrationController, DockMigrationInput, EdgeSummonConfig,
    EdgeSummonGate, EdgeSummonInput, EdgeSummonScenario, MonitorMetrics, MonitorTopology,
    MonitorWindowMode, MonitorWindowProbe, PinStore, PreExistingZoomedCandidate,
    ShellSettingsStore, WM_MENUBAR_APPBAR_CALLBACK, ZoomedPlacementOnceGuard,
    apply_abm_query_and_setpos_with, classify_monitor_window_modes, dispatch_win_event_for_test,
    is_appbar_monitor_fullscreen, is_foreground_location_dirty,
    is_preexisting_zoomed_true_fullscreen_after_workarea_setup,
    is_transient_unreserved_maximized_window, is_true_fullscreen_window_on_monitor,
    is_window_movesize_active, realign_preexisting_zoomed_window_once_with,
    set_appbar_fullscreen_monitors, should_accept_winevent_entry,
    take_external_foreground_zorder_dirty, take_foreground_location_dirty,
};

use crate::layout::{
    MAX_GPU_SURFACE_DIM_PX, compute_shell_layout, menubar_interactive_client_rect_px,
    validate_surface_size_px,
};
use crate::multi_monitor::{
    ForegroundLocationTracker, ForegroundLocationUpdate, MultiMonitorSurfaceCounts,
    compute_monitor_shell_layout, plan_secondary_menubar_reconciliation,
    resolve_menubar_backdrop_mode,
};
use crate::state::{ShellRuntime, UiIconStore};

const HMON_RIGHT_PRIMARY: isize = 0x1001;
const HMON_LEFT_SECONDARY: isize = 0x2002;
const HMON_BOTTOM_SECONDARY: isize = 0x3003;

fn real_three_monitor_descriptors() -> (DisplayDescriptor, DisplayDescriptor, DisplayDescriptor) {
    let right_primary = DisplayDescriptor {
        hmonitor: HMON_RIGHT_PRIMARY,
        is_primary: true,
        metrics: MonitorMetrics::from_raw(0, 0, 2560, 1440, 144),
    };
    let left_secondary = DisplayDescriptor {
        hmonitor: HMON_LEFT_SECONDARY,
        is_primary: false,
        metrics: MonitorMetrics::from_raw(-1920, 0, 0, 1080, 96),
    };
    let bottom_secondary = DisplayDescriptor {
        hmonitor: HMON_BOTTOM_SECONDARY,
        is_primary: false,
        metrics: MonitorMetrics::from_raw(0, 1440, 1920, 2520, 96),
    };
    (right_primary, left_secondary, bottom_secondary)
}

fn build_test_runtime(primary: DisplayDescriptor) -> Arc<ShellRuntime> {
    let menubar_app = App::new(AppSpec::new(
        "Test MenuBar",
        (1706.0, 28.0),
        MenuBarState::default,
        menubar_view,
    ));
    let dock_app = App::new(AppSpec::new(
        "Test Dock",
        (1200.0, 156.0),
        DockState::default,
        dock_view,
    ));
    let popover_app = App::new(AppSpec::new(
        "Test Popover",
        (320.0, 320.0),
        PopoverState::default,
        popover_view,
    ));
    let spotlight_app = App::new(AppSpec::new(
        "Test Spotlight",
        (680.0, 54.0),
        SpotlightState::default,
        spotlight_view,
    ));
    let layout = compute_monitor_shell_layout(primary.metrics, 8, DockLayoutConfig::default());
    let temp = std::env::temp_dir().join(format!(
        "rune_shell_three_mon_reg_{}",
        std::process::id()
    ));
    let pin_store = PinStore::load_or_seed_at(temp.join("dock_pins.json"), Vec::new);
    let settings_store = ShellSettingsStore::load_or_default_at(temp.join("settings.json"));
    Arc::new(ShellRuntime::new(
        layout,
        true,
        Arc::new(UiIconStore::default()),
        menubar_app.handle(),
        dock_app.handle(),
        popover_app.handle(),
        spotlight_app.handle(),
        Vec::new(),
        pin_store,
        settings_store,
        UiLocale::ZhCn,
        true,
        None,
    ))
}

#[test]
fn right_primary_dock_enforces_hard_bottom_wall_visible_and_hidden() {
    let (right_primary, left_secondary, bottom_secondary) = real_three_monitor_descriptors();

    // Resting visible Dock on right primary [0, 0, 2560, 1440] @ 150%:
    let primary_layout =
        compute_monitor_shell_layout(right_primary.metrics, 12, DockLayoutConfig::default());
    let (px, py, pw, ph) = primary_layout
        .dock_hwnd_target_rect_px()
        .expect("valid primary dock HWND target rect");
    assert!(validate_surface_size_px(pw as u32, ph as u32));
    assert_eq!(
        py + ph,
        1440,
        "primary Dock HWND bottom MUST equal 1440 (0 px intrusion into bottom secondary [1440..2520])"
    );
    assert!(
        py + ph <= bottom_secondary.metrics.origin_phys.1,
        "primary Dock HWND must never overlap bottom secondary top=1440"
    );
    assert!(px >= 0 && px + pw <= 2560);

    // Hidden / retracted Dock MUST keep the HWND fixed at [mon.bottom - canvas_h .. mon.bottom]
    // and slide purely via internal canvas `translate_y > 0` (hardware-clipped at y = 1440).
    let mut dock_state = DockState::new(
        Vec::new(),
        shell_ui::DockCallbacks::default(),
        primary_layout.dock_size_dip,
    );
    dock_state.snap_auto_hidden(true);
    let hidden_bounds = dock_state.current_animated_bounds();
    assert!(
        hidden_bounds.y >= primary_layout.dock_size_dip.1
            || hidden_bounds.y >= dock_state.current_resting_bounds().y + DOCK_AUTO_HIDE_OFFSET_Y_DIP - 1.0,
        "hidden Dock pill must retract inside canvas via translate_y without moving HWND down"
    );
    // Even if a legacy caller tried pushing dock_pos_px downward, `dock_hwnd_target_rect_px`
    // clamps the HWND bottom edge flush onto mon.bottom == 1440.
    let mut attempted_shift = primary_layout;
    attempted_shift.dock_pos_px.1 += 200;
    let (_, fixed_y, _, fixed_h) = attempted_shift
        .dock_hwnd_target_rect_px()
        .expect("clamped primary dock rect");
    assert_eq!(fixed_y + fixed_h, 1440);

    // Left secondary Dock [-1920, 0, 0, 1080] @ 100%:
    let left_layout =
        compute_monitor_shell_layout(left_secondary.metrics, 12, DockLayoutConfig::default());
    let (lx, ly, lw, lh) = left_layout
        .dock_hwnd_target_rect_px()
        .expect("valid left dock HWND target rect");
    assert!(validate_surface_size_px(lw as u32, lh as u32));
    assert!(
        lx >= -1920 && lx + lw <= 0,
        "left secondary Dock x=[{lx}..{}] must stay strictly inside [-1920..0]",
        lx + lw
    );
    assert_eq!(ly + lh, 1080, "left secondary Dock bottom MUST equal 1080");

    // Bottom secondary Dock [0, 1440, 1920, 2520] @ 100%:
    let bottom_layout =
        compute_monitor_shell_layout(bottom_secondary.metrics, 12, DockLayoutConfig::default());
    let (bx, by, bw, bh) = bottom_layout
        .dock_hwnd_target_rect_px()
        .expect("valid bottom dock HWND target rect");
    assert!(validate_surface_size_px(bw as u32, bh as u32));
    assert!(bx >= 0 && bx + bw <= 1920);
    assert_eq!(by + bh, 2520, "bottom secondary Dock bottom MUST equal 2520");

    // Reject zero and >16384 dimensions cleanly before surface reconfigure.
    assert!(!validate_surface_size_px(0, 100));
    assert!(!validate_surface_size_px(100, 0));
    assert!(!validate_surface_size_px(MAX_GPU_SURFACE_DIM_PX + 1, 100));
}

#[test]
fn secondary_menubars_use_pure_local_client_rects_and_join_topmost_sweep() {
    let (right_primary, left_secondary, bottom_secondary) = real_three_monitor_descriptors();
    let displays = vec![right_primary, left_secondary, bottom_secondary];

    // Secondary reconciliation plans both Left and Bottom MenuBars (total 3 MenuBars + 1 Dock).
    let plan = plan_secondary_menubar_reconciliation(&displays, &HashMap::new());
    assert_eq!(plan.add.len(), 2);
    let counts = MultiMonitorSurfaceCounts {
        dock_surfaces: 1,
        menubar_surfaces: 1 + plan.add.len(),
    };
    counts.assert_macos_cardinality(3);

    let left_layout = compute_shell_layout((-1920, 0), (1920, 1080), 1.0);
    let bottom_layout = compute_shell_layout((0, 1440), (1920, 1080), 1.0);
    let primary_layout = compute_shell_layout((0, 0), (2560, 1440), 1.5);

    // Pure client-local `(0, 0, w, h)` — never carries `-1920` or `+1440`!
    assert_eq!(
        primary_layout.menubar_interactive_client_rect_px(),
        RectPx::new(0, 0, 2560, 42)
    );
    assert_eq!(
        left_layout.menubar_interactive_client_rect_px(),
        RectPx::new(0, 0, 1920, 28)
    );
    assert_eq!(
        bottom_layout.menubar_interactive_client_rect_px(),
        RectPx::new(0, 0, 1920, 28)
    );
    assert_eq!(
        menubar_interactive_client_rect_px(left_layout.menubar_size_px),
        RectPx::new(0, 0, 1920, 28)
    );
    // Client-space point after ScreenToClient for (-960, 12) on left secondary is (960, 12).
    assert!(left_layout.menubar_interactive_client_rect_px().contains(960, 12));
    // Client-space point after ScreenToClient for (600, 1452) on bottom secondary is (600, 12).
    assert!(bottom_layout.menubar_interactive_client_rect_px().contains(600, 12));

    // All 3 MenuBar HWNDs appear in `all_menubar_hwnds_with_monitors` for `HWND_TOPMOST` keep-alive.
    let rt = build_test_runtime(right_primary);
    let topo = rt.refresh_monitor_topology(displays);
    assert_eq!(rt.primary_monitor_id(), HMON_RIGHT_PRIMARY);
    assert_eq!(
        rt.active_dock_monitor(),
        HMON_RIGHT_PRIMARY,
        "startup topology refresh must anchor active_dock_monitor to MONITORINFOF_PRIMARY"
    );
    let resolved = topo
        .resolve_active_dock_monitor(rt.active_dock_monitor(), DockEdge::Bottom, true)
        .expect("resolved dock monitor");
    assert_eq!(
        resolved.hmonitor, HMON_RIGHT_PRIMARY,
        "primary monitor must never demote to bottom secondary"
    );

    let sec_app_l = App::new(AppSpec::new(
        "SecL",
        (1920.0, 28.0),
        MenuBarState::default,
        menubar_view,
    ));
    let sec_app_b = App::new(AppSpec::new(
        "SecB",
        (1920.0, 28.0),
        MenuBarState::default,
        menubar_view,
    ));
    rt.set_menubar_hwnd(0xA001);
    rt.register_secondary_menubar_handle(
        HMON_LEFT_SECONDARY,
        sec_app_l.handle(),
        Arc::new(|| {}),
        0xA002,
    );
    rt.register_secondary_menubar_handle(
        HMON_BOTTOM_SECONDARY,
        sec_app_b.handle(),
        Arc::new(|| {}),
        0xA003,
    );

    let all_mb = rt.all_menubar_hwnds_with_monitors();
    assert_eq!(all_mb.len(), 3, "all N=3 MenuBars must participate in HWND_TOPMOST keep-alive");
    assert!(all_mb.contains(&(HMON_RIGHT_PRIMARY, 0xA001)));
    assert!(all_mb.contains(&(HMON_LEFT_SECONDARY, 0xA002)));
    assert!(all_mb.contains(&(HMON_BOTTOM_SECONDARY, 0xA003)));
}

#[test]
fn three_monitor_seam_passthrough_vs_slow_dwell_recall_and_negative_x_migration() {
    let (right_primary, left_secondary, bottom_secondary) = real_three_monitor_descriptors();
    let topo = MonitorTopology::from_descriptors(vec![
        right_primary,
        left_secondary,
        bottom_secondary,
    ]);

    // 1. Same-monitor EdgeSummonGate on right primary covered seam:
    //    Fast downward pass-through (`vy > 100 DIP/s`) stays silent; slow dwell (>= 220 ms) wakes.
    let mut gate = EdgeSummonGate::new();
    let edge_cfg = EdgeSummonConfig::default();
    let seam_cfg = CoveredSeamRecallConfig::default();
    let (vx_fast, vy_fast) =
        compute_cursor_velocity_dip_per_sec((800, 1420), 1000, (800, 1438), 1020, 1.5);
    assert!(vy_fast > 100.0);
    let fast_res = gate.update_with_seam(
        &edge_cfg,
        &seam_cfg,
        EdgeSummonSeamInput {
            base: EdgeSummonInput {
                now_ms: 1020,
                scenario: EdgeSummonScenario::AutoHideOrDodge,
                at_bottom_edge: true,
                exposed_bottom_edge: false,
                mouse_button_down: false,
                window_movesize_active: false,
                horizontal_speed_dip_per_sec: vx_fast.abs(),
                raw_mouse_dy_px: 0,
                raw_mouse_is_absolute: false,
                dpi_scale: 1.5,
            },
            in_covered_seam_band: topo.is_cursor_in_monitor_covered_seam(HMON_RIGHT_PRIMARY, (800, 1438)),
            vertical_speed_dip_per_sec: vy_fast,
        },
    );
    assert!(!fast_res.triggered, "fast downward traversal across y=1440 must stay silent");

    // 2. Cross-monitor DockMigrationController:
    //    Migrate from right primary -> left secondary (-960, 1079), then recall via 220ms slow dwell
    //    on right primary covered seam (800, 1438).
    let mut ctrl = DockMigrationController::new(HMON_RIGHT_PRIMARY);
    let mig_cfg = DockMigrationConfig {
        edge: DockEdge::Bottom,
        separate_spaces: true,
        ..DockMigrationConfig::default()
    };
    let mut migrated_left = false;
    for t in (2000_u64..=2600).step_by(40) {
        for act in ctrl.tick(
            &topo,
            &mig_cfg,
            DockMigrationInput {
                now_ms: t,
                cursor_px: Some((-960, 1079)),
                raw_mouse_dy_px: 0,
                raw_mouse_is_absolute: false,
                mouse_button_down: false,
                window_movesize_active: false,
                dock_currently_visible: true,
                fullscreen_monitors: &[],
            },
        ) {
            if let DockMigrationAction::RepositionToMonitor { target, .. } = act {
                assert_eq!(target.hmonitor, HMON_LEFT_SECONDARY);
                let left_layout = compute_monitor_shell_layout(
                    target.metrics,
                    8,
                    DockLayoutConfig::default(),
                );
                let (lx, ly, lw, lh) = left_layout
                    .dock_hwnd_target_rect_px()
                    .expect("left layout rect");
                assert!(lx >= -1920 && lx + lw <= 0);
                assert_eq!(ly + lh, 1080);
                migrated_left = true;
            }
        }
    }
    assert!(migrated_left, "must migrate cleanly onto negative-X left secondary");
    assert_eq!(ctrl.active_dock_monitor(), HMON_LEFT_SECONDARY);

    // Recall back to right primary via deliberate 220 ms slow dwell at covered seam (800, 1438).
    let mut recalled_primary = false;
    for t in (3000_u64..=3700).step_by(40) {
        for act in ctrl.tick(
            &topo,
            &mig_cfg,
            DockMigrationInput {
                now_ms: t,
                cursor_px: Some((800, 1438)),
                raw_mouse_dy_px: 0,
                raw_mouse_is_absolute: false,
                mouse_button_down: false,
                window_movesize_active: false,
                dock_currently_visible: true,
                fullscreen_monitors: &[],
            },
        ) {
            if let DockMigrationAction::RepositionToMonitor { target, .. } = act {
                assert_eq!(target.hmonitor, HMON_RIGHT_PRIMARY);
                recalled_primary = true;
            }
        }
    }
    assert!(
        recalled_primary,
        "deliberate 220ms slow dwell in right primary covered seam must recall Dock from left secondary"
    );
    assert_eq!(ctrl.active_dock_monitor(), HMON_RIGHT_PRIMARY);
}

#[test]
fn secondary_menubar_backdrop_matches_primary_frosted_and_preserves_desktop_transparency() {
    // All desktop (NormalFloating, !reduce_transparency) -> TahoeTransparent across displays.
    assert_eq!(
        resolve_menubar_backdrop_mode(
            MonitorWindowMode::NormalFloating,
            MonitorWindowMode::NormalFloating,
            false
        ),
        MenuBarBackdropMode::TahoeTransparent
    );

    // Right primary hosts a maximized window -> BOTH primary and bottom secondary MUST use
    // identical FrostedBar (HostBackdrop + dark glass tint), never dropping secondary into an
    // unblurred translucent wash.
    assert_eq!(
        resolve_menubar_backdrop_mode(
            MonitorWindowMode::Win11MaximizedOrBottomSnap,
            MonitorWindowMode::NormalFloating,
            false
        ),
        MenuBarBackdropMode::FrostedBar
    );

    // Left/bottom secondary hosts a maximized window while primary shows desktop -> that secondary
    // monitor still uses FrostedBar.
    assert_eq!(
        resolve_menubar_backdrop_mode(
            MonitorWindowMode::NormalFloating,
            MonitorWindowMode::Win11MaximizedOrBottomSnap,
            false
        ),
        MenuBarBackdropMode::FrostedBar
    );

    // Reduce Transparency always forces FrostedBar (solid opaque fallback) on all displays.
    assert_eq!(
        resolve_menubar_backdrop_mode(
            MonitorWindowMode::NormalFloating,
            MonitorWindowMode::NormalFloating,
            true
        ),
        MenuBarBackdropMode::FrostedBar
    );

    // Verify `menubar_backdrop_surface_colors` stays 100% identical between active primary and
    // inactive secondary (only foreground ink scales by 0.55).
    let mut primary_mb = MenuBarState {
        backdrop_mode: MenuBarBackdropMode::FrostedBar,
        dark: true,
        is_active_monitor: true,
        ..Default::default()
    };
    let mut secondary_mb = primary_mb.clone();
    secondary_mb.set_active_monitor(false);
    secondary_mb.reduce_motion = true;
    secondary_mb.set_active_monitor(false);
    primary_mb.set_active_monitor(true);
    assert_eq!(
        shell_ui::menubar::menubar_backdrop_surface_colors(&primary_mb),
        shell_ui::menubar::menubar_backdrop_surface_colors(&secondary_mb),
        "inactive secondary MenuBar background surface colors must be bit-identical to primary"
    );
}

#[test]
fn gate6_maximized_left_secondary_keeps_menubar_visible_and_arms_post_frame0_watchdog() {
    let (right_primary, left_secondary, bottom_secondary) = real_three_monitor_descriptors();
    let rt = build_test_runtime(right_primary);
    rt.refresh_monitor_topology(vec![right_primary, left_secondary, bottom_secondary]);

    // Pre-Frame-0 handoff starts disarmed so early startup never fights native taskbars.
    assert!(!rt.is_post_frame0_handoff_done());
    rt.mark_post_frame0_handoff_done();
    assert!(rt.is_post_frame0_handoff_done());

    // Under fixed Gate 6, a regular maximized Explorer on left secondary [-1920, 0, 0, 1080]
    // is classified `Win11MaximizedOrBottomSnap` (NOT `BorderlessFullscreen`).
    let mut modes = BTreeMap::new();
    modes.insert(HMON_RIGHT_PRIMARY, MonitorWindowMode::Win11MaximizedOrBottomSnap);
    modes.insert(HMON_LEFT_SECONDARY, MonitorWindowMode::Win11MaximizedOrBottomSnap);
    modes.insert(HMON_BOTTOM_SECONDARY, MonitorWindowMode::Win11MaximizedOrBottomSnap);
    let fs_mons: Vec<isize> = modes
        .iter()
        .filter_map(|(&h, m)| m.is_fullscreen().then_some(h))
        .collect();
    rt.set_fullscreen_monitors(fs_mons);
    rt.set_monitor_window_modes(&modes);

    assert!(!rt.is_monitor_fullscreen(HMON_RIGHT_PRIMARY));
    assert!(!rt.is_monitor_fullscreen(HMON_LEFT_SECONDARY));
    assert!(!rt.is_monitor_fullscreen(HMON_BOTTOM_SECONDARY));
    assert_eq!(
        rt.monitor_window_mode(HMON_LEFT_SECONDARY),
        MonitorWindowMode::Win11MaximizedOrBottomSnap
    );

    // PMv2 process + thread DPI guards round-trip cleanly from shell-app context.
    assert!(shell_win32::dpi::enable_process_per_monitor_dpi_v2());
    {
        let guard = shell_win32::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
        assert!(guard.is_active());
        assert!(shell_win32::dpi::is_current_thread_per_monitor_dpi_v2());
    }
}

#[test]
fn zero_loop_cap_stubborn_window_100_location_and_focus_events_at_most_once() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use windows::Win32::UI::WindowsAndMessaging::{
        CHILDID_SELF, EVENT_OBJECT_LOCATIONCHANGE, EVENT_SYSTEM_FOREGROUND, OBJID_WINDOW,
    };

    let mut guard = ZoomedPlacementOnceGuard::default();
    let alignment_calls = AtomicUsize::new(0);
    let stubborn_hwnd: isize = 0x7777_0001;
    let topology_epoch: u64 = 1;

    // Stubborn window perpetually reporting `ext.top = 0` on primary monitor (`menubar_px = 42`).
    let stubborn_candidate = PreExistingZoomedCandidate {
        hwnd: stubborn_hwnd,
        topology_epoch,
        was_zoomed_before_setup: true,
        is_zoomed: true,
        is_true_fullscreen: false,
        ext_top: 0,
        mon_top: 0,
        menubar_px: 42,
    };

    // Initial one-shot alignment + 100 consecutive window location / foreground focus events:
    // total alignment invocations MUST be strictly <= 1 (zero feedback loop!).
    let _ = realign_preexisting_zoomed_window_once_with(&mut guard, stubborn_candidate, |_| {
        alignment_calls.fetch_add(1, Ordering::SeqCst);
    });

    for i in 0..100 {
        let ev = if i % 2 == 0 {
            EVENT_OBJECT_LOCATIONCHANGE
        } else {
            EVENT_SYSTEM_FOREGROUND
        };
        dispatch_win_event_for_test(ev, stubborn_hwnd, OBJID_WINDOW.0, CHILDID_SELF as i32);

        // Even if the alignment evaluator were invoked again with `ext.top == 0` unchanged,
        // `HashSet<(hwnd, topology_epoch)>` mathematically blocks every repeat call.
        let _ = realign_preexisting_zoomed_window_once_with(&mut guard, stubborn_candidate, |_| {
            alignment_calls.fetch_add(1, Ordering::SeqCst);
        });
    }

    let total = alignment_calls.load(Ordering::SeqCst);
    assert!(
        total <= 1,
        "stubborn ext.top=0 window across 100 location/focus events must be aligned <= 1 time, got {total}"
    );
    assert_eq!(total, 1);
    assert!(guard.was_claimed(stubborn_hwnd, topology_epoch));
    let _ = take_foreground_location_dirty();
    let _ = take_external_foreground_zorder_dirty();
}

#[test]
fn f11_fullscreen_with_ws_caption_and_is_zoomed_on_reserved_workarea_is_true_fullscreen_and_zero_mutations()
{
    use std::sync::atomic::{AtomicUsize, Ordering};
    use windows::Win32::UI::WindowsAndMessaging::{WS_CAPTION, WS_MAXIMIZE};

    let mon_rc = (0, 0, 2560, 1440);
    let reserved_work_rc = (0, 42, 2560, 1440);
    let menubar_px = 42;
    let f11_style = WS_CAPTION.0 | WS_MAXIMIZE.0;

    // Monitor workarea already deducts top MenuBar (`rcWork.top = 42 >= mon.top + menubar_px - 2`).
    // Window retains BOTH `WS_CAPTION` and `IsZoomed == true` (e.g. maximized browser/Explorer
    // switched directly to F11), while `ext == [0, 0, 2560, 1440]` covers the full monitor.
    assert!(
        is_true_fullscreen_window_on_monitor(
            false,
            mon_rc,
            Some(mon_rc),
            mon_rc,
            reserved_work_rc.1,
            menubar_px,
            true,
            f11_style,
        ),
        "F11 window covering full monitor on reserved rcWork.top=42 MUST be classified TrueFullscreen even with WS_CAPTION + IsZoomed"
    );

    let f11_probe = MonitorWindowProbe {
        hwnd: 0x8888_0001,
        monitor_id: HMON_RIGHT_PRIMARY,
        is_visible: true,
        is_iconic: false,
        is_zoomed: true,
        is_foreground: true,
        is_own_process: false,
        cloaked: 0,
        class_name: "Chrome_WidgetWin_1",
        exe_name: "chrome.exe",
        style: f11_style,
        ex_style: 0,
        raw_window_rect: Some(mon_rc),
        frame_rect: mon_rc,
        monitor_rect: mon_rc,
        work_rect: reserved_work_rc,
        is_behind_desktop_or_wallpaper: false,
    };
    let modes = classify_monitor_window_modes(std::slice::from_ref(&f11_probe), false, None, &[]);
    assert_eq!(
        modes.get(&HMON_RIGHT_PRIMARY),
        Some(&MonitorWindowMode::BorderlessFullscreen),
        "Gate 6 must classify F11 window with WS_CAPTION + IsZoomed on rcWork.top=42 as BorderlessFullscreen"
    );

    // Startup frame-0 transient check: ONLY when `work_top <= mon.top + 1` AND `IsZoomed &&
    // raw.top <= mon.top - 4 && (style & WS_CAPTION) != 0` is regular maximized excluded.
    assert!(is_transient_unreserved_maximized_window(
        mon_rc.1,
        0,
        menubar_px,
        true,
        Some((-8, -8, 2568, 1448)),
        f11_style,
    ));
    assert!(!is_transient_unreserved_maximized_window(
        mon_rc.1,
        42,
        menubar_px,
        true,
        Some((-8, -8, 2568, 1448)),
        f11_style,
    ));

    // Coordinate modification count for this F11 fullscreen window MUST be strictly 0!
    let mut guard = ZoomedPlacementOnceGuard::default();
    let coord_mutations = AtomicUsize::new(0);
    let f11_candidate = PreExistingZoomedCandidate {
        hwnd: f11_probe.hwnd,
        topology_epoch: 1,
        was_zoomed_before_setup: true,
        is_zoomed: true,
        is_true_fullscreen: true,
        ext_top: 0,
        mon_top: 0,
        menubar_px,
    };
    for _ in 0..100 {
        let mutated = realign_preexisting_zoomed_window_once_with(&mut guard, f11_candidate, |_| {
            coord_mutations.fetch_add(1, Ordering::SeqCst);
        });
        assert!(!mutated);
    }
    assert_eq!(
        coord_mutations.load(Ordering::SeqCst),
        0,
        "TrueFullscreen F11 window coordinate modification count MUST be strictly 0"
    );
}

#[test]
fn win_event_proc_line_one_rejects_objid_cursor_caret_child_controls_and_invalid_hwnd() {
    use std::ffi::c_void;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        CHILDID_SELF, EVENT_OBJECT_LOCATIONCHANGE, EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MOVESIZESTART,
        OBJID_CARET, OBJID_CLIENT, OBJID_CURSOR, OBJID_HSCROLL, OBJID_MENU, OBJID_VSCROLL,
        OBJID_WINDOW,
    };

    let valid_dummy_hwnd = HWND(0x1234_5678 as *mut c_void);
    let _ = take_foreground_location_dirty();
    let _ = take_external_foreground_zorder_dirty();

    // 1. Pure line-1 entry predicate:
    assert!(!should_accept_winevent_entry(
        OBJID_CURSOR.0,
        CHILDID_SELF as i32,
        valid_dummy_hwnd
    ));
    assert!(!should_accept_winevent_entry(
        OBJID_CARET.0,
        CHILDID_SELF as i32,
        valid_dummy_hwnd
    ));
    for obj in [OBJID_CLIENT.0, OBJID_MENU.0, OBJID_HSCROLL.0, OBJID_VSCROLL.0] {
        assert!(!should_accept_winevent_entry(
            obj,
            CHILDID_SELF as i32,
            valid_dummy_hwnd
        ));
    }
    for child_id in [1, 2, 42, -1] {
        assert!(
            !should_accept_winevent_entry(OBJID_WINDOW.0, child_id, valid_dummy_hwnd),
            "child control id_child={child_id} must short-circuit on line 1"
        );
    }
    assert!(!should_accept_winevent_entry(
        OBJID_WINDOW.0,
        CHILDID_SELF as i32,
        HWND::default()
    ));
    assert!(should_accept_winevent_entry(
        OBJID_WINDOW.0,
        CHILDID_SELF as i32,
        valid_dummy_hwnd
    ));

    // 2. Live `win_event_proc` invocation with `OBJID_CURSOR`, `OBJID_CARET`, child controls, and
    //    null HWND on `EVENT_SYSTEM_MOVESIZESTART` / `EVENT_OBJECT_LOCATIONCHANGE` /
    //    `EVENT_SYSTEM_FOREGROUND` must short-circuit on line 1 with zero side effects!
    for (obj, child, raw_hwnd) in [
        (OBJID_CURSOR.0, CHILDID_SELF as i32, 0x1234_5678_isize),
        (OBJID_CARET.0, CHILDID_SELF as i32, 0x1234_5678_isize),
        (OBJID_WINDOW.0, 1, 0x1234_5678_isize),
        (OBJID_WINDOW.0, 7, 0x1234_5678_isize),
        (OBJID_WINDOW.0, CHILDID_SELF as i32, 0),
    ] {
        dispatch_win_event_for_test(EVENT_SYSTEM_MOVESIZESTART, raw_hwnd, obj, child);
        dispatch_win_event_for_test(EVENT_OBJECT_LOCATIONCHANGE, raw_hwnd, obj, child);
        dispatch_win_event_for_test(EVENT_SYSTEM_FOREGROUND, raw_hwnd, obj, child);
    }
    assert!(!is_window_movesize_active());
    assert!(!is_foreground_location_dirty());
    assert!(!take_external_foreground_zorder_dirty());
}

#[test]
fn three_monitor_menubar_origins_abm_querypos_restore_and_abn_poschanged_short_circuit() {
    use std::ffi::c_void;
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::UI::Shell::ABE_TOP;

    // 1. Left [-1920, 0, 0, 1080], Right Primary [0, 0, 2560, 1440], Bottom [0, 1440, 2560, 2880]:
    //    MenuBar creation coordinates MUST preserve exact negative-X and stacked-Y origins (zero `.max(0)`).
    let left_mb = compute_shell_layout((-1920, 0), (1920, 1080), 1.0);
    let primary_mb = compute_shell_layout((0, 0), (2560, 1440), 1.5);
    let bottom_mb = compute_shell_layout((0, 1440), (2560, 1440), 1.0);
    assert_eq!(left_mb.menubar_pos_px, (-1920, 0));
    assert_eq!(primary_mb.menubar_pos_px, (0, 0));
    assert_eq!(bottom_mb.menubar_pos_px, (0, 1440));

    // 2. `ABM_QUERYPOS` -> forced `abd.rc = bar_rect` -> `ABM_SETPOS`:
    //    Simulate Explorer corrupting negative-X `left = -1920` to `0` and bottom stacked `top = 1440` to `0`.
    let left_bar = RECT {
        left: -1920,
        top: 0,
        right: 0,
        bottom: 28,
    };
    let mut setpos_seen_left = RECT::default();
    let final_left = apply_abm_query_and_setpos_with(
        HWND(0xA002 as *mut c_void),
        WM_MENUBAR_APPBAR_CALLBACK,
        left_bar,
        |abd| {
            abd.rc = RECT {
                left: 0,
                top: 0,
                right: 2560,
                bottom: 28,
            };
        },
        |abd| {
            setpos_seen_left = abd.rc;
        },
    );
    assert_eq!(setpos_seen_left, left_bar);
    assert_eq!(final_left.rc, left_bar);
    assert_eq!(final_left.uEdge, ABE_TOP);

    let bottom_bar = RECT {
        left: 0,
        top: 1440,
        right: 2560,
        bottom: 1468,
    };
    let mut setpos_seen_bottom = RECT::default();
    let _ = apply_abm_query_and_setpos_with(
        HWND(0xA003 as *mut c_void),
        WM_MENUBAR_APPBAR_CALLBACK,
        bottom_bar,
        |abd| {
            abd.rc = RECT::default();
        },
        |abd| {
            setpos_seen_bottom = abd.rc;
        },
    );
    assert_eq!(setpos_seen_bottom, bottom_bar);

    // 3. `ABN_POSCHANGED` idempotent equality short-circuit + re-entrancy lock + max 1 retry per epoch.
    let mut abn_guard = AbnPosChangedGuard::default();
    assert_eq!(
        abn_guard.decide(HMON_LEFT_SECONDARY, 1, 28, 0, 28, false),
        AbnPosChangedDecision::ShortCircuitAlreadyAligned
    );
    assert_eq!(
        abn_guard.decide(HMON_LEFT_SECONDARY, 1, 0, 0, 28, true),
        AbnPosChangedDecision::BlockedReentrancy
    );
    assert_eq!(
        abn_guard.decide(HMON_LEFT_SECONDARY, 1, 0, 0, 28, false),
        AbnPosChangedDecision::RetryOnce
    );
    for _ in 0..50 {
        assert_eq!(
            abn_guard.decide(HMON_LEFT_SECONDARY, 1, 0, 0, 28, false),
            AbnPosChangedDecision::CappedMaxOncePerEpoch
        );
    }
    // New topology epoch resets budget cleanly.
    abn_guard.reset_for_epoch(2);
    assert_eq!(
        abn_guard.decide(HMON_LEFT_SECONDARY, 2, 0, 0, 28, false),
        AbnPosChangedDecision::RetryOnce
    );
}

#[test]
fn preexisting_zoomed_on_stacked_seam_aligns_once_and_fullscreen_blocks_abn_workarea_mutation() {
    use windows::Win32::UI::WindowsAndMessaging::{WS_CAPTION, WS_MAXIMIZE};

    let (right_primary, _, _) = real_three_monitor_descriptors();
    let rt = build_test_runtime(right_primary);

    // 1. Stacked bottom secondary [0, 1440, 2560, 2880] before setup has `pre_setup_work_top = 1440`.
    //    After silent `SPI_SETWORKAREA(flags = 0)` sets kernel `rcWork.top = 1468`, a pre-existing
    //    `Win+Up` maximized window still has `ext = [0, 1440, 2560, 2880]` and `raw = [-8, 1432, 2568, 2888]`.
    //    Step 4 MUST evaluate against `pre_setup_work_top = 1440` so it aligns once via `SetWindowPlacement`
    //    instead of misclassifying as `TrueFullscreen`, while a real `F11` window (`raw.top = 1440`) stays protected!
    let bottom_mon = (0, 1440, 2560, 2880);
    let zoomed_style = WS_CAPTION.0 | WS_MAXIMIZE.0;
    assert!(
        !is_preexisting_zoomed_true_fullscreen_after_workarea_setup(
            false,
            bottom_mon,
            Some((-8, 1432, 2568, 2888)),
            bottom_mon,
            1440,
            28,
            true,
            zoomed_style,
        ),
        "pre-existing Win+Up maximized window on stacked bottom secondary must NOT be misclassified as TrueFullscreen after silent SPI_SETWORKAREA"
    );
    assert!(
        is_preexisting_zoomed_true_fullscreen_after_workarea_setup(
            false,
            bottom_mon,
            Some(bottom_mon),
            bottom_mon,
            1440,
            28,
            true,
            zoomed_style,
        ),
        "pre-existing F11 fullscreen window (raw == mon) on stacked bottom secondary MUST remain TrueFullscreen (0 mutations)"
    );

    // 2. D3D exclusive fullscreen (`QUNS_RUNNING_D3D_FULL_SCREEN`) ALWAYS wins even on frame-0
    //    unreserved workarea (`work_top == mon_top`) with captioned zoomed bits.
    assert!(is_true_fullscreen_window_on_monitor(
        true,
        (0, 0, 2560, 1440),
        Some((-8, -8, 2568, 1448)),
        (0, 0, 2560, 1440),
        0,
        42,
        true,
        zoomed_style,
    ));

    // 3. Iron Law 2: `set_appbar_fullscreen_monitors` & `ShellRuntime::update_single_monitor_window_mode`
    //    track fullscreen displays, and `ABN_POSCHANGED` during fullscreen returns
    //    `SuppressedTrueFullscreen` without consuming the 1-retry budget!
    rt.update_single_monitor_window_mode(
        HMON_BOTTOM_SECONDARY,
        MonitorWindowMode::BorderlessFullscreen,
    );
    assert!(rt.is_monitor_fullscreen(HMON_BOTTOM_SECONDARY));
    set_appbar_fullscreen_monitors(&[HMON_BOTTOM_SECONDARY]);
    assert!(is_appbar_monitor_fullscreen(HMON_BOTTOM_SECONDARY));
    let mut abn_guard = AbnPosChangedGuard::default();
    assert_eq!(
        abn_guard.decide_with_fullscreen(HMON_BOTTOM_SECONDARY, 5, 1440, 1440, 28, false, true),
        AbnPosChangedDecision::SuppressedTrueFullscreen
    );
    // Exiting fullscreen leaves the 1-retry budget for epoch 5 intact.
    rt.update_single_monitor_window_mode(HMON_BOTTOM_SECONDARY, MonitorWindowMode::NormalFloating);
    assert!(!rt.is_monitor_fullscreen(HMON_BOTTOM_SECONDARY));
    set_appbar_fullscreen_monitors(&[]);
    assert!(!is_appbar_monitor_fullscreen(HMON_BOTTOM_SECONDARY));
    assert_eq!(
        abn_guard.decide_with_fullscreen(HMON_BOTTOM_SECONDARY, 5, 1440, 1440, 28, false, false),
        AbnPosChangedDecision::RetryOnce
    );
}

#[test]
fn foreground_location_tracker_detects_cross_monitor_jump_without_idle_enum_windows() {
    let mut tracker = ForegroundLocationTracker::new();
    tracker.seed_focus_monitor(HMON_RIGHT_PRIMARY);

    // Same-monitor F11 toggle -> `SingleMonitor` (0 EnumWindows).
    assert_eq!(
        tracker.on_probe(
            0xBEEF_0001,
            HMON_RIGHT_PRIMARY,
            MonitorWindowMode::BorderlessFullscreen
        ),
        ForegroundLocationUpdate::SingleMonitor {
            hmonitor: HMON_RIGHT_PRIMARY,
            mode: MonitorWindowMode::BorderlessFullscreen,
        }
    );

    // `Win + Shift + Left` moves the same foreground HWND onto Left Secondary without firing
    // `EVENT_SYSTEM_FOREGROUND` or `EVENT_SYSTEM_MOVESIZEEND` -> must report `RelocatedAcrossMonitors`
    // so `HMON_RIGHT_PRIMARY` refreshes back to `NormalFloating` instead of staying stuck hidden!
    assert_eq!(
        tracker.on_probe(
            0xBEEF_0001,
            HMON_LEFT_SECONDARY,
            MonitorWindowMode::BorderlessFullscreen
        ),
        ForegroundLocationUpdate::RelocatedAcrossMonitors {
            vacated_hmonitor: HMON_RIGHT_PRIMARY,
            new_hmonitor: HMON_LEFT_SECONDARY,
            new_mode: MonitorWindowMode::BorderlessFullscreen,
        }
    );

    // Subsequent F11 exit on Left Secondary -> `SingleMonitor` again.
    assert_eq!(
        tracker.on_probe(
            0xBEEF_0001,
            HMON_LEFT_SECONDARY,
            MonitorWindowMode::Win11MaximizedOrBottomSnap
        ),
        ForegroundLocationUpdate::SingleMonitor {
            hmonitor: HMON_LEFT_SECONDARY,
            mode: MonitorWindowMode::Win11MaximizedOrBottomSnap,
        }
    );
}

#[test]
fn workarea_setup_coalesces_trailing_display_change_rolls_back_aborted_sig_and_joins_stop() {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    let (right_primary, left_secondary, bottom_secondary) = real_three_monitor_descriptors();
    let rt = build_test_runtime(right_primary);
    let _ = rt.refresh_monitor_topology(vec![right_primary, left_secondary]);
    rt.set_menubar_hwnd(0xA001);
    let sec_app_l = App::new(AppSpec::new(
        "SecL",
        (1920.0, 28.0),
        MenuBarState::default,
        menubar_view,
    ));
    let sec_app_b = App::new(AppSpec::new(
        "SecB",
        (1920.0, 28.0),
        MenuBarState::default,
        menubar_view,
    ));
    rt.register_secondary_menubar_handle(
        HMON_LEFT_SECONDARY,
        sec_app_l.handle(),
        Arc::new(|| {}),
        0xA002,
    );

    let session_stop = Arc::new(AtomicBool::new(false));
    rt.set_workarea_stop_flag(Arc::clone(&session_stop));
    rt.set_enforce_menubar_workarea(true);
    rt.mark_post_frame0_handoff_done();

    let runs = Arc::new(AtomicUsize::new(0));
    let fail_first_three_mon = Arc::new(AtomicBool::new(true));
    let observed_epochs = Arc::new(Mutex::new(Vec::<(u64, usize, bool)>::new()));
    let rt_in_runner = Arc::clone(&rt);

    let make_runner = || {
        let runs_c = Arc::clone(&runs);
        let fail_c = Arc::clone(&fail_first_three_mon);
        let epochs_c = Arc::clone(&observed_epochs);
        let rt_c = Arc::clone(&rt_in_runner);
        let sec_b_handle = sec_app_b.handle();
        move |epoch: u64,
              mb_hwnds: &[(isize, isize)],
              _dip: u32,
              _hide_trays: bool,
              stop_opt: Option<&AtomicBool>| {
            // Even when caller passed `stop_flag = None` (like secondary `on_created`), the worker
            // MUST inherit `session_stop` from `ShellRuntime`!
            assert!(
                stop_opt.is_some(),
                "worker must inherit session stop_flag even when caller passed None"
            );
            let idx = runs_c.fetch_add(1, Ordering::SeqCst) + 1;
            if idx == 1 {
                // Simulate `WM_DISPLAYCHANGE` attaching the 3rd stacked monitor while epoch 1 is
                // running AND firing `request_workarea_setup_with_runner(None, ...)` mid-flight.
                let _ = rt_c.refresh_monitor_topology(vec![
                    right_primary,
                    left_secondary,
                    bottom_secondary,
                ]);
                rt_c.register_secondary_menubar_handle(
                    HMON_BOTTOM_SECONDARY,
                    sec_b_handle.clone(),
                    Arc::new(|| {}),
                    0xA003,
                );
                rt_c.workarea_setup_dirty.store(true, Ordering::SeqCst);
            }
            let abort_this = mb_hwnds.len() == 3 && fail_c.swap(false, Ordering::SeqCst);
            epochs_c
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push((epoch, mb_hwnds.len(), abort_this));
            shell_win32::SetupMonitorWorkAreasReport {
                topology_epoch: epoch,
                aborted: abort_this,
                registered_appbars: if abort_this { 0 } else { mb_hwnds.len() },
                ..Default::default()
            }
        }
    };

    // 1. Trigger with `None` stop_flag: runs 2-monitor setup (epoch 1), catches trailing 3-monitor
    //    `WM_DISPLAYCHANGE` (epoch 2, simulated `aborted = true` -> rolls back `last_applied_workarea_sig`).
    rt.request_workarea_setup_with_runner(None, true, make_runner());
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline && runs.load(Ordering::SeqCst) < 2 {
        std::thread::sleep(Duration::from_millis(5));
    }
    while Instant::now() < deadline && rt.workarea_setup_in_flight.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(runs.load(Ordering::SeqCst), 2);

    // 2. Because epoch 2 reported `aborted = true`, `last_applied_workarea_sig` rolled back, so a
    //    retry for the 3-monitor topology succeeds (epoch 3), and subsequent duplicate calls for
    //    the same 3-monitor topology no-op with 0 additional runs!
    rt.request_workarea_setup_with_runner(None, true, make_runner());
    let deadline2 = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline2 && runs.load(Ordering::SeqCst) < 3 {
        std::thread::sleep(Duration::from_millis(5));
    }
    while Instant::now() < deadline2 && rt.workarea_setup_in_flight.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(runs.load(Ordering::SeqCst), 3);
    for _ in 0..20 {
        rt.request_workarea_setup_with_runner(None, true, make_runner());
    }
    assert_eq!(
        runs.load(Ordering::SeqCst),
        3,
        "identical completed topology signature must short-circuit with 0 runs"
    );

    let log = observed_epochs.lock().unwrap_or_else(|e| e.into_inner()).clone();
    assert_eq!(log, vec![(1, 2, false), (2, 3, true), (3, 3, false)]);

    // 3. `stop_and_join_workarea_setup()` trips `session_stop`, joins worker, and blocks new runs.
    rt.stop_and_join_workarea_setup();
    assert!(session_stop.load(Ordering::Acquire));
    let _ = rt.refresh_monitor_topology(vec![right_primary]);
    rt.request_workarea_setup_with_runner(None, true, make_runner());
    assert_eq!(runs.load(Ordering::SeqCst), 3);
}

#[test]
fn home_indicator_cross_monitor_recall_from_left_to_right_primary_zero_bleed() {
    use shell_win32::{
        HomeIndicatorMoveInput, HomeIndicatorWakeDecision, HomeIndicatorWakeMachine,
        compute_home_indicator_geometry,
    };

    let (right_primary, left_secondary, bottom_secondary) = real_three_monitor_descriptors();
    let topology =
        MonitorTopology::from_descriptors(vec![right_primary, left_secondary, bottom_secondary]);

    let rp_geom = compute_home_indicator_geometry(&right_primary, &topology);
    let ls_geom = compute_home_indicator_geometry(&left_secondary, &topology);
    let bs_geom = compute_home_indicator_geometry(&bottom_secondary, &topology);

    // 1. Strict 0 px bottom hard-wall & negative-X left-monitor centering across all 3 displays.
    assert_eq!(rp_geom.window_rect_px.bottom, 1440);
    assert_eq!(rp_geom.pill_hit_screen_rect_px.bottom, 1440);
    assert!(
        rp_geom.pill_hit_screen_rect_px.bottom <= bottom_secondary.metrics.origin_phys.1,
        "right primary pill hit rect must not bleed into bottom secondary [1440..2520]"
    );
    assert!(rp_geom.has_covered_bottom_seam);

    assert_eq!(ls_geom.window_rect_px.bottom, 1080);
    assert_eq!(ls_geom.pill_hit_screen_rect_px.bottom, 1080);
    assert!(ls_geom.pill_hit_screen_rect_px.left < 0 && ls_geom.pill_hit_screen_rect_px.right <= 0);
    let ls_center =
        (ls_geom.pill_hit_screen_rect_px.left + ls_geom.pill_hit_screen_rect_px.right) / 2;
    assert!((ls_center - (-960)).abs() <= 1);
    assert!(!ls_geom.has_covered_bottom_seam);

    assert_eq!(bs_geom.window_rect_px.bottom, 2520);
    assert_eq!(bs_geom.pill_hit_screen_rect_px.bottom, 2520);
    assert!(!bs_geom.has_covered_bottom_seam);

    // 2. Park singleton Dock on left secondary, then touch right primary pill via pure WM_MOUSEMOVE.
    let rt = build_test_runtime(right_primary);
    rt.refresh_monitor_topology(vec![right_primary, left_secondary, bottom_secondary]);
    let left_layout = compute_monitor_shell_layout(
        left_secondary.metrics,
        8,
        DockLayoutConfig::default(),
    );
    rt.update_active_dock_layout(HMON_LEFT_SECONDARY, left_layout);
    assert_eq!(rt.active_dock_monitor(), HMON_LEFT_SECONDARY);

    let mut migration_ctrl = DockMigrationController::new(HMON_LEFT_SECONDARY);
    let mut wake_machine = HomeIndicatorWakeMachine::new();

    // Normal remote/touch approach inside right primary pill at (1280, 1434) with 0 WM_INPUT.
    let wake_decision = wake_machine.on_mouse_move(HomeIndicatorMoveInput {
        now_ms: 1000,
        cursor_px: (1280, 1434),
        monitor_bottom_px: 1440,
        dpi_scale: rp_geom.dpi_scale,
        covered_bottom_seam: rp_geom.has_covered_bottom_seam,
        left_button_down: false,
        immersive_hidden: false,
        vertical_speed_override_dip_per_sec: Some(180.0),
    });
    assert_eq!(wake_decision, HomeIndicatorWakeDecision::WakeNow);

    rt.request_home_indicator_dock_wake(HMON_RIGHT_PRIMARY, 1000);
    let req = rt
        .take_pending_home_indicator_dock_wake()
        .expect("cross-monitor Home Indicator wake request queued");
    assert_eq!(req.monitor_id, HMON_RIGHT_PRIMARY);

    migration_ctrl.set_active_dock_monitor(req.monitor_id);
    let right_layout = compute_monitor_shell_layout(
        right_primary.metrics,
        8,
        DockLayoutConfig::default(),
    );
    rt.update_active_dock_layout(HMON_RIGHT_PRIMARY, right_layout);

    assert_eq!(migration_ctrl.active_dock_monitor(), HMON_RIGHT_PRIMARY);
    assert!(!migration_ctrl.is_migrating());
    assert_eq!(rt.active_dock_monitor(), HMON_RIGHT_PRIMARY);

    let (_rx, ry, _rw, rh) = rt
        .current_dock_layout()
        .dock_hwnd_target_rect_px()
        .expect("right primary Dock target rect");
    assert_eq!(ry + rh, 1440);

    // 3. Fast vertical fling downward across covered seam (1600 DIP/s -> crosses below 1440 by t=16ms)
    //    must suppress Dock wakeup.
    let mut fling_machine = HomeIndicatorWakeMachine::new();
    let d0 = fling_machine.on_mouse_move(HomeIndicatorMoveInput {
        now_ms: 2000,
        cursor_px: (1280, 1434),
        monitor_bottom_px: 1440,
        dpi_scale: rp_geom.dpi_scale,
        covered_bottom_seam: true,
        left_button_down: false,
        immersive_hidden: false,
        vertical_speed_override_dip_per_sec: Some(1600.0),
    });
    assert!(matches!(d0, HomeIndicatorWakeDecision::PendingRecheck { .. }));
    let d1 = fling_machine.evaluate_recheck(2016, Some((1280, 1455)), 1440, false, false);
    assert_eq!(d1, HomeIndicatorWakeDecision::CancelledPassThrough);
}

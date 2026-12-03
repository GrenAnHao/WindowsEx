//! Three-monitor topology & negative-coordinate regression suite (Modules 1.3, 2.1, 2.3, 5.1/5.2).
//!
//! Real-world reproduction layout:
//! - Right primary:    `[0, 0, 2560, 1440]`     @ 150% DPI (`144 dpi`, `scale = 1.5`, `is_primary = true`)
//! - Left secondary:   `[-1920, 0, 0, 1080]`    @ 100% DPI (`96 dpi`,  `scale = 1.0`, `is_primary = false`)
//! - Bottom secondary: `[0, 1440, 1920, 2520]`  @ 100% DPI (`96 dpi`,  `scale = 1.0`, `is_primary = false`)

use shell_win32::dpi::{
    DisplayDescriptor, LogicalDip, MonitorMetrics, PhysicalPx, ThreadDpiAwarenessGuard,
    clamp_f32_safe, clamp_i32_safe, enable_process_per_monitor_dpi_v2,
    is_current_thread_per_monitor_dpi_v2, unpack_signed_lparam_xy,
    with_per_monitor_dpi_awareness_v2,
};
use shell_win32::interaction::{
    COVERED_SEAM_STRIP_DIP, CoveredSeamMotion, CoveredSeamRecallConfig, EdgeSummonChannel,
    EdgeSummonConfig, EdgeSummonGate, EdgeSummonInput, EdgeSummonScenario, EdgeSummonSeamInput,
    SEAM_PASSTHROUGH_MIN_VY_DIP_PER_SEC, SEAM_RECALL_DWELL_MS, SEAM_RECALL_MAX_ABS_VX_DIP_PER_SEC,
    SEAM_RECALL_MAX_ABS_VY_DIP_PER_SEC, classify_covered_seam_motion,
    compute_cursor_velocity_dip_per_sec, compute_expanded_dock_keep_open_rect_px,
    is_cursor_at_bottom_wake_edge, is_cursor_at_top_wake_edge, is_cursor_in_covered_seam_band,
};
use shell_win32::monitor_topology::{
    BottomEdgeKind, DockEdge, DockMigrationAction, DockMigrationConfig, DockMigrationController,
    DockMigrationInput, DockMigrationPhase, MonitorTopology,
};

struct ThreeMonitorFixture {
    topology: MonitorTopology,
    right_primary: DisplayDescriptor,
    left_secondary: DisplayDescriptor,
    bottom_secondary: DisplayDescriptor,
}

fn build_three_monitor_fixture() -> ThreeMonitorFixture {
    let right_primary = DisplayDescriptor::from_raw(0x1001, 0, 0, 2560, 1440, 144, true);
    let left_secondary = DisplayDescriptor::from_raw(0x2002, -1920, 0, 0, 1080, 96, false);
    let bottom_secondary = DisplayDescriptor::from_raw(0x3003, 0, 1440, 1920, 2520, 96, false);
    // Intentionally pass out-of-order descriptors to verify deterministic primary-first sorting.
    let topology = MonitorTopology::from_descriptors(vec![
        bottom_secondary,
        left_secondary,
        right_primary,
    ]);
    ThreeMonitorFixture {
        topology,
        right_primary,
        left_secondary,
        bottom_secondary,
    }
}

fn mig_input<'a>(
    now_ms: u64,
    cursor_px: Option<(i32, i32)>,
    raw_mouse_dy_px: i32,
) -> DockMigrationInput<'a> {
    DockMigrationInput {
        now_ms,
        cursor_px,
        raw_mouse_dy_px,
        raw_mouse_is_absolute: false,
        mouse_button_down: false,
        window_movesize_active: false,
        dock_currently_visible: true,
        fullscreen_monitors: &[],
    }
}

#[test]
fn sacred_primary_anchoring_on_init_refresh_and_hot_unplug() {
    let fx = build_three_monitor_fixture();
    let cfg = DockMigrationConfig::default();

    // Verify bottom-edge classification across the 3-monitor topology:
    // - Right primary [0..1920) is covered by bottom secondary; [1920..2560) is exposed overhang.
    assert_eq!(
        fx.topology
            .classify_bottom_edge(fx.right_primary.hmonitor, 800),
        BottomEdgeKind::CoveredVerticalSeam {
            lower_hmonitor: fx.bottom_secondary.hmonitor,
        }
    );
    assert!(!fx.topology.is_exposed_bottom_edge(fx.right_primary.hmonitor, 800));
    assert!(fx.topology.is_covered_bottom_seam(fx.right_primary.hmonitor, 800));
    assert!(fx.topology.is_exposed_bottom_edge(fx.right_primary.hmonitor, 1920));
    assert!(fx.topology.is_exposed_bottom_edge(fx.right_primary.hmonitor, 2559));
    // - Left secondary [-1920..0) is 100% exposed.
    assert!(fx.topology.is_exposed_bottom_edge(fx.left_secondary.hmonitor, -1920));
    assert!(fx.topology.is_exposed_bottom_edge(fx.left_secondary.hmonitor, -960));
    assert!(fx.topology.is_exposed_bottom_edge(fx.left_secondary.hmonitor, -1));
    // - Bottom secondary [0..1920) bottom edge is 100% exposed.
    assert!(fx.topology.is_exposed_bottom_edge(fx.bottom_secondary.hmonitor, 960));

    // 1. Startup initial Dock resolution MUST anchor to MONITORINFOF_PRIMARY (right_primary),
    //    never sinking to bottom_secondary even though bottom_secondary sits underneath primary.
    assert_eq!(
        fx.topology
            .resolve_initial_dock_monitor(DockEdge::Bottom, true)
            .map(|d| d.hmonitor),
        Some(fx.right_primary.hmonitor)
    );
    assert_eq!(
        fx.topology
            .resolve_active_dock_monitor(0, DockEdge::Bottom, true)
            .map(|d| d.hmonitor),
        Some(fx.right_primary.hmonitor)
    );

    // 2. Even if bottom_secondary covers 100% of primary's width (zero overhang), startup &
    //    refresh MUST still lock strictly to primary!
    let full_width_bottom = DisplayDescriptor::from_raw(0x3099, 0, 1440, 2560, 2880, 96, false);
    let fully_covered_topo =
        MonitorTopology::from_descriptors(vec![full_width_bottom, fx.right_primary]);
    assert!(!fully_covered_topo.is_exposed_bottom_edge(fx.right_primary.hmonitor, 0));
    assert!(!fully_covered_topo.is_exposed_bottom_edge(fx.right_primary.hmonitor, 1280));
    assert!(!fully_covered_topo.is_exposed_bottom_edge(fx.right_primary.hmonitor, 2559));
    assert_eq!(
        fully_covered_topo
            .resolve_initial_dock_monitor(DockEdge::Bottom, true)
            .map(|d| d.hmonitor),
        Some(fx.right_primary.hmonitor)
    );
    assert_eq!(
        fully_covered_topo
            .resolve_active_dock_monitor(fx.right_primary.hmonitor, DockEdge::Bottom, true)
            .map(|d| d.hmonitor),
        Some(fx.right_primary.hmonitor)
    );

    // 3. Starting controller at 0 -> topology change locks to right_primary; subsequent refreshes
    //    (e.g., WM_DISPLAYCHANGE adding/re-enumerating bottom_secondary) keep right_primary steady.
    let mut ctrl = DockMigrationController::new(0);
    let init_acts = ctrl.on_topology_changed(&fx.topology, &cfg);
    assert_eq!(ctrl.active_dock_monitor(), fx.right_primary.hmonitor);
    assert!(matches!(
        init_acts.as_slice(),
        [
            DockMigrationAction::CloseTransientOverlays,
            DockMigrationAction::RepositionToMonitor { target, animate_present: false, .. }
        ] if target.hmonitor == fx.right_primary.hmonitor
    ));

    let refresh_acts = ctrl.on_topology_changed(&fx.topology, &cfg);
    assert!(refresh_acts.is_empty(), "refresh must never evict primary");
    assert_eq!(ctrl.active_dock_monitor(), fx.right_primary.hmonitor);

    // 4. Hot-unplugging left_secondary while Dock is on left_secondary snaps immediately back to
    //    right_primary (never bottom_secondary).
    let mut unplug_ctrl = DockMigrationController::new(fx.left_secondary.hmonitor);
    let two_mon_without_left =
        MonitorTopology::from_descriptors(vec![fx.bottom_secondary, fx.right_primary]);
    let unplug_acts = unplug_ctrl.on_topology_changed(&two_mon_without_left, &cfg);
    assert_eq!(unplug_ctrl.active_dock_monitor(), fx.right_primary.hmonitor);
    assert_eq!(
        unplug_acts,
        vec![
            DockMigrationAction::CloseTransientOverlays,
            DockMigrationAction::RepositionToMonitor {
                target: fx.right_primary,
                animate_present: false,
                present_duration_ms: 0,
                reduce_motion: true,
            }
        ]
    );
}

#[test]
fn fast_downward_seam_crossing_above_100_dip_s_stays_silent_and_never_sinks() {
    let fx = build_three_monitor_fixture();
    let cfg = DockMigrationConfig::default();

    assert_eq!(COVERED_SEAM_STRIP_DIP, 5.0);
    assert_eq!(SEAM_PASSTHROUGH_MIN_VY_DIP_PER_SEC, 100.0);
    assert_eq!(SEAM_RECALL_MAX_ABS_VY_DIP_PER_SEC, 75.0);
    assert_eq!(SEAM_RECALL_MAX_ABS_VX_DIP_PER_SEC, 320.0);
    assert_eq!(SEAM_RECALL_DWELL_MS, 220);

    // Pure classifier sanity:
    assert_eq!(
        classify_covered_seam_motion(0.0, 100.1),
        CoveredSeamMotion::FastDownwardPassthrough
    );
    assert_eq!(
        classify_covered_seam_motion(0.0, 250.0),
        CoveredSeamMotion::FastDownwardPassthrough
    );
    assert_eq!(
        classify_covered_seam_motion(320.0, 75.0),
        CoveredSeamMotion::DeliberateSlowHover
    );
    assert_eq!(
        classify_covered_seam_motion(-320.0, -75.0),
        CoveredSeamMotion::DeliberateSlowHover
    );
    assert_eq!(
        classify_covered_seam_motion(0.0, 80.0),
        CoveredSeamMotion::RejectedSpeed
    );
    assert_eq!(
        classify_covered_seam_motion(321.0, 0.0),
        CoveredSeamMotion::RejectedSpeed
    );
    assert_eq!(
        classify_covered_seam_motion(0.0, -76.0),
        CoveredSeamMotion::RejectedSpeed
    );

    // Case A: Dock is on right_primary. Cursor crosses y = 1440 downward into bottom_secondary
    //         at vy > 100 DIP/s -> Dock stays on right_primary (zero migration / zero sink).
    let mut ctrl_primary = DockMigrationController::new(fx.right_primary.hmonitor);
    // At scale 1.5, +6 px per 20 ms => 4.0 DIP / 0.020 s = 200 DIP/s (> 100 DIP/s).
    let crossing_samples = [
        (1000_u64, (800, 1420), 6),
        (1020, (800, 1426), 6),
        (1040, (800, 1432), 6),
        (1060, (800, 1438), 6),
        (1080, (800, 1444), 6),
        (1100, (800, 1450), 6),
        (1350, (800, 1500), 0),
    ];
    for (t, pt, dy) in crossing_samples {
        let acts = ctrl_primary.tick(&fx.topology, &cfg, mig_input(t, Some(pt), dy));
        assert!(
            acts.is_empty(),
            "fast downward crossing at t={t}, pt={pt:?} must stay silent, got {acts:?}"
        );
        assert_eq!(ctrl_primary.active_dock_monitor(), fx.right_primary.hmonitor);
    }

    // Case B: Dock is on left_secondary. Cursor rapidly passes downward across right_primary's
    //         covered seam y = 1440 at vy = 150 DIP/s (> 100 DIP/s) -> must NOT recall to primary
    //         and must NOT sink to bottom_secondary!
    let mut ctrl_left = DockMigrationController::new(fx.left_secondary.hmonitor);
    // At scale 1.5, +4.5 px -> +5 px per 20 ms => 3.333 DIP / 0.020 s = 166.7 DIP/s (> 100 DIP/s).
    for (t, pt, dy) in [
        (2000_u64, (800, 1428), 5),
        (2020, (800, 1433), 5),
        (2040, (800, 1438), 5),
        (2060, (800, 1443), 5),
        (2080, (800, 1448), 5),
    ] {
        let acts = ctrl_left.tick(&fx.topology, &cfg, mig_input(t, Some(pt), dy));
        assert!(
            acts.is_empty(),
            "fast pass-through across covered seam at t={t}, pt={pt:?} must stay silent: {acts:?}"
        );
        assert_eq!(ctrl_left.active_dock_monitor(), fx.left_secondary.hmonitor);
    }

    // Case C: Same-monitor hidden Dock on right_primary (`EdgeSummonGate::update_with_seam`):
    //         fast downward crossing (vy > 100 DIP/s) across covered seam y = 1438 MUST NOT wake
    //         a hidden primary Dock even with large raw_mouse_dy_px.
    let edge_cfg = EdgeSummonConfig::default();
    let seam_cfg = CoveredSeamRecallConfig::default();
    let mut gate = EdgeSummonGate::new();
    for t in [3000_u64, 3020, 3040, 3250] {
        let res = gate.update_with_seam(
            &edge_cfg,
            &seam_cfg,
            EdgeSummonSeamInput {
                base: EdgeSummonInput {
                    now_ms: t,
                    scenario: EdgeSummonScenario::AutoHideOrDodge,
                    at_bottom_edge: true,
                    exposed_bottom_edge: false,
                    mouse_button_down: false,
                    window_movesize_active: false,
                    horizontal_speed_dip_per_sec: 10.0,
                    raw_mouse_dy_px: 40,
                    raw_mouse_is_absolute: false,
                    dpi_scale: 1.5,
                },
                in_covered_seam_band: true,
                vertical_speed_dip_per_sec: 140.0, // > 100 DIP/s pass-through
            },
        );
        assert!(
            !res.triggered && res.blocked_by_guard,
            "hidden primary Dock must stay silent on fast downward seam crossing at t={t}: {res:?}"
        );
    }
}

#[test]
fn left_secondary_negative_x_bottom_edge_triggers_full_retract_reposition_present_cycle() {
    let fx = build_three_monitor_fixture();
    let cfg = DockMigrationConfig::default();
    let mut ctrl = DockMigrationController::new(fx.right_primary.hmonitor);

    // Cursor sits at left secondary bottom edge `(-960, 1079)`.
    let pt = (-960, 1079);
    assert_eq!(
        fx.topology.monitor_at_point(pt.0, pt.1).map(|m| m.hmonitor),
        Some(fx.left_secondary.hmonitor)
    );
    assert!(fx.topology.is_exposed_bottom_edge(fx.left_secondary.hmonitor, pt.0));

    // Dwell 0..199 ms -> still idle.
    assert!(
        ctrl.tick(&fx.topology, &cfg, mig_input(1000, Some(pt), 0))
            .is_empty()
    );
    assert!(
        ctrl.tick(&fx.topology, &cfg, mig_input(1199, Some(pt), 0))
            .is_empty()
    );
    assert_eq!(ctrl.phase(), DockMigrationPhase::Idle);

    // At 200 ms -> CloseTransientOverlays + BeginRetractOld (95 ms).
    let retract_acts = ctrl.tick(&fx.topology, &cfg, mig_input(1200, Some(pt), 0));
    assert_eq!(
        retract_acts,
        vec![
            DockMigrationAction::CloseTransientOverlays,
            DockMigrationAction::BeginRetractOld {
                from_hmonitor: fx.right_primary.hmonitor,
                to_hmonitor: fx.left_secondary.hmonitor,
                duration_ms: cfg.retract_ms,
            }
        ]
    );
    assert!(matches!(
        ctrl.phase(),
        DockMigrationPhase::RetractOld {
            from_hmonitor,
            to_hmonitor,
            ..
        } if from_hmonitor == fx.right_primary.hmonitor
            && to_hmonitor == fx.left_secondary.hmonitor
    ));
    // Active monitor remains right_primary until retract settles.
    assert_eq!(ctrl.active_dock_monitor(), fx.right_primary.hmonitor);

    // At 1200 + 94 ms -> still retracting.
    assert!(
        ctrl.tick(&fx.topology, &cfg, mig_input(1200 + cfg.retract_ms - 1, Some(pt), 0))
            .is_empty()
    );

    // At 1200 + 95 ms -> RepositionToMonitor(left_secondary, origin=(-1920,0), scale=1.0).
    let repo_t = 1200 + cfg.retract_ms;
    let repo_acts = ctrl.tick(&fx.topology, &cfg, mig_input(repo_t, Some(pt), 0));
    assert_eq!(
        repo_acts,
        vec![DockMigrationAction::RepositionToMonitor {
            target: fx.left_secondary,
            animate_present: true,
            present_duration_ms: cfg.present_ms,
            reduce_motion: false,
        }]
    );
    assert_eq!(ctrl.active_dock_monitor(), fx.left_secondary.hmonitor);
    assert_eq!(fx.left_secondary.metrics.origin_phys, (-1920, 0));
    assert_eq!(fx.left_secondary.metrics.size_phys, (1920, 1080));
    assert!(matches!(
        ctrl.phase(),
        DockMigrationPhase::PresentNew { hmonitor, .. } if hmonitor == fx.left_secondary.hmonitor
    ));

    // At repo_t + present_ms -> FinishPresent -> Idle.
    let finish_t = repo_t + cfg.present_ms;
    let finish_acts = ctrl.tick(&fx.topology, &cfg, mig_input(finish_t, Some(pt), 0));
    assert_eq!(
        finish_acts,
        vec![DockMigrationAction::FinishPresent {
            hmonitor: fx.left_secondary.hmonitor,
        }]
    );
    assert_eq!(ctrl.phase(), DockMigrationPhase::Idle);
    assert!(!ctrl.is_migrating());
}

#[test]
fn covered_seam_deliberate_slow_hover_220ms_recalls_dock_from_left_to_right_primary() {
    let fx = build_three_monitor_fixture();
    let cfg = DockMigrationConfig::default();

    // Verify covered seam band geometry on right_primary @ 150% DPI:
    // 5 DIP * 1.5 = 7.5 -> 8 px => half-open [1432, 1440).
    assert!(!fx.topology.is_cursor_in_monitor_covered_seam(fx.right_primary.hmonitor, (800, 1431)));
    assert!(fx.topology.is_cursor_in_monitor_covered_seam(fx.right_primary.hmonitor, (800, 1432)));
    assert!(fx.topology.is_cursor_in_monitor_covered_seam(fx.right_primary.hmonitor, (800, 1438)));
    assert!(fx.topology.is_cursor_in_monitor_covered_seam(fx.right_primary.hmonitor, (800, 1439)));
    assert!(!fx.topology.is_cursor_in_monitor_covered_seam(fx.right_primary.hmonitor, (800, 1440)));
    // Overhanging segment x=2200 is exposed, NOT a covered seam.
    assert!(!fx.topology.is_cursor_in_monitor_covered_seam(fx.right_primary.hmonitor, (2200, 1438)));

    // 1. Dock currently on left_secondary; cursor moves to covered seam (800, 1438) with
    //    excessive vertical speed (|vy| > 75 DIP/s) -> MUST NOT trigger even after 220 ms.
    let mut ctrl_fast_vy = DockMigrationController::new(fx.left_secondary.hmonitor);
    // Move +3 px every 20 ms at 1.5x => 2.0 DIP / 0.020 s = 100.0 DIP/s (> 75 DIP/s).
    let mut t = 1000_u64;
    for step in 0..14 {
        let y = if step % 2 == 0 { 1435 } else { 1438 };
        let acts = ctrl_fast_vy.tick(&fx.topology, &cfg, mig_input(t, Some((800, y)), 0));
        assert!(acts.is_empty(), "oscillating |vy| = 100 DIP/s (> 75) must not recall");
        t += 20;
    }
    assert_eq!(ctrl_fast_vy.active_dock_monitor(), fx.left_secondary.hmonitor);

    // 2. Excessive horizontal speed (|vx| > 320 DIP/s) inside covered seam -> MUST NOT trigger.
    let mut ctrl_fast_vx = DockMigrationController::new(fx.left_secondary.hmonitor);
    // Move +12 px horizontally every 20 ms at 1.5x => 8.0 DIP / 0.020 s = 400 DIP/s (> 320 DIP/s).
    let mut x = 700;
    for step in 0..14 {
        let acts = ctrl_fast_vx.tick(
            &fx.topology,
            &cfg,
            mig_input(2000 + step * 20, Some((x, 1438)), 0),
        );
        assert!(acts.is_empty(), "|vx| = 400 DIP/s (> 320) inside covered seam must not recall");
        x += 12;
    }
    assert_eq!(ctrl_fast_vx.active_dock_monitor(), fx.left_secondary.hmonitor);

    // 3. Mouse button held down during slow hover on covered seam -> MUST NOT trigger.
    let mut ctrl_btn = DockMigrationController::new(fx.left_secondary.hmonitor);
    for ts in [3000_u64, 3110, 3250] {
        let acts = ctrl_btn.tick(
            &fx.topology,
            &cfg,
            DockMigrationInput {
                mouse_button_down: true,
                ..mig_input(ts, Some((800, 1438)), 0)
            },
        );
        assert!(acts.is_empty());
    }
    assert_eq!(ctrl_btn.active_dock_monitor(), fx.left_secondary.hmonitor);

    // 4. Deliberate slow hover (|vy| <= 75 DIP/s && |vx| <= 320 DIP/s, no button down) at
    //    (800, 1438): stays silent before 220 ms (including at 219 ms and even with raw_mouse_dy_px),
    //    and recalls cleanly back to right_primary at exactly 220 ms!
    let mut ctrl = DockMigrationController::new(fx.left_secondary.hmonitor);
    // Start at t=4000 inside covered seam band (800, 1436).
    assert!(
        ctrl.tick(&fx.topology, &cfg, mig_input(4000, Some((800, 1436)), 0))
            .is_empty()
    );
    // Gentle drift: +2 px in Y (+1.33 DIP) and +15 px in X (+10 DIP) over 100 ms =>
    // vy = 13.3 DIP/s (<= 75), vx = 100 DIP/s (<= 320). Even with raw_mouse_dy_px=40,
    // covered seam ignores Channel A overpush and waits for full 220 ms dwell.
    assert!(
        ctrl.tick(&fx.topology, &cfg, mig_input(4100, Some((815, 1438)), 40))
            .is_empty()
    );
    // At 219 ms -> NOT triggered yet.
    assert!(
        ctrl.tick(&fx.topology, &cfg, mig_input(4219, Some((815, 1438)), 0))
            .is_empty()
    );
    assert_eq!(ctrl.active_dock_monitor(), fx.left_secondary.hmonitor);

    // At exactly 220 ms -> triggers RetractOld -> RepositionToMonitor(right_primary) -> FinishPresent!
    let recall_start = ctrl.tick(&fx.topology, &cfg, mig_input(4220, Some((815, 1438)), 0));
    assert_eq!(
        recall_start,
        vec![
            DockMigrationAction::CloseTransientOverlays,
            DockMigrationAction::BeginRetractOld {
                from_hmonitor: fx.left_secondary.hmonitor,
                to_hmonitor: fx.right_primary.hmonitor,
                duration_ms: cfg.retract_ms,
            }
        ]
    );

    let repo_t = 4220 + cfg.retract_ms;
    let recall_repo = ctrl.tick(&fx.topology, &cfg, mig_input(repo_t, Some((815, 1438)), 0));
    assert_eq!(
        recall_repo,
        vec![DockMigrationAction::RepositionToMonitor {
            target: fx.right_primary,
            animate_present: true,
            present_duration_ms: cfg.present_ms,
            reduce_motion: false,
        }]
    );
    assert_eq!(ctrl.active_dock_monitor(), fx.right_primary.hmonitor);

    let recall_finish = ctrl.tick(
        &fx.topology,
        &cfg,
        mig_input(repo_t + cfg.present_ms, Some((815, 1438)), 0),
    );
    assert_eq!(
        recall_finish,
        vec![DockMigrationAction::FinishPresent {
            hmonitor: fx.right_primary.hmonitor,
        }]
    );
    assert_eq!(ctrl.phase(), DockMigrationPhase::Idle);

    // 5. Overhanging exposed segment of right_primary (x = 2200, y = 1439) still supports normal
    //    hard-edge 200 ms recall when Dock is on left_secondary.
    let mut ctrl_overhang = DockMigrationController::new(fx.left_secondary.hmonitor);
    assert!(
        ctrl_overhang
            .tick(&fx.topology, &cfg, mig_input(5000, Some((2200, 1439)), 0))
            .is_empty()
    );
    let overhang_acts = ctrl_overhang.tick(&fx.topology, &cfg, mig_input(5200, Some((2200, 1439)), 0));
    assert_eq!(
        overhang_acts,
        vec![
            DockMigrationAction::CloseTransientOverlays,
            DockMigrationAction::BeginRetractOld {
                from_hmonitor: fx.left_secondary.hmonitor,
                to_hmonitor: fx.right_primary.hmonitor,
                duration_ms: cfg.retract_ms,
            }
        ]
    );
}

#[test]
fn edge_summon_gate_seam_aware_wakes_hidden_primary_at_220ms_and_respects_fullscreen_delay() {
    let edge_cfg = EdgeSummonConfig::default();
    let seam_cfg = CoveredSeamRecallConfig::default();
    let mut gate = EdgeSummonGate::new();

    let slow_input = |now_ms: u64, scenario: EdgeSummonScenario| EdgeSummonSeamInput {
        base: EdgeSummonInput {
            now_ms,
            scenario,
            at_bottom_edge: false, // 5 DIP covered seam band extends above 2 DIP strip
            exposed_bottom_edge: false,
            mouse_button_down: false,
            window_movesize_active: false,
            horizontal_speed_dip_per_sec: 120.0, // <= 320 DIP/s
            raw_mouse_dy_px: 30,                 // ignored on covered seam
            raw_mouse_is_absolute: false,
            dpi_scale: 1.5,
        },
        in_covered_seam_band: true,
        vertical_speed_dip_per_sec: 45.0, // |vy| <= 75 DIP/s
    };

    // AutoHideOrDodge on covered seam: silent at 0 ms & 219 ms, wakes via CoveredSeamDwell at 220 ms.
    let r0 = gate.update_with_seam(&edge_cfg, &seam_cfg, slow_input(1000, EdgeSummonScenario::AutoHideOrDodge));
    assert!(!r0.triggered && !r0.blocked_by_guard);
    let r219 = gate.update_with_seam(&edge_cfg, &seam_cfg, slow_input(1219, EdgeSummonScenario::AutoHideOrDodge));
    assert!(!r219.triggered && !r219.blocked_by_guard);
    let r220 = gate.update_with_seam(&edge_cfg, &seam_cfg, slow_input(1220, EdgeSummonScenario::AutoHideOrDodge));
    assert!(r220.triggered);
    assert_eq!(r220.channel, Some(EdgeSummonChannel::CoveredSeamDwell));
    assert_eq!(r220.dwell_ms, 220);

    // FullscreenPeek on covered seam: locked off-screen until fullscreen_static_dwell_ms (450 ms).
    gate.reset();
    assert!(
        !gate
            .update_with_seam(&edge_cfg, &seam_cfg, slow_input(2000, EdgeSummonScenario::FullscreenPeek))
            .triggered
    );
    assert!(
        !gate
            .update_with_seam(&edge_cfg, &seam_cfg, slow_input(2449, EdgeSummonScenario::FullscreenPeek))
            .triggered
    );
    let r450 = gate.update_with_seam(&edge_cfg, &seam_cfg, slow_input(2450, EdgeSummonScenario::FullscreenPeek));
    assert!(r450.triggered);
    assert_eq!(r450.channel, Some(EdgeSummonChannel::CoveredSeamDwell));
}

#[test]
fn negative_coordinates_sign_extension_clamping_and_geometry_never_overflow_or_panic() {
    // 1. Signed LPARAM unpacking across zero-extended & sign-extended 64-bit representations.
    let pack_u32_zero_ext = |x: i16, y: i16| -> isize {
        let lo = (x as u16) as u32;
        let hi = (y as u16) as u32;
        ((hi << 16) | lo) as isize
    };
    let pack_i32_sign_ext = |x: i16, y: i16| -> isize {
        let lo = (x as u16) as u32;
        let hi = (y as u16) as u32;
        (((hi << 16) | lo) as i32) as isize
    };

    for (x, y) in [
        (-960_i16, 1079_i16),
        (-1920, 0),
        (-1, -1),
        (-32768, 32767),
        (2559, 1439),
        (800, 2519),
    ] {
        assert_eq!(unpack_signed_lparam_xy(pack_u32_zero_ext(x, y)), (x as i32, y as i32));
        assert_eq!(unpack_signed_lparam_xy(pack_i32_sign_ext(x, y)), (x as i32, y as i32));
    }

    // 2. Safe clamping never panics on negative ranges, inverted bounds, or NaN.
    assert_eq!(clamp_i32_safe(-960, -1920, -1), -960);
    assert_eq!(clamp_i32_safe(-3000, -1920, -1), -1920);
    assert_eq!(clamp_i32_safe(50, -1920, -1), -1);
    assert_eq!(clamp_i32_safe(10, 500, 100), 500);
    assert_eq!(clamp_f32_safe(f32::NAN, -1920.0, 0.0), -1920.0);
    assert_eq!(clamp_f32_safe(10.0, 50.0, -50.0), 50.0);

    // 3. MonitorMetrics negative-origin local/screen conversion & clamping on left secondary.
    let left = MonitorMetrics::from_raw(-1920, 0, 0, 1080, 96);
    assert_eq!(left.monitor_rect_px(), (-1920, 0, 0, 1080));
    assert_eq!(left.screen_to_local_phys(-960, 1079), (960, 1079));
    assert_eq!(left.local_to_screen_phys(960, 1079), (-960, 1079));
    assert_eq!(left.clamp_point_phys(-2500, 2000), (-1920, 1079));
    assert_eq!(left.clamp_point_phys(100, -50), (-1, 0));
    assert_eq!(LogicalDip(-960.0).to_phys(1.0), PhysicalPx(-960));
    assert_eq!(LogicalDip(f32::NAN).to_phys(1.5), PhysicalPx(0));
    assert_eq!(PhysicalPx(-1920).to_dip(1.0), LogicalDip(-1920.0));

    // 4. Edge-detection & keep-open bounding box helpers on negative X left secondary.
    assert!(is_cursor_at_top_wake_edge((-960, 1), -1920, 0, 0, 1.0));
    assert!(!is_cursor_at_top_wake_edge((-960, 2), -1920, 0, 0, 1.0));
    assert!(is_cursor_at_bottom_wake_edge((-960, 1079), -1920, 0, 1080, 1.0));
    assert!(is_cursor_in_covered_seam_band((-960, 1075), -1920, 0, 1080, 1.0));
    assert!(!is_cursor_in_covered_seam_band((-960, 1080), -1920, 0, 1080, 1.0));

    let keep_open = compute_expanded_dock_keep_open_rect_px(
        (-1460, 920),
        1080,
        (100.0, 90.0, 800.0, 62.0),
        (100.0, 900.0),
        1.0,
    );
    assert!(keep_open.left < 0 && keep_open.right < 0 && keep_open.left < keep_open.right);
    assert!(keep_open.contains_point(-960, 1070));
    assert!(!keep_open.contains_point(-960, 1080));

    // 5. Velocity calculation handles negative-to-positive jumps and extreme i32 bounds without overflow.
    let (vx, vy) = compute_cursor_velocity_dip_per_sec((-100, 1000), 100, (100, 1050), 200, 1.0);
    assert!((vx - 2000.0).abs() < 1e-2);
    assert!((vy - 500.0).abs() < 1e-2);
    let (ext_vx, ext_vy) =
        compute_cursor_velocity_dip_per_sec((i32::MIN, i32::MAX), 100, (i32::MAX, i32::MIN), 200, 1.0);
    assert!(ext_vx.is_finite() && ext_vy.is_finite());
}

#[test]
fn in_flight_migration_aborts_immediately_when_separate_spaces_lock_engages() {
    let fx = build_three_monitor_fixture();
    let cfg_open = DockMigrationConfig::default();
    let mut ctrl = DockMigrationController::new(fx.right_primary.hmonitor);

    let pt = (-960, 1079);
    let _ = ctrl.tick(&fx.topology, &cfg_open, mig_input(1000, Some(pt), 0));
    let retract = ctrl.tick(&fx.topology, &cfg_open, mig_input(1200, Some(pt), 0));
    assert!(retract
        .iter()
        .any(|a| matches!(a, DockMigrationAction::BeginRetractOld { .. })));
    assert!(ctrl.is_migrating());

    // Disable `separate_spaces` mid-retract -> must cancel in-flight migration and stay anchored on primary!
    let cfg_locked = DockMigrationConfig {
        separate_spaces: false,
        ..cfg_open
    };
    let cancel_acts = ctrl.on_topology_changed(&fx.topology, &cfg_locked);
    assert_eq!(ctrl.active_dock_monitor(), fx.right_primary.hmonitor);
    assert_eq!(ctrl.phase(), DockMigrationPhase::Idle);
    assert!(cancel_acts.iter().any(|a| matches!(
        a,
        DockMigrationAction::RepositionToMonitor { target, animate_present: false, .. }
            if target.hmonitor == fx.right_primary.hmonitor
    )));
}

#[test]
fn process_and_thread_per_monitor_dpi_v2_guards_roundtrip_safely() {
    assert!(enable_process_per_monitor_dpi_v2());
    assert!(enable_process_per_monitor_dpi_v2());

    let handle = std::thread::spawn(|| {
        {
            let guard = ThreadDpiAwarenessGuard::enter_per_monitor_v2();
            assert!(guard.is_active());
            assert!(is_current_thread_per_monitor_dpi_v2());
        }

        let live_len = with_per_monitor_dpi_awareness_v2(|| {
            assert!(is_current_thread_per_monitor_dpi_v2());
            let topo = MonitorTopology::enumerate();
            assert!(!topo.is_empty());
            topo.len()
        });
        assert!(live_len >= 1);
    });
    handle.join().expect("PMv2 integration worker thread must not panic");
}

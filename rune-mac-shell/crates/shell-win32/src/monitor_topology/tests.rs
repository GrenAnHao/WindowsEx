use super::*;

fn dual_horizontal_mixed_dpi() -> (MonitorTopology, DisplayDescriptor, DisplayDescriptor) {
    let primary = DisplayDescriptor::from_raw(0x1001, 0, 0, 2560, 1440, 144, true);
    let right = DisplayDescriptor::from_raw(0x2002, 2560, 0, 4480, 1080, 96, false);
    (MonitorTopology::from_descriptors(vec![right, primary]), primary, right)
}

#[test]
fn horizontal_mixed_dpi_exposed_edges_and_edge_locking() {
    let (topo, primary, right) = dual_horizontal_mixed_dpi();
    assert_eq!(topo.len(), 2);
    assert!(topo.is_exposed_bottom_edge(primary.hmonitor, 0));
    assert!(topo.is_exposed_bottom_edge(primary.hmonitor, 1280));
    assert!(topo.is_exposed_bottom_edge(primary.hmonitor, 2559));
    assert!(!topo.is_exposed_bottom_edge(primary.hmonitor, 2560));

    assert!(topo.is_exposed_bottom_edge(right.hmonitor, 2560));
    assert!(topo.is_exposed_bottom_edge(right.hmonitor, 3600));
    assert!(topo.is_exposed_bottom_edge(right.hmonitor, 4479));
    assert!(!topo.is_exposed_bottom_edge(right.hmonitor, 2559));

    assert_eq!(
        topo.locked_dock_monitor(DockEdge::Left, true),
        Some(primary.hmonitor)
    );
    assert_eq!(
        topo.locked_dock_monitor(DockEdge::Right, true),
        Some(right.hmonitor)
    );
    assert_eq!(
        topo.locked_dock_monitor(DockEdge::Bottom, false),
        Some(primary.hmonitor)
    );
    assert_eq!(topo.locked_dock_monitor(DockEdge::Bottom, true), None);
}

#[test]
fn vertical_stacked_and_overhanging_exposed_bottom_edge_rules() {
    // Case A: Upper `[0, -1080, 1920, 0]` completely above lower `[0, 0, 2560, 1440]`
    let upper = DisplayDescriptor::from_raw(0xA001, 0, -1080, 1920, 0, 96, false);
    let lower = DisplayDescriptor::from_raw(0xB002, 0, 0, 2560, 1440, 144, true);
    let topo_a = MonitorTopology::from_descriptors(vec![upper, lower]);
    for x in [0, 500, 1919] {
        assert!(
            !topo_a.is_exposed_bottom_edge(upper.hmonitor, x),
            "aligned upper bottom edge at x={x} must NOT be exposed"
        );
    }
    for x in [0, 1280, 2559] {
        assert!(
            topo_a.is_exposed_bottom_edge(lower.hmonitor, x),
            "lower monitor bottom edge at x={x} must be exposed"
        );
    }

    // Case B: Wider ultrawide upper `[0, -1080, 3440, 0]` over `[0, 0, 1920, 1440]`
    let ultrawide_upper = DisplayDescriptor::from_raw(0xA003, 0, -1080, 3440, 0, 120, false);
    let narrow_lower = DisplayDescriptor::from_raw(0xB004, 0, 0, 1920, 1440, 96, true);
    let topo_b = MonitorTopology::from_descriptors(vec![ultrawide_upper, narrow_lower]);
    for x in [0, 960, 1919] {
        assert!(
            !topo_b.is_exposed_bottom_edge(ultrawide_upper.hmonitor, x),
            "overlapped region x={x} must be false"
        );
    }
    for x in [1920, 2600, 3439] {
        assert!(
            topo_b.is_exposed_bottom_edge(ultrawide_upper.hmonitor, x),
            "overhanging region x={x} must be true"
        );
    }
}

#[test]
fn migration_controller_guards_dwell_push_fullscreen_reduce_motion_and_hot_unplug() {
    let (topo, primary, right) = dual_horizontal_mixed_dpi();
    let mut ctrl = DockMigrationController::new(primary.hmonitor);
    let cfg = DockMigrationConfig::default();

    // 1a. Mouse button held down for 500 ms at right monitor bottom edge -> ZERO migration.
    for t in [100_u64, 300, 600] {
        let acts = ctrl.tick(
            &topo,
            &cfg,
            DockMigrationInput {
                now_ms: t,
                cursor_px: Some((3400, 1079)),
                raw_mouse_dy_px: 40,
                raw_mouse_is_absolute: false,
                mouse_button_down: true,
                window_movesize_active: false,
                dock_currently_visible: true,
                fullscreen_monitors: &[],
            },
        );
        assert!(acts.is_empty(), "drag guard failed at t={t}: {acts:?}");
        assert_eq!(ctrl.active_dock_monitor(), primary.hmonitor);
    }

    // 1b. External window inside EVENT_SYSTEM_MOVESIZE -> ZERO migration even without mouse down.
    let acts_movesize = ctrl.tick(
        &topo,
        &cfg,
        DockMigrationInput {
            now_ms: 650,
            cursor_px: Some((3400, 1079)),
            raw_mouse_dy_px: 40,
            raw_mouse_is_absolute: false,
            mouse_button_down: false,
            window_movesize_active: true,
            dock_currently_visible: true,
            fullscreen_monitors: &[],
        },
    );
    assert!(acts_movesize.is_empty());

    // 2. Fast horizontal sweep (> 500 DIP/s) -> ZERO migration.
    let _ = ctrl.tick(
        &topo,
        &cfg,
        DockMigrationInput {
            now_ms: 700,
            cursor_px: Some((2600, 1079)),
            raw_mouse_dy_px: 0,
            raw_mouse_is_absolute: false,
            mouse_button_down: false,
            window_movesize_active: false,
            dock_currently_visible: true,
            fullscreen_monitors: &[],
        },
    );
    let acts_sweep = ctrl.tick(
        &topo,
        &cfg,
        DockMigrationInput {
            now_ms: 720,
            cursor_px: Some((3200, 1079)), // 600 px in 20 ms = 30,000 DIP/s
            raw_mouse_dy_px: 0,
            raw_mouse_is_absolute: false,
            mouse_button_down: false,
            window_movesize_active: false,
            dock_currently_visible: true,
            fullscreen_monitors: &[],
        },
    );
    assert!(acts_sweep.is_empty());

    // 3. Standard 200 ms static dwell -> RetractOld(95ms) -> RepositionToMonitor -> PresentNew(210ms).
    assert!(
        ctrl.tick(
            &topo,
            &cfg,
            DockMigrationInput {
                now_ms: 1000,
                cursor_px: Some((3205, 1079)),
                raw_mouse_dy_px: 0,
                raw_mouse_is_absolute: false,
                mouse_button_down: false,
                window_movesize_active: false,
                dock_currently_visible: true,
                fullscreen_monitors: &[],
            }
        )
        .is_empty()
    );
    assert!(
        ctrl.tick(
            &topo,
            &cfg,
            DockMigrationInput {
                now_ms: 1199,
                cursor_px: Some((3205, 1079)),
                raw_mouse_dy_px: 0,
                raw_mouse_is_absolute: false,
                mouse_button_down: false,
                window_movesize_active: false,
                dock_currently_visible: true,
                fullscreen_monitors: &[],
            }
        )
        .is_empty()
    );
    let start_acts = ctrl.tick(
        &topo,
        &cfg,
        DockMigrationInput {
            now_ms: 1200,
            cursor_px: Some((3205, 1079)),
            raw_mouse_dy_px: 0,
            raw_mouse_is_absolute: false,
            mouse_button_down: false,
            window_movesize_active: false,
            dock_currently_visible: true,
            fullscreen_monitors: &[],
        },
    );
    assert_eq!(
        start_acts,
        vec![
            DockMigrationAction::CloseTransientOverlays,
            DockMigrationAction::BeginRetractOld {
                from_hmonitor: primary.hmonitor,
                to_hmonitor: right.hmonitor,
                duration_ms: 95,
            }
        ]
    );
    let repo_acts = ctrl.tick(
        &topo,
        &cfg,
        DockMigrationInput {
            now_ms: 1200 + 95,
            cursor_px: Some((3205, 1079)),
            raw_mouse_dy_px: 0,
            raw_mouse_is_absolute: false,
            mouse_button_down: false,
            window_movesize_active: false,
            dock_currently_visible: true,
            fullscreen_monitors: &[],
        },
    );
    assert_eq!(
        repo_acts,
        vec![DockMigrationAction::RepositionToMonitor {
            target: right,
            animate_present: true,
            present_duration_ms: 210,
            reduce_motion: false,
        }]
    );
    assert_eq!(ctrl.active_dock_monitor(), right.hmonitor);
    let finish_acts = ctrl.tick(
        &topo,
        &cfg,
        DockMigrationInput {
            now_ms: 1200 + 95 + 210,
            cursor_px: Some((3205, 1079)),
            raw_mouse_dy_px: 0,
            raw_mouse_is_absolute: false,
            mouse_button_down: false,
            window_movesize_active: false,
            dock_currently_visible: true,
            fullscreen_monitors: &[],
        },
    );
    assert_eq!(
        finish_acts,
        vec![DockMigrationAction::FinishPresent {
            hmonitor: right.hmonitor
        }]
    );
    assert!(!ctrl.is_migrating());

    // 4. Downward relative overpush (ΣΔy >= 20 DIP on 150% primary = 30px within < 80ms) accelerates back;
    // Reduce Motion skips retract (0 ms). Note: at 1.5x, 21px = 14 DIP (<20), +15px = 24 DIP (>=20)!
    let rm_cfg = DockMigrationConfig {
        reduce_motion: true,
        reduce_motion_fade_ms: 70,
        ..cfg
    };
    assert!(
        ctrl.tick(
            &topo,
            &rm_cfg,
            DockMigrationInput {
                now_ms: 2000,
                cursor_px: Some((1280, 1439)),
                raw_mouse_dy_px: 21,
                raw_mouse_is_absolute: false,
                mouse_button_down: false,
                window_movesize_active: false,
                dock_currently_visible: true,
                fullscreen_monitors: &[],
            }
        )
        .is_empty()
    );
    let fast_acts = ctrl.tick(
        &topo,
        &rm_cfg,
        DockMigrationInput {
            now_ms: 2050,
            cursor_px: Some((1280, 1439)),
            raw_mouse_dy_px: 15,
            raw_mouse_is_absolute: false,
            mouse_button_down: false,
            window_movesize_active: false,
            dock_currently_visible: true,
            fullscreen_monitors: &[],
        },
    );
    assert_eq!(
        fast_acts,
        vec![
            DockMigrationAction::CloseTransientOverlays,
            DockMigrationAction::RepositionToMonitor {
                target: primary,
                animate_present: true,
                present_duration_ms: 70,
                reduce_motion: true,
            }
        ]
    );
    let _ = ctrl.tick(
        &topo,
        &rm_cfg,
        DockMigrationInput {
            now_ms: 2200,
            cursor_px: Some((1280, 1439)),
            raw_mouse_dy_px: 0,
            raw_mouse_is_absolute: false,
            mouse_button_down: false,
            window_movesize_active: false,
            dock_currently_visible: true,
            fullscreen_monitors: &[],
        },
    );

    // 5. Fullscreen target monitor: Channel B / absolute mode locks strictly until 450 ms dwell,
    // while intentional relative overpush (>= 26 DIP) can intentionally summon immediately.
    assert!(
        ctrl.tick(
            &topo,
            &cfg,
            DockMigrationInput {
                now_ms: 3000,
                cursor_px: Some((3400, 1079)),
                raw_mouse_dy_px: 50,
                raw_mouse_is_absolute: true,
                mouse_button_down: false,
                window_movesize_active: false,
                dock_currently_visible: false,
                fullscreen_monitors: &[right.hmonitor],
            }
        )
        .is_empty()
    );
    assert!(
        ctrl.tick(
            &topo,
            &cfg,
            DockMigrationInput {
                now_ms: 3449,
                cursor_px: Some((3400, 1079)),
                raw_mouse_dy_px: 0,
                raw_mouse_is_absolute: true,
                mouse_button_down: false,
                window_movesize_active: false,
                dock_currently_visible: false,
                fullscreen_monitors: &[right.hmonitor],
            }
        )
        .is_empty()
    );
    let fs_acts = ctrl.tick(
        &topo,
        &cfg,
        DockMigrationInput {
            now_ms: 3450,
            cursor_px: Some((3400, 1079)),
            raw_mouse_dy_px: 0,
            raw_mouse_is_absolute: true,
            mouse_button_down: false,
            window_movesize_active: false,
            dock_currently_visible: false,
            fullscreen_monitors: &[right.hmonitor],
        },
    );
    assert_eq!(ctrl.active_dock_monitor(), right.hmonitor);
    assert!(matches!(
        fs_acts.as_slice(),
        [
            DockMigrationAction::CloseTransientOverlays,
            DockMigrationAction::RepositionToMonitor {
                animate_present: true,
                ..
            }
        ]
    ));

    // 6. Hot-unplug active secondary monitor (`right`) -> immediate no-animation snap back to primary!
    let primary_only = MonitorTopology::from_descriptors(vec![primary]);
    let unplug_acts = ctrl.on_topology_changed(&primary_only, &cfg);
    assert_eq!(ctrl.active_dock_monitor(), primary.hmonitor);
    assert_eq!(
        unplug_acts,
        vec![
            DockMigrationAction::CloseTransientOverlays,
            DockMigrationAction::RepositionToMonitor {
                target: primary,
                animate_present: false,
                present_duration_ms: 0,
                reduce_motion: true,
            }
        ]
    );
}

#[test]
fn win11_dock_suite1_topology_mixed_dpi_overhang_locks_and_unplug() {
    use crate::window_tracker::usable_desktop_rect_for_monitor;
    use windows::Win32::Foundation::RECT;

    // 1. Mixed-DPI 150% primary (2560x1440) + 100% secondary (1920x1080):
    //    Dock reserve deducted ONLY on `active_dock_monitor` when `!auto_hide`.
    let (topo, primary, right) = dual_horizontal_mixed_dpi();
    let rc_p = RECT {
        left: 0,
        top: 0,
        right: 2560,
        bottom: 1440,
    };
    let rc_r = RECT {
        left: 2560,
        top: 0,
        right: 4480,
        bottom: 1080,
    };

    let p_active = usable_desktop_rect_for_monitor(
        primary.hmonitor,
        rc_p,
        primary.hmonitor,
        42,
        105,
        false,
    );
    let r_inactive = usable_desktop_rect_for_monitor(
        right.hmonitor,
        rc_r,
        primary.hmonitor,
        28,
        70,
        false,
    );
    assert_eq!(p_active.top, 42);
    assert_eq!(p_active.bottom, 1440 - 105);
    assert_eq!(r_inactive.top, 28);
    assert_eq!(r_inactive.bottom, 1080);

    let p_after = usable_desktop_rect_for_monitor(
        primary.hmonitor,
        rc_p,
        right.hmonitor,
        42,
        105,
        false,
    );
    let r_after = usable_desktop_rect_for_monitor(
        right.hmonitor,
        rc_r,
        right.hmonitor,
        28,
        70,
        false,
    );
    assert_eq!(p_after.bottom, 1440);
    assert_eq!(r_after.bottom, 1080 - 70);

    let r_autohide = usable_desktop_rect_for_monitor(
        right.hmonitor,
        rc_r,
        right.hmonitor,
        28,
        70,
        true,
    );
    assert_eq!(r_autohide.bottom, 1080);

    // 2. Vertical aligned stack: upper bottom edge is completely unexposed.
    let top_mon = DisplayDescriptor::from_raw(0xA1, 0, 0, 1920, 1080, 96, true);
    let bot_mon = DisplayDescriptor::from_raw(0xA2, 0, 1080, 1920, 2160, 96, false);
    let v_topo = MonitorTopology::from_descriptors(vec![top_mon, bot_mon]);
    assert!(!v_topo.is_exposed_bottom_edge(top_mon.hmonitor, 0));
    assert!(!v_topo.is_exposed_bottom_edge(top_mon.hmonitor, 960));
    assert!(!v_topo.is_exposed_bottom_edge(top_mon.hmonitor, 1919));
    assert!(v_topo.is_exposed_bottom_edge(bot_mon.hmonitor, 960));

    // 3. Ultrawide-above-narrow staggered overhang: overlapped [0, 1920) is false, overhang >= 1920 is true.
    let wide = DisplayDescriptor::from_raw(0xB1, 0, 0, 3440, 1440, 96, true);
    let narrow = DisplayDescriptor::from_raw(0xB2, 0, 1440, 1920, 2520, 96, false);
    let o_topo = MonitorTopology::from_descriptors(vec![wide, narrow]);
    assert!(!o_topo.is_exposed_bottom_edge(wide.hmonitor, 500));
    assert!(!o_topo.is_exposed_bottom_edge(wide.hmonitor, 1919));
    assert!(o_topo.is_exposed_bottom_edge(wide.hmonitor, 1920));
    assert!(o_topo.is_exposed_bottom_edge(wide.hmonitor, 3000));

    // 4. Left / Right / !separate_spaces edge locks & secondary unplug fallback.
    let leftmost = DisplayDescriptor::from_raw(0xC1, -1920, 0, 0, 1080, 96, false);
    let tri = MonitorTopology::from_descriptors(vec![leftmost, primary, right]);
    assert_eq!(
        tri.resolve_active_dock_monitor(primary.hmonitor, DockEdge::Left, true)
            .map(|d| d.hmonitor),
        Some(leftmost.hmonitor)
    );
    assert_eq!(
        tri.resolve_active_dock_monitor(primary.hmonitor, DockEdge::Right, true)
            .map(|d| d.hmonitor),
        Some(right.hmonitor)
    );
    assert_eq!(
        tri.resolve_active_dock_monitor(right.hmonitor, DockEdge::Bottom, false)
            .map(|d| d.hmonitor),
        Some(primary.hmonitor)
    );

    let mut ctrl = DockMigrationController::new(right.hmonitor);
    let unplug = ctrl.on_topology_changed(&topo, &DockMigrationConfig::default());
    assert!(unplug.is_empty());
    let unplug_removed = ctrl.on_topology_changed(
        &MonitorTopology::from_descriptors(vec![leftmost, primary]),
        &DockMigrationConfig::default(),
    );
    assert_eq!(ctrl.active_dock_monitor(), primary.hmonitor);
    assert!(matches!(
        unplug_removed.as_slice(),
        [
            DockMigrationAction::CloseTransientOverlays,
            DockMigrationAction::RepositionToMonitor {
                animate_present: false,
                present_duration_ms: 0,
                ..
            }
        ]
    ));
}

#[test]
fn blocked_fullscreen_monitor_suppresses_cross_monitor_dock_summon() {
    let (topo, primary, right) = dual_horizontal_mixed_dpi();
    let mut ctrl = DockMigrationController::new(primary.hmonitor);
    let blocked_cfg = DockMigrationConfig {
        blocked_fullscreen_monitor: Some(right.hmonitor),
        ..DockMigrationConfig::default()
    };
    let fs = [right.hmonitor];

    // Dwell & push on blocked secondary monitor's exposed bottom edge must emit zero migration actions.
    for (t, dy) in [(100, 0), (400, 36), (900, 0), (1500, 0)] {
        let actions = ctrl.tick(
            &topo,
            &blocked_cfg,
            DockMigrationInput {
                now_ms: t,
                cursor_px: Some((3500, 1079)),
                raw_mouse_dy_px: dy,
                raw_mouse_is_absolute: false,
                mouse_button_down: false,
                window_movesize_active: false,
                dock_currently_visible: true,
                fullscreen_monitors: &fs,
            },
        );
        assert!(actions.is_empty(), "blocked monitor must not summon Dock at t={t}: {actions:?}");
        assert_eq!(ctrl.active_dock_monitor(), primary.hmonitor);
    }

    // Covered vertical seam above a lower monitor must also remain silent when blocked.
    let upper = DisplayDescriptor::from_raw(0x3001, 0, -1080, 1920, 0, 96, false);
    let lower = DisplayDescriptor::from_raw(0x3002, 0, 0, 2560, 1440, 144, true);
    let stacked = MonitorTopology::from_descriptors(vec![upper, lower]);
    let mut stacked_ctrl = DockMigrationController::new(lower.hmonitor);
    let stacked_blocked = DockMigrationConfig {
        blocked_fullscreen_monitor: Some(upper.hmonitor),
        ..DockMigrationConfig::default()
    };
    for (t, cy) in [(100, -3), (250, -3), (650, -3), (1200, -3)] {
        let actions = stacked_ctrl.tick(
            &stacked,
            &stacked_blocked,
            DockMigrationInput {
                now_ms: t,
                cursor_px: Some((960, cy)),
                raw_mouse_dy_px: 0,
                raw_mouse_is_absolute: false,
                mouse_button_down: false,
                window_movesize_active: false,
                dock_currently_visible: true,
                fullscreen_monitors: &[upper.hmonitor],
            },
        );
        assert!(actions.is_empty(), "blocked covered seam must not summon Dock: {actions:?}");
    }

    // Clearing blocked_fullscreen_monitor restores normal fullscreen summon on right monitor.
    let unblocked_cfg = DockMigrationConfig::default();
    let _ = ctrl.tick(
        &topo,
        &unblocked_cfg,
        DockMigrationInput {
            now_ms: 2000,
            cursor_px: Some((3500, 1079)),
            raw_mouse_dy_px: 0,
            raw_mouse_is_absolute: false,
            mouse_button_down: false,
            window_movesize_active: false,
            dock_currently_visible: true,
            fullscreen_monitors: &fs,
        },
    );
    let summon = ctrl.tick(
        &topo,
        &unblocked_cfg,
        DockMigrationInput {
            now_ms: 2500,
            cursor_px: Some((3500, 1079)),
            raw_mouse_dy_px: 0,
            raw_mouse_is_absolute: false,
            mouse_button_down: false,
            window_movesize_active: false,
            dock_currently_visible: true,
            fullscreen_monitors: &fs,
        },
    );
    assert!(!summon.is_empty(), "clearing block must restore normal fullscreen summon");
}

use super::*;

#[test]
fn menubar_gesture_fsm_covers_sticky_and_press_drag_release() {
    let mut fsm = MenuBarGestureFsm::new();
    assert_eq!(fsm.state(), &MenuBarGestureState::Closed);

    // Mode 1: quick click (< 400ms) inside original title -> OpenSticky; moving across titles stays NoOp (None).
    assert_eq!(
        fsm.handle(MenuBarGestureEvent::PointerDownOnTitle {
            title_idx: 0,
            now_ms: 100
        }),
        MenuBarGestureAction::OpenMenu { title_idx: 0 }
    );
    assert_eq!(
        fsm.handle(MenuBarGestureEvent::PointerUp {
            now_ms: 250,
            inside_original_title: true,
            over_popover_item: None
        }),
        MenuBarGestureAction::EnterSticky { title_idx: 0 }
    );
    assert_eq!(
        fsm.state(),
        &MenuBarGestureState::OpenSticky {
            active_title_idx: 0
        }
    );
    assert_eq!(
        fsm.handle(MenuBarGestureEvent::PointerMove {
            inside_original_title: false,
            over_title: Some(2),
            over_popover_item: None
        }),
        MenuBarGestureAction::None
    );
    assert_eq!(
        fsm.state(),
        &MenuBarGestureState::OpenSticky {
            active_title_idx: 0
        }
    );
    // Explicit click on another title switches cleanly.
    assert_eq!(
        fsm.handle(MenuBarGestureEvent::PointerDownOnTitle {
            title_idx: 2,
            now_ms: 300
        }),
        MenuBarGestureAction::SwitchMenu { title_idx: 2 }
    );
    fsm.reset();

    // Mode 2: press -> drag across another title (ignored, stays title 1) -> drag into enabled Popover item -> release executes!
    assert_eq!(
        fsm.handle(MenuBarGestureEvent::PointerDownOnTitle {
            title_idx: 1,
            now_ms: 1000
        }),
        MenuBarGestureAction::OpenMenu { title_idx: 1 }
    );
    assert_eq!(
        fsm.handle(MenuBarGestureEvent::PointerMove {
            inside_original_title: false,
            over_title: Some(3),
            over_popover_item: None
        }),
        MenuBarGestureAction::None
    );
    assert_eq!(
        fsm.handle(MenuBarGestureEvent::PointerMove {
            inside_original_title: false,
            over_title: None,
            over_popover_item: Some(("tile_left".into(), true))
        }),
        MenuBarGestureAction::UpdateHover {
            item_id: Some("tile_left".into())
        }
    );
    assert_eq!(
        fsm.handle(MenuBarGestureEvent::PointerUp {
            now_ms: 1450,
            inside_original_title: false,
            over_popover_item: Some(("tile_left".into(), true))
        }),
        MenuBarGestureAction::ExecuteAndFlash {
            title_idx: 1,
            item_id: "tile_left".into()
        }
    );
    assert_eq!(fsm.state(), &MenuBarGestureState::Closed);

    // Mode 2 cancel on disabled item or outside release -> CancelClose (0 commands).
    fsm.handle(MenuBarGestureEvent::PointerDownOnTitle {
        title_idx: 1,
        now_ms: 2000,
    });
    fsm.handle(MenuBarGestureEvent::PointerMove {
        inside_original_title: false,
        over_title: None,
        over_popover_item: Some(("disabled_item".into(), false)),
    });
    assert_eq!(
        fsm.handle(MenuBarGestureEvent::PointerUp {
            now_ms: 2500,
            inside_original_title: false,
            over_popover_item: Some(("disabled_item".into(), false))
        }),
        MenuBarGestureAction::CancelClose
    );
    assert_eq!(fsm.state(), &MenuBarGestureState::Closed);
}

#[test]
fn dock_long_press_450ms_and_drag_cancellation() {
    let mut tracker = DockLongPressTracker::new();
    tracker.on_pointer_down(2, (100.0, 20.0), 1000);
    assert_eq!(tracker.poll(1449), None);
    assert_eq!(tracker.poll(1450), Some(2));
    assert_eq!(tracker.poll(1500), None);
    assert!(tracker.on_pointer_up());

    // Dragging > 8 DIP cancels long-press.
    tracker.on_pointer_down(1, (100.0, 20.0), 2000);
    assert!(tracker.on_pointer_move((112.0, 20.0)));
    assert_eq!(tracker.poll(2600), None);
    assert!(!tracker.on_pointer_up());
}

#[test]
fn fullscreen_overlay_peek_handles_2dip_top_and_4dip_bottom_with_delay() {
    let mut peek = FullscreenOverlayPeek::new();
    assert!(is_cursor_at_top_wake_edge((500, 1), 0, 1920, 0, 1.0));
    assert!(!is_cursor_at_top_wake_edge((500, 2), 0, 1920, 0, 1.0));

    // 200ms dock delay: 199ms stays hidden, 200ms wakes dock; top 2 DIP wakes menubar.
    let d0 = peek.update(FullscreenOverlayPeekInput {
        now_ms: 100,
        is_fullscreen: true,
        cursor_at_top_2dip: true,
        cursor_in_menubar: true,
        menubar_popover_open: false,
        cursor_at_bottom_4dip: true,
        cursor_in_dock: false,
        dock_popover_open: false,
        dock_autohide_delay_ms: DEFAULT_DOCK_AUTOHIDE_DELAY_MS,
    });
    assert!(d0.show_menubar_overlay);
    assert!(!d0.show_dock_overlay);

    let d1 = peek.update(FullscreenOverlayPeekInput {
        now_ms: 300,
        is_fullscreen: true,
        cursor_at_top_2dip: false,
        cursor_in_menubar: false,
        menubar_popover_open: false,
        cursor_at_bottom_4dip: true,
        cursor_in_dock: true,
        dock_popover_open: false,
        dock_autohide_delay_ms: DEFAULT_DOCK_AUTOHIDE_DELAY_MS,
    });
    assert!(d1.show_dock_overlay);
}

#[test]
fn win11_dock_suite3_dual_channel_edge_gate_sub_overlay_hold_and_menubar_delay() {
    let cfg = EdgeSummonConfig::default();
    let mut gate = EdgeSummonGate::new();

    // 1. Pre-guards block triggers while dragging / moving window / sweeping >= 500 DIP/s / unexposed seam.
    for bad in [
        EdgeSummonInput {
            now_ms: 100,
            scenario: EdgeSummonScenario::AutoHideOrDodge,
            at_bottom_edge: true,
            exposed_bottom_edge: true,
            mouse_button_down: true,
            window_movesize_active: false,
            horizontal_speed_dip_per_sec: 0.0,
            raw_mouse_dy_px: 30,
            raw_mouse_is_absolute: false,
            dpi_scale: 1.0,
        },
        EdgeSummonInput {
            now_ms: 200,
            scenario: EdgeSummonScenario::AutoHideOrDodge,
            at_bottom_edge: true,
            exposed_bottom_edge: true,
            mouse_button_down: false,
            window_movesize_active: true,
            horizontal_speed_dip_per_sec: 0.0,
            raw_mouse_dy_px: 30,
            raw_mouse_is_absolute: false,
            dpi_scale: 1.0,
        },
        EdgeSummonInput {
            now_ms: 300,
            scenario: EdgeSummonScenario::AutoHideOrDodge,
            at_bottom_edge: true,
            exposed_bottom_edge: true,
            mouse_button_down: false,
            window_movesize_active: false,
            horizontal_speed_dip_per_sec: 650.0,
            raw_mouse_dy_px: 30,
            raw_mouse_is_absolute: false,
            dpi_scale: 1.0,
        },
        EdgeSummonInput {
            now_ms: 400,
            scenario: EdgeSummonScenario::AutoHideOrDodge,
            at_bottom_edge: true,
            exposed_bottom_edge: false,
            mouse_button_down: false,
            window_movesize_active: false,
            horizontal_speed_dip_per_sec: 0.0,
            raw_mouse_dy_px: 30,
            raw_mouse_is_absolute: false,
            dpi_scale: 1.0,
        },
    ] {
        let res = gate.update(&cfg, bad);
        assert!(!res.triggered && res.blocked_by_guard);
    }

    // 2. Channel A relative WM_INPUT overpush triggers immediately at 4 DIP (autohide),
    //    20 DIP < 80ms (cross-monitor), and 26 DIP (fullscreen) DPI-normalized @ 1.5x.
    gate.reset();
    let ah_rel = gate.update(
        &cfg,
        EdgeSummonInput {
            now_ms: 1000,
            scenario: EdgeSummonScenario::AutoHideOrDodge,
            at_bottom_edge: true,
            exposed_bottom_edge: true,
            mouse_button_down: false,
            window_movesize_active: false,
            horizontal_speed_dip_per_sec: 10.0,
            raw_mouse_dy_px: 6, // 6px / 1.5 = 4.0 DIP
            raw_mouse_is_absolute: false,
            dpi_scale: 1.5,
        },
    );
    assert!(ah_rel.triggered);
    assert_eq!(ah_rel.channel, Some(EdgeSummonChannel::RelativeOverpush));

    gate.reset();
    let xm_part = gate.update(
        &cfg,
        EdgeSummonInput {
            now_ms: 2000,
            scenario: EdgeSummonScenario::CrossMonitorSummon,
            at_bottom_edge: true,
            exposed_bottom_edge: true,
            mouse_button_down: false,
            window_movesize_active: false,
            horizontal_speed_dip_per_sec: 0.0,
            raw_mouse_dy_px: 15, // 10 DIP
            raw_mouse_is_absolute: false,
            dpi_scale: 1.5,
        },
    );
    assert!(!xm_part.triggered);
    let xm_rel = gate.update(
        &cfg,
        EdgeSummonInput {
            now_ms: 2040,
            scenario: EdgeSummonScenario::CrossMonitorSummon,
            at_bottom_edge: true,
            exposed_bottom_edge: true,
            mouse_button_down: false,
            window_movesize_active: false,
            horizontal_speed_dip_per_sec: 0.0,
            raw_mouse_dy_px: 15, // +10 DIP = 20 DIP in 40ms (< 80ms)
            raw_mouse_is_absolute: false,
            dpi_scale: 1.5,
        },
    );
    assert!(xm_rel.triggered);
    assert_eq!(xm_rel.channel, Some(EdgeSummonChannel::RelativeOverpush));

    gate.reset();
    let fs_rel = gate.update(
        &cfg,
        EdgeSummonInput {
            now_ms: 3000,
            scenario: EdgeSummonScenario::FullscreenPeek,
            at_bottom_edge: true,
            exposed_bottom_edge: true,
            mouse_button_down: false,
            window_movesize_active: false,
            horizontal_speed_dip_per_sec: 0.0,
            raw_mouse_dy_px: 26,
            raw_mouse_is_absolute: false,
            dpi_scale: 1.0,
        },
    );
    assert!(fs_rel.triggered);
    assert_eq!(fs_rel.channel, Some(EdgeSummonChannel::RelativeOverpush));

    // 3. Channel B (MOUSE_MOVE_ABSOLUTE): falls back cleanly to 80 / 200 / 450 ms static dwell
    //    and stays strictly locked off-screen before 450ms in FullscreenPeek.
    gate.reset();
    let fs_abs_base = EdgeSummonInput {
        now_ms: 4000,
        scenario: EdgeSummonScenario::FullscreenPeek,
        at_bottom_edge: true,
        exposed_bottom_edge: true,
        mouse_button_down: false,
        window_movesize_active: false,
        horizontal_speed_dip_per_sec: 0.0,
        raw_mouse_dy_px: 100, // ignored under MOUSE_MOVE_ABSOLUTE
        raw_mouse_is_absolute: true,
        dpi_scale: 1.0,
    };
    assert!(!gate.update(&cfg, fs_abs_base).triggered);
    assert!(
        !gate
            .update(
                &cfg,
                EdgeSummonInput {
                    now_ms: 4449,
                    ..fs_abs_base
                }
            )
            .triggered
    );
    let fs_abs_ok = gate.update(
        &cfg,
        EdgeSummonInput {
            now_ms: 4450,
            ..fs_abs_base
        },
    );
    assert!(fs_abs_ok.triggered);
    assert_eq!(fs_abs_ok.channel, Some(EdgeSummonChannel::StaticDwell));

    // 4. SubOverlayHoldLock holds Dock visible while open + across 180 ms closing grace.
    let mut hold = SubOverlayHoldLock::new();
    assert!(hold.update(1000, true, SUB_OVERLAY_RELEASE_GRACE_MS));
    assert!(hold.update(1050, false, SUB_OVERLAY_RELEASE_GRACE_MS));
    assert!(hold.update(1229, false, SUB_OVERLAY_RELEASE_GRACE_MS));
    assert!(!hold.update(1230, false, SUB_OVERLAY_RELEASE_GRACE_MS));

    // 5. FullscreenTransitionMachine 25 ms exit reveal delay + early re-entry cancellation.
    let mut fs_m = FullscreenTransitionMachine::new();
    assert_eq!(
        fs_m.update_with_show_delay(100, true, 25),
        vec![FullscreenTransitionEvent::BeginHide]
    );
    assert_eq!(
        fs_m.update_with_show_delay(100 + FULLSCREEN_SLIDE_SETTLE_MS, true, 25),
        vec![FullscreenTransitionEvent::FinishHide]
    );
    assert!(fs_m.update_with_show_delay(1000, false, 25).is_empty());
    assert!(fs_m.has_delayed_show());
    assert!(fs_m.update_with_show_delay(1024, false, 25).is_empty());
    assert_eq!(
        fs_m.update_with_show_delay(1025, false, 25),
        vec![FullscreenTransitionEvent::BeginShow]
    );
    assert!(!fs_m.has_delayed_show());

    // Re-entering fullscreen before 25ms elapses cancels delayed reveal without flashing BeginShow.
    let _ = fs_m.update_with_show_delay(2000, true, 25);
    let _ = fs_m.update_with_show_delay(2000 + FULLSCREEN_SLIDE_SETTLE_MS, true, 25);
    assert!(fs_m.update_with_show_delay(3000, false, 25).is_empty());
    assert!(fs_m.update_with_show_delay(3010, true, 25).is_empty());
    assert!(!fs_m.has_delayed_show());
    assert!(fs_m.is_os_hidden());
}

#[test]
fn three_monitor_home_indicator_geometry_is_centered_and_never_crosses_bottom_edge() {
    use crate::dpi::{MonitorMetrics, unpack_signed_lparam_xy};

    let left = DisplayDescriptor {
        hmonitor: 0x101,
        is_primary: false,
        metrics: MonitorMetrics::from_raw(-1920, 0, 0, 1080, 96),
    };
    let right_primary = DisplayDescriptor {
        hmonitor: 0x102,
        is_primary: true,
        metrics: MonitorMetrics::from_raw(0, 0, 2560, 1440, 144), // 150% DPI
    };
    let bottom = DisplayDescriptor {
        hmonitor: 0x103,
        is_primary: false,
        metrics: MonitorMetrics::from_raw(0, 1440, 1920, 2520, 96),
    };
    let topo = MonitorTopology::from_descriptors(vec![left, right_primary, bottom]);

    let g_left = compute_home_indicator_geometry(&left, &topo);
    let g_right = compute_home_indicator_geometry(&right_primary, &topo);
    let g_bottom = compute_home_indicator_geometry(&bottom, &topo);

    // 1. Strict bottom hard wall: `bottom <= mon.rc_monitor.bottom`, zero bleed into lower screen!
    assert_eq!(g_left.window_rect_px.bottom, 1080);
    assert_eq!(g_left.pill_hit_screen_rect_px.bottom, 1080);
    assert_eq!(g_right.window_rect_px.bottom, 1440);
    assert_eq!(g_right.pill_hit_screen_rect_px.bottom, 1440);
    assert_eq!(g_bottom.window_rect_px.bottom, 2520);
    assert_eq!(g_bottom.pill_hit_screen_rect_px.bottom, 2520);

    // 2. Exact physical dimensions: 168x16 DIP hit zone inside 180x20 DIP window, 134x5 visual @ 7 DIP gap.
    assert_eq!(g_left.pill_hit_screen_rect_px.width(), 168);
    assert_eq!(g_left.pill_hit_screen_rect_px.height(), 16);
    assert_eq!(g_left.window_rect_px.width(), 180);
    assert_eq!(g_left.window_rect_px.height(), 20);
    assert_eq!(g_left.visual_capsule_screen_rect_px.width(), 134);
    assert_eq!(g_left.visual_capsule_screen_rect_px.height(), 5);
    assert_eq!(1080 - g_left.visual_capsule_screen_rect_px.bottom, 7);

    // 150% DPI right primary -> 252x24 px hit rect inside 270x30 px window, centered at x=1280.
    assert_eq!(g_right.pill_hit_screen_rect_px.width(), 252);
    assert_eq!(g_right.pill_hit_screen_rect_px.height(), 24);
    assert_eq!(g_right.pill_hit_screen_rect_px.left, 1280 - 126);
    assert_eq!(g_right.pill_hit_screen_rect_px.right, 1280 + 126);
    assert_eq!(g_right.pill_hit_client_rect_px, (9, 6, 261, 30));

    // Negative X accuracy on left secondary (`center_x = -960`), and signed 16-bit lparam decode.
    assert_eq!(g_left.pill_hit_screen_rect_px.left, -960 - 84);
    assert_eq!(g_left.pill_hit_screen_rect_px.right, -960 + 84);
    let packed_neg = (((-960_i16 as u16) as usize) | ((1072_i16 as u16 as usize) << 16)) as isize;
    let decoded = unpack_signed_lparam_xy(packed_neg);
    assert_eq!(decoded, (-960, 1072));
    assert!(g_left.pill_hit_screen_rect_px.contains_point(decoded.0, decoded.1));

    // Covered seam detection: only right_primary sits above bottom secondary.
    assert!(!g_left.has_covered_bottom_seam);
    assert!(g_right.has_covered_bottom_seam);
    assert!(!g_bottom.has_covered_bottom_seam);
}

#[test]
fn home_indicator_pure_mousemove_wake_seam_passthrough_filter_drag_and_hysteresis() {
    let mut wake = HomeIndicatorWakeMachine::new();

    // 1. RDP pure WM_MOUSEMOVE coordinate trigger (vy = 200 DIP/s, 0 WM_INPUT) -> instant WakeNow!
    let rdp_ok = wake.on_mouse_move(HomeIndicatorMoveInput {
        now_ms: 100,
        cursor_px: (1280, 1432),
        monitor_bottom_px: 1440,
        dpi_scale: 1.5,
        covered_bottom_seam: true,
        left_button_down: false,
        immersive_hidden: false,
        vertical_speed_override_dip_per_sec: Some(200.0),
    });
    assert_eq!(rdp_ok, HomeIndicatorWakeDecision::WakeNow);

    // 2. Covered seam high-speed downward fling (vy = 1600 DIP/s at t=0, crosses to y=1455 at t=16) -> no misfire!
    wake.reset();
    let fling_enter = wake.on_mouse_move(HomeIndicatorMoveInput {
        now_ms: 1000,
        cursor_px: (1280, 1432),
        monitor_bottom_px: 1440,
        dpi_scale: 1.5,
        covered_bottom_seam: true,
        left_button_down: false,
        immersive_hidden: false,
        vertical_speed_override_dip_per_sec: Some(1600.0),
    });
    assert_eq!(
        fling_enter,
        HomeIndicatorWakeDecision::PendingRecheck { deadline_ms: 1028 }
    );
    let crossed_below = wake.evaluate_recheck(1016, Some((1280, 1455)), 1440, false, false);
    assert_eq!(crossed_below, HomeIndicatorWakeDecision::CancelledPassThrough);

    // 3. Fast arrival on covered seam that stays inside upper monitor after 28ms -> wakes Dock!
    wake.reset();
    let _ = wake.on_mouse_move(HomeIndicatorMoveInput {
        now_ms: 2000,
        cursor_px: (1280, 1432),
        monitor_bottom_px: 1440,
        dpi_scale: 1.5,
        covered_bottom_seam: true,
        left_button_down: false,
        immersive_hidden: false,
        vertical_speed_override_dip_per_sec: Some(1600.0),
    });
    assert_eq!(
        wake.evaluate_recheck(2027, Some((1280, 1434)), 1440, false, false),
        HomeIndicatorWakeDecision::PendingRecheck { deadline_ms: 2028 }
    );
    assert_eq!(
        wake.evaluate_recheck(2028, Some((1280, 1434)), 1440, false, false),
        HomeIndicatorWakeDecision::WakeNow
    );

    // 4. External left-button drag suppression (VK_LBUTTON held) -> never wakes Dock!
    wake.reset();
    let drag_suppressed = wake.on_mouse_move(HomeIndicatorMoveInput {
        now_ms: 3000,
        cursor_px: (1280, 1432),
        monitor_bottom_px: 1440,
        dpi_scale: 1.5,
        covered_bottom_seam: false,
        left_button_down: true,
        immersive_hidden: false,
        vertical_speed_override_dip_per_sec: Some(50.0),
    });
    assert_eq!(drag_suppressed, HomeIndicatorWakeDecision::SuppressedLeftDrag);

    // 5. Anti-ping-pong Dock hysteresis: 14 DIP buffer + continuous 320 ms leave delay.
    let keep_open = compute_expanded_dock_keep_open_rect_px_with_margin(
        (800, 1200),
        1440,
        (100.0, 90.0, 500.0, 64.0),
        (100.0, 600.0),
        1.5,
        HOME_INDICATOR_KEEP_OPEN_MARGIN_DIP,
    );
    assert_eq!(keep_open.bottom, 1440, "keep-open box must never cross bottom seam");
    assert!(keep_open.contains_point(800 + 135, 1300)); // inside 14 DIP left buffer (`(100-14)*1.5=129`)

    let mut auto = DockAutoHideMachine::new();
    auto.force_peek_open();
    let leave_stay = auto.update_with_delays(
        DockAutoHideInput {
            now_ms: 1000,
            user_auto_hide: true,
            should_dodge_windows: false,
            cursor_at_bottom_edge: false,
            cursor_in_expanded_dock: false,
            dock_popover_open: false,
        },
        0,
        HOME_INDICATOR_DOCK_HIDE_DELAY_MS,
    );
    assert!(!leave_stay.should_hide);
    let before_320 = auto.update_with_delays(
        DockAutoHideInput {
            now_ms: 1319,
            user_auto_hide: true,
            should_dodge_windows: false,
            cursor_at_bottom_edge: false,
            cursor_in_expanded_dock: false,
            dock_popover_open: false,
        },
        0,
        HOME_INDICATOR_DOCK_HIDE_DELAY_MS,
    );
    assert!(!before_320.should_hide, "must hold Dock open before 320ms");
    let at_320 = auto.update_with_delays(
        DockAutoHideInput {
            now_ms: 1320,
            user_auto_hide: true,
            should_dodge_windows: false,
            cursor_at_bottom_edge: false,
            cursor_in_expanded_dock: false,
            dock_popover_open: false,
        },
        0,
        HOME_INDICATOR_DOCK_HIDE_DELAY_MS,
    );
    assert!(at_320.should_hide, "must retract Dock cleanly once continuous 320ms reached");

    // 6. Immersive game / cursor-hidden detection predicates.
    assert!(!crate::evaluate_immersive_hide(crate::ImmersiveHideInput {
        is_d3d_fullscreen: false,
        cursor_showing: true,
        cursor_clipped_to_game: false,
    }));
    assert!(crate::evaluate_immersive_hide(crate::ImmersiveHideInput {
        is_d3d_fullscreen: false,
        cursor_showing: false,
        cursor_clipped_to_game: false,
    }));
    assert!(crate::evaluate_immersive_hide(crate::ImmersiveHideInput {
        is_d3d_fullscreen: true,
        cursor_showing: true,
        cursor_clipped_to_game: false,
    }));
    assert!(crate::is_clip_rect_confined_to_window(
        ScreenRectPx::new(0, 0, 1920, 1080),
        ScreenRectPx::new(-1920, 0, 2560, 1440),
        Some(ScreenRectPx::new(0, 0, 1920, 1080)),
    ));
}

#[test]
fn fullscreen_transition_machine_survives_ten_toggle_cycles_with_peek_and_rapid_bounce() {
    let mut fsm = FullscreenTransitionMachine::new();
    for cycle in 0..10u64 {
        let base = cycle * 20_000 + 100;

        // 1. Enter fullscreen -> BeginHide + FinishHide sets os_hidden = true.
        let ev_enter = fsm.update_with_show_delay(base, true, 160);
        assert!(
            ev_enter.contains(&FullscreenTransitionEvent::BeginHide),
            "cycle {cycle}: expected BeginHide on fullscreen entry, got {ev_enter:?}"
        );
        let ev_finish_hide = fsm.update_with_show_delay(base + 600, true, 160);
        assert!(
            ev_finish_hide.contains(&FullscreenTransitionEvent::FinishHide),
            "cycle {cycle}: expected FinishHide after hide duration, got {ev_finish_hide:?}"
        );
        assert!(fsm.is_os_hidden(), "cycle {cycle}: os_hidden should be true");

        if cycle % 2 == 0 {
            // 2a. Simulate cursor top-edge peek revealing MenuBar (os_hidden = false),
            //     followed by a <25 ms transient false -> true focus bounce.
            fsm.set_os_hidden(false);
            let ev_leave = fsm.update_with_show_delay(base + 700, false, 160);
            assert!(ev_leave.is_empty());
            assert!(!fsm.is_os_hidden());

            let ev_reenter = fsm.update_with_show_delay(base + 715, true, 160);
            assert!(
                ev_reenter.contains(&FullscreenTransitionEvent::BeginHide),
                "cycle {cycle}: bounce after peek must re-emit BeginHide instead of staying stuck visible"
            );
            let ev_finish_rehide = fsm.update_with_show_delay(base + 1_300, true, 160);
            assert!(
                ev_finish_rehide.contains(&FullscreenTransitionEvent::FinishHide),
                "cycle {cycle}: bounce re-enter must finish hide"
            );
            assert!(fsm.is_os_hidden());
        } else {
            // 2b. Normal <25 ms transient bounce while still hidden keeps os_hidden = true.
            let ev_leave = fsm.update_with_show_delay(base + 700, false, 160);
            assert!(ev_leave.is_empty());
            let _ = fsm.update_with_show_delay(base + 715, true, 160);
            assert!(fsm.is_os_hidden());
        }

        // 3. Exit fullscreen completely past show_delay + transition duration so next cycle starts clean.
        assert!(fsm.update_with_show_delay(base + 2_000, false, 160).is_empty());
        let ev_begin_show = fsm.update_with_show_delay(base + 2_250, false, 160);
        assert!(
            ev_begin_show.contains(&FullscreenTransitionEvent::BeginShow),
            "cycle {cycle}: expected BeginShow after delay, got {ev_begin_show:?}"
        );
        let ev_finish_show = fsm.update_with_show_delay(base + 2_850, false, 160);
        assert!(
            ev_finish_show.contains(&FullscreenTransitionEvent::FinishShow),
            "cycle {cycle}: expected FinishShow after show transition, got {ev_finish_show:?}"
        );
        assert!(!fsm.is_os_hidden());
    }
}

#[test]
fn game_mode_lock_state_isolates_enabled_and_focused_monitor() {
    let off = GameModeLockState::new(false, Some(0x100));
    assert!(!off.is_active());
    assert!(!off.locks_monitor(0x100));
    assert!(!off.locks_monitor(0));
    assert_eq!(off.blocked_monitor(), None);

    let on_no_focus = GameModeLockState::new(true, None);
    assert!(!on_no_focus.is_active());
    assert!(!on_no_focus.locks_monitor(0x100));
    assert!(!on_no_focus.locks_monitor(0));
    assert_eq!(on_no_focus.blocked_monitor(), None);

    let on_mon1 = GameModeLockState::new(true, Some(0x100));
    assert!(on_mon1.is_active());
    assert!(on_mon1.locks_monitor(0x100));
    assert!(on_mon1.locks_monitor(0));
    assert!(!on_mon1.locks_monitor(0x200));
    assert_eq!(on_mon1.blocked_monitor(), Some(0x100));
}

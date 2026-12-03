use super::*;

#[test]
fn menubar_gesture_fsm_covers_sticky_and_press_drag_release() {
    let mut fsm = MenuBarGestureFsm::new();
    assert_eq!(fsm.state(), &MenuBarGestureState::Closed);

    // Mode 1: quick click (< 400ms) inside original title -> OpenSticky, then hover switch.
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
        MenuBarGestureAction::SwitchMenu { title_idx: 2 }
    );
    assert_eq!(
        fsm.state(),
        &MenuBarGestureState::OpenSticky {
            active_title_idx: 2
        }
    );
    fsm.reset();

    // Mode 2: press -> drag across title -> drag into enabled Popover item -> release executes!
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
        MenuBarGestureAction::SwitchMenu { title_idx: 3 }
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
            title_idx: 3,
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

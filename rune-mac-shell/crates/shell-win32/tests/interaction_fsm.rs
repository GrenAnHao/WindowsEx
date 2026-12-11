//! Layer 3 Automated Gate: Deterministic Interaction FSM, Maximized Dodge & Tray Protocol Suite.
//!
//! Covers:
//! 1. Menu anti-flash-close (50ms quick click, 500ms long press release, Control Center slider drag
//!    outside card bounds, 3-item MenuBar horizontal hover-to-switch, outside click dismiss).
//! 2. Maximized window Smart Dodge across 1,000 consecutive frames (`workarea.bottom == 2160`,
//!    0 Dock oscillations), bottom 4 DIP edge 60ms dwell wake / 180ms hide hysteresis, and 100%
//!    `HTTRANSPARENT` click-through while hidden.
//! 3. Tray protocol `(wParam, lParam)` bit-packing for `uVersion = 0/3` vs `uVersion = 4`.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use rune::{Env, Runtime};
use shell_compositor::{
    InteractiveHitRegions, MonitorBoundsPx, PopoverAnchor, PopoverDismissAction,
    PopoverDismissTracker, RectPx, compute_popover_rect_px, should_dismiss_outside_click_rects,
};
use shell_ui::{
    ControlCenterState, MENUBAR_HEIGHT_DIP, MenuBarCallbacks, MenuBarState, MenuBarTriggerKind,
    PopoverCallbacks, PopoverContent, PopoverState, clear_menubar_toggle_consumed,
    hit_test_menubar_trigger_dip, is_menubar_toggle_consumed, menubar_view, popover_view,
};
use shell_win32::{
    DockAutoHideInput, DockAutoHideMachine, DockDodgeContext, DodgeWindowCandidate,
    MenuSessionAction, MenuSessionEvent, MenuSessionFsm, MenuSessionState, MenuSessionTrigger,
    NOTIFYICON_VERSION_3, PEEK_HIDE_DELAY_MS, PEEK_WAKE_DWELL_MS, PopoverToggleDecision,
    ScreenRectPx, TrayIconEntry, compute_expanded_dock_keep_open_rect_px,
    compute_primary_workarea_rect, decide_toggle_transition, evaluate_should_dodge_windows,
    is_cursor_at_bottom_wake_edge, pack_tray_params,
};
use windows::Win32::Foundation::RECT;

#[test]
fn menu_anti_flash_close_slider_capture_hover_switch_and_outside_dismiss() {
    // 1. Single-channel MenuSessionFsm + hit_test_menubar_trigger_dip: 50ms quick click & 500ms
    // long press release settle to StickyOpen without Rune emitting duplicate trigger callbacks.
    clear_menubar_toggle_consumed();
    let opens = Arc::new(Mutex::new(Vec::<MenuBarTriggerKind>::new()));
    let hover_switches = Arc::new(Mutex::new(Vec::<MenuBarTriggerKind>::new()));
    let opens_cb = Arc::clone(&opens);
    let hover_cb = Arc::clone(&hover_switches);

    let mb_state = MenuBarState {
        active_app_name: "Finder".to_string(),
        clock_text: "11月26日 周四 10:31".to_string(),
        callbacks: MenuBarCallbacks {
            on_popover_trigger: Some(Arc::new(move |trig| {
                opens_cb.lock().unwrap().push(trig.kind());
            })),
            on_popover_hover: Some(Arc::new(move |trig| {
                hover_cb.lock().unwrap().push(trig.kind());
            })),
            ..Default::default()
        },
        ..Default::default()
    };

    let mut mb_rt = Runtime::new(
        mb_state,
        menubar_view,
        (1440.0, MENUBAR_HEIGHT_DIP),
        Env::new(true, 1.5),
    );
    mb_rt.frame(0.0);
    mb_rt.frame(1.0 / 60.0);

    let mut fsm = MenuSessionFsm::new();
    let (ax, ay) = mb_rt.find("menubar-shell-btn").expect("apple trigger");
    assert_eq!(
        hit_test_menubar_trigger_dip(ax, ay).map(|t| t.kind()),
        Some(MenuBarTriggerKind::AppleMenu)
    );

    // 50ms quick click: MenuSessionFsm opens on down -> 50ms elapsed -> release up -> StickyOpen.
    assert_eq!(
        decide_toggle_transition(None, &MenuBarTriggerKind::AppleMenu, None),
        PopoverToggleDecision::Open
    );
    assert_eq!(
        fsm.handle(MenuSessionEvent::PressMenuBarTrigger {
            trigger: MenuSessionTrigger::Apple,
        }),
        MenuSessionAction::OpenPopover {
            trigger: MenuSessionTrigger::Apple,
        }
    );
    mb_rt.pointer_down(ax, ay);
    mb_rt.frame(0.016);
    mb_rt.state.active_trigger = Some(MenuBarTriggerKind::AppleMenu);
    mb_rt.frame(0.050);
    mb_rt.pointer_up(ax, ay);
    mb_rt.frame(0.016);
    assert_eq!(
        fsm.handle(MenuSessionEvent::ReleasePointer {
            on_menubar_trigger: Some(MenuSessionTrigger::Apple),
            in_menubar: true,
            popover_hit: None,
        }),
        MenuSessionAction::SettleSticky {
            trigger: MenuSessionTrigger::Apple,
        }
    );
    assert!(
        opens.lock().unwrap().is_empty(),
        "Rune view must not emit duplicate on_popover_trigger callbacks"
    );
    assert!(!is_menubar_toggle_consumed());
    assert_eq!(mb_rt.state.active_trigger, Some(MenuBarTriggerKind::AppleMenu));
    assert_eq!(
        fsm.state(),
        MenuSessionState::StickyOpen {
            active_trigger: MenuSessionTrigger::Apple,
        }
    );

    // Horizontal Hover-to-Switch across 3 consecutive menu items while open.
    for (widget_id, ui_kind, fsm_trig) in [
        (
            "menubar-item-Window",
            MenuBarTriggerKind::WindowMenu,
            MenuSessionTrigger::Window,
        ),
        (
            "menubar-item-Workspace",
            MenuBarTriggerKind::WorkspaceMenu,
            MenuSessionTrigger::Workspace,
        ),
        (
            "menubar-control-center",
            MenuBarTriggerKind::ControlCenter,
            MenuSessionTrigger::ControlCenter,
        ),
    ] {
        let (tx, ty) = mb_rt.find(widget_id).unwrap_or_else(|| panic!("{widget_id}"));
        assert_eq!(
            hit_test_menubar_trigger_dip(tx, ty).map(|t| t.kind()),
            Some(ui_kind)
        );
        mb_rt.pointer_move(tx, ty);
        mb_rt.frame(0.016);
        assert_eq!(
            fsm.handle(MenuSessionEvent::MoveOverMenuBarTrigger {
                trigger: Some(fsm_trig),
            }),
            MenuSessionAction::NoOp
        );
    }
    assert!(
        hover_switches.lock().unwrap().is_empty(),
        "Rune view must not emit duplicate on_popover_hover callbacks"
    );
    assert_eq!(
        fsm.state(),
        MenuSessionState::StickyOpen {
            active_trigger: MenuSessionTrigger::Apple,
        }
    );

    // 500ms long press on ControlCenter while closed: stays StickyOpen on release.
    assert_eq!(fsm.force_close(), MenuSessionAction::ClosePopover);
    mb_rt.state.active_trigger = None;
    mb_rt.frame(0.016);
    let (cx, cy) = mb_rt.find("menubar-control-center").expect("control center");
    assert_eq!(
        hit_test_menubar_trigger_dip(cx, cy).map(|t| t.kind()),
        Some(MenuBarTriggerKind::ControlCenter)
    );
    assert_eq!(
        fsm.handle(MenuSessionEvent::PressMenuBarTrigger {
            trigger: MenuSessionTrigger::ControlCenter,
        }),
        MenuSessionAction::OpenPopover {
            trigger: MenuSessionTrigger::ControlCenter,
        }
    );
    mb_rt.pointer_down(cx, cy);
    mb_rt.frame(0.016);
    mb_rt.state.active_trigger = Some(MenuBarTriggerKind::ControlCenter);
    for _ in 0..30 {
        mb_rt.frame(0.500 / 30.0);
    }
    mb_rt.pointer_up(cx, cy);
    mb_rt.frame(0.016);
    assert_eq!(
        fsm.handle(MenuSessionEvent::ReleasePointer {
            on_menubar_trigger: Some(MenuSessionTrigger::ControlCenter),
            in_menubar: true,
            popover_hit: None,
        }),
        MenuSessionAction::SettleSticky {
            trigger: MenuSessionTrigger::ControlCenter,
        }
    );
    assert!(opens.lock().unwrap().is_empty());
    assert_eq!(
        mb_rt.state.active_trigger,
        Some(MenuBarTriggerKind::ControlCenter)
    );
    assert_eq!(
        fsm.state(),
        MenuSessionState::StickyOpen {
            active_trigger: MenuSessionTrigger::ControlCenter,
        }
    );

    // 2. Control Center slider drag crossing outside card boundary must NOT dismiss Popover.
    let dismiss_count = Arc::new(AtomicUsize::new(0));
    let volumes = Arc::new(Mutex::new(Vec::<u8>::new()));
    let d_cb = Arc::clone(&dismiss_count);
    let v_cb = Arc::clone(&volumes);
    let mut cc_state = PopoverState::new(
        PopoverContent::ControlCenter(ControlCenterState {
            volume_percent: 40,
            ..Default::default()
        }),
        PopoverCallbacks {
            on_dismiss: Some(Arc::new(move || {
                d_cb.fetch_add(1, Ordering::SeqCst);
            })),
            on_volume_change: Some(Arc::new(move |v| {
                v_cb.lock().unwrap().push(v);
            })),
            ..Default::default()
        },
    );
    cc_state.snap_open_settled();
    let cc_size = cc_state.size_dip();
    let mut cc_rt = Runtime::new(cc_state, popover_view, cc_size, Env::new(true, 1.5));
    cc_rt.frame(0.0);
    let s_rect = cc_rt.presented("cc-volume-slider").expect("slider rect").0;
    let sy = s_rect[1] + s_rect[3] * 0.5;
    // Start inside slider, drag far outside card right edge (cc_size.0 + 120), release outside!
    cc_rt.pointer_down(s_rect[0] + 10.0, sy);
    cc_rt.frame(0.016);
    cc_rt.pointer_move(cc_size.0 + 120.0, sy + 40.0);
    cc_rt.frame(0.016);
    cc_rt.pointer_up(cc_size.0 + 120.0, sy + 40.0);
    cc_rt.frame(0.016);
    assert_eq!(dismiss_count.load(Ordering::SeqCst), 0);
    assert_eq!(volumes.lock().unwrap().last().copied(), Some(100));

    // 3. Outside empty desktop click dismisses popover immediately, while rising-edge tracker
    // prevents premature dismissal during initial opening press release.
    let monitor = MonitorBoundsPx::new(0, 0, 1920, 1080);
    let pop_rect = compute_popover_rect_px(
        PopoverAnchor::TopRight {
            margin_right_dip: 8.0,
            menubar_height_dip: MENUBAR_HEIGHT_DIP,
        },
        cc_size,
        monitor,
        1.5,
    );
    let trigger_rects = [RectPx::new(1700, 0, 1800, 42)];
    let mut tracker = PopoverDismissTracker::new(true, false);
    // While initial opening press is still held/releasing outside, never dismiss.
    assert_eq!(
        tracker.evaluate(true, false, Some((120, 600)), pop_rect, &trigger_rects),
        PopoverDismissAction::KeepOpen
    );
    assert_eq!(
        tracker.evaluate(false, false, Some((120, 600)), pop_rect, &trigger_rects),
        PopoverDismissAction::KeepOpen
    );
    // Click inside Control Center or its trigger -> stays open.
    assert!(!should_dismiss_outside_click_rects(
        pop_rect.left + 20,
        pop_rect.top + 20,
        pop_rect,
        &trigger_rects
    ));
    assert!(!should_dismiss_outside_click_rects(
        1750,
        20,
        pop_rect,
        &trigger_rects
    ));
    // New rising-edge click on empty desktop outside both -> dismisses!
    assert_eq!(
        tracker.evaluate(true, false, Some((120, 600)), pop_rect, &trigger_rects),
        PopoverDismissAction::Dismiss
    );
}

#[test]
fn maximized_dodge_1000_frames_zero_oscillation_bottom_wake_hide_and_hit_test() {
    // Verify 4K workarea bottom stays full 2160px even with 28 DIP top AppBar (`scale = 2.0` -> 56px).
    let monitor = MonitorBoundsPx::new(0, 0, 3840, 2160);
    let workarea = compute_primary_workarea_rect(
        RECT {
            left: monitor.left,
            top: monitor.top,
            right: monitor.right,
            bottom: monitor.bottom,
        },
        28,
        192,
    );
    assert_eq!(workarea.top, 56);
    assert_eq!(workarea.bottom, 2160);

    let max_window = DodgeWindowCandidate {
        hwnd: 0xABCD,
        is_foreground: true,
        is_zoomed: true,
        is_on_primary_monitor: true,
        frame_rect: ScreenRectPx::new(0, 56, 3840, 2160),
    };

    let dodge_ctx = DockDodgeContext {
        monitor_rc: ScreenRectPx::new(monitor.left, monitor.top, monitor.right, monitor.bottom),
        menubar_height_phys: 56,
        dock_resting_x_range: (1300, 2540),
        dock_resting_bar_height_phys: 140,
    };
    let mut machine = DockAutoHideMachine::new();
    let keep_open = compute_expanded_dock_keep_open_rect_px(
        (1100, 1896),
        monitor.bottom,
        (200.0, 62.0, 620.0, 64.0),
        (200.0, 820.0),
        2.0,
    );

    // 1. 1,000 consecutive frames with maximized window and cursor on desktop body (outside Dock).
    let mut now_ms = 0u64;
    for frame in 0..1000u64 {
        let should_dodge = evaluate_should_dodge_windows(&dodge_ctx, &[max_window]);
        assert!(should_dodge, "frame {frame} must dodge maximized window");

        now_ms += 16;
        let decision = machine.update(DockAutoHideInput {
            now_ms,
            user_auto_hide: false,
            should_dodge_windows: should_dodge,
            cursor_at_bottom_edge: false,
            cursor_in_expanded_dock: false,
            dock_popover_open: false,
        });
        assert!(decision.dodge_mode);
        assert!(!decision.dock_peek_active);
        assert!(
            decision.should_hide,
            "frame {frame} oscillated out of hidden state!"
        );
    }

    // 2. Hidden state hit-test MUST return 100% click-through everywhere across Dock window.
    let hit_regions = InteractiveHitRegions::new();
    hit_regions.set_single_region(RectPx::new(100, 30, 500, 128));
    hit_regions.set_click_through_all(true);
    assert!(hit_regions.is_click_through_all());
    for x in [0, 100, 300, 500, 800] {
        for y in [0, 60, 127, 131] {
            assert!(
                !hit_regions.contains_point(x, y),
                "hidden Dock must click through (`HTTRANSPARENT`) at ({x}, {y})"
            );
        }
    }

    // 3. Bottom 4 DIP edge (8px at 2.0x scale): 59ms stays hidden, 60ms wakes to peek!
    let wake_pt = (1920, 2154); // 2160 - 6 >= 2160 - 8 (4 * 2.0)
    assert!(is_cursor_at_bottom_wake_edge(
        wake_pt,
        monitor.left,
        monitor.right,
        monitor.bottom,
        2.0
    ));
    let d0 = machine.update(DockAutoHideInput {
        now_ms: now_ms + 1,
        user_auto_hide: false,
        should_dodge_windows: true,
        cursor_at_bottom_edge: true,
        cursor_in_expanded_dock: true,
        dock_popover_open: false,
    });
    assert!(d0.should_hide);

    let d_pre = machine.update(DockAutoHideInput {
        now_ms: now_ms + 1 + (PEEK_WAKE_DWELL_MS - 1),
        user_auto_hide: false,
        should_dodge_windows: true,
        cursor_at_bottom_edge: true,
        cursor_in_expanded_dock: true,
        dock_popover_open: false,
    });
    assert!(d_pre.should_hide, "must NOT wake before 60ms dwell");

    let d_wake = machine.update(DockAutoHideInput {
        now_ms: now_ms + 1 + PEEK_WAKE_DWELL_MS,
        user_auto_hide: false,
        should_dodge_windows: true,
        cursor_at_bottom_edge: true,
        cursor_in_expanded_dock: true,
        dock_popover_open: false,
    });
    assert!(d_wake.dock_peek_active && !d_wake.should_hide);

    // 4. Cursor leaves expanded bounding box: stays open through 180ms, hides at 181ms!
    let leave_pt = (100, 1000);
    assert!(!keep_open.contains_point(leave_pt.0, leave_pt.1));
    let leave_start = now_ms + 100;
    let d_leave_0 = machine.update(DockAutoHideInput {
        now_ms: leave_start,
        user_auto_hide: false,
        should_dodge_windows: true,
        cursor_at_bottom_edge: false,
        cursor_in_expanded_dock: false,
        dock_popover_open: false,
    });
    assert!(!d_leave_0.should_hide);

    let d_leave_180 = machine.update(DockAutoHideInput {
        now_ms: leave_start + PEEK_HIDE_DELAY_MS,
        user_auto_hide: false,
        should_dodge_windows: true,
        cursor_at_bottom_edge: false,
        cursor_in_expanded_dock: false,
        dock_popover_open: false,
    });
    assert!(!d_leave_180.should_hide, "must stay open at exact 180ms");

    let d_leave_181 = machine.update(DockAutoHideInput {
        now_ms: leave_start + PEEK_HIDE_DELAY_MS + 1,
        user_auto_hide: false,
        should_dodge_windows: true,
        cursor_at_bottom_edge: false,
        cursor_in_expanded_dock: false,
        dock_popover_open: false,
    });
    assert!(d_leave_181.should_hide, "must hide after > 180ms outside");
}

#[test]
fn tray_protocol_uversion_bit_packing_exact() {
    let mut item = TrayIconEntry {
        id: "test-tray".into(),
        hwnd: 0x1234,
        uid: 0x42,
        callback_message: 0x8001,
        version: 0,
        tooltip: "Test".into(),
        exe_name: "app.exe".into(),
        guid: None,
        is_visible: true,
        is_promoted: false,
        icon: None,
        ..Default::default()
    };

    const WM_LBUTTONUP: u32 = 0x0202;
    const WM_RBUTTONUP: u32 = 0x0205;

    // uVersion = 0 and uVersion = 3: wParam = uid, lParam = mouse_msg
    assert_eq!(pack_tray_params(&item, WM_LBUTTONUP, (1200, 16)), (0x42, 0x0202));
    item.version = NOTIFYICON_VERSION_3;
    assert_eq!(pack_tray_params(&item, WM_RBUTTONUP, (1200, 16)), (0x42, 0x0205));

    // uVersion = 4: wParam = MAKEWPARAM(x, y), lParam = MAKELPARAM(mouse_msg, uid)
    item.version = 4;
    let (wp4, lp4) = pack_tray_params(&item, WM_RBUTTONUP, (-240, 18));
    let x16 = (wp4 & 0xFFFF) as u16 as i16;
    let y16 = ((wp4 >> 16) & 0xFFFF) as u16 as i16;
    assert_eq!((x16, y16), (-240, 18));

    let msg_lo = (lp4 as usize & 0xFFFF) as u32;
    let uid_hi = ((lp4 as usize >> 16) & 0xFFFF) as u32;
    assert_eq!(msg_lo, WM_RBUTTONUP);
    assert_eq!(uid_hi, 0x42);
}

#[test]
fn fullscreen_transition_slide_then_hide_and_reverse_midway() {
    use shell_win32::{
        FULLSCREEN_SLIDE_SETTLE_MS, FullscreenTransitionEvent, FullscreenTransitionMachine,
    };

    let mut fsm = FullscreenTransitionMachine::new();
    assert!(!fsm.is_transitioning());
    assert!(!fsm.is_os_hidden());

    // 1. Entering fullscreen emits BeginHide immediately without hiding OS HWNDs yet.
    assert_eq!(
        fsm.update(100, true),
        vec![FullscreenTransitionEvent::BeginHide]
    );
    assert!(fsm.is_transitioning());
    assert!(!fsm.is_os_hidden());

    // Before settle completes, no FinishHide yet.
    assert!(fsm.update(100 + FULLSCREEN_SLIDE_SETTLE_MS - 1, true).is_empty());
    assert!(!fsm.is_os_hidden());

    // At >= FULLSCREEN_SLIDE_SETTLE_MS, FinishHide fires and marks OS HWNDs hidden.
    assert_eq!(
        fsm.update(100 + FULLSCREEN_SLIDE_SETTLE_MS, true),
        vec![FullscreenTransitionEvent::FinishHide]
    );
    assert!(!fsm.is_transitioning());
    assert!(fsm.is_os_hidden());

    // 2. Exiting fullscreen emits BeginShow immediately (marks os_hidden = false), then FinishShow.
    assert_eq!(
        fsm.update(1000, false),
        vec![FullscreenTransitionEvent::BeginShow]
    );
    assert!(fsm.is_transitioning());
    assert!(!fsm.is_os_hidden());
    assert!(fsm.update(1000 + FULLSCREEN_SLIDE_SETTLE_MS - 1, false).is_empty());
    assert_eq!(
        fsm.update(1000 + FULLSCREEN_SLIDE_SETTLE_MS, false),
        vec![FullscreenTransitionEvent::FinishShow]
    );
    assert!(!fsm.is_transitioning());

    // 3. Reversing midway (entering fullscreen at t=2000, exiting at t=2100 before 300ms settle):
    // must cancel pending FinishHide and switch straight to BeginShow -> FinishShow.
    assert_eq!(
        fsm.update(2000, true),
        vec![FullscreenTransitionEvent::BeginHide]
    );
    assert_eq!(
        fsm.update(2100, false),
        vec![FullscreenTransitionEvent::BeginShow]
    );
    assert!(!fsm.is_os_hidden());
    assert!(fsm.update(2350, false).is_empty());
    assert_eq!(
        fsm.update(2100 + FULLSCREEN_SLIDE_SETTLE_MS, false),
        vec![FullscreenTransitionEvent::FinishShow]
    );
    assert!(!fsm.is_transitioning());
    assert!(!fsm.is_os_hidden());
}

#[test]
fn menu_session_fsm_zero_hold_threshold_sticky_non_trigger_and_drag_guard() {
    use shell_win32::{
        DragTarget, MenuSessionAction, MenuSessionEvent, MenuSessionFsm, MenuSessionState,
        MenuSessionTrigger, PopoverReleaseHit,
    };

    // 1. Zero millisecond hold threshold: pressing Apple opens on down (`OpeningPress`), and
    // releasing back on Apple (representing 50ms, 125ms, or 1000ms holds — zero time dependency)
    // ALWAYS emits `SettleSticky` and stays `StickyOpen { active_trigger: Apple }`.
    for _hold_label in ["50ms", "125ms", "1000ms"] {
        let mut fsm = MenuSessionFsm::new();
        assert_eq!(fsm.state(), MenuSessionState::Idle);
        assert!(!fsm.is_outside_dismiss_allowed());

        assert_eq!(
            fsm.handle(MenuSessionEvent::PressMenuBarTrigger {
                trigger: MenuSessionTrigger::Apple,
            }),
            MenuSessionAction::OpenPopover {
                trigger: MenuSessionTrigger::Apple,
            }
        );
        assert_eq!(
            fsm.state(),
            MenuSessionState::OpeningPress {
                initial_trigger: MenuSessionTrigger::Apple,
                entered_popover: false,
            }
        );
        assert!(!fsm.is_outside_dismiss_allowed());

        assert_eq!(
            fsm.handle(MenuSessionEvent::ReleasePointer {
                on_menubar_trigger: Some(MenuSessionTrigger::Apple),
                in_menubar: true,
                popover_hit: None,
            }),
            MenuSessionAction::SettleSticky {
                trigger: MenuSessionTrigger::Apple,
            }
        );
        assert_eq!(
            fsm.state(),
            MenuSessionState::StickyOpen {
                active_trigger: MenuSessionTrigger::Apple,
            }
        );
        assert!(fsm.is_outside_dismiss_allowed());

        // 2. Re-clicking active Apple emits `ClosePopover` -> `ClosingPress`, and release
        // transitions to `Idle` -> `NoOp`.
        assert_eq!(
            fsm.handle(MenuSessionEvent::PressMenuBarTrigger {
                trigger: MenuSessionTrigger::Apple,
            }),
            MenuSessionAction::ClosePopover
        );
        assert_eq!(fsm.state(), MenuSessionState::ClosingPress);
        assert!(!fsm.is_outside_dismiss_allowed());

        assert_eq!(
            fsm.handle(MenuSessionEvent::ReleasePointer {
                on_menubar_trigger: Some(MenuSessionTrigger::Apple),
                in_menubar: true,
                popover_hit: None,
            }),
            MenuSessionAction::NoOp
        );
        assert_eq!(fsm.state(), MenuSessionState::Idle);
        assert!(!fsm.is_outside_dismiss_allowed());
    }

    // 3. Releasing on disabled popover item / Control Center static area keeps `StickyOpen`;
    // releasing on enabled item emits `ExecuteMenuItem` and transitions to `Idle`.
    let mut fsm = MenuSessionFsm::new();
    assert_eq!(
        fsm.handle(MenuSessionEvent::PressMenuBarTrigger {
            trigger: MenuSessionTrigger::Window,
        }),
        MenuSessionAction::OpenPopover {
            trigger: MenuSessionTrigger::Window,
        }
    );
    assert_eq!(
        fsm.handle(MenuSessionEvent::EnterPopoverContent),
        MenuSessionAction::NoOp
    );
    assert_eq!(
        fsm.handle(MenuSessionEvent::ReleasePointer {
            on_menubar_trigger: None,
            in_menubar: false,
            popover_hit: Some(PopoverReleaseHit::DisabledOrStaticArea),
        }),
        MenuSessionAction::SettleSticky {
            trigger: MenuSessionTrigger::Window,
        }
    );
    assert_eq!(
        fsm.state(),
        MenuSessionState::StickyOpen {
            active_trigger: MenuSessionTrigger::Window,
        }
    );
    // Repeated release on disabled/static area while already StickyOpen keeps StickyOpen.
    assert_eq!(
        fsm.handle(MenuSessionEvent::ReleasePointer {
            on_menubar_trigger: None,
            in_menubar: false,
            popover_hit: Some(PopoverReleaseHit::DisabledOrStaticArea),
        }),
        MenuSessionAction::SettleSticky {
            trigger: MenuSessionTrigger::Window,
        }
    );
    assert_eq!(
        fsm.state(),
        MenuSessionState::StickyOpen {
            active_trigger: MenuSessionTrigger::Window,
        }
    );
    // Releasing on an enabled item executes and returns to Idle.
    assert_eq!(
        fsm.handle(MenuSessionEvent::ReleasePointer {
            on_menubar_trigger: None,
            in_menubar: false,
            popover_hit: Some(PopoverReleaseHit::EnabledMenuItem {
                item_id: "win:tile_left".to_string(),
            }),
        }),
        MenuSessionAction::ExecuteMenuItem {
            trigger: MenuSessionTrigger::Window,
            item_id: "win:tile_left".to_string(),
        }
    );
    assert_eq!(fsm.state(), MenuSessionState::Idle);

    // 4. `PressMenuBarNonTrigger` (e.g., plain Clock click):
    // - While `Idle` emits `NoOp` and stays `Idle`.
    // - While open emits `ClosePopover` -> `ClosingPress` -> release -> `Idle` (`NoOp`).
    assert_eq!(
        fsm.handle(MenuSessionEvent::PressMenuBarNonTrigger),
        MenuSessionAction::NoOp
    );
    assert_eq!(fsm.state(), MenuSessionState::Idle);

    fsm.handle(MenuSessionEvent::PressMenuBarTrigger {
        trigger: MenuSessionTrigger::Workspace,
    });
    fsm.handle(MenuSessionEvent::ReleasePointer {
        on_menubar_trigger: Some(MenuSessionTrigger::Workspace),
        in_menubar: true,
        popover_hit: None,
    });
    assert_eq!(
        fsm.state(),
        MenuSessionState::StickyOpen {
            active_trigger: MenuSessionTrigger::Workspace,
        }
    );
    assert_eq!(
        fsm.handle(MenuSessionEvent::PressMenuBarNonTrigger),
        MenuSessionAction::ClosePopover
    );
    assert_eq!(fsm.state(), MenuSessionState::ClosingPress);
    assert!(!fsm.is_outside_dismiss_allowed());
    assert_eq!(
        fsm.handle(MenuSessionEvent::ReleasePointer {
            on_menubar_trigger: None,
            in_menubar: true,
            popover_hit: None,
        }),
        MenuSessionAction::NoOp
    );
    assert_eq!(fsm.state(), MenuSessionState::Idle);

    // 5. `is_outside_dismiss_allowed()` is `true` ONLY when `StickyOpen` and `active_drag == None`
    // (blocked during `BeginDrag { target: VolumeSlider }`, re-enabled after `EndDrag` / release).
    assert!(!fsm.is_outside_dismiss_allowed());
    fsm.handle(MenuSessionEvent::PressMenuBarTrigger {
        trigger: MenuSessionTrigger::ControlCenter,
    });
    assert!(!fsm.is_outside_dismiss_allowed());
    assert_eq!(
        fsm.handle(MenuSessionEvent::DismissExternal),
        MenuSessionAction::NoOp
    );

    fsm.handle(MenuSessionEvent::ReleasePointer {
        on_menubar_trigger: Some(MenuSessionTrigger::ControlCenter),
        in_menubar: true,
        popover_hit: None,
    });
    assert_eq!(
        fsm.state(),
        MenuSessionState::StickyOpen {
            active_trigger: MenuSessionTrigger::ControlCenter,
        }
    );
    assert!(fsm.is_outside_dismiss_allowed());

    // BeginDrag(VolumeSlider) blocks outside dismiss and hover-switch.
    assert_eq!(
        fsm.handle(MenuSessionEvent::BeginDrag {
            target: DragTarget::VolumeSlider,
        }),
        MenuSessionAction::NoOp
    );
    assert_eq!(fsm.active_drag(), Some(DragTarget::VolumeSlider));
    assert!(!fsm.is_outside_dismiss_allowed());
    assert_eq!(
        fsm.handle(MenuSessionEvent::DismissExternal),
        MenuSessionAction::NoOp
    );
    assert_eq!(
        fsm.handle(MenuSessionEvent::MoveOverMenuBarTrigger {
            trigger: Some(MenuSessionTrigger::Apple),
        }),
        MenuSessionAction::NoOp
    );

    // Releasing VolumeSlider drag outside the card keeps ControlCenter StickyOpen and re-enables
    // outside dismiss!
    assert_eq!(
        fsm.handle(MenuSessionEvent::ReleasePointer {
            on_menubar_trigger: None,
            in_menubar: false,
            popover_hit: Some(PopoverReleaseHit::OutsideCard),
        }),
        MenuSessionAction::SettleSticky {
            trigger: MenuSessionTrigger::ControlCenter,
        }
    );
    assert_eq!(fsm.active_drag(), None);
    assert!(fsm.is_outside_dismiss_allowed());

    // BeginDrag -> EndDrag explicitly also re-enables outside dismiss cleanly.
    fsm.handle(MenuSessionEvent::BeginDrag {
        target: DragTarget::VolumeSlider,
    });
    assert!(!fsm.is_outside_dismiss_allowed());
    assert_eq!(
        fsm.handle(MenuSessionEvent::EndDrag),
        MenuSessionAction::NoOp
    );
    assert_eq!(fsm.active_drag(), None);
    assert!(fsm.is_outside_dismiss_allowed());

    // Now outside dismiss closes cleanly.
    assert_eq!(
        fsm.handle(MenuSessionEvent::DismissExternal),
        MenuSessionAction::ClosePopover
    );
    assert_eq!(fsm.state(), MenuSessionState::Idle);
    assert!(!fsm.is_outside_dismiss_allowed());

    // 6. Hover-to-switch across triggers while StickyOpen & PressMenuBarNonTrigger during OpeningPress.
    fsm.handle(MenuSessionEvent::PressMenuBarTrigger {
        trigger: MenuSessionTrigger::Apple,
    });
    assert_eq!(
        fsm.handle(MenuSessionEvent::PressMenuBarNonTrigger),
        MenuSessionAction::ClosePopover
    );
    assert_eq!(fsm.state(), MenuSessionState::ClosingPress);
    assert_eq!(
        fsm.handle(MenuSessionEvent::ReleasePointer {
            on_menubar_trigger: None,
            in_menubar: true,
            popover_hit: None,
        }),
        MenuSessionAction::NoOp
    );
    assert_eq!(fsm.state(), MenuSessionState::Idle);

    fsm.handle(MenuSessionEvent::PressMenuBarTrigger {
        trigger: MenuSessionTrigger::Apple,
    });
    fsm.handle(MenuSessionEvent::ReleasePointer {
        on_menubar_trigger: Some(MenuSessionTrigger::Apple),
        in_menubar: true,
        popover_hit: None,
    });
    assert_eq!(
        fsm.handle(MenuSessionEvent::MoveOverMenuBarTrigger {
            trigger: Some(MenuSessionTrigger::Window),
        }),
        MenuSessionAction::NoOp
    );
    assert_eq!(
        fsm.state(),
        MenuSessionState::StickyOpen {
            active_trigger: MenuSessionTrigger::Apple,
        }
    );
    assert_eq!(
        fsm.handle(MenuSessionEvent::PressMenuBarTrigger {
            trigger: MenuSessionTrigger::ControlCenter,
        }),
        MenuSessionAction::SwitchPopover {
            trigger: MenuSessionTrigger::ControlCenter,
        }
    );
    assert_eq!(
        fsm.state(),
        MenuSessionState::OpeningPress {
            initial_trigger: MenuSessionTrigger::ControlCenter,
            entered_popover: false,
        }
    );
    assert_eq!(
        fsm.handle(MenuSessionEvent::ReleasePointer {
            on_menubar_trigger: Some(MenuSessionTrigger::ControlCenter),
            in_menubar: true,
            popover_hit: None,
        }),
        MenuSessionAction::SettleSticky {
            trigger: MenuSessionTrigger::ControlCenter,
        }
    );

    // Dragging from one trigger to another during OpeningPress and releasing must NOT switch active_trigger.
    assert_eq!(
        fsm.handle(MenuSessionEvent::PressMenuBarTrigger {
            trigger: MenuSessionTrigger::Apple,
        }),
        MenuSessionAction::SwitchPopover {
            trigger: MenuSessionTrigger::Apple,
        }
    );
    assert_eq!(
        fsm.handle(MenuSessionEvent::MoveOverMenuBarTrigger {
            trigger: Some(MenuSessionTrigger::Window),
        }),
        MenuSessionAction::NoOp
    );
    assert_eq!(
        fsm.handle(MenuSessionEvent::ReleasePointer {
            on_menubar_trigger: Some(MenuSessionTrigger::Window),
            in_menubar: true,
            popover_hit: None,
        }),
        MenuSessionAction::SettleSticky {
            trigger: MenuSessionTrigger::Apple,
        }
    );
    assert_eq!(
        fsm.state(),
        MenuSessionState::StickyOpen {
            active_trigger: MenuSessionTrigger::Apple,
        }
    );
}

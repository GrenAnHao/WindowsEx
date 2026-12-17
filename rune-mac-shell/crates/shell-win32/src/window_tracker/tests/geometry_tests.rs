#[test]
fn smart_dodge_geometry_rules_maximized_fullheight_and_overlap() {
    let ctx = DockDodgeContext {
        monitor_rc: ScreenRectPx::new(0, 0, 1920, 1080),
        menubar_height_phys: 28,
        dock_resting_x_range: (660, 1260),
        dock_resting_bar_height_phys: 70, // safe zone top = 1080 - 70 = 1010
    };

    // Empty (desktop / all minimized) -> do not dodge.
    assert!(!evaluate_should_dodge_windows(&ctx, &[]));

    // Normal floating window cleanly above Dock -> do not dodge.
    let floating_clear = DodgeWindowCandidate {
        hwnd: 1,
        is_foreground: true,
        is_zoomed: false,
        is_on_primary_monitor: true,
        frame_rect: ScreenRectPx::new(400, 120, 1500, 960),
    };
    assert!(!evaluate_should_dodge_windows(&ctx, &[floating_clear]));

    // Exact boundary (`bottom == 1010`, not strictly greater) -> do not dodge.
    let exact_edge = DodgeWindowCandidate {
        frame_rect: ScreenRectPx::new(700, 200, 1200, 1010),
        ..floating_clear
    };
    assert!(!evaluate_should_dodge_windows(&ctx, &[exact_edge]));

    // 1px encroachment (`bottom == 1011 > 1010`) intersecting Dock horizontally -> dodge!
    let overlap_1px = DodgeWindowCandidate {
        frame_rect: ScreenRectPx::new(700, 200, 1200, 1011),
        ..floating_clear
    };
    assert!(evaluate_should_dodge_windows(&ctx, &[overlap_1px]));

    // Bottom-left window below safe zone Y, but completely LEFT of Dock resting pill -> do not dodge.
    let bottom_left_clear = DodgeWindowCandidate {
        frame_rect: ScreenRectPx::new(20, 400, 660, 1075),
        ..floating_clear
    };
    assert!(!evaluate_should_dodge_windows(&ctx, &[bottom_left_clear]));

    // Bottom-right window completely RIGHT of Dock resting pill -> do not dodge.
    let bottom_right_clear = DodgeWindowCandidate {
        frame_rect: ScreenRectPx::new(1260, 400, 1900, 1075),
        ..floating_clear
    };
    assert!(!evaluate_should_dodge_windows(&ctx, &[bottom_right_clear]));

    // Maximized (`IsZoomed`) foreground window -> dodge!
    let zoomed_fg = DodgeWindowCandidate {
        hwnd: 2,
        is_foreground: true,
        is_zoomed: true,
        is_on_primary_monitor: true,
        frame_rect: ScreenRectPx::new(0, 28, 1920, 1080),
    };
    assert!(evaluate_should_dodge_windows(&ctx, &[zoomed_fg]));

    // Non-zoomed borderless window spanning work-area height (`top <= 28 + 2`, `bottom >= 1080 - 2`) -> dodge!
    let full_work_height = DodgeWindowCandidate {
        hwnd: 3,
        is_foreground: true,
        is_zoomed: false,
        is_on_primary_monitor: true,
        frame_rect: ScreenRectPx::new(0, 30, 960, 1078),
    };
    assert!(evaluate_should_dodge_windows(&ctx, &[full_work_height]));

    // Topmost visible maximized window on primary while foreground is on secondary monitor -> dodge!
    let secondary_fg = DodgeWindowCandidate {
        hwnd: 4,
        is_foreground: true,
        is_zoomed: false,
        is_on_primary_monitor: false,
        frame_rect: ScreenRectPx::new(1920, 100, 3200, 900),
    };
    let primary_topmost_zoomed = DodgeWindowCandidate {
        hwnd: 5,
        is_foreground: false,
        is_zoomed: true,
        is_on_primary_monitor: true,
        frame_rect: ScreenRectPx::new(0, 28, 1920, 1080),
    };
    assert!(evaluate_should_dodge_windows(
        &ctx,
        &[secondary_fg, primary_topmost_zoomed]
    ));

    // Maximized window ONLY on secondary monitor (nothing on primary) -> do not dodge primary Dock.
    let secondary_zoomed = DodgeWindowCandidate {
        hwnd: 6,
        is_foreground: true,
        is_zoomed: true,
        is_on_primary_monitor: false,
        frame_rect: ScreenRectPx::new(1920, 0, 3840, 1080),
    };
    assert!(!evaluate_should_dodge_windows(&ctx, &[secondary_zoomed]));
}


#[test]
fn geometry_win_event_classification_matches_spec() {
    let geometry_events = [
        EVENT_OBJECT_LOCATIONCHANGE,
        EVENT_SYSTEM_MOVESIZEEND,
        EVENT_SYSTEM_MINIMIZESTART,
        EVENT_SYSTEM_MINIMIZEEND,
    ];
    for ev in geometry_events {
        assert!(
            is_geometry_win_event(ev),
            "expected event {ev:#x} to be classified as geometry event"
        );
        assert!(
            !is_lifecycle_win_event(ev),
            "geometry event {ev:#x} must not overlap lifecycle events"
        );
    }

    let non_geometry_events = [
        EVENT_SYSTEM_FOREGROUND,
        EVENT_OBJECT_SHOW,
        EVENT_OBJECT_HIDE,
        EVENT_OBJECT_NAMECHANGE,
        EVENT_OBJECT_CLOAKED,
        EVENT_OBJECT_UNCLOAKED,
        0,
    ];
    for ev in non_geometry_events {
        assert!(
            !is_geometry_win_event(ev),
            "expected event {ev:#x} NOT to be classified as geometry event"
        );
    }
}


#[test]
fn geometry_coalescer_leading_and_trailing_edges() {
    let mut coalescer = GeometryCoalescer::default();

    // Single event: leading edge fires immediately; expiry with no trailing event is a no-op.
    assert!(coalescer.on_event());
    assert!(!coalescer.on_timer_elapsed());

    // Next isolated event: leading edge fires immediately again.
    assert!(coalescer.on_event());
    // Burst during active 40ms coalesce window: all suppressed into a single trailing flag.
    for _ in 0..5 {
        assert!(!coalescer.on_event());
    }
    // Timer expiry emits exactly one trailing invocation, then resets cleanly.
    assert!(coalescer.on_timer_elapsed());
    assert!(!coalescer.on_timer_elapsed());

    // Subsequent event after quiet period triggers leading edge again.
    assert!(coalescer.on_event());
}


#[test]
fn usable_desktop_rect_respects_autohide_and_resize_duration() {
    let mon = RECT {
        left: 0,
        top: 0,
        right: 2560,
        bottom: 1440,
    };
    // Dock visible: deducts top MenuBar (42px) and bottom Dock reserve (105px).
    let u_vis = usable_desktop_rect(mon, 42, 105, false);
    assert_eq!(
        (u_vis.left, u_vis.top, u_vis.right, u_vis.bottom),
        (0, 42, 2560, 1335)
    );
    // Dock auto-hide: bottom expands to full monitor bottom (1440px).
    let u_hide = usable_desktop_rect(mon, 42, 105, true);
    assert_eq!(
        (u_hide.left, u_hide.top, u_hide.right, u_hide.bottom),
        (0, 42, 2560, 1440)
    );

    let fill = compute_usable_desktop_window_rect(u_vis, DesktopWindowPlacement::Fill, (0, 0, 0, 0));
    assert_eq!((fill.left, fill.top, fill.right, fill.bottom), (0, 42, 2560, 1335));

    let from = RECT {
        left: 100,
        top: 100,
        right: 700,
        bottom: 500,
    };
    let dur_normal = compute_window_resize_duration_ms(from, fill, 96, false);
    assert!((DEFAULT_WINDOW_RESIZE_MIN_MS..=DEFAULT_WINDOW_RESIZE_MAX_MS).contains(&dur_normal));
    assert_eq!(compute_window_resize_duration_ms(from, fill, 96, true), 0);

    let anim = WindowResizeAnimator::new(from, fill, 200, 1000);
    assert_eq!(anim.sample(1000).0, from);
    assert!(!anim.sample(1100).1);
    assert_eq!(anim.sample(1200), (fill, true));
}


#[test]
fn usable_desktop_rect_for_monitor_deducts_dock_only_on_active_dock_monitor() {
    let primary_hmon: isize = 0x1001;
    let right_hmon: isize = 0x2002;
    let mon_primary = RECT {
        left: 0,
        top: 0,
        right: 2560,
        bottom: 1440,
    };
    let mon_right = RECT {
        left: 2560,
        top: 0,
        right: 4480,
        bottom: 1080,
    };
    // Primary @ 150% (menubar=42, dock=105), Right @ 100% (menubar=28, dock=70).
    // 1. Dock on primary: primary deducts 105px, right reaches full 1080px!
    let p_when_dock_primary =
        usable_desktop_rect_for_monitor(primary_hmon, mon_primary, primary_hmon, 42, 105, false);
    let r_when_dock_primary =
        usable_desktop_rect_for_monitor(right_hmon, mon_right, primary_hmon, 28, 70, false);
    assert_eq!(
        (
            p_when_dock_primary.left,
            p_when_dock_primary.top,
            p_when_dock_primary.right,
            p_when_dock_primary.bottom
        ),
        (0, 42, 2560, 1335)
    );
    assert_eq!(
        (
            r_when_dock_primary.left,
            r_when_dock_primary.top,
            r_when_dock_primary.right,
            r_when_dock_primary.bottom
        ),
        (2560, 28, 4480, 1080)
    );

    // 2. Dock migrated to right: primary expands flush to 1440px, right deducts 70px -> 1010px!
    let p_when_dock_right =
        usable_desktop_rect_for_monitor(primary_hmon, mon_primary, right_hmon, 42, 105, false);
    let r_when_dock_right =
        usable_desktop_rect_for_monitor(right_hmon, mon_right, right_hmon, 28, 70, false);
    assert_eq!(
        (
            p_when_dock_right.left,
            p_when_dock_right.top,
            p_when_dock_right.right,
            p_when_dock_right.bottom
        ),
        (0, 42, 2560, 1440)
    );
    assert_eq!(
        (
            r_when_dock_right.left,
            r_when_dock_right.top,
            r_when_dock_right.right,
            r_when_dock_right.bottom
        ),
        (2560, 28, 4480, 1010)
    );

    // 3. Auto-hide enabled on active Dock monitor -> bottom is full monitor height too.
    let r_autohide =
        usable_desktop_rect_for_monitor(right_hmon, mon_right, right_hmon, 28, 70, true);
    assert_eq!(r_autohide.bottom, 1080);

    // 4. Per-monitor fullscreen isolation helper.
    assert!(is_monitor_fullscreen(right_hmon, &[right_hmon]));
    assert!(!is_monitor_fullscreen(primary_hmon, &[right_hmon]));
    assert!(!is_monitor_fullscreen(0, &[right_hmon]));
}


#[test]
fn maximized_only_dodge_ignores_floating_manual_drag_into_dock_strip() {
    let ctx = DockDodgeContext {
        monitor_rc: ScreenRectPx::new(0, 0, 1920, 1080),
        menubar_height_phys: 28,
        dock_resting_x_range: (660, 1260),
        dock_resting_bar_height_phys: 70,
    };
    let manually_dragged_floating = DodgeWindowCandidate {
        hwnd: 1,
        is_foreground: true,
        is_zoomed: false,
        is_on_primary_monitor: true,
        frame_rect: ScreenRectPx::new(500, 300, 1400, 1075),
    };
    // Floating window dragged into bottom Dock zone must NOT trigger Dock auto-hide!
    assert!(!evaluate_should_dodge_maximized_windows(
        &ctx,
        &[manually_dragged_floating],
        true
    ));

    let maximized = DodgeWindowCandidate {
        is_zoomed: true,
        frame_rect: ScreenRectPx::new(0, 28, 1920, 1080),
        ..manually_dragged_floating
    };
    assert!(evaluate_should_dodge_maximized_windows(&ctx, &[maximized], true));
    assert!(!evaluate_should_dodge_maximized_windows(&ctx, &[maximized], false));
}

#[test]
fn synthetic_drag_survives_transient_snap_island_foreground_during_topbar_crossing() {
    use windows::Win32::UI::WindowsAndMessaging::{
        CHILDID_SELF, CreateWindowExW, DestroyWindow, OBJID_WINDOW, SWP_NOSIZE, SWP_NOZORDER,
        SetWindowPos, WS_EX_TOPMOST,
    };

    let _gui_serial = LIVE_TRACKER_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    struct HookTestReset(HWND, HWND);
    impl Drop for HookTestReset {
        fn drop(&mut self) {
            super::events::reset_hooks_state_for_test();
            unsafe {
                for h in [self.0, self.1] {
                    if !h.0.is_null() {
                        let _ = DestroyWindow(h);
                    }
                }
            }
        }
    }

    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let make_win = |ex_style, style, title, x, y| unsafe {
        CreateWindowExW(
            ex_style, w!("STATIC"), title, style, x, y, 360, 240, None, None, Some(hinst.into()), None,
        )
        .expect("create synthetic drag test window")
    };
    let app_hwnd = make_win(Default::default(), WS_POPUP | WS_CAPTION, w!("app-drag-win"), 100, 80);
    let snap_island = make_win(
        WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
        WS_POPUP,
        w!("snap-island-overlay"),
        400,
        0,
    );
    let _reset = HookTestReset(app_hwnd, snap_island);
    let app_raw = app_hwnd.0 as isize;
    let snap_raw = snap_island.0 as isize;
    super::events::reset_hooks_state_for_test();
    super::events::set_synthetic_drag_test_overrides(true, Some(true));

    // Seed foreground on `app_hwnd`, start custom-titlebar streak, then cross through a transient
    // `WS_EX_NOACTIVATE` Snap Layouts island `EVENT_SYSTEM_FOREGROUND` both before and after arming.
    dispatch_win_event_for_test(EVENT_SYSTEM_FOREGROUND, app_raw, OBJID_WINDOW.0, CHILDID_SELF as i32);
    let _ = take_external_foreground_zorder_dirty();
    dispatch_win_event_for_test(EVENT_OBJECT_LOCATIONCHANGE, app_raw, OBJID_WINDOW.0, CHILDID_SELF as i32);

    dispatch_win_event_for_test(EVENT_SYSTEM_FOREGROUND, snap_raw, OBJID_WINDOW.0, CHILDID_SELF as i32);
    assert!(!take_external_foreground_zorder_dirty());

    unsafe { let _ = SetWindowPos(app_hwnd, None, 130, 20, 0, 0, SWP_NOSIZE | SWP_NOZORDER); }
    dispatch_win_event_for_test(EVENT_OBJECT_LOCATIONCHANGE, app_raw, OBJID_WINDOW.0, CHILDID_SELF as i32);
    assert!(super::events::is_synthetic_drag_active_for_test());
    assert!(is_effective_drag_active());

    dispatch_win_event_for_test(EVENT_SYSTEM_FOREGROUND, snap_raw, OBJID_WINDOW.0, CHILDID_SELF as i32);
    assert!(is_effective_drag_active());
    assert!(super::events::is_synthetic_drag_active_for_test());
    assert!(!take_external_foreground_zorder_dirty());

    assert!(!poll_and_heal_drag_state(false));
    assert!(!is_effective_drag_active());
}

#[test]
fn workarea_drift_reconcile_defers_cleanly_while_effective_drag_is_active() {
    use windows::Win32::UI::WindowsAndMessaging::{
        CHILDID_SELF, CreateWindowExW, DestroyWindow, EVENT_SYSTEM_MOVESIZESTART, OBJID_WINDOW,
    };

    let _gui_serial = LIVE_TRACKER_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _state_serial = crate::explorer_guard::tests::lock_test_state();
    struct DriftReset {
        hwnd: HWND,
        prev_last_ms: u64,
    }
    impl Drop for DriftReset {
        fn drop(&mut self) {
            crate::appbar::set_active_workarea_policy(None);
            let _ = crate::appbar::swap_last_workarea_drift_reconcile_ms_for_test(self.prev_last_ms);
            super::events::reset_hooks_state_for_test();
            unsafe {
                if !self.hwnd.0.is_null() {
                    let _ = DestroyWindow(self.hwnd);
                }
            }
        }
    }

    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let drag_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("drift-defer-drag-win"),
            WS_POPUP | WS_CAPTION,
            80, 80, 300, 200, None, None, Some(hinst.into()), None,
        )
        .expect("create drift defer test window")
    };
    let prev_last_ms = crate::appbar::swap_last_workarea_drift_reconcile_ms_for_test(0);
    let _reset = DriftReset { hwnd: drag_hwnd, prev_last_ms };

    crate::appbar::set_active_workarea_policy(Some(crate::appbar::WorkAreaReservationPolicy::default()));
    super::events::reset_hooks_state_for_test();
    super::events::set_synthetic_drag_test_overrides(true, Some(true));
    dispatch_win_event_for_test(
        EVENT_SYSTEM_MOVESIZESTART,
        drag_hwnd.0 as isize,
        OBJID_WINDOW.0,
        CHILDID_SELF as i32,
    );
    assert!(is_effective_drag_active());

    crate::appbar::reconcile_active_workareas_if_drifted();
    assert_eq!(crate::appbar::swap_last_workarea_drift_reconcile_ms_for_test(0), 0);
}


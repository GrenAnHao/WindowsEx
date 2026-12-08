use super::*;

#[test]
fn popover_rect_below_menubar_normal_and_edge_clamping() {
    let monitor = MonitorBoundsPx::new(0, 0, 1920, 1080);

    // Normal placement below 28 DIP MenuBar at 1.0x DPI.
    let r = compute_popover_rect_px(
        PopoverAnchor::BelowMenuBar {
            anchor_x_dip: 140.0,
            menubar_height_dip: 28.0,
        },
        (240.0, 320.0),
        monitor,
        1.0,
    );
    assert_eq!(r, RectPx::new(140, 34, 380, 354));

    // Left-edge clamp: anchor near 0 clamps to 6 DIP margin.
    let left_clamped = compute_popover_rect_px(
        PopoverAnchor::BelowMenuBar {
            anchor_x_dip: -50.0,
            menubar_height_dip: 28.0,
        },
        (220.0, 180.0),
        monitor,
        1.5,
    );
    // 6 DIP * 1.5 = 9 px margin; 220 * 1.5 = 330 px wide.
    assert_eq!(left_clamped.left, 9);
    assert_eq!(left_clamped.width(), 330);

    // Right-edge clamp: anchor near right monitor edge pulls popover left to keep 6 DIP margin.
    let right_clamped = compute_popover_rect_px(
        PopoverAnchor::BelowMenuBar {
            anchor_x_dip: 1850.0,
            menubar_height_dip: 28.0,
        },
        (300.0, 200.0),
        monitor,
        1.0,
    );
    assert_eq!(right_clamped.right, 1920 - 6);
    assert_eq!(right_clamped.left, 1920 - 6 - 300);

    // Bottom-edge clamp: oversized height pulls top up so bottom stays inside 6 DIP margin.
    let bottom_clamped = compute_popover_rect_px(
        PopoverAnchor::BelowMenuBar {
            anchor_x_dip: 200.0,
            menubar_height_dip: 900.0,
        },
        (260.0, 300.0),
        monitor,
        1.0,
    );
    assert_eq!(bottom_clamped.bottom, 1080 - 6);
    assert_eq!(bottom_clamped.top, 1080 - 6 - 300);
}

#[test]
fn popover_rect_above_dock_centered_and_clamped() {
    let monitor = MonitorBoundsPx::new(0, 0, 2560, 1440);

    // Centered above Dock icon at 1.5x DPI.
    let r = compute_popover_rect_px(
        PopoverAnchor::AboveDock {
            anchor_x_dip: 800.0,
            dock_top_y_dip: 890.0,
        },
        (200.0, 160.0),
        monitor,
        1.5,
    );
    // center_x = 1200, w = 300 -> left = 1050, right = 1350.
    // dock_top = 1335, gap = 9, h = 240 -> top = 1086, bottom = 1326.
    assert_eq!(r, RectPx::new(1050, 1086, 1350, 1326));

    // Top-edge clamp when dock_top_y_dip is very small.
    let top_clamped = compute_popover_rect_px(
        PopoverAnchor::AboveDock {
            anchor_x_dip: 800.0,
            dock_top_y_dip: 40.0,
        },
        (200.0, 300.0),
        monitor,
        1.0,
    );
    assert_eq!(top_clamped.top, 6);
    assert_eq!(top_clamped.bottom, 306);

    // Left-edge clamp when icon is near left monitor edge.
    let left_clamped = compute_popover_rect_px(
        PopoverAnchor::AboveDock {
            anchor_x_dip: 20.0,
            dock_top_y_dip: 890.0,
        },
        (220.0, 140.0),
        monitor,
        1.0,
    );
    assert_eq!(left_clamped.left, 6);
}

#[test]
fn popover_rect_top_right_and_negative_monitor_origin() {
    let monitor = MonitorBoundsPx::new(-1920, 0, 0, 1080);

    // TopRight with 10 DIP right margin on secondary left monitor.
    let r = compute_popover_rect_px(
        PopoverAnchor::TopRight {
            margin_right_dip: 10.0,
            menubar_height_dip: 28.0,
        },
        (300.0, 420.0),
        monitor,
        1.0,
    );
    assert_eq!(r, RectPx::new(-310, 34, -10, 454));

    // Right margin smaller than 6 DIP clamps to 6 DIP margin.
    let clamped = compute_popover_rect_px(
        PopoverAnchor::TopRight {
            margin_right_dip: 0.0,
            menubar_height_dip: 28.0,
        },
        (300.0, 420.0),
        monitor,
        1.0,
    );
    assert_eq!(clamped.right, -6);
    assert_eq!(clamped.left, -306);
}

#[test]
fn spotlight_rect_centers_horizontally_at_20_percent_from_top() {
    let monitor = MonitorBoundsPx::new(0, 0, 1920, 1080);
    let r = compute_spotlight_rect_px((620.0, 460.0), monitor, 1.0);
    assert_eq!(r.left, (1920 - 620) / 2);
    assert_eq!(r.right, r.left + 620);
    assert_eq!(r.top, 216); // 20% of 1080 = 216
    assert_eq!(r.bottom, 216 + 460);

    // HiDPI 1.5x on 2560x1440.
    let hi = MonitorBoundsPx::new(0, 0, 2560, 1440);
    let r_hi = compute_spotlight_rect_px((620.0, 400.0), hi, 1.5);
    assert_eq!(r_hi.width(), 930);
    assert_eq!(r_hi.height(), 600);
    assert_eq!(r_hi.left, (2560 - 930) / 2);
    assert_eq!(r_hi.top, 288); // 20% of 1440 = 288

    // Tall Spotlight on a short screen clamps cleanly to bottom margin.
    let short = MonitorBoundsPx::new(0, 0, 1280, 600);
    let r_short = compute_spotlight_rect_px((620.0, 520.0), short, 1.0);
    assert_eq!(r_short.bottom, 600 - 6);
    assert_eq!(r_short.top, 600 - 6 - 520);
}

#[test]
fn popover_and_spotlight_px_sizes_match_rune_round_at_fractional_scales() {
    let monitor = MonitorBoundsPx::new(0, 0, 2560, 1440);
    let scales = [1.0_f32, 1.25, 1.5, 1.75, 2.0];
    let sizes = [
        (225.0_f32, 212.0_f32),
        (388.0, 294.0),
        (320.0, 338.0),
        (680.0, 52.0),
    ];

    for s in scales {
        for (w, h) in sizes {
            let pop = compute_popover_rect_px(
                PopoverAnchor::BelowMenuBar {
                    anchor_x_dip: 100.0,
                    menubar_height_dip: 28.0,
                },
                (w, h),
                monitor,
                s,
            );
            assert_eq!(pop.width(), (w * s).round() as i32, "popover w @ {s}");
            assert_eq!(pop.height(), (h * s).round() as i32, "popover h @ {s}");

            let spot = compute_spotlight_rect_px((w, h), monitor, s);
            assert_eq!(spot.width(), (w * s).round() as i32, "spotlight w @ {s}");
            assert_eq!(spot.height(), (h * s).round() as i32, "spotlight h @ {s}");
        }
    }

    // Explicitly verify 225 DIP at 125% rounds to 281 px (matching Rune's swapchain rounding, not 282 ceil).
    let exact = compute_popover_rect_px(
        PopoverAnchor::BelowMenuBar {
            anchor_x_dip: 100.0,
            menubar_height_dip: 28.0,
        },
        (225.0, 212.0),
        monitor,
        1.25,
    );
    assert_eq!(exact.width(), 281);
}

#[test]
fn outside_click_predicate_respects_popover_and_grace_rect() {
    let popover = RectPx::new(100, 34, 400, 454);
    let trigger = RectPx::new(100, 0, 180, 28);

    // Inside popover -> never dismiss.
    assert!(!should_dismiss_outside_click(100, 34, popover, Some(trigger)));
    assert!(!should_dismiss_outside_click(250, 200, popover, Some(trigger)));

    // Inside trigger grace rect -> ignore so button toggle doesn't immediately reopen.
    assert!(!should_dismiss_outside_click(140, 14, popover, Some(trigger)));

    // Outside both -> dismiss!
    assert!(should_dismiss_outside_click(50, 200, popover, Some(trigger)));
    assert!(should_dismiss_outside_click(250, 14, popover, Some(trigger)));
    assert!(should_dismiss_outside_click(400, 200, popover, None));
}

#[test]
fn primary_monitor_bounds_are_valid() {
    let bounds = get_primary_monitor_bounds_px();
    assert!(!bounds.is_empty(), "monitor bounds should be non-empty: {bounds:?}");
    assert!(bounds.width() > 0 && bounds.height() > 0);
}

#[test]
fn live_hwnd_configure_popover_and_spotlight_styles() {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, GWL_EXSTYLE, GWL_STYLE, GetWindowLongPtrW,
        WS_CAPTION, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
        WS_OVERLAPPEDWINDOW, WS_POPUP, WS_VISIBLE,
    };
    use windows_core::w;

    let create_temp = || unsafe {
        let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
        CreateWindowExW(
            WS_EX_APPWINDOW,
            w!("STATIC"),
            w!("shell-compositor-test-style"),
            WS_OVERLAPPEDWINDOW,
            0,
            0,
            320,
            240,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .expect("CreateWindowExW")
    };

    // Popover: WS_POPUP, NOT visible, TOPMOST | TOOLWINDOW | NOACTIVATE, no APPWINDOW.
    let pop_hwnd = create_temp();
    configure_popover_window(pop_hwnd.0 as isize).expect("configure_popover_window");
    unsafe {
        let style = GetWindowLongPtrW(pop_hwnd, GWL_STYLE) as u32;
        let ex = GetWindowLongPtrW(pop_hwnd, GWL_EXSTYLE) as u32;
        assert_ne!(style & WS_POPUP.0, 0);
        assert_eq!(style & WS_VISIBLE.0, 0);
        assert_eq!(style & WS_CAPTION.0, 0);
        assert_ne!(ex & WS_EX_TOPMOST.0, 0);
        assert_ne!(ex & WS_EX_TOOLWINDOW.0, 0);
        assert_ne!(ex & WS_EX_NOACTIVATE.0, 0);
        assert_eq!(ex & WS_EX_APPWINDOW.0, 0);
        let _ = DestroyWindow(pop_hwnd);
    }

    // Spotlight: WS_POPUP, NOT visible, TOPMOST | TOOLWINDOW, NO WS_EX_NOACTIVATE!
    let spot_hwnd = create_temp();
    // Pre-set WS_EX_NOACTIVATE to verify configure_spotlight_window strips it.
    configure_popover_window(spot_hwnd.0 as isize).expect("pre-configure");
    configure_spotlight_window(spot_hwnd.0 as isize).expect("configure_spotlight_window");
    unsafe {
        let style = GetWindowLongPtrW(spot_hwnd, GWL_STYLE) as u32;
        let ex = GetWindowLongPtrW(spot_hwnd, GWL_EXSTYLE) as u32;
        assert_ne!(style & WS_POPUP.0, 0);
        assert_eq!(style & WS_VISIBLE.0, 0);
        assert_ne!(ex & WS_EX_TOPMOST.0, 0);
        assert_ne!(ex & WS_EX_TOOLWINDOW.0, 0);
        assert_eq!(
            ex & WS_EX_NOACTIVATE.0,
            0,
            "Spotlight must strip WS_EX_NOACTIVATE for keyboard input"
        );
        assert_eq!(ex & WS_EX_APPWINDOW.0, 0);
        let _ = DestroyWindow(spot_hwnd);
    }
}

#[test]
fn live_hwnd_focus_dismiss_subclass_triggers_on_wa_inactive_and_tears_down_cleanly() {
    use std::sync::atomic::AtomicUsize;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, SendMessageW, WA_ACTIVE, WS_EX_TOOLWINDOW, WS_POPUP,
    };
    use windows_core::w;

    let hwnd = unsafe {
        let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("STATIC"),
            w!("shell-compositor-test-focus-dismiss"),
            WS_POPUP,
            100,
            100,
            620,
            400,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .expect("CreateWindowExW")
    };

    let dismiss_count = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&dismiss_count);
    let subclass = FocusDismissSubclass::install(
        hwnd.0 as isize,
        Arc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        }),
    )
    .expect("FocusDismissSubclass::install");

    // WA_ACTIVE must NOT trigger dismiss.
    unsafe {
        let _ = SendMessageW(
            hwnd,
            WM_ACTIVATE,
            Some(WPARAM(WA_ACTIVE as usize)),
            Some(LPARAM(0)),
        );
    }
    assert_eq!(dismiss_count.load(Ordering::SeqCst), 0);

    // WA_INACTIVE must trigger dismiss exactly once.
    unsafe {
        let _ = SendMessageW(
            hwnd,
            WM_ACTIVATE,
            Some(WPARAM(WA_INACTIVE as usize)),
            Some(LPARAM(0)),
        );
    }
    assert_eq!(dismiss_count.load(Ordering::SeqCst), 1);

    // Pausing suppresses callbacks.
    subclass.set_enabled(false);
    assert!(!subclass.is_enabled());
    unsafe {
        let _ = SendMessageW(
            hwnd,
            WM_ACTIVATE,
            Some(WPARAM(WA_INACTIVE as usize)),
            Some(LPARAM(0)),
        );
    }
    assert_eq!(dismiss_count.load(Ordering::SeqCst), 1);

    // Destroy HWND while subclass is live -> exercises WM_NCDESTROY single-reclaim, then Drop.
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
    drop(subclass);
}

#[test]
fn live_hwnd_show_popover_window_backdrop_squircle_hide_and_reshow() {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, IsWindowVisible, WS_EX_NOACTIVATE,
        WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_POPUP,
    };
    use windows_core::w;

    let hwnd = unsafe {
        let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("shell-compositor-test-popover-backdrop"),
            WS_POPUP,
            0,
            0,
            300,
            400,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .expect("CreateWindowExW")
    };

    configure_popover_window(hwnd.0 as isize).expect("configure_popover_window");
    assert!(unsafe { !IsWindowVisible(hwnd).as_bool() });

    let mut backdrop =
        HostBackdropController::attach(hwnd.0 as isize).expect("HostBackdropController::attach");
    assert!(
        backdrop.uses_effect_brush(),
        "expected D2D1 effect brush, fallback={:?}",
        backdrop.last_fallback_reason()
    );

    let monitor = MonitorBoundsPx::new(0, 0, 1920, 1080);
    let rect = compute_popover_rect_px(
        PopoverAnchor::TopRight {
            margin_right_dip: 8.0,
            menubar_height_dip: 28.0,
        },
        (300.0, 420.0),
        monitor,
        1.5,
    );

    show_popover_window(hwnd.0 as isize, rect, 14.0, 1.5, Some(&mut backdrop))
        .expect("show_popover_window");
    assert!(backdrop.uses_effect_brush());
    assert!(
        backdrop.uses_squircle_clip(),
        "expected n=4.0 squircle clip, fallback={:?}",
        backdrop.last_fallback_reason()
    );
    assert!(backdrop.is_visible());
    assert!(backdrop.last_fallback_reason().is_none());
    assert!(unsafe { IsWindowVisible(hwnd).as_bool() });

    // Clean hide turns off both window and HostBackdrop visual.
    hide_overlay_window(hwnd.0 as isize, Some(&mut backdrop)).expect("hide_overlay_window");
    assert!(!backdrop.is_visible());
    assert!(unsafe { !IsWindowVisible(hwnd).as_bool() });

    // Re-showing with the exact same rect/radius must re-enable backdrop visibility!
    show_popover_window(hwnd.0 as isize, rect, 14.0, 1.5, Some(&mut backdrop))
        .expect("re-show popover window");
    assert!(backdrop.is_visible());
    assert!(backdrop.uses_squircle_clip());

    hide_overlay_window(hwnd.0 as isize, Some(&mut backdrop)).expect("final hide");
    drop(backdrop);
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

#[test]
fn outside_click_dismiss_guard_starts_updates_and_unhooks_cleanly() {
    let guard = OutsideClickDismissGuard::start(
        RectPx::new(100, 34, 400, 454),
        Some(RectPx::new(100, 0, 180, 28)),
        Arc::new(|| {}),
    )
    .expect("OutsideClickDismissGuard::start");

    assert!(!guard.is_dismissed());
    guard.update_rects(RectPx::new(120, 34, 420, 454), None);
    drop(guard);
}

#[test]
fn dismiss_tracker_fast_50ms_click_and_500ms_hold_stay_open_until_new_outside_press() {
    let popover = RectPx::new(100, 42, 420, 384);
    let trigger = RectPx::new(100, 0, 160, 42);

    // --- Scenario A: Fast ~50ms click (opened on WM_LBUTTONDOWN, 3 ticks @ 16ms held, then released) ---
    let mut fast = PopoverDismissTracker::new(true, false);
    assert!(fast.is_waiting_initial_release());
    for _ in 0..3 {
        // Even if cursor wanders outside while opening press is held, NEVER dismiss!
        assert_eq!(
            fast.evaluate_single_trigger(true, false, Some((900, 600)), popover, Some(trigger)),
            PopoverDismissAction::KeepOpen
        );
        assert!(fast.is_waiting_initial_release());
    }
    // Release at ~50ms -> arms tracker cleanly without dismissing!
    assert_eq!(
        fast.evaluate_single_trigger(false, false, Some((130, 14)), popover, Some(trigger)),
        PopoverDismissAction::KeepOpen
    );
    assert!(!fast.is_waiting_initial_release());
    assert!(!fast.prev_left_down && !fast.prev_right_down);

    // Stays open across idle polls after release.
    for _ in 0..10 {
        assert_eq!(
            fast.evaluate_single_trigger(false, false, Some((900, 600)), popover, Some(trigger)),
            PopoverDismissAction::KeepOpen
        );
    }

    // New rising edge strictly outside both rects -> Dismiss!
    assert_eq!(
        fast.evaluate_single_trigger(true, false, Some((900, 600)), popover, Some(trigger)),
        PopoverDismissAction::Dismiss
    );

    // --- Scenario B: Long ~500ms hold (32 ticks @ 16ms held, including accidental right press) ---
    let mut hold = PopoverDismissTracker::new(true, false);
    for tick in 0..32 {
        let r_down = tick == 15; // secondary button pressed while primary still held
        assert_eq!(
            hold.evaluate_single_trigger(true, r_down, Some((900, 600)), popover, Some(trigger)),
            PopoverDismissAction::KeepOpen
        );
        assert!(hold.is_waiting_initial_release());
    }
    // Primary released while right still held -> STILL waiting until BOTH are up!
    assert_eq!(
        hold.evaluate_single_trigger(false, true, Some((900, 600)), popover, Some(trigger)),
        PopoverDismissAction::KeepOpen
    );
    assert!(hold.is_waiting_initial_release());

    // Both buttons released at ~500ms -> arms cleanly and stays open!
    assert_eq!(
        hold.evaluate_single_trigger(false, false, Some((130, 14)), popover, Some(trigger)),
        PopoverDismissAction::KeepOpen
    );
    assert!(!hold.is_waiting_initial_release());

    // Subsequent new press outside -> Dismiss!
    assert_eq!(
        hold.evaluate_single_trigger(true, false, Some((50, 500)), popover, Some(trigger)),
        PopoverDismissAction::Dismiss
    );
}

#[test]
fn dismiss_tracker_allows_inside_popover_slider_drag_and_active_trigger_clicks() {
    let popover = RectPx::new(1500, 42, 1912, 492);
    let volume_btn = RectPx::new(1650, 0, 1710, 42);
    let mem_btn = RectPx::new(1712, 0, 1790, 42);
    let cc_btn = RectPx::new(1792, 0, 1830, 42);
    let triggers = [volume_btn, mem_btn, cc_btn];

    // Open on pointer-down, then release to arm.
    let mut tracker = PopoverDismissTracker::new(true, false);
    assert_eq!(
        tracker.evaluate(false, false, None, popover, &triggers),
        PopoverDismissAction::KeepOpen
    );
    assert!(!tracker.is_waiting_initial_release());

    // 1. Click inside Popover (Control Center volume slider) -> KeepOpen.
    assert_eq!(
        tracker.evaluate(true, false, Some((1620, 240)), popover, &triggers),
        PopoverDismissAction::KeepOpen
    );
    // Dragging slider while holding left button — even if cursor temporarily leaves popover
    // bounds during drag — is NOT a rising edge, so MUST KeepOpen!
    assert_eq!(
        tracker.evaluate(true, false, Some((1400, 240)), popover, &triggers),
        PopoverDismissAction::KeepOpen
    );
    assert_eq!(
        tracker.evaluate(true, false, Some((1950, 240)), popover, &triggers),
        PopoverDismissAction::KeepOpen
    );
    // Releasing drag outside popover -> NOT a rising edge -> KeepOpen!
    assert_eq!(
        tracker.evaluate(false, false, Some((1400, 240)), popover, &triggers),
        PopoverDismissAction::KeepOpen
    );

    // 2. Click inside active MenuBar trigger button (CC, MEM %, or Volume) -> KeepOpen
    //    (defers cleanly to MenuBar's own WM_LBUTTONDOWN toggle-off with zero race).
    for pt in [(1810, 20), (1750, 20), (1680, 20)] {
        assert_eq!(
            tracker.evaluate(true, false, Some(pt), popover, &triggers),
            PopoverDismissAction::KeepOpen
        );
        assert_eq!(
            tracker.evaluate(false, false, Some(pt), popover, &triggers),
            PopoverDismissAction::KeepOpen
        );
    }

    // 3. Click on MenuBar empty space (outside active trigger rects AND outside popover) -> Dismiss!
    assert_eq!(
        tracker.evaluate(true, false, Some((800, 20)), popover, &triggers),
        PopoverDismissAction::Dismiss
    );
}

#[test]
fn dismiss_tracker_dock_right_click_context_menu_lifecycle() {
    let popover = RectPx::new(600, 700, 860, 950);
    let dock_icon_trigger = RectPx::new(700, 980, 766, 1066);

    // Case 1: Opened while right mouse button is still held down.
    let mut held_open = PopoverDismissTracker::new(false, true);
    assert_eq!(
        held_open.evaluate_single_trigger(false, true, Some((100, 100)), popover, Some(dock_icon_trigger)),
        PopoverDismissAction::KeepOpen
    );
    assert!(held_open.is_waiting_initial_release());
    // Right button released -> arms without dismissing.
    assert_eq!(
        held_open.evaluate_single_trigger(false, false, Some((730, 1020)), popover, Some(dock_icon_trigger)),
        PopoverDismissAction::KeepOpen
    );
    assert!(!held_open.is_waiting_initial_release());
    // Right-clicking same Dock icon again -> inside active trigger -> KeepOpen (let Dock toggle).
    assert_eq!(
        held_open.evaluate_single_trigger(false, true, Some((730, 1020)), popover, Some(dock_icon_trigger)),
        PopoverDismissAction::KeepOpen
    );
    assert_eq!(
        held_open.evaluate_single_trigger(false, false, Some((730, 1020)), popover, Some(dock_icon_trigger)),
        PopoverDismissAction::KeepOpen
    );
    // Right-clicking desktop outside popover and Dock icon -> Dismiss!
    assert_eq!(
        held_open.evaluate_single_trigger(false, true, Some((120, 120)), popover, Some(dock_icon_trigger)),
        PopoverDismissAction::Dismiss
    );

    // Case 2: Opened after right-button release (`on_secondary_press` on WM_RBUTTONUP).
    let mut post_release = PopoverDismissTracker::new(false, false);
    assert!(post_release.is_waiting_initial_release());
    // Initial tick-0 sync sees both buttons released -> transitions to armed with KeepOpen.
    assert_eq!(
        post_release.evaluate_single_trigger(false, false, None, popover, Some(dock_icon_trigger)),
        PopoverDismissAction::KeepOpen
    );
    assert!(!post_release.is_waiting_initial_release());
    // Left-clicking inside menu item -> KeepOpen (item action handles close).
    assert_eq!(
        post_release.evaluate_single_trigger(true, false, Some((700, 800)), popover, Some(dock_icon_trigger)),
        PopoverDismissAction::KeepOpen
    );
    assert_eq!(
        post_release.evaluate_single_trigger(false, false, Some((700, 800)), popover, Some(dock_icon_trigger)),
        PopoverDismissAction::KeepOpen
    );
    // Left-clicking strictly outside -> Dismiss!
    assert_eq!(
        post_release.evaluate_single_trigger(true, false, Some((400, 400)), popover, Some(dock_icon_trigger)),
        PopoverDismissAction::Dismiss
    );
}

#[test]
fn live_hwnd_dismiss_target_resolves_physical_window_rects() {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
    };
    use windows_core::w;

    let create_win = |x: i32, y: i32, w_px: i32, h_px: i32| unsafe {
        let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("shell-compositor-test-dismiss-target"),
            WS_POPUP,
            x,
            y,
            w_px,
            h_px,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .expect("CreateWindowExW")
    };

    let menubar_hwnd = create_win(0, 0, 1920, 28);
    let popover_hwnd = create_win(120, 34, 240, 280);

    let pop_rc = get_window_rect_px(popover_hwnd.0 as isize).expect("popover GetWindowRect");
    assert_eq!(pop_rc, RectPx::new(120, 34, 360, 314));

    let bar_rc = get_window_rect_px(menubar_hwnd.0 as isize).expect("menubar GetWindowRect");
    let scale = get_hwnd_dpi_scale(menubar_hwnd.0 as isize);
    let expected_btn = local_dip_rect_to_screen_px(bar_rc, [100.0, 3.0, 52.0, 22.0], scale);

    let target = PopoverDismissTarget {
        popover_hwnd: popover_hwnd.0 as isize,
        fallback_popover_rect_px: RectPx::default(),
        extra_popover_rects_px: Vec::new(),
        trigger_owner_hwnd: menubar_hwnd.0 as isize,
        trigger_local_rects_dip: vec![[100.0, 3.0, 52.0, 22.0]],
        fallback_trigger_rects_px: Vec::new(),
    };
    let (resolved_pop, resolved_triggers) = target.resolve_physical_rects();
    assert_eq!(resolved_pop, pop_rc);
    assert_eq!(resolved_triggers, vec![expected_btn]);

    unsafe {
        let _ = DestroyWindow(popover_hwnd);
        let _ = DestroyWindow(menubar_hwnd);
    }
}

#[test]
fn phase2_handles_meet_thread_safety_bounds() {
    fn assert_send<T: Send>() {}
    assert_send::<FocusDismissSubclass>();
    assert_send::<OutsideClickDismissGuard>();
}

#[test]
fn volume_hud_placement_and_non_activating_show_hide() {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, GWL_EXSTYLE, GetWindowLongPtrW, IsWindowVisible,
        WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
        WS_EX_TRANSPARENT, WS_POPUP,
    };
    use windows_core::w;

    let monitor = MonitorBoundsPx::new(0, 0, 1920, 1080);
    let hud_rc = compute_volume_hud_rect_px(12.0, 28.0, (240.0, 64.0), monitor, 1.5);
    // 12 * 1.5 = 18 right inset; 240 * 1.5 = 360 wide; 28 * 1.5 + 6 * 1.5 = 51 top; 64 * 1.5 = 96 tall.
    assert_eq!(hud_rc, RectPx::new(1920 - 18 - 360, 51, 1920 - 18, 51 + 96));

    let hwnd = unsafe {
        let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("shell-compositor-test-volume-hud"),
            WS_POPUP,
            0,
            0,
            240,
            64,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .expect("CreateWindowExW")
    };

    let mut backdrop =
        HostBackdropController::attach(hwnd.0 as isize).expect("HostBackdropController::attach");
    show_volume_hud_window(hwnd.0 as isize, hud_rc, 16.0, 1.5, Some(&mut backdrop))
        .expect("show_volume_hud_window");

    let ex = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    assert_ne!(ex & WS_EX_NOACTIVATE.0, 0);
    assert_ne!(ex & WS_EX_TOOLWINDOW.0, 0);
    assert_ne!(ex & WS_EX_TRANSPARENT.0, 0);
    assert_ne!(ex & WS_EX_TOPMOST.0, 0);
    assert!(unsafe { IsWindowVisible(hwnd).as_bool() });
    assert!(backdrop.is_visible());
    assert!(backdrop.uses_squircle_clip());
    assert_ne!(unsafe { GetForegroundWindow() }, hwnd);

    hide_volume_hud_window(hwnd.0 as isize, Some(&mut backdrop)).expect("hide_volume_hud_window");
    assert!(unsafe { !IsWindowVisible(hwnd).as_bool() });
    assert!(!backdrop.is_visible());

    drop(backdrop);
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

#[test]
fn hit_test_menubar_and_popover_rects_maps_cross_surface_drag() {
    let bar = Some((RectPx::new(0, 0, 1920, 42), 1.5));
    let pop = Some((RectPx::new(150, 51, 510, 501), 1.5));

    assert_eq!(
        hit_test_menubar_and_popover_rects(240, 21, bar, pop),
        MenuDragTarget::MenuBar {
            client_px: (240, 21),
            client_dip: (160.0, 14.0),
        }
    );
    assert_eq!(
        hit_test_menubar_and_popover_rects(300, 201, bar, pop),
        MenuDragTarget::Popover {
            client_px: (150, 150),
            client_dip: (100.0, 100.0),
        }
    );
    assert_eq!(
        hit_test_menubar_and_popover_rects(300, 45, bar, pop),
        MenuDragTarget::Outside
    );
    assert_eq!(
        hit_test_menubar_and_popover_rects(700, 250, bar, pop),
        MenuDragTarget::Outside
    );
}

#[test]
fn outside_click_dismiss_guard_with_alt_callback_starts_and_drops_cleanly() {
    let guard = OutsideClickDismissGuard::start_with_callbacks(
        PopoverDismissTarget::from_rects(RectPx::new(100, 34, 400, 454), None),
        OutsideClickDismissOptions {
            dismiss_on_escape: true,
            initially_paused: false,
            on_alt_changed: Some(Arc::new(|_| {})),
        },
        Arc::new(|| {}),
    )
    .expect("start_with_callbacks");

    assert!(!guard.is_dismissed());
    let _ = guard.is_alt_down();
    drop(guard);
}

#[test]
fn dismiss_guard_pause_and_unpause_rearms_tracker_cleanly() {
    let paused = Arc::new(AtomicBool::new(false));
    let shared = Arc::new(OutsideHookShared {
        target: RwLock::new(PopoverDismissTarget::from_rects(
            RectPx::new(100, 40, 420, 440),
            None,
        )),
        dismissed: AtomicBool::new(false),
        stopped: AtomicBool::new(false),
        alt_down: AtomicBool::new(false),
        paused: Arc::clone(&paused),
        rearm_generation: AtomicUsize::new(0),
        rearm_left_down: AtomicBool::new(false),
        rearm_right_down: AtomicBool::new(false),
        pending_raw_buttons: std::sync::Mutex::new(std::collections::VecDeque::new()),
    });
    let ctx = HookThreadContext {
        thread_id: 1,
        shared: Arc::clone(&shared),
        tracker: RefCell::new(PopoverDismissTracker::new(false, false)),
        dismiss_on_escape: true,
        pending_hook_left: std::cell::Cell::new(true),
        pending_hook_right: std::cell::Cell::new(false),
        pending_hook_alt: std::cell::Cell::new(None),
        last_rearm_gen: std::cell::Cell::new(0),
    };

    // Case 1: unpausing while left button is still held (`rearm_left_down = true`) must put
    // `tracker` into `wait_initial_release = true` so releasing outside never misfires dismiss.
    shared.rearm_left_down.store(true, Ordering::Release);
    shared.rearm_right_down.store(false, Ordering::Release);
    shared.rearm_generation.fetch_add(1, Ordering::AcqRel);
    sync_rearm_if_needed(&ctx);
    assert!(!ctx.pending_hook_left.get());
    assert!(ctx.tracker.borrow().is_waiting_initial_release());

    let pop_rect = RectPx::new(100, 40, 420, 440);
    assert_eq!(
        ctx.tracker
            .borrow_mut()
            .evaluate(false, false, Some((900, 900)), pop_rect, &[]),
        PopoverDismissAction::KeepOpen
    );
    assert!(!ctx.tracker.borrow().is_waiting_initial_release());

    // Case 2: unpausing when both buttons are already released (`rearm_left_down = false`)
    // must immediately re-arm (`wait_initial_release = false`) and clear stale pending flags.
    ctx.pending_hook_left.set(true);
    shared.rearm_left_down.store(false, Ordering::Release);
    shared.rearm_right_down.store(false, Ordering::Release);
    shared.rearm_generation.fetch_add(1, Ordering::AcqRel);
    sync_rearm_if_needed(&ctx);
    assert!(!ctx.pending_hook_left.get());
    assert!(!ctx.tracker.borrow().is_waiting_initial_release());
    assert_eq!(
        ctx.tracker
            .borrow_mut()
            .evaluate(true, false, Some((900, 900)), pop_rect, &[]),
        PopoverDismissAction::Dismiss
    );
}

#[test]
fn popover_and_spotlight_placement_survive_extreme_dpi_shadow_and_negative_monitors() {
    let monitors = [
        MonitorBoundsPx::new(-1920, -1080, 0, 0),
        MonitorBoundsPx::new(-2560, 0, 0, 1440),
        MonitorBoundsPx::new(0, 0, 1920, 1080),
        MonitorBoundsPx::new(100, 100, 50, 50), // inverted monitor
    ];
    let extreme_scales = [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        0.0,
        -2.0,
        1e18_f32,
        f32::MAX,
    ];
    let anchors = [
        PopoverAnchor::BelowMenuBar {
            anchor_x_dip: f32::MAX,
            menubar_height_dip: f32::NAN,
        },
        PopoverAnchor::AboveDock {
            anchor_x_dip: f32::NEG_INFINITY,
            dock_top_y_dip: 1e20_f32,
        },
        PopoverAnchor::TopRight {
            margin_right_dip: f32::INFINITY,
            menubar_height_dip: -50.0,
        },
    ];

    for monitor in monitors {
        for scale in extreme_scales {
            for anchor in anchors {
                let r = compute_popover_rect_px(anchor, (f32::MAX, -10.0), monitor, scale);
                assert!(r.right >= r.left && r.bottom >= r.top, "inverted popover {r:?}");
                let (outer, inner) =
                    expand_card_rect_with_shadow_margin_px(r, f32::MAX, scale);
                assert!(
                    outer.right >= outer.left && outer.bottom >= outer.top,
                    "inverted outer {outer:?}"
                );
                assert!(
                    inner.right >= inner.left && inner.bottom >= inner.top,
                    "inverted inner {inner:?}"
                );
            }
            let spot = compute_spotlight_rect_px((f32::INFINITY, f32::MAX), monitor, scale);
            assert!(
                spot.right >= spot.left && spot.bottom >= spot.top,
                "inverted spotlight {spot:?}"
            );
        }
    }

    // Normal double-negative quadrant round-trip remains exact.
    let neg_mon = MonitorBoundsPx::new(-1920, -1080, 0, 0);
    let card = compute_popover_rect_px(
        PopoverAnchor::BelowMenuBar {
            anchor_x_dip: 100.0,
            menubar_height_dip: 28.0,
        },
        (280.0, 220.0),
        neg_mon,
        1.5,
    );
    assert_eq!(card, RectPx::new(-1770, -1029, -1350, -699));
    let (outer, inner) = expand_card_rect_with_shadow_margin_px(card, 36.0, 1.5);
    assert_eq!(outer, RectPx::new(-1824, -1083, -1296, -645));
    assert_eq!(inner, RectPx::new(54, 54, 474, 384));
}

#[test]
fn win_x_key_state_intercepts_clean_chord_and_passes_unrelated_or_injected_events() {
    let mut state = WinXKeyState::default();
    let vk_lwin = u32::from(VK_LWIN.0);
    let vk_x = b'X' as u32;
    let vk_e = b'E' as u32;

    // 1. Plain `X` without Win passes through untouched.
    assert_eq!(
        state.evaluate(WM_KEYDOWN, vk_x, false, false, false, false, false),
        WinXKeyDecision::PassThrough
    );
    assert_eq!(
        state.evaluate(WM_KEYUP, vk_x, false, false, false, false, false),
        WinXKeyDecision::PassThrough
    );

    // 2. Clean `Win + X`: Win down passes through, first X triggers, repeat X swallows silently,
    //    X up swallows silently even if Win already came up first.
    assert_eq!(
        state.evaluate(WM_KEYDOWN, vk_lwin, false, false, false, false, true),
        WinXKeyDecision::PassThrough
    );
    assert_eq!(
        state.evaluate(WM_KEYDOWN, vk_e, false, false, false, false, true),
        WinXKeyDecision::PassThrough
    );
    assert_eq!(
        state.evaluate(WM_KEYDOWN, vk_x, false, false, false, false, true),
        WinXKeyDecision::SwallowAndTrigger
    );
    assert_eq!(
        state.evaluate(WM_KEYDOWN, vk_x, false, false, false, false, true),
        WinXKeyDecision::SwallowSilent
    );
    assert_eq!(
        state.evaluate(WM_KEYUP, vk_lwin, false, false, false, false, false),
        WinXKeyDecision::PassThrough
    );
    assert_eq!(
        state.evaluate(WM_KEYUP, vk_x, false, false, false, false, false),
        WinXKeyDecision::SwallowSilent
    );

    // 3. Pressing `Win + Ctrl + X` or `Win + Shift + X` or `Win + Alt + X` passes through.
    assert_eq!(
        state.evaluate(WM_KEYDOWN, vk_lwin, false, false, false, false, true),
        WinXKeyDecision::PassThrough
    );
    assert_eq!(
        state.evaluate(WM_KEYDOWN, vk_x, false, true, false, false, true),
        WinXKeyDecision::PassThrough
    );
    assert_eq!(
        state.evaluate(WM_KEYDOWN, vk_x, false, false, true, false, true),
        WinXKeyDecision::PassThrough
    );
    assert_eq!(
        state.evaluate(WM_KEYDOWN, vk_x, false, false, false, true, true),
        WinXKeyDecision::PassThrough
    );

    // 4. Injected `Win + X` always passes through.
    assert_eq!(
        state.evaluate(WM_KEYDOWN, vk_x, true, false, false, false, true),
        WinXKeyDecision::PassThrough
    );

    // 5. Subsequent clean `Win + X` triggers again.
    assert_eq!(
        state.evaluate(WM_KEYDOWN, vk_x, false, false, false, false, true),
        WinXKeyDecision::SwallowAndTrigger
    );
}

#[test]
fn multi_rect_outside_dismiss_keeps_open_inside_submenu_card_and_dismisses_in_air() {
    let parent_rect = RectPx::new(8, 34, 288, 459);
    let submenu_rect = RectPx::new(292, 160, 492, 370);
    let bridge_rect = RectPx::new(288, 160, 292, 370);

    let mut tracker = PopoverDismissTracker::new(false, false);
    // Sync initial release
    assert_eq!(
        tracker.evaluate_multi(
            false,
            false,
            None,
            &[parent_rect, submenu_rect, bridge_rect],
            &[],
        ),
        PopoverDismissAction::KeepOpen
    );

    // Clicking inside submenu card stays open
    assert_eq!(
        tracker.evaluate_multi(
            true,
            false,
            Some((350, 220)),
            &[parent_rect, submenu_rect, bridge_rect],
            &[],
        ),
        PopoverDismissAction::KeepOpen
    );
    assert_eq!(
        tracker.evaluate_multi(
            false,
            false,
            Some((350, 220)),
            &[parent_rect, submenu_rect, bridge_rect],
            &[],
        ),
        PopoverDismissAction::KeepOpen
    );

    // Clicking transparent air above the submenu card (inside combined bounding box, outside both cards)
    // MUST dismiss!
    assert_eq!(
        tracker.evaluate_multi(
            true,
            false,
            Some((350, 60)),
            &[parent_rect, submenu_rect, bridge_rect],
            &[],
        ),
        PopoverDismissAction::Dismiss
    );
}

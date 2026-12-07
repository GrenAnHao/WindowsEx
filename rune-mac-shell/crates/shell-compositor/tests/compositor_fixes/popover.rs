//! Popover shadow margin, circular DComp clip, atomic hide, and MenuBar/popover hit priority.

use super::common::*;

#[test]
fn popover_shadow_margin_circular_dcomp_clip_atomic_hide_and_dismiss_guard_pause() {
    let monitor = MonitorBoundsPx::new(0, 0, 1920, 1080);
    let card_rect_px = compute_popover_rect_px(
        PopoverAnchor::TopRight {
            margin_right_dip: 8.0,
            menubar_height_dip: 28.0,
        },
        (320.0, 400.0),
        monitor,
        1.25,
    );
    let (outer_rect, inner_client) =
        expand_card_rect_with_shadow_margin_px(card_rect_px, 20.0, 1.25);
    // ceil(20.0 * 1.25) = 25px symmetric expansion.
    assert_eq!(outer_rect.left, card_rect_px.left - 25);
    assert_eq!(outer_rect.top, card_rect_px.top - 25);
    assert_eq!(outer_rect.right, card_rect_px.right + 25);
    assert_eq!(outer_rect.bottom, card_rect_px.bottom + 25);
    assert_eq!(inner_client, RectPx::new(25, 25, 25 + card_rect_px.width(), 25 + card_rect_px.height()));
    assert_eq!(outer_rect.left + inner_client.left, card_rect_px.left);
    assert_eq!(outer_rect.top + inner_client.top, card_rect_px.top);

    // Fractional non-exact DPI rounding: ceil(20.0 * 1.333) = ceil(26.66) = 27px.
    let (outer_frac, inner_frac) =
        expand_card_rect_with_shadow_margin_px(RectPx::new(100, 50, 300, 250), 20.0, 1.333);
    assert_eq!(outer_frac, RectPx::new(73, 23, 327, 277));
    assert_eq!(inner_frac, RectPx::new(27, 27, 227, 227));

    // Live HWND show_popover_window_with_margin uses circular (n = 2) clip & hides atomically.
    let hwnd = create_test_hwnd(w!("sc-test-popover-margin"), 0, 0, 300, 300);
    shell_compositor::configure_popover_window(hwnd.0 as isize).expect("configure_popover_window");
    let mut backdrop = Some(
        HostBackdropController::attach(hwnd.0 as isize).expect("HostBackdropController::attach"),
    );

    show_popover_window_with_margin(
        hwnd.0 as isize,
        &mut backdrop,
        outer_rect,
        (20.0, 20.0),
        (320.0, 400.0),
        20.0,
        1.25,
    )
    .expect("show_popover_window_with_margin");

    let bd = backdrop.as_ref().expect("backdrop");
    assert!(bd.is_visible());
    assert!(
        !bd.uses_squircle_clip(),
        "show_popover_window_with_margin must use circular (n = 2) rounded clip"
    );
    assert!(unsafe { IsWindowVisible(hwnd).as_bool() });
    assert_ne!(unsafe { GetForegroundWindow() }, hwnd);

    let mut live_rc = windows::Win32::Foundation::RECT::default();
    unsafe {
        GetWindowRect(hwnd, &mut live_rc).expect("GetWindowRect");
    }
    assert_eq!(
        RectPx::new(live_rc.left, live_rc.top, live_rc.right, live_rc.bottom),
        outer_rect
    );

    hide_overlay_window(hwnd.0 as isize, backdrop.as_mut()).expect("hide_overlay_window");
    assert!(!backdrop.as_ref().expect("backdrop").is_visible());
    assert!(unsafe { !IsWindowVisible(hwnd).as_bool() });

    // Also verify Volume HUD show -> hide_volume_hud_window atomic clear.
    let hud_rect = RectPx::new(1600, 50, 1828, 94);
    show_volume_hud_window(hwnd.0 as isize, hud_rect, 14.0, 1.0, backdrop.as_mut())
        .expect("show_volume_hud_window");
    assert!(backdrop.as_ref().expect("backdrop").is_visible());
    hide_volume_hud_window(hwnd.0 as isize, backdrop.as_mut()).expect("hide_volume_hud_window");
    assert!(!backdrop.as_ref().expect("backdrop").is_visible());
    assert!(unsafe { !IsWindowVisible(hwnd).as_bool() });

    // OutsideClickDismissGuard pause / unpause API check.
    let guard = OutsideClickDismissGuard::start(card_rect_px, None, Arc::new(|| {}))
        .expect("OutsideClickDismissGuard::start");
    assert!(!guard.is_paused());
    guard.set_paused(true);
    assert!(guard.is_paused());
    guard.set_paused(false);
    assert!(!guard.is_paused());
    assert!(!guard.is_dismissed());
    drop(guard);

    drop(backdrop);
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}


#[test]
fn hit_test_menubar_takes_priority_over_popover_top_shadow_margin_and_initially_paused_guard() {
    // 1. Pure rect helper: MenuBar is y=0..28, Popover outer window starts at y=14 (due to 20 DIP
    //    top shadow margin above card y=34). y=20 MUST resolve to MenuBar!
    let bar_rect = RectPx::new(0, 0, 1920, 28);
    let pop_outer_rect = RectPx::new(80, 14, 340, 294);
    assert_eq!(
        hit_test_menubar_and_popover_rects(
            120,
            20,
            Some((bar_rect, 1.0)),
            Some((pop_outer_rect, 1.0)),
        ),
        MenuDragTarget::MenuBar {
            client_px: (120, 20),
            client_dip: (120.0, 20.0),
        }
    );

    // 2. Live HWND `hit_test_menubar_and_popover_with_card_px`:
    //    - y = 20 inside overlapping MenuBar (0..28) -> MenuDragTarget::MenuBar
    //    - y = 30 inside Popover top shadow margin (above card y = 34) -> MenuDragTarget::Outside
    //    - y = 50 inside Popover card (34..274) -> MenuDragTarget::Popover relative to outer window origin!
    let menubar_hwnd = create_test_hwnd(w!("sc-test-menubar-overlap"), 0, 0, 1920, 28);
    let popover_hwnd = create_test_hwnd(w!("sc-test-popover-overlap"), 80, 14, 260, 280);
    let card_rect = RectPx::new(100, 34, 320, 274);
    let pop_scale = get_hwnd_dpi_scale(popover_hwnd.0 as isize);

    assert_eq!(
        hit_test_menubar_and_popover_with_card_px(
            150,
            20,
            menubar_hwnd.0 as isize,
            popover_hwnd.0 as isize,
            Some(card_rect),
        ),
        MenuDragTarget::MenuBar {
            client_px: (150, 20),
            client_dip: (150.0 / get_hwnd_dpi_scale(menubar_hwnd.0 as isize), 20.0 / get_hwnd_dpi_scale(menubar_hwnd.0 as isize)),
        }
    );
    assert_eq!(
        hit_test_menubar_and_popover_with_card_px(
            150,
            30,
            menubar_hwnd.0 as isize,
            popover_hwnd.0 as isize,
            Some(card_rect),
        ),
        MenuDragTarget::Outside
    );
    assert_eq!(
        hit_test_menubar_and_popover_with_card_px(
            150,
            50,
            menubar_hwnd.0 as isize,
            popover_hwnd.0 as isize,
            Some(card_rect),
        ),
        MenuDragTarget::Popover {
            client_px: (70, 36),
            client_dip: (70.0 / pop_scale, 36.0 / pop_scale),
        }
    );

    unsafe {
        let _ = DestroyWindow(popover_hwnd);
        let _ = DestroyWindow(menubar_hwnd);
    }

    // 3. `OutsideClickDismissOptions::initially_paused = true` initializes guard paused atomically.
    let guard = OutsideClickDismissGuard::start_with_callbacks(
        PopoverDismissTarget::from_rects(card_rect, None),
        OutsideClickDismissOptions {
            dismiss_on_escape: true,
            initially_paused: true,
            on_alt_changed: None,
        },
        Arc::new(|| {}),
    )
    .expect("start_with_callbacks");
    assert!(guard.is_paused());
    guard.set_paused(false);
    assert!(!guard.is_paused());
    drop(guard);
}


//! Integration tests for `shell-compositor` exports, Dock leave/timer/coalesced wakeup,
//! `MenuSurfaceSubclass` interactive rect & `WM_MOUSEMOVE` coalescing, popover shadow margin
//! circular DComp clips, atomic HUD/overlay hiding, and `OutsideClickDismissGuard` pause/rearm.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use shell_compositor::{
    BackdropRegion, BackdropStyle, ClickThroughSubclass, DOCK_ANIM_TIMER_ID,
    DOCK_ANIM_TIMER_INTERVAL_MS, DOCK_LONG_PRESS_DRAG_THRESHOLD_DIP, DOCK_LONG_PRESS_TIMER_ID,
    DisplayChangeKind, DockDragCaptureCancelReason, DockSurfaceEvent, HostBackdropController,
    InteractiveHitRegions, MenuDragTarget, MenuSurfaceEvent, MenuSurfaceSubclass, MonitorBoundsPx,
    OutsideClickDismissGuard, OutsideClickDismissOptions, PopoverAnchor, PopoverDismissTarget,
    RectPx, WM_APP_STATE_UPDATED, compute_popover_rect_px,
    expand_card_rect_with_shadow_margin_px, get_hwnd_dpi_scale, hide_overlay_window,
    hide_volume_hud_window, hit_test_menubar_and_popover_rects,
    hit_test_menubar_and_popover_with_card_px, post_wm_app_state_updated,
    set_shell_overlay_fullscreen_hidden, show_popover_window_with_margin, show_volume_hud_window,
    sync_cursor_screen_point,
};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWLP_WNDPROC,
    GetForegroundWindow, GetWindowRect, HTCLIENT, HTTRANSPARENT, IsWindowVisible, MSG, PM_REMOVE,
    PeekMessageW, PostMessageW, SendMessageW, SetWindowLongPtrW, TranslateMessage, WINDOW_STYLE,
    WM_CANCELMODE, WM_CAPTURECHANGED, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_LBUTTONDBLCLK,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCHITTEST, WM_TIMER, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows_core::w;

const WM_MOUSELEAVE_MSG: u32 = 0x02A3;

fn create_test_hwnd(title: windows_core::PCWSTR, x: i32, y: i32, w_px: i32, h_px: i32) -> HWND {
    const SS_NOTIFY: u32 = 0x0100;
    unsafe {
        let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            title,
            WINDOW_STYLE(WS_POPUP.0 | SS_NOTIFY),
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
    }
}

fn pump_window_messages(hwnd: HWND) {
    let mut msg = MSG::default();
    unsafe {
        while PeekMessageW(&mut msg, Some(hwnd), 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            let _ = DispatchMessageW(&msg);
        }
    }
}

fn pack_client_xy(x: i32, y: i32) -> LPARAM {
    let packed = ((y as i16 as u16 as usize) << 16) | (x as i16 as u16 as usize);
    LPARAM(packed as isize)
}

fn pack_screen_from_client(hwnd: HWND, cx: i32, cy: i32) -> LPARAM {
    let mut pt = POINT { x: cx, y: cy };
    unsafe {
        assert!(ClientToScreen(hwnd, &mut pt).as_bool());
    }
    pack_client_xy(pt.x, pt.y)
}

#[test]
fn exported_constants_and_coalesced_state_updated_helper() {
    assert_eq!(WM_APP_STATE_UPDATED, 0x8000 + 0x51);
    assert_eq!(DOCK_ANIM_TIMER_ID, 0x4441_4E4D);
    assert_eq!(DOCK_ANIM_TIMER_INTERVAL_MS, 8);

    let latch = AtomicBool::new(false);
    assert!(!post_wm_app_state_updated(0, &latch));
    assert!(!latch.load(Ordering::Acquire));

    let hwnd = create_test_hwnd(w!("sc-test-post-state"), 0, 0, 200, 40);
    // Pre-latched true -> coalesces and returns false without touching latch.
    latch.store(true, Ordering::Release);
    assert!(!post_wm_app_state_updated(hwnd.0 as isize, &latch));
    assert!(latch.load(Ordering::Acquire));

    // Unlatched -> sets true and queues one WM_APP_STATE_UPDATED.
    latch.store(false, Ordering::Release);
    assert!(post_wm_app_state_updated(hwnd.0 as isize, &latch));
    assert!(latch.load(Ordering::Acquire));
    assert!(!post_wm_app_state_updated(hwnd.0 as isize, &latch));

    // Drain posted message from the thread queue.
    let mut msg = MSG::default();
    let mut count = 0usize;
    unsafe {
        while PeekMessageW(
            &mut msg,
            Some(hwnd),
            WM_APP_STATE_UPDATED,
            WM_APP_STATE_UPDATED,
            PM_REMOVE,
        )
        .as_bool()
        {
            count += 1;
        }
        let _ = DestroyWindow(hwnd);
    }
    assert_eq!(count, 1);
}

#[test]
fn dock_subclass_pointer_leave_anim_timer_coalescing_and_state_updated() {
    let hwnd = create_test_hwnd(w!("sc-test-dock-leave-timer"), 50, 500, 800, 128);
    let events = Arc::new(Mutex::new(Vec::<DockSurfaceEvent>::new()));
    let events_cb = Arc::clone(&events);

    let regions = InteractiveHitRegions::with_regions(&[RectPx::new(200, 40, 600, 120)]);
    let sub = ClickThroughSubclass::install_with_events(
        hwnd.0 as isize,
        regions,
        false,
        Some(Arc::new(move |ev| {
            events_cb.lock().expect("lock").push(ev);
        })),
    )
    .expect("install_with_events");

    // 1. Coalesce burst of posted WM_MOUSEMOVE messages -> only latest coordinates emitted!
    unsafe {
        for x in 220..270 {
            PostMessageW(Some(hwnd), WM_MOUSEMOVE, WPARAM(0), pack_client_xy(x, 80))
                .expect("PostMessageW WM_MOUSEMOVE");
        }
    }
    pump_window_messages(hwnd);
    {
        let recorded = events.lock().expect("lock");
        let moves: Vec<_> = recorded
            .iter()
            .filter_map(|ev| match ev {
                DockSurfaceEvent::PointerMove {
                    client_x_px,
                    client_y_px,
                    ..
                } => Some((*client_x_px, *client_y_px)),
                _ => None,
            })
            .collect();
        assert_eq!(moves, vec![(269, 80)], "WM_MOUSEMOVE burst must coalesce to last point");
    }

    // 2. Moving into air triggers WM_NCHITTEST outside regions while hovered -> immediate PointerLeave!
    // Re-enter hover state synchronously so any OS-queued WM_MOUSELEAVE from the hidden window's
    // TrackMouseEvent has not already cleared `dock_hovered` before WM_NCHITTEST runs.
    unsafe {
        let _ = SendMessageW(hwnd, WM_MOUSEMOVE, Some(WPARAM(0)), Some(pack_client_xy(300, 80)));
    }
    events.lock().expect("lock").clear();
    let ht_air = unsafe {
        SendMessageW(
            hwnd,
            WM_NCHITTEST,
            Some(WPARAM(0)),
            Some(pack_screen_from_client(hwnd, 40, 10)),
        )
    };
    assert_eq!(ht_air.0, HTTRANSPARENT as isize);
    // Repeated WM_NCHITTEST in air must NOT re-emit duplicate PointerLeave.
    let ht_air_2 = unsafe {
        SendMessageW(
            hwnd,
            WM_NCHITTEST,
            Some(WPARAM(0)),
            Some(pack_screen_from_client(hwnd, 40, 10)),
        )
    };
    assert_eq!(ht_air_2.0, HTTRANSPARENT as isize);
    {
        let recorded = events.lock().expect("lock");
        assert_eq!(*recorded, vec![DockSurfaceEvent::PointerLeave]);
    }
    pump_window_messages(hwnd);

    // 3. Re-hover via WM_MOUSEMOVE, then explicit WM_MOUSELEAVE_MSG -> emits PointerLeave.
    events.lock().expect("lock").clear();
    unsafe {
        let _ = SendMessageW(hwnd, WM_MOUSEMOVE, Some(WPARAM(0)), Some(pack_client_xy(300, 80)));
        let _ = SendMessageW(hwnd, WM_MOUSELEAVE_MSG, Some(WPARAM(0)), Some(LPARAM(0)));
    }
    {
        let recorded = events.lock().expect("lock");
        assert!(matches!(
            recorded.as_slice(),
            [DockSurfaceEvent::PointerMove { .. }, DockSurfaceEvent::PointerLeave]
        ));
    }
    pump_window_messages(hwnd);

    // 4. Coalesced WM_APP_STATE_UPDATED -> single StateUpdated, clears latch for next post.
    events.lock().expect("lock").clear();
    assert!(sub.post_state_updated());
    assert!(!sub.post_state_updated());
    pump_window_messages(hwnd);
    assert_eq!(
        *events.lock().expect("lock"),
        vec![DockSurfaceEvent::StateUpdated]
    );
    assert!(sub.post_state_updated());
    pump_window_messages(hwnd);

    // 5. Animation frame timer: synthetic WM_TIMER + live 8ms Win32 SetTimer activation & stop.
    events.lock().expect("lock").clear();
    assert!(!sub.is_anim_timer_active());
    sub.set_anim_timer_active(true);
    assert!(sub.is_anim_timer_active());
    // Idempotent second enable must succeed cleanly.
    sub.set_anim_timer_active(true);
    assert!(sub.is_anim_timer_active());

    unsafe {
        let _ = SendMessageW(
            hwnd,
            WM_TIMER,
            Some(WPARAM(DOCK_ANIM_TIMER_ID)),
            Some(LPARAM(0)),
        );
    }
    let deadline = Instant::now() + Duration::from_millis(200);
    while Instant::now() < deadline {
        pump_window_messages(hwnd);
        if events
            .lock()
            .expect("lock")
            .iter()
            .filter(|e| matches!(e, DockSurfaceEvent::AnimTick))
            .count()
            >= 2
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        events
            .lock()
            .expect("lock")
            .iter()
            .filter(|e| matches!(e, DockSurfaceEvent::AnimTick))
            .count()
            >= 2,
        "expected synthetic + live 8ms WM_TIMER AnimTick events"
    );

    sub.set_anim_timer_active(false);
    assert!(!sub.is_anim_timer_active());

    unsafe {
        let _ = DestroyWindow(hwnd);
    }
    drop(sub);
}

#[test]
fn menu_surface_interactive_client_rect_coalesced_move_leave_and_state_updated() {
    let hwnd = create_test_hwnd(w!("sc-test-menu-surface"), 100, 100, 360, 440);
    let events = Arc::new(Mutex::new(Vec::<MenuSurfaceEvent>::new()));
    let events_cb = Arc::clone(&events);

    let sub = MenuSurfaceSubclass::install_with_events(
        hwnd.0 as isize,
        false,
        None,
        None,
        Some(Arc::new(move |ev| {
            events_cb.lock().expect("lock").push(ev);
        })),
    )
    .expect("MenuSurfaceSubclass::install_with_events");

    // Default interactive_client_rect = None -> HTCLIENT anywhere.
    let ht_default = unsafe {
        SendMessageW(
            hwnd,
            WM_NCHITTEST,
            Some(WPARAM(0)),
            Some(pack_screen_from_client(hwnd, 5, 5)),
        )
    };
    assert_eq!(ht_default.0, HTCLIENT as isize);

    // Restrict interactive rect to inner card [20, 20..340, 420].
    sub.set_interactive_client_rect(Some(RectPx::new(20, 20, 340, 420)));
    let ht_margin = unsafe {
        SendMessageW(
            hwnd,
            WM_NCHITTEST,
            Some(WPARAM(0)),
            Some(pack_screen_from_client(hwnd, 5, 5)),
        )
    };
    assert_eq!(ht_margin.0, HTTRANSPARENT as isize);

    let ht_card = unsafe {
        SendMessageW(
            hwnd,
            WM_NCHITTEST,
            Some(WPARAM(0)),
            Some(pack_screen_from_client(hwnd, 100, 120)),
        )
    };
    assert_eq!(ht_card.0, HTCLIENT as isize);

    // Clear back to None -> HTCLIENT restored on margin.
    sub.set_interactive_client_rect(None);
    let ht_restored = unsafe {
        SendMessageW(
            hwnd,
            WM_NCHITTEST,
            Some(WPARAM(0)),
            Some(pack_screen_from_client(hwnd, 5, 5)),
        )
    };
    assert_eq!(ht_restored.0, HTCLIENT as isize);

    // Coalesce burst of WM_MOUSEMOVE messages (simulating Volume slider drag).
    unsafe {
        for x in 30..80 {
            PostMessageW(Some(hwnd), WM_MOUSEMOVE, WPARAM(1), pack_client_xy(x, 220))
                .expect("PostMessageW WM_MOUSEMOVE");
        }
    }
    pump_window_messages(hwnd);
    {
        let recorded = events.lock().expect("lock");
        let moves: Vec<_> = recorded
            .iter()
            .filter_map(|ev| match ev {
                MenuSurfaceEvent::MouseMove {
                    client_x,
                    client_y,
                    left_button_down,
                    ..
                } => Some((*client_x, *client_y, *left_button_down)),
                _ => None,
            })
            .collect();
        assert_eq!(moves, vec![(79, 220, true)]);
    }

    // WM_MOUSELEAVE -> MenuSurfaceEvent::MouseLeave.
    events.lock().expect("lock").clear();
    unsafe {
        let _ = SendMessageW(hwnd, WM_MOUSELEAVE_MSG, Some(WPARAM(0)), Some(LPARAM(0)));
    }
    assert_eq!(
        *events.lock().expect("lock"),
        vec![MenuSurfaceEvent::MouseLeave]
    );

    // Coalesced post_state_updated -> MenuSurfaceEvent::StateUpdated.
    events.lock().expect("lock").clear();
    assert!(sub.post_state_updated());
    assert!(!sub.post_state_updated());
    pump_window_messages(hwnd);
    assert_eq!(
        *events.lock().expect("lock"),
        vec![MenuSurfaceEvent::StateUpdated]
    );
    assert!(sub.post_state_updated());
    pump_window_messages(hwnd);

    unsafe {
        let _ = DestroyWindow(hwnd);
    }
    drop(sub);
}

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

unsafe extern "system" fn reentrant_set_capture_wnd_proc(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if umsg == WM_LBUTTONDOWN || umsg == WM_LBUTTONDBLCLK {
        unsafe {
            let _ = SetCapture(hwnd);
        }
    }
    unsafe { DefWindowProcW(hwnd, umsg, wparam, lparam) }
}

#[test]
fn menu_surface_ignores_self_capture_changed_and_captures_on_dblclk() {
    let hwnd = create_test_hwnd(w!("sc-test-reentrant-capture"), 100, 100, 400, 40);
    unsafe {
        SetWindowLongPtrW(
            hwnd,
            GWLP_WNDPROC,
            reentrant_set_capture_wnd_proc as *const () as usize as isize,
        );
    }

    let events = Arc::new(Mutex::new(Vec::<MenuSurfaceEvent>::new()));
    let events_cb = Arc::clone(&events);
    let sub = MenuSurfaceSubclass::install_with_events(
        hwnd.0 as isize,
        false,
        None,
        None,
        Some(Arc::new(move |ev| {
            events_cb.lock().expect("lock").push(ev);
        })),
    )
    .expect("MenuSurfaceSubclass::install_with_events");
    sub.set_capture_on_left_down(true);

    // 1. WM_LBUTTONDOWN: MenuSurfaceSubclass sets capture, then inner WndProc calls SetCapture(hwnd)
    //    again -> Win32 sends synchronous WM_CAPTURECHANGED(lParam == hwnd). Must NOT emit
    //    CaptureChanged and MUST keep is_drag_capturing() == true!
    unsafe {
        let _ = SendMessageW(hwnd, WM_LBUTTONDOWN, Some(WPARAM(1)), Some(pack_client_xy(40, 14)));
    }
    assert!(
        sub.is_drag_capturing(),
        "self WM_CAPTURECHANGED(lParam == hwnd) must not clear drag_capturing"
    );
    {
        let recorded = events.lock().expect("lock");
        assert!(
            !recorded
                .iter()
                .any(|ev| matches!(ev, MenuSurfaceEvent::CaptureChanged)),
            "self WM_CAPTURECHANGED(lParam == hwnd) must not emit CaptureChanged: {recorded:?}"
        );
        assert!(
            recorded.iter().any(|ev| matches!(
                ev,
                MenuSurfaceEvent::MouseDown {
                    msg: WM_LBUTTONDOWN,
                    ..
                }
            )),
            "expected WM_LBUTTONDOWN MouseDown: {recorded:?}"
        );
    }

    unsafe {
        let _ = SendMessageW(hwnd, WM_LBUTTONUP, Some(WPARAM(0)), Some(pack_client_xy(40, 14)));
    }
    assert!(!sub.is_drag_capturing());

    // 2. Fast second click arrives as WM_LBUTTONDBLCLK (CS_DBLCLKS): must capture cleanly AND ignore
    //    inner SetCapture(hwnd)'s synchronous WM_CAPTURECHANGED(lParam == hwnd).
    events.lock().expect("lock").clear();
    unsafe {
        let _ = SendMessageW(
            hwnd,
            WM_LBUTTONDBLCLK,
            Some(WPARAM(1)),
            Some(pack_client_xy(40, 14)),
        );
    }
    assert!(
        sub.is_drag_capturing(),
        "WM_LBUTTONDBLCLK must arm capture_on_left_down and preserve drag_capturing"
    );
    {
        let recorded = events.lock().expect("lock");
        assert!(
            !recorded
                .iter()
                .any(|ev| matches!(ev, MenuSurfaceEvent::CaptureChanged)),
            "self WM_CAPTURECHANGED on WM_LBUTTONDBLCLK must not emit CaptureChanged: {recorded:?}"
        );
        assert!(
            recorded.iter().any(|ev| matches!(
                ev,
                MenuSurfaceEvent::MouseDown {
                    msg: WM_LBUTTONDBLCLK,
                    ..
                }
            )),
            "expected WM_LBUTTONDBLCLK MouseDown: {recorded:?}"
        );
    }

    // 3. Genuine external WM_CAPTURECHANGED (lParam != hwnd) MUST clear drag_capturing and emit
    //    CaptureChanged.
    events.lock().expect("lock").clear();
    unsafe {
        let _ = SendMessageW(hwnd, WM_CAPTURECHANGED, Some(WPARAM(0)), Some(LPARAM(0)));
    }
    assert!(!sub.is_drag_capturing());
    assert!(
        events
            .lock()
            .expect("lock")
            .iter()
            .any(|ev| matches!(ev, MenuSurfaceEvent::CaptureChanged))
    );

    unsafe {
        let _ = DestroyWindow(hwnd);
    }
    drop(sub);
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

#[test]
fn dock_pointer_drag_capture_releases_cleanly_on_lbuttonup_and_suppresses_leave_mid_drag() {
    let hwnd = create_test_hwnd(w!("sc-test-dock-drag-up"), 50, 500, 800, 128);
    let events = Arc::new(Mutex::new(Vec::<DockSurfaceEvent>::new()));
    let events_cb = Arc::clone(&events);
    let cancels = Arc::new(Mutex::new(Vec::<DockDragCaptureCancelReason>::new()));
    let cancels_cb = Arc::clone(&cancels);

    let regions = InteractiveHitRegions::with_regions(&[RectPx::new(200, 40, 600, 120)]);
    let sub = ClickThroughSubclass::install_with_events(
        hwnd.0 as isize,
        regions,
        false,
        Some(Arc::new(move |ev| {
            events_cb.lock().expect("lock").push(ev);
        })),
    )
    .expect("install_with_events");
    sub.set_drag_cancel_hook(Some(Arc::new(move |reason| {
        cancels_cb.lock().expect("lock").push(reason);
    })));
    let handle = sub.drag_capture_handle();

    assert!(!sub.is_pointer_drag_capturing());
    assert!(!handle.is_pointer_drag_capturing());

    // 1. Hover -> press -> engage drag capture (via ClickThroughSubclass).
    unsafe {
        let _ = SendMessageW(hwnd, WM_MOUSEMOVE, Some(WPARAM(0)), Some(pack_client_xy(300, 80)));
        let _ = SendMessageW(hwnd, WM_LBUTTONDOWN, Some(WPARAM(1)), Some(pack_client_xy(300, 80)));
    }
    sub.begin_pointer_drag_capture()
        .expect("begin_pointer_drag_capture");
    assert!(sub.is_pointer_drag_capturing());
    assert!(handle.is_pointer_drag_capturing());
    assert_eq!(unsafe { GetCapture() }, hwnd);

    // Re-entrant self-capture (same HWND) and idempotent second engage must NOT drop capture.
    unsafe {
        let _ = SetCapture(hwnd);
        let _ = SendMessageW(
            hwnd,
            WM_CAPTURECHANGED,
            Some(WPARAM(0)),
            Some(LPARAM(hwnd.0 as isize)),
        );
    }
    sub.set_pointer_drag_capture(true)
        .expect("idempotent set_pointer_drag_capture(true)");
    assert!(sub.is_pointer_drag_capturing());
    assert_eq!(unsafe { GetCapture() }, hwnd);
    assert!(cancels.lock().expect("lock").is_empty());

    // Pending 450ms long-press timer must be cancelled when drag capture begins.
    events.lock().expect("lock").clear();
    unsafe {
        let _ = SendMessageW(
            hwnd,
            WM_TIMER,
            Some(WPARAM(DOCK_LONG_PRESS_TIMER_ID)),
            Some(LPARAM(0)),
        );
    }
    assert!(
        !events
            .lock()
            .expect("lock")
            .iter()
            .any(|ev| matches!(ev, DockSurfaceEvent::LongPress { .. })),
        "beginning drag capture must cancel pending 450ms long-press"
    );

    // Drag upward outside the Dock HWND (negative client Y for drag-out-to-unpin):
    // PointerMove delivers negative coords while WM_MOUSELEAVE is suppressed during capture.
    events.lock().expect("lock").clear();
    unsafe {
        let _ = SendMessageW(hwnd, WM_MOUSEMOVE, Some(WPARAM(1)), Some(pack_client_xy(300, -80)));
        let _ = SendMessageW(hwnd, WM_MOUSELEAVE_MSG, Some(WPARAM(0)), Some(LPARAM(0)));
    }
    {
        let recorded = events.lock().expect("lock");
        assert!(
            recorded.iter().any(|ev| matches!(
                ev,
                DockSurfaceEvent::PointerMove {
                    client_x_px: 300,
                    client_y_px: -80,
                    ..
                }
            )),
            "captured drag must forward negative client Y PointerMove: {recorded:?}"
        );
        assert!(
            !recorded
                .iter()
                .any(|ev| matches!(ev, DockSurfaceEvent::PointerLeave)),
            "WM_MOUSELEAVE must not fire PointerLeave mid-drag: {recorded:?}"
        );
    }

    // Release outside the Dock pill via WM_LBUTTONUP -> releases capture, emits PointerUp(dragged: true)
    // followed by PointerLeave, and never invokes drag-cancel hook.
    events.lock().expect("lock").clear();
    unsafe {
        let _ = SendMessageW(hwnd, WM_LBUTTONUP, Some(WPARAM(0)), Some(pack_client_xy(300, -80)));
    }
    assert!(!sub.is_pointer_drag_capturing());
    assert_ne!(unsafe { GetCapture() }, hwnd);
    assert!(cancels.lock().expect("lock").is_empty());
    {
        let recorded = events.lock().expect("lock");
        assert!(
            matches!(
                recorded.as_slice(),
                [
                    DockSurfaceEvent::PointerUp {
                        client_x_px: 300,
                        client_y_px: -80,
                        dragged: true,
                        ..
                    },
                    DockSurfaceEvent::PointerLeave,
                ]
            ),
            "expected PointerUp(dragged: true) then PointerLeave when releasing outside pill: {recorded:?}"
        );
    }

    // 2. Release INSIDE the Dock pill via WM_LBUTTONUP -> releases capture, emits PointerUp(dragged: true),
    //    and keeps hover active without spurious PointerLeave.
    unsafe {
        let _ = SendMessageW(hwnd, WM_MOUSEMOVE, Some(WPARAM(0)), Some(pack_client_xy(320, 80)));
        let _ = SendMessageW(hwnd, WM_LBUTTONDOWN, Some(WPARAM(1)), Some(pack_client_xy(320, 80)));
    }
    handle
        .begin_pointer_drag_capture()
        .expect("handle.begin_pointer_drag_capture");
    events.lock().expect("lock").clear();
    unsafe {
        let _ = SendMessageW(hwnd, WM_LBUTTONUP, Some(WPARAM(0)), Some(pack_client_xy(320, 80)));
    }
    assert!(!sub.is_pointer_drag_capturing());
    assert_ne!(unsafe { GetCapture() }, hwnd);
    assert!(cancels.lock().expect("lock").is_empty());
    {
        let recorded = events.lock().expect("lock");
        assert!(
            matches!(
                recorded.as_slice(),
                [DockSurfaceEvent::PointerUp {
                    client_x_px: 320,
                    client_y_px: 80,
                    dragged: true,
                    ..
                }]
            ),
            "releasing inside pill must not emit PointerLeave: {recorded:?}"
        );
    }

    // 3. Explicit end_pointer_drag_capture() / set_pointer_drag_capture(false) releases cleanly
    //    without triggering the unexpected-cancel hook.
    sub.set_pointer_drag_capture(true)
        .expect("set_pointer_drag_capture(true)");
    assert!(sub.is_pointer_drag_capturing());
    assert!(sub.end_pointer_drag_capture());
    assert!(!sub.is_pointer_drag_capturing());
    assert!(!sub.end_pointer_drag_capture());
    assert_ne!(unsafe { GetCapture() }, hwnd);
    assert!(cancels.lock().expect("lock").is_empty());

    // 4. Non-owning thread cannot acquire capture (must return Err and leave state false).
    let handle_bg = handle.clone();
    let bg_res = std::thread::spawn(move || handle_bg.begin_pointer_drag_capture())
        .join()
        .expect("join bg thread");
    assert!(bg_res.is_err());
    assert!(!sub.is_pointer_drag_capturing());

    unsafe {
        let _ = DestroyWindow(hwnd);
    }
    drop(sub);
}

#[test]
fn dock_pointer_drag_capture_releases_and_notifies_on_capturechanged_and_cancelmode() {
    let dock_hwnd = create_test_hwnd(w!("sc-test-dock-drag-cancel"), 50, 500, 800, 128);
    let other_hwnd = create_test_hwnd(w!("sc-test-other-capture"), 100, 100, 200, 200);
    let cancels = Arc::new(Mutex::new(Vec::<DockDragCaptureCancelReason>::new()));
    let cancels_cb = Arc::clone(&cancels);

    let regions = InteractiveHitRegions::with_regions(&[RectPx::new(200, 40, 600, 120)]);
    let sub = ClickThroughSubclass::install_with_events(dock_hwnd.0 as isize, regions.clone(), false, None)
        .expect("install_with_events");
    sub.set_drag_cancel_hook(Some(Arc::new(move |reason| {
        cancels_cb.lock().expect("lock").push(reason);
    })));

    // 1. Real external capture steal by another HWND -> WM_CAPTURECHANGED(lParam == other_hwnd).
    //    Must clear Dock drag capture, notify CaptureChanged once, and preserve other_hwnd's capture.
    sub.begin_pointer_drag_capture()
        .expect("begin_pointer_drag_capture");
    assert!(sub.is_pointer_drag_capturing());
    assert_eq!(unsafe { GetCapture() }, dock_hwnd);

    unsafe {
        let _ = SetCapture(other_hwnd);
    }
    assert!(!sub.is_pointer_drag_capturing());
    assert_eq!(
        unsafe { GetCapture() },
        other_hwnd,
        "Dock must not release another window's newly acquired capture"
    );
    assert_eq!(
        *cancels.lock().expect("lock"),
        vec![DockDragCaptureCancelReason::CaptureChanged]
    );
    unsafe {
        let _ = ReleaseCapture();
    }

    // 2. Synthetic WM_CAPTURECHANGED(lParam == 0) while Dock still holds capture -> releases Win32
    //    capture and notifies CaptureChanged exactly once (no double notification).
    cancels.lock().expect("lock").clear();
    sub.begin_pointer_drag_capture()
        .expect("begin_pointer_drag_capture");
    assert_eq!(unsafe { GetCapture() }, dock_hwnd);
    unsafe {
        let _ = SendMessageW(dock_hwnd, WM_CAPTURECHANGED, Some(WPARAM(0)), Some(LPARAM(0)));
    }
    assert!(!sub.is_pointer_drag_capturing());
    assert_ne!(unsafe { GetCapture() }, dock_hwnd);
    assert_eq!(
        *cancels.lock().expect("lock"),
        vec![DockDragCaptureCancelReason::CaptureChanged]
    );

    // 3. WM_CANCELMODE -> unconditionally releases capture and notifies CancelMode exactly once
    //    (must NOT also emit CaptureChanged from ReleaseCapture's synchronous WM_CAPTURECHANGED).
    cancels.lock().expect("lock").clear();
    sub.begin_pointer_drag_capture()
        .expect("begin_pointer_drag_capture");
    assert_eq!(unsafe { GetCapture() }, dock_hwnd);
    unsafe {
        let _ = SendMessageW(dock_hwnd, WM_CANCELMODE, Some(WPARAM(0)), Some(LPARAM(0)));
    }
    assert!(!sub.is_pointer_drag_capturing());
    assert_ne!(unsafe { GetCapture() }, dock_hwnd);
    assert_eq!(
        *cancels.lock().expect("lock"),
        vec![DockDragCaptureCancelReason::CancelMode]
    );

    // 4. Dock hidden mid-drag (`click_through_all = true`) -> next WM_MOUSEMOVE safety-releases
    //    capture, emits CancelMode + PointerLeave, and does NOT forward PointerMove to hidden Dock.
    let dock_events = Arc::new(Mutex::new(Vec::<DockSurfaceEvent>::new()));
    let dock_events_cb = Arc::clone(&dock_events);
    sub.set_event_hook(Some(Arc::new(move |ev| {
        dock_events_cb.lock().expect("lock").push(ev);
    })));
    cancels.lock().expect("lock").clear();
    unsafe {
        let _ = SendMessageW(dock_hwnd, WM_MOUSEMOVE, Some(WPARAM(0)), Some(pack_client_xy(300, 80)));
    }
    dock_events.lock().expect("lock").clear();
    sub.begin_pointer_drag_capture()
        .expect("begin_pointer_drag_capture");
    regions.set_click_through_all(true);
    unsafe {
        let _ = SendMessageW(dock_hwnd, WM_MOUSEMOVE, Some(WPARAM(1)), Some(pack_client_xy(300, 80)));
    }
    assert!(!sub.is_pointer_drag_capturing());
    assert_ne!(unsafe { GetCapture() }, dock_hwnd);
    assert_eq!(
        *cancels.lock().expect("lock"),
        vec![DockDragCaptureCancelReason::CancelMode]
    );
    assert_eq!(
        *dock_events.lock().expect("lock"),
        vec![DockSurfaceEvent::PointerLeave],
        "hidden Dock WM_MOUSEMOVE must emit PointerLeave and suppress PointerMove"
    );

    // 5. While hidden (`click_through_all = true`), acquiring new pointer drag capture is rejected.
    assert!(sub.begin_pointer_drag_capture().is_err());
    assert!(!sub.is_pointer_drag_capturing());
    assert_ne!(unsafe { GetCapture() }, dock_hwnd);

    unsafe {
        let _ = DestroyWindow(other_hwnd);
        let _ = DestroyWindow(dock_hwnd);
    }
    drop(sub);
}

#[test]
fn dock_drag_threshold_8dip_boundary_and_cancel_hover_reconciliation() {
    // 1. Live HWND 8.0 DIP axis-aligned threshold boundary:
    //    <= 8.0 DIP (including exact 8.0 DIP horizontal & diagonal) keeps click + 450ms LongPress;
    //    > 8.0 DIP cancels LongPress and reports PointerUp(dragged: true).
    assert_eq!(DOCK_LONG_PRESS_DRAG_THRESHOLD_DIP, 8.0);
    let offscreen_hwnd = create_test_hwnd(w!("sc-test-dock-8dip-boundary"), -20000, -20000, 800, 128);
    let events = Arc::new(Mutex::new(Vec::<DockSurfaceEvent>::new()));
    let events_cb = Arc::clone(&events);
    let cancels = Arc::new(Mutex::new(Vec::<DockDragCaptureCancelReason>::new()));
    let cancels_cb = Arc::clone(&cancels);

    let regions = InteractiveHitRegions::with_regions(&[RectPx::new(200, 40, 600, 120)]);
    let sub = ClickThroughSubclass::install_with_events(
        offscreen_hwnd.0 as isize,
        regions,
        false,
        Some(Arc::new(move |ev| {
            events_cb.lock().expect("lock").push(ev);
        })),
    )
    .expect("install_with_events");
    sub.set_drag_cancel_hook(Some(Arc::new(move |reason| {
        cancels_cb.lock().expect("lock").push(reason);
    })));

    let scale = get_hwnd_dpi_scale(offscreen_hwnd.0 as isize).max(0.5);
    let within_px = (DOCK_LONG_PRESS_DRAG_THRESHOLD_DIP * scale).floor() as i32;
    let beyond_px = within_px + 1;

    // 1a. Movement <= 8.0 DIP (including diagonal (within_px, within_px)) keeps click & LongPress.
    unsafe {
        let _ = SendMessageW(
            offscreen_hwnd,
            WM_LBUTTONDOWN,
            Some(WPARAM(1)),
            Some(pack_client_xy(300, 80)),
        );
        let _ = SendMessageW(
            offscreen_hwnd,
            WM_MOUSEMOVE,
            Some(WPARAM(1)),
            Some(pack_client_xy(300 + within_px, 80 + within_px)),
        );
        let _ = SendMessageW(
            offscreen_hwnd,
            WM_TIMER,
            Some(WPARAM(DOCK_LONG_PRESS_TIMER_ID)),
            Some(LPARAM(0)),
        );
        let _ = SendMessageW(
            offscreen_hwnd,
            WM_LBUTTONUP,
            Some(WPARAM(0)),
            Some(pack_client_xy(300 + within_px, 80 + within_px)),
        );
    }
    {
        let recorded = events.lock().expect("lock");
        assert!(
            recorded
                .iter()
                .any(|ev| matches!(ev, DockSurfaceEvent::LongPress { .. })),
            "movement <= 8.0 DIP must preserve 450ms LongPress: {recorded:?}"
        );
        assert!(
            recorded
                .iter()
                .any(|ev| matches!(ev, DockSurfaceEvent::PointerUp { dragged: false, .. })),
            "movement <= 8.0 DIP must preserve non-dragged PointerUp: {recorded:?}"
        );
    }

    // 1b. Movement > 8.0 DIP on X cancels LongPress and reports PointerUp(dragged: true).
    events.lock().expect("lock").clear();
    unsafe {
        let _ = SendMessageW(
            offscreen_hwnd,
            WM_LBUTTONDOWN,
            Some(WPARAM(1)),
            Some(pack_client_xy(300, 80)),
        );
        let _ = SendMessageW(
            offscreen_hwnd,
            WM_MOUSEMOVE,
            Some(WPARAM(1)),
            Some(pack_client_xy(300 + beyond_px, 80)),
        );
        let _ = SendMessageW(
            offscreen_hwnd,
            WM_TIMER,
            Some(WPARAM(DOCK_LONG_PRESS_TIMER_ID)),
            Some(LPARAM(0)),
        );
        let _ = SendMessageW(
            offscreen_hwnd,
            WM_LBUTTONUP,
            Some(WPARAM(0)),
            Some(pack_client_xy(300 + beyond_px, 80)),
        );
    }
    {
        let recorded = events.lock().expect("lock");
        assert!(
            !recorded
                .iter()
                .any(|ev| matches!(ev, DockSurfaceEvent::LongPress { .. })),
            "movement > 8.0 DIP must cancel 450ms LongPress: {recorded:?}"
        );
        assert!(
            recorded
                .iter()
                .any(|ev| matches!(ev, DockSurfaceEvent::PointerUp { dragged: true, .. })),
            "movement > 8.0 DIP must report PointerUp(dragged: true): {recorded:?}"
        );
    }

    // 2. External WM_CAPTURECHANGED & WM_CANCELMODE while cursor is outside offscreen Dock HWND
    //    must reconcile stale hover state and emit PointerLeave (not leave dock_hovered stuck).
    for (msg, expected_reason) in [
        (WM_CAPTURECHANGED, DockDragCaptureCancelReason::CaptureChanged),
        (WM_CANCELMODE, DockDragCaptureCancelReason::CancelMode),
    ] {
        events.lock().expect("lock").clear();
        cancels.lock().expect("lock").clear();
        unsafe {
            let _ = SendMessageW(
                offscreen_hwnd,
                WM_MOUSEMOVE,
                Some(WPARAM(0)),
                Some(pack_client_xy(300, 80)),
            );
        }
        sub.begin_pointer_drag_capture()
            .expect("begin_pointer_drag_capture");
        // Simulate WM_MOUSELEAVE suppressed during drag-out above pill.
        unsafe {
            let _ = SendMessageW(
                offscreen_hwnd,
                WM_MOUSELEAVE_MSG,
                Some(WPARAM(0)),
                Some(LPARAM(0)),
            );
        }
        events.lock().expect("lock").clear();
        unsafe {
            let _ = SendMessageW(offscreen_hwnd, msg, Some(WPARAM(0)), Some(LPARAM(0)));
        }
        assert!(!sub.is_pointer_drag_capturing());
        assert_eq!(*cancels.lock().expect("lock"), vec![expected_reason]);
        assert_eq!(
            *events.lock().expect("lock"),
            vec![DockSurfaceEvent::PointerLeave],
            "cancelling drag capture while cursor is outside pill must emit PointerLeave"
        );
    }

    unsafe {
        let _ = DestroyWindow(offscreen_hwnd);
    }
    drop(sub);

    // 3. When cursor IS still inside the Dock interactive region during WM_CANCELMODE, hover stays
    //    active without a spurious PointerLeave.
    if let Some((cursor_x, cursor_y)) = sync_cursor_screen_point() {
        let cursor_hwnd = create_test_hwnd(
            w!("sc-test-dock-cancel-inside"),
            cursor_x - 100,
            cursor_y - 60,
            200,
            120,
        );
        let inside_events = Arc::new(Mutex::new(Vec::<DockSurfaceEvent>::new()));
        let inside_events_cb = Arc::clone(&inside_events);
        let inside_sub = ClickThroughSubclass::install_with_events(
            cursor_hwnd.0 as isize,
            InteractiveHitRegions::with_regions(&[RectPx::new(0, 0, 200, 120)]),
            false,
            Some(Arc::new(move |ev| {
                inside_events_cb.lock().expect("lock").push(ev);
            })),
        )
        .expect("install_with_events");

        unsafe {
            let _ = SendMessageW(
                cursor_hwnd,
                WM_MOUSEMOVE,
                Some(WPARAM(0)),
                Some(pack_client_xy(100, 60)),
            );
        }
        inside_sub
            .begin_pointer_drag_capture()
            .expect("begin_pointer_drag_capture");
        inside_events.lock().expect("lock").clear();
        unsafe {
            let _ = SendMessageW(cursor_hwnd, WM_CANCELMODE, Some(WPARAM(0)), Some(LPARAM(0)));
        }
        assert!(!inside_sub.is_pointer_drag_capturing());
        assert!(
            !inside_events
                .lock()
                .expect("lock")
                .iter()
                .any(|ev| matches!(ev, DockSurfaceEvent::PointerLeave)),
            "cancelling capture while cursor remains inside Dock pill must not emit spurious PointerLeave"
        );

        unsafe {
            let _ = DestroyWindow(cursor_hwnd);
        }
        drop(inside_sub);
    }
}

#[test]
fn dock_pointer_drag_capture_releases_and_notifies_on_drop_and_ncdestroy() {
    // Case A: Drop ClickThroughSubclass while HWND is still alive and capturing.
    {
        let hwnd = create_test_hwnd(w!("sc-test-dock-drag-drop"), 50, 500, 800, 128);
        let cancels = Arc::new(Mutex::new(Vec::<DockDragCaptureCancelReason>::new()));
        let cancels_cb = Arc::clone(&cancels);
        let sub = ClickThroughSubclass::install_with_events(
            hwnd.0 as isize,
            InteractiveHitRegions::new(),
            false,
            None,
        )
        .expect("install_with_events");
        sub.set_drag_cancel_hook(Some(Arc::new(move |reason| {
            cancels_cb.lock().expect("lock").push(reason);
        })));
        let handle = sub.drag_capture_handle();

        sub.begin_pointer_drag_capture()
            .expect("begin_pointer_drag_capture");
        assert!(sub.is_pointer_drag_capturing());
        assert_eq!(unsafe { GetCapture() }, hwnd);

        drop(sub);
        assert!(!handle.is_pointer_drag_capturing());
        assert_ne!(unsafe { GetCapture() }, hwnd);
        assert_eq!(
            *cancels.lock().expect("lock"),
            vec![DockDragCaptureCancelReason::Teardown]
        );
        // Acquiring capture after subclass detach must fail cleanly.
        assert!(handle.begin_pointer_drag_capture().is_err());

        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }

    // Case B: DestroyWindow (WM_NCDESTROY) while capturing, followed by Drop -> single Teardown notify.
    {
        let hwnd = create_test_hwnd(w!("sc-test-dock-drag-ncdestroy"), 50, 500, 800, 128);
        let cancels = Arc::new(Mutex::new(Vec::<DockDragCaptureCancelReason>::new()));
        let cancels_cb = Arc::clone(&cancels);
        let sub = ClickThroughSubclass::install_with_events(
            hwnd.0 as isize,
            InteractiveHitRegions::new(),
            false,
            None,
        )
        .expect("install_with_events");
        sub.set_drag_cancel_hook(Some(Arc::new(move |reason| {
            cancels_cb.lock().expect("lock").push(reason);
        })));

        sub.begin_pointer_drag_capture()
            .expect("begin_pointer_drag_capture");
        assert_eq!(unsafe { GetCapture() }, hwnd);

        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        assert!(!sub.is_pointer_drag_capturing());
        assert_ne!(unsafe { GetCapture() }, hwnd);
        assert_eq!(
            *cancels.lock().expect("lock"),
            vec![DockDragCaptureCancelReason::Teardown]
        );

        drop(sub);
        assert_eq!(
            *cancels.lock().expect("lock"),
            vec![DockDragCaptureCancelReason::Teardown],
            "Drop after WM_NCDESTROY must not double-notify Teardown"
        );
    }
}

#[test]
fn multi_monitor_concurrent_backdrops_and_subclasses_remain_isolated_across_hotplug_teardown() {
    // Spawn 3 concurrent real Win32 HWNDs sharing the same UI thread's DirectComposition
    // Compositor & D2D1Factory:
    //  1. Primary Dock (150% DPI squircle)
    //  2. Secondary Dock (negative multi-monitor coordinates, 100% DPI squircle)
    //  3. Apps Launcher floating glass window (125% DPI circular rounded popover style)
    let primary_hwnd = create_test_hwnd(w!("sc-test-primary-dock"), 100, 900, 900, 128);
    let secondary_hwnd = create_test_hwnd(w!("sc-test-secondary-dock"), -1500, 900, 800, 128);
    let apps_hwnd = create_test_hwnd(w!("sc-test-apps-launcher"), 300, 160, 760, 560);

    let mut primary_bd = HostBackdropController::attach_with_style(
        primary_hwnd.0 as isize,
        BackdropStyle::dock_and_menubar(),
    )
    .expect("attach primary Dock backdrop");
    let mut secondary_bd = HostBackdropController::attach_with_style(
        secondary_hwnd.0 as isize,
        BackdropStyle::dock_and_menubar(),
    )
    .expect("attach secondary Dock backdrop");
    let mut apps_bd = HostBackdropController::attach_with_style(
        apps_hwnd.0 as isize,
        BackdropStyle::popover(),
    )
    .expect("attach apps launcher backdrop");

    // All three controllers must initialize D2D1 effect brushes independently with zero fallback.
    assert!(primary_bd.uses_effect_brush());
    assert!(secondary_bd.uses_effect_brush());
    assert!(apps_bd.uses_effect_brush());
    assert!(primary_bd.last_fallback_reason().is_none());
    assert!(secondary_bd.last_fallback_reason().is_none());
    assert!(apps_bd.last_fallback_reason().is_none());

    // Update each surface at mixed DPI scales with distinct clip modes (squircle vs circular).
    let primary_region = BackdropRegion::new(170.0, 56.0, 560.0, 64.0, 18.0);
    let secondary_region = BackdropRegion::new(120.0, 56.0, 560.0, 64.0, 18.0);
    let apps_region = BackdropRegion::new(20.0, 20.0, 720.0, 520.0, 20.0);

    primary_bd
        .update_region(primary_region, 1.5)
        .expect("primary update_region @ 1.5x");
    secondary_bd
        .update_region(secondary_region, 1.0)
        .expect("secondary update_region @ 1.0x");
    apps_bd
        .update_circular_rounded_region(apps_region, 1.25)
        .expect("apps update_circular_rounded_region @ 1.25x");

    assert!(primary_bd.is_visible() && primary_bd.uses_squircle_clip());
    assert!(secondary_bd.is_visible() && secondary_bd.uses_squircle_clip());
    assert!(apps_bd.is_visible() && !apps_bd.uses_squircle_clip());
    assert_eq!(
        primary_bd.last_physical_region(),
        Some(primary_region.to_physical_px(1.5))
    );
    assert_eq!(
        secondary_bd.last_physical_region(),
        Some(secondary_region.to_physical_px(1.0))
    );
    assert_eq!(
        apps_bd.last_physical_region(),
        Some(apps_region.to_physical_px(1.25))
    );

    // Install independent ClickThroughSubclasses on primary and secondary Docks.
    let primary_regions = InteractiveHitRegions::with_regions(&[RectPx::new(255, 48, 645, 124)]);
    let secondary_regions = InteractiveHitRegions::with_regions(&[RectPx::new(120, 48, 680, 124)]);
    let primary_events = Arc::new(Mutex::new(Vec::<DockSurfaceEvent>::new()));
    let secondary_events = Arc::new(Mutex::new(Vec::<DockSurfaceEvent>::new()));
    let primary_display_changes = Arc::new(Mutex::new(Vec::<DisplayChangeKind>::new()));
    let secondary_display_changes = Arc::new(Mutex::new(Vec::<DisplayChangeKind>::new()));

    let p_ev = Arc::clone(&primary_events);
    let primary_sub = ClickThroughSubclass::install_with_events(
        primary_hwnd.0 as isize,
        primary_regions.clone(),
        false,
        Some(Arc::new(move |ev| {
            p_ev.lock().expect("lock").push(ev);
        })),
    )
    .expect("install primary ClickThroughSubclass");

    let s_ev = Arc::clone(&secondary_events);
    let secondary_sub = ClickThroughSubclass::install_with_events(
        secondary_hwnd.0 as isize,
        secondary_regions.clone(),
        false,
        Some(Arc::new(move |ev| {
            s_ev.lock().expect("lock").push(ev);
        })),
    )
    .expect("install secondary ClickThroughSubclass");

    assert_ne!(
        primary_sub.subclass_id(),
        secondary_sub.subclass_id(),
        "concurrent ClickThroughSubclasses must carry distinct subclass IDs"
    );

    let p_dc = Arc::clone(&primary_display_changes);
    primary_sub.set_display_change_hook(Some(Arc::new(move |kind| {
        p_dc.lock().expect("lock").push(kind);
    })));
    let s_dc = Arc::clone(&secondary_display_changes);
    secondary_sub.set_display_change_hook(Some(Arc::new(move |kind| {
        s_dc.lock().expect("lock").push(kind);
    })));

    // 1. Verify WM_NCHITTEST isolation (including negative screen coords on secondary monitor).
    let ht_primary_hit = unsafe {
        SendMessageW(
            primary_hwnd,
            WM_NCHITTEST,
            Some(WPARAM(0)),
            Some(pack_screen_from_client(primary_hwnd, 400, 80)),
        )
    };
    let ht_secondary_hit = unsafe {
        SendMessageW(
            secondary_hwnd,
            WM_NCHITTEST,
            Some(WPARAM(0)),
            Some(pack_screen_from_client(secondary_hwnd, 400, 80)),
        )
    };
    let ht_secondary_air = unsafe {
        SendMessageW(
            secondary_hwnd,
            WM_NCHITTEST,
            Some(WPARAM(0)),
            Some(pack_screen_from_client(secondary_hwnd, 30, 10)),
        )
    };
    assert_eq!(ht_primary_hit.0, HTCLIENT as isize);
    assert_eq!(ht_secondary_hit.0, HTCLIENT as isize);
    assert_eq!(ht_secondary_air.0, HTTRANSPARENT as isize);

    // 2. Per-monitor fullscreen hide on secondary Dock must NOT affect primary Dock or Apps Launcher.
    secondary_regions.set_click_through_all(true);
    set_shell_overlay_fullscreen_hidden(secondary_hwnd.0 as isize, true, Some(&mut secondary_bd), None)
        .expect("fullscreen-hide secondary Dock");
    assert!(!secondary_bd.is_visible());
    assert!(primary_bd.is_visible() && primary_bd.uses_squircle_clip());
    assert!(apps_bd.is_visible());
    let ht_secondary_hidden = unsafe {
        SendMessageW(
            secondary_hwnd,
            WM_NCHITTEST,
            Some(WPARAM(0)),
            Some(pack_screen_from_client(secondary_hwnd, 400, 80)),
        )
    };
    let ht_primary_still_hit = unsafe {
        SendMessageW(
            primary_hwnd,
            WM_NCHITTEST,
            Some(WPARAM(0)),
            Some(pack_screen_from_client(primary_hwnd, 400, 80)),
        )
    };
    assert_eq!(ht_secondary_hidden.0, HTTRANSPARENT as isize);
    assert_eq!(ht_primary_still_hit.0, HTCLIENT as isize);

    // Restore secondary Dock at a new DPI scale (1.25x) cleanly.
    secondary_regions.set_click_through_all(false);
    set_shell_overlay_fullscreen_hidden(
        secondary_hwnd.0 as isize,
        false,
        Some(&mut secondary_bd),
        Some((secondary_region, 1.25)),
    )
    .expect("restore secondary Dock @ 1.25x");
    assert!(secondary_bd.is_visible() && secondary_bd.uses_squircle_clip());
    assert_eq!(
        secondary_bd.last_physical_region(),
        Some(secondary_region.to_physical_px(1.25))
    );

    // 3. Verify independent WM_DISPLAYCHANGE / WM_DPICHANGED hook dispatch per HWND.
    unsafe {
        let _ = SendMessageW(primary_hwnd, WM_DISPLAYCHANGE, Some(WPARAM(32)), Some(LPARAM(0)));
        let _ = SendMessageW(primary_hwnd, WM_DPICHANGED, Some(WPARAM(0)), Some(LPARAM(0)));
        let _ = SendMessageW(secondary_hwnd, WM_DPICHANGED, Some(WPARAM(0)), Some(LPARAM(0)));
    }
    assert_eq!(
        *primary_display_changes.lock().expect("lock"),
        vec![DisplayChangeKind::DisplayChange, DisplayChangeKind::DpiChanged]
    );
    assert_eq!(
        *secondary_display_changes.lock().expect("lock"),
        vec![DisplayChangeKind::DpiChanged]
    );

    // 4. Independent WM_MOUSEMOVE coalescing, state-updated posts, and anim timers per Dock HWND.
    unsafe {
        for x in 260..280 {
            PostMessageW(Some(primary_hwnd), WM_MOUSEMOVE, WPARAM(0), pack_client_xy(x, 80))
                .expect("post primary move");
        }
        for x in 140..155 {
            PostMessageW(Some(secondary_hwnd), WM_MOUSEMOVE, WPARAM(0), pack_client_xy(x, 80))
                .expect("post secondary move");
        }
    }
    assert!(primary_sub.post_state_updated());
    assert!(secondary_sub.post_state_updated());
    pump_window_messages(primary_hwnd);
    pump_window_messages(secondary_hwnd);
    assert!(
        primary_events
            .lock()
            .expect("lock")
            .iter()
            .any(|e| matches!(e, DockSurfaceEvent::PointerMove { client_x_px: 279, .. }))
    );
    assert!(
        secondary_events
            .lock()
            .expect("lock")
            .iter()
            .any(|e| matches!(e, DockSurfaceEvent::PointerMove { client_x_px: 154, .. }))
    );
    assert!(
        primary_events
            .lock()
            .expect("lock")
            .iter()
            .any(|e| matches!(e, DockSurfaceEvent::StateUpdated))
    );
    assert!(
        secondary_events
            .lock()
            .expect("lock")
            .iter()
            .any(|e| matches!(e, DockSurfaceEvent::StateUpdated))
    );

    // 5. Dropping & destroying secondary Dock while primary Dock holds drag capture must NOT
    //    disrupt primary Dock's capture, backdrop, or display-change notifications.
    let secondary_drag_handle = secondary_sub.drag_capture_handle();
    primary_sub
        .begin_pointer_drag_capture()
        .expect("primary begin_pointer_drag_capture");
    assert_eq!(unsafe { GetCapture() }, primary_hwnd);

    drop(secondary_sub);
    drop(secondary_bd);
    unsafe {
        let _ = DestroyWindow(secondary_hwnd);
    }
    assert!(secondary_drag_handle.is_detached());
    assert!(
        primary_sub.is_pointer_drag_capturing() && unsafe { GetCapture() } == primary_hwnd,
        "tearing down secondary Dock must never release primary Dock's mouse capture"
    );
    assert!(primary_sub.end_pointer_drag_capture());
    assert_ne!(unsafe { GetCapture() }, primary_hwnd);

    // Primary Dock and Apps Launcher must keep updating cleanly on the shared Compositor after
    // secondary Dock teardown (including hot-replugging a replacement secondary Dock HWND).
    primary_bd
        .update_region(BackdropRegion::new(150.0, 56.0, 600.0, 64.0, 18.0), 1.75)
        .expect("primary post-teardown update_region @ 1.75x");
    apps_bd
        .update_circular_rounded_region(BackdropRegion::new(20.0, 20.0, 700.0, 500.0, 20.0), 1.5)
        .expect("apps post-teardown update @ 1.5x");
    assert!(primary_bd.uses_squircle_clip() && primary_bd.last_fallback_reason().is_none());
    assert!(!apps_bd.uses_squircle_clip() && apps_bd.last_fallback_reason().is_none());

    // Simulate secondary monitor hot-replug with a brand-new HWND on the same thread.
    let replug_hwnd = create_test_hwnd(w!("sc-test-secondary-dock-replug"), -1600, 900, 800, 128);
    let mut replug_bd = HostBackdropController::attach_with_style(
        replug_hwnd.0 as isize,
        BackdropStyle::dock_and_menubar(),
    )
    .expect("replug secondary Dock backdrop");
    replug_bd
        .update_region(secondary_region, 1.0)
        .expect("replug secondary update_region");
    assert!(replug_bd.uses_effect_brush() && replug_bd.uses_squircle_clip());
    assert!(replug_bd.last_fallback_reason().is_none());

    let replug_sub = ClickThroughSubclass::install(
        replug_hwnd.0 as isize,
        InteractiveHitRegions::with_regions(&[RectPx::new(120, 48, 680, 124)]),
    )
    .expect("replug secondary ClickThroughSubclass");
    assert_ne!(replug_sub.subclass_id(), primary_sub.subclass_id());
    let ht_replug = unsafe {
        SendMessageW(
            replug_hwnd,
            WM_NCHITTEST,
            Some(WPARAM(0)),
            Some(pack_screen_from_client(replug_hwnd, 300, 80)),
        )
    };
    assert_eq!(ht_replug.0, HTCLIENT as isize);

    // Clearing display-change hook stops further notifications.
    primary_display_changes.lock().expect("lock").clear();
    primary_sub.set_display_change_hook(None);
    unsafe {
        let _ = SendMessageW(primary_hwnd, WM_DISPLAYCHANGE, Some(WPARAM(32)), Some(LPARAM(0)));
    }
    assert!(primary_display_changes.lock().expect("lock").is_empty());

    // Final cleanup in mixed order (subclass/backdrop drop + DestroyWindow).
    drop(replug_sub);
    drop(replug_bd);
    drop(apps_bd);
    drop(primary_sub);
    drop(primary_bd);
    unsafe {
        let _ = DestroyWindow(replug_hwnd);
        let _ = DestroyWindow(apps_hwnd);
        let _ = DestroyWindow(primary_hwnd);
    }
}

#[test]
fn host_backdrop_parameterized_smoothing_and_36dip_shadow_margin_click_through() {
    use shell_compositor::backdrop::{FIGMA_CORNER_SMOOTHING_DEFAULT, FIGMA_CORNER_SMOOTHING_FULL};

    let scale = 1.5_f32;
    let margin_dip = 36.0_f32;
    let card_px = RectPx::new(300, 80, 620, 400);
    let (outer_px, inner_client_px) =
        expand_card_rect_with_shadow_margin_px(card_px, margin_dip, scale);
    let m_px = (margin_dip * scale).ceil() as i32;
    assert_eq!(m_px, 54);
    assert_eq!(inner_client_px.left, m_px);
    assert_eq!(inner_client_px.top, m_px);
    assert_eq!(inner_client_px.width(), card_px.width());
    assert_eq!(inner_client_px.height(), card_px.height());

    let hwnd = create_test_hwnd(
        w!("sc-test-figma-smoothing-margin"),
        outer_px.left,
        outer_px.top,
        outer_px.width(),
        outer_px.height(),
    );

    let mut bd = HostBackdropController::attach_with_style(
        hwnd.0 as isize,
        BackdropStyle::regular_glass(),
    )
    .expect("HostBackdropController::attach_with_style");

    let region = BackdropRegion::new(margin_dip, margin_dip, 213.33, 213.33, 12.0);
    bd.update_region_with_smoothing(region, scale, FIGMA_CORNER_SMOOTHING_DEFAULT)
        .expect("sm=0.6 update");
    assert!(bd.uses_squircle_clip());
    assert!(bd.last_fallback_reason().is_none());

    // Switching to `sm = 1.0` on the exact same region must re-bake the D2D1 squircle clip cleanly.
    bd.update_region_with_smoothing(region, scale, FIGMA_CORNER_SMOOTHING_FULL)
        .expect("sm=1.0 update");
    assert!(bd.uses_squircle_clip());
    assert!(bd.last_fallback_reason().is_none());

    // Switching to `sm = 0.0` falls back cleanly to circular `RoundedRectangleGeometry`.
    bd.update_region_with_smoothing(region, scale, 0.0)
        .expect("sm=0.0 circular update");
    assert!(!bd.uses_squircle_clip());
    assert!(bd.last_fallback_reason().is_none());

    // `MenuSurfaceSubclass::set_interactive_client_rect` synchronized with `36.0 DIP` shadow margin:
    // outer 1px perimeter and shadow halo MUST return HTTRANSPARENT; inner card MUST return HTCLIENT.
    let sub = MenuSurfaceSubclass::install_with_events(hwnd.0 as isize, false, None, None, None)
        .expect("MenuSurfaceSubclass::install_with_events");
    sub.set_interactive_client_rect(Some(inner_client_px));

    for &(cx, cy) in &[
        (0, 0),
        (outer_px.width() - 1, outer_px.height() - 1),
        (m_px - 2, m_px + 20),
        (inner_client_px.right + 2, m_px + 20),
        (m_px + 20, m_px - 2),
        (m_px + 20, inner_client_px.bottom + 2),
    ] {
        let ht = unsafe {
            SendMessageW(
                hwnd,
                WM_NCHITTEST,
                Some(WPARAM(0)),
                Some(pack_screen_from_client(hwnd, cx, cy)),
            )
        };
        assert_eq!(
            ht.0, HTTRANSPARENT as isize,
            "transparent shadow margin point ({cx}, {cy}) must click through (HTTRANSPARENT)"
        );
    }

    let ht_in = unsafe {
        SendMessageW(
            hwnd,
            WM_NCHITTEST,
            Some(WPARAM(0)),
            Some(pack_screen_from_client(hwnd, m_px + 10, m_px + 10)),
        )
    };
    assert_eq!(ht_in.0, HTCLIENT as isize);

    drop(sub);
    drop(bd);
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

#[test]
fn vsync_hover_sampling_fast_path_coalesces_1000hz_moves_and_syncs_clicks() {
    use std::sync::atomic::AtomicUsize;
    use windows::Win32::UI::WindowsAndMessaging::{WM_RBUTTONDOWN, WM_RBUTTONUP};

    static BASE_MOVE_COUNT: AtomicUsize = AtomicUsize::new(0);
    static BASE_LDOWN_COUNT: AtomicUsize = AtomicUsize::new(0);
    static BASE_RDOWN_COUNT: AtomicUsize = AtomicUsize::new(0);
    static BASE_LAST_MOVE_LPARAM: std::sync::atomic::AtomicIsize =
        std::sync::atomic::AtomicIsize::new(0);

    unsafe extern "system" fn recording_wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_MOUSEMOVE => {
                BASE_MOVE_COUNT.fetch_add(1, Ordering::Relaxed);
                BASE_LAST_MOVE_LPARAM.store(lparam.0, Ordering::Relaxed);
            }
            WM_LBUTTONDOWN => {
                BASE_LDOWN_COUNT.fetch_add(1, Ordering::Relaxed);
            }
            WM_RBUTTONDOWN => {
                BASE_RDOWN_COUNT.fetch_add(1, Ordering::Relaxed);
            }
            _ => {}
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    BASE_MOVE_COUNT.store(0, Ordering::Relaxed);
    BASE_LDOWN_COUNT.store(0, Ordering::Relaxed);
    BASE_RDOWN_COUNT.store(0, Ordering::Relaxed);
    BASE_LAST_MOVE_LPARAM.store(0, Ordering::Relaxed);

    let hwnd = create_test_hwnd(w!("sc-test-vsync-hover"), 60, 500, 900, 180);
    unsafe {
        let _ = SetWindowLongPtrW(hwnd, GWLP_WNDPROC, recording_wndproc as *const () as isize);
    }

    let events = Arc::new(Mutex::new(Vec::<DockSurfaceEvent>::new()));
    let events_cb = Arc::clone(&events);
    let regions = InteractiveHitRegions::with_regions(&[RectPx::new(150, 40, 750, 170)]);
    let sub = ClickThroughSubclass::install_with_events(
        hwnd.0 as isize,
        regions,
        false,
        Some(Arc::new(move |ev| {
            events_cb.lock().expect("lock").push(ev);
        })),
    )
    .expect("install_with_events");
    sub.set_cached_dpi_scale(1.5);
    sub.set_vsync_hover_sampling(true);
    assert!(sub.is_vsync_hover_sampling());

    // 1. Burst 500 passive hover WM_MOUSEMOVE messages: must stay fast (<0.25 ms avg in debug /
    //    <0.05 ms avg in release), forward 0 messages to the base WndProc / on_event PointerMove,
    //    and coalesce into a single wakeup.
    let t0 = Instant::now();
    for i in 0..500 {
        let x = 200 + (i % 400);
        unsafe {
            let _ = SendMessageW(hwnd, WM_MOUSEMOVE, Some(WPARAM(0)), Some(pack_client_xy(x, 120)));
        }
    }
    let elapsed_us = t0.elapsed().as_micros() as f64;
    let avg_ms = (elapsed_us / 500.0) / 1000.0;
    let max_avg_ms = if cfg!(debug_assertions) { 0.25 } else { 0.05 };
    assert!(
        avg_ms < max_avg_ms,
        "VSync hover WM_MOUSEMOVE fast path must be < {max_avg_ms:.2} ms/msg, got {avg_ms:.5} ms"
    );
    assert_eq!(
        BASE_MOVE_COUNT.load(Ordering::Relaxed),
        0,
        "passive hover WM_MOUSEMOVE must not forward into winit base WndProc"
    );
    assert!(sub.is_dock_hovered());
    assert!(sub.is_pointer_dirty());
    assert!(sub.take_pointer_dirty());
    assert!(!sub.is_pointer_dirty());

    pump_window_messages(hwnd);
    {
        let recorded = events.lock().expect("lock");
        let pointer_moves = recorded
            .iter()
            .filter(|e| matches!(e, DockSurfaceEvent::PointerMove { .. }))
            .count();
        let state_wakes = recorded
            .iter()
            .filter(|e| matches!(e, DockSurfaceEvent::StateUpdated))
            .count();
        assert_eq!(pointer_moves, 0, "passive hover must emit 0 sync PointerMove events");
        assert_eq!(state_wakes, 1, "500 hover moves must coalesce into 1 wakeup");
    }

    // 2. Left click synchronizes exact pointer position into base WndProc before WM_LBUTTONDOWN.
    events.lock().expect("lock").clear();
    let click_lp = pack_client_xy(320, 118);
    unsafe {
        let _ = SendMessageW(hwnd, WM_LBUTTONDOWN, Some(WPARAM(1)), Some(click_lp));
        // Dragging while left button is held still forwards PointerMove for Dock pin reorder.
        let _ = SendMessageW(
            hwnd,
            WM_MOUSEMOVE,
            Some(WPARAM(1)),
            Some(pack_client_xy(380, 118)),
        );
        let _ = SendMessageW(
            hwnd,
            WM_LBUTTONUP,
            Some(WPARAM(0)),
            Some(pack_client_xy(380, 118)),
        );
    }
    assert_eq!(BASE_LDOWN_COUNT.load(Ordering::Relaxed), 1);
    assert!(
        BASE_MOVE_COUNT.load(Ordering::Relaxed) >= 2,
        "click + drag must sync coordinates to base WndProc"
    );
    {
        let recorded = events.lock().expect("lock");
        assert!(
            recorded
                .iter()
                .any(|e| matches!(e, DockSurfaceEvent::PointerMove { client_x_px: 380, .. })),
            "active left-button drag must still emit PointerMove: {recorded:?}"
        );
    }

    // 3. Right click also syncs exact coordinates to base WndProc before WM_RBUTTONDOWN.
    let rclick_lp = pack_client_xy(410, 122);
    unsafe {
        let _ = SendMessageW(hwnd, WM_RBUTTONDOWN, Some(WPARAM(2)), Some(rclick_lp));
        let _ = SendMessageW(hwnd, WM_RBUTTONUP, Some(WPARAM(0)), Some(rclick_lp));
    }
    assert_eq!(BASE_RDOWN_COUNT.load(Ordering::Relaxed), 1);
    assert_eq!(BASE_LAST_MOVE_LPARAM.load(Ordering::Relaxed), rclick_lp.0);

    // 4. Moving into transparent air via WM_NCHITTEST triggers PointerLeave + dirty wakeup once.
    events.lock().expect("lock").clear();
    let ht_air = unsafe {
        SendMessageW(
            hwnd,
            WM_NCHITTEST,
            Some(WPARAM(0)),
            Some(pack_screen_from_client(hwnd, 20, 10)),
        )
    };
    assert_eq!(ht_air.0, HTTRANSPARENT as isize);
    assert!(!sub.is_dock_hovered());
    assert!(sub.take_pointer_dirty());
    pump_window_messages(hwnd);
    {
        let recorded = events.lock().expect("lock");
        assert!(
            recorded
                .iter()
                .any(|e| matches!(e, DockSurfaceEvent::PointerLeave)),
            "expected PointerLeave on air transition: {recorded:?}"
        );
    }

    drop(sub);
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

#[test]
fn dock_set_window_pos_telemetry_proves_zero_calls_during_hover_region_updates() {
    use shell_compositor::{
        dock_set_window_pos_count, position_window_px, register_tracked_dock_hwnd,
        reset_dock_set_window_pos_count,
    };

    let hwnd = create_test_hwnd(w!("sc-test-dock-swp-telemetry"), 100, 600, 800, 180);
    let raw = hwnd.0 as isize;
    register_tracked_dock_hwnd(raw);
    reset_dock_set_window_pos_count();

    // Initial allocation calls SetWindowPos once.
    position_window_px(raw, 100, 600, 800, 180).expect("initial position_window_px");
    assert_eq!(dock_set_window_pos_count(), 1);

    // During hover/slide, updating hit regions & HostBackdrop across 120 frames performs 0 SetWindowPos calls.
    reset_dock_set_window_pos_count();
    let regions = InteractiveHitRegions::new();
    let mut bd = HostBackdropController::attach_with_style(raw, BackdropStyle::dock_and_menubar())
        .expect("HostBackdropController::attach_with_style");
    for frame in 0..120 {
        let x = 80.0 + (frame as f32) * 0.5;
        let w = 520.0 + ((frame as f32) * 0.1).sin() * 24.0;
        regions.set_single_region(RectPx::from_dip(x - 16.0, 48.0, w + 32.0, 96.0, 1.5));
        bd.update_region(BackdropRegion::new(x, 80.0, w, 64.0, 18.0), 1.5)
            .expect("update_region");
    }
    assert_eq!(
        dock_set_window_pos_count(),
        0,
        "hover sweep updating InteractiveHitRegions + HostBackdrop must make 0 SetWindowPos calls"
    );

    register_tracked_dock_hwnd(0);
    drop(bd);
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

//! MenuSurfaceSubclass interactive rect, coalesced move/leave, and self-capture handling.

use super::common::*;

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


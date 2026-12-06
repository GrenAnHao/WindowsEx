//! Dock subclass: pointer leave/timer coalescing, drag capture lifecycle, SetWindowPos telemetry.

use super::common::*;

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

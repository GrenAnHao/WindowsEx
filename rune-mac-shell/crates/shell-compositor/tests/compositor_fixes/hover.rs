//! VSync hover sampling fast path: coalesce 1000Hz moves and sync clicks.

use super::common::*;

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


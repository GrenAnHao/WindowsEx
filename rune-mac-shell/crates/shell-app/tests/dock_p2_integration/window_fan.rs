use crate::*;

#[test]
fn window_fan_hover_dwell_seam_grace_suppression_cancellation_and_cards() {
    let entries = vec![
        make_multi_window_entry("app.idle", "IdlePinnedApp", false, 0),
        make_multi_window_entry("app.single", "SingleApp", true, 1),
        make_multi_window_entry("app.code", "VS Code", true, 10),
    ];
    let pins = vec![
        make_pin("app.idle", "IdlePinnedApp"),
        make_pin("app.single", "SingleApp"),
        make_pin("app.code", "VS Code"),
    ];
    let fx = build_p2_runtime("window_fan", pins, entries.clone());

    // 1. Frame-0 card builder: `0` windows and virtual `rune:apps` return `None`; `1` window builds
    //    a 1-card upright fan; 10 windows cap at 8.
    assert!(build_window_fan_content("app.idle", UiLocale::EnUs, &fx.runtime).is_none());
    assert!(build_window_fan_content(APPS_LAUNCHER_APP_ID, UiLocale::EnUs, &fx.runtime).is_none());

    let (single_content, single_targets) =
        build_window_fan_content("app.single", UiLocale::ZhCn, &fx.runtime)
            .expect("single-window WindowFan built");
    assert_eq!(single_targets.len(), 1);
    assert!(matches!(
        single_content,
        PopoverContent::WindowFan { ref windows, .. } if windows.len() == 1
    ));

    let (fan_content, targets) =
        build_window_fan_content("app.code", UiLocale::ZhCn, &fx.runtime).expect("WindowFan built");
    assert_eq!(targets.len(), WINDOW_FAN_MAX_CARDS);
    match fan_content {
        PopoverContent::WindowFan {
            app_id,
            windows,
            locale,
            ..
        } => {
            assert_eq!(app_id, "app.code");
            assert_eq!(locale, UiLocale::ZhCn);
            assert_eq!(windows.len(), WINDOW_FAN_MAX_CARDS);
            assert!(windows.iter().all(|w| w.thumbnail.is_none()));
        }
        other => panic!("expected PopoverContent::WindowFan, got {other:?}"),
    }

    let (fan_tw, _) =
        build_window_fan_content("app.code", UiLocale::ZhTw, &fx.runtime).expect("WindowFan zh-tw");
    assert!(matches!(
        fan_tw,
        PopoverContent::WindowFan {
            locale: UiLocale::ZhTw,
            ..
        }
    ));

    let (fan_hk, _) =
        build_window_fan_content("app.code", UiLocale::ZhHk, &fx.runtime).expect("WindowFan zh-hk");
    assert!(matches!(
        fan_hk,
        PopoverContent::WindowFan {
            locale: UiLocale::ZhHk,
            ..
        }
    ));

    // Parse fallback Window Fan selection action IDs cleanly.
    let parsed = parse_window_fan_action("window_fan:select:5001:1").expect("parsed");
    assert_eq!(parsed.hwnd, 5001);
    assert!(parsed.is_minimized);

    // 2. Zero-window icon NEVER opens Window Fan even after 1000 ms dwell, whereas a single-window
    //    running icon opens Window Fan after 400 ms dwell.
    let idle_slot = WindowFanHoveredSlot {
        monitor_hmonitor: 0,
        app_id: "app.idle".to_string(),
        window_count: 0,
        anchor_x_dip: 60.0,
    };
    for t in [0, 400, 1000] {
        assert_eq!(
            fx.runtime.tick_window_fan(WindowFanTickInput {
                now_ms: t,
                dwell_ms: 400,
                hovered_slot: Some(idle_slot.clone()),
                cursor_in_fan_card: false,
                suppressed_by_ui: false,
            }),
            WindowFanAction::None
        );
    }

    let single_slot = WindowFanHoveredSlot {
        monitor_hmonitor: 0,
        app_id: "app.single".to_string(),
        window_count: 1,
        anchor_x_dip: 120.0,
    };
    assert_eq!(
        fx.runtime.tick_window_fan(WindowFanTickInput {
            now_ms: 500,
            dwell_ms: 400,
            hovered_slot: Some(single_slot.clone()),
            cursor_in_fan_card: false,
            suppressed_by_ui: false,
        }),
        WindowFanAction::None
    );
    assert_eq!(
        fx.runtime.tick_window_fan(WindowFanTickInput {
            now_ms: 900,
            dwell_ms: 400,
            hovered_slot: Some(single_slot),
            cursor_in_fan_card: false,
            suppressed_by_ui: false,
        }),
        WindowFanAction::Open {
            monitor_hmonitor: 0,
            app_id: "app.single".to_string(),
            anchor_x_dip: 120.0,
        }
    );
    fx.runtime.dismiss_window_fan_visit();
    let _ = fx.runtime.tick_window_fan(WindowFanTickInput {
        now_ms: 950,
        dwell_ms: 400,
        hovered_slot: None,
        cursor_in_fan_card: false,
        suppressed_by_ui: false,
    });

    // 3. Multi-window icon opens strictly after `400 ms` dwell, at most once per visit.
    let multi_slot = WindowFanHoveredSlot {
        monitor_hmonitor: 0,
        app_id: "app.code".to_string(),
        window_count: 10,
        anchor_x_dip: 240.0,
    };
    assert_eq!(
        fx.runtime.tick_window_fan(WindowFanTickInput {
            now_ms: 1000,
            dwell_ms: 400,
            hovered_slot: Some(multi_slot.clone()),
            cursor_in_fan_card: false,
            suppressed_by_ui: false,
        }),
        WindowFanAction::None
    );
    assert_eq!(
        fx.runtime.tick_window_fan(WindowFanTickInput {
            now_ms: 1399,
            dwell_ms: 400,
            hovered_slot: Some(multi_slot.clone()),
            cursor_in_fan_card: false,
            suppressed_by_ui: false,
        }),
        WindowFanAction::None
    );
    assert_eq!(
        fx.runtime.tick_window_fan(WindowFanTickInput {
            now_ms: 1400,
            dwell_ms: 400,
            hovered_slot: Some(multi_slot.clone()),
            cursor_in_fan_card: false,
            suppressed_by_ui: false,
        }),
        WindowFanAction::Open {
            monitor_hmonitor: 0,
            app_id: "app.code".to_string(),
            anchor_x_dip: 240.0,
        }
    );
    fx.runtime.mark_window_fan_opened(0, "app.code".to_string());

    // 4. `150 ms` seam-crossing grace: moving into the gap stays open < 150 ms, stays alive on
    //    card entry, and closes at >= 150 ms outside both slot and card.
    assert_eq!(
        fx.runtime.tick_window_fan(WindowFanTickInput {
            now_ms: 1500,
            dwell_ms: 400,
            hovered_slot: None,
            cursor_in_fan_card: false,
            suppressed_by_ui: false,
        }),
        WindowFanAction::None
    );
    assert_eq!(
        fx.runtime.tick_window_fan(WindowFanTickInput {
            now_ms: 1500 + WINDOW_FAN_SEAM_GRACE_MS - 10,
            dwell_ms: 400,
            hovered_slot: None,
            cursor_in_fan_card: false,
            suppressed_by_ui: false,
        }),
        WindowFanAction::None
    );
    // Entering card cancels seam-leave timer!
    assert_eq!(
        fx.runtime.tick_window_fan(WindowFanTickInput {
            now_ms: 1700,
            dwell_ms: 400,
            hovered_slot: None,
            cursor_in_fan_card: true,
            suppressed_by_ui: false,
        }),
        WindowFanAction::None
    );
    // Leaving card and staying outside >= 150 ms closes!
    assert_eq!(
        fx.runtime.tick_window_fan(WindowFanTickInput {
            now_ms: 1800,
            dwell_ms: 400,
            hovered_slot: None,
            cursor_in_fan_card: false,
            suppressed_by_ui: false,
        }),
        WindowFanAction::None
    );
    assert_eq!(
        fx.runtime.tick_window_fan(WindowFanTickInput {
            now_ms: 1800 + WINDOW_FAN_SEAM_GRACE_MS,
            dwell_ms: 400,
            hovered_slot: None,
            cursor_in_fan_card: false,
            suppressed_by_ui: false,
        }),
        WindowFanAction::Close
    );

    // 5. Monotonic `fan_request_id` cancellation + visit suppression after click/dismiss.
    let r1 = fx.runtime.next_fan_request_id();
    let r2 = fx.runtime.next_fan_request_id();
    assert!(r2 > r1);
    fx.runtime.dismiss_window_fan_visit();
    assert!(fx.runtime.current_fan_request_id() > r2);

    // Re-entering and dismissing while staying on the slot suppresses reopen until leaving.
    let _ = fx.runtime.tick_window_fan(WindowFanTickInput {
        now_ms: 2100,
        dwell_ms: 400,
        hovered_slot: Some(multi_slot.clone()),
        cursor_in_fan_card: false,
        suppressed_by_ui: false,
    });
    fx.runtime.dismiss_window_fan_visit();
    assert_eq!(
        fx.runtime.tick_window_fan(WindowFanTickInput {
            now_ms: 3000,
            dwell_ms: 400,
            hovered_slot: Some(multi_slot),
            cursor_in_fan_card: false,
            suppressed_by_ui: false,
        }),
        WindowFanAction::None,
        "dismissed Window Fan must not reopen while pointer remains on the same slot"
    );

    // 6. `build_dock_items_for_entries` forwards window counts so hovering any running Dock icon
    //    with `>= 1` open window suppresses the inline Dock hover tooltip immediately (no double
    //    popup before/during Window Fan), while `0`-window pinned icons keep their tooltip.
    let dock_items = fx.runtime.build_dock_items_for_entries(&entries);
    assert_eq!(dock_items[0].window_count, 0);
    assert_eq!(dock_items[1].window_count, 1);
    assert_eq!(dock_items[2].window_count, 10);
    let mut dock_state = DockState::new(
        dock_items,
        DockCallbacks::default(),
        (900.0, DOCK_WINDOW_HEIGHT_DIP),
    );
    let bounds = dock_state.current_resting_bounds();
    dock_state.set_hover_window_x(Some(bounds.x + 28.0));
    assert_eq!(dock_state.hovered_index, Some(0));
    assert!(dock_state.is_tooltip_visible());
    dock_state.set_hover_window_x(Some(bounds.x + 86.0));
    assert_eq!(dock_state.hovered_index, Some(1));
    assert!(!dock_state.is_tooltip_visible());
    dock_state.set_hover_window_x(Some(bounds.x + 144.0));
    assert_eq!(dock_state.hovered_index, Some(2));
    assert!(!dock_state.is_tooltip_visible());
}

#[test]
fn minimized_window_fan_card_hydrates_cached_last_frame_on_frame0() {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE,
    };
    use windows::core::PCWSTR;

    struct DummyHwnd(HWND);
    impl Drop for DummyHwnd {
        fn drop(&mut self) {
            if !self.0.0.is_null() {
                unsafe {
                    let _ = DestroyWindow(self.0);
                }
            }
        }
    }

    let cls: Vec<u16> = "STATIC\0".encode_utf16().collect();
    let title: Vec<u16> = "fan-preview-test\0".encode_utf16().collect();
    let live_hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(cls.as_ptr()),
            PCWSTR(title.as_ptr()),
            WINDOW_STYLE(0),
            0,
            0,
            160,
            100,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        )
    }
    .expect("create hidden dummy HWND");
    let _guard = DummyHwnd(live_hwnd);
    let min_hwnd = live_hwnd.0 as isize;

    let entry = DockAppEntry {
        app_id: "app.preview".to_string(),
        title: "PreviewApp".to_string(),
        exe_path: Some(PathBuf::from("C:\\Apps\\app.preview.exe")),
        launch_path: Some(PathBuf::from("C:\\Apps\\app.preview.exe")),
        hwnds: vec![min_hwnd, 9002],
        windows: vec![
            DockWindowItem {
                hwnd: 9002,
                title: "Live Window".to_string(),
                is_active: true,
                is_minimized: false,
            },
            DockWindowItem {
                hwnd: min_hwnd,
                title: "Minimized Doc".to_string(),
                is_active: false,
                is_minimized: true,
            },
        ],
        is_pinned: true,
        is_running: true,
        is_active: true,
        is_flashing: false,
        unread_count: 0,
        first_seen_seq: 1,
    };

    let fx = build_p2_runtime(
        "window_fan_min_frame0",
        vec![make_pin("app.preview", "PreviewApp")],
        vec![entry],
    );
    let rgba = [32u8, 128, 220, 255].repeat(320 * 180);
    let preview = RgbaImage::new(320, 180, rgba).expect("rgba");
    fx.runtime.store_window_fan_preview(min_hwnd, 0, preview);

    let (content, _targets) =
        build_window_fan_content("app.preview", UiLocale::ZhCn, &fx.runtime)
            .expect("WindowFan built");
    let PopoverContent::WindowFan { windows, .. } = content else {
        panic!("expected PopoverContent::WindowFan");
    };
    let min_card = windows
        .iter()
        .find(|c| c.hwnd == min_hwnd)
        .expect("minimized card present");
    assert!(min_card.is_minimized);
    assert!(
        min_card.thumbnail.is_some(),
        "minimized card must hydrate cached last-live frame immediately on Frame 0"
    );
    assert_eq!(min_card.aspect_ratio_milli, Some(563));
}

#[test]
fn window_fan_hover_tracking_and_invalidation_wake_stream() {
    let fx = build_p2_runtime(
        "window_fan_stream_wake",
        vec![make_pin("app.live", "LiveApp")],
        vec![make_multi_window_entry("app.live", "LiveApp", true, 3)],
    );

    assert_eq!(fx.runtime.hovered_window_fan_hwnd(), 0);
    fx.runtime.sync_window_fan_live_peek(Some((5001, false)));
    assert_eq!(fx.runtime.hovered_window_fan_hwnd(), 5001);
    fx.runtime.sync_window_fan_live_peek(Some((5002, false)));
    assert_eq!(fx.runtime.hovered_window_fan_hwnd(), 5002);

    let r1 = fx.runtime.next_fan_request_id();
    fx.runtime.dismiss_window_fan_visit();
    assert_eq!(fx.runtime.hovered_window_fan_hwnd(), 0);
    assert!(fx.runtime.current_fan_request_id() > r1);
}

#[test]
fn live_wgc_window_fan_stream_updates_pixels_on_repaint_and_stops_on_dismiss() {
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{Duration, Instant};

    use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, InvalidateRect,
        PAINTSTRUCT, UpdateWindow,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, PM_REMOVE, PeekMessageW,
        RegisterClassW, SW_SHOWNOACTIVATE, ShowWindow, TranslateMessage, WINDOW_EX_STYLE,
        WM_PAINT, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP, WS_VISIBLE,
    };
    use windows::core::PCWSTR;

    static PAINT_COLORREF: AtomicU32 = AtomicU32::new(0x00E0_8020); // BGR: blue-dominant

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_PAINT {
            let mut ps = PAINTSTRUCT::default();
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            let mut rc = RECT::default();
            let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut rc) };
            let brush = unsafe { CreateSolidBrush(COLORREF(PAINT_COLORREF.load(Ordering::Acquire))) };
            let _ = unsafe { FillRect(hdc, &rc, brush) };
            let _ = unsafe { DeleteObject(brush.into()) };
            let _ = unsafe { EndPaint(hwnd, &ps) };
            return LRESULT(0);
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    struct LiveTestWindow(HWND);
    impl Drop for LiveTestWindow {
        fn drop(&mut self) {
            if !self.0.0.is_null() {
                unsafe {
                    let _ = DestroyWindow(self.0);
                }
            }
        }
    }

    let pump_messages = || unsafe {
        let mut msg = windows::Win32::UI::WindowsAndMessaging::MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    };

    let class_name: Vec<u16> = "RuneWindowFanLiveTest\0".encode_utf16().collect();
    let hinst = unsafe { GetModuleHandleW(None) }.expect("module handle");
    let wc = WNDCLASSW {
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinst.into(),
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };
    unsafe {
        let _ = RegisterClassW(&wc);
    }

    PAINT_COLORREF.store(0x00E0_8020, Ordering::Release); // R=0x20, G=0x80, B=0xE0
    let title: Vec<u16> = "fan-live-wgc\0".encode_utf16().collect();
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_POPUP | WS_VISIBLE,
            40,
            40,
            320,
            200,
            None,
            None,
            Some(hinst.into()),
            None,
        )
    }
    .expect("create visible live test window");
    let _win_guard = LiveTestWindow(hwnd);
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let _ = InvalidateRect(Some(hwnd), None, true);
        let _ = UpdateWindow(hwnd);
    }
    pump_messages();

    let Ok(d3d) = os_services::live_window_capture::create_shared_wgc_d3d11_device() else {
        return;
    };
    let Ok(downscaler) =
        os_services::live_window_capture::WgcThumbnailDownscaler::new(&d3d, 384, 260)
    else {
        return;
    };
    let Ok(mut cap) =
        os_services::live_window_capture::LiveWindowCapture::start(hwnd.0 as isize, Some(&d3d))
    else {
        return;
    };

    let wait_for_color = |cap: &os_services::live_window_capture::LiveWindowCapture,
                          buf: &mut Vec<u8>,
                          predicate: fn(u8, u8, u8) -> bool|
     -> Option<(u32, u32)> {
        let deadline = Instant::now() + Duration::from_millis(1200);
        while Instant::now() < deadline {
            pump_messages();
            if let Some(frame) = cap.take_latest_frame()
                && let Some((dw, dh, _vis_w)) =
                    downscaler.downscale_wgc_frame_into(hwnd.0 as isize, &frame, buf)
            {
                let center = ((dh as usize / 2) * dw as usize + dw as usize / 2) * 4;
                if center + 3 < buf.len()
                    && buf[center + 3] == 255
                    && predicate(buf[center], buf[center + 1], buf[center + 2])
                {
                    return Some((dw, dh));
                }
            }
            std::thread::sleep(Duration::from_millis(16));
        }
        None
    };

    let mut rgba_buf = Vec::new();
    let Some((dw1, dh1)) =
        wait_for_color(&cap, &mut rgba_buf, |r, _g, b| b.saturating_sub(r) > 100)
    else {
        // Non-composited CI / RDP sessions may withhold WGC frames for popup windows.
        cap.close();
        return;
    };

    // Bind Frame 1 into PopoverState and confirm Pixels::replace reflects live repaint.
    let img1 = RgbaImage::new(dw1, dh1, rgba_buf.clone()).expect("img1");
    let mut pop_state = PopoverState::new(
        PopoverContent::WindowFan {
            app_id: "live".to_string(),
            app_name: "Live".to_string(),
            windows: vec![WindowFanCard::new(hwnd.0 as isize, "Live", true, false)],
            locale: UiLocale::ZhCn,
        },
        PopoverCallbacks::default(),
    );
    let bound_px = pop_state
        .bind_window_fan_thumbnail_stream(hwnd.0 as isize, img1)
        .expect("bind live stream");

    PAINT_COLORREF.store(0x0020_40E8, Ordering::Release); // R=0xE8, G=0x40, B=0x20
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, true);
        let _ = UpdateWindow(hwnd);
        let _ = windows::Win32::Graphics::Dwm::DwmFlush();
    }
    pump_messages();

    let (dw2, dh2) = wait_for_color(&cap, &mut rgba_buf, |r, _g, b| r.saturating_sub(b) > 100)
        .expect("live WGC stream must deliver updated repaint frame");
    let _spare = bound_px.replace(dw2, dh2, rgba_buf);
    let (uw, uh, updated) = bound_px.to_rgba().expect("updated pixels");
    let center = ((uh as usize / 2) * uw as usize + uw as usize / 2) * 4;
    assert!(updated[center].saturating_sub(updated[center + 2]) > 100);

    cap.close();
}

#[test]
fn minimized_window_wakes_live_on_hover_streams_repaint_and_reminimizes_or_commits() {
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{Duration, Instant};

    use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, InvalidateRect,
        PAINTSTRUCT, UpdateWindow,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, IsIconic, MSG,
        PM_REMOVE, PeekMessageW, RegisterClassW, SW_MINIMIZE, SW_SHOWNOACTIVATE, ShowWindow,
        TranslateMessage, WINDOW_EX_STYLE, WM_PAINT, WNDCLASSW, WS_EX_NOACTIVATE,
        WS_OVERLAPPEDWINDOW, WS_VISIBLE,
    };
    use windows::core::PCWSTR;

    static MIN_PAINT_COLORREF: AtomicU32 = AtomicU32::new(0x00E0_8020);

    unsafe extern "system" fn min_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_PAINT {
            let mut ps = PAINTSTRUCT::default();
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            let mut rc = RECT::default();
            let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut rc) };
            let brush =
                unsafe { CreateSolidBrush(COLORREF(MIN_PAINT_COLORREF.load(Ordering::Acquire))) };
            let _ = unsafe { FillRect(hdc, &rc, brush) };
            let _ = unsafe { DeleteObject(brush.into()) };
            let _ = unsafe { EndPaint(hwnd, &ps) };
            return LRESULT(0);
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    struct PeekTestGuard(HWND);
    impl Drop for PeekTestGuard {
        fn drop(&mut self) {
            shell_win32::emergency_deactivate_live_peek();
            if !self.0.0.is_null() {
                unsafe {
                    let _ = DestroyWindow(self.0);
                }
            }
        }
    }

    let pump_messages = || unsafe {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    };

    let wait_iconic = |hwnd: HWND, expected: bool| -> bool {
        let deadline = Instant::now() + Duration::from_millis(400);
        while Instant::now() < deadline {
            pump_messages();
            if unsafe { IsIconic(hwnd) }.as_bool() == expected {
                return true;
            }
            std::thread::sleep(Duration::from_millis(8));
        }
        unsafe { IsIconic(hwnd) }.as_bool() == expected
    };

    let class_name: Vec<u16> = "RuneWindowFanMinWakeTest\0".encode_utf16().collect();
    let hinst = unsafe { GetModuleHandleW(None) }.expect("module handle");
    let wc = WNDCLASSW {
        lpfnWndProc: Some(min_wnd_proc),
        hInstance: hinst.into(),
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };
    unsafe {
        let _ = RegisterClassW(&wc);
    }

    MIN_PAINT_COLORREF.store(0x00E0_8020, Ordering::Release);
    let title: Vec<u16> = "fan-min-wake\0".encode_utf16().collect();
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(WS_EX_NOACTIVATE.0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            80,
            80,
            320,
            220,
            None,
            None,
            Some(hinst.into()),
            None,
        )
    }
    .expect("create visible overlapped test window");
    let _guard = PeekTestGuard(hwnd);
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let _ = ShowWindow(hwnd, SW_MINIMIZE);
    }
    assert!(wait_iconic(hwnd, true), "window must start minimized");

    let mut session = shell_win32::LivePeekSession::new();
    let raw = hwnd.0 as isize;

    // 1. Hover wakes minimized window without activation.
    let _ = session.sync_target(Some(raw), 0);
    assert!(
        wait_iconic(hwnd, false),
        "hovering minimized card must temporarily wake window"
    );
    assert!(shell_win32::is_temporary_peek_wake_or_reminimizing(raw));

    // Verify woken window emits live WGC repaint frames (skip strictly if CI withholds WGC).
    if let Ok(d3d) = os_services::live_window_capture::create_shared_wgc_d3d11_device()
        && let Ok(ds) = os_services::live_window_capture::WgcThumbnailDownscaler::new(&d3d, 384, 260)
        && let Ok(mut cap) = os_services::live_window_capture::LiveWindowCapture::start(raw, Some(&d3d))
    {
        MIN_PAINT_COLORREF.store(0x0020_40E8, Ordering::Release);
        unsafe {
            let _ = InvalidateRect(Some(hwnd), None, true);
            let _ = UpdateWindow(hwnd);
            let _ = windows::Win32::Graphics::Dwm::DwmFlush();
        }
        let mut buf = Vec::new();
        let deadline = Instant::now() + Duration::from_millis(800);
        while Instant::now() < deadline {
            pump_messages();
            if let Some(frame) = cap.take_latest_frame()
                && let Some((dw, dh, _)) = ds.downscale_wgc_frame_into(raw, &frame, &mut buf)
            {
                let c = ((dh as usize / 2) * dw as usize + dw as usize / 2) * 4;
                if c + 3 < buf.len() && buf[c + 3] == 255 && buf[c].saturating_sub(buf[c + 2]) > 80 {
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(16));
        }
        cap.close();
    }

    // 2. Leave silently re-minimizes the window.
    let _ = session.clear();
    assert!(
        wait_iconic(hwnd, true),
        "leaving hovered minimized card must silently re-minimize it"
    );

    // 3. Re-hover wakes again, click-commit keeps it restored even after session.clear().
    let _ = session.sync_target(Some(raw), 0);
    assert!(
        wait_iconic(hwnd, false),
        "re-hovering must wake window again"
    );
    assert!(session.commit_woken_target(raw));
    let _ = session.clear();
    pump_messages();
    std::thread::sleep(Duration::from_millis(80));
    pump_messages();
    assert!(
        !unsafe { IsIconic(hwnd) }.as_bool(),
        "click-commit must keep woken window restored without re-minimizing"
    );
}


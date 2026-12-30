use super::*;

#[test]
fn snapshot_cache_enforces_lru_and_wic_disk_roundtrip() {
    let dir = std::env::temp_dir().join(format!(
        "rune_genie_cache_test_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);

    let mut cache = GenieSnapshotCache::new(2, 1024, Some(dir.clone()));
    let mk_snap = |b: u8| WindowBgraSnapshot {
        bgra: [b, 128, 200, 255].repeat(16),
        width: 4,
        height: 4,
        x_px: 100,
        y_px: 120,
        w_px: 800,
        h_px: 600,
        pid: 4242,
        is_maximized: false,
        seq: 0,
        normal_rect_px: None,
    };

    // Pre-capture stays in RAM without flushing PNG until promoted.
    cache.insert_pre_capture(202, mk_snap(55));
    assert!(cache.promote_to_minimized(202).is_some());
    cache.remove(202);

    cache.insert(101, mk_snap(10));
    cache.insert(102, mk_snap(20));
    cache.insert(103, mk_snap(30));

    // In-memory LRU cap = 2 keeps newest two in RAM while older entry spills cleanly to WIC PNG disk.
    assert_eq!(cache.len(), 2);
    assert!(cache.lookup(103).is_some());
    let reloaded = cache.lookup(101).expect("disk WIC fallback reloads evicted hwnd");
    assert_eq!(reloaded.width, 4);
    assert_eq!(reloaded.height, 4);
    assert_eq!(reloaded.bgra[3], 255);
    assert_eq!(reloaded.bgra[0], 10);

    assert_eq!(query_window_restore_rect(0), None);

    cache.remove(101);
    cache.remove(102);
    cache.remove(103);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bgra_rgba_conversions_preserve_channels_and_set_opaque_alpha() {
    let bgra = [10u8, 20, 30, 0, 5, 6, 7, 128];
    let rgba = bgra_to_rgba_bytes(&bgra);
    assert_eq!(rgba, [30u8, 20, 10, 0, 7, 6, 5, 128]);
    let back = rgba_to_bgra_opaque(&rgba);
    assert_eq!(back, [10u8, 20, 30, 255, 5, 6, 7, 255]);
}

#[test]
fn print_window_crop_strips_dwm_invisible_frame_borders() {
    let raw = RECT {
        left: 535,
        top: 140,
        right: 1757,
        bottom: 951,
    };
    let vis = RECT {
        left: 546,
        top: 140,
        right: 1746,
        bottom: 940,
    };
    let (cx, cy, vw, vh) = compute_print_window_crop(raw, vis).expect("valid crop");
    assert_eq!((cx, cy), (11, 0));
    assert_eq!((vw, vh), (1200, 800));
}

#[test]
fn downscale_bgra_to_rgba_thumbnail_preserves_aspect_swizzles_and_reads_cache_preview() {
    // 1920x1080 wide snapshot -> fits <= 220x140 at 220x124 with BGRA(40, 120, 200) -> RGBA(200, 120, 40, 255).
    let wide_snap = WindowBgraSnapshot {
        bgra: [40u8, 120, 200, 0].repeat(1920 * 1080),
        width: 1920,
        height: 1080,
        x_px: 0,
        y_px: 0,
        w_px: 1920,
        h_px: 1080,
        pid: 0,
        is_maximized: false,
        seq: 1,
        normal_rect_px: None,
    };
    let (tw, th, rgba) =
        downscale_bgra_to_rgba_thumbnail(&wide_snap, 220, 140).expect("wide thumbnail");
    assert_eq!((tw, th), (220, 124));
    assert_eq!(rgba.len(), (tw * th * 4) as usize);
    assert_eq!(&rgba[0..4], &[200, 120, 40, 255]);

    // Tall 600x1200 snapshot -> fits <= 220x140 at 70x140.
    let tall_snap = WindowBgraSnapshot {
        bgra: [10u8, 20, 30, 255].repeat(600 * 1200),
        width: 600,
        height: 1200,
        x_px: 0,
        y_px: 0,
        w_px: 600,
        h_px: 1200,
        pid: 0,
        is_maximized: false,
        seq: 2,
        normal_rect_px: None,
    };
    let (tw2, th2, _) =
        downscale_bgra_to_rgba_thumbnail(&tall_snap, 220, 140).expect("tall thumbnail");
    assert_eq!((tw2, th2), (70, 140));

    // Small 100x80 snapshot -> kept at exact 100x80 without upscaling, and read-only `load_preview` works.
    let small_snap = WindowBgraSnapshot {
        bgra: [15u8, 90, 220, 0].repeat(100 * 80),
        width: 100,
        height: 80,
        x_px: 10,
        y_px: 20,
        w_px: 100,
        h_px: 80,
        pid: 999999,
        is_maximized: false,
        seq: 3,
        normal_rect_px: None,
    };
    let mut cache = GenieSnapshotCache::new(4, 4 * 1024 * 1024, None);
    cache.insert_pre_capture(555, small_snap);
    let peeked = cache.load_preview(555).expect("read-only preview hit");
    let (sw, sh, srgba) =
        downscale_bgra_to_rgba_thumbnail(&peeked, 220, 140).expect("small thumbnail");
    assert_eq!((sw, sh), (100, 80));
    assert_eq!(&srgba[0..4], &[220, 90, 15, 255]);
}

#[test]
fn print_window_buffer_content_detection_rejects_zero_and_black_dx12_frames() {
    let raw_w = 100usize;
    let raw_h = 80usize;

    // 1. UIPI-blocked elevated window: untouched all-zero DIB buffer -> rejected.
    let zeros = vec![0u8; raw_w * raw_h * 4];
    assert!(!print_window_buffer_has_visible_content(
        &zeros, raw_w, 10, 10, 80, 60
    ));

    // 2. DX12 / GPUI DirectComposition black PrintWindow frame (opaque alpha=255, RGB=0) -> rejected.
    let opaque_black = [0u8, 0, 0, 255].repeat(raw_w * raw_h);
    assert!(!print_window_buffer_has_visible_content(
        &opaque_black,
        raw_w,
        10,
        10,
        80,
        60
    ));

    // 3. Near-black RGB (<16) or bright pixels strictly outside the crop rect -> rejected.
    let mut outside_only = [8u8, 10, 12, 255].repeat(raw_w * raw_h);
    for y in 0..10 {
        for x in 0..raw_w {
            let idx = (y * raw_w + x) * 4;
            outside_only[idx..idx + 4].copy_from_slice(&[240, 240, 240, 255]);
        }
    }
    assert!(!print_window_buffer_has_visible_content(
        &outside_only,
        raw_w,
        10,
        10,
        80,
        60
    ));

    // 4. Real UI content (> 1% lit pixels inside crop rect) -> accepted.
    let mut real_ui = opaque_black;
    for y in 20..35 {
        for x in 20..60 {
            let idx = (y * raw_w + x) * 4;
            real_ui[idx..idx + 4].copy_from_slice(&[64, 128, 220, 255]);
        }
    }
    assert!(print_window_buffer_has_visible_content(
        &real_ui, raw_w, 10, 10, 80, 60
    ));
}

#[test]
fn capture_screen_rect_bgra_grabs_opaque_desktop_pixels_and_respects_dimensions() {
    let _gui_serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let screen_dc = OwnedScreenDc::acquire().expect("acquire screen DC");

    // Paint a deterministic 128x96 BGRA source DIB (alpha=0) into a compatible memory DC so
    // both 1:1 BitBlt and HALFTONE StretchBlt work deterministically even in non-interactive
    // / headless CI window stations where `BitBlt` from `GetDC(None)` returns ERROR_INVALID_HANDLE.
    let src_dc = OwnedCompatDc::create_compatible(Some(screen_dc.0)).expect("src compat dc");
    let src_bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: 128,
            biHeight: -96,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut src_bits = std::ptr::null_mut();
    let src_bmp = OwnedHBitmap(
        unsafe {
            CreateDIBSection(
                Some(screen_dc.0),
                &src_bmi,
                DIB_RGB_COLORS,
                &mut src_bits,
                None,
                0,
            )
        }
        .expect("create source DIB"),
    );
    assert!(!src_bits.is_null());
    unsafe {
        let slice = std::slice::from_raw_parts_mut(src_bits as *mut u8, 128 * 96 * 4);
        for px in slice.as_chunks_mut::<4>().0 {
            px.copy_from_slice(&[40, 120, 200, 0]);
        }
        let _selected = SelectedGdiObject::select(&src_dc, src_bmp.0.into());
        let rect = RECT {
            left: 0,
            top: 0,
            right: 128,
            bottom: 96,
        };
        let exact = capture_dc_rect_bgra(src_dc.0, rect, 128, 96).expect("1:1 BitBlt capture");
        assert_eq!(exact.len(), 128 * 96 * 4);
        assert!(exact.as_chunks::<4>().0.iter().all(|px| *px == [40, 120, 200, 255]));

        let scaled = capture_dc_rect_bgra(src_dc.0, rect, 64, 48)
            .expect("HALFTONE StretchBlt capture");
        assert_eq!(scaled.len(), 64 * 48 * 4);
        assert!(scaled.as_chunks::<4>().0.iter().all(|px| px[3] == 255));
        assert_eq!(&scaled[0..4], &[40, 120, 200, 255]);
    }

    // Live screen-DC path must never panic or leak GDI handles; if the current desktop permits
    // screen BitBlt, verify dimensions and stamped opaque alpha.
    if let Some(live) = capture_screen_rect_bgra(
        &screen_dc,
        RECT {
            left: 0,
            top: 0,
            right: 64,
            bottom: 48,
        },
        64,
        48,
    ) {
        assert_eq!(live.len(), 64 * 48 * 4);
        assert!(live.as_chunks::<4>().0.iter().all(|px| px[3] == 255));
    }
}

#[test]
fn genie_hook_worker_bypasses_all_captures_and_triggers_when_animations_disabled() {
    struct MockHookOps {
        hit_test_calls: usize,
        capture_calls: usize,
        up_check_calls: usize,
        eligible_root_calls: usize,
    }

    impl GenieHookWorkerOps for MockHookOps {
        fn hit_test_min_button_root(&mut self, _x: i32, _y: i32) -> Option<isize> {
            self.hit_test_calls += 1;
            Some(0x1234)
        }

        fn capture_bgra(&mut self, _hwnd: isize) -> Option<WindowBgraSnapshot> {
            self.capture_calls += 1;
            Some(WindowBgraSnapshot {
                bgra: vec![255; 16],
                width: 2,
                height: 2,
                x_px: 0,
                y_px: 0,
                w_px: 200,
                h_px: 100,
                pid: 42,
                is_maximized: false,
                seq: 1,
                normal_rect_px: None,
            })
        }

        fn is_min_button_or_iconic(&mut self, _hwnd: isize, _x: i32, _y: i32) -> bool {
            self.up_check_calls += 1;
            true
        }

        fn is_eligible_root(&mut self, _hwnd: isize) -> bool {
            self.eligible_root_calls += 1;
            true
        }
    }

    let disabled = Arc::new(AtomicBool::new(true));
    let mut core = GenieHookWorkerCore::new(Arc::clone(&disabled));
    let mut ops = MockHookOps {
        hit_test_calls: 0,
        capture_calls: 0,
        up_check_calls: 0,
        eligible_root_calls: 0,
    };
    let triggers = Arc::new(std::sync::Mutex::new(Vec::<isize>::new()));
    let triggers_cb = Arc::clone(&triggers);
    let on_min = move |t: GenieMinimizeTrigger| {
        triggers_cb.lock().unwrap().push(t.hwnd);
    };

    let t0 = Instant::now();
    // 1. While animations_disabled == true: Down, Up, and WinEventMinimizeStart perform ZERO
    //    hit-tests, ZERO PrintWindow/BitBlt captures, and ZERO overlay triggers.
    assert!(core.handle_event(HookMouseEvent::Down(100, 12), t0, &mut ops, &on_min));
    assert!(core.handle_event(HookMouseEvent::Up(100, 12), t0, &mut ops, &on_min));
    assert!(core.handle_event(
        HookMouseEvent::WinEventMinimizeStart(0x5678),
        t0,
        &mut ops,
        &on_min
    ));
    assert_eq!(ops.hit_test_calls, 0);
    assert_eq!(ops.capture_calls, 0);
    assert_eq!(ops.up_check_calls, 0);
    assert_eq!(ops.eligible_root_calls, 0);
    assert!(triggers.lock().unwrap().is_empty());

    // 2. If animations become disabled mid-click (after Down, before Up), Up clears armed state
    //    and emits zero trigger.
    disabled.store(false, Ordering::Release);
    assert!(core.handle_event(HookMouseEvent::Down(100, 12), t0, &mut ops, &on_min));
    assert_eq!(ops.capture_calls, 1);
    disabled.store(true, Ordering::Release);
    assert!(core.handle_event(HookMouseEvent::Up(100, 12), t0, &mut ops, &on_min));
    assert_eq!(ops.up_check_calls, 0);
    assert!(triggers.lock().unwrap().is_empty());

    // 3. Re-enabling animations restores normal capture & trigger behavior.
    disabled.store(false, Ordering::Release);
    assert!(core.handle_event(HookMouseEvent::Down(100, 12), t0, &mut ops, &on_min));
    assert!(core.handle_event(HookMouseEvent::Up(100, 12), t0, &mut ops, &on_min));
    assert_eq!(ops.capture_calls, 2);
    assert_eq!(ops.up_check_calls, 1);
    assert_eq!(*triggers.lock().unwrap(), vec![0x1234]);
}

#[test]
fn middle_titlebar_click_rejects_min_button_hotzone_before_nchittest_ipc() {
    // 1280x800 window at 1.0x DPI: caption band is top 56px; corners are left 120px & right 220px.
    assert!(!is_point_in_min_button_hotzone_for_dpi(
        640, 20, 0, 0, 1280, 800, 1.0
    ));
    assert!(!is_point_in_min_button_hotzone_for_dpi(
        1059, 20, 0, 0, 1280, 800, 1.0
    ));
    assert!(!is_point_in_min_button_hotzone_for_dpi(
        120, 20, 0, 0, 1280, 800, 1.0
    ));
    // Below 56px height band on right corner -> rejected too.
    assert!(!is_point_in_min_button_hotzone_for_dpi(
        1240, 60, 0, 0, 1280, 800, 1.0
    ));
    // Inside right-edge minimize button corner or left-edge corner -> allowed to query WM_NCHITTEST.
    assert!(is_point_in_min_button_hotzone_for_dpi(
        1180, 24, 0, 0, 1280, 800, 1.0
    ));
    assert!(is_point_in_min_button_hotzone_for_dpi(
        40, 20, 0, 0, 1280, 800, 1.0
    ));
    // At 2.0x DPI, bands scale to 112px tall, 440px right, 240px left; middle still rejected.
    assert!(!is_point_in_min_button_hotzone_for_dpi(
        640, 40, 0, 0, 1280, 800, 2.0
    ));
    assert!(is_point_in_min_button_hotzone_for_dpi(
        900, 90, 0, 0, 1280, 800, 2.0
    ));
}

#[test]
fn custom_min_button_hotzone_excludes_left_tabs_middle_and_close_button() {
    // Left-side tabs/menu bar (Chrome / VS Code) -> strictly excluded.
    assert!(!is_point_in_custom_min_button_hotzone_for_dpi(
        40, 20, 0, 0, 1280, 800, 1.0
    ));
    // Titlebar center -> excluded.
    assert!(!is_point_in_custom_min_button_hotzone_for_dpi(
        640, 20, 0, 0, 1280, 800, 1.0
    ));
    // Rightmost close (×) button (< 28px from right edge) -> excluded.
    assert!(!is_point_in_custom_min_button_hotzone_for_dpi(
        1265, 20, 0, 0, 1280, 800, 1.0
    ));
    // Below top 48px caption band -> excluded.
    assert!(!is_point_in_custom_min_button_hotzone_for_dpi(
        1180, 56, 0, 0, 1280, 800, 1.0
    ));
    // QQ / Electron right-side minimize button positions -> included.
    assert!(is_point_in_custom_min_button_hotzone_for_dpi(
        1180, 20, 0, 0, 1280, 800, 1.0
    ));
    assert!(is_point_in_custom_min_button_hotzone_for_dpi(
        1220, 20, 0, 0, 1280, 800, 1.0
    ));
    // At 2.0x DPI, close margin scales to 56px and right band to 360px.
    assert!(!is_point_in_custom_min_button_hotzone_for_dpi(
        1250, 30, 0, 0, 1280, 800, 2.0
    ));
    assert!(is_point_in_custom_min_button_hotzone_for_dpi(
        1040, 72, 0, 0, 1280, 800, 2.0
    ));
}

#[test]
fn custom_titlebar_hotzone_click_delivers_pre_minimize_snapshot_only_on_minimize_winevent() {
    struct CustomTitlebarOps {
        capture_calls: usize,
        pulse_calls: usize,
    }

    impl GenieHookWorkerOps for CustomTitlebarOps {
        fn hit_test_min_button_root(&mut self, _x: i32, _y: i32) -> Option<isize> {
            None
        }

        fn hit_test_click_target(&mut self, _x: i32, _y: i32) -> ClickHotzoneTarget {
            ClickHotzoneTarget::CustomCaptionHotzone(0x9901)
        }

        fn capture_bgra(&mut self, _hwnd: isize) -> Option<WindowBgraSnapshot> {
            self.capture_calls += 1;
            Some(WindowBgraSnapshot {
                bgra: vec![200; 16],
                width: 2,
                height: 2,
                x_px: 100,
                y_px: 80,
                w_px: 960,
                h_px: 640,
                pid: 77,
                is_maximized: false,
                seq: self.capture_calls as u64,
                normal_rect_px: None,
            })
        }

        fn is_min_button_or_iconic(&mut self, _hwnd: isize, _x: i32, _y: i32) -> bool {
            false
        }

        fn is_eligible_root(&mut self, _hwnd: isize) -> bool {
            true
        }

        fn pulse_min_animate_suppression(&mut self) {
            self.pulse_calls += 1;
        }
    }

    let disabled = Arc::new(AtomicBool::new(false));
    let mut core = GenieHookWorkerCore::new(Arc::clone(&disabled));
    let mut ops = CustomTitlebarOps {
        capture_calls: 0,
        pulse_calls: 0,
    };
    let triggers = Arc::new(std::sync::Mutex::new(Vec::<(isize, bool)>::new()));
    let triggers_cb = Arc::clone(&triggers);
    let on_min = move |t: GenieMinimizeTrigger| {
        triggers_cb
            .lock()
            .unwrap()
            .push((t.hwnd, t.snapshot.is_some()));
    };

    let t0 = Instant::now();
    // 1. Clicking a custom-titlebar minimize button (e.g. QQ / Electron HTCLIENT):
    //    Down captures without mutating OS iMinAnimate; near Up pulses timed suppression without
    //    emitting a trigger; EVENT_SYSTEM_MINIMIZESTART delivers the fresh pre-minimize snapshot.
    assert!(core.handle_event(HookMouseEvent::Down(1180, 18), t0, &mut ops, &on_min));
    assert_eq!(ops.capture_calls, 1);
    assert_eq!(ops.pulse_calls, 0);
    assert!(core.handle_event(
        HookMouseEvent::Up(1180, 18),
        t0 + Duration::from_millis(30),
        &mut ops,
        &on_min,
    ));
    assert_eq!(ops.pulse_calls, 1);
    assert!(
        triggers.lock().unwrap().is_empty(),
        "HTCLIENT release must never emit a minimize trigger by itself"
    );
    assert!(core.handle_event(
        HookMouseEvent::WinEventMinimizeStart(0x9901),
        t0 + Duration::from_millis(45),
        &mut ops,
        &on_min,
    ));
    assert_eq!(*triggers.lock().unwrap(), vec![(0x9901, true)]);

    // 2. Dragging away from the hotzone issues 0 SPI_SETANIMATION pulses and discards the snapshot.
    let t1 = t0 + Duration::from_secs(2);
    assert!(core.handle_event(HookMouseEvent::Down(1180, 18), t1, &mut ops, &on_min));
    assert!(core.handle_event(
        HookMouseEvent::Up(900, 200),
        t1 + Duration::from_millis(40),
        &mut ops,
        &on_min,
    ));
    assert_eq!(ops.pulse_calls, 1, "drag-away must never pulse iMinAnimate suppression");
    assert!(core.handle_event(
        HookMouseEvent::WinEventMinimizeStart(0x9901),
        t1 + Duration::from_millis(60),
        &mut ops,
        &on_min,
    ));
    assert_eq!(*triggers.lock().unwrap(), vec![(0x9901, true), (0x9901, false)]);

    // 3. A click whose WinEvent arrives after TTL (>500ms) does not attach the stale snapshot.
    let t2 = t1 + Duration::from_secs(2);
    assert!(core.handle_event(HookMouseEvent::Down(1180, 18), t2, &mut ops, &on_min));
    assert!(core.handle_event(
        HookMouseEvent::Up(1180, 18),
        t2 + Duration::from_millis(20),
        &mut ops,
        &on_min,
    ));
    assert_eq!(ops.pulse_calls, 2);
    assert!(core.handle_event(
        HookMouseEvent::WinEventMinimizeStart(0x9901),
        t2 + Duration::from_millis(650),
        &mut ops,
        &on_min,
    ));
    assert_eq!(
        *triggers.lock().unwrap(),
        vec![(0x9901, true), (0x9901, false), (0x9901, false)]
    );
}

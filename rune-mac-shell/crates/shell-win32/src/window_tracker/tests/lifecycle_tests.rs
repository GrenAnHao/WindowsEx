#[test]
fn window_tracker_starts_scans_and_drops_cleanly() {
    let _serial = LIVE_TRACKER_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    assert!(!is_manageable_foreground_window(0));
    assert!(is_shell_desktop_or_taskbar_class("Progman"));
    assert!(is_shell_desktop_or_taskbar_class("WorkerW"));
    assert!(is_shell_desktop_or_taskbar_class(
        "TopLevelWindowForOverflowXamlIsland"
    ));
    assert!(!is_shell_desktop_or_taskbar_class("Chrome_WidgetWin_1"));

    let tracker = WindowTracker::start().expect("WindowTracker should start");
    let snap = tracker.snapshot();
    assert!(snap.revision >= 1);
    if snap.foreground.hwnd != 0 {
        assert!(!snap.foreground.app_name.is_empty());
    } else {
        assert!(snap.foreground.app_name.is_empty());
    }
    drop(tracker);
}


#[test]
fn window_tracker_start_with_callbacks_invokes_geometry_callback_and_drops_cleanly() {
    use std::sync::atomic::AtomicUsize;

    let _serial = LIVE_TRACKER_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let change_hits = Arc::new(AtomicUsize::new(0));
    let geo_hits = Arc::new(AtomicUsize::new(0));
    let (geo_tx, geo_rx) = mpsc::channel::<usize>();

    let change_hits_cb = Arc::clone(&change_hits);
    let geo_hits_cb = Arc::clone(&geo_hits);
    let tracker = WindowTracker::start_with_callbacks(
        move |_snap| {
            change_hits_cb.fetch_add(1, Ordering::AcqRel);
        },
        move || {
            let n = geo_hits_cb.fetch_add(1, Ordering::AcqRel) + 1;
            let _ = geo_tx.send(n);
        },
    )
    .expect("WindowTracker::start_with_callbacks should start");

    assert!(tracker.hwnd != 0);
    let snap = tracker.snapshot();
    assert!(snap.revision >= 1);

    // 1) Pure EVENT_OBJECT_LOCATIONCHANGE route (WM_TRACKER_GEOMETRY) invokes leading edge.
    let before_loc = geo_hits.load(Ordering::Acquire);
    unsafe {
        let _ = PostMessageW(
            Some(HWND(tracker.hwnd as *mut c_void)),
            WM_TRACKER_GEOMETRY,
            WPARAM(EVENT_OBJECT_LOCATIONCHANGE as usize),
            LPARAM(0),
        );
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut after_loc = geo_hits.load(Ordering::Acquire);
    while after_loc <= before_loc {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out waiting for leading geometry callback on WM_TRACKER_GEOMETRY"
        );
        let _ = geo_rx.recv_timeout(remaining);
        after_loc = geo_hits.load(Ordering::Acquire);
    }

    // 2) Rapid burst within coalesce window produces a trailing-edge callback.
    let before_burst = geo_hits.load(Ordering::Acquire);
    for _ in 0..3 {
        unsafe {
            let _ = PostMessageW(
                Some(HWND(tracker.hwnd as *mut c_void)),
                WM_TRACKER_GEOMETRY,
                WPARAM(EVENT_OBJECT_LOCATIONCHANGE as usize),
                LPARAM(0),
            );
        }
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut after_burst = geo_hits.load(Ordering::Acquire);
    while after_burst <= before_burst {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out waiting for trailing coalesced geometry callback"
        );
        let _ = geo_rx.recv_timeout(remaining);
        after_burst = geo_hits.load(Ordering::Acquire);
    }

    // 3) EVENT_SYSTEM_MOVESIZEEND on WM_TRACKER_WINEVENT ALSO triggers geometry callback
    //    even when the dock snapshot has not changed.
    thread::sleep(Duration::from_millis(GEOMETRY_COALESCE_MS as u64 + 25));
    let before_movesize = geo_hits.load(Ordering::Acquire);
    unsafe {
        let _ = PostMessageW(
            Some(HWND(tracker.hwnd as *mut c_void)),
            WM_TRACKER_WINEVENT,
            WPARAM(EVENT_SYSTEM_MOVESIZEEND as usize),
            LPARAM(0),
        );
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut after_movesize = geo_hits.load(Ordering::Acquire);
    while after_movesize <= before_movesize {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out waiting for geometry callback on EVENT_SYSTEM_MOVESIZEEND"
        );
        let _ = geo_rx.recv_timeout(remaining);
        after_movesize = geo_hits.load(Ordering::Acquire);
    }

    drop(tracker);
    assert_eq!(
        *tracker_hwnd_slot().lock().unwrap_or_else(|e| e.into_inner()),
        0,
        "tracker HWND slot must clear cleanly on drop"
    );
}

#[test]
fn geometry_full_scan_flag_distinguishes_location_change_from_movesizeend() {
    use windows::Win32::UI::WindowsAndMessaging::{CHILDID_SELF, OBJID_WINDOW};

    let _serial = LIVE_TRACKER_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    super::events::reset_hooks_state_for_test();
    super::events::set_synthetic_drag_test_overrides(true, Some(false));

    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let dummy = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("shell-win32-fullscan-flag-test"),
            WS_POPUP | WS_CAPTION,
            -32000,
            -32000,
            120,
            80,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .expect("CreateWindowExW fullscan flag test")
    };
    let raw = dummy.0 as isize;
    assert_ne!(raw, 0);
    struct DestroyOnDrop(HWND);
    impl Drop for DestroyOnDrop {
        fn drop(&mut self) {
            super::events::reset_hooks_state_for_test();
            unsafe {
                let _ = DestroyWindow(self.0);
            }
        }
    }
    let _cleanup = DestroyOnDrop(dummy);

    let _ = take_pending_geometry_requires_full_scan();
    let _ = take_foreground_location_dirty();
    dispatch_win_event_for_test(
        EVENT_SYSTEM_FOREGROUND,
        raw,
        OBJID_WINDOW.0,
        CHILDID_SELF as i32,
    );
    assert!(!take_pending_geometry_requires_full_scan());

    // Pure EVENT_OBJECT_LOCATIONCHANGE marks only the O(1) foreground location flag, NOT full scan.
    dispatch_win_event_for_test(
        EVENT_OBJECT_LOCATIONCHANGE,
        raw,
        OBJID_WINDOW.0,
        CHILDID_SELF as i32,
    );
    assert!(is_foreground_location_dirty());
    assert!(!take_pending_geometry_requires_full_scan());
    let _ = take_foreground_location_dirty();

    // Discrete EVENT_SYSTEM_MOVESIZEEND schedules a full multi-monitor scan once.
    dispatch_win_event_for_test(
        EVENT_SYSTEM_MOVESIZEEND,
        raw,
        OBJID_WINDOW.0,
        CHILDID_SELF as i32,
    );
    assert!(take_pending_geometry_requires_full_scan());
    assert!(!take_pending_geometry_requires_full_scan());
}


#[test]
fn window_tracker_shell_change_callback_fires_and_followups_cleanly() {
    use std::sync::atomic::AtomicUsize;

    let _serial = LIVE_TRACKER_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_cb = Arc::clone(&hits);
    let tracker = WindowTracker::start_with_all_callbacks(
        |_| {},
        || {},
        move || {
            hits_cb.fetch_add(1, Ordering::AcqRel);
        },
    )
    .expect("WindowTracker::start_with_all_callbacks should succeed");
    assert_ne!(tracker.hwnd, 0);

    unsafe {
        PostMessageW(
            Some(HWND(tracker.hwnd as *mut c_void)),
            WM_TRACKER_SHELL_CHANGE,
            WPARAM(0),
            LPARAM(0),
        )
        .expect("post synthetic WM_TRACKER_SHELL_CHANGE");
    }

    // Expect both the initial ~80ms coalesced notification AND the ~300ms follow-up pass.
    let mut count = 0;
    for _ in 0..30 {
        thread::sleep(Duration::from_millis(25));
        count = hits.load(Ordering::Acquire);
        if count >= 2 {
            break;
        }
    }
    assert!(
        count >= 2,
        "expected coalesced + 300ms follow-up Recycle Bin shell change callbacks, got {count}"
    );
    drop(tracker);
    assert_eq!(
        Arc::strong_count(&hits),
        1,
        "TrackerWindowState and its callback Arcs must be freed when WindowTracker drops"
    );
}


#[test]
fn cached_audio_endpoint_retains_sta_when_outer_sta_guard_drops_early() {
    use windows::Win32::System::Com::{
        APTTYPE, APTTYPE_MAINSTA, APTTYPE_STA, APTTYPEQUALIFIER, APTTYPEQUALIFIER_IMPLICIT_MTA,
        CoGetApartmentType,
    };

    let explicit_apt = || -> Option<APTTYPE> {
        let mut apt = APTTYPE::default();
        let mut qual = APTTYPEQUALIFIER::default();
        unsafe { CoGetApartmentType(&mut apt, &mut qual) }.ok()?;
        (qual != APTTYPEQUALIFIER_IMPLICIT_MTA).then_some(apt)
    };

    thread::spawn(move || {
        assert_eq!(explicit_apt(), None);
        let retained_guard;
        {
            let _outer_sta = ComGuard::init_sta();
            retained_guard = ComGuard::init_mta_or_retain();
        }
        let retained = explicit_apt()
            .expect("STA refcount must be retained after scoped outer ComGuard::init_sta drops");
        assert!(retained == APTTYPE_STA || retained == APTTYPE_MAINSTA);

        drop(retained_guard);
        assert_eq!(
            explicit_apt(),
            None,
            "STA refcount must drop to zero once inner retained ComGuard drops"
        );
    })
    .join()
    .expect("scoped STA retention test panicked");
}


#[test]
fn needs_liveness_rescan_detects_closed_window_immediately() {
    let dead_snap = RwLock::new(DockSnapshot {
        apps: vec![DockAppEntry {
            app_id: "ghost.exe".into(),
            title: "Ghost".into(),
            exe_path: None,
            launch_path: None,
            hwnds: vec![0x7FFF_DEAD],
            windows: vec![DockWindowItem {
                hwnd: 0x7FFF_DEAD,
                title: "Closed Window".into(),
                is_active: false,
                is_minimized: false,
            }],
            is_pinned: false,
            is_running: true,
            is_active: false,
            is_flashing: false,
            unread_count: 0,
            first_seen_seq: 1,
        }],
        foreground: ForegroundInfo::default(),
        revision: 1,
    });
    assert!(
        needs_liveness_rescan(&dead_snap),
        "needs_liveness_rescan must flag dead tracked HWND immediately"
    );
}


#[test]
fn tracker_wnd_proc_survives_reentrant_destroy_and_callback_panic_without_uaf() {
    use std::sync::atomic::{AtomicIsize, AtomicUsize};

    struct DropCanary(Arc<AtomicUsize>);
    impl Drop for DropCanary {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::AcqRel);
        }
    }

    let _serial = LIVE_TRACKER_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    let class_name = w!("RuneMacShellWindowTracker");
    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(tracker_wnd_proc),
        hInstance: hinst.into(),
        lpszClassName: class_name,
        ..Default::default()
    };
    unsafe {
        let _ = RegisterClassExW(&wc);
    }

    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name,
            w!("TrackerReentrantDestroyTest"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .expect("CreateWindowExW(TrackerReentrantDestroyTest)")
    };

    let drops = Arc::new(AtomicUsize::new(0));
    let geom_canary = DropCanary(Arc::clone(&drops));
    let shell_canary = DropCanary(Arc::clone(&drops));
    let geom_panics = Arc::new(AtomicUsize::new(0));
    let geom_panics_cb = Arc::clone(&geom_panics);
    let target_hwnd = Arc::new(AtomicIsize::new(hwnd.0 as isize));
    let target_hwnd_cb = Arc::clone(&target_hwnd);

    let state = Rc::new(TrackerWindowState {
        wm_shellhook: 0,
        snapshot: Arc::new(RwLock::new(DockSnapshot::default())),
        on_change: None,
        on_geometry_change: Some(Arc::new(move || {
            let _ = &geom_canary;
            geom_panics_cb.fetch_add(1, Ordering::AcqRel);
            panic!("synthetic geometry callback panic across tracker_wnd_proc FFI");
        })),
        on_shell_change: Some(Arc::new(move || {
            let _ = &shell_canary;
            let raw = target_hwnd_cb.load(Ordering::Acquire);
            // Re-entrantly send another message AND destroy `hwnd` inside callback while
            // `WM_TRACKER_SHELL_CHANGE` is still on the stack!
            unsafe {
                let h = HWND(raw as *mut c_void);
                let _ = tracker_wnd_proc(h, WM_PAINT, WPARAM(0), LPARAM(0));
                let _ = DestroyWindow(h);
            }
        })),
        on_flash: None,
        on_lifecycle: None,
        refresh_pending: Arc::new(AtomicBool::new(false)),
        inner: RefCell::new(TrackerMutableState {
            pinned: Vec::new(),
            registry: WindowRegistry::new(),
            order_tracker: DockOrderTracker::new(),
            flashing_hwnds: HashSet::new(),
            pending_single_reprobes: HashSet::new(),
            last_emitted_fg_hwnd: 0,
            timer_armed: false,
            shell_change_timer_armed: false,
            frame_coalescer: WinEventFrameCoalescer::default(),
            geometry_coalescer: GeometryCoalescer::default(),
            last_geometry_rects: HashMap::new(),
        }),
    });
    unsafe {
        store_tracker_state(hwnd, state);
    }

    // 1. Panicking `on_geometry_change` inside `extern "system" fn tracker_wnd_proc` must be
    //    caught cleanly without aborting or leaking borrows.
    unsafe {
        let _ = tracker_wnd_proc(hwnd, WM_TRACKER_GEOMETRY, WPARAM(0), LPARAM(0));
        let _ = KillTimer(Some(hwnd), GEOMETRY_TIMER_ID);
    }
    assert_eq!(geom_panics.load(Ordering::Acquire), 1);
    assert_eq!(drops.load(Ordering::Acquire), 0);

    // 2. Re-entrant `DestroyWindow(hwnd)` inside `on_shell_change` must NOT UAF or double-free
    //    when `WM_TRACKER_SHELL_CHANGE` resumes after the callback!
    unsafe {
        let _ = tracker_wnd_proc(hwnd, WM_TRACKER_SHELL_CHANGE, WPARAM(0), LPARAM(0));
        let mut msg = MSG::default();
        while windows::Win32::UI::WindowsAndMessaging::PeekMessageW(
            &mut msg,
            None,
            0,
            0,
            windows::Win32::UI::WindowsAndMessaging::PM_REMOVE,
        )
        .as_bool()
        {}
    }
    assert!(!unsafe { IsWindow(Some(hwnd)) }.as_bool());
    assert_eq!(
        drops.load(Ordering::Acquire),
        2,
        "both callback DropCanaries in TrackerWindowState must drop once after reentrant DestroyWindow"
    );
}


#[test]
fn hshell_flash_distinguishes_0x8006_from_plain_redraw_and_emits_on_flash_callback() {
    let _serial = LIVE_TRACKER_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    assert_eq!(HSHELL_FLASH_CODE, 0x8006);
    assert!(is_shell_flash_code(0x8006));
    assert!(!is_shell_flash_code(HSHELL_REDRAW));
    assert!(!is_shell_flash_code(HSHELL_WINDOWACTIVATED));
    assert!(!is_shell_flash_code(HSHELL_RUDEAPPACTIVATED));

    let snap = DockSnapshot {
        apps: vec![
            DockAppEntry {
                app_id: "chat.app".into(),
                title: "Chat".into(),
                exe_path: Some(PathBuf::from(r"C:\Apps\Chat\chat.exe")),
                launch_path: None,
                hwnds: vec![0x1111],
                windows: vec![DockWindowItem {
                    hwnd: 0x1111,
                    title: "Chat".into(),
                    is_active: false,
                    is_minimized: false,
                }],
                is_pinned: true,
                is_running: true,
                is_active: false,
                is_flashing: false,
                unread_count: 0,
                first_seen_seq: 0,
            },
            DockAppEntry {
                app_id: "active.app".into(),
                title: "Active".into(),
                exe_path: Some(PathBuf::from(r"C:\Apps\Active\active.exe")),
                launch_path: None,
                hwnds: vec![0x2222, 0x2223],
                windows: vec![],
                is_pinned: false,
                is_running: true,
                is_active: true,
                is_flashing: false,
                unread_count: 0,
                first_seen_seq: 1,
            },
        ],
        foreground: ForegroundInfo {
            app_name: "Active".into(),
            window_title: "Active".into(),
            process_name: "active.exe".into(),
            hwnd: 0x2222,
        },
        revision: 1,
    };

    // Background app resolves cleanly with app_id.
    assert_eq!(
        resolve_flash_event_for_snapshot(&snap, 0x1111),
        Some(WindowFlashEvent {
            hwnd: 0x1111,
            app_id: Some("chat.app".into()),
        })
    );
    // Foreground window and sibling window of active app are suppressed.
    assert_eq!(resolve_flash_event_for_snapshot(&snap, 0x2222), None);
    assert_eq!(resolve_flash_event_for_snapshot(&snap, 0x2223), None);
    assert_eq!(resolve_flash_event_for_snapshot(&snap, 0), None);

    // Exercise live `tracker_wnd_proc` dispatch with synthetic `WM_SHELLHOOK`:
    // `HSHELL_REDRAW` (0x0006) must NOT fire `on_flash`, while `HSHELL_FLASH` (0x8006) MUST
    // fire `on_flash` repeatedly even on subsequent pulses while already in `flashing_hwnds`.
    let class_name = w!("RuneMacShellFlashHookTest");
    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(tracker_wnd_proc),
        hInstance: hinst.into(),
        lpszClassName: class_name,
        ..Default::default()
    };
    unsafe {
        let _ = RegisterClassExW(&wc);
    }
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name,
            w!("FlashHookTest"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .expect("CreateWindowExW(FlashHookTest)")
    };

    let received = Arc::new(Mutex::new(Vec::<WindowFlashEvent>::new()));
    let received_cb = Arc::clone(&received);
    let synthetic_shellhook = WM_USER + 0x555;

    let state = Rc::new(TrackerWindowState {
        wm_shellhook: synthetic_shellhook,
        snapshot: Arc::new(RwLock::new(snap)),
        on_change: None,
        on_geometry_change: None,
        on_shell_change: None,
        on_flash: Some(Arc::new(move |ev: &WindowFlashEvent| {
            received_cb.lock().unwrap().push(ev.clone());
        })),
        on_lifecycle: None,
        refresh_pending: Arc::new(AtomicBool::new(false)),
        inner: RefCell::new(TrackerMutableState {
            pinned: Vec::new(),
            registry: WindowRegistry::new(),
            order_tracker: DockOrderTracker::new(),
            flashing_hwnds: HashSet::new(),
            pending_single_reprobes: HashSet::new(),
            last_emitted_fg_hwnd: 0,
            timer_armed: false,
            shell_change_timer_armed: false,
            frame_coalescer: WinEventFrameCoalescer::default(),
            geometry_coalescer: GeometryCoalescer::default(),
            last_geometry_rects: HashMap::new(),
        }),
    });
    unsafe {
        store_tracker_state(hwnd, Rc::clone(&state));
        // 1. Plain `HSHELL_REDRAW` (0x0006): must NOT fire `on_flash` or mark flashing.
        let _ = tracker_wnd_proc(
            hwnd,
            synthetic_shellhook,
            WPARAM(HSHELL_REDRAW as usize),
            LPARAM(0x1111),
        );
        assert!(received.lock().unwrap().is_empty());
        assert!(!state.inner.borrow().flashing_hwnds.contains(&0x1111));

        // 2. Exact `HSHELL_FLASH` (0x8006) on background window: fires `on_flash` with app_id!
        let _ = tracker_wnd_proc(
            hwnd,
            synthetic_shellhook,
            WPARAM(HSHELL_FLASH_CODE as usize),
            LPARAM(0x1111),
        );
        assert_eq!(received.lock().unwrap().len(), 1);
        assert_eq!(
            received.lock().unwrap()[0],
            WindowFlashEvent {
                hwnd: 0x1111,
                app_id: Some("chat.app".into()),
            }
        );
        assert!(state.inner.borrow().flashing_hwnds.contains(&0x1111));

        // 3. Second `HSHELL_FLASH` pulse for the same already-flashing window still notifies
        //    `on_flash` so `shell-app` can evaluate its 5.0s debounce window!
        let _ = tracker_wnd_proc(
            hwnd,
            synthetic_shellhook,
            WPARAM(HSHELL_FLASH_CODE as usize),
            LPARAM(0x1111),
        );
        assert_eq!(received.lock().unwrap().len(), 2);

        // 4. `HSHELL_FLASH` on foreground/active app is suppressed.
        let _ = tracker_wnd_proc(
            hwnd,
            synthetic_shellhook,
            WPARAM(HSHELL_FLASH_CODE as usize),
            LPARAM(0x2222),
        );
        assert_eq!(received.lock().unwrap().len(), 2);

        let _ = KillTimer(Some(hwnd), REFRESH_TIMER_ID);
        let _ = DestroyWindow(hwnd);
    }
}


#[test]
fn win_event_frame_coalescer_merges_same_frame_focus_and_minimize_bursts() {
    assert_eq!(WINEVENT_FRAME_COALESCE_MS, 16);
    assert!(is_focus_or_minimize_win_event(EVENT_SYSTEM_MINIMIZESTART));
    assert!(is_focus_or_minimize_win_event(EVENT_SYSTEM_MINIMIZEEND));
    assert!(is_focus_or_minimize_win_event(EVENT_SYSTEM_FOREGROUND));
    assert!(!is_focus_or_minimize_win_event(EVENT_OBJECT_LOCATIONCHANGE));
    assert!(!is_focus_or_minimize_win_event(EVENT_SYSTEM_MOVESIZEEND));

    let mut coalescer = WinEventFrameCoalescer::default();
    assert!(!coalescer.is_timer_armed());
    assert!(!coalescer.has_pending());
    assert_eq!(coalescer.poll_flush(100), None);

    // Same-frame (< 16 ms) burst: MINIMIZESTART @ 100ms, FOREGROUND @ 104ms, MINIMIZEEND @ 111ms,
    // FOREGROUND @ 114ms -> must coalesce into ONE trailing-edge evaluation at >= 116ms without
    // losing final foreground HWND.
    assert!(coalescer.record_event(EVENT_SYSTEM_MINIMIZESTART, 0xA001, 100));
    assert!(coalescer.is_timer_armed());
    assert!(!coalescer.record_event(EVENT_SYSTEM_FOREGROUND, 0xB001, 104));
    assert!(!coalescer.record_event(EVENT_SYSTEM_MINIMIZEEND, 0xA001, 111));
    assert!(!coalescer.record_event(EVENT_SYSTEM_FOREGROUND, 0xB002, 114));

    // Still < 16 ms since frame start (100ms): no premature evaluation yet.
    assert_eq!(coalescer.poll_flush(115), None);

    // Frame boundary reached (116ms): flushes exactly once with all merged flags & final HWND.
    let batch = coalescer
        .poll_flush(116)
        .expect("single trailing-edge batch at 16ms boundary");
    assert_eq!(
        batch,
        CoalescedWinEventBatch {
            foreground: true,
            minimize_start: true,
            minimize_end: true,
            last_foreground_hwnd: 0xB002,
            merged_event_count: 4,
        }
    );
    assert!(batch.has_minimize_transition());
    assert!(!coalescer.is_timer_armed());
    assert_eq!(coalescer.poll_flush(120), None);

    // Next frame event starts cleanly and flushes its final state without loss.
    assert!(coalescer.record_event(EVENT_SYSTEM_FOREGROUND, 0xC003, 120));
    assert_eq!(coalescer.poll_flush(135), None);
    let next = coalescer.poll_flush(136).expect("second frame flush");
    assert!(next.foreground);
    assert!(!next.has_minimize_transition());
    assert_eq!(next.last_foreground_hwnd, 0xC003);
    assert_eq!(next.merged_event_count, 1);
}


#[test]
fn tracker_merges_rapid_minimize_and_foreground_winevents_into_single_callback() {
    use std::sync::atomic::AtomicUsize;

    let _serial = LIVE_TRACKER_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let geo_hits = Arc::new(AtomicUsize::new(0));
    let (geo_tx, geo_rx) = mpsc::channel::<usize>();
    let geo_hits_cb = Arc::clone(&geo_hits);

    let tracker = WindowTracker::start_with_callbacks(
        move |_snap| {},
        move || {
            let n = geo_hits_cb.fetch_add(1, Ordering::AcqRel) + 1;
            let _ = geo_tx.send(n);
        },
    )
    .expect("start tracker");

    let before = geo_hits.load(Ordering::Acquire);
    // Post a rapid < 16ms burst of MINIMIZESTART + FOREGROUND + MINIMIZEEND directly to the
    // tracker host window.
    unsafe {
        let h = Some(HWND(tracker.hwnd as *mut c_void));
        let _ = PostMessageW(
            h,
            WM_TRACKER_WINEVENT,
            WPARAM(EVENT_SYSTEM_MINIMIZESTART as usize),
            LPARAM(0x101),
        );
        let _ = PostMessageW(
            h,
            WM_TRACKER_WINEVENT,
            WPARAM(EVENT_SYSTEM_FOREGROUND as usize),
            LPARAM(0x102),
        );
        let _ = PostMessageW(
            h,
            WM_TRACKER_WINEVENT,
            WPARAM(EVENT_SYSTEM_MINIMIZEEND as usize),
            LPARAM(0x101),
        );
    }

    // Wait for the coalesced trailing-edge evaluation.
    let first = geo_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("expected one coalesced geometry callback");
    assert_eq!(first, before + 1);

    // Confirm no redundant second evaluation fires for the same burst.
    assert!(
        geo_rx.recv_timeout(Duration::from_millis(80)).is_err(),
        "same-frame MINIMIZESTART + FOREGROUND + MINIMIZEEND burst must merge into 1 callback"
    );
    assert_eq!(geo_hits.load(Ordering::Acquire), before + 1);
    drop(tracker);
}

#[test]
fn window_registry_incremental_mutations_and_stable_ordering() {
    let mk_rec = |hwnd: isize, pid: u32, title: &str, exe: &str| TrackedWindowRecord {
        info: RunningWindowInfo {
            hwnd,
            app_id: exe.to_lowercase(),
            window_aumid: None,
            process_aumid: None,
            title: title.into(),
            app_name: title.into(),
            exe_path: Some(PathBuf::from(exe)),
            profile_directory: None,
            is_minimized: false,
        },
        pid,
        exe_key: Some(exe.to_lowercase()),
        aumid_key: None,
    };

    let mut reg = WindowRegistry::new();
    assert!(reg.is_empty());

    // Initial baseline sync
    let (added, removed) = reg.replace_all(vec![
        mk_rec(0x100, 10, "Alpha", r"C:\Apps\alpha.exe"),
        mk_rec(0x200, 20, "Beta", r"C:\Apps\beta.exe"),
    ]);
    assert_eq!(added.len(), 2);
    assert!(removed.is_empty());
    assert_eq!(reg.hwnds(), vec![0x100, 0x200]);

    // O(1) upsert new window & no-op duplicate
    assert_eq!(
        reg.upsert(mk_rec(0x300, 30, "Gamma", r"C:\Apps\gamma.exe")),
        (true, true)
    );
    assert_eq!(
        reg.upsert(mk_rec(0x300, 30, "Gamma", r"C:\Apps\gamma.exe")),
        (false, false)
    );
    assert_eq!(reg.hwnds(), vec![0x100, 0x200, 0x300]);

    // O(1) title & minimized updates
    assert!(reg.update_title(0x200, "Beta - Editing".into()));
    assert!(!reg.update_title(0x200, "Beta - Editing".into()));
    assert!(reg.update_minimized(0x200, true));
    assert!(!reg.update_minimized(0x200, true));
    let beta = reg.get(0x200).expect("beta tracked");
    assert_eq!(beta.info.title, "Beta - Editing");
    assert!(beta.info.is_minimized);

    // O(1) removal preserves remaining deterministic order
    let removed_rec = reg.remove(0x200).expect("beta removed");
    assert_eq!(removed_rec.pid, 20);
    assert!(reg.remove(0x200).is_none());
    assert_eq!(reg.hwnds(), vec![0x100, 0x300]);

    // Reconciliation replace_all preserves order_seq for survivors and reports diff
    let (added2, removed2) = reg.replace_all(vec![
        mk_rec(0x300, 30, "Gamma", r"C:\Apps\gamma.exe"),
        mk_rec(0x100, 10, "Alpha", r"C:\Apps\alpha.exe"),
        mk_rec(0x400, 40, "Delta", r"C:\Apps\delta.exe"),
    ]);
    assert_eq!(added2.len(), 1);
    assert_eq!(added2[0].info.hwnd, 0x400);
    assert!(removed2.is_empty());
    assert_eq!(
        reg.hwnds(),
        vec![0x100, 0x300, 0x400],
        "surviving windows must keep original discovery order regardless of input slice order"
    );
}

#[test]
fn tracker_wnd_proc_emits_lifecycle_destroyed_and_foreground_incrementally() {
    use windows::Win32::UI::WindowsAndMessaging::HSHELL_WINDOWDESTROYED;

    let _serial = LIVE_TRACKER_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    let class_name = w!("RuneMacShellWindowTracker");
    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(tracker_wnd_proc),
        hInstance: hinst.into(),
        lpszClassName: class_name,
        ..Default::default()
    };
    unsafe {
        let _ = RegisterClassExW(&wc);
    }
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name,
            w!("LifecycleEventTest"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .expect("CreateWindowExW(LifecycleEventTest)")
    };

    let events = Arc::new(Mutex::new(Vec::<WindowLifecycleEvent>::new()));
    let events_cb = Arc::clone(&events);
    let synthetic_shellhook = WM_USER + 0x556;

    let mut registry = WindowRegistry::new();
    let _ = registry.upsert(TrackedWindowRecord {
        info: RunningWindowInfo {
            hwnd: 0x2222,
            app_id: "demo.app".into(),
            window_aumid: None,
            process_aumid: None,
            title: "Demo".into(),
            app_name: "Demo".into(),
            exe_path: Some(PathBuf::from(r"C:\Apps\demo.exe")),
            profile_directory: None,
            is_minimized: false,
        },
        pid: 4242,
        exe_key: Some(r"c:\apps\demo.exe".into()),
        aumid_key: None,
    });

    let state = Rc::new(TrackerWindowState {
        wm_shellhook: synthetic_shellhook,
        snapshot: Arc::new(RwLock::new(DockSnapshot::default())),
        on_change: None,
        on_geometry_change: None,
        on_shell_change: None,
        on_flash: None,
        on_lifecycle: Some(Arc::new(move |ev: &WindowLifecycleEvent| {
            events_cb.lock().unwrap().push(ev.clone());
        })),
        refresh_pending: Arc::new(AtomicBool::new(false)),
        inner: RefCell::new(TrackerMutableState {
            pinned: Vec::new(),
            registry,
            order_tracker: DockOrderTracker::new(),
            flashing_hwnds: HashSet::new(),
            pending_single_reprobes: HashSet::new(),
            last_emitted_fg_hwnd: 0,
            timer_armed: false,
            shell_change_timer_armed: false,
            frame_coalescer: WinEventFrameCoalescer::default(),
            geometry_coalescer: GeometryCoalescer::default(),
            last_geometry_rects: HashMap::new(),
        }),
    });

    unsafe {
        store_tracker_state(hwnd, Rc::clone(&state));
        // 1. HSHELL_WINDOWDESTROYED removes 0x2222 in O(1) and emits Destroyed immediately.
        let _ = tracker_wnd_proc(
            hwnd,
            synthetic_shellhook,
            WPARAM(HSHELL_WINDOWDESTROYED as usize),
            LPARAM(0x2222),
        );
        assert!(!state.inner.borrow().registry.contains(0x2222));

        // 2. EVENT_SYSTEM_FOREGROUND emits ForegroundChanged immediately without waiting 16ms.
        let _ = tracker_wnd_proc(
            hwnd,
            WM_TRACKER_WINEVENT,
            WPARAM(EVENT_SYSTEM_FOREGROUND as usize),
            LPARAM(0x3333),
        );
        let _ = DestroyWindow(hwnd);
    }

    let got = events.lock().unwrap();
    assert_eq!(
        got.as_slice(),
        &[
            WindowLifecycleEvent::Destroyed {
                hwnd: 0x2222,
                pid: 4242,
            },
            WindowLifecycleEvent::ForegroundChanged {
                hwnd: 0x3333,
                pid: 0,
            },
        ]
    );
}

#[test]
fn uwp_application_frame_host_reprobe_identity_resolution_emits_shown_again() {
    let events = Arc::new(Mutex::new(Vec::<WindowLifecycleEvent>::new()));
    let events_cb = Arc::clone(&events);

    let state = TrackerWindowState {
        wm_shellhook: 0,
        snapshot: Arc::new(RwLock::new(DockSnapshot::default())),
        on_change: None,
        on_geometry_change: None,
        on_shell_change: None,
        on_flash: None,
        on_lifecycle: Some(Arc::new(move |ev: &WindowLifecycleEvent| {
            events_cb.lock().unwrap().push(ev.clone());
        })),
        refresh_pending: Arc::new(AtomicBool::new(false)),
        inner: RefCell::new(TrackerMutableState {
            pinned: Vec::new(),
            registry: WindowRegistry::new(),
            order_tracker: DockOrderTracker::new(),
            flashing_hwnds: HashSet::new(),
            pending_single_reprobes: HashSet::new(),
            last_emitted_fg_hwnd: 0,
            timer_armed: false,
            shell_change_timer_armed: false,
            frame_coalescer: WinEventFrameCoalescer::default(),
            geometry_coalescer: GeometryCoalescer::default(),
            last_geometry_rects: HashMap::new(),
        }),
    };

    let host_record = TrackedWindowRecord {
        info: RunningWindowInfo {
            hwnd: 0x4444,
            app_id: r"c:\windows\system32\applicationframehost.exe".into(),
            window_aumid: None,
            process_aumid: None,
            title: "Calculator".into(),
            app_name: "ApplicationFrameHost".into(),
            exe_path: Some(PathBuf::from(r"C:\Windows\System32\ApplicationFrameHost.exe")),
            profile_directory: None,
            is_minimized: false,
        },
        pid: 1000,
        exe_key: Some(r"c:\windows\system32\applicationframehost.exe".into()),
        aumid_key: None,
    };

    // 1. Initial SHOW before child CoreWindow attaches emits initial host Shown.
    let o1 = super::events::apply_single_hwnd_record(&state, host_record.clone());
    assert!(o1.was_new && o1.changed && !o1.identity_changed);

    // 2. Title-only update with unchanged identity must NOT emit a redundant Shown.
    let mut title_only = host_record;
    title_only.info.title = "Calculator - Standard".into();
    let o2 = super::events::apply_single_hwnd_record(&state, title_only);
    assert!(!o2.was_new && o2.changed && !o2.identity_changed);
    assert_eq!(events.lock().unwrap().len(), 1);

    // 3. 60ms single-HWND re-probe resolves child CoreWindow -> real UWP PID/EXE/AUMID;
    //    must emit a second WindowLifecycleEvent::Shown so LaunchTransactionManager matches!
    let uwp_record = TrackedWindowRecord {
        info: RunningWindowInfo {
            hwnd: 0x4444,
            app_id: "microsoft.windowscalculator_8wekyb3d8bbwe!app".into(),
            window_aumid: None,
            process_aumid: Some("microsoft.windowscalculator_8wekyb3d8bbwe!app".into()),
            title: "Calculator - Standard".into(),
            app_name: "CalculatorApp".into(),
            exe_path: Some(PathBuf::from(
                r"C:\Program Files\WindowsApps\Microsoft.WindowsCalculator\CalculatorApp.exe",
            )),
            profile_directory: None,
            is_minimized: false,
        },
        pid: 5678,
        exe_key: Some(
            r"c:\program files\windowsapps\microsoft.windowscalculator\calculatorapp.exe".into(),
        ),
        aumid_key: Some("microsoft.windowscalculator_8wekyb3d8bbwe!app".into()),
    };
    let o3 = super::events::apply_single_hwnd_record(&state, uwp_record);
    assert!(!o3.was_new && o3.changed && o3.identity_changed);

    let got = events.lock().unwrap();
    assert_eq!(got.len(), 2);
    assert_eq!(
        got[0],
        WindowLifecycleEvent::Shown {
            hwnd: 0x4444,
            pid: 1000,
            exe_key: Some(r"c:\windows\system32\applicationframehost.exe".into()),
            aumid_key: None,
        }
    );
    assert_eq!(
        got[1],
        WindowLifecycleEvent::Shown {
            hwnd: 0x4444,
            pid: 5678,
            exe_key: Some(
                r"c:\program files\windowsapps\microsoft.windowscalculator\calculatorapp.exe"
                    .into()
            ),
            aumid_key: Some("microsoft.windowscalculator_8wekyb3d8bbwe!app".into()),
        }
    );
}

#[test]
fn synthetic_custom_titlebar_drag_freezes_within_80ms_and_rejects_slow_interval() {
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
    };

    let _gui_serial = LIVE_TRACKER_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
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
    let make_dummy = |title, x, y| unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            title,
            WS_POPUP | WS_CAPTION,
            x,
            y,
            360,
            240,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .expect("CreateWindowExW synthetic drag test window")
    };
    let hwnd = make_dummy(w!("shell-win32-synthetic-drag-test"), 100, 120);
    let other_hwnd = make_dummy(w!("shell-win32-synthetic-drag-other"), 500, 120);
    let _reset = HookTestReset(hwnd, other_hwnd);
    let raw = hwnd.0 as isize;
    super::events::reset_hooks_state_for_test();
    super::events::set_synthetic_drag_test_overrides(true, Some(true));

    // 1. Slow interval (> 80ms) must NOT trigger synthetic drag freeze even when window moves.
    assert!(!super::events::try_advance_synthetic_drag_streak_at(
        raw, hwnd, true, 100
    ));
    unsafe {
        let _ = SetWindowPos(hwnd, None, 120, 130, 0, 0, SWP_NOSIZE | SWP_NOZORDER);
    }
    assert!(!super::events::try_advance_synthetic_drag_streak_at(
        raw,
        hwnd,
        true,
        100 + super::events::SYNTHETIC_DRAG_WINDOW_MS + 5
    ));
    assert!(!is_effective_drag_active());

    // 2. Stationary window emitting rapid 2x LOCATIONCHANGE while LBUTTON is down must NOT freeze!
    super::events::reset_hooks_state_for_test();
    super::events::set_synthetic_drag_test_overrides(true, Some(true));
    let _ = take_foreground_location_dirty();
    dispatch_win_event_for_test(
        EVENT_SYSTEM_FOREGROUND,
        raw,
        windows::Win32::UI::WindowsAndMessaging::OBJID_WINDOW.0,
        windows::Win32::UI::WindowsAndMessaging::CHILDID_SELF as i32,
    );
    dispatch_win_event_for_test(
        EVENT_OBJECT_LOCATIONCHANGE,
        raw,
        windows::Win32::UI::WindowsAndMessaging::OBJID_WINDOW.0,
        windows::Win32::UI::WindowsAndMessaging::CHILDID_SELF as i32,
    );
    dispatch_win_event_for_test(
        EVENT_OBJECT_LOCATIONCHANGE,
        raw,
        windows::Win32::UI::WindowsAndMessaging::OBJID_WINDOW.0,
        windows::Win32::UI::WindowsAndMessaging::CHILDID_SELF as i32,
    );
    assert!(!is_effective_drag_active());

    // 3. Live WinEvent sequence on foreground window with actual rect delta within 80ms while
    //    LBUTTON is down activates SYNTHETIC_DRAG_ACTIVE cleanly and freezes further updates.
    unsafe {
        let _ = SetWindowPos(hwnd, None, 160, 150, 0, 0, SWP_NOSIZE | SWP_NOZORDER);
    }
    dispatch_win_event_for_test(
        EVENT_OBJECT_LOCATIONCHANGE,
        raw,
        windows::Win32::UI::WindowsAndMessaging::OBJID_WINDOW.0,
        windows::Win32::UI::WindowsAndMessaging::CHILDID_SELF as i32,
    );
    assert!(is_effective_drag_active());
    assert!(super::events::is_synthetic_drag_active_for_test());
    assert!(!is_foreground_location_dirty());

    // 4. Switching foreground away from dragging window clears SYNTHETIC_DRAG_ACTIVE and start size.
    dispatch_win_event_for_test(
        EVENT_SYSTEM_FOREGROUND,
        other_hwnd.0 as isize,
        windows::Win32::UI::WindowsAndMessaging::OBJID_WINDOW.0,
        windows::Win32::UI::WindowsAndMessaging::CHILDID_SELF as i32,
    );
    assert!(!is_effective_drag_active());
    assert_eq!(super::events::take_drag_start_size_changed(raw, 360, 240), None);
}

#[test]
fn dual_mode_drag_state_heals_on_left_button_release_and_tracks_pure_move_vs_resize() {
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, EVENT_SYSTEM_MOVESIZESTART, SWP_NOMOVE, SWP_NOSIZE,
        SWP_NOZORDER, SetWindowPos,
    };

    let _gui_serial = LIVE_TRACKER_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    struct HealTestReset(HWND);
    impl Drop for HealTestReset {
        fn drop(&mut self) {
            super::events::reset_hooks_state_for_test();
            unsafe {
                if !self.0.0.is_null() {
                    let _ = DestroyWindow(self.0);
                }
            }
        }
    }

    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("shell-win32-heal-move-resize-test"),
            WS_POPUP | WS_CAPTION,
            150,
            160,
            320,
            200,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .expect("CreateWindowExW heal test window")
    };
    let _reset = HealTestReset(hwnd);
    let raw = hwnd.0 as isize;
    let obj = windows::Win32::UI::WindowsAndMessaging::OBJID_WINDOW.0;
    let child = windows::Win32::UI::WindowsAndMessaging::CHILDID_SELF as i32;

    // 1. Custom-titlebar synthetic drag stays locked while LBUTTON is held and heals on release.
    super::events::reset_hooks_state_for_test();
    super::events::set_synthetic_drag_test_overrides(true, Some(true));
    dispatch_win_event_for_test(EVENT_SYSTEM_FOREGROUND, raw, obj, child);
    dispatch_win_event_for_test(EVENT_OBJECT_LOCATIONCHANGE, raw, obj, child);
    unsafe {
        let _ = SetWindowPos(hwnd, None, 170, 175, 0, 0, SWP_NOSIZE | SWP_NOZORDER);
    }
    dispatch_win_event_for_test(EVENT_OBJECT_LOCATIONCHANGE, raw, obj, child);
    assert!(poll_and_heal_drag_state(true));
    assert!(!poll_and_heal_drag_state(false));
    assert!(!is_effective_drag_active());
    assert!(!super::events::is_synthetic_drag_active_for_test());
    assert_eq!(take_pending_moved_with_size_flag(), Some((raw, false)));

    // 2. Native WINDOW_MOVESIZE_ACTIVE without MOVESIZEEND auto-heals via GetGUIThreadInfo(0)
    //    once LBUTTON releases, preserving pure-move size_changed == false.
    super::events::reset_hooks_state_for_test();
    super::events::set_synthetic_drag_test_overrides(true, Some(true));
    dispatch_win_event_for_test(EVENT_SYSTEM_MOVESIZESTART, raw, obj, child);
    assert!(poll_and_heal_drag_state(true));
    unsafe {
        let _ = SetWindowPos(hwnd, None, 260, 220, 0, 0, SWP_NOSIZE | SWP_NOZORDER);
    }
    assert!(!poll_and_heal_drag_state(false));
    assert!(!is_effective_drag_active());
    assert!(!is_window_movesize_active());
    assert_eq!(take_pending_moved_with_size_flag(), Some((raw, false)));

    // 3. Resize via MOVESIZESTART -> SetWindowPos(size changed) -> MOVESIZEEND sets size_changed=true.
    dispatch_win_event_for_test(EVENT_SYSTEM_MOVESIZESTART, raw, obj, child);
    unsafe {
        let _ = SetWindowPos(hwnd, None, 0, 0, 440, 290, SWP_NOMOVE | SWP_NOZORDER);
    }
    dispatch_win_event_for_test(EVENT_SYSTEM_MOVESIZEEND, raw, obj, child);
    assert!(!is_effective_drag_active());
    assert_eq!(take_pending_moved_with_size_flag(), Some((raw, true)));
}

#[test]
fn bench_100k_drag_locationchange_dispatch_under_100ns() {
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, EVENT_SYSTEM_MOVESIZESTART,
    };

    let _gui_serial = LIVE_TRACKER_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    struct BenchReset(HWND);
    impl Drop for BenchReset {
        fn drop(&mut self) {
            super::events::reset_hooks_state_for_test();
            unsafe {
                if !self.0.0.is_null() {
                    let _ = DestroyWindow(self.0);
                }
            }
        }
    }

    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("shell-win32-drag-bench"),
            WS_POPUP,
            10,
            10,
            200,
            150,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .expect("CreateWindowExW bench window")
    };
    let _reset = BenchReset(hwnd);
    let raw = hwnd.0 as isize;
    let obj = windows::Win32::UI::WindowsAndMessaging::OBJID_WINDOW.0;
    let child = windows::Win32::UI::WindowsAndMessaging::CHILDID_SELF as i32;

    super::events::reset_hooks_state_for_test();
    super::events::set_synthetic_drag_test_overrides(true, Some(true));
    dispatch_win_event_for_test(EVENT_SYSTEM_MOVESIZESTART, raw, obj, child);
    assert!(is_effective_drag_active());

    // Warm up branch predictors / instruction cache, then take best of 3x 100,000-call batches
    // so parallel unit-test OS scheduling jitter never masks true fast-path latency.
    for _ in 0..1024 {
        dispatch_win_event_for_test(EVENT_OBJECT_LOCATIONCHANGE, raw, obj, child);
    }
    const ITERS: u32 = 100_000;
    let mut best_ns = u128::MAX;
    for _ in 0..3 {
        let start = Instant::now();
        for _ in 0..ITERS {
            dispatch_win_event_for_test(
                std::hint::black_box(EVENT_OBJECT_LOCATIONCHANGE),
                std::hint::black_box(raw),
                obj,
                child,
            );
        }
        best_ns = best_ns.min(start.elapsed().as_nanos());
    }
    let avg_ns = best_ns as f64 / f64::from(ITERS);
    eprintln!(
        "[drag-perf bench] {ITERS} drag LOCATIONCHANGE calls: best_total_us={} avg_ns={avg_ns:.2}",
        best_ns / 1000
    );
    assert!(
        avg_ns < 100.0,
        "drag-period LOCATIONCHANGE amortized latency {avg_ns:.2}ns exceeded 100ns budget"
    );
}


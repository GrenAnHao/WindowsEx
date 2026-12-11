use super::*;

#[test]
fn explorer_uia_hint_matching_covers_guid_tooltip_and_exe_stem() {
    let hints = vec![
        ExplorerUiaTrayHint {
            auto_id_lower: "notifyitem:guid:{dd8eb671-8d57-8ac2-9391-f1402b3ace47}".into(),
            name_lower: "argus".into(),
            in_primary_tray: true,
        },
        ExplorerUiaTrayHint {
            auto_id_lower: "notifyitem:0".into(),
            name_lower: "火绒安全软件 · 版本号：6.0.13.2".into(),
            in_primary_tray: true,
        },
        ExplorerUiaTrayHint {
            auto_id_lower: "notifyitem:2".into(),
            name_lower: "clash-verge v2.0".into(),
            in_primary_tray: false,
        },
    ];

    assert!(matches_explorer_uia_hint(
        Some("dd8eb671-8d57-8ac2-9391-f1402b3ace47"),
        "",
        "argus-admin",
        &hints
    ));
    assert!(matches_explorer_uia_hint(
        None,
        "火绒安全软件",
        "HipsTray",
        &hints
    ));
    assert!(matches_explorer_uia_hint(None, "", "clash-verge", &hints));
    assert!(!matches_explorer_uia_hint(
        None,
        "Microsoft 365",
        "OfficeClickToRun",
        &hints
    ));
    // Short < 4 char stems never match blindly by substring.
    assert!(!matches_explorer_uia_hint(None, "", "cl", &hints));
}

#[test]
fn uia_label_matching_handles_hyphenated_stems_and_multiline_status_tooltips() {
    assert!(tray_uia_label_matches(
        None,
        "",
        "clash-verge",
        "NotifyItemIcon",
        "Clash Verge\r\nRule Mode"
    ));
    assert!(tray_uia_label_matches(
        None,
        "Steam - 无新消息",
        "steam",
        "NotifyItemIcon",
        "Steam"
    ));
    assert!(!tray_uia_label_matches(
        None,
        "",
        "cl",
        "NotifyItemIcon",
        "Clash Verge"
    ));
}

fn current_thread_explicit_com_apartment() -> Option<windows::Win32::System::Com::APTTYPE> {
    use windows::Win32::System::Com::{
        APTTYPE, APTTYPEQUALIFIER, APTTYPEQUALIFIER_IMPLICIT_MTA, CoGetApartmentType,
    };
    let mut apt_type = APTTYPE::default();
    let mut qualifier = APTTYPEQUALIFIER::default();
    unsafe { CoGetApartmentType(&mut apt_type, &mut qualifier) }.ok()?;
    if qualifier == APTTYPEQUALIFIER_IMPLICIT_MTA {
        return None;
    }
    Some(apt_type)
}

struct MockNotifyIconUiaHost {
    host_raw: isize,
    host_tid: u32,
    join: Option<JoinHandle<()>>,
}

impl MockNotifyIconUiaHost {
    fn spawn() -> Self {
        use windows::Win32::Foundation::HINSTANCE;
        use windows::Win32::UI::WindowsAndMessaging::{
            WINDOW_EX_STYLE, WS_CHILD, WS_VISIBLE,
        };

        unsafe extern "system" fn mock_wnd_proc(
            hwnd: HWND,
            msg: u32,
            wparam: WPARAM,
            lparam: LPARAM,
        ) -> LRESULT {
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        let (tx, rx) = mpsc::sync_channel::<(isize, u32)>(1);
        let join = thread::spawn(move || {
            let tid = unsafe { GetCurrentThreadId() };
            let hinst_mod = unsafe { GetModuleHandleW(None).expect("GetModuleHandleW") };
            let hinst: HINSTANCE = hinst_mod.into();

            let host_cls = w!("RuneUiaTrayHostTestClass");
            let child_cls = w!("RuneNotifyIconViewTestClass");
            for cls in [host_cls, child_cls] {
                let wc = WNDCLASSEXW {
                    cbSize: size_of::<WNDCLASSEXW>() as u32,
                    lpfnWndProc: Some(mock_wnd_proc),
                    hInstance: hinst,
                    lpszClassName: cls,
                    ..Default::default()
                };
                unsafe {
                    let _ = RegisterClassExW(&wc);
                }
            }

            let host = unsafe {
                CreateWindowExW(
                    WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    host_cls,
                    w!("RuneUiaTrayHost"),
                    WS_POPUP | WS_VISIBLE,
                    -32000,
                    -32000,
                    64,
                    28,
                    None,
                    None,
                    Some(hinst),
                    None,
                )
                .expect("CreateWindowExW(RuneUiaTrayHost)")
            };
            let child = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    child_cls,
                    w!("SteamUiaProbeTooltip"),
                    WS_CHILD | WS_VISIBLE,
                    0,
                    0,
                    24,
                    24,
                    Some(host),
                    None,
                    Some(hinst),
                    None,
                )
                .expect("CreateWindowExW(RuneNotifyIconViewTestClass)")
            };

            let _ = tx.send((host.0 as isize, tid));
            let mut msg = MSG::default();
            while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
                unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            unsafe {
                let _ = DestroyWindow(child);
                let _ = DestroyWindow(host);
            }
        });
        let (host_raw, host_tid) = rx.recv().expect("receive mock UIA host HWND");
        Self {
            host_raw,
            host_tid,
            join: Some(join),
        }
    }

    fn hwnd(&self) -> HWND {
        HWND(self.host_raw as *mut c_void)
    }
}

impl Drop for MockNotifyIconUiaHost {
    fn drop(&mut self) {
        unsafe {
            let _ = PostThreadMessageW(self.host_tid, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

#[test]
fn tls_tray_uia_retains_sta_without_outer_com_guard_and_tears_down_on_thread_exit() {
    use windows::Win32::System::Com::{APTTYPE_MAINSTA, APTTYPE_STA};
    use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
    use windows::Win32::UI::Accessibility::TreeScope_Element;

    let mock_host = MockNotifyIconUiaHost::spawn();
    let host_raw = mock_host.host_raw;

    // 1. Fresh spawned thread without any outer `ComGuard`: invoke
    //    `query_explorer_live_uia_tray_hints_in_hosts` FIRST (before any manual
    //    `with_thread_tray_uia` call!) so the test non-vacuously exercises cross-thread
    //    `ElementFromHandle` + `FindAll(TreeScope_Descendants, true_cond)` and proves STA is
    //    NOT prematurely `CoUninitialize`d upon return.
    thread::spawn(move || {
        assert_eq!(
            current_thread_explicit_com_apartment(),
            None,
            "fresh spawned thread must start with no explicit COM apartment"
        );

        let host = HWND(host_raw as *mut c_void);
        let hints = query_explorer_live_uia_tray_hints_in_hosts(&[host]);
        assert!(
            hints
                .iter()
                .any(|h| h.name_lower.contains("steamuia") || h.name_lower.contains("probe")),
            "expected live cross-thread NotifyIconView child hint, got {hints:?}"
        );

        let post_hints_apt = current_thread_explicit_com_apartment().expect(
            "STA must remain initialized after query_explorer_live_uia_tray_hints_in_hosts returns",
        );
        assert!(post_hints_apt == APTTYPE_STA || post_hints_apt == APTTYPE_MAINSTA);
    })
    .join()
    .expect("query_explorer_live_uia_tray_hints_in_hosts thread panicked");

    // 2. Second fresh spawned thread without any outer `ComGuard`: invoke
    //    `try_invoke_tray_icon_uia_in_hosts` FIRST, verify STA remains alive across retries,
    //    verify `with_thread_tray_uia` reuses the cached proxy & supports nested re-entrancy,
    //    and let thread exit exercise natural TLS destructor order (`cond -> uia -> _com`).
    thread::spawn(move || {
        assert_eq!(current_thread_explicit_com_apartment(), None);
        let host = HWND(host_raw as *mut c_void);
        let probe_item = TrayIconEntry {
            id: "test:uia-tls-probe".into(),
            hwnd: 0,
            uid: 1,
            callback_message: 0,
            version: NOTIFYICON_VERSION_4,
            exe_name: "__nonexistent_rune_uia_probe__.exe".into(),
            tooltip: "__nonexistent_rune_uia_probe_tooltip__".into(),
            icon: None,
            guid: None,
            is_visible: true,
            is_promoted: true,
            ..Default::default()
        };
        assert!(!try_invoke_tray_icon_uia_in_hosts(
            &probe_item,
            TrayClickKind::LeftClick,
            &[host],
        ));

        let post_invoke_apt = current_thread_explicit_com_apartment().expect(
            "STA must NOT be prematurely CoUninitialized by try_invoke_tray_icon_uia_in_hosts",
        );
        assert!(post_invoke_apt == APTTYPE_STA || post_invoke_apt == APTTYPE_MAINSTA);

        let first_raw = with_thread_tray_uia(|uia, cond| {
            let nested_raw =
                with_thread_tray_uia(|inner_uia, _| inner_uia.as_raw() as usize)
                    .expect("nested re-entrant with_thread_tray_uia must not panic");
            assert_eq!(nested_raw, uia.as_raw() as usize);

            let root = unsafe { uia.GetRootElement() }.expect("UIA GetRootElement #1");
            let self_el = unsafe { root.FindFirst(TreeScope_Element, cond) }
                .expect("UIA FindFirst #1 with cached TrueCondition");
            assert!(!self_el.as_raw().is_null());
            uia.as_raw() as usize
        })
        .expect("with_thread_tray_uia #1 must succeed");

        assert!(!try_invoke_tray_icon_uia_in_hosts(
            &probe_item,
            TrayClickKind::RightClick,
            &[host],
        ));
        let second_raw = with_thread_tray_uia(|uia, _| uia.as_raw() as usize)
            .expect("with_thread_tray_uia #2 must succeed");
        assert_eq!(second_raw, first_raw);

        // Intentionally omit `release_thread_tray_uia()` so natural thread exit exercises TLS
        // drop order (`cond -> uia -> _com`).
    })
    .join()
    .expect("short-lived thread TLS teardown of CachedTrayUia panicked");

    // 3. UI main-thread `OleInitialize` -> UIA scan -> `release_thread_tray_uia()` ->
    //    `OleUninitialize` sequence (mirroring `main.rs` `--snap` startup/exit order): must
    //    leave zero leaked STA reference count after `OleUninitialize()`.
    let host = mock_host.hwnd();
    let host_raw_ole = host.0 as isize;
    thread::spawn(move || {
        unsafe { OleInitialize(None).expect("OleInitialize") };
        let h = HWND(host_raw_ole as *mut c_void);
        let hints = query_explorer_live_uia_tray_hints_in_hosts(&[h]);
        assert!(!hints.is_empty());
        release_thread_tray_uia();
        unsafe { OleUninitialize() };
        assert_eq!(
            current_thread_explicit_com_apartment(),
            None,
            "release_thread_tray_uia() before OleUninitialize() must drop STA refcount cleanly to zero"
        );
    })
    .join()
    .expect("OleInitialize + release_thread_tray_uia sequence panicked");
}

#[test]
fn tls_tray_uia_survives_scoped_outer_com_guards_and_repeated_spawns_without_handle_leak() {
    use windows::Win32::System::Com::{APTTYPE_MAINSTA, APTTYPE_MTA, APTTYPE_STA};
    use windows::Win32::UI::Accessibility::TreeScope_Element;

    // 1. Scoped outer STA guard dropping early + re-entrant `release_thread_tray_uia()`.
    thread::spawn(|| {
        let raw_before = {
            let _outer_sta = ComGuard::init_sta();
            with_thread_tray_uia(|uia, _| uia.as_raw() as usize)
                .expect("init inside scoped outer STA")
        };
        let apt = current_thread_explicit_com_apartment()
            .expect("STA must stay alive after outer ComGuard::init_sta drops");
        assert!(apt == APTTYPE_STA || apt == APTTYPE_MAINSTA);

        with_thread_tray_uia(|uia, cond| {
            assert_eq!(uia.as_raw() as usize, raw_before);
            release_thread_tray_uia();
            assert!(
                current_thread_explicit_com_apartment().is_some(),
                "Rc<CachedTrayUia> must keep COM alive while active closure is still running"
            );
            let root = unsafe { uia.GetRootElement() }.expect("GetRootElement during release");
            let _ = unsafe { root.FindFirst(TreeScope_Element, cond) }
                .expect("FindFirst during release");
        })
        .expect("post-outer-STA with_thread_tray_uia");

        assert_eq!(
            current_thread_explicit_com_apartment(),
            None,
            "COM apartment must uninitialize cleanly once Rc<CachedTrayUia> drops"
        );
    })
    .join()
    .expect("scoped outer STA thread panicked");

    // 2. Scoped outer MTA guard dropping early (`RPC_E_CHANGED_MODE` retention path) while a
    //    sibling STA thread simultaneously holds a live `CachedTrayUia` across the MTA bounce.
    thread::spawn(|| {
        with_thread_tray_uia(|uia, cond| {
            let root = unsafe { uia.GetRootElement() }.expect("STA pre-MTA GetRootElement");
            let _ = unsafe { root.FindFirst(TreeScope_Element, cond) }
                .expect("STA pre-MTA FindFirst");
        })
        .expect("STA pre-MTA init");

        thread::spawn(|| {
            {
                let _outer_mta = ComGuard::init_mta();
                with_thread_tray_uia(|uia, cond| {
                    let root = unsafe { uia.GetRootElement() }.expect("MTA GetRootElement #1");
                    let _ = unsafe { root.FindFirst(TreeScope_Element, cond) }
                        .expect("MTA FindFirst #1");
                })
                .expect("init inside scoped outer MTA");
            }
            assert_eq!(
                current_thread_explicit_com_apartment(),
                Some(APTTYPE_MTA),
                "explicit MTA refcount must be retained after outer ComGuard::init_mta drops"
            );
            with_thread_tray_uia(|uia, cond| {
                let root = unsafe { uia.GetRootElement() }.expect("MTA GetRootElement #2");
                let _ = unsafe { root.FindFirst(TreeScope_Element, cond) }
                    .expect("MTA FindFirst #2");
            })
            .expect("second call after outer MTA guard dropped");

            release_thread_tray_uia();
            assert_eq!(
                current_thread_explicit_com_apartment(),
                None,
                "MTA refcount must drop to zero after release_thread_tray_uia"
            );
        })
        .join()
        .expect("scoped outer MTA thread panicked");

        with_thread_tray_uia(|uia, cond| {
            let root = unsafe { uia.GetRootElement() }.expect("STA post-MTA GetRootElement");
            let _ = unsafe { root.FindFirst(TreeScope_Element, cond) }
                .expect("STA post-MTA FindFirst");
        })
        .expect("STA CachedTrayUia must remain healthy after sibling MTA teardown");
        release_thread_tray_uia();
    })
    .join()
    .expect("outer STA across MTA bounce thread panicked");

    // 3. Repeated short-lived worker thread spawns executing REAL cross-thread
    //    `ElementFromHandle` + `FindAll(TreeScope_Descendants, true_cond)` (both with explicit
    //    `release_thread_tray_uia()` like `main.rs` tray-click workers and via natural TLS
    //    exit) must not leak GDI/USER/kernel handles.
    let _guard = LIVE_TRAY_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mock_host = MockNotifyIconUiaHost::spawn();
    let host_raw = mock_host.host_raw;
    let probe_item = TrayIconEntry {
        id: "test:uia-soak-probe".into(),
        hwnd: 0,
        uid: 1,
        callback_message: 0,
        version: NOTIFYICON_VERSION_4,
        exe_name: "__nonexistent_rune_uia_probe__.exe".into(),
        tooltip: "__nonexistent_rune_uia_probe_tooltip__".into(),
        icon: None,
        guid: None,
        is_visible: true,
        is_promoted: true,
        ..Default::default()
    };

    let run_worker = |explicit_release: bool| {
        let item = probe_item.clone();
        thread::spawn(move || {
            let host = HWND(host_raw as *mut c_void);
            assert!(!try_invoke_tray_icon_uia_in_hosts(
                &item,
                TrayClickKind::LeftClick,
                &[host],
            ));
            let hints = query_explorer_live_uia_tray_hints_in_hosts(&[host]);
            assert!(!hints.is_empty());
            if explicit_release {
                release_thread_tray_uia();
            }
        })
        .join()
        .expect("UIA soak worker thread join");
    };

    for i in 0..10 {
        run_worker(i % 2 == 0);
    }
    let before = crate::get_process_resource_snapshot();
    for _ in 0..30 {
        run_worker(true);
    }
    for _ in 0..30 {
        run_worker(false);
    }
    let after = crate::get_process_resource_snapshot();
    // Windows 11 `UIAutomationCore` / `msctf` can perform a single one-time lazy GDI cache
    // allocation (~6 objects) ~500 ms after first UIA query. If that one-time bump lands
    // inside the first 60-worker window, run a 30-worker steady-state confirmation batch and
    // require strictly `<= +2` delta across it so any true per-worker leak still fails hard.
    if after.gdi_objects > before.gdi_objects + 2 {
        assert!(
            after.gdi_objects <= before.gdi_objects + 12,
            "60 short-lived cross-thread UIA workers leaked GDI objects: before={}, after={}",
            before.gdi_objects,
            after.gdi_objects
        );
        for i in 0..30 {
            run_worker(i % 2 == 0);
        }
        let steady = crate::get_process_resource_snapshot();
        assert!(
            steady.gdi_objects <= after.gdi_objects + 2,
            "30 steady-state UIA workers continued leaking GDI objects: after60={}, after90={}",
            after.gdi_objects,
            steady.gdi_objects
        );
    }
    assert!(
        after.user_objects <= before.user_objects + 2,
        "60 short-lived cross-thread UIA workers leaked USER objects: before={}, after={}",
        before.user_objects,
        after.user_objects
    );
    assert!(
        after.kernel_handles <= before.kernel_handles + 8,
        "60 short-lived cross-thread UIA workers leaked kernel handles: before={}, after={}",
        before.kernel_handles,
        after.kernel_handles
    );
}

#[test]
fn win11_uia_element_classifier_and_primary_vs_overflow_status() {
    assert!(is_uia_tray_icon_element("notifyiconview", "notifyitem:0", "微信"));
    // Win11 25H2 `NotifyIconView` elements may carry AutomationId `"systemtrayicon*"`:
    // `notifyicon` / `notifyitem` MUST be accepted before the `systemtray.normalbutton` guard.
    assert!(is_uia_tray_icon_element(
        "systemtray.notifyiconview",
        "systemtrayicon",
        "Clash Verge"
    ));
    assert!(is_uia_tray_icon_element(
        "button",
        "notifyitemicon:guid:{dd8eb671-8d57-8ac2-9391-f1402b3ace47}",
        ""
    ));
    assert!(is_uia_tray_icon_element(
        "systemtray.normalbutton",
        "app-custom-id",
        "Clash Verge"
    ));
    assert!(!is_uia_tray_icon_element(
        "systemtray.normalbutton",
        "systemtrayicon",
        "网络"
    ));
    assert!(!is_uia_tray_icon_element(
        "systemtray.chevroniconview",
        "systemtrayicon",
        "显示隐藏的图标"
    ));
    assert!(!is_uia_tray_icon_element(
        "systemtray.normalbutton",
        "clockbutton",
        "18:30"
    ));
    assert!(!is_uia_tray_icon_element(
        "systemtray.normalbutton",
        "inputindicatorbutton",
        "中文"
    ));
    assert!(!is_uia_tray_icon_element(
        "systemtray.normalbutton",
        "showdesktop",
        "显示桌面"
    ));

    let hints = vec![
        ExplorerUiaTrayHint {
            auto_id_lower: "notifyitem:0".into(),
            name_lower: "微信".into(),
            in_primary_tray: true,
        },
        ExplorerUiaTrayHint {
            auto_id_lower: "notifyitem:2".into(),
            name_lower: "clash verge".into(),
            in_primary_tray: false,
        },
    ];
    assert_eq!(
        match_explorer_uia_hint_status(None, "微信", "Weixin", &hints),
        ExplorerUiaMatch::PrimaryTaskbar
    );
    assert_eq!(
        match_explorer_uia_hint_status(None, "Clash Verge", "clash-verge", &hints),
        ExplorerUiaMatch::OverflowOnly
    );
    assert_eq!(
        match_explorer_uia_hint_status(None, "Everything", "Everything", &hints),
        ExplorerUiaMatch::None
    );
}

/// Explorer answers size / position as two LRESULTs; collapsed icons answer `0xFFFFFFFF`.
#[test]
fn decode_explorer_rect_lresults_decodes_size_and_position() {
    let size = 24usize | (24usize << 16);
    let pos = 100usize | (200usize << 16);
    let rc = decode_explorer_rect_lresults(true, size, true, pos).unwrap();
    assert_eq!((rc.left, rc.top, rc.right, rc.bottom), (100, 200, 124, 224));
    // Negative (monitor left / above the primary) coordinates travel as i16.
    let pos_neg = 0xFFFBusize | (0xFFF6usize << 16);
    let rc = decode_explorer_rect_lresults(true, size, true, pos_neg).unwrap();
    assert_eq!((rc.left, rc.top, rc.right, rc.bottom), (-5, -10, 19, 14));
    assert_eq!(
        decode_explorer_rect_lresults(true, u32::MAX as usize, true, pos),
        None,
        "collapsed in overflow"
    );
    assert_eq!(decode_explorer_rect_lresults(false, size, true, pos), None);
    assert_eq!(decode_explorer_rect_lresults(true, 0, true, pos), None);
    assert_eq!(decode_explorer_rect_lresults(true, size, true, usize::MAX), None);
    assert_eq!(
        decode_explorer_rect_lresults(true, 12usize, true, pos),
        None,
        "zero height"
    );
}

/// Explorer reports the icon's glyph rect while the UIA element covers the whole button.
#[test]
fn tray_uia_rect_matches_glyph_against_button_bounds() {
    let glyph = RECT {
        left: 100,
        top: 300,
        right: 124,
        bottom: 324,
    };
    let button = RECT {
        left: 90,
        top: 290,
        right: 134,
        bottom: 334,
    };
    assert!(tray_uia_rect_matches(glyph, button));
    assert!(tray_uia_rect_matches(glyph, glyph));
    let neighbor = RECT {
        left: 140,
        top: 290,
        right: 184,
        bottom: 334,
    };
    assert!(!tray_uia_rect_matches(glyph, neighbor));
    let row_below = RECT {
        left: 100,
        top: 400,
        right: 124,
        bottom: 424,
    };
    assert!(!tray_uia_rect_matches(glyph, row_below));
}

#[test]
fn tray_overflow_uia_tunables_are_bounded() {
    assert_eq!(TRAY_UIA_OVERFLOW_WAIT_MS, 1_400);
    assert_eq!(TRAY_UIA_XAML_READY_WAIT_MS, 1_200);
    const { assert!(TRAY_UIA_OVERFLOW_FAST_POLL_MS < TRAY_UIA_OVERFLOW_POLL_MS) };
}

/// Order matching between the flyout's elements and our committed overflow entries, with the
/// realistic 2026-12-02 layouts observed live.
#[test]
fn overflow_anchor_order_match_locates_unlabelled_entry_between_its_anchors() {
    // Strict layout: two tooltip-less icons plus an unregistered app elsewhere must not stop
    // `xgTrayIcon` (whose registry row only knows its executable name) from being located
    // between its label anchors `Steam` and `网易UU远程`.
    let flyout: Vec<Option<&str>> = vec![
        None,                      // tooltip-less icon
        Some("vmware"),            // 没有正在运行的虚拟机
        Some("huorong"),
        None,                      // tooltip-less icon
        Some("gemini"),
        Some("popblock"),
        None,                      // 完美世界竞技平台 — not in our list
        Some("steam"),
        None,                      // <- Incredibuild Agent (xgTrayIcon's icon)
        Some("gameviewer"),        // 网易UU远程
        Some("wallpaper"),
    ];
    let named_strict: Vec<bool> = vec![false, true, true, false, true, true, false, true, true, true, true];
    let order: Vec<&str> = vec![
        "soda", "vmware", "huorong", "antigravity", "gemini", "popblock", "steam", "xgTrayIcon",
        "gameviewer", "wallpaper",
    ];
    assert_eq!(
        match_overflow_entry_by_anchors(&flyout, &named_strict, &order, "xgTrayIcon", true),
        Some(8),
        "exactly one unclaimed element between the Steam and GameViewer anchors"
    );
    // Already label-matched targets never reach order matching, and the pure function refuses
    // them too (an anchor cannot be inside its own gap).
    assert_eq!(
        match_overflow_entry_by_anchors(&flyout, &named_strict, &order, "steam", false),
        None
    );
    // Two unlabelled entries between the same anchors pair by order (weaker, still exact).
    let order2: Vec<&str> = vec!["steam", "xgTrayIcon", "argus", "gameviewer"];
    let flyout2: Vec<Option<&str>> = vec![Some("steam"), None, None, Some("gameviewer")];
    let named2: Vec<bool> = vec![true, true, true, true];
    assert_eq!(
        match_overflow_entry_by_anchors(&flyout2, &named2, &order2, "xgTrayIcon", true),
        Some(1)
    );
    assert_eq!(
        match_overflow_entry_by_anchors(&flyout2, &named2, &order2, "argus", true),
        Some(2)
    );
    // Count mismatch with TWO named unclaimed elements: ambiguous, refuse.
    let flyout3: Vec<Option<&str>> = vec![Some("steam"), None, None, None, Some("gameviewer")];
    let named3: Vec<bool> = vec![true, true, true, true, true];
    assert_eq!(
        match_overflow_entry_by_anchors(&flyout3, &named3, &order2, "xgTrayIcon", true),
        None
    );
    // Live 20:01 layout: `DeepSeek Harness` sits between Steam and GameViewer in OUR order
    // but has no element there (registered through our proxy only), leaving exactly one named
    // unclaimed element — the relaxed rule accepts it for a label-unknown target ...
    let flyout4: Vec<Option<&str>> = vec![Some("steam"), None, Some("gameviewer")];
    let named4: Vec<bool> = vec![true, true, true];
    let order4: Vec<&str> = vec!["steam", "deepseek", "xgTrayIcon", "gameviewer"];
    assert_eq!(
        match_overflow_entry_by_anchors(&flyout4, &named4, &order4, "xgTrayIcon", true),
        Some(1)
    );
    // ... but never for a target that HAS a usable label, nor when the single element is unnamed.
    assert_eq!(
        match_overflow_entry_by_anchors(&flyout4, &named4, &order4, "deepseek", false),
        None
    );
    let named5: Vec<bool> = vec![true, false, true];
    assert_eq!(
        match_overflow_entry_by_anchors(&flyout4, &named5, &order4, "xgTrayIcon", true),
        None
    );
    // An element inside the gap claimed by an entry outside it refuses to guess.
    let flyout6: Vec<Option<&str>> = vec![Some("steam"), Some("soda"), None, Some("gameviewer")];
    let named6: Vec<bool> = vec![true, true, true, true];
    assert_eq!(
        match_overflow_entry_by_anchors(&flyout6, &named6, &order, "xgTrayIcon", true),
        None
    );
    // Explorer's order disagreeing with ours (anchors inverted) refuses to guess.
    let flyout7: Vec<Option<&str>> = vec![Some("gameviewer"), None, Some("steam")];
    let named7: Vec<bool> = vec![true, true, true];
    assert_eq!(
        match_overflow_entry_by_anchors(&flyout7, &named7, &order2, "xgTrayIcon", true),
        None
    );
    // No anchor on one side refuses to guess.
    let flyout8: Vec<Option<&str>> = vec![None, Some("steam")];
    let named8: Vec<bool> = vec![true, true];
    assert_eq!(
        match_overflow_entry_by_anchors(&flyout8, &named8, &order2, "xgTrayIcon", true),
        None
    );
    assert_eq!(
        match_overflow_entry_by_anchors(&flyout, &named_strict, &order, "unknown-id", true),
        None
    );
}

/// The persisted label file is line based; multi-line / tab / backslash tooltips must survive
/// an escape -> unescape round trip unchanged.
#[test]
fn tray_label_file_roundtrips_multiline_tooltips() {
    let label = " 火绒安全软件\r\n版本号：6.0.13.2\tC:\\Apps\\\u{200e}x";
    assert_eq!(unescape_tray_label(&escape_tray_label(label)), label);
    assert_eq!(escape_tray_label("a\\b\nc\td"), "a\\\\b\\nc\\td");
    assert_eq!(unescape_tray_label("a\\\\b\\nc\\td"), "a\\b\nc\td");
    assert_eq!(unescape_tray_label("trailing\\"), "trailing\\");
    assert_eq!(unescape_tray_label("unknown\\q"), "unknown\\q");
    assert_eq!(normalized_exe_label_key(" E:\\Program Files (x86)\\IncrediBuild\\xgTrayIcon.exe "), "e:\\program files (x86)\\incredibuild\\xgtrayicon.exe");
}

#[test]
fn select_direct_tray_icon_matches_primary_taskbar_icon_by_rect_or_learned_label() {
    let item = TrayIconEntry {
        id: "guid:7820ae81-23e3-4229-82c1-e41cb67d5b9c".into(),
        hwnd: 0x2000,
        uid: 0x8001,
        exe_name: r"C:\Windows\UUS\amd64\MoNotificationUx.exe".into(),
        tooltip: "MoNotificationUx".into(),
        guid: Some("7820ae81-23e3-4229-82c1-e41cb67d5b9c".into()),
        is_visible: true,
        is_promoted: true,
        ..Default::default()
    };
    let icons = vec![
        UiaTrayIconMeta {
            auto_id: "NotifyItem:1".into(),
            raw_name: "Discord".into(),
            rect: Some(RECT {
                left: 1700,
                top: 1032,
                right: 1732,
                bottom: 1080,
            }),
        },
        UiaTrayIconMeta {
            auto_id: "NotifyItem:0".into(),
            raw_name: "Windows 更新 - 需要重启".into(),
            rect: Some(RECT {
                left: 1740,
                top: 1032,
                right: 1772,
                bottom: 1080,
            }),
        },
    ];
    let stem = uia_match_exe_stem(item.guid.as_deref(), &item.exe_name);

    // 1. Matches pinned taskbar element by Explorer rect even when tooltip is an exe stem placeholder.
    let expected_rc = RECT {
        left: 1744,
        top: 1044,
        right: 1768,
        bottom: 1068,
    };
    assert_eq!(
        select_direct_tray_icon_index(&icons, &item, stem, Some(expected_rc), None),
        Some(1)
    );

    // 2. Falls back to learned localized tooltip when rect probe is absent.
    assert_eq!(
        select_direct_tray_icon_index(
            &icons,
            &item,
            stem,
            None,
            Some("Windows 更新 - 需要重启")
        ),
        Some(1)
    );

    // 3. Returns None without guessing when neither rect nor localized label matches.
    assert_eq!(
        select_direct_tray_icon_index(&icons, &item, stem, None, None),
        None
    );
}

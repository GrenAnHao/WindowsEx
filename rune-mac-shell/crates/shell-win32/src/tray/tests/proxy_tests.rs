use super::*;

/// Regression: every tray app's UI thread blocks inside `Shell_NotifyIconW` until our proxy
/// answers `WM_COPYDATA`. While the tracker holds `TrayState` (registry / UIA / toolbar scans)
/// the proxy must queue the event and return immediately instead of stalling (or, as before,
/// deadlocking on a re-entrant lock and freezing apps opened from the MenuBar tray).
#[test]
fn tray_proxy_thread_never_blocks_shell_notify_icon_while_state_is_locked() {
    use windows::Win32::UI::Shell::{NIF_MESSAGE, NIF_TIP, NOTIFYICONDATAW, Shell_NotifyIconW};

    let _serial = LIVE_TRAY_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let state = Arc::new(Mutex::new(empty_tray_state_for_test()));
    let pending: Arc<Mutex<Vec<PendingProxyEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let proxy = TrayProxyThread::spawn(
        Arc::new(RwLock::new(TrayScreenRectMap::default())),
        Arc::new(RwLock::new(Vec::new())),
        32,
        Arc::clone(&pending),
        Arc::new(std::sync::atomic::AtomicBool::new(false)),
    )
    .expect("dedicated proxy thread must start");
    assert_ne!(
        unsafe { GetWindowThreadProcessId(proxy.hwnd(), None) },
        unsafe { GetCurrentThreadId() },
        "proxy window must live on its own thread"
    );
    unsafe {
        let _ = SetWindowPos(
            proxy.hwnd(),
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }

    unsafe extern "system" fn busy_owner_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }
    let hinstance = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let class_name = w!("RuneTrayProxyBusyOwner");
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(busy_owner_wnd_proc),
        hInstance: hinstance.into(),
        lpszClassName: class_name,
        ..Default::default()
    };
    let _ = unsafe { RegisterClassExW(&wc) };
    let owner = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name,
            w!("BusyOwner"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
    }
    .expect("owner window");
    let mut tip = [0u16; 128];
    for (i, ch) in "BusyProxy".encode_utf16().enumerate() {
        tip[i] = ch;
    }
    let nid = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: owner,
        uID: 7,
        uFlags: NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_USER + 0x66,
        szTip: tip,
        ..Default::default()
    };

    let busy_guard = state.lock().unwrap_or_else(|e| e.into_inner());
    let started = Instant::now();
    let added = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) };
    let elapsed = started.elapsed();
    assert!(added.as_bool(), "NIM_ADD must succeed while TrayState is busy");
    assert!(
        elapsed < Duration::from_millis(1000),
        "Shell_NotifyIconW must not wait for the busy tracker (took {elapsed:?})"
    );
    assert_eq!(pending.lock().unwrap().len(), 1, "event must be queued, not dropped");
    drop(busy_guard);

    let mut msg = MSG::default();
    let woke = unsafe {
        PeekMessageW(&mut msg, None, WM_TRAY_DRAIN_PROXY, WM_TRAY_DRAIN_PROXY, PM_REMOVE)
    };
    assert!(woke.as_bool(), "proxy must wake the tracker with WM_TRAY_DRAIN_PROXY");
    drain_pending_proxy_events(&state, &pending);
    assert!(pending.lock().unwrap().is_empty());
    assert!(
        state
            .lock()
            .unwrap()
            .proxy_items
            .values()
            .any(|r| r.entry.hwnd == owner.0 as isize && r.entry.uid == 7),
        "queued NIM_ADD must be merged once the tracker releases TrayState"
    );

    // Hard real-time contract: even when `TrayState` is unlocked, `WM_COPYDATA(NIM_DELETE)`
    // strictly enqueues into `pending` + wakes `WM_TRAY_DRAIN_PROXY` without locking `TrayState`.
    let deleted = unsafe { Shell_NotifyIconW(NIM_DELETE, &nid) };
    assert!(deleted.as_bool());
    assert_eq!(
        pending.lock().unwrap().len(),
        1,
        "NIM_DELETE must enqueue asynchronously without locking TrayState"
    );
    let woke_del = unsafe {
        PeekMessageW(&mut msg, None, WM_TRAY_DRAIN_PROXY, WM_TRAY_DRAIN_PROXY, PM_REMOVE)
    };
    assert!(
        woke_del.as_bool(),
        "NIM_DELETE must wake the tracker with WM_TRAY_DRAIN_PROXY"
    );
    drain_pending_proxy_events(&state, &pending);
    assert!(pending.lock().unwrap().is_empty());
    assert!(
        !state
            .lock()
            .unwrap()
            .proxy_items
            .values()
            .any(|r| r.entry.hwnd == owner.0 as isize && r.entry.uid == 7)
    );
    unsafe {
        let _ = DestroyWindow(owner);
    }
    proxy.shutdown();
}

/// `SHELLTRAYDATA` wire layout (signature + dwMessage + 32-bit NOTIFYICONDATA): every field at
/// its exact offset, `NIS_HIDDEN` state, the uTimeout/uVersion union read ONLY for
/// `NIM_SETVERSION`, and the 152-byte V1 structure (no state / version / guid) without
/// out-of-bounds reads.
#[test]
fn shelltraydata_wire_layout_parses_every_message_and_hidden_state() {
    fn put_u32(buf: &mut [u8], off: usize, v: u32) {
        buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
    }
    fn header(msg: u32, cb_size: u32, total: usize) -> Vec<u8> {
        let mut buf = vec![0u8; total];
        put_u32(&mut buf, 0, SHELL_TRAY_DATA_SIGNATURE);
        put_u32(&mut buf, 4, msg);
        put_u32(&mut buf, 8, cb_size);
        put_u32(&mut buf, 12, 0x0012_3456); // hWnd, 32-bit zero-extended
        put_u32(&mut buf, 16, 77); // uID
        buf
    }
    let flags = NIF_MESSAGE_FLAG | NIF_TIP_FLAG | NIF_STATE_FLAG | NIF_GUID_FLAG;
    let expected_guid = GUID::from_u128(0x11223344_5566_7788_99AA_BBCCDDEEFF00);

    // NIM_ADD carrying a balloon uTimeout of 10000 ms at the union offset: NOT a version.
    let mut buf = header(NIM_ADD.0, 956, 960);
    put_u32(&mut buf, 20, flags);
    put_u32(&mut buf, 24, QT_TRAY_CALLBACK_MSG);
    put_u32(&mut buf, 28, 0x0000_9999);
    for (i, ch) in "QQ\nOnline".encode_utf16().chain(Some(0)).enumerate() {
        let off = 32 + i * 2;
        buf[off..off + 2].copy_from_slice(&ch.to_le_bytes());
    }
    put_u32(&mut buf, 288, NIS_HIDDEN_FLAG);
    put_u32(&mut buf, 292, NIS_HIDDEN_FLAG);
    put_u32(&mut buf, 808, 10_000);
    buf[944..948].copy_from_slice(&expected_guid.data1.to_le_bytes());
    buf[948..950].copy_from_slice(&expected_guid.data2.to_le_bytes());
    buf[950..952].copy_from_slice(&expected_guid.data3.to_le_bytes());
    buf[952..960].copy_from_slice(&expected_guid.data4);

    let add = parse_shell_tray_copydata(&buf).expect("NIM_ADD parses");
    assert_eq!(add.dw_message, NIM_ADD.0);
    assert_eq!(add.cb_size, 956);
    assert_eq!(add.hwnd, 0x0012_3456);
    assert_eq!(add.uid, 77);
    assert_eq!(add.flags, flags);
    assert_eq!(add.callback_message, QT_TRAY_CALLBACK_MSG);
    assert_eq!(add.hicon, 0x0000_9999);
    assert_eq!(add.tooltip.as_deref(), Some("QQ · Online"));
    assert_eq!((add.dw_state, add.dw_state_mask), (Some(NIS_HIDDEN_FLAG), Some(NIS_HIDDEN_FLAG)));
    assert_eq!(add.version, None, "uTimeout on NIM_ADD must never be read as uVersion");
    assert_eq!(add.guid, Some(expected_guid));

    // NIM_MODIFY (NIF_ICON only): callback/tip fields are stale garbage and must be ignored
    // by consumers; the parser reports exactly what is on the wire.
    put_u32(&mut buf, 4, NIM_MODIFY.0);
    put_u32(&mut buf, 20, NIF_ICON_FLAG);
    put_u32(&mut buf, 28, 0x0000_ABCD);
    let modify = parse_shell_tray_copydata(&buf).expect("NIM_MODIFY parses");
    assert_eq!(modify.dw_message, NIM_MODIFY.0);
    assert_eq!(modify.flags, NIF_ICON_FLAG);
    assert_eq!(modify.hicon, 0x0000_ABCD);
    assert_eq!(modify.version, None);

    // NIM_SETVERSION: the ONLY message whose union offset is uVersion.
    put_u32(&mut buf, 4, NIM_SETVERSION.0);
    put_u32(&mut buf, 808, NOTIFYICON_VERSION_4);
    let set_ver = parse_shell_tray_copydata(&buf).expect("NIM_SETVERSION parses");
    assert_eq!(set_ver.version, Some(NOTIFYICON_VERSION_4));

    // V1 structure (NOTIFYICONDATAW V1 = 144 bytes, szTip[64]) => 152-byte payload.
    let mut v1 = header(NIM_ADD.0, 144, 152);
    put_u32(&mut v1, 20, NIF_MESSAGE_FLAG | NIF_TIP_FLAG);
    put_u32(&mut v1, 24, WM_USER + 7);
    put_u32(&mut v1, 28, 0x0000_0001);
    for (i, ch) in "V1".encode_utf16().chain(Some(0)).enumerate() {
        let off = 32 + i * 2;
        v1[off..off + 2].copy_from_slice(&ch.to_le_bytes());
    }
    let v1 = parse_shell_tray_copydata(&v1).expect("V1 payload parses");
    assert_eq!(v1.cb_size, 144);
    assert_eq!(v1.tooltip.as_deref(), Some("V1"));
    assert_eq!(v1.hicon, 1);
    assert_eq!((v1.dw_state, v1.dw_state_mask, v1.version, v1.guid), (None, None, None, None));
    // Truncated payloads never read out of bounds.
    assert!(parse_shell_tray_copydata(&[0u8; 31]).is_none());
}

#[test]
fn parse_notify_icon_rect_query_decodes_dwdata_3() {
    let expected_guid = GUID::from_u128(0xAABBCCDD_1122_3344_5566_778899AABBCC);

    // 1. Observed Windows 11 x64 wire packet (`cbData == 40`, `cbSize == 32`, `hwnd` at +16).
    let mut buf40 = vec![0u8; 40];
    buf40[0..4].copy_from_slice(&SHELL_TRAY_DATA_SIGNATURE.to_le_bytes());
    buf40[4..8].copy_from_slice(&2u32.to_le_bytes());
    buf40[8..12].copy_from_slice(&32u32.to_le_bytes());
    buf40[16..20].copy_from_slice(&0x000D_0C9Eu32.to_le_bytes());
    buf40[20..24].copy_from_slice(&42u32.to_le_bytes());
    buf40[24..28].copy_from_slice(&expected_guid.data1.to_le_bytes());
    buf40[28..30].copy_from_slice(&expected_guid.data2.to_le_bytes());
    buf40[30..32].copy_from_slice(&expected_guid.data3.to_le_bytes());
    buf40[32..40].copy_from_slice(&expected_guid.data4);

    let q40 = parse_notify_icon_rect_query(&buf40).expect("should decode 40-byte dwData == 3");
    assert_eq!(q40.message, 2);
    assert_eq!(q40.cb_size, 32);
    assert_eq!(q40.hwnd, 0x000D_0C9E);
    assert_eq!(q40.uid, 42);
    assert_eq!(q40.guid, Some(expected_guid));

    // 2. Legacy compact 36-byte wire packet (`cbSize == 28`, `hwnd` at +12).
    let mut buf36 = vec![0u8; 36];
    buf36[0..4].copy_from_slice(&SHELL_TRAY_DATA_SIGNATURE.to_le_bytes());
    buf36[4..8].copy_from_slice(&1u32.to_le_bytes());
    buf36[8..12].copy_from_slice(&28u32.to_le_bytes());
    buf36[12..16].copy_from_slice(&0x0005_0042u32.to_le_bytes());
    buf36[16..20].copy_from_slice(&123u32.to_le_bytes());
    buf36[20..24].copy_from_slice(&expected_guid.data1.to_le_bytes());
    buf36[24..26].copy_from_slice(&expected_guid.data2.to_le_bytes());
    buf36[26..28].copy_from_slice(&expected_guid.data3.to_le_bytes());
    buf36[28..36].copy_from_slice(&expected_guid.data4);

    let q36 = parse_notify_icon_rect_query(&buf36).expect("should decode 36-byte dwData == 3");
    assert_eq!(q36.message, 1);
    assert_eq!(q36.cb_size, 28);
    assert_eq!(q36.hwnd, 0x0005_0042);
    assert_eq!(q36.uid, 123);
    assert_eq!(q36.guid, Some(expected_guid));
}

#[test]
fn shell_tray_proxy_roundtrips_real_shell_notify_icon_and_forwards_left_and_right_clicks() {
    use std::collections::HashMap;
    use windows::Win32::UI::Shell::{
        NIF_GUID, NIF_MESSAGE, NIF_TIP, NOTIFYICONDATAW, NOTIFYICONDATAW_0,
        NOTIFYICONIDENTIFIER, Shell_NotifyIconGetRect, Shell_NotifyIconW,
    };

    let _serial = LIVE_TRAY_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    const TEST_CB_MSG: u32 = WM_USER + 0x55;
    let received_msgs = Arc::new(Mutex::new(Vec::<(usize, isize)>::new()));

    struct TrayTestCleanup {
        owner_hwnd: HWND,
        nid: Option<NOTIFYICONDATAW>,
    }
    impl Drop for TrayTestCleanup {
        fn drop(&mut self) {
            let _ = cancel_active_tray_popup_guard();
            if let Some(ref nid) = self.nid {
                unsafe {
                    let _ = Shell_NotifyIconW(NIM_DELETE, nid);
                }
            }
            if !self.owner_hwnd.0.is_null() {
                unsafe {
                    SetWindowLongPtrW(self.owner_hwnd, GWLP_USERDATA, 0);
                    let _ = DestroyWindow(self.owner_hwnd);
                }
            }
        }
    }

    unsafe extern "system" fn test_tray_owner_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == TEST_CB_MSG {
            let raw = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
            if raw != 0 {
                let log = unsafe { &*(raw as *const Mutex<Vec<(usize, isize)>>) };
                if let Ok(mut guard) = log.lock() {
                    guard.push((wparam.0, lparam.0));
                }
            }
            return LRESULT(0);
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    let tracker = TrayTracker::start_with_proxy(|_| {}, true, true, false)
        .expect("TrayTracker with live proxy should start");
    let proxy_hwnd = tracker
        .proxy_hwnd()
        .expect("proxy_hwnd must be created when enable_proxy=true");
    assert_ne!(proxy_hwnd, 0);

    let hinstance = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let class_name = w!("RuneTrayProxyTestOwner");
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(test_tray_owner_wnd_proc),
        hInstance: hinstance.into(),
        lpszClassName: class_name,
        ..Default::default()
    };
    let atom = unsafe { RegisterClassExW(&wc) };
    assert!(
        atom != 0
            || std::io::Error::last_os_error().raw_os_error()
                == Some(ERROR_CLASS_ALREADY_EXISTS.0 as i32)
    );

    let owner_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name,
            w!("TestOwner"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
    }
    .expect("CreateWindowExW for test tray owner");
    let mut cleanup = TrayTestCleanup {
        owner_hwnd,
        nid: None,
    };
    let msg_log_ptr = Arc::as_ptr(&received_msgs) as isize;
    unsafe {
        SetWindowLongPtrW(owner_hwnd, GWLP_USERDATA, msg_log_ptr);
    }

    let test_guid = GUID::from_u128(0x6D2E4F10_89AB_4CDE_9012_3456789ABCDE);
    let mut tip_buf = [0u16; 128];
    for (i, ch) in "ProxyRoundtrip".encode_utf16().enumerate() {
        tip_buf[i] = ch;
    }
    let mut nid = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: owner_hwnd,
        uID: 42,
        uFlags: NIF_MESSAGE | NIF_TIP | NIF_GUID,
        uCallbackMessage: TEST_CB_MSG,
        szTip: tip_buf,
        guidItem: test_guid,
        ..Default::default()
    };

    // `Shell_NotifyIconW` resolves `FindWindowW("Shell_TrayWnd")`, i.e. the TOPMOST window of
    // that class. While Explorer's real taskbar is alive (a dev machine without the shell
    // running) it periodically re-asserts its own topmost band position, so each call must
    // first re-assert the proxy exactly like the production `TRAY_PROXY_TOPMOST_TIMER_ID`
    // tick does — otherwise a call silently lands in Explorer's tray instead of the proxy.
    let proxy_hwnd_typed = HWND(proxy_hwnd as *mut c_void);
    let notify_via_proxy = |msg: windows::Win32::UI::Shell::NOTIFY_ICON_MESSAGE, nid: &NOTIFYICONDATAW| unsafe {
        let _ = reassert_tray_proxy_topmost(proxy_hwnd_typed);
        Shell_NotifyIconW(msg, nid)
    };
    let added = notify_via_proxy(NIM_ADD, &nid);
    assert!(added.as_bool(), "Shell_NotifyIconW(NIM_ADD) must succeed via proxy");
    cleanup.nid = Some(nid);

    nid.Anonymous = NOTIFYICONDATAW_0 {
        uVersion: NOTIFYICON_VERSION_4,
    };
    let set_ver = notify_via_proxy(NIM_SETVERSION, &nid);
    assert!(set_ver.as_bool(), "Shell_NotifyIconW(NIM_SETVERSION) must succeed");

    let mut found_entry = None;
    for _ in 0..40 {
        let snap = tracker.snapshot();
        if let Some(e) = snap
            .into_iter()
            .find(|e| e.hwnd == owner_hwnd.0 as isize && e.uid == 42)
        {
            let ready = e.version == NOTIFYICON_VERSION_4;
            found_entry = Some(e);
            if ready {
                break;
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
    let entry = found_entry.expect("proxy snapshot must include live Shell_NotifyIconW entry");
    assert_eq!(entry.callback_message, TEST_CB_MSG);
    assert_eq!(entry.version, NOTIFYICON_VERSION_4);
    assert_eq!(entry.tooltip, "ProxyRoundtrip");
    assert_eq!(entry.guid, Some("6d2e4f10-89ab-4cde-9012-3456789abcde".to_string()));

    // Mirror screen rect and verify real `Shell_NotifyIconGetRect` (`dwData == 3`).
    let mut items_map = HashMap::new();
    items_map.insert(entry.id.clone(), ScreenRectPx::new(1500, 2, 1524, 24));
    tracker.update_screen_rects(TrayScreenRectMap {
        items: items_map,
        chevron: None,
    });
    let ident = NOTIFYICONIDENTIFIER {
        cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
        hWnd: owner_hwnd,
        uID: 42,
        guidItem: test_guid,
    };
    let _ = reassert_tray_proxy_topmost(proxy_hwnd_typed);
    let got_rect = unsafe { Shell_NotifyIconGetRect(&ident) }
        .expect("Shell_NotifyIconGetRect should succeed via dwData == 3 proxy");
    assert_eq!((got_rect.left, got_rect.top, got_rect.right, got_rect.bottom), (1500, 2, 1524, 24));

    // LeftClick + RightClick forwarding into test owner WndProc.
    let left_res = forward_tray_click_at(&entry, TrayClickKind::LeftClick, (1512, 13))
        .expect("LeftClick should succeed");
    assert_eq!(left_res, TrayClickOutcome::Delivered);
    let right_res = forward_tray_click_at(&entry, TrayClickKind::RightClick, (1512, 13))
        .expect("RightClick should succeed");
    assert_eq!(right_res, TrayClickOutcome::Delivered);

    let mut msg = MSG::default();
    unsafe {
        while PeekMessageW(&mut msg, Some(owner_hwnd), 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    let msgs = received_msgs.lock().unwrap().clone();
    let expected_xy = (((13i16 as u16 as u32) << 16) | (1512i16 as u16 as u32)) as usize;
    let expected_v4_select = (((42u32) << 16) | (NIN_SELECT & 0xFFFF)) as isize;
    let expected_v4_rbuttonup = (((42u32) << 16) | (WM_RBUTTONUP & 0xFFFF)) as isize;
    let expected_v4_contextmenu = (((42u32) << 16) | (WM_CONTEXTMENU & 0xFFFF)) as isize;
    assert!(
        msgs.contains(&(expected_xy, expected_v4_select)),
        "LeftClick must deliver V4 NIN_SELECT with packed (1512,13); got {msgs:x?}"
    );
    assert!(
        msgs.contains(&(expected_xy, expected_v4_rbuttonup))
            && msgs.contains(&(expected_xy, expected_v4_contextmenu)),
        "RightClick must deliver V4 WM_RBUTTONUP + WM_CONTEXTMENU; got {msgs:x?}"
    );

    let deleted = notify_via_proxy(NIM_DELETE, &nid);
    assert!(deleted.as_bool(), "Shell_NotifyIconW(NIM_DELETE) must remove icon");
    cleanup.nid = None;
    // The proxy applies the delete synchronously only when the tracker thread is idle; while a
    // periodic refresh holds the tray state the event is queued and drained FIFO afterwards, so
    // poll for the snapshot to settle exactly like the appearance check above.
    let mut still_listed = true;
    for _ in 0..60 {
        still_listed = tracker
            .snapshot()
            .iter()
            .any(|e| e.hwnd == owner_hwnd.0 as isize && e.uid == 42);
        if !still_listed {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        !still_listed,
        "deleted icon must disappear from snapshot"
    );

    drop(cleanup);
    drop(tracker);
}

#[test]
fn high_bit_hwnd_32bit_nid_zero_extends_without_sign_corruption() {
    // Construct a 36-byte 32-bit NOTIFYICONIDENTIFIER rect query (`dwData == 3`, `cbSize = 28`)
    // with bit 31 set in `hWnd` (`0x8448_0E10`).
    let mut rect_buf = vec![0u8; 36];
    rect_buf[0..4].copy_from_slice(&SHELL_TRAY_DATA_SIGNATURE.to_le_bytes());
    rect_buf[4..8].copy_from_slice(&1u32.to_le_bytes());
    rect_buf[8..12].copy_from_slice(&28u32.to_le_bytes());
    rect_buf[12..16].copy_from_slice(&0x8448_0E10u32.to_le_bytes());
    rect_buf[16..20].copy_from_slice(&7u32.to_le_bytes());
    let parsed = parse_notify_icon_rect_query(&rect_buf).expect("parse 32-bit rect query");
    assert_eq!(parsed.hwnd, 0x8448_0E10_usize as isize);
    assert!(
        parsed.hwnd > 0,
        "32-bit HWND with bit 31 set must NOT sign-extend negative"
    );
    assert_eq!(parsed.uid, 7);
    assert!(parsed.guid.is_none());

    // Single-icon HWND fallback in `lookup_proxy_screen_rect` resolves even if `uid` differs.
    let ids = Arc::new(RwLock::new(vec![ProxyRectIdentity {
        id: format!("hwnd:{:#x}:uid:1", parsed.hwnd),
        hwnd: parsed.hwnd,
        uid: 1,
        guid: None,
        ..Default::default()
    }]));
    let mut map = TrayScreenRectMap::default();
    let expected_rect = ScreenRectPx::new(2200, 0, 2236, 42);
    map.items.insert(
        format!("hwnd:{:#x}:uid:1", parsed.hwnd),
        expected_rect,
    );
    let rects = Arc::new(RwLock::new(map));
    assert_eq!(
        lookup_proxy_screen_rect(&ids, &rects, &parsed),
        Some(expected_rect)
    );
}

#[test]
fn lookup_proxy_rect_exe_fallback_and_unbound_dead_process_pruning() {
    let _serial = LIVE_TRAY_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let cur_exe = std::env::current_exe().expect("current_exe");
    let exe_key = normalize_path_key(&cur_exe);
    assert!(!exe_key.is_empty());

    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let live_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("STATIC"),
            w!(""),
            WS_POPUP,
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(hinst.into()),
            None,
        )
    }
    .expect("create message-only window");

    // 1. `NotifyIconSettings` entry had `hwnd == 0`, while the live app calls
    //    `Shell_NotifyIconGetRect` with its real `live_hwnd` during hover `PtInRect` check:
    let ids = Arc::new(RwLock::new(vec![ProxyRectIdentity {
        id: "nis:unbound-exe-test".into(),
        hwnd: 0,
        uid: 0,
        guid: None,
        exe_key,
        pid: 0,
    }]));
    let expected_rect = ScreenRectPx::new(1980, 0, 2016, 42);
    let mut rect_map = TrayScreenRectMap::default();
    rect_map
        .items
        .insert("nis:unbound-exe-test".into(), expected_rect);
    let rects = Arc::new(RwLock::new(rect_map));
    let query = ParsedNotifyIconRectQuery {
        message: 1,
        cb_size: 32,
        hwnd: live_hwnd.0 as isize,
        uid: 88,
        guid: None,
    };
    assert_eq!(
        lookup_proxy_screen_rect(&ids, &rects, &query),
        Some(expected_rect),
        "lookup_proxy_screen_rect must match unbound NIS entry by caller HWND executable path"
    );
    assert_eq!(
        lookup_learned_rect_query_owner("nis:unbound-exe-test"),
        Some((live_hwnd.0 as isize, 88)),
        "Shell_NotifyIconGetRect fallback must record caller (hwnd, uid) for unbound NIS entry"
    );
    assert_eq!(
        OwnedHandle::query_pid_from_tid(unsafe { GetCurrentThreadId() }),
        unsafe { GetCurrentProcessId() },
        "query_pid_from_tid must resolve live thread's owning PID for EVENT_OBJECT_DESTROY"
    );

    unsafe {
        let _ = DestroyWindow(live_hwnd);
    }

    // 2. Unbound (`hwnd == 0`) entry in `proxy_items` / `com_items` whose executable has exited
    //    must be pruned immediately by `rebuild_and_commit`!
    let ghost_entry = TrayIconEntry {
        id: "guid:11111111-2222-3333-4444-555555555555".into(),
        hwnd: 0,
        uid: 0,
        callback_message: 0,
        version: 0,
        exe_name: r"C:\NonExistentDir\ghost_closed_tray_app_987654.exe".into(),
        tooltip: "Closed Ghost App".into(),
        icon: None,
        guid: Some("11111111-2222-3333-4444-555555555555".into()),
        is_visible: true,
        is_promoted: true,
        ..Default::default()
    };
    let mut proxy_items = HashMap::new();
    proxy_items.insert(
        ghost_entry.id.clone(),
        ProxyTrayRecord {
            entry: ghost_entry.clone(),
            explorer_synced: false,
            explorer_missing_ticks: 0,
        },
    );
    let mut state = TrayState {
        tap_items: HashMap::new(),
        tap_order: Vec::new(),
        tap_visuals: HashMap::new(),
        tap_active: false,
        proxy_items,
        proxy_order: vec![ghost_entry.id.clone()],
        proxy_visuals: HashMap::new(),
        com_items: HashMap::new(),
        com_order: Vec::new(),
        deleted_identities: HashSet::new(),
        toolbar_scanner: TrayScanner::new(32),
        png_cache: HashMap::new(),
        path_icon_cache: HashMap::new(),
        cached_nis_items: Vec::new(),
        cached_ui_order_by_identity: HashMap::new(),
        cached_promoted_by_identity: HashMap::new(),
        cached_uia_hints: Vec::new(),
        cached_show_all_tray_icons: false,
        local_order_hints: HashMap::new(),
        pending_local_override: Arc::new(Mutex::new(None)),
        pending_blink_clears: Arc::new(Mutex::new(Vec::new())),
        known_nis_exes: HashSet::new(),
        last_live_nis_exes: HashSet::new(),
        last_live_nis_pids: HashSet::new(),
        nis_pids_by_id: HashMap::new(),
        tracked_pids_by_id: HashMap::new(),
        nis_initialized: true,
        nis_explorer_reachable: false,
        liveness_tick_counter: 0,
        strict_live_only: true,
        initial_summary_logged: true,
        last_logged_membership: Vec::new(),
        icon_target_px: 32,
        nis_explorer_verified_ids: HashSet::new(),
        hermetic_nis_cache: true,
        shared_snapshot: Arc::new(RwLock::new(vec![ghost_entry])),
        proxy_identities: Arc::new(RwLock::new(Vec::new())),
        on_change: Arc::new(|_| {}),
    };
    let committed = state
        .rebuild_and_commit(false, false, false)
        .expect("dead unbound proxy entry must emit updated snapshot");
    assert!(
        committed.is_empty(),
        "dead unbound (hwnd == 0) tray entry must be pruned immediately when its exe is no longer running"
    );
}

#[test]
fn tray_proxy_wnd_proc_survives_reentrant_destroy_and_callback_panic_without_uaf() {
    use std::sync::atomic::AtomicUsize;
    use windows::Win32::UI::Shell::{
        NIF_GUID, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
        Shell_NotifyIconW,
    };

    struct DropCanary(Arc<AtomicUsize>);
    impl Drop for DropCanary {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::AcqRel);
        }
    }

    let _serial = LIVE_TRAY_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _ = cancel_active_tray_popup_guard();

    // 1. Re-entrant `WM_CLOSE` (`DestroyWindow` -> `WM_NCDESTROY`) while an outer `WM_COPYDATA`
    //    stack frame holds `borrow_tray_proxy_data(hwnd)` must NOT UAF or double-free.
    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let cls = w!("RuneTrayProxyDataSafetyTestCls");
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(tray_proxy_wnd_proc),
        hInstance: hinst.into(),
        lpszClassName: cls,
        ..Default::default()
    };
    unsafe {
        let _ = RegisterClassExW(&wc);
    }
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            cls,
            w!("TrayProxyDataSafety"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .expect("CreateWindowExW(TrayProxyDataSafety)")
    };

    let pending_queue = Arc::new(Mutex::new(Vec::new()));
    let data = Arc::new(TrayProxyWindowData {
        screen_rects: Arc::new(RwLock::new(TrayScreenRectMap::default())),
        proxy_identities: Arc::new(RwLock::new(Vec::new())),
        icon_target_px: 32,
        pending: Arc::clone(&pending_queue),
        tracker_tid: 0,
        tap_active: Arc::new(std::sync::atomic::AtomicBool::new(false)),
    });
    unsafe {
        store_tray_proxy_data(hwnd, data);
    }

    let outer_data = unsafe { borrow_tray_proxy_data(hwnd) }.expect("live proxy data");
    unsafe {
        let _ = tray_proxy_wnd_proc(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
        assert!(borrow_tray_proxy_data(hwnd).is_none());
        destroy_tray_proxy_hwnd(hwnd);
    }
    assert!(!unsafe { IsWindow(Some(hwnd)) }.as_bool());
    assert_eq!(
        Arc::strong_count(&pending_queue),
        2,
        "TrayProxyWindowData must stay alive while outer stack frame holds Arc"
    );
    assert_eq!(outer_data.icon_target_px, 32);
    drop(outer_data);
    assert_eq!(
        Arc::strong_count(&pending_queue),
        1,
        "TrayProxyWindowData must drop exactly once after outer Arc releases"
    );

    // 2. Panicking `on_change` inside live `tray_proxy_wnd_proc` (`WM_COPYDATA`) must be caught
    //    at the `extern "system" fn` boundary without aborting the process.
    let panic_hits = Arc::new(AtomicUsize::new(0));
    let panic_hits_cb = Arc::clone(&panic_hits);
    let panic_drops = Arc::new(AtomicUsize::new(0));
    let panic_canary = DropCanary(Arc::clone(&panic_drops));
    let tracker = TrayTracker::start_with_proxy(
        move |_| {
            let _ = &panic_canary;
            if panic_hits_cb.fetch_add(1, Ordering::AcqRel) >= 1 {
                panic!("synthetic tray on_change panic across WM_COPYDATA FFI");
            }
        },
        true,
        true,
        false,
    )
    .expect("TrayTracker with panicking callback should start");

    let owner_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("TrayPanicTestOwner"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .expect("CreateWindowExW(TrayPanicTestOwner)")
    };
    let mut tip = [0u16; 128];
    for (i, ch) in "TrayPanicGuard".encode_utf16().enumerate() {
        tip[i] = ch;
    }
    let nid = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: owner_hwnd,
        uID: 99,
        uFlags: NIF_MESSAGE | NIF_TIP | NIF_GUID,
        uCallbackMessage: WM_USER + 0x66,
        szTip: tip,
        guidItem: GUID::from_u128(0x91A2B3C4_D5E6_4789_A012_3456789ABCDE),
        ..Default::default()
    };
    let proxy_hwnd_typed = HWND(tracker.proxy_hwnd().expect("proxy hwnd") as *mut c_void);
    let hits_before_add = panic_hits.load(Ordering::Acquire);
    unsafe {
        let _ = reassert_tray_proxy_topmost(proxy_hwnd_typed);
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
    }
    for _ in 0..40 {
        if panic_hits.load(Ordering::Acquire) > hits_before_add {
            break;
        }
        thread::sleep(Duration::from_millis(15));
    }
    let hits_before_del = panic_hits.load(Ordering::Acquire);
    unsafe {
        let _ = reassert_tray_proxy_topmost(proxy_hwnd_typed);
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
    for _ in 0..40 {
        if panic_hits.load(Ordering::Acquire) > hits_before_del {
            break;
        }
        thread::sleep(Duration::from_millis(15));
    }
    unsafe {
        let _ = DestroyWindow(owner_hwnd);
    }
    assert!(panic_hits.load(Ordering::Acquire) >= 2);
    drop(tracker);
    assert_eq!(
        panic_drops.load(Ordering::Acquire),
        1,
        "TrayTracker must drop its callback state cleanly even after WM_COPYDATA callback panics"
    );
}

#[test]
fn proxy_explorer_sync_state_machine_never_prunes_live_hwnd_on_hidden_explorer_misses() {
    // 1. Live `hwnd != 0` proxy icon MUST NEVER be pruned solely because hidden Win11
    //    `Shell_TrayWnd` returned `NotRegistered` (`GetScreenRectFromXamlElement == 0`).
    let mut live_rec = ProxyTrayRecord {
        entry: TrayIconEntry {
            id: "hwnd:0x100:uid:1".into(),
            hwnd: 0x100,
            uid: 1,
            callback_message: WM_USER + 1,
            version: 0,
            exe_name: r"C:\Apps\Demo.exe".into(),
            tooltip: "Demo".into(),
            icon: None,
            guid: None,
            is_visible: true,
            is_promoted: false,
            ..Default::default()
        },
        explorer_synced: false,
        explorer_missing_ticks: 0,
    };
    assert!(!update_proxy_explorer_sync_state(&mut live_rec, true, true, true));
    assert!(live_rec.explorer_synced);
    for _ in 0..5 {
        assert!(!update_proxy_explorer_sync_state(&mut live_rec, true, false, true));
        assert_eq!(live_rec.explorer_missing_ticks, 0);
        assert!(!should_prune_proxy_record(&live_rec, true, false));
    }
    // Once `!IsWindow(hwnd)` (window destroyed), prune immediately.
    assert!(should_prune_proxy_record(&live_rec, false, false));

    // 2. Unbound `hwnd == 0` record synced in Explorer still prunes after 2 consecutive misses.
    let mut unbound_rec = ProxyTrayRecord {
        entry: TrayIconEntry {
            id: "guid:11111111-2222-3333-4444-555555555555".into(),
            hwnd: 0,
            uid: 0,
            callback_message: 0,
            version: 0,
            exe_name: r"C:\Apps\Unbound.exe".into(),
            tooltip: "Unbound".into(),
            icon: None,
            guid: Some("11111111-2222-3333-4444-555555555555".into()),
            is_visible: true,
            is_promoted: false,
            ..Default::default()
        },
        explorer_synced: false,
        explorer_missing_ticks: 0,
    };
    assert!(!update_proxy_explorer_sync_state(&mut unbound_rec, true, false, false));
    assert!(!unbound_rec.explorer_synced);
    assert!(!update_proxy_explorer_sync_state(&mut unbound_rec, true, true, false));
    assert!(unbound_rec.explorer_synced);
    assert!(!update_proxy_explorer_sync_state(&mut unbound_rec, true, false, false));
    assert_eq!(unbound_rec.explorer_missing_ticks, 1);
    assert!(!update_proxy_explorer_sync_state(&mut unbound_rec, false, false, false));
    assert_eq!(unbound_rec.explorer_missing_ticks, 0);

    unbound_rec.entry.is_visible = false;
    assert!(!update_proxy_explorer_sync_state(&mut unbound_rec, true, false, false));
    assert_eq!(unbound_rec.explorer_missing_ticks, 0);

    unbound_rec.entry.is_visible = true;
    assert!(!update_proxy_explorer_sync_state(&mut unbound_rec, true, false, false));
    assert_eq!(unbound_rec.explorer_missing_ticks, 1);
    assert!(update_proxy_explorer_sync_state(&mut unbound_rec, true, false, false));
    assert_eq!(unbound_rec.explorer_missing_ticks, 2);
    assert!(should_prune_proxy_record(&unbound_rec, false, false));
}

#[test]
fn proxy_broadcast_rehide_hook_invokes_rehide_only_when_taskbars_hidden() {
    let mut called = 0usize;
    assert!(!rehide_taskbars_after_proxy_broadcast_with(false, || {
        called += 1;
    }));
    assert_eq!(called, 0, "must not rehide taskbars when --keep-taskbar is active");

    assert!(rehide_taskbars_after_proxy_broadcast_with(true, || {
        called += 1;
    }));
    assert_eq!(
        called, 1,
        "must invoke rehide_visible_taskbars after TaskbarCreated broadcast when taskbars are hidden"
    );
}

#[test]
fn taskbar_created_filter_copydata_timeouts_and_self_write_debounce_rules() {
    // TaskbarCreated filter skips self, explorer, and lively*, allows real tray apps.
    assert!(should_skip_taskbar_created_target(0, 100, 200, ""));
    assert!(should_skip_taskbar_created_target(100, 100, 200, "shell-app.exe"));
    assert!(should_skip_taskbar_created_target(200, 100, 200, "explorer.exe"));
    assert!(should_skip_taskbar_created_target(201, 100, 200, "explorer.exe"));
    assert!(should_skip_taskbar_created_target(300, 100, 200, "lively.exe"));
    assert!(should_skip_taskbar_created_target(301, 100, 200, "livelywpf.exe"));
    assert!(!should_skip_taskbar_created_target(400, 100, 200, "wallpaper64.exe"));
    assert!(!should_skip_taskbar_created_target(401, 100, 200, "sodamusic.exe"));

    // COPYDATA forwarding timeouts (hard real-time bounds: never 200ms/1000ms stalls).
    assert_eq!(explorer_copydata_timeout_ms(COPYDATA_APPBAR), 100);
    assert_eq!(explorer_copydata_timeout_ms(COPYDATA_TRAY_NOTIFY), 40);
    assert_eq!(explorer_copydata_timeout_ms(COPYDATA_TRAY_GET_RECT), 40);
    assert_eq!(explorer_tray_notify_timeout_ms(NIM_DELETE.0, false), 0);
    assert_eq!(explorer_tray_notify_timeout_ms(NIM_ADD.0, false), 0);
    assert_eq!(explorer_tray_notify_timeout_ms(NIM_DELETE.0, true), 15);
    assert_eq!(explorer_tray_notify_timeout_ms(NIM_ADD.0, true), 40);

    // Self-write registry debounce window (250 ms).
    assert_eq!(remaining_self_write_debounce_ms(0, 1000, SELF_REGISTRY_WRITE_DEBOUNCE_MS), 0);
    assert_eq!(
        remaining_self_write_debounce_ms(1000, 1000, SELF_REGISTRY_WRITE_DEBOUNCE_MS),
        250
    );
    assert_eq!(
        remaining_self_write_debounce_ms(1000, 1180, SELF_REGISTRY_WRITE_DEBOUNCE_MS),
        70
    );
    assert_eq!(
        remaining_self_write_debounce_ms(1000, 1250, SELF_REGISTRY_WRITE_DEBOUNCE_MS),
        0
    );
    assert_eq!(
        remaining_self_write_debounce_ms(1000, 1500, SELF_REGISTRY_WRITE_DEBOUNCE_MS),
        0
    );
}

#[test]
fn should_enable_tray_proxy_is_orthogonal_for_overlay_tap_and_standalone_modes() {
    // Overlay mode (explorer Shell_TrayWnd alive): NEVER create a competing Shell_TrayWnd proxy.
    assert!(!should_enable_tray_proxy(TrayProxyMode::Persistent, true, false));
    assert!(!should_enable_tray_proxy(TrayProxyMode::Persistent, true, true));
    assert!(!should_enable_tray_proxy(TrayProxyMode::OnDemand, true, false));

    // Read-only tray_tap.dll enabled: NEVER register a competing Shell_TrayWnd proxy.
    assert!(!should_enable_tray_proxy(TrayProxyMode::Persistent, false, true));

    // Standalone shell mode (no Explorer tray host, no tray_tap): Persistent enables proxy, OnDemand defers.
    assert!(should_enable_tray_proxy(TrayProxyMode::Persistent, false, false));
    assert!(!should_enable_tray_proxy(TrayProxyMode::OnDemand, false, false));
}

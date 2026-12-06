
fn empty_tray_state_for_test() -> TrayState {
    TrayState {
        tap_items: HashMap::new(),
        tap_order: Vec::new(),
        tap_visuals: HashMap::new(),
        tap_active: false,
        proxy_items: HashMap::new(),
        proxy_order: Vec::new(),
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
        nis_initialized: true,
        nis_explorer_reachable: false,
        liveness_tick_counter: 0,
        strict_live_only: true,
        initial_summary_logged: true,
        last_logged_membership: Vec::new(),
        icon_target_px: 32,
        nis_explorer_verified_ids: HashSet::new(),
        hermetic_nis_cache: true,
        shared_snapshot: Arc::new(RwLock::new(Vec::new())),
        proxy_identities: Arc::new(RwLock::new(Vec::new())),
        on_change: Arc::new(|_| {}),
    }
}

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
        Arc::clone(&state),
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

    // Idle tracker: the fast path applies synchronously (NIM_DELETE visible immediately).
    let deleted = unsafe { Shell_NotifyIconW(NIM_DELETE, &nid) };
    assert!(deleted.as_bool());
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

fn sample_entry(version: u32, callback_message: u32) -> TrayIconEntry {
    TrayIconEntry {
        id: "test:1".into(),
        hwnd: 0x1234,
        uid: 42,
        callback_message,
        version,
        exe_name: "steam.exe".into(),
        tooltip: "Steam".into(),
        icon: None,
        guid: None,
        is_visible: true,
        is_promoted: false,
        ..Default::default()
    }
}

#[test]
fn known_folder_notify_icon_path_resolution() {
    let clash = resolve_notify_icon_exe_path(
        r"{6D809377-6AF0-444B-8957-A3773F02200E}\Clash Verge\clash-verge.exe",
    );
    let clash_lower = clash.to_string_lossy().to_lowercase();
    assert!(clash_lower.ends_with(r"\clash verge\clash-verge.exe"));
    assert!(clash_lower.contains("program files"));

    let x86 = resolve_notify_icon_exe_path(
        r"{7C5A40EF-A0FB-4BFC-874A-C0F2E0B9FA8E}\Steam\steam.exe",
    );
    let x86_lower = x86.to_string_lossy().to_lowercase();
    assert!(x86_lower.ends_with(r"\steam\steam.exe"));

    let sys32 = resolve_notify_icon_exe_path(
        r"{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\SecurityHealthSystray.exe",
    );
    assert!(
        sys32
            .to_string_lossy()
            .to_lowercase()
            .ends_with(r"\system32\securityhealthsystray.exe")
    );

    let win = resolve_notify_icon_exe_path(
        r"{F38BF404-1D43-42F2-9305-67DE0B28FC23}\explorer.exe",
    );
    assert!(
        win.to_string_lossy()
            .to_lowercase()
            .ends_with(r"\windows\explorer.exe")
    );

    let direct = resolve_notify_icon_exe_path(r"C:\Tools\Everything\Everything.exe");
    assert_eq!(direct, PathBuf::from(r"C:\Tools\Everything\Everything.exe"));
}

#[test]
fn wic_png_encode_and_decode_icon_snapshot_roundtrip() {
    // 2x2 RGBA test icon: opaque coral, 50% translucent sky-blue, opaque green, transparent
    let straight_rgba: [u8; 16] = [
        240, 80, 40, 255, //
        40, 140, 255, 128, //
        50, 215, 75, 255, //
        0, 0, 0, 0,
    ];

    let png_bytes =
        encode_rgba_png_wic(2, 2, &straight_rgba).expect("WIC PNG encode should succeed");
    assert!(png_bytes.starts_with(PNG_MAGIC));

    let decoded =
        decode_png_bytes_wic(&png_bytes).expect("WIC PNG IconSnapshot decode should succeed");
    assert_eq!(decoded.width, 2);
    assert_eq!(decoded.height, 2);
    assert_eq!(decoded.pixels.len(), 16);

    // Pixel 0: opaque (240, 80, 40, 255)
    assert_eq!(&decoded.pixels[0..4], &[240, 80, 40, 255]);
    // Pixel 1: premultiplied ~50% alpha -> r~20, g~70, b~128, a=128
    assert!((decoded.pixels[4] as i16 - 20).abs() <= 1);
    assert!((decoded.pixels[5] as i16 - 70).abs() <= 1);
    assert!((decoded.pixels[6] as i16 - 128).abs() <= 1);
    assert_eq!(decoded.pixels[7], 128);
    // Pixel 2: opaque green
    assert_eq!(&decoded.pixels[8..12], &[50, 215, 75, 255]);
    // Pixel 3: transparent
    assert_eq!(&decoded.pixels[12..16], &[0, 0, 0, 0]);

    // Unpremultiplying for Rune's `Pixels::set` recovers straight RGBA without dark fringes
    let roundtrip_straight = decoded.to_straight_rgba();
    assert_eq!(&roundtrip_straight[0..4], &[240, 80, 40, 255]);
    assert!((roundtrip_straight[4] as i16 - 40).abs() <= 2);
    assert!((roundtrip_straight[5] as i16 - 140).abs() <= 2);
    assert!((roundtrip_straight[6] as i16 - 255).abs() <= 2);
    assert_eq!(roundtrip_straight[7], 128);
    assert_eq!(&roundtrip_straight[12..16], &[0, 0, 0, 0]);

    // Non-PNG bytes cleanly error
    assert!(decode_png_bytes_wic(b"not-a-png").is_err());
}

#[test]
fn tray_helper_window_classifier_maps_tao_and_native_classes() {
    assert_eq!(
        classify_tray_helper_window("tray_icon_window", true, false, 0, 0),
        Some((100, TAO_TRAY_CALLBACK_MSG))
    );
    assert_eq!(
        classify_tray_helper_window("tao_event_loop", true, false, 0, 0),
        Some((88, TAO_TRAY_CALLBACK_MSG))
    );
    assert_eq!(
        classify_tray_helper_window("Electron_SystemTrayWindow", false, false, 0, 0),
        Some((98, ELECTRON_TRAY_CALLBACK_MSG))
    );
    assert_eq!(
        classify_tray_helper_window("Qt652QWindowToolSaveBits", false, false, 0, 0),
        Some((96, QT_TRAY_CALLBACK_MSG))
    );
    assert_eq!(
        classify_tray_helper_window("QTrayIconMessageWindowClass", false, false, 0, 0),
        Some((96, QT_TRAY_CALLBACK_MSG))
    );
    assert_eq!(
        classify_tray_helper_window("WindowsForms10.Window.8.app.0.1", false, false, 0, 0),
        Some((92, WINFORMS_TRAY_CALLBACK_MSG))
    );
    // Visible WinForms top-level app window must NOT be misclassified as a tray helper.
    assert_eq!(
        classify_tray_helper_window("WindowsForms10.Window.8.app.0.1", false, true, 800, 600),
        None
    );
    assert_eq!(
        classify_tray_helper_window("vguiPopupWindow", false, false, 0, 0),
        Some((95, DEFAULT_TRAY_CALLBACK_MSG))
    );
    assert_eq!(
        classify_tray_helper_window("EVERYTHING_TASKBAR_NOTIFICATION", false, false, 0, 0),
        Some((95, DEFAULT_TRAY_CALLBACK_MSG))
    );
    assert_eq!(
        classify_tray_helper_window("HipsTray", false, false, 0, 0),
        Some((95, DEFAULT_TRAY_CALLBACK_MSG))
    );
    assert_eq!(
        classify_tray_helper_window("HRTrayWnd", false, false, 0, 0),
        Some((95, DEFAULT_TRAY_CALLBACK_MSG))
    );
    assert_eq!(
        classify_tray_helper_window("MSCTFIME UI", true, false, 0, 0),
        None
    );
}

#[test]
fn traydata_version_reads_u_version_and_ignores_dw_state_flags() {
    assert_eq!(size_of::<TrayData64>(), 32);
    // NIS_HIDDEN (1) / NIS_SHAREDICON (2) in dw_state must NOT be misread as protocol version!
    assert_eq!(parse_traydata_version(1, 0), 0);
    assert_eq!(parse_traydata_version(2, 0), 0);
    assert_eq!(parse_traydata_version(3, 0), 0);
    // Genuine v3 / v4 versions in offset +20 (`u_version`) are preserved.
    assert_eq!(parse_traydata_version(0, NOTIFYICON_VERSION_3), NOTIFYICON_VERSION_3);
    assert_eq!(parse_traydata_version(2, NOTIFYICON_VERSION_4), NOTIFYICON_VERSION_4);
    assert_eq!(parse_traydata_version(0, NOTIFYICON_VERSION_4), NOTIFYICON_VERSION_4);
    // Defensive fallback if shell places v4 in offset +16 while offset +20 is 0.
    assert_eq!(parse_traydata_version(NOTIFYICON_VERSION_4, 0), NOTIFYICON_VERSION_4);
}

#[test]
fn tray_click_packing_legacy_protocol_msg_is_always_u_callback_message() {
    // v0 legacy protocol: EVERY message has Msg == u_callback_message (never a genuine
    // WM_CONTEXTMENU window message); LeftClick is WM_LBUTTONDOWN -> WM_LBUTTONUP (no
    // NIN_SELECT), RightClick is WM_RBUTTONDOWN -> WM_RBUTTONUP, DoubleClick is
    // WM_LBUTTONDBLCLK -> WM_LBUTTONUP; wParam == uID, lParam == event id (no coordinates).
    let item = sample_entry(0, 0x0500);
    assert_eq!(
        pack_tray_params(&item, WM_MOUSEMOVE, (320, 14)),
        (42usize, WM_MOUSEMOVE as isize)
    );
    let left = pack_tray_click_messages(&item, TrayClickKind::LeftClick, 320, 14);
    assert_eq!(left.len(), 2);
    assert_eq!(
        left[0],
        TrayPackedMessage {
            message: 0x0500,
            wparam: 42,
            lparam: WM_LBUTTONDOWN as isize,
        }
    );
    assert_eq!(left[1].lparam, WM_LBUTTONUP as isize);
    assert!(left.iter().all(|m| m.message == 0x0500));

    let dbl = pack_tray_click_messages(&item, TrayClickKind::DoubleClick, 100, 20);
    assert_eq!(dbl.len(), 2);
    assert_eq!(dbl[0].lparam, WM_LBUTTONDBLCLK as isize);
    assert_eq!(dbl[1].lparam, WM_LBUTTONUP as isize);

    // Strict order: WM_RBUTTONDOWN -> WM_RBUTTONUP (exactly 2 messages, no WM_MOUSEMOVE,
    // no genuine WM_CONTEXTMENU).
    let right = pack_tray_click_messages(&item, TrayClickKind::RightClick, 100, 20);
    assert_eq!(right.len(), 2);
    assert_eq!(right[0].message, 0x0500);
    assert_eq!(right[0].wparam, 42);
    assert_eq!(right[0].lparam, WM_RBUTTONDOWN as isize);
    assert_eq!(right[1].message, 0x0500);
    assert_eq!(right[1].wparam, 42);
    assert_eq!(right[1].lparam, WM_RBUTTONUP as isize);
    assert!(
        right.iter().all(|m| m.message != WM_CONTEXTMENU),
        "WM_CONTEXTMENU (0x007B) must NEVER be used as the Msg argument"
    );

    // v3 protocol: legacy wParam = uID / lParam = event, plus NIN_SELECT (left) and
    // WM_CONTEXTMENU-as-event (right) delivered THROUGH the callback message.
    let v3_item = sample_entry(NOTIFYICON_VERSION_3, 0x0500);
    let v3_left = pack_tray_click_messages(&v3_item, TrayClickKind::LeftClick, 320, 14);
    assert_eq!(v3_left.len(), 3);
    assert_eq!(v3_left[1].lparam, WM_LBUTTONUP as isize);
    assert_eq!(v3_left[2].lparam, NIN_SELECT as isize);
    assert!(v3_left.iter().all(|m| m.message == 0x0500 && m.wparam == 42));
    let v3_right = pack_tray_click_messages(&v3_item, TrayClickKind::RightClick, 320, 14);
    assert_eq!(v3_right.len(), 3);
    assert_eq!(v3_right[2].message, 0x0500, "v3 WM_CONTEXTMENU travels through the callback message");
    assert_eq!(v3_right[2].wparam, 42);
    assert_eq!(v3_right[2].lparam, WM_CONTEXTMENU as isize);
}

/// Byte-level spec: a `uTimeout`-polluted `u_version` (5000 / 10000) MUST use the legacy
/// layout — never the v4 coordinate packing — and every Msg is `u_callback_message`.
#[test]
fn tray_click_packing_polluted_or_zero_version_uses_legacy_layout_exactly() {
    for polluted in [0u32, 1, 2, 5, 5000, 10000] {
        let item = TrayIconEntry {
            id: "spec:7".into(),
            hwnd: 0x0012_3456,
            uid: 7,
            callback_message: 0x8002,
            version: polluted,
            ..Default::default()
        };
        assert!(!tray_uses_v4_protocol(polluted));
        assert_eq!(normalize_tray_protocol_version(polluted), 0);
        let right = pack_tray_click_messages_with_anchor(
            &item,
            TrayClickKind::RightClick,
            (2350, 21),
            (2350, 42),
        );
        assert_eq!(right.len(), 2, "legacy right-click is exactly RBUTTONDOWN + RBUTTONUP");
        for (idx, (m, ev)) in right
            .iter()
            .zip([WM_RBUTTONDOWN, WM_RBUTTONUP])
            .enumerate()
        {
            assert_eq!(m.message, 0x8002, "msg #{idx}: Msg must be u_callback_message");
            assert_eq!(m.wparam, 7, "msg #{idx}: wParam is uID (never coordinates)");
            assert_eq!(m.lparam, ev as isize, "msg #{idx}: lParam is the event id");
        }
        let left = pack_tray_click_messages_with_anchor(
            &item,
            TrayClickKind::LeftClick,
            (2350, 21),
            (2350, 42),
        );
        assert_eq!(left.len(), 2);
        assert_eq!(left[0].lparam, WM_LBUTTONDOWN as isize);
        assert_eq!(left[1].lparam, WM_LBUTTONUP as isize);
        assert!(left.iter().all(|m| m.message == 0x8002 && m.wparam == 7));
    }
    // Only 3 and 4 survive normalization.
    assert_eq!(normalize_tray_protocol_version(NOTIFYICON_VERSION_3), NOTIFYICON_VERSION_3);
    assert_eq!(normalize_tray_protocol_version(NOTIFYICON_VERSION_4), NOTIFYICON_VERSION_4);
    assert!(tray_uses_v4_protocol(4));
    assert!(tray_uses_v3_protocol(3));
    assert!(!tray_uses_v3_protocol(4));
}

/// Byte-level spec (v4): `u_callback_message = 0x8001, u_id = 1, u_version = 4,
/// anchor = (2350, 42)` -> right-click = exactly 3 messages, all with `Msg == 0x8001`
/// (never `0x007B`), the third carrying `wParam == MAKEWPARAM(2350, 42)` and
/// `lParam == MAKELPARAM(0x007B, 1)`.
#[test]
fn tray_click_packing_version4_protocol_byte_exact() {
    let item = TrayIconEntry {
        id: "spec:1".into(),
        hwnd: 0x0012_3456,
        uid: 1,
        callback_message: 0x8001,
        version: NOTIFYICON_VERSION_4,
        ..Default::default()
    };
    let anchor = (2350i32, 42i32);
    let right = pack_tray_click_messages_with_anchor(
        &item,
        TrayClickKind::RightClick,
        (2350, 21),
        anchor,
    );
    assert_eq!(right.len(), 3, "v4 right-click is exactly RBUTTONDOWN + RBUTTONUP + CONTEXTMENU");
    for m in &right {
        assert_eq!(m.message, 0x8001, "Msg must be u_callback_message, never WM_CONTEXTMENU (0x007B)");
        assert_eq!(m.wparam, ((42u16 as usize) << 16) | 2350usize, "wParam == MAKEWPARAM(2350, 42)");
    }
    assert_eq!(right[0].lparam, 0x0001_0204isize, "LOWORD = WM_RBUTTONDOWN, HIWORD = uID");
    assert_eq!(right[1].lparam, 0x0001_0205isize, "LOWORD = WM_RBUTTONUP, HIWORD = uID");
    assert_eq!(right[2].lparam, 0x0001_007Bisize, "lParam == MAKELPARAM(0x007B, 1)");

    let left = pack_tray_click_messages_with_anchor(
        &item,
        TrayClickKind::LeftClick,
        (2350, 21),
        anchor,
    );
    assert_eq!(left.len(), 3, "v4 left-click is exactly LBUTTONDOWN + LBUTTONUP + NIN_SELECT");
    assert!(left.iter().all(|m| m.message == 0x8001));
    assert_eq!(left[0].lparam, 0x0001_0201isize);
    assert_eq!(left[1].lparam, 0x0001_0202isize);
    assert_eq!(left[2].lparam, 0x0001_0400isize, "LOWORD = NIN_SELECT (0x0400)");
    assert_eq!(
        tray_click_event_sequence(&item, TrayClickKind::RightClick),
        vec![WM_RBUTTONDOWN, WM_RBUTTONUP, WM_CONTEXTMENU]
    );
    assert_eq!(
        tray_click_event_sequence(&item, TrayClickKind::LeftClick),
        vec![WM_LBUTTONDOWN, WM_LBUTTONUP, NIN_SELECT]
    );

    // Negative secondary-monitor coordinates survive the signed 16-bit packing.
    let (w, _) = pack_tray_params(&item, WM_RBUTTONDOWN, (-400, 40));
    assert_eq!(w as u16 as i16, -400);
}

#[test]
fn tray_click_anchor_is_icon_center_at_menubar_bottom_in_physical_pixels() {
    let bar = ScreenRectPx::new(0, 0, 3840, 42);
    let icon = ScreenRectPx::new(3790, 0, 3830, 42);
    // Hover anchor stays flush at the MenuBar bottom edge.
    assert_eq!(compute_tray_anchor_pt_phys(icon, Some(bar)), (3810, 42));
    // Click anchor: icon horizontal center, exactly the MenuBar bottom edge (no inset), so
    // native menus open flush beneath the bar.
    assert_eq!(compute_tray_click_anchor_pt_phys(icon, Some(bar)), (3810, 42));
    // Without a MenuBar rect: fall back to the icon's own bottom edge.
    assert_eq!(compute_tray_click_anchor_pt_phys(icon, None), (3810, 42));
    let tall_icon = ScreenRectPx::new(3790, 4, 3830, 36);
    assert_eq!(compute_tray_click_anchor_pt_phys(tall_icon, Some(bar)), (3810, 42));
    assert_eq!(compute_tray_click_anchor_pt_phys(tall_icon, None), (3810, 36));
    // Icon center + cursor pinning decisions.
    assert_eq!(tray_icon_center_pt_phys(Some(icon)), Some((3810, 21)));
    assert_eq!(tray_icon_center_pt_phys(None), None);
    assert_eq!(tray_icon_center_pt_phys(Some(ScreenRectPx::new(5, 5, 5, 9))), None);
    assert_eq!(
        pinned_cursor_pos_for_tray_click(Some(icon), (3800, 10), (3810, 21)),
        None,
        "cursor already on the icon must not move"
    );
    assert_eq!(
        pinned_cursor_pos_for_tray_click(Some(icon), (100, 600), (3810, 21)),
        Some((3810, 21)),
        "cursor off the icon is pinned to its center"
    );
    assert_eq!(
        pinned_cursor_pos_for_tray_click(None, (100, 600), (3810, 21)),
        None,
        "no rect -> never move the cursor"
    );
}

/// Foreground handoff ladder: step 0 = direct success, step 2 = attached to the foreground
/// thread, step 3 = elevated / unattachable foreground thread (modifier pulse), step 1 = no
/// usable foreground thread at all (nothing to borrow).
#[test]
fn tray_foreground_handoff_step_selects_the_least_invasive_escalation() {
    assert_eq!(tray_foreground_handoff_step(true, 10, 20, false), 0);
    assert_eq!(tray_foreground_handoff_step(false, 10, 20, true), 2);
    assert_eq!(tray_foreground_handoff_step(false, 10, 20, false), 3);
    assert_eq!(tray_foreground_handoff_step(false, 0, 20, false), 1);
    assert_eq!(tray_foreground_handoff_step(false, 20, 20, false), 1, "own thread: never attach / pulse");
    assert_eq!(TRAY_UIPI_RELAY_STATE_RESTORE_MS, 60);
    // No relay targets our own process or a dead toolbar.
    let orphan = TrayIconEntry::default();
    assert!(
        !relay_tray_click_via_explorer_toolbar(&orphan, TrayClickKind::RightClick).unwrap()
    );
    assert!(locate_tray_toolbar_button(&orphan).is_none());
    // Cancelling a (non-existent) previous owner is a harmless no-op.
    cancel_previous_tray_menu_owner();
}

#[test]
fn tray_click_packing_version4_protocol_and_default_callback() {
    let item = sample_entry(NOTIFYICON_VERSION_4, 0);
    let right = pack_tray_click_messages(&item, TrayClickKind::RightClick, 1850, 16);
    assert_eq!(right.len(), 3);
    assert_eq!(right[0].message, WM_USER + 1);

    let expected_wparam = ((16u32 << 16) | 1850u32) as usize;
    let expected_rdown_lparam = ((42u32 << 16) | (WM_RBUTTONDOWN & 0xFFFF)) as usize as isize;
    let expected_ctx_lparam = ((42u32 << 16) | (WM_CONTEXTMENU & 0xFFFF)) as usize as isize;

    assert_eq!(right[0].wparam, expected_wparam);
    assert_eq!(right[0].lparam, expected_rdown_lparam);
    assert_eq!(right[2].wparam, expected_wparam);
    assert_eq!(right[2].lparam, expected_ctx_lparam);

    let left = pack_tray_click_messages(&item, TrayClickKind::LeftClick, 1850, 16);
    assert_eq!(left.len(), 3);
    assert_eq!(
        left[2].lparam,
        ((42u32 << 16) | (NIN_SELECT & 0xFFFF)) as usize as isize
    );
}

#[test]
fn tray_icon_dpi_sizing_and_downscale_helper() {
    assert_eq!(tray_icon_target_px_for_dpi(1.0), 32);
    assert_eq!(tray_icon_target_px_for_dpi(1.25), 32);
    assert_eq!(tray_icon_target_px_for_dpi(1.5), 32);
    assert_eq!(tray_icon_target_px_for_dpi(1.75), 48);
    assert_eq!(tray_icon_target_px_for_dpi(2.0), 48);

    let big = IconRgba {
        width: 64,
        height: 64,
        pixels: vec![200u8; 64 * 64 * 4],
    };
    let small = downscale_icon_rgba(big, 32);
    assert_eq!(small.width, 32);
    assert_eq!(small.height, 32);
    assert_eq!(small.pixels.len(), 32 * 32 * 4);
    assert_eq!(&small.pixels[0..4], &[200, 200, 200, 200]);
}

#[test]
fn tray_helper_selection_prefers_dedicated_message_window_over_ime_and_chrome() {
    let mut win_map = HashMap::new();
    win_map.insert(
        777u32,
        vec![
            CandidateWindow {
                hwnd: 0x1001,
                class_name: "Default IME".into(),
                is_message_only: false,
                is_visible: false,
                is_iconic: false,
                has_owner: false,
                has_title: false,
                ex_style: 0,
                width: 0,
                height: 0,
            },
            CandidateWindow {
                hwnd: 0x1002,
                class_name: "Chrome_WidgetWin_1".into(),
                is_message_only: false,
                is_visible: true,
                is_iconic: false,
                has_owner: false,
                has_title: true,
                ex_style: 0,
                width: 1200,
                height: 800,
            },
            CandidateWindow {
                hwnd: 0x1003,
                class_name: "tray_icon_window".into(),
                is_message_only: true,
                is_visible: false,
                is_iconic: false,
                has_owner: false,
                has_title: false,
                ex_style: 0,
                width: 0,
                height: 0,
            },
        ],
    );

    let owner = select_best_tray_helper_candidate(
        &[777],
        9,
        ExplorerRectProbeResult::RegisteredInOverflow,
        &win_map,
    )
    .expect("should pick dedicated tray_icon_window");
    assert_eq!(owner.hwnd, 0x1003);
    assert_eq!(owner.uid, 9);
    assert_eq!(owner.callback_message, TAO_TRAY_CALLBACK_MSG);
    assert!(owner.rect_probe.is_registered());
}

#[test]
fn tray_click_packing_handles_negative_multimonitor_coords() {
    let item = sample_entry(NOTIFYICON_VERSION_4, 0x0455);
    let left = pack_tray_click_messages(&item, TrayClickKind::LeftClick, -200, -10);
    let x16 = (-200i16) as u16;
    let y16 = (-10i16) as u16;
    let expected_wparam = (((y16 as u32) << 16) | (x16 as u32)) as usize;
    assert_eq!(left[0].wparam, expected_wparam);
}

#[test]
fn tray_icon_tiered_dpi_size_and_downscale_bounds() {
    assert_eq!(tray_icon_target_px_for_dpi(1.0), 32);
    assert_eq!(tray_icon_target_px_for_dpi(1.25), 32);
    assert_eq!(tray_icon_target_px_for_dpi(1.5), 32);
    assert_eq!(tray_icon_target_px_for_dpi(1.75), 48);
    assert_eq!(tray_icon_target_px_for_dpi(2.0), 48);

    let large = IconRgba {
        width: 128,
        height: 128,
        pixels: vec![0x80; 128 * 128 * 4],
    };
    let scaled = downscale_icon_rgba(large, 48);
    assert_eq!((scaled.width, scaled.height), (48, 48));
    assert_eq!(scaled.pixels.len(), 48 * 48 * 4);

    let already_small = IconRgba {
        width: 32,
        height: 32,
        pixels: vec![0x40; 32 * 32 * 4],
    };
    let untouched = downscale_icon_rgba(already_small.clone(), 48);
    assert_eq!(untouched, already_small);

    let zero_limit = downscale_icon_rgba(already_small.clone(), 0);
    assert_eq!(zero_limit, already_small);
}

#[test]
fn tray_tracker_starts_and_drops_cleanly() {
    let _serial = LIVE_TRAY_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    assert_eq!(
        sanitize_tray_tooltip("\u{202a}火绒安全软件\r\n版本号：6.0\u{202c}"),
        "火绒安全软件 · 版本号：6.0"
    );
    let tracker = TrayTracker::start(|_items| {}).expect("TrayTracker should start");
    let snap = tracker.snapshot();
    for entry in &snap {
        assert!(entry.is_visible);
        assert!(!entry.tooltip.contains('\n') && !entry.tooltip.contains('\r'));
        if let Some(ref ic) = entry.icon {
            assert!(ic.width > 0 && ic.height > 0);
            assert_eq!(ic.pixels.len(), (ic.width * ic.height * 4) as usize);
        }
    }
    tracker.refresh_now();
    drop(tracker);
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
    for _ in 0..20 {
        let snap = tracker.snapshot();
        if let Some(e) = snap
            .into_iter()
            .find(|e| e.hwnd == owner_hwnd.0 as isize && e.uid == 42)
        {
            found_entry = Some(e);
            break;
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
fn forward_tray_right_click_never_launches_exe_when_unreachable() {
    let _serial = LIVE_TRAY_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let unreachable = TrayIconEntry {
        id: "unreachable:0".into(),
        hwnd: 0,
        uid: 99,
        callback_message: 0,
        version: NOTIFYICON_VERSION_4,
        exe_name: r"C:\Windows\System32\notepad.exe".into(),
        tooltip: "Missing Tray App".into(),
        icon: None,
        guid: None,
        is_visible: true,
        is_promoted: false,
        ..Default::default()
    };
    let outcome =
        forward_tray_click_at(&unreachable, TrayClickKind::RightClick, (100, 10))
            .expect("unreachable RightClick must return Ok(NotFound) rather than launching");
    assert_eq!(outcome, TrayClickOutcome::NotFound);
}

#[test]
fn strict_live_only_keeps_proven_live_and_rejects_ghost_registry_entries() {
    let make_meta = |id: &str,
                     hwnd: isize,
                     is_promoted: bool,
                     explicit_reg_promoted: Option<bool>,
                     rect: bool,
                     uia: bool,
                     helper: bool,
                     dedicated: bool,
                     has_snapshot: bool| {
        NisItemMeta {
            is_promoted,
            explicit_reg_promoted,
            ui_order: None,
            rect_verified: rect,
            uia_verified: uia,
            helper_verified: helper,
            dedicated_tray_verified: dedicated,
            has_icon_snapshot: has_snapshot,
            explorer_allowlisted_guid: None,
            bluetooth_live_verified: false,
            process_live_verified: false,
            entry: TrayIconEntry {
                id: id.into(),
                hwnd,
                uid: 1,
                callback_message: 0,
                version: 0,
                exe_name: format!(r"C:\Apps\{id}.exe"),
                tooltip: id.into(),
                icon: None,
                guid: None,
                is_visible: true,
                is_promoted,
                ..Default::default()
            },
        }
    };

    let elevated_rect = make_meta("argus-admin", 0, true, Some(true), true, false, false, false, true);
    let uia_only = make_meta("HipsTray", 0, false, Some(false), false, true, false, false, true);
    let overflow_helper = make_meta("PixPin", 0x2000, false, None, false, false, true, false, true);
    let popblock_helper = make_meta("PopBlock", 0x2001, false, None, false, false, true, false, true);
    let clash_helper = make_meta("clash-verge", 0x2002, true, Some(true), false, false, true, false, true);
    let soda_helper = make_meta("SodaMusic", 0x2003, false, None, false, false, true, false, true);
    let antigravity_helper = make_meta("Antigravity", 0x2004, false, None, false, false, true, false, true);
    let rav_dedicated = make_meta("RAVCpl64", 0x2005, false, None, false, false, false, true, true);
    let lghub_dedicated = make_meta("lghub_system_tray", 0x2006, false, None, false, false, false, true, true);
    let promoted_desktop = make_meta("CustomPinnedApp", 0x2007, true, Some(true), false, false, false, false, true);
    let ghost_office = make_meta("OfficeClickToRun", 0x3000, true, Some(true), false, false, false, false, false);
    let ghost_arp = make_meta("ARPProtection", 0x3001, false, None, false, false, false, false, true);
    let ghost_generic = make_meta("RandomBackgroundSvc", 0x3002, false, None, false, false, false, false, true);

    assert!(should_include_unmatched_nis_item(true, true, &elevated_rect));
    assert!(should_include_unmatched_nis_item(true, true, &uia_only));
    // On Win11 with hidden `Shell_TrayWnd` or closed overflow island, `explorer_reachable`
    // stays true while `rect_verified` and `uia_verified` are false; authoritative helper
    // classes and dedicated tray executables MUST be admitted regardless of `explorer_reachable`.
    assert!(should_include_unmatched_nis_item(true, true, &overflow_helper));
    assert!(should_include_unmatched_nis_item(true, false, &overflow_helper));
    assert!(should_include_unmatched_nis_item(true, true, &popblock_helper));
    assert!(should_include_unmatched_nis_item(true, true, &clash_helper));
    assert!(should_include_unmatched_nis_item(true, true, &soda_helper));
    assert!(should_include_unmatched_nis_item(true, true, &antigravity_helper));
    assert!(should_include_unmatched_nis_item(true, true, &rav_dedicated));
    assert!(should_include_unmatched_nis_item(true, true, &lghub_dedicated));
    assert!(should_include_unmatched_nis_item(true, true, &promoted_desktop));
    // Ghosts: OfficeClickToRun (even if promoted without live rect/UIA), ARPProtection
    // (HideTray + non-authoritative class), and unpromoted generic background helpers.
    assert!(!should_include_unmatched_nis_item(true, true, &ghost_office));
    assert!(!should_include_unmatched_nis_item(true, false, &ghost_office));
    assert!(!should_include_unmatched_nis_item(true, true, &ghost_arp));
    assert!(!should_include_unmatched_nis_item(true, false, &ghost_arp));
    assert!(!should_include_unmatched_nis_item(true, true, &ghost_generic));
    assert!(should_include_unmatched_nis_item(false, true, &ghost_generic));
}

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
fn v4_popup_open_close_param_packing_and_proxy_mode_default() {
    assert_eq!(TrayProxyMode::default(), TrayProxyMode::Persistent);
    let v4 = sample_entry(NOTIFYICON_VERSION_4, WM_USER + 42);
    let (wp_open, lp_open) = pack_tray_params(&v4, NIN_POPUPOPEN, (640, 24));
    assert_eq!(wp_open, ((24u32 << 16) | 640u32) as usize);
    assert_eq!(
        lp_open as u32,
        ((v4.uid & 0xFFFF) << 16) | (NIN_POPUPOPEN & 0xFFFF)
    );
    let (_wp_close, lp_close) = pack_tray_params(&v4, NIN_POPUPCLOSE, (640, 24));
    assert_eq!(
        lp_close as u32,
        ((v4.uid & 0xFFFF) << 16) | (NIN_POPUPCLOSE & 0xFFFF)
    );

    let v3 = sample_entry(NOTIFYICON_VERSION_3, WM_USER + 1);
    assert!(!forward_tray_hover_leave(&v3, (0, 0)));
}

#[test]
fn framework_tray_helper_classes_resolve_exact_callback_and_version() {
    let qt6 = classify_tray_helper_window_meta(
        "Qt653QTrayIconMessageWindowClass",
        false,
        false,
        0,
        0,
    )
    .expect("Qt6 tray helper class");
    assert_eq!(qt6.1, QT_TRAY_CALLBACK_MSG);
    assert_eq!(qt6.1, 0x8065);
    assert_eq!(qt6.2, NOTIFYICON_VERSION_4);
    assert!(qt6.3);

    let chromium =
        classify_tray_helper_window_meta("Chrome_StatusTrayWindow", false, false, 0, 0)
            .expect("Chromium tray class");
    assert_eq!(chromium.1, CHROMIUM_TRAY_CALLBACK_MSG);
    assert_eq!(chromium.1, 0x8001);
    assert!(chromium.3);

    let awt = classify_tray_helper_window_meta("SunAwtToolkit", false, false, 0, 0)
        .expect("AWT tray class");
    assert_eq!(awt.1, AWT_TRAY_CALLBACK_MSG);
    assert_eq!(awt.1, 0x0B33);
    assert!(awt.3);

    let tao = classify_tray_helper_window_meta("tray_icon_window", false, false, 0, 0)
        .expect("tao tray class");
    assert_eq!(tao.1, TAO_TRAY_CALLBACK_MSG);
    assert!(tao.3);

    let wpf = classify_tray_helper_window_meta("WPFTaskbarIcon_abc", false, false, 0, 0)
        .expect("WPF TaskbarIcon");
    assert_eq!(wpf.2, NOTIFYICON_VERSION_4);
    assert!(wpf.3);

    let generic = classify_tray_helper_window_meta("CustomHiddenWnd", false, false, 0, 0)
        .expect("generic 0x0 helper");
    assert_eq!(generic.1, DEFAULT_TRAY_CALLBACK_MSG);
    assert!(!generic.3);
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
fn nim_delete_tombstone_evicts_cached_nis_and_resurrects_on_nim_add() {
    let dummy_hwnd = unsafe {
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
            None,
            None,
        )
    }
    .expect("create message-only test window");
    let hwnd: isize = dummy_hwnd.0 as isize;
    let uid: u32 = 3;
    let id = make_tray_id(hwnd, uid, None);
    let initial_entry = TrayIconEntry {
        id: id.clone(),
        hwnd,
        uid,
        callback_message: CHROMIUM_TRAY_CALLBACK_MSG,
        version: 0,
        exe_name: r"C:\Apps\SodaMusic.exe".into(),
        tooltip: "汽水音乐".into(),
        icon: None,
        guid: None,
        is_visible: true,
        is_promoted: true,
        ..Default::default()
    };
    let mut state = TrayState {
        tap_items: HashMap::new(),
        tap_order: Vec::new(),
        tap_visuals: HashMap::new(),
        tap_active: false,
        proxy_items: HashMap::new(),
        proxy_order: Vec::new(),
        proxy_visuals: HashMap::new(),
        com_items: HashMap::new(),
        com_order: Vec::new(),
        deleted_identities: HashSet::new(),
        toolbar_scanner: TrayScanner::new(32),
        png_cache: HashMap::new(),
        path_icon_cache: HashMap::new(),
        cached_nis_items: vec![NisItemMeta {
            entry: initial_entry.clone(),
            is_promoted: true,
            explicit_reg_promoted: Some(true),
            ui_order: None,
            rect_verified: true,
            uia_verified: false,
            helper_verified: true,
            dedicated_tray_verified: false,
            has_icon_snapshot: false,
            explorer_allowlisted_guid: None,
            bluetooth_live_verified: false,
            process_live_verified: false,
        }],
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
        nis_initialized: true,
        nis_explorer_reachable: false,
        liveness_tick_counter: 0,
        strict_live_only: true,
        initial_summary_logged: true,
        last_logged_membership: Vec::new(),
        icon_target_px: 32,
        nis_explorer_verified_ids: HashSet::new(),
        hermetic_nis_cache: true,
        shared_snapshot: Arc::new(RwLock::new(vec![initial_entry])),
        proxy_identities: Arc::new(RwLock::new(Vec::new())),
        on_change: Arc::new(|_| {}),
    };

    let del_ev = ParsedShellTrayEvent {
        dw_message: NIM_DELETE.0,
        cb_size: 976,
        hwnd,
        uid,
        flags: 0,
        callback_message: 0,
        hicon: 0,
        tooltip: None,
        dw_state: None,
        dw_state_mask: None,
        version: None,
        guid: None,
    };
    let after_del = state
        .upsert_from_proxy(&del_ev, None, r"C:\Apps\SodaMusic.exe".into(), true)
        .expect("NIM_DELETE on cached NIS item must emit updated snapshot");
    assert!(
        after_del.is_empty(),
        "NIM_DELETE must purge cached_nis_items and not resurrect deleted icon"
    );
    assert!(
        state.is_entry_tombstoned(&TrayIconEntry {
            id: id.clone(),
            hwnd,
            uid,
            callback_message: 0,
            version: 0,
            exe_name: r"C:\Apps\SodaMusic.exe".into(),
            tooltip: String::new(),
            icon: None,
            guid: None,
            is_visible: true,
            is_promoted: false,
            ..Default::default()
        }),
        "deleted icon identity must remain tombstoned until re-added"
    );

    // Trailing `NIM_MODIFY` during shutdown after `NIM_DELETE` must NEVER resurrect the icon!
    let stray_mod_ev = ParsedShellTrayEvent {
        dw_message: NIM_MODIFY.0,
        cb_size: 976,
        hwnd,
        uid,
        flags: NIF_TIP_FLAG,
        callback_message: 0,
        hicon: 0,
        tooltip: Some("汽水音乐 - 正在退出".into()),
        dw_state: None,
        dw_state_mask: None,
        version: None,
        guid: None,
    };
    assert!(
        state
            .upsert_from_proxy(&stray_mod_ev, None, r"C:\Apps\SodaMusic.exe".into(), false)
            .is_none(),
        "trailing NIM_MODIFY after NIM_DELETE must not resurrect tombstoned icon"
    );
    assert!(state.shared_snapshot.read().unwrap().is_empty());

    let add_ev = ParsedShellTrayEvent {
        dw_message: NIM_ADD.0,
        cb_size: 976,
        hwnd,
        uid,
        flags: NIF_MESSAGE_FLAG | NIF_TIP_FLAG,
        callback_message: CHROMIUM_TRAY_CALLBACK_MSG,
        hicon: 0,
        tooltip: Some("汽水音乐".into()),
        dw_state: Some(0),
        dw_state_mask: Some(NIS_HIDDEN_FLAG),
        version: Some(NOTIFYICON_VERSION_4),
        guid: None,
    };
    let after_add = state
        .upsert_from_proxy(&add_ev, None, r"C:\Apps\SodaMusic.exe".into(), true)
        .expect("NIM_ADD must clear deletion tombstone and publish icon");
    assert_eq!(after_add.len(), 1);
    assert_eq!(after_add[0].callback_message, CHROMIUM_TRAY_CALLBACK_MSG);
    assert_eq!(after_add[0].version, NOTIFYICON_VERSION_4);

    unsafe {
        let _ = DestroyWindow(dummy_hwnd);
    }
}

#[test]
fn clamped_tray_popup_origin_pushes_menu_and_offscreen_flyout_below_menubar() {
    let monitor = RECT {
        left: 0,
        top: 0,
        right: 2560,
        bottom: 1600,
    };
    let menubar = ScreenRectPx::new(0, 0, 2560, 42);
    // Steam VGUI/CEF context menu opened at cursor y=20 inside the 42px MenuBar:
    let steam_popup = ScreenRectPx::new(2180, 20, 2420, 560);
    assert_eq!(
        compute_clamped_tray_popup_origin(steam_popup, menubar, monitor),
        Some((2180, 42))
    );

    // Custom hover flyout (`ToDesk` / `SodaMusic` / `WeChat`) assuming bottom taskbar and
    // computing `y = rc.top (0) - height (200) - 12 = -212..=-12` offscreen above monitor:
    let offscreen_flyout = ScreenRectPx::new(2050, -212, 2310, -12);
    assert_eq!(
        compute_clamped_tray_popup_origin(offscreen_flyout, menubar, monitor),
        Some((2050, 42))
    );

    // Already below MenuBar (`y = 44`) -> untouched (`None`).
    let clean_popup = ScreenRectPx::new(2180, 44, 2420, 560);
    assert_eq!(
        compute_clamped_tray_popup_origin(clean_popup, menubar, monitor),
        None
    );

    // Right-edge overflow + MenuBar overlap -> clamped to `x = 2560 - 4 - 300 = 2256` and `y = 42`.
    let edge_popup = ScreenRectPx::new(2350, 12, 2650, 312);
    assert_eq!(
        compute_clamped_tray_popup_origin(edge_popup, menubar, monitor),
        Some((2256, 42))
    );
}

#[test]
fn electron_sciter_huorong_and_winforms_classes_resolve_accurate_protocols() {
    let electron_host = classify_tray_helper_window_meta(
        "Electron_NotifyIconHostWindow",
        true,
        false,
        0,
        0,
    )
    .expect("Electron NotifyIconHostWindow");
    assert_eq!(electron_host.1, CHROMIUM_TRAY_CALLBACK_MSG);
    assert_eq!(electron_host.1, 0x8001);
    assert!(electron_host.3);

    let sciter =
        classify_tray_helper_window_meta("SciterTrayCallback", false, false, 0, 0)
            .expect("SciterTrayCallback");
    assert_eq!(sciter.1, SCITER_TRAY_CALLBACK_MSG);
    assert_eq!(sciter.1, 0x0FC6);
    assert!(sciter.3);

    let hr_main = classify_tray_helper_window_meta("HRMAINTRAY", false, false, 0, 0)
        .expect("Huorong HRMAINTRAY");
    let expected_hr = unsafe { RegisterWindowMessageW(w!("WM_HRMAINTRAY")) };
    assert_eq!(hr_main.1, expected_hr);
    assert!(hr_main.3);

    let jb_tray =
        classify_tray_helper_window_meta("TRAY", false, false, 0, 0).expect("JetBrains TRAY");
    assert_eq!(jb_tray.1, DEFAULT_TRAY_CALLBACK_MSG);
    assert!(jb_tray.3);

    let winforms = classify_tray_helper_window_meta(
        "WindowsForms10.Window.8.app.0.1",
        false,
        false,
        0,
        0,
    )
    .expect("WinForms helper");
    assert_eq!(winforms.1, WINFORMS_TRAY_CALLBACK_MSG);
    assert!(
        !winforms.3,
        "WinForms 0x0 ParkingWindow must not be marked authoritative without rect/UIA proof"
    );
}

#[test]
fn pack_tray_click_messages_with_anchor_uses_menubar_bottom_for_contextmenu_and_nin_select() {
    let v4 = sample_entry(NOTIFYICON_VERSION_4, QT_TRAY_CALLBACK_MSG);
    let right_msgs = pack_tray_click_messages_with_anchor(
        &v4,
        TrayClickKind::RightClick,
        (2210, 18),
        (2210, 42),
    );
    // Exactly RBUTTONDOWN -> RBUTTONUP -> WM_CONTEXTMENU, every one through the callback
    // message and anchored at the MenuBar bottom edge (no cursor-coordinate WM_MOUSEMOVE).
    assert_eq!(right_msgs.len(), 3);
    let anchor_wp = (((42i16 as u16 as u32) << 16) | (2210i16 as u16 as u32)) as usize;
    assert!(right_msgs.iter().all(|m| m.message == QT_TRAY_CALLBACK_MSG));
    assert!(right_msgs.iter().all(|m| m.wparam == anchor_wp));
    assert_eq!(right_msgs[2].lparam as u32 & 0xFFFF, WM_CONTEXTMENU);

    let left_msgs = pack_tray_click_messages_with_anchor(
        &v4,
        TrayClickKind::LeftClick,
        (2210, 18),
        (2210, 42),
    );
    assert_eq!(left_msgs.len(), 3);
    assert!(left_msgs.iter().all(|m| m.wparam == anchor_wp));
    assert_eq!(left_msgs[2].lparam as u32 & 0xFFFF, NIN_SELECT);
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

#[test]
fn win11_explorer_rect_size_probe_recognizes_s_false_overflow_sentinel() {
    assert_eq!(
        classify_explorer_rect_size_lresult(false, 0x0018_0018),
        ExplorerRectSizeProbe::NotRegistered
    );
    assert_eq!(
        classify_explorer_rect_size_lresult(true, 0),
        ExplorerRectSizeProbe::NotRegistered
    );
    assert_eq!(
        classify_explorer_rect_size_lresult(true, (-1isize) as usize),
        ExplorerRectSizeProbe::NotRegistered
    );
    // Critical Win11 `shell32!Shell_NotifyIconGetRect` (`RVA 0x1e1e10`) contract:
    // `0x0000_0000_FFFF_FFFF` (`u32::MAX as usize`) means `S_FALSE` (live registered icon
    // collapsed in overflow / hidden taskbar), NOT failure!
    assert_eq!(
        classify_explorer_rect_size_lresult(true, u32::MAX as usize),
        ExplorerRectSizeProbe::CollapsedInOverflow
    );
    assert_eq!(
        classify_explorer_rect_size_lresult(true, (24usize << 16) | 32usize),
        ExplorerRectSizeProbe::VisibleSize {
            width: 32,
            height: 24,
        }
    );
}

#[test]
fn live_win32_popup_clamp_seam_hit_and_outside_dismiss_spare_baseline_windows() {
    use windows::Win32::UI::WindowsAndMessaging::{SW_SHOWNOACTIVATE, ShowWindow};

    let _serial = LIVE_TRAY_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    unsafe extern "system" fn stubborn_popup_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        // Mimic reusable CEF / Sciter / DuiLib popup HWNDs (`steamwebhelper.exe`,
        // `H-SMILE-POPUP`) that swallow `WM_CLOSE` to keep their cached view warm.
        if msg == WM_CLOSE {
            return LRESULT(0);
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    const WM_TEST_MOVE_POPUP: u32 = WM_APP + 0x71;
    const WM_TEST_DESTROY_ALL: u32 = WM_APP + 0x72;

    let (tx, rx) = mpsc::sync_channel::<(u32, isize, isize, isize)>(1);
    let ui_thread = thread::spawn(move || {
        let tid = unsafe { GetCurrentThreadId() };
        let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
        let cls = w!("RuneStubbornTrayPopupTestCls");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(stubborn_popup_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: cls,
            ..Default::default()
        };
        let _ = unsafe { RegisterClassExW(&wc) };

        let mk = |x: i32, y: i32, w: i32, h: i32| -> HWND {
            let hwnd = unsafe {
                CreateWindowExW(
                    WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                    cls,
                    w!("PopupTest"),
                    WS_POPUP,
                    x,
                    y,
                    w,
                    h,
                    None,
                    None,
                    Some(hinst.into()),
                    None,
                )
            }
            .expect("CreateWindowExW popup test window");
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
            hwnd
        };

        // 1. Pre-existing visible popup/sticker (`Snipaste` / `Steam Friends`) BEFORE click:
        let sticker = mk(300, 18, 200, 160);
        // 2. Newly spawned popups created after baseline is taken (start hidden first):
        let steam_menu = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                cls,
                w!("SteamMenu"),
                WS_POPUP,
                420,
                20,
                220,
                280,
                None,
                None,
                Some(hinst.into()),
                None,
            )
        }
        .expect("create steam_menu");
        let hover_flyout = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                cls,
                w!("HoverFlyout"),
                WS_POPUP,
                680,
                -212,
                240,
                200,
                None,
                None,
                Some(hinst.into()),
                None,
            )
        }
        .expect("create hover_flyout");

        let _ = tx.send((
            tid,
            sticker.0 as isize,
            steam_menu.0 as isize,
            hover_flyout.0 as isize,
        ));

        let mut msg = MSG::default();
        while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
            if msg.message == WM_TEST_MOVE_POPUP {
                let target = HWND(msg.wParam.0 as *mut c_void);
                let ny = msg.lParam.0 as i32;
                unsafe {
                    let _ = SetWindowPos(
                        target,
                        Some(HWND_TOPMOST),
                        420,
                        ny,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                }
                continue;
            }
            if msg.message == WM_TEST_DESTROY_ALL {
                for h in [sticker, steam_menu, hover_flyout] {
                    unsafe {
                        let _ = DestroyWindow(h);
                    }
                }
                break;
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    });

    let (ui_tid, sticker_raw, menu_raw, flyout_raw) = rx.recv().expect("receive test HWNDs");
    let self_pid = unsafe { GetCurrentProcessId() };
    let mut tree_pids = HashSet::new();
    tree_pids.insert(self_pid);

    // Capture baseline BEFORE `steam_menu` and `hover_flyout` become visible.
    let mut baseline = snapshot_tray_visible_hwnds_with_pids(&tree_pids);
    assert!(
        baseline.contains(&sticker_raw),
        "baseline must capture pre-existing visible WS_POPUP sticker"
    );
    baseline.remove(&menu_raw);
    baseline.remove(&flyout_raw);

    let menu_hwnd = HWND(menu_raw as *mut c_void);
    let flyout_hwnd = HWND(flyout_raw as *mut c_void);
    let sticker_hwnd = HWND(sticker_raw as *mut c_void);
    unsafe {
        let _ = ShowWindowAsync(menu_hwnd, SW_SHOWNOACTIVATE);
        let _ = ShowWindowAsync(flyout_hwnd, SW_SHOWNOACTIVATE);
    }
    for _ in 0..30 {
        if unsafe { IsWindowVisible(menu_hwnd) }.as_bool()
            && unsafe { IsWindowVisible(flyout_hwnd) }.as_bool()
        {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }

    let mon = query_monitor_bounds_near((420, 20));
    let menubar = ScreenRectPx::new(mon.left, mon.top, mon.right, mon.top + 42);
    let clamped = stabilize_tray_popups_with_pids(
        &tree_pids,
        Some(menubar),
        false,
        false,
        Some(&baseline),
    );
    assert!(clamped.contains(&menu_raw));
    assert!(clamped.contains(&flyout_raw));
    assert!(!clamped.contains(&sticker_raw));

    let mut rc_sticker = RECT::default();
    let mut rc_menu = RECT::default();
    let mut rc_flyout = RECT::default();
    unsafe {
        GetWindowRect(sticker_hwnd, &mut rc_sticker).expect("sticker rect");
        GetWindowRect(menu_hwnd, &mut rc_menu).expect("menu rect");
        GetWindowRect(flyout_hwnd, &mut rc_flyout).expect("flyout rect");
    }
    assert_eq!(
        rc_sticker.top, 18,
        "pre-existing sticker must NEVER be repositioned"
    );
    assert_eq!(
        rc_menu.top,
        menubar.bottom,
        "MenuBar-overlapping context menu must clamp flush to menubar.bottom"
    );
    assert_eq!(
        rc_flyout.top,
        menubar.bottom,
        "negative-Y offscreen hover flyout must clamp flush to menubar.bottom"
    );

    // Seed a foreign popup HWND in `RECENT_TRANSIENT_TRAY_POPUPS` to ensure cross-app state
    // never poisons seam hit-testing on `flyout_raw`.
    record_transient_tray_popups(&[0x7FFF_1234]);
    assert!(
        is_cursor_over_tray_popups_with_pids(
            &tree_pids,
            (rc_flyout.left + 30, menubar.bottom - 4),
            Some(&baseline),
        ),
        "8px top seam between MenuBar and custom hover flyout must count as inside popup"
    );
    assert!(
        !is_cursor_over_tray_popups_with_pids(
            &tree_pids,
            (rc_sticker.left + 20, rc_sticker.top + 20),
            Some(&baseline),
        ),
        "excluded pre-existing sticker must not keep hover flyout session alive"
    );

    // Verify continuous async clamping (> 52ms after arming) via `arm_tray_popup_session_guard`:
    let guard_gen = cancel_active_tray_popup_guard();
    arm_tray_popup_session_guard(
        guard_gen,
        0,
        tree_pids.clone(),
        baseline.clone(),
        vec![menu_raw, flyout_raw],
        Some(menubar),
        None,
        false,
        false,
    );
    thread::sleep(Duration::from_millis(120));
    unsafe {
        let _ = PostThreadMessageW(
            ui_tid,
            WM_TEST_MOVE_POPUP,
            WPARAM(menu_raw as usize),
            LPARAM((menubar.top + 14) as isize),
        );
    }
    let mut reclamped = false;
    for _ in 0..25 {
        thread::sleep(Duration::from_millis(20));
        let mut rc_now = RECT::default();
        if unsafe { GetWindowRect(menu_hwnd, &mut rc_now) }.is_ok()
            && rc_now.top == menubar.bottom
        {
            reclamped = true;
            break;
        }
    }
    assert!(
        reclamped,
        "popup guard must continuously re-clamp async late repositionings (>120ms) back below MenuBar"
    );

    // Dismiss lingering transient popups: custom (non-`#32768`) popups own their lifetime, so the
    // shell must NEVER hide, close or fake-deactivate them (that desynchronised apps whose main
    // window was mistaken for a popup); the pre-existing `sticker` (`baseline`) is untouched.
    force_dismiss_lingering_tray_popups(
        0,
        &tree_pids,
        &[menu_raw, flyout_raw],
        &baseline,
        guard_gen,
    );
    thread::sleep(Duration::from_millis(80));
    assert!(
        unsafe { IsWindow(Some(menu_hwnd)) }.as_bool()
            && unsafe { IsWindowVisible(menu_hwnd) }.as_bool(),
        "custom popup must never be hidden or destroyed by the shell's outside-click dismiss"
    );
    assert!(
        unsafe { IsWindow(Some(flyout_hwnd)) }.as_bool()
            && unsafe { IsWindowVisible(flyout_hwnd) }.as_bool(),
        "custom hover flyout must stay alive (the app closes it on NIN_POPUPCLOSE)"
    );
    assert!(
        unsafe { IsWindowVisible(sticker_hwnd) }.as_bool(),
        "pre-existing baseline sticker must NEVER be closed or hidden"
    );

    let _ = cancel_active_tray_popup_guard();
    unsafe {
        let _ = PostThreadMessageW(ui_tid, WM_TEST_DESTROY_ALL, WPARAM(0), LPARAM(0));
    }
    let _ = ui_thread.join();
}

#[test]
fn stabilize_tray_popups_avoids_redundant_setwindowpos_and_preserves_submenu_zorder() {
    use windows::Win32::UI::WindowsAndMessaging::{
        GW_HWNDNEXT, SW_SHOWNOACTIVATE, ShowWindow, WM_WINDOWPOSCHANGED,
    };

    let _serial = LIVE_TRAY_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    static POS_CHANGED_COUNT: AtomicU32 = AtomicU32::new(0);

    unsafe extern "system" fn counting_popup_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_WINDOWPOSCHANGED {
            POS_CHANGED_COUNT.fetch_add(1, Ordering::Relaxed);
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let cls = w!("RuneTraySubmenuZOrderTestCls");
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(counting_popup_wnd_proc),
        hInstance: hinst.into(),
        lpszClassName: cls,
        ..Default::default()
    };
    let _ = unsafe { RegisterClassExW(&wc) };

    let self_pid = unsafe { GetCurrentProcessId() };
    let mut tree_pids = HashSet::new();
    tree_pids.insert(self_pid);
    let baseline = snapshot_tray_visible_hwnds_with_pids(&tree_pids);

    let mon = query_monitor_bounds_near((400, 20));
    let menubar = ScreenRectPx::new(mon.left, mon.top, mon.right, mon.top + 42);

    let parent_menu = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            cls,
            w!("ParentMenu"),
            WS_POPUP,
            mon.left + 320,
            mon.top + 14,
            200,
            260,
            None,
            None,
            Some(hinst.into()),
            None,
        )
    }
    .expect("create parent_menu");
    let child_submenu = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            cls,
            w!("ChildSubmenu"),
            WS_POPUP,
            mon.left + 510,
            mon.top + 80,
            180,
            180,
            None,
            None,
            Some(hinst.into()),
            None,
        )
    }
    .expect("create child_submenu");

    unsafe {
        let _ = ShowWindow(parent_menu, SW_SHOWNOACTIVATE);
        let _ = ShowWindow(child_submenu, SW_SHOWNOACTIVATE);
        // Place `child_submenu` explicitly on top of `parent_menu`.
        let _ = SetWindowPos(
            child_submenu,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }

    // 1st stabilization pass: clamps `parent_menu` to `y = menubar.bottom` using `SWP_NOZORDER`
    // (since it already carries `WS_EX_TOPMOST`), leaving `child_submenu` above `parent_menu`!
    let _ = stabilize_tray_popups_with_pids(
        &tree_pids,
        Some(menubar),
        false,
        false,
        Some(&baseline),
    );

    let mut rc_parent = RECT::default();
    unsafe {
        GetWindowRect(parent_menu, &mut rc_parent).expect("parent rect");
    }
    assert_eq!(rc_parent.top, menubar.bottom);

    // Verify `child_submenu` is still above `parent_menu` in Z-order (`parent_menu` was NOT
    // promoted above `child_submenu`).
    let mut cursor = child_submenu;
    let mut saw_parent_below_child = false;
    for _ in 0..64 {
        let Ok(next) = (unsafe { GetWindow(cursor, GW_HWNDNEXT) }) else {
            break;
        };
        if next.0.is_null() {
            break;
        }
        if next == parent_menu {
            saw_parent_below_child = true;
            break;
        }
        cursor = next;
    }
    assert!(
        saw_parent_below_child,
        "child cascading submenu must remain strictly above parent menu in Z-order"
    );

    // Once clamped and `WS_EX_TOPMOST`, repeated stabilization passes must be 100% no-ops
    // (zero `WM_WINDOWPOSCHANGED` / `EVENT_OBJECT_LOCATIONCHANGE` feedback loop!).
    let count_before = POS_CHANGED_COUNT.load(Ordering::Acquire);
    for _ in 0..5 {
        let _ = stabilize_tray_popups_with_pids(
            &tree_pids,
            Some(menubar),
            false,
            false,
            Some(&baseline),
        );
    }
    let count_after = POS_CHANGED_COUNT.load(Ordering::Acquire);
    assert_eq!(
        count_after, count_before,
        "stabilize_tray_popups_with_pids must not emit redundant SetWindowPos once clamped and topmost"
    );

    unsafe {
        let _ = DestroyWindow(child_submenu);
        let _ = DestroyWindow(parent_menu);
    }
}

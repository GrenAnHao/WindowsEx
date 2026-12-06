
#[test]
fn unverified_callback_probes_v4_once_after_silent_legacy_and_never_probes_verified_legacy() {
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Child, Command, Stdio};
    use windows::Win32::UI::WindowsAndMessaging::{SW_SHOWNOACTIVATE, ShowWindow};

    let _ = crate::dpi::enable_process_per_monitor_dpi_v2();
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();

    const WM_TEST_SET_MODE: u32 = WM_APP + 0x78;
    const WM_TEST_QUIT_HELPER: u32 = WM_APP + 0x79;
    // Modes: 0 = ignore all (dead callback), 1 = v4 WM_CONTEXTMENU opens popup,
    //        2 = legacy WM_LBUTTONDBLCLK opens window, 3 = v4 NIN_POPUPOPEN opens hover
    //        flyout, 4 = v4 WM_LBUTTONUP only, 5 = legacy WM_RBUTTONUP (wParam == uID).
    static HELPER_MODE: AtomicU32 = AtomicU32::new(0);
    static POPUP_HWND_SLOT: AtomicIsize = AtomicIsize::new(0);

    unsafe extern "system" fn helper_tray_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_TEST_SET_MODE {
            HELPER_MODE.store(wparam.0 as u32, Ordering::Release);
            return LRESULT(0);
        }
        if msg == WM_TEST_QUIT_HELPER {
            unsafe {
                let _ = PostThreadMessageW(GetCurrentThreadId(), WM_QUIT, WPARAM(0), LPARAM(0));
            }
            return LRESULT(0);
        }
        if msg == DEFAULT_TRAY_CALLBACK_MSG {
            let mode = HELPER_MODE.load(Ordering::Acquire);
            let pop_raw = POPUP_HWND_SLOT.load(Ordering::Acquire);
            if pop_raw != 0 {
                let pop = HWND(pop_raw as *mut c_void);
                let low = (lparam.0 as u32) & 0xFFFF;
                let high_uid = ((lparam.0 as u32) >> 16) & 0xFFFF;
                if (mode == 1 && low == WM_CONTEXTMENU && high_uid == 7)
                    || (mode == 2 && (lparam.0 as u32) == WM_LBUTTONDBLCLK && wparam.0 == 7)
                    || (mode == 3 && low == NIN_POPUPOPEN && high_uid == 7)
                    || (mode == 4 && low == WM_LBUTTONUP && high_uid == 7)
                    || (mode == 5 && (lparam.0 as u32) == WM_RBUTTONUP && wparam.0 == 7 && high_uid == 0)
                {
                    unsafe {
                        let _ = ShowWindow(pop, SW_SHOWNOACTIVATE);
                    }
                }
            }
            return LRESULT(0);
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    if std::env::var_os("RUNE_TRAY_TEST_HELPER_CHILD").is_some() {
        unsafe extern "system" fn def_popup_wnd_proc(
            hwnd: HWND,
            msg: u32,
            wparam: WPARAM,
            lparam: LPARAM,
        ) -> LRESULT {
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
        let cls = w!("TRAY");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(helper_tray_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: cls,
            ..Default::default()
        };
        let _ = unsafe { RegisterClassExW(&wc) };

        let pop_cls = w!("RuneUnverifiedPopupTestCls");
        let pop_wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(def_popup_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: pop_cls,
            ..Default::default()
        };
        let _ = unsafe { RegisterClassExW(&pop_wc) };

        let owner = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                cls,
                w!("UnverifiedAuthOwner"),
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
        .expect("create TRAY helper");
        let popup = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                pop_cls,
                w!("PopupMenu"),
                WS_POPUP,
                500,
                12,
                200,
                220,
                None,
                None,
                Some(hinst.into()),
                None,
            )
        }
        .expect("create hidden popup");
        POPUP_HWND_SLOT.store(popup.0 as isize, Ordering::Release);

        println!("HELPER_READY {} {}", owner.0 as isize, popup.0 as isize);
        let _ = std::io::stdout().flush();

        let owner_raw = owner.0 as isize;
        thread::spawn(move || {
            let mut buf = [0u8; 16];
            let _ = std::io::Read::read(&mut std::io::stdin(), &mut buf);
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(owner_raw as *mut c_void)),
                    WM_TEST_QUIT_HELPER,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        });

        let mut msg = MSG::default();
        while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        unsafe {
            let _ = DestroyWindow(popup);
            let _ = DestroyWindow(owner);
        }
        return;
    }

    struct ChildGuard(Child);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let _serial = LIVE_TRAY_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    let mut child = ChildGuard(
        Command::new(std::env::current_exe().expect("current_exe"))
            .env("RUNE_TRAY_TEST_HELPER_CHILD", "1")
            .args([
                "--exact",
                "tray::tests::unverified_callback_probes_v4_once_after_silent_legacy_and_never_probes_verified_legacy",
                "--nocapture",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("spawn external tray helper process"),
    );

    let stdout = child.0.stdout.take().expect("child stdout");
    let mut reader = BufReader::new(stdout);
    let mut owner_raw: isize = 0;
    let mut popup_raw: isize = 0;
    let mut line = String::new();
    while reader.read_line(&mut line).unwrap_or(0) > 0 {
        if let Some(rest) = line.trim().strip_prefix("HELPER_READY ") {
            let mut parts = rest.split_whitespace();
            owner_raw = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
            popup_raw = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
            break;
        }
        line.clear();
    }
    assert_ne!(owner_raw, 0, "external tray helper must report owner HWND");
    assert_ne!(popup_raw, 0, "external tray helper must report popup HWND");

    let owner_hwnd = HWND(owner_raw as *mut c_void);
    let popup_hwnd = HWND(popup_raw as *mut c_void);
    let mon = query_monitor_bounds_near((500, 12));
    let menubar = ScreenRectPx::new(mon.left, mon.top, mon.right, mon.top + 42);

    let set_mode = |m: usize| unsafe {
        let _ = SendMessageTimeoutW(
            owner_hwnd,
            WM_TEST_SET_MODE,
            WPARAM(m),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            200,
            None,
        );
    };

    // `version: 0` and NOT in `verified_tray_callbacks`, yet window class `"TRAY"` has
    // `authoritative_class == true`!
    let unverified_entry = TrayIconEntry {
        id: "nis:unverified-auth-test".into(),
        hwnd: owner_raw,
        uid: 7,
        callback_message: DEFAULT_TRAY_CALLBACK_MSG,
        version: 0,
        exe_name: String::new(),
        tooltip: "UnverifiedAuthTrayTest".into(),
        icon: None,
        guid: None,
        is_visible: true,
        is_promoted: true,
        ..Default::default()
    };

    // Case A: App ignores `0x0401` completely -> RightClick returns `NotFound` (diagnostics
    // only: the app owns its menu lifetime, NO shell-drawn substitute menu is ever shown).
    set_mode(0);
    let outcome_dead = forward_tray_click_with_anchor(
        &unverified_entry,
        TrayClickKind::RightClick,
        (520, 16),
        (520, 42),
        Some(menubar),
        None,
    )
    .expect("RightClick on dead unverified authoritative class");
    assert_eq!(
        outcome_dead,
        TrayClickOutcome::NotFound,
        "unverified authoritative_class that opens no menu must return NotFound (never a substitute menu)"
    );

    // Case B: v4-only app whose `uVersion` is UNKNOWN (`entry.version == 0`, never seen via
    // `NIM_SETVERSION`, absent from Explorer's toolbar — e.g. an elevated Electron / Qt / .NET
    // app that could not re-register through the proxy). The legacy layout is sent first and
    // ignored, so the click is replayed ONCE in v4 packing (still strictly through the callback
    // message): Delivered, popup visible, and v4 remembered as the owner's authoritative version.
    set_mode(1);
    let outcome_unverifiable_v4 = forward_tray_click_with_anchor(
        &unverified_entry,
        TrayClickKind::RightClick,
        (520, 16),
        (520, 42),
        Some(menubar),
        None,
    )
    .expect("RightClick on unknown-version v4-only class");
    assert_eq!(
        outcome_unverifiable_v4,
        TrayClickOutcome::Delivered,
        "an unknown-version v4-only owner MUST be probed with v4 packing after the legacy layout is ignored"
    );
    for _ in 0..20 {
        if unsafe { IsWindowVisible(popup_hwnd) }.as_bool() {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        unsafe { IsWindowVisible(popup_hwnd) }.as_bool(),
        "the v4 probe must open the v4-only app's menu"
    );
    assert_eq!(
        lookup_verified_tray_callback(&unverified_entry),
        Some((DEFAULT_TRAY_CALLBACK_MSG, NOTIFYICON_VERSION_4, true)),
        "a successful v4 probe must cache NOTIFYICON_VERSION_4 as verified"
    );
    let _ = cancel_active_tray_popup_guard();
    unsafe {
        let _ = ShowWindowAsync(popup_hwnd, SW_HIDE);
    }
    for _ in 0..20 {
        if !unsafe { IsWindowVisible(popup_hwnd) }.as_bool() {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    if let Ok(mut guard) = verified_tray_callbacks().write() {
        guard.remove(&unverified_entry.id);
        guard.remove(&format!("hwnd:{owner_raw:#x}:uid:7"));
    }


    // Case B2: classic legacy Win32 tray app (`WM_RBUTTONUP` with `wParam == uID`) opened by
    // the same unverified entry -> legacy layout is the correct protocol: Delivered, popup
    // visible and clamped flush to `menubar.bottom`.
    set_mode(5);
    let outcome_legacy = forward_tray_click_with_anchor(
        &unverified_entry,
        TrayClickKind::RightClick,
        (520, 16),
        (520, 42),
        Some(menubar),
        None,
    )
    .expect("RightClick legacy protocol");
    assert_eq!(outcome_legacy, TrayClickOutcome::Delivered);
    let mut rc_pop = RECT::default();
    unsafe {
        GetWindowRect(popup_hwnd, &mut rc_pop).expect("popup rect");
    }
    assert_eq!(
        rc_pop.top, menubar.bottom,
        "legacy popup must also be clamped flush to menubar.bottom"
    );
    let _ = cancel_active_tray_popup_guard();
    unsafe {
        let _ = ShowWindowAsync(popup_hwnd, SW_HIDE);
    }
    for _ in 0..20 {
        if !unsafe { IsWindowVisible(popup_hwnd) }.as_bool() {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    if let Ok(mut guard) = verified_tray_callbacks().write() {
        guard.remove(&unverified_entry.id);
        guard.remove(&format!("hwnd:{owner_raw:#x}:uid:7"));
    }

    // Case C: Classic Win32 tray app that ignores `WM_LBUTTONUP` / `NIN_SELECT` and only shows
    // its window on `WM_LBUTTONDBLCLK`!
    set_mode(2);
    let outcome_dbl = forward_tray_click_with_anchor(
        &unverified_entry,
        TrayClickKind::LeftClick,
        (520, 16),
        (520, 42),
        Some(menubar),
        None,
    )
    .expect("LeftClick dblclk escalation");
    assert_eq!(outcome_dbl, TrayClickOutcome::Delivered);
    assert!(
        unsafe { IsWindowVisible(popup_hwnd) }.as_bool(),
        "LeftClick on unverified silent icon must try WM_LBUTTONDBLCLK (through the callback message) to wake double-click-only tray apps"
    );
    let _ = cancel_active_tray_popup_guard();
    unsafe {
        let _ = ShowWindowAsync(popup_hwnd, SW_HIDE);
    }
    for _ in 0..20 {
        if !unsafe { IsWindowVisible(popup_hwnd) }.as_bool() {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }

    // Case D: Cross-process `forward_tray_hover_open` on an already-running unverified
    // (`version == 0`) tray app delivers `NIN_POPUPOPEN` to open its custom hover flyout, and
    // `dismiss_lingering_hover_popups_excluding` never destroys or hides that app-owned flyout.
    set_mode(3);
    let baseline_hover = snapshot_tray_app_visible_hwnds(&unverified_entry);
    assert!(
        forward_tray_hover_open(&unverified_entry, (520, 16), (520, 42)),
        "forward_tray_hover_open must succeed on cross-process tray helper"
    );
    for _ in 0..25 {
        if unsafe { IsWindowVisible(popup_hwnd) }.as_bool() {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        unsafe { IsWindowVisible(popup_hwnd) }.as_bool(),
        "unverified version==0 hover open must emit NIN_POPUPOPEN and materialize custom hover flyout"
    );
    assert!(forward_tray_hover_leave(&unverified_entry, (100, 300)));
    dismiss_lingering_hover_popups_excluding(&unverified_entry, &baseline_hover);
    thread::sleep(Duration::from_millis(60));
    assert!(
        unsafe { IsWindow(Some(popup_hwnd)) }.as_bool(),
        "dismiss_lingering_hover_popups_excluding must never destroy an app-owned hover flyout"
    );
    unsafe {
        let _ = ShowWindowAsync(popup_hwnd, SW_HIDE);
    }
    for _ in 0..20 {
        if !unsafe { IsWindowVisible(popup_hwnd) }.as_bool() {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }

    // Case E: `NIM_MODIFY(NIF_MESSAGE)` recorded `callback_verified = true` WITHOUT
    // `version_verified` (`(DEFAULT_TRAY_CALLBACK_MSG, 0, false)`) and the app only reacts to
    // `NOTIFYICON_VERSION_4` `WM_LBUTTONUP` (`HIWORD(lParam) == 7`). The legacy button events
    // are ignored, so the single v4 probe (`LBUTTONDOWN -> LBUTTONUP -> NIN_SELECT` through the
    // callback message) wakes it and caches v4.
    if let Ok(mut guard) = verified_tray_callbacks().write() {
        guard.clear();
    }
    let mod_verified_entry = TrayIconEntry {
        id: "proxy:nim-modify-unverified-ver-test".into(),
        ..unverified_entry.clone()
    };
    record_verified_tray_callback(
        &mod_verified_entry.id,
        owner_raw,
        7,
        DEFAULT_TRAY_CALLBACK_MSG,
        0,
        false,
    );
    set_mode(4);
    let outcome_v4_left = forward_tray_click_with_anchor(
        &mod_verified_entry,
        TrayClickKind::LeftClick,
        (520, 16),
        (520, 42),
        Some(menubar),
        None,
    )
    .expect("LeftClick on callback_verified && !version_verified");
    assert_eq!(
        outcome_v4_left,
        TrayClickOutcome::Delivered,
        "the ignored legacy layout must be followed by exactly one v4 probe"
    );
    for _ in 0..20 {
        if unsafe { IsWindowVisible(popup_hwnd) }.as_bool() {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        unsafe { IsWindowVisible(popup_hwnd) }.as_bool(),
        "the v4 probe must wake a v4-only app even when callback_verified==true"
    );
    assert_eq!(
        lookup_verified_tray_callback(&mod_verified_entry),
        Some((DEFAULT_TRAY_CALLBACK_MSG, NOTIFYICON_VERSION_4, true)),
        "a successful v4 probe must cache NOTIFYICON_VERSION_4 as verified"
    );
    let _ = cancel_active_tray_popup_guard();
    unsafe {
        let _ = ShowWindowAsync(popup_hwnd, SW_HIDE);
    }
    for _ in 0..20 {
        if !unsafe { IsWindowVisible(popup_hwnd) }.as_bool() {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }

    // Case G (Logitech G HUB guard): an owner whose version was AUTHORITATIVELY read as legacy
    // (`version_verified == true`, `version == 0`) is never probed with v4 packing, even if it
    // stays silent: no popup, `NotFound`, and the table keeps the verified legacy version.
    if let Ok(mut guard) = verified_tray_callbacks().write() {
        guard.clear();
    }
    let legacy_verified_entry = TrayIconEntry {
        id: "proxy:verified-legacy-test".into(),
        ..unverified_entry.clone()
    };
    record_verified_tray_callback(
        &legacy_verified_entry.id,
        owner_raw,
        7,
        DEFAULT_TRAY_CALLBACK_MSG,
        0,
        true,
    );
    set_mode(1);
    let outcome_verified_legacy = forward_tray_click_with_anchor(
        &legacy_verified_entry,
        TrayClickKind::RightClick,
        (520, 16),
        (520, 42),
        Some(menubar),
        None,
    )
    .expect("RightClick on authoritatively-legacy owner");
    assert_eq!(
        outcome_verified_legacy,
        TrayClickOutcome::NotFound,
        "an authoritatively-legacy owner is never probed with v4 packing"
    );
    assert!(
        !unsafe { IsWindowVisible(popup_hwnd) }.as_bool(),
        "no v4 packing may reach an authoritatively-legacy owner"
    );
    assert_eq!(
        lookup_verified_tray_callback(&legacy_verified_entry),
        Some((DEFAULT_TRAY_CALLBACK_MSG, 0, true)),
        "the verified legacy version must survive a silent click"
    );
    // Drop the hwnd-keyed legacy record so Case F starts from a clean identity table.
    if let Ok(mut guard) = verified_tray_callbacks().write() {
        guard.clear();
    }


    // Case F: the SAME v4-only app with an authoritatively known `version == 4` (read from
    // ToolbarWindow32 `TRAYDATA`) receives the exact v4 packing: Delivered + popup visible.
    set_mode(1);
    let known_v4_entry = TrayIconEntry {
        id: "proxy:known-v4-test".into(),
        version: NOTIFYICON_VERSION_4,
        ..unverified_entry.clone()
    };
    let outcome_known_v4 = forward_tray_click_with_anchor(
        &known_v4_entry,
        TrayClickKind::RightClick,
        (520, 16),
        (520, 42),
        Some(menubar),
        None,
    )
    .expect("RightClick with authoritative version == 4");
    assert_eq!(outcome_known_v4, TrayClickOutcome::Delivered);
    for _ in 0..10 {
        if unsafe { IsWindowVisible(popup_hwnd) }.as_bool() {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        unsafe { IsWindowVisible(popup_hwnd) }.as_bool(),
        "authoritative u_version == 4 must deliver MAKEWPARAM(anchor) / MAKELPARAM(WM_CONTEXTMENU, uid)"
    );
    let _ = cancel_active_tray_popup_guard();
    unsafe {
        let _ = ShowWindowAsync(popup_hwnd, SW_HIDE);
    }
    if let Ok(mut guard) = verified_tray_callbacks().write() {
        guard.clear();
    }

    unsafe {
        let _ = PostMessageW(Some(owner_hwnd), WM_TEST_QUIT_HELPER, WPARAM(0), LPARAM(0));
    }
    drop(child.0.stdin.take());
    let _ = child.0.wait();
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
        tid: 0,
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
fn real_win32_trackpopupmenu_32768_clamps_below_menubar_and_dismisses_modal_loop() {
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, DestroyMenu, MF_STRING, TPM_LEFTALIGN, TPM_RETURNCMD,
        TPM_TOPALIGN, TrackPopupMenu,
    };

    let _serial = LIVE_TRAY_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    const WM_OPEN_REAL_MENU: u32 = WM_APP + 0x81;
    const WM_QUIT_MENU_THREAD: u32 = WM_APP + 0x82;

    let menu_exited = Arc::new(AtomicBool::new(false));
    let menu_exited_flag = Arc::clone(&menu_exited);
    let (tx, rx) = mpsc::sync_channel::<u32>(1);

    let menu_thread = thread::spawn(move || {
        let tid = unsafe { GetCurrentThreadId() };
        let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
        let owner = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!("RealMenuOwner"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                Some(HWND_MESSAGE),
                None,
                Some(hinst.into()),
                None,
            )
        }
        .expect("create HWND_MESSAGE menu owner");
        let hmenu = unsafe { CreatePopupMenu() }.expect("CreatePopupMenu");
        unsafe {
            let _ = AppendMenuW(hmenu, MF_STRING, 101, w!("Open Main Window"));
            let _ = AppendMenuW(hmenu, MF_STRING, 102, w!("Quit Application"));
        }

        let _ = tx.send(tid);

        let mut msg = MSG::default();
        while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
            if msg.message == WM_OPEN_REAL_MENU {
                let _ = unsafe { SetForegroundWindow(owner) };
                let _ = unsafe {
                    TrackPopupMenu(
                        hmenu,
                        TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD,
                        460,
                        10,
                        Some(0),
                        owner,
                        None,
                    )
                };
                menu_exited_flag.store(true, Ordering::Release);
                continue;
            }
            if msg.message == WM_QUIT_MENU_THREAD {
                break;
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        unsafe {
            let _ = DestroyMenu(hmenu);
            let _ = DestroyWindow(owner);
        }
    });

    let menu_tid = rx.recv().expect("menu thread tid");
    let self_pid = unsafe { GetCurrentProcessId() };
    let mut tree_pids = HashSet::new();
    tree_pids.insert(self_pid);
    let baseline = snapshot_tray_visible_hwnds_with_pids(&tree_pids);

    let mon = query_monitor_bounds_near((460, 10));
    let menubar = ScreenRectPx::new(mon.left, mon.top, mon.right, mon.top + 42);

    unsafe {
        PostThreadMessageW(menu_tid, WM_OPEN_REAL_MENU, WPARAM(0), LPARAM(0))
            .expect("post WM_OPEN_REAL_MENU");
    }

    let mut clamped_menu_hwnd: Option<HWND> = None;
    for _ in 0..30 {
        thread::sleep(Duration::from_millis(15));
        let found = stabilize_tray_popups_with_pids(
            &tree_pids,
            Some(menubar),
            true,
            false,
            Some(&baseline),
        );
        for raw in found {
            let h = HWND(raw as *mut c_void);
            if read_hwnd_class(h) == "#32768" {
                clamped_menu_hwnd = Some(h);
                break;
            }
        }
        if clamped_menu_hwnd.is_some() {
            break;
        }
    }

    let menu_hwnd = clamped_menu_hwnd.expect("real #32768 TrackPopupMenu window must appear");
    let mut rc = RECT::default();
    unsafe {
        GetWindowRect(menu_hwnd, &mut rc).expect("menu GetWindowRect");
    }
    assert_eq!(
        rc.top, menubar.bottom,
        "real #32768 TrackPopupMenu opened at y=10 must clamp flush to menubar.bottom"
    );

    // Dismiss with `owner_hwnd = 0`: `GetGUIThreadInfo(tid).hwndMenuOwner` + `WM_CANCELMODE`
    // must cleanly terminate the blocking `TrackPopupMenu` modal loop!
    let dismiss_gen = cancel_active_tray_popup_guard();
    force_dismiss_lingering_tray_popups(
        0,
        &tree_pids,
        &[menu_hwnd.0 as isize],
        &baseline,
        dismiss_gen,
    );

    for _ in 0..30 {
        if menu_exited.load(Ordering::Acquire) {
            break;
        }
        thread::sleep(Duration::from_millis(15));
    }
    assert!(
        menu_exited.load(Ordering::Acquire),
        "force_dismiss_lingering_tray_popups must cleanly exit blocking TrackPopupMenu modal loop"
    );

    unsafe {
        let _ = PostThreadMessageW(menu_tid, WM_QUIT_MENU_THREAD, WPARAM(0), LPARAM(0));
    }
    let _ = menu_thread.join();
}

/// Regression: a classic Win32 tray app that answers `WM_RBUTTONUP` with
/// `SetForegroundWindow` + `TrackPopupMenu` must keep its native `#32768` menu open after the
/// MenuBar forwards the right-click (previously the post-click stabilizer foregrounded the menu
/// window through `AttachThreadInput`, which ended the modal menu loop instantly).
#[test]
fn forwarded_right_click_keeps_native_trackpopupmenu_open() {
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, DestroyMenu, MF_STRING, TPM_LEFTALIGN, TPM_RETURNCMD,
        TPM_TOPALIGN, TrackPopupMenu,
    };

    let _serial = LIVE_TRAY_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _ = cancel_active_tray_popup_guard();

    const CB_MSG: u32 = WM_USER + 0x77;
    static MENU_EXITED: AtomicBool = AtomicBool::new(false);
    static MENU_OPENED: AtomicBool = AtomicBool::new(false);
    static CB_SEEN: AtomicU32 = AtomicU32::new(0);
    static LAST_LP: AtomicIsize = AtomicIsize::new(0);
    CB_SEEN.store(0, Ordering::Release);
    MENU_EXITED.store(false, Ordering::Release);
    MENU_OPENED.store(false, Ordering::Release);

    unsafe extern "system" fn native_menu_owner_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == CB_MSG {
            CB_SEEN.fetch_add(1, Ordering::AcqRel);
            LAST_LP.store(lparam.0, Ordering::Release);
        }
        if msg == CB_MSG && (lparam.0 as u32 & 0xFFFF) == WM_RBUTTONUP {
            if let Ok(hmenu) = unsafe { CreatePopupMenu() } {
                unsafe {
                    let _ = AppendMenuW(hmenu, MF_STRING, 101, w!("Open"));
                    let _ = AppendMenuW(hmenu, MF_STRING, 102, w!("Quit"));
                    // No `SetForegroundWindow` here: inside the test harness it can block on a
                    // stale foreground window left by an earlier test's helper thread.
                }
                MENU_OPENED.store(true, Ordering::Release);
                let _ = unsafe {
                    TrackPopupMenu(
                        hmenu,
                        TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD,
                        460,
                        10,
                        Some(0),
                        hwnd,
                        None,
                    )
                };
                MENU_EXITED.store(true, Ordering::Release);
                unsafe {
                    let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
                    let _ = DestroyMenu(hmenu);
                }
            }
            return LRESULT(0);
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    let (tx, rx) = mpsc::sync_channel::<(u32, isize)>(1);
    let menu_thread = thread::spawn(move || {
        let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
        let class_name = w!("RuneNativeMenuTrayOwner");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(native_menu_owner_proc),
            hInstance: hinst.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        let _ = unsafe { RegisterClassExW(&wc) };
        let owner = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                class_name,
                w!("NativeMenuTrayOwner"),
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
        }
        .expect("native menu tray owner");
        let _ = tx.send((unsafe { GetCurrentThreadId() }, owner.0 as isize));
        let mut msg = MSG::default();
        while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        unsafe {
            let _ = DestroyWindow(owner);
        }
    });
    let (menu_tid, owner_raw) = rx.recv().expect("owner thread");

    let exe = std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let entry = TrayIconEntry {
        id: "test:native-menu-survives".into(),
        hwnd: owner_raw,
        uid: 1,
        callback_message: CB_MSG,
        version: 0,
        exe_name: exe,
        tooltip: "NativeMenuTray".into(),
        icon: None,
        guid: None,
        is_visible: true,
        is_promoted: true,
        ..Default::default()
    };
    record_verified_tray_callback(&entry.id, owner_raw, 1, CB_MSG, 0, true);

    let mon = query_monitor_bounds_near((460, 10));
    let menubar = ScreenRectPx::new(mon.left, mon.top, mon.right, mon.top + 42);
    let outcome = forward_tray_click_with_anchor(
        &entry,
        TrayClickKind::RightClick,
        (460, 10),
        (460, menubar.bottom),
        Some(menubar),
        None,
    )
    .expect("right-click forwarding");
    assert_eq!(outcome, TrayClickOutcome::Delivered);

    for _ in 0..40 {
        if MENU_OPENED.load(Ordering::Acquire) {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        MENU_OPENED.load(Ordering::Acquire),
        "app must receive WM_RBUTTONUP (outcome={outcome:?}, verified={:?}, owner_alive={}, thread_done={}, cb_seen={}, last_lp={:#x})",
        lookup_verified_tray_callback(&entry),
        unsafe { IsWindow(Some(HWND(owner_raw as *mut c_void))) }.as_bool(),
        menu_thread.is_finished(),
        CB_SEEN.load(Ordering::Acquire),
        LAST_LP.load(Ordering::Acquire)
    );
    // Let the stabilizer burst + session guard run their activation / clamping passes.
    thread::sleep(Duration::from_millis(400));
    assert!(
        !MENU_EXITED.load(Ordering::Acquire) && tray_owner_thread_in_menu_mode(owner_raw),
        "native #32768 menu must stay open after the forwarded right-click"
    );

    let _ = cancel_active_tray_popup_guard();
    unsafe {
        let _ = SendMessageTimeoutW(
            HWND(owner_raw as *mut c_void),
            WM_CANCELMODE,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            200,
            None,
        );
    }
    for _ in 0..30 {
        if MENU_EXITED.load(Ordering::Acquire) {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    unsafe {
        let _ = PostThreadMessageW(menu_tid, WM_QUIT, WPARAM(0), LPARAM(0));
    }
    let _ = menu_thread.join();
}


/// Pure `NIM_DELETE` eviction matrix: a transient delete of one icon never wipes a sibling
/// of the same executable, regardless of whether Explorer's tray is rendering.
#[test]
fn nis_delete_eviction_matrix_preserves_siblings_and_prunes_single_icon_apps() {
    let base = NisDeleteEvictionInput {
        row_hwnd: 0x1001,
        row_uid: 1,
        row_has_guid: true,
        row_guid_matches_deleted: false,
        row_same_exe: true,
        del_hwnd: 0x1001,
        del_uid: 99,
        del_has_guid: false,
        has_sibling_icon: true,
        explorer_rendering: true,
        row_registered_in_explorer: false,
    };
    // Sibling uid=1 of the deleted uid=99: kept even though Explorer renders and the fake
    // hwnd is not registered (this is exactly the regression scenario).
    assert!(!nis_delete_evicts_row(&base));
    assert!(!nis_delete_evicts_row(&NisDeleteEvictionInput {
        explorer_rendering: false,
        ..base
    }));
    // Exact identity is always evicted: hwnd + uid.
    assert!(nis_delete_evicts_row(&NisDeleteEvictionInput {
        row_uid: 99,
        ..base
    }));
    // Exact identity via GUID.
    assert!(nis_delete_evicts_row(&NisDeleteEvictionInput {
        row_guid_matches_deleted: true,
        del_has_guid: true,
        ..base
    }));
    // Unbound `uid == 0` placeholder row for the same hwnd is evicted (no GUID on the row).
    assert!(nis_delete_evicts_row(&NisDeleteEvictionInput {
        row_uid: 0,
        row_has_guid: false,
        ..base
    }));
    // Single-icon app (no sibling anywhere): while Explorer renders and no longer reports the
    // icon, the stale same-exe row is evicted.
    let single = NisDeleteEvictionInput {
        has_sibling_icon: false,
        ..base
    };
    assert!(nis_delete_evicts_row(&single));
    // ...but never while Explorer's tray is hidden (every probe answers "missing" then).
    assert!(!nis_delete_evicts_row(&NisDeleteEvictionInput {
        explorer_rendering: false,
        ..single
    }));
    // ...and never while Explorer still reports the icon as registered.
    assert!(!nis_delete_evicts_row(&NisDeleteEvictionInput {
        row_registered_in_explorer: true,
        ..single
    }));
    // Unbound (hwnd == 0) row of a single-icon app is evicted on a delete by hwnd as well.
    assert!(nis_delete_evicts_row(&NisDeleteEvictionInput {
        row_hwnd: 0,
        row_has_guid: false,
        ..single
    }));
    // A sibling keeps that unbound row alive.
    assert!(!nis_delete_evicts_row(&NisDeleteEvictionInput {
        row_hwnd: 0,
        row_has_guid: false,
        ..base
    }));
    // Different executable: never touched.
    assert!(!nis_delete_evicts_row(&NisDeleteEvictionInput {
        row_same_exe: false,
        ..single
    }));
}
#[test]
fn proxy_nim_delete_of_transient_uid_preserves_sibling_nis_icon_of_same_exe() {
    let main_nis = NisItemMeta {
        is_promoted: true,
        explicit_reg_promoted: Some(true),
        ui_order: None,
        rect_verified: true,
        uia_verified: true,
        helper_verified: false,
        dedicated_tray_verified: false,
        has_icon_snapshot: false,
        explorer_allowlisted_guid: None,
        bluetooth_live_verified: false,
        process_live_verified: false,
        entry: TrayIconEntry {
            id: "guid:aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee".into(),
            hwnd: 0x1001,
            uid: 1,
            callback_message: 0x8001,
            version: NOTIFYICON_VERSION_4,
            exe_name: r"C:\Apps\MultiTray\MultiTray.exe".into(),
            tooltip: "MultiTray Main".into(),
            icon: None,
            guid: Some("aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee".into()),
            is_visible: true,
            is_promoted: true,
            ..Default::default()
        },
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
        cached_nis_items: vec![main_nis],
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
    };

    // Deleting a transient secondary notification icon (`hwnd = 0x1001, uid = 99`) when
    // `proxy_items` has no sibling record MUST NOT wipe out `uid = 1` in `cached_nis_items`.
    let del_ev = ParsedShellTrayEvent {
        dw_message: NIM_DELETE.0,
        cb_size: 0,
        hwnd: 0x1001,
        uid: 99,
        flags: 0,
        callback_message: 0,
        hicon: 0,
        tooltip: None,
        dw_state: None,
        dw_state_mask: None,
        version: None,
        guid: None,
    };
    let _ = state.upsert_from_proxy(
        &del_ev,
        None,
        r"C:\Apps\MultiTray\MultiTray.exe".into(),
        true,
    );
    assert_eq!(
        state.cached_nis_items.len(),
        1,
        "NIM_DELETE of transient uid=99 must preserve main uid=1 NIS icon of the same exe"
    );
    assert_eq!(state.cached_nis_items[0].entry.uid, 1);
}

#[test]
fn non_topmost_submenu_zorder_hover_click_guard_isolation_and_frameless_main_window_filter() {
    use windows::Win32::UI::WindowsAndMessaging::{GW_HWNDNEXT, SW_SHOWNOACTIVATE, ShowWindow};

    // 1. Pure filter verification: frameless main windows (`WeChatMainWndForPC`, `WS_THICKFRAME`,
    //    `"MyAppTrayClientWnd"`, `WS_MINIMIZEBOX`) must NOT be classified as transient tray popups!
    assert!(
        !is_tray_popup_or_flyout_candidate(
            "WeChatMainWndForPC",
            WS_POPUP.0,
            0,
            false,
            1200,
            900,
            2880,
            1800,
        ),
        "frameless 1200x900 main window on 2880x1800 2x display must NOT be treated as tray popup"
    );
    assert!(
        !is_tray_popup_or_flyout_candidate(
            "Chrome_WidgetWin_1",
            WS_POPUP.0 | WS_THICKFRAME.0,
            0,
            false,
            700,
            500,
            2560,
            1440,
        ),
        "resizable WS_THICKFRAME frameless main window must NOT be treated as tray popup"
    );
    assert!(
        !is_tray_popup_or_flyout_candidate(
            "MyAppTrayClientWnd",
            WS_POPUP.0,
            0,
            false,
            840,
            560,
            1920,
            1080,
        ),
        "taskbar-eligible main window with 'Tray' in class name must NOT be treated as tray popup"
    );
    assert!(
        !is_tray_popup_or_flyout_candidate(
            "CustomOwnedDialog",
            WS_POPUP.0 | WS_MINIMIZEBOX.0,
            0,
            true,
            320,
            220,
            1920,
            1080,
        ),
        "window with WS_MINIMIZEBOX must never be treated as transient tray popup"
    );
    assert!(
        is_tray_popup_or_flyout_candidate(
            "CustomTrayFlyoutCard",
            WS_POPUP.0,
            0,
            false,
            320,
            240,
            1920,
            1080,
        ),
        "compact fixed-size borderless flyout card must remain classified as tray popup"
    );

    // 2. Non-topmost parent menu + cascading child submenu promoted to `HWND_TOPMOST` on first
    //    discovery MUST preserve `child_submenu` strictly ABOVE `parent_menu` in Z-order!
    let _serial = LIVE_TRAY_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _ = cancel_active_tray_popup_guard();

    unsafe extern "system" fn test_popup_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let cls = w!("RuneNonTopmostSubmenuZOrderCls");
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(test_popup_wnd_proc),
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
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            cls,
            w!("NonTopmostParentMenu"),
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
    .expect("create non-topmost parent_menu");
    let child_submenu = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            cls,
            w!("NonTopmostChildSubmenu"),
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
    .expect("create non-topmost child_submenu");

    unsafe {
        let _ = ShowWindow(parent_menu, SW_SHOWNOACTIVATE);
        let _ = ShowWindow(child_submenu, SW_SHOWNOACTIVATE);
        let _ = SetWindowPos(
            child_submenu,
            None,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }

    let _ = stabilize_tray_popups_with_pids(
        &tree_pids,
        Some(menubar),
        false,
        false,
        Some(&baseline),
    );

    let parent_ex = unsafe { GetWindowLongPtrW(parent_menu, GWL_EXSTYLE) } as u32;
    let child_ex = unsafe { GetWindowLongPtrW(child_submenu, GWL_EXSTYLE) } as u32;
    assert_ne!(parent_ex & WS_EX_TOPMOST.0, 0);
    assert_ne!(child_ex & WS_EX_TOPMOST.0, 0);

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
        "promoting initially non-topmost parent + submenu to HWND_TOPMOST must keep child_submenu on top"
    );

    // 3. Delayed hover-leave cleanup MUST NEVER cancel or dismiss an active click-session guard!
    let click_gen = cancel_active_tray_popup_guard();
    arm_tray_popup_session_guard(
        click_gen,
        parent_menu.0 as isize,
        tree_pids.clone(),
        baseline.clone(),
        vec![parent_menu.0 as isize],
        Some(menubar),
        None,
        true,
        false,
    );
    for _ in 0..25 {
        if ACTIVE_TRAY_POPUP_GUARD_TID.load(Ordering::Acquire) != 0 {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert_ne!(ACTIVE_TRAY_POPUP_GUARD_TID.load(Ordering::Acquire), 0);

    let self_entry = TrayIconEntry {
        id: "test:click-vs-hover-isolation".into(),
        hwnd: parent_menu.0 as isize,
        uid: 1,
        callback_message: DEFAULT_TRAY_CALLBACK_MSG,
        version: NOTIFYICON_VERSION_4,
        exe_name: String::new(),
        tooltip: "IsolationTest".into(),
        icon: None,
        guid: None,
        is_visible: true,
        is_promoted: true,
        ..Default::default()
    };
    dismiss_lingering_hover_popups_excluding(&self_entry, &baseline);
    assert!(
        unsafe { IsWindowVisible(parent_menu) }.as_bool(),
        "hover-leave cleanup must never dismiss an active click-session context menu"
    );
    assert_eq!(
        ACTIVE_TRAY_POPUP_GUARD_GEN.load(Ordering::Acquire),
        click_gen,
        "hover-leave cleanup must never cancel an active click-session popup guard"
    );

    let _ = cancel_active_tray_popup_guard();
    unsafe {
        let _ = DestroyWindow(child_submenu);
        let _ = DestroyWindow(parent_menu);
    }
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

    let drops = Arc::new(AtomicUsize::new(0));
    let canary = DropCanary(Arc::clone(&drops));
    let state = Arc::new(Mutex::new(TrayState {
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
        on_change: Arc::new(move |_| {
            let _ = &canary;
        }),
    }));
    let data = Arc::new(TrayProxyWindowData {
        state,
        screen_rects: Arc::new(RwLock::new(TrayScreenRectMap::default())),
        proxy_identities: Arc::new(RwLock::new(Vec::new())),
        icon_target_px: 32,
        pending: Arc::new(Mutex::new(Vec::new())),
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
        drops.load(Ordering::Acquire),
        0,
        "TrayProxyWindowData must stay alive while outer stack frame holds Arc"
    );
    assert_eq!(outer_data.icon_target_px, 32);
    drop(outer_data);
    assert_eq!(
        drops.load(Ordering::Acquire),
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
    unsafe {
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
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
fn process_session_check_rejects_session0_and_inaccessible_system_services() {
    assert!(!process_matches_desktop_session(Some(1), None));
    assert!(!process_matches_desktop_session(Some(1), Some(0)));
    assert!(!process_matches_desktop_session(Some(1), Some(2)));
    assert!(process_matches_desktop_session(Some(1), Some(1)));
    assert!(process_matches_desktop_session(None, None));
    assert!(process_matches_desktop_session(Some(0), None));

    // Live kernel verification: our own process belongs to our desktop session, whereas
    // Session-0 SYSTEM (PID 4) must be rejected when our desktop session is non-zero.
    let self_pid = unsafe { GetCurrentProcessId() };
    let self_session = current_desktop_session_id();
    assert!(is_pid_in_current_desktop_session(self_pid, self_session));
    if self_session.is_some() {
        assert!(
            !is_pid_in_current_desktop_session(4, self_session),
            "Session-0 SYSTEM PID 4 must never be admitted as a desktop session process"
        );
    }
}

#[test]
fn proxy_nim_delete_with_hwnd_evicts_unbound_and_zero_uid_cached_nis_items() {
    let _serial = LIVE_TRAY_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let exe = r"C:\Apps\Everything\Everything.exe";
    let unbound_nis = NisItemMeta {
        is_promoted: true,
        explicit_reg_promoted: Some(true),
        ui_order: None,
        rect_verified: true,
        uia_verified: false,
        helper_verified: false,
        dedicated_tray_verified: false,
        has_icon_snapshot: false,
        explorer_allowlisted_guid: None,
        bluetooth_live_verified: false,
        process_live_verified: false,
        entry: TrayIconEntry {
            id: "nis:everything-unbound".into(),
            hwnd: 0,
            uid: 0,
            callback_message: 0,
            version: 0,
            exe_name: exe.into(),
            tooltip: "Everything".into(),
            icon: None,
            guid: None,
            is_visible: true,
            is_promoted: true,
            ..Default::default()
        },
    };
    let zero_uid_nis = NisItemMeta {
        is_promoted: false,
        explicit_reg_promoted: Some(false),
        ui_order: None,
        rect_verified: true,
        uia_verified: false,
        helper_verified: false,
        dedicated_tray_verified: false,
        has_icon_snapshot: false,
        explorer_allowlisted_guid: None,
        bluetooth_live_verified: false,
        process_live_verified: false,
        entry: TrayIconEntry {
            id: "nis:everything-zero-uid".into(),
            hwnd: 0x4444,
            uid: 0,
            callback_message: WM_USER + 1,
            version: 0,
            exe_name: exe.into(),
            tooltip: "Everything".into(),
            icon: None,
            guid: None,
            is_visible: true,
            is_promoted: false,
            ..Default::default()
        },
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
        cached_nis_items: vec![unbound_nis, zero_uid_nis],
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
        nis_explorer_reachable: true,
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
    };

    // Even if `resolve_exe_path_for_hwnd` returned empty (process exiting / elevated) and
    // `ev.uid` differs from `0`, `NIM_DELETE` recovers `effective_exe` from `cached_nis_items`
    // and evicts both the matching `uid == 0` entry and the unbound `hwnd == 0` entry.
    let del_ev = ParsedShellTrayEvent {
        dw_message: NIM_DELETE.0,
        cb_size: 976,
        hwnd: 0x4444,
        uid: 100,
        flags: 0,
        callback_message: 0,
        hicon: 0,
        tooltip: None,
        dw_state: None,
        dw_state_mask: None,
        version: None,
        guid: None,
    };
    let _ = state.upsert_from_proxy(&del_ev, None, String::new(), true);
    assert!(
        state.cached_nis_items.is_empty(),
        "NIM_DELETE must evict both unbound (hwnd=0) and zero-uid NIS entries of the same exe"
    );
    let norm_exe = normalize_path_key(Path::new(exe));
    assert!(
        state
            .deleted_identities
            .contains(&format!("exe:{norm_exe}")),
        "evicted unbound NIS entry must tombstone exe key until NIM_ADD"
    );

    // Fresh NIM_ADD from the same exe must clear the `exe:` tombstone.
    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let live_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("EverythingReadd"),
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
        .expect("CreateWindowExW")
    };
    let add_ev = ParsedShellTrayEvent {
        dw_message: NIM_ADD.0,
        cb_size: 976,
        hwnd: live_hwnd.0 as isize,
        uid: 100,
        flags: NIF_MESSAGE_FLAG | NIF_TIP_FLAG,
        callback_message: WM_USER + 1,
        hicon: 0,
        tooltip: Some("Everything".into()),
        dw_state: None,
        dw_state_mask: None,
        version: None,
        guid: None,
    };
    let after_add = state
        .upsert_from_proxy(&add_ev, None, exe.into(), true)
        .expect("NIM_ADD must commit recreated icon");
    assert_eq!(after_add.len(), 1);
    assert!(
        !state
            .deleted_identities
            .contains(&format!("exe:{norm_exe}")),
        "NIM_ADD must clear exe tombstone"
    );
    unsafe {
        let _ = DestroyWindow(live_hwnd);
    }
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
fn tray_tracker_finite_timeout_loop_prunes_destroyed_window_without_registry_event() {
    use windows::Win32::UI::Shell::{
        NIF_GUID, NIF_MESSAGE, NIF_TIP, NOTIFYICONDATAW, Shell_NotifyIconW,
    };

    let _serial = LIVE_TRAY_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    let tracker = TrayTracker::start_with_proxy(|_| {}, true, true, false)
        .expect("TrayTracker should start");

    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let owner_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("TrayCrashLivenessOwner"),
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
        .expect("CreateWindowExW(TrayCrashLivenessOwner)")
    };
    let guid = GUID::from_u128(0x31415926_5358_4979_A323_846264338327);
    let guid_str = format_guid(&guid).expect("guid string");
    let mut tip = [0u16; 128];
    for (i, ch) in "CrashPruneProbe".encode_utf16().enumerate() {
        tip[i] = ch;
    }
    let nid = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: owner_hwnd,
        uID: 77,
        uFlags: NIF_MESSAGE | NIF_TIP | NIF_GUID,
        uCallbackMessage: WM_USER + 0x77,
        szTip: tip,
        guidItem: guid,
        ..Default::default()
    };
    unsafe {
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
    }

    let mut appeared = false;
    for _ in 0..40 {
        if tracker
            .snapshot()
            .iter()
            .any(|e| e.guid.as_deref() == Some(guid_str.as_str()))
        {
            appeared = true;
            break;
        }
        thread::sleep(Duration::from_millis(25));
    }
    assert!(appeared, "NIM_ADD icon must appear in TrayTracker snapshot");

    // Destroy the owner window WITHOUT calling `Shell_NotifyIconW(NIM_DELETE)` (simulates
    // process crash / forced kill where `NotifyIconSettings` registry is untouched).
    unsafe {
        let _ = DestroyWindow(owner_hwnd);
    }

    let mut pruned = false;
    for _ in 0..60 {
        if !tracker
            .snapshot()
            .iter()
            .any(|e| e.guid.as_deref() == Some(guid_str.as_str()))
        {
            pruned = true;
            break;
        }
        thread::sleep(Duration::from_millis(25));
    }
    assert!(
        pruned,
        "destroyed tray owner window must be automatically pruned within 1.5s without NIM_DELETE or registry writes"
    );
    drop(tracker);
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
fn tray_tracker_start_with_mode_is_non_blocking_and_never_hides_taskbar() {
    let _serial = LIVE_TRAY_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let start = Instant::now();
    let tracker = TrayTracker::start_with_mode(|_| {}, TrayProxyMode::OnDemand)
        .expect("TrayTracker::start_with_mode must start cleanly");
    let elapsed = start.elapsed();
    assert!(
        elapsed < Duration::from_millis(250),
        "TrayTracker::start_with_mode must return without blocking on COM/UIA/WIC scans (took {elapsed:?})"
    );
    assert!(
        !crate::explorer_guard::are_shell_taskbars_hidden(),
        "TrayTracker startup must never hide native taskbars before hide_taskbars_now()"
    );
    drop(tracker);
}

#[test]
fn win11_ui_order_list_and_show_all_flags_resolve_accurately() {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&13309770545632320373u64.to_le_bytes());
    bytes.extend_from_slice(&11836355296814141481u64.to_le_bytes());
    bytes.extend_from_slice(&13309770545632320373u64.to_le_bytes()); // duplicate keeps first slot
    bytes.extend_from_slice(&[0xAA, 0xBB, 0xCC]); // trailing partial bytes ignored

    let order = parse_notify_icon_ui_order_list(&bytes);
    assert_eq!(order.len(), 2);
    assert_eq!(order.get("13309770545632320373"), Some(&0));
    assert_eq!(order.get("11836355296814141481"), Some(&1));

    assert!(resolve_windows_show_all_tray_icons(Some(0), None));
    assert!(resolve_windows_show_all_tray_icons(Some(1), Some(0)));
    assert!(!resolve_windows_show_all_tray_icons(Some(1), None));
    assert!(!resolve_windows_show_all_tray_icons(None, Some(1)));
    assert!(!resolve_windows_show_all_tray_icons(None, None));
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

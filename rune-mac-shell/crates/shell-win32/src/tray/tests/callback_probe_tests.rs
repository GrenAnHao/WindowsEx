use super::*;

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
    if let Ok(mut guard) = verified_tray_callbacks().write() {
        guard.clear();
    }

    let mut child = ChildGuard(
        Command::new(std::env::current_exe().expect("current_exe"))
            .env("RUNE_TRAY_TEST_HELPER_CHILD", "1")
            .args([
                "--exact",
                "tray::tests::callback_probe_tests::unverified_callback_probes_v4_once_after_silent_legacy_and_never_probes_verified_legacy",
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
        rc_pop.top,
        menubar.bottom + crate::tray_popup_detector::TRAY_CLICK_MENU_ALIGN_GAP_PX,
        "legacy popup must also be clamped directly below menubar.bottom (+ 2px gap)"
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
        forward_tray_hover_open(
            &unverified_entry,
            (520, 16),
            (520, 42),
            Some(ScreenRectPx::new(508, 0, 532, 28)),
        ),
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

/// The on-demand `TaskbarCreated` re-registration is a strict no-op without a live proxy and
/// is rate-limited while one exists.
#[test]
fn tray_ondemand_reregister_is_noop_without_proxy_and_rate_limited() {
    assert!(ACTIVE_PROXY_TRAY_HWND.load(Ordering::Acquire) == 0, "tests never run a live proxy");
    assert!(!request_tray_apps_reregister_via_proxy(monotonic_ms_now()));
    assert_eq!(TRAY_ONDEMAND_REREGISTER_MIN_INTERVAL_MS, 3_000);
    assert_eq!(TRAY_ONDEMAND_REREGISTER_WAIT_MS, 800);
    assert_eq!(TRAY_UIA_OVERFLOW_WAIT_MS, 1_400);
}

/// Regression (live 2026-12-02: Gemini, Realtek): `NIM_SETVERSION` must bind the version to the
/// callback the application's `NIM_ADD` ALREADY verified — never to the registry row's
/// `WM_USER + 1` guess, which used to overwrite the real callback under the same `hwnd:` key
/// and stamp it `verified`, so every later click was posted to `0x401`.
#[test]
fn nim_setversion_never_replaces_learned_callback_with_registry_default() {
    // `rebuild_and_commit` prunes verified rows whose `hwnd:` token is not a live window, so
    // the registrations must be backed by real (message-only) windows.
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HWND_MESSAGE, WINDOW_EX_STYLE, WS_OVERLAPPED,
    };
    let make_live_window = || {
        unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("tray-test"), WS_OVERLAPPED, 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None) }
            .expect("message-only STATIC window")
    };
    let live1 = make_live_window();
    let live2 = make_live_window();
    let hw1 = live1.0 as isize;
    let hw2 = live2.0 as isize;
    let hw_key1 = format!("hwnd:{hw1:#x}:uid:1");
    let hw_key2 = format!("hwnd:{hw2:#x}:uid:9");
    const REAL_CB: u32 = 0x8000; // WM_APP — what the application really registered
    let nis_meta = |id: &str, hwnd: isize, uid: u32| NisItemMeta {
        entry: TrayIconEntry {
            id: id.into(),
            hwnd,
            uid,
            callback_message: DEFAULT_TRAY_CALLBACK_MSG,
            version: 0,
            exe_name: r"C:\Apps\Gemini.exe".into(),
            tooltip: "Gemini".into(),
            is_visible: true,
            ..Default::default()
        },
        is_promoted: false,
        explicit_reg_promoted: None,
        ui_order: None,
        rect_verified: true,
        uia_verified: false,
        helper_verified: false,
        dedicated_tray_verified: false,
        has_icon_snapshot: true,
        explorer_allowlisted_guid: None,
        bluetooth_live_verified: false,
        process_live_verified: false,
    };
    let mut state = empty_tray_state_for_test();
    state
        .cached_nis_items
        .push(nis_meta("nis:regression-setversion", hw1, 1));
    let ev = |dw_message: u32, flags: u32, callback_message: u32, version: Option<u32>| {
        ParsedShellTrayEvent {
            dw_message,
            cb_size: 976,
            hwnd: hw1,
            uid: 1,
            flags,
            callback_message,
            hicon: 0,
            tooltip: Some("Gemini".into()),
            dw_state: None,
            dw_state_mask: None,
            version,
            guid: None,
        }
    };
    let _ = state.upsert_from_proxy(
        &ev(NIM_ADD.0, NIF_MESSAGE_FLAG | NIF_TIP_FLAG, REAL_CB, None),
        None,
        r"C:\Apps\Gemini.exe".into(),
        true,
    );
    let _ = state.upsert_from_proxy(
        &ev(NIM_SETVERSION.0, 0, 0, Some(NOTIFYICON_VERSION_4)),
        None,
        r"C:\Apps\Gemini.exe".into(),
        true,
    );

    let by_hwnd = TrayIconEntry {
        id: hw_key1.clone(),
        hwnd: hw1,
        uid: 1,
        ..Default::default()
    };
    assert_eq!(
        lookup_verified_tray_callback(&by_hwnd),
        Some((REAL_CB, NOTIFYICON_VERSION_4, true))
    );
    let registry_row = TrayIconEntry {
        id: "nis:regression-setversion".into(),
        hwnd: hw1,
        uid: 1,
        ..Default::default()
    };
    assert_eq!(
        lookup_verified_tray_callback(&registry_row),
        Some((REAL_CB, NOTIFYICON_VERSION_4, true)),
        "the registry row must inherit the REAL callback + version, never its own WM_USER + 1 guess"
    );

    // A `NIM_SETVERSION` whose callback was never observed must NOT conjure a "verified"
    // entry out of the registry guess.
    let mut state2 = empty_tray_state_for_test();
    state2
        .cached_nis_items
        .push(nis_meta("nis:regression-unverified", hw2, 9));
    let set_version_only = ParsedShellTrayEvent {
        dw_message: NIM_SETVERSION.0,
        cb_size: 976,
        hwnd: hw2,
        uid: 9,
        flags: 0,
        callback_message: 0,
        hicon: 0,
        tooltip: None,
        dw_state: None,
        dw_state_mask: None,
        version: Some(NOTIFYICON_VERSION_4),
        guid: None,
    };
    let _ = state2.upsert_from_proxy(&set_version_only, None, String::new(), true);
    for id in ["nis:regression-unverified".to_string(), hw_key2.clone()] {
        assert_eq!(
            lookup_verified_tray_callback(&TrayIconEntry {
                id: id.clone(),
                hwnd: hw2,
                uid: 9,
                ..Default::default()
            }),
            None,
            "no callback was ever observed for {id}"
        );
    }

    if let Ok(mut table) = verified_tray_callbacks().write() {
        for key in [
            hw_key1.as_str(),
            "nis:regression-setversion",
            hw_key2.as_str(),
            "nis:regression-unverified",
        ] {
            table.remove(key);
        }
    }
    unsafe {
        let _ = DestroyWindow(live1);
        let _ = DestroyWindow(live2);
    }
}

#[test]
fn attach_version_requires_an_already_verified_callback() {
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HWND_MESSAGE, WINDOW_EX_STYLE, WS_OVERLAPPED,
    };
    let live = unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("tray-test"), WS_OVERLAPPED, 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None) }
        .expect("message-only STATIC window");
    let hw = live.0 as isize;
    let registry_row = TrayIconEntry {
        id: "nis:attach-unverified".into(),
        hwnd: hw,
        uid: 3,
        callback_message: DEFAULT_TRAY_CALLBACK_MSG,
        ..Default::default()
    };
    assert!(!attach_version_to_verified_callback(
        &registry_row,
        NOTIFYICON_VERSION_4
    ));
    assert_eq!(lookup_verified_tray_callback(&registry_row), None);

    record_verified_tray_callback(&format!("hwnd:{hw:#x}:uid:3"), hw, 3, 0x4c8, 0, false);
    assert!(attach_version_to_verified_callback(
        &registry_row,
        NOTIFYICON_VERSION_4
    ));
    assert_eq!(
        lookup_verified_tray_callback(&registry_row),
        Some((0x4c8, NOTIFYICON_VERSION_4, true)),
        "the version binds to the verified 0x4c8, not to the row's WM_USER + 1 guess"
    );
    if let Ok(mut table) = verified_tray_callbacks().write() {
        table.remove(&format!("hwnd:{hw:#x}:uid:3"));
        table.remove("nis:attach-unverified");
    }
    unsafe {
        let _ = DestroyWindow(live);
    }
}

/// Option B (user decision 2026-12-02): an application that ignored the on-demand
/// `TaskbarCreated` broadcast is remembered PER EXECUTABLE, for good, across shell restarts —
/// so neither the 800 ms wait nor the tray reshuffle ever repeats for it. A later proxy
/// registration with a callback drops the memory again.
#[test]
fn tray_reregister_useless_memory_is_per_exe_and_persists_across_restart() {
    let _serial = LIVE_TRAY_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Ok(mut guard) = verified_tray_callbacks().write() {
        guard.clear();
    }
    let dir = std::env::temp_dir().join(format!(
        "rune-tray-appdata-test-{}-{}",
        std::process::id(),
        monotonic_ms_now()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    *TEST_APP_DATA_DIR.lock().unwrap() = Some(dir.clone());
    reset_persisted_tray_caches_for_test();

    let xg = r"E:\Program Files (x86)\IncrediBuild\xgTrayIcon.exe";
    let steam = r"E:\Steam\steam.exe";
    assert!(!tray_reregister_known_useless(xg));
    assert!(!tray_reregister_known_useless(steam));
    assert!(!tray_reregister_known_useless(""), "empty path never matches");

    mark_tray_reregister_useless(xg);
    assert!(tray_reregister_known_useless(xg));
    assert!(
        tray_reregister_known_useless(r"e:\PROGRAM FILES (X86)\incredibuild\xgtrayicon.exe  "),
        "match is case / surrounding-space insensitive"
    );
    assert!(!tray_reregister_known_useless(steam), "memory is per executable");

    // The file is written asynchronously off the click path.
    let file = dir.join("tray_reregister_useless.txt");
    let mut written = false;
    for _ in 0..40 {
        if file.exists() {
            written = true;
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    assert!(written, "tray_reregister_useless.txt must be written");
    let text = std::fs::read_to_string(&file).unwrap();
    assert_eq!(
        text.trim(),
        "e:\\program files (x86)\\incredibuild\\xgtrayicon.exe"
    );

    // "Shell restart": in-memory caches are gone, the file is what remains.
    reset_persisted_tray_caches_for_test();
    assert!(tray_reregister_known_useless(xg), "memory survives a restart");
    assert!(!tray_reregister_known_useless(steam));

    // The application later registers through the proxy with a callback -> memory dropped,
    // and that is persisted too (wait for the rewrite).
    forget_tray_reregister_useless(xg);
    assert!(!tray_reregister_known_useless(xg));
    let mut emptied = false;
    for _ in 0..40 {
        if std::fs::read_to_string(&file)
            .map(|t| t.trim().is_empty())
            .unwrap_or(false)
        {
            emptied = true;
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    assert!(emptied, "forgetting must rewrite the file");
    reset_persisted_tray_caches_for_test();
    assert!(!tray_reregister_known_useless(xg));

    *TEST_APP_DATA_DIR.lock().unwrap() = None;
    reset_persisted_tray_caches_for_test();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn wu_icon_class_receives_v4_nin_select_and_context_menu_on_0x0403() {
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Child, Command, Stdio};
    use windows::Win32::UI::WindowsAndMessaging::{SW_SHOWNOACTIVATE, ShowWindow, WINDOW_EX_STYLE};

    let _ = crate::dpi::enable_process_per_monitor_dpi_v2();
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();

    const WM_TEST_QUIT_HELPER: u32 = WM_APP + 0x79;
    const WM_TEST_QUERY_NIN_SELECT: u32 = WM_APP + 0x7A;
    const WM_TEST_QUERY_LAST_WPARAM: u32 = WM_APP + 0x7B;

    static NIN_SELECT_COUNT: AtomicU32 = AtomicU32::new(0);
    static LAST_WPARAM: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    static POPUP_HWND_SLOT: AtomicIsize = AtomicIsize::new(0);

    unsafe extern "system" fn wu_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_TEST_QUIT_HELPER {
            unsafe {
                let _ = PostThreadMessageW(GetCurrentThreadId(), WM_QUIT, WPARAM(0), LPARAM(0));
            }
            return LRESULT(0);
        }
        if msg == WM_TEST_QUERY_NIN_SELECT {
            return LRESULT(NIN_SELECT_COUNT.load(Ordering::Acquire) as isize);
        }
        if msg == WM_TEST_QUERY_LAST_WPARAM {
            return LRESULT(LAST_WPARAM.load(Ordering::Acquire) as isize);
        }
        if msg == WU_TRAY_CALLBACK_MSG {
            let low = (lparam.0 as u32) & 0xFFFF;
            LAST_WPARAM.store(wparam.0, Ordering::Release);
            if low == NIN_SELECT {
                NIN_SELECT_COUNT.fetch_add(1, Ordering::AcqRel);
            } else if low == WM_CONTEXTMENU {
                let pop_raw = POPUP_HWND_SLOT.load(Ordering::Acquire);
                if pop_raw != 0 {
                    unsafe {
                        let _ = ShowWindow(HWND(pop_raw as *mut c_void), SW_SHOWNOACTIVATE);
                    }
                }
            }
            return LRESULT(0);
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    if std::env::var_os("RUNE_WU_TRAY_TEST_HELPER_CHILD").is_some() {
        unsafe extern "system" fn def_popup_wnd_proc(
            hwnd: HWND,
            msg: u32,
            wparam: WPARAM,
            lparam: LPARAM,
        ) -> LRESULT {
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
        let cls = w!("WUIconClass");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wu_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: cls,
            ..Default::default()
        };
        let _ = unsafe { RegisterClassExW(&wc) };

        let pop_cls = w!("RuneWuPopupTestCls");
        let pop_wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(def_popup_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: pop_cls,
            ..Default::default()
        };
        let _ = unsafe { RegisterClassExW(&pop_wc) };

        // Mirror `MusNotifyIconHandler.dll`: hidden 0x0 top-level window (NOT HWND_MESSAGE).
        let owner = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                cls,
                w!("WUIconWindow"),
                windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                None,
                None,
                Some(hinst.into()),
                None,
            )
        }
        .expect("create WUIconClass helper");
        let popup = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                pop_cls,
                w!("WuContextMenu"),
                WS_POPUP,
                500,
                12,
                200,
                180,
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
    if let Ok(mut guard) = verified_tray_callbacks().write() {
        guard.clear();
    }

    let mut child = ChildGuard(
        Command::new(std::env::current_exe().expect("current_exe"))
            .env("RUNE_WU_TRAY_TEST_HELPER_CHILD", "1")
            .args([
                "--exact",
                "tray::tests::callback_probe_tests::wu_icon_class_receives_v4_nin_select_and_context_menu_on_0x0403",
                "--nocapture",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("spawn external WUIconClass helper process"),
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
    assert_ne!(owner_raw, 0);
    assert_ne!(popup_raw, 0);

    let owner_hwnd = HWND(owner_raw as *mut c_void);
    let popup_hwnd = HWND(popup_raw as *mut c_void);
    let mon = query_monitor_bounds_near((500, 12));
    let menubar = ScreenRectPx::new(mon.left, mon.top, mon.right, mon.top + 42);
    let expected_wparam = (((42i16 as u16) as usize) << 16) | ((520i16 as u16) as usize);

    // Unverified entry carrying the legacy fallback `WM_USER + 1` and `version: 0`.
    let wu_entry_guessed = TrayIconEntry {
        id: "guid:7820ae81-23e3-4229-82c1-e41cb67d5b9c".into(),
        hwnd: owner_raw,
        uid: 0,
        callback_message: DEFAULT_TRAY_CALLBACK_MSG,
        version: 0,
        exe_name: r"C:\Windows\UUS\amd64\MoNotificationUx.exe".into(),
        tooltip: "MoNotificationUx".into(),
        icon: None,
        guid: Some("7820ae81-23e3-4229-82c1-e41cb67d5b9c".into()),
        is_visible: true,
        is_promoted: true,
        ..Default::default()
    };

    let right_outcome = forward_tray_click_with_anchor(
        &wu_entry_guessed,
        TrayClickKind::RightClick,
        (520, 16),
        (520, 42),
        Some(menubar),
        None,
    )
    .expect("RightClick on WUIconClass");
    assert_eq!(right_outcome, TrayClickOutcome::Delivered);
    for _ in 0..20 {
        if unsafe { IsWindowVisible(popup_hwnd) }.as_bool() {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        unsafe { IsWindowVisible(popup_hwnd) }.as_bool(),
        "WUIconClass RightClick must upgrade to 0x0403 v4 WM_CONTEXTMENU and open native menu"
    );
    let mut query_res: usize = 0;
    let _ = unsafe {
        SendMessageTimeoutW(
            owner_hwnd,
            WM_TEST_QUERY_LAST_WPARAM,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            200,
            Some(&mut query_res),
        )
    };
    assert_eq!(query_res, expected_wparam);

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

    // LeftClick with `callback_message: 0` (also unverified): must deliver NIN_SELECT on 0x0403
    // strictly ONCE (no duplicate double-click/UIA fire).
    let wu_entry_zero = TrayIconEntry {
        id: "guid:7820ae81-23e3-4229-82c1-e41cb67d5b9c-zero".into(),
        callback_message: 0,
        ..wu_entry_guessed.clone()
    };
    let left_outcome = forward_tray_click_with_anchor(
        &wu_entry_zero,
        TrayClickKind::LeftClick,
        (520, 16),
        (520, 42),
        Some(menubar),
        None,
    )
    .expect("LeftClick on WUIconClass");
    assert_eq!(left_outcome, TrayClickOutcome::Delivered);

    let mut nin_count: usize = 0;
    for _ in 0..20 {
        let _ = unsafe {
            SendMessageTimeoutW(
                owner_hwnd,
                WM_TEST_QUERY_NIN_SELECT,
                WPARAM(0),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                200,
                Some(&mut nin_count),
            )
        };
        if nin_count > 0 {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        nin_count, 1,
        "LeftClick on WUIconClass must deliver NIN_SELECT on 0x0403 strictly once"
    );

    if let Ok(mut guard) = verified_tray_callbacks().write() {
        guard.clear();
    }
}

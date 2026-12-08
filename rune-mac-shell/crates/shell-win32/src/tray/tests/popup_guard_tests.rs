use super::*;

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

/// `SysShadow` (the drop shadow of a `#32768` menu or tooltip) is pure decoration: it must
/// never be classified as an activatable tray popup — `SetForegroundWindow` on it closes the
/// application's context menu the instant it appears (Incredibuild Agent / every classic Win32
/// tray app with a shadowed menu).
#[test]
fn tray_popup_classifier_never_treats_menu_drop_shadow_as_activatable_popup() {
    assert!(is_plumbing_window_class("sysshadow"));
    assert!(!is_tray_popup_or_flyout_candidate(
        "SysShadow",
        WS_POPUP.0,
        WS_EX_TOOLWINDOW.0 | WS_EX_LAYERED.0 | WS_EX_TOPMOST.0,
        false,
        212,
        375,
        1707,
        960,
    ));
    assert!(is_tray_popup_or_flyout_candidate(
        "#32768",
        WS_POPUP.0,
        0x0,
        false,
        212,
        370,
        1707,
        960,
    ));
    assert!(is_tray_popup_or_flyout_candidate(
        "Chrome_WidgetWin_1",
        WS_POPUP.0,
        WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0,
        false,
        300,
        240,
        1707,
        960,
    ));
}

/// The native-tray borrow suspends every keep-hidden re-hide path and always releases, even
/// when the borrowed section panics.
#[test]
fn native_tray_borrow_suspends_guard_and_releases_on_panic() {
    assert!(!crate::explorer_guard::is_native_tray_borrowed());
    crate::explorer_guard::with_native_tray_borrow(|| {
        assert!(crate::explorer_guard::is_native_tray_borrowed());
        crate::explorer_guard::rehide_visible_taskbars();
        assert!(crate::explorer_guard::is_native_tray_borrowed());
    });
    assert!(!crate::explorer_guard::is_native_tray_borrowed());
    let result = std::panic::catch_unwind(|| {
        crate::explorer_guard::with_native_tray_borrow(|| {
            panic!("borrowed section failed");
        });
    });
    assert!(result.is_err());
    assert!(
        !crate::explorer_guard::is_native_tray_borrowed(),
        "a panic inside the borrow must still release it"
    );
}

/// While we present Explorer's taskbar / flyout ourselves, nothing Explorer reports about its
/// layout may be interpreted: rect probes answer the neutral "registered, in overflow", uid
/// discovery is suspended and the tray counts as not rendering — otherwise one synchronous
/// scan overlapping the ~100 ms borrow promoted every icon without `IsPromoted = 0`.
#[test]
fn native_tray_borrow_makes_explorer_layout_answers_neutral() {
    crate::explorer_guard::with_native_tray_borrow(|| {
        assert_eq!(
            probe_explorer_notify_icon_rect_status(0x7AB3_0001, 7, GUID::zeroed()),
            ExplorerRectProbeResult::RegisteredInOverflow
        );
        assert_eq!(
            probe_explorer_notify_icon_rect_status(0x7AB3_0001, 7, GUID::zeroed()),
            ExplorerRectProbeResult::RegisteredInOverflow,
            "stable across calls inside the borrow"
        );
        assert!(!probe_explorer_notify_icon_rect_status(0x7AB3_0001, 7, GUID::zeroed())
            .is_visible_on_primary_taskbar());
        let dead = HWND(0x7AB3_0001usize as *mut c_void);
        assert_eq!(probe_notify_icon_hwnd_rect_status(dead, None), None);
        assert!(!explorer_tray_is_rendering());
    });
}

#[test]
fn stabilize_tray_popups_with_icon_centers_invading_popup_below_menubar_without_loop() {
    use windows::Win32::UI::WindowsAndMessaging::{SW_SHOWNOACTIVATE, ShowWindow};

    let _serial = LIVE_TRAY_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    unsafe extern "system" fn noop_popup_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let cls = w!("RuneStabilizeIconAlignTestCls");
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(noop_popup_wnd_proc),
        hInstance: hinst.into(),
        lpszClassName: cls,
        ..Default::default()
    };
    let _ = unsafe { RegisterClassExW(&wc) };

    let self_pid = unsafe { GetCurrentProcessId() };
    let tree_pids = HashSet::from([self_pid]);
    let baseline = snapshot_tray_visible_hwnds_with_pids(&tree_pids);

    let mon = query_monitor_bounds_near((400, 20));
    let menubar = ScreenRectPx::new(mon.left, mon.top, mon.right, mon.top + 42);
    let icon = ScreenRectPx::new(mon.left + 788, mon.top, mon.left + 812, mon.top + 42); // cx = mon.left + 800

    let popup = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            cls,
            w!("MisplacedMenu"),
            WS_POPUP,
            mon.left + 100,
            mon.top + 10,
            200,
            240,
            None,
            None,
            Some(hinst.into()),
            None,
        )
    }
    .expect("create popup");
    unsafe {
        let _ = ShowWindow(popup, SW_SHOWNOACTIVATE);
    }

    let found = super::popup_guard::stabilize_tray_popups_with_icon(
        &tree_pids,
        Some(menubar),
        Some(icon),
        true,
        false,
        Some(&baseline),
    );
    assert!(found.contains(&(popup.0 as isize)));

    let mut rc = RECT::default();
    unsafe {
        GetWindowRect(popup, &mut rc).expect("popup rect");
    }
    assert_eq!(rc.left, mon.left + 700);
    assert_eq!(rc.top, menubar.bottom + 2);

    unsafe {
        let _ = DestroyWindow(popup);
    }
}

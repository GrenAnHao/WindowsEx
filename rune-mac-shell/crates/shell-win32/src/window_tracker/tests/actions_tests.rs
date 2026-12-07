#[test]
fn select_next_cycle_window_filters_same_app_non_minimized_non_hidden_non_fullscreen() {
    let candidates = vec![
        CycleWindowCandidate {
            hwnd: 10,
            pid: 100,
            app_id: "code".into(),
            monitor_id: 1,
            is_visible: true,
            is_minimized: false,
            is_hidden: false,
            is_fullscreen: false,
        },
        CycleWindowCandidate {
            hwnd: 20,
            pid: 100,
            app_id: "code".into(),
            monitor_id: 1,
            is_visible: true,
            is_minimized: true, // excluded
            is_hidden: false,
            is_fullscreen: false,
        },
        CycleWindowCandidate {
            hwnd: 30,
            pid: 100,
            app_id: "code".into(),
            monitor_id: 1,
            is_visible: true,
            is_minimized: false,
            is_hidden: true, // excluded
            is_fullscreen: false,
        },
        CycleWindowCandidate {
            hwnd: 40,
            pid: 100,
            app_id: "code".into(),
            monitor_id: 1,
            is_visible: true,
            is_minimized: false,
            is_hidden: false,
            is_fullscreen: true, // excluded
        },
        CycleWindowCandidate {
            hwnd: 50,
            pid: 200,
            app_id: "chrome".into(), // other app excluded
            monitor_id: 1,
            is_visible: true,
            is_minimized: false,
            is_hidden: false,
            is_fullscreen: false,
        },
        CycleWindowCandidate {
            hwnd: 60,
            pid: 100,
            app_id: "code".into(),
            monitor_id: 1,
            is_visible: true,
            is_minimized: false,
            is_hidden: false,
            is_fullscreen: false,
        },
        CycleWindowCandidate {
            hwnd: 70,
            pid: 100,
            app_id: "code".into(),
            monitor_id: 1,
            is_visible: true,
            is_minimized: false,
            is_hidden: false,
            is_fullscreen: false,
        },
    ];

    assert_eq!(select_next_cycle_window(&candidates, 10, false), Some(60));
    assert_eq!(select_next_cycle_window(&candidates, 60, false), Some(70));
    assert_eq!(select_next_cycle_window(&candidates, 70, false), Some(10));
    assert_eq!(select_next_cycle_window(&candidates, 10, true), Some(70));
}


#[test]
fn close_all_windows_closes_visible_and_hidden_live_windows_and_force_quit_protects_self() {
    let _gui_serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    use windows::Win32::UI::WindowsAndMessaging::{SW_SHOWNOACTIVATE, WS_OVERLAPPEDWINDOW};

    unsafe extern "system" fn close_test_wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_CLOSE => {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                LRESULT(0)
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    let (tx, rx) = mpsc::channel::<(isize, isize)>();
    let join = thread::spawn(move || {
        let hinst = unsafe { GetModuleHandleW(None) }.unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(close_test_wndproc),
            hInstance: hinst.into(),
            lpszClassName: w!("RuneDockCloseAllTestWnd"),
            ..Default::default()
        };
        unsafe {
            let _ = RegisterClassExW(&wc);
        }
        let h1 = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE,
                w!("RuneDockCloseAllTestWnd"),
                w!("RuneCloseAllTest"),
                WS_OVERLAPPEDWINDOW,
                -16_000,
                -16_000,
                240,
                140,
                None,
                None,
                Some(hinst.into()),
                None,
            )
        }
        .expect("create close test window 1");
        let h2 = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE,
                w!("RuneDockCloseAllTestWnd"),
                w!("RuneCloseAllTest"),
                WS_OVERLAPPEDWINDOW,
                -16_000,
                -15_800,
                240,
                140,
                None,
                None,
                Some(hinst.into()),
                None,
            )
        }
        .expect("create close test window 2");
        unsafe {
            let _ = ShowWindow(h1, SW_SHOWNOACTIVATE);
            let _ = ShowWindow(h2, SW_SHOWNOACTIVATE);
        }
        let _ = tx.send((h1.0 as isize, h2.0 as isize));

        let mut msg = MSG::default();
        while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            if !unsafe { IsWindow(Some(h1)) }.as_bool()
                && !unsafe { IsWindow(Some(h2)) }.as_bool()
            {
                unsafe { PostQuitMessage(0) };
            }
        }
    });

    let (raw1, raw2) = rx.recv_timeout(Duration::from_secs(3)).expect("hwnds");
    let app_id = "test.dock.close_all.live";
    let mut ops = crate::dock_click::Win32WindowActionOps;
    use crate::dock_click::WindowActionOps;
    ops.hide_app_windows(app_id, &[raw2]).expect("hide window 2");
    assert!(!unsafe { IsWindowVisible(HWND(raw2 as *mut c_void)) }.as_bool());

    let entry = DockAppEntry {
        app_id: app_id.to_string(),
        title: "CloseAllTest".to_string(),
        exe_path: None,
        launch_path: None,
        hwnds: vec![raw1],
        windows: vec![DockWindowItem {
            hwnd: raw1,
            title: "CloseAllTest".to_string(),
            is_active: false,
            is_minimized: false,
        }],
        is_pinned: false,
        is_running: true,
        is_active: false,
        is_flashing: false,
        unread_count: 0,
        first_seen_seq: 1,
    };

    // `force_quit_app` MUST refuse to terminate our own shell/test process!
    assert!(force_quit_app(&entry).is_err());
    assert!(crate::controls::is_protected_system_process(Some(Path::new(
        r"C:\Windows\explorer.exe"
    ))));
    assert!(is_uwp_frame_host_process(Some(Path::new(
        r"C:\Windows\System32\ApplicationFrameHost.exe"
    ))));

    // `close_all_windows` must close BOTH the visible window and the app-hidden window!
    close_all_windows(&entry).expect("close_all_windows");
    for _ in 0..40 {
        if !unsafe { IsWindow(Some(HWND(raw1 as *mut c_void))) }.as_bool()
            && !unsafe { IsWindow(Some(HWND(raw2 as *mut c_void))) }.as_bool()
        {
            break;
        }
        thread::sleep(Duration::from_millis(15));
    }
    assert!(!unsafe { IsWindow(Some(HWND(raw1 as *mut c_void))) }.as_bool());
    assert!(!unsafe { IsWindow(Some(HWND(raw2 as *mut c_void))) }.as_bool());
    assert!(crate::dock_click::hidden_app_hwnds(app_id).is_empty());

    let _ = join.join();
    crate::dock_click::clear_app_hidden_hwnds(&[raw1, raw2]);
}

#[test]
fn kernel_wait_for_pids_exit_wakes_immediately_on_process_termination() {
    use std::process::Command;

    let mut child = Command::new("cmd.exe")
        .args(["/C", "exit", "0"])
        .spawn()
        .expect("spawn short-lived cmd.exe");
    let pid = child.id();

    let mut pids = HashSet::new();
    pids.insert(pid);

    let start = Instant::now();
    let exited = super::actions::wait_for_pids_exit_kernel(&mut pids, Duration::from_secs(3));
    let elapsed = start.elapsed();
    let _ = child.wait();

    assert!(exited, "short-lived child process must be observed as exited");
    assert!(pids.is_empty());
    assert!(
        elapsed < Duration::from_secs(2),
        "kernel wait must wake promptly instead of stalling for full timeout (took {elapsed:?})"
    );

    // Non-existent / already exited PID returns immediately.
    assert!(super::actions::wait_for_single_pid_exit_kernel(
        0,
        Duration::from_millis(50)
    ));
}

#[test]
fn promote_launched_window_to_foreground_rejects_invalid_and_null_hwnds() {
    assert!(!promote_launched_window_to_foreground(0, None));
    assert!(!promote_launched_window_to_foreground(0x7FFF_DEAD, Some(1234)));
}


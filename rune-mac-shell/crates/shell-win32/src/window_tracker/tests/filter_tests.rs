#[test]
fn taskbar_window_filter_rules() {
    let base = WindowFilterInput {
        is_visible: true,
        has_owner: false,
        ex_style: 0,
        cloaked: 0,
        is_own_process: false,
        class_name: "Chrome_WidgetWin_1",
    };
    assert!(is_taskbar_eligible_window(&base));

    // Invisible window excluded
    assert!(!is_taskbar_eligible_window(&WindowFilterInput {
        is_visible: false,
        ..base
    }));

    // Cloaked UWP frame excluded
    assert!(!is_taskbar_eligible_window(&WindowFilterInput {
        cloaked: 2,
        ..base
    }));

    // Own process excluded
    assert!(!is_taskbar_eligible_window(&WindowFilterInput {
        is_own_process: true,
        ..base
    }));

    // Shell system classes excluded
    for cls in ["Shell_TrayWnd", "Shell_SecondaryTrayWnd", "Progman", "WorkerW"] {
        assert!(!is_taskbar_eligible_window(&WindowFilterInput {
            class_name: cls,
            ..base
        }));
    }

    // Tool window excluded
    assert!(!is_taskbar_eligible_window(&WindowFilterInput {
        ex_style: WS_EX_TOOLWINDOW.0,
        ..base
    }));

    // Owned window excluded unless WS_EX_APPWINDOW
    assert!(!is_taskbar_eligible_window(&WindowFilterInput {
        has_owner: true,
        ..base
    }));
    assert!(is_taskbar_eligible_window(&WindowFilterInput {
        has_owner: true,
        ex_style: WS_EX_APPWINDOW.0,
        ..base
    }));

    // WS_EX_NOACTIVATE excluded unless WS_EX_APPWINDOW
    assert!(!is_taskbar_eligible_window(&WindowFilterInput {
        ex_style: WS_EX_NOACTIVATE.0,
        ..base
    }));
    assert!(is_taskbar_eligible_window(&WindowFilterInput {
        ex_style: WS_EX_NOACTIVATE.0 | WS_EX_APPWINDOW.0,
        ..base
    }));
}


#[test]
fn win_event_window_filter_and_geometry_rect_dedup() {
    // Hidden, minimized (when required), tool windows, and non-APPWINDOW owned windows are ignored.
    assert!(should_ignore_win_event_window(false, false, 0, false, true));
    assert!(should_ignore_win_event_window(true, true, 0, false, true));
    assert!(!should_ignore_win_event_window(true, true, 0, false, false));
    assert!(should_ignore_win_event_window(
        true,
        false,
        WS_EX_TOOLWINDOW.0,
        false,
        true
    ));
    assert!(should_ignore_win_event_window(true, false, 0, true, true));
    assert!(!should_ignore_win_event_window(
        true,
        false,
        WS_EX_APPWINDOW.0,
        true,
        true
    ));
    assert!(!should_ignore_win_event_window(true, false, 0, false, true));

    let mut rects = HashMap::new();
    // First observation records rect and signals change.
    assert_eq!(
        record_geometry_rect_change(&mut rects, 0x100, (10, 20, 810, 620)),
        (true, true)
    );
    // Identical rect (no-op LOCATIONCHANGE noise) is completely suppressed.
    assert_eq!(
        record_geometry_rect_change(&mut rects, 0x100, (10, 20, 810, 620)),
        (false, false)
    );
    // Pure drag translation changes rect without changing size (skips mid-drag PrintWindow).
    assert_eq!(
        record_geometry_rect_change(&mut rects, 0x100, (50, 60, 850, 660)),
        (true, false)
    );
    // Resize / maximize changes both rect and size (triggers Genie pre-capture refresh).
    assert_eq!(
        record_geometry_rect_change(&mut rects, 0x100, (0, 0, 1920, 1080)),
        (true, true)
    );
}


#[test]
fn win11_dock_suite2_four_state_classifier_and_six_gate_exclusions() {
    let mon_a = 0x1001_isize;
    let mon_b = 0x2002_isize;
    let mon_rc_a = (0, 0, 2560, 1440);
    let work_rc_a = (0, 42, 2560, 1440);
    let mon_rc_b = (2560, 0, 4480, 1080);
    let work_rc_b = (2560, 28, 4480, 1080);

    let base = |hwnd: isize, mon: isize, mrc, wrc| MonitorWindowProbe {
        hwnd,
        monitor_id: mon,
        owner_root_hwnd: 0,
        is_visible: true,
        is_iconic: false,
        is_zoomed: false,
        is_foreground: false,
        is_topmost: false,
        is_own_process: false,
        cloaked: 0,
        class_name: "Chrome_WidgetWin_1",
        exe_name: "code.exe",
        style: WS_CAPTION.0,
        ex_style: 0,
        raw_window_rect: None,
        frame_rect: wrc,
        monitor_rect: mrc,
        work_rect: wrc,
        is_behind_desktop_or_wallpaper: false,
    };

    // 1. Win+Up maximized window (`top == rc_work.top`) -> Win11MaximizedOrBottomSnap (Dock dodges, MenuBar NOT hidden).
    let mut w_max = base(1, mon_a, mon_rc_a, work_rc_a);
    w_max.is_zoomed = true;
    w_max.is_foreground = true;
    let modes_max = classify_monitor_window_modes(&[w_max.clone()], false, None, &[]);
    assert_eq!(modes_max.get(&mon_a), Some(&MonitorWindowMode::Win11MaximizedOrBottomSnap));
    assert!(!MonitorWindowMode::Win11MaximizedOrBottomSnap.is_fullscreen());

    // 2. Win+Left Aero Snap touching bottom workarea (>= 45% width) -> Win11MaximizedOrBottomSnap.
    let mut w_snap = base(2, mon_a, mon_rc_a, work_rc_a);
    w_snap.frame_rect = (0, 42, 1280, 1440);
    w_snap.is_foreground = true;
    let modes_snap = classify_monitor_window_modes(&[w_snap], false, None, &[]);
    assert_eq!(modes_snap.get(&mon_a), Some(&MonitorWindowMode::Win11MaximizedOrBottomSnap));

    // 2b. Narrow window touching bottom (< 45% width) stays NormalFloating.
    let mut w_narrow = base(3, mon_a, mon_rc_a, work_rc_a);
    w_narrow.frame_rect = (0, 500, 900, 1440);
    w_narrow.is_foreground = true;
    let modes_narrow = classify_monitor_window_modes(&[w_narrow], false, None, &[]);
    assert_eq!(modes_narrow.get(&mon_a), Some(&MonitorWindowMode::NormalFloating));

    // 3. F11 borderless window within +-1px DPI tolerance -> BorderlessFullscreen.
    let mut w_f11 = base(4, mon_a, mon_rc_a, work_rc_a);
    w_f11.style = 0;
    w_f11.frame_rect = (-1, -1, 2560, 1439);
    w_f11.is_foreground = true;
    let modes_f11 = classify_monitor_window_modes(&[w_f11.clone()], false, None, &[]);
    assert_eq!(modes_f11.get(&mon_a), Some(&MonitorWindowMode::BorderlessFullscreen));
    assert!(MonitorWindowMode::BorderlessFullscreen.is_fullscreen());

    // 4. QUNS_RUNNING_D3D_FULL_SCREEN foreground -> ExclusiveD3DFullscreen on that monitor only.
    let w_b_float = {
        let mut b = base(5, mon_b, mon_rc_b, work_rc_b);
        b.frame_rect = (2660, 100, 3800, 900);
        b
    };
    let modes_d3d = classify_monitor_window_modes(&[w_f11, w_b_float], true, None, &[]);
    assert_eq!(modes_d3d.get(&mon_a), Some(&MonitorWindowMode::ExclusiveD3DFullscreen));
    assert_eq!(modes_d3d.get(&mon_b), Some(&MonitorWindowMode::NormalFloating));

    // 5. Six-gate noise exclusions: cloaked UWP ghost, WorkerW / behind wallpaper, WS_EX_TRANSPARENT,
    //    WS_EX_NOACTIVATE|WS_EX_TOOLWINDOW -> 100% ignored (NormalFloating).
    let mut uwp_ghost = base(10, mon_a, mon_rc_a, work_rc_a);
    uwp_ghost.cloaked = 1;
    uwp_ghost.style = 0;
    uwp_ghost.frame_rect = mon_rc_a;
    uwp_ghost.class_name = "ApplicationFrameWindow";

    let mut worker_wp = base(11, mon_a, mon_rc_a, work_rc_a);
    worker_wp.style = 0;
    worker_wp.frame_rect = mon_rc_a;
    worker_wp.class_name = "WorkerW";

    let mut wp_child = base(12, mon_a, mon_rc_a, work_rc_a);
    wp_child.style = 0;
    wp_child.frame_rect = mon_rc_a;
    wp_child.is_behind_desktop_or_wallpaper = true;

    let mut osd_trans = base(13, mon_a, mon_rc_a, work_rc_a);
    osd_trans.style = 0;
    osd_trans.ex_style = WS_EX_TRANSPARENT.0;
    osd_trans.frame_rect = mon_rc_a;

    let mut noact_tool = base(14, mon_a, mon_rc_a, work_rc_a);
    noact_tool.style = 0;
    noact_tool.ex_style = WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0;
    noact_tool.frame_rect = mon_rc_a;

    let modes_noise = classify_monitor_window_modes(
        &[uwp_ghost, worker_wp, wp_child, osd_trans, noact_tool],
        false,
        None,
        &[],
    );
    assert_eq!(modes_noise.get(&mon_a), Some(&MonitorWindowMode::NormalFloating));

    // 6. Secondary fullscreen never hides primary NormalFloating Dock.
    let mut w_b_fs = base(20, mon_b, mon_rc_b, work_rc_b);
    w_b_fs.style = 0;
    w_b_fs.frame_rect = mon_rc_b;
    let w_a_float = {
        let mut a = base(21, mon_a, mon_rc_a, work_rc_a);
        a.frame_rect = (100, 100, 1100, 800);
        a
    };
    let modes_sec = classify_monitor_window_modes(&[w_b_fs, w_a_float], false, None, &[]);
    assert_eq!(modes_sec.get(&mon_b), Some(&MonitorWindowMode::BorderlessFullscreen));
    assert_eq!(modes_sec.get(&mon_a), Some(&MonitorWindowMode::NormalFloating));

    // 7. Clicking empty desktop restores NormalFloating even if background maximized window exists.
    let mut bg_max = w_max;
    bg_max.is_foreground = false;
    let modes_desktop = classify_monitor_window_modes(&[bg_max], false, Some(mon_a), &[]);
    assert_eq!(modes_desktop.get(&mon_a), Some(&MonitorWindowMode::NormalFloating));
}


#[test]
fn foreground_menubar_filter_rejects_snow_shot_zero_rect_tool_noactivate_cloaked_iconic_and_desktop() {
    let valid_app = ForegroundWindowProps {
        is_valid_window: true,
        is_visible: true,
        is_iconic: false,
        cloaked: 0,
        ex_style: 0,
        client_width: 1280,
        client_height: 720,
        window_width: 1296,
        window_height: 759,
        is_own_process: false,
        class_name: "Chrome_WidgetWin_1",
    };
    assert!(is_eligible_foreground_menubar_window(&valid_app));

    // UWP / WinUI valid app window -> eligible
    let valid_uwp = ForegroundWindowProps {
        class_name: "ApplicationFrameWindow",
        ex_style: WS_EX_APPWINDOW.0,
        ..valid_app
    };
    assert!(is_eligible_foreground_menubar_window(&valid_uwp));

    // Snow_shot background hotkey / tray host with 0x0 client rect (even if window rect > 0) -> rejected
    let snow_shot_zero_client = ForegroundWindowProps {
        client_width: 0,
        client_height: 0,
        window_width: 16,
        window_height: 16,
        class_name: "SnowShotHostWindow",
        ..valid_app
    };
    assert!(!is_eligible_foreground_menubar_window(&snow_shot_zero_client));

    // Zero width OR zero height client/window rect -> rejected
    assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
        client_width: 0,
        ..valid_app
    }));
    assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
        client_height: 0,
        ..valid_app
    }));
    assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
        window_width: 0,
        ..valid_app
    }));
    assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
        window_height: 0,
        ..valid_app
    }));

    // WS_EX_TOOLWINDOW (alone or combined with WS_EX_APPWINDOW) -> rejected
    assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
        ex_style: WS_EX_TOOLWINDOW.0,
        ..valid_app
    }));
    assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
        ex_style: WS_EX_TOOLWINDOW.0 | WS_EX_APPWINDOW.0,
        ..valid_app
    }));

    // WS_EX_NOACTIVATE background helper / hotkey host -> rejected
    assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
        ex_style: WS_EX_NOACTIVATE.0,
        ..valid_app
    }));

    // WS_EX_TRANSPARENT click-through overlay -> rejected
    assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
        ex_style: WS_EX_TRANSPARENT.0,
        ..valid_app
    }));

    // DWMWA_CLOAKED != 0 -> rejected
    assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
        cloaked: 1,
        ..valid_app
    }));
    assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
        cloaked: 2,
        ..valid_app
    }));

    // Minimized (`IsIconic`, e.g. minimized Terminal still lingering as foreground) -> rejected
    assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
        is_iconic: true,
        ..valid_app
    }));

    // Invisible (`!IsWindowVisible`) and invalid HWND -> rejected
    assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
        is_visible: false,
        ..valid_app
    }));
    assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
        is_valid_window: false,
        ..valid_app
    }));

    // Own shell process -> rejected
    assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
        is_own_process: true,
        ..valid_app
    }));

    // Desktop & shell surfaces (`Progman`, `WorkerW`, `SHELLDLL_DefView`, trays) -> rejected
    for shell_cls in [
        "Progman",
        "WorkerW",
        "SHELLDLL_DefView",
        "SysListView32",
        "Shell_TrayWnd",
        "Shell_SecondaryTrayWnd",
        "NotifyIconOverflowWindow",
        "TopLevelWindowForOverflowXamlIsland",
        "XamlExplorerHostIslandWindow",
    ] {
        assert!(
            !is_eligible_foreground_menubar_window(&ForegroundWindowProps {
                class_name: shell_cls,
                ..valid_app
            }),
            "shell class `{shell_cls}` must be rejected"
        );
    }

    // Screenshot overlay heuristic also recognizes Snow_shot for fullscreen exclusion.
    assert!(is_screenshot_or_overlay_exe("Snow_shot.exe"));
    assert!(is_screenshot_or_overlay_exe(r"C:\Tools\Snow_shot\snow_shot.exe"));
}


#[test]
fn patch_1_aumid_merge_and_managed_shell_ghost_window_filters() {
    // 1. Explicit `PKEY_AppUserModel_ID` merges running window from a different sub-exe path
    // back into its pinned `.lnk` Dock slot without duplicating icons.
    let pinned = vec![PinnedShortcut {
        app_id: "Com.Squirrel.Discord.Discord".into(),
        title: "Discord".into(),
        exe_path: Some(PathBuf::from(r"C:\Users\dev\AppData\Local\Discord\Update.exe")),
        launch_path: PathBuf::from(r"C:\Pins\Discord.lnk"),
        profile_directory: None,
    }];
    let running_with_aumid = RunningWindowInfo {
        hwnd: 5001,
        app_id: r"c:\users\dev\appdata\local\discord\app-1.0.91\discord.exe".into(),
        window_aumid: Some("com.squirrel.Discord.Discord".into()),
        process_aumid: None,
        title: "Discord".into(),
        app_name: "Discord".into(),
        exe_path: Some(PathBuf::from(
            r"C:\Users\dev\AppData\Local\Discord\app-1.0.91\Discord.exe",
        )),
        profile_directory: None,
        is_minimized: false,
    };
    let mut tracker = DockOrderTracker::new();
    let merged = tracker.merge(&pinned, &[running_with_aumid], 5001, &HashSet::new());
    assert_eq!(merged.len(), 1);
    assert!(merged[0].is_pinned && merged[0].is_running);
    assert_eq!(merged[0].app_id, "com.squirrel.discord.discord");
    assert_eq!(merged[0].hwnds, vec![5001]);

    // 2. ManagedShell ghost-window filters: `ITaskList_Deleted` & empty UWP hosts without
    // `WS_EX_WINDOWEDGE` must never enter the live Dock window list.
    let base = WindowFilterInput {
        is_visible: true,
        has_owner: false,
        ex_style: 0,
        cloaked: 0,
        is_own_process: false,
        class_name: "Chrome_WidgetWin_1",
    };
    assert!(is_taskbar_eligible_window_with_props(&base, false));
    assert!(!is_taskbar_eligible_window_with_props(&base, true));

    assert!(is_empty_immersive_shell_host("ApplicationFrameWindow", 0));
    assert!(!is_taskbar_eligible_window_with_props(
        &WindowFilterInput {
            class_name: "ApplicationFrameWindow",
            ex_style: 0,
            ..base
        },
        false
    ));
    assert!(is_empty_immersive_shell_host("Windows.UI.Core.CoreWindow", 0));
    assert!(!is_taskbar_eligible_window_with_props(
        &WindowFilterInput {
            class_name: "Windows.UI.Core.CoreWindow",
            ex_style: 0,
            ..base
        },
        false
    ));

    assert!(!is_empty_immersive_shell_host(
        "ApplicationFrameWindow",
        WS_EX_WINDOWEDGE.0
    ));
    assert!(is_taskbar_eligible_window_with_props(
        &WindowFilterInput {
            class_name: "ApplicationFrameWindow",
            ex_style: WS_EX_WINDOWEDGE.0,
            ..base
        },
        false
    ));
}

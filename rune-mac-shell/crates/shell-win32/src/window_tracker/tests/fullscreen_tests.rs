#[test]
fn rect_covers_monitor_distinguishes_fullscreen_from_menubar_maximized() {
    let mon = (0, 0, 2560, 1440);
    // True F11 / borderless fullscreen
    assert!(rect_covers_monitor((0, 0, 2560, 1440), mon));
    assert!(rect_covers_monitor((-8, -8, 2568, 1448), mon));
    // Maximized window below 28 DIP (42px @ 150% DPI) MenuBar work area (even with -8px DWM frame)
    assert!(!rect_covers_monitor((-8, 34, 2568, 1448), mon));
    // Maximized window above native taskbar
    assert!(!rect_covers_monitor((-8, -8, 2568, 1392), mon));

    let fg = get_foreground_info().hwnd;
    if fg != 0 {
        assert!(!is_primary_monitor_fullscreen(&[fg]));
    }
}

#[test]
fn detect_active_screenshot_overlay_handles_tools_and_exclusions() {
    use windows::Win32::UI::WindowsAndMessaging::WS_EX_TOPMOST;

    let mon1 = (0x100, (0, 0, 2560, 1440));
    let mon2 = (0x200, (2560, 0, 4480, 1080));
    let monitors = [mon1, mon2];

    let make_probe = |hwnd: isize,
                      class_name: &'static str,
                      exe_name: &'static str,
                      style: u32,
                      ex_style: u32,
                      rect: (i32, i32, i32, i32)| ScreenshotOverlayProbe {
        hwnd,
        is_visible: true,
        is_iconic: false,
        is_own_process: false,
        cloaked: 0,
        class_name,
        exe_name,
        style,
        ex_style,
        window_rect: rect,
        is_behind_desktop_or_wallpaper: false,
    };

    // 1. WeChat/Weixin topmost borderless Qt6 overlay -> detected!
    let wx = make_probe(
        10,
        "Qt662QWindowToolSaveBits",
        "Weixin.exe",
        0x9600_0000,
        WS_EX_TOPMOST.0 | WS_EX_TOOLWINDOW.0,
        mon1.1,
    );
    let res_wx = detect_active_screenshot_overlay(&[wx], &monitors, &[]);
    assert!(res_wx.active);
    assert_eq!(res_wx.primary_hwnd, 10);
    assert!(res_wx.is_topmost);
    assert_eq!(res_wx.covered_monitors, vec![0x100]);

    // 2. Multi-monitor spanning Snipaste / PixPin / ScreenClippingHost -> covers all spanned monitors!
    let span = make_probe(
        11,
        "Qt6Window",
        "Snipaste.exe",
        0x9600_0000,
        WS_EX_TOPMOST.0 | WS_EX_TOOLWINDOW.0,
        (0, 0, 4480, 1440),
    );
    let res_span = detect_active_screenshot_overlay(&[span], &monitors, &[]);
    assert!(res_span.active);
    assert_eq!(res_span.covered_monitors, vec![0x100, 0x200]);

    let pix = make_probe(
        12,
        "Qt6QWindowIcon",
        "PixPin.exe",
        0x9600_0000,
        WS_EX_TOPMOST.0,
        mon1.1,
    );
    assert!(detect_active_screenshot_overlay(&[pix], &monitors, &[]).active);

    let win11_snip = make_probe(
        13,
        "Windows.UI.Core.CoreWindow",
        "ScreenClippingHost.exe",
        0x9600_0000,
        WS_EX_TOPMOST.0,
        mon1.1,
    );
    assert!(detect_active_screenshot_overlay(&[win11_snip], &monitors, &[]).active);

    // 3. Non-topmost known screenshot overlay records `is_topmost == false` so overlays yield below it!
    let non_topmost_tool = make_probe(
        14,
        "wxScreenShotWnd",
        "QQScreenshot.exe",
        0x9600_0000,
        WS_EX_TOOLWINDOW.0,
        mon1.1,
    );
    let res_nontop = detect_active_screenshot_overlay(&[non_topmost_tool], &monitors, &[]);
    assert!(res_nontop.active);
    assert!(!res_nontop.is_topmost);
    assert_eq!(res_nontop.primary_hwnd, 14);

    // 4. Negative cases: WS_EX_TRANSPARENT, small pin sticker, WorkerW/Wallpaper Engine, captioned browser, own-process.
    let transparent_hud = make_probe(
        20,
        "Qt6Window",
        "Snipaste.exe",
        0x9600_0000,
        WS_EX_TOPMOST.0 | WS_EX_TRANSPARENT.0,
        mon1.1,
    );
    let small_pin = make_probe(
        21,
        "Qt6Window",
        "Snipaste.exe",
        0x9600_0000,
        WS_EX_TOPMOST.0 | WS_EX_TOOLWINDOW.0,
        (200, 200, 520, 440),
    );
    let worker_w = make_probe(
        22,
        "WorkerW",
        "wallpaper64.exe",
        0x9600_0000,
        WS_EX_TOPMOST.0,
        mon1.1,
    );
    let chrome = make_probe(
        23,
        "Chrome_WidgetWin_1",
        "chrome.exe",
        0x16CF_0000 | WS_CAPTION.0,
        WS_EX_APPWINDOW.0,
        mon1.1,
    );
    let mut own = make_probe(
        24,
        "RuneWindow",
        "shell-app.exe",
        0x9600_0000,
        WS_EX_TOPMOST.0 | WS_EX_TOOLWINDOW.0,
        mon1.1,
    );
    own.is_own_process = true;

    let neg = detect_active_screenshot_overlay(
        &[transparent_hud, small_pin, worker_w, chrome, own],
        &monitors,
        &[],
    );
    assert!(!neg.active);
    assert!(neg.covered_monitors.is_empty());
}

#[test]
fn classify_window_ecology_tracks_focused_fullscreen_and_clears_on_desktop_or_other_monitor() {
    let mon1 = (0, 0, 2560, 1440);
    let work1 = (0, 42, 2560, 1440);
    let mon2 = (2560, 0, 4480, 1080);
    let work2 = (2560, 28, 4480, 1080);

    let probe = |hwnd: isize,
                 monitor_id: isize,
                 is_foreground: bool,
                 is_zoomed: bool,
                 style: u32,
                 frame_rect: (i32, i32, i32, i32),
                 monitor_rect: (i32, i32, i32, i32),
                 work_rect: (i32, i32, i32, i32)| MonitorWindowProbe {
        hwnd,
        monitor_id,
        owner_root_hwnd: 0,
        is_visible: true,
        is_iconic: false,
        is_zoomed,
        is_foreground,
        is_topmost: false,
        is_own_process: false,
        cloaked: 0,
        class_name: "UnrealWindow",
        exe_name: "game.exe",
        style,
        ex_style: 0,
        raw_window_rect: Some(frame_rect),
        frame_rect,
        monitor_rect,
        work_rect,
        is_behind_desktop_or_wallpaper: false,
    };

    // 1. Borderless fullscreen game in foreground on monitor 1 -> focused_fullscreen_monitor = Some(0x100).
    let focused_game = probe(10, 0x100, true, false, 0x9600_0000, mon1, mon1, work1);
    let snap_fg = classify_window_ecology(std::slice::from_ref(&focused_game), false, None, &[]);
    assert_eq!(
        snap_fg.modes.get(&0x100),
        Some(&MonitorWindowMode::BorderlessFullscreen)
    );
    assert_eq!(snap_fg.focused_fullscreen_monitor, Some(0x100));

    // 2. Exclusive D3D fullscreen in foreground on monitor 1 -> ExclusiveD3DFullscreen + focused Some(0x100).
    let snap_d3d = classify_window_ecology(std::slice::from_ref(&focused_game), true, None, &[]);
    assert_eq!(
        snap_d3d.modes.get(&0x100),
        Some(&MonitorWindowMode::ExclusiveD3DFullscreen)
    );
    assert_eq!(snap_d3d.focused_fullscreen_monitor, Some(0x100));

    // 3. Fullscreen window on monitor 1 loses focus to normal window on monitor 2 -> mode stays fullscreen,
    //    but focused_fullscreen_monitor clears to None.
    let unfocused_game = probe(10, 0x100, false, false, 0x9600_0000, mon1, mon1, work1);
    let mon2_normal = probe(
        20,
        0x200,
        true,
        false,
        0x16CF_0000,
        (2700, 100, 3600, 900),
        mon2,
        work2,
    );
    let snap_other = classify_window_ecology(&[mon2_normal, unfocused_game.clone()], false, None, &[]);
    assert_eq!(
        snap_other.modes.get(&0x100),
        Some(&MonitorWindowMode::BorderlessFullscreen)
    );
    assert_eq!(snap_other.focused_fullscreen_monitor, None);

    // 4. Desktop focused -> clears focused_fullscreen_monitor to None even if window flag were stale.
    let snap_desktop = classify_window_ecology(&[focused_game], false, Some(0x100), &[]);
    assert_eq!(snap_desktop.focused_fullscreen_monitor, None);

    // 5. Ordinary maximized window below MenuBar work area -> Win11MaximizedOrBottomSnap, never fullscreen.
    let maximized = probe(30, 0x100, true, true, 0x16CF_0000, work1, mon1, work1);
    let snap_max = classify_window_ecology(&[maximized], false, None, &[]);
    assert_eq!(
        snap_max.modes.get(&0x100),
        Some(&MonitorWindowMode::Win11MaximizedOrBottomSnap)
    );
    assert_eq!(snap_max.focused_fullscreen_monitor, None);
}

#[test]
fn classify_window_ecology_tracks_occluded_monitors_for_fullscreen_and_zoomed_windows() {
    let mon1 = (0, 0, 2560, 1440);
    let work1 = (0, 42, 2560, 1440);
    let mon2 = (2560, 0, 5120, 1440);
    let work2 = (2560, 42, 5120, 1440);

    let probe = |hwnd: isize,
                 monitor_id: isize,
                 is_foreground: bool,
                 is_zoomed: bool,
                 style: u32,
                 frame_rect: (i32, i32, i32, i32),
                 monitor_rect: (i32, i32, i32, i32),
                 work_rect: (i32, i32, i32, i32)| MonitorWindowProbe {
        hwnd,
        monitor_id,
        owner_root_hwnd: 0,
        is_visible: true,
        is_iconic: false,
        is_zoomed,
        is_foreground,
        is_topmost: false,
        is_own_process: false,
        cloaked: 0,
        class_name: "Chrome_WidgetWin_1",
        exe_name: "chrome.exe",
        style,
        ex_style: 0,
        raw_window_rect: Some(frame_rect),
        frame_rect,
        monitor_rect,
        work_rect,
        is_behind_desktop_or_wallpaper: false,
    };

    // 1. Fullscreen window -> occluded_monitors contains monitor 1.
    let fs_win = probe(1, 0x100, true, false, 0x9600_0000, mon1, mon1, work1);
    let snap_fs = classify_window_ecology(&[fs_win], false, None, &[]);
    assert!(snap_fs.occluded_monitors.contains(&0x100));

    // 2. Maximized window (is_zoomed = true) -> occluded_monitors contains monitor 1.
    let zoomed = probe(2, 0x100, true, true, 0x16CF_0000, work1, mon1, work1);
    let snap_zoom = classify_window_ecology(std::slice::from_ref(&zoomed), false, None, &[]);
    assert!(snap_zoom.occluded_monitors.contains(&0x100));

    // 3. Bottom half Aero-Snap (is_zoomed = false) -> Win11MaximizedOrBottomSnap for dock, NOT occluded.
    let half_snap = probe(
        3,
        0x200,
        true,
        false,
        0x16CF_0000,
        (2560, 42, 3840, 1440),
        mon2,
        work2,
    );
    let snap_half = classify_window_ecology(&[half_snap], false, None, &[]);
    assert_eq!(
        snap_half.modes.get(&0x200),
        Some(&MonitorWindowMode::Win11MaximizedOrBottomSnap)
    );
    assert!(!snap_half.occluded_monitors.contains(&0x200));

    // 4. Floating window -> NOT occluded; Win+D / desktop focused on monitor 1 -> NOT occluded.
    let floating = probe(
        4,
        0x200,
        true,
        false,
        0x16CF_0000,
        (2700, 120, 3500, 900),
        mon2,
        work2,
    );
    let snap_desktop = classify_window_ecology(&[zoomed, floating], false, Some(0x100), &[]);
    assert!(!snap_desktop.occluded_monitors.contains(&0x100));
    assert!(!snap_desktop.occluded_monitors.contains(&0x200));
}

#[test]
fn runtime_rcwork_reset_never_promotes_maximized_window_to_fullscreen() {
    use windows::Win32::UI::WindowsAndMessaging::{WS_MAXIMIZE, WS_THICKFRAME};

    struct ResetEstablishedGuard;
    impl Drop for ResetEstablishedGuard {
        fn drop(&mut self) {
            set_menubar_workarea_established(false);
        }
    }

    let mon = (0, 0, 2560, 1440);
    let reset_work = (0, 0, 2560, 1440); // Explorer reset rcWork.top back to 0 at runtime
    let reserved_work = (0, 42, 2560, 1440);
    let dwm_overhang_raw = (-8, -8, 2568, 1448);
    let style_captioned_thick = WS_CAPTION.0 | WS_THICKFRAME.0 | WS_MAXIMIZE.0;

    let _serial = LIVE_TRACKER_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _state_guard = crate::explorer_guard::tests::lock_test_state();
    let _guard = ResetEstablishedGuard;
    set_menubar_workarea_established(true);
    assert!(is_menubar_workarea_established());

    // 1. Chromium F11 with `raw == mon` while Explorer reset rcWork.top=0 -> STILL TrueFullscreen!
    assert!(is_true_fullscreen_window_on_monitor_for_class(
        false,
        "Chrome_WidgetWin_1",
        mon,
        Some(mon),
        mon,
        reset_work,
        42,
        true,
        style_captioned_thick,
        true,
    ));

    // 2. Ordinary maximized Chrome / File Explorer / UWP with 4-edge -8px DWM overhang after
    //    Explorer reset rcWork.top=0 MUST stay Win11MaximizedOrBottomSnap even when
    //    `MENUBAR_WORKAREA_ESTABLISHED == true` (NEVER fake-fullscreen)!
    let make_max_probe = |hwnd: isize, class_name: &'static str, exe_name: &'static str, work_rect| {
        MonitorWindowProbe {
            hwnd,
            monitor_id: 0x100,
            owner_root_hwnd: 0,
            is_visible: true,
            is_iconic: false,
            is_zoomed: true,
            is_foreground: true,
            is_topmost: false,
            is_own_process: false,
            cloaked: 0,
            class_name,
            exe_name,
            style: style_captioned_thick,
            ex_style: WS_EX_WINDOWEDGE.0,
            raw_window_rect: Some(dwm_overhang_raw),
            frame_rect: mon,
            monitor_rect: mon,
            work_rect,
            is_behind_desktop_or_wallpaper: false,
        }
    };

    for (class_name, exe_name) in [
        ("Chrome_WidgetWin_1", "chrome.exe"),
        ("CabinetWClass", "explorer.exe"),
        ("ApplicationFrameWindow", "ApplicationFrameHost.exe"),
    ] {
        let probe = make_max_probe(0x7101, class_name, exe_name, reset_work);
        let snap = classify_window_ecology(&[probe], false, None, &[]);
        assert_eq!(
            snap.modes.get(&0x100),
            Some(&MonitorWindowMode::Win11MaximizedOrBottomSnap),
            "{class_name} must NOT become fullscreen on runtime rcWork.top=0 reset"
        );
        assert_eq!(snap.focused_fullscreen_monitor, None);
    }

    // 3. After silent SPI_SETWORKAREA restores `rcWork = (0, 42, 2560, 1440)` while Chrome has not
    //    yet re-snapped (`ext == mon, raw == -8 overhang`), Chrome still stays Maximized, whereas
    //    UWP `ApplicationFrameWindow` covering a reserved workarea counts as Fullscreen!
    let chrome_mid_resnap = make_max_probe(0x7102, "Chrome_WidgetWin_1", "chrome.exe", reserved_work);
    assert_eq!(
        classify_window_ecology(&[chrome_mid_resnap], false, None, &[]).modes.get(&0x100),
        Some(&MonitorWindowMode::Win11MaximizedOrBottomSnap)
    );
    let uwp_fullscreen = make_max_probe(
        0x7103,
        "ApplicationFrameWindow",
        "ApplicationFrameHost.exe",
        reserved_work,
    );
    assert_eq!(
        classify_window_ecology(&[uwp_fullscreen], false, None, &[]).modes.get(&0x100),
        Some(&MonitorWindowMode::BorderlessFullscreen)
    );
}

#[test]
fn unreserved_workarea_distinguishes_maximized_dwm_overhang_from_f11() {
    use windows::Win32::UI::WindowsAndMessaging::{WS_MAXIMIZE, WS_THICKFRAME};

    let mon = (0, 0, 2560, 1440);
    let unreserved_work = (0, 0, 2560, 1440);
    let taskbar_work = (0, 0, 2560, 1392);
    let style_captioned_thick = WS_CAPTION.0 | WS_THICKFRAME.0 | WS_MAXIMIZE.0;
    let dwm_overhang_raw = (-8, -8, 2568, 1448);

    // 1. User disabled reserve_menubar_workarea (`established=false`) and taskbar is hidden:
    //    Normal maximized window with 4-edge DWM overhang is excluded (`false`).
    assert!(!is_true_fullscreen_window_on_monitor_with_policy(
        false,
        mon,
        Some(dwm_overhang_raw),
        mon,
        unreserved_work,
        42,
        true,
        style_captioned_thick,
        false,
    ));

    // 2. F11 fullscreen (`raw == mon`) with `WS_CAPTION | WS_THICKFRAME` and `IsZoomed == true`
    //    under unreserved workarea MUST still be recognized as TrueFullscreen (`true`)!
    assert!(is_true_fullscreen_window_on_monitor_with_policy(
        false,
        mon,
        Some(mon),
        mon,
        unreserved_work,
        42,
        true,
        style_captioned_thick,
        false,
    ));

    // 3. When native taskbar reserves bottom (`work_bottom < mon.bottom - 1`), any window covering
    //    full `mon` down to `mon.bottom` cannot be a normal maximized window -> `true`.
    assert!(is_true_fullscreen_window_on_monitor_with_policy(
        false,
        mon,
        Some(dwm_overhang_raw),
        mon,
        taskbar_work,
        42,
        true,
        style_captioned_thick,
        false,
    ));

    // 4. `is_transient_unreserved_maximized_window` has no `|| has_resizable_caption` loophole:
    //    `raw == mon` with `WS_CAPTION | WS_THICKFRAME` returns `false`, only `raw.top <= mon.top - 4` returns `true`.
    assert!(!is_transient_unreserved_maximized_window(
        mon.1,
        0,
        42,
        true,
        Some(mon),
        style_captioned_thick,
    ));
    assert!(is_transient_unreserved_maximized_window(
        mon.1,
        0,
        42,
        true,
        Some(dwm_overhang_raw),
        style_captioned_thick,
    ));
}

#[test]
fn z_order_owned_popups_and_small_unfocused_topmost_do_not_break_fullscreen() {
    use windows::Win32::UI::WindowsAndMessaging::WS_EX_TOPMOST;

    let mon = (0, 0, 2000, 1000); // area = 2,000,000; 30% = 600,000
    let work = (0, 40, 2000, 1000);

    let fullscreen_f = MonitorWindowProbe {
        hwnd: 0xF001,
        monitor_id: 0x100,
        owner_root_hwnd: 0,
        is_visible: true,
        is_iconic: false,
        is_zoomed: false,
        is_foreground: false,
        is_topmost: false,
        is_own_process: false,
        cloaked: 0,
        class_name: "mpv",
        exe_name: "mpv.exe",
        style: WS_POPUP.0,
        ex_style: 0,
        raw_window_rect: Some(mon),
        frame_rect: mon,
        monitor_rect: mon,
        work_rect: work,
        is_behind_desktop_or_wallpaper: false,
    };

    // 1. GW_OWNER owned control bar (even focused and above F in Z-order) keeps F fullscreen!
    let owned_ctrl = MonitorWindowProbe {
        hwnd: 0xA001,
        owner_root_hwnd: fullscreen_f.hwnd,
        is_foreground: true,
        class_name: "mpv_ctrl",
        frame_rect: (400, 820, 1600, 960),
        raw_window_rect: Some((400, 820, 1600, 960)),
        ..fullscreen_f.clone()
    };
    let snap_owned = classify_monitor_window_modes(&[owned_ctrl, fullscreen_f.clone()], false, None, &[]);
    assert_eq!(snap_owned.get(&0x100), Some(&MonitorWindowMode::BorderlessFullscreen));

    // 1b. Sibling popup sharing the same non-zero GW_OWNER root host also keeps F fullscreen!
    let fs_with_host = MonitorWindowProbe {
        owner_root_hwnd: 0xDEAD_1000,
        ..fullscreen_f.clone()
    };
    let sibling_popup = MonitorWindowProbe {
        hwnd: 0xA002,
        owner_root_hwnd: 0xDEAD_1000,
        is_foreground: true,
        class_name: "mpv_sibling_popup",
        frame_rect: (400, 820, 1600, 960),
        raw_window_rect: Some((400, 820, 1600, 960)),
        ..fullscreen_f.clone()
    };
    let snap_sibling = classify_monitor_window_modes(&[sibling_popup, fs_with_host], false, None, &[]);
    assert_eq!(snap_sibling.get(&0x100), Some(&MonitorWindowMode::BorderlessFullscreen));

    // 2. Small (<30%) unfocused WS_EX_TOPMOST patch (e.g. 590,000 px^2 < 600,000 px^2) keeps F fullscreen!
    let mini_topmost = MonitorWindowProbe {
        hwnd: 0xB001,
        owner_root_hwnd: 0,
        is_foreground: false,
        is_topmost: true,
        class_name: "PiPWindow",
        exe_name: "pip.exe",
        ex_style: WS_EX_TOPMOST.0,
        frame_rect: (100, 100, 1100, 690), // 1000 * 590 = 590,000 (29.5%)
        raw_window_rect: Some((100, 100, 1100, 690)),
        ..fullscreen_f.clone()
    };
    let snap_mini = classify_monitor_window_modes(&[mini_topmost, fullscreen_f.clone()], false, None, &[]);
    assert_eq!(snap_mini.get(&0x100), Some(&MonitorWindowMode::BorderlessFullscreen));

    // 3. Exactly 30% unfocused topmost patch OR focused topmost OR independent normal app -> exits fullscreen!
    let large_topmost = MonitorWindowProbe {
        hwnd: 0xB002,
        owner_root_hwnd: 0,
        is_foreground: false,
        is_topmost: true,
        class_name: "TopmostPanel",
        exe_name: "panel.exe",
        ex_style: WS_EX_TOPMOST.0,
        frame_rect: (100, 100, 1100, 700), // 1000 * 600 = 600,000 (30.0%)
        raw_window_rect: Some((100, 100, 1100, 700)),
        ..fullscreen_f.clone()
    };
    let snap_large_top = classify_monitor_window_modes(&[large_topmost, fullscreen_f.clone()], false, None, &[]);
    assert_eq!(snap_large_top.get(&0x100), Some(&MonitorWindowMode::NormalFloating));

    let independent_fg = MonitorWindowProbe {
        hwnd: 0xC001,
        owner_root_hwnd: 0,
        is_foreground: true,
        is_topmost: false,
        class_name: "CabinetWClass",
        exe_name: "explorer.exe",
        style: WS_CAPTION.0,
        frame_rect: (200, 100, 1200, 700),
        raw_window_rect: Some((200, 100, 1200, 700)),
        ..fullscreen_f.clone()
    };
    let snap_indep = classify_monitor_window_modes(&[independent_fg, fullscreen_f], false, None, &[]);
    assert_eq!(snap_indep.get(&0x100), Some(&MonitorWindowMode::NormalFloating));
}

#[test]
fn aero_snap_and_explorer_shell_overlays_never_trigger_screenshot_yield() {
    use windows::Win32::UI::WindowsAndMessaging::WS_EX_TOPMOST;

    let mon_left = (0x101, (-1920, 0, 0, 1080));
    let mon_right = (0x102, (0, 0, 2560, 1440));
    let mon_bottom = (0x103, (0, 1440, 1920, 2520));
    let monitors = [mon_left, mon_right, mon_bottom];

    assert!(is_non_screenshot_system_shell_exe("explorer.exe"));
    assert!(is_non_screenshot_system_shell_exe(r"C:\Windows\System32\dwm.exe"));
    assert!(is_non_screenshot_system_shell_exe("ShellExperienceHost.exe"));
    assert!(!is_non_screenshot_system_shell_exe("SnippingTool.exe"));
    assert!(!is_non_screenshot_system_shell_exe("ScreenClippingHost.exe"));
    assert!(!is_non_screenshot_system_shell_exe("PixPin.exe"));

    let make_probe = |hwnd: isize,
                      class_name: &'static str,
                      exe_name: &'static str,
                      rect: (i32, i32, i32, i32)| ScreenshotOverlayProbe {
        hwnd,
        is_visible: true,
        is_iconic: false,
        is_own_process: false,
        cloaked: 0,
        class_name,
        exe_name,
        style: WS_POPUP.0,
        ex_style: WS_EX_TOPMOST.0 | WS_EX_TOOLWINDOW.0,
        window_rect: rect,
        is_behind_desktop_or_wallpaper: false,
    };

    let false_positives = [
        make_probe(0x9001, "PhantomWindow", "explorer.exe", mon_right.1),
        make_probe(0x9002, "ForegroundStaging", "dwm.exe", mon_left.1),
        make_probe(0x9003, "XamlExplorerHostIslandWindow", "ShellExperienceHost.exe", mon_right.1),
        make_probe(0x9004, "MultitaskingViewFrame", "explorer.exe", mon_bottom.1),
        make_probe(0x9005, "CustomSnapGlassHost", "explorer.exe", mon_left.1),
        make_probe(0x9006, "DwmAeroSnapOverlay", "dwm.exe", mon_bottom.1),
    ];
    let res_snap = detect_active_screenshot_overlay(&false_positives, &monitors, &[]);
    assert!(!res_snap.active);
    assert!(res_snap.covered_monitors.is_empty());

    let real_tools = [
        make_probe(0x9101, "SnippingWindow", "SnippingTool.exe", mon_right.1),
        make_probe(0x9102, "Microsoft.UI.Content.PopupWindowSiteBridge", "ScreenClippingHost.exe", mon_left.1),
        make_probe(0x9103, "SnapshotWnd", "custom_helper.exe", mon_bottom.1),
        make_probe(0x9104, "PixPinCanvas", "PixPin.exe", mon_right.1),
    ];
    for tool in real_tools {
        let res = detect_active_screenshot_overlay(&[tool], &monitors, &[]);
        assert!(res.active);
    }
}

#[test]
fn screen_recorder_overlays_never_split_brain_into_borderless_fullscreen() {
    use windows::Win32::UI::WindowsAndMessaging::{WS_EX_LAYERED, WS_EX_TOPMOST};

    let mon1 = (0x101, (0, 0, 2560, 1440));
    let work1 = (0, 42, 2560, 1440);
    let mon2 = (0x102, (2560, 0, 4480, 1080));
    let monitors = [mon1, mon2];

    let ss_probe = |hwnd: isize,
                    class_name: &'static str,
                    exe_name: &'static str,
                    style: u32,
                    ex_style: u32,
                    window_rect: (i32, i32, i32, i32)| ScreenshotOverlayProbe {
        hwnd,
        is_visible: true,
        is_iconic: false,
        is_own_process: false,
        cloaked: 0,
        class_name,
        exe_name,
        style,
        ex_style,
        window_rect,
        is_behind_desktop_or_wallpaper: false,
    };

    let eco_probe = |hwnd: isize,
                     class_name: &'static str,
                     exe_name: &'static str,
                     style: u32,
                     ex_style: u32,
                     frame_rect: (i32, i32, i32, i32)| MonitorWindowProbe {
        hwnd,
        monitor_id: mon1.0,
        owner_root_hwnd: 0,
        is_visible: true,
        is_iconic: false,
        is_zoomed: false,
        is_foreground: true,
        is_topmost: (ex_style & WS_EX_TOPMOST.0) != 0,
        is_own_process: false,
        cloaked: 0,
        class_name,
        exe_name,
        style,
        ex_style,
        raw_window_rect: Some(frame_rect),
        frame_rect,
        monitor_rect: mon1.1,
        work_rect: work1,
        is_behind_desktop_or_wallpaper: false,
    };

    // 1. Known recorders + unknown third-party Qt/WPF layered topmost (`WS_EX_APPWINDOW`) +
    //    multi-monitor non-topmost selection mask MUST all yield as screenshot overlays AND stay
    //    `NormalFloating` (zero split-brain into `BorderlessFullscreen`).
    let recorder_cases = [
        ("EVMainWnd", "evcapture.exe", WS_POPUP.0, WS_EX_TOPMOST.0 | WS_EX_APPWINDOW.0, mon1.1),
        ("bdcamWnd", "bandicam.exe", WS_POPUP.0, WS_EX_TOPMOST.0 | WS_EX_APPWINDOW.0, mon1.1),
        ("obs64Wnd", "obs64.exe", WS_POPUP.0, WS_EX_TOPMOST.0, mon1.1),
        ("ApowerRecWnd", "apowerrec.exe", WS_POPUP.0, WS_EX_TOPMOST.0, mon1.1),
        ("XunjieLuping", "xunjieluping.exe", WS_POPUP.0, WS_EX_TOPMOST.0, mon1.1),
        (
            "Qt650QWindowIcon",
            "MyStudioRecorder.exe",
            WS_POPUP.0,
            WS_EX_TOPMOST.0 | WS_EX_LAYERED.0 | WS_EX_APPWINDOW.0,
            mon1.1,
        ),
        (
            "Qt650QWindowIcon",
            "MyStudioRecorder.exe",
            WS_POPUP.0,
            WS_EX_APPWINDOW.0,
            (0, 0, 4480, 1440),
        ),
    ];

    for (idx, (cls, exe, style, ex_style, rect)) in recorder_cases.into_iter().enumerate() {
        let hwnd = 0xA100 + idx as isize;
        let ss = detect_active_screenshot_overlay(
            &[ss_probe(hwnd, cls, exe, style, ex_style, rect)],
            &monitors,
            &[],
        );
        assert!(ss.active, "{exe} ({cls}) must trigger screenshot/recording yield");

        let eco = classify_window_ecology(
            &[eco_probe(hwnd, cls, exe, style, ex_style, rect)],
            false,
            None,
            &[],
        );
        assert_eq!(
            eco.modes.get(&mon1.0),
            Some(&MonitorWindowMode::NormalFloating),
            "{exe} ({cls}) must NOT split-brain into BorderlessFullscreen"
        );
    }

    // 2. Chrome F11 fullscreen remains BorderlessFullscreen and never triggers screenshot yield.
    assert!(!detect_active_screenshot_overlay(
        &[ss_probe(0xB100, "Chrome_WidgetWin_1", "chrome.exe", WS_CAPTION.0, 0, mon1.1)],
        &monitors,
        &[],
    ).active);
    let chrome_eco = classify_window_ecology(
        &[eco_probe(0xB100, "Chrome_WidgetWin_1", "chrome.exe", WS_CAPTION.0, 0, mon1.1)],
        false,
        None,
        &[],
    );
    assert_eq!(chrome_eco.modes.get(&mon1.0), Some(&MonitorWindowMode::BorderlessFullscreen));
}

#[test]
fn screenshot_teardown_filter_blocks_child_window_storm_and_catches_active_overlay() {
    use windows::Win32::UI::WindowsAndMessaging::EVENT_OBJECT_DESTROY;

    assert!(!events::should_wake_screenshot_overlay_on_teardown_event(
        false,
        EVENT_OBJECT_HIDE,
        0xDEAD,
        0xDEAD,
        true,
    ));
    assert!(!events::should_wake_screenshot_overlay_on_teardown_event(
        true,
        EVENT_OBJECT_LOCATIONCHANGE,
        0xDEAD,
        0xDEAD,
        true,
    ));
    // Child controls inside an active recorder (`is_root_window == false`, `raw != active`) MUST NOT wake.
    for ev in [EVENT_OBJECT_HIDE, EVENT_OBJECT_DESTROY, EVENT_OBJECT_CLOAKED] {
        assert!(!events::should_wake_screenshot_overlay_on_teardown_event(
            true, ev, 0xBEEF, 0xDEAD, false,
        ));
    }
    // The active overlay itself closing/hiding (`raw == active`) wakes even if `GetAncestor` failed (`is_root = false`).
    for ev in [EVENT_OBJECT_HIDE, EVENT_OBJECT_DESTROY, EVENT_OBJECT_CLOAKED] {
        assert!(events::should_wake_screenshot_overlay_on_teardown_event(
            true, ev, 0xDEAD, 0xDEAD, false,
        ));
    }
    assert!(events::should_wake_screenshot_overlay_on_teardown_event(
        true,
        EVENT_OBJECT_HIDE,
        0xCAFE,
        0xDEAD,
        true,
    ));
}

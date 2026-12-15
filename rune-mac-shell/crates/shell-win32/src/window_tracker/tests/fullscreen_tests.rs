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
fn fullscreen_candidate_rejects_tool_captioned_and_screenshot_overlays() {
    let mon = (0, 0, 2560, 1440);
    // True borderless game/video -> accepted
    assert!(is_fullscreen_window_candidate(
        "UnrealWindow",
        "game.exe",
        0x9600_0000, // WS_POPUP | WS_VISIBLE (no WS_CAPTION)
        0,
        mon,
        mon,
    ));
    // Window with WS_EX_TOOLWINDOW -> rejected
    assert!(!is_fullscreen_window_candidate(
        "Overlay",
        "app.exe",
        0x9600_0000,
        WS_EX_TOOLWINDOW.0,
        mon,
        mon,
    ));
    // Window retaining WS_CAPTION -> rejected
    assert!(!is_fullscreen_window_candidate(
        "Chrome_WidgetWin_1",
        "chrome.exe",
        0x16CF_0000 | WS_CAPTION.0,
        0,
        mon,
        mon,
    ));
    // Snipping Tool / PixPin / ScreenClippingHost -> rejected
    assert!(!is_fullscreen_window_candidate(
        "Windows.UI.Core.CoreWindow",
        "ScreenClippingHost.exe",
        0x9600_0000,
        0,
        mon,
        mon,
    ));
    assert!(!is_fullscreen_window_candidate(
        "Qt6Widget",
        "PixPin.exe",
        0x9600_0000,
        0,
        mon,
        mon,
    ));
}


#[test]
fn evaluate_fullscreen_monitor_ids_isolates_monitors_and_rejects_shell_and_maximized() {
    let mon1 = (0, 0, 2560, 1440);
    let mon2 = (2560, 0, 4480, 1080);

    let windows = vec![
        // Primary monitor: ordinary maximized browser (has WS_CAPTION) -> NOT fullscreen.
        FullscreenMonitorWindow {
            hwnd: 1,
            monitor_id: 0x100,
            class_name: "Chrome_WidgetWin_1",
            exe_name: "chrome.exe",
            style: 0x16CF_0000 | WS_CAPTION.0,
            ex_style: 0,
            window_rect: mon1,
            monitor_rect: mon1,
            is_own_process: false,
        },
        // Primary monitor: shell desktop wallpaper covering full monitor -> excluded.
        FullscreenMonitorWindow {
            hwnd: 2,
            monitor_id: 0x100,
            class_name: "WorkerW",
            exe_name: "explorer.exe",
            style: 0x9600_0000,
            ex_style: 0,
            window_rect: mon1,
            monitor_rect: mon1,
            is_own_process: false,
        },
        // Primary monitor: own-process fullscreen overlay -> excluded.
        FullscreenMonitorWindow {
            hwnd: 3,
            monitor_id: 0x100,
            class_name: "RuneShellOverlay",
            exe_name: "shell-app.exe",
            style: 0x9600_0000,
            ex_style: 0,
            window_rect: mon1,
            monitor_rect: mon1,
            is_own_process: true,
        },
        // Secondary monitor: true borderless fullscreen video player -> INCLUDED!
        FullscreenMonitorWindow {
            hwnd: 4,
            monitor_id: 0x200,
            class_name: "mpv",
            exe_name: "mpv.exe",
            style: 0x9600_0000,
            ex_style: 0,
            window_rect: mon2,
            monitor_rect: mon2,
            is_own_process: false,
        },
        // Secondary monitor: duplicate fullscreen window -> deduplicated.
        FullscreenMonitorWindow {
            hwnd: 5,
            monitor_id: 0x200,
            class_name: "UnrealWindow",
            exe_name: "game.exe",
            style: 0x9600_0000,
            ex_style: 0,
            window_rect: mon2,
            monitor_rect: mon2,
            is_own_process: false,
        },
    ];

    assert_eq!(evaluate_fullscreen_monitor_ids(&windows, &[]), vec![0x200]);
    // Ignoring both fullscreen HWNDs on monitor 2 yields empty set cleanly.
    assert!(evaluate_fullscreen_monitor_ids(&windows, &[4, 5]).is_empty());

    // Live call must not panic and must never misclassify own process.
    let _ = fullscreen_monitor_ids();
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
        is_visible: true,
        is_iconic: false,
        is_zoomed,
        is_foreground,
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
        is_visible: true,
        is_iconic: false,
        is_zoomed,
        is_foreground,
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


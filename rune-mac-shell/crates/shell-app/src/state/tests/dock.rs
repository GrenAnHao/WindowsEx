use super::*;

#[test]
fn bottom_wake_edge_scales_with_dpi_and_checks_monitor_bounds() {
    // 1.0x: 4px bottom strip => y in [1076, 1080]
    assert!(is_cursor_at_bottom_wake_edge((960, 1079), 0, 1920, 1080, 1.0));
    assert!(is_cursor_at_bottom_wake_edge((0, 1076), 0, 1920, 1080, 1.0));
    assert!(!is_cursor_at_bottom_wake_edge((960, 1075), 0, 1920, 1080, 1.0));
    assert!(!is_cursor_at_bottom_wake_edge((-1, 1079), 0, 1920, 1080, 1.0));
    assert!(!is_cursor_at_bottom_wake_edge((1920, 1079), 0, 1920, 1080, 1.0));

    // 1.5x: 6px bottom strip => y in [1434, 1440]
    assert!(is_cursor_at_bottom_wake_edge((1280, 1434), 0, 2560, 1440, 1.5));
    assert!(!is_cursor_at_bottom_wake_edge((1280, 1433), 0, 2560, 1440, 1.5));

    // 2.0x: 8px bottom strip => y in [2152, 2160]
    assert!(is_cursor_at_bottom_wake_edge((1920, 2152), 0, 3840, 2160, 2.0));
    assert!(!is_cursor_at_bottom_wake_edge((1920, 2151), 0, 3840, 2160, 2.0));
}

#[test]
fn expanded_dock_keep_open_rect_includes_fisheye_headroom_and_12dip_buffer() {
    let rest = DockBoundsDip {
        x: 660.0,
        y: 62.0,
        width: 600.0,
        height: 64.0,
        radius: 16.0,
    };
    // Live fisheye expanded wider by 30 DIP on each side
    let expanded = compute_expanded_dock_keep_open_rect_px(
        (0, 1080 - 132),
        1080,
        rest,
        (630.0, 1290.0),
        1.0,
    );
    // Horizontal: [630 - 12, 1290 + 12] = [618, 1302]
    assert_eq!(expanded.left, 618);
    assert_eq!(expanded.right, 1302);
    // Vertical top: (1080 - 132) + (62 - 26 - 12) = 948 + 24 = 972; bottom = 1080
    assert_eq!(expanded.top, 972);
    assert_eq!(expanded.bottom, 1080);
    assert!(expanded.contains_point(960, 975)); // inside fisheye + 12 DIP buffer
    assert!(!expanded.contains_point(960, 971)); // strictly above expanded box
}

#[test]
fn hysteresis_requires_60ms_dwell_to_wake_and_resets_on_brief_touch() {
    let mut sm = DockAutoHideMachine::new();
    let base = DockAutoHideInput {
        now_ms: 0,
        user_auto_hide: false,
        should_dodge_windows: true,
        cursor_at_bottom_edge: false,
        cursor_in_expanded_dock: false,
        dock_popover_open: false,
    };

    // Starts hidden when a maximized/overlapping window is active.
    let d0 = sm.update(base);
    assert!(d0.dodge_mode);
    assert!(!d0.dock_peek_active);
    assert!(d0.should_hide);

    // Touch bottom edge for 59ms -> MUST NOT wake yet.
    assert!(sm.update(DockAutoHideInput { now_ms: 100, cursor_at_bottom_edge: true, ..base }).should_hide);
    assert!(sm.update(DockAutoHideInput { now_ms: 159, cursor_at_bottom_edge: true, ..base }).should_hide);

    // Leave bottom edge briefly at 160ms -> resets dwell timer.
    assert!(sm.update(DockAutoHideInput { now_ms: 160, cursor_at_bottom_edge: false, ..base }).should_hide);

    // Re-touch at 200ms -> still hidden at 240ms (40ms elapsed), wakes at 260ms (60ms elapsed)!
    assert!(sm.update(DockAutoHideInput { now_ms: 200, cursor_at_bottom_edge: true, ..base }).should_hide);
    assert!(sm.update(DockAutoHideInput { now_ms: 240, cursor_at_bottom_edge: true, ..base }).should_hide);
    let wake = sm.update(DockAutoHideInput { now_ms: 260, cursor_at_bottom_edge: true, ..base });
    assert!(wake.dock_peek_active);
    assert!(!wake.should_hide);
}

#[test]
fn hysteresis_keeps_open_in_expanded_box_and_waits_over_180ms_after_leave() {
    let mut sm = DockAutoHideMachine::new();
    let base = DockAutoHideInput {
        now_ms: 0,
        user_auto_hide: true,
        should_dodge_windows: false,
        cursor_at_bottom_edge: true,
        cursor_in_expanded_dock: false,
        dock_popover_open: false,
    };
    let _ = sm.update(base);
    let wake = sm.update(DockAutoHideInput { now_ms: 60, ..base });
    assert!(wake.dock_peek_active && !wake.should_hide);

    // Move upward into expanded Dock capsule (off bottom 4px strip) -> stays open indefinitely.
    let in_box = sm.update(DockAutoHideInput {
        now_ms: 500,
        cursor_at_bottom_edge: false,
        cursor_in_expanded_dock: true,
        ..base
    });
    assert!(in_box.dock_peek_active && !in_box.should_hide);

    // Leave expanded box at t=1000ms -> still open at t=1180ms (exact 180ms), re-entering at 1150ms cancels timer!
    assert!(!sm.update(DockAutoHideInput { now_ms: 1000, cursor_at_bottom_edge: false, cursor_in_expanded_dock: false, ..base }).should_hide);
    assert!(!sm.update(DockAutoHideInput { now_ms: 1120, cursor_at_bottom_edge: false, cursor_in_expanded_dock: false, ..base }).should_hide);
    assert!(!sm.update(DockAutoHideInput { now_ms: 1150, cursor_at_bottom_edge: false, cursor_in_expanded_dock: true, ..base }).should_hide);

    // Leave again at t=2000ms -> stays open at 2180ms (180ms), hides at 2181ms (> 180ms)!
    assert!(!sm.update(DockAutoHideInput { now_ms: 2000, cursor_at_bottom_edge: false, cursor_in_expanded_dock: false, ..base }).should_hide);
    assert!(!sm.update(DockAutoHideInput { now_ms: 2180, cursor_at_bottom_edge: false, cursor_in_expanded_dock: false, ..base }).should_hide);
    let hidden = sm.update(DockAutoHideInput { now_ms: 2181, cursor_at_bottom_edge: false, cursor_in_expanded_dock: false, ..base });
    assert!(!hidden.dock_peek_active);
    assert!(hidden.should_hide);
}

#[test]
fn dock_popover_open_holds_peek_visible_even_outside_capsule() {
    let mut sm = DockAutoHideMachine::new();
    let base = DockAutoHideInput {
        now_ms: 0,
        user_auto_hide: false,
        should_dodge_windows: true,
        cursor_at_bottom_edge: true,
        cursor_in_expanded_dock: false,
        dock_popover_open: false,
    };
    let _ = sm.update(base);
    assert!(!sm.update(DockAutoHideInput { now_ms: 60, ..base }).should_hide);

    // User right-clicks icon and moves pointer up into PopoverWindow (outside Dock capsule) for 5 seconds.
    for t in [200, 1000, 5000] {
        let d = sm.update(DockAutoHideInput {
            now_ms: t,
            cursor_at_bottom_edge: false,
            cursor_in_expanded_dock: false,
            dock_popover_open: true,
            ..base
        });
        assert!(d.dock_peek_active && !d.should_hide);
    }

    // Popover closes at t=5100ms while cursor is outside -> waits > 180ms before hiding.
    assert!(!sm.update(DockAutoHideInput { now_ms: 5100, cursor_at_bottom_edge: false, cursor_in_expanded_dock: false, dock_popover_open: false, ..base }).should_hide);
    assert!(!sm.update(DockAutoHideInput { now_ms: 5280, cursor_at_bottom_edge: false, cursor_in_expanded_dock: false, dock_popover_open: false, ..base }).should_hide);
    let hid = sm.update(DockAutoHideInput { now_ms: 5281, cursor_at_bottom_edge: false, cursor_in_expanded_dock: false, dock_popover_open: false, ..base });
    assert!(!hid.dock_peek_active && hid.should_hide);
}

#[test]
fn exiting_dodge_mode_restores_dock_immediately_and_clicking_visible_dock_stays_smooth() {
    let mut sm = DockAutoHideMachine::new();
    // Tick 0: unobstructed desktop, Dock visible, cursor hovers a Dock icon.
    let desktop = sm.update(DockAutoHideInput {
        now_ms: 0,
        user_auto_hide: false,
        should_dodge_windows: false,
        cursor_at_bottom_edge: false,
        cursor_in_expanded_dock: true,
        dock_popover_open: false,
    });
    assert!(!desktop.dodge_mode && !desktop.should_hide);

    // User clicks icon -> maximized window opens (`should_dodge_windows = true`) while cursor is still in Dock.
    let smooth = sm.update(DockAutoHideInput {
        now_ms: 40,
        user_auto_hide: false,
        should_dodge_windows: true,
        cursor_at_bottom_edge: false,
        cursor_in_expanded_dock: true,
        dock_popover_open: false,
    });
    assert!(smooth.dodge_mode && smooth.dock_peek_active && !smooth.should_hide);

    // Cursor moves into maximized app -> hides after > 180ms.
    assert!(!sm.update(DockAutoHideInput { now_ms: 100, user_auto_hide: false, should_dodge_windows: true, cursor_at_bottom_edge: false, cursor_in_expanded_dock: false, dock_popover_open: false }).should_hide);
    assert!(sm.update(DockAutoHideInput { now_ms: 281, user_auto_hide: false, should_dodge_windows: true, cursor_at_bottom_edge: false, cursor_in_expanded_dock: false, dock_popover_open: false }).should_hide);

    // Maximized window is unmaximized/minimized -> Dock immediately reappears.
    let back = sm.update(DockAutoHideInput {
        now_ms: 350,
        user_auto_hide: false,
        should_dodge_windows: false,
        cursor_at_bottom_edge: false,
        cursor_in_expanded_dock: false,
        dock_popover_open: false,
    });
    assert!(!back.dodge_mode && !back.dock_peek_active && !back.should_hide);
}

fn make_test_dock_entry(
    app_id: &str,
    title: &str,
    exe_path: Option<&str>,
    launch_path: Option<&str>,
    is_pinned: bool,
    is_running: bool,
) -> DockAppEntry {
    DockAppEntry {
        app_id: app_id.into(),
        title: title.into(),
        exe_path: exe_path.map(PathBuf::from),
        launch_path: launch_path.map(PathBuf::from),
        hwnds: Vec::new(),
        windows: Vec::new(),
        is_pinned,
        is_running,
        is_active: false,
        is_flashing: false,
        unread_count: 0,
        first_seen_seq: 0,
    }
}

#[test]
fn dock_slot_resolution_falls_back_to_exe_path_and_qq_family_stem() {
    let entries = vec![
        make_test_dock_entry(
            r"c:\windows\explorer.exe",
            "Explorer",
            Some(r"C:\Windows\explorer.exe"),
            Some(r"C:\Windows\explorer.exe"),
            true,
            false,
        ),
        make_test_dock_entry(
            r"c:\program files\google\chrome\application\chrome.exe",
            "Chrome",
            Some(r"C:\Program Files\Google\Chrome\Application\chrome.exe"),
            None,
            true,
            false,
        ),
        make_test_dock_entry(
            r"c:\program files (x86)\tencent\qq\bin\qqsclauncher.exe",
            "QQ",
            Some(r"C:\Program Files (x86)\Tencent\QQ\Bin\QQScLauncher.exe"),
            Some(r"C:\Pins\QQ.lnk"),
            true,
            false,
        ),
    ];

    // Unlisted HWND from QQ.exe must resolve to QQ's slot (index 2) instead of middle fallback (1).
    let qq_exe = Path::new(r"C:\Program Files (x86)\Tencent\QQ\Bin\QQ.exe");
    assert_eq!(
        crate::state::dock::resolve_dock_slot_index_for_target(&entries, None, 0x9999, Some(qq_exe)),
        2
    );

    // Exact exe path match for Chrome when HWND wasn't yet synced into dock_entries.
    let chrome_exe = Path::new(r"C:\Program Files\Google\Chrome\Application\chrome.exe");
    assert_eq!(
        crate::state::dock::resolve_dock_slot_index_for_target(
            &entries,
            None,
            0x8888,
            Some(chrome_exe),
        ),
        1
    );
}

#[test]
fn unpinned_recent_qq_keeps_background_tray_resident_dot_when_closed_to_tray() {
    let qq_tray = TrayIconEntry {
        id: "qq-live".into(),
        exe_name: r"C:\Program Files\Tencent\QQNT\QQ.exe".into(),
        is_visible: true,
        ..Default::default()
    };
    let unpinned_recent_qq = make_test_dock_entry(
        r"c:\program files\tencent\qqnt\qq.exe",
        "QQ",
        Some(r"C:\Program Files\Tencent\QQNT\QQ.exe"),
        Some(r"C:\Program Files\Tencent\QQNT\QQ.exe"),
        false,
        false,
    );
    assert!(ShellRuntime::is_entry_background_tray_resident_with_trays(
        &unpinned_recent_qq,
        std::slice::from_ref(&qq_tray),
    ));

    let running_qq = DockAppEntry {
        is_running: true,
        ..unpinned_recent_qq.clone()
    };
    assert!(!ShellRuntime::is_entry_background_tray_resident_with_trays(
        &running_qq,
        &[qq_tray],
    ));
    assert!(!ShellRuntime::is_entry_background_tray_resident_with_trays(
        &unpinned_recent_qq,
        &[],
    ));
}


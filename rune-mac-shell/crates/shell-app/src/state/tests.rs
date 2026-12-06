use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use rune::Pixels;
use shell_ui::{
    BLANK_FRAME_HASH, DockBoundsDip, DockState, MenuBarState, MotionConfig, PopoverState,
    SpotlightState, TrayRuntimeKey, UiLocale,
};
use shell_win32::{
    DockAppEntry, DockSnapshot, IconRgba, MonitorMetrics, PinStore, ShellSettingsStore,
    TrayIconEntry,
};

use super::icons::{APPS_LAUNCHER_ICON_CACHE_CAPACITY, LauncherIconLru, SpotlightIconLru};
use super::overlays::{
    NotificationActivatePlan, match_dock_entry_for_notification, plan_notification_activation,
};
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
fn notification_app_matcher_resolves_edge_attribution_and_electron_apps() {
    let dock = vec![
        DockAppEntry {
            app_id: "msedge".to_string(),
            title: "Microsoft Edge".to_string(),
            exe_path: Some(PathBuf::from(
                r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
            )),
            launch_path: None,
            is_pinned: true,
            is_running: true,
            is_active: false,
            is_flashing: false,
            unread_count: 0,
            first_seen_seq: 1,
            hwnds: vec![101],
            windows: Vec::new(),
        },
        DockAppEntry {
            app_id: "antigravity".to_string(),
            title: "Antigravity".to_string(),
            exe_path: Some(PathBuf::from(
                r"C:\Users\dev\AppData\Local\Programs\Antigravity\Antigravity.exe",
            )),
            launch_path: None,
            is_pinned: false,
            is_running: true,
            is_active: false,
            is_flashing: false,
            unread_count: 0,
            first_seen_seq: 2,
            hwnds: vec![202],
            windows: Vec::new(),
        },
    ];

    let web_notif = crate::os_services::SystemNotificationItem {
        id: 1,
        group_key: "edge-127".to_string(),
        app_id: "MSEdge._crx_127001".to_string(),
        parent_id: Some("Microsoft.MicrosoftEdge.Stable_8wekyb3d8bbwe!App".to_string()),
        app_name: "127.0.0.1".to_string(),
        attribution: "通过 Microsoft Edge".to_string(),
        title: "cef-rs-component".to_string(),
        body: "Deleted 1".to_string(),
        launch_arg: String::new(),
        activation_type: String::new(),
        logo_override_path: None,
        icon_key: "app:edge-127".to_string(),
        icon_rgba: None,
        creation_filetime: 100,
        timestamp_unix_secs: 100,
    };
    let matched_edge = match_dock_entry_for_notification(&web_notif, &dock);
    assert_eq!(matched_edge.map(|e| e.app_id.as_str()), Some("msedge"));

    let electron_notif = crate::os_services::SystemNotificationItem {
        id: 2,
        group_key: "electron.app.antigravity".to_string(),
        app_id: "electron.app.Antigravity".to_string(),
        parent_id: None,
        app_name: "Antigravity".to_string(),
        attribution: String::new(),
        title: "Antigravity".to_string(),
        body: "Agent finished".to_string(),
        launch_arg: String::new(),
        activation_type: String::new(),
        logo_override_path: None,
        icon_key: "app:electron.app.antigravity".to_string(),
        icon_rgba: None,
        creation_filetime: 200,
        timestamp_unix_secs: 200,
    };
    let matched_ag = match_dock_entry_for_notification(&electron_notif, &dock);
    assert_eq!(matched_ag.map(|e| e.app_id.as_str()), Some("antigravity"));
}

#[test]
fn notification_activation_plan_never_cold_spawns_closed_apps_and_wakes_running_window_or_tray()
{
    let dock = vec![
        // Pinned on Dock but NOT running!
        DockAppEntry {
            app_id: "qoder".to_string(),
            title: "Qoder CN".to_string(),
            exe_path: Some(PathBuf::from(r"C:\Apps\Qoder\Qoder.exe")),
            launch_path: Some(PathBuf::from(r"C:\Apps\Qoder\Qoder.lnk")),
            is_pinned: true,
            is_running: false,
            is_active: false,
            is_flashing: false,
            unread_count: 0,
            first_seen_seq: 1,
            hwnds: Vec::new(),
            windows: Vec::new(),
        },
        // Running desktop app with window.
        DockAppEntry {
            app_id: "antigravity".to_string(),
            title: "Antigravity".to_string(),
            exe_path: Some(PathBuf::from(r"C:\Apps\Antigravity\Antigravity.exe")),
            launch_path: None,
            is_pinned: false,
            is_running: true,
            is_active: false,
            is_flashing: false,
            unread_count: 0,
            first_seen_seq: 2,
            hwnds: vec![202],
            windows: Vec::new(),
        },
        // Running Microsoft Edge browser.
        DockAppEntry {
            app_id: "msedge".to_string(),
            title: "Microsoft Edge".to_string(),
            exe_path: Some(PathBuf::from(r"C:\Edge\msedge.exe")),
            launch_path: None,
            is_pinned: true,
            is_running: true,
            is_active: false,
            is_flashing: false,
            unread_count: 0,
            first_seen_seq: 3,
            hwnds: vec![101],
            windows: Vec::new(),
        },
    ];
    // App minimized to System Tray (NOT in `dock_entries` visible windows).
    let tray = vec![TrayIconEntry {
        id: "tray-grok".to_string(),
        hwnd: 909,
        uid: 1,
        callback_message: 0x8000,
        version: 4,
        exe_name: "GrokBot.exe".to_string(),
        tooltip: "Grok Bot".to_string(),
        icon: None,
        guid: None,
        is_visible: true,
        is_promoted: true,
        frame_hash: 1,
        frame_revision: 1,
        is_blank_frame: false,
        is_blinking: false,
        source_toolbar_hwnd: 0,
        toolbar_command_id: 0,
    }];

    let mk = |app_id: &str,
              parent_id: Option<&str>,
              app_name: &str,
              attribution: &str,
              launch_arg: &str| crate::os_services::SystemNotificationItem {
        id: 1,
        group_key: app_name.to_ascii_lowercase(),
        app_id: app_id.to_string(),
        parent_id: parent_id.map(str::to_string),
        app_name: app_name.to_string(),
        attribution: attribution.to_string(),
        title: "t".to_string(),
        body: "b".to_string(),
        launch_arg: launch_arg.to_string(),
        activation_type: String::new(),
        logo_override_path: None,
        icon_key: String::new(),
        icon_rgba: None,
        creation_filetime: 100,
        timestamp_unix_secs: 100,
    };

    // 1. Pinned-but-closed app -> MUST NOT cold-spawn!
    let closed_qoder = mk("electron.app.Qoder", None, "Qoder CN", "", "--open-chat=1");
    assert_eq!(
        plan_notification_activation(&closed_qoder, &dock, &tray),
        NotificationActivatePlan::DismissOnlyNotRunning
    );

    // 2. Completely absent closed app (even with https/launch args) -> MUST NOT cold-spawn!
    let closed_other = mk(
        "OtherClosedApp",
        None,
        "省心掌柜",
        "",
        "https://example.com/order/1",
    );
    assert_eq!(
        plan_notification_activation(&closed_other, &dock, &tray),
        NotificationActivatePlan::DismissOnlyNotRunning
    );

    // 3. Running desktop app -> directly focus existing window (no AUMID/exe relaunch).
    let running_ag = mk("electron.app.Antigravity", None, "Antigravity", "", "payload");
    assert_eq!(
        plan_notification_activation(&running_ag, &dock, &tray),
        NotificationActivatePlan::FocusRunningWindow {
            hwnd: 202,
            deep_link_packaged: false,
        }
    );

    // 4. Running packaged Edge web notification with payload -> deep-link into running Edge.
    let running_edge = mk(
        "MSEdge._crx_127001",
        Some("Microsoft.MicrosoftEdge.Stable_8wekyb3d8bbwe!App"),
        "127.0.0.1",
        "通过 Microsoft Edge",
        "edge-toast-payload",
    );
    assert_eq!(
        plan_notification_activation(&running_edge, &dock, &tray),
        NotificationActivatePlan::FocusRunningWindow {
            hwnd: 101,
            deep_link_packaged: true,
        }
    );

    // 5. Minimized-to-tray running app -> wake existing tray instance (no second process!).
    let tray_grok = mk("electron.app.Grok Bot", None, "Grok Bot", "", "");
    assert_eq!(
        plan_notification_activation(&tray_grok, &dock, &tray),
        NotificationActivatePlan::WakeRunningTray(tray[0].clone())
    );

    // 6. Pure Windows Settings system URI -> allowed to open Settings.
    let win_settings = mk(
        "Windows.SystemToast.Update",
        None,
        "Windows 更新",
        "",
        "ms-settings:windowsupdate",
    );
    assert_eq!(
        plan_notification_activation(&win_settings, &dock, &tray),
        NotificationActivatePlan::OpenSystemSettingsUri(
            "ms-settings:windowsupdate".to_string()
        )
    );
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

#[test]
fn spotlight_icon_lru_evicts_oldest_beyond_capacity_and_clears() {
    let mut lru = SpotlightIconLru::new(SPOTLIGHT_ICON_LRU_CAPACITY);
    assert_eq!(SPOTLIGHT_ICON_LRU_CAPACITY, 32);
    for i in 0..SPOTLIGHT_ICON_LRU_CAPACITY {
        lru.insert(format!("app-{i}"), Pixels::new(), true);
    }
    assert_eq!(lru.entries.len(), 32);

    // Touch `app-0` so `app-1` becomes the least recently used entry.
    assert!(lru.get("app-0").is_some());
    lru.insert("app-32".into(), Pixels::new(), true);
    assert_eq!(lru.entries.len(), 32);
    assert!(lru.get("app-0").is_some(), "recently touched key must stay");
    assert!(lru.get("app-1").is_none(), "oldest unaccessed key must evict");
    assert!(lru.get("app-32").is_some());

    lru.clear();
    assert!(lru.entries.is_empty());
}

#[test]
fn motion_config_load_persist_and_seq_tracker_behave_cleanly() {
    let tmp = std::env::temp_dir().join("rune_mac_shell_motion_cfg_test.json");
    let _ = fs::remove_file(&tmp);

    let (def, _) = load_or_init_motion_config_at(Some(&tmp), true);
    assert_eq!(def, MotionConfig::default());
    assert!(tmp.exists());

    let mut custom = def;
    custom.measured.dock_autohide_delay_ms = 0;
    custom.reduce_motion_override = Some(true);
    let mtime = persist_motion_config_at(Some(&tmp), &custom);
    assert!(mtime.is_some());

    let (reloaded, _) = load_or_init_motion_config_at(Some(&tmp), false);
    assert_eq!(reloaded.measured.dock_autohide_delay_ms, 0);
    assert!(reloaded.resolve_effective_reduce_motion(false));
    let _ = fs::remove_file(&tmp);

    let mut tracker = DockWindowSeqTracker::default();
    let make_snap = |fg_hwnd: isize, min2: bool| DockSnapshot {
        apps: vec![DockAppEntry {
            app_id: "code".into(),
            title: "Code".into(),
            exe_path: None,
            launch_path: None,
            is_pinned: true,
            is_running: true,
            is_active: fg_hwnd != 0,
            hwnds: vec![101, 102],
            windows: vec![
                shell_win32::DockWindowItem {
                    hwnd: 101,
                    title: "W1".into(),
                    is_active: fg_hwnd == 101,
                    is_minimized: false,
                },
                shell_win32::DockWindowItem {
                    hwnd: 102,
                    title: "W2".into(),
                    is_active: fg_hwnd == 102,
                    is_minimized: min2,
                },
            ],
            is_flashing: false,
            unread_count: 0,
            first_seen_seq: 0,
        }],
        foreground: shell_win32::ForegroundInfo {
            hwnd: fg_hwnd,
            process_name: "Code.exe".into(),
            app_name: "Code".into(),
            window_title: "W1".into(),
        },
        revision: 1,
    };
    tracker.observe_snapshot(&make_snap(101, false));
    tracker.observe_snapshot(&make_snap(102, false));
    assert!(tracker.active_seq_for(102) > tracker.active_seq_for(101));
    tracker.observe_snapshot(&make_snap(101, true));
    assert!(tracker.minimized_seq_for(102) > 0);
}

#[test]
fn ui_icon_store_prunes_dead_dock_and_tray_pixels_on_one_for_one_replacement() {
    let store = UiIconStore::default();
    let mk_dock = |id: &str| DockAppEntry {
        app_id: id.into(),
        title: id.into(),
        exe_path: None,
        launch_path: None,
        hwnds: Vec::new(),
        windows: Vec::new(),
        is_pinned: false,
        is_running: true,
        is_active: false,
        is_flashing: false,
        unread_count: 0,
        first_seen_seq: 1,
    };
    let mk_tray = |id: &str| TrayIconEntry {
        id: id.into(),
        hwnd: 0,
        uid: 1,
        callback_message: 0,
        version: 0,
        exe_name: String::new(),
        tooltip: id.into(),
        icon: None,
        guid: None,
        is_visible: true,
        is_promoted: true,
        frame_hash: 0,
        frame_revision: 0,
        is_blank_frame: false,
        is_blinking: false,
        source_toolbar_hwnd: 0,
        toolbar_command_id: 0,
    };

    let _ = store.build_dock_items(&[mk_dock("a"), mk_dock("b"), mk_dock("c")]);
    assert_eq!(store.dock_pixels.lock().unwrap().len(), 3);
    // 1-for-1 swap (`len == 3`) and expansion (`len == 4`) must immediately evict `"c"` and `"d"`.
    let _ = store.build_dock_items(&[mk_dock("a"), mk_dock("b"), mk_dock("d")]);
    {
        let guard = store.dock_pixels.lock().unwrap();
        assert_eq!(guard.len(), 3);
        assert!(!guard.contains_key("c"));
        assert!(guard.contains_key("d"));
    }
    let _ = store.build_dock_items(&[mk_dock("a"), mk_dock("b"), mk_dock("e"), mk_dock("f")]);
    {
        let guard = store.dock_pixels.lock().unwrap();
        assert_eq!(guard.len(), 4);
        assert!(!guard.contains_key("d"));
    }

    let _ = store.build_tray_items(&[mk_tray("t1"), mk_tray("t2"), mk_tray("t3")]);
    assert_eq!(store.tray_pixel_cache_len(), 3);
    let _ = store.build_tray_items(&[mk_tray("t1"), mk_tray("t2"), mk_tray("t4")]);
    assert_eq!(store.tray_pixel_cache_len(), 3);
    assert!(store.tray_pixel_signature((0, 1), "t3").is_none());
    assert!(store.tray_pixel_signature((0, 1), "t4").is_some());
}

#[test]
fn launcher_icon_lru_retains_large_catalog_and_evicts_least_recently_used() {
    const { assert!(APPS_LAUNCHER_ICON_CACHE_CAPACITY >= 256) };
    let mut lru = LauncherIconLru::new(3);
    lru.insert("a".into(), 2, 2, vec![1; 16], None);
    lru.insert("b".into(), 2, 2, vec![2; 16], None);
    lru.insert("c".into(), 2, 2, vec![3; 16], None);
    // Touch "a" so "b" becomes least-recently-used.
    assert!(lru.get("a").is_some());
    lru.insert("d".into(), 2, 2, vec![4; 16], None);
    assert!(lru.get("a").is_some());
    assert!(lru.get("b").is_none());
    assert!(lru.get("c").is_some());
    assert!(lru.get("d").is_some());
}

#[test]
fn launcher_icon_lru_serves_prebuilt_mips_without_rebuilding() {
    let mips = shell_ui::build_straight_rgba_mip_payload(2, 2, vec![200; 16]);
    assert!(mips.is_some(), "2x2 straight RGBA must produce a mip chain");
    let mut lru = LauncherIconLru::new(4);
    lru.insert("app".into(), 2, 2, vec![200; 16], mips.clone());
    let served = lru.get_mips("app").expect("prebuilt mips cached");
    assert!(
        std::sync::Arc::ptr_eq(&served, mips.as_ref().unwrap()),
        "reopening Apps Launcher must reuse the cached mip chain instead of regenerating it"
    );
    assert!(lru.get_mips("missing").is_none());
}

#[test]
fn wallpaper_top_strip_luma_and_hysteresis_adapt_menubar_polarity() {
    // 10x10 top-down BGRA image: bright white top 2 rows, dark bottom 8 rows.
    let mut bgra = vec![0u8; 10 * 10 * 4];
    for row in 0..2 {
        for col in 0..10 {
            let off = (row * 10 + col) * 4;
            bgra[off] = 240;
            bgra[off + 1] = 240;
            bgra[off + 2] = 240;
            bgra[off + 3] = 255;
        }
    }
    let top_luma = compute_wallpaper_top_strip_luma(&bgra, 10, 10).expect("top strip luma");
    let bot_luma =
        compute_wallpaper_bottom_strip_luma(&bgra, 10, 10).expect("bottom strip luma");
    assert!(top_luma > 0.90);
    assert!(bot_luma < 0.05);

    // Hysteresis (`> 0.56` turns light on, `<= 0.48` turns off, deadband preserves prior).
    let mut mb = MenuBarState::default();
    assert!(!mb.light_wallpaper_top);
    assert!(!mb.update_wallpaper_top_contrast_for_luma(0.52));
    assert!(mb.update_wallpaper_top_contrast_for_luma(top_luma));
    assert!(mb.update_wallpaper_top_contrast_for_luma(0.52));
    assert!(!mb.update_wallpaper_top_contrast_for_luma(0.45));
}

fn make_solid_tray_icon(w: u32, h: u32, rgba: [u8; 4]) -> IconRgba {
    let mut pixels = Vec::with_capacity((w as usize) * (h as usize) * 4);
    for _ in 0..(w as usize * h as usize) {
        pixels.extend_from_slice(&rgba);
    }
    IconRgba {
        width: w,
        height: h,
        pixels,
    }
}

fn make_test_headless_runtime(
    tag: &str,
) -> (
    ShellRuntime,
    Arc<std::sync::atomic::AtomicUsize>,
    Arc<std::sync::atomic::AtomicUsize>,
    Arc<std::sync::atomic::AtomicUsize>,
    Vec<PathBuf>,
) {
    use std::sync::atomic::AtomicUsize;

    let pid = std::process::id();
    let base = std::env::temp_dir().join(format!("rune_shell_tray_test_{tag}_{pid}"));
    let pin_path = base.with_extension("pins.json");
    let settings_path = base.with_extension("settings.json");
    let _ = fs::remove_file(&pin_path);
    let _ = fs::remove_file(&settings_path);

    let layout = crate::layout::compute_shell_layout_from_metrics(MonitorMetrics::from_raw(
        0, 0, 2560, 1440, 144,
    ));
    let icon_store = Arc::new(UiIconStore::default());
    let mb_app = rune::App::new(rune::AppSpec::new(
        "Test Primary MenuBar",
        layout.menubar_size_dip,
        MenuBarState::default,
        shell_ui::menubar_view,
    ));
    let dock_app = rune::App::new(rune::AppSpec::new(
        "Test Dock",
        layout.dock_size_dip,
        DockState::default,
        shell_ui::dock_view,
    ));
    let pop_app = rune::App::new(rune::AppSpec::new(
        "Test Popover",
        (320.0, 240.0),
        PopoverState::default,
        shell_ui::popover_view,
    ));
    let sp_app = rune::App::new(rune::AppSpec::new(
        "Test Spotlight",
        (640.0, 64.0),
        SpotlightState::default,
        shell_ui::spotlight_view,
    ));

    let pin_store = PinStore::load_or_seed_at(pin_path.clone(), Vec::new);
    let settings_store = ShellSettingsStore::load_or_default_at(settings_path.clone());
    let runtime = ShellRuntime::new(
        layout,
        true,
        icon_store,
        mb_app.handle(),
        dock_app.handle(),
        pop_app.handle(),
        sp_app.handle(),
        Vec::new(),
        pin_store,
        settings_store,
        UiLocale::EnUs,
        false,
        None,
    );

    let primary_wakes = Arc::new(AtomicUsize::new(0));
    let pw = Arc::clone(&primary_wakes);
    runtime.set_menubar_wake(Arc::new(move || {
        pw.fetch_add(1, Ordering::AcqRel);
    }));

    let sec1_wakes = Arc::new(AtomicUsize::new(0));
    let s1w = Arc::clone(&sec1_wakes);
    let sec1_app = rune::App::new(rune::AppSpec::new(
        "Test Secondary MenuBar 1",
        (1920.0, shell_ui::MENUBAR_HEIGHT_DIP),
        MenuBarState::default,
        shell_ui::menubar_view,
    ));
    runtime.register_secondary_menubar_handle(
        0x2001,
        sec1_app.handle(),
        Arc::new(move || {
            s1w.fetch_add(1, Ordering::AcqRel);
        }),
        0x9001,
    );

    let sec2_wakes = Arc::new(AtomicUsize::new(0));
    let s2w = Arc::clone(&sec2_wakes);
    let sec2_app = rune::App::new(rune::AppSpec::new(
        "Test Secondary MenuBar 2",
        (1920.0, shell_ui::MENUBAR_HEIGHT_DIP),
        MenuBarState::default,
        shell_ui::menubar_view,
    ));
    runtime.register_secondary_menubar_handle(
        0x2002,
        sec2_app.handle(),
        Arc::new(move || {
            s2w.fetch_add(1, Ordering::AcqRel);
        }),
        0x9002,
    );

    (
        runtime,
        primary_wakes,
        sec1_wakes,
        sec2_wakes,
        vec![pin_path, settings_path],
    )
}

#[test]
fn tray_app_scenario1_intentional_blank_forbids_stage_c_and_preserves_slot_width() {
    use shell_win32::{
        RawToolbarSlotSample, TRAY_POLL_INTERVAL_MS, TrayIconFrame, TrayScanner,
        TrayToolbarContainer,
    };

    assert_eq!(TRAY_POLL_INTERVAL_MS, 120);
    let store = UiIconStore::default();
    let mut scanner = TrayScanner::new(32);
    let green = make_solid_tray_icon(32, 32, [7, 193, 96, 255]);
    let blue = make_solid_tray_icon(32, 32, [0, 122, 255, 255]);

    let mk_sample = |hwnd: isize, uid: u32, hicon: isize, tip: &str, exe: &str| {
        RawToolbarSlotSample {
            container: TrayToolbarContainer::SysPagerPromoted,
            owner_hwnd: hwnd,
            uid,
            raw_hicon: hicon,
            tooltip: tip.into(),
            exe_path: exe.into(),
            hwnd_valid: true,
            is_promoted: true,
            ..Default::default()
        }
    };

    let sample_clash = mk_sample(0x4101, 1, 0xA001, "Clash", r"C:\Apps\clash.exe");
    let sample_wechat_on = mk_sample(0x4102, 2, 0xB001, "WeChat", r"C:\Apps\WeChat.exe");
    let sample_wechat_blank = mk_sample(0x4102, 2, 0xB002, "WeChat", r"C:\Apps\WeChat.exe");

    // 1. Visible frame (`green`).
    let r1 = scanner.poll_with_snapshot(
        1_000,
        &[sample_clash.clone(), sample_wechat_on.clone()],
        |s| match s.raw_hicon {
            0xA001 => TrayIconFrame::Visible(blue.clone()),
            0xB001 => TrayIconFrame::Visible(green.clone()),
            _ => TrayIconFrame::InvalidOrMissing,
        },
        |_| panic!("Stage C must NOT run when HICON decoded cleanly"),
    );
    assert_eq!(r1.stage_c_fallback_count, 0);
    let ui1 = store.build_tray_items(&r1.entries);
    assert_eq!(ui1.len(), 2);
    assert_eq!(store.tray_pixel_cache_len(), 2);
    let wechat_px_id = store
        .tray_pixel_signature((0x4102, 2), &ui1[1].id)
        .expect("wechat cached")
        .0;
    assert!(!ui1[1].is_blank_frame);
    assert!(ui1[1].has_icon);

    let mut rt = rune::Runtime::new(
        MenuBarState {
            active_app_name: "Finder".into(),
            clock_text: "10:00".into(),
            ..Default::default()
        },
        shell_ui::menubar_view,
        (1440.0, shell_ui::MENUBAR_HEIGHT_DIP),
        rune::Env::new(true, 1.5),
    );
    rt.poll = Some(shell_ui::menubar_poll);
    rt.update(|s, _| s.set_tray_items_explicit(ui1.clone()));
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    let key_clash = format!("menubar-tray-item-{}", ui1[0].id);
    let key_wechat = format!("menubar-tray-item-{}", ui1[1].id);
    let clash_rect_1 = rt.presented(&key_clash).expect("clash 1").0;
    let wechat_rect_1 = rt.presented(&key_wechat).expect("wechat 1").0;

    // 2. Intentional transparent blink-off frame (`raw_hicon = 0xB002`):
    //    Stage C fallback MUST NOT fire; slot stays in-place with blank transparent frame.
    let r2 = scanner.poll_with_snapshot(
        1_450,
        &[sample_clash.clone(), sample_wechat_blank],
        |s| match s.raw_hicon {
            0xA001 => TrayIconFrame::Visible(blue.clone()),
            0xB002 => TrayIconFrame::IntentionalBlank,
            _ => TrayIconFrame::InvalidOrMissing,
        },
        |_| panic!("Stage C MUST NOT be invoked on IntentionalBlank blink frame"),
    );
    assert_eq!(r2.stage_c_fallback_count, 0);
    assert_eq!(r2.entries.len(), 2);
    assert!(r2.entries[1].is_visible);
    assert!(r2.entries[1].is_blank_frame);
    assert_eq!(r2.entries[1].frame_hash, BLANK_FRAME_HASH);
    assert_eq!(r2.entries[1].frame_revision, r1.entries[1].frame_revision + 1);

    let ui2 = store.build_tray_items(&r2.entries);
    assert_eq!(store.tray_pixel_cache_len(), 2);
    assert_eq!(
        store
            .tray_pixel_signature((0x4102, 2), &ui2[1].id)
            .expect("wechat stays warm")
            .0,
        wechat_px_id,
        "IntentionalBlank must preserve the Pixels slot handle without reallocation"
    );
    assert!(ui2[1].is_blank_frame);
    assert!(ui2[1].is_effectively_blank());
    assert!(!ui2[1].has_icon);
    assert_eq!(ui2[1].frame_hash, BLANK_FRAME_HASH);

    rt.update(|s, _| s.set_tray_items_explicit(ui2.clone()));
    rt.frame(1.0 / 60.0);
    assert_eq!(
        rt.presented(&key_clash).expect("clash 2").0,
        clash_rect_1,
        "adjacent slot must have 0.0 px horizontal jitter during IntentionalBlank"
    );
    assert_eq!(
        rt.presented(&key_wechat).expect("wechat 2").0,
        wechat_rect_1,
        "blank tray slot must preserve exact fixed 22x22 DIP bounds"
    );

    // 3. Recovery back to Visible (`green`) reuses the exact same Pixels handle.
    let r3 = scanner.poll_with_snapshot(
        1_900,
        &[sample_clash, sample_wechat_on],
        |s| match s.raw_hicon {
            0xA001 => TrayIconFrame::Visible(blue.clone()),
            0xB001 => TrayIconFrame::Visible(green.clone()),
            _ => TrayIconFrame::InvalidOrMissing,
        },
        |_| panic!("Stage C must not fire on blink recovery"),
    );
    let ui3 = store.build_tray_items(&r3.entries);
    assert!(!ui3[1].is_blank_frame);
    assert!(ui3[1].has_icon);
    assert_eq!(ui3[1].frame_revision, r2.entries[1].frame_revision + 1);
    assert_eq!(
        store
            .tray_pixel_signature((0x4102, 2), &ui3[1].id)
            .expect("wechat recovered")
            .0,
        wechat_px_id
    );
}

#[test]
fn tray_app_scenario2_nis_hidden_450ms_ghost_hold_and_post_1200ms_eviction() {
    use shell_win32::{
        NIS_HIDDEN_FLAG, RawToolbarSlotSample, TRAY_GHOST_HOLD_MS, TrayIconFrame, TrayScanner,
        TrayToolbarContainer,
    };

    assert_eq!(TRAY_GHOST_HOLD_MS, 1_200);
    let (runtime, pw, s1w, s2w, cleanup_paths) = make_test_headless_runtime("nis_ghost");
    let mut scanner = TrayScanner::new(32);
    let green = make_solid_tray_icon(32, 32, [16, 200, 120, 255]);

    let mk = |dw_state: u32| {
        vec![RawToolbarSlotSample {
            container: TrayToolbarContainer::SysPagerPromoted,
            owner_hwnd: 0x5201,
            uid: 9,
            raw_hicon: 0xC001,
            dw_state,
            tooltip: "Feishu".into(),
            exe_path: r"C:\Apps\Feishu.exe".into(),
            hwnd_valid: true,
            is_promoted: true,
            ..Default::default()
        }]
    };

    // Initial visible frame at t=0.
    let p0 = scanner.poll_with_snapshot(
        0,
        &mk(0),
        |_| TrayIconFrame::Visible(green.clone()),
        |_| None,
    );
    assert!(runtime.dispatch_live_tray_snapshot(p0.entries));
    assert_eq!(runtime.icon_store.tray_pixel_cache_len(), 1);
    let slot_id = runtime.tray_entries.read().unwrap()[0].id.clone();
    let base_px_id = runtime
        .icon_store
        .tray_pixel_signature((0x5201, 9), &slot_id)
        .expect("cached")
        .0;

    // Toggle `NIS_HIDDEN_FLAG` every 450 ms (strictly within 1200 ms Ghost Hold).
    for &(now_ms, hidden) in &[
        (450u64, true),
        (900, false),
        (1_350, true),
        (1_800, false),
    ] {
        let res = scanner.poll_with_snapshot(
            now_ms,
            &mk(if hidden { NIS_HIDDEN_FLAG } else { 0 }),
            |_| TrayIconFrame::Visible(green.clone()),
            |_| panic!("Stage C must NOT fire during Ghost Hold"),
        );
        assert_eq!(res.entries.len(), 1, "slot must stay in-place at t={now_ms}");
        assert_eq!(res.entries[0].is_blank_frame, hidden);
        assert!(runtime.dispatch_live_tray_snapshot(res.entries));
        assert_eq!(runtime.tray_entries.read().unwrap().len(), 1);
        assert_eq!(runtime.icon_store.tray_pixel_cache_len(), 1);
        assert_eq!(
            runtime
                .icon_store
                .tray_pixel_signature((0x5201, 9), &slot_id)
                .expect("same handle during ghost hold")
                .0,
            base_px_id
        );
    }
    assert_eq!(pw.load(Ordering::Acquire), s1w.load(Ordering::Acquire));
    assert_eq!(pw.load(Ordering::Acquire), s2w.load(Ordering::Acquire));

    // Now keep `NIS_HIDDEN_FLAG` continuously for > 1200 ms (`2000 -> 3300 ms`).
    let p_hide = scanner.poll_with_snapshot(
        2_000,
        &mk(NIS_HIDDEN_FLAG),
        |_| TrayIconFrame::Visible(green.clone()),
        |_| None,
    );
    assert_eq!(p_hide.entries.len(), 1);
    assert!(p_hide.entries[0].is_blank_frame);
    assert!(runtime.dispatch_live_tray_snapshot(p_hide.entries));
    assert_eq!(runtime.icon_store.tray_pixel_cache_len(), 1);

    let p_expired = scanner.poll_with_snapshot(
        3_300,
        &mk(NIS_HIDDEN_FLAG),
        |_| TrayIconFrame::Visible(green.clone()),
        |_| None,
    );
    assert!(p_expired.entries.is_empty(), "must remove after > 1200 ms continuous hide");
    assert!(runtime.dispatch_live_tray_snapshot(p_expired.entries));
    assert!(runtime.tray_entries.read().unwrap().is_empty());
    assert_eq!(
        runtime.icon_store.tray_pixel_cache_len(),
        0,
        "evicted slot must drop Pixels handle immediately to prevent VRAM leak"
    );

    for p in cleanup_paths {
        let _ = fs::remove_file(p);
    }
}

#[test]
fn tray_app_scenario3_2000_frame_revisions_reuse_single_slot_zero_leak_across_all_monitors() {
    let store = UiIconStore::default();
    let runtime_id = (0x7001_isize, 7_u32);
    let mk_entry = |rev: u64, rgba: [u8; 4], is_blank: bool| TrayIconEntry {
        id: "wechat-runtime".into(),
        hwnd: runtime_id.0,
        uid: runtime_id.1,
        tooltip: "WeChat".into(),
        icon: (!is_blank).then(|| make_solid_tray_icon(32, 32, rgba)),
        is_visible: true,
        is_promoted: true,
        frame_hash: if is_blank {
            BLANK_FRAME_HASH
        } else {
            0x9E37_79B9_7F4A_7C15_u64.wrapping_mul(rev) | 1
        },
        frame_revision: rev,
        is_blank_frame: is_blank,
        is_blinking: true,
        ..Default::default()
    };

    // 3 independent MenuBar runtimes (primary @ 150% DPI + 2 secondaries @ 100% & 125% DPI).
    let mut monitor_rts: Vec<rune::Runtime<MenuBarState>> = [1.5_f32, 1.0_f32, 1.25_f32]
        .into_iter()
        .map(|scale| {
            let mut rt = rune::Runtime::new(
                MenuBarState {
                    active_app_name: "Finder".into(),
                    clock_text: "10:31".into(),
                    ..Default::default()
                },
                shell_ui::menubar_view,
                (1440.0, shell_ui::MENUBAR_HEIGHT_DIP),
                rune::Env::new(true, scale),
            );
            rt.poll = Some(shell_ui::menubar_poll);
            rt
        })
        .collect();

    let first_items = store.build_tray_items(&[mk_entry(1, [7, 193, 96, 255], false)]);
    assert_eq!(store.tray_pixel_cache_len(), 1);
    let initial_px_id = store
        .tray_pixel_signature(runtime_id, "wechat-runtime")
        .expect("cached")
        .0;
    let initial_px_handle = first_items[0].icon.clone();
    for rt in &mut monitor_rts {
        let items = first_items.clone();
        rt.update(move |s, _| s.set_tray_items_explicit(items));
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.images.pages.len(), 1);
    }
    let baseline_page_bytes: Vec<usize> = monitor_rts
        .iter()
        .map(|rt| rt.images.pages[0].pixel_bytes())
        .collect();

    // 2,000 consecutive frame_revision updates (visible + blank blink cycles).
    let mut expected_uploads: u64 = 1;
    for rev in 2..=2_000_u64 {
        let is_blank = rev % 4 == 0;
        let rgba = [
            ((rev * 29) % 250 + 1) as u8,
            ((rev * 53) % 250 + 1) as u8,
            ((rev * 97) % 250 + 1) as u8,
            255,
        ];
        let items = store.build_tray_items(&[mk_entry(rev, rgba, is_blank)]);
        if !is_blank {
            expected_uploads += 1;
        }

        assert_eq!(
            store.tray_pixel_cache_len(),
            1,
            "cache size must stay strictly constant at rev={rev}"
        );
        assert_eq!(
            store
                .tray_pixel_signature(runtime_id, "wechat-runtime")
                .expect("still cached")
                .0,
            initial_px_id,
            "Pixels handle ID must stay identical (in-place overwrite) at rev={rev}"
        );
        assert_eq!(store.tray_pixel_revision(runtime_id, "wechat-runtime"), Some(rev));

        // Periodically drive all 3 monitors' Rune renderers to prove every monitor's
        // ImageAtlas reuses the exact same slot with 0 page/byte growth.
        if rev <= 10 || rev % 100 == 0 || rev == 2_000 {
            for (m_idx, rt) in monitor_rts.iter_mut().enumerate() {
                let cloned = items.clone();
                rt.update(move |s, _| s.set_tray_items_explicit(cloned));
                rt.frame(1.0 / 60.0);
                assert_eq!(
                    rt.images.pages.len(),
                    1,
                    "monitor #{m_idx} atlas page count must not grow at rev={rev}"
                );
                assert_eq!(
                    rt.images.pages[0].pixel_bytes(),
                    baseline_page_bytes[m_idx],
                    "monitor #{m_idx} atlas bytes must remain constant at rev={rev}"
                );
            }
        }
    }
    assert_eq!(store.tray_pixel_upload_count(), expected_uploads);

    // Permanently removing the slot drops its Pixels handle everywhere (across ALL N monitors)
    // and reclaims atlas slots on every monitor.
    let empty = store.build_tray_items(&[]);
    assert!(empty.is_empty());
    assert_eq!(store.tray_pixel_cache_len(), 0);
    drop(first_items);
    drop(initial_px_handle);

    // Pass 1: broadcast the removal to ALL 3 monitors first so every monitor drops its
    // `TrayIconViewItem` clone of `Pixels` (`Arc<FrameInner>` strong_count -> 0).
    for rt in &mut monitor_rts {
        rt.update(|s, _| s.set_tray_items_explicit(Vec::new()));
        rt.frame(1.0 / 60.0);
    }
    // Pass 2: next frame / `end_frame` reclaims the freed atlas slots on all 3 monitors.
    for (m_idx, rt) in monitor_rts.iter_mut().enumerate() {
        rt.frame(1.0 / 60.0);
        rt.images.end_frame();
        assert!(
            rt.images.pages.is_empty(),
            "monitor #{m_idx} atlas must reclaim removed tray slot pages completely"
        );
    }
}

#[test]
fn tray_app_scenario4_collapsed_auto_peek_multimon_wakeup_click_clear_and_0fps_idle() {
    use shell_win32::{
        RawToolbarSlotSample, TRAY_BLINK_IDLE_CLEAR_MS, TrayIconFrame, TrayScanner,
        TrayToolbarContainer,
    };

    assert_eq!(TRAY_BLINK_IDLE_CLEAR_MS, 2_200);
    let (runtime, pw, s1w, s2w, cleanup_paths) =
        make_test_headless_runtime("auto_peek_multimon");
    let click_log: Arc<Mutex<Vec<(TrayRuntimeKey, String)>>> =
        Arc::new(Mutex::new(Vec::new()));
    let click_log_cb = Arc::clone(&click_log);
    runtime.set_tray_click_notify(Arc::new(move |key, id| {
        click_log_cb.lock().unwrap().push((key, id.to_string()));
    }));

    let mut scanner = TrayScanner::new(32);
    let pinned_icon = make_solid_tray_icon(32, 32, [0, 122, 255, 255]);
    let wx_icon = make_solid_tray_icon(32, 32, [7, 193, 96, 255]);

    let pinned_sample = RawToolbarSlotSample {
        container: TrayToolbarContainer::SysPagerPromoted,
        owner_hwnd: 0x6001,
        uid: 1,
        raw_hicon: 0xD001,
        tooltip: "Clash".into(),
        exe_path: r"C:\Apps\clash.exe".into(),
        hwnd_valid: true,
        is_promoted: true,
        ..Default::default()
    };
    let mk_wx_collapsible = |hicon: isize| RawToolbarSlotSample {
        container: TrayToolbarContainer::OverflowWindow,
        owner_hwnd: 0x6002,
        uid: 2,
        raw_hicon: hicon,
        tooltip: "WeChat".into(),
        exe_path: r"C:\Apps\WeChat.exe".into(),
        hwnd_valid: true,
        is_promoted: false,
        ..Default::default()
    };

    let decode = |s: &RawToolbarSlotSample| match s.raw_hicon {
        0xD001 => TrayIconFrame::Visible(pinned_icon.clone()),
        0xE001 => TrayIconFrame::Visible(wx_icon.clone()),
        0xE002 => TrayIconFrame::IntentionalBlank,
        _ => TrayIconFrame::InvalidOrMissing,
    };

    let mut mb_rt = rune::Runtime::new(
        MenuBarState {
            active_app_name: "Finder".into(),
            clock_text: "10:31".into(),
            tray_expanded: false,
            tray_zones_explicit: true,
            reduce_motion: true,
            ..Default::default()
        },
        shell_ui::menubar_view,
        (1440.0, shell_ui::MENUBAR_HEIGHT_DIP),
        rune::Env::new(true, 1.0),
    );
    mb_rt.poll = Some(shell_ui::menubar_poll);

    // 1. Initial steady poll at t=0 -> wakes all 3 monitors exactly once.
    let r0 = scanner.poll_with_snapshot(
        0,
        &[mk_wx_collapsible(0xE001), pinned_sample.clone()],
        decode,
        |_| None,
    );
    assert!(runtime.dispatch_live_tray_snapshot(r0.entries));
    assert_eq!((pw.load(Ordering::Acquire), s1w.load(Ordering::Acquire), s2w.load(Ordering::Acquire)), (1, 1, 1));

    // 2. Unchanged polls at t=120, 240 -> 0 wakeups across ALL 3 monitors (`0 fps` idle!).
    for now_ms in [120u64, 240] {
        let r_idle = scanner.poll_with_snapshot(
            now_ms,
            &[mk_wx_collapsible(0xE001), pinned_sample.clone()],
            decode,
            |_| None,
        );
        assert_eq!(r_idle.gdi_decode_count, 0, "idle 120ms tick must do 0 GDI decodes");
        assert!(!runtime.dispatch_live_tray_snapshot(r_idle.entries));
        assert_eq!(
            (pw.load(Ordering::Acquire), s1w.load(Ordering::Acquire), s2w.load(Ordering::Acquire)),
            (1, 1, 1),
            "unchanged snapshot at t={now_ms} must emit 0 MenuBar wakeups"
        );
    }

    // 3. 3 switches within 1.0 s (`400ms blank -> 700ms visible -> 1000ms blank`) ->
    //    `is_blinking == true`, wakes all 3 monitors, and auto-peeks in collapsed strip
    //    WITHOUT mutating persistent `is_promoted == false`.
    let mut last_ui_items = Vec::new();
    for &(now_ms, hicon) in &[(400u64, 0xE002_isize), (700, 0xE001), (1_000, 0xE002)] {
        let r = scanner.poll_with_snapshot(
            now_ms,
            &[mk_wx_collapsible(hicon), pinned_sample.clone()],
            decode,
            |_| None,
        );
        assert!(runtime.dispatch_live_tray_snapshot(r.entries));
        let entries = runtime.tray_entries.read().unwrap().clone();
        last_ui_items = runtime.icon_store.build_tray_items(&entries);
    }
    let wakes_after_blink = pw.load(Ordering::Acquire);
    assert_eq!(wakes_after_blink, 4);
    assert_eq!(s1w.load(Ordering::Acquire), wakes_after_blink);
    assert_eq!(s2w.load(Ordering::Acquire), wakes_after_blink);

    let wx_entry = runtime
        .tray_entries
        .read()
        .unwrap()
        .iter()
        .find(|e| e.hwnd == 0x6002)
        .cloned()
        .expect("wechat entry");
    assert!(wx_entry.is_blinking, "3 switches in 1.0 s must activate is_blinking");
    assert!(!wx_entry.is_promoted, "auto-peek must NOT mutate persistent Collapsible zone");

    mb_rt.update(|s, _| s.set_tray_items_explicit(last_ui_items.clone()));
    mb_rt.frame(0.0);
    mb_rt.frame(1.0 / 60.0);
    assert!(mb_rt.state.tray_has_auto_peek(), "collapsed MenuBar must auto-peek blinking icon");
    let wx_key = format!("menubar-tray-item-{}", wx_entry.id);
    assert!(
        mb_rt.presented(&wx_key).is_some(),
        "auto-peeking Collapsible icon must be rendered in collapsed strip"
    );

    // 4. 2.5 s idle (`t = 1000 -> 3500`, > 2200 ms) -> `is_blinking` clears, wakes all 3
    //    monitors once to retract, then subsequent ticks wake 0 monitors (`0 fps` idle).
    let r_clear = scanner.poll_with_snapshot(
        3_500,
        &[mk_wx_collapsible(0xE002), pinned_sample.clone()],
        decode,
        |_| None,
    );
    assert!(runtime.dispatch_live_tray_snapshot(r_clear.entries));
    let wakes_after_clear = pw.load(Ordering::Acquire);
    assert_eq!(wakes_after_clear, wakes_after_blink + 1);
    assert_eq!(s1w.load(Ordering::Acquire), wakes_after_clear);
    assert_eq!(s2w.load(Ordering::Acquire), wakes_after_clear);

    let retracted_items = runtime
        .icon_store
        .build_tray_items(&runtime.tray_entries.read().unwrap());
    assert!(!retracted_items.iter().find(|i| i.id == wx_entry.id).unwrap().is_blinking);
    mb_rt.update(|s, _| s.set_tray_items_explicit(retracted_items));
    mb_rt.frame(1.0 / 60.0);
    assert!(!mb_rt.state.tray_has_auto_peek(), "auto-peek must retract after 2.5 s idle");
    assert!(mb_rt.presented(&wx_key).is_none());

    // Subsequent unchanged polls after retraction emit ZERO wakeups across all 3 monitors.
    for now_ms in [3_620u64, 3_740] {
        let r_quiet = scanner.poll_with_snapshot(
            now_ms,
            &[mk_wx_collapsible(0xE002), pinned_sample.clone()],
            decode,
            |_| None,
        );
        assert!(!runtime.dispatch_live_tray_snapshot(r_quiet.entries));
        assert_eq!(pw.load(Ordering::Acquire), wakes_after_clear);
        assert_eq!(s1w.load(Ordering::Acquire), wakes_after_clear);
        assert_eq!(s2w.load(Ordering::Acquire), wakes_after_clear);
    }

    // 5. Re-trigger blinking and verify lock-free click-to-clear immediately notifies
    //    `TrayTracker` hook, clears `tray_entries.is_blinking`, and wakes all 3 monitors.
    for &(now_ms, hicon) in &[(4_000u64, 0xE001_isize), (4_300, 0xE002), (4_600, 0xE001)] {
        let r = scanner.poll_with_snapshot(
            now_ms,
            &[mk_wx_collapsible(hicon), pinned_sample.clone()],
            decode,
            |_| None,
        );
        let _ = runtime.dispatch_live_tray_snapshot(r.entries);
    }
    assert!(
        runtime
            .tray_entries
            .read()
            .unwrap()
            .iter()
            .find(|e| e.hwnd == 0x6002)
            .unwrap()
            .is_blinking
    );
    let wakes_before_click = pw.load(Ordering::Acquire);
    assert!(runtime.notify_tray_slot_clicked((0x6002, 2), &wx_entry.id));
    assert_eq!(
        *click_log.lock().unwrap(),
        vec![((0x6002, 2), wx_entry.id.clone())]
    );
    assert!(
        !runtime
            .tray_entries
            .read()
            .unwrap()
            .iter()
            .find(|e| e.hwnd == 0x6002)
            .unwrap()
            .is_blinking
    );
    assert_eq!(pw.load(Ordering::Acquire), wakes_before_click + 1);
    assert_eq!(s1w.load(Ordering::Acquire), wakes_before_click + 1);
    assert_eq!(s2w.load(Ordering::Acquire), wakes_before_click + 1);

    for p in cleanup_paths {
        let _ = fs::remove_file(p);
    }
}

#[test]
fn format_menubar_network_tooltip_covers_dual_stack_zh_and_en_states() {
    let mut net = crate::os_services::NetworkStatusSnapshot {
        has_wifi_adapter: true,
        wifi_radio_on: true,
        wifi_connected: true,
        ssid: Some("Studio-5G".into()),
        ..Default::default()
    };
    let mut eth = crate::os_services::EthernetStatusSnapshot {
        any_connected: true,
        primary_speed_bps: Some(2_500_000_000),
        ..Default::default()
    };

    assert_eq!(
        format_menubar_network_tooltip(UiLocale::ZhCn, &net, &eth),
        "无线：Studio-5G · 有线 2.5 Gbps"
    );
    assert_eq!(
        format_menubar_network_tooltip(UiLocale::EnUs, &net, &eth),
        "Wi-Fi: Studio-5G · Wired 2.5 Gbps"
    );

    // Wired only
    net.wifi_connected = false;
    assert_eq!(
        format_menubar_network_tooltip(UiLocale::ZhCn, &net, &eth),
        "有线网络：已连接 · 2.5 Gbps"
    );
    assert_eq!(
        format_menubar_network_tooltip(UiLocale::EnUs, &net, &eth),
        "Wired: Connected · 2.5 Gbps"
    );

    // Wi-Fi only (no internet)
    eth.any_connected = false;
    net.wifi_connected = true;
    net.link_state = crate::os_services::NetworkLinkState::NoInternet(80);
    assert_eq!(
        format_menubar_network_tooltip(UiLocale::ZhCn, &net, &eth),
        "无线网络：Studio-5G（无互联网）"
    );
    assert_eq!(
        format_menubar_network_tooltip(UiLocale::EnUs, &net, &eth),
        "Wi-Fi: Studio-5G (No Internet)"
    );

    // Disconnected with Wi-Fi radio off
    net.wifi_connected = false;
    net.wifi_radio_on = false;
    assert_eq!(
        format_menubar_network_tooltip(UiLocale::ZhCn, &net, &eth),
        "网络：未连接（无线已关闭）"
    );
    assert_eq!(
        format_menubar_network_tooltip(UiLocale::EnUs, &net, &eth),
        "Network: Not Connected (Wi-Fi Off)"
    );
}

#[test]
fn wpn_events_drive_notification_center_history_and_dock_unread_badges_without_polling() {
    use crate::os_services::wpn::{WpnEvent, WpnNotification};

    let (runtime, _pw, _s1w, _s2w, cleanup_paths) =
        make_test_headless_runtime("wpn_events_dock_badges");

    // Seed a running Dock entry matching the incoming WPN notification's AUMID/app name.
    {
        let mut dock = runtime.dock_entries.write().unwrap();
        *dock = vec![DockAppEntry {
            app_id: "electron.app.antigravity".to_string(),
            title: "Antigravity".to_string(),
            exe_path: Some(PathBuf::from(
                r"C:\Users\dev\AppData\Local\Programs\Antigravity\Antigravity.exe",
            )),
            launch_path: None,
            is_pinned: true,
            is_running: true,
            is_active: false,
            is_flashing: false,
            unread_count: 0,
            first_seen_seq: 1,
            hwnds: vec![909],
            windows: Vec::new(),
        }];
    }

    let now_ft = shell_win32::current_windows_filetime();
    let now_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(1_800_000_000);
    let mk_notif = |id: u32, tag: &str, body: &str| WpnNotification {
        id,
        aumid: "electron.app.Antigravity".to_string(),
        app_name: "Antigravity".to_string(),
        title: "Build".to_string(),
        body: body.to_string(),
        tag: tag.to_string(),
        group: "ci".to_string(),
        arrival_time: now_ft.saturating_add(10_000_000 + i64::from(id)),
        arrival_unix_secs: now_unix.saturating_add(i64::from(id % 1000)),
        activation_type: "foreground".to_string(),
        ..WpnNotification::default()
    };

    // 1. Added -> Notification Center history + Dock badge == 1
    let n1 = mk_notif(900_001, "t1", "Step 1 done");
    let item1 = crate::os_services::wpn_notification_to_system_item(&n1, None);
    let snap1 = runtime.apply_wpn_event(&WpnEvent::Added(n1), Some(item1), true);
    assert!(snap1.items.iter().any(|i| i.id == 900_001));
    assert_eq!(
        runtime.dock_entries.read().unwrap()[0].unread_count,
        1,
        "Added WPN event must immediately raise Dock unread badge to 1"
    );

    // 2. Updated with same (aumid, tag) -> replaces in place, unread badge stays 1
    let n1_upd = mk_notif(900_002, "t1", "Step 2 done");
    let item1_upd = crate::os_services::wpn_notification_to_system_item(&n1_upd, None);
    let snap2 = runtime.apply_wpn_event(&WpnEvent::Updated(n1_upd), Some(item1_upd), true);
    assert!(snap2.items.iter().any(|i| i.id == 900_002 && i.body == "Step 2 done"));
    assert!(!snap2.items.iter().any(|i| i.id == 900_001));
    assert_eq!(
        runtime.dock_entries.read().unwrap()[0].unread_count,
        1,
        "Same (aumid, tag) update must keep Dock unread badge at 1"
    );

    // 3. Second distinct notification -> Dock badge == 2
    let n2 = mk_notif(900_003, "t2", "Deploy ready");
    let item2 = crate::os_services::wpn_notification_to_system_item(&n2, None);
    let _snap3 = runtime.apply_wpn_event(&WpnEvent::Added(n2), Some(item2), true);
    assert_eq!(
        runtime.dock_entries.read().unwrap()[0].unread_count,
        2,
        "Second distinct notification must increment Dock unread badge to 2"
    );

    // 4. Bulk Deleted(None) while `removed_from_native = true` -> preserves shell-owned history
    let _snap_bulk = runtime.apply_wpn_event(&WpnEvent::Deleted(None), None, true);
    assert_eq!(
        runtime.dock_entries.read().unwrap()[0].unread_count,
        2,
        "Bulk Deleted(None) under native removal must preserve shell-owned history"
    );

    // 5. Explicit Deleted(Some(900_003)) -> drops to 1
    let _snap_del = runtime.apply_wpn_event(&WpnEvent::Deleted(Some(900_003)), None, true);
    assert_eq!(
        runtime.dock_entries.read().unwrap()[0].unread_count,
        1,
        "Explicit Deleted(Some(id)) must decrement Dock unread badge to 1"
    );

    // Clean up our synthetic IDs from the shared process history & temp paths.
    let _ = runtime.apply_wpn_event(&WpnEvent::Deleted(Some(900_002)), None, true);
    for p in cleanup_paths {
        let _ = fs::remove_file(p);
    }
}

#[test]
fn tray_tooltip_only_updates_suppress_menubar_wakeup_for_pixel_icons_but_wake_monograms() {
    let (runtime, pw, s1w, s2w, cleanup_paths) =
        make_test_headless_runtime("tray_tooltip_no_repaint");

    let pixel_icon = make_solid_tray_icon(16, 16, [0, 122, 255, 255]);
    let mk_pixel_entry = |tip: &str| TrayIconEntry {
        id: "hwnd:0x7701:uid:1".to_string(),
        hwnd: 0x7701,
        uid: 1,
        exe_name: r"C:\Apps\Argus.exe".to_string(),
        tooltip: tip.to_string(),
        icon: Some(pixel_icon.clone()),
        is_visible: true,
        is_promoted: true,
        frame_hash: 0x1234_5678_9abc_def0,
        frame_revision: 1,
        ..Default::default()
    };

    // Initial commit wakes all 3 monitors once.
    assert!(runtime.dispatch_live_tray_snapshot(vec![mk_pixel_entry("CPU 10%")]));
    assert_eq!(
        (pw.load(Ordering::Acquire), s1w.load(Ordering::Acquire), s2w.load(Ordering::Acquire)),
        (1, 1, 1)
    );

    // Tooltip-only update on a pixel-bearing icon updates `tray_entries` with 0 MenuBar wakeups.
    assert!(!runtime.dispatch_live_tray_snapshot(vec![mk_pixel_entry("CPU 11%")]));
    assert_eq!(
        (pw.load(Ordering::Acquire), s1w.load(Ordering::Acquire), s2w.load(Ordering::Acquire)),
        (1, 1, 1)
    );
    assert_eq!(runtime.tray_entries.read().unwrap()[0].tooltip, "CPU 11%");

    // Monogram fallback icon (`icon: None`) still wakes MenuBars when tooltip changes.
    let mk_mono_entry = |tip: &str| TrayIconEntry {
        id: "hwnd:0x7702:uid:2".to_string(),
        hwnd: 0x7702,
        uid: 2,
        exe_name: String::new(),
        tooltip: tip.to_string(),
        icon: None,
        is_visible: true,
        is_promoted: true,
        frame_hash: 0,
        frame_revision: 1,
        ..Default::default()
    };
    assert!(runtime.dispatch_live_tray_snapshot(vec![mk_pixel_entry("CPU 11%"), mk_mono_entry("Alpha")]));
    assert_eq!(
        (pw.load(Ordering::Acquire), s1w.load(Ordering::Acquire), s2w.load(Ordering::Acquire)),
        (2, 2, 2)
    );
    assert!(runtime.dispatch_live_tray_snapshot(vec![mk_pixel_entry("CPU 12%"), mk_mono_entry("Beta")]));
    assert_eq!(
        (pw.load(Ordering::Acquire), s1w.load(Ordering::Acquire), s2w.load(Ordering::Acquire)),
        (3, 3, 3)
    );

    for p in cleanup_paths {
        let _ = fs::remove_file(p);
    }
}

#[test]
fn decide_app_launch_plan_covers_all_six_shortcut_and_uwp_branches() {
    // 1. Classic `.lnk` without AUMID (present on disk) -> ShellPathThenAumid(None).
    let lnk = Path::new(r"C:\StartMenu\NotepadPlus.lnk");
    assert_eq!(
        decide_app_launch_plan(Some(lnk), None, true),
        AppLaunchPlan::ShellPathThenAumid {
            path: lnk.to_path_buf(),
            fallback_aumid: None,
        }
    );

    // 2. Classic `.lnk` with Win32 PKEY_AppUserModel_ID (VS Code/Chrome, present on disk)
    //    must launch via `.lnk` first and keep AUMID as fallback.
    let vscode = Path::new(r"C:\Users\me\Desktop\Visual Studio Code.lnk");
    assert_eq!(
        decide_app_launch_plan(Some(vscode), Some("Microsoft.VisualStudioCode"), true),
        AppLaunchPlan::ShellPathThenAumid {
            path: vscode.to_path_buf(),
            fallback_aumid: Some("Microsoft.VisualStudioCode".to_string()),
        }
    );

    // 3. Desktop `.lnk` merged with packaged UWP AUMID (present on disk)
    //    must still honor the `.lnk` first with AUMID fallback.
    let term_lnk = Path::new(r"C:\Users\me\Desktop\Terminal.lnk");
    assert_eq!(
        decide_app_launch_plan(
            Some(term_lnk),
            Some("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"),
            true
        ),
        AppLaunchPlan::ShellPathThenAumid {
            path: term_lnk.to_path_buf(),
            fallback_aumid: Some("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App".to_string()),
        }
    );

    // 4. Pure UWP virtual `shell:AppsFolder\<AUMID>` path -> AumidThenShellFolder(fallback_path: None).
    let virtual_uwp = Path::new(r"shell:AppsFolder\Microsoft.WindowsStore_8wekyb3d8bbwe!App");
    assert_eq!(
        decide_app_launch_plan(Some(virtual_uwp), None, false),
        AppLaunchPlan::AumidThenShellFolder {
            aumid: "Microsoft.WindowsStore_8wekyb3d8bbwe!App".to_string(),
            fallback_path: None,
        }
    );

    // 5. Missing/stale `.lnk` in recent history + valid AUMID -> AumidThenShellFolder(Some(path)).
    let stale_lnk = Path::new(r"C:\Users\me\Desktop\OldTerminal.lnk");
    assert_eq!(
        decide_app_launch_plan(
            Some(stale_lnk),
            Some("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"),
            false
        ),
        AppLaunchPlan::AumidThenShellFolder {
            aumid: "Microsoft.WindowsTerminal_8wekyb3d8bbwe!App".to_string(),
            fallback_path: Some(stale_lnk.to_path_buf()),
        }
    );

    // 6. Both empty -> Unlaunchable.
    assert_eq!(
        decide_app_launch_plan(None, Some("   "), false),
        AppLaunchPlan::Unlaunchable
    );
    assert_eq!(
        decide_app_launch_plan(Some(Path::new("   ")), None, false),
        AppLaunchPlan::Unlaunchable
    );
}

#[test]
fn ui_icon_store_async_retries_failed_slot_after_entry_enrichment() {
    use shell_win32::{AsyncDockIconLoader, DiskIconCache};
    use std::time::{Duration, Instant};

    let notepad = PathBuf::from(r"C:\Windows\System32\notepad.exe");
    if !notepad.exists() {
        return;
    }

    let dir = std::env::temp_dir().join(format!("rune_icon_store_retry_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let loader = Arc::new(AsyncDockIconLoader::start_with_cache(DiskIconCache::new(
        dir.clone(),
    )));
    let store = UiIconStore::with_async_loader(loader);

    let cold_bad = DockAppEntry {
        app_id: "test.cold.retry".into(),
        title: "MissingOnFrame0".into(),
        exe_path: None,
        launch_path: None,
        hwnds: vec![],
        windows: vec![],
        is_pinned: true,
        is_running: false,
        is_active: false,
        is_flashing: false,
        unread_count: 0,
        first_seen_seq: 1,
    };

    let items0 = store.build_dock_items_with_options(std::slice::from_ref(&cold_bad), false, None);
    assert_eq!(items0.len(), 1);
    assert!(items0[0].has_icon, "Frame 0 displays procedural placeholder");
    let ph_gen = items0[0].gpu_icon.generation();
    assert!(ph_gen >= 1);

    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        let _ = store.drain_async_dock_icons();
        if store.dock_slot_is_failed("test.cold.retry") {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        store.dock_slot_is_failed("test.cold.retry"),
        "unresolved cold icon must record Failed state rather than staying stuck as Resolved"
    );

    let enriched = DockAppEntry {
        exe_path: Some(notepad),
        is_running: true,
        ..cold_bad
    };
    let items1 = store.build_dock_items_with_options(&[enriched], false, None);
    assert_eq!(items1.len(), 1);

    let mut swapped = false;
    let deadline2 = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline2 {
        if store.drain_async_dock_icons() {
            swapped = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }

    assert!(swapped, "enriched entry must trigger retry and hot-swap real icon");
    assert!(items1[0].gpu_icon.generation() > ph_gen);
    assert!(store.dock_fallback_rgba("test.cold.retry").is_some());
    assert!(store.dock_slot_is_resolved("test.cold.retry"));

    let _ = fs::remove_dir_all(&dir);
}

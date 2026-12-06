use super::*;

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


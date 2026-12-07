use super::*;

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


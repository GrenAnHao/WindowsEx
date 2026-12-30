use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use windows::Win32::UI::WindowsAndMessaging::{
    WS_CAPTION, WS_EX_WINDOWEDGE, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
};

use shell_win32::TrayIconEntry;

use super::*;

    #[derive(Clone)]
    struct MockWindow {
        hwnd: isize,
        pid: u32,
        visible: bool,
        iconic: bool,
        placement: WindowPlacementInfo,
        class_name: String,
        is_root: bool,
        has_owner: bool,
        is_tasklist_deleted: bool,
        ex_style: u32,
        style: u32,
        title_len: usize,
    }

    #[derive(Default)]
    struct MockActivationBackend {
        windows: HashMap<isize, MockWindow>,
        popup_menu_open: bool,
        baseline_popups_snapshot: HashSet<isize>,
        hijack_menu_on_left_click: bool,
        popup_windows_after_left_click: HashSet<isize>,
        left_click_triggered_popup: bool,
        tray_popup_canceled_count: usize,
        ignore_show_window_due_to_uipi: bool,
        tray_left_clicks: usize,
        tray_double_clicks: usize,
        grant_foreground_calls: Vec<(isize, u32)>,
        syscommand_restore_calls: Vec<isize>,
        show_window_async_calls: Vec<(isize, ShowWindowCmd)>,
        set_foreground_calls: Vec<isize>,
        spawn_new_process_calls: usize,
        activate_uwp_calls: Vec<String>,
        slept_ms: Vec<u64>,
        show_window_on_tray_left_hwnd: Option<isize>,
        show_window_on_tray_double_hwnd: Option<isize>,
        shell_hidden_hwnds: HashSet<isize>,
    }

    impl MockActivationBackend {
        fn insert_window(&mut self, win: MockWindow) {
            self.windows.insert(win.hwnd, win);
        }
    }

    impl AppActivationBackend for MockActivationBackend {
        fn is_window(&self, hwnd: isize) -> bool {
            self.windows.contains_key(&hwnd)
        }

        fn is_window_visible(&self, hwnd: isize) -> bool {
            self.windows.get(&hwnd).is_some_and(|w| w.visible)
        }

        fn is_window_iconic(&self, hwnd: isize) -> bool {
            self.windows.get(&hwnd).is_some_and(|w| w.iconic)
        }

        fn is_hidden_by_shell(&self, hwnd: isize) -> bool {
            self.shell_hidden_hwnds.contains(&hwnd)
        }

        fn get_window_placement(&self, hwnd: isize) -> WindowPlacementInfo {
            self.windows
                .get(&hwnd)
                .map(|w| w.placement)
                .unwrap_or_default()
        }

        fn force_grant_foreground(&mut self, hwnd: isize, pid: u32) -> bool {
            self.grant_foreground_calls.push((hwnd, pid));
            true
        }

        fn post_syscommand_restore(&mut self, hwnd: isize) -> bool {
            self.syscommand_restore_calls.push(hwnd);
            if !self.ignore_show_window_due_to_uipi
                && let Some(w) = self.windows.get_mut(&hwnd)
            {
                w.iconic = false;
                w.visible = true;
            }
            true
        }

        fn show_window_async(&mut self, hwnd: isize, cmd: ShowWindowCmd) -> bool {
            self.show_window_async_calls.push((hwnd, cmd));
            if !self.ignore_show_window_due_to_uipi
                && let Some(w) = self.windows.get_mut(&hwnd)
            {
                w.visible = true;
            }
            true
        }

        fn set_foreground_window(&mut self, hwnd: isize) -> bool {
            self.set_foreground_calls.push(hwnd);
            true
        }

        fn find_visible_top_level_window_for_pids(&self, pids: &[u32]) -> Option<isize> {
            self.windows
                .values()
                .find(|w| w.visible && pids.contains(&w.pid))
                .map(|w| w.hwnd)
        }

        fn is_native_popup_menu_open(&self) -> bool {
            self.popup_menu_open
        }

        fn snapshot_process_visible_popups(&self, _pids: &[u32]) -> HashSet<isize> {
            self.baseline_popups_snapshot.clone()
        }

        fn detect_hijacked_tray_menu(
            &self,
            _pids: &[u32],
            _tray: &TrayWakeTarget,
            baseline_popups: &HashSet<isize>,
        ) -> bool {
            self.left_click_triggered_popup
                && self
                    .popup_windows_after_left_click
                    .iter()
                    .any(|hwnd| !baseline_popups.contains(hwnd))
        }

        fn cancel_tray_popup_menu(&mut self, _tray: &TrayWakeTarget) {
            self.tray_popup_canceled_count += 1;
            self.left_click_triggered_popup = false;
            self.popup_windows_after_left_click.clear();
        }

        fn enumerate_hidden_root_windows(&self, pids: &[u32]) -> Vec<HiddenWindowCandidate> {
            self.windows
                .values()
                .filter(|w| !w.visible && pids.contains(&w.pid))
                .map(|w| HiddenWindowCandidate {
                    hwnd: w.hwnd,
                    pid: w.pid,
                    class_name: w.class_name.clone(),
                    is_root: w.is_root,
                    has_owner: w.has_owner,
                    is_tasklist_deleted: w.is_tasklist_deleted,
                    ex_style: w.ex_style,
                    style: w.style,
                    title_len: w.title_len,
                    normal_width: w.placement.normal_width,
                    normal_height: w.placement.normal_height,
                })
                .collect()
        }

        fn send_tray_left_click(&mut self, _tray: &TrayWakeTarget) -> bool {
            self.tray_left_clicks += 1;
            if self.hijack_menu_on_left_click {
                self.left_click_triggered_popup = true;
            }
            if let Some(hwnd) = self.show_window_on_tray_left_hwnd
                && let Some(w) = self.windows.get_mut(&hwnd)
            {
                w.visible = true;
            }
            true
        }

        fn send_tray_double_click(&mut self, _tray: &TrayWakeTarget) -> bool {
            self.tray_double_clicks += 1;
            if let Some(hwnd) = self.show_window_on_tray_double_hwnd
                && let Some(w) = self.windows.get_mut(&hwnd)
            {
                w.visible = true;
            }
            true
        }

        fn sleep(&mut self, dur: Duration) {
            self.slept_ms.push(dur.as_millis() as u64);
        }

        fn spawn_new_process(&mut self, _target: &AppTargetSpec) -> Result<(), String> {
            self.spawn_new_process_calls += 1;
            Ok(())
        }

        fn activate_uwp_aumid(&mut self, aumid: &str) -> Result<(), String> {
            self.activate_uwp_calls.push(aumid.to_string());
            Ok(())
        }
    }

    fn wechat_target() -> AppTargetSpec {
        AppTargetSpec {
            app_id: r"d:\program files\tencent\weixin\weixin.exe".to_string(),
            title: "微信".to_string(),
            exe_path: Some(PathBuf::from(r"D:\Program Files\Tencent\Weixin\Weixin.exe")),
            launch_path: Some(PathBuf::from(r"D:\Program Files\Tencent\Weixin\Weixin.exe")),
            ..Default::default()
        }
    }

    #[test]
    fn test_1_wechat_hidden_to_tray_wakes_cached_main_hwnd_without_spawning() {
        let mut memory = MainWindowMemory::default();
        let target = wechat_target();
        let keys = target_lookup_keys(&target);
        memory.record_visible_main_window(&keys, 0x1234, 4242);

        let cached = memory.lookup(&keys);
        assert_eq!(cached, Some(MainWindowRecord { hwnd: 0x1234, pid: 4242 }));

        let mut backend = MockActivationBackend::default();
        backend.insert_window(MockWindow {
            hwnd: 0x1234,
            pid: 4242,
            visible: false, // Closed to tray via SW_HIDE
            iconic: false,
            placement: WindowPlacementInfo {
                show_cmd_maximized: true,
                restore_to_maximized: true,
                normal_width: 1000,
                normal_height: 700,
            },
            class_name: "WeChatMainWndForPC".to_string(),
            is_root: true,
            has_owner: false,
            is_tasklist_deleted: false,
            ex_style: 0,
            style: WS_SYSMENU.0 | WS_CAPTION.0,
            title_len: 2,
        });

        let mut guard = PendingLaunchGuard::default();
        let mut hijacked = HashSet::new();
        let outcome = execute_activate_or_launch(
            &target,
            false,
            Instant::now(),
            cached,
            &[4242],
            None,
            &mut guard,
            &mut hijacked,
            &mut backend,
        );

        assert_eq!(outcome, ActivationOutcome::WokenViaCachedHwnd { hwnd: 0x1234 });
        assert_eq!(backend.spawn_new_process_calls, 0);
        assert_eq!(backend.grant_foreground_calls, vec![(0x1234, 4242)]);
        assert_eq!(
            backend.show_window_async_calls,
            vec![(0x1234, ShowWindowCmd::ShowMaximized)]
        );
        assert_eq!(backend.set_foreground_calls, vec![0x1234]);
        assert!(backend.slept_ms.contains(&65));
    }

    #[test]
    fn test_2_blinking_tray_icon_takes_priority_over_cached_hwnd_without_spawning() {
        let target = wechat_target();
        let mut backend = MockActivationBackend::default();
        backend.insert_window(MockWindow {
            hwnd: 0x2222,
            pid: 5500,
            visible: false,
            iconic: false,
            placement: WindowPlacementInfo {
                normal_width: 960,
                normal_height: 680,
                ..Default::default()
            },
            class_name: "WeChatMainWndForPC".to_string(),
            is_root: true,
            has_owner: false,
            is_tasklist_deleted: false,
            ex_style: 0,
            style: WS_SYSMENU.0 | WS_CAPTION.0,
            title_len: 2,
        });
        backend.show_window_on_tray_left_hwnd = Some(0x2222);

        let tray = TrayWakeTarget {
            id: "wechat-tray".to_string(),
            runtime_key: (77, 0),
            exe_name: "Weixin.exe".to_string(),
            is_blinking: true,
            raw_entry: TrayIconEntry::default(),
        };

        let mut guard = PendingLaunchGuard::default();
        let mut hijacked = HashSet::new();
        let outcome = execute_activate_or_launch(
            &target,
            false,
            Instant::now(),
            Some(MainWindowRecord {
                hwnd: 0x2222,
                pid: 5500,
            }),
            &[5500],
            Some(&tray),
            &mut guard,
            &mut hijacked,
            &mut backend,
        );

        assert_eq!(outcome, ActivationOutcome::WokenViaBlinkingTray { hwnd: 0x2222 });
        assert_eq!(backend.tray_left_clicks, 1);
        assert!(backend.show_window_async_calls.is_empty());
        assert_eq!(backend.spawn_new_process_calls, 0);
        assert_eq!(backend.slept_ms, vec![90]);
    }

    #[test]
    fn test_3_clash_verge_lightweight_mode_destroyed_hwnd_escalates_to_tray_double_click() {
        let target = AppTargetSpec {
            app_id: r"c:\program files\clash verge\clash-verge.exe".to_string(),
            title: "Clash Verge".to_string(),
            exe_path: Some(PathBuf::from(r"C:\Program Files\Clash Verge\clash-verge.exe")),
            launch_path: Some(PathBuf::from(r"C:\Program Files\Clash Verge\clash-verge.exe")),
            ..Default::default()
        };

        let mut backend = MockActivationBackend::default();
        // Old cached HWND 0x9999 was destroyed (`!IsWindow`), so only a newly created window
        // appears upon tray double-click.
        backend.insert_window(MockWindow {
            hwnd: 0xAAAA,
            pid: 8800,
            visible: false,
            iconic: false,
            placement: WindowPlacementInfo {
                normal_width: 900,
                normal_height: 640,
                ..Default::default()
            },
            class_name: "TauriWindow".to_string(),
            is_root: true,
            has_owner: false,
            is_tasklist_deleted: false,
            ex_style: 0,
            style: WS_SYSMENU.0 | WS_CAPTION.0,
            title_len: 11,
        });
        backend.show_window_on_tray_double_hwnd = Some(0xAAAA);

        let tray = TrayWakeTarget {
            id: "clash-tray".to_string(),
            runtime_key: (88, 0),
            exe_name: "clash-verge.exe".to_string(),
            is_blinking: false,
            raw_entry: TrayIconEntry::default(),
        };

        let mut guard = PendingLaunchGuard::default();
        let mut hijacked = HashSet::new();
        let outcome = execute_activate_or_launch(
            &target,
            false,
            Instant::now(),
            Some(MainWindowRecord {
                hwnd: 0x9999, // Destroyed in lightweight mode
                pid: 8800,
            }),
            &[8800],
            Some(&tray),
            &mut guard,
            &mut hijacked,
            &mut backend,
        );

        assert_eq!(outcome, ActivationOutcome::WokenViaTrayDoubleClick { hwnd: 0xAAAA });
        assert_eq!(backend.tray_left_clicks, 1);
        assert_eq!(backend.tray_double_clicks, 1);
        assert_eq!(backend.spawn_new_process_calls, 0);
        assert_eq!(backend.slept_ms, vec![25; 8]);
    }

    #[test]
    fn test_4_hidden_heuristic_rejects_auxiliary_windows_and_shows_only_real_main_window() {
        let target = AppTargetSpec {
            app_id: r"d:\apps\demo\demo.exe".to_string(),
            title: "Demo".to_string(),
            exe_path: Some(PathBuf::from(r"D:\Apps\Demo\demo.exe")),
            launch_path: Some(PathBuf::from(r"D:\Apps\Demo\demo.exe")),
            ..Default::default()
        };

        let mut backend = MockActivationBackend::default();
        // 1. MSCTFIME UI
        backend.insert_window(MockWindow {
            hwnd: 0x101,
            pid: 9001,
            visible: false,
            iconic: false,
            placement: WindowPlacementInfo {
                normal_width: 400,
                normal_height: 300,
                ..Default::default()
            },
            class_name: "MSCTFIME UI".to_string(),
            is_root: true,
            has_owner: false,
            is_tasklist_deleted: false,
            ex_style: 0,
            style: WS_SYSMENU.0,
            title_len: 5,
        });
        // 2. GDI+ Hook Window Class
        backend.insert_window(MockWindow {
            hwnd: 0x102,
            pid: 9001,
            visible: false,
            iconic: false,
            placement: WindowPlacementInfo {
                normal_width: 400,
                normal_height: 300,
                ..Default::default()
            },
            class_name: "GDI+ Hook Window Class".to_string(),
            is_root: true,
            has_owner: false,
            is_tasklist_deleted: false,
            ex_style: 0,
            style: WS_SYSMENU.0,
            title_len: 5,
        });
        // 3. 0x0 untitled auxiliary hidden window
        backend.insert_window(MockWindow {
            hwnd: 0x103,
            pid: 9001,
            visible: false,
            iconic: false,
            placement: WindowPlacementInfo {
                normal_width: 0,
                normal_height: 0,
                ..Default::default()
            },
            class_name: "HelperHiddenWnd".to_string(),
            is_root: true,
            has_owner: false,
            is_tasklist_deleted: false,
            ex_style: 0,
            style: WS_SYSMENU.0,
            title_len: 0,
        });
        // 4. Genuine 900x640 titled main window
        backend.insert_window(MockWindow {
            hwnd: 0x104,
            pid: 9001,
            visible: false,
            iconic: false,
            placement: WindowPlacementInfo {
                normal_width: 900,
                normal_height: 640,
                ..Default::default()
            },
            class_name: "DemoMainFrame".to_string(),
            is_root: true,
            has_owner: false,
            is_tasklist_deleted: false,
            ex_style: 0,
            style: WS_SYSMENU.0 | WS_CAPTION.0 | WS_THICKFRAME.0,
            title_len: 10,
        });

        let mut guard = PendingLaunchGuard::default();
        let mut hijacked = HashSet::new();
        let outcome = execute_activate_or_launch(
            &target,
            false,
            Instant::now(),
            None,
            &[9001],
            None,
            &mut guard,
            &mut hijacked,
            &mut backend,
        );

        assert_eq!(outcome, ActivationOutcome::WokenViaHiddenHeuristic { hwnd: 0x104 });
        assert_eq!(
            backend.show_window_async_calls,
            vec![(0x104, ShowWindowCmd::ShowNormal)]
        );
        assert_eq!(backend.spawn_new_process_calls, 0);
    }

    #[test]
    fn test_5_explorer_session0_and_terminal_exemptions_behave_safely() {
        // (a) explorer.exe exemption: background desktop explorer.exe must NEVER be matched or tray-clicked.
        let explorer_target = AppTargetSpec {
            app_id: r"c:\windows\explorer.exe".to_string(),
            title: "File Explorer".to_string(),
            exe_path: Some(PathBuf::from(r"C:\Windows\explorer.exe")),
            launch_path: Some(PathBuf::from(r"C:\Windows\explorer.exe")),
            ..Default::default()
        };
        let procs = vec![ProcessRecord {
            pid: 1000,
            ppid: 4,
            session_id: 1,
            exe_name: "explorer.exe".to_string(),
            exe_path: Some(PathBuf::from(r"C:\Windows\explorer.exe")),
        }];
        assert!(
            match_running_app_pids(&explorer_target, &procs, 1, &HashSet::new()).is_empty(),
            "explorer.exe background shell must never match as an open folder window"
        );
        let mut backend_exp = MockActivationBackend::default();
        let mut guard = PendingLaunchGuard::default();
        let mut hijacked = HashSet::new();
        let out_exp = execute_activate_or_launch(
            &explorer_target,
            false,
            Instant::now(),
            None,
            &[],
            None,
            &mut guard,
            &mut hijacked,
            &mut backend_exp,
        );
        assert_eq!(out_exp, ActivationOutcome::ColdLaunchedNewProcess);
        assert_eq!(backend_exp.spawn_new_process_calls, 1);

        // (b) Session 0 isolation: target exe running in Session 0 must NOT match Session 1 desktop.
        let app_target = wechat_target();
        let session0_procs = vec![ProcessRecord {
            pid: 2000,
            ppid: 500,
            session_id: 0,
            exe_name: "Weixin.exe".to_string(),
            exe_path: Some(PathBuf::from(r"D:\Program Files\Tencent\Weixin\Weixin.exe")),
        }];
        let matched = match_running_app_pids(&app_target, &session0_procs, 1, &HashSet::new());
        assert!(matched.is_empty(), "Session 0 service/process must never match Session 1");
        let mut backend_s0 = MockActivationBackend::default();
        let out_s0 = execute_activate_or_launch(
            &app_target,
            false,
            Instant::now(),
            None,
            &matched,
            None,
            &mut guard,
            &mut hijacked,
            &mut backend_s0,
        );
        assert_eq!(out_s0, ActivationOutcome::ColdLaunchedNewProcess);
        assert_eq!(backend_s0.spawn_new_process_calls, 1);

        // (c) Terminal interpreter exemption: background hidden powershell.exe must not be SW_SHOW'n.
        let ps_target = AppTargetSpec {
            app_id: r"c:\windows\system32\windowspowershell\v1.0\powershell.exe".to_string(),
            title: "Windows PowerShell".to_string(),
            exe_path: Some(PathBuf::from(
                r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
            )),
            launch_path: Some(PathBuf::from(
                r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
            )),
            ..Default::default()
        };
        let ps_procs = vec![ProcessRecord {
            pid: 3000,
            ppid: 1200,
            session_id: 1,
            exe_name: "powershell.exe".to_string(),
            exe_path: ps_target.exe_path.clone(),
        }];
        assert!(match_running_app_pids(&ps_target, &ps_procs, 1, &HashSet::new()).is_empty());
        let mut backend_ps = MockActivationBackend::default();
        let out_ps = execute_activate_or_launch(
            &ps_target,
            false,
            Instant::now(),
            None,
            &[],
            None,
            &mut guard,
            &mut hijacked,
            &mut backend_ps,
        );
        assert_eq!(out_ps, ActivationOutcome::ColdLaunchedNewProcess);
        assert_eq!(backend_ps.spawn_new_process_calls, 1);
        assert!(backend_ps.show_window_async_calls.is_empty());
    }

    #[test]
    fn test_6_cold_launch_debounce_blocks_200ms_double_click_and_shift_bypasses() {
        let target = AppTargetSpec {
            app_id: r"c:\program files\steam\steam.exe".to_string(),
            title: "Steam".to_string(),
            exe_path: Some(PathBuf::from(r"C:\Program Files\Steam\steam.exe")),
            launch_path: Some(PathBuf::from(r"C:\Program Files\Steam\steam.exe")),
            ..Default::default()
        };
        let keys = target_lookup_keys(&target);
        let mut guard = PendingLaunchGuard::default();
        let mut hijacked = HashSet::new();
        let mut backend = MockActivationBackend::default();
        let t0 = Instant::now();

        let first = execute_activate_or_launch(
            &target,
            false,
            t0,
            None,
            &[],
            None,
            &mut guard,
            &mut hijacked,
            &mut backend,
        );
        assert_eq!(first, ActivationOutcome::ColdLaunchedNewProcess);
        assert_eq!(backend.spawn_new_process_calls, 1);

        // Habitual double-click 200ms later is debounced -> still only 1 spawn.
        let second = execute_activate_or_launch(
            &target,
            false,
            t0 + Duration::from_millis(200),
            None,
            &[],
            None,
            &mut guard,
            &mut hijacked,
            &mut backend,
        );
        assert_eq!(second, ActivationOutcome::SuppressedByPendingLaunchGuard);
        assert_eq!(backend.spawn_new_process_calls, 1);

        // Shift + Left Click explicitly bypasses both debounce and running-process reuse.
        let forced = execute_activate_or_launch(
            &target,
            true,
            t0 + Duration::from_millis(250),
            None,
            &[7777],
            None,
            &mut guard,
            &mut hijacked,
            &mut backend,
        );
        assert_eq!(forced, ActivationOutcome::LaunchedNewInstanceForced);
        assert_eq!(backend.spawn_new_process_calls, 2);

        // Once the first window renders on screen, `clear_keys` releases the lock immediately.
        guard.clear_keys(&keys);
        let after_clear = execute_activate_or_launch(
            &target,
            false,
            t0 + Duration::from_millis(300),
            None,
            &[],
            None,
            &mut guard,
            &mut hijacked,
            &mut backend,
        );
        assert_eq!(after_clear, ActivationOutcome::ColdLaunchedNewProcess);
        assert_eq!(backend.spawn_new_process_calls, 3);
    }

    #[test]
    fn squirrel_penetration_auxiliary_exclusions_and_root_tray_sorting() {
        let discord = AppTargetSpec {
            app_id: r"c:\users\dev\appdata\local\discord\update.exe".to_string(),
            title: "Discord".to_string(),
            exe_path: Some(PathBuf::from(
                r"C:\Users\dev\AppData\Local\Discord\Update.exe",
            )),
            launch_path: Some(PathBuf::from(
                r"C:\Users\dev\AppData\Roaming\Microsoft\Windows\Start Menu\Discord.lnk",
            )),
            squirrel_process_start: Some("discord.exe".to_string()),
            ..Default::default()
        };

        let procs = vec![
            // Auxiliary helpers in same dir must be excluded:
            ProcessRecord {
                pid: 101,
                ppid: 1,
                session_id: 1,
                exe_name: "crashpad_handler.exe".to_string(),
                exe_path: Some(PathBuf::from(
                    r"C:\Users\dev\AppData\Local\Discord\app-1.0.91\crashpad_handler.exe",
                )),
            },
            ProcessRecord {
                pid: 102,
                ppid: 1,
                session_id: 1,
                exe_name: "Update.exe".to_string(),
                exe_path: Some(PathBuf::from(
                    r"C:\Users\dev\AppData\Local\Discord\Update.exe",
                )),
            },
            // Child renderer/helper process (ppid == 200):
            ProcessRecord {
                pid: 205,
                ppid: 200,
                session_id: 1,
                exe_name: "Discord.exe".to_string(),
                exe_path: Some(PathBuf::from(
                    r"C:\Users\dev\AppData\Local\Discord\app-1.0.91\Discord.exe",
                )),
            },
            // Root browser process holding tray icon:
            ProcessRecord {
                pid: 200,
                ppid: 50, // parent outside matched set -> root!
                session_id: 1,
                exe_name: "Discord.exe".to_string(),
                exe_path: Some(PathBuf::from(
                    r"C:\Users\dev\AppData\Local\Discord\app-1.0.91\Discord.exe",
                )),
            },
        ];

        let mut tray_pids = HashSet::new();
        tray_pids.insert(200);
        let result = match_running_app_pids(&discord, &procs, 1, &tray_pids);
        assert_eq!(result, vec![200, 205]);
    }

    #[test]
    fn patch_1_three_tier_aumid_identity_and_ghost_window_filters() {
        let pinned_stub = AppTargetSpec {
            app_id: r"c:\users\dev\appdata\local\discord\update.exe".to_string(),
            title: "Discord".to_string(),
            exe_path: Some(PathBuf::from(r"C:\Users\dev\AppData\Local\Discord\Update.exe")),
            aumid: Some("Com.Squirrel.Discord.Discord".to_string()),
            ..Default::default()
        };
        let running_window = AppTargetSpec {
            app_id: r"c:\users\dev\appdata\local\discord\app-1.0.91\discord.exe".to_string(),
            title: "Discord".to_string(),
            exe_path: Some(PathBuf::from(
                r"C:\Users\dev\AppData\Local\Discord\app-1.0.91\Discord.exe",
            )),
            aumid: Some("com.squirrel.Discord.Discord".to_string()),
            ..Default::default()
        };
        assert_eq!(
            canonical_app_identity_key(&pinned_stub),
            canonical_app_identity_key(&running_window)
        );
        assert_eq!(
            canonical_app_identity_key(&pinned_stub),
            "com.squirrel.discord.discord"
        );

        let base = HiddenWindowCandidate {
            hwnd: 0x3001,
            pid: 9100,
            class_name: "DemoMainFrame".to_string(),
            is_root: true,
            has_owner: false,
            is_tasklist_deleted: false,
            ex_style: 0,
            style: WS_SYSMENU.0 | WS_CAPTION.0 | WS_THICKFRAME.0,
            title_len: 8,
            normal_width: 960,
            normal_height: 680,
        };
        assert!(is_safe_hidden_main_window_candidate(&base));

        // ITaskList_Deleted ghost window must be rejected immediately.
        let mut deleted = base.clone();
        deleted.is_tasklist_deleted = true;
        assert!(!is_safe_hidden_main_window_candidate(&deleted));

        // Empty immersive shell hosts without WS_EX_WINDOWEDGE must be rejected.
        let mut bare_uwp = base.clone();
        bare_uwp.class_name = "ApplicationFrameWindow".to_string();
        bare_uwp.ex_style = 0;
        assert!(!is_safe_hidden_main_window_candidate(&bare_uwp));

        let mut bare_core = base.clone();
        bare_core.class_name = "Windows.UI.Core.CoreWindow".to_string();
        bare_core.ex_style = 0;
        assert!(!is_safe_hidden_main_window_candidate(&bare_core));

        // Genuine UWP frame with WS_EX_WINDOWEDGE remains eligible.
        let mut real_uwp = base;
        real_uwp.class_name = "ApplicationFrameWindow".to_string();
        real_uwp.ex_style = WS_EX_WINDOWEDGE.0;
        assert!(is_safe_hidden_main_window_candidate(&real_uwp));
    }

    #[test]
    fn patch_2_steam_tray_menu_hijack_cancels_blacklists_and_ipc_relaunches_while_wechat_blocked() {
        // (a) Steam closes window completely (DestroyWindow), left-click pops context menu ->
        // cancel menu (WM_CANCELMODE), blacklist single-click, try double-click -> IPC relaunch.
        let steam = AppTargetSpec {
            app_id: r"c:\program files (x86)\steam\steam.exe".to_string(),
            title: "Steam".to_string(),
            exe_path: Some(PathBuf::from(r"C:\Program Files (x86)\Steam\steam.exe")),
            launch_path: Some(PathBuf::from(r"C:\Program Files (x86)\Steam\steam.exe")),
            ..Default::default()
        };
        let steam_tray = TrayWakeTarget {
            id: "steam-tray".to_string(),
            runtime_key: (101, 0),
            exe_name: "steam.exe".to_string(),
            is_blinking: false,
            raw_entry: TrayIconEntry::default(),
        };

        let mut backend = MockActivationBackend {
            hijack_menu_on_left_click: true,
            ..Default::default()
        };
        backend.popup_windows_after_left_click.insert(0x9001);

        let mut guard = PendingLaunchGuard::default();
        let mut hijacked = HashSet::new();
        let t0 = Instant::now();

        let out1 = execute_activate_or_launch(
            &steam,
            false,
            t0,
            None,
            &[4400],
            Some(&steam_tray),
            &mut guard,
            &mut hijacked,
            &mut backend,
        );
        assert_eq!(out1, ActivationOutcome::FallbackLaunchedIpcSingleInstance);
        assert_eq!(backend.tray_left_clicks, 1);
        assert_eq!(backend.tray_popup_canceled_count, 1);
        assert_eq!(backend.tray_double_clicks, 1);
        assert_eq!(backend.spawn_new_process_calls, 1);
        assert_eq!(backend.slept_ms, vec![25; 16]);
        let steam_keys = target_lookup_keys(&steam);
        assert!(steam_keys.iter().any(|k| hijacked.contains(k)));

        // Subsequent activation skips single-click altogether and goes straight to double-click.
        guard.clear_keys(&steam_keys);
        let out2 = execute_activate_or_launch(
            &steam,
            false,
            t0 + Duration::from_secs(5),
            None,
            &[4400],
            Some(&steam_tray),
            &mut guard,
            &mut hijacked,
            &mut backend,
        );
        assert_eq!(out2, ActivationOutcome::FallbackLaunchedIpcSingleInstance);
        assert_eq!(backend.tray_left_clicks, 1);
        assert_eq!(backend.tray_double_clicks, 2);
        assert_eq!(backend.spawn_new_process_calls, 2);

        // (b) Multi-instance IM client (`Weixin.exe`) with 0 recoverable windows must NEVER spawn
        // a second login process.
        let weixin = wechat_target();
        let weixin_tray = TrayWakeTarget {
            id: "wechat-tray".to_string(),
            runtime_key: (102, 0),
            exe_name: "Weixin.exe".to_string(),
            is_blinking: false,
            raw_entry: TrayIconEntry::default(),
        };
        let mut wx_backend = MockActivationBackend::default();
        let out_wx = execute_activate_or_launch(
            &weixin,
            false,
            t0,
            None,
            &[5501],
            Some(&weixin_tray),
            &mut guard,
            &mut hijacked,
            &mut wx_backend,
        );
        assert_eq!(out_wx, ActivationOutcome::BlockedMultiInstanceImRespawn);
        assert_eq!(wx_backend.spawn_new_process_calls, 0);
    }

    #[test]
    fn patch_3_uipi_step1b_failure_relays_to_step1c_without_spawning() {
        let clash = AppTargetSpec {
            app_id: r"c:\program files\clash verge\clash-verge.exe".to_string(),
            title: "Clash Verge".to_string(),
            exe_path: Some(PathBuf::from(r"C:\Program Files\Clash Verge\clash-verge.exe")),
            launch_path: Some(PathBuf::from(r"C:\Program Files\Clash Verge\clash-verge.exe")),
            ..Default::default()
        };
        let mut backend = MockActivationBackend {
            ignore_show_window_due_to_uipi: true,
            show_window_on_tray_double_hwnd: Some(0x5555),
            ..Default::default()
        };
        backend.insert_window(MockWindow {
            hwnd: 0x5555,
            pid: 7070,
            visible: false,
            iconic: false,
            placement: WindowPlacementInfo {
                normal_width: 960,
                normal_height: 680,
                ..Default::default()
            },
            class_name: "TauriWindow".to_string(),
            is_root: true,
            has_owner: false,
            is_tasklist_deleted: false,
            ex_style: 0,
            style: WS_SYSMENU.0 | WS_CAPTION.0,
            title_len: 11,
        });
        let clash_tray = TrayWakeTarget {
            id: "clash-tray".to_string(),
            runtime_key: (707, 0),
            exe_name: "clash-verge.exe".to_string(),
            is_blinking: false,
            raw_entry: TrayIconEntry::default(),
        };

        let mut guard = PendingLaunchGuard::default();
        let mut hijacked = HashSet::new();
        let outcome = execute_activate_or_launch(
            &clash,
            false,
            Instant::now(),
            Some(MainWindowRecord {
                hwnd: 0x5555,
                pid: 7070,
            }),
            &[7070],
            Some(&clash_tray),
            &mut guard,
            &mut hijacked,
            &mut backend,
        );

        assert_eq!(outcome, ActivationOutcome::WokenViaTrayDoubleClick { hwnd: 0x5555 });
        // The self-hidden cached HWND is never shown externally while the tray icon can wake it.
        assert!(backend.show_window_async_calls.is_empty());
        assert_eq!(backend.slept_ms, vec![25; 8]);
        assert_eq!(backend.tray_double_clicks, 1);
        assert_eq!(backend.spawn_new_process_calls, 0);

        // Even when tray wake does not immediately expose a visible HWND while cached HWND exists,
        // Step 1E never falls back to spawning a new process.
        let mut backend_no_tray = MockActivationBackend {
            ignore_show_window_due_to_uipi: true,
            ..Default::default()
        };
        backend_no_tray.insert_window(MockWindow {
            hwnd: 0x6666,
            pid: 7071,
            visible: false,
            iconic: false,
            placement: WindowPlacementInfo {
                normal_width: 960,
                normal_height: 680,
                ..Default::default()
            },
            class_name: "TauriWindow".to_string(),
            is_root: true,
            has_owner: false,
            is_tasklist_deleted: false,
            ex_style: 0,
            style: WS_SYSMENU.0 | WS_CAPTION.0,
            title_len: 11,
        });
        let out_no_spawn = execute_activate_or_launch(
            &clash,
            false,
            Instant::now(),
            Some(MainWindowRecord {
                hwnd: 0x6666,
                pid: 7071,
            }),
            &[7071],
            None,
            &mut guard,
            &mut hijacked,
            &mut backend_no_tray,
        );
        assert_eq!(out_no_spawn, ActivationOutcome::WakeDispatchedNoSpawn);
        assert_eq!(backend_no_tray.spawn_new_process_calls, 0);
    }

    #[test]
    fn patch_4_middle_click_300ms_debounce_and_tray_resident_matching() {
        let mut debounce = MiddleClickDebounceGuard::default();
        let keys = vec![r"d:\program files\tencent\weixin\weixin.exe".to_string()];
        let t0 = Instant::now();
        assert!(debounce.try_accept(&keys, t0));
        assert!(!debounce.try_accept(&keys, t0 + Duration::from_millis(80)));
        assert!(!debounce.try_accept(&keys, t0 + Duration::from_millis(299)));
        assert!(debounce.try_accept(&keys, t0 + Duration::from_millis(300)));

        let clash = AppTargetSpec {
            app_id: r"c:\program files\clash verge\clash-verge.exe".to_string(),
            title: "Clash Verge".to_string(),
            exe_path: Some(PathBuf::from(r"C:\Program Files\Clash Verge\clash-verge.exe")),
            launch_path: Some(PathBuf::from(r"C:\Program Files\Clash Verge\clash-verge.exe")),
            ..Default::default()
        };
        let hidden_tray = TrayIconEntry {
            id: "clash-hidden".to_string(),
            exe_name: "clash-verge.exe".to_string(),
            is_visible: false,
            ..Default::default()
        };
        assert!(!entry_matches_live_tray_icon(&clash, &[hidden_tray]));

        let visible_tray = TrayIconEntry {
            id: "clash-live".to_string(),
            exe_name: "clash-verge.exe".to_string(),
            is_visible: true,
            ..Default::default()
        };
        assert!(entry_matches_live_tray_icon(&clash, std::slice::from_ref(&visible_tray)));

        // Explorer & profile-scoped Chrome apps must not gain background-resident indicators from tray matches.
        let explorer = AppTargetSpec {
            app_id: r"c:\windows\explorer.exe".to_string(),
            title: "Explorer".to_string(),
            exe_path: Some(PathBuf::from(r"C:\Windows\explorer.exe")),
            launch_path: Some(PathBuf::from(r"C:\Windows\explorer.exe")),
            ..Default::default()
        };
        assert!(!entry_matches_live_tray_icon(
            &explorer,
            &[TrayIconEntry {
                id: "exp".to_string(),
                exe_name: "explorer.exe".to_string(),
                is_visible: true,
                ..Default::default()
            }]
        ));
        let chrome_profile = AppTargetSpec {
            app_id: r"c:\program files\google\chrome\application\chrome.exe::profile=Profile 1".to_string(),
            title: "Chrome".to_string(),
            exe_path: Some(PathBuf::from(r"C:\Program Files\Google\Chrome\Application\chrome.exe")),
            profile_directory: Some("Profile 1".to_string()),
            ..Default::default()
        };
        assert!(!entry_matches_live_tray_icon(&chrome_profile, &[visible_tray]));
    }

    /// WeChat 4.x (`Qt51514QWindowIcon`) main window that the app hid itself (close-to-tray).
    fn self_hidden_qt_main_window(hwnd: isize, pid: u32) -> MockWindow {
        MockWindow {
            hwnd,
            pid,
            visible: false,
            iconic: false,
            placement: WindowPlacementInfo {
                normal_width: 996,
                normal_height: 714,
                ..Default::default()
            },
            class_name: "Qt51514QWindowIcon".to_string(),
            is_root: true,
            has_owner: false,
            is_tasklist_deleted: false,
            ex_style: 0,
            style: WS_CAPTION.0 | WS_THICKFRAME.0,
            title_len: 2,
        }
    }

    #[test]
    fn patch_5_self_hidden_cached_main_wakes_via_tray_before_any_external_show() {
        // An external `ShowWindowAsync` on a window the app hid itself maps the HWND without the
        // app's own show path: Qt keeps `QWidget::isVisible() == false`, never repaints, and the
        // window freezes on its last frame while still taking clicks (WeChat 4.x close-to-tray).
        let target = wechat_target();
        let tray = TrayWakeTarget {
            id: "wechat-tray".to_string(),
            runtime_key: (103, 0),
            exe_name: "Weixin.exe".to_string(),
            is_blinking: false,
            raw_entry: TrayIconEntry::default(),
        };
        let mut guard = PendingLaunchGuard::default();
        let mut hijacked = HashSet::new();

        // (a) Tray left click lets WeChat show its own window: zero external show/restore calls.
        let mut backend = MockActivationBackend {
            show_window_on_tray_left_hwnd: Some(0x7001),
            ..Default::default()
        };
        backend.insert_window(self_hidden_qt_main_window(0x7001, 6100));
        let outcome = execute_activate_or_launch(
            &target,
            false,
            Instant::now(),
            Some(MainWindowRecord {
                hwnd: 0x7001,
                pid: 6100,
            }),
            &[6100],
            Some(&tray),
            &mut guard,
            &mut hijacked,
            &mut backend,
        );
        assert_eq!(outcome, ActivationOutcome::WokenViaTrayClick { hwnd: 0x7001 });
        assert_eq!(backend.tray_left_clicks, 1);
        assert!(backend.show_window_async_calls.is_empty());
        assert!(backend.syscommand_restore_calls.is_empty());
        assert_eq!(backend.spawn_new_process_calls, 0);

        // (b) App ignores both tray clicks: the cached window is shown directly only afterwards.
        let mut backend_ignored = MockActivationBackend::default();
        backend_ignored.insert_window(self_hidden_qt_main_window(0x7002, 6101));
        let outcome_ignored = execute_activate_or_launch(
            &target,
            false,
            Instant::now(),
            Some(MainWindowRecord {
                hwnd: 0x7002,
                pid: 6101,
            }),
            &[6101],
            Some(&tray),
            &mut guard,
            &mut hijacked,
            &mut backend_ignored,
        );
        assert_eq!(
            outcome_ignored,
            ActivationOutcome::WokenViaCachedHwnd { hwnd: 0x7002 }
        );
        assert_eq!(backend_ignored.tray_left_clicks, 1);
        assert_eq!(backend_ignored.tray_double_clicks, 1);
        assert_eq!(
            backend_ignored.show_window_async_calls,
            vec![(0x7002, ShowWindowCmd::ShowNormal)]
        );
        assert_eq!(backend_ignored.slept_ms, {
            let mut v = vec![25u64; 16];
            v.push(65);
            v
        });
        assert_eq!(backend_ignored.spawn_new_process_calls, 0);

        // (c) Window hidden by the shell itself (`Alt+Click` / `Hide Others`): the app still thinks
        // it is visible, so showing it directly is the exact inverse and no tray click is sent.
        let mut backend_shell_hidden = MockActivationBackend::default();
        backend_shell_hidden.insert_window(self_hidden_qt_main_window(0x7003, 6102));
        backend_shell_hidden.shell_hidden_hwnds.insert(0x7003);
        let outcome_shell_hidden = execute_activate_or_launch(
            &target,
            false,
            Instant::now(),
            Some(MainWindowRecord {
                hwnd: 0x7003,
                pid: 6102,
            }),
            &[6102],
            Some(&tray),
            &mut guard,
            &mut hijacked,
            &mut backend_shell_hidden,
        );
        assert_eq!(
            outcome_shell_hidden,
            ActivationOutcome::WokenViaCachedHwnd { hwnd: 0x7003 }
        );
        assert_eq!(backend_shell_hidden.tray_left_clicks, 0);
        assert_eq!(backend_shell_hidden.tray_double_clicks, 0);
        assert_eq!(
            backend_shell_hidden.show_window_async_calls,
            vec![(0x7003, ShowWindowCmd::ShowNormal)]
        );
    }

    #[test]
    fn shortcut_meta_cache_hits_and_invalidates_on_file_change() {
        let tmp = std::env::temp_dir().join(format!(
            "rune_shortcut_meta_cache_test_{}.lnk",
            std::process::id()
        ));
        let _ = std::fs::write(&tmp, b"v1");

        let mut calls = 0usize;
        let first = super::identity::resolve_shortcut_target_meta_cached_with(&tmp, |_| {
            calls += 1;
            shell_win32::ShortcutTargetMeta {
                exe_path: Some(PathBuf::from(r"C:\Apps\Demo.exe")),
                ..Default::default()
            }
        });
        assert_eq!(calls, 1);
        assert_eq!(first.exe_path, Some(PathBuf::from(r"C:\Apps\Demo.exe")));

        // Second lookup with unchanged file metadata hits cache without invoking COM resolver.
        let second = super::identity::resolve_shortcut_target_meta_cached_with(&tmp, |_| {
            calls += 1;
            shell_win32::ShortcutTargetMeta {
                exe_path: Some(PathBuf::from(r"C:\Apps\Wrong.exe")),
                ..Default::default()
            }
        });
        assert_eq!(calls, 1);
        assert_eq!(second.exe_path, Some(PathBuf::from(r"C:\Apps\Demo.exe")));

        // Modifying file length/mtime invalidates the cache entry cleanly.
        let _ = std::fs::write(&tmp, b"v2-longer-content");
        let third = super::identity::resolve_shortcut_target_meta_cached_with(&tmp, |_| {
            calls += 1;
            shell_win32::ShortcutTargetMeta {
                exe_path: Some(PathBuf::from(r"C:\Apps\Updated.exe")),
                ..Default::default()
            }
        });
        assert_eq!(calls, 2);
        assert_eq!(third.exe_path, Some(PathBuf::from(r"C:\Apps\Updated.exe")));

        // Non-.lnk paths bypass cache & resolver entirely.
        let exe_path = std::path::Path::new(r"C:\Apps\Direct.exe");
        let non_lnk = super::identity::resolve_shortcut_target_meta_cached_with(exe_path, |_| {
            calls += 1;
            shell_win32::ShortcutTargetMeta::default()
        });
        assert_eq!(calls, 2);
        assert!(non_lnk.exe_path.is_none());

        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn multi_window_browser_skips_hidden_gemini_panel_and_spawns_new_window() {
        let chrome = AppTargetSpec {
            app_id: r"c:\program files\google\chrome\application\chrome.exe".to_string(),
            title: "Google Chrome".to_string(),
            exe_path: Some(PathBuf::from(
                r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            )),
            launch_path: Some(PathBuf::from(
                r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            )),
            ..Default::default()
        };
        assert_eq!(classify_app_exemption(&chrome), AppExemption::MultiWindowBrowser);

        let edge = AppTargetSpec {
            app_id: r"c:\program files (x86)\microsoft\edge\application\msedge.exe".to_string(),
            title: "Microsoft Edge".to_string(),
            exe_path: Some(PathBuf::from(
                r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
            )),
            ..Default::default()
        };
        assert_eq!(classify_app_exemption(&edge), AppExemption::MultiWindowBrowser);

        let procs = vec![ProcessRecord {
            pid: 5100,
            ppid: 1,
            session_id: 1,
            exe_name: "chrome.exe".to_string(),
            exe_path: chrome.exe_path.clone(),
        }];
        assert!(match_running_app_pids(&chrome, &procs, 1, &HashSet::new()).is_empty());

        let mut backend = MockActivationBackend::default();
        // Hidden Gemini (Glic) Chrome side-panel HWND in background process must NEVER be unhidden.
        backend.insert_window(MockWindow {
            hwnd: 0x8811,
            pid: 5100,
            visible: false,
            iconic: false,
            placement: WindowPlacementInfo {
                normal_width: 420,
                normal_height: 640,
                ..Default::default()
            },
            class_name: "Chrome_WidgetWin_1".to_string(),
            is_root: true,
            has_owner: false,
            is_tasklist_deleted: false,
            ex_style: 0,
            style: WS_SYSMENU.0 | WS_CAPTION.0 | WS_THICKFRAME.0,
            title_len: 6, // "Gemini"
        });

        let mut guard = PendingLaunchGuard::default();
        let mut hijacked = HashSet::new();
        let outcome = execute_activate_or_launch(
            &chrome,
            false,
            Instant::now(),
            None,
            &[],
            None,
            &mut guard,
            &mut hijacked,
            &mut backend,
        );
        assert_eq!(outcome, ActivationOutcome::ColdLaunchedNewProcess);
        assert_eq!(backend.spawn_new_process_calls, 1);
        assert!(backend.show_window_async_calls.is_empty());
    }

    #[test]
    fn wechat_helpers_excluded_overflow_tray_matched_and_error_dialogs_rejected() {
        let weixin = wechat_target();
        assert!(is_excluded_auxiliary_exe("weixinappex.exe", Some("weixin.exe")));
        assert!(is_excluded_auxiliary_exe("wechatocr.exe", Some("weixin.exe")));
        assert!(is_excluded_auxiliary_exe("weixinupdate.exe", Some("weixin.exe")));
        assert!(is_excluded_auxiliary_exe("wmpfplayer.exe", Some("weixin.exe")));
        assert!(!is_excluded_auxiliary_exe("weixin.exe", Some("weixin.exe")));
        assert!(!is_excluded_auxiliary_exe("wechat.exe", Some("weixin.exe")));

        let procs = vec![
            ProcessRecord {
                pid: 4001,
                ppid: 4000,
                session_id: 1,
                exe_name: "WeixinAppEx.exe".to_string(),
                exe_path: Some(PathBuf::from(r"D:\Program Files\Tencent\Weixin\WeixinAppEx.exe")),
            },
            ProcessRecord {
                pid: 4000,
                ppid: 1,
                session_id: 1,
                exe_name: "Weixin.exe".to_string(),
                exe_path: Some(PathBuf::from(r"D:\Program Files\Tencent\Weixin\Weixin.exe")),
            },
        ];
        assert_eq!(
            match_running_app_pids(&weixin, &procs, 1, &HashSet::new()),
            vec![4000]
        );

        let hidden_win32_dialog = HiddenWindowCandidate {
            hwnd: 0x3100,
            pid: 4000,
            class_name: "#32770".to_string(),
            is_root: true,
            has_owner: false,
            is_tasklist_deleted: false,
            ex_style: 0,
            style: WS_SYSMENU.0 | WS_CAPTION.0,
            title_len: 5,
            normal_width: 420,
            normal_height: 280,
        };
        assert!(!is_safe_hidden_main_window_candidate(&hidden_win32_dialog));

        let mut hidden_qt_popup = hidden_win32_dialog.clone();
        hidden_qt_popup.class_name = "Qt662QWindowPopup".to_string();
        assert!(!is_safe_hidden_main_window_candidate(&hidden_qt_popup));

        let mut hidden_popup_err = hidden_win32_dialog;
        hidden_popup_err.class_name = "WeChatErrorHint".to_string();
        hidden_popup_err.style = WS_POPUP.0 | WS_SYSMENU.0 | WS_CAPTION.0;
        assert!(!is_safe_hidden_main_window_candidate(&hidden_popup_err));

        // Unknown non-allowlisted hidden Qt window for IM app must not be force-shown in Step 1D.
        let mut backend = MockActivationBackend::default();
        backend.insert_window(MockWindow {
            hwnd: 0x7777,
            pid: 4000,
            visible: false,
            iconic: false,
            placement: WindowPlacementInfo {
                normal_width: 500,
                normal_height: 400,
                ..Default::default()
            },
            class_name: "Qt662QWindowIcon".to_string(),
            is_root: true,
            has_owner: false,
            is_tasklist_deleted: false,
            ex_style: 0,
            style: WS_SYSMENU.0 | WS_CAPTION.0 | WS_THICKFRAME.0,
            title_len: 4,
        });
        let mut guard = PendingLaunchGuard::default();
        let mut hijacked = HashSet::new();
        let out = execute_activate_or_launch(
            &weixin,
            false,
            Instant::now(),
            None,
            &[4000],
            None,
            &mut guard,
            &mut hijacked,
            &mut backend,
        );
        assert_eq!(out, ActivationOutcome::BlockedMultiInstanceImRespawn);
        assert!(backend.show_window_async_calls.is_empty());
        assert_eq!(backend.spawn_new_process_calls, 0);
    }

    #[test]
    fn packaged_msix_windows_apps_target_resolves_aumid_and_uwp_exemption() {
        let protected = PathBuf::from(
            r"C:\Program Files\WindowsApps\Microsoft.WindowsTerminal_1.22.10731.0_x64__8wekyb3d8bbwe\WindowsTerminal.exe",
        );
        let spec = AppTargetSpec::from_dock_fields(
            "microsoft.windowsterminal_8wekyb3d8bbwe!app".to_string(),
            "Terminal".to_string(),
            Some(protected.clone()),
            Some(protected),
            None,
        );
        assert_eq!(
            spec.aumid.as_deref(),
            Some("microsoft.windowsterminal_8wekyb3d8bbwe!app")
        );
        assert_eq!(
            classify_app_exemption(&spec),
            AppExemption::UwpPackaged {
                aumid: "microsoft.windowsterminal_8wekyb3d8bbwe!app".to_string(),
            }
        );
    }

    #[test]
    fn qq_launcher_alias_and_packaged_store_qq_match_live_tray_icon() {
        assert!(MULTI_INSTANCE_IM_BLOCKLIST.contains(&"qqsclauncher.exe"));
        let qq_tray = TrayIconEntry {
            id: "qq-tray".to_string(),
            exe_name: r"C:\Program Files (x86)\Tencent\QQ\Bin\QQ.exe".to_string(),
            is_visible: true,
            ..Default::default()
        };
        let qq_launcher = AppTargetSpec {
            app_id: r"c:\program files (x86)\tencent\qq\bin\qqsclauncher.exe".to_string(),
            title: "QQ".to_string(),
            exe_path: Some(PathBuf::from(
                r"C:\Program Files (x86)\Tencent\QQ\Bin\QQScLauncher.exe",
            )),
            ..Default::default()
        };
        assert!(entry_matches_live_tray_icon(
            &qq_launcher,
            std::slice::from_ref(&qq_tray),
        ));

        let store_qq = AppTargetSpec {
            app_id: "tencent.qq_1234567890abc!app".to_string(),
            title: "QQ".to_string(),
            launch_path: Some(PathBuf::from(
                r"shell:AppsFolder\Tencent.QQ_1234567890abc!App",
            )),
            aumid: Some("tencent.qq_1234567890abc!app".to_string()),
            ..Default::default()
        };
        assert!(entry_matches_live_tray_icon(&store_qq, &[qq_tray]));
    }

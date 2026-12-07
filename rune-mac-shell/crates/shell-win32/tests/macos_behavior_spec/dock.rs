// ===========================================================================
// 2. Dock Click FSM State Machine (Mock WindowActionOps + Zero Side-Effects)
// ===========================================================================

#[derive(Default)]
struct MockWindowActionOps {
    calls: Vec<String>,
    launched: Vec<PathBuf>,
    revealed: Vec<PathBuf>,
    unhidden: Vec<isize>,
    hidden: Vec<(String, Vec<isize>)>,
    z_ordered: Vec<Vec<isize>>,
    focused: Vec<isize>,
    restored: Vec<isize>,
    switched_prev_count: usize,
}

impl WindowActionOps for MockWindowActionOps {
    fn launch_app(&mut self, path: &Path) -> ShellWin32Result<()> {
        self.calls.push(format!("launch:{}", path.display()));
        self.launched.push(path.to_path_buf());
        Ok(())
    }

    fn reveal_in_explorer(&mut self, path: &Path) -> ShellWin32Result<()> {
        self.calls.push(format!("reveal:{}", path.display()));
        self.revealed.push(path.to_path_buf());
        Ok(())
    }

    fn unhide_windows(&mut self, hwnds: &[isize]) -> ShellWin32Result<()> {
        self.calls.push(format!("unhide:{hwnds:?}"));
        self.unhidden.extend_from_slice(hwnds);
        Ok(())
    }

    fn hide_app_windows(&mut self, app_id: &str, hwnds: &[isize]) -> ShellWin32Result<()> {
        self.calls.push(format!("hide:{app_id}:{hwnds:?}"));
        self.hidden.push((app_id.to_string(), hwnds.to_vec()));
        Ok(())
    }

    fn minimize_app_windows(&mut self, hwnds: &[isize]) -> ShellWin32Result<()> {
        self.calls.push(format!("minimize:{hwnds:?}"));
        Ok(())
    }

    fn bring_to_front_preserving_z_order(
        &mut self,
        hwnds_back_to_front: &[isize],
    ) -> ShellWin32Result<()> {
        self.calls.push(format!("zorder:{hwnds_back_to_front:?}"));
        self.z_ordered.push(hwnds_back_to_front.to_vec());
        Ok(())
    }

    fn focus_window(&mut self, hwnd: isize) -> ShellWin32Result<()> {
        self.calls.push(format!("focus:{hwnd}"));
        self.focused.push(hwnd);
        Ok(())
    }

    fn restore_minimized_window(&mut self, hwnd: isize) -> ShellWin32Result<()> {
        self.calls.push(format!("restore:{hwnd}"));
        self.restored.push(hwnd);
        Ok(())
    }

    fn switch_to_previous_app(
        &mut self,
        unhide_hwnds: &[isize],
        z_order_back_to_front: &[isize],
        focus_hwnd: Option<isize>,
    ) -> ShellWin32Result<()> {
        self.switched_prev_count += 1;
        self.calls.push(format!(
            "switch_prev:{unhide_hwnds:?}:{z_order_back_to_front:?}:{focus_hwnd:?}"
        ));
        self.unhidden.extend_from_slice(unhide_hwnds);
        if !z_order_back_to_front.is_empty() {
            self.z_ordered.push(z_order_back_to_front.to_vec());
        }
        if let Some(h) = focus_hwnd {
            self.focused.push(h);
        }
        Ok(())
    }
}

#[test]
fn spec_dock_click_fsm_four_branches_and_modifiers() {
    // Branch A: not running -> launch_app + should_bounce == true when launch_anim_enabled.
    let mut ops = MockWindowActionOps::default();
    let out_a = execute_dock_click(
        &mut ops,
        &DockClickInput {
            app_id: "notes".into(),
            exe_path: Some(PathBuf::from(r"C:\Apps\Notes.exe")),
            is_running: false,
            is_foreground_app: false,
            launch_anim_enabled: true,
            ..Default::default()
        },
    )
    .expect("Branch A succeeds");
    assert!(matches!(
        out_a.action,
        DockClickAction::LaunchApp {
            should_bounce: true,
            ..
        }
    ));
    assert!(out_a.should_bounce);
    assert_eq!(ops.launched, vec![PathBuf::from(r"C:\Apps\Notes.exe")]);
    assert_eq!(out_a.minimized_calls, 0);
    assert_eq!(out_a.cycled_calls, 0);

    // Branch B1: running in background with unminimized + IsIconic minimized windows.
    // Preserves exact back-to-front Z-order of ONLY unminimized windows, focuses highest
    // last_active_seq, and NEVER restores/touches minimized windows.
    let mut ops = MockWindowActionOps::default();
    let out_b1 = execute_dock_click(
        &mut ops,
        &DockClickInput {
            app_id: "code".into(),
            is_running: true,
            is_foreground_app: false,
            // Front-to-back input: 301 (frontmost), 302 (middle), 303 (minimized), 304 (backmost)
            windows: vec![
                DockWindowInfo {
                    hwnd: 301,
                    is_minimized: false,
                    is_hidden: false,
                    last_active_seq: 90,
                    last_minimized_seq: 0,
                },
                DockWindowInfo {
                    hwnd: 302,
                    is_minimized: false,
                    is_hidden: true,
                    last_active_seq: 50,
                    last_minimized_seq: 0,
                },
                DockWindowInfo {
                    hwnd: 303,
                    is_minimized: true,
                    is_hidden: false,
                    last_active_seq: 120,
                    last_minimized_seq: 10,
                },
                DockWindowInfo {
                    hwnd: 304,
                    is_minimized: false,
                    is_hidden: false,
                    last_active_seq: 20,
                    last_minimized_seq: 0,
                },
            ],
            ..Default::default()
        },
    )
    .expect("Branch B1 succeeds");
    assert!(!out_b1.should_bounce);
    assert_eq!(out_b1.unhidden_hwnds, vec![302]);
    assert_eq!(ops.z_ordered, vec![vec![304, 302, 301]]);
    assert_eq!(out_b1.z_ordered_hwnds, vec![304, 302, 301]);
    assert_eq!(ops.focused, vec![301]);
    assert_eq!(out_b1.focused_hwnd, Some(301));
    assert!(
        !out_b1.restored_hwnds.contains(&303) && ops.restored.is_empty(),
        "IsIconic minimized window 303 must remain untouched"
    );

    // Branch B2: already foreground with visible unminimized windows -> plain left-click
    // collapses/minimizes non-foreground secondary windows FIRST, and foreground primary window
    // strictly LAST so focus never bounces across sibling windows (`cycled_calls == 0`).
    let mut ops = MockWindowActionOps::default();
    let out_b2 = execute_dock_click(
        &mut ops,
        &DockClickInput {
            app_id: "code".into(),
            is_running: true,
            is_foreground_app: true,
            windows: vec![
                DockWindowInfo {
                    hwnd: 401,
                    is_minimized: false,
                    is_hidden: false,
                    last_active_seq: 200,
                    last_minimized_seq: 0,
                },
                DockWindowInfo {
                    hwnd: 402,
                    is_minimized: false,
                    is_hidden: false,
                    last_active_seq: 150,
                    last_minimized_seq: 0,
                },
                DockWindowInfo {
                    hwnd: 403,
                    is_minimized: false,
                    is_hidden: false,
                    last_active_seq: 100,
                    last_minimized_seq: 0,
                },
            ],
            ..Default::default()
        },
    )
    .expect("Branch B2 succeeds");
    assert_eq!(
        out_b2.action,
        DockClickAction::MinimizeForegroundApp {
            primary_hwnd: 401,
            all_hwnds: vec![403, 402, 401],
        }
    );
    assert_eq!(out_b2.minimized_calls, 3);
    assert_eq!(out_b2.cycled_calls, 0);
    assert_eq!(ops.calls, vec!["minimize:[403, 402, 401]"]);

    // Branch C: running, ALL 3 windows IsIconic minimized -> restores & focuses ONLY the single
    // window with max `last_minimized_seq`.
    let mut ops = MockWindowActionOps::default();
    let out_c = execute_dock_click(
        &mut ops,
        &DockClickInput {
            app_id: "terminal".into(),
            is_running: true,
            is_foreground_app: false,
            windows: vec![
                DockWindowInfo {
                    hwnd: 501,
                    is_minimized: true,
                    is_hidden: false,
                    last_active_seq: 5,
                    last_minimized_seq: 12,
                },
                DockWindowInfo {
                    hwnd: 502,
                    is_minimized: true,
                    is_hidden: false,
                    last_active_seq: 3,
                    last_minimized_seq: 99,
                },
                DockWindowInfo {
                    hwnd: 503,
                    is_minimized: true,
                    is_hidden: false,
                    last_active_seq: 9,
                    last_minimized_seq: 42,
                },
            ],
            ..Default::default()
        },
    )
    .expect("Branch C succeeds");
    assert_eq!(
        out_c.action,
        DockClickAction::RestoreMostRecentlyMinimized { hwnd: 502 }
    );
    assert_eq!(out_c.restored_hwnds.len(), 1);
    assert_eq!(out_c.restored_hwnds, vec![502]);
    assert_eq!(ops.restored, vec![502]);
    assert_eq!(out_c.focused_hwnd, Some(502));

    // Branch D: running with 0 top-level windows -> reopens/launches cleanly.
    let mut ops = MockWindowActionOps::default();
    let out_d = execute_dock_click(
        &mut ops,
        &DockClickInput {
            app_id: "finder".into(),
            launch_path: Some(PathBuf::from(r"C:\Windows\explorer.exe")),
            is_running: true,
            is_foreground_app: false,
            windows: vec![],
            launch_anim_enabled: true,
            ..Default::default()
        },
    )
    .expect("Branch D succeeds");
    assert!(matches!(
        out_d.action,
        DockClickAction::ReopenEmptyRunningApp {
            should_bounce: true,
            ..
        }
    ));
    assert!(out_d.should_bounce);
    assert_eq!(ops.launched, vec![PathBuf::from(r"C:\Windows\explorer.exe")]);

    // Modifier 1: Alt + Click on foreground app -> HideForegroundAndSwitchPrevious.
    let mut ops = MockWindowActionOps::default();
    let out_alt = execute_dock_click(
        &mut ops,
        &DockClickInput {
            app_id: "code".into(),
            is_running: true,
            is_foreground_app: true,
            windows: vec![DockWindowInfo::new(601), DockWindowInfo::new(602)],
            previous_app_windows: vec![
                DockWindowInfo {
                    hwnd: 702,
                    is_minimized: false,
                    is_hidden: false,
                    last_active_seq: 88,
                    last_minimized_seq: 0,
                },
                DockWindowInfo {
                    hwnd: 701,
                    is_minimized: false,
                    is_hidden: false,
                    last_active_seq: 44,
                    last_minimized_seq: 0,
                },
            ],
            modifiers: DockModifiers {
                alt: true,
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .expect("Alt+Click foreground succeeds");
    assert!(matches!(
        out_alt.action,
        DockClickAction::HideForegroundAndSwitchPrevious { .. }
    ));
    assert_eq!(ops.hidden, vec![("code".into(), vec![601, 602])]);
    assert_eq!(ops.switched_prev_count, 1);
    assert_eq!(ops.z_ordered, vec![vec![701, 702]]);
    assert_eq!(out_alt.focused_hwnd, Some(702));

    // Modifier 2: Alt + Ctrl/Win + Click -> SingleAppFocus (brings target & hides all others).
    for (ctrl, win) in [(true, false), (false, true)] {
        let mut ops = MockWindowActionOps::default();
        let out_single = execute_dock_click(
            &mut ops,
            &DockClickInput {
                app_id: "code".into(),
                is_running: true,
                is_foreground_app: false,
                windows: vec![DockWindowInfo::new(801)],
                other_apps_windows: vec![
                    OtherAppWindows {
                        app_id: "chrome".into(),
                        windows: vec![DockWindowInfo::new(901), DockWindowInfo::new(902)],
                    },
                    OtherAppWindows {
                        app_id: "slack".into(),
                        windows: vec![DockWindowInfo::new(903)],
                    },
                ],
                modifiers: DockModifiers {
                    alt: true,
                    ctrl,
                    win,
                    shift: false,
                },
                ..Default::default()
            },
        )
        .expect("SingleAppFocus succeeds");
        assert!(matches!(
            out_single.action,
            DockClickAction::SingleAppFocus { .. }
        ));
        assert_eq!(ops.focused, vec![801]);
        assert_eq!(out_single.hidden_hwnds, vec![901, 902, 903]);
    }

    // Modifier 3: Ctrl/Win + Click (no Alt) -> RevealInExplorer.
    for (ctrl, win) in [(true, false), (false, true)] {
        let mut ops = MockWindowActionOps::default();
        let input = DockClickInput {
            app_id: "code".into(),
            exe_path: Some(PathBuf::from(r"C:\Apps\VSCode\Code.exe")),
            modifiers: DockModifiers {
                ctrl,
                win,
                alt: false,
                shift: false,
            },
            ..Default::default()
        };
        assert_eq!(
            decide_dock_click(&input),
            DockClickAction::RevealInExplorer {
                path: Some(PathBuf::from(r"C:\Apps\VSCode\Code.exe"))
            }
        );
        let out_rev = execute_dock_click(&mut ops, &input).expect("RevealInExplorer succeeds");
        assert_eq!(
            ops.revealed,
            vec![PathBuf::from(r"C:\Apps\VSCode\Code.exe")]
        );
        assert_eq!(
            out_rev.revealed_path,
            Some(PathBuf::from(r"C:\Apps\VSCode\Code.exe"))
        );
    }
}

#[test]
fn spec_dock_long_press_450ms_and_file_drop_argument_quoting() {
    assert_eq!(DOCK_LONG_PRESS_MS, 450);
    assert!((DOCK_LONG_PRESS_DRAG_TOLERANCE_DIP - 8.0).abs() < 1e-6);

    // 1. Fires at >= 450ms when pointer stays within tolerance.
    let mut tracker = DockLongPressTracker::new();
    tracker.on_pointer_down(3, (120.0, 40.0), 1000);
    assert!(tracker.is_active());
    assert!(!tracker.on_pointer_move((124.0, 42.0)));
    assert_eq!(tracker.poll(1449), None);
    assert_eq!(tracker.poll(1450), Some(3));
    assert_eq!(tracker.poll(1600), None);
    assert!(tracker.on_pointer_up());
    assert!(!tracker.is_active());

    // 2. Cancels when moved beyond drag tolerance (> 8.0 DIP).
    tracker.on_pointer_down(1, (100.0, 40.0), 2000);
    assert!(tracker.on_pointer_move((109.5, 40.0)));
    assert_eq!(tracker.poll(2600), None);
    assert!(!tracker.on_pointer_up());

    // 3. Released early (< 450ms) -> does not trigger secondary menu.
    tracker.on_pointer_down(2, (200.0, 40.0), 3000);
    assert_eq!(tracker.poll(3350), None);
    assert!(!tracker.on_pointer_up());
    assert_eq!(tracker.poll(3600), None);

    // 4. File drop argument quoting preserves spaces & escapes quotes.
    let args = format_launch_file_arguments(&[
        PathBuf::from(r"C:\Users\Alice\My Notes\spec doc.txt"),
        PathBuf::from(r"D:\Projects\WindowsEx\README.md"),
    ]);
    assert_eq!(
        args,
        r#""C:\Users\Alice\My Notes\spec doc.txt" "D:\Projects\WindowsEx\README.md""#
    );
}

// ===========================================================================
// 3. Three-State Window Geometry Separation
// ===========================================================================


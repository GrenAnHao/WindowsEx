//! Automated Acceptance Gate: macOS Sequoia / Tahoe Behavioral & Motion Specification.
//!
//! Covers all Phase A behavioral, motion, gesture, geometry, and state-machine invariants:
//! 1. 3-tier `MotionConfig`, timing math, JSON hot-reload, and `Reduce Motion` policy.
//! 2. Pure & mock-executed Dock click FSM (Branches A/B1/B2/C/D, modifier matrix, 450ms long-press,
//!    file-drop argument quoting) with zero live Win32 window side-effects.
//! 3. Three-state window geometry separation (`usable_desktop_rect`, manual drag non-interference,
//!    and `FullscreenOverlayPeek` 2 DIP top / 4 DIP bottom strips).
//! 4. MenuBar dual-mode gestures, fixed disabled items, live `Option (Alt)` alternates, DND Clock
//!    `Alt+Click`, Tahoe mini Volume HUD hold/fade schedule, and `Alt+~` same-app window cycling.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use rune::{Env, Runtime};
use shell_ui::{
    AnalyticSpring1D, BouncePolicy, DOCK_WINDOW_HEIGHT_DIP, DockCallbacks,
    DockItemState, DockState, I18nStrings, MENUBAR_HEIGHT_DIP, MenuBarCallbacks, MenuBarState,
    MenuBarTriggerKind, MenuConfirmFlashPhase, MotionConfig, PopoverCallbacks, PopoverContent,
    PopoverMenuItem, PopoverState, REDUCE_MOTION_MAX_FADE_MS, SPRING_DOCK_ENVELOPE,
    SPRING_PANEL_POP, ShellAction, ShellMotionProfile, UiLocale, build_apple_menu_items,
    build_volume_hud_tree, build_window_menu_items, compute_dock_fisheye_with_envelope,
    compute_window_resize_duration_ms as ui_compute_window_resize_duration_ms,
    compute_window_resize_duration_ms_with_motion, dock_poll, dock_slot_center_x, dock_view,
    hit_test_menubar_trigger_dip, menubar_view, popover_view, should_trigger_informational_bounce,
};
use shell_win32::{
    CycleWindowCandidate, DEFAULT_DOCK_AUTOHIDE_DELAY_MS, DEFAULT_WINDOW_RESIZE_MAX_MS,
    DEFAULT_WINDOW_RESIZE_MIN_MS, DOCK_LONG_PRESS_DRAG_TOLERANCE_DIP, DOCK_LONG_PRESS_MS,
    DOCK_PEEK_STRIP_DIP, DesktopWindowPlacement, DockClickAction, DockClickInput, DockDodgeContext,
    DockLongPressTracker, DockModifiers, DockWindowInfo, DodgeWindowCandidate,
    FullscreenOverlayPeek, FullscreenOverlayPeekInput, MENU_CLICK_VS_DRAG_THRESHOLD_MS,
    MENU_PEEK_STRIP_DIP, MenuBarGestureAction, MenuBarGestureEvent, MenuBarGestureFsm,
    MenuBarGestureState, OFFICIAL_WINDOW_RESIZE_SEC_PER_150PX, OtherAppWindows, PEEK_HIDE_DELAY_MS,
    Result as ShellWin32Result, ScreenRectPx, WindowActionOps, WindowResizeAnimator,
    compute_usable_desktop_window_rect, compute_window_resize_duration_ms,
    compute_window_resize_duration_ms_from_rects, decide_dock_click,
    evaluate_should_dodge_maximized_windows, execute_dock_click, format_launch_file_arguments,
    is_cursor_at_bottom_wake_edge, is_cursor_at_top_wake_edge, select_next_cycle_window,
    usable_desktop_rect,
};
use windows::Win32::Foundation::RECT;

// ===========================================================================
// 1. Motion Config, Timing Math, JSON Hot-Reload & Reduce Motion
// ===========================================================================

#[test]
fn spec_motion_config_tiers_json_hot_reload_and_timing_math() {
    let cfg = MotionConfig::default();

    // Tier 1: Official Apple HIG / AppKit documented constants.
    assert_eq!(cfg.official.dock_bounce_informational_ms, 1000);
    assert_eq!(
        cfg.official.dock_bounce_critical,
        BouncePolicy::ContinuousUntilActivated
    );
    assert!((cfg.official.window_resize_sec_per_150px - 0.20).abs() < 1e-6);
    assert_eq!(cfg.official.window_resize_min_ms, 120);
    assert_eq!(cfg.official.window_resize_max_ms, 450);
    assert_eq!(DEFAULT_WINDOW_RESIZE_MIN_MS, 120);
    assert_eq!(DEFAULT_WINDOW_RESIZE_MAX_MS, 450);
    assert!((OFFICIAL_WINDOW_RESIZE_SEC_PER_150PX - 0.20).abs() < 1e-6);

    // Informational bounce must be a no-op on the active foreground app.
    assert!(!should_trigger_informational_bounce(true));
    assert!(should_trigger_informational_bounce(false));

    let mut dock_state = DockState::new(
        vec![
            DockItemState::new("finder", "Finder"),
            DockItemState::new("notes", "Notes"),
        ],
        DockCallbacks::default(),
        (900.0, DOCK_WINDOW_HEIGHT_DIP),
    );
    dock_state.trigger_informational_bounce(0, true);
    assert!(
        !dock_state.has_active_bounce(),
        "foreground app must not trigger informational bounce"
    );
    dock_state.trigger_informational_bounce(1, false);
    assert!(dock_state.has_active_bounce());
    dock_state.stop_bounce(1);
    assert!(!dock_state.has_active_bounce());

    dock_state.trigger_critical_bounce(0);
    assert!(dock_state.has_active_bounce());
    dock_state.stop_bounce(0);
    assert!(!dock_state.has_active_bounce());

    // Tier 2: Screen-measured defaults.
    assert_eq!(cfg.measured.minimize_genie_ms, 495);
    assert_eq!(cfg.measured.unminimize_genie_ms, 497);
    assert_eq!(cfg.measured.dock_autohide_delay_ms, 200);
    assert_eq!(cfg.measured.dock_autohide_duration_ms, 500);
    assert_eq!(DEFAULT_DOCK_AUTOHIDE_DELAY_MS, 200);

    // Linear window resize scaling `(max_delta_dip / 150.0) * 200ms` & [120ms, 450ms] clamp.
    assert_eq!(ui_compute_window_resize_duration_ms(10.0, &cfg), 120);
    assert_eq!(ui_compute_window_resize_duration_ms(150.0, &cfg), 200);
    assert_eq!(ui_compute_window_resize_duration_ms(300.0, &cfg), 400);
    assert_eq!(ui_compute_window_resize_duration_ms(900.0, &cfg), 450);

    let r0 = RECT {
        left: 100,
        top: 100,
        right: 500,
        bottom: 400,
    };
    let r_150dip_96dpi = RECT {
        left: 100,
        top: 100,
        right: 650,
        bottom: 400,
    };
    let r_300dip_96dpi = RECT {
        left: 100,
        top: 100,
        right: 800,
        bottom: 400,
    };
    let r_10dip_96dpi = RECT {
        left: 100,
        top: 100,
        right: 510,
        bottom: 400,
    };
    let r_900dip_96dpi = RECT {
        left: 100,
        top: 100,
        right: 1400,
        bottom: 400,
    };
    assert_eq!(
        compute_window_resize_duration_ms(r0, r_150dip_96dpi, 96, false),
        200
    );
    assert_eq!(
        compute_window_resize_duration_ms(r0, r_300dip_96dpi, 96, false),
        400
    );
    assert_eq!(
        compute_window_resize_duration_ms(r0, r_10dip_96dpi, 96, false),
        120
    );
    assert_eq!(
        compute_window_resize_duration_ms(r0, r_900dip_96dpi, 96, false),
        450
    );

    // At 150% DPI (144 DPI), 225px == 150 DIP -> 200ms.
    let r_150dip_144dpi = RECT {
        left: 100,
        top: 100,
        right: 725,
        bottom: 400,
    };
    assert_eq!(
        compute_window_resize_duration_ms(r0, r_150dip_144dpi, 144, false),
        200
    );

    let animator = WindowResizeAnimator::from_rects(r0, r_150dip_96dpi, 96, 1000, false);
    assert_eq!(animator.duration_ms(), 200);
    assert_eq!(animator.target_rect(), r_150dip_96dpi);
    let (mid_rc, finished_mid) = animator.sample(1100);
    assert!(!finished_mid);
    assert!(mid_rc.right > r0.right && mid_rc.right < r_150dip_96dpi.right);
    let (end_rc, finished_end) = animator.sample(1200);
    assert!(finished_end);
    assert_eq!(end_rc, r_150dip_96dpi);

    // JSON hot-reload overriding `dock_autohide_delay_ms: 0` + `window_resize_sec_per_150px`.
    let hot_json = r#"{
        "official": {
            "window_resize_sec_per_150px": 0.30
        },
        "measured": {
            "dock_autohide_delay_ms": 0
        },
        "tunables": {
            "reduce_motion_fade_ms": 140
        }
    }"#;
    let reloaded = MotionConfig::load_from_json_str(hot_json).expect("valid hot-reload JSON");
    assert_eq!(reloaded.measured.dock_autohide_delay_ms, 0);
    assert!((reloaded.dock_autohide_delay_secs() - 0.0).abs() < 1e-9);
    assert_eq!(reloaded.measured.minimize_genie_ms, 495);
    assert_eq!(reloaded.measured.unminimize_genie_ms, 497);
    assert!((reloaded.official.window_resize_sec_per_150px - 0.30).abs() < 1e-6);
    assert_eq!(ui_compute_window_resize_duration_ms(150.0, &reloaded), 300);
    assert_eq!(
        compute_window_resize_duration_ms_from_rects(
            r0,
            r_150dip_96dpi,
            96,
            reloaded.official.window_resize_sec_per_150px,
            reloaded.official.window_resize_min_ms,
            reloaded.official.window_resize_max_ms,
            false
        ),
        300
    );
    // Reduce Motion fade is always safety-capped to <= 80ms.
    assert!(reloaded.effective_reduce_motion_fade_ms() <= REDUCE_MOTION_MAX_FADE_MS);
    assert_eq!(reloaded.effective_reduce_motion_fade_ms(), 80);

    let serialized = reloaded
        .to_json_string_pretty()
        .expect("MotionConfig serializes");
    let roundtrip = MotionConfig::load_from_json_str(&serialized).expect("roundtrip parses");
    assert_eq!(roundtrip, reloaded);
}

#[test]
fn spec_reduce_motion_collapses_resize_snaps_springs_caps_fade_and_flattens_dock() {
    let mut cfg = MotionConfig::default();
    assert_eq!(
        compute_window_resize_duration_ms_with_motion(300.0, &cfg, true),
        0
    );
    cfg.reduce_motion_override = Some(true);
    assert_eq!(ui_compute_window_resize_duration_ms(300.0, &cfg), 0);

    let r0 = RECT {
        left: 0,
        top: 0,
        right: 400,
        bottom: 300,
    };
    let r1 = RECT {
        left: 0,
        top: 0,
        right: 900,
        bottom: 700,
    };
    assert_eq!(compute_window_resize_duration_ms(r0, r1, 96, true), 0);
    let rm_anim = WindowResizeAnimator::from_rects(r0, r1, 96, 500, true);
    assert_eq!(rm_anim.duration_ms(), 0);
    assert_eq!(rm_anim.sample(500), (r1, true));

    // ShellMotionProfile snaps spatial springs to Spring::NONE and keeps opacity fade <= 80ms.
    let profile = ShellMotionProfile::from_config(&cfg, true);
    assert!(profile.reduce_motion);
    assert_eq!(profile.spring_or_instant(SPRING_PANEL_POP), rune::Spring::NONE);
    let fade_spring = profile.opacity_spring(SPRING_PANEL_POP);
    assert!(fade_spring.duration <= 0.08 + 1e-6);

    // AnalyticSpring1D snaps spatial properties immediately under Reduce Motion.
    let mut spring = AnalyticSpring1D::normalized(0.0);
    spring.set_target_with_motion(1.0, true);
    assert!(spring.settled);
    assert_eq!(spring.pos, 1.0);
    assert!(!spring.step_with_motion(SPRING_DOCK_ENVELOPE, 1.0 / 120.0, true));

    // Dock magnification math stays flat (1.0, zero displacement) at envelope_alpha == 0.0.
    let centers: Vec<f32> = (0..4).map(|i| dock_slot_center_x(i, 3)).collect();
    let flat = compute_dock_fisheye_with_envelope(&centers, Some(centers[1]), 0.0);
    for &(scale, ox, oy) in &flat {
        assert!((scale - 1.0).abs() < 1e-6);
        assert!(ox.abs() < 1e-6);
        assert!(oy.abs() < 1e-6);
    }

    // DockState + Rune Runtime under reduce_motion == true:
    // hovering does not magnify/expand pill, launch bounce is suppressed, and running-dot
    // baseline remains strictly flat.
    let mut items = vec![
        DockItemState::new("finder", "Finder"),
        DockItemState::new("code", "Code"),
        DockItemState::new("notes", "Notes"),
    ];
    items[0].is_running = true;
    items[1].is_running = true;
    let mut state = DockState::new(
        items,
        DockCallbacks::default(),
        (900.0, DOCK_WINDOW_HEIGHT_DIP),
    );
    state.set_reduce_motion(true);
    let resting = state.current_resting_bounds();

    let mut rt = Runtime::new(
        state,
        dock_view,
        (900.0, DOCK_WINDOW_HEIGHT_DIP),
        Env::new(true, 1.5),
    );
    rt.poll = Some(dock_poll);
    rt.frame(0.0);

    let dot0_y = rt.presented("dock-dot-finder").expect("dot0").0[1];
    let dot1_y = rt.presented("dock-dot-code").expect("dot1").0[1];
    assert!((dot0_y - dot1_y).abs() < 1e-3);

    let (cx, cy) = rt.find("dock-btn-code").expect("code icon");
    rt.pointer_move(cx, cy);
    for _ in 0..12 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        (rt.state.current_animated_bounds().width - resting.width).abs() < 1e-3,
        "Dock pill width must stay flat under Reduce Motion"
    );
    assert!(
        (rt.state.fisheye_envelope_alpha() - 0.0).abs() < 1e-6,
        "fisheye envelope must stay 0.0 under Reduce Motion"
    );

    rt.state.trigger_launch_bounce(2);
    assert!(!rt.state.has_active_bounce());
    rt.state.set_drag_drop_hover_index(Some(0));
    rt.frame(1.0 / 60.0);
    let dot0_after = rt.presented("dock-dot-finder").expect("dot0 after").0[1];
    let dot1_after = rt.presented("dock-dot-code").expect("dot1 after").0[1];
    assert!((dot0_after - dot0_y).abs() < 1e-3);
    assert!((dot1_after - dot1_y).abs() < 1e-3);
}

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

#[test]
fn spec_usable_desktop_rect_manual_drag_non_interference_and_fullscreen_peek() {
    let monitor = RECT {
        left: 0,
        top: 0,
        right: 2560,
        bottom: 1440,
    };
    let menubar_h = 42;
    let dock_reserve = 96;

    // State 1a: Dock visible (dock_auto_hide == false) -> bottom excludes resting Dock reserve.
    let usable_visible = usable_desktop_rect(monitor, menubar_h, dock_reserve, false);
    assert_eq!(usable_visible.left, 0);
    assert_eq!(usable_visible.top, 42);
    assert_eq!(usable_visible.right, 2560);
    assert_eq!(usable_visible.bottom, 1344);

    for placement in [
        DesktopWindowPlacement::Fill,
        DesktopWindowPlacement::LeftHalf,
        DesktopWindowPlacement::RightHalf,
        DesktopWindowPlacement::Center75Percent,
    ] {
        let rc = compute_usable_desktop_window_rect(usable_visible, placement, (0, 0, 0, 0));
        assert!(
            rc.top >= usable_visible.top,
            "{placement:?} overlapped MenuBar"
        );
        assert!(
            rc.bottom <= usable_visible.bottom,
            "{placement:?} overlapped resting Dock"
        );
    }

    // State 1b: Dock auto-hide enabled (dock_auto_hide == true) -> bottom reaches monitor.bottom.
    let usable_autohide = usable_desktop_rect(monitor, menubar_h, dock_reserve, true);
    assert_eq!(usable_autohide.top, 42);
    assert_eq!(usable_autohide.bottom, 1440);
    let fill_autohide = compute_usable_desktop_window_rect(
        usable_autohide,
        DesktopWindowPlacement::Fill,
        (0, 0, 0, 0),
    );
    assert_eq!(fill_autohide.bottom, 1440);

    // State 2: Manual drag non-interference: floating window dragged into bottom Dock zone
    // (!is_zoomed && !covers_entire_monitor && !spans_workarea_height) must NEVER trigger dodge.
    let ctx = DockDodgeContext {
        monitor_rc: ScreenRectPx::new(0, 0, 2560, 1440),
        menubar_height_phys: 42,
        dock_resting_x_range: (900, 1660),
        dock_resting_bar_height_phys: 96,
    };
    let floating_overlapping_dock = DodgeWindowCandidate {
        hwnd: 9001,
        is_foreground: true,
        is_zoomed: false,
        is_on_primary_monitor: true,
        frame_rect: ScreenRectPx::new(400, 300, 1400, 1435),
    };
    assert!(
        !evaluate_should_dodge_maximized_windows(&ctx, &[floating_overlapping_dock], true),
        "floating manual drag over bottom Dock strip must NOT dodge Dock"
    );

    // Maximized window dodges only when dodge_maximized == true; fullscreen always dodges.
    let maximized = DodgeWindowCandidate {
        hwnd: 9002,
        is_foreground: true,
        is_zoomed: true,
        is_on_primary_monitor: true,
        frame_rect: ScreenRectPx::new(0, 42, 2560, 1440),
    };
    assert!(evaluate_should_dodge_maximized_windows(
        &ctx,
        &[maximized],
        true
    ));
    assert!(!evaluate_should_dodge_maximized_windows(
        &ctx,
        &[maximized],
        false
    ));

    let fullscreen = DodgeWindowCandidate {
        hwnd: 9003,
        is_foreground: true,
        is_zoomed: false,
        is_on_primary_monitor: true,
        frame_rect: ScreenRectPx::new(0, 0, 2560, 1440),
    };
    assert!(evaluate_should_dodge_maximized_windows(
        &ctx,
        &[fullscreen],
        false
    ));

    // State 3: Fullscreen overlay peek (2 DIP top strip + 4 DIP bottom strip with delay).
    assert!((MENU_PEEK_STRIP_DIP - 2.0).abs() < 1e-6);
    assert!((DOCK_PEEK_STRIP_DIP - 4.0).abs() < 1e-6);
    assert!(is_cursor_at_top_wake_edge((1280, 1), 0, 2560, 0, 1.0));
    assert!(!is_cursor_at_top_wake_edge((1280, 2), 0, 2560, 0, 1.0));
    assert!(is_cursor_at_bottom_wake_edge((1280, 1436), 0, 2560, 1440, 1.0));
    assert!(!is_cursor_at_bottom_wake_edge((1280, 1435), 0, 2560, 1440, 1.0));

    // Default 200ms dock_autohide_delay_ms: 199ms stays hidden, 200ms wakes Dock.
    let mut peek = FullscreenOverlayPeek::new();
    let d_init = peek.update(FullscreenOverlayPeekInput {
        now_ms: 1000,
        is_fullscreen: true,
        cursor_at_top_2dip: false,
        cursor_in_menubar: false,
        menubar_popover_open: false,
        cursor_at_bottom_4dip: false,
        cursor_in_dock: false,
        dock_popover_open: false,
        dock_autohide_delay_ms: DEFAULT_DOCK_AUTOHIDE_DELAY_MS,
    });
    assert!(!d_init.show_menubar_overlay);
    assert!(!d_init.show_dock_overlay);

    let d_top = peek.update(FullscreenOverlayPeekInput {
        now_ms: 1050,
        is_fullscreen: true,
        cursor_at_top_2dip: true,
        cursor_in_menubar: true,
        menubar_popover_open: false,
        cursor_at_bottom_4dip: true,
        cursor_in_dock: false,
        dock_popover_open: false,
        dock_autohide_delay_ms: DEFAULT_DOCK_AUTOHIDE_DELAY_MS,
    });
    assert!(d_top.show_menubar_overlay);
    assert!(!d_top.show_dock_overlay);

    let d_199 = peek.update(FullscreenOverlayPeekInput {
        now_ms: 1249,
        is_fullscreen: true,
        cursor_at_top_2dip: false,
        cursor_in_menubar: false,
        menubar_popover_open: false,
        cursor_at_bottom_4dip: true,
        cursor_in_dock: false,
        dock_popover_open: false,
        dock_autohide_delay_ms: DEFAULT_DOCK_AUTOHIDE_DELAY_MS,
    });
    assert!(!d_199.show_dock_overlay);

    let d_200 = peek.update(FullscreenOverlayPeekInput {
        now_ms: 1250,
        is_fullscreen: true,
        cursor_at_top_2dip: false,
        cursor_in_menubar: false,
        menubar_popover_open: false,
        cursor_at_bottom_4dip: true,
        cursor_in_dock: true,
        dock_popover_open: false,
        dock_autohide_delay_ms: DEFAULT_DOCK_AUTOHIDE_DELAY_MS,
    });
    assert!(d_200.show_dock_overlay);

    // Leaving strips for > PEEK_HIDE_DELAY_MS hides both overlays.
    let _ = peek.update(FullscreenOverlayPeekInput {
        now_ms: 1300,
        is_fullscreen: true,
        cursor_at_top_2dip: false,
        cursor_in_menubar: false,
        menubar_popover_open: false,
        cursor_at_bottom_4dip: false,
        cursor_in_dock: false,
        dock_popover_open: false,
        dock_autohide_delay_ms: DEFAULT_DOCK_AUTOHIDE_DELAY_MS,
    });
    let d_hide = peek.update(FullscreenOverlayPeekInput {
        now_ms: 1300 + PEEK_HIDE_DELAY_MS + 1,
        is_fullscreen: true,
        cursor_at_top_2dip: false,
        cursor_in_menubar: false,
        menubar_popover_open: false,
        cursor_at_bottom_4dip: false,
        cursor_in_dock: false,
        dock_popover_open: false,
        dock_autohide_delay_ms: DEFAULT_DOCK_AUTOHIDE_DELAY_MS,
    });
    assert!(!d_hide.show_menubar_overlay);
    assert!(!d_hide.show_dock_overlay);

    // Hot-reloaded 0ms dock_autohide_delay_ms wakes Dock immediately.
    let zero_delay_cfg = MotionConfig::load_from_json_str(
        r#"{"measured":{"dock_autohide_delay_ms":0}}"#,
    )
    .expect("0ms config");
    let mut peek_fast = FullscreenOverlayPeek::new();
    let d_instant = peek_fast.update(FullscreenOverlayPeekInput {
        now_ms: 500,
        is_fullscreen: true,
        cursor_at_top_2dip: false,
        cursor_in_menubar: false,
        menubar_popover_open: false,
        cursor_at_bottom_4dip: true,
        cursor_in_dock: false,
        dock_popover_open: false,
        dock_autohide_delay_ms: u64::from(zero_delay_cfg.measured.dock_autohide_delay_ms),
    });
    assert!(d_instant.show_dock_overlay);
}

// ===========================================================================
// 4. MenuBar Gestures, Disabled Items, Option Alternates, DND Clock, HUD, Alt+~
// ===========================================================================

#[test]
fn spec_menubar_dual_mode_gesture_fsm() {
    assert_eq!(MENU_CLICK_VS_DRAG_THRESHOLD_MS, 400);
    let mut fsm = MenuBarGestureFsm::new();
    assert_eq!(fsm.state(), &MenuBarGestureState::Closed);

    // Mode 1: press & release in title < 400ms -> OpenSticky; hover adjacent switches menu.
    assert_eq!(
        fsm.handle(MenuBarGestureEvent::PointerDownOnTitle {
            title_idx: 0,
            now_ms: 100
        }),
        MenuBarGestureAction::OpenMenu { title_idx: 0 }
    );
    assert_eq!(
        fsm.handle(MenuBarGestureEvent::PointerUp {
            now_ms: 280,
            inside_original_title: true,
            over_popover_item: None
        }),
        MenuBarGestureAction::EnterSticky { title_idx: 0 }
    );
    assert_eq!(
        fsm.state(),
        &MenuBarGestureState::OpenSticky {
            active_title_idx: 0
        }
    );
    assert_eq!(
        fsm.handle(MenuBarGestureEvent::PointerMove {
            inside_original_title: false,
            over_title: Some(1),
            over_popover_item: None
        }),
        MenuBarGestureAction::SwitchMenu { title_idx: 1 }
    );
    assert_eq!(
        fsm.state(),
        &MenuBarGestureState::OpenSticky {
            active_title_idx: 1
        }
    );
    // Re-clicking active sticky title closes menu cleanly.
    assert_eq!(
        fsm.handle(MenuBarGestureEvent::PointerDownOnTitle {
            title_idx: 1,
            now_ms: 400
        }),
        MenuBarGestureAction::CancelClose
    );
    assert_eq!(fsm.state(), &MenuBarGestureState::Closed);

    // Mode 2a: hold press, drag into PopoverWindow over disabled item -> CancelClose on release.
    assert_eq!(
        fsm.handle(MenuBarGestureEvent::PointerDownOnTitle {
            title_idx: 1,
            now_ms: 1000
        }),
        MenuBarGestureAction::OpenMenu { title_idx: 1 }
    );
    assert_eq!(
        fsm.handle(MenuBarGestureEvent::PointerMove {
            inside_original_title: false,
            over_title: None,
            over_popover_item: Some(("win:close".into(), false))
        }),
        MenuBarGestureAction::UpdateHover { item_id: None }
    );
    assert_eq!(
        fsm.handle(MenuBarGestureEvent::PointerUp {
            now_ms: 1500,
            inside_original_title: false,
            over_popover_item: Some(("win:close".into(), false))
        }),
        MenuBarGestureAction::CancelClose
    );
    assert_eq!(fsm.state(), &MenuBarGestureState::Closed);

    // Mode 2b: hold press, drag into PopoverWindow over enabled item -> ExecuteAndFlash on release.
    fsm.handle(MenuBarGestureEvent::PointerDownOnTitle {
        title_idx: 1,
        now_ms: 2000,
    });
    assert_eq!(
        fsm.handle(MenuBarGestureEvent::PointerMove {
            inside_original_title: false,
            over_title: None,
            over_popover_item: Some(("win:tile_left".into(), true))
        }),
        MenuBarGestureAction::UpdateHover {
            item_id: Some("win:tile_left".into())
        }
    );
    assert_eq!(
        fsm.handle(MenuBarGestureEvent::PointerUp {
            now_ms: 2450,
            inside_original_title: false,
            over_popover_item: Some(("win:tile_left".into(), true))
        }),
        MenuBarGestureAction::ExecuteAndFlash {
            title_idx: 1,
            item_id: "win:tile_left".into()
        }
    );
    assert_eq!(fsm.state(), &MenuBarGestureState::Closed);

    // Mode 2c: hold press, release outside popover/title -> CancelClose.
    fsm.handle(MenuBarGestureEvent::PointerDownOnTitle {
        title_idx: 2,
        now_ms: 3000,
    });
    fsm.handle(MenuBarGestureEvent::PointerMove {
        inside_original_title: false,
        over_title: None,
        over_popover_item: None,
    });
    assert_eq!(
        fsm.handle(MenuBarGestureEvent::PointerUp {
            now_ms: 3600,
            inside_original_title: false,
            over_popover_item: None
        }),
        MenuBarGestureAction::CancelClose
    );
    assert_eq!(fsm.state(), &MenuBarGestureState::Closed);
}

#[test]
fn spec_fixed_disabled_items_live_option_alternates_and_shell_actions() {
    let locale = UiLocale::EnUs;
    let s: &I18nStrings = locale.strings();

    // Fixed disabled items: unavailable window actions stay in place with `enabled: false`.
    let enabled_items = build_window_menu_items(locale, true, false);
    let disabled_items = build_window_menu_items(locale, false, false);
    assert_eq!(
        disabled_items.len(),
        enabled_items.len(),
        "unavailable Window menu items must remain fixed in place rather than dropped"
    );
    let action_count = disabled_items
        .iter()
        .filter(|it| matches!(it, PopoverMenuItem::Action { .. }))
        .count();
    let disabled_action_count = disabled_items
        .iter()
        .filter(|it| matches!(it, PopoverMenuItem::Action { enabled: false, .. }))
        .count();
    assert!(action_count > 0);
    assert_eq!(disabled_action_count, action_count);

    let fired = Arc::new(Mutex::new(Vec::<String>::new()));
    let fired_cb = Arc::clone(&fired);
    let mut pop = PopoverState::new(
        PopoverContent::Menu {
            title: None,
            items: disabled_items,
        },
        PopoverCallbacks {
            on_menu_action: Some(Arc::new(move |id| {
                fired_cb.lock().unwrap().push(id.to_string());
            })),
            ..Default::default()
        },
    );
    pop.snap_open_settled();

    // Hit-testing a disabled row yields `enabled: false`; drag hover & execute ignore it.
    let disabled_hit = pop
        .hit_test_menu_item_at(40.0, 20.0)
        .expect("first row hit");
    assert!(!disabled_hit.enabled);
    let hover_hit = pop.set_drag_hover_point(Some((40.0, 20.0)));
    assert!(hover_hit.is_some());
    assert_eq!(pop.hovered_menu_index, None);
    assert!(!pop.execute_menu_hit_with_flash(&disabled_hit));
    assert!(pop.active_confirm_flash().is_none());
    assert!(fired.lock().unwrap().is_empty());

    // Live Option (Alt) alternates on Apple, Window, and Dock items.
    let apple_items = build_apple_menu_items(locale, false);
    let about_item = &apple_items[0];
    assert_eq!(about_item.effective_id(false), Some("apple:about"));
    assert_eq!(about_item.effective_label(false), Some(s.menu_about_pc));
    assert_eq!(about_item.effective_id(true), Some("apple:system_info"));
    assert_eq!(about_item.effective_label(true), Some(s.menu_system_info));

    let mut apple_pop = PopoverState::new(
        PopoverContent::Menu {
            title: None,
            items: apple_items,
        },
        PopoverCallbacks {
            on_menu_action: Some(Arc::new({
                let f = Arc::clone(&fired);
                move |id| f.lock().unwrap().push(id.to_string())
            })),
            ..Default::default()
        },
    );
    apple_pop.snap_open_settled();
    let hit_no_alt = apple_pop.hit_test_menu_item_at(40.0, 20.0).expect("row 0");
    assert_eq!(hit_no_alt.id, "apple:about");
    apple_pop.set_option_alt_held(true);
    let hit_with_alt = apple_pop.hit_test_menu_item_at(40.0, 20.0).expect("row 0");
    assert_eq!(hit_with_alt.id, "apple:system_info");

    // Verify Rune view renders and updates live option_alt_held hit-test resolution.
    let pop_size = apple_pop.size_dip();
    let mut rt = Runtime::new(apple_pop, popover_view, pop_size, Env::new(true, 1.0));
    rt.frame(0.0);
    assert!(rt.find("popover-item-apple:about").is_some());
    assert_eq!(
        rt.state
            .hit_test_menu_item_at(40.0, 20.0)
            .expect("alt hit")
            .id,
        "apple:system_info"
    );
    rt.state.set_option_alt_held(false);
    rt.frame(0.016);
    assert_eq!(
        rt.state
            .hit_test_menu_item_at(40.0, 20.0)
            .expect("normal hit")
            .id,
        "apple:about"
    );
    rt.state.set_option_alt_held(true);
    rt.frame(0.016);

    // Window & Dock Option alternates (including red destructive Force Quit).
    let win_items = build_window_menu_items(locale, true, false);
    let close_item = win_items
        .iter()
        .find(|it| it.effective_id(false) == Some("win:close"))
        .expect("win:close");
    assert_eq!(close_item.effective_id(true), Some("win:close_all"));
    assert_eq!(
        close_item.effective_label(true),
        Some(s.menu_close_all_windows)
    );
    let min_item = win_items
        .iter()
        .find(|it| it.effective_id(false) == Some("win:minimize"))
        .expect("win:minimize");
    assert_eq!(min_item.effective_id(true), Some("win:minimize_all"));
    assert_eq!(
        min_item.effective_label(true),
        Some(s.menu_minimize_all_windows)
    );

    let dock_hide_item = PopoverMenuItem::action("dock:hide", s.menu_hide)
        .alt("dock:hide_others", s.menu_hide_others);
    assert_eq!(dock_hide_item.effective_id(false), Some("dock:hide"));
    assert_eq!(dock_hide_item.effective_id(true), Some("dock:hide_others"));
    assert_eq!(
        dock_hide_item.effective_label(true),
        Some(s.menu_hide_others)
    );

    let dock_quit_item = PopoverMenuItem::action("dock:quit", s.menu_quit)
        .alt("dock:force_quit", s.menu_force_quit)
        .alt_destructive(true);
    assert!(!dock_quit_item.effective_destructive(false));
    assert!(dock_quit_item.effective_destructive(true));
    assert_eq!(dock_quit_item.effective_id(true), Some("dock:force_quit"));
    assert_eq!(
        dock_quit_item.effective_label(true),
        Some(s.menu_force_quit)
    );

    // ShellAction::from_menu_action_id resolution for normal & Option-alternate actions.
    assert_eq!(
        ShellAction::from_menu_action_id("apple:about", true),
        Some(ShellAction::OpenSystemInfo)
    );
    assert_eq!(
        ShellAction::from_menu_action_id("apple:system_info", false),
        Some(ShellAction::OpenSystemInfo)
    );
    assert_eq!(
        ShellAction::from_menu_action_id("apple:lock", false),
        Some(ShellAction::LockScreen {
            skip_confirm: false
        })
    );
    assert_eq!(
        ShellAction::from_menu_action_id("apple:lock", true),
        Some(ShellAction::LockScreen { skip_confirm: true })
    );
    assert_eq!(
        ShellAction::from_menu_action_id("apple:sleep", true),
        Some(ShellAction::Sleep { skip_confirm: true })
    );
    assert_eq!(
        ShellAction::from_menu_action_id("win:close", true),
        Some(ShellAction::CloseAllWindows { app_id: None })
    );
    assert_eq!(
        ShellAction::from_menu_action_id("win:minimize", true),
        Some(ShellAction::MinimizeAllWindows { app_id: None })
    );
    assert_eq!(
        ShellAction::from_menu_action_id("dock:hide_others", true),
        Some(ShellAction::HideOtherApps {
            target_app_id: None
        })
    );
    assert_eq!(
        ShellAction::from_menu_action_id("win:force_quit", true),
        Some(ShellAction::ForceQuitApp { app_id: None })
    );
    assert_eq!(
        ShellAction::from_menu_action_id("dock:force_quit:notepad", true),
        Some(ShellAction::ForceQuitApp {
            app_id: Some("notepad".into())
        })
    );

    // Confirmation flash completes 1 pulse (45ms off -> 45ms on) + 100ms fadeout and invokes callback once.
    assert!(rt.state.execute_menu_hit_with_flash(&hit_with_alt));
    assert_eq!(
        rt.state.active_confirm_flash(),
        Some(("apple:system_info", MenuConfirmFlashPhase::Off))
    );
    // First tick anchors `started_at` at t = 0.000 (immune to stale idle `clock_now`).
    assert!(rt.state.advance_confirm_flash(0.000));
    assert_eq!(
        rt.state.active_confirm_flash(),
        Some(("apple:system_info", MenuConfirmFlashPhase::Off))
    );
    assert!(rt.state.advance_confirm_flash(0.050));
    assert_eq!(
        rt.state.active_confirm_flash(),
        Some(("apple:system_info", MenuConfirmFlashPhase::On))
    );
    assert!(rt.state.advance_confirm_flash(0.130));
    assert_eq!(
        rt.state.active_confirm_flash(),
        Some(("apple:system_info", MenuConfirmFlashPhase::FadeOut))
    );
    assert!(!rt.state.advance_confirm_flash(0.200));
    assert_eq!(
        fired.lock().unwrap().as_slice(),
        &["apple:system_info".to_string()]
    );
}

#[test]
fn spec_clock_alt_click_dnd_tahoe_volume_hud_and_alt_tilde_cycling() {
    // 1. Clock Alt+Click toggles `do_not_disturb` without opening Clock popover and renders moon.
    let popover_triggers = Arc::new(AtomicUsize::new(0));
    let clock_alt_clicks = Arc::new(AtomicUsize::new(0));
    let dnd_toggles = Arc::new(AtomicUsize::new(0));
    let pt_cb = Arc::clone(&popover_triggers);
    let ca_cb = Arc::clone(&clock_alt_clicks);
    let dt_cb = Arc::clone(&dnd_toggles);

    let mb_state = MenuBarState {
        active_app_name: "Finder".into(),
        clock_text: "Thu Nov 26 10:31".into(),
        option_alt_held: true,
        callbacks: MenuBarCallbacks {
            on_popover_trigger: Some(Arc::new(move |_| {
                pt_cb.fetch_add(1, Ordering::SeqCst);
            })),
            on_clock_alt_click: Some(Arc::new(move || {
                ca_cb.fetch_add(1, Ordering::SeqCst);
            })),
            on_toggle_dnd: Some(Arc::new(move || {
                dt_cb.fetch_add(1, Ordering::SeqCst);
            })),
            ..Default::default()
        },
        ..Default::default()
    };

    let mut mb_rt = Runtime::new(
        mb_state,
        menubar_view,
        (1440.0, MENUBAR_HEIGHT_DIP),
        Env::new(true, 1.5),
    );
    mb_rt.frame(0.0);
    mb_rt.frame(1.0 / 60.0);
    assert!(mb_rt.find("menubar-dnd-moon").is_none());

    let (clk_x, clk_y) = mb_rt.find("menubar-clock").expect("clock button");
    assert!(mb_rt.state.is_clock_hit_dip(clk_x, clk_y));
    assert_eq!(
        hit_test_menubar_trigger_dip(clk_x, clk_y).map(|t| t.kind()),
        Some(MenuBarTriggerKind::Clock)
    );
    // Single-channel MenuSessionFsm invariant: Rune pointer events on Clock do not fire
    // duplicate popover/DND triggers; Win32 WM_LBUTTONDOWN routes Alt+Click directly to
    // `MenuBarState::handle_clock_alt_click()`.
    mb_rt.pointer_down(clk_x, clk_y);
    mb_rt.frame(0.016);
    mb_rt.pointer_up(clk_x, clk_y);
    mb_rt.frame(0.016);
    assert_eq!(popover_triggers.load(Ordering::SeqCst), 0);
    assert_eq!(clock_alt_clicks.load(Ordering::SeqCst), 0);

    mb_rt.update(|state, _tx| state.handle_clock_alt_click());
    mb_rt.frame(0.016);

    assert!(mb_rt.state.do_not_disturb);
    assert_eq!(popover_triggers.load(Ordering::SeqCst), 0);
    assert_eq!(clock_alt_clicks.load(Ordering::SeqCst), 1);
    assert_eq!(dnd_toggles.load(Ordering::SeqCst), 1);
    assert!(mb_rt.find("menubar-dnd-moon").is_some());

    // 2. Tahoe mini Volume HUD hold/fade schedule + <= 80ms reduce-motion fade.
    mb_rt.state.show_volume_hud(64, false, 1000);
    let hud_0 = mb_rt.state.volume_hud_state();
    assert!(hud_0.visible);
    assert_eq!(hud_0.level, 64);
    assert!(!hud_0.muted);
    assert_eq!(hud_0.deadline_ms, 2200);
    assert!((hud_0.opacity - 1.0).abs() < 1e-6);

    // Still holding before 1000 + 1200 = 2200ms.
    assert!(mb_rt.state.tick_volume_hud(2199));
    assert!((mb_rt.state.volume_hud_state().opacity - 1.0).abs() < 1e-6);

    // Normal fade over 250ms (2200..2450ms).
    assert!(mb_rt.state.tick_volume_hud(2325));
    let mid_opacity = mb_rt.state.volume_hud_state().opacity;
    assert!(mid_opacity > 0.45 && mid_opacity < 0.55);
    assert!(!mb_rt.state.tick_volume_hud(2450));
    assert!(!mb_rt.state.volume_hud_state().visible);

    // Reduce Motion caps Volume HUD fade to <= 80ms (default 75ms).
    mb_rt.state.reduce_motion = true;
    mb_rt.state.show_volume_hud(0, true, 5000);
    assert!(mb_rt.state.tick_volume_hud(6200));
    assert!(!mb_rt.state.tick_volume_hud(6280));
    assert!(!mb_rt.state.volume_hud_state().visible);

    // Verify Tahoe Volume HUD element tree builds cleanly without panics.
    let _hud_el = build_volume_hud_tree(64, false, UiLocale::EnUs, true);

    // 3. `Alt+~` / `Alt+Shift+~` window cycling: strictly non-minimized, non-hidden,
    // non-fullscreen windows of the foreground app on the same monitor.
    let candidates = vec![
        CycleWindowCandidate {
            hwnd: 100,
            pid: 4242,
            app_id: "code".into(),
            monitor_id: 1,
            is_visible: true,
            is_minimized: false,
            is_hidden: false,
            is_fullscreen: false,
        },
        CycleWindowCandidate {
            hwnd: 200,
            pid: 4242,
            app_id: "code".into(),
            monitor_id: 1,
            is_visible: true,
            is_minimized: true, // excluded: minimized
            is_hidden: false,
            is_fullscreen: false,
        },
        CycleWindowCandidate {
            hwnd: 300,
            pid: 4242,
            app_id: "code".into(),
            monitor_id: 1,
            is_visible: true,
            is_minimized: false,
            is_hidden: true, // excluded: app-hidden
            is_fullscreen: false,
        },
        CycleWindowCandidate {
            hwnd: 400,
            pid: 4242,
            app_id: "code".into(),
            monitor_id: 1,
            is_visible: true,
            is_minimized: false,
            is_hidden: false,
            is_fullscreen: true, // excluded: fullscreen
        },
        CycleWindowCandidate {
            hwnd: 500,
            pid: 4242,
            app_id: "code".into(),
            monitor_id: 2, // excluded: different monitor
            is_visible: true,
            is_minimized: false,
            is_hidden: false,
            is_fullscreen: false,
        },
        CycleWindowCandidate {
            hwnd: 600,
            pid: 9999,
            app_id: "chrome".into(), // excluded: different app
            monitor_id: 1,
            is_visible: true,
            is_minimized: false,
            is_hidden: false,
            is_fullscreen: false,
        },
        CycleWindowCandidate {
            hwnd: 700,
            pid: 4242,
            app_id: "code".into(),
            monitor_id: 1,
            is_visible: true,
            is_minimized: false,
            is_hidden: false,
            is_fullscreen: false,
        },
        CycleWindowCandidate {
            hwnd: 800,
            pid: 4242,
            app_id: "code".into(),
            monitor_id: 1,
            is_visible: true,
            is_minimized: false,
            is_hidden: false,
            is_fullscreen: false,
        },
    ];

    // Forward ring: 100 -> 700 -> 800 -> 100
    assert_eq!(select_next_cycle_window(&candidates, 100, false), Some(700));
    assert_eq!(select_next_cycle_window(&candidates, 700, false), Some(800));
    assert_eq!(select_next_cycle_window(&candidates, 800, false), Some(100));

    // Reverse ring: 100 -> 800 -> 700 -> 100
    assert_eq!(select_next_cycle_window(&candidates, 100, true), Some(800));
    assert_eq!(select_next_cycle_window(&candidates, 800, true), Some(700));
    assert_eq!(select_next_cycle_window(&candidates, 700, true), Some(100));
}

#[test]
fn spec_pure_desktop_menubar_foreground_filter_and_deferred_guard_api() {
    use shell_win32::{
        ExplorerGuard, ExplorerGuardOptions, ForegroundWindowProps,
        is_eligible_foreground_menubar_window,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
    };

    // 1. Deferred taskbar hide option defaults false, and `--keep-taskbar` + deferred never hides.
    let defaults = ExplorerGuardOptions::default();
    assert!(defaults.hide_taskbar);
    assert!(!defaults.defer_taskbar_hide);

    let safe_guard = ExplorerGuard::engage(ExplorerGuardOptions {
        hide_taskbar: false,
        hide_desktop_icons: false,
        defer_taskbar_hide: true,
    })
    .expect("keep-taskbar deferred guard should engage");
    assert!(!safe_guard.are_taskbars_hidden());
    assert!(!safe_guard.hide_taskbars_now());
    safe_guard.restore_now();

    // 2. Public pure MenuBar foreground filter excludes Snow_shot / minimized / desktop / cloaked.
    let normal_app = ForegroundWindowProps {
        is_valid_window: true,
        is_visible: true,
        is_iconic: false,
        cloaked: 0,
        ex_style: 0,
        client_width: 1440,
        client_height: 900,
        window_width: 1456,
        window_height: 939,
        is_own_process: false,
        class_name: "CASCADIA_HOSTING_WINDOW_CLASS",
    };
    assert!(is_eligible_foreground_menubar_window(&normal_app));

    // Minimized Terminal
    assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
        is_iconic: true,
        ..normal_app
    }));
    // Snow_shot 0x0 background hotkey/tray host
    assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
        client_width: 0,
        client_height: 0,
        class_name: "SnowShotHelper",
        ..normal_app
    }));
    // Tool / NoActivate / Transparent helpers
    assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
        ex_style: WS_EX_TOOLWINDOW.0,
        ..normal_app
    }));
    assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
        ex_style: WS_EX_NOACTIVATE.0,
        ..normal_app
    }));
    assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
        ex_style: WS_EX_TRANSPARENT.0,
        ..normal_app
    }));
    // DWM-cloaked & Desktop classes
    assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
        cloaked: 1,
        ..normal_app
    }));
    for desktop_cls in ["Progman", "WorkerW", "SHELLDLL_DefView", "Shell_TrayWnd"] {
        assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
            class_name: desktop_cls,
            ..normal_app
        }));
    }
}

#[test]
fn spec_atomic_restore_single_command_contract_via_window_action_ops() {
    use shell_win32::{
        AtomicRestoreOutcome, RestoreFallbackReason, ShellWin32Error,
        execute_atomic_restore_via_window_ops,
    };

    struct AtomicMockWindowOps {
        iconic: bool,
        hung: bool,
        fail_post: bool,
        pid: u32,
        allow_fg_pids: Vec<u32>,
        sc_restore_count: usize,
        sw_restore_count: usize,
        focus_count: usize,
    }

    impl WindowActionOps for AtomicMockWindowOps {
        fn launch_app(&mut self, _path: &Path) -> ShellWin32Result<()> {
            Ok(())
        }
        fn reveal_in_explorer(&mut self, _path: &Path) -> ShellWin32Result<()> {
            Ok(())
        }
        fn unhide_windows(&mut self, _hwnds: &[isize]) -> ShellWin32Result<()> {
            Ok(())
        }
        fn hide_app_windows(&mut self, _app_id: &str, _hwnds: &[isize]) -> ShellWin32Result<()> {
            Ok(())
        }
        fn minimize_app_windows(&mut self, _hwnds: &[isize]) -> ShellWin32Result<()> {
            Ok(())
        }
        fn bring_to_front_preserving_z_order(
            &mut self,
            _hwnds_back_to_front: &[isize],
        ) -> ShellWin32Result<()> {
            Ok(())
        }
        fn focus_window(&mut self, _hwnd: isize) -> ShellWin32Result<()> {
            self.focus_count += 1;
            Ok(())
        }
        fn restore_minimized_window(&mut self, hwnd: isize) -> ShellWin32Result<()> {
            execute_atomic_restore_via_window_ops(self, hwnd).map(|_| ())
        }
        fn switch_to_previous_app(
            &mut self,
            _unhide_hwnds: &[isize],
            _z_order_back_to_front: &[isize],
            _focus_hwnd: Option<isize>,
        ) -> ShellWin32Result<()> {
            Ok(())
        }
        fn is_window_iconic(&self, _hwnd: isize) -> bool {
            self.iconic
        }
        fn window_owner_pid(&self, _hwnd: isize) -> u32 {
            self.pid
        }
        fn is_hung_app_window(&self, _hwnd: isize) -> bool {
            self.hung
        }
        fn allow_set_foreground_window(&mut self, owner_pid: u32) -> bool {
            self.allow_fg_pids.push(owner_pid);
            true
        }
        fn post_syscommand_restore(&mut self, _hwnd: isize) -> ShellWin32Result<()> {
            self.sc_restore_count += 1;
            if self.fail_post {
                Err(ShellWin32Error::InvalidState("access denied".into()))
            } else {
                Ok(())
            }
        }
        fn show_window_async_restore(&mut self, _hwnd: isize) -> ShellWin32Result<()> {
            self.sw_restore_count += 1;
            Ok(())
        }
    }

    // 1. Responsive iconic window: single PostMessageW(SC_RESTORE), 0 ShowWindowAsync(SW_RESTORE).
    let mut ok_ops = AtomicMockWindowOps {
        iconic: true,
        hung: false,
        fail_post: false,
        pid: 9001,
        allow_fg_pids: Vec::new(),
        sc_restore_count: 0,
        sw_restore_count: 0,
        focus_count: 0,
    };
    assert_eq!(
        execute_atomic_restore_via_window_ops(&mut ok_ops, 0x2001).unwrap(),
        AtomicRestoreOutcome::SysCommandRestore
    );
    assert_eq!(ok_ops.allow_fg_pids, vec![9001]);
    assert_eq!(ok_ops.sc_restore_count, 1);
    assert_eq!(ok_ops.sw_restore_count, 0);
    assert_eq!(ok_ops.focus_count, 0);

    // 2. PostMessageW error: falls back strictly to single ShowWindowAsync(SW_RESTORE).
    let mut err_ops = AtomicMockWindowOps {
        iconic: true,
        hung: false,
        fail_post: true,
        pid: 9002,
        allow_fg_pids: Vec::new(),
        sc_restore_count: 0,
        sw_restore_count: 0,
        focus_count: 0,
    };
    assert_eq!(
        execute_atomic_restore_via_window_ops(&mut err_ops, 0x2002).unwrap(),
        AtomicRestoreOutcome::FallbackShowWindowAsync {
            reason: RestoreFallbackReason::PostMessageFailed
        }
    );
    assert_eq!(err_ops.sc_restore_count, 1);
    assert_eq!(err_ops.sw_restore_count, 1);

    // 3. Hung window: bypasses PostMessageW and falls back to single ShowWindowAsync(SW_RESTORE).
    let mut hung_ops = AtomicMockWindowOps {
        iconic: true,
        hung: true,
        fail_post: false,
        pid: 9003,
        allow_fg_pids: Vec::new(),
        sc_restore_count: 0,
        sw_restore_count: 0,
        focus_count: 0,
    };
    assert_eq!(
        execute_atomic_restore_via_window_ops(&mut hung_ops, 0x2003).unwrap(),
        AtomicRestoreOutcome::FallbackShowWindowAsync {
            reason: RestoreFallbackReason::HungWindow
        }
    );
    assert_eq!(hung_ops.sc_restore_count, 0);
    assert_eq!(hung_ops.sw_restore_count, 1);

    // 4. Non-iconic window: activates without sending any restore command.
    let mut vis_ops = AtomicMockWindowOps {
        iconic: false,
        hung: false,
        fail_post: false,
        pid: 9004,
        allow_fg_pids: Vec::new(),
        sc_restore_count: 0,
        sw_restore_count: 0,
        focus_count: 0,
    };
    assert_eq!(
        execute_atomic_restore_via_window_ops(&mut vis_ops, 0x2004).unwrap(),
        AtomicRestoreOutcome::AlreadyRestoredFocused
    );
    assert_eq!(vis_ops.sc_restore_count, 0);
    assert_eq!(vis_ops.sw_restore_count, 0);
    assert_eq!(vis_ops.focus_count, 1);
}

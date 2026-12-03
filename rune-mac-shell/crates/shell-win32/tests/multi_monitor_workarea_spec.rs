//! Module 5.3 Targeted Unit Tests: Multi-Monitor MenuBar WorkArea Reservation,
//! Anti-Reset Drift Guard, Interior-Edge AppBar Safety, and Cached Maximized Window Clamp.
//!
//! Covers the real three-monitor reproduction topology:
//! - Right Primary:   `[0, 0, 2560, 1440]`     @ 150% DPI (144 DPI, scale 1.5)
//! - Left Secondary:  `[-1920, 0, 0, 1080]`    @ 100% DPI (96 DPI,  scale 1.0)
//! - Lower Secondary: `[0, 1440, 1920, 2520]`  @ 100% DPI (96 DPI,  scale 1.0)

use std::time::Duration;

use shell_win32::appbar::{
    AbnPosChangedDecision, AbnPosChangedGuard, DEFAULT_MENUBAR_HEIGHT_DIP,
    PreExistingStartupAlignAction, PreExistingZoomedCandidate, WM_MENUBAR_APPBAR_CALLBACK,
    WorkAreaGuardAction, ZoomedPlacementOnceGuard, apply_abm_query_and_setpos_with,
    compute_monitor_workarea_rect, compute_preexisting_startup_align_action,
    decide_workarea_guard_action, is_appbar_query_rect_on_target_monitor,
    is_preexisting_floating_overlap_candidate,
    is_preexisting_zoomed_true_fullscreen_after_workarea_setup,
    realign_preexisting_zoomed_window_once_with,
};
use shell_win32::dpi::DisplayDescriptor;
use shell_win32::explorer_guard::{
    DiscoveredTrayCandidate, TrayHideRestoreLedger, WorkAreaDriftReason,
    collect_explorer_tray_hwnds_pure, compute_monitor_menubar_work_rect,
    compute_topology_menubar_work_rects, evaluate_monitor_workarea_drift, find_drifted_monitors,
    is_spi_action_allowed_for_hwnd_broadcast,
};
use shell_win32::monitor_topology::MonitorTopology;
use shell_win32::window_tracker::{
    MonitorWindowMode, MonitorWindowProbe, classify_monitor_window_modes,
    is_transient_unreserved_maximized_window, is_true_fullscreen_window_on_monitor,
};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::WindowsAndMessaging::{
    SPI_SETANIMATION, SPI_SETWORKAREA, WS_CAPTION, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TRANSPARENT, WS_MAXIMIZE, WS_POPUP, WS_THICKFRAME,
};

const HMON_PRIMARY: isize = 0x1001;
const HMON_LEFT: isize = 0x2002;
const HMON_LOWER: isize = 0x3003;

fn build_three_monitor_topology() -> (
    MonitorTopology,
    DisplayDescriptor,
    DisplayDescriptor,
    DisplayDescriptor,
) {
    let primary = DisplayDescriptor::from_raw(HMON_PRIMARY, 0, 0, 2560, 1440, 144, true);
    let left = DisplayDescriptor::from_raw(HMON_LEFT, -1920, 0, 0, 1080, 96, false);
    let lower = DisplayDescriptor::from_raw(HMON_LOWER, 0, 1440, 1920, 2520, 96, false);
    let topo = MonitorTopology::from_descriptors(vec![lower, left, primary]);
    (topo, primary, left, lower)
}

#[test]
fn three_monitor_topology_computes_exact_per_dpi_work_rects_with_origins() {
    let (topo, primary, left, lower) = build_three_monitor_topology();

    // 1. Exact spec scenario (`menubar_height_dip = 24`):
    //    - Right Primary @ 150%: top = 0 + (24 * 1.5) = 36,   left = 0,     right = 2560, bottom = 1440
    //    - Left Secondary @ 100%: top = 0 + 24 = 24,          left = -1920, right = 0,    bottom = 1080
    //    - Lower Secondary @ 100%: top = 1440 + 24 = 1464,    left = 0,     right = 1920, bottom = 2520
    let targets_24 = compute_topology_menubar_work_rects(&topo, 24);
    assert_eq!(targets_24.len(), 3);

    let t_primary = targets_24
        .iter()
        .find(|t| t.hmonitor == HMON_PRIMARY)
        .expect("primary workarea target");
    assert_eq!(t_primary.menubar_px, 36);
    assert_eq!(
        t_primary.desired_work_rect,
        RECT {
            left: 0,
            top: 36,
            right: 2560,
            bottom: 1440,
        }
    );

    let t_left = targets_24
        .iter()
        .find(|t| t.hmonitor == HMON_LEFT)
        .expect("left secondary workarea target");
    assert_eq!(t_left.menubar_px, 24);
    assert_eq!(
        t_left.desired_work_rect,
        RECT {
            left: -1920,
            top: 24,
            right: 0,
            bottom: 1080,
        }
    );

    let t_lower = targets_24
        .iter()
        .find(|t| t.hmonitor == HMON_LOWER)
        .expect("lower secondary workarea target");
    assert_eq!(t_lower.menubar_px, 24);
    assert_eq!(
        t_lower.desired_work_rect,
        RECT {
            left: 0,
            top: 1464,
            right: 1920,
            bottom: 2520,
        }
    );

    // Every desired_work_rect must sit strictly inside its own rc_monitor (no cross-monitor bleed).
    for t in &targets_24 {
        assert_eq!(t.desired_work_rect.left, t.monitor_rect.left);
        assert_eq!(t.desired_work_rect.right, t.monitor_rect.right);
        assert_eq!(t.desired_work_rect.bottom, t.monitor_rect.bottom);
        assert_eq!(
            t.desired_work_rect.top,
            t.monitor_rect.top + t.menubar_px
        );
        assert!(t.desired_work_rect.top < t.desired_work_rect.bottom);
    }

    // Cross-check `appbar::compute_monitor_workarea_rect` matches identically for all 3 displays.
    for (desc, expected) in [
        (primary, t_primary.desired_work_rect),
        (left, t_left.desired_work_rect),
        (lower, t_lower.desired_work_rect),
    ] {
        let (l, t, r, b) = desc.metrics.monitor_rect_px();
        let via_appbar = compute_monitor_workarea_rect(
            RECT {
                left: l,
                top: t,
                right: r,
                bottom: b,
            },
            24,
            desc.metrics.dpi,
        );
        assert_eq!(via_appbar, expected);
    }

    // 2. Default macOS MenuBar height (`DEFAULT_MENUBAR_HEIGHT_DIP = 28`):
    let targets_28 = compute_topology_menubar_work_rects(&topo, DEFAULT_MENUBAR_HEIGHT_DIP);
    let p28 = targets_28
        .iter()
        .find(|t| t.hmonitor == HMON_PRIMARY)
        .unwrap();
    let l28 = targets_28
        .iter()
        .find(|t| t.hmonitor == HMON_LEFT)
        .unwrap();
    let d28 = targets_28
        .iter()
        .find(|t| t.hmonitor == HMON_LOWER)
        .unwrap();
    assert_eq!(p28.desired_work_rect.top, 42); // 28 * 1.5
    assert_eq!(l28.desired_work_rect.left, -1920);
    assert_eq!(l28.desired_work_rect.top, 28);
    assert_eq!(d28.desired_work_rect.top, 1468); // 1440 + 28
}

#[test]
fn interior_stacked_monitor_appbar_query_redirection_is_rejected() {
    let left_mon = RECT {
        left: -1920,
        top: 0,
        right: 0,
        bottom: 1080,
    };
    let lower_mon = RECT {
        left: 0,
        top: 1440,
        right: 1920,
        bottom: 2520,
    };

    // Valid on-monitor AppBar query rects are accepted (including negative X and positive Y).
    assert!(is_appbar_query_rect_on_target_monitor(
        RECT {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 28,
        },
        left_mon,
    ));
    assert!(is_appbar_query_rect_on_target_monitor(
        RECT {
            left: 0,
            top: 1440,
            right: 1920,
            bottom: 1468,
        },
        lower_mon,
    ));

    // If Explorer redirects the lower stacked monitor's interior-seam ABM_QUERYPOS onto the
    // primary monitor `[0, 28, 2560, 56]`, reject so we NEVER double-deduct the primary monitor.
    assert!(!is_appbar_query_rect_on_target_monitor(
        RECT {
            left: 0,
            top: 28,
            right: 2560,
            bottom: 56,
        },
        lower_mon,
    ));
    // Redirecting left secondary onto primary `[0, 0, 2560, 28]` is likewise rejected.
    assert!(!is_appbar_query_rect_on_target_monitor(
        RECT {
            left: 0,
            top: 0,
            right: 2560,
            bottom: 28,
        },
        left_mon,
    ));
}

#[test]
fn workarea_drift_detection_and_self_excitation_suppression() {
    let (_, primary_base, left_base, lower_base) = build_three_monitor_topology();

    // Simulate: Primary is aligned (`top = 36`), Left secondary was reset by Explorer (`top = 0`),
    // and Lower secondary was reset by Explorer (`top = 1440`).
    let mut primary = primary_base;
    primary.metrics = primary.metrics.with_work_rect(0, 36, 2560, 1440);
    let mut left = left_base;
    left.metrics = left.metrics.with_work_rect(-1920, 0, 0, 1080);
    let mut lower = lower_base;
    lower.metrics = lower.metrics.with_work_rect(0, 1440, 1920, 2520);

    let topo = MonitorTopology::from_descriptors(vec![primary, left, lower]);

    // 1. Direct per-monitor drift evaluation detects top reset on both secondary monitors.
    let left_target = compute_monitor_menubar_work_rect(&left, 24, None);
    let left_drift = evaluate_monitor_workarea_drift(
        left_target.monitor_rect,
        RECT {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1080,
        },
        left_target.desired_work_rect,
        left_target.menubar_px,
        false,
        false,
    );
    assert_eq!(
        left_drift,
        WorkAreaDriftReason::TopResetBySystem {
            actual_top: 0,
            required_top: 24,
        }
    );
    assert!(left_drift.needs_reapply());
    assert!(left_drift.is_top_reset());

    // 2. Self-update suppression (`update_in_progress == true`) blocks self-excitation loop.
    let suppressed_drift = evaluate_monitor_workarea_drift(
        left_target.monitor_rect,
        RECT {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1080,
        },
        left_target.desired_work_rect,
        left_target.menubar_px,
        true,
        false,
    );
    assert_eq!(suppressed_drift, WorkAreaDriftReason::SuppressedSelfUpdate);
    assert!(!suppressed_drift.needs_reapply());
    assert!(find_drifted_monitors(&topo, 24, &[], true).is_empty());

    // 3. Multi-monitor scan catches BOTH drifted secondary displays even when primary is aligned.
    let drifted_all = find_drifted_monitors(&topo, 24, &[], false);
    assert_eq!(drifted_all.len(), 2);
    assert!(drifted_all.iter().any(|(t, r)| {
        t.hmonitor == HMON_LEFT
            && *r
                == WorkAreaDriftReason::TopResetBySystem {
                    actual_top: 0,
                    required_top: 24,
                }
    }));
    assert!(drifted_all.iter().any(|(t, r)| {
        t.hmonitor == HMON_LOWER
            && *r
                == WorkAreaDriftReason::TopResetBySystem {
                    actual_top: 1440,
                    required_top: 1464,
                }
    }));

    // 4. Fullscreen monitor is skipped while non-fullscreen drifted monitor is still caught.
    let drifted_lower_fs = find_drifted_monitors(&topo, 24, &[HMON_LOWER], false);
    assert_eq!(drifted_lower_fs.len(), 1);
    assert_eq!(drifted_lower_fs[0].0.hmonitor, HMON_LEFT);

    // 5. Anti-reset guard action policy:
    //    - `update_in_progress = true` -> always NoOp
    assert_eq!(
        decide_workarea_guard_action(false, true, false, true, Some(Duration::from_secs(5)), false),
        WorkAreaGuardAction::NoOp
    );
    //    - `any_top_reset = true` -> immediate RewriteWorkAreaOnly even within 500ms bottom cooldown!
    assert_eq!(
        decide_workarea_guard_action(
            false,
            true,
            false,
            false,
            Some(Duration::from_millis(40)),
            false,
        ),
        WorkAreaGuardAction::RewriteWorkAreaOnly
    );
    //    - Burst cap exceeded -> NoOp (deferred to verification timer to prevent spin)
    assert_eq!(
        decide_workarea_guard_action(
            false,
            true,
            false,
            false,
            Some(Duration::from_millis(40)),
            true,
        ),
        WorkAreaGuardAction::NoOp
    );
    //    - Only bottom drift inside 500ms cooldown -> NoOp; after cooldown -> RewriteWorkAreaOnly
    assert_eq!(
        decide_workarea_guard_action(
            false,
            false,
            true,
            false,
            Some(Duration::from_millis(120)),
            false,
        ),
        WorkAreaGuardAction::NoOp
    );
    assert_eq!(
        decide_workarea_guard_action(
            false,
            false,
            true,
            false,
            Some(Duration::from_millis(600)),
            false,
        ),
        WorkAreaGuardAction::RewriteWorkAreaOnly
    );
    //    - Topology change -> FullRepositionAll
    assert_eq!(
        decide_workarea_guard_action(true, false, false, false, Some(Duration::from_millis(10)), false),
        WorkAreaGuardAction::FullRepositionAll
    );
}

#[test]
fn multiple_secondary_tray_hwnds_are_all_collected_hidden_and_restored_in_emergency_restore() {
    let primary_tray: isize = 0x10_0001;
    let left_secondary_tray: isize = 0x20_0002;
    let lower_secondary_tray: isize = 0x30_0003;
    let own_proxy_tray: isize = 0x40_0004;
    let chrome_window: isize = 0x50_0005;

    let candidates = [
        DiscoveredTrayCandidate {
            hwnd: primary_tray,
            class_name: "Shell_TrayWnd",
            pid: 1000,
            is_own_process: false,
            is_explorer_binary: true,
        },
        DiscoveredTrayCandidate {
            hwnd: left_secondary_tray,
            class_name: "Shell_SecondaryTrayWnd",
            pid: 1000,
            is_own_process: false,
            is_explorer_binary: true,
        },
        DiscoveredTrayCandidate {
            hwnd: lower_secondary_tray,
            class_name: "Shell_SecondaryTrayWnd",
            pid: 1004,
            is_own_process: false,
            is_explorer_binary: true,
        },
        DiscoveredTrayCandidate {
            hwnd: lower_secondary_tray,
            class_name: "Shell_SecondaryTrayWnd",
            pid: 1004,
            is_own_process: false,
            is_explorer_binary: true,
        },
        DiscoveredTrayCandidate {
            hwnd: own_proxy_tray,
            class_name: "Shell_SecondaryTrayWnd",
            pid: 9999,
            is_own_process: true,
            is_explorer_binary: false,
        },
        DiscoveredTrayCandidate {
            hwnd: chrome_window,
            class_name: "Chrome_WidgetWin_1",
            pid: 2000,
            is_own_process: false,
            is_explorer_binary: false,
        },
    ];

    let trays = collect_explorer_tray_hwnds_pure(&candidates, Some(1000));
    assert_eq!(
        trays,
        vec![primary_tray, left_secondary_tray, lower_secondary_tray]
    );

    let mut ledger = TrayHideRestoreLedger::default();
    assert_eq!(ledger.hide_all(&trays), trays);
    assert!(ledger.hide_all(&[lower_secondary_tray]).is_empty());
    let fourth_tray: isize = 0x60_0006;
    assert_eq!(ledger.hide_all(&[fourth_tray]), vec![fourth_tray]);
    assert_eq!(ledger.hidden_hwnds().len(), 4);

    let restored = ledger.emergency_restore_all();
    assert_eq!(
        restored,
        vec![
            primary_tray,
            left_secondary_tray,
            lower_secondary_tray,
            fourth_tray,
        ]
    );
    assert_eq!(ledger.restored_hwnds(), restored.as_slice());
    assert!(ledger.emergency_restore_all().is_empty());
}

#[test]
fn true_fullscreen_geometry_predicate_and_one_shot_workarea_invariants() {
    use std::ffi::c_void;

    let left_mon = (-1920, 0, 0, 1080);
    let left_work_unreserved = (-1920, 0, 0, 1080);
    let left_work_reserved = (-1920, 28, 0, 1080);

    // 1. Startup Frame 0 (`work_top == mon.top == 0 <= mon.top + 1`):
    //    Regular maximized File Explorer with 8px DWM border (`raw.top == -8 <= -4`) + WS_CAPTION
    //    is excluded from fullscreen (`Win11MaximizedOrBottomSnap`).
    assert!(is_transient_unreserved_maximized_window(
        left_mon.1,
        left_work_unreserved.1,
        28,
        true,
        Some((-1928, -8, 8, 1088)),
        WS_CAPTION.0 | WS_MAXIMIZE.0,
    ));
    let transient_explorer = MonitorWindowProbe {
        hwnd: 0x8001,
        monitor_id: HMON_LEFT,
        is_visible: true,
        is_iconic: false,
        is_zoomed: true,
        is_foreground: true,
        is_own_process: false,
        cloaked: 0,
        class_name: "CabinetWClass",
        exe_name: "explorer.exe",
        style: WS_CAPTION.0 | WS_MAXIMIZE.0,
        ex_style: 0,
        raw_window_rect: Some((-1928, -8, 8, 1088)),
        frame_rect: left_mon,
        monitor_rect: left_mon,
        work_rect: left_work_unreserved,
        is_behind_desktop_or_wallpaper: false,
    };
    let modes_transient = classify_monitor_window_modes(&[transient_explorer], false, None, &[]);
    assert_eq!(
        modes_transient.get(&HMON_LEFT),
        Some(&MonitorWindowMode::Win11MaximizedOrBottomSnap)
    );

    // 2. Once `rcWork` deducts MenuBar (`work_top = 28 >= mon.top + 28 - 2`), regular Win+Up
    //    maximized stops at `ext.top = 28` (`Win11MaximizedOrBottomSnap`), whereas an F11 window
    //    covering `[-1920, 0, 0, 1080]` is 100% `BorderlessFullscreen` EVEN with `WS_CAPTION` + `IsZoomed`!
    assert!(is_true_fullscreen_window_on_monitor(
        false,
        left_mon,
        Some(left_mon),
        left_mon,
        left_work_reserved.1,
        28,
        true,
        WS_CAPTION.0 | WS_MAXIMIZE.0,
    ));
    let f11_from_maximized = MonitorWindowProbe {
        hwnd: 0x8004,
        monitor_id: HMON_LEFT,
        is_visible: true,
        is_iconic: false,
        is_zoomed: true,
        is_foreground: true,
        is_own_process: false,
        cloaked: 0,
        class_name: "Chrome_WidgetWin_1",
        exe_name: "chrome.exe",
        style: WS_CAPTION.0 | WS_MAXIMIZE.0,
        ex_style: 0,
        raw_window_rect: Some(left_mon),
        frame_rect: left_mon,
        monitor_rect: left_mon,
        work_rect: left_work_reserved,
        is_behind_desktop_or_wallpaper: false,
    };
    let modes_f11 = classify_monitor_window_modes(&[f11_from_maximized], false, None, &[]);
    assert_eq!(
        modes_f11.get(&HMON_LEFT),
        Some(&MonitorWindowMode::BorderlessFullscreen)
    );

    let normal_max_reserved = MonitorWindowProbe {
        hwnd: 0x8005,
        monitor_id: HMON_LEFT,
        is_visible: true,
        is_iconic: false,
        is_zoomed: true,
        is_foreground: true,
        is_own_process: false,
        cloaked: 0,
        class_name: "CabinetWClass",
        exe_name: "explorer.exe",
        style: WS_CAPTION.0 | WS_MAXIMIZE.0,
        ex_style: 0,
        raw_window_rect: Some((-1928, 20, 8, 1088)),
        frame_rect: left_work_reserved,
        monitor_rect: left_mon,
        work_rect: left_work_reserved,
        is_behind_desktop_or_wallpaper: false,
    };
    let modes_max = classify_monitor_window_modes(&[normal_max_reserved], false, None, &[]);
    assert_eq!(
        modes_max.get(&HMON_LEFT),
        Some(&MonitorWindowMode::Win11MaximizedOrBottomSnap)
    );

    // 3. Borderless game/player (`WS_POPUP`) covering monitor is always `BorderlessFullscreen`.
    assert!(is_true_fullscreen_window_on_monitor(
        false,
        left_mon,
        Some(left_mon),
        left_mon,
        left_work_unreserved.1,
        28,
        false,
        WS_POPUP.0,
    ));

    // 4. Per-monitor ABM_QUERYPOS forced `bar_rect` restore + ABN_POSCHANGED short-circuit +
    //    ZoomedPlacementOnceGuard `<= 1` cap:
    let bar_rect = RECT {
        left: -1920,
        top: 0,
        right: 0,
        bottom: 28,
    };
    let mut setpos_rc = RECT::default();
    let _ = apply_abm_query_and_setpos_with(
        HWND(0x9001 as *mut c_void),
        WM_MENUBAR_APPBAR_CALLBACK,
        bar_rect,
        |abd| abd.rc = RECT::default(),
        |abd| setpos_rc = abd.rc,
    );
    assert_eq!(setpos_rc, bar_rect);

    let mut abn = AbnPosChangedGuard::default();
    assert_eq!(
        abn.decide(HMON_LEFT, 1, 28, 0, 28, false),
        AbnPosChangedDecision::ShortCircuitAlreadyAligned
    );

    let mut zoomed_guard = ZoomedPlacementOnceGuard::default();
    let mut calls = 0usize;
    let cand = PreExistingZoomedCandidate {
        hwnd: 0x9002,
        topology_epoch: 1,
        was_zoomed_before_setup: true,
        is_zoomed: true,
        is_true_fullscreen: false,
        ext_top: 0,
        mon_top: 0,
        menubar_px: 28,
    };
    for _ in 0..100 {
        let _ = realign_preexisting_zoomed_window_once_with(&mut zoomed_guard, cand, |_| {
            calls += 1;
        });
    }
    assert_eq!(calls, 1);

    assert!(!is_spi_action_allowed_for_hwnd_broadcast(SPI_SETWORKAREA.0));
    assert!(is_spi_action_allowed_for_hwnd_broadcast(SPI_SETANIMATION.0));
}

#[test]
fn startup_one_shot_aligns_preexisting_maximized_and_top_overlapping_floating_windows_without_touching_fullscreen()
{
    let primary_mon = RECT {
        left: 0,
        top: 0,
        right: 2560,
        bottom: 1440,
    };
    let primary_work = RECT {
        left: 0,
        top: 42,
        right: 2560,
        bottom: 1440,
    };
    let left_mon = RECT {
        left: -1920,
        top: 0,
        right: 0,
        bottom: 1080,
    };
    let left_work = RECT {
        left: -1920,
        top: 28,
        right: 0,
        bottom: 1080,
    };
    let lower_mon = RECT {
        left: 0,
        top: 1440,
        right: 1920,
        bottom: 2520,
    };
    let lower_work = RECT {
        left: 0,
        top: 1468,
        right: 1920,
        bottom: 2520,
    };

    // 1. Pre-existing classic DWM maximized window on Left Secondary (`raw` has 8px border overhang)
    //    aligns to exact `left_work` with DWM border compensation so visible `ext.top == 28`.
    let left_max = compute_preexisting_startup_align_action(
        true,
        false,
        WS_CAPTION.0 | WS_THICKFRAME.0 | WS_MAXIMIZE.0,
        0,
        RECT {
            left: -1928,
            top: -8,
            right: 8,
            bottom: 1088,
        },
        left_mon,
        left_mon,
        left_work,
        28,
    );
    assert_eq!(
        left_max,
        PreExistingStartupAlignAction::RealignMaximized {
            target_raw_rect: RECT {
                left: -1928,
                top: 20,
                right: 8,
                bottom: 1088,
            },
            required_ext_top: 28,
        }
    );

    // 2. Pre-existing maximized WinUI 3 / UWP / custom-titlebar window on stacked Bottom Secondary
    //    (`raw.top == 1440` with NO `-8px` border overhang, `WS_CAPTION | WS_THICKFRAME | WS_MAXIMIZE`,
    //    `pre_setup_work_top == 1440`) is NOT misclassified as TrueFullscreen and aligns to `1468`.
    assert!(!is_preexisting_zoomed_true_fullscreen_after_workarea_setup(
        false,
        (0, 1440, 1920, 2520),
        Some((0, 1440, 1920, 2520)),
        (0, 1440, 1920, 2520),
        1440,
        28,
        true,
        WS_CAPTION.0 | WS_THICKFRAME.0 | WS_MAXIMIZE.0,
    ));
    let lower_uwp_max = compute_preexisting_startup_align_action(
        true,
        false,
        WS_CAPTION.0 | WS_THICKFRAME.0 | WS_MAXIMIZE.0,
        0,
        lower_mon,
        lower_mon,
        lower_mon,
        lower_work,
        28,
    );
    assert_eq!(
        lower_uwp_max,
        PreExistingStartupAlignAction::RealignMaximized {
            target_raw_rect: lower_work,
            required_ext_top: 1468,
        }
    );

    // 3. Pre-existing floating window sitting at `y = 0` on Primary (`menubar_px = 42`):
    //    shifted cleanly down by `dy = 42` with original width & height preserved (`resize_height = false`).
    let primary_floating = compute_preexisting_startup_align_action(
        false,
        false,
        WS_CAPTION.0 | WS_THICKFRAME.0,
        0,
        RECT {
            left: 193,
            top: 0,
            right: 1207,
            bottom: 707,
        },
        RECT {
            left: 200,
            top: 0,
            right: 1200,
            bottom: 700,
        },
        primary_mon,
        primary_work,
        42,
    );
    assert_eq!(
        primary_floating,
        PreExistingStartupAlignAction::ShiftFloatingBelowMenuBar {
            target_raw_rect: RECT {
                left: 193,
                top: 42,
                right: 1207,
                bottom: 749,
            },
            resize_height: false,
        }
    );

    // 4. Pre-existing `Win+Left` half-snapped resizable window on Left Secondary (`ext = [-1920, 0, -960, 1080]`):
    //    shifted down by `dy = 28` AND bottom clamped cleanly to `work_rect.bottom` (`resize_height = true`).
    let left_half_snap = compute_preexisting_startup_align_action(
        false,
        false,
        WS_CAPTION.0 | WS_THICKFRAME.0,
        0,
        RECT {
            left: -1927,
            top: 0,
            right: -953,
            bottom: 1087,
        },
        RECT {
            left: -1920,
            top: 0,
            right: -960,
            bottom: 1080,
        },
        left_mon,
        left_work,
        28,
    );
    assert_eq!(
        left_half_snap,
        PreExistingStartupAlignAction::ShiftFloatingBelowMenuBar {
            target_raw_rect: RECT {
                left: -1927,
                top: 28,
                right: -953,
                bottom: 1087,
            },
            resize_height: true,
        }
    );

    // 5. Fixed-size non-resizable window (`WS_CAPTION` without `WS_THICKFRAME`) touching `y = 1440`
    //    on Lower Secondary shifts down without squishing height (`resize_height = false`).
    let fixed_dialog = compute_preexisting_startup_align_action(
        false,
        false,
        WS_CAPTION.0,
        0,
        RECT {
            left: 300,
            top: 1440,
            right: 900,
            bottom: 2520,
        },
        RECT {
            left: 300,
            top: 1440,
            right: 900,
            bottom: 2520,
        },
        lower_mon,
        lower_work,
        28,
    );
    assert_eq!(
        fixed_dialog,
        PreExistingStartupAlignAction::ShiftFloatingBelowMenuBar {
            target_raw_rect: RECT {
                left: 300,
                top: 1468,
                right: 900,
                bottom: 2548,
            },
            resize_height: false,
        }
    );

    // 6. Tall window anchored on upper Primary whose bottom hangs onto Lower Secondary
    //    (`ext.top = 100 < 1440 - 16`) is skipped so we never yank cross-monitor windows.
    let upper_spilling_window = compute_preexisting_startup_align_action(
        false,
        false,
        WS_CAPTION.0 | WS_THICKFRAME.0,
        0,
        RECT {
            left: 100,
            top: 100,
            right: 900,
            bottom: 1700,
        },
        RECT {
            left: 100,
            top: 100,
            right: 900,
            bottom: 1700,
        },
        lower_mon,
        lower_work,
        28,
    );
    assert_eq!(upper_spilling_window, PreExistingStartupAlignAction::Skip);

    // 7. Genuine TrueFullscreen (F11 / WS_POPUP / D3D), already-clear windows, toolbars,
    //    captionless popups, and tiny widgets MUST all return `Skip` (`0` mutations).
    assert_eq!(
        compute_preexisting_startup_align_action(
            true,
            true,
            WS_CAPTION.0 | WS_MAXIMIZE.0,
            0,
            left_mon,
            left_mon,
            left_mon,
            left_work,
            28,
        ),
        PreExistingStartupAlignAction::Skip
    );
    assert_eq!(
        compute_preexisting_startup_align_action(
            false,
            false,
            WS_CAPTION.0 | WS_THICKFRAME.0,
            0,
            RECT {
                left: 200,
                top: 42,
                right: 1200,
                bottom: 800,
            },
            RECT {
                left: 200,
                top: 42,
                right: 1200,
                bottom: 800,
            },
            primary_mon,
            primary_work,
            42,
        ),
        PreExistingStartupAlignAction::Skip
    );
    assert!(!is_preexisting_floating_overlap_candidate(
        false,
        false,
        WS_CAPTION.0,
        WS_EX_TOOLWINDOW.0,
        RECT {
            left: 0,
            top: 0,
            right: 400,
            bottom: 300,
        },
        primary_mon,
        42,
    ));
    assert!(!is_preexisting_floating_overlap_candidate(
        false,
        false,
        WS_CAPTION.0,
        WS_EX_NOACTIVATE.0,
        RECT {
            left: 0,
            top: 0,
            right: 400,
            bottom: 300,
        },
        primary_mon,
        42,
    ));
    assert!(!is_preexisting_floating_overlap_candidate(
        false,
        false,
        WS_CAPTION.0,
        WS_EX_TRANSPARENT.0,
        RECT {
            left: 0,
            top: 0,
            right: 400,
            bottom: 300,
        },
        primary_mon,
        42,
    ));
    assert!(!is_preexisting_floating_overlap_candidate(
        false,
        false,
        WS_POPUP.0,
        0,
        RECT {
            left: 0,
            top: 0,
            right: 400,
            bottom: 300,
        },
        primary_mon,
        42,
    ));
    assert!(!is_preexisting_floating_overlap_candidate(
        false,
        false,
        WS_CAPTION.0,
        0,
        RECT {
            left: 0,
            top: 0,
            right: 80,
            bottom: 40,
        },
        primary_mon,
        42,
    ));

    // 8. Pre-existing F11 / WS_POPUP fullscreen window BEFORE workarea setup stays TrueFullscreen.
    assert!(is_preexisting_zoomed_true_fullscreen_after_workarea_setup(
        false,
        (0, 1440, 1920, 2520),
        Some((0, 1440, 1920, 2520)),
        (0, 1440, 1920, 2520),
        1440,
        28,
        false,
        WS_POPUP.0,
    ));
    assert!(is_preexisting_zoomed_true_fullscreen_after_workarea_setup(
        true,
        (0, 1440, 1920, 2520),
        Some((0, 1440, 1920, 2520)),
        (0, 1440, 1920, 2520),
        1440,
        28,
        true,
        WS_CAPTION.0 | WS_THICKFRAME.0 | WS_MAXIMIZE.0,
    ));
}

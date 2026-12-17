//! Module 5.3 Targeted Unit Tests: Multi-Monitor MenuBar WorkArea Reservation,
//! Anti-Reset Drift Guard, Interior-Edge AppBar Safety, and Cached Maximized Window Clamp.
//!
//! Covers the real three-monitor reproduction topology:
//! - Right Primary:   `[0, 0, 2560, 1440]`     @ 150% DPI (144 DPI, scale 1.5)
//! - Left Secondary:  `[-1920, 0, 0, 1080]`    @ 100% DPI (96 DPI,  scale 1.0)
//! - Lower Secondary: `[0, 1440, 1920, 2520]`  @ 100% DPI (96 DPI,  scale 1.0)

use shell_win32::appbar::{
    DEFAULT_MENUBAR_HEIGHT_DIP, PreExistingStartupAlignAction, PreExistingZoomedCandidate,
    WorkAreaDriftStatus, WorkAreaReservationPolicy, ZoomedPlacementOnceGuard,
    compute_desired_workarea_for_monitor, compute_effective_workarea_for_monitor,
    compute_menubar_height_px_for_scale, compute_monitor_workarea_rect,
    compute_preexisting_startup_align_action, evaluate_workarea_drift_pure,
    is_appbar_monitor_fullscreen, is_menubar_workarea_established,
    is_preexisting_floating_overlap_candidate,
    is_preexisting_zoomed_true_fullscreen_after_workarea_setup,
    realign_preexisting_zoomed_window_once_with, set_appbar_fullscreen_monitors,
    set_menubar_workarea_established, should_enforce_policy_workarea,
    should_skip_drift_reconcile_for_fullscreen,
};
use shell_win32::dpi::DisplayDescriptor;
use shell_win32::explorer_guard::{
    DiscoveredTrayCandidate, TrayHideRestoreLedger, collect_explorer_tray_hwnds_pure,
    is_spi_action_allowed_for_hwnd_broadcast, restore_desktop_environment_now,
    restore_original_workarea,
};
use shell_win32::monitor_topology::MonitorTopology;
use shell_win32::window_tracker::{
    MonitorWindowMode, MonitorWindowProbe, classify_monitor_window_modes,
    is_transient_unreserved_maximized_window, is_true_fullscreen_window_on_monitor,
};
use windows::Win32::Foundation::RECT;
use windows::Win32::UI::WindowsAndMessaging::{
    SPI_SETANIMATION, SPI_SETWORKAREA, WS_CAPTION, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TRANSPARENT, WS_MAXIMIZE, WS_POPUP, WS_THICKFRAME,
};

const HMON_PRIMARY: isize = 0x1001;
const HMON_LEFT: isize = 0x2002;
const HMON_LOWER: isize = 0x3003;

static ESTABLISHED_STATE_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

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
    let policy_24 = WorkAreaReservationPolicy {
        menubar_height_dip: 24,
        ..WorkAreaReservationPolicy::default()
    };

    // 1. Exact spec scenario (`menubar_height_dip = 24`):
    //    - Right Primary @ 150%: top = 0 + (24 * 1.5) = 36,   left = 0,     right = 2560, bottom = 1440
    //    - Left Secondary @ 100%: top = 0 + 24 = 24,          left = -1920, right = 0,    bottom = 1080
    //    - Lower Secondary @ 100%: top = 1440 + 24 = 1464,    left = 0,     right = 1920, bottom = 2520
    let targets_24: Vec<_> = topo
        .monitors()
        .iter()
        .map(|m| {
            let (l, t, r, b) = m.metrics.monitor_rect_px();
            let mon_rc = RECT { left: l, top: t, right: r, bottom: b };
            let mb_px = compute_menubar_height_px_for_scale(24.0, m.metrics.scale);
            let desired = compute_desired_workarea_for_monitor(
                mon_rc,
                m.metrics.dpi,
                m.hmonitor,
                m.is_primary,
                &policy_24,
            );
            (m.hmonitor, mon_rc, mb_px, desired)
        })
        .collect();
    assert_eq!(targets_24.len(), 3);

    let (_, _, p_mb, p_work) = targets_24
        .iter()
        .copied()
        .find(|t| t.0 == HMON_PRIMARY)
        .expect("primary workarea target");
    assert_eq!(p_mb, 36);
    assert_eq!(
        p_work,
        RECT { left: 0, top: 36, right: 2560, bottom: 1440 }
    );

    let (_, _, l_mb, l_work) = targets_24
        .iter()
        .copied()
        .find(|t| t.0 == HMON_LEFT)
        .expect("left secondary workarea target");
    assert_eq!(l_mb, 24);
    assert_eq!(
        l_work,
        RECT { left: -1920, top: 24, right: 0, bottom: 1080 }
    );

    let (_, _, d_mb, d_work) = targets_24
        .iter()
        .copied()
        .find(|t| t.0 == HMON_LOWER)
        .expect("lower secondary workarea target");
    assert_eq!(d_mb, 24);
    assert_eq!(
        d_work,
        RECT { left: 0, top: 1464, right: 1920, bottom: 2520 }
    );

    // Every desired workarea must sit strictly inside its own rc_monitor (no cross-monitor bleed).
    for (_, mon_rc, mb_px, desired) in &targets_24 {
        assert_eq!(desired.left, mon_rc.left);
        assert_eq!(desired.right, mon_rc.right);
        assert_eq!(desired.bottom, mon_rc.bottom);
        assert_eq!(desired.top, mon_rc.top + mb_px);
        assert!(desired.top < desired.bottom);
    }

    // Cross-check `appbar::compute_monitor_workarea_rect` matches identically for all 3 displays.
    for (desc, expected) in [(primary, p_work), (left, l_work), (lower, d_work)] {
        let (l, t, r, b) = desc.metrics.monitor_rect_px();
        let via_appbar = compute_monitor_workarea_rect(
            RECT { left: l, top: t, right: r, bottom: b },
            24,
            desc.metrics.dpi,
        );
        assert_eq!(via_appbar, expected);
    }

    // 2. Default macOS MenuBar height (`DEFAULT_MENUBAR_HEIGHT_DIP = 28`) & `--keep-taskbar`:
    let def_pol = WorkAreaReservationPolicy {
        menubar_height_dip: DEFAULT_MENUBAR_HEIGHT_DIP,
        ..WorkAreaReservationPolicy::default()
    };
    let keep_pol = WorkAreaReservationPolicy {
        hide_native_taskbars: false,
        ..def_pol
    };
    let p28 = compute_effective_workarea_for_monitor(
        RECT { left: 0, top: 0, right: 2560, bottom: 1440 },
        144,
        HMON_PRIMARY,
        true,
        1440,
        &def_pol,
    );
    let p28_keep = compute_effective_workarea_for_monitor(
        RECT { left: 0, top: 0, right: 2560, bottom: 1440 },
        144,
        HMON_PRIMARY,
        true,
        1392,
        &keep_pol,
    );
    let l28 = compute_desired_workarea_for_monitor(
        RECT { left: -1920, top: 0, right: 0, bottom: 1080 },
        96,
        HMON_LEFT,
        false,
        &def_pol,
    );
    let d28 = compute_desired_workarea_for_monitor(
        RECT { left: 0, top: 1440, right: 1920, bottom: 2520 },
        96,
        HMON_LOWER,
        false,
        &def_pol,
    );
    assert_eq!(p28.top, 42);
    assert_eq!(p28.bottom, 1440);
    assert_eq!(p28_keep.top, 42);
    assert_eq!(p28_keep.bottom, 1392);
    assert_eq!(l28.left, -1920);
    assert_eq!(l28.top, 28);
    assert_eq!(d28.top, 1468);
}

#[test]
fn pure_kernel_spi_workarea_isolated_per_monitor_and_established_state_resets_on_restore() {
    let _serial = ESTABLISHED_STATE_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    struct ResetEstablishedGuard;
    impl Drop for ResetEstablishedGuard {
        fn drop(&mut self) {
            set_menubar_workarea_established(false);
        }
    }
    let _reset = ResetEstablishedGuard;

    let left_mon = RECT { left: -1920, top: 0, right: 0, bottom: 1080 };
    let lower_mon = RECT { left: 0, top: 1440, right: 1920, bottom: 2520 };
    let policy = WorkAreaReservationPolicy::default();

    let left_work = compute_effective_workarea_for_monitor(left_mon, 96, HMON_LEFT, false, 1080, &policy);
    let lower_work = compute_effective_workarea_for_monitor(lower_mon, 96, HMON_LOWER, false, 2520, &policy);
    assert_eq!(left_work, RECT { left: -1920, top: 28, right: 0, bottom: 1080 });
    assert_eq!(lower_work, RECT { left: 0, top: 1468, right: 1920, bottom: 2520 });

    set_menubar_workarea_established(true);
    assert!(is_menubar_workarea_established());
    let _ = restore_original_workarea(false);
    assert!(!is_menubar_workarea_established());

    set_menubar_workarea_established(true);
    assert!(is_menubar_workarea_established());
    let _ = restore_desktop_environment_now();
    assert!(!is_menubar_workarea_established());
}

#[test]
fn workarea_drift_detection_self_excitation_suppression_and_zero_runtime_window_mutation() {
    let (_, primary_base, left_base, lower_base) = build_three_monitor_topology();
    let policy = WorkAreaReservationPolicy {
        menubar_height_dip: 24,
        ..WorkAreaReservationPolicy::default()
    };

    let mut primary = primary_base;
    primary.metrics = primary.metrics.with_work_rect(0, 36, 2560, 1440);
    let mut left = left_base;
    left.metrics = left.metrics.with_work_rect(-1920, 0, 0, 1080);
    let mut lower = lower_base;
    lower.metrics = lower.metrics.with_work_rect(0, 1440, 1920, 2520);
    let topo = MonitorTopology::from_descriptors(vec![primary, left, lower]);

    // 1. Drift evaluation detects top reset on left secondary without touching primary.
    let left_desired = compute_desired_workarea_for_monitor(
        RECT { left: -1920, top: 0, right: 0, bottom: 1080 },
        96,
        HMON_LEFT,
        false,
        &policy,
    );
    let left_current = RECT { left: -1920, top: 0, right: 0, bottom: 1080 };
    let left_drift = evaluate_workarea_drift_pure(left_current, left_desired, false, false);
    assert_eq!(
        left_drift,
        WorkAreaDriftStatus::TopResetBySystem {
            actual_top: 0,
            required_top: 24,
        }
    );
    assert!(left_drift.needs_reapply());

    // 2. Self-update suppression (`update_in_progress == true`) blocks self-excitation loop.
    let suppressed_drift = evaluate_workarea_drift_pure(left_current, left_desired, true, false);
    assert_eq!(suppressed_drift, WorkAreaDriftStatus::SuppressedSelfUpdate);
    assert!(!suppressed_drift.needs_reapply());

    // 3. Multi-monitor scan catches drifted secondary displays while respecting fullscreen fence.
    let scan = |fs_mons: &[isize]| -> Vec<isize> {
        topo.monitors()
            .iter()
            .filter_map(|m| {
                let (l, t, r, b) = m.metrics.monitor_rect_px();
                let mon_rc = RECT { left: l, top: t, right: r, bottom: b };
                let (wl, wt, wr, wb) = m.metrics.work_rect_px;
                let cur = RECT { left: wl, top: wt, right: wr, bottom: wb };
                let des = compute_desired_workarea_for_monitor(
                    mon_rc,
                    m.metrics.dpi,
                    m.hmonitor,
                    m.is_primary,
                    &policy,
                );
                let is_fs = fs_mons.contains(&m.hmonitor);
                evaluate_workarea_drift_pure(cur, des, false, is_fs)
                    .needs_reapply()
                    .then_some(m.hmonitor)
            })
            .collect()
    };
    assert_eq!(scan(&[]), vec![HMON_LEFT, HMON_LOWER]);
    assert_eq!(scan(&[HMON_LOWER]), vec![HMON_LEFT]);

    // 4. Keep-taskbar policy enforcement and fullscreen skip matrix.
    let keep_pol = WorkAreaReservationPolicy {
        hide_native_taskbars: false,
        reserve_top_menubar: true,
        ..policy
    };
    assert!(should_enforce_policy_workarea(&keep_pol));
    assert!(!should_skip_drift_reconcile_for_fullscreen(false, false, false));
    assert!(should_skip_drift_reconcile_for_fullscreen(true, false, false));
    set_appbar_fullscreen_monitors(&[HMON_LOWER]);
    assert!(is_appbar_monitor_fullscreen(HMON_LOWER));
    set_appbar_fullscreen_monitors(&[]);

    // 5. Runtime background drift engine source invariant: zero external window mutations,
    //    zero SetWindowPlacement/SetWindowPos/ABM_NEW/HWND_BROADCAST calls, and zero backoff
    //    auto-rearm loops inside `appbar/engine.rs`.
    let engine_code: String = include_str!("../src/appbar/engine.rs")
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    for forbidden in [
        "SetWindowPlacement",
        "SetWindowPos",
        "SHAppBarMessage",
        "ABM_NEW",
        "HWND_BROADCAST",
        "refresh_maximized_windows",
        "backoff_ms.saturating_add",
    ] {
        assert!(
            !engine_code.contains(forbidden),
            "appbar/engine.rs must contain zero `{forbidden}` calls"
        );
    }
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
    let _serial = ESTABLISHED_STATE_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    set_menubar_workarea_established(false);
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
        owner_root_hwnd: 0,
        is_visible: true,
        is_iconic: false,
        is_zoomed: true,
        is_foreground: true,
        is_topmost: false,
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
        owner_root_hwnd: 0,
        is_visible: true,
        is_iconic: false,
        is_zoomed: true,
        is_foreground: true,
        is_topmost: false,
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
        owner_root_hwnd: 0,
        is_visible: true,
        is_iconic: false,
        is_zoomed: true,
        is_foreground: true,
        is_topmost: false,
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

    // 4. Pure-kernel drift short-circuit + ZoomedPlacementOnceGuard `<= 1` cap:
    let expected_work = RECT {
        left: -1920,
        top: 28,
        right: 0,
        bottom: 1080,
    };
    assert_eq!(
        evaluate_workarea_drift_pure(expected_work, expected_work, false, false),
        WorkAreaDriftStatus::Aligned
    );
    assert_eq!(
        evaluate_workarea_drift_pure(
            RECT { top: 0, ..expected_work },
            expected_work,
            false,
            true
        ),
        WorkAreaDriftStatus::SuppressedFullscreen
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

    // 2. Pre-existing maximized window with 8px DWM border overhang (`raw.top == 1432 <= 1440 - 4`)
    //    on stacked Bottom Secondary (`pre_setup_work_top == 1440`) is NOT misclassified as
    //    TrueFullscreen and aligns to `1468`, whereas an `F11` window (`raw == mon`) stays protected.
    assert!(!is_preexisting_zoomed_true_fullscreen_after_workarea_setup(
        false,
        (0, 1440, 1920, 2520),
        Some((-8, 1432, 1928, 2528)),
        (0, 1440, 1920, 2520),
        1440,
        28,
        true,
        WS_CAPTION.0 | WS_THICKFRAME.0 | WS_MAXIMIZE.0,
    ));
    assert!(is_preexisting_zoomed_true_fullscreen_after_workarea_setup(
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

#[test]
fn three_monitor_1080p_split_fence_and_drift_circuit_breaker_prevent_oscillation() {
    use shell_win32::{
        WORKAREA_CONTEST_BACKOFF_MS, WORKAREA_CONTEST_WINDOW_MS, WORKAREA_MAX_REPAIRS_PER_WINDOW,
        WorkAreaDriftCircuitBreaker, should_run_startup_align_for_monitor,
    };
    use windows::Win32::UI::WindowsAndMessaging::WS_THICKFRAME;

    // 1. Per-monitor startup alignment fence skips already-aligned 1080p monitor across later epochs
    //    so two non-IsZoomed left-right split windows are never re-squeezed.
    let mon_1080p = RECT {
        left: -1920,
        top: 0,
        right: 0,
        bottom: 1080,
    };
    assert!(should_run_startup_align_for_monitor(None, mon_1080p, 28));
    assert!(!should_run_startup_align_for_monitor(
        Some((mon_1080p, 28)),
        mon_1080p,
        28
    ));
    assert!(!should_run_startup_align_for_monitor(
        Some((mon_1080p, 42)),
        mon_1080p,
        28
    ));
    // Increased top inset (DPI change or re-enabled top reserve) or resolution change re-aligns once.
    assert!(should_run_startup_align_for_monitor(
        Some((mon_1080p, 28)),
        mon_1080p,
        35
    ));
    let mon_1080p_moved = RECT {
        left: 2560,
        top: 0,
        right: 4480,
        bottom: 1080,
    };
    assert!(should_run_startup_align_for_monitor(
        Some((mon_1080p, 28)),
        mon_1080p_moved,
        28
    ));

    // Verify 1080p left-right split half-screen non-IsZoomed windows overlap band detection on epoch 1 vs skip on epoch >= 2:
    let work_1080p = RECT {
        left: -1920,
        top: 28,
        right: 0,
        bottom: 1080,
    };
    let left_split_action = compute_preexisting_startup_align_action(
        false,
        false,
        WS_CAPTION.0 | WS_THICKFRAME.0,
        0,
        RECT {
            left: -1928,
            top: 0,
            right: -952,
            bottom: 1088,
        },
        RECT {
            left: -1920,
            top: 0,
            right: -960,
            bottom: 1080,
        },
        mon_1080p,
        work_1080p,
        28,
    );
    assert!(matches!(
        left_split_action,
        PreExistingStartupAlignAction::ShiftFloatingBelowMenuBar { .. }
    ));

    // 2. Contestation circuit breaker: allows WORKAREA_MAX_REPAIRS_PER_WINDOW (4) repairs in 4s
    //    window on contested 1080p monitor, then trips 8s backoff with exact `remaining_backoff_ms`
    //    while keeping 4K primary and 2K secondary unaffected.
    let mut breaker = WorkAreaDriftCircuitBreaker::default();
    let desired_4k = RECT {
        left: 0,
        top: 42,
        right: 3840,
        bottom: 2160,
    };
    let desired_1080p = work_1080p;
    let desired_2k = RECT {
        left: 3840,
        top: 35,
        right: 6400,
        bottom: 1440,
    };

    assert_eq!(WORKAREA_MAX_REPAIRS_PER_WINDOW, 4);
    assert_eq!(WORKAREA_CONTEST_BACKOFF_MS, 8_000);
    for step in 0..WORKAREA_MAX_REPAIRS_PER_WINDOW {
        let t = 1_000 + u64::from(step) * 400;
        assert!(breaker.allow_drift_repair(HMON_LEFT, desired_1080p, t));
        assert_eq!(breaker.remaining_backoff_ms(HMON_LEFT, t), 0);
    }
    // 5th contested reset inside WORKAREA_CONTEST_WINDOW_MS trips 8s backoff!
    assert!(!breaker.allow_drift_repair(HMON_LEFT, desired_1080p, 2_600));
    assert_eq!(breaker.remaining_backoff_ms(HMON_LEFT, 2_600), WORKAREA_CONTEST_BACKOFF_MS);
    assert!(!breaker.allow_drift_repair(HMON_LEFT, desired_1080p, 10_000));
    assert_eq!(breaker.remaining_backoff_ms(HMON_LEFT, 10_000), 600);
    // Uncontested monitors are completely independent.
    assert!(breaker.allow_drift_repair(HMON_PRIMARY, desired_4k, 2_600));
    assert!(breaker.allow_drift_repair(HMON_LOWER, desired_2k, 2_600));

    // Expires cleanly after WORKAREA_CONTEST_BACKOFF_MS + WORKAREA_CONTEST_WINDOW_MS, or immediately on reset_monitor.
    let expired_t = 2_600 + WORKAREA_CONTEST_BACKOFF_MS + WORKAREA_CONTEST_WINDOW_MS + 1;
    assert_eq!(breaker.remaining_backoff_ms(HMON_LEFT, expired_t), 0);
    for step in 0..WORKAREA_MAX_REPAIRS_PER_WINDOW {
        assert!(breaker.allow_drift_repair(HMON_LEFT, desired_1080p, expired_t + u64::from(step) * 300));
    }
    assert!(!breaker.allow_drift_repair(
        HMON_LEFT,
        desired_1080p,
        expired_t + u64::from(WORKAREA_MAX_REPAIRS_PER_WINDOW) * 300
    ));
    breaker.reset_monitor(HMON_LEFT);
    assert_eq!(breaker.remaining_backoff_ms(HMON_LEFT, expired_t + 2_000), 0);
    assert!(breaker.allow_drift_repair(HMON_LEFT, desired_1080p, expired_t + 2_000));
}

#[test]
fn workarea_drift_repairs_freeze_during_active_screenshot_or_recording_yield() {
    use shell_win32::{
        is_active_workarea_drifted_fast, is_screenshot_overlay_active_hint,
        set_active_screenshot_overlay_hwnd_hint, set_screenshot_overlay_active_hint,
    };

    struct YieldHintResetGuard;
    impl Drop for YieldHintResetGuard {
        fn drop(&mut self) {
            set_screenshot_overlay_active_hint(false);
            set_active_screenshot_overlay_hwnd_hint(0);
        }
    }
    let _reset = YieldHintResetGuard;

    let engine_code: String = include_str!("../src/appbar/engine.rs")
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        engine_code.contains("is_screenshot_overlay_active_hint()"),
        "appbar/engine.rs must gate drift probes and repairs on is_screenshot_overlay_active_hint()"
    );

    set_active_screenshot_overlay_hwnd_hint(0xDEAD_BEEF);
    set_screenshot_overlay_active_hint(true);
    assert!(is_screenshot_overlay_active_hint());
    assert!(!is_active_workarea_drifted_fast());
}

#[test]
fn intruding_zoomed_window_predicate_and_primary_abm_static_contracts_hold() {
    use shell_win32::is_zoomed_window_intruding_reserved_workarea;

    let reserved_top = RECT { left: 0, top: 42, right: 2560, bottom: 1440 };
    // Maximized window pushed up to y=0 into MenuBar by Explorer's TrayNotifyWnd SPI_SETWORKAREA:
    assert!(is_zoomed_window_intruding_reserved_workarea(
        RECT { left: 0, top: 0, right: 2560, bottom: 1440 },
        reserved_top,
    ));
    assert!(is_zoomed_window_intruding_reserved_workarea(
        RECT { left: 0, top: 39, right: 2560, bottom: 1440 },
        reserved_top,
    ));
    // Already-aligned maximized windows (including 2px DWM frame rounding tolerance) receive 0 touches:
    assert!(!is_zoomed_window_intruding_reserved_workarea(
        RECT { left: 0, top: 40, right: 2560, bottom: 1440 },
        reserved_top,
    ));
    assert!(!is_zoomed_window_intruding_reserved_workarea(
        reserved_top,
        reserved_top,
    ));

    // Bottom Dock reservation intrusion check:
    let reserved_both = RECT { left: 0, top: 42, right: 2560, bottom: 1332 };
    assert!(is_zoomed_window_intruding_reserved_workarea(
        RECT { left: 0, top: 42, right: 2560, bottom: 1440 },
        reserved_both,
    ));
    assert!(!is_zoomed_window_intruding_reserved_workarea(
        RECT { left: 0, top: 42, right: 2560, bottom: 1334 },
        reserved_both,
    ));

    let primary_abm_code: String = include_str!("../src/appbar/primary_abm.rs")
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!primary_abm_code.contains("HWND_BROADCAST"));
    assert!(!primary_abm_code.contains("ABE_BOTTOM"));
    assert!(primary_abm_code.contains("is_screenshot_overlay_active_hint()"));
    assert!(primary_abm_code.contains("is_effective_drag_active()"));
}

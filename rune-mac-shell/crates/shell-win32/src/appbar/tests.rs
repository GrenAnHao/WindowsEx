use super::*;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use windows::Win32::Foundation::RECT;
use windows::Win32::UI::WindowsAndMessaging::{WS_CAPTION, WS_THICKFRAME};

#[test]
fn top_menubar_workarea_geometry_scales_with_dpi_and_preserves_origins() {
    let r_100 = compute_top_appbar_rect(0, 0, 1920, 28, 96);
    assert_eq!(r_100.width(), 1920);
    assert_eq!(r_100.height(), 28);
    assert!((r_100.scale_factor() - 1.0).abs() < 1e-5);

    let r_150 = compute_top_appbar_rect(0, 0, 2560, 28, 144);
    assert_eq!(r_150.height(), 42);
    assert_eq!(compute_top_appbar_rect(0, 0, 1920, 28, 0).dpi, 96);

    let mon_offset = RECT {
        left: -3840,
        top: 100,
        right: 0,
        bottom: 2260,
    };
    let work_200 = compute_primary_workarea_rect(mon_offset, DEFAULT_MENUBAR_HEIGHT_DIP, 192);
    assert_eq!(work_200, RECT {
        left: -3840,
        top: 156,
        right: 0,
        bottom: 2260,
    });
}

#[test]
fn desired_and_keep_taskbar_workarea_policies_preserve_bottom_and_established_state() {
    let mon_pri = RECT { left: 0, top: 0, right: 2560, bottom: 1440 };
    let mon_sec = RECT { left: -1920, top: 0, right: 0, bottom: 1080 };

    let def_pol = WorkAreaReservationPolicy::default();
    let pri_def = compute_effective_workarea_for_monitor(mon_pri, 144, 1, true, 1440, &def_pol);
    assert_eq!(pri_def, RECT { left: 0, top: 42, right: 2560, bottom: 1440 });
    assert_eq!(
        compute_effective_workarea_for_monitor(mon_sec, 96, 2, false, 1080, &def_pol),
        RECT { left: -1920, top: 28, right: 0, bottom: 1080 }
    );

    // `--keep-taskbar` + `!reserve_bottom_dock` preserves native taskbar bottom (`1392`).
    let keep_pol = WorkAreaReservationPolicy {
        hide_native_taskbars: false,
        ..def_pol
    };
    assert!(should_enforce_policy_workarea(&keep_pol));
    let keep_rc = compute_effective_workarea_for_monitor(mon_pri, 144, 1, true, 1392, &keep_pol);
    assert_eq!(keep_rc, RECT { left: 0, top: 42, right: 2560, bottom: 1392 });

    // `reserve_top_menubar = false` releases top strip; `reserve_bottom_dock` only affects Dock display.
    let dock_pol = WorkAreaReservationPolicy {
        reserve_top_menubar: false,
        reserve_bottom_dock: true,
        dock_monitor_hmon: 1,
        dock_reserve_px: 108,
        ..def_pol
    };
    assert_eq!(
        compute_desired_workarea_for_monitor(mon_pri, 144, 1, true, &dock_pol),
        RECT { left: 0, top: 0, right: 2560, bottom: 1332 }
    );
    assert_eq!(
        compute_desired_workarea_for_monitor(mon_sec, 96, 2, false, &dock_pol),
        mon_sec
    );

    let _serial = crate::explorer_guard::tests::lock_test_state();
    set_menubar_workarea_established(false);
    assert!(!is_menubar_workarea_established());
    set_menubar_workarea_established(true);
    assert!(is_menubar_workarea_established());
    emergency_clear_menubar_workareas();
    assert!(!is_menubar_workarea_established());
}

#[test]
fn drift_evaluation_and_fullscreen_skip_cover_all_guard_cases() {
    let mon_rc = RECT { left: 0, top: 42, right: 2560, bottom: 1440 };
    assert_eq!(
        evaluate_workarea_drift_pure(mon_rc, mon_rc, false, false),
        WorkAreaDriftStatus::Aligned
    );
    assert_eq!(
        evaluate_workarea_drift_pure(RECT { top: 0, ..mon_rc }, mon_rc, true, false),
        WorkAreaDriftStatus::SuppressedSelfUpdate
    );
    assert_eq!(
        evaluate_workarea_drift_pure(RECT { top: 0, ..mon_rc }, mon_rc, false, true),
        WorkAreaDriftStatus::SuppressedFullscreen
    );
    assert_eq!(
        evaluate_workarea_drift_pure(RECT { top: 0, ..mon_rc }, mon_rc, false, false),
        WorkAreaDriftStatus::TopResetBySystem {
            actual_top: 0,
            required_top: 42,
        }
    );
    assert!(!should_skip_drift_reconcile_for_fullscreen(false, false, false));
    assert!(should_skip_drift_reconcile_for_fullscreen(true, false, false));
    assert!(should_skip_drift_reconcile_for_fullscreen(false, true, false));
    assert!(should_skip_drift_reconcile_for_fullscreen(false, false, true));
}

#[test]
fn zoomed_once_guard_enforces_epoch_watermark_and_unlocked_realign() {
    let _serial = crate::explorer_guard::tests::lock_test_state();
    let epoch = 0xDEAD_BEEF_0001_u64;
    let cand = PreExistingZoomedCandidate {
        hwnd: 0x7777_0001,
        topology_epoch: epoch,
        was_zoomed_before_setup: true,
        is_zoomed: true,
        is_true_fullscreen: false,
        ext_top: 0,
        mon_top: 0,
        menubar_px: 42,
    };

    let mut calls = 0usize;
    assert!(!claim_and_realign_zoomed_unlocked_with(cand, |_| {
        calls += 1;
        assert!(workarea_engine_state().try_lock().is_ok());
        let _ = is_appbar_monitor_fullscreen(0x1001);
        false
    }));
    for _ in 0..20 {
        assert!(!claim_and_realign_zoomed_unlocked_with(cand, |_| {
            calls += 1;
            true
        }));
    }
    assert_eq!(calls, 1);

    let mut guard = ZoomedPlacementOnceGuard::default();
    assert!(guard.try_claim(0x5501, 1));
    guard.prune_older_epochs(8);
    assert_eq!(guard.min_valid_epoch(), 8);
    assert!(!guard.try_claim(0x5501, 7));
    assert!(guard.try_claim(0x5501, 8));

    let base_epoch = 10_000_u64;
    {
        let mut st = workarea_engine_state().lock().unwrap_or_else(|e| e.into_inner());
        st.topology_epoch = base_epoch;
        st.active_setup_epoch = base_epoch;
        st.fullscreen_monitors.clear();
    }
    let aligned = Arc::new(Mutex::new(HashMap::<(isize, u64), usize>::new()));
    let aligned_w = Arc::clone(&aligned);
    let stop = Arc::new(AtomicBool::new(false));
    let stop_w = Arc::clone(&stop);
    let worker = thread::spawn(move || {
        for step in 0..40_u64 {
            let ep = base_epoch + (step / 5);
            let mut c = cand;
            c.hwnd = 0x8100 + (step % 3) as isize;
            c.topology_epoch = ep;
            let _ = claim_and_realign_zoomed_for_active_epoch_with(c, 0x2002, false, Some(&stop_w), |h| {
                let mut m = aligned_w.lock().unwrap_or_else(|e| e.into_inner());
                *m.entry((h, ep)).or_insert(0) += 1;
                true
            });
        }
    });
    for delta in 0..=8_u64 {
        let mut st = workarea_engine_state().lock().unwrap_or_else(|e| e.into_inner());
        st.topology_epoch = base_epoch + delta;
        st.active_setup_epoch = base_epoch + delta;
        st.zoomed_once.prune_older_epochs((base_epoch + delta).saturating_sub(2));
    }
    worker.join().expect("worker");
    for &count in aligned.lock().unwrap_or_else(|e| e.into_inner()).values() {
        assert!(count <= 1);
    }

    let blocked_calls = AtomicUsize::new(0);
    set_appbar_fullscreen_monitors(&[0x3003]);
    assert!(!claim_and_realign_zoomed_for_active_epoch_with(
        PreExistingZoomedCandidate { topology_epoch: base_epoch + 8, ..cand },
        0x3003,
        false,
        None,
        |_| {
            blocked_calls.fetch_add(1, Ordering::SeqCst);
            true
        }
    ));
    emergency_clear_menubar_workareas();
    assert!(is_workarea_setup_aborted(base_epoch + 8, false, None));
    assert_eq!(blocked_calls.load(Ordering::SeqCst), 0);

    let mut st = workarea_engine_state().lock().unwrap_or_else(|e| e.into_inner());
    st.topology_epoch = 0;
    st.active_setup_epoch = 0;
    st.zoomed_once = ZoomedPlacementOnceGuard::default();
}

#[test]
fn startup_align_action_computes_maximized_and_floating_offsets() {
    let mon = RECT { left: -1920, top: 0, right: 0, bottom: 1080 };
    let work = RECT { left: -1920, top: 28, right: 0, bottom: 1080 };
    let action = compute_preexisting_startup_align_action(
        true,
        false,
        WS_CAPTION.0 | WS_THICKFRAME.0,
        0,
        RECT { left: -1928, top: -8, right: 8, bottom: 1088 },
        mon,
        mon,
        work,
        28,
    );
    assert_eq!(
        action,
        PreExistingStartupAlignAction::RealignMaximized {
            target_raw_rect: RECT { left: -1928, top: 20, right: 8, bottom: 1088 },
            required_ext_top: 28,
        }
    );

    // Hot-plug epoch >= 2: even when global MENUBAR_WORKAREA_ESTABLISHED == true from epoch 1,
    // a pre-existing maximized window on an unreserved monitor (`pre_setup_work_top == mon.top`)
    // must NOT be misclassified as TrueFullscreen, while F11 (`raw == mon`) remains protected.
    let _serial = crate::explorer_guard::tests::lock_test_state();
    struct ResetEstablishedGuard;
    impl Drop for ResetEstablishedGuard {
        fn drop(&mut self) {
            set_menubar_workarea_established(false);
        }
    }
    let _reset = ResetEstablishedGuard;
    set_menubar_workarea_established(true);
    let mon_tuple = (-1920, 0, 0, 1080);
    assert!(!is_preexisting_zoomed_true_fullscreen_after_workarea_setup(
        false,
        mon_tuple,
        Some((-1928, -8, 8, 1088)),
        mon_tuple,
        0,
        28,
        true,
        WS_CAPTION.0 | WS_THICKFRAME.0,
    ));
    assert!(is_preexisting_zoomed_true_fullscreen_after_workarea_setup(
        false,
        mon_tuple,
        Some(mon_tuple),
        mon_tuple,
        0,
        28,
        true,
        WS_CAPTION.0 | WS_THICKFRAME.0,
    ));
}

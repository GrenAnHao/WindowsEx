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

#[test]
fn primary_abm_policy_and_explorer_restart_reregister_predicates_hold() {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::Shell::ABE_TOP;

    // Primary + reserve_top_menubar + live Explorer PID + no standalone proxy -> register ABM_NEW.
    assert!(should_use_primary_abm_appbar(true, true, Some(29_192), false));
    // Secondary monitors NEVER register ABM_NEW (avoids Explorer negative-origin / stacked reset bug).
    assert!(!should_use_primary_abm_appbar(false, true, Some(29_192), false));
    // Disabled top reservation, missing Explorer, or standalone proxy -> never register ABM_NEW.
    assert!(!should_use_primary_abm_appbar(true, false, Some(29_192), false));
    assert!(!should_use_primary_abm_appbar(true, true, None, false));
    assert!(!should_use_primary_abm_appbar(true, true, Some(29_192), true));

    // Re-registration checks: same HWND + same Explorer PID is a no-op (ignores synthetic TaskbarCreated).
    assert!(needs_primary_abm_reregister(false, 0x1234, 0x1234, Some(29_192), Some(29_192)));
    assert!(!needs_primary_abm_reregister(true, 0x1234, 0x1234, Some(29_192), Some(29_192)));
    assert!(needs_primary_abm_reregister(true, 0x1234, 0x1234, Some(29_192), Some(41_008)));
    assert!(needs_primary_abm_reregister(true, 0x1234, 0x5678, Some(29_192), Some(29_192)));
    assert!(needs_primary_abm_reregister(true, 0x1234, 0x1234, None, Some(29_192)));

    // ABM_QUERYPOS -> clamp abd.rc = bar_rect -> ABM_SETPOS handshake.
    let bar_rect = RECT { left: 0, top: 0, right: 2560, bottom: 42 };
    let mut observed_setpos_rc = RECT::default();
    let final_rc = apply_abm_query_and_setpos_with(
        HWND(0x509C8 as *mut _),
        WM_MENUBAR_APPBAR_CALLBACK,
        bar_rect,
        |abd| {
            assert_eq!(abd.uEdge, ABE_TOP);
            assert_eq!(abd.uCallbackMessage, WM_MENUBAR_APPBAR_CALLBACK);
            // Simulate Explorer transiently collapsing abd.rc during taskbar animation.
            abd.rc.bottom = 0;
        },
        |abd| {
            observed_setpos_rc = abd.rc;
        },
    );
    assert_eq!(observed_setpos_rc, bar_rect);
    assert_eq!(final_rc, bar_rect);
}

#[test]
fn workarea_drift_breaker_exponential_backoff_and_note_aligned_reset() {
    let mut breaker = WorkAreaDriftCircuitBreaker::default();
    let desired = RECT { left: 0, top: 42, right: 2560, bottom: 1600 };
    let hmon = 0x10001isize;

    // Trip 1: 4 repairs allowed inside 4000ms window, 5th trips 8000ms backoff.
    for t in [1_000u64, 1_100, 1_200, 1_300] {
        assert_eq!(breaker.allow_drift_repair_with_backoff(hmon, desired, t), (true, None));
    }
    assert_eq!(
        breaker.allow_drift_repair_with_backoff(hmon, desired, 1_400),
        (false, Some(WORKAREA_CONTEST_BACKOFF_MS))
    );
    // Repeated check while inside active backoff remains blocked silently.
    assert_eq!(breaker.allow_drift_repair_with_backoff(hmon, desired, 5_000), (false, None));

    // Trip 2 after 8000ms expires: escalates to 16000ms.
    for t in [9_500u64, 9_600, 9_700, 9_800] {
        assert_eq!(breaker.allow_drift_repair_with_backoff(hmon, desired, t), (true, None));
    }
    assert_eq!(
        breaker.allow_drift_repair_with_backoff(hmon, desired, 9_900),
        (false, Some(WORKAREA_CONTEST_BACKOFF_MS * 2))
    );

    // Trip 3 after 16000ms expires: escalates to 32000ms.
    for t in [26_000u64, 26_100, 26_200, 26_300] {
        assert_eq!(breaker.allow_drift_repair_with_backoff(hmon, desired, t), (true, None));
    }
    assert_eq!(
        breaker.allow_drift_repair_with_backoff(hmon, desired, 26_400),
        (false, Some(WORKAREA_CONTEST_BACKOFF_MS * 4))
    );

    // Observing clean alignment resets escalation back to base 8000ms.
    breaker.note_aligned(hmon);
    for t in [60_000u64, 60_100, 60_200, 60_300] {
        assert_eq!(breaker.allow_drift_repair_with_backoff(hmon, desired, t), (true, None));
    }
    assert_eq!(
        breaker.allow_drift_repair_with_backoff(hmon, desired, 60_400),
        (false, Some(WORKAREA_CONTEST_BACKOFF_MS))
    );

    // Sustained repeated trips cap at WORKAREA_CONTEST_MAX_BACKOFF_MS (300_000ms).
    let mut now = 69_000u64;
    let mut max_seen = 0u64;
    for _ in 0..8 {
        for i in 0..WORKAREA_MAX_REPAIRS_PER_WINDOW {
            assert_eq!(
                breaker.allow_drift_repair_with_backoff(hmon, desired, now + i as u64 * 10),
                (true, None)
            );
        }
        let (allowed, backoff) = breaker.allow_drift_repair_with_backoff(hmon, desired, now + 100);
        assert!(!allowed);
        let b = backoff.expect("expected trip backoff");
        max_seen = max_seen.max(b);
        now = now.saturating_add(100 + b + 10);
    }
    assert_eq!(max_seen, policy::WORKAREA_CONTEST_MAX_BACKOFF_MS);
}

#[test]
fn startup_align_and_breaker_and_trailing_debounce_prevent_144dpi_bounce() {
    // 1. 144 DPI aligned CabinetWClass (`DWMWA_EXTENDED_FRAME_BOUNDS.top == raw.top == 31`) skips;
    //    truly intruding (`-11`) computes compensated target raw rect `(2549, 31, 5013, 1301)`.
    let mon = RECT { left: 2560, top: 0, right: 5002, bottom: 1290 };
    let work = RECT { left: 2560, top: 42, right: 5002, bottom: 1290 };
    let aligned_raw = RECT { left: 2549, top: 31, right: 5013, bottom: 1301 };
    let aligned_ext = RECT { left: 2560, top: 31, right: 5002, bottom: 1290 };
    assert_eq!(
        compute_preexisting_startup_align_action(
            true,
            false,
            WS_CAPTION.0 | WS_THICKFRAME.0,
            0,
            aligned_raw,
            aligned_ext,
            mon,
            work,
            42,
        ),
        PreExistingStartupAlignAction::Skip
    );
    let intruding_raw = RECT { left: 2549, top: -11, right: 5013, bottom: 1301 };
    let intruding_ext = RECT { left: 2560, top: -11, right: 5002, bottom: 1290 };
    assert_eq!(
        compute_preexisting_startup_align_action(
            true,
            false,
            WS_CAPTION.0 | WS_THICKFRAME.0,
            0,
            intruding_raw,
            intruding_ext,
            mon,
            work,
            42,
        ),
        PreExistingStartupAlignAction::RealignMaximized {
            target_raw_rect: aligned_raw,
            required_ext_top: 42,
        }
    );

    // 2. 5s-spaced drift repairs (5s poller cadence) trip inside the 20s contestation window,
    //    and `trip_immediately` escalates on immediate read-back non-stick.
    assert_eq!(WORKAREA_CONTEST_WINDOW_MS, 20_000);
    let mut breaker = WorkAreaDriftCircuitBreaker::default();
    let hmon = 0x2_0001isize;
    for t in [1_000u64, 6_000, 11_000, 16_000] {
        assert_eq!(breaker.allow_drift_repair_with_backoff(hmon, work, t), (true, None));
    }
    assert_eq!(
        breaker.allow_drift_repair_with_backoff(hmon, work, 21_000),
        (false, Some(WORKAREA_CONTEST_BACKOFF_MS))
    );

    let mut imm = WorkAreaDriftCircuitBreaker::default();
    assert_eq!(imm.allow_drift_repair_with_backoff(hmon, work, 1_000), (true, None));
    assert_eq!(imm.trip_immediately(hmon, work, 1_000), Some(WORKAREA_CONTEST_BACKOFF_MS));
    assert_eq!(imm.remaining_backoff_ms(hmon, 5_000), 4_000);
    assert_eq!(imm.allow_drift_repair_with_backoff(hmon, work, 5_000), (false, None));
    assert_eq!(imm.allow_drift_repair_with_backoff(hmon, work, 9_000), (true, None));
    assert_eq!(imm.trip_immediately(hmon, work, 9_000), Some(WORKAREA_CONTEST_BACKOFF_MS * 2));

    // 3. Trailing-edge debounce extends within the 600ms coalesce cap and never pulls later deadlines earlier.
    let first = 1_000u64;
    let d1 = compute_trailing_drift_deadline_ms(1_000, first, 0, 160, 600);
    assert_eq!(d1, 1_160);
    let d2 = compute_trailing_drift_deadline_ms(1_120, first, d1, 160, 600);
    assert_eq!(d2, 1_280);
    let capped = compute_trailing_drift_deadline_ms(1_550, first, d2, 160, 600);
    assert_eq!(capped, 1_600);
    assert_eq!(compute_trailing_drift_deadline_ms(1_050, first, 1_500, 160, 600), 1_500);
}

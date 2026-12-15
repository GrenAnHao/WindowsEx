use super::*;

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::ABN_POSCHANGED;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, IsWindow, MSG, RegisterClassExW, SPI_SETWORKAREA, WM_CLOSE,
    WM_SETTINGCHANGE, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::w;

use crate::{Result, ShellWin32Error};

#[test]
fn compute_top_appbar_rect_scales_with_dpi() {
    let r_100 = compute_top_appbar_rect(0, 0, 1920, 28, 96);
    assert_eq!(r_100.width(), 1920);
    assert_eq!(r_100.height(), 28);
    assert!((r_100.scale_factor() - 1.0).abs() < 1e-5);

    let r_150 = compute_top_appbar_rect(0, 0, 2560, 28, 144);
    assert_eq!(r_150.height(), 42);
    assert!((r_150.scale_factor() - 1.5).abs() < 1e-5);

    let r_200 = compute_top_appbar_rect(100, 50, 3940, 28, 192);
    assert_eq!(r_200.left, 100);
    assert_eq!(r_200.top, 50);
    assert_eq!(r_200.bottom, 50 + 56);
    assert_eq!(r_200.height(), 56);
}

#[test]
fn compute_top_appbar_rect_handles_zero_dpi_safely() {
    let r = compute_top_appbar_rect(0, 0, 1920, 28, 0);
    assert_eq!(r.dpi, 96);
    assert_eq!(r.height(), 28);
}

#[test]
fn compute_primary_workarea_rect_reaches_monitor_bottom_never_pushed_up() {
    let mon_1080 = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };
    let work_100 = compute_primary_workarea_rect(mon_1080, DEFAULT_MENUBAR_HEIGHT_DIP, 96);
    assert_eq!(work_100.left, mon_1080.left);
    assert_eq!(work_100.top, mon_1080.top + 28);
    assert_eq!(work_100.right, mon_1080.right);
    assert_eq!(work_100.bottom, mon_1080.bottom);

    let mon_1440 = RECT {
        left: 0,
        top: 0,
        right: 2560,
        bottom: 1440,
    };
    let work_150 = compute_primary_workarea_rect(mon_1440, DEFAULT_MENUBAR_HEIGHT_DIP, 144);
    assert_eq!(work_150.top, 42);
    assert_eq!(work_150.bottom, mon_1440.bottom);

    let mon_offset_4k = RECT {
        left: -3840,
        top: 100,
        right: 0,
        bottom: 2260,
    };
    let work_200 = compute_primary_workarea_rect(mon_offset_4k, DEFAULT_MENUBAR_HEIGHT_DIP, 192);
    assert_eq!(work_200.left, -3840);
    assert_eq!(work_200.top, 156);
    assert_eq!(work_200.right, 0);
    assert_eq!(work_200.bottom, mon_offset_4k.bottom);
}

#[test]
fn abn_poschanged_guard_prevents_workarea_oscillation_loop() {
    let mon = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };
    let desired = compute_primary_workarea_rect(mon, DEFAULT_MENUBAR_HEIGHT_DIP, 96);
    let drifted = RECT {
        bottom: 1032,
        ..desired
    };

    // Same monitor + matching workarea -> NoOp (breaks self-triggered echo).
    assert_eq!(
        decide_abn_poschanged_action(
            Some((mon, 96)),
            (mon, 96),
            Some(desired),
            desired,
            Some(Duration::from_secs(5)),
        ),
        AbnAction::NoOp
    );

    // Same monitor + drifted workarea inside cooldown -> NoOp (breaks tight ping-pong).
    assert_eq!(
        decide_abn_poschanged_action(
            Some((mon, 96)),
            (mon, 96),
            Some(drifted),
            desired,
            Some(Duration::from_millis(50)),
        ),
        AbnAction::NoOp
    );

    // Same monitor + drifted workarea after cooldown -> EnforceWorkAreaOnly (never re-runs ABM_SETPOS).
    assert_eq!(
        decide_abn_poschanged_action(
            Some((mon, 96)),
            (mon, 96),
            Some(drifted),
            desired,
            Some(Duration::from_millis(600)),
        ),
        AbnAction::EnforceWorkAreaOnly
    );

    // Monitor resolution or DPI changed -> FullReposition.
    assert_eq!(
        decide_abn_poschanged_action(
            Some((mon, 96)),
            (mon, 144),
            Some(desired),
            desired,
            Some(Duration::from_millis(10)),
        ),
        AbnAction::FullReposition
    );
}

#[test]
fn appbar_wnd_proc_close_destroys_window_and_drops_state_without_leak() {
    let _gui_serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _explorer_serial = crate::explorer_guard::tests::lock_test_state();

    let hinst = unsafe { GetModuleHandleW(None).expect("GetModuleHandleW") };
    let class_name = w!("RuneMacShellAppBarStateDropTest");
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(appbar_wnd_proc),
        hInstance: hinst.into(),
        lpszClassName: class_name,
        ..Default::default()
    };
    unsafe {
        let _ = RegisterClassExW(&wc);
    }
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name,
            w!("AppBarStateDropTest"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .expect("CreateWindowExW(AppBarStateDropTest)")
    };

    let canary = Arc::new(());
    let canary_cb = Arc::clone(&canary);
    let state = Rc::new(AppBarWindowState {
        height_dip: 28,
        shared_rect: Arc::new(RwLock::new(AppBarRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 28,
            dpi: 96,
            height_dip: 28,
        })),
        shared_all_rects: Arc::new(RwLock::new(Vec::new())),
        shared_all_hwnds: Arc::new(RwLock::new(Vec::new())),
        on_change: Some(Arc::new(move |_| {
            let _ = &canary_cb;
        })),
        reposition_pending: Arc::new(AtomicBool::new(false)),
        registered: AtomicBool::new(false),
        in_apply: AtomicBool::new(false),
        applied: RefCell::new(AppBarAppliedState::default()),
        top_reset_burst: RefCell::new((None, 0)),
    });
    unsafe {
        store_appbar_state(hwnd, state);
    }
    assert_eq!(Arc::strong_count(&canary), 2);

    // Dispatch `WM_CLOSE` synchronously via `appbar_wnd_proc` (`registered == false`, so zero
    // live `SHAppBarMessage` calls) and verify `WM_NCDESTROY` frees `Box<AppBarWindowState>`.
    unsafe {
        let _ = appbar_wnd_proc(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
        let mut msg = MSG::default();
        while windows::Win32::UI::WindowsAndMessaging::PeekMessageW(
            &mut msg,
            None,
            0,
            0,
            windows::Win32::UI::WindowsAndMessaging::PM_REMOVE,
        )
        .as_bool()
        {}
    }
    assert!(!unsafe { IsWindow(Some(hwnd)) }.as_bool());
    assert_eq!(
        Arc::strong_count(&canary),
        1,
        "AppBarWindowState and its callback Arc must be freed when hwnd closes"
    );
}

#[test]
fn abm_new_failure_clears_userdata_before_destroy_and_drops_state_once() {
    use std::sync::atomic::{AtomicIsize, AtomicUsize};

    struct DropCanary {
        drops: Arc<AtomicUsize>,
        _payload: Box<[u8; 64]>,
    }
    impl Drop for DropCanary {
        fn drop(&mut self) {
            self.drops.fetch_add(1, Ordering::AcqRel);
        }
    }

    let _gui_serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _explorer_serial = crate::explorer_guard::tests::lock_test_state();

    // Case 1: Normal `SHAppBarMessage(ABM_NEW) == 0` failure path while `hwnd` is alive.
    let drops = Arc::new(AtomicUsize::new(0));
    let canary = DropCanary {
        drops: Arc::clone(&drops),
        _payload: Box::new([0xA5; 64]),
    };
    let on_change: Option<GeometryCallback> = Some(Arc::new(move |_| {
        let _ = &canary;
    }));
    let shared_rect = Arc::new(RwLock::new(AppBarRect {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
        dpi: 96,
        height_dip: 28,
    }));
    let reposition_pending = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::sync_channel::<Result<isize>>(1);
    let observed_hwnd = Arc::new(AtomicIsize::new(0));
    let observed_clone = Arc::clone(&observed_hwnd);

    let handle = thread::spawn(move || {
        run_appbar_thread_with_abm_new(
            28,
            shared_rect,
            on_change,
            reposition_pending,
            tx,
            move |abd| {
                let raw = abd.hWnd.0 as isize;
                observed_clone.store(raw, Ordering::Release);
                assert!(
                    crate::explorer_guard::tests::is_appbar_hwnd_registered(raw),
                    "hwnd must be registered in ExplorerGuard before ABM_NEW"
                );
                false
            },
        );
    });

    let res = rx.recv().expect("appbar error result channel");
    handle
        .join()
        .expect("appbar thread must not double-free or panic on ABM_NEW == 0");

    let raw = observed_hwnd.load(Ordering::Acquire);
    assert_ne!(raw, 0);
    match res {
        Err(ShellWin32Error::InvalidState(msg)) => {
            assert!(msg.contains("ABM_NEW"), "unexpected error message: {msg}");
        }
        other => panic!("expected InvalidState(ABM_NEW), got {other:?}"),
    }
    assert!(
        !unsafe { IsWindow(Some(HWND(raw as *mut c_void))) }.as_bool(),
        "failed ABM_NEW must destroy the host HWND"
    );
    assert!(
        !crate::explorer_guard::tests::is_appbar_hwnd_registered(raw),
        "failed ABM_NEW must unregister HWND from ExplorerGuard"
    );
    assert_eq!(
        drops.load(Ordering::Acquire),
        1,
        "AppBarWindowState must be dropped exactly once on ABM_NEW == 0"
    );

    // Case 2: Re-entrant `DestroyWindow(hwnd)` inside `ABM_NEW` returning `false` (so
    // `WM_NCDESTROY` already reclaimed `AppBarWindowState` before error cleanup ran).
    let drops_reentrant = Arc::new(AtomicUsize::new(0));
    let canary_reentrant = DropCanary {
        drops: Arc::clone(&drops_reentrant),
        _payload: Box::new([0x5A; 64]),
    };
    let on_change_reentrant: Option<GeometryCallback> = Some(Arc::new(move |_| {
        let _ = &canary_reentrant;
    }));
    let shared_rect_reentrant = Arc::new(RwLock::new(AppBarRect {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
        dpi: 96,
        height_dip: 28,
    }));
    let pending_reentrant = Arc::new(AtomicBool::new(false));
    let (tx2, rx2) = mpsc::sync_channel::<Result<isize>>(1);
    let observed_reentrant = Arc::new(AtomicIsize::new(0));
    let observed_reentrant_clone = Arc::clone(&observed_reentrant);

    let handle2 = thread::spawn(move || {
        run_appbar_thread_with_abm_new(
            28,
            shared_rect_reentrant,
            on_change_reentrant,
            pending_reentrant,
            tx2,
            move |abd| {
                observed_reentrant_clone.store(abd.hWnd.0 as isize, Ordering::Release);
                unsafe {
                    let _ = DestroyWindow(abd.hWnd);
                }
                false
            },
        );
    });

    let res2 = rx2.recv().expect("reentrant appbar error result channel");
    handle2
        .join()
        .expect("reentrant destroy during ABM_NEW(false) must not double-free");
    assert!(res2.is_err());
    let raw2 = observed_reentrant.load(Ordering::Acquire);
    assert!(!crate::explorer_guard::tests::is_appbar_hwnd_registered(raw2));
    assert_eq!(
        drops_reentrant.load(Ordering::Acquire),
        1,
        "AppBarWindowState must be dropped exactly once even if HWND died inside ABM_NEW(false)"
    );

    // Case 3: Re-entrant `DestroyWindow(hwnd)` (and `GWLP_USERDATA` clear while `hwnd` stays
    // alive) inside `ABM_NEW` returning `true` MUST roll back via `ABM_REMOVE` and drop once.
    let drops_dead_ok = Arc::new(AtomicUsize::new(0));
    let remove_calls_dead_ok = Arc::new(AtomicUsize::new(0));
    let canary_dead_ok = DropCanary {
        drops: Arc::clone(&drops_dead_ok),
        _payload: Box::new([0x3C; 64]),
    };
    let on_change_dead_ok: Option<GeometryCallback> = Some(Arc::new(move |_| {
        let _ = &canary_dead_ok;
    }));
    let shared_rect_dead_ok = Arc::new(RwLock::new(AppBarRect {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
        dpi: 96,
        height_dip: 28,
    }));
    let pending_dead_ok = Arc::new(AtomicBool::new(false));
    let (tx3, rx3) = mpsc::sync_channel::<Result<isize>>(1);
    let observed_dead_ok = Arc::new(AtomicIsize::new(0));
    let observed_dead_ok_clone = Arc::clone(&observed_dead_ok);
    let remove_calls_dead_ok_clone = Arc::clone(&remove_calls_dead_ok);

    let handle3 = thread::spawn(move || {
        run_appbar_thread_with_abm_ops(
            28,
            shared_rect_dead_ok,
            on_change_dead_ok,
            pending_dead_ok,
            tx3,
            move |abd| {
                observed_dead_ok_clone.store(abd.hWnd.0 as isize, Ordering::Release);
                unsafe {
                    let _ = DestroyWindow(abd.hWnd);
                }
                true
            },
            move |_abd| {
                remove_calls_dead_ok_clone.fetch_add(1, Ordering::AcqRel);
            },
        );
    });

    let res3 = rx3.recv().expect("dead-hwnd ABM_NEW(true) error channel");
    handle3
        .join()
        .expect("dead-hwnd ABM_NEW(true) must fail cleanly without UAF or double-free");
    assert!(res3.is_err());
    let raw3 = observed_dead_ok.load(Ordering::Acquire);
    assert!(!crate::explorer_guard::tests::is_appbar_hwnd_registered(raw3));
    assert_eq!(
        remove_calls_dead_ok.load(Ordering::Acquire),
        1,
        "ABM_NEW returning true before error exit must roll back registration via ABM_REMOVE"
    );
    assert_eq!(
        drops_dead_ok.load(Ordering::Acquire),
        1,
        "AppBarWindowState must be dropped exactly once when HWND died inside ABM_NEW(true)"
    );

    let drops_cleared_ok = Arc::new(AtomicUsize::new(0));
    let remove_calls_cleared_ok = Arc::new(AtomicUsize::new(0));
    let canary_cleared_ok = DropCanary {
        drops: Arc::clone(&drops_cleared_ok),
        _payload: Box::new([0x99; 64]),
    };
    let on_change_cleared_ok: Option<GeometryCallback> = Some(Arc::new(move |_| {
        let _ = &canary_cleared_ok;
    }));
    let shared_rect_cleared_ok = Arc::new(RwLock::new(AppBarRect {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
        dpi: 96,
        height_dip: 28,
    }));
    let pending_cleared_ok = Arc::new(AtomicBool::new(false));
    let (tx3b, rx3b) = mpsc::sync_channel::<Result<isize>>(1);
    let observed_cleared_ok = Arc::new(AtomicIsize::new(0));
    let observed_cleared_ok_clone = Arc::clone(&observed_cleared_ok);
    let remove_calls_cleared_ok_clone = Arc::clone(&remove_calls_cleared_ok);

    let handle3b = thread::spawn(move || {
        run_appbar_thread_with_abm_ops(
            28,
            shared_rect_cleared_ok,
            on_change_cleared_ok,
            pending_cleared_ok,
            tx3b,
            move |abd| {
                observed_cleared_ok_clone.store(abd.hWnd.0 as isize, Ordering::Release);
                let _ = unsafe { take_appbar_state(abd.hWnd) };
                true
            },
            move |_abd| {
                remove_calls_cleared_ok_clone.fetch_add(1, Ordering::AcqRel);
            },
        );
    });
    assert!(rx3b.recv().expect("cleared-userdata ABM_NEW(true) error channel").is_err());
    handle3b.join().expect("cleared-userdata ABM_NEW(true) join");
    let raw3b = observed_cleared_ok.load(Ordering::Acquire);
    assert!(!unsafe { IsWindow(Some(HWND(raw3b as *mut c_void))) }.as_bool());
    assert!(!crate::explorer_guard::tests::is_appbar_hwnd_registered(raw3b));
    assert_eq!(remove_calls_cleared_ok.load(Ordering::Acquire), 1);
    assert_eq!(drops_cleared_ok.load(Ordering::Acquire), 1);

    // Case 4: Null / bogus dead HWND and live HWND with `GWLP_USERDATA == 0` boundaries.
    unsafe {
        destroy_appbar_hwnd_and_reclaim_state(HWND::default());
        destroy_appbar_hwnd_and_reclaim_state(HWND(0x7FFF_CAFE as *mut c_void));
    }
    let hinst = unsafe { GetModuleHandleW(None).expect("GetModuleHandleW") };
    let empty_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("RuneMacShellAppBarHost"),
            w!("EmptyUserDataAppBarTest"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .expect("CreateWindowExW(EmptyUserDataAppBarTest)")
    };
    unsafe {
        destroy_appbar_hwnd_and_reclaim_state(empty_hwnd);
        let mut msg = MSG::default();
        while windows::Win32::UI::WindowsAndMessaging::PeekMessageW(
            &mut msg,
            None,
            0,
            0,
            windows::Win32::UI::WindowsAndMessaging::PM_REMOVE,
        )
        .as_bool()
        {}
    }
    assert!(!unsafe { IsWindow(Some(empty_hwnd)) }.as_bool());

    // Case 5: 40-cycle soak of `ABM_NEW == 0` error cleanup verifying every host HWND is
    // destroyed, unregistered from `ExplorerGuard`, and drops `AppBarWindowState` 1-for-1.
    let soak_drops = Arc::new(AtomicUsize::new(0));
    for cycle in 0..40usize {
        let canary = DropCanary {
            drops: Arc::clone(&soak_drops),
            _payload: Box::new([0x7E; 64]),
        };
        let cb: Option<GeometryCallback> = Some(Arc::new(move |_| {
            let _ = &canary;
        }));
        let rect = Arc::new(RwLock::new(AppBarRect {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
            dpi: 96,
            height_dip: 28,
        }));
        let pending = Arc::new(AtomicBool::new(false));
        let (tx_i, rx_i) = mpsc::sync_channel::<Result<isize>>(1);
        let iter_hwnd = Arc::new(AtomicIsize::new(0));
        let iter_hwnd_out = Arc::clone(&iter_hwnd);
        run_appbar_thread_with_abm_new(28, rect, cb, pending, tx_i, move |abd| {
            iter_hwnd_out.store(abd.hWnd.0 as isize, Ordering::Release);
            false
        });
        unsafe {
            let mut msg = MSG::default();
            while windows::Win32::UI::WindowsAndMessaging::PeekMessageW(
                &mut msg,
                None,
                0,
                0,
                windows::Win32::UI::WindowsAndMessaging::PM_REMOVE,
            )
            .as_bool()
            {}
        }
        assert!(rx_i.recv().expect("soak error channel").is_err());
        let iter_raw = iter_hwnd.load(Ordering::Acquire);
        assert_ne!(iter_raw, 0);
        assert!(
            !unsafe { IsWindow(Some(HWND(iter_raw as *mut c_void))) }.as_bool(),
            "cycle {cycle}: host HWND must be destroyed on ABM_NEW == 0"
        );
        assert!(
            !crate::explorer_guard::tests::is_appbar_hwnd_registered(iter_raw),
            "cycle {cycle}: host HWND must be unregistered on ABM_NEW == 0"
        );
        assert_eq!(soak_drops.load(Ordering::Acquire), cycle + 1);
    }
}

#[test]
fn appbar_wnd_proc_survives_reentrant_close_and_callback_panic_without_uaf() {
    use std::sync::atomic::AtomicUsize;

    struct DropCanary(Arc<AtomicUsize>);
    impl Drop for DropCanary {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::AcqRel);
        }
    }

    let _gui_serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _explorer_serial = crate::explorer_guard::tests::lock_test_state();

    let class_name = w!("RuneMacShellAppBarHost");
    let hinst = unsafe { GetModuleHandleW(None).expect("GetModuleHandleW") };
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(appbar_wnd_proc),
        hInstance: hinst.into(),
        lpszClassName: class_name,
        ..Default::default()
    };
    unsafe {
        let _ = RegisterClassExW(&wc);
    }
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name,
            w!("AppBarReentrantAndPanicTest"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .expect("CreateWindowExW(AppBarReentrantAndPanicTest)")
    };

    let drops = Arc::new(AtomicUsize::new(0));
    let canary = DropCanary(Arc::clone(&drops));
    let panic_hits = Arc::new(AtomicUsize::new(0));
    let panic_hits_cb = Arc::clone(&panic_hits);
    let on_change: GeometryCallback = Arc::new(move |_| {
        let _ = &canary;
        panic_hits_cb.fetch_add(1, Ordering::AcqRel);
        panic!("synthetic appbar callback panic across FFI");
    });

    // 1. Panicking callback MUST be caught before crossing `extern "system" fn`.
    invoke_appbar_callback(
        &on_change,
        AppBarRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 28,
            dpi: 96,
            height_dip: 28,
        },
    );
    assert_eq!(panic_hits.load(Ordering::Acquire), 1);

    let state = Rc::new(AppBarWindowState {
        height_dip: 28,
        shared_rect: Arc::new(RwLock::new(AppBarRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 28,
            dpi: 96,
            height_dip: 28,
        })),
        shared_all_rects: Arc::new(RwLock::new(Vec::new())),
        shared_all_hwnds: Arc::new(RwLock::new(Vec::new())),
        on_change: Some(on_change),
        reposition_pending: Arc::new(AtomicBool::new(true)),
        // `registered = false` avoids mutating the host's live desktop AppBar table while
        // still exercising stack-borrowed `Rc` survival across synchronous `WM_CLOSE`.
        registered: AtomicBool::new(false),
        in_apply: AtomicBool::new(false),
        applied: RefCell::new(AppBarAppliedState {
            last_applied_monitors: Vec::new(),
            last_applied_at: Some(Instant::now() - Duration::from_secs(10)),
        }),
        top_reset_burst: RefCell::new((None, 0)),
    });
    unsafe {
        store_appbar_state(hwnd, state);
    }

    // 2. Simulate an outer stack frame holding `borrow_appbar_state(hwnd)` while a re-entrant
    //    `WM_CLOSE` detaches `GWLP_USERDATA` and destroys `hwnd`, followed by re-entrant
    //    `WM_SETTINGCHANGE(SPI_SETWORKAREA)` / `WM_APPBAR_CALLBACK(ABN_POSCHANGED)`.
    let outer_borrow = unsafe { borrow_appbar_state(hwnd) }.expect("live appbar state");
    unsafe {
        let _ = appbar_wnd_proc(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
        assert!(
            borrow_appbar_state(hwnd).is_none(),
            "WM_CLOSE must clear GWLP_USERDATA immediately"
        );
        let _ = appbar_wnd_proc(
            hwnd,
            WM_SETTINGCHANGE,
            WPARAM(SPI_SETWORKAREA.0 as usize),
            LPARAM(0),
        );
        let _ = appbar_wnd_proc(
            hwnd,
            WM_APPBAR_CALLBACK,
            WPARAM(ABN_POSCHANGED as usize),
            LPARAM(0),
        );
        let mut msg = MSG::default();
        while windows::Win32::UI::WindowsAndMessaging::PeekMessageW(
            &mut msg,
            None,
            0,
            0,
            windows::Win32::UI::WindowsAndMessaging::PM_REMOVE,
        )
        .as_bool()
        {}
    }
    // State must NOT have been freed while `outer_borrow` is still alive on the stack!
    assert_eq!(drops.load(Ordering::Acquire), 0);
    assert_eq!(outer_borrow.height_dip, 28);
    drop(outer_borrow);
    assert_eq!(
        drops.load(Ordering::Acquire),
        1,
        "AppBarWindowState must drop exactly once after outer stack frame releases its Rc"
    );
}

#[test]
fn claim_and_realign_zoomed_unlocked_never_holds_registry_mutex_across_win32_placement() {
    let _explorer_serial = crate::explorer_guard::tests::lock_test_state();
    let epoch = 0xDEAD_BEEF_0001_u64;
    let stubborn_hwnd = 0x7777_0001_isize;
    let fullscreen_hwnd = 0x7777_0002_isize;

    let cand = PreExistingZoomedCandidate {
        hwnd: stubborn_hwnd,
        topology_epoch: epoch,
        was_zoomed_before_setup: true,
        is_zoomed: true,
        is_true_fullscreen: false,
        ext_top: 0,
        mon_top: 0,
        menubar_px: 42,
    };

    let mut callback_invocations = 0usize;
    let first = claim_and_realign_zoomed_unlocked_with(cand, |target| {
        callback_invocations += 1;
        assert_eq!(target, stubborn_hwnd);
        // `std::sync::Mutex` is non-reentrant: `try_lock().is_ok()` proves on this exact thread
        // that `menubar_appbar_registry()` was released BEFORE invoking external placement APIs!
        assert!(
            menubar_appbar_registry().try_lock().is_ok(),
            "menubar_appbar_registry mutex MUST NOT be held while calling GetWindowPlacement/SetWindowPlacement"
        );
        // Simulate re-entrant UI/callback query acquiring `menubar_appbar_registry()` safely.
        let _ = is_appbar_monitor_fullscreen(0x1001);
        // Simulate a stubborn/hung external window where `SetWindowPlacement` fails (`false`).
        false
    });
    assert!(!first);
    assert_eq!(callback_invocations, 1);

    // Even when placement failed (`false`), 100 subsequent attempts in the same epoch MUST
    // short-circuit with 0 callbacks (strict `<= 1` zero-loop guarantee).
    for _ in 0..100 {
        let again = claim_and_realign_zoomed_unlocked_with(cand, |_| {
            callback_invocations += 1;
            true
        });
        assert!(!again);
    }
    assert_eq!(callback_invocations, 1);

    // TrueFullscreen candidate MUST never claim or invoke placement (strictly 0 callbacks).
    let fs_cand = PreExistingZoomedCandidate {
        hwnd: fullscreen_hwnd,
        topology_epoch: epoch,
        was_zoomed_before_setup: true,
        is_zoomed: true,
        is_true_fullscreen: true,
        ext_top: 0,
        mon_top: 0,
        menubar_px: 42,
    };
    for _ in 0..50 {
        assert!(!claim_and_realign_zoomed_unlocked_with(fs_cand, |_| {
            panic!("TrueFullscreen window must NEVER invoke placement callback");
        }));
    }

    // Cleanup test epoch entry from singleton registry.
    menubar_appbar_registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .zoomed_once
        .touched
        .retain(|&(_, ep)| ep != epoch);
}

#[test]
fn zoomed_once_prune_watermark_and_concurrent_epoch_emergency_abort_fence() {
    use std::sync::atomic::AtomicUsize;

    let _explorer_serial = crate::explorer_guard::tests::lock_test_state();

    // 1. Pure `ZoomedPlacementOnceGuard`: pruning older epochs raises `min_valid_epoch`
    //    monotonically so evicted historical epochs can NEVER re-claim!
    let mut guard = ZoomedPlacementOnceGuard::default();
    assert!(guard.try_claim(0x5501, 1));
    assert!(!guard.try_claim(0x5501, 1));
    guard.prune_older_epochs(8);
    assert_eq!(guard.min_valid_epoch(), 8);
    assert!(!guard.was_claimed(0x5501, 1));
    for stale_ep in 0..8 {
        assert!(
            !guard.try_claim(0x5501, stale_ep),
            "pruned historical epoch {stale_ep} (< min_valid_epoch=8) must NEVER re-claim"
        );
        assert!(
            !guard.try_claim(0x5502, stale_ep),
            "even an unseen HWND on pruned historical epoch {stale_ep} must be rejected"
        );
    }
    assert!(guard.try_claim(0x5501, 8));
    assert!(!guard.try_claim(0x5501, 8));

    // 2. Concurrent cross-thread stress: background Step 4 worker running unlocked placement
    //    callbacks while UI thread hammers `WM_DISPLAYCHANGE` epoch transitions, `ABN_POSCHANGED`,
    //    fullscreen monitor updates, `stop_flag`, and `emergency_clear_menubar_appbars()`.
    let base_epoch = 10_000_u64;
    {
        let mut reg = menubar_appbar_registry()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        reg.topology_epoch = base_epoch;
        reg.active_setup_epoch = base_epoch;
        reg.fullscreen_monitors.clear();
        reg.abn_guard.reset_for_epoch(base_epoch);
    }

    let stop = Arc::new(AtomicBool::new(false));
    let aligned_per_epoch = Arc::new(Mutex::new(HashMap::<(isize, u64), usize>::new()));

    let aligned_worker = Arc::clone(&aligned_per_epoch);
    let stop_worker = Arc::clone(&stop);
    let worker = thread::spawn(move || {
        for step in 0..80_u64 {
            let ep = base_epoch + (step / 8);
            let hwnd = 0x8100_isize + ((step % 4) as isize);
            let cand = PreExistingZoomedCandidate {
                hwnd,
                topology_epoch: ep,
                was_zoomed_before_setup: true,
                is_zoomed: true,
                is_true_fullscreen: false,
                ext_top: 0,
                mon_top: 0,
                menubar_px: 28,
            };
            let _ = claim_and_realign_zoomed_for_active_epoch_with(
                cand,
                0x2002,
                false,
                Some(&stop_worker),
                |target| {
                    assert!(
                        menubar_appbar_registry().try_lock().is_ok(),
                        "registry mutex must not be held inside Step 4 placement callback"
                    );
                    let mut counts = aligned_worker.lock().unwrap_or_else(|e| e.into_inner());
                    *counts.entry((target, ep)).or_insert(0) += 1;
                    true
                },
            );
        }
    });

    let ui_churn = thread::spawn(move || {
        for delta in 0..=10_u64 {
            let next_ep = base_epoch + delta;
            {
                let mut reg = menubar_appbar_registry()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                reg.topology_epoch = next_ep;
                reg.active_setup_epoch = next_ep;
                reg.abn_guard.reset_for_epoch(next_ep);
                reg.zoomed_once
                    .prune_older_epochs(next_ep.saturating_sub(2));
            }
            if delta % 3 == 1 {
                set_appbar_fullscreen_monitors(&[0x2002]);
            } else {
                set_appbar_fullscreen_monitors(&[]);
            }
            handle_menubar_abn_poschanged(HWND(0xDEAD_0001 as *mut c_void));
        }
    });

    worker.join().expect("Step 4 worker thread");
    ui_churn.join().expect("UI churn thread");

    {
        let counts = aligned_per_epoch.lock().unwrap_or_else(|e| e.into_inner());
        for (&(hwnd, ep), &n) in counts.iter() {
            assert!(
                n <= 1,
                "hwnd=0x{hwnd:x} epoch={ep} aligned {n} times (must be <= 1)"
            );
        }
    }

    // 3. Fullscreen monitor, `stop_flag == true`, and `emergency_clear_menubar_appbars()`
    //    MUST each block Step 4 placement with 0 callbacks!
    let test_ep = base_epoch + 50;
    {
        let mut reg = menubar_appbar_registry()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        reg.topology_epoch = test_ep;
        reg.active_setup_epoch = test_ep;
        reg.fullscreen_monitors.clear();
        reg.fullscreen_monitors.insert(0x3003);
    }
    let blocked_calls = AtomicUsize::new(0);
    let base_cand = PreExistingZoomedCandidate {
        hwnd: 0x9901,
        topology_epoch: test_ep,
        was_zoomed_before_setup: true,
        is_zoomed: true,
        is_true_fullscreen: false,
        ext_top: 1440,
        mon_top: 1440,
        menubar_px: 28,
    };
    assert!(!claim_and_realign_zoomed_for_active_epoch_with(
        base_cand,
        0x3003,
        false,
        None,
        |_| {
            blocked_calls.fetch_add(1, Ordering::SeqCst);
            true
        }
    ));
    set_appbar_fullscreen_monitors(&[]);

    stop.store(true, Ordering::Release);
    assert!(!claim_and_realign_zoomed_for_active_epoch_with(
        base_cand,
        0x3003,
        false,
        Some(&stop),
        |_| {
            blocked_calls.fetch_add(1, Ordering::SeqCst);
            true
        }
    ));
    stop.store(false, Ordering::Release);

    emergency_clear_menubar_appbars();
    assert!(is_workarea_setup_aborted(test_ep, false, None));
    assert!(!claim_and_realign_zoomed_for_active_epoch_with(
        base_cand,
        0x3003,
        false,
        None,
        |_| {
            blocked_calls.fetch_add(1, Ordering::SeqCst);
            true
        }
    ));
    assert_eq!(blocked_calls.load(Ordering::SeqCst), 0);

    // Restore clean registry state for subsequent tests in the same test binary.
    {
        let mut reg = menubar_appbar_registry()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        reg.topology_epoch = 0;
        reg.active_setup_epoch = 0;
        reg.zoomed_once = ZoomedPlacementOnceGuard::default();
    }
}

#[test]
fn desired_workarea_policy_clears_bottom_when_dock_hidden_or_not_reserved_and_supports_top_toggle() {
    let mon_primary = RECT {
        left: 0,
        top: 0,
        right: 2560,
        bottom: 1440,
    };
    let mon_secondary = RECT {
        left: -1920,
        top: 0,
        right: 0,
        bottom: 1080,
    };

    // 1. Default policy: top MenuBar reserved, bottom = full monitor bottom (zero Dock claim).
    let def_pol = WorkAreaReservationPolicy::default();
    let pri_def = compute_desired_workarea_for_monitor(mon_primary, 144, 1, true, &def_pol);
    assert_eq!(pri_def.top, 42);
    assert_eq!(pri_def.bottom, 1440);
    let sec_def = compute_desired_workarea_for_monitor(mon_secondary, 96, 2, false, &def_pol);
    assert_eq!(sec_def.top, 28);
    assert_eq!(sec_def.bottom, 1080);

    // 2. Top disabled (`reserve_top_menubar = false`): windows expand to top edge `mon.top`.
    let no_top = WorkAreaReservationPolicy {
        reserve_top_menubar: false,
        ..def_pol
    };
    let pri_no_top = compute_desired_workarea_for_monitor(mon_primary, 144, 1, true, &no_top);
    assert_eq!(pri_no_top, mon_primary);

    // 3. Bottom Dock reserve enabled (`reserve_bottom_dock = true`): applies ONLY to active Dock monitor.
    let dock_res = WorkAreaReservationPolicy {
        reserve_top_menubar: true,
        menubar_height_dip: 28,
        reserve_bottom_dock: true,
        dock_monitor_hmon: 1,
        dock_reserve_px: 108,
        hide_native_taskbars: true,
    };
    let pri_dock = compute_desired_workarea_for_monitor(mon_primary, 144, 1, true, &dock_res);
    assert_eq!(pri_dock.top, 42);
    assert_eq!(pri_dock.bottom, 1440 - 108);
    let sec_dock = compute_desired_workarea_for_monitor(mon_secondary, 96, 2, false, &dock_res);
    assert_eq!(sec_dock.bottom, 1080);

    // 4. AbnPosChangedGuard::decide_with_workarea_rect catches residual 48px Explorer bottom reclaim
    //    even when `rcWork.top` is already aligned!
    let mut guard = AbnPosChangedGuard::default();
    let drifted_bottom = RECT {
        bottom: 1440 - 48,
        ..pri_def
    };
    assert_eq!(
        guard.decide_with_workarea_rect(1, 10, pri_def, pri_def, false, false),
        AbnPosChangedDecision::ShortCircuitAlreadyAligned
    );
    assert_eq!(
        guard.decide_with_workarea_rect(1, 10, drifted_bottom, pri_def, false, false),
        AbnPosChangedDecision::RetryOnce
    );
    // Subsequent call in same epoch caps at <= 1 retry.
    assert_eq!(
        guard.decide_with_workarea_rect(1, 10, drifted_bottom, pri_def, false, false),
        AbnPosChangedDecision::CappedMaxOncePerEpoch
    );
}

#[test]
fn should_skip_drift_reconcile_for_fullscreen_covers_all_truth_table_cases() {
    assert!(!should_skip_drift_reconcile_for_fullscreen(
        false, false, false
    ));
    for (appbar_fs, live_fs, fg_fs) in [
        (true, false, false),
        (false, true, false),
        (false, false, true),
        (true, true, false),
        (true, false, true),
        (false, true, true),
        (true, true, true),
    ] {
        assert!(
            should_skip_drift_reconcile_for_fullscreen(appbar_fs, live_fs, fg_fs),
            "expected fullscreen skip for ({appbar_fs}, {live_fs}, {fg_fs})"
        );
    }
}

#[test]
fn primary_abm_registration_remains_enabled_with_hidden_native_taskbars() {
    assert!(should_register_abm_appbar_for_monitor(true, true));
    assert!(should_register_abm_appbar_for_monitor(true, false));
    assert!(!should_register_abm_appbar_for_monitor(false, true));
    assert!(!should_register_abm_appbar_for_monitor(false, false));
}

#[test]
fn drift_policy_and_maximized_edge_fullscreen_distinction() {
    use windows::Win32::UI::WindowsAndMessaging::{WS_CAPTION, WS_THICKFRAME};

    let mon_rc = (0, 0, 2048, 1152);
    let mon_rect = RECT {
        left: mon_rc.0,
        top: mon_rc.1,
        right: mon_rc.2,
        bottom: mon_rc.3,
    };

    // Visible native taskbar preserves bottom OS claim while enforcing top MenuBar reserve.
    let unhidden_pol = WorkAreaReservationPolicy {
        reserve_top_menubar: true,
        menubar_height_dip: 28,
        reserve_bottom_dock: false,
        dock_monitor_hmon: 0,
        dock_reserve_px: 0,
        hide_native_taskbars: false,
    };
    assert!(should_enforce_policy_workarea(&unhidden_pol));
    let unhidden_expected = compute_expected_drift_workarea(mon_rect, 144, 1, true, 1104, &unhidden_pol);
    assert_eq!(unhidden_expected.top, 42);
    assert_eq!(unhidden_expected.bottom, 1104);

    // Maximized Edge (`WS_CAPTION | WS_THICKFRAME`, `IsZoomed`) under drifted `rcWork` must NOT
    // be misclassified as TrueFullscreen regardless of bottom claim (`1114`) or full screen (`1152`).
    let edge_style = WS_CAPTION.0 | WS_THICKFRAME.0;
    assert!(!crate::window_tracker::is_true_fullscreen_window_on_monitor(
        false,
        (0, 0, 2048, 1114),
        Some((0, 0, 2048, 1114)),
        mon_rc,
        0,
        42,
        true,
        edge_style,
    ));
    assert!(!crate::window_tracker::is_true_fullscreen_window_on_monitor(
        false,
        mon_rc,
        Some(mon_rc),
        mon_rc,
        0,
        42,
        true,
        edge_style,
    ));
    // Borderless `F11` (`style = 0`) OR post-reservation fullscreen (`work_top = 42`) IS fullscreen.
    assert!(crate::window_tracker::is_true_fullscreen_window_on_monitor(
        false,
        mon_rc,
        Some(mon_rc),
        mon_rc,
        0,
        42,
        true,
        0,
    ));
    assert!(crate::window_tracker::is_true_fullscreen_window_on_monitor(
        false,
        mon_rc,
        Some(mon_rc),
        mon_rc,
        42,
        42,
        true,
        edge_style,
    ));
}

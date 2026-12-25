use super::*;
use crate::backdrop::BackdropStyle;

#[test]
fn win11_version_predicates_and_live_query() {
    assert!(!is_os_version_win11_or_newer(OsVersion::new(10, 0, 0, 19_045)));
    assert!(!is_os_version_win11_22h2_or_newer(OsVersion::new(10, 0, 0, 19_045)));
    assert!(!is_os_version_win11_or_newer(OsVersion::new(10, 0, 1, 19_045)));
    assert!(!is_os_version_win11_or_newer(OsVersion::new(6, 3, 0, 26_100)));

    assert!(is_os_version_win11_or_newer(OsVersion::new(10, 0, 0, 22_000)));
    assert!(!is_os_version_win11_22h2_or_newer(OsVersion::new(10, 0, 0, 22_000)));

    assert!(is_os_version_win11_or_newer(OsVersion::new(10, 0, 0, 22_621)));
    assert!(is_os_version_win11_22h2_or_newer(OsVersion::new(10, 0, 0, 22_621)));

    assert!(is_os_version_win11_or_newer(OsVersion::new(10, 0, 0, 26_100)));
    assert!(is_os_version_win11_22h2_or_newer(OsVersion::new(10, 0, 0, 26_100)));

    assert!(is_os_version_win11_or_newer(OsVersion::new(11, 0, 0, 0)));
    assert!(is_os_version_win11_22h2_or_newer(OsVersion::new(11, 0, 0, 0)));

    let live = current_os_version();
    assert!(live.major >= 6 && live.build > 0, "unexpected live OsVersion: {live:?}");
    assert_eq!(is_win11_or_newer(), is_os_version_win11_or_newer(live));
    assert_eq!(
        is_win11_22h2_or_newer(),
        is_os_version_win11_22h2_or_newer(live)
    );
}

#[test]
fn invalid_hwnd_rejected_cleanly() {
    assert!(matches!(
        configure_shell_overlay_window(0),
        Err(CompositorError::InvalidHwnd(0))
    ));
    assert!(matches!(
        configure_menubar_overlay_window(0),
        Err(CompositorError::InvalidHwnd(0))
    ));
    assert!(matches!(
        configure_popover_window(0),
        Err(CompositorError::InvalidHwnd(0))
    ));
    assert!(matches!(
        configure_spotlight_window(0),
        Err(CompositorError::InvalidHwnd(0))
    ));
    assert!(matches!(
        configure_hud_overlay_window(0),
        Err(CompositorError::InvalidHwnd(0))
    ));
    assert!(matches!(
        position_window_px(0, 0, 0, 100, 28),
        Err(CompositorError::InvalidHwnd(0))
    ));
    assert!(matches!(
        set_shell_overlay_fullscreen_hidden(0, true, None, None),
        Err(CompositorError::InvalidHwnd(0))
    ));
    assert!(matches!(
        set_shell_overlay_fullscreen_hidden(0, false, None, None),
        Err(CompositorError::InvalidHwnd(0))
    ));
    assert_eq!(get_hwnd_dpi_scale(0), 1.0);
    assert_eq!(get_hwnd_dpi_scale(0x7fff_0001), 1.0);
}

#[test]
fn live_hwnd_menubar_and_spotlight_omit_layered_ex_style() {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WS_EX_NOREDIRECTIONBITMAP,
    };
    use windows_core::w;

    struct DestroyGuard(HWND);
    impl Drop for DestroyGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = DestroyWindow(self.0);
            }
        }
    }

    let hinstance = unsafe { GetModuleHandleW(None).expect("GetModuleHandleW") };

    // Start with WS_EX_LAYERED pre-set to verify explicit stripping while preserving
    // WS_EX_NOREDIRECTIONBITMAP.
    let menubar_hwnd = DestroyGuard(unsafe {
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_LAYERED | WS_EX_APPWINDOW,
            w!("STATIC"),
            w!("shell-compositor-test-menubar-no-layered"),
            WS_POPUP,
            0,
            0,
            1440,
            28,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .expect("CreateWindowExW menubar")
    });
    configure_menubar_overlay_window(menubar_hwnd.0.0 as isize)
        .expect("configure_menubar_overlay_window");

    let menubar_style = unsafe { GetWindowLongPtrW(menubar_hwnd.0, GWL_STYLE) } as u32;
    let menubar_ex = unsafe { GetWindowLongPtrW(menubar_hwnd.0, GWL_EXSTYLE) } as u32;
    assert_ne!(menubar_style & WS_POPUP.0, 0);
    assert_ne!(menubar_style & WS_VISIBLE.0, 0);
    assert_eq!(
        menubar_ex & WS_EX_LAYERED.0,
        0,
        "MenuBar must omit WS_EX_LAYERED"
    );
    assert_ne!(
        menubar_ex & WS_EX_NOREDIRECTIONBITMAP.0,
        0,
        "MenuBar must preserve WS_EX_NOREDIRECTIONBITMAP"
    );
    assert_ne!(menubar_ex & WS_EX_TOPMOST.0, 0);
    assert_ne!(menubar_ex & WS_EX_TOOLWINDOW.0, 0);
    assert_ne!(menubar_ex & WS_EX_NOACTIVATE.0, 0);
    assert_eq!(menubar_ex & WS_EX_TRANSPARENT.0, 0);
    assert_eq!(menubar_ex & WS_EX_APPWINDOW.0, 0);

    let spotlight_hwnd = DestroyGuard(unsafe {
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_LAYERED | WS_EX_APPWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("shell-compositor-test-spotlight-no-layered"),
            WS_POPUP | WS_VISIBLE,
            0,
            0,
            680,
            420,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .expect("CreateWindowExW spotlight")
    });
    configure_spotlight_window(spotlight_hwnd.0.0 as isize)
        .expect("configure_spotlight_window");

    let spotlight_style = unsafe { GetWindowLongPtrW(spotlight_hwnd.0, GWL_STYLE) } as u32;
    let spotlight_ex = unsafe { GetWindowLongPtrW(spotlight_hwnd.0, GWL_EXSTYLE) } as u32;
    assert_ne!(spotlight_style & WS_POPUP.0, 0);
    assert_eq!(spotlight_style & WS_VISIBLE.0, 0);
    assert_eq!(
        spotlight_ex & WS_EX_LAYERED.0,
        0,
        "Spotlight must omit WS_EX_LAYERED"
    );
    assert_ne!(
        spotlight_ex & WS_EX_NOREDIRECTIONBITMAP.0,
        0,
        "Spotlight must preserve WS_EX_NOREDIRECTIONBITMAP"
    );
    assert_ne!(spotlight_ex & WS_EX_TOPMOST.0, 0);
    assert_ne!(spotlight_ex & WS_EX_TOOLWINDOW.0, 0);
    assert_eq!(spotlight_ex & WS_EX_NOACTIVATE.0, 0);
    assert_eq!(spotlight_ex & WS_EX_TRANSPARENT.0, 0);
    assert_eq!(spotlight_ex & WS_EX_APPWINDOW.0, 0);
}

#[test]
fn live_hwnd_sync_window_dpi_scale_same_thread_ok_and_cross_thread_err() {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WS_EX_NOREDIRECTIONBITMAP,
    };
    use windows_core::w;

    let hwnd = unsafe {
        let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("shell-compositor-test-sync-dpi"),
            WS_POPUP,
            0,
            0,
            160,
            28,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .expect("CreateWindowExW")
    };
    let hwnd_raw = hwnd.0 as isize;
    configure_hud_overlay_window(hwnd_raw).expect("configure_hud_overlay_window");
    let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
    let ex = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    assert_ne!(style & WS_POPUP.0, 0);
    assert_eq!(style & WS_VISIBLE.0, 0);
    assert_ne!(ex & WS_EX_TOPMOST.0, 0);
    assert_ne!(ex & WS_EX_TOOLWINDOW.0, 0);
    assert_ne!(ex & WS_EX_NOACTIVATE.0, 0);
    assert_ne!(ex & WS_EX_TRANSPARENT.0, 0);
    assert_eq!(ex & WS_EX_APPWINDOW.0, 0);

    assert!(
        sync_window_dpi_scale(hwnd_raw, 96).is_ok(),
        "same-thread sync_window_dpi_scale must succeed"
    );
    let cross_res = std::thread::spawn(move || sync_window_dpi_scale(hwnd_raw, 96))
        .join()
        .expect("join thread");
    assert!(
        cross_res.is_err(),
        "cross-thread sync_window_dpi_scale must fail cleanly"
    );
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

#[test]
fn live_hwnd_shell_overlay_stays_topmost_over_raised_normal_window() {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, GW_HWNDNEXT, GetWindow, HWND_TOP,
        WS_EX_NOREDIRECTIONBITMAP, WS_OVERLAPPEDWINDOW,
    };
    use windows_core::w;

    let dock_hwnd = unsafe {
        let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("shell-compositor-test-topmost-dock"),
            WS_POPUP,
            100,
            700,
            600,
            80,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .expect("CreateWindowExW dock")
    };
    let normal_hwnd = unsafe {
        let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
        CreateWindowExW(
            WS_EX_APPWINDOW,
            w!("STATIC"),
            w!("shell-compositor-test-normal-window"),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            120,
            600,
            500,
            300,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .expect("CreateWindowExW normal")
    };

    configure_shell_overlay_window(dock_hwnd.0 as isize).expect("configure_shell_overlay_window");
    assert!(is_window_topmost(dock_hwnd.0 as isize));

    // Simulate user dragging/raising a normal window overlapping the Dock bounds.
    unsafe {
        SetWindowPos(
            normal_hwnd,
            Some(HWND_TOP),
            110,
            650,
            520,
            260,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        )
        .expect("raise normal window");
    }
    ensure_shell_overlay_topmost(dock_hwnd.0 as isize).expect("ensure_shell_overlay_topmost");
    assert!(is_window_topmost(dock_hwnd.0 as isize));

    // Walk the HWND_NEXT chain from `dock_hwnd` and confirm `normal_hwnd` is below it.
    let mut cur = dock_hwnd;
    let mut found_normal_below = false;
    for _ in 0..256 {
        cur = match unsafe { GetWindow(cur, GW_HWNDNEXT) } {
            Ok(next) => next,
            Err(_) => break,
        };
        if cur == normal_hwnd {
            found_normal_below = true;
            break;
        }
    }
    assert!(
        found_normal_below,
        "visible Dock shell overlay must remain above normal overlapping windows in Z-order"
    );

    unsafe {
        let _ = DestroyWindow(normal_hwnd);
        let _ = DestroyWindow(dock_hwnd);
    }
}

#[test]
fn live_hwnd_fullscreen_hide_and_restore_preserves_topmost_and_backdrop() {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HWND_NOTOPMOST, IsWindowVisible,
        WS_EX_NOREDIRECTIONBITMAP,
    };
    use windows_core::w;

    let hwnd = unsafe {
        let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("shell-compositor-test-fullscreen-hide"),
            WS_POPUP,
            0,
            0,
            1000,
            128,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .expect("CreateWindowExW")
    };
    let hwnd_raw = hwnd.0 as isize;

    configure_shell_overlay_window(hwnd_raw).expect("configure_shell_overlay_window");
    assert!(unsafe { IsWindowVisible(hwnd).as_bool() });
    assert_ne!(
        (unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32) & WS_EX_TOPMOST.0,
        0
    );

    let mut backdrop =
        HostBackdropController::attach_with_style(hwnd_raw, BackdropStyle::dock_and_menubar())
            .expect("HostBackdropController::attach_with_style");
    let region = BackdropRegion::new(220.0, 57.0, 560.0, 65.0, 15.0);
    backdrop
        .update_region(region, 1.5)
        .expect("initial update_region");
    assert!(backdrop.is_visible());
    assert!(backdrop.uses_squircle_clip());

    // 1. Entering fullscreen hides both the HWND and the HostBackdrop visual.
    set_shell_overlay_fullscreen_hidden(hwnd_raw, true, Some(&mut backdrop), None)
        .expect("fullscreen hide");
    assert!(
        unsafe { !IsWindowVisible(hwnd).as_bool() },
        "HWND must be hidden while fullscreen is active"
    );
    assert!(
        !backdrop.is_visible(),
        "HostBackdrop must be hidden while fullscreen is active"
    );

    // Simulate Z-order demotion while suspended so we verify restore re-asserts WS_EX_TOPMOST.
    unsafe {
        SetWindowPos(
            hwnd,
            Some(HWND_NOTOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
        .expect("demote HWND_NOTOPMOST");
        assert_eq!(
            (GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32) & WS_EX_TOPMOST.0,
            0
        );
    }

    // 2. Exiting fullscreen restores visibility, WS_EX_TOPMOST, and HostBackdrop squircle glass.
    set_shell_overlay_fullscreen_hidden(
        hwnd_raw,
        false,
        Some(&mut backdrop),
        Some((region, 1.5)),
    )
    .expect("fullscreen restore");
    assert!(
        unsafe { IsWindowVisible(hwnd).as_bool() },
        "HWND must be visible again after fullscreen exits"
    );
    assert_ne!(
        (unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32) & WS_EX_TOPMOST.0,
        0,
        "WS_EX_TOPMOST must be re-asserted after fullscreen exits"
    );
    assert!(
        backdrop.is_visible(),
        "HostBackdrop glass must immediately reappear after fullscreen exits"
    );
    assert!(backdrop.uses_squircle_clip());

    // 3. Restoring with `restore_region = None` (e.g., auto-hidden Dock wake-strip mode) shows
    //    HWND + WS_EX_TOPMOST while keeping HostBackdrop hidden until pill reveal.
    set_shell_overlay_fullscreen_hidden(hwnd_raw, true, Some(&mut backdrop), None)
        .expect("second fullscreen hide");
    assert!(!backdrop.is_visible());
    set_shell_overlay_fullscreen_hidden(hwnd_raw, false, Some(&mut backdrop), None)
        .expect("fullscreen restore without backdrop region");
    assert!(unsafe { IsWindowVisible(hwnd).as_bool() });
    assert_ne!(
        (unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32) & WS_EX_TOPMOST.0,
        0
    );
    assert!(!backdrop.is_visible());

    drop(backdrop);
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

#[test]
fn needs_topmost_raise_and_ensure_with_idempotent_zero_swp_guard() {
    use std::collections::HashMap;
    use std::sync::RwLock;
    use std::sync::atomic::AtomicUsize;

    #[derive(Clone, Copy)]
    struct FakeWin {
        valid: bool,
        pid: u32,
        ex_style: u32,
        visible: bool,
        cloaked: bool,
        prev: Option<isize>,
    }

    struct MockTopmostOps {
        self_pid: u32,
        windows: RwLock<HashMap<isize, FakeWin>>,
        set_topmost_calls: AtomicUsize,
        strip_calls: AtomicUsize,
    }

    impl MockTopmostOps {
        fn new(self_pid: u32) -> Self {
            Self {
                self_pid,
                windows: RwLock::new(HashMap::new()),
                set_topmost_calls: AtomicUsize::new(0),
                strip_calls: AtomicUsize::new(0),
            }
        }

        fn insert(&self, hwnd: isize, win: FakeWin) {
            self.windows.write().expect("lock").insert(hwnd, win);
        }
    }

    impl TopmostZOrderOps for MockTopmostOps {
        fn current_process_id(&self) -> u32 {
            self.self_pid
        }

        fn is_window(&self, hwnd: isize) -> bool {
            self.windows
                .read()
                .expect("lock")
                .get(&hwnd)
                .is_some_and(|w| w.valid)
        }

        fn window_ex_style(&self, hwnd: isize) -> u32 {
            self.windows
                .read()
                .expect("lock")
                .get(&hwnd)
                .map_or(0, |w| w.ex_style)
        }

        fn window_process_id(&self, hwnd: isize) -> u32 {
            self.windows
                .read()
                .expect("lock")
                .get(&hwnd)
                .map_or(0, |w| w.pid)
        }

        fn is_window_visible(&self, hwnd: isize) -> bool {
            self.windows
                .read()
                .expect("lock")
                .get(&hwnd)
                .is_some_and(|w| w.visible)
        }

        fn is_window_cloaked(&self, hwnd: isize) -> bool {
            self.windows
                .read()
                .expect("lock")
                .get(&hwnd)
                .is_some_and(|w| w.cloaked)
        }

        fn prev_z_order_window(&self, hwnd: isize) -> Option<isize> {
            self.windows
                .read()
                .expect("lock")
                .get(&hwnd)
                .and_then(|w| w.prev)
        }

        fn strip_stray_transparent_if_non_layered(&self, _hwnd: isize) {
            self.strip_calls.fetch_add(1, Ordering::Relaxed);
        }

        fn set_window_topmost(&self, hwnd: isize) -> Result<()> {
            self.set_topmost_calls.fetch_add(1, Ordering::Relaxed);
            let mut map = self.windows.write().expect("lock");
            if let Some(w) = map.get_mut(&hwnd) {
                w.ex_style |= WS_EX_TOPMOST_FLAG;
                // Simulates Win32 re-promoting `hwnd` above all non-topmost normal windows.
                w.prev = None;
            }
            Ok(())
        }
    }

    const SELF_PID: u32 = 4242;
    const EXT_PID: u32 = 9001;
    const SHELL_DOCK: isize = 0x1001;
    const OWN_POPOVER: isize = 0x1002;
    const EXT_TOPMOST: isize = 0x2001;
    const EXT_HIDDEN_IME: isize = 0x2002;
    const EXT_CLOAKED_START: isize = 0x2003;
    const STALE_DESTROYED: isize = 0x2004;
    const EXT_NORMAL_APP: isize = 0x3001;

    let ops = MockTopmostOps::new(SELF_PID);

    // Case 1: Above `SHELL_DOCK` sit only own-process overlays, external WS_EX_TOPMOST
    // overlays, invisible helpers, DWM-cloaked UWP/shell ZBID windows, and a stale handle.
    ops.insert(
        SHELL_DOCK,
        FakeWin {
            valid: true,
            pid: SELF_PID,
            ex_style: WS_EX_TOPMOST_FLAG,
            visible: true,
            cloaked: false,
            prev: Some(OWN_POPOVER),
        },
    );
    ops.insert(
        OWN_POPOVER,
        FakeWin {
            valid: true,
            pid: SELF_PID,
            ex_style: 0,
            visible: true,
            cloaked: false,
            prev: Some(EXT_TOPMOST),
        },
    );
    ops.insert(
        EXT_TOPMOST,
        FakeWin {
            valid: true,
            pid: EXT_PID,
            ex_style: WS_EX_TOPMOST_FLAG,
            visible: true,
            cloaked: false,
            prev: Some(EXT_HIDDEN_IME),
        },
    );
    ops.insert(
        EXT_HIDDEN_IME,
        FakeWin {
            valid: true,
            pid: EXT_PID,
            ex_style: 0,
            visible: false,
            cloaked: false,
            prev: Some(EXT_CLOAKED_START),
        },
    );
    ops.insert(
        EXT_CLOAKED_START,
        FakeWin {
            valid: true,
            pid: EXT_PID,
            ex_style: 0,
            visible: true,
            cloaked: true,
            prev: Some(STALE_DESTROYED),
        },
    );
    ops.insert(
        STALE_DESTROYED,
        FakeWin {
            valid: false,
            pid: EXT_PID,
            ex_style: 0,
            visible: true,
            cloaked: false,
            prev: None,
        },
    );

    assert!(
        !needs_topmost_raise_with(SHELL_DOCK, &ops),
        "only own-process, external topmost, hidden, cloaked, and invalid handles sit above Dock"
    );
    for _ in 0..10 {
        let raised =
            ensure_shell_overlay_topmost_with(SHELL_DOCK, &ops).expect("idempotent ensure");
        assert!(!raised);
    }
    assert_eq!(
        ops.set_topmost_calls.load(Ordering::Relaxed),
        0,
        "SetWindowPos(HWND_TOPMOST) call count must stay strictly 0 across focus/minimize bursts"
    );
    assert_eq!(ops.strip_calls.load(Ordering::Relaxed), 10);

    // Case 2: An external visible, uncloaked normal window climbs above `SHELL_DOCK`.
    ops.insert(
        EXT_NORMAL_APP,
        FakeWin {
            valid: true,
            pid: EXT_PID,
            ex_style: 0,
            visible: true,
            cloaked: false,
            prev: None,
        },
    );
    ops.windows
        .write()
        .expect("lock")
        .get_mut(&EXT_CLOAKED_START)
        .expect("cloaked")
        .prev = Some(EXT_NORMAL_APP);

    assert!(
        needs_topmost_raise_with(SHELL_DOCK, &ops),
        "visible uncloaked external normal window above Dock must trigger raise"
    );
    let raised =
        ensure_shell_overlay_topmost_with(SHELL_DOCK, &ops).expect("raise over external app");
    assert!(raised);
    assert_eq!(ops.set_topmost_calls.load(Ordering::Relaxed), 1);
    // Once raised, repeated checks are idempotent again (0 additional SetWindowPos calls).
    assert!(!needs_topmost_raise_with(SHELL_DOCK, &ops));
    assert!(!ensure_shell_overlay_topmost_with(SHELL_DOCK, &ops).expect("post-raise noop"));
    assert_eq!(ops.set_topmost_calls.load(Ordering::Relaxed), 1);

    // Case 3: `SHELL_DOCK` loses `WS_EX_TOPMOST` even with no window above it.
    ops.windows
        .write()
        .expect("lock")
        .get_mut(&SHELL_DOCK)
        .expect("dock")
        .ex_style = 0;
    assert!(
        needs_topmost_raise_with(SHELL_DOCK, &ops),
        "loss of WS_EX_TOPMOST on shell_hwnd must trigger raise"
    );
    let raised =
        ensure_shell_overlay_topmost_with(SHELL_DOCK, &ops).expect("restore lost topmost");
    assert!(raised);
    assert_eq!(ops.set_topmost_calls.load(Ordering::Relaxed), 2);
    assert!(!needs_topmost_raise_with(SHELL_DOCK, &ops));

    // Case 4: Cyclic `GW_HWNDPREV` chain (`SHELL_DOCK -> A -> B -> A`) terminates cleanly.
    ops.insert(
        0x4001,
        FakeWin {
            valid: true,
            pid: EXT_PID,
            ex_style: WS_EX_TOPMOST_FLAG,
            visible: true,
            cloaked: false,
            prev: Some(0x4002),
        },
    );
    ops.insert(
        0x4002,
        FakeWin {
            valid: true,
            pid: EXT_PID,
            ex_style: WS_EX_TOPMOST_FLAG,
            visible: true,
            cloaked: false,
            prev: Some(0x4001),
        },
    );
    ops.windows
        .write()
        .expect("lock")
        .get_mut(&SHELL_DOCK)
        .expect("dock")
        .prev = Some(0x4001);
    assert!(!needs_topmost_raise_with(SHELL_DOCK, &ops));

    // Case 5: Invalid or zero HWND returns false / InvalidHwnd with 0 raises.
    assert!(!needs_topmost_raise_with(0, &ops));
    assert!(!needs_topmost_raise_with(STALE_DESTROYED, &ops));
    assert!(matches!(
        ensure_shell_overlay_topmost_with(0, &ops),
        Err(CompositorError::InvalidHwnd(0))
    ));
    assert!(matches!(
        ensure_shell_overlay_topmost_with(STALE_DESTROYED, &ops),
        Err(CompositorError::InvalidHwnd(STALE_DESTROYED))
    ));
    assert_eq!(ops.set_topmost_calls.load(Ordering::Relaxed), 2);
}

#[test]
fn live_hwnd_needs_topmost_raise_idempotent_and_no_activate_styles_locked() {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HWND_NOTOPMOST, WS_EX_NOREDIRECTIONBITMAP,
    };
    use windows_core::w;

    struct DestroyGuard(HWND);
    impl Drop for DestroyGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = DestroyWindow(self.0);
            }
        }
    }

    let hinstance = unsafe { GetModuleHandleW(None).expect("GetModuleHandleW") };

    // Intentionally omit `WS_EX_NOACTIVATE` at creation to prove `configure_shell_overlay_window`
    // and `configure_menubar_overlay_window` enforce it.
    let dock = DestroyGuard(unsafe {
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_APPWINDOW,
            w!("STATIC"),
            w!("shell-compositor-test-dock-topmost-guard"),
            WS_POPUP,
            100,
            600,
            500,
            80,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .expect("CreateWindowExW dock")
    });
    let dock_raw = dock.0.0 as isize;
    configure_shell_overlay_window(dock_raw).expect("configure_shell_overlay_window");
    assert!(is_window_topmost(dock_raw));
    assert!(
        has_window_no_activate_ex_style(dock_raw),
        "Dock must carry WS_EX_NOACTIVATE"
    );

    // Already topmost with no visible external normal windows above -> 0 raises.
    assert!(!needs_topmost_raise(dock_raw));
    for _ in 0..5 {
        assert!(
            !ensure_shell_overlay_topmost_with(dock_raw, &Win32TopmostZOrderOps)
                .expect("idempotent live ensure"),
            "already-topmost Dock must skip SetWindowPos(HWND_TOPMOST)"
        );
    }

    // Demote Dock out of topmost band -> needs_topmost_raise == true -> single raise restores it.
    unsafe {
        SetWindowPos(
            dock.0,
            Some(HWND_NOTOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
        .expect("demote dock");
    }
    assert!(!is_window_topmost(dock_raw));
    assert!(needs_topmost_raise(dock_raw));
    assert!(
        ensure_shell_overlay_topmost_with(dock_raw, &Win32TopmostZOrderOps)
            .expect("restore demoted dock"),
        "demoted Dock must execute SetWindowPos(HWND_TOPMOST)"
    );
    assert!(is_window_topmost(dock_raw));
    assert!(!needs_topmost_raise(dock_raw));
    assert!(
        !ensure_shell_overlay_topmost_with(dock_raw, &Win32TopmostZOrderOps)
            .expect("subsequent call idempotent")
    );

    // Verify MenuBar also enforces WS_EX_NOACTIVATE and skips redundant raises.
    let menubar = DestroyGuard(unsafe {
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_APPWINDOW,
            w!("STATIC"),
            w!("shell-compositor-test-mb-topmost-guard"),
            WS_POPUP,
            0,
            0,
            800,
            28,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .expect("CreateWindowExW menubar")
    });
    let mb_raw = menubar.0.0 as isize;
    configure_menubar_overlay_window(mb_raw).expect("configure_menubar_overlay_window");
    assert!(is_window_topmost(mb_raw));
    assert!(
        has_window_no_activate_ex_style(mb_raw),
        "MenuBar must carry WS_EX_NOACTIVATE"
    );
    assert!(!needs_topmost_raise(mb_raw));
    ensure_menubar_overlay_topmost_interactive(mb_raw)
        .expect("ensure_menubar_overlay_topmost_interactive");
}

#[test]
fn live_hwnd_screenshot_yield_demotes_and_suppresses_topmost_raises() {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WS_EX_NOREDIRECTIONBITMAP,
    };
    use windows_core::w;

    struct YieldResetGuard;
    impl Drop for YieldResetGuard {
        fn drop(&mut self) {
            topmost_zorder::set_test_thread_screenshot_yield_override(None);
        }
    }
    struct DestroyGuard(HWND);
    impl Drop for DestroyGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = DestroyWindow(self.0);
            }
        }
    }

    let _yield_reset = YieldResetGuard;
    let hinstance = unsafe { GetModuleHandleW(None).expect("GetModuleHandleW") };
    let overlay = DestroyGuard(unsafe {
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("shell-compositor-test-screenshot-yield"),
            WS_POPUP,
            40,
            40,
            320,
            48,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .expect("CreateWindowExW overlay")
    });
    let hwnd = overlay.0.0 as isize;
    configure_shell_overlay_window(hwnd).expect("configure_shell_overlay_window");
    assert!(is_window_topmost(hwnd));

    topmost_zorder::set_test_thread_screenshot_yield_override(Some(true));
    assert!(is_shell_overlay_screenshot_yielded());
    yield_shell_overlay_below_screenshot(hwnd, None).expect("yield below screenshot");
    assert!(
        !is_window_topmost(hwnd),
        "demoted shell overlay must lose WS_EX_TOPMOST while screenshot yield is active"
    );

    // While screenshot yield is active, global topmost re-assertions must no-op cleanly.
    ensure_shell_overlay_topmost(hwnd).expect("suppressed ensure_shell_overlay_topmost");
    assert!(!is_window_topmost(hwnd));

    topmost_zorder::set_test_thread_screenshot_yield_override(None);
    assert!(!is_shell_overlay_screenshot_yielded());
    ensure_shell_overlay_topmost(hwnd).expect("restored ensure_shell_overlay_topmost");
    assert!(is_window_topmost(hwnd));
}

#[test]
fn cross_thread_set_window_pos_always_attaches_swp_asyncwindowpos() {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HWND_TOPMOST, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE,
        SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE,
    };
    use windows_core::w;

    struct DestroyGuard(HWND);
    impl Drop for DestroyGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = DestroyWindow(self.0);
            }
        }
    }

    let hinstance = unsafe { GetModuleHandleW(None).expect("GetModuleHandleW") };
    let own_win = DestroyGuard(unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("shell-compositor-test-own-win"),
            WS_POPUP,
            0,
            0,
            120,
            40,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .expect("CreateWindowExW own_win")
    });
    let base_flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER;

    // 1. Same-thread window with pseudo-HWND `HWND_TOPMOST` keeps synchronous flags.
    let same_thread_flags = with_async_swp_if_cross_thread(own_win.0, Some(HWND_TOPMOST), base_flags);
    assert_eq!(same_thread_flags.0 & SWP_ASYNCWINDOWPOS.0, 0);

    // 2. Cross-thread call touching `own_win` MUST attach `SWP_ASYNCWINDOWPOS`.
    let raw_hwnd = own_win.0.0 as isize;
    let cross_tid_flags = std::thread::spawn(move || {
        with_async_swp_if_cross_thread(HWND(raw_hwnd as *mut _), Some(HWND_TOPMOST), base_flags)
    })
    .join()
    .expect("spawn join");
    assert_ne!(cross_tid_flags.0 & SWP_ASYNCWINDOWPOS.0, 0);

    // 3. Same-thread window positioned relative to another thread's real HWND MUST attach `SWP_ASYNCWINDOWPOS`.
    let (tx, rx) = std::sync::mpsc::sync_channel::<isize>(1);
    let (done_tx, done_rx) = std::sync::mpsc::sync_channel::<()>(1);
    let helper = std::thread::spawn(move || {
        let hinst = unsafe { GetModuleHandleW(None).expect("GetModuleHandleW") };
        let peer_win = DestroyGuard(unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!("shell-compositor-test-peer-win"),
                WS_POPUP,
                0,
                0,
                80,
                40,
                None,
                None,
                Some(hinst.into()),
                None,
            )
            .expect("CreateWindowExW peer_win")
        });
        let _ = tx.send(peer_win.0.0 as isize);
        let _ = done_rx.recv();
    });
    let peer_raw = rx.recv().expect("peer hwnd");
    let cross_anchor_flags =
        with_async_swp_if_cross_thread(own_win.0, Some(HWND(peer_raw as *mut _)), base_flags);
    assert_ne!(cross_anchor_flags.0 & SWP_ASYNCWINDOWPOS.0, 0);
    let _ = done_tx.send(());
    helper.join().expect("helper join");
}

#[test]
fn set_window_excluded_from_peek_succeeds_on_live_hwnd_and_rejects_invalid() {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow};
    use windows_core::w;

    assert!(set_window_excluded_from_peek(0, true).is_err());

    let hwnd = unsafe {
        let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("shell-compositor-test-peek-exclusion"),
            WS_POPUP,
            0,
            0,
            64,
            64,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .expect("CreateWindowExW")
    };
    let raw = hwnd.0 as isize;
    set_window_excluded_from_peek(raw, true).expect("exclude from peek");
    set_window_excluded_from_peek(raw, false).expect("include in peek");
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

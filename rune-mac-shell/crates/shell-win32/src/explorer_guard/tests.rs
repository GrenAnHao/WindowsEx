use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::Accessibility::HWINEVENTHOOK;
use windows::Win32::UI::Input::KeyboardAndMouse::{MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN};
use windows::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, DispatchMessageW, EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_REORDER,
    EVENT_OBJECT_SHOW, IsWindowVisible, MSG, OBJID_WINDOW, PeekMessageW, SPI_SETWORKAREA, SW_SHOW,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetWindowPos, ShowWindow,
    TranslateMessage,
};
use windows::core::w;

use super::*;

static TEST_STATE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

pub(crate) fn lock_test_state() -> std::sync::MutexGuard<'static, ()> {
    TEST_STATE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn is_appbar_hwnd_registered(hwnd: isize) -> bool {
    let reg = registry().lock().unwrap_or_else(|e| e.into_inner());
    reg.registered_appbars.contains(&hwnd)
}

fn pump_test_window_msgs() {
    use windows::Win32::UI::WindowsAndMessaging::PM_REMOVE;
    let mut msg = MSG::default();
    unsafe {
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn create_test_topmost_dummy(title: windows::core::PCWSTR) -> HWND {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
    };
    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            w!("STATIC"),
            title,
            WS_POPUP,
            -32000,
            -32000,
            24,
            24,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .expect("CreateWindowExW test dummy")
    }
}

#[test]
fn emergency_restore_is_idempotent_and_drains_registry() {
    let _gui_serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _state_guard = TEST_STATE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    // Use sentinel non-window values (IsWindow returns false) so we never
    // disturb the user's live desktop during unit tests.
    register_hidden_hwnd(0x0000_0000);
    register_appbar_hwnd(0x0000_0000);

    // Register a bogus non-existent HWND value to verify registry tracking & drain.
    let fake_hwnd = 0x7FFF_1234isize;
    register_hidden_hwnd(fake_hwnd);
    register_hidden_hwnd(fake_hwnd); // deduplicated
    {
        let reg = registry().lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(
            reg.hidden_hwnds.iter().filter(|&&h| h == fake_hwnd).count(),
            1
        );
    }

    // First call drains everything cleanly.
    emergency_restore_all();
    {
        let reg = registry().lock().unwrap_or_else(|e| e.into_inner());
        assert!(reg.hidden_hwnds.is_empty());
        assert!(reg.registered_appbars.is_empty());
    }
    assert!(!is_appbar_hwnd_registered(fake_hwnd));

    // Calling again is completely idempotent and must not panic.
    emergency_restore_all();
    emergency_restore_all();
}

#[test]
fn panic_and_ctrlc_hooks_install_is_idempotent() {
    ExplorerGuard::install_panic_and_ctrlc_hooks();
    ExplorerGuard::install_panic_and_ctrlc_hooks();
}

#[test]
fn guard_options_defaults_are_safe() {
    let opts = ExplorerGuardOptions::default();
    assert!(opts.hide_taskbar);
    assert!(!opts.hide_desktop_icons);
    assert!(!opts.defer_taskbar_hide);
}

#[test]
fn zoomed_window_pos_rect_aligns_visible_frame_to_target_workarea() {
    let target_work = RECT {
        left: 0,
        top: 56,
        right: 3840,
        bottom: 2160,
    };

    // 1. Standard Win32 / Chromium WS_MAXIMIZE window with 8px invisible border insets.
    let win_rc = RECT {
        left: -8,
        top: 48,
        right: 3848,
        bottom: 2072,
    };
    let ext_rc = RECT {
        left: 0,
        top: 56,
        right: 3840,
        bottom: 2064,
    };
    let (x, y, w, h) = compute_zoomed_window_pos_rect(target_work, win_rc, Some(ext_rc));
    assert_eq!((x, y, w, h), (-8, 48, 3856, 2120));
    // Resulting visible bottom edge = y + h - inset_b = 48 + 2120 - 8 = 2160 == target_work.bottom!
    assert_eq!(y + h - 8, target_work.bottom);

    // 2. Borderless maximized window with zero invisible insets (ext == win).
    let (x0, y0, w0, h0) = compute_zoomed_window_pos_rect(target_work, ext_rc, Some(ext_rc));
    assert_eq!((x0, y0, w0, h0), (0, 56, 3840, 2104));

    // 3. Fallback when DWM extended frame is unavailable.
    let (xf, yf, wf, hf) = compute_zoomed_window_pos_rect(target_work, win_rc, None);
    assert_eq!((xf, yf, wf, hf), (0, 56, 3840, 2104));
}

#[test]
fn workarea_reentrancy_guard_blocks_nested_entry_and_resets_on_drop() {
    assert!(!is_workarea_update_in_progress());
    {
        let guard = WorkAreaReentrancyGuard::try_enter().expect("first enter must succeed");
        assert!(is_workarea_update_in_progress());
        assert!(
            WorkAreaReentrancyGuard::try_enter().is_none(),
            "re-entrant enter must be blocked"
        );
        drop(guard);
    }
    assert!(!is_workarea_update_in_progress());
}

#[test]
fn parse_hotkey_spec_valid_and_invalid_inputs() {
    let alt_space = parse_hotkey_spec("Alt+Space").expect("Alt+Space should parse");
    assert_eq!(alt_space.modifiers, MOD_ALT.0);
    assert_eq!(alt_space.vk, 0x20);
    assert_eq!(alt_space.label, "Alt+Space");

    let ctrl_space = parse_hotkey_spec("  ctrl + space ").expect("Ctrl+Space should parse");
    assert_eq!(ctrl_space.modifiers, MOD_CONTROL.0);
    assert_eq!(ctrl_space.vk, 0x20);
    assert_eq!(ctrl_space.label, "Ctrl+Space");

    let combo = parse_hotkey_spec("Ctrl+Alt+Shift+F12").expect("F12 combo should parse");
    assert_eq!(combo.modifiers, MOD_CONTROL.0 | MOD_ALT.0 | MOD_SHIFT.0);
    assert_eq!(combo.vk, 0x7B);
    assert_eq!(combo.label, "Ctrl+Alt+Shift+F12");

    let letter = parse_hotkey_spec("Win+k").expect("Win+K should parse");
    assert_eq!(letter.modifiers, MOD_WIN.0);
    assert_eq!(letter.vk, b'K' as u32);
    assert_eq!(letter.label, "Win+K");

    assert!(parse_hotkey_spec("").is_err());
    assert!(parse_hotkey_spec("Space").is_err()); // missing modifier
    assert!(parse_hotkey_spec("Ctrl+Alt").is_err()); // missing key
    assert!(parse_hotkey_spec("Ctrl+A+B").is_err()); // multiple keys
    assert!(parse_hotkey_spec("Ctrl+NotAKey").is_err());
}

#[test]
fn capture_original_workarea_is_idempotent_and_non_empty() {
    let first = capture_original_workarea_once().expect("SPI_GETWORKAREA should succeed");
    let second = capture_original_workarea_once().expect("cached workarea should return");
    assert_eq!(first, second);
    assert!(first.right > first.left);
    assert!(first.bottom > first.top);

    let live = query_primary_workarea().expect("query_primary_workarea should succeed");
    assert!(live.right > live.left);
    assert!(live.bottom > live.top);
}

#[test]
fn tracked_tray_hwnd_table_records_matches_and_clears_lock_free() {
    let _state_guard = TEST_STATE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    clear_tracked_tray_hwnds();
    assert!(!is_tracked_tray_hwnd(0));
    assert!(!is_tracked_tray_hwnd(0x1234));

    record_tracked_tray_hwnd(0);
    record_tracked_tray_hwnd(0x1234);
    record_tracked_tray_hwnd(0x1234);
    record_tracked_tray_hwnd(0x5678);

    assert!(is_tracked_tray_hwnd(0x1234));
    assert!(is_tracked_tray_hwnd(0x5678));
    assert!(!is_tracked_tray_hwnd(0x9ABC));

    clear_tracked_tray_hwnds();
    assert!(!is_tracked_tray_hwnd(0x1234));
    assert!(!is_tracked_tray_hwnd(0x5678));
}

#[test]
fn tray_keep_hidden_guard_auto_rehides_tracked_dummy_hwnd_and_releases_on_stop() {
    use std::time::{Duration, Instant};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, PM_REMOVE, WS_EX_TOOLWINDOW, WS_POPUP,
    };

    let _gui_serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _state_guard = TEST_STATE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    struct DummyGuardCleanup {
        hwnd: HWND,
        guard: Option<TaskbarKeepHiddenGuard>,
    }
    impl Drop for DummyGuardCleanup {
        fn drop(&mut self) {
            HID_SHELL_WINDOWS.store(false, Ordering::Release);
            if let Some(mut g) = self.guard.take() {
                g.stop();
            }
            clear_tracked_tray_hwnds();
            unregister_hidden_hwnd(self.hwnd.0 as isize);
            unsafe {
                if !self.hwnd.0.is_null() {
                    let _ = DestroyWindow(self.hwnd);
                }
            }
        }
    }

    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let dummy = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("STATIC"),
            w!("shell-win32-tray-keep-hidden-test"),
            WS_POPUP,
            -32000,
            -32000,
            16,
            16,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .expect("CreateWindowExW dummy window")
    };

    let mut cleanup = DummyGuardCleanup {
        hwnd: dummy,
        guard: None,
    };
    let dummy_raw = dummy.0 as isize;
    clear_tracked_tray_hwnds();
    record_tracked_tray_hwnd(dummy_raw);
    HID_SHELL_WINDOWS.store(true, Ordering::Release);

    // `skip_own_process = false` so this in-process dummy window receives the exact same
    // `SetWinEventHook` (`EVENT_OBJECT_SHOW` -> `ShowWindowAsync(SW_HIDE)`) pipeline without
    // touching the user's real `Shell_TrayWnd` (`run_startup_settle_timers = false`).
    let guard =
        TaskbarKeepHiddenGuard::start_internal(false, false).expect("start dummy tray guard");
    cleanup.guard = Some(guard);

    let pump_window_msgs = || {
        let mut msg = MSG::default();
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    };

    unsafe {
        let _ = ShowWindow(dummy, SW_SHOW);
    }
    let deadline = Instant::now() + Duration::from_millis(800);
    let mut hidden_by_guard = false;
    while Instant::now() < deadline {
        pump_window_msgs();
        if !unsafe { IsWindowVisible(dummy) }.as_bool() {
            hidden_by_guard = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        hidden_by_guard,
        "TaskbarKeepHiddenGuard must automatically re-hide a tracked window after SW_SHOW"
    );

    // Disarm & stop guard, then verify SW_SHOW remains visible without being re-hidden.
    HID_SHELL_WINDOWS.store(false, Ordering::Release);
    if let Some(mut g) = cleanup.guard.take() {
        g.stop();
    }
    clear_tracked_tray_hwnds();
    unregister_hidden_hwnd(dummy_raw);

    unsafe {
        let _ = ShowWindow(dummy, SW_SHOW);
    }
    let settle = Instant::now() + Duration::from_millis(80);
    while Instant::now() < settle {
        pump_window_msgs();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        unsafe { IsWindowVisible(dummy) }.as_bool(),
        "dummy window must stay visible once TaskbarKeepHiddenGuard is stopped"
    );
}

#[test]
fn explorer_exe_path_fallback_matches_only_explorer_binary() {
    use std::path::Path;

    assert!(is_explorer_exe_path(Path::new(r"C:\Windows\explorer.exe")));
    assert!(is_explorer_exe_path(Path::new(r"C:\WINDOWS\EXPLORER.EXE")));
    assert!(!is_explorer_exe_path(Path::new(
        r"C:\Apps\WindowsEx\shell-app.exe"
    )));
    assert!(!is_explorer_exe_path(Path::new(
        r"C:\Tools\my_explorer.exe"
    )));
    assert!(!is_explorer_exe_path(Path::new(r"C:\Windows\explorer.dll")));
    assert!(!is_explorer_exe_path(Path::new("")));
}

#[test]
fn tray_keep_hidden_guard_resolves_ga_root_child_handles_reorder_and_fast_watchdog() {
    use std::time::{Duration, Instant};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HWND_TOP, PM_REMOVE, WS_CHILD, WS_EX_TOOLWINDOW,
        WS_POPUP,
    };

    let _gui_serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _state_guard = TEST_STATE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    struct ParentChildCleanup {
        parent: HWND,
        guard: Option<TaskbarKeepHiddenGuard>,
    }
    impl Drop for ParentChildCleanup {
        fn drop(&mut self) {
            HID_SHELL_WINDOWS.store(false, Ordering::Release);
            if let Some(mut g) = self.guard.take() {
                g.stop();
            }
            clear_tracked_tray_hwnds();
            unregister_hidden_hwnd(self.parent.0 as isize);
            unsafe {
                if !self.parent.0.is_null() {
                    let _ = DestroyWindow(self.parent);
                }
            }
        }
    }

    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let parent = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("STATIC"),
            w!("shell-win32-tray-ga-root-parent"),
            WS_POPUP,
            -32000,
            -32000,
            32,
            32,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .expect("CreateWindowExW parent dummy")
    };
    let child = unsafe {
        CreateWindowExW(
            Default::default(),
            w!("STATIC"),
            w!("shell-win32-tray-ga-root-child"),
            WS_CHILD,
            0,
            0,
            16,
            16,
            Some(parent),
            None,
            Some(hinst.into()),
            None,
        )
        .expect("CreateWindowExW child dummy")
    };

    let mut cleanup = ParentChildCleanup {
        parent,
        guard: None,
    };
    let parent_raw = parent.0 as isize;
    clear_tracked_tray_hwnds();
    record_tracked_tray_hwnd(parent_raw);
    HID_SHELL_WINDOWS.store(true, Ordering::Release);

    // 1. Verify GA_ROOT resolution maps Win11 XAML-style child HWNDs back to tracked parent
    //    across SHOW, LOCATIONCHANGE, and REORDER events.
    assert_eq!(
        resolve_tray_target_hwnd(child, EVENT_OBJECT_SHOW),
        Some(parent)
    );
    assert_eq!(
        resolve_tray_target_hwnd(child, EVENT_OBJECT_LOCATIONCHANGE),
        Some(parent)
    );
    assert_eq!(
        resolve_tray_target_hwnd(child, EVENT_OBJECT_REORDER),
        Some(parent)
    );
    assert_eq!(
        resolve_tray_target_hwnd(parent, EVENT_OBJECT_REORDER),
        Some(parent)
    );

    let pump_window_msgs = || {
        let mut msg = MSG::default();
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    };

    // 2. Verify ultra-lightweight safety-net check re-hides a visible tracked parent without
    //    touching unrelated system windows (`allow_rediscover = false`).
    unsafe {
        let _ = ShowWindow(parent, SW_SHOW);
    }
    pump_window_msgs();
    assert!(unsafe { IsWindowVisible(parent) }.as_bool());
    verify_tracked_taskbars_hidden_fast(false);
    let deadline_fast = Instant::now() + Duration::from_millis(500);
    let mut hidden_by_fast_watchdog = false;
    while Instant::now() < deadline_fast {
        pump_window_msgs();
        if !unsafe { IsWindowVisible(parent) }.as_bool() {
            hidden_by_fast_watchdog = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        hidden_by_fast_watchdog,
        "verify_tracked_taskbars_hidden_fast must re-hide visible tracked parent"
    );

    // 3. Start TaskbarKeepHiddenGuard and verify both child-show (GA_ROOT) and parent Z-order
    //    reorder (`EVENT_OBJECT_REORDER` / `SWP_SHOWWINDOW`) re-hide the parent automatically.
    let guard =
        TaskbarKeepHiddenGuard::start_internal(false, false).expect("start guard for ga_root");
    cleanup.guard = Some(guard);

    unsafe {
        let _ = SetWindowPos(
            parent,
            Some(HWND_TOP),
            0,
            0,
            0,
            0,
            SWP_SHOWWINDOW | SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
        let _ = ShowWindow(child, SW_SHOW);
    }
    let deadline_guard = Instant::now() + Duration::from_millis(800);
    let mut hidden_by_guard = false;
    while Instant::now() < deadline_guard {
        pump_window_msgs();
        if !unsafe { IsWindowVisible(parent) }.as_bool() {
            hidden_by_guard = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        hidden_by_guard,
        "TaskbarKeepHiddenGuard must re-hide parent on child GA_ROOT show / parent reorder"
    );
}

#[test]
fn deferred_taskbar_hide_arms_hooks_without_hiding_until_hide_taskbars_now_and_is_idempotent() {
    use std::time::{Duration, Instant};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, PM_REMOVE, WS_EX_TOOLWINDOW, WS_POPUP,
    };

    let _gui_serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _state_guard = TEST_STATE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    struct DummyCleanup(HWND);
    impl Drop for DummyCleanup {
        fn drop(&mut self) {
            HID_SHELL_WINDOWS.store(false, Ordering::Release);
            clear_tracked_tray_hwnds();
            unregister_hidden_hwnd(self.0.0 as isize);
            unsafe {
                if !self.0.0.is_null() {
                    let _ = DestroyWindow(self.0);
                }
            }
        }
    }

    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let dummy = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("STATIC"),
            w!("shell-win32-deferred-tray-handoff-test"),
            WS_POPUP,
            -32000,
            -32000,
            16,
            16,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .expect("CreateWindowExW dummy tray window")
    };
    let _cleanup = DummyCleanup(dummy);
    let dummy_raw = dummy.0 as isize;
    unsafe {
        let _ = ShowWindow(dummy, SW_SHOW);
    }
    assert!(unsafe { IsWindowVisible(dummy) }.as_bool());

    let pump = || {
        let mut msg = MSG::default();
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    };

    // 1. Engage with `defer_taskbar_hide = true`: hooks armed, NO taskbar hidden yet!
    let guard = Arc::new(
        ExplorerGuard::engage(ExplorerGuardOptions {
            hide_taskbar: true,
            hide_desktop_icons: false,
            defer_taskbar_hide: true,
        })
        .expect("deferred engage must succeed"),
    );
    assert!(
        !guard.are_taskbars_hidden(),
        "deferred engage must NOT hide taskbars before Dock Frame 0"
    );
    assert!(
        !are_shell_taskbars_hidden(),
        "global HID_SHELL_WINDOWS must remain false until hide_taskbars_now()"
    );
    assert!(guard.hidden_hwnds().is_empty());
    assert!(unsafe { IsWindowVisible(dummy) }.as_bool());

    // 2. Simulate Dock Frame-0 `on_frame_drawn` invoking `hide_taskbars_now` via `&self`:
    //    use the dummy HWND finder so the user's real taskbar is never disturbed.
    assert!(guard.hide_taskbars_with_finder(|| vec![dummy_raw], false, false));
    assert!(guard.are_taskbars_hidden());
    assert!(are_shell_taskbars_hidden());
    assert!(guard.hidden_hwnds().contains(&dummy_raw));

    let deadline = Instant::now() + Duration::from_millis(400);
    let mut hidden = false;
    while Instant::now() < deadline {
        pump();
        if !unsafe { IsWindowVisible(dummy) }.as_bool() {
            hidden = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(hidden, "deferred hide must hide tracked tray HWND on handoff");

    // 3. Idempotent second call returns false without duplicating HWNDs.
    assert!(!guard.hide_taskbars_with_finder(|| vec![dummy_raw], false, false));
    assert_eq!(
        guard
            .hidden_hwnds()
            .iter()
            .filter(|&&h| h == dummy_raw)
            .count(),
        1
    );

    // 4. `restore_now(&self)` restores visibility and prevents any subsequent hide.
    guard.restore_now();
    pump();
    assert!(!guard.are_taskbars_hidden());
    assert!(!are_shell_taskbars_hidden());
    assert!(
        unsafe { IsWindowVisible(dummy) }.as_bool(),
        "restore_now must restore hidden dummy window"
    );
    assert!(!guard.hide_taskbars_with_finder(|| vec![dummy_raw], false, false));

    // 5. `--keep-taskbar` (`hide_taskbar: false`) must never hide on `hide_taskbars_now()`.
    let keep_guard = ExplorerGuard::engage(ExplorerGuardOptions {
        hide_taskbar: false,
        hide_desktop_icons: false,
        defer_taskbar_hide: true,
    })
    .expect("keep-taskbar engage must succeed");
    assert!(!keep_guard.hide_taskbars_now());
    assert!(!keep_guard.are_taskbars_hidden());
}

#[test]
fn spi_setting_change_async_broadcast_is_bounded_and_blocks_workarea_broadcast() {
    use windows::Win32::UI::WindowsAndMessaging::SPI_SETANIMATION;
    const {
        assert!(SETTING_CHANGE_BROADCAST_TIMEOUT_MS <= 80);
        assert!(!is_spi_action_allowed_for_hwnd_broadcast(SPI_SETWORKAREA.0));
        assert!(is_spi_action_allowed_for_hwnd_broadcast(SPI_SETANIMATION.0));
    }
    let start = std::time::Instant::now();
    // SPI_SETWORKAREA must be silently ignored (never broadcast to HWND_BROADCAST).
    broadcast_setting_change_async(SPI_SETWORKAREA.0);
    // Non-WorkArea action (SPI_SETANIMATION) still enqueues non-blocking off-thread.
    broadcast_setting_change_async(SPI_SETANIMATION.0);
    assert!(
        start.elapsed() < std::time::Duration::from_millis(50),
        "broadcast_setting_change_async must enqueue off-thread without blocking caller"
    );
}

#[test]
fn tray_keep_hidden_win_event_proc_filters_non_root_own_process_and_hidden_idle_events() {
    use std::time::{Duration, Instant};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, OBJID_CARET, OBJID_CURSOR, PM_REMOVE, WS_CHILD,
        WS_EX_TOOLWINDOW, WS_POPUP,
    };

    let _gui_serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _state_guard = TEST_STATE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    struct TestCleanup {
        parent: HWND,
    }
    impl Drop for TestCleanup {
        fn drop(&mut self) {
            HID_SHELL_WINDOWS.store(false, Ordering::Release);
            TRAY_GUARD_SKIP_OWN_PROCESS.store(true, Ordering::Release);
            TRAY_GUARD_LOCATION_PID.store(0, Ordering::Release);
            clear_tracked_tray_hwnds();
            unregister_hidden_hwnd(self.parent.0 as isize);
            unsafe {
                if !self.parent.0.is_null() {
                    let _ = DestroyWindow(self.parent);
                }
            }
        }
    }

    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let parent = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("STATIC"),
            w!("shell-win32-tray-win-event-filter-parent"),
            WS_POPUP,
            -32000,
            -32000,
            32,
            32,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .expect("CreateWindowExW parent")
    };
    let child = unsafe {
        CreateWindowExW(
            Default::default(),
            w!("STATIC"),
            w!("shell-win32-tray-win-event-filter-child"),
            WS_CHILD,
            0,
            0,
            16,
            16,
            Some(parent),
            None,
            Some(hinst.into()),
            None,
        )
        .expect("CreateWindowExW child")
    };
    let _cleanup = TestCleanup { parent };

    let pump = || {
        let mut msg = MSG::default();
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    };

    let parent_raw = parent.0 as isize;
    clear_tracked_tray_hwnds();
    unregister_hidden_hwnd(parent_raw);
    record_tracked_tray_hwnd(parent_raw);
    register_hidden_hwnd(parent_raw);
    HID_SHELL_WINDOWS.store(true, Ordering::Release);
    TRAY_WIN_EVENT_PROMOTE_CALLS.store(0, Ordering::Release);

    // 1. Line-1 filter: `OBJID_CURSOR`, `OBJID_CARET`, child control IDs, and null HWND
    //    short-circuit immediately on line 1 with 0 side effects.
    unsafe {
        let _ = ShowWindow(parent, SW_SHOW);
    }
    pump();
    assert!(unsafe { IsWindowVisible(parent) }.as_bool());
    TRAY_GUARD_SKIP_OWN_PROCESS.store(false, Ordering::Release);
    for (obj, child_id, target_hwnd) in [
        (OBJID_CURSOR.0, CHILDID_SELF as i32, parent),
        (OBJID_CARET.0, CHILDID_SELF as i32, parent),
        (OBJID_WINDOW.0, 1, parent),
        (OBJID_WINDOW.0, -1, parent),
        (OBJID_WINDOW.0, CHILDID_SELF as i32, HWND::default()),
    ] {
        unsafe {
            tray_keep_hidden_win_event_proc(
                HWINEVENTHOOK::default(),
                EVENT_OBJECT_SHOW,
                target_hwnd,
                obj,
                child_id,
                0,
                0,
            );
        }
    }
    assert!(
        unsafe { IsWindowVisible(parent) }.as_bool(),
        "line-1 rejected events must leave parent untouched"
    );
    assert_eq!(TRAY_WIN_EVENT_PROMOTE_CALLS.load(Ordering::Acquire), 0);

    // 2. Production own-process filter (`TRAY_GUARD_SKIP_OWN_PROCESS == true`):
    //    own-process windows MUST be ignored even if visible and tracked.
    TRAY_GUARD_SKIP_OWN_PROCESS.store(true, Ordering::Release);
    unsafe {
        tray_keep_hidden_win_event_proc(
            HWINEVENTHOOK::default(),
            EVENT_OBJECT_SHOW,
            parent,
            OBJID_WINDOW.0,
            CHILDID_SELF as i32,
            0,
            0,
        );
    }
    pump();
    assert!(
        unsafe { IsWindowVisible(parent) }.as_bool(),
        "own-process window must be filtered when TRAY_GUARD_SKIP_OWN_PROCESS == true"
    );
    assert_eq!(TRAY_WIN_EVENT_PROMOTE_CALLS.load(Ordering::Acquire), 0);

    // 3. Non-root child filter (`GetAncestor(child, GA_ROOT) != child`):
    //    child window events MUST be dropped at entry without re-hiding or promoting Z-order.
    TRAY_GUARD_SKIP_OWN_PROCESS.store(false, Ordering::Release);
    for ev in [
        EVENT_OBJECT_SHOW,
        EVENT_OBJECT_LOCATIONCHANGE,
        EVENT_OBJECT_REORDER,
    ] {
        unsafe {
            tray_keep_hidden_win_event_proc(
                HWINEVENTHOOK::default(),
                ev,
                child,
                OBJID_WINDOW.0,
                CHILDID_SELF as i32,
                0,
                0,
            );
        }
    }
    pump();
    assert!(
        unsafe { IsWindowVisible(parent) }.as_bool(),
        "non-root child events must be filtered out at entry"
    );
    assert_eq!(TRAY_WIN_EVENT_PROMOTE_CALLS.load(Ordering::Acquire), 0);

    // 4. Visible root taskbar receiving `EVENT_OBJECT_SHOW` hides once and promotes Z-order once.
    unsafe {
        tray_keep_hidden_win_event_proc(
            HWINEVENTHOOK::default(),
            EVENT_OBJECT_SHOW,
            parent,
            OBJID_WINDOW.0,
            CHILDID_SELF as i32,
            0,
            0,
        );
    }
    let deadline = Instant::now() + Duration::from_millis(300);
    while Instant::now() < deadline && unsafe { IsWindowVisible(parent) }.as_bool() {
        pump();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!unsafe { IsWindowVisible(parent) }.as_bool());
    assert_eq!(TRAY_WIN_EVENT_PROMOTE_CALLS.load(Ordering::Acquire), 1);

    // 5. Hidden taskbar (`!IsWindowVisible(parent)`) receiving 100 `LOCATIONCHANGE` + 100
    //    `REORDER` events MUST execute 0 Z-order promotions and 0 `register_hidden_hwnd` calls!
    unregister_hidden_hwnd(parent_raw);
    assert!(is_tracked_tray_hwnd(parent_raw));
    for _ in 0..100 {
        unsafe {
            tray_keep_hidden_win_event_proc(
                HWINEVENTHOOK::default(),
                EVENT_OBJECT_LOCATIONCHANGE,
                parent,
                OBJID_WINDOW.0,
                CHILDID_SELF as i32,
                0,
                0,
            );
            tray_keep_hidden_win_event_proc(
                HWINEVENTHOOK::default(),
                EVENT_OBJECT_REORDER,
                parent,
                OBJID_WINDOW.0,
                CHILDID_SELF as i32,
                0,
                0,
            );
        }
    }
    assert_eq!(
        TRAY_WIN_EVENT_PROMOTE_CALLS.load(Ordering::Acquire),
        1,
        "hidden taskbar LOCATIONCHANGE / REORDER events must perform 0 proxy Z-order promotions"
    );
    let registered_during_hidden_idle = registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .hidden_hwnds
        .contains(&parent_raw);
    assert!(
        !registered_during_hidden_idle,
        "already-tracked hidden taskbar must not re-lock/re-register RESTORE_REGISTRY on idle events"
    );

    // 6. Untracked non-Explorer root window MUST be rejected by `is_discoverable_explorer_tray_hwnd`
    //    and `resolve_root_tray_target_hwnd` (zero false-positive hiding or Explorer PID rebind).
    clear_tracked_tray_hwnds();
    assert!(!is_discoverable_explorer_tray_hwnd(parent));
    assert_eq!(resolve_root_tray_target_hwnd(parent, EVENT_OBJECT_SHOW), None);
}

#[test]
fn extra_emergency_restore_hooks_deduplicate_survive_panics_and_prevent_reentrancy() {
    let _gui_serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _state_guard = TEST_STATE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    static HOOK_A_CALLS: AtomicUsize = AtomicUsize::new(0);
    static HOOK_B_CALLS: AtomicUsize = AtomicUsize::new(0);
    static REENTRANT_CALLS: AtomicUsize = AtomicUsize::new(0);

    fn hook_a() {
        HOOK_A_CALLS.fetch_add(1, Ordering::AcqRel);
    }
    fn hook_panics() {
        panic!("simulated emergency hook panic");
    }
    fn hook_reentrant() {
        REENTRANT_CALLS.fetch_add(1, Ordering::AcqRel);
        run_extra_emergency_restore_hooks();
    }
    fn hook_b() {
        HOOK_B_CALLS.fetch_add(1, Ordering::AcqRel);
    }

    // Clear any pre-existing slots for deterministic test isolation and clean up on exit.
    struct ClearHooksGuard;
    impl Drop for ClearHooksGuard {
        fn drop(&mut self) {
            for slot in &EXTRA_EMERGENCY_RESTORE_HOOKS {
                slot.store(0, Ordering::Release);
            }
        }
    }
    let _cleanup = ClearHooksGuard;
    for slot in &EXTRA_EMERGENCY_RESTORE_HOOKS {
        slot.store(0, Ordering::Release);
    }
    HOOK_A_CALLS.store(0, Ordering::Release);
    HOOK_B_CALLS.store(0, Ordering::Release);
    REENTRANT_CALLS.store(0, Ordering::Release);

    // Registering the same hook repeatedly must deduplicate cleanly.
    assert!(register_extra_emergency_restore_hook(hook_a));
    assert!(register_extra_emergency_restore_hook(hook_a));
    assert!(register_extra_emergency_restore_hook(hook_panics));
    assert!(register_extra_emergency_restore_hook(hook_reentrant));
    assert!(register_extra_emergency_restore_hook(hook_b));
    assert!(register_extra_emergency_restore_hook(hook_b));

    emergency_restore_all();
    assert_eq!(HOOK_A_CALLS.load(Ordering::Acquire), 1);
    assert_eq!(REENTRANT_CALLS.load(Ordering::Acquire), 1);
    assert_eq!(
        HOOK_B_CALLS.load(Ordering::Acquire),
        1,
        "a panicking hook must not prevent subsequent hooks from executing"
    );

    // Second invocation runs every registered idempotent hook cleanly again.
    emergency_restore_all();
    assert_eq!(HOOK_A_CALLS.load(Ordering::Acquire), 2);
    assert_eq!(REENTRANT_CALLS.load(Ordering::Acquire), 2);
    assert_eq!(HOOK_B_CALLS.load(Ordering::Acquire), 2);
}

#[test]
fn sanitize_captured_monitor_workarea_clears_orphaned_menubar_inset_only() {
    let sec_mon = RECT {
        left: 2560,
        top: 0,
        right: 5120,
        bottom: 1440,
    };
    // Stale 28px top MenuBar reservation left by a prior run on the right monitor must snap back.
    let stale_sec_work = RECT {
        left: 2560,
        top: 28,
        right: 5120,
        bottom: 1400,
    };
    let clean = sanitize_captured_monitor_workarea(sec_mon, stale_sec_work, false);
    assert_eq!(
        clean,
        RECT {
            left: 2560,
            top: 0,
            right: 5120,
            bottom: 1400,
        }
    );

    // Genuine third-party top bar must be preserved.
    let preserved = sanitize_captured_monitor_workarea(sec_mon, stale_sec_work, true);
    assert_eq!(preserved, stale_sec_work);

    // Non-stale bottom taskbar reservation with top == mon.top stays untouched.
    let normal = RECT {
        left: 2560,
        top: 0,
        right: 5120,
        bottom: 1392,
    };
    assert_eq!(
        sanitize_captured_monitor_workarea(sec_mon, normal, false),
        normal
    );
}

#[test]
fn wait_for_tray_guard_exit_returns_immediately_when_idle() {
    assert!(wait_for_tray_guard_exit(20));
}

#[test]
fn tray_guard_rehide_paths_never_call_synchronous_workarea_reconcile() {
    use std::time::{Duration, Instant};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HWND_TOP, PM_REMOVE, WS_EX_TOOLWINDOW, WS_POPUP,
    };

    let _gui_serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _state_guard = lock_test_state();

    struct Cleanup {
        hwnd: HWND,
        guard: Option<TaskbarKeepHiddenGuard>,
    }
    impl Drop for Cleanup {
        fn drop(&mut self) {
            if let Some(mut g) = self.guard.take() {
                g.stop();
            }
            HID_SHELL_WINDOWS.store(false, Ordering::Release);
            TRAY_GUARD_SKIP_OWN_PROCESS.store(true, Ordering::Release);
            clear_tracked_tray_hwnds();
            unregister_hidden_hwnd(self.hwnd.0 as isize);
            unsafe {
                if !self.hwnd.0.is_null() {
                    let _ = DestroyWindow(self.hwnd);
                }
            }
        }
    }

    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let dummy = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("STATIC"),
            w!("shell-win32-tray-rehide-no-workarea-sync-test"),
            WS_POPUP,
            -32000,
            -32000,
            16,
            16,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .expect("CreateWindowExW dummy tray window")
    };
    let mut cleanup = Cleanup {
        hwnd: dummy,
        guard: None,
    };
    let dummy_raw = dummy.0 as isize;
    clear_tracked_tray_hwnds();
    record_tracked_tray_hwnd(dummy_raw);
    register_hidden_hwnd(dummy_raw);
    HID_SHELL_WINDOWS.store(true, Ordering::Release);

    let pump = || {
        let mut msg = MSG::default();
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    };

    crate::appbar::WORKAREA_DRIFT_RECONCILE_CALLS.store(0, Ordering::SeqCst);

    unsafe {
        let _ = ShowWindow(dummy, SW_SHOW);
    }
    pump();
    verify_tracked_taskbars_hidden_fast(false);
    rehide_visible_taskbars();

    let guard = TaskbarKeepHiddenGuard::start_internal(false, false)
        .expect("start TaskbarKeepHiddenGuard for zero-reconcile test");
    cleanup.guard = Some(guard);

    unsafe {
        let _ = SetWindowPos(
            dummy,
            Some(HWND_TOP),
            0,
            0,
            0,
            0,
            SWP_SHOWWINDOW | SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
    let deadline = Instant::now() + Duration::from_millis(700);
    let mut hidden_again = false;
    while Instant::now() < deadline {
        pump();
        if !unsafe { IsWindowVisible(dummy) }.as_bool() {
            hidden_again = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        hidden_again,
        "TaskbarKeepHiddenGuard must re-hide visible tracked dummy window"
    );
    assert_eq!(
        crate::appbar::WORKAREA_DRIFT_RECONCILE_CALLS.load(Ordering::Acquire),
        0,
        "tray re-hide paths must never synchronously invoke reconcile_active_workareas_if_drifted"
    );
}

#[test]
fn instance_startup_lock_serializes_concurrent_acquirers() {
    let lock_name = format!("Local\\RuneMacShellStartupTest_{}", std::process::id());
    let first = crate::explorer_guard::InstanceStartupLock::acquire_named_with_timeout(
        &lock_name,
        std::time::Duration::from_millis(500),
    )
    .expect("first startup lock acquisition should succeed");

    let lock_name_thread = lock_name.clone();
    let handle = std::thread::spawn(move || {
        let blocked = crate::explorer_guard::InstanceStartupLock::acquire_named_with_timeout(
            &lock_name_thread,
            std::time::Duration::from_millis(40),
        );
        assert!(blocked.is_none(), "second acquirer must block while first holds lock");
        crate::explorer_guard::InstanceStartupLock::acquire_named_with_timeout(
            &lock_name_thread,
            std::time::Duration::from_millis(1_500),
        )
        .is_some()
    });

    std::thread::sleep(std::time::Duration::from_millis(120));
    drop(first);
    assert!(
        handle.join().expect("startup lock test thread"),
        "second acquirer should acquire lock once first releases"
    );
}

#[test]
fn tray_cloak_baseline_sanitizer_strips_orphan_alpha_zero_and_preserves_third_party_alpha() {
    use windows::Win32::UI::WindowsAndMessaging::{
        LWA_ALPHA, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    };

    let base_ex = (WS_EX_TOPMOST.0 | WS_EX_TOOLWINDOW.0) as isize;
    let layered_bit = WS_EX_LAYERED.0 as isize;
    let transparent_bit = WS_EX_TRANSPARENT.0 as isize;

    // 1. Standard non-layered taskbar (`0x88`): clean baseline with no layered attrs.
    assert_eq!(
        sanitize_tray_cloak_baseline(base_ex, None),
        SavedTrayCloakBaseline {
            orig_ex_style: base_ex,
            orig_layered: None,
        }
    );
    assert_eq!(
        sanitize_tray_cloak_baseline(base_ex | transparent_bit, None),
        SavedTrayCloakBaseline {
            orig_ex_style: base_ex,
            orig_layered: None,
        }
    );

    // 2. Orphaned `LWA_ALPHA = 0` left behind by a killed previous run is stripped cleanly.
    let orphan_ex = base_ex | layered_bit | transparent_bit;
    let orphan_attrs = SavedTrayLayeredAttrs {
        color_key: 0,
        alpha: 0,
        flags: LWA_ALPHA.0,
    };
    assert_eq!(
        sanitize_tray_cloak_baseline(orphan_ex, Some(orphan_attrs)),
        SavedTrayCloakBaseline {
            orig_ex_style: base_ex,
            orig_layered: None,
        }
    );

    // 3. Genuine third-party non-zero translucency preserves alpha while stripping click-through.
    let third_party_attrs = SavedTrayLayeredAttrs {
        color_key: 0,
        alpha: 200,
        flags: LWA_ALPHA.0,
    };
    assert_eq!(
        sanitize_tray_cloak_baseline(orphan_ex, Some(third_party_attrs)),
        SavedTrayCloakBaseline {
            orig_ex_style: base_ex | layered_bit,
            orig_layered: Some(third_party_attrs),
        }
    );

    // 4. Layered window without queried attributes retains its original ex_style safely.
    assert_eq!(
        sanitize_tray_cloak_baseline(base_ex | layered_bit, None),
        SavedTrayCloakBaseline {
            orig_ex_style: base_ex | layered_bit,
            orig_layered: None,
        }
    );
}

#[test]
fn multi_monitor_tray_cloak_shields_and_restores_primary_and_secondary_dummies_without_flicker() {
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::COLORREF;
    use windows::Win32::UI::WindowsAndMessaging::{
        DestroyWindow, EVENT_OBJECT_CREATE, GWL_EXSTYLE, GetLayeredWindowAttributes,
        GetWindowLongPtrW, LAYERED_WINDOW_ATTRIBUTES_FLAGS, LWA_ALPHA, SetLayeredWindowAttributes,
        WS_EX_LAYERED, WS_EX_TRANSPARENT,
    };

    let _gui_serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _state_guard = lock_test_state();

    struct MultiDummyCleanup {
        hwnds: Vec<HWND>,
        guard: Option<TaskbarKeepHiddenGuard>,
    }
    impl Drop for MultiDummyCleanup {
        fn drop(&mut self) {
            HID_SHELL_WINDOWS.store(false, Ordering::Release);
            TRAY_GUARD_SKIP_OWN_PROCESS.store(true, Ordering::Release);
            if let Some(mut g) = self.guard.take() {
                g.stop();
            }
            clear_tracked_tray_hwnds();
            {
                let mut reg = registry().lock().unwrap_or_else(|e| e.into_inner());
                for &h in &self.hwnds {
                    let raw = h.0 as isize;
                    reg.hidden_hwnds.retain(|&x| x != raw);
                    reg.cloaked_tray_baselines.remove(&raw);
                }
            }
            for &h in &self.hwnds {
                unsafe {
                    if !h.0.is_null() {
                        let _ = DestroyWindow(h);
                    }
                }
            }
        }
    }

    let primary = create_test_topmost_dummy(w!("shell-win32-mm-primary"));
    let sec1 = create_test_topmost_dummy(w!("shell-win32-mm-sec1"));
    let sec2 = create_test_topmost_dummy(w!("shell-win32-mm-sec2"));
    let sec3_late = create_test_topmost_dummy(w!("shell-win32-mm-sec3-late"));
    let mut cleanup = MultiDummyCleanup {
        hwnds: vec![primary, sec1, sec2, sec3_late],
        guard: None,
    };
    for h in [primary, sec1, sec2] {
        unsafe {
            let _ = ShowWindow(h, SW_SHOW);
        }
    }
    pump_test_window_msgs();

    let orig_ex: Vec<isize> = [primary, sec1, sec2, sec3_late]
        .into_iter()
        .map(|h| unsafe { GetWindowLongPtrW(h, GWL_EXSTYLE) })
        .collect();
    let read_alpha = |h: HWND| -> Option<(u8, u32)> {
        let mut cr = COLORREF(0);
        let mut alpha = 0u8;
        let mut flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS(0);
        unsafe { GetLayeredWindowAttributes(h, Some(&mut cr), Some(&mut alpha), Some(&mut flags)) }
            .is_ok()
            .then_some((alpha, flags.0))
    };

    let guard = ExplorerGuard::engage(ExplorerGuardOptions {
        hide_taskbar: true,
        hide_desktop_icons: false,
        defer_taskbar_hide: true,
    })
    .expect("deferred engage must succeed");
    let tray_raws = vec![primary.0 as isize, sec1.0 as isize, sec2.0 as isize];
    assert!(guard.hide_taskbars_with_finder(move || tray_raws, false, false));

    let deadline_hide = Instant::now() + Duration::from_millis(400);
    while Instant::now() < deadline_hide
        && [primary, sec1, sec2]
            .iter()
            .any(|&h| unsafe { IsWindowVisible(h) }.as_bool())
    {
        pump_test_window_msgs();
        std::thread::sleep(Duration::from_millis(5));
    }

    let shield_bits = (WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0) as isize;
    for h in [primary, sec1, sec2] {
        assert!(!unsafe { IsWindowVisible(h) }.as_bool());
        assert_eq!(unsafe { GetWindowLongPtrW(h, GWL_EXSTYLE) } & shield_bits, shield_bits);
        assert_eq!(read_alpha(h), Some((0, LWA_ALPHA.0)));
    }

    TRAY_GUARD_SKIP_OWN_PROCESS.store(false, Ordering::Release);
    cleanup.guard =
        Some(TaskbarKeepHiddenGuard::start_internal(false, false).expect("start keep-hidden guard"));

    unsafe {
        let _ = SetLayeredWindowAttributes(sec1, COLORREF(0), 255, LWA_ALPHA);
        let _ = ShowWindow(sec1, SW_SHOW);
    }
    let deadline_rehide = Instant::now() + Duration::from_millis(800);
    let mut recloaked = false;
    while Instant::now() < deadline_rehide {
        pump_test_window_msgs();
        if !unsafe { IsWindowVisible(sec1) }.as_bool() && read_alpha(sec1) == Some((0, LWA_ALPHA.0))
        {
            recloaked = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        recloaked,
        "keep-hidden guard must re-hide resurfaced secondary taskbar and force alpha back to 0"
    );

    let self_pid = std::process::id();
    enforce_tray_target_on_win_event(sec3_late, EVENT_OBJECT_CREATE, self_pid, self_pid);
    assert!(is_tracked_tray_hwnd(sec3_late.0 as isize));
    assert!(!unsafe { IsWindowVisible(sec3_late) }.as_bool());
    assert_eq!(
        unsafe { GetWindowLongPtrW(sec3_late, GWL_EXSTYLE) } & shield_bits,
        shield_bits
    );
    assert_eq!(read_alpha(sec3_late), Some((0, LWA_ALPHA.0)));

    TRAY_GUARD_SKIP_OWN_PROCESS.store(true, Ordering::Release);
    if let Some(mut g) = cleanup.guard.take() {
        g.stop();
    }
    guard.restore_now();
    pump_test_window_msgs();

    for (h, expected_ex) in [primary, sec1, sec2, sec3_late].into_iter().zip(orig_ex) {
        assert!(unsafe { IsWindowVisible(h) }.as_bool());
        assert_eq!(unsafe { GetWindowLongPtrW(h, GWL_EXSTYLE) }, expected_ex);
    }
}

#[test]
fn emergency_restore_and_orphan_repair_clear_layered_alpha_zero_cloaks() {
    use windows::Win32::Foundation::COLORREF;
    use windows::Win32::UI::WindowsAndMessaging::{
        DestroyWindow, GWL_EXSTYLE, GetWindowLongPtrW, LWA_ALPHA, SW_HIDE,
        SetLayeredWindowAttributes, SetWindowLongPtrW, WS_EX_LAYERED, WS_EX_TRANSPARENT,
    };

    let _gui_serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _state_guard = lock_test_state();

    struct Cleanup(Vec<HWND>);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            HID_SHELL_WINDOWS.store(false, Ordering::Release);
            clear_tracked_tray_hwnds();
            for &h in &self.0 {
                unregister_hidden_hwnd(h.0 as isize);
                unsafe {
                    if !h.0.is_null() {
                        let _ = DestroyWindow(h);
                    }
                }
            }
        }
    }

    let tracked = create_test_topmost_dummy(w!("shell-win32-emergency-cloak"));
    let orphan = create_test_topmost_dummy(w!("shell-win32-orphan-cloak"));
    let _cleanup = Cleanup(vec![tracked, orphan]);

    unsafe {
        let _ = ShowWindow(tracked, SW_SHOW);
        let _ = ShowWindow(orphan, SW_SHOW);
    }
    pump_test_window_msgs();

    let tracked_orig_ex = unsafe { GetWindowLongPtrW(tracked, GWL_EXSTYLE) };
    let orphan_orig_ex = unsafe { GetWindowLongPtrW(orphan, GWL_EXSTYLE) };

    register_hidden_hwnd(tracked.0 as isize);
    assert!(cloak_tray_hwnd_transparent(tracked));
    unsafe {
        let _ = ShowWindow(tracked, SW_HIDE);
    }
    emergency_restore_all();
    pump_test_window_msgs();
    assert!(unsafe { IsWindowVisible(tracked) }.as_bool());
    assert_eq!(
        unsafe { GetWindowLongPtrW(tracked, GWL_EXSTYLE) },
        tracked_orig_ex
    );

    unsafe {
        SetWindowLongPtrW(
            orphan,
            GWL_EXSTYLE,
            orphan_orig_ex | (WS_EX_LAYERED.0 as isize) | (WS_EX_TRANSPARENT.0 as isize),
        );
        SetLayeredWindowAttributes(orphan, COLORREF(0), 0, LWA_ALPHA)
            .expect("apply orphan LWA_ALPHA = 0");
    }
    assert!(repair_orphaned_tray_cloak(orphan));
    assert!(!repair_orphaned_tray_cloak(orphan));
    assert_eq!(
        unsafe { GetWindowLongPtrW(orphan, GWL_EXSTYLE) },
        orphan_orig_ex
    );
}

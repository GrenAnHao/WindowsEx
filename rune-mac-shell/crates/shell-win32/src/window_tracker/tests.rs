use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EVENT_OBJECT_CLOAKED,
    EVENT_OBJECT_HIDE, EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_SHOW,
    EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND,
    EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MOVESIZEEND, GetMessageW, HSHELL_REDRAW,
    HSHELL_WINDOWACTIVATED, IsWindow, IsWindowVisible, KillTimer, MSG, PostMessageW,
    PostQuitMessage, RegisterClassExW, ShowWindow, TranslateMessage, WM_CLOSE, WM_PAINT, WM_USER,
    WNDCLASSEXW, WS_CAPTION, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TRANSPARENT, WS_EX_WINDOWEDGE, WS_POPUP,
};
use windows::core::w;

use crate::ComGuard;

use super::actions::is_uwp_frame_host_process;
use super::events::{
    GEOMETRY_COALESCE_MS, GEOMETRY_TIMER_ID, GeometryCoalescer, HSHELL_RUDEAPPACTIVATED,
    REFRESH_TIMER_ID, TrackerMutableState, TrackerWindowState, WM_TRACKER_GEOMETRY,
    WM_TRACKER_SHELL_CHANGE, WM_TRACKER_WINEVENT, is_geometry_win_event, is_lifecycle_win_event,
    needs_liveness_rescan, record_geometry_rect_change, should_ignore_win_event_window,
    store_tracker_state, tracker_hwnd_slot, tracker_wnd_proc,
};
use super::*;

#[test]
fn taskbar_window_filter_rules() {
    let base = WindowFilterInput {
        is_visible: true,
        has_owner: false,
        ex_style: 0,
        cloaked: 0,
        is_own_process: false,
        class_name: "Chrome_WidgetWin_1",
    };
    assert!(is_taskbar_eligible_window(&base));

    // Invisible window excluded
    assert!(!is_taskbar_eligible_window(&WindowFilterInput {
        is_visible: false,
        ..base
    }));

    // Cloaked UWP frame excluded
    assert!(!is_taskbar_eligible_window(&WindowFilterInput {
        cloaked: 2,
        ..base
    }));

    // Own process excluded
    assert!(!is_taskbar_eligible_window(&WindowFilterInput {
        is_own_process: true,
        ..base
    }));

    // Shell system classes excluded
    for cls in ["Shell_TrayWnd", "Shell_SecondaryTrayWnd", "Progman", "WorkerW"] {
        assert!(!is_taskbar_eligible_window(&WindowFilterInput {
            class_name: cls,
            ..base
        }));
    }

    // Tool window excluded
    assert!(!is_taskbar_eligible_window(&WindowFilterInput {
        ex_style: WS_EX_TOOLWINDOW.0,
        ..base
    }));

    // Owned window excluded unless WS_EX_APPWINDOW
    assert!(!is_taskbar_eligible_window(&WindowFilterInput {
        has_owner: true,
        ..base
    }));
    assert!(is_taskbar_eligible_window(&WindowFilterInput {
        has_owner: true,
        ex_style: WS_EX_APPWINDOW.0,
        ..base
    }));

    // WS_EX_NOACTIVATE excluded unless WS_EX_APPWINDOW
    assert!(!is_taskbar_eligible_window(&WindowFilterInput {
        ex_style: WS_EX_NOACTIVATE.0,
        ..base
    }));
    assert!(is_taskbar_eligible_window(&WindowFilterInput {
        ex_style: WS_EX_NOACTIVATE.0 | WS_EX_APPWINDOW.0,
        ..base
    }));
}

#[test]
fn merge_pinned_and_running_deduplicates_and_groups() {
    let pinned = vec![
        PinnedShortcut {
            app_id: "chrome".into(),
            title: "Google Chrome".into(),
            exe_path: Some(PathBuf::from(r"C:\Program Files\Google\Chrome\chrome.exe")),
            launch_path: PathBuf::from(r"C:\Users\me\TaskBar\Google Chrome.lnk"),
            profile_directory: None,
        },
        PinnedShortcut {
            app_id: r"c:\windows\notepad.exe".into(),
            title: "Notepad".into(),
            exe_path: Some(PathBuf::from(r"C:\Windows\notepad.exe")),
            launch_path: PathBuf::from(r"C:\Users\me\TaskBar\Notepad.lnk"),
            profile_directory: None,
        },
    ];

    let running = vec![
        // Matches pinned Chrome by exe_path even with different case and \\?\ prefix!
        RunningWindowInfo {
            hwnd: 101,
            app_id: "Chrome.CustomAumid".into(),
            window_aumid: None,
            process_aumid: None,
            title: "Docs - Google Chrome".into(),
            app_name: "Google Chrome".into(),
            exe_path: Some(PathBuf::from(
                r"\\?\C:\Program Files\Google\Chrome\CHROME.EXE",
            )),
            profile_directory: None,
            is_minimized: false,
        },
        // Second Chrome window groups into the same pinned entry
        RunningWindowInfo {
            hwnd: 102,
            app_id: "chrome".into(),
            window_aumid: None,
            process_aumid: None,
            title: "GitHub - Google Chrome".into(),
            app_name: "Google Chrome".into(),
            exe_path: Some(PathBuf::from(r"C:\Program Files\Google\Chrome\chrome.exe")),
            profile_directory: None,
            is_minimized: false,
        },
        // Unpinned running app (two windows grouped together)
        RunningWindowInfo {
            hwnd: 201,
            app_id: "microsoft.windowsterminal_8wekyb3d8bbwe!app".into(),
            window_aumid: None,
            process_aumid: None,
            title: "PowerShell".into(),
            app_name: "Terminal".into(),
            exe_path: Some(PathBuf::from(r"C:\Windows\wt.exe")),
            profile_directory: None,
            is_minimized: true,
        },
        RunningWindowInfo {
            hwnd: 202,
            app_id: "Microsoft.WindowsTerminal_8wekyb3d8bbwe!App".into(),
            window_aumid: None,
            process_aumid: None,
            title: "WSL".into(),
            app_name: "Terminal".into(),
            exe_path: Some(PathBuf::from(r"C:\Windows\wt.exe")),
            profile_directory: None,
            is_minimized: false,
        },
    ];

    let mut flashing = HashSet::new();
    flashing.insert(202);

    let merged = merge_pinned_and_running(&pinned, &running, 102, &flashing);
    assert_eq!(merged.len(), 3);

    // Pinned Chrome merged with both windows, active
    assert_eq!(merged[0].title, "Google Chrome");
    assert!(merged[0].is_pinned);
    assert!(merged[0].is_running);
    assert!(merged[0].is_active);
    assert!(!merged[0].is_flashing);
    assert_eq!(merged[0].hwnds, vec![101, 102]);
    assert_eq!(merged[0].windows.len(), 2);
    assert!(!merged[0].windows[0].is_active);
    assert!(merged[0].windows[1].is_active);

    // Pinned Notepad not running
    assert_eq!(merged[1].title, "Notepad");
    assert!(merged[1].is_pinned);
    assert!(!merged[1].is_running);
    assert!(!merged[1].is_active);
    assert!(merged[1].hwnds.is_empty());
    assert!(merged[1].windows.is_empty());

    // Unpinned Terminal grouped and flashing
    assert_eq!(merged[2].title, "Terminal");
    assert!(!merged[2].is_pinned);
    assert!(merged[2].is_running);
    assert!(!merged[2].is_active);
    assert!(merged[2].is_flashing);
    assert_eq!(merged[2].hwnds, vec![201, 202]);
    assert!(merged[2].windows[0].is_minimized);
    assert!(!merged[2].windows[1].is_minimized);
}

#[test]
fn helper_process_steamwebhelper_groups_into_steam_without_duplicate_icon() {
    let helper_path = Path::new(
        r"C:\Program Files (x86)\Steam\bin\cef\cef.win7x64\steamwebhelper.exe",
    );
    assert_eq!(
        normalize_helper_exe_path(helper_path),
        Some(PathBuf::from(r"C:\Program Files (x86)\Steam\steam.exe"))
    );

    let pinned = vec![PinnedShortcut {
        app_id: "valve.steam".into(),
        title: "Steam".into(),
        exe_path: Some(PathBuf::from(r"C:\Program Files (x86)\Steam\steam.exe")),
        launch_path: PathBuf::from(r"C:\Users\me\TaskBar\Steam.lnk"),
        profile_directory: None,
    }];
    let running = vec![
        RunningWindowInfo {
            hwnd: 501,
            app_id: r"c:\program files (x86)\steam\bin\cef\cef.win7x64\steamwebhelper.exe"
                .into(),
            window_aumid: None,
            process_aumid: None,
            title: "Steam".into(),
            app_name: "Steamwebhelper".into(),
            exe_path: Some(helper_path.to_path_buf()),
            profile_directory: None,
            is_minimized: false,
        },
        RunningWindowInfo {
            hwnd: 502,
            app_id: "valve.steam".into(),
            window_aumid: None,
            process_aumid: None,
            title: "Friends List".into(),
            app_name: "Steam".into(),
            exe_path: Some(PathBuf::from(r"C:\Program Files (x86)\Steam\steam.exe")),
            profile_directory: None,
            is_minimized: false,
        },
    ];

    let merged = merge_pinned_and_running(&pinned, &running, 501, &HashSet::new());
    assert_eq!(merged.len(), 1);
    assert_eq!(merged[0].title, "Steam");
    assert!(merged[0].is_pinned);
    assert!(merged[0].is_running);
    assert!(merged[0].is_active);
    assert_eq!(merged[0].hwnds, vec![501, 502]);
    assert_eq!(merged[0].windows.len(), 2);

    // Unpinned case: steamwebhelper arrives BEFORE steam.exe -> still single "Steam" icon!
    let merged_unpinned = merge_pinned_and_running(&[], &running, 501, &HashSet::new());
    assert_eq!(merged_unpinned.len(), 1);
    assert_eq!(merged_unpinned[0].title, "Steam");
    assert_eq!(
        merged_unpinned[0].exe_path,
        Some(PathBuf::from(r"C:\Program Files (x86)\Steam\steam.exe"))
    );
    assert_eq!(merged_unpinned[0].hwnds, vec![501, 502]);
}

#[test]
fn format_macos_datetime_produces_expected_string() {
    assert_eq!(
        format_macos_datetime(11, 25, 3, 9, 10),
        "11月25日 周三 09:10"
    );
    assert_eq!(
        format_macos_datetime(1, 5, 0, 23, 5),
        "1月5日 周日 23:05"
    );
    assert_eq!(
        format_macos_datetime_parts(11, 26, 4, 10, 31, true),
        "11月26日 周四 10:31"
    );
    assert_eq!(
        format_macos_datetime_parts(11, 26, 4, 10, 31, false),
        "Thu Nov 26  10:31"
    );

    let live_zh = format_macos_datetime_localized(true);
    let live_en = format_macos_datetime_localized(false);
    assert!(live_zh.contains('月') && live_zh.contains('日') && live_zh.contains(':'));
    assert!(live_en.contains("  ") && live_en.contains(':'));
    let _ = detect_system_locale_is_zh();
}

#[test]
fn rect_covers_monitor_distinguishes_fullscreen_from_menubar_maximized() {
    let mon = (0, 0, 2560, 1440);
    // True F11 / borderless fullscreen
    assert!(rect_covers_monitor((0, 0, 2560, 1440), mon));
    assert!(rect_covers_monitor((-8, -8, 2568, 1448), mon));
    // Maximized window below 28 DIP (42px @ 150% DPI) MenuBar work area (even with -8px DWM frame)
    assert!(!rect_covers_monitor((-8, 34, 2568, 1448), mon));
    // Maximized window above native taskbar
    assert!(!rect_covers_monitor((-8, -8, 2568, 1392), mon));

    let fg = get_foreground_info().hwnd;
    if fg != 0 {
        assert!(!is_primary_monitor_fullscreen(&[fg]));
    }
}

#[test]
fn fullscreen_candidate_rejects_tool_captioned_and_screenshot_overlays() {
    let mon = (0, 0, 2560, 1440);
    // True borderless game/video -> accepted
    assert!(is_fullscreen_window_candidate(
        "UnrealWindow",
        "game.exe",
        0x9600_0000, // WS_POPUP | WS_VISIBLE (no WS_CAPTION)
        0,
        mon,
        mon,
    ));
    // Window with WS_EX_TOOLWINDOW -> rejected
    assert!(!is_fullscreen_window_candidate(
        "Overlay",
        "app.exe",
        0x9600_0000,
        WS_EX_TOOLWINDOW.0,
        mon,
        mon,
    ));
    // Window retaining WS_CAPTION -> rejected
    assert!(!is_fullscreen_window_candidate(
        "Chrome_WidgetWin_1",
        "chrome.exe",
        0x16CF_0000 | WS_CAPTION.0,
        0,
        mon,
        mon,
    ));
    // Snipping Tool / PixPin / ScreenClippingHost -> rejected
    assert!(!is_fullscreen_window_candidate(
        "Windows.UI.Core.CoreWindow",
        "ScreenClippingHost.exe",
        0x9600_0000,
        0,
        mon,
        mon,
    ));
    assert!(!is_fullscreen_window_candidate(
        "Qt6Widget",
        "PixPin.exe",
        0x9600_0000,
        0,
        mon,
        mon,
    ));
}

#[test]
fn multi_profile_chrome_pins_do_not_collapse_across_profiles() {
    assert_eq!(
        extract_profile_directory_arg(r#""C:\Chrome\chrome.exe" --profile-directory="Profile 1" --new-window"#),
        Some("profile 1".to_string())
    );
    assert_eq!(
        extract_profile_directory_arg(r"--profile-directory=Default"),
        Some("default".to_string())
    );

    let chrome_exe = r"C:\Program Files\Google\Chrome\chrome.exe";
    let pinned = vec![
        PinnedShortcut {
            app_id: format!(r"{}::profile=default", chrome_exe.to_ascii_lowercase()),
            title: "Chrome Personal".into(),
            exe_path: Some(PathBuf::from(chrome_exe)),
            launch_path: PathBuf::from(r"C:\Pins\ChromePersonal.lnk"),
            profile_directory: Some("default".into()),
        },
        PinnedShortcut {
            app_id: format!(r"{}::profile=profile 1", chrome_exe.to_ascii_lowercase()),
            title: "Chrome Work".into(),
            exe_path: Some(PathBuf::from(chrome_exe)),
            launch_path: PathBuf::from(r"C:\Pins\ChromeWork.lnk"),
            profile_directory: Some("profile 1".into()),
        },
    ];
    let running = vec![
        RunningWindowInfo {
            hwnd: 1001,
            app_id: "Chrome".into(),
            window_aumid: None,
            process_aumid: None,
            title: "Work Docs".into(),
            app_name: "Chrome".into(),
            exe_path: Some(PathBuf::from(chrome_exe)),
            profile_directory: Some("Profile 1".into()),
            is_minimized: false,
        },
        RunningWindowInfo {
            hwnd: 1002,
            app_id: "Chrome".into(),
            window_aumid: None,
            process_aumid: None,
            title: "Personal".into(),
            app_name: "Chrome".into(),
            exe_path: Some(PathBuf::from(chrome_exe)),
            profile_directory: Some("Default".into()),
            is_minimized: false,
        },
    ];
    let merged = merge_pinned_and_running(&pinned, &running, 1001, &HashSet::new());
    assert_eq!(merged.len(), 2);
    assert_eq!(merged[0].hwnds, vec![1002]);
    assert!(!merged[0].is_active);
    assert_eq!(merged[1].hwnds, vec![1001]);
    assert!(merged[1].is_active);
}

#[test]
fn smart_dodge_geometry_rules_maximized_fullheight_and_overlap() {
    let ctx = DockDodgeContext {
        monitor_rc: ScreenRectPx::new(0, 0, 1920, 1080),
        menubar_height_phys: 28,
        dock_resting_x_range: (660, 1260),
        dock_resting_bar_height_phys: 70, // safe zone top = 1080 - 70 = 1010
    };

    // Empty (desktop / all minimized) -> do not dodge.
    assert!(!evaluate_should_dodge_windows(&ctx, &[]));

    // Normal floating window cleanly above Dock -> do not dodge.
    let floating_clear = DodgeWindowCandidate {
        hwnd: 1,
        is_foreground: true,
        is_zoomed: false,
        is_on_primary_monitor: true,
        frame_rect: ScreenRectPx::new(400, 120, 1500, 960),
    };
    assert!(!evaluate_should_dodge_windows(&ctx, &[floating_clear]));

    // Exact boundary (`bottom == 1010`, not strictly greater) -> do not dodge.
    let exact_edge = DodgeWindowCandidate {
        frame_rect: ScreenRectPx::new(700, 200, 1200, 1010),
        ..floating_clear
    };
    assert!(!evaluate_should_dodge_windows(&ctx, &[exact_edge]));

    // 1px encroachment (`bottom == 1011 > 1010`) intersecting Dock horizontally -> dodge!
    let overlap_1px = DodgeWindowCandidate {
        frame_rect: ScreenRectPx::new(700, 200, 1200, 1011),
        ..floating_clear
    };
    assert!(evaluate_should_dodge_windows(&ctx, &[overlap_1px]));

    // Bottom-left window below safe zone Y, but completely LEFT of Dock resting pill -> do not dodge.
    let bottom_left_clear = DodgeWindowCandidate {
        frame_rect: ScreenRectPx::new(20, 400, 660, 1075),
        ..floating_clear
    };
    assert!(!evaluate_should_dodge_windows(&ctx, &[bottom_left_clear]));

    // Bottom-right window completely RIGHT of Dock resting pill -> do not dodge.
    let bottom_right_clear = DodgeWindowCandidate {
        frame_rect: ScreenRectPx::new(1260, 400, 1900, 1075),
        ..floating_clear
    };
    assert!(!evaluate_should_dodge_windows(&ctx, &[bottom_right_clear]));

    // Maximized (`IsZoomed`) foreground window -> dodge!
    let zoomed_fg = DodgeWindowCandidate {
        hwnd: 2,
        is_foreground: true,
        is_zoomed: true,
        is_on_primary_monitor: true,
        frame_rect: ScreenRectPx::new(0, 28, 1920, 1080),
    };
    assert!(evaluate_should_dodge_windows(&ctx, &[zoomed_fg]));

    // Non-zoomed borderless window spanning work-area height (`top <= 28 + 2`, `bottom >= 1080 - 2`) -> dodge!
    let full_work_height = DodgeWindowCandidate {
        hwnd: 3,
        is_foreground: true,
        is_zoomed: false,
        is_on_primary_monitor: true,
        frame_rect: ScreenRectPx::new(0, 30, 960, 1078),
    };
    assert!(evaluate_should_dodge_windows(&ctx, &[full_work_height]));

    // Topmost visible maximized window on primary while foreground is on secondary monitor -> dodge!
    let secondary_fg = DodgeWindowCandidate {
        hwnd: 4,
        is_foreground: true,
        is_zoomed: false,
        is_on_primary_monitor: false,
        frame_rect: ScreenRectPx::new(1920, 100, 3200, 900),
    };
    let primary_topmost_zoomed = DodgeWindowCandidate {
        hwnd: 5,
        is_foreground: false,
        is_zoomed: true,
        is_on_primary_monitor: true,
        frame_rect: ScreenRectPx::new(0, 28, 1920, 1080),
    };
    assert!(evaluate_should_dodge_windows(
        &ctx,
        &[secondary_fg, primary_topmost_zoomed]
    ));

    // Maximized window ONLY on secondary monitor (nothing on primary) -> do not dodge primary Dock.
    let secondary_zoomed = DodgeWindowCandidate {
        hwnd: 6,
        is_foreground: true,
        is_zoomed: true,
        is_on_primary_monitor: false,
        frame_rect: ScreenRectPx::new(1920, 0, 3840, 1080),
    };
    assert!(!evaluate_should_dodge_windows(&ctx, &[secondary_zoomed]));
}

#[test]
fn system_status_query_succeeds() {
    let status = get_system_status();
    assert!(status.memory_total_mb > 0);
    assert!(status.memory_load_percent <= 100);
    assert!(!status.formatted_datetime.is_empty());
    if let Some(pct) = status.battery_percent {
        assert!(pct <= 100);
    }
    if let Some(vol) = status.volume_percent {
        assert!(vol <= 100);
    }
}

use crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK as LIVE_TRACKER_TEST_LOCK;

#[test]
fn window_tracker_starts_scans_and_drops_cleanly() {
    let _serial = LIVE_TRACKER_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    assert!(!is_manageable_foreground_window(0));
    assert!(is_shell_desktop_or_taskbar_class("Progman"));
    assert!(is_shell_desktop_or_taskbar_class("WorkerW"));
    assert!(is_shell_desktop_or_taskbar_class(
        "TopLevelWindowForOverflowXamlIsland"
    ));
    assert!(!is_shell_desktop_or_taskbar_class("Chrome_WidgetWin_1"));

    let tracker = WindowTracker::start().expect("WindowTracker should start");
    let snap = tracker.snapshot();
    assert!(snap.revision >= 1);
    if snap.foreground.hwnd != 0 {
        assert!(!snap.foreground.app_name.is_empty());
    } else {
        assert!(snap.foreground.app_name.is_empty());
    }
    drop(tracker);
}

#[test]
fn geometry_win_event_classification_matches_spec() {
    let geometry_events = [
        EVENT_OBJECT_LOCATIONCHANGE,
        EVENT_SYSTEM_MOVESIZEEND,
        EVENT_SYSTEM_MINIMIZESTART,
        EVENT_SYSTEM_MINIMIZEEND,
    ];
    for ev in geometry_events {
        assert!(
            is_geometry_win_event(ev),
            "expected event {ev:#x} to be classified as geometry event"
        );
        assert!(
            !is_lifecycle_win_event(ev),
            "geometry event {ev:#x} must not overlap lifecycle events"
        );
    }

    let non_geometry_events = [
        EVENT_SYSTEM_FOREGROUND,
        EVENT_OBJECT_SHOW,
        EVENT_OBJECT_HIDE,
        EVENT_OBJECT_NAMECHANGE,
        EVENT_OBJECT_CLOAKED,
        EVENT_OBJECT_UNCLOAKED,
        0,
    ];
    for ev in non_geometry_events {
        assert!(
            !is_geometry_win_event(ev),
            "expected event {ev:#x} NOT to be classified as geometry event"
        );
    }
}

#[test]
fn geometry_coalescer_leading_and_trailing_edges() {
    let mut coalescer = GeometryCoalescer::default();

    // Single event: leading edge fires immediately; expiry with no trailing event is a no-op.
    assert!(coalescer.on_event());
    assert!(!coalescer.on_timer_elapsed());

    // Next isolated event: leading edge fires immediately again.
    assert!(coalescer.on_event());
    // Burst during active 40ms coalesce window: all suppressed into a single trailing flag.
    for _ in 0..5 {
        assert!(!coalescer.on_event());
    }
    // Timer expiry emits exactly one trailing invocation, then resets cleanly.
    assert!(coalescer.on_timer_elapsed());
    assert!(!coalescer.on_timer_elapsed());

    // Subsequent event after quiet period triggers leading edge again.
    assert!(coalescer.on_event());
}

#[test]
fn window_tracker_start_with_callbacks_invokes_geometry_callback_and_drops_cleanly() {
    use std::sync::atomic::AtomicUsize;

    let _serial = LIVE_TRACKER_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let change_hits = Arc::new(AtomicUsize::new(0));
    let geo_hits = Arc::new(AtomicUsize::new(0));
    let (geo_tx, geo_rx) = mpsc::channel::<usize>();

    let change_hits_cb = Arc::clone(&change_hits);
    let geo_hits_cb = Arc::clone(&geo_hits);
    let tracker = WindowTracker::start_with_callbacks(
        move |_snap| {
            change_hits_cb.fetch_add(1, Ordering::AcqRel);
        },
        move || {
            let n = geo_hits_cb.fetch_add(1, Ordering::AcqRel) + 1;
            let _ = geo_tx.send(n);
        },
    )
    .expect("WindowTracker::start_with_callbacks should start");

    assert!(tracker.hwnd != 0);
    let snap = tracker.snapshot();
    assert!(snap.revision >= 1);

    // 1) Pure EVENT_OBJECT_LOCATIONCHANGE route (WM_TRACKER_GEOMETRY) invokes leading edge.
    let before_loc = geo_hits.load(Ordering::Acquire);
    unsafe {
        let _ = PostMessageW(
            Some(HWND(tracker.hwnd as *mut c_void)),
            WM_TRACKER_GEOMETRY,
            WPARAM(EVENT_OBJECT_LOCATIONCHANGE as usize),
            LPARAM(0),
        );
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut after_loc = geo_hits.load(Ordering::Acquire);
    while after_loc <= before_loc {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out waiting for leading geometry callback on WM_TRACKER_GEOMETRY"
        );
        let _ = geo_rx.recv_timeout(remaining);
        after_loc = geo_hits.load(Ordering::Acquire);
    }

    // 2) Rapid burst within coalesce window produces a trailing-edge callback.
    let before_burst = geo_hits.load(Ordering::Acquire);
    for _ in 0..3 {
        unsafe {
            let _ = PostMessageW(
                Some(HWND(tracker.hwnd as *mut c_void)),
                WM_TRACKER_GEOMETRY,
                WPARAM(EVENT_OBJECT_LOCATIONCHANGE as usize),
                LPARAM(0),
            );
        }
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut after_burst = geo_hits.load(Ordering::Acquire);
    while after_burst <= before_burst {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out waiting for trailing coalesced geometry callback"
        );
        let _ = geo_rx.recv_timeout(remaining);
        after_burst = geo_hits.load(Ordering::Acquire);
    }

    // 3) EVENT_SYSTEM_MOVESIZEEND on WM_TRACKER_WINEVENT ALSO triggers geometry callback
    //    even when the dock snapshot has not changed.
    thread::sleep(Duration::from_millis(GEOMETRY_COALESCE_MS as u64 + 25));
    let before_movesize = geo_hits.load(Ordering::Acquire);
    unsafe {
        let _ = PostMessageW(
            Some(HWND(tracker.hwnd as *mut c_void)),
            WM_TRACKER_WINEVENT,
            WPARAM(EVENT_SYSTEM_MOVESIZEEND as usize),
            LPARAM(0),
        );
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut after_movesize = geo_hits.load(Ordering::Acquire);
    while after_movesize <= before_movesize {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out waiting for geometry callback on EVENT_SYSTEM_MOVESIZEEND"
        );
        let _ = geo_rx.recv_timeout(remaining);
        after_movesize = geo_hits.load(Ordering::Acquire);
    }

    drop(tracker);
    assert_eq!(
        *tracker_hwnd_slot().lock().unwrap_or_else(|e| e.into_inner()),
        0,
        "tracker HWND slot must clear cleanly on drop"
    );
}

#[test]
fn usable_desktop_rect_respects_autohide_and_resize_duration() {
    let mon = RECT {
        left: 0,
        top: 0,
        right: 2560,
        bottom: 1440,
    };
    // Dock visible: deducts top MenuBar (42px) and bottom Dock reserve (105px).
    let u_vis = usable_desktop_rect(mon, 42, 105, false);
    assert_eq!(
        (u_vis.left, u_vis.top, u_vis.right, u_vis.bottom),
        (0, 42, 2560, 1335)
    );
    // Dock auto-hide: bottom expands to full monitor bottom (1440px).
    let u_hide = usable_desktop_rect(mon, 42, 105, true);
    assert_eq!(
        (u_hide.left, u_hide.top, u_hide.right, u_hide.bottom),
        (0, 42, 2560, 1440)
    );

    let fill = compute_usable_desktop_window_rect(u_vis, DesktopWindowPlacement::Fill, (0, 0, 0, 0));
    assert_eq!((fill.left, fill.top, fill.right, fill.bottom), (0, 42, 2560, 1335));

    let from = RECT {
        left: 100,
        top: 100,
        right: 700,
        bottom: 500,
    };
    let dur_normal = compute_window_resize_duration_ms(from, fill, 96, false);
    assert!((DEFAULT_WINDOW_RESIZE_MIN_MS..=DEFAULT_WINDOW_RESIZE_MAX_MS).contains(&dur_normal));
    assert_eq!(compute_window_resize_duration_ms(from, fill, 96, true), 0);

    let anim = WindowResizeAnimator::new(from, fill, 200, 1000);
    assert_eq!(anim.sample(1000).0, from);
    assert!(!anim.sample(1100).1);
    assert_eq!(anim.sample(1200), (fill, true));
}

#[test]
fn usable_desktop_rect_for_monitor_deducts_dock_only_on_active_dock_monitor() {
    let primary_hmon: isize = 0x1001;
    let right_hmon: isize = 0x2002;
    let mon_primary = RECT {
        left: 0,
        top: 0,
        right: 2560,
        bottom: 1440,
    };
    let mon_right = RECT {
        left: 2560,
        top: 0,
        right: 4480,
        bottom: 1080,
    };
    // Primary @ 150% (menubar=42, dock=105), Right @ 100% (menubar=28, dock=70).
    // 1. Dock on primary: primary deducts 105px, right reaches full 1080px!
    let p_when_dock_primary =
        usable_desktop_rect_for_monitor(primary_hmon, mon_primary, primary_hmon, 42, 105, false);
    let r_when_dock_primary =
        usable_desktop_rect_for_monitor(right_hmon, mon_right, primary_hmon, 28, 70, false);
    assert_eq!(
        (
            p_when_dock_primary.left,
            p_when_dock_primary.top,
            p_when_dock_primary.right,
            p_when_dock_primary.bottom
        ),
        (0, 42, 2560, 1335)
    );
    assert_eq!(
        (
            r_when_dock_primary.left,
            r_when_dock_primary.top,
            r_when_dock_primary.right,
            r_when_dock_primary.bottom
        ),
        (2560, 28, 4480, 1080)
    );

    // 2. Dock migrated to right: primary expands flush to 1440px, right deducts 70px -> 1010px!
    let p_when_dock_right =
        usable_desktop_rect_for_monitor(primary_hmon, mon_primary, right_hmon, 42, 105, false);
    let r_when_dock_right =
        usable_desktop_rect_for_monitor(right_hmon, mon_right, right_hmon, 28, 70, false);
    assert_eq!(
        (
            p_when_dock_right.left,
            p_when_dock_right.top,
            p_when_dock_right.right,
            p_when_dock_right.bottom
        ),
        (0, 42, 2560, 1440)
    );
    assert_eq!(
        (
            r_when_dock_right.left,
            r_when_dock_right.top,
            r_when_dock_right.right,
            r_when_dock_right.bottom
        ),
        (2560, 28, 4480, 1010)
    );

    // 3. Auto-hide enabled on active Dock monitor -> bottom is full monitor height too.
    let r_autohide =
        usable_desktop_rect_for_monitor(right_hmon, mon_right, right_hmon, 28, 70, true);
    assert_eq!(r_autohide.bottom, 1080);

    // 4. Per-monitor fullscreen isolation helper.
    assert!(is_monitor_fullscreen(right_hmon, &[right_hmon]));
    assert!(!is_monitor_fullscreen(primary_hmon, &[right_hmon]));
    assert!(!is_monitor_fullscreen(0, &[right_hmon]));
}

#[test]
fn maximized_only_dodge_ignores_floating_manual_drag_into_dock_strip() {
    let ctx = DockDodgeContext {
        monitor_rc: ScreenRectPx::new(0, 0, 1920, 1080),
        menubar_height_phys: 28,
        dock_resting_x_range: (660, 1260),
        dock_resting_bar_height_phys: 70,
    };
    let manually_dragged_floating = DodgeWindowCandidate {
        hwnd: 1,
        is_foreground: true,
        is_zoomed: false,
        is_on_primary_monitor: true,
        frame_rect: ScreenRectPx::new(500, 300, 1400, 1075),
    };
    // Floating window dragged into bottom Dock zone must NOT trigger Dock auto-hide!
    assert!(!evaluate_should_dodge_maximized_windows(
        &ctx,
        &[manually_dragged_floating],
        true
    ));

    let maximized = DodgeWindowCandidate {
        is_zoomed: true,
        frame_rect: ScreenRectPx::new(0, 28, 1920, 1080),
        ..manually_dragged_floating
    };
    assert!(evaluate_should_dodge_maximized_windows(&ctx, &[maximized], true));
    assert!(!evaluate_should_dodge_maximized_windows(&ctx, &[maximized], false));
}

#[test]
fn select_next_cycle_window_filters_same_app_non_minimized_non_hidden_non_fullscreen() {
    let candidates = vec![
        CycleWindowCandidate {
            hwnd: 10,
            pid: 100,
            app_id: "code".into(),
            monitor_id: 1,
            is_visible: true,
            is_minimized: false,
            is_hidden: false,
            is_fullscreen: false,
        },
        CycleWindowCandidate {
            hwnd: 20,
            pid: 100,
            app_id: "code".into(),
            monitor_id: 1,
            is_visible: true,
            is_minimized: true, // excluded
            is_hidden: false,
            is_fullscreen: false,
        },
        CycleWindowCandidate {
            hwnd: 30,
            pid: 100,
            app_id: "code".into(),
            monitor_id: 1,
            is_visible: true,
            is_minimized: false,
            is_hidden: true, // excluded
            is_fullscreen: false,
        },
        CycleWindowCandidate {
            hwnd: 40,
            pid: 100,
            app_id: "code".into(),
            monitor_id: 1,
            is_visible: true,
            is_minimized: false,
            is_hidden: false,
            is_fullscreen: true, // excluded
        },
        CycleWindowCandidate {
            hwnd: 50,
            pid: 200,
            app_id: "chrome".into(), // other app excluded
            monitor_id: 1,
            is_visible: true,
            is_minimized: false,
            is_hidden: false,
            is_fullscreen: false,
        },
        CycleWindowCandidate {
            hwnd: 60,
            pid: 100,
            app_id: "code".into(),
            monitor_id: 1,
            is_visible: true,
            is_minimized: false,
            is_hidden: false,
            is_fullscreen: false,
        },
        CycleWindowCandidate {
            hwnd: 70,
            pid: 100,
            app_id: "code".into(),
            monitor_id: 1,
            is_visible: true,
            is_minimized: false,
            is_hidden: false,
            is_fullscreen: false,
        },
    ];

    assert_eq!(select_next_cycle_window(&candidates, 10, false), Some(60));
    assert_eq!(select_next_cycle_window(&candidates, 60, false), Some(70));
    assert_eq!(select_next_cycle_window(&candidates, 70, false), Some(10));
    assert_eq!(select_next_cycle_window(&candidates, 10, true), Some(70));
}

#[test]
fn window_tracker_shell_change_callback_fires_and_followups_cleanly() {
    use std::sync::atomic::AtomicUsize;

    let _serial = LIVE_TRACKER_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_cb = Arc::clone(&hits);
    let tracker = WindowTracker::start_with_all_callbacks(
        |_| {},
        || {},
        move || {
            hits_cb.fetch_add(1, Ordering::AcqRel);
        },
    )
    .expect("WindowTracker::start_with_all_callbacks should succeed");
    assert_ne!(tracker.hwnd, 0);

    unsafe {
        PostMessageW(
            Some(HWND(tracker.hwnd as *mut c_void)),
            WM_TRACKER_SHELL_CHANGE,
            WPARAM(0),
            LPARAM(0),
        )
        .expect("post synthetic WM_TRACKER_SHELL_CHANGE");
    }

    // Expect both the initial ~80ms coalesced notification AND the ~300ms follow-up pass.
    let mut count = 0;
    for _ in 0..30 {
        thread::sleep(Duration::from_millis(25));
        count = hits.load(Ordering::Acquire);
        if count >= 2 {
            break;
        }
    }
    assert!(
        count >= 2,
        "expected coalesced + 300ms follow-up Recycle Bin shell change callbacks, got {count}"
    );
    drop(tracker);
    assert_eq!(
        Arc::strong_count(&hits),
        1,
        "TrackerWindowState and its callback Arcs must be freed when WindowTracker drops"
    );
}

#[test]
fn cached_audio_endpoint_retains_sta_when_outer_sta_guard_drops_early() {
    use windows::Win32::System::Com::{
        APTTYPE, APTTYPE_MAINSTA, APTTYPE_STA, APTTYPEQUALIFIER, APTTYPEQUALIFIER_IMPLICIT_MTA,
        CoGetApartmentType,
    };

    let explicit_apt = || -> Option<APTTYPE> {
        let mut apt = APTTYPE::default();
        let mut qual = APTTYPEQUALIFIER::default();
        unsafe { CoGetApartmentType(&mut apt, &mut qual) }.ok()?;
        (qual != APTTYPEQUALIFIER_IMPLICIT_MTA).then_some(apt)
    };

    thread::spawn(move || {
        assert_eq!(explicit_apt(), None);
        let retained_guard;
        {
            let _outer_sta = ComGuard::init_sta();
            retained_guard = ComGuard::init_mta_or_retain();
        }
        let retained = explicit_apt()
            .expect("STA refcount must be retained after scoped outer ComGuard::init_sta drops");
        assert!(retained == APTTYPE_STA || retained == APTTYPE_MAINSTA);

        drop(retained_guard);
        assert_eq!(
            explicit_apt(),
            None,
            "STA refcount must drop to zero once inner retained ComGuard drops"
        );
    })
    .join()
    .expect("scoped STA retention test panicked");
}

#[test]
fn needs_liveness_rescan_detects_closed_window_immediately() {
    let dead_snap = RwLock::new(DockSnapshot {
        apps: vec![DockAppEntry {
            app_id: "ghost.exe".into(),
            title: "Ghost".into(),
            exe_path: None,
            launch_path: None,
            hwnds: vec![0x7FFF_DEAD],
            windows: vec![DockWindowItem {
                hwnd: 0x7FFF_DEAD,
                title: "Closed Window".into(),
                is_active: false,
                is_minimized: false,
            }],
            is_pinned: false,
            is_running: true,
            is_active: false,
            is_flashing: false,
            unread_count: 0,
            first_seen_seq: 1,
        }],
        foreground: ForegroundInfo::default(),
        revision: 1,
    });
    assert!(
        needs_liveness_rescan(&dead_snap),
        "needs_liveness_rescan must flag dead tracked HWND immediately"
    );
}

#[test]
fn tracker_wnd_proc_survives_reentrant_destroy_and_callback_panic_without_uaf() {
    use std::sync::atomic::{AtomicIsize, AtomicUsize};

    struct DropCanary(Arc<AtomicUsize>);
    impl Drop for DropCanary {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::AcqRel);
        }
    }

    let _serial = LIVE_TRACKER_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    let class_name = w!("RuneMacShellWindowTracker");
    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(tracker_wnd_proc),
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
            w!("TrackerReentrantDestroyTest"),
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
        .expect("CreateWindowExW(TrackerReentrantDestroyTest)")
    };

    let drops = Arc::new(AtomicUsize::new(0));
    let geom_canary = DropCanary(Arc::clone(&drops));
    let shell_canary = DropCanary(Arc::clone(&drops));
    let geom_panics = Arc::new(AtomicUsize::new(0));
    let geom_panics_cb = Arc::clone(&geom_panics);
    let target_hwnd = Arc::new(AtomicIsize::new(hwnd.0 as isize));
    let target_hwnd_cb = Arc::clone(&target_hwnd);

    let state = Rc::new(TrackerWindowState {
        wm_shellhook: 0,
        snapshot: Arc::new(RwLock::new(DockSnapshot::default())),
        on_change: None,
        on_geometry_change: Some(Arc::new(move || {
            let _ = &geom_canary;
            geom_panics_cb.fetch_add(1, Ordering::AcqRel);
            panic!("synthetic geometry callback panic across tracker_wnd_proc FFI");
        })),
        on_shell_change: Some(Arc::new(move || {
            let _ = &shell_canary;
            let raw = target_hwnd_cb.load(Ordering::Acquire);
            // Re-entrantly send another message AND destroy `hwnd` inside callback while
            // `WM_TRACKER_SHELL_CHANGE` is still on the stack!
            unsafe {
                let h = HWND(raw as *mut c_void);
                let _ = tracker_wnd_proc(h, WM_PAINT, WPARAM(0), LPARAM(0));
                let _ = DestroyWindow(h);
            }
        })),
        on_flash: None,
        refresh_pending: Arc::new(AtomicBool::new(false)),
        inner: RefCell::new(TrackerMutableState {
            pinned: Vec::new(),
            order_tracker: DockOrderTracker::new(),
            flashing_hwnds: HashSet::new(),
            timer_armed: false,
            shell_change_timer_armed: false,
            lifecycle_timer_armed: false,
            lifecycle_trailing_dirty: false,
            frame_coalescer: WinEventFrameCoalescer::default(),
            geometry_coalescer: GeometryCoalescer::default(),
            last_geometry_rects: HashMap::new(),
        }),
    });
    unsafe {
        store_tracker_state(hwnd, state);
    }

    // 1. Panicking `on_geometry_change` inside `extern "system" fn tracker_wnd_proc` must be
    //    caught cleanly without aborting or leaking borrows.
    unsafe {
        let _ = tracker_wnd_proc(hwnd, WM_TRACKER_GEOMETRY, WPARAM(0), LPARAM(0));
        let _ = KillTimer(Some(hwnd), GEOMETRY_TIMER_ID);
    }
    assert_eq!(geom_panics.load(Ordering::Acquire), 1);
    assert_eq!(drops.load(Ordering::Acquire), 0);

    // 2. Re-entrant `DestroyWindow(hwnd)` inside `on_shell_change` must NOT UAF or double-free
    //    when `WM_TRACKER_SHELL_CHANGE` resumes after the callback!
    unsafe {
        let _ = tracker_wnd_proc(hwnd, WM_TRACKER_SHELL_CHANGE, WPARAM(0), LPARAM(0));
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
        drops.load(Ordering::Acquire),
        2,
        "both callback DropCanaries in TrackerWindowState must drop once after reentrant DestroyWindow"
    );
}

#[test]
fn win_event_window_filter_and_geometry_rect_dedup() {
    // Hidden, minimized (when required), tool windows, and non-APPWINDOW owned windows are ignored.
    assert!(should_ignore_win_event_window(false, false, 0, false, true));
    assert!(should_ignore_win_event_window(true, true, 0, false, true));
    assert!(!should_ignore_win_event_window(true, true, 0, false, false));
    assert!(should_ignore_win_event_window(
        true,
        false,
        WS_EX_TOOLWINDOW.0,
        false,
        true
    ));
    assert!(should_ignore_win_event_window(true, false, 0, true, true));
    assert!(!should_ignore_win_event_window(
        true,
        false,
        WS_EX_APPWINDOW.0,
        true,
        true
    ));
    assert!(!should_ignore_win_event_window(true, false, 0, false, true));

    let mut rects = HashMap::new();
    // First observation records rect and signals change.
    assert_eq!(
        record_geometry_rect_change(&mut rects, 0x100, (10, 20, 810, 620)),
        (true, true)
    );
    // Identical rect (no-op LOCATIONCHANGE noise) is completely suppressed.
    assert_eq!(
        record_geometry_rect_change(&mut rects, 0x100, (10, 20, 810, 620)),
        (false, false)
    );
    // Pure drag translation changes rect without changing size (skips mid-drag PrintWindow).
    assert_eq!(
        record_geometry_rect_change(&mut rects, 0x100, (50, 60, 850, 660)),
        (true, false)
    );
    // Resize / maximize changes both rect and size (triggers Genie pre-capture refresh).
    assert_eq!(
        record_geometry_rect_change(&mut rects, 0x100, (0, 0, 1920, 1080)),
        (true, true)
    );
}

#[test]
fn query_process_exe_and_aumid_cache_returns_consistent_identity_for_self() {
    let self_pid = unsafe { GetCurrentProcessId() };
    let first = query_process_exe_and_aumid(self_pid);
    assert!(first.0.is_some(), "current test process must resolve exe path");
    for _ in 0..10 {
        let next = query_process_exe_and_aumid(self_pid);
        assert_eq!(next, first);
    }
}

#[test]
fn hshell_flash_distinguishes_0x8006_from_plain_redraw_and_emits_on_flash_callback() {
    let _serial = LIVE_TRACKER_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    assert_eq!(HSHELL_FLASH_CODE, 0x8006);
    assert!(is_shell_flash_code(0x8006));
    assert!(!is_shell_flash_code(HSHELL_REDRAW));
    assert!(!is_shell_flash_code(HSHELL_WINDOWACTIVATED));
    assert!(!is_shell_flash_code(HSHELL_RUDEAPPACTIVATED));

    let snap = DockSnapshot {
        apps: vec![
            DockAppEntry {
                app_id: "chat.app".into(),
                title: "Chat".into(),
                exe_path: Some(PathBuf::from(r"C:\Apps\Chat\chat.exe")),
                launch_path: None,
                hwnds: vec![0x1111],
                windows: vec![DockWindowItem {
                    hwnd: 0x1111,
                    title: "Chat".into(),
                    is_active: false,
                    is_minimized: false,
                }],
                is_pinned: true,
                is_running: true,
                is_active: false,
                is_flashing: false,
                unread_count: 0,
                first_seen_seq: 0,
            },
            DockAppEntry {
                app_id: "active.app".into(),
                title: "Active".into(),
                exe_path: Some(PathBuf::from(r"C:\Apps\Active\active.exe")),
                launch_path: None,
                hwnds: vec![0x2222, 0x2223],
                windows: vec![],
                is_pinned: false,
                is_running: true,
                is_active: true,
                is_flashing: false,
                unread_count: 0,
                first_seen_seq: 1,
            },
        ],
        foreground: ForegroundInfo {
            app_name: "Active".into(),
            window_title: "Active".into(),
            process_name: "active.exe".into(),
            hwnd: 0x2222,
        },
        revision: 1,
    };

    // Background app resolves cleanly with app_id.
    assert_eq!(
        resolve_flash_event_for_snapshot(&snap, 0x1111),
        Some(WindowFlashEvent {
            hwnd: 0x1111,
            app_id: Some("chat.app".into()),
        })
    );
    // Foreground window and sibling window of active app are suppressed.
    assert_eq!(resolve_flash_event_for_snapshot(&snap, 0x2222), None);
    assert_eq!(resolve_flash_event_for_snapshot(&snap, 0x2223), None);
    assert_eq!(resolve_flash_event_for_snapshot(&snap, 0), None);

    // Exercise live `tracker_wnd_proc` dispatch with synthetic `WM_SHELLHOOK`:
    // `HSHELL_REDRAW` (0x0006) must NOT fire `on_flash`, while `HSHELL_FLASH` (0x8006) MUST
    // fire `on_flash` repeatedly even on subsequent pulses while already in `flashing_hwnds`.
    let class_name = w!("RuneMacShellFlashHookTest");
    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(tracker_wnd_proc),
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
            w!("FlashHookTest"),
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
        .expect("CreateWindowExW(FlashHookTest)")
    };

    let received = Arc::new(Mutex::new(Vec::<WindowFlashEvent>::new()));
    let received_cb = Arc::clone(&received);
    let synthetic_shellhook = WM_USER + 0x555;

    let state = Rc::new(TrackerWindowState {
        wm_shellhook: synthetic_shellhook,
        snapshot: Arc::new(RwLock::new(snap)),
        on_change: None,
        on_geometry_change: None,
        on_shell_change: None,
        on_flash: Some(Arc::new(move |ev: &WindowFlashEvent| {
            received_cb.lock().unwrap().push(ev.clone());
        })),
        refresh_pending: Arc::new(AtomicBool::new(false)),
        inner: RefCell::new(TrackerMutableState {
            pinned: Vec::new(),
            order_tracker: DockOrderTracker::new(),
            flashing_hwnds: HashSet::new(),
            timer_armed: false,
            shell_change_timer_armed: false,
            lifecycle_timer_armed: false,
            lifecycle_trailing_dirty: false,
            frame_coalescer: WinEventFrameCoalescer::default(),
            geometry_coalescer: GeometryCoalescer::default(),
            last_geometry_rects: HashMap::new(),
        }),
    });
    unsafe {
        store_tracker_state(hwnd, Rc::clone(&state));
        // 1. Plain `HSHELL_REDRAW` (0x0006): must NOT fire `on_flash` or mark flashing.
        let _ = tracker_wnd_proc(
            hwnd,
            synthetic_shellhook,
            WPARAM(HSHELL_REDRAW as usize),
            LPARAM(0x1111),
        );
        assert!(received.lock().unwrap().is_empty());
        assert!(!state.inner.borrow().flashing_hwnds.contains(&0x1111));

        // 2. Exact `HSHELL_FLASH` (0x8006) on background window: fires `on_flash` with app_id!
        let _ = tracker_wnd_proc(
            hwnd,
            synthetic_shellhook,
            WPARAM(HSHELL_FLASH_CODE as usize),
            LPARAM(0x1111),
        );
        assert_eq!(received.lock().unwrap().len(), 1);
        assert_eq!(
            received.lock().unwrap()[0],
            WindowFlashEvent {
                hwnd: 0x1111,
                app_id: Some("chat.app".into()),
            }
        );
        assert!(state.inner.borrow().flashing_hwnds.contains(&0x1111));

        // 3. Second `HSHELL_FLASH` pulse for the same already-flashing window still notifies
        //    `on_flash` so `shell-app` can evaluate its 5.0s debounce window!
        let _ = tracker_wnd_proc(
            hwnd,
            synthetic_shellhook,
            WPARAM(HSHELL_FLASH_CODE as usize),
            LPARAM(0x1111),
        );
        assert_eq!(received.lock().unwrap().len(), 2);

        // 4. `HSHELL_FLASH` on foreground/active app is suppressed.
        let _ = tracker_wnd_proc(
            hwnd,
            synthetic_shellhook,
            WPARAM(HSHELL_FLASH_CODE as usize),
            LPARAM(0x2222),
        );
        assert_eq!(received.lock().unwrap().len(), 2);

        let _ = KillTimer(Some(hwnd), REFRESH_TIMER_ID);
        let _ = DestroyWindow(hwnd);
    }
}

#[test]
fn dock_order_tracker_merge_with_recents_promotes_in_place_without_shifting_pins() {
    let pinned = vec![PinnedShortcut {
        app_id: "pinned.a".into(),
        title: "Pinned A".into(),
        exe_path: Some(PathBuf::from(r"C:\Apps\A\a.exe")),
        launch_path: PathBuf::from(r"C:\Pins\A.lnk"),
        profile_directory: None,
    }];
    let recents = vec![
        crate::dock_store::RecentAppRecord {
            app_id: "recent.one".into(),
            title: "Recent One".into(),
            exe_path: Some(PathBuf::from(r"C:\Apps\R1\r1.exe")),
            launch_path: Some(PathBuf::from(r"C:\Apps\R1\r1.exe")),
        },
        crate::dock_store::RecentAppRecord {
            app_id: "recent.two".into(),
            title: "Recent Two".into(),
            exe_path: Some(PathBuf::from(r"C:\Apps\R2\r2.exe")),
            launch_path: Some(PathBuf::from(r"C:\Apps\R2\r2.exe")),
        },
    ];

    let mut tracker = DockOrderTracker::new();
    let idle = tracker.merge_with_recents(&pinned, &recents, &[], 0, &HashSet::new());
    assert_eq!(idle.len(), 3);
    assert!(idle[0].is_pinned && !idle[0].is_running);
    assert!(!idle[1].is_pinned && !idle[1].is_running && idle[1].app_id == "recent.one");
    assert!(!idle[2].is_pinned && !idle[2].is_running && idle[2].app_id == "recent.two");

    // Launch `recent.two` -> promotes in-place at index 2 without jumping or duplicating!
    let win_r2 = RunningWindowInfo {
        hwnd: 9002,
        app_id: "recent.two".into(),
        window_aumid: None,
        process_aumid: None,
        title: "Recent Two Window".into(),
        app_name: "Recent Two".into(),
        exe_path: Some(PathBuf::from(r"C:\Apps\R2\r2.exe")),
        profile_directory: None,
        is_minimized: false,
    };
    let win_extra = RunningWindowInfo {
        hwnd: 9003,
        app_id: "unpinned.extra".into(),
        window_aumid: None,
        process_aumid: None,
        title: "Extra".into(),
        app_name: "Extra".into(),
        exe_path: Some(PathBuf::from(r"C:\Apps\Extra\extra.exe")),
        profile_directory: None,
        is_minimized: false,
    };
    let active = tracker.merge_with_recents(
        &pinned,
        &recents,
        &[win_extra, win_r2],
        9002,
        &HashSet::new(),
    );
    assert_eq!(active.len(), 4);
    assert_eq!(active[0].app_id, "pinned.a");
    assert_eq!(active[1].app_id, "recent.one");
    assert!(!active[1].is_running);
    assert_eq!(active[2].app_id, "recent.two");
    assert!(active[2].is_running && active[2].is_active);
    assert_eq!(active[2].hwnds, vec![9002]);
    assert_eq!(active[3].app_id, "unpinned.extra");
    assert!(active[3].is_running && active[3].first_seen_seq > 0);
}

#[test]
fn evaluate_fullscreen_monitor_ids_isolates_monitors_and_rejects_shell_and_maximized() {
    let mon1 = (0, 0, 2560, 1440);
    let mon2 = (2560, 0, 4480, 1080);

    let windows = vec![
        // Primary monitor: ordinary maximized browser (has WS_CAPTION) -> NOT fullscreen.
        FullscreenMonitorWindow {
            hwnd: 1,
            monitor_id: 0x100,
            class_name: "Chrome_WidgetWin_1",
            exe_name: "chrome.exe",
            style: 0x16CF_0000 | WS_CAPTION.0,
            ex_style: 0,
            window_rect: mon1,
            monitor_rect: mon1,
            is_own_process: false,
        },
        // Primary monitor: shell desktop wallpaper covering full monitor -> excluded.
        FullscreenMonitorWindow {
            hwnd: 2,
            monitor_id: 0x100,
            class_name: "WorkerW",
            exe_name: "explorer.exe",
            style: 0x9600_0000,
            ex_style: 0,
            window_rect: mon1,
            monitor_rect: mon1,
            is_own_process: false,
        },
        // Primary monitor: own-process fullscreen overlay -> excluded.
        FullscreenMonitorWindow {
            hwnd: 3,
            monitor_id: 0x100,
            class_name: "RuneShellOverlay",
            exe_name: "shell-app.exe",
            style: 0x9600_0000,
            ex_style: 0,
            window_rect: mon1,
            monitor_rect: mon1,
            is_own_process: true,
        },
        // Secondary monitor: true borderless fullscreen video player -> INCLUDED!
        FullscreenMonitorWindow {
            hwnd: 4,
            monitor_id: 0x200,
            class_name: "mpv",
            exe_name: "mpv.exe",
            style: 0x9600_0000,
            ex_style: 0,
            window_rect: mon2,
            monitor_rect: mon2,
            is_own_process: false,
        },
        // Secondary monitor: duplicate fullscreen window -> deduplicated.
        FullscreenMonitorWindow {
            hwnd: 5,
            monitor_id: 0x200,
            class_name: "UnrealWindow",
            exe_name: "game.exe",
            style: 0x9600_0000,
            ex_style: 0,
            window_rect: mon2,
            monitor_rect: mon2,
            is_own_process: false,
        },
    ];

    assert_eq!(evaluate_fullscreen_monitor_ids(&windows, &[]), vec![0x200]);
    // Ignoring both fullscreen HWNDs on monitor 2 yields empty set cleanly.
    assert!(evaluate_fullscreen_monitor_ids(&windows, &[4, 5]).is_empty());

    // Live call must not panic and must never misclassify own process.
    let _ = fullscreen_monitor_ids();
}

#[test]
fn close_all_windows_closes_visible_and_hidden_live_windows_and_force_quit_protects_self() {
    let _gui_serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    use windows::Win32::UI::WindowsAndMessaging::{SW_SHOWNOACTIVATE, WS_OVERLAPPEDWINDOW};

    unsafe extern "system" fn close_test_wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_CLOSE => {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                LRESULT(0)
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    let (tx, rx) = mpsc::channel::<(isize, isize)>();
    let join = thread::spawn(move || {
        let hinst = unsafe { GetModuleHandleW(None) }.unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(close_test_wndproc),
            hInstance: hinst.into(),
            lpszClassName: w!("RuneDockCloseAllTestWnd"),
            ..Default::default()
        };
        unsafe {
            let _ = RegisterClassExW(&wc);
        }
        let h1 = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE,
                w!("RuneDockCloseAllTestWnd"),
                w!("RuneCloseAllTest"),
                WS_OVERLAPPEDWINDOW,
                -16_000,
                -16_000,
                240,
                140,
                None,
                None,
                Some(hinst.into()),
                None,
            )
        }
        .expect("create close test window 1");
        let h2 = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE,
                w!("RuneDockCloseAllTestWnd"),
                w!("RuneCloseAllTest"),
                WS_OVERLAPPEDWINDOW,
                -16_000,
                -15_800,
                240,
                140,
                None,
                None,
                Some(hinst.into()),
                None,
            )
        }
        .expect("create close test window 2");
        unsafe {
            let _ = ShowWindow(h1, SW_SHOWNOACTIVATE);
            let _ = ShowWindow(h2, SW_SHOWNOACTIVATE);
        }
        let _ = tx.send((h1.0 as isize, h2.0 as isize));

        let mut msg = MSG::default();
        while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            if !unsafe { IsWindow(Some(h1)) }.as_bool()
                && !unsafe { IsWindow(Some(h2)) }.as_bool()
            {
                unsafe { PostQuitMessage(0) };
            }
        }
    });

    let (raw1, raw2) = rx.recv_timeout(Duration::from_secs(3)).expect("hwnds");
    let app_id = "test.dock.close_all.live";
    let mut ops = crate::dock_click::Win32WindowActionOps;
    use crate::dock_click::WindowActionOps;
    ops.hide_app_windows(app_id, &[raw2]).expect("hide window 2");
    assert!(!unsafe { IsWindowVisible(HWND(raw2 as *mut c_void)) }.as_bool());

    let entry = DockAppEntry {
        app_id: app_id.to_string(),
        title: "CloseAllTest".to_string(),
        exe_path: None,
        launch_path: None,
        hwnds: vec![raw1],
        windows: vec![DockWindowItem {
            hwnd: raw1,
            title: "CloseAllTest".to_string(),
            is_active: false,
            is_minimized: false,
        }],
        is_pinned: false,
        is_running: true,
        is_active: false,
        is_flashing: false,
        unread_count: 0,
        first_seen_seq: 1,
    };

    // `force_quit_app` MUST refuse to terminate our own shell/test process!
    assert!(force_quit_app(&entry).is_err());
    assert!(crate::controls::is_protected_system_process(Some(Path::new(
        r"C:\Windows\explorer.exe"
    ))));
    assert!(is_uwp_frame_host_process(Some(Path::new(
        r"C:\Windows\System32\ApplicationFrameHost.exe"
    ))));

    // `close_all_windows` must close BOTH the visible window and the app-hidden window!
    close_all_windows(&entry).expect("close_all_windows");
    for _ in 0..40 {
        if !unsafe { IsWindow(Some(HWND(raw1 as *mut c_void))) }.as_bool()
            && !unsafe { IsWindow(Some(HWND(raw2 as *mut c_void))) }.as_bool()
        {
            break;
        }
        thread::sleep(Duration::from_millis(15));
    }
    assert!(!unsafe { IsWindow(Some(HWND(raw1 as *mut c_void))) }.as_bool());
    assert!(!unsafe { IsWindow(Some(HWND(raw2 as *mut c_void))) }.as_bool());
    assert!(crate::dock_click::hidden_app_hwnds(app_id).is_empty());

    let _ = join.join();
    crate::dock_click::clear_app_hidden_hwnds(&[raw1, raw2]);
}

#[test]
fn win11_dock_suite2_four_state_classifier_and_six_gate_exclusions() {
    let mon_a = 0x1001_isize;
    let mon_b = 0x2002_isize;
    let mon_rc_a = (0, 0, 2560, 1440);
    let work_rc_a = (0, 42, 2560, 1440);
    let mon_rc_b = (2560, 0, 4480, 1080);
    let work_rc_b = (2560, 28, 4480, 1080);

    let base = |hwnd: isize, mon: isize, mrc, wrc| MonitorWindowProbe {
        hwnd,
        monitor_id: mon,
        is_visible: true,
        is_iconic: false,
        is_zoomed: false,
        is_foreground: false,
        is_own_process: false,
        cloaked: 0,
        class_name: "Chrome_WidgetWin_1",
        exe_name: "code.exe",
        style: WS_CAPTION.0,
        ex_style: 0,
        raw_window_rect: None,
        frame_rect: wrc,
        monitor_rect: mrc,
        work_rect: wrc,
        is_behind_desktop_or_wallpaper: false,
    };

    // 1. Win+Up maximized window (`top == rc_work.top`) -> Win11MaximizedOrBottomSnap (Dock dodges, MenuBar NOT hidden).
    let mut w_max = base(1, mon_a, mon_rc_a, work_rc_a);
    w_max.is_zoomed = true;
    w_max.is_foreground = true;
    let modes_max = classify_monitor_window_modes(&[w_max.clone()], false, None, &[]);
    assert_eq!(modes_max.get(&mon_a), Some(&MonitorWindowMode::Win11MaximizedOrBottomSnap));
    assert!(!MonitorWindowMode::Win11MaximizedOrBottomSnap.is_fullscreen());

    // 2. Win+Left Aero Snap touching bottom workarea (>= 45% width) -> Win11MaximizedOrBottomSnap.
    let mut w_snap = base(2, mon_a, mon_rc_a, work_rc_a);
    w_snap.frame_rect = (0, 42, 1280, 1440);
    w_snap.is_foreground = true;
    let modes_snap = classify_monitor_window_modes(&[w_snap], false, None, &[]);
    assert_eq!(modes_snap.get(&mon_a), Some(&MonitorWindowMode::Win11MaximizedOrBottomSnap));

    // 2b. Narrow window touching bottom (< 45% width) stays NormalFloating.
    let mut w_narrow = base(3, mon_a, mon_rc_a, work_rc_a);
    w_narrow.frame_rect = (0, 500, 900, 1440);
    w_narrow.is_foreground = true;
    let modes_narrow = classify_monitor_window_modes(&[w_narrow], false, None, &[]);
    assert_eq!(modes_narrow.get(&mon_a), Some(&MonitorWindowMode::NormalFloating));

    // 3. F11 borderless window within +-1px DPI tolerance -> BorderlessFullscreen.
    let mut w_f11 = base(4, mon_a, mon_rc_a, work_rc_a);
    w_f11.style = 0;
    w_f11.frame_rect = (-1, -1, 2560, 1439);
    w_f11.is_foreground = true;
    let modes_f11 = classify_monitor_window_modes(&[w_f11.clone()], false, None, &[]);
    assert_eq!(modes_f11.get(&mon_a), Some(&MonitorWindowMode::BorderlessFullscreen));
    assert!(MonitorWindowMode::BorderlessFullscreen.is_fullscreen());

    // 4. QUNS_RUNNING_D3D_FULL_SCREEN foreground -> ExclusiveD3DFullscreen on that monitor only.
    let w_b_float = {
        let mut b = base(5, mon_b, mon_rc_b, work_rc_b);
        b.frame_rect = (2660, 100, 3800, 900);
        b
    };
    let modes_d3d = classify_monitor_window_modes(&[w_f11, w_b_float], true, None, &[]);
    assert_eq!(modes_d3d.get(&mon_a), Some(&MonitorWindowMode::ExclusiveD3DFullscreen));
    assert_eq!(modes_d3d.get(&mon_b), Some(&MonitorWindowMode::NormalFloating));

    // 5. Six-gate noise exclusions: cloaked UWP ghost, WorkerW / behind wallpaper, WS_EX_TRANSPARENT,
    //    WS_EX_NOACTIVATE|WS_EX_TOOLWINDOW -> 100% ignored (NormalFloating).
    let mut uwp_ghost = base(10, mon_a, mon_rc_a, work_rc_a);
    uwp_ghost.cloaked = 1;
    uwp_ghost.style = 0;
    uwp_ghost.frame_rect = mon_rc_a;
    uwp_ghost.class_name = "ApplicationFrameWindow";

    let mut worker_wp = base(11, mon_a, mon_rc_a, work_rc_a);
    worker_wp.style = 0;
    worker_wp.frame_rect = mon_rc_a;
    worker_wp.class_name = "WorkerW";

    let mut wp_child = base(12, mon_a, mon_rc_a, work_rc_a);
    wp_child.style = 0;
    wp_child.frame_rect = mon_rc_a;
    wp_child.is_behind_desktop_or_wallpaper = true;

    let mut osd_trans = base(13, mon_a, mon_rc_a, work_rc_a);
    osd_trans.style = 0;
    osd_trans.ex_style = WS_EX_TRANSPARENT.0;
    osd_trans.frame_rect = mon_rc_a;

    let mut noact_tool = base(14, mon_a, mon_rc_a, work_rc_a);
    noact_tool.style = 0;
    noact_tool.ex_style = WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0;
    noact_tool.frame_rect = mon_rc_a;

    let modes_noise = classify_monitor_window_modes(
        &[uwp_ghost, worker_wp, wp_child, osd_trans, noact_tool],
        false,
        None,
        &[],
    );
    assert_eq!(modes_noise.get(&mon_a), Some(&MonitorWindowMode::NormalFloating));

    // 6. Secondary fullscreen never hides primary NormalFloating Dock.
    let mut w_b_fs = base(20, mon_b, mon_rc_b, work_rc_b);
    w_b_fs.style = 0;
    w_b_fs.frame_rect = mon_rc_b;
    let w_a_float = {
        let mut a = base(21, mon_a, mon_rc_a, work_rc_a);
        a.frame_rect = (100, 100, 1100, 800);
        a
    };
    let modes_sec = classify_monitor_window_modes(&[w_b_fs, w_a_float], false, None, &[]);
    assert_eq!(modes_sec.get(&mon_b), Some(&MonitorWindowMode::BorderlessFullscreen));
    assert_eq!(modes_sec.get(&mon_a), Some(&MonitorWindowMode::NormalFloating));

    // 7. Clicking empty desktop restores NormalFloating even if background maximized window exists.
    let mut bg_max = w_max;
    bg_max.is_foreground = false;
    let modes_desktop = classify_monitor_window_modes(&[bg_max], false, Some(mon_a), &[]);
    assert_eq!(modes_desktop.get(&mon_a), Some(&MonitorWindowMode::NormalFloating));
}

#[test]
fn foreground_menubar_filter_rejects_snow_shot_zero_rect_tool_noactivate_cloaked_iconic_and_desktop() {
    let valid_app = ForegroundWindowProps {
        is_valid_window: true,
        is_visible: true,
        is_iconic: false,
        cloaked: 0,
        ex_style: 0,
        client_width: 1280,
        client_height: 720,
        window_width: 1296,
        window_height: 759,
        is_own_process: false,
        class_name: "Chrome_WidgetWin_1",
    };
    assert!(is_eligible_foreground_menubar_window(&valid_app));

    // UWP / WinUI valid app window -> eligible
    let valid_uwp = ForegroundWindowProps {
        class_name: "ApplicationFrameWindow",
        ex_style: WS_EX_APPWINDOW.0,
        ..valid_app
    };
    assert!(is_eligible_foreground_menubar_window(&valid_uwp));

    // Snow_shot background hotkey / tray host with 0x0 client rect (even if window rect > 0) -> rejected
    let snow_shot_zero_client = ForegroundWindowProps {
        client_width: 0,
        client_height: 0,
        window_width: 16,
        window_height: 16,
        class_name: "SnowShotHostWindow",
        ..valid_app
    };
    assert!(!is_eligible_foreground_menubar_window(&snow_shot_zero_client));

    // Zero width OR zero height client/window rect -> rejected
    assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
        client_width: 0,
        ..valid_app
    }));
    assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
        client_height: 0,
        ..valid_app
    }));
    assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
        window_width: 0,
        ..valid_app
    }));
    assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
        window_height: 0,
        ..valid_app
    }));

    // WS_EX_TOOLWINDOW (alone or combined with WS_EX_APPWINDOW) -> rejected
    assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
        ex_style: WS_EX_TOOLWINDOW.0,
        ..valid_app
    }));
    assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
        ex_style: WS_EX_TOOLWINDOW.0 | WS_EX_APPWINDOW.0,
        ..valid_app
    }));

    // WS_EX_NOACTIVATE background helper / hotkey host -> rejected
    assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
        ex_style: WS_EX_NOACTIVATE.0,
        ..valid_app
    }));

    // WS_EX_TRANSPARENT click-through overlay -> rejected
    assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
        ex_style: WS_EX_TRANSPARENT.0,
        ..valid_app
    }));

    // DWMWA_CLOAKED != 0 -> rejected
    assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
        cloaked: 1,
        ..valid_app
    }));
    assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
        cloaked: 2,
        ..valid_app
    }));

    // Minimized (`IsIconic`, e.g. minimized Terminal still lingering as foreground) -> rejected
    assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
        is_iconic: true,
        ..valid_app
    }));

    // Invisible (`!IsWindowVisible`) and invalid HWND -> rejected
    assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
        is_visible: false,
        ..valid_app
    }));
    assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
        is_valid_window: false,
        ..valid_app
    }));

    // Own shell process -> rejected
    assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
        is_own_process: true,
        ..valid_app
    }));

    // Desktop & shell surfaces (`Progman`, `WorkerW`, `SHELLDLL_DefView`, trays) -> rejected
    for shell_cls in [
        "Progman",
        "WorkerW",
        "SHELLDLL_DefView",
        "SysListView32",
        "Shell_TrayWnd",
        "Shell_SecondaryTrayWnd",
        "NotifyIconOverflowWindow",
        "TopLevelWindowForOverflowXamlIsland",
        "XamlExplorerHostIslandWindow",
    ] {
        assert!(
            !is_eligible_foreground_menubar_window(&ForegroundWindowProps {
                class_name: shell_cls,
                ..valid_app
            }),
            "shell class `{shell_cls}` must be rejected"
        );
    }

    // Screenshot overlay heuristic also recognizes Snow_shot for fullscreen exclusion.
    assert!(is_screenshot_or_overlay_exe("Snow_shot.exe"));
    assert!(is_screenshot_or_overlay_exe(r"C:\Tools\Snow_shot\snow_shot.exe"));
}

#[test]
fn internal_get_window_text_reads_live_caption_without_sendmessage_hang() {
    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let titled = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("RuneNonBlockingCaptionTest"),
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
        .expect("CreateWindowExW titled dummy")
    };
    let empty = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!(""),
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
        .expect("CreateWindowExW empty dummy")
    };

    assert_eq!(
        read_window_title_nonblocking(titled),
        "RuneNonBlockingCaptionTest"
    );
    assert!(has_window_title_nonblocking(titled));
    assert_eq!(read_window_title_nonblocking(empty), "");
    assert!(!has_window_title_nonblocking(empty));
    assert!(!is_manageable_foreground_window(titled.0 as isize));

    unsafe {
        let _ = DestroyWindow(titled);
        let _ = DestroyWindow(empty);
    }
}

#[test]
fn win_event_frame_coalescer_merges_same_frame_focus_and_minimize_bursts() {
    assert_eq!(WINEVENT_FRAME_COALESCE_MS, 16);
    assert!(is_focus_or_minimize_win_event(EVENT_SYSTEM_MINIMIZESTART));
    assert!(is_focus_or_minimize_win_event(EVENT_SYSTEM_MINIMIZEEND));
    assert!(is_focus_or_minimize_win_event(EVENT_SYSTEM_FOREGROUND));
    assert!(!is_focus_or_minimize_win_event(EVENT_OBJECT_LOCATIONCHANGE));
    assert!(!is_focus_or_minimize_win_event(EVENT_SYSTEM_MOVESIZEEND));

    let mut coalescer = WinEventFrameCoalescer::default();
    assert!(!coalescer.is_timer_armed());
    assert!(!coalescer.has_pending());
    assert_eq!(coalescer.poll_flush(100), None);

    // Same-frame (< 16 ms) burst: MINIMIZESTART @ 100ms, FOREGROUND @ 104ms, MINIMIZEEND @ 111ms,
    // FOREGROUND @ 114ms -> must coalesce into ONE trailing-edge evaluation at >= 116ms without
    // losing final foreground HWND.
    assert!(coalescer.record_event(EVENT_SYSTEM_MINIMIZESTART, 0xA001, 100));
    assert!(coalescer.is_timer_armed());
    assert!(!coalescer.record_event(EVENT_SYSTEM_FOREGROUND, 0xB001, 104));
    assert!(!coalescer.record_event(EVENT_SYSTEM_MINIMIZEEND, 0xA001, 111));
    assert!(!coalescer.record_event(EVENT_SYSTEM_FOREGROUND, 0xB002, 114));

    // Still < 16 ms since frame start (100ms): no premature evaluation yet.
    assert_eq!(coalescer.poll_flush(115), None);

    // Frame boundary reached (116ms): flushes exactly once with all merged flags & final HWND.
    let batch = coalescer
        .poll_flush(116)
        .expect("single trailing-edge batch at 16ms boundary");
    assert_eq!(
        batch,
        CoalescedWinEventBatch {
            foreground: true,
            minimize_start: true,
            minimize_end: true,
            last_foreground_hwnd: 0xB002,
            merged_event_count: 4,
        }
    );
    assert!(batch.has_minimize_transition());
    assert!(!coalescer.is_timer_armed());
    assert_eq!(coalescer.poll_flush(120), None);

    // Next frame event starts cleanly and flushes its final state without loss.
    assert!(coalescer.record_event(EVENT_SYSTEM_FOREGROUND, 0xC003, 120));
    assert_eq!(coalescer.poll_flush(135), None);
    let next = coalescer.poll_flush(136).expect("second frame flush");
    assert!(next.foreground);
    assert!(!next.has_minimize_transition());
    assert_eq!(next.last_foreground_hwnd, 0xC003);
    assert_eq!(next.merged_event_count, 1);
}

#[test]
fn tracker_merges_rapid_minimize_and_foreground_winevents_into_single_callback() {
    use std::sync::atomic::AtomicUsize;

    let _serial = LIVE_TRACKER_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let geo_hits = Arc::new(AtomicUsize::new(0));
    let (geo_tx, geo_rx) = mpsc::channel::<usize>();
    let geo_hits_cb = Arc::clone(&geo_hits);

    let tracker = WindowTracker::start_with_callbacks(
        move |_snap| {},
        move || {
            let n = geo_hits_cb.fetch_add(1, Ordering::AcqRel) + 1;
            let _ = geo_tx.send(n);
        },
    )
    .expect("start tracker");

    let before = geo_hits.load(Ordering::Acquire);
    // Post a rapid < 16ms burst of MINIMIZESTART + FOREGROUND + MINIMIZEEND directly to the
    // tracker host window.
    unsafe {
        let h = Some(HWND(tracker.hwnd as *mut c_void));
        let _ = PostMessageW(
            h,
            WM_TRACKER_WINEVENT,
            WPARAM(EVENT_SYSTEM_MINIMIZESTART as usize),
            LPARAM(0x101),
        );
        let _ = PostMessageW(
            h,
            WM_TRACKER_WINEVENT,
            WPARAM(EVENT_SYSTEM_FOREGROUND as usize),
            LPARAM(0x102),
        );
        let _ = PostMessageW(
            h,
            WM_TRACKER_WINEVENT,
            WPARAM(EVENT_SYSTEM_MINIMIZEEND as usize),
            LPARAM(0x101),
        );
    }

    // Wait for the coalesced trailing-edge evaluation.
    let first = geo_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("expected one coalesced geometry callback");
    assert_eq!(first, before + 1);

    // Confirm no redundant second evaluation fires for the same burst.
    assert!(
        geo_rx.recv_timeout(Duration::from_millis(80)).is_err(),
        "same-frame MINIMIZESTART + FOREGROUND + MINIMIZEEND burst must merge into 1 callback"
    );
    assert_eq!(geo_hits.load(Ordering::Acquire), before + 1);
    drop(tracker);
}

#[test]
fn patch_1_aumid_merge_and_managed_shell_ghost_window_filters() {
    // 1. Explicit `PKEY_AppUserModel_ID` merges running window from a different sub-exe path
    // back into its pinned `.lnk` Dock slot without duplicating icons.
    let pinned = vec![PinnedShortcut {
        app_id: "Com.Squirrel.Discord.Discord".into(),
        title: "Discord".into(),
        exe_path: Some(PathBuf::from(r"C:\Users\dev\AppData\Local\Discord\Update.exe")),
        launch_path: PathBuf::from(r"C:\Pins\Discord.lnk"),
        profile_directory: None,
    }];
    let running_with_aumid = RunningWindowInfo {
        hwnd: 5001,
        app_id: r"c:\users\dev\appdata\local\discord\app-1.0.91\discord.exe".into(),
        window_aumid: Some("com.squirrel.Discord.Discord".into()),
        process_aumid: None,
        title: "Discord".into(),
        app_name: "Discord".into(),
        exe_path: Some(PathBuf::from(
            r"C:\Users\dev\AppData\Local\Discord\app-1.0.91\Discord.exe",
        )),
        profile_directory: None,
        is_minimized: false,
    };
    let mut tracker = DockOrderTracker::new();
    let merged = tracker.merge(&pinned, &[running_with_aumid], 5001, &HashSet::new());
    assert_eq!(merged.len(), 1);
    assert!(merged[0].is_pinned && merged[0].is_running);
    assert_eq!(merged[0].app_id, "com.squirrel.discord.discord");
    assert_eq!(merged[0].hwnds, vec![5001]);

    // 2. ManagedShell ghost-window filters: `ITaskList_Deleted` & empty UWP hosts without
    // `WS_EX_WINDOWEDGE` must never enter the live Dock window list.
    let base = WindowFilterInput {
        is_visible: true,
        has_owner: false,
        ex_style: 0,
        cloaked: 0,
        is_own_process: false,
        class_name: "Chrome_WidgetWin_1",
    };
    assert!(is_taskbar_eligible_window_with_props(&base, false));
    assert!(!is_taskbar_eligible_window_with_props(&base, true));

    assert!(is_empty_immersive_shell_host("ApplicationFrameWindow", 0));
    assert!(!is_taskbar_eligible_window_with_props(
        &WindowFilterInput {
            class_name: "ApplicationFrameWindow",
            ex_style: 0,
            ..base
        },
        false
    ));
    assert!(is_empty_immersive_shell_host("Windows.UI.Core.CoreWindow", 0));
    assert!(!is_taskbar_eligible_window_with_props(
        &WindowFilterInput {
            class_name: "Windows.UI.Core.CoreWindow",
            ex_style: 0,
            ..base
        },
        false
    ));

    assert!(!is_empty_immersive_shell_host(
        "ApplicationFrameWindow",
        WS_EX_WINDOWEDGE.0
    ));
    assert!(is_taskbar_eligible_window_with_props(
        &WindowFilterInput {
            class_name: "ApplicationFrameWindow",
            ex_style: WS_EX_WINDOWEDGE.0,
            ..base
        },
        false
    ));
}

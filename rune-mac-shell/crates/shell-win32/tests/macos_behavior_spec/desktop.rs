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

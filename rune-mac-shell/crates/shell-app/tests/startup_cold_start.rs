//! Automated startup, atomic handoff, console-free Release, and pure-desktop MenuBar fallback
//! tests for `shell-app` (`Req 1`, `Req 2`, `Req 4`, `Req 6`, `Req 7`).

#[allow(dead_code)]
#[path = "../src/cli.rs"]
mod cli;
#[allow(dead_code)]
#[path = "../src/genie_actor/mod.rs"]
mod genie_actor;
#[allow(dead_code)]
#[path = "../src/layout/mod.rs"]
mod layout;
#[allow(dead_code)]
#[path = "../src/multi_monitor.rs"]
mod multi_monitor;
#[allow(dead_code)]
#[path = "../src/os_services/mod.rs"]
mod os_services;
#[allow(dead_code)]
#[path = "../src/popovers/mod.rs"]
mod popovers;
#[allow(dead_code)]
#[path = "../src/spotlight.rs"]
mod spotlight;
#[allow(dead_code)]
#[path = "../src/widgets/mod.rs"]
mod widgets;
#[allow(dead_code)]
#[path = "../src/startup_metrics.rs"]
mod startup_metrics;
#[allow(dead_code)]
#[path = "../src/state/mod.rs"]
mod state;
#[allow(dead_code)]
#[path = "../src/watchdog.rs"]
mod watchdog;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rune::{App, AppSpec, Env, Runtime};
use shell_ui::{
    CONTROL_CENTER_TOTAL_HEIGHT_DIP, CONTROL_CENTER_WIDTH_DIP, DOCK_WINDOW_HEIGHT_DIP, DockState,
    MENUBAR_HEIGHT_DIP, MenuBarState, PopoverState, SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP,
    SPOTLIGHT_WIDTH_DIP, SpotlightState, UiLocale, dock_view, menubar_view, popover_view,
    spotlight_view,
};
use shell_win32::{DockSnapshot, ForegroundInfo, PinStore, ShellSettingsStore};

use cli::{DEFAULT_BENCHMARK_SETTLE_MS, ShellCliArgs, should_attach_parent_console};
use layout::compute_shell_layout;
use startup_metrics::{StartupHandoffAction, StartupTelemetry};
use state::{ShellRuntime, UiIconStore};

fn main_rs_source() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("main.rs");
    fs::read_to_string(&path).expect("read crates/shell-app/src/main.rs")
}

struct TempFilesGuard(Vec<PathBuf>);

impl Drop for TempFilesGuard {
    fn drop(&mut self) {
        for p in &self.0 {
            let _ = fs::remove_file(p);
        }
    }
}

#[test]
fn req1_release_windows_subsystem_and_on_demand_attach_console() {
    let src = main_rs_source();
    assert!(
        src.contains(r#"#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]"#),
        "main.rs must disable Release console subsystem so double-clicking shell-app.exe spawns 0 console window"
    );
    assert!(
        src.contains("AttachConsole(ATTACH_PARENT_PROCESS)"),
        "main.rs must attach parent console on demand when CLI/diagnostic flags are present"
    );
    assert!(
        src.contains("should_attach_parent_console"),
        "main.rs must gate AttachConsole behind should_attach_parent_console"
    );

    // Double-click & normal GUI invocations must never attach a console.
    assert!(!should_attach_parent_console(Vec::<&str>::new()));
    assert!(!should_attach_parent_console(["--lang", "zh"]));
    assert!(!should_attach_parent_console(["--keep-taskbar", "--no-appbar"]));

    // Diagnostic, help, version, and headless tooling flags must attach parent console.
    for flag_set in [
        vec!["--help"],
        vec!["-h"],
        vec!["--version"],
        vec!["-V"],
        vec!["--snap", "out.png"],
        vec!["--tree", "tree.json"],
        vec!["--list-windows"],
        vec!["--desktop", "bg.png"],
        vec!["--script", "s.rune"],
        vec!["--startup-metrics"],
        vec!["--benchmark-startup"],
        vec!["--benchmark-startup=500"],
    ] {
        assert!(
            should_attach_parent_console(&flag_set),
            "expected should_attach_parent_console({flag_set:?}) == true"
        );
    }

    // Verify CLI flag parsing keeps headless safety intact.
    let headless = ShellCliArgs::parse(["--window", "dock", "--snap", "dock.png"]);
    assert!(headless.is_headless());
    assert!(!headless.should_engage_explorer_guard());
    assert!(!headless.should_register_appbar());

    let bench = ShellCliArgs::parse(["--benchmark-startup", "--keep-taskbar", "--no-appbar"]);
    assert_eq!(bench.benchmark_startup_ms, Some(DEFAULT_BENCHMARK_SETTLE_MS));
    assert!(bench.startup_metrics);
    assert!(!bench.should_engage_explorer_guard());
    assert!(!bench.should_register_appbar());
}

#[test]
fn req2_atomic_handoff_enforces_dock_frame0_before_native_tray_hide() {
    let start = Instant::now();
    let telemetry = StartupTelemetry::new(start);
    let tray_hidden = Arc::new(AtomicBool::new(false));

    // MenuBar presents before Dock: native taskbar must remain untouched.
    assert!(telemetry.record_wgpu_ready_at(start + Duration::from_millis(12)));
    assert!(telemetry.record_menubar_first_frame());
    assert!(!telemetry.is_dock_frame0_presented());
    assert!(!tray_hidden.load(Ordering::Acquire));

    // Dock Frame 0 post-Present callback fires -> triggers deferred taskbar hide ONCE.
    assert_eq!(
        telemetry.on_dock_frame_presented(),
        StartupHandoffAction::TriggerDeferredHideAndBootstrap
    );
    tray_hidden.store(true, Ordering::Release);
    assert!(telemetry.record_native_tray_hidden(false));

    // Frame 1, 2, ... must never re-trigger hide_taskbars_now.
    assert_eq!(
        telemetry.on_dock_frame_presented(),
        StartupHandoffAction::AlreadyCompleted
    );

    let snap = telemetry
        .take_ready_summary_once()
        .expect("startup metrics summary ready after MenuBar + Dock + Handoff");
    assert!(snap.handoff_order_valid());
    let dock_ms = snap.t_dock_first_frame_ms.expect("t_dock_first_frame_ms");
    let tray_ms = snap.t_native_tray_hidden_ms.expect("t_native_tray_hidden_ms");
    assert!(
        dock_ms <= tray_ms,
        "atomic handoff violated: t_dock_first_frame_ms ({dock_ms}) > t_native_tray_hidden_ms ({tray_ms})"
    );
    assert!(snap.t_wgpu_ready_ms.is_some());
    assert!(snap.t_menubar_first_frame_ms.is_some());

    // Static architecture guard: main.rs must defer taskbar hiding until Dock Frame 0.
    let src = main_rs_source();
    assert!(
        src.contains("defer_taskbar_hide: true"),
        "main.rs must pass defer_taskbar_hide: true to ExplorerGuard::engage"
    );
    assert!(
        src.contains("hide_taskbars_now()"),
        "main.rs must invoke ExplorerGuard::hide_taskbars_now() after Dock Frame 0 presentation"
    );
}

#[test]
fn req4_shell_runtime_new_is_non_blocking_and_well_within_cold_start_budget() {
    let base = std::env::temp_dir();
    let tag = format!(
        "startup_fast_{}_{}",
        std::process::id(),
        Instant::now().elapsed().as_nanos()
    );
    let pin_path = base.join(format!("rune_test_{tag}_pins.json"));
    let settings_path = base.join(format!("rune_test_{tag}_settings.json"));
    let _cleanup = TempFilesGuard(vec![pin_path.clone(), settings_path.clone()]);

    let pin_store = PinStore::load_or_seed_at(pin_path, Vec::new);
    let settings_store = ShellSettingsStore::load_or_default_at(settings_path);
    let layout = compute_shell_layout((0, 0), (1920, 1080), 1.0);

    let menubar_app = App::new(AppSpec::new(
        "Test MenuBar",
        (1920.0, MENUBAR_HEIGHT_DIP),
        MenuBarState::default,
        menubar_view,
    ));
    let dock_app = App::new(AppSpec::new(
        "Test Dock",
        (1920.0, DOCK_WINDOW_HEIGHT_DIP),
        DockState::default,
        dock_view,
    ));
    let popover_app = App::new(AppSpec::new(
        "Test Popover",
        (CONTROL_CENTER_WIDTH_DIP, CONTROL_CENTER_TOTAL_HEIGHT_DIP),
        PopoverState::default,
        popover_view,
    ));
    let spotlight_app = App::new(AppSpec::new(
        "Test Spotlight",
        (SPOTLIGHT_WIDTH_DIP, SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP),
        SpotlightState::default,
        spotlight_view,
    ));

    let t0 = Instant::now();
    let rt = ShellRuntime::new(
        layout,
        true,
        Arc::new(UiIconStore::default()),
        menubar_app.handle(),
        dock_app.handle(),
        popover_app.handle(),
        spotlight_app.handle(),
        Vec::new(),
        pin_store,
        settings_store,
        UiLocale::ZhCn,
        false,
        None,
    );
    let elapsed = t0.elapsed();

    // Must complete almost instantaneously with zero blocking Win32/COM/Wlan/RecycleBin calls.
    assert!(
        elapsed < Duration::from_millis(250),
        "ShellRuntime::new took {elapsed:?}, exceeding non-blocking startup budget"
    );
    assert!(rt.last_recycle_status.read().unwrap().is_empty);
    assert_eq!(rt.active_foreground_hwnd.load(Ordering::Acquire), 0);
}

#[test]
fn req6_menubar_pure_desktop_fallback_renders_desktop_and_rejects_snow_shot_or_minimized_terminal() {
    assert_eq!(UiLocale::ZhCn.strings().menubar_desktop, "桌面");
    assert_eq!(UiLocale::EnUs.strings().menubar_desktop, "Desktop");

    // 1. Valid real external window displays its app name + title.
    let cursor_fg = ForegroundInfo {
        hwnd: 0x1111,
        process_name: "Cursor.exe".into(),
        app_name: "Cursor".into(),
        window_title: "main.rs".into(),
    };
    assert_eq!(
        ShellRuntime::resolve_menubar_foreground_labels(&cursor_fg, false, true),
        Some(("Cursor".into(), "main.rs".into()))
    );

    // 2. Own shell overlay (e.g., MenuBar popover / Spotlight) preserves existing MenuBar title.
    let own_fg = ForegroundInfo {
        hwnd: 0x2222,
        process_name: "shell-app.exe".into(),
        app_name: "shell-app".into(),
        window_title: "Rune Popover".into(),
    };
    assert_eq!(
        ShellRuntime::resolve_menubar_foreground_labels(&own_fg, true, true),
        None
    );

    // 3. Background tool (`Snow_shot` with 0x0 client rect / toolwindow) rejected by window_tracker
    //    -> returns empty strings so MenuBar renders localized "桌面" / "Desktop".
    let snow_shot_fg = ForegroundInfo {
        hwnd: 0x3333,
        process_name: "Snow_shot.exe".into(),
        app_name: "Snow_shot".into(),
        window_title: String::new(),
    };
    assert_eq!(
        ShellRuntime::resolve_menubar_foreground_labels(&snow_shot_fg, false, false),
        Some((String::new(), String::new()))
    );

    // 4. Minimized Terminal (`IsIconic` -> is_manageable == false) must clear stale "Terminal".
    let minimized_terminal_fg = ForegroundInfo {
        hwnd: 0x4444,
        process_name: "WindowsTerminal.exe".into(),
        app_name: "Terminal".into(),
        window_title: "PowerShell".into(),
    };
    assert_eq!(
        ShellRuntime::resolve_menubar_foreground_labels(&minimized_terminal_fg, false, false),
        Some((String::new(), String::new()))
    );

    // 5. Pure desktop (`hwnd == 0`, `ForegroundInfo::default()`) falls back cleanly.
    let desktop_fg = ForegroundInfo::default();
    assert_eq!(
        ShellRuntime::resolve_menubar_foreground_labels(&desktop_fg, false, false),
        Some((String::new(), String::new()))
    );

    // 6. Snapshot state transition: Terminal -> Desktop clears active_foreground_hwnd while keeping
    //    MenuBar view rendering localized "桌面" (zh) and "Desktop" (en).
    let base = std::env::temp_dir();
    let tag = format!("req6_{}", std::process::id());
    let pin_path = base.join(format!("rune_test_{tag}_pins.json"));
    let settings_path = base.join(format!("rune_test_{tag}_settings.json"));
    let _cleanup = TempFilesGuard(vec![pin_path.clone(), settings_path.clone()]);

    let rt = ShellRuntime::new(
        compute_shell_layout((0, 0), (1920, 1080), 1.0),
        true,
        Arc::new(UiIconStore::default()),
        App::new(AppSpec::new("MB", (1920.0, MENUBAR_HEIGHT_DIP), MenuBarState::default, menubar_view)).handle(),
        App::new(AppSpec::new("Dock", (1920.0, DOCK_WINDOW_HEIGHT_DIP), DockState::default, dock_view)).handle(),
        App::new(AppSpec::new("Pop", (CONTROL_CENTER_WIDTH_DIP, CONTROL_CENTER_TOTAL_HEIGHT_DIP), PopoverState::default, popover_view)).handle(),
        App::new(AppSpec::new("Sp", (SPOTLIGHT_WIDTH_DIP, SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP), SpotlightState::default, spotlight_view)).handle(),
        Vec::new(),
        PinStore::load_or_seed_at(pin_path, Vec::new),
        ShellSettingsStore::load_or_default_at(settings_path),
        UiLocale::ZhCn,
        false,
        None,
    );
    rt.update_foreground_with(
        &DockSnapshot {
            apps: Vec::new(),
            foreground: minimized_terminal_fg.clone(),
            revision: 1,
        },
        |_| true,
    );
    assert_eq!(rt.active_foreground_hwnd.load(Ordering::Acquire), 0x4444);

    // Now Terminal is minimized / Snow_shot is background -> ineligible.
    rt.update_foreground_with(
        &DockSnapshot {
            apps: Vec::new(),
            foreground: snow_shot_fg,
            revision: 2,
        },
        |_| false,
    );
    assert_eq!(rt.active_foreground_hwnd.load(Ordering::Acquire), 0);

    // Render MenuBar view in both locales with empty active_app_name and confirm node presence.
    for locale in [UiLocale::ZhCn, UiLocale::EnUs] {
        let mb = MenuBarState {
            active_app_name: String::new(),
            active_window_title: String::new(),
            locale,
            clock_text: "12月1日 周二 10:00".into(),
            window_width_dip: 1440.0,
            ..Default::default()
        };
        let mut runtime = Runtime::new(mb, menubar_view, (1440.0, MENUBAR_HEIGHT_DIP), Env::new(true, 1.0));
        runtime.frame(0.0);
        assert!(
            runtime.presented("menubar-app-name").is_some(),
            "menubar-app-name must render localized fallback for {locale:?}"
        );
    }
}

#[test]
fn req7_startup_metrics_formats_all_milestones_and_tracks_max_stall() {
    let start = Instant::now();
    let telemetry = StartupTelemetry::new(start);
    assert!(telemetry.record_wgpu_ready_at(start + Duration::from_millis(45)));
    assert!(telemetry.record_menubar_first_frame());
    assert_eq!(
        telemetry.on_dock_frame_presented(),
        StartupHandoffAction::TriggerDeferredHideAndBootstrap
    );
    assert!(telemetry.record_native_tray_hidden(false));
    telemetry.record_post_startup_tick_us(6_500);
    telemetry.record_post_startup_tick_us(11_200);
    telemetry.record_post_startup_tick_us(4_000);

    let snap = telemetry.snapshot();
    assert!(snap.handoff_order_valid());
    assert!((snap.max_frame_stall_ms - 11.2).abs() < 0.05);
    let line = snap.format_log_line();
    assert!(line.contains("t_wgpu_ready_ms=45.00"));
    assert!(line.contains("t_menubar_first_frame_ms="));
    assert!(line.contains("t_dock_first_frame_ms="));
    assert!(line.contains("t_native_tray_hidden_ms="));
    assert!(line.contains("max_frame_stall_ms=11.20"));
    assert!(line.contains("handoff_order_ok=true"));
}

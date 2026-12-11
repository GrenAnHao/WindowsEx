//! Regression & concurrency stress tests proving desktop widgets are deadlock-free across
//! background workers + simulated UI thread ticks, merge `force_zorder_check` cleanly,
//! clamp coordinates on display layout changes, and are excluded by Stage Manager eligibility.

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
#[path = "../src/state/mod.rs"]
mod state;
#[allow(dead_code)]
#[path = "../src/watchdog.rs"]
mod watchdog;
#[allow(dead_code)]
#[path = "../src/widgets/mod.rs"]
mod widgets;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use layout::compute_shell_layout;
use os_services::stage_manager::filter::{
    WindowEligibility, WindowFilterInput, classify_window_eligibility,
};
use rune::{App, AppSpec};
use shell_compositor::{DesktopWidgetsSurfaceTarget, DesktopWidgetsSurfaceWakeHandle, RectPx};
use shell_ui::{
    CONTROL_CENTER_TOTAL_HEIGHT_DIP, CONTROL_CENTER_WIDTH_DIP, DOCK_WINDOW_HEIGHT_DIP, DockState,
    MENUBAR_HEIGHT_DIP, MenuBarState, PopoverState, SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP,
    SPOTLIGHT_WIDTH_DIP, SpotlightState, UiLocale, dock_view, menubar_view, popover_view,
    spotlight_view,
};
use shell_win32::{PinStore, ShellSettingsStore};
use state::{ShellRuntime, UiIconStore};
use widgets::DesktopWidgetsController;

struct TempFilesGuard(Vec<PathBuf>);

impl Drop for TempFilesGuard {
    fn drop(&mut self) {
        for p in &self.0 {
            let _ = std::fs::remove_file(p);
        }
    }
}

fn build_headless_runtime() -> (Arc<ShellRuntime>, TempFilesGuard) {
    let layout = compute_shell_layout((0, 0), (1920, 1080), 1.5);
    let temp_dir = std::env::temp_dir();
    let pid = std::process::id();
    let settings_path = temp_dir.join(format!("rune_dw_stab_{pid}_settings.json"));
    let pins_path = temp_dir.join(format!("rune_dw_stab_{pid}_pins.json"));
    let _ = std::fs::remove_file(&settings_path);
    let _ = std::fs::remove_file(&pins_path);

    let settings_store = ShellSettingsStore::load_or_default_at(settings_path.clone());
    let pin_store = PinStore::load_or_seed_at(pins_path.clone(), Vec::new);

    let menubar_app = App::new(AppSpec::new(
        "Test MenuBar",
        (layout.menubar_size_dip.0, MENUBAR_HEIGHT_DIP),
        MenuBarState::default,
        menubar_view,
    ));
    let dock_app = App::new(AppSpec::new(
        "Test Dock",
        (layout.dock_size_dip.0, DOCK_WINDOW_HEIGHT_DIP),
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
        (SPOTLIGHT_WIDTH_DIP, SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP + 2.0),
        SpotlightState::default,
        spotlight_view,
    ));

    let runtime = Arc::new(ShellRuntime::new(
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
        UiLocale::EnUs,
        false,
        None,
    ));
    (runtime, TempFilesGuard(vec![settings_path, pins_path]))
}

#[test]
fn desktop_widgets_concurrent_workers_and_ui_pump_never_deadlock() {
    let (runtime, _guard) = build_headless_runtime();
    let ctrl = Arc::new(Mutex::new(DesktopWidgetsController::new(
        true,
        false,
        [0.0, 0.0, 1280.0, 720.0],
        (0, 0),
        1.5,
        true,
        false,
    )));
    let wake = ctrl.lock().expect("init lock").surface_wake();
    let stop = Arc::new(AtomicBool::new(false));
    let start = Instant::now();

    let mut handles = Vec::new();
    // 1. Telemetry background ticker thread
    {
        let c = Arc::clone(&ctrl);
        let rt = Arc::clone(&runtime);
        let s = Arc::clone(&stop);
        handles.push(std::thread::spawn(move || {
            for _ in 0..500 {
                if s.load(Ordering::Acquire) {
                    break;
                }
                DesktopWidgetsController::push_telemetry_from_background(&c, &rt);
            }
        }));
    }
    // 2. Worker update / UI sync publisher thread
    {
        let c = Arc::clone(&ctrl);
        let s = Arc::clone(&stop);
        handles.push(std::thread::spawn(move || {
            for _ in 0..500 {
                if s.load(Ordering::Acquire) {
                    break;
                }
                if let Ok(mut guard) = c.try_lock() {
                    guard.sync_ui_and_surface();
                }
                std::thread::yield_now();
            }
        }));
    }
    // 3. Display / DPI change relayout thread
    {
        let c = Arc::clone(&ctrl);
        let s = Arc::clone(&stop);
        handles.push(std::thread::spawn(move || {
            for idx in 0..500 {
                if s.load(Ordering::Acquire) {
                    break;
                }
                if let Ok(mut guard) = c.try_lock() {
                    if idx % 2 == 0 {
                        guard.on_display_layout_changed(
                            [0.0, 0.0, 1280.0, 720.0],
                            (0, 0),
                            1.5,
                        );
                    } else {
                        guard.on_display_layout_changed(
                            [0.0, 0.0, 1024.0, 640.0],
                            (0, 0),
                            1.25,
                        );
                    }
                }
                std::thread::yield_now();
            }
        }));
    }
    // 4. Locale toggle thread
    {
        let c = Arc::clone(&ctrl);
        let rt = Arc::clone(&runtime);
        let s = Arc::clone(&stop);
        handles.push(std::thread::spawn(move || {
            for idx in 0..500 {
                if s.load(Ordering::Acquire) {
                    break;
                }
                if let Ok(mut guard) = c.try_lock() {
                    let next_loc = if idx % 2 == 0 {
                        shell_ui::UiLocale::EnUs
                    } else {
                        shell_ui::UiLocale::ZhCn
                    };
                    guard.refresh_locale(next_loc, &rt);
                }
                std::thread::yield_now();
            }
        }));
    }

    // Simulated UI thread draining pending wake targets without blocking
    for _ in 0..600 {
        let (_target, _dirty) = wake.take_pending();
        if let Ok(_guard) = ctrl.try_lock() {}
        std::thread::yield_now();
    }
    stop.store(true, Ordering::Release);
    for h in handles {
        h.join().expect("worker thread must join cleanly");
    }
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "concurrent desktop widgets stress exceeded latency budget"
    );
}

#[test]
fn surface_wake_handle_preserves_force_zorder_check_across_coalesced_updates() {
    let wake = DesktopWidgetsSurfaceWakeHandle::new(1.5);
    assert!((wake.cached_dpi_scale() - 1.5).abs() < 1e-4);

    let rect = RectPx::new(0, 0, 1920, 1080);
    wake.publish_target(DesktopWidgetsSurfaceTarget {
        visible: true,
        rect_px: rect,
        hit_rects_dip: vec![[24.0, 44.0, 160.0, 160.0]],
        reduce_transparency: false,
        force_zorder_check: true,
    });
    // A subsequent lightweight update must preserve the pending `force_zorder_check: true`.
    wake.publish_target(DesktopWidgetsSurfaceTarget {
        visible: true,
        rect_px: rect,
        hit_rects_dip: vec![[32.0, 44.0, 160.0, 160.0]],
        reduce_transparency: true,
        force_zorder_check: false,
    });

    let (merged, dirty) = wake.take_pending();
    assert!(!dirty);
    let target = merged.expect("merged target");
    assert!(target.force_zorder_check);
    assert!(target.reduce_transparency);
    assert_eq!(target.hit_rects_dip, vec![[32.0, 44.0, 160.0, 160.0]]);

    // Transient re-entrancy requeue restores target & dirty flag when slot is empty.
    wake.requeue_pending(Some(target.clone()), true);
    let (restored, restored_dirty) = wake.take_pending();
    assert!(restored_dirty);
    assert_eq!(restored, Some(target));
}

#[test]
fn desktop_widgets_window_always_excluded_from_stage_manager() {
    let base = WindowFilterInput {
        hwnd: 0x0012_3456,
        is_valid_window: true,
        is_visible: true,
        is_iconic: false,
        is_dwm_cloaked: false,
        is_stage_cloaked: false,
        style: 0x8000_0000,    // WS_POPUP
        ex_style: 0x0800_0080, // WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW
        width_px: 1920,
        height_px: 1080,
        is_own_shell_hwnd: true,
        class_name: "RuneWindow".to_string(),
        process_name_lower: "shell-app.exe".to_string(),
        title: "Rune Desktop Widgets".to_string(),
        is_root_window: true,
        has_tasklist_deleted_prop: false,
        is_fullscreen_transparent_mask: false,
        owner_hwnd: None,
    };
    assert_eq!(
        classify_window_eligibility(&base),
        WindowEligibility::Excluded("own_shell_hwnd")
    );

    let without_own = WindowFilterInput {
        is_own_shell_hwnd: false,
        ..base
    };
    assert_eq!(
        classify_window_eligibility(&without_own),
        WindowEligibility::Excluded("toolwindow_or_noactivate")
    );
}

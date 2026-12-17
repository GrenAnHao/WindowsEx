//! Unit tests for the `shell-app` runtime state, split by subsystem. Shared imports and the
//! headless-runtime and tray-icon fixtures live here; each submodule carries its own tests.

pub(super) use std::fs;
pub(super) use std::path::{Path, PathBuf};
pub(super) use std::sync::atomic::Ordering;
pub(super) use std::sync::{Arc, Mutex};

pub(super) use rune::Pixels;
pub(super) use shell_ui::{
    BLANK_FRAME_HASH, DockBoundsDip, DockState, MenuBarState, MotionConfig, PopoverState,
    SpotlightState, TrayRuntimeKey, UiLocale,
};
pub(super) use shell_win32::{
    DockAppEntry, DockSnapshot, IconRgba, MonitorMetrics, PinStore, ShellSettingsStore,
    TrayIconEntry,
};

pub(super) use super::icons::{APPS_LAUNCHER_ICON_CACHE_CAPACITY, LauncherIconLru, SpotlightIconLru};
pub(super) use super::overlays::{
    NotificationActivatePlan, match_dock_entry_for_notification, plan_notification_activation,
};
pub(super) use super::*;

mod dock;
mod icons;
mod menubar;
mod notifications;
mod runtime;
mod tray;

fn make_solid_tray_icon(w: u32, h: u32, rgba: [u8; 4]) -> IconRgba {
    let mut pixels = Vec::with_capacity((w as usize) * (h as usize) * 4);
    for _ in 0..(w as usize * h as usize) {
        pixels.extend_from_slice(&rgba);
    }
    IconRgba {
        width: w,
        height: h,
        pixels,
    }
}

pub(crate) fn make_test_headless_runtime(
    tag: &str,
) -> (
    ShellRuntime,
    Arc<std::sync::atomic::AtomicUsize>,
    Arc<std::sync::atomic::AtomicUsize>,
    Arc<std::sync::atomic::AtomicUsize>,
    Vec<PathBuf>,
) {
    use std::sync::atomic::AtomicUsize;

    let pid = std::process::id();
    let base = std::env::temp_dir().join(format!("rune_shell_tray_test_{tag}_{pid}"));
    let pin_path = base.with_extension("pins.json");
    let settings_path = base.with_extension("settings.json");
    let _ = fs::remove_file(&pin_path);
    let _ = fs::remove_file(&settings_path);

    let layout = crate::layout::compute_shell_layout_from_metrics(MonitorMetrics::from_raw(
        0, 0, 2560, 1440, 144,
    ));
    let icon_store = Arc::new(UiIconStore::default());
    let mb_app = rune::App::new(rune::AppSpec::new(
        "Test Primary MenuBar",
        layout.menubar_size_dip,
        MenuBarState::default,
        shell_ui::menubar_view,
    ));
    let dock_app = rune::App::new(rune::AppSpec::new(
        "Test Dock",
        layout.dock_size_dip,
        DockState::default,
        shell_ui::dock_view,
    ));
    let pop_app = rune::App::new(rune::AppSpec::new(
        "Test Popover",
        (320.0, 240.0),
        PopoverState::default,
        shell_ui::popover_view,
    ));
    let sp_app = rune::App::new(rune::AppSpec::new(
        "Test Spotlight",
        (640.0, 64.0),
        SpotlightState::default,
        shell_ui::spotlight_view,
    ));

    let pin_store = PinStore::load_or_seed_at(pin_path.clone(), Vec::new);
    let settings_store = ShellSettingsStore::load_or_default_at(settings_path.clone());
    let runtime = ShellRuntime::new(
        layout,
        true,
        icon_store,
        mb_app.handle(),
        dock_app.handle(),
        pop_app.handle(),
        sp_app.handle(),
        Vec::new(),
        pin_store,
        settings_store,
        UiLocale::EnUs,
        false,
        None,
    );

    let primary_wakes = Arc::new(AtomicUsize::new(0));
    let pw = Arc::clone(&primary_wakes);
    runtime.set_menubar_wake(Arc::new(move || {
        pw.fetch_add(1, Ordering::AcqRel);
    }));

    let sec1_wakes = Arc::new(AtomicUsize::new(0));
    let s1w = Arc::clone(&sec1_wakes);
    let sec1_app = rune::App::new(rune::AppSpec::new(
        "Test Secondary MenuBar 1",
        (1920.0, shell_ui::MENUBAR_HEIGHT_DIP),
        MenuBarState::default,
        shell_ui::menubar_view,
    ));
    runtime.register_secondary_menubar_handle(
        0x2001,
        sec1_app.handle(),
        Arc::new(move || {
            s1w.fetch_add(1, Ordering::AcqRel);
        }),
        0x9001,
    );

    let sec2_wakes = Arc::new(AtomicUsize::new(0));
    let s2w = Arc::clone(&sec2_wakes);
    let sec2_app = rune::App::new(rune::AppSpec::new(
        "Test Secondary MenuBar 2",
        (1920.0, shell_ui::MENUBAR_HEIGHT_DIP),
        MenuBarState::default,
        shell_ui::menubar_view,
    ));
    runtime.register_secondary_menubar_handle(
        0x2002,
        sec2_app.handle(),
        Arc::new(move || {
            s2w.fetch_add(1, Ordering::AcqRel);
        }),
        0x9002,
    );

    (
        runtime,
        primary_wakes,
        sec1_wakes,
        sec2_wakes,
        vec![pin_path, settings_path],
    )
}


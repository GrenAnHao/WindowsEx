//! Early CLI parsing, GPU/logger warm-up, settings/locale loading, and live Win32 safety guards.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use rune::GpuMemoryPolicy;
use shell_compositor::register_tracked_dock_hwnd;
use shell_ui::UiLocale;
use shell_win32::{
    HotkeySpec, InstanceReplaceListener, InstanceStartupLock, ShellSettingsStore,
    capture_original_workarea_once, detect_system_locale, emergency_restore_all,
    init_shell_logger_with_level, is_previous_shell_instance_active, log_event, log_info,
    log_warn, restore_desktop_environment_now, signal_previous_shell_instance,
};

use crate::app::dock_compositor::{DOCK_VSYNC_ENTER_HINT, DOCK_VSYNC_HANDLES, DOCK_VSYNC_HWND};
use crate::cli::{ShellCliArgs, print_help};
use crate::os_services::wpn::{suppress as wpn_suppress, wpndb as wpn_db};
use crate::{startup_metrics, tray_diag};

/// Resolved CLI startup configuration shared across surface builders and post-Frame-0 bootstrap.
pub(super) struct StartupLaunchConfig {
    pub(super) spotlight_hotkey: HotkeySpec,
    pub(super) hotkey_label: String,
    pub(super) wpn_takeover_enabled: bool,
    pub(super) tray_tap_enabled: bool,
    pub(super) is_virtual_desktop: bool,
    pub(super) targeted_window: Option<String>,
    pub(super) targeted_scene: Option<String>,
    pub(super) requested_size_dip: Option<(f32, f32)>,
    pub(super) benchmark_startup_ms: Option<u64>,
    pub(super) enforce_menubar_workarea: bool,
    pub(super) want_hide_taskbar: bool,
    pub(super) widget_dev: bool,
}

/// Parses CLI flags, handles immediate exit diagnostics (`--help`, `--version`, `--list-tray`),
/// configures Rune's D3D12 suballocator block size, and enables stdout startup metrics if requested.
pub(super) fn parse_cli_or_exit(raw_args: Vec<String>) -> Option<ShellCliArgs> {
    // Bound D3D12 suballocator blocks to 4 MiB so the shared GPU device does not reserve
    // multiple ~26 MiB write-combine slabs at idle.
    rune::set_gpu_memory_policy(GpuMemoryPolicy::Manual {
        block_size: (4 * 1024 * 1024)..(4 * 1024 * 1024),
    });

    let cli = ShellCliArgs::parse(raw_args);
    if cli.show_help {
        print_help();
        return None;
    }
    if cli.show_version {
        println!("shell-app {}", env!("CARGO_PKG_VERSION"));
        return None;
    }
    // Read-only System Tray diagnostic: print every raw ToolbarWindow32 button and exit BEFORE any
    // COM / GPU / ExplorerGuard / AppBar initialization so the taskbar and work area stay untouched.
    if cli.list_tray {
        std::process::exit(tray_diag::run_list_tray_diagnostic());
    }
    if cli.dump_diag {
        std::process::exit(crate::diag_report::run_dump_diag_cli());
    }
    if let Some(audit_args) = cli.widget_audit_args {
        std::process::exit(crate::widgets::run_widget_audit_cli(&audit_args));
    }
    if cli.restore_desktop {
        let report = restore_desktop_environment_now();
        println!(
            "Restored desktop: shown_taskbars={}, restored_monitors={}, refreshed_maximized_windows={}",
            report.shown_tray_hwnds, report.restored_monitors, report.refreshed_windows
        );
        return None;
    }

    let env_startup_metrics = std::env::var("RUNE_SHELL_STARTUP_METRICS")
        .ok()
        .is_some_and(|v| {
            let trimmed = v.trim();
            !trimmed.is_empty() && trimmed != "0" && !trimmed.eq_ignore_ascii_case("false")
        });
    startup_metrics::enable_stdout_metrics(cli.startup_metrics || env_startup_metrics);
    Some(cli)
}

/// Clears main-thread Dock VSync TLS handles before `release_thread_backdrop_state()` runs.
pub(super) fn cleanup_main_thread_tls() {
    DOCK_VSYNC_HWND.store(0, Ordering::Release);
    DOCK_VSYNC_ENTER_HINT.store(false, Ordering::Release);
    register_tracked_dock_hwnd(0);
    let _ = DOCK_VSYNC_HANDLES.try_with(|cell| {
        *cell.borrow_mut() = None;
    });
}

/// Extracts resolved launch options and Spotlight hotkey configuration from parsed CLI flags.
pub(super) fn resolve_launch_config(cli: &ShellCliArgs) -> StartupLaunchConfig {
    let spotlight_hotkey = match cli.parsed_launcher_hotkey() {
        Ok(spec) => spec,
        Err(err) => {
            eprintln!(
                "[shell-app] warning: invalid --launcher-hotkey '{}' ({err}); falling back to Alt+Space",
                cli.launcher_hotkey
            );
            HotkeySpec::default_spotlight()
        }
    };
    let hotkey_label = spotlight_hotkey.label.clone();

    StartupLaunchConfig {
        spotlight_hotkey,
        hotkey_label,
        wpn_takeover_enabled: cli.should_enable_wpn_takeover(),
        tray_tap_enabled: cli.should_enable_tray_tap(),
        is_virtual_desktop: cli.is_virtual_desktop(),
        targeted_window: cli.targeted_window().map(str::to_string),
        targeted_scene: cli.targeted_scene().map(str::to_string),
        requested_size_dip: cli.requested_size_dip(),
        benchmark_startup_ms: cli.benchmark_startup_ms,
        enforce_menubar_workarea: cli.should_register_appbar(),
        want_hide_taskbar: cli.should_engage_explorer_guard() && !cli.keep_taskbar,
        widget_dev: cli.widget_dev,
    }
}

/// Starts background GPU/optical prewarming, emergency exit restore hook, file logger, and
/// signals any existing live shell-app instance to exit cleanly.
/// Cloneable handle used to attach [`ShellRuntime`] once `build_shell_surface_apps` constructs it.
#[derive(Clone)]
pub(super) struct EarlyReplaceBinder {
    runtime_slot: Arc<Mutex<Option<Arc<crate::state::ShellRuntime>>>>,
    replace_requested: Arc<AtomicBool>,
}

impl EarlyReplaceBinder {
    pub(super) fn bind_runtime(&self, runtime: Arc<crate::state::ShellRuntime>) {
        if let Ok(mut guard) = self.runtime_slot.lock() {
            *guard = Some(Arc::clone(&runtime));
        }
        if self.replace_requested.load(Ordering::Acquire) {
            runtime.quit_shell();
        }
    }
}

/// Early single-instance replace guard keeping `Local\RuneMacShellReplaceEvent` alive from
/// process startup until full teardown + `emergency_restore_all()` finish on exit.
pub(super) struct EarlyReplaceGuard {
    _listener: InstanceReplaceListener,
    binder: EarlyReplaceBinder,
}

impl EarlyReplaceGuard {
    pub(super) fn binder(&self) -> EarlyReplaceBinder {
        self.binder.clone()
    }

    pub(super) fn is_replace_requested(&self) -> bool {
        self.binder.replace_requested.load(Ordering::Acquire)
    }
}

pub(super) fn init_live_gpu_logger_and_handoff(
    dpi_v2_ok: bool,
    cli: &ShellCliArgs,
    benchmark_startup_ms: Option<u64>,
) -> Option<EarlyReplaceGuard> {
    let _startup_lock = if benchmark_startup_ms.is_none() {
        let lock = InstanceStartupLock::acquire_with_timeout(Duration::from_millis(4_000));
        if signal_previous_shell_instance() {
            let deadline = std::time::Instant::now() + Duration::from_millis(2_500);
            while is_previous_shell_instance_active() && std::time::Instant::now() < deadline {
                thread::sleep(Duration::from_millis(25));
            }
            thread::sleep(Duration::from_millis(120));
        }
        lock
    } else {
        None
    };

    init_shell_logger_with_level(
        true,
        cli.debug_log
            || cli.startup_metrics
            || benchmark_startup_ms.is_some()
            || cfg!(debug_assertions),
    );
    rune::on_diagnostic(|d| {
        log_event(
            "rune_diag",
            format!(
                "severity={} code={} window={} msg={}",
                d.severity(),
                d.code(),
                d.window().unwrap_or("none"),
                d.message()
            ),
        );
    });

    let replace_guard = if benchmark_startup_ms.is_none() {
        let binder = EarlyReplaceBinder {
            runtime_slot: Arc::new(Mutex::new(None)),
            replace_requested: Arc::new(AtomicBool::new(false)),
        };
        let runtime_slot = Arc::clone(&binder.runtime_slot);
        let replace_requested = Arc::clone(&binder.replace_requested);
        match InstanceReplaceListener::start(move || {
            replace_requested.store(true, Ordering::Release);
            log_info("received replace signal; exiting gracefully");
            let rt_opt = runtime_slot.lock().ok().and_then(|g| g.clone());
            if let Some(rt) = rt_opt {
                let _ = thread::Builder::new()
                    .name("shell-replace-exit-watchdog".into())
                    .spawn(|| {
                        thread::sleep(Duration::from_millis(750));
                        emergency_restore_all();
                        std::process::exit(0);
                    });
                rt.quit_shell();
            } else {
                emergency_restore_all();
                std::process::exit(0);
            }
        }) {
            Ok(listener) => Some(EarlyReplaceGuard {
                _listener: listener,
                binder,
            }),
            Err(err) => {
                log_warn(format!("early InstanceReplaceListener::start failed: {err}"));
                None
            }
        }
    } else {
        None
    };
    drop(_startup_lock);

    // Begin warming the single shared DX12 GPU device + pipelines on a background thread
    // immediately after single-instance handoff settles, running in parallel with
    // settings/pin loads, `ExplorerGuard::engage`, and `EventLoop::build`.
    rune::warm_gpu_with(rune::wgpu::Features::empty(), |d| {
        macos_optical::prewarm_optical_pipelines(d)
    });
    rune::fast_exit(emergency_restore_all);

    log_event(
        "startup",
        format!(
            "version={} dpi_v2_ok={dpi_v2_ok} pid={} debug_log={}",
            env!("CARGO_PKG_VERSION"),
            std::process::id(),
            shell_win32::is_debug_log_enabled()
        ),
    );
    replace_guard
}

/// Loads persistent user settings and resolves the initial UI locale and Dock auto-hide state.
pub(super) fn load_initial_settings_and_locale(
    cli: &ShellCliArgs,
    is_headless: bool,
) -> (ShellSettingsStore, UiLocale, bool) {
    // Load persistent user settings (`%APPDATA%\rune-mac-shell\settings.json`; defaults: system
    // `zh`/`en` + `dock_auto_hide = true`). Apply & persist CLI `--lang` when provided.
    let mut settings_store = ShellSettingsStore::load_or_default();
    let cli_locale = match cli.parsed_locale() {
        Ok(loc) => loc,
        Err(err) => {
            eprintln!("[shell-app] warning: {err}; using saved/system language");
            None
        }
    };
    let initial_locale = match cli_locale {
        Some(loc) => {
            if !is_headless && let Err(err) = settings_store.set_language(loc.code()) {
                eprintln!("[shell-app] ShellSettingsStore::set_language failed: {err}");
            }
            loc
        }
        None => UiLocale::from_code(&settings_store.settings().language)
            .unwrap_or_else(|| crate::state::system_to_ui_locale(detect_system_locale())),
    };
    let initial_dock_auto_hide = if is_headless {
        false
    } else {
        settings_store.settings().dock_auto_hide
    };
    if !is_headless {
        let s = settings_store.settings();
        let mons: Vec<String> = shell_win32::MonitorTopology::enumerate_live()
            .monitors()
            .iter()
            .map(|d| {
                format!(
                    "0x{:x}@{}dpi({}x{})",
                    d.hmonitor, d.metrics.dpi, d.metrics.size_phys.0, d.metrics.size_phys.1
                )
            })
            .collect();
        log_event(
            "startup",
            format!(
                "settings dock_auto_hide={} dodge_max={} reserve_mb={} reserve_dock={} dock_pos={} separate_spaces={} frosted={} game_mode={} monitors=[{}]",
                s.dock_auto_hide,
                s.dodge_maximized,
                s.reserve_menubar_workarea,
                s.reserve_dock_workarea,
                s.dock_position.as_str(),
                s.separate_spaces,
                s.menubar_frosted_bar,
                s.game_mode,
                mons.join(",")
            ),
        );
    }
    (settings_store, initial_locale, initial_dock_auto_hide)
}

/// Registers WPN crash/emergency restore hooks and captures the original primary workarea.
pub(super) fn setup_live_wpn_and_workarea_guards(
    cli: &ShellCliArgs,
    is_headless: bool,
    wpn_takeover_enabled: bool,
) {
    if !is_headless {
        wpn_db::install_badges_db_hooks();
        shell_win32::explorer_guard::register_extra_emergency_restore_hook(
            wpn_suppress::emergency_restore_wpn_suppression,
        );
        match wpn_suppress::check_and_restore_stale_marker(wpn_takeover_enabled) {
            Ok(wpn_suppress::StaleMarkerAction::RestoredFromCrash { original_value }) => {
                log_info(format!(
                    "restored stale WPN toast suppression marker from previous run (original_value={original_value:?})"
                ));
            }
            Ok(wpn_suppress::StaleMarkerAction::PreservedForTakeover { original_value }) => {
                log_info(format!(
                    "preserved pre-existing WPN toast suppression backup for takeover (original_value={original_value:?})"
                ));
            }
            Ok(wpn_suppress::StaleMarkerAction::Clean) => {}
            Err(err) => log_warn(format!(
                "wpn stale suppression marker self-check failed: {err}"
            )),
        }
    }
    if cli.should_register_appbar() {
        let _ = capture_original_workarea_once();
    }
}

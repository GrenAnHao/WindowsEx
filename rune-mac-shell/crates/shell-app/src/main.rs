#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! `rune-mac-shell` (`shell-app`) — Daily-driver macOS-inspired MenuBar, Liquid Glass Dock,
//! Sequoia Bento Control Center, Shared Frosted-Glass Popovers, and `Alt + Space` Spotlight Search
//! for Windows 11 (22H2–25H2).
//!
//! Four-Window Rune Architecture (`rune::try_run_windows_with_args`):
//! 1. `"menubar"`   — Fixed `28 DIP` top bar with live Win11 24H2 `NotifyIconSettings` + WIC PNG
//!    system tray, icon-only Volume & Control Center triggers, and `SPI_SETWORKAREA` reservation.
//! 2. `"dock"`      — `128 DIP` bottom transparent overlay with `PinStore`, vertical divider + live
//!    Recycle Bin, localized context menus, Smart Auto-Hide (`true` default), and `WM_NCHITTEST`
//!    click-through.
//! 3. `"popover"`   — Non-activating (`WS_EX_NOACTIVATE`) vibrant (`BackdropStyle::popover()`)
//!    frosted-glass surface for dropdown menus, Sequoia Bento Control Center (`中文 | EN`), and
//!    About This PC, dismissed automatically by `OutsideClickDismissGuard`.
//! 4. `"spotlight"` — Focus-acquiring (`no_activate = false`) `620 DIP` Spotlight launcher toggled
//!    via `--launcher-hotkey` (default `Alt+Space`), dismissed automatically by `FocusDismissSubclass`.
#![cfg_attr(not(test), warn(clippy::too_many_lines))]

mod app;
mod apps_launcher;
mod cli;
mod genie_actor;
mod layout;
mod multi_monitor;
pub mod os_services;
mod popovers;
mod spotlight;
mod startup_metrics;
mod state;
mod tray_diag;
mod watchdog;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use mimalloc::MiMalloc;
use rune::{App, AppSpec, GpuMemoryPolicy, RunOptions, WindowSpec};
use shell_compositor::{
    CompositorHotkeySpec, DisplayChangeKind, GlobalHotkeyGuard, HOTKEY_MOD_ALT,
    HOTKEY_MOD_NOREPEAT, HOTKEY_MOD_SHIFT, VK_OEM_3_U32, WINDOW_CYCLE_HOTKEY_ID,
    WinXHotkeyGuard, register_tracked_dock_hwnd, release_thread_backdrop_state,
};
use shell_ui::{
    APPS_LAUNCHER_HEIGHT_DIP, APPS_LAUNCHER_WIDTH_DIP, AppsLauncherCallbacks, AppsLauncherState,
    CONTROL_CENTER_TOTAL_HEIGHT_DIP, CONTROL_CENTER_WIDTH_DIP, DockBoundsDip, DockCallbacks,
    DockDragCaptureCallback, DockLayoutConfig, DockPinDragInCallback, DockPinReorderCallback,
    DockPinUnpinCallback,
    DockState, DownloadsStackClickCallback, MENUBAR_HEIGHT_DIP, MenuBarCallbacks, MenuBarState,
    POPOVER_SHADOW_MARGIN_DIP, PopoverCallbacks, PopoverContent, PopoverState,
    SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP, SPOTLIGHT_WIDTH_DIP, SpotlightCallbacks, SpotlightState,
    TOAST_BANNER_DEFAULT_HEIGHT_DIP, TOAST_BANNER_WIDTH_DIP, ToastBannerCallbacks,
    ToastBannerState, UiLocale, VOLUME_HUD_HEIGHT_DIP, VOLUME_HUD_WIDTH_DIP, apps_launcher_view,
    menubar_poll, menubar_view, popover_poll, popover_view, spotlight_view, toast_banner_poll,
    toast_banner_view,
};
use shell_win32::{
    AsyncDockIconLoader, ComGuard, DEFAULT_SPOTLIGHT_SCAN_DELAY_MS, DockSnapshot, ExplorerGuard,
    ExplorerGuardOptions, GenieMinimizeHook, GlobalHotkeyListener, HotkeySpec, IconOverrideStore,
    InstanceReplaceListener, OleThreadGuard, PinStore, RecentAppStore,
    ShellSettingsStore, SpotlightIndexer, TrayTracker, WindowFlashEvent, WindowTracker,
    capture_original_workarea_once, cycle_foreground_app_windows, detect_system_locale_is_zh,
    emergency_restore_all, enumerate_all_monitor_metrics, enumerate_notify_icon_settings,
    init_shell_logger_with_level, initial_recycle_bin_status, install_menubar_appbar_subclass,
    log_info, log_warn, open_recycle_bin, prune_dead_app_hidden_hwnds,
    query_monitor_metrics_for_hwnd, query_recycle_bin_async, release_thread_tray_uia,
    resolve_downloads_folder, set_tray_hover_winevent_watch, signal_previous_shell_instance,
    take_pending_genie_recapture_hwnd,
};
use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};

use crate::app::bootstrap::{
    build_fallback_demo_items, build_fast_initial_dock_entries_with_recents,
    build_fast_initial_menubar_state, build_initial_dock_entries_with_recents,
    build_initial_menubar_state, dock_scene_hover, extract_win32_hwnd,
    home_indicator_scene_dark_bg, home_indicator_scene_dark_fs_idle, home_indicator_scene_white_bg,
    home_indicator_scene_white_idle, home_indicator_scene_white_rt,
    menubar_scene_battery_80_on_battery, menubar_scene_battery_full_charging,
    popover_scene_apple_menu, popover_scene_apple_menu_light, popover_scene_apple_menu_power,
    popover_scene_apple_menu_rt, popover_scene_apple_menu_tools, popover_scene_cc_bluetooth,
    popover_scene_cc_main, popover_scene_cc_wifi, popover_scene_cc_wired,
    popover_scene_menubar_network_wifi, popover_scene_menubar_network_wired,
    select_primary_display, shell_overlay_window_options,
};
use crate::app::home_indicator_host::HomeIndicatorHost;
use crate::app::dock_compositor::{
    DOCK_BLANK_RCLICK_SLOT, DOCK_COMPOSITOR_SLOT, DOCK_ICON_DRAIN_SLOT,
    DOCK_LIVE_MONITOR_WIDTH_DIP_BITS, DOCK_VSYNC_ENTER_HINT, DOCK_VSYNC_HANDLES, DOCK_VSYNC_HWND,
    DockCompositorState, MULTI_MONITOR_RECONCILE_SLOT, PENDING_DOCK_DPI_SYNC,
    PENDING_DOCK_REPOSITION, PendingDockReposition, current_dock_vsync_dpi,
    enqueue_dock_reposition, execute_dock_app_click, execute_dock_app_middle_click,
    prepare_dock_hwnd_unlocked, prepare_menubar_hwnd_unlocked, publish_dock_vsync_dpi, publish_live_dock_monitor_width_dip,
    shell_dock_poll, shell_dock_view,
};
use crate::app::event_loop::{
    apply_live_display_layout, spawn_autohide_and_fullscreen_poller, spawn_status_and_media_poller,
    start_os_services_hub,
};
use crate::app::menubar_compositor::{
    MENUBAR_COMPOSITOR_SLOT, MenuBarCompositorState, SecondaryMenuBarHost,
};
use crate::app::safety::{LiveServices, PostFrame0Gate, sync_wgpu_ready_metric};
use crate::app::tray_hover::{TrayHoverSessionState, build_live_menubar_callbacks};
use crate::apps_launcher::{AppsLauncherController, build_apps_launcher_callbacks};
use crate::cli::{ShellCliArgs, print_help, should_attach_parent_console};
use crate::genie_actor::GenieActorGuard;
use crate::layout::compute_shell_layout_from_metrics;
use crate::os_services::wpn::{
    WpnServiceConfig, WpnServiceHandle, suppress as wpn_suppress, wpndb as wpn_db,
};
use crate::popovers::{
    PopoverController, PopoverMonitorContext, ToastBannerController, VolumeHudController,
    build_popover_callbacks, build_toast_banner_callbacks, handle_incoming_tray_balloon,
    handle_incoming_wpn_event, handle_window_fan_select_action, open_dock_app_context_menu,
    open_dock_settings_menu, open_downloads_stack_context_menu, open_downloads_stack_popover,
    open_recycle_bin_context_menu, toggle_apple_menu_from_hotkey,
};
use crate::spotlight::{SpotlightController, build_spotlight_callbacks};
use crate::state::{ShellRuntime, UiIconStore, sync_apps_launcher_pin};
use crate::watchdog::{ShellWatchdog, UiStage, enter_ui_stage, monotonic_now_ms, record_ui_heartbeat};

/// Use Microsoft's `mimalloc` (v3) as the process-wide Rust global allocator for lower
/// lock contention across UI, compositor, and background Win32 polling threads and faster
/// small/medium frame allocations.
#[global_allocator]
static GLOBAL: MiMalloc = MiMalloc;


/// Attaches the parent terminal console on demand when CLI/diagnostic flags (`--help`, `--snap`,
/// `--benchmark-startup`, etc.) are passed to the Release `windows_subsystem = "windows"` binary.
#[inline]
fn attach_parent_console_on_demand() {
    // SAFETY: `ATTACH_PARENT_PROCESS` attaches standard handles to an invoking terminal if one
    // exists, and harmlessly returns an error when launched without a parent console or when
    // stdout/stderr are already redirected to pipes.
    let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

/// Restores Explorer, AppBar, tray tap, and `NOC_GLOBAL_SETTING_TOASTS_ENABLED` synchronously
/// when a primary shell surface (`menubar` or `dock`) receives `WM_CLOSE` (e.g. `taskkill /PID`
/// or `Alt+F4`), then quits the multi-window Rune loop so `.windowless()` helper hosts
/// (`keep_running = true`) never keep the process alive headless.
fn on_primary_shell_window_close<S>(_state: &mut S, tx: &mut rune::Tx) {
    emergency_restore_all();
    tx.quit();
}

/// Idempotent quit-hook restoration guard covering OS session-end / programmatic quit paths.
fn on_primary_shell_window_quit<S>(_state: &mut S, _tx: &mut rune::Tx) {
    emergency_restore_all();
}


#[allow(clippy::too_many_lines)]
fn main() {
    let dpi_v2_ok = shell_win32::dpi::enable_process_per_monitor_dpi_v2();
    startup_metrics::mark_process_start();

    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    if should_attach_parent_console(&raw_args) {
        attach_parent_console_on_demand();
    }

    // Bound D3D12 suballocator blocks to 4 MiB so the shared GPU device does not reserve
    // multiple ~26 MiB write-combine slabs at idle.
    rune::set_gpu_memory_policy(GpuMemoryPolicy::Manual {
        block_size: (4 * 1024 * 1024)..(4 * 1024 * 1024),
    });

    let cli = ShellCliArgs::parse(raw_args);
    if cli.show_help {
        print_help();
        return;
    }
    if cli.show_version {
        println!("shell-app {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    // Read-only System Tray diagnostic: print every raw ToolbarWindow32 button and exit BEFORE any
    // COM / GPU / ExplorerGuard / AppBar initialization so the taskbar and work area stay untouched.
    if cli.list_tray {
        std::process::exit(tray_diag::run_list_tray_diagnostic());
    }

    let env_startup_metrics = std::env::var("RUNE_SHELL_STARTUP_METRICS")
        .ok()
        .is_some_and(|v| {
            let trimmed = v.trim();
            !trimmed.is_empty() && trimmed != "0" && !trimmed.eq_ignore_ascii_case("false")
        });
    startup_metrics::enable_stdout_metrics(cli.startup_metrics || env_startup_metrics);

    // Lock the main UI thread into OLE STA before GPU/DX12 drivers or WinRT Composition can
    // implicitly initialize COM as MTA (`COINIT_MULTITHREADED`) and break Dock `RegisterDragDrop`.
    let _ole_main_guard = match OleThreadGuard::init() {
        Ok(guard) => Some(guard),
        Err(err) => {
            eprintln!("[shell-app] OleThreadGuard::init failed: {err}");
            None
        }
    };
    struct MainThreadTlsCleanupGuard;
    impl Drop for MainThreadTlsCleanupGuard {
        fn drop(&mut self) {
            DOCK_VSYNC_HWND.store(0, Ordering::Release);
            DOCK_VSYNC_ENTER_HINT.store(false, Ordering::Release);
            register_tracked_dock_hwnd(0);
            let _ = DOCK_VSYNC_HANDLES.try_with(|cell| {
                *cell.borrow_mut() = None;
            });
            release_thread_backdrop_state();
            release_thread_tray_uia();
        }
    }
    let _main_tls_guard = MainThreadTlsCleanupGuard;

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

    let is_headless = cli.is_headless();
    let wpn_takeover_enabled = cli.should_enable_wpn_takeover();
    let tray_tap_enabled = cli.should_enable_tray_tap();
    let is_virtual_desktop = cli.is_virtual_desktop();
    let targeted_window = cli.targeted_window().map(str::to_string);
    let requested_size_dip = cli.requested_size_dip();
    let benchmark_startup_ms = cli.benchmark_startup_ms;

    if !is_headless {
        // Begin warming the single shared DX12 GPU device + pipelines on a background thread
        // immediately after `set_gpu_memory_policy` and `OleThreadGuard::init`, running in
        // parallel with settings/pin loads, `ExplorerGuard::engage`, and `EventLoop::build`.
        rune::warm_gpu_with(rune::wgpu::Features::empty(), |d| {
            macos_optical::prewarm_optical_pipelines(d)
        });
        rune::fast_exit(emergency_restore_all);
        init_shell_logger_with_level(
            true,
            cli.debug_log
                || cli.startup_metrics
                || benchmark_startup_ms.is_some()
                || cfg!(debug_assertions),
        );
        if benchmark_startup_ms.is_none() && signal_previous_shell_instance() {
            log_info("signaled previous shell-app instance to exit cleanly");
            thread::sleep(Duration::from_millis(450));
        }
        log_info(format!(
            "shell-app starting dpi_v2_ok={dpi_v2_ok} pid={}",
            std::process::id()
        ));
    }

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
        None => UiLocale::from_code(&settings_store.settings().language).unwrap_or_else(|| {
            if detect_system_locale_is_zh() {
                UiLocale::ZhCn
            } else {
                UiLocale::EnUs
            }
        }),
    };
    let initial_dock_auto_hide = if is_headless {
        false
    } else {
        settings_store.settings().dock_auto_hide
    };

    // Safety Guard #1: ALWAYS install panic + Ctrl+C/close/logoff/shutdown restoration hooks and
    // capture the original primary monitor `SPI_GETWORKAREA` BEFORE touching Explorer or AppBars.
    // Atomic Handoff (Req 2): engage `ExplorerGuard` with `defer_taskbar_hide: true` so the
    // native Windows taskbar stays visible until Dock Frame 0 finishes `surface.present()`!
    ExplorerGuard::install_panic_and_ctrlc_hooks();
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

    let _explorer_guard: Option<Arc<ExplorerGuard>> = if cli.should_engage_explorer_guard() {
        match ExplorerGuard::engage(ExplorerGuardOptions {
            hide_taskbar: !cli.keep_taskbar,
            hide_desktop_icons: cli.hide_desktop_icons,
            defer_taskbar_hide: true,
        }) {
            Ok(guard) => Some(Arc::new(guard)),
            Err(err) => {
                eprintln!("[shell-app] ExplorerGuard::engage failed: {err}");
                None
            }
        }
    } else {
        None
    };
    let explorer_guard_for_frame0 = _explorer_guard.as_ref().map(Arc::downgrade);
    let want_hide_taskbar = cli.should_engage_explorer_guard() && !cli.keep_taskbar;

    let dock_compositor = Arc::new(Mutex::new(DockCompositorState::new()));
    let menubar_compositor = Arc::new(Mutex::new(MenuBarCompositorState::new()));
    let popover_controller = Arc::new(Mutex::new(PopoverController::new(
        hotkey_label,
        !is_headless,
    )));
    let spotlight_controller = Arc::new(Mutex::new(SpotlightController::new(!is_headless)));
    let apps_launcher_controller = Arc::new(Mutex::new(AppsLauncherController::new(!is_headless)));
    let secondary_menubar_host = Arc::new(Mutex::new(SecondaryMenuBarHost::default()));
    let home_indicator_host = Arc::new(Mutex::new(HomeIndicatorHost::default()));
    let live_services = Arc::new(Mutex::new(LiveServices::empty()));
    let frame0_gate = Arc::new(PostFrame0Gate::new());
    let bootstrap_stop = Arc::new(AtomicBool::new(false));
    let bootstrap_thread: Arc<Mutex<Option<JoinHandle<()>>>> = Arc::new(Mutex::new(None));
    let enforce_menubar_workarea = cli.should_register_appbar();

    let dock_comp_for_factory = Arc::clone(&dock_compositor);
    let menu_comp_for_factory = Arc::clone(&menubar_compositor);
    let pop_for_factory = Arc::clone(&popover_controller);
    let sp_for_factory = Arc::clone(&spotlight_controller);
    let apps_for_factory = Arc::clone(&apps_launcher_controller);
    let sec_for_factory = Arc::clone(&secondary_menubar_host);
    let home_ind_for_factory = Arc::clone(&home_indicator_host);
    let services_for_factory = Arc::clone(&live_services);
    let frame0_gate_for_factory = Arc::clone(&frame0_gate);
    let bootstrap_stop_for_factory = Arc::clone(&bootstrap_stop);
    let bootstrap_thread_for_factory = Arc::clone(&bootstrap_thread);

    let run_result = rune::try_run_windows_with_args(
        RunOptions::default(),
        cli.rune_args,
        move |displays| {
            let base_layout = select_primary_display(displays);
            let icon_store = if is_headless {
                Arc::new(UiIconStore::default())
            } else {
                Arc::new(UiIconStore::with_async_loader(Arc::new(
                    AsyncDockIconLoader::start_default(),
                )))
            };
            let mut pin_store = PinStore::load_or_seed();
            let initial_settings = settings_store.settings().clone().normalized();
            if !is_headless {
                let _ = sync_apps_launcher_pin(
                    &mut pin_store,
                    initial_settings.show_apps_launcher,
                    initial_locale,
                );
            }
            let initial_recent_store = if is_headless {
                RecentAppStore::load_or_empty_at(std::env::temp_dir().join(format!(
                    "rune_shell_headless_init_recents_{}.json",
                    std::process::id()
                )))
            } else {
                RecentAppStore::load_or_empty()
            };
            let initial_override_store = if is_headless {
                IconOverrideStore::load_or_empty_at(std::env::temp_dir().join(format!(
                    "rune_shell_headless_init_overrides_{}.json",
                    std::process::id()
                )))
            } else {
                IconOverrideStore::load_or_empty()
            };

            let (initial_entries, initial_recent_ids) = if is_headless {
                build_initial_dock_entries_with_recents(
                    &pin_store,
                    &initial_recent_store,
                    initial_settings.show_recents,
                )
            } else {
                build_fast_initial_dock_entries_with_recents(
                    &pin_store,
                    &initial_recent_store,
                    initial_settings.show_recents,
                )
            };
            let initial_pinned_count = initial_entries.iter().filter(|e| e.is_pinned).count();
            let initial_dock_cfg = DockLayoutConfig {
                base_icon_dip: initial_settings.dock_icon_size_dip as f32,
                max_scale: initial_settings.dock_magnify_percent as f32 / 100.0,
                pinned_count: initial_pinned_count,
                trailing_utility_count: if initial_settings.downloads_stack { 2 } else { 1 },
            };
            let layout = if is_headless {
                base_layout.with_dock_scale_metrics_for_layout(
                    initial_entries.len(),
                    initial_dock_cfg,
                )
            } else {
                base_layout.with_dock_layout_config(initial_entries.len(), initial_dock_cfg)
            };
            let initial_items = if initial_entries.is_empty() && is_headless {
                build_fallback_demo_items()
            } else {
                icon_store.build_dock_items_with_options(
                    &initial_entries,
                    initial_settings.icon_tiles,
                    Some(&initial_override_store),
                )
            };
            let initial_downloads_path =
                resolve_downloads_folder(initial_settings.downloads_folder.as_deref());
            let initial_downloads_stack = icon_store.build_downloads_stack_view(
                initial_settings.downloads_stack,
                initial_downloads_path.as_deref(),
                initial_locale,
            );

            let initial_dock_size_dip = if is_headless && !is_virtual_desktop {
                requested_size_dip.unwrap_or(layout.dock_size_dip)
            } else {
                layout.dock_size_dip
            };

            // Dynamic Dock squircle bounds mirror (live `HostBackdrop` commits post-Present in
            // `.on_frame_drawn`, while `InteractiveHitRegions` updates lockstep on every frame).
            let dock_comp_for_bounds = Arc::clone(&dock_comp_for_factory);
            let on_bounds_changed = Arc::new(move |bounds: DockBoundsDip| {
                let _stage = enter_ui_stage(UiStage::BoundsSync);
                if let Ok(mut comp) = dock_comp_for_bounds.lock() {
                    comp.record_bounds_from_callback(bounds);
                }
            });
            let dock_comp_for_anim = Arc::clone(&dock_comp_for_factory);
            let on_animation_active = Arc::new(move |active: bool| {
                if let Ok(comp) = dock_comp_for_anim.lock() {
                    comp.set_anim_timer_active(active);
                }
            });

            let initial_dock_callbacks = DockCallbacks {
                on_bounds_changed: Some(on_bounds_changed),
                on_animation_active: Some(on_animation_active),
                ..Default::default()
            };
            let initial_monitor_width_dip = if is_headless && !is_virtual_desktop {
                requested_size_dip
                    .map(|(w, _)| w)
                    .unwrap_or(layout.monitor_width_dip())
            } else {
                publish_live_dock_monitor_width_dip(layout.monitor_width_dip());
                layout.monitor_width_dip()
            };
            let mut initial_dock_state =
                DockState::new(initial_items, initial_dock_callbacks, initial_dock_size_dip);
            initial_dock_state.set_external_cursor_sampling(!is_headless);
            initial_dock_state.set_monitor_width_dip(initial_monitor_width_dip);
            initial_dock_state.set_base_icon_size_dip(initial_dock_cfg.base_icon_dip);
            initial_dock_state.set_max_scale(initial_dock_cfg.max_scale);
            initial_dock_state.set_recent_app_ids(initial_recent_ids);
            initial_dock_state.set_locale(initial_locale);
            initial_dock_state.set_downloads_stack(initial_downloads_stack);
            let initial_recycle_status = if is_headless {
                shell_win32::query_recycle_bin()
            } else {
                initial_recycle_bin_status()
            };
            let initial_recycle =
                icon_store.build_recycle_bin_view(initial_recycle_status, initial_locale);
            initial_dock_state.set_recycle_bin(initial_recycle);

            let dock_spec = AppSpec {
                scenes: &[("hover", dock_scene_hover)],
                poll: Some(shell_dock_poll),
                ..AppSpec::new(
                    "Rune Dock",
                    initial_dock_size_dip,
                    DockState::default,
                    shell_dock_view,
                )
            };
            let dock_comp_for_frame = Arc::clone(&dock_comp_for_factory);
            let frame0_gate_for_dock = Arc::clone(&frame0_gate_for_factory);
            let mut dock_app = App::new(dock_spec)
                .compositor(macos_optical::OpticalCompositor::new())
                .frame_latency(1)
                .init(move || initial_dock_state)
                .on_frame_drawn(move |rt| {
                    let _tick_probe = startup_metrics::MainThreadTickProbe::enter();
                    let presented_rt = rt.state.reduce_transparency;
                    let presented_bounds = rt.state.current_animated_bounds();
                    let presented_hit_rect = rt.state.current_pill_hit_rect();
                    let presented_hide_progress = rt.state.hide_progress();
                    if let Ok(mut guard) = dock_comp_for_frame.lock() {
                        guard.sync_presented_hide_progress(presented_hide_progress);
                        guard.sync_presented_frame(
                            presented_bounds,
                            presented_hit_rect,
                            presented_rt,
                        );
                    }
                    if startup_metrics::global().on_dock_frame_presented()
                        == startup_metrics::StartupHandoffAction::TriggerDeferredHideAndBootstrap
                    {
                        sync_wgpu_ready_metric();
                        if !is_headless {
                            let mut hid_native = false;
                            if want_hide_taskbar
                                && let Some(eg) =
                                    explorer_guard_for_frame0.as_ref().and_then(Weak::upgrade)
                            {
                                hid_native = eg.hide_taskbars_now();
                            }
                            startup_metrics::global().record_native_tray_hidden(!hid_native);
                            frame0_gate_for_dock.notify_ready();
                            if let Some(snap) =
                                startup_metrics::global().take_ready_summary_once()
                            {
                                startup_metrics::emit_metrics_line(&snap);
                            }
                        } else {
                            startup_metrics::global().record_native_tray_hidden(true);
                        }
                    }
                })
                .on_window_geometry(|state, geom, _| {
                    let scale = if geom.scale_factor.is_finite() && geom.scale_factor > 0.0 {
                        geom.scale_factor as f32
                    } else {
                        1.0
                    };
                    let width_dip = (geom.physical_size.0 as f32) / scale;
                    let height_dip = (geom.physical_size.1 as f32) / scale;
                    let prev_scale = current_dock_vsync_dpi();
                    publish_dock_vsync_dpi(scale);
                    let prev_size = state.window_size;
                    state.set_pixel_scale(scale);
                    let live_mw =
                        f32::from_bits(DOCK_LIVE_MONITOR_WIDTH_DIP_BITS.load(Ordering::Acquire));
                    if live_mw.is_finite() && live_mw > 0.0 {
                        state.set_monitor_width_dip(live_mw);
                    } else if width_dip.is_finite() && width_dip > 0.0 {
                        state.set_monitor_width_dip(width_dip);
                    }
                    state.set_window_size(width_dip, height_dip);
                    (prev_scale - scale).abs() > 1e-3
                        || (prev_size.0 - width_dip).abs() > 0.25
                        || (prev_size.1 - height_dip).abs() > 0.25
                });
            if !is_headless {
                dock_app = dock_app
                    .on_close(on_primary_shell_window_close)
                    .on_quit(on_primary_shell_window_quit);
            }
            let dock_handle = dock_app.handle();

            // MenuBar window state + spec (fixed 28 DIP height — never resized for dropdowns!).
            *DOCK_COMPOSITOR_SLOT
                .get_or_init(|| Mutex::new(None))
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(Arc::clone(&dock_comp_for_factory));
            let menu_comp_for_geom = Arc::clone(&menu_comp_for_factory);
            *MENUBAR_COMPOSITOR_SLOT
                .get_or_init(|| Mutex::new(None))
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(menu_comp_for_geom);

            // In headless `--snap` mode (`TrayTracker` is disabled), seed real Win11
            // `NotifyIconSettings` icons directly for crisp snapshots. In live mode, `TrayTracker`
            // runs asynchronously after Dock Frame 0 so startup never blocks on COM/UIA/WIC.
            let seeded_tray = if is_headless {
                enumerate_notify_icon_settings()
            } else {
                Vec::new()
            };
            let initial_menubar_width_dip = if is_headless && !is_virtual_desktop {
                requested_size_dip
                    .map(|(w, _)| w)
                    .unwrap_or(layout.menubar_size_dip.0)
            } else {
                layout.menubar_size_dip.0
            };
            let mut initial_menubar_state = if is_headless {
                build_initial_menubar_state(
                    MenuBarCallbacks::default(),
                    initial_locale,
                    &icon_store,
                    &seeded_tray,
                )
            } else {
                build_fast_initial_menubar_state(
                    MenuBarCallbacks::default(),
                    initial_locale,
                    &icon_store,
                    &seeded_tray,
                )
            };
            initial_menubar_state.window_width_dip = initial_menubar_width_dip;
            let menubar_spec = AppSpec {
                scenes: &[
                    ("battery-full-charging", menubar_scene_battery_full_charging),
                    ("battery-80-on-battery", menubar_scene_battery_80_on_battery),
                ],
                poll: Some(menubar_poll),
                ..AppSpec::new(
                    "Rune MenuBar",
                    (initial_menubar_width_dip, MENUBAR_HEIGHT_DIP),
                    MenuBarState::default,
                    menubar_view,
                )
            };
            let mut menubar_app = App::new(menubar_spec)
                .compositor(macos_optical::OpticalCompositor::new())
                .frame_latency(1)
                .init(move || initial_menubar_state)
                .on_window_geometry(|state, geom, _| {
                    let scale = if geom.scale_factor.is_finite() && geom.scale_factor > 0.0 {
                        geom.scale_factor as f32
                    } else {
                        1.0
                    };
                    let width_dip = (geom.physical_size.0 as f32) / scale;
                    let height_dip = (geom.physical_size.1 as f32) / scale;
                    let width_changed = (state.window_width_dip - width_dip).abs() > 0.5;
                    state.window_width_dip = width_dip;
                    let comp = MENUBAR_COMPOSITOR_SLOT.get().and_then(|slot| {
                        slot.lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .as_ref()
                            .cloned()
                    });
                    if let Some(comp) = comp
                        && let Ok(mut guard) = comp.lock()
                    {
                        guard.apply_geometry(width_dip, height_dip, scale);
                    }
                    width_changed
                })
                .on_frame_drawn(|rt| {
                    let _tick_probe = startup_metrics::MainThreadTickProbe::enter();
                    let presented_mode = rt.state.backdrop_mode;
                    let presented_rt = rt.state.reduce_transparency;
                    let comp = MENUBAR_COMPOSITOR_SLOT.get().and_then(|slot| {
                        slot.lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .as_ref()
                            .cloned()
                    });
                    if let Some(comp) = comp
                        && let Ok(mut guard) = comp.lock()
                    {
                        guard.sync_presented_backdrop_mode(presented_mode, presented_rt);
                    }
                    if startup_metrics::global().record_menubar_first_frame() {
                        sync_wgpu_ready_metric();
                        if let Some(snap) = startup_metrics::global().take_ready_summary_once() {
                            startup_metrics::emit_metrics_line(&snap);
                        }
                    }
                });
            if !is_headless {
                menubar_app = menubar_app
                    .on_close(on_primary_shell_window_close)
                    .on_quit(on_primary_shell_window_quit);
            }
            let menubar_handle = menubar_app.handle();

            // Popover window (lazily created & GPU-released on close in live mode, WS_EX_NOACTIVATE).
            let popover_spec = AppSpec {
                scenes: &[
                    ("cc-main", popover_scene_cc_main),
                    ("cc-wired", popover_scene_cc_wired),
                    ("cc-wifi", popover_scene_cc_wifi),
                    ("cc-bluetooth", popover_scene_cc_bluetooth),
                    ("menubar-network-wifi", popover_scene_menubar_network_wifi),
                    ("menubar-network-wired", popover_scene_menubar_network_wired),
                    ("apple-menu", popover_scene_apple_menu),
                    ("apple-menu-tools", popover_scene_apple_menu_tools),
                    ("apple-menu-power", popover_scene_apple_menu_power),
                    ("apple-menu-light", popover_scene_apple_menu_light),
                    ("apple-menu-rt", popover_scene_apple_menu_rt),
                ],
                poll: Some(popover_poll),
                ..AppSpec::new(
                    "Rune Popover",
                    (CONTROL_CENTER_WIDTH_DIP, CONTROL_CENTER_TOTAL_HEIGHT_DIP),
                    PopoverState::default,
                    popover_view,
                )
            };
            let mut popover_app = App::new(popover_spec)
                .compositor(macos_optical::OpticalCompositor::new())
                .frame_latency(1)
                .init(move || {
                let mut st = PopoverState::new(PopoverContent::default(), PopoverCallbacks::default());
                st.set_locale(initial_locale);
                if !is_headless {
                    st.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
                }
                st
            });
            let popover_handle = popover_app.handle();

            // Spotlight window (lazily created & GPU-released on close in live mode, focusable).
            let spotlight_spec = AppSpec::new(
                "Rune Spotlight",
                (SPOTLIGHT_WIDTH_DIP, SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP + 2.0),
                SpotlightState::default,
                spotlight_view,
            );
            let mut spotlight_app = App::new(spotlight_spec)
                .compositor(macos_optical::OpticalCompositor::new())
                .frame_latency(1)
                .init(move || {
                let mut st = SpotlightState::new(SpotlightCallbacks::default());
                st.set_locale(initial_locale);
                if !is_headless {
                    st.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
                }
                st
            });
            let spotlight_handle = spotlight_app.handle();

            // Dock Apps Launcher window (lazily created & GPU-released on close in live mode, focusable).
            let apps_launcher_spec = AppSpec::new(
                "Rune Apps Launcher",
                (APPS_LAUNCHER_WIDTH_DIP, APPS_LAUNCHER_HEIGHT_DIP),
                AppsLauncherState::default,
                apps_launcher_view,
            );
            let mut apps_launcher_app = App::new(apps_launcher_spec)
                .compositor(macos_optical::OpticalCompositor::new())
                .frame_latency(1)
                .init(move || {
                    let mut st = AppsLauncherState::new(AppsLauncherCallbacks::default());
                    st.set_locale(initial_locale);
                    if !is_headless {
                        st.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
                    }
                    st
                });
            let apps_launcher_handle = apps_launcher_app.handle();

            // Tahoe Mini Volume HUD window (lazily created, WS_EX_NOACTIVATE | WS_EX_TRANSPARENT).
            let volume_hud_spec = AppSpec {
                poll: Some(popover_poll),
                ..AppSpec::new(
                    "Rune Volume HUD",
                    (VOLUME_HUD_WIDTH_DIP, VOLUME_HUD_HEIGHT_DIP),
                    PopoverState::default,
                    popover_view,
                )
            };
            let mut volume_hud_app = App::new(volume_hud_spec)
                .compositor(macos_optical::OpticalCompositor::new())
                .frame_latency(1)
                .init(move || {
                let mut st = PopoverState::new(
                    PopoverContent::VolumeHud {
                        level: 0,
                        muted: false,
                        locale: initial_locale,
                    },
                    PopoverCallbacks::default(),
                );
                st.set_locale(initial_locale);
                if !is_headless {
                    st.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
                }
                st
            });
            let volume_hud_handle = volume_hud_app.handle();
            let volume_hud_init = VolumeHudController::new(
                volume_hud_handle.clone(),
                !is_headless,
            );
            let volume_hud_visible = volume_hud_init.visible_flag();
            let volume_hud_controller = Arc::new(Mutex::new(volume_hud_init));
            if let Ok(mut pop) = pop_for_factory.lock() {
                pop.set_volume_hud(Arc::downgrade(&volume_hud_controller));
            }

            // Floating top-right desktop Toast Notification Banner window (strictly omitted in
            // headless modes and when both `--no-wpn-takeover` and `--no-tray-tap` are active;
            // 0 cards => 0 fps & GPU released).
            let (
                mut toast_banner_app_opt,
                toast_banner_handle_opt,
                toast_banner_controller_opt,
                toast_banner_callbacks_slot_opt,
            ) = if !is_headless && (wpn_takeover_enabled || tray_tap_enabled) {
                let toast_banner_spec = AppSpec {
                    poll: Some(toast_banner_poll),
                    ..AppSpec::new(
                        "Rune Toast Banner",
                        (
                            TOAST_BANNER_WIDTH_DIP + POPOVER_SHADOW_MARGIN_DIP * 2.0,
                            TOAST_BANNER_DEFAULT_HEIGHT_DIP + POPOVER_SHADOW_MARGIN_DIP * 2.0,
                        ),
                        ToastBannerState::default,
                        toast_banner_view,
                    )
                };
                // Populate real `ToastBannerCallbacks` once `runtime` is built (before factory
                // returns), so `ToastBannerState::new(...)` receives live callbacks on Frame 0
                // without relying on deferred `update()` drains while windowless.
                let tb_callbacks_slot: Arc<Mutex<Option<ToastBannerCallbacks>>> =
                    Arc::new(Mutex::new(None));
                let tb_callbacks_init = Arc::clone(&tb_callbacks_slot);
                let app = App::new(toast_banner_spec)
                    .compositor(macos_optical::OpticalCompositor::new())
                    .frame_latency(1)
                    .init(move || {
                    let callbacks = tb_callbacks_init
                        .lock()
                        .ok()
                        .and_then(|mut slot| slot.take())
                        .unwrap_or_default();
                    let mut st = ToastBannerState::new(callbacks);
                    st.set_locale(initial_locale);
                    st.shadow_margin_dip = POPOVER_SHADOW_MARGIN_DIP;
                    st
                });
                let handle = app.handle();
                let ctrl = Arc::new(Mutex::new(ToastBannerController::new(
                    handle.clone(),
                    true,
                )));
                (Some(app), Some(handle), Some(ctrl), Some(tb_callbacks_slot))
            } else {
                (None, None, None, None)
            };

            // Create deferred SpotlightIndexer only outside headless mode: scanning `%ProgramData%`
            // Start Menu `.lnk` shortcuts starts `>= 350ms` AFTER Dock Frame 0 presents!
            let spotlight_indexer = if !is_headless {
                let idx = SpotlightIndexer::new_deferred();
                idx.set_locale_is_zh(initial_locale == UiLocale::ZhCn);
                Some(idx)
            } else {
                None
            };

            let runtime = Arc::new(ShellRuntime::new(
                layout,
                is_headless,
                Arc::clone(&icon_store),
                menubar_handle.clone(),
                dock_handle.clone(),
                popover_handle.clone(),
                spotlight_handle.clone(),
                initial_entries,
                pin_store,
                settings_store,
                initial_locale,
                initial_dock_auto_hide,
                spotlight_indexer,
            ));
            runtime.set_enforce_menubar_workarea(enforce_menubar_workarea);
            runtime.set_hide_native_taskbars(want_hide_taskbar);
            {
                let init_cfg = runtime.current_motion_config();
                let init_rm = runtime.effective_reduce_motion();
                let init_rt = runtime.effective_reduce_transparency();
                let cfg_d = init_cfg.clone();
                dock_handle.update(move |st, _| {
                    st.set_motion_config(cfg_d);
                    st.set_reduce_motion(init_rm);
                    st.set_reduce_transparency(init_rt);
                });
                let cfg_m = init_cfg.clone();
                menubar_handle.update(move |st, _| {
                    st.motion_config = cfg_m;
                    st.reduce_motion = init_rm;
                    st.set_reduce_transparency(init_rt);
                });
                let cfg_p = init_cfg.clone();
                popover_handle.update(move |st, _| {
                    st.set_motion_config(cfg_p);
                    if !is_headless {
                        st.set_reduce_motion(init_rm);
                        st.set_reduce_transparency(init_rt);
                    }
                });
                spotlight_handle.update(move |st, _| {
                    st.set_motion_config(init_cfg);
                    st.set_reduce_motion(init_rm);
                    st.set_reduce_transparency(init_rt);
                });
                if let (Some(tb_handle), Some(tb_ctrl)) = (
                    toast_banner_handle_opt.as_ref(),
                    toast_banner_controller_opt.as_ref(),
                ) {
                    runtime.set_toast_banner_handle(Some(tb_handle.clone()));
                    let tb_callbacks = build_toast_banner_callbacks(
                        Arc::clone(&runtime),
                        Arc::clone(tb_ctrl),
                    );
                    if let Some(slot) = toast_banner_callbacks_slot_opt.as_ref()
                        && let Ok(mut guard) = slot.lock()
                    {
                        *guard = Some(tb_callbacks.clone());
                    }
                    let cfg_tb = runtime.current_motion_config();
                    let init_dark = runtime.effective_dark_theme();
                    tb_handle.update(move |st, _| {
                        st.callbacks = tb_callbacks;
                        st.set_locale(initial_locale);
                        st.set_dark(init_dark);
                        st.set_motion_config(cfg_tb);
                        st.set_reduce_motion(init_rm);
                        st.set_reduce_transparency(init_rt);
                    });
                }
            }
            if let Ok(mut comp) = dock_comp_for_factory.lock() {
                comp.bind_runtime(&runtime);
            }
            record_ui_heartbeat();
            {
                let mut tray_guard = runtime
                    .tray_entries
                    .write()
                    .unwrap_or_else(|e| e.into_inner());
                *tray_guard = seeded_tray;
            }
            {
                let dock_comp_sync_weak = Arc::downgrade(&dock_comp_for_factory);
                runtime.set_dock_autohide_sync(Arc::new(move |hidden| {
                    if let Some(comp_arc) = dock_comp_sync_weak.upgrade()
                        && let Ok(mut comp) = comp_arc.lock()
                    {
                        comp.set_auto_hidden(hidden);
                    }
                }));
                let dock_comp_reconf_weak = Arc::downgrade(&dock_comp_for_factory);
                let rt_reconf_weak = Arc::downgrade(&runtime);
                runtime.set_dock_layout_reconfigure(Arc::new(move |next_layout| {
                    if let Some(rt_live) = rt_reconf_weak.upgrade() {
                        let dc_opt = dock_comp_reconf_weak.upgrade();
                        enqueue_dock_reposition(
                            PendingDockReposition {
                                layout: next_layout,
                                preserve_zorder: false,
                                post_action: None,
                            },
                            dc_opt.as_ref(),
                            &rt_live,
                        );
                    }
                }));
                let dock_comp_weak = Arc::downgrade(&dock_comp_for_factory);
                runtime.set_dock_wake(Arc::new(move || {
                    if let Some(comp_arc) = dock_comp_weak.upgrade()
                        && let Ok(dc) = comp_arc.lock()
                    {
                        let _ = dc.post_state_updated();
                    }
                }));
                let menu_comp_weak = Arc::downgrade(&menu_comp_for_factory);
                let primary_mb_wake_handle = runtime.menubar_handle.clone();
                runtime.set_menubar_wake(Arc::new(move || {
                    if let Some(comp_arc) = menu_comp_weak.upgrade()
                        && let Ok(mc) = comp_arc.lock()
                    {
                        let _ = mc.post_state_updated();
                    }
                    primary_mb_wake_handle.wake();
                }));
            }

            let tray_hover_session: Arc<Mutex<TrayHoverSessionState>> =
                Arc::new(Mutex::new(TrayHoverSessionState::default()));

            // Wire live callbacks into all Rune window states once handles exist.
            {
                runtime.set_apps_launcher_handle(apps_launcher_handle.clone());
                let rt_apps_toggle = Arc::downgrade(&runtime);
                let apps_toggle_ctrl = Arc::clone(&apps_for_factory);
                let pop_apps_toggle = Arc::clone(&pop_for_factory);
                let sp_apps_toggle = Arc::clone(&sp_for_factory);
                runtime.set_apps_launcher_toggle(Arc::new(move |mon_opt| {
                    let Some(rt_live) = rt_apps_toggle.upgrade() else {
                        return;
                    };
                    let rt_ui = Arc::clone(&rt_live);
                    let apps_ui = Arc::clone(&apps_toggle_ctrl);
                    let pop_ui = Arc::clone(&pop_apps_toggle);
                    let sp_ui = Arc::clone(&sp_apps_toggle);
                    rt_live.menubar_handle.update(move |_, _| {
                        let spotlight_open = sp_ui.lock().is_ok_and(|sp| sp.is_open());
                        if spotlight_open {
                            SpotlightController::close_arc(&sp_ui, &rt_ui);
                        }
                        if let Ok(mut ctrl) = apps_ui.lock() {
                            ctrl.toggle(mon_opt, &rt_ui, &pop_ui);
                        }
                    });
                    rt_live.wake_menubar_surface();
                }));

                // 1. Popover callbacks (including Window Fan card selection)
                let pop_cbs = build_popover_callbacks(
                    Arc::clone(&runtime),
                    Arc::clone(&pop_for_factory),
                    Arc::clone(&sp_for_factory),
                );
                let rt_fan_sel = Arc::clone(&runtime);
                let pop_fan_sel = Arc::clone(&pop_for_factory);
                let on_window_fan_select = Arc::new(move |hwnd: isize, is_minimized: bool| {
                    if let Ok(mut ctrl) = pop_fan_sel.lock() {
                        ctrl.close(&rt_fan_sel);
                    }
                    handle_window_fan_select_action(hwnd, is_minimized, &rt_fan_sel);
                });
                let rt_sub = Arc::clone(&runtime);
                let pop_sub = Arc::clone(&pop_for_factory);
                let on_submenu_changed = Arc::new(move |open_idx: Option<usize>| {
                    if let Ok(mut ctrl) = pop_sub.lock() {
                        ctrl.sync_submenu_geometry(open_idx, &rt_sub);
                    }
                });
                popover_handle.update(move |state, _| {
                    state.callbacks = pop_cbs;
                    state.set_on_window_fan_select(Some(on_window_fan_select));
                    state.set_on_submenu_changed(Some(on_submenu_changed));
                });

                // 2. Spotlight callbacks
                let sp_cbs = build_spotlight_callbacks(
                    Arc::clone(&runtime),
                    Arc::clone(&pop_for_factory),
                    Arc::clone(&sp_for_factory),
                );
                spotlight_handle.update(move |state, _| {
                    state.callbacks = sp_cbs;
                });

                // 2b. Apps Launcher callbacks
                let apps_cbs = build_apps_launcher_callbacks(
                    Arc::clone(&runtime),
                    Arc::clone(&apps_for_factory),
                );
                apps_launcher_handle.update(move |state, _| {
                    state.callbacks = apps_cbs;
                });

                // 3. Dock callbacks (macOS Dock click FSM + modifier matrix + launch bounce + right-click)
                let rt_click = Arc::clone(&runtime);
                let pop_for_dock_click = Arc::clone(&pop_for_factory);
                let dock_comp_for_click = Arc::clone(&dock_comp_for_factory);
                let on_click_app = Arc::new(move |app_id: &str| {
                    execute_dock_app_click(
                        app_id,
                        None,
                        &rt_click,
                        &pop_for_dock_click,
                        &rt_click.dock_handle,
                        &|| {
                            if let Ok(dc) = dock_comp_for_click.lock() {
                                let _ = dc.post_state_updated();
                            }
                        },
                    );
                });

                let rt_mid = Arc::clone(&runtime);
                let pop_mid = Arc::clone(&pop_for_factory);
                let dock_comp_mid = Arc::clone(&dock_comp_for_factory);
                let on_middle_click_app = Arc::new(move |app_id: &str| {
                    execute_dock_app_middle_click(
                        app_id,
                        &rt_mid,
                        &pop_mid,
                        &rt_mid.dock_handle,
                        &|| {
                            if let Ok(dc) = dock_comp_mid.lock() {
                                let _ = dc.post_state_updated();
                            }
                        },
                    );
                });

                let rt_rclick = Arc::clone(&runtime);
                let pop_rclick = Arc::clone(&pop_for_factory);
                let on_secondary_click_app = Arc::new(move |app_id: &str, anchor_x_dip: f32| {
                    rt_rclick.clear_dock_press_snapshot();
                    open_dock_app_context_menu(app_id, anchor_x_dip, &rt_rclick, &pop_rclick);
                });

                let rt_trash_weak = Arc::downgrade(&runtime);
                let pop_trash_weak = Arc::downgrade(&pop_for_factory);
                runtime.set_recycle_bin_change(Arc::new(move || {
                    let (Some(rt_live), Some(pop_live)) =
                        (rt_trash_weak.upgrade(), pop_trash_weak.upgrade())
                    else {
                        return;
                    };
                    if !rt_live.dock_popover_open.load(Ordering::Acquire) {
                        return;
                    }
                    let rt_ui = Arc::clone(&rt_live);
                    rt_live.menubar_handle.update(move |_, _| {
                        if let Ok(mut ctrl) = pop_live.lock() {
                            ctrl.refresh_recycle_bin_if_open(&rt_ui, &pop_live);
                        }
                    });
                    rt_live.wake_menubar_surface();
                }));

                let rt_trash = Arc::clone(&runtime);
                let pop_trash = Arc::clone(&pop_for_factory);
                let on_recycle_bin_click =
                    Arc::new(move |is_right_click: bool, anchor_x_dip: f32| {
                        if is_right_click {
                            open_recycle_bin_context_menu(anchor_x_dip, &rt_trash, &pop_trash);
                        } else {
                            if rt_trash.take_dock_long_press_consumed()
                                || rt_trash.is_dock_drag_active()
                                || rt_trash.take_dock_drag_click_suppressed()
                            {
                                rt_trash.dock_handle.update(|state, _| {
                                    let _ = state.take_suppressed_click();
                                });
                                return;
                            }
                            if let Ok(mut ctrl) = pop_trash.lock() {
                                ctrl.close(&rt_trash);
                            }
                            thread::spawn(|| {
                                if let Err(err) = open_recycle_bin() {
                                    eprintln!("[shell-app] open_recycle_bin failed: {err}");
                                }
                            });
                        }
                    });

                let rt_reorder = Arc::clone(&runtime);
                let on_reorder_pin: DockPinReorderCallback =
                    Arc::new(move |from_idx: usize, to_idx: usize, app_id: &str| {
                        rt_reorder.reorder_pinned_dock_app(from_idx, to_idx, app_id);
                    });

                let rt_unpin = Arc::clone(&runtime);
                let on_unpin_drag_out: DockPinUnpinCallback = Arc::new(move |app_id: &str| {
                    rt_unpin.unpin_dock_app_from_drag(app_id);
                });

                let rt_pin_in = Arc::clone(&runtime);
                let on_pin_drag_in: DockPinDragInCallback =
                    Arc::new(move |app_id: &str, to_idx: usize| {
                        rt_pin_in.pin_dock_app_from_drag(app_id, to_idx);
                    });

                let rt_drag_cap = Arc::clone(&runtime);
                let pop_drag_cap = Arc::clone(&pop_for_factory);
                let on_drag_capture_changed: DockDragCaptureCallback =
                    Arc::new(move |active: bool| {
                        rt_drag_cap.set_dock_drag_active(active);
                        if active {
                            rt_drag_cap.dismiss_window_fan_visit();
                        }
                        if active
                            && rt_drag_cap.is_dock_popover_open()
                            && let Ok(mut ctrl) = pop_drag_cap.try_lock()
                        {
                            ctrl.close(&rt_drag_cap);
                        }
                        if let Some(handle) = rt_drag_cap.dock_drag_capture_handle() {
                            if active {
                                handle.cancel_long_press();
                                if let Err(err) = handle.set_pointer_drag_capture(true) {
                                    eprintln!(
                                        "[shell-app] Dock set_pointer_drag_capture(true) failed: {err}"
                                    );
                                    rt_drag_cap.set_dock_drag_active(false);
                                    rt_drag_cap.set_dock_drag_click_suppressed(false);
                                    rt_drag_cap.dock_handle.update(|state, _| {
                                        state.cancel_drag();
                                    });
                                    rt_drag_cap.wake_dock_surface();
                                }
                            } else {
                                let _ = handle.set_pointer_drag_capture(false);
                            }
                        }
                    });

                let rt_dl_click = Arc::clone(&runtime);
                let pop_dl_click = Arc::clone(&pop_for_factory);
                let on_downloads_stack_click: DownloadsStackClickCallback =
                    Arc::new(move |is_right_click: bool, anchor_x_dip: f32| {
                        if is_right_click {
                            open_downloads_stack_context_menu(
                                anchor_x_dip,
                                &rt_dl_click,
                                &pop_dl_click,
                            );
                        } else {
                            if rt_dl_click.take_dock_long_press_consumed()
                                || rt_dl_click.is_dock_drag_active()
                                || rt_dl_click.take_dock_drag_click_suppressed()
                            {
                                rt_dl_click.dock_handle.update(|state, _| {
                                    let _ = state.take_suppressed_click();
                                });
                                return;
                            }
                            open_downloads_stack_popover(
                                anchor_x_dip,
                                &rt_dl_click,
                                &pop_dl_click,
                            );
                        }
                    });

                let rt_blank_rclick = Arc::clone(&runtime);
                let pop_blank_rclick = Arc::clone(&pop_for_factory);
                *DOCK_BLANK_RCLICK_SLOT
                    .get_or_init(|| Mutex::new(None))
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) =
                    Some(Arc::new(move |anchor_x_dip: f32| {
                        open_dock_settings_menu(anchor_x_dip, &rt_blank_rclick, &pop_blank_rclick);
                    }));

                if !is_headless {
                    let rt_rec = Arc::clone(&runtime);
                    let pop_rec = Arc::clone(&pop_for_factory);
                    let sp_rec = Arc::clone(&sp_for_factory);
                    let hud_rec = Arc::clone(&volume_hud_controller);
                    let hover_rec = Arc::clone(&tray_hover_session);
                    let sec_rec = Arc::clone(&sec_for_factory);
                    let hi_rec = Arc::clone(&home_ind_for_factory);
                    *MULTI_MONITOR_RECONCILE_SLOT
                        .get_or_init(|| Mutex::new(None))
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(move || {
                        if rt_rec.take_due_multi_monitor_reconcile(monotonic_now_ms()) {
                            if let Ok(mut host) = sec_rec.lock() {
                                host.reconcile_on_ui_thread(
                                    &rt_rec,
                                    &pop_rec,
                                    &sp_rec,
                                    &hud_rec,
                                    &hover_rec,
                                );
                            }
                            if let Ok(mut host) = hi_rec.lock() {
                                host.reconcile_on_ui_thread(&rt_rec);
                            }
                        }
                    }));
                }

                let rt_init_snap = Arc::clone(&runtime);
                dock_handle.update(move |state, _| {
                    state.callbacks.on_click_app = Some(on_click_app);
                    state.callbacks.on_middle_click_app = Some(on_middle_click_app);
                    state.callbacks.on_secondary_click_app = Some(on_secondary_click_app);
                    state.callbacks.on_downloads_stack_click = Some(on_downloads_stack_click);
                    state.callbacks.on_recycle_bin_click = Some(on_recycle_bin_click);
                    state.callbacks.on_reorder_pin = Some(on_reorder_pin);
                    state.callbacks.on_unpin_drag_out = Some(on_unpin_drag_out);
                    state.callbacks.on_pin_drag_in = Some(on_pin_drag_in);
                    state.callbacks.on_drag_capture_changed = Some(on_drag_capture_changed);
                    rt_init_snap.sync_dock_live_hit_snapshot(state);
                });

                if !is_headless {
                    let icon_store_drain = Arc::clone(&icon_store);
                    *DOCK_ICON_DRAIN_SLOT
                        .get_or_init(|| Mutex::new(None))
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) =
                        Some(Arc::new(move || icon_store_drain.drain_async_dock_icons()));

                    let dock_handle_wake = dock_handle.clone();
                    let rt_icon_wake = Arc::downgrade(&runtime);
                    icon_store.set_async_loader_wake(Arc::new(move || {
                        dock_handle_wake.wake();
                        if let Some(rt) = rt_icon_wake.upgrade() {
                            rt.wake_dock_surface();
                        }
                    }));
                }

                // 4. Primary MenuBar callbacks (shared factory with independent secondary MenuBars)
                let mb_comp_ctx = Arc::clone(&menu_comp_for_factory);
                let rt_ctx = Arc::clone(&runtime);
                let primary_ctx_provider: Arc<dyn Fn() -> PopoverMonitorContext + Send + Sync> =
                    Arc::new(move || {
                        mb_comp_ctx
                            .lock()
                            .map(|c| c.current_monitor_context(&rt_ctx))
                            .unwrap_or_else(|_| PopoverMonitorContext::primary(&rt_ctx))
                    });
                let mb_comp_drag_cap = Arc::downgrade(&menu_comp_for_factory);
                let primary_drag_capture_cb: Arc<dyn Fn(bool) + Send + Sync> =
                    Arc::new(move |active| {
                        if let Some(c_arc) = mb_comp_drag_cap.upgrade()
                            && let Ok(c) = c_arc.lock()
                        {
                            if active {
                                c.begin_drag_capture();
                            } else {
                                c.end_drag_capture();
                            }
                        }
                    });
                let primary_mb_callbacks = build_live_menubar_callbacks(
                    true,
                    primary_ctx_provider,
                    primary_drag_capture_cb,
                    Arc::clone(&tray_hover_session),
                    Arc::clone(&runtime),
                    Arc::clone(&pop_for_factory),
                    Arc::clone(&sp_for_factory),
                    Arc::clone(&volume_hud_controller),
                );
                let init_tray_expanded = !is_headless && runtime.tray_is_expanded();
                let init_tray_explicit = !is_headless;
                menubar_handle.update(move |state, _| {
                    state.callbacks = primary_mb_callbacks;
                    if init_tray_explicit {
                        state.tray_zones_explicit = true;
                        state.tray_expanded = init_tray_expanded;
                    }
                });
            }

            // Start ALL live background Win32 services asynchronously strictly AFTER Dock Frame 0
            // finishes `surface.present()` + `ExplorerGuard::hide_taskbars_now()` so zero Win32 /
            // COM / UIA / AppBar / RecycleBin / Spotlight work ever delays Frame 0.
            if !is_headless {
                {
                    let mut svc = services_for_factory
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    svc.runtime = Some(Arc::clone(&runtime));
                }

                let gate_boot = Arc::clone(&frame0_gate_for_factory);
                let stop_boot = Arc::clone(&bootstrap_stop_for_factory);
                runtime.set_workarea_stop_flag(Arc::clone(&stop_boot));
                let services_weak = Arc::downgrade(&services_for_factory);
                let rt_boot = Arc::clone(&runtime);
                let menu_comp_boot = Arc::clone(&menu_comp_for_factory);
                let dock_comp_boot = Arc::clone(&dock_comp_for_factory);
                let pop_boot = Arc::clone(&pop_for_factory);
                let sp_boot = Arc::clone(&sp_for_factory);
                let apps_boot = Arc::clone(&apps_for_factory);
                let sec_boot = Arc::clone(&sec_for_factory);
                let home_ind_boot = Arc::clone(&home_ind_for_factory);
                let hud_boot = Arc::clone(&volume_hud_controller);
                let hud_vis_boot = Arc::clone(&volume_hud_visible);
                let toast_banner_boot = toast_banner_controller_opt.clone();

                let boot_handle = thread::Builder::new()
                    .name("shell-app-post-frame0-bootstrap".into())
                    .spawn(move || {
                        if !gate_boot.wait_ready_or_stop(&stop_boot) {
                            return;
                        }
                        let _com = ComGuard::init_mta();

                        let Some(services_arc) = services_weak.upgrade() else {
                            return;
                        };
                        let svc_stop_flag = {
                            let mut svc = services_arc
                                .lock()
                                .unwrap_or_else(|e| e.into_inner());
                            match ShellWatchdog::start() {
                                Ok(wd) => svc._watchdog = Some(wd),
                                Err(err) => {
                                    eprintln!("[shell-app] ShellWatchdog::start failed: {err}");
                                }
                            }
                            Arc::clone(&svc.stop_flag)
                        };

                        // 0. Clean replacement handoff listener (`Local\RuneMacShellReplaceEvent`)
                        if benchmark_startup_ms.is_none() && !stop_boot.load(Ordering::Acquire) {
                            let rt_replace = Arc::clone(&rt_boot);
                            match InstanceReplaceListener::start(move || {
                                log_info("received replace signal; exiting gracefully");
                                rt_replace.quit_shell();
                            }) {
                                Ok(listener) => {
                                    if !stop_boot.load(Ordering::Acquire)
                                        && let Ok(mut svc) = services_arc.lock()
                                    {
                                        svc._replace_listener = Some(listener);
                                    }
                                }
                                Err(err) => {
                                    eprintln!(
                                        "[shell-app] InstanceReplaceListener::start failed: {err}"
                                    );
                                }
                            }
                        }

                        // 1. Multi-Hotkey Listener: Ctrl+Alt+Shift+Q (Escape) + Alt+Space (Spotlight)
                        if !stop_boot.load(Ordering::Acquire) {
                            let rt_escape = Arc::clone(&rt_boot);
                            let rt_sp_hk = Arc::clone(&rt_boot);
                            let pop_sp_hk = Arc::clone(&pop_boot);
                            let sp_hk = Arc::clone(&sp_boot);
                            match GlobalHotkeyListener::start(
                                Some(spotlight_hotkey),
                                move || {
                                    rt_escape.quit_shell();
                                },
                                move || {
                                    let rt_ui = Arc::clone(&rt_sp_hk);
                                    let pop_ui = Arc::clone(&pop_sp_hk);
                                    let sp_ui = Arc::clone(&sp_hk);
                                    rt_sp_hk.spotlight_handle.update(move |state, _| {
                                        let _ = SpotlightController::trigger_with_state(
                                            &sp_ui,
                                            None,
                                            state,
                                            &rt_ui,
                                            &pop_ui,
                                        );
                                    });
                                },
                            ) {
                                Ok(listener) => {
                                    if !stop_boot.load(Ordering::Acquire)
                                        && let Ok(mut svc) = services_arc.lock()
                                    {
                                        svc._hotkey = Some(listener);
                                    }
                                }
                                Err(err) => {
                                    eprintln!(
                                        "[shell-app] GlobalHotkeyListener::start failed: {err}"
                                    );
                                }
                            }
                        }

                        // 1b. Same-app window cycling (`Alt + ~` / `Alt + Shift + ~`)
                        if !stop_boot.load(Ordering::Acquire) {
                            let cycle_specs = vec![
                                CompositorHotkeySpec::alt_tilde(WINDOW_CYCLE_HOTKEY_ID)
                                    .with_norepeat(true),
                                CompositorHotkeySpec::new(
                                    WINDOW_CYCLE_HOTKEY_ID + 1,
                                    HOTKEY_MOD_ALT | HOTKEY_MOD_SHIFT | HOTKEY_MOD_NOREPEAT,
                                    VK_OEM_3_U32,
                                    "Alt+Shift+~",
                                ),
                            ];
                            match GlobalHotkeyGuard::start(
                                cycle_specs,
                                Arc::new(move |id| {
                                    let reverse = id != WINDOW_CYCLE_HOTKEY_ID;
                                    thread::spawn(move || {
                                        if let Err(err) = cycle_foreground_app_windows(reverse) {
                                            eprintln!(
                                                "[shell-app] cycle_foreground_app_windows failed: {err}"
                                            );
                                        }
                                    });
                                }),
                            ) {
                                Ok(guard) => {
                                    if !stop_boot.load(Ordering::Acquire)
                                        && let Ok(mut svc) = services_arc.lock()
                                    {
                                        svc._window_cycle_hotkey = Some(guard);
                                    }
                                }
                                Err(err) => {
                                    eprintln!("[shell-app] GlobalHotkeyGuard(Alt+~) failed: {err}");
                                }
                            }
                        }

                        // 1b-2. Global `Win+X` Power User Menu takeover (`WinXHotkeyGuard`)
                        if !stop_boot.load(Ordering::Acquire) {
                            let rt_winx = Arc::clone(&rt_boot);
                            let pop_winx = Arc::clone(&pop_boot);
                            let sp_winx = Arc::clone(&sp_boot);
                            match WinXHotkeyGuard::start(Arc::new(move || {
                                let rt_ui = Arc::clone(&rt_winx);
                                let pop_ui = Arc::clone(&pop_winx);
                                let sp_ui = Arc::clone(&sp_winx);
                                rt_winx.menubar_handle.update(move |_, _| {
                                    toggle_apple_menu_from_hotkey(&rt_ui, &pop_ui, &sp_ui);
                                });
                                rt_winx.wake_menubar_surface();
                            })) {
                                Ok(guard) => {
                                    if !stop_boot.load(Ordering::Acquire)
                                        && let Ok(mut svc) = services_arc.lock()
                                    {
                                        svc._win_x_hotkey = Some(guard);
                                    }
                                }
                                Err(err) => {
                                    eprintln!("[shell-app] WinXHotkeyGuard(Win+X) failed: {err}");
                                }
                            }
                        }

                        // 1c. Low-priority asynchronous `SHQueryRecycleBinW` (updates Dock Trash silently)
                        if !stop_boot.load(Ordering::Acquire) {
                            let rt_rb = Arc::clone(&rt_boot);
                            query_recycle_bin_async(move |status| {
                                rt_rb.apply_recycle_bin_status(status);
                            });
                        }

                        // 1d. Strict one-shot per-topology WorkArea initialization
                        //     (`setup_monitor_workareas_once`) AFTER Dock Frame 0 + taskbar hide:
                        //     per-monitor `ABM_NEW` + `ABM_QUERYPOS` (forced `abd.rc = bar_rect`) +
                        //     `ABM_SETPOS` + `120 ms` one-shot `SPI_SETWORKAREA(flags = 0)` interior
                        //     seam fallback + one-shot pre-existing `IsZoomed` alignment.
                        rt_boot.mark_post_frame0_handoff_done();
                        if !stop_boot.load(Ordering::Acquire) && enforce_menubar_workarea {
                            for _ in 0..20 {
                                if rt_boot.complete_workarea_topology_snapshot().is_some()
                                    || !gate_boot.sleep_or_stop(&stop_boot, Duration::from_millis(10))
                                {
                                    break;
                                }
                            }
                            rt_boot.request_workarea_setup_for_topology_if_changed(Some(
                                Arc::clone(&stop_boot),
                            ));
                        }

                        // 1e. Background wallpaper luminance contrast sampling (off Frame-0 path)
                        if !stop_boot.load(Ordering::Acquire) {
                            let rt_wp_init = Arc::clone(&rt_boot);
                            crate::os_services::thread_pool::submit_mta(move || {
                                let _ = rt_wp_init.sample_wallpaper_dot_contrast();
                            });
                        }

                        // 2. Live SHELLHOOK + WinEvent window tracker -> updates Dock, MenuBar, & foreground target
                        if !stop_boot.load(Ordering::Acquire) {
                            let rt_tracker = Arc::clone(&rt_boot);
                            let rt_geo = Arc::clone(&rt_boot);
                            let rt_shell = Arc::clone(&rt_boot);
                            let rt_flash = Arc::clone(&rt_boot);
                            let dock_comp_for_tracker = Arc::clone(&dock_comp_boot);
                            let last_pre_captured_fg_hwnd =
                                std::sync::atomic::AtomicIsize::new(0);
                            let last_total_tracked_hwnds =
                                std::sync::atomic::AtomicUsize::new(0);
                            let last_tracked_hwnd_fingerprint =
                                std::sync::atomic::AtomicU64::new(0);
                            match WindowTracker::start_with_all_callbacks_and_flash(
                                move |snap: &DockSnapshot| {
                                    rt_tracker.mark_window_event_dirty();
                                    let _ = prune_dead_app_hidden_hwnds();
                                    let total_hwnds: usize =
                                        snap.apps.iter().map(|a| a.windows.len()).sum();
                                    let mut fp: u64 = 0xcbf2_9ce4_8422_2325;
                                    for app in &snap.apps {
                                        for w in &app.windows {
                                            fp ^= w.hwnd as u64;
                                            fp = fp.wrapping_mul(0x0100_0000_01b3);
                                        }
                                    }
                                    let prev_hwnds = last_total_tracked_hwnds
                                        .swap(total_hwnds, Ordering::AcqRel);
                                    let prev_fp = last_tracked_hwnd_fingerprint
                                        .swap(fp, Ordering::AcqRel);
                                    if total_hwnds != prev_hwnds || fp != prev_fp {
                                        rt_tracker.request_tray_refresh();
                                    }
                                    if (total_hwnds < prev_hwnds || fp != prev_fp)
                                        && let Some(client) = rt_tracker.genie_client()
                                    {
                                        client.prune_dead_windows();
                                    }
                                    rt_tracker.update_from_snapshot(snap);
                                    let stop_bounce_app_ids =
                                        rt_tracker.reconcile_dock_snapshot_app_ids(snap);
                                    let (mut annotated_apps, recent_ids) =
                                        rt_tracker.process_tracker_apps_with_recents(&snap.apps);
                                    rt_tracker.annotate_dock_unread_counts(
                                        &mut annotated_apps,
                                        snap.foreground.hwnd,
                                    );
                                    let active_app_id = annotated_apps
                                        .iter()
                                        .find(|a| a.is_active)
                                        .map(|a| a.app_id.clone());
                                    let next_app_count = annotated_apps.len();
                                    {
                                        let mut guard = rt_tracker
                                            .dock_entries
                                            .write()
                                            .unwrap_or_else(|e| e.into_inner());
                                        *guard = annotated_apps.clone();
                                    }

                                    let dock_cfg =
                                        rt_tracker.current_dock_layout_config(&annotated_apps);
                                    let cur_layout = rt_tracker.current_dock_layout();
                                    let active_hmon = rt_tracker.active_dock_monitor();
                                    let resized_layout = cur_layout
                                        .resize_dock_for_layout_if_needed(next_app_count, dock_cfg);
                                    if let Some(next_layout) = resized_layout {
                                        publish_live_dock_monitor_width_dip(
                                            next_layout.monitor_width_dip(),
                                        );
                                        rt_tracker
                                            .update_active_dock_layout(active_hmon, next_layout);
                                    } else {
                                        let next_metrics_layout = cur_layout
                                            .with_dock_scale_metrics_for_layout(
                                                next_app_count,
                                                dock_cfg,
                                            );
                                        if next_metrics_layout.dock_scale_metrics
                                            != cur_layout.dock_scale_metrics
                                            || next_metrics_layout.dock_layout_config
                                                != cur_layout.dock_layout_config
                                        {
                                            rt_tracker.update_active_dock_layout(
                                                active_hmon,
                                                next_metrics_layout,
                                            );
                                        }
                                    }
                                    let ui_items =
                                        rt_tracker.build_dock_items_for_entries(&annotated_apps);
                                    rt_tracker.store_pending_dock_items(
                                        resized_layout,
                                        ui_items,
                                        recent_ids,
                                    );
                                    if !stop_bounce_app_ids.is_empty()
                                        || active_app_id.is_some()
                                        || rt_tracker
                                            .dock_ui_pending
                                            .compare_exchange(
                                                false,
                                                true,
                                                Ordering::AcqRel,
                                                Ordering::Acquire,
                                            )
                                            .is_ok()
                                    {
                                        let rt_ui = Arc::clone(&rt_tracker);
                                        let dc_resize = Arc::clone(&dock_comp_for_tracker);
                                        rt_tracker.dock_handle.update(move |state, _| {
                                            let _tick_probe =
                                                startup_metrics::MainThreadTickProbe::enter();
                                            let _stage = enter_ui_stage(UiStage::DockSync);
                                            rt_ui.dock_ui_pending.store(false, Ordering::Release);
                                            if let Some((
                                                pending_layout,
                                                pending_items,
                                                pending_recent_ids,
                                            )) = rt_ui.take_pending_dock_items()
                                            {
                                                if let Some(next_layout) = pending_layout {
                                                    state.set_monitor_width_dip(
                                                        next_layout.monitor_width_dip(),
                                                    );
                                                    state.set_window_size(
                                                        next_layout.dock_size_dip.0,
                                                        next_layout.dock_size_dip.1,
                                                    );
                                                    enqueue_dock_reposition(
                                                        PendingDockReposition {
                                                            layout: next_layout,
                                                            preserve_zorder: false,
                                                            post_action: None,
                                                        },
                                                        Some(&dc_resize),
                                                        &rt_ui,
                                                    );
                                                }
                                                state.set_recent_app_ids(pending_recent_ids);
                                                state.set_items(pending_items);
                                                rt_ui.sync_dock_live_hit_snapshot(state);
                                            }
                                            for app_id in stop_bounce_app_ids {
                                                if let Some(live_idx) =
                                                    state.find_live_app_index(&app_id)
                                                {
                                                    state.stop_bounce(live_idx);
                                                }
                                            }
                                            if let Some(ref fg_id) = active_app_id {
                                                state.finish_bounce_after_current_hop_for_app(
                                                    fg_id,
                                                );
                                            }
                                        });
                                    }
                                    if let Ok(dc) = dock_comp_for_tracker.lock() {
                                        let _ = dc.post_state_updated();
                                    }

                                    let is_own_fg = rt_tracker.is_own_hwnd(snap.foreground.hwnd);
                                    let manageable_fg =
                                        rt_tracker.active_foreground_target_hwnd().is_some();
                                    if let Some((app_name, window_title)) =
                                        ShellRuntime::resolve_menubar_foreground_labels(
                                            &snap.foreground,
                                            is_own_fg,
                                            manageable_fg,
                                        )
                                    {
                                        if !app_name.is_empty()
                                            && snap.foreground.hwnd != 0
                                            && !rt_tracker.are_window_animations_disabled()
                                            && last_pre_captured_fg_hwnd
                                                .swap(snap.foreground.hwnd, Ordering::AcqRel)
                                                != snap.foreground.hwnd
                                            && let Some(client) = rt_tracker.genie_client()
                                        {
                                            client.pre_capture(snap.foreground.hwnd);
                                        }
                                        rt_tracker.broadcast_to_all_menubars_if(move |state| {
                                            if state.active_app_name == app_name
                                                && state.active_window_title == window_title
                                            {
                                                false
                                            } else {
                                                state.active_app_name = app_name.clone();
                                                state.active_window_title = window_title.clone();
                                                true
                                            }
                                        });
                                        rt_tracker.wake_all_menubar_surfaces();
                                    }
                                },
                                move || {
                                    rt_geo.mark_window_event_dirty();
                                    let moved_hwnd = take_pending_genie_recapture_hwnd();
                                    if moved_hwnd != 0
                                        && !rt_geo.are_window_animations_disabled()
                                        && let Some(fg) = rt_geo.active_foreground_target_hwnd()
                                        && moved_hwnd == fg
                                        && let Some(client) = rt_geo.genie_client()
                                    {
                                        client.pre_capture_moved(fg);
                                    }
                                },
                                move || {
                                    rt_shell.refresh_recycle_bin();
                                },
                                move |ev: &WindowFlashEvent| {
                                    let _ = rt_flash.handle_window_flash_event(ev);
                                },
                            ) {
                                Ok(tracker) => {
                                    let tracker_arc = Arc::new(tracker);
                                    let tracker_weak = Arc::downgrade(&tracker_arc);
                                    rt_boot.set_tracker_refresh(Arc::new(move |reload_pinned| {
                                        if let Some(trk) = tracker_weak.upgrade() {
                                            trk.refresh_now(reload_pinned);
                                        }
                                    }));
                                    if !stop_boot.load(Ordering::Acquire)
                                        && let Ok(mut svc) = services_arc.lock()
                                    {
                                        svc._window_tracker = Some(tracker_arc);
                                    }
                                }
                                Err(err) => {
                                    eprintln!("[shell-app] WindowTracker::start failed: {err}");
                                }
                            }
                        }

                        // 3. Live System Tray tracker (read-only `tray_tap.dll` bypass +
                        //    `Shell_TrayWnd` proxy + `NotifyIconSettings` + WIC PNG + `NIF_INFO`
                        //    balloon convergence into `ToastBannerController`).
                        if !stop_boot.load(Ordering::Acquire) {
                            let rt_tray_trk = Arc::clone(&rt_boot);
                            let tray_proxy_mode = rt_boot.tray_proxy_mode();
                            let balloon_cb: Option<shell_win32::TrayBalloonCallback> =
                                if tray_tap_enabled {
                                    let rt_balloon = Arc::clone(&rt_boot);
                                    let pop_balloon = Arc::clone(&pop_boot);
                                    let toast_balloon = toast_banner_boot.clone();
                                    Some(Arc::new(move |ev| {
                                        handle_incoming_tray_balloon(
                                            ev,
                                            &rt_balloon,
                                            &pop_balloon,
                                            toast_balloon.as_ref(),
                                        );
                                    }))
                                } else {
                                    None
                                };
                            match TrayTracker::start_with_options(
                                move |items| {
                                    let _ = rt_tray_trk.dispatch_live_tray_snapshot_with_hook(
                                        items,
                                        || {
                                            (
                                                startup_metrics::MainThreadTickProbe::enter(),
                                                enter_ui_stage(UiStage::TraySync),
                                            )
                                        },
                                    );
                                },
                                tray_proxy_mode,
                                tray_tap_enabled,
                                balloon_cb,
                            ) {
                                Ok(tracker) => {
                                    rt_boot
                                        .attach_tray_tracker_rects(tracker.screen_rects_handle());
                                    let tray_arc = Arc::new(tracker);
                                    let tray_weak = Arc::downgrade(&tray_arc);
                                    rt_boot.set_tray_refresh(Arc::new(move || {
                                        if let Some(trk) = tray_weak.upgrade() {
                                            trk.check_liveness_now();
                                        }
                                    }));
                                    let tray_weak_layout = Arc::downgrade(&tray_arc);
                                    rt_boot.set_tray_local_layout_sync(Arc::new(move |ordered| {
                                        if let Some(trk) = tray_weak_layout.upgrade() {
                                            trk.apply_local_layout_sync(ordered);
                                        }
                                    }));
                                    let tray_weak_click = Arc::downgrade(&tray_arc);
                                    rt_boot.set_tray_click_notify(Arc::new(
                                        move |runtime_id, tray_id| {
                                            if let Some(trk) = tray_weak_click.upgrade() {
                                                if runtime_id.0 != 0 {
                                                    trk.notify_slot_clicked(runtime_id);
                                                } else {
                                                    trk.clear_blinking_by_id(tray_id);
                                                }
                                            }
                                        },
                                    ));
                                    if !stop_boot.load(Ordering::Acquire)
                                        && let Ok(mut svc) = services_arc.lock()
                                    {
                                        svc._tray_tracker = Some(tray_arc);
                                    }
                                }
                                Err(err) => {
                                    eprintln!("[shell-app] TrayTracker::start failed: {err}");
                                }
                            }
                        }

                        // 4. Event-driven OsServicesHub (0 Hz idle polling for CoreAudio, Power,
                        //    Network, Bluetooth/Wi-Fi Radios, GSMTC Media, Personalize, UWP apps)
                        //    + lightweight local clock & on-demand Control Center telemetry ticker.
                        if !stop_boot.load(Ordering::Acquire) {
                            let hub = start_os_services_hub(
                                Arc::clone(&rt_boot),
                                Arc::clone(&hud_boot),
                                Arc::clone(&pop_boot),
                            );
                            if !stop_boot.load(Ordering::Acquire)
                                && let Ok(mut svc) = services_arc.lock()
                            {
                                svc._os_services_hub = Some(hub);
                            } else {
                                rt_boot.set_os_services_hub(None);
                                drop(hub);
                            }
                        }

                        // 4b. Event-driven WPN notification takeover (dedicated MTA DataSink +
                        //     WNF auto-reconnect + WAL silent-zombie watchdog) + one-shot startup
                        //     Dock badge seed (replaces legacy 3s `wpndatabase.db` polling).
                        if !stop_boot.load(Ordering::Acquire) {
                            if wpn_takeover_enabled {
                                let rt_wpn = Arc::clone(&rt_boot);
                                let pop_wpn = Arc::clone(&pop_boot);
                                let toast_wpn = toast_banner_boot.clone();
                                let wpn_cfg = WpnServiceConfig::default();
                                let removed_from_native = wpn_cfg.remove_native_after_read;
                                match WpnServiceHandle::start(wpn_cfg, move |ev| {
                                    handle_incoming_wpn_event(
                                        ev,
                                        &rt_wpn,
                                        &pop_wpn,
                                        toast_wpn.as_ref(),
                                        removed_from_native,
                                    );
                                }) {
                                    Ok(wpn_handle) => {
                                        let user_disabled = wpn_handle.user_originally_disabled();
                                        rt_boot.set_wpn_user_originally_disabled(user_disabled);
                                        log_info(format!(
                                            "wpn notification takeover active mode={:?} user_originally_disabled={}",
                                            wpn_handle.mode(),
                                            user_disabled
                                        ));
                                        if !stop_boot.load(Ordering::Acquire)
                                            && let Ok(mut svc) = services_arc.lock()
                                        {
                                            svc._wpn_service = Some(wpn_handle);
                                        } else {
                                            drop(wpn_handle);
                                        }
                                    }
                                    Err(err) => {
                                        log_warn(format!(
                                            "WpnServiceHandle::start failed (continuing without takeover): {err}"
                                        ));
                                    }
                                }
                            } else {
                                log_info("wpn notification takeover disabled via --no-wpn-takeover");
                            }
                            if !stop_boot.load(Ordering::Acquire) {
                                rt_boot.refresh_action_center_badges();
                            }
                        }

                        if !stop_boot.load(Ordering::Acquire) {
                            let handle = spawn_status_and_media_poller(
                                Arc::clone(&svc_stop_flag),
                                Arc::clone(&rt_boot),
                                Arc::clone(&pop_boot),
                            );
                            if !stop_boot.load(Ordering::Acquire)
                                && let Ok(mut svc) = services_arc.lock()
                            {
                                svc.status_thread = Some(handle);
                            } else {
                                svc_stop_flag.store(true, Ordering::Release);
                                rt_boot.notify_status_worker();
                                let _ = handle.join();
                            }
                        }

                        // 5. Fullscreen suspension + cross-monitor Dock migration + Smart Auto-Hide
                        if !stop_boot.load(Ordering::Acquire) {
                            let handle = spawn_autohide_and_fullscreen_poller(
                                Arc::clone(&svc_stop_flag),
                                Arc::clone(&rt_boot),
                                Arc::clone(&menu_comp_boot),
                                Arc::clone(&dock_comp_boot),
                                Arc::clone(&pop_boot),
                                Arc::clone(&sp_boot),
                                Arc::clone(&apps_boot),
                                Arc::clone(&sec_boot),
                                Arc::clone(&home_ind_boot),
                                Arc::clone(&hud_boot),
                                Arc::clone(&hud_vis_boot),
                            );
                            if !stop_boot.load(Ordering::Acquire)
                                && let Ok(mut svc) = services_arc.lock()
                            {
                                svc.autohide_thread = Some(handle);
                            } else {
                                svc_stop_flag.store(true, Ordering::Release);
                                let _ = handle.join();
                            }
                        }

                        // 6. GPU VSync Genie minimize/restore overlay & dual minimize detector
                        if benchmark_startup_ms.is_none()
                            && !stop_boot.load(Ordering::Acquire)
                            && rt_boot.genie_enabled()
                        {
                            let anim_disabled_flag = rt_boot.window_animations_disabled_flag();
                            match GenieActorGuard::start_with_animations_disabled(
                                Arc::clone(&anim_disabled_flag),
                            ) {
                                Ok((guard, client)) => {
                                    rt_boot.set_genie_client(Some(client.clone()));
                                    if !rt_boot.are_window_animations_disabled()
                                        && let Ok(entries) = rt_boot.dock_entries.read()
                                    {
                                        let mut pre_count = 0usize;
                                        for entry in entries.iter() {
                                            for win in &entry.windows {
                                                if !win.is_minimized && win.hwnd != 0 {
                                                    client.pre_capture(win.hwnd);
                                                    pre_count += 1;
                                                    if pre_count >= 12 {
                                                        break;
                                                    }
                                                }
                                            }
                                            if pre_count >= 12 {
                                                break;
                                            }
                                        }
                                    }
                                    if !stop_boot.load(Ordering::Acquire)
                                        && let Ok(mut svc) = services_arc.lock()
                                    {
                                        svc._genie_actor = Some(guard);
                                    }
                                    let rt_genie = Arc::clone(&rt_boot);
                                    match GenieMinimizeHook::start_with_disabled_flag(
                                        Arc::clone(&anim_disabled_flag),
                                        move |trigger| {
                                            if rt_genie.are_window_animations_disabled() {
                                                return;
                                            }
                                            // An explicit Dock / menu Genie session already owns this window.
                                            if shell_win32::global_genie_registry().is_active(trigger.hwnd) {
                                                return;
                                            }
                                            let icon_rect = rt_genie
                                                .dock_slot_screen_rect_px(None, trigger.hwnd);
                                            let dock_hwnd = rt_genie.dock_hwnd();
                                            let duration_ms = rt_genie
                                                .current_motion_config()
                                                .measured
                                                .minimize_genie_ms;
                                            client.minimize_from_hook(
                                                trigger.hwnd,
                                                trigger.snapshot,
                                                icon_rect,
                                                dock_hwnd,
                                                duration_ms,
                                                false,
                                            );
                                        },
                                    ) {
                                        Ok(hook) => {
                                            if !stop_boot.load(Ordering::Acquire)
                                                && let Ok(mut svc) = services_arc.lock()
                                            {
                                                svc._genie_hook = Some(hook);
                                            }
                                        }
                                        Err(err) => {
                                            eprintln!(
                                                "[shell-app] GenieMinimizeHook::start failed: {err}"
                                            );
                                        }
                                    }
                                }
                                Err(err) => {
                                    eprintln!("[shell-app] GenieActorGuard::start failed: {err}");
                                }
                            }
                        }

                        // 7. Trigger deferred Spotlight Start Menu scan strictly >= 350ms after
                        //    Dock Frame 0 so disk traversal never contends with cold start.
                        if !stop_boot.load(Ordering::Acquire)
                            && let Some(ref idx) = rt_boot.spotlight_indexer
                        {
                            idx.trigger_scan_after(Duration::from_millis(
                                DEFAULT_SPOTLIGHT_SCAN_DELAY_MS,
                            ));
                        }

                        // 8. Optional `--benchmark-startup[=MS]`: let background services settle,
                        //    emit final metrics including `max_frame_stall_ms`, and exit cleanly.
                        if let Some(settle_ms) = benchmark_startup_ms
                            && gate_boot
                                .sleep_or_stop(&stop_boot, Duration::from_millis(settle_ms))
                        {
                            let final_snap = startup_metrics::global().snapshot();
                            startup_metrics::emit_metrics_line(&final_snap);
                            rt_boot.quit_shell();
                        }
                    })
                    .ok();

                if let Ok(mut slot) = bootstrap_thread_for_factory.lock() {
                    *slot = boot_handle;
                }
            }

            // In single-window headless mode with explicit `--size`, let Rune's CLI `--size`
            // drive physical surface dimensions; in live and `--desktop` modes use exact `layout`.
            let use_layout_px = !is_headless || is_virtual_desktop || requested_size_dip.is_none();
            let popover_initially_visible = targeted_window.as_deref() == Some("popover");
            let spotlight_initially_visible = targeted_window.as_deref() == Some("spotlight");
            let apps_launcher_initially_visible =
                targeted_window.as_deref() == Some("apps_launcher");

            // Build Rune WindowSpecs with raw Win32 HWND compositor attachment.
            let menu_comp_created = Arc::clone(&menu_comp_for_factory);
            let dock_comp_for_dpi = Arc::clone(&dock_comp_for_factory);
            let pop_for_dpi = Arc::clone(&pop_for_factory);
            let sp_for_dpi = Arc::clone(&sp_for_factory);
            let apps_for_dpi = Arc::clone(&apps_for_factory);
            let rt_menu_created = Arc::clone(&runtime);
            let pop_for_mb = Arc::clone(&pop_for_factory);
            let sp_for_mb = Arc::clone(&sp_for_factory);
            let hud_for_mb = Arc::clone(&volume_hud_controller);
            let hover_for_mb = Arc::clone(&tray_hover_session);
            let menubar_window = WindowSpec::from_app("menubar", menubar_app)
                .configured_options(shell_overlay_window_options(
                    layout.menubar_pos_px,
                    use_layout_px.then_some(layout.menubar_size_px),
                    true,
                    true,
                ))
                .on_created(move |handle| {
                    if !is_headless
                        && let Some(hwnd) = extract_win32_hwnd(&handle)
                    {
                        rt_menu_created.set_menubar_hwnd(hwnd);
                        let topo = rt_menu_created
                            .refresh_monitor_topology(enumerate_all_monitor_metrics());
                        let primary_hmon = rt_menu_created.primary_monitor_id();
                        let _ = install_menubar_appbar_subclass(hwnd, primary_hmon);
                        let (app_count, cur_cfg) = {
                            let guard = rt_menu_created
                                .dock_entries
                                .read()
                                .unwrap_or_else(|e| e.into_inner());
                            (
                                guard.len(),
                                rt_menu_created.current_dock_layout_config(&guard),
                            )
                        };
                        let metrics = topo
                            .primary()
                            .map(|d| d.metrics)
                            .unwrap_or_else(|| query_monitor_metrics_for_hwnd(hwnd));
                        let live_layout = compute_shell_layout_from_metrics(metrics)
                            .with_dock_layout_config(app_count, cur_cfg);
                        publish_live_dock_monitor_width_dip(live_layout.monitor_width_dip());
                        rt_menu_created.update_layout(live_layout);
                        let is_active_dock = primary_hmon == 0
                            || rt_menu_created.active_dock_monitor() == primary_hmon;
                        if is_active_dock {
                            rt_menu_created.update_active_dock_layout(primary_hmon, live_layout);
                        }
                        let mw = live_layout.monitor_width_dip();
                        let (dw, dh) = live_layout.dock_size_dip;
                        let scale_f32 = live_layout.scale as f32;
                        let rt_dock_sync = Arc::clone(&rt_menu_created);
                        rt_menu_created.dock_handle.update(move |ds, _| {
                            if is_active_dock {
                                ds.set_pixel_scale(scale_f32);
                                ds.set_monitor_width_dip(mw);
                                ds.set_window_size(dw, dh);
                                rt_dock_sync.sync_dock_live_hit_snapshot(ds);
                            }
                        });
                        rt_menu_created.menubar_handle.update(move |mb, _| {
                            mb.monitor_id = primary_hmon;
                        });
                        if primary_hmon != 0 {
                            rt_menu_created.set_active_focus_monitor(primary_hmon);
                        }
                        // Note: `enforce_all_monitors_menubar_workarea` is intentionally deferred
                        // to the post-Dock-Frame-0 background bootstrapper so `menubar.on_created`
                        // never stalls Dock creation or fights a still-visible native taskbar.
                        rt_menu_created.schedule_multi_monitor_reconcile_immediate();
                        log_info(format!(
                            "menubar created hwnd=0x{hwnd:x} dpi={} scale={} monitor_phys={:?} bar_px={:?} dock_px={:?}",
                            metrics.dpi,
                            metrics.scale,
                            metrics.size_phys,
                            live_layout.menubar_size_px,
                            live_layout.dock_size_px
                        ));

                        let rt_disp = Arc::downgrade(&rt_menu_created);
                        let mc_disp = Arc::downgrade(&menu_comp_created);
                        let dc_disp = Arc::downgrade(&dock_comp_for_dpi);
                        let pop_disp = Arc::downgrade(&pop_for_dpi);
                        let sp_disp = Arc::downgrade(&sp_for_dpi);
                        let apps_disp = Arc::downgrade(&apps_for_dpi);
                        let on_display_change = Arc::new(move |kind: DisplayChangeKind| {
                            if kind == DisplayChangeKind::SettingChangeWorkArea {
                                return;
                            }
                            let (
                                Some(rt_ui),
                                Some(mc_ui),
                                Some(dc_ui),
                                Some(pop_ui),
                                Some(sp_ui),
                                Some(apps_ui),
                            ) = (
                                rt_disp.upgrade(),
                                mc_disp.upgrade(),
                                dc_disp.upgrade(),
                                pop_disp.upgrade(),
                                sp_disp.upgrade(),
                                apps_disp.upgrade(),
                            ) else {
                                return;
                            };
                            rt_ui.mark_display_dirty();
                            rt_ui.schedule_multi_monitor_reconcile();
                            let rt_bar = Arc::clone(&rt_ui);
                            let reason = format!("wm:{kind:?}");
                            rt_bar.menubar_handle.update(move |mb_state, _| {
                                let _stage = enter_ui_stage(UiStage::DisplayChange);
                                apply_live_display_layout(
                                    mb_state,
                                    hwnd,
                                    &rt_ui,
                                    &mc_ui,
                                    &dc_ui,
                                    &pop_ui,
                                    &sp_ui,
                                    &apps_ui,
                                    &reason,
                                );
                            });
                        });

                        // Apply styles & initial pixel positioning BEFORE acquiring `menu_comp_created`.
                        prepare_menubar_hwnd_unlocked(hwnd, live_layout);
                        if let Ok(mut comp) = menu_comp_created.lock() {
                            comp.attach_hwnd(
                                &handle,
                                hwnd,
                                primary_hmon,
                                live_layout,
                                rt_menu_created.menubar_handle.clone(),
                                on_display_change,
                                &hover_for_mb,
                                &rt_menu_created,
                                &pop_for_mb,
                                &sp_for_mb,
                                &hud_for_mb,
                            );
                        }
                    }
                })
                .boxed();

            let dock_comp_created = Arc::clone(&dock_comp_for_factory);
            let rt_dock_created = Arc::clone(&runtime);
            let pop_dock_created = Arc::clone(&pop_for_factory);
            let dock_window = WindowSpec::from_app("dock", dock_app)
                .configured_options(shell_overlay_window_options(
                    layout.dock_pos_px,
                    use_layout_px.then_some(layout.dock_size_px),
                    true,
                    true,
                ))
                .on_created(move |handle| {
                    if !is_headless
                        && let Some(hwnd) = extract_win32_hwnd(&handle)
                    {
                        rt_dock_created.set_dock_hwnd(hwnd);
                        let live_layout = rt_dock_created.current_dock_layout();
                        let mw = live_layout.monitor_width_dip();
                        let (dw, dh) = live_layout.dock_size_dip;
                        let scale_f32 = live_layout.scale as f32;
                        let rt_dock_sync = Arc::clone(&rt_dock_created);
                        rt_dock_created.dock_handle.update(move |ds, _| {
                            ds.set_pixel_scale(scale_f32);
                            ds.set_monitor_width_dip(mw);
                            ds.set_window_size(dw, dh);
                            rt_dock_sync.sync_dock_live_hit_snapshot(ds);
                        });
                        log_info(format!(
                            "dock created hwnd=0x{hwnd:x} pos={:?} size_px={:?}",
                            live_layout.dock_pos_px, live_layout.dock_size_px
                        ));
                        // Apply overlay styles & atomic initial bounds BEFORE acquiring `dock_comp_created`.
                        prepare_dock_hwnd_unlocked(hwnd, live_layout);
                        if let Ok(mut comp) = dock_comp_created.lock() {
                            comp.attach_hwnd(&handle, hwnd, live_layout, &pop_dock_created);
                        }
                        rt_dock_created.schedule_multi_monitor_reconcile_immediate();
                    }
                })
                .boxed();

            if !is_headless {
                let pop_created = Arc::clone(&pop_for_factory);
                let rt_pop_created = Arc::clone(&runtime);
                let pop_released = Arc::clone(&pop_for_factory);
                let rt_pop_released = Arc::clone(&runtime);
                popover_app = popover_app
                    .windowless()
                    .release_gpu_when_closed()
                    .on_window(move |handle| {
                        if let Some(hwnd) = extract_win32_hwnd(handle)
                            && let Ok(mut ctrl) = pop_created.lock()
                        {
                            ctrl.attach_hwnd(handle, hwnd, &rt_pop_created, &pop_created);
                        }
                    })
                    .on_window_released(move |_handle| {
                        if let Ok(mut ctrl) = pop_released.lock() {
                            ctrl.on_hwnd_released(&rt_pop_released);
                        }
                    });

                let sp_created = Arc::clone(&sp_for_factory);
                let rt_sp_created = Arc::clone(&runtime);
                let sp_released = Arc::clone(&sp_for_factory);
                let rt_sp_released = Arc::clone(&runtime);
                spotlight_app = spotlight_app
                    .windowless()
                    .release_gpu_when_closed()
                    .on_window(move |handle| {
                        if let Some(hwnd) = extract_win32_hwnd(handle) {
                            SpotlightController::attach_hwnd_arc(
                                &sp_created,
                                handle,
                                hwnd,
                                &rt_sp_created,
                            );
                        }
                    })
                    .on_window_released(move |_handle| {
                        if let Ok(mut ctrl) = sp_released.lock() {
                            ctrl.on_hwnd_released(&rt_sp_released);
                        }
                    });

                let apps_created = Arc::clone(&apps_for_factory);
                let rt_apps_created = Arc::clone(&runtime);
                let apps_released = Arc::clone(&apps_for_factory);
                let rt_apps_released = Arc::clone(&runtime);
                apps_launcher_app = apps_launcher_app
                    .windowless()
                    .release_gpu_when_closed()
                    .on_window(move |handle| {
                        if let Some(hwnd) = extract_win32_hwnd(handle)
                            && let Ok(mut ctrl) = apps_created.lock()
                        {
                            ctrl.attach_hwnd(handle, hwnd, &rt_apps_created, &apps_created);
                        }
                    })
                    .on_frame_drawn(|_| crate::apps_launcher::note_apps_launcher_frame_drawn())
                    .on_window_released(move |_handle| {
                        if let Ok(mut ctrl) = apps_released.lock() {
                            ctrl.on_hwnd_released(&rt_apps_released);
                        }
                    });

                let hud_created = Arc::clone(&volume_hud_controller);
                let rt_hud_created = Arc::clone(&runtime);
                let hud_released = Arc::clone(&volume_hud_controller);
                let rt_hud_released = Arc::clone(&runtime);
                volume_hud_app = volume_hud_app
                    .windowless()
                    .release_gpu_when_closed()
                    .on_window(move |handle| {
                        if let Some(hwnd) = extract_win32_hwnd(handle)
                            && let Ok(mut ctrl) = hud_created.lock()
                        {
                            ctrl.attach_hwnd(handle, hwnd, &rt_hud_created);
                        }
                    })
                    .on_window_released(move |_handle| {
                        if let Ok(mut ctrl) = hud_released.lock() {
                            ctrl.on_hwnd_released(&rt_hud_released);
                        }
                    });

                if let (Some(tb_app), Some(tb_ctrl)) = (
                    toast_banner_app_opt.take(),
                    toast_banner_controller_opt.as_ref(),
                ) {
                    let tb_created = Arc::clone(tb_ctrl);
                    let rt_tb_created = Arc::clone(&runtime);
                    let tb_drawn = Arc::clone(tb_ctrl);
                    let tb_released = Arc::clone(tb_ctrl);
                    let rt_tb_released = Arc::clone(&runtime);
                    toast_banner_app_opt = Some(
                        tb_app
                            .windowless()
                            .release_gpu_when_closed()
                            .on_window(move |handle| {
                                if let Some(hwnd) = extract_win32_hwnd(handle)
                                    && let Ok(mut ctrl) = tb_created.lock()
                                {
                                    ctrl.attach_hwnd(handle, hwnd, &rt_tb_created);
                                }
                            })
                            .on_frame_drawn(move |rt| {
                                let presented_rt = rt.state.reduce_transparency;
                                if let Ok(mut ctrl) = tb_drawn.lock() {
                                    ctrl.on_frame_drawn(presented_rt);
                                }
                            })
                            .on_window_released(move |_handle| {
                                if let Ok(mut ctrl) = tb_released.lock() {
                                    ctrl.on_hwnd_released(&rt_tb_released);
                                }
                            }),
                    );
                }
            }

            let popover_window = WindowSpec::from_app("popover", popover_app)
                .configured_options(shell_overlay_window_options(
                    layout.monitor_origin,
                    (is_headless && use_layout_px).then_some(layout.initial_popover_size_px()),
                    true, // WS_EX_NOACTIVATE: never steals focus from foreground apps
                    popover_initially_visible,
                ))
                .boxed();

            let spotlight_window = WindowSpec::from_app("spotlight", spotlight_app)
                .configured_options(shell_overlay_window_options(
                    layout.monitor_origin,
                    (is_headless && use_layout_px).then_some(layout.initial_spotlight_size_px()),
                    false, // Focusable: Spotlight accepts immediate keyboard input!
                    spotlight_initially_visible,
                ))
                .boxed();

            let apps_launcher_window = WindowSpec::from_app("apps_launcher", apps_launcher_app)
                .configured_options(shell_overlay_window_options(
                    layout.monitor_origin,
                    None,
                    false, // Focusable: Apps Launcher accepts search & arrow-key input
                    apps_launcher_initially_visible,
                ))
                .boxed();

            let volume_hud_window = WindowSpec::from_app("volume_hud", volume_hud_app)
                .configured_options(shell_overlay_window_options(
                    layout.monitor_origin,
                    None,
                    true, // WS_EX_NOACTIVATE: Tahoe Volume HUD never steals keyboard focus
                    false,
                ))
                .boxed();

            let mut windows = vec![
                menubar_window,
                dock_window,
                popover_window,
                spotlight_window,
                apps_launcher_window,
                volume_hud_window,
            ];
            if let Some(toast_banner_app) = toast_banner_app_opt {
                let toast_banner_window = WindowSpec::from_app("toast_banner", toast_banner_app)
                    .configured_options(shell_overlay_window_options(
                        layout.monitor_origin,
                        None,
                        true, // WS_EX_NOACTIVATE: desktop toast banners never steal keyboard focus
                        false,
                    ))
                    .boxed();
                windows.push(toast_banner_window);
            }
            if is_headless {
                let hi_size_dip = if !is_virtual_desktop {
                    requested_size_dip.unwrap_or((
                        shell_ui::HOME_INDICATOR_WINDOW_WIDTH_DIP,
                        shell_ui::HOME_INDICATOR_WINDOW_HEIGHT_DIP,
                    ))
                } else {
                    (
                        shell_ui::HOME_INDICATOR_WINDOW_WIDTH_DIP,
                        shell_ui::HOME_INDICATOR_WINDOW_HEIGHT_DIP,
                    )
                };
                let init_rt = runtime.effective_reduce_transparency();
                let init_rm = runtime.effective_reduce_motion();
                let hi_spec = AppSpec {
                    scenes: &[
                        ("white-bg", home_indicator_scene_white_bg),
                        ("dark-bg", home_indicator_scene_dark_bg),
                        ("white-idle", home_indicator_scene_white_idle),
                        ("white-rt", home_indicator_scene_white_rt),
                        ("dark-fs-idle", home_indicator_scene_dark_fs_idle),
                    ],
                    poll: Some(shell_ui::home_indicator_poll),
                    ..AppSpec::new(
                        "Rune Home Indicator",
                        hi_size_dip,
                        shell_ui::HomeIndicatorState::default,
                        shell_ui::home_indicator_view,
                    )
                };
                let home_indicator_app = App::new(hi_spec)
                    .compositor(macos_optical::OpticalCompositor::new())
                    .frame_latency(1)
                    .init(move || {
                        let mut st = shell_ui::HomeIndicatorState::new(hi_size_dip);
                        let _ = st.sync_flags(true, false, init_rt, init_rm);
                        st.snap_active();
                        st
                    })
                    .on_window_geometry(|state, geom, _| {
                        let scale = if geom.scale_factor.is_finite() && geom.scale_factor > 0.0 {
                            geom.scale_factor as f32
                        } else {
                            1.0
                        };
                        let prev_size = state.window_size;
                        let w_dip = (geom.physical_size.0 as f32) / scale;
                        let h_dip = (geom.physical_size.1 as f32) / scale;
                        state.set_window_size((w_dip, h_dip));
                        (prev_size.0 - w_dip).abs() > 0.25 || (prev_size.1 - h_dip).abs() > 0.25
                    });
                let home_indicator_window = WindowSpec::from_app("home_indicator", home_indicator_app)
                    .configured_options(shell_overlay_window_options(
                        layout.monitor_origin,
                        None,
                        true,
                        true,
                    ))
                    .boxed();
                windows.push(home_indicator_window);
            }
            windows
        },
    );

    // Stop and join the post-Frame-0 bootstrapper BEFORE tearing down LiveServices & ExplorerGuard.
    bootstrap_stop.store(true, Ordering::Release);
    frame0_gate.notify_ready();
    if let Ok(mut slot) = bootstrap_thread.lock()
        && let Some(handle) = slot.take()
    {
        let _ = handle.join();
    }

    // Tear down live threads, hooks, and Win32 compositor bindings BEFORE releasing ExplorerGuard & AppBar.
    set_tray_hover_winevent_watch(0, 0, None);
    if let Some(slot) = MENUBAR_COMPOSITOR_SLOT.get() {
        *slot.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
    *DOCK_COMPOSITOR_SLOT
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;
    *PENDING_DOCK_REPOSITION
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;
    *PENDING_DOCK_DPI_SYNC
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;
    *DOCK_BLANK_RCLICK_SLOT
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;
    *MULTI_MONITOR_RECONCILE_SLOT
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;
    *DOCK_ICON_DRAIN_SLOT
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;
    let teardown_rt = live_services
        .lock()
        .ok()
        .and_then(|svc| svc.runtime.clone());
    if let Some(ref rt) = teardown_rt {
        rt.stop_and_join_workarea_setup();
        if let Ok(mut host) = secondary_menubar_host.lock() {
            host.detach_all(rt);
        }
        if let Ok(mut host) = home_indicator_host.lock() {
            host.detach_all(rt);
        }
    }
    drop(teardown_rt);
    drop(live_services);
    drop(secondary_menubar_host);
    drop(home_indicator_host);
    drop(apps_launcher_controller);
    drop(popover_controller);
    drop(spotlight_controller);
    drop(dock_compositor);
    drop(menubar_compositor);
    drop(_explorer_guard);

    // Unconditionally sweep the emergency restore registry on live exit so taskbar, desktop icons,
    // AppBar, and original primary monitor `SPI_GETWORKAREA` are ALWAYS restored.
    if !is_headless {
        emergency_restore_all();
    }

    if let Err(err) = run_result {
        eprintln!("[shell-app] runtime exited with error: {err}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod allocator_tests {
    use std::alloc::{GlobalAlloc, Layout};

    #[test]
    fn mimalloc_global_allocator_handles_aligned_and_cross_thread_allocations() {
        let small: Vec<u8> = (0..1024).map(|i| (i & 0xFF) as u8).collect();
        assert_eq!(small.len(), 1024);

        let large = vec![0xA5u8; 2 * 1024 * 1024];
        assert_eq!(large[0], 0xA5);
        assert_eq!(large[large.len() - 1], 0xA5);

        // Exercise cross-thread free path (mimalloc deferred thread-local free list).
        let handle = std::thread::spawn(move || {
            assert_eq!(small[1023], 0xFF);
            drop(small);
            drop(large);
            vec![42u64; 4096]
        });
        let returned = handle.join().expect("allocator worker thread");
        assert_eq!(returned.len(), 4096);
        assert_eq!(returned[0], 42);

        // Exercise high-alignment allocation directly on GLOBAL.
        let layout = Layout::from_size_align(4096, 256).expect("valid layout");
        // SAFETY: `layout` has non-zero size and power-of-two alignment; matching `dealloc` follows.
        unsafe {
            let ptr = super::GLOBAL.alloc_zeroed(layout);
            assert!(!ptr.is_null());
            assert_eq!((ptr as usize) % 256, 0);
            assert_eq!(*ptr, 0);
            super::GLOBAL.dealloc(ptr, layout);
        }
    }
}

#[cfg(test)]
mod three_monitor_core_tests {
    use std::collections::HashSet;

    use shell_ui::{DockBoundsDip, DockLayoutConfig};
    use shell_win32::{
        ExternalTrayPopupDetector, HoverGeoContext, MonitorMetrics, ScreenRectPx, TrayStableKey,
    };

    use crate::app::dock_compositor::{
        atomic_set_window_rect_px_unlocked, dock_backdrop_region,
    };
    use crate::app::tray_hover::is_cursor_inside_tray_popup_below_menubar;
    use crate::layout::validate_surface_size_px;
    use crate::multi_monitor::compute_monitor_shell_layout;

    use super::*;

    #[test]
    fn dock_backdrop_region_clips_strictly_at_canvas_bottom_during_retraction() {
        let canvas_h = 156.0_f32;
        let resting = DockBoundsDip {
            x: 100.0,
            y: 86.0,
            width: 640.0,
            height: 64.0,
            radius: 18.0,
        };
        let visible_reg = dock_backdrop_region(resting, canvas_h, 1.5).expect("visible backdrop");
        assert!(visible_reg.y + visible_reg.height <= canvas_h + 1e-3);

        // Mid-retraction (translate_y pushes pill partially past canvas bottom): backdrop must
        // clip strictly to canvas_h (0 px bleed into bottom secondary monitor).
        let mid_retract = DockBoundsDip {
            y: 120.0,
            ..resting
        };
        let clipped_reg =
            dock_backdrop_region(mid_retract, canvas_h, 1.5).expect("clipped backdrop");
        assert!(
            clipped_reg.y + clipped_reg.height <= canvas_h + 1e-3,
            "mid-retract backdrop bottom {} exceeded canvas_h {}",
            clipped_reg.y + clipped_reg.height,
            canvas_h
        );

        // Fully retracted below canvas_h: returns None so HostBackdrop is hidden completely.
        let hidden = DockBoundsDip {
            y: canvas_h + 20.0,
            ..resting
        };
        assert!(dock_backdrop_region(hidden, canvas_h, 1.5).is_none());
    }

    #[test]
    fn dock_compositor_metadata_update_handles_mixed_dpi_and_negative_x_without_locking_swp() {
        let mut comp = DockCompositorState::new();
        let left_metrics = MonitorMetrics::from_raw(-1920, 0, 0, 1080, 96);
        let left_layout = compute_monitor_shell_layout(left_metrics, 9, DockLayoutConfig::default());
        let (x, y, w, h) = left_layout
            .dock_hwnd_target_rect_px()
            .expect("valid left target rect");
        assert!(x >= -1920 && x + w <= 0);
        assert_eq!(y + h, 1080);

        comp.apply_layout_metadata_only(left_layout, (x, y), (w, h), 1.0);
        assert_eq!(comp.window_pos_px, (x, y));
        assert_eq!(comp.window_size_px, (w, h));
        assert!((comp.dpi_scale - 1.0).abs() < 1e-4);

        // Invalid zero/oversized dimensions must be rejected cleanly before SetWindowPos.
        assert!(!validate_surface_size_px(0, 100));
        assert!(!validate_surface_size_px(100, 0));
        assert!(!validate_surface_size_px(16_385, 100));
        assert!(validate_surface_size_px(w as u32, h as u32));
        assert!(!atomic_set_window_rect_px_unlocked(0, x, y, w, h, true));
    }

    #[test]
    fn tray_menubar_bottom_6dip_horizontal_glide_does_not_false_match_inside_popup() {
        let mut detector = ExternalTrayPopupDetector::new();
        let key = TrayStableKey::normalize_raw(r"c:\program files\argus\argusmonitor.exe#1");
        let mut tree = HashSet::new();
        tree.insert(4100);
        detector.begin_hover(key, 4100, 0x4100, tree, &[]);

        // MenuBar is `[0, 0, 1920, 28]` at 1.0x DPI, and custom flyout is flush against its
        // bottom edge (`top == 28`).
        let menubar_1x = ScreenRectPx::new(0, 0, 1920, 28);
        let icon_rect_1x = ScreenRectPx::new(1720, 0, 1744, 28);
        let flush_popup = shell_win32::TopLevelWindowInfo {
            hwnd: 0x9901,
            pid: 4100,
            owner_hwnd: 0x4100,
            rect: ScreenRectPx::new(1580, 28, 1880, 260),
            style: shell_win32::TRAY_POPUP_WS_POPUP,
            ex_style: shell_win32::TRAY_POPUP_WS_EX_TOOLWINDOW,
            is_visible: true,
            cloaked: 0,
            is_menu_class: false,
        };
        let geo = HoverGeoContext {
            icon_rect_px: icon_rect_1x,
            cursor_px: (1732, 14),
            menubar_rect_px: menubar_1x,
            dpi_scale: 1.0,
        };
        assert!(detector.evaluate(&[flush_popup], geo).is_some());

        let margin_px = 6;
        // Horizontal glide along the bottom 6 DIP of the MenuBar (`y = 24..27`): raw margin expands
        // upward into `[22, 28)`, so the helper MUST return `false` to prevent suppressing
        // `NIN_POPUPCLOSE` while moving horizontally toward adjacent icons / Control Center / Clock.
        assert!(detector.is_cursor_inside_active_popup_with_margin((1760, 24), margin_px));
        assert!(!is_cursor_inside_tray_popup_below_menubar(
            &detector,
            (1760, 24),
            menubar_1x,
            margin_px
        ));
        assert!(!is_cursor_inside_tray_popup_below_menubar(
            &detector,
            (1820, 27),
            menubar_1x,
            margin_px
        ));

        // Crossing downward past `menubar.bottom` (`y >= 28`) across a small seam or inside the
        // flyout MUST return `true` so `NIN_POPUPCLOSE` stays protected.
        assert!(is_cursor_inside_tray_popup_below_menubar(
            &detector,
            (1732, 28),
            menubar_1x,
            margin_px
        ));
        assert!(is_cursor_inside_tray_popup_below_menubar(
            &detector,
            (1732, 120),
            menubar_1x,
            margin_px
        ));

        // Moving outside both MenuBar and flyout returns `false`.
        assert!(!is_cursor_inside_tray_popup_below_menubar(
            &detector,
            (1100, 600),
            menubar_1x,
            margin_px
        ));
    }
}

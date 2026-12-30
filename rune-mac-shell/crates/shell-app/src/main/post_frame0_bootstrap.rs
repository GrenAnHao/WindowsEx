//! Post-Dock-Frame-0 asynchronous bootstrapper for OS trackers, hotkeys, WPN, pollers, and Genie.

use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::{Duration, Instant};

use shell_compositor::{
    CompositorHotkeySpec, GlobalHotkeyGuard, HOTKEY_MOD_ALT, HOTKEY_MOD_NOREPEAT,
    HOTKEY_MOD_SHIFT, VK_OEM_3_U32, WINDOW_CYCLE_HOTKEY_ID, WinXHotkeyGuard,
    is_left_mouse_button_down,
};
use shell_win32::{
    ComGuard, DEFAULT_SPOTLIGHT_SCAN_DELAY_MS, DockSnapshot, GenieMinimizeHook,
    GlobalHotkeyListener, HotkeySpec, TrayTracker, WindowFlashEvent,
    WindowLifecycleEvent, WindowTracker, cycle_foreground_app_windows, is_effective_drag_active,
    log_info, log_warn, prune_dead_app_hidden_hwnds, query_recycle_bin_async,
    take_pending_geometry_requires_full_scan, take_pending_moved_with_size_flag,
};

use crate::app::dock_compositor::{
    DockCompositorState, PendingDockReposition, enqueue_dock_reposition,
    publish_live_dock_monitor_width_dip,
};
use crate::app::event_loop::{
    spawn_autohide_and_fullscreen_poller, spawn_status_and_media_poller, start_os_services_hub,
};
use crate::app::home_indicator_host::HomeIndicatorHost;
use crate::app::menubar_compositor::{MenuBarCompositorState, SecondaryMenuBarHost};
use crate::app::safety::{LiveServices, PostFrame0Gate};
use crate::apps_launcher::AppsLauncherController;
use crate::genie_actor::GenieActorGuard;
use crate::os_services::wpn::{WpnServiceConfig, WpnServiceHandle};
use crate::popovers::{
    PopoverController, ToastBannerController, VolumeHudController, handle_incoming_tray_balloon,
    handle_incoming_wpn_event, toggle_apple_menu_from_hotkey,
};
use crate::spotlight::SpotlightController;
use crate::startup_metrics;
use crate::state::ShellRuntime;
use crate::watchdog::{UiStage, enter_ui_stage};

use super::host_bundle::ShellHostBundle;
use super::startup::StartupLaunchConfig;
use super::surface_apps::ShellSurfaceApps;

struct BootstrapContext {
    gate_boot: Arc<PostFrame0Gate>,
    stop_boot: Arc<AtomicBool>,
    services_weak: Weak<Mutex<LiveServices>>,
    rt_boot: Arc<ShellRuntime>,
    menu_comp_boot: Arc<Mutex<MenuBarCompositorState>>,
    dock_comp_boot: Arc<Mutex<DockCompositorState>>,
    pop_boot: Arc<Mutex<PopoverController>>,
    sp_boot: Arc<Mutex<SpotlightController>>,
    apps_boot: Arc<Mutex<AppsLauncherController>>,
    sec_boot: Arc<Mutex<SecondaryMenuBarHost>>,
    home_ind_boot: Arc<Mutex<HomeIndicatorHost>>,
    hud_boot: Arc<Mutex<VolumeHudController>>,
    hud_vis_boot: Arc<AtomicBool>,
    toast_banner_boot: Option<Arc<Mutex<ToastBannerController>>>,
    widgets_boot: Arc<Mutex<crate::widgets::DesktopWidgetsController>>,
    spotlight_hotkey: HotkeySpec,
    benchmark_startup_ms: Option<u64>,
    enforce_menubar_workarea: bool,
    tray_tap_enabled: bool,
    wpn_takeover_enabled: bool,
}

/// Starts ALL live background Win32 services asynchronously strictly AFTER Dock Frame 0
/// finishes `surface.present()` + `ExplorerGuard::hide_taskbars_now()` so zero Win32 /
/// COM / UIA / AppBar / RecycleBin / Spotlight work ever delays Frame 0.
pub(super) fn spawn_post_frame0_bootstrap(
    launch_cfg: &StartupLaunchConfig,
    surface: &ShellSurfaceApps,
    hosts: &ShellHostBundle,
) {
    {
        let mut svc = hosts
            .live_services
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        svc.runtime = Some(Arc::clone(&surface.runtime));
    }

    let stop_boot = Arc::clone(&hosts.bootstrap_stop);
    surface
        .runtime
        .set_workarea_stop_flag(Arc::clone(&stop_boot));

    let ctx = BootstrapContext {
        gate_boot: Arc::clone(&hosts.frame0_gate),
        stop_boot,
        services_weak: Arc::downgrade(&hosts.live_services),
        rt_boot: Arc::clone(&surface.runtime),
        menu_comp_boot: Arc::clone(&hosts.menubar_compositor),
        dock_comp_boot: Arc::clone(&hosts.dock_compositor),
        pop_boot: Arc::clone(&hosts.popover_controller),
        sp_boot: Arc::clone(&hosts.spotlight_controller),
        apps_boot: Arc::clone(&hosts.apps_launcher_controller),
        sec_boot: Arc::clone(&hosts.secondary_menubar_host),
        home_ind_boot: Arc::clone(&hosts.home_indicator_host),
        hud_boot: Arc::clone(&surface.volume_hud_controller),
        hud_vis_boot: Arc::clone(&surface.volume_hud_visible),
        toast_banner_boot: surface.toast_banner_controller.clone(),
        widgets_boot: Arc::clone(&surface.desktop_widgets_controller),
        spotlight_hotkey: launch_cfg.spotlight_hotkey.clone(),
        benchmark_startup_ms: launch_cfg.benchmark_startup_ms,
        enforce_menubar_workarea: launch_cfg.enforce_menubar_workarea,
        tray_tap_enabled: launch_cfg.tray_tap_enabled,
        wpn_takeover_enabled: launch_cfg.wpn_takeover_enabled,
    };

    let boot_handle = thread::Builder::new()
        .name("shell-app-post-frame0-bootstrap".into())
        .spawn(move || run_post_frame0_bootstrap(ctx))
        .ok();

    if let Ok(mut slot) = hosts.bootstrap_thread.lock() {
        *slot = boot_handle;
    }
}

fn run_post_frame0_bootstrap(ctx: BootstrapContext) {
    if !ctx.gate_boot.wait_ready_or_stop(&ctx.stop_boot) {
        return;
    }
    let _com = ComGuard::init_mta();

    let Some(services_arc) = ctx.services_weak.upgrade() else {
        return;
    };
    let svc_stop_flag = {
        let mut svc = services_arc.lock().unwrap_or_else(|e| e.into_inner());
        match crate::watchdog::ShellWatchdog::start() {
            Ok(wd) => svc._watchdog = Some(wd),
            Err(err) => {
                eprintln!("[shell-app] ShellWatchdog::start failed: {err}");
            }
        }
        Arc::clone(&svc.stop_flag)
    };

    start_replace_and_primary_hotkeys(&ctx, &services_arc);
    start_cycle_and_winx_hotkeys(&ctx, &services_arc);
    start_recycle_workarea_and_wallpaper(&ctx);
    start_window_tracker(&ctx, &services_arc);
    start_tray_tracker(&ctx, &services_arc);
    start_os_services_and_wpn(&ctx, &services_arc);
    start_background_pollers(&ctx, &services_arc, &svc_stop_flag);
    start_genie_services(&ctx, &services_arc);
    start_desktop_widgets_service(&ctx, &services_arc);
    finish_deferred_spotlight_and_benchmark(&ctx);
}

fn start_desktop_widgets_service(
    ctx: &BootstrapContext,
    services_arc: &Arc<Mutex<LiveServices>>,
) {
    if ctx.stop_boot.load(Ordering::Acquire) {
        return;
    }
    if let Ok(mut ctrl) = ctx.widgets_boot.lock() {
        ctrl.start_worker(Arc::clone(&ctx.rt_boot), Arc::clone(&ctx.widgets_boot));
    }
    if let Some(guard) =
        crate::widgets::start_widget_dev_hotkey(Arc::clone(&ctx.rt_boot), Arc::clone(&ctx.widgets_boot))
        && let Ok(mut svc) = services_arc.lock()
    {
        svc._widget_dev_hotkey = Some(guard);
    }
}

fn start_replace_and_primary_hotkeys(ctx: &BootstrapContext, services_arc: &Arc<Mutex<LiveServices>>) {
    // 1. Multi-Hotkey Listener: Ctrl+Alt+Shift+Q (Escape) + Alt+Space (Spotlight)
    if !ctx.stop_boot.load(Ordering::Acquire) {
        let rt_escape = Arc::clone(&ctx.rt_boot);
        let rt_sp_hk = Arc::clone(&ctx.rt_boot);
        let pop_sp_hk = Arc::clone(&ctx.pop_boot);
        let sp_hk = Arc::clone(&ctx.sp_boot);
        match GlobalHotkeyListener::start(
            Some(ctx.spotlight_hotkey.clone()),
            move || {
                rt_escape.quit_shell();
            },
            move || {
                let rt_ui = Arc::clone(&rt_sp_hk);
                let pop_ui = Arc::clone(&pop_sp_hk);
                let sp_ui = Arc::clone(&sp_hk);
                rt_sp_hk.spotlight_handle.update(move |state, _| {
                    let _ = SpotlightController::trigger_with_state(
                        &sp_ui, None, state, &rt_ui, &pop_ui,
                    );
                });
            },
        ) {
            Ok(listener) => {
                if !ctx.stop_boot.load(Ordering::Acquire)
                    && let Ok(mut svc) = services_arc.lock()
                {
                    svc._hotkey = Some(listener);
                }
            }
            Err(err) => {
                eprintln!("[shell-app] GlobalHotkeyListener::start failed: {err}");
            }
        }
    }
}

fn start_cycle_and_winx_hotkeys(ctx: &BootstrapContext, services_arc: &Arc<Mutex<LiveServices>>) {
    // 1b. Same-app window cycling (`Alt + ~` / `Alt + Shift + ~`)
    if !ctx.stop_boot.load(Ordering::Acquire) {
        let cycle_specs = vec![
            CompositorHotkeySpec::alt_tilde(WINDOW_CYCLE_HOTKEY_ID).with_norepeat(true),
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
                        eprintln!("[shell-app] cycle_foreground_app_windows failed: {err}");
                    }
                });
            }),
        ) {
            Ok(guard) => {
                if !ctx.stop_boot.load(Ordering::Acquire)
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
    if !ctx.stop_boot.load(Ordering::Acquire) {
        let rt_winx = Arc::clone(&ctx.rt_boot);
        let pop_winx = Arc::clone(&ctx.pop_boot);
        let sp_winx = Arc::clone(&ctx.sp_boot);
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
                if !ctx.stop_boot.load(Ordering::Acquire)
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

    super::stage_bootstrap::start_stage_manager_and_hotkey(
        &ctx.stop_boot,
        &ctx.rt_boot,
        &ctx.pop_boot,
        services_arc,
    );
}

fn start_recycle_workarea_and_wallpaper(ctx: &BootstrapContext) {
    // 1c. Low-priority asynchronous `SHQueryRecycleBinW` (updates Dock Trash silently)
    if !ctx.stop_boot.load(Ordering::Acquire) {
        let rt_rb = Arc::clone(&ctx.rt_boot);
        query_recycle_bin_async(move |status| {
            rt_rb.apply_recycle_bin_status(status);
        });
    }

    // 1d. Strict one-shot per-topology WorkArea initialization
    //     (`setup_monitor_workareas_once`) AFTER Dock Frame 0 + taskbar hide:
    //     per-monitor `ABM_NEW` + `ABM_QUERYPOS` (forced `abd.rc = bar_rect`) +
    //     `ABM_SETPOS` + `120 ms` one-shot `SPI_SETWORKAREA(flags = 0)` interior
    //     seam fallback + one-shot pre-existing `IsZoomed` alignment.
    ctx.rt_boot.mark_post_frame0_handoff_done();
    if !ctx.stop_boot.load(Ordering::Acquire) && ctx.enforce_menubar_workarea {
        for _ in 0..20 {
            if ctx.rt_boot.complete_workarea_topology_snapshot().is_some()
                || !ctx
                    .gate_boot
                    .sleep_or_stop(&ctx.stop_boot, Duration::from_millis(10))
            {
                break;
            }
        }
        ctx.rt_boot
            .request_workarea_setup_for_topology_if_changed(Some(Arc::clone(&ctx.stop_boot)));
    }

    // 1e. Background wallpaper luminance contrast sampling (off Frame-0 path)
    if !ctx.stop_boot.load(Ordering::Acquire) {
        let rt_wp_init = Arc::clone(&ctx.rt_boot);
        crate::os_services::thread_pool::submit_mta(move || {
            let _ = rt_wp_init.sample_wallpaper_dot_contrast();
        });
    }
}

/// Minimum focus dwell duration before triggering low-priority background Genie pre-capture,
/// ensuring transient focus hops during window destruction never stall `WindowTracker`.
const FOREGROUND_PRE_CAPTURE_DEBOUNCE: Duration = Duration::from_millis(150);

/// Single-flight debounced dispatcher moving Genie foreground `pre_capture` strictly off the
/// synchronous `WindowTracker` callback path onto the Windows MTA thread pool (`0 Hz` when idle).
struct DebouncedForegroundPreCapturer {
    pending: Mutex<Option<(isize, Instant)>>,
    worker_running: AtomicBool,
}

impl DebouncedForegroundPreCapturer {
    fn new() -> Self {
        Self {
            pending: Mutex::new(None),
            worker_running: AtomicBool::new(false),
        }
    }

    fn schedule(
        self: &Arc<Self>,
        hwnd: isize,
        rt: Arc<ShellRuntime>,
        stop: Arc<AtomicBool>,
    ) {
        if hwnd == 0 || stop.load(Ordering::Acquire) {
            return;
        }
        {
            let mut slot = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            *slot = Some((hwnd, Instant::now() + FOREGROUND_PRE_CAPTURE_DEBOUNCE));
        }
        if self
            .worker_running
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let debouncer = Arc::clone(self);
        crate::os_services::thread_pool::submit_mta(move || {
            loop {
                if stop.load(Ordering::Acquire) {
                    *debouncer.pending.lock().unwrap_or_else(|e| e.into_inner()) = None;
                    debouncer.worker_running.store(false, Ordering::Release);
                    return;
                }
                let next_entry = *debouncer.pending.lock().unwrap_or_else(|e| e.into_inner());
                let Some((target_hwnd, deadline)) = next_entry else {
                    debouncer.worker_running.store(false, Ordering::Release);
                    let recheck = debouncer
                        .pending
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .is_some();
                    if recheck
                        && debouncer
                            .worker_running
                            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                            .is_ok()
                    {
                        continue;
                    }
                    return;
                };
                let now = Instant::now();
                if now < deadline {
                    thread::sleep(
                        deadline
                            .saturating_duration_since(now)
                            .min(Duration::from_millis(40)),
                    );
                    continue;
                }
                // Consume only if still targeting the same (or older) deadline.
                let ready_hwnd = {
                    let mut slot = debouncer.pending.lock().unwrap_or_else(|e| e.into_inner());
                    match *slot {
                        Some((h, d)) if h == target_hwnd && Instant::now() >= d => {
                            *slot = None;
                            Some(h)
                        }
                        _ => None,
                    }
                };
                if let Some(h) = ready_hwnd
                    && !stop.load(Ordering::Acquire)
                    && !is_effective_drag_active()
                    && !is_left_mouse_button_down()
                    && rt.active_foreground_target_hwnd() == Some(h)
                {
                    rt.schedule_window_fan_preview_capture(h);
                    if !rt.are_window_animations_disabled()
                        && let Some(client) = rt.genie_client()
                    {
                        client.pre_capture(h);
                    }
                }
            }
        });
    }
}

fn start_window_tracker(ctx: &BootstrapContext, services_arc: &Arc<Mutex<LiveServices>>) {
    // 2. Live SHELLHOOK + WinEvent window tracker -> updates Dock, MenuBar, & foreground target
    if ctx.stop_boot.load(Ordering::Acquire) {
        return;
    }
    let rt_tracker = Arc::clone(&ctx.rt_boot);
    let rt_geo = Arc::clone(&ctx.rt_boot);
    let rt_shell = Arc::clone(&ctx.rt_boot);
    let rt_flash = Arc::clone(&ctx.rt_boot);
    let rt_lifecycle = Arc::clone(&ctx.rt_boot);
    let stop_precap = Arc::clone(&ctx.stop_boot);
    let dock_comp_for_tracker = Arc::clone(&ctx.dock_comp_boot);
    let last_pre_captured_fg_hwnd = AtomicIsize::new(0);
    let precap_debouncer = Arc::new(DebouncedForegroundPreCapturer::new());
    let last_total_tracked_hwnds = AtomicUsize::new(0);
    let last_tracked_hwnd_fingerprint = AtomicU64::new(0);
    match WindowTracker::start_with_lifecycle_callbacks(
        move |snap: &DockSnapshot| {
            handle_window_tracker_snapshot(
                snap, &rt_tracker, &dock_comp_for_tracker, &last_pre_captured_fg_hwnd,
                &precap_debouncer, &stop_precap, &last_total_tracked_hwnds,
                &last_tracked_hwnd_fingerprint,
            );
        },
        move || {
            if take_pending_geometry_requires_full_scan() {
                rt_geo.mark_window_event_dirty();
            } else {
                rt_geo.notify_autohide_poller();
            }
            let Some((moved_hwnd, size_changed)) = take_pending_moved_with_size_flag() else {
                return;
            };
            if let Some(client) = rt_geo.genie_client() {
                let rt_fan = Arc::clone(&rt_geo);
                client.handle_window_moved_with_size_flag(moved_hwnd, size_changed, move |h| {
                    rt_fan.schedule_window_fan_preview_capture(h);
                    !rt_fan.are_window_animations_disabled()
                        && rt_fan.active_foreground_target_hwnd() == Some(h)
                });
            } else if size_changed {
                rt_geo.schedule_window_fan_preview_capture(moved_hwnd);
            }
        },
        move || rt_shell.refresh_recycle_bin(),
        move |ev: &WindowFlashEvent| { let _ = rt_flash.handle_window_flash_event(ev); },
        move |ev: &WindowLifecycleEvent| rt_lifecycle.handle_window_lifecycle_event(ev),
    ) {
        Ok(tracker) => {
            let tracker_arc = Arc::new(tracker);
            let tracker_weak = Arc::downgrade(&tracker_arc);
            ctx.rt_boot.set_tracker_refresh(Arc::new(move |reload_pinned| {
                if let Some(trk) = tracker_weak.upgrade() {
                    trk.refresh_now(reload_pinned);
                }
            }));
            if !ctx.stop_boot.load(Ordering::Acquire)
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

#[allow(clippy::too_many_arguments)]
fn handle_window_tracker_snapshot(
    snap: &DockSnapshot,
    rt_tracker: &Arc<ShellRuntime>,
    dock_comp_for_tracker: &Arc<Mutex<DockCompositorState>>,
    last_pre_captured_fg_hwnd: &AtomicIsize,
    precap_debouncer: &Arc<DebouncedForegroundPreCapturer>,
    stop_precap: &Arc<AtomicBool>,
    last_total_tracked_hwnds: &AtomicUsize,
    last_tracked_hwnd_fingerprint: &AtomicU64,
) {
    rt_tracker.mark_window_event_dirty();
    let _ = prune_dead_app_hidden_hwnds();
    let total_hwnds: usize = snap.apps.iter().map(|a| a.windows.len()).sum();
    let mut fp: u64 = 0xcbf2_9ce4_8422_2325;
    for app in &snap.apps {
        for w in &app.windows {
            fp ^= w.hwnd as u64;
            fp = fp.wrapping_mul(0x0100_0000_01b3);
        }
    }
    let prev_hwnds = last_total_tracked_hwnds.swap(total_hwnds, Ordering::AcqRel);
    let prev_fp = last_tracked_hwnd_fingerprint.swap(fp, Ordering::AcqRel);
    rt_tracker.warm_visible_window_fan_previews_once(&snap.apps);
    if total_hwnds < prev_hwnds || fp != prev_fp {
        rt_tracker.prune_dead_window_fan_previews();
        if let Some(client) = rt_tracker.genie_client() {
            client.prune_dead_windows();
        }
    }
    rt_tracker.update_from_snapshot(snap);
    sync_dock_snapshot_layout_and_ui(snap, rt_tracker, dock_comp_for_tracker);
    sync_menubar_foreground_from_snapshot(
        snap,
        rt_tracker,
        last_pre_captured_fg_hwnd,
        precap_debouncer,
        stop_precap,
    );
}

fn sync_dock_snapshot_layout_and_ui(
    snap: &DockSnapshot,
    rt_tracker: &Arc<ShellRuntime>,
    dock_comp_for_tracker: &Arc<Mutex<DockCompositorState>>,
) {
    let stop_bounce_app_ids = rt_tracker.reconcile_dock_snapshot_app_ids(snap);
    let (mut annotated_apps, recent_ids) = rt_tracker.process_tracker_apps_with_recents(&snap.apps);
    rt_tracker.annotate_dock_unread_counts(&mut annotated_apps, snap.foreground.hwnd);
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

    let dock_cfg = rt_tracker.current_dock_layout_config(&annotated_apps);
    let cur_layout = rt_tracker.current_dock_layout();
    let active_hmon = rt_tracker.active_dock_monitor();
    let resized_layout = cur_layout.resize_dock_for_layout_if_needed(next_app_count, dock_cfg);
    if let Some(next_layout) = resized_layout {
        publish_live_dock_monitor_width_dip(next_layout.monitor_width_dip());
        rt_tracker.update_active_dock_layout(active_hmon, next_layout);
    } else {
        let next_metrics_layout =
            cur_layout.with_dock_scale_metrics_for_layout(next_app_count, dock_cfg);
        if next_metrics_layout.dock_scale_metrics != cur_layout.dock_scale_metrics
            || next_metrics_layout.dock_layout_config != cur_layout.dock_layout_config
        {
            rt_tracker.update_active_dock_layout(active_hmon, next_metrics_layout);
        }
    }
    let ui_items = rt_tracker.build_dock_items_for_entries(&annotated_apps);
    rt_tracker.store_pending_dock_items(
        resized_layout,
        ui_items,
        recent_ids,
        stop_bounce_app_ids,
        active_app_id,
    );
    if rt_tracker
        .dock_ui_pending
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        let rt_ui = Arc::clone(rt_tracker);
        let dc_resize = Arc::clone(dock_comp_for_tracker);
        rt_tracker.dock_handle.update(move |state, _| {
            let _tick_probe = startup_metrics::MainThreadTickProbe::enter();
            let _stage = enter_ui_stage(UiStage::DockSync);
            rt_ui.dock_ui_pending.store(false, Ordering::Release);
            if let Some((
                pending_layout,
                pending_items,
                pending_recent_ids,
                pending_stops,
                pending_active_id,
            )) = rt_ui.take_pending_dock_items()
            {
                if let Some(next_layout) = pending_layout {
                    state.set_monitor_width_dip(next_layout.monitor_width_dip());
                    state.set_window_size(next_layout.dock_size_dip.0, next_layout.dock_size_dip.1);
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
                for app_id in pending_stops {
                    if let Some(live_idx) = state.find_live_app_index(&app_id) {
                        state.stop_bounce(live_idx);
                    }
                }
                if let Some(ref fg_id) = pending_active_id {
                    state.finish_bounce_after_current_hop_for_app(fg_id);
                }
            }
        });
    }
    if let Ok(dc) = dock_comp_for_tracker.lock() {
        let _ = dc.post_state_updated();
    }
}

fn sync_menubar_foreground_from_snapshot(
    snap: &DockSnapshot,
    rt_tracker: &Arc<ShellRuntime>,
    last_pre_captured_fg_hwnd: &AtomicIsize,
    precap_debouncer: &Arc<DebouncedForegroundPreCapturer>,
    stop_precap: &Arc<AtomicBool>,
) {
    let is_own_fg = rt_tracker.is_own_hwnd(snap.foreground.hwnd);
    let manageable_fg = rt_tracker.active_foreground_target_hwnd().is_some();
    if let Some((app_name, window_title)) = ShellRuntime::resolve_menubar_foreground_labels(
        &snap.foreground,
        is_own_fg,
        manageable_fg,
    ) {
        if !app_name.is_empty() && snap.foreground.hwnd != 0 {
            let prev_fg = last_pre_captured_fg_hwnd.swap(snap.foreground.hwnd, Ordering::AcqRel);
            if prev_fg != snap.foreground.hwnd {
                if prev_fg != 0 {
                    rt_tracker.schedule_window_fan_preview_capture(prev_fg);
                }
                precap_debouncer.schedule(
                    snap.foreground.hwnd,
                    Arc::clone(rt_tracker),
                    Arc::clone(stop_precap),
                );
            }
        }
        rt_tracker.broadcast_to_all_menubars_if(move |state| {
            if state.active_app_name == app_name && state.active_window_title == window_title {
                false
            } else {
                state.active_app_name = app_name.clone();
                state.active_window_title = window_title.clone();
                true
            }
        });
        rt_tracker.wake_all_menubar_surfaces();
    }
}

fn start_tray_tracker(ctx: &BootstrapContext, services_arc: &Arc<Mutex<LiveServices>>) {
    // 3. Live System Tray tracker (read-only `tray_tap.dll` bypass +
    //    `Shell_TrayWnd` proxy + `NotifyIconSettings` + WIC PNG + `NIF_INFO`
    //    balloon convergence into `ToastBannerController`).
    if ctx.stop_boot.load(Ordering::Acquire) {
        return;
    }
    let rt_tray_trk = Arc::clone(&ctx.rt_boot);
    let tray_proxy_mode = ctx.rt_boot.tray_proxy_mode();
    let balloon_cb: Option<shell_win32::TrayBalloonCallback> = if ctx.tray_tap_enabled {
        crate::embedded_tray_tap::register_embedded_tray_tap_dll();
        let rt_balloon = Arc::clone(&ctx.rt_boot);
        let pop_balloon = Arc::clone(&ctx.pop_boot);
        let toast_balloon = ctx.toast_banner_boot.clone();
        Some(Arc::new(move |ev| {
            handle_incoming_tray_balloon(ev, &rt_balloon, &pop_balloon, toast_balloon.as_ref());
        }))
    } else {
        None
    };
    match TrayTracker::start_with_options(
        move |items| {
            let _ = rt_tray_trk.dispatch_live_tray_snapshot_with_hook(items, || {
                (
                    startup_metrics::MainThreadTickProbe::enter(),
                    enter_ui_stage(UiStage::TraySync),
                )
            });
        },
        tray_proxy_mode,
        ctx.tray_tap_enabled,
        balloon_cb,
    ) {
        Ok(tracker) => {
            ctx.rt_boot
                .attach_tray_tracker_rects(tracker.screen_rects_handle());
            let tray_arc = Arc::new(tracker);
            let tray_weak = Arc::downgrade(&tray_arc);
            ctx.rt_boot.set_tray_refresh(Arc::new(move || {
                if let Some(trk) = tray_weak.upgrade() {
                    trk.check_liveness_now();
                }
            }));
            let tray_weak_layout = Arc::downgrade(&tray_arc);
            ctx.rt_boot.set_tray_local_layout_sync(Arc::new(move |ordered| {
                if let Some(trk) = tray_weak_layout.upgrade() {
                    trk.apply_local_layout_sync(ordered);
                }
            }));
            let tray_weak_click = Arc::downgrade(&tray_arc);
            ctx.rt_boot
                .set_tray_click_notify(Arc::new(move |runtime_id, tray_id| {
                    if let Some(trk) = tray_weak_click.upgrade() {
                        if runtime_id.0 != 0 {
                            trk.notify_slot_clicked(runtime_id);
                        } else {
                            trk.clear_blinking_by_id(tray_id);
                        }
                    }
                }));
            if !ctx.stop_boot.load(Ordering::Acquire)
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

fn start_os_services_and_wpn(ctx: &BootstrapContext, services_arc: &Arc<Mutex<LiveServices>>) {
    // 4. Event-driven OsServicesHub (0 Hz idle polling for CoreAudio, Power,
    //    Network, Bluetooth/Wi-Fi Radios, GSMTC Media, Personalize, UWP apps)
    //    + lightweight local clock & on-demand Control Center telemetry ticker.
    if !ctx.stop_boot.load(Ordering::Acquire) {
        let hub = start_os_services_hub(
            Arc::clone(&ctx.rt_boot),
            Arc::clone(&ctx.hud_boot),
            Arc::clone(&ctx.pop_boot),
        );
        if !ctx.stop_boot.load(Ordering::Acquire)
            && let Ok(mut svc) = services_arc.lock()
        {
            svc._os_services_hub = Some(hub);
        } else {
            ctx.rt_boot.set_os_services_hub(None);
            drop(hub);
        }
    }

    // 4b. Event-driven WPN notification takeover (dedicated MTA DataSink +
    //     WNF auto-reconnect + WAL silent-zombie watchdog) + one-shot startup
    //     Dock badge seed (replaces legacy 3s `wpndatabase.db` polling).
    if !ctx.stop_boot.load(Ordering::Acquire) {
        if ctx.wpn_takeover_enabled {
            let rt_wpn = Arc::clone(&ctx.rt_boot);
            let pop_wpn = Arc::clone(&ctx.pop_boot);
            let toast_wpn = ctx.toast_banner_boot.clone();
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
                    ctx.rt_boot.set_wpn_user_originally_disabled(user_disabled);
                    log_info(format!(
                        "wpn notification takeover active mode={:?} user_originally_disabled={}",
                        wpn_handle.mode(),
                        user_disabled
                    ));
                    if !ctx.stop_boot.load(Ordering::Acquire)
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
        if !ctx.stop_boot.load(Ordering::Acquire) {
            ctx.rt_boot.refresh_action_center_badges();
        }
    }
}

fn start_background_pollers(
    ctx: &BootstrapContext,
    services_arc: &Arc<Mutex<LiveServices>>,
    svc_stop_flag: &Arc<AtomicBool>,
) {
    if !ctx.stop_boot.load(Ordering::Acquire) {
        match spawn_status_and_media_poller(
            Arc::clone(svc_stop_flag),
            Arc::clone(&ctx.rt_boot),
            Arc::clone(&ctx.pop_boot),
        ) {
            Ok(handle) => {
                if !ctx.stop_boot.load(Ordering::Acquire)
                    && let Ok(mut svc) = services_arc.lock()
                {
                    svc.status_thread = Some(handle);
                } else {
                    svc_stop_flag.store(true, Ordering::Release);
                    ctx.rt_boot.notify_status_worker();
                    let _ = handle.join();
                }
            }
            Err(err) => {
                log_warn(format!("spawn shell-app-status-ticker failed: {err}"));
            }
        }
    }

    // 5. Fullscreen suspension + cross-monitor Dock migration + Smart Auto-Hide
    if !ctx.stop_boot.load(Ordering::Acquire) {
        match spawn_autohide_and_fullscreen_poller(
            Arc::clone(svc_stop_flag),
            Arc::clone(&ctx.rt_boot),
            Arc::clone(&ctx.menu_comp_boot),
            Arc::clone(&ctx.dock_comp_boot),
            Arc::clone(&ctx.pop_boot),
            Arc::clone(&ctx.sp_boot),
            Arc::clone(&ctx.apps_boot),
            Arc::clone(&ctx.sec_boot),
            Arc::clone(&ctx.home_ind_boot),
            Arc::clone(&ctx.hud_boot),
            Arc::clone(&ctx.hud_vis_boot),
        ) {
            Ok(handle) => {
                if !ctx.stop_boot.load(Ordering::Acquire)
                    && let Ok(mut svc) = services_arc.lock()
                {
                    svc.autohide_thread = Some(handle);
                } else {
                    svc_stop_flag.store(true, Ordering::Release);
                    let _ = handle.join();
                }
            }
            Err(err) => {
                log_warn(format!("spawn shell-app-fullscreen-autohide failed: {err}"));
            }
        }
    }
}

fn start_genie_services(ctx: &BootstrapContext, services_arc: &Arc<Mutex<LiveServices>>) {
    // 6. GPU VSync Genie minimize/restore overlay & dual minimize detector
    if ctx.benchmark_startup_ms.is_some() || ctx.stop_boot.load(Ordering::Acquire) {
        return;
    }
    let anim_disabled_flag = ctx.rt_boot.window_animations_disabled_flag();
    match GenieActorGuard::start_with_animations_disabled(Arc::clone(&anim_disabled_flag)) {
        Ok((guard, client)) => {
            ctx.rt_boot.set_genie_client(Some(client.clone()));
            if !ctx.rt_boot.are_window_animations_disabled()
                && let Ok(entries) = ctx.rt_boot.dock_entries.read()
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
            if ctx.stop_boot.load(Ordering::Acquire) {
                ctx.rt_boot.set_genie_client(None);
                return;
            }
            if let Ok(mut svc) = services_arc.lock() {
                svc._genie_actor = Some(guard);
            } else {
                ctx.rt_boot.set_genie_client(None);
                return;
            }
            let rt_genie = Arc::clone(&ctx.rt_boot);
            match GenieMinimizeHook::start_without_mouse_ll(
                Arc::clone(&anim_disabled_flag),
                move |trigger| {
                    if shell_win32::is_temporary_peek_wake_or_reminimizing(trigger.hwnd) {
                        return;
                    }
                    if let Some(ref snap) = trigger.snapshot {
                        rt_genie.store_window_fan_preview_from_bgra(trigger.hwnd, snap);
                    }
                    if rt_genie.are_window_animations_disabled() {
                        return;
                    }
                    if rt_genie
                        .stage_manager_handle()
                        .is_some_and(|sm| sm.is_enabled_and_manages(trigger.hwnd))
                    {
                        return;
                    }
                    // An explicit Dock / menu Genie session already owns this window.
                    if shell_win32::global_genie_registry().is_active(trigger.hwnd) {
                        return;
                    }
                    let icon_rect = rt_genie.dock_slot_screen_rect_px(None, trigger.hwnd);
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
                Ok((hook, feed)) => {
                    let sub = shell_compositor::subscribe_raw_mouse_buttons(Arc::new(
                        move |btn_flags, pt| {
                            if (btn_flags & shell_compositor::RI_MOUSE_LEFT_BUTTON_DOWN_FLAG) != 0 {
                                feed.notify_left_button(true, pt.0, pt.1);
                            } else if (btn_flags & shell_compositor::RI_MOUSE_LEFT_BUTTON_UP_FLAG)
                                != 0
                            {
                                feed.notify_left_button(false, pt.0, pt.1);
                            }
                        },
                    ));
                    if !ctx.stop_boot.load(Ordering::Acquire)
                        && let Ok(mut svc) = services_arc.lock()
                    {
                        svc._genie_hook = Some(hook);
                        svc._genie_raw_mouse_sub = Some(sub);
                    }
                }
                Err(err) => {
                    eprintln!("[shell-app] GenieMinimizeHook::start_without_mouse_ll failed: {err}");
                }
            }
        }
        Err(err) => {
            eprintln!("[shell-app] GenieActorGuard::start failed: {err}");
        }
    }
}

fn finish_deferred_spotlight_and_benchmark(ctx: &BootstrapContext) {
    // 7. Trigger deferred Spotlight Start Menu scan (>= 350ms post Frame 0) + launcher icon prewarm.
    if !ctx.stop_boot.load(Ordering::Acquire)
        && let Some(ref idx) = ctx.rt_boot.spotlight_indexer
    {
        idx.trigger_scan_after(Duration::from_millis(DEFAULT_SPOTLIGHT_SCAN_DELAY_MS));
        if ctx.benchmark_startup_ms.is_none() {
            crate::apps_launcher::spawn_startup_launcher_icon_prewarm(&ctx.rt_boot, &ctx.stop_boot);
        }
    }

    // 8. Optional `--benchmark-startup[=MS]`: let background services settle,
    //    emit final metrics including `max_frame_stall_ms`, and exit cleanly.
    if let Some(settle_ms) = ctx.benchmark_startup_ms
        && ctx
            .gate_boot
            .sleep_or_stop(&ctx.stop_boot, Duration::from_millis(settle_ms))
    {
        let final_snap = startup_metrics::global().snapshot();
        startup_metrics::emit_metrics_line(&final_snap);
        ctx.rt_boot.quit_shell();
    }
}

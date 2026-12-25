//! Rune `WindowSpec` construction, Win32 compositor HWND attachment, and windowless overlays.

use std::sync::{Arc, Mutex};

use rune::{AnyWindowSpec, App, AppSpec, WindowHandle, WindowSpec};
use shell_compositor::DisplayChangeKind;
use shell_ui::{
    AppsLauncherState, DockState, MenuBarState, PopoverState, SETTINGS_WINDOW_HEIGHT_DIP,
    SETTINGS_WINDOW_WIDTH_DIP, SettingsWindowState, SpotlightState, ToastBannerState,
};
use shell_win32::{
    enumerate_all_monitor_metrics, install_menubar_appbar_subclass, log_info,
    query_monitor_metrics_for_hwnd,
};

use crate::app::bootstrap::{
    extract_win32_hwnd, home_indicator_scene_dark_bg, home_indicator_scene_dark_fs_idle,
    home_indicator_scene_white_bg, home_indicator_scene_white_idle, home_indicator_scene_white_rt,
    shell_overlay_window_options,
};
use crate::app::dock_compositor::{
    prepare_dock_hwnd_unlocked, prepare_menubar_hwnd_unlocked, publish_live_dock_monitor_width_dip,
};
use crate::app::event_loop::apply_live_display_layout;
use crate::app::tray_hover::TrayHoverSessionState;
use crate::layout::compute_shell_layout_from_metrics;
use crate::popovers::{ToastBannerController, VolumeHudController};
use crate::spotlight::SpotlightController;
use crate::state::ShellRuntime;
use crate::watchdog::{UiStage, enter_ui_stage};

use super::host_bundle::ShellHostBundle;
use super::startup::StartupLaunchConfig;
use super::surface_apps::ShellSurfaceApps;

/// Builds all Rune [`AnyWindowSpec`] descriptors with Win32 compositor HWND attachment and
/// `.windowless().release_gpu_when_closed()` hooks for secondary overlays.
pub(super) fn build_all_window_specs(
    is_headless: bool,
    launch_cfg: &StartupLaunchConfig,
    surface: ShellSurfaceApps,
    hosts: &ShellHostBundle,
    tray_hover_session: &Arc<Mutex<TrayHoverSessionState>>,
) -> Vec<AnyWindowSpec> {
    // In single-window headless mode with explicit `--size`, let Rune's CLI `--size`
    // drive physical surface dimensions; in live and `--desktop` modes use exact `layout`.
    let use_layout_px =
        !is_headless || launch_cfg.is_virtual_desktop || launch_cfg.requested_size_dip.is_none();

    let layout = surface.layout;
    let runtime = surface.runtime;
    let volume_hud_controller = surface.volume_hud_controller;
    let toast_banner_controller = surface.toast_banner_controller;
    let desktop_widgets_controller = surface.desktop_widgets_controller;

    let menubar_window = build_menubar_window_spec(
        surface.menubar_app,
        is_headless,
        use_layout_px,
        &runtime,
        &volume_hud_controller,
        hosts,
        tray_hover_session,
    );
    let dock_window = build_dock_window_spec(
        surface.dock_app,
        is_headless,
        use_layout_px,
        &runtime,
        hosts,
    );

    let (popover_app, spotlight_app, apps_launcher_app, volume_hud_app, toast_banner_app) =
        if !is_headless {
            configure_windowless_overlays(
                surface.popover_app,
                surface.spotlight_app,
                surface.apps_launcher_app,
                surface.volume_hud_app,
                surface.toast_banner_app,
                &runtime,
                &volume_hud_controller,
                toast_banner_controller.as_ref(),
                hosts,
            )
        } else {
            (
                surface.popover_app,
                surface.spotlight_app,
                surface.apps_launcher_app,
                surface.volume_hud_app,
                surface.toast_banner_app,
            )
        };

    let settings_app = if !is_headless {
        configure_settings_windowless(surface.settings_app, &runtime, hosts)
    } else {
        surface.settings_app
    };

    let is_win_target = |name: &str| {
        !launch_cfg.is_virtual_desktop && launch_cfg.targeted_window.as_deref() == Some(name)
    };
    let mut windows = vec![
        menubar_window,
        dock_window,
    ];
    windows.extend(build_overlay_window_specs(OverlayWindowSpecsInput {
        is_headless,
        use_layout_px,
        layout,
        popover_size_dip: surface.popover_size_dip,
        targeted_scene: launch_cfg.targeted_scene.as_deref(),
        popover_visible: is_win_target("popover"),
        spotlight_visible: is_win_target("spotlight"),
        apps_launcher_visible: is_win_target("apps_launcher"),
        settings_visible: is_win_target("settings"),
        popover_app,
        spotlight_app,
        apps_launcher_app,
        settings_app,
        volume_hud_app,
        toast_banner_app,
    }));
    windows.push(crate::widgets::build_desktop_widgets_window_spec(
        is_headless,
        use_layout_px,
        surface.desktop_widgets_app,
        &runtime,
        &desktop_widgets_controller,
        extract_win32_hwnd,
    ));
    if is_headless {
        windows.push(build_headless_home_indicator_window(launch_cfg, &runtime));
    }
    windows
}

struct OverlayWindowSpecsInput<'a> {
    is_headless: bool,
    use_layout_px: bool,
    layout: crate::layout::ShellWindowLayout,
    popover_size_dip: (f32, f32),
    targeted_scene: Option<&'a str>,
    popover_visible: bool,
    spotlight_visible: bool,
    apps_launcher_visible: bool,
    settings_visible: bool,
    popover_app: App<PopoverState>,
    spotlight_app: App<SpotlightState>,
    apps_launcher_app: App<AppsLauncherState>,
    settings_app: App<SettingsWindowState>,
    volume_hud_app: App<PopoverState>,
    toast_banner_app: Option<App<ToastBannerState>>,
}

fn build_overlay_window_specs(input: OverlayWindowSpecsInput<'_>) -> Vec<AnyWindowSpec> {
    let layout = input.layout;
    let scale = (layout.scale as f32).max(0.5);
    let headless_size = input.is_headless && input.use_layout_px;

    let popover_size_px = headless_size.then(|| {
        (
            (input.popover_size_dip.0 * scale).ceil().max(1.0) as u32,
            (input.popover_size_dip.1 * scale).ceil().max(1.0) as u32,
        )
    });
    let launchpad_size_px = (headless_size
        && input.targeted_scene.is_some_and(|s| s.starts_with("launchpad-")))
    .then(|| ((1440.0 * scale).ceil() as u32, (900.0 * scale).ceil() as u32));
    let settings_size_px = headless_size.then(|| {
        (
            (SETTINGS_WINDOW_WIDTH_DIP * scale).ceil().max(1.0) as u32,
            (SETTINGS_WINDOW_HEIGHT_DIP * scale).ceil().max(1.0) as u32,
        )
    });

    let mut overlays = vec![
        WindowSpec::from_app("popover", input.popover_app)
            .options(shell_overlay_window_options(
                layout.monitor_origin,
                popover_size_px,
                true, // WS_EX_NOACTIVATE: never steals focus from foreground apps
                input.popover_visible,
            ))
            .boxed(),
        WindowSpec::from_app("spotlight", input.spotlight_app)
            .options(shell_overlay_window_options(
                layout.monitor_origin,
                headless_size.then_some(layout.initial_spotlight_size_px()),
                false, // Focusable: Spotlight accepts immediate keyboard input!
                input.spotlight_visible,
            ))
            .boxed(),
        WindowSpec::from_app("apps_launcher", input.apps_launcher_app)
            .options(shell_overlay_window_options(
                layout.monitor_origin,
                launchpad_size_px,
                false, // Focusable: Apps Launcher accepts search & arrow-key input
                input.apps_launcher_visible,
            ))
            .boxed(),
        WindowSpec::from_app("settings", input.settings_app)
            .options(shell_overlay_window_options(
                layout.monitor_origin,
                settings_size_px,
                false, // Focusable Settings window
                input.settings_visible,
            ))
            .boxed(),
        WindowSpec::from_app("volume_hud", input.volume_hud_app)
            .options(shell_overlay_window_options(
                layout.monitor_origin,
                None,
                true, // WS_EX_NOACTIVATE: Tahoe Volume HUD never steals keyboard focus
                false,
            ))
            .boxed(),
    ];
    if let Some(tb_app) = input.toast_banner_app {
        overlays.push(
            WindowSpec::from_app("toast_banner", tb_app)
                .options(shell_overlay_window_options(
                    layout.monitor_origin,
                    None,
                    true, // WS_EX_NOACTIVATE: desktop toast banners never steal keyboard focus
                    false,
                ))
                .boxed(),
        );
    }
    overlays
}

fn build_menubar_window_spec(
    mut menubar_app: App<MenuBarState>,
    is_headless: bool,
    use_layout_px: bool,
    runtime: &Arc<ShellRuntime>,
    volume_hud_controller: &Arc<Mutex<VolumeHudController>>,
    hosts: &ShellHostBundle,
    tray_hover_session: &Arc<Mutex<TrayHoverSessionState>>,
) -> AnyWindowSpec {
    if !is_headless {
        let rt_on_displays = Arc::downgrade(runtime);
        menubar_app = menubar_app.on_displays(move |event, displays| {
            if let Some(rt_ui) = rt_on_displays.upgrade() {
                shell_win32::log_event(
                    "rune_displays",
                    format!("event={event:?} count={}", displays.len()),
                );
                rt_ui.mark_display_dirty();
                rt_ui.schedule_multi_monitor_reconcile();
            }
        });
    }
    let layout = runtime.current_layout();
    let menu_comp_created = Arc::clone(&hosts.menubar_compositor);
    let dock_comp_for_dpi = Arc::clone(&hosts.dock_compositor);
    let pop_for_dpi = Arc::clone(&hosts.popover_controller);
    let sp_for_dpi = Arc::clone(&hosts.spotlight_controller);
    let apps_for_dpi = Arc::clone(&hosts.apps_launcher_controller);
    let rt_menu_created = Arc::clone(runtime);
    let pop_for_mb = Arc::clone(&hosts.popover_controller);
    let sp_for_mb = Arc::clone(&hosts.spotlight_controller);
    let hud_for_mb = Arc::clone(volume_hud_controller);
    let hover_for_mb = Arc::clone(tray_hover_session);

    WindowSpec::from_app("menubar", menubar_app)
        .options(shell_overlay_window_options(
            layout.menubar_pos_px,
            use_layout_px.then_some(layout.menubar_size_px),
            true,
            true,
        ))
        .on_created(move |handle| {
            if !is_headless && let Some(hwnd) = extract_win32_hwnd(&handle) {
                handle_menubar_window_created(
                    &handle,
                    hwnd,
                    &rt_menu_created,
                    &menu_comp_created,
                    &dock_comp_for_dpi,
                    &pop_for_dpi,
                    &sp_for_dpi,
                    &apps_for_dpi,
                    &pop_for_mb,
                    &sp_for_mb,
                    &hud_for_mb,
                    &hover_for_mb,
                );
            }
        })
        .boxed()
}

#[allow(clippy::too_many_arguments)]
fn handle_menubar_window_created(
    handle: &WindowHandle,
    hwnd: isize,
    rt_menu_created: &Arc<ShellRuntime>,
    menu_comp_created: &Arc<Mutex<crate::app::menubar_compositor::MenuBarCompositorState>>,
    dock_comp_for_dpi: &Arc<Mutex<crate::app::dock_compositor::DockCompositorState>>,
    pop_for_dpi: &Arc<Mutex<crate::popovers::PopoverController>>,
    sp_for_dpi: &Arc<Mutex<SpotlightController>>,
    apps_for_dpi: &Arc<Mutex<crate::apps_launcher::AppsLauncherController>>,
    pop_for_mb: &Arc<Mutex<crate::popovers::PopoverController>>,
    sp_for_mb: &Arc<Mutex<SpotlightController>>,
    hud_for_mb: &Arc<Mutex<VolumeHudController>>,
    hover_for_mb: &Arc<Mutex<TrayHoverSessionState>>,
) {
    rt_menu_created.set_menubar_hwnd(hwnd);
    let topo = rt_menu_created.refresh_monitor_topology(enumerate_all_monitor_metrics());
    let primary_hmon = rt_menu_created.primary_monitor_id();
    let _ = install_menubar_appbar_subclass(hwnd, primary_hmon);
    let (app_count, cur_cfg) = {
        let guard = rt_menu_created
            .dock_entries
            .read()
            .unwrap_or_else(|e| e.into_inner());
        (guard.len(), rt_menu_created.current_dock_layout_config(&guard))
    };
    let metrics = topo
        .primary()
        .map(|d| d.metrics)
        .unwrap_or_else(|| query_monitor_metrics_for_hwnd(hwnd));
    let live_layout =
        compute_shell_layout_from_metrics(metrics).with_dock_layout_config(app_count, cur_cfg);
    publish_live_dock_monitor_width_dip(live_layout.monitor_width_dip());
    rt_menu_created.update_layout(live_layout);
    let is_active_dock =
        primary_hmon == 0 || rt_menu_created.active_dock_monitor() == primary_hmon;
    if is_active_dock {
        rt_menu_created.update_active_dock_layout(primary_hmon, live_layout);
    }
    let mw = live_layout.monitor_width_dip();
    let (dw, dh) = live_layout.dock_size_dip;
    let scale_f32 = live_layout.scale as f32;
    let rt_dock_sync = Arc::clone(rt_menu_created);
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
    // Note: `setup_monitor_workareas_once_with_policy` is intentionally deferred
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

    let on_display_change = create_menubar_display_change_callback(
        hwnd,
        rt_menu_created,
        menu_comp_created,
        dock_comp_for_dpi,
        pop_for_dpi,
        sp_for_dpi,
        apps_for_dpi,
    );

    // Apply styles & initial pixel positioning BEFORE acquiring `menu_comp_created`.
    prepare_menubar_hwnd_unlocked(hwnd, live_layout);
    if let Ok(mut comp) = menu_comp_created.lock() {
        comp.attach_hwnd(
            handle,
            hwnd,
            primary_hmon,
            live_layout,
            rt_menu_created.menubar_handle.clone(),
            on_display_change,
            hover_for_mb,
            rt_menu_created,
            pop_for_mb,
            sp_for_mb,
            hud_for_mb,
        );
    }
}

fn create_menubar_display_change_callback(
    hwnd: isize,
    rt_menu_created: &Arc<ShellRuntime>,
    menu_comp_created: &Arc<Mutex<crate::app::menubar_compositor::MenuBarCompositorState>>,
    dock_comp_for_dpi: &Arc<Mutex<crate::app::dock_compositor::DockCompositorState>>,
    pop_for_dpi: &Arc<Mutex<crate::popovers::PopoverController>>,
    sp_for_dpi: &Arc<Mutex<SpotlightController>>,
    apps_for_dpi: &Arc<Mutex<crate::apps_launcher::AppsLauncherController>>,
) -> Arc<dyn Fn(DisplayChangeKind) + Send + Sync> {
    let rt_disp = Arc::downgrade(rt_menu_created);
    let mc_disp = Arc::downgrade(menu_comp_created);
    let dc_disp = Arc::downgrade(dock_comp_for_dpi);
    let pop_disp = Arc::downgrade(pop_for_dpi);
    let sp_disp = Arc::downgrade(sp_for_dpi);
    let apps_disp = Arc::downgrade(apps_for_dpi);
    Arc::new(move |kind: DisplayChangeKind| {
        if kind == DisplayChangeKind::SettingChangeWorkArea {
            if let Some(rt_ui) = rt_disp.upgrade()
                && rt_ui.is_post_frame0_handoff_done()
                && rt_ui.should_enforce_menubar_workarea()
                && !shell_win32::is_workarea_update_in_progress()
            {
                shell_win32::schedule_debounced_workarea_drift_check();
            }
            return;
        }
        let (Some(rt_ui), Some(mc_ui), Some(dc_ui), Some(pop_ui), Some(sp_ui), Some(apps_ui)) = (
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
                mb_state, hwnd, &rt_ui, &mc_ui, &dc_ui, &pop_ui, &sp_ui, &apps_ui, &reason,
            );
        });
    })
}

fn build_dock_window_spec(
    dock_app: App<DockState>,
    is_headless: bool,
    use_layout_px: bool,
    runtime: &Arc<ShellRuntime>,
    hosts: &ShellHostBundle,
) -> AnyWindowSpec {
    let layout = runtime.current_layout();
    let dock_comp_created = Arc::clone(&hosts.dock_compositor);
    let rt_dock_created = Arc::clone(runtime);
    let pop_dock_created = Arc::clone(&hosts.popover_controller);
    WindowSpec::from_app("dock", dock_app)
        .options(shell_overlay_window_options(
            layout.dock_pos_px,
            use_layout_px.then_some(layout.dock_size_px),
            true,
            true,
        ))
        .on_created(move |handle| {
            if !is_headless && let Some(hwnd) = extract_win32_hwnd(&handle) {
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
        .boxed()
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn configure_windowless_overlays(
    popover_app: App<PopoverState>,
    spotlight_app: App<SpotlightState>,
    apps_launcher_app: App<AppsLauncherState>,
    volume_hud_app: App<PopoverState>,
    toast_banner_app: Option<App<ToastBannerState>>,
    runtime: &Arc<ShellRuntime>,
    volume_hud_controller: &Arc<Mutex<VolumeHudController>>,
    toast_banner_controller: Option<&Arc<Mutex<ToastBannerController>>>,
    hosts: &ShellHostBundle,
) -> (
    App<PopoverState>,
    App<SpotlightState>,
    App<AppsLauncherState>,
    App<PopoverState>,
    Option<App<ToastBannerState>>,
) {
    let pop_created = Arc::clone(&hosts.popover_controller);
    let rt_pop_created = Arc::clone(runtime);
    let pop_released = Arc::clone(&hosts.popover_controller);
    let rt_pop_released = Arc::clone(runtime);
    let rt_pop_drawn = Arc::clone(runtime);
    let popover_app = popover_app
        .windowless()
        .release_gpu_when_closed()
        .on_window(move |handle| {
            if let Some(hwnd) = extract_win32_hwnd(handle)
                && let Ok(mut ctrl) = pop_created.lock()
            {
                ctrl.attach_hwnd(handle, hwnd, &rt_pop_created, &pop_created);
            }
        })
        .on_frame_drawn(move |rt| {
            if rt.state.should_trigger_blank_guard() {
                let recoveries = rt_pop_drawn.record_popover_blank_recovery();
                let content_opacity = rt.state.content_opacity_value();
                let enter_opacity = rt.state.enter_opacity_value();
                shell_win32::log_event(
                    "popover_blank_guard",
                    format!(
                        "recoveries={recoveries} content_opacity={content_opacity:.3} enter_opacity={enter_opacity:.3} reduce_motion={}",
                        rt.state.reduce_motion
                    ),
                );
                rt_pop_drawn.popover_handle.update(|st, tx| {
                    if st.is_open_reveal_stuck() {
                        st.snap_open_settled();
                        tx.live_only();
                    }
                });
                rt_pop_drawn.popover_handle.wake();
            }
        })
        .on_window_released(move |_handle| {
            if let Ok(mut ctrl) = pop_released.lock() {
                ctrl.on_hwnd_released(&rt_pop_released);
            }
        });

    let sp_created = Arc::clone(&hosts.spotlight_controller);
    let rt_sp_created = Arc::clone(runtime);
    let sp_released = Arc::clone(&hosts.spotlight_controller);
    let rt_sp_released = Arc::clone(runtime);
    let spotlight_app = spotlight_app
        .windowless()
        .release_gpu_when_closed()
        .on_window(move |handle| {
            if let Some(hwnd) = extract_win32_hwnd(handle) {
                SpotlightController::attach_hwnd_arc(&sp_created, handle, hwnd, &rt_sp_created);
            }
        })
        .on_window_released(move |_handle| {
            if let Ok(mut ctrl) = sp_released.lock() {
                ctrl.on_hwnd_released(&rt_sp_released);
            }
        });

    let apps_created = Arc::clone(&hosts.apps_launcher_controller);
    let rt_apps_created = Arc::clone(runtime);
    let apps_drawn = Arc::clone(&hosts.apps_launcher_controller);
    let apps_released = Arc::clone(&hosts.apps_launcher_controller);
    let rt_apps_released = Arc::clone(runtime);
    let apps_launcher_app = apps_launcher_app
        .windowless()
        .release_gpu_when_closed()
        .on_window(move |handle| {
            if let Some(hwnd) = extract_win32_hwnd(handle)
                && let Ok(mut ctrl) = apps_created.lock()
            {
                ctrl.attach_hwnd(handle, hwnd, &rt_apps_created, &apps_created);
            }
        })
        .on_frame_drawn(move |rt| {
            crate::apps_launcher::note_apps_launcher_frame_drawn();
            let opacity = rt.state.current_backdrop_opacity();
            if let Ok(mut ctrl) = apps_drawn.lock() {
                ctrl.sync_backdrop_opacity(opacity);
            }
        })
        .on_window_released(move |_handle| {
            if let Ok(mut ctrl) = apps_released.lock() {
                ctrl.on_hwnd_released(&rt_apps_released);
            }
        });

    let (volume_hud_app, toast_banner_app) = configure_hud_and_toast_windowless(
        volume_hud_app,
        toast_banner_app,
        runtime,
        volume_hud_controller,
        toast_banner_controller,
    );

    (
        popover_app,
        spotlight_app,
        apps_launcher_app,
        volume_hud_app,
        toast_banner_app,
    )
}

fn configure_settings_windowless(
    settings_app: App<SettingsWindowState>,
    runtime: &Arc<ShellRuntime>,
    hosts: &ShellHostBundle,
) -> App<SettingsWindowState> {
    let settings_created = Arc::clone(&hosts.settings_controller);
    let rt_created = Arc::clone(runtime);
    let settings_released = Arc::clone(&hosts.settings_controller);
    let rt_released = Arc::clone(runtime);
    settings_app
        .windowless()
        .release_gpu_when_closed()
        .on_window(move |handle| {
            if let Some(hwnd) = extract_win32_hwnd(handle)
                && let Ok(mut ctrl) = settings_created.lock()
            {
                ctrl.attach_hwnd(handle, hwnd, &rt_created);
            }
        })
        .on_window_released(move |_handle| {
            if let Ok(mut ctrl) = settings_released.lock() {
                ctrl.on_hwnd_released(&rt_released);
            }
        })
}

fn configure_hud_and_toast_windowless(
    volume_hud_app: App<PopoverState>,
    toast_banner_app: Option<App<ToastBannerState>>,
    runtime: &Arc<ShellRuntime>,
    volume_hud_controller: &Arc<Mutex<VolumeHudController>>,
    toast_banner_controller: Option<&Arc<Mutex<ToastBannerController>>>,
) -> (App<PopoverState>, Option<App<ToastBannerState>>) {
    let hud_created = Arc::clone(volume_hud_controller);
    let rt_hud_created = Arc::clone(runtime);
    let hud_released = Arc::clone(volume_hud_controller);
    let rt_hud_released = Arc::clone(runtime);
    let volume_hud_app = volume_hud_app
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

    let toast_banner_app =
        if let (Some(tb_app), Some(tb_ctrl)) = (toast_banner_app, toast_banner_controller) {
            let tb_created = Arc::clone(tb_ctrl);
            let rt_tb_created = Arc::clone(runtime);
            let tb_drawn = Arc::clone(tb_ctrl);
            let tb_released = Arc::clone(tb_ctrl);
            let rt_tb_released = Arc::clone(runtime);
            Some(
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
                        let backdrop_disabled = rt.state.reduce_transparency
                            || rt.state.glass_effect_style
                                == shell_ui::GlassEffectStyle::Translucent;
                        if let Ok(mut ctrl) = tb_drawn.lock() {
                            ctrl.on_frame_drawn(backdrop_disabled);
                        }
                    })
                    .on_window_released(move |_handle| {
                        if let Ok(mut ctrl) = tb_released.lock() {
                            ctrl.on_hwnd_released(&rt_tb_released);
                        }
                    }),
            )
        } else {
            None
        };

    (volume_hud_app, toast_banner_app)
}

fn build_headless_home_indicator_window(
    launch_cfg: &StartupLaunchConfig,
    runtime: &Arc<ShellRuntime>,
) -> AnyWindowSpec {
    let layout = runtime.current_layout();
    let hi_size_dip = if !launch_cfg.is_virtual_desktop {
        launch_cfg.requested_size_dip.unwrap_or((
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
        .frame_latency(2)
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
    WindowSpec::from_app("home_indicator", home_indicator_app)
        .options(shell_overlay_window_options(
            layout.monitor_origin,
            None,
            true,
            true,
        ))
        .boxed()
}

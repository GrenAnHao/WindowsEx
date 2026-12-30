//! Live UI callback wiring across Popover, Spotlight, Apps Launcher, Dock, and primary MenuBar.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::thread;

use shell_ui::{
    AppClickCallback, AppSecondaryClickCallback, DockDragCaptureCallback, DockPinDragInCallback,
    DockPinReorderCallback, DockPinUnpinCallback, DownloadsStackClickCallback,
    RecycleBinClickCallback,
};
use shell_win32::open_recycle_bin;

use crate::app::dock_compositor::{
    DOCK_BLANK_RCLICK_SLOT, DOCK_ICON_DRAIN_SLOT, MULTI_MONITOR_RECONCILE_SLOT,
    execute_dock_app_click, execute_dock_app_middle_click,
};
use crate::app::tray_hover::{TrayHoverSessionState, build_live_menubar_callbacks};
use crate::apps_launcher::build_apps_launcher_callbacks;
use crate::popovers::{
    PopoverMonitorContext, build_popover_callbacks, handle_window_fan_select_action,
    open_dock_app_context_menu, open_dock_settings_menu, open_downloads_stack_context_menu,
    open_downloads_stack_popover, open_recycle_bin_context_menu,
};
use crate::settings_window::build_settings_window_callbacks;
use crate::spotlight::{SpotlightController, build_spotlight_callbacks};
use crate::state::ShellRuntime;
use crate::watchdog::monotonic_now_ms;

use super::host_bundle::ShellHostBundle;
use super::surface_apps::ShellSurfaceApps;

struct DockClickAndTrashCallbacks {
    on_click_app: AppClickCallback,
    on_middle_click_app: AppClickCallback,
    on_secondary_click_app: AppSecondaryClickCallback,
    on_recycle_bin_click: RecycleBinClickCallback,
}

struct DockDragAndDownloadsCallbacks {
    on_reorder_pin: DockPinReorderCallback,
    on_unpin_drag_out: DockPinUnpinCallback,
    on_pin_drag_in: DockPinDragInCallback,
    on_drag_capture_changed: DockDragCaptureCallback,
    on_downloads_stack_click: DownloadsStackClickCallback,
}

/// Wires live callbacks into all Rune window states once handles exist and returns the
/// shared [`TrayHoverSessionState`].
pub(super) fn wire_all_ui_callbacks(
    is_headless: bool,
    is_virtual_desktop: bool,
    surface: &ShellSurfaceApps,
    hosts: &ShellHostBundle,
) -> Arc<Mutex<TrayHoverSessionState>> {
    let tray_hover_session: Arc<Mutex<TrayHoverSessionState>> =
        Arc::new(Mutex::new(TrayHoverSessionState::default()));

    wire_overlay_and_launcher_callbacks(surface, hosts);
    let click_trash = wire_dock_click_and_trash_callbacks(&surface.runtime, hosts);
    let drag_downloads = wire_dock_drag_and_downloads_callbacks(&surface.runtime, hosts);
    register_dock_slots_and_apply_callbacks(
        is_headless,
        surface,
        hosts,
        &tray_hover_session,
        click_trash,
        drag_downloads,
    );
    wire_primary_menubar_callbacks(
        is_headless,
        is_virtual_desktop,
        surface,
        hosts,
        &tray_hover_session,
    );

    tray_hover_session
}

fn wire_overlay_backdrop_sync_callback(surface: &ShellSurfaceApps, hosts: &ShellHostBundle) {
    let runtime = &surface.runtime;
    let rt_bd_sync = Arc::downgrade(runtime);
    let pop_bd_sync = Arc::clone(&hosts.popover_controller);
    let sp_bd_sync = Arc::clone(&hosts.spotlight_controller);
    let apps_bd_sync = Arc::clone(&hosts.apps_launcher_controller);
    let settings_bd_sync = Arc::clone(&hosts.settings_controller);
    let hud_bd_sync = Arc::clone(&surface.volume_hud_controller);
    let tb_bd_sync = surface.toast_banner_controller.as_ref().map(Arc::clone);
    let dw_bd_sync = Arc::clone(&surface.desktop_widgets_controller);
    runtime.set_overlay_backdrop_sync_callback(Arc::new(move |backdrop_disabled: bool| {
        let Some(rt_live) = rt_bd_sync.upgrade() else {
            return;
        };
        let pop_ui = Arc::clone(&pop_bd_sync);
        let sp_ui = Arc::clone(&sp_bd_sync);
        let apps_ui = Arc::clone(&apps_bd_sync);
        let settings_ui = Arc::clone(&settings_bd_sync);
        let hud_ui = Arc::clone(&hud_bd_sync);
        let tb_ui = tb_bd_sync.as_ref().map(Arc::clone);
        let dw_ui = Arc::clone(&dw_bd_sync);
        let rt_ui = Arc::clone(&rt_live);
        rt_live.menubar_handle.update(move |_, _| {
            if let Ok(mut pop) = pop_ui.lock() {
                pop.sync_reduce_transparency_backdrop(backdrop_disabled, &rt_ui);
            }
            SpotlightController::sync_reduce_transparency_backdrop(
                &sp_ui,
                backdrop_disabled,
                &rt_ui,
            );
            if let Ok(mut apps) = apps_ui.lock() {
                apps.sync_reduce_transparency_backdrop(backdrop_disabled, &rt_ui);
            }
            if let Ok(mut settings) = settings_ui.lock() {
                settings.sync_reduce_transparency_backdrop(backdrop_disabled, &rt_ui);
            }
            if let Ok(mut hud) = hud_ui.lock() {
                hud.sync_reduce_transparency_backdrop(backdrop_disabled, &rt_ui);
            }
            if let Some(ref tb_arc) = tb_ui
                && let Ok(mut tb) = tb_arc.lock()
            {
                tb.sync_backdrop_style(&rt_ui);
            }
            if let Ok(mut dw) = dw_ui.lock() {
                dw.sync_backdrop_and_appearance(&rt_ui);
            }
        });
        rt_live.wake_menubar_surface();
    }));
}

fn wire_overlay_and_launcher_callbacks(surface: &ShellSurfaceApps, hosts: &ShellHostBundle) {
    let runtime = &surface.runtime;
    runtime.set_apps_launcher_handle(surface.apps_launcher_handle.clone());
    let rt_apps_toggle = Arc::downgrade(runtime);
    let apps_toggle_ctrl = Arc::clone(&hosts.apps_launcher_controller);
    let pop_apps_toggle = Arc::clone(&hosts.popover_controller);
    let sp_apps_toggle = Arc::clone(&hosts.spotlight_controller);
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

    let rt_apps_close = Arc::downgrade(runtime);
    let apps_close_ctrl = Arc::clone(&hosts.apps_launcher_controller);
    runtime.set_apps_launcher_close(Arc::new(move || {
        let Some(rt_live) = rt_apps_close.upgrade() else {
            return;
        };
        if let Ok(mut ctrl) = apps_close_ctrl.lock()
            && ctrl.is_open()
        {
            ctrl.close(&rt_live);
        }
    }));

    wire_overlay_backdrop_sync_callback(surface, hosts);

    // 1. Popover callbacks (including Window Fan card selection)
    let pop_cbs = build_popover_callbacks(
        Arc::clone(runtime),
        Arc::clone(&hosts.popover_controller),
        Arc::clone(&hosts.spotlight_controller),
    );
    let rt_fan_sel = Arc::clone(runtime);
    let pop_fan_sel = Arc::clone(&hosts.popover_controller);
    let on_window_fan_select = Arc::new(move |hwnd: isize, is_minimized: bool| {
        handle_window_fan_select_action(hwnd, is_minimized, &rt_fan_sel);
        if let Ok(mut ctrl) = pop_fan_sel.lock() {
            ctrl.close_deferred(&rt_fan_sel);
        }
    });
    let rt_fan_hover = Arc::clone(runtime);
    let on_window_fan_hover = Arc::new(move |target: Option<(isize, bool)>| {
        rt_fan_hover.sync_window_fan_live_peek(target);
    });
    let rt_sub = Arc::clone(runtime);
    let pop_sub = Arc::clone(&hosts.popover_controller);
    let on_submenu_changed = Arc::new(move |open_idx: Option<usize>| {
        if let Ok(mut ctrl) = pop_sub.lock() {
            ctrl.sync_submenu_geometry(open_idx, &rt_sub);
        }
    });
    surface.popover_handle.update(move |state, _| {
        state.callbacks = pop_cbs;
        state.set_on_window_fan_select(Some(on_window_fan_select));
        state.set_on_window_fan_hover(Some(on_window_fan_hover));
        state.set_on_submenu_changed(Some(on_submenu_changed));
    });

    // 2. Spotlight callbacks
    let sp_cbs = build_spotlight_callbacks(
        Arc::clone(runtime),
        Arc::clone(&hosts.popover_controller),
        Arc::clone(&hosts.spotlight_controller),
    );
    surface.spotlight_handle.update(move |state, _| {
        state.callbacks = sp_cbs;
    });

    // 2b. Apps Launcher callbacks
    let apps_cbs = build_apps_launcher_callbacks(
        Arc::clone(runtime),
        Arc::clone(&hosts.apps_launcher_controller),
    );
    surface.apps_launcher_handle.update(move |state, _| {
        state.callbacks = apps_cbs;
    });

    // 2c. Global Settings window callbacks & open trigger
    runtime.set_settings_handle(surface.settings_handle.clone());
    let settings_cbs = build_settings_window_callbacks(
        Arc::clone(runtime),
        Arc::clone(&hosts.settings_controller),
        Arc::clone(&hosts.popover_controller),
        Arc::clone(&hosts.spotlight_controller),
    );
    if let Ok(mut slot) = surface.settings_callbacks_slot.lock() {
        *slot = Some(settings_cbs.clone());
    }
    surface.settings_handle.update(move |state, _| {
        state.callbacks = settings_cbs;
    });
    let rt_settings_open = Arc::downgrade(runtime);
    let settings_open_ctrl = Arc::clone(&hosts.settings_controller);
    let pop_settings_open = Arc::clone(&hosts.popover_controller);
    let sp_settings_open = Arc::clone(&hosts.spotlight_controller);
    runtime.set_settings_open_callback(Arc::new(move |mon_opt| {
        let Some(rt_live) = rt_settings_open.upgrade() else {
            return;
        };
        let rt_ui = Arc::clone(&rt_live);
        let ctrl_ui = Arc::clone(&settings_open_ctrl);
        let pop_ui = Arc::clone(&pop_settings_open);
        let sp_ui = Arc::clone(&sp_settings_open);
        rt_live.menubar_handle.update(move |_, _| {
            let spotlight_open = sp_ui.lock().is_ok_and(|sp| sp.is_open());
            if spotlight_open {
                SpotlightController::close_arc(&sp_ui, &rt_ui);
            }
            if let Ok(mut ctrl) = ctrl_ui.lock() {
                ctrl.open(mon_opt, &rt_ui, &pop_ui);
            }
        });
        rt_live.wake_menubar_surface();
    }));

    let rt_diag_export = Arc::downgrade(runtime);
    let rt_diag_copy = Arc::downgrade(runtime);
    runtime.set_issue_diagnostics_callbacks(
        Arc::new(move || {
            if let Some(rt_live) = rt_diag_export.upgrade() {
                crate::diag_report::trigger_issue_log_export_async(&rt_live);
            }
        }),
        Arc::new(move || {
            if let Some(rt_live) = rt_diag_copy.upgrade() {
                crate::diag_report::trigger_issue_summary_copy_async(&rt_live);
            }
        }),
    );

    // 2d. Desktop Widgets callbacks
    let widgets_cbs = crate::widgets::build_desktop_widgets_callbacks(
        Arc::clone(runtime),
        Arc::clone(&surface.desktop_widgets_controller),
        Arc::clone(&hosts.popover_controller),
    );
    surface.desktop_widgets_handle.update(move |state, _| {
        state.callbacks = widgets_cbs;
    });
}

fn wire_dock_click_and_trash_callbacks(
    runtime: &Arc<ShellRuntime>,
    hosts: &ShellHostBundle,
) -> DockClickAndTrashCallbacks {
    // 3. Dock callbacks (macOS Dock click FSM + modifier matrix + launch bounce + right-click)
    let rt_click = Arc::clone(runtime);
    let pop_for_dock_click = Arc::clone(&hosts.popover_controller);
    let dock_comp_for_click = Arc::clone(&hosts.dock_compositor);
    let on_click_app: AppClickCallback = Arc::new(move |app_id: &str| {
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

    let rt_mid = Arc::clone(runtime);
    let pop_mid = Arc::clone(&hosts.popover_controller);
    let dock_comp_mid = Arc::clone(&hosts.dock_compositor);
    let on_middle_click_app: AppClickCallback = Arc::new(move |app_id: &str| {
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

    let rt_rclick = Arc::clone(runtime);
    let pop_rclick = Arc::clone(&hosts.popover_controller);
    let on_secondary_click_app: AppSecondaryClickCallback =
        Arc::new(move |app_id: &str, anchor_x_dip: f32| {
            rt_rclick.clear_dock_press_snapshot();
            open_dock_app_context_menu(app_id, anchor_x_dip, &rt_rclick, &pop_rclick);
        });

    let rt_trash_weak = Arc::downgrade(runtime);
    let pop_trash_weak = Arc::downgrade(&hosts.popover_controller);
    runtime.set_recycle_bin_change(Arc::new(move || {
        let (Some(rt_live), Some(pop_live)) = (rt_trash_weak.upgrade(), pop_trash_weak.upgrade())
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

    let rt_trash = Arc::clone(runtime);
    let pop_trash = Arc::clone(&hosts.popover_controller);
    let on_recycle_bin_click: RecycleBinClickCallback =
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

    DockClickAndTrashCallbacks {
        on_click_app,
        on_middle_click_app,
        on_secondary_click_app,
        on_recycle_bin_click,
    }
}

fn wire_dock_drag_and_downloads_callbacks(
    runtime: &Arc<ShellRuntime>,
    hosts: &ShellHostBundle,
) -> DockDragAndDownloadsCallbacks {
    let rt_reorder = Arc::clone(runtime);
    let on_reorder_pin: DockPinReorderCallback =
        Arc::new(move |from_idx: usize, to_idx: usize, app_id: &str| {
            rt_reorder.reorder_pinned_dock_app(from_idx, to_idx, app_id);
        });

    let rt_unpin = Arc::clone(runtime);
    let on_unpin_drag_out: DockPinUnpinCallback = Arc::new(move |app_id: &str| {
        rt_unpin.unpin_dock_app_from_drag(app_id);
    });

    let rt_pin_in = Arc::clone(runtime);
    let on_pin_drag_in: DockPinDragInCallback =
        Arc::new(move |app_id: &str, to_idx: usize| {
            rt_pin_in.pin_dock_app_from_drag(app_id, to_idx);
        });

    let rt_drag_cap = Arc::clone(runtime);
    let pop_drag_cap = Arc::clone(&hosts.popover_controller);
    let on_drag_capture_changed: DockDragCaptureCallback = Arc::new(move |active: bool| {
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
                    eprintln!("[shell-app] Dock set_pointer_drag_capture(true) failed: {err}");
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

    let rt_dl_click = Arc::clone(runtime);
    let pop_dl_click = Arc::clone(&hosts.popover_controller);
    let on_downloads_stack_click: DownloadsStackClickCallback =
        Arc::new(move |is_right_click: bool, anchor_x_dip: f32| {
            if is_right_click {
                open_downloads_stack_context_menu(anchor_x_dip, &rt_dl_click, &pop_dl_click);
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
                open_downloads_stack_popover(anchor_x_dip, &rt_dl_click, &pop_dl_click);
            }
        });

    DockDragAndDownloadsCallbacks {
        on_reorder_pin,
        on_unpin_drag_out,
        on_pin_drag_in,
        on_drag_capture_changed,
        on_downloads_stack_click,
    }
}

fn register_dock_slots_and_apply_callbacks(
    is_headless: bool,
    surface: &ShellSurfaceApps,
    hosts: &ShellHostBundle,
    tray_hover_session: &Arc<Mutex<TrayHoverSessionState>>,
    click_trash: DockClickAndTrashCallbacks,
    drag_downloads: DockDragAndDownloadsCallbacks,
) {
    let runtime = &surface.runtime;
    let rt_blank_rclick = Arc::clone(runtime);
    let pop_blank_rclick = Arc::clone(&hosts.popover_controller);
    *DOCK_BLANK_RCLICK_SLOT
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(move |anchor_x_dip: f32| {
        open_dock_settings_menu(anchor_x_dip, &rt_blank_rclick, &pop_blank_rclick);
    }));

    if !is_headless {
        let rt_rec = Arc::clone(runtime);
        let pop_rec = Arc::clone(&hosts.popover_controller);
        let sp_rec = Arc::clone(&hosts.spotlight_controller);
        let hud_rec = Arc::clone(&surface.volume_hud_controller);
        let hover_rec = Arc::clone(tray_hover_session);
        let sec_rec = Arc::clone(&hosts.secondary_menubar_host);
        let hi_rec = Arc::clone(&hosts.home_indicator_host);
        let sec_dw_rec = Arc::clone(&hosts.secondary_desktop_widgets_host);
        let dw_ctrl_rec = Arc::clone(&surface.desktop_widgets_controller);
        static MM_RECONCILE_IN_FLIGHT: std::sync::atomic::AtomicBool =
            std::sync::atomic::AtomicBool::new(false);
        struct ReconcileFlightGuard(&'static std::sync::atomic::AtomicBool);
        impl Drop for ReconcileFlightGuard {
            fn drop(&mut self) {
                self.0.store(false, std::sync::atomic::Ordering::Release);
            }
        }
        *MULTI_MONITOR_RECONCILE_SLOT
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(move || {
            if MM_RECONCILE_IN_FLIGHT
                .compare_exchange(
                    false,
                    true,
                    std::sync::atomic::Ordering::AcqRel,
                    std::sync::atomic::Ordering::Acquire,
                )
                .is_err()
            {
                return;
            }
            let _flight_guard = ReconcileFlightGuard(&MM_RECONCILE_IN_FLIGHT);
            if rt_rec.take_due_multi_monitor_reconcile(monotonic_now_ms()) {
                let t0 = std::time::Instant::now();
                let displays = shell_win32::enumerate_all_monitor_metrics();
                if displays.is_empty() {
                    return;
                }
                rt_rec.refresh_monitor_topology(displays.clone());
                if let Ok(mut host) = sec_rec.lock() {
                    host.reconcile_with_displays_on_ui_thread(
                        &displays,
                        &rt_rec,
                        &pop_rec,
                        &sp_rec,
                        &hud_rec,
                        &hover_rec,
                    );
                }
                if let Ok(mut host) = hi_rec.lock() {
                    host.reconcile_with_displays_on_ui_thread(&displays, &rt_rec);
                }
                if let Ok(mut host) = sec_dw_rec.lock() {
                    host.reconcile_with_displays_on_ui_thread(
                        &displays,
                        &rt_rec,
                        &dw_ctrl_rec,
                        &pop_rec,
                        crate::app::bootstrap::extract_win32_hwnd,
                    );
                }
                let seq = rt_rec.record_mm_reconcile_run();
                shell_win32::log_event(
                    "mm_reconcile",
                    format!(
                        "seq={seq} displays={} sec_mb={} hi={} sec_dw={} elapsed_ms={}",
                        displays.len(),
                        rt_rec.secondary_menubar_count(),
                        rt_rec.home_indicator_surface_count(),
                        rt_rec.secondary_desktop_widgets_surface_count(),
                        t0.elapsed().as_millis()
                    ),
                );
            }
        }));
    }

    let rt_init_snap = Arc::clone(runtime);
    surface.dock_handle.update(move |state, _| {
        state.callbacks.on_click_app = Some(click_trash.on_click_app);
        state.callbacks.on_middle_click_app = Some(click_trash.on_middle_click_app);
        state.callbacks.on_secondary_click_app = Some(click_trash.on_secondary_click_app);
        state.callbacks.on_downloads_stack_click = Some(drag_downloads.on_downloads_stack_click);
        state.callbacks.on_recycle_bin_click = Some(click_trash.on_recycle_bin_click);
        state.callbacks.on_reorder_pin = Some(drag_downloads.on_reorder_pin);
        state.callbacks.on_unpin_drag_out = Some(drag_downloads.on_unpin_drag_out);
        state.callbacks.on_pin_drag_in = Some(drag_downloads.on_pin_drag_in);
        state.callbacks.on_drag_capture_changed = Some(drag_downloads.on_drag_capture_changed);
        rt_init_snap.sync_dock_live_hit_snapshot(state);
    });

    if !is_headless {
        let icon_store_drain = Arc::clone(&surface.icon_store);
        *DOCK_ICON_DRAIN_SLOT
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap_or_else(|e| e.into_inner()) =
            Some(Arc::new(move || icon_store_drain.drain_async_dock_icons()));

        let dock_handle_wake = surface.dock_handle.clone();
        let rt_icon_wake = Arc::downgrade(runtime);
        surface.icon_store.set_async_loader_wake(Arc::new(move || {
            dock_handle_wake.wake();
            if let Some(rt) = rt_icon_wake.upgrade() {
                rt.wake_dock_surface();
            }
        }));
    }
}

fn wire_primary_menubar_callbacks(
    is_headless: bool,
    is_virtual_desktop: bool,
    surface: &ShellSurfaceApps,
    hosts: &ShellHostBundle,
    tray_hover_session: &Arc<Mutex<TrayHoverSessionState>>,
) {
    // 4. Primary MenuBar callbacks (shared factory with independent secondary MenuBars)
    let mb_comp_ctx = Arc::clone(&hosts.menubar_compositor);
    let rt_ctx = Arc::clone(&surface.runtime);
    let primary_ctx_provider: Arc<dyn Fn() -> PopoverMonitorContext + Send + Sync> =
        Arc::new(move || {
            if is_headless {
                return PopoverMonitorContext::primary(&rt_ctx);
            }
            mb_comp_ctx
                .lock()
                .map(|c| c.current_monitor_context(&rt_ctx))
                .unwrap_or_else(|_| PopoverMonitorContext::primary(&rt_ctx))
        });
    let mb_comp_drag_cap = Arc::downgrade(&hosts.menubar_compositor);
    let primary_drag_capture_cb: Arc<dyn Fn(bool) + Send + Sync> = Arc::new(move |active| {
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
        Arc::clone(tray_hover_session),
        Arc::clone(&surface.runtime),
        Arc::clone(&hosts.popover_controller),
        Arc::clone(&hosts.spotlight_controller),
        Arc::clone(&surface.volume_hud_controller),
    );
    let init_tray_expanded = !is_headless && surface.runtime.tray_is_expanded();
    let init_tray_explicit = !is_headless;
    let enable_headless_direct = is_headless && is_virtual_desktop;
    surface.menubar_handle.update(move |state, _| {
        state.callbacks = primary_mb_callbacks;
        state.headless_direct_triggers = enable_headless_direct;
        if init_tray_explicit {
            state.tray_zones_explicit = true;
            state.tray_expanded = init_tray_expanded;
        }
    });
}

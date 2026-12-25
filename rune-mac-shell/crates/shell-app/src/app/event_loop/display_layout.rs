//! Live display topology change detection, DPI resync, and overlay layout refresh helpers.

use std::ffi::c_void;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use rune::WindowHandle;
use shell_compositor::{get_window_rect_px, sync_window_dpi_scale};
use shell_ui::MenuBarState;
use shell_win32::{
    MonitorTopology, enumerate_all_monitor_metrics, log_info, query_monitor_metrics_for_hwnd,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::IsWindowVisible;

use crate::apps_launcher::AppsLauncherController;
use crate::layout::{compute_shell_layout_from_metrics, monitor_changed};
use crate::multi_monitor::compute_monitor_shell_layout;
use crate::popovers::PopoverController;
use crate::spotlight::SpotlightController;
use crate::state::ShellRuntime;

use super::super::dock_compositor::{
    DockCompositorState, PendingDockPostAction, PendingDockReposition, enqueue_dock_reposition,
    has_pending_dock_reposition_or_dpi_sync, publish_live_dock_monitor_width_dip,
};
use super::super::menubar_compositor::MenuBarCompositorState;

#[inline]
fn is_hwnd_visible_live(hwnd: isize) -> bool {
    hwnd != 0 && unsafe { IsWindowVisible(HWND(hwnd as *mut c_void)) }.as_bool()
}

/// Returns `true` when checking an overlay HWND's live physical rect for geometry drift is safe:
/// skips hidden (fullscreen/auto-hidden) HWNDs and HWNDs with queued async reposition / DPI resync.
#[inline]
pub(crate) const fn should_check_overlay_hwnd_drift(
    hwnd_visible: bool,
    async_reposition_pending: bool,
) -> bool {
    hwnd_visible && !async_reposition_pending
}

pub(crate) fn hwnd_rect_drifted(hwnd: isize, expected: (i32, i32, i32, i32)) -> bool {
    if hwnd == 0 {
        return false;
    }
    let Some(r) = get_window_rect_px(hwnd) else {
        return false;
    };
    (r.left - expected.0).abs() > 2
        || (r.top - expected.1).abs() > 2
        || (r.right - expected.2).abs() > 2
        || (r.bottom - expected.3).abs() > 2
}

/// Returns `true` when display topology changes or mounted secondary `MenuBar` count drifts
/// (suppressing count-mismatch refresh while a reconcile is already pending so bursts coalesce
/// without resetting the debounce timer).
#[inline]
pub(crate) fn topology_drift_requires_layout_refresh(
    cached: &MonitorTopology,
    live: &MonitorTopology,
    mounted_secondary_menubars: usize,
    reconcile_pending: bool,
) -> bool {
    cached.monitors() != live.monitors()
        || (!reconcile_pending
            && crate::multi_monitor::secondary_menubar_count_mismatch(
                live,
                mounted_secondary_menubars,
            ))
}

pub(crate) fn display_layout_needs_refresh(runtime: &ShellRuntime) -> bool {
    let menu_hwnd = runtime.menubar_hwnd();
    if menu_hwnd == 0 {
        return false;
    }
    // Derive primary and active Dock monitor geometry strictly from `MonitorTopology` + explicit
    // `active_dock_monitor` state — NEVER infer or overwrite `active_dock_monitor` from
    // `MonitorFromWindow(dock_hwnd, ...)`!
    let topo = MonitorTopology::from_descriptors(enumerate_all_monitor_metrics());
    let cached_topo = runtime.current_monitor_topology();
    if topology_drift_requires_layout_refresh(
        &cached_topo,
        &topo,
        runtime.secondary_menubar_count(),
        runtime.has_pending_multi_monitor_reconcile(),
    ) {
        return true;
    }
    let prev = runtime.current_layout();
    let primary_metrics = topo
        .primary()
        .map(|d| d.metrics)
        .unwrap_or_else(|| query_monitor_metrics_for_hwnd(menu_hwnd));
    let base = compute_shell_layout_from_metrics(primary_metrics);
    let mb_drift_check = should_check_overlay_hwnd_drift(is_hwnd_visible_live(menu_hwnd), false);
    if monitor_changed(&prev, &base)
        || (mb_drift_check && hwnd_rect_drifted(menu_hwnd, prev.menubar_rect_px()))
    {
        return true;
    }
    let dock_hwnd = runtime.dock_hwnd();
    if dock_hwnd != 0 {
        let prev_dock = runtime.current_dock_layout();
        let active_dock_hmon = runtime.active_dock_monitor();
        if let Some(resolved) = topo.resolve_active_dock_monitor(
            active_dock_hmon,
            runtime.dock_position(),
            runtime.separate_spaces_enabled(),
        ) {
            if active_dock_hmon != 0 && resolved.hmonitor != active_dock_hmon {
                return true;
            }
            let dock_base = compute_shell_layout_from_metrics(resolved.metrics);
            if monitor_changed(&prev_dock, &dock_base) {
                return true;
            }
        }
        let dock_drift_check = should_check_overlay_hwnd_drift(
            is_hwnd_visible_live(dock_hwnd),
            has_pending_dock_reposition_or_dpi_sync(),
        );
        if dock_drift_check && hwnd_rect_drifted(dock_hwnd, prev_dock.dock_rect_px()) {
            return true;
        }
    }
    false
}

/// Synchronizes Rune/winit's cached scale factor for an overlay window when it disagrees with
/// `target_scale`. Must only be called on the UI thread with NO compositor/controller locks held.
pub(crate) fn sync_rune_window_scale(
    label: &str,
    handle: Option<&WindowHandle>,
    hwnd: isize,
    target_scale: f64,
) {
    if hwnd == 0 {
        return;
    }
    let Some(cur) = handle.and_then(WindowHandle::scale) else {
        return;
    };
    if (cur - target_scale).abs() <= 1e-3 {
        return;
    }
    let dpi = (target_scale * 96.0).round() as u32;
    log_info(format!(
        "dpi resync window={label} rune_scale={cur} target_scale={target_scale} dpi={dpi}"
    ));
    if let Err(err) = sync_window_dpi_scale(hwnd, dpi) {
        eprintln!("[shell-app] sync_window_dpi_scale({label}) failed: {err}");
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_live_display_layout(
    mb_state: &mut MenuBarState,
    hwnd: isize,
    rt_ui: &Arc<ShellRuntime>,
    mc_ui: &Arc<Mutex<MenuBarCompositorState>>,
    dc_ui: &Arc<Mutex<DockCompositorState>>,
    pop_ui: &Arc<Mutex<PopoverController>>,
    sp_ui: &Arc<Mutex<SpotlightController>>,
    apps_ui: &Arc<Mutex<AppsLauncherController>>,
    reason: &str,
) {
    if !rt_ui.is_headless {
        rt_ui.sync_remote_rdp_session(shell_win32::query_is_remote_rdp_session());
    }
    let prev_topo = rt_ui.current_monitor_topology();
    let prev_primary = rt_ui.primary_monitor_id();
    let topo = rt_ui.refresh_monitor_topology(enumerate_all_monitor_metrics());
    let primary_hmon = rt_ui.primary_monitor_id();
    if primary_hmon != 0 && mb_state.monitor_id != primary_hmon {
        mb_state.monitor_id = primary_hmon;
    }
    if primary_hmon != 0
        && primary_hmon != prev_primary
        && let Ok(mut mc) = mc_ui.lock()
    {
        mc.sync_primary_monitor_id_and_capture_regions(primary_hmon);
    }
    let topo_changed = prev_topo.monitors() != topo.monitors();
    let sec_mismatch = crate::multi_monitor::secondary_menubar_count_mismatch(
        &topo,
        rt_ui.secondary_menubar_count(),
    );
    if (topo_changed || (sec_mismatch && !rt_ui.has_pending_multi_monitor_reconcile()))
        && !rt_ui.has_due_multi_monitor_reconcile(crate::watchdog::monotonic_now_ms())
    {
        rt_ui.schedule_multi_monitor_reconcile();
    }
    if topo_changed {
        shell_win32::log_event(
            "display_topology",
            format!(
                "reason={reason} prev={} next={} primary=0x{prev_primary:x}->0x{primary_hmon:x} sec_mb={}",
                prev_topo.monitors().len(),
                topo.monitors().len(),
                rt_ui.secondary_menubar_count()
            ),
        );
        rt_ui.request_workarea_setup_for_topology_if_changed(None);
    }
    let dock_pos = rt_ui.dock_position();
    let separate_spaces = rt_ui.separate_spaces_enabled();

    let prev_layout = rt_ui.current_layout();
    let (cur_apps, cur_dock_cfg) = {
        let guard = rt_ui.dock_entries.read().unwrap_or_else(|e| e.into_inner());
        (guard.len(), rt_ui.current_dock_layout_config(&guard))
    };
    let new_metrics = topo
        .primary()
        .map(|d| d.metrics)
        .unwrap_or_else(|| query_monitor_metrics_for_hwnd(hwnd));
    let base_layout = compute_shell_layout_from_metrics(new_metrics);
    let mon_changed = monitor_changed(&prev_layout, &base_layout);
    let new_layout = if mon_changed {
        base_layout.with_dock_layout_config(cur_apps, cur_dock_cfg)
    } else {
        prev_layout
    };
    let mb_drift_check = should_check_overlay_hwnd_drift(is_hwnd_visible_live(hwnd), false);
    let menubar_drift = mb_drift_check && hwnd_rect_drifted(hwnd, new_layout.menubar_rect_px());

    let cur_dock_hmon = rt_ui.active_dock_monitor();
    let resolved_dock_desc = topo.resolve_active_dock_monitor(cur_dock_hmon, dock_pos, separate_spaces);
    let next_dock_hmon = resolved_dock_desc.map_or(cur_dock_hmon, |d| d.hmonitor);
    let target_dock_metrics = resolved_dock_desc.map_or(new_metrics, |d| d.metrics);
    let prev_dock_layout = rt_ui.current_dock_layout();
    let next_dock_layout = compute_monitor_shell_layout(target_dock_metrics, cur_apps, cur_dock_cfg);
    let dock_monitor_switched = next_dock_hmon != cur_dock_hmon && next_dock_hmon != 0;
    let dock_mon_changed =
        dock_monitor_switched || monitor_changed(&prev_dock_layout, &next_dock_layout);
    let dock_hwnd = rt_ui.dock_hwnd();
    let dock_drift_check = dock_hwnd != 0
        && should_check_overlay_hwnd_drift(
            is_hwnd_visible_live(dock_hwnd),
            has_pending_dock_reposition_or_dpi_sync(),
        );
    let dock_drift =
        dock_drift_check && hwnd_rect_drifted(dock_hwnd, next_dock_layout.dock_rect_px());

    if !mon_changed && !menubar_drift && !dock_mon_changed && !dock_drift {
        return;
    }

    if mon_changed {
        rt_ui.update_layout(new_layout);
        rt_ui.request_workarea_setup_for_topology_if_changed(None);
    }

    if (mon_changed || menubar_drift)
        && let Some(ctrl_arc) = crate::widgets::resolve_widgets_controller(rt_ui)
        && let Ok(mut ctrl) = ctrl_arc.try_lock()
    {
        let dw_scale = (new_layout.scale as f32).max(0.5);
        let dw_work_area = [
            0.0,
            0.0,
            (new_layout.monitor_size_px.0 as f32 / dw_scale).max(800.0),
            (new_layout.monitor_size_px.1 as f32 / dw_scale).max(600.0),
        ];
        ctrl.on_display_layout_changed(dw_work_area, new_layout.monitor_origin, dw_scale);
    }

    if dock_mon_changed || dock_drift {
        publish_live_dock_monitor_width_dip(next_dock_layout.monitor_width_dip());
        rt_ui.update_active_dock_layout(next_dock_hmon, next_dock_layout);
    }

    mb_state.window_width_dip = new_layout.menubar_size_dip.0;
    let relayout_seq = rt_ui.record_display_relayout_run();
    shell_win32::log_event(
        "display_relayout",
        format!(
            "seq={relayout_seq} reason={reason} mon_changed={mon_changed} menubar_drift={menubar_drift} dock_mon_changed={dock_mon_changed} dock_drift={dock_drift} dpi={} scale={} monitor_phys={:?} bar_px={:?} dock_px={:?}",
            new_metrics.dpi,
            new_metrics.scale,
            new_metrics.size_phys,
            new_layout.menubar_size_px,
            next_dock_layout.dock_size_px
        ),
    );
    // Defer both MenuBar and Dock `SetWindowPos` + `sync_window_dpi_scale` to top-level
    // `WM_APP_STATE_UPDATED` ticks outside all Rune borrows and compositor Mutexes.
    if (mon_changed || menubar_drift)
        && let Ok(mut mc) = mc_ui.lock()
    {
        mc.enqueue_reconfigure_layout(new_layout);
    }
    if dock_mon_changed || dock_drift {
        let post_action = if dock_monitor_switched {
            Some(PendingDockPostAction::SnapHidden {
                remain_hidden: rt_ui.dock_auto_hide_enabled.load(Ordering::Acquire),
            })
        } else {
            None
        };
        enqueue_dock_reposition(
            PendingDockReposition {
                layout: next_dock_layout,
                preserve_zorder: true,
                post_action,
            },
            Some(dc_ui),
            rt_ui,
        );
    }
    if mon_changed || dock_mon_changed {
        close_and_resync_transient_overlays(
            rt_ui,
            pop_ui,
            sp_ui,
            apps_ui,
            new_layout.scale,
            next_dock_layout.scale,
            mon_changed || dock_monitor_switched,
        );
    }
}

fn close_and_resync_transient_overlays(
    rt_ui: &Arc<ShellRuntime>,
    pop_ui: &Arc<Mutex<PopoverController>>,
    sp_ui: &Arc<Mutex<SpotlightController>>,
    apps_ui: &Arc<Mutex<AppsLauncherController>>,
    primary_scale: f64,
    dock_scale: f64,
    schedule_reconcile: bool,
) {
    if let Ok(mut pop) = pop_ui.lock() {
        pop.close(rt_ui);
    }
    SpotlightController::close_arc(sp_ui, rt_ui);
    if let Ok(mut apps) = apps_ui.lock() {
        apps.close(rt_ui);
    }
    let pop_sync = pop_ui.lock().ok().map(|pop| pop.window_handle_and_hwnd());
    if let Some((wh, pop_hwnd)) = pop_sync {
        sync_rune_window_scale("popover", wh.as_ref(), pop_hwnd, primary_scale);
    }
    let sp_sync = sp_ui.lock().ok().map(|sp| sp.window_handle_and_hwnd());
    if let Some((wh, sp_hwnd)) = sp_sync {
        sync_rune_window_scale("spotlight", wh.as_ref(), sp_hwnd, primary_scale);
    }
    let apps_sync = apps_ui.lock().ok().map(|a| a.window_handle_and_hwnd());
    if let Some((wh, apps_hwnd)) = apps_sync {
        sync_rune_window_scale("apps_launcher", wh.as_ref(), apps_hwnd, dock_scale);
    }
    if schedule_reconcile {
        rt_ui.schedule_multi_monitor_reconcile();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_hwnd_drift_check_skips_hidden_and_pending_reposition() {
        assert!(!should_check_overlay_hwnd_drift(false, false));
        assert!(!should_check_overlay_hwnd_drift(false, true));
        assert!(!should_check_overlay_hwnd_drift(true, true));
        assert!(should_check_overlay_hwnd_drift(true, false));
    }

    #[test]
    fn topology_drift_refresh_prevents_debounce_starvation_while_reconcile_pending() {
        use shell_win32::{DisplayDescriptor, MonitorMetrics};

        let make = |hmon: isize, is_primary: bool, x: i32| DisplayDescriptor {
            hmonitor: hmon,
            is_primary,
            metrics: MonitorMetrics::from_raw(x, 0, x + 1920, 1080, 96),
        };
        let p = make(0x1005c, true, 0);
        let s = make(0x20001, false, 1920);
        let single = MonitorTopology::from_descriptors(vec![p]);
        let dual = MonitorTopology::from_descriptors(vec![p, s]);

        assert!(topology_drift_requires_layout_refresh(&single, &dual, 0, true));
        assert!(topology_drift_requires_layout_refresh(&dual, &dual, 0, false));
        assert!(!topology_drift_requires_layout_refresh(&dual, &dual, 0, true));
        assert!(!topology_drift_requires_layout_refresh(&dual, &dual, 1, false));
    }
}

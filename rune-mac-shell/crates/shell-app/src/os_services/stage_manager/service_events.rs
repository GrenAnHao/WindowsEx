//! `T4` bus event dispatcher, Frame-0 cover-then-cloak pipeline ("先盖后藏"), 16ms drag-merge
//! sampler, popover dismissal, and Win32 effect executor split from [`super::service`].

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::time::Instant;

use shell_ui::{
    Rect2D, STAGE_FLIGHT_START_GUARD_MS, SidebarEdge, StageEffect, StageManagerConfig,
    StageManagerEngine, StageWindowRecord,
};
use shell_win32::read_apps_use_light_theme;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetWindowRect, IsIconic, IsWindow, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos,
};

use super::bus::{BusEvent, rect_phys_to_dip};
use super::cloak::{
    FlightHandoffPolicy, cloak_window_zero_flicker, pre_warm_incoming_iconic_window,
    reveal_incoming_group_atomically,
};
use super::drag_freeze::{handle_move_size_end, handle_move_size_start};
use super::filter::{
    SingleProbe, probe_single_window, query_extended_or_window_rect,
    query_reliable_desktop_rect_px,
};
use super::flight_launch::launch_routed_flights;
use super::process_watch::is_managed_window_alive;
use super::service::{
    OrchestratorState, now_epoch_ms, rebuild_topology_and_hosts, save_config_to_disk,
    snapshot_own_hwnds, sync_all_windows_initial,
};
use super::service_render::{render_monitor_flight, render_monitor_sidebar};
use super::service_sidebar_input::{
    handle_overlay_click_px, handle_overlay_hover_leave, handle_overlay_hover_move_px,
    handle_overlay_right_click_px, handle_sidebar_drag_end, handle_sidebar_drag_move,
    handle_sidebar_drag_start,
};
use super::sidebar_fan::sync_spring_preset_and_pulse;
use super::topology::{is_minimized_or_sentinel_rect, is_sidebar_occluded};

pub(super) fn handle_bus_event(st: &mut OrchestratorState, ev: BusEvent) {
    let now_ms = now_epoch_ms();
    let external_drag_busy =
        st.drag_visuals.external.is_some() || shell_win32::is_effective_drag_active();
    match ev {
        BusEvent::Shutdown => {}
        BusEvent::ConfigUpdated(cfg) => apply_config_change(st, cfg, now_ms),
        BusEvent::HotkeyToggleStageManager => {
            let mut cfg = st.engine.config.clone();
            cfg.enabled = !cfg.enabled;
            st.handle.config.store(std::sync::Arc::new(cfg.clone()));
            save_config_to_disk(&cfg);
            apply_config_change(st, cfg, now_ms);
        }
        BusEvent::DisplayTopologyChanged => {
            st.is_rdp = super::topology::detect_rdp_or_remote_session();
            rebuild_topology_and_hosts(st);
            if st.engine.config.enabled {
                sync_all_windows_initial(st);
            }
            st.mark_all_monitors_dirty();
        }
        BusEvent::IconTextureReady { app_key, rgba_mip0_128 } => {
            if st.icons.on_icon_ready(&st.gpu, &app_key, rgba_mip0_128) {
                st.mark_all_monitors_dirty();
            }
        }
        BusEvent::WinDestroy(hwnd)
        | BusEvent::WindowClosed(hwnd)
        | BusEvent::ShellWindowDestroyed(hwnd) => {
            if st.engine.is_tracked(hwnd) || st.cloaks.contains(hwnd) {
                purge_window_completely(st, hwnd);
            }
        }
        BusEvent::WinHide(hwnd) | BusEvent::WinCloaked(hwnd) => {
            if let Some(rec) = st.engine.windows.get(&hwnd).cloned()
                && !is_managed_window_alive(
                    HWND(hwnd as *mut c_void),
                    rec.owner_pid,
                    st.cloaks.is_our_dwm_cloak(hwnd),
                )
            {
                purge_window_completely(st, hwnd);
            }
        }
        BusEvent::ProcessTerminated(pid) => {
            st.proc_watch.remove_pid(pid);
            for hwnd in st.engine.hwnds_for_pid(pid) {
                purge_window_completely(st, hwnd);
            }
        }
        BusEvent::WinShow(hwnd) => {
            if shell_win32::is_temporary_peek_wake_or_reminimizing(hwnd) {
                return;
            }
            if !st.screenshot_yielded
                && !shell_win32::is_screenshot_overlay_active_hint()
                && (!external_drag_busy || st.engine.is_tracked(hwnd))
            {
                handle_win_show(st, hwnd);
            }
        }
        BusEvent::WinForeground(hwnd) => {
            if shell_win32::is_temporary_peek_wake_or_reminimizing(hwnd) {
                return;
            }
            if st.screenshot_yielded
                || shell_win32::is_screenshot_overlay_active_hint()
                || external_drag_busy
            {
                return;
            }
            if st.engine.config.enabled
                && !st.engine.is_tracked(hwnd)
                && !st.engine.is_self_mutated(hwnd, now_ms)
            {
                handle_win_show(st, hwnd);
            }
            let eff = st.engine.on_external_foreground(hwnd, now_ms);
            apply_effects(st, eff);
            sync_active_stage_window_rects(st, Some(hwnd));
            st.mark_all_monitors_dirty();
        }
        BusEvent::WinMinimizeStart(hwnd) => {
            if shell_win32::is_temporary_peek_wake_or_reminimizing(hwnd) {
                return;
            }
            st.wgc.freeze_thumbnail(hwnd);
            if st.cloaks.contains(hwnd) {
                return;
            }
            let eff = st.engine.on_minimize_started(hwnd, now_ms);
            apply_effects(st, eff);
            st.mark_all_monitors_dirty();
        }
        BusEvent::WinMoveSizeStart(hwnd) => handle_move_size_start(st, hwnd),
        BusEvent::WinMoveSizeEnd(hwnd) => handle_move_size_end(st, hwnd),
        BusEvent::ActiveWindowGeometryChanged(hwnd) => {
            sync_active_stage_window_rects(st, (hwnd != 0).then_some(hwnd));
        }
        BusEvent::ThemeOrMotionChanged => st.mark_all_monitors_dirty(),
        BusEvent::OverlayYieldChanged {
            screenshot_yielded,
            non_topmost_target_hwnd,
            fullscreen_monitor_rects,
        } => super::service::handle_overlay_yield_changed(
            st,
            screenshot_yielded,
            non_topmost_target_hwnd,
            fullscreen_monitor_rects,
        ),
        other => handle_interaction_bus_event(st, other, now_ms),
    }
}

fn handle_interaction_bus_event(st: &mut OrchestratorState, ev: BusEvent, now_ms: u64) {
    if st.screenshot_yielded
        && !matches!(ev, BusEvent::DockAppClick { .. } | BusEvent::DockStashActiveApp { .. })
    {
        return;
    }
    match ev {
        BusEvent::SidebarWakeHoverEnter { monitor } => {
            prune_dead_windows(st);
            st.wake_expanded.insert(monitor.clone(), true);
            st.wake_collapse_deadline.remove(&monitor);
            st.mark_monitor_dirty(&monitor);
        }
        BusEvent::SidebarScrollWheel { monitor, delta_steps } => {
            if let Some(ws) = st.engine.workspaces.get_mut(&monitor)
                && ws.scroll_sidebar(delta_steps)
            {
                st.hovered_slot.insert(monitor.clone(), None);
                st.mark_monitor_dirty(&monitor);
            }
        }
        BusEvent::OverlayHoverMovePx { monitor, client_px } => {
            handle_overlay_hover_move_px(st, &monitor, client_px);
        }
        BusEvent::OverlayHoverMove { monitor, cursor_dip } => {
            let scale = st
                .topo
                .iter()
                .find(|t| t.device == monitor)
                .map_or(1.0, |t| t.scale.max(0.5));
            handle_overlay_hover_move_px(
                st,
                &monitor,
                ((cursor_dip.0 * scale).round() as i32, (cursor_dip.1 * scale).round() as i32),
            );
        }
        BusEvent::OverlayHoverLeave { monitor } => handle_overlay_hover_leave(st, &monitor),
        BusEvent::OverlayClickPx { monitor, client_px, shift_held } => {
            dismiss_popovers_now(st);
            handle_overlay_click_px(st, &monitor, client_px, shift_held);
        }
        BusEvent::OverlayRightClickPx { monitor, client_px, shift_held } => {
            dismiss_popovers_now(st);
            handle_overlay_right_click_px(st, &monitor, client_px, shift_held);
        }
        BusEvent::OverlayClick { monitor, cursor_dip, shift_held } => {
            dismiss_popovers_now(st);
            let scale = st
                .topo
                .iter()
                .find(|t| t.device == monitor)
                .map_or(1.0, |t| t.scale.max(0.5));
            handle_overlay_click_px(
                st,
                &monitor,
                ((cursor_dip.0 * scale).round() as i32, (cursor_dip.1 * scale).round() as i32),
                shift_held,
            );
        }
        BusEvent::OverlayDragOutMerge { monitor, slot_idx, dist_dip } => {
            let eff = st.engine.drag_sidebar_slot_out(&monitor, slot_idx, dist_dip);
            apply_effects(st, eff);
            st.mark_monitor_dirty(&monitor);
        }
        BusEvent::SidebarDragStart { monitor, slot_idx, client_px, screen_phys } => {
            handle_sidebar_drag_start(st, &monitor, slot_idx, client_px, screen_phys);
        }
        BusEvent::SidebarDragMove { monitor, screen_phys } => {
            handle_sidebar_drag_move(st, &monitor, screen_phys);
        }
        BusEvent::SidebarDragEnd { monitor, screen_phys, cancelled } => {
            handle_sidebar_drag_end(st, &monitor, screen_phys, cancelled);
        }
        BusEvent::OverlayRdpPillClick { monitor } => {
            let cur = st.rdp_peek_revealed.get(&monitor).copied().unwrap_or(false);
            st.rdp_peek_revealed.insert(monitor.clone(), !cur);
            st.mark_monitor_dirty(&monitor);
        }
        BusEvent::SeamDwellTimeout { mon_idx } => {
            if let Some(dev) = st.topo.get(mon_idx).map(|m| m.device.clone()) {
                st.rdp_peek_revealed.insert(dev.clone(), true);
                st.mark_monitor_dirty(&dev);
            }
        }
        BusEvent::ExternalPointerDown { pt_phys } => {
            if !point_in_popover_rect(st.handle.popover_hwnd(), pt_phys) {
                dismiss_popovers_now(st);
            }
        }
        BusEvent::ExternalPointerClick { pt_phys, move_px, .. } => {
            if let Some(dev) = monitor_for_phys_point(st, pt_phys) {
                let eff = st.engine.on_desktop_wallpaper_click(&dev, move_px);
                apply_effects(st, eff);
                st.handle.notify_desktop_revealed();
                st.mark_monitor_dirty(&dev);
            }
        }
        BusEvent::DesktopWallpaperClick { mon_idx, move_px } => {
            if let Some(dev) = st.topo.get(mon_idx).map(|m| m.device.clone()) {
                let eff = st.engine.on_desktop_wallpaper_click(&dev, move_px);
                apply_effects(st, eff);
                st.handle.notify_desktop_revealed();
                st.mark_monitor_dirty(&dev);
            }
        }
        BusEvent::DockAppClick { monitor, app_key, alt_held } => {
            let eff = st.engine.on_dock_app_click(&monitor, &app_key, alt_held);
            apply_effects(st, eff);
            st.mark_monitor_dirty(&monitor);
        }
        BusEvent::DockStashActiveApp { monitor, app_key } => {
            let eff = st.engine.eject_or_stash_active_app(&monitor, &app_key, now_ms);
            apply_effects(st, eff);
            st.mark_monitor_dirty(&monitor);
        }
        _ => {}
    }
}

pub(super) fn register_record_bookkeeping(st: &mut OrchestratorState, rec: &StageWindowRecord) {
    if rec.owner_pid != 0 && !st.engine.windows.contains_key(&rec.hwnd) {
        st.proc_watch.watch_pid(rec.owner_pid, &st.handle.bus);
    }
    if !rec.is_minimized {
        st.cloaks.record_healthy_orig_style(rec.hwnd);
        let h = HWND(rec.hwnd as *mut c_void);
        let rc = query_extended_or_window_rect(h);
        let px = (rc.left, rc.top, rc.right, rc.bottom);
        if !is_minimized_or_sentinel_rect(false, px) {
            st.saved_desk_rect_px.insert(rec.hwnd, px);
        }
    }
}

/// Complete leak-free teardown for dead/closed/cloaked windows across all subsystems.
pub(super) fn purge_window_completely(st: &mut OrchestratorState, hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    let rec_opt = st.engine.windows.get(&hwnd).cloned();
    if rec_opt.is_none() && !st.cloaks.contains(hwnd) {
        return;
    }
    release_window_external_resources(st, hwnd, rec_opt.as_ref());
    let eff = st.engine.remove_window(hwnd);
    apply_effects(st, eff);
    if let Some(rec) = rec_opt {
        st.mark_monitor_dirty(&rec.monitor_device);
    }
    st.mark_all_monitors_dirty();
}

pub(super) fn release_window_external_resources(
    st: &mut OrchestratorState,
    hwnd: isize,
    rec_opt: Option<&StageWindowRecord>,
) {
    st.wgc.remove_window(hwnd);
    if let Some(rec) = rec_opt {
        st.icons.release_ref(&rec.app_key);
        if rec.owner_pid != 0 {
            st.proc_watch.release_pid(rec.owner_pid);
        }
    }
    st.flights.remove_hwnd(hwnd);
    for (_, hwnds, _) in &mut st.pending_cloak_after_frame0 {
        hwnds.retain(|&h| h != hwnd);
    }
    st.pending_cloak_after_frame0.retain(|(_, hwnds, _)| !hwnds.is_empty());
    if st.drag_visuals.external.as_ref().is_some_and(|e| e.hwnd == hwnd) {
        st.drag_visuals.external = None;
        st.last_drag_sample_at = None;
        shell_compositor::set_shell_overlay_topmost_drag_paused(false);
        st.wgc.resume_after_drag(None);
    }
    st.cloaks.remove(hwnd);
    if let Some(ref shm) = st.wal {
        shm.table().unregister_after_reveal(hwnd);
    }
    st.saved_desk_rect_px.remove(&hwnd);
}

/// Nanosecond liveness sweep across all tracked HWNDs using ABA PID validation.
pub(super) fn prune_dead_windows(st: &mut OrchestratorState) {
    st.last_liveness_sweep_at = Instant::now();
    if !st.engine.config.enabled || st.engine.windows.is_empty() {
        return;
    }
    let snapshot: Vec<(isize, u32)> = st
        .engine
        .windows
        .iter()
        .map(|(&h, r)| (h, r.owner_pid))
        .collect();
    for (hwnd, expected_pid) in snapshot {
        let is_our_dwm = st.cloaks.is_our_dwm_cloak(hwnd);
        if !is_managed_window_alive(HWND(hwnd as *mut c_void), expected_pid, is_our_dwm) {
            purge_window_completely(st, hwnd);
        }
    }
    sync_active_stage_window_rects(st, None);
}

pub(super) fn active_stage_rects_from_engine(
    engine: &StageManagerEngine,
    monitor: &str,
) -> Vec<Rect2D> {
    let Some(ws) = engine.workspaces.get(monitor) else {
        return Vec::new();
    };
    let Some(active_id) = ws.active_stage else {
        return Vec::new();
    };
    let Some(g) = ws.groups.get(&active_id) else {
        return Vec::new();
    };
    g.windows
        .iter()
        .filter_map(|h| engine.windows.get(h))
        .filter(|r| !r.is_minimized)
        .map(|r| r.desktop_rect_dip)
        .collect()
}

/// Applies a live geometry update to tracked `hwnd`, returning `Some((monitor_device,
/// newly_occluded))` when `desktop_rect_dip` moved by more than `0.5 DIP` on any edge.
pub(super) fn apply_live_stage_rect_update(
    engine: &mut StageManagerEngine,
    hwnd: isize,
    live_rect_dip: Rect2D,
    work_rect_dip: Rect2D,
    edge: SidebarEdge,
) -> Option<(String, bool)> {
    let mon = {
        let rec = engine.windows.get(&hwnd)?;
        if rec.is_minimized {
            return None;
        }
        let prev = rec.desktop_rect_dip;
        if (prev.left - live_rect_dip.left).abs() <= 0.5
            && (prev.top - live_rect_dip.top).abs() <= 0.5
            && (prev.right - live_rect_dip.right).abs() <= 0.5
            && (prev.bottom - live_rect_dip.bottom).abs() <= 0.5
        {
            return None;
        }
        rec.monitor_device.clone()
    };
    let was_occluded = is_sidebar_occluded(
        &active_stage_rects_from_engine(engine, &mon),
        work_rect_dip,
        edge,
    );
    if let Some(rec) = engine.windows.get_mut(&hwnd) {
        rec.desktop_rect_dip = live_rect_dip;
    }
    let now_occluded = is_sidebar_occluded(
        &active_stage_rects_from_engine(engine, &mon),
        work_rect_dip,
        edge,
    );
    Some((mon, !was_occluded && now_occluded))
}

fn is_cursor_inside_expanded_sidebar(st: &OrchestratorState, monitor: &str) -> bool {
    let Some(rect_px) = st
        .overlays
        .sidebars
        .get(monitor)
        .and_then(|s| s.expanded_screen_rect_phys())
    else {
        return false;
    };
    let mut pt = POINT::default();
    if unsafe { GetCursorPos(&mut pt) }.is_err() {
        return false;
    }
    pt.x >= rect_px.0 && pt.x <= rect_px.2 && pt.y >= rect_px.1 && pt.y <= rect_px.3
}

/// Refreshes active-stage window bounds when programmatic maximize / restore / Snap transitions
/// occur outside a user `MOVESIZEEND` drag, retracting the sidebar immediately upon occlusion.
pub(super) fn sync_active_stage_window_rects(
    st: &mut OrchestratorState,
    target_hwnd: Option<isize>,
) {
    if !st.engine.config.enabled
        || st.drag_visuals.external.is_some()
        || st.drag_visuals.sidebar.is_some()
    {
        return;
    }
    let flying = st.flights.flying_hwnds();
    let mut candidates = Vec::new();
    for m in &st.topo {
        let Some(ws) = st.engine.workspaces.get(&m.device) else {
            continue;
        };
        let Some(active_id) = ws.active_stage else {
            continue;
        };
        let Some(g) = ws.groups.get(&active_id) else {
            continue;
        };
        for &h in &g.windows {
            if flying.contains(&h) || target_hwnd.is_some_and(|t| t != 0 && t != h) {
                continue;
            }
            candidates.push((h, m.scale, m.work_rect_dip, m.edge));
        }
    }
    if candidates.is_empty() {
        return;
    }

    let mut dirty_mons = HashSet::new();
    let mut newly_occluded_mons = HashSet::new();
    for (hwnd, scale, work_rect_dip, edge) in candidates {
        let raw_h = HWND(hwnd as *mut c_void);
        if !unsafe { IsWindow(Some(raw_h)) }.as_bool() || unsafe { IsIconic(raw_h) }.as_bool() {
            continue;
        }
        let rc = query_extended_or_window_rect(raw_h);
        let px = (rc.left, rc.top, rc.right, rc.bottom);
        if is_minimized_or_sentinel_rect(false, px) || (px.2 - px.0) <= 0 || (px.3 - px.1) <= 0 {
            continue;
        }
        let live_dip = rect_phys_to_dip(px.0, px.1, px.2, px.3, scale.max(0.5));
        st.saved_desk_rect_px.insert(hwnd, px);
        if let Some((mon, newly_occluded)) =
            apply_live_stage_rect_update(&mut st.engine, hwnd, live_dip, work_rect_dip, edge)
        {
            dirty_mons.insert(mon.clone());
            if newly_occluded {
                newly_occluded_mons.insert(mon);
            }
        }
    }

    for mon in newly_occluded_mons {
        if !is_cursor_inside_expanded_sidebar(st, &mon) {
            super::service_sidebar_input::clear_monitor_sidebar_hover_state(st, &mon);
        }
    }
    for mon in dirty_mons {
        st.mark_monitor_dirty(&mon);
    }
}

fn dismiss_popovers_now(st: &OrchestratorState) {
    if let Some(cb) = &st.dismiss_popovers {
        cb();
    }
}

fn point_in_popover_rect(pop_hwnd: isize, pt: (i32, i32)) -> bool {
    if pop_hwnd == 0 || !unsafe { IsWindow(Some(HWND(pop_hwnd as *mut c_void))).as_bool() } {
        return false;
    }
    let mut rc = RECT::default();
    if unsafe { GetWindowRect(HWND(pop_hwnd as *mut c_void), &mut rc) }.is_err() {
        return false;
    }
    pt.0 >= rc.left && pt.0 <= rc.right && pt.1 >= rc.top && pt.1 <= rc.bottom
}

pub(super) fn monitor_for_phys_point(st: &OrchestratorState, pt: (i32, i32)) -> Option<String> {
    st.topo
        .iter()
        .find(|m| {
            pt.0 >= m.monitor_rect_phys.0
                && pt.0 < m.monitor_rect_phys.2
                && pt.1 >= m.monitor_rect_phys.1
                && pt.1 < m.monitor_rect_phys.3
        })
        .or_else(|| st.topo.first())
        .map(|m| m.device.clone())
}

pub(super) fn handle_win_show(st: &mut OrchestratorState, hwnd: isize) {
    if !st.engine.config.enabled {
        return;
    }
    let now_ms = now_epoch_ms();
    let was_in_background_sidebar = st
        .engine
        .windows
        .get(&hwnd)
        .and_then(|r| st.engine.workspaces.get(&r.monitor_device))
        .is_some_and(|ws| {
            ws.sidebar_lru.iter().any(|&sid| {
                Some(sid) != ws.active_stage
                    && ws.groups.get(&sid).is_some_and(|g| g.contains_hwnd(hwnd))
            })
        });
    let own = snapshot_own_hwnds(st);
    let cloaked_set: HashSet<isize> = st.cloaks.cloaked_hwnds().into_iter().collect();
    if let SingleProbe::Record(rec) =
        probe_single_window(HWND(hwnd as *mut c_void), &own, &cloaked_set)
    {
        let mon = rec.monitor_device.clone();
        let is_unminimized = !rec.is_minimized;
        register_record_bookkeeping(st, &rec);
        let eff = st.engine.upsert_window(rec);
        apply_effects(st, eff);

        // If a background window was externally restored onto the visible desktop (e.g., via tray
        // icon or hotkey without firing `EVENT_SYSTEM_FOREGROUND`), promote its group cleanly so
        // desktop visibility and FSM state never desynchronize.
        let uncloaked_or_min_fallback =
            !st.cloaks.contains(hwnd) || st.cloaks.is_minimized_fallback(hwnd);
        if was_in_background_sidebar
            && is_unminimized
            && uncloaked_or_min_fallback
            && !st.engine.is_self_mutated(hwnd, now_ms)
            && !st.flights.flying_hwnds().contains(&hwnd)
        {
            let fg_eff = st.engine.on_external_foreground(hwnd, now_ms);
            apply_effects(st, fg_eff);
        }
        st.mark_monitor_dirty(&mon);
    }
}

fn apply_config_change(st: &mut OrchestratorState, new_cfg: StageManagerConfig, now_ms: u64) {
    let was_enabled = st.engine.config.enabled;
    let prev_preset = st.engine.config.spring_preset;
    st.handle.bus.set_stage_enabled(new_cfg.enabled);
    let force_changed =
        st.engine.config.force_left_on_all_monitors != new_cfg.force_left_on_all_monitors;
    let live_eff = st.engine.apply_config_update(new_cfg.clone(), now_ms);
    if !new_cfg.anim_mode.expand_on_hover() {
        for anim in st.anim_states.values_mut() {
            anim.hovered_hwnd = None;
            for f in &mut anim.fan_springs {
                f.set_target_with_deadzone(0.0, 0.001);
            }
        }
    }
    if prev_preset != new_cfg.spring_preset {
        sync_spring_preset_and_pulse(st, new_cfg.spring_preset, true);
    }

    if force_changed {
        rebuild_topology_and_hosts(st);
    } else {
        super::service::publish_seams_to_bus(st);
    }

    if !was_enabled && new_cfg.enabled {
        sync_all_windows_initial(st);
        let eff = st.engine.enable_all();
        apply_effects(st, eff);
    } else if was_enabled && !new_cfg.enabled {
        st.drag_visuals.external = None;
        st.last_drag_sample_at = None;
        st.wgc_resume_after = None;
        st.pending_post_drag_wgc_hwnd = None;
        shell_compositor::set_shell_overlay_topmost_drag_paused(false);
        st.handle.bus.set_wgc_drag_paused(false);
        let eff = st.engine.disable_all();
        apply_effects(st, eff);
        if st.overlays.hide_all() {
            st.gpu.commit_dcomp();
        }
        st.wgc.close_all();
    } else {
        apply_effects(st, live_eff);
    }
    st.mark_all_monitors_dirty();
}

pub(super) fn cloak_and_freeze_if_minimized(st: &mut OrchestratorState, hwnd: isize) -> bool {
    let cloaked = cloak_window_zero_flicker(hwnd, &mut st.cloaks, st.wal.as_ref());
    if cloaked {
        if st.cloaks.is_minimized_fallback(hwnd) {
            st.wgc.freeze_thumbnail(hwnd);
        } else {
            st.wgc.mark_post_cloak_verify(hwnd);
        }
    }
    cloaked
}

pub(super) fn apply_effects(st: &mut OrchestratorState, effects: Vec<StageEffect>) {
    let now_ms = now_epoch_ms();
    let reduce_motion = st.effective_reduce_motion();
    let dark = !read_apps_use_light_theme();
    let reduce_transparency = shell_win32::query_system_reduce_transparency();

    for eff in effects {
        match eff {
            StageEffect::MarkSelfMutation(hwnds) => st.engine.mark_self_mutation(&hwnds, now_ms),
            StageEffect::CloakWindowGroup { monitor, hwnds } => {
                st.engine.mark_self_mutation_for(&hwnds, now_ms, 300);
                for h in hwnds {
                    let _ = st.wgc.capture_fresh_before_cloak(&st.gpu, h);
                    let _ = cloak_and_freeze_if_minimized(st, h);
                }
                st.mark_monitor_dirty(&monitor);
            }
            StageEffect::ShowWindowGroup { monitor, hwnds, focus_hwnd } => {
                reveal_incoming_group_atomically(&hwnds, focus_hwnd, &mut st.cloaks, st.wal.as_ref());
                for &h in &hwnds {
                    st.wgc.unfreeze_thumbnail(h);
                }
                st.mark_monitor_dirty(&monitor);
            }
            StageEffect::RestorePreDragBounds { hwnd, rect_dip } => {
                let scale = st.engine.windows.get(&hwnd).map_or(1.0, |r| r.dpi_scale).max(0.5);
                unsafe {
                    let _ = SetWindowPos(
                        HWND(hwnd as *mut c_void),
                        None,
                        (rect_dip.left * scale).round() as i32,
                        (rect_dip.top * scale).round() as i32,
                        (rect_dip.width() * scale).round().max(120.0) as i32,
                        (rect_dip.height() * scale).round().max(80.0) as i32,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
            StageEffect::RefreshMonitorDpi { monitor, .. } => st.mark_monitor_dirty(&monitor),
            StageEffect::BeginFlightTransition {
                monitor,
                incoming_slot,
                incoming_hwnds,
                outgoing_hwnds,
            } => {
                execute_begin_flight(
                    st,
                    &monitor,
                    incoming_slot,
                    &incoming_hwnds,
                    &outgoing_hwnds,
                    now_ms,
                    reduce_motion,
                    dark,
                    reduce_transparency,
                );
            }
        }
    }
    super::service_render::publish_sidebar_app_keys(st);
}

#[allow(clippy::too_many_arguments)]
fn execute_begin_flight(
    st: &mut OrchestratorState,
    monitor: &str,
    incoming_slot: Option<usize>,
    incoming_hwnds: &[isize],
    outgoing_hwnds: &[isize],
    now_ms: u64,
    reduce_motion: bool,
    dark: bool,
    reduce_transparency: bool,
) {
    let mut all_flight = incoming_hwnds.to_vec();
    all_flight.extend_from_slice(outgoing_hwnds);
    st.engine.mark_transition_started(monitor, now_ms);
    st.engine
        .mark_self_mutation_for(&all_flight, now_ms, STAGE_FLIGHT_START_GUARD_MS);

    let mut policies = HashMap::new();
    for &h in incoming_hwnds {
        st.wgc.unfreeze_thumbnail(h);
        let p = pre_warm_incoming_iconic_window(h, &mut st.cloaks, st.wal.as_ref());
        policies.insert(h, p);
    }
    for &h in outgoing_hwnds {
        let rc = query_extended_or_window_rect(HWND(h as *mut c_void));
        let px = (rc.left, rc.top, rc.right, rc.bottom);
        if !is_minimized_or_sentinel_rect(false, px) {
            st.saved_desk_rect_px.insert(h, px);
        }
        let _ = st.wgc.capture_fresh_before_cloak(&st.gpu, h);
    }

    launch_flight_pair(st, monitor, incoming_slot, incoming_hwnds, outgoing_hwnds, &policies, reduce_motion);
    if !outgoing_hwnds.is_empty() {
        st.pending_cloak_after_frame0
            .push((monitor.to_string(), outgoing_hwnds.to_vec(), Instant::now()));
    }

    // Cover-then-cloak (先盖后藏): paint Frame 0 on StageFlightCanvasWindow & hide sidebar slot NOW.
    if let Some(m) = st.topo.iter().find(|t| t.device == monitor).cloned() {
        let anchors = st.handle.shell_anchors();
        let u1 = render_monitor_flight(
            st,
            &m,
            dark,
            reduce_transparency,
            std::sync::Arc::clone(&anchors),
        );
        let u2 = render_monitor_sidebar(st, &m, dark, reduce_transparency, anchors);
        if u1 || u2 {
            st.gpu.commit_dcomp();
        }
    }
    if reduce_motion {
        for &h in outgoing_hwnds {
            let _ = cloak_and_freeze_if_minimized(st, h);
        }
        st.pending_cloak_after_frame0.retain(|(m, _, _)| m != monitor);
    }
    st.mark_monitor_dirty(monitor);
}

fn build_flight_cards(
    st: &OrchestratorState,
    topo: &super::topology::MonitorStageTopology,
    hwnds: &[isize],
) -> Vec<shell_ui::StageCardInput> {
    let mon_left = topo.monitor_rect_dip.left;
    let mon_top = topo.monitor_rect_dip.top;
    hwnds
        .iter()
        .filter_map(|&h| {
            let rec = st.engine.windows.get(&h)?;
            let fallback = st
                .saved_desk_rect_px
                .get(&h)
                .copied()
                .or_else(|| st.cloaks.saved_normal_rect_px(h));
            let (l, t, r, b) = query_reliable_desktop_rect_px(HWND(h as *mut c_void), fallback);
            let abs_dip = rect_phys_to_dip(l, t, r, b, rec.dpi_scale.max(0.5));
            let local_dip = Rect2D::from_xywh(
                abs_dip.left - mon_left,
                abs_dip.top - mon_top,
                abs_dip.width().max(32.0),
                abs_dip.height().max(32.0),
            );
            Some(shell_ui::StageCardInput { hwnd: h, desktop_rect_dip: local_dip })
        })
        .collect()
}

fn launch_flight_pair(
    st: &mut OrchestratorState,
    monitor: &str,
    incoming_slot: Option<usize>,
    incoming_hwnds: &[isize],
    outgoing_hwnds: &[isize],
    policies: &HashMap<isize, FlightHandoffPolicy>,
    reduce_motion: bool,
) {
    let Some(topo) = st.topo.iter().find(|t| t.device == monitor).cloned() else {
        return;
    };
    launch_routed_flights(
        st,
        monitor,
        &topo,
        incoming_slot,
        incoming_hwnds,
        outgoing_hwnds,
        policies,
        build_flight_cards,
        reduce_motion,
    );
}

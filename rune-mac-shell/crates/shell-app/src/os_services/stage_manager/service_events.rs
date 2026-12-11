//! `T4` bus event dispatcher, Frame-0 cover-then-cloak pipeline ("先盖后藏"), 16ms drag-merge
//! sampler, popover dismissal, and Win32 effect executor split from [`super::service`].

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::time::Instant;

use shell_ui::{
    Rect2D, STAGE_FLIGHT_START_GUARD_MS, STAGE_SIDEBAR_DRAG_MAGNET_Y_DIP,
    STAGE_SIDEBAR_DRAG_TO_DESKTOP_DIST_DIP, STAGE_SPRING_TARGET_DEADZONE_PX, SidebarEdge,
    StageEffect, StageManagerConfig, StageWindowRecord, hit_test_sidebar_fan_px,
    hit_test_sidebar_slot_px,
};
use shell_win32::{query_system_reduce_motion, read_apps_use_light_theme};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsWindow, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos};

use super::bus::{BusEvent, rect_phys_to_dip};
use super::cloak::{
    FlightHandoffPolicy, cloak_window_zero_flicker, pre_warm_incoming_iconic_window,
    reveal_incoming_group_atomically,
};
use super::drag_freeze::{handle_move_size_end, handle_move_size_start};
use super::drag_overlay::SidebarDragSession;
use super::filter::{
    SingleProbe, probe_single_window, query_extended_or_window_rect,
    query_reliable_desktop_rect_px,
};
use super::process_watch::is_managed_window_alive;
use super::service::{
    OrchestratorState, now_epoch_ms, rebuild_topology_and_hosts, save_config_to_disk,
    snapshot_own_hwnds, sync_all_windows_initial,
};
use super::service_render::{
    build_layout_hint_for_monitor, render_monitor_flight, render_monitor_sidebar,
    sidebar_local_slots_for_monitor,
};
use super::sidebar_fan::{launch_routed_flights, sync_spring_preset_and_pulse};
use super::topology::is_minimized_or_sentinel_rect;

pub(super) fn handle_bus_event(st: &mut OrchestratorState, ev: BusEvent) {
    let now_ms = now_epoch_ms();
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
        BusEvent::WinShow(hwnd) if !st.screenshot_yielded => handle_win_show(st, hwnd),
        BusEvent::WinForeground(hwnd) => {
            if st.screenshot_yielded {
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
            st.mark_all_monitors_dirty();
        }
        BusEvent::WinMinimizeStart(hwnd) => {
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
            if !point_in_popover_rect(st.handle.shell_anchors()[2], pt_phys) {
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

fn release_window_external_resources(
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
    let own = snapshot_own_hwnds(st);
    let cloaked_set: HashSet<isize> = st.cloaks.cloaked_hwnds().into_iter().collect();
    if let SingleProbe::Record(rec) =
        probe_single_window(HWND(hwnd as *mut c_void), &own, &cloaked_set)
    {
        let mon = rec.monitor_device.clone();
        register_record_bookkeeping(st, &rec);
        let eff = st.engine.upsert_window(rec);
        apply_effects(st, eff);
        st.mark_monitor_dirty(&mon);
    }
}

fn handle_overlay_hover_move_px(st: &mut OrchestratorState, monitor: &str, client_px: (i32, i32)) {
    if st.drag_visuals.external.is_none()
        && st.last_liveness_sweep_at.elapsed() >= std::time::Duration::from_millis(250)
    {
        prune_dead_windows(st);
    }
    st.wake_collapse_deadline.remove(monitor);
    let Some(m) = st.topo.iter().find(|t| t.device == monitor).cloned() else {
        return;
    };
    let scale = m.scale.max(0.5);
    let cur = st.hovered_slot.get(monitor).copied().flatten();
    let prev_hwnd = st.anim_states.get(monitor).and_then(|a| a.hovered_hwnd);
    let expand_on_hover = st.engine.config.anim_mode.expand_on_hover();
    let (next, next_hwnd) = match st.anim_states.get(monitor).filter(|a| !a.hit_slots_px.is_empty()) {
        Some(anim) => match hit_test_sidebar_fan_px(
            &anim.hit_slots_px,
            cur,
            client_px.0,
            client_px.1,
            expand_on_hover,
            scale,
        ) {
            Some((slot, hw)) => (Some(slot), hw),
            None => (None, None),
        },
        None => {
            let slots_px: Vec<(i32, i32, i32, i32)> = sidebar_local_slots_for_monitor(st, monitor)
                .into_iter()
                .map(|s| {
                    (
                        (s.left * scale).round() as i32,
                        (s.top * scale).round() as i32,
                        (s.right * scale).round() as i32,
                        (s.bottom * scale).round() as i32,
                    )
                })
                .collect();
            (hit_test_sidebar_slot_px(&slots_px, cur, client_px.0, client_px.1, m.edge, scale), None)
        }
    };
    if next != cur || next_hwnd != prev_hwnd {
        st.hovered_slot.insert(monitor.to_string(), next);
        if let Some(anim) = st.anim_states.get_mut(monitor) {
            anim.hovered_hwnd = next_hwnd;
        }
        if let Some(arr) = st.hover_springs.get_mut(monitor) {
            for (i, sp) in arr.iter_mut().enumerate() {
                sp.set_target_with_deadzone(
                    if next == Some(i) { 1.0 } else { 0.0 },
                    STAGE_SPRING_TARGET_DEADZONE_PX,
                );
            }
        }
        st.mark_monitor_dirty(monitor);
    }
}

fn handle_overlay_hover_leave(st: &mut OrchestratorState, monitor: &str) {
    st.hovered_slot.insert(monitor.to_string(), None);
    if let Some(anim) = st.anim_states.get_mut(monitor) {
        anim.hovered_hwnd = None;
        for sp in anim.pick_springs.values_mut() {
            sp.set_target_with_deadzone(0.0, 0.001);
        }
    }
    if let Some(arr) = st.hover_springs.get_mut(monitor) {
        for sp in arr.iter_mut() {
            sp.set_target_with_deadzone(0.0, STAGE_SPRING_TARGET_DEADZONE_PX);
        }
    }
    st.rdp_peek_revealed.insert(monitor.to_string(), false);
    if st.wake_expanded.get(monitor).copied().unwrap_or(false)
        || !st.engine.config.show_recent_apps_sidebar
    {
        st.wake_collapse_deadline
            .insert(monitor.to_string(), Instant::now() + std::time::Duration::from_millis(260));
    }
    st.mark_monitor_dirty(monitor);
}

fn resolve_sidebar_hit_px(
    st: &OrchestratorState,
    monitor: &str,
    client_px: (i32, i32),
) -> Option<(usize, Option<isize>, bool)> {
    let m = st.topo.iter().find(|t| t.device == monitor)?;
    let scale = m.scale.max(0.5);
    let cur = st.hovered_slot.get(monitor).copied().flatten();
    let expand_on_hover = st.engine.config.anim_mode.expand_on_hover();
    if let Some(anim) = st.anim_states.get(monitor).filter(|a| !a.hit_slots_px.is_empty()) {
        let (slot, hwnd) = hit_test_sidebar_fan_px(
            &anim.hit_slots_px,
            cur,
            client_px.0,
            client_px.1,
            expand_on_hover,
            scale,
        )?;
        let fan_active = anim.hit_slots_px.get(slot).is_some_and(|s| s.is_fan_active);
        return Some((slot, hwnd, fan_active));
    }
    let slots_px: Vec<(i32, i32, i32, i32)> = sidebar_local_slots_for_monitor(st, monitor)
        .into_iter()
        .map(|s| {
            (
                (s.left * scale).round() as i32,
                (s.top * scale).round() as i32,
                (s.right * scale).round() as i32,
                (s.bottom * scale).round() as i32,
            )
        })
        .collect();
    let slot = hit_test_sidebar_slot_px(&slots_px, cur, client_px.0, client_px.1, m.edge, scale)?;
    Some((slot, None, false))
}

fn handle_overlay_click_px(
    st: &mut OrchestratorState,
    monitor: &str,
    client_px: (i32, i32),
    shift_held: bool,
) {
    let Some((slot_idx, picked_hwnd, is_fan_active)) =
        resolve_sidebar_hit_px(st, monitor, client_px)
    else {
        return;
    };
    let dead_snap: HashMap<isize, bool> = st
        .engine
        .windows
        .keys()
        .map(|&h| (h, st.cloaks.is_our_dwm_cloak(h)))
        .collect();
    let (dead, eff) = if st.engine.config.anim_mode.expand_on_hover()
        && is_fan_active
        && let Some(target_hwnd) = picked_hwnd
    {
        st.engine.activate_single_window_from_stage_checked(
            monitor,
            slot_idx,
            target_hwnd,
            shift_held,
            |h, pid| {
                let our_dwm = dead_snap.get(&h).copied().unwrap_or(false);
                is_managed_window_alive(HWND(h as *mut c_void), pid, our_dwm)
            },
        )
    } else {
        st.engine.activate_stage_on_monitor_checked(monitor, slot_idx, shift_held, |h, pid| {
            let our_dwm = dead_snap.get(&h).copied().unwrap_or(false);
            is_managed_window_alive(HWND(h as *mut c_void), pid, our_dwm)
        })
    };
    for d in dead {
        release_window_external_resources(st, d, None);
    }
    apply_effects(st, eff);
    st.mark_monitor_dirty(monitor);
}

fn handle_overlay_right_click_px(
    st: &mut OrchestratorState,
    monitor: &str,
    client_px: (i32, i32),
    shift_held: bool,
) {
    let Some((slot_idx, _, _)) = resolve_sidebar_hit_px(st, monitor, client_px) else {
        return;
    };
    let dead_snap: HashMap<isize, bool> = st
        .engine
        .windows
        .keys()
        .map(|&h| (h, st.cloaks.is_our_dwm_cloak(h)))
        .collect();
    let (dead, eff) =
        st.engine.activate_stage_on_monitor_checked(monitor, slot_idx, shift_held, |h, pid| {
            let our_dwm = dead_snap.get(&h).copied().unwrap_or(false);
            is_managed_window_alive(HWND(h as *mut c_void), pid, our_dwm)
        });
    for d in dead {
        release_window_external_resources(st, d, None);
    }
    apply_effects(st, eff);
    st.mark_monitor_dirty(monitor);
}

fn handle_sidebar_drag_start(
    st: &mut OrchestratorState,
    monitor: &str,
    slot_idx: usize,
    client_px: (i32, i32),
    screen_phys: (i32, i32),
) {
    let Some(topo) = st.topo.iter().find(|t| t.device == monitor).cloned() else {
        return;
    };
    let scale = topo.scale.max(0.5);
    let Some((src_sid, group_windows)) = st.engine.workspaces.get(monitor).and_then(|ws| {
        let sid = *ws.visible_sidebar_ids().get(slot_idx)?;
        let hwnds = ws.groups.get(&sid)?.windows.clone();
        Some((sid, hwnds))
    }) else {
        return;
    };
    if group_windows.is_empty() {
        return;
    }

    let picked_single = if st.engine.config.anim_mode.expand_on_hover() && group_windows.len() > 1 {
        resolve_sidebar_hit_px(st, monitor, client_px).and_then(|(hit_s, hw, fan)| {
            if hit_s == slot_idx && fan { hw } else { None }
        })
    } else {
        None
    };
    let win_ids = match picked_single {
        Some(h) => vec![h],
        None => group_windows,
    };
    let primary_id = picked_single.or_else(|| win_ids.last().copied()).unwrap_or(0);
    let ptr_mon_x_dip = (screen_phys.0 - topo.monitor_rect_phys.0) as f32 / scale;
    let ptr_mon_y_dip = (screen_phys.1 - topo.monitor_rect_phys.1) as f32 / scale;
    let snap_opt = st
        .anim_states
        .get(monitor)
        .and_then(|a| a.last_card_poses.get(&primary_id).copied());
    let (init_w_dip, init_h_dip, init_cx, init_cy, init_rot_rad) = match snap_opt {
        Some(sp) => (sp.w, sp.h, sp.mon_cx, sp.mon_cy, sp.rot_rad),
        None => (144.0, 96.0, ptr_mon_x_dip, ptr_mon_y_dip, topo.edge.dir() * 0.26),
    };
    let start_dist = match topo.edge {
        SidebarEdge::Left => ptr_mon_x_dip,
        SidebarEdge::Right => (topo.monitor_rect_dip.width() - ptr_mon_x_dip).max(0.0),
    };
    st.hovered_slot.insert(monitor.to_string(), None);
    if let Some(anim) = st.anim_states.get_mut(monitor) {
        anim.hovered_hwnd = None;
    }
    st.drag_visuals.sidebar = Some(SidebarDragSession {
        monitor: monitor.to_string(),
        src_slot: slot_idx,
        src_sid,
        single_hwnd: picked_single,
        win_ids,
        cur_phys: screen_phys,
        init_w_dip,
        init_h_dip,
        init_rot_rad,
        rel_grab_x: ((ptr_mon_x_dip - init_cx) / init_w_dip.max(1.0)).clamp(-0.48, 0.48),
        rel_grab_y: ((ptr_mon_y_dip - init_cy) / init_h_dip.max(1.0)).clamp(-0.48, 0.48),
        start_dist_from_edge_dip: start_dist,
        detached: true,
        over_desktop: false,
        target_sidebar_slot: None,
        gap_insert_index: None,
    });
    st.mark_monitor_dirty(monitor);
}

fn handle_sidebar_drag_move(st: &mut OrchestratorState, monitor: &str, screen_phys: (i32, i32)) {
    let Some(mut sd) = st.drag_visuals.sidebar.clone() else {
        return;
    };
    let Some(topo) = st.topo.iter().find(|t| t.device == monitor).cloned() else {
        return;
    };
    sd.cur_phys = screen_phys;
    let scale = topo.scale.max(0.5);
    let mon_x_dip = (screen_phys.0 - topo.monitor_rect_phys.0) as f32 / scale;
    let mon_y_dip = (screen_phys.1 - topo.monitor_rect_phys.1) as f32 / scale;
    let mon_w_dip = topo.monitor_rect_dip.width();
    let dist_from_edge = match topo.edge {
        SidebarEdge::Left => mon_x_dip,
        SidebarEdge::Right => (mon_w_dip - mon_x_dip).max(0.0),
    };
    let abs_y_dip = screen_phys.1 as f32 / scale;
    sd.over_desktop = dist_from_edge > STAGE_SIDEBAR_DRAG_TO_DESKTOP_DIST_DIP;
    sd.target_sidebar_slot = None;
    sd.gap_insert_index = None;

    if !sd.over_desktop
        && let Some(hint) = build_layout_hint_for_monitor(st, monitor)
    {
        for (i, r) in hint.slot_rects_dip.iter().enumerate() {
            if i == sd.src_slot {
                continue;
            }
            if (abs_y_dip - r.center_y()).abs() < STAGE_SIDEBAR_DRAG_MAGNET_Y_DIP {
                sd.target_sidebar_slot = Some(i);
                break;
            }
        }
        if sd.target_sidebar_slot.is_none() {
            let mut insert_idx = hint.slot_rects_dip.len();
            for (i, r) in hint.slot_rects_dip.iter().enumerate() {
                if abs_y_dip < r.center_y() {
                    insert_idx = i;
                    break;
                }
            }
            sd.gap_insert_index = Some(insert_idx);
        }
    }
    let _ = mon_y_dip;
    st.drag_visuals.sidebar = Some(sd);
    st.mark_monitor_dirty(monitor);
}

fn handle_sidebar_drag_end(
    st: &mut OrchestratorState,
    monitor: &str,
    _screen_phys: (i32, i32),
    cancelled: bool,
) {
    let Some(sd) = st.drag_visuals.sidebar.take() else {
        return;
    };
    if !cancelled {
        let snaps: Vec<(isize, f32, f32, f32)> = sd
            .win_ids
            .iter()
            .filter_map(|&wid| {
                st.anim_states
                    .get(monitor)
                    .and_then(|a| a.last_card_poses.get(&wid))
                    .map(|p| (wid, p.mon_cx, p.mon_cy, p.w))
            })
            .collect();

        if sd.over_desktop {
            let eff = st
                .engine
                .drag_sidebar_window_out_to_desktop(monitor, sd.src_slot, sd.single_hwnd);
            apply_effects(st, eff);
        } else if let Some(dst_slot) = sd.target_sidebar_slot {
            if let Some(anim) = st.anim_states.get_mut(monitor) {
                for (wid, cx, cy, w) in snaps {
                    anim.pending_drop_visual.insert(wid, (cx, cy, w));
                }
            }
            let eff = st.engine.merge_sidebar_window_into_slot(
                monitor,
                sd.src_slot,
                sd.single_hwnd,
                dst_slot,
            );
            apply_effects(st, eff);
            if let Some(arr) = st.hover_springs.get_mut(monitor)
                && dst_slot < arr.len()
            {
                arr[dst_slot].impulse(4.2);
            }
        } else if let Some(gap_idx) = sd.gap_insert_index {
            if let Some(anim) = st.anim_states.get_mut(monitor) {
                for (wid, cx, cy, w) in snaps {
                    anim.pending_drop_visual.insert(wid, (cx, cy, w));
                }
            }
            if let Some(single_h) = sd.single_hwnd {
                st.engine
                    .split_sidebar_window_to_gap(monitor, sd.src_slot, single_h, gap_idx);
            } else {
                st.engine
                    .reorder_sidebar_slot_to_gap(monitor, sd.src_slot, gap_idx);
            }
        }
    }
    st.mark_monitor_dirty(monitor);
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
    let reduce_motion = query_system_reduce_motion();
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
        let u1 = render_monitor_flight(st, &m, dark, reduce_transparency, anchors);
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

//! Stage Manager sidebar pointer hover, click, drag-reorder/split/merge, and stale-hover
//! self-healing handlers split from [`super::service_events`].

use std::collections::HashMap;
use std::ffi::c_void;
use std::time::{Duration, Instant};

use shell_ui::{
    STAGE_SIDEBAR_DRAG_MAGNET_Y_DIP, STAGE_SIDEBAR_DRAG_TO_DESKTOP_DIST_DIP,
    STAGE_SPRING_TARGET_DEADZONE_PX, SidebarEdge, hit_test_sidebar_fan_px,
    hit_test_sidebar_slot_px,
};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

use super::drag_overlay::SidebarDragSession;
use super::process_watch::is_managed_window_alive;
use super::service::OrchestratorState;
use super::service_events::{apply_effects, prune_dead_windows, release_window_external_resources};
use super::service_render::{build_layout_hint_for_monitor, sidebar_local_slots_for_monitor};

/// Resets hover/wake/fan state on `monitor` when its sidebar hides or shrinks out from under cursor.
pub(super) fn clear_monitor_sidebar_hover_state(st: &mut OrchestratorState, monitor: &str) {
    st.hovered_slot.insert(monitor.to_string(), None);
    st.wake_expanded.insert(monitor.to_string(), false);
    st.wake_collapse_deadline.remove(monitor);
    st.rdp_peek_revealed.insert(monitor.to_string(), false);
    if let Some(anim) = st.anim_states.get_mut(monitor) {
        anim.hovered_hwnd = None;
        for f in &mut anim.fan_springs {
            f.set_target_with_deadzone(0.0, 0.001);
        }
        for sp in anim.pick_springs.values_mut() {
            sp.set_target_with_deadzone(0.0, 0.001);
        }
    }
    if let Some(arr) = st.hover_springs.get_mut(monitor) {
        for sp in arr.iter_mut() {
            sp.set_target_with_deadzone(0.0, STAGE_SPRING_TARGET_DEADZONE_PX);
        }
    }
}

/// Self-heals stale `hovered_slot` states when `SetWindowRgn` shrinks or a slot click/merge empties
/// a slot without Win32 delivering `WM_MOUSELEAVE`, preventing occluded sidebars from sticking open.
pub(super) fn reconcile_stale_sidebar_hover(st: &mut OrchestratorState) {
    if st.drag_visuals.external.is_some() || st.drag_visuals.sidebar.is_some() {
        return;
    }
    let hovered_monitors: Vec<(String, usize)> = st
        .hovered_slot
        .iter()
        .filter_map(|(mon, &slot_opt)| slot_opt.map(|idx| (mon.clone(), idx)))
        .collect();
    if hovered_monitors.is_empty() {
        return;
    }

    let mut pt = POINT::default();
    let has_pt = unsafe { GetCursorPos(&mut pt) }.is_ok();
    for (mon, hov_idx) in hovered_monitors {
        let vis_count = st
            .engine
            .workspaces
            .get(&mon)
            .map_or(0, |ws| ws.visible_sidebar_ids().len());
        if vis_count == 0 {
            clear_monitor_sidebar_hover_state(st, &mon);
            st.mark_monitor_dirty(&mon);
            continue;
        }
        let Some(rect_px) = st
            .overlays
            .sidebars
            .get(&mon)
            .and_then(|s| s.expanded_screen_rect_phys())
        else {
            handle_overlay_hover_leave(st, &mon);
            continue;
        };
        if has_pt {
            let pad = 16;
            let inside = pt.x >= rect_px.0 - pad
                && pt.x <= rect_px.2 + pad
                && pt.y >= rect_px.1 - pad
                && pt.y <= rect_px.3 + pad;
            if !inside {
                handle_overlay_hover_leave(st, &mon);
                continue;
            }
            if hov_idx >= vis_count {
                let client_px = (pt.x - rect_px.0, pt.y - rect_px.1);
                handle_overlay_hover_move_px(st, &mon, client_px);
            }
        } else if hov_idx >= vis_count {
            handle_overlay_hover_leave(st, &mon);
        }
    }
}

pub(super) fn handle_overlay_hover_move_px(
    st: &mut OrchestratorState,
    monitor: &str,
    client_px: (i32, i32),
) {
    if st.drag_visuals.external.is_none()
        && st.last_liveness_sweep_at.elapsed() >= Duration::from_millis(250)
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
    let (next, next_hwnd) =
        match st.anim_states.get(monitor).filter(|a| !a.hit_slots_px.is_empty()) {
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
                let slots_px: Vec<(i32, i32, i32, i32)> =
                    sidebar_local_slots_for_monitor(st, monitor)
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
                (
                    hit_test_sidebar_slot_px(
                        &slots_px,
                        cur,
                        client_px.0,
                        client_px.1,
                        m.edge,
                        scale,
                    ),
                    None,
                )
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

pub(super) fn handle_overlay_hover_leave(st: &mut OrchestratorState, monitor: &str) {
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
            .insert(monitor.to_string(), Instant::now() + Duration::from_millis(260));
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

pub(super) fn handle_overlay_click_px(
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
        st.engine
            .activate_stage_on_monitor_checked(monitor, slot_idx, shift_held, |h, pid| {
                let our_dwm = dead_snap.get(&h).copied().unwrap_or(false);
                is_managed_window_alive(HWND(h as *mut c_void), pid, our_dwm)
            })
    };
    for d in dead {
        release_window_external_resources(st, d, None);
    }
    apply_effects(st, eff);
    reconcile_post_click_hover(st, monitor);
    st.mark_monitor_dirty(monitor);
}

pub(super) fn handle_overlay_right_click_px(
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
        st.engine
            .activate_stage_on_monitor_checked(monitor, slot_idx, shift_held, |h, pid| {
                let our_dwm = dead_snap.get(&h).copied().unwrap_or(false);
                is_managed_window_alive(HWND(h as *mut c_void), pid, our_dwm)
            });
    for d in dead {
        release_window_external_resources(st, d, None);
    }
    apply_effects(st, eff);
    reconcile_post_click_hover(st, monitor);
    st.mark_monitor_dirty(monitor);
}

fn reconcile_post_click_hover(st: &mut OrchestratorState, monitor: &str) {
    let vis_len = st
        .engine
        .workspaces
        .get(monitor)
        .map_or(0, |ws| ws.visible_sidebar_ids().len());
    if vis_len == 0 {
        clear_monitor_sidebar_hover_state(st, monitor);
        return;
    }
    if st
        .hovered_slot
        .get(monitor)
        .copied()
        .flatten()
        .is_some_and(|idx| idx >= vis_len)
    {
        st.hovered_slot
            .insert(monitor.to_string(), Some(vis_len - 1));
    }
    if let Some(anim) = st.anim_states.get_mut(monitor) {
        anim.hovered_hwnd = None;
    }
}

pub(super) fn handle_sidebar_drag_start(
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

    let picked_single =
        if st.engine.config.anim_mode.expand_on_hover() && group_windows.len() > 1 {
            resolve_sidebar_hit_px(st, monitor, client_px)
                .and_then(|(hit_s, hw, fan)| if hit_s == slot_idx && fan { hw } else { None })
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
        None => (
            144.0,
            96.0,
            ptr_mon_x_dip,
            ptr_mon_y_dip,
            topo.edge.dir() * 0.26,
        ),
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

pub(super) fn handle_sidebar_drag_move(
    st: &mut OrchestratorState,
    monitor: &str,
    screen_phys: (i32, i32),
) {
    let Some(mut sd) = st.drag_visuals.sidebar.clone() else {
        return;
    };
    let Some(live_src_slot) = st.engine.workspaces.get(monitor).and_then(|ws| {
        ws.visible_sidebar_ids()
            .into_iter()
            .position(|sid| sid == sd.src_sid)
    }) else {
        st.drag_visuals.sidebar = None;
        st.mark_monitor_dirty(monitor);
        return;
    };
    sd.src_slot = live_src_slot;
    let Some(topo) = st.topo.iter().find(|t| t.device == monitor).cloned() else {
        return;
    };
    sd.cur_phys = screen_phys;
    let scale = topo.scale.max(0.5);
    let mon_x_dip = (screen_phys.0 - topo.monitor_rect_phys.0) as f32 / scale;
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
    st.drag_visuals.sidebar = Some(sd);
    st.mark_monitor_dirty(monitor);
}

pub(super) fn handle_sidebar_drag_end(
    st: &mut OrchestratorState,
    monitor: &str,
    screen_phys: (i32, i32),
    cancelled: bool,
) {
    if !cancelled && st.drag_visuals.sidebar.is_some() {
        handle_sidebar_drag_move(st, monitor, screen_phys);
    }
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

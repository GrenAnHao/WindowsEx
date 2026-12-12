//! Rendering preparation, slot Y spring animation, double-vision suppression (`in_flight_stage_ids`),
//! drag-grouping visual overlays, and Wait-Free Dock lookup publication split from [`super::service`].

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use shell_ui::{
    MonitorStageLayoutHint, Rect2D, STAGE_DOCK_SNAP_BAND_DIP,
    STAGE_GROUP_MAX_VISIBLE_CARDS, STAGE_SIDEBAR_MAX_VISIBLE_GROUPS,
    STAGE_SPRING_TARGET_DEADZONE_PX, SidebarEdge, SidebarWindowBoundsDip, SidebarWindowMode,
    Spring1D, StageBadgeInput, StageCardInput, compute_physical_swapchain_size,
    compute_sidebar_local_slot_rects, compute_sidebar_window_bounds_dip,
    evaluate_flight_frame_physical_with_motion, hit_test_sidebar_slot_px,
};
use shell_win32::{query_system_reduce_transparency, read_apps_use_light_theme};

use super::drag_overlay::push_pill_draw_cmd;
use super::flight_wnd::{StageFlightCanvasWindow, StageFlightRenderInput};
use super::overlay_scene::{
    StageBadgeDrawItem, StageBadgeGroupDrawCmd, StageCardDrawCmd, StageSidebarRenderInput,
};
use super::service::OrchestratorState;
use super::sidebar_fan::{
    append_fan_drag_preview_draws, append_sidebar_gap_divider_pill, build_fan_sidebar_slot_draws,
    expanded_sidebar_bounds_dip,
};
use super::topology::{MonitorStageTopology, compute_rdp_guide_pill_rects, is_sidebar_occluded};
use super::wgc_capture::WgcThrottleTier;

pub(super) const STAGE_SAFE_TOP_DIP: f32 = 34.0;
pub(super) const STAGE_SAFE_BOTTOM_MARGIN_DIP: f32 = 96.0;

pub(super) fn publish_sidebar_app_keys(st: &OrchestratorState) {
    let mut keys = HashSet::new();
    let mut active_keys = HashSet::new();
    let mut hwnd_mon = HashMap::new();
    let managed: HashSet<isize> = if st.engine.config.enabled {
        st.engine.windows.keys().copied().collect()
    } else {
        HashSet::new()
    };
    if st.engine.config.enabled {
        for (&hwnd, rec) in &st.engine.windows {
            hwnd_mon.insert(hwnd, rec.monitor_device.clone());
        }
        for (monitor, ws) in &st.engine.workspaces {
            if let Some(aid) = ws.active_stage
                && let Some(g) = ws.groups.get(&aid)
            {
                for &hwnd in &g.windows {
                    if let Some(rec) = st.engine.windows.get(&hwnd) {
                        active_keys.insert((monitor.clone(), rec.app_key.clone()));
                    }
                }
            }
            for &sid in &ws.sidebar_lru {
                if Some(sid) == ws.active_stage {
                    continue;
                }
                if let Some(group) = ws.groups.get(&sid) {
                    for &hwnd in &group.windows {
                        if let Some(rec) = st.engine.windows.get(&hwnd) {
                            keys.insert((monitor.clone(), rec.app_key.clone()));
                        }
                    }
                }
            }
        }
    }
    st.handle.sidebar_app_keys.store(Arc::new(keys));
    st.handle.active_app_keys.store(Arc::new(active_keys));
    st.handle.managed_hwnds.store(Arc::new(managed));
    st.handle.hwnd_to_monitor.store(Arc::new(hwnd_mon));
}

pub(super) fn build_card_inputs(st: &OrchestratorState, hwnds: &[isize]) -> Vec<StageCardInput> {
    hwnds
        .iter()
        .filter_map(|&h| st.engine.windows.get(&h))
        .map(|rec| StageCardInput {
            hwnd: rec.hwnd,
            desktop_rect_dip: rec.desktop_rect_dip,
        })
        .collect()
}

pub(super) fn build_badge_inputs(st: &mut OrchestratorState, hwnds: &[isize]) -> Vec<StageBadgeInput> {
    hwnds
        .iter()
        .filter_map(|&h| st.engine.windows.get(&h).map(|r| (r.hwnd, r.app_key.clone())))
        .collect::<Vec<_>>()
        .into_iter()
        .map(|(hwnd, app_key)| {
            let slice_idx = st
                .icons
                .resolve_or_enqueue(&st.gpu, &app_key, hwnd, &st._icon_worker);
            StageBadgeInput { app_key, slice_idx }
        })
        .collect()
}

pub(super) fn sync_wgc_tiers(st: &mut OrchestratorState, now: Instant) {
    let mut tiers = HashMap::new();
    let mut full_res_retain = HashSet::new();
    for m in &st.topo {
        let Some(ws) = st.engine.workspaces.get(&m.device) else {
            continue;
        };
        if let Some(active_id) = ws.active_stage
            && let Some(g) = ws.groups.get(&active_id)
        {
            for &h in &g.windows {
                tiers.insert(h, WgcThrottleTier::Frozen);
                full_res_retain.insert(h);
            }
        }
        let hov = st.hovered_slot.get(&m.device).copied().flatten();
        for (slot_idx, sid) in ws.visible_sidebar_ids().into_iter().enumerate() {
            let tier = if hov == Some(slot_idx) {
                WgcThrottleTier::HoveredActive
            } else {
                WgcThrottleTier::VisibleSidebar
            };
            if let Some(g) = ws.groups.get(&sid) {
                for &h in g.windows.iter().rev().take(STAGE_GROUP_MAX_VISIBLE_CARDS) {
                    tiers.insert(h, tier);
                    full_res_retain.insert(h);
                }
            }
        }
    }
    for f in &st.flights.flights {
        tiers.insert(f.hwnd, WgcThrottleTier::HoveredActive);
        full_res_retain.insert(f.hwnd);
    }
    st.wgc
        .sync_desired_windows(&st.gpu, &tiers, &full_res_retain, now);
}

#[inline]
pub(super) fn sidebar_safe_y_bounds_dip(m: &MonitorStageTopology) -> (f32, f32) {
    let mb = m.work_rect_dip.top.max(m.monitor_rect_dip.top + STAGE_SAFE_TOP_DIP);
    let dk = m
        .work_rect_dip
        .bottom
        .min(m.monitor_rect_dip.bottom - STAGE_SAFE_BOTTOM_MARGIN_DIP);
    (mb, dk)
}

pub(super) fn sidebar_bounds_for_monitor_with_count(
    st: &OrchestratorState,
    m: &MonitorStageTopology,
    visible_count: usize,
    occluded: bool,
    wake_open: bool,
) -> SidebarWindowBoundsDip {
    let count = if st.engine.config.enabled { visible_count } else { 0 };
    let auto_hide = (!st.engine.config.show_recent_apps_sidebar || occluded) && !wake_open;
    let (menubar_bottom_dip, dock_top_dip) = sidebar_safe_y_bounds_dip(m);
    compute_sidebar_window_bounds_dip(
        m.monitor_rect_dip,
        menubar_bottom_dip,
        dock_top_dip,
        m.edge,
        count,
        auto_hide,
    )
}

pub(super) fn sidebar_local_slots_for_monitor(st: &OrchestratorState, monitor: &str) -> Vec<Rect2D> {
    let Some(m) = st.topo.iter().find(|t| t.device == monitor) else {
        return Vec::new();
    };
    let count = st
        .engine
        .workspaces
        .get(monitor)
        .map(|ws| ws.visible_sidebar_ids().len())
        .unwrap_or(0);
    if count == 0 {
        return Vec::new();
    }
    let bounds = sidebar_bounds_for_monitor_with_count(st, m, count, false, true);
    if bounds.mode != SidebarWindowMode::Expanded {
        return Vec::new();
    }
    compute_sidebar_local_slot_rects(
        bounds.rect_dip.width(),
        bounds.rect_dip.height(),
        m.edge,
        count,
    )
}

type ScreenRectPx = (i32, i32, i32, i32);

pub(super) fn sidebar_screen_hit_boxes_px(
    st: &OrchestratorState,
    m: &MonitorStageTopology,
) -> (ScreenRectPx, Vec<ScreenRectPx>) {
    let scale = m.scale.max(0.5);
    let band_w_px = (STAGE_DOCK_SNAP_BAND_DIP * scale).round() as i32;
    let band_px = match m.edge {
        SidebarEdge::Left => (
            m.monitor_rect_phys.0,
            m.work_rect_phys.1,
            m.monitor_rect_phys.0 + band_w_px,
            m.work_rect_phys.3,
        ),
        SidebarEdge::Right => (
            m.monitor_rect_phys.2 - band_w_px,
            m.work_rect_phys.1,
            m.monitor_rect_phys.2,
            m.work_rect_phys.3,
        ),
    };
    let count = st
        .engine
        .workspaces
        .get(&m.device)
        .map(|ws| ws.visible_sidebar_ids().len())
        .unwrap_or(0);
    if count == 0 {
        return (band_px, Vec::new());
    }
    let bounds = sidebar_bounds_for_monitor_with_count(st, m, count, false, true);
    let local_slots = compute_sidebar_local_slot_rects(
        bounds.rect_dip.width(),
        bounds.rect_dip.height(),
        m.edge,
        count,
    );
    let origin_x = m.monitor_rect_phys.0 + (bounds.rect_dip.left * scale).round() as i32;
    let origin_y = m.monitor_rect_phys.1 + (bounds.rect_dip.top * scale).round() as i32;
    let slots_px = local_slots
        .into_iter()
        .map(|s| {
            (
                origin_x + (s.left * scale).round() as i32,
                origin_y + (s.top * scale).round() as i32,
                origin_x + (s.right * scale).round() as i32,
                origin_y + (s.bottom * scale).round() as i32,
            )
        })
        .collect();
    (band_px, slots_px)
}

pub(super) fn hit_test_sidebar_screen_px(
    slots_screen_px: &[(i32, i32, i32, i32)],
    pt_screen_px: (i32, i32),
    edge: SidebarEdge,
    dpi_scale: f32,
) -> Option<usize> {
    if slots_screen_px.is_empty() {
        return None;
    }
    hit_test_sidebar_slot_px(
        slots_screen_px,
        None,
        pt_screen_px.0,
        pt_screen_px.1,
        edge,
        dpi_scale,
    )
}

pub(super) fn build_layout_hint_for_monitor(
    st: &OrchestratorState,
    monitor: &str,
) -> Option<MonitorStageLayoutHint> {
    let m = st.topo.iter().find(|t| t.device == monitor)?;
    let count = st
        .engine
        .workspaces
        .get(monitor)
        .map(|ws| ws.visible_sidebar_ids().len())
        .unwrap_or(0);
    let bounds = sidebar_bounds_for_monitor_with_count(st, m, count, false, true);
    let local_slots = sidebar_local_slots_for_monitor(st, monitor);
    let slot_rects_dip = local_slots
        .into_iter()
        .map(|s| {
            Rect2D::from_xywh(
                m.monitor_rect_dip.left + bounds.rect_dip.left + s.left,
                m.monitor_rect_dip.top + bounds.rect_dip.top + s.top,
                s.width(),
                s.height(),
            )
        })
        .collect();
    Some(MonitorStageLayoutHint {
        device: m.device.clone(),
        work_rect_dip: m.work_rect_dip,
        edge: m.edge,
        slot_rects_dip,
    })
}

pub(super) fn any_spring_active(st: &OrchestratorState) -> bool {
    st.hover_springs
        .values()
        .any(|arr| arr.iter().any(|s| !s.is_settled()))
        || st
            .slot_y_springs
            .values()
            .any(|arr| arr.iter().flatten().any(|s| !s.is_settled()))
        || st.slide_springs.values().any(|s| !s.is_settled())
        || st.anim_states.values().any(|a| a.any_active())
}

pub(super) fn tick_springs(st: &mut OrchestratorState, dt: f32, reduce_motion: bool) -> Vec<String> {
    let mut dirty = HashSet::new();
    for (mon, arr) in &mut st.hover_springs {
        for s in arr.iter_mut() {
            if s.tick(dt, reduce_motion) {
                dirty.insert(mon.clone());
            }
        }
    }
    for (mon, arr) in &mut st.slot_y_springs {
        for s in arr.iter_mut().flatten() {
            if s.tick(dt, reduce_motion) {
                dirty.insert(mon.clone());
            }
        }
    }
    for (mon, s) in &mut st.slide_springs {
        if s.tick(dt, reduce_motion) {
            dirty.insert(mon.clone());
        }
    }
    for (mon, anim) in &mut st.anim_states {
        if anim.tick(dt, reduce_motion) {
            dirty.insert(mon.clone());
        }
    }
    dirty.into_iter().collect()
}

pub(super) fn collect_hidden_sidebar_card_hwnds(
    st: &OrchestratorState,
    monitor: &str,
) -> HashSet<isize> {
    let mut hwnds = st.flights.flying_hwnds();
    for (mon, out_list, _) in &st.pending_cloak_after_frame0 {
        if mon == monitor {
            hwnds.extend(out_list.iter().copied());
        }
    }
    if let Some(ref sd) = st.drag_visuals.sidebar
        && sd.detached
        && sd.monitor == monitor
    {
        hwnds.extend(sd.win_ids.iter().copied());
    }
    hwnds
}

pub(super) fn render_all_monitors(st: &mut OrchestratorState) {
    publish_sidebar_app_keys(st);
    if !st.engine.config.enabled {
        let mons: Vec<String> = st.topo.iter().map(|t| t.device.clone()).collect();
        for mon in mons {
            super::service_sidebar_input::clear_monitor_sidebar_hover_state(st, &mon);
        }
        if st.overlays.hide_all() {
            st.gpu.commit_dcomp();
        }
        st.dirty_monitors.clear();
        return;
    }

    let dark = !read_apps_use_light_theme();
    let reduce_transparency = query_system_reduce_transparency();
    let shell_anchors = st.handle.shell_anchors();
    let dirty_set = std::mem::take(&mut st.dirty_monitors);
    let topo_list = st.topo.clone();
    let in_external_drag = st.drag_visuals.external.is_some();
    let mut any_gpu_updated = false;

    for m in topo_list {
        let has_flights = st.flights.is_animating_monitor(&m.device);
        let flight_vis = st
            .overlays
            .flights
            .get(&m.device)
            .is_some_and(StageFlightCanvasWindow::is_visible);
        let sidebar_drag_active = st
            .drag_visuals
            .sidebar
            .as_ref()
            .is_some_and(|s| s.monitor == m.device && s.detached);
        if in_external_drag
            && !has_flights
            && flight_vis
            && let Some(fw) = st.overlays.flights.get_mut(&m.device)
            && fw.hide()
        {
            any_gpu_updated = true;
        }
        if !dirty_set.contains(&m.device)
            && !has_flights
            && (!flight_vis || in_external_drag)
            && !sidebar_drag_active
        {
            continue;
        }

        if render_monitor_sidebar(
            st,
            &m,
            dark,
            reduce_transparency,
            Arc::clone(&shell_anchors),
        ) {
            any_gpu_updated = true;
        }
        if (!in_external_drag || has_flights)
            && render_monitor_flight(
                st,
                &m,
                dark,
                reduce_transparency,
                Arc::clone(&shell_anchors),
            )
        {
            any_gpu_updated = true;
        }
    }

    if any_gpu_updated {
        st.gpu.commit_dcomp();
    }
}

pub(super) fn render_monitor_sidebar(
    st: &mut OrchestratorState,
    m: &MonitorStageTopology,
    dark: bool,
    reduce_transparency: bool,
    shell_anchors: Arc<Vec<isize>>,
) -> bool {
    if !st.screenshot_yielded && st.fullscreen_monitor_rects.contains(&m.monitor_rect_phys) {
        super::service_sidebar_input::clear_monitor_sidebar_hover_state(st, &m.device);
        if let Some(sidebar) = st.overlays.sidebars.get_mut(&m.device) {
            sidebar.hide();
        }
        return false;
    }
    let vis_ids = st
        .engine
        .workspaces
        .get(&m.device)
        .map(|ws| ws.visible_sidebar_ids())
        .unwrap_or_default();
    let (in_external_drag, occluded, drag_force_open, ext_target_slot) =
        match st.drag_visuals.external.as_ref() {
            Some(ext) => (
                true,
                ext.frozen_occluded.get(&m.device).copied().unwrap_or(false),
                ext.monitor == m.device && ext.in_snap_band,
                ext.target_slot,
            ),
            None => (
                false,
                is_sidebar_occluded(&active_stage_rects(st, &m.device), m.work_rect_dip, m.edge),
                false,
                None,
            ),
        };
    let wake_open = drag_force_open
        || st.wake_expanded.get(&m.device).copied().unwrap_or(false)
        || st.hovered_slot.get(&m.device).copied().flatten().is_some();
    let bounds =
        expanded_sidebar_bounds_dip(st, m, &vis_ids, occluded, wake_open, in_external_drag);

    if bounds.mode == SidebarWindowMode::Hidden {
        super::service_sidebar_input::clear_monitor_sidebar_hover_state(st, &m.device);
        if let Some(sidebar) = st.overlays.sidebars.get_mut(&m.device) {
            sidebar.hide();
        }
        return false;
    }

    let origin_phys = (
        m.monitor_rect_phys.0 + (bounds.rect_dip.left * m.scale).round() as i32,
        m.monitor_rect_phys.1 + (bounds.rect_dip.top * m.scale).round() as i32,
    );
    let size_phys = compute_physical_swapchain_size(
        bounds.rect_dip.width(),
        bounds.rect_dip.height(),
        m.scale,
    );
    let view_dip = (bounds.rect_dip.width(), bounds.rect_dip.height());
    let hovered_slot = st.hovered_slot.get(&m.device).copied().flatten();

    if bounds.mode == SidebarWindowMode::WakeStrip {
        let local_box = Rect2D::from_xywh(0.0, 0.0, view_dip.0, view_dip.1);
        let (wake_pill, _) = compute_rdp_guide_pill_rects(local_box, m.edge);
        let input = StageSidebarRenderInput {
            mode: SidebarWindowMode::WakeStrip,
            origin_phys,
            size_phys,
            view_dip,
            edge: m.edge,
            hovered_slot: None,
            dpi_scale: m.scale,
            local_slot_rects_dip: Vec::new(),
            rgn_rects_dip: Vec::new(),
            hit_slots_px: Vec::new(),
            expand_on_hover: false,
            wake_pill_local_dip: Some(wake_pill),
            solid_pills: Vec::new(),
            cards: Vec::new(),
            badge_groups: Vec::new(),
            shell_anchors,
            skip_zorder_and_rgn_mutation: in_external_drag || st.screenshot_yielded,
        };
        return st
            .overlays
            .sidebars
            .get_mut(&m.device)
            .is_some_and(|s| s.render_frame(&st.gpu, &st.icons.srv, &input).is_ok());
    }

    let local_slots = compute_sidebar_local_slot_rects(view_dip.0, view_dip.1, m.edge, vis_ids.len());
    let animated_slots = update_animated_slot_rects(st, &m.device, &local_slots);
    let hidden_card_hwnds = collect_hidden_sidebar_card_hwnds(st, &m.device);
    let drag_target_slot = if drag_force_open { ext_target_slot } else { None };
    let fan_out = build_fan_sidebar_slot_draws(
        st,
        m,
        bounds.rect_dip,
        &vis_ids,
        &animated_slots,
        &hidden_card_hwnds,
        drag_target_slot,
        in_external_drag,
        dark,
        reduce_transparency,
    );
    let mut cards_cmd = fan_out.cards;
    let mut solid_pills = Vec::new();
    append_sidebar_overflow_and_divider(
        st,
        m.edge,
        view_dip,
        &animated_slots,
        &m.device,
        &mut solid_pills,
        &mut cards_cmd,
    );

    let input = StageSidebarRenderInput {
        mode: SidebarWindowMode::Expanded,
        origin_phys,
        size_phys,
        view_dip,
        edge: m.edge,
        hovered_slot,
        dpi_scale: m.scale,
        local_slot_rects_dip: animated_slots,
        rgn_rects_dip: fan_out.rgn_rects_dip,
        hit_slots_px: fan_out.hit_slots_px,
        expand_on_hover: st.engine.config.anim_mode.expand_on_hover(),
        wake_pill_local_dip: None,
        solid_pills,
        cards: cards_cmd,
        badge_groups: fan_out.badge_groups,
        shell_anchors,
        skip_zorder_and_rgn_mutation: in_external_drag || st.screenshot_yielded,
    };
    st.overlays
        .sidebars
        .get_mut(&m.device)
        .is_some_and(|s| s.render_frame(&st.gpu, &st.icons.srv, &input).is_ok())
}

fn append_sidebar_overflow_and_divider(
    st: &mut OrchestratorState,
    edge: SidebarEdge,
    view_dip: (f32, f32),
    animated_slots: &[Rect2D],
    monitor: &str,
    solid_pills: &mut Vec<(Rect2D, f32, [f32; 4])>,
    cards_cmd: &mut Vec<StageCardDrawCmd>,
) {
    let overflow_cnt = st
        .engine
        .workspaces
        .get(monitor)
        .map_or(0, |ws| ws.sidebar_overflow_count());
    if overflow_cnt > 0
        && let Some((srv, pw, ph)) = st.drag_visuals.pill_overflow_badge(&st.gpu.device, overflow_cnt)
    {
        let pill_x = shell_ui::sidebar_base_center_x_dip(view_dip.0, edge);
        push_pill_draw_cmd(srv, pw, ph, (pill_x, view_dip.1 - ph * 0.5 - 4.0), cards_cmd);
    }
    append_sidebar_gap_divider_pill(st, monitor, view_dip.0, edge, animated_slots, solid_pills);
}

fn update_animated_slot_rects(
    st: &mut OrchestratorState,
    monitor: &str,
    local_slots: &[Rect2D],
) -> Vec<Rect2D> {
    let arr = st
        .slot_y_springs
        .entry(monitor.to_string())
        .or_insert([None; STAGE_SIDEBAR_MAX_VISIBLE_GROUPS]);
    let mut out = Vec::with_capacity(local_slots.len());
    for (idx, &slot) in local_slots.iter().enumerate() {
        let snapped_top = slot.top.round();
        let anim_top = if idx < arr.len() {
            match arr[idx].as_mut() {
                Some(sp) => {
                    sp.set_target_with_deadzone(snapped_top, STAGE_SPRING_TARGET_DEADZONE_PX);
                    sp.value
                }
                None => {
                    arr[idx] = Some(Spring1D::slot_y(snapped_top));
                    snapped_top
                }
            }
        } else {
            snapped_top
        };
        let dy = anim_top - slot.top;
        out.push(Rect2D {
            left: slot.left,
            top: slot.top + dy,
            right: slot.right,
            bottom: slot.bottom + dy,
        });
    }
    for slot_opt in arr.iter_mut().skip(local_slots.len()) {
        *slot_opt = None;
    }
    out
}

pub(super) fn render_monitor_flight(
    st: &mut OrchestratorState,
    m: &MonitorStageTopology,
    dark: bool,
    reduce_transparency: bool,
    shell_anchors: Arc<Vec<isize>>,
) -> bool {
    let solid_pills = Vec::new();
    let mut cards_cmd = Vec::new();
    let mut badge_groups = Vec::new();

    append_flight_draws(st, m, dark, reduce_transparency, &mut cards_cmd, &mut badge_groups);
    append_fan_drag_preview_draws(st, m, dark, reduce_transparency, &mut cards_cmd, &mut badge_groups);

    let Some(flight_win) = st.overlays.flights.get_mut(&m.device) else {
        return false;
    };
    if cards_cmd.is_empty() && badge_groups.is_empty() && solid_pills.is_empty() {
        return flight_win.hide();
    }

    let size_phys = compute_physical_swapchain_size(
        m.monitor_rect_dip.width(),
        m.monitor_rect_dip.height(),
        m.scale,
    );
    let input = StageFlightRenderInput {
        origin_phys: (m.monitor_rect_phys.0, m.monitor_rect_phys.1),
        size_phys,
        view_coords_px: (size_phys.0 as f32, size_phys.1 as f32),
        solid_pills,
        cards: cards_cmd,
        badge_groups,
        shell_anchors,
    };
    flight_win.render_frame(&st.gpu, &st.icons.srv, &input).is_ok()
}

fn append_flight_draws(
    st: &OrchestratorState,
    m: &MonitorStageTopology,
    dark: bool,
    reduce_transparency: bool,
    cards_cmd: &mut Vec<StageCardDrawCmd>,
    badge_groups: &mut Vec<StageBadgeGroupDrawCmd>,
) {
    let scale = m.scale.max(0.5);
    let flight_samples = st.flights.evaluate_for_monitor(&m.device);
    for (fw, sample, opacity) in flight_samples {
        let phys = evaluate_flight_frame_physical_with_motion(
            &fw.endpoints,
            fw.spring.value,
            fw.spring.velocity,
            fw.is_incoming,
            scale,
            fw.arc_amp,
            fw.finished_committed,
        );
        let (srv, has_thumbnail) = match st.wgc.flight_srv(fw.hwnd) {
            Some((live_srv, _is_full)) => (live_srv, true),
            None => (fw.srv.clone(), fw.has_thumbnail),
        };
        cards_cmd.push(StageCardDrawCmd {
            pose: phys.pose,
            center_rel_pivot: phys.center_rel_pivot_px,
            width_dip: phys.width_px,
            height_dip: phys.height_px,
            corner_radius_dip: phys.corner_radius_px,
            edge_sign: fw.endpoints.edge.dir(),
            dim_alpha: phys.dim_alpha,
            border_alpha: phys.border_alpha,
            shadow_alpha: phys.shadow_alpha,
            opacity,
            has_thumbnail,
            direct_quad: false,
            dark_mode: dark,
            reduce_transparency,
            srv,
            use_linear_lod0: has_thumbnail,
            perspective_d_override: Some(phys.perspective_d_px),
            shadow_margin_override: Some(phys.shadow_margin_px),
        });
        if sample.badge_opacity > 0.01 && !fw.badges.is_empty() {
            badge_groups.push(StageBadgeGroupDrawCmd {
                pose: phys.pose,
                edge_sign: fw.endpoints.edge.dir(),
                perspective_d_override: Some(phys.perspective_d_px),
                items: fw
                    .badges
                    .iter()
                    .map(|b| StageBadgeDrawItem {
                        center_rel_pivot: [
                            b.center_rel_pivot[0] * scale,
                            b.center_rel_pivot[1] * scale,
                            b.center_rel_pivot[2] * scale,
                        ],
                        size_dip: b.size_dip * sample.badge_scale * scale,
                        slice_idx: b.slice_idx,
                        opacity: sample.badge_opacity * opacity,
                    })
                    .collect(),
            });
        }
    }
}

pub(super) fn active_stage_rects(st: &OrchestratorState, monitor: &str) -> Vec<Rect2D> {
    let Some(ws) = st.engine.workspaces.get(monitor) else {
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
        .filter_map(|h| st.engine.windows.get(h))
        .filter(|r| !r.is_minimized)
        .map(|r| r.desktop_rect_dip)
        .collect()
}

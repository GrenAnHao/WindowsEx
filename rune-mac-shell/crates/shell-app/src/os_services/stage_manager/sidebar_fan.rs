//! 1:1 HTML `macos_3d_1.html` Stage Manager sidebar animation state, dynamic fan width &
//! `SetWindowRgn` calculation, magnetic lift (`magSpring`), 1:1 icon separation, and
//! blue-box-free detached sidebar drag preview + routed flight launching.

use std::collections::{HashMap, HashSet};

use shell_ui::{
    GroupPose3D, Rect2D, STAGE_CARD_CORNER_RADIUS_SIDE_DIP, STAGE_CARD_SHADOW_MARGIN_DIP,
    STAGE_GROUP_MAX_VISIBLE_CARDS, STAGE_PERSPECTIVE_D_DIP, STAGE_SIDEBAR_GAP_DIVIDER_W_DIP,
    STAGE_SIDEBAR_MAX_VISIBLE_GROUPS, STAGE_SIDEBAR_WINDOW_WIDTH_DIP, SidebarEdge,
    SidebarWindowBoundsDip, SidebarWindowMode, Spring1D, StageBadgeInput, StageBadgeLayout,
    StageCardInput, StageCardLayout, StageFanCardInput, StageFanGroupParams, StageFanGroupSolved,
    StageFanHitSlotPx, StageFanWindowHitPx, StageId, StageSpringPreset,
    compute_expanded_sidebar_width_dip, compute_sidebar_local_slot_rects,
    sidebar_base_center_x_dip, solve_stage_fan_group,
};

use super::cloak::FlightLaunchStyle;
use super::drag_overlay::push_pill_draw_cmd;
use super::overlay_scene::{
    StageBadgeDrawItem, StageBadgeGroupDrawCmd, StageCardDrawCmd,
};
use super::service::OrchestratorState;
use super::service_render::{
    build_badge_inputs, build_card_inputs, sidebar_bounds_for_monitor_with_count,
};
use super::topology::MonitorStageTopology;

const NORMALIZED_SPRING_DEADZONE: f32 = 0.001;

#[derive(Clone, Copy, Debug)]
pub(super) struct CardPoseSnapshotDip {
    pub(super) local_cx: f32,
    pub(super) local_cy: f32,
    pub(super) mon_cx: f32,
    pub(super) mon_cy: f32,
    pub(super) w: f32,
    pub(super) h: f32,
    pub(super) rot_rad: f32,
    pub(super) pose: GroupPose3D,
    pub(super) center_rel_pivot: [f32; 3],
}

pub(super) struct MonitorSidebarAnimState {
    pub(super) fan_springs: [Spring1D; STAGE_SIDEBAR_MAX_VISIBLE_GROUPS],
    pub(super) mag_springs: [Spring1D; STAGE_SIDEBAR_MAX_VISIBLE_GROUPS],
    pub(super) pick_springs: HashMap<isize, Spring1D>,
    pub(super) drop_springs: HashMap<isize, (Spring1D, Spring1D, Spring1D)>,
    pub(super) pending_drop_visual: HashMap<isize, (f32, f32, f32)>,
    pub(super) last_card_poses: HashMap<isize, CardPoseSnapshotDip>,
    pub(super) last_group_solved: HashMap<StageId, StageFanGroupSolved>,
    pub(super) hovered_hwnd: Option<isize>,
    pub(super) hit_slots_px: Vec<StageFanHitSlotPx>,
    pub(super) expanded_canvas_w_dip: f32,
}

impl MonitorSidebarAnimState {
    pub(super) fn new(preset: StageSpringPreset) -> Self {
        Self {
            fan_springs: std::array::from_fn(|_| Spring1D::fan_for_preset(0.0, preset)),
            mag_springs: std::array::from_fn(|_| Spring1D::mag(0.0)),
            pick_springs: HashMap::new(),
            drop_springs: HashMap::new(),
            pending_drop_visual: HashMap::new(),
            last_card_poses: HashMap::new(),
            last_group_solved: HashMap::new(),
            hovered_hwnd: None,
            hit_slots_px: Vec::new(),
            expanded_canvas_w_dip: STAGE_SIDEBAR_WINDOW_WIDTH_DIP,
        }
    }

    pub(super) fn any_active(&self) -> bool {
        self.fan_springs.iter().any(|s| !s.is_settled())
            || self.mag_springs.iter().any(|s| !s.is_settled())
            || self.pick_springs.values().any(|s| !s.is_settled())
            || self
                .drop_springs
                .values()
                .any(|(x, y, sc)| !x.is_settled() || !y.is_settled() || !sc.is_settled())
    }

    pub(super) fn tick(&mut self, dt: f32, reduce_motion: bool) -> bool {
        let mut active = false;
        for s in &mut self.fan_springs {
            active |= s.tick(dt, reduce_motion);
        }
        for s in &mut self.mag_springs {
            active |= s.tick(dt, reduce_motion);
        }
        for s in self.pick_springs.values_mut() {
            active |= s.tick(dt, reduce_motion);
        }
        for (x, y, sc) in self.drop_springs.values_mut() {
            active |= x.tick(dt, reduce_motion);
            active |= y.tick(dt, reduce_motion);
            active |= sc.tick(dt, reduce_motion);
        }
        if !active {
            self.drop_springs.retain(|_, (x, y, sc)| {
                !x.is_settled() || !y.is_settled() || !sc.is_settled()
            });
        }
        active
    }
}

pub(super) fn sync_spring_preset_and_pulse(
    st: &mut OrchestratorState,
    preset: StageSpringPreset,
    pulse_demo: bool,
) {
    let (hk, hz) = preset.hover_params();
    let (fk, fz) = preset.fan_params();
    for arr in st.hover_springs.values_mut() {
        for s in arr.iter_mut() {
            s.set_params(hk, hz);
        }
    }
    for anim in st.anim_states.values_mut() {
        for s in &mut anim.fan_springs {
            s.set_params(fk, fz);
        }
    }
    if pulse_demo {
        for mon in st.topo.iter().map(|t| t.device.clone()).collect::<Vec<_>>() {
            let has_slot = st
                .engine
                .workspaces
                .get(&mon)
                .is_some_and(|ws| !ws.visible_sidebar_ids().is_empty());
            if has_slot && let Some(arr) = st.hover_springs.get_mut(&mon) {
                arr[0].impulse(5.5);
                st.mark_monitor_dirty(&mon);
            }
        }
    }
}

pub(super) fn expanded_sidebar_bounds_dip(
    st: &mut OrchestratorState,
    m: &MonitorStageTopology,
    vis_ids: &[StageId],
    occluded: bool,
    wake_open: bool,
    in_external_drag: bool,
) -> SidebarWindowBoundsDip {
    let mut bounds = sidebar_bounds_for_monitor_with_count(st, m, vis_ids.len(), occluded, wake_open);
    if bounds.mode != SidebarWindowMode::Expanded {
        return bounds;
    }

    let anim_mode = st.engine.config.anim_mode;
    let preset = st.engine.config.spring_preset;
    let max_group_wins = vis_ids
        .iter()
        .filter_map(|sid| st.engine.workspaces.get(&m.device)?.groups.get(sid))
        .map(|g| g.windows.len())
        .max()
        .unwrap_or(1)
        .min(STAGE_GROUP_MAX_VISIBLE_CARDS);
    let hov_slot = if in_external_drag {
        None
    } else {
        st.hovered_slot.get(&m.device).copied().flatten()
    };
    let hov_multi = hov_slot.is_some_and(|slot_idx| {
        vis_ids
            .get(slot_idx)
            .and_then(|sid| st.engine.workspaces.get(&m.device)?.groups.get(sid))
            .is_some_and(|g| g.windows.len() > 1)
    });

    let anim = st
        .anim_states
        .entry(m.device.clone())
        .or_insert_with(|| MonitorSidebarAnimState::new(preset));
    let any_fanned = anim.fan_springs.iter().any(|s| s.value > 0.01);
    let want_expanded_w = if !in_external_drag && anim_mode.expand_on_hover() && (hov_multi || any_fanned) {
        compute_expanded_sidebar_width_dip(max_group_wins, anim_mode, m.monitor_rect_dip.width())
    } else {
        STAGE_SIDEBAR_WINDOW_WIDTH_DIP
    };
    anim.expanded_canvas_w_dip = want_expanded_w;

    let w = want_expanded_w.clamp(STAGE_SIDEBAR_WINDOW_WIDTH_DIP, m.monitor_rect_dip.width());
    let left = match m.edge {
        SidebarEdge::Left => 0.0,
        SidebarEdge::Right => (m.monitor_rect_dip.width() - w).max(0.0),
    };
    bounds.rect_dip = Rect2D::from_xywh(left, bounds.rect_dip.top, w, bounds.rect_dip.height());
    bounds
}

pub(super) struct SidebarSlotDrawsOutput {
    pub(super) cards: Vec<StageCardDrawCmd>,
    pub(super) badge_groups: Vec<StageBadgeGroupDrawCmd>,
    pub(super) rgn_rects_dip: Vec<Rect2D>,
    pub(super) hit_slots_px: Vec<StageFanHitSlotPx>,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_fan_sidebar_slot_draws(
    st: &mut OrchestratorState,
    m: &MonitorStageTopology,
    bounds_rect_dip: Rect2D,
    vis_ids: &[StageId],
    local_slots: &[Rect2D],
    in_flight_sids: &HashSet<StageId>,
    drag_target_slot: Option<usize>,
    in_external_drag: bool,
    dark: bool,
    reduce_transparency: bool,
) -> SidebarSlotDrawsOutput {
    let view_w = bounds_rect_dip.width();
    let cfg = st.engine.config.clone();
    let preset = cfg.spring_preset;
    let hov_slot = if in_external_drag {
        None
    } else {
        st.hovered_slot.get(&m.device).copied().flatten()
    };
    let hov_hwnd = st
        .anim_states
        .get(&m.device)
        .and_then(|a| a.hovered_hwnd);
    let dragged_sidebar_hwnds: HashSet<isize> = st
        .drag_visuals
        .sidebar
        .as_ref()
        .filter(|sd| sd.detached && sd.monitor == m.device)
        .map(|sd| sd.win_ids.iter().copied().collect())
        .unwrap_or_default();
    let sd_moved = st
        .drag_visuals
        .sidebar
        .as_ref()
        .is_some_and(|sd| sd.detached && sd.monitor == m.device);
    let sd_target_slot = st
        .drag_visuals
        .sidebar
        .as_ref()
        .filter(|sd| sd.detached && sd.monitor == m.device)
        .and_then(|sd| sd.target_sidebar_slot);

    let mut out = SidebarSlotDrawsOutput {
        cards: Vec::new(),
        badge_groups: Vec::new(),
        rgn_rects_dip: Vec::with_capacity(vis_ids.len()),
        hit_slots_px: Vec::with_capacity(vis_ids.len()),
    };
    let shadow_alpha = if dark { 0.38 } else { 0.32 };
    let scale = m.scale.max(0.5);

    for (slot_idx, (&sid, &slot_rect)) in vis_ids.iter().zip(local_slots.iter()).enumerate() {
        let hwnds_back = st
            .engine
            .workspaces
            .get(&m.device)
            .and_then(|ws| ws.groups.get(&sid))
            .map(|g| g.windows.clone())
            .unwrap_or_default();
        let is_hovered = (hov_slot == Some(slot_idx)) && !sd_moved && !in_external_drag;
        let is_mag = (in_external_drag && drag_target_slot == Some(slot_idx))
            || (sd_moved && sd_target_slot == Some(slot_idx));
        let should_fan = is_hovered && cfg.anim_mode.expand_on_hover() && hwnds_back.len() > 1;

        let (hover_t, fan_t, mag_t) = sync_group_springs(
            st,
            &m.device,
            slot_idx,
            preset,
            is_hovered,
            should_fan,
            is_mag,
            &hwnds_back,
            hov_hwnd,
        );

        let card_in = build_card_inputs(st, &hwnds_back);
        let badge_in = build_badge_inputs(st, &hwnds_back);
        let inputs = build_fan_card_inputs(
            st,
            &m.device,
            bounds_rect_dip,
            &card_in,
            &badge_in,
            slot_rect,
            m.edge,
            cfg.anim_mode,
            hover_t,
            fan_t,
            mag_t,
            is_hovered,
            hov_hwnd,
        );

        let solved = solve_stage_fan_group(
            &inputs,
            StageFanGroupParams {
                view_w_dip: view_w,
                slot_rect,
                edge: m.edge,
                anim_mode: cfg.anim_mode,
                hover_t,
                fan_t,
                mag_t,
                is_hovered,
                hovered_hwnd: hov_hwnd,
            },
        );
        record_solved_poses(st, &m.device, sid, bounds_rect_dip, &solved);
        out.rgn_rects_dip.push(if solved.is_fan_active {
            solved.expanded_hit_box
        } else {
            solved.hit_box
        });
        out.hit_slots_px
            .push(build_hit_slot_px(&solved, scale));

        if in_flight_sids.contains(&sid) {
            continue;
        }
        emit_slot_draw_cmds(
            st,
            m,
            bounds_rect_dip,
            hwnds_back.len(),
            &solved,
            hov_hwnd.filter(|_| solved.is_fan_active && is_hovered),
            &dragged_sidebar_hwnds,
            shadow_alpha,
            dark,
            reduce_transparency,
            &mut out,
        );
    }

    if let Some(anim) = st.anim_states.get_mut(&m.device) {
        anim.hit_slots_px = out.hit_slots_px.clone();
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn sync_group_springs(
    st: &mut OrchestratorState,
    monitor: &str,
    slot_idx: usize,
    preset: StageSpringPreset,
    is_hovered: bool,
    should_fan: bool,
    is_mag: bool,
    hwnds_back: &[isize],
    hovered_hwnd: Option<isize>,
) -> (f32, f32, f32) {
    let (hk, hz) = preset.hover_params();
    let (fk, fz) = preset.fan_params();
    let hover_t = if let Some(arr) = st.hover_springs.get_mut(monitor) {
        let sp = &mut arr[slot_idx];
        sp.set_params(hk, hz);
        sp.set_target_with_deadzone(if is_hovered { 1.0 } else { 0.0 }, NORMALIZED_SPRING_DEADZONE);
        sp.value
    } else {
        0.0
    };
    let anim = st
        .anim_states
        .entry(monitor.to_string())
        .or_insert_with(|| MonitorSidebarAnimState::new(preset));
    let fan_sp = &mut anim.fan_springs[slot_idx];
    fan_sp.set_params(fk, fz);
    fan_sp.set_target_with_deadzone(if should_fan { 1.0 } else { 0.0 }, NORMALIZED_SPRING_DEADZONE);
    let fan_t = fan_sp.value;

    let mag_sp = &mut anim.mag_springs[slot_idx];
    mag_sp.set_target_with_deadzone(if is_mag { 1.0 } else { 0.0 }, NORMALIZED_SPRING_DEADZONE);
    let mag_t = mag_sp.value;

    for &h in hwnds_back {
        let p = anim.pick_springs.entry(h).or_insert_with(|| Spring1D::pick(0.0));
        let target = if is_hovered && should_fan && hovered_hwnd == Some(h) {
            1.0
        } else {
            0.0
        };
        p.set_target_with_deadzone(target, NORMALIZED_SPRING_DEADZONE);
    }
    (hover_t, fan_t, mag_t)
}

#[allow(clippy::too_many_arguments)]
fn build_fan_card_inputs(
    st: &mut OrchestratorState,
    monitor: &str,
    bounds_rect_dip: Rect2D,
    card_in: &[StageCardInput],
    badge_in: &[StageBadgeInput],
    slot_rect: Rect2D,
    edge: SidebarEdge,
    anim_mode: shell_ui::StageAnimMode,
    hover_t: f32,
    fan_t: f32,
    mag_t: f32,
    is_hovered: bool,
    hovered_hwnd: Option<isize>,
) -> Vec<StageFanCardInput> {
    let mut base_inputs: Vec<StageFanCardInput> = card_in
        .iter()
        .zip(badge_in.iter())
        .map(|(c, b)| {
            let pick_t = st
                .anim_states
                .get(monitor)
                .and_then(|a| a.pick_springs.get(&c.hwnd))
                .map_or(0.0, |s| s.value);
            StageFanCardInput {
                hwnd: c.hwnd,
                app_key: b.app_key.clone(),
                slice_idx: b.slice_idx,
                desktop_rect_dip: c.desktop_rect_dip,
                pick_t,
                drop_dx: 0.0,
                drop_dy: 0.0,
                drop_scale: 0.0,
            }
        })
        .collect();

    let has_pending = st
        .anim_states
        .get(monitor)
        .is_some_and(|a| !a.pending_drop_visual.is_empty());
    if has_pending {
        let base_solved = solve_stage_fan_group(
            &base_inputs,
            StageFanGroupParams {
                view_w_dip: bounds_rect_dip.width(),
                slot_rect,
                edge,
                anim_mode,
                hover_t,
                fan_t,
                mag_t,
                is_hovered,
                hovered_hwnd,
            },
        );
        if let Some(anim) = st.anim_states.get_mut(monitor) {
            for sc in &base_solved.cards {
                if let Some((snap_mon_cx, snap_mon_cy, snap_w)) = anim.pending_drop_visual.remove(&sc.hwnd) {
                    let base_cx = bounds_rect_dip.left + sc.pose.pivot[0] + sc.center_rel_pivot[0];
                    let base_cy = bounds_rect_dip.top + sc.pose.pivot[1] + sc.center_rel_pivot[1];
                    let (mut sx, mut sy, mut ssc) = (
                        Spring1D::drop_pos(0.0),
                        Spring1D::drop_pos(0.0),
                        Spring1D::drop_scale(0.0),
                    );
                    sx.snap(snap_mon_cx - base_cx);
                    sx.set_target(0.0);
                    sy.snap(snap_mon_cy - base_cy);
                    sy.set_target(0.0);
                    ssc.snap(snap_w / sc.width_dip.max(1.0) - 1.0);
                    ssc.set_target(0.0);
                    anim.drop_springs.insert(sc.hwnd, (sx, sy, ssc));
                }
            }
        }
    }

    if let Some(anim) = st.anim_states.get(monitor) {
        for inp in &mut base_inputs {
            if let Some((dx, dy, dsc)) = anim.drop_springs.get(&inp.hwnd) {
                inp.drop_dx = dx.value;
                inp.drop_dy = dy.value;
                inp.drop_scale = dsc.value;
            }
        }
    }
    base_inputs
}

fn record_solved_poses(
    st: &mut OrchestratorState,
    monitor: &str,
    sid: StageId,
    bounds_rect_dip: Rect2D,
    solved: &shell_ui::StageFanGroupSolved,
) {
    let Some(anim) = st.anim_states.get_mut(monitor) else {
        return;
    };
    anim.last_group_solved.insert(sid, solved.clone());
    for c in &solved.cards {
        let lcx = c.pose.pivot[0] + c.center_rel_pivot[0];
        let lcy = c.pose.pivot[1] + c.center_rel_pivot[1];
        anim.last_card_poses.insert(
            c.hwnd,
            CardPoseSnapshotDip {
                local_cx: lcx,
                local_cy: lcy,
                mon_cx: bounds_rect_dip.left + lcx,
                mon_cy: bounds_rect_dip.top + lcy,
                w: c.width_dip,
                h: c.height_dip,
                rot_rad: c.pose.theta_y_rad,
                pose: c.pose,
                center_rel_pivot: c.center_rel_pivot,
            },
        );
    }
}

fn build_hit_slot_px(solved: &shell_ui::StageFanGroupSolved, scale: f32) -> StageFanHitSlotPx {
    let to_px = |r: Rect2D| -> (i32, i32, i32, i32) {
        (
            (r.left * scale).round() as i32,
            (r.top * scale).round() as i32,
            (r.right * scale).round() as i32,
            (r.bottom * scale).round() as i32,
        )
    };
    StageFanHitSlotPx {
        is_fan_active: solved.is_fan_active,
        hit_box_px: to_px(solved.hit_box),
        expanded_hit_box_px: to_px(solved.expanded_hit_box),
        windows: solved
            .cards
            .iter()
            .map(|c| StageFanWindowHitPx {
                hwnd: c.hwnd,
                cx_px: c.side_hit_rect.center_x() * scale,
                cy_px: c.side_hit_rect.center_y() * scale,
                rect_px: to_px(c.side_hit_rect),
            })
            .collect(),
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_slot_draw_cmds(
    st: &mut OrchestratorState,
    m: &MonitorStageTopology,
    bounds_rect_dip: Rect2D,
    total_hwnds: usize,
    solved: &shell_ui::StageFanGroupSolved,
    picked_top_hwnd: Option<isize>,
    dragged_hwnds: &HashSet<isize>,
    shadow_alpha: f32,
    dark: bool,
    reduce_transparency: bool,
    out: &mut SidebarSlotDrawsOutput,
) {
    let mut order: Vec<usize> = (0..solved.cards.len()).collect();
    if let Some(ph) = picked_top_hwnd
        && let Some(pos) = order.iter().position(|&i| solved.cards[i].hwnd == ph)
    {
        let idx = order.remove(pos);
        order.push(idx);
    }

    let mut top_card_corner: Option<(f32, f32)> = None;
    for &idx in &order {
        let c = &solved.cards[idx];
        if dragged_hwnds.contains(&c.hwnd) {
            continue;
        }
        if c.stack_idx == 0 {
            let lcx = c.pose.pivot[0] + c.center_rel_pivot[0];
            let lcy = c.pose.pivot[1] + c.center_rel_pivot[1];
            top_card_corner = Some((lcx + c.width_dip * 0.5 - 16.0, lcy - c.height_dip * 0.5 + 12.0));
        }
        let thumb_opt = st.wgc.thumbnail_srv(c.hwnd);
        let has_thumbnail = thumb_opt.is_some();
        let srv = thumb_opt.unwrap_or_else(|| st.gpu.fallback_card_srv.clone());
        out.cards.push(StageCardDrawCmd {
            pose: c.pose,
            center_rel_pivot: c.center_rel_pivot,
            width_dip: c.width_dip,
            height_dip: c.height_dip,
            corner_radius_dip: STAGE_CARD_CORNER_RADIUS_SIDE_DIP,
            edge_sign: m.edge.dir(),
            dim_alpha: c.dim_alpha,
            border_alpha: c.border_alpha,
            shadow_alpha,
            opacity: 1.0,
            has_thumbnail,
            direct_quad: false,
            dark_mode: dark,
            reduce_transparency,
            srv,
            use_linear_lod0: false,
            perspective_d_override: None,
            shadow_margin_override: None,
        });
        if !has_thumbnail && c.stack_idx == 0 {
            out.badge_groups.push(StageBadgeGroupDrawCmd {
                pose: c.pose,
                edge_sign: m.edge.dir(),
                perspective_d_override: None,
                items: vec![StageBadgeDrawItem {
                    center_rel_pivot: [
                        c.center_rel_pivot[0],
                        c.center_rel_pivot[1],
                        c.center_rel_pivot[2] + 6.0,
                    ],
                    size_dip: 44.0,
                    slice_idx: c.icon.slice_idx,
                    opacity: 1.0,
                }],
            });
        }
    }

    let mut icons: Vec<&shell_ui::StageFanIconSolved> = solved
        .cards
        .iter()
        .filter(|c| !dragged_hwnds.contains(&c.hwnd) && c.icon.opacity > 0.01)
        .map(|c| &c.icon)
        .collect();
    icons.sort_by(|a, b| a.painter_key.total_cmp(&b.painter_key));
    for ic in icons {
        out.badge_groups.push(StageBadgeGroupDrawCmd {
            pose: ic.pose,
            edge_sign: m.edge.dir(),
            perspective_d_override: None,
            items: vec![StageBadgeDrawItem {
                center_rel_pivot: ic.center_rel_pivot,
                size_dip: ic.size_dip,
                slice_idx: ic.slice_idx,
                opacity: ic.opacity,
            }],
        });
    }

    if total_hwnds > STAGE_GROUP_MAX_VISIBLE_CARDS
        && let Some((bx, by)) = top_card_corner
        && let Some((srv, pw, ph)) = st
            .drag_visuals
            .pill_overflow_badge(&st.gpu.device, total_hwnds - STAGE_GROUP_MAX_VISIBLE_CARDS)
    {
        push_pill_draw_cmd(srv, pw * 0.85, ph * 0.85, (bx, by), &mut out.cards);
    }
    let _ = bounds_rect_dip;
}

/// Appends the translucent white hairline divider when dragging into a sidebar gap (`0` blue boxes).
pub(super) fn append_sidebar_gap_divider_pill(
    st: &OrchestratorState,
    monitor: &str,
    view_w_dip: f32,
    edge: SidebarEdge,
    animated_slots: &[Rect2D],
    solid_pills: &mut Vec<(Rect2D, f32, [f32; 4])>,
) {
    let Some(sd) = st.drag_visuals.sidebar.as_ref() else {
        return;
    };
    if sd.monitor != monitor || !sd.detached || sd.over_desktop {
        return;
    }
    let Some(g_idx) = sd.gap_insert_index else {
        return;
    };
    if animated_slots.is_empty() {
        return;
    }
    let line_y = if g_idx == 0 {
        (animated_slots[0].top - 14.0).max(6.0)
    } else if g_idx >= animated_slots.len() {
        animated_slots[animated_slots.len() - 1].bottom + 14.0
    } else {
        0.5 * (animated_slots[g_idx - 1].center_y() + animated_slots[g_idx].center_y())
    };
    let base_cx = sidebar_base_center_x_dip(view_w_dip, edge);
    let half_w = STAGE_SIDEBAR_GAP_DIVIDER_W_DIP * 0.5;
    solid_pills.push((
        Rect2D::from_xywh(base_cx - half_w, line_y - 1.0, STAGE_SIDEBAR_GAP_DIVIDER_W_DIP, 2.0),
        1.0,
        [1.0, 1.0, 1.0, 0.45],
    ));
}

/// Renders detached sidebar card/group drag preview on `StageFlightCanvasWindow` in physical pixels.
pub(super) fn append_fan_drag_preview_draws(
    st: &mut OrchestratorState,
    m: &MonitorStageTopology,
    dark: bool,
    reduce_transparency: bool,
    cards_cmd: &mut Vec<StageCardDrawCmd>,
    badge_groups: &mut Vec<StageBadgeGroupDrawCmd>,
) {
    let Some(sd) = st.drag_visuals.sidebar.clone() else {
        return;
    };
    if sd.monitor != m.device || !sd.detached || sd.win_ids.is_empty() {
        return;
    }

    let scale = m.scale.max(0.5);
    let sign = m.edge.dir();
    let ptr_x_dip = (sd.cur_phys.0 - m.monitor_rect_phys.0) as f32 / scale;
    let ptr_y_dip = (sd.cur_phys.1 - m.monitor_rect_phys.1) as f32 / scale;
    let mon_w_dip = m.monitor_rect_dip.width();
    let dist_from_edge = match m.edge {
        SidebarEdge::Left => ptr_x_dip,
        SidebarEdge::Right => (mon_w_dip - ptr_x_dip).max(0.0),
    };
    let pull_threshold = (sd.start_dist_from_edge_dip + 16.0).max(220.0);
    let desk_pull = ((dist_from_edge - pull_threshold) / 150.0).clamp(0.0, 1.0);
    let lead_w_dip = sd.init_w_dip * (1.0 + 0.55 * desk_pull);
    let lead_h_dip = sd.init_h_dip * (1.0 + 0.55 * desk_pull);
    let lead_cx_dip = ptr_x_dip - sd.rel_grab_x * lead_w_dip;
    let lead_cy_dip = ptr_y_dip - sd.rel_grab_y * lead_h_dip;
    let rot_rad = sd.init_rot_rad * (1.0 - 0.85 * desk_pull);
    let n = sd.win_ids.len();

    for (idx_in_drag, &wid) in sd.win_ids.iter().enumerate() {
        let stack_depth = (n - 1 - idx_in_drag) as f32;
        let factor = (1.0 - 0.05 * stack_depth).max(0.6);
        let cw_dip = lead_w_dip * factor;
        let ch_dip = lead_h_dip * factor;
        let cx_dip = lead_cx_dip + sign * 6.5 * stack_depth;
        let cy_dip = lead_cy_dip - 5.5 * stack_depth;

        if let Some(anim) = st.anim_states.get_mut(&m.device) {
            let entry = anim.last_card_poses.entry(wid).or_insert(CardPoseSnapshotDip {
                local_cx: cx_dip,
                local_cy: cy_dip,
                mon_cx: cx_dip,
                mon_cy: cy_dip,
                w: cw_dip,
                h: ch_dip,
                rot_rad,
                pose: GroupPose3D {
                    pivot: [cx_dip, cy_dip, 0.0],
                    theta_y_rad: rot_rad,
                    group_scale: 1.0,
                    group_tx: 0.0,
                },
                center_rel_pivot: [0.0; 3],
            });
            entry.mon_cx = cx_dip;
            entry.mon_cy = cy_dip;
            entry.w = cw_dip;
            entry.h = ch_dip;
        }

        let thumb_opt = st.wgc.thumbnail_srv(wid);
        let has_thumbnail = thumb_opt.is_some();
        let srv = thumb_opt.unwrap_or_else(|| st.gpu.fallback_card_srv.clone());
        let pose_px = GroupPose3D {
            pivot: [cx_dip * scale, cy_dip * scale, 0.0],
            theta_y_rad: rot_rad,
            group_scale: 1.0,
            group_tx: 0.0,
        };
        cards_cmd.push(StageCardDrawCmd {
            pose: pose_px,
            center_rel_pivot: [0.0, 0.0, 0.0],
            width_dip: cw_dip * scale,
            height_dip: ch_dip * scale,
            corner_radius_dip: STAGE_CARD_CORNER_RADIUS_SIDE_DIP * scale,
            edge_sign: sign,
            dim_alpha: 0.0,
            border_alpha: 0.52,
            shadow_alpha: 0.50,
            opacity: 1.0,
            has_thumbnail,
            direct_quad: false,
            dark_mode: dark,
            reduce_transparency,
            srv,
            use_linear_lod0: false,
            perspective_d_override: Some(STAGE_PERSPECTIVE_D_DIP * scale),
            shadow_margin_override: Some(STAGE_CARD_SHADOW_MARGIN_DIP * scale),
        });
        if idx_in_drag == n - 1
            && let Some(rec) = st.engine.windows.get(&wid)
        {
            let slice_idx = st
                .icons
                .resolve_or_enqueue(&st.gpu, &rec.app_key, wid, &st._icon_worker);
            badge_groups.push(StageBadgeGroupDrawCmd {
                pose: pose_px,
                edge_sign: sign,
                perspective_d_override: Some(STAGE_PERSPECTIVE_D_DIP * scale),
                items: vec![StageBadgeDrawItem {
                    center_rel_pivot: [-sign * (cw_dip * 0.45) * scale, ch_dip * 0.41 * scale, 0.0],
                    size_dip: 30.0 * scale,
                    slice_idx,
                    opacity: 1.0,
                }],
            });
        }
    }
}

/// Launches incoming/outgoing 3D flights using exact expanded fan poses & per-HWND routed slots.
#[allow(clippy::too_many_arguments)]
pub(super) fn launch_routed_flights(
    st: &mut OrchestratorState,
    monitor: &str,
    topo: &MonitorStageTopology,
    incoming_slot: Option<usize>,
    incoming_hwnds: &[isize],
    outgoing_hwnds: &[isize],
    policies: &HashMap<isize, super::cloak::FlightHandoffPolicy>,
    build_cards: fn(&OrchestratorState, &MonitorStageTopology, &[isize]) -> Vec<StageCardInput>,
    reduce_motion: bool,
) {
    let vis_ids = st
        .engine
        .workspaces
        .get(monitor)
        .map(|ws| ws.visible_sidebar_ids())
        .unwrap_or_default();
    let vis_count = vis_ids.len().max(incoming_slot.unwrap_or(0) + 1);
    let bounds = sidebar_bounds_for_monitor_with_count(st, topo, vis_count, false, true);
    let local_slots = compute_sidebar_local_slot_rects(
        bounds.rect_dip.width(),
        bounds.rect_dip.height(),
        topo.edge,
        vis_count,
    );
    let mut srv_map = HashMap::new();
    for &h in incoming_hwnds.iter().chain(outgoing_hwnds.iter()) {
        if let Some((s, _)) = st.wgc.flight_srv(h) {
            srv_map.insert(h, s);
        }
    }

    let cfg = st.engine.config.clone();
    let is_single_extract = incoming_hwnds.len() == 1
        && st
            .engine
            .windows
            .get(&incoming_hwnds[0])
            .is_some_and(|r| r.origin_stage_id.is_some());

    // Group outgoing HWNDs by their destination slot inside updated `visible_sidebar_ids()`.
    let mut outgoing_by_slot: HashMap<usize, Vec<isize>> = HashMap::new();
    for &h in outgoing_hwnds {
        let slot = st
            .engine
            .workspaces
            .get(monitor)
            .and_then(|ws| {
                vis_ids.iter().position(|sid| {
                    ws.groups.get(sid).is_some_and(|g| g.contains_hwnd(h))
                })
            })
            .unwrap_or(0);
        outgoing_by_slot.entry(slot).or_default().push(h);
    }

    let style = FlightLaunchStyle {
        spring_preset: cfg.spring_preset,
        arc_amp: cfg.anim_mode.flight_arc_amp(),
        is_single_extract,
    };

    for (dst_slot, hwnds) in outgoing_by_slot {
        let local_slot = local_slots
            .get(dst_slot)
            .copied()
            .unwrap_or_else(|| Rect2D::from_xywh(16.0, 12.0, 150.0, 110.0));
        let slot_rect = Rect2D::from_xywh(
            bounds.rect_dip.left + local_slot.left,
            bounds.rect_dip.top + local_slot.top,
            local_slot.width(),
            local_slot.height(),
        );
        let cards = build_cards(st, topo, &hwnds);
        let badges = build_badge_inputs(st, &hwnds);
        st.flights.launch_group_flight(
            monitor,
            slot_rect,
            topo.edge,
            0.0,
            false,
            &cards,
            &hwnds,
            &badges,
            &srv_map,
            policies,
            &st.gpu.fallback_card_srv,
            style,
            reduce_motion,
            None,
        );
    }

    if !incoming_hwnds.is_empty() {
        let inc_slot = incoming_slot.unwrap_or(0);
        let local_slot = local_slots
            .get(inc_slot)
            .copied()
            .unwrap_or_else(|| Rect2D::from_xywh(16.0, 12.0, 150.0, 110.0));
        let slot_rect = Rect2D::from_xywh(
            bounds.rect_dip.left + local_slot.left,
            bounds.rect_dip.top + local_slot.top,
            local_slot.width(),
            local_slot.height(),
        );
        let cards = build_cards(st, topo, incoming_hwnds);
        let badges = build_badge_inputs(st, incoming_hwnds);
        let hover_t = st
            .hover_springs
            .get(monitor)
            .and_then(|arr| arr.get(inc_slot))
            .map_or(0.0, |s| s.value);
        let custom_start = if incoming_hwnds.len() == 1 {
            st.anim_states
                .get(monitor)
                .and_then(|a| a.last_card_poses.get(&incoming_hwnds[0]).copied())
                .map(|snap| {
                    let badge = badges.first().map(|b| StageBadgeLayout {
                        slice_idx: b.slice_idx,
                        badge_rank: 0,
                        center_rel_pivot: [
                            snap.center_rel_pivot[0] - topo.edge.dir() * snap.w * 0.46,
                            snap.center_rel_pivot[1] + snap.h * 0.42,
                            snap.center_rel_pivot[2] + 22.0,
                        ],
                        size_dip: 30.0,
                    });
                    let mut pose = snap.pose;
                    pose.pivot[0] += snap.mon_cx - snap.local_cx;
                    pose.pivot[1] += snap.mon_cy - snap.local_cy;
                    let card_layout = StageCardLayout {
                        hwnd: incoming_hwnds[0],
                        card_index: 0,
                        center_rel_pivot: snap.center_rel_pivot,
                        width_dip: snap.w,
                        height_dip: snap.h,
                        dim_alpha: 0.0,
                    };
                    (pose, card_layout, badge.into_iter().collect())
                })
        } else {
            None
        };
        st.flights.launch_group_flight(
            monitor,
            slot_rect,
            topo.edge,
            hover_t,
            true,
            &cards,
            incoming_hwnds,
            &badges,
            &srv_map,
            policies,
            &st.gpu.fallback_card_srv,
            style,
            reduce_motion,
            custom_start,
        );
    }
}

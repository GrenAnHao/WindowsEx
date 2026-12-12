//! Routed 3D flight launcher aligning incoming & outgoing flight endpoints 1:1 with
//! `solve_stage_fan_group` and live `CardPoseSnapshotDip` sidebar poses (zero start/end snap jump).

use std::collections::HashMap;

use shell_ui::{
    GroupPose3D, Rect2D, STAGE_BADGE_QUAD_PAD_RATIO, STAGE_GROUP_MAX_VISIBLE_CARDS,
    STAGE_SIDEBAR_WINDOW_WIDTH_DIP, SidebarWindowBoundsDip, StageBadgeInput, StageBadgeLayout,
    StageCardInput, StageCardLayout, StageFanCardInput, StageFanGroupParams,
    compute_sidebar_local_slot_rects, solve_stage_fan_group,
};

use super::cloak::{FlightHandoffPolicy, FlightLaunchStyle};
use super::flight_ctrl::CustomCardFlightSpec;
use super::service::OrchestratorState;
use super::service_render::{build_badge_inputs, sidebar_bounds_for_monitor_with_count};
use super::sidebar_fan::CardPoseSnapshotDip;
use super::topology::MonitorStageTopology;

/// Launches incoming/outgoing 3D flights using exact expanded fan poses & per-HWND routed slots.
#[allow(clippy::too_many_arguments)]
pub(super) fn launch_routed_flights(
    st: &mut OrchestratorState,
    monitor: &str,
    topo: &MonitorStageTopology,
    incoming_slot: Option<usize>,
    incoming_hwnds: &[isize],
    outgoing_hwnds: &[isize],
    policies: &HashMap<isize, FlightHandoffPolicy>,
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

    let mut outgoing_by_slot: HashMap<usize, Vec<isize>> = HashMap::new();
    for &h in outgoing_hwnds {
        let slot = st
            .engine
            .workspaces
            .get(monitor)
            .and_then(|ws| {
                vis_ids
                    .iter()
                    .position(|sid| ws.groups.get(sid).is_some_and(|g| g.contains_hwnd(h)))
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
        let slot_rect = offset_slot_to_monitor(bounds, local_slot);
        let cards = build_cards(st, topo, &hwnds);
        let badges = build_badge_inputs(st, &hwnds);
        let dst_sid = vis_ids.get(dst_slot).copied();
        let custom_out = build_outgoing_fan_specs(
            st,
            monitor,
            topo,
            bounds,
            local_slot,
            dst_sid,
            &cards,
            &badges,
        );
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
            (!custom_out.is_empty()).then_some(custom_out.as_slice()),
        );
    }

    if !incoming_hwnds.is_empty() {
        let inc_slot = incoming_slot.unwrap_or(0);
        let local_slot = local_slots
            .get(inc_slot)
            .copied()
            .unwrap_or_else(|| Rect2D::from_xywh(16.0, 12.0, 150.0, 110.0));
        let slot_rect = offset_slot_to_monitor(bounds, local_slot);
        let cards = build_cards(st, topo, incoming_hwnds);
        let badges = build_badge_inputs(st, incoming_hwnds);
        let hover_t = st
            .hover_springs
            .get(monitor)
            .and_then(|arr| arr.get(inc_slot))
            .map_or(0.0, |s| s.value);
        let custom_in = build_incoming_fan_specs(
            st,
            monitor,
            topo,
            bounds,
            local_slot,
            hover_t,
            &cards,
            &badges,
        );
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
            (!custom_in.is_empty()).then_some(custom_in.as_slice()),
        );
    }
}

#[inline]
fn offset_slot_to_monitor(bounds: SidebarWindowBoundsDip, local_slot: Rect2D) -> Rect2D {
    Rect2D::from_xywh(
        bounds.rect_dip.left + local_slot.left,
        bounds.rect_dip.top + local_slot.top,
        local_slot.width(),
        local_slot.height(),
    )
}

#[allow(clippy::too_many_arguments)]
fn build_incoming_fan_specs(
    st: &OrchestratorState,
    monitor: &str,
    topo: &MonitorStageTopology,
    bounds: SidebarWindowBoundsDip,
    local_slot: Rect2D,
    hover_t: f32,
    cards_front_to_back: &[StageCardInput],
    badges_front_to_back: &[StageBadgeInput],
) -> Vec<CustomCardFlightSpec> {
    let vis_len = cards_front_to_back.len().min(STAGE_GROUP_MAX_VISIBLE_CARDS);
    if vis_len == 0 {
        return Vec::new();
    }
    let visible_front = &cards_front_to_back[..vis_len];
    let fallback_solved = solve_resting_group_for_cards(
        topo,
        bounds,
        local_slot,
        hover_t,
        visible_front,
        badges_front_to_back,
        st.engine.config.anim_mode,
    );

    // Emit in painter's order (deepest card first, `card_index == 0` frontmost last).
    let mut specs = Vec::with_capacity(vis_len);
    for (card_index, card_in) in visible_front.iter().enumerate().rev() {
        let snap_opt = st
            .anim_states
            .get(monitor)
            .and_then(|a| a.last_card_poses.get(&card_in.hwnd).copied());
        if let Some(snap) = snap_opt {
            specs.push(spec_from_pose_snapshot(card_in.hwnd, card_index, snap));
        } else if let Some(solved_card) = fallback_solved
            .cards
            .iter()
            .find(|sc| sc.hwnd == card_in.hwnd)
        {
            specs.push(spec_from_solved_fan_card(bounds, card_index, solved_card));
        }
    }
    let _ = STAGE_BADGE_QUAD_PAD_RATIO;
    specs
}

#[allow(clippy::too_many_arguments)]
fn build_outgoing_fan_specs(
    st: &mut OrchestratorState,
    monitor: &str,
    topo: &MonitorStageTopology,
    bounds: SidebarWindowBoundsDip,
    local_slot: Rect2D,
    dst_sid: Option<shell_ui::StageId>,
    flying_cards_front: &[StageCardInput],
    flying_badges_front: &[StageBadgeInput],
) -> Vec<CustomCardFlightSpec> {
    if flying_cards_front.is_empty() {
        return Vec::new();
    }
    // Solve resting stack against the full destination group when joining an existing sidebar slot.
    let full_group_hwnds_back: Vec<isize> = dst_sid
        .and_then(|sid| {
            st.engine
                .workspaces
                .get(monitor)
                .and_then(|ws| ws.groups.get(&sid))
                .map(|g| g.windows.clone())
        })
        .unwrap_or_else(|| flying_cards_front.iter().rev().map(|c| c.hwnd).collect());

    let start = full_group_hwnds_back
        .len()
        .saturating_sub(STAGE_GROUP_MAX_VISIBLE_CARDS);
    let vis_group_back = &full_group_hwnds_back[start..];
    let mut fan_inputs = Vec::with_capacity(vis_group_back.len());
    for &h in vis_group_back {
        let desk_rect = flying_cards_front
            .iter()
            .find(|c| c.hwnd == h)
            .map(|c| c.desktop_rect_dip)
            .or_else(|| st.engine.windows.get(&h).map(|r| r.desktop_rect_dip))
            .unwrap_or(local_slot);
        let app_key = st
            .engine
            .windows
            .get(&h)
            .map(|r| r.app_key.clone())
            .unwrap_or_default();
        let slice_idx = flying_cards_front
            .iter()
            .position(|c| c.hwnd == h)
            .and_then(|idx| flying_badges_front.get(idx))
            .map(|b| b.slice_idx)
            .unwrap_or_else(|| {
                st.icons
                    .resolve_or_enqueue(&st.gpu, &app_key, h, &st._icon_worker)
            });
        fan_inputs.push(StageFanCardInput {
            hwnd: h,
            app_key,
            slice_idx,
            desktop_rect_dip: desk_rect,
            pick_t: 0.0,
            drop_dx: 0.0,
            drop_dy: 0.0,
            drop_scale: 0.0,
        });
    }

    let rest_view_w = STAGE_SIDEBAR_WINDOW_WIDTH_DIP.min(topo.monitor_rect_dip.width().max(192.0));
    let solved = solve_stage_fan_group(
        &fan_inputs,
        StageFanGroupParams {
            view_w_dip: rest_view_w,
            slot_rect: local_slot,
            edge: topo.edge,
            anim_mode: st.engine.config.anim_mode,
            hover_t: 0.0,
            fan_t: 0.0,
            mag_t: 0.0,
            is_hovered: false,
            hovered_hwnd: None,
        },
    );

    let vis_fly = &flying_cards_front[..flying_cards_front.len().min(STAGE_GROUP_MAX_VISIBLE_CARDS)];
    let mut specs = Vec::with_capacity(vis_fly.len());
    for (fly_idx, fc) in vis_fly.iter().enumerate().rev() {
        if let Some(sc) = solved.cards.iter().find(|c| c.hwnd == fc.hwnd) {
            specs.push(spec_from_solved_fan_card(bounds, fly_idx, sc));
        }
    }
    specs
}

fn solve_resting_group_for_cards(
    topo: &MonitorStageTopology,
    bounds: SidebarWindowBoundsDip,
    local_slot: Rect2D,
    hover_t: f32,
    visible_front: &[StageCardInput],
    badges_front: &[StageBadgeInput],
    anim_mode: shell_ui::StageAnimMode,
) -> shell_ui::StageFanGroupSolved {
    let mut fan_inputs = Vec::with_capacity(visible_front.len());
    for (idx_front, c) in visible_front.iter().enumerate().rev() {
        let (app_key, slice_idx) = badges_front
            .get(idx_front)
            .map(|b| (b.app_key.clone(), b.slice_idx))
            .unwrap_or_default();
        fan_inputs.push(StageFanCardInput {
            hwnd: c.hwnd,
            app_key,
            slice_idx,
            desktop_rect_dip: c.desktop_rect_dip,
            pick_t: 0.0,
            drop_dx: 0.0,
            drop_dy: 0.0,
            drop_scale: 0.0,
        });
    }
    solve_stage_fan_group(
        &fan_inputs,
        StageFanGroupParams {
            view_w_dip: bounds.rect_dip.width().max(192.0),
            slot_rect: local_slot,
            edge: topo.edge,
            anim_mode,
            hover_t,
            fan_t: 0.0,
            mag_t: 0.0,
            is_hovered: false,
            hovered_hwnd: None,
        },
    )
}

fn spec_from_pose_snapshot(
    hwnd: isize,
    card_index: usize,
    snap: CardPoseSnapshotDip,
) -> CustomCardFlightSpec {
    let mut pose = snap.pose;
    pose.pivot[0] += snap.mon_cx - snap.local_cx;
    pose.pivot[1] += snap.mon_cy - snap.local_cy;
    let badges = if snap.icon_opacity > 0.01 {
        vec![StageBadgeLayout {
            slice_idx: snap.icon_slice_idx,
            badge_rank: 0,
            center_rel_pivot: snap.icon_rel_pivot,
            size_dip: snap.icon_size_dip,
        }]
    } else {
        Vec::new()
    };
    CustomCardFlightSpec {
        pose,
        card: StageCardLayout {
            hwnd,
            card_index,
            center_rel_pivot: snap.center_rel_pivot,
            width_dip: snap.w,
            height_dip: snap.h,
            dim_alpha: snap.dim_alpha,
        },
        badges,
    }
}

fn spec_from_solved_fan_card(
    bounds: SidebarWindowBoundsDip,
    card_index: usize,
    sc: &shell_ui::StageFanCardSolved,
) -> CustomCardFlightSpec {
    let pose = GroupPose3D {
        pivot: [
            bounds.rect_dip.left + sc.pose.pivot[0],
            bounds.rect_dip.top + sc.pose.pivot[1],
            sc.pose.pivot[2],
        ],
        theta_y_rad: sc.pose.theta_y_rad,
        group_scale: sc.pose.group_scale,
        group_tx: sc.pose.group_tx,
    };
    let badges = if sc.icon.opacity > 0.01 {
        vec![StageBadgeLayout {
            slice_idx: sc.icon.slice_idx,
            badge_rank: sc.icon.cluster_idx,
            center_rel_pivot: sc.icon.center_rel_pivot,
            size_dip: sc.icon.size_dip,
        }]
    } else {
        Vec::new()
    };
    CustomCardFlightSpec {
        pose,
        card: StageCardLayout {
            hwnd: sc.hwnd,
            card_index,
            center_rel_pivot: sc.center_rel_pivot,
            width_dip: sc.width_dip,
            height_dip: sc.height_dip,
            dim_alpha: sc.dim_alpha,
        },
        badges,
    }
}

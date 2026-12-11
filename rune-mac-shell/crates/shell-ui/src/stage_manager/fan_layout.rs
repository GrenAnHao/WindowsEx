//! 1:1 port of the `macos_3d_1.html` sidebar group layout solver:
//! - Three spatial modes (`Native` restrained 3D parallax, `Strip` horizontal linear fan, `Arc` 3D curved fan)
//! - Pivot migration from screen-edge inset (`18.0 DIP`) toward each card's center as `fan_t -> 1.0`
//! - Independent 1:1 app icon badge separation (stacked foreground badges -> per-card corner badges)
//! - Static/expanded AABB hysteresis hit-testing decoupled from 3D perspective transforms
//! - Zero blue selection boxes (pure physical spring lift + white glass rim highlight)

use super::fsm_types::StageAnimMode;
use super::layout::{
    STAGE_GROUP_MAX_VISIBLE_CARDS, fit_aspect_into_box, lerp,
};
use super::matrix3d::{
    GroupPose3D, Rect2D, STAGE_SIDEBAR_WINDOW_WIDTH_DIP, SidebarEdge,
};

/// Resting base card width in DIPs (`144.0`, 1:1 with `macos_3d_1.html`).
pub const STAGE_FAN_CARD_BASE_W_DIP: f32 = 144.0;
/// Resting base card height in DIPs (`96.0`, 1:1 with `macos_3d_1.html`).
pub const STAGE_FAN_CARD_BASE_H_DIP: f32 = 96.0;
/// Distance from screen edge to the resting 3D Y-rotation pivot in DIPs (`18.0`).
pub const STAGE_FAN_EDGE_PIVOT_INSET_DIP: f32 = 18.0;
/// Resting card center distance from the screen edge in DIPs (`102.0`).
pub const STAGE_FAN_BASE_CENTER_INSET_DIP: f32 = 102.0;
/// Minimum horizontal pull distance from the screen edge before dragging a sidebar card onto desktop.
pub const STAGE_SIDEBAR_DRAG_TO_DESKTOP_DIST_DIP: f32 = 235.0;
/// Vertical snap magnet tolerance around another sidebar group center during same-side drag.
pub const STAGE_SIDEBAR_DRAG_MAGNET_Y_DIP: f32 = 46.0;
/// Width of the subtle translucent white hairline divider when dropping into a sidebar gap.
pub const STAGE_SIDEBAR_GAP_DIVIDER_W_DIP: f32 = 108.0;

#[inline]
pub fn sidebar_edge_pivot_x_dip(view_w_dip: f32, edge: SidebarEdge) -> f32 {
    match edge {
        SidebarEdge::Left => STAGE_FAN_EDGE_PIVOT_INSET_DIP,
        SidebarEdge::Right => (view_w_dip - STAGE_FAN_EDGE_PIVOT_INSET_DIP).max(0.0),
    }
}

#[inline]
pub fn sidebar_base_center_x_dip(view_w_dip: f32, edge: SidebarEdge) -> f32 {
    match edge {
        SidebarEdge::Left => STAGE_FAN_BASE_CENTER_INSET_DIP,
        SidebarEdge::Right => (view_w_dip - STAGE_FAN_BASE_CENTER_INSET_DIP).max(0.0),
    }
}

/// Computes the discrete `StageSidebarWindow` width required when a multi-window group fans out,
/// staying at `192.0 DIP` at rest / in `Native` mode so center-screen input never hits an expanded box.
pub fn compute_expanded_sidebar_width_dip(
    max_group_windows: usize,
    mode: StageAnimMode,
    monitor_w_dip: f32,
) -> f32 {
    let n = max_group_windows.min(STAGE_GROUP_MAX_VISIBLE_CARDS);
    if !mode.expand_on_hover() || n <= 1 {
        return STAGE_SIDEBAR_WINDOW_WIDTH_DIP.min(monitor_w_dip.max(STAGE_SIDEBAR_WINDOW_WIDTH_DIP));
    }
    let extra_reach = ((n - 1) as f32) * mode.step_x_dip() + 56.0;
    let desired = STAGE_SIDEBAR_WINDOW_WIDTH_DIP + extra_reach;
    desired.min((monitor_w_dip * 0.78).max(STAGE_SIDEBAR_WINDOW_WIDTH_DIP))
}

#[derive(Clone, Debug, PartialEq)]
pub struct StageFanCardInput {
    pub hwnd: isize,
    pub app_key: String,
    pub slice_idx: u32,
    pub desktop_rect_dip: Rect2D,
    pub pick_t: f32,
    pub drop_dx: f32,
    pub drop_dy: f32,
    pub drop_scale: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StageFanGroupParams {
    pub view_w_dip: f32,
    pub slot_rect: Rect2D,
    pub edge: SidebarEdge,
    pub anim_mode: StageAnimMode,
    pub hover_t: f32,
    pub fan_t: f32,
    pub mag_t: f32,
    pub is_hovered: bool,
    pub hovered_hwnd: Option<isize>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StageFanIconSolved {
    pub slice_idx: u32,
    pub cluster_idx: usize,
    pub pose: GroupPose3D,
    pub center_rel_pivot: [f32; 3],
    pub size_dip: f32,
    pub opacity: f32,
    pub painter_key: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StageFanCardSolved {
    pub hwnd: isize,
    pub stack_idx: usize,
    pub display_order: usize,
    pub pose: GroupPose3D,
    pub center_rel_pivot: [f32; 3],
    pub width_dip: f32,
    pub height_dip: f32,
    pub dim_alpha: f32,
    pub border_alpha: f32,
    pub side_hit_rect: Rect2D,
    pub icon: StageFanIconSolved,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StageFanGroupSolved {
    pub hit_box: Rect2D,
    pub expanded_hit_box: Rect2D,
    pub is_fan_active: bool,
    pub cards: Vec<StageFanCardSolved>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StageFanWindowHitPx {
    pub hwnd: isize,
    pub cx_px: f32,
    pub cy_px: f32,
    pub rect_px: (i32, i32, i32, i32),
}

#[derive(Clone, Debug, PartialEq)]
pub struct StageFanHitSlotPx {
    pub is_fan_active: bool,
    pub hit_box_px: (i32, i32, i32, i32),
    pub expanded_hit_box_px: (i32, i32, i32, i32),
    pub windows: Vec<StageFanWindowHitPx>,
}

/// Solves 1:1 `macos_3d_1.html` sidebar poses and per-card badges for `cards_back_to_front`
/// (last element = frontmost window in the group). Returns cards in back-to-front order.
pub fn solve_stage_fan_group(
    cards_back_to_front: &[StageFanCardInput],
    params: StageFanGroupParams,
) -> StageFanGroupSolved {
    let start_idx = cards_back_to_front
        .len()
        .saturating_sub(STAGE_GROUP_MAX_VISIBLE_CARDS);
    let visible = &cards_back_to_front[start_idx..];
    let edge_pivot_x = sidebar_edge_pivot_x_dip(params.view_w_dip, params.edge);
    let base_center_x = sidebar_base_center_x_dip(params.view_w_dip, params.edge);
    let slot_cy = params.slot_rect.center_y();
    let half_h = (params.slot_rect.height() * 0.5 + 3.0).min(58.0);
    let hit_box = Rect2D {
        left: (base_center_x - 84.0).max(0.0),
        top: slot_cy - half_h,
        right: (base_center_x + 84.0).min(params.view_w_dip.max(192.0)),
        bottom: slot_cy + half_h,
    };

    if visible.is_empty() {
        return StageFanGroupSolved {
            hit_box,
            expanded_hit_box: hit_box,
            is_fan_active: false,
            cards: Vec::new(),
        };
    }

    let win_count = visible.len();
    let ht = params.hover_t;
    let fan_t = if params.anim_mode.expand_on_hover() && win_count > 1 {
        params.fan_t
    } else {
        0.0
    };
    let mag_t = params.mag_t;
    let sign = params.edge.dir();
    let is_fan_active = params.anim_mode.expand_on_hover()
        && win_count > 1
        && ((params.is_hovered) || fan_t > 0.15);

    let unique_apps = collect_unique_app_keys_front_to_back(visible);
    let base_deg = 15.0 + (8.5 - 15.0) * ht;
    let group_rot_rad = sign * base_deg.to_radians() * (1.0 - 0.55 * fan_t);
    let group_tx = sign * (6.0 * ht + 5.0 * mag_t);
    let group_scale = 1.0 + 0.045 * ht * (1.0 - fan_t) + 0.075 * mag_t;

    let front_card = visible.last().expect("visible non-empty");
    let (front_fit_w, front_fit_h) = fit_aspect_into_box(
        front_card.desktop_rect_dip.width().max(120.0),
        front_card.desktop_rect_dip.height().max(90.0),
        STAGE_FAN_CARD_BASE_W_DIP * group_scale.max(0.55),
        STAGE_FAN_CARD_BASE_H_DIP * group_scale.max(0.55),
    );

    let mut solved_cards = Vec::with_capacity(win_count);
    let mut min_y = hit_box.top - 16.0;
    let mut max_y = hit_box.bottom + 26.0;

    for (k, card) in visible.iter().enumerate() {
        let solved = solve_single_fan_card(
            visible,
            &unique_apps,
            k,
            card,
            &FanGroupConstants {
                edge_pivot_x,
                base_center_x,
                slot_cy,
                sign,
                ht,
                fan_t,
                mag_t,
                group_rot_rad,
                group_tx,
                group_scale,
                front_fit_w,
                front_fit_h,
                anim_mode: params.anim_mode,
                is_hovered: params.is_hovered,
                hovered_hwnd: params.hovered_hwnd,
            },
        );
        min_y = min_y.min(solved.side_hit_rect.top - 16.0);
        max_y = max_y.max(solved.side_hit_rect.bottom + 26.0);
        solved_cards.push(solved);
    }

    let fan_hit_scale = if params.is_hovered && params.anim_mode.expand_on_hover() && win_count > 1 {
        fan_t.clamp(0.0, 1.05).max(1.0)
    } else {
        fan_t.clamp(0.0, 1.05)
    };
    let extra_reach = if win_count > 1 && params.anim_mode.expand_on_hover() && fan_hit_scale > 0.02
    {
        ((win_count - 1) as f32 * params.anim_mode.step_x_dip() + 34.0) * fan_hit_scale
    } else {
        0.0
    };
    let expanded_hit_box = match params.edge {
        SidebarEdge::Right => Rect2D {
            left: (hit_box.left - extra_reach).max(0.0),
            top: min_y,
            right: (hit_box.right + 8.0).min(params.view_w_dip),
            bottom: max_y,
        },
        SidebarEdge::Left => Rect2D {
            left: (hit_box.left - 8.0).max(0.0),
            top: min_y,
            right: (hit_box.right + extra_reach).min(params.view_w_dip),
            bottom: max_y,
        },
    };

    StageFanGroupSolved {
        hit_box,
        expanded_hit_box,
        is_fan_active,
        cards: solved_cards,
    }
}

struct FanGroupConstants {
    edge_pivot_x: f32,
    base_center_x: f32,
    slot_cy: f32,
    sign: f32,
    ht: f32,
    fan_t: f32,
    mag_t: f32,
    group_rot_rad: f32,
    group_tx: f32,
    group_scale: f32,
    front_fit_w: f32,
    front_fit_h: f32,
    anim_mode: StageAnimMode,
    is_hovered: bool,
    hovered_hwnd: Option<isize>,
}

fn solve_single_fan_card(
    visible: &[StageFanCardInput],
    unique_apps: &[String],
    k: usize,
    card: &StageFanCardInput,
    c: &FanGroupConstants,
) -> StageFanCardSolved {
    let win_count = visible.len();
    let stack_idx = (win_count - 1) - k;
    let stack_f = stack_idx as f32;
    let order_f = k as f32;
    let pt = card.pick_t;

    let rest_scale = (1.0 - 0.055 * stack_f) * c.group_scale;
    let rest_ox = c.sign * (7.5 * stack_f) + c.group_tx;
    let rest_oy = -6.5 * stack_f;
    let rest_oz = -14.0 * stack_f + 10.0 * c.mag_t;

    let fan_active = win_count > 1 && c.fan_t > 0.001 && c.anim_mode.expand_on_hover();
    let (c_scale, ox, oy, oz, dim_alpha, card_rot_rad, card_pivot_x) = if fan_active {
        let fan_c = c.fan_t.clamp(0.0, 1.0);
        let (c_scale_solved, ox, oy, oz, card_rot_rad) = match c.anim_mode {
            StageAnimMode::Arc => {
                let mid = (win_count - 1) as f32 * 0.5;
                let rel = order_f - mid;
                let exp_scale = 1.01 + 0.07 * pt;
                let c_scale = lerp(rest_scale, exp_scale, c.fan_t);
                let exp_ox = c.sign * (12.0 + order_f * 148.0);
                let ox = lerp(rest_ox, exp_ox, c.fan_t);
                let arc_oy = rel * 20.0 + rel.abs() * 5.0 - 6.0 * pt;
                let oy = lerp(rest_oy, arc_oy, c.fan_t);
                let exp_oz = ((win_count - 1 - k) as f32) * 8.0 + 22.0 * pt;
                let oz = lerp(rest_oz, exp_oz, c.fan_t);
                let arc_tilt =
                    c.sign * ((7.0 + order_f * 3.8).to_radians()) * (1.0 - 0.55 * pt);
                let rot = c.group_rot_rad + (arc_tilt - c.group_rot_rad) * fan_c;
                (c_scale, ox, oy, oz, rot)
            }
            StageAnimMode::Strip | StageAnimMode::Native => {
                let exp_scale = 1.02 + 0.07 * pt;
                let c_scale = lerp(rest_scale, exp_scale, c.fan_t);
                let exp_ox = c.sign * (10.0 + order_f * 166.0);
                let ox = lerp(rest_ox, exp_ox, c.fan_t);
                let exp_oy = -5.5 * pt;
                let oy = rest_oy * (1.0 - fan_c) + exp_oy;
                let exp_oz = 22.0 * pt;
                let oz = rest_oz * (1.0 - fan_c) + exp_oz;
                let rot = c.group_rot_rad * (1.0 - 0.65 * pt);
                (c_scale, ox, oy, oz, rot)
            }
        };
        let base_dim = (0.12 * stack_f).min(0.36);
        let other_picked =
            c.is_hovered && c.hovered_hwnd.is_some() && c.hovered_hwnd != Some(card.hwnd);
        let dim = base_dim * (1.0 - fan_c) + if other_picked { 0.16 * fan_c } else { 0.0 };
        let target_cx = c.base_center_x + ox;
        let pivot_x = c.edge_pivot_x + (target_cx - c.edge_pivot_x) * fan_c;
        (c_scale_solved, ox, oy, oz, dim, card_rot_rad, pivot_x)
    } else {
        let cs = rest_scale + (0.015 * stack_f) * c.ht;
        let ox = rest_ox + c.sign * (4.5 * stack_f) * c.ht;
        let oy = rest_oy - (3.2 * stack_f) * c.ht;
        let oz = rest_oz - (5.5 * stack_f) * c.ht;
        let dim = (0.12 * stack_f).min(0.36) * (1.0 - 0.38 * c.ht);
        (cs, ox, oy, oz, dim, c.group_rot_rad, c.edge_pivot_x)
    };

    let drop_mult = (1.0 + card.drop_scale).max(0.25);
    let final_cx = c.base_center_x + ox + card.drop_dx;
    let final_cy = c.slot_cy + oy + card.drop_dy;
    let (fit_w, fit_h) = fit_aspect_into_box(
        card.desktop_rect_dip.width().max(120.0),
        card.desktop_rect_dip.height().max(90.0),
        STAGE_FAN_CARD_BASE_W_DIP * c_scale.max(0.55) * drop_mult,
        STAGE_FAN_CARD_BASE_H_DIP * c_scale.max(0.55) * drop_mult,
    );
    let border_alpha = (0.28 + 0.14 * c.ht + 0.18 * pt + 0.22 * c.mag_t).min(0.68);
    let side_hit_rect = Rect2D {
        left: final_cx - fit_w * 0.5,
        top: final_cy - fit_h * 0.5,
        right: final_cx + fit_w * 0.5,
        bottom: final_cy + fit_h * 0.5,
    };
    let pose = GroupPose3D {
        pivot: [card_pivot_x, c.slot_cy, 0.0],
        theta_y_rad: card_rot_rad,
        group_scale: 1.0,
        group_tx: 0.0,
    };

    let icon = solve_card_badge_icon(
        visible,
        unique_apps,
        k,
        card,
        c,
        final_cx,
        final_cy,
        fit_w,
        fit_h,
        oz,
        card_pivot_x,
        card_rot_rad,
    );

    StageFanCardSolved {
        hwnd: card.hwnd,
        stack_idx,
        display_order: k,
        pose,
        center_rel_pivot: [final_cx - card_pivot_x, final_cy - c.slot_cy, oz],
        width_dip: fit_w,
        height_dip: fit_h,
        dim_alpha,
        border_alpha,
        side_hit_rect,
        icon,
    }
}

#[allow(clippy::too_many_arguments)]
fn solve_card_badge_icon(
    visible: &[StageFanCardInput],
    unique_apps: &[String],
    k: usize,
    card: &StageFanCardInput,
    c: &FanGroupConstants,
    final_cx: f32,
    final_cy: f32,
    final_w: f32,
    final_h: f32,
    oz: f32,
    card_pivot_x: f32,
    card_rot_rad: f32,
) -> StageFanIconSolved {
    let raw_app_idx = unique_apps
        .iter()
        .position(|a| a == &card.app_key)
        .unwrap_or(0);
    let cluster_idx = raw_app_idx.min(2);
    let is_duplicate_in_collapsed = visible[k + 1..]
        .iter()
        .any(|upper| !card.app_key.is_empty() && upper.app_key == card.app_key);

    let ci_f = cluster_idx as f32;
    let cluster_x = c.base_center_x + c.group_tx - c.sign * (c.front_fit_w * 0.46)
        + c.sign * (ci_f * 15.0)
        - c.sign * 2.5 * c.ht;
    let cluster_y = c.slot_cy + c.front_fit_h * 0.42 + ci_f * 3.2 + 2.0 * c.ht;
    let cluster_size = (32.0 - ci_f * 2.6) * (1.0 + 0.04 * c.ht + 0.06 * c.mag_t);

    let indiv_x = final_cx - c.sign * (final_w * 0.46);
    let indiv_y = final_cy + final_h * 0.42;
    let indiv_size = 30.0 * (1.0 + 0.06 * card.pick_t);

    let icon_lerp = if visible.len() > 1 && c.anim_mode.expand_on_hover() {
        c.fan_t.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let icon_cx = lerp(cluster_x, indiv_x, icon_lerp) + card.drop_dx;
    let icon_cy = lerp(cluster_y, indiv_y, icon_lerp) + card.drop_dy;
    let icon_size = lerp(cluster_size, indiv_size, icon_lerp);

    let collapsed_z = 24.0 - ci_f * 2.5 + 10.0 * c.mag_t;
    let expanded_z = oz + 22.0;
    let icon_z = lerp(collapsed_z, expanded_z, icon_lerp);

    let collapsed_opacity = if card.app_key.is_empty() || is_duplicate_in_collapsed || raw_app_idx >= 3 {
        0.0
    } else {
        1.0
    };
    let opacity = lerp(collapsed_opacity, 1.0, (icon_lerp * 1.4).min(1.0));
    let painter_key = 30.0 + (3 - cluster_idx) as f32 * 2.0 + (k as f32) * 0.1;

    StageFanIconSolved {
        slice_idx: card.slice_idx,
        cluster_idx,
        pose: GroupPose3D {
            pivot: [card_pivot_x, c.slot_cy, 0.0],
            theta_y_rad: card_rot_rad,
            group_scale: 1.0,
            group_tx: 0.0,
        },
        center_rel_pivot: [icon_cx - card_pivot_x, icon_cy - c.slot_cy, icon_z],
        size_dip: icon_size,
        opacity,
        painter_key,
    }
}

fn collect_unique_app_keys_front_to_back(visible: &[StageFanCardInput]) -> Vec<String> {
    let mut out = Vec::new();
    for card in visible.iter().rev() {
        if !card.app_key.is_empty() && !out.contains(&card.app_key) {
            out.push(card.app_key.clone());
        }
    }
    out
}

/// Static/expanded AABB hysteresis hit-testing with nearest-center sub-card selection
/// when `is_fan_active` (`1:1` with `hitTestSidebar` in `macos_3d_1.html`).
pub fn hit_test_sidebar_fan_px(
    slots: &[StageFanHitSlotPx],
    currently_hovered: Option<usize>,
    client_x_px: i32,
    client_y_px: i32,
    expand_on_hover: bool,
    dpi_scale: f32,
) -> Option<(usize, Option<isize>)> {
    let s = dpi_scale.max(0.5);
    let pad_cur = (8.0 * s).round() as i32;
    let pad_other = (3.0 * s).round() as i32;
    let pad_card_cur = (6.0 * s).round() as i32;
    let pad_card_other = (4.0 * s).round() as i32;

    if let Some(cur_idx) = currently_hovered
        && let Some(slot) = slots.get(cur_idx)
    {
        let box_px = if slot.is_fan_active {
            slot.expanded_hit_box_px
        } else {
            slot.hit_box_px
        };
        if point_in_px_box(client_x_px, client_y_px, box_px, pad_cur) {
            let picked = pick_fan_window_px(
                slot,
                client_x_px,
                client_y_px,
                expand_on_hover,
                pad_card_cur,
            );
            return Some((cur_idx, picked));
        }
    }

    for (idx, slot) in slots.iter().enumerate() {
        let box_px = if slot.is_fan_active {
            slot.expanded_hit_box_px
        } else {
            slot.hit_box_px
        };
        if point_in_px_box(client_x_px, client_y_px, box_px, pad_other) {
            let picked = pick_fan_window_px(
                slot,
                client_x_px,
                client_y_px,
                expand_on_hover,
                pad_card_other,
            );
            return Some((idx, picked));
        }
    }
    None
}

fn pick_fan_window_px(
    slot: &StageFanHitSlotPx,
    x: i32,
    y: i32,
    expand_on_hover: bool,
    pad: i32,
) -> Option<isize> {
    if !expand_on_hover || !slot.is_fan_active || slot.windows.len() <= 1 {
        return None;
    }
    let mut best_hwnd = None;
    let mut best_dist_sq = f32::INFINITY;
    for win in &slot.windows {
        if point_in_px_box(x, y, win.rect_px, pad) {
            let dx = x as f32 - win.cx_px;
            let dy = y as f32 - win.cy_px;
            let d2 = dx * dx + dy * dy;
            if d2 < best_dist_sq {
                best_dist_sq = d2;
                best_hwnd = Some(win.hwnd);
            }
        }
    }
    best_hwnd
}

#[inline]
fn point_in_px_box(x: i32, y: i32, b: (i32, i32, i32, i32), pad: i32) -> bool {
    x >= b.0 - pad && x <= b.2 + pad && y >= b.1 - pad && y <= b.3 + pad
}

//! Dual-mode multi-card parallax solver, overlapping badge layout, static AABB hysteresis
//! hit-testing, and asymmetric bidirectional 3D flight endpoints.

use std::collections::HashSet;
use std::f32::consts::PI;

use super::matrix3d::{
    GroupPose3D, Rect2D, STAGE_HOVER_HYSTERESIS_PAD_DIP, STAGE_PERSPECTIVE_D_DIP, SidebarEdge,
    compute_group_pivot,
};

/// Maximum stacked 3D window cards drawn inside a single sidebar slot (`5`).
pub const STAGE_GROUP_MAX_VISIBLE_CARDS: usize = 5;
/// Maximum deduplicated app icon badges drawn at the corner of a sidebar group (`4`).
pub const STAGE_GROUP_MAX_VISIBLE_BADGES: usize = 4;
/// Normalized flight progress threshold (`>= 0.985`) snapping landing geometry to integer pixels.
pub const STAGE_FLIGHT_PIXEL_SNAP_TC: f32 = 0.985;
/// Maximum spring velocity magnitude eligible to snap to exact integer desktop pixels before commit.
pub const STAGE_FLIGHT_PIXEL_SNAP_VEL_EPS: f32 = 0.12;
/// Inner usable card area width inside a compact sidebar slot (`142.0 DIP`).
pub const STAGE_SLOT_INNER_W_DIP: f32 = 142.0;
/// Inner usable card area height inside a compact sidebar slot (`94.0 DIP`).
pub const STAGE_SLOT_INNER_H_DIP: f32 = 94.0;
/// Pairwise desktop window center distance threshold triggering Mode B layout (`120.0 DIP`).
pub const STAGE_MODE_B_THRESHOLD_DIP: f32 = 120.0;
/// Minimum card width protection in Mode B (`56.0 DIP`).
pub const STAGE_MODE_B_MIN_CARD_W_DIP: f32 = 56.0;
/// Minimum card height protection in Mode B (`42.0 DIP`).
pub const STAGE_MODE_B_MIN_CARD_H_DIP: f32 = 42.0;
/// Card corner radius while docked in the sidebar (`11.0 DIP`).
pub const STAGE_CARD_CORNER_RADIUS_SIDE_DIP: f32 = 11.0;
/// Native Windows 11 DWM desktop corner radius (`8.0 DIP`).
pub const STAGE_CARD_CORNER_RADIUS_DESK_DIP: f32 = 8.0;
/// Uniform card quad apron margin for 1px analytical AA and soft shadows (`26.0 DIP`).
pub const STAGE_CARD_SHADOW_MARGIN_DIP: f32 = 26.0;
/// Uniform app badge quad apron margin (`6.0 DIP`).
pub const STAGE_BADGE_SHADOW_MARGIN_DIP: f32 = 6.0;
/// Quad padding ratio around app icon badges (`14%`, fragment UV in `[-0.14, 1.14]`).
pub const STAGE_BADGE_QUAD_PAD_RATIO: f32 = 0.14;

/// Multi-window card arrangement mode inside a sidebar group slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StageStackMode {
    /// Mode A: same-app or overlapping windows fanned vertically/horizontally in depth.
    ModeA,
    /// Mode B: cross-app tiled or separated windows mapped proportionally from `B_union`.
    ModeB,
}

/// Input descriptor for one window belonging to a Stage Manager group.
#[derive(Clone, Debug, PartialEq)]
pub struct StageCardInput {
    pub hwnd: isize,
    pub desktop_rect_dip: Rect2D,
}

/// Solved 3D local card geometry relative to the group's rotation pivot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StageCardLayout {
    pub hwnd: isize,
    /// Visual stacking index (`0` = frontmost active window in the group).
    pub card_index: usize,
    pub center_rel_pivot: [f32; 3],
    pub width_dip: f32,
    pub height_dip: f32,
    pub dim_alpha: f32,
}

/// Input descriptor for resolving an app badge icon (ordered frontmost window first).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StageBadgeInput {
    pub app_key: String,
    pub slice_idx: u32,
}

/// Solved positive-depth app icon badge placement relative to the group's rotation pivot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StageBadgeLayout {
    pub slice_idx: u32,
    pub badge_rank: usize,
    pub center_rel_pivot: [f32; 3],
    pub size_dip: f32,
}

/// Evaluates Mode A vs Mode B and solves up to 5 stacked cards, returned in **painter's order**
/// (deepest back card first, frontmost `card_index == 0` last).
pub fn compute_group_cards_layout(
    cards: &[StageCardInput],
    slot_rect: Rect2D,
    edge: SidebarEdge,
    hover_t: f32,
) -> (StageStackMode, Vec<StageCardLayout>) {
    let visible = &cards[..cards.len().min(STAGE_GROUP_MAX_VISIBLE_CARDS)];
    if visible.is_empty() {
        return (StageStackMode::ModeA, Vec::new());
    }

    let t = hover_t.clamp(0.0, 1.0);
    let dir = edge.dir();
    let pivot = compute_group_pivot(slot_rect, edge);
    let slot_cx = slot_rect.center_x();
    let slot_cy = slot_rect.center_y();
    let inner_w = (slot_rect.width() - 8.0).clamp(64.0, STAGE_SLOT_INNER_W_DIP);
    let inner_h = (slot_rect.height() - 14.0).clamp(48.0, STAGE_SLOT_INNER_H_DIP);

    let is_mode_b = is_spread_layout(visible);
    if !is_mode_b {
        let mut out = Vec::with_capacity(visible.len());
        for (idx, card) in visible.iter().enumerate().rev() {
            let idx_f = idx as f32;
            let scale = ((1.0 - 0.052 * idx_f) + (0.015 * idx_f) * t).max(0.55);
            let (card_w, card_h) = fit_aspect_into_box(
                card.desktop_rect_dip.width().max(120.0),
                card.desktop_rect_dip.height().max(90.0),
                inner_w * scale,
                inner_h * scale,
            );
            let offset_x = dir * (6.2 * idx_f + 4.2 * idx_f * t);
            let offset_y = (-5.2 * idx_f) + (-3.0 * idx_f * t);
            let offset_z = (-13.0 * idx_f) + (-5.5 * idx_f * t);
            let dim_alpha = if idx == 0 {
                0.0
            } else {
                (0.11 * idx_f).min(0.42) * (1.0 - 0.40 * t)
            };
            out.push(StageCardLayout {
                hwnd: card.hwnd,
                card_index: idx,
                center_rel_pivot: [
                    slot_cx - pivot[0] + offset_x,
                    slot_cy - pivot[1] + offset_y,
                    offset_z,
                ],
                width_dip: card_w,
                height_dip: card_h,
                dim_alpha,
            });
        }
        return (StageStackMode::ModeA, out);
    }

    // Mode B: joint desktop bounding box `B_union` mapped proportionally into the slot box.
    let union = compute_union_rect(visible);
    let union_w = union.width().max(1.0);
    let union_h = union.height().max(1.0);
    let map_scale = (inner_w / union_w).min(inner_h / union_h);
    let union_cx = union.center_x();
    let union_cy = union.center_y();
    let slot_w = slot_rect.width().max(inner_w);
    let slot_h = slot_rect.height().max(inner_h);

    let mut out = Vec::with_capacity(visible.len());
    for (idx, card) in visible.iter().enumerate().rev() {
        let idx_f = idx as f32;
        let raw_w = (card.desktop_rect_dip.width().max(1.0) * map_scale).min(inner_w);
        let raw_h = (card.desktop_rect_dip.height().max(1.0) * map_scale).min(inner_h);
        let up = (STAGE_MODE_B_MIN_CARD_W_DIP / raw_w.max(1.0))
            .max(STAGE_MODE_B_MIN_CARD_H_DIP / raw_h.max(1.0))
            .max(1.0);
        let card_w = (raw_w * up).min(inner_w);
        let card_h = (raw_h * up).min(inner_h);

        let raw_cx = slot_cx + (card.desktop_rect_dip.center_x() - union_cx) * map_scale;
        let raw_cy = slot_cy + (card.desktop_rect_dip.center_y() - union_cy) * map_scale;
        let max_dx = ((slot_w - card_w) * 0.5).max(0.0);
        let max_dy = ((slot_h - card_h) * 0.5).max(0.0);
        let base_cx = raw_cx.clamp(slot_cx - max_dx, slot_cx + max_dx);
        let base_cy = raw_cy.clamp(slot_cy - max_dy, slot_cy + max_dy);

        let (vx, vy) = normalize_or_default(base_cx - slot_cx, base_cy - slot_cy, dir * 0.7, -0.6);
        let delta_x = vx * (5.0 * t) + dir * 3.5 * idx_f * t;
        let delta_y = vy * (5.0 * t) - 2.5 * idx_f * t;
        let offset_z = (-9.5 * idx_f) + (-4.5 * idx_f * t);
        let dim_alpha = if idx == 0 {
            0.0
        } else {
            (0.11 * idx_f).min(0.42) * (1.0 - 0.40 * t)
        };

        out.push(StageCardLayout {
            hwnd: card.hwnd,
            card_index: idx,
            center_rel_pivot: [
                base_cx + delta_x - pivot[0],
                base_cy + delta_y - pivot[1],
                offset_z,
            ],
            width_dip: card_w,
            height_dip: card_h,
            dim_alpha,
        });
    }
    (StageStackMode::ModeB, out)
}

/// Deduplicates up to 4 distinct applications from top-to-bottom and positions positive-depth app
/// icon badges mirrored cleanly along `edge` (returned back-to-front in painter's order).
pub fn compute_group_badges_layout(
    badges: &[StageBadgeInput],
    slot_rect: Rect2D,
    edge: SidebarEdge,
    hover_t: f32,
) -> Vec<StageBadgeLayout> {
    compute_group_badges_layout_with_card(badges, slot_rect, edge, hover_t, None)
}

/// Like [`compute_group_badges_layout`], anchoring the foreground badges tightly against `top_card`'s
/// actual fitted aspect-ratio corner when provided.
pub fn compute_group_badges_layout_with_card(
    badges: &[StageBadgeInput],
    slot_rect: Rect2D,
    edge: SidebarEdge,
    hover_t: f32,
    top_card: Option<&StageCardLayout>,
) -> Vec<StageBadgeLayout> {
    let mut seen = HashSet::new();
    let mut unique = Vec::with_capacity(STAGE_GROUP_MAX_VISIBLE_BADGES);
    for b in badges {
        if b.app_key.is_empty() {
            continue;
        }
        if seen.insert(b.app_key.as_str()) {
            unique.push(b.slice_idx);
            if unique.len() >= STAGE_GROUP_MAX_VISIBLE_BADGES {
                break;
            }
        }
    }
    if unique.is_empty() {
        return Vec::new();
    }

    let t = hover_t.clamp(0.0, 1.0);
    let dir = edge.dir();
    let pivot = compute_group_pivot(slot_rect, edge);
    let (card_left, card_right, card_bottom) = if let Some(top) = top_card {
        let cx = pivot[0] + top.center_rel_pivot[0];
        let cy = pivot[1] + top.center_rel_pivot[1];
        (
            cx - top.width_dip * 0.5,
            cx + top.width_dip * 0.5,
            cy + top.height_dip * 0.5,
        )
    } else {
        (slot_rect.left, slot_rect.right, slot_rect.bottom)
    };
    let corner_x = match edge {
        SidebarEdge::Left => card_left + 5.5,
        SidebarEdge::Right => card_right - 5.5,
    };
    let corner_y = card_bottom - 6.0;

    let mut out = Vec::with_capacity(unique.len());
    for (rank, &slice_idx) in unique.iter().enumerate().rev() {
        let rf = rank as f32;
        let size = (34.0 - rf * 3.2) * (1.0 + 0.06 * t);
        let center_x = corner_x + dir * (rf * 13.5) - 2.0 * dir * t;
        let center_y = corner_y - rf * 3.6 + 2.0 * t;
        let z = 24.0 - rf * 4.5 + 8.0 * t;
        out.push(StageBadgeLayout {
            slice_idx,
            badge_rank: rank,
            center_rel_pivot: [center_x - pivot[0], center_y - pivot[1], z],
            size_dip: size,
        });
    }
    out
}

/// Unified pure client-pixel hit-test shared by `StageSidebarWindow` mouse move, press,
/// double-click, and release events (`+6 px` hover hysteresis + corner badge overhang protection).
pub fn hit_test_sidebar_slot_px(
    slot_rects_px: &[(i32, i32, i32, i32)],
    currently_hovered: Option<usize>,
    client_x_px: i32,
    client_y_px: i32,
    edge: SidebarEdge,
    dpi_scale: f32,
) -> Option<usize> {
    let scale = dpi_scale.max(0.5);
    let h_badge_pad = (18.0 * scale).round() as i32;
    let v_badge_pad = (14.0 * scale).round() as i32;

    if let Some((idx, _)) = slot_rects_px
        .iter()
        .enumerate()
        .find(|&(_, &(l, t, r, b))| {
            client_x_px >= l && client_x_px <= r && client_y_px >= t && client_y_px <= b
        })
    {
        return Some(idx);
    }

    let in_badge_or_pad = |l: i32, t: i32, r: i32, b: i32, pad: i32| -> bool {
        let (bx_l, bx_r) = match edge {
            SidebarEdge::Left => (l - h_badge_pad, l + (48.0 * scale).round() as i32),
            SidebarEdge::Right => (r - (48.0 * scale).round() as i32, r + h_badge_pad),
        };
        let in_card_pad = client_x_px >= (l - pad)
            && client_x_px <= (r + pad)
            && client_y_px >= (t - pad)
            && client_y_px <= (b + pad);
        let in_badge = client_x_px >= bx_l
            && client_x_px <= bx_r
            && client_y_px >= (b - v_badge_pad)
            && client_y_px <= (b + v_badge_pad);
        in_card_pad || in_badge
    };

    if let Some(cur) = currently_hovered
        && let Some(&(l, t, r, b)) = slot_rects_px.get(cur)
        && in_badge_or_pad(l, t, r, b, 6)
    {
        return Some(cur);
    }

    slot_rects_px
        .iter()
        .enumerate()
        .find(|&(_, &(l, t, r, b))| in_badge_or_pad(l, t, r, b, 2))
        .map(|(idx, _)| idx)
}

/// Hit-tests static (`t = 0.0`) sidebar slot AABBs with `+4.0 DIP` hysteresis inflation around
/// `currently_hovered` to eliminate boundary oscillation.
pub fn hit_test_sidebar_slot(
    slot_rects_static: &[Rect2D],
    currently_hovered: Option<usize>,
    cursor_x_dip: f32,
    cursor_y_dip: f32,
) -> Option<usize> {
    if let Some((idx, _)) = slot_rects_static
        .iter()
        .enumerate()
        .find(|(_, rect)| rect.contains(cursor_x_dip, cursor_y_dip))
    {
        return Some(idx);
    }
    if let Some(cur) = currently_hovered
        && let Some(rect) = slot_rects_static.get(cur)
        && rect
            .expanded(STAGE_HOVER_HYSTERESIS_PAD_DIP)
            .contains(cursor_x_dip, cursor_y_dip)
    {
        return Some(cur);
    }
    None
}

/// Captured start/end geometry for bidirectional asymmetric 3D flight between sidebar and desktop.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowFlightEndpoints {
    pub hwnd: isize,
    pub card_index: usize,
    pub edge: SidebarEdge,
    pub side_pose: GroupPose3D,
    pub side_card: StageCardLayout,
    pub desk_rect_dip: Rect2D,
}

/// Evaluated GPU-ready state for one window at normalized flight coordinate `tc ∈ [0.0, 1.0]`
/// (`0.0` = sidebar state, `1.0` = desktop `DWMWA_EXTENDED_FRAME_BOUNDS` state).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowFlightSample {
    pub pose: GroupPose3D,
    pub center_rel_pivot: [f32; 3],
    pub width_dip: f32,
    pub height_dip: f32,
    pub corner_radius_dip: f32,
    pub dim_alpha: f32,
    pub border_alpha: f32,
    pub shadow_alpha: f32,
    pub badge_scale: f32,
    pub badge_opacity: f32,
}

/// Evaluates asymmetric 3D flight parameters at `tc ∈ [0.0, 1.0]` with `arc_amp = 1.0`.
pub fn evaluate_flight_frame(
    endpoints: &WindowFlightEndpoints,
    tc_raw: f32,
    is_incoming: bool,
) -> WindowFlightSample {
    evaluate_flight_frame_with_arc_amp(endpoints, tc_raw, is_incoming, 1.0)
}

/// Evaluates asymmetric 3D flight parameters with configurable Z-arc amplitude (`1.35` in `Arc` mode),
/// preserving bounded spring overshoot in position and size when `tc_raw > 1.0` or `< 0.0`.
pub fn evaluate_flight_frame_with_arc_amp(
    endpoints: &WindowFlightEndpoints,
    tc_raw: f32,
    is_incoming: bool,
    arc_amp: f32,
) -> WindowFlightSample {
    let tc_clamped = tc_raw.clamp(0.0, 1.0);
    let overshoot = if tc_raw > 1.0 {
        (tc_raw - 1.0).min(0.18)
    } else if tc_raw < 0.0 {
        tc_raw.max(-0.08)
    } else {
        0.0
    };
    let tc_pos = tc_clamped + overshoot * 0.65;
    let tc_size = tc_clamped + overshoot * 0.85;

    let rot_factor = if is_incoming {
        (1.0 - tc_clamped).powf(1.6)
    } else {
        (1.0 - tc_clamped).powf(1.5)
    };
    let rot_overshoot = if is_incoming && overshoot > 0.0 {
        -overshoot * 0.40
    } else {
        0.0
    };
    let arc = (tc_clamped * PI).sin();
    let mid_z_bias = if is_incoming {
        30.0 * arc * arc_amp
    } else {
        -44.0 * arc * arc_amp
    };

    let desk_cx = endpoints.desk_rect_dip.center_x();
    let desk_cy = endpoints.desk_rect_dip.center_y();
    let desk_w = endpoints.desk_rect_dip.width().max(1.0);
    let desk_h = endpoints.desk_rect_dip.height().max(1.0);

    let pivot = [
        lerp(endpoints.side_pose.pivot[0], desk_cx, tc_pos),
        lerp(endpoints.side_pose.pivot[1], desk_cy, tc_pos),
        0.0,
    ];
    let pose = GroupPose3D {
        pivot,
        theta_y_rad: endpoints.side_pose.theta_y_rad * (rot_factor + rot_overshoot),
        group_scale: lerp(endpoints.side_pose.group_scale, 1.0, tc_clamped).clamp(0.75, 1.15),
        group_tx: endpoints.side_pose.group_tx * (1.0 - tc_clamped),
    };

    let side_c = endpoints.side_card.center_rel_pivot;
    let center_rel_pivot = [
        side_c[0] * (1.0 - tc_clamped),
        side_c[1] * (1.0 - tc_clamped),
        side_c[2] * (1.0 - tc_clamped) + mid_z_bias,
    ];

    let badge_t = (1.0 - (tc_clamped / 0.35).clamp(0.0, 1.0)).max(0.0);
    WindowFlightSample {
        pose,
        center_rel_pivot,
        width_dip: lerp(endpoints.side_card.width_dip, desk_w, tc_size).max(1.0),
        height_dip: lerp(endpoints.side_card.height_dip, desk_h, tc_size).max(1.0),
        corner_radius_dip: lerp(
            STAGE_CARD_CORNER_RADIUS_SIDE_DIP,
            STAGE_CARD_CORNER_RADIUS_DESK_DIP,
            tc_clamped,
        ),
        dim_alpha: endpoints.side_card.dim_alpha * (1.0 - tc_clamped),
        border_alpha: 0.32 * (1.0 - tc_clamped * tc_clamped),
        shadow_alpha: lerp(0.32, 0.24, tc_clamped),
        badge_scale: badge_t,
        badge_opacity: badge_t,
    }
}

/// Physical-pixel flight sample with integer pixel snapping for settled landing holds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PhysicalFlightFrame {
    pub tc: f32,
    pub pose: GroupPose3D,
    pub center_rel_pivot_px: [f32; 3],
    pub card_center_px: [f32; 2],
    pub width_px: f32,
    pub height_px: f32,
    pub corner_radius_px: f32,
    pub perspective_d_px: f32,
    pub shadow_margin_px: f32,
    pub dim_alpha: f32,
    pub border_alpha: f32,
    pub shadow_alpha: f32,
    pub badge_scale: f32,
    pub badge_opacity: f32,
    pub snapped_integer_pixels: bool,
}

/// Evaluates `evaluate_flight_frame` in physical device pixels (`150%` DPI -> true physical coords),
/// snapping `card_center_px` / `width_px` / `height_px` to exact integers once settled near `1.0`.
pub fn evaluate_flight_frame_physical(
    endpoints: &WindowFlightEndpoints,
    tc_raw: f32,
    is_incoming: bool,
    dpi_scale: f32,
) -> PhysicalFlightFrame {
    evaluate_flight_frame_physical_with_arc_amp(endpoints, tc_raw, is_incoming, dpi_scale, 1.0)
}

/// Evaluates `evaluate_flight_frame_with_arc_amp` in physical device pixels.
pub fn evaluate_flight_frame_physical_with_arc_amp(
    endpoints: &WindowFlightEndpoints,
    tc_raw: f32,
    is_incoming: bool,
    dpi_scale: f32,
    arc_amp: f32,
) -> PhysicalFlightFrame {
    evaluate_flight_frame_physical_with_motion(
        endpoints, tc_raw, 0.0, is_incoming, dpi_scale, arc_amp, false,
    )
}

/// Motion-aware physical flight evaluator preserving spring overshoot until velocity settles near `1.0`.
pub fn evaluate_flight_frame_physical_with_motion(
    endpoints: &WindowFlightEndpoints,
    tc_raw: f32,
    velocity: f32,
    is_incoming: bool,
    dpi_scale: f32,
    arc_amp: f32,
    force_pixel_snap: bool,
) -> PhysicalFlightFrame {
    let scale = dpi_scale.max(0.5);
    let sample = evaluate_flight_frame_with_arc_amp(endpoints, tc_raw, is_incoming, arc_amp);
    let snap_window = 1.0 - STAGE_FLIGHT_PIXEL_SNAP_TC;
    let should_snap = is_incoming
        && (force_pixel_snap
            || ((tc_raw - 1.0).abs() <= snap_window
                && velocity.abs() <= STAGE_FLIGHT_PIXEL_SNAP_VEL_EPS));
    if should_snap {
        let cx_px = (endpoints.desk_rect_dip.center_x() * scale).round();
        let cy_px = (endpoints.desk_rect_dip.center_y() * scale).round();
        let w_px = (endpoints.desk_rect_dip.width().max(1.0) * scale).round().max(1.0);
        let h_px = (endpoints.desk_rect_dip.height().max(1.0) * scale).round().max(1.0);
        return PhysicalFlightFrame {
            tc: tc_raw.clamp(0.0, 1.0),
            pose: GroupPose3D {
                pivot: [cx_px, cy_px, 0.0],
                theta_y_rad: 0.0,
                group_scale: 1.0,
                group_tx: 0.0,
            },
            center_rel_pivot_px: [0.0, 0.0, 0.0],
            card_center_px: [cx_px, cy_px],
            width_px: w_px,
            height_px: h_px,
            corner_radius_px: (STAGE_CARD_CORNER_RADIUS_DESK_DIP * scale).round(),
            perspective_d_px: STAGE_PERSPECTIVE_D_DIP * scale,
            shadow_margin_px: STAGE_CARD_SHADOW_MARGIN_DIP * scale,
            dim_alpha: 0.0,
            border_alpha: 0.0,
            shadow_alpha: sample.shadow_alpha,
            badge_scale: 0.0,
            badge_opacity: 0.0,
            snapped_integer_pixels: true,
        };
    }

    let cx_px = (sample.pose.pivot[0] + sample.center_rel_pivot[0]) * scale;
    let cy_px = (sample.pose.pivot[1] + sample.center_rel_pivot[1]) * scale;
    PhysicalFlightFrame {
        tc: tc_raw,
        pose: GroupPose3D {
            pivot: [
                sample.pose.pivot[0] * scale,
                sample.pose.pivot[1] * scale,
                sample.pose.pivot[2] * scale,
            ],
            theta_y_rad: sample.pose.theta_y_rad,
            group_scale: sample.pose.group_scale,
            group_tx: sample.pose.group_tx * scale,
        },
        center_rel_pivot_px: [
            sample.center_rel_pivot[0] * scale,
            sample.center_rel_pivot[1] * scale,
            sample.center_rel_pivot[2] * scale,
        ],
        card_center_px: [cx_px, cy_px],
        width_px: (sample.width_dip * scale).max(1.0),
        height_px: (sample.height_dip * scale).max(1.0),
        corner_radius_px: sample.corner_radius_dip * scale,
        perspective_d_px: STAGE_PERSPECTIVE_D_DIP * scale,
        shadow_margin_px: STAGE_CARD_SHADOW_MARGIN_DIP * scale,
        dim_alpha: sample.dim_alpha,
        border_alpha: sample.border_alpha,
        shadow_alpha: sample.shadow_alpha,
        badge_scale: sample.badge_scale,
        badge_opacity: sample.badge_opacity,
        snapped_integer_pixels: false,
    }
}

fn is_spread_layout(cards: &[StageCardInput]) -> bool {
    let thresh_sq = STAGE_MODE_B_THRESHOLD_DIP * STAGE_MODE_B_THRESHOLD_DIP;
    for i in 0..cards.len() {
        let ax = cards[i].desktop_rect_dip.center_x();
        let ay = cards[i].desktop_rect_dip.center_y();
        for card_b in cards.iter().skip(i + 1) {
            let dx = ax - card_b.desktop_rect_dip.center_x();
            let dy = ay - card_b.desktop_rect_dip.center_y();
            if dx * dx + dy * dy >= thresh_sq {
                return true;
            }
        }
    }
    false
}

fn compute_union_rect(cards: &[StageCardInput]) -> Rect2D {
    let first = cards[0].desktop_rect_dip;
    let mut out = first;
    for card in &cards[1..] {
        let r = card.desktop_rect_dip;
        out.left = out.left.min(r.left);
        out.top = out.top.min(r.top);
        out.right = out.right.max(r.right);
        out.bottom = out.bottom.max(r.bottom);
    }
    out
}

pub(crate) fn fit_aspect_into_box(src_w: f32, src_h: f32, max_w: f32, max_h: f32) -> (f32, f32) {
    let aspect = (src_w / src_h.max(1.0)).clamp(0.72, 1.85);
    let mut w = max_w;
    let mut h = w / aspect;
    if h > max_h {
        h = max_h;
        w = h * aspect;
    }
    (w, h)
}

fn normalize_or_default(dx: f32, dy: f32, def_x: f32, def_y: f32) -> (f32, f32) {
    let len_sq = dx * dx + dy * dy;
    let (rx, ry) = if len_sq > 1e-4 { (dx, dy) } else { (def_x, def_y) };
    let len = (rx * rx + ry * ry).sqrt().max(1e-4);
    (rx / len, ry / len)
}

#[inline]
pub(crate) fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

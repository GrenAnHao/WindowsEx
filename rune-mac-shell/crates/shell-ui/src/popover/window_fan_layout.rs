use crate::tokens::{
    WINDOW_FAN_ARC_CARD_WIDTH_DIP, WINDOW_FAN_ARC_DEFAULT_ASPECT, WINDOW_FAN_ARC_HOVER_SCALE,
    WINDOW_FAN_ARC_HOVER_STRAIGHTEN, WINDOW_FAN_ARC_LIFT_DIP, WINDOW_FAN_ARC_MAX_ASPECT,
    WINDOW_FAN_ARC_MAX_SPREAD_DEG, WINDOW_FAN_ARC_MAX_STEP_DEG, WINDOW_FAN_ARC_MIN_ASPECT,
    WINDOW_FAN_ARC_RADIUS_DIP, WINDOW_FAN_ARC_STAGE_PAD_DIP, WINDOW_FAN_MAX_CARDS,
    WINDOW_FAN_MAX_WIDTH_DIP,
};

use super::window_fan::WindowFanCard;

/// Spatial pose of one fanned window preview card anchored at its bottom-center pivot
/// (matching Rune `.origin(0.5, 1.0)`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FanCardPose {
    pub center_x: f32,
    pub center_y: f32,
    pub width: f32,
    pub height: f32,
    pub angle_deg: f32,
    pub scale: f32,
}

/// Complete arc-fan layout computed for a list of visible [`WindowFanCard`] entries.
#[derive(Clone, Debug, PartialEq)]
pub struct WindowFanArcLayout {
    pub stage_w: f32,
    pub stage_h: f32,
    pub pivot_x: f32,
    pub pivot_y: f32,
    pub card_w: f32,
    pub rest_poses: Vec<FanCardPose>,
}

/// Computes the signed tilt angle (in degrees, negative left / positive right) for card `idx`
/// among `count` fanned cards.
#[inline]
pub fn fan_card_angle_deg(idx: usize, count: usize) -> f32 {
    if count <= 1 {
        return 0.0;
    }
    let step = (WINDOW_FAN_ARC_MAX_SPREAD_DEG / (count - 1) as f32).min(WINDOW_FAN_ARC_MAX_STEP_DEG);
    (idx as f32 - (count - 1) as f32 * 0.5) * step
}

/// Resolves the clamped `height / width` aspect ratio for `card`.
#[inline]
pub fn card_aspect_ratio(card: &WindowFanCard) -> f32 {
    let raw = if let Some(milli) = card.aspect_ratio_milli {
        f32::from(milli) / 1000.0
    } else if let Some(ref thumb) = card.thumbnail
        && thumb.width > 0
        && thumb.height > 0
    {
        thumb.height as f32 / thumb.width as f32
    } else {
        WINDOW_FAN_ARC_DEFAULT_ASPECT
    };
    raw.clamp(WINDOW_FAN_ARC_MIN_ASPECT, WINDOW_FAN_ARC_MAX_ASPECT)
}

/// Computes a card's pose along the shared circular arc at normalized hover lift `lift` (`0..=1`).
#[inline]
pub fn pose_on_arc(
    pivot_x: f32,
    pivot_y: f32,
    angle_deg: f32,
    card_w: f32,
    card_h: f32,
    lift: f32,
) -> FanCardPose {
    let t = lift.clamp(0.0, 1.0);
    let rad = angle_deg.to_radians();
    let d = WINDOW_FAN_ARC_RADIUS_DIP + t * WINDOW_FAN_ARC_LIFT_DIP;
    FanCardPose {
        center_x: pivot_x + d * rad.sin(),
        center_y: pivot_y - d * rad.cos(),
        width: card_w,
        height: card_h,
        angle_deg: angle_deg * (1.0 - WINDOW_FAN_ARC_HOVER_STRAIGHTEN * t),
        scale: 1.0 + (WINDOW_FAN_ARC_HOVER_SCALE - 1.0) * t,
    }
}

/// Returns the four transformed screen-space corner points of `pose`.
pub fn pose_corners(pose: &FanCardPose) -> [(f32, f32); 4] {
    let hw = pose.width * pose.scale * 0.5;
    let h = pose.height * pose.scale;
    let rad = pose.angle_deg.to_radians();
    let (s, c) = rad.sin_cos();
    let rot = |lx: f32, ly: f32| -> (f32, f32) {
        (
            pose.center_x + lx * c - ly * s,
            pose.center_y + lx * s + ly * c,
        )
    };
    [rot(-hw, -h), rot(hw, -h), rot(hw, 0.0), rot(-hw, 0.0)]
}

fn bounds_for_card_width(
    aspects: &[f32],
    card_w: f32,
) -> (f32, f32, f32, f32) {
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    let pivot_y = WINDOW_FAN_ARC_RADIUS_DIP;
    let count = aspects.len();
    for (idx, &aspect) in aspects.iter().enumerate() {
        let angle = fan_card_angle_deg(idx, count);
        let card_h = (card_w * aspect).round();
        for lift in [0.0_f32, 1.0_f32] {
            let pose = pose_on_arc(0.0, pivot_y, angle, card_w, card_h, lift);
            for (cx, cy) in pose_corners(&pose) {
                min_x = min_x.min(cx);
                min_y = min_y.min(cy);
                max_x = max_x.max(cx);
                max_y = max_y.max(cy);
            }
        }
    }
    (min_x, min_y, max_x, max_y)
}

/// Computes the exact transparent stage size and resting arc poses for `windows`
/// (capped at [`WINDOW_FAN_MAX_CARDS`], preserving `stage_w <= WINDOW_FAN_MAX_WIDTH_DIP`).
pub fn compute_window_fan_arc_layout(windows: &[WindowFanCard]) -> WindowFanArcLayout {
    let count = windows.len().min(WINDOW_FAN_MAX_CARDS);
    if count == 0 {
        return WindowFanArcLayout {
            stage_w: 160.0,
            stage_h: 120.0,
            pivot_x: 80.0,
            pivot_y: WINDOW_FAN_ARC_RADIUS_DIP,
            card_w: WINDOW_FAN_ARC_CARD_WIDTH_DIP,
            rest_poses: Vec::new(),
        };
    }

    let aspects: Vec<f32> = windows[..count].iter().map(card_aspect_ratio).collect();
    let mut card_w = WINDOW_FAN_ARC_CARD_WIDTH_DIP;
    let pad = WINDOW_FAN_ARC_STAGE_PAD_DIP;
    let (mut min_x, mut min_y, mut max_x, mut max_y) = bounds_for_card_width(&aspects, card_w);
    let raw_w = (max_x - min_x) + pad * 2.0;
    if raw_w > WINDOW_FAN_MAX_WIDTH_DIP {
        let avail = (WINDOW_FAN_MAX_WIDTH_DIP - pad * 2.0).max(160.0);
        let ratio = (avail / (max_x - min_x).max(1.0)).clamp(0.45, 1.0);
        card_w = (card_w * ratio).floor().max(112.0);
        (min_x, min_y, max_x, max_y) = bounds_for_card_width(&aspects, card_w);
    }

    let stage_w = ((max_x - min_x) + pad * 2.0)
        .ceil()
        .min(WINDOW_FAN_MAX_WIDTH_DIP);
    let stage_h = ((max_y - min_y) + pad * 2.0).ceil();
    let pivot_x = (stage_w * 0.5).clamp(pad, stage_w - pad);
    let centered_min_x = (max_x + min_x) * 0.5;
    let pivot_x = pivot_x - centered_min_x;
    let pivot_y = WINDOW_FAN_ARC_RADIUS_DIP - min_y + pad;

    let rest_poses = aspects
        .iter()
        .enumerate()
        .map(|(idx, &aspect)| {
            let angle = fan_card_angle_deg(idx, count);
            let card_h = (card_w * aspect).round();
            pose_on_arc(pivot_x, pivot_y, angle, card_w, card_h, 0.0)
        })
        .collect();

    WindowFanArcLayout {
        stage_w,
        stage_h,
        pivot_x,
        pivot_y,
        card_w,
        rest_poses,
    }
}

/// Tests whether `(px, py)` (in stage-local DIPs) lies within `pose` expanded by `slack`.
pub fn point_in_pose(px: f32, py: f32, pose: &FanCardPose, slack: f32) -> bool {
    if !px.is_finite() || !py.is_finite() {
        return false;
    }
    let dx = px - pose.center_x;
    let dy = py - pose.center_y;
    let (s, c) = pose.angle_deg.to_radians().sin_cos();
    let lx = dx * c + dy * s;
    let ly = -dx * s + dy * c;
    let hw = pose.width * pose.scale * 0.5 + slack;
    let h = pose.height * pose.scale + slack;
    lx.abs() <= hw && ly >= -h && ly <= slack
}

/// Anti-oscillation hover resolution ported from MacDock `hover_at`:
/// evaluates against rest poses (top/right card first), while keeping `current_hovered` sticky
/// when the pointer remains inside its lifted pose and no higher resting card took priority.
pub fn hover_card_at(
    layout: &WindowFanArcLayout,
    lifts: &[f32],
    current_hovered: Option<usize>,
    px: f32,
    py: f32,
) -> Option<usize> {
    let rest_hit = (0..layout.rest_poses.len())
        .rev()
        .find(|&i| point_in_pose(px, py, &layout.rest_poses[i], 0.0));

    if let Some(h) = current_hovered
        && h < layout.rest_poses.len()
        && rest_hit.is_none_or(|r| r == h)
    {
        let lift = lifts.get(h).copied().unwrap_or(0.0);
        let lifted = pose_on_arc(
            layout.pivot_x,
            layout.pivot_y,
            layout.rest_poses[h].angle_deg,
            layout.rest_poses[h].width,
            layout.rest_poses[h].height,
            lift,
        );
        if point_in_pose(px, py, &layout.rest_poses[h], 0.0) || point_in_pose(px, py, &lifted, 0.0)
        {
            return Some(h);
        }
    }

    rest_hit
}

/// Hit-tests stage coordinates `(px, py)` against live poses (checking elevated `top_idx` first,
/// then front-to-back right-to-left).
pub fn hit_test_arc_card(
    layout: &WindowFanArcLayout,
    lifts: &[f32],
    top_idx: Option<usize>,
    px: f32,
    py: f32,
) -> Option<(usize, FanCardPose)> {
    let pose_for = |idx: usize| -> FanCardPose {
        let r = &layout.rest_poses[idx];
        let lift = lifts.get(idx).copied().unwrap_or(0.0);
        pose_on_arc(layout.pivot_x, layout.pivot_y, r.angle_deg, r.width, r.height, lift)
    };

    if let Some(top) = top_idx
        && top < layout.rest_poses.len()
    {
        let p = pose_for(top);
        if point_in_pose(px, py, &p, 0.0) {
            return Some((top, p));
        }
    }

    for idx in (0..layout.rest_poses.len()).rev() {
        if top_idx == Some(idx) {
            continue;
        }
        let p = pose_for(idx);
        if point_in_pose(px, py, &p, 0.0) {
            return Some((idx, p));
        }
    }
    None
}

/// Returns `(untransformed_card_pose, opacity)` combining fan-open progress `open_t` (`0..=1`) and
/// single-card hover lift `lift` (`0..=1`). Center cards lead; outer cards trail slightly.
pub fn animated_card_pose(
    layout: &WindowFanArcLayout,
    idx: usize,
    open_t: f32,
    lift: f32,
) -> (FanCardPose, f32) {
    let count = layout.rest_poses.len();
    let rest = layout.rest_poses[idx];
    let target = pose_on_arc(
        layout.pivot_x,
        layout.pivot_y,
        rest.angle_deg,
        rest.width,
        rest.height,
        lift,
    );
    if open_t >= 0.999 {
        return (target, 1.0);
    }

    let raw = open_t.clamp(0.0, 1.0);
    let mid = (count.saturating_sub(1)) as f32 * 0.5;
    let lag = if mid > 0.0 {
        ((idx as f32 - mid).abs() / mid) * 0.28
    } else {
        0.0
    };
    let t = ((raw - lag * 0.55) / (1.0 - lag * 0.55).max(0.01)).clamp(0.0, 1.0);
    let anchor_x = layout.stage_w * 0.5;
    let anchor_y = layout.stage_h;
    let pose = FanCardPose {
        center_x: anchor_x + (target.center_x - anchor_x) * t,
        center_y: anchor_y + (target.center_y - anchor_y) * t,
        width: target.width,
        height: target.height,
        angle_deg: target.angle_deg * t,
        scale: 0.28 + (target.scale - 0.28) * t,
    };
    let alpha = (t * 1.8).min(1.0);
    (pose, alpha)
}

/// Computes the axis-aligned bounding rect `[left, top, width, height]` of `pose` in stage DIPs.
pub fn pose_bounding_rect(pose: &FanCardPose) -> [f32; 4] {
    let corners = pose_corners(pose);
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for (x, y) in corners {
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    }
    [min_x, min_y, (max_x - min_x).max(0.0), (max_y - min_y).max(0.0)]
}

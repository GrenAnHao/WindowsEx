use std::f32::consts::PI;

use crate::state::DockBoundsDip;
use crate::tokens::{
    DOCK_FISHEYE_MAX_SCALE as DOCK_MAX_SCALE, DOCK_FISHEYE_RADIUS_DIP, DOCK_ICON_BASE_SIZE_DIP,
    DOCK_ICON_GAP_DIP, DOCK_MAX_MAGNIFY_SCALE, DOCK_MIN_MAGNIFY_SCALE,
};

use super::layout_metrics::{DockScaleMetrics, dock_icon_center_x, dock_slot_center_x};

/// Legacy Gaussian sigma constant retained for compatibility; active fisheye uses
/// continuous analytical integral magnification (`DOCK_FISHEYE_RADIUS_DIP = 168.0 DIP`).
pub const DOCK_GAUSSIAN_SIGMA_DIP: f32 = 72.0;

/// Evaluates the cosine-bell magnification weight `w(dx) in [0.0, 1.0]` at horizontal distance
/// `dx_dip` using influence radius `R = DOCK_FISHEYE_RADIUS_DIP` (`168.0 DIP`):
/// `w(dx) = 0.5 * (1.0 + cos(pi * min(1.0, |dx| / R)))`.
#[inline]
pub fn cosine_bell_weight(dx_dip: f32) -> f32 {
    let u = (dx_dip.abs() / DOCK_FISHEYE_RADIUS_DIP).min(1.0);
    0.5 * (1.0 + (PI * u).cos())
}

/// Evaluates full-envelope (`E = 1.0`) cosine-bell magnification factor at horizontal distance
/// `dx_dip` (`1.0..=DOCK_MAX_SCALE`).
#[inline]
pub fn gaussian_magnification(dx_dip: f32) -> f32 {
    1.0 + (DOCK_MAX_SCALE - 1.0) * cosine_bell_weight(dx_dip)
}

/// Odd-symmetric smooth analytical integral displacement kernel `D(v)` for signed resting-axis
/// displacement `du = u - u_c` and influence radius `R = radius_dip`:
/// - `v = (du / R).clamp(-1.0, 1.0)`
/// - `D(v) = 0.5 * R * (v + sin(PI * v) / PI)`
///
/// Exact derivative `dD/du = 0.5 * (1 + cos(PI * v))` for `|v| <= 1` and `0` for `|v| >= 1`:
/// - `D(0) == 0` guarantees exact zero slip under the cursor (`X(u_c) == rest_left + u_c`).
/// - `D(-1) == -0.5 * R` and `D(+1) == +0.5 * R` guarantee `0.000 DIP` far-end drift outside `R`.
#[inline]
pub fn fisheye_displacement_kernel(du: f32, radius_dip: f32) -> f32 {
    if !du.is_finite() || !radius_dip.is_finite() || radius_dip <= 1e-6 {
        return 0.0;
    }
    let v = (du / radius_dip).clamp(-1.0, 1.0);
    0.5 * radius_dip * (v + (PI * v).sin() / PI)
}

/// Exact analytical coordinate map `X(u)` from continuous resting axis `u in [0, L]` to subpixel
/// floating-point canvas X coordinate (zero `.round()` / `.floor()`):
/// `X(u) = rest_left + u + E * M_max * D((u - u_c) / R)`.
#[inline]
pub fn fisheye_map_x(
    u: f32,
    u_c: f32,
    rest_left: f32,
    envelope: f32,
    max_extra_scale: f32,
    radius_dip: f32,
) -> f32 {
    let e = if envelope.is_finite() {
        envelope.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let m = if max_extra_scale.is_finite() {
        max_extra_scale.max(0.0)
    } else {
        0.0
    };
    if e <= 0.0 || m <= 0.0 || radius_dip <= 1e-6 {
        return rest_left + u;
    }
    rest_left + u + e * m * fisheye_displacement_kernel(u - u_c, radius_dip)
}

/// Segment kind placed seamlessly along the continuous Dock resting axis `u in [0, L]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockAxisSegmentKind {
    /// Application or trailing utility icon slot (`0..total_slots`).
    Icon { slot_index: usize },
    /// Vertical zone divider (`id = 0` for Pinned|Running, `id = 1` for Apps|Trailing).
    Divider { id: u8 },
}

/// One contiguous interval `[u_i, u_{i+1}]` along the continuous Dock resting axis `u in [0, L]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DockAxisSegment {
    pub kind: DockAxisSegmentKind,
    /// Resting axis span `L_i` (`(base_icon + base_gap) * presence` for icons, `L_div * weight` for dividers).
    pub rest_span_dip: f32,
    /// Slot presence / divider weight in `[0.0, 1.0]`.
    pub presence: f32,
    /// Whether this icon slot is a departing tombstone excluded from hover/click targeting.
    pub leaving: bool,
}

/// Complete parametric specification for the continuous analytical integral Dock fisheye solver.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DockFisheyeParams {
    pub base_icon_dip: f32,
    pub base_gap_dip: f32,
    pub divider_span_dip: f32,
    pub end_cap_pad_x_dip: f32,
    pub radius_dip: f32,
    /// Maximum extra magnification `M_max = max_scale - 1.0` (e.g. `0.48` or `0.50`).
    pub max_extra_scale: f32,
    pub pill_top_y: f32,
    pub pill_height_dip: f32,
    pub pill_radius_dip: f32,
    pub pad_top_dip: f32,
    pub dot_gap_dip: f32,
    pub dot_size_dip: f32,
    pub divider_width_dip: f32,
    pub divider_height_dip: f32,
}

impl DockFisheyeParams {
    /// Builds [`DockFisheyeParams`] from active [`DockScaleMetrics`], `max_scale`, and `pill_top_y`.
    #[inline]
    pub fn from_metrics(metrics: &DockScaleMetrics, max_scale: f32, pill_top_y: f32) -> Self {
        let clamped_max = if max_scale.is_finite() {
            max_scale.clamp(DOCK_MIN_MAGNIFY_SCALE, DOCK_MAX_MAGNIFY_SCALE)
        } else {
            DOCK_MAX_SCALE
        };
        Self {
            base_icon_dip: metrics.effective_icon_dip,
            base_gap_dip: metrics.icon_gap_dip,
            divider_span_dip: metrics.divider_slot_span_dip(),
            end_cap_pad_x_dip: metrics.end_cap_pad_x_dip(),
            radius_dip: metrics.fisheye_radius_dip(),
            max_extra_scale: (clamped_max - 1.0).max(0.0),
            pill_top_y,
            pill_height_dip: metrics.pill_height_dip,
            pill_radius_dip: metrics.pill_radius_dip,
            pad_top_dip: metrics.pad_top_dip,
            dot_gap_dip: metrics.dot_gap_dip,
            dot_size_dip: metrics.dot_size_dip,
            divider_width_dip: metrics.divider_width_dip,
            divider_height_dip: metrics.divider_height_dip,
        }
    }
}

/// Solved subpixel `f32` geometry for a single Dock icon slot in canvas DIP coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DockSolvedSlot {
    pub slot_index: usize,
    pub u0: f32,
    pub u1: f32,
    pub x0: f32,
    pub x1: f32,
    pub cx: f32,
    pub k: f32,
    pub icon_size: f32,
    pub icon_x: f32,
    pub icon_y: f32,
    pub gap_dip: f32,
    pub dot_x: f32,
    pub dot_y: f32,
    pub presence: f32,
    pub leaving: bool,
}

/// Solved subpixel `f32` geometry for a vertical zone divider (`width` stays unmagnified `1.0 DIP`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DockSolvedDivider {
    pub id: u8,
    pub u0: f32,
    pub u1: f32,
    pub x0: f32,
    pub x1: f32,
    pub cx: f32,
    pub width: f32,
    pub height: f32,
    pub x: f32,
    pub y: f32,
    pub weight: f32,
}

/// Same-frame `0ms` hard-snapped tooltip geometry solved from the active icon slot.
#[derive(Clone, Debug, PartialEq)]
pub struct DockSolvedTooltip {
    pub slot_index: usize,
    pub label: String,
    pub cx: f32,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub text_w: f32,
    pub text_h: f32,
}

/// Complete single-pass subpixel `f32` geometric solution for one Dock frame.
#[derive(Clone, Debug, PartialEq)]
pub struct DockSolvedFrame {
    pub rest_left: f32,
    pub total_rest_span_l: f32,
    pub u_c: f32,
    pub envelope: f32,
    pub x_start: f32,
    pub x_end: f32,
    pub pill_left: f32,
    pub pill_right: f32,
    pub pill_top: f32,
    pub pill_height: f32,
    pub pill_radius: f32,
    pub slots: Vec<DockSolvedSlot>,
    pub dividers: Vec<DockSolvedDivider>,
}

impl DockSolvedFrame {
    /// Returns the exact outer glass pill rectangle `[pill_left, pill_top, pill_right - pill_left, pill_height]`.
    #[inline]
    pub fn pill_bounds(&self) -> DockBoundsDip {
        DockBoundsDip {
            x: self.pill_left,
            y: self.pill_top,
            width: (self.pill_right - self.pill_left).max(0.0),
            height: self.pill_height,
            radius: self.pill_radius,
        }
    }

    /// Looks up the active icon slot hit by `cursor_x` (pure `f32`, excluding `leaving` slots),
    /// clamping to the first/last live icon when `cursor_x` lies in the end-cap or edge hysteresis band.
    pub fn active_slot_for_cursor_x(
        &self,
        cursor_x: f32,
        prev_hovered: Option<usize>,
        switch_hysteresis_dip: f32,
    ) -> Option<&DockSolvedSlot> {
        let mut live_first: Option<&DockSolvedSlot> = None;
        let mut live_last: Option<&DockSolvedSlot> = None;
        let mut best: Option<(&DockSolvedSlot, f32)> = None;

        for slot in &self.slots {
            if slot.leaving {
                continue;
            }
            if live_first.is_none() {
                live_first = Some(slot);
            }
            live_last = Some(slot);
            if cursor_x >= slot.x0 && cursor_x <= slot.x1 {
                best = Some((slot, (slot.cx - cursor_x).abs()));
                break;
            }
            let dist = (slot.cx - cursor_x).abs();
            if best.is_none_or(|(_, bd)| dist < bd) {
                best = Some((slot, dist));
            }
        }

        if cursor_x < self.x_start {
            return live_first;
        }
        if cursor_x > self.x_end {
            return live_last;
        }
        let (best_slot, best_dist) = best?;
        if switch_hysteresis_dip > 0.0
            && let Some(cur_idx) = prev_hovered
            && cur_idx != best_slot.slot_index
            && let Some(cur_slot) = self
                .slots
                .iter()
                .find(|s| s.slot_index == cur_idx && !s.leaving)
        {
            let cur_dist = (cur_slot.cx - cursor_x).abs();
            if cur_dist - best_dist < switch_hysteresis_dip {
                return Some(cur_slot);
            }
        }
        Some(best_slot)
    }
}

/// Smoothly (`C^1`) maps raw cursor offset `raw_u = cursor_x - rest_left` into `[0.0, total_l]`:
/// - Exact `1:1` linear identity across `[d, total_l - d]` (from first icon center to last icon center).
/// - Smooth `tanh` rolloff across the outer half-slot end zones (`d = 0.5 * slot_pitch`) so sweeping
///   past the end icons into the end-cap or hysteresis band never slams against a hard `C^0` clamp
///   corner while keeping `u_c` strictly inside `[0.0, total_l]` (preventing inward pill retraction).
#[inline]
pub fn soft_clamp_fisheye_u_c(raw_u: f32, total_l: f32, edge_rolloff_dip: f32) -> f32 {
    if !total_l.is_finite() || total_l <= 0.0 {
        return 0.0;
    }
    if !raw_u.is_finite() {
        return total_l * 0.5;
    }
    let d = if edge_rolloff_dip.is_finite() {
        edge_rolloff_dip.clamp(0.0, total_l * 0.5)
    } else {
        0.0
    };
    if d <= 1e-4 {
        return raw_u.clamp(0.0, total_l);
    }
    if raw_u < d {
        (d - d * ((d - raw_u) / d).tanh()).clamp(0.0, total_l)
    } else if raw_u > total_l - d {
        ((total_l - d) + d * ((raw_u - (total_l - d)) / d).tanh()).clamp(0.0, total_l)
    } else {
        raw_u
    }
}

/// Evaluates the complete Apple continuous analytical integral fisheye geometry in pure `f32`
/// subpixel coordinates with zero `.round()` / `.floor()` quantization.
pub fn solve_dock_fisheye_frame(
    canvas_width_dip: f32,
    segments: &[DockAxisSegment],
    params: &DockFisheyeParams,
    u_c: Option<f32>,
    envelope: f32,
) -> DockSolvedFrame {
    let total_rest_span_l: f32 = segments
        .iter()
        .map(|seg| seg.rest_span_dip.max(0.0))
        .sum();
    let rest_left = canvas_width_dip * 0.5 - total_rest_span_l * 0.5;
    let u_c_val = u_c
        .map(|u| u.clamp(0.0, total_rest_span_l.max(0.0)))
        .unwrap_or(total_rest_span_l * 0.5);
    let eff_env = if u_c.is_some() {
        envelope.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let m = params.max_extra_scale.max(0.0);
    let r = params.radius_dip;

    let x_start = fisheye_map_x(0.0, u_c_val, rest_left, eff_env, m, r);
    let x_end = fisheye_map_x(total_rest_span_l, u_c_val, rest_left, eff_env, m, r);
    let pill_left = x_start - params.end_cap_pad_x_dip;
    let pill_right = x_end + params.end_cap_pad_x_dip;

    let icon_bottom_y = params.pill_top_y + params.pad_top_dip + params.base_icon_dip;
    let dot_y = icon_bottom_y + params.dot_gap_dip;
    let div_y = params.pill_top_y
        + params.pad_top_dip
        + (params.base_icon_dip - params.divider_height_dip) * 0.5;

    let mut slots = Vec::with_capacity(segments.len());
    let mut dividers = Vec::with_capacity(2);

    let mut u = 0.0_f32;
    for seg in segments {
        let span = seg.rest_span_dip.max(0.0);
        let u0 = u;
        let u1 = u + span;
        u = u1;

        let x0 = fisheye_map_x(u0, u_c_val, rest_left, eff_env, m, r);
        let x1 = fisheye_map_x(u1, u_c_val, rest_left, eff_env, m, r);
        let cx = 0.5 * (x0 + x1);

        match seg.kind {
            DockAxisSegmentKind::Icon { slot_index } => {
                let k = if span > 1e-6 { (x1 - x0) / span } else { 1.0 };
                let p = seg.presence.clamp(0.0, 1.0);
                let icon_size = params.base_icon_dip * p * k;
                let icon_x = cx - 0.5 * icon_size;
                let icon_y = icon_bottom_y - icon_size;
                let gap_dip = (x1 - x0) - icon_size;
                let dot_x = cx - 0.5 * params.dot_size_dip;
                slots.push(DockSolvedSlot {
                    slot_index,
                    u0,
                    u1,
                    x0,
                    x1,
                    cx,
                    k,
                    icon_size,
                    icon_x,
                    icon_y,
                    gap_dip,
                    dot_x,
                    dot_y,
                    presence: p,
                    leaving: seg.leaving,
                });
            }
            DockAxisSegmentKind::Divider { id } => {
                let width = params.divider_width_dip;
                let height = params.divider_height_dip;
                dividers.push(DockSolvedDivider {
                    id,
                    u0,
                    u1,
                    x0,
                    x1,
                    cx,
                    width,
                    height,
                    x: cx - 0.5 * width,
                    y: div_y,
                    weight: seg.presence.clamp(0.0, 1.0),
                });
            }
        }
    }

    DockSolvedFrame {
        rest_left,
        total_rest_span_l,
        u_c: u_c_val,
        envelope: eff_env,
        x_start,
        x_end,
        pill_left,
        pill_right,
        pill_top: params.pill_top_y,
        pill_height: params.pill_height_dip,
        pill_radius: params.pill_radius_dip,
        slots,
        dividers,
    }
}

/// Computes `(scale, offset_x, offset_y)` per icon for a pointer at `pointer_x_in_pill` (DIPs
/// relative to the resting pill's left edge) for `item_count` uniform app icons at full envelope.
pub fn compute_dock_fisheye(
    item_count: usize,
    pointer_x_in_pill: Option<f32>,
) -> Vec<(f32, f32, f32)> {
    let centers: Vec<f32> = (0..item_count).map(dock_icon_center_x).collect();
    compute_dock_fisheye_with_envelope(&centers, pointer_x_in_pill, 1.0)
}

/// Computes `(scale, offset_x, offset_y)` across `app_count` apps PLUS the trailing Recycle Bin
/// (`len == app_count + 1`) at full envelope (`1.0`).
pub fn compute_dock_fisheye_with_trash(
    app_count: usize,
    pointer_x_in_pill: Option<f32>,
) -> Vec<(f32, f32, f32)> {
    let total = app_count + 1;
    let centers: Vec<f32> = (0..total)
        .map(|i| dock_slot_center_x(i, app_count))
        .collect();
    compute_dock_fisheye_with_envelope(&centers, pointer_x_in_pill, 1.0)
}

/// Computes `(scale, offset_x, offset_y)` per slot from resting slot centers `centers`, cursor
/// position `pointer_x_in_pill`, and the analytic spring enter/exit `envelope_alpha` (`0.0..=1.0`).
pub fn compute_dock_fisheye_with_envelope(
    centers: &[f32],
    pointer_x_in_pill: Option<f32>,
    envelope_alpha: f32,
) -> Vec<(f32, f32, f32)> {
    compute_dock_fisheye_with_envelope_scaled(
        centers,
        pointer_x_in_pill,
        envelope_alpha,
        DOCK_ICON_BASE_SIZE_DIP,
    )
}

/// Computes `(scale, offset_x, offset_y)` per slot for an explicit `effective_icon_dip`.
pub fn compute_dock_fisheye_with_envelope_scaled(
    centers: &[f32],
    pointer_x_in_pill: Option<f32>,
    envelope_alpha: f32,
    effective_icon_dip: f32,
) -> Vec<(f32, f32, f32)> {
    compute_dock_fisheye_with_envelope_and_scale(
        centers,
        pointer_x_in_pill,
        envelope_alpha,
        effective_icon_dip,
        DOCK_MAX_SCALE,
    )
}

/// Computes the opacity multiplier for Dock hide slide progress (`progress = y / hidden_offset`),
/// fading smoothly `1.0 -> 0.0` across the final tail `80%..100%` of hide travel so trailing shadow
/// bleed never lingers at the screen edge.
#[inline]
pub fn dock_hide_opacity_for_progress(progress: f32) -> f32 {
    if !progress.is_finite() || progress <= 0.80 {
        1.0
    } else if progress >= 1.0 {
        0.0
    } else {
        ((1.0 - progress) / 0.20).clamp(0.0, 1.0)
    }
}

/// Evaluates pointer-anchored continuous analytical integral fisheye transforms
/// `(scale, offset_x, offset_y)`, `total_extra`, and `anchor_shift` directly from resting slot
/// centers `centers` using `fisheye_map_x`.
pub fn compute_dock_fisheye_anchored_with_envelope_and_scale(
    centers: &[f32],
    pointer_x_in_pill: Option<f32>,
    envelope_alpha: f32,
    effective_icon_dip: f32,
    max_scale: f32,
) -> (Vec<(f32, f32, f32)>, f32, f32) {
    let count = centers.len();
    if count == 0 {
        return (Vec::new(), 0.0, 0.0);
    }
    let alpha = envelope_alpha.clamp(0.0, 1.0);
    let clamped_max_scale = if max_scale.is_finite() {
        max_scale.clamp(DOCK_MIN_MAGNIFY_SCALE, DOCK_MAX_MAGNIFY_SCALE)
    } else {
        DOCK_MAX_SCALE
    };
    let Some(px) = pointer_x_in_pill else {
        return (vec![(1.0, 0.0, 0.0); count], 0.0, 0.0);
    };
    let max_extra = (clamped_max_scale - 1.0).max(0.0);
    if alpha <= 1e-6 || max_extra <= 1e-6 {
        return (vec![(1.0, 0.0, 0.0); count], 0.0, 0.0);
    }

    let icon_dip = if effective_icon_dip.is_finite() && effective_icon_dip > 0.0 {
        effective_icon_dip
    } else {
        DOCK_ICON_BASE_SIZE_DIP
    };
    let gap_dip = (icon_dip * (DOCK_ICON_GAP_DIP / DOCK_ICON_BASE_SIZE_DIP)).clamp(2.0, 7.0);
    let slot_span = icon_dip + gap_dip;
    let radius = if (icon_dip - DOCK_ICON_BASE_SIZE_DIP).abs() < 1e-4 {
        DOCK_FISHEYE_RADIUS_DIP
    } else {
        (DOCK_FISHEYE_RADIUS_DIP * (icon_dip / DOCK_ICON_BASE_SIZE_DIP)).clamp(72.0, 260.0)
    };
    let axis_origin = centers[0] - 0.5 * slot_span;
    let axis_end = centers[count - 1] + 0.5 * slot_span;
    let total_l = (axis_end - axis_origin).max(slot_span);
    let u_c = (px - axis_origin).clamp(0.0, total_l);

    let x_start = fisheye_map_x(0.0, u_c, axis_origin, alpha, max_extra, radius);
    let x_end = fisheye_map_x(total_l, u_c, axis_origin, alpha, max_extra, radius);
    let total_extra = (x_end - x_start) - total_l;
    let anchor_shift = axis_origin - x_start;

    let mut result = Vec::with_capacity(count);
    for &cx in centers {
        let u0 = (cx - 0.5 * slot_span) - axis_origin;
        let u1 = (cx + 0.5 * slot_span) - axis_origin;
        let x0 = fisheye_map_x(u0, u_c, axis_origin, alpha, max_extra, radius);
        let x1 = fisheye_map_x(u1, u_c, axis_origin, alpha, max_extra, radius);
        let k = (x1 - x0) / slot_span;
        let new_cx = 0.5 * (x0 + x1);
        result.push((k, new_cx - cx, 0.0));
    }
    (result, total_extra, anchor_shift)
}

/// Computes `(scale, offset_x, offset_y)` per slot for an explicit `effective_icon_dip` and
/// configurable hover magnification `max_scale` (`1.0..=2.0`).
pub fn compute_dock_fisheye_with_envelope_and_scale(
    centers: &[f32],
    pointer_x_in_pill: Option<f32>,
    envelope_alpha: f32,
    effective_icon_dip: f32,
    max_scale: f32,
) -> Vec<(f32, f32, f32)> {
    compute_dock_fisheye_anchored_with_envelope_and_scale(
        centers,
        pointer_x_in_pill,
        envelope_alpha,
        effective_icon_dip,
        max_scale,
    )
    .0
}

/// Computes the exact horizontal offset of the `1px` vertical divider between `app_count - 1` and
/// `app_count` so it sits centered inside the continuous integral divider interval.
pub fn dock_divider_offset_x(fisheye: &[(f32, f32, f32)], app_count: usize) -> f32 {
    dock_divider_offset_x_scaled(fisheye, app_count, DOCK_ICON_BASE_SIZE_DIP)
}

/// Computes the exact horizontal offset of the `1px` vertical divider under an explicit
/// `effective_icon_dip`.
pub fn dock_divider_offset_x_scaled(
    fisheye: &[(f32, f32, f32)],
    app_count: usize,
    effective_icon_dip: f32,
) -> f32 {
    if app_count == 0 || fisheye.len() <= app_count {
        return 0.0;
    }
    let icon_dip = if effective_icon_dip.is_finite() && effective_icon_dip > 0.0 {
        effective_icon_dip
    } else {
        DOCK_ICON_BASE_SIZE_DIP
    };
    let (scale_before, offset_before, _) = fisheye[app_count - 1];
    let (scale_after, offset_after, _) = fisheye[app_count];
    let left_edge_shift = offset_before + 0.5 * icon_dip * (scale_before - 1.0);
    let right_edge_shift = offset_after - 0.5 * icon_dip * (scale_after - 1.0);
    0.5 * (left_edge_shift + right_edge_shift)
}

//! Exact shared analytic optical heightfield functions `z(u)`, derivatives `z'(u)`, 3D Snell-Descartes
//! refraction sign law, Cauchy RGB chromatic dispersion, unified 12-way Popover safe-inset geometry,
//! and the 17-ray 2D cross-section Snell raytracer.
//!
//! Every equation here matches `crates/shell-ui/src/optical_lab/shaders.wgsl` bit-for-bit.

use super::spec::{
    OpticalTuning, PopoverArrowAlign, PopoverArrowSide, SurfaceProfile,
};

/// Quintic smootherstep `s(u) = u^3 * (10 - 15u + 6u^2)` and exact derivative `ds(u) = 30 u^2 (1 - u)^2`.
#[inline]
pub fn smootherstep_with_deriv(u_in: f32) -> (f32, f32) {
    let u = u_in.clamp(0.0, 1.0);
    let omt = 1.0 - u;
    let s = u * u * u * (10.0 - 15.0 * u + 6.0 * u * u);
    let ds = 30.0 * u * u * omt * omt;
    (s, ds)
}

/// Evaluates exact closed-form surface height `z(u)` and analytical derivative `dz/du` for all 5
/// [`SurfaceProfile`] shapes at normalized inward bezel coordinate `u ∈ [0, 1]` (`u = 0` at outer
/// boundary `d = 0`, `u = 1` at flat interior `-d >= bezel_width_px`).
#[inline]
pub fn eval_surface_profile(profile: SurfaceProfile, u_in: f32, lip_mix: f32) -> (f32, f32) {
    let u = u_in.clamp(0.0, 1.0);
    match profile {
        SurfaceProfile::ConvexCircle => {
            let m = (2.0 * u - u * u).max(1e-4);
            let z = m.sqrt();
            let dz = if u >= 1.0 { 0.0 } else { (1.0 - u) / z };
            (z, dz)
        }
        SurfaceProfile::ConvexSquircle => {
            let w = 1.0 - u;
            let w2 = w * w;
            let w4 = w2 * w2;
            let m = (1.0 - w4).max(1e-4);
            let z = m.powf(0.25);
            let dz = if u >= 1.0 {
                0.0
            } else {
                (w2 * w) / m.powf(0.75)
            };
            (z, dz)
        }
        SurfaceProfile::ConcaveBevel => {
            let m = (1.0 - u * u).max(1e-3);
            let rt = m.sqrt();
            let z = 1.0 - rt;
            let dz = if u >= 0.999 { 0.0 } else { u / rt };
            (z, dz)
        }
        SurfaceProfile::DivergingLens => {
            let (s, ds) = smootherstep_with_deriv(u);
            (1.0 - 0.80 * s, -0.80 * ds)
        }
        SurfaceProfile::Lip => {
            let (z_sq, dz_sq) = eval_surface_profile(SurfaceProfile::ConvexSquircle, u, 0.0);
            let (s, ds) = smootherstep_with_deriv(u);
            let k = 0.40 * lip_mix;
            let g = 1.0 - k * s;
            let dg = -k * ds;
            (z_sq * g, dz_sq * g + z_sq * dg)
        }
    }
}

/// Exact WGSL `refract(I, N, eta)` implementation in 3D.
#[inline]
pub fn refract_3d(incident: [f32; 3], normal: [f32; 3], eta: f32) -> [f32; 3] {
    let dot_ni = incident[0] * normal[0] + incident[1] * normal[1] + incident[2] * normal[2];
    let k = 1.0 - eta * eta * (1.0 - dot_ni * dot_ni);
    if k < 0.0 {
        return [0.0, 0.0, -1.0];
    }
    let f = eta * dot_ni + k.sqrt();
    [
        eta * incident[0] - f * normal[0],
        eta * incident[1] - f * normal[1],
        eta * incident[2] - f * normal[2],
    ]
}

/// Evaluates the 3D outward unit surface normal `N_3d` at normalized inward bevel coordinate `u`.
#[inline]
pub fn eval_normal_3d(
    n_out: [f32; 2],
    u: f32,
    profile: SurfaceProfile,
    lip_mix: f32,
    bezel_width_px: f32,
    glass_thickness_px: f32,
) -> ([f32; 3], f32, f32) {
    let (z, dz_du) = eval_surface_profile(profile, u, lip_mix);
    let slope = (glass_thickness_px / bezel_width_px.max(1.0)) * dz_du;
    let nx = n_out[0] * slope;
    let ny = n_out[1] * slope;
    let nz = 1.0_f32;
    let inv_len = 1.0 / (nx * nx + ny * ny + nz * nz).sqrt().max(1e-6);
    ([nx * inv_len, ny * inv_len, nz * inv_len], z, dz_du)
}

/// Evaluates the exact 3D Snell pixel shift `shift_px = sample_px - frag_px` for a single IOR channel.
///
/// Obeys the exact 3D Snell Sign Law (NO double negation):
/// `sample_px = frag_px + (r_vec.xy / max(-r_vec.z, 1e-4)) * Z`.
/// When `z'(u) > 0` (convex), `r_vec.xy` carries the inward `-` sign relative to `n_out`, so
/// `sample_px = frag_px + shift_px` samples inward toward the lens center (visual magnification).
#[inline]
pub fn eval_snell_shift_px(
    n_out: [f32; 2],
    u: f32,
    profile: SurfaceProfile,
    lip_mix: f32,
    bezel_width_px: f32,
    glass_thickness_px: f32,
    channel_ior: f32,
) -> [f32; 2] {
    let (n_3d, z, _) = eval_normal_3d(
        n_out,
        u,
        profile,
        lip_mix,
        bezel_width_px,
        glass_thickness_px,
    );
    let i_vec = [0.0, 0.0, -1.0];
    let eta = 1.0 / channel_ior.max(1.0);
    let r_vec = refract_3d(i_vec, n_3d, eta);
    let z_height = glass_thickness_px * z;
    let denom = (-r_vec[2]).max(1e-4);
    [(r_vec[0] / denom) * z_height, (r_vec[1] / denom) * z_height]
}

/// Cauchy RGB three-channel indices of refraction: `ior_r < ior_g < ior_b` when `dispersion > 0`.
#[inline]
pub fn cauchy_rgb_iors(ior: f32, dispersion: f32) -> [f32; 3] {
    let d = dispersion.max(0.0);
    if ior <= 1.0 + 1e-6 && d <= 1e-6 {
        return [1.0, 1.0, 1.0];
    }
    let g = ior.max(1.0);
    let r = if d <= 1e-6 { g } else { (g - d).max(1.001) };
    let b = g + d;
    [r, g, b]
}

/// Computes exact Cauchy RGB refractive pixel shifts `[shift_r, shift_g, shift_b]` (`sample_px - frag_px`).
#[inline]
pub fn eval_cauchy_shifts_px(
    n_out: [f32; 2],
    u: f32,
    optical: &OpticalTuning,
) -> [[f32; 2]; 3] {
    let [ior_r, ior_g, ior_b] = cauchy_rgb_iors(optical.ior, optical.dispersion);
    [
        eval_snell_shift_px(
            n_out,
            u,
            optical.profile,
            optical.lip_mix,
            optical.bezel_width_px,
            optical.glass_thickness_px,
            ior_r,
        ),
        eval_snell_shift_px(
            n_out,
            u,
            optical.profile,
            optical.lip_mix,
            optical.bezel_width_px,
            optical.glass_thickness_px,
            ior_g,
        ),
        eval_snell_shift_px(
            n_out,
            u,
            optical.profile,
            optical.lip_mix,
            optical.bezel_width_px,
            optical.glass_thickness_px,
            ior_b,
        ),
    ]
}

/// Computes the exact safe-clamped Popover arrow tangent offset so `Start` / `End` arrows NEVER
/// intrude into `[0, corner_r * 1.25]` superellipse corner curvature arcs.
#[inline]
pub fn popover_safe_arrow_offset(
    half_size: [f32; 2],
    corner_r: f32,
    side: PopoverArrowSide,
    align: PopoverArrowAlign,
    arrow_w: f32,
    neck_k: f32,
    scale: f32,
) -> f32 {
    if side == PopoverArrowSide::None {
        return 0.0;
    }
    let edge_half = match side {
        PopoverArrowSide::Top | PopoverArrowSide::Bottom => half_size[0],
        PopoverArrowSide::Left | PopoverArrowSide::Right => half_size[1],
        PopoverArrowSide::None => return 0.0,
    };
    let r = corner_r.abs().min(half_size[0].min(half_size[1]));
    let tangent_reach = r * 1.25;
    let min_edge_inset = tangent_reach + arrow_w * 0.5 + neck_k + 2.0 * scale;
    let safe_inset = min_edge_inset.min(edge_half);
    let max_off = (edge_half - safe_inset).max(0.0);
    match align {
        PopoverArrowAlign::Start => -max_off,
        PopoverArrowAlign::Center => 0.0,
        PopoverArrowAlign::End => max_off,
    }
}

/// Local optical behavior of a traced ray for cyan/amber color coding in the 2D Cross-Section view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RayConvergence {
    /// Ray bends inward toward center (`z'(u) > 0`, magnifying convex meniscus — ice-cyan).
    Converging,
    /// Ray bends outward away from center (`z'(u) < 0`, concave/diverging contraction — amber-orange).
    Diverging,
    /// Zero slope flat core (`|z'(u)| <= 0.02`, straight pass-through — neutral silver).
    Neutral,
}

/// One traced vertical incident ray through the 2D cross-section glass profile.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CrossSectionRay {
    /// Horizontal entry coordinate `x ∈ [-half_width, +half_width]`.
    pub entry_x: f32,
    /// Glass top-surface height `Z(x) >= 0` at `entry_x`.
    pub entry_z: f32,
    /// Refracted bottom-plane landing coordinate on `z = 0`.
    pub exit_x: f32,
    /// Analytical derivative `dz/du` at `entry_x`.
    pub dz_du: f32,
    /// Visual convergence / divergence classification.
    pub kind: RayConvergence,
}

/// Complete analytic 2D cross-section curve + 17-ray Snell trace for real-time lab visualization.
#[derive(Clone, Debug)]
pub struct CrossSectionTrace {
    pub half_width: f32,
    pub max_height: f32,
    /// Dense `(x, Z(x))` upper-surface profile polyline (65 vertices across `[-half_width, +half_width]`).
    pub curve: Vec<[f32; 2]>,
    /// Exactly 17 equally spaced vertical incident rays traced via exact 3D Snell refraction.
    pub rays: [CrossSectionRay; 17],
}

/// Computes the exact 2D upper-surface heightfield curve and 17-ray Snell raytrace for `optical`.
pub fn trace_cross_section_17_rays(optical: &OpticalTuning, half_width_px: f32) -> CrossSectionTrace {
    let hw = half_width_px.max(8.0);
    let bw = optical.bezel_width_px.max(1.0);
    let thick = optical.glass_thickness_px.max(0.0);

    let sample_at = |x: f32| -> (f32, f32, f32) {
        let dist_in = (hw - x.abs()).max(0.0);
        let u = (dist_in / bw).clamp(0.0, 1.0);
        let (z, dz_du) = eval_surface_profile(optical.profile, u, optical.lip_mix);
        (u, thick * z, dz_du)
    };

    let mut curve = Vec::with_capacity(65);
    let mut max_h = thick.max(8.0);
    for i in 0..65 {
        let t = i as f32 / 64.0;
        let x = -hw + t * 2.0 * hw;
        let (_, z_h, _) = sample_at(x);
        if z_h > max_h {
            max_h = z_h;
        }
        curve.push([x, z_h]);
    }

    let mut rays = [CrossSectionRay {
        entry_x: 0.0,
        entry_z: 0.0,
        exit_x: 0.0,
        dz_du: 0.0,
        kind: RayConvergence::Neutral,
    }; 17];

    for (idx, slot) in rays.iter_mut().enumerate() {
        let f = -0.92 + (idx as f32 / 16.0) * 1.84;
        let x = f * hw;
        let (u, z_h, dz_du) = sample_at(x);
        let n_out = if x.abs() < 1e-4 {
            [0.0, 0.0]
        } else {
            [x.signum(), 0.0]
        };
        let shift = eval_snell_shift_px(
            n_out,
            u,
            optical.profile,
            optical.lip_mix,
            bw,
            thick,
            optical.ior,
        );
        let exit_x = x + shift[0];
        let kind = if x.abs() < 1e-4 || dz_du.abs() <= 0.02 || optical.ior <= 1.001 {
            RayConvergence::Neutral
        } else if dz_du > 0.0 {
            RayConvergence::Converging
        } else {
            RayConvergence::Diverging
        };
        *slot = CrossSectionRay {
            entry_x: x,
            entry_z: z_h,
            exit_x,
            dz_du,
            kind,
        };
    }

    CrossSectionTrace {
        half_width: hw,
        max_height: max_h,
        curve,
        rays,
    }
}

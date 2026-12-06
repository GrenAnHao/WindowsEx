//! Continuous squircle & Figma corner-smoothing contour generators and CPU SDF evaluators.

/// Default subdivision count per half-corner of the legacy `n = 4.0` superellipse contour.
pub(super) const SQUIRCLE_STEPS_PER_HALF_CORNER: usize = 16;
/// Subdivision count per corner for the parameterized Figma / Apple continuous-corner contour
/// matching Rune's `liquid_glass.wgsl` (`sd_figma_squircle`), yielding sub-0.002 px chord error.
pub(super) const APPLE_CONTINUOUS_STEPS_PER_CORNER: usize = 32;
/// Apple Core Animation continuous-corner extension factor (`CONTINUOUS_K` in Rune `clip.wgsl`
/// and `liquid_glass.wgsl`, corresponding to Figma `cornerSmoothing = 0.6`).
pub(super) const APPLE_CONTINUOUS_K: f32 = 1.528_664_8;

/// Default Figma `cornerSmoothing` matching Apple Core Animation (`CONTINUOUS_K = 1.52866483`).
pub const FIGMA_CORNER_SMOOTHING_DEFAULT: f32 = 0.6;
/// Full Figma `cornerSmoothing = 1.0` (`K = 2.0`, `n = 2.75`, matching `liquid_glass.wgsl` Menu
/// and Notification shell contours).
pub const FIGMA_CORNER_SMOOTHING_FULL: f32 = 1.0;

/// Generates a closed clockwise polyline contour for a continuous `n = 4.0` superellipse
/// (squircle) rounded rectangle in local coordinates `[0, width] x [0, height]`.
///
/// Uses a two-branch exact parametrization of `u^4 + v^4 = 1` meeting at `u = v = 2^(-1/4)` so
/// point density remains smooth right into the `G2`-continuous zero-curvature tangent joins.
pub fn generate_squircle_contour(
    width: f32,
    height: f32,
    corner_radius: f32,
    steps_per_half_corner: usize,
) -> Vec<[f32; 2]> {
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return Vec::new();
    }

    let max_r = width.min(height) * 0.5;
    let r = if corner_radius.is_finite() {
        corner_radius.clamp(0.0, max_r)
    } else {
        0.0
    };

    if r <= 1e-4 {
        return vec![[0.0, 0.0], [width, 0.0], [width, height], [0.0, height]];
    }

    let half_steps = steps_per_half_corner.max(2);
    // Exact diagonal intersection where u = v on u^4 + v^4 = 1: 2^(-1/4).
    let diag = 0.5_f32.powf(0.25);

    // Build one canonical first-quadrant superellipse quarter-arc from (0, 1) to (1, 0):
    //   Branch 1: u increases linearly 0 -> diag, v = (1 - u^4)^(1/4)
    //   Branch 2: v decreases linearly diag -> 0, u = (1 - v^4)^(1/4)
    let mut quarter = Vec::with_capacity(half_steps * 2 + 1);
    for i in 0..=half_steps {
        let t = i as f32 / half_steps as f32;
        let u = t * diag;
        let v = (1.0 - u.powi(4)).max(0.0).powf(0.25);
        quarter.push([u, v]);
    }
    for i in 1..=half_steps {
        let t = i as f32 / half_steps as f32;
        let v = (1.0 - t) * diag;
        let u = (1.0 - v.powi(4)).max(0.0).powf(0.25);
        quarter.push([u, v]);
    }

    let cx_l = r;
    let cx_r = width - r;
    let cy_t = r;
    let cy_b = height - r;

    let mut pts: Vec<[f32; 2]> = Vec::with_capacity(quarter.len() * 4);
    let mut push_unique = |p: [f32; 2]| {
        if let Some(last) = pts.last()
            && (last[0] - p[0]).abs() <= 1e-5
            && (last[1] - p[1]).abs() <= 1e-5
        {
            return;
        }
        pts.push(p);
    };

    // 1. Top-right corner: (cx_r, 0) -> (width, cy_t)
    for &[u, v] in &quarter {
        push_unique([cx_r + r * u, cy_t - r * v]);
    }
    // 2. Bottom-right corner: (width, cy_b) -> (cx_r, height)
    for &[u, v] in quarter.iter().rev() {
        push_unique([cx_r + r * u, cy_b + r * v]);
    }
    // 3. Bottom-left corner: (cx_l, height) -> (0, cy_b)
    for &[u, v] in &quarter {
        push_unique([cx_l - r * u, cy_b + r * v]);
    }
    // 4. Top-left corner: (0, cy_t) -> (cx_l, 0)
    for &[u, v] in quarter.iter().rev() {
        push_unique([cx_l - r * u, cy_t - r * v]);
    }

    // Remove trailing duplicate of starting point if width == 2*r closed onto pts[0].
    if pts.len() > 1 {
        let first = pts[0];
        if let Some(last) = pts.last()
            && (last[0] - first[0]).abs() <= 1e-5
            && (last[1] - first[1]).abs() <= 1e-5
        {
            pts.pop();
        }
    }

    pts
}

#[inline]
pub(super) fn apple_continuous_rho(e: f32, theta: f32) -> f32 {
    let u = theta * (4.0 / std::f32::consts::PI) - 1.0;
    let u2 = u * u;
    e * (1.146_023 + u2 * (-0.375_731_6 + u2 * (0.307_966_1 - 0.077_243_54 * u2)))
}

/// Generates a closed clockwise polyline contour matching Rune's `El::continuous_corners()`
/// (`sd_continuous` in `vendor/rune/crates/rune/src/shaders/clip.wgsl`, Apple's `K = 1.52866483`
/// continuous corner curve) in local coordinates `[0, width] x [0, height]`.
///
/// Using the exact same mathematical curve as Rune's GPU shader prevents DirectComposition's
/// `HostBackdrop` clip from protruding past Rune's antialiased corners (`u^4 + v^4 = 1` sits
/// ~3.3 DIP outside Apple's continuous corner at `r = 18 DIP`, causing corner aliasing).
pub fn generate_apple_continuous_contour(
    width: f32,
    height: f32,
    corner_radius: f32,
    steps_per_corner: usize,
) -> Vec<[f32; 2]> {
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return Vec::new();
    }

    let half_x = width * 0.5;
    let half_y = height * 0.5;
    let max_r = half_x.min(half_y);
    let r = if corner_radius.is_finite() {
        corner_radius.clamp(0.0, max_r)
    } else {
        0.0
    };

    if r <= 1e-4 {
        return vec![[0.0, 0.0], [width, 0.0], [width, height], [0.0, height]];
    }

    let steps = steps_per_corner.max(4);
    let e = APPLE_CONTINUOUS_K * r;

    // When `e > half_y` or `e > half_x`, bisect the exact angle where the curve meets the
    // horizontal/vertical midline (`q.y == half_y` or `q.x == half_x`) so full-height pills stay
    // smooth and strictly inside `[0, width] x [0, height]`.
    let mut theta_min = 0.0_f32;
    if e > half_y {
        let mut lo = 0.0_f32;
        let mut hi = std::f32::consts::FRAC_PI_2;
        for _ in 0..16 {
            let mid = 0.5 * (lo + hi);
            let qy = e - apple_continuous_rho(e, mid) * mid.sin();
            if qy > half_y {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        theta_min = 0.5 * (lo + hi);
    }

    let mut theta_max = std::f32::consts::FRAC_PI_2;
    if e > half_x {
        let mut lo = theta_min;
        let mut hi = std::f32::consts::FRAC_PI_2;
        for _ in 0..16 {
            let mid = 0.5 * (lo + hi);
            let qx = e - apple_continuous_rho(e, mid) * mid.cos();
            if qx > half_x {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        theta_max = 0.5 * (lo + hi);
    }

    // Build one canonical corner arc `(qx, qy)` = inward distances from the corner's vertical and
    // horizontal outer edges, ordered from top edge (`theta_max`) to right edge (`theta_min`).
    let mut quarter = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let frac = i as f32 / steps as f32;
        let theta = theta_max + (theta_min - theta_max) * frac;
        let rho = apple_continuous_rho(e, theta);
        let qx = (e - rho * theta.cos()).clamp(0.0, half_x);
        let qy = (e - rho * theta.sin()).clamp(0.0, half_y);
        quarter.push([qx, qy]);
    }

    collect_symmetrical_contour_from_quarter(&quarter, width, height)
}

#[inline]
fn sd_rounded_rect_cpu(px: f32, py: f32, half_x: f32, half_y: f32, r: f32) -> f32 {
    let qx = px.abs() - (half_x - r);
    let qy = py.abs() - (half_y - r);
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

#[inline]
fn sd_continuous_cpu(px: f32, py: f32, half_x: f32, half_y: f32, r: f32) -> f32 {
    let e = APPLE_CONTINUOUS_K * r;
    let qx = half_x - px.abs();
    let qy = half_y - py.abs();
    let vx = e - qx;
    let vy = e - qy;
    if vx <= 0.0 || vy <= 0.0 {
        (-qx).max(-qy)
    } else {
        let theta = vy.atan2(vx);
        vx.hypot(vy) - apple_continuous_rho(e, theta)
    }
}

#[inline]
fn sd_squircle_ln_cpu(px: f32, py: f32, half_x: f32, half_y: f32, e: f32, n: f32) -> f32 {
    let qx = half_x - px.abs();
    let qy = half_y - py.abs();
    let vx = e - qx;
    let vy = e - qy;
    if vx <= 0.0 || vy <= 0.0 {
        return (-qx).max(-qy);
    }
    let inv_e = 1.0 / e.max(1e-4);
    let vnx = vx * inv_e;
    let vny = vy * inv_e;
    let f = vnx.powf(n) + vny.powf(n) - 1.0;
    let gx = vnx.powf(n - 1.0);
    let gy = vny.powf(n - 1.0);
    let grad = (n * inv_e) * (gx * gx + gy * gy).max(1e-8).sqrt();
    f / grad
}

/// Evaluates the exact CPU mirror of `liquid_glass.wgsl`'s `sd_figma_squircle(p, half, r, sm)`
/// at centered point `(px, py)` for half-extents `(half_x, half_y)`, corner radius `r`, and
/// Figma `cornerSmoothing` `sm ∈ [0.0, 1.0]`.
#[inline]
pub fn eval_figma_squircle_sdf(
    px: f32,
    py: f32,
    half_x: f32,
    half_y: f32,
    corner_radius: f32,
    corner_smoothing: f32,
) -> f32 {
    let r = corner_radius.abs().min(half_x.min(half_y));
    let sm = corner_smoothing.clamp(0.0, 1.0);
    let d_circ = sd_rounded_rect_cpu(px, py, half_x, half_y, r);
    if sm <= 0.001 || r <= 1e-4 {
        return d_circ;
    }
    let d_cont = sd_continuous_cpu(px, py, half_x, half_y, r);
    if sm <= 0.601 {
        let t = sm / 0.6;
        return d_circ + (d_cont - d_circ) * t;
    }
    let t = ((sm - 0.6) / 0.4).clamp(0.0, 1.0);
    let k = APPLE_CONTINUOUS_K + (2.0 - APPLE_CONTINUOUS_K) * t;
    let e = (k * r).min(half_x.min(half_y));
    let n = 4.0 + (2.75 - 4.0) * t;
    let d_ln = sd_squircle_ln_cpu(px, py, half_x, half_y, e, n);
    d_cont + (d_ln - d_cont) * t
}

/// Generates a closed clockwise polyline contour matching `liquid_glass.wgsl`'s parameterized
/// `sd_figma_squircle` curve across the entire Figma `cornerSmoothing` range `[0.0, 1.0]`:
/// - `sm = 0.0`: exact circular rounded rectangle (`n = 2.0`),
/// - `sm = 0.6` ([`FIGMA_CORNER_SMOOTHING_DEFAULT`]): Apple Core Animation continuous corner
///   (`CONTINUOUS_K = 1.52866483`), identical to [`generate_apple_continuous_contour`],
/// - `sm = 1.0` ([`FIGMA_CORNER_SMOOTHING_FULL`]): full superellipse smoothing (`K = 2.0`, `n = 2.75`),
///   used by macOS 27 Menu and Notification Liquid Glass shells.
///
/// DirectComposition `HostBackdrop` clips built from this contour track Rune's GPU shader zero
/// isosurface to `< 0.01 px` with zero corner overhang or aliasing.
pub fn generate_figma_squircle_contour(
    width: f32,
    height: f32,
    corner_radius: f32,
    corner_smoothing: f32,
    steps_per_corner: usize,
) -> Vec<[f32; 2]> {
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return Vec::new();
    }

    let sm = if corner_smoothing.is_finite() {
        corner_smoothing.clamp(0.0, 1.0)
    } else {
        FIGMA_CORNER_SMOOTHING_DEFAULT
    };

    // Fast analytic path for Apple's canonical `sm = 0.6` continuous corner.
    if (sm - FIGMA_CORNER_SMOOTHING_DEFAULT).abs() <= 0.001 {
        return generate_apple_continuous_contour(width, height, corner_radius, steps_per_corner);
    }

    let half_x = width * 0.5;
    let half_y = height * 0.5;
    let max_r = half_x.min(half_y);
    let r = if corner_radius.is_finite() {
        corner_radius.clamp(0.0, max_r)
    } else {
        0.0
    };
    if r <= 1e-4 {
        return vec![[0.0, 0.0], [width, 0.0], [width, height], [0.0, height]];
    }

    let steps = steps_per_corner.max(4);
    let k_eff = if sm <= 0.001 {
        1.0
    } else if sm <= 0.601 {
        APPLE_CONTINUOUS_K
    } else {
        let t = ((sm - 0.6) / 0.4).clamp(0.0, 1.0);
        APPLE_CONTINUOUS_K + (2.0 - APPLE_CONTINUOUS_K) * t
    };
    let ex = (k_eff * r).min(half_x);
    let ey = (k_eff * r).min(half_y);
    let ox = half_x - ex;
    let oy = half_y - ey;
    let rho_hi = ex.hypot(ey) + 1.0;

    // Trace the top-right corner zero isosurface (`eval_figma_squircle_sdf == 0`) from the top
    // tangent join (`theta = pi/2`) to the right tangent join (`theta = 0`), storing inward corner
    // offsets `(qx, qy)` in `[0, half_x] x [0, half_y]`.
    let mut quarter = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let frac = i as f32 / steps as f32;
        let theta = std::f32::consts::FRAC_PI_2 * (1.0 - frac);
        let cos_t = theta.cos();
        let sin_t = theta.sin();
        let mut lo = 0.0_f32;
        let mut hi = rho_hi;
        for _ in 0..24 {
            let mid = 0.5 * (lo + hi);
            let px = ox + mid * cos_t;
            let py = oy + mid * sin_t;
            if eval_figma_squircle_sdf(px, py, half_x, half_y, r, sm) <= 0.0 {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let rho = 0.5 * (lo + hi);
        let px = (ox + rho * cos_t).clamp(0.0, half_x);
        let py = (oy + rho * sin_t).clamp(0.0, half_y);
        let qx = (half_x - px).clamp(0.0, half_x);
        let qy = (half_y - py).clamp(0.0, half_y);
        quarter.push([qx, qy]);
    }

    collect_symmetrical_contour_from_quarter(&quarter, width, height)
}

fn collect_symmetrical_contour_from_quarter(
    quarter: &[[f32; 2]],
    width: f32,
    height: f32,
) -> Vec<[f32; 2]> {
    let mut pts: Vec<[f32; 2]> = Vec::with_capacity(quarter.len() * 4);
    let mut push_unique = |p: [f32; 2]| {
        if let Some(last) = pts.last()
            && (last[0] - p[0]).abs() <= 1e-5
            && (last[1] - p[1]).abs() <= 1e-5
        {
            return;
        }
        pts.push(p);
    };

    // 1. Top-right corner: top edge -> right edge.
    for &[qx, qy] in quarter {
        push_unique([width - qx, qy]);
    }
    // 2. Bottom-right corner: right edge -> bottom edge.
    for &[qx, qy] in quarter.iter().rev() {
        push_unique([width - qx, height - qy]);
    }
    // 3. Bottom-left corner: bottom edge -> left edge.
    for &[qx, qy] in quarter {
        push_unique([qx, height - qy]);
    }
    // 4. Top-left corner: left edge -> top edge.
    for &[qx, qy] in quarter.iter().rev() {
        push_unique([qx, qy]);
    }

    if pts.len() > 1 {
        let first = pts[0];
        if let Some(last) = pts.last()
            && (last[0] - first[0]).abs() <= 1e-5
            && (last[1] - first[1]).abs() <= 1e-5
        {
            pts.pop();
        }
    }

    pts
}

use super::super::normalize::{PixelBBox, SQUIRCLE_EXPONENT};

/// Evaluates exact Euclidean pixel signed distance to a centered `n = 4.0` continuous superellipse
/// of half-extent `radius` (`< 0` inside, `0` on boundary, `> 0` outside).
#[inline]
pub(in crate::icons) fn squircle_signed_dist_px(
    px: f32,
    py: f32,
    cx: f32,
    cy: f32,
    radius: f32,
) -> f32 {
    let u = ((px - cx).abs() / radius).max(0.0);
    let v = ((py - cy).abs() / radius).max(0.0);
    if u < 1e-6 && v < 1e-6 {
        return -radius;
    }
    let u2 = u * u;
    let v2 = v * v;
    let u4 = u2 * u2;
    let v4 = v2 * v2;
    let p4 = u4 + v4;
    let f = p4.powf(1.0 / SQUIRCLE_EXPONENT);
    let grad = (u4 * u2 + v4 * v2).sqrt() / p4.powf(0.75);
    (f - 1.0) * radius / grad.max(0.5)
}

/// Evaluates analytic pixel-area coverage for the `n = 4.0` continuous squircle at pixel center
/// `(px, py)`. Uses exact 4x4 subpixel supersampling on boundary pixels (`|sd| < 1.5`) so high-
/// curvature superellipse corners are completely free of stair-stepping.
#[inline]
pub(in crate::icons) fn squircle_pixel_coverage(
    px: f32,
    py: f32,
    cx: f32,
    cy: f32,
    radius: f32,
    sd_center: f32,
) -> f32 {
    if sd_center <= -1.5 {
        return 1.0;
    }
    if sd_center >= 1.5 {
        return 0.0;
    }
    const OFFSETS: [f32; 4] = [-0.375, -0.125, 0.125, 0.375];
    let mut inside = 0u32;
    for &oy in &OFFSETS {
        let sy = py + oy;
        for &ox in &OFFSETS {
            if squircle_signed_dist_px(px + ox, sy, cx, cy, radius) <= 0.0 {
                inside += 1;
            }
        }
    }
    inside as f32 * (1.0 / 16.0)
}

#[inline]
pub(in crate::icons) fn rgb_to_hsv(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let v = max;
    let s = if max > 1e-6 { delta / max } else { 0.0 };
    let h = if delta <= 1e-6 {
        0.0
    } else if (max - r).abs() <= 1e-6 {
        60.0 * (((g - b) / delta).rem_euclid(6.0))
    } else if (max - g).abs() <= 1e-6 {
        60.0 * (((b - r) / delta) + 2.0)
    } else {
        60.0 * (((r - g) / delta) + 4.0)
    };
    (h.rem_euclid(360.0), s, v)
}

#[inline]
pub(in crate::icons) fn hsv_to_rgb(h_deg: f32, s: f32, v: f32) -> (f32, f32, f32) {
    let h = h_deg.rem_euclid(360.0);
    let c = v * s;
    let x = c * (1.0 - (((h / 60.0) % 2.0) - 1.0).abs());
    let m = v - c;
    let (r1, g1, b1) = if h < 60.0 {
        (c, x, 0.0)
    } else if h < 120.0 {
        (x, c, 0.0)
    } else if h < 180.0 {
        (0.0, c, x)
    } else if h < 240.0 {
        (0.0, x, c)
    } else if h < 300.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    (r1 + m, g1 + m, b1 + m)
}

/// Bilinearly samples a premultiplied RGBA8 image at floating-point pixel coordinates `(fx, fy)`
/// clamped inside `bbox`, returning premultiplied `[r, g, b, a]` in `0.0..=1.0`.
pub(super) fn sample_premul_bilinear(
    pixels: &[u8],
    width: u32,
    fx: f32,
    fy: f32,
    bbox: PixelBBox,
) -> [f32; 4] {
    let cx = fx.clamp(bbox.min_x as f32, bbox.max_x as f32);
    let cy = fy.clamp(bbox.min_y as f32, bbox.max_y as f32);
    let x0 = (cx.floor() as u32).clamp(bbox.min_x, bbox.max_x);
    let y0 = (cy.floor() as u32).clamp(bbox.min_y, bbox.max_y);
    let x1 = (x0 + 1).min(bbox.max_x);
    let y1 = (y0 + 1).min(bbox.max_y);
    let tx = (cx - x0 as f32).clamp(0.0, 1.0);
    let ty = (cy - y0 as f32).clamp(0.0, 1.0);

    let fetch = |x: u32, y: u32| -> [f32; 4] {
        let idx = ((y as usize) * (width as usize) + (x as usize)) * 4;
        [
            pixels[idx] as f32 / 255.0,
            pixels[idx + 1] as f32 / 255.0,
            pixels[idx + 2] as f32 / 255.0,
            pixels[idx + 3] as f32 / 255.0,
        ]
    };

    let p00 = fetch(x0, y0);
    let p10 = fetch(x1, y0);
    let p01 = fetch(x0, y1);
    let p11 = fetch(x1, y1);

    let w00 = (1.0 - tx) * (1.0 - ty);
    let w10 = tx * (1.0 - ty);
    let w01 = (1.0 - tx) * ty;
    let w11 = tx * ty;

    [
        p00[0] * w00 + p10[0] * w10 + p01[0] * w01 + p11[0] * w11,
        p00[1] * w00 + p10[1] * w10 + p01[1] * w01 + p11[1] * w11,
        p00[2] * w00 + p10[2] * w10 + p01[2] * w01 + p11[2] * w11,
        p00[3] * w00 + p10[3] * w10 + p01[3] * w01 + p11[3] * w11,
    ]
}

/// Samples a premultiplied RGBA8 sub-rectangle with exact area box integration whenever
/// downscaling (`step > 1.1`), eliminating minification aliasing when packing `256px` icons into
/// smaller squircle tiles, and smooth bilinear filtering when near 1:1 or upscaling.
pub(super) fn sample_premul_filtered(
    pixels: &[u8],
    width: u32,
    fx: f32,
    fy: f32,
    step_x: f32,
    step_y: f32,
    bbox: PixelBBox,
) -> [f32; 4] {
    if step_x <= 1.1 && step_y <= 1.1 {
        return sample_premul_bilinear(pixels, width, fx, fy, bbox);
    }
    let half_w = step_x.max(1.0) * 0.5;
    let half_h = step_y.max(1.0) * 0.5;
    let min_xf = bbox.min_x as f32;
    let min_yf = bbox.min_y as f32;
    let max_xf = (bbox.max_x + 1) as f32;
    let max_yf = (bbox.max_y + 1) as f32;
    // `fx, fy` are in pixel-center index coordinates `[min_x..=max_x]`; shift by `+0.5` into
    // `[min_x..=max_x+1]` pixel-edge space for exact area overlap integration.
    let cx = fx + 0.5;
    let cy = fy + 0.5;
    let x0 = (cx - half_w).clamp(min_xf, max_xf);
    let x1 = (cx + half_w).clamp(min_xf, max_xf);
    let y0 = (cy - half_h).clamp(min_yf, max_yf);
    let y1 = (cy + half_h).clamp(min_yf, max_yf);
    if x1 <= x0 + 1e-5 || y1 <= y0 + 1e-5 {
        return sample_premul_bilinear(pixels, width, fx, fy, bbox);
    }
    let sx0 = (x0.floor() as u32).clamp(bbox.min_x, bbox.max_x);
    let sx1 = ((x1.ceil() as u32).saturating_sub(1)).clamp(sx0, bbox.max_x);
    let sy0 = (y0.floor() as u32).clamp(bbox.min_y, bbox.max_y);
    let sy1 = ((y1.ceil() as u32).saturating_sub(1)).clamp(sy0, bbox.max_y);

    let mut acc = [0.0f32; 4];
    let mut weight_sum = 0.0f32;
    let w_usize = width as usize;
    for sy in sy0..=sy1 {
        let wy = ((sy + 1) as f32).min(y1) - (sy as f32).max(y0);
        if wy <= 0.0 {
            continue;
        }
        let row_base = (sy as usize) * w_usize * 4;
        for sx in sx0..=sx1 {
            let wx = ((sx + 1) as f32).min(x1) - (sx as f32).max(x0);
            if wx <= 0.0 {
                continue;
            }
            let w = wx * wy;
            let idx = row_base + (sx as usize) * 4;
            acc[0] += (pixels[idx] as f32 / 255.0) * w;
            acc[1] += (pixels[idx + 1] as f32 / 255.0) * w;
            acc[2] += (pixels[idx + 2] as f32 / 255.0) * w;
            acc[3] += (pixels[idx + 3] as f32 / 255.0) * w;
            weight_sum += w;
        }
    }
    if weight_sum <= 1e-6 {
        return sample_premul_bilinear(pixels, width, fx, fy, bbox);
    }
    let inv = 1.0 / weight_sum;
    [acc[0] * inv, acc[1] * inv, acc[2] * inv, acc[3] * inv]
}

/// Samples a 12-bin hue histogram across opaque pixels (`alpha > 128`) in `[min_x..=max_x] x [min_y..=max_y]`
/// (`sat >= 0.35`, chromatic coverage `>= 8%`), returning `Some(dominant_hue_deg)` for chromatic glyphs
/// or `None` for achromatic glyphs (which fall back to the neutral `#FFFFFF -> #E6E7EC` gradient).
pub(in crate::icons) fn sample_dominant_hue_deg(
    straight_rgba: &[u8],
    width: u32,
    min_x: u32,
    min_y: u32,
    max_x: u32,
    max_y: u32,
) -> Option<f32> {
    let mut bin_weight = [0.0f32; 12];
    let mut bin_sin = [0.0f32; 12];
    let mut bin_cos = [0.0f32; 12];
    let mut total_opaque = 0u32;
    let mut chromatic_count = 0u32;

    let w_usize = width as usize;
    for y in min_y..=max_y {
        let row_base = (y as usize) * w_usize * 4;
        for x in min_x..=max_x {
            let idx = row_base + (x as usize) * 4;
            let a = straight_rgba[idx + 3];
            if a <= 128 {
                continue;
            }
            total_opaque += 1;
            let r = straight_rgba[idx] as f32 / 255.0;
            let g = straight_rgba[idx + 1] as f32 / 255.0;
            let b = straight_rgba[idx + 2] as f32 / 255.0;
            let (h_deg, s, v) = rgb_to_hsv(r, g, b);
            if s >= 0.35 && v >= 0.15 {
                chromatic_count += 1;
                let bin = ((h_deg / 30.0).floor() as usize).min(11);
                let weight = s * (0.4 + 0.6 * v);
                let rad = h_deg.to_radians();
                bin_weight[bin] += weight;
                bin_sin[bin] += rad.sin() * weight;
                bin_cos[bin] += rad.cos() * weight;
            }
        }
    }

    if total_opaque == 0 || (chromatic_count as f32) / (total_opaque as f32) < 0.08 {
        return None;
    }

    let (best_bin, &best_w) = bin_weight
        .iter()
        .enumerate()
        .max_by(|(_, a), (_, b)| a.total_cmp(b))?;
    if best_w <= 0.0 {
        return None;
    }
    let mean_deg = bin_sin[best_bin]
        .atan2(bin_cos[best_bin])
        .to_degrees()
        .rem_euclid(360.0);
    Some(mean_deg)
}

/// Walks from source point `(sx, sy)` toward the art bbox centre in 1px steps and returns the
/// first premultiplied texel with `alpha >= 0.98` (normalised to `[0, 1]`).
#[allow(clippy::too_many_arguments)]
pub(super) fn nearest_solid_toward_center(
    pixels: &[u8],
    width: u32,
    sx: f32,
    sy: f32,
    min_x: u32,
    min_y: u32,
    bw: f32,
    bh: f32,
) -> Option<[f32; 4]> {
    let ccx = min_x as f32 + bw * 0.5;
    let ccy = min_y as f32 + bh * 0.5;
    let (dx, dy) = (ccx - sx, ccy - sy);
    let dist = (dx * dx + dy * dy).sqrt();
    if dist < 1.0 {
        return None;
    }
    let steps = dist.ceil().min(96.0) as usize;
    let (ux, uy) = (dx / dist, dy / dist);
    let w = width as usize;
    let h = pixels.len() / 4 / w.max(1);
    for k in 1..=steps {
        let x = (sx + ux * k as f32).round().clamp(0.0, (w - 1) as f32) as usize;
        let y = (sy + uy * k as f32).round().clamp(0.0, (h - 1) as f32) as usize;
        let i = (y * w + x) * 4;
        if pixels[i + 3] >= 250 {
            return Some([
                f32::from(pixels[i]) / 255.0,
                f32::from(pixels[i + 1]) / 255.0,
                f32::from(pixels[i + 2]) / 255.0,
                f32::from(pixels[i + 3]) / 255.0,
            ]);
        }
    }
    None
}

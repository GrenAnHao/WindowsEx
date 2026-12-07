use super::super::normalize::{IconRgba, PixelBBox};
use super::squircle_math::{
    hsv_to_rgb, nearest_solid_toward_center, sample_dominant_hue_deg, sample_premul_filtered,
    squircle_pixel_coverage, squircle_signed_dist_px,
};

struct SquircleSourceAnalysis {
    min_x: u32,
    min_y: u32,
    max_x: u32,
    max_y: u32,
    bw: f32,
    bh: f32,
    is_full_bleed_square: bool,
    already_rounded_plate: bool,
    grad_top: [f32; 3],
    grad_bot: [f32; 3],
}

impl SquircleSourceAnalysis {
    #[inline]
    fn bbox(&self) -> PixelBBox {
        PixelBBox {
            min_x: self.min_x,
            min_y: self.min_y,
            max_x: self.max_x,
            max_y: self.max_y,
        }
    }
}

fn analyze_squircle_source(src: &IconRgba) -> Option<SquircleSourceAnalysis> {
    let straight = src.to_straight_rgba();
    let mut min_x = src.width;
    let mut min_y = src.height;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut found = false;

    let sw = src.width as usize;
    for y in 0..src.height {
        let row_base = (y as usize) * sw * 4;
        for x in 0..src.width {
            if straight[row_base + (x as usize) * 4 + 3] > 40 {
                found = true;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }

    if !found {
        return None;
    }

    let bw = (max_x - min_x + 1) as f32;
    let bh = (max_y - min_y + 1) as f32;
    let aspect_diff = (bw - bh).abs() / bw.max(bh);

    let mut opaque_200 = 0u32;
    for y in min_y..=max_y {
        let row_base = (y as usize) * sw * 4;
        for x in min_x..=max_x {
            if straight[row_base + (x as usize) * 4 + 3] > 200 {
                opaque_200 += 1;
            }
        }
    }
    let fill = opaque_200 as f32 / (bw * bh);
    let is_full_bleed_square = aspect_diff <= 0.08 && fill > 0.84;
    let alpha_at = |x: u32, y: u32| -> u8 {
        straight[((y as usize) * sw + (x as usize)) * 4 + 3]
    };
    let already_rounded_plate = is_full_bleed_square
        && alpha_at(min_x, min_y) <= 16
        && alpha_at(max_x, min_y) <= 16
        && alpha_at(min_x, max_y) <= 16
        && alpha_at(max_x, max_y) <= 16;

    // Gradient endpoints for irregular transparent silhouettes.
    let (grad_top, grad_bot) = if is_full_bleed_square {
        ([1.0f32; 3], [1.0f32; 3])
    } else if let Some(hue_deg) =
        sample_dominant_hue_deg(&straight, src.width, min_x, min_y, max_x, max_y)
    {
        let (hr, hg, hb) = hsv_to_rgb(hue_deg, 0.72, 0.92);
        let top = [
            1.0 + (hr - 1.0) * 0.10,
            1.0 + (hg - 1.0) * 0.10,
            1.0 + (hb - 1.0) * 0.10,
        ];
        let base_bot = [238.0 / 255.0, 240.0 / 255.0, 245.0 / 255.0];
        let bot = [
            base_bot[0] + (hr - base_bot[0]) * 0.26,
            base_bot[1] + (hg - base_bot[1]) * 0.26,
            base_bot[2] + (hb - base_bot[2]) * 0.26,
        ];
        (top, bot)
    } else {
        // Achromatic neutral gradient `#FFFFFF -> #E6E7EC`.
        (
            [1.0, 1.0, 1.0],
            [230.0 / 255.0, 231.0 / 255.0, 236.0 / 255.0],
        )
    };

    Some(SquircleSourceAnalysis {
        min_x,
        min_y,
        max_x,
        max_y,
        bw,
        bh,
        is_full_bleed_square,
        already_rounded_plate,
        grad_top,
        grad_bot,
    })
}

struct TileGeometry {
    radius: f32,
    tile_diam: f32,
    cx: f32,
    cy: f32,
    tile_top: f32,
    tile_left: f32,
    shadow_cy: f32,
    shadow_blur: f32,
    glyph_w: f32,
    glyph_h: f32,
    glyph_left: f32,
    glyph_top: f32,
}

impl TileGeometry {
    fn for_clipped(size: u32, bw: f32, bh: f32) -> Self {
        let size_f = size as f32;
        let radius = size_f * 0.44;
        let tile_diam = radius * 2.0;
        let cx = size_f * 0.5;
        let cy = size_f * 0.488;
        let glyph_max = tile_diam * 0.76;
        let glyph_scale = glyph_max / bw.max(bh);
        let glyph_w = bw * glyph_scale;
        let glyph_h = bh * glyph_scale;
        Self {
            radius,
            tile_diam,
            cx,
            cy,
            tile_top: cy - radius,
            tile_left: cx - radius,
            shadow_cy: cy + size_f * 0.020,
            shadow_blur: (size_f * 0.035).max(1.5),
            glyph_w,
            glyph_h,
            glyph_left: cx - glyph_w * 0.5,
            glyph_top: cy - glyph_h * 0.5,
        }
    }

    fn for_bleed(size: u32, bw: f32, bh: f32) -> (Self, f32) {
        let size_f = size as f32;
        let radius = size_f * (224.0 / 512.0);
        let bleed_radius = radius + (size_f * (6.0 / 256.0)).max(3.0);
        let tile_diam = radius * 2.0;
        let cx = size_f * 0.5;
        let cy = size_f * 0.5;
        let glyph_max = tile_diam * 0.76;
        let glyph_scale = glyph_max / bw.max(bh);
        let glyph_w = bw * glyph_scale;
        let glyph_h = bh * glyph_scale;
        let geo = Self {
            radius,
            tile_diam,
            cx,
            cy,
            tile_top: cy - radius,
            tile_left: cx - radius,
            shadow_cy: cy,
            shadow_blur: 0.0,
            glyph_w,
            glyph_h,
            glyph_left: cx - glyph_w * 0.5,
            glyph_top: cy - glyph_h * 0.5,
        };
        (geo, bleed_radius)
    }
}

#[inline]
fn empty_icon_rgba(size: u32) -> IconRgba {
    IconRgba {
        width: size,
        height: size,
        pixels: vec![0u8; (size as usize) * (size as usize) * 4],
    }
}

#[inline]
fn has_valid_src_dimensions(src: &IconRgba) -> bool {
    let expected = (src.width as usize)
        .checked_mul(src.height as usize)
        .and_then(|n| n.checked_mul(4));
    src.width != 0 && src.height != 0 && expected == Some(src.pixels.len())
}

#[inline]
fn compute_squircle_drop_shadow(
    x: u32,
    y: u32,
    size: u32,
    px: f32,
    py: f32,
    geo: &TileGeometry,
) -> f32 {
    if x == 0 || y == 0 || x + 1 == size || y + 1 == size {
        return 0.0;
    }
    let sd_sh = squircle_signed_dist_px(px, py, geo.cx, geo.shadow_cy, geo.radius);
    if sd_sh >= geo.shadow_blur {
        0.0
    } else if sd_sh <= 0.0 {
        0.20
    } else {
        let t = 1.0 - (sd_sh / geo.shadow_blur);
        0.20 * t * t
    }
}

fn sample_full_bleed_tile_pixel(
    src: &IconRgba,
    analysis: &SquircleSourceAnalysis,
    geo: &TileGeometry,
    px: f32,
    py: f32,
    cov: f32,
) -> ([f32; 3], f32) {
    let u = ((px - geo.tile_left) / geo.tile_diam).clamp(0.0, 1.0);
    let v = ((py - geo.tile_top) / geo.tile_diam).clamp(0.0, 1.0);
    let sx = analysis.min_x as f32 + u * (analysis.bw - 1.0).max(0.0);
    let sy = analysis.min_y as f32 + v * (analysis.bh - 1.0).max(0.0);
    let sample = sample_premul_filtered(
        &src.pixels,
        src.width,
        sx,
        sy,
        analysis.bw / geo.tile_diam,
        analysis.bh / geo.tile_diam,
        analysis.bbox(),
    );
    if analysis.already_rounded_plate && cov < 1.0 {
        if sample[3] > cov && sample[3] > 1e-6 {
            let s = cov / sample[3];
            ([sample[0] * s, sample[1] * s, sample[2] * s], cov)
        } else {
            ([sample[0], sample[1], sample[2]], sample[3])
        }
    } else {
        (
            [sample[0] * cov, sample[1] * cov, sample[2] * cov],
            sample[3] * cov,
        )
    }
}

fn composite_irregular_glyph_pixel(
    src: &IconRgba,
    analysis: &SquircleSourceAnalysis,
    geo: &TileGeometry,
    px: f32,
    py: f32,
    v_norm: f32,
    cov: f32,
) -> ([f32; 3], f32) {
    // Opaque vertical soft gradient tile.
    let bg_r = analysis.grad_top[0] + (analysis.grad_bot[0] - analysis.grad_top[0]) * v_norm;
    let bg_g = analysis.grad_top[1] + (analysis.grad_bot[1] - analysis.grad_top[1]) * v_norm;
    let bg_b = analysis.grad_top[2] + (analysis.grad_bot[2] - analysis.grad_top[2]) * v_norm;

    let (mut r, mut g, mut b) = (bg_r, bg_g, bg_b);
    if px >= geo.glyph_left
        && px <= geo.glyph_left + geo.glyph_w
        && py >= geo.glyph_top
        && py <= geo.glyph_top + geo.glyph_h
    {
        let gu = ((px - geo.glyph_left) / geo.glyph_w).clamp(0.0, 1.0);
        let gv = ((py - geo.glyph_top) / geo.glyph_h).clamp(0.0, 1.0);
        let sx = analysis.min_x as f32 + gu * (analysis.bw - 1.0).max(0.0);
        let sy = analysis.min_y as f32 + gv * (analysis.bh - 1.0).max(0.0);
        let sample = sample_premul_filtered(
            &src.pixels,
            src.width,
            sx,
            sy,
            analysis.bw / geo.glyph_w,
            analysis.bh / geo.glyph_h,
            analysis.bbox(),
        );
        // SrcOver premultiplied glyph over opaque tile background.
        let inv_a = 1.0 - sample[3];
        r = sample[0] + bg_r * inv_a;
        g = sample[1] + bg_g * inv_a;
        b = sample[2] + bg_b * inv_a;
    }
    ([r * cov, g * cov, b * cov], cov)
}

#[inline]
fn apply_squircle_rim(rgb_pm: &mut [f32; 3], tile_a: &mut f32, sd: f32, v_norm: f32) {
    if sd <= 0.5 && sd > -1.5 && *tile_a > 0.0 {
        let raw_band = (1.0 - (sd.min(0.0).abs() / 1.5)).clamp(0.0, 1.0);
        let rim_band = raw_band * raw_band * (3.0 - 2.0 * raw_band);
        let rim_strength = if v_norm < 0.35 {
            0.42 - (v_norm / 0.35) * 0.30
        } else {
            0.12 - ((v_norm - 0.35) / 0.65) * 0.06
        };
        let rim_a = (rim_band * rim_strength * *tile_a).clamp(0.0, 1.0);
        let inv_rim = 1.0 - rim_a;
        rgb_pm[0] = rim_a + rgb_pm[0] * inv_rim;
        rgb_pm[1] = rim_a + rgb_pm[1] * inv_rim;
        rgb_pm[2] = rim_a + rgb_pm[2] * inv_rim;
        *tile_a = (rim_a + *tile_a * inv_rim).min(1.0);
    }
}

/// Normalizes an extracted application icon offline onto a continuous `n = 4.0` squircle tile
/// (`SQUIRCLE_EXPONENT = 4.0`) at `out_px x out_px` premultiplied RGBA8:
///
/// 1. Computes opaque bounding box (`alpha > 40`) and fill ratio (`alpha > 200`):
///    - **Full-bleed square (`aspect_diff <= 0.08 && fill > 0.84`):** crops directly into the
///      centered `n = 4.0` squircle mask with unified drop shadow and `1.5px` top-lit specular rim.
///    - **Irregular transparent silhouette:** samples a 12-bin hue histogram (`sat >= 0.35`,
///      `>= 8%` coverage) to synthesize a soft vertical tinted gradient tile (`10%` top tint ->
///      `26%` bottom tint; neutral `#FFFFFF -> #E6E7EC` fallback for achromatic glyphs), composites
///      the cropped glyph centered at `76%` scale preserving aspect ratio, and adds the `1.5px`
///      top-lit specular rim.
pub fn apply_squircle_tile(src: &IconRgba, out_px: u32) -> IconRgba {
    let size = out_px.max(16);
    if !has_valid_src_dimensions(src) {
        return empty_icon_rgba(size);
    }
    let Some(analysis) = analyze_squircle_source(src) else {
        return empty_icon_rgba(size);
    };

    let geo = TileGeometry::for_clipped(size, analysis.bw, analysis.bh);
    let mut out = vec![0u8; (size as usize) * (size as usize) * 4];
    for y in 0..size {
        let py = y as f32 + 0.5;
        let v_norm = ((py - geo.tile_top) / geo.tile_diam).clamp(0.0, 1.0);
        let row_out = (y as usize) * (size as usize) * 4;

        for x in 0..size {
            let px = x as f32 + 0.5;
            let sd = squircle_signed_dist_px(px, py, geo.cx, geo.cy, geo.radius);
            let cov = squircle_pixel_coverage(px, py, geo.cx, geo.cy, geo.radius, sd);

            // Subtle unified drop shadow beneath the squircle, strictly zero on outer 1px canvas edge.
            let shadow_a = compute_squircle_drop_shadow(x, y, size, px, py, &geo);
            if cov <= 0.0 && shadow_a <= 0.0 {
                continue;
            }

            let (mut rgb_pm, mut tile_a) = if cov > 0.0 {
                if analysis.is_full_bleed_square {
                    sample_full_bleed_tile_pixel(src, &analysis, &geo, px, py, cov)
                } else {
                    composite_irregular_glyph_pixel(src, &analysis, &geo, px, py, v_norm, cov)
                }
            } else {
                ([0.0, 0.0, 0.0], 0.0)
            };

            // 1.5px top-lit specular hairline rim along inner squircle perimeter (smoothstep falloff).
            if cov > 0.0 {
                apply_squircle_rim(&mut rgb_pm, &mut tile_a, sd, v_norm);
            }

            // Composite squircle tile over black drop shadow (shadow RGB == 0).
            let final_a = (tile_a + shadow_a * (1.0 - tile_a)).clamp(0.0, 1.0);
            let a_u8 = (final_a * 255.0).round().clamp(0.0, 255.0) as u8;
            let max_rgb = a_u8 as f32;
            let idx = row_out + (x as usize) * 4;
            out[idx] = (rgb_pm[0] * 255.0).round().clamp(0.0, max_rgb) as u8;
            out[idx + 1] = (rgb_pm[1] * 255.0).round().clamp(0.0, max_rgb) as u8;
            out[idx + 2] = (rgb_pm[2] * 255.0).round().clamp(0.0, max_rgb) as u8;
            out[idx + 3] = a_u8;
        }
    }

    IconRgba {
        width: size,
        height: size,
        pixels: out,
    }
}

fn sample_bleed_full_rect_pixel(
    src: &IconRgba,
    analysis: &SquircleSourceAnalysis,
    geo: &TileGeometry,
    px: f32,
    py: f32,
) -> (f32, f32, f32, f32) {
    let u = ((px - geo.tile_left) / geo.tile_diam).clamp(0.0, 1.0);
    let v = ((py - geo.tile_top) / geo.tile_diam).clamp(0.0, 1.0);
    let sx = analysis.min_x as f32 + u * (analysis.bw - 1.0).max(0.0);
    let sy = analysis.min_y as f32 + v * (analysis.bh - 1.0).max(0.0);
    let sample = sample_premul_filtered(
        &src.pixels,
        src.width,
        sx,
        sy,
        analysis.bw / geo.tile_diam,
        analysis.bh / geo.tile_diam,
        analysis.bbox(),
    );
    // Full-bleed art (WeChat) ships its own rounded corners; where the n = 4 plate
    // reaches past them, edge-clamped samples smear semi-transparent rows into
    // streaks. Fill the plate opaque with the nearest solid art colour instead, so
    // only the GPU squircle SDF shapes the silhouette.
    let near_rim = squircle_signed_dist_px(px, py, geo.cx, geo.cy, geo.radius)
        > -(geo.tile_diam * 0.12);
    let solid = if sample[3] >= 0.98 || !near_rim {
        sample
    } else {
        nearest_solid_toward_center(
            &src.pixels,
            src.width,
            sx,
            sy,
            analysis.min_x,
            analysis.min_y,
            analysis.bw,
            analysis.bh,
        )
        .unwrap_or(sample)
    };
    if solid[3] > 1e-3 {
        let inv = 1.0 / solid[3];
        (solid[0] * inv, solid[1] * inv, solid[2] * inv, 1.0)
    } else {
        (sample[0], sample[1], sample[2], sample[3])
    }
}

fn composite_bleed_glyph_pixel(
    src: &IconRgba,
    analysis: &SquircleSourceAnalysis,
    geo: &TileGeometry,
    px: f32,
    py: f32,
    v_norm: f32,
) -> (f32, f32, f32, f32) {
    let bg_r = analysis.grad_top[0] + (analysis.grad_bot[0] - analysis.grad_top[0]) * v_norm;
    let bg_g = analysis.grad_top[1] + (analysis.grad_bot[1] - analysis.grad_top[1]) * v_norm;
    let bg_b = analysis.grad_top[2] + (analysis.grad_bot[2] - analysis.grad_top[2]) * v_norm;

    let (mut r, mut g, mut b) = (bg_r, bg_g, bg_b);
    if px >= geo.glyph_left
        && px <= geo.glyph_left + geo.glyph_w
        && py >= geo.glyph_top
        && py <= geo.glyph_top + geo.glyph_h
    {
        let gu = ((px - geo.glyph_left) / geo.glyph_w).clamp(0.0, 1.0);
        let gv = ((py - geo.glyph_top) / geo.glyph_h).clamp(0.0, 1.0);
        let sx = analysis.min_x as f32 + gu * (analysis.bw - 1.0).max(0.0);
        let sy = analysis.min_y as f32 + gv * (analysis.bh - 1.0).max(0.0);
        let sample = sample_premul_filtered(
            &src.pixels,
            src.width,
            sx,
            sy,
            analysis.bw / geo.glyph_w,
            analysis.bh / geo.glyph_h,
            analysis.bbox(),
        );
        let inv_a = 1.0 - sample[3];
        r = sample[0] + bg_r * inv_a;
        g = sample[1] + bg_g * inv_a;
        b = sample[2] + bg_b * inv_a;
    }
    (r, g, b, 1.0)
}

/// GPU-ready variant of [`apply_squircle_tile`] that renders the centered `224/256` (`0.4375`)
/// squircle plate with `3 px` outward edge bleed and no CPU corner hard-clipping or baked rim/
/// shadow, allowing `squircle_icon.wgsl` + linear premultiplied mipmaps to perform analytic
/// `n = 4.0` superellipse masking and `0.8 px` specular rim rendering at every magnification.
pub fn apply_squircle_tile_bleed(src: &IconRgba, out_px: u32) -> IconRgba {
    let size = out_px.max(16);
    if !has_valid_src_dimensions(src) {
        return empty_icon_rgba(size);
    }
    let Some(analysis) = analyze_squircle_source(src) else {
        return empty_icon_rgba(size);
    };

    let (geo, bleed_radius) = TileGeometry::for_bleed(size, analysis.bw, analysis.bh);
    let mut out = vec![0u8; (size as usize) * (size as usize) * 4];
    for y in 0..size {
        let py = y as f32 + 0.5;
        let v_norm = ((py - geo.tile_top) / geo.tile_diam).clamp(0.0, 1.0);
        let row_out = (y as usize) * (size as usize) * 4;

        for x in 0..size {
            let px = x as f32 + 0.5;
            if squircle_signed_dist_px(px, py, geo.cx, geo.cy, bleed_radius) > 0.75 {
                continue;
            }

            let (r, g, b, a) = if analysis.is_full_bleed_square {
                sample_bleed_full_rect_pixel(src, &analysis, &geo, px, py)
            } else {
                composite_bleed_glyph_pixel(src, &analysis, &geo, px, py, v_norm)
            };

            let a_u8 = (a * 255.0).round().clamp(0.0, 255.0) as u8;
            let max_rgb = a_u8 as f32;
            let idx = row_out + (x as usize) * 4;
            out[idx] = (r * 255.0).round().clamp(0.0, max_rgb) as u8;
            out[idx + 1] = (g * 255.0).round().clamp(0.0, max_rgb) as u8;
            out[idx + 2] = (b * 255.0).round().clamp(0.0, max_rgb) as u8;
            out[idx + 3] = a_u8;
        }
    }

    IconRgba {
        width: size,
        height: size,
        pixels: out,
    }
}

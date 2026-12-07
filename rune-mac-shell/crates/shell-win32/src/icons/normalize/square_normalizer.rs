use super::super::tile_and_cache::squircle_signed_dist_px;
use super::lanczos_and_upscale::{
    NORMALIZE_CANVAS_PX, NORMALIZE_OPAQUE_ALPHA_THRESHOLD, NORMALIZE_SMALL_GLYPH_MAX_PX,
    NORMALIZE_SQUIRCLE_BOX_PX, PixelBBox, blur_alpha_box_2pass, collapse_nearest_upscale,
    find_opaque_bbox, resample_bbox_premul_lanczos3,
};
use super::types_and_scaling::{IconRgba, downscale_2x2_box_rgba, pad_rgba_to_square};

/// Branch B: Legacy small icon or `SHIL_JUMBO` `<= 64px` stamp rescue onto a silver-mist
/// `n = 4.0` superellipse plate with soft inner glyph drop shadow.
fn render_small_glyph_plate(
    pixels: &[u8],
    width: u32,
    bbox: PixelBBox,
    bw: u32,
    bh: u32,
) -> IconRgba {
    let out_size = NORMALIZE_CANVAS_PX;
    let out_usize = out_size as usize;
    let cx = out_size as f32 * 0.5;
    let cy = out_size as f32 * 0.5;
    let radius = NORMALIZE_SQUIRCLE_BOX_PX as f32 * 0.5; // 112.0 -> 224x224 centered in 256x256
    let bleed_radius = radius + 6.0; // +6px outward bleed so GPU Mipmap/SDF never samples transparent edge texels
    let tile_diam = radius * 2.0;
    let tile_top = cy - radius;

    let max_glyph = NORMALIZE_SMALL_GLYPH_MAX_PX as f32; // 148.0 (~66.07% of 224px plate)
    let (glyph_w, glyph_h) = if bw >= bh {
        let h = ((bh as f32 * max_glyph) / bw as f32)
            .round()
            .clamp(1.0, max_glyph) as u32;
        (NORMALIZE_SMALL_GLYPH_MAX_PX, h)
    } else {
        let w = ((bw as f32 * max_glyph) / bh as f32)
            .round()
            .clamp(1.0, max_glyph) as u32;
        (w, NORMALIZE_SMALL_GLYPH_MAX_PX)
    };

    let glyph = resample_bbox_premul_lanczos3(pixels, width, bbox, glyph_w, glyph_h);
    let glyph_left = ((out_size - glyph_w) / 2) as usize;
    let glyph_top = ((out_size - glyph_h) / 2) as usize;
    let gw_usize = glyph_w as usize;
    let gh_usize = glyph_h as usize;

    // Soft inner drop shadow of the upscaled glyph cast onto the silver-mist squircle plate.
    let mut shadow_mask = vec![0.0f32; out_usize * out_usize];
    let shadow_dy = 4usize;
    for gy in 0..gh_usize {
        let sy = glyph_top + gy + shadow_dy;
        if sy >= out_usize {
            continue;
        }
        let src_row = gy * gw_usize;
        let dst_row = sy * out_usize + glyph_left;
        for gx in 0..gw_usize {
            shadow_mask[dst_row + gx] = glyph[src_row + gx][3];
        }
    }
    blur_alpha_box_2pass(&mut shadow_mask, out_usize, 5);

    // macOS pale silver-mist vertical gradient (`#F6F7FA -> #E5E8F0`).
    const PLATE_TOP: [f32; 3] = [246.0 / 255.0, 247.0 / 255.0, 250.0 / 255.0];
    const PLATE_BOT: [f32; 3] = [229.0 / 255.0, 232.0 / 255.0, 240.0 / 255.0];
    const SHADOW_RGB: [f32; 3] = [16.0 / 255.0, 24.0 / 255.0, 40.0 / 255.0];

    let mut out = vec![0u8; out_usize * out_usize * 4];
    for y in 0..out_usize {
        let py = y as f32 + 0.5;
        let v_norm = ((py - tile_top) / tile_diam).clamp(0.0, 1.0);
        let bg_r = PLATE_TOP[0] + (PLATE_BOT[0] - PLATE_TOP[0]) * v_norm;
        let bg_g = PLATE_TOP[1] + (PLATE_BOT[1] - PLATE_TOP[1]) * v_norm;
        let bg_b = PLATE_TOP[2] + (PLATE_BOT[2] - PLATE_TOP[2]) * v_norm;
        let row_out = y * out_usize * 4;

        for x in 0..out_usize {
            let px = x as f32 + 0.5;
            // Keep +3px outward plate bleed with NO hard CPU corner clip so the GPU
            // superellipse SDF cuts razor-sharp physical-pixel corners at every magnification.
            let sd_bleed = squircle_signed_dist_px(px, py, cx, cy, bleed_radius);
            if sd_bleed > 0.75 {
                continue;
            }

            // Soft inner glyph drop shadow strictly inside the plate.
            let sh_a = (shadow_mask[y * out_usize + x] * 0.18).clamp(0.0, 0.35);
            let inv_sh = 1.0 - sh_a;
            let mut r = bg_r * inv_sh + SHADOW_RGB[0] * sh_a;
            let mut g = bg_g * inv_sh + SHADOW_RGB[1] * sh_a;
            let mut b = bg_b * inv_sh + SHADOW_RGB[2] * sh_a;

            // SrcOver premultiplied upscaled glyph over plate + shadow.
            if x >= glyph_left
                && x < glyph_left + gw_usize
                && y >= glyph_top
                && y < glyph_top + gh_usize
            {
                let gp = glyph[(y - glyph_top) * gw_usize + (x - glyph_left)];
                let inv_ga = 1.0 - gp[3];
                r = gp[0] + r * inv_ga;
                g = gp[1] + g * inv_ga;
                b = gp[2] + b * inv_ga;
            }

            let idx = row_out + x * 4;
            out[idx] = (r * 255.0).round().clamp(0.0, 255.0) as u8;
            out[idx + 1] = (g * 255.0).round().clamp(0.0, 255.0) as u8;
            out[idx + 2] = (b * 255.0).round().clamp(0.0, 255.0) as u8;
            out[idx + 3] = 255;
        }
    }

    IconRgba {
        width: out_size,
        height: out_size,
        pixels: out,
    }
}

/// Branch A (`content_max >= 96`) and Medium (`65..=95`):
/// Crop oversized empty transparent frames and Lanczos3-scale to fit the centered `224x224`
/// superellipse safe zone inside `256x256`.
fn render_large_squircle_fit(
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    bbox: PixelBBox,
    bw: u32,
    bh: u32,
) -> IconRgba {
    let out_size = NORMALIZE_CANVAS_PX;
    let out_usize = out_size as usize;
    let cx = out_size as f32 * 0.5;
    let cy = out_size as f32 * 0.5;
    let radius = NORMALIZE_SQUIRCLE_BOX_PX as f32 * 0.5;
    let bleed_radius = radius + 6.0;

    let target_box = NORMALIZE_SQUIRCLE_BOX_PX as f32;
    let (dst_w, dst_h) = if bw >= bh {
        let h = ((bh as f32 * target_box) / bw as f32)
            .round()
            .clamp(1.0, target_box) as u32;
        (NORMALIZE_SQUIRCLE_BOX_PX, h)
    } else {
        let w = ((bw as f32 * target_box) / bh as f32)
            .round()
            .clamp(1.0, target_box) as u32;
        (w, NORMALIZE_SQUIRCLE_BOX_PX)
    };

    let src_alpha_at = |x: u32, y: u32| -> u8 {
        pixels[((y as usize) * (width as usize) + (x as usize)) * 4 + 3]
    };
    let corners_already_transparent = src_alpha_at(bbox.min_x, bbox.min_y) <= 16
        && src_alpha_at(bbox.max_x, bbox.min_y) <= 16
        && src_alpha_at(bbox.min_x, bbox.max_y) <= 16
        && src_alpha_at(bbox.max_x, bbox.max_y) <= 16;

    // Pre-halve oversized images (`> 512px`) via exact 2x2 box averaging so Lanczos3 stays fast.
    let resampled = if width > 512 || height > 512 {
        let mut cur = IconRgba {
            width,
            height,
            pixels,
        };
        while cur.width > 512 || cur.height > 512 {
            cur = downscale_2x2_box_rgba(cur.width, cur.height, &cur.pixels);
        }
        let reduced_bbox = find_opaque_bbox(
            cur.width,
            cur.height,
            &cur.pixels,
            NORMALIZE_OPAQUE_ALPHA_THRESHOLD,
        )
        .or_else(|| find_opaque_bbox(cur.width, cur.height, &cur.pixels, 0))
        .unwrap_or(PixelBBox {
            min_x: 0,
            min_y: 0,
            max_x: cur.width - 1,
            max_y: cur.height - 1,
        });
        resample_bbox_premul_lanczos3(&cur.pixels, cur.width, reduced_bbox, dst_w, dst_h)
    } else {
        resample_bbox_premul_lanczos3(&pixels, width, bbox, dst_w, dst_h)
    };

    let dst_left = ((out_size - dst_w) / 2) as usize;
    let dst_top = ((out_size - dst_h) / 2) as usize;
    let dw_usize = dst_w as usize;
    let dh_usize = dst_h as usize;
    let bleed_px = if !corners_already_transparent && dst_w >= 216 && dst_h >= 216 {
        6usize
    } else {
        0usize
    };
    let x_start = dst_left.saturating_sub(bleed_px);
    let x_end = (dst_left + dw_usize + bleed_px).min(out_usize);
    let y_start = dst_top.saturating_sub(bleed_px);
    let y_end = (dst_top + dh_usize + bleed_px).min(out_usize);

    let mut out = vec![0u8; out_usize * out_usize * 4];
    for y in y_start..y_end {
        let dy = y.saturating_sub(dst_top).min(dh_usize - 1);
        let row_out = y * out_usize * 4;
        let src_row = dy * dw_usize;
        for x in x_start..x_end {
            if bleed_px > 0 {
                let px = x as f32 + 0.5;
                let py = y as f32 + 0.5;
                if squircle_signed_dist_px(px, py, cx, cy, bleed_radius) > 0.75 {
                    continue;
                }
            }
            let dx = x.saturating_sub(dst_left).min(dw_usize - 1);
            let sample = resampled[src_row + dx];
            if sample[3] <= 0.0 {
                continue;
            }
            let a_u8 = (sample[3] * 255.0).round().clamp(0.0, 255.0) as u8;
            let max_rgb = a_u8 as f32;
            let idx = row_out + x * 4;
            out[idx] = (sample[0] * 255.0).round().clamp(0.0, max_rgb) as u8;
            out[idx + 1] = (sample[1] * 255.0).round().clamp(0.0, max_rgb) as u8;
            out[idx + 2] = (sample[2] * 255.0).round().clamp(0.0, max_rgb) as u8;
            out[idx + 3] = a_u8;
        }
    }

    IconRgba {
        width: out_size,
        height: out_size,
        pixels: out,
    }
}

/// Normalizes an extracted premultiplied RGBA8 application icon onto a canonical `256x256` square
/// canvas, defeating Windows `SHIL_JUMBO` 32px corner-stamp artifacts while keeping modern
/// high-resolution icons razor-sharp and free of redundant white borders:
///
/// 1. Scans `alpha > 16` to compute the tight non-transparent bounding box `opaque_bbox`.
/// 2. **Branch B (Legacy `<= 64px` / `SHIL_JUMBO` stamp rescue):** Strictly crops to `opaque_bbox`
///    (discarding up to 200px of empty canvas), upscales via 2-pass separable Lanczos3 to `66%`
///    (`148px`, within `64%~68%`) of the `224x224` squircle plate preserving exact aspect ratio,
///    and composites it with a soft inner drop shadow onto a macOS pale silver-mist gradient
///    `n = 4.0` superellipse plate (`#F6F7FA -> #E5E8F0`) centered inside `256x256`.
/// 3. **Branch A (`>= 96px`) & Medium (`65..=95px`):** Crops excessive empty transparent margins,
///    aspect-preservingly scales to fit the centered `224x224` `n = 4.0` superellipse safe zone
///    inside `256x256` (exact 1:1 copy when already `224px` tall/wide, band-limited Lanczos3
///    otherwise), and applies 4x4 supersampled superellipse corner clipping without adding any
///    redundant white border.
pub fn normalize_icon_to_square(width: u32, height: u32, pixels: Vec<u8>) -> IconRgba {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4));
    if width == 0 || height == 0 || expected != Some(pixels.len()) {
        return IconRgba {
            width,
            height,
            pixels,
        };
    }

    // `PrivateExtractIconsW(256)` / `IShellItemImageFactory` blow a PE that only ships 32/48px
    // frames up to 256px with nearest-neighbour blocks; recover the native frame so Branch B
    // Lanczos-upscales it instead of Branch A keeping the mosaic edges.
    let (width, height, pixels) = match collapse_nearest_upscale(width, height, &pixels) {
        Some((native, small)) => (native, native, small),
        None => (width, height, pixels),
    };

    let Some(bbox) = find_opaque_bbox(width, height, &pixels, NORMALIZE_OPAQUE_ALPHA_THRESHOLD)
        .or_else(|| find_opaque_bbox(width, height, &pixels, 0))
    else {
        return pad_rgba_to_square(width, height, pixels);
    };

    let bw = bbox.max_x - bbox.min_x + 1;
    let bh = bbox.max_y - bbox.min_y + 1;
    if bw.max(bh) <= 64 {
        render_small_glyph_plate(&pixels, width, bbox, bw, bh)
    } else {
        render_large_squircle_fit(width, height, pixels, bbox, bw, bh)
    }
}

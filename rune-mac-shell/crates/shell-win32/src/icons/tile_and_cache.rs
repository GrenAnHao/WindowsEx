use std::collections::HashMap;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_PATHMUSTEXIST, FileOpenDialog,
    IFileOpenDialog, SIGDN_FILESYSPATH,
};
use windows::core::w;

use crate::raii::OwnedCoTaskMemPwstr;
use crate::{ComGuard, DockAppEntry, Result, ShellWin32Error};

use super::extract::{decode_largest_ico_or_image_bytes, extract_icon_for_app, extract_icon_from_path};
use super::normalize::{
    DEFAULT_ICON_SIZE, DEFAULT_PLACEHOLDER_ICON_SIZE, IconRgba, PixelBBox, SQUIRCLE_EXPONENT,
    StraightIconRgba, downscale_2x2_box_rgba, downscale_icon_rgba_fast, normalize_icon_to_square,
};

// ---------------------------------------------------------------------------
// Offline Squircle Icon Tiles (`n = 4.0`) & Custom Icon Fitting / File Picker
// ---------------------------------------------------------------------------

/// Input item for [`normalize_icons_batch_parallel`] (pure-CPU RGBA normalization pipeline).
#[derive(Debug, Clone)]
pub struct RawIconBatchItem {
    /// Raw premultiplied RGBA8 icon bitmap.
    pub icon: IconRgba,
    /// Target square side length in physical pixels (e.g. `256` for Dock, `64` for Spotlight).
    pub target_px: u32,
    /// Composite onto a continuous `n = 4.0` macOS squircle tile ([`apply_squircle_tile`]).
    pub apply_squircle: bool,
    /// Build full `2×2` box-filtered premultiplied mipmap chain (`N -> N/2 -> ... -> 1`).
    pub build_mipmaps: bool,
}

/// Output item produced by [`normalize_icons_batch_parallel`] in exact input order.
#[derive(Debug, Clone)]
pub struct NormalizedIconBatchOutput {
    /// Base normalized (and optionally squircle-tiled) premultiplied RGBA8 icon at `target_px`.
    pub icon: IconRgba,
    /// Full `2×2` box-filtered mipmap chain starting with `icon` (`[icon]` when `build_mipmaps` is `false`).
    pub mipmaps: Vec<IconRgba>,
}

/// Pure-CPU helper building the `2×2` box-filtered premultiplied RGBA mipmap chain down to `1×1`.
pub fn build_icon_mipmap_chain(base: IconRgba) -> Vec<IconRgba> {
    let mut chain = Vec::new();
    let mut cur = base;
    loop {
        let w = cur.width;
        let h = cur.height;
        let next = if w > 1 || h > 1 {
            Some(downscale_2x2_box_rgba(w, h, &cur.pixels))
        } else {
            None
        };
        chain.push(cur);
        match next {
            Some(n) => cur = n,
            None => break,
        }
    }
    chain
}

/// Normalizes a batch of decoded RGBA icons in parallel via `windows_threading::for_each`,
/// executing pure-CPU bounding-box crop + [`normalize_icon_to_square`], optional
/// [`apply_squircle_tile`], fast downscaling, and optional `2×2` box mipmap generation while
/// preserving exact input ordering.
///
/// **MTA/STA safety:** Strictly pure CPU pixel math — never touches COM, WinRT, or GDI.
pub fn normalize_icons_batch_parallel(
    items: Vec<RawIconBatchItem>,
) -> Vec<NormalizedIconBatchOutput> {
    if items.is_empty() {
        return Vec::new();
    }
    let mut outputs: Vec<Option<NormalizedIconBatchOutput>> =
        (0..items.len()).map(|_| None).collect();

    windows_threading::for_each(outputs.iter_mut().zip(items), |(slot, item)| {
        let target_px = item.target_px.max(16);
        let squared = normalize_icon_to_square(item.icon.width, item.icon.height, item.icon.pixels);
        let final_icon = if item.apply_squircle {
            apply_squircle_tile(&squared, target_px)
        } else if squared.width != target_px || squared.height != target_px {
            downscale_icon_rgba_fast(squared, target_px)
        } else {
            squared
        };
        let (icon, mipmaps) = if item.build_mipmaps {
            let chain = build_icon_mipmap_chain(final_icon);
            let base = chain[0].clone();
            (base, chain)
        } else {
            let base = final_icon.clone();
            (base, vec![final_icon])
        };
        *slot = Some(NormalizedIconBatchOutput { icon, mipmaps });
    });

    outputs
        .into_iter()
        .map(|slot| slot.expect("every batch slot populated by windows_threading::for_each"))
        .collect()
}

/// Evaluates exact Euclidean pixel signed distance to a centered `n = 4.0` continuous superellipse
/// of half-extent `radius` (`< 0` inside, `0` on boundary, `> 0` outside).
#[inline]
pub(super) fn squircle_signed_dist_px(px: f32, py: f32, cx: f32, cy: f32, radius: f32) -> f32 {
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
pub(super) fn squircle_pixel_coverage(px: f32, py: f32, cx: f32, cy: f32, radius: f32, sd_center: f32) -> f32 {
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
pub(super) fn rgb_to_hsv(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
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
pub(super) fn hsv_to_rgb(h_deg: f32, s: f32, v: f32) -> (f32, f32, f32) {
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
pub(super) fn sample_dominant_hue_deg(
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
#[allow(clippy::too_many_lines)]
pub fn apply_squircle_tile(src: &IconRgba, out_px: u32) -> IconRgba {
    let size = out_px.max(16);
    let expected = (src.width as usize)
        .checked_mul(src.height as usize)
        .and_then(|n| n.checked_mul(4));
    if src.width == 0 || src.height == 0 || expected != Some(src.pixels.len()) {
        return IconRgba {
            width: size,
            height: size,
            pixels: vec![0u8; (size as usize) * (size as usize) * 4],
        };
    }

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
        return IconRgba {
            width: size,
            height: size,
            pixels: vec![0u8; (size as usize) * (size as usize) * 4],
        };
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

    let size_f = size as f32;
    let radius = size_f * 0.44;
    let tile_diam = radius * 2.0;
    let cx = size_f * 0.5;
    let cy = size_f * 0.488;
    let shadow_cy = cy + size_f * 0.020;
    let shadow_blur = (size_f * 0.035).max(1.5);
    let tile_top = cy - radius;

    // Glyph placement rectangle (for irregular icons: centered inside tile at 76% scale).
    let glyph_max = tile_diam * 0.76;
    let glyph_scale = glyph_max / bw.max(bh);
    let glyph_w = bw * glyph_scale;
    let glyph_h = bh * glyph_scale;
    let glyph_left = cx - glyph_w * 0.5;
    let glyph_top = cy - glyph_h * 0.5;

    let mut out = vec![0u8; (size as usize) * (size as usize) * 4];
    for y in 0..size {
        let py = y as f32 + 0.5;
        let v_norm = ((py - tile_top) / tile_diam).clamp(0.0, 1.0);
        let row_out = (y as usize) * (size as usize) * 4;

        for x in 0..size {
            let px = x as f32 + 0.5;
            let sd = squircle_signed_dist_px(px, py, cx, cy, radius);
            let cov = squircle_pixel_coverage(px, py, cx, cy, radius, sd);

            // Subtle unified drop shadow beneath the squircle, strictly zero on outer 1px canvas edge.
            let shadow_a = if x == 0 || y == 0 || x + 1 == size || y + 1 == size {
                0.0
            } else {
                let sd_sh = squircle_signed_dist_px(px, py, cx, shadow_cy, radius);
                if sd_sh >= shadow_blur {
                    0.0
                } else if sd_sh <= 0.0 {
                    0.20
                } else {
                    let t = 1.0 - (sd_sh / shadow_blur);
                    0.20 * t * t
                }
            };

            if cov <= 0.0 && shadow_a <= 0.0 {
                continue;
            }

            let (mut rgb_pm, mut tile_a) = if cov > 0.0 {
                if is_full_bleed_square {
                    let u = ((px - (cx - radius)) / tile_diam).clamp(0.0, 1.0);
                    let v = ((py - tile_top) / tile_diam).clamp(0.0, 1.0);
                    let sx = min_x as f32 + u * (bw - 1.0).max(0.0);
                    let sy = min_y as f32 + v * (bh - 1.0).max(0.0);
                    let sample = sample_premul_filtered(
                        &src.pixels,
                        src.width,
                        sx,
                        sy,
                        bw / tile_diam,
                        bh / tile_diam,
                        PixelBBox {
                            min_x,
                            min_y,
                            max_x,
                            max_y,
                        },
                    );
                    if already_rounded_plate && cov < 1.0 {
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
                } else {
                    // Opaque vertical soft gradient tile.
                    let bg_r = grad_top[0] + (grad_bot[0] - grad_top[0]) * v_norm;
                    let bg_g = grad_top[1] + (grad_bot[1] - grad_top[1]) * v_norm;
                    let bg_b = grad_top[2] + (grad_bot[2] - grad_top[2]) * v_norm;

                    let (mut r, mut g, mut b) = (bg_r, bg_g, bg_b);
                    if px >= glyph_left
                        && px <= glyph_left + glyph_w
                        && py >= glyph_top
                        && py <= glyph_top + glyph_h
                    {
                        let gu = ((px - glyph_left) / glyph_w).clamp(0.0, 1.0);
                        let gv = ((py - glyph_top) / glyph_h).clamp(0.0, 1.0);
                        let sx = min_x as f32 + gu * (bw - 1.0).max(0.0);
                        let sy = min_y as f32 + gv * (bh - 1.0).max(0.0);
                        let sample = sample_premul_filtered(
                            &src.pixels,
                            src.width,
                            sx,
                            sy,
                            bw / glyph_w,
                            bh / glyph_h,
                            PixelBBox {
                                min_x,
                                min_y,
                                max_x,
                                max_y,
                            },
                        );
                        // SrcOver premultiplied glyph over opaque tile background.
                        let inv_a = 1.0 - sample[3];
                        r = sample[0] + bg_r * inv_a;
                        g = sample[1] + bg_g * inv_a;
                        b = sample[2] + bg_b * inv_a;
                    }
                    ([r * cov, g * cov, b * cov], cov)
                }
            } else {
                ([0.0, 0.0, 0.0], 0.0)
            };

            // 1.5px top-lit specular hairline rim along inner squircle perimeter (smoothstep falloff).
            if cov > 0.0 && sd <= 0.5 && sd > -1.5 && tile_a > 0.0 {
                let raw_band = (1.0 - (sd.min(0.0).abs() / 1.5)).clamp(0.0, 1.0);
                let rim_band = raw_band * raw_band * (3.0 - 2.0 * raw_band);
                let rim_strength = if v_norm < 0.35 {
                    0.42 - (v_norm / 0.35) * 0.30
                } else {
                    0.12 - ((v_norm - 0.35) / 0.65) * 0.06
                };
                let rim_a = (rim_band * rim_strength * tile_a).clamp(0.0, 1.0);
                let inv_rim = 1.0 - rim_a;
                rgb_pm[0] = rim_a + rgb_pm[0] * inv_rim;
                rgb_pm[1] = rim_a + rgb_pm[1] * inv_rim;
                rgb_pm[2] = rim_a + rgb_pm[2] * inv_rim;
                tile_a = (rim_a + tile_a * inv_rim).min(1.0);
            }

            // Composite squircle tile over black drop shadow (shadow RGB == 0).
            let final_a = (tile_a + shadow_a * (1.0 - tile_a)).clamp(0.0, 1.0);
            let a_u8 = (final_a * 255.0).round().clamp(0.0, 255.0) as u8;
            let max_rgb = a_u8 as f32;
            let r_u8 = (rgb_pm[0] * 255.0).round().clamp(0.0, max_rgb) as u8;
            let g_u8 = (rgb_pm[1] * 255.0).round().clamp(0.0, max_rgb) as u8;
            let b_u8 = (rgb_pm[2] * 255.0).round().clamp(0.0, max_rgb) as u8;

            let idx = row_out + (x as usize) * 4;
            out[idx] = r_u8;
            out[idx + 1] = g_u8;
            out[idx + 2] = b_u8;
            out[idx + 3] = a_u8;
        }
    }

    IconRgba {
        width: size,
        height: size,
        pixels: out,
    }
}

/// GPU-ready variant of [`apply_squircle_tile`] that renders the centered `224/256` (`0.4375`)
/// squircle plate with `3 px` outward edge bleed and no CPU corner hard-clipping or baked rim/
/// shadow, allowing `squircle_icon.wgsl` + linear premultiplied mipmaps to perform analytic
/// `n = 4.0` superellipse masking and `0.8 px` specular rim rendering at every magnification.
#[allow(clippy::too_many_lines)]
pub fn apply_squircle_tile_bleed(src: &IconRgba, out_px: u32) -> IconRgba {
    let size = out_px.max(16);
    let expected = (src.width as usize)
        .checked_mul(src.height as usize)
        .and_then(|n| n.checked_mul(4));
    if src.width == 0 || src.height == 0 || expected != Some(src.pixels.len()) {
        return IconRgba {
            width: size,
            height: size,
            pixels: vec![0u8; (size as usize) * (size as usize) * 4],
        };
    }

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
        return IconRgba {
            width: size,
            height: size,
            pixels: vec![0u8; (size as usize) * (size as usize) * 4],
        };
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
        (
            [1.0, 1.0, 1.0],
            [230.0 / 255.0, 231.0 / 255.0, 236.0 / 255.0],
        )
    };

    let size_f = size as f32;
    let radius = size_f * (224.0 / 512.0);
    let bleed_radius = radius + (size_f * (6.0 / 256.0)).max(3.0);
    let tile_diam = radius * 2.0;
    let cx = size_f * 0.5;
    let cy = size_f * 0.5;
    let tile_top = cy - radius;
    let tile_left = cx - radius;

    let glyph_max = tile_diam * 0.76;
    let glyph_scale = glyph_max / bw.max(bh);
    let glyph_w = bw * glyph_scale;
    let glyph_h = bh * glyph_scale;
    let glyph_left = cx - glyph_w * 0.5;
    let glyph_top = cy - glyph_h * 0.5;

    let mut out = vec![0u8; (size as usize) * (size as usize) * 4];
    for y in 0..size {
        let py = y as f32 + 0.5;
        let v_norm = ((py - tile_top) / tile_diam).clamp(0.0, 1.0);
        let row_out = (y as usize) * (size as usize) * 4;

        for x in 0..size {
            let px = x as f32 + 0.5;
            if squircle_signed_dist_px(px, py, cx, cy, bleed_radius) > 0.75 {
                continue;
            }

            let (r, g, b, a) = if is_full_bleed_square {
                let u = ((px - tile_left) / tile_diam).clamp(0.0, 1.0);
                let v = ((py - tile_top) / tile_diam).clamp(0.0, 1.0);
                let sx = min_x as f32 + u * (bw - 1.0).max(0.0);
                let sy = min_y as f32 + v * (bh - 1.0).max(0.0);
                let sample = sample_premul_filtered(
                    &src.pixels,
                    src.width,
                    sx,
                    sy,
                    bw / tile_diam,
                    bh / tile_diam,
                    PixelBBox {
                        min_x,
                        min_y,
                        max_x,
                        max_y,
                    },
                );
                // Full-bleed art (WeChat) ships its own rounded corners; where the n = 4 plate
                // reaches past them, edge-clamped samples smear semi-transparent rows into
                // streaks. Fill the plate opaque with the nearest solid art colour instead, so
                // only the GPU squircle SDF shapes the silhouette.
                let near_rim =
                    squircle_signed_dist_px(px, py, cx, cy, radius) > -(tile_diam * 0.12);
                let solid = if sample[3] >= 0.98 || !near_rim {
                    sample
                } else {
                    nearest_solid_toward_center(&src.pixels, src.width, sx, sy, min_x, min_y, bw, bh)
                        .unwrap_or(sample)
                };
                if solid[3] > 1e-3 {
                    let inv = 1.0 / solid[3];
                    (solid[0] * inv, solid[1] * inv, solid[2] * inv, 1.0)
                } else {
                    (sample[0], sample[1], sample[2], sample[3])
                }
            } else {
                let bg_r = grad_top[0] + (grad_bot[0] - grad_top[0]) * v_norm;
                let bg_g = grad_top[1] + (grad_bot[1] - grad_top[1]) * v_norm;
                let bg_b = grad_top[2] + (grad_bot[2] - grad_top[2]) * v_norm;

                let (mut r, mut g, mut b) = (bg_r, bg_g, bg_b);
                if px >= glyph_left
                    && px <= glyph_left + glyph_w
                    && py >= glyph_top
                    && py <= glyph_top + glyph_h
                {
                    let gu = ((px - glyph_left) / glyph_w).clamp(0.0, 1.0);
                    let gv = ((py - glyph_top) / glyph_h).clamp(0.0, 1.0);
                    let sx = min_x as f32 + gu * (bw - 1.0).max(0.0);
                    let sy = min_y as f32 + gv * (bh - 1.0).max(0.0);
                    let sample = sample_premul_filtered(
                        &src.pixels,
                        src.width,
                        sx,
                        sy,
                        bw / glyph_w,
                        bh / glyph_h,
                        PixelBBox {
                            min_x,
                            min_y,
                            max_x,
                            max_y,
                        },
                    );
                    let inv_a = 1.0 - sample[3];
                    r = sample[0] + bg_r * inv_a;
                    g = sample[1] + bg_g * inv_a;
                    b = sample[2] + bg_b * inv_a;
                }
                (r, g, b, 1.0)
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

/// Walks from source point `(sx, sy)` toward the art bbox centre in 1px steps and returns the
/// first premultiplied texel with `alpha >= 0.98` (normalised to `[0, 1]`).
#[allow(clippy::too_many_arguments)]
fn nearest_solid_toward_center(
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

/// Trims transparent outer margins (`alpha > 8`) from a user-supplied custom icon and scales it
/// centered into an `out_px x out_px` premultiplied RGBA8 canvas preserving exact original aspect
/// ratio — WITHOUT adding any synthetic squircle tile background or mask.
pub fn fit_custom_icon(src: &IconRgba, out_px: u32) -> IconRgba {
    let size = out_px.max(16);
    let expected = (src.width as usize)
        .checked_mul(src.height as usize)
        .and_then(|n| n.checked_mul(4));
    if src.width == 0 || src.height == 0 || expected != Some(src.pixels.len()) {
        return IconRgba {
            width: size,
            height: size,
            pixels: vec![0u8; (size as usize) * (size as usize) * 4],
        };
    }

    let mut min_x = src.width;
    let mut min_y = src.height;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut found = false;

    let sw = src.width as usize;
    for y in 0..src.height {
        let row_base = (y as usize) * sw * 4;
        for x in 0..src.width {
            if src.pixels[row_base + (x as usize) * 4 + 3] > 8 {
                found = true;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }

    if !found {
        return IconRgba {
            width: size,
            height: size,
            pixels: vec![0u8; (size as usize) * (size as usize) * 4],
        };
    }

    let bw = (max_x - min_x + 1) as f32;
    let bh = (max_y - min_y + 1) as f32;
    let size_f = size as f32;
    let scale = size_f / bw.max(bh);
    let dst_w = bw * scale;
    let dst_h = bh * scale;
    let dst_left = (size_f - dst_w) * 0.5;
    let dst_top = (size_f - dst_h) * 0.5;

    let step_x = bw / dst_w.max(1.0);
    let step_y = bh / dst_h.max(1.0);
    let mut out = vec![0u8; (size as usize) * (size as usize) * 4];

    for y in 0..size {
        let py = y as f32 + 0.5;
        if py < dst_top || py > dst_top + dst_h {
            continue;
        }
        let v = ((py - dst_top) / dst_h).clamp(0.0, 1.0);
        let sy = min_y as f32 + v * (bh - 1.0).max(0.0);
        let row_out = (y as usize) * (size as usize) * 4;

        for x in 0..size {
            let px = x as f32 + 0.5;
            if px < dst_left || px > dst_left + dst_w {
                continue;
            }
            let u = ((px - dst_left) / dst_w).clamp(0.0, 1.0);
            let sx = min_x as f32 + u * (bw - 1.0).max(0.0);
            let sample = sample_premul_filtered(
                &src.pixels,
                src.width,
                sx,
                sy,
                step_x,
                step_y,
                PixelBBox {
                    min_x,
                    min_y,
                    max_x,
                    max_y,
                },
            );
            let a_u8 = (sample[3] * 255.0).round().clamp(0.0, 255.0) as u8;
            let max_rgb = a_u8 as f32;
            let idx = row_out + (x as usize) * 4;
            out[idx] = (sample[0] * 255.0).round().clamp(0.0, max_rgb) as u8;
            out[idx + 1] = (sample[1] * 255.0).round().clamp(0.0, max_rgb) as u8;
            out[idx + 2] = (sample[2] * 255.0).round().clamp(0.0, max_rgb) as u8;
            out[idx + 3] = a_u8;
        }
    }

    IconRgba {
        width: size,
        height: size,
        pixels: out,
    }
}

/// Loads a user-selected custom icon override at `path`:
/// - Image files (`.png`, `.ico`, `.jpg`, `.jpeg`, `.bmp`) decode via WIC and run
///   [`fit_custom_icon`] (transparent-margin trim + centered aspect-preserving fit, no tile background).
/// - Executable / shortcut / DLL files (`.exe`, `.dll`, `.lnk`, or fallback) run [`extract_icon_from_path`].
pub fn load_custom_icon_from_path(path: &Path, out_px: u32) -> Result<IconRgba> {
    let target_px = out_px.max(16);
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    if matches!(ext.as_str(), "png" | "ico" | "jpg" | "jpeg" | "bmp") {
        if let Ok(bytes) = std::fs::read(path)
            && let Ok(decoded) = decode_largest_ico_or_image_bytes(&bytes)
        {
            return Ok(fit_custom_icon(&decoded, target_px));
        }
        if ext == "ico" {
            return extract_icon_from_path(path, target_px);
        }
        return Err(ShellWin32Error::InvalidState(format!(
            "failed to decode custom image icon {}",
            path.display()
        )));
    }

    extract_icon_from_path(path, target_px)
}

/// Opens the native Win32 COM `IFileOpenDialog` modal picker filtered to icon & image formats
/// (`*.png;*.ico;*.jpg;*.jpeg;*.bmp;*.exe;*.dll;*.lnk`).
///
/// Always call from a dedicated background STA worker thread so the shell UI loop never blocks
/// while the modal picker is open. Uses `FOS_NOCHANGEDIR` to preserve the process working directory.
pub fn pick_icon_file(owner_hwnd: isize) -> Option<PathBuf> {
    let _com = ComGuard::init_sta();
    let dialog: IFileOpenDialog =
        unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER) }.ok()?;

    let existing_opts = unsafe { dialog.GetOptions() }.ok()?;
    let opts = existing_opts
        | FOS_FORCEFILESYSTEM
        | FOS_FILEMUSTEXIST
        | FOS_PATHMUSTEXIST
        | FOS_NOCHANGEDIR;
    unsafe { dialog.SetOptions(opts) }.ok()?;

    let filters = [
        COMDLG_FILTERSPEC {
            pszName: w!("Icon & Image Files"),
            pszSpec: w!("*.png;*.ico;*.jpg;*.jpeg;*.bmp;*.exe;*.dll;*.lnk"),
        },
        COMDLG_FILTERSPEC {
            pszName: w!("Image Files (*.png;*.ico;*.jpg;*.bmp)"),
            pszSpec: w!("*.png;*.ico;*.jpg;*.jpeg;*.bmp"),
        },
        COMDLG_FILTERSPEC {
            pszName: w!("Executables & Shortcuts (*.exe;*.dll;*.lnk)"),
            pszSpec: w!("*.exe;*.dll;*.lnk"),
        },
    ];
    let _ = unsafe { dialog.SetFileTypes(&filters) };
    let _ = unsafe { dialog.SetFileTypeIndex(1) };

    let _ = unsafe { dialog.SetTitle(w!("Select Custom Icon")) };

    let owner = if owner_hwnd != 0 {
        Some(HWND(owner_hwnd as *mut c_void))
    } else {
        None
    };
    unsafe { dialog.Show(owner) }.ok()?;

    let item = unsafe { dialog.GetResult() }.ok()?;
    let pwstr = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }.ok()?;
    let pwstr_guard = OwnedCoTaskMemPwstr::from_raw(pwstr)?;
    let path_str = pwstr_guard.to_string_lossy();
    let trimmed = path_str.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(PathBuf::from(trimmed))
    }
}

/// Offline procedural generator for the Dock Apps Launcher (`rune:apps`) icon at `size_px x size_px`
/// premultiplied RGBA8: renders an `n = 4.0` continuous squircle dark liquid-glass tile with subtle
/// drop shadow (`Alpha == 0` along the outer 1px perimeter), `1.5px` top-lit specular rim, and a
/// centered 3×3 grid of vibrant macOS-palette rounded-square tiles.
pub fn build_apps_launcher_icon(size_px: u32) -> IconRgba {
    let size = size_px.max(16);
    let size_f = size as f32;
    let radius = size_f * 0.44;
    let tile_diam = radius * 2.0;
    let cx = size_f * 0.5;
    let cy = size_f * 0.488;
    let shadow_cy = cy + size_f * 0.020;
    let shadow_blur = (size_f * 0.035).max(1.5);
    let tile_top = cy - radius;

    // 3x3 colorful macOS palette (`row * 3 + col`), linear-like sRGB floats in `0.0..=1.0`.
    const GRID_COLORS: [[f32; 3]; 9] = [
        [1.0, 69.0 / 255.0, 58.0 / 255.0],             // (0,0) Coral Red
        [1.0, 159.0 / 255.0, 10.0 / 255.0],            // (0,1) Vibrant Orange
        [1.0, 214.0 / 255.0, 10.0 / 255.0],            // (0,2) Warm Yellow
        [48.0 / 255.0, 209.0 / 255.0, 88.0 / 255.0],   // (1,0) Fresh Green
        [64.0 / 255.0, 200.0 / 255.0, 224.0 / 255.0],  // (1,1) Mint Teal
        [10.0 / 255.0, 132.0 / 255.0, 1.0],            // (1,2) Vivid Blue
        [94.0 / 255.0, 92.0 / 255.0, 230.0 / 255.0],   // (2,0) Indigo
        [191.0 / 255.0, 90.0 / 255.0, 242.0 / 255.0],  // (2,1) Purple
        [1.0, 55.0 / 255.0, 95.0 / 255.0],             // (2,2) Pink
    ];

    let cell_size = tile_diam * 0.195;
    let cell_half = cell_size * 0.5;
    let cell_step = tile_diam * 0.262;
    let bg_top = [52.0 / 255.0, 57.0 / 255.0, 70.0 / 255.0];
    let bg_bot = [28.0 / 255.0, 31.0 / 255.0, 40.0 / 255.0];

    let mut out = vec![0u8; (size as usize) * (size as usize) * 4];
    for y in 0..size {
        let py = y as f32 + 0.5;
        let v_norm = ((py - tile_top) / tile_diam).clamp(0.0, 1.0);
        let row_out = (y as usize) * (size as usize) * 4;

        for x in 0..size {
            let px = x as f32 + 0.5;
            let sd = squircle_signed_dist_px(px, py, cx, cy, radius);
            let cov = squircle_pixel_coverage(px, py, cx, cy, radius, sd);

            let shadow_a = if x == 0 || y == 0 || x + 1 == size || y + 1 == size {
                0.0
            } else {
                let sd_sh = squircle_signed_dist_px(px, py, cx, shadow_cy, radius);
                if sd_sh >= shadow_blur {
                    0.0
                } else if sd_sh <= 0.0 {
                    0.22
                } else {
                    let t = 1.0 - (sd_sh / shadow_blur);
                    0.22 * t * t
                }
            };

            if cov <= 0.0 && shadow_a <= 0.0 {
                continue;
            }

            let mut rgb_pm = [0.0f32; 3];
            let mut tile_a = 0.0f32;
            if cov > 0.0 {
                let mut r = bg_top[0] + (bg_bot[0] - bg_top[0]) * v_norm;
                let mut g = bg_top[1] + (bg_bot[1] - bg_top[1]) * v_norm;
                let mut b = bg_top[2] + (bg_bot[2] - bg_top[2]) * v_norm;

                // Evaluate centered 3x3 rounded-square grid cells.
                for gy in 0..3i32 {
                    let cell_cy = cy + (gy - 1) as f32 * cell_step;
                    if (py - cell_cy).abs() > cell_half + 1.5 {
                        continue;
                    }
                    for gx in 0..3i32 {
                        let cell_cx = cx + (gx - 1) as f32 * cell_step;
                        if (px - cell_cx).abs() > cell_half + 1.5 {
                            continue;
                        }
                        let cell_sd = squircle_signed_dist_px(px, py, cell_cx, cell_cy, cell_half);
                        let cell_cov = squircle_pixel_coverage(px, py, cell_cx, cell_cy, cell_half, cell_sd);
                        if cell_cov > 0.0 {
                            let base = GRID_COLORS[(gy * 3 + gx) as usize];
                            // Subtle top-lit sheen across each small tile.
                            let cell_v = ((py - (cell_cy - cell_half)) / cell_size).clamp(0.0, 1.0);
                            let sheen = (1.0 - cell_v) * 0.16;
                            let cr = (base[0] + (1.0 - base[0]) * sheen).clamp(0.0, 1.0);
                            let cg = (base[1] + (1.0 - base[1]) * sheen).clamp(0.0, 1.0);
                            let cb = (base[2] + (1.0 - base[2]) * sheen).clamp(0.0, 1.0);
                            let inv = 1.0 - cell_cov;
                            r = cr * cell_cov + r * inv;
                            g = cg * cell_cov + g * inv;
                            b = cb * cell_cov + b * inv;
                        }
                    }
                }

                rgb_pm = [r * cov, g * cov, b * cov];
                tile_a = cov;

                // 1.5px top-lit specular hairline rim matching squircle Dock icon tiles.
                if sd <= 0.5 && sd > -1.5 {
                    let rim_band = (1.0 - (sd.min(0.0).abs() / 1.5)).clamp(0.0, 1.0);
                    let rim_strength = if v_norm < 0.35 {
                        0.40 - (v_norm / 0.35) * 0.28
                    } else {
                        0.12 - ((v_norm - 0.35) / 0.65) * 0.06
                    };
                    let rim_a = (rim_band * rim_strength * tile_a).clamp(0.0, 1.0);
                    let inv_rim = 1.0 - rim_a;
                    rgb_pm[0] = rim_a + rgb_pm[0] * inv_rim;
                    rgb_pm[1] = rim_a + rgb_pm[1] * inv_rim;
                    rgb_pm[2] = rim_a + rgb_pm[2] * inv_rim;
                    tile_a = (rim_a + tile_a * inv_rim).min(1.0);
                }
            }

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

/// GPU-ready unclipped variant of [`build_apps_launcher_icon`] with centered `(0.5, 0.5)` plate
/// (`r = 0.4375`) + `3 px` outward bleed and crisp inner `3x3` colored grid tiles.
pub fn build_apps_launcher_icon_bleed(size_px: u32) -> IconRgba {
    let size = size_px.max(16);
    let size_f = size as f32;
    let radius = size_f * (224.0 / 512.0);
    let bleed_radius = radius + (size_f * (6.0 / 256.0)).max(3.0);
    let tile_diam = radius * 2.0;
    let cx = size_f * 0.5;
    let cy = size_f * 0.5;
    let tile_top = cy - radius;

    const GRID_COLORS: [[f32; 3]; 9] = [
        [1.0, 69.0 / 255.0, 58.0 / 255.0],
        [1.0, 159.0 / 255.0, 10.0 / 255.0],
        [1.0, 214.0 / 255.0, 10.0 / 255.0],
        [48.0 / 255.0, 209.0 / 255.0, 88.0 / 255.0],
        [64.0 / 255.0, 200.0 / 255.0, 224.0 / 255.0],
        [10.0 / 255.0, 132.0 / 255.0, 1.0],
        [94.0 / 255.0, 92.0 / 255.0, 230.0 / 255.0],
        [191.0 / 255.0, 90.0 / 255.0, 242.0 / 255.0],
        [1.0, 55.0 / 255.0, 95.0 / 255.0],
    ];

    let cell_size = tile_diam * 0.195;
    let cell_half = cell_size * 0.5;
    let cell_step = tile_diam * 0.262;
    let bg_top = [52.0 / 255.0, 57.0 / 255.0, 70.0 / 255.0];
    let bg_bot = [28.0 / 255.0, 31.0 / 255.0, 40.0 / 255.0];

    let mut out = vec![0u8; (size as usize) * (size as usize) * 4];
    for y in 0..size {
        let py = y as f32 + 0.5;
        let v_norm = ((py - tile_top) / tile_diam).clamp(0.0, 1.0);
        let row_out = (y as usize) * (size as usize) * 4;

        for x in 0..size {
            let px = x as f32 + 0.5;
            if squircle_signed_dist_px(px, py, cx, cy, bleed_radius) > 0.75 {
                continue;
            }
            let mut r = bg_top[0] + (bg_bot[0] - bg_top[0]) * v_norm;
            let mut g = bg_top[1] + (bg_bot[1] - bg_top[1]) * v_norm;
            let mut b = bg_top[2] + (bg_bot[2] - bg_top[2]) * v_norm;

            for gy in 0..3i32 {
                let cell_cy = cy + (gy - 1) as f32 * cell_step;
                if (py - cell_cy).abs() > cell_half + 1.5 {
                    continue;
                }
                for gx in 0..3i32 {
                    let cell_cx = cx + (gx - 1) as f32 * cell_step;
                    if (px - cell_cx).abs() > cell_half + 1.5 {
                        continue;
                    }
                    let cell_sd = squircle_signed_dist_px(px, py, cell_cx, cell_cy, cell_half);
                    let cell_cov =
                        squircle_pixel_coverage(px, py, cell_cx, cell_cy, cell_half, cell_sd);
                    if cell_cov > 0.0 {
                        let base = GRID_COLORS[(gy * 3 + gx) as usize];
                        let cell_v = ((py - (cell_cy - cell_half)) / cell_size).clamp(0.0, 1.0);
                        let sheen = (1.0 - cell_v) * 0.16;
                        let cr = (base[0] + (1.0 - base[0]) * sheen).clamp(0.0, 1.0);
                        let cg = (base[1] + (1.0 - base[1]) * sheen).clamp(0.0, 1.0);
                        let cb = (base[2] + (1.0 - base[2]) * sheen).clamp(0.0, 1.0);
                        let inv = 1.0 - cell_cov;
                        r = cr * cell_cov + r * inv;
                        g = cg * cell_cov + g * inv;
                        b = cb * cell_cov + b * inv;
                    }
                }
            }

            let idx = row_out + (x as usize) * 4;
            out[idx] = (r * 255.0).round().clamp(0.0, 255.0) as u8;
            out[idx + 1] = (g * 255.0).round().clamp(0.0, 255.0) as u8;
            out[idx + 2] = (b * 255.0).round().clamp(0.0, 255.0) as u8;
            out[idx + 3] = 255;
        }
    }

    IconRgba {
        width: size,
        height: size,
        pixels: out,
    }
}

/// Offline procedural generator for the built-in macOS-style generic app placeholder icon
/// (`n = 4.0` continuous squircle frosted slate tile with centered soft app glyph, subtle drop
/// shadow with `Alpha == 0` along the outer 1px edge, and `1.5px` top-lit specular rim).
///
/// Used on Dock Frame 0 when an application icon misses the binary disk cache so Frame 0 renders
/// instantaneously (`< 0.1 ms` via [`default_placeholder_app_icon_straight`]) with zero COM/GDI.
pub fn build_default_placeholder_icon(size_px: u32) -> IconRgba {
    let size = size_px.max(16);
    let size_f = size as f32;
    let radius = size_f * 0.44;
    let tile_diam = radius * 2.0;
    let cx = size_f * 0.5;
    let cy = size_f * 0.488;
    let shadow_cy = cy + size_f * 0.020;
    let shadow_blur = (size_f * 0.035).max(1.5);
    let tile_top = cy - radius;

    // Neutral macOS frosted glass-slate gradient (`#5B6478` -> `#363D4D`).
    let bg_top = [91.0 / 255.0, 100.0 / 255.0, 120.0 / 255.0];
    let bg_bot = [54.0 / 255.0, 61.0 / 255.0, 77.0 / 255.0];

    // Centered subtle rounded-window emblem inside the tile.
    let emblem_r = tile_diam * 0.23;
    let emblem_bar_y = cy - emblem_r * 0.42;

    let mut out = vec![0u8; (size as usize) * (size as usize) * 4];
    for y in 0..size {
        let py = y as f32 + 0.5;
        let v_norm = ((py - tile_top) / tile_diam).clamp(0.0, 1.0);
        let row_out = (y as usize) * (size as usize) * 4;

        for x in 0..size {
            let px = x as f32 + 0.5;
            let sd = squircle_signed_dist_px(px, py, cx, cy, radius);
            let cov = squircle_pixel_coverage(px, py, cx, cy, radius, sd);

            let shadow_a = if x == 0 || y == 0 || x + 1 == size || y + 1 == size {
                0.0
            } else {
                let sd_sh = squircle_signed_dist_px(px, py, cx, shadow_cy, radius);
                if sd_sh >= shadow_blur {
                    0.0
                } else if sd_sh <= 0.0 {
                    0.20
                } else {
                    let t = 1.0 - (sd_sh / shadow_blur);
                    0.20 * t * t
                }
            };

            if cov <= 0.0 && shadow_a <= 0.0 {
                continue;
            }

            let mut rgb_pm = [0.0f32; 3];
            let mut tile_a = 0.0f32;
            if cov > 0.0 {
                let mut r = bg_top[0] + (bg_bot[0] - bg_top[0]) * v_norm;
                let mut g = bg_top[1] + (bg_bot[1] - bg_top[1]) * v_norm;
                let mut b = bg_top[2] + (bg_bot[2] - bg_top[2]) * v_norm;

                // Subtle centered frosted squircle window emblem.
                let em_sd = squircle_signed_dist_px(px, py, cx, cy, emblem_r);
                let em_cov = squircle_pixel_coverage(px, py, cx, cy, emblem_r, em_sd);
                if em_cov > 0.0 {
                    let is_header = py < emblem_bar_y;
                    let fg_a = if is_header { 0.34 } else { 0.22 } * em_cov;
                    let inv = 1.0 - fg_a;
                    r = 0.94 * fg_a + r * inv;
                    g = 0.96 * fg_a + g * inv;
                    b = 1.00 * fg_a + b * inv;
                }

                rgb_pm = [r * cov, g * cov, b * cov];
                tile_a = cov;

                // 1.5px top-lit specular hairline rim matching macOS Dock icon tiles.
                if sd <= 0.5 && sd > -1.5 {
                    let raw_band = (1.0 - (sd.min(0.0).abs() / 1.5)).clamp(0.0, 1.0);
                    let rim_band = raw_band * raw_band * (3.0 - 2.0 * raw_band);
                    let rim_strength = if v_norm < 0.35 {
                        0.40 - (v_norm / 0.35) * 0.28
                    } else {
                        0.12 - ((v_norm - 0.35) / 0.65) * 0.06
                    };
                    let rim_a = (rim_band * rim_strength * tile_a).clamp(0.0, 1.0);
                    let inv_rim = 1.0 - rim_a;
                    rgb_pm[0] = rim_a + rgb_pm[0] * inv_rim;
                    rgb_pm[1] = rim_a + rgb_pm[1] * inv_rim;
                    rgb_pm[2] = rim_a + rgb_pm[2] * inv_rim;
                    tile_a = (rim_a + tile_a * inv_rim).min(1.0);
                }
            }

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

/// Offline procedural Frame-0 placeholder icon for the Downloads Stack folder tile (macOS sky-blue
/// squircle gradient with subtle folder tab crease, zero COM/Shell I/O).
pub fn build_default_placeholder_folder_icon(size_px: u32) -> IconRgba {
    let size = size_px.max(16);
    let size_f = size as f32;
    let radius = size_f * 0.44;
    let tile_diam = radius * 2.0;
    let cx = size_f * 0.5;
    let cy = size_f * 0.488;
    let shadow_cy = cy + size_f * 0.020;
    let shadow_blur = (size_f * 0.035).max(1.5);
    let tile_top = cy - radius;

    let bg_top = [104.0 / 255.0, 200.0 / 255.0, 252.0 / 255.0];
    let bg_bot = [18.0 / 255.0, 132.0 / 255.0, 240.0 / 255.0];
    let crease_y = tile_top + tile_diam * 0.28;

    let mut out = vec![0u8; (size as usize) * (size as usize) * 4];
    for y in 0..size {
        let py = y as f32 + 0.5;
        let v_norm = ((py - tile_top) / tile_diam).clamp(0.0, 1.0);
        let row_out = (y as usize) * (size as usize) * 4;
        for x in 0..size {
            let px = x as f32 + 0.5;
            let sd = squircle_signed_dist_px(px, py, cx, cy, radius);
            let cov = squircle_pixel_coverage(px, py, cx, cy, radius, sd);

            let shadow_a = if x == 0 || y == 0 || x + 1 == size || y + 1 == size {
                0.0
            } else {
                let sd_sh = squircle_signed_dist_px(px, py, cx, shadow_cy, radius);
                if sd_sh >= shadow_blur {
                    0.0
                } else if sd_sh <= 0.0 {
                    0.20
                } else {
                    let t = 1.0 - (sd_sh / shadow_blur);
                    0.20 * t * t
                }
            };

            if cov <= 0.0 && shadow_a <= 0.0 {
                continue;
            }

            let mut rgb_pm = [0.0f32; 3];
            let mut tile_a = 0.0f32;
            if cov > 0.0 {
                let mut r = bg_top[0] + (bg_bot[0] - bg_top[0]) * v_norm;
                let mut g = bg_top[1] + (bg_bot[1] - bg_top[1]) * v_norm;
                let mut b = bg_top[2] + (bg_bot[2] - bg_top[2]) * v_norm;
                if py < crease_y {
                    r *= 0.88;
                    g *= 0.90;
                    b *= 0.94;
                }
                rgb_pm = [r * cov, g * cov, b * cov];
                tile_a = cov;
                if sd <= 0.5 && sd > -1.5 {
                    let raw_band = (1.0 - (sd.min(0.0).abs() / 1.5)).clamp(0.0, 1.0);
                    let rim_band = raw_band * raw_band * (3.0 - 2.0 * raw_band);
                    let rim_a = (rim_band * 0.32 * tile_a).clamp(0.0, 1.0);
                    let inv_rim = 1.0 - rim_a;
                    rgb_pm[0] = rim_a + rgb_pm[0] * inv_rim;
                    rgb_pm[1] = rim_a + rgb_pm[1] * inv_rim;
                    rgb_pm[2] = rim_a + rgb_pm[2] * inv_rim;
                    tile_a = (rim_a + tile_a * inv_rim).min(1.0);
                }
            }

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

/// Returns the cached `128x128` premultiplied default placeholder app [`IconRgba`] (computed once).
pub fn default_placeholder_app_icon() -> &'static IconRgba {
    static ICON: OnceLock<IconRgba> = OnceLock::new();
    ICON.get_or_init(|| build_default_placeholder_icon(DEFAULT_PLACEHOLDER_ICON_SIZE))
}

/// Returns the cached `128x128` straight-alpha default placeholder app [`StraightIconRgba`] for
/// instant Frame-0 Dock rendering on cache miss (zero COM/GDI/allocation on repeated reads).
pub fn default_placeholder_app_icon_straight() -> &'static StraightIconRgba {
    static ICON: OnceLock<StraightIconRgba> = OnceLock::new();
    ICON.get_or_init(|| StraightIconRgba::from_premultiplied(default_placeholder_app_icon()))
}

/// Returns a cached `128x128` straight-alpha placeholder [`StraightIconRgba`] for the Dock Trash
/// slot on cold Frame 0 before the STA worker extracts the stock Windows Recycle Bin icon.
pub fn default_placeholder_recycle_bin_icon_straight() -> &'static StraightIconRgba {
    static ICON: OnceLock<StraightIconRgba> = OnceLock::new();
    ICON.get_or_init(|| StraightIconRgba::from_premultiplied(default_placeholder_app_icon()))
}

/// Returns a cached `128x128` straight-alpha placeholder [`StraightIconRgba`] for the Downloads
/// Stack folder slot on cold Frame 0 before the STA worker extracts the native folder icon.
pub fn default_placeholder_folder_icon_straight() -> &'static StraightIconRgba {
    static ICON: OnceLock<StraightIconRgba> = OnceLock::new();
    ICON.get_or_init(|| {
        let pm = build_default_placeholder_folder_icon(DEFAULT_PLACEHOLDER_ICON_SIZE);
        StraightIconRgba::from_premultiplied(&pm)
    })
}

/// Thread-safe cache of premultiplied RGBA8 icons keyed by `app_id`.
#[derive(Clone)]
pub struct IconCache {
    icon_size: u32,
    entries: Arc<RwLock<HashMap<String, Arc<IconRgba>>>>,
}

impl Default for IconCache {
    fn default() -> Self {
        Self::new(DEFAULT_ICON_SIZE)
    }
}

impl IconCache {
    /// Creates an empty icon cache targeting `icon_size x icon_size` (default `256`).
    pub fn new(icon_size: u32) -> Self {
        Self {
            icon_size: icon_size.max(16),
            entries: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// Returns the configured icon extraction resolution in pixels.
    pub fn icon_size(&self) -> u32 {
        self.icon_size
    }

    /// Looks up a cached icon by `app_id`.
    pub fn get(&self, app_id: &str) -> Option<Arc<IconRgba>> {
        self.entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(app_id)
            .cloned()
    }

    /// Returns the cached icon for `entry.app_id`, or extracts and caches it on miss.
    pub fn get_or_extract(&self, entry: &DockAppEntry) -> Option<Arc<IconRgba>> {
        if let Some(cached) = self.get(&entry.app_id) {
            return Some(cached);
        }
        let extracted = extract_icon_for_app(entry, self.icon_size).ok()?;
        Some(self.insert(entry.app_id.clone(), extracted))
    }

    /// Inserts or replaces an icon in the cache.
    pub fn insert(&self, app_id: impl Into<String>, icon: IconRgba) -> Arc<IconRgba> {
        let arc = Arc::new(icon);
        self.entries
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(app_id.into(), Arc::clone(&arc));
        arc
    }

    /// Removes a single entry from the cache.
    pub fn invalidate(&self, app_id: &str) {
        self.entries
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(app_id);
    }

    /// Clears all cached icons.
    pub fn clear(&self) {
        self.entries
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    /// Returns the number of cached icons.
    pub fn len(&self) -> usize {
        self.entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .len()
    }

    /// Returns `true` if the cache contains no icons.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}


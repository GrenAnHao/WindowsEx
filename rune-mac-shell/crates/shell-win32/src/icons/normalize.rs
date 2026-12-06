use std::ffi::c_void;
use std::mem::size_of;

use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateDIBSection, DIB_RGB_COLORS, GdiFlush,
    GetDIBits, GetObjectW, HBITMAP, HDC, HGDIOBJ, SelectObject,
};
use windows::Win32::UI::WindowsAndMessaging::{DI_NORMAL, DrawIconEx, HICON};

use crate::raii::{OwnedCompatDc, OwnedHBitmap, OwnedScreenDc};
use crate::{Result, ShellWin32Error};

use super::tile_and_cache::squircle_signed_dist_px;

/// Default High-DPI icon extraction resolution (`256x256`).
pub const DEFAULT_ICON_SIZE: u32 = 256;
/// Tiered Dock icon extraction resolution (`256x256` RGBA so full `256 -> 128 -> 64 -> 32 -> ... -> 1`
/// linear-light premultiplied mipmap chains eliminate upscaling blur and scaling shimmer at 4K/HiDPI).
pub const DOCK_ICON_SIZE: u32 = 256;
/// Tiered Spotlight search result icon extraction resolution (`64x64` RGBA = 16 KB/icon).
pub const SPOTLIGHT_ICON_SIZE: u32 = 64;
/// Global continuous superellipse exponent matching `SQUIRCLE_EXPONENT` in `docs/MACOS_DESIGN_BASELINE.md`.
pub const SQUIRCLE_EXPONENT: f32 = 4.0;
/// Maximum timeout in milliseconds for cross-process `SendMessageTimeoutW(WM_GETICON, ...)`.
/// Strictly `<= 40 ms` with `SMTO_ABORTIFHUNG` so unresponsive windows never stall icon extraction.
pub const WM_GETICON_TIMEOUT_MS: u32 = 40;
/// Default resolution (`128x128`) for the built-in procedural Frame-0 placeholder icons.
pub const DEFAULT_PLACEHOLDER_ICON_SIZE: u32 = 128;

/// Premultiplied RGBA8 icon bitmap ready for GPU texture upload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconRgba {
    pub width: u32,
    pub height: u32,
    /// Premultiplied RGBA8 pixels (`width * height * 4` bytes).
    pub pixels: Vec<u8>,
}

/// Already-normalized **straight-alpha** sRGB RGBA8 icon bitmap ready for direct GPU upload
/// (`load_straight_rgba` / `rune::ImageCache::rgba_into`) and zero-decode binary disk caching.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StraightIconRgba {
    pub width: u32,
    pub height: u32,
    /// Straight-alpha RGBA8 pixels (`width * height * 4` bytes).
    pub pixels: Vec<u8>,
}

impl StraightIconRgba {
    /// Converts a premultiplied [`IconRgba`] into straight-alpha sRGB RGBA8.
    pub fn from_premultiplied(icon: &IconRgba) -> Self {
        Self {
            width: icon.width,
            height: icon.height,
            pixels: icon.to_straight_rgba(),
        }
    }

    /// Converts these straight-alpha RGBA8 pixels back into premultiplied [`IconRgba`].
    pub fn to_premultiplied(&self) -> IconRgba {
        IconRgba::from_straight_rgba(self.width, self.height, &self.pixels)
    }
}

impl IconRgba {
    /// Converts straight-alpha sRGB RGBA8 pixels into premultiplied [`IconRgba`].
    pub fn from_straight_rgba(width: u32, height: u32, straight: &[u8]) -> Self {
        let mut pixels = Vec::with_capacity(straight.len());
        for &[r, g, b, a] in straight.as_chunks::<4>().0 {
            if a == 0 {
                pixels.extend_from_slice(&[0, 0, 0, 0]);
            } else if a == 255 {
                pixels.extend_from_slice(&[r, g, b, 255]);
            } else {
                let a16 = a as u16;
                let rp = ((r as u16 * a16 + 127) / 255) as u8;
                let gp = ((g as u16 * a16 + 127) / 255) as u8;
                let bp = ((b as u16 * a16 + 127) / 255) as u8;
                pixels.extend_from_slice(&[rp, gp, bp, a]);
            }
        }
        Self {
            width,
            height,
            pixels,
        }
    }

    /// Returns a square `side x side` (`side = max(width, height)`) icon with the source bitmap
    /// centered at its exact 1:1 original aspect ratio on a fully transparent RGBA canvas.
    ///
    /// Already-square icons are returned untouched with zero reallocation.
    pub fn pad_to_square(self) -> Self {
        pad_rgba_to_square(self.width, self.height, self.pixels)
    }

    /// Converts premultiplied RGBA8 pixels to straight-alpha sRGB RGBA8, suitable for
    /// APIs that expect unpremultiplied input (such as Rune's `Pixels::set` / `ImageCache::rgba`).
    pub fn to_straight_rgba(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.pixels.len());
        for &[r, g, b, a] in self.pixels.as_chunks::<4>().0 {
            if a == 0 {
                out.extend_from_slice(&[0, 0, 0, 0]);
            } else if a == 255 {
                out.extend_from_slice(&[r, g, b, 255]);
            } else {
                let a32 = a as u32;
                let half = a32 / 2;
                let rs = ((r as u32 * 255 + half) / a32).min(255) as u8;
                let gs = ((g as u32 * 255 + half) / a32).min(255) as u8;
                let bs = ((b as u32 * 255 + half) / a32).min(255) as u8;
                out.extend_from_slice(&[rs, gs, bs, a]);
            }
        }
        out
    }
}

/// Ultra-fast pure-integer `2x2` box-average downsampling pass (`((a + b + c + d + 2) >> 2)`).
///
/// Halves `(width, height)` to `((width / 2).max(1), (height / 2).max(1))` in `< 0.05 ms` for a
/// `256x256` icon while mathematically preserving premultiplied alpha invariants (`r, g, b <= a`).
pub fn downscale_2x2_box_rgba(width: u32, height: u32, pixels: &[u8]) -> IconRgba {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4));
    if width == 0 || height == 0 || expected != Some(pixels.len()) {
        return IconRgba {
            width,
            height,
            pixels: pixels.to_vec(),
        };
    }

    let dst_w = (width / 2).max(1);
    let dst_h = (height / 2).max(1);
    let dst_row_stride = (dst_w as usize) * 4;
    let src_row_stride = (width as usize) * 4;
    let mut out = vec![0u8; dst_row_stride * (dst_h as usize)];

    if width >= 2 && height >= 2 && width.is_multiple_of(2) && height.is_multiple_of(2) {
        for dy in 0..dst_h as usize {
            let r0 = &pixels[(dy * 2) * src_row_stride..(dy * 2 + 1) * src_row_stride];
            let r1 = &pixels[(dy * 2 + 1) * src_row_stride..(dy * 2 + 2) * src_row_stride];
            let dst_row = &mut out[dy * dst_row_stride..(dy + 1) * dst_row_stride];
            for ((p0, p1), dst) in r0
                .as_chunks::<8>()
                .0
                .iter()
                .zip(r1.as_chunks::<8>().0.iter())
                .zip(dst_row.as_chunks_mut::<4>().0.iter_mut())
            {
                dst[0] = ((p0[0] as u16 + p0[4] as u16 + p1[0] as u16 + p1[4] as u16 + 2) >> 2)
                    as u8;
                dst[1] = ((p0[1] as u16 + p0[5] as u16 + p1[1] as u16 + p1[5] as u16 + 2) >> 2)
                    as u8;
                dst[2] = ((p0[2] as u16 + p0[6] as u16 + p1[2] as u16 + p1[6] as u16 + 2) >> 2)
                    as u8;
                dst[3] = ((p0[3] as u16 + p0[7] as u16 + p1[3] as u16 + p1[7] as u16 + 2) >> 2)
                    as u8;
            }
        }
    } else {
        let max_sx = (width - 1) as usize;
        let max_sy = (height - 1) as usize;
        for dy in 0..dst_h as usize {
            let sy0 = (dy * 2).min(max_sy);
            let sy1 = (sy0 + 1).min(max_sy);
            let r0 = &pixels[sy0 * src_row_stride..(sy0 + 1) * src_row_stride];
            let r1 = &pixels[sy1 * src_row_stride..(sy1 + 1) * src_row_stride];
            let dst_row = &mut out[dy * dst_row_stride..(dy + 1) * dst_row_stride];
            for dx in 0..dst_w as usize {
                let sx0 = (dx * 2).min(max_sx) * 4;
                let sx1 = ((dx * 2 + 1).min(max_sx)) * 4;
                let di = dx * 4;
                for c in 0..4 {
                    let sum = r0[sx0 + c] as u16
                        + r0[sx1 + c] as u16
                        + r1[sx0 + c] as u16
                        + r1[sx1 + c] as u16;
                    dst_row[di + c] = ((sum + 2) >> 2) as u8;
                }
            }
        }
    }

    IconRgba {
        width: dst_w,
        height: dst_h,
        pixels: out,
    }
}

/// Fast integer icon downscaler: applies repeated `2x2` integer box-average passes (`< 0.1 ms`)
/// for every factor-of-2 reduction and a single fixed-point `8.8` integer bilinear pass only when
/// a non-power-of-two remainder (`1.0 < ratio < 2.0`) remains.
///
/// Returns `icon` untouched with zero allocation if it already fits within `max_side x max_side`.
pub fn downscale_icon_rgba_fast(icon: IconRgba, max_side: u32) -> IconRgba {
    if max_side == 0 || icon.width == 0 || icon.height == 0 {
        return icon;
    }
    if icon.width <= max_side && icon.height <= max_side {
        return icon;
    }
    let expected = (icon.width as usize)
        .checked_mul(icon.height as usize)
        .and_then(|n| n.checked_mul(4));
    if expected != Some(icon.pixels.len()) {
        return icon;
    }

    let (dst_w, dst_h) = if icon.width >= icon.height {
        let h = ((icon.height as u64 * max_side as u64 + (icon.width as u64 / 2))
            / icon.width as u64)
            .max(1) as u32;
        (max_side, h)
    } else {
        let w = ((icon.width as u64 * max_side as u64 + (icon.height as u64 / 2))
            / icon.height as u64)
            .max(1) as u32;
        (w, max_side)
    };

    let mut cur = icon;
    while cur.width >= dst_w.saturating_mul(2) && cur.height >= dst_h.saturating_mul(2) {
        cur = downscale_2x2_box_rgba(cur.width, cur.height, &cur.pixels);
    }

    if cur.width == dst_w && cur.height == dst_h {
        return cur;
    }

    // Remainder ratio strictly in `(1.0, 2.0)`: pure integer 8.8 fixed-point bilinear pass.
    let src_w = cur.width as usize;
    let src_h = cur.height as usize;
    let max_x_fp = ((src_w - 1) as u64) << 8;
    let max_y_fp = ((src_h - 1) as u64) << 8;

    let x_lut: Vec<(usize, usize, u32, u32)> = (0..dst_w as usize)
        .map(|dx| {
            let num = (2 * dx as u64 + 1) * (src_w as u64) * 128;
            let fp = (num / dst_w as u64).saturating_sub(128).min(max_x_fp);
            let x0 = (fp >> 8) as usize;
            let x1 = (x0 + 1).min(src_w - 1);
            let fx = (fp & 255) as u32;
            (x0 * 4, x1 * 4, 256 - fx, fx)
        })
        .collect();

    let src_row_stride = src_w * 4;
    let dst_row_stride = (dst_w as usize) * 4;
    let mut out = vec![0u8; dst_row_stride * (dst_h as usize)];

    for dy in 0..dst_h as usize {
        let num = (2 * dy as u64 + 1) * (src_h as u64) * 128;
        let fp = (num / dst_h as u64).saturating_sub(128).min(max_y_fp);
        let y0 = (fp >> 8) as usize;
        let y1 = (y0 + 1).min(src_h - 1);
        let fy = (fp & 255) as u32;
        let inv_fy = 256 - fy;

        let r0 = &cur.pixels[y0 * src_row_stride..(y0 + 1) * src_row_stride];
        let r1 = &cur.pixels[y1 * src_row_stride..(y1 + 1) * src_row_stride];
        let dst_row = &mut out[dy * dst_row_stride..(dy + 1) * dst_row_stride];

        for (dx, &(x0b, x1b, inv_fx, fx)) in x_lut.iter().enumerate() {
            let w00 = inv_fx * inv_fy;
            let w10 = fx * inv_fy;
            let w01 = inv_fx * fy;
            let w11 = fx * fy;
            let di = dx * 4;
            for c in 0..4 {
                let sum = r0[x0b + c] as u32 * w00
                    + r0[x1b + c] as u32 * w10
                    + r1[x0b + c] as u32 * w01
                    + r1[x1b + c] as u32 * w11;
                dst_row[di + c] = ((sum + 32_768) >> 16) as u8;
            }
        }
    }

    IconRgba {
        width: dst_w,
        height: dst_h,
        pixels: out,
    }
}

/// Pads any non-square RGBA8 bitmap (`width != height`) centered onto a square
/// `max(width, height) x max(width, height)` fully transparent (`[0, 0, 0, 0]`) canvas at its
/// exact 1:1 original aspect ratio without any stretching or resampling.
///
/// Works identically for premultiplied RGBA8 and straight-alpha RGBA8 because transparent padding
/// `[0, 0, 0, 0]` is identical in both representations.
pub fn pad_rgba_to_square(width: u32, height: u32, pixels: Vec<u8>) -> IconRgba {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4));
    if width == 0 || height == 0 || width == height || expected != Some(pixels.len()) {
        return IconRgba {
            width,
            height,
            pixels,
        };
    }

    let side = width.max(height);
    let side_usize = side as usize;
    let w_usize = width as usize;
    let offset_x = ((side - width) / 2) as usize;
    let offset_y = ((side - height) / 2) as usize;
    let row_bytes = w_usize * 4;

    let mut canvas = vec![0u8; side_usize * side_usize * 4];
    for y in 0..height as usize {
        let src_start = y * row_bytes;
        let dst_start = ((y + offset_y) * side_usize + offset_x) * 4;
        canvas[dst_start..dst_start + row_bytes]
            .copy_from_slice(&pixels[src_start..src_start + row_bytes]);
    }

    IconRgba {
        width: side,
        height: side,
        pixels: canvas,
    }
}

pub(super) const NORMALIZE_CANVAS_PX: u32 = DEFAULT_ICON_SIZE; // 256
pub(super) const NORMALIZE_SQUIRCLE_BOX_PX: u32 = 224; // 224x224 centered inside 256x256 (16px outer margin)
pub(super) const NORMALIZE_SMALL_GLYPH_MAX_PX: u32 = 148; // ~66.07% of 224px plate (within 64%~68%, >= 140px)
pub(super) const NORMALIZE_OPAQUE_ALPHA_THRESHOLD: u8 = 16;

#[inline]
fn lanczos3_weight(x: f32) -> f32 {
    let ax = x.abs();
    if ax < 1e-6 {
        1.0
    } else if ax >= 3.0 {
        0.0
    } else {
        let px = std::f32::consts::PI * ax;
        let px3 = px / 3.0;
        (px.sin() / px) * (px3.sin() / px3)
    }
}

/// High-quality 2-pass separable Lanczos3 resampler operating strictly in premultiplied RGBA
/// float space (`[r_pm, g_pm, b_pm, a]` with `a in 0..=1`, `rgb_pm in 0..=a`) over `bbox`,
/// eliminating dark fringes on transparent boundaries and ringing overshoots.
fn resample_bbox_premul_lanczos3(
    pixels: &[u8],
    src_w: u32,
    bbox: PixelBBox,
    dst_w: u32,
    dst_h: u32,
) -> Vec<[f32; 4]> {
    let bw = (bbox.max_x - bbox.min_x + 1) as usize;
    let bh = (bbox.max_y - bbox.min_y + 1) as usize;
    let dw = dst_w.max(1) as usize;
    let dh = dst_h.max(1) as usize;
    let sw = src_w as usize;

    // Exact 1:1 identity fast-path (preserves pixel-exact bitmaps with zero resampling blur).
    if bw == dw && bh == dh {
        let mut out = vec![[0.0f32; 4]; dw * dh];
        for y in 0..bh {
            let src_row = ((bbox.min_y as usize + y) * sw + bbox.min_x as usize) * 4;
            let dst_row = y * dw;
            for x in 0..bw {
                let si = src_row + x * 4;
                let a = pixels[si + 3] as f32 / 255.0;
                out[dst_row + x] = [
                    (pixels[si] as f32 / 255.0).min(a),
                    (pixels[si + 1] as f32 / 255.0).min(a),
                    (pixels[si + 2] as f32 / 255.0).min(a),
                    a,
                ];
            }
        }
        return out;
    }

    // Pass 1: Horizontal (`bw x bh` -> `dw x bh`).
    let scale_x = (bw as f32) / (dw as f32);
    let filter_x = scale_x.max(1.0);
    let radius_x = 3.0 * filter_x;
    let mut horiz = vec![[0.0f32; 4]; dw * bh];

    let x_taps: Vec<(i32, i32, f32)> = (0..dw)
        .map(|dx| {
            let center = (dx as f32 + 0.5) * scale_x - 0.5;
            let i0 = (center - radius_x).floor() as i32;
            let i1 = (center + radius_x).ceil() as i32;
            (i0, i1, center)
        })
        .collect();

    let max_bx = (bw as i32) - 1;
    for y in 0..bh {
        let src_row = ((bbox.min_y as usize + y) * sw) * 4;
        let dst_row = y * dw;
        for (dx, &(i0, i1, center)) in x_taps.iter().enumerate() {
            let mut acc = [0.0f32; 4];
            let mut w_sum = 0.0f32;
            for ix in i0..=i1 {
                let w = lanczos3_weight((center - ix as f32) / filter_x);
                if w == 0.0 {
                    continue;
                }
                let cx = ix.clamp(0, max_bx) as usize;
                let si = src_row + (bbox.min_x as usize + cx) * 4;
                acc[0] += (pixels[si] as f32 / 255.0) * w;
                acc[1] += (pixels[si + 1] as f32 / 255.0) * w;
                acc[2] += (pixels[si + 2] as f32 / 255.0) * w;
                acc[3] += (pixels[si + 3] as f32 / 255.0) * w;
                w_sum += w;
            }
            if w_sum.abs() > 1e-6 {
                let inv = 1.0 / w_sum;
                horiz[dst_row + dx] = [acc[0] * inv, acc[1] * inv, acc[2] * inv, acc[3] * inv];
            }
        }
    }

    // Pass 2: Vertical (`dw x bh` -> `dw x dh`).
    let scale_y = (bh as f32) / (dh as f32);
    let filter_y = scale_y.max(1.0);
    let radius_y = 3.0 * filter_y;
    let mut out = vec![[0.0f32; 4]; dw * dh];
    let max_by = (bh as i32) - 1;

    for dy in 0..dh {
        let center = (dy as f32 + 0.5) * scale_y - 0.5;
        let j0 = (center - radius_y).floor() as i32;
        let j1 = (center + radius_y).ceil() as i32;
        let mut weights: Vec<(usize, f32)> = Vec::with_capacity(((j1 - j0 + 1).max(0)) as usize);
        let mut w_sum = 0.0f32;
        for jy in j0..=j1 {
            let w = lanczos3_weight((center - jy as f32) / filter_y);
            if w == 0.0 {
                continue;
            }
            let cy = jy.clamp(0, max_by) as usize;
            weights.push((cy * dw, w));
            w_sum += w;
        }
        let inv = if w_sum.abs() > 1e-6 { 1.0 / w_sum } else { 0.0 };
        let dst_row = dy * dw;
        for dx in 0..dw {
            let mut acc = [0.0f32; 4];
            for &(src_row, w) in &weights {
                let p = horiz[src_row + dx];
                acc[0] += p[0] * w;
                acc[1] += p[1] * w;
                acc[2] += p[2] * w;
                acc[3] += p[3] * w;
            }
            let a = (acc[3] * inv).clamp(0.0, 1.0);
            out[dst_row + dx] = [
                (acc[0] * inv).clamp(0.0, a),
                (acc[1] * inv).clamp(0.0, a),
                (acc[2] * inv).clamp(0.0, a),
                a,
            ];
        }
    }

    out
}

/// Fast O(W*H) 2-pass separable box blur over a single-channel `f32` alpha buffer, approximating
/// a smooth Gaussian shadow kernel for Branch-B inner glyph drop shadows.
fn blur_alpha_box_2pass(alpha: &mut [f32], side: usize, radius: usize) {
    if side == 0 || radius == 0 || alpha.len() != side * side {
        return;
    }
    let mut tmp = vec![0.0f32; side * side];
    let diam = (radius * 2 + 1) as f32;
    let r = radius as i32;
    let s = side as i32;

    for _ in 0..2 {
        // Horizontal pass: alpha -> tmp
        for y in 0..side {
            let row = y * side;
            let mut sum = 0.0f32;
            for k in -r..=r {
                let x = k.clamp(0, s - 1) as usize;
                sum += alpha[row + x];
            }
            for x in 0..side {
                tmp[row + x] = sum / diam;
                let remove_x = (x as i32 - r).clamp(0, s - 1) as usize;
                let add_x = (x as i32 + r + 1).clamp(0, s - 1) as usize;
                sum += alpha[row + add_x] - alpha[row + remove_x];
            }
        }
        // Vertical pass: tmp -> alpha
        for x in 0..side {
            let mut sum = 0.0f32;
            for k in -r..=r {
                let y = k.clamp(0, s - 1) as usize;
                sum += tmp[y * side + x];
            }
            for y in 0..side {
                alpha[y * side + x] = sum / diam;
                let remove_y = (y as i32 - r).clamp(0, s - 1) as usize;
                let add_y = (y as i32 + r + 1).clamp(0, s - 1) as usize;
                sum += tmp[add_y * side + x] - tmp[remove_y * side + x];
            }
        }
    }
}

/// Computes the tight bounding box of pixels whose alpha strictly exceeds `threshold`.
pub(super) fn find_opaque_bbox(width: u32, height: u32, pixels: &[u8], threshold: u8) -> Option<PixelBBox> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4));
    if width == 0 || height == 0 || expected != Some(pixels.len()) {
        return None;
    }
    let mut min_x = width;
    let mut min_y = height;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut found = false;

    let w_usize = width as usize;
    for y in 0..height {
        let row_base = (y as usize) * w_usize * 4;
        for x in 0..width {
            if pixels[row_base + (x as usize) * 4 + 3] > threshold {
                found = true;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }

    found.then_some(PixelBBox {
        min_x,
        min_y,
        max_x,
        max_y,
    })
}

/// Native legacy frame sizes Windows nearest-neighbour stretches when 256px is requested.
const NEAREST_UPSCALE_NATIVE_SIDES: [usize; 6] = [16, 20, 24, 32, 48, 64];
/// Fraction of visible pixels that must reproduce exactly from the native grid.
const NEAREST_UPSCALE_MIN_MATCH: f32 = 0.995;

/// Detects a square icon that is a nearest-neighbour blow-up of a `16..=64px` native frame and
/// returns `(native_side, native_premul_rgba)` sampled at block centres. Integer (`8x`) and
/// fractional (`5.33x` for 48px) block grids are both accepted by testing the `floor(x * n / s)`
/// and `floor((x + 0.5) * n / s)` mappings.
pub(super) fn collapse_nearest_upscale(width: u32, height: u32, pixels: &[u8]) -> Option<(u32, Vec<u8>)> {
    let side = width as usize;
    if width != height || side < 128 || pixels.len() != side * side * 4 {
        return None;
    }
    let visible = pixels.as_chunks::<4>().0.iter().filter(|p| p[3] > 0).count();
    // Small stamps (SHIL_JUMBO corner glyphs) are already handled by the opaque-bbox crop.
    if visible < side * side / 16 {
        return None;
    }
    let budget = ((1.0 - NEAREST_UPSCALE_MIN_MATCH) * visible as f32) as usize;

    'candidate: for &n in &NEAREST_UPSCALE_NATIVE_SIDES {
        let center = |i: usize| ((2 * i + 1) * side) / (2 * n);
        let mut small = vec![0u8; n * n * 4];
        for j in 0..n {
            for i in 0..n {
                let src = (center(j) * side + center(i)) * 4;
                let dst = (j * n + i) * 4;
                small[dst..dst + 4].copy_from_slice(&pixels[src..src + 4]);
            }
        }
        let maps = |x: usize| [(x * n) / side, ((2 * x + 1) * n) / (2 * side)];
        let mut mismatched = 0usize;
        for y in 0..side {
            let ys = maps(y);
            for x in 0..side {
                let o = (y * side + x) * 4;
                let px = &pixels[o..o + 4];
                let xs = maps(x);
                let hit = ys.iter().any(|&sy| {
                    xs.iter().any(|&sx| {
                        let s = (sy.min(n - 1) * n + sx.min(n - 1)) * 4;
                        px.iter().zip(&small[s..s + 4]).all(|(a, b)| a.abs_diff(*b) <= 2)
                    })
                });
                if !hit {
                    mismatched += 1;
                    if mismatched > budget {
                        continue 'candidate;
                    }
                }
            }
        }
        // An axis-aligned hard-edged rectangle also reproduces from a coarse grid but shows no
        // staircase; only collapse when the native silhouette actually steps between rows.
        if silhouette_row_steps(&small, n) < 2 {
            return None;
        }
        return Some((n as u32, small));
    }
    None
}

/// Counts adjacent non-empty row pairs whose visible `[first, last]` span differs.
fn silhouette_row_steps(rgba: &[u8], n: usize) -> usize {
    let mut prev: Option<(usize, usize)> = None;
    let mut steps = 0usize;
    for y in 0..n {
        let row = &rgba[y * n * 4..(y + 1) * n * 4];
        let alpha = |x: usize| row[x * 4 + 3] > 0;
        let span = (0..n).find(|&x| alpha(x)).zip((0..n).rev().find(|&x| alpha(x)));
        if let (Some(a), Some(b)) = (prev, span)
            && a != b
        {
            steps += 1;
        }
        prev = span;
    }
    steps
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
#[allow(clippy::too_many_lines)]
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
    let content_max = bw.max(bh);

    let out_size = NORMALIZE_CANVAS_PX;
    let out_usize = out_size as usize;
    let cx = out_size as f32 * 0.5;
    let cy = out_size as f32 * 0.5;
    let radius = NORMALIZE_SQUIRCLE_BOX_PX as f32 * 0.5; // 112.0 -> 224x224 centered in 256x256
    let bleed_radius = radius + 6.0; // +6px outward bleed so GPU Mipmap/SDF never samples transparent edge texels
    let tile_diam = radius * 2.0;
    let tile_top = cy - radius;

    // Branch B: Legacy small icon or SHIL_JUMBO 16/32/48/64px stamp rescue.
    if content_max <= 64 {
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

        let glyph = resample_bbox_premul_lanczos3(&pixels, width, bbox, glyph_w, glyph_h);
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

        return IconRgba {
            width: out_size,
            height: out_size,
            pixels: out,
        };
    }

    // Branch A (`content_max >= 96`) and Medium (`65..=95`):
    // Crop oversized empty transparent frames and Lanczos3-scale to fit the centered `224x224`
    // superellipse safe zone inside `256x256`. When the asset fills the square plate, keep full
    // corner texels + 3px edge bleed (NO hard CPU corner clip) so the GPU superellipse shader
    // renders crisp, halo-free corners across all Dock fisheye scales.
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

/// Converts top-down 32bpp `BGRA` pixels into **premultiplied `RGBA8`**.
///
/// Handles legacy icons whose alpha channel is all zero:
/// - If `mask_bgra` (from `GetIconInfo`'s `hbmMask`) is provided, black mask pixels are
///   treated as opaque (`alpha = 255`) and non-black mask pixels as transparent (`alpha = 0`).
/// - Otherwise, non-black RGB pixels are promoted to `alpha = 255` and pure-black pixels
///   remain transparent (`alpha = 0`), preventing solid black squares.
pub fn bgra_to_premultiplied_rgba(bgra: &[u8], mask_bgra: Option<&[u8]>) -> Vec<u8> {
    let pixels = bgra.as_chunks::<4>().0;
    let mut out = Vec::with_capacity(pixels.len() * 4);

    let has_any_alpha = pixels.iter().any(|px| px[3] != 0);

    if has_any_alpha {
        for &[b, g, r, a] in pixels {
            if a == 0 {
                out.extend_from_slice(&[0, 0, 0, 0]);
            } else if a == 255 {
                out.extend_from_slice(&[r, g, b, 255]);
            } else {
                let a16 = a as u16;
                let r_pm = ((r as u16 * a16 + 127) / 255) as u8;
                let g_pm = ((g as u16 * a16 + 127) / 255) as u8;
                let b_pm = ((b as u16 * a16 + 127) / 255) as u8;
                out.extend_from_slice(&[r_pm, g_pm, b_pm, a]);
            }
        }
    } else if let Some(mask) = mask_bgra {
        for (&[b, g, r, _], &m) in pixels.iter().zip(mask.as_chunks::<4>().0.iter()) {
            // In Win32 icon masks, 0 (black) = opaque foreground, non-zero (white) = transparent.
            let opaque = m[0] == 0 && m[1] == 0 && m[2] == 0;
            if opaque {
                out.extend_from_slice(&[r, g, b, 255]);
            } else {
                out.extend_from_slice(&[0, 0, 0, 0]);
            }
        }
    } else {
        for &[b, g, r, _] in pixels {
            if r == 0 && g == 0 && b == 0 {
                out.extend_from_slice(&[0, 0, 0, 0]);
            } else {
                out.extend_from_slice(&[r, g, b, 255]);
            }
        }
    }

    out
}

/// Computes exact **premultiplied `RGBA8`** pixels from two top-down 32bpp `BGRA` renders of
/// the same `HICON`: `black_bgra` drawn onto pure black (`#000000`) and `white_bgra` drawn onto
/// pure white (`#FFFFFF`).
///
/// Over white, GDI writes `cw = fg_premul + (255 - a)`, while over black it writes `cb = fg_premul`,
/// recovering exact per-pixel alpha `a = 255 - max(rw - rb, gw - gb, bw - bb)` even for
/// legacy XOR/AND masked icons and dark black glyphs.
pub fn decode_dual_bg_premultiplied_rgba(black_bgra: &[u8], white_bgra: &[u8]) -> Vec<u8> {
    let pixel_count = black_bgra.len().min(white_bgra.len()) / 4;
    let mut out = Vec::with_capacity(pixel_count * 4);
    for (cb, cw) in black_bgra
        .as_chunks::<4>()
        .0
        .iter()
        .zip(white_bgra.as_chunks::<4>().0.iter())
    {
        let diff_b = cw[0].saturating_sub(cb[0]);
        let diff_g = cw[1].saturating_sub(cb[1]);
        let diff_r = cw[2].saturating_sub(cb[2]);
        let transparency = diff_b.max(diff_g).max(diff_r);
        let a = 255u8.saturating_sub(transparency);
        if a == 0 {
            out.extend_from_slice(&[0, 0, 0, 0]);
        } else {
            out.extend_from_slice(&[cb[2].min(a), cb[1].min(a), cb[0].min(a), a]);
        }
    }
    out
}

struct SelectedDib {
    _bmp: OwnedHBitmap,
    dc: OwnedCompatDc,
    prev: HGDIOBJ,
    bits_ptr: *mut u8,
    byte_len: usize,
}

impl SelectedDib {
    fn create_top_down_32bpp(
        screen_dc: HDC,
        width: u32,
        height: u32,
        fill_byte: u8,
    ) -> Result<Self> {
        let dc = OwnedCompatDc::create_compatible(Some(screen_dc))?;
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                biHeight: -(height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut raw_ptr: *mut c_void = std::ptr::null_mut();
        let hbm = unsafe { CreateDIBSection(Some(dc.0), &bmi, DIB_RGB_COLORS, &mut raw_ptr, None, 0) }
            .map_err(|e| ShellWin32Error::win32("CreateDIBSection", e))?;
        if hbm.0.is_null() || raw_ptr.is_null() {
            return Err(ShellWin32Error::InvalidState(
                "CreateDIBSection returned null buffer".into(),
            ));
        }
        let _bmp = OwnedHBitmap(hbm);
        let byte_len = (width as usize) * (height as usize) * 4;
        let bits_ptr = raw_ptr as *mut u8;
        unsafe {
            std::ptr::write_bytes(bits_ptr, fill_byte, byte_len);
        }
        let prev = unsafe { SelectObject(dc.0, HGDIOBJ(hbm.0)) };
        Ok(Self {
            _bmp,
            dc,
            prev,
            bits_ptr,
            byte_len,
        })
    }

    fn as_slice(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.bits_ptr, self.byte_len) }
    }
}

impl Drop for SelectedDib {
    fn drop(&mut self) {
        if !self.dc.0.0.is_null() && !self.prev.0.is_null() {
            unsafe {
                let _ = SelectObject(self.dc.0, self.prev);
            }
        }
    }
}

/// Renders `hicon` at `target_px x target_px` onto pure-black and pure-white 32bpp DIBs via
/// `DrawIconEx(..., DI_NORMAL)` to reconstruct exact premultiplied `RGBA8` pixels for legacy
/// masked or zero-alpha icons.
pub(crate) fn hicon_to_rgba_dual_bg(hicon: HICON, target_px: u32) -> Result<IconRgba> {
    if hicon.0.is_null() {
        return Err(ShellWin32Error::InvalidState("null HICON".into()));
    }
    let side = target_px.clamp(16, 256);
    let screen_dc = OwnedScreenDc::acquire()?;
    let black = SelectedDib::create_top_down_32bpp(screen_dc.0, side, side, 0x00)?;
    let white = SelectedDib::create_top_down_32bpp(screen_dc.0, side, side, 0xFF)?;

    let ok_black = unsafe {
        DrawIconEx(
            black.dc.0,
            0,
            0,
            hicon,
            side as i32,
            side as i32,
            0,
            None,
            DI_NORMAL,
        )
    };
    let ok_white = unsafe {
        DrawIconEx(
            white.dc.0,
            0,
            0,
            hicon,
            side as i32,
            side as i32,
            0,
            None,
            DI_NORMAL,
        )
    };
    unsafe {
        let _ = GdiFlush();
    }
    ok_black.map_err(|e| ShellWin32Error::win32("DrawIconEx(black)", e))?;
    ok_white.map_err(|e| ShellWin32Error::win32("DrawIconEx(white)", e))?;

    let pixels = decode_dual_bg_premultiplied_rgba(black.as_slice(), white.as_slice());
    Ok(pad_rgba_to_square(side, side, pixels))
}

pub(super) fn read_hbitmap_bgra(hdc: HDC, hbitmap: HBITMAP) -> Result<(u32, u32, Vec<u8>)> {
    let mut bmp = BITMAP::default();
    let got = unsafe {
        GetObjectW(
            HGDIOBJ(hbitmap.0),
            size_of::<BITMAP>() as i32,
            Some(&mut bmp as *mut BITMAP as *mut c_void),
        )
    };
    if got == 0 || bmp.bmWidth <= 0 || bmp.bmHeight == 0 {
        return Err(ShellWin32Error::InvalidState(
            "GetObjectW failed on HBITMAP".into(),
        ));
    }

    let width = bmp.bmWidth as u32;
    let height = bmp.bmHeight.unsigned_abs();
    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32), // Top-down DIB
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut bgra = vec![0u8; (width as usize) * (height as usize) * 4];
    let scanlines = unsafe {
        GetDIBits(
            hdc,
            hbitmap,
            0,
            height,
            Some(bgra.as_mut_ptr() as *mut c_void),
            &mut bmi,
            DIB_RGB_COLORS,
        )
    };
    if scanlines == 0 {
        return Err(ShellWin32Error::InvalidState(
            "GetDIBits returned 0 scanlines".into(),
        ));
    }

    Ok((width, height, bgra))
}


#[derive(Clone, Copy)]
pub(super) struct PixelBBox {
    pub(super) min_x: u32,
    pub(super) min_y: u32,
    pub(super) max_x: u32,
    pub(super) max_y: u32,
}


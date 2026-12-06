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

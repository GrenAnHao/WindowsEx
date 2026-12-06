use super::types_and_scaling::DEFAULT_ICON_SIZE;

pub(super) const NORMALIZE_CANVAS_PX: u32 = DEFAULT_ICON_SIZE; // 256
pub(in crate::icons) const NORMALIZE_SQUIRCLE_BOX_PX: u32 = 224; // 224x224 centered inside 256x256 (16px outer margin)
pub(in crate::icons) const NORMALIZE_SMALL_GLYPH_MAX_PX: u32 = 148; // ~66.07% of 224px plate (within 64%~68%, >= 140px)
pub(in crate::icons) const NORMALIZE_OPAQUE_ALPHA_THRESHOLD: u8 = 16;

#[derive(Clone, Copy)]
pub(in crate::icons) struct PixelBBox {
    pub(in crate::icons) min_x: u32,
    pub(in crate::icons) min_y: u32,
    pub(in crate::icons) max_x: u32,
    pub(in crate::icons) max_y: u32,
}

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
pub(super) fn resample_bbox_premul_lanczos3(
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
pub(super) fn blur_alpha_box_2pass(alpha: &mut [f32], side: usize, radius: usize) {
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
pub(in crate::icons) fn find_opaque_bbox(
    width: u32,
    height: u32,
    pixels: &[u8],
    threshold: u8,
) -> Option<PixelBBox> {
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
pub(in crate::icons) fn collapse_nearest_upscale(
    width: u32,
    height: u32,
    pixels: &[u8],
) -> Option<(u32, Vec<u8>)> {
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

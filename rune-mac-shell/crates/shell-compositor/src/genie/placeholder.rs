//! Cold-start / uncached Genie placeholder BGRA texture synthesizer.

/// Synthesizes an opaque dark-translucent placeholder BGRA card texture centered with an
/// optional straight-RGBA app icon for cold-start or uncached Genie restore/unhide transitions.
pub fn synthesize_genie_placeholder_bgra(
    win_w: u32,
    win_h: u32,
    icon_rgba: Option<(u32, u32, &[u8])>,
) -> (u32, u32, Vec<u8>) {
    let (w, h) = if win_w == 0 || win_h == 0 {
        (320u32, 220u32)
    } else {
        let mut tw = win_w;
        let mut th = win_h;
        if tw > 640 || th > 480 {
            let sx = 640.0 / f64::from(tw);
            let sy = 480.0 / f64::from(th);
            let scale = sx.min(sy);
            tw = (f64::from(tw) * scale).round() as u32;
            th = (f64::from(th) * scale).round() as u32;
        }
        (tw.clamp(128, 640), th.clamp(96, 480))
    };

    let mut bgra = vec![0u8; (w as usize) * (h as usize) * 4];
    let title_h = (h / 9).clamp(18, 28);
    for y in 0..h {
        let t = f32::from(y as u16) / f32::from(h.max(1) as u16);
        let (r, g, b) = if y < title_h {
            (40u8, 42u8, 49u8)
        } else {
            let r = (29.0 - t * 9.0).round().clamp(16.0, 40.0) as u8;
            let g = (30.0 - t * 9.0).round().clamp(17.0, 42.0) as u8;
            let b = (36.0 - t * 9.0).round().clamp(21.0, 48.0) as u8;
            (r, g, b)
        };
        for x in 0..w {
            let is_border = x == 0 || y == 0 || x + 1 == w || y + 1 == h;
            let idx = (y as usize * w as usize + x as usize) * 4;
            if is_border {
                bgra[idx] = 66;
                bgra[idx + 1] = 60;
                bgra[idx + 2] = 56;
            } else {
                bgra[idx] = b;
                bgra[idx + 1] = g;
                bgra[idx + 2] = r;
            }
            bgra[idx + 3] = 255;
        }
    }

    if let Some((iw, ih, rgba)) = icon_rgba
        && iw > 0
        && ih > 0
        && rgba.len() >= (iw as usize).saturating_mul(ih as usize).saturating_mul(4)
    {
        let side = (w.min(h) / 3).clamp(32, 96);
        let left = (w - side) / 2;
        let top = (h - side) / 2;
        for dy in 0..side {
            let sy = ((dy as u64 * ih as u64) / side as u64) as usize;
            let dst_y = (top + dy) as usize;
            for dx in 0..side {
                let sx = ((dx as u64 * iw as u64) / side as u64) as usize;
                let s_idx = (sy * iw as usize + sx) * 4;
                let sa = f32::from(rgba[s_idx + 3]) / 255.0;
                if sa <= 0.0 {
                    continue;
                }
                let inv = 1.0 - sa;
                let d_idx = (dst_y * w as usize + (left + dx) as usize) * 4;
                let db = f32::from(bgra[d_idx]);
                let dg = f32::from(bgra[d_idx + 1]);
                let dr = f32::from(bgra[d_idx + 2]);
                bgra[d_idx] = (f32::from(rgba[s_idx + 2]) * sa + db * inv)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                bgra[d_idx + 1] = (f32::from(rgba[s_idx + 1]) * sa + dg * inv)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                bgra[d_idx + 2] = (f32::from(rgba[s_idx]) * sa + dr * inv)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                bgra[d_idx + 3] = 255;
            }
        }
    }

    (w, h, bgra)
}

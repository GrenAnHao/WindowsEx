use std::sync::Mutex;

use rune::Pixels;
use shell_ui::optical_lab::{
    LabSpecimenKind, RayConvergence, SurfaceProfile, trace_cross_section_17_rays,
};

use crate::state::StudioState;

// ---------------------------------------------------------------------------
// High-Precision Anti-Aliased CPU Instrument Plotters (2D Raytracer & 120Hz Oscilloscope)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn blend_px(buf: &mut [u8], w: u32, h: u32, x: i32, y: i32, r: f32, g: f32, b: f32, a: f32) {
    if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 || a <= 0.002 {
        return;
    }
    let idx = ((y as u32 * w + x as u32) * 4) as usize;
    let ac = a.clamp(0.0, 1.0);
    let inv = 1.0 - ac;
    buf[idx] = (f32::from(buf[idx]) * inv + r * ac).round().clamp(0.0, 255.0) as u8;
    buf[idx + 1] = (f32::from(buf[idx + 1]) * inv + g * ac)
        .round()
        .clamp(0.0, 255.0) as u8;
    buf[idx + 2] = (f32::from(buf[idx + 2]) * inv + b * ac)
        .round()
        .clamp(0.0, 255.0) as u8;
    buf[idx + 3] = 255;
}

#[allow(clippy::too_many_arguments)]
fn draw_aa_segment(
    buf: &mut [u8],
    w: u32,
    h: u32,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    thickness: f32,
    rgba: [f32; 4],
) {
    let half_t = thickness * 0.5;
    let pad = half_t + 1.5;
    let min_x = (x0.min(x1) - pad).floor().max(0.0) as i32;
    let max_x = (x0.max(x1) + pad).ceil().min((w - 1) as f32) as i32;
    let min_y = (y0.min(y1) - pad).floor().max(0.0) as i32;
    let max_y = (y0.max(y1) + pad).ceil().min((h - 1) as f32) as i32;
    let vx = x1 - x0;
    let vy = y1 - y0;
    let len_sq = (vx * vx + vy * vy).max(1e-6);

    for py in min_y..=max_y {
        let fy = py as f32 + 0.5;
        for px in min_x..=max_x {
            let fx = px as f32 + 0.5;
            let t = (((fx - x0) * vx + (fy - y0) * vy) / len_sq).clamp(0.0, 1.0);
            let cx = x0 + vx * t;
            let cy = y0 + vy * t;
            let dist = (fx - cx).hypot(fy - cy);
            let cov = (half_t + 0.75 - dist).clamp(0.0, 1.0);
            if cov > 0.0 {
                blend_px(buf, w, h, px, py, rgba[0], rgba[1], rgba[2], rgba[3] * cov);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_aa_dashed_segment(
    buf: &mut [u8],
    w: u32,
    h: u32,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    thickness: f32,
    dash_px: f32,
    rgba: [f32; 4],
) {
    let dist = (x1 - x0).hypot(y1 - y0);
    if dist < 1.0 {
        return;
    }
    let steps = (dist / (dash_px * 2.0)).ceil().max(1.0) as usize;
    for i in 0..steps {
        let t0 = (i as f32 * 2.0 * dash_px / dist).min(1.0);
        let t1 = ((i as f32 * 2.0 + 1.0) * dash_px / dist).min(1.0);
        if t1 > t0 {
            draw_aa_segment(
                buf,
                w,
                h,
                x0 + (x1 - x0) * t0,
                y0 + (y1 - y0) * t0,
                x0 + (x1 - x0) * t1,
                y0 + (y1 - y0) * t1,
                thickness,
                rgba,
            );
        }
    }
}

fn draw_aa_disc(
    buf: &mut [u8],
    w: u32,
    h: u32,
    cx: f32,
    cy: f32,
    radius: f32,
    rgba: [f32; 4],
) {
    let pad = radius + 1.5;
    let min_x = (cx - pad).floor().max(0.0) as i32;
    let max_x = (cx + pad).ceil().min((w - 1) as f32) as i32;
    let min_y = (cy - pad).floor().max(0.0) as i32;
    let max_y = (cy + pad).ceil().min((h - 1) as f32) as i32;
    for py in min_y..=max_y {
        let fy = py as f32 + 0.5;
        for px in min_x..=max_x {
            let fx = px as f32 + 0.5;
            let dist = (fx - cx).hypot(fy - cy);
            let cov = (radius + 0.7 - dist).clamp(0.0, 1.0);
            if cov > 0.0 {
                blend_px(buf, w, h, px, py, rgba[0], rgba[1], rgba[2], rgba[3] * cov);
            }
        }
    }
}

struct PlotCache<K> {
    key: K,
    pixels: Pixels,
    scratch: Vec<u8>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct CrossSectionCacheKey {
    w: u32,
    h: u32,
    dark: bool,
    reduce_transparency: bool,
    profile: SurfaceProfile,
    bezel_bits: u32,
    thick_bits: u32,
    ior_bits: u32,
    lip_mix_bits: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct OscilloscopeCacheKey {
    w: u32,
    h: u32,
    dark: bool,
    reduce_transparency: bool,
    specimen: LabSpecimenKind,
    sample_len: usize,
    front_time_bits: u32,
    back_time_bits: u32,
    back_pos_bits: u32,
    back_active_bits: u32,
    back_target_bits: u32,
}

static CROSS_SECTION_CACHE: Mutex<Option<PlotCache<CrossSectionCacheKey>>> = Mutex::new(None);
static OSCILLOSCOPE_CACHE: Mutex<Option<PlotCache<OscilloscopeCacheKey>>> = Mutex::new(None);

fn cached_plot<K: Eq>(
    slot: &Mutex<Option<PlotCache<K>>>,
    key: K,
    w: u32,
    h: u32,
    draw: impl FnOnce(&mut [u8]),
) -> Pixels {
    let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(entry) = guard.as_ref()
        && entry.key == key
    {
        return entry.pixels.clone();
    }
    let byte_len = (w as usize) * (h as usize) * 4;
    let (pixels, mut buf) = match guard.take() {
        Some(entry) => (entry.pixels, entry.scratch),
        None => (Pixels::new(), Vec::new()),
    };
    buf.resize(byte_len, 0);
    draw(&mut buf);
    let recycled = pixels.replace(w, h, buf);
    *guard = Some(PlotCache {
        key,
        pixels: pixels.clone(),
        scratch: recycled,
    });
    pixels
}

fn clear_plot_cache_slot<K>(slot: &Mutex<Option<PlotCache<K>>>) {
    if let Ok(mut guard) = slot.lock()
        && let Some(entry) = guard.take()
    {
        entry.pixels.set(0, 0, Vec::new());
    }
}

/// Releases cached 2D raytracer and oscilloscope pixel buffers when leaving Optical Lab.
pub fn clear_plot_caches() {
    clear_plot_cache_slot(&CROSS_SECTION_CACHE);
    clear_plot_cache_slot(&OSCILLOSCOPE_CACHE);
}

/// Renders the exact 2D Lens Cross-Section `Z(x)` + 17-Ray Snell Raytracer diagram (`Pixels`).
pub(super) fn render_cross_section_pixels(state: &StudioState, w: u32, h: u32) -> Pixels {
    let opt = &state.lab_spec.optical;
    let key = CrossSectionCacheKey {
        w,
        h,
        dark: state.theme.dark,
        reduce_transparency: state.theme.reduce_transparency,
        profile: opt.profile,
        bezel_bits: opt.bezel_width_px.to_bits(),
        thick_bits: opt.glass_thickness_px.to_bits(),
        ior_bits: opt.ior.to_bits(),
        lip_mix_bits: opt.lip_mix.to_bits(),
    };
    cached_plot(&CROSS_SECTION_CACHE, key, w, h, |buf| {
        draw_cross_section_rgba(state, w, h, buf);
    })
}

fn draw_cross_section_rgba(state: &StudioState, w: u32, h: u32, buf: &mut [u8]) {
    let dark = state.theme.dark;
    let bg = if state.theme.reduce_transparency {
        if dark { [16u8, 18, 24] } else { [244u8, 246, 250] }
    } else if dark {
        [14u8, 17, 26]
    } else {
        [242u8, 245, 251]
    };

    for px in buf.as_chunks_mut::<4>().0 {
        px[0] = bg[0];
        px[1] = bg[1];
        px[2] = bg[2];
        px[3] = 255;
    }

    let grid_c = if dark {
        [255.0, 255.0, 255.0, 0.06]
    } else {
        [18.0, 24.0, 36.0, 0.07]
    };
    let wf = w as f32;
    let hf = h as f32;
    for i in 1..8 {
        let gx = wf * (i as f32 / 8.0);
        draw_aa_segment(buf, w, h, gx, 0.0, gx, hf, 1.0, grid_c);
    }
    for j in 1..6 {
        let gy = hf * (j as f32 / 6.0);
        draw_aa_segment(buf, w, h, 0.0, gy, wf, gy, 1.0, grid_c);
    }

    // Half-width chosen proportional to bezel so both Lip outer-cyan & inner-amber zones read clearly
    let opt = &state.lab_spec.optical;
    let hw_model = (opt.bezel_width_px * 1.45).clamp(24.0, 72.0);
    let trace = trace_cross_section_17_rays(opt, hw_model);

    let pad_x = wf * 0.09;
    let base_y = hf * 0.84;
    let top_y = hf * 0.24;
    let sky_y = hf * 0.05;
    let span_x = wf - pad_x * 2.0;
    let span_z = (base_y - top_y).max(40.0);
    let max_z = trace.max_height.max(12.0);

    let map_x = |x: f32| -> f32 { pad_x + ((x + trace.half_width) / (2.0 * trace.half_width)) * span_x };
    let map_z = |z: f32| -> f32 { base_y - (z / max_z) * span_z };

    // Soft glass body interior fill under Z(x)
    let fill_col = if dark {
        [72.0, 178.0, 255.0, 0.14]
    } else {
        [0.0, 122.0, 255.0, 0.12]
    };
    for col_x in (pad_x as i32)..=((wf - pad_x) as i32) {
        let u_x = ((col_x as f32 - pad_x) / span_x).clamp(0.0, 1.0);
        let idx_f = u_x * (trace.curve.len() - 1) as f32;
        let i0 = (idx_f.floor() as usize).min(trace.curve.len() - 1);
        let i1 = (i0 + 1).min(trace.curve.len() - 1);
        let frac = idx_f - i0 as f32;
        let z_val = trace.curve[i0][1] * (1.0 - frac) + trace.curve[i1][1] * frac;
        let y_top = map_z(z_val).round() as i32;
        let y_bot = base_y.round() as i32;
        for py in y_top.max(0)..=y_bot.min(h as i32 - 1) {
            blend_px(
                buf,
                w,
                h,
                col_x,
                py,
                fill_col[0],
                fill_col[1],
                fill_col[2],
                fill_col[3],
            );
        }
    }

    // Backdrop plane baseline z = 0
    let base_line_c = if dark {
        [235.0, 240.0, 250.0, 0.52]
    } else {
        [30.0, 36.0, 48.0, 0.50]
    };
    draw_aa_segment(buf, w, h, 14.0, base_y, wf - 14.0, base_y, 2.2, base_line_c);

    // 17 vertical parallel incident rays + exact Snell refracted interior paths
    let inc_c = if dark {
        [220.0, 232.0, 255.0, 0.28]
    } else {
        [52.0, 64.0, 88.0, 0.26]
    };
    for ray in trace.rays {
        let ex = map_x(ray.entry_x);
        let ey = map_z(ray.entry_z);
        let ox = map_x(ray.exit_x).clamp(10.0, wf - 10.0);

        // Incident vertical ray from top to upper surface
        draw_aa_segment(buf, w, h, ex, sky_y, ex, ey, 1.5, inc_c);

        // Refracted ray inside glass (color-coded: cyan converging / amber diverging / silver flat)
        let ray_c = match ray.kind {
            RayConvergence::Converging => {
                if dark {
                    [56.0, 224.0, 255.0, 0.94]
                } else {
                    [0.0, 148.0, 218.0, 0.92]
                }
            }
            RayConvergence::Diverging => {
                if dark {
                    [255.0, 168.0, 48.0, 0.95]
                } else {
                    [218.0, 114.0, 10.0, 0.94]
                }
            }
            RayConvergence::Neutral => {
                if dark {
                    [172.0, 186.0, 206.0, 0.72]
                } else {
                    [96.0, 108.0, 128.0, 0.72]
                }
            }
        };
        draw_aa_segment(buf, w, h, ex, ey, ox, base_y, 2.2, ray_c);
        draw_aa_disc(buf, w, h, ex, ey, 2.6, ray_c);
        draw_aa_disc(buf, w, h, ox, base_y, 3.4, ray_c);
    }

    // Crisp upper glass surface profile Z(x) curve on top
    let curve_c = if dark {
        [228.0, 244.0, 255.0, 0.96]
    } else {
        [18.0, 48.0, 96.0, 0.94]
    };
    for seg in trace.curve.windows(2) {
        draw_aa_segment(
            buf,
            w,
            h,
            map_x(seg[0][0]),
            map_z(seg[0][1]),
            map_x(seg[1][0]),
            map_z(seg[1][1]),
            3.0,
            curve_c,
        );
    }
}

/// Renders the `120Hz` rolling `2.5s` Dual-Spring Oscilloscope (`pos` cyan, `active` emerald,
/// `target` dashed grey) as crisp anti-aliased `Pixels`.
pub(super) fn render_oscilloscope_pixels(state: &StudioState, w: u32, h: u32) -> Pixels {
    let samples = &state.lab_osc.samples;
    let front_time_bits = samples.front().map_or(0, |s| s.time_s.to_bits());
    let (back_time_bits, back_pos_bits, back_active_bits, back_target_bits) =
        samples.back().map_or((0, 0, 0, 0), |s| {
            (
                s.time_s.to_bits(),
                s.pos.to_bits(),
                s.active.to_bits(),
                s.target.to_bits(),
            )
        });
    let key = OscilloscopeCacheKey {
        w,
        h,
        dark: state.theme.dark,
        reduce_transparency: state.theme.reduce_transparency,
        specimen: state.lab_specimen,
        sample_len: samples.len(),
        front_time_bits,
        back_time_bits,
        back_pos_bits,
        back_active_bits,
        back_target_bits,
    };
    cached_plot(&OSCILLOSCOPE_CACHE, key, w, h, |buf| {
        draw_oscilloscope_rgba(state, w, h, buf);
    })
}

fn draw_oscilloscope_rgba(state: &StudioState, w: u32, h: u32, buf: &mut [u8]) {
    let dark = state.theme.dark;
    let bg = if state.theme.reduce_transparency {
        if dark { [16u8, 18, 24] } else { [244u8, 246, 250] }
    } else if dark {
        [14u8, 17, 26]
    } else {
        [242u8, 245, 251]
    };

    for px in buf.as_chunks_mut::<4>().0 {
        px[0] = bg[0];
        px[1] = bg[1];
        px[2] = bg[2];
        px[3] = 255;
    }

    let wf = w as f32;
    let hf = h as f32;
    let pad_l = 18.0_f32;
    let pad_r = 16.0_f32;
    let pad_t = 22.0_f32;
    let pad_b = 22.0_f32;
    let plot_w = (wf - pad_l - pad_r).max(20.0);
    let plot_h = (hf - pad_t - pad_b).max(20.0);

    // Value range adapts cleanly for CenterSlider (`[-1.2..1.2]`), Segmented (`[-0.25..2.25]`),
    // and FreeLens jelly strain (`[0.70..1.32]`) vs Switch/Slider (`[-0.18..1.22]`).
    let (v_min, v_max) = match state.lab_specimen {
        LabSpecimenKind::CenterSlider => (-1.25_f32, 1.25_f32),
        LabSpecimenKind::Segmented => (-0.25_f32, 2.25_f32),
        LabSpecimenKind::FreeLens => (0.70_f32, 1.32_f32),
        _ => (-0.18_f32, 1.22_f32),
    };
    let map_y = |v: f32| -> f32 {
        let u = ((v - v_min) / (v_max - v_min)).clamp(0.0, 1.0);
        pad_t + (1.0 - u) * plot_h
    };

    let grid_c = if dark {
        [255.0, 255.0, 255.0, 0.07]
    } else {
        [18.0, 24.0, 36.0, 0.08]
    };
    // 5 vertical time divisions (0.5s each across 2.5s window)
    for i in 0..=5 {
        let gx = pad_l + (i as f32 / 5.0) * plot_w;
        draw_aa_segment(buf, w, h, gx, pad_t, gx, pad_t + plot_h, 1.0, grid_c);
    }
    // Reference horizontal lines
    let ref_vals: &[f32] = if state.lab_specimen == LabSpecimenKind::FreeLens {
        &[0.85, 1.0, 1.15]
    } else {
        &[0.0, 0.5, 1.0]
    };
    let strong_ref = if state.lab_specimen == LabSpecimenKind::FreeLens {
        1.0
    } else {
        0.0
    };
    for &ref_v in ref_vals {
        let gy = map_y(ref_v);
        let c = if (ref_v - strong_ref).abs() < 0.01 || (ref_v - 1.0).abs() < 0.01 {
            if dark {
                [255.0, 255.0, 255.0, 0.16]
            } else {
                [18.0, 24.0, 36.0, 0.18]
            }
        } else {
            grid_c
        };
        draw_aa_segment(buf, w, h, pad_l, gy, pad_l + plot_w, gy, 1.2, c);
    }

    let samples = &state.lab_osc.samples;
    if samples.len() >= 2 {
        let t_first = samples.front().map_or(0.0, |s| s.time_s);
        let t_last = samples.back().map_or(0.0, |s| s.time_s);
        // Auto-fit window during early transient capture (0.45s..2.5s) then roll at fixed 2.5s
        // so short Auto Flick captures (`t=350ms`) spread cleanly across the oscilloscope grid.
        let t_span = (t_last - t_first).clamp(0.42, 2.5);
        let t_start = if t_last - t_first >= 2.5 {
            t_last - 2.5
        } else {
            t_first
        };
        let map_x = |t: f32| -> f32 { pad_l + ((t - t_start) / t_span).clamp(0.0, 1.0) * plot_w };

        let target_c = if dark {
            [188.0, 198.0, 214.0, 0.65]
        } else {
            [88.0, 96.0, 114.0, 0.62]
        };
        let active_c = if dark {
            [48.0, 218.0, 130.0, 0.88]
        } else {
            [20.0, 158.0, 84.0, 0.88]
        };
        let pos_c = if dark {
            [52.0, 208.0, 255.0, 0.98]
        } else {
            [0.0, 132.0, 224.0, 0.96]
        };

        for idx in 1..samples.len() {
            let a = samples[idx - 1];
            let b = samples[idx];
            let x0 = map_x(a.time_s);
            let x1 = map_x(b.time_s);

            draw_aa_dashed_segment(
                buf,
                w,
                h,
                x0,
                map_y(a.target),
                x1,
                map_y(b.target),
                1.6,
                5.0,
                target_c,
            );
            draw_aa_segment(
                buf,
                w,
                h,
                x0,
                map_y(a.active),
                x1,
                map_y(b.active),
                2.2,
                active_c,
            );
            draw_aa_segment(
                buf,
                w,
                h,
                x0,
                map_y(a.pos),
                x1,
                map_y(b.pos),
                3.0,
                pos_c,
            );
        }

        if let Some(last) = samples.back() {
            let lx = map_x(last.time_s);
            draw_aa_disc(buf, w, h, lx, map_y(last.active), 3.8, active_c);
            draw_aa_disc(buf, w, h, lx, map_y(last.pos), 4.6, pos_c);
        }
    }
}

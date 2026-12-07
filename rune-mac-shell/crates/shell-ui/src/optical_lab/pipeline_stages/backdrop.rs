use std::sync::Mutex;

use macos_kit::MacTheme;
use macos_kit::tokens::typography::{MACOS_KIT_FONT_MONO, MACOS_KIT_FONT_SANS, MacTextRole, MacTypography};
use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};
use rune::{Cx, El, Env, Runtime, col, el, row, text};

use super::super::spec::{LabBackdropKind, LabSpecimenKind, PopoverArrowSide};
use super::geometry::resolve_specimen_geometry;
use super::{LAB_STAGE_DIP, LabRenderRequest, palette};

struct TypographyBackdropState {
    dark: bool,
    segmented_labels: bool,
}

fn typography_backdrop_view(s: &TypographyBackdropState, _: &mut Cx<TypographyBackdropState>) -> El {
    let theme = MacTheme::light().with_dark(s.dark);
    let bg = palette::typo_bg(s.dark);
    let fg_pri = palette::typo_fg_primary(s.dark);
    let fg_sec = palette::typo_fg_secondary(s.dark);
    let accent = palette::typo_accent(s.dark);

    if s.segmented_labels {
        let mut root = el().size(LAB_STAGE_DIP as f32, LAB_STAGE_DIP as f32);
        let trough_w = 270.0_f32;
        let trough_h = 40.0_f32;
        let x0 = (LAB_STAGE_DIP as f32 - trough_w) * 0.5;
        let y0 = (LAB_STAGE_DIP as f32 - trough_h) * 0.5;
        let trough_bg = palette::typo_trough_bg(s.dark);
        let div_c = palette::typo_divider(s.dark);
        let labels = ["Compact", "Standard", "Liquid"];
        let mut items = row()
            .absolute(x0, y0)
            .size(trough_w, trough_h)
            .radius(trough_h * 0.5)
            .fill(trough_bg)
            .center_y();
        for (i, lbl) in labels.iter().enumerate() {
            if i > 0 {
                items = items.child(el().size(1.0, 18.0).fill(div_c));
            }
            items = items.child(
                el().grow(1.0).h_full().center().child(
                    text(*lbl)
                        .font(MacTypography::single_line(MacTextRole::Body, true))
                        .color(fg_pri),
                ),
            );
        }
        root = root.child(items);
        let _ = theme;
        return root;
    }

    col()
        .size(LAB_STAGE_DIP as f32, LAB_STAGE_DIP as f32)
        .fill(bg)
        .padding(16.0)
        .gap(7.0)
        .child(
            text("Apple Liquid Glass · macOS 27 Tahoe")
                .font(MacTypography::single_line(MacTextRole::Headline, true))
                .color(accent),
        )
        .child(
            text("物理 Snell-Descartes 折射与柯西 RGB 色散检验段落：清晰锐利的中心读数与平滑曲率倒角折射弯曲，严格遵循 G2 超椭圆连续导数与零双取反符号法则。")
                .font(MacTypography::style(MacTextRole::Callout, false))
                .color(fg_pri)
                .wrap(),
        )
        .child(
            text("Refraction bends background glyphs radially across the curved meniscus while keeping the flat interior crisp and legible. IOR 1.50 · Dispersion 0.08 · Lip Bezel.")
                .font(MacTypography::style(MacTextRole::Subheadline, false))
                .color(fg_sec)
                .wrap(),
        )
        .child(
            text("0123456789 · AaBbCcDdEeFfGg · 液态玻璃光学实验室 · 亚像素抗锯齿与色散边校验文本行")
                .font(MacTypography::style(MacTextRole::Footnote, true))
                .color(fg_pri)
                .wrap(),
        )
        .child(
            text("ConvexSquircle z(u) = (1 - (1-u)^4)^(1/4)  |  Lip z_lip = z_sq * (1 - 0.40 * mix * s(u))")
                .font(MacTypography::style(MacTextRole::Caption1, false))
                .color(accent)
                .wrap(),
        )
        .child(
            text("窗口顶栏与浮层材质遵循 Apple HIG 清晰度层级：内容底层清晰可读，边缘高光采样环境饱和色彩而非死白边框，减弱透明度下自动退化为高对比实心哑光面。")
                .font(MacTypography::style(MacTextRole::Footnote, false))
                .color(fg_sec)
                .wrap(),
        )
}

type BackdropRgbaCache = Mutex<Vec<(bool, u32, Vec<u8>)>>;
static TYPO_CACHE: BackdropRgbaCache = Mutex::new(Vec::new());
static SEG_CACHE: BackdropRgbaCache = Mutex::new(Vec::new());

pub(super) fn clear_cpu_backdrop_caches(shrink: bool) {
    if let Ok(mut typo) = TYPO_CACHE.lock() {
        typo.clear();
        if shrink {
            typo.shrink_to_fit();
        }
    }
    if let Ok(mut seg) = SEG_CACHE.lock() {
        seg.clear();
        if shrink {
            seg.shrink_to_fit();
        }
    }
}

fn render_rune_offscreen_rgba(dark: bool, scale: u32, segmented_labels: bool) -> Option<Vec<u8>> {
    let cache = if segmented_labels {
        &SEG_CACHE
    } else {
        &TYPO_CACHE
    };
    if let Ok(guard) = cache.lock()
        && let Some((_, _, existing)) = guard.iter().find(|(d, s, _)| *d == dark && *s == scale)
    {
        return Some(existing.clone());
    }
    let gpu = Gpu::test_headless()?;
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let pw = LAB_STAGE_DIP * scale;
    let ph = LAB_STAGE_DIP * scale;
    let mut rt = Runtime::new(
        TypographyBackdropState {
            dark,
            segmented_labels,
        },
        typography_backdrop_view,
        (LAB_STAGE_DIP as f32, LAB_STAGE_DIP as f32),
        Env::new(dark, scale as f32),
    );
    rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
    if segmented_labels {
        rt.set_transparent(true);
    }
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    let target = Offscreen::new(&gpu.device, pw, ph);
    macos_optical::render_runtime_to_offscreen(
        &mut renderer,
        &gpu.device,
        &gpu.queue,
        &target,
        &mut rt,
    );
    let rgba = target.read(&gpu.device);
    if let Ok(mut guard) = cache.lock() {
        while guard.len() >= 2 {
            guard.remove(0);
        }
        guard.push((dark, scale, rgba.clone()));
    }
    Some(rgba)
}

#[inline]
fn blend_over_px(dst: &mut [u8], r: f32, g: f32, b: f32, a: f32) {
    let a = a.clamp(0.0, 1.0);
    if a <= 1e-4 {
        return;
    }
    dst[0] = (f32::from(dst[0]) * (1.0 - a) + r * a)
        .round()
        .clamp(0.0, 255.0) as u8;
    dst[1] = (f32::from(dst[1]) * (1.0 - a) + g * a)
        .round()
        .clamp(0.0, 255.0) as u8;
    dst[2] = (f32::from(dst[2]) * (1.0 - a) + b * a)
        .round()
        .clamp(0.0, 255.0) as u8;
    dst[3] = 255;
}

#[inline]
pub(super) fn sd_pill_cpu(px: f32, py: f32, cx: f32, cy: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let qx = (px - cx).abs() - hw + r;
    let qy = (py - cy).abs() - hh + r;
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

#[allow(clippy::too_many_arguments)]
fn draw_pill_rgba(
    buf: &mut [u8],
    w: u32,
    h: u32,
    cx: f32,
    cy: f32,
    half_w: f32,
    half_h: f32,
    r: f32,
    rgba: [f32; 4],
) {
    let x0 = ((cx - half_w - 2.0).floor().max(0.0) as u32).min(w);
    let x1 = ((cx + half_w + 2.0).ceil().max(0.0) as u32).min(w);
    let y0 = ((cy - half_h - 2.0).floor().max(0.0) as u32).min(h);
    let y1 = ((cy + half_h + 2.0).ceil().max(0.0) as u32).min(h);
    let rr = r.min(half_w.min(half_h));
    for py in y0..y1 {
        let fy = py as f32 + 0.5;
        for px in x0..x1 {
            let fx = px as f32 + 0.5;
            let d = sd_pill_cpu(fx, fy, cx, cy, half_w, half_h, rr);
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if cov > 0.0 {
                let idx = ((py * w + px) * 4) as usize;
                blend_over_px(
                    &mut buf[idx..idx + 4],
                    rgba[0],
                    rgba[1],
                    rgba[2],
                    rgba[3] * cov,
                );
            }
        }
    }
}

/// Renders Pass 1A (`stage_backdrop_sharp_tex`): optical test backdrop + specimen non-glass base
/// layers ONLY (never paints the active glass lens/knob in Pass 1!).
pub fn build_pass1_backdrop_rgba(req: &LabRenderRequest) -> Vec<u8> {
    let s = req.scale.max(1);
    let w = LAB_STAGE_DIP * s;
    let h = LAB_STAGE_DIP * s;
    let sf = s as f32;
    let mut buf = vec![0u8; (w * h * 4) as usize];

    match req.backdrop {
        LabBackdropKind::BilingualTypography => {
            if let Some(typo) = render_rune_offscreen_rgba(req.dark_mode, s, false)
                && typo.len() == buf.len()
            {
                buf = typo;
            }
        }
        LabBackdropKind::DiagonalStripesRuler => {
            paint_diagonal_stripes_ruler(&mut buf, w, h, s, sf, req.dark_mode);
        }
        LabBackdropKind::TahoeWallpaper => {
            paint_tahoe_wallpaper(&mut buf, w, h, req.dark_mode);
        }
        LabBackdropKind::FineCheckerboard => {
            paint_fine_checkerboard(&mut buf, w, h, s, req.dark_mode);
        }
        LabBackdropKind::SplitLightDark => {
            paint_split_light_dark(&mut buf, w, h);
        }
    }

    paint_pass1_specimen_base(req, &mut buf, w, h, s, sf);
    buf
}

fn paint_diagonal_stripes_ruler(
    buf: &mut [u8],
    w: u32,
    h: u32,
    s: u32,
    sf: f32,
    dark_mode: bool,
) {
    let palette: [[f32; 3]; 5] = [
        [0.0, 136.0, 255.0],
        [255.0, 55.0, 95.0],
        [48.0, 209.0, 88.0],
        [255.0, 159.0, 10.0],
        [191.0, 90.0, 242.0],
    ];
    let mid_y = h / 2;
    for py in 0..h {
        let dy_dip = py as f32 / sf;
        for px in 0..w {
            let dx_dip = px as f32 / sf;
            let idx = ((py * w + px) * 4) as usize;
            let chk = (((dx_dip / 10.0) as u32) ^ ((dy_dip / 10.0) as u32)) & 1;
            let (mut r, mut g, mut b) = if dark_mode {
                if chk == 0 {
                    (18.0, 20.0, 28.0)
                } else {
                    (25.0, 28.0, 38.0)
                }
            } else if chk == 0 {
                (246.0, 247.0, 250.0)
            } else {
                (233.0, 236.0, 244.0)
            };

            // 45° high-contrast diagonal stripes (period 28 DIP, width 9 DIP)
            let diag = ((dx_dip + dy_dip) as u32) % 28;
            if diag < 9 {
                let band = (((dx_dip + dy_dip) as u32) / 28) as usize % palette.len();
                let [cr, cg, cb] = palette[band];
                let mw = if dark_mode { 0.72 } else { 0.64 };
                r = r * (1.0 - mw) + cr * mw;
                g = g * (1.0 - mw) + cg * mw;
                b = b * (1.0 - mw) + cb * mw;
            }

            // Horizontal millimeter ruler passing through exact vertical center
            let dist_mid = (py as i32 - mid_y as i32).abs();
            let tick_x = (dx_dip.round() as i32) % 10 == 0;
            let major_x = (dx_dip.round() as i32) % 50 == 0;
            let on_ruler_line = dist_mid == 0;
            let on_minor_tick = tick_x && dist_mid <= (4 * s as i32);
            let on_major_tick = major_x && dist_mid <= (10 * s as i32);
            let on_guide = (dist_mid as f32 - 36.0 * sf).abs() < 0.75 * sf;
            if on_ruler_line || on_minor_tick || on_major_tick || on_guide {
                let target = if dark_mode { 250.0 } else { 18.0 };
                let lw = if on_ruler_line || on_major_tick {
                    0.90
                } else if on_minor_tick {
                    0.62
                } else {
                    0.38
                };
                r = r * (1.0 - lw) + target * lw;
                g = g * (1.0 - lw) + target * lw;
                b = b * (1.0 - lw) + target * lw;
            }

            buf[idx] = r.round().clamp(0.0, 255.0) as u8;
            buf[idx + 1] = g.round().clamp(0.0, 255.0) as u8;
            buf[idx + 2] = b.round().clamp(0.0, 255.0) as u8;
            buf[idx + 3] = 255;
        }
    }
}

fn paint_tahoe_wallpaper(buf: &mut [u8], w: u32, h: u32, dark_mode: bool) {
    for py in 0..h {
        let ny = py as f32 / h as f32;
        for px in 0..w {
            let nx = px as f32 / w as f32;
            let idx = ((py * w + px) * 4) as usize;
            let (mut r, mut g, mut b) = if dark_mode {
                (
                    14.0 + 36.0 * ny + 26.0 * (1.0 - nx),
                    24.0 + 30.0 * (1.0 - ny) + 22.0 * nx,
                    62.0 + 48.0 * (nx * (1.0 - ny)),
                )
            } else {
                (
                    184.0 + 62.0 * ny,
                    218.0 + 24.0 * (1.0 - nx),
                    248.0 - 16.0 * ny,
                )
            };
            // Three vivid aurora blobs for unmistakable color refraction
            let blobs: [([f32; 2], [f32; 3], f32); 3] = [
                ([0.24, 0.28], [0.0, 146.0, 255.0], 0.42),
                ([0.78, 0.34], [255.0, 74.0, 132.0], 0.38),
                ([0.52, 0.78], [48.0, 214.0, 168.0], 0.44),
            ];
            for (pos, col, rad) in blobs {
                let d = ((nx - pos[0]).powi(2) + (ny - pos[1]).powi(2)).sqrt();
                let w_b = (1.0 - (d / rad).clamp(0.0, 1.0)).powi(2)
                    * if dark_mode { 0.72 } else { 0.45 };
                r = r * (1.0 - w_b) + col[0] * w_b;
                g = g * (1.0 - w_b) + col[1] * w_b;
                b = b * (1.0 - w_b) + col[2] * w_b;
            }
            buf[idx] = r.round().clamp(0.0, 255.0) as u8;
            buf[idx + 1] = g.round().clamp(0.0, 255.0) as u8;
            buf[idx + 2] = b.round().clamp(0.0, 255.0) as u8;
            buf[idx + 3] = 255;
        }
    }
}

fn paint_fine_checkerboard(buf: &mut [u8], w: u32, h: u32, s: u32, dark_mode: bool) {
    let cell = (8 * s).max(1);
    for py in 0..h {
        for px in 0..w {
            let idx = ((py * w + px) * 4) as usize;
            let even = ((px / cell) ^ (py / cell)) & 1 == 0;
            let v = if dark_mode {
                if even { 32u8 } else { 196u8 }
            } else if even {
                246u8
            } else {
                52u8
            };
            buf[idx] = v;
            buf[idx + 1] = v;
            buf[idx + 2] = v;
            buf[idx + 3] = 255;
        }
    }
}

fn paint_split_light_dark(buf: &mut [u8], w: u32, h: u32) {
    let split_x = w / 2;
    for py in 0..h {
        for px in 0..w {
            let idx = ((py * w + px) * 4) as usize;
            let (r, g, b) = if px < split_x {
                (248u8, 247u8, 244u8)
            } else {
                (24u8, 26u8, 32u8)
            };
            buf[idx] = r;
            buf[idx + 1] = g;
            buf[idx + 2] = b;
            buf[idx + 3] = 255;
        }
    }
}

/// Draw Pass-1 non-glass base layers ONLY (Switch track, Slider track+fill+ticks, Segmented
/// trough+labels, Popover anchor). Never draw the active knob or glass shell in Pass 1!
fn paint_pass1_specimen_base(
    req: &LabRenderRequest,
    buf: &mut [u8],
    w: u32,
    h: u32,
    s: u32,
    sf: f32,
) {
    let cx = (w as f32) * 0.5;
    let cy = (h as f32) * 0.5;
    let accent = if req.dark_mode {
        [0.0, 145.0, 255.0]
    } else {
        [0.0, 136.0, 255.0]
    };

    match req.specimen {
        LabSpecimenKind::Switch => {
            let t = req.position.clamp(0.0, 1.0);
            let off_rgb = if req.dark_mode {
                [76.0, 78.0, 84.0]
            } else {
                [198.0, 200.0, 206.0]
            };
            let track_rgba = [
                off_rgb[0] + (accent[0] - off_rgb[0]) * t,
                off_rgb[1] + (accent[1] - off_rgb[1]) * t,
                off_rgb[2] + (accent[2] - off_rgb[2]) * t,
                0.96,
            ];
            draw_pill_rgba(buf, w, h, cx, cy, 64.0 * sf, 29.0 * sf, 29.0 * sf, track_rgba);
        }
        LabSpecimenKind::Slider | LabSpecimenKind::CenterSlider => {
            paint_pass1_slider_base(req, buf, w, h, sf, cx, cy, accent);
        }
        LabSpecimenKind::Segmented => {
            if let Some(seg) = render_rune_offscreen_rgba(req.dark_mode, s, true)
                && seg.len() == buf.len()
            {
                for px in 0..(w * h) as usize {
                    let idx = px * 4;
                    let a = f32::from(seg[idx + 3]) / 255.0;
                    if a > 0.002 {
                        let r = (f32::from(seg[idx]) / a).min(255.0);
                        let g = (f32::from(seg[idx + 1]) / a).min(255.0);
                        let b = (f32::from(seg[idx + 2]) / a).min(255.0);
                        blend_over_px(&mut buf[idx..idx + 4], r, g, b, a);
                    }
                }
            }
        }
        LabSpecimenKind::Popover12Way => {
            // Subtle anchor target indicator behind the arrow tip
            let geom = resolve_specimen_geometry(req);
            let tip_off = match req.popover_side {
                PopoverArrowSide::Top => [geom.arrow_offset_dip, -(geom.lens_half[1] + 18.0)],
                PopoverArrowSide::Bottom => [geom.arrow_offset_dip, geom.lens_half[1] + 18.0],
                PopoverArrowSide::Left => [-(geom.lens_half[0] + 18.0), geom.arrow_offset_dip],
                PopoverArrowSide::Right => [geom.lens_half[0] + 18.0, geom.arrow_offset_dip],
                PopoverArrowSide::None => [0.0, 0.0],
            };
            if req.popover_side != PopoverArrowSide::None {
                draw_pill_rgba(
                    buf,
                    w,
                    h,
                    (geom.lens_center[0] + tip_off[0]) * sf,
                    (geom.lens_center[1] + tip_off[1]) * sf,
                    4.0 * sf,
                    4.0 * sf,
                    4.0 * sf,
                    [accent[0], accent[1], accent[2], 0.95],
                );
            }
        }
        LabSpecimenKind::SearchField
        | LabSpecimenKind::TextField
        | LabSpecimenKind::GlassButton
        | LabSpecimenKind::FloatingBar
        | LabSpecimenKind::FreeLens => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_pass1_slider_base(
    req: &LabRenderRequest,
    buf: &mut [u8],
    w: u32,
    h: u32,
    sf: f32,
    cx: f32,
    cy: f32,
    accent: [f32; 3],
) {
    let track_w = 244.0 * sf;
    let track_h = 8.0 * sf;
    let track_bg = if req.dark_mode {
        [255.0, 255.0, 255.0, 0.22]
    } else {
        [0.0, 0.0, 0.0, 0.16]
    };
    draw_pill_rgba(
        buf,
        w,
        h,
        cx,
        cy,
        track_w * 0.5,
        track_h * 0.5,
        track_h * 0.5,
        track_bg,
    );

    let left_x = cx - track_w * 0.5;
    if req.specimen == LabSpecimenKind::CenterSlider {
        let u = (req.position * 0.5 + 0.5).clamp(0.0, 1.0);
        let kx = left_x + u * track_w;
        let x_min = cx.min(kx);
        let x_max = cx.max(kx);
        let fill_w = (x_max - x_min).max(track_h);
        draw_pill_rgba(
            buf,
            w,
            h,
            (x_min + x_max) * 0.5,
            cy,
            fill_w * 0.5,
            track_h * 0.5,
            track_h * 0.5,
            [accent[0], accent[1], accent[2], 1.0],
        );
        // Crisp center-biased tick marks (9 ticks along track)
        let tick_col = if req.dark_mode {
            [235.0, 240.0, 248.0, 0.72]
        } else {
            [30.0, 36.0, 48.0, 0.56]
        };
        for ti in 0..9 {
            let tx = left_x + (ti as f32 / 8.0) * track_w;
            let th = if ti == 4 { 11.0 * sf } else { 6.0 * sf };
            draw_pill_rgba(
                buf,
                w,
                h,
                tx,
                cy + 14.0 * sf,
                1.5 * sf,
                th * 0.5,
                1.5 * sf,
                tick_col,
            );
        }
    } else {
        let u = req.position.clamp(0.0, 1.0);
        let fill_w = (u * track_w).max(track_h);
        draw_pill_rgba(
            buf,
            w,
            h,
            left_x + fill_w * 0.5,
            cy,
            fill_w * 0.5,
            track_h * 0.5,
            track_h * 0.5,
            [accent[0], accent[1], accent[2], 1.0],
        );
    }
}

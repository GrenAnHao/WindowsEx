//! Independent 2-Pass offscreen `wgpu` optical pipeline (`Pass 1A` sharp backdrop + base track ->
//! `Pass 1B` separable GPU Gaussian blur -> `Pass 2` 3D Snell Liquid Glass composite + 5 shader
//! debug views -> `Pass 3` true `wgpu::FilterMode::Nearest` 4x Texel Loupe) housed cleanly in
//! `crates/shell-ui` with ZERO modifications to `vendor/rune`.

use std::sync::Mutex;

use macos_kit::tokens::colors::srgb_rgba;
use macos_kit::tokens::typography::{MACOS_KIT_FONT_MONO, MACOS_KIT_FONT_SANS, MacTextRole, MacTypography};
use macos_kit::MacTheme;
use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};
use rune::{Cx, El, Env, Pixels, Runtime, col, el, row, text};

use super::math::{eval_snell_shift_px, popover_safe_arrow_offset};
use super::spec::{
    LabBackdropKind, LabSpecimenKind, LiquidGlassUniforms, OpticalTuning, PopoverArrowAlign,
    PopoverArrowSide, ShaderDebugView, optical_to_uniforms,
};

/// Logical DIP size of the 1x interactive stage (`360×360 DIP`, rendered at `1x` = `360×360 px`
/// or `2x` = `720×720 px` for retina crispness; loupe samples `90×90 px` at true 4x = `360×360 px`).
pub const LAB_STAGE_DIP: u32 = 360;
/// Logical & physical texel resolution of the 4x Nearest Texel Loupe (`360×360 px` showing `90×90 px`).
pub const LAB_LOUPE_PX: u32 = 360;
/// Native source crop width/height sampled by `wgpu::FilterMode::Nearest` into `LAB_LOUPE_PX` (`4.0×`).
pub const LAB_LOUPE_CROP_PX: u32 = 90;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct BlurUniforms {
    texel_step: [f32; 2],
    sigma_px: f32,
    _pad: f32,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct StageAuxUniforms {
    flags: [f32; 4],
    rest_knob: [f32; 4],
    jelly_deform: [f32; 4],
    merge_orb: [f32; 4],
    tint_rgba: [f32; 4],
    vibrancy_and_bezel: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<StageAuxUniforms>() == 96);

/// Number of multi-level Dual-Kawase pyramid mip levels (`1x`, `1/2x`, `1/4x`, `1/8x`, `1/16x`)
/// supporting full-radius Gaussian blurs (`sigma = 0..160 px`) with zero kernel truncation.
const PYRAMID_LEVELS: usize = 5;

#[inline]
fn window_bg_clear_color(dark_mode: bool) -> wgpu::Color {
    if dark_mode {
        wgpu::Color {
            r: 30.0 / 255.0,
            g: 30.0 / 255.0,
            b: 30.0 / 255.0,
            a: 1.0,
        }
    } else {
        wgpu::Color {
            r: 245.0 / 255.0,
            g: 245.0 / 255.0,
            b: 247.0 / 255.0,
            a: 1.0,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct LoupeUniforms {
    crop_min_uv: [f32; 2],
    crop_span_uv: [f32; 2],
    out_size_px: [f32; 2],
    src_crop_px: [f32; 2],
}

/// Parameters describing one frame of the 2-pass offscreen lab renderer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LabRenderRequest {
    pub specimen: LabSpecimenKind,
    pub backdrop: LabBackdropKind,
    pub optical: OpticalTuning,
    pub debug_view: ShaderDebugView,
    pub dark_mode: bool,
    pub reduce_transparency: bool,
    /// Continuous position `t` (Switch/Slider `[0..1]`, CenterSlider `[-1..1]`, Segmented `[0..2]`).
    pub position: f32,
    /// Continuous active lens presence `[0..1]` (locked or driven by `active_spring`).
    pub active_presence: f32,
    /// Dynamic lens expansion multiplier from `PhysicsTuning::lens_expand_scale` (default `1.55`).
    pub lens_expand_scale: f32,
    /// Horizontal velocity stretch factor `[1.0..1.16]`.
    pub velocity_stretch_x: f32,
    /// `FreeLens` center offset `(dx, dy)` in DIP relative to stage center.
    pub free_lens_offset_dip: [f32; 2],
    /// 2D area-preserving jelly deformation `[sx, sy, shear, glare_tilt_rad]`.
    pub jelly_deform: [f32; 4],
    /// Optional companion anchor orb `[cx_dip, cy_dip, radius_dip, merge_k_dip]` for `smin_quad`
    /// liquid bridge merging in `FreeLens`.
    pub merge_orb_dip: Option<[f32; 4]>,
    /// Optional explicit pointer hotspot in stage DIPs for the 4x Loupe (`None` = track lens center).
    pub loupe_focus_dip: Option<[f32; 2]>,
    pub popover_side: PopoverArrowSide,
    pub popover_align: PopoverArrowAlign,
    /// Physical supersample scale (`1` = `360×360` px, `2` = `720×720` px).
    pub scale: u32,
}

impl Default for LabRenderRequest {
    fn default() -> Self {
        Self {
            specimen: LabSpecimenKind::Switch,
            backdrop: LabBackdropKind::DiagonalStripesRuler,
            optical: OpticalTuning::default(),
            debug_view: ShaderDebugView::FinalComposite,
            dark_mode: true,
            reduce_transparency: false,
            position: 1.0,
            active_presence: 1.0,
            lens_expand_scale: 1.55,
            velocity_stretch_x: 1.0,
            free_lens_offset_dip: [0.0, 0.0],
            jelly_deform: [1.0, 1.0, 0.0, 0.0],
            merge_orb_dip: None,
            loupe_focus_dip: None,
            popover_side: PopoverArrowSide::Top,
            popover_align: PopoverArrowAlign::Start,
            scale: 1,
        }
    }
}

/// Complete output of one 2-pass GPU render + 4x Nearest Texel Loupe pass.
#[derive(Clone)]
pub struct LabRenderOutput {
    pub stage_w: u32,
    pub stage_h: u32,
    pub loupe_w: u32,
    pub loupe_h: u32,
    pub stage_rgba: Vec<u8>,
    pub loupe_rgba: Vec<u8>,
    pub stage_pixels: Pixels,
    pub loupe_pixels: Pixels,
    pub crosshair_rgb: [u8; 3],
    pub crosshair_uv_shift_px: [f32; 2],
    pub lens_center_dip: [f32; 2],
}

/// Resolved Pass-1 / Pass-2 geometry in stage DIPs for a specimen.
#[derive(Clone, Copy, Debug)]
pub struct SpecimenGeometryDip {
    pub lens_center: [f32; 2],
    pub lens_half: [f32; 2],
    pub corner_radius: f32,
    /// Optional resting opaque white knob `(cx, cy, hw, hh)` when `active_presence < 1.0`.
    pub rest_knob: Option<[f32; 4]>,
    pub arrow_side: PopoverArrowSide,
    pub arrow_offset_dip: f32,
}

/// Computes exact stage-local DIP geometry for Pass 2 lens/glass & Pass 1 rest knob.
#[allow(clippy::too_many_lines)]
pub fn resolve_specimen_geometry(req: &LabRenderRequest) -> SpecimenGeometryDip {
    let cx = LAB_STAGE_DIP as f32 * 0.5;
    let cy = LAB_STAGE_DIP as f32 * 0.5;
    let sx = req.velocity_stretch_x.clamp(1.0, 1.18);
    let sy = 1.0 / sx.sqrt();
    let p = req.active_presence.clamp(0.0, 1.0);
    let exp_mul = (req.lens_expand_scale / 1.55).clamp(0.75, 1.35);

    match req.specimen {
        LabSpecimenKind::Switch => {
            // Large XL switch track (`128×58 DIP`) centered for crystal inspection.
            let track_w = 128.0_f32;
            let rest_w = 74.0_f32;
            let rest_h = 48.0_f32;
            let clicked_w = (104.0_f32 * exp_mul).clamp(80.0, 136.0);
            let clicked_h = (74.0_f32 * exp_mul).clamp(54.0, 96.0);
            let travel = track_w - rest_w - 10.0;
            let t = req.position;
            let rest_cx = (cx - travel * 0.5) + t * travel;
            let clicked_travel = track_w - clicked_w + 24.0;
            let lens_cx = (cx - clicked_travel * 0.5) + t * clicked_travel;
            let cur_w = (rest_w + (clicked_w - rest_w) * p) * sx;
            let cur_h = (rest_h + (clicked_h - rest_h) * p) * sy;
            SpecimenGeometryDip {
                lens_center: [rest_cx + (lens_cx - rest_cx) * p, cy],
                lens_half: [cur_w * 0.5, cur_h * 0.5],
                corner_radius: cur_h * 0.5,
                rest_knob: Some([rest_cx, cy, rest_w * 0.5, rest_h * 0.5]),
                arrow_side: PopoverArrowSide::None,
                arrow_offset_dip: 0.0,
            }
        }
        LabSpecimenKind::Slider | LabSpecimenKind::CenterSlider => {
            let track_w = 244.0_f32;
            let rest_w = 40.0_f32;
            let rest_h = 28.0_f32;
            let clicked_w = (62.0_f32 * exp_mul).clamp(46.0, 86.0);
            let clicked_h = (44.0_f32 * exp_mul).clamp(32.0, 62.0);
            let u = if req.specimen == LabSpecimenKind::CenterSlider {
                (req.position * 0.5 + 0.5).clamp(-0.12, 1.12)
            } else {
                req.position.clamp(-0.12, 1.12)
            };
            let knob_cx = (cx - track_w * 0.5) + u * track_w;
            let cur_w = (rest_w + (clicked_w - rest_w) * p) * sx;
            let cur_h = (rest_h + (clicked_h - rest_h) * p) * sy;
            SpecimenGeometryDip {
                lens_center: [knob_cx, cy],
                lens_half: [cur_w * 0.5, cur_h * 0.5],
                corner_radius: cur_h * 0.5,
                rest_knob: Some([knob_cx, cy, rest_w * 0.5, rest_h * 0.5]),
                arrow_side: PopoverArrowSide::None,
                arrow_offset_dip: 0.0,
            }
        }
        LabSpecimenKind::Segmented => {
            let track_w = 270.0_f32;
            let seg_w = track_w / 3.0;
            let u = req.position.clamp(-0.15, 2.15);
            let left_x = cx - track_w * 0.5;
            let seg_cx = left_x + seg_w * 0.5 + u * seg_w;
            let rest_w = seg_w - 6.0;
            let rest_h = 34.0_f32;
            let clicked_w = seg_w + 10.0;
            let clicked_h = 46.0_f32;
            let cur_w = (rest_w + (clicked_w - rest_w) * p) * sx;
            let cur_h = (rest_h + (clicked_h - rest_h) * p) * sy;
            SpecimenGeometryDip {
                lens_center: [seg_cx, cy],
                lens_half: [cur_w * 0.5, cur_h * 0.5],
                corner_radius: cur_h * 0.5,
                rest_knob: Some([seg_cx, cy, rest_w * 0.5, rest_h * 0.5]),
                arrow_side: PopoverArrowSide::None,
                arrow_offset_dip: 0.0,
            }
        }
        LabSpecimenKind::SearchField => {
            let swell = 1.0 + 0.03 * p;
            SpecimenGeometryDip {
                lens_center: [cx, cy],
                lens_half: [126.0 * swell * sx, 22.0 * swell * sy],
                corner_radius: 22.0 * swell,
                rest_knob: None,
                arrow_side: PopoverArrowSide::None,
                arrow_offset_dip: 0.0,
            }
        }
        LabSpecimenKind::TextField => {
            let swell = 1.0 + 0.03 * p;
            SpecimenGeometryDip {
                lens_center: [cx, cy],
                lens_half: [124.0 * swell * sx, 21.0 * swell * sy],
                corner_radius: 11.0,
                rest_knob: None,
                arrow_side: PopoverArrowSide::None,
                arrow_offset_dip: 0.0,
            }
        }
        LabSpecimenKind::GlassButton => {
            let base_w = 184.0_f32;
            let base_h = 56.0_f32;
            let swell = 1.0 + 0.06 * p;
            SpecimenGeometryDip {
                lens_center: [cx, cy],
                lens_half: [base_w * 0.5 * swell * sx, base_h * 0.5 * swell * sy],
                corner_radius: 18.0,
                rest_knob: None,
                arrow_side: PopoverArrowSide::None,
                arrow_offset_dip: 0.0,
            }
        }
        LabSpecimenKind::FloatingBar => SpecimenGeometryDip {
            lens_center: [cx, cy],
            lens_half: [134.0 * sx, 43.0 * sy],
            corner_radius: 22.0,
            rest_knob: None,
            arrow_side: PopoverArrowSide::None,
            arrow_offset_dip: 0.0,
        },
        LabSpecimenKind::Popover12Way => {
            let body_w = 228.0_f32;
            let body_h = 148.0_f32;
            let corner_r = 22.0_f32;
            let half = [body_w * 0.5, body_h * 0.5];
            let arrow_off = popover_safe_arrow_offset(
                half,
                corner_r,
                req.popover_side,
                req.popover_align,
                22.0,
                5.0,
                1.0,
            );
            let center_shift = match req.popover_side {
                PopoverArrowSide::Top => [0.0, 8.0],
                PopoverArrowSide::Bottom => [0.0, -8.0],
                PopoverArrowSide::Left => [8.0, 0.0],
                PopoverArrowSide::Right => [-8.0, 0.0],
                PopoverArrowSide::None => [0.0, 0.0],
            };
            SpecimenGeometryDip {
                lens_center: [cx + center_shift[0], cy + center_shift[1]],
                lens_half: half,
                corner_radius: corner_r,
                rest_knob: None,
                arrow_side: req.popover_side,
                arrow_offset_dip: arrow_off,
            }
        }
        LabSpecimenKind::FreeLens => {
            let w = 144.0_f32;
            let h = 88.0_f32;
            SpecimenGeometryDip {
                lens_center: [
                    (cx + req.free_lens_offset_dip[0]).clamp(74.0, LAB_STAGE_DIP as f32 - 74.0),
                    (cy + req.free_lens_offset_dip[1]).clamp(50.0, LAB_STAGE_DIP as f32 - 50.0),
                ],
                lens_half: [w * 0.5, h * 0.5],
                corner_radius: h * 0.5,
                rest_knob: None,
                arrow_side: PopoverArrowSide::None,
                arrow_offset_dip: 0.0,
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Pass 1A: Crisp Backdrop + Base Non-Glass Track Rasterizer
// ---------------------------------------------------------------------------

struct TypographyBackdropState {
    dark: bool,
    segmented_labels: bool,
}

fn typography_backdrop_view(s: &TypographyBackdropState, _: &mut Cx<TypographyBackdropState>) -> El {
    let theme = MacTheme::light().with_dark(s.dark);
    let bg = if s.dark {
        srgb_rgba(20, 22, 30, 1.0)
    } else {
        srgb_rgba(248, 247, 244, 1.0)
    };
    let fg_pri = if s.dark {
        srgb_rgba(244, 246, 252, 0.94)
    } else {
        srgb_rgba(22, 24, 32, 0.92)
    };
    let fg_sec = if s.dark {
        srgb_rgba(164, 186, 226, 0.85)
    } else {
        srgb_rgba(44, 62, 102, 0.82)
    };
    let accent = if s.dark {
        srgb_rgba(42, 168, 255, 1.0)
    } else {
        srgb_rgba(0, 118, 245, 1.0)
    };

    if s.segmented_labels {
        let mut root = el().size(LAB_STAGE_DIP as f32, LAB_STAGE_DIP as f32);
        let trough_w = 270.0_f32;
        let trough_h = 40.0_f32;
        let x0 = (LAB_STAGE_DIP as f32 - trough_w) * 0.5;
        let y0 = (LAB_STAGE_DIP as f32 - trough_h) * 0.5;
        let trough_bg = if s.dark {
            srgb_rgba(255, 255, 255, 0.10)
        } else {
            srgb_rgba(0, 0, 0, 0.07)
        };
        let div_c = if s.dark {
            srgb_rgba(255, 255, 255, 0.18)
        } else {
            srgb_rgba(0, 0, 0, 0.16)
        };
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
fn sd_pill_cpu(px: f32, py: f32, cx: f32, cy: f32, hw: f32, hh: f32, r: f32) -> f32 {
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
#[allow(clippy::too_many_lines)]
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
                    let (mut r, mut g, mut b) = if req.dark_mode {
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
                        let mw = if req.dark_mode { 0.72 } else { 0.64 };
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
                        let target = if req.dark_mode { 250.0 } else { 18.0 };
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
        LabBackdropKind::TahoeWallpaper => {
            for py in 0..h {
                let ny = py as f32 / h as f32;
                for px in 0..w {
                    let nx = px as f32 / w as f32;
                    let idx = ((py * w + px) * 4) as usize;
                    let (mut r, mut g, mut b) = if req.dark_mode {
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
                            * if req.dark_mode { 0.72 } else { 0.45 };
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
        LabBackdropKind::FineCheckerboard => {
            let cell = (8 * s).max(1);
            for py in 0..h {
                for px in 0..w {
                    let idx = ((py * w + px) * 4) as usize;
                    let even = ((px / cell) ^ (py / cell)) & 1 == 0;
                    let v = if req.dark_mode {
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
        LabBackdropKind::SplitLightDark => {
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
    }

    // Draw Pass-1 non-glass base layers ONLY (Switch track, Slider track+fill+ticks, Segmented
    // trough+labels, Popover anchor). Never draw the active knob or glass shell in Pass 1!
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
            draw_pill_rgba(
                &mut buf,
                w,
                h,
                cx,
                cy,
                64.0 * sf,
                29.0 * sf,
                29.0 * sf,
                track_rgba,
            );
        }
        LabSpecimenKind::Slider | LabSpecimenKind::CenterSlider => {
            let track_w = 244.0 * sf;
            let track_h = 8.0 * sf;
            let track_bg = if req.dark_mode {
                [255.0, 255.0, 255.0, 0.22]
            } else {
                [0.0, 0.0, 0.0, 0.16]
            };
            draw_pill_rgba(
                &mut buf,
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
                    &mut buf,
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
                        &mut buf,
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
                    &mut buf,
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
                    &mut buf,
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

    buf
}

// ---------------------------------------------------------------------------
// Independent wgpu Device + 2-Pass + 4x Nearest Texel Loupe Engine
// ---------------------------------------------------------------------------

struct StageGpuTargets {
    sw: u32,
    sh: u32,
    mip_dims: [(u32, u32); PYRAMID_LEVELS],
    scene_upload_tex: wgpu::Texture,
    _scene_backdrop_tex: wgpu::Texture,
    scene_backdrop_view: wgpu::TextureView,
    _mip_tex: [wgpu::Texture; PYRAMID_LEVELS],
    mip_view: [wgpu::TextureView; PYRAMID_LEVELS],
    _mip_tmp_tex: [wgpu::Texture; PYRAMID_LEVELS],
    mip_tmp_view: [wgpu::TextureView; PYRAMID_LEVELS],
    final_tex: wgpu::Texture,
    final_view: wgpu::TextureView,
    loupe_tex: wgpu::Texture,
    loupe_view: wgpu::TextureView,
    glass_ubuf: wgpu::Buffer,
    aux_ubuf: wgpu::Buffer,
    blur_h_ubuf: wgpu::Buffer,
    blur_v_ubuf: wgpu::Buffer,
    _down_ubufs: [wgpu::Buffer; PYRAMID_LEVELS - 1],
    _up_ubufs: [wgpu::Buffer; PYRAMID_LEVELS - 1],
    loupe_ubuf: wgpu::Buffer,
    bg_blit: wgpu::BindGroup,
    bg_down: [wgpu::BindGroup; PYRAMID_LEVELS - 1],
    bg_up: [wgpu::BindGroup; PYRAMID_LEVELS - 1],
    bg_blur_h: [wgpu::BindGroup; PYRAMID_LEVELS],
    bg_blur_v: [wgpu::BindGroup; PYRAMID_LEVELS],
    bg_glass_sharp: wgpu::BindGroup,
    bg_glass_blur: wgpu::BindGroup,
    bg_loupe: wgpu::BindGroup,
    stage_rb: ReadbackStaging,
    loupe_rb: ReadbackStaging,
}

impl StageGpuTargets {
    #[allow(clippy::too_many_lines)]
    fn new(ctx: &OpticalGpuContext, sw: u32, sh: u32) -> Self {
        let scene_upload_tex = ctx.create_rgba_tex("stage_scene_upload_tex", sw, sh, true);
        let scene_upload_view =
            scene_upload_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let scene_backdrop_tex = ctx.create_rgba_tex("scene_backdrop_tex", sw, sh, false);
        let scene_backdrop_view =
            scene_backdrop_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let mip_dims: [(u32, u32); PYRAMID_LEVELS] = std::array::from_fn(|lvl| {
            let div = 1u32 << lvl;
            ((sw / div).max(1), (sh / div).max(1))
        });
        let mip_tex: [wgpu::Texture; PYRAMID_LEVELS] = std::array::from_fn(|lvl| {
            let (mw, mh) = mip_dims[lvl];
            let label = if lvl == 0 {
                "blurred_backdrop_tex".to_owned()
            } else {
                format!("blurred_backdrop_mip_{lvl}")
            };
            ctx.create_rgba_tex(&label, mw, mh, false)
        });
        let mip_view: [wgpu::TextureView; PYRAMID_LEVELS] = std::array::from_fn(|lvl| {
            mip_tex[lvl].create_view(&wgpu::TextureViewDescriptor::default())
        });
        let mip_tmp_tex: [wgpu::Texture; PYRAMID_LEVELS] = std::array::from_fn(|lvl| {
            let (mw, mh) = mip_dims[lvl];
            ctx.create_rgba_tex(&format!("blurred_backdrop_tmp_{lvl}"), mw, mh, false)
        });
        let mip_tmp_view: [wgpu::TextureView; PYRAMID_LEVELS] = std::array::from_fn(|lvl| {
            mip_tmp_tex[lvl].create_view(&wgpu::TextureViewDescriptor::default())
        });

        let final_tex = ctx.create_rgba_tex("stage_final_tex", sw, sh, false);
        let final_view = final_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let loupe_tex =
            ctx.create_rgba_tex("stage_loupe_tex", LAB_LOUPE_PX, LAB_LOUPE_PX, false);
        let loupe_view = loupe_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let glass_ubuf = create_empty_uniform_buf(
            &ctx.device,
            "glass-u",
            std::mem::size_of::<LiquidGlassUniforms>() as u64,
        );
        let aux_ubuf = create_empty_uniform_buf(
            &ctx.device,
            "aux-u",
            std::mem::size_of::<StageAuxUniforms>() as u64,
        );
        let blur_h_ubuf = create_empty_uniform_buf(
            &ctx.device,
            "blur-h",
            std::mem::size_of::<BlurUniforms>() as u64,
        );
        let blur_v_ubuf = create_empty_uniform_buf(
            &ctx.device,
            "blur-v",
            std::mem::size_of::<BlurUniforms>() as u64,
        );
        let down_ubufs: [wgpu::Buffer; PYRAMID_LEVELS - 1] = std::array::from_fn(|k| {
            let buf = create_empty_uniform_buf(
                &ctx.device,
                &format!("kawase-down-u-{k}"),
                std::mem::size_of::<BlurUniforms>() as u64,
            );
            let (src_w, src_h) = mip_dims[k];
            let u = BlurUniforms {
                texel_step: [1.0 / src_w as f32, 1.0 / src_h as f32],
                sigma_px: 1.0,
                _pad: 0.0,
            };
            ctx.queue.write_buffer(&buf, 0, bytemuck::bytes_of(&u));
            buf
        });
        let up_ubufs: [wgpu::Buffer; PYRAMID_LEVELS - 1] = std::array::from_fn(|k| {
            let buf = create_empty_uniform_buf(
                &ctx.device,
                &format!("kawase-up-u-{k}"),
                std::mem::size_of::<BlurUniforms>() as u64,
            );
            let (src_w, src_h) = mip_dims[k + 1];
            let u = BlurUniforms {
                texel_step: [1.0 / src_w as f32, 1.0 / src_h as f32],
                sigma_px: 1.0,
                _pad: 0.0,
            };
            ctx.queue.write_buffer(&buf, 0, bytemuck::bytes_of(&u));
            buf
        });
        let loupe_ubuf = create_empty_uniform_buf(
            &ctx.device,
            "loupe-u",
            std::mem::size_of::<LoupeUniforms>() as u64,
        );

        let make_blur_bg = |label: &str, src: &wgpu::TextureView, ubuf: &wgpu::Buffer| {
            ctx.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &ctx.blur_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(src),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&ctx.linear_sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: ubuf.as_entire_binding(),
                    },
                ],
            })
        };

        let bg_blit = make_blur_bg("pass1a-blit-bg", &scene_upload_view, &blur_h_ubuf);
        let bg_down: [wgpu::BindGroup; PYRAMID_LEVELS - 1] = std::array::from_fn(|k| {
            let src = if k == 0 {
                &scene_backdrop_view
            } else {
                &mip_view[k]
            };
            make_blur_bg(&format!("kawase-down-bg-{k}"), src, &down_ubufs[k])
        });
        let bg_up: [wgpu::BindGroup; PYRAMID_LEVELS - 1] = std::array::from_fn(|k| {
            make_blur_bg(&format!("kawase-up-bg-{k}"), &mip_view[k + 1], &up_ubufs[k])
        });
        let bg_blur_h: [wgpu::BindGroup; PYRAMID_LEVELS] = std::array::from_fn(|lvl| {
            let src = if lvl == 0 {
                &scene_backdrop_view
            } else {
                &mip_view[lvl]
            };
            make_blur_bg(&format!("blur-h-bg-{lvl}"), src, &blur_h_ubuf)
        });
        let bg_blur_v: [wgpu::BindGroup; PYRAMID_LEVELS] = std::array::from_fn(|lvl| {
            make_blur_bg(&format!("blur-v-bg-{lvl}"), &mip_tmp_view[lvl], &blur_v_ubuf)
        });

        let make_glass_bg = |label: &str, blur_src: &wgpu::TextureView| {
            ctx.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &ctx.glass_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&scene_backdrop_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(blur_src),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(&ctx.linear_sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: glass_ubuf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: aux_ubuf.as_entire_binding(),
                    },
                ],
            })
        };
        let bg_glass_sharp = make_glass_bg("glass-bg-sharp", &scene_backdrop_view);
        let bg_glass_blur = make_glass_bg("glass-bg-blur", &mip_view[0]);
        let bg_loupe = ctx.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("loupe-bg"),
            layout: &ctx.loupe_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&final_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&ctx.nearest_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: loupe_ubuf.as_entire_binding(),
                },
            ],
        });

        let stage_rb = ReadbackStaging::new(&ctx.device, "optical-readback-stage", sw, sh);
        let loupe_rb = ReadbackStaging::new(
            &ctx.device,
            "optical-readback-loupe",
            LAB_LOUPE_PX,
            LAB_LOUPE_PX,
        );

        Self {
            sw,
            sh,
            mip_dims,
            scene_upload_tex,
            _scene_backdrop_tex: scene_backdrop_tex,
            scene_backdrop_view,
            _mip_tex: mip_tex,
            mip_view,
            _mip_tmp_tex: mip_tmp_tex,
            mip_tmp_view,
            final_tex,
            final_view,
            loupe_tex,
            loupe_view,
            glass_ubuf,
            aux_ubuf,
            blur_h_ubuf,
            blur_v_ubuf,
            _down_ubufs: down_ubufs,
            _up_ubufs: up_ubufs,
            loupe_ubuf,
            bg_blit,
            bg_down,
            bg_up,
            bg_blur_h,
            bg_blur_v,
            bg_glass_sharp,
            bg_glass_blur,
            bg_loupe,
            stage_rb,
            loupe_rb,
        }
    }

    fn clear_all_backdrops(&self, device: &wgpu::Device, queue: &wgpu::Queue, clear: wgpu::Color) {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("optical-lab-clear-backdrops"),
        });
        clear_texture_pass(&mut encoder, &self.scene_backdrop_view, clear);
        for lvl in 0..PYRAMID_LEVELS {
            clear_texture_pass(&mut encoder, &self.mip_view[lvl], clear);
            clear_texture_pass(&mut encoder, &self.mip_tmp_view[lvl], clear);
        }
        clear_texture_pass(&mut encoder, &self.final_view, clear);
        queue.submit([encoder.finish()]);
    }
}

struct OpticalGpuContext {
    device: wgpu::Device,
    queue: wgpu::Queue,
    blit_pipeline: wgpu::RenderPipeline,
    kawase_down_pipeline: wgpu::RenderPipeline,
    kawase_up_pipeline: wgpu::RenderPipeline,
    blur_pipeline: wgpu::RenderPipeline,
    blur_bgl: wgpu::BindGroupLayout,
    glass_pipeline: wgpu::RenderPipeline,
    glass_bgl: wgpu::BindGroupLayout,
    loupe_pipeline: wgpu::RenderPipeline,
    loupe_bgl: wgpu::BindGroupLayout,
    linear_sampler: wgpu::Sampler,
    nearest_sampler: wgpu::Sampler,
    targets: Option<StageGpuTargets>,
    stage_pixels: Pixels,
    loupe_pixels: Pixels,
}

impl OpticalGpuContext {
    fn create() -> Result<Self, String> {
        let instance = Gpu::instance();
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: None,
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        }))
        .map_err(|e| format!("wgpu request_adapter failed: {e}"))?;

        let adapter_limits = adapter.limits();
        let mut required_limits =
            wgpu::Limits::downlevel_defaults().using_resolution(adapter_limits.clone());
        // Cap D3D12 shader-visible CBV/SRV/UAV descriptor heap (default 1,000,000 = 32-64 MB)
        // down to 1,024 entries (~32-64 KB). Optical Lab binds < 20 descriptors total.
        required_limits.max_non_sampler_bindings =
            1_024.min(adapter_limits.max_non_sampler_bindings);

        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("shell-ui-optical-lab"),
            required_features: wgpu::Features::empty(),
            required_limits,
            memory_hints: wgpu::MemoryHints::Manual {
                suballocated_device_memory_block_size: (4 * 1024 * 1024)..(4 * 1024 * 1024),
            },
            trace: wgpu::Trace::Off,
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
        }))
        .map_err(|e| format!("wgpu request_device failed: {e}"))?;

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("optical-lab-wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders.wgsl").into()),
        });

        let fmt = wgpu::TextureFormat::Rgba8Unorm;

        // 1. Pass 1A Blit + Pass 1B Multi-Level Dual-Kawase & Separable Gaussian Blur pipelines
        let blur_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("optical-blur-bgl"),
            entries: &[
                tex_entry(0),
                sampler_entry(1),
                uniform_entry(2, std::mem::size_of::<BlurUniforms>() as u64),
            ],
        });
        let blur_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("optical-blur-layout"),
            bind_group_layouts: &[Some(&blur_bgl)],
            immediate_size: 0,
        });
        let blit_pipeline =
            create_fullscreen_pipeline(&device, &blur_layout, &shader, "fs_blit", fmt);
        let kawase_down_pipeline =
            create_fullscreen_pipeline(&device, &blur_layout, &shader, "fs_kawase_down", fmt);
        let kawase_up_pipeline =
            create_fullscreen_pipeline(&device, &blur_layout, &shader, "fs_kawase_up", fmt);
        let blur_pipeline =
            create_fullscreen_pipeline(&device, &blur_layout, &shader, "fs_blur", fmt);

        // 2. Pass 2 Liquid Glass pipeline
        let glass_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("optical-glass-bgl"),
            entries: &[
                tex_entry(0),
                tex_entry(1),
                sampler_entry(2),
                uniform_entry(3, std::mem::size_of::<LiquidGlassUniforms>() as u64),
                uniform_entry(4, std::mem::size_of::<StageAuxUniforms>() as u64),
            ],
        });
        let glass_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("optical-glass-layout"),
            bind_group_layouts: &[Some(&glass_bgl)],
            immediate_size: 0,
        });
        let glass_pipeline =
            create_fullscreen_pipeline(&device, &glass_layout, &shader, "fs_liquid_glass", fmt);

        // 3. Pass 3 4x Nearest Texel Loupe pipeline
        let loupe_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("optical-loupe-bgl"),
            entries: &[
                tex_entry(0),
                sampler_entry(1),
                uniform_entry(2, std::mem::size_of::<LoupeUniforms>() as u64),
            ],
        });
        let loupe_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("optical-loupe-layout"),
            bind_group_layouts: &[Some(&loupe_bgl)],
            immediate_size: 0,
        });
        let loupe_pipeline =
            create_fullscreen_pipeline(&device, &loupe_layout, &shader, "fs_loupe_nearest", fmt);

        let linear_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("optical-linear-smp"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        // True nearest-neighbor texel sampler for 4x Loupe (NO interpolation blur!).
        let nearest_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("optical-nearest-smp"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });

        Ok(Self {
            device,
            queue,
            blit_pipeline,
            kawase_down_pipeline,
            kawase_up_pipeline,
            blur_pipeline,
            blur_bgl,
            glass_pipeline,
            glass_bgl,
            loupe_pipeline,
            loupe_bgl,
            linear_sampler,
            nearest_sampler,
            targets: None,
            stage_pixels: Pixels::new(),
            loupe_pixels: Pixels::new(),
        })
    }

    #[allow(clippy::too_many_lines)]
    fn render_request(
        &mut self,
        req: &LabRenderRequest,
        backdrop_rgba: &[u8],
    ) -> Result<LabRenderOutput, String> {
        let s = req.scale.max(1);
        let sf = s as f32;
        let sw = LAB_STAGE_DIP * s;
        let sh = LAB_STAGE_DIP * s;

        if self
            .targets
            .as_ref()
            .is_none_or(|t| t.sw != sw || t.sh != sh)
        {
            self.targets = Some(StageGpuTargets::new(self, sw, sh));
        }
        let targets = self.targets.as_ref().expect("stage GPU targets initialized");

        self.queue.write_texture(
            targets.scene_upload_tex.as_image_copy(),
            backdrop_rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(sw * 4),
                rows_per_image: Some(sh),
            },
            wgpu::Extent3d {
                width: sw,
                height: sh,
                depth_or_array_layers: 1,
            },
        );

        let geom = resolve_specimen_geometry(req);
        let uniforms = optical_to_uniforms(
            req.optical,
            [geom.lens_center[0] * sf, geom.lens_center[1] * sf],
            [geom.lens_half[0] * sf, geom.lens_half[1] * sf],
            [sw as f32, sh as f32],
            geom.corner_radius * sf,
            req.debug_view,
            geom.arrow_side,
            geom.arrow_offset_dip * sf,
            sf,
        );
        let rest_knob = geom.rest_knob.map_or([0.0; 4], |rk| {
            [rk[0] * sf, rk[1] * sf, rk[2] * sf, rk[3] * sf]
        });
        let merge_orb = req.merge_orb_dip.map_or([0.0; 4], |o| {
            [o[0] * sf, o[1] * sf, o[2] * sf, o[3] * sf]
        });
        let (tint_rgba, vibrancy_and_bezel) = match req.specimen {
            LabSpecimenKind::TextField | LabSpecimenKind::SearchField => {
                if req.dark_mode {
                    (
                        [20.0 / 255.0, 22.0 / 255.0, 28.0 / 255.0, 1.0],
                        [1.0, 0.14, 0.07, 1.0],
                    )
                } else {
                    ([1.0, 1.0, 1.0, 1.0], [1.0, 0.14, 0.04, 0.0])
                }
            }
            LabSpecimenKind::Popover12Way => {
                if req.dark_mode {
                    (
                        [30.0 / 255.0, 30.0 / 255.0, 36.0 / 255.0, 1.0],
                        [1.5, 0.32, 0.0, 0.0],
                    )
                } else {
                    (
                        [246.0 / 255.0, 246.0 / 255.0, 249.0 / 255.0, 1.0],
                        [1.0, 0.14, 0.0, 0.0],
                    )
                }
            }
            _ => ([0.0; 4], [1.0, 0.0, 0.0, 0.0]),
        };
        let aux = StageAuxUniforms {
            flags: [
                if req.dark_mode { 1.0 } else { 0.0 },
                if req.reduce_transparency { 1.0 } else { 0.0 },
                req.active_presence.clamp(0.0, 1.0),
                sf,
            ],
            rest_knob,
            jelly_deform: req.jelly_deform,
            merge_orb,
            tint_rgba,
            vibrancy_and_bezel,
        };

        self.queue
            .write_buffer(&targets.glass_ubuf, 0, bytemuck::bytes_of(&uniforms));
        self.queue
            .write_buffer(&targets.aux_ubuf, 0, bytemuck::bytes_of(&aux));

        let bg_clear = window_bg_clear_color(req.dark_mode);
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("optical-lab-encoder"),
            });

        // Pass 1A: Explicitly clear `scene_backdrop_tex` with `LoadOp::Clear(window_bg_color)`
        // and capture the fresh scene pixels cleanly on Frame 0 (zero stale previous-page pixels).
        run_fullscreen_pass(
            &mut encoder,
            &targets.scene_backdrop_view,
            &self.blit_pipeline,
            &targets.bg_blit,
            bg_clear,
        );

        // Pass 1B: Genuine Multi-Level Dual-Kawase Pyramid + Separable Gaussian Blur executed in
        // the exact same CommandEncoder BEFORE Pass 2 (Frame-0 full-radius blur, zero 4px/20-tap cap).
        let use_blur = !req.reduce_transparency
            && req.optical.frost_blur_dip >= 0.2
            && req.optical.frost_mix > 1e-4;
        let glass_bg = if use_blur {
            let sigma_px = (req.optical.frost_blur_dip * sf).clamp(0.25, 160.0);
            let depth: usize = if sigma_px <= 7.5 {
                0
            } else if sigma_px <= 15.0 {
                1
            } else if sigma_px <= 30.0 {
                2
            } else if sigma_px <= 60.0 {
                3
            } else {
                4
            };
            let scale_div = (1u32 << depth) as f32;
            let intrinsic_var = 0.35 * ((4_f32.powi(depth as i32) - 1.0) / 3.0);
            let rem_sigma = (sigma_px * sigma_px - intrinsic_var).max(0.25).sqrt();
            let local_sigma = (rem_sigma / scale_div).clamp(0.25, 8.0);
            let (mw, mh) = targets.mip_dims[depth];

            let h_u = BlurUniforms {
                texel_step: [1.0 / mw as f32, 0.0],
                sigma_px: local_sigma,
                _pad: 0.0,
            };
            let v_u = BlurUniforms {
                texel_step: [0.0, 1.0 / mh as f32],
                sigma_px: local_sigma,
                _pad: 0.0,
            };
            self.queue
                .write_buffer(&targets.blur_h_ubuf, 0, bytemuck::bytes_of(&h_u));
            self.queue
                .write_buffer(&targets.blur_v_ubuf, 0, bytemuck::bytes_of(&v_u));

            // 1. Dual-Kawase downsample chain (`scene_backdrop_tex` -> `mip[1]` -> ... -> `mip[depth]`)
            for k in 0..depth {
                run_fullscreen_pass(
                    &mut encoder,
                    &targets.mip_view[k + 1],
                    &self.kawase_down_pipeline,
                    &targets.bg_down[k],
                    bg_clear,
                );
            }
            // 2. Full 3-sigma separable Gaussian H + V passes at working pyramid level `depth`
            run_fullscreen_pass(
                &mut encoder,
                &targets.mip_tmp_view[depth],
                &self.blur_pipeline,
                &targets.bg_blur_h[depth],
                bg_clear,
            );
            run_fullscreen_pass(
                &mut encoder,
                &targets.mip_view[depth],
                &self.blur_pipeline,
                &targets.bg_blur_v[depth],
                bg_clear,
            );
            // 3. Dual-Kawase tent upsample chain back into `mip[0]` (`blurred_backdrop_tex`)
            for k in (0..depth).rev() {
                run_fullscreen_pass(
                    &mut encoder,
                    &targets.mip_view[k],
                    &self.kawase_up_pipeline,
                    &targets.bg_up[k],
                    bg_clear,
                );
            }
            &targets.bg_glass_blur
        } else {
            // Explicitly clear `blurred_backdrop_tex` even when blur is skipped so it never retains
            // stale textures from an earlier route or specimen.
            clear_texture_pass(&mut encoder, &targets.mip_view[0], bg_clear);
            &targets.bg_glass_sharp
        };

        // Pass 2: Liquid Glass Composite + Shader Debug Views
        run_fullscreen_pass(
            &mut encoder,
            &targets.final_view,
            &self.glass_pipeline,
            glass_bg,
            bg_clear,
        );

        // Pass 3: True `FilterMode::Nearest` 4x Texel Loupe (`90x90 px` -> `360x360 px`)
        // Default focus aims right onto the active refractive bezel meniscus (`u ≈ 0.20`) so RGB
        // dispersion, Lip S-bending, and live ΔUV (px) readout sit dead-center under the crosshair!
        let focus_dip = req.loupe_focus_dip.unwrap_or_else(|| match req.specimen {
            LabSpecimenKind::Popover12Way => {
                // Focus right on the unified Popover arrow neck slope (`u ≈ 0.22`)!
                match req.popover_side {
                    PopoverArrowSide::Top => [
                        geom.lens_center[0] + geom.arrow_offset_dip,
                        geom.lens_center[1] - geom.lens_half[1] + 2.0,
                    ],
                    PopoverArrowSide::Bottom => [
                        geom.lens_center[0] + geom.arrow_offset_dip,
                        geom.lens_center[1] + geom.lens_half[1] - 2.0,
                    ],
                    PopoverArrowSide::Left => [
                        geom.lens_center[0] - geom.lens_half[0] + 2.0,
                        geom.lens_center[1] + geom.arrow_offset_dip,
                    ],
                    PopoverArrowSide::Right => [
                        geom.lens_center[0] + geom.lens_half[0] - 2.0,
                        geom.lens_center[1] + geom.arrow_offset_dip,
                    ],
                    PopoverArrowSide::None => geom.lens_center,
                }
            }
            LabSpecimenKind::FreeLens => {
                if let Some(orb) = req.merge_orb_dip
                    && orb[3] > 0.5
                    && (geom.lens_center[0] - orb[0]).hypot(geom.lens_center[1] - orb[1])
                        < geom.lens_half[0] + orb[2] + orb[3] * 1.15
                {
                    let cap_x = geom.lens_center[0] + (geom.lens_half[0] - geom.corner_radius).max(0.0);
                    let cap_y = geom.lens_center[1];
                    [(cap_x + orb[0]) * 0.5, (cap_y + orb[1]) * 0.5]
                } else {
                    let inset = (req.optical.bezel_width_px * 0.28).clamp(2.5, 6.0);
                    let r = geom.corner_radius.min(geom.lens_half[0].min(geom.lens_half[1]));
                    let arc_cx = geom.lens_center[0] + (geom.lens_half[0] - r).max(0.0);
                    let arc_cy = geom.lens_center[1] - (geom.lens_half[1] - r).max(0.0);
                    let rad = (r - inset).max(2.0);
                    let ang = -0.35_f32;
                    [arc_cx + rad * ang.cos(), arc_cy + rad * ang.sin()]
                }
            }
            _ => {
                // Aim at the upper-right curved bezel band (`~3.5 DIP` inside the outer contour)
                // so the crosshair sits cleanly on the optical refraction slope (non-zero ΔUV!).
                let inset = (req.optical.bezel_width_px * 0.28).clamp(2.5, 6.0);
                let r = geom.corner_radius.min(geom.lens_half[0].min(geom.lens_half[1]));
                let arc_cx = geom.lens_center[0] + (geom.lens_half[0] - r).max(0.0);
                let arc_cy = geom.lens_center[1] - (geom.lens_half[1] - r).max(0.0);
                let rad = (r - inset).max(2.0);
                let ang = -0.35_f32; // slightly above horizontal midline on right cap
                [arc_cx + rad * ang.cos(), arc_cy + rad * ang.sin()]
            }
        });
        let crop_px = LAB_LOUPE_CROP_PX as f32;
        let focus_px = [
            (focus_dip[0] * sf).clamp(crop_px * 0.5, sw as f32 - crop_px * 0.5),
            (focus_dip[1] * sf).clamp(crop_px * 0.5, sh as f32 - crop_px * 0.5),
        ];
        let loupe_u = LoupeUniforms {
            crop_min_uv: [
                (focus_px[0] - crop_px * 0.5) / sw as f32,
                (focus_px[1] - crop_px * 0.5) / sh as f32,
            ],
            crop_span_uv: [crop_px / sw as f32, crop_px / sh as f32],
            out_size_px: [LAB_LOUPE_PX as f32, LAB_LOUPE_PX as f32],
            src_crop_px: [crop_px, crop_px],
        };
        self.queue
            .write_buffer(&targets.loupe_ubuf, 0, bytemuck::bytes_of(&loupe_u));
        run_fullscreen_pass(
            &mut encoder,
            &targets.loupe_view,
            &self.loupe_pipeline,
            &targets.bg_loupe,
            bg_clear,
        );

        targets
            .stage_rb
            .copy_from_texture(&mut encoder, &targets.final_tex, sw, sh);
        targets.loupe_rb.copy_from_texture(
            &mut encoder,
            &targets.loupe_tex,
            LAB_LOUPE_PX,
            LAB_LOUPE_PX,
        );

        self.queue.submit([encoder.finish()]);
        let stage_rgba = finish_readback(&self.device, &targets.stage_rb, sw, sh)?;
        let loupe_rgba =
            finish_readback(&self.device, &targets.loupe_rb, LAB_LOUPE_PX, LAB_LOUPE_PX)?;

        // Sample exact crosshair texel RGB & analytical Snell ΔUV (px) at `focus_px`.
        let fx = (focus_px[0].floor() as u32).min(sw.saturating_sub(1));
        let fy = (focus_px[1].floor() as u32).min(sh.saturating_sub(1));
        let cidx = ((fy * sw + fx) * 4) as usize;
        let crosshair_rgb = [stage_rgba[cidx], stage_rgba[cidx + 1], stage_rgba[cidx + 2]];

        let smin_quad_cpu = |a: f32, b: f32, k: f32| -> f32 {
            let h = (k - (a - b).abs()).max(0.0) / k.max(1e-4);
            a.min(b) - h * h * k * 0.25
        };
        let eval_d = |px: f32, py: f32| -> f32 {
            let rx = px - geom.lens_center[0];
            let ry = py - geom.lens_center[1];
            let sx = req.jelly_deform[0].clamp(0.65, 1.45);
            let sy = req.jelly_deform[1].clamp(0.65, 1.45);
            let sh = req.jelly_deform[2].clamp(-0.35, 0.35);
            let qx = (rx - sh * ry) / sx;
            let qy = ry / sy;
            let d_main = sd_pill_cpu(
                qx,
                qy,
                0.0,
                0.0,
                geom.lens_half[0],
                geom.lens_half[1],
                geom.corner_radius,
            ) * sx.min(sy);
            if let Some(orb) = req.merge_orb_dip
                && orb[3] > 0.5
                && orb[2] > 0.5
            {
                let d_orb = (px - orb[0]).hypot(py - orb[1]) - orb[2];
                smin_quad_cpu(d_main, d_orb, orb[3])
            } else {
                d_main
            }
        };
        let d_approx = eval_d(focus_dip[0], focus_dip[1]);
        let crosshair_uv_shift_px = if d_approx < 0.0 && !req.reduce_transparency {
            let u_b = (-d_approx / req.optical.bezel_width_px.max(1.0)).clamp(0.0, 1.0);
            let gx = eval_d(focus_dip[0] + 0.5, focus_dip[1]) - eval_d(focus_dip[0] - 0.5, focus_dip[1]);
            let gy = eval_d(focus_dip[0], focus_dip[1] + 0.5) - eval_d(focus_dip[0], focus_dip[1] - 0.5);
            let len = gx.hypot(gy).max(1e-4);
            let n_out = [gx / len, gy / len];
            eval_snell_shift_px(
                n_out,
                u_b,
                req.optical.profile,
                req.optical.lip_mix,
                req.optical.bezel_width_px,
                req.optical.glass_thickness_px,
                req.optical.ior,
            )
        } else {
            [0.0, 0.0]
        };

        self.stage_pixels.replace(sw, sh, stage_rgba.clone());
        self.loupe_pixels
            .replace(LAB_LOUPE_PX, LAB_LOUPE_PX, loupe_rgba.clone());

        Ok(LabRenderOutput {
            stage_w: sw,
            stage_h: sh,
            loupe_w: LAB_LOUPE_PX,
            loupe_h: LAB_LOUPE_PX,
            stage_rgba,
            loupe_rgba,
            stage_pixels: self.stage_pixels.clone(),
            loupe_pixels: self.loupe_pixels.clone(),
            crosshair_rgb,
            crosshair_uv_shift_px,
            lens_center_dip: geom.lens_center,
        })
    }

    fn create_rgba_tex(&self, label: &str, w: u32, h: u32, copy_dst: bool) -> wgpu::Texture {
        let mut usage = wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC;
        if copy_dst {
            usage |= wgpu::TextureUsages::COPY_DST;
        }
        self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage,
            view_formats: &[],
        })
    }
}

fn create_empty_uniform_buf(device: &wgpu::Device, label: &str, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn tex_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn sampler_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }
}

fn uniform_entry(binding: u32, size: u64) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: std::num::NonZeroU64::new(size),
        },
        count: None,
    }
}

fn create_fullscreen_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    fs_entry: &str,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(fs_entry),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_fullscreen"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fs_entry),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

fn clear_texture_pass(
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    clear_color: wgpu::Color,
) {
    let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("optical-clear-pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            resolve_target: None,
            depth_slice: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(clear_color),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
}

fn run_fullscreen_pass(
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    pipeline: &wgpu::RenderPipeline,
    bg: &wgpu::BindGroup,
    clear_color: wgpu::Color,
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("optical-pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            resolve_target: None,
            depth_slice: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(clear_color),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, bg, &[]);
    pass.draw(0..3, 0..1);
}

struct ReadbackStaging {
    buffer: wgpu::Buffer,
    padded_row: u32,
}

impl ReadbackStaging {
    fn new(device: &wgpu::Device, label: &str, w: u32, h: u32) -> Self {
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let raw_row = w * 4;
        let padded_row = raw_row.div_ceil(align) * align;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: u64::from(padded_row) * u64::from(h),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        Self { buffer, padded_row }
    }

    fn copy_from_texture(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        tex: &wgpu::Texture,
        w: u32,
        h: u32,
    ) {
        encoder.copy_texture_to_buffer(
            tex.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &self.buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.padded_row),
                    rows_per_image: Some(h),
                },
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
    }
}

fn finish_readback(
    device: &wgpu::Device,
    staging: &ReadbackStaging,
    w: u32,
    h: u32,
) -> Result<Vec<u8>, String> {
    let slice = staging.buffer.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |res| {
        let _ = tx.send(res);
    });
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    rx.recv()
        .map_err(|e| format!("readback recv error: {e}"))?
        .map_err(|e| format!("readback map error: {e}"))?;

    let mapped = slice
        .get_mapped_range()
        .map_err(|e| format!("readback get_mapped_range error: {e}"))?;
    let row_bytes = (w * 4) as usize;
    let stride = staging.padded_row as usize;
    let mut out = vec![0u8; row_bytes * h as usize];
    for y in 0..h as usize {
        let src = &mapped[y * stride..y * stride + row_bytes];
        out[y * row_bytes..(y + 1) * row_bytes].copy_from_slice(src);
    }
    drop(mapped);
    staging.buffer.unmap();
    Ok(out)
}

static OPTICAL_GPU: Mutex<Option<OpticalGpuContext>> = Mutex::new(None);
static LAST_RENDER_CACHE: Mutex<Option<(LabRenderRequest, LabRenderOutput)>> = Mutex::new(None);
static PURE_BACKDROP_CACHE: Mutex<Vec<((LabBackdropKind, bool), Pixels)>> = Mutex::new(Vec::new());

/// Returns a cached pure backdrop [`Pixels`] buffer (`360×360`) for real interactive `macos-kit`
/// controls in the `1x Live Stage`, capped at 2 entries to avoid memory bloat.
pub fn render_pure_backdrop_pixels(backdrop: LabBackdropKind, dark_mode: bool) -> Pixels {
    let key = (backdrop, dark_mode);
    if let Ok(guard) = PURE_BACKDROP_CACHE.lock()
        && let Some((_, px)) = guard.iter().find(|(k, _)| *k == key)
    {
        return px.clone();
    }
    let req = LabRenderRequest {
        specimen: LabSpecimenKind::FreeLens,
        backdrop,
        dark_mode,
        scale: 1,
        ..LabRenderRequest::default()
    };
    let rgba = build_pass1_backdrop_rgba(&req);
    let px = Pixels::new();
    px.replace(LAB_STAGE_DIP, LAB_STAGE_DIP, rgba);
    if let Ok(mut guard) = PURE_BACKDROP_CACHE.lock() {
        while guard.len() >= 2 {
            let (_, old_px) = guard.remove(0);
            old_px.set(0, 0, Vec::new());
        }
        guard.push((key, px.clone()));
    }
    px
}

fn with_optical_gpu<R>(
    f: impl FnOnce(&mut OpticalGpuContext) -> Result<R, String>,
) -> Result<R, String> {
    let mut guard = OPTICAL_GPU
        .lock()
        .map_err(|_| "optical GPU mutex poisoned".to_owned())?;
    if guard.is_none() {
        *guard = Some(OpticalGpuContext::create()?);
    }
    let ctx = guard.as_mut().expect("optical GPU initialized");
    f(ctx)
}

/// Explicitly invalidates all Optical Lab CPU render/backdrop caches, clears GPU
/// `scene_backdrop_tex` and `blurred_backdrop_tex` (plus all pyramid mip targets) using
/// `wgpu::LoadOp::Clear(window_bg_color)`, and bumps `macos_kit::optical::invalidate_backdrop_caches()`.
///
/// Call on every Studio/Shell route change so glass surfaces never sample stale icons or pixels
/// left over from a previous page or composite frame.
pub fn invalidate_optical_backdrop_caches(dark_mode: bool) -> u64 {
    if let Ok(mut cguard) = LAST_RENDER_CACHE.lock() {
        *cguard = None;
    }
    if let Ok(mut guard) = OPTICAL_GPU.lock()
        && let Some(ctx) = guard.as_mut()
    {
        if let Some(targets) = ctx.targets.as_ref() {
            targets.clear_all_backdrops(&ctx.device, &ctx.queue, window_bg_clear_color(dark_mode));
        }
        ctx.stage_pixels.set(0, 0, Vec::new());
        ctx.loupe_pixels.set(0, 0, Vec::new());
    }
    if let Ok(mut typo) = TYPO_CACHE.lock() {
        typo.clear();
    }
    if let Ok(mut seg) = SEG_CACHE.lock() {
        seg.clear();
    }
    if let Ok(mut pure) = PURE_BACKDROP_CACHE.lock() {
        for (_, old_px) in pure.drain(..) {
            old_px.set(0, 0, Vec::new());
        }
    }
    macos_kit::optical::invalidate_backdrop_caches()
}

/// Releases the Optical Lab's offscreen GPU device, cached textures, and CPU backdrop caches
/// when navigating away from the lab view.
pub fn release_lab_gpu_resources() {
    if let Ok(mut cguard) = LAST_RENDER_CACHE.lock() {
        *cguard = None;
    }
    if let Ok(mut guard) = OPTICAL_GPU.lock()
        && let Some(ctx) = guard.take()
    {
        ctx.stage_pixels.set(0, 0, Vec::new());
        ctx.loupe_pixels.set(0, 0, Vec::new());
        drop(ctx);
    }
    if let Ok(mut typo) = TYPO_CACHE.lock() {
        typo.clear();
        typo.shrink_to_fit();
    }
    if let Ok(mut seg) = SEG_CACHE.lock() {
        seg.clear();
        seg.shrink_to_fit();
    }
    if let Ok(mut pure) = PURE_BACKDROP_CACHE.lock() {
        for (_, old_px) in pure.drain(..) {
            old_px.set(0, 0, Vec::new());
        }
        pure.shrink_to_fit();
    }
}

/// Executes (or returns cached) 2-Pass GPU refraction + 4x Nearest Texel Loupe render for `req`.
/// Zero GPU work is performed on repeated frames with identical request parameters (Dimension A3).
pub fn render_lab_stage_and_loupe(req: &LabRenderRequest) -> Result<LabRenderOutput, String> {
    if let Ok(guard) = LAST_RENDER_CACHE.lock()
        && let Some((prev_req, prev_out)) = guard.as_ref()
        && *prev_req == *req
    {
        return Ok(prev_out.clone());
    }

    let backdrop_rgba = build_pass1_backdrop_rgba(req);
    let out = with_optical_gpu(|ctx| ctx.render_request(req, &backdrop_rgba))?;

    if let Ok(mut cguard) = LAST_RENDER_CACHE.lock() {
        *cguard = Some((*req, out.clone()));
    }
    Ok(out)
}

/// Renders an exact `IOR = 1.0` air-identity test frame offscreen and returns the interior
/// Mean Absolute Error (`MAE` in `0..=255` LSB) between Pass 1 backdrop and Pass 2 composite
/// (Dimension B1 assertion: strictly `< 1.0`).
pub fn measure_air_identity_gpu_mae(profile: super::spec::SurfaceProfile) -> Result<f32, String> {
    let req = LabRenderRequest {
        specimen: LabSpecimenKind::FreeLens,
        backdrop: LabBackdropKind::DiagonalStripesRuler,
        optical: OpticalTuning {
            profile,
            bezel_width_px: 14.0,
            glass_thickness_px: 18.0,
            ior: 1.0,
            dispersion: 0.0,
            lip_mix: 1.0,
            frost_blur_dip: 0.0,
            frost_mix: 0.0,
            tint_alpha: 0.0,
            squircle_n: 2.0,
            light_angle_deg: -45.0,
            specular_opacity: 0.0,
            specular_falloff: 5.0,
            specular_saturation: 1.0,
            opposite_rim_gain: 0.0,
        },
        debug_view: ShaderDebugView::FinalComposite,
        dark_mode: true,
        reduce_transparency: false,
        position: 0.5,
        active_presence: 1.0,
        lens_expand_scale: 1.55,
        velocity_stretch_x: 1.0,
        free_lens_offset_dip: [0.0, 0.0],
        jelly_deform: [1.0, 1.0, 0.0, 0.0],
        merge_orb_dip: None,
        loupe_focus_dip: None,
        popover_side: PopoverArrowSide::None,
        popover_align: PopoverArrowAlign::Center,
        scale: 1,
    };
    let backdrop = build_pass1_backdrop_rgba(&req);
    let out = with_optical_gpu(|ctx| ctx.render_request(&req, &backdrop))?;

    // Compute MAE strictly across interior pixels inside the lens shape.
    let geom = resolve_specimen_geometry(&req);
    let mut sum_err = 0.0_f64;
    let mut count = 0u64;
    for y in 0..out.stage_h {
        for x in 0..out.stage_w {
            let d = sd_pill_cpu(
                x as f32 + 0.5,
                y as f32 + 0.5,
                geom.lens_center[0],
                geom.lens_center[1],
                geom.lens_half[0],
                geom.lens_half[1],
                geom.corner_radius,
            );
            if d < -2.0 {
                let idx = ((y * out.stage_w + x) * 4) as usize;
                sum_err += f64::from(backdrop[idx].abs_diff(out.stage_rgba[idx]));
                sum_err += f64::from(backdrop[idx + 1].abs_diff(out.stage_rgba[idx + 1]));
                sum_err += f64::from(backdrop[idx + 2].abs_diff(out.stage_rgba[idx + 2]));
                count += 3;
            }
        }
    }
    Ok((sum_err / count.max(1) as f64) as f32)
}

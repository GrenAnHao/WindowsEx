use std::sync::OnceLock;

use macos_kit::controls::{MacSegmentedControl, MacSlider, MacSwitch, SegmentedStyle, SliderMode};
use macos_kit::materials::{apply_elevation_shadow, apply_liquid_glass};
use macos_kit::tokens::glass::{FloatingElevation, GlassTier};
use macos_kit::tokens::typography::{MacTextRole, MacTypography};
use macos_kit::{ControlSize, ControlState};
use rune::{Color, El, Pixels, col, el, row, text};

use crate::state::StudioState;

use super::reference::set_mipmapped_rgba;
use super::types::BenchKind;

static DIAGONAL_STRIPES_DARK: OnceLock<Pixels> = OnceLock::new();
static DIAGONAL_STRIPES_LIGHT: OnceLock<Pixels> = OnceLock::new();

/// Generates a crisp procedural 45° high-contrast diagonal colored-stripe + horizontal centerline +
/// subtle checkerboard optical testbed texture so horizontal capsule edges (`n = (0, ±1)`) and
/// curved end caps both produce unmistakable Lip/Convex S-curve bending and RGB dispersion.
fn diagonal_refraction_pixels(dark: bool) -> &'static Pixels {
    let slot = if dark {
        &DIAGONAL_STRIPES_DARK
    } else {
        &DIAGONAL_STRIPES_LIGHT
    };
    slot.get_or_init(|| {
        let w = 1024u32;
        let h = 112u32;
        let mut buf = vec![0u8; (w * h * 4) as usize];
        let palette: [[u8; 3]; 5] = [
            [0, 136, 255],   // Apple Blue
            [255, 55, 95],   // Apple Pink/Red
            [48, 209, 88],   // Apple Green
            [255, 159, 10],  // Apple Orange
            [191, 90, 242],  // Apple Purple
        ];
        let mid_y = h / 2;
        for y in 0..h {
            for x in 0..w {
                let idx = ((y * w + x) * 4) as usize;
                // Subtle 8px checkerboard foundation
                let chk = ((x / 8) ^ (y / 8)) & 1;
                let (mut r, mut g, mut b): (f32, f32, f32) = if dark {
                    if chk == 0 {
                        (18.0, 21.0, 30.0)
                    } else {
                        (26.0, 30.0, 42.0)
                    }
                } else if chk == 0 {
                    (244.0, 246.0, 251.0)
                } else {
                    (230.0, 234.0, 244.0)
                };

                // High-contrast 45° diagonal colored bands (period = 32px, stripe width = 10px)
                let diag = (x + y) % 32;
                if diag < 10 {
                    let band = ((x + y) / 32) as usize % palette.len();
                    let [cr, cg, cb] = palette[band];
                    let mix_w = if dark { 0.72 } else { 0.62 };
                    r = r * (1.0 - mix_w) + f32::from(cr) * mix_w;
                    g = g * (1.0 - mix_w) + f32::from(cg) * mix_w;
                    b = b * (1.0 - mix_w) + f32::from(cb) * mix_w;
                }

                // Crisp horizontal 2px centerline + secondary ±18px horizontal rulers so pure
                // vertical refraction (top/bottom long edges of horizontal capsules!) bends visibly!
                if y.abs_diff(mid_y) <= 1 {
                    let line_w = if y == mid_y { 0.88 } else { 0.42 };
                    let target = if dark { 255.0 } else { 20.0 };
                    r = r * (1.0 - line_w) + target * line_w;
                    g = g * (1.0 - line_w) + target * line_w;
                    b = b * (1.0 - line_w) + target * line_w;
                } else if y.abs_diff(mid_y.saturating_sub(18)) == 0
                    || y.abs_diff(mid_y + 18) == 0
                {
                    let line_w = 0.48;
                    let target = if dark { 235.0 } else { 32.0 };
                    r = r * (1.0 - line_w) + target * line_w;
                    g = g * (1.0 - line_w) + target * line_w;
                    b = b * (1.0 - line_w) + target * line_w;
                }

                buf[idx] = r.round().clamp(0.0, 255.0) as u8;
                buf[idx + 1] = g.round().clamp(0.0, 255.0) as u8;
                buf[idx + 2] = b.round().clamp(0.0, 255.0) as u8;
                buf[idx + 3] = 255;
            }
        }
        let px = Pixels::new();
        set_mipmapped_rgba(&px, w, h, buf);
        px
    })
}

fn build_switches_refraction_row(state: &StudioState) -> (El, El) {
    let theme = &state.theme;
    let palette = theme.palette();
    let xl_theme = theme.with_size(ControlSize::ExtraLarge);
    let caps = row()
        .key("refraction-captions-switches")
        .w_full()
        .gaps(28.0, 6.0)
        .flex_wrap()
        .items_center()
        .child(
            text(theme.tr(
                "Interactive Drag & Flick (Hold to expand Lip Bezel)",
                "交互跟手拖拽 / 惯性轻拂（按住膨胀 Lip Bezel 折射囊）",
            ))
            .font(MacTypography::single_line(MacTextRole::Caption1, true))
            .color(palette.label_secondary),
        )
        .child(
            text(theme.tr(
                "Locked Lip Bezel MagnifyLens (45° Stripes + Horizontal Ruler)",
                "锁定 Lip Bezel 全透折射透镜（45° 斜纹 + 水平基准线弯曲验证）",
            ))
            .font(MacTypography::single_line(MacTextRole::Caption1, true))
            .color(palette.label_secondary),
        );

    let ctrls = row()
        .w_full()
        .gaps(32.0, 14.0)
        .flex_wrap()
        .center_y()
        .child(
            row()
                .gap(20.0)
                .center_y()
                .child(
                    MacSwitch::new(state.bench_live_switch)
                        .key("sandbox-sw-live-lg")
                        .label("Live Large Switch")
                        .hide_label()
                        .size(ControlSize::Large)
                        .on_toggle(|s: &mut StudioState| {
                            s.bench_live_switch = !s.bench_live_switch;
                        })
                        .build(theme),
                )
                .child(
                    MacSwitch::new(state.bench_live_switch)
                        .key("sandbox-sw-live-xl")
                        .label("Live XL Switch")
                        .hide_label()
                        .size(ControlSize::ExtraLarge)
                        .on_toggle(|s: &mut StudioState| {
                            s.bench_live_switch = !s.bench_live_switch;
                        })
                        .build(&xl_theme),
                ),
        )
        .child(
            row()
                .gap(28.0)
                .center_y()
                .child(
                    MacSwitch::new(false)
                        .key("sandbox-sw-lens-off")
                        .label("Locked Lens Off Switch")
                        .hide_label()
                        .size(ControlSize::ExtraLarge)
                        .state(ControlState::Pressed)
                        .build(&xl_theme),
                )
                .child(
                    MacSwitch::new(true)
                        .key("sandbox-sw-lens-on")
                        .label("Locked Lens On Switch")
                        .hide_label()
                        .size(ControlSize::ExtraLarge)
                        .state(ControlState::Pressed)
                        .build(&xl_theme),
                ),
        );
    (caps, ctrls)
}

fn build_sliders_refraction_row(state: &StudioState) -> (El, El) {
    let theme = &state.theme;
    let palette = theme.palette();
    let lg_theme = theme.with_size(ControlSize::Large);
    let glass_panel = apply_elevation_shadow(
        apply_liquid_glass(
            col()
                .key("sandbox-floating-glass-panel")
                .size(196.0, 68.0)
                .padding(10.0)
                .justify_center()
                .gap(2.0)
                .radius(16.0)
                .child(
                    text(theme.tr("2-Pass Liquid Glass", "双 Pass 实景折射玻璃"))
                        .font(MacTypography::single_line(MacTextRole::Headline, false))
                        .color(palette.label_primary),
                )
                .child(
                    text(theme.tr("Refracts 45° stripes + ruler", "45° 斜纹与水平线折射实测"))
                        .font(MacTypography::single_line(MacTextRole::Caption1, false))
                        .color(palette.label_secondary),
                ),
            GlassTier::MediumLarge,
            theme,
        )
        .radius(16.0),
        FloatingElevation::Popover,
        theme.dark,
    );

    let caps = row()
        .key("refraction-captions-sliders")
        .w_full()
        .gaps(28.0, 6.0)
        .flex_wrap()
        .items_center()
        .child(
            text(theme.tr(
                "Live Drag (Hold -> Convex Squircle Lens) · Locked Convex Lens Over Blue Track + Ticks",
                "实时拖拽（按住触发 Convex 透镜）· 锁定玻璃透镜（蓝轨鱼眼扩张 + 刻度水滴拉伸）",
            ))
            .font(MacTypography::single_line(MacTextRole::Caption1, true))
            .color(palette.label_secondary),
        );

    let ctrls = row()
        .w_full()
        .gaps(24.0, 10.0)
        .flex_wrap()
        .center_y()
        .child(
            MacSlider::new("sandbox-sl-live", state.bench_live_slider)
                .size(ControlSize::Large)
                .label("Live Slider")
                .hide_label()
                .width(210.0)
                .on_change(|s: &mut StudioState, v, _| {
                    s.bench_live_slider = v;
                })
                .build(&lg_theme),
        )
        .child(
            MacSlider::new("sandbox-sl-locked-ticked", state.bench_live_slider_ticked)
                .size(ControlSize::Large)
                .label("Locked Ticked Slider")
                .hide_label()
                .mode(SliderMode::CenterBiasedTicked { count: 9 })
                .state(ControlState::Pressed)
                .dragging(true)
                .width(220.0)
                .on_change(|s: &mut StudioState, v, _| {
                    s.bench_live_slider_ticked = v;
                })
                .build(&lg_theme),
        )
        .child(glass_panel);
    (caps, ctrls)
}

fn build_segmented_refraction_row(state: &StudioState) -> (El, El) {
    let theme = &state.theme;
    let palette = theme.palette();
    let elev_items = [
        theme.tr("Day", "日"),
        theme.tr("Week", "周"),
        theme.tr("Month", "月"),
        theme.tr("Year", "年"),
    ];
    let acc_items = ["Mini", "Small", "Med", "Large", "XL"];
    let caps = row()
        .key("refraction-captions-segmented")
        .w_full()
        .gaps(24.0, 6.0)
        .flex_wrap()
        .items_center()
        .child(
            text(theme.tr(
                "Elevated Style (Default Capsule + Auto-Hide Dividers) · Accent Style (Figma 207:14492)",
                "Elevated 常规默认态（凸起胶囊 + 分割线自动消隐）· Accent 强调态（Figma 207:14492）",
            ))
            .font(MacTypography::single_line(MacTextRole::Caption1, true))
            .color(palette.label_secondary),
        );
    let ctrls = row()
        .w_full()
        .gaps(24.0, 10.0)
        .flex_wrap()
        .center_y()
        .child(
            MacSegmentedControl::new(&elev_items, Some(state.bench_live_seg))
                .key("sandbox-seg-elevated")
                .style(SegmentedStyle::Elevated)
                .size(ControlSize::Medium)
                .width(260.0)
                .on_select(|s: &mut StudioState, idx| {
                    s.bench_live_seg = idx;
                })
                .build(theme),
        )
        .child(
            MacSegmentedControl::new(&acc_items, Some(2))
                .key("sandbox-seg-accent")
                .style(SegmentedStyle::Accent)
                .size(ControlSize::Medium)
                .width(270.0)
                .build(theme),
        );
    (caps, ctrls)
}

/// Interactive 2-pass `wgpu` Liquid Glass Refraction & Behavior Sandbox directly beneath each
/// Phase A 1:1 bench: caption labels sit strictly ABOVE the 45° diagonal-stripe + horizontal-ruler
/// optical track box (`stripe_top = label_bottom + 10px`, zero text-stripe collision).
pub fn build_refraction_sandbox(kind: BenchKind, state: &StudioState) -> El {
    let theme = &state.theme;
    let palette = theme.palette();

    let optical_bg = el()
        .key("refraction-test-backdrop")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .pixels(diagonal_refraction_pixels(theme.dark));

    let (caption_row, controls_row) = match kind {
        BenchKind::Switches => build_switches_refraction_row(state),
        BenchKind::Sliders => build_sliders_refraction_row(state),
        BenchKind::Segmented => build_segmented_refraction_row(state),
    };

    let border = if theme.dark {
        Color::WHITE.alpha(0.14)
    } else {
        Color::BLACK.alpha(0.10)
    };

    col()
        .key(format!("refraction-sandbox-{kind:?}"))
        .w_full()
        .gap(10.0)
        .child(
            col()
                .w_full()
                .gap(4.0)
                .child(
                    text(theme.tr(
                        "2-Pass wgpu Optical Refraction & Live Interaction Testbed",
                        "双 Pass wgpu 真实折射与实时交互验证槽",
                    ))
                    .font(MacTypography::single_line(MacTextRole::Headline, false))
                    .color(palette.label_primary),
                )
                .child(caption_row),
        )
        .child(
            el().key("refraction-stripe-track-box")
                .w_full()
                .h(96.0)
                .radius(14.0)
                .clip_rounded(14.0)
                .border(theme.hairline_dip(), border)
                .child(optical_bg)
                .child(
                    row()
                        .w_full()
                        .h_full()
                        .px(20.0)
                        .center_y()
                        .child(controls_row),
                ),
        )
}

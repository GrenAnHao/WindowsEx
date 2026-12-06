use std::time::Duration;

use macos_kit::containers::MacScrollArea;
use macos_kit::controls::{MacButton, MacSlider};
use macos_kit::icons::MacIcon;
use macos_kit::tokens::colors::srgb_rgba;
use macos_kit::tokens::glass::ScrollEdgeStyle;
use macos_kit::tokens::typography::{MacTextRole, MacTextStyleExt, MacTypography};
use macos_kit::{ControlSize, GlassBackdropMode, MacLanguage, MacTheme, SurfaceContext};
use rune::{Color, El, Spring, Tx, col, el, icon, row, spacer, text};
use shell_ui::optical_lab::{LabParamId, SurfaceProfile};

use crate::state::StudioState;

use super::layout::{LAB_RACK_WIDTH_DIP, LAB_TIME_SCALES, neutral_pill_colors};

// ---------------------------------------------------------------------------
// 4. Right Fixed 320 DIP Independently Scrollable Tuning Rack
// ---------------------------------------------------------------------------

fn rack_strip_bg(theme: &MacTheme) -> Color {
    if theme.reduce_transparency {
        if theme.dark {
            srgb_rgba(34, 38, 48, 0.98)
        } else {
            srgb_rgba(232, 235, 242, 0.98)
        }
    } else if theme.dark {
        Color::WHITE.alpha(0.07)
    } else {
        Color::BLACK.alpha(0.06)
    }
}

fn build_active_lock_seg(state: &StudioState, strip_bg: Color) -> El {
    let theme = &state.theme;
    let hairline = theme.hairline_dip();
    let zh = theme.language == MacLanguage::Zh;
    let active_lock_idx = match state.lab_spec.physics.active_lock {
        None => 0,
        Some(v) if v < 0.75 => 1,
        Some(_) => 2,
    };
    let lock_labels: [&str; 3] = if zh {
        ["随手势 Auto", "锁 0.5", "锁 1.0"]
    } else {
        ["Auto", "Lock 0.5", "Lock 1.0"]
    };
    let mut lock_seg = row()
        .key("lab-active-lock-seg")
        .w_full()
        .gap(2.0)
        .padding(2.0)
        .radius(7.0)
        .continuous_corners()
        .fill(strip_bg);
    for (idx, lbl) in lock_labels.iter().enumerate() {
        let sel = active_lock_idx == idx;
        let (bg, bdr, fg) = neutral_pill_colors(sel, theme);
        let target_lock = match idx {
            0 => None,
            1 => Some(0.5),
            _ => Some(1.0),
        };
        lock_seg = lock_seg.child(
            row()
                .key(format!("lab-lock-opt-{idx}"))
                .role("button")
                .label(*lbl)
                .grow(1.0)
                .min_w(0.0)
                .h(22.0)
                .center()
                .radius(5.0)
                .continuous_corners()
                .fill(bg)
                .border(hairline, bdr)
                .hit()
                .on_press_tx(move |s: &mut StudioState, tx: &mut Tx| {
                    s.set_lab_active_lock(target_lock);
                    tx.wake_after(Duration::ZERO);
                })
                .child(
                    text(*lbl)
                        .font(MacTypography::single_line(MacTextRole::Caption2, sel))
                        .color(fg),
                ),
        );
    }
    lock_seg
}

fn build_time_scale_seg(state: &StudioState, strip_bg: Color) -> El {
    let theme = &state.theme;
    let hairline = theme.hairline_dip();
    let ts_idx = LAB_TIME_SCALES
        .iter()
        .position(|&t| (t - state.lab_spec.physics.time_scale).abs() < 0.02);
    let ts_labels = ["0.1x", "0.25x", "0.5x", "1.0x"];
    let mut ts_seg = row()
        .key("lab-time-scale-seg")
        .w_full()
        .gap(2.0)
        .padding(2.0)
        .radius(7.0)
        .continuous_corners()
        .fill(strip_bg);
    for (idx, lbl) in ts_labels.iter().enumerate() {
        let sel = ts_idx == Some(idx);
        let (bg, bdr, fg) = neutral_pill_colors(sel, theme);
        let scale_val = LAB_TIME_SCALES[idx];
        ts_seg = ts_seg.child(
            row()
                .key(format!("lab-ts-opt-{idx}"))
                .role("button")
                .label(*lbl)
                .grow(1.0)
                .min_w(0.0)
                .h(22.0)
                .center()
                .radius(5.0)
                .continuous_corners()
                .fill(bg)
                .border(hairline, bdr)
                .hit()
                .on_press(move |s: &mut StudioState| {
                    s.lab_spec.physics.time_scale = scale_val;
                    s.sync_lab_spec_to_kit();
                })
                .child(
                    text(*lbl)
                        .font(MacTypography::single_line(MacTextRole::Caption2, sel))
                        .color(fg),
                ),
        );
    }
    ts_seg
}

fn build_rack_sticky_header(state: &StudioState, ui_theme: &MacTheme) -> El {
    let theme = &state.theme;
    let pal = ui_theme.palette();
    let hairline = ui_theme.hairline_dip();
    let strip_bg = rack_strip_bg(theme);
    let lock_seg = build_active_lock_seg(state, strip_bg);
    let ts_seg = build_time_scale_seg(state, strip_bg);

    let reset_btn = row()
        .key("lab-reset-all-btn")
        .role("button")
        .label(ui_theme.tr("Reset to official preset", "重置全部参数"))
        .size(24.0, 24.0)
        .center()
        .radius(6.0)
        .fill(if theme.dark {
            Color::WHITE.alpha(0.08)
        } else {
            Color::BLACK.alpha(0.06)
        })
        .border(
            hairline,
            if theme.dark {
                Color::WHITE.alpha(0.14)
            } else {
                Color::BLACK.alpha(0.10)
            },
        )
        .hit()
        .on_press_tx(|s: &mut StudioState, tx: &mut Tx| {
            s.reset_lab_to_preset();
            tx.wake_after(Duration::ZERO);
        })
        .child(
            icon(&MacIcon::REFRESH, 12.0)
                .color(pal.label_primary)
                .a11y_hidden(),
        );

    let live_sync_badge = row()
        .key("lab-live-sync-badge")
        .h(18.0)
        .px(6.0)
        .gap(4.0)
        .center_y()
        .radius(9.0)
        .fill(srgb_rgba(48, 209, 88, if theme.dark { 0.16 } else { 0.13 }))
        .border(hairline, srgb_rgba(48, 209, 88, 0.45))
        .child(
            el().size(5.0, 5.0)
                .radius(2.5)
                .fill(srgb_rgba(48, 218, 110, 1.0)),
        )
        .child(
            text(ui_theme.tr("Live -> Kit", "实时同步"))
                .font(MacTypography::single_line(MacTextRole::Caption2, true))
                .color(if theme.dark {
                    srgb_rgba(138, 244, 176, 1.0)
                } else {
                    srgb_rgba(16, 118, 58, 1.0)
                }),
        );

    col()
        .key("lab-rack-sticky-header")
        .w_full()
        .px(12.0)
        .pt(10.0)
        .pb(10.0)
        .gap(7.0)
        .border_sides(
            [0.0, 0.0, hairline, 0.0],
            if theme.dark {
                Color::WHITE.alpha(0.12)
            } else {
                Color::BLACK.alpha(0.10)
            },
        )
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(
                    text(ui_theme.tr("Optical & Physics Rack", "光学与物理调参机架"))
                        .font(MacTypography::single_line(MacTextRole::Subheadline, true))
                        .color(pal.label_primary),
                )
                .child(
                    row()
                        .gap(6.0)
                        .center_y()
                        .child(live_sync_badge)
                        .child(reset_btn),
                ),
        )
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    text(ui_theme.tr("Lens", "透镜"))
                        .font(MacTypography::single_line(MacTextRole::Caption1, false))
                        .color(pal.label_secondary)
                        .w(36.0),
                )
                .child(el().grow(1.0).min_w(0.0).child(lock_seg)),
        )
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    text(ui_theme.tr("Time", "倍速"))
                        .font(MacTypography::single_line(MacTextRole::Caption1, false))
                        .color(pal.label_secondary)
                        .w(36.0),
                )
                .child(el().grow(1.0).min_w(0.0).child(ts_seg)),
        )
}

fn build_profile_strip(state: &StudioState, ui_theme: &MacTheme) -> El {
    let theme = &state.theme;
    let hairline = ui_theme.hairline_dip();
    let opt = state.lab_spec.optical;
    let mut prof_strip = row()
        .key("lab-profile-strip")
        .w_full()
        .gap(2.0)
        .padding(2.0)
        .radius(7.0)
        .fill(if theme.dark {
            Color::WHITE.alpha(0.07)
        } else {
            Color::BLACK.alpha(0.05)
        });
    for prof in SurfaceProfile::ALL {
        let sel = opt.profile == prof;
        let (bg, bdr, fg) = neutral_pill_colors(sel, theme);
        prof_strip = prof_strip.child(
            row()
                .key(format!("lab-prof-{}", prof.index()))
                .role("button")
                .label(prof.short_label())
                .grow(1.0)
                .min_w(0.0)
                .h(22.0)
                .center()
                .radius(5.0)
                .fill(bg)
                .border(hairline, bdr)
                .hit()
                .on_press(move |s: &mut StudioState| {
                    s.lab_spec.optical.profile = prof;
                    s.sync_lab_spec_to_kit();
                })
                .child(
                    text(prof.short_label())
                        .font(MacTypography::single_line(MacTextRole::Caption2, sel))
                        .color(fg),
                ),
        );
    }
    prof_strip
}

fn build_drawer0_body(state: &StudioState, ui_theme: &MacTheme) -> El {
    let opt = state.lab_spec.optical;
    let prof_strip = build_profile_strip(state, ui_theme);

    col()
        .w_full()
        .gap(3.0)
        .child(prof_strip)
        .child(build_param_row(
            ui_theme,
            "bezel-width",
            LabParamId::BezelWidthPx,
            ui_theme.tr("Bezel", "倒角宽"),
            opt.bezel_width_px,
            2.0,
            36.0,
            format!("{:.1}px", opt.bezel_width_px),
            |s, v| s.lab_spec.optical.bezel_width_px = v,
        ))
        .child(build_param_row(
            ui_theme,
            "thickness",
            LabParamId::GlassThicknessPx,
            ui_theme.tr("Thick", "厚度"),
            opt.glass_thickness_px,
            0.0,
            48.0,
            format!("{:.1}px", opt.glass_thickness_px),
            |s, v| s.lab_spec.optical.glass_thickness_px = v,
        ))
        .child(build_param_row(
            ui_theme,
            "ior",
            LabParamId::Ior,
            "IOR",
            opt.ior,
            1.0,
            2.2,
            format!("{:.2}", opt.ior),
            |s, v| s.lab_spec.optical.ior = v,
        ))
        .child(build_param_row(
            ui_theme,
            "lip-mix",
            LabParamId::LipMix,
            "Lip Mix",
            opt.lip_mix,
            0.0,
            1.2,
            format!("{:.2}", opt.lip_mix),
            |s, v| s.lab_spec.optical.lip_mix = v,
        ))
        .child(build_param_row(
            ui_theme,
            "frost-blur",
            LabParamId::FrostBlurDip,
            ui_theme.tr("Blur", "模糊"),
            opt.frost_blur_dip,
            0.0,
            48.0,
            format!("{:.1}pt", opt.frost_blur_dip),
            |s, v| s.lab_spec.optical.frost_blur_dip = v,
        ))
        .child(build_param_row(
            ui_theme,
            "frost-mix",
            LabParamId::FrostMix,
            ui_theme.tr("Frost", "雾度"),
            opt.frost_mix,
            0.0,
            1.0,
            format!("{:.2}", opt.frost_mix),
            |s, v| s.lab_spec.optical.frost_mix = v,
        ))
        .child(build_param_row(
            ui_theme,
            "tint-alpha",
            LabParamId::TintAlpha,
            ui_theme.tr("Tint", "底色"),
            opt.tint_alpha,
            0.0,
            0.96,
            format!("{:.2}", opt.tint_alpha),
            |s, v| s.lab_spec.optical.tint_alpha = v,
        ))
        .child(build_param_row(
            ui_theme,
            "squircle-n",
            LabParamId::SquircleN,
            "Squircle n",
            opt.squircle_n,
            2.0,
            5.0,
            format!("{:.1}", opt.squircle_n),
            |s, v| s.lab_spec.optical.squircle_n = v,
        ))
}

fn build_drawer1_body(state: &StudioState, ui_theme: &MacTheme) -> El {
    let opt = state.lab_spec.optical;
    col()
        .w_full()
        .gap(3.0)
        .child(build_param_row(
            ui_theme,
            "dispersion",
            LabParamId::Dispersion,
            ui_theme.tr("Disperse", "色散"),
            opt.dispersion,
            0.0,
            0.25,
            format!("{:.3}", opt.dispersion),
            |s, v| s.lab_spec.optical.dispersion = v,
        ))
        .child(build_param_row(
            ui_theme,
            "light-angle",
            LabParamId::LightAngleDeg,
            ui_theme.tr("Angle", "光角"),
            opt.light_angle_deg,
            -180.0,
            180.0,
            format!("{:+.0}°", opt.light_angle_deg),
            |s, v| s.lab_spec.optical.light_angle_deg = v,
        ))
        .child(build_param_row(
            ui_theme,
            "spec-opacity",
            LabParamId::SpecularOpacity,
            ui_theme.tr("Specular", "清漆"),
            opt.specular_opacity,
            0.0,
            1.0,
            format!("{:.2}", opt.specular_opacity),
            |s, v| s.lab_spec.optical.specular_opacity = v,
        ))
        .child(build_param_row(
            ui_theme,
            "spec-falloff",
            LabParamId::SpecularFalloff,
            ui_theme.tr("Falloff", "锐度"),
            opt.specular_falloff,
            1.5,
            12.0,
            format!("{:.1}", opt.specular_falloff),
            |s, v| s.lab_spec.optical.specular_falloff = v,
        ))
        .child(build_param_row(
            ui_theme,
            "spec-sat",
            LabParamId::SpecularSaturation,
            ui_theme.tr("Chroma", "色度"),
            opt.specular_saturation,
            1.0,
            8.0,
            format!("{:.1}x", opt.specular_saturation),
            |s, v| s.lab_spec.optical.specular_saturation = v,
        ))
        .child(build_param_row(
            ui_theme,
            "opp-rim",
            LabParamId::OppositeRimGain,
            ui_theme.tr("BackRim", "背光"),
            opt.opposite_rim_gain,
            0.0,
            1.0,
            format!("{:.2}", opt.opposite_rim_gain),
            |s, v| s.lab_spec.optical.opposite_rim_gain = v,
        ))
}

fn build_drawer2_body(state: &StudioState, ui_theme: &MacTheme) -> El {
    let phys = state.lab_spec.physics;
    col()
        .w_full()
        .gap(3.0)
        .child(build_param_row(
            ui_theme,
            "press-resp",
            LabParamId::PressResponseS,
            ui_theme.tr("Press T", "按压周期"),
            phys.press_response_s,
            0.05,
            0.60,
            format!("{:.2}s", phys.press_response_s),
            |s, v| s.lab_spec.physics.press_response_s = v,
        ))
        .child(build_param_row(
            ui_theme,
            "press-damp",
            LabParamId::PressDamping,
            ui_theme.tr("Press ζ", "按压阻尼"),
            phys.press_damping,
            0.25,
            1.20,
            format!("{:.2}", phys.press_damping),
            |s, v| s.lab_spec.physics.press_damping = v,
        ))
        .child(build_param_row(
            ui_theme,
            "settle-resp",
            LabParamId::SettleResponseS,
            ui_theme.tr("Settle T", "收敛周期"),
            phys.settle_response_s,
            0.08,
            0.80,
            format!("{:.2}s", phys.settle_response_s),
            |s, v| s.lab_spec.physics.settle_response_s = v,
        ))
        .child(build_param_row(
            ui_theme,
            "settle-damp",
            LabParamId::SettleDamping,
            ui_theme.tr("Settle ζ", "收敛阻尼"),
            phys.settle_damping,
            0.25,
            1.20,
            format!("{:.2}", phys.settle_damping),
            |s, v| s.lab_spec.physics.settle_damping = v,
        ))
        .child(build_param_row(
            ui_theme,
            "lens-expand",
            LabParamId::LensExpandScale,
            ui_theme.tr("Expand", "透镜膨胀"),
            phys.lens_expand_scale,
            1.10,
            2.00,
            format!("{:.2}x", phys.lens_expand_scale),
            |s, v| s.lab_spec.physics.lens_expand_scale = v,
        ))
        .child(build_param_row(
            ui_theme,
            "vel-stretch",
            LabParamId::VelocityStretch,
            ui_theme.tr("Stretch", "速度拉伸"),
            phys.velocity_stretch,
            0.0,
            0.35,
            format!("{:.2}", phys.velocity_stretch),
            |s, v| s.lab_spec.physics.velocity_stretch = v,
        ))
        .child(build_param_row(
            ui_theme,
            "rubber-lim",
            LabParamId::RubberLimit,
            ui_theme.tr("BandLim", "拉筋上限"),
            phys.rubber_limit,
            0.02,
            0.25,
            format!("{:.2}", phys.rubber_limit),
            |s, v| s.lab_spec.physics.rubber_limit = v,
        ))
        .child(build_param_row(
            ui_theme,
            "rubber-coeff",
            LabParamId::RubberCoeff,
            ui_theme.tr("BandK", "拉筋系数"),
            phys.rubber_coeff,
            0.05,
            0.65,
            format!("{:.2}", phys.rubber_coeff),
            |s, v| s.lab_spec.physics.rubber_coeff = v,
        ))
        .child(build_param_row(
            ui_theme,
            "jelly-damp",
            LabParamId::JellyDamping,
            ui_theme.tr("Jelly ζ", "果冻阻尼"),
            phys.jelly_damping,
            0.22,
            1.00,
            format!("{:.2}", phys.jelly_damping),
            |s, v| s.lab_spec.physics.jelly_damping = v,
        ))
        .child(build_param_row(
            ui_theme,
            "liquid-merge",
            LabParamId::LiquidMergePx,
            ui_theme.tr("Merge", "液桥融合"),
            phys.liquid_merge_px,
            0.0,
            48.0,
            format!("{:.0}px", phys.liquid_merge_px),
            |s, v| s.lab_spec.physics.liquid_merge_px = v,
        ))
}

fn build_rack_sticky_footer(theme: &MacTheme, ui_theme: &MacTheme) -> El {
    let hairline = ui_theme.hairline_dip();
    let copy_btn = MacButton::new(ui_theme.tr("Copy Rust", "复制 Rust 常量"))
        .key("lab-copy-rust-btn")
        .size(ControlSize::Small)
        .on_press_tx(|s: &mut StudioState, tx: &mut Tx| {
            let code = s.lab_spec.to_rust_constants_snippet();
            tx.copy(code);
            let msg = s
                .theme
                .tr("Copied Rust constant", "已复制 Rust 常量")
                .to_owned();
            s.set_lab_toast(msg);
        })
        .build(ui_theme);

    let save_btn = MacButton::new(ui_theme.tr("Save Config", "保存至 motion_config"))
        .key("lab-save-config-btn")
        .size(ControlSize::Small)
        .on_press(|s: &mut StudioState| {
            if let Err(err) = s.save_lab_preset_to_motion_config() {
                s.set_lab_toast(format!("Save failed: {err}"));
            }
        })
        .build(ui_theme);

    row()
        .key("lab-rack-sticky-footer")
        .w_full()
        .h(46.0)
        .px(12.0)
        .gap(8.0)
        .center_y()
        .border_sides(
            [hairline, 0.0, 0.0, 0.0],
            if theme.dark {
                Color::WHITE.alpha(0.12)
            } else {
                Color::BLACK.alpha(0.10)
            },
        )
        .child(el().grow(1.0).min_w(0.0).child(copy_btn))
        .child(el().grow(1.0).min_w(0.0).child(save_btn))
}

pub(super) fn build_right_tuning_rack(state: &StudioState) -> El {
    let theme = &state.theme;
    let ui_theme = theme
        .with_size(ControlSize::Small)
        .with_context(SurfaceContext::ContentArea);
    let pal = ui_theme.palette();
    let hairline = ui_theme.hairline_dip();

    let sticky_header = build_rack_sticky_header(state, &ui_theme);
    let drawer0_body = build_drawer0_body(state, &ui_theme);
    let drawer1_body = build_drawer1_body(state, &ui_theme);
    let drawer2_body = build_drawer2_body(state, &ui_theme);

    let scroll_body = col()
        .w_full()
        .px(12.0)
        .py(8.0)
        .gap(10.0)
        .child(build_drawer(
            &ui_theme,
            0,
            state.lab_drawer_open[0],
            ui_theme.tr("Surface & Refraction", "曲面与折射光学"),
            drawer0_body,
        ))
        .child(build_drawer(
            &ui_theme,
            1,
            state.lab_drawer_open[1],
            ui_theme.tr("Clear-Coat & Dispersion", "清漆高光与色散"),
            drawer1_body,
        ))
        .child(build_drawer(
            &ui_theme,
            2,
            state.lab_drawer_open[2],
            ui_theme.tr("Spring & Rubber-Band", "弹簧刚度与橡皮筋"),
            drawer2_body,
        ))
        .child(
            text(ui_theme.tr(
                "Tip: Double-click any row to reset · Hold ⌥ for 0.25x fine scrub",
                "提示：双击参数行单项复位默认值 · 按住 ⌥ 0.25x 精调",
            ))
            .font(MacTypography::style(MacTextRole::Caption2, false))
            .color(pal.label_tertiary)
            .wrap(),
        )
        .child(spacer().h(10.0));

    let scroller = MacScrollArea::new("lab-rack-scroll", scroll_body)
        .state(&state.lab_rack_scroll)
        .edge_style(ScrollEdgeStyle::Soft)
        .grow(1.0)
        .build(&ui_theme);

    let sticky_footer = build_rack_sticky_footer(theme, &ui_theme);

    let (top_bg, bot_bg, div_c) = if theme.reduce_transparency {
        if theme.dark {
            (
                srgb_rgba(24, 26, 33, 0.98),
                srgb_rgba(20, 22, 28, 0.98),
                Color::WHITE.alpha(0.20),
            )
        } else {
            (
                srgb_rgba(248, 249, 252, 0.98),
                srgb_rgba(242, 244, 249, 0.98),
                Color::BLACK.alpha(0.16),
            )
        }
    } else if theme.dark {
        (
            srgb_rgba(22, 25, 36, 0.72),
            srgb_rgba(14, 17, 26, 0.78),
            Color::WHITE.alpha(0.12),
        )
    } else {
        (
            srgb_rgba(255, 255, 255, 0.80),
            srgb_rgba(246, 248, 253, 0.74),
            Color::BLACK.alpha(0.10),
        )
    };

    let mut rack = col()
        .key("lab-tuning-rack")
        .motion(Spring::NONE)
        .w(LAB_RACK_WIDTH_DIP)
        .h_full()
        .min_h(0.0)
        .gradient(top_bg, bot_bg)
        .border_sides([0.0, 0.0, 0.0, hairline], div_c)
        .child(sticky_header)
        .child(scroller)
        .child(sticky_footer);

    if !theme.reduce_transparency && theme.backdrop_mode == GlassBackdropMode::InWindowBlur {
        rack = rack.backdrop_blur(20.0);
    }
    rack
}

fn build_drawer(theme: &MacTheme, idx: usize, open: bool, title: &str, body: El) -> El {
    let pal = theme.palette();
    let chevron = if open {
        &MacIcon::CHEVRON_DOWN
    } else {
        &MacIcon::CHEVRON_RIGHT
    };
    let header = row()
        .key(format!("lab-drawer-{idx}"))
        .role("button")
        .label(title)
        .w_full()
        .h(24.0)
        .gap(5.0)
        .center_y()
        .hit()
        .on_press(move |s: &mut StudioState| {
            s.lab_drawer_open[idx] = !s.lab_drawer_open[idx];
        })
        .child(icon(chevron, 10.0).color(pal.label_secondary).a11y_hidden())
        .child(
            text(title)
                .font(MacTypography::single_line(MacTextRole::Caption1, true))
                .color(pal.label_primary),
        );

    let mut group = col().w_full().gap(4.0).child(header);
    if open {
        group = group.child(body);
    }
    group
}

#[allow(clippy::too_many_arguments)]
fn build_param_row(
    theme: &MacTheme,
    slug: &str,
    param_id: LabParamId,
    label_txt: &str,
    value: f32,
    min: f32,
    max: f32,
    formatted: String,
    apply: fn(&mut StudioState, f32),
) -> El {
    let pal = theme.palette();
    let slider = MacSlider::new(format!("lab-sl-{slug}"), value)
        .range(min..=max)
        .width(136.0)
        .size(ControlSize::Mini)
        .label(label_txt)
        .hide_label()
        .on_change(move |s: &mut StudioState, next, _| {
            apply(s, next.clamp(min, max));
            s.sync_lab_spec_to_kit();
        })
        .build(theme);

    let label_btn = row()
        .key(format!("lab-param-row-{slug}"))
        .role("button")
        .label(label_txt)
        .w(66.0)
        .h(28.0)
        .center_y()
        .hit()
        .on_press(move |s: &mut StudioState| {
            s.handle_lab_param_row_click(param_id);
        })
        .child(
            text(label_txt)
                .font(MacTypography::single_line(MacTextRole::Caption1, false))
                .color(pal.label_secondary),
        );

    let value_btn = row()
        .key(format!("lab-param-val-{slug}"))
        .w(54.0)
        .h(28.0)
        .justify_end()
        .center_y()
        .hit()
        .on_press(move |s: &mut StudioState| {
            s.handle_lab_param_row_click(param_id);
        })
        .child(
            text(formatted)
                .font(MacTypography::single_line(MacTextRole::Caption1, false).tabular_nums())
                .color(pal.label_primary),
        );

    row()
        .w_full()
        .h(28.0)
        .gap(6.0)
        .center_y()
        .child(label_btn)
        .child(el().grow(1.0).min_w(0.0).center_y().child(slider))
        .child(value_btn)
}


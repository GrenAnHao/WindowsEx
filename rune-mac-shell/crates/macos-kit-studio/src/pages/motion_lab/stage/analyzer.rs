//! Lower Split: 2D Cross-Section 17-Ray Snell + Shader 5-View & Oscilloscope.

use macos_kit::tokens::colors::srgb_rgba;
use macos_kit::tokens::typography::{MacTextRole, MacTextStyleExt, MacTypography};
use macos_kit::{MacLanguage, MacTheme};
use rune::{Color, El, col, el, row, text};
use shell_ui::optical_lab::{LabSpecimenKind, ShaderDebugView};

use crate::state::StudioState;

use super::super::layout::{lab_panel_card, neutral_pill_colors};
use super::super::plots::{render_cross_section_pixels, render_oscilloscope_pixels};

pub(in super::super) fn build_lower_analyzer_split(state: &StudioState) -> El {
    let left_card = build_cross_section_card(state);
    let right_card = build_oscilloscope_card(state);

    row()
        .key("lab-lower-analyzer-split")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(12.0)
        .child(left_card)
        .child(right_card)
}

fn legend_dot(theme: &MacTheme, col_rgba: Color, lbl: &str) -> El {
    let pal = theme.palette();
    row()
        .gap(4.0)
        .center_y()
        .child(el().size(7.0, 7.0).radius(3.5).fill(col_rgba))
        .child(
            text(lbl)
                .font(MacTypography::single_line(MacTextRole::Caption2, false))
                .color(pal.label_secondary),
        )
}

fn build_cross_section_card(state: &StudioState) -> El {
    let theme = &state.theme;
    let pal = theme.palette();
    let trace_pixels = render_cross_section_pixels(state, 660, 460);

    let opt = state.lab_spec.optical;
    let cross_footer = text(format!(
        "{} · IOR {:.2} · Bezel {:.0}px · Thick {:.0}px",
        opt.profile.short_label(),
        opt.ior,
        opt.bezel_width_px,
        opt.glass_thickness_px,
    ))
    .font(MacTypography::single_line(MacTextRole::Caption2, false).tabular_nums())
    .color(pal.label_secondary);

    let cross_inner = col()
        .w_full()
        .h_full()
        .padding(10.0)
        .gap(6.0)
        .child(
            row()
                .w_full()
                .h(20.0)
                .justify_between()
                .center_y()
                .child(
                    text(theme.tr("2D Cross-Section & Snell Rays", "2D 横截面 & 17 光束光追"))
                        .font(MacTypography::single_line(MacTextRole::Subheadline, true))
                        .color(pal.label_primary),
                )
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(legend_dot(
                            theme,
                            srgb_rgba(56, 224, 255, 1.0),
                            theme.tr("Magnify", "凸聚放大"),
                        ))
                        .child(legend_dot(
                            theme,
                            srgb_rgba(255, 168, 48, 1.0),
                            theme.tr("Diverge", "凹散微缩"),
                        )),
                ),
        )
        .child(
            el().key("lab-cross-section-canvas")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .radius(8.0)
                .clip_rounded(8.0)
                .child(el().w_full().h_full().pixels(&trace_pixels)),
        )
        .child(row().w_full().h(16.0).center_y().child(cross_footer));

    lab_panel_card("lab-cross-section-card", theme, cross_inner)
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .h_full()
}

fn build_debug_view_seg(state: &StudioState) -> El {
    let theme = &state.theme;
    let zh = theme.language == MacLanguage::Zh;
    let hairline = theme.hairline_dip();
    let mut debug_seg = row()
        .key("lab-debug-view-seg")
        .w_full()
        .gap(2.0)
        .padding(2.0)
        .radius(7.0)
        .continuous_corners()
        .fill(if theme.reduce_transparency {
            if theme.dark {
                srgb_rgba(34, 38, 48, 0.98)
            } else {
                srgb_rgba(232, 235, 242, 0.98)
            }
        } else if theme.dark {
            Color::WHITE.alpha(0.07)
        } else {
            Color::BLACK.alpha(0.06)
        });
    for view in ShaderDebugView::ALL {
        let sel = state.lab_debug_view == view;
        let (bg, bdr, fg) = neutral_pill_colors(sel, theme);
        debug_seg = debug_seg.child(
            row()
                .key(format!("lab-dbg-{}", view.index()))
                .role("button")
                .label(view.label(zh))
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
                    s.lab_debug_view = view;
                })
                .child(
                    text(view.label(zh))
                        .font(MacTypography::single_line(MacTextRole::Caption1, sel))
                        .color(fg),
                ),
        );
    }
    debug_seg
}

fn build_oscilloscope_card(state: &StudioState) -> El {
    let theme = &state.theme;
    let pal = theme.palette();
    let debug_seg = build_debug_view_seg(state);

    let osc_pixels = render_oscilloscope_pixels(state, 660, 440);
    let (lbl_pos, lbl_active, lbl_target) = if state.lab_specimen == LabSpecimenKind::FreeLens {
        ("stretchX", "press", "stretchY")
    } else {
        ("pos", "active", "target")
    };
    let osc_telemetry = row()
        .key("lab-osc-telemetry")
        .w_full()
        .h(18.0)
        .justify_between()
        .center_y()
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(legend_dot(theme, srgb_rgba(52, 208, 255, 1.0), lbl_pos))
                .child(legend_dot(theme, srgb_rgba(48, 218, 130, 1.0), lbl_active))
                .child(legend_dot(
                    theme,
                    srgb_rgba(160, 168, 184, 0.8),
                    lbl_target,
                )),
        )
        .child(
            text(format!(
                "Peak +{:.1}% · Settle {:.0}ms",
                state.lab_osc.peak_overshoot_pct, state.lab_osc.settling_time_ms
            ))
            .font(MacTypography::single_line(MacTextRole::Caption2, true).tabular_nums())
            .color(pal.label_primary),
        );

    let right_inner = col()
        .w_full()
        .h_full()
        .padding(10.0)
        .gap(6.0)
        .child(debug_seg)
        .child(
            el().key("lab-oscilloscope-canvas")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .radius(8.0)
                .clip_rounded(8.0)
                .child(el().w_full().h_full().pixels(&osc_pixels)),
        )
        .child(osc_telemetry);

    lab_panel_card("lab-oscilloscope-card", theme, right_inner)
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .h_full()
}

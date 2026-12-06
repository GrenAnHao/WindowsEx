//! Upper Split (`348 DIP`): 1x Real Interactive Stage + 4x Nearest Texel Loupe.

use macos_kit::icons::MacIcon;
use macos_kit::tokens::colors::srgb_rgba;
use macos_kit::tokens::typography::{MacTextRole, MacTextStyleExt, MacTypography};
use macos_kit::MacLanguage;
use rune::{Color, El, col, el, icon, row, text};
use shell_ui::optical_lab::{
    LabRenderOutput, LabSpecimenKind, PopoverArrowAlign, PopoverArrowSide, ShaderDebugView,
    render_pure_backdrop_pixels,
};

use crate::state::StudioState;

use super::super::layout::{
    LAB_LOUPE_DISPLAY_DIP, LAB_STAGE_DISPLAY_DIP, lab_panel_card, neutral_pill_colors,
};
use super::drag::handle_stage_drag;
use super::specimen_widgets::{build_real_stage_widget, build_stage_status_badge};

pub(in super::super) fn build_upper_stage_split(
    state: &StudioState,
    render_out: Option<&LabRenderOutput>,
) -> El {
    let left_card = build_upper_left_card(state, render_out);
    let right_card = build_upper_loupe_card(state, render_out);

    row()
        .key("lab-upper-stage-split")
        .w_full()
        .h(348.0)
        .gap(12.0)
        .child(left_card)
        .child(right_card)
}

fn build_stage_header_right(state: &StudioState) -> El {
    let theme = &state.theme;
    let zh = theme.language == MacLanguage::Zh;
    let hairline = theme.hairline_dip();

    if state.lab_specimen == LabSpecimenKind::Popover12Way {
        let mut side_grp = row().key("lab-popover-12way-sides").gap(2.0).center_y();
        for (i, side) in PopoverArrowSide::SIDES_4.iter().copied().enumerate() {
            let sel = state.lab_popover_side == side;
            let (bg, bdr, fg) = neutral_pill_colors(sel, theme);
            side_grp = side_grp.child(
                row()
                    .key(format!("lab-pop-side-{i}"))
                    .role("button")
                    .label(side.short_label(zh))
                    .h(20.0)
                    .px(6.0)
                    .center()
                    .radius(5.0)
                    .fill(bg)
                    .border(hairline, bdr)
                    .hit()
                    .on_press(move |s: &mut StudioState| {
                        s.lab_popover_side = side;
                        s.lab_loupe_focus = None;
                    })
                    .child(
                        text(side.short_label(zh))
                            .font(MacTypography::single_line(MacTextRole::Caption2, sel))
                            .color(fg),
                    ),
            );
        }
        let mut align_grp = row().key("lab-popover-12way-aligns").gap(2.0).center_y();
        for (i, align) in PopoverArrowAlign::ALL.iter().copied().enumerate() {
            let sel = state.lab_popover_align == align;
            let (bg, bdr, fg) = neutral_pill_colors(sel, theme);
            align_grp = align_grp.child(
                row()
                    .key(format!("lab-pop-align-{i}"))
                    .role("button")
                    .label(align.short_label(zh))
                    .h(20.0)
                    .px(6.0)
                    .center()
                    .radius(5.0)
                    .fill(bg)
                    .border(hairline, bdr)
                    .hit()
                    .on_press(move |s: &mut StudioState| {
                        s.lab_popover_align = align;
                        s.lab_loupe_focus = None;
                    })
                    .child(
                        text(align.short_label(zh))
                            .font(MacTypography::single_line(MacTextRole::Caption2, sel))
                            .color(fg),
                    ),
            );
        }
        row()
            .gap(6.0)
            .center_y()
            .child(side_grp)
            .child(align_grp)
    } else if let Some((toast_msg, _)) = &state.lab_toast {
        row()
            .key("lab-inline-toast")
            .gap(4.0)
            .px(7.0)
            .h(20.0)
            .center_y()
            .radius(10.0)
            .fill(srgb_rgba(40, 205, 110, if theme.dark { 0.22 } else { 0.16 }))
            .border(hairline, srgb_rgba(48, 209, 120, 0.55))
            .child(
                icon(&MacIcon::CHECKMARK, 10.0)
                    .color(srgb_rgba(52, 224, 130, 1.0))
                    .a11y_hidden(),
            )
            .child(
                text(toast_msg.clone())
                    .font(MacTypography::single_line(MacTextRole::Caption2, true))
                    .color(if theme.dark {
                        srgb_rgba(140, 245, 182, 1.0)
                    } else {
                        srgb_rgba(16, 118, 58, 1.0)
                    }),
            )
    } else {
        build_stage_status_badge(state, theme)
    }
}

fn build_stage_canvas(state: &StudioState, render_out: Option<&LabRenderOutput>) -> El {
    let theme = &state.theme;
    let pal = theme.palette();
    let hairline = theme.hairline_dip();
    let border_col = if theme.dark {
        Color::WHITE.alpha(0.14)
    } else {
        Color::BLACK.alpha(0.12)
    };

    // - FinalComposite (except FreeLens): REAL interactive `macos-kit` control over crisp backdrop!
    // - FreeLens OR diagnostic channels (SDF / Normal / UV Shift / Specular): offscreen 2-pass GPU
    //   visualizer supporting click-to-leap, drag-to-toss, & ⌥ 0.25x inspection.
    let use_real_stage = state.lab_debug_view == ShaderDebugView::FinalComposite
        && state.lab_specimen != LabSpecimenKind::FreeLens;

    if use_real_stage {
        let backdrop_px = render_pure_backdrop_pixels(state.lab_backdrop, theme.dark);
        let backdrop_el = el()
            .absolute(0.0, 0.0)
            .size(LAB_STAGE_DISPLAY_DIP, LAB_STAGE_DISPLAY_DIP)
            .pixels(&backdrop_px);
        let fg_el = build_real_stage_widget(state);
        el().key("lab-1x-stage-canvas")
            .size(LAB_STAGE_DISPLAY_DIP, LAB_STAGE_DISPLAY_DIP)
            .radius(10.0)
            .continuous_corners()
            .clip_rounded(10.0)
            .border(hairline, border_col)
            .child(backdrop_el)
            .child(fg_el)
    } else {
        let stage_canvas_body = if let Some(out) = render_out {
            el().w(LAB_STAGE_DISPLAY_DIP)
                .h(LAB_STAGE_DISPLAY_DIP)
                .pixels(&out.stage_pixels)
        } else {
            el().w(LAB_STAGE_DISPLAY_DIP)
                .h(LAB_STAGE_DISPLAY_DIP)
                .fill(srgb_rgba(20, 22, 30, 1.0))
                .center()
                .child(
                    text(theme.tr("GPU pipeline unavailable", "离屏 GPU 管线不可用"))
                        .font(MacTypography::single_line(MacTextRole::Caption1, false))
                        .color(pal.label_secondary),
                )
        };

        el().key("lab-1x-stage-canvas")
            .size(LAB_STAGE_DISPLAY_DIP, LAB_STAGE_DISPLAY_DIP)
            .radius(10.0)
            .continuous_corners()
            .clip_rounded(10.0)
            .border(hairline, border_col)
            .hit()
            .on_drag(handle_stage_drag)
            .child(stage_canvas_body)
    }
}

fn build_upper_left_card(state: &StudioState, render_out: Option<&LabRenderOutput>) -> El {
    let theme = &state.theme;
    let pal = theme.palette();
    let stage_header_right = build_stage_header_right(state);
    let stage_canvas = build_stage_canvas(state, render_out);

    let left_card_inner = col()
        .w_full()
        .h_full()
        .padding(10.0)
        .gap(6.0)
        .child(
            row()
                .w_full()
                .h(22.0)
                .justify_between()
                .center_y()
                .child(
                    text(theme.tr("1x Live Stage", "1x 真实组件舞台"))
                        .font(MacTypography::single_line(MacTextRole::Subheadline, true))
                        .color(pal.label_primary),
                )
                .child(stage_header_right),
        )
        .child(el().w_full().grow(1.0).center().child(stage_canvas));

    lab_panel_card("lab-stage-1x-card", theme, left_card_inner)
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .h(348.0)
}

fn build_upper_loupe_card(state: &StudioState, render_out: Option<&LabRenderOutput>) -> El {
    let theme = &state.theme;
    let pal = theme.palette();
    let hairline = theme.hairline_dip();
    let (rgb, duv) = render_out
        .map(|o| (o.crosshair_rgb, o.crosshair_uv_shift_px))
        .unwrap_or(([0, 0, 0], [0.0, 0.0]));

    let loupe_canvas_body = if let Some(out) = render_out {
        el().w(LAB_LOUPE_DISPLAY_DIP)
            .h(LAB_LOUPE_DISPLAY_DIP)
            .pixels(&out.loupe_pixels)
    } else {
        el().w(LAB_LOUPE_DISPLAY_DIP)
            .h(LAB_LOUPE_DISPLAY_DIP)
            .fill(srgb_rgba(20, 22, 30, 1.0))
    };

    let loupe_canvas = el()
        .key("lab-4x-loupe-canvas")
        .size(LAB_LOUPE_DISPLAY_DIP, LAB_LOUPE_DISPLAY_DIP)
        .radius(10.0)
        .continuous_corners()
        .clip_rounded(10.0)
        .border(
            hairline,
            if theme.dark {
                Color::WHITE.alpha(0.16)
            } else {
                Color::BLACK.alpha(0.14)
            },
        )
        .child(loupe_canvas_body);

    let swatch = el()
        .size(10.0, 10.0)
        .radius(3.0)
        .fill(srgb_rgba(rgb[0], rgb[1], rgb[2], 1.0))
        .border(hairline, Color::WHITE.alpha(0.35));

    let telemetry_bar = row()
        .key("lab-loupe-telemetry")
        .w_full()
        .h(18.0)
        .px(4.0)
        .justify_between()
        .center_y()
        .child(
            row()
                .gap(6.0)
                .center_y()
                .child(swatch)
                .child(
                    text(format!("RGB({:3},{:3},{:3})", rgb[0], rgb[1], rgb[2]))
                        .font(
                            MacTypography::single_line(MacTextRole::Caption2, false).tabular_nums(),
                        )
                        .color(pal.label_primary),
                ),
        )
        .child(
            text(format!("ΔUV({:+.1}, {:+.1}) px", duv[0], duv[1]))
                .font(MacTypography::single_line(MacTextRole::Caption2, true).tabular_nums())
                .color(if theme.dark {
                    srgb_rgba(92, 222, 255, 1.0)
                } else {
                    srgb_rgba(0, 114, 212, 1.0)
                }),
        );

    let right_card_inner = col()
        .w_full()
        .h_full()
        .padding(10.0)
        .gap(5.0)
        .child(
            row()
                .w_full()
                .h(22.0)
                .justify_between()
                .center_y()
                .child(
                    text(theme.tr("4x Nearest Loupe", "4x 纹素放大镜"))
                        .font(MacTypography::single_line(MacTextRole::Subheadline, true))
                        .color(pal.label_primary),
                )
                .child(
                    text("90×90 → 4x Nearest")
                        .font(
                            MacTypography::single_line(MacTextRole::Caption2, false).tabular_nums(),
                        )
                        .color(pal.label_tertiary),
                ),
        )
        .child(el().w_full().grow(1.0).center().child(loupe_canvas))
        .child(telemetry_bar);

    lab_panel_card("lab-loupe-4x-card", theme, right_card_inner)
        .w(346.0)
        .h(348.0)
}

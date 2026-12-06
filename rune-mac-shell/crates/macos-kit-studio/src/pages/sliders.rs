//! Sliders & Dials Page: 3-band showcase for all 4 `MacSlider` modes (`Continuous`, `Ticked`,
//! `CenterBiased`, `CenterBiasedTicked` with `MagnifyLens`) and circular `MacDial` (`16..36pt`).

use macos_kit::controls::{BadgeStyle, MacBadge, MacDial, MacSlider, SliderMode};
use macos_kit::tokens::typography::{MacTextRole, MacTextStyleExt, MacTypography};
use macos_kit::{ControlState, SurfaceContext};
use rune::{El, col, row, text};

use crate::bench::{BenchKind, build_alignment_bench, build_refraction_sandbox};
use crate::stage::{
    build_five_size_strip, build_forced_state_row, header_badge_theme, page_header, stage_card,
};
use crate::state::{StudioPageId, StudioState};

/// Renders the Sliders & Dials page.
#[allow(clippy::too_many_lines)]
pub fn build(state: &StudioState) -> El {
    let theme = &state.theme;
    let palette = theme.palette();

    let readout = MacBadge::new(format!(
        "{:.0}% | {} {:.0}/6 | {} {:+.2} | {:.0}°",
        state.slider_continuous * 100.0,
        theme.tr("Tick", "刻度"),
        state.slider_ticked,
        theme.tr("Center", "均衡"),
        state.slider_center,
        state.dial_angle
    ))
    .badge_style(BadgeStyle::Neutral)
    .build(&header_badge_theme(state.backdrop, theme));

    let header = page_header(StudioPageId::Sliders, theme, state.backdrop, Some(readout));

    // Band 1: Live Interactive Demo
    let live_band = stage_card(
        theme.tr("Live Interactive Demo", "实时交互演示"),
        Some(theme.tr(
            "Drag any slider thumb to trigger MagnifyLens swell; press Escape mid-drag to revert.",
            "拖拽滑块触发 MagnifyLens 玻璃放大镜效果；拖拽中按 Esc 可撤销回滚原值。",
        )),
        theme,
        row()
            .w_full()
            .gaps(24.0, 14.0)
            .flex_wrap()
            .items_center()
            .child(
                col()
                    .gap(12.0)
                    .child(
                        row()
                            .gap(12.0)
                            .center_y()
                            .child(
                                MacSlider::new("live-sl-cont", state.slider_continuous)
                                    .label(theme.tr("Continuous", "连续滑块"))
                                    .width(240.0)
                                    .dragging(state.slider_continuous_dragging)
                                    .window_active(state.window_active)
                                    .on_change(|s: &mut StudioState, v, done| {
                                        s.slider_continuous = v;
                                        s.slider_continuous_dragging = !done;
                                        s.set_widget_focus(None);
                                    })
                                    .build(theme),
                            )
                            .child(
                                text(format!("{:.0}%", state.slider_continuous * 100.0))
                                    .font(MacTypography::style(MacTextRole::Callout, true).tabular_nums())
                                    .color(palette.label_secondary),
                            ),
                    )
                    .child(
                        row()
                            .gap(12.0)
                            .center_y()
                            .child(
                                MacSlider::new("live-sl-ticked", state.slider_ticked)
                                    .label(theme.tr("Ticked (7 stops)", "刻度滑块 (7 档)"))
                                    .range(0.0..=6.0)
                                    .mode(SliderMode::Ticked { count: 7 })
                                    .width(240.0)
                                    .dragging(state.slider_ticked_dragging)
                                    .window_active(state.window_active)
                                    .on_change(|s: &mut StudioState, v, done| {
                                        s.slider_ticked = v;
                                        s.slider_ticked_dragging = !done;
                                        s.set_widget_focus(None);
                                    })
                                    .build(theme),
                            )
                            .child(
                                text(format!("{:.0} / 6", state.slider_ticked))
                                    .font(MacTypography::style(MacTextRole::Callout, true).tabular_nums())
                                    .color(palette.label_secondary),
                            ),
                    )
                    .child(
                        row()
                            .gap(12.0)
                            .center_y()
                            .child(
                                MacSlider::new("live-sl-center", state.slider_center)
                                    .label(theme.tr("Center-Biased Balance", "双向中线均衡"))
                                    .range(-1.0..=1.0)
                                    .mode(SliderMode::CenterBiased)
                                    .width(240.0)
                                    .dragging(state.slider_center_dragging)
                                    .window_active(state.window_active)
                                    .on_change(|s: &mut StudioState, v, done| {
                                        s.slider_center = v;
                                        s.slider_center_dragging = !done;
                                        s.set_widget_focus(None);
                                    })
                                    .build(theme),
                            )
                            .child(
                                text(format!("{:+.2}", state.slider_center))
                                    .font(MacTypography::style(MacTextRole::Callout, true).tabular_nums())
                                    .color(palette.label_secondary),
                            ),
                    )
                    .child(
                        row()
                            .gap(12.0)
                            .center_y()
                            .child(
                                MacSlider::new("live-sl-center-ticked", state.slider_center_ticked)
                                    .label(theme.tr(
                                        "Center-Biased + Ticked (7 stops)",
                                        "双向中线 + 刻度 (7 档)",
                                    ))
                                    .range(-1.0..=1.0)
                                    .mode(SliderMode::CenterBiasedTicked { count: 7 })
                                    .width(240.0)
                                    .dragging(state.slider_center_ticked_dragging)
                                    .window_active(state.window_active)
                                    .on_change(|s: &mut StudioState, v, done| {
                                        s.slider_center_ticked = v;
                                        s.slider_center_ticked_dragging = !done;
                                        s.set_widget_focus(None);
                                    })
                                    .build(theme),
                            )
                            .child(
                                text(format!("{:+.2}", state.slider_center_ticked))
                                    .font(MacTypography::style(MacTextRole::Callout, true).tabular_nums())
                                    .color(palette.label_secondary),
                            ),
                    ),
            )
            .child(
                row()
                    .gap(18.0)
                    .center_y()
                    .child(
                        col()
                            .gap(4.0)
                            .items_center()
                            .child(
                                MacDial::new("live-dial-content", state.dial_angle)
                                    .label(theme.tr("Dial (Content)", "旋钮 (内容区)"))
                                    .range(0.0..=360.0)
                                    .context(SurfaceContext::ContentArea)
                                    .window_active(state.window_active)
                                    .on_change(|s: &mut StudioState, v, _| {
                                        s.dial_angle = v;
                                        s.set_widget_focus(None);
                                    })
                                    .build(theme),
                            )
                            .child(
                                text(format!("{:.0}°", state.dial_angle))
                                    .font(MacTypography::style(MacTextRole::Caption1, true).tabular_nums())
                                    .color(palette.label_secondary),
                            ),
                    )
                    .child(
                        col()
                            .gap(4.0)
                            .items_center()
                            .child(
                                MacDial::new("live-dial-glass", state.dial_angle)
                                    .label(theme.tr("Dial (Over-Glass)", "旋钮 (玻璃态)"))
                                    .range(0.0..=360.0)
                                    .context(SurfaceContext::OverGlass)
                                    .window_active(state.window_active)
                                    .on_change(|s: &mut StudioState, v, _| {
                                        s.dial_angle = v;
                                        s.set_widget_focus(None);
                                    })
                                    .build(theme),
                            )
                            .child(
                                text(format!("{:.0}°", state.dial_angle))
                                    .font(MacTypography::style(MacTextRole::Caption1, true).tabular_nums())
                                    .color(palette.label_secondary),
                            ),
                    ),
            ),
    );

    // Band 2: 5-Size Scale Strip — fixed row heights so Continuous, Ticked & Dial align cleanly horizontally
    let scale_band = stage_card(
        theme.tr("5-Size Scale Strip (MacDial 16 / 20 / 24 / 28 / 36pt)", "五档 ControlSize 尺寸梯度（MacDial 16..36pt）"),
        Some(theme.tr(
            "Mini & Small ticked sliders use Apple's vertical tick pointer (8×16 / 10×18); MacDial spans official 16 / 20 / 24 / 28 / 36 DIP diameters.",
            "迷你与小号刻度滑块采用竖向指针（8×16 / 10×18）；MacDial 严格遵循 16 / 20 / 24 / 28 / 36 DIP 官方直径。",
        )),
        theme,
        build_five_size_strip(theme, |sz| {
            col()
                .gap(8.0)
                .items_start()
                .child(
                    row()
                        .h(32.0)
                        .center_y()
                        .child(
                            MacSlider::new(format!("sz-sl-{}", sz.short_label()), 0.6)
                                .label(format!("Continuous {}", sz.short_label()))
                                .hide_label()
                                .size(sz)
                                .width(116.0)
                                .window_active(state.window_active)
                                .build(theme),
                        ),
                )
                .child(
                    row()
                        .h(32.0)
                        .center_y()
                        .child(
                            MacSlider::new(format!("sz-sl-tk-{}", sz.short_label()), 2.0)
                                .label(format!("Ticked {}", sz.short_label()))
                                .hide_label()
                                .size(sz)
                                .range(0.0..=4.0)
                                .mode(SliderMode::Ticked { count: 5 })
                                .width(116.0)
                                .window_active(state.window_active)
                                .build(theme),
                        ),
                )
                .child(
                    row()
                        .h(44.0)
                        .center_y()
                        .child(
                            MacDial::new(format!("sz-dial-{}", sz.short_label()), 120.0)
                                .size(sz)
                                .window_active(state.window_active)
                                .build(theme)
                                .label(format!("Dial {}", sz.short_label())),
                        ),
                )
        }),
    );

    // Band 3: Forced State Matrix
    let matrix_band = stage_card(
        theme.tr("Forced State Matrix (Pressed = MagnifyLens)", "强制状态矩阵（Pressed 展示 MagnifyLens 放大镜）"),
        None,
        theme,
        col()
            .w_full()
            .gap(12.0)
            .child(build_forced_state_row(
                theme.tr("Continuous Slider", "连续滑块"),
                theme,
                |st| {
                    MacSlider::new(format!("mx-sl-cont-{st:?}"), 0.55)
                        .label(format!("Continuous {st:?}"))
                        .hide_label()
                        .width(120.0)
                        .state(st)
                        .dragging(st == ControlState::Pressed)
                        .window_active(state.window_active)
                        .build(theme)
                },
            ))
            .child(build_forced_state_row(
                theme.tr("Ticked Slider", "刻度滑块"),
                theme,
                |st| {
                    MacSlider::new(format!("mx-sl-tick-{st:?}"), 2.0)
                        .label(format!("Ticked {st:?}"))
                        .hide_label()
                        .range(0.0..=4.0)
                        .mode(SliderMode::Ticked { count: 5 })
                        .width(120.0)
                        .state(st)
                        .dragging(st == ControlState::Pressed)
                        .window_active(state.window_active)
                        .build(theme)
                },
            ))
            .child(build_forced_state_row(
                theme.tr("CenterBiased Slider", "双向中线滑块"),
                theme,
                |st| {
                    MacSlider::new(format!("mx-sl-ctr-{st:?}"), 0.45)
                        .label(format!("CenterBiased {st:?}"))
                        .hide_label()
                        .range(-1.0..=1.0)
                        .mode(SliderMode::CenterBiased)
                        .width(120.0)
                        .state(st)
                        .dragging(st == ControlState::Pressed)
                        .window_active(state.window_active)
                        .build(theme)
                },
            ))
            .child(build_forced_state_row(
                theme.tr("MacDial", "圆形旋钮"),
                theme,
                |st| {
                    MacDial::new(format!("mx-dial-{st:?}"), 210.0)
                        .state(st)
                        .window_active(state.window_active)
                        .build(theme)
                        .label(format!("Dial {st:?}"))
                },
            )),
    );

    let alignment_bench = build_alignment_bench(BenchKind::Sliders, state);
    let refraction_lab = build_refraction_sandbox(BenchKind::Sliders, state);

    col()
        .w_full()
        .gap(16.0)
        .child(header)
        .child(alignment_bench)
        .child(refraction_lab)
        .child(live_band)
        .child(scale_band)
        .child(matrix_band)
}

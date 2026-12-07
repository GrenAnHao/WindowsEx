//! Buttons Page: 3-band showcase for all 7 SwiftUI `ButtonRole`s, `MacToggleButton`,
//! `MacIconButton`, and `MacArrowButton` across 5 sizes & forced states.

use macos_kit::controls::{
    ArrowDirection, BadgeStyle, ButtonRole, MacArrowButton, MacBadge, MacButton, MacIconButton,
    MacToggleButton,
};
use macos_kit::icons::MacIcon;
use macos_kit::tokens::sizes::BUTTON_RADIUS;
use macos_kit::tokens::typography::{MacTextRole, MacTextStyleExt, MacTypography};
use rune::{El, col, row, text};

use crate::stage::{
    build_five_size_strip, build_forced_state_row, header_badge_theme, page_header, stage_card,
};
use crate::state::{StudioPageId, StudioState};

/// Renders the Buttons page.
pub fn build(state: &StudioState) -> El {
    let theme = &state.theme;

    let readout = MacBadge::new(format!(
        "{}: {} ({})",
        theme.tr("Clicks", "点击"),
        state.button_clicks,
        state.last_button_role
    ))
    .badge_style(BadgeStyle::Neutral)
    .build(&header_badge_theme(state.backdrop, theme));

    let header = page_header(StudioPageId::Buttons, theme, state.backdrop, Some(readout));

    col()
        .w_full()
        .gap(16.0)
        .child(header)
        .child(build_live_band(state))
        .child(build_scale_band(state))
        .child(build_matrix_band(state))
}

fn build_secondary_buttons_row(state: &StudioState) -> El {
    let theme = &state.theme;
    let palette = theme.palette();
    row()
        .w_full()
        .gaps(12.0, 8.0)
        .flex_wrap()
        .center_y()
        .child(
            MacToggleButton::new(
                if state.toggle_btn_on {
                    theme.tr("Pinned (On)", "已固定 (On)")
                } else {
                    theme.tr("Pin (Off)", "固定 (Off)")
                },
                state.toggle_btn_on,
            )
            .key("live-toggle-btn")
            .icon(&MacIcon::STAR)
            .window_active(state.window_active)
            .on_toggle(|s: &mut StudioState| {
                s.toggle_btn_on = !s.toggle_btn_on;
                s.last_button_role = "ToggleButton".to_owned();
                s.set_widget_focus(None);
            })
            .build(theme),
        )
        .child(
            MacIconButton::new(&MacIcon::PLUS)
                .key("live-icon-sq")
                .label("Add")
                .window_active(state.window_active)
                .on_press(|s: &mut StudioState| {
                    s.button_clicks += 1;
                    s.last_button_role = "IconButton".to_owned();
                    s.set_widget_focus(None);
                })
                .build(theme),
        )
        .child(
            MacIconButton::new(&MacIcon::HEART)
                .key("live-icon-circle")
                .role(ButtonRole::Glass)
                .circular(true)
                .label("Favorite")
                .window_active(state.window_active)
                .on_press(|s: &mut StudioState| {
                    s.button_clicks += 1;
                    s.last_button_role = "IconButton (Glass)".to_owned();
                    s.set_widget_focus(None);
                })
                .build(theme),
        )
        .child(
            row()
                .gap(6.0)
                .center_y()
                .child(
                    MacArrowButton::new(ArrowDirection::Left)
                        .key("live-arrow-left")
                        .window_active(state.window_active)
                        .on_press(|s: &mut StudioState| {
                            s.arrow_step -= 1;
                            s.last_button_role = "Arrow Left".to_owned();
                            s.set_widget_focus(None);
                        })
                        .build(theme),
                )
                .child(
                    MacArrowButton::new(ArrowDirection::Right)
                        .key("live-arrow-right")
                        .window_active(state.window_active)
                        .on_press(|s: &mut StudioState| {
                            s.arrow_step += 1;
                            s.last_button_role = "Arrow Right".to_owned();
                            s.set_widget_focus(None);
                        })
                        .build(theme),
                )
                .child(
                    MacArrowButton::new(ArrowDirection::Up)
                        .window_active(state.window_active)
                        .on_press(|s: &mut StudioState| {
                            s.arrow_step += 10;
                            s.last_button_role = "Arrow Up".to_owned();
                            s.set_widget_focus(None);
                        })
                        .build(theme),
                )
                .child(
                    MacArrowButton::new(ArrowDirection::Down)
                        .window_active(state.window_active)
                        .on_press(|s: &mut StudioState| {
                            s.arrow_step -= 10;
                            s.last_button_role = "Arrow Down".to_owned();
                            s.set_widget_focus(None);
                        })
                        .build(theme),
                )
                .child(
                    MacArrowButton::up_down()
                        .key("live-arrow-updown")
                        .window_active(state.window_active)
                        .on_press(|s: &mut StudioState| {
                            s.arrow_step = 0;
                            s.last_button_role = "Arrow Up/Down".to_owned();
                            s.set_widget_focus(None);
                        })
                        .build(theme),
                )
                .child(
                    text(format!("Step = {}", state.arrow_step))
                        .font(MacTypography::style(MacTextRole::Callout, true).tabular_nums())
                        .color(palette.label_secondary),
                ),
        )
}

fn build_live_band(state: &StudioState) -> El {
    let theme = &state.theme;
    let roles = [
        ("Default", ButtonRole::Default),
        ("Prominent", ButtonRole::Prominent),
        ("Tinted", ButtonRole::Tinted),
        ("Destructive", ButtonRole::Destructive),
        ("Prom. Dest.", ButtonRole::ProminentDestructive),
        ("Borderless", ButtonRole::Borderless),
        ("Glass", ButtonRole::Glass),
    ];

    let mut role_row = row().w_full().gaps(10.0, 8.0).flex_wrap().center_y();
    for (label, role) in roles {
        role_row = role_row.child(
            MacButton::new(label)
                .key(format!("live-btn-{label}"))
                .role(role)
                .window_active(state.window_active)
                .on_press(move |s: &mut StudioState| {
                    s.button_clicks += 1;
                    s.last_button_role = label.to_owned();
                    s.set_widget_focus(None);
                })
                .build(theme),
        );
    }

    stage_card(
        theme.tr("Live Interactive Demo", "实时交互演示"),
        Some(theme.tr(
            "Aligned with SwiftUI / macOS 27.0.2 ButtonRole (deprecated Bordered Colored & Secondary removed).",
            "对齐 SwiftUI / macOS 27.0.2 按钮角色（移除已废弃旧版变体），支持 PressEnergize 按压充能。",
        )),
        theme,
        col()
            .w_full()
            .gap(12.0)
            .child(role_row)
            .child(build_secondary_buttons_row(state)),
    )
}

fn build_scale_band(state: &StudioState) -> El {
    let theme = &state.theme;
    stage_card(
        theme.tr("5-Size Scale Strip (Mini .. ExtraLarge)", "五档 ControlSize 尺寸梯度"),
        Some(theme.tr(
            "Mini/Small/Medium use 4/5/6pt rounded corners; Large/ExtraLarge automatically become full capsules (r=1000).",
            "Mini/Small/Medium 使用 4/5/6pt 圆角；Large 与 ExtraLarge 自动切换为全胶囊形状 (r=1000)。",
        )),
        theme,
        build_five_size_strip(theme, |sz| {
            let r = BUTTON_RADIUS.for_size(sz);
            let tag = if r >= 999.0 { "pill" } else { "rect" };
            col()
                .gap(6.0)
                .items_start()
                .child(
                    MacButton::new(format!("{} ({tag})", sz.short_label()))
                        .role(ButtonRole::Prominent)
                        .size(sz)
                        .window_active(state.window_active)
                        .build(theme),
                )
                .child(
                    row()
                        .gap(6.0)
                        .child(
                            MacButton::new(sz.short_label())
                                .role(ButtonRole::Default)
                                .size(sz)
                                .window_active(state.window_active)
                                .build(theme),
                        )
                        .child(
                            MacArrowButton::new(ArrowDirection::Right)
                                .size(sz)
                                .window_active(state.window_active)
                                .build(theme),
                        ),
                )
        }),
    )
}

fn build_matrix_band(state: &StudioState) -> El {
    let theme = &state.theme;
    stage_card(
        theme.tr("Forced State Matrix", "强制状态矩阵（静息 / 悬停 / 按下 / 聚焦 / 禁用）"),
        None,
        theme,
        col()
            .w_full()
            .gap(12.0)
            .child(build_forced_state_row("Default", theme, |st| {
                MacButton::new("Action")
                    .role(ButtonRole::Default)
                    .state(st)
                    .window_active(state.window_active)
                    .build(theme)
            }))
            .child(build_forced_state_row("Prominent", theme, |st| {
                MacButton::new("Continue")
                    .role(ButtonRole::Prominent)
                    .state(st)
                    .window_active(state.window_active)
                    .build(theme)
            }))
            .child(build_forced_state_row("ProminentDestructive", theme, |st| {
                MacButton::new("Delete")
                    .role(ButtonRole::ProminentDestructive)
                    .state(st)
                    .window_active(state.window_active)
                    .build(theme)
            }))
            .child(build_forced_state_row("Glass & ToggleButton (On)", theme, |st| {
                row()
                    .gap(6.0)
                    .child(
                        MacButton::new("Glass")
                            .role(ButtonRole::Glass)
                            .state(st)
                            .window_active(state.window_active)
                            .build(theme),
                    )
                    .child(
                        MacToggleButton::new("On", true)
                            .state(st)
                            .window_active(state.window_active)
                            .build(theme),
                    )
            })),
    )
}

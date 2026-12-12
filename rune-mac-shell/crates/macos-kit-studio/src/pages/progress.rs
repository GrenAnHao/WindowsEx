//! Progress & Badges Page: 3-band showcase for `MacProgressBar` (`Small` / `Medium` /
//! indeterminate), `MacProgressRing`, 8-blade `MacSpinner`, `MacDisclosureButton` /
//! `MacDisclosureGroup`, `MacBadge`, `MacTag` (removable), `MacKeycap`, and `MacDivider`.

use macos_kit::controls::{
    BadgeStyle, ButtonRole, DividerStyle, KeycapStyle, MacBadge, MacButton, MacDisclosureButton,
    MacDisclosureGroup, MacDivider, MacKeycap, MacProgressBar, MacProgressRing, MacSlider,
    MacSpinner, MacSwitch, MacTag, ProgressBarSize, ProgressRingSize, SliderMode, TagStyle,
};
use macos_kit::icons::MacIcon;
use macos_kit::tokens::colors::MacAccent;
use macos_kit::tokens::typography::{MacTextRole, MacTypography};
use macos_kit::{ControlSize, ControlState, SurfaceContext};
use rune::{El, col, row, text};

use crate::stage::{
    build_five_size_strip, build_forced_state_row, header_badge_theme, inner_bento_panel,
    page_header, stage_card,
};
use crate::state::{StudioPageId, StudioState};

/// Renders the Progress & Badges workbench page.
pub fn build(state: &StudioState) -> El {
    let theme = &state.theme;

    let readout = MacBadge::new(format!(
        "{:.0}% | {}: {}",
        state.progress_value * 100.0,
        theme.tr("Auto", "自动"),
        if state.progress_auto {
            theme.tr("On", "开")
        } else {
            theme.tr("Off", "关")
        }
    ))
    .badge_style(BadgeStyle::Neutral)
    .build(&header_badge_theme(state.backdrop, theme));
    let header = page_header(StudioPageId::Progress, theme, state.backdrop, Some(readout));

    col()
        .key("page-progress-root")
        .w_full()
        .gap(16.0)
        .child(header)
        .child(build_band_live(state))
        .child(build_size_strip(state))
        .child(build_state_matrix(state))
}

fn build_live_controls_row(state: &StudioState) -> El {
    let theme = &state.theme;
    let pct_slider = MacSlider::new("prog-live-slider", state.progress_value)
        .label(theme.tr("Progress Value", "进度数值"))
        .mode(SliderMode::Continuous)
        .width(240.0)
        .on_change(|s: &mut StudioState, v, _| {
            s.progress_auto = false;
            s.progress_value = v.clamp(0.0, 1.0);
            s.set_widget_focus(None);
        })
        .build(theme);

    let auto_sweep = MacSwitch::new(state.progress_auto)
        .key("prog-auto-switch")
        .label(theme.tr("Auto Sweep", "自动步进"))
        .on_toggle(|s: &mut StudioState| {
            s.progress_auto = !s.progress_auto;
            s.set_widget_focus(None);
        })
        .build(theme);

    let step_btn = MacButton::new("+10%")
        .key("prog-step-plus")
        .role(ButtonRole::Default)
        .on_press(|s: &mut StudioState| {
            s.progress_auto = false;
            s.progress_value = if s.progress_value >= 0.99 {
                0.0
            } else {
                (s.progress_value + 0.10).min(1.0)
            };
            s.set_widget_focus(None);
        })
        .build(theme);

    row()
        .gaps(14.0, 8.0)
        .flex_wrap()
        .items_center()
        .child(pct_slider)
        .child(auto_sweep)
        .child(step_btn)
}

fn build_bars_and_rings_row(state: &StudioState) -> El {
    let theme = &state.theme;
    let palette = theme.palette();

    let bars_col = col()
        .gap(10.0)
        .child(
            MacProgressBar::new(Some(state.progress_value))
                .key("prog-bar-medium")
                .bar_size(ProgressBarSize::Medium)
                .width(Some(280.0))
                .label(theme.tr("Medium Determinate", "中号确定进度条"))
                .show_percentage(true)
                .build(theme),
        )
        .child(
            MacProgressBar::new(Some(state.progress_value))
                .key("prog-bar-small")
                .bar_size(ProgressBarSize::Small)
                .width(Some(280.0))
                .label(theme.tr("Small Track (6pt)", "小号细轨 (6pt)"))
                .show_percentage(true)
                .build(theme),
        )
        .child(
            MacProgressBar::new(None)
                .key("prog-bar-indet")
                .bar_size(ProgressBarSize::Medium)
                .width(Some(280.0))
                .label(theme.tr("Indeterminate Sweep", "不确定渐变滑块"))
                .build(theme),
        );

    let rings_row = row()
        .gaps(18.0, 10.0)
        .flex_wrap()
        .items_center()
        .child(
            col()
                .gap(4.0)
                .items_center()
                .child(
                    MacProgressRing::new(Some(state.progress_value))
                        .key("prog-ring-sm")
                        .ring_size(ProgressRingSize::Small)
                        .build(theme),
                )
                .child(
                    text(theme.tr("Small", "小号"))
                        .font(MacTypography::style(MacTextRole::Caption2, false))
                        .color(palette.label_secondary),
                ),
        )
        .child(
            col()
                .gap(4.0)
                .items_center()
                .child(
                    MacProgressRing::new(Some(state.progress_value))
                        .key("prog-ring-lg")
                        .ring_size(ProgressRingSize::Large)
                        .build(theme),
                )
                .child(
                    text(theme.tr("Large", "大号"))
                        .font(MacTypography::style(MacTextRole::Caption2, false))
                        .color(palette.label_secondary),
                ),
        )
        .child(
            col()
                .gap(4.0)
                .items_center()
                .child(
                    MacProgressRing::new(None)
                        .key("prog-ring-indet")
                        .ring_size(ProgressRingSize::Large)
                        .build(theme),
                )
                .child(
                    text(theme.tr("Indet", "不定态"))
                        .font(MacTypography::style(MacTextRole::Caption2, false))
                        .color(palette.label_secondary),
                ),
        )
        .child(
            col()
                .gap(4.0)
                .items_center()
                .child(MacSpinner::new().key("prog-spinner-live").build(theme))
                .child(
                    text(theme.tr("8-Blade", "8 叶加载"))
                        .font(MacTypography::style(MacTextRole::Caption2, false))
                        .color(palette.label_secondary),
                ),
        );

    row()
        .w_full()
        .gaps(16.0, 12.0)
        .flex_wrap()
        .items_start()
        .child(inner_bento_panel("MacProgressBar", true, theme, bars_col))
        .child(inner_bento_panel(
            theme.tr("Rings & 8-Blade Spinner", "环形进度与 8 叶加载"),
            true,
            theme,
            rings_row,
        ))
}

fn build_disclosure_panel(state: &StudioState) -> El {
    let theme = &state.theme;
    let palette = theme.palette();
    col()
        .gap(10.0)
        .child(
            MacDisclosureButton::new(state.disclosure_open)
                .key("prog-disc-btn")
                .label(theme.tr("Show Material Details", "展开材质参数详情"))
                .on_toggle(|s: &mut StudioState| {
                    s.disclosure_open = !s.disclosure_open;
                    s.set_widget_focus(None);
                })
                .build(theme),
        )
        .children(state.disclosure_open.then(|| {
            text(theme.tr(
                "MacDisclosureButton uses a 16×16..20×20 rounded-rect button well (not a bare triangle).",
                "展开按钮严格采用官方圆角矩形底托，而非裸箭头。",
            ))
            .font(MacTypography::style(MacTextRole::Footnote, false))
            .color(palette.label_secondary)
            .wrap()
        }))
        .child(
            MacDisclosureGroup::new(
                theme.tr("OverGlass Disclosure Group", "玻璃浮层展开组"),
                state.disclosure_glass_open,
            )
            .key("prog-disc-group")
            .fill_width(false)
            .context(SurfaceContext::OverGlass)
            .on_toggle(|s: &mut StudioState| {
                s.disclosure_glass_open = !s.disclosure_glass_open;
                s.set_widget_focus(None);
            })
            .child(
                text(theme.tr(
                    "Nested glass group content revealed with SPRING_DISCLOSURE.",
                    "内容区随 SPRING_DISCLOSURE 弹簧展开。",
                ))
                .font(MacTypography::style(MacTextRole::Callout, false))
                .color(palette.label_primary)
                .wrap(),
            )
            .build(theme),
        )
}

fn build_badges_and_tags_panel(state: &StudioState) -> El {
    let theme = &state.theme;
    let badges_row = row()
        .gaps(8.0, 8.0)
        .flex_wrap()
        .child(
            MacBadge::new("Neutral")
                .badge_style(BadgeStyle::Neutral)
                .build(theme),
        )
        .child(
            MacBadge::new("Accent")
                .badge_style(BadgeStyle::Accent)
                .icon(&MacIcon::SPARKLES)
                .build(theme),
        )
        .child(
            MacBadge::new("Subtle")
                .badge_style(BadgeStyle::Subtle)
                .build(theme),
        )
        .child(
            MacBadge::new("Success")
                .badge_style(BadgeStyle::Success)
                .build(theme),
        )
        .child(
            MacBadge::new("Warning")
                .badge_style(BadgeStyle::Warning)
                .build(theme),
        )
        .child(
            MacBadge::new("Destructive")
                .badge_style(BadgeStyle::Destructive)
                .build(theme),
        )
        .child(
            MacBadge::new("OverGlass")
                .badge_style(BadgeStyle::OverGlass)
                .build(theme),
        );

    let mut tag_row = row().gaps(8.0, 8.0).flex_wrap().items_center();
    for (idx, tag_lbl) in state.removable_tags.iter().enumerate() {
        let lbl_owned = tag_lbl.clone();
        let selected = state.tag_selected == idx;
        let tint = match idx % 4 {
            0 => TagStyle::Tinted(MacAccent::Blue),
            1 => TagStyle::Tinted(MacAccent::Purple),
            2 => TagStyle::Outline,
            _ => TagStyle::Neutral,
        };
        tag_row = tag_row.child(
            MacTag::new(lbl_owned)
                .key(format!("prog-tag-{idx}"))
                .tag_style(tint)
                .selected(selected)
                .removable(state.removable_tags.len() > 1)
                .on_press(move |s: &mut StudioState| {
                    s.set_widget_focus(None);
                    s.tag_selected = idx;
                })
                .on_remove(move |s: &mut StudioState| {
                    s.set_widget_focus(None);
                    if idx < s.removable_tags.len() {
                        s.removable_tags.remove(idx);
                        if s.tag_selected >= s.removable_tags.len() && !s.removable_tags.is_empty() {
                            s.tag_selected = s.removable_tags.len() - 1;
                        }
                    }
                })
                .build(theme),
        );
    }
    if state.removable_tags.len() < 4 {
        tag_row = tag_row.child(
            MacButton::new(theme.tr("Reset Tags", "重置标签"))
                .key("prog-tag-reset")
                .size(ControlSize::Small)
                .role(ButtonRole::Default)
                .on_press(|s: &mut StudioState| {
                    s.set_widget_focus(None);
                    s.removable_tags = vec![
                        "SwiftUI".to_owned(),
                        "Liquid Glass".to_owned(),
                        "Tahoe 27.0.2".to_owned(),
                        "Zero Win32".to_owned(),
                    ];
                    s.tag_selected = 0;
                })
                .build(theme),
        );
    }

    inner_bento_panel(
        "MacBadge (7 Styles) & MacTag (Removable)",
        false,
        theme,
        col().gap(10.0).child(badges_row).child(tag_row),
    )
}

fn build_keycaps_and_dividers_panel(state: &StudioState) -> El {
    let theme = &state.theme;
    let keycaps_row = row()
        .gaps(10.0, 8.0)
        .flex_wrap()
        .items_center()
        .child(
            MacKeycap::new(&["⌘", "⇧", "K"])
                .keycap_style(KeycapStyle::Surface)
                .build(theme),
        )
        .child(
            MacKeycap::new(&["⌥", "Space"])
                .keycap_style(KeycapStyle::Translucent)
                .build(theme),
        )
        .child(
            MacKeycap::new(&["Esc"])
                .keycap_style(KeycapStyle::Ghost)
                .build(theme),
        );

    let dividers_block = col()
        .w_full()
        .gap(8.0)
        .child(
            MacDivider::horizontal()
                .divider_style(DividerStyle::Hairline)
                .build(theme),
        )
        .child(
            MacDivider::horizontal()
                .divider_style(DividerStyle::Inset)
                .build(theme),
        )
        .child(
            row()
                .h(20.0)
                .gap(12.0)
                .items_center()
                .child(
                    rune::el().w(180.0).child(
                        MacDivider::horizontal()
                            .divider_style(DividerStyle::Strong)
                            .build(theme),
                    ),
                )
                .child(
                    MacDivider::vertical()
                        .divider_style(DividerStyle::Strong)
                        .build(theme),
                ),
        );

    inner_bento_panel(
        "MacKeycap & MacDivider",
        false,
        theme,
        col().gap(10.0).child(keycaps_row).child(dividers_block),
    )
}

fn build_band_live(state: &StudioState) -> El {
    let theme = &state.theme;
    stage_card(
        theme.tr(
            "Band 1 — Live Progress, Disclosure, Badges, Tags & Keycaps",
            "第一区 — 实时进度、展开、徽章、标签与键帽",
        ),
        Some(theme.tr(
            "Adjust the progress scrubber or toggle Auto Sweep to inspect determinate tracks, 8-blade spinner rotation, and removable tags.",
            "拖动进度条或开启自动步进观察确定进度、8 叶加载旋转、圆角展开以及可移除标签。",
        )),
        theme,
        col()
            .w_full()
            .gap(14.0)
            .child(build_live_controls_row(state))
            .child(build_bars_and_rings_row(state))
            .child(build_disclosure_panel(state))
            .child(build_badges_and_tags_panel(state))
            .child(build_keycaps_and_dividers_panel(state)),
    )
}

fn build_size_strip(state: &StudioState) -> El {
    let theme = &state.theme;
    stage_card(
        theme.tr(
            "Band 2 — 5-Size ControlSize Scale Strip",
            "第二区 — 5 档尺寸阶梯 (Mini .. ExtraLarge)",
        ),
        None,
        theme,
        col()
            .w_full()
            .gap(14.0)
            .child(build_five_size_strip(theme, |sz| {
                MacProgressBar::new(Some(state.progress_value))
                    .key(format!("prog-sz-bar-{}", sz.mode_name()))
                    .size(sz)
                    .width(Some(110.0))
                    .build(theme)
            }))
            .child(build_five_size_strip(theme, |sz| {
                row()
                    .gap(8.0)
                    .items_center()
                    .child(
                        MacSpinner::new()
                            .key(format!("prog-sz-spin-{}", sz.mode_name()))
                            .size(sz)
                            .build(theme),
                    )
                    .child(
                        MacDisclosureButton::new(true)
                            .key(format!("prog-sz-disc-{}", sz.mode_name()))
                            .size(sz)
                            .build(theme),
                    )
                    .child(
                        MacBadge::new(sz.mode_name())
                            .key(format!("prog-sz-badge-{}", sz.mode_name()))
                            .size(sz)
                            .badge_style(BadgeStyle::Accent)
                            .build(theme),
                    )
                    .child(
                        MacKeycap::new(&["⌘K"])
                            .key(format!("prog-sz-key-{}", sz.mode_name()))
                            .size(sz)
                            .build(theme),
                    )
            })),
    )
}

fn build_state_matrix(state: &StudioState) -> El {
    let theme = &state.theme;
    stage_card(
        theme.tr(
            "Band 3 — Forced State Matrix (Rest / Hover / Pressed / Focus / Disabled)",
            "第三区 — 5 态强制矩阵",
        ),
        None,
        theme,
        col()
            .w_full()
            .gap(12.0)
            .child(build_forced_state_row("MacDisclosureButton", theme, |st| {
                MacDisclosureButton::new(st == ControlState::Pressed)
                    .key(format!("prog-mat-disc-{st:?}"))
                    .label("Details")
                    .state(st)
                    .build(theme)
            }))
            .child(build_forced_state_row("MacTag", theme, |st| {
                MacTag::new("Glass")
                    .key(format!("prog-mat-tag-{st:?}"))
                    .tag_style(TagStyle::Tinted(theme.accent))
                    .selected(st == ControlState::Pressed)
                    .state(st)
                    .build(theme)
            }))
            .child(build_forced_state_row("MacBadge", theme, |st| {
                MacBadge::new("Status")
                    .key(format!("prog-mat-badge-{st:?}"))
                    .badge_style(BadgeStyle::Accent)
                    .state(st)
                    .build(theme)
            })),
    )
}

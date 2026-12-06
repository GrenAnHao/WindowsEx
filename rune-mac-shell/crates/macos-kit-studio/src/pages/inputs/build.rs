//! Assembles the Inputs & Steppers workbench page from its section cards.

use macos_kit::controls::{BadgeStyle, MacBadge};
use macos_kit::tokens::typography::{MacTextRole, MacTypography};
use rune::{El, col, text};

use crate::bench::{BenchKind, build_alignment_bench, build_refraction_sandbox};
use crate::stage::{header_badge_theme, inner_bento_panel, page_header, stage_card};
use crate::state::{StudioPageId, StudioState};

use super::fields::build_fields_grid;
use super::pickers_wells::{
    build_menus_row, build_segmented_row, build_steppers_row, build_wells_row,
};
use super::scale_and_matrix::{build_size_strip, build_state_matrix};
use super::three_state::build_three_state_input_showcase;

/// Renders the Inputs & Steppers workbench page (`overlay_layer` receives live popup menus).
pub fn build(state: &StudioState, overlay_layer: &mut Vec<El>) -> El {
    let theme = &state.theme;
    let palette = theme.palette();

    let focused_badge_text = match state.focus.focused() {
        Some(id) => format!("{}: {}", theme.tr("Focused", "焦点"), id.as_str()),
        None => theme.tr("No active field", "无聚焦输入框").to_owned(),
    };
    let readout = MacBadge::new(focused_badge_text)
        .badge_style(BadgeStyle::Neutral)
        .build(&header_badge_theme(state.backdrop, theme));

    let header = page_header(StudioPageId::Inputs, theme, state.backdrop, Some(readout));

    // Band 1: 3-State Liquid Glass Input Showcase + Live Interactive Fields (exclusive FocusManager)
    let three_state_showcase = build_three_state_input_showcase(state);
    let fields_grid = build_fields_grid(state, overlay_layer);
    let seg_row = build_segmented_row(state);
    let menus_row = build_menus_row(state, overlay_layer);
    let steppers_row = build_steppers_row(state);
    let wells_row = build_wells_row(state, overlay_layer);

    let band_live = stage_card(
        theme.tr(
            "3-State Liquid Glass Inputs & Live Focus Handoff",
            "三态液态玻璃输入框与全局焦点交接",
        ),
        Some(theme.tr(
            "Click any field to type, move the accent-blue caret with arrow keys or pointer clicks, or clear a search query while keeping focus.",
            "点击任意输入框即可输入文本，支持方向键与鼠标定位蓝色呼吸光标，点击搜索清除按钮后焦点自动保留。",
        )),
        theme,
        col()
            .w_full()
            .gap(14.0)
            .child(inner_bento_panel(
                theme.tr(
                    "Rest · Hovered · Focused (Solid & Breathing Caret)",
                    "静息 · 悬停 · 聚焦（实心与呼吸光标对照）",
                ),
                true,
                theme,
                three_state_showcase,
            ))
            .child(inner_bento_panel(
                theme.tr(
                    "Text, Password, Search Fields & Combo Box",
                    "文本、密码、多样式搜索框与组合框",
                ),
                true,
                theme,
                fields_grid,
            ))
            .child(inner_bento_panel(
                theme.tr("Segmented Controls", "分段控制器"),
                false,
                theme,
                seg_row,
            ))
            .child(inner_bento_panel(
                theme.tr("Pop-Up & Pull-Down Menus", "弹出与下拉菜单按钮"),
                false,
                theme,
                menus_row,
            ))
            .child(inner_bento_panel(
                theme.tr("Steppers", "数值步进器"),
                false,
                theme,
                steppers_row,
            ))
            .child(inner_bento_panel(
                theme.tr("Color Wells, Color Wheel & Image Well", "颜色井、色轮与图像井"),
                false,
                theme,
                wells_row,
            )),
    );

    let size_strip = build_size_strip(state);
    let state_matrix = build_state_matrix(state);
    let alignment_bench = build_alignment_bench(BenchKind::Segmented, state);
    let refraction_lab = build_refraction_sandbox(BenchKind::Segmented, state);

    col()
        .key("page-inputs-root")
        .w_full()
        .gap(16.0)
        .child(header)
        .child(band_live)
        .child(size_strip)
        .child(state_matrix)
        .child(alignment_bench)
        .child(refraction_lab)
        .child(
            text(theme.tr(
                "Tip: open dropdown menus and color pickers float above the canvas layer.",
                "提示：弹出菜单与取色面板会在画布顶层浮起展示。",
            ))
            .font(MacTypography::style(MacTextRole::Caption1, false))
            .color(palette.label_tertiary),
        )
}

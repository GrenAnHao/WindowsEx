//! Section 4: Split View.

use macos_kit::containers::MacSplitView;
use macos_kit::controls::{BadgeStyle, MacBadge, MacButton};
use macos_kit::icons::MacIcon;
use macos_kit::tokens::typography::{MacTextRole, MacTextStyleExt, MacTypography};
use macos_kit::ControlSize;
use rune::{El, col, row, text};

use crate::stage::stage_card;
use crate::state::StudioState;

/// Split View with a collapsible translucent sidebar and draggable divider.
pub(super) fn split_view_card(state: &StudioState) -> El {
    let theme = &state.theme;

    let split_toggle_btn = MacButton::new(if state.container_split_state.is_collapsed() {
        theme.tr("Show Sidebar", "展开分栏侧边栏")
    } else {
        theme.tr("Hide Sidebar", "折叠侧边栏")
    })
    .key("cont-split-toggle")
    .size(ControlSize::Small)
    .icon(&MacIcon::SIDEBAR_LEFT)
    .on_press(|s: &mut StudioState| {
        s.container_split_state.toggle(s.theme.reduce_motion);
    })
    .build(theme);

    let split_demo = el_split_demo(state);

    stage_card(
        theme.tr("Split View", "分栏视图"),
        None,
        theme,
        col()
            .w_full()
            .gap(10.0)
            .child(
                row()
                    .gaps(10.0, 6.0)
                    .center_y()
                    .child(split_toggle_btn)
                    .child(
                        MacBadge::new(format!(
                            "{}: {:.0} pt",
                            theme.tr("Width", "宽度"),
                            state.container_split_state.current_width()
                        ))
                        .badge_style(BadgeStyle::Subtle)
                        .build(theme),
                    ),
            )
            .child(split_demo),
    )
}

/// The framed `MacSplitView` demo surface.
fn el_split_demo(state: &StudioState) -> El {
    let theme = &state.theme;
    let palette = theme.palette();

    rune::el()
        .w_full()
        .h(184.0)
        .radius(14.0)
        .continuous_corners()
        .border(theme.hairline_dip(), palette.table_column_separator)
        .child(
            MacSplitView::new()
                .key("cont-split-view")
                .collapse_state(&state.container_split_state)
                .window_active(state.window_active)
                .corner_radius(14.0)
                .on_resize_state(|s: &mut StudioState, proposed_w, _, _| {
                    s.container_split_state
                        .drag_to(proposed_w, s.theme.reduce_motion);
                })
                .sidebar(
                    col()
                        .w_full()
                        .h_full()
                        .padding(12.0)
                        .gap(6.0)
                        .child(
                            text(theme.tr("Translucent Sidebar", "毛玻璃侧栏"))
                                .font(MacTypography::style(MacTextRole::Subheadline, true))
                                .color(palette.label_secondary),
                        )
                        .child(
                            text(if state.container_split_state.is_collapsed() {
                                theme.tr("Collapsed", "已折叠").to_owned()
                            } else {
                                format!("{:.0} pt", state.container_split_state.current_width())
                            })
                            .font(MacTypography::style(MacTextRole::Caption1, false).tabular_nums())
                            .color(palette.label_primary),
                        ),
                )
                .content(
                    col()
                        .w_full()
                        .h_full()
                        .padding(16.0)
                        .gap(6.0)
                        .child(
                            text(theme.tr("Primary Content Pane", "主内容区域"))
                                .font(MacTypography::style(MacTextRole::Headline, false))
                                .color(palette.label_primary),
                        )
                        .child(
                            text(theme.tr(
                                "Drag the vertical divider left past the snap threshold to collapse, or use the button above to restore smoothly.",
                                "向左拖拽分割线超过吸附阈值即可折叠，或点击上方按钮以弹簧动效展开。",
                            ))
                            .font(MacTypography::style(MacTextRole::Footnote, false))
                            .color(palette.label_secondary)
                            .wrap(),
                        ),
                )
                .build(theme),
        )
}

//! Section 6: Scroll Area & draggable Scrollbar.

use macos_kit::containers::MacScrollArea;
use macos_kit::controls::{BadgeStyle, ButtonRole, MacBadge, MacButton, MacSegmentedControl};
use macos_kit::tokens::glass::ScrollEdgeStyle;
use macos_kit::tokens::typography::{MacTextRole, MacTextStyleExt, MacTypography};
use macos_kit::{ControlSize, MacLanguage};
use rune::{El, Tx, col, el, row, text};

use crate::stage::stage_card;
use crate::state::StudioState;

/// Scroll Area & draggable Scrollbar with soft/hard edges and jump-to buttons.
pub(super) fn scroll_card(state: &StudioState) -> El {
    let theme = &state.theme;
    let palette = theme.palette();

    let scroll_edge_labels: [&str; 2] = match theme.language {
        MacLanguage::En => ["Soft Feather", "Hard Edge"],
        MacLanguage::Zh => ["柔和羽化", "清晰边缘"],
    };
    let edge_seg = MacSegmentedControl::new(
        &scroll_edge_labels,
        Some(usize::from(
            state.container_scroll_edge == ScrollEdgeStyle::Hard,
        )),
    )
    .key("cont-scroll-edge-seg")
    .size(ControlSize::Small)
    .on_select(|s: &mut StudioState, idx| {
        s.container_scroll_edge = if idx == 0 {
            ScrollEdgeStyle::Soft
        } else {
            ScrollEdgeStyle::Hard
        };
    })
    .build(theme);

    let scroll_jump_top_btn = MacButton::new(theme.tr("Top", "滚至顶部"))
        .key("cont-scroll-jump-top")
        .size(ControlSize::Small)
        .role(ButtonRole::Default)
        .on_press_tx(|s: &mut StudioState, tx: &mut Tx| {
            tx.stop_scroll("cont-scroll-viewport");
            tx.scroll_to_y("cont-scroll-viewport", 0.0);
            s.container_scroll_state.sync_offset_y_hint(0.0);
        })
        .build(theme);

    let scroll_jump_bottom_btn = MacButton::new(theme.tr("Bottom", "滚至底部"))
        .key("cont-scroll-jump-bottom")
        .size(ControlSize::Small)
        .role(ButtonRole::Default)
        .on_press_tx(|s: &mut StudioState, tx: &mut Tx| {
            let max_y = s.container_scroll_state.max_scroll_y();
            tx.stop_scroll("cont-scroll-viewport");
            if max_y > 0.0 {
                tx.scroll_to_y("cont-scroll-viewport", max_y);
            } else {
                tx.scroll_to_bottom_instant("cont-scroll-viewport");
            }
            s.container_scroll_state.sync_offset_y_hint(max_y);
        })
        .build(theme);

    // `9.0 DIP` inner padding + `1.0 DIP` concentric inner-wall clip inset yields exact `10.0 DIP`
    // visual margin from the outer frame border and exact `440.0 DIP` max scroll (`614 - 174`).
    let mut scroll_rows = col().w_full().padding(9.0).gap(4.0);
    for i in 1..=20 {
        scroll_rows = scroll_rows.child(
            row()
                .key(format!("cont-scroll-row-{i:02}"))
                .w_full()
                .h(26.0)
                .px(10.0)
                .center_y()
                .justify_between()
                .radius(6.0)
                .fill(if i % 2 == 0 {
                    palette.table_alt_row
                } else {
                    rune::Color::TRANSPARENT
                })
                .child(
                    text(format!("{} #{i:02}", theme.tr("Activity Item", "活动条目")))
                        .font(MacTypography::style(MacTextRole::Body, false))
                        .color(palette.label_primary),
                )
                .child(
                    text(format!("{} pt", i * 26))
                        .font(MacTypography::style(MacTextRole::Caption1, false).tabular_nums())
                        .color(palette.label_tertiary),
                ),
        );
    }

    let scroll_demo = el()
        .key("cont-scroll-frame")
        .w_full()
        .h(176.0)
        .radius(12.0)
        .continuous_corners()
        .fill(theme.surface_fill())
        .border(theme.hairline_dip(), palette.table_column_separator)
        .child(
            MacScrollArea::new("cont-scroll-viewport", scroll_rows)
                .state(&state.container_scroll_state)
                .edge_style(state.container_scroll_edge)
                .corner_radius(12.0)
                .reserve_gutter(true)
                .show_scrollbar(true)
                .h(176.0)
                .build(theme),
        );

    stage_card(
        theme.tr("Scroll Area & Scrollbar", "滚动区域与滚动条"),
        Some(theme.tr(
            "Drag the right scrollbar thumb directly or scroll with the wheel.",
            "可直接拖动右侧滚动条滑块或使用滚轮流畅滚动。",
        )),
        theme,
        col()
            .w_full()
            .gap(10.0)
            .child(
                row()
                    .gaps(10.0, 8.0)
                    .flex_wrap()
                    .items_center()
                    .child(edge_seg)
                    .child(scroll_jump_top_btn)
                    .child(scroll_jump_bottom_btn)
                    .child(
                        MacBadge::new(format!(
                            "{:.0} / {:.0} pt",
                            state.container_scroll_state.current_offset_y(),
                            state.container_scroll_state.max_scroll_y()
                        ))
                        .key("cont-scroll-offset-badge")
                        .badge_style(BadgeStyle::Subtle)
                        .build(theme),
                    ),
            )
            .child(scroll_demo),
    )
}

//! Section 3: `MacTable`, `MacList` & `MacOutlineView`.

use macos_kit::containers::list_table::{ListRowDensity, OutlineKeyAction};
use macos_kit::containers::{
    MacList, MacListItem, MacOutlineNode, MacOutlineView, MacTable, MacTableCell, MacTableColumn,
    MacTableRow, SortDirection, mac_table_thumbnail_icon,
};
use macos_kit::icons::MacIcon;
use rune::{Align, El, Key, KeyEvent, Tx, col, el, row};

use crate::stage::stage_card;
use crate::state::StudioState;

/// `MacTable`, `MacList` & `MacOutlineView` (responder focus exclusivity, zebra rows, chevrons).
pub(super) fn data_views_card(state: &StudioState) -> El {
    let theme = &state.theme;

    stage_card(
        theme.tr("Tables, Lists & Outline Views", "表格、列表与大纲树形视图"),
        Some(theme.tr(
            "Click any list to transfer active focus; unfocused selections downgrade to neutral gray. Click chevrons, double-click branch rows, or navigate with arrow keys.",
            "点击任一列表转移激活焦点，失焦列表立即退化为中性灰选中态；点击左箭头、双击整行或使用方向键均可展开导航。",
        )),
        theme,
        col()
            .w_full()
            .gap(14.0)
            .child(
                row()
                    .w_full()
                    .gaps(16.0, 12.0)
                    .flex_wrap()
                    .items_start()
                    .child(el().grow(1.0).min_w(500.0).child(table_el(state)))
                    .child(el().w(280.0).child(list_el(state))),
            )
            .child(outline_el(state)),
    )
}

/// The sortable, keyboard-navigable material-preset table.
fn table_el(state: &StudioState) -> El {
    let theme = &state.theme;

    let mut table_data = vec![
        (0usize, "Toolbar Island", "Frost 4 pt", 14u32),
        (1usize, "Floating Sidebar", "Frost 4 pt · Soft Blur", 16u32),
        (2usize, "Context Menu", "Frost 8 pt · Crisp Rim", 13u32),
        (3usize, "Utility Popover", "Frost 8 pt · Crisp Rim", 20u32),
        (4usize, "Notification Banner", "Frost 24 pt · Deep Blur", 20u32),
    ];
    let asc = state.container_table_sort_dir == SortDirection::Ascending;
    table_data.sort_by(|a, b| {
        let ord = match state.container_table_sort_col.as_str() {
            "tier" => a.2.cmp(b.2),
            "radius" => a.3.cmp(&b.3),
            _ => a.1.cmp(b.1),
        };
        if asc { ord } else { ord.reverse() }
    });
    let sorted_table_ids: Vec<usize> = table_data.iter().map(|(orig_idx, _, _, _)| *orig_idx).collect();

    let table_rows = table_data.into_iter().map(|(orig_idx, name, optics, radius)| {
        MacTableRow::new(
            format!("tbl-row-{orig_idx}"),
            vec![
                MacTableCell::text(name),
                MacTableCell::text(optics),
                MacTableCell::tabular(format!("{radius} pt")),
            ],
        )
        .thumbnail(mac_table_thumbnail_icon(
            &MacIcon::SPARKLES,
            theme.accent_color(),
            theme,
        ))
        .selected(state.container_table_selected == orig_idx)
        .on_press_tx(move |s: &mut StudioState, tx: &mut Tx| {
            s.set_widget_focus(Some("cont-table"));
            tx.focus("cont-table", false);
            s.container_table_selected = orig_idx;
        })
    });

    MacTable::new()
        .key("cont-table")
        .focus_manager(&state.focus)
        .row_density(ListRowDensity::Standard)
        .column(
            MacTableColumn::new("name", theme.tr("Material Preset", "材质预设"))
                .flex(1.6)
                .sortable(true),
        )
        .column(
            MacTableColumn::new("tier", theme.tr("Optics", "光学参数"))
                .width(196.0)
                .sortable(true),
        )
        .column(
            MacTableColumn::new("radius", theme.tr("Radius", "圆角"))
                .width(88.0)
                .align(Align::End)
                .sortable(true),
        )
        .sort(
            state.container_table_sort_col.clone(),
            state.container_table_sort_dir,
        )
        .on_sort(|s: &mut StudioState, col_id, dir, tx| {
            s.set_widget_focus(Some("cont-table"));
            tx.focus("cont-table", false);
            s.container_table_sort_col = col_id.to_owned();
            s.container_table_sort_dir = dir;
        })
        .on_key(move |s: &mut StudioState, ev: &KeyEvent, tx: &mut Tx| {
            let pos = sorted_table_ids
                .iter()
                .position(|&id| id == s.container_table_selected)
                .unwrap_or(0);
            match ev.key {
                Key::Down => {
                    if let Some(&next_id) = sorted_table_ids.get((pos + 1).min(sorted_table_ids.len().saturating_sub(1))) {
                        s.container_table_selected = next_id;
                    }
                    s.set_widget_focus(Some("cont-table"));
                    tx.focus("cont-table", false);
                    true
                }
                Key::Up => {
                    if let Some(&prev_id) = sorted_table_ids.get(pos.saturating_sub(1)) {
                        s.container_table_selected = prev_id;
                    }
                    s.set_widget_focus(Some("cont-table"));
                    tx.focus("cont-table", false);
                    true
                }
                _ => false,
            }
        })
        .alternating_rows(true)
        .column_separators(true)
        .window_active(state.window_active)
        .rows(table_rows)
        .min_visible_rows(6)
        .build(theme)
}

/// The compact quick-list with arrow-key navigation.
fn list_el(state: &StudioState) -> El {
    let theme = &state.theme;

    MacList::new()
        .key("cont-list")
        .focus_manager(&state.focus)
        .row_density(ListRowDensity::Compact)
        .title(theme.tr("Quick List", "紧凑列表"))
        .window_active(state.window_active)
        .on_key(|s: &mut StudioState, ev: &KeyEvent, tx: &mut Tx| match ev.key {
            Key::Down => {
                s.container_list_selected = (s.container_list_selected + 1).min(3);
                s.set_widget_focus(Some("cont-list"));
                tx.focus("cont-list", false);
                true
            }
            Key::Up => {
                s.container_list_selected = s.container_list_selected.saturating_sub(1);
                s.set_widget_focus(Some("cont-list"));
                tx.focus("cont-list", false);
                true
            }
            _ => false,
        })
        .item(
            MacListItem::new("lst-1", theme.tr("Color Palette", "色彩体系"))
                .icon(&MacIcon::DOC)
                .detail(theme.tr("63 Tokens", "63 项"))
                .selected(state.container_list_selected == 0)
                .on_press_tx(|s: &mut StudioState, tx: &mut Tx| {
                    s.set_widget_focus(Some("cont-list"));
                    tx.focus("cont-list", false);
                    s.container_list_selected = 0;
                }),
        )
        .item(
            MacListItem::new("lst-2", theme.tr("Glass Materials", "玻璃材质"))
                .icon(&MacIcon::SPARKLES)
                .detail(theme.tr("8 Tiers", "8 档"))
                .selected(state.container_list_selected == 1)
                .on_press_tx(|s: &mut StudioState, tx: &mut Tx| {
                    s.set_widget_focus(Some("cont-list"));
                    tx.focus("cont-list", false);
                    s.container_list_selected = 1;
                }),
        )
        .item(
            MacListItem::new("lst-3", theme.tr("Motion Springs", "弹簧动效"))
                .icon(&MacIcon::PLAY)
                .detail(theme.tr("7 Presets", "7 组"))
                .selected(state.container_list_selected == 2)
                .on_press_tx(|s: &mut StudioState, tx: &mut Tx| {
                    s.set_widget_focus(Some("cont-list"));
                    tx.focus("cont-list", false);
                    s.container_list_selected = 2;
                }),
        )
        .item(
            MacListItem::new("lst-4", theme.tr("Typography", "字阶排版"))
                .icon(&MacIcon::TEXT_CURSOR_FIELD)
                .detail(theme.tr("22 Styles", "22 级"))
                .selected(state.container_list_selected == 3)
                .on_press_tx(|s: &mut StudioState, tx: &mut Tx| {
                    s.set_widget_focus(Some("cont-list"));
                    tx.focus("cont-list", false);
                    s.container_list_selected = 3;
                }),
        )
        .build(theme)
}

/// The hierarchical outline tree with expandable workspace nodes.
fn outline_el(state: &StudioState) -> El {
    let theme = &state.theme;

    MacOutlineView::new()
        .key("cont-outline")
        .focus_manager(&state.focus)
        .row_density(ListRowDensity::Standard)
        .column(MacTableColumn::new("node", theme.tr("Hierarchy", "层级结构")).flex(1.6))
        .column(MacTableColumn::new("kind", theme.tr("Kind", "类型")).width(112.0))
        .column(
            MacTableColumn::new("count", theme.tr("Items", "项目数"))
                .width(76.0)
                .align(Align::End),
        )
        .alternating_rows(true)
        .column_separators(true)
        .window_active(state.window_active)
        .on_navigate(|s: &mut StudioState, action: OutlineKeyAction, tx: &mut Tx| {
            s.set_widget_focus(Some("cont-outline"));
            tx.focus("cont-outline", false);
            match action {
                OutlineKeyAction::Select(id) => {
                    s.container_outline_selected = id;
                }
                OutlineKeyAction::SetExpanded { id, expanded } => match id.as_str() {
                    "crates" => s.container_outline_crates_open = expanded,
                    "macos-kit" => s.container_outline_src_open = expanded,
                    _ => {}
                },
            }
        })
        .root(
            MacOutlineNode::new("crates", theme.tr("Workspace", "工作区"))
                .icon(&MacIcon::FOLDER)
                .cells(vec![
                    MacTableCell::text(theme.tr("Folder", "文件夹")),
                    MacTableCell::tabular("2"),
                ])
                .expanded(state.container_outline_crates_open)
                .selected(state.container_outline_selected == "crates")
                .on_toggle_tx(|s: &mut StudioState, tx: &mut Tx| {
                    s.set_widget_focus(Some("cont-outline"));
                    tx.focus("cont-outline", false);
                    s.container_outline_crates_open = !s.container_outline_crates_open;
                })
                .on_select_tx(|s: &mut StudioState, tx: &mut Tx| {
                    s.set_widget_focus(Some("cont-outline"));
                    tx.focus("cont-outline", false);
                    s.container_outline_selected = "crates".to_owned();
                })
                .child(
                    MacOutlineNode::new("macos-kit", theme.tr("Design System", "设计系统"))
                        .icon(&MacIcon::FOLDER)
                        .cells(vec![
                            MacTableCell::text(theme.tr("Library", "组件库")),
                            MacTableCell::tabular("6"),
                        ])
                        .expanded(state.container_outline_src_open)
                        .selected(state.container_outline_selected == "macos-kit")
                        .on_toggle_tx(|s: &mut StudioState, tx: &mut Tx| {
                            s.set_widget_focus(Some("cont-outline"));
                            tx.focus("cont-outline", false);
                            s.container_outline_src_open = !s.container_outline_src_open;
                        })
                        .on_select_tx(|s: &mut StudioState, tx: &mut Tx| {
                            s.set_widget_focus(Some("cont-outline"));
                            tx.focus("cont-outline", false);
                            s.container_outline_selected = "macos-kit".to_owned();
                        })
                        .child(
                            MacOutlineNode::new("controls", theme.tr("Controls", "基础控件"))
                                .icon(&MacIcon::SLIDERS_HORIZONTAL)
                                .cells(vec![
                                    MacTableCell::text(theme.tr("Module", "模块")),
                                    MacTableCell::tabular("11"),
                                ])
                                .selected(state.container_outline_selected == "controls")
                                .on_select_tx(|s: &mut StudioState, tx: &mut Tx| {
                                    s.set_widget_focus(Some("cont-outline"));
                                    tx.focus("cont-outline", false);
                                    s.container_outline_selected = "controls".to_owned();
                                }),
                        )
                        .child(
                            MacOutlineNode::new("overlays", theme.tr("Overlays", "浮层视图"))
                                .icon(&MacIcon::BELL)
                                .cells(vec![
                                    MacTableCell::text(theme.tr("Module", "模块")),
                                    MacTableCell::tabular("6"),
                                ])
                                .selected(state.container_outline_selected == "overlays")
                                .on_select_tx(|s: &mut StudioState, tx: &mut Tx| {
                                    s.set_widget_focus(Some("cont-outline"));
                                    tx.focus("cont-outline", false);
                                    s.container_outline_selected = "overlays".to_owned();
                                }),
                        ),
                )
                .child(
                    MacOutlineNode::new("studio", theme.tr("Workbench App", "工作台应用"))
                        .icon(&MacIcon::PLAY)
                        .cells(vec![
                            MacTableCell::text(theme.tr("Application", "应用")),
                            MacTableCell::tabular("10"),
                        ])
                        .selected(state.container_outline_selected == "studio")
                        .on_select_tx(|s: &mut StudioState, tx: &mut Tx| {
                            s.set_widget_focus(Some("cont-outline"));
                            tx.focus("cont-outline", false);
                            s.container_outline_selected = "studio".to_owned();
                        }),
                ),
        )
        .min_visible_rows(6)
        .build(theme)
}

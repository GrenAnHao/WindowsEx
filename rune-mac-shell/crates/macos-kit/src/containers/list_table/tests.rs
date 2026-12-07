use super::*;
use crate::tokens::colors::srgb_hex;
use rune::{Cx, Env, Mods, Runtime};

#[test]
fn table_and_outline_verify_macos27_colors_and_interactions() {
    let light_theme = MacTheme::light();
    let dark_theme = MacTheme::dark();
    assert_eq!(
        list_row_selection_colors(true, true, false, &dark_theme),
        (srgb_hex(0x007AFF, 1.0), Color::WHITE, Color::WHITE)
    );
    assert_eq!(
        list_row_selection_colors(true, false, false, &dark_theme).0,
        Color::WHITE.alpha(0.11)
    );
    assert_eq!(
        list_row_selection_colors(true, false, false, &light_theme).0,
        Color::BLACK.alpha(0.08)
    );
    assert!((TABLE_HEADER_FIXED_H_DIP - 24.0).abs() < 1e-3);
    assert!((TABLE_HEADER_SEP_H_DIP - 14.0).abs() < 1e-3);
    assert!((TABLE_ROW_BG_INSET_X_DIP - 6.0).abs() < 1e-3);
    assert!((LIST_ROW_SELECTION_RADIUS_DIP - 6.0).abs() < 1e-3);
    assert!((LIST_ROW_HEIGHT_COMPACT_DIP - 24.0).abs() < 1e-3);
    assert!((LIST_ROW_HEIGHT_STANDARD_DIP - 28.0).abs() < 1e-3);
    assert!((OUTLINE_INDENT_PER_LEVEL_DIP - 16.0).abs() < 1e-3);
    assert!((OUTLINE_DISCLOSURE_SLOT_W_DIP - 18.0).abs() < 1e-3);
    assert!((OUTLINE_DISCLOSURE_SLOT_H_DIP - 24.0).abs() < 1e-3);
    assert!((OUTLINE_CHEVRON_ICON_SIZE_DIP - 12.0).abs() < 1e-3);

    struct State {
        focus: FocusManager,
        sorted_by: String,
        sort_dir: SortDirection,
        selected_row: usize,
        expanded: bool,
        selected_outline: String,
    }

    fn view(s: &State, _: &mut Cx<State>) -> El {
        let theme = MacTheme::dark();
        let table = MacTable::new()
            .key("files-table")
            .focus_manager(&s.focus)
            .sticky_header_edge(true)
            .column(MacTableColumn::new("name", "Name").flex(1.0).sortable(true))
            .column(
                MacTableColumn::new("size", "Size")
                    .width(80.0)
                    .align(Align::End)
                    .sortable(true),
            )
            .sort(s.sorted_by.clone(), s.sort_dir)
            .on_sort(|st: &mut State, col_id, dir, _| {
                st.sorted_by = col_id.to_owned();
                st.sort_dir = dir;
            })
            .group_title("Today")
            .row(
                MacTableRow::new(
                    "row-0",
                    vec![MacTableCell::text("Report.pdf"), MacTableCell::tabular("2.4 MB")],
                )
                .thumbnail(mac_table_thumbnail_icon(
                    &MacIcon::DOC,
                    theme.accent_color(),
                    &theme,
                ))
                .selected(s.selected_row == 0)
                .on_press(|st: &mut State| {
                    st.focus.focus("files-table");
                    st.selected_row = 0;
                }),
            )
            .row(
                MacTableRow::new(
                    "row-1",
                    vec![MacTableCell::text("Notes.txt"), MacTableCell::tabular("12 KB")],
                )
                .selected(s.selected_row == 1)
                .on_press(|st: &mut State| {
                    st.focus.focus("files-table");
                    st.selected_row = 1;
                }),
            )
            .min_visible_rows(4)
            .build(&theme);

        let outline = MacOutlineView::new()
            .key("tree")
            .focus_manager(&s.focus)
            .column(MacTableColumn::new("item", "Item").flex(1.0))
            .column(MacTableColumn::new("kind", "Kind").width(80.0))
            .on_navigate(|st: &mut State, action, _| match action {
                OutlineKeyAction::Select(id) => st.selected_outline = id,
                OutlineKeyAction::SetExpanded { id, expanded } => {
                    if id == "src" {
                        st.expanded = expanded;
                    }
                }
            })
            .root(
                MacOutlineNode::new("src", "src")
                    .icon(&MacIcon::FOLDER)
                    .expanded(s.expanded)
                    .selected(s.selected_outline == "src")
                    .cells(vec![MacTableCell::text("Folder")])
                    .on_select_tx(|st: &mut State, tx| {
                        st.focus.focus("tree");
                        st.selected_outline = "src".to_owned();
                        tx.focus("tree", false);
                    })
                    .on_toggle(|st: &mut State| st.expanded = !st.expanded)
                    .child(
                        MacOutlineNode::new("lib", "lib.rs")
                            .icon(&MacIcon::DOC)
                            .selected(s.selected_outline == "lib")
                            .cells(vec![MacTableCell::text("Rust")])
                            .on_select_tx(|st: &mut State, tx| {
                                st.focus.focus("tree");
                                st.selected_outline = "lib".to_owned();
                                tx.focus("tree", false);
                            }),
                    ),
            )
            .build(&theme);

        let list = MacList::new()
            .key("simple-list")
            .focus_manager(&s.focus)
            .compact(true)
            .title("Recent")
            .item(MacListItem::new("item-a", "Document A").selected(true))
            .item(MacListItem::new("item-b", "Document B").detail("10:42"))
            .build(&theme);

        col().w(340.0).gap(8.0).child(table).child(outline).child(list)
    }

    let mut rt = Runtime::new(
        State {
            focus: FocusManager::new(),
            sorted_by: "name".into(),
            sort_dir: SortDirection::Ascending,
            selected_row: 0,
            expanded: false,
            selected_outline: "src".into(),
        },
        view,
        (360.0, 560.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    // Verify `80pt` sticky edge, `24pt` fixed header, `14pt` centered column separator,
    // `28pt` standard row, `6pt` inset selection capsule, `24pt` compact list row, and
    // `18×24` outline disclosure slot.
    let (sticky_rect, _) = rt
        .presented("mac-table-sticky-edge")
        .expect("sticky hard edge");
    assert!((sticky_rect[3] - TABLE_STICKY_EDGE_H_DIP).abs() < 1e-3);
    let (hdr_rect, _) = rt.presented("mac-table-header").expect("table header");
    assert!((hdr_rect[3] - TABLE_HEADER_FIXED_H_DIP).abs() < 1e-3);
    let (sep_rect, _) = rt.presented("col-sep-name").expect("column separator");
    assert!((sep_rect[3] - TABLE_HEADER_SEP_H_DIP).abs() < 1e-3);
    let (row0_rect, _) = rt.presented("row-0").expect("row 0");
    assert!((row0_rect[3] - LIST_ROW_HEIGHT_STANDARD_DIP).abs() < 1e-3);
    let (row0_bg, _) = rt.presented("row-0-bg").expect("row 0 inset bg capsule");
    assert!(
        (row0_bg[0] - (row0_rect[0] + 6.0)).abs() < 0.2
            && (row0_bg[2] - (row0_rect[2] - 12.0)).abs() < 0.2,
        "selection pill must be inset 6 DIP left/right: row={row0_rect:?}, bg={row0_bg:?}"
    );
    let (item_a, _) = rt.presented("item-a").expect("compact list item");
    assert!((item_a[3] - LIST_ROW_HEIGHT_COMPACT_DIP).abs() < 1e-3);
    assert!(rt.presented("table-blank-row-2").is_some());
    assert!(rt.presented("table-blank-row-3").is_some());
    assert!(rt.presented("sort-indicator-name").is_some());

    let (disc_rect, _) = rt
        .presented("outline-disc-src")
        .expect("18x24 outline disclosure");
    assert!((disc_rect[2] - OUTLINE_DISCLOSURE_SLOT_W_DIP).abs() < 1e-3);
    assert!((disc_rect[3] - OUTLINE_DISCLOSURE_SLOT_H_DIP).abs() < 1e-3);
    let (chev_rect, _) = rt
        .presented("outline-chev-src")
        .expect("12x12 vector chevron");
    assert!((chev_rect[2] - 12.0).abs() < 0.5 && (chev_rect[3] - 12.0).abs() < 0.5);

    // Clicking Size column sorts by "size".
    let (sx, sy) = rt.find("col-hdr-size").expect("size header");
    rt.pointer_down(sx, sy);
    rt.pointer_up(sx, sy);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.sorted_by, "size");

    // Clicking outline disclosure independently expands child "lib" (`+16 DIP` deeper indent).
    assert!(rt.presented("lib").is_none());
    let (dx, dy) = rt.find("outline-disc-src").expect("src disclosure");
    rt.pointer_down(dx, dy);
    rt.pointer_up(dx, dy);
    rt.frame(2.0 / 60.0);
    assert!(rt.state.expanded);
    assert!(rt.presented("lib").is_some());
    let (disc_child, _) = rt.presented("outline-disc-lib").expect("child disclosure slot");
    assert!(
        ((disc_child[0] - disc_rect[0]) - 16.0).abs() < 0.5,
        "child depth indent must increase by strict 16 DIP: parent={disc_rect:?}, child={disc_child:?}"
    );

    // Clicking row "src" focuses ONLY "tree" in FocusManager, then keyboard navigation works:
    // ↓ -> "lib", ← -> parent "src", ← -> collapse "src", → -> expand "src".
    let (rx, ry) = rt.find("src").expect("src row");
    rt.pointer_down(rx, ry);
    rt.pointer_up(rx, ry);
    rt.frame(3.0 / 60.0);
    assert!(rt.state.focus.is_focused("tree"));
    assert!(!rt.state.focus.is_focused("files-table"));
    assert!(!rt.state.focus.is_focused("simple-list"));

    rt.key(KeyEvent { key: Key::Down, mods: Mods::default() });
    rt.frame(4.0 / 60.0);
    assert_eq!(rt.state.selected_outline, "lib");

    rt.key(KeyEvent { key: Key::Left, mods: Mods::default() });
    rt.frame(5.0 / 60.0);
    assert_eq!(rt.state.selected_outline, "src");

    rt.key(KeyEvent { key: Key::Left, mods: Mods::default() });
    rt.frame(6.0 / 60.0);
    assert!(!rt.state.expanded);

    rt.key(KeyEvent { key: Key::Right, mods: Mods::default() });
    rt.frame(7.0 / 60.0);
    assert!(rt.state.expanded);

    // Verify exact Module 5 Responder Focus & zebra RGBA tokens in Dark & Light modes.
    let dark_t = MacTheme::dark();
    let light_t = MacTheme::light();
    let (d_act_bg, d_act_fg1, d_act_fg2) = list_row_selection_colors(true, true, false, &dark_t);
    assert_eq!(d_act_bg, srgb_hex(0x007AFF, 1.0));
    assert_eq!(d_act_fg1, Color::WHITE);
    assert_eq!(d_act_fg2, Color::WHITE);
    let (d_inact_bg, d_inact_fg1, _) = list_row_selection_colors(true, false, false, &dark_t);
    assert!((d_inact_bg.a - 0.11).abs() < 1e-3);
    assert_eq!(d_inact_fg1, dark_t.palette().label_primary);
    let (l_inact_bg, l_inact_fg1, _) = list_row_selection_colors(true, false, false, &light_t);
    assert!((l_inact_bg.a - 0.08).abs() < 1e-3);
    assert_eq!(l_inact_fg1, light_t.palette().label_primary);
    assert!((table_zebra_row_color(&dark_t).a - 0.025).abs() < 1e-4);
    assert!((table_zebra_row_color(&light_t).a - 0.025).abs() < 1e-4);

    // Double-clicking whole row "src" also toggles collapse!
    rt.pointer_down(rx, ry);
    rt.pointer_up(rx, ry);
    rt.frame(8.0 / 60.0);
    rt.pointer_down(rx, ry);
    rt.pointer_up(rx, ry);
    rt.frame(9.0 / 60.0);
    assert!(!rt.state.expanded);
}

#[test]
fn multi_select_and_column_resize_models_follow_interactions_spec() {
    let mut sel = TableSelectionModel::new();
    sel.click(1, false, false, 6);
    assert_eq!(sel.selected_indices(), &[1]);

    // `Cmd+Click` toggles row 4 into selection.
    sel.click(4, true, false, 6);
    assert_eq!(sel.selected_indices(), &[1, 4]);

    // `Shift+Click` selects inclusive range from anchor (4) to 2 => [2, 3, 4].
    sel.click(2, false, true, 6);
    assert_eq!(sel.selected_indices(), &[2, 3, 4]);

    // `Cmd+Click` removes row 3.
    sel.click(3, true, false, 6);
    assert_eq!(sel.selected_indices(), &[2, 4]);

    // Arrow navigation moves cursor cleanly.
    sel.move_selection(1, false, 6);
    assert_eq!(sel.selected_indices(), &[4]);

    let mut cols = TableColumnResizeState::new([(200.0, 80.0, 420.0), (100.0, 60.0, 220.0)]);
    assert!((cols.resize_column(0, 40.0) - 80.0).abs() < 1e-3);
    assert!((cols.auto_fit_column(1, 148.0, 24.0) - 172.0).abs() < 1e-3);
    assert_eq!(cols.width_of(1), Some(172.0));
}

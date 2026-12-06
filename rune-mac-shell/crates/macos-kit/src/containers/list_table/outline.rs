use std::f32::consts::FRAC_PI_2;
use std::rc::Rc;

use rune::{
    Align, Anim, Color, El, Icon, Key, KeyEvent, Spring, Transition, Tx, col, el, icon, row, text,
};

use crate::icons::MacIcon;
use crate::overlay_host::FocusManager;
use crate::theme::MacTheme;

use super::header::{
    MacTableCell, MacTableColumn, MacTableGroupTitle, ResizeBinder, SortBinder, apply_column_box,
    build_header_with_binder, list_row_selection_colors, mac_table_blank_row, make_sort_binder,
    render_cell, resolve_list_focus, row_bg_capsule, row_hover_capsule, table_row_text_style,
    table_zebra_row_color,
};
use super::models::{
    LIST_ROW_HEIGHT_COMPACT_DIP, LIST_ROW_HEIGHT_STANDARD_DIP, LIST_ROW_SELECTION_RADIUS_DIP,
    ListRowDensity, OUTLINE_CHEVRON_ICON_SIZE_DIP, OUTLINE_DISCLOSURE_SLOT_H_DIP,
    OUTLINE_DISCLOSURE_SLOT_W_DIP, OUTLINE_DISCLOSURE_SPRING, OUTLINE_INDENT_PER_LEVEL_DIP,
    OutlineKeyAction, OutlineNavRow, SortDirection, TABLE_FIRST_COLUMN_INSET_DIP,
    TABLE_HEADER_BODY_GAP_DIP, TABLE_HEADER_FIXED_H_DIP, TABLE_STICKY_EDGE_H_DIP,
    TABLE_THUMBNAIL_SLOT_DIP, resolve_outline_arrow_key,
};

type Apply = Box<dyn FnOnce(El) -> El>;

/// Tree node rendered inside [`MacOutlineView`].
pub struct MacOutlineNode {
    pub id: String,
    pub label: String,
    pub icon: Option<&'static Icon>,
    pub thumbnail: Option<El>,
    pub cells: Vec<MacTableCell>,
    pub expanded: bool,
    pub selected: bool,
    pub disabled: bool,
    pub children: Vec<MacOutlineNode>,
    on_select: Vec<Apply>,
    on_toggle_press: Vec<Apply>,
    on_toggle_double_press: Vec<Apply>,
}

impl MacOutlineNode {
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            thumbnail: None,
            cells: Vec::new(),
            expanded: false,
            selected: false,
            disabled: false,
            children: Vec::new(),
            on_select: Vec::new(),
            on_toggle_press: Vec::new(),
            on_toggle_double_press: Vec::new(),
        }
    }

    pub fn icon(mut self, icon: &'static Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Attaches a `18×18` thumbnail frame (`mac_table_thumbnail_slot`) ahead of the node label.
    pub fn thumbnail(mut self, thumb: El) -> Self {
        self.thumbnail = Some(thumb);
        self
    }

    pub fn cells(mut self, cells: Vec<MacTableCell>) -> Self {
        self.cells = cells;
        self
    }

    pub fn expanded(mut self, expanded: bool) -> Self {
        self.expanded = expanded;
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn child(mut self, node: MacOutlineNode) -> Self {
        self.children.push(node);
        self
    }

    pub fn children(mut self, nodes: impl IntoIterator<Item = MacOutlineNode>) -> Self {
        self.children.extend(nodes);
        self
    }

    pub fn on_select<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.on_select.push(Box::new(move |e: El| e.on_press(f)));
        self
    }

    pub fn on_select_tx<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.on_select.push(Box::new(move |e: El| e.on_press_tx(f)));
        self
    }

    /// Binds expand/collapse BOTH to single-clicking the left `18×24 DIP` chevron hit zone AND to
    /// double-clicking anywhere on the row.
    pub fn on_toggle<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        let shared = Rc::new(f);
        let f_press = Rc::clone(&shared);
        let f_dbl = Rc::clone(&shared);
        self.on_toggle_press
            .push(Box::new(move |e: El| e.on_press(move |s: &mut S| f_press(s))));
        self.on_toggle_double_press.push(Box::new(move |e: El| {
            e.on_double_press(move |s: &mut S| f_dbl(s))
        }));
        self
    }

    /// Transaction-aware variant of [`Self::on_toggle`], wiring both chevron single-click and
    /// whole-row double-click.
    pub fn on_toggle_tx<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        let shared = Rc::new(f);
        let f_press = Rc::clone(&shared);
        let f_dbl = Rc::clone(&shared);
        self.on_toggle_press.push(Box::new(move |e: El| {
            e.on_press_tx(move |s: &mut S, tx: &mut Tx| f_press(s, tx))
        }));
        self.on_toggle_double_press.push(Box::new(move |e: El| {
            e.on_double_press_tx(move |s: &mut S, tx: &mut Tx| f_dbl(s, tx))
        }));
        self
    }
}

enum OutlineEntry {
    Node(Box<MacOutlineNode>),
    GroupTitle(MacTableGroupTitle),
}

enum FlatOutlineItem {
    Row {
        node: Box<MacOutlineNode>,
        depth: usize,
        row_idx: usize,
        has_children: bool,
    },
    GroupTitle(MacTableGroupTitle),
}

type OutlineNavBinder = Box<dyn Fn(Vec<OutlineNavRow>, Option<String>, El) -> El>;

/// macOS 27.0.2 Hierarchical Outline View (`24 DIP` column header + `1px × 14 DIP` vertical
/// separators, `18×24 DIP` independent chevron hit zone with centered `12×12 DIP` vector
/// `ChevronRight` rotating `0° -> 90°` over `150 ms`, strict `16 DIP/level` indentation,
/// `6 DIP`-inset `6 DIP`-squircle selection pills, global [`FocusManager`] exclusivity, and full
/// `↑/↓/←/→` keyboard navigation).
pub struct MacOutlineView {
    key: Option<String>,
    columns: Vec<MacTableColumn>,
    entries: Vec<OutlineEntry>,
    sort: Option<(String, SortDirection)>,
    sort_binder: Option<SortBinder>,
    resize_binder: Option<Rc<ResizeBinder>>,
    nav_binder: Option<OutlineNavBinder>,
    key_binder: Option<Apply>,
    alternating_rows: bool,
    column_separators: bool,
    window_active: bool,
    focused_override: Option<bool>,
    manager_focused_id: Option<Option<String>>,
    sticky_header_edge: bool,
    sticky_header_height: f32,
    first_column_inset: f32,
    min_visible_rows: usize,
    row_height: f32,
    header_height: f32,
    selection_radius: f32,
    indent_per_level: f32,
}

impl Default for MacOutlineView {
    fn default() -> Self {
        Self::new()
    }
}

impl MacOutlineView {
    pub fn new() -> Self {
        Self {
            key: None,
            columns: Vec::new(),
            entries: Vec::new(),
            sort: None,
            sort_binder: None,
            resize_binder: None,
            nav_binder: None,
            key_binder: None,
            alternating_rows: true,
            column_separators: true,
            window_active: true,
            focused_override: None,
            manager_focused_id: None,
            sticky_header_edge: false,
            sticky_header_height: TABLE_STICKY_EDGE_H_DIP,
            first_column_inset: TABLE_FIRST_COLUMN_INSET_DIP,
            min_visible_rows: 0,
            row_height: LIST_ROW_HEIGHT_STANDARD_DIP,
            header_height: TABLE_HEADER_FIXED_H_DIP,
            selection_radius: LIST_ROW_SELECTION_RADIUS_DIP,
            indent_per_level: OUTLINE_INDENT_PER_LEVEL_DIP,
        }
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn column(mut self, col_def: MacTableColumn) -> Self {
        self.columns.push(col_def);
        self
    }

    pub fn columns(mut self, cols: impl IntoIterator<Item = MacTableColumn>) -> Self {
        self.columns.extend(cols);
        self
    }

    pub fn root(mut self, node: MacOutlineNode) -> Self {
        self.entries.push(OutlineEntry::Node(Box::new(node)));
        self
    }

    pub fn roots(mut self, nodes: impl IntoIterator<Item = MacOutlineNode>) -> Self {
        self.entries
            .extend(nodes.into_iter().map(|n| OutlineEntry::Node(Box::new(n))));
        self
    }

    /// Inserts a `45pt` [`MacTableGroupTitle`] group header into the outline view.
    pub fn group_title(mut self, title: impl Into<String>) -> Self {
        self.entries
            .push(OutlineEntry::GroupTitle(MacTableGroupTitle::new(title)));
        self
    }

    pub fn sort(mut self, column_id: impl Into<String>, direction: SortDirection) -> Self {
        self.sort = Some((column_id.into(), direction));
        self
    }

    pub fn on_sort<S: 'static>(
        mut self,
        f: impl Fn(&mut S, &str, SortDirection, &mut Tx) + 'static,
    ) -> Self {
        self.sort_binder = Some(make_sort_binder(f));
        self
    }

    pub fn on_column_resize(
        mut self,
        f: impl Fn(usize, f32, bool, &mut Tx) + 'static,
    ) -> Self {
        self.resize_binder = Some(Rc::new(Box::new(f)));
        self
    }

    /// Wires full macOS `↑ / ↓ / ← / →` outline keyboard navigation (`Select` across visible rows,
    /// `SetExpanded` / parent-child jumps on `← / →`).
    pub fn on_navigate<S: 'static>(
        mut self,
        f: impl Fn(&mut S, OutlineKeyAction, &mut Tx) + 'static,
    ) -> Self {
        let cb = Rc::new(f);
        self.nav_binder = Some(Box::new(
            move |visible_rows: Vec<OutlineNavRow>, selected_id: Option<String>, el_in: El| {
                let cb = Rc::clone(&cb);
                el_in.on_key(move |s: &mut S, ev: &KeyEvent, tx: &mut Tx| {
                    let is_arrow = matches!(ev.key, Key::Up | Key::Down | Key::Left | Key::Right);
                    if !is_arrow {
                        return false;
                    }
                    if let Some(action) =
                        resolve_outline_arrow_key(&visible_rows, selected_id.as_deref(), &ev.key)
                    {
                        cb(s, action, tx);
                    }
                    true
                })
            },
        ));
        self
    }

    /// Registers a raw keyboard handler on the focused outline view.
    pub fn on_key<S: 'static>(
        mut self,
        f: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    ) -> Self {
        self.key_binder = Some(Box::new(move |e: El| e.on_key(f)));
        self
    }

    pub fn alternating_rows(mut self, alternating: bool) -> Self {
        self.alternating_rows = alternating;
        self
    }

    pub fn column_separators(mut self, show: bool) -> Self {
        self.column_separators = show;
        self
    }

    pub fn window_active(mut self, active: bool) -> Self {
        self.window_active = active;
        self
    }

    /// Explicitly marks whether this outline view owns active Responder Focus (`#007AFF` vs gray).
    pub fn focused(mut self, focused: bool) -> Self {
        self.focused_override = Some(focused);
        self
    }

    /// Connects this outline view's key to the window-wide [`FocusManager`] for exclusive list focus.
    pub fn focus_manager(mut self, focus: &FocusManager) -> Self {
        self.manager_focused_id = Some(focus.focused().map(|id| id.as_str().to_owned()));
        self
    }

    /// Selects standardized compact (`24 DIP`) or standard (`28 DIP`) data row height.
    pub fn row_density(mut self, density: ListRowDensity) -> Self {
        self.row_height = density.row_height_dip();
        self
    }

    /// Convenience setter toggling compact (`24 DIP`) vs standard (`28 DIP`) rows.
    pub fn compact(mut self, compact: bool) -> Self {
        self.row_height = if compact {
            LIST_ROW_HEIGHT_COMPACT_DIP
        } else {
            LIST_ROW_HEIGHT_STANDARD_DIP
        };
        self
    }

    pub fn sticky_header_edge(mut self, enabled: bool) -> Self {
        self.sticky_header_edge = enabled;
        self
    }

    pub fn sticky_header_height(mut self, height: f32) -> Self {
        self.sticky_header_height = height.max(TABLE_HEADER_FIXED_H_DIP);
        self
    }

    pub fn first_column_inset(mut self, inset_dip: f32) -> Self {
        self.first_column_inset = inset_dip.max(8.0);
        self
    }

    pub fn min_visible_rows(mut self, count: usize) -> Self {
        self.min_visible_rows = count;
        self
    }

    pub fn row_height(mut self, height: f32) -> Self {
        self.row_height = height.max(16.0);
        self
    }

    pub fn header_height(mut self, height: f32) -> Self {
        self.header_height = height.max(16.0);
        self
    }

    pub fn selection_radius(mut self, radius: f32) -> Self {
        self.selection_radius = radius.max(0.0);
        self
    }

    pub fn indent_per_level(mut self, indent: f32) -> Self {
        self.indent_per_level = indent.max(8.0);
        self
    }


    pub fn build(self, theme: &MacTheme) -> El {
        let active_focused = resolve_list_focus(
            self.window_active,
            self.focused_override,
            self.manager_focused_id.as_ref(),
            self.key.as_deref(),
        );
        let mut root = col().w_full().role("tree").focusable(true).no_focus_ring();
        if let Some(k) = self.key {
            root = root.key(k);
        }

        if !self.columns.is_empty() {
            let sort_ref = self.sort.as_ref().map(|(id, dir)| (id.as_str(), *dir));
            root = root.child(build_header_with_binder(
                &self.columns,
                self.header_height,
                self.first_column_inset,
                sort_ref,
                self.column_separators,
                self.sticky_header_edge,
                self.sticky_header_height,
                self.sort_binder.as_ref(),
                self.resize_binder.as_ref(),
                theme,
            ));
        }

        let (flat_items, nav_rows, selected_id, mut row_counter) =
            flatten_outline_entries(self.entries);

        if let Some(nav_binder) = self.nav_binder {
            root = nav_binder(nav_rows, selected_id, root);
        } else if let Some(kb) = self.key_binder {
            root = kb(root);
        }

        let chev_spring = if theme.reduce_motion {
            Spring::NONE
        } else {
            OUTLINE_DISCLOSURE_SPRING
        };
        let row_cfg = OutlineRowCfg {
            columns: &self.columns,
            row_height: self.row_height,
            selection_radius: self.selection_radius,
            indent_per_level: self.indent_per_level,
            alternating_rows: self.alternating_rows,
            column_separators: self.column_separators,
            active_focused,
            hairline: theme.hairline_dip(),
            chev_spring,
        };
        let mut body = col().w_full().py(TABLE_HEADER_BODY_GAP_DIP).gap(1.0);

        for item in flat_items {
            match item {
                FlatOutlineItem::GroupTitle(gt) => {
                    body = body.child(gt.first_column_inset(self.first_column_inset).build(theme));
                }
                FlatOutlineItem::Row {
                    node,
                    depth,
                    row_idx,
                    has_children,
                } => {
                    body = body.child(build_outline_row(
                        *node,
                        depth,
                        row_idx,
                        has_children,
                        &row_cfg,
                        theme,
                    ));
                }
            }
        }

        while row_counter < self.min_visible_rows {
            body = body.child(mac_table_blank_row(
                row_counter,
                self.row_height,
                self.selection_radius,
                self.alternating_rows,
                theme,
            ));
            row_counter += 1;
        }

        root.child(body)
    }
}

fn flatten_outline_entries(
    entries: Vec<OutlineEntry>,
) -> (
    Vec<FlatOutlineItem>,
    Vec<OutlineNavRow>,
    Option<String>,
    usize,
) {
    fn flatten(
        node: MacOutlineNode,
        parent_id: Option<String>,
        depth: usize,
        row_counter: &mut usize,
        out: &mut Vec<FlatOutlineItem>,
        nav_rows: &mut Vec<OutlineNavRow>,
        selected_id: &mut Option<String>,
    ) {
        let idx = *row_counter;
        *row_counter += 1;
        let has_children = !node.children.is_empty();
        let expanded = node.expanded;
        let cur_id = node.id.clone();
        if node.selected && selected_id.is_none() {
            *selected_id = Some(cur_id.clone());
        }
        if !node.disabled {
            nav_rows.push(OutlineNavRow {
                id: cur_id.clone(),
                parent_id,
                has_children,
                expanded,
            });
        }
        let mut cur = node;
        let kids = std::mem::take(&mut cur.children);
        out.push(FlatOutlineItem::Row {
            node: Box::new(cur),
            depth,
            row_idx: idx,
            has_children,
        });
        if has_children && expanded {
            for child in kids {
                flatten(
                    child,
                    Some(cur_id.clone()),
                    depth + 1,
                    row_counter,
                    out,
                    nav_rows,
                    selected_id,
                );
            }
        }
    }

    let mut flat_items = Vec::new();
    let mut nav_rows = Vec::new();
    let mut selected_id: Option<String> = None;
    let mut row_counter = 0usize;
    for entry in entries {
        match entry {
            OutlineEntry::Node(n) => flatten(
                *n,
                None,
                0,
                &mut row_counter,
                &mut flat_items,
                &mut nav_rows,
                &mut selected_id,
            ),
            OutlineEntry::GroupTitle(gt) => flat_items.push(FlatOutlineItem::GroupTitle(gt)),
        }
    }
    (flat_items, nav_rows, selected_id, row_counter)
}

struct OutlineRowCfg<'a> {
    columns: &'a [MacTableColumn],
    row_height: f32,
    selection_radius: f32,
    indent_per_level: f32,
    alternating_rows: bool,
    column_separators: bool,
    active_focused: bool,
    hairline: f32,
    chev_spring: Spring,
}

struct DisclosureSlotCfg<'a> {
    node_id: &'a str,
    expanded: bool,
    selected: bool,
    disabled: bool,
    has_children: bool,
    on_toggle_press: Vec<Apply>,
}

fn build_outline_disclosure_slot(
    slot: DisclosureSlotCfg<'_>,
    cfg: &OutlineRowCfg<'_>,
    theme: &MacTheme,
) -> El {
    // Independent `18×24 DIP` left chevron hit zone hosting a centered `12×12 DIP`
    // vector `ChevronRight` rotating smoothly `0° -> 90°` over `150 ms`.
    let mut disc_slot = row()
        .key(format!("outline-disc-{}", slot.node_id))
        .size(OUTLINE_DISCLOSURE_SLOT_W_DIP, OUTLINE_DISCLOSURE_SLOT_H_DIP)
        .center();
    if !slot.has_children {
        return disc_slot;
    }

    let palette = theme.palette();
    let disc_color = if slot.selected && cfg.active_focused {
        Color::WHITE
    } else if slot.disabled {
        palette.label_tertiary
    } else {
        palette.label_secondary
    };
    let chev = icon(&MacIcon::CHEVRON_RIGHT, OUTLINE_CHEVRON_ICON_SIZE_DIP)
        .key(format!("outline-chev-{}", slot.node_id))
        .color(disc_color)
        .icon_rotation(if slot.expanded { FRAC_PI_2 } else { 0.0 })
        .motion(cfg.chev_spring);
    if !slot.on_toggle_press.is_empty() && !slot.disabled {
        let mut btn = disc_slot
            .role("button")
            .label(if slot.expanded { "Collapse" } else { "Expand" })
            .hover(if slot.selected && cfg.active_focused {
                Color::WHITE.alpha(0.16)
            } else {
                palette.fill_quaternary
            })
            .radius(4.0)
            .hit()
            .child(chev);
        for act in slot.on_toggle_press {
            btn = act(btn);
        }
        disc_slot = btn;
    } else {
        disc_slot = disc_slot.child(chev.a11y_hidden());
    }
    disc_slot
}

fn build_outline_row(
    node: MacOutlineNode,
    depth: usize,
    row_idx: usize,
    has_children: bool,
    cfg: &OutlineRowCfg<'_>,
    theme: &MacTheme,
) -> El {
    let (sel_fill, primary_fg, secondary_fg) =
        list_row_selection_colors(node.selected, cfg.active_focused, node.disabled, theme);
    let bg = if node.selected {
        sel_fill
    } else if cfg.alternating_rows && row_idx % 2 == 1 {
        table_zebra_row_color(theme)
    } else {
        Color::TRANSPARENT
    };

    let disc_slot = build_outline_disclosure_slot(
        DisclosureSlotCfg {
            node_id: &node.id,
            expanded: node.expanded,
            selected: node.selected,
            disabled: node.disabled,
            has_children,
            on_toggle_press: node.on_toggle_press,
        },
        cfg,
        theme,
    );

    // Strict `16 DIP` indentation increment per child depth level (`12 + depth * 16`).
    let mut lead_cell = row()
        .h_full()
        .pl(12.0 + (depth as f32) * cfg.indent_per_level)
        .pr(8.0)
        .gap(4.0)
        .center_y()
        .child(disc_slot);
    if let Some(thumb) = node.thumbnail {
        lead_cell = lead_cell.child(thumb);
    } else if let Some(ic) = node.icon {
        lead_cell = lead_cell.child(
            row()
                .size(TABLE_THUMBNAIL_SLOT_DIP, TABLE_THUMBNAIL_SLOT_DIP)
                .center()
                .a11y_hidden()
                .child(icon(ic, 13.0).color(primary_fg)),
        );
    }
    lead_cell = lead_cell.child(
        text(node.label.clone())
            .font(table_row_text_style(false))
            .color(primary_fg)
            .truncate()
            .grow(1.0)
            .shrink(),
    );

    let col_count = cfg.columns.len();
    let mut cells_row = row().w_full().h(cfg.row_height).center_y();
    if col_count > 0 {
        lead_cell = apply_column_box(lead_cell, &cfg.columns[0]);
        cells_row = cells_row.child(lead_cell);
        for (cidx, cell) in node.cells.into_iter().enumerate() {
            let col_pos = cidx + 1;
            if col_pos >= col_count {
                break;
            }
            let col_def = &cfg.columns[col_pos];
            let is_last = col_pos + 1 == col_count;
            let pr_dip = if is_last && col_def.align == Align::End {
                16.0
            } else {
                8.0
            };
            if cfg.column_separators {
                cells_row = cells_row.child(el().w(cfg.hairline).h(cfg.row_height).a11y_hidden());
            }
            cells_row =
                cells_row.child(render_cell(cell, col_def, secondary_fg, 10.0, pr_dip, None));
        }
    } else {
        cells_row = cells_row.child(lead_cell.grow(1.0).shrink().min_w(0.0));
    }

    let node_id = node.id;
    let has_row_select = !node.disabled && !node.on_select.is_empty();
    let has_row_dbl =
        has_children && !node.disabled && !node.on_toggle_double_press.is_empty();
    let interactive = has_row_select || has_row_dbl;

    let mut r = el()
        .key(node_id.clone())
        .role("treeitem")
        .label(node.label)
        .w_full()
        .h(cfg.row_height);
    if bg.a > 0.0 {
        r = r.child(
            row_bg_capsule(bg, cfg.selection_radius)
                .key(format!("{node_id}-bg"))
                .transition(Transition::none()),
        );
    }
    if interactive && !node.selected {
        r = r
            .hover_group()
            .hover_motion(Anim::INSTANT, Anim::INSTANT)
            .child(
                row_hover_capsule(cfg.selection_radius, theme)
                    .key(format!("{node_id}-hover"))
                    .transition(Transition::none()),
            );
    }
    r = r.child(
        cells_row
            .key(format!("{node_id}-cells"))
            .transition(Transition::none())
            .motion(Spring::NONE),
    );

    if interactive {
        r = r.hit();
        for act in node.on_select {
            r = act(r);
        }
        if has_row_dbl {
            for act in node.on_toggle_double_press {
                r = act(r);
            }
        }
    }
    r
}

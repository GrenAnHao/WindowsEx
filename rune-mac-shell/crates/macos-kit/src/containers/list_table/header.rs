use std::rc::Rc;

use rune::{Align, Color, Cursor, Drag, El, Icon, Phase, Shadow, TextStyle, Tx, col, el, icon, row, text};

use crate::icons::MacIcon;
use crate::materials::apply_scroll_edge_hard;
use crate::theme::MacTheme;
use crate::tokens::colors::{MacAccent, srgb_hex};
use crate::tokens::typography::{
    FONT_WEIGHT_BOLD, FONT_WEIGHT_MEDIUM, FONT_WEIGHT_SEMIBOLD, MacTextRole, MacTextStyleExt,
    MacTypography,
};

use super::models::{
    SortDirection, TABLE_FIRST_COLUMN_INSET_DIP, TABLE_GROUP_TITLE_H_DIP,
    TABLE_HEADER_SEP_H_DIP, TABLE_ROW_BG_INSET_X_DIP, TABLE_SORT_INDICATOR_W_DIP,
    TABLE_THUMBNAIL_INNER_DIP, TABLE_THUMBNAIL_RADIUS_DIP, TABLE_THUMBNAIL_SLOT_DIP,
};

#[derive(Clone, Copy, Debug, PartialEq)]
enum ColumnWidth {
    Fixed(f32),
    Flex(f32),
}

/// Column definition for [`MacTable`] and [`MacOutlineView`].
#[derive(Clone, Debug)]
pub struct MacTableColumn {
    pub id: String,
    pub title: String,
    width: ColumnWidth,
    pub align: Align,
    pub sortable: bool,
    pub resizable: bool,
}

impl MacTableColumn {
    /// Creates a flex-weighted column (`flex = 1.0`, start-aligned).
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            width: ColumnWidth::Flex(1.0),
            align: Align::Start,
            sortable: false,
            resizable: true,
        }
    }

    pub fn width(mut self, width_dip: f32) -> Self {
        self.width = ColumnWidth::Fixed(width_dip.max(24.0));
        self
    }

    pub fn flex(mut self, weight: f32) -> Self {
        self.width = ColumnWidth::Flex(weight.max(0.1));
        self
    }

    pub fn align(mut self, align: Align) -> Self {
        self.align = align;
        self
    }

    pub fn sortable(mut self, sortable: bool) -> Self {
        self.sortable = sortable;
        self
    }

    pub fn resizable(mut self, resizable: bool) -> Self {
        self.resizable = resizable;
        self
    }
}

/// Cell payload for [`MacTable`] and [`MacOutlineView`] rows.
pub enum MacTableCell {
    Text(String),
    Tabular(String),
    Slot(El),
}

impl MacTableCell {
    pub fn text(value: impl Into<String>) -> Self {
        Self::Text(value.into())
    }

    /// Monospace-digit tabular text (`'tnum' 1`) for aligned file sizes, counts, or timestamps.
    pub fn tabular(value: impl Into<String>) -> Self {
        Self::Tabular(value.into())
    }

    pub fn slot(el: El) -> Self {
        Self::Slot(el)
    }
}

/// Official `18×18` (`p = 2`) frame wrapping a `14×14 r = 2` file/document thumbnail with macOS 27
/// micro-drop shadow (`(0, 1) r=0 #000@0.25`) + crisp inner highlight (`sp=1 #FFF@0.25`).
///
/// Honors the Shadow + Clip rule by keeping `.clip_rounded` strictly on the inner child rather
/// than the shadowed outer frame.
pub fn mac_table_thumbnail_slot(content: El, theme: &MacTheme) -> El {
    let thumb_bg = if theme.dark {
        Color::WHITE.alpha(0.10)
    } else {
        Color::WHITE
    };
    let inner_clip = el()
        .size(TABLE_THUMBNAIL_INNER_DIP, TABLE_THUMBNAIL_INNER_DIP)
        .radius(TABLE_THUMBNAIL_RADIUS_DIP)
        .clip_rounded(TABLE_THUMBNAIL_RADIUS_DIP)
        .center()
        .child(content);

    let frame = el()
        .size(TABLE_THUMBNAIL_INNER_DIP, TABLE_THUMBNAIL_INNER_DIP)
        .radius(TABLE_THUMBNAIL_RADIUS_DIP)
        .fill(thumb_bg)
        .box_shadow(Shadow {
            x: 0.0,
            y: 1.0,
            blur: 0.0,
            spread: 0.0,
            color: Color::BLACK.alpha(0.25),
            inset: false,
        })
        .box_shadow(Shadow {
            x: 0.0,
            y: 0.0,
            blur: 0.0,
            spread: 1.0,
            color: Color::WHITE.alpha(0.25),
            inset: true,
        })
        .child(inner_clip);

    el().size(TABLE_THUMBNAIL_SLOT_DIP, TABLE_THUMBNAIL_SLOT_DIP)
        .padding(2.0)
        .center()
        .a11y_hidden()
        .child(frame)
}

/// Convenience helper building a [`mac_table_thumbnail_slot`] containing an icon glyph.
pub fn mac_table_thumbnail_icon(glyph: &'static Icon, tint: Color, theme: &MacTheme) -> El {
    mac_table_thumbnail_slot(icon(glyph, 10.0).color(tint).a11y_hidden(), theme)
}

/// Official macOS 27 `Table Group Title` (`0:2566`: `h = 45pt`, `pad = [24, 8, 7, 50]`, `11pt
/// Semibold (590)`, `Labels/Secondary`).
#[derive(Clone, Debug)]
pub struct MacTableGroupTitle {
    pub title: String,
    first_column_inset: f32,
    key: Option<String>,
}

impl MacTableGroupTitle {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            first_column_inset: TABLE_FIRST_COLUMN_INSET_DIP,
            key: None,
        }
    }

    pub fn first_column_inset(mut self, inset_dip: f32) -> Self {
        self.first_column_inset = inset_dip.max(0.0);
        self
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let palette = theme.palette();
        let style = TextStyle {
            weight: FONT_WEIGHT_SEMIBOLD,
            ..MacTypography::style(MacTextRole::Subheadline, false)
        };
        let mut node = row()
            .role("heading")
            .w_full()
            .h(TABLE_GROUP_TITLE_H_DIP)
            .pt(24.0)
            .pr(8.0)
            .pb(7.0)
            .pl(self.first_column_inset)
            .items_end()
            .child(text(self.title).font(style).color(palette.label_secondary).truncate());
        if let Some(k) = self.key {
            node = node.key(k);
        }
        node
    }
}

/// Subtle alternating zebra striping tint for odd data rows (`rgba(255,255,255, 0.025)` Dark,
/// `rgba(0,0,0, 0.025)` Light; boosted under `high_contrast`).
#[inline]
pub fn table_zebra_row_color(theme: &MacTheme) -> Color {
    let a = if theme.high_contrast { 0.06 } else { 0.025 };
    if theme.dark {
        Color::WHITE.alpha(a)
    } else {
        Color::BLACK.alpha(a)
    }
}

/// Official `Table Rows - Blank` filler row preserving subtle zebra striping with an absolute
/// `6 DIP`-inset rounded `_BG` capsule.
pub fn mac_table_blank_row(
    row_index: usize,
    row_height: f32,
    selection_radius: f32,
    alternating_rows: bool,
    theme: &MacTheme,
) -> El {
    let bg = if alternating_rows && row_index % 2 == 1 {
        table_zebra_row_color(theme)
    } else {
        Color::TRANSPARENT
    };
    let mut node = el()
        .key(format!("table-blank-row-{row_index}"))
        .w_full()
        .h(row_height)
        .a11y_hidden();
    if bg.a > 0.0 {
        node = node.child(row_bg_capsule(bg, selection_radius));
    }
    node
}

/// Absolute-positioned `_BG` pill (`6.0 DIP` left/right inset, `6.0 DIP` continuous squircle)
/// that never compresses column widths.
#[inline]
pub(super) fn row_bg_capsule(bg: Color, radius: f32) -> El {
    el().pin(
        Some(TABLE_ROW_BG_INSET_X_DIP),
        Some(0.0),
        Some(TABLE_ROW_BG_INSET_X_DIP),
        Some(0.0),
    )
    .radius(radius)
    .continuous_corners()
    .fill(bg)
    .a11y_hidden()
}

/// Inset rounded hover highlight capsule revealed via parent `.hover_group()` so unselected row
/// hovers never paint edge-to-edge sharp rectangles.
#[inline]
pub(super) fn row_hover_capsule(radius: f32, theme: &MacTheme) -> El {
    let hover_bg = if theme.dark {
        Color::WHITE.alpha(0.055)
    } else {
        Color::BLACK.alpha(0.04)
    };
    el().pin(
        Some(TABLE_ROW_BG_INSET_X_DIP),
        Some(0.0),
        Some(TABLE_ROW_BG_INSET_X_DIP),
        Some(0.0),
    )
    .radius(radius)
    .continuous_corners()
    .fill(hover_bg)
    .group_opacity(0.0, 1.0)
    .a11y_hidden()
}


/// Resolves `(selection_fill, primary_fg, secondary_fg)` enforcing macOS Responder Focus
/// exclusivity:
/// - Focused (`window_active && list_focused`): `#007AFF` accent blue + pure `#FFFFFF` text.
/// - Unfocused (`!window_active || !list_focused`): neutral gray (Dark `rgba(255,255,255, 0.11)`,
///   Light `rgba(0,0,0, 0.08)`) + regular foreground text colors (`label_primary` / `label_secondary`).
#[inline]
pub fn list_row_selection_colors(
    selected: bool,
    active_focused: bool,
    disabled: bool,
    theme: &MacTheme,
) -> (Color, Color, Color) {
    let palette = theme.palette();
    if selected {
        if active_focused {
            let active_fill = if theme.high_contrast {
                palette.table_selected_active
            } else if theme.accent == MacAccent::Blue {
                srgb_hex(0x007AFF, 1.0)
            } else {
                theme.accent_color()
            };
            (active_fill, Color::WHITE, Color::WHITE)
        } else {
            let inactive_fill = if theme.dark {
                Color::WHITE.alpha(if theme.high_contrast { 0.22 } else { 0.11 })
            } else {
                Color::BLACK.alpha(if theme.high_contrast { 0.18 } else { 0.08 })
            };
            (
                inactive_fill,
                palette.label_primary,
                palette.label_secondary,
            )
        }
    } else if disabled {
        (
            Color::TRANSPARENT,
            palette.label_tertiary,
            palette.label_quaternary,
        )
    } else {
        (
            Color::TRANSPARENT,
            palette.label_primary,
            palette.label_secondary,
        )
    }
}

#[inline]
pub(super) fn resolve_list_focus(
    window_active: bool,
    focused_override: Option<bool>,
    manager_focused_id: Option<&Option<String>>,
    widget_key: Option<&str>,
) -> bool {
    if !window_active {
        return false;
    }
    match focused_override {
        Some(f) => f,
        None => match manager_focused_id {
            Some(Some(fid)) => widget_key == Some(fid.as_str()),
            Some(None) => false,
            None => true,
        },
    }
}

#[inline]
pub(super) fn table_row_text_style(tabular: bool) -> TextStyle {
    // Official macOS 27 `Tables` / `Outline Views` bump row body weight by +100 (`Medium 510`).
    let base = TextStyle {
        weight: FONT_WEIGHT_MEDIUM,
        ..MacTypography::style(MacTextRole::Body, false)
    };
    if tabular { base.tabular_nums() } else { base }
}

#[inline]
fn table_header_text_style(sorted: bool) -> TextStyle {
    // Official `Column Header`:
    // sorted column = `11pt Bold (700) lh 14`, unsorted = `11pt Medium (510) lh 14`.
    TextStyle {
        weight: if sorted {
            FONT_WEIGHT_BOLD
        } else {
            FONT_WEIGHT_MEDIUM
        },
        ..MacTypography::style(MacTextRole::Subheadline, false)
    }
}

pub(super) fn apply_column_box(node: El, col_def: &MacTableColumn) -> El {
    let aligned = match col_def.align {
        Align::Start => node.justify_start(),
        Align::Center => node.justify_center(),
        Align::End => node.justify_end(),
    };
    match col_def.width {
        ColumnWidth::Fixed(w) => aligned.w(w).shrink(),
        ColumnWidth::Flex(weight) => aligned.grow(weight).shrink().min_w(0.0),
    }
}

pub(super) fn render_cell(
    cell: MacTableCell,
    col_def: &MacTableColumn,
    fg: Color,
    pl_dip: f32,
    pr_dip: f32,
    leading_thumb: Option<El>,
) -> El {
    let content = match cell {
        MacTableCell::Text(s) => text(s)
            .font(table_row_text_style(false))
            .color(fg)
            .truncate(),
        MacTableCell::Tabular(s) => text(s)
            .font(table_row_text_style(true))
            .color(fg)
            .truncate(),
        MacTableCell::Slot(el) => el,
    };
    let mut cell_row = row().h_full().pl(pl_dip).pr(pr_dip).gap(6.0).center_y();
    if let Some(thumb) = leading_thumb {
        cell_row = cell_row.child(thumb);
    }
    apply_column_box(cell_row.child(content), col_def)
}

pub(super) type SortBinder = Box<dyn Fn(&str, SortDirection, El) -> El>;
pub(super) type ResizeBinder = Box<dyn Fn(usize, f32, bool, &mut Tx)>;

pub(super) fn make_sort_binder<S: 'static>(
    f: impl Fn(&mut S, &str, SortDirection, &mut Tx) + 'static,
) -> SortBinder {
    let shared = Rc::new(f);
    Box::new(move |col_id: &str, next_dir: SortDirection, el: El| {
        let cb = Rc::clone(&shared);
        let id = col_id.to_owned();
        el.on_press_tx(move |s: &mut S, tx: &mut Tx| cb(s, &id, next_dir, tx))
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_header_with_binder(
    columns: &[MacTableColumn],
    header_height: f32,
    first_column_inset: f32,
    sort: Option<(&str, SortDirection)>,
    show_separators: bool,
    sticky_edge: bool,
    sticky_edge_height: f32,
    sort_binder: Option<&SortBinder>,
    resize_binder: Option<&Rc<ResizeBinder>>,
    theme: &MacTheme,
) -> El {
    let palette = theme.palette();
    let hairline = theme.hairline_dip();
    let sep_h = TABLE_HEADER_SEP_H_DIP.min(header_height);
    let col_sep_color = if theme.high_contrast {
        palette.table_column_separator
    } else if theme.dark {
        Color::WHITE.alpha(0.12)
    } else {
        Color::BLACK.alpha(0.12)
    };
    let header_bottom_color = if theme.high_contrast {
        palette.table_column_separator
    } else if theme.dark {
        Color::WHITE.alpha(0.10)
    } else {
        Color::BLACK.alpha(0.10)
    };

    let mut inner_row = row().w_full().h(header_height).center_y();
    let col_count = columns.len();

    for (idx, col_def) in columns.iter().enumerate() {
        let is_sorted = sort.is_some_and(|(id, _)| id == col_def.id);
        let dir = sort.and_then(|(id, d)| (id == col_def.id).then_some(d));
        let is_first = idx == 0;
        let is_last = idx + 1 == col_count;

        let pl_dip = if is_first { first_column_inset } else { 10.0 };
        let pr_dip = if is_last && col_def.align == Align::End {
            16.0
        } else {
            8.0
        };

        let label_el = text(col_def.title.clone())
            .font(table_header_text_style(is_sorted))
            .color(if is_sorted {
                palette.label_primary
            } else {
                palette.label_secondary
            })
            .truncate();

        let label_box = match col_def.align {
            Align::Start => row().grow(1.0).shrink().min_w(0.0).justify_start().child(label_el),
            Align::Center => row().grow(1.0).shrink().min_w(0.0).justify_center().child(label_el),
            Align::End => row().grow(1.0).shrink().min_w(0.0).justify_end().child(label_el),
        };

        // Right-aligned `13pt` sort indicator slot (`MacIcon::LIST_SORT_{ASC,DESC}`).
        let mut cell = row()
            .h(header_height)
            .pl(pl_dip)
            .pr(pr_dip)
            .gap(2.0)
            .center_y()
            .child(label_box);

        if let Some(sort_dir) = dir {
            let sort_glyph = match sort_dir {
                SortDirection::Ascending => &MacIcon::LIST_SORT_ASC,
                SortDirection::Descending => &MacIcon::LIST_SORT_DESC,
            };
            cell = cell.child(
                row()
                    .key(format!("sort-indicator-{}", col_def.id))
                    .size(TABLE_SORT_INDICATOR_W_DIP, header_height)
                    .center()
                    .a11y_hidden()
                    .child(icon(sort_glyph, 9.0).color(palette.label_secondary)),
            );
        }

        cell = apply_column_box(cell, col_def).key(format!("col-hdr-{}", col_def.id));
        if col_def.sortable
            && let Some(bind) = sort_binder
        {
            let next_dir = dir.map_or(SortDirection::Ascending, SortDirection::flipped);
            cell = bind(
                &col_def.id,
                next_dir,
                cell.hover(palette.fill_quaternary).radius(4.0).hit(),
            );
        }
        inner_row = inner_row.child(cell);

        // `1px` vertical column separator hairline (`height = 14 DIP`, vertically centered, `alpha 0.12`).
        if show_separators && idx + 1 < col_count {
            let mut sep = el()
                .key(format!("col-sep-{}", col_def.id))
                .w(hairline)
                .h(sep_h)
                .fill(col_sep_color);
            if col_def.resizable
                && let Some(cb_rc) = resize_binder
            {
                let cb = Rc::clone(cb_rc);
                let init_w = match col_def.width {
                    ColumnWidth::Fixed(w) => w,
                    ColumnWidth::Flex(_) => 140.0,
                };
                sep = sep
                    .hit()
                    .cursor(Cursor::ResizeColumn)
                    .on_drag_any(move |d: &mut Drag, tx: &mut Tx| match d.phase {
                        Phase::Down => {
                            d.data = init_w;
                            if d.clicks == 2 {
                                cb(idx, init_w, true, tx);
                            }
                        }
                        Phase::Move => {
                            tx.instant();
                            cb(idx, (d.data + d.dx).max(24.0), false, tx);
                        }
                        Phase::Up => {
                            if d.clicks == 2 && d.dx.abs() < 4.0 {
                                return;
                            }
                            let final_w = if d.cancelled() {
                                d.data
                            } else {
                                (d.data + d.dx).max(24.0)
                            };
                            cb(idx, final_w, false, tx);
                        }
                    });
            } else {
                sep = sep.a11y_hidden();
            }
            inner_row = inner_row.child(sep);
        }
    }

    let hdr = col()
        .key("mac-table-header")
        .role("row")
        .w_full()
        .h(header_height)
        .justify_center()
        .border_sides([0.0, 0.0, hairline, 0.0], header_bottom_color)
        .child(inner_row);

    if sticky_edge {
        let edge_h = sticky_edge_height.max(header_height);
        apply_scroll_edge_hard(
            col()
                .key("mac-table-sticky-edge")
                .w_full()
                .h(edge_h)
                .justify_end()
                .child(hdr),
            true,
            theme,
        )
    } else {
        hdr
    }
}

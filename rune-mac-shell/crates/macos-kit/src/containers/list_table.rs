//! macOS 27.0.2 Lists, Tables, and Outline Views (`MacList`, `MacTable`, `MacOutlineView`,
//! `MacTableGroupTitle`, `TableSelectionModel`, `TableColumnResizeState`).
//!
//! Aligned with Figma Track 5 `Tables` / `Outline Views` (`4356:13469`, `4356:10151`,
//! `4356:11854`, `0:2566`, `4356:12135`, `T5-P0-07`, `T5-P1-05`, `T5-P1-06`, `T5-P2-05`) and
//! `interactions.md` §4.2:
//! - `28pt` `Column Header` (`TABLE_HEADER_H_DIP`: `pt=4, pb=5` around `19pt` inner row) + `3pt`
//!   row gap + optional sticky `80pt` `Scroll Edge Effect - Hard` + first-column `pl = 50pt` inset.
//! - +100 bumped typography weights: header unsorted `11pt Medium (510)` Secondary / sorted `11pt
//!   Bold (700)` Primary, rows `13pt Medium (510)` (primary col `Labels/Primary`, secondary cols
//!   `Labels/Secondary`, Active-Selected all `#FFFFFF`), `Group Title` `11pt Semibold (590)`.
//! - Right-aligned `13×19` sort indicator slot using `MacIcon::LIST_SORT_{ASC,DESC}`.
//! - Absolute-positioned `_BG` selection & zebra capsules (`x = 10pt` inset both sides, `r = 8pt`)
//!   that never compress data column widths.
//! - Outline indentation `15pt / level` (`0, 15, 30, 45, 60`) with `9×20` primary-colored
//!   disclosure slot (`MacIcon::LIST_DISCLOSURE_{RIGHT,DOWN}`, `0° <-> 90°` `0.22s` spring,
//!   snapping immediately under `theme.reduce_motion`).
//! - `MacTableGroupTitle` (`45pt`), `Table Rows - Blank`, `14×14` thumbnail frame inside `18×18`,
//!   multi-select (`Cmd+Click` / `Shift+Click`), and column resize state helpers.

use std::f32::consts::FRAC_PI_2;
use std::rc::Rc;

use rune::{
    Align, Anim, Color, Cursor, Drag, El, Icon, Key, KeyEvent, Phase, Shadow, Spring, TextStyle,
    Transition, Tx, col, el, icon, row, text,
};

use crate::icons::MacIcon;
use crate::materials::apply_scroll_edge_hard;
use crate::overlay_host::FocusManager;
use crate::theme::MacTheme;
use crate::tokens::colors::{MacAccent, srgb_hex};
use crate::tokens::typography::{
    FONT_WEIGHT_BOLD, FONT_WEIGHT_MEDIUM, FONT_WEIGHT_SEMIBOLD, MacTextRole, MacTextStyleExt,
    MacTypography,
};

type Apply = Box<dyn FnOnce(El) -> El>;

/// Horizontal inset (`6.0 DIP` left and right) of the rounded selection, hover, and zebra capsules.
pub const TABLE_ROW_BG_INSET_X_DIP: f32 = 6.0;

/// Standardized compact list/table/outline row height (`24.0 DIP`).
pub const LIST_ROW_HEIGHT_COMPACT_DIP: f32 = 24.0;

/// Standardized regular list/table/outline row height (`28.0 DIP`).
pub const LIST_ROW_HEIGHT_STANDARD_DIP: f32 = 28.0;

/// Continuous squircle corner radius (`6.0 DIP`) for inset row selection/zebra/hover capsules.
pub const LIST_ROW_SELECTION_RADIUS_DIP: f32 = 6.0;

/// Fixed table header bar height (`24.0 DIP`).
pub const TABLE_HEADER_FIXED_H_DIP: f32 = 24.0;

/// Centered vertical column-separator hairline height inside the `24.0 DIP` table header (`14.0 DIP`).
pub const TABLE_HEADER_SEP_H_DIP: f32 = 14.0;

/// Clean first-column left inset (`16.0 DIP`) aligned with the `6 DIP` pill inset + `10 DIP` text inset.
pub const TABLE_FIRST_COLUMN_INSET_DIP: f32 = 16.0;

/// Vertical gap (`3.0pt`) separating the table header from data rows.
pub const TABLE_HEADER_BODY_GAP_DIP: f32 = 3.0;

/// Sticky `Scroll Edge Effect - Hard` header backdrop height (`80.0pt`).
pub const TABLE_STICKY_EDGE_H_DIP: f32 = 80.0;

/// Right-aligned sort indicator slot width (`13.0pt` inside header cell).
pub const TABLE_SORT_INDICATOR_W_DIP: f32 = 13.0;

/// Official `Table Group Title` height (`45.0pt`, `pad = [24, 8, 7, inset]`).
pub const TABLE_GROUP_TITLE_H_DIP: f32 = 45.0;

/// Strict Outline View per-level indentation increment (`16.0 DIP / child depth level`).
pub const OUTLINE_INDENT_PER_LEVEL_DIP: f32 = 16.0;

/// Independent Outline View left chevron hit-zone width (`18.0 DIP`) & height (`24.0 DIP`).
pub const OUTLINE_DISCLOSURE_SLOT_W_DIP: f32 = 18.0;
pub const OUTLINE_DISCLOSURE_SLOT_H_DIP: f32 = 24.0;

/// Centered vector `ChevronRight` glyph size (`12.0 × 12.0 DIP`) inside the `18×24 DIP` hit zone.
pub const OUTLINE_CHEVRON_ICON_SIZE_DIP: f32 = 12.0;

/// Smooth `0° -> 90°` clockwise chevron rotation duration (`150 ms`).
pub const OUTLINE_DISCLOSURE_DURATION_SECS: f32 = 0.15;

/// Official `18×18` outer slot wrapping a `14×14 r = 2` file/app thumbnail.
pub const TABLE_THUMBNAIL_SLOT_DIP: f32 = 18.0;
pub const TABLE_THUMBNAIL_INNER_DIP: f32 = 14.0;
pub const TABLE_THUMBNAIL_RADIUS_DIP: f32 = 2.0;

/// Outline disclosure chevron spring (`150 ms`, critically damped).
pub const OUTLINE_DISCLOSURE_SPRING: Spring = Spring::new(OUTLINE_DISCLOSURE_DURATION_SECS, 0.0);

/// Standardized macOS list/table/outline row height density (`24 DIP` compact / `28 DIP` standard).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum ListRowDensity {
    /// Compact `24.0 DIP` data rows.
    Compact,
    /// Standard `28.0 DIP` data rows.
    #[default]
    Standard,
}

impl ListRowDensity {
    /// Row height in DIPs (`24.0` compact or `28.0` standard).
    #[inline]
    pub const fn row_height_dip(self) -> f32 {
        match self {
            Self::Compact => LIST_ROW_HEIGHT_COMPACT_DIP,
            Self::Standard => LIST_ROW_HEIGHT_STANDARD_DIP,
        }
    }
}

/// Flattened visible row metadata used by [`resolve_outline_arrow_key`] for keyboard navigation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutlineNavRow {
    pub id: String,
    pub parent_id: Option<String>,
    pub has_children: bool,
    pub expanded: bool,
}

/// Keyboard navigation action emitted by [`MacOutlineView`] on `↑ / ↓ / ← / →`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutlineKeyAction {
    /// Move selection to a visible row (`↑ / ↓`, `←` to parent, or `→` to first child).
    Select(String),
    /// Expand (`true`) or collapse (`false`) a branch node (`→` / `←`).
    SetExpanded { id: String, expanded: bool },
}

/// Resolves macOS `NSOutlineView` keyboard arrow semantics (`↑ / ↓ / ← / →`) over visible rows.
pub fn resolve_outline_arrow_key(
    visible_rows: &[OutlineNavRow],
    selected_id: Option<&str>,
    key: &Key,
) -> Option<OutlineKeyAction> {
    if visible_rows.is_empty() {
        return None;
    }
    let cur_idx = selected_id.and_then(|sid| visible_rows.iter().position(|r| r.id == sid));
    match key {
        Key::Down => match cur_idx {
            Some(i) if i + 1 < visible_rows.len() => {
                Some(OutlineKeyAction::Select(visible_rows[i + 1].id.clone()))
            }
            Some(_) => None,
            None => Some(OutlineKeyAction::Select(visible_rows[0].id.clone())),
        },
        Key::Up => match cur_idx {
            Some(i) if i > 0 => Some(OutlineKeyAction::Select(visible_rows[i - 1].id.clone())),
            Some(_) => None,
            None => Some(OutlineKeyAction::Select(
                visible_rows[visible_rows.len() - 1].id.clone(),
            )),
        },
        Key::Right => {
            let idx = cur_idx?;
            let row = &visible_rows[idx];
            if row.has_children && !row.expanded {
                Some(OutlineKeyAction::SetExpanded {
                    id: row.id.clone(),
                    expanded: true,
                })
            } else if row.has_children
                && row.expanded
                && idx + 1 < visible_rows.len()
                && visible_rows[idx + 1].parent_id.as_deref() == Some(row.id.as_str())
            {
                Some(OutlineKeyAction::Select(visible_rows[idx + 1].id.clone()))
            } else {
                None
            }
        }
        Key::Left => {
            let idx = cur_idx?;
            let row = &visible_rows[idx];
            if row.has_children && row.expanded {
                Some(OutlineKeyAction::SetExpanded {
                    id: row.id.clone(),
                    expanded: false,
                })
            } else {
                row.parent_id
                    .as_ref()
                    .map(|parent_id| OutlineKeyAction::Select(parent_id.clone()))
            }
        }
        _ => None,
    }
}

/// Column sort direction shown in [`MacTable`] and [`MacOutlineView`] headers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SortDirection {
    Ascending,
    Descending,
}

impl SortDirection {
    /// Toggles between ascending and descending.
    #[inline]
    pub const fn flipped(self) -> Self {
        match self {
            Self::Ascending => Self::Descending,
            Self::Descending => Self::Ascending,
        }
    }
}

/// Multi-select table/outline state model (`interactions.md` §4.2):
/// - Plain click selects a single row and updates `anchor`.
/// - `Cmd + Click` toggles individual rows in the selection set.
/// - `Shift + Click` selects the inclusive range `[anchor..=index]`.
/// - Arrow-key navigation moves focus or extends selection when `Shift` is held.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TableSelectionModel {
    selected: Vec<usize>,
    anchor: Option<usize>,
    cursor: Option<usize>,
}

impl TableSelectionModel {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_selected(index: usize) -> Self {
        Self {
            selected: vec![index],
            anchor: Some(index),
            cursor: Some(index),
        }
    }

    #[inline]
    pub fn is_selected(&self, index: usize) -> bool {
        self.selected.binary_search(&index).is_ok()
    }

    #[inline]
    pub fn selected_indices(&self) -> &[usize] {
        &self.selected
    }

    #[inline]
    pub const fn anchor(&self) -> Option<usize> {
        self.anchor
    }

    #[inline]
    pub const fn cursor(&self) -> Option<usize> {
        self.cursor
    }

    pub fn clear(&mut self) {
        self.selected.clear();
        self.anchor = None;
        self.cursor = None;
    }

    /// Applies macOS multi-select click semantics (`Plain` / `Cmd+Click` / `Shift+Click`).
    pub fn click(&mut self, index: usize, cmd: bool, shift: bool, row_count: usize) {
        if row_count == 0 || index >= row_count {
            return;
        }
        if shift {
            let start = self.anchor.unwrap_or(index).min(row_count - 1);
            let (lo, hi) = if start <= index {
                (start, index)
            } else {
                (index, start)
            };
            self.selected.clear();
            for i in lo..=hi {
                self.selected.push(i);
            }
            if self.anchor.is_none() {
                self.anchor = Some(index);
            }
            self.cursor = Some(index);
        } else if cmd {
            match self.selected.binary_search(&index) {
                Ok(pos) => {
                    self.selected.remove(pos);
                }
                Err(pos) => {
                    self.selected.insert(pos, index);
                }
            }
            self.anchor = Some(index);
            self.cursor = Some(index);
        } else {
            self.selected.clear();
            self.selected.push(index);
            self.anchor = Some(index);
            self.cursor = Some(index);
        }
    }

    /// Moves keyboard focus by `delta` rows (`-1` Up / `+1` Down), extending selection when
    /// `extend_shift` is `true`.
    pub fn move_selection(&mut self, delta: isize, extend_shift: bool, row_count: usize) {
        if row_count == 0 {
            self.clear();
            return;
        }
        let max_idx = (row_count - 1) as isize;
        let current = self.cursor.or(self.anchor).unwrap_or(0) as isize;
        let next = (current + delta).clamp(0, max_idx) as usize;
        self.click(next, false, extend_shift, row_count);
    }
}

/// Interactive per-column width state with clamping and double-click auto-fit (`interactions.md`
/// §4.2).
#[derive(Clone, Debug, PartialEq)]
pub struct TableColumnResizeState {
    widths: Vec<f32>,
    min_widths: Vec<f32>,
    max_widths: Vec<f32>,
}

impl TableColumnResizeState {
    /// Creates a resize state from `(initial_width, min_width, max_width)` tuples.
    pub fn new(specs: impl IntoIterator<Item = (f32, f32, f32)>) -> Self {
        let mut widths = Vec::new();
        let mut min_widths = Vec::new();
        let mut max_widths = Vec::new();
        for (init, min_w, max_w) in specs {
            let lo = min_w.max(24.0);
            let hi = max_w.max(lo);
            widths.push(init.clamp(lo, hi));
            min_widths.push(lo);
            max_widths.push(hi);
        }
        Self {
            widths,
            min_widths,
            max_widths,
        }
    }

    /// Returns the current width for column `col_idx` if within bounds.
    #[inline]
    pub fn width_of(&self, col_idx: usize) -> Option<f32> {
        if col_idx < self.widths.len() {
            Some(self.widths[col_idx])
        } else {
            None
        }
    }

    /// Returns all current column widths in order.
    #[inline]
    pub fn widths(&self) -> &[f32] {
        &self.widths
    }

    /// Resizes column `col_idx` to `proposed_width`, clamped to `[min_w, max_w]`.
    pub fn resize_column(&mut self, col_idx: usize, proposed_width: f32) -> f32 {
        if col_idx >= self.widths.len() {
            return 0.0;
        }
        let clamped = proposed_width.clamp(self.min_widths[col_idx], self.max_widths[col_idx]);
        self.widths[col_idx] = clamped;
        clamped
    }

    /// Double-click column divider auto-fit: expands/shrinks column `col_idx` to fit
    /// `max_content_width_dip + cell_padding_dip`, clamped to `[min_w, max_w]`.
    pub fn auto_fit_column(
        &mut self,
        col_idx: usize,
        max_content_width_dip: f32,
        cell_padding_dip: f32,
    ) -> f32 {
        self.resize_column(col_idx, max_content_width_dip.max(0.0) + cell_padding_dip.max(0.0))
    }
}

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
fn row_bg_capsule(bg: Color, radius: f32) -> El {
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
fn row_hover_capsule(radius: f32, theme: &MacTheme) -> El {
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

/// Data row for [`MacTable`].
pub struct MacTableRow {
    pub id: String,
    pub cells: Vec<MacTableCell>,
    pub thumbnail: Option<El>,
    pub selected: bool,
    pub disabled: bool,
    actions: Vec<Apply>,
}

impl MacTableRow {
    pub fn new(id: impl Into<String>, cells: Vec<MacTableCell>) -> Self {
        Self {
            id: id.into(),
            cells,
            thumbnail: None,
            selected: false,
            disabled: false,
            actions: Vec::new(),
        }
    }

    /// Attaches a leading `18×18` thumbnail slot (typically from [`mac_table_thumbnail_slot`]).
    pub fn thumbnail(mut self, thumb: El) -> Self {
        self.thumbnail = Some(thumb);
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

    pub fn on_press<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.actions.push(Box::new(move |e: El| e.on_press(f)));
        self
    }

    pub fn on_press_tx<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.actions.push(Box::new(move |e: El| e.on_press_tx(f)));
        self
    }

    pub fn on_double_press<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.actions
            .push(Box::new(move |e: El| e.on_double_press(f)));
        self
    }
}

enum TableBodyEntry {
    Row(Box<MacTableRow>),
    GroupTitle(MacTableGroupTitle),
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
fn resolve_list_focus(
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
fn table_row_text_style(tabular: bool) -> TextStyle {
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

fn apply_column_box(node: El, col_def: &MacTableColumn) -> El {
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

fn render_cell(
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

type SortBinder = Box<dyn Fn(&str, SortDirection, El) -> El>;
type ResizeBinder = Box<dyn Fn(usize, f32, bool, &mut Tx)>;

fn make_sort_binder<S: 'static>(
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
fn build_header_with_binder(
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

/// macOS 27.0.2 Multi-Column Data Table (`24 DIP` fixed header with `1px × 14 DIP` vertical
/// separators + bottom divider, `24/28 DIP` rows, `6 DIP` inset `6 DIP` squircle selection/zebra
/// capsules, and global [`FocusManager`] Responder Focus exclusivity).
pub struct MacTable {
    key: Option<String>,
    columns: Vec<MacTableColumn>,
    entries: Vec<TableBodyEntry>,
    sort: Option<(String, SortDirection)>,
    sort_binder: Option<SortBinder>,
    resize_binder: Option<Rc<ResizeBinder>>,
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
}

impl Default for MacTable {
    fn default() -> Self {
        Self::new()
    }
}

impl MacTable {
    pub fn new() -> Self {
        Self {
            key: None,
            columns: Vec::new(),
            entries: Vec::new(),
            sort: None,
            sort_binder: None,
            resize_binder: None,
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

    pub fn row(mut self, row: MacTableRow) -> Self {
        self.entries.push(TableBodyEntry::Row(Box::new(row)));
        self
    }

    pub fn rows(mut self, rows: impl IntoIterator<Item = MacTableRow>) -> Self {
        self.entries
            .extend(rows.into_iter().map(|r| TableBodyEntry::Row(Box::new(r))));
        self
    }

    /// Inserts a `45pt` [`MacTableGroupTitle`] section header in the table stream.
    pub fn group_title(mut self, title: impl Into<String>) -> Self {
        self.entries
            .push(TableBodyEntry::GroupTitle(MacTableGroupTitle::new(title)));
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

    /// Registers an interactive column-separator drag/double-click callback receiving
    /// `(col_idx, proposed_width_dip, auto_fit_double_click, tx)`.
    pub fn on_column_resize(
        mut self,
        f: impl Fn(usize, f32, bool, &mut Tx) + 'static,
    ) -> Self {
        self.resize_binder = Some(Rc::new(Box::new(f)));
        self
    }

    /// Binds keyboard navigation directly on the focused table container.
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

    /// Explicitly marks whether this table owns active Responder Focus (`#007AFF` blue vs neutral gray).
    pub fn focused(mut self, focused: bool) -> Self {
        self.focused_override = Some(focused);
        self
    }

    /// Connects this table's key to the window-wide [`FocusManager`] for exclusive list focus.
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

    /// Enables the `80pt` sticky `Scroll Edge Effect - Hard` backdrop above/behind the column header.
    pub fn sticky_header_edge(mut self, enabled: bool) -> Self {
        self.sticky_header_edge = enabled;
        self
    }

    /// Overrides the sticky `Scroll Edge Effect - Hard` backdrop height (default `80.0pt`).
    pub fn sticky_header_height(mut self, height: f32) -> Self {
        self.sticky_header_height = height.max(TABLE_HEADER_FIXED_H_DIP);
        self
    }

    /// Overrides the first-column left inset (default `16.0 DIP`).
    pub fn first_column_inset(mut self, inset_dip: f32) -> Self {
        self.first_column_inset = inset_dip.max(8.0);
        self
    }

    /// Pads trailing empty space with blank zebra rows until at least `count` total rows are rendered.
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

    pub fn build(self, theme: &MacTheme) -> El {
        let hairline = theme.hairline_dip();
        let active_focused = resolve_list_focus(
            self.window_active,
            self.focused_override,
            self.manager_focused_id.as_ref(),
            self.key.as_deref(),
        );
        let mut root = col().w_full().role("table").focusable(true).no_focus_ring();
        if let Some(k) = self.key {
            root = root.key(k);
        }
        if let Some(kb) = self.key_binder {
            root = kb(root);
        }

        if !self.columns.is_empty() {
            let sort_ref = self
                .sort
                .as_ref()
                .map(|(id, dir)| (id.as_str(), *dir));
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

        let fallback_col = MacTableColumn::new("col", "");
        let col_count = self.columns.len();
        let mut body = col().w_full().py(TABLE_HEADER_BODY_GAP_DIP).gap(1.0);
        let mut data_row_idx = 0usize;

        for entry in self.entries {
            match entry {
                TableBodyEntry::GroupTitle(group) => {
                    body = body.child(
                        group
                            .first_column_inset(self.first_column_inset)
                            .build(theme),
                    );
                }
                TableBodyEntry::Row(item) => {
                    let item = *item;
                    let (sel_fill, primary_fg, secondary_fg) = list_row_selection_colors(
                        item.selected,
                        active_focused,
                        item.disabled,
                        theme,
                    );
                    let row_bg = if item.selected {
                        sel_fill
                    } else if self.alternating_rows && data_row_idx % 2 == 1 {
                        table_zebra_row_color(theme)
                    } else {
                        Color::TRANSPARENT
                    };
                    data_row_idx += 1;

                    let mut cells_row = row().w_full().h(self.row_height).center_y();
                    let mut thumb = item.thumbnail;
                    let cell_count = item.cells.len();

                    for (cidx, cell) in item.cells.into_iter().enumerate() {
                        let col_def = if cidx < col_count {
                            &self.columns[cidx]
                        } else {
                            &fallback_col
                        };
                        let is_first = cidx == 0;
                        let is_last = cidx + 1 == col_count.max(cell_count);
                        let fg = if is_first { primary_fg } else { secondary_fg };
                        let cell_thumb = if is_first { thumb.take() } else { None };
                        let pl_dip = if is_first {
                            self.first_column_inset
                        } else {
                            10.0
                        };
                        let pr_dip = if is_last && col_def.align == Align::End {
                            16.0
                        } else {
                            8.0
                        };

                        cells_row = cells_row
                            .child(render_cell(cell, col_def, fg, pl_dip, pr_dip, cell_thumb));
                        if self.column_separators && cidx + 1 < col_count && cidx + 1 < cell_count {
                            cells_row =
                                cells_row.child(el().w(hairline).h(self.row_height).a11y_hidden());
                        }
                    }

                    let row_id = item.id;
                    let interactive = !item.disabled && !item.actions.is_empty();
                    let mut r = el().key(row_id.clone()).role("row").w_full().h(self.row_height);
                    if row_bg.a > 0.0 {
                        r = r.child(
                            row_bg_capsule(row_bg, self.selection_radius)
                                .key(format!("{row_id}-bg"))
                                .transition(Transition::none()),
                        );
                    }
                    if interactive && !item.selected {
                        r = r
                            .hover_group()
                            .hover_motion(Anim::INSTANT, Anim::INSTANT)
                            .child(
                                row_hover_capsule(self.selection_radius, theme)
                                    .key(format!("{row_id}-hover"))
                                    .transition(Transition::none()),
                            );
                    }
                    r = r.child(
                        cells_row
                            .key(format!("{row_id}-cells"))
                            .transition(Transition::none())
                            .motion(Spring::NONE),
                    );

                    if interactive {
                        r = r.hit();
                        for act in item.actions {
                            r = act(r);
                        }
                    }
                    body = body.child(r);
                }
            }
        }

        while data_row_idx < self.min_visible_rows {
            body = body.child(mac_table_blank_row(
                data_row_idx,
                self.row_height,
                self.selection_radius,
                self.alternating_rows,
                theme,
            ));
            data_row_idx += 1;
        }

        root.child(body)
    }
}

/// Single-column item for [`MacList`].
pub struct MacListItem {
    pub id: String,
    pub label: String,
    pub detail: Option<String>,
    pub icon: Option<&'static Icon>,
    pub trailing: Option<El>,
    pub selected: bool,
    pub disabled: bool,
    actions: Vec<Apply>,
}

impl MacListItem {
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            detail: None,
            icon: None,
            trailing: None,
            selected: false,
            disabled: false,
            actions: Vec::new(),
        }
    }

    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn icon(mut self, icon: &'static Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn trailing(mut self, el: El) -> Self {
        self.trailing = Some(el);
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

    pub fn on_press<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.actions.push(Box::new(move |e: El| e.on_press(f)));
        self
    }

    pub fn on_press_tx<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.actions.push(Box::new(move |e: El| e.on_press_tx(f)));
        self
    }
}

/// macOS 27.0.2 Single-Column List (`24/28 DIP` rows, `13pt Medium (510)` labels, `6 DIP`-inset
/// `6 DIP` continuous squircle selection capsules, and global [`FocusManager`] focus exclusivity).
pub struct MacList {
    key: Option<String>,
    title: Option<String>,
    items: Vec<MacListItem>,
    key_binder: Option<Apply>,
    alternating_rows: bool,
    window_active: bool,
    focused_override: Option<bool>,
    manager_focused_id: Option<Option<String>>,
    row_height: f32,
    selection_radius: f32,
}

impl Default for MacList {
    fn default() -> Self {
        Self::new()
    }
}

impl MacList {
    pub fn new() -> Self {
        Self {
            key: None,
            title: None,
            items: Vec::new(),
            key_binder: None,
            alternating_rows: false,
            window_active: true,
            focused_override: None,
            manager_focused_id: None,
            row_height: LIST_ROW_HEIGHT_STANDARD_DIP,
            selection_radius: LIST_ROW_SELECTION_RADIUS_DIP,
        }
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn item(mut self, item: MacListItem) -> Self {
        self.items.push(item);
        self
    }

    pub fn items(mut self, items: impl IntoIterator<Item = MacListItem>) -> Self {
        self.items.extend(items);
        self
    }

    pub fn alternating_rows(mut self, alternating: bool) -> Self {
        self.alternating_rows = alternating;
        self
    }

    pub fn window_active(mut self, active: bool) -> Self {
        self.window_active = active;
        self
    }

    /// Explicitly marks whether this list owns active Responder Focus (`#007AFF` blue vs neutral gray).
    pub fn focused(mut self, focused: bool) -> Self {
        self.focused_override = Some(focused);
        self
    }

    /// Connects this list's key to the window-wide [`FocusManager`] for exclusive list focus.
    pub fn focus_manager(mut self, focus: &FocusManager) -> Self {
        self.manager_focused_id = Some(focus.focused().map(|id| id.as_str().to_owned()));
        self
    }

    /// Selects standardized compact (`24 DIP`) or standard (`28 DIP`) row height.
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

    /// Binds keyboard navigation directly on the focused list container.
    pub fn on_key<S: 'static>(
        mut self,
        f: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    ) -> Self {
        self.key_binder = Some(Box::new(move |e: El| e.on_key(f)));
        self
    }

    pub fn row_height(mut self, height: f32) -> Self {
        self.row_height = height.max(16.0);
        self
    }

    pub fn selection_radius(mut self, radius: f32) -> Self {
        self.selection_radius = radius.max(0.0);
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let palette = theme.palette();
        let active_focused = resolve_list_focus(
            self.window_active,
            self.focused_override,
            self.manager_focused_id.as_ref(),
            self.key.as_deref(),
        );
        let mut root = col()
            .w_full()
            .py(4.0)
            .gap(1.0)
            .role("list")
            .focusable(true)
            .no_focus_ring();
        if let Some(k) = self.key {
            root = root.key(k);
        }
        if let Some(kb) = self.key_binder {
            root = kb(root);
        }
        if let Some(title) = self.title {
            let hdr_style = TextStyle {
                weight: FONT_WEIGHT_SEMIBOLD,
                ..MacTypography::style(MacTextRole::Subheadline, false)
            };
            root = root.child(
                row()
                    .w_full()
                    .h(TABLE_HEADER_FIXED_H_DIP)
                    .px(16.0)
                    .center_y()
                    .child(text(title).font(hdr_style).color(palette.label_secondary)),
            );
        }

        for (idx, item) in self.items.into_iter().enumerate() {
            let (sel_fill, fg, detail_fg) =
                list_row_selection_colors(item.selected, active_focused, item.disabled, theme);
            let bg = if item.selected {
                sel_fill
            } else if self.alternating_rows && idx % 2 == 1 {
                table_zebra_row_color(theme)
            } else {
                Color::TRANSPARENT
            };

            let mut content = row()
                .w_full()
                .h(self.row_height)
                .px(16.0)
                .gap(6.0)
                .center_y();

            if let Some(ic) = item.icon {
                content = content.child(icon(ic, 13.0).color(fg).a11y_hidden());
            }
            content = content.child(
                text(item.label.clone())
                    .font(table_row_text_style(false))
                    .color(fg)
                    .truncate()
                    .grow(1.0)
                    .shrink(),
            );
            if let Some(detail) = item.detail {
                let detail_style = TextStyle {
                    weight: FONT_WEIGHT_MEDIUM,
                    ..MacTypography::style(MacTextRole::Subheadline, false)
                }
                .tabular_nums();
                content = content.child(text(detail).font(detail_style).color(detail_fg));
            }
            if let Some(trailing) = item.trailing {
                content = content.child(trailing);
            }

            let item_id = item.id;
            let interactive = !item.disabled && !item.actions.is_empty();
            let mut r = el()
                .key(item_id.clone())
                .role("listitem")
                .label(item.label)
                .w_full()
                .h(self.row_height);
            if bg.a > 0.0 {
                r = r.child(
                    row_bg_capsule(bg, self.selection_radius)
                        .key(format!("{item_id}-bg"))
                        .transition(Transition::none()),
                );
            }
            if interactive && !item.selected {
                r = r
                    .hover_group()
                    .hover_motion(Anim::INSTANT, Anim::INSTANT)
                    .child(
                        row_hover_capsule(self.selection_radius, theme)
                            .key(format!("{item_id}-hover"))
                            .transition(Transition::none()),
                    );
            }
            r = r.child(
                content
                    .key(format!("{item_id}-cells"))
                    .transition(Transition::none())
                    .motion(Spring::NONE),
            );

            if interactive {
                r = r.hit();
                for act in item.actions {
                    r = act(r);
                }
            }
            root = root.child(r);
        }
        root
    }
}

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

    #[allow(clippy::too_many_lines)]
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
            let sort_ref = self
                .sort
                .as_ref()
                .map(|(id, dir)| (id.as_str(), *dir));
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

        let mut flat_items = Vec::new();
        let mut nav_rows = Vec::new();
        let mut selected_id: Option<String> = None;
        let mut row_counter = 0usize;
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
        for entry in self.entries {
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

        if let Some(nav_binder) = self.nav_binder {
            root = nav_binder(nav_rows, selected_id, root);
        } else if let Some(kb) = self.key_binder {
            root = kb(root);
        }

        let palette = theme.palette();
        let hairline = theme.hairline_dip();
        let chev_spring = if theme.reduce_motion {
            Spring::NONE
        } else {
            OUTLINE_DISCLOSURE_SPRING
        };
        let col_count = self.columns.len();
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
                    let node = *node;
                    let (sel_fill, primary_fg, secondary_fg) = list_row_selection_colors(
                        node.selected,
                        active_focused,
                        node.disabled,
                        theme,
                    );
                    let bg = if node.selected {
                        sel_fill
                    } else if self.alternating_rows && row_idx % 2 == 1 {
                        table_zebra_row_color(theme)
                    } else {
                        Color::TRANSPARENT
                    };

                    // Independent `18×24 DIP` left chevron hit zone hosting a centered `12×12 DIP`
                    // vector `ChevronRight` rotating smoothly `0° -> 90°` over `150 ms`.
                    let mut disc_slot = row()
                        .key(format!("outline-disc-{}", node.id))
                        .size(OUTLINE_DISCLOSURE_SLOT_W_DIP, OUTLINE_DISCLOSURE_SLOT_H_DIP)
                        .center();
                    if has_children {
                        let disc_color = if node.selected && active_focused {
                            Color::WHITE
                        } else if node.disabled {
                            palette.label_tertiary
                        } else {
                            palette.label_secondary
                        };
                        let chev = icon(&MacIcon::CHEVRON_RIGHT, OUTLINE_CHEVRON_ICON_SIZE_DIP)
                            .key(format!("outline-chev-{}", node.id))
                            .color(disc_color)
                            .icon_rotation(if node.expanded { FRAC_PI_2 } else { 0.0 })
                            .motion(chev_spring);
                        if !node.on_toggle_press.is_empty() && !node.disabled {
                            let mut btn = disc_slot
                                .role("button")
                                .label(if node.expanded { "Collapse" } else { "Expand" })
                                .hover(if node.selected && active_focused {
                                    Color::WHITE.alpha(0.16)
                                } else {
                                    palette.fill_quaternary
                                })
                                .radius(4.0)
                                .hit()
                                .child(chev);
                            for act in node.on_toggle_press {
                                btn = act(btn);
                            }
                            disc_slot = btn;
                        } else {
                            disc_slot = disc_slot.child(chev.a11y_hidden());
                        }
                    }

                    // Strict `16 DIP` indentation increment per child depth level (`12 + depth * 16`).
                    let mut lead_cell = row()
                        .h_full()
                        .pl(12.0 + (depth as f32) * self.indent_per_level)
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

                    let mut cells_row = row().w_full().h(self.row_height).center_y();
                    if col_count > 0 {
                        lead_cell = apply_column_box(lead_cell, &self.columns[0]);
                        cells_row = cells_row.child(lead_cell);
                        for (cidx, cell) in node.cells.into_iter().enumerate() {
                            let col_pos = cidx + 1;
                            if col_pos >= col_count {
                                break;
                            }
                            let col_def = &self.columns[col_pos];
                            let is_last = col_pos + 1 == col_count;
                            let pr_dip = if is_last && col_def.align == Align::End {
                                16.0
                            } else {
                                8.0
                            };
                            if self.column_separators {
                                cells_row = cells_row
                                    .child(el().w(hairline).h(self.row_height).a11y_hidden());
                            }
                            cells_row = cells_row.child(render_cell(
                                cell,
                                col_def,
                                secondary_fg,
                                10.0,
                                pr_dip,
                                None,
                            ));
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
                        .h(self.row_height);
                    if bg.a > 0.0 {
                        r = r.child(
                            row_bg_capsule(bg, self.selection_radius)
                                .key(format!("{node_id}-bg"))
                                .transition(Transition::none()),
                        );
                    }
                    if interactive && !node.selected {
                        r = r
                            .hover_group()
                            .hover_motion(Anim::INSTANT, Anim::INSTANT)
                            .child(
                                row_hover_capsule(self.selection_radius, theme)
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

                    body = body.child(r);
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

#[cfg(test)]
mod tests {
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
}

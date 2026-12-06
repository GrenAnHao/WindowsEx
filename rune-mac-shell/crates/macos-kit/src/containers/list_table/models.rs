use rune::{Key, Spring};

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

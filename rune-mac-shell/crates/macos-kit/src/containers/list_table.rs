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

mod header;
mod list;
mod models;
mod outline;
mod table;

#[cfg(test)]
use rune::{Align, Color, El, Key, KeyEvent, col};
#[cfg(test)]
use crate::icons::MacIcon;
#[cfg(test)]
use crate::overlay_host::FocusManager;
#[cfg(test)]
use crate::theme::MacTheme;

#[cfg(test)]
mod tests;

pub use header::{
    MacTableCell, MacTableColumn, MacTableGroupTitle, list_row_selection_colors,
    mac_table_blank_row, mac_table_thumbnail_icon, mac_table_thumbnail_slot, table_zebra_row_color,
};
pub use list::{MacList, MacListItem};
pub use models::{
    LIST_ROW_HEIGHT_COMPACT_DIP, LIST_ROW_HEIGHT_STANDARD_DIP, LIST_ROW_SELECTION_RADIUS_DIP,
    ListRowDensity, OUTLINE_CHEVRON_ICON_SIZE_DIP, OUTLINE_DISCLOSURE_DURATION_SECS,
    OUTLINE_DISCLOSURE_SLOT_H_DIP, OUTLINE_DISCLOSURE_SLOT_W_DIP, OUTLINE_DISCLOSURE_SPRING,
    OUTLINE_INDENT_PER_LEVEL_DIP, OutlineKeyAction, OutlineNavRow, SortDirection,
    TABLE_FIRST_COLUMN_INSET_DIP, TABLE_GROUP_TITLE_H_DIP, TABLE_HEADER_BODY_GAP_DIP,
    TABLE_HEADER_FIXED_H_DIP, TABLE_HEADER_SEP_H_DIP, TABLE_ROW_BG_INSET_X_DIP,
    TABLE_SORT_INDICATOR_W_DIP, TABLE_STICKY_EDGE_H_DIP, TABLE_THUMBNAIL_INNER_DIP,
    TABLE_THUMBNAIL_RADIUS_DIP, TABLE_THUMBNAIL_SLOT_DIP, TableColumnResizeState,
    TableSelectionModel, resolve_outline_arrow_key,
};
pub use outline::{MacOutlineNode, MacOutlineView};
pub use table::{MacTable, MacTableRow};

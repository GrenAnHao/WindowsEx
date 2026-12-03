//! macOS 27.0.2 Containers: Forms, Group Boxes, Lists, Tables, Outline Views, Split Views, and
//! Scroll Areas.

pub mod form;
pub mod list_table;
pub mod scroll;
pub mod split_view;

pub use form::{
    FORM_HORIZONTAL_INSET_DIP, FORM_ROW_GAP_DIP, FORM_ROW_MIN_H_DIP, FormLeadingAccessory,
    FormTrailingAccessory, GROUP_BOX_FILL_ALPHA, MacFormBadge, MacFormBadgeSize, MacFormRow,
    MacGroupBox, MacGroupedForm,
};
pub use list_table::{
    MacList, MacListItem, MacOutlineNode, MacOutlineView, MacTable, MacTableCell, MacTableColumn,
    MacTableGroupTitle, MacTableRow, OUTLINE_DISCLOSURE_SLOT_H_DIP, OUTLINE_DISCLOSURE_SLOT_W_DIP,
    OUTLINE_DISCLOSURE_SPRING, OUTLINE_INDENT_PER_LEVEL_DIP, SortDirection,
    TABLE_FIRST_COLUMN_INSET_DIP, TABLE_GROUP_TITLE_H_DIP, TABLE_HEADER_BODY_GAP_DIP,
    TABLE_ROW_BG_INSET_X_DIP, TABLE_SORT_INDICATOR_W_DIP, TABLE_STICKY_EDGE_H_DIP,
    TABLE_THUMBNAIL_INNER_DIP, TABLE_THUMBNAIL_RADIUS_DIP, TABLE_THUMBNAIL_SLOT_DIP,
    TableColumnResizeState, TableSelectionModel, mac_table_blank_row, mac_table_thumbnail_icon,
    mac_table_thumbnail_slot,
};
pub use scroll::{
    MacScrollArea, MacScrollAxes, MacScrollState, MacScrollbar, MacScrollbarAxis,
    MacScrollbarController, MacScrollbarState, SCROLLBAR_EXPAND_SPRING, SCROLLBAR_HIDE_DELAY_MS,
    SCROLLBAR_HOVER_ZONE_DIP, SCROLLBAR_MIN_THUMB_DIP, SCROLLBAR_REVEAL_SPRING,
    SCROLLBAR_THUMB_EXPANDED_WIDTH_DIP, compute_mac_scrollbar_thumb_metrics,
    compute_mac_scrollbar_thumb_metrics_axis, compute_mac_scrollbar_thumb_metrics_axis_with_width,
    compute_overscroll_thumb_length,
};
pub use split_view::{
    MacSplitView, SIDEBAR_COLLAPSE_THRESHOLD_RATIO, SPLIT_VIEW_DIVIDER_HIT_W_DIP,
    SPLIT_VIEW_MAX_SIDEBAR_W_DIP, SPLIT_VIEW_MIN_SIDEBAR_W_DIP,
    SPLIT_VIEW_SAVE_DIALOG_SIDEBAR_W_DIP, SPLIT_VIEW_WINDOW_SIDEBAR_W_DIP,
    SidebarSplitCollapseState, SplitViewPreset, evaluate_split_drag_width,
};

//! macOS 27.0.2 Overlays, Dialogs, Notifications, Tooltips, and Shell Previews.

pub mod alert_sheet;
pub mod menu;
pub mod notification;
pub mod popover;
pub mod shell_preview;
pub mod tooltip;

pub use alert_sheet::{
    ALERT_ICON_RADIUS_DIP, ALERT_ICON_SIZE_DIP, AlertAction, AlertActionRole, AlertLayout,
    AlertLayoutMetrics, MacAlert, MacSaveDialog, MacSheet, SHEET_MODAL_OVERLAY_ALPHA,
    SaveDialogButtonMetrics, SaveDialogSize, SheetMotionState, alert_layout_metrics,
    save_dialog_button_metrics, sheet_transition,
};
pub use menu::{
    MENU_BLINK_FADEOUT_MS, MENU_BLINK_OFF_MS, MENU_BLINK_ON_MS, MENU_BLINK_TOTAL_MS,
    MENU_HOVER_KEY_BLUE_HEX, MENU_SUBMENU_OVERLAP_X_DIP, MacMenu, MacMenuEntry, MacMenuHeader,
    MacMenuItem, MacMenuSeparator, MenuConfirmFlashPhase, MenuConfirmFlashState,
    SUBMENU_SAFE_TRIANGLE_MS, SubmenuSafeTriangle,
};
pub use notification::{
    MINI_HUD_HEIGHT_DIP, MINI_HUD_SUBTITLE_HEIGHT_DIP, MINI_HUD_WIDTH_DIP, MacMiniHud,
    MacNotificationAction, MacNotificationBanner, MiniHudKind, NotificationPresentation,
    NotificationStackLayer, notification_stack_layers,
};
pub use popover::{
    MacPopover, POPOVER_ARROW_HEIGHT_DIP, POPOVER_ARROW_MIN_EDGE_INSET_DIP,
    POPOVER_ARROW_NECK_FILLET_DIP, POPOVER_ARROW_TIP_RADIUS_DIP, POPOVER_ARROW_WIDTH_DIP,
    POPOVER_CORNER_CARTOUCHE_TIP_INSET_DIP, POPOVER_REVEAL_INITIAL_SCALE,
    POPOVER_SIDE_ARROW_MIN_HEIGHT_DIP, PopoverArrowAlignment, PopoverEdge, PopoverMotionMetrics,
};
pub use shell_preview::{
    DOCK_PREVIEW_DOT_GAP_DIP, DOCK_PREVIEW_FISHEYE_RADIUS_DIP, DOCK_PREVIEW_ICON_GAP_DIP,
    DOCK_PREVIEW_ICON_SIZE_DIP, DOCK_PREVIEW_MAX_SCALE, DOCK_PREVIEW_PAD_BOTTOM_DIP,
    DOCK_PREVIEW_PAD_X_DIP, DockPreviewItem, DockPreviewSlotTransform, DockPreviewState,
    MENUBAR_POLARITY_LUMA_HIGH, MENUBAR_POLARITY_LUMA_LOW, MacDockPreview, MacMenuBarPreview,
    MenuBarHeightMode, MenuBarPolarity, MenuBarPolarityState, compute_dock_preview_fisheye,
    cosine_bell_weight, next_menubar_polarity_for_luma,
};
pub use tooltip::{
    MacTooltip, TOOLTIP_COLD_DELAY_MS, TOOLTIP_WARM_WINDOW_MS, TooltipWarmupPool,
};

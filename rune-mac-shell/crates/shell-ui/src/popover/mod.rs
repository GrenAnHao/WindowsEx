//! Shared frosted-glass `PopoverView` for macOS Sequoia Bento Control Center, Dropdown Menus,
//! and About This PC summary cards — with zero outer HWND shadow clipping and full `zh-CN` /
//! `en-US` localization.

mod control_center;
mod control_center_sheets;
mod battery;
mod hit_test;
mod icons;
mod layout;
mod menu;
mod model;
mod notification;
mod notification_widgets;
mod render;
mod stack_editor;
mod stack_editor_carousel;
mod widget_gallery;
mod widget_gallery_grid;
mod widget_inspector;
mod widget_settings;
mod widget_settings_panels;
mod window_fan;
mod window_fan_layout;

pub use battery::{
    BatteryPopoverState, battery_wear_percent, compute_battery_popover_height_dip,
    format_duration_for_locale, format_duration_localized, format_watts_mw,
};
pub use crate::tokens::{
    ABOUT_PC_HEIGHT_DIP, ABOUT_PC_WIDTH_DIP, BATTERY_POPOVER_BAR_HEIGHT_DIP,
    BATTERY_POPOVER_HEIGHT_DIP, BATTERY_POPOVER_PAD_DIP, BATTERY_POPOVER_TILE_GAP_DIP,
    BATTERY_POPOVER_TILE_HEIGHT_DIP, BATTERY_POPOVER_TILE_RADIUS_DIP, BATTERY_POPOVER_WIDTH_DIP,
    CC_BENTO_COL_W_DIP, CC_BENTO_ROW1_HEIGHT_DIP,
    CC_BENTO_ROW2_HEIGHT_DIP, CC_CONNECTIVITY_CIRCLE_SIZE_DIP, CC_CONNECTIVITY_PAD_DIP,
    CC_CONNECTIVITY_ROW_GAP_DIP, CC_CONNECTIVITY_ROW_HEIGHT_DIP, CC_CONNECTIVITY_ROW_RADIUS_DIP,
    CC_FLOATING_SHEET_BACKDROP_SCALE, CC_FLOATING_SHEET_GRABBER_H_DIP,
    CC_FLOATING_SHEET_GRABBER_W_DIP, CC_FLOATING_SHEET_HEADER_CIRCLE_DIP,
    CC_FLOATING_SHEET_RADIUS_DIP, CC_FLOATING_SHEET_SCRIM_ALPHA, CC_FLOATING_SHEET_WIDTH_DIP,
    CC_FOOTER_HEIGHT_DIP, CC_FULL_CARD_HEIGHT_DIP, CC_GAP_DIP, CC_GESTURE_CLICK_SLOP_DIP,
    CC_LANG_PAD_DIP, CC_LANG_SEGMENT_RADIUS_DIP, CC_LOCALE_PILL_W_DIP, CC_MEDALLION_SIZE_DIP,
    CC_MODULE_RADIUS_DIP, CC_PAD_DIP, CC_PULL_DOWN_OPEN_THRESHOLD_DIP,
    CC_SHEET_PUSH_UP_CLOSE_THRESHOLD_DIP, CC_TELEMETRY_PILL_W_DIP, CC_TOGGLE_CARD_HEIGHT_DIP,
    CC_TOGGLE_GAP_DIP, CC_TOGGLE_PAD_X_DIP, CC_TOGGLE_SUBTITLE_FONT_SIZE_DIP,
    CC_TOGGLE_TITLE_FONT_SIZE_DIP, CONTROL_CENTER_TOTAL_HEIGHT_DIP, CONTROL_CENTER_WIDTH_DIP, DOWNLOADS_STACK_FOOTER_HEIGHT_DIP,
    DOWNLOADS_STACK_HEADER_HEIGHT_DIP, DOWNLOADS_STACK_MAX_ITEMS,
    DOWNLOADS_STACK_POPOVER_WIDTH_DIP, DOWNLOADS_STACK_ROW_HEIGHT_DIP,
    NETWORK_POPOVER_HEIGHT_DIP, NETWORK_POPOVER_WIDTH_DIP, POPOVER_CORNER_RADIUS_DIP,
    POPOVER_MENU_CORNER_RADIUS_DIP, POPOVER_MENU_FONT_SIZE_DIP,
    POPOVER_MENU_HEADER_HEIGHT_DIP, POPOVER_MENU_ICON_SLOT_WIDTH_DIP, POPOVER_MENU_ITEM_GAP_DIP,
    POPOVER_MENU_MAX_WIDTH_DIP, POPOVER_MENU_MIN_WIDTH_DIP, POPOVER_MENU_PADDING_DIP,
    POPOVER_MENU_ROW_HEIGHT_DIP, POPOVER_MENU_ROW_RADIUS_DIP,
    POPOVER_MENU_SEPARATOR_SLOT_HEIGHT_DIP, POPOVER_MENU_SHORTCUT_FONT_SIZE_DIP,
    POPOVER_MENU_TITLE_HEIGHT_DIP, POPOVER_SHADOW_MARGIN_DIP, POPOVER_SOFT_CLIP_BOTTOM_DIP,
    POPOVER_SOFT_CLIP_EDGE_DIP, POPOVER_TOOLTIP_CORNER_RADIUS_DIP, VOLUME_HUD_CORNER_RADIUS_DIP,
    VOLUME_HUD_HEIGHT_DIP, VOLUME_HUD_ICON_BOX_RADIUS_DIP, VOLUME_HUD_ICON_SIZE_DIP,
    VOLUME_HUD_MARGIN_RIGHT_DIP, VOLUME_HUD_MARGIN_TOP_DIP, VOLUME_HUD_PAD_X_DIP,
    VOLUME_HUD_PAD_Y_DIP, VOLUME_HUD_TRACK_HEIGHT_DIP, VOLUME_HUD_TRACK_RADIUS_DIP,
    VOLUME_HUD_WIDTH_DIP, WINDOW_FAN_CARD_GAP_DIP, WINDOW_FAN_CARD_HEIGHT_DIP,
    WINDOW_FAN_CARD_MIN_WIDTH_DIP, WINDOW_FAN_CARD_PAD_DIP, WINDOW_FAN_CARD_RADIUS_DIP,
    WINDOW_FAN_CARD_WIDTH_DIP, WINDOW_FAN_CORNER_RADIUS_DIP, WINDOW_FAN_HEADER_GAP_DIP,
    WINDOW_FAN_HEADER_HEIGHT_DIP, WINDOW_FAN_MAX_CARDS, WINDOW_FAN_MAX_WIDTH_DIP,
    WINDOW_FAN_PADDING_DIP, WINDOW_FAN_THUMB_HEIGHT_DIP, WINDOW_FAN_THUMB_RADIUS_DIP,
    WINDOW_FAN_TITLE_HEIGHT_DIP,
};

pub use hit_test::{hit_test_menu_item_at, hit_test_menu_with_submenu_at, hit_test_window_fan_card_at};
pub use icons::{
    ETHERNET_RJ45_ICON, WIFI_BARS_1_ICON, WIFI_BARS_2_ICON, WIFI_BARS_3_ICON, WIFI_OFF_SLASH_ICON,
    wifi_signal_icon_for_bars,
};
pub use layout::{
    POPOVER_SUBMENU_GAP_DIP, compute_max_submenu_width_dip, compute_menu_submenu_layout_dip,
    compute_popover_size_dip,
};
pub use model::{
    AboutPcState, AudioOutputDeviceItem, BluetoothDeviceViewItem, CC_SLIDER_LENS_H_DIP,
    CC_SLIDER_LENS_W_DIP, CC_SLIDER_THUMB_REST_H_DIP, CC_SLIDER_THUMB_REST_W_DIP,
    CC_SOUND_OUTPUT_MAX_VISIBLE, CC_SOUND_OUTPUT_ROW_HEIGHT_DIP, ControlCenterHitZone,
    ControlCenterNetworkKind, ControlCenterSheetKind, ControlCenterState,
    DOWNLOADS_STACK_OPEN_FOLDER_PREFIX, DOWNLOADS_STACK_OPEN_ITEM_PREFIX, DownloadsStackAction,
    DownloadsStackItem, EthernetAdapterViewItem, MenuConfirmFlashPhase, MenuItemHit,
    MenuSubmenuLayoutDip, MenuSubmenuSide, NetworkMenuState, NetworkMenuTab, PopoverBoolCallback,
    PopoverBtToggleDeviceCallback, PopoverCallbacks, PopoverContent, PopoverLocaleCallback,
    PopoverMenuActionCallback, PopoverMenuItem, PopoverNotificationIdCallback,
    PopoverSheetChangedCallback, PopoverSimpleCallback, PopoverStageAnimModeCallback,
    PopoverStageSpringPresetCallback, PopoverStackEditorCallback, PopoverState,
    PopoverBlurStrengthCallback, PopoverGlassEffectStyleCallback,
    PopoverWindowAnimationStyleCallback,
    PopoverSubmenuChangedCallback, PopoverVolumeCallback, PopoverWidgetAddCallback,
    PopoverWidgetCategoryCallback, PopoverWidgetDevCallback, PopoverWidgetDragCallback,
    PopoverWidgetDragEvent, PopoverWidgetDragSource, PopoverWidgetNodeCallback,
    PopoverWidgetPreviewRequestCallback, PopoverWidgetSettingsCallback,
    PopoverWifiConnectPasswordCallback, PopoverWifiConnectSavedCallback, PopoverWiredToggleCallback,
    RgbaImage, StageManagerCcState, WifiNetworkViewItem,
    control_center_sound_outputs_extra_height_dip, format_bluetooth_subtitle,
    format_wifi_subtitle, format_wired_subtitle, parse_downloads_stack_action,
    popover_corner_radius_dip,
};
#[allow(unused_imports)]
pub(crate) use model::{CcRowGestureState, ControlCenterSliderKind, MenuConfirmFlash};
pub use notification::{
    NC_CARD_ATTRIBUTION_EXTRA_DIP, NC_CARD_GAP_DIP, NC_CARD_HEIGHT_DIP,
    NC_CARD_MORE_BADGE_EXTRA_DIP, NC_EMPTY_HEIGHT_DIP, NC_FOOTER_HEIGHT_DIP, NC_GROUP_GAP_DIP,
    NC_GROUP_HEADER_HEIGHT_DIP, NC_HEADER_HEIGHT_DIP, NC_MAX_LIST_HEIGHT_DIP, NC_MAX_VISIBLE_CARDS,
    NOTIFICATION_CENTER_WIDTH_DIP, NotificationCenterState, NotificationGroup,
    NotificationItemView, compute_notification_center_list_height_dip, group_notification_items,
};
pub use notification_widgets::{
    NC_ACCESSORY_STRIP_HEIGHT_DIP, compute_nc_accessory_section_height_dip,
};
pub use render::{build_volume_hud_tree, popover_poll, popover_view};
pub use stack_editor::{
    STACK_EDITOR_HEIGHT_DIP, STACK_EDITOR_WIDTH_DIP, StackEditorAction, StackEditorEntryView,
    StackEditorState, stack_editor_size_dip,
};
pub use widget_gallery::{
    WIDGET_GALLERY_HEIGHT_DIP, WIDGET_GALLERY_WIDTH_DIP, WidgetGalleryActiveDrag,
    WidgetGalleryMode, WidgetGallerySizeFilter, WidgetGalleryState,
};
pub use widget_inspector::{
    WIDGET_INSPECTOR_HEIGHT_DIP, WIDGET_INSPECTOR_WIDTH_DIP, WidgetDevInspectorState,
    WidgetInspectorTab,
};
pub use widget_settings::{
    WIDGET_SETTINGS_HEIGHT_DIP, WIDGET_SETTINGS_WIDTH_DIP, WidgetSettingsAction,
    WidgetSettingsCityItem, WidgetSettingsState,
};
pub use window_fan::{
    WINDOW_FAN_SELECT_PREFIX, WindowFanCard, WindowFanCardHit, WindowFanHoverCallback,
    WindowFanSelectAction, WindowFanSelectCallback, compute_window_fan_card_width_dip,
    parse_window_fan_action,
};
pub use window_fan_layout::{
    FanCardPose, WindowFanArcLayout, compute_window_fan_arc_layout, fan_card_angle_deg,
    hit_test_arc_card, hover_card_at, point_in_pose, pose_on_arc,
};

#[cfg(test)]
mod tests;

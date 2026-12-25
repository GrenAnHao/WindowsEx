//! `shell-ui`: pure declarative Rune UI views (`MenuBarView`, `DockView`, `PopoverView`,
//! and `SpotlightView`) with full `zh-CN` / `en-US` localization and zero Win32 dependencies so
//! headless layout & GPU snapshot tests run anywhere.

#![forbid(unsafe_code)]
#![cfg_attr(not(test), warn(clippy::too_many_lines))]

pub mod appearance;
pub mod apps_launcher;
pub mod colors;
pub mod dock;
pub mod home_indicator;
pub mod i18n;
pub mod menubar;
pub mod motion;
pub mod motion_config;
pub mod optical_lab;
pub mod popover;
pub mod settings_window;
pub mod spotlight;
pub mod stage_manager;
pub mod state;
pub mod toast_banner;
pub mod tokens;
pub mod tray_strip;
pub mod widget_renderer;

pub use macos_optical::{MipmapIconHandle, MipmapIconPayload};
pub use appearance::{GlassEffectStyle, WindowAnimationStyle};
pub use apps_launcher::{
    APPS_LAUNCHER_CHIPS_HEIGHT_DIP, APPS_LAUNCHER_CORNER_RADIUS_DIP, APPS_LAUNCHER_GRID_COLUMNS,
    APPS_LAUNCHER_HEIGHT_DIP, APPS_LAUNCHER_INNER_RADIUS_DIP, APPS_LAUNCHER_MAX_RECENT,
    APPS_LAUNCHER_PADDING_DIP, APPS_LAUNCHER_RECENT_SECTION_HEIGHT_DIP,
    APPS_LAUNCHER_SEARCH_HEIGHT_DIP, APPS_LAUNCHER_SECTION_HEADER_HEIGHT_DIP,
    APPS_LAUNCHER_TILE_GAP_DIP, APPS_LAUNCHER_TILE_HEIGHT_DIP, APPS_LAUNCHER_TILE_ICON_SIZE_DIP,
    APPS_LAUNCHER_TILE_WIDTH_DIP, APPS_LAUNCHER_WIDTH_DIP, AppsLauncherCallbacks,
    AppsLauncherCategory, AppsLauncherItem, AppsLauncherPinCallback, AppsLauncherQueryCallback,
    AppsLauncherSimpleCallback, AppsLauncherState, AppsLauncherStringCallback,
    AppsLauncherSyncQueryCallback, AppsLauncherVisibleStartCallback, LaunchpadAnimPhase,
    apps_launcher_poll, apps_launcher_view,
};
pub use dock::{
    DOCK_APPS_LAUNCHER_APP_ID, DOCK_ATTENTION_BOUNCE_CYCLE_SECS, DOCK_ATTENTION_BOUNCE_HOP_SECS,
    DOCK_ATTENTION_BOUNCE_HOPS, DOCK_ATTENTION_BOUNCE_PEAK_DIP, DOCK_AUTO_HIDE_OFFSET_Y_DIP,
    DOCK_BOTTOM_MARGIN_DIP, DOCK_CONFIG_MAX_ICON_SIZE_DIP, DOCK_CONFIG_MIN_ICON_SIZE_DIP,
    DOCK_CORNER_RADIUS_DIP, DOCK_DIVIDER_EXTRA_SPAN_DIP, DOCK_DIVIDER_HEIGHT_DIP,
    DOCK_DIVIDER_SIDE_MARGIN_DIP, DOCK_DIVIDER_SLOT_SPAN_DIP, DOCK_DIVIDER_WIDTH_DIP,
    DOCK_DOT_GAP_DIP, DOCK_DOT_LIGHT_LUMA_HIGH, DOCK_DOT_LIGHT_LUMA_LOW, DOCK_DOT_SIZE_DIP,
    DOCK_DRAG_OUT_ALPHA, DOCK_DRAG_OUT_THRESHOLD_DIP, DOCK_DRAG_THRESHOLD_DIP,
    DOCK_FISHEYE_RADIUS_DIP, DOCK_GAUSSIAN_SIGMA_DIP, DOCK_HOVER_HYSTERESIS_BOTTOM_DIP,
    DOCK_HOVER_HYSTERESIS_TOP_DIP, DOCK_HOVER_HYSTERESIS_X_DIP, DOCK_ICON_BASE_SIZE_DIP,
    DOCK_ICON_CORNER_RADIUS_DIP, DOCK_ICON_GAP_DIP, DOCK_MAX_MAGNIFY_SCALE, DOCK_MAX_SCALE,
    DOCK_MIN_ICON_SIZE_DIP, DOCK_MIN_MAGNIFY_SCALE, DOCK_MIN_WINDOW_HEIGHT_DIP,
    DOCK_PAD_BOTTOM_DIP, DOCK_PAD_TOP_DIP, DOCK_PAD_X_DIP, DOCK_PILL_HEIGHT_DIP,
    DOCK_SCREEN_EDGE_MARGIN_DIP, DOCK_SHADOW_MARGIN_DIP, DOCK_TOOLTIP_ARROW_CLEARANCE_DIP,
    DOCK_TOOLTIP_GAP_DIP, DOCK_TOOLTIP_HEIGHT_DIP, DOCK_TOOLTIP_MIN_WIDTH_DIP,
    DOCK_TOOLTIP_PAD_X_DIP, DOCK_TOOLTIP_SIDE_MARGIN_DIP, DOCK_WINDOW_HEADROOM_EXTRA_DIP,
    DOCK_WINDOW_HEIGHT_DIP, DockAxisSegment, DockAxisSegmentKind, DockFisheyeParams,
    DockLayoutConfig, DockScaleMetrics, DockSolvedDivider, DockSolvedFrame, DockSolvedSlot,
    DockSolvedTooltip, compute_dock_fisheye,
    compute_dock_fisheye_anchored_with_envelope_and_scale, compute_dock_fisheye_with_envelope,
    compute_dock_fisheye_with_envelope_and_scale, compute_dock_fisheye_with_envelope_scaled,
    compute_dock_fisheye_with_trash, compute_dock_max_canvas_size_dip, compute_dock_pill_bounds,
    compute_dock_pill_bounds_for_layout, compute_dock_pill_bounds_for_layout_with_metrics,
    compute_dock_pill_bounds_with_metrics, compute_dock_pill_bounds_with_trash,
    compute_dock_window_height_dip, cosine_bell_weight, dock_divider_offset_x,
    dock_divider_offset_x_scaled, dock_hide_opacity_for_progress, dock_icon_center_x,
    dock_slot_center_x, dock_slot_center_x_with_metrics, dock_tooltip_capsule_width_dip,
    dock_tooltip_text_style, dock_view, fisheye_displacement_kernel, fisheye_map_x,
    format_dock_badge_label, gaussian_magnification, measure_dock_tooltip_text_dip,
    solve_dock_fisheye_frame,
};
pub use i18n::{
    EN_US_STRINGS, I18nStrings, QuickSettingsMenuState, UiLocale, ZH_CN_STRINGS, ZH_HK_STRINGS,
    ZH_TW_STRINGS, build_apple_menu_items, build_apple_menu_items_with_search_hotkey,
    build_apps_launcher_dock_menu, build_dock_settings_menu, build_dock_settings_menu_full,
    build_downloads_stack_menu, build_settings_menu_items, build_trash_menu,
    build_window_menu_items, build_workspace_menu_items, format_localized_clock,
};
pub use menubar::{
    MENUBAR_HEIGHT_DIP, MENUBAR_SAFE_MARGIN_X_DIP, MENUBAR_TRAY_COLLAPSED_MAX,
    MENUBAR_VOLUME_SCROLL_STEP, clear_menubar_toggle_consumed,
    clear_menubar_trigger_rects_for_monitor, hit_test_menubar_trigger_dip,
    hit_test_menubar_trigger_dip_for_monitor, is_clock_hit_dip, is_menubar_toggle_consumed,
    menubar_trigger_rects_dip, menubar_trigger_rects_dip_for_monitor, menubar_view,
    set_primary_menubar_monitor_id,
};
pub use motion::{
    AnalyticSpring1D, CC_CIRCLE_PRESS_SCALE, FULLSCREEN_SLIDE_SETTLE_MS, GLASS_PRESS_CARD_SCALE,
    GLASS_PRESS_DOCK_ICON_SCALE, GLASS_PRESS_PILL_SCALE, GLASS_PRESS_ROW_SCALE,
    MENUBAR_INACTIVE_FOREGROUND_ALPHA, MENUBAR_POLARITY_TRANSITION_SECS, MENU_CONFIRM_FADEOUT_MS,
    MENU_CONFIRM_FLASH_OFF_MS, MENU_CONFIRM_FLASH_ON_MS, MENU_CONFIRM_TOTAL_MS,
    PANEL_POP_INITIAL_SCALE, POPOVER_CONTENT_OPEN_DELAY_SECS, POPOVER_DISMISS_CONTENT_LEAD_RATIO,
    POPOVER_MENU_CONTENT_OPEN_DELAY_SECS, REDUCE_MOTION_MAX_FADE_MS, SPRING_CC_CIRCLE_PRESS,
    SPRING_CC_FLOATING_SHEET, SPRING_DOCK_AUTOHIDE,
    SPRING_DOCK_ENTER, SPRING_DOCK_ENVELOPE, SPRING_DOCK_ENVELOPE_ENTER, SPRING_DOCK_ENVELOPE_EXIT,
    SPRING_DOCK_EXIT, SPRING_DOCK_MIGRATE_PRESENT,
    SPRING_DOCK_MIGRATE_RETRACT, SPRING_DOCK_REMOTE_HOVER_X, SPRING_DOCK_TOOLTIP_GLIDE,
    SPRING_DOCK_WAKE_FROM_INDICATOR,
    SPRING_FULLSCREEN_SLIDE, SPRING_HOME_INDICATOR_EMERGE,
    SPRING_GLASS_PRESS_DOWN, SPRING_GLASS_PRESS_RELEASE, SPRING_MENUBAR_FOCUS,
    SPRING_MENUBAR_POLARITY, SPRING_PANEL_POP, SPRING_POPOVER_CONTENT_FADE_IN,
    SPRING_TOAST_ENTER, SPRING_TOAST_EXIT, SPRING_TOAST_REFLOW, SPRING_TRAY_EXPAND,
    SPRING_TRAY_REORDER, SPRING_WIDGET_DOTS_REVEAL, SPRING_WIDGET_GRID_SNAP,
    SPRING_WIDGET_HOVER_SCALE, SPRING_WIDGET_MERGE_HALO, SPRING_WIDGET_STACK_FLIP,
    SPRING_WIDGET_VALUE_SMOOTH, SPRING_WINDOW_FAN_LIFT, SPRING_WINDOW_FAN_OPEN, ShellMotionProfile,
    TRANSITION_MENU_HOVER_SWITCH, TRANSITION_MENU_OPEN,
    glass_press_motion_pair, popover_content_open_anim, set_live_with_motion,
    set_live2_with_motion, spring_for_motion,
};
pub use motion_config::{
    BouncePolicy, MaximizedDockPolicy, MeasuredDefaults, MotionConfig, OfficialConstants,
    ShellMotionTunables, compute_window_resize_duration_ms,
    compute_window_resize_duration_ms_with_motion, should_trigger_informational_bounce,
};
pub use optical_lab::{
    AutoFlickSequence, ComponentTuningSpec, CrossSectionRay, CrossSectionTrace,
    DualSpringOscilloscope, LAB_LOUPE_CROP_PX, LAB_LOUPE_PX, LAB_STAGE_DIP, LabBackdropKind,
    LabParamId, LabRenderOutput, LabRenderRequest, LabSpecimenKind, LiquidGlassUniforms,
    OpticalSpring1D, OpticalTuning, OscilloscopeSample, PhysicsTuning, PopoverArrowAlign,
    PopoverArrowSide, RayConvergence, ShaderDebugView, SpecimenGeometryDip, SurfaceProfile,
    measure_air_identity_gpu_mae, popover_safe_arrow_offset, release_lab_gpu_resources,
    render_lab_stage_and_loupe, render_pure_backdrop_pixels, resolve_component_tuning,
    rubber_band_asymptotic, trace_cross_section_17_rays,
};
pub use popover::{
    ABOUT_PC_WIDTH_DIP, BATTERY_POPOVER_BAR_HEIGHT_DIP, BATTERY_POPOVER_HEIGHT_DIP,
    BATTERY_POPOVER_PAD_DIP, BATTERY_POPOVER_TILE_GAP_DIP, BATTERY_POPOVER_TILE_HEIGHT_DIP,
    BATTERY_POPOVER_TILE_RADIUS_DIP, BATTERY_POPOVER_WIDTH_DIP, CC_BENTO_ROW2_HEIGHT_DIP,
    CC_PAD_DIP, CONTROL_CENTER_TOTAL_HEIGHT_DIP,
    CONTROL_CENTER_WIDTH_DIP, DOWNLOADS_STACK_FOOTER_HEIGHT_DIP,
    DOWNLOADS_STACK_HEADER_HEIGHT_DIP, DOWNLOADS_STACK_MAX_ITEMS,
    DOWNLOADS_STACK_OPEN_FOLDER_PREFIX, DOWNLOADS_STACK_OPEN_ITEM_PREFIX,
    DOWNLOADS_STACK_POPOVER_WIDTH_DIP, DOWNLOADS_STACK_ROW_HEIGHT_DIP,
    NC_CARD_ATTRIBUTION_EXTRA_DIP, NC_CARD_GAP_DIP, NC_CARD_HEIGHT_DIP,
    NC_CARD_MORE_BADGE_EXTRA_DIP, NC_EMPTY_HEIGHT_DIP, NC_FOOTER_HEIGHT_DIP, NC_GROUP_GAP_DIP,
    NC_GROUP_HEADER_HEIGHT_DIP, NC_HEADER_HEIGHT_DIP, NC_MAX_LIST_HEIGHT_DIP, NC_MAX_VISIBLE_CARDS,
    NETWORK_POPOVER_HEIGHT_DIP, NETWORK_POPOVER_WIDTH_DIP, NOTIFICATION_CENTER_WIDTH_DIP,
    POPOVER_CORNER_RADIUS_DIP,
    POPOVER_MENU_CORNER_RADIUS_DIP, POPOVER_MENU_MAX_WIDTH_DIP, POPOVER_MENU_MIN_WIDTH_DIP,
    POPOVER_TOOLTIP_CORNER_RADIUS_DIP, VOLUME_HUD_CORNER_RADIUS_DIP, VOLUME_HUD_HEIGHT_DIP,
    VOLUME_HUD_ICON_BOX_RADIUS_DIP, VOLUME_HUD_ICON_SIZE_DIP, VOLUME_HUD_MARGIN_RIGHT_DIP,
    VOLUME_HUD_MARGIN_TOP_DIP, VOLUME_HUD_PAD_X_DIP, VOLUME_HUD_PAD_Y_DIP,
    VOLUME_HUD_TRACK_HEIGHT_DIP, VOLUME_HUD_TRACK_RADIUS_DIP, VOLUME_HUD_WIDTH_DIP,
    WINDOW_FAN_CARD_GAP_DIP, WINDOW_FAN_CARD_HEIGHT_DIP, WINDOW_FAN_CARD_MIN_WIDTH_DIP,
    WINDOW_FAN_CARD_PAD_DIP, WINDOW_FAN_CARD_RADIUS_DIP, WINDOW_FAN_CARD_WIDTH_DIP,
    WINDOW_FAN_CORNER_RADIUS_DIP, WINDOW_FAN_HEADER_GAP_DIP, WINDOW_FAN_HEADER_HEIGHT_DIP,
    WINDOW_FAN_MAX_CARDS, WINDOW_FAN_MAX_WIDTH_DIP, WINDOW_FAN_PADDING_DIP,
    WINDOW_FAN_SELECT_PREFIX, WINDOW_FAN_THUMB_HEIGHT_DIP, WINDOW_FAN_THUMB_RADIUS_DIP,
    WINDOW_FAN_TITLE_HEIGHT_DIP, AboutPcState, AudioOutputDeviceItem, BatteryPopoverState,
    BluetoothDeviceViewItem,
    ControlCenterHitZone, ControlCenterNetworkKind, ControlCenterSheetKind, ControlCenterState,
    DownloadsStackAction, DownloadsStackItem, ETHERNET_RJ45_ICON, EthernetAdapterViewItem,
    FanCardPose, MenuConfirmFlashPhase, MenuItemHit, MenuSubmenuLayoutDip, MenuSubmenuSide,
    NetworkMenuState,
    NetworkMenuTab, NotificationCenterState, NotificationGroup, NotificationItemView,
    POPOVER_SUBMENU_GAP_DIP, PopoverBoolCallback, PopoverBtToggleDeviceCallback, PopoverCallbacks,
    PopoverContent, PopoverLocaleCallback, PopoverMenuActionCallback, PopoverMenuItem,
    PopoverNotificationIdCallback, PopoverSheetChangedCallback, PopoverSimpleCallback,
    PopoverStageAnimModeCallback, PopoverStageSpringPresetCallback, PopoverStackEditorCallback,
    PopoverState, PopoverSubmenuChangedCallback, PopoverVolumeCallback,
    PopoverBlurStrengthCallback, PopoverGlassEffectStyleCallback,
    PopoverWindowAnimationStyleCallback,
    PopoverWidgetAddCallback, PopoverWidgetCategoryCallback, PopoverWidgetDevCallback,
    PopoverWidgetDragCallback, PopoverWidgetDragEvent, PopoverWidgetDragSource,
    PopoverWidgetNodeCallback, PopoverWidgetPreviewRequestCallback, PopoverWidgetSettingsCallback,
    PopoverWifiConnectPasswordCallback,
    PopoverWifiConnectSavedCallback, PopoverWiredToggleCallback, RgbaImage,
    STACK_EDITOR_HEIGHT_DIP, STACK_EDITOR_WIDTH_DIP, StackEditorAction, StackEditorEntryView,
    StackEditorState, StageManagerCcState, NC_ACCESSORY_STRIP_HEIGHT_DIP,
    WIDGET_GALLERY_HEIGHT_DIP, WIDGET_GALLERY_WIDTH_DIP, WIDGET_INSPECTOR_HEIGHT_DIP,
    WIDGET_INSPECTOR_WIDTH_DIP, WIDGET_SETTINGS_HEIGHT_DIP, WIDGET_SETTINGS_WIDTH_DIP,
    WIFI_BARS_1_ICON, WIFI_BARS_2_ICON, WIFI_BARS_3_ICON, WIFI_OFF_SLASH_ICON,
    WidgetDevInspectorState, WidgetGalleryActiveDrag, WidgetGalleryMode, WidgetGallerySizeFilter,
    WidgetGalleryState,
    WidgetInspectorTab, WidgetSettingsAction,
    WidgetSettingsCityItem, WidgetSettingsState, WifiNetworkViewItem, WindowFanArcLayout, WindowFanCard, WindowFanCardHit,
    WindowFanHoverCallback, WindowFanSelectAction, WindowFanSelectCallback, battery_wear_percent, build_volume_hud_tree,
    compute_battery_popover_height_dip, compute_max_submenu_width_dip,
    compute_menu_submenu_layout_dip, compute_notification_center_list_height_dip,
    compute_popover_size_dip, compute_window_fan_arc_layout, compute_window_fan_card_width_dip,
    control_center_sound_outputs_extra_height_dip, fan_card_angle_deg, format_bluetooth_subtitle,
    format_duration_for_locale, format_duration_localized, format_watts_mw, format_wifi_subtitle,
    format_wired_subtitle,
    group_notification_items, hit_test_arc_card, hit_test_menu_item_at,
    hit_test_menu_with_submenu_at, hit_test_window_fan_card_at, hover_card_at,
    parse_downloads_stack_action, parse_window_fan_action, point_in_pose,
    popover_corner_radius_dip, popover_poll, popover_view, pose_on_arc, stack_editor_size_dip,
    wifi_signal_icon_for_bars,
};
pub use spotlight::{
    SPOTLIGHT_CALC_ROW_HEIGHT_DIP, SPOTLIGHT_CORNER_RADIUS_DIP, SPOTLIGHT_LIST_PADDING_DIP,
    SPOTLIGHT_MAX_VISIBLE_RESULTS, SPOTLIGHT_RESULT_ROW_HEIGHT_DIP,
    SPOTLIGHT_RESULTS_ROW_GAP_DIP, SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP, SPOTLIGHT_TOP_RATIO,
    SPOTLIGHT_WIDTH_DIP, SpotlightCallbacks, SpotlightFocus, SpotlightResultItem,
    SpotlightSimpleCallback, SpotlightState, SpotlightStringCallback, SpotlightSyncQueryCallback,
    compute_spotlight_height_dip, spotlight_view,
};
pub use state::{
    AppClickCallback, AppSecondaryClickCallback, BLANK_FRAME_HASH,
    DOCK_BACKGROUND_RESIDENT_DOT_ALPHA, DockAnimationActiveCallback, DockBoundsCallback, DockBoundsDip, DockCallbacks, DockDragCaptureCallback, DockDragOutcome,
    DockDragPhase, DockDragState, DockFrameTickResult, DockItemState, DockPinDragInCallback,
    DockPinReorderCallback,
    DockPinUnpinCallback, DockState, DownloadsStackClickCallback, DownloadsStackViewState,
    MENUBAR_LIGHT_LUMA_HIGH, MENUBAR_LIGHT_LUMA_LOW, MenuActionCallback, MenuBarBackdropMode,
    MenuBarCallbacks, MenuBarNetworkIconState, MenuBarPopoverTrigger, MenuBarState,
    MenuBarTriggerAnchors, MenuBarTriggerKind, NetworkHoverCallback, PopoverTriggerCallback,
    RecycleBinClickCallback,
    RecycleBinViewState, ShellAction, TrayClickCallback, TrayClickEvent, TrayDragCaptureCallback,
    TrayExpandCallback, TrayHoverCallback, TrayIconViewItem, TrayPixelCache,
    TrayPointerMoveCallback, TrayRectCallback, TrayReorderCallback, TrayRuntimeKey,
    TraySlotCacheKey, TrayTooltipHardHideCallback, VolumeHudState, VolumeScrollCallback, dock_poll,
    build_straight_rgba_mip_payload, dock_poll_with_cursor, is_virtual_apps_launcher_id,
    load_straight_rgba,
    load_straight_rgba_synced, menubar_poll,
    next_dark_running_dots_for_luma, next_light_wallpaper_top_for_luma,
    pad_straight_rgba_to_square, resolve_menubar_network_icon,
};
pub use tokens::{
    CONCENTRIC_CORNER_SPECS, CONCENTRICITY_MAX_ERROR_DIP, MENUBAR_HOVER_ALPHA,
    MENUBAR_PRESS_ALPHA, MENUBAR_TRAY_CHEVRON_GAP_DIP, MENUBAR_TRAY_CHEVRON_W_DIP,
    MENUBAR_TRAY_DEFAULT_SPACING_DIP, MENUBAR_TRAY_DIVIDER_ALPHA, MENUBAR_TRAY_DIVIDER_H_DIP,
    MENUBAR_TRAY_DIVIDER_SIDE_MARGIN_DIP, MENUBAR_TRAY_DIVIDER_SLOT_SPAN_DIP,
    MENUBAR_TRAY_DIVIDER_W_DIP, MENUBAR_TRAY_DRAG_LIFT_SCALE, MENUBAR_TRAY_DRAG_SHADOW_ALPHA,
    MENUBAR_TRAY_DRAG_SHADOW_BLUR_DIP, MENUBAR_TRAY_DRAG_SHADOW_OFFSET_Y_DIP,
    MENUBAR_TRAY_DRAG_THRESHOLD_DIP, MENUBAR_TRAY_EMPTY_DROP_ZONE_ACTIVE_ALPHA,
    MENUBAR_TRAY_EMPTY_DROP_ZONE_ALPHA, MENUBAR_TRAY_EMPTY_DROP_ZONE_BORDER_ALPHA,
    MENUBAR_TRAY_EMPTY_DROP_ZONE_RADIUS_DIP, MENUBAR_TRAY_EMPTY_DROP_ZONE_W_DIP,
    MENUBAR_TRAY_HOVER_ALPHA, MENUBAR_TRAY_HOVER_BORDER_ALPHA, MENUBAR_TRAY_ITEM_GAP_DIP,
    MENUBAR_TRAY_ITEM_H_DIP, MENUBAR_TRAY_ITEM_W_DIP, MENUBAR_TRAY_MAX_SPACING_DIP,
    MENUBAR_TRAY_MIN_SPACING_DIP, MENUBAR_TRAY_PRESS_ALPHA, MENUBAR_TRAY_PRESS_BORDER_ALPHA, MENUBAR_TRAY_TOOLTIP_DWELL_S,
    MENUBAR_TRAY_TOOLTIP_KNOWN_FLYOUT_S, MENUBAR_TRAY_TOOLTIP_SWITCH_S,
    PANEL_CONTACT_SHADOW_ALPHA, PANEL_CONTACT_SHADOW_BLUR_DIP, PANEL_CONTACT_SHADOW_OFFSET_Y_DIP,
    PANEL_SHADOW_ALPHA, PANEL_SHADOW_BLUR_DIP, PANEL_SHADOW_OFFSET_Y_DIP,
    POPOVER_CONTACT_SHADOW_ALPHA, POPOVER_CONTACT_SHADOW_BLUR_DIP,
    POPOVER_CONTACT_SHADOW_OFFSET_Y_DIP, POPOVER_INNER_BEZEL_BOTTOM_ALPHA,
    POPOVER_INNER_BEZEL_TOP_ALPHA, POPOVER_OUTLINE_ALPHA, POPOVER_SHADOW_ALPHA,
    POPOVER_SHADOW_BLUR_DIP, POPOVER_SHADOW_MARGIN_DIP, POPOVER_SHADOW_OFFSET_Y_DIP,
    POPOVER_SOFT_CLIP_BOTTOM_DIP, POPOVER_SOFT_CLIP_EDGE_DIP, SQUIRCLE_EXPONENT,
    TOAST_BANNER_CLOSE_BUTTON_OFFSET_DIP, TOAST_BANNER_CLOSE_BUTTON_SIZE_DIP,
    TOAST_BANNER_CONTENT_GAP_DIP, TOAST_BANNER_CORNER_RADIUS_DIP, TOAST_BANNER_DEFAULT_HEIGHT_DIP,
    TOAST_BANNER_DEFAULT_LIFETIME_SECS, TOAST_BANNER_DEFAULT_MAX_ACTIVE,
    TOAST_BANNER_ICON_RADIUS_DIP, TOAST_BANNER_ICON_SIZE_DIP, TOAST_BANNER_MARGIN_RIGHT_DIP,
    TOAST_BANNER_MIN_HEIGHT_DIP, TOAST_BANNER_PAD_BOTTOM_DIP, TOAST_BANNER_PAD_LEFT_DIP,
    TOAST_BANNER_PAD_RIGHT_DIP, TOAST_BANNER_PAD_TOP_DIP, TOAST_BANNER_SLIDE_X_DIP,
    TOAST_BANNER_STACK_GAP_DIP, TOAST_BANNER_TOP_GAP_DIP, TOAST_BANNER_WIDTH_DIP,
    HOME_INDICATOR_ACTIVE_OPACITY, HOME_INDICATOR_BOTTOM_GAP_DIP,
    HOME_INDICATOR_DOCK_RETRACT_EMERGE_PROGRESS, HOME_INDICATOR_EMERGE_OFFSET_Y_DIP,
    HOME_INDICATOR_EMERGE_START_WIDTH_DIP, HOME_INDICATOR_FULLSCREEN_IDLE_OPACITY,
    HOME_INDICATOR_HEIGHT_DIP, HOME_INDICATOR_HIT_HEIGHT_DIP, HOME_INDICATOR_HIT_WIDTH_DIP,
    HOME_INDICATOR_IDLE_DELAY_SECS, HOME_INDICATOR_IDLE_FADE_SECS, HOME_INDICATOR_IDLE_OPACITY,
    HOME_INDICATOR_IMMERSIVE_FADE_SECS, HOME_INDICATOR_RADIUS_DIP, HOME_INDICATOR_SHADOW_BLUR_DIP,
    HOME_INDICATOR_STROKE_WIDTH_DIP, HOME_INDICATOR_WAKE_EXPAND_WIDTH_DIP,
    HOME_INDICATOR_WAKE_FADE_SECS, HOME_INDICATOR_WIDTH_DIP, HOME_INDICATOR_WINDOW_HEIGHT_DIP,
    HOME_INDICATOR_WINDOW_WIDTH_DIP, SETTINGS_CARD_CORNER_RADIUS_DIP, SETTINGS_SIDEBAR_WIDTH_DIP,
    SETTINGS_TITLEBAR_HEIGHT_DIP, SETTINGS_WINDOW_CORNER_RADIUS_DIP, SETTINGS_WINDOW_HEIGHT_DIP,
    SETTINGS_WINDOW_WIDTH_DIP,
};
pub use settings_window::{
    SettingsTab, SettingsWindowCallbacks, SettingsWindowState, settings_window_view,
};
pub use colors::{
    FloatingElevation, GlassMaterialVariant, adaptive_running_dot_color, apply_bento_card_border,
    apply_dock_liquid_glass_rim_with_accessibility, apply_floating_elevation_shadow,
    apply_glass_surface, apply_glass_surface_for_style, apply_popover_dual_hairline_bezel,
    apply_popover_dual_hairline_bezel_with_accessibility, apply_unified_glass_surface,
    cc_pill_press_energize_fill, glass_surface_gradient, glass_surface_gradient_for_style,
    lerp_color, menubar_active_pill_border, menubar_hairline_accessible,
    menubar_press_energize_fill, menubar_tahoe_scrim_gradient, menubar_tahoe_scrim_gradient_blended,
    menubar_tray_hover_border, menubar_tray_hover_fill, menubar_tray_press_border,
    menubar_tray_press_fill, popover_card_press_energize_border, popover_card_press_energize_fill,
    toast_banner_body_hover_fill, toast_banner_close_pill_border, toast_banner_close_pill_fill,
    toast_banner_close_pill_hover_fill, unified_liquid_glass_spec, warning_amber_for,
    home_indicator_core_fill, home_indicator_drop_shadow, home_indicator_outer_stroke,
    home_indicator_preview_dark_bg, home_indicator_preview_white_bg,
};
pub use home_indicator::{
    HomeIndicatorPhase, HomeIndicatorState, HomeIndicatorTickResult, home_indicator_poll,
    home_indicator_view,
};
pub use stage_manager::{
    BADGE_ICON_WGSL, CARD_3D_WGSL, GroupPose3D, MonitorStageLayoutHint, MonitorWorkspace,
    PhysicalFlightFrame, Rect2D, STAGE_BADGE_QUAD_PAD_RATIO, STAGE_BADGE_SHADOW_MARGIN_DIP,
    STAGE_CARD_CORNER_RADIUS_DESK_DIP, STAGE_CARD_CORNER_RADIUS_SIDE_DIP,
    STAGE_CARD_SHADOW_MARGIN_DIP, STAGE_DESKTOP_REVEAL_MAX_MOVE_PX, STAGE_DOCK_SNAP_BAND_DIP,
    STAGE_DRAG_OUT_MERGE_DIP, STAGE_FAN_BASE_CENTER_INSET_DIP, STAGE_FAN_CARD_BASE_H_DIP,
    STAGE_FAN_CARD_BASE_W_DIP, STAGE_FAN_EDGE_PIVOT_INSET_DIP, STAGE_FLIGHT_LANDING_GUARD_MS,
    STAGE_FLIGHT_PIXEL_SNAP_TC, STAGE_FLIGHT_PIXEL_SNAP_VEL_EPS, STAGE_FLIGHT_START_GUARD_MS,
    STAGE_GROUP_MAX_VISIBLE_BADGES,
    STAGE_GROUP_MAX_VISIBLE_CARDS, STAGE_HOVER_HYSTERESIS_PAD_DIP, STAGE_MODE_B_MIN_CARD_H_DIP,
    STAGE_MODE_B_MIN_CARD_W_DIP, STAGE_MODE_B_THRESHOLD_DIP, STAGE_PERSPECTIVE_D_DIP,
    STAGE_PIVOT_INSET_DIP, STAGE_SELF_MUTATION_GUARD_MS, STAGE_SIDEBAR_DRAG_MAGNET_Y_DIP,
    STAGE_SIDEBAR_DRAG_TO_DESKTOP_DIST_DIP, STAGE_SIDEBAR_GAP_DIVIDER_W_DIP,
    STAGE_SIDEBAR_MAX_VISIBLE_GROUPS, STAGE_SIDEBAR_OCCLUSION_BAND_DIP,
    STAGE_SIDEBAR_SLOT_PITCH_DIP, STAGE_SIDEBAR_WAKE_STRIP_HEIGHT_DIP,
    STAGE_SIDEBAR_WAKE_STRIP_WIDTH_DIP, STAGE_SIDEBAR_WINDOW_WIDTH_DIP, STAGE_SLOT_GAP_DIP,
    STAGE_SLOT_HEIGHT_DIP, STAGE_SLOT_INNER_H_DIP, STAGE_SLOT_INNER_W_DIP,
    STAGE_SLOT_OUTER_MARGIN_DIP, STAGE_SLOT_WIDTH_DIP, STAGE_SPRING_TARGET_DEADZONE_PX,
    SidebarEdge, SidebarWindowBoundsDip, SidebarWindowMode, Spring1D, StageAnimMode,
    StageBadgeInput, StageBadgeLayout, StageCardInput, StageCardLayout, StageEffect,
    StageFanCardInput, StageFanCardSolved, StageFanGroupParams, StageFanGroupSolved,
    StageFanHitSlotPx, StageFanIconSolved, StageFanWindowHitPx, StageGroup, StageId,
    StageManagerConfig, StageManagerEngine, StageMoveContext, StagePreviewConfig,
    StageSpringPreset, StageStackMode, StageWindowRecord, WindowFlightEndpoints,
    WindowFlightSample, adaptive_sidebar_slot_height_dip, build_group_projection_matrix_col_major,
    compute_expanded_sidebar_width_dip, compute_group_badges_layout,
    compute_group_badges_layout_with_card, compute_group_cards_layout, compute_group_pivot,
    compute_group_pose, compute_physical_swapchain_size, compute_sidebar_local_slot_rects,
    compute_sidebar_slot_rects, compute_sidebar_window_bounds_dip, evaluate_flight_frame,
    evaluate_flight_frame_physical, evaluate_flight_frame_physical_with_arc_amp,
    evaluate_flight_frame_physical_with_motion, evaluate_flight_frame_with_arc_amp,
    hit_test_sidebar_fan_px, hit_test_sidebar_slot,
    hit_test_sidebar_slot_px, mul_mat4_col_major, project_explicit_3d_vertex,
    project_local_vertex_to_clip, render_stage_manager_5groups_preview_rgba,
    render_stage_manager_fan_preview_rgba, render_stage_manager_flight_sharpness_rgba,
    render_stage_manager_preview_rgba, sidebar_base_center_x_dip, sidebar_edge_pivot_x_dip,
    sidebar_slot_gap_dip, solve_stage_fan_group, transpose_4x4,
};
pub use toast_banner::{
    QUNS_PRESENTATION_MODE_RAW, QUNS_RUNNING_D3D_FULL_SCREEN_RAW, ToastBannerCallbacks,
    ToastBannerIdCallback, ToastBannerInput, ToastBannerItem, ToastBannerRectsCallback,
    ToastBannerSlot, ToastBannerState, ToastBannerTickResult, ToastBannerVisibilityCallback,
    ToastPresentationDecision, ToastPresentationPolicy, ToastPushOutcome, ToastSuppressionReason,
    clamp_toast_body_text, estimate_toast_card_height_dip, is_quns_fullscreen_or_presentation,
    should_show_banner, toast_banner_poll, toast_banner_view,
};
pub use tray_strip::{
    PendingTrayPress, TrayDragPhase, TrayDragPreviewLayout, TrayDragSession, TrayPointerUpOutcome,
    TrayReorderCommit, TrayStripGeometry, TrayTooltipCommand, TrayTooltipFsm, TrayZone,
    build_tray_reorder_commit, compute_dual_zone_tray_geometry, compute_dual_zone_tray_geometry_ex,
    compute_dual_zone_tray_geometry_ex_with_gap, compute_dual_zone_tray_geometry_with_gap,
    compute_tray_drag_preview_layout, compute_tray_drag_preview_layout_with_gap,
    compute_tray_drag_target, compute_tray_drag_target_with_gap, compute_tray_strip_geometry,
    should_activate_tray_drag,
};

/// Shared offscreen `wgpu::Instance` for standalone WGSL readback pipelines decoupled from `rune-gpu`.
pub(crate) fn shared_wgpu_instance() -> &'static wgpu::Instance {
    static INSTANCE: std::sync::OnceLock<wgpu::Instance> = std::sync::OnceLock::new();
    INSTANCE.get_or_init(|| {
        let backends = if cfg!(target_os = "windows") {
            wgpu::Backends::DX12
        } else {
            wgpu::Backends::PRIMARY
        };
        wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        })
    })
}

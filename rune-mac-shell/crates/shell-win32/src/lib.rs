//! `shell-win32`: Win32 Shell integration, Explorer safety guard, Top MenuBar AppBar,
//! live taskbar window tracking, persistent Dock pins & Recycle Bin, live System Tray
//! streaming & click forwarding, interactive system/window/audio/WinRT media controls,
//! Spotlight indexer & calculator, and High-DPI 256px icon extraction for `rune-mac-shell`.
#![cfg_attr(not(test), warn(clippy::too_many_lines))]

pub mod appbar;
pub mod badges;
pub mod controls;
pub mod crash_report;
pub mod dock_click;
pub mod dock_store;
pub mod dpi;
pub mod drop_target;
pub mod explorer_guard;
pub mod folder_stack;
pub mod genie_fsm;
pub mod genie_guards;
pub mod genie_hook;
pub mod icon_cache;
pub mod icons;
pub mod indexer;
pub mod interaction;
pub mod live_peek;
pub mod logger;
pub mod monitor_topology;
pub mod photo_loader;
pub mod process_monitor;
pub mod raii;
pub mod tray;
pub mod tray_popup_detector;
pub mod window_tracker;

use std::fmt;

pub use appbar::{
    AppBarRect, DEFAULT_MENUBAR_HEIGHT_DIP, PreExistingStartupAlignAction,
    PreExistingZoomedCandidate, SetupMonitorWorkAreasReport, WM_MENUBAR_APPBAR_CALLBACK,
    WORKAREA_CONTEST_BACKOFF_MS, WORKAREA_CONTEST_WINDOW_MS, WORKAREA_MAX_REPAIRS_PER_WINDOW,
    WorkAreaDriftCircuitBreaker, WorkAreaDriftStatus, WorkAreaReservationPolicy,
    ZoomedPlacementOnceGuard, apply_abm_query_and_setpos_with,
    compute_desired_workarea_for_monitor, compute_effective_workarea_for_monitor,
    compute_menubar_height_px_for_scale, compute_monitor_workarea_rect,
    compute_preexisting_startup_align_action, compute_primary_workarea_rect,
    compute_top_appbar_rect, evaluate_workarea_drift_pure, install_menubar_appbar_subclass,
    is_active_workarea_drifted_fast, is_appbar_monitor_fullscreen,
    is_menubar_workarea_established, is_preexisting_floating_overlap_candidate,
    is_preexisting_zoomed_true_fullscreen_after_workarea_setup, needs_primary_abm_reregister,
    realign_preexisting_zoomed_window_once_with, reconcile_active_workareas_if_drifted,
    schedule_debounced_workarea_drift_check, set_appbar_fullscreen_monitors,
    set_menubar_workarea_established, setup_monitor_workareas_once,
    setup_monitor_workareas_once_with_policy, should_enforce_policy_workarea,
    should_run_startup_align_for_monitor, should_skip_drift_reconcile_for_fullscreen,
    should_use_primary_abm_appbar, unregister_primary_menubar_appbar,
};
pub use badges::{
    ActionCenterToast, ActionCenterToastDetail, BadgeSeenStore, ToastXmlMetadata,
    compute_unread_badge_count, current_windows_filetime, filetime_to_unix_secs,
    friendly_app_name_from_primary_id, parse_toast_xml_metadata, parse_toast_xml_texts,
    parse_unread_count_from_title, query_action_center_toast_details, query_action_center_toasts,
    resolve_toast_icon_uri,
};
pub use controls::{
    AboutPcInfo, LaunchResult, MediaStatus, TileMode, WifiStatus, WindowAction,
    allow_set_foreground_window_any, allow_set_foreground_window_pid, are_desktop_icons_visible,
    center_window_75_percent, close_window, compute_tiled_rect, current_os_version,
    execute_window_action, focus_specific_hwnd, force_quit_window_process, get_about_pc_summary,
    has_file_association, is_window_minimized, is_window_topmost, lock_workstation,
    maximize_window, minimize_window, open_computer_management, open_device_manager,
    open_disk_management, open_event_viewer, open_file_explorer, open_installed_apps,
    open_network_adapters_cpl, open_network_connections, open_path_safely,
    open_path_safely_with_result, open_power_options, open_run_dialog, open_settings_uri,
    open_system_about_settings, open_system_information, open_system_settings, open_task_manager,
    open_terminal, open_windows_search, query_is_remote_rdp_session, query_system_min_animate,
    query_system_reduce_motion, query_system_reduce_transparency,
    query_system_window_animations_disabled, query_wifi_status,
    read_apps_use_light_theme, read_enable_transparency, read_system_uses_light_theme,
    resolve_reduce_transparency, resolve_system_window_animations_disabled,
    resolve_terminal_executable, resolve_terminal_executable_with, restart_system,
    reveal_in_explorer, set_desktop_icons_visible, shell_execute_with_result, shutdown_system,
    sign_out_user, sleep_system, tile_window_left_half, tile_window_right_half,
    toggle_show_desktop, toggle_window_topmost,
};
pub use dock_click::{
    AtomicRestoreOps, AtomicRestoreOutcome, DockClickAction, DockClickInput, DockClickOutcome,
    DockModifiers, DockWindowInfo, OtherAppWindows, RestoreFallbackReason, Win32AtomicRestoreOps,
    Win32WindowActionOps, WindowActionOps, all_hidden_app_hwnds, clear_app_hidden_hwnds,
    collect_dock_windows_for_app, decide_dock_click, execute_atomic_restore_via_window_ops,
    execute_dock_click, format_launch_file_arguments, hidden_app_hwnds, is_hwnd_app_hidden,
    launch_reopen_fallback, minimize_foreground_app_windows, open_files_with_app,
    order_minimize_hwnds_secondary_first, prune_dead_app_hidden_hwnds, record_app_hidden_hwnds,
    restore_all_app_hidden_windows, restore_minimized_window_atomic,
    restore_minimized_window_atomic_with, restore_or_reopen_hwnd, try_activate_restored_hwnd,
};
pub use crash_report::{
    crash_log_path, install_unhandled_exception_filter, record_panic_to_crash_log,
    write_crash_report, write_crash_report_to,
};
pub use dock_store::{
    APPS_LAUNCHER_APP_ID, AppsRecentRecord, AppsRecentStore, AsyncRecycleBinWatcher,
    DEFAULT_DOCK_ICON_SIZE_DIP, DEFAULT_DOCK_MAGNIFY_PERCENT, DEFAULT_GAME_MODE,
    DEFAULT_GLASS_BLUR_STRENGTH, DEFAULT_GLASS_REFRACTION_STRENGTH, DEFAULT_LAUNCHPAD_COLUMNS,
    DEFAULT_LAUNCHPAD_FULLSCREEN, DEFAULT_LAUNCHPAD_ROWS, DEFAULT_MENUBAR_FROSTED_BAR,
    DEFAULT_MENUBAR_TRAY_HOVER_BG, DEFAULT_MENUBAR_TRAY_SPACING_DIP, DEFAULT_RESERVE_DOCK_WORKAREA,
    DEFAULT_RESERVE_MENUBAR_WORKAREA, GlassEffectStyle, IconOverrideStore,
    MAX_APPS_LAUNCHER_RECENTS, MAX_DOCK_ICON_SIZE_DIP, MAX_DOCK_MAGNIFY_PERCENT,
    MAX_GLASS_BLUR_STRENGTH, MAX_GLASS_REFRACTION_STRENGTH, MAX_LAUNCHPAD_COLUMNS,
    MAX_LAUNCHPAD_ROWS, MAX_MENUBAR_TRAY_SPACING_DIP, MAX_RECENT_APPS, MIN_DOCK_ICON_SIZE_DIP,
    MIN_DOCK_MAGNIFY_PERCENT, MIN_GLASS_BLUR_STRENGTH, MIN_GLASS_REFRACTION_STRENGTH,
    MIN_LAUNCHPAD_COLUMNS, MIN_LAUNCHPAD_ROWS, MIN_MENUBAR_TRAY_SPACING_DIP, PinStore,
    RECENT_STORE_SAVE_DEBOUNCE_MS, RecentAppRecord, RecentAppStore, RecycleBinStatus,
    SHELL_SETTINGS_SCHEMA_VERSION, ShellSettings, ShellSettingsStore, WindowAnimationStyle,
    atomic_write_bytes_file, atomic_write_text_file, decode_apps_recent_json,
    decode_icon_overrides_json, decode_pins_json, decode_recents_json,
    decode_settings_json, empty_recycle_bin, encode_apps_recent_json, encode_icon_overrides_json,
    encode_pins_json, encode_recents_json, encode_settings_json, extract_recycle_bin_icon,
    initial_recycle_bin_status, open_recycle_bin, query_recycle_bin, query_recycle_bin_async,
    query_recycle_bin_channel,
};
pub use folder_stack::{
    DEFAULT_FOLDER_STACK_LIMIT, FolderStackEntry, list_recent_folder_items,
    resolve_downloads_folder,
};
pub use dpi::{
    DisplayDescriptor, LogicalDip, MonitorMetrics, PhysicalPx, enable_per_monitor_dpi_v2,
    enumerate_all_monitor_metrics, query_monitor_metrics_for_hwnd, query_primary_monitor_metrics,
};
pub use drop_target::{
    DropTargetEvent, DropTargetHandler, DropZoneEffect, OleDropTargetGuard, OleThreadGuard,
    format_double_null_file_list, open_files_with_target, recycle_files,
};
pub use explorer_guard::{
    DesktopRestoreReport, ESCAPE_HOTKEY_ID, ESCAPE_HOTKEY_VK, EscapeHotkeyListener, ExplorerGuard,
    ExplorerGuardOptions, GlobalHotkeyListener, HotkeySpec, InstanceReplaceListener,
    InstanceStartupLock, SPOTLIGHT_DEFAULT_VK, SPOTLIGHT_HOTKEY_ID, capture_desktop_wallpaper_bgra,
    capture_original_workarea_once, compute_bgra_mean_luma, compute_zoomed_window_pos_rect,
    effective_zoomed_visible_rect, emergency_restore_all, find_all_tray_hwnds,
    find_desktop_listview_hwnd, find_explorer_primary_tray_hwnd,
    is_previous_shell_instance_active, is_workarea_update_in_progress,
    is_zoomed_window_intruding_reserved_workarea,
    is_zoomed_window_intruding_reserved_workarea_with_raw,
    parse_hotkey_spec, query_all_monitor_workareas, query_monitor_workarea,
    query_primary_workarea, realign_intruding_maximized_windows_on_monitor,
    refresh_maximized_windows, refresh_maximized_windows_on_monitor, register_appbar_hwnd,
    register_escape_hotkey,
    register_extra_emergency_restore_hook, restore_desktop_environment_now, restore_original_tray_state, restore_original_workarea,
    sanitize_captured_monitor_workarea, shell_owner_pid, signal_previous_shell_instance,
    trim_process_working_set, unregister_appbar_hwnd, unregister_escape_hotkey,
};
pub use genie_guards::{
    ActiveLayeredCloak, CLOAK_LAYERED_ALPHA, DEFAULT_MIN_ANIMATE_RESTORE_DELAY, LWA_ALPHA_FLAG,
    LWA_COLORKEY_FLAG, LayeredCloakLedger, LayeredRestoreGuard, LayeredRestoreToken,
    LayeredWindowOps, MinAnimateGuard, MinAnimateOps, MinAnimateState, MinAnimateSuppressor,
    SavedLayeredAttributes, WS_EX_LAYERED_BIT, Win32LayeredWindowOps, Win32MinAnimateOps,
    emergency_restore_all_layered_cloaks, emergency_restore_min_animate,
    is_min_animate_currently_suppressed, try_cloak_via_layered_alpha,
    try_cloak_via_layered_alpha_with_ops,
};
pub use genie_fsm::{
    DOCK_CLICK_BOUNCE_FILTER_MS, FocusIntentClock, GENIE_MINIMIZE_BEZIER, GENIE_RESTORE_BEZIER,
    GENIE_RESTORE_COMMIT_U, GENIE_REVERSAL_MIN_SETTLE_MS, GENIE_SETTLE_EPS_U, GENIE_SETTLE_EPS_V,
    GENIE_SETTLE_TAU_99, GENIE_U_MINIMIZED, GENIE_U_RESTORED, GenieClickBounceFilter,
    GenieClickIntent, GenieCloakPath, GenieDeferredCommand, GenieFlip, GenieHandoffFlags,
    GenieHandoffPlanner, GeniePhase, GenieRegistry, GenieTarget, GenieTick, GenieWin32Command,
    GenieWindowFsm, SC_RESTORE_PRINTWINDOW_LOCKOUT_MS, SNAPSHOT_DEAD_RATIO_PCT,
    SNAPSHOT_MIN_FRAME_PX, SNAPSHOT_PROBE_GRID, SNAPSHOT_STUB_EXCLUDE_H_PX,
    SNAPSHOT_STUB_EXCLUDE_W_PX, SnapshotVerdict, WindowSnapshotProbe, critically_damped_step,
    current_focus_intent_gen, evaluate_pre_minimize_snapshot, evaluate_window_snapshot,
    genie_cubic_bezier_eval,
    genie_forward_curve, genie_reversal_omega, genie_reversal_settle_duration,
    global_focus_intent_clock, global_genie_click_bounce_filter_accept, global_genie_registry,
    is_focus_intent_current, is_valid_window_snapshot, is_valid_window_snapshot_with,
    next_focus_intent_gen, probe_window_for_snapshot, resolve_dock_click_genie_intent,
    resolve_dock_click_genie_intent_with_clock, window_snapshot_body_is_dead,
    window_snapshot_dead_sample_counts,
};
pub use genie_hook::{
    GenieMinimizeHook, GenieMinimizeTrigger, GenieRawMouseFeed, GenieSnapshotCache,
    LowLevelMouseHook, WindowBgraSnapshot, bgra_to_rgba_bytes, capture_window_bgra,
    capture_window_rgba_thumbnail, downscale_bgra_to_rgba_thumbnail, is_live_window,
    query_resting_normal_rect_px, query_window_normal_rect_px, query_window_restore_rect,
    restore_system_minimize_animation, rgba_to_bgra_opaque, suppress_system_minimize_animation,
};
pub use icon_cache::{
    AsyncDockIconLoader, DiskIconCache, DockIconLookup, DockIconReady, DockIconReadyKind,
    ICON_CACHE_HEADER_BYTES, ICON_CACHE_MAGIC, ICON_CACHE_VERSION, IconCacheKey,
};
pub use icons::{
    AppExecLinkTarget, DEFAULT_ICON_SIZE, DEFAULT_PLACEHOLDER_ICON_SIZE, DOCK_ICON_SIZE, IconCache,
    IconRgba, NormalizedIconBatchOutput, RawIconBatchItem, SPOTLIGHT_ICON_SIZE, SQUIRCLE_EXPONENT,
    StraightIconRgba, WM_GETICON_TIMEOUT_MS, apply_squircle_tile, apply_squircle_tile_bleed,
    bgra_to_premultiplied_rgba, build_apps_launcher_icon, build_apps_launcher_icon_bleed,
    build_default_placeholder_folder_icon, build_default_placeholder_icon, build_icon_mipmap_chain,
    decode_dual_bg_premultiplied_rgba, default_placeholder_app_icon,
    default_placeholder_app_icon_straight, default_placeholder_folder_icon_straight,
    default_placeholder_recycle_bin_icon_straight, downscale_2x2_box_rgba,
    downscale_icon_rgba_fast, extract_icon_for_app, extract_icon_for_shortcut,
    extract_icon_from_apps_folder, extract_icon_from_hwnd, extract_icon_from_path,
    extract_uwp_unplated_icon, fit_custom_icon, load_custom_icon_from_path,
    normalize_icons_batch_parallel, normalize_shell_parsing_path, parse_app_exec_link_buffer,
    pick_icon_file, resolve_app_exec_alias, select_best_mrt_logo_candidate,
};
pub use indexer::{
    AppCategory, CMD_EMPTY_RECYCLE_BIN, CMD_LOCK_SCREEN, CMD_QUIT_SHELL, CMD_SLEEP,
    CMD_SYSTEM_SETTINGS, CMD_TASK_MANAGER, CMD_TOGGLE_DOCK_AUTOHIDE, CMD_TOGGLE_LANGUAGE,
    DEFAULT_SPOTLIGHT_SCAN_DELAY_MS, SpotlightEntry, SpotlightIndexer, SpotlightItemKind,
    builtin_commands, builtin_commands_for_locale, builtin_commands_localized,
    classify_app_category, clipboard_sequence_number, copy_text_to_clipboard,
    try_read_clipboard_text_preview,
    evaluate_calculator, extract_pinyin_initials, filter_and_rank_apps, fuzzy_score,
    score_builtin_command_query,
};
pub use interaction::{
    DEFAULT_DOCK_AUTOHIDE_DELAY_MS, DOCK_FISHEYE_HEADROOM_DIP, DOCK_LONG_PRESS_DRAG_TOLERANCE_DIP,
    DOCK_LONG_PRESS_MS, DOCK_PEEK_STRIP_DIP, DockAutoHideDecision, DockAutoHideInput,
    DockAutoHideMachine, DockLongPressTracker, DragTarget, EdgeSummonChannel, EdgeSummonConfig,
    EdgeSummonGate, EdgeSummonInput, EdgeSummonResult, EdgeSummonScenario,
    FULLSCREEN_SLIDE_SETTLE_MS, FullscreenOverlayPeek, FullscreenOverlayPeekDecision,
    FullscreenOverlayPeekInput, FullscreenTransitionEvent, FullscreenTransitionMachine,
    GameModeLockState, HOME_INDICATOR_DOCK_HIDE_DELAY_MS,
    HOME_INDICATOR_FAST_FLING_VY_DIP_PER_SEC,
    HOME_INDICATOR_KEEP_OPEN_MARGIN_DIP, HOME_INDICATOR_SEAM_RECHECK_MS,
    HOVER_SWITCH_CLICK_GRACE_MS, HomeIndicatorMonitorGeometry, HomeIndicatorMoveInput,
    HomeIndicatorWakeDecision, HomeIndicatorWakeMachine, MENU_CLICK_VS_DRAG_THRESHOLD_MS,
    MENU_PEEK_STRIP_DIP, MenuBarGestureAction, MenuBarGestureEvent, MenuBarGestureFsm,
    MenuBarGestureState, MenuSessionAction, MenuSessionEvent, MenuSessionFsm, MenuSessionState,
    MenuSessionTrigger, PEEK_HIDE_DELAY_MS, PEEK_KEEP_OPEN_BUFFER_DIP, PEEK_WAKE_DWELL_MS,
    PEEK_WAKE_STRIP_DIP, PopoverReleaseHit, PopoverToggleDecision, SUB_OVERLAY_RELEASE_GRACE_MS,
    SubOverlayHoldLock, compute_expanded_dock_keep_open_rect_px,
    compute_expanded_dock_keep_open_rect_px_with_margin, compute_home_indicator_geometry,
    decide_toggle_transition, is_cursor_at_bottom_wake_edge, is_cursor_at_top_wake_edge,
};
pub use live_peek::{
    DWM_LIVE_PREVIEW_ORDINAL, DWM_LIVE_PREVIEW_PEEK_TYPE_WINDOW, LivePeekOps, LivePeekSession,
    LivePeekTransition, Win32LivePeekOps, activate_live_window_peek, active_live_peek_hwnd,
    deactivate_live_window_peek, emergency_deactivate_live_peek,
    is_temporary_peek_wake_or_reminimizing,
};
pub use logger::{
    diagnostic_bundle_path, dropped_log_count, flush_shell_logger, init_shell_logger,
    init_shell_logger_with_level, is_debug_log_enabled, log_error, log_event, log_file_path,
    log_info, log_warn, previous_log_file_path, recent_flight_recorder_lines,
};
pub use monitor_topology::{
    DockEdge, DockMigrationAction, DockMigrationConfig, DockMigrationController,
    DockMigrationInput, DockMigrationPhase, MonitorTopology,
};
pub use photo_loader::{
    DecodedPhotoRgba, PhotoFileEntry, decode_photo_file_rgba, known_user_dir,
    list_photos_in_folder, pick_folder_dialog,
};
pub use process_monitor::{
    MAX_PIDS_PER_SHARD, ProcessExitCallback, ProcessExitMonitor, is_process_alive,
};
pub use raii::{
    DirChangeWatcher, OwnedCoTaskMemPtr, OwnedCoTaskMemPwstr, OwnedCompatDc, OwnedHBitmap,
    OwnedHGlobal, OwnedHIcon, OwnedHandle, OwnedIconInfo, OwnedLibrary, OwnedLocalPwstr, OwnedPidl,
    OwnedScreenDc, OwnedStgMedium, OwnedWlanHandle, ProcessResourceSnapshot, RemoteAllocGuard,
    SelectedGdiObject, WlanMemoryGuard, WtsProcessEntry, apply_window_rect_region,
    enumerate_wts_processes, get_gui_resource_counts, get_process_handle_count,
    get_process_memory_bytes, get_process_resource_snapshot, is_current_process_elevated,
    is_window_uipi_elevated,
};
pub use tray::{
    AWT_TRAY_CALLBACK_MSG, BLANK_FRAME_HASH, CHROMIUM_TRAY_CALLBACK_MSG, CLSID_TRAY_NOTIFY,
    ELECTRON_TRAY_CALLBACK_MSG, IID_INOTIFICATION_CB, IID_ITRAY_NOTIFY_LEGACY,
    IID_ITRAY_NOTIFY_WIN8PLUS, MergedToolbarTrayItem, NIN_POPUPCLOSE, NIN_POPUPOPEN,
    NIS_HIDDEN_FLAG, NOTIFYICON_VERSION_3, NisRowDiag, NisScanDiag, NotifyItem,
    QT_TRAY_CALLBACK_MSG, RawToolbarSlotSample, SCITER_TRAY_CALLBACK_MSG, ShellTrayBalloonEvent,
    TAO_TRAY_CALLBACK_MSG, TBSTATE_HIDDEN_FLAG, TRAY_BLINK_IDLE_CLEAR_MS, TRAY_BLINK_RECHECK_MS,
    TRAY_BLINK_WINDOW_MS, TRAY_CLASS_IDENTITY_PREFIX, TRAY_GHOST_HOLD_MS,
    TRAY_ICON_VISIBLE_ALPHA_THRESHOLD, TRAY_POLL_INTERVAL_MS, TapClientStatus,
    ToolbarIconFingerprint, TrayBalloonCallback, TrayButtonDiag, TrayButtonFacts,
    TrayButtonOutcome, TrayClickKind, TrayClickOutcome, TrayFilterReason, TrayHoverOwnerContext,
    TrayIconEntry, TrayIconFrame, TrayIdentityKind, TrayMergeReport, TrayPackedMessage,
    TrayPollResult, TrayProxyMode, TrayRuntimeKey, TrayScanner, TrayScreenRectMap, TrayStableKey,
    TrayToolbarContainer, TrayToolbarContainerDiag, TrayToolbarScanDiag, TrayTracker,
    TRAY_UIPI_RELAY_STATE_RESTORE_MS, WINFORMS_TRAY_CALLBACK_MSG, WU_TRAY_CALLBACK_MSG,
    arm_tray_hover_popup_guard,
    arm_tray_menu_menubar_align, can_receive_tray_hover, cancel_previous_tray_menu_owner,
    classify_toolbar_tray_button, classify_tray_helper_window, classify_tray_toolbar_ancestry,
    compute_clamped_tray_popup_origin, compute_tray_click_anchor_pt_phys, compute_tray_frame_hash,
    decode_png_bytes_wic,
    decode_tray_hicon_frame, diagnose_notify_icon_settings, diagnose_toolbar_tray_buttons,
    dismiss_lingering_hover_popups_excluding, emergency_stop_tray_tap, encode_rgba_png_wic,
    enumerate_notify_icon_settings,
    enumerate_toolbar_tray_icons, explorer_tray_is_rendering, find_tray_toolbars_detailed,
    force_grant_tray_foreground, forward_tray_click, forward_tray_click_at,
    forward_tray_click_with_anchor, forward_tray_hover, forward_tray_hover_leave,
    forward_tray_hover_move, forward_tray_hover_move_immediate, forward_tray_hover_open,
    icon_opaque_ratio, is_class_identity, is_cursor_over_tray_app_popup,
    is_cursor_over_tray_app_popup_excluding, locate_tray_toolbar_button, merge_toolbar_tray_items,
    merge_toolbar_tray_items_with_report, normalize_tray_owner_hwnd, normalize_tray_protocol_version,
    pack_tray_click_messages, pack_tray_click_messages_with_anchor, pack_tray_params,
    pinned_cursor_pos_for_tray_click, register_embedded_tray_tap_dll,
    relay_tray_click_via_explorer_toolbar, release_thread_tray_uia, resolve_notify_icon_exe_path,
    resolve_tray_hover_owner_context, send_tray_wake_click, snapshot_tray_app_visible_hwnds,
    stabilize_tray_app_popups, stabilize_tray_app_popups_excluding, tray_click_event_sequence,
    tray_icon_has_visible_pixels, tray_icon_center_pt_phys, tray_icon_target_px_for_dpi,
    tray_uses_v4_protocol,
};
pub use tray_popup_detector::{
    DetectedExternalPopup, EXTERNAL_POPUP_MIN_EXTENT_PX,
    EXTERNAL_POPUP_REENTER_ABOVE_MENUBAR_TOL_DIP, EXTERNAL_POPUP_REENTER_BELOW_MENUBAR_MAX_DIP,
    EXTERNAL_POPUP_RELOCATED_MAX_DIST_DIP, ExternalPopupMatchKind, ExternalTrayPopupDetector,
    HoverGeoContext, TRAY_CLICK_MENU_ALIGN_GAP_PX, TRAY_CLICK_MENU_ALIGN_MAX_MOVES_PER_HWND,
    TRAY_CLICK_MENU_ALIGN_MAX_WIDTH_DIP, TRAY_CLICK_MENU_ALIGN_RECORRECT_WINDOW_MS,
    TRAY_CLICK_MENU_ALIGN_TOLERANCE_PX, TRAY_CLICK_MENU_ALIGN_WINDOW_MS,
    TRAY_HOVER_MOVE_THROTTLE_MS, TRAY_HOVER_NIN_POPUPOPEN_DELAY_MS,
    TRAY_POPUP_WS_CAPTION_OR_THICKFRAME, TRAY_POPUP_WS_EX_APPWINDOW, TRAY_POPUP_WS_EX_NOACTIVATE,
    TRAY_POPUP_WS_EX_TOOLWINDOW, TRAY_POPUP_WS_POPUP, TRAY_TOOLTIP_COLD_DELAY_MS,
    TRAY_TOOLTIP_KNOWN_FLYOUT_DELAY_MS, TRAY_TOOLTIP_SWITCH_DELAY_MS, TopLevelWindowInfo,
    TrayHoverEnterInput, TrayHoverProtocolAction, TrayHoverProtocolFsm, TrayHoverTimingConfig,
    TrayMenuAlignEvent, TrayMenuAlignMove, TrayMenuMenubarAlignFsm, WINEVENT_OBJECT_LOCATIONCHANGE,
    WINEVENT_OBJECT_SHOW, WINEVENT_SYSTEM_MENUPOPUPSTART, compute_tray_popup_anchor_origin,
    is_tray_menu_align_candidate, snapshot_tray_top_level_windows,
};
pub use window_tracker::{
    CoalescedWinEventBatch, CycleWindowCandidate, DEFAULT_WINDOW_RESIZE_MAX_MS,
    DEFAULT_WINDOW_RESIZE_MIN_MS, DesktopWindowPlacement, DockAppEntry, DockDodgeContext,
    DockOrderTracker, DockSnapshot, DockWindowItem, DodgeWindowCandidate, FastTelemetrySample,
    ForegroundInfo, ForegroundWindowDiag, ForegroundWindowProps, HSHELL_FLASH_CODE,
    ImmersiveHideInput,
    MonitorEcologySnapshot, MonitorWindowMode, MonitorWindowProbe,
    OFFICIAL_WINDOW_RESIZE_SEC_PER_150PX, PinnedShortcut,
    RunningWindowInfo, ScreenRectPx, ScreenshotOverlayProbe, ScreenshotOverlayState,
    ScreenshotWakeCallback, ShortcutTargetMeta, SystemLocale, SystemStatus, TrackedWindowRecord,
    TrayHoverWinEventCallback, WINEVENT_FRAME_COALESCE_MS, WinEventFrameCoalescer,
    WindowFilterInput, WindowFlashEvent, WindowLifecycleCallback, WindowLifecycleEvent,
    WindowRegistry, WindowResizeAnimator, WindowTracker, WindowUpsertOutcome,
    activate_or_toggle_app, active_screenshot_overlay_hwnd_hint,
    apply_window_placement_on_usable_desktop, best_pinned_match,
    canonical_app_family_stem, classify_monitor_window_modes, classify_window_ecology,
    close_all_windows,
    close_all_windows_for_app_hwnd, compute_usable_desktop_window_rect,
    compute_window_resize_duration_ms, compute_window_resize_duration_ms_from_rects,
    cycle_foreground_app_windows, detect_active_screenshot_overlay, detect_system_locale,
    detect_system_locale_is_zh,
    dispatch_win_event_for_test, enumerate_taskbar_windows,
    evaluate_immersive_hide, evaluate_should_dodge_maximized_windows, evaluate_should_dodge_windows,
    extract_app_install_dirs, extract_msix_package_family_name, extract_profile_directory_arg,
    extract_squirrel_process_start_arg, force_grant_window_foreground, force_quit_app,
    force_quit_app_by_hwnd, format_macos_datetime, format_macos_datetime_for_locale,
    format_macos_datetime_localized, format_macos_datetime_parts,
    format_macos_datetime_parts_for_locale, get_cursor_pos_px, get_foreground_hwnd_fast,
    get_foreground_info, get_system_status,
    get_system_status_for_locale, get_system_status_localized, has_maximized_dwm_frame_overhang,
    has_tasklist_deleted_prop,
    interpolate_window_rect, is_bottom_aero_snap_rect, is_capture_tool_exe,
    is_clip_rect_confined_to_window,
    is_eligible_foreground_menubar_window, is_empty_immersive_shell_host,
    is_effective_drag_active, is_file_explorer_identity, is_focus_or_minimize_win_event,
    is_foreground_location_dirty,
    is_foreground_maximized_on_primary, is_fullscreen_capture_overlay_candidate,
    is_known_screenshot_tool_exe,
    is_manageable_foreground_window, is_monitor_fullscreen, is_native_popup_menu_open,
    is_non_screenshot_system_shell_exe, is_packaged_msix_aumid, is_primary_monitor_fullscreen,
    is_protected_windows_apps_package_path,
    is_screenshot_or_overlay_exe, is_screenshot_overlay_active_hint, is_screenshot_overlay_class,
    is_screenshot_overlay_dirty, is_screenshot_overlay_hwnd_still_active,
    is_shell_desktop_or_taskbar_class, is_shell_flash_code, is_taskbar_eligible_window,
    is_taskbar_eligible_window_with_props, is_transient_unreserved_maximized_window,
    is_true_fullscreen_window_on_monitor, is_true_fullscreen_window_on_monitor_for_class,
    is_true_fullscreen_window_on_monitor_with_policy,
    is_window_movesize_active, launch_new_window,
    launch_new_window_with_result, launch_path_deelevated, launch_path_deelevated_with_result,
    load_pinned_taskbar_shortcuts, local_timezone_city_label, local_utc_offset_secs,
    merge_pinned_and_running, minimize_all_windows, minimize_all_windows_for_app_hwnd,
    native_file_explorer_name, normalize_explorer_display_title,
    normalize_helper_exe_path, normalize_path_key, pinned_match_score, poll_and_heal_drag_state,
    probe_foreground_window_mode, promote_launched_window_to_foreground,
    query_active_focus_monitor, query_active_screenshot_overlay, query_foreground_window_diag,
    query_hwnd_exe_path_cached, query_immersive_hide_snapshot, query_monitor_window_modes,
    query_process_exe_path_cached, query_window_ecology, query_primary_usable_desktop_rect,
    query_usable_desktop_rect_for_hwnd, query_usable_desktop_rect_for_hwnd_on_active_dock,
    query_user_preferred_ui_languages, quit_app, quit_pids_safely, rect_covers_monitor,
    rect_covers_monitor_with_tolerance, rect_overlaps_dock_resting_zone,
    rect_spans_workarea_height, resolve_app_family_stem, resolve_flash_event_for_snapshot,
    resolve_shortcut_target_meta,
    restore_window_preserve_others, safe_dock_launch_path, sample_fast_cpu_memory_battery,
    select_next_cycle_window,
    set_active_screenshot_overlay_hwnd_hint, set_screenshot_overlay_active_hint,
    set_screenshot_overlay_wake_callback,
    set_tray_hover_winevent_watch, should_accept_winevent_entry,
    should_dispatch_tray_hover_winevent, squirrel_stub_matches,
    take_external_foreground_zorder_dirty, take_foreground_location_dirty,
    take_pending_genie_recapture_hwnd, take_pending_geometry_requires_full_scan,
    take_pending_moved_with_size_flag, take_screenshot_overlay_dirty, usable_desktop_rect,
    usable_desktop_rect_for_monitor,
};

/// Unified error type returned by `shell-win32` operations.
#[derive(Debug, Clone)]
pub enum ShellWin32Error {
    /// A Win32 / COM API returned an error.
    Win32 { context: &'static str, message: String },
    /// The requested resource was not found.
    NotFound(String),
    /// Invalid input or unsupported state.
    InvalidState(String),
}

impl fmt::Display for ShellWin32Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Win32 { context, message } => write!(f, "{context}: {message}"),
            Self::NotFound(msg) => write!(f, "not found: {msg}"),
            Self::InvalidState(msg) => write!(f, "invalid state: {msg}"),
        }
    }
}

impl std::error::Error for ShellWin32Error {}

impl ShellWin32Error {
    pub(crate) fn win32(context: &'static str, err: impl fmt::Display) -> Self {
        Self::Win32 {
            context,
            message: err.to_string(),
        }
    }
}

/// Convenience result alias for `shell-win32`.
pub type Result<T> = std::result::Result<T, ShellWin32Error>;

/// RAII COM initializer for a thread.
///
/// Calls `CoUninitialize` on drop **only** if this guard actually initialized COM
/// (i.e. `CoInitializeEx` returned `S_OK` or `S_FALSE`) and the process is not tearing down
/// (`!is_process_shutting_down()`). If the thread already had COM initialized in a different
/// apartment mode (`RPC_E_CHANGED_MODE`), COM calls still work and we intentionally do not call
/// `CoUninitialize`.
pub struct ComGuard {
    should_uninit: bool,
}

impl ComGuard {
    /// Initializes COM in the Single-Threaded Apartment (`COINIT_APARTMENTTHREADED`) for Win32
    /// Shell APIs (`IShellItemImageFactory`, `IExtractIconW`, `IShellLinkW`, `ShellExecuteExW`).
    pub fn init_sta() -> Self {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        Self {
            should_uninit: hr.is_ok(),
        }
    }

    /// Initializes STA (`COINIT_APARTMENTTHREADED`) on an uninitialized or STA thread, or
    /// increments the thread's existing MTA reference count when already initialized in
    /// `COINIT_MULTITHREADED` (`RPC_E_CHANGED_MODE`), guaranteeing the thread's COM apartment
    /// stays alive for the full lifetime of TLS-cached COM interfaces.
    pub(crate) fn init_sta_or_retain() -> Self {
        use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
        use windows::Win32::System::Com::{
            COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED, CoInitializeEx,
        };
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if hr == RPC_E_CHANGED_MODE {
            let mta_hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            Self {
                should_uninit: mta_hr.is_ok(),
            }
        } else {
            Self {
                should_uninit: hr.is_ok(),
            }
        }
    }

    /// Initializes COM in the Multi-Threaded Apartment (`COINIT_MULTITHREADED`) for background
    /// worker threads (e.g., WinRT GSMTC, audio endpoint telemetry, icon decoding).
    pub fn init_mta() -> Self {
        use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Self {
            should_uninit: hr.is_ok(),
        }
    }

    /// Initializes MTA (`COINIT_MULTITHREADED`) on an uninitialized or MTA thread, or increments
    /// the thread's existing STA reference count when already initialized in
    /// `COINIT_APARTMENTTHREADED` (`RPC_E_CHANGED_MODE`), guaranteeing the thread's COM apartment
    /// stays alive for the full lifetime of TLS-cached COM interfaces.
    #[cfg(test)]
    pub(crate) fn init_mta_or_retain() -> Self {
        use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
        use windows::Win32::System::Com::{
            COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED, CoInitializeEx,
        };
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr == RPC_E_CHANGED_MODE {
            let sta_hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            Self {
                should_uninit: sta_hr.is_ok(),
            }
        } else {
            Self {
                should_uninit: hr.is_ok(),
            }
        }
    }
}

windows_link::link!("ntdll.dll" "system" fn RtlDllShutdownInProgress() -> u8);

/// Returns `true` when Windows is tearing down the process (`ExitProcess` / `LdrShutdownProcess`),
/// during which background COM/RPC worker threads have already been terminated and TLS destructors
/// must not acquire cross-thread locks or invoke `IUnknown::Release` / `CoUninitialize`.
#[inline]
pub(crate) fn is_process_shutting_down() -> bool {
    unsafe { RtlDllShutdownInProgress() != 0 }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit && !is_process_shutting_down() {
            unsafe {
                windows::Win32::System::Com::CoUninitialize();
            }
        }
    }
}

/// Decodes a UTF-16 slice up to its first NUL terminator (`0`), safely handling fixed-size Win32
/// output buffers that may or may not contain a trailing NUL.
#[inline]
pub fn utf16_slice_to_string(buf: &[u16]) -> String {
    let nul = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..nul])
}

/// Decodes a NUL-terminated Win32 `PCWSTR` into an owned `String`, returning an empty string when
/// `p` is null.
///
/// # Safety
/// If `p` is non-null, it must point to a valid NUL-terminated UTF-16 string readable up to its
/// terminating NUL (capped at 32,768 UTF-16 code units as a defensive upper bound).
#[inline]
pub unsafe fn pcwstr_to_string(p: windows::core::PCWSTR) -> String {
    if p.0.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    while len < 32_768 {
        if unsafe { *p.0.add(len) } == 0 {
            break;
        }
        len += 1;
    }
    let slice = unsafe { std::slice::from_raw_parts(p.0, len) };
    String::from_utf16_lossy(slice)
}

/// Canonical `PKEY_AppUserModel_ID` (`{9F4C2855-9F79-4B39-A8D0-E1D42DE1D5F3}`, pid `5`).
pub(crate) const PKEY_APP_USER_MODEL_ID: windows::Win32::Foundation::PROPERTYKEY =
    windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;

/// `PKEY_AppUserModel_RelaunchCommand` (`{9F4C2855-9F79-4B39-A8D0-E1D42DE1D5F3}`, pid `2`).
pub(crate) const PKEY_APP_USER_MODEL_RELAUNCH_COMMAND: windows::Win32::Foundation::PROPERTYKEY =
    windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_RelaunchCommand;

/// `PKEY_AppUserModel_PackageInstallPath` (`{9F4C2855-9F79-4B39-A8D0-E1D42DE1D5F3}`, pid `15`).
pub(crate) const PKEY_APP_USER_MODEL_PACKAGE_INSTALL_PATH: windows::Win32::Foundation::PROPERTYKEY =
    windows::Win32::Foundation::PROPERTYKEY {
        fmtid: windows::core::GUID::from_u128(0x9F4C2855_9F79_4B39_A8D0_E1D42DE1D5F3),
        pid: 15,
    };

/// `PKEY_Tile_SmallLogoPath` (`{86D40B4D-9069-443C-819A-2A54090DCCEC}`, pid `2`).
pub(crate) const PKEY_TILE_SMALL_LOGO_PATH: windows::Win32::Foundation::PROPERTYKEY =
    windows::Win32::Foundation::PROPERTYKEY {
        fmtid: windows::core::GUID::from_u128(0x86D40B4D_9069_443C_819A_2A54090DCCEC),
        pid: 2,
    };

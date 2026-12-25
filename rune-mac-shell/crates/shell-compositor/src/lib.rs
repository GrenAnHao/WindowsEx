//! Native Windows 11 compositor integration for `rune-mac-shell`.
//!
//! Provides three focused primitives designed to pair with Rune's `transparent: true` +
//! `WindowsWindowOptions::composition_topmost(true)` DX12 DirectComposition windows:
//!
//! 1. [`hit_test`] — Zero-lag `WM_NCHITTEST` air click-through via `SetWindowSubclass`
//!    (`comctl32`) returning `HTTRANSPARENT` (`-1`) outside interactive regions.
//! 2. [`backdrop`] — Synchronized `DWMWA_USE_HOSTBACKDROPBRUSH` + `Windows.UI.Composition`
//!    `HostBackdrop` visual attached to the HWND's `isTopmost = false` slot (underneath Rune's
//!    topmost UI swapchain) with a continuous `n = 4.0` superellipse (squircle) geometric clip.
//! 3. [`window_style`] — Win32 shell overlay window styling (`WS_POPUP`, `WS_EX_TOPMOST`,
//!    `WS_EX_TOOLWINDOW`, `WS_EX_NOACTIVATE`, `DWMWCP_DONOTROUND`), physical-pixel positioning,
//!    and per-window DPI scaling helpers.
//! 4. [`popover`] — Phase 2 multi-surface overlay controllers for `PopoverWindow`,
//!    `SpotlightWindow`, and the Tahoe Mini Volume HUD: monitor-clamped smart placement,
//!    focus-preserving / focus-acquiring show/hide synchronized with [`HostBackdropController`],
//!    [`FocusDismissSubclass`], cross-surface press-drag-release hit-testing, and on-demand
//!    [`OutsideClickDismissGuard`] with live `VK_MENU` (`Alt`) tracking.
//! 5. [`hotkey`] — RAII global and window-scoped Win32 `RegisterHotKey` guards (including
//!    `Alt + ~` / `VK_OEM_3`).
#![cfg_attr(not(test), warn(clippy::too_many_lines))]

pub mod backdrop;
pub mod desktop_widgets;
pub mod genie;
pub mod hit_test;
pub mod home_indicator;
pub mod hotkey;
pub mod popover;
pub mod raw_mouse_hub;
pub mod timer;
pub mod toast_banner;
pub mod window_style;

use std::fmt;

pub use backdrop::{
    BackdropGlassPreset, BackdropRegion, BackdropStyle, HostBackdropController,
    PhysicalBackdropRegion, generate_apple_continuous_contour, generate_squircle_contour,
    release_thread_backdrop_state, saturation_color_matrix,
};
pub use desktop_widgets::{
    DesktopWidgetsSurfaceController, DesktopWidgetsSurfaceTarget, DesktopWidgetsSurfaceWakeHandle,
    DesktopWidgetsZOrderPlan, TopLevelZEntry, WM_APP_DESKTOP_WIDGETS_SYNC,
    compute_desktop_widgets_zorder_plan, configure_desktop_widgets_window,
    is_desktop_widgets_buried_or_hidden, post_desktop_widgets_zorder_sync,
    widget_backdrop_specs_to_regions, widget_hit_rects_dip_to_px,
};
pub use genie::{
    GENIE_MESH_ROWS, GENIE_OVERLAY_EX_STYLE_BITS, GenieAnimationCallbacks, GenieAnimationStyle,
    GenieHandoffCallback, GenieHandoffReadyPoll, GenieHandoffStrategy, GenieLiveFramePoll,
    GenieLook, GenieRect, GenieSessionController, GenieSessionFrame, GenieSessionStep,
    GenieSlotOpenParams, GpuGenieCompositor, GpuGenieOverlay, HANDOFF_HOLD_DWM_ACRYLIC_COVER_MS,
    HandoffHoldConfig, HandoffHoldFsm, HandoffPhase, HandoffReleaseReason, LiveTextureUpdate,
    MAX_CONCURRENT_GENIE_SLOTS, genie_overlay_ex_style, query_next_vblank_s,
    select_fastest_refresh_period_s, synthesize_genie_placeholder_bgra, wait_next_vblank,
};
pub use hit_test::{
    ClickThroughSubclass, DOCK_ANIM_TIMER_ID, DOCK_ANIM_TIMER_INTERVAL_MS,
    DOCK_LONG_PRESS_DRAG_THRESHOLD_DIP, DOCK_LONG_PRESS_MS, DOCK_LONG_PRESS_TIMER_ID,
    DisplayChangeHook, DisplayChangeKind, DockDragCancelHook, DockDragCaptureCancelReason,
    DockDragCaptureHandle, DockDropFilesEvent, DockSurfaceEvent, DockSurfaceEventHook,
    InteractiveHitRegions, MenuSurfaceEvent, MenuSurfaceEventHook, MenuSurfaceSubclass,
    PendingDpiReposition, PendingDpiSlot, PendingGeometryChange, PointerModifiers, RectPx,
    RepositionGuard, SettingChangeEvent, SettingChangeKind, WM_APP_STATE_UPDATED,
    current_pointer_modifiers, decode_lparam_screen_xy, is_alt_key_down, is_any_mouse_button_down,
    is_client_area_animation_enabled, is_left_mouse_button_down, is_repositioning_hwnd,
    post_wm_app_state_updated, sample_cursor_client_dip, sample_cursor_client_px,
    set_drag_accept_files, sync_cursor_screen_point,
};
pub use home_indicator::{HomeIndicatorSurfaceAction, HomeIndicatorSurfaceController};
pub use hotkey::{
    CompositorHotkeySpec, GlobalHotkeyGuard, HOTKEY_MOD_ALT, HOTKEY_MOD_CONTROL,
    HOTKEY_MOD_NOREPEAT, HOTKEY_MOD_SHIFT, HOTKEY_MOD_WIN, VK_OEM_3_U32, WINDOW_CYCLE_HOTKEY_ID,
    WINDOW_CYCLE_HOTKEY_LABEL, WindowHotkeyGuard,
};
pub use popover::{
    FocusDismissSubclass, MenuDragTarget, MonitorBoundsPx, OutsideClickDismissGuard,
    OutsideClickDismissOptions, POPOVER_ANCHOR_GAP_DIP, POPOVER_EDGE_MARGIN_DIP, PopoverAnchor,
    PopoverDismissAction, PopoverDismissTarget, PopoverDismissTracker, WinXHotkeyGuard,
    WinXKeyDecision, WinXKeyState, compute_popover_rect_px, compute_spotlight_rect_px,
    compute_volume_hud_rect_px, expand_card_rect_with_shadow_margin_px,
    get_primary_monitor_bounds_px, get_window_rect_px, hide_overlay_window,
    hide_volume_hud_window, hit_test_menubar_and_popover_rects,
    hit_test_menubar_and_popover_screen_pt, hit_test_menubar_and_popover_with_card_px,
    hit_test_menubar_and_popover_with_cards_px, local_dip_rect_to_screen_px,
    should_dismiss_outside_click, should_dismiss_outside_click_any_rect,
    should_dismiss_outside_click_rects, show_popover_window, show_popover_window_with_margin,
    show_popover_window_with_regions, show_spotlight_window, show_spotlight_window_with_margin,
    show_volume_hud_window, show_volume_hud_window_with_margin,
};
pub use raw_mouse_hub::{
    RAW_MOUSE_BUTTON_EVENT_MASK, RI_MOUSE_LEFT_BUTTON_DOWN_FLAG, RI_MOUSE_LEFT_BUTTON_UP_FLAG,
    RI_MOUSE_MIDDLE_BUTTON_DOWN_FLAG, RI_MOUSE_RIGHT_BUTTON_DOWN_FLAG,
    RI_MOUSE_RIGHT_BUTTON_UP_FLAG, RawMouseButtonCallback, RawMouseSubscription,
    ensure_raw_mouse_hub_started, is_raw_mouse_button_packet, raw_mouse_dy_handle,
    raw_mouse_is_absolute_handle, subscribe_raw_mouse_buttons,
};
pub use timer::{
    HighResTimerPeriodGuard, HighResWaitTimer, MAX_REFRESH_PERIOD_S, MIN_REFRESH_PERIOD_S,
    active_timer_period_ref_count, query_monitor_refresh_period_s,
};
pub use toast_banner::{
    CursorMonitorInfo, TOAST_BANNER_DEFAULT_CORNER_RADIUS_DIP,
    TOAST_BANNER_DEFAULT_MARGIN_RIGHT_DIP, TOAST_BANNER_DEFAULT_SHADOW_MARGIN_DIP,
    TOAST_BANNER_DEFAULT_TOP_GAP_DIP, ToastBannerPlacement, ToastBannerSurfaceController,
    card_dip_rects_to_backdrop_regions, card_dip_rects_to_hit_regions_px,
    compute_toast_banner_placement, configure_toast_banner_window, get_cursor_monitor_info,
    get_monitor_info_for_point_px, hide_toast_banner_window, show_toast_banner_window,
};
pub use window_style::{
    MAX_SAFE_WINDOW_EXTENT_PX, MAX_TOPMOST_ZORDER_WALK_STEPS, TopmostZOrderOps,
    WIN11_22H2_BUILD_MIN, WIN11_BUILD_MIN, WS_EX_TOPMOST_FLAG, Win32TopmostZOrderOps,
    configure_home_indicator_window, configure_hud_overlay_window,
    configure_menubar_overlay_window, configure_popover_window, configure_shell_overlay_window,
    configure_spotlight_window, current_os_version, dock_set_window_pos_count,
    ensure_menubar_overlay_topmost_interactive, ensure_shell_overlay_topmost,
    ensure_shell_overlay_topmost_with, get_hwnd_dpi_scale, has_window_no_activate_ex_style,
    has_window_transparent_ex_style, hide_home_indicator_window, is_os_version_win11_22h2_or_newer,
    is_os_version_win11_or_newer, is_shell_overlay_screenshot_yielded,
    is_shell_overlay_topmost_drag_paused, is_win11_22h2_or_newer,
    is_win11_or_newer, is_window_topmost, needs_topmost_raise, needs_topmost_raise_with,
    notify_window_geometry_sync, notify_window_geometry_sync_at, position_window_px,
    position_window_px_no_zorder, register_tracked_dock_hwnd, reposition_window_px_atomic,
    reset_dock_set_window_pos_count, set_menubar_fullscreen_hidden,
    set_shell_overlay_fullscreen_hidden, set_shell_overlay_screenshot_yielded,
    set_shell_overlay_topmost_drag_paused, set_window_excluded_from_peek,
    should_reconcile_post_dpi_rect,
    show_home_indicator_window, strip_window_transparent_ex_style,
    sync_window_click_through_ex_style, sync_window_dpi_scale, total_set_window_pos_count,
    yield_shell_overlay_below_screenshot,
};
pub use windows_version::OsVersion;

/// Unified error type returned by `shell-compositor` operations.
#[derive(Debug, Clone)]
pub enum CompositorError {
    /// Caller passed a null or invalid `HWND`.
    InvalidHwnd(isize),
    /// A Win32, DWM, Direct2D, or WinRT Composition call failed.
    Win32 {
        context: &'static str,
        detail: String,
    },
}

impl CompositorError {
    pub(crate) fn win32(context: &'static str, detail: impl Into<String>) -> Self {
        Self::Win32 {
            context,
            detail: detail.into(),
        }
    }
}

impl fmt::Display for CompositorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidHwnd(hwnd) => write!(f, "invalid HWND (0x{hwnd:x})"),
            Self::Win32 { context, detail } => write!(f, "{context}: {detail}"),
        }
    }
}

impl std::error::Error for CompositorError {}

/// Crate-local result alias.
pub type Result<T> = std::result::Result<T, CompositorError>;

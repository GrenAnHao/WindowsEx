//! Shared runtime state, icon texture cache (`UiIconStore`), persistent `ShellSettingsStore`,
//! and cross-window coordination for `shell-app`.

mod dock;
mod icons;
mod menubar;
mod monitors;
mod overlays;
mod runtime;
mod tray;

#[allow(unused_imports)]
pub use shell_win32::{
    DOCK_FISHEYE_HEADROOM_DIP, DockAutoHideInput, DockAutoHideMachine,
    is_cursor_at_bottom_wake_edge,
};


#[allow(unused_imports)]
pub use dock::{
    DOCK_PRESS_RELEASE_GRACE, DOCK_PRESS_SNAPSHOT_MAX_AGE, DockPressSnapshot, DockSlotHit,
    DockWindowSeqTracker, FLASH_ATTENTION_DEBOUNCE_MS, FLASH_ATTENTION_PEEK_MS,
    compute_expanded_dock_keep_open_rect_px, compute_wallpaper_bottom_strip_luma,
    is_dock_popover_open_global, make_apps_launcher_pin, should_trigger_drop_launch_bounce,
    sync_apps_launcher_pin,
};
#[allow(unused_imports)]
pub use icons::{
    AppLaunchPlan, LAUNCHER_ICON_TARGET_PX, LauncherHydrationToken, SPOTLIGHT_ICON_LRU_CAPACITY,
    UiIconStore, decide_app_launch_plan, is_virtual_uwp_launch_path, launch_app_entry_async,
    merge_shortcut_and_uwp_entries, resolve_uwp_aumid, should_load_uwp_logo_on_mta,
};
#[allow(unused_imports)]
pub use menubar::{
    VOLUME_USER_OVERRIDE_MS, VolumeOverrideTracker, compute_wallpaper_top_strip_luma,
    format_menubar_network_tooltip,
};
#[allow(unused_imports)]
pub use monitors::{
    TOPMOST_REASSERT_COALESCE_MS, TopmostReassertCoalescer, evaluate_coalesced_topmost_with,
};
#[allow(unused_imports)]
pub(crate) use overlays::{WINDOW_FAN_THUMB_MAX_H, WINDOW_FAN_THUMB_MAX_W};
#[allow(unused_imports)]
pub use overlays::{
    WINDOW_FAN_MIN_WINDOWS, WINDOW_FAN_SEAM_GRACE_MS, WindowFanAction, WindowFanHoverMachine,
    WindowFanHoveredSlot, WindowFanTickInput,
};
#[allow(unused_imports)]
pub use runtime::{
    DockAutoHideSyncFn, DockLayoutReconfigureFn, RefreshTrackerFn, ShellRuntime, SurfaceWakeFn,
    WidgetRuntimeSummary, compute_window_animations_disabled, default_motion_config_path,
    is_remote_rdp_session_global, load_or_init_motion_config_at, persist_motion_config_at,
    resolve_effective_glass_effect_style, system_to_ui_locale,
    ui_to_system_locale, ui_to_win32_anim_style, ui_to_win32_glass_style, win32_to_ui_anim_style,
    win32_to_ui_glass_style,
};
#[allow(unused_imports)]
pub use tray::{
    TrayClickNotifyFn, TrayLocalLayoutSyncFn, TrayUiSlotSig, build_tray_ui_sigs,
};

#[cfg(test)]
pub(crate) mod tests;

//! Core `ShellRuntime` definition, initialization, settings/motion hot-reload, foreground
//! tracking, own-HWND registry, and OS services / UWP catalog integration.

mod callbacks;
mod foreground;
mod init;
mod motion;
mod os_sync;
mod shell_prefs;
mod types;
mod workers;

pub use init::{system_to_ui_locale, ui_to_system_locale};
pub use motion::{
    compute_window_animations_disabled, default_motion_config_path, is_remote_rdp_session_global,
    load_or_init_motion_config_at, persist_motion_config_at, resolve_effective_glass_effect_style,
    ui_to_win32_anim_style, ui_to_win32_glass_style, win32_to_ui_anim_style,
    win32_to_ui_glass_style,
};
#[allow(unused_imports)]
pub(super) use types::{
    AppsLauncherToggleFn, DockAttentionState, DockClickGuardState, DockDragRuntimeState,
    DockSurfaceMetricsState, HomeIndicatorRuntimeState, MonitorTrackingState, MotionRuntimeState,
    PendingDockUiItems, RuntimeCoreCallbacks, RuntimeCoreFlags, SecondaryMenuBarHandleEntry,
    WindowFanRuntimeState, WorkareaRuntimeState,
};
#[allow(unused_imports)]
pub use types::{
    DockAutoHideSyncFn, DockLayoutReconfigureFn, HomeIndicatorWakeRequest, RefreshTrackerFn,
    ShellRuntime, SurfaceWakeFn, WidgetRuntimeSummary,
};

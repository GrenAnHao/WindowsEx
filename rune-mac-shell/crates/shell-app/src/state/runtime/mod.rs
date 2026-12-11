//! Core `ShellRuntime` definition, initialization, settings/motion hot-reload, foreground
//! tracking, own-HWND registry, and OS services / UWP catalog integration.

mod callbacks;
mod foreground;
mod init;
mod motion;
mod os_sync;
mod types;
mod workers;

pub use init::{system_to_ui_locale, ui_to_system_locale};
pub use motion::{
    compute_window_animations_disabled, default_motion_config_path, load_or_init_motion_config_at,
    persist_motion_config_at,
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

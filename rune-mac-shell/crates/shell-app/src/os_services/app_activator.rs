//! Single-Instance Reuse & Multi-Stage Window Wake Engine (`app_activator`).
//!
//! Eliminates duplicate-process launches when pinned/launched apps minimize or close to the
//! system tray (`SW_HIDE`) by:
//! 1. Remembering each app's verified real main HWND (`MainWindowMemory`).
//! 2. Matching live processes strictly inside the current desktop session (`ProcessIdToSessionId`),
//!    with Squirrel `Update.exe --processStart` / install-dir penetration and multi-process root
//!    & tray-owner prioritization, while exempting `explorer.exe`, UWP `ApplicationFrameHost.exe`,
//!    and background terminal script interpreters (`cmd.exe`, `powershell.exe`, `pwsh.exe`, `wsl.exe`).
//! 3. Executing a non-spawning 3-stage wake pipeline (blinking tray -> cached HWND -> tray
//!    left/double click -> strict-whitelist hidden root window -> pure daemon fallback).
//! 4. Preventing accidental cold-start double-spawns with a `2.5 s` single-flight
//!    [`PendingLaunchGuard`] while preserving `Shift + Click` and context-menu multi-instance.
//!
//! Responsibility split:
//! - [`identity`]: three-tier AUMID/path/stem keys, `.lnk`/Squirrel resolution, OS exemptions.
//! - [`guards`]: verified main-window cache, cold-launch single-flight, middle-click debounce.
//! - [`process_match`]: session-scoped process snapshot, multi-process & tray-owner matching.
//! - [`window_filter`]: HWND verification, popup-hijack detection, hidden window whitelist.
//! - [`wake_engine`]: deterministic 3-stage wake decision flow ([`execute_activate_or_launch`]).
//! - [`win32_backend`]: production Win32 backend and async Dock / Launcher runtime entry points.

mod guards;
mod identity;
mod process_match;
mod wake_engine;
mod win32_backend;
mod window_filter;

pub use guards::{
    MIDDLE_CLICK_DEBOUNCE, MainWindowMemory, MainWindowRecord, MiddleClickDebounceGuard,
    PENDING_LAUNCH_DEBOUNCE, PendingLaunchGuard,
};
pub use identity::{
    AppExemption, AppIdentityKey, AppTargetSpec, MULTI_INSTANCE_IM_BLOCKLIST,
    canonical_app_identity_key, classify_app_exemption, is_multi_instance_im_blocklisted,
    resolve_shortcut_target_meta_cached, target_lookup_keys,
};
pub use process_match::{
    ProcessRecord, entry_matches_live_tray_icon, is_excluded_auxiliary_exe, match_running_app_pids,
    snapshot_current_session_processes,
};
pub use wake_engine::{ActivationOutcome, AppActivationBackend, execute_activate_or_launch};
pub use win32_backend::{
    activate_or_launch_from_runtime, activate_or_launch_from_runtime_with_tx,
    launch_new_instance_async, launch_new_instance_from_runtime,
    quit_background_resident_app_async,
};
pub use window_filter::{
    HiddenWindowCandidate, ShowWindowCmd, TrayWakeTarget, WindowPlacementInfo,
    is_safe_hidden_main_window_candidate, is_tray_left_click_non_window_utility,
    is_verified_main_window_hwnd,
};

#[cfg(test)]
mod tests;

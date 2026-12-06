//! Windows Push Notification (WPN) Takeover Backend & Safety Infrastructure.
//!
//! Unpackaged, non-admin, zero-idle-polling real-time notification takeover pipeline:
//! - [`suppress`]: atomic backup + `NOC_GLOBAL_SETTING_TOASTS_ENABLED = 0` suppression + guaranteed
//!   restoration via `ExplorerGuard` emergency hooks & startup stale-marker self-check.
//! - [`wpndb`]: single-source `winsqlite3.dll` read-only incremental `wpndatabase.db` reader with
//!   `3 × 15 ms` WAL visibility retry and RAII `%TEMP%` snapshot fallback.
//! - [`datasink`]: dedicated MTA thread `INotificationController::RegisterDataSink(0x0E)` push
//!   receiver with `self_removed_ids` loopback filtering for `RemoveNotification`.
//! - [`wnf`]: `WNF_WPN_USER_PLATFORM_READY` auto-reconnect via `windows_link::link!`.
//! - [`watcher`]: overlapped `ReadDirectoryChangesW` + 200 ms debounce acting as both COM-failure
//!   fallback and Win11 26200 shared-`svchost` WAL silent-zombie watchdog.
//! - [`toast_xml`]: unified `ToastGeneric` / `ToastText02` / `ToastImageAndText02` parser.
//! - [`activate`]: strict STA/MTA click-replay activation (`protocol` / `INotificationActivationCallback`
//!   / existing window fallback).
//! - [`balloon`]: Shell-mode `NIF_INFO` tray balloon convergence (`TrayBalloon` → [`WpnNotification`])
//!   and `NIN_BALLOONSHOW` / `NIN_BALLOONUSERCLICK` callback contract.
//! - [`state`]: `SHQueryUserNotificationState` presentation-state query.
//! - [`service`]: [`WpnServiceHandle`] lifecycle owner and its pure-Rust notification DTOs.
//!
//! # Boundary Contract
//! Zero COM/WinRT types leak through any public type or function exported from this module.

pub mod activate;
pub mod balloon;
pub mod datasink;
pub mod service;
pub mod state;
pub mod suppress;
pub mod toast_xml;
pub mod watcher;
pub mod wnf;
pub mod wpndb;

#[allow(unused_imports)]
pub use activate::{
    ActivationPlan, ActivationTarget, activate_notification_async,
    activate_notification_async_with_callback, is_protocol_launch_prefix, lookup_notification_guid,
    select_activation_plan,
};
#[allow(unused_imports)]
pub use balloon::{
    NIN_BALLOONHIDE, NIN_BALLOONSHOW, NIN_BALLOONTIMEOUT, NIN_BALLOONUSERCLICK,
    NOTIFYICON_VERSION_4, TrayBalloon, TrayBalloonAction, TrayBalloonCallbackTarget,
    convert_tray_balloon, pack_balloon_callback_params, post_balloon_event, post_balloon_show,
    post_balloon_user_click, tray_balloon_aumid, tray_balloon_tag,
};
#[allow(unused_imports)]
pub use datasink::DataSinkGuard;
#[allow(unused_imports)]
pub use service::{
    WpnEvent, WpnNotification, WpnServiceConfig, WpnServiceHandle, WpnSourceMode,
};
#[allow(unused_imports)]
pub use state::query_user_notification_state;
#[allow(unused_imports)]
pub use suppress::{
    NOTIFICATIONS_SETTINGS_SUBKEY, StaleMarkerAction, SuppressBackup, SuppressGuard,
    SuppressStatus, TOASTS_ENABLED_VALUE_NAME, check_and_restore_stale_marker,
    emergency_restore_wpn_suppression, enable_suppression, is_user_originally_disabled,
    restore_from_backup,
};
#[allow(unused_imports)]
pub use toast_xml::{ParsedToast, parse_toast_xml, unescape_xml_entities};
#[allow(unused_imports)]
pub use watcher::{DEFAULT_WATCHER_DEBOUNCE, WpnDirWatcher, is_wpn_db_filename};
#[allow(unused_imports)]
pub use wnf::{
    WNF_WPN_USER_PLATFORM_READY, WnfPlatformState, WnfSubscription, is_platform_ready_payload,
    query_platform_ready,
};
#[allow(unused_imports)]
pub use wpndb::{
    QueryPathUsed, ToastRow, default_notifications_dir, default_wpndatabase_path,
    install_badges_db_hooks, max_toast_id, query_action_center_toast_details,
    query_action_center_toasts, toast_by_id, toasts_since, toasts_since_with_retry,
};

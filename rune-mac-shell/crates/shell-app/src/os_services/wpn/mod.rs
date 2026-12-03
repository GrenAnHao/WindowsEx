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
//!
//! # Boundary Contract
//! Zero COM/WinRT types leak through any public type or function exported from this module.

pub mod activate;
pub mod balloon;
pub mod datasink;
pub mod suppress;
pub mod toast_xml;
pub mod watcher;
pub mod wnf;
pub mod wpndb;

use std::sync::mpsc;

use windows::Win32::UI::Shell::{QUNS_ACCEPTS_NOTIFICATIONS, SHQueryUserNotificationState};

/// Queries the current Windows notification presentation state via `SHQueryUserNotificationState`.
///
/// Key raw values used by `shell_ui::ToastPresentationPolicy::from_quns`:
/// - `3` (`QUNS_RUNNING_D3D_FULL_SCREEN`): exclusive D3D fullscreen app -> suppress banner, store in Notification Center
/// - `4` (`QUNS_PRESENTATION_MODE`): presentation mode -> suppress banner, store in Notification Center
/// - `5` (`QUNS_ACCEPTS_NOTIFICATIONS`): normal desktop -> eligible to display banner
///
/// Falls back to `5` (`QUNS_ACCEPTS_NOTIFICATIONS`) if the Win32 query fails.
pub fn query_user_notification_state() -> i32 {
    unsafe { SHQueryUserNotificationState() }
        .map(|state| state.0)
        .unwrap_or(QUNS_ACCEPTS_NOTIFICATIONS.0)
}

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

/// Pure-Rust notification DTO emitted by WPN takeover or Shell-mode tray balloons.
///
/// Contains zero `windows::*` COM/WinRT types so downstream UI & state layers stay 100% pure Rust.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WpnNotification {
    pub id: u32,
    pub aumid: String,
    pub parent_id: Option<String>,
    pub app_name: String,
    pub title: String,
    pub body: String,
    pub attribution: String,
    pub launch: String,
    pub activation_type: String,
    pub scenario: String,
    pub tag: String,
    pub group: String,
    pub arrival_time: i64,
    pub arrival_unix_secs: i64,
    pub app_logo: Option<String>,
    pub icon_uri: Option<String>,
    /// Present when this notification originated from a Shell-mode `NIF_INFO` tray balloon.
    pub tray_balloon: Option<TrayBalloonCallbackTarget>,
}

/// Real-time notification stream events delivered by [`WpnServiceHandle`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WpnEvent {
    Added(WpnNotification),
    Updated(WpnNotification),
    /// `Some(id)` for single-item deletion; `None` for batch clear (`count > 1`).
    Deleted(Option<u32>),
}

/// Active backend transport driving [`WpnServiceHandle`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WpnSourceMode {
    /// Real-time COM LRPC push via `INotificationController::RegisterDataSink(0x0E)`.
    DataSink,
    /// Overlapped `ReadDirectoryChangesW` + 200 ms debounce fallback.
    DirectoryFallback,
}

/// Configuration for [`WpnServiceHandle::start`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WpnServiceConfig {
    /// Suppress native Windows toast banners via `NOC_GLOBAL_SETTING_TOASTS_ENABLED = 0` with
    /// atomic backup & guaranteed emergency restoration.
    pub suppress_native_banners: bool,
    /// Remove native toast record via `UserNotificationListener::RemoveNotification(id)` after
    /// capturing its payload (filtering loopback `Deleted(Some(id))`).
    pub remove_native_after_read: bool,
}

impl Default for WpnServiceConfig {
    fn default() -> Self {
        Self {
            suppress_native_banners: true,
            remove_native_after_read: true,
        }
    }
}

/// Lifecycle handle owning the active WPN takeover backend (native suppression RAII guard +
/// dedicated MTA COM DataSink + WNF auto-reconnect + WAL silent-zombie watchdog).
///
/// Dropping this handle cleanly unsubscribes WNF, unregisters the COM sink, stops the directory
/// watcher, and restores `NOC_GLOBAL_SETTING_TOASTS_ENABLED`.
pub struct WpnServiceHandle {
    suppress_guard: Option<SuppressGuard>,
    datasink_guard: Option<DataSinkGuard>,
}

impl WpnServiceHandle {
    /// Starts the WPN notification service with `config` and delivers pure-Rust [`WpnEvent`]s to
    /// `on_event`.
    pub fn start(
        config: WpnServiceConfig,
        on_event: impl Fn(WpnEvent) + Send + Sync + 'static,
    ) -> Result<Self, String> {
        wpndb::install_badges_db_hooks();

        let suppress_guard = if config.suppress_native_banners {
            Some(SuppressGuard::engage()?)
        } else {
            if let Err(err) = suppress::check_and_restore_stale_marker(false) {
                shell_win32::log_warn(format!(
                    "wpn::start stale suppress marker self-check failed: {err}"
                ));
            }
            None
        };

        let datasink_guard =
            DataSinkGuard::start(config.remove_native_after_read, on_event)?;

        Ok(Self {
            suppress_guard,
            datasink_guard: Some(datasink_guard),
        })
    }

    /// Starts the WPN notification service backed by an unbounded `mpsc::Receiver<WpnEvent>`.
    pub fn start_channel(
        config: WpnServiceConfig,
    ) -> Result<(Self, mpsc::Receiver<WpnEvent>), String> {
        let (tx, rx) = mpsc::channel();
        let handle = Self::start(config, move |ev| {
            let _ = tx.send(ev);
        })?;
        Ok((handle, rx))
    }

    /// Returns the currently active notification transport mode.
    #[inline]
    pub fn mode(&self) -> WpnSourceMode {
        self.datasink_guard
            .as_ref()
            .map(DataSinkGuard::mode)
            .unwrap_or(WpnSourceMode::DirectoryFallback)
    }

    /// Returns `true` when the user originally had `NOC_GLOBAL_SETTING_TOASTS_ENABLED == 0`.
    /// When `true`, callers should route notifications to Notification Center without popping
    /// desktop toast banners.
    #[inline]
    pub fn user_originally_disabled(&self) -> bool {
        self.suppress_guard
            .as_ref()
            .is_some_and(SuppressGuard::user_originally_disabled)
    }

    /// Returns `true` while native Windows toast banners are suppressed by this handle.
    #[inline]
    pub fn is_native_suppressed(&self) -> bool {
        self.suppress_guard.is_some()
    }

    /// Explicitly stops event delivery and restores native Windows toast banners.
    pub fn stop(mut self) {
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        if let Some(ds) = self.datasink_guard.take() {
            ds.stop();
        }
        if let Some(sg) = self.suppress_guard.take() {
            let _ = sg.release();
        }
    }
}

impl Drop for WpnServiceHandle {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

#[cfg(test)]
mod tests {
    use shell_ui::{ToastPresentationDecision, ToastPresentationPolicy, ToastSuppressionReason};

    use super::*;

    #[test]
    fn query_user_notification_state_returns_valid_enum_and_wires_policy() {
        let quns = query_user_notification_state();
        assert!(
            (1..=7).contains(&quns),
            "SHQueryUserNotificationState returned unexpected code: {quns}"
        );

        // Verify 3.3 QUNS 3/4 + DND + user_originally_disabled routing against `ToastPresentationPolicy`.
        assert_eq!(
            ToastPresentationPolicy::from_quns(false, false, 3).evaluate(),
            ToastPresentationDecision::NotificationCenterOnly(
                ToastSuppressionReason::FullscreenOrPresentation
            )
        );
        assert_eq!(
            ToastPresentationPolicy::from_quns(false, false, 4).evaluate(),
            ToastPresentationDecision::NotificationCenterOnly(
                ToastSuppressionReason::FullscreenOrPresentation
            )
        );
        assert_eq!(
            ToastPresentationPolicy::from_quns(true, false, 5).evaluate(),
            ToastPresentationDecision::NotificationCenterOnly(ToastSuppressionReason::DoNotDisturb)
        );
        assert_eq!(
            ToastPresentationPolicy::from_quns(false, true, 5).evaluate(),
            ToastPresentationDecision::NotificationCenterOnly(
                ToastSuppressionReason::UserOriginallyDisabled
            )
        );
        assert_eq!(
            ToastPresentationPolicy::from_quns(false, false, 5).evaluate(),
            ToastPresentationDecision::ShowBannerAndStore
        );
    }
}

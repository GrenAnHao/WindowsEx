//! WPN takeover lifecycle handle and its pure-Rust notification DTOs.

use std::sync::mpsc;

use super::balloon::TrayBalloonCallbackTarget;
use super::datasink::DataSinkGuard;
use super::suppress::{self, SuppressGuard};
use super::wpndb;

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

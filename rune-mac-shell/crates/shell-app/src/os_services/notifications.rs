//! Dual-engine Windows Toast Notification service (`UserNotificationListener` + Action Center
//! `wpndatabase.db` metadata enrichment & fallback) with:
//! - Explicit idempotent `MtaComGuard::enter()` (`COINIT_MULTITHREADED`) on every worker.
//! - RAII Single-Flight `NOTIFICATIONS_BUSY: AtomicBool` + monotonic `NOTIFICATION_MUTATION_EPOCH`
//!   so stale in-flight refreshes never overwrite a newer clear/dismiss action.
//! - Persistent `NotificationDismissStore` (`%APPDATA%\rune-mac-shell\notifications_dismissed.json`)
//!   applied uniformly to BOTH `WinRtListener` and `ActionCenterDb` so "Clear All", group dismiss,
//!   and single dismiss NEVER bounce back even when Windows delays or restricts `ClearNotifications`.
//! - Multi-tier `48×48` straight-alpha RGBA icon extraction (`appLogoOverride` / `HandlerAssets.IconUri`
//!   -> WinRT `AppDisplayInfo::GetLogo` -> `shell:AppsFolder\<AUMID>` / `.exe` icon fallback).
//! - Native Windows activation flow (protocol URI -> `IApplicationActivationManager::ActivateApplication`
//!   with Toast `launch` args -> executable path launch).
//!
//! Responsibility split:
//! - [`types`]: pure-Rust notification DTOs, caps, and text/group-key normalization.
//! - [`dismiss_store`]: persistent JSON watermark + dismissed-ID store preventing bounce-back.
//! - [`icons`]: multi-tier straight-alpha `48×48` RGBA icon extraction & LRU-capped cache.
//! - [`wpn_history`]: shell-owned in-memory WPN history reducer & merger.
//! - [`listener`]: WinRT `UserNotificationListener` + `wpndatabase.db` reader & epoch-guarded mutations.
//! - [`activate`]: protocol URI & packaged AUMID notification activation.

mod activate;
mod dismiss_store;
mod icons;
mod listener;
mod types;
mod wpn_history;

pub use activate::{activate_system_notification_on_mta, looks_like_activation_uri};
pub use dismiss_store::{NotificationDismissStore, filter_dismissed_notifications};
pub use listener::{
    clear_all_system_notifications_async, current_notification_mutation_epoch,
    dismiss_system_notification_async, dismiss_system_notification_group_async,
    read_system_notifications_on_mta, read_system_notifications_snapshot_on_mta,
    refresh_system_notifications_async,
};
pub use types::{
    MAX_NOTIFICATION_ITEMS, NOTIFICATION_ICON_PX, NotificationDataSource, SystemNotificationItem,
    SystemNotificationsSnapshot,
};
pub use wpn_history::{
    apply_wpn_event_to_history, record_wpn_event_in_history, wpn_notification_to_system_item,
    wpn_notification_to_system_item_on_mta,
};

// Items shared with the test module (not part of the public API).
#[cfg(test)]
use shell_win32::current_windows_filetime;
#[cfg(test)]
use types::split_title_and_body;

#[cfg(test)]
mod tests;

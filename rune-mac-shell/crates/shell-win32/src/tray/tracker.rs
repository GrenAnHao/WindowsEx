//! Multi-tier background STA COM + `Shell_TrayWnd` proxy tray tracker, split by responsibility.
//!
//! - [`com_notify`]: `ITrayNotify` COM connections and `INotificationCb` vtable callbacks.
//! - [`controller`]: public [`TrayTracker`] controller handle, snapshot cache, and `Drop`.
//! - [`watchers`]: state refresh trigger, registry/WinEvent watchers, and tap event draining.
//! - [`worker`]: dedicated STA tracker worker thread, message/registry loops, and teardown.

mod com_notify;
mod controller;
mod watchers;
mod worker;

pub use com_notify::NotifyItem;
#[cfg(test)]
pub(in crate::tray) use com_notify::{
    NOTIFICATION_CB_VTBL, NotificationCbObject, TrayNotifyConnection, cb_release,
};
pub use controller::TrayTracker;

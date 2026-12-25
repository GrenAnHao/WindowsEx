//! Popover/Control Center/Notification Center/Apps Launcher/Window Fan overlay state,
//! hover machines, tooltip release scheduling, and notification-to-app activation matching.

mod apps_launcher;
mod notification_match;
mod notifications;
mod popover_flags;
mod settings_window;
mod window_fan;
mod window_preview_cache;

#[cfg(test)]
pub(super) use notification_match::{
    NotificationActivatePlan, match_dock_entry_for_notification, plan_notification_activation,
};
pub use window_fan::{
    WINDOW_FAN_MIN_WINDOWS, WINDOW_FAN_SEAM_GRACE_MS, WindowFanAction, WindowFanHoverMachine,
    WindowFanHoveredSlot, WindowFanTickInput,
};
pub(crate) use window_preview_cache::{WINDOW_FAN_THUMB_MAX_H, WINDOW_FAN_THUMB_MAX_W};
pub(in crate::state) use window_preview_cache::{
    WindowPreviewBackgroundCapturer, WindowPreviewCache,
};

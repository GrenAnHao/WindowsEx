//! Popover open indicators, media refresh request flag, and deferred tooltip release deadline.

use std::sync::atomic::Ordering;

use crate::state::dock::DOCK_POPOVER_OPEN_GLOBAL;
use crate::state::runtime::ShellRuntime;
use crate::watchdog::monotonic_now_ms;

impl ShellRuntime {
    /// Atomically publishes whether any `PopoverWindow` (and specifically a Dock-anchored popover)
    /// is currently open so the Dock Peek hysteresis loop never hides an active Dock context menu.
    #[allow(dead_code)]
    #[inline]
    pub fn set_popover_open(&self, open: bool, is_dock_popover: bool) {
        let dock_open = open && is_dock_popover;
        self.popover_open.store(open, Ordering::Release);
        self.dock_popover_open.store(dock_open, Ordering::Release);
        if !self.is_headless {
            DOCK_POPOVER_OPEN_GLOBAL.store(dock_open, Ordering::Release);
        }
    }

    /// Publishes whether the Control Center popover is currently open (read lock-free by the
    /// background MTA media & Volume HUD workers).
    #[inline]
    pub fn set_control_center_open(&self, open: bool) {
        self.is_control_center_open.store(open, Ordering::Release);
    }

    #[inline]
    pub fn is_control_center_open(&self) -> bool {
        self.is_control_center_open.load(Ordering::Acquire)
    }

    /// Publishes whether the standalone MenuBar Network Switcher popover is currently open.
    #[inline]
    pub fn set_network_menu_open(&self, open: bool) {
        self.is_network_menu_open.store(open, Ordering::Release);
    }

    #[inline]
    pub fn is_network_menu_open(&self) -> bool {
        self.is_network_menu_open.load(Ordering::Acquire)
    }

    /// Publishes whether the MenuBar Clock Notification Center popover is currently open.
    #[inline]
    pub fn set_notification_center_open(&self, open: bool) {
        self.is_notification_center_open
            .store(open, Ordering::Release);
    }

    #[inline]
    pub fn is_notification_center_open(&self) -> bool {
        self.is_notification_center_open.load(Ordering::Acquire)
    }

    /// Requests the background MTA status worker to refresh WinRT GSMTC media state immediately
    /// without ever blocking the STA UI thread.
    pub fn request_media_refresh(&self) {
        self.media_refresh_requested.store(true, Ordering::Release);
        let (lock, cv) = &*self.status_wake;
        if let Ok(mut woken) = lock.lock() {
            *woken = true;
            cv.notify_all();
        }
    }

    #[inline]
    pub fn take_media_refresh_requested(&self) -> bool {
        self.media_refresh_requested.swap(false, Ordering::AcqRel)
    }

    /// Schedules or clears the deferred tray-tooltip GPU SwapChain release deadline.
    #[inline]
    pub fn set_tooltip_release_delay(&self, delay_ms: Option<u64>) {
        let deadline = delay_ms
            .map(|d| monotonic_now_ms().saturating_add(d).max(1))
            .unwrap_or(0);
        self.tooltip_release_deadline_ms
            .store(deadline, Ordering::Release);
    }

    /// Returns `true` once when a scheduled deferred tooltip GPU release deadline has elapsed.
    #[inline]
    pub fn take_due_tooltip_release(&self) -> bool {
        let deadline = self.tooltip_release_deadline_ms.load(Ordering::Acquire);
        if deadline == 0 || monotonic_now_ms() < deadline {
            return false;
        }
        self.tooltip_release_deadline_ms
            .compare_exchange(deadline, 0, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    /// Returns `true` if any `PopoverWindow` is currently open.
    #[allow(dead_code)]
    #[inline]
    pub fn is_popover_open(&self) -> bool {
        self.popover_open.load(Ordering::Acquire)
    }

    /// Returns `true` if a Dock-anchored `PopoverWindow` (app or Recycle Bin context menu) is open.
    #[inline]
    pub fn is_dock_popover_open(&self) -> bool {
        self.dock_popover_open.load(Ordering::Acquire)
    }
}

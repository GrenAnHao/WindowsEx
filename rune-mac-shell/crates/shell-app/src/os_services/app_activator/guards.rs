//! Runtime debounce and main-window HWND cache guards for `app_activator`.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use super::identity::AppIdentityKey;

/// Cold-start single-flight debounce window (`2.5 s`) blocking accidental double-clicks before the
/// new process's first window appears on screen.
pub const PENDING_LAUNCH_DEBOUNCE: Duration = Duration::from_millis(2500);
/// Hardware middle-click scroll-wheel micro-switch debounce (`300 ms`).
pub const MIDDLE_CLICK_DEBOUNCE: Duration = Duration::from_millis(300);

/// Cached verified main top-level window `(hwnd, pid)` recorded while the window was visible.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MainWindowRecord {
    pub hwnd: isize,
    pub pid: u32,
}

/// Per-application memory of the most recent verified visible main window.
///
/// Intentionally retained across close-to-tray (`SW_HIDE`) transitions so the next Dock/Launcher
/// activation restores the exact main window without guessing among hidden helper windows.
#[derive(Debug, Default)]
pub struct MainWindowMemory {
    by_key: HashMap<AppIdentityKey, MainWindowRecord>,
}

impl MainWindowMemory {
    /// Records `(hwnd, pid)` for each key in `keys`.
    pub fn record_visible_main_window(&mut self, keys: &[AppIdentityKey], hwnd: isize, pid: u32) {
        if hwnd == 0 || pid == 0 {
            return;
        }
        let rec = MainWindowRecord { hwnd, pid };
        for key in keys {
            if !key.is_empty() {
                self.by_key.insert(key.clone(), rec);
            }
        }
    }

    /// Returns the most recently cached main window record matching any alias in `keys`.
    pub fn lookup(&self, keys: &[AppIdentityKey]) -> Option<MainWindowRecord> {
        for key in keys {
            if let Some(&rec) = self.by_key.get(key) {
                return Some(rec);
            }
        }
        None
    }

    /// Evicts any cached entries pointing to destroyed `hwnd`.
    pub fn invalidate_hwnd(&mut self, hwnd: isize) {
        if hwnd == 0 {
            return;
        }
        self.by_key.retain(|_, rec| rec.hwnd != hwnd);
    }
}

/// Cold-start single-flight debounce guard suppressing repeated spawns for [`PENDING_LAUNCH_DEBOUNCE`]
/// (`2.5 s`) until either the window appears or the timer expires.
#[derive(Debug, Default)]
pub struct PendingLaunchGuard {
    in_flight: HashMap<AppIdentityKey, Instant>,
}

impl PendingLaunchGuard {
    /// Attempts to acquire the cold-launch lock across `keys` at `now`.
    ///
    /// Returns `false` if any key in `keys` is already within the `2.5 s` debounce window.
    pub fn try_acquire_any(&mut self, keys: &[AppIdentityKey], now: Instant) -> bool {
        self.prune_expired(now);
        for k in keys {
            if let Some(&started_at) = self.in_flight.get(k)
                && now.saturating_duration_since(started_at) < PENDING_LAUNCH_DEBOUNCE
            {
                return false;
            }
        }
        for k in keys {
            if !k.is_empty() {
                self.in_flight.insert(k.clone(), now);
            }
        }
        true
    }

    /// Clears debounce locks early once a visible window for the application appears on screen.
    pub fn clear_keys(&mut self, keys: &[AppIdentityKey]) {
        for k in keys {
            self.in_flight.remove(k);
        }
    }

    /// Evicts expired debounce entries older than [`PENDING_LAUNCH_DEBOUNCE`].
    pub fn prune_expired(&mut self, now: Instant) {
        self.in_flight
            .retain(|_, &mut started_at| now.saturating_duration_since(started_at) < PENDING_LAUNCH_DEBOUNCE);
    }

    /// Clones active debounce entries matching `keys` into an isolated `PendingLaunchGuard`
    /// snapshot so background wake steps never hold the runtime mutex while executing Win32 calls.
    pub fn snapshot_for_keys(&mut self, keys: &[AppIdentityKey], now: Instant) -> Self {
        self.prune_expired(now);
        let mut out = Self::default();
        for k in keys {
            if let Some(&started_at) = self.in_flight.get(k) {
                out.in_flight.insert(k.clone(), started_at);
            }
        }
        out
    }
}

/// Hardware scroll-wheel middle-click debounce guard (`300 ms`) preventing accidental double spawns.
#[derive(Debug, Default)]
pub struct MiddleClickDebounceGuard {
    last_clicks: HashMap<AppIdentityKey, Instant>,
}

impl MiddleClickDebounceGuard {
    /// Returns `true` and records `now` if none of `keys` was middle-clicked within
    /// [`MIDDLE_CLICK_DEBOUNCE`] (`300 ms`).
    pub fn try_accept(&mut self, keys: &[AppIdentityKey], now: Instant) -> bool {
        self.last_clicks
            .retain(|_, &mut ts| now.saturating_duration_since(ts) < MIDDLE_CLICK_DEBOUNCE);
        for k in keys {
            if let Some(&prev) = self.last_clicks.get(k)
                && now.saturating_duration_since(prev) < MIDDLE_CLICK_DEBOUNCE
            {
                return false;
            }
        }
        for k in keys {
            if !k.is_empty() {
                self.last_clicks.insert(k.clone(), now);
            }
        }
        true
    }
}

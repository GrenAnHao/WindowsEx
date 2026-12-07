//! Dock attention peeks, `HSHELL_FLASH` bounce debouncing, launch bounce reconciliation,
//! and snapshot window sequence reconciliation.

use std::sync::atomic::Ordering;

use shell_win32::{DockSnapshot, WindowFlashEvent};

use crate::state::runtime::ShellRuntime;
use crate::watchdog::monotonic_now_ms;

/// Per-application debounce interval (`5.0 s`) for incoming `HSHELL_FLASH` attention bounces.
pub const FLASH_ATTENTION_DEBOUNCE_MS: u64 = 5_000;
/// Temporary auto-hide peek duration (`5500 ms`) when a background app flashes on an auto-hidden Dock.
#[allow(dead_code)]
pub const FLASH_ATTENTION_PEEK_MS: u64 = 5_500;

/// Returns `true` when dropping files onto a Dock app icon should trigger a cold-launch bounce
/// (strictly when the target app is not yet running and `Reduce Motion` is disabled).
#[inline]
pub const fn should_trigger_drop_launch_bounce(is_running: bool, reduce_motion: bool) -> bool {
    !is_running && !reduce_motion
}

impl ShellRuntime {
    /// Temporarily peeks an auto-hidden Dock for `duration_ms` (e.g. `5500 ms` on `HSHELL_FLASH`).
    #[allow(dead_code)]
    pub fn peek_dock_for_ms(&self, duration_ms: u64) {
        self.peek_dock_for_ms_at(monotonic_now_ms(), duration_ms);
    }

    /// Deterministic timestamped variant of [`Self::peek_dock_for_ms`] for unit tests.
    pub fn peek_dock_for_ms_at(&self, now_ms: u64, duration_ms: u64) {
        let deadline = now_ms.saturating_add(duration_ms).max(1);
        let mut prev = self
            .dock_attention
            .dock_attention_peek_until_ms
            .load(Ordering::Acquire);
        while deadline > prev {
            match self
                .dock_attention
                .dock_attention_peek_until_ms
                .compare_exchange_weak(prev, deadline, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => break,
                Err(actual) => prev = actual,
            }
        }
    }

    /// Returns `true` while a temporary attention-bounce peek window is still active at `now_ms`.
    #[inline]
    #[allow(dead_code)]
    pub fn is_dock_attention_peek_active(&self, now_ms: u64) -> bool {
        let until = self
            .dock_attention
            .dock_attention_peek_until_ms
            .load(Ordering::Acquire);
        until != 0 && now_ms < until
    }

    /// Handles an incoming exact `HSHELL_FLASH` (`0x8006`) event with `5.0 s` per-app debounce,
    /// fullscreen / foreground / `Reduce Motion` suppression, and single-icon `580 ms` attention
    /// bounce (when hidden, only the flashing icon hops above the bottom edge without popping the Dock pill).
    pub fn handle_window_flash_event(&self, ev: &WindowFlashEvent) -> bool {
        self.handle_window_flash_event_at(ev, monotonic_now_ms())
    }

    /// Deterministic timestamped variant of [`Self::handle_window_flash_event`] for unit tests.
    pub fn handle_window_flash_event_at(&self, ev: &WindowFlashEvent, now_ms: u64) -> bool {
        if self.effective_reduce_motion() || self.fullscreen_active.load(Ordering::Acquire) {
            return false;
        }
        let target_entry = {
            let entries = self
                .dock_entries
                .read()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(ref id) = ev.app_id {
                entries
                    .iter()
                    .find(|e| e.app_id == *id || e.app_id.eq_ignore_ascii_case(id))
                    .cloned()
            } else if ev.hwnd != 0 {
                entries
                    .iter()
                    .find(|e| {
                        e.hwnds.contains(&ev.hwnd) || e.windows.iter().any(|w| w.hwnd == ev.hwnd)
                    })
                    .cloned()
            } else {
                None
            }
        };
        let Some(entry) = target_entry else {
            return false;
        };
        if entry.is_active
            || (ev.hwnd != 0 && self.active_foreground_hwnd.load(Ordering::Acquire) == ev.hwnd)
        {
            return false;
        }

        let key = entry.app_id.trim().to_ascii_lowercase();
        if key.is_empty() {
            return false;
        }
        {
            let mut debounce = self
                .dock_attention
                .flash_debounce_ms
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(&last_ms) = debounce.get(&key)
                && now_ms.saturating_sub(last_ms) < FLASH_ATTENTION_DEBOUNCE_MS
            {
                return false;
            }
            debounce.insert(key, now_ms);
        }

        let app_id_ui = entry.app_id.clone();
        self.dock_handle.update(move |state, _| {
            let _ = state.start_attention_bounce_for_app(&app_id_ui);
        });
        self.wake_dock_surface();
        true
    }

    /// Marks `app_id` as waiting for its first visible window so `WindowTracker` stops its Dock
    /// launch bounce immediately once a window appears.
    pub fn mark_app_launch_bouncing(&self, app_id: &str, bouncing: bool) {
        let key = app_id.trim().to_ascii_lowercase();
        if key.is_empty() {
            return;
        }
        let mut guard = self
            .dock_attention
            .pending_bounce_apps
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if bouncing {
            guard.insert(key);
        } else {
            guard.remove(&key);
        }
    }

    /// Updates MRU window tracking from `snap` and returns any bouncing Dock indices whose app now
    /// has a visible window so `DockState::stop_bounce(idx)` can complete smoothly.
    #[allow(dead_code)]
    pub fn reconcile_dock_snapshot(&self, snap: &DockSnapshot) -> Vec<usize> {
        self.record_visible_main_windows_from_snapshot(snap);
        if let Ok(mut tracker) = self.window_seq_tracker.lock() {
            tracker.observe_snapshot(snap);
        }
        let mut stop_indices = Vec::new();
        let mut guard = self
            .dock_attention
            .pending_bounce_apps
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if guard.is_empty() {
            return stop_indices;
        }
        for (idx, app) in snap.apps.iter().enumerate() {
            let key = app.app_id.trim().to_ascii_lowercase();
            let has_visible = app.is_running
                && (!app.windows.is_empty() || !app.hwnds.is_empty())
                && (app.windows.is_empty() || app.windows.iter().any(|w| !w.is_minimized));
            if has_visible && guard.remove(&key) {
                stop_indices.push(idx);
            }
        }
        stop_indices
    }

    /// Tombstone-safe variant of [`Self::reconcile_dock_snapshot`] returning stable `app_id`s so
    /// callers resolve live visual indices via `DockState::find_live_app_index(&app_id)`.
    pub fn reconcile_dock_snapshot_app_ids(&self, snap: &DockSnapshot) -> Vec<String> {
        self.record_visible_main_windows_from_snapshot(snap);
        if let Ok(mut tracker) = self.window_seq_tracker.lock() {
            tracker.observe_snapshot(snap);
        }
        let mut stop_app_ids = Vec::new();
        let mut guard = self
            .dock_attention
            .pending_bounce_apps
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if guard.is_empty() {
            return stop_app_ids;
        }
        for app in &snap.apps {
            let key = app.app_id.trim().to_ascii_lowercase();
            let has_visible = app.is_running
                && (!app.windows.is_empty() || !app.hwnds.is_empty())
                && (app.windows.is_empty() || app.windows.iter().any(|w| !w.is_minimized));
            if has_visible && guard.remove(&key) {
                stop_app_ids.push(app.app_id.clone());
            }
        }
        stop_app_ids
    }
}

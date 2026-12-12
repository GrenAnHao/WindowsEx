//! Home Indicator registration, cursor samples, worker condvar wakeups, and About PC cache.

use std::sync::atomic::Ordering;
use std::time::Duration;

use shell_win32::{AboutPcInfo, get_about_pc_summary};

use super::types::{HomeIndicatorWakeRequest, ShellRuntime};

impl ShellRuntime {
    /// Publishes the latest Dock hide progress (`0.0 = expanded .. 1.0 = retracted`) from `DockState`.
    #[inline]
    pub fn set_dock_hide_progress(&self, progress: f32) {
        let clamped = if progress.is_finite() {
            progress.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.home_indicator
            .dock_hide_progress_bits
            .store(clamped.to_bits(), Ordering::Release);
    }

    /// Returns the latest published Dock hide progress (`0.0 = expanded .. 1.0 = retracted`).
    #[inline]
    pub fn dock_hide_progress(&self) -> f32 {
        f32::from_bits(
            self.home_indicator
                .dock_hide_progress_bits
                .load(Ordering::Acquire),
        )
    }

    /// Registers a per-monitor `HomeIndicator` overlay `HWND` and includes it in `own_hwnds`.
    pub fn register_home_indicator_hwnd(&self, monitor_id: isize, hwnd: isize) {
        if hwnd == 0 {
            return;
        }
        self.register_own_hwnd(hwnd);
        self.home_indicator
            .home_indicator_hwnds
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(monitor_id, hwnd);
        self.sync_stage_manager_anchors();
    }

    /// Unregisters a per-monitor `HomeIndicator` overlay `HWND` from tracking and `own_hwnds`.
    pub fn unregister_home_indicator_hwnd(&self, monitor_id: isize, hwnd: isize) {
        let mut guard = self
            .home_indicator
            .home_indicator_hwnds
            .write()
            .unwrap_or_else(|e| e.into_inner());
        if guard.get(&monitor_id).copied() == Some(hwnd) || hwnd == 0 {
            guard.remove(&monitor_id);
        }
        drop(guard);
        if hwnd != 0 {
            self.unregister_own_hwnd(hwnd);
        }
        self.sync_stage_manager_anchors();
    }

    /// Returns a snapshot of `(monitor_id, hwnd)` for all mounted `HomeIndicator` windows.
    pub fn all_home_indicator_hwnds_with_monitors(&self) -> Vec<(isize, isize)> {
        self.home_indicator
            .home_indicator_hwnds
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(&hmon, &hwnd)| (hmon, hwnd))
            .collect()
    }

    /// Publishes the latest physical cursor sample `(x_px, y_px, monotonic_ms)` for velocity checks.
    pub fn publish_cursor_sample(&self, x_px: i32, y_px: i32, now_ms: u64) {
        self.home_indicator
            .last_cursor_sample_x
            .store(x_px, Ordering::Relaxed);
        self.home_indicator
            .last_cursor_sample_y
            .store(y_px, Ordering::Relaxed);
        self.home_indicator
            .last_cursor_sample_ms
            .store(now_ms, Ordering::Release);
        self.home_indicator
            .last_cursor_sample_valid
            .store(true, Ordering::Release);
    }

    /// Returns the latest published cursor sample `(x_px, y_px, monotonic_ms)` if initialized.
    pub fn last_cursor_sample(&self) -> Option<(i32, i32, u64)> {
        if !self
            .home_indicator
            .last_cursor_sample_valid
            .load(Ordering::Acquire)
        {
            return None;
        }
        let ms = self
            .home_indicator
            .last_cursor_sample_ms
            .load(Ordering::Acquire);
        let x = self
            .home_indicator
            .last_cursor_sample_x
            .load(Ordering::Relaxed);
        let y = self
            .home_indicator
            .last_cursor_sample_y
            .load(Ordering::Relaxed);
        Some((x, y, ms))
    }

    /// Queues an immediate Home Indicator Dock wake/cross-monitor recall request and wakes the
    /// background poller immediately.
    pub fn request_home_indicator_dock_wake(&self, monitor_id: isize, now_ms: u64) {
        *self
            .home_indicator
            .pending_home_indicator_wake
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(HomeIndicatorWakeRequest { monitor_id, now_ms });
        self.notify_autohide_poller();
    }

    /// Consumes the pending Home Indicator Dock wake/cross-monitor recall request, if any.
    pub fn take_pending_home_indicator_dock_wake(&self) -> Option<HomeIndicatorWakeRequest> {
        self.home_indicator
            .pending_home_indicator_wake
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    /// Wakes the auto-hide / fullscreen poller early (e.g. on instant `HomeIndicator` hit or shutdown).
    pub fn notify_autohide_poller(&self) {
        let (lock, cv) = &*self.home_indicator.autohide_wake;
        if let Ok(mut woken) = lock.lock() {
            *woken = true;
            cv.notify_all();
        }
    }

    /// Sleeps up to `timeout` on the auto-hide poller `Condvar` until woken by an instant trigger.
    pub fn wait_autohide_poller_tick(&self, timeout: Duration) {
        let (lock, cv) = &*self.home_indicator.autohide_wake;
        if let Ok(mut woken) = lock.lock() {
            if !*woken {
                let (guard, _) = cv
                    .wait_timeout(woken, timeout)
                    .unwrap_or_else(|e| e.into_inner());
                woken = guard;
            }
            *woken = false;
        }
    }

    /// Wakes the status worker early (e.g. during shutdown).
    pub fn notify_status_worker(&self) {
        let (lock, cv) = &*self.status_wake;
        if let Ok(mut woken) = lock.lock() {
            *woken = true;
            cv.notify_all();
        }
    }

    /// Sleeps up to `timeout` on the status worker `Condvar` until woken by
    /// `request_media_refresh` or `notify_status_worker`.
    pub fn wait_status_tick(&self, timeout: Duration) {
        let (lock, cv) = &*self.status_wake;
        if let Ok(mut woken) = lock.lock() {
            if !*woken {
                let (guard, _) = cv
                    .wait_timeout(woken, timeout)
                    .unwrap_or_else(|e| e.into_inner());
                woken = guard;
            }
            *woken = false;
        }
    }

    /// Pre-warms static OS/CPU/RAM/DXGI GPU telemetry off the UI thread.
    pub fn warm_about_pc_cache(&self) {
        let _ = self
            .core_flags
            .about_pc_cache
            .get_or_init(get_about_pc_summary);
    }

    /// Returns cached About This PC hardware info without blocking the UI thread on DXGI.
    pub fn cached_about_pc_info(&self) -> AboutPcInfo {
        self.core_flags
            .about_pc_cache
            .get_or_init(get_about_pc_summary)
            .clone()
    }
}

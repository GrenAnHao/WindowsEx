//! Window Fan hover-dwell & seam-crossing state machine plus ShellRuntime thumbnail request tracking.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, Mutex};

use shell_ui::RgbaImage;
use shell_win32::{DockAppEntry, WindowBgraSnapshot};

use crate::state::runtime::ShellRuntime;

/// Minimum open window count on a running Dock app required to summon [`PopoverContent::WindowFan`].
pub const WINDOW_FAN_MIN_WINDOWS: usize = 1;

/// Seam-crossing grace duration (ms) keeping an open Window Fan alive while the pointer travels
/// vertically across the gap between the Dock icon and the Window Fan card.
pub const WINDOW_FAN_SEAM_GRACE_MS: u64 = 150;

/// Snapshot of a Dock slot currently under the pointer for Window Fan hover-dwell tracking.
#[derive(Debug, Clone, PartialEq)]
pub struct WindowFanHoveredSlot {
    pub monitor_hmonitor: isize,
    pub app_id: String,
    pub window_count: usize,
    pub anchor_x_dip: f32,
}

/// Pure tick input for [`WindowFanHoverMachine`].
#[derive(Debug, Clone, PartialEq)]
pub struct WindowFanTickInput {
    pub now_ms: u64,
    pub dwell_ms: u64,
    pub hovered_slot: Option<WindowFanHoveredSlot>,
    pub cursor_in_fan_card: bool,
    pub suppressed_by_ui: bool,
}

/// Output action produced by [`WindowFanHoverMachine::tick`].
#[derive(Debug, Clone, PartialEq)]
pub enum WindowFanAction {
    None,
    Open {
        monitor_hmonitor: isize,
        app_id: String,
        anchor_x_dip: f32,
    },
    Close,
}

/// Deterministic hover-dwell & seam-crossing state machine for the Dock Window Fan:
/// - Triggers at most once per hover visit after `dwell_ms` (default `400 ms`) when `window_count >= 1`.
/// - Never triggers for non-running / zero-window (`0`) icons.
/// - Enforces `150 ms` seam-crossing grace between the Dock slot and the open Window Fan card.
/// - Immediately suppresses & closes on drag start, context menu open, Dock click, or `Escape`,
///   and never reopens until the pointer leaves that icon slot and re-enters.
#[derive(Debug, Default)]
pub struct WindowFanHoverMachine {
    hovered_key: Option<(isize, String)>,
    dwell_started_ms: Option<u64>,
    shown_for_visit: bool,
    suppressed_for_visit: bool,
    active_fan: Option<(isize, String)>,
    seam_left_ms: Option<u64>,
}

impl WindowFanHoverMachine {
    pub fn new() -> Self {
        Self::default()
    }

    /// Marks the Window Fan as currently open for `(monitor_hmonitor, app_id)`.
    pub fn mark_opened(&mut self, monitor_hmonitor: isize, app_id: String) {
        self.active_fan = Some((monitor_hmonitor, app_id.clone()));
        self.hovered_key = Some((monitor_hmonitor, app_id));
        self.shown_for_visit = true;
        self.seam_left_ms = None;
    }

    /// Dismisses any active Window Fan and suppresses reopening for the remainder of the current
    /// hover visit until the pointer leaves the hovered slot and re-enters.
    pub fn dismiss_and_suppress_visit(&mut self) {
        self.active_fan = None;
        self.seam_left_ms = None;
        self.dwell_started_ms = None;
        self.suppressed_for_visit = true;
    }

    /// Returns `(monitor_hmonitor, app_id)` while a Window Fan is currently open.
    pub fn active_fan(&self) -> Option<(isize, &str)> {
        self.active_fan
            .as_ref()
            .map(|(hmon, id)| (*hmon, id.as_str()))
    }

    /// Advances the hover-dwell & seam-crossing state machine for `input`.
    pub fn tick(&mut self, input: WindowFanTickInput) -> WindowFanAction {
        let multi_hover = input
            .hovered_slot
            .as_ref()
            .filter(|slot| slot.window_count >= WINDOW_FAN_MIN_WINDOWS);
        let hovered_pair = multi_hover.map(|slot| (slot.monitor_hmonitor, slot.app_id.clone()));

        if input.suppressed_by_ui {
            let was_open = self.active_fan.is_some();
            self.active_fan = None;
            self.seam_left_ms = None;
            self.dwell_started_ms = None;
            if hovered_pair.is_some() {
                self.hovered_key = hovered_pair;
                self.suppressed_for_visit = true;
            } else {
                self.hovered_key = None;
                self.shown_for_visit = false;
                self.suppressed_for_visit = false;
            }
            return if was_open {
                WindowFanAction::Close
            } else {
                WindowFanAction::None
            };
        }

        if let Some(ref active) = self.active_fan {
            let on_active_slot = hovered_pair.as_ref() == Some(active);
            if input.cursor_in_fan_card || on_active_slot {
                self.seam_left_ms = None;
                return WindowFanAction::None;
            }

            // Switching directly onto a *different* multi-window Dock slot closes the old fan
            // immediately and starts dwelling on the newly hovered app.
            if let Some(slot) = multi_hover {
                let next_key = (slot.monitor_hmonitor, slot.app_id.clone());
                if next_key != *active {
                    self.active_fan = None;
                    self.seam_left_ms = None;
                    self.hovered_key = Some(next_key);
                    self.dwell_started_ms = Some(input.now_ms);
                    self.shown_for_visit = false;
                    self.suppressed_for_visit = false;
                    return WindowFanAction::Close;
                }
            }

            let left_at = *self.seam_left_ms.get_or_insert(input.now_ms);
            if input.now_ms.saturating_sub(left_at) >= WINDOW_FAN_SEAM_GRACE_MS {
                self.active_fan = None;
                self.seam_left_ms = None;
                if hovered_pair.is_none() {
                    self.hovered_key = None;
                    self.dwell_started_ms = None;
                    self.shown_for_visit = false;
                    self.suppressed_for_visit = false;
                }
                return WindowFanAction::Close;
            }
            return WindowFanAction::None;
        }

        // No active Window Fan: evaluate hover dwell on multi-window Dock icons.
        let Some(slot) = multi_hover else {
            self.hovered_key = None;
            self.dwell_started_ms = None;
            self.shown_for_visit = false;
            self.suppressed_for_visit = false;
            return WindowFanAction::None;
        };

        let key = (slot.monitor_hmonitor, slot.app_id.clone());
        if self.hovered_key.as_ref() != Some(&key) {
            self.hovered_key = Some(key);
            self.dwell_started_ms = Some(input.now_ms);
            self.shown_for_visit = false;
            self.suppressed_for_visit = false;
            return WindowFanAction::None;
        }

        if self.shown_for_visit || self.suppressed_for_visit {
            return WindowFanAction::None;
        }

        let started = *self.dwell_started_ms.get_or_insert(input.now_ms);
        if input.now_ms.saturating_sub(started) >= input.dwell_ms {
            self.shown_for_visit = true;
            self.active_fan = Some((slot.monitor_hmonitor, slot.app_id.clone()));
            self.seam_left_ms = None;
            return WindowFanAction::Open {
                monitor_hmonitor: slot.monitor_hmonitor,
                app_id: slot.app_id.clone(),
                anchor_x_dip: slot.anchor_x_dip,
            };
        }

        WindowFanAction::None
    }
}

impl ShellRuntime {
    pub(crate) fn notify_window_fan_stream_wake(&self) {
        let (lock, cvar) = &*self.window_fan.fan_stream_wake;
        let mut seq = lock.lock().unwrap_or_else(|e| e.into_inner());
        *seq = seq.wrapping_add(1);
        drop(seq);
        cvar.notify_all();
    }

    pub(crate) fn window_fan_stream_wake(&self) -> Arc<(Mutex<u64>, Condvar)> {
        Arc::clone(&self.window_fan.fan_stream_wake)
    }

    /// Returns the currently hovered `WindowFan` card `HWND` (`0` when no card is hovered).
    #[inline]
    pub fn hovered_window_fan_hwnd(&self) -> isize {
        self.window_fan.hovered_fan_hwnd.load(Ordering::Acquire)
    }

    /// Allocates a new monotonically increasing Window Fan thumbnail request ID.
    pub fn next_fan_request_id(&self) -> u64 {
        let id = self
            .window_fan
            .fan_request_id
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1);
        self.notify_window_fan_stream_wake();
        id
    }

    /// Invalidates all in-flight Window Fan thumbnail requests by advancing the monotonic ID.
    pub fn invalidate_fan_requests(&self) -> u64 {
        self.next_fan_request_id()
    }

    /// Returns the latest active Window Fan thumbnail request ID.
    #[inline]
    pub fn current_fan_request_id(&self) -> u64 {
        self.window_fan.fan_request_id.load(Ordering::Acquire)
    }

    /// Advances the Window Fan hover-dwell & seam-crossing state machine.
    #[allow(dead_code)]
    pub fn tick_window_fan(&self, input: WindowFanTickInput) -> WindowFanAction {
        self.window_fan
            .window_fan_machine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .tick(input)
    }

    /// Records that a Window Fan has opened for `(monitor_hmonitor, app_id)`.
    pub fn mark_window_fan_opened(&self, monitor_hmonitor: isize, app_id: String) {
        self.window_fan
            .window_fan_machine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .mark_opened(monitor_hmonitor, app_id);
    }

    /// Dismisses any active Window Fan visit, exits any active DWM Aero Peek session, advances
    /// `fan_request_id` to cancel stale background thumbnail jobs, and suppresses reopening while
    /// the pointer stays stationary on that icon.
    pub fn dismiss_window_fan_visit(&self) {
        self.clear_window_fan_live_peek();
        let _ = self.invalidate_fan_requests();
        self.window_fan
            .window_fan_machine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .dismiss_and_suppress_visit();
    }

    /// Synchronizes native DWM Window Live Preview (`DwmpActivateLivePreview`) with the currently
    /// hovered `WindowFan` preview card (`target = Some((hwnd, is_minimized))`), or deactivates
    /// peek when `target` is `None`. Updates `hovered_window_fan_hwnd` even in headless mode so
    /// live thumbnail stream tiering stays testable.
    pub fn sync_window_fan_live_peek(&self, target: Option<(isize, bool)>) {
        let target_hwnd = target.map(|(hwnd, _)| hwnd).filter(|&h| h != 0);
        let prev = self
            .window_fan
            .hovered_fan_hwnd
            .swap(target_hwnd.unwrap_or(0), Ordering::AcqRel);
        if prev != target_hwnd.unwrap_or(0) {
            self.notify_window_fan_stream_wake();
        }
        if self.is_headless {
            return;
        }
        let pop_hwnd = self.popover_hwnd();
        let topmost_hwnd = if pop_hwnd != 0 {
            pop_hwnd
        } else {
            self.dock_hwnd()
        };
        let _ = self
            .window_fan
            .live_peek
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .sync_target(target_hwnd, topmost_hwnd);
    }

    /// Deactivates any active DWM Window Live Preview session owned by `WindowFan` (resetting
    /// in-memory session state without Win32 calls when `self.is_headless` is `true`).
    pub fn clear_window_fan_live_peek(&self) {
        if self.window_fan.hovered_fan_hwnd.swap(0, Ordering::AcqRel) != 0 {
            self.notify_window_fan_stream_wake();
        }
        let mut guard = self
            .window_fan
            .live_peek
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if self.is_headless {
            guard.reset_local();
        } else {
            let _ = guard.clear();
        }
    }

    /// Claims a temporarily peek-woken minimized window on card click so closing the `WindowFan`
    /// keeps it restored in place instead of re-minimizing it.
    pub fn commit_window_fan_peek_restore(&self, hwnd: isize) -> bool {
        if self.window_fan.hovered_fan_hwnd.swap(0, Ordering::AcqRel) != 0 {
            self.notify_window_fan_stream_wake();
        }
        let mut guard = self
            .window_fan
            .live_peek
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if self.is_headless {
            guard.commit_woken_local(hwnd)
        } else {
            guard.commit_woken_target(hwnd)
        }
    }

    /// Returns `(monitor_hmonitor, app_id)` if a Window Fan is currently active.
    #[allow(dead_code)]
    pub fn active_window_fan_target(&self) -> Option<(isize, String)> {
        self.window_fan
            .window_fan_machine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .active_fan()
            .map(|(h, id)| (h, id.to_string()))
    }

    pub(crate) fn refresh_window_fan_minimized_from_bgra(
        &self,
        hwnd: isize,
        snap: &WindowBgraSnapshot,
    ) -> Option<RgbaImage> {
        self.window_fan.preview_cache.store_bgra_snapshot(hwnd, snap)
    }

    pub fn peek_window_fan_preview(&self, hwnd: isize) -> Option<(RgbaImage, u16)> {
        self.window_fan
            .preview_cache
            .peek(hwnd)
            .map(|entry| (entry.image, entry.aspect_ratio_milli))
    }

    pub fn store_window_fan_preview(&self, hwnd: isize, pid: u32, image: RgbaImage) {
        self.window_fan.preview_cache.store_rgba(hwnd, pid, image);
    }

    pub fn store_window_fan_preview_from_bgra(&self, hwnd: isize, snap: &WindowBgraSnapshot) {
        let _ = self.window_fan.preview_cache.store_bgra_snapshot(hwnd, snap);
    }

    pub fn prune_dead_window_fan_previews(&self) {
        self.window_fan.preview_cache.prune_dead();
    }

    pub fn schedule_window_fan_preview_capture(&self, hwnd: isize) {
        self.window_fan
            .preview_capturer
            .schedule(hwnd, &self.window_fan.preview_cache);
    }

    pub fn warm_visible_window_fan_previews_once(&self, apps: &[DockAppEntry]) {
        if apps.is_empty()
            || self
                .window_fan
                .preview_warmed_once
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
        {
            return;
        }
        let mut scheduled = 0usize;
        for entry in apps {
            for w in &entry.windows {
                if !w.is_minimized && w.hwnd != 0 {
                    self.schedule_window_fan_preview_capture(w.hwnd);
                    scheduled += 1;
                    if scheduled >= 8 {
                        return;
                    }
                }
            }
        }
    }
}

//! Millisecond cold-start instrumentation, atomic Frame-0 handoff coordinator, and post-startup
//! main-thread stall tracker (`Req 2` & `Req 7`).
//!
//! Records wall-clock microsecond offsets from the very first instruction of `fn main()` for:
//! - `t_wgpu_ready`
//! - `t_menubar_first_frame`
//! - `t_dock_first_frame`
//! - `t_native_tray_hidden`
//! - `max_frame_stall_ms` (maximum main-thread UI callback duration observed after Dock Frame 0)
//!
//! All hot-path recordings are lock-free (`AtomicU64` / `AtomicBool`) so Frame 0 and steady-state
//! rendering incur zero mutex contention or disk I/O.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

/// Sentinel stored in [`AtomicU64`] timestamp slots before a milestone has occurred.
const UNSET_US: u64 = u64::MAX;

/// Snapshot of cold-start millisecond telemetry milestones and post-Frame-0 main-thread stalls.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StartupMetricsSnapshot {
    pub t_wgpu_ready_ms: Option<f64>,
    pub t_menubar_first_frame_ms: Option<f64>,
    pub t_dock_first_frame_ms: Option<f64>,
    pub t_native_tray_hidden_ms: Option<f64>,
    pub native_tray_hide_skipped: bool,
    pub max_frame_stall_ms: f64,
}

impl StartupMetricsSnapshot {
    /// Returns `true` when the atomic Frame-0 handoff ordering invariant holds:
    /// `t_dock_first_frame <= t_native_tray_hidden` (native Windows taskbar is NEVER hidden before
    /// the Dock has presented Frame 0).
    pub fn handoff_order_valid(&self) -> bool {
        match (self.t_dock_first_frame_ms, self.t_native_tray_hidden_ms) {
            (Some(dock_ms), Some(tray_ms)) => dock_ms <= tray_ms,
            _ => false,
        }
    }

    /// Formats a structured single-line diagnostic summary suitable for `%TEMP%\rune-mac-shell.log`
    /// and stdout (`--startup-metrics` / `--benchmark-startup`).
    pub fn format_log_line(&self) -> String {
        fn fmt_opt(v: Option<f64>) -> String {
            match v {
                Some(ms) => format!("{ms:.2}"),
                None => "none".to_string(),
            }
        }
        format!(
            "[startup-metrics] t_wgpu_ready_ms={} t_menubar_first_frame_ms={} t_dock_first_frame_ms={} t_native_tray_hidden_ms={} max_frame_stall_ms={:.2} handoff_order_ok={} native_tray_hide_skipped={}",
            fmt_opt(self.t_wgpu_ready_ms),
            fmt_opt(self.t_menubar_first_frame_ms),
            fmt_opt(self.t_dock_first_frame_ms),
            fmt_opt(self.t_native_tray_hidden_ms),
            self.max_frame_stall_ms,
            self.handoff_order_valid(),
            self.native_tray_hide_skipped,
        )
    }
}

/// Action returned by [`AtomicStartupHandoff::on_dock_frame_presented`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartupHandoffAction {
    /// Dock Frame 0 just finished `surface.present()` for the first time: immediately execute
    /// `ExplorerGuard::hide_taskbars_now()` and start deferred post-Frame-0 services.
    TriggerDeferredHideAndBootstrap,
    /// Subsequent frame (`Frame >= 1`): fast-path no-op.
    AlreadyCompleted,
}

/// Pure, lock-free startup telemetry & atomic Dock-Frame-0 -> Native-Taskbar-Hide state machine.
///
/// Guarantees by construction that `record_native_tray_hidden` only follows
/// `on_dock_frame_presented` and that `TriggerDeferredHideAndBootstrap` fires at most once.
pub struct StartupTelemetry {
    process_start: Instant,
    t_wgpu_ready_us: AtomicU64,
    t_menubar_first_frame_us: AtomicU64,
    t_dock_first_frame_us: AtomicU64,
    t_native_tray_hidden_us: AtomicU64,
    native_tray_hide_skipped: AtomicBool,
    dock_frame0_presented: AtomicBool,
    handoff_completed: AtomicBool,
    max_frame_stall_us: AtomicU64,
    summary_logged: AtomicBool,
}

impl StartupTelemetry {
    /// Creates a fresh telemetry tracker anchored at `process_start`.
    pub fn new(process_start: Instant) -> Self {
        Self {
            process_start,
            t_wgpu_ready_us: AtomicU64::new(UNSET_US),
            t_menubar_first_frame_us: AtomicU64::new(UNSET_US),
            t_dock_first_frame_us: AtomicU64::new(UNSET_US),
            t_native_tray_hidden_us: AtomicU64::new(UNSET_US),
            native_tray_hide_skipped: AtomicBool::new(false),
            dock_frame0_presented: AtomicBool::new(false),
            handoff_completed: AtomicBool::new(false),
            max_frame_stall_us: AtomicU64::new(0),
            summary_logged: AtomicBool::new(false),
        }
    }

    #[inline]
    pub fn elapsed_us(&self) -> u64 {
        self.process_start.elapsed().as_micros().min(u128::from(u64::MAX - 1)) as u64
    }

    #[inline]
    fn record_once(slot: &AtomicU64, us: u64) -> bool {
        slot.compare_exchange(UNSET_US, us, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    /// Records `t_wgpu_ready` from an explicit `Instant` (when provided by Rune's shared GPU
    /// initialization hook) or the current timestamp.
    pub fn record_wgpu_ready_at(&self, instant: Instant) -> bool {
        let us = instant
            .saturating_duration_since(self.process_start)
            .as_micros()
            .min(u128::from(u64::MAX - 1)) as u64;
        Self::record_once(&self.t_wgpu_ready_us, us)
    }

    /// Records `t_wgpu_ready` at the current instant (fallback when Rune did not expose an earlier
    /// instant before the first frame).
    pub fn record_wgpu_ready_now(&self) -> bool {
        Self::record_once(&self.t_wgpu_ready_us, self.elapsed_us())
    }

    /// Records `t_menubar_first_frame` strictly on the first post-`Present` MenuBar callback.
    pub fn record_menubar_first_frame(&self) -> bool {
        if self.t_menubar_first_frame_us.load(Ordering::Acquire) != UNSET_US {
            return false;
        }
        Self::record_once(&self.t_menubar_first_frame_us, self.elapsed_us())
    }

    /// Called strictly inside Dock's `App::on_frame_drawn` (post-`surface.present()`).
    ///
    /// On Frame 0, atomically latches `t_dock_first_frame` and returns
    /// [`StartupHandoffAction::TriggerDeferredHideAndBootstrap`] exactly once. On Frame `>= 1`,
    /// performs a single `Acquire` load and returns [`StartupHandoffAction::AlreadyCompleted`].
    pub fn on_dock_frame_presented(&self) -> StartupHandoffAction {
        if self.dock_frame0_presented.load(Ordering::Acquire) {
            return StartupHandoffAction::AlreadyCompleted;
        }
        if self
            .dock_frame0_presented
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            let now_us = self.elapsed_us();
            let _ = Self::record_once(&self.t_dock_first_frame_us, now_us);
            StartupHandoffAction::TriggerDeferredHideAndBootstrap
        } else {
            StartupHandoffAction::AlreadyCompleted
        }
    }

    /// Returns `true` once Dock Frame 0 has been presented (`surface.present()`).
    #[inline]
    pub fn is_dock_frame0_presented(&self) -> bool {
        self.dock_frame0_presented.load(Ordering::Acquire)
    }

    /// Records `t_native_tray_hidden` immediately AFTER `ExplorerGuard::hide_taskbars_now()`
    /// completes (or after the handoff point when `--keep-taskbar` skipped hiding).
    ///
    /// Panics in debug builds / returns `false` if invoked before Dock Frame 0 was presented so
    /// any accidental regression of `t_dock_first_frame <= t_native_tray_hidden` is caught
    /// immediately.
    pub fn record_native_tray_hidden(&self, skipped: bool) -> bool {
        debug_assert!(
            self.dock_frame0_presented.load(Ordering::Acquire),
            "record_native_tray_hidden MUST NOT run before Dock Frame 0 is presented"
        );
        if !self.dock_frame0_presented.load(Ordering::Acquire) {
            return false;
        }
        self.native_tray_hide_skipped
            .store(skipped, Ordering::Release);
        let dock_us = self.t_dock_first_frame_us.load(Ordering::Acquire);
        let now_us = self.elapsed_us().max(if dock_us == UNSET_US { 0 } else { dock_us });
        let recorded = Self::record_once(&self.t_native_tray_hidden_us, now_us);
        self.handoff_completed.store(true, Ordering::Release);
        recorded
    }

    /// Records one post-Frame-0 main-thread UI callback duration, updating `max_frame_stall_ms`.
    #[inline]
    pub fn record_post_startup_tick_us(&self, duration_us: u64) {
        if !self.handoff_completed.load(Ordering::Acquire) {
            return;
        }
        self.max_frame_stall_us
            .fetch_max(duration_us, Ordering::AcqRel);
    }

    /// Convenience helper recording `started.elapsed()` for a post-Frame-0 UI callback.
    #[inline]
    pub fn record_post_startup_tick(&self, started: Instant) {
        if !self.handoff_completed.load(Ordering::Acquire) {
            return;
        }
        let dur_us = started
            .elapsed()
            .as_micros()
            .min(u128::from(u64::MAX - 1)) as u64;
        self.record_post_startup_tick_us(dur_us);
    }

    /// Marks the one-shot startup summary log as emitted when both MenuBar and Dock Frame 0 plus
    /// native tray handoff have completed. Returns `Some(snapshot)` exactly once.
    pub fn take_ready_summary_once(&self) -> Option<StartupMetricsSnapshot> {
        let ready = self.t_menubar_first_frame_us.load(Ordering::Acquire) != UNSET_US
            && self.t_dock_first_frame_us.load(Ordering::Acquire) != UNSET_US
            && self.t_native_tray_hidden_us.load(Ordering::Acquire) != UNSET_US;
        if !ready {
            return None;
        }
        if self
            .summary_logged
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            Some(self.snapshot())
        } else {
            None
        }
    }

    /// Returns a consistent read-only snapshot of all collected startup metrics.
    pub fn snapshot(&self) -> StartupMetricsSnapshot {
        let to_ms = |slot: &AtomicU64| {
            let v = slot.load(Ordering::Acquire);
            (v != UNSET_US).then_some((v as f64) / 1000.0)
        };
        StartupMetricsSnapshot {
            t_wgpu_ready_ms: to_ms(&self.t_wgpu_ready_us),
            t_menubar_first_frame_ms: to_ms(&self.t_menubar_first_frame_us),
            t_dock_first_frame_ms: to_ms(&self.t_dock_first_frame_us),
            t_native_tray_hidden_ms: to_ms(&self.t_native_tray_hidden_us),
            native_tray_hide_skipped: self.native_tray_hide_skipped.load(Ordering::Acquire),
            max_frame_stall_ms: (self.max_frame_stall_us.load(Ordering::Acquire) as f64) / 1000.0,
        }
    }
}

static GLOBAL_TELEMETRY: OnceLock<StartupTelemetry> = OnceLock::new();
static PRINT_METRICS_STDOUT: AtomicBool = AtomicBool::new(false);

/// Anchors process-entry `t = 0` at the top of `fn main()`. Idempotent.
#[inline]
pub fn mark_process_start() {
    let _ = GLOBAL_TELEMETRY.get_or_init(|| StartupTelemetry::new(Instant::now()));
}

/// Enables mirroring `[startup-metrics]` lines to `stdout` (used for `--startup-metrics`,
/// `--benchmark-startup`, or `RUNE_SHELL_STARTUP_METRICS=1`).
#[inline]
pub fn enable_stdout_metrics(enabled: bool) {
    if enabled {
        PRINT_METRICS_STDOUT.store(true, Ordering::Release);
    }
}

/// Returns `true` when startup metrics should also be written to `stdout`.
#[inline]
pub fn should_print_stdout_metrics() -> bool {
    PRINT_METRICS_STDOUT.load(Ordering::Acquire)
}

/// Returns the process-global [`StartupTelemetry`] instance (initializing at call time if not yet
/// anchored).
#[inline]
pub fn global() -> &'static StartupTelemetry {
    GLOBAL_TELEMETRY.get_or_init(|| StartupTelemetry::new(Instant::now()))
}

/// RAII probe measuring a single main-thread UI tick duration once Dock Frame 0 handoff is done.
pub struct MainThreadTickProbe {
    started: Option<Instant>,
}

impl MainThreadTickProbe {
    #[inline]
    pub fn enter() -> Self {
        let started = if global().handoff_completed.load(Ordering::Acquire) {
            Some(Instant::now())
        } else {
            None
        };
        Self { started }
    }
}

impl Drop for MainThreadTickProbe {
    #[inline]
    fn drop(&mut self) {
        if let Some(started) = self.started {
            global().record_post_startup_tick(started);
        }
    }
}

/// Emits the formatted `[startup-metrics]` line to `shell_win32::log_info` and optionally `stdout`.
pub fn emit_metrics_line(snap: &StartupMetricsSnapshot) {
    let line = snap.format_log_line();
    shell_win32::log_info(&line);
    if should_print_stdout_metrics() {
        println!("{line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;
    use std::time::Duration;

    #[test]
    fn atomic_handoff_enforces_dock_frame0_before_native_tray_hide() {
        let t = StartupTelemetry::new(Instant::now());
        assert!(!t.is_dock_frame0_presented());
        assert!(t.take_ready_summary_once().is_none());

        // MenuBar presents first, then Dock Frame 0 presents.
        assert!(t.record_wgpu_ready_now());
        assert!(!t.record_wgpu_ready_now());
        assert!(t.record_menubar_first_frame());
        assert!(!t.record_menubar_first_frame());

        assert_eq!(
            t.on_dock_frame_presented(),
            StartupHandoffAction::TriggerDeferredHideAndBootstrap
        );
        assert!(t.is_dock_frame0_presented());
        // Subsequent frames must be idempotent no-ops.
        assert_eq!(
            t.on_dock_frame_presented(),
            StartupHandoffAction::AlreadyCompleted
        );

        assert!(t.record_native_tray_hidden(false));
        assert!(!t.record_native_tray_hidden(false));

        let summary = t
            .take_ready_summary_once()
            .expect("summary emitted once all milestones are set");
        assert!(t.take_ready_summary_once().is_none());
        assert!(summary.handoff_order_valid());
        assert!(
            summary.t_dock_first_frame_ms.unwrap() <= summary.t_native_tray_hidden_ms.unwrap()
        );
        assert!(!summary.native_tray_hide_skipped);

        let line = summary.format_log_line();
        assert!(line.contains("t_wgpu_ready_ms="));
        assert!(line.contains("t_menubar_first_frame_ms="));
        assert!(line.contains("t_dock_first_frame_ms="));
        assert!(line.contains("t_native_tray_hidden_ms="));
        assert!(line.contains("max_frame_stall_ms="));
        assert!(line.contains("handoff_order_ok=true"));
    }

    #[test]
    fn post_startup_stall_tracker_ignores_pre_handoff_and_records_max() {
        let t = StartupTelemetry::new(Instant::now());
        // Pre-handoff durations must not pollute post-startup stall metric.
        t.record_post_startup_tick_us(50_000);
        assert_eq!(t.snapshot().max_frame_stall_ms, 0.0);

        assert_eq!(
            t.on_dock_frame_presented(),
            StartupHandoffAction::TriggerDeferredHideAndBootstrap
        );
        assert!(t.record_native_tray_hidden(true));

        t.record_post_startup_tick_us(3_500);
        t.record_post_startup_tick_us(12_250);
        t.record_post_startup_tick_us(4_100);
        let snap = t.snapshot();
        assert!((snap.max_frame_stall_ms - 12.25).abs() < 0.01);
        assert!(snap.native_tray_hide_skipped);
        assert!(snap.handoff_order_valid());

        // Real Instant measurement works cleanly.
        let s = Instant::now();
        thread::sleep(Duration::from_millis(2));
        t.record_post_startup_tick(s);
        assert!(t.snapshot().max_frame_stall_ms >= 12.25);
    }
}

//! On-demand high-resolution Windows timing and per-monitor display refresh pacing primitives.
//!
//! - [`HighResTimerPeriodGuard`]: Ref-counted RAII wrapper around `timeBeginPeriod(1)` /
//!   `timeEndPeriod(1)` that elevates the Windows timer tick from the default `15.625 ms` (64 Hz)
//!   to `1 ms` strictly while animations are active, releasing immediately on idle (0 power tax).
//! - [`HighResWaitTimer`]: RAII `CREATE_WAITABLE_TIMER_HIGH_RESOLUTION` handle providing
//!   sub-millisecond sleeps (`< 0.5 ms` error) without busy-spinning CPU cores.
//! - [`query_monitor_refresh_period_s`]: Queries the true hardware refresh period of the monitor
//!   containing a given screen rect via `MonitorFromRect` + `GetMonitorInfoW` +
//!   `EnumDisplaySettingsW`, handling mixed-refresh multi-monitor setups (`60..=360 Hz`) cleanly.

use std::mem::size_of;
use std::sync::Mutex;
use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, HANDLE, RECT};
use windows::Win32::Graphics::Gdi::{
    DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW, GetMonitorInfoW,
    MONITOR_DEFAULTTONEAREST, MONITORINFOEXW, MonitorFromRect,
};
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, SetWaitableTimerEx,
    TIMER_ALL_ACCESS, WaitForSingleObject,
};
use windows_core::PCWSTR;

/// Minimum supported display refresh period (`1 / 360 s` ≈ `2.78 ms`).
pub const MIN_REFRESH_PERIOD_S: f64 = 1.0 / 360.0;
/// Maximum supported display refresh period (`1 / 30 s` ≈ `33.33 ms`).
pub const MAX_REFRESH_PERIOD_S: f64 = 1.0 / 30.0;

static ACTIVE_TIMER_PERIOD_REFS: Mutex<usize> = Mutex::new(0);

/// Returns the number of currently active [`HighResTimerPeriodGuard`] leases in this process
/// (`0` whenever all animations are idle).
#[inline]
pub fn active_timer_period_ref_count() -> usize {
    *ACTIVE_TIMER_PERIOD_REFS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// Ref-counted RAII guard holding Windows `timeBeginPeriod(1)` strictly while animations run.
///
/// The first active guard calls `timeBeginPeriod(1)`; the last dropped guard calls
/// `timeEndPeriod(1)` so idle shell windows stay at OS default power-saving timer granularity.
#[derive(Debug)]
pub struct HighResTimerPeriodGuard {
    _private: (),
}

impl HighResTimerPeriodGuard {
    /// Acquires a `1 ms` system timer resolution lease (idempotent and thread-safe).
    pub fn acquire() -> Self {
        let mut refs = ACTIVE_TIMER_PERIOD_REFS
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if *refs == 0 {
            // SAFETY: Protected by `ACTIVE_TIMER_PERIOD_REFS` mutex and balanced 1:1 with
            // `timeEndPeriod(1)` when the count drops back to `0`.
            unsafe {
                let _ = timeBeginPeriod(1);
            }
        }
        *refs += 1;
        Self { _private: () }
    }
}

impl Drop for HighResTimerPeriodGuard {
    fn drop(&mut self) {
        let mut refs = ACTIVE_TIMER_PERIOD_REFS
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *refs = refs.saturating_sub(1);
        if *refs == 0 {
            // SAFETY: Protected by `ACTIVE_TIMER_PERIOD_REFS` mutex; balances `0 -> 1` in `acquire()`.
            unsafe {
                let _ = timeEndPeriod(1);
            }
        }
    }
}

/// Reusable RAII handle to a Win10 1803+ `CREATE_WAITABLE_TIMER_HIGH_RESOLUTION` timer.
pub struct HighResWaitTimer {
    handle: Option<HANDLE>,
}

impl Default for HighResWaitTimer {
    fn default() -> Self {
        Self::new()
    }
}

impl HighResWaitTimer {
    /// Creates a reusable high-resolution waitable timer (falling back cleanly to a standard
    /// waitable timer or `None` if unavailable).
    pub fn new() -> Self {
        // SAFETY: Null security attributes & name create an anonymous per-process timer handle.
        let handle = unsafe {
            CreateWaitableTimerExW(
                None,
                PCWSTR::null(),
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS.0,
            )
            .or_else(|_| {
                CreateWaitableTimerExW(None, PCWSTR::null(), 0, TIMER_ALL_ACCESS.0)
            })
            .ok()
            .filter(|h| !h.is_invalid())
        };
        Self { handle }
    }

    /// Sleeps for `dur` with sub-millisecond precision using `SetWaitableTimerEx` +
    /// `WaitForSingleObject`, falling back to `std::thread::sleep` only if handle creation failed.
    pub fn wait_for(&self, dur: Duration) {
        if dur.is_zero() {
            return;
        }
        let ticks_100ns = (dur.as_nanos() / 100).clamp(1, i64::MAX as u128) as i64;
        if let Some(handle) = self.handle {
            let due_time = -ticks_100ns;
            let ok = unsafe {
                SetWaitableTimerEx(handle, &due_time, 0, None, None, None, 0).is_ok()
            };
            if ok {
                let timeout_ms = dur
                    .as_millis()
                    .saturating_add(16)
                    .min(u128::from(u32::MAX - 1)) as u32;
                unsafe {
                    let _ = WaitForSingleObject(handle, timeout_ms);
                }
                return;
            }
        }
        std::thread::sleep(dur);
    }

    /// Waits on the QPC clock until `target_s` (bounded by `max_wait_s`), using the high-res
    /// waitable timer for the bulk of the interval and a tiny `< 0.35 ms` yield tail.
    pub fn wait_until_qpc(&self, target_s: f64, max_wait_s: f64) {
        let mut freq = 0i64;
        if unsafe { QueryPerformanceFrequency(&mut freq) }.is_err() || freq <= 0 {
            self.wait_for(Duration::from_secs_f64(max_wait_s.clamp(0.001, 0.016)));
            return;
        }
        let f = freq as f64;
        let bound = max_wait_s.clamp(0.001, 0.068);
        loop {
            let mut now = 0i64;
            if unsafe { QueryPerformanceCounter(&mut now) }.is_err() {
                break;
            }
            let rem = target_s - (now as f64 / f);
            if rem <= 0.000_15 || rem > bound {
                break;
            }
            if rem > 0.000_6 {
                self.wait_for(Duration::from_secs_f64((rem - 0.000_35).max(0.000_2)));
            } else {
                std::hint::spin_loop();
            }
        }
    }
}

impl Drop for HighResWaitTimer {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take()
            && !handle.is_invalid()
        {
            // SAFETY: We solely own `handle` from `CreateWaitableTimerExW`.
            unsafe {
                let _ = CloseHandle(handle);
            }
        }
    }
}

/// Queries the hardware refresh period (in seconds, clamped to `[1/360, 1/30]`) of the display
/// covering `rect_px` (`(left, top, right, bottom)` in screen pixels), or the primary display
/// when `rect_px` is `None`.
pub fn query_monitor_refresh_period_s(rect_px: Option<(i32, i32, i32, i32)>) -> Option<f64> {
    let rc = match rect_px {
        Some((l, t, r, b)) => RECT {
            left: l,
            top: t,
            right: r.max(l + 1),
            bottom: b.max(t + 1),
        },
        None => RECT {
            left: 0,
            top: 0,
            right: 1,
            bottom: 1,
        },
    };
    unsafe {
        let mon = MonitorFromRect(&rc, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if !GetMonitorInfoW(mon, (&mut info as *mut MONITORINFOEXW).cast()).as_bool() {
            return None;
        }
        let mut dm = DEVMODEW {
            dmSize: size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        if !EnumDisplaySettingsW(
            PCWSTR(info.szDevice.as_ptr()),
            ENUM_CURRENT_SETTINGS,
            &mut dm,
        )
        .as_bool()
        {
            return None;
        }
        let hz = dm.dmDisplayFrequency;
        if (24..=1000).contains(&hz) {
            Some((1.0 / f64::from(hz)).clamp(MIN_REFRESH_PERIOD_S, MAX_REFRESH_PERIOD_S))
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn high_res_timer_period_guard_and_wait_timer_work_cleanly() {
        let baseline = active_timer_period_ref_count();
        let g1 = HighResTimerPeriodGuard::acquire();
        assert_eq!(active_timer_period_ref_count(), baseline + 1);
        let g2 = HighResTimerPeriodGuard::acquire();
        assert_eq!(active_timer_period_ref_count(), baseline + 2);

        let timer = HighResWaitTimer::new();
        let started = Instant::now();
        timer.wait_for(Duration::from_millis(3));
        let elapsed = started.elapsed();
        assert!(
            elapsed >= Duration::from_millis(2),
            "timer woke too early: {elapsed:?}"
        );
        assert!(
            elapsed < Duration::from_millis(25),
            "timer overshot excessively: {elapsed:?}"
        );

        drop(g1);
        assert_eq!(active_timer_period_ref_count(), baseline + 1);
        drop(g2);
        assert_eq!(active_timer_period_ref_count(), baseline);
    }

    #[test]
    fn monitor_refresh_period_query_is_bounded_when_display_present() {
        if let Some(period) = query_monitor_refresh_period_s(None) {
            assert!(
                (MIN_REFRESH_PERIOD_S..=MAX_REFRESH_PERIOD_S).contains(&period),
                "unexpected monitor refresh period: {period}"
            );
        }
    }
}

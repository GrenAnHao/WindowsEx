//! DWM VBlank / `DwmFlush` frame pacing and QPC wall-clock progress helpers.

use std::mem::size_of;
use std::time::Duration;

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{DWM_TIMING_INFO, DwmFlush, DwmGetCompositionTimingInfo};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

use crate::timer::{HighResWaitTimer, MAX_REFRESH_PERIOD_S, MIN_REFRESH_PERIOD_S};

/// Returns `(next_vblank_sec, refresh_period_sec)` on the Win32 QPC clock from DWM composition timing.
pub fn query_next_vblank_s() -> Option<(f64, f64)> {
    unsafe {
        let mut ti = DWM_TIMING_INFO {
            cbSize: size_of::<DWM_TIMING_INFO>() as u32,
            ..Default::default()
        };
        DwmGetCompositionTimingInfo(HWND::default(), &mut ti).ok()?;
        let (mut now, mut freq) = (0i64, 0i64);
        QueryPerformanceCounter(&mut now).ok()?;
        QueryPerformanceFrequency(&mut freq).ok()?;
        let vb = ti.qpcVBlank as f64;
        let per = ti.qpcRefreshPeriod as f64;
        if per <= 0.0 || freq <= 0 || vb <= 0.0 {
            return None;
        }
        let k = ((now as f64 - vb) / per).floor().max(0.0);
        let f = freq as f64;
        Some(((vb + (k + 1.0) * per) / f, per / f))
    }
}

/// Maps wall-clock elapsed time `elapsed_s` over `total_s` into `[0.0, 1.0]` for Genie
/// animations so variable-refresh or Panel Self-Refresh displays never accelerate progress.
pub fn compute_genie_wall_progress(elapsed_s: f64, total_s: f64) -> f64 {
    if !elapsed_s.is_finite() || !total_s.is_finite() || total_s <= 0.0 {
        return 1.0;
    }
    (elapsed_s / total_s).clamp(0.0, 1.0)
}

#[inline]
fn periods_close(a: f64, b: f64) -> bool {
    let max = a.max(b);
    max > 0.0 && (a - b).abs() <= max * 0.08
}

pub(super) fn pace_genie_frame(
    timer: &HighResWaitTimer,
    monitor_period_s: Option<f64>,
    last_present: &mut std::time::Instant,
) {
    let mon_per = monitor_period_s
        .map(|p| p.clamp(MIN_REFRESH_PERIOD_S, MAX_REFRESH_PERIOD_S));
    let elapsed_s = last_present.elapsed().as_secs_f64();

    if let Some((vb, dwm_per)) = query_next_vblank_s() {
        let dwm_per = dwm_per.clamp(MIN_REFRESH_PERIOD_S, MAX_REFRESH_PERIOD_S);
        let use_dwm_grid = mon_per.is_none_or(|m| periods_close(m, dwm_per));
        if use_dwm_grid {
            let mut target_vb = vb;
            if let Ok(freq) = {
                let mut f = 0i64;
                unsafe { QueryPerformanceFrequency(&mut f) }.map(|_| f)
            } && freq > 0
            {
                let mut now = 0i64;
                if unsafe { QueryPerformanceCounter(&mut now) }.is_ok() {
                    let now_s = now as f64 / freq as f64;
                    if target_vb - now_s < 0.000_5 && elapsed_s < dwm_per * 0.5 {
                        target_vb += dwm_per;
                    }
                }
            }
            timer.wait_until_qpc(target_vb, dwm_per * 2.0);
            *last_present = std::time::Instant::now();
            return;
        }
    }

    let step_s = mon_per.unwrap_or(1.0 / 120.0);
    let rem_s = step_s - elapsed_s;
    if rem_s > 0.000_3 {
        timer.wait_for(Duration::from_secs_f64(rem_s));
    }
    *last_present = std::time::Instant::now();
}

/// Sleeps with sub-millisecond precision up to `target_s` on the QPC clock (capped to 2x refresh
/// period) using `CREATE_WAITABLE_TIMER_HIGH_RESOLUTION`.
pub fn wait_next_vblank(target_s: f64, period_s: f64) {
    thread_local! {
        static GENIE_VBLANK_TIMER: HighResWaitTimer = HighResWaitTimer::new();
    }
    let max_wait = period_s.clamp(0.002, 0.034) * 2.0;
    GENIE_VBLANK_TIMER.with(|timer| timer.wait_until_qpc(target_s, max_wait));
}

pub(super) fn wait_dwm_flush_or_vblank(
    timer: &HighResWaitTimer,
    monitor_period_s: Option<f64>,
    last_present: &mut std::time::Instant,
) -> bool {
    if unsafe { DwmFlush() }.is_ok() {
        *last_present = std::time::Instant::now();
        true
    } else {
        pace_genie_frame(timer, monitor_period_s, last_present);
        false
    }
}

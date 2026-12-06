//! DWM VBlank / `DwmFlush` frame pacing and QPC wall-clock progress helpers.

use std::mem::size_of;
use std::time::Duration;

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{DWM_TIMING_INFO, DwmFlush, DwmGetCompositionTimingInfo};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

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

pub(super) fn pace_genie_frame(last_present: &mut std::time::Instant) {
    let min_step_s = if let Some((vb, per)) = query_next_vblank_s() {
        wait_next_vblank(vb, per);
        per.clamp(1.0 / 240.0, 1.0 / 30.0)
    } else {
        std::thread::sleep(Duration::from_millis(8));
        1.0 / 120.0
    };
    let elapsed = last_present.elapsed().as_secs_f64();
    if elapsed < min_step_s {
        std::thread::sleep(Duration::from_secs_f64(min_step_s - elapsed));
    }
    *last_present = std::time::Instant::now();
}

/// Sleeps coarsely and briefly yields up to `target_s` on the QPC clock (capped to 2x refresh period).
pub fn wait_next_vblank(target_s: f64, period_s: f64) {
    let mut freq = 0i64;
    if unsafe { QueryPerformanceFrequency(&mut freq) }.is_err() || freq <= 0 {
        std::thread::sleep(Duration::from_millis(8));
        return;
    }
    let f = freq as f64;
    let max_wait = period_s.clamp(0.002, 0.034) * 2.0;
    loop {
        let mut now = 0i64;
        if unsafe { QueryPerformanceCounter(&mut now) }.is_err() {
            break;
        }
        let now_s = now as f64 / f;
        let rem = target_s - now_s;
        if rem <= 0.0004 || rem > max_wait {
            break;
        }
        if rem > 0.0025 {
            std::thread::sleep(Duration::from_secs_f64((rem - 0.0015).max(0.001)));
        } else {
            std::thread::yield_now();
        }
    }
}

pub(super) fn wait_dwm_flush_or_vblank(last_present: &mut std::time::Instant) -> bool {
    if unsafe { DwmFlush() }.is_ok() {
        *last_present = std::time::Instant::now();
        true
    } else {
        pace_genie_frame(last_present);
        false
    }
}

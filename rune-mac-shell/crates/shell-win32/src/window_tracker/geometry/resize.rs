//! Screen-space rectangle type, cursor probe, and the window resize-duration math and animator.

use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

/// Returns the current cursor position in physical screen pixels `(x, y)` for Dock Auto-Hide edge wake.
pub fn get_cursor_pos_px() -> Option<(i32, i32)> {
    let mut pt = POINT::default();
    if unsafe { GetCursorPos(&mut pt) }.is_ok() {
        Some((pt.x, pt.y))
    } else {
        None
    }
}



/// Physical screen-space rectangle `(left, top, right, bottom)` for pure read-only window geometry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScreenRectPx {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl ScreenRectPx {
    #[inline]
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.right <= self.left || self.bottom <= self.top
    }

    #[inline]
    pub const fn width(&self) -> i32 {
        if self.right > self.left {
            self.right - self.left
        } else {
            0
        }
    }

    #[inline]
    pub const fn height(&self) -> i32 {
        if self.bottom > self.top {
            self.bottom - self.top
        } else {
            0
        }
    }

    #[inline]
    pub const fn contains_point(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }

    #[inline]
    pub const fn contains(&self, pt: (i32, i32)) -> bool {
        self.contains_point(pt.0, pt.1)
    }
}


/// Default minimum window resize animation duration in ms.
pub const DEFAULT_WINDOW_RESIZE_MIN_MS: u32 = 120;
/// Default maximum window resize animation duration in ms.
pub const DEFAULT_WINDOW_RESIZE_MAX_MS: u32 = 450;
/// Official macOS window resize pacing constant (`0.20s` per `150 DIP` of max edge/dimension delta).
pub const OFFICIAL_WINDOW_RESIZE_SEC_PER_150PX: f32 = 0.20;

/// Computes dynamic window resize duration (`(max_delta_dip / 150.0) * (sec_per_150px * 1000.0)`
/// clamped to `[min_ms, max_ms]`, or `0` when `reduce_motion == true`).
pub fn compute_window_resize_duration_ms_from_rects(
    from: RECT,
    to: RECT,
    dpi: u32,
    sec_per_150px: f32,
    min_ms: u32,
    max_ms: u32,
    reduce_motion: bool,
) -> u32 {
    if reduce_motion {
        return 0;
    }
    let from_w = from.right - from.left;
    let from_h = from.bottom - from.top;
    let to_w = to.right - to.left;
    let to_h = to.bottom - to.top;
    let max_delta_px = (to.left - from.left)
        .abs()
        .max((to.top - from.top).abs())
        .max((to.right - from.right).abs())
        .max((to.bottom - from.bottom).abs())
        .max((to_w - from_w).abs())
        .max((to_h - from_h).abs());
    let scale = if dpi == 0 { 1.0 } else { (dpi as f32) / 96.0 };
    let max_delta_dip = (max_delta_px as f32) / scale;
    let raw_ms = (max_delta_dip / 150.0) * (sec_per_150px.max(0.0) * 1000.0);
    let lo = min_ms.min(max_ms) as f32;
    let hi = min_ms.max(max_ms) as f32;
    raw_ms.round().clamp(lo, hi) as u32
}

/// Convenience wrapper using official `0.20s / 150 DIP` and `[120ms, 450ms]` bounds.
pub fn compute_window_resize_duration_ms(
    from: RECT,
    to: RECT,
    dpi: u32,
    reduce_motion: bool,
) -> u32 {
    compute_window_resize_duration_ms_from_rects(
        from,
        to,
        dpi,
        OFFICIAL_WINDOW_RESIZE_SEC_PER_150PX,
        DEFAULT_WINDOW_RESIZE_MIN_MS,
        DEFAULT_WINDOW_RESIZE_MAX_MS,
        reduce_motion,
    )
}

/// Linearly / ease-out interpolates between `from` and `to` at normalized progress `t in [0.0, 1.0]`.
#[inline]
pub fn interpolate_window_rect(from: RECT, to: RECT, t: f32) -> RECT {
    let clamped = t.clamp(0.0, 1.0);
    let lerp = |a: i32, b: i32| -> i32 { (a as f32 + ((b - a) as f32) * clamped).round() as i32 };
    RECT {
        left: lerp(from.left, to.left),
        top: lerp(from.top, to.top),
        right: lerp(from.right, to.right),
        bottom: lerp(from.bottom, to.bottom),
    }
}

/// Deterministic window resize/tile interpolator driven by dynamic duration.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowResizeAnimator {
    from: RECT,
    to: RECT,
    duration_ms: u32,
    start_ms: u64,
}

impl WindowResizeAnimator {
    pub fn new(from: RECT, to: RECT, duration_ms: u32, start_ms: u64) -> Self {
        Self {
            from,
            to,
            duration_ms,
            start_ms,
        }
    }

    pub fn from_rects(
        from: RECT,
        to: RECT,
        dpi: u32,
        start_ms: u64,
        reduce_motion: bool,
    ) -> Self {
        let duration_ms = compute_window_resize_duration_ms(from, to, dpi, reduce_motion);
        Self::new(from, to, duration_ms, start_ms)
    }

    pub const fn duration_ms(&self) -> u32 {
        self.duration_ms
    }

    pub const fn target_rect(&self) -> RECT {
        self.to
    }

    /// Samples `(interpolated_rect, is_finished)` at monotonic timestamp `now_ms`.
    pub fn sample(&self, now_ms: u64) -> (RECT, bool) {
        if self.duration_ms == 0 {
            return (self.to, true);
        }
        let elapsed = now_ms.saturating_sub(self.start_ms);
        if elapsed >= self.duration_ms as u64 {
            return (self.to, true);
        }
        let linear = (elapsed as f32) / (self.duration_ms as f32);
        // Smooth cubic ease-out: 1 - (1 - t)^3
        let inv = 1.0 - linear;
        let eased = 1.0 - inv * inv * inv;
        (interpolate_window_rect(self.from, self.to, eased), false)
    }
}


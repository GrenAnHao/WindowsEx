//! Genie rectangle math, Win11 corner/shadow styling, and S-curve funnel mesh generation.

use std::mem::size_of;

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};

/// Strip row subdivision count (`128` rows keep diagonal shear & curved funnels sub-pixel smooth).
pub const GENIE_MESH_ROWS: usize = 128;

/// Visual curve style for GPU window minimize and restore animations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GenieAnimationStyle {
    /// Classic macOS Genie funnel warp between stationary cosine S-curve rails.
    #[default]
    Genie,
    /// Uniform rectangular scaling toward or from the Dock icon slot.
    Scale,
    /// Subtle shrink toward window center paired with smooth opacity fade.
    Fade,
}

const WIN11_CORNER_DIP: f32 = 8.0;

/// Screen-pixel rectangle describing a source window or Dock destination icon slot.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct GenieRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl GenieRect {
    /// Right edge `x + w` in screen pixels.
    #[inline]
    pub fn right(&self) -> f64 {
        self.x + self.w
    }

    /// Bottom edge `y + h` in screen pixels.
    #[inline]
    pub fn bottom(&self) -> f64 {
        self.y + self.h
    }

    /// Grows symmetrically on every edge by `margin_px`.
    #[inline]
    pub fn grow(&self, margin_px: f64) -> Self {
        let m = margin_px.max(0.0);
        Self {
            x: self.x - m,
            y: self.y - m,
            w: (self.w + 2.0 * m).max(1.0),
            h: (self.h + 2.0 * m).max(1.0),
        }
    }

    /// Bounding union covering both `self` and `other`.
    #[inline]
    pub fn union(&self, other: &Self) -> Self {
        let left = self.x.min(other.x);
        let top = self.y.min(other.y);
        let right = self.right().max(other.right());
        let bottom = self.bottom().max(other.bottom());
        Self {
            x: left,
            y: top,
            w: (right - left).max(1.0),
            h: (bottom - top).max(1.0),
        }
    }
}

/// DWM visual styling (corner radius & drop-shadow headroom) in screen pixels for the Genie sheet.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GenieLook {
    pub w: f32,
    pub h: f32,
    pub margin: f32,
    pub radius: f32,
    pub sigma: f32,
    pub shadow: f32,
    pub drop_y: f32,
}

impl GenieLook {
    /// Crisp square-cornered, shadow-free sheet (used for maximized windows and tests).
    #[inline]
    pub fn flat(w: f64, h: f64) -> Self {
        Self {
            w: w.max(1.0) as f32,
            h: h.max(1.0) as f32,
            margin: 0.0,
            radius: 0.0,
            sigma: 1.0,
            shadow: 0.0,
            drop_y: 0.0,
        }
    }

    /// Computes Win11-matched rounded corners and soft drop shadow parameters for `win`.
    pub fn for_window(win: GenieRect, is_maximized: bool) -> Self {
        if is_maximized {
            return Self::flat(win.w, win.h);
        }
        let rc = RECT {
            left: win.x.round() as i32,
            top: win.y.round() as i32,
            right: win.right().round() as i32,
            bottom: win.bottom().round() as i32,
        };
        let mut scale = 1.0_f32;
        let mut fills_workarea = false;
        unsafe {
            let mon = MonitorFromRect(&rc, MONITOR_DEFAULTTONEAREST);
            let mut dx = 0u32;
            let mut dy = 0u32;
            if GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy).is_ok() && dx > 0 {
                scale = dx as f32 / 96.0;
            }
            let mut mi = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(mon, &mut mi).as_bool() {
                let w = mi.rcWork;
                fills_workarea = rc.left <= w.left + 1
                    && rc.top <= w.top + 1
                    && rc.right >= w.right - 1
                    && rc.bottom >= w.bottom - 1;
            }
        }
        if fills_workarea {
            return Self::flat(win.w, win.h);
        }
        Self {
            w: win.w.max(1.0) as f32,
            h: win.h.max(1.0) as f32,
            margin: 0.0,
            radius: WIN11_CORNER_DIP * scale,
            sigma: 1.0,
            shadow: 0.0,
            drop_y: 0.0,
        }
    }
}

#[inline]
pub(super) fn smoothstep(x: f64) -> f64 {
    let t = x.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// C1-smooth launch curve (`f(0)=0, f'(0)=0, f(1)=1, f'(1)=1`) used for the sliding window top
/// edge so it clears the initial rail formation smoothly yet enters/exits the Dock throat without
/// pinching to zero speed at `p = 1.0`.
#[inline]
fn ease_in_launch(x: f64) -> f64 {
    let t = x.clamp(0.0, 1.0);
    t * t * (2.0 - t)
}

/// Evaluates the Apple-native asymmetric Genie cubic-Bezier progress curve at normalized wall time
/// `t in [0.0, 1.0]`:
/// - `reverse == false` (minimize): `(0.42, 0.0, 0.84, 0.76)` — gentle funnel start, snaps
///   briskly into the Dock slot.
/// - `reverse == true` (restore): `(0.22, 0.42, 0.30, 1.0)` — immediate pop out of the Dock,
///   silky zero-velocity landing at the desktop rect.
pub fn eval_genie_asymmetric_bezier(t: f64, reverse: bool) -> f64 {
    if !t.is_finite() || t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    let (x1, y1, x2, y2) = if reverse {
        (0.22_f64, 0.42_f64, 0.30_f64, 1.0_f64)
    } else {
        (0.42_f64, 0.0_f64, 0.84_f64, 0.76_f64)
    };
    let ax = 3.0 * x1 - 3.0 * x2 + 1.0;
    let bx = 3.0 * x2 - 6.0 * x1;
    let cx = 3.0 * x1;
    let ay = 3.0 * y1 - 3.0 * y2 + 1.0;
    let by = 3.0 * y2 - 6.0 * y1;
    let cy = 3.0 * y1;

    let mut lo = 0.0_f64;
    let mut hi = 1.0_f64;
    let mut s = t;
    for _ in 0..8 {
        let err = ((ax * s + bx) * s + cx) * s - t;
        if err.abs() < 1e-7 {
            break;
        }
        if err < 0.0 {
            lo = s;
        } else {
            hi = s;
        }
        let dx = (3.0 * ax * s + 2.0 * bx) * s + cx;
        let next = if dx > 1e-6 {
            s - err / dx
        } else {
            0.5 * (lo + hi)
        };
        s = if next > lo && next < hi {
            next
        } else {
            0.5 * (lo + hi)
        };
    }
    (((ay * s + by) * s + cy) * s).clamp(0.0, 1.0)
}

/// Zero-allocation version of [`compute_genie_mesh_rows`] writing into `out`.
pub fn compute_genie_mesh_rows_into(
    win: GenieRect,
    icon: GenieRect,
    progress: f64,
    out: &mut Vec<(f64, f64, f64)>,
) {
    let p = progress.clamp(0.0, 1.0);
    let tail_taper = smoothstep((p - 0.60) / 0.40);
    let inset_frac = 0.16 + 0.20 * tail_taper;
    let throat_left = icon.x + icon.w * inset_frac;
    let throat_right = (icon.right() - icon.w * inset_frac).max(throat_left + 1.0);
    let throat_top_y = icon.y + icon.h * 0.46;
    let throat_bot_y = icon.y + icon.h * 0.68;

    let rail_form = smoothstep(p / 0.34);
    let slide_bot = smoothstep(p / 0.38);
    let slide_top = ease_in_launch((p - 0.18) / 0.82);
    let cur_top = win.y + (throat_top_y - win.y) * slide_top;
    let cur_bot = (win.bottom() + (throat_bot_y - win.bottom()) * slide_bot).max(cur_top + 1.0);

    let span_y = throat_top_y - win.y;

    out.clear();
    out.reserve((GENIE_MESH_ROWS + 1).saturating_sub(out.capacity()));
    for i in 0..=GENIE_MESH_ROWS {
        let v = i as f64 / GENIE_MESH_ROWS as f64;
        let y = cur_top + (cur_bot - cur_top) * v;
        let u_y = if span_y > 1.0 {
            ((y - win.y) / span_y).clamp(0.0, 1.0)
        } else {
            (v * (1.0 - p) + p).clamp(0.0, 1.0)
        };
        let u_warped = u_y.powf(1.35);
        let s_curve = 0.5 - 0.5 * (std::f64::consts::PI * u_warped).cos();
        let blend = (rail_form * s_curve).clamp(0.0, 1.0);
        let left = win.x + (throat_left - win.x) * blend;
        let right = win.right() + (throat_right - win.right()) * blend;
        out.push((left, right, y));
    }
}

/// Computes `GENIE_MESH_ROWS + 1` horizontal strip edges `(left_px, right_px, y_px)` sliding
/// `win` between two stationary cosine S-curve rails into the Dock `icon` throat (`0.0` = open
/// window, `1.0` = absorbed strictly inside `icon`, never collapsing early into a thin vertical
/// stick and never protruding below `icon.bottom()`).
pub fn compute_genie_mesh_rows(
    win: GenieRect,
    icon: GenieRect,
    progress: f64,
) -> Vec<(f64, f64, f64)> {
    let mut rows = Vec::with_capacity(GENIE_MESH_ROWS + 1);
    compute_genie_mesh_rows_into(win, icon, progress, &mut rows);
    rows
}

/// Fills `out` with uniform rectangular scale mesh rows interpolating linearly from `win` (`0.0`)
/// to `icon` (`1.0`) with eased progress and zero funnel pinching.
pub fn compute_scale_mesh_rows_into(
    win: GenieRect,
    icon: GenieRect,
    progress: f64,
    out: &mut Vec<(f64, f64, f64)>,
) {
    let t = smoothstep(progress.clamp(0.0, 1.0));
    let cur_left = win.x + (icon.x - win.x) * t;
    let cur_right = (win.right() + (icon.right() - win.right()) * t).max(cur_left + 1.0);
    let cur_top = win.y + (icon.y - win.y) * t;
    let cur_bot = (win.bottom() + (icon.bottom() - win.bottom()) * t).max(cur_top + 1.0);

    out.clear();
    out.reserve((GENIE_MESH_ROWS + 1).saturating_sub(out.capacity()));
    for i in 0..=GENIE_MESH_ROWS {
        let v = i as f64 / GENIE_MESH_ROWS as f64;
        let y = cur_top + (cur_bot - cur_top) * v;
        out.push((cur_left, cur_right, y));
    }
}

/// Fills `out` with subtle rectangular shrink + vertical nudge mesh rows for `Fade` animations.
pub fn compute_fade_mesh_rows_into(
    win: GenieRect,
    icon: GenieRect,
    progress: f64,
    out: &mut Vec<(f64, f64, f64)>,
) {
    let t = smoothstep(progress.clamp(0.0, 1.0));
    let scale = 1.0 - 0.06 * t;
    let win_cx = win.x + win.w * 0.5;
    let win_cy = win.y + win.h * 0.5;
    let icon_cy = icon.y + icon.h * 0.5;
    let lift_y = (icon_cy - win_cy).clamp(-80.0, 80.0) * 0.18 * t;
    let half_w = (win.w * 0.5 * scale).max(0.5);
    let half_h = (win.h * 0.5 * scale).max(0.5);
    let cur_left = win_cx - half_w;
    let cur_right = win_cx + half_w;
    let cur_top = win_cy + lift_y - half_h;
    let cur_bot = (win_cy + lift_y + half_h).max(cur_top + 1.0);

    out.clear();
    out.reserve((GENIE_MESH_ROWS + 1).saturating_sub(out.capacity()));
    for i in 0..=GENIE_MESH_ROWS {
        let v = i as f64 / GENIE_MESH_ROWS as f64;
        let y = cur_top + (cur_bot - cur_top) * v;
        out.push((cur_left, cur_right, y));
    }
}

/// Dispatches mesh row calculation according to [`GenieAnimationStyle`].
pub fn compute_animation_mesh_rows_into(
    style: GenieAnimationStyle,
    win: GenieRect,
    icon: GenieRect,
    progress: f64,
    out: &mut Vec<(f64, f64, f64)>,
) {
    match style {
        GenieAnimationStyle::Genie => compute_genie_mesh_rows_into(win, icon, progress, out),
        GenieAnimationStyle::Scale => compute_scale_mesh_rows_into(win, icon, progress, out),
        GenieAnimationStyle::Fade => compute_fade_mesh_rows_into(win, icon, progress, out),
    }
}

/// Computes normalized frame alpha for a window animation style, respecting `reduce_motion`.
pub fn compute_animation_alpha(
    style: GenieAnimationStyle,
    progress: f32,
    reduce_motion: bool,
    opacity: f32,
) -> f32 {
    let p = if progress.is_finite() {
        progress.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let op = if opacity.is_finite() {
        opacity.clamp(0.0, 1.0)
    } else {
        1.0
    };
    if reduce_motion || style == GenieAnimationStyle::Fade {
        (1.0 - p) * op
    } else if style == GenieAnimationStyle::Scale {
        (smoothstep((1.0 - f64::from(p)) / 0.35) as f32) * op
    } else {
        (smoothstep((1.0 - f64::from(p)) / 0.22) as f32) * op
    }
}

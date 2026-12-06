//! Genie rectangle math, Win11 corner/shadow styling, and S-curve funnel mesh generation.

use std::mem::size_of;

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};

/// Strip row subdivision count (`128` rows keep diagonal shear & curved funnels sub-pixel smooth).
pub const GENIE_MESH_ROWS: usize = 128;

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

/// Computes `GENIE_MESH_ROWS + 1` horizontal strip edges `(left_px, right_px, y_px)` sliding
/// `win` between two stationary cosine S-curve rails into the Dock `icon` throat (`0.0` = open
/// window, `1.0` = absorbed strictly inside `icon`, never collapsing early into a thin vertical
/// stick and never protruding below `icon.bottom()`).
pub fn compute_genie_mesh_rows(
    win: GenieRect,
    icon: GenieRect,
    progress: f64,
) -> Vec<(f64, f64, f64)> {
    let p = progress.clamp(0.0, 1.0);
    let tail_taper = smoothstep((p - 0.60) / 0.40);
    let inset_frac = 0.16 + 0.20 * tail_taper;
    let throat_left = icon.x + icon.w * inset_frac;
    let throat_right = (icon.right() - icon.w * inset_frac).max(throat_left + 1.0);
    let throat_top_y = icon.y + icon.h * 0.46;
    let throat_bot_y = icon.y + icon.h * 0.68;

    let rail_form = smoothstep(p / 0.34);
    let slide_bot = smoothstep(p / 0.38);
    let slide_top = smoothstep((p - 0.18) / 0.82);
    let cur_top = win.y + (throat_top_y - win.y) * slide_top;
    let cur_bot = (win.bottom() + (throat_bot_y - win.bottom()) * slide_bot).max(cur_top + 1.0);

    let span_y = throat_top_y - win.y;

    (0..=GENIE_MESH_ROWS)
        .map(|i| {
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
            (left, right, y)
        })
        .collect()
}

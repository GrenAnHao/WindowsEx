//! Synchronized DirectComposition `HostBackdrop` squircle glass controller.
//!
//! Attaches a `Windows.UI.Composition` `DesktopWindowTarget` to the HWND's **`isTopmost = false`**
//! slot — strictly underneath Rune's `composition_topmost(true)` premultiplied DX12 UI swapchain —
//! and renders a `HostBackdrop` visual (optionally enhanced via a D2D1 `GaussianBlur` +
//! `ColorMatrix` saturation `CompositionEffectBrush`, with seamless fallback to raw
//! `CreateHostBackdropBrush()`).
//!
//! The backdrop `SpriteVisual` is clipped by a `CompositionGeometricClip` constructed from a
//! continuous `n = 4.0` superellipse (squircle) `ID2D1PathGeometry` bridged through
//! `IGeometrySource2DInterop` -> `CompositionPath` -> `CompositionPathGeometry` (with automatic
//! fallback to `CompositionRoundedRectangleGeometry`), matching Rune's `El::continuous_corners()`
//! squircle contour pixel-for-pixel.

use std::cell::RefCell;
use std::mem::size_of;

use windows::Foundation::Numerics::Plane;
use windows::Foundation::{IPropertyValue, PropertyValue};
use windows::Graphics::Effects::{
    IGraphicsEffect, IGraphicsEffect_Impl, IGraphicsEffectSource, IGraphicsEffectSource_Impl,
};
use windows::Graphics::{IGeometrySource2D, IGeometrySource2D_Impl};
use windows::System::{DispatcherQueue, DispatcherQueueController};
use windows::Win32::Foundation::{E_INVALIDARG, HWND, TRUE};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_BORDER_MODE_HARD, D2D1_COLORMATRIX_ALPHA_MODE_PREMULTIPLIED, D2D1_FIGURE_BEGIN_FILLED,
    D2D1_FIGURE_END_CLOSED, D2D1_FILL_MODE_WINDING,
};
use windows::Win32::Graphics::Direct2D::{
    CLSID_D2D1ColorMatrix, CLSID_D2D1GaussianBlur, D2D1_COLORMATRIX_PROP_ALPHA_MODE,
    D2D1_COLORMATRIX_PROP_CLAMP_OUTPUT, D2D1_COLORMATRIX_PROP_COLOR_MATRIX,
    D2D1_FACTORY_TYPE_MULTI_THREADED, D2D1_GAUSSIANBLUR_OPTIMIZATION_BALANCED,
    D2D1_GAUSSIANBLUR_PROP_BORDER_MODE, D2D1_GAUSSIANBLUR_PROP_OPTIMIZATION,
    D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION, D2D1CreateFactory, ID2D1Factory, ID2D1Geometry,
};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute};
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::System::WinRT::Graphics::Direct2D::{
    GRAPHICS_EFFECT_PROPERTY_MAPPING, IGeometrySource2DInterop, IGeometrySource2DInterop_Impl,
    IGraphicsEffectD2D1Interop, IGraphicsEffectD2D1Interop_Impl,
};
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DQTAT_COM_NONE, DQTAT_COM_STA, DQTYPE_THREAD_CURRENT,
    DispatcherQueueOptions,
};
use windows::Win32::UI::WindowsAndMessaging::IsWindow;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionBackdropBrush, CompositionBrush, CompositionEffectFactory,
    CompositionEffectSourceParameter, CompositionGeometricClip, CompositionPath,
    CompositionPathGeometry, CompositionRoundedRectangleGeometry, Compositor, ContainerVisual,
    SpriteVisual,
};
use windows_core::{BOOL, GUID, HSTRING, Interface, PCWSTR, Ref, implement};

use crate::{CompositorError, Result};

/// Default subdivision count per half-corner of the legacy `n = 4.0` superellipse contour.
const SQUIRCLE_STEPS_PER_HALF_CORNER: usize = 16;
/// Subdivision count per corner for the parameterized Figma / Apple continuous-corner contour
/// matching Rune's `liquid_glass.wgsl` (`sd_figma_squircle`), yielding sub-0.002 px chord error.
const APPLE_CONTINUOUS_STEPS_PER_CORNER: usize = 32;
/// Apple Core Animation continuous-corner extension factor (`CONTINUOUS_K` in Rune `clip.wgsl`
/// and `liquid_glass.wgsl`, corresponding to Figma `cornerSmoothing = 0.6`).
const APPLE_CONTINUOUS_K: f32 = 1.528_664_8;

/// Default Figma `cornerSmoothing` matching Apple Core Animation (`CONTINUOUS_K = 1.52866483`).
pub const FIGMA_CORNER_SMOOTHING_DEFAULT: f32 = 0.6;
/// Full Figma `cornerSmoothing = 1.0` (`K = 2.0`, `n = 2.75`, matching `liquid_glass.wgsl` Menu
/// and Notification shell contours).
pub const FIGMA_CORNER_SMOOTHING_FULL: f32 = 1.0;

/// DIP-space region describing the position, size, and continuous corner radius of a backdrop pill
/// or bar within its host window.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct BackdropRegion {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub corner_radius: f32,
}

impl BackdropRegion {
    /// Creates a new DIP-space [`BackdropRegion`].
    #[inline]
    pub const fn new(x: f32, y: f32, width: f32, height: f32, corner_radius: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
            corner_radius,
        }
    }

    /// Converts this DIP-space region to physical pixels using `dpi_scale`.
    ///
    /// Non-finite or non-positive `dpi_scale` falls back to `1.0`. Width and height are clamped
    /// non-negative, and `corner_radius` is clamped to `0.0..=(min(width, height) * 0.5)`.
    #[inline]
    pub fn to_physical_px(&self, dpi_scale: f32) -> PhysicalBackdropRegion {
        let scale = if dpi_scale.is_finite() && dpi_scale > 0.0 {
            dpi_scale
        } else {
            1.0
        };
        let x = if self.x.is_finite() {
            self.x * scale
        } else {
            0.0
        };
        let y = if self.y.is_finite() {
            self.y * scale
        } else {
            0.0
        };
        let width = if self.width.is_finite() {
            (self.width * scale).max(0.0)
        } else {
            0.0
        };
        let height = if self.height.is_finite() {
            (self.height * scale).max(0.0)
        } else {
            0.0
        };
        let max_radius = width.min(height) * 0.5;
        let corner_radius = if self.corner_radius.is_finite() {
            (self.corner_radius * scale).clamp(0.0, max_radius)
        } else {
            0.0
        };
        PhysicalBackdropRegion {
            x,
            y,
            width,
            height,
            corner_radius,
        }
    }
}

/// Physical-pixel backdrop geometry applied directly to a `Windows.UI.Composition` `SpriteVisual`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PhysicalBackdropRegion {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub corner_radius: f32,
}

impl PhysicalBackdropRegion {
    /// Returns `true` if the region has zero area.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.width <= 0.0 || self.height <= 0.0
    }
}

/// Optical configuration for the DirectComposition `HostBackdrop` brush.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BackdropStyle {
    /// D2D1 `GaussianBlur` standard deviation (in DIPs) layered over `HostBackdropBrush`.
    pub blur_sigma: f32,
    /// D2D1 `ColorMatrix` saturation boost (`1.0` = neutral, `> 1.0` = richer macOS vibrancy).
    pub saturation: f32,
    /// When `true`, attempts to construct a D2D1 `GaussianBlur` + `ColorMatrix`
    /// `CompositionEffectBrush` over `HostBackdropBrush`, seamlessly falling back to raw
    /// `CreateHostBackdropBrush()` if unavailable.
    pub use_effect_brush: bool,
}

impl BackdropStyle {
    /// Apple Liquid Glass `Regular` vibrancy preset for floating popovers, Control Center,
    /// Apps Launcher, and Spotlight (`blur_sigma = 26.0`, `saturation = 1.50`).
    #[inline]
    pub const fn regular_glass() -> Self {
        Self {
            blur_sigma: 26.0,
            saturation: 1.50,
            use_effect_brush: true,
        }
    }

    /// Apple Liquid Glass `Clear` vibrancy preset for the persistent Dock pill, MenuBar strip,
    /// and floating HUDs (`blur_sigma = 20.0`, `saturation = 1.42`).
    #[inline]
    pub const fn clear_glass() -> Self {
        Self {
            blur_sigma: 20.0,
            saturation: 1.42,
            use_effect_brush: true,
        }
    }

    /// Luminous macOS vibrancy preset for floating popovers, Control Center, and Spotlight
    /// (delegates to [`Self::regular_glass`]: `blur_sigma = 26.0`, `saturation = 1.50`).
    #[inline]
    pub const fn popover() -> Self {
        Self::regular_glass()
    }

    /// Crisp macOS vibrancy preset for the persistent Dock pill and MenuBar strip
    /// (delegates to [`Self::clear_glass`]: `blur_sigma = 20.0`, `saturation = 1.42`).
    #[inline]
    pub const fn dock_and_menubar() -> Self {
        Self::clear_glass()
    }

    /// Apple Liquid Glass Tier 3 vibrancy preset for floating desktop toast notification banners
    /// (`blur_sigma = 36.0`, `saturation = 1.50`, aligned with `APPLE_LIQUID_GLASS_SPEC.md` and
    /// design D6).
    #[inline]
    pub const fn notification_banner() -> Self {
        Self {
            blur_sigma: 36.0,
            saturation: 1.50,
            use_effect_brush: true,
        }
    }
}

impl Default for BackdropStyle {
    fn default() -> Self {
        Self {
            blur_sigma: 18.0,
            saturation: 1.32,
            use_effect_brush: true,
        }
    }
}

/// Computes the row-major 5x4 D2D1 `ColorMatrix` (`[f32; 20]`) for Rec.709 saturation adjustment.
///
/// D2D1 computes `out = [r, g, b, a, 1] * M`.
/// - `saturation == 1.0` produces the exact identity matrix.
/// - `saturation == 0.0` collapses RGB to Rec.709 luminance (`0.2126 R + 0.7152 G + 0.0722 B`).
/// - Neutral grays `(v, v, v)` are invariant for every `saturation` value.
pub fn saturation_color_matrix(saturation: f32) -> [f32; 20] {
    const R_LUM: f32 = 0.2126;
    const G_LUM: f32 = 0.7152;
    const B_LUM: f32 = 0.0722;

    let s = if saturation.is_finite() {
        saturation.max(0.0)
    } else {
        1.0
    };
    let inv = 1.0 - s;
    let sr = inv * R_LUM;
    let sg = inv * G_LUM;
    let sb = inv * B_LUM;

    [
        sr + s, sr,     sr,     0.0,
        sg,     sg + s, sg,     0.0,
        sb,     sb,     sb + s, 0.0,
        0.0,    0.0,    0.0,    1.0,
        0.0,    0.0,    0.0,    0.0,
    ]
}

/// Generates a closed clockwise polyline contour for a continuous `n = 4.0` superellipse
/// (squircle) rounded rectangle in local coordinates `[0, width] x [0, height]`.
///
/// Uses a two-branch exact parametrization of `u^4 + v^4 = 1` meeting at `u = v = 2^(-1/4)` so
/// point density remains smooth right into the `G2`-continuous zero-curvature tangent joins.
pub fn generate_squircle_contour(
    width: f32,
    height: f32,
    corner_radius: f32,
    steps_per_half_corner: usize,
) -> Vec<[f32; 2]> {
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return Vec::new();
    }

    let max_r = width.min(height) * 0.5;
    let r = if corner_radius.is_finite() {
        corner_radius.clamp(0.0, max_r)
    } else {
        0.0
    };

    if r <= 1e-4 {
        return vec![[0.0, 0.0], [width, 0.0], [width, height], [0.0, height]];
    }

    let half_steps = steps_per_half_corner.max(2);
    // Exact diagonal intersection where u = v on u^4 + v^4 = 1: 2^(-1/4).
    let diag = 0.5_f32.powf(0.25);

    // Build one canonical first-quadrant superellipse quarter-arc from (0, 1) to (1, 0):
    //   Branch 1: u increases linearly 0 -> diag, v = (1 - u^4)^(1/4)
    //   Branch 2: v decreases linearly diag -> 0, u = (1 - v^4)^(1/4)
    let mut quarter = Vec::with_capacity(half_steps * 2 + 1);
    for i in 0..=half_steps {
        let t = i as f32 / half_steps as f32;
        let u = t * diag;
        let v = (1.0 - u.powi(4)).max(0.0).powf(0.25);
        quarter.push([u, v]);
    }
    for i in 1..=half_steps {
        let t = i as f32 / half_steps as f32;
        let v = (1.0 - t) * diag;
        let u = (1.0 - v.powi(4)).max(0.0).powf(0.25);
        quarter.push([u, v]);
    }

    let cx_l = r;
    let cx_r = width - r;
    let cy_t = r;
    let cy_b = height - r;

    let mut pts: Vec<[f32; 2]> = Vec::with_capacity(quarter.len() * 4);
    let mut push_unique = |p: [f32; 2]| {
        if let Some(last) = pts.last()
            && (last[0] - p[0]).abs() <= 1e-5
            && (last[1] - p[1]).abs() <= 1e-5
        {
            return;
        }
        pts.push(p);
    };

    // 1. Top-right corner: (cx_r, 0) -> (width, cy_t)
    for &[u, v] in &quarter {
        push_unique([cx_r + r * u, cy_t - r * v]);
    }
    // 2. Bottom-right corner: (width, cy_b) -> (cx_r, height)
    for &[u, v] in quarter.iter().rev() {
        push_unique([cx_r + r * u, cy_b + r * v]);
    }
    // 3. Bottom-left corner: (cx_l, height) -> (0, cy_b)
    for &[u, v] in &quarter {
        push_unique([cx_l - r * u, cy_b + r * v]);
    }
    // 4. Top-left corner: (0, cy_t) -> (cx_l, 0)
    for &[u, v] in quarter.iter().rev() {
        push_unique([cx_l - r * u, cy_t - r * v]);
    }

    // Remove trailing duplicate of starting point if width == 2*r closed onto pts[0].
    if pts.len() > 1 {
        let first = pts[0];
        if let Some(last) = pts.last()
            && (last[0] - first[0]).abs() <= 1e-5
            && (last[1] - first[1]).abs() <= 1e-5
        {
            pts.pop();
        }
    }

    pts
}

#[inline]
fn apple_continuous_rho(e: f32, theta: f32) -> f32 {
    let u = theta * (4.0 / std::f32::consts::PI) - 1.0;
    let u2 = u * u;
    e * (1.146_023 + u2 * (-0.375_731_6 + u2 * (0.307_966_1 - 0.077_243_54 * u2)))
}

/// Generates a closed clockwise polyline contour matching Rune's `El::continuous_corners()`
/// (`sd_continuous` in `vendor/rune/crates/rune/src/shaders/clip.wgsl`, Apple's `K = 1.52866483`
/// continuous corner curve) in local coordinates `[0, width] x [0, height]`.
///
/// Using the exact same mathematical curve as Rune's GPU shader prevents DirectComposition's
/// `HostBackdrop` clip from protruding past Rune's antialiased corners (`u^4 + v^4 = 1` sits
/// ~3.3 DIP outside Apple's continuous corner at `r = 18 DIP`, causing corner aliasing).
pub fn generate_apple_continuous_contour(
    width: f32,
    height: f32,
    corner_radius: f32,
    steps_per_corner: usize,
) -> Vec<[f32; 2]> {
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return Vec::new();
    }

    let half_x = width * 0.5;
    let half_y = height * 0.5;
    let max_r = half_x.min(half_y);
    let r = if corner_radius.is_finite() {
        corner_radius.clamp(0.0, max_r)
    } else {
        0.0
    };

    if r <= 1e-4 {
        return vec![[0.0, 0.0], [width, 0.0], [width, height], [0.0, height]];
    }

    let steps = steps_per_corner.max(4);
    let e = APPLE_CONTINUOUS_K * r;

    // When `e > half_y` or `e > half_x`, bisect the exact angle where the curve meets the
    // horizontal/vertical midline (`q.y == half_y` or `q.x == half_x`) so full-height pills stay
    // smooth and strictly inside `[0, width] x [0, height]`.
    let mut theta_min = 0.0_f32;
    if e > half_y {
        let mut lo = 0.0_f32;
        let mut hi = std::f32::consts::FRAC_PI_2;
        for _ in 0..16 {
            let mid = 0.5 * (lo + hi);
            let qy = e - apple_continuous_rho(e, mid) * mid.sin();
            if qy > half_y {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        theta_min = 0.5 * (lo + hi);
    }

    let mut theta_max = std::f32::consts::FRAC_PI_2;
    if e > half_x {
        let mut lo = theta_min;
        let mut hi = std::f32::consts::FRAC_PI_2;
        for _ in 0..16 {
            let mid = 0.5 * (lo + hi);
            let qx = e - apple_continuous_rho(e, mid) * mid.cos();
            if qx > half_x {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        theta_max = 0.5 * (lo + hi);
    }

    // Build one canonical corner arc `(qx, qy)` = inward distances from the corner's vertical and
    // horizontal outer edges, ordered from top edge (`theta_max`) to right edge (`theta_min`).
    let mut quarter = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let frac = i as f32 / steps as f32;
        let theta = theta_max + (theta_min - theta_max) * frac;
        let rho = apple_continuous_rho(e, theta);
        let qx = (e - rho * theta.cos()).clamp(0.0, half_x);
        let qy = (e - rho * theta.sin()).clamp(0.0, half_y);
        quarter.push([qx, qy]);
    }

    let mut pts: Vec<[f32; 2]> = Vec::with_capacity(quarter.len() * 4);
    let mut push_unique = |p: [f32; 2]| {
        if let Some(last) = pts.last()
            && (last[0] - p[0]).abs() <= 1e-5
            && (last[1] - p[1]).abs() <= 1e-5
        {
            return;
        }
        pts.push(p);
    };

    // 1. Top-right corner: top edge -> right edge.
    for &[qx, qy] in &quarter {
        push_unique([width - qx, qy]);
    }
    // 2. Bottom-right corner: right edge -> bottom edge.
    for &[qx, qy] in quarter.iter().rev() {
        push_unique([width - qx, height - qy]);
    }
    // 3. Bottom-left corner: bottom edge -> left edge.
    for &[qx, qy] in &quarter {
        push_unique([qx, height - qy]);
    }
    // 4. Top-left corner: left edge -> top edge.
    for &[qx, qy] in quarter.iter().rev() {
        push_unique([qx, qy]);
    }

    if pts.len() > 1 {
        let first = pts[0];
        if let Some(last) = pts.last()
            && (last[0] - first[0]).abs() <= 1e-5
            && (last[1] - first[1]).abs() <= 1e-5
        {
            pts.pop();
        }
    }

    pts
}

#[inline]
fn sd_rounded_rect_cpu(px: f32, py: f32, half_x: f32, half_y: f32, r: f32) -> f32 {
    let qx = px.abs() - (half_x - r);
    let qy = py.abs() - (half_y - r);
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

#[inline]
fn sd_continuous_cpu(px: f32, py: f32, half_x: f32, half_y: f32, r: f32) -> f32 {
    let e = APPLE_CONTINUOUS_K * r;
    let qx = half_x - px.abs();
    let qy = half_y - py.abs();
    let vx = e - qx;
    let vy = e - qy;
    if vx <= 0.0 || vy <= 0.0 {
        (-qx).max(-qy)
    } else {
        let theta = vy.atan2(vx);
        vx.hypot(vy) - apple_continuous_rho(e, theta)
    }
}

#[inline]
fn sd_squircle_ln_cpu(px: f32, py: f32, half_x: f32, half_y: f32, e: f32, n: f32) -> f32 {
    let qx = half_x - px.abs();
    let qy = half_y - py.abs();
    let vx = e - qx;
    let vy = e - qy;
    if vx <= 0.0 || vy <= 0.0 {
        return (-qx).max(-qy);
    }
    let inv_e = 1.0 / e.max(1e-4);
    let vnx = vx * inv_e;
    let vny = vy * inv_e;
    let f = vnx.powf(n) + vny.powf(n) - 1.0;
    let gx = vnx.powf(n - 1.0);
    let gy = vny.powf(n - 1.0);
    let grad = (n * inv_e) * (gx * gx + gy * gy).max(1e-8).sqrt();
    f / grad
}

/// Evaluates the exact CPU mirror of `liquid_glass.wgsl`'s `sd_figma_squircle(p, half, r, sm)`
/// at centered point `(px, py)` for half-extents `(half_x, half_y)`, corner radius `r`, and
/// Figma `cornerSmoothing` `sm ∈ [0.0, 1.0]`.
#[inline]
pub fn eval_figma_squircle_sdf(
    px: f32,
    py: f32,
    half_x: f32,
    half_y: f32,
    corner_radius: f32,
    corner_smoothing: f32,
) -> f32 {
    let r = corner_radius.abs().min(half_x.min(half_y));
    let sm = corner_smoothing.clamp(0.0, 1.0);
    let d_circ = sd_rounded_rect_cpu(px, py, half_x, half_y, r);
    if sm <= 0.001 || r <= 1e-4 {
        return d_circ;
    }
    let d_cont = sd_continuous_cpu(px, py, half_x, half_y, r);
    if sm <= 0.601 {
        let t = sm / 0.6;
        return d_circ + (d_cont - d_circ) * t;
    }
    let t = ((sm - 0.6) / 0.4).clamp(0.0, 1.0);
    let k = APPLE_CONTINUOUS_K + (2.0 - APPLE_CONTINUOUS_K) * t;
    let e = (k * r).min(half_x.min(half_y));
    let n = 4.0 + (2.75 - 4.0) * t;
    let d_ln = sd_squircle_ln_cpu(px, py, half_x, half_y, e, n);
    d_cont + (d_ln - d_cont) * t
}

/// Generates a closed clockwise polyline contour matching `liquid_glass.wgsl`'s parameterized
/// `sd_figma_squircle` curve across the entire Figma `cornerSmoothing` range `[0.0, 1.0]`:
/// - `sm = 0.0`: exact circular rounded rectangle (`n = 2.0`),
/// - `sm = 0.6` ([`FIGMA_CORNER_SMOOTHING_DEFAULT`]): Apple Core Animation continuous corner
///   (`CONTINUOUS_K = 1.52866483`), identical to [`generate_apple_continuous_contour`],
/// - `sm = 1.0` ([`FIGMA_CORNER_SMOOTHING_FULL`]): full superellipse smoothing (`K = 2.0`, `n = 2.75`),
///   used by macOS 27 Menu and Notification Liquid Glass shells.
///
/// DirectComposition `HostBackdrop` clips built from this contour track Rune's GPU shader zero
/// isosurface to `< 0.01 px` with zero corner overhang or aliasing.
pub fn generate_figma_squircle_contour(
    width: f32,
    height: f32,
    corner_radius: f32,
    corner_smoothing: f32,
    steps_per_corner: usize,
) -> Vec<[f32; 2]> {
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return Vec::new();
    }

    let sm = if corner_smoothing.is_finite() {
        corner_smoothing.clamp(0.0, 1.0)
    } else {
        FIGMA_CORNER_SMOOTHING_DEFAULT
    };

    // Fast analytic path for Apple's canonical `sm = 0.6` continuous corner.
    if (sm - FIGMA_CORNER_SMOOTHING_DEFAULT).abs() <= 0.001 {
        return generate_apple_continuous_contour(width, height, corner_radius, steps_per_corner);
    }

    let half_x = width * 0.5;
    let half_y = height * 0.5;
    let max_r = half_x.min(half_y);
    let r = if corner_radius.is_finite() {
        corner_radius.clamp(0.0, max_r)
    } else {
        0.0
    };
    if r <= 1e-4 {
        return vec![[0.0, 0.0], [width, 0.0], [width, height], [0.0, height]];
    }

    let steps = steps_per_corner.max(4);
    let k_eff = if sm <= 0.001 {
        1.0
    } else if sm <= 0.601 {
        APPLE_CONTINUOUS_K
    } else {
        let t = ((sm - 0.6) / 0.4).clamp(0.0, 1.0);
        APPLE_CONTINUOUS_K + (2.0 - APPLE_CONTINUOUS_K) * t
    };
    let ex = (k_eff * r).min(half_x);
    let ey = (k_eff * r).min(half_y);
    let ox = half_x - ex;
    let oy = half_y - ey;
    let rho_hi = ex.hypot(ey) + 1.0;

    // Trace the top-right corner zero isosurface (`eval_figma_squircle_sdf == 0`) from the top
    // tangent join (`theta = pi/2`) to the right tangent join (`theta = 0`), storing inward corner
    // offsets `(qx, qy)` in `[0, half_x] x [0, half_y]`.
    let mut quarter = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let frac = i as f32 / steps as f32;
        let theta = std::f32::consts::FRAC_PI_2 * (1.0 - frac);
        let cos_t = theta.cos();
        let sin_t = theta.sin();
        let mut lo = 0.0_f32;
        let mut hi = rho_hi;
        for _ in 0..24 {
            let mid = 0.5 * (lo + hi);
            let px = ox + mid * cos_t;
            let py = oy + mid * sin_t;
            if eval_figma_squircle_sdf(px, py, half_x, half_y, r, sm) <= 0.0 {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let rho = 0.5 * (lo + hi);
        let px = (ox + rho * cos_t).clamp(0.0, half_x);
        let py = (oy + rho * sin_t).clamp(0.0, half_y);
        let qx = (half_x - px).clamp(0.0, half_x);
        let qy = (half_y - py).clamp(0.0, half_y);
        quarter.push([qx, qy]);
    }

    let mut pts: Vec<[f32; 2]> = Vec::with_capacity(quarter.len() * 4);
    let mut push_unique = |p: [f32; 2]| {
        if let Some(last) = pts.last()
            && (last[0] - p[0]).abs() <= 1e-5
            && (last[1] - p[1]).abs() <= 1e-5
        {
            return;
        }
        pts.push(p);
    };

    // 1. Top-right corner: top edge -> right edge.
    for &[qx, qy] in &quarter {
        push_unique([width - qx, qy]);
    }
    // 2. Bottom-right corner: right edge -> bottom edge.
    for &[qx, qy] in quarter.iter().rev() {
        push_unique([width - qx, height - qy]);
    }
    // 3. Bottom-left corner: bottom edge -> left edge.
    for &[qx, qy] in &quarter {
        push_unique([qx, height - qy]);
    }
    // 4. Top-left corner: left edge -> top edge.
    for &[qx, qy] in quarter.iter().rev() {
        push_unique([qx, qy]);
    }

    if pts.len() > 1 {
        let first = pts[0];
        if let Some(last) = pts.last()
            && (last[0] - first[0]).abs() <= 1e-5
            && (last[1] - first[1]).abs() <= 1e-5
        {
            pts.pop();
        }
    }

    pts
}

thread_local! {
    static DISPATCHER_QUEUE: RefCell<Option<DispatcherQueueController>> = const { RefCell::new(None) };
    static SHARED_COMPOSITOR: RefCell<Option<Compositor>> = const { RefCell::new(None) };
    static SHARED_D2D_FACTORY: RefCell<Option<ID2D1Factory>> = const { RefCell::new(None) };
}

fn shared_compositor() -> Result<Compositor> {
    if let Some(existing) = SHARED_COMPOSITOR.with(|cell| cell.borrow().clone()) {
        return Ok(existing);
    }
    let compositor = Compositor::new()
        .map_err(|e| CompositorError::win32("Compositor::new", e.to_string()))?;
    SHARED_COMPOSITOR.with(|cell| *cell.borrow_mut() = Some(compositor.clone()));
    Ok(compositor)
}

fn shared_d2d_factory() -> std::result::Result<ID2D1Factory, windows_core::Error> {
    if let Some(existing) = SHARED_D2D_FACTORY.with(|cell| cell.borrow().clone()) {
        return Ok(existing);
    }
    // SAFETY: `D2D1CreateFactory` with `None` options is safe on any thread.
    let factory =
        unsafe { D2D1CreateFactory::<ID2D1Factory>(D2D1_FACTORY_TYPE_MULTI_THREADED, None) }?;
    SHARED_D2D_FACTORY.with(|cell| *cell.borrow_mut() = Some(factory.clone()));
    Ok(factory)
}

/// Releases the calling thread's cached WinRT `Compositor`, `ID2D1Factory`, and
/// `DispatcherQueueController` in reverse creation order.
///
/// Must be called strictly before `OleUninitialize()` / `CoUninitialize()` tears down the UI
/// thread's STA apartment so thread-exit TLS destructors never call `Release()` on a torn-down
/// COM apartment.
pub fn release_thread_backdrop_state() {
    let _ = SHARED_COMPOSITOR.try_with(|cell| {
        if let Some(compositor) = cell.borrow_mut().take() {
            let _ = compositor.Close();
        }
    });
    let _ = SHARED_D2D_FACTORY.try_with(|cell| {
        let _ = cell.borrow_mut().take();
    });
    let _ = DISPATCHER_QUEUE.try_with(|cell| {
        let _ = cell.borrow_mut().take();
    });
}

/// Ensures the calling UI thread has a WinRT `DispatcherQueue` required by `Compositor::new()`.
///
/// Reuses any existing thread queue (`DispatcherQueue::GetForCurrentThread()`), calls the official
/// `Win32::System::WinRT::CreateDispatcherQueueController` binding, and cleanly handles
/// `RPC_E_WRONG_THREAD` / COM-apartment mismatches without ever panicking.
fn ensure_dispatcher_queue() -> Result<()> {
    if DISPATCHER_QUEUE.with(|cell| cell.borrow().is_some()) {
        return Ok(());
    }
    if DispatcherQueue::GetForCurrentThread().is_ok() {
        return Ok(());
    }

    // SAFETY: Calls the documented WinRT `CreateDispatcherQueueController` API to bind a
    // `DispatcherQueue` to the current UI thread.
    unsafe {
        // Try `DQTAT_COM_NONE` first (winit/Rune already initialized COM on the UI thread);
        // if that fails (e.g. uninitialized thread or apartment mismatch), retry with STA.
        let mut last_err = None;
        for apartment_type in [DQTAT_COM_NONE, DQTAT_COM_STA] {
            let options = DispatcherQueueOptions {
                dwSize: size_of::<DispatcherQueueOptions>() as u32,
                threadType: DQTYPE_THREAD_CURRENT,
                apartmentType: apartment_type,
            };
            match CreateDispatcherQueueController(options) {
                Ok(controller) => {
                    DISPATCHER_QUEUE.with(|cell| *cell.borrow_mut() = Some(controller));
                    return Ok(());
                }
                Err(err) => {
                    // Another component may have raced or already registered a thread queue.
                    if DispatcherQueue::GetForCurrentThread().is_ok() {
                        return Ok(());
                    }
                    last_err = Some(err);
                }
            }
        }

        let detail = last_err
            .map(|err| err.to_string())
            .unwrap_or_else(|| "unknown error".to_string());
        Err(CompositorError::win32(
            "CreateDispatcherQueueController",
            detail,
        ))
    }
}

/// Calls `DwmSetWindowAttribute(hwnd, DWMWA_USE_HOSTBACKDROPBRUSH, &enabled, 4)` on Windows 11
/// (Build 22000+), treating older Windows builds as a clean no-op.
fn set_dwm_host_backdrop(hwnd: HWND, enabled: bool) -> Result<()> {
    if !crate::window_style::is_win11_or_newer() {
        return Ok(());
    }
    let value: BOOL = if enabled { TRUE } else { BOOL(0) };
    // SAFETY: `hwnd` is a validated top-level window; `value` is a 4-byte Win32 `BOOL`.
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_HOSTBACKDROPBRUSH,
            (&raw const value).cast(),
            size_of::<BOOL>() as u32,
        )
        .map_err(|e| {
            CompositorError::win32(
                "DwmSetWindowAttribute(DWMWA_USE_HOSTBACKDROPBRUSH)",
                e.to_string(),
            )
        })
    }
}

// ---------------------------------------------------------------------------
// Numerics helpers (zero extra `windows-numerics` direct dependency needed)
// ---------------------------------------------------------------------------

#[inline]
fn vec2_zero<T: Default>(_: fn(&SpriteVisual) -> windows_core::Result<T>) -> T {
    T::default()
}

// ---------------------------------------------------------------------------
// Direct2D -> WinRT CompositionPath interop (`IGeometrySource2DInterop`)
// ---------------------------------------------------------------------------

#[implement(IGeometrySource2D, IGeometrySource2DInterop)]
struct D2DGeometrySource {
    geometry: ID2D1Geometry,
}

impl IGeometrySource2D_Impl for D2DGeometrySource_Impl {}

impl IGeometrySource2DInterop_Impl for D2DGeometrySource_Impl {
    fn GetGeometry(&self) -> windows_core::Result<ID2D1Geometry> {
        Ok(self.geometry.clone())
    }

    fn TryGetGeometryUsingFactory(
        &self,
        _factory: Ref<ID2D1Factory>,
    ) -> windows_core::Result<ID2D1Geometry> {
        Ok(self.geometry.clone())
    }
}

fn build_squircle_composition_path(
    factory: &ID2D1Factory,
    width: f32,
    height: f32,
    corner_radius: f32,
    corner_smoothing: f32,
) -> windows_core::Result<CompositionPath> {
    let points = generate_figma_squircle_contour(
        width,
        height,
        corner_radius,
        corner_smoothing,
        APPLE_CONTINUOUS_STEPS_PER_CORNER,
    );
    let _ = SQUIRCLE_STEPS_PER_HALF_CORNER;
    if points.len() < 3 {
        return Err(E_INVALIDARG.into());
    }

    let d2d_points: Vec<_> = points
        .iter()
        .map(|&[x, y]| {
            let mut v = vec2_zero(SpriteVisual::Size);
            v.X = x;
            v.Y = y;
            v
        })
        .collect();

    // SAFETY: `factory` is a live `ID2D1Factory`, and `sink` is properly closed before returning.
    let path_geometry = unsafe {
        let path = factory.CreatePathGeometry()?;
        let sink = path.Open()?;
        sink.SetFillMode(D2D1_FILL_MODE_WINDING);
        sink.BeginFigure(d2d_points[0], D2D1_FIGURE_BEGIN_FILLED);
        sink.AddLines(&d2d_points[1..]);
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close()?;
        let geo: ID2D1Geometry = path.cast()?;
        geo
    };

    let source: IGeometrySource2D = D2DGeometrySource {
        geometry: path_geometry,
    }
    .into();
    CompositionPath::Create(&source)
}

fn create_squircle_path_geometry(
    factory: &ID2D1Factory,
    compositor: &Compositor,
    width: f32,
    height: f32,
    corner_radius: f32,
    corner_smoothing: f32,
) -> windows_core::Result<(CompositionGeometricClip, CompositionPathGeometry)> {
    let comp_path = build_squircle_composition_path(
        factory,
        width,
        height,
        corner_radius,
        corner_smoothing,
    )?;
    let comp_geo = compositor.CreatePathGeometryWithPath(&comp_path)?;
    let clip = compositor.CreateGeometricClipWithGeometry(&comp_geo)?;
    Ok((clip, comp_geo))
}

fn update_rounded_rect_geometry(
    geo: &CompositionRoundedRectangleGeometry,
    width: f32,
    height: f32,
    corner_radius: f32,
) -> windows_core::Result<()> {
    let origin = vec2_zero(SpriteVisual::Size);
    let mut size = vec2_zero(SpriteVisual::Size);
    size.X = width;
    size.Y = height;
    let mut radius = vec2_zero(SpriteVisual::Size);
    radius.X = corner_radius;
    radius.Y = corner_radius;

    geo.SetOffset(origin)?;
    geo.SetSize(size)?;
    geo.SetCornerRadius(radius)?;
    Ok(())
}

fn create_rounded_rect_clip(
    compositor: &Compositor,
    width: f32,
    height: f32,
    corner_radius: f32,
) -> windows_core::Result<(CompositionGeometricClip, CompositionRoundedRectangleGeometry)> {
    let geo = compositor.CreateRoundedRectangleGeometry()?;
    update_rounded_rect_geometry(&geo, width, height, corner_radius)?;
    let clip = compositor.CreateGeometricClipWithGeometry(&geo)?;
    Ok((clip, geo))
}

// ---------------------------------------------------------------------------
// Optional D2D1 Composition Effect Graph (GaussianBlur -> ColorMatrix)
// ---------------------------------------------------------------------------

#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
struct GaussianBlurEffect {
    name: RefCell<HSTRING>,
    source: IGraphicsEffectSource,
    standard_deviation: f32,
}

impl IGraphicsEffectSource_Impl for GaussianBlurEffect_Impl {}

impl IGraphicsEffect_Impl for GaussianBlurEffect_Impl {
    fn Name(&self) -> windows_core::Result<HSTRING> {
        Ok(self.name.borrow().clone())
    }

    fn SetName(&self, name: &HSTRING) -> windows_core::Result<()> {
        *self.name.borrow_mut() = name.clone();
        Ok(())
    }
}

impl IGraphicsEffectD2D1Interop_Impl for GaussianBlurEffect_Impl {
    fn GetEffectId(&self) -> windows_core::Result<GUID> {
        Ok(CLSID_D2D1GaussianBlur)
    }

    fn GetNamedPropertyMapping(
        &self,
        _name: &PCWSTR,
        _index: *mut u32,
        _mapping: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING,
    ) -> windows_core::Result<()> {
        Err(E_INVALIDARG.into())
    }

    fn GetPropertyCount(&self) -> windows_core::Result<u32> {
        Ok(3)
    }

    fn GetProperty(&self, index: u32) -> windows_core::Result<IPropertyValue> {
        let inspectable = match index {
            i if i == D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32 => {
                PropertyValue::CreateSingle(self.standard_deviation)?
            }
            i if i == D2D1_GAUSSIANBLUR_PROP_OPTIMIZATION.0 as u32 => {
                PropertyValue::CreateUInt32(D2D1_GAUSSIANBLUR_OPTIMIZATION_BALANCED.0 as u32)?
            }
            i if i == D2D1_GAUSSIANBLUR_PROP_BORDER_MODE.0 as u32 => {
                PropertyValue::CreateUInt32(D2D1_BORDER_MODE_HARD.0 as u32)?
            }
            _ => return Err(E_INVALIDARG.into()),
        };
        inspectable.cast()
    }

    fn GetSource(&self, index: u32) -> windows_core::Result<IGraphicsEffectSource> {
        if index == 0 {
            Ok(self.source.clone())
        } else {
            Err(E_INVALIDARG.into())
        }
    }

    fn GetSourceCount(&self) -> windows_core::Result<u32> {
        Ok(1)
    }
}

#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
struct SaturationColorMatrixEffect {
    name: RefCell<HSTRING>,
    source: IGraphicsEffectSource,
    matrix: [f32; 20],
}

impl IGraphicsEffectSource_Impl for SaturationColorMatrixEffect_Impl {}

impl IGraphicsEffect_Impl for SaturationColorMatrixEffect_Impl {
    fn Name(&self) -> windows_core::Result<HSTRING> {
        Ok(self.name.borrow().clone())
    }

    fn SetName(&self, name: &HSTRING) -> windows_core::Result<()> {
        *self.name.borrow_mut() = name.clone();
        Ok(())
    }
}

impl IGraphicsEffectD2D1Interop_Impl for SaturationColorMatrixEffect_Impl {
    fn GetEffectId(&self) -> windows_core::Result<GUID> {
        Ok(CLSID_D2D1ColorMatrix)
    }

    fn GetNamedPropertyMapping(
        &self,
        _name: &PCWSTR,
        _index: *mut u32,
        _mapping: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING,
    ) -> windows_core::Result<()> {
        Err(E_INVALIDARG.into())
    }

    fn GetPropertyCount(&self) -> windows_core::Result<u32> {
        Ok(3)
    }

    fn GetProperty(&self, index: u32) -> windows_core::Result<IPropertyValue> {
        let inspectable = match index {
            i if i == D2D1_COLORMATRIX_PROP_COLOR_MATRIX.0 as u32 => {
                PropertyValue::CreateSingleArray(&self.matrix)?
            }
            i if i == D2D1_COLORMATRIX_PROP_ALPHA_MODE.0 as u32 => {
                PropertyValue::CreateUInt32(D2D1_COLORMATRIX_ALPHA_MODE_PREMULTIPLIED.0 as u32)?
            }
            i if i == D2D1_COLORMATRIX_PROP_CLAMP_OUTPUT.0 as u32 => {
                PropertyValue::CreateBoolean(true)?
            }
            _ => return Err(E_INVALIDARG.into()),
        };
        inspectable.cast()
    }

    fn GetSource(&self, index: u32) -> windows_core::Result<IGraphicsEffectSource> {
        if index == 0 {
            Ok(self.source.clone())
        } else {
            Err(E_INVALIDARG.into())
        }
    }

    fn GetSourceCount(&self) -> windows_core::Result<u32> {
        Ok(1)
    }
}

const RAW_HOST_BACKDROP_ENV: &str = "RUNE_SHELL_RAW_HOST_BACKDROP";

fn parse_raw_host_backdrop_env(val: Option<&str>) -> bool {
    matches!(
        val.map(str::trim),
        Some("1" | "true" | "TRUE" | "yes" | "YES")
    )
}

fn raw_host_backdrop_override_enabled() -> bool {
    parse_raw_host_backdrop_env(std::env::var(RAW_HOST_BACKDROP_ENV).ok().as_deref())
}

fn try_create_frosted_effect_brush(
    compositor: &Compositor,
    host_backdrop: &CompositionBackdropBrush,
    style: BackdropStyle,
) -> windows_core::Result<(CompositionBrush, CompositionEffectFactory)> {
    let source_name = HSTRING::from("Backdrop");
    let source_param: IGraphicsEffectSource =
        CompositionEffectSourceParameter::Create(&source_name)?.cast()?;

    let blur_effect: IGraphicsEffectSource = GaussianBlurEffect {
        name: RefCell::new(HSTRING::from("BackdropBlur")),
        source: source_param,
        standard_deviation: style.blur_sigma.max(0.0),
    }
    .into();

    let sat_effect: IGraphicsEffect = SaturationColorMatrixEffect {
        name: RefCell::new(HSTRING::from("BackdropSaturation")),
        source: blur_effect,
        matrix: saturation_color_matrix(style.saturation),
    }
    .into();

    let factory = compositor.CreateEffectFactory(&sat_effect)?;
    let effect_brush = factory.CreateBrush()?;
    effect_brush.SetSourceParameter(&source_name, host_backdrop)?;
    let brush: CompositionBrush = effect_brush.cast()?;
    Ok((brush, factory))
}

// ---------------------------------------------------------------------------
// Active clip & controller
// ---------------------------------------------------------------------------

enum ActiveClip {
    None,
    Squircle(CompositionGeometricClip, CompositionPathGeometry),
    RoundedRect(CompositionGeometricClip, CompositionRoundedRectangleGeometry),
}

impl ActiveClip {
    fn close(self) {
        match self {
            Self::None => {}
            Self::Squircle(clip, geo) => {
                let _ = clip.Close();
                let _ = geo.Close();
            }
            Self::RoundedRect(clip, geo) => {
                let _ = clip.Close();
                let _ = geo.Close();
            }
        }
    }

    fn is_squircle(&self) -> bool {
        matches!(self, Self::Squircle(_, _))
    }
}

struct ExtraBackdropSlot {
    visual: SpriteVisual,
    clip: ActiveClip,
    last_region: Option<PhysicalBackdropRegion>,
    last_corner_smoothing: f32,
    is_visible: bool,
    cleared_hidden: bool,
}

impl ExtraBackdropSlot {
    fn hide(&mut self, compositor: &Compositor) -> Result<()> {
        if !self.is_visible && self.last_region.is_none() && self.cleared_hidden {
            return Ok(());
        }
        let _ = match &self.clip {
            ActiveClip::RoundedRect(_, geo) => update_rounded_rect_geometry(geo, 0.0, 0.0, 0.0),
            _ => {
                if let Ok((clip, geo)) = create_rounded_rect_clip(compositor, 0.0, 0.0, 0.0) {
                    if self.visual.SetClip(&clip).is_ok() {
                        std::mem::replace(&mut self.clip, ActiveClip::RoundedRect(clip, geo))
                            .close();
                    } else {
                        let _ = clip.Close();
                        let _ = geo.Close();
                    }
                }
                Ok(())
            }
        };
        let zero_size = vec2_zero(SpriteVisual::Size);
        let _ = self.visual.SetSize(zero_size);
        self.visual.SetIsVisible(false).map_err(|e| {
            CompositorError::win32("SpriteVisual::SetIsVisible(false, extra)", e.to_string())
        })?;
        self.is_visible = false;
        self.last_region = None;
        self.cleared_hidden = true;
        Ok(())
    }

    fn close(mut self) {
        let clip = std::mem::replace(&mut self.clip, ActiveClip::None);
        clip.close();
        let _ = self.visual.SetClip(None);
        let _ = self.visual.SetBrush(None);
        let _ = self.visual.Close();
    }
}

#[allow(clippy::too_many_arguments)]
fn update_sprite_visual_region(
    compositor: &Compositor,
    d2d_factory: Option<&ID2D1Factory>,
    visual: &SpriteVisual,
    clip: &mut ActiveClip,
    last_region: &mut Option<PhysicalBackdropRegion>,
    last_corner_smoothing: &mut f32,
    is_visible: &mut bool,
    cleared_hidden: &mut bool,
    last_fallback_reason: &mut Option<String>,
    phys: PhysicalBackdropRegion,
    eff_sm: f32,
) -> Result<bool> {
    let want_squircle = eff_sm > 0.001 && phys.corner_radius > 0.0;
    if *last_region == Some(phys)
        && clip.is_squircle() == want_squircle
        && (!want_squircle || (*last_corner_smoothing - eff_sm).abs() < 1e-4)
        && !matches!(clip, ActiveClip::None)
    {
        if !*is_visible {
            visual.SetIsVisible(true).map_err(|e| {
                CompositorError::win32("SpriteVisual::SetIsVisible(true)", e.to_string())
            })?;
            *is_visible = true;
            *cleared_hidden = false;
            return Ok(true);
        }
        return Ok(false);
    }

    let mut offset = Plane::default().Normal;
    offset.X = phys.x;
    offset.Y = phys.y;
    offset.Z = 0.0;
    visual
        .SetOffset(offset)
        .map_err(|e| CompositorError::win32("SpriteVisual::SetOffset", e.to_string()))?;

    let mut size = vec2_zero(SpriteVisual::Size);
    size.X = phys.width;
    size.Y = phys.height;
    visual
        .SetSize(size)
        .map_err(|e| CompositorError::win32("SpriteVisual::SetSize", e.to_string()))?;

    if !want_squircle {
        let corner_radius = if phys.corner_radius <= 0.0 {
            0.0
        } else {
            phys.corner_radius
        };
        let clip_context = if corner_radius == 0.0 {
            "SpriteVisual::SetClip(rect)"
        } else {
            "SpriteVisual::SetClip(circular_rounded)"
        };
        match clip {
            ActiveClip::RoundedRect(_, geo) => {
                update_rounded_rect_geometry(geo, phys.width, phys.height, corner_radius).map_err(
                    |e| CompositorError::win32("update_rounded_rect_geometry", e.to_string()),
                )?;
            }
            _ => {
                let (new_clip, geo) = create_rounded_rect_clip(
                    compositor,
                    phys.width,
                    phys.height,
                    corner_radius,
                )
                .map_err(|e| {
                    CompositorError::win32("create_rounded_rect_clip", e.to_string())
                })?;
                visual
                    .SetClip(&new_clip)
                    .map_err(|e| CompositorError::win32(clip_context, e.to_string()))?;
                std::mem::replace(clip, ActiveClip::RoundedRect(new_clip, geo)).close();
            }
        }
    } else {
        let mut updated_in_place = false;
        if let (Some(factory), ActiveClip::Squircle(_, path_geo)) = (d2d_factory, &*clip) {
            match build_squircle_composition_path(
                factory,
                phys.width,
                phys.height,
                phys.corner_radius,
                eff_sm,
            )
            .and_then(|path| path_geo.SetPath(&path))
            {
                Ok(()) => updated_in_place = true,
                Err(err) => {
                    let msg = format!(
                        "squircle path in-place SetPath failed ({err}); falling back to RoundedRectangleGeometry"
                    );
                    eprintln!("[shell-compositor] warning: {msg}");
                    *last_fallback_reason = Some(msg);
                }
            }
        }

        if !updated_in_place {
            let squircle_result = match d2d_factory {
                Some(factory) => create_squircle_path_geometry(
                    factory,
                    compositor,
                    phys.width,
                    phys.height,
                    phys.corner_radius,
                    eff_sm,
                )
                .map_err(|err| {
                    let msg = format!(
                        "squircle CompositionPathGeometry creation failed ({err}); falling back to RoundedRectangleGeometry"
                    );
                    eprintln!("[shell-compositor] warning: {msg}");
                    *last_fallback_reason = Some(msg);
                })
                .ok(),
                None => None,
            };

            match squircle_result {
                Some((new_clip, geo)) => {
                    visual.SetClip(&new_clip).map_err(|e| {
                        CompositorError::win32("SpriteVisual::SetClip(squircle)", e.to_string())
                    })?;
                    std::mem::replace(clip, ActiveClip::Squircle(new_clip, geo)).close();
                }
                None => match clip {
                    ActiveClip::RoundedRect(_, geo) => {
                        update_rounded_rect_geometry(
                            geo,
                            phys.width,
                            phys.height,
                            phys.corner_radius,
                        )
                        .map_err(|e| {
                            CompositorError::win32("update_rounded_rect_geometry", e.to_string())
                        })?;
                    }
                    _ => {
                        let (new_clip, geo) = create_rounded_rect_clip(
                            compositor,
                            phys.width,
                            phys.height,
                            phys.corner_radius,
                        )
                        .map_err(|e| {
                            CompositorError::win32("create_rounded_rect_clip", e.to_string())
                        })?;
                        visual.SetClip(&new_clip).map_err(|e| {
                            CompositorError::win32("SpriteVisual::SetClip(rounded)", e.to_string())
                        })?;
                        std::mem::replace(clip, ActiveClip::RoundedRect(new_clip, geo)).close();
                    }
                },
            }
        }
    }

    visual
        .SetIsVisible(true)
        .map_err(|e| CompositorError::win32("SpriteVisual::SetIsVisible(true)", e.to_string()))?;
    *is_visible = true;
    *cleared_hidden = false;
    *last_region = Some(phys);
    *last_corner_smoothing = eff_sm;
    Ok(true)
}

/// Manages a synchronized `Windows.UI.Composition` `HostBackdrop` visual hosted underneath a
/// Rune `composition_topmost(true)` window.
///
/// Call [`HostBackdropController::attach`] inside `WindowSpec::on_created` with the window's raw
/// `HWND`, then call [`HostBackdropController::update_region`] (single card) or
/// [`HostBackdropController::update_regions`] (stacked toast cards) whenever geometry changes.
///
/// Implements `Send` so it can be stored inside `Arc<Mutex<Option<HostBackdropController>>>` for
/// `Send + Sync` UI layout callbacks invoked on the window thread.
pub struct HostBackdropController {
    hwnd: HWND,
    style: BackdropStyle,
    compositor: Compositor,
    target: DesktopWindowTarget,
    root: ContainerVisual,
    visual: SpriteVisual,
    extra_visuals: Vec<ExtraBackdropSlot>,
    host_backdrop: CompositionBackdropBrush,
    active_brush: CompositionBrush,
    effect_factory: Option<CompositionEffectFactory>,
    d2d_factory: Option<ID2D1Factory>,
    clip: ActiveClip,
    root_clip: ActiveClip,
    root_clip_size_px: Option<(i32, i32)>,
    last_region: Option<PhysicalBackdropRegion>,
    last_corner_smoothing: f32,
    is_visible: bool,
    cleared_hidden: bool,
    last_fallback_reason: Option<String>,
}

// SAFETY: WinRT `Windows.UI.Composition` types are agile COM objects, `ID2D1Factory` is created
// with `D2D1_FACTORY_TYPE_MULTI_THREADED`, and `HWND` is an opaque Win32 handle. Synchronized
// ownership transfer (e.g. via `Mutex`) to UI-thread callbacks is safe.
unsafe impl Send for HostBackdropController {}

impl HostBackdropController {
    /// Attaches a `HostBackdrop` composition target (`isTopmost = false`) to `hwnd` using the
    /// default macOS-grade frosted glass [`BackdropStyle`].
    pub fn attach(hwnd: isize) -> Result<Self> {
        Self::attach_with_style(hwnd, BackdropStyle::default())
    }

    /// Attaches a `HostBackdrop` composition target (`isTopmost = false`) to `hwnd` with a custom
    /// [`BackdropStyle`].
    pub fn attach_with_style(hwnd: isize, style: BackdropStyle) -> Result<Self> {
        if hwnd == 0 {
            return Err(CompositorError::InvalidHwnd(hwnd));
        }
        let hwnd_win = HWND(hwnd as *mut _);
        // SAFETY: `IsWindow` safely validates any HWND value.
        if unsafe { !IsWindow(Some(hwnd_win)).as_bool() } {
            return Err(CompositorError::InvalidHwnd(hwnd));
        }

        // 1. Enable DWM host backdrop brush sampling for this HWND (Windows 11 Build 22000+).
        set_dwm_host_backdrop(hwnd_win, true)?;

        // 2. Ensure a WinRT DispatcherQueue exists on this UI thread.
        ensure_dispatcher_queue()?;

        // 3. Reuse thread-shared WinRT Compositor and bind the non-topmost (`isTopmost = false`)
        //    slot so our HostBackdrop sits strictly underneath Rune's `composition_topmost(true)`
        //    swapchain without allocating duplicate Compositor instances across shell windows.
        let compositor = shared_compositor()?;
        let interop: ICompositorDesktopInterop = compositor.cast().map_err(|e| {
            CompositorError::win32("cast ICompositorDesktopInterop", e.to_string())
        })?;

        // SAFETY: `hwnd_win` is a live window whose `isTopmost = false` composition slot is free.
        let target = unsafe { interop.CreateDesktopWindowTarget(hwnd_win, false) }.map_err(|e| {
            CompositorError::win32("CreateDesktopWindowTarget(isTopmost=false)", e.to_string())
        })?;
        // Ensure partial-init failures immediately close `target` so the HWND's `isTopmost = false`
        // DirectComposition slot is released cleanly for subsequent attach retries.
        struct TargetInitGuard(Option<DesktopWindowTarget>);
        impl Drop for TargetInitGuard {
            fn drop(&mut self) {
                if let Some(t) = self.0.take() {
                    let _ = t.SetRoot(None);
                    let _ = t.Close();
                }
            }
        }
        let mut target_guard = TargetInitGuard(Some(target));
        let target_ref = target_guard.0.as_ref().expect("target initialized");

        let root = compositor
            .CreateContainerVisual()
            .map_err(|e| CompositorError::win32("CreateContainerVisual", e.to_string()))?;
        target_ref
            .SetRoot(&root)
            .map_err(|e| CompositorError::win32("DesktopWindowTarget::SetRoot", e.to_string()))?;

        // 4. Create HostBackdropBrush + optional D2D1 GaussianBlur/ColorMatrix effect brush.
        let host_backdrop = compositor
            .CreateHostBackdropBrush()
            .map_err(|e| CompositorError::win32("CreateHostBackdropBrush", e.to_string()))?;

        let raw_backdrop_override = raw_host_backdrop_override_enabled();
        if raw_backdrop_override && style.use_effect_brush {
            eprintln!(
                "[shell-compositor] info: {RAW_HOST_BACKDROP_ENV} enabled; skipping D2D1 effect brush and using raw HostBackdropBrush"
            );
        }
        let use_effect_brush = style.use_effect_brush && !raw_backdrop_override;

        let mut last_fallback_reason = None;
        let (active_brush, effect_factory) = if use_effect_brush {
            match try_create_frosted_effect_brush(&compositor, &host_backdrop, style) {
                Ok((brush, factory)) => (brush, Some(factory)),
                Err(err) => {
                    let msg = format!(
                        "HostBackdrop D2D1 effect brush failed ({err}); falling back to raw HostBackdropBrush"
                    );
                    eprintln!("[shell-compositor] warning: {msg}");
                    last_fallback_reason = Some(msg);
                    let fallback: CompositionBrush = host_backdrop.cast().map_err(|e| {
                        CompositorError::win32("cast HostBackdropBrush", e.to_string())
                    })?;
                    (fallback, None)
                }
            }
        } else {
            let brush: CompositionBrush = host_backdrop
                .cast()
                .map_err(|e| CompositorError::win32("cast HostBackdropBrush", e.to_string()))?;
            (brush, None)
        };

        let visual = compositor
            .CreateSpriteVisual()
            .map_err(|e| CompositorError::win32("CreateSpriteVisual", e.to_string()))?;
        visual
            .SetBrush(&active_brush)
            .map_err(|e| CompositorError::win32("SpriteVisual::SetBrush", e.to_string()))?;
        visual
            .SetIsVisible(false)
            .map_err(|e| CompositorError::win32("SpriteVisual::SetIsVisible", e.to_string()))?;

        root.Children()
            .map_err(|e| CompositorError::win32("ContainerVisual::Children", e.to_string()))?
            .InsertAtTop(&visual)
            .map_err(|e| CompositorError::win32("VisualCollection::InsertAtTop", e.to_string()))?;

        // 5. Reuse thread-shared multi-threaded D2D1 factory for continuous `n = 4.0` squircle clips.
        let d2d_factory = match shared_d2d_factory() {
            Ok(factory) => Some(factory),
            Err(err) => {
                let msg = format!(
                    "D2D1CreateFactory failed ({err}); squircle clips will fall back to RoundedRectangleGeometry"
                );
                eprintln!("[shell-compositor] warning: {msg}");
                last_fallback_reason = Some(msg);
                None
            }
        };

        let target = target_guard.0.take().expect("target live");
        Ok(Self {
            hwnd: hwnd_win,
            style,
            compositor,
            target,
            root,
            visual,
            extra_visuals: Vec::new(),
            host_backdrop,
            active_brush,
            effect_factory,
            d2d_factory,
            clip: ActiveClip::None,
            root_clip: ActiveClip::None,
            root_clip_size_px: None,
            last_region: None,
            last_corner_smoothing: FIGMA_CORNER_SMOOTHING_DEFAULT,
            is_visible: false,
            cleared_hidden: false,
            last_fallback_reason,
        })
    }

    /// Updates the `SpriteVisual` offset, size, and continuous Apple-curve (`sm = 0.6`,
    /// `CONTINUOUS_K = 1.52866483`) geometric clip in physical pixels derived from `region` (DIPs)
    /// and `dpi_scale`.
    pub fn update_region(&mut self, region: BackdropRegion, dpi_scale: f32) -> Result<()> {
        self.update_region_with_smoothing(region, dpi_scale, FIGMA_CORNER_SMOOTHING_DEFAULT)
    }

    /// Updates the `SpriteVisual` offset, size, and parameterized Figma `cornerSmoothing`
    /// geometric clip matching `liquid_glass.wgsl`'s `sd_figma_squircle` (`0.0` = circular,
    /// `0.6` = Apple `CONTINUOUS_K`, `1.0` = Menu/Notification full superellipse `K = 2.0, n = 2.75`).
    pub fn update_region_with_smoothing(
        &mut self,
        region: BackdropRegion,
        dpi_scale: f32,
        corner_smoothing: f32,
    ) -> Result<()> {
        let sm = if corner_smoothing.is_finite() {
            corner_smoothing.clamp(0.0, 1.0)
        } else {
            FIGMA_CORNER_SMOOTHING_DEFAULT
        };
        self.update_region_internal(region, dpi_scale, sm)
    }

    /// Updates the `SpriteVisual` offset, size, and circular (`n = 2.0`, `sm = 0.0`)
    /// rounded-rectangle geometric clip in physical pixels, matching Rune's `.radius(r).clip_rounded(r)`
    /// contour for popovers, Control Center, and Spotlight without superellipse corner mismatch.
    pub fn update_circular_rounded_region(
        &mut self,
        region: BackdropRegion,
        dpi_scale: f32,
    ) -> Result<()> {
        self.hide_extra_visuals()?;
        self.update_region_internal(region, dpi_scale, 0.0)
    }

    /// Updates multiple disjoint `HostBackdrop` squircle regions (`sm = 0.6`, Apple continuous
    /// corners) inside a single transparent overlay HWND (e.g. stacked desktop toast notification
    /// banners separated by transparent `10 DIP` gaps).
    pub fn update_regions(&mut self, regions: &[BackdropRegion], dpi_scale: f32) -> Result<()> {
        self.update_regions_with_smoothing(regions, dpi_scale, FIGMA_CORNER_SMOOTHING_DEFAULT)
    }

    /// Updates multiple disjoint `HostBackdrop` regions with explicit Figma `cornerSmoothing`
    /// (`0.0` circular, `0.6` Apple continuous, `1.0` full superellipse). Passing an empty slice
    /// (or all zero-area regions) atomically clears and hides every visual.
    pub fn update_regions_with_smoothing(
        &mut self,
        regions: &[BackdropRegion],
        dpi_scale: f32,
        corner_smoothing: f32,
    ) -> Result<()> {
        let eff_sm = if corner_smoothing.is_finite() {
            corner_smoothing.clamp(0.0, 1.0)
        } else {
            FIGMA_CORNER_SMOOTHING_DEFAULT
        };
        let phys_regions: Vec<PhysicalBackdropRegion> = regions
            .iter()
            .map(|r| r.to_physical_px(dpi_scale))
            .filter(|p| !p.is_empty())
            .collect();

        if phys_regions.is_empty() {
            return self.atomic_clear_and_hide();
        }

        let mut needs_commit = update_sprite_visual_region(
            &self.compositor,
            self.d2d_factory.as_ref(),
            &self.visual,
            &mut self.clip,
            &mut self.last_region,
            &mut self.last_corner_smoothing,
            &mut self.is_visible,
            &mut self.cleared_hidden,
            &mut self.last_fallback_reason,
            phys_regions[0],
            eff_sm,
        )?;

        let needed_extra = phys_regions.len().saturating_sub(1);
        while self.extra_visuals.len() < needed_extra {
            let visual = self.compositor.CreateSpriteVisual().map_err(|e| {
                CompositorError::win32("CreateSpriteVisual(extra)", e.to_string())
            })?;
            visual
                .SetBrush(&self.active_brush)
                .map_err(|e| CompositorError::win32("SpriteVisual::SetBrush(extra)", e.to_string()))?;
            visual.SetIsVisible(false).map_err(|e| {
                CompositorError::win32("SpriteVisual::SetIsVisible(extra)", e.to_string())
            })?;
            self.root
                .Children()
                .map_err(|e| CompositorError::win32("ContainerVisual::Children", e.to_string()))?
                .InsertAtTop(&visual)
                .map_err(|e| {
                    CompositorError::win32("VisualCollection::InsertAtTop(extra)", e.to_string())
                })?;
            self.extra_visuals.push(ExtraBackdropSlot {
                visual,
                clip: ActiveClip::None,
                last_region: None,
                last_corner_smoothing: eff_sm,
                is_visible: false,
                cleared_hidden: false,
            });
            needs_commit = true;
        }

        for (slot_idx, &phys) in phys_regions[1..].iter().enumerate() {
            let slot = &mut self.extra_visuals[slot_idx];
            if update_sprite_visual_region(
                &self.compositor,
                self.d2d_factory.as_ref(),
                &slot.visual,
                &mut slot.clip,
                &mut slot.last_region,
                &mut slot.last_corner_smoothing,
                &mut slot.is_visible,
                &mut slot.cleared_hidden,
                &mut self.last_fallback_reason,
                phys,
                eff_sm,
            )? {
                needs_commit = true;
            }
        }

        for slot in self.extra_visuals.iter_mut().skip(needed_extra) {
            if slot.is_visible || !slot.cleared_hidden {
                slot.hide(&self.compositor)?;
                needs_commit = true;
            }
        }

        if needs_commit {
            self.request_commit();
        }
        Ok(())
    }

    fn hide_extra_visuals(&mut self) -> Result<bool> {
        let mut changed = false;
        for slot in &mut self.extra_visuals {
            if slot.is_visible || !slot.cleared_hidden {
                slot.hide(&self.compositor)?;
                changed = true;
            }
        }
        Ok(changed)
    }

    fn update_region_internal(
        &mut self,
        region: BackdropRegion,
        dpi_scale: f32,
        corner_smoothing: f32,
    ) -> Result<()> {
        let extra_changed = self.hide_extra_visuals()?;
        let phys = region.to_physical_px(dpi_scale);
        if phys.is_empty() {
            if self.is_visible || !self.cleared_hidden || extra_changed {
                return self.atomic_clear_and_hide();
            }
            self.last_region = Some(phys);
            return Ok(());
        }

        let eff_sm = corner_smoothing.clamp(0.0, 1.0);
        let primary_changed = update_sprite_visual_region(
            &self.compositor,
            self.d2d_factory.as_ref(),
            &self.visual,
            &mut self.clip,
            &mut self.last_region,
            &mut self.last_corner_smoothing,
            &mut self.is_visible,
            &mut self.cleared_hidden,
            &mut self.last_fallback_reason,
            phys,
            eff_sm,
        )?;
        if primary_changed || extra_changed {
            self.request_commit();
        }
        Ok(())
    }

    /// Atomically shrinks the geometric clip & visual size to `0x0`, clears cached region state,
    /// hides the primary and all extra `SpriteVisual`s, and commits so no blank frosted-glass
    /// frame ever lingers behind hiding overlays (Volume HUD / Popover / Spotlight / ToastBanner).
    pub fn atomic_clear_and_hide(&mut self) -> Result<()> {
        let extra_changed = self.hide_extra_visuals()?;
        if !self.is_visible && self.last_region.is_none() && self.cleared_hidden {
            if extra_changed {
                self.request_commit();
            }
            return Ok(());
        }
        let _ = match &self.clip {
            ActiveClip::RoundedRect(_, geo) => update_rounded_rect_geometry(geo, 0.0, 0.0, 0.0),
            _ => {
                if let Ok((clip, geo)) = create_rounded_rect_clip(&self.compositor, 0.0, 0.0, 0.0) {
                    if self.visual.SetClip(&clip).is_ok() {
                        std::mem::replace(&mut self.clip, ActiveClip::RoundedRect(clip, geo))
                            .close();
                    } else {
                        let _ = clip.Close();
                        let _ = geo.Close();
                    }
                }
                Ok(())
            }
        };
        let zero_size = vec2_zero(SpriteVisual::Size);
        let _ = self.visual.SetSize(zero_size);
        self.visual
            .SetIsVisible(false)
            .map_err(|e| CompositorError::win32("SpriteVisual::SetIsVisible(false)", e.to_string()))?;
        self.is_visible = false;
        self.last_region = None;
        self.cleared_hidden = true;
        self.request_commit();
        Ok(())
    }

    /// Hides the backdrop visual without tearing down the `DesktopWindowTarget`.
    pub fn hide(&mut self) -> Result<()> {
        self.atomic_clear_and_hide()
    }

    /// Clips the root `ContainerVisual` strictly to physical window bounds
    /// `[0, width_px] x [0, height_px]` so an internally sliding Dock backdrop (`translate_y > 0`
    /// during auto-hide, maximized dodge, or cross-monitor retraction) never bleeds past
    /// `HWND.bottom` into a stacked lower display.
    pub fn set_bounds_clip_px(&mut self, width_px: f32, height_px: f32) -> Result<()> {
        if !width_px.is_finite() || !height_px.is_finite() || width_px <= 0.0 || height_px <= 0.0 {
            return self.clear_bounds_clip();
        }
        let w = width_px.ceil() as i32;
        let h = height_px.ceil() as i32;
        if self.root_clip_size_px == Some((w, h)) && !matches!(self.root_clip, ActiveClip::None) {
            return Ok(());
        }
        match &self.root_clip {
            ActiveClip::RoundedRect(_, geo) => {
                update_rounded_rect_geometry(geo, width_px, height_px, 0.0).map_err(|e| {
                    CompositorError::win32("update_rounded_rect_geometry(root_clip)", e.to_string())
                })?;
            }
            _ => {
                let (clip, geo) =
                    create_rounded_rect_clip(&self.compositor, width_px, height_px, 0.0).map_err(
                        |e| {
                            CompositorError::win32(
                                "create_rounded_rect_clip(root_clip)",
                                e.to_string(),
                            )
                        },
                    )?;
                self.root.SetClip(&clip).map_err(|e| {
                    CompositorError::win32("ContainerVisual::SetClip(root_clip)", e.to_string())
                })?;
                std::mem::replace(&mut self.root_clip, ActiveClip::RoundedRect(clip, geo)).close();
            }
        }
        self.root_clip_size_px = Some((w, h));
        self.request_commit();
        Ok(())
    }

    /// Clears any outer window-bounds clip previously installed by [`Self::set_bounds_clip_px`].
    pub fn clear_bounds_clip(&mut self) -> Result<()> {
        if matches!(self.root_clip, ActiveClip::None) && self.root_clip_size_px.is_none() {
            return Ok(());
        }
        let _ = self.root.SetClip(None);
        std::mem::replace(&mut self.root_clip, ActiveClip::None).close();
        self.root_clip_size_px = None;
        self.request_commit();
        Ok(())
    }

    /// Returns the currently applied outer window-bounds clip size `(width_px, height_px)`, if any.
    pub fn bounds_clip_size_px(&self) -> Option<(i32, i32)> {
        self.root_clip_size_px
    }

    /// Returns `true` if the backdrop visual is currently visible.
    pub fn is_visible(&self) -> bool {
        self.is_visible
    }

    /// Returns the number of currently visible disjoint backdrop regions (`0` when hidden).
    pub fn active_region_count(&self) -> usize {
        let primary = usize::from(self.is_visible);
        let extra = self.extra_visuals.iter().filter(|s| s.is_visible).count();
        primary + extra
    }

    /// Returns the attached `HWND` as `isize`.
    pub fn hwnd(&self) -> isize {
        self.hwnd.0 as isize
    }

    /// Returns the [`BackdropStyle`] (`blur_sigma`, `saturation`, `use_effect_brush`) bound to
    /// this DirectComposition `HostBackdrop` visual.
    #[inline]
    pub const fn style(&self) -> BackdropStyle {
        self.style
    }

    /// Returns `true` if the enhanced D2D1 `GaussianBlur` + `ColorMatrix` effect brush is active.
    pub fn uses_effect_brush(&self) -> bool {
        self.effect_factory.is_some()
    }

    /// Returns `true` if the active clip is a continuous `n = 4.0` superellipse `CompositionPath`.
    pub fn uses_squircle_clip(&self) -> bool {
        self.clip.is_squircle()
    }

    /// Returns the most recently committed physical-pixel backdrop region, or `None` when hidden
    /// or not yet updated.
    pub fn last_physical_region(&self) -> Option<PhysicalBackdropRegion> {
        self.last_region
    }

    /// Returns the most recent fallback diagnostic message if the D2D1 effect brush or squircle
    /// geometry had to fall back, or `None` when running at full optical fidelity.
    pub fn last_fallback_reason(&self) -> Option<&str> {
        self.last_fallback_reason.as_deref()
    }

    fn request_commit(&self) {
        // Fire-and-forget asynchronous composition commit; never blocks the UI thread.
        let _ = self.compositor.RequestCommitAsync();
    }
}

impl Drop for HostBackdropController {
    fn drop(&mut self) {
        let clip = std::mem::replace(&mut self.clip, ActiveClip::None);
        clip.close();
        let root_clip = std::mem::replace(&mut self.root_clip, ActiveClip::None);
        let _ = self.root.SetClip(None);
        root_clip.close();

        // Best-effort COM/WinRT cleanup in reverse creation order: detach brush & child visuals
        // before closing them, detach the HWND root, and commit on the thread-shared Compositor
        // so DWM retires server-side resources even when sibling shell windows sit at 0 FPS idle.
        let _ = self.visual.SetClip(None);
        let _ = self.visual.SetBrush(None);
        if let Ok(children) = self.root.Children() {
            let _ = children.RemoveAll();
        }
        for slot in self.extra_visuals.drain(..) {
            slot.close();
        }
        let _ = self.visual.Close();
        let _ = self.active_brush.Close();
        if let Some(factory) = self.effect_factory.take() {
            let _ = factory.Close();
        }
        let _ = self.host_backdrop.Close();
        let _ = self.target.SetRoot(None);
        let _ = self.target.Close();
        let _ = self.root.Close();
        let _ = self.compositor.RequestCommitAsync();
        // NOTE: `self.compositor` is thread-shared across all shell windows; never `.Close()` it
        // here or active MenuBar/Dock HostBackdrops on the same thread would lose their visuals.

        // SAFETY: Best-effort attribute cleanup only if the HWND is still live.
        unsafe {
            if IsWindow(Some(self.hwnd)).as_bool() {
                let _ = set_dwm_host_backdrop(self.hwnd, false);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_core::w;

    #[test]
    fn backdrop_region_scales_and_clamps_corner_radius() {
        let region = BackdropRegion::new(200.0, 62.0, 560.0, 64.0, 16.0);
        let px = region.to_physical_px(1.5);
        assert!((px.x - 300.0).abs() < 1e-4);
        assert!((px.y - 93.0).abs() < 1e-4);
        assert!((px.width - 840.0).abs() < 1e-4);
        assert!((px.height - 96.0).abs() < 1e-4);
        assert!((px.corner_radius - 24.0).abs() < 1e-4);
        assert!(!px.is_empty());

        // Oversized corner radius clamps to min(width, height) / 2.
        let oversized = BackdropRegion::new(0.0, 0.0, 100.0, 40.0, 99.0).to_physical_px(2.0);
        assert!((oversized.corner_radius - 40.0).abs() < 1e-4);

        // Invalid scale falls back to 1.0; negative width clamps to 0 (empty).
        let bad = BackdropRegion::new(10.0, 20.0, -5.0, 30.0, 8.0).to_physical_px(-2.0);
        assert!(bad.is_empty());
        assert_eq!(bad.width, 0.0);
        assert_eq!(bad.corner_radius, 0.0);
    }

    #[test]
    fn squircle_contour_satisfies_n4_equation_bounds_and_symmetry() {
        let w = 400.0_f32;
        let h = 64.0_f32;
        let r = 16.0_f32;
        let pts = generate_squircle_contour(w, h, r, 16);

        // 4 corners * (2 * 16 + 1) points = 132 distinct vertices on a non-square pill.
        assert!(pts.len() >= 120, "expected dense smooth contour, got {}", pts.len());

        // Every vertex stays strictly inside [0, w] x [0, h].
        let mut min_x = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for &[x, y] in &pts {
            assert!(x >= -1e-4 && x <= w + 1e-4, "x out of bounds: {x}");
            assert!(y >= -1e-4 && y <= h + 1e-4, "y out of bounds: {y}");
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_y = min_y.min(y);
            max_y = max_y.max(y);

            // Check exact n = 4.0 superellipse SDF = 0 at every corner vertex.
            let dx = ((x - w * 0.5).abs() - (w * 0.5 - r)).max(0.0);
            let dy = ((y - h * 0.5).abs() - (h * 0.5 - r)).max(0.0);
            let norm4 = (dx.powi(4) + dy.powi(4)).powf(0.25);
            assert!(
                (norm4 - r).abs() < 1e-3,
                "point ({x}, {y}) deviates from n=4 squircle: norm4={norm4}, expected {r}"
            );
        }

        // Exact bounding box extents touch all four sides.
        assert!(min_x.abs() < 1e-4);
        assert!((max_x - w).abs() < 1e-4);
        assert!(min_y.abs() < 1e-4);
        assert!((max_y - h).abs() < 1e-4);

        // Horizontal and vertical mirror symmetry: every point's reflections exist in the contour.
        for &[x, y] in &pts {
            let has_mirror_x = pts
                .iter()
                .any(|&[mx, my]| (mx - (w - x)).abs() < 1e-3 && (my - y).abs() < 1e-3);
            let has_mirror_y = pts
                .iter()
                .any(|&[mx, my]| (mx - x).abs() < 1e-3 && (my - (h - y)).abs() < 1e-3);
            assert!(has_mirror_x, "missing X-mirror for ({x}, {y})");
            assert!(has_mirror_y, "missing Y-mirror for ({x}, {y})");
        }
    }

    #[test]
    fn squircle_contour_handles_zero_radius_and_degenerate_sizes() {
        let rect = generate_squircle_contour(120.0, 28.0, 0.0, 16);
        assert_eq!(
            rect,
            vec![[0.0, 0.0], [120.0, 0.0], [120.0, 28.0], [0.0, 28.0]]
        );

        assert!(generate_squircle_contour(0.0, 28.0, 10.0, 16).is_empty());
        assert!(generate_squircle_contour(120.0, -4.0, 10.0, 16).is_empty());
        assert!(generate_squircle_contour(f32::NAN, 28.0, 10.0, 16).is_empty());

        // Square with full corner radius (r = w/2 = h/2) produces clean deduplicated superellipse.
        let sq = generate_squircle_contour(60.0, 60.0, 50.0, 8);
        assert!(sq.len() >= 60);
        for pair in sq.windows(2) {
            let dist = (pair[0][0] - pair[1][0]).hypot(pair[0][1] - pair[1][1]);
            assert!(dist > 1e-4, "unexpected duplicate consecutive vertex");
        }
    }

    #[test]
    fn saturation_color_matrix_invariants() {
        // Saturation = 1.0 must be exact 5x4 identity.
        let id = saturation_color_matrix(1.0);
        let expected_id = [
            1.0, 0.0, 0.0, 0.0,
            0.0, 1.0, 0.0, 0.0,
            0.0, 0.0, 1.0, 0.0,
            0.0, 0.0, 0.0, 1.0,
            0.0, 0.0, 0.0, 0.0,
        ];
        for (a, b) in id.iter().zip(expected_id.iter()) {
            assert!((a - b).abs() < 1e-6);
        }

        // Neutral gray (v, v, v) must stay invariant under any saturation boost.
        let boosted = saturation_color_matrix(1.38);
        let v = 0.6_f32;
        let out_r = v * boosted[0] + v * boosted[4] + v * boosted[8];
        let out_g = v * boosted[1] + v * boosted[5] + v * boosted[9];
        let out_b = v * boosted[2] + v * boosted[6] + v * boosted[10];
        assert!((out_r - v).abs() < 1e-5);
        assert!((out_g - v).abs() < 1e-5);
        assert!((out_b - v).abs() < 1e-5);

        // Pure red becomes more saturated (red > 1.0, green/blue < 0.0 before clamp).
        assert!(boosted[0] > 1.0);
        assert!(boosted[1] < 0.0);
    }

    #[test]
    fn attach_rejects_null_hwnd() {
        assert!(matches!(
            HostBackdropController::attach(0),
            Err(CompositorError::InvalidHwnd(0))
        ));
    }

    #[test]
    fn public_handles_meet_thread_safety_bounds() {
        fn assert_send<T: Send>() {}
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send::<HostBackdropController>();
        assert_send::<crate::ClickThroughSubclass>();
        assert_send_sync::<crate::InteractiveHitRegions>();
    }

    #[test]
    fn live_hwnd_host_backdrop_effect_squircle_and_120hz_spring_sync() {
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
            WS_EX_TOOLWINDOW, WS_POPUP,
        };

        // Create a temporary hidden WS_POPUP HWND with WS_EX_NOREDIRECTIONBITMAP (matching Rune's
        // transparent DirectComposition window setup).
        let hwnd = unsafe {
            let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!("shell-compositor-test-backdrop"),
                WS_POPUP,
                0,
                0,
                1000,
                160,
                None,
                None,
                Some(hinstance.into()),
                None,
            )
            .expect("CreateWindowExW")
        };

        let mut controller =
            HostBackdropController::attach(hwnd.0 as isize).expect("HostBackdropController::attach");
        assert!(
            controller.uses_effect_brush(),
            "expected D2D1 GaussianBlur + ColorMatrix effect brush, fallback={:?}",
            controller.last_fallback_reason()
        );
        assert!(
            controller.last_fallback_reason().is_none(),
            "unexpected attach fallback: {:?}",
            controller.last_fallback_reason()
        );

        // Initial Dock pill update: continuous n=4.0 squircle clip must activate cleanly.
        controller
            .update_region(BackdropRegion::new(220.0, 62.0, 560.0, 64.0, 16.0), 1.5)
            .expect("initial squircle update_region");
        assert!(
            controller.uses_squircle_clip(),
            "expected continuous n=4.0 squircle CompositionPath clip, fallback={:?}",
            controller.last_fallback_reason()
        );
        assert!(
            controller.last_fallback_reason().is_none(),
            "unexpected squircle fallback: {:?}",
            controller.last_fallback_reason()
        );

        // Simulate 120 frames of 120 Hz spring expansion/contraction (in-place SetPath updates).
        for frame in 0..120 {
            let phase = (frame as f32 / 120.0) * std::f32::consts::TAU;
            let expand = (phase.sin() * 0.5 + 0.5) * 64.0;
            let width = 560.0 + expand;
            let x = (1000.0 - width) * 0.5;
            controller
                .update_region(BackdropRegion::new(x, 62.0, width, 64.0, 16.0), 1.5)
                .expect("120Hz spring update_region");
            assert!(controller.uses_squircle_clip());
        }
        assert!(controller.last_fallback_reason().is_none());

        // Transition to zero-radius MenuBar strip, hide, and return to squircle clip.
        controller
            .update_region(BackdropRegion::new(0.0, 0.0, 1000.0, 28.0, 0.0), 1.5)
            .expect("menubar strip update_region");
        assert!(!controller.uses_squircle_clip());

        controller.hide().expect("hide");
        controller
            .update_region(BackdropRegion::new(220.0, 62.0, 560.0, 64.0, 16.0), 1.5)
            .expect("restore squircle update_region");
        assert!(controller.uses_squircle_clip());

        drop(controller);
        // SAFETY: Test-owned temporary window cleanup.
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }

    #[test]
    fn backdrop_style_presets_match_macos_vibrancy_specs_and_attach_cleanly() {
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
            WS_EX_TOOLWINDOW, WS_POPUP,
        };

        const POPOVER_STYLE: BackdropStyle = BackdropStyle::popover();
        const DOCK_MENUBAR_STYLE: BackdropStyle = BackdropStyle::dock_and_menubar();

        assert_eq!(POPOVER_STYLE, BackdropStyle::regular_glass());
        assert_eq!(DOCK_MENUBAR_STYLE, BackdropStyle::clear_glass());
        assert_eq!(
            POPOVER_STYLE,
            BackdropStyle {
                blur_sigma: 26.0,
                saturation: 1.50,
                use_effect_brush: true,
            }
        );
        assert_eq!(
            DOCK_MENUBAR_STYLE,
            BackdropStyle {
                blur_sigma: 20.0,
                saturation: 1.42,
                use_effect_brush: true,
            }
        );

        let hwnd = unsafe {
            let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!("shell-compositor-test-popover-vibrancy"),
                WS_POPUP,
                0,
                0,
                320,
                420,
                None,
                None,
                Some(hinstance.into()),
                None,
            )
            .expect("CreateWindowExW")
        };

        let mut controller =
            HostBackdropController::attach_with_style(hwnd.0 as isize, POPOVER_STYLE)
                .expect("attach_with_style(BackdropStyle::popover())");
        assert!(
            controller.uses_effect_brush(),
            "expected D2D1 effect brush for popover vibrancy preset, fallback={:?}",
            controller.last_fallback_reason()
        );
        assert!(controller.last_fallback_reason().is_none());

        controller
            .update_region(BackdropRegion::new(0.0, 0.0, 320.0, 420.0, 16.0), 1.5)
            .expect("popover squircle update_region");
        assert!(controller.is_visible());
        assert!(controller.uses_squircle_clip());

        drop(controller);
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }

    #[test]
    fn saturation_color_matrix_effect_clamps_output_property() {
        let source_param: IGraphicsEffectSource =
            CompositionEffectSourceParameter::Create(&HSTRING::from("Backdrop"))
                .expect("CompositionEffectSourceParameter::Create")
                .cast()
                .expect("cast IGraphicsEffectSource");
        let effect: IGraphicsEffectD2D1Interop = SaturationColorMatrixEffect {
            name: RefCell::new(HSTRING::from("TestBackdropSaturation")),
            source: source_param,
            matrix: saturation_color_matrix(1.38),
        }
        .into();

        let clamp_prop = unsafe { effect.GetProperty(D2D1_COLORMATRIX_PROP_CLAMP_OUTPUT.0 as u32) }
            .expect("GetProperty(D2D1_COLORMATRIX_PROP_CLAMP_OUTPUT)");
        assert!(
            clamp_prop.GetBoolean().expect("GetBoolean"),
            "SaturationColorMatrixEffect must clamp output channels to [0.0, 1.0]"
        );

        assert!(parse_raw_host_backdrop_env(Some("1")));
        assert!(parse_raw_host_backdrop_env(Some("true")));
        assert!(parse_raw_host_backdrop_env(Some("TRUE")));
        assert!(parse_raw_host_backdrop_env(Some("yes")));
        assert!(parse_raw_host_backdrop_env(Some("YES")));
        assert!(parse_raw_host_backdrop_env(Some(" 1 ")));
        assert!(!parse_raw_host_backdrop_env(None));
        assert!(!parse_raw_host_backdrop_env(Some("")));
        assert!(!parse_raw_host_backdrop_env(Some("0")));
        assert!(!parse_raw_host_backdrop_env(Some("false")));
    }

    #[test]
    fn live_hwnd_zero_radius_menubar_maintains_explicit_clip_across_hide_show() {
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
            WS_EX_TOOLWINDOW, WS_POPUP,
        };

        let hwnd = unsafe {
            let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!("shell-compositor-test-menubar-zero-radius-clip"),
                WS_POPUP,
                0,
                0,
                2560,
                28,
                None,
                None,
                Some(hinstance.into()),
                None,
            )
            .expect("CreateWindowExW")
        };

        let mut controller = HostBackdropController::attach_with_style(
            hwnd.0 as isize,
            BackdropStyle::dock_and_menubar(),
        )
        .expect("attach_with_style");

        let strip = BackdropRegion::new(0.0, 0.0, 2560.0, 28.0, 0.0);
        controller
            .update_region(strip, 1.0)
            .expect("initial zero-radius MenuBar update_region");
        assert!(controller.is_visible());
        assert!(!controller.uses_squircle_clip());
        assert!(controller.last_fallback_reason().is_none());

        let initial_geo_ptr = match &controller.clip {
            ActiveClip::RoundedRect(_, geo) => {
                let sz = geo.Size().expect("geo.Size");
                let r = geo.CornerRadius().expect("geo.CornerRadius");
                assert!((sz.X - 2560.0).abs() < 1e-3);
                assert!((sz.Y - 28.0).abs() < 1e-3);
                assert_eq!(r.X, 0.0);
                assert_eq!(r.Y, 0.0);
                geo.as_raw()
            }
            _ => panic!("expected explicit ActiveClip::RoundedRect for zero-radius MenuBar strip"),
        };

        // Repeated identical update hits the early-return cache without replacing the clip.
        controller
            .update_region(strip, 1.0)
            .expect("cached zero-radius MenuBar update_region");
        match &controller.clip {
            ActiveClip::RoundedRect(_, geo) => assert_eq!(geo.as_raw(), initial_geo_ptr),
            _ => panic!("expected cached ActiveClip::RoundedRect"),
        }

        // Hiding shrinks the same RoundedRect clip in place to 0x0.
        controller.hide().expect("hide zero-radius MenuBar");
        assert!(!controller.is_visible());
        assert!(!controller.uses_squircle_clip());
        assert!(controller.last_fallback_reason().is_none());
        match &controller.clip {
            ActiveClip::RoundedRect(_, geo) => {
                assert_eq!(
                    geo.as_raw(),
                    initial_geo_ptr,
                    "hide() must reuse existing RoundedRect geometry without COM churn"
                );
                let sz = geo.Size().expect("geo.Size after hide");
                assert_eq!(sz.X, 0.0);
                assert_eq!(sz.Y, 0.0);
            }
            _ => panic!("expected ActiveClip::RoundedRect to remain attached after hide"),
        }

        // Showing again restores the explicit 2560x28 r=0 clip in place with zero COM churn.
        controller
            .update_region(strip, 1.0)
            .expect("restore zero-radius MenuBar update_region");
        assert!(controller.is_visible());
        assert!(!controller.uses_squircle_clip());
        assert!(controller.last_fallback_reason().is_none());
        match &controller.clip {
            ActiveClip::RoundedRect(_, geo) => {
                assert_eq!(
                    geo.as_raw(),
                    initial_geo_ptr,
                    "update_region() after hide() must reuse RoundedRect geometry in place"
                );
                let sz = geo.Size().expect("geo.Size after restore");
                let r = geo.CornerRadius().expect("geo.CornerRadius after restore");
                assert!((sz.X - 2560.0).abs() < 1e-3);
                assert!((sz.Y - 28.0).abs() < 1e-3);
                assert_eq!(r.X, 0.0);
                assert_eq!(r.Y, 0.0);
            }
            _ => panic!("expected ActiveClip::RoundedRect after restore"),
        }

        drop(controller);
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }

    #[test]
    fn apple_continuous_contour_matches_rune_sd_continuous_and_stays_inside_n4_squircle() {
        let w = 600.0_f32;
        let h = 64.0_f32;
        let r = 18.0_f32;
        let pts = generate_apple_continuous_contour(w, h, r, 32);
        assert!(pts.len() >= 120, "expected smooth contour, got {}", pts.len());

        let half_x = w * 0.5;
        let half_y = h * 0.5;
        let e = APPLE_CONTINUOUS_K * r;
        let mut apple_corner_diag = f32::INFINITY;

        for &[x, y] in &pts {
            assert!((-1e-4..=w + 1e-4).contains(&x), "x out of bounds: {x}");
            assert!((-1e-4..=h + 1e-4).contains(&y), "y out of bounds: {y}");

            // Evaluate Rune's exact `sd_continuous` from `clip.wgsl`.
            let px = (x - half_x).abs();
            let py = (y - half_y).abs();
            let qx = half_x - px;
            let qy = half_y - py;
            let vx = e - qx;
            let vy = e - qy;
            let sd = if vx <= 0.0 || vy <= 0.0 {
                (-qx).max(-qy)
            } else {
                let theta = vy.atan2(vx);
                vx.hypot(vy) - apple_continuous_rho(e, theta)
            };
            assert!(
                sd.abs() < 0.04,
                "vertex ({x}, {y}) drifted from Rune sd_continuous: sd={sd}"
            );

            if x >= half_x && y <= half_y {
                apple_corner_diag = apple_corner_diag.min((w - x).hypot(y));
            }
        }

        // Compare top-right diagonal inset against legacy `u^4 + v^4 = 1` superellipse:
        // Apple's curve pulls inward by ~7.38 DIP vs ~4.05 DIP (~3.33 DIP difference), proving
        // the old curve protruded outside Rune's corners while the new contour tracks it exactly.
        let legacy = generate_squircle_contour(w, h, r, 16);
        let legacy_corner_diag = legacy
            .iter()
            .filter(|&&[x, y]| x >= half_x && y <= half_y)
            .map(|&[x, y]| (w - x).hypot(y))
            .fold(f32::INFINITY, f32::min);
        assert!(
            apple_corner_diag - legacy_corner_diag > 3.0,
            "expected Apple continuous corner inset ({apple_corner_diag}) > legacy n=4 ({legacy_corner_diag}) by > 3.0 DIP"
        );

        // Full-height pill where `e > half_y` must stay smoothly bounded with zero NaN/overshoot.
        let full_pill = generate_apple_continuous_contour(200.0, 40.0, 20.0, 24);
        assert!(full_pill.len() >= 80);
        for &[x, y] in &full_pill {
            assert!(x.is_finite() && y.is_finite());
            assert!((-1e-4..=200.0 + 1e-4).contains(&x));
            assert!((-1e-4..=40.0 + 1e-4).contains(&y));
        }
    }

    #[test]
    fn figma_squircle_contour_tracks_liquid_glass_wgsl_across_smoothing_0_06_10() {
        let w = 320.0_f32;
        let h = 96.0_f32;
        let r = 18.0_f32;
        let half_x = w * 0.5;
        let half_y = h * 0.5;

        for sm in [0.0_f32, 0.3, FIGMA_CORNER_SMOOTHING_DEFAULT, 0.8, FIGMA_CORNER_SMOOTHING_FULL] {
            let pts = generate_figma_squircle_contour(w, h, r, sm, 32);
            assert!(pts.len() >= 120, "sm={sm}: expected smooth contour, got {}", pts.len());
            for &[x, y] in &pts {
                assert!((-1e-4..=w + 1e-4).contains(&x), "sm={sm}: x out of bounds: {x}");
                assert!((-1e-4..=h + 1e-4).contains(&y), "sm={sm}: y out of bounds: {y}");
                let sd = eval_figma_squircle_sdf(x - half_x, y - half_y, half_x, half_y, r, sm);
                assert!(
                    sd.abs() < 0.04,
                    "sm={sm}: vertex ({x}, {y}) drifted from liquid_glass.wgsl sd_figma_squircle: sd={sd}"
                );
            }

            // Mirror symmetry across both axes.
            for &[x, y] in &pts {
                assert!(pts
                    .iter()
                    .any(|&[mx, my]| (mx - (w - x)).abs() < 1e-3 && (my - y).abs() < 1e-3));
                assert!(pts
                    .iter()
                    .any(|&[mx, my]| (mx - x).abs() < 1e-3 && (my - (h - y)).abs() < 1e-3));
            }
        }

        // `sm = 0.6` must match `generate_apple_continuous_contour` vertex-for-vertex.
        assert_eq!(
            generate_figma_squircle_contour(w, h, r, FIGMA_CORNER_SMOOTHING_DEFAULT, 32),
            generate_apple_continuous_contour(w, h, r, 32)
        );

        // Verify exact geometric signature across `sm = 0.0 / 0.6 / 1.0`:
        // - `sm = 0.0` (circular): diagonal inset == `r * (sqrt(2) - 1)` (~7.456 DIP at r=18)
        // - `sm = 0.6` (Apple `CONTINUOUS_K`): slightly squarer apex (~7.380 DIP) with extended `K*r` run-in
        // - `sm = 1.0` (`K=2.0, n=2.75` full superellipse): deep diagonal inset (~11.34 DIP, > +3.0 DIP vs 0.6)
        let diag_inset = |pts: &[[f32; 2]]| -> f32 {
            pts.iter()
                .filter(|&&[x, y]| x >= half_x && y <= half_y)
                .map(|&[x, y]| (w - x).hypot(y))
                .fold(f32::INFINITY, f32::min)
        };
        let d0 = diag_inset(&generate_figma_squircle_contour(w, h, r, 0.0, 32));
        let d06 = diag_inset(&generate_figma_squircle_contour(w, h, r, 0.6, 32));
        let d10 = diag_inset(&generate_figma_squircle_contour(w, h, r, 1.0, 32));
        let expected_circ = r * (std::f32::consts::SQRT_2 - 1.0);
        assert!(
            (d0 - expected_circ).abs() < 0.05,
            "sm=0.0 diagonal inset must match circle r*(sqrt(2)-1)={expected_circ}, got {d0}"
        );
        assert!(
            d06 < d0 && (d0 - d06) < 0.2,
            "sm=0.6 Apple continuous corner must sit ~0.08 DIP squarer than circle: d0={d0}, d0.6={d06}"
        );
        assert!(
            d10 > d06 + 3.0,
            "sm=1.0 full superellipse must pull diagonal > 3.0 DIP further inward than sm=0.6: d0.6={d06}, d1.0={d10}"
        );

        // Full-height capsule with `sm = 1.0` must stay finite and bounded.
        let cap = generate_figma_squircle_contour(200.0, 40.0, 20.0, FIGMA_CORNER_SMOOTHING_FULL, 24);
        assert!(cap.len() >= 80);
        for &[x, y] in &cap {
            assert!(x.is_finite() && y.is_finite());
            assert!((-1e-4..=200.0 + 1e-4).contains(&x));
            assert!((-1e-4..=40.0 + 1e-4).contains(&y));
        }
    }
}

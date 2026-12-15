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

use windows::Foundation::{IPropertyValue, PropertyValue};
use windows::Graphics::Effects::{
    IGraphicsEffect, IGraphicsEffect_Impl, IGraphicsEffectSource, IGraphicsEffectSource_Impl,
};
use windows::Win32::Foundation::E_INVALIDARG;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_BORDER_MODE_HARD, D2D1_COLORMATRIX_ALPHA_MODE_PREMULTIPLIED,
};
use windows::Win32::Graphics::Direct2D::{
    CLSID_D2D1ColorMatrix, CLSID_D2D1GaussianBlur, D2D1_COLORMATRIX_PROP_ALPHA_MODE,
    D2D1_COLORMATRIX_PROP_CLAMP_OUTPUT, D2D1_COLORMATRIX_PROP_COLOR_MATRIX,
    D2D1_GAUSSIANBLUR_OPTIMIZATION_BALANCED, D2D1_GAUSSIANBLUR_OPTIMIZATION_SPEED,
    D2D1_GAUSSIANBLUR_PROP_BORDER_MODE, D2D1_GAUSSIANBLUR_PROP_OPTIMIZATION,
    D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION,
};
use windows::Win32::System::WinRT::Graphics::Direct2D::{
    GRAPHICS_EFFECT_PROPERTY_MAPPING, IGraphicsEffectD2D1Interop, IGraphicsEffectD2D1Interop_Impl,
};
use windows::UI::Composition::{
    CompositionBackdropBrush, CompositionBrush, CompositionEffectFactory,
    CompositionEffectSourceParameter, Compositor,
};
use windows_core::{GUID, HSTRING, Interface, PCWSTR, implement};

#[cfg(test)]
#[allow(unused_imports)]
use crate::CompositorError;

#[path = "backdrop_dcomp/contour.rs"]
mod contour;
#[path = "backdrop_dcomp/controller.rs"]
mod controller;
#[path = "backdrop_dcomp/geometry_interop.rs"]
mod geometry_interop;
#[path = "backdrop_dcomp/thread_state.rs"]
mod thread_state;

pub use contour::{
    FIGMA_CORNER_SMOOTHING_DEFAULT, FIGMA_CORNER_SMOOTHING_FULL, eval_figma_squircle_sdf,
    generate_apple_continuous_contour, generate_figma_squircle_contour, generate_squircle_contour,
};
pub use controller::HostBackdropController;
pub use thread_state::release_thread_backdrop_state;

#[cfg(test)]
#[allow(unused_imports)]
use contour::{APPLE_CONTINUOUS_K, apple_continuous_rho};
#[cfg(test)]
#[allow(unused_imports)]
use geometry_interop::ActiveClip;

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
        let raw_x = if self.x.is_finite() {
            self.x * scale
        } else {
            0.0
        };
        let raw_y = if self.y.is_finite() {
            self.y * scale
        } else {
            0.0
        };
        let raw_w = if self.width.is_finite() {
            (self.width * scale).max(0.0)
        } else {
            0.0
        };
        let raw_h = if self.height.is_finite() {
            (self.height * scale).max(0.0)
        } else {
            0.0
        };
        let x = raw_x.round();
        let y = raw_y.round();
        let width = if raw_w > 0.0 {
            ((raw_x + raw_w).round() - x).max(0.0)
        } else {
            0.0
        };
        let height = if raw_h > 0.0 {
            ((raw_y + raw_h).round() - y).max(0.0)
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

/// High-level glass/blur mode used to adapt [`BackdropStyle`] presets at runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BackdropGlassPreset {
    /// Full optical vibrancy (`D2D1_GAUSSIANBLUR_OPTIMIZATION_BALANCED`) with user blur scale.
    #[default]
    LiquidGlass,
    /// Lightweight speed-optimized blur (`D2D1_GAUSSIANBLUR_OPTIMIZATION_SPEED`, reduced sigma/saturation).
    LightBlur,
    /// Translucent tint only without a live DirectComposition `HostBackdrop` pass.
    Translucent,
    /// Opaque matte surface without a live DirectComposition `HostBackdrop` pass.
    Solid,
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
    /// When `true`, requests `D2D1_GAUSSIANBLUR_OPTIMIZATION_SPEED` instead of `BALANCED`.
    pub fast_blur: bool,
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
            fast_blur: false,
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
            fast_blur: false,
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
            fast_blur: false,
        }
    }

    /// Resolves a base vibrancy preset for `preset` and `blur_strength_pct` (`25..=150`).
    /// Returns `None` when `HostBackdrop` should be disabled (`Translucent` or `Solid`).
    #[inline]
    pub fn with_glass_preset(
        self,
        preset: BackdropGlassPreset,
        blur_strength_pct: u32,
    ) -> Option<Self> {
        let scale = (blur_strength_pct.clamp(25, 150) as f32) / 100.0;
        match preset {
            BackdropGlassPreset::LiquidGlass => Some(Self {
                blur_sigma: (self.blur_sigma * scale).clamp(4.0, 64.0),
                saturation: self.saturation,
                use_effect_brush: self.use_effect_brush,
                fast_blur: false,
            }),
            BackdropGlassPreset::LightBlur => Some(Self {
                blur_sigma: (self.blur_sigma * 0.65 * scale).clamp(3.0, 48.0),
                saturation: 1.0 + (self.saturation - 1.0) * 0.5,
                use_effect_brush: self.use_effect_brush,
                fast_blur: true,
            }),
            BackdropGlassPreset::Translucent | BackdropGlassPreset::Solid => None,
        }
    }
}

impl Default for BackdropStyle {
    fn default() -> Self {
        Self {
            blur_sigma: 18.0,
            saturation: 1.32,
            use_effect_brush: true,
            fast_blur: false,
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

// ---------------------------------------------------------------------------
// Optional D2D1 Composition Effect Graph (GaussianBlur -> ColorMatrix)
// ---------------------------------------------------------------------------

#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
struct GaussianBlurEffect {
    name: RefCell<HSTRING>,
    source: IGraphicsEffectSource,
    standard_deviation: f32,
    fast_blur: bool,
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
                let opt = if self.fast_blur {
                    D2D1_GAUSSIANBLUR_OPTIMIZATION_SPEED
                } else {
                    D2D1_GAUSSIANBLUR_OPTIMIZATION_BALANCED
                };
                PropertyValue::CreateUInt32(opt.0 as u32)?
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
        fast_blur: style.fast_blur,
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

#[cfg(test)]
mod tests;

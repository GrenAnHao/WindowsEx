use std::hash::{Hash, Hasher};

use super::hash_eq::{arr_eq, f32_eq, hash_arr, hash_f32};
use super::uniforms::{AnalyticDotUniform, SquircleIconUniform};

/// GPU mipmapped `n = 4.0` superellipse icon specification attached via
/// [`super::MacosOpticalElExt::squircle_icon`].
#[derive(Clone, Debug)]
pub struct SquircleIconSpec {
    /// Handle carrying linear-premultiplied `256 -> ... -> 1` mipmaps.
    pub icon: crate::mip_icon::MipmapIconHandle,
    /// When `true`, clips outer contour analytically with `n = 4.0` superellipse and optionally
    /// applies an `inner_rim_px` highlight hairline where icon pixels are opaque.
    pub apply_squircle_mask: bool,
    /// Normalized superellipse half-extent fraction relative to quad half-size (`224/256 = 0.875`).
    pub half_extent_frac: f32,
    /// Inner specular hairline thickness in physical pixels (disabled at `0.0`).
    pub inner_rim_px: f32,
    /// Inner specular hairline alpha (disabled at `0.0`).
    pub inner_rim_alpha: f32,
    /// Explicit mip LOD bias (`-0.25`: Lanczos mips already keep icons sharp; deeper negative bias undersamples and aliases diagonal art edges).
    pub lod_bias: f32,
}

impl SquircleIconSpec {
    /// Creates a new specification targeting `icon` with canonical `224/256` (`0.875`) macOS tile
    /// bounds, `lod_bias = -0.25`, and inner specular rim disabled by default.
    pub fn new(icon: crate::mip_icon::MipmapIconHandle) -> Self {
        Self {
            icon,
            apply_squircle_mask: true,
            half_extent_frac: 224.0 / 256.0,
            inner_rim_px: 0.0,
            inner_rim_alpha: 0.0,
            lod_bias: -0.25,
        }
    }

    /// Configures whether the analytic `n = 4.0` superellipse mask is applied.
    pub fn with_squircle_mask(mut self, apply: bool) -> Self {
        self.apply_squircle_mask = apply;
        self
    }

    /// Packs this specification into its 32-byte GPU [`SquircleIconUniform`].
    #[inline]
    pub fn to_uniform(&self, scale: f32, presence: f32, srgb_blend: bool) -> SquircleIconUniform {
        SquircleIconUniform {
            params: [
                self.half_extent_frac.clamp(0.5, 1.0),
                self.inner_rim_px.max(0.0),
                self.inner_rim_alpha.clamp(0.0, 1.0),
                presence.clamp(0.0, 1.0),
            ],
            style: [
                if srgb_blend { 1.0 } else { 0.0 },
                if self.apply_squircle_mask { 1.0 } else { 0.0 },
                scale.max(0.5),
                self.lod_bias,
            ],
        }
    }
}

impl PartialEq for SquircleIconSpec {
    fn eq(&self, other: &Self) -> bool {
        self.icon == other.icon
            && self.apply_squircle_mask == other.apply_squircle_mask
            && f32_eq(self.half_extent_frac, other.half_extent_frac)
            && f32_eq(self.inner_rim_px, other.inner_rim_px)
            && f32_eq(self.inner_rim_alpha, other.inner_rim_alpha)
            && f32_eq(self.lod_bias, other.lod_bias)
    }
}

impl Eq for SquircleIconSpec {}

impl Hash for SquircleIconSpec {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.icon.hash(state);
        self.apply_squircle_mask.hash(state);
        hash_f32(self.half_extent_frac, state);
        hash_f32(self.inner_rim_px, state);
        hash_f32(self.inner_rim_alpha, state);
        hash_f32(self.lod_bias, state);
    }
}

/// GPU analytic radial dot specification attached via [`super::MacosOpticalElExt::analytic_dot`].
#[derive(Clone, Copy, Debug)]
pub struct AnalyticDotSpec {
    /// Straight sRGB RGBA fill (`[r, g, b, a]` in `0.0..=1.0`).
    pub rgba: [f32; 4],
}

impl AnalyticDotSpec {
    /// Constructs an [`AnalyticDotSpec`] from a linear [`rune::Color`], encoding RGB back to
    /// straight sRGB so `analytic_dot.wgsl` matches Rune's swapchain blending path.
    pub fn from_color(color: rune::Color) -> Self {
        Self {
            rgba: [
                crate::mip_icon::linear_to_srgb(color.r),
                crate::mip_icon::linear_to_srgb(color.g),
                crate::mip_icon::linear_to_srgb(color.b),
                color.a.clamp(0.0, 1.0),
            ],
        }
    }

    /// Packs this specification into its 32-byte GPU [`AnalyticDotUniform`].
    #[inline]
    pub fn to_uniform(&self, scale: f32, presence: f32, srgb_blend: bool) -> AnalyticDotUniform {
        AnalyticDotUniform {
            rgba: self.rgba,
            style: [
                if srgb_blend { 1.0 } else { 0.0 },
                scale.max(0.5),
                presence.clamp(0.0, 1.0),
                0.0,
            ],
        }
    }
}

impl PartialEq for AnalyticDotSpec {
    fn eq(&self, other: &Self) -> bool {
        arr_eq(&self.rgba, &other.rgba)
    }
}

impl Eq for AnalyticDotSpec {}

impl Hash for AnalyticDotSpec {
    fn hash<H: Hasher>(&self, state: &mut H) {
        hash_arr(&self.rgba, state);
    }
}

/// Specification for [`super::MacosOpticalElExt::conic_wheel`] (`Color Picker - Wheel 121:12520`).
#[derive(Clone, Copy, Debug)]
pub struct ConicWheelSpec {
    /// Alpha of the crisp 1px inner dark border (`0.0..=1.0`, default `0.15`).
    pub inner_border_alpha: f32,
    /// Angular phase offset in radians (`0.0` places `#FF0000` at +X / 0°).
    pub angle_offset_rad: f32,
}

impl Default for ConicWheelSpec {
    fn default() -> Self {
        Self {
            inner_border_alpha: 0.15,
            angle_offset_rad: 0.0,
        }
    }
}

impl PartialEq for ConicWheelSpec {
    fn eq(&self, other: &Self) -> bool {
        f32_eq(self.inner_border_alpha, other.inner_border_alpha)
            && f32_eq(self.angle_offset_rad, other.angle_offset_rad)
    }
}

impl Eq for ConicWheelSpec {}

impl Hash for ConicWheelSpec {
    fn hash<H: Hasher>(&self, state: &mut H) {
        hash_f32(self.inner_border_alpha, state);
        hash_f32(self.angle_offset_rad, state);
    }
}

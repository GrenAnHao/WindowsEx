use std::hash::{Hash, Hasher};

use super::hash_eq::{arr_eq, f32_eq, hash_arr, hash_f32};
use super::liquid_glass::FigmaBlendMode;
use super::shaders::{MARK_PROGRESSIVE_BLUR, MARK_VIBRANT_BLEND};
use super::uniforms::ProgressiveBlurUniform;
use crate::pyramid::MIPS;

/// Operating mode for [`ProgressiveBlurSpec`] / `progressive_blur.wgsl`.
#[derive(Clone, Copy, Debug, Default)]
pub enum ProgressiveBlurMode {
    /// `Scroll Edge Effect - Soft` (`4363:18554`): linear `lod(u)` + `r=100` `SCREEN` overlay.
    #[default]
    ScrollEdgeSoft,
    /// `Sidebars/BG` (`4362:1751`): dual `r=80` + `r=120` + `LUMINOSITY` + `SATURATION`.
    SidebarDualBlur,
    /// `MARK_VIBRANT_BLEND`: crisp rounded-rect W3C sRGB backdrop blend.
    VibrantBlend {
        /// Straight sRGB RGBA `[r, g, b, a]` in `0.0..=1.0`.
        color: [f32; 4],
        blend: FigmaBlendMode,
    },
}

impl PartialEq for ProgressiveBlurMode {
    fn eq(&self, other: &Self) -> bool {
        match (*self, *other) {
            (Self::ScrollEdgeSoft, Self::ScrollEdgeSoft)
            | (Self::SidebarDualBlur, Self::SidebarDualBlur) => true,
            (
                Self::VibrantBlend { color: ca, blend: ba },
                Self::VibrantBlend { color: cb, blend: bb },
            ) => arr_eq(&ca, &cb) && ba == bb,
            _ => false,
        }
    }
}

impl Eq for ProgressiveBlurMode {}

impl Hash for ProgressiveBlurMode {
    fn hash<H: Hasher>(&self, state: &mut H) {
        match *self {
            Self::ScrollEdgeSoft => 0u8.hash(state),
            Self::SidebarDualBlur => 1u8.hash(state),
            Self::VibrantBlend { color, blend } => {
                2u8.hash(state);
                hash_arr(&color, state);
                blend.hash(state);
            }
        }
    }
}

/// Specification for [`super::MacosOpticalElExt::progressive_blur`] and
/// [`super::MacosOpticalElExt::vibrant_blend`].
#[derive(Clone, Copy, Debug)]
pub struct ProgressiveBlurSpec {
    /// Start point of progressive blur axis as fractions `[fx, fy]` of element `[w, h]`.
    pub axis_start_frac: [f32; 2],
    /// End point of progressive blur axis as fractions `[fx, fy]` of element `[w, h]`.
    pub axis_end_frac: [f32; 2],
    /// Gaussian sigma at `axis_start_frac` in points (or outer blur sigma in `SidebarDualBlur`).
    pub start_sigma: f32,
    /// Gaussian sigma at `axis_end_frac` in points (or inner blur sigma in `SidebarDualBlur`).
    pub end_sigma: f32,
    /// Soft `SCREEN` overlay alpha for `ScrollEdgeSoft`, or luminosity blend weight in `SidebarDualBlur`.
    pub screen_alpha: f32,
    /// Optional `LUMINOSITY` tint RGB (sRGB `0..1`) for `SidebarDualBlur`.
    pub sidebar_lum_tint: Option<[f32; 3]>,
    /// Optional `SATURATION` tint RGB (sRGB `0..1`) for `SidebarDualBlur`.
    pub sidebar_sat_tint: Option<[f32; 3]>,
    pub mode: ProgressiveBlurMode,
    /// Accessibility: disables backdrop blur/sampling and renders opaque matte / plain fill.
    pub reduce_transparency: bool,
}

impl Default for ProgressiveBlurSpec {
    fn default() -> Self {
        Self {
            axis_start_frac: [0.5, 1.0],
            axis_end_frac: [0.5, 0.0],
            start_sigma: 0.0,
            end_sigma: 5.0,
            screen_alpha: 0.90,
            sidebar_lum_tint: None,
            sidebar_sat_tint: None,
            mode: ProgressiveBlurMode::ScrollEdgeSoft,
            reduce_transparency: false,
        }
    }
}

impl ProgressiveBlurSpec {
    /// Returns the `El::effect` mark identifying this progressive blur or vibrant blend variant.
    #[inline]
    pub fn mark(&self) -> u32 {
        match self.mode {
            ProgressiveBlurMode::VibrantBlend { .. } => MARK_VIBRANT_BLEND,
            ProgressiveBlurMode::ScrollEdgeSoft | ProgressiveBlurMode::SidebarDualBlur => {
                MARK_PROGRESSIVE_BLUR
            }
        }
    }

    /// Whether this spec reads the rendered backdrop (false under `reduce_transparency`).
    #[inline]
    pub fn needs_backdrop(&self) -> bool {
        !self.reduce_transparency
    }

    /// Whether this spec requires the dual-filter blur pyramid.
    #[inline]
    pub fn needs_pyramid(&self) -> bool {
        !self.reduce_transparency && !matches!(self.mode, ProgressiveBlurMode::VibrantBlend { .. })
    }

    /// Maximum Gaussian blur sigma in points covered by this progressive blur.
    #[inline]
    pub fn max_sigma_pt(&self) -> f32 {
        match self.mode {
            ProgressiveBlurMode::ScrollEdgeSoft => {
                let base = self.start_sigma.max(self.end_sigma).max(0.0);
                if self.screen_alpha > 0.0 {
                    base.max(50.0)
                } else {
                    base
                }
            }
            ProgressiveBlurMode::SidebarDualBlur => self.start_sigma.max(self.end_sigma).max(1.58),
            ProgressiveBlurMode::VibrantBlend { .. } => 0.0,
        }
    }

    /// Packs this specification into its exact 64-byte GPU [`ProgressiveBlurUniform`].
    #[allow(clippy::too_many_arguments)]
    pub fn to_uniform(
        &self,
        rect_px: [f32; 4],
        scale: f32,
        presence: f32,
        viewport: (u32, u32),
        pyramid_extent: [f32; 2],
        srgb_blend: bool,
        has_pyramid: bool,
    ) -> ProgressiveBlurUniform {
        let mut flags = match self.mode {
            ProgressiveBlurMode::ScrollEdgeSoft => 0u32,
            ProgressiveBlurMode::SidebarDualBlur => 1u32,
            ProgressiveBlurMode::VibrantBlend { .. } => 2u32,
        };
        if self.reduce_transparency {
            flags |= 4;
        }
        if srgb_blend {
            flags |= 8;
        }
        if let Some([r, g, b]) = self.sidebar_lum_tint
            && (0.30 * r + 0.59 * g + 0.11 * b) < 0.45
        {
            flags |= 16;
        }
        if has_pyramid && !self.reduce_transparency {
            flags |= 32;
        }

        let dims = [
            viewport.0.max(1) as f32,
            viewport.1.max(1) as f32,
            pyramid_extent[0],
            pyramid_extent[1],
        ];
        let max_lod = (MIPS - 1) as f32;

        match self.mode {
            ProgressiveBlurMode::ScrollEdgeSoft => {
                let sx = rect_px[0] + rect_px[2] * self.axis_start_frac[0];
                let sy = rect_px[1] + rect_px[3] * self.axis_start_frac[1];
                let ex = rect_px[0] + rect_px[2] * self.axis_end_frac[0];
                let ey = rect_px[1] + rect_px[3] * self.axis_end_frac[1];
                ProgressiveBlurUniform {
                    axis_px: [sx, sy, ex, ey],
                    blur_range: [
                        self.start_sigma.max(0.0) * scale,
                        self.end_sigma.max(0.0) * scale,
                        max_lod,
                        self.screen_alpha.clamp(0.0, 1.0),
                    ],
                    dims,
                    tint_flags: [1.0, 1.0, 1.0, flags as f32],
                }
            }
            ProgressiveBlurMode::SidebarDualBlur => {
                let lum = self.sidebar_lum_tint.unwrap_or([0.855, 0.902, 0.949]);
                let (sat, sat_a) = match self.sidebar_sat_tint {
                    Some(c) => (c, 1.0),
                    None => ([0.5, 0.5, 0.5], 0.0),
                };
                ProgressiveBlurUniform {
                    axis_px: [sat[0], sat[1], sat[2], sat_a],
                    blur_range: [
                        self.start_sigma.max(0.0) * scale,
                        self.end_sigma.max(0.0) * scale,
                        max_lod,
                        self.screen_alpha.clamp(0.0, 1.0),
                    ],
                    dims,
                    tint_flags: [lum[0], lum[1], lum[2], flags as f32],
                }
            }
            ProgressiveBlurMode::VibrantBlend { color, blend } => ProgressiveBlurUniform {
                axis_px: color,
                blur_range: [blend.as_f32(), presence.clamp(0.0, 1.0), 0.0, 0.0],
                dims,
                tint_flags: [0.0, 0.0, 0.0, flags as f32],
            },
        }
    }
}

impl PartialEq for ProgressiveBlurSpec {
    fn eq(&self, other: &Self) -> bool {
        arr_eq(&self.axis_start_frac, &other.axis_start_frac)
            && arr_eq(&self.axis_end_frac, &other.axis_end_frac)
            && f32_eq(self.start_sigma, other.start_sigma)
            && f32_eq(self.end_sigma, other.end_sigma)
            && f32_eq(self.screen_alpha, other.screen_alpha)
            && match (self.sidebar_lum_tint, other.sidebar_lum_tint) {
                (None, None) => true,
                (Some(a), Some(b)) => arr_eq(&a, &b),
                _ => false,
            }
            && match (self.sidebar_sat_tint, other.sidebar_sat_tint) {
                (None, None) => true,
                (Some(a), Some(b)) => arr_eq(&a, &b),
                _ => false,
            }
            && self.mode == other.mode
            && self.reduce_transparency == other.reduce_transparency
    }
}

impl Eq for ProgressiveBlurSpec {}

impl Hash for ProgressiveBlurSpec {
    fn hash<H: Hasher>(&self, state: &mut H) {
        hash_arr(&self.axis_start_frac, state);
        hash_arr(&self.axis_end_frac, state);
        hash_f32(self.start_sigma, state);
        hash_f32(self.end_sigma, state);
        hash_f32(self.screen_alpha, state);
        self.sidebar_lum_tint.is_some().hash(state);
        if let Some(c) = self.sidebar_lum_tint {
            hash_arr(&c, state);
        }
        self.sidebar_sat_tint.is_some().hash(state);
        if let Some(c) = self.sidebar_sat_tint {
            hash_arr(&c, state);
        }
        self.mode.hash(state);
        self.reduce_transparency.hash(state);
    }
}

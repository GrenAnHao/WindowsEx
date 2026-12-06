//! Public macOS 27 optical specifications, GPU uniforms, spec interning pool,
//! and [`MacosOpticalElExt`] builder methods layered on Rune's `El::effect`.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::mem::{offset_of, size_of};
use std::sync::{Mutex, OnceLock};

use bytemuck::{Pod, Zeroable};

use crate::pyramid::MIPS;

/// Reserved `El::effect` mark for [`MacosOpticalElExt::liquid_glass`].
pub const MARK_LIQUID_GLASS: u32 = 0xFF27_0001;
/// Reserved `El::effect` mark for [`MacosOpticalElExt::progressive_blur`].
pub const MARK_PROGRESSIVE_BLUR: u32 = 0xFF27_0002;
/// Reserved `El::effect` mark for [`MacosOpticalElExt::vibrant_blend`] and
/// [`ProgressiveBlurMode::VibrantBlend`].
pub const MARK_VIBRANT_BLEND: u32 = 0xFF27_0003;
/// Reserved `El::effect` mark for [`MacosOpticalElExt::conic_wheel`].
pub const MARK_CONIC_WHEEL: u32 = 0xFF27_0004;
/// Reserved `El::effect` mark for [`MacosOpticalElExt::squircle_icon`].
pub const MARK_SQUIRCLE_ICON: u32 = 0xFF27_0005;
/// Reserved `El::effect` mark for [`MacosOpticalElExt::analytic_dot`].
pub const MARK_ANALYTIC_DOT: u32 = 0xFF27_0006;

const SPEC_POOL_CAPACITY: usize = 4096;

pub(crate) const CLIP_WGSL: &str = include_str!("../shaders/clip.wgsl");
pub(crate) const BACKDROP_BLUR_WGSL: &str = include_str!("../shaders/backdrop_blur.wgsl");

/// Returns `true` when `mark` is one of this crate's reserved macOS 27 effect marks.
#[inline]
pub const fn is_optical_effect_mark(mark: u32) -> bool {
    mark >= MARK_LIQUID_GLASS && mark <= MARK_ANALYTIC_DOT
}

#[inline]
pub(crate) fn liquid_glass_wgsl() -> String {
    format!("{CLIP_WGSL}\n{}", include_str!("../shaders/liquid_glass.wgsl"))
}

#[inline]
pub(crate) fn progressive_blur_wgsl() -> String {
    format!("{CLIP_WGSL}\n{}", include_str!("../shaders/progressive_blur.wgsl"))
}

#[inline]
pub(crate) fn conic_wheel_wgsl() -> String {
    format!("{CLIP_WGSL}\n{}", include_str!("../shaders/conic_wheel.wgsl"))
}

#[inline]
pub(crate) fn squircle_icon_wgsl() -> String {
    format!("{CLIP_WGSL}\n{}", include_str!("../shaders/squircle_icon.wgsl"))
}

#[inline]
pub(crate) fn analytic_dot_wgsl() -> String {
    format!("{CLIP_WGSL}\n{}", include_str!("../shaders/analytic_dot.wgsl"))
}

#[inline]
fn f32_bits(v: f32) -> u32 {
    if v == 0.0 {
        0
    } else if v.is_nan() {
        f32::NAN.to_bits()
    } else {
        v.to_bits()
    }
}

#[inline]
fn f32_eq(a: f32, b: f32) -> bool {
    f32_bits(a) == f32_bits(b)
}

#[inline]
fn arr_eq<const N: usize>(a: &[f32; N], b: &[f32; N]) -> bool {
    a.iter().zip(b.iter()).all(|(&x, &y)| f32_eq(x, y))
}

#[inline]
fn hash_f32<H: Hasher>(v: f32, state: &mut H) {
    f32_bits(v).hash(state);
}

#[inline]
fn hash_arr<const N: usize, H: Hasher>(a: &[f32; N], state: &mut H) {
    for &v in a {
        hash_f32(v, state);
    }
}

// ============================================================================
// Public Spec Types
// ============================================================================

/// All 11 W3C / Figma sRGB blend modes supported by `liquid_glass.wgsl` and `progressive_blur.wgsl`.
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FigmaBlendMode {
    #[default]
    Normal = 0,
    Multiply = 1,
    Screen = 2,
    Overlay = 3,
    Darken = 4,
    Lighten = 5,
    ColorDodge = 6,
    LinearBurn = 7,
    LinearDodge = 8,
    Luminosity = 9,
    Saturation = 10,
}

impl FigmaBlendMode {
    /// Returns the numeric shader opcode for this blend mode.
    #[inline]
    pub const fn as_u32(self) -> u32 {
        self as u32
    }

    /// Returns the numeric shader opcode as `f32`.
    #[inline]
    pub const fn as_f32(self) -> f32 {
        self as u32 as f32
    }
}

/// Analytical SDF inner-shadow clear-coat rim for [`LiquidGlassSpec`].
#[derive(Clone, Copy, Debug)]
pub struct InnerShadowSpec {
    /// Vertical offset in points (positive shifts downward, lighting the top rim).
    pub offset_y: f32,
    /// Figma Gaussian blur radius in points (`sigma = blur_radius * 0.5`).
    pub blur_radius: f32,
    /// Spread in points (negative retracts outward for thin specular rims).
    pub spread: f32,
    /// Straight sRGB RGBA `[r, g, b, a]` in `0.0..=1.0`.
    pub color: [f32; 4],
    pub blend: FigmaBlendMode,
}

impl Default for InnerShadowSpec {
    fn default() -> Self {
        Self {
            offset_y: 0.0,
            blur_radius: 0.0,
            spread: 0.0,
            color: [0.0; 4],
            blend: FigmaBlendMode::Normal,
        }
    }
}

impl PartialEq for InnerShadowSpec {
    fn eq(&self, other: &Self) -> bool {
        f32_eq(self.offset_y, other.offset_y)
            && f32_eq(self.blur_radius, other.blur_radius)
            && f32_eq(self.spread, other.spread)
            && arr_eq(&self.color, &other.color)
            && self.blend == other.blend
    }
}

impl Eq for InnerShadowSpec {}

impl Hash for InnerShadowSpec {
    fn hash<H: Hasher>(&self, state: &mut H) {
        hash_f32(self.offset_y, state);
        hash_f32(self.blur_radius, state);
        hash_f32(self.spread, state);
        hash_arr(&self.color, state);
        self.blend.hash(state);
    }
}

/// Popover 12-direction `BOOLEAN_OPERATION(UNION)` cartouche specification.
#[derive(Clone, Copy, Debug, Default)]
pub struct CartoucheSpec {
    /// Edge index: `0` = Top, `1` = Bottom, `2` = Leading, `3` = Trailing.
    pub edge: u8,
    /// Offset along the edge from center in points (`0.0` for centered).
    pub offset: f32,
    /// `true` for the 8 corner-anchored asymmetric variants (`39.01/39.02 × 30.5 pt`).
    pub corner_anchored: bool,
    /// `true` for compact conjoined Dock tooltip triangles (`arrow_h = 6.0 pt`, `45°` flanks,
    /// `tip_r = 1.5 pt`, `neck_k = 2.0 pt`, exact Euclidean `sdRoundBox` body).
    pub compact_tooltip: bool,
}

impl PartialEq for CartoucheSpec {
    fn eq(&self, other: &Self) -> bool {
        self.edge == other.edge
            && f32_eq(self.offset, other.offset)
            && self.corner_anchored == other.corner_anchored
            && self.compact_tooltip == other.compact_tooltip
    }
}

impl Eq for CartoucheSpec {}

impl Hash for CartoucheSpec {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.edge.hash(state);
        hash_f32(self.offset, state);
        self.corner_anchored.hash(state);
        self.compact_tooltip.hash(state);
    }
}

/// Unified 3D Snell-Descartes optical heightfield & 2D jelly deformation parameters matching
/// `OpticalTuning` + `FreeLensJelly2D` in the Optical & Physics Lab.
#[derive(Clone, Copy, Debug)]
pub struct PhysicalOpticalParams {
    /// Surface heightfield profile (`0=ConvexCircle, 1=ConvexSquircle, 2=ConcaveBevel, 3=DivergingLens, 4=Lip`).
    pub profile_mode: u32,
    pub bezel_width_pt: f32,
    pub glass_thickness_pt: f32,
    pub ior: f32,
    pub dispersion: f32,
    pub lip_mix: f32,
    pub frost_mix: f32,
    pub tint_alpha: f32,
    pub squircle_n: f32,
    pub light_angle_deg: f32,
    pub specular_opacity: f32,
    pub specular_falloff: f32,
    pub specular_saturation: f32,
    pub opposite_rim_gain: f32,
    /// Area-preserving 2D jelly deformation `[sx_eff, sy_eff, shear, tilt_angle_rad]`.
    pub jelly_deform: [f32; 4],
}

impl Default for PhysicalOpticalParams {
    fn default() -> Self {
        Self {
            profile_mode: 1,
            bezel_width_pt: 12.0,
            glass_thickness_pt: 16.0,
            ior: 1.50,
            dispersion: 0.06,
            lip_mix: 0.0,
            frost_mix: 0.0,
            tint_alpha: 0.03,
            squircle_n: 2.0,
            light_angle_deg: -45.0,
            specular_opacity: 0.65,
            specular_falloff: 5.0,
            specular_saturation: 2.8,
            opposite_rim_gain: 0.45,
            jelly_deform: [1.0, 1.0, 0.0, 0.0],
        }
    }
}

impl PartialEq for PhysicalOpticalParams {
    fn eq(&self, other: &Self) -> bool {
        self.profile_mode == other.profile_mode
            && f32_eq(self.bezel_width_pt, other.bezel_width_pt)
            && f32_eq(self.glass_thickness_pt, other.glass_thickness_pt)
            && f32_eq(self.ior, other.ior)
            && f32_eq(self.dispersion, other.dispersion)
            && f32_eq(self.lip_mix, other.lip_mix)
            && f32_eq(self.frost_mix, other.frost_mix)
            && f32_eq(self.tint_alpha, other.tint_alpha)
            && f32_eq(self.squircle_n, other.squircle_n)
            && f32_eq(self.light_angle_deg, other.light_angle_deg)
            && f32_eq(self.specular_opacity, other.specular_opacity)
            && f32_eq(self.specular_falloff, other.specular_falloff)
            && f32_eq(self.specular_saturation, other.specular_saturation)
            && f32_eq(self.opposite_rim_gain, other.opposite_rim_gain)
            && arr_eq(&self.jelly_deform, &other.jelly_deform)
    }
}

impl Eq for PhysicalOpticalParams {}

impl Hash for PhysicalOpticalParams {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.profile_mode.hash(state);
        hash_f32(self.bezel_width_pt, state);
        hash_f32(self.glass_thickness_pt, state);
        hash_f32(self.ior, state);
        hash_f32(self.dispersion, state);
        hash_f32(self.lip_mix, state);
        hash_f32(self.frost_mix, state);
        hash_f32(self.tint_alpha, state);
        hash_f32(self.squircle_n, state);
        hash_f32(self.light_angle_deg, state);
        hash_f32(self.specular_opacity, state);
        hash_f32(self.specular_falloff, state);
        hash_f32(self.specular_saturation, state);
        hash_f32(self.opposite_rim_gain, state);
        hash_arr(&self.jelly_deform, state);
    }
}

/// Complete optical, geometric, blend-stack, and accessibility specification for
/// [`MacosOpticalElExt::liquid_glass`].
#[derive(Clone, Copy, Debug)]
pub struct LiquidGlassSpec {
    /// Figma `cornerSmoothing` in `0.0..=1.0` (`0.6` matches Apple Core Animation `CONTINUOUS_K`).
    pub corner_smoothing: f32,
    /// Figma `GLASS` frost blur radius in points (`0.0` = crystal clear `MagnifyLens`).
    pub frost_radius: f32,
    /// Refraction strength in `0.0..=1.0` (`0.70` standard, `0.90` `MagnifyLens`).
    pub refraction: f32,
    /// Bevel slab depth in points (`4.0` `MagnifyLens`, `30.0` Small/Med/Dock, `40.0` Menu/Popover).
    pub depth: f32,
    /// Chromatic RGB Cauchy dispersion in `0.0..=1.0` (`0.0` `MagnifyLens`, `0.20` standard, `0.40` Menu).
    pub dispersion: f32,
    /// Bevel shoulder splay in `0.0..=1.0` (`0.20` standard, `0.40` Popover).
    pub splay: f32,
    /// Directional specular light angle in degrees (`0.0` = top-lit along Y axis).
    pub light_angle_deg: f32,
    /// Directional specular rim reflection intensity (`0.0..=1.0`).
    pub light_intensity: f32,
    /// Optional hollow 1px-stroke Gaussian shadow outside the contour: `(offset_y_pt, blur_radius_pt)`.
    pub hollow_shadow: Option<(f32, f32)>,
    /// Optional unified SDF ambient + contact drop shadow outside the contour: `(offset_y_pt, figma_blur_radius_pt)`.
    pub unified_drop_shadow: Option<(f32, f32)>,
    /// Up to 3 straight sRGB base fill layers: `[([r, g, b, a], blend_mode); 3]`.
    pub base_fills: [([f32; 4], FigmaBlendMode); 3],
    /// Up to 2 dual-sided analytical SDF `INNER_SHADOW` clear-coat rims.
    pub inner_shadows: [Option<InnerShadowSpec>; 2],
    /// Optional inside hairline stroke: `(width_pt, alpha, blend_mode)`.
    pub inside_stroke: Option<(f32, f32, FigmaBlendMode)>,
    /// Optional Popover `UNION` cartouche beak fused into the same SDF.
    pub cartouche: Option<CartoucheSpec>,
    /// Accessibility: short-circuits to high-contrast opaque matte (`>= 0.96`), zero refraction/blur.
    pub reduce_transparency: bool,
    /// Accessibility: boosts rim/border contrast.
    pub high_contrast: bool,
    /// Dark appearance polarity (controls matte fallback and stroke polarity).
    pub dark_mode: bool,
    /// Optical lens heightfield profile: `false` = Convex Squircle, `true` = Lip Bezel.
    pub lip_bezel: bool,
    /// Optional exact 3D Snell optical + 2D jelly deformation pipeline parameters.
    pub physical: Option<PhysicalOpticalParams>,
    /// Renders `inside_stroke` as a smooth top-lit directional specular rim gradient (used by Dock
    /// capsule clear-coat rim without stacking extra Rune border quads).
    pub directional_specular_rim: bool,
}

impl Default for LiquidGlassSpec {
    fn default() -> Self {
        Self {
            corner_smoothing: 0.6,
            frost_radius: 16.0,
            refraction: 0.70,
            depth: 30.0,
            dispersion: 0.20,
            splay: 0.20,
            light_angle_deg: 0.0,
            light_intensity: 0.25,
            hollow_shadow: None,
            unified_drop_shadow: None,
            base_fills: [([0.0; 4], FigmaBlendMode::Normal); 3],
            inner_shadows: [None, None],
            inside_stroke: None,
            cartouche: None,
            reduce_transparency: false,
            high_contrast: false,
            dark_mode: false,
            lip_bezel: false,
            physical: None,
            directional_specular_rim: false,
        }
    }
}

impl LiquidGlassSpec {
    #[inline]
    fn jelly_bleed_pt(&self) -> f32 {
        if let Some(p) = self.physical {
            let sx = p.jelly_deform[0].clamp(0.55, 1.65);
            let sy = p.jelly_deform[1].clamp(0.55, 1.65);
            let sh = p.jelly_deform[2].abs().clamp(0.0, 0.30);
            ((sx.max(sy) - 1.0).max(0.0) * 32.0 + sh * 24.0).min(24.0)
        } else {
            0.0
        }
    }

    /// Outward bleed past `rect` in points required for the refractive glass + cartouche silhouette
    /// itself (used to size backdrop copy and blur pyramid regions without inflating for drop shadows).
    #[inline]
    pub fn glass_bleed_pt(&self) -> f32 {
        self.cartouche
            .map_or(0.0_f32, |_| 18.0)
            .max(self.jelly_bleed_pt())
    }

    /// Total outward bleed past `rect` in points required for glass, cartouche, hollow shadow, and
    /// unified SDF exterior drop shadow (drives vertex quad expansion and hardware scissor rect).
    #[inline]
    pub fn bleed_pt(&self) -> f32 {
        let hollow = if !self.reduce_transparency {
            self.hollow_shadow
                .map_or(0.0, |(off_y, blur)| off_y.abs() + blur.max(0.0) * 2.5 + 2.0)
        } else {
            0.0
        };
        let unified_shadow = self.unified_drop_shadow.map_or(0.0, |(off_y, blur)| {
            (off_y.abs() + blur.max(0.0) * 1.5 + 4.0).min(72.0)
        });
        hollow.max(unified_shadow).max(self.glass_bleed_pt())
    }

    /// Whether this spec reads the rendered backdrop (false under `reduce_transparency`).
    #[inline]
    pub fn needs_backdrop(&self) -> bool {
        !self.reduce_transparency
    }

    /// Whether this spec requires the dual-filter blur pyramid (`frost_radius > 0` and not matte).
    #[inline]
    pub fn needs_pyramid(&self) -> bool {
        if self.reduce_transparency || self.frost_radius <= 0.0 {
            return false;
        }
        match self.physical {
            Some(p) => p.frost_mix > 1e-4,
            None => true,
        }
    }

    /// Packs this specification into its exact 320-byte GPU [`LiquidGlassUniform`].
    #[allow(clippy::too_many_arguments)]
    pub fn to_uniform(
        &self,
        rect_px: [f32; 4],
        radii_px: [f32; 4],
        scale: f32,
        presence: f32,
        pyramid_place: [f32; 4],
        viewport: (u32, u32),
        srgb_blend: bool,
        has_blur_pyramid: bool,
    ) -> LiquidGlassUniform {
        let mut flags = 0u32;
        if self.reduce_transparency {
            flags |= 1;
        }
        if self.high_contrast {
            flags |= 2;
        }
        if has_blur_pyramid && self.needs_pyramid() {
            flags |= 4;
        }
        if self.hollow_shadow.is_some() && !self.reduce_transparency {
            flags |= 8;
        }
        if let Some(c) = self.cartouche {
            flags |= 16;
            if c.corner_anchored {
                flags |= 64;
            }
            if c.compact_tooltip {
                flags |= 2048;
            }
        }
        if self.dark_mode {
            flags |= 32;
        }
        if self.lip_bezel {
            flags |= 128;
        }
        if self.unified_drop_shadow.is_some() {
            flags |= 256;
        }
        if self.physical.is_some() {
            flags |= 512;
        }
        if self.directional_specular_rim {
            flags |= 1024;
        }

        let (shadow_off_y, shadow_blur) = if let Some(ds) = self.unified_drop_shadow {
            ds
        } else {
            self.hollow_shadow.unwrap_or((0.0, 0.0))
        };
        let (stroke_w, stroke_a, stroke_mode) = self
            .inside_stroke
            .unwrap_or((0.0, 0.0, FigmaBlendMode::Normal));
        let (cartouche_edge, cartouche_offset) = self
            .cartouche
            .map_or((0.0, 0.0), |c| (f32::from(c.edge.min(3)), c.offset));

        let pack_inner = |s: Option<InnerShadowSpec>| -> ([f32; 4], [f32; 4]) {
            match s {
                Some(is) => (
                    [is.offset_y, is.blur_radius, is.spread, is.blend.as_f32()],
                    is.color,
                ),
                None => ([0.0; 4], [0.0; 4]),
            }
        };
        let (inner0_geom, inner0_rgba) = pack_inner(self.inner_shadows[0]);
        let (inner1_geom, inner1_rgba) = pack_inner(self.inner_shadows[1]);

        let (light_angle_rad, phys_geom, phys_surf, phys_spec, phys_meta) =
            if let Some(p) = self.physical {
                (
                    p.light_angle_deg.to_radians() + p.jelly_deform[3],
                    [
                        p.bezel_width_pt.clamp(2.0, 72.0),
                        p.glass_thickness_pt.clamp(0.0, 96.0),
                        p.ior.clamp(1.0, 2.2),
                        p.dispersion.clamp(0.0, 0.25),
                    ],
                    [
                        p.lip_mix.clamp(0.0, 1.2),
                        p.frost_mix.clamp(0.0, 1.0),
                        p.tint_alpha.clamp(0.0, 1.0),
                        p.squircle_n.clamp(2.0, 5.0),
                    ],
                    [
                        p.specular_opacity.clamp(0.0, 1.0),
                        p.specular_falloff.clamp(1.5, 12.0),
                        p.specular_saturation.clamp(1.0, 8.0),
                        p.opposite_rim_gain.clamp(0.0, 1.0),
                    ],
                    [
                        p.profile_mode.min(4) as f32,
                        p.jelly_deform[0].clamp(0.55, 1.65),
                        p.jelly_deform[1].clamp(0.55, 1.65),
                        p.jelly_deform[2].clamp(-0.30, 0.30),
                    ],
                )
            } else {
                (
                    self.light_angle_deg.to_radians(),
                    [0.0; 4],
                    [0.0; 4],
                    [0.0; 4],
                    [0.0, 1.0, 1.0, 0.0],
                )
            };

        LiquidGlassUniform {
            rect_px,
            radii_px: radii_px.map(f32::abs),
            shape_params: [
                self.corner_smoothing.clamp(0.0, 1.0),
                scale.max(0.5),
                self.frost_radius.max(0.0),
                presence.clamp(0.0, 1.0),
            ],
            optics: [
                self.refraction.clamp(0.0, 1.0),
                self.depth.max(0.0),
                self.dispersion.clamp(0.0, 1.0),
                self.splay.clamp(0.0, 1.0),
            ],
            light_shadow: [
                light_angle_rad,
                self.light_intensity.max(0.0),
                shadow_off_y,
                shadow_blur.max(0.0),
            ],
            pyramid_place,
            viewport_flags: [
                viewport.0.max(1) as f32,
                viewport.1.max(1) as f32,
                if srgb_blend { 1.0 } else { 0.0 },
                flags as f32,
            ],
            base_fill0_rgba: self.base_fills[0].0,
            base_fill1_rgba: self.base_fills[1].0,
            base_fill2_rgba: self.base_fills[2].0,
            blend_modes: [
                self.base_fills[0].1.as_u32(),
                self.base_fills[1].1.as_u32(),
                self.base_fills[2].1.as_u32(),
                stroke_mode.as_u32(),
            ],
            inner0_geom,
            inner0_rgba,
            inner1_geom,
            inner1_rgba,
            stroke_cartouche: [
                stroke_w.max(0.0),
                stroke_a.clamp(0.0, 1.0),
                cartouche_edge,
                cartouche_offset,
            ],
            phys_geom,
            phys_surf,
            phys_spec,
            phys_meta,
        }
    }
}

impl PartialEq for LiquidGlassSpec {
    fn eq(&self, other: &Self) -> bool {
        f32_eq(self.corner_smoothing, other.corner_smoothing)
            && f32_eq(self.frost_radius, other.frost_radius)
            && f32_eq(self.refraction, other.refraction)
            && f32_eq(self.depth, other.depth)
            && f32_eq(self.dispersion, other.dispersion)
            && f32_eq(self.splay, other.splay)
            && f32_eq(self.light_angle_deg, other.light_angle_deg)
            && f32_eq(self.light_intensity, other.light_intensity)
            && match (self.hollow_shadow, other.hollow_shadow) {
                (None, None) => true,
                (Some((a0, a1)), Some((b0, b1))) => f32_eq(a0, b0) && f32_eq(a1, b1),
                _ => false,
            }
            && match (self.unified_drop_shadow, other.unified_drop_shadow) {
                (None, None) => true,
                (Some((a0, a1)), Some((b0, b1))) => f32_eq(a0, b0) && f32_eq(a1, b1),
                _ => false,
            }
            && self
                .base_fills
                .iter()
                .zip(other.base_fills.iter())
                .all(|((ca, ma), (cb, mb))| arr_eq(ca, cb) && ma == mb)
            && self.inner_shadows == other.inner_shadows
            && match (self.inside_stroke, other.inside_stroke) {
                (None, None) => true,
                (Some((w0, a0, m0)), Some((w1, a1, m1))) => {
                    f32_eq(w0, w1) && f32_eq(a0, a1) && m0 == m1
                }
                _ => false,
            }
            && self.cartouche == other.cartouche
            && self.reduce_transparency == other.reduce_transparency
            && self.high_contrast == other.high_contrast
            && self.dark_mode == other.dark_mode
            && self.lip_bezel == other.lip_bezel
            && self.physical == other.physical
            && self.directional_specular_rim == other.directional_specular_rim
    }
}

impl Eq for LiquidGlassSpec {}

impl Hash for LiquidGlassSpec {
    fn hash<H: Hasher>(&self, state: &mut H) {
        hash_f32(self.corner_smoothing, state);
        hash_f32(self.frost_radius, state);
        hash_f32(self.refraction, state);
        hash_f32(self.depth, state);
        hash_f32(self.dispersion, state);
        hash_f32(self.splay, state);
        hash_f32(self.light_angle_deg, state);
        hash_f32(self.light_intensity, state);
        self.hollow_shadow.is_some().hash(state);
        if let Some((a, b)) = self.hollow_shadow {
            hash_f32(a, state);
            hash_f32(b, state);
        }
        self.unified_drop_shadow.is_some().hash(state);
        if let Some((a, b)) = self.unified_drop_shadow {
            hash_f32(a, state);
            hash_f32(b, state);
        }
        for (c, m) in &self.base_fills {
            hash_arr(c, state);
            m.hash(state);
        }
        self.inner_shadows.hash(state);
        self.inside_stroke.is_some().hash(state);
        if let Some((w, a, m)) = self.inside_stroke {
            hash_f32(w, state);
            hash_f32(a, state);
            m.hash(state);
        }
        self.cartouche.hash(state);
        self.reduce_transparency.hash(state);
        self.high_contrast.hash(state);
        self.dark_mode.hash(state);
        self.lip_bezel.hash(state);
        self.physical.hash(state);
        self.directional_specular_rim.hash(state);
    }
}

/// GPU mipmapped `n = 4.0` superellipse icon specification attached via
/// [`MacosOpticalElExt::squircle_icon`].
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

/// GPU analytic radial dot specification attached via [`MacosOpticalElExt::analytic_dot`].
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

/// `squircle_icon.wgsl` uniform block (32 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct SquircleIconUniform {
    pub params: [f32; 4],
    pub style: [f32; 4],
}

const _: () = {
    assert!(size_of::<SquircleIconUniform>() == 32);
    assert!(size_of::<SquircleIconUniform>().is_multiple_of(16));
    assert!(offset_of!(SquircleIconUniform, params) == 0);
    assert!(offset_of!(SquircleIconUniform, style) == 16);
};

/// `analytic_dot.wgsl` uniform block (32 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct AnalyticDotUniform {
    pub rgba: [f32; 4],
    pub style: [f32; 4],
}

const _: () = {
    assert!(size_of::<AnalyticDotUniform>() == 32);
    assert!(size_of::<AnalyticDotUniform>().is_multiple_of(16));
    assert!(offset_of!(AnalyticDotUniform, rgba) == 0);
    assert!(offset_of!(AnalyticDotUniform, style) == 16);
};

/// Exact CPU mirror of `sd_compact_tooltip` in `liquid_glass.wgsl` (physical pixel coordinates
/// relative to bubble body center) for SDF continuity tests and hit/geometry validation.
pub fn eval_conjoined_tooltip_sdf(
    rel_px: [f32; 2],
    half_px: [f32; 2],
    corner_r_px: f32,
    edge: u8,
    arrow_offset_px: f32,
    scale: f32,
) -> f32 {
    let s = scale.max(0.5);
    let r = corner_r_px.abs().min(half_px[0].min(half_px[1]));
    let qx = rel_px[0].abs() - half_px[0] + r;
    let qy = rel_px[1].abs() - half_px[1] + r;
    let d_body = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r;

    let q = match edge.min(3) {
        0 => [rel_px[0] - arrow_offset_px, -(rel_px[1] + half_px[1])],
        1 => [rel_px[0] - arrow_offset_px, rel_px[1] - half_px[1]],
        2 => [rel_px[1] - arrow_offset_px, -(rel_px[0] + half_px[0])],
        _ => [rel_px[1] - arrow_offset_px, rel_px[0] - half_px[0]],
    };
    let arrow_h = 6.0 * s;
    let tip_r = 1.5 * s;
    let neck_k = 2.0 * s;
    let h_c = (arrow_h - tip_r).max(1.0);
    let sink = 4.0 * s;
    let tri_h = h_c + sink;
    let dim = [tri_h, tri_h];

    let t = [q[0].abs(), h_c - q[1]];
    let dot_q = (dim[0] * dim[0] + dim[1] * dim[1]).max(1e-6);
    let dot_tq = t[0] * dim[0] + t[1] * dim[1];
    let k1 = (dot_tq / dot_q).clamp(0.0, 1.0);
    let ax = t[0] - dim[0] * k1;
    let ay = t[1] - dim[1] * k1;
    let k2 = (t[0] / dim[0].max(1e-6)).clamp(0.0, 1.0);
    let bx = t[0] - dim[0] * k2;
    let by = t[1] - dim[1];
    let d1x = ax * ax + ay * ay;
    let d1y = -(t[0] * dim[1] - t[1] * dim[0]);
    let d2x = bx * bx + by * by;
    let d2y = -(t[1] - dim[1]);
    let dx = d1x.min(d2x);
    let dy = d1y.min(d2y);
    let sgn = if dy > 0.0 {
        1.0
    } else if dy < 0.0 {
        -1.0
    } else {
        0.0
    };
    let d_tri = -dx.max(0.0).sqrt() * sgn - tip_r;

    let h = (neck_k - (d_body - d_tri).abs()).max(0.0) / neck_k.max(1e-4);
    d_body.min(d_tri) - h * h * neck_k * 0.25
}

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

/// Specification for [`MacosOpticalElExt::progressive_blur`] and
/// [`MacosOpticalElExt::vibrant_blend`].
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

/// Specification for [`MacosOpticalElExt::conic_wheel`] (`Color Picker - Wheel 121:12520`).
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

// ============================================================================
// GPU Uniform Structs (Strict 16-Byte Alignment & Compile-Time Layout Checks)
// ============================================================================

/// Standalone `liquid_glass.wgsl` fragment uniform block (320 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct LiquidGlassUniform {
    pub rect_px: [f32; 4],
    pub radii_px: [f32; 4],
    pub shape_params: [f32; 4],
    pub optics: [f32; 4],
    pub light_shadow: [f32; 4],
    pub pyramid_place: [f32; 4],
    pub viewport_flags: [f32; 4],
    pub base_fill0_rgba: [f32; 4],
    pub base_fill1_rgba: [f32; 4],
    pub base_fill2_rgba: [f32; 4],
    pub blend_modes: [u32; 4],
    pub inner0_geom: [f32; 4],
    pub inner0_rgba: [f32; 4],
    pub inner1_geom: [f32; 4],
    pub inner1_rgba: [f32; 4],
    pub stroke_cartouche: [f32; 4],
    pub phys_geom: [f32; 4],
    pub phys_surf: [f32; 4],
    pub phys_spec: [f32; 4],
    pub phys_meta: [f32; 4],
}

const _: () = {
    assert!(size_of::<LiquidGlassUniform>() == 320);
    assert!(offset_of!(LiquidGlassUniform, rect_px) == 0);
    assert!(offset_of!(LiquidGlassUniform, radii_px) == 16);
    assert!(offset_of!(LiquidGlassUniform, shape_params) == 32);
    assert!(offset_of!(LiquidGlassUniform, optics) == 48);
    assert!(offset_of!(LiquidGlassUniform, light_shadow) == 64);
    assert!(offset_of!(LiquidGlassUniform, pyramid_place) == 80);
    assert!(offset_of!(LiquidGlassUniform, viewport_flags) == 96);
    assert!(offset_of!(LiquidGlassUniform, base_fill0_rgba) == 112);
    assert!(offset_of!(LiquidGlassUniform, base_fill1_rgba) == 128);
    assert!(offset_of!(LiquidGlassUniform, base_fill2_rgba) == 144);
    assert!(offset_of!(LiquidGlassUniform, blend_modes) == 160);
    assert!(offset_of!(LiquidGlassUniform, inner0_geom) == 176);
    assert!(offset_of!(LiquidGlassUniform, inner0_rgba) == 192);
    assert!(offset_of!(LiquidGlassUniform, inner1_geom) == 208);
    assert!(offset_of!(LiquidGlassUniform, inner1_rgba) == 224);
    assert!(offset_of!(LiquidGlassUniform, stroke_cartouche) == 240);
    assert!(offset_of!(LiquidGlassUniform, phys_geom) == 256);
    assert!(offset_of!(LiquidGlassUniform, phys_surf) == 272);
    assert!(offset_of!(LiquidGlassUniform, phys_spec) == 288);
    assert!(offset_of!(LiquidGlassUniform, phys_meta) == 304);
};

/// `progressive_blur.wgsl` uniform block (64 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct ProgressiveBlurUniform {
    pub axis_px: [f32; 4],
    pub blur_range: [f32; 4],
    pub dims: [f32; 4],
    pub tint_flags: [f32; 4],
}

const _: () = {
    assert!(size_of::<ProgressiveBlurUniform>() == 64);
    assert!(offset_of!(ProgressiveBlurUniform, axis_px) == 0);
    assert!(offset_of!(ProgressiveBlurUniform, blur_range) == 16);
    assert!(offset_of!(ProgressiveBlurUniform, dims) == 32);
    assert!(offset_of!(ProgressiveBlurUniform, tint_flags) == 48);
};

/// `conic_wheel.wgsl` uniform block (32 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct ConicWheelUniform {
    pub params: [f32; 4],
    pub style: [f32; 4],
}

const _: () = {
    assert!(size_of::<ConicWheelUniform>() == 32);
    assert!(size_of::<ConicWheelUniform>().is_multiple_of(16));
    assert!(offset_of!(ConicWheelUniform, params) == 0);
    assert!(offset_of!(ConicWheelUniform, style) == 16);
};

/// Per-slot projection/rect/radii/clip/fade/presence/data uniform replacing Rune's group-0
/// globals and vertex instance attributes (112 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(crate) struct SlotFrameUniform {
    pub projection: [f32; 4],
    pub rect: [f32; 4],
    pub radii: [f32; 4],
    pub clip: [f32; 4],
    pub fade: [u32; 4],
    pub param0: [f32; 4],
    pub data: [f32; 4],
}

const _: () = {
    assert!(size_of::<SlotFrameUniform>() == 112);
    assert!(offset_of!(SlotFrameUniform, projection) == 0);
    assert!(offset_of!(SlotFrameUniform, rect) == 16);
    assert!(offset_of!(SlotFrameUniform, radii) == 32);
    assert!(offset_of!(SlotFrameUniform, clip) == 48);
    assert!(offset_of!(SlotFrameUniform, fade) == 64);
    assert!(offset_of!(SlotFrameUniform, param0) == 80);
    assert!(offset_of!(SlotFrameUniform, data) == 96);
};

// ============================================================================
// Bounded Content-Addressed Spec Interner
// ============================================================================

struct PoolEntry<T> {
    spec: T,
    handle: u32,
    last_touch: u64,
}

struct SpecPool<T> {
    entries: Vec<PoolEntry<T>>,
    by_spec: HashMap<T, usize>,
    cursor: usize,
    next_gen: u32,
    tick: u64,
}

impl<T: Clone + Eq + Hash> SpecPool<T> {
    fn new() -> Self {
        Self {
            entries: Vec::new(),
            by_spec: HashMap::new(),
            cursor: 0,
            next_gen: 1,
            tick: 0,
        }
    }

    fn make_handle(epoch: u32, slot: usize) -> u32 {
        // Keep top 2 bits clear so `f32::from_bits(handle)` is never NaN/Inf.
        let g = (epoch & 0x0003_FFFF).max(1);
        (g << 12) | (slot as u32 & 0x0FFF)
    }

    fn intern(&mut self, spec: T) -> u32 {
        self.tick = self.tick.wrapping_add(1);
        let tick = self.tick;
        if let Some(&idx) = self.by_spec.get(&spec) {
            self.entries[idx].last_touch = tick;
            return self.entries[idx].handle;
        }
        let epoch = self.next_gen;
        self.next_gen = (self.next_gen + 1) & 0x0003_FFFF;
        if self.next_gen == 0 {
            self.next_gen = 1;
        }
        if self.entries.len() < SPEC_POOL_CAPACITY {
            let idx = self.entries.len();
            let handle = Self::make_handle(epoch, idx);
            let spec_clone = spec.clone();
            self.entries.push(PoolEntry {
                spec,
                handle,
                last_touch: tick,
            });
            self.by_spec.insert(spec_clone, idx);
            return handle;
        }
        let mut victim = self.cursor;
        let mut oldest_touch = u64::MAX;
        for _ in 0..SPEC_POOL_CAPACITY {
            let idx = self.cursor;
            self.cursor = (self.cursor + 1) % SPEC_POOL_CAPACITY;
            let touch = self.entries[idx].last_touch;
            if tick.saturating_sub(touch) >= 1024 {
                victim = idx;
                break;
            }
            if touch < oldest_touch {
                oldest_touch = touch;
                victim = idx;
            }
        }
        let old = self.entries[victim].spec.clone();
        self.by_spec.remove(&old);
        let handle = Self::make_handle(epoch, victim);
        let spec_clone = spec.clone();
        self.entries[victim] = PoolEntry {
            spec,
            handle,
            last_touch: tick,
        };
        self.by_spec.insert(spec_clone, victim);
        handle
    }

    fn lookup(&self, handle: u32) -> Option<T> {
        if handle == 0 {
            return None;
        }
        let idx = (handle & 0x0FFF) as usize;
        self.entries
            .get(idx)
            .filter(|e| e.handle == handle)
            .map(|e| e.spec.clone())
    }
}

fn liquid_glass_pool() -> &'static Mutex<SpecPool<LiquidGlassSpec>> {
    static POOL: OnceLock<Mutex<SpecPool<LiquidGlassSpec>>> = OnceLock::new();
    POOL.get_or_init(|| Mutex::new(SpecPool::new()))
}

fn progressive_blur_pool() -> &'static Mutex<SpecPool<ProgressiveBlurSpec>> {
    static POOL: OnceLock<Mutex<SpecPool<ProgressiveBlurSpec>>> = OnceLock::new();
    POOL.get_or_init(|| Mutex::new(SpecPool::new()))
}

fn conic_wheel_pool() -> &'static Mutex<SpecPool<ConicWheelSpec>> {
    static POOL: OnceLock<Mutex<SpecPool<ConicWheelSpec>>> = OnceLock::new();
    POOL.get_or_init(|| Mutex::new(SpecPool::new()))
}

fn squircle_icon_pool() -> &'static Mutex<SpecPool<SquircleIconSpec>> {
    static POOL: OnceLock<Mutex<SpecPool<SquircleIconSpec>>> = OnceLock::new();
    POOL.get_or_init(|| Mutex::new(SpecPool::new()))
}

fn analytic_dot_pool() -> &'static Mutex<SpecPool<AnalyticDotSpec>> {
    static POOL: OnceLock<Mutex<SpecPool<AnalyticDotSpec>>> = OnceLock::new();
    POOL.get_or_init(|| Mutex::new(SpecPool::new()))
}

pub(crate) fn intern_liquid_glass(spec: LiquidGlassSpec) -> u32 {
    liquid_glass_pool()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .intern(spec)
}

pub(crate) fn lookup_liquid_glass(handle: u32) -> Option<LiquidGlassSpec> {
    liquid_glass_pool()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .lookup(handle)
}

pub(crate) fn intern_progressive_blur(spec: ProgressiveBlurSpec) -> u32 {
    progressive_blur_pool()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .intern(spec)
}

pub(crate) fn lookup_progressive_blur(handle: u32) -> Option<ProgressiveBlurSpec> {
    progressive_blur_pool()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .lookup(handle)
}

pub(crate) fn intern_conic_wheel(spec: ConicWheelSpec) -> u32 {
    conic_wheel_pool()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .intern(spec)
}

pub(crate) fn lookup_conic_wheel(handle: u32) -> Option<ConicWheelSpec> {
    conic_wheel_pool()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .lookup(handle)
}

pub(crate) fn intern_squircle_icon(spec: SquircleIconSpec) -> u32 {
    squircle_icon_pool()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .intern(spec)
}

pub(crate) fn lookup_squircle_icon(handle: u32) -> Option<SquircleIconSpec> {
    squircle_icon_pool()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .lookup(handle)
}

pub(crate) fn intern_analytic_dot(spec: AnalyticDotSpec) -> u32 {
    analytic_dot_pool()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .intern(spec)
}

pub(crate) fn lookup_analytic_dot(handle: u32) -> Option<AnalyticDotSpec> {
    analytic_dot_pool()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .lookup(handle)
}

// ============================================================================
// `rune::El` Builder Extension Trait
// ============================================================================

/// Extension methods attaching macOS 27 optical shaders onto [`rune::El`] via Rune's public
/// `El::effect` API.
pub trait MacosOpticalElExt: Sized {
    /// Backs this element with the macOS 27 Liquid Glass shader (`liquid_glass.wgsl`).
    fn liquid_glass(self, spec: LiquidGlassSpec) -> Self;

    /// Backs this element with progressive blur (`Scroll Edge Soft`), dual-blur sidebar
    /// (`Sidebars/BG`), or vibrant blend (`progressive_blur.wgsl`).
    fn progressive_blur(self, spec: ProgressiveBlurSpec) -> Self;

    /// Backs this element with a crisp rounded-rect W3C/Figma sRGB backdrop blend
    /// (`MARK_VIBRANT_BLEND`), converting linear [`rune::Color`] to straight sRGB.
    fn vibrant_blend(self, color: rune::Color, blend: FigmaBlendMode) -> Self;

    /// Renders a 360° angular rainbow color wheel (`conic_wheel.wgsl`, `Color Picker - Wheel`).
    fn conic_wheel(self, spec: ConicWheelSpec) -> Self;

    /// Renders a linear-light premultiplied mipmapped icon clipped analytically to an `n = 4.0`
    /// superellipse with a `0.8 px` inner specular highlight (`squircle_icon.wgsl`).
    fn squircle_icon(self, spec: SquircleIconSpec) -> Self;

    /// Renders an analytic radial SDF indicator dot (`analytic_dot.wgsl`).
    fn analytic_dot(self, spec: AnalyticDotSpec) -> Self;
}

#[inline]
pub(crate) fn encode_icon_generation_f32(generation: u64) -> (f32, f32) {
    let lo = f32::from_bits(((generation as u32) & 0x00FF_FFFF) | 0x3F80_0000);
    let hi = f32::from_bits((((generation >> 24) as u32) & 0x00FF_FFFF) | 0x3F80_0000);
    (lo, hi)
}

impl MacosOpticalElExt for rune::El {
    fn liquid_glass(mut self, spec: LiquidGlassSpec) -> Self {
        if spec.corner_smoothing > 0.001 {
            self = self.continuous_corners();
        }
        let handle = intern_liquid_glass(spec);
        // Always set `effect_backdrop(true)` so Rune emits the slot before fill/border/shadows
        // and punches the outer-shadow interior hole even under `reduce_transparency`.
        self.effect(MARK_LIQUID_GLASS)
            .effect_backdrop(true)
            .effect_applies_opacity(true)
            .effect_bleed(spec.bleed_pt())
            .effect_data([f32::from_bits(handle), 0.0, 0.0, 0.0])
    }

    fn progressive_blur(self, spec: ProgressiveBlurSpec) -> Self {
        let handle = intern_progressive_blur(spec);
        self.effect(spec.mark())
            .effect_backdrop(true)
            .effect_applies_opacity(true)
            .effect_data([f32::from_bits(handle), 0.0, 0.0, 0.0])
    }

    fn vibrant_blend(self, color: rune::Color, blend: FigmaBlendMode) -> Self {
        let srgb = [
            rune::color::srgb_encode(color.r),
            rune::color::srgb_encode(color.g),
            rune::color::srgb_encode(color.b),
            color.a.clamp(0.0, 1.0),
        ];
        <Self as MacosOpticalElExt>::progressive_blur(
            self,
            ProgressiveBlurSpec {
                mode: ProgressiveBlurMode::VibrantBlend { color: srgb, blend },
                ..ProgressiveBlurSpec::default()
            },
        )
    }

    fn conic_wheel(self, spec: ConicWheelSpec) -> Self {
        let handle = intern_conic_wheel(spec);
        self.effect(MARK_CONIC_WHEEL)
            .effect_backdrop(false)
            .effect_applies_opacity(true)
            .effect_data([f32::from_bits(handle), 0.0, 0.0, 0.0])
    }

    fn squircle_icon(self, spec: SquircleIconSpec) -> Self {
        let icon_gen = spec.icon.generation();
        let (gen_lo, gen_hi) = encode_icon_generation_f32(icon_gen);
        let handle = intern_squircle_icon(spec);
        self.effect(MARK_SQUIRCLE_ICON)
            .effect_backdrop(false)
            .effect_applies_opacity(true)
            .effect_bleed(2.0)
            .effect_data([f32::from_bits(handle), gen_lo, gen_hi, 0.0])
    }

    fn analytic_dot(self, spec: AnalyticDotSpec) -> Self {
        let handle = intern_analytic_dot(spec);
        self.effect(MARK_ANALYTIC_DOT)
            .effect_backdrop(false)
            .effect_applies_opacity(true)
            .effect_bleed(2.0)
            .effect_data([f32::from_bits(handle), 0.0, 0.0, 0.0])
    }
}

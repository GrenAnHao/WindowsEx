use std::hash::{Hash, Hasher};

use super::hash_eq::{arr_eq, f32_eq, hash_arr, hash_f32};
use super::uniforms::LiquidGlassUniform;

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
/// [`super::MacosOpticalElExt::liquid_glass`].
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

fn pack_inner_shadow(s: Option<InnerShadowSpec>) -> ([f32; 4], [f32; 4]) {
    match s {
        Some(is) => (
            [is.offset_y, is.blur_radius, is.spread, is.blend.as_f32()],
            is.color,
        ),
        None => ([0.0; 4], [0.0; 4]),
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

    fn pack_flags(&self, has_blur_pyramid: bool) -> u32 {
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
        flags
    }

    fn pack_physical_fields(&self) -> (f32, [f32; 4], [f32; 4], [f32; 4], [f32; 4]) {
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
        let flags = self.pack_flags(has_blur_pyramid);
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
        let (inner0_geom, inner0_rgba) = pack_inner_shadow(self.inner_shadows[0]);
        let (inner1_geom, inner1_rgba) = pack_inner_shadow(self.inner_shadows[1]);
        let (light_angle_rad, phys_geom, phys_surf, phys_spec, phys_meta) =
            self.pack_physical_fields();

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

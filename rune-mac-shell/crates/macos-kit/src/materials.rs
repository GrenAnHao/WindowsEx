//! macOS 27 Liquid Glass GPU compositor bridge (`El::liquid_glass`), Progressive Blur
//! (`Scroll Edge Soft` & `Sidebars/BG`), `VibrantBlend`, 10-tier `Materials` (zero-border rule &
//! dual-layer `Ultrathick`), Bento inner cards, multi-tier optical elevation shadows, soft-clip
//! shadow wrappers, `_Control BG`, Scroll Edge Hard, and zero-gap / toolbar Focus Rings.
//!
//! Strictly follows `docs/APPLE_LIQUID_GLASS_SPEC.md` and `docs/macos27-audit/WGSL_LIQUID_GLASS_SPEC.md`:
//! - Drives Rune's native WGSL Liquid Glass (`liquid_glass.wgsl`) and Progressive Blur
//!   (`progressive_blur.wgsl`) pipelines without mutating any BLAKE3-locked shader.
//! - Never places `.clip_rounded(...)` on an `El` that carries outer elevation shadows.
//! - Honors `GlassBackdropMode::InWindowBlur` vs `ExternalHostBackdrop`.
//! - Honors `reduce_transparency` (`>= 0.95` opaque matte, 0 GPU blur/refraction passes) and
//!   `high_contrast` (`IC` accent/border contrast boost).

use macos_optical::{
    CartoucheSpec, InnerShadowSpec, LiquidGlassSpec, MacosOpticalElExt, PhysicalOpticalParams,
    ProgressiveBlurMode, ProgressiveBlurSpec,
};
use rune::color::srgb_encode;
use rune::{Color, El, Shadow, Spring, Transition, el};

use crate::optical::{OpticalComponentKind, SurfaceProfile};
use crate::theme::{ControlState, GlassBackdropMode, MacTheme};
use crate::tokens::colors::{
    ControlBgRole, FigmaBlendMode, MacAccent, blend_srgb_over, material_dark_medium,
    material_dark_thick, material_dark_thin, material_dark_ultra_thick, material_dark_ultra_thin,
    material_light_medium, material_light_thick, material_light_thin, material_light_ultra_thick,
    material_light_ultra_thick_base, material_light_ultra_thin, over_color, srgb_rgba,
};
use crate::tokens::glass::{
    DOCK_GLASS_PRESET, ElevationShadowSpec, FloatingElevation, GlassBlendLayer,
    GlassInnerShadowSpec, GlassTier, InputSurfaceState, LiquidGlassPreset, MATERIAL_BLUR_SIGMA_DIP,
    MaterialThickness, OpticalDensityTier, POPOVER_SHADOW_MARGIN_DIP,
    SCROLL_EDGE_HARD_BLUR_SIGMA_DIP, SOFT_CLIP_BOTTOM, SOFT_CLIP_EDGE, ShadowLayerSpec,
    WINDOW_SHADOW_MARGIN_DIP, input_surface_spec,
};

// ---------------------------------------------------------------------------
// Blend Mode Bridge (`macos_kit::FigmaBlendMode` <-> `macos_optical::FigmaBlendMode`)
// ---------------------------------------------------------------------------

/// Losslessly converts `macos_kit`'s [`FigmaBlendMode`] token into Rune's GPU [`macos_optical::FigmaBlendMode`].
#[inline]
pub const fn to_rune_blend(mode: FigmaBlendMode) -> macos_optical::FigmaBlendMode {
    match mode {
        FigmaBlendMode::Normal => macos_optical::FigmaBlendMode::Normal,
        FigmaBlendMode::Multiply => macos_optical::FigmaBlendMode::Multiply,
        FigmaBlendMode::Screen => macos_optical::FigmaBlendMode::Screen,
        FigmaBlendMode::Overlay => macos_optical::FigmaBlendMode::Overlay,
        FigmaBlendMode::Darken => macos_optical::FigmaBlendMode::Darken,
        FigmaBlendMode::Lighten => macos_optical::FigmaBlendMode::Lighten,
        FigmaBlendMode::ColorDodge => macos_optical::FigmaBlendMode::ColorDodge,
        FigmaBlendMode::LinearBurn => macos_optical::FigmaBlendMode::LinearBurn,
        FigmaBlendMode::LinearDodge => macos_optical::FigmaBlendMode::LinearDodge,
        FigmaBlendMode::Luminosity => macos_optical::FigmaBlendMode::Luminosity,
        FigmaBlendMode::Saturation => macos_optical::FigmaBlendMode::Saturation,
    }
}

/// Losslessly converts Rune's [`macos_optical::FigmaBlendMode`] back into `macos_kit`'s [`FigmaBlendMode`].
#[inline]
pub const fn from_rune_blend(mode: macos_optical::FigmaBlendMode) -> FigmaBlendMode {
    match mode {
        macos_optical::FigmaBlendMode::Normal => FigmaBlendMode::Normal,
        macos_optical::FigmaBlendMode::Multiply => FigmaBlendMode::Multiply,
        macos_optical::FigmaBlendMode::Screen => FigmaBlendMode::Screen,
        macos_optical::FigmaBlendMode::Overlay => FigmaBlendMode::Overlay,
        macos_optical::FigmaBlendMode::Darken => FigmaBlendMode::Darken,
        macos_optical::FigmaBlendMode::Lighten => FigmaBlendMode::Lighten,
        macos_optical::FigmaBlendMode::ColorDodge => FigmaBlendMode::ColorDodge,
        macos_optical::FigmaBlendMode::LinearBurn => FigmaBlendMode::LinearBurn,
        macos_optical::FigmaBlendMode::LinearDodge => FigmaBlendMode::LinearDodge,
        macos_optical::FigmaBlendMode::Luminosity => FigmaBlendMode::Luminosity,
        macos_optical::FigmaBlendMode::Saturation => FigmaBlendMode::Saturation,
    }
}

impl From<FigmaBlendMode> for macos_optical::FigmaBlendMode {
    #[inline]
    fn from(mode: FigmaBlendMode) -> Self {
        to_rune_blend(mode)
    }
}

impl From<macos_optical::FigmaBlendMode> for FigmaBlendMode {
    #[inline]
    fn from(mode: macos_optical::FigmaBlendMode) -> Self {
        from_rune_blend(mode)
    }
}

// ---------------------------------------------------------------------------
// Internal sRGB Encoding Helpers
// ---------------------------------------------------------------------------

#[inline]
fn hex_to_srgb4(rgb: u32, alpha: f32) -> [f32; 4] {
    [
        ((rgb >> 16) & 0xFF) as f32 / 255.0,
        ((rgb >> 8) & 0xFF) as f32 / 255.0,
        (rgb & 0xFF) as f32 / 255.0,
        alpha.clamp(0.0, 1.0),
    ]
}

#[inline]
fn color_to_srgb3(c: Color) -> [f32; 3] {
    [
        srgb_encode(c.r.clamp(0.0, 1.0)),
        srgb_encode(c.g.clamp(0.0, 1.0)),
        srgb_encode(c.b.clamp(0.0, 1.0)),
    ]
}

#[inline]
fn color_to_srgb4(c: Color) -> [f32; 4] {
    let [r, g, b] = color_to_srgb3(c);
    [r, g, b, c.a.clamp(0.0, 1.0)]
}

#[inline]
fn to_rune_inner_shadow(spec: GlassInnerShadowSpec, alpha_scale: f32) -> InnerShadowSpec {
    InnerShadowSpec {
        offset_y: spec.offset_y,
        blur_radius: spec.blur_radius,
        spread: spec.spread,
        color: hex_to_srgb4(spec.rgb, spec.alpha * alpha_scale),
        blend: to_rune_blend(spec.blend),
    }
}

/// Packs up to 3 Figma `GlassBlendLayer` rows into `LiquidGlassSpec::base_fills`, collapsing
/// leading consecutive `Normal` layers (`Small` Light `#000@0.25 N` + `#FFF@0.25 N`) losslessly.
fn pack_base_fills(
    layers: &[GlassBlendLayer],
    alpha_scale: f32,
) -> [([f32; 4], macos_optical::FigmaBlendMode); 3] {
    let empty = ([0.0; 4], macos_optical::FigmaBlendMode::Normal);
    let mut out = [empty; 3];
    if layers.is_empty() {
        return out;
    }

    // `Small` Light has 4 layers whose first two are `Normal`: collapse them algebraically
    // (`a_out = a1 + a0*(1-a1)`, `c_out = (c1*a1 + c0*a0*(1-a1))/a_out`) with zero visual error.
    let mut src_idx = 0usize;
    let mut dst_idx = 0usize;
    if layers.len() > 3
        && layers[0].blend == FigmaBlendMode::Normal
        && layers[1].blend == FigmaBlendMode::Normal
    {
        let c0 = hex_to_srgb4(layers[0].rgb, layers[0].alpha);
        let c1 = hex_to_srgb4(layers[1].rgb, layers[1].alpha);
        let a_out = c1[3] + c0[3] * (1.0 - c1[3]);
        if a_out > 1e-6 {
            let mix_ch = |k: usize| (c1[k] * c1[3] + c0[k] * c0[3] * (1.0 - c1[3])) / a_out;
            out[0] = (
                [
                    mix_ch(0),
                    mix_ch(1),
                    mix_ch(2),
                    (a_out * alpha_scale).clamp(0.0, 1.0),
                ],
                macos_optical::FigmaBlendMode::Normal,
            );
            dst_idx = 1;
        }
        src_idx = 2;
    }

    while src_idx < layers.len() && dst_idx < 3 {
        let l = layers[src_idx];
        out[dst_idx] = (
            hex_to_srgb4(l.rgb, l.alpha * alpha_scale),
            to_rune_blend(l.blend),
        );
        src_idx += 1;
        dst_idx += 1;
    }
    out
}

/// Packs the trailing 2 primary opposing clear-coat `INNER_SHADOW` rims into `LiquidGlassSpec`.
fn pack_inner_shadows(
    shadows: &[GlassInnerShadowSpec],
    alpha_scale: f32,
) -> [Option<InnerShadowSpec>; 2] {
    match shadows.len() {
        0 => [None, None],
        1 => [Some(to_rune_inner_shadow(shadows[0], alpha_scale)), None],
        n => [
            Some(to_rune_inner_shadow(shadows[n - 2], alpha_scale)),
            Some(to_rune_inner_shadow(shadows[n - 1], alpha_scale)),
        ],
    }
}

/// Returns the calibrated `>= 0.96` opaque sRGB matte fill for `tier` under `Reduce Transparency`.
fn reduce_transparency_matte_srgb(tier: GlassTier, theme: &MacTheme) -> [f32; 4] {
    if tier == GlassTier::SmallTinted {
        return color_to_srgb4(theme.accent_color().alpha(0.98));
    }
    match (tier, theme.dark) {
        (GlassTier::Small | GlassTier::SmallInactive | GlassTier::MediumLarge, true) => {
            [26.0 / 255.0, 27.0 / 255.0, 34.0 / 255.0, 0.96]
        }
        (GlassTier::Small | GlassTier::SmallInactive | GlassTier::MediumLarge, false) => {
            [244.0 / 255.0, 245.0 / 255.0, 248.0 / 255.0, 0.97]
        }
        (GlassTier::MagnifyLens, true) => [246.0 / 255.0, 247.0 / 255.0, 250.0 / 255.0, 0.99],
        (GlassTier::MagnifyLens, false) => [1.0, 1.0, 1.0, 0.99],
        (GlassTier::Menu | GlassTier::Popover | GlassTier::Notification, true) => {
            [32.0 / 255.0, 34.0 / 255.0, 42.0 / 255.0, 0.97]
        }
        (GlassTier::Menu | GlassTier::Popover | GlassTier::Notification, false) => {
            [248.0 / 255.0, 249.0 / 255.0, 252.0 / 255.0, 0.98]
        }
        (GlassTier::SmallTinted, _) => color_to_srgb4(theme.accent_color().alpha(0.98)),
    }
}

// ---------------------------------------------------------------------------
// Liquid Glass Spec Builders & Element Applicators
// ---------------------------------------------------------------------------

/// Returns `(top, bottom)` optical fill gradient colors for a [`GlassTier`] under `theme`.
///
/// Retained for non-GPU controls (e.g. matte fallback swatches or Switch resting knobs) and
/// inspection galleries. Real Liquid Glass surfaces use [`apply_liquid_glass`] /
/// [`apply_liquid_glass_with_spec`] driving Rune's native WGSL shader.
pub fn liquid_glass_gradient(tier: GlassTier, theme: &MacTheme) -> (Color, Color) {
    if theme.reduce_transparency {
        if tier == GlassTier::SmallTinted {
            let tint = theme.accent_color();
            return (tint.alpha(0.98), tint.alpha(0.99));
        }
        return match (tier, theme.dark) {
            (GlassTier::Small | GlassTier::SmallInactive | GlassTier::MediumLarge, true) => (
                srgb_rgba(26, 27, 34, 0.96),
                srgb_rgba(18, 19, 24, 0.97),
            ),
            (GlassTier::Small | GlassTier::SmallInactive | GlassTier::MediumLarge, false) => (
                srgb_rgba(244, 245, 248, 0.97),
                srgb_rgba(236, 238, 243, 0.98),
            ),
            (GlassTier::MagnifyLens, true) => (
                srgb_rgba(246, 247, 250, 0.99),
                srgb_rgba(236, 238, 242, 0.99),
            ),
            (GlassTier::MagnifyLens, false) => (
                srgb_rgba(255, 255, 255, 0.99),
                srgb_rgba(245, 247, 250, 0.99),
            ),
            (GlassTier::Menu | GlassTier::Popover | GlassTier::Notification, true) => (
                srgb_rgba(32, 34, 42, 0.97),
                srgb_rgba(25, 27, 34, 0.98),
            ),
            (GlassTier::Menu | GlassTier::Popover | GlassTier::Notification, false) => (
                srgb_rgba(248, 249, 252, 0.98),
                srgb_rgba(241, 243, 248, 0.99),
            ),
            (GlassTier::SmallTinted, _) => {
                let tint = theme.accent_color();
                (tint.alpha(0.98), tint.alpha(0.99))
            }
        };
    }

    match (tier, theme.dark) {
        (GlassTier::Small, true) => (
            srgb_rgba(44, 46, 54, 0.34),
            srgb_rgba(24, 25, 30, 0.24),
        ),
        (GlassTier::Small, false) => (
            srgb_rgba(255, 255, 255, 0.66),
            srgb_rgba(245, 246, 250, 0.46),
        ),
        (GlassTier::SmallTinted, true) => {
            let tint = theme.accent_color();
            (tint.alpha(0.86), tint.alpha(0.76))
        }
        (GlassTier::SmallTinted, false) => {
            let tint = theme.accent_color();
            (tint.alpha(0.88), tint.alpha(0.78))
        }
        (GlassTier::SmallInactive, true) => (
            srgb_rgba(38, 39, 44, 0.52),
            srgb_rgba(32, 33, 38, 0.48),
        ),
        (GlassTier::SmallInactive, false) => (
            srgb_rgba(246, 246, 248, 0.72),
            srgb_rgba(242, 242, 245, 0.68),
        ),
        (GlassTier::MediumLarge, true) => (
            srgb_rgba(36, 36, 42, 0.88),
            srgb_rgba(30, 30, 36, 0.84),
        ),
        (GlassTier::MediumLarge, false) => (
            srgb_rgba(248, 248, 250, 0.91),
            srgb_rgba(244, 244, 248, 0.88),
        ),
        (GlassTier::Menu, true) => (
            srgb_rgba(30, 30, 36, 0.78),
            srgb_rgba(26, 26, 32, 0.76),
        ),
        (GlassTier::Menu, false) => (
            srgb_rgba(246, 246, 249, 0.84),
            srgb_rgba(242, 243, 247, 0.82),
        ),
        (GlassTier::Popover, true) => (
            srgb_rgba(30, 30, 36, 0.78),
            srgb_rgba(26, 26, 32, 0.76),
        ),
        (GlassTier::Popover, false) => (
            srgb_rgba(246, 246, 249, 0.84),
            srgb_rgba(242, 243, 247, 0.82),
        ),
        (GlassTier::Notification, true) => (
            srgb_rgba(36, 36, 42, 0.88),
            srgb_rgba(32, 32, 38, 0.85),
        ),
        (GlassTier::Notification, false) => (
            srgb_rgba(248, 248, 250, 0.91),
            srgb_rgba(244, 245, 248, 0.88),
        ),
        // Official macOS 27 `_Knob Clicked` (`4348:11417`): crystal-clear refractive droplet.
        (GlassTier::MagnifyLens, true) => (
            srgb_rgba(255, 255, 255, 0.03),
            srgb_rgba(255, 255, 255, 0.03),
        ),
        (GlassTier::MagnifyLens, false) => (
            srgb_rgba(255, 255, 255, 0.05),
            srgb_rgba(255, 255, 255, 0.05),
        ),
    }
}

/// Builds native [`macos_optical::PhysicalOpticalParams`] for any [`OpticalComponentKind`] resolved live
/// from `theme`'s registered `OpticalTuningHandle` (or official defaults when unregistered).
pub fn physical_params_for_component(
    kind: OpticalComponentKind,
    theme: &MacTheme,
    jelly_deform: [f32; 4],
) -> PhysicalOpticalParams {
    let opt = theme.resolve_component_tuning(kind).optical;
    let mut phys = opt.to_physical_params(jelly_deform);
    if theme.backdrop_mode == GlassBackdropMode::ExternalHostBackdrop {
        phys.frost_mix = 0.0;
    }
    if theme.high_contrast {
        phys.specular_opacity = (phys.specular_opacity * 1.25).min(1.0);
    }
    phys
}

/// Continuously attenuates physical Snell/specular/frost/tint parameters by `presence ∈ [0.0..=1.0]`
/// so low-presence glass (`p -> 0.0`) degrades smoothly into a zero-distortion identity pass-through
/// with `<= 1 LSB` difference across `p = 0.002` vs `p = 0.000` (zero abrupt white rim pop).
#[inline]
fn scale_physical_by_presence(mut phys: PhysicalOpticalParams, presence: f32) -> PhysicalOpticalParams {
    let p = presence.clamp(0.0, 1.0);
    if p >= 0.9999 {
        return phys;
    }
    phys.ior = 1.0 + (phys.ior - 1.0) * p;
    phys.glass_thickness_pt *= p;
    phys.dispersion *= p;
    phys.frost_mix *= p;
    phys.tint_alpha *= p;
    phys.specular_opacity *= p;
    phys
}

fn physical_params_for_preset(
    preset: &LiquidGlassPreset,
    theme: &MacTheme,
    lip_bezel: bool,
    component_override: Option<OpticalComponentKind>,
    jelly_deform: [f32; 4],
) -> Option<(PhysicalOpticalParams, f32)> {
    if theme.reduce_transparency || !preset.has_glass_effect {
        return None;
    }
    if let Some(kind) = component_override {
        let opt = theme.resolve_component_tuning(kind).optical;
        return Some((physical_params_for_component(kind, theme, jelly_deform), opt.frost_blur_dip));
    }

    let ext = theme.backdrop_mode == GlassBackdropMode::ExternalHostBackdrop;
    let hc: f32 = if theme.high_contrast { 1.25 } else { 1.0 };
    let is_dock = std::ptr::eq(preset, DOCK_GLASS_PRESET)
        || (preset.tier == GlassTier::MediumLarge
            && (preset.frost_radius - 16.0).abs() < 0.01
            && (preset.light_intensity - 0.10).abs() < 0.01);

    match preset.tier {
        GlassTier::MagnifyLens => {
            let kind = if lip_bezel {
                OpticalComponentKind::Switch
            } else {
                OpticalComponentKind::Slider
            };
            let opt = theme.resolve_component_tuning(kind).optical;
            Some((physical_params_for_component(kind, theme, jelly_deform), opt.frost_blur_dip))
        }
        GlassTier::Small | GlassTier::SmallTinted => {
            let opt = theme
                .resolve_component_tuning(OpticalComponentKind::GlassButton)
                .optical;
            Some((
                physical_params_for_component(OpticalComponentKind::GlassButton, theme, jelly_deform),
                opt.frost_blur_dip,
            ))
        }
        GlassTier::Popover => {
            let opt = theme
                .resolve_component_tuning(OpticalComponentKind::Popover12Way)
                .optical;
            Some((
                physical_params_for_component(OpticalComponentKind::Popover12Way, theme, jelly_deform),
                opt.frost_blur_dip,
            ))
        }
        GlassTier::MediumLarge if is_dock => Some((
            PhysicalOpticalParams {
                profile_mode: SurfaceProfile::ConvexSquircle as u32,
                bezel_width_pt: 18.0,
                glass_thickness_pt: 22.0,
                ior: 1.48,
                dispersion: 0.06,
                lip_mix: 0.0,
                frost_mix: if ext { 0.0 } else { 0.55 },
                tint_alpha: 0.08,
                squircle_n: 4.0,
                light_angle_deg: -45.0,
                specular_opacity: (0.58 * hc).min(1.0),
                specular_falloff: 4.5,
                specular_saturation: 2.6,
                opposite_rim_gain: 0.45,
                jelly_deform,
            },
            16.0,
        )),
        GlassTier::Menu | GlassTier::Notification => Some((
            PhysicalOpticalParams {
                profile_mode: SurfaceProfile::ConvexSquircle as u32,
                bezel_width_pt: 16.0,
                glass_thickness_pt: 18.0,
                ior: 1.46,
                dispersion: 0.05,
                lip_mix: 0.0,
                frost_mix: if ext { 0.0 } else { 0.60 },
                tint_alpha: 0.12,
                squircle_n: 4.0,
                light_angle_deg: -45.0,
                specular_opacity: (0.56 * hc).min(1.0),
                specular_falloff: 4.2,
                specular_saturation: 2.4,
                opposite_rim_gain: 0.44,
                jelly_deform,
            },
            preset.frost_radius,
        )),
        GlassTier::MediumLarge => Some((
            PhysicalOpticalParams {
                profile_mode: SurfaceProfile::ConvexSquircle as u32,
                bezel_width_pt: 16.0,
                glass_thickness_pt: 20.0,
                ior: 1.48,
                dispersion: 0.05,
                lip_mix: 0.0,
                frost_mix: if ext { 0.0 } else { 0.48 },
                tint_alpha: 0.08,
                squircle_n: 4.0,
                light_angle_deg: -45.0,
                specular_opacity: (0.60 * hc).min(1.0),
                specular_falloff: 4.5,
                specular_saturation: 2.6,
                opposite_rim_gain: 0.45,
                jelly_deform,
            },
            preset.frost_radius,
        )),
        GlassTier::SmallInactive => None,
    }
}

/// Builds a Frame-0 locked, GPU-ready [`macos_optical::LiquidGlassSpec`] for any tier in the 4-tier
/// [`OpticalDensityTier`] ladder:
/// - Tier 1 [`OpticalDensityTier::TransientLens`]: crystal-clear refractive lens (`0..2 px` blur,
///   Dark `rgba(255,255,255,0.03)` / Light `rgba(255,255,255,0.05)`, full 3D Snell refraction).
/// - Tier 2 [`OpticalDensityTier::FloatingMenuAndPopover`]: `28.0 px` blur (`frost_radius = 56.0`),
///   Dark `rgba(30,30,36,0.78)` + Vibrancy `1.5x` / Light `rgba(246,246,249,0.84)`, `3.0 DIP`
///   micro bevel highlight, `0.5 DIP` top inner highlight & closed contour.
/// - Tier 3 [`OpticalDensityTier::ModalPanelAndSheet`]: `36.0 px` blur (`frost_radius = 72.0`),
///   Dark `rgba(36,36,42,0.88)` / Light `rgba(248,248,250,0.91)`.
/// - Tier 4 [`OpticalDensityTier::SystemAlert`]: `42.0 px` blur (`frost_radius = 84.0`),
///   Dark `rgba(42,42,48,0.94)` / Light `rgba(250,250,252,0.96)`.
///
/// For Tiers 2–4, this intentionally targets Rune's standard glass branch (`physical: None`) so
/// internal `blur_mix` and `base_fills` stay 100% locked even during whole-layer Frame-0 entrance
/// opacity/scale transitions (`0.82 -> 1.0`), eliminating unblurred clear-glass flashes.
#[allow(clippy::too_many_lines)]
pub fn liquid_glass_spec_for_density_tier(
    tier: OpticalDensityTier,
    theme: &MacTheme,
    cartouche: Option<CartoucheSpec>,
) -> LiquidGlassSpec {
    let dspec = tier.spec(theme.dark);
    let empty_fill = ([0.0; 4], macos_optical::FigmaBlendMode::Normal);

    if theme.reduce_transparency {
        let matte = match (tier, theme.dark) {
            (OpticalDensityTier::TransientLens, true) => {
                [38.0 / 255.0, 40.0 / 255.0, 48.0 / 255.0, 0.96]
            }
            (OpticalDensityTier::TransientLens, false) => {
                [248.0 / 255.0, 248.0 / 255.0, 250.0 / 255.0, 0.96]
            }
            (OpticalDensityTier::FloatingMenuAndPopover, true) => {
                [34.0 / 255.0, 34.0 / 255.0, 40.0 / 255.0, 0.97]
            }
            (OpticalDensityTier::FloatingMenuAndPopover, false) => {
                [246.0 / 255.0, 246.0 / 255.0, 249.0 / 255.0, 0.97]
            }
            (OpticalDensityTier::ModalPanelAndSheet, true) => {
                [38.0 / 255.0, 38.0 / 255.0, 44.0 / 255.0, 0.98]
            }
            (OpticalDensityTier::ModalPanelAndSheet, false) => {
                [248.0 / 255.0, 248.0 / 255.0, 250.0 / 255.0, 0.98]
            }
            (OpticalDensityTier::SystemAlert, true) => {
                [42.0 / 255.0, 42.0 / 255.0, 48.0 / 255.0, 0.99]
            }
            (OpticalDensityTier::SystemAlert, false) => {
                [250.0 / 255.0, 250.0 / 255.0, 252.0 / 255.0, 0.99]
            }
        };
        let stroke_w = if theme.high_contrast { 1.5 } else { 1.0 };
        return LiquidGlassSpec {
            corner_smoothing: 0.6,
            frost_radius: 0.0,
            refraction: 0.0,
            depth: 0.0,
            dispersion: 0.0,
            splay: 0.0,
            light_angle_deg: 0.0,
            light_intensity: 0.0,
            hollow_shadow: None,
            unified_drop_shadow: None,
            base_fills: [(matte, macos_optical::FigmaBlendMode::Normal), empty_fill, empty_fill],
            inner_shadows: [None, None],
            inside_stroke: Some((stroke_w, 1.0, macos_optical::FigmaBlendMode::Normal)),
            cartouche,
            reduce_transparency: true,
            high_contrast: theme.high_contrast,
            dark_mode: theme.dark,
            lip_bezel: false,
            physical: None,
            directional_specular_rim: false,
        };
    }

    if tier == OpticalDensityTier::TransientLens {
        let mut phys = physical_params_for_component(
            OpticalComponentKind::Slider,
            theme,
            [1.0, 1.0, 0.0, 0.0],
        );
        phys.tint_alpha = dspec.base_tint_srgb[3];
        let stroke_a = if theme.high_contrast {
            0.44
        } else {
            dspec.top_inner_highlight_alpha
        };
        return LiquidGlassSpec {
            corner_smoothing: 0.6,
            frost_radius: 0.0,
            refraction: 0.90,
            depth: 4.0,
            dispersion: 0.06,
            splay: 0.20,
            light_angle_deg: -45.0,
            light_intensity: 0.0,
            hollow_shadow: None,
            unified_drop_shadow: None,
            base_fills: [empty_fill; 3],
            inner_shadows: [None, None],
            inside_stroke: Some((
                0.5,
                stroke_a,
                if theme.dark {
                    macos_optical::FigmaBlendMode::LinearDodge
                } else {
                    macos_optical::FigmaBlendMode::LinearBurn
                },
            )),
            cartouche,
            reduce_transparency: false,
            high_contrast: theme.high_contrast,
            dark_mode: theme.dark,
            lip_bezel: false,
            physical: Some(phys),
            directional_specular_rim: false,
        };
    }

    let frost_radius = if theme.backdrop_mode == GlassBackdropMode::ExternalHostBackdrop {
        0.0
    } else {
        dspec.frost_radius_pt
    };

    // Tier 2 & 3 Dark Mode inject a vibrancy saturation lift (safe for neutral grays in
    // `liquid_glass.wgsl`) immediately before the calibrated smoked base tint.
    let base_fills = if theme.dark && dspec.vibrancy_saturation > 1.01 {
        let sat_alpha = ((dspec.vibrancy_saturation - 1.0) * 0.50).clamp(0.0, 0.40);
        [
            ([1.0, 0.0, 0.0, sat_alpha], macos_optical::FigmaBlendMode::Saturation),
            (dspec.base_tint_srgb, macos_optical::FigmaBlendMode::Normal),
            empty_fill,
        ]
    } else {
        [
            (dspec.base_tint_srgb, macos_optical::FigmaBlendMode::Normal),
            empty_fill,
            empty_fill,
        ]
    };

    // `0.5 DIP` top inner specular highlight evaluated directly inside the unified SDF
    // (`+offset_y` casts cleanly along the top contour with zero rectangular seam on arrowed popovers).
    let top_highlight = InnerShadowSpec {
        offset_y: dspec.top_inner_highlight_dip,
        blur_radius: 0.75,
        spread: 0.0,
        color: [1.0, 1.0, 1.0, dspec.top_inner_highlight_alpha],
        blend: if theme.dark {
            macos_optical::FigmaBlendMode::LinearDodge
        } else {
            macos_optical::FigmaBlendMode::Normal
        },
    };

    // Closed `0.5 DIP` hairline bezel contour along the exact SDF (boosted under `high_contrast`).
    let inside_stroke = if theme.dark {
        let a = if theme.high_contrast { 0.62 } else { 0.24 };
        Some((0.5, a, macos_optical::FigmaBlendMode::LinearDodge))
    } else {
        let a = if theme.high_contrast { 0.56 } else { 0.16 };
        Some((0.5, a, macos_optical::FigmaBlendMode::LinearBurn))
    };

    let light_intensity = if theme.high_contrast { 0.22 } else { 0.14 };

    LiquidGlassSpec {
        corner_smoothing: 0.6,
        frost_radius,
        // Gentle `3.0 DIP` micro-bevel refraction (`blur_mix >= 0.94..1.0` across full card ->
        // 0% sharp text bleed while preserving crisp specular rim response).
        refraction: 0.08,
        depth: 6.0,
        dispersion: 0.0,
        splay: 0.15,
        light_angle_deg: -45.0,
        light_intensity,
        hollow_shadow: None,
        unified_drop_shadow: None,
        base_fills,
        inner_shadows: [Some(top_highlight), None],
        inside_stroke,
        cartouche,
        reduce_transparency: false,
        high_contrast: theme.high_contrast,
        dark_mode: theme.dark,
        lip_bezel: false,
        physical: None,
        directional_specular_rim: false,
    }
}

/// Applies the 4-tier [`OpticalDensityTier`] Liquid Glass material to `el` with continuous
/// `n = 4.0` squircle corners, Frame-0 locked full-radius blur & tint, `0.5 DIP` top inner
/// highlight, and (for non-arrowed surfaces) a `0.5 DIP` outer dark contrast ring.
///
/// Never calls `.clip_rounded(...)` so downstream elevation shadows stay completely unclipped.
pub fn apply_density_glass(
    el: El,
    tier: OpticalDensityTier,
    radius_dip: f32,
    cartouche: Option<CartoucheSpec>,
    theme: &MacTheme,
) -> El {
    let safe_r = if radius_dip.is_finite() {
        radius_dip.max(0.0)
    } else {
        12.0
    };
    let spec = liquid_glass_spec_for_density_tier(tier, theme, cartouche);
    let mut node = el.continuous_corners().radius(safe_r).liquid_glass(spec);

    // Apply `0.5 DIP` outer dark contour ring on non-arrowed floating surfaces (`cartouche.is_none()`).
    // Arrowed Popovers omit rectangular `box_shadow` so no horizontal seam crosses the arrow throat.
    let dspec = tier.spec(theme.dark);
    if cartouche.is_none() && dspec.outer_dark_ring_dip > 0.0 {
        let ring_a = if theme.reduce_transparency {
            if theme.dark { 0.68 } else { 0.32 }
        } else if theme.high_contrast {
            (dspec.outer_dark_ring_alpha * 1.65).min(0.72)
        } else {
            dspec.outer_dark_ring_alpha
        };
        node = node.box_shadow(Shadow {
            x: 0.0,
            y: 0.0,
            blur: 0.0,
            spread: dspec.outer_dark_ring_dip,
            color: Color::BLACK.alpha(ring_a),
            inset: false,
        });
    }
    node
}

/// Applies Tier 2 ([`OpticalDensityTier::FloatingMenuAndPopover`]) unified single-pass 12-way
/// Popover SDF (`sd_squircle` + rounded arrow + `smin_quad`) with Frame-0 locked `28.0 px` blur,
/// Dark/Light density tint, vibrancy saturation, `0.5 DIP` top inner highlight, and unified
/// exterior drop shadow evaluated from the exact same `d_popover` SDF (zero throat seam).
pub fn apply_popover_density_glass(
    el: El,
    radius_dip: f32,
    cartouche: CartoucheSpec,
    elevation: FloatingElevation,
    theme: &MacTheme,
) -> El {
    let safe_r = if radius_dip.is_finite() {
        radius_dip.max(0.0)
    } else {
        GlassTier::Popover.preset().default_radius
    };
    let mut spec = liquid_glass_spec_for_density_tier(
        OpticalDensityTier::FloatingMenuAndPopover,
        theme,
        Some(cartouche),
    );
    let sh = elevation.shadow_spec(theme.dark);
    spec.unified_drop_shadow = Some((sh.primary.offset_y_dip, sh.primary.figma_radius_dip));
    el.continuous_corners().radius(safe_r).liquid_glass(spec)
}

/// Builds a Frame-0 locked [`macos_optical::LiquidGlassSpec`] for Module 6's 3-state smoked frosted input
/// surfaces (`Rest` / `Hovered` / `Focused`) with `12.0 px` real backdrop blur (`frost_radius = 24.0`),
/// smoked Dark/Light tint + subtle sheen, and `1.0 DIP` top inner recessed shadow.
pub fn liquid_glass_spec_for_input(state: InputSurfaceState, theme: &MacTheme) -> LiquidGlassSpec {
    let ispec = input_surface_spec(state, theme.dark, theme.reduce_transparency, theme.high_contrast);
    let empty_fill = ([0.0; 4], macos_optical::FigmaBlendMode::Normal);

    if theme.reduce_transparency {
        return LiquidGlassSpec {
            corner_smoothing: 0.6,
            frost_radius: 0.0,
            refraction: 0.0,
            depth: 0.0,
            dispersion: 0.0,
            splay: 0.0,
            light_angle_deg: 0.0,
            light_intensity: 0.0,
            hollow_shadow: None,
            unified_drop_shadow: None,
            base_fills: [
                (ispec.fill_srgb, macos_optical::FigmaBlendMode::Normal),
                empty_fill,
                empty_fill,
            ],
            inner_shadows: [None, None],
            inside_stroke: Some((ispec.border_width_dip, 0.85, macos_optical::FigmaBlendMode::Normal)),
            cartouche: None,
            reduce_transparency: true,
            high_contrast: theme.high_contrast,
            dark_mode: theme.dark,
            lip_bezel: false,
            physical: None,
            directional_specular_rim: false,
        };
    }

    let frost_radius = if theme.backdrop_mode == GlassBackdropMode::ExternalHostBackdrop {
        0.0
    } else {
        ispec.frost_radius_pt
    };
    let recessed_top = InnerShadowSpec {
        offset_y: ispec.top_inner_shadow_dip,
        blur_radius: 1.5,
        spread: 0.0,
        color: [0.0, 0.0, 0.0, ispec.top_inner_shadow.a],
        blend: macos_optical::FigmaBlendMode::Normal,
    };
    let border_stroke = Some((
        ispec.border_width_dip,
        ispec.border_color.a,
        if theme.dark {
            macos_optical::FigmaBlendMode::LinearDodge
        } else {
            macos_optical::FigmaBlendMode::LinearBurn
        },
    ));

    LiquidGlassSpec {
        corner_smoothing: 0.6,
        frost_radius,
        refraction: 0.04,
        depth: 4.0,
        dispersion: 0.0,
        splay: 0.10,
        light_angle_deg: -45.0,
        light_intensity: 0.06,
        hollow_shadow: None,
        unified_drop_shadow: None,
        base_fills: [
            (ispec.fill_srgb, macos_optical::FigmaBlendMode::Normal),
            (ispec.sheen_srgb, macos_optical::FigmaBlendMode::Normal),
            empty_fill,
        ],
        inner_shadows: [Some(recessed_top), None],
        inside_stroke: border_stroke,
        cartouche: None,
        reduce_transparency: false,
        high_contrast: theme.high_contrast,
        dark_mode: theme.dark,
        lip_bezel: false,
        physical: None,
        directional_specular_rim: false,
    }
}

/// Applies Module 6's 3-state smoked frosted glass surface (`Rest` / `Hovered` / `Focused`) to a
/// text input container (`MacTextField`, `MacSearchField`, `MacTextArea`) with `12.0 px` real
/// backdrop blur, smoked fill + sheen, `1.0 DIP` top inner recessed shadow, and crisp state border.
pub fn apply_input_glass_surface(
    el: El,
    state: InputSurfaceState,
    radius_dip: f32,
    theme: &MacTheme,
) -> El {
    let safe_r = if radius_dip.is_finite() {
        radius_dip.max(0.0)
    } else {
        8.0
    };
    let ispec = input_surface_spec(state, theme.dark, theme.reduce_transparency, theme.high_contrast);
    let mut spec = liquid_glass_spec_for_input(state, theme);
    // Avoid double-stroking: let the explicit border / seamless Focus Ring draw the exact state
    // stroke (`1.0 DIP #007AFF@0.88` on Focused, subtle neutral hairline on Rest/Hovered).
    spec.inside_stroke = None;
    let node = el.continuous_corners().radius(safe_r).liquid_glass(spec);
    if state == InputSurfaceState::Focused {
        apply_input_focus_ring(node, true, false, safe_r, theme)
    } else {
        node.border(ispec.border_width_dip, ispec.border_color)
    }
}

/// Converts any official macOS 27 [`LiquidGlassPreset`] row (all 9 rows in
/// `WGSL_LIQUID_GLASS_SPEC.md` §2) into a GPU-ready [`macos_optical::LiquidGlassSpec`], honoring
/// `theme.dark`, `theme.accent`, `theme.backdrop_mode`, `theme.reduce_transparency`,
/// `theme.high_contrast`, optional Popover `cartouche`, and transient `presence ∈ [0.0..=1.0]`.
#[allow(clippy::too_many_lines)]
pub fn liquid_glass_spec_for_preset(
    preset: &LiquidGlassPreset,
    theme: &MacTheme,
    cartouche: Option<CartoucheSpec>,
    presence: f32,
) -> LiquidGlassSpec {
    let p = if presence.is_finite() {
        presence.clamp(0.0, 1.0)
    } else {
        1.0
    };

    let is_dock = std::ptr::eq(preset, DOCK_GLASS_PRESET)
        || (preset.tier == GlassTier::MediumLarge
            && (preset.frost_radius - 16.0).abs() < 0.01
            && (preset.light_intensity - 0.10).abs() < 0.01);

    // Upgrade text-bearing floating overlay tiers (`Menu`, `Popover`, `Notification`, `MediumLarge`
    // non-Dock) onto the 4-tier optical density ladder with Frame-0 locked full blur & tint.
    if !is_dock
        && matches!(
            preset.tier,
            GlassTier::Menu | GlassTier::Popover | GlassTier::Notification | GlassTier::MediumLarge
        )
    {
        return liquid_glass_spec_for_density_tier(
            OpticalDensityTier::from_glass_tier(preset.tier),
            theme,
            cartouche,
        );
    }

    if theme.reduce_transparency {
        let matte = reduce_transparency_matte_srgb(preset.tier, theme);
        let stroke_w = if theme.high_contrast { 1.5 } else { 1.0 };
        return LiquidGlassSpec {
            corner_smoothing: preset.corner_smoothing,
            frost_radius: 0.0,
            refraction: 0.0,
            depth: 0.0,
            dispersion: 0.0,
            splay: 0.0,
            light_angle_deg: 0.0,
            light_intensity: 0.0,
            hollow_shadow: None,
            unified_drop_shadow: None,
            base_fills: [
                (matte, macos_optical::FigmaBlendMode::Normal),
                ([0.0; 4], macos_optical::FigmaBlendMode::Normal),
                ([0.0; 4], macos_optical::FigmaBlendMode::Normal),
            ],
            inner_shadows: [None, None],
            inside_stroke: Some((stroke_w, 1.0, macos_optical::FigmaBlendMode::Normal)),
            cartouche,
            reduce_transparency: true,
            high_contrast: theme.high_contrast,
            dark_mode: theme.dark,
            lip_bezel: false,
            physical: None,
            directional_specular_rim: false,
        };
    }

    let phys_opt = physical_params_for_preset(preset, theme, false, None, [1.0, 1.0, 0.0, 0.0]);

    let raw_layers = if theme.dark {
        preset.dark_base_layers
    } else {
        preset.light_base_layers
    };
    let raw_shadows = if theme.dark {
        preset.dark_inner_shadows
    } else {
        preset.light_inner_shadows
    };

    // `SmallTinted` (`483:9264`/`9276`): preserve the underlying glass base in slot 0, then
    // insert `White Backing #FFF@0.94 NORMAL` (slot 1) + active system accent `LINEAR_BURN` (slot 2).
    let empty_fill = ([0.0; 4], macos_optical::FigmaBlendMode::Normal);
    let base_fills = if let Some((backing_rgb, backing_alpha)) = preset.tint_backing {
        let base0 = pack_base_fills(raw_layers, p)[0];
        let tint_mode = if theme.dark {
            preset
                .dark_tint_layer
                .map_or(FigmaBlendMode::LinearBurn, |l| l.blend)
        } else {
            preset
                .light_tint_layer
                .map_or(FigmaBlendMode::LinearBurn, |l| l.blend)
        };
        let accent_srgb = color_to_srgb4(theme.accent_color().alpha(p));
        [
            base0,
            (
                hex_to_srgb4(backing_rgb, backing_alpha * p),
                macos_optical::FigmaBlendMode::Normal,
            ),
            (accent_srgb, to_rune_blend(tint_mode)),
        ]
    } else if phys_opt.is_some() {
        match preset.tier {
            GlassTier::Menu | GlassTier::Notification if theme.dark => [
                (
                    [20.0 / 255.0, 22.0 / 255.0, 28.0 / 255.0, 0.28 * p],
                    macos_optical::FigmaBlendMode::Normal,
                ),
                empty_fill,
                empty_fill,
            ],
            GlassTier::Popover if theme.dark => [
                (
                    [20.0 / 255.0, 22.0 / 255.0, 28.0 / 255.0, 0.36 * p],
                    macos_optical::FigmaBlendMode::Normal,
                ),
                empty_fill,
                empty_fill,
            ],
            _ => [empty_fill; 3],
        }
    } else {
        pack_base_fills(raw_layers, p)
    };

    let hc_rim_boost = if theme.high_contrast { 1.35 } else { 1.0 };
    let inner_shadows = pack_inner_shadows(raw_shadows, p);

    // Resolve closed inside hairline contour matched to the exact superellipse / Cartouche SDF:
    // - `MagnifyLens`: verbatim `0.5px #CCC LINEAR_BURN` (`4348:11417`)
    // - `Menu`: verbatim `(0,0) sp=0.5 #262626/#404040 LINEAR_DODGE` (`4353:2523`/`2564`),
    //   calibrated against `liquid_glass.wgsl`'s `0.80` (Light) / `0.65` (Dark) stroke tone
    // - Other tiers: subtle `0.5px` `LINEAR_BURN` contour (boosted under `high_contrast`)
    let inside_stroke = if let Some((w, _rgb, a, mode)) = preset.inside_stroke {
        Some((w, (a * p).clamp(0.0, 1.0), to_rune_blend(mode)))
    } else if preset.tier == GlassTier::Menu {
        let exact_alpha = if theme.high_contrast {
            0.70
        } else if theme.dark {
            (0x40 as f32 / 255.0) / 0.65
        } else {
            (0x26 as f32 / 255.0) / 0.80
        };
        Some((0.5, (exact_alpha * p).clamp(0.0, 1.0), macos_optical::FigmaBlendMode::LinearDodge))
    } else if preset.tier == GlassTier::Popover {
        // Unified closed contour bezel strictly evaluated from `d_popover` (climbs the arrow neck,
        // wraps the 2.5pt rounded tip, and flows seamlessly onto the body edge with zero throat seam).
        if theme.dark {
            let a = if theme.high_contrast { 0.65 } else { 0.24 };
            Some((0.75, (a * p).clamp(0.0, 1.0), macos_optical::FigmaBlendMode::LinearDodge))
        } else {
            let a = if theme.high_contrast { 0.70 } else { 0.16 };
            Some((0.75, (a * p).clamp(0.0, 1.0), macos_optical::FigmaBlendMode::LinearBurn))
        }
    } else if preset.tier == GlassTier::MagnifyLens {
        // Colorless crystal lens bezel: whisper-thin luminous dodge in dark mode (zero black inner
        // ring over `#1E1E1E`!) and subtle `#CCC` hairline in light mode.
        if theme.dark {
            let a = if theme.high_contrast { 0.42 } else { 0.14 };
            Some((0.5, (a * p).clamp(0.0, 1.0), macos_optical::FigmaBlendMode::LinearDodge))
        } else {
            let a = if theme.high_contrast { 0.45 } else { 0.22 };
            Some((0.5, (a * p).clamp(0.0, 1.0), macos_optical::FigmaBlendMode::LinearBurn))
        }
    } else if preset.tier == GlassTier::SmallInactive {
        let a = if theme.high_contrast {
            0.72
        } else if theme.dark {
            0.18
        } else {
            0.22
        };
        Some((0.5, (a * p).clamp(0.0, 1.0), macos_optical::FigmaBlendMode::LinearBurn))
    } else {
        let a = if theme.high_contrast {
            0.85
        } else if theme.dark {
            0.32
        } else {
            0.22
        };
        Some((0.5, (a * p).clamp(0.0, 1.0), macos_optical::FigmaBlendMode::LinearBurn))
    };

    // Under `ExternalHostBackdrop` (transparent Win11 DirectComposition window), the OS already
    // supplies behind-window frosted blur; set `frost_radius = 0.0` so Rune skips its redundant
    // in-window 7-level blur pyramid while retaining SDF refraction, blend stack, and rims.
    let frost_radius = if !preset.has_glass_effect
        || theme.backdrop_mode == GlassBackdropMode::ExternalHostBackdrop
    {
        0.0
    } else if let Some((_, blur_dip)) = phys_opt {
        blur_dip * p
    } else {
        preset.frost_radius * p
    };

    let hollow_shadow = preset
        .hollow_shadow
        .map(|(off_y, blur_r, _op)| (off_y * p, blur_r));

    LiquidGlassSpec {
        corner_smoothing: preset.corner_smoothing,
        frost_radius,
        refraction: if preset.has_glass_effect {
            preset.refraction * p
        } else {
            0.0
        },
        depth: if preset.has_glass_effect {
            preset.depth * p
        } else {
            0.0
        },
        dispersion: if preset.has_glass_effect {
            preset.dispersion * p
        } else {
            0.0
        },
        splay: if preset.has_glass_effect {
            preset.splay
        } else {
            0.0
        },
        light_angle_deg: preset.light_angle_deg,
        light_intensity: if preset.has_glass_effect {
            (preset.light_intensity * hc_rim_boost * p).min(1.0)
        } else {
            0.0
        },
        hollow_shadow,
        unified_drop_shadow: None,
        base_fills,
        inner_shadows,
        inside_stroke,
        cartouche,
        reduce_transparency: false,
        high_contrast: theme.high_contrast,
        dark_mode: theme.dark,
        lip_bezel: false,
        physical: phys_opt.map(|(phys, _)| scale_physical_by_presence(phys, p)),
        directional_specular_rim: false,
    }
}

/// Builds a GPU-ready [`macos_optical::LiquidGlassSpec`] for any of the 8 [`GlassTier`] variants.
#[inline]
pub fn liquid_glass_spec_for_tier(
    tier: GlassTier,
    theme: &MacTheme,
    cartouche: Option<CartoucheSpec>,
    presence: f32,
) -> LiquidGlassSpec {
    liquid_glass_spec_for_preset(tier.preset(), theme, cartouche, presence)
}

/// Applies the 3 subtle `LINEAR_BURN`-calibrated contour shadows of `Small (Inactive)`
/// (`4363:8237..8250`: `sp=0.5` outer ring + `(±0.75, 0) r=0.25` lateral bevel contours).
fn apply_small_inactive_contours(el: El, theme: &MacTheme, presence: f32) -> El {
    if theme.reduce_transparency || presence <= 0.001 {
        return el;
    }
    let hc = if theme.high_contrast { 2.0 } else { 1.0 };
    let ring_a = ((if theme.dark { 0.18 } else { 0.09 }) * hc * presence).min(0.65);
    let side_a = ((if theme.dark { 0.12 } else { 0.06 }) * hc * presence).min(0.45);
    el.box_shadow(Shadow {
        x: 0.0,
        y: 0.0,
        blur: 0.0,
        spread: 0.5,
        color: Color::BLACK.alpha(ring_a),
        inset: false,
    })
    .box_shadow(Shadow {
        x: -0.75,
        y: 0.0,
        blur: 0.5,
        spread: 0.0,
        color: Color::BLACK.alpha(side_a),
        inset: false,
    })
    .box_shadow(Shadow {
        x: 0.75,
        y: 0.0,
        blur: 0.5,
        spread: 0.0,
        color: Color::BLACK.alpha(side_a),
        inset: false,
    })
}

fn apply_liquid_glass_inner(
    el: El,
    theme: &MacTheme,
    tier: GlassTier,
    radius_dip: Option<f32>,
    cartouche: Option<CartoucheSpec>,
    presence: f32,
) -> El {
    let p = if presence.is_finite() {
        presence.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let mut node = el.continuous_corners();
    if let Some(r) = radius_dip {
        let safe_r = if r.is_finite() {
            r.max(0.0)
        } else {
            tier.preset().default_radius
        };
        node = node.radius(safe_r);
    }
    if p <= 0.001 {
        return node;
    }

    let spec = liquid_glass_spec_for_tier(tier, theme, cartouche, p);
    node = node.liquid_glass(spec);
    if tier == GlassTier::SmallInactive {
        node = apply_small_inactive_contours(node, theme, p);
    }
    node
}

/// Applies macOS 27 WGSL Liquid Glass optics (`El::liquid_glass`) for any of the 8 [`GlassTier`]
/// variants (`Small`, `SmallTinted`, `SmallInactive`, `MediumLarge`, `Menu`, `Popover`,
/// `Notification`, `MagnifyLens`), honoring `backdrop_mode`, `reduce_transparency`, and
/// `high_contrast`.
///
/// Preserves any corner radius already configured on `el` so callers can pass component-specific
/// radii. For explicit radius, Popover `CartoucheSpec` `UNION` SDF, or transient `presence`,
/// use [`apply_liquid_glass_with_spec`].
#[inline]
pub fn apply_liquid_glass(el: El, tier: GlassTier, theme: &MacTheme) -> El {
    apply_liquid_glass_inner(el, theme, tier, None, None, 1.0)
}

/// Full-featured macOS 27 Liquid Glass compositor bridge supporting explicit `radius_dip`,
/// Popover 12-direction `Cartouche UNION` SDF (`cartouche`), and continuous transient `presence`
/// in `[0.0..=1.0]` (omitting the GPU pass cleanly when `presence <= 0.001`).
pub fn apply_liquid_glass_with_spec(
    el: El,
    theme: &MacTheme,
    tier: GlassTier,
    radius_dip: f32,
    cartouche: Option<CartoucheSpec>,
    presence: f32,
) -> El {
    apply_liquid_glass_inner(el, theme, tier, Some(radius_dip), cartouche, presence)
}

/// Applies macOS 27 Liquid Glass optics driven directly by [`OpticalComponentKind`]'s live
/// [`crate::optical::ComponentTuningSpec`] (including optional 2D jelly deformation `[sx, sy, shear, tilt]`).
#[allow(clippy::too_many_arguments)]
pub fn apply_liquid_glass_for_component(
    el: El,
    theme: &MacTheme,
    tier: GlassTier,
    component: OpticalComponentKind,
    radius_dip: f32,
    cartouche: Option<CartoucheSpec>,
    presence: f32,
    jelly_deform: [f32; 4],
) -> El {
    let p = if presence.is_finite() {
        presence.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let safe_r = if radius_dip.is_finite() {
        radius_dip.max(0.0)
    } else {
        tier.preset().default_radius
    };
    let mut node = el.continuous_corners().radius(safe_r);
    if p <= 0.001 {
        return node;
    }

    let mut spec = liquid_glass_spec_for_tier(tier, theme, cartouche, p);
    if !theme.reduce_transparency && tier.preset().has_glass_effect {
        let tuning = theme.resolve_component_tuning(component);
        let mut phys = scale_physical_by_presence(
            physical_params_for_component(component, theme, jelly_deform),
            p,
        );
        // Compensate Rune's `0.5 * spec.frost_radius` Kawase pyramid sigma halving so
        // `frost_blur_dip` maps 1:1 to physical DIP blur sigma.
        let blur_radius_pt = if theme.backdrop_mode == GlassBackdropMode::ExternalHostBackdrop {
            0.0
        } else {
            tuning.optical.frost_blur_dip * 2.0 * p
        };
        if matches!(
            component,
            OpticalComponentKind::TextField | OpticalComponentKind::SearchField
        ) {
            // Smoked frosted glass inputs (`>= 12px` blur, dark charcoal / light white tint
            // instead of white clear-lens glaze).
            let tint_a = tuning.optical.tint_alpha.clamp(0.0, 1.0);
            let tint_srgb = if theme.dark {
                [20.0 / 255.0, 22.0 / 255.0, 28.0 / 255.0, tint_a * p]
            } else {
                [1.0, 1.0, 1.0, tint_a.max(0.74) * p]
            };
            let sheen_srgb = if theme.dark {
                [1.0, 1.0, 1.0, 0.07 * p]
            } else {
                [0.0, 0.0, 0.0, 0.04 * p]
            };
            phys.tint_alpha = 0.0;
            spec.base_fills = [
                (tint_srgb, macos_optical::FigmaBlendMode::Normal),
                (sheen_srgb, macos_optical::FigmaBlendMode::Normal),
                ([0.0; 4], macos_optical::FigmaBlendMode::Normal),
            ];
            spec.frost_radius = blur_radius_pt;
            spec.physical = Some(phys);
        } else if component == OpticalComponentKind::Popover12Way {
            // Tier 2 Popover density locked at 100% Frame-0 blur & tint while honoring live lab tuning.
            let tint_a = tuning.optical.tint_alpha.clamp(0.0, 1.0);
            let tint_srgb = if theme.dark {
                [30.0 / 255.0, 30.0 / 255.0, 36.0 / 255.0, tint_a * p]
            } else {
                [246.0 / 255.0, 246.0 / 255.0, 249.0 / 255.0, tint_a.max(0.84) * p]
            };
            phys.tint_alpha = 0.0;
            spec.base_fills = if theme.dark {
                [
                    ([1.0, 0.0, 0.0, 0.25 * p], macos_optical::FigmaBlendMode::Saturation),
                    (tint_srgb, macos_optical::FigmaBlendMode::Normal),
                    ([0.0; 4], macos_optical::FigmaBlendMode::Normal),
                ]
            } else {
                [
                    (tint_srgb, macos_optical::FigmaBlendMode::Normal),
                    ([0.0; 4], macos_optical::FigmaBlendMode::Normal),
                    ([0.0; 4], macos_optical::FigmaBlendMode::Normal),
                ]
            };
            spec.frost_radius = blur_radius_pt;
            spec.physical = Some(phys);
        } else {
            spec.physical = Some(phys);
            spec.frost_radius = blur_radius_pt;
        }
    }
    node = node.liquid_glass(spec);
    if tier == GlassTier::SmallInactive {
        node = apply_small_inactive_contours(node, theme, p);
    }
    node
}

/// Applies macOS 27 `GlassTier::Popover` unified single-pass SDF (`sd_squircle` + rounded arrow +
/// `smin_quad`) together with an exterior ambient + contact drop shadow evaluated from the exact
/// same unified `d_popover` SDF — completely eliminating any rectangular `d_body` `box_shadow`
/// horizontal seam across the translucent arrow throat.
pub fn apply_popover_unified_glass(
    el: El,
    theme: &MacTheme,
    radius_dip: f32,
    cartouche: CartoucheSpec,
    elevation: FloatingElevation,
    presence: f32,
) -> El {
    let p = if presence.is_finite() {
        presence.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let safe_r = if radius_dip.is_finite() {
        radius_dip.max(0.0)
    } else {
        GlassTier::Popover.preset().default_radius
    };
    let node = el.continuous_corners().radius(safe_r);
    if p <= 0.001 {
        return node;
    }
    let mut spec = liquid_glass_spec_for_tier(GlassTier::Popover, theme, Some(cartouche), p);
    let sh = elevation.shadow_spec(theme.dark);
    spec.unified_drop_shadow = Some((sh.primary.offset_y_dip, sh.primary.figma_radius_dip));
    node.liquid_glass(spec)
}

/// Applies the official macOS 27 **Dock** Liquid Glass optical preset (`DOCK_GLASS_PRESET`,
/// `4355:11429` Light / `4355:11466` Dark):
/// - `frost = 16.0`, `refraction = 0.70`, `depth = 30.0`, `light_intensity = 0.10`,
///   `dispersion = 0.20`, `splay = 0.20`, `sm = 0.6`
/// - 3-layer base stack (`LUMINOSITY` + `LINEAR_BURN` + `LIGHTEN`)
/// - Dual crisp top/bottom specular bars `(0, ±2.5) r=1.5 sp=-2.5 #808080 LINEAR_DODGE`
/// - Dual soft inner wash bars `(0, ±16) r=16 sp=-16 #161616 LINEAR_DODGE` (suppressed under
///   `reduce_transparency`).
pub fn apply_liquid_glass_dock(el: El, theme: &MacTheme, radius_dip: f32) -> El {
    let safe_r = if radius_dip.is_finite() {
        radius_dip.max(0.0)
    } else {
        DOCK_GLASS_PRESET.default_radius
    };
    let spec = liquid_glass_spec_for_preset(DOCK_GLASS_PRESET, theme, None, 1.0);
    let mut node = el.continuous_corners().radius(safe_r).liquid_glass(spec);

    if !theme.reduce_transparency {
        // Soft top+bottom `#161616` (`22/255 ≈ 0.0863`) inner luminous wash (`(0, ±16) r=16 sp=-16`),
        // complementing the crisp `(0, ±2.5) r=1.5 sp=-2.5 #808080` specular bars in `spec`.
        let wash = Color::WHITE.alpha(0x16 as f32 / 255.0);
        node = node
            .box_shadow(Shadow {
                x: 0.0,
                y: -16.0,
                blur: 16.0,
                spread: -16.0,
                color: wash,
                inset: true,
            })
            .box_shadow(Shadow {
                x: 0.0,
                y: 16.0,
                blur: 16.0,
                spread: -16.0,
                color: wash,
                inset: true,
            });
    }
    node
}

/// Applies the official macOS 27 transient **MagnifyLens** refractive droplet (`4348:11417`,
/// `4350:10342`, `4352:10356`) used on pressed Switches, Sliders, and Segmented thumbs:
/// - `frost_radius = 0.0`, `refraction = 0.90`, `depth = 4.0`, `dispersion = 0.0`, `splay = 0.20`
/// - Crystal-clear `#FFFFFF@0.09` droplet tint
/// - Dual `0.75 DIP` specular rims `(0, ±3.0) r=0.5 sp=-2.25 #282828 LINEAR_DODGE`
/// - `0.5px #CCCCCC LINEAR_BURN` inside contour stroke
/// - Optional Layer 1 hollow 1px-stroke Gaussian shadow `(0, 7.0) r=6.0` outside the lens
/// - Smoothly interpolates by `presence ∈ [0.0..=1.0]` (no-op when `presence <= 0.001`), and
///   collapses to a `>= 0.96` opaque matte knob under `theme.reduce_transparency`.
pub fn apply_magnify_lens(
    el: El,
    theme: &MacTheme,
    radius_dip: f32,
    presence: f32,
    hollow_shadow: bool,
) -> El {
    apply_magnify_lens_profile(el, theme, radius_dip, presence, hollow_shadow, false)
}

/// Applies the official macOS 27 transient **MagnifyLens** refractive droplet with selectable
/// optical heightfield profile:
/// - `lip_bezel = false`: **Convex Squircle** (`MacSlider`, `MacSegmentedControl` Press & Scrub)
///   producing outward fisheye trumpet track flare & vertical water-drop tick stretching.
/// - `lip_bezel = true`: **Lip Bezel** (`MacSwitch` pressed droplet) producing outer bevel
///   magnification with a subtle inner liquid surface-tension contraction ring.
pub fn apply_magnify_lens_profile(
    el: El,
    theme: &MacTheme,
    radius_dip: f32,
    presence: f32,
    hollow_shadow: bool,
    lip_bezel: bool,
) -> El {
    let component = if lip_bezel {
        OpticalComponentKind::Switch
    } else {
        OpticalComponentKind::Slider
    };
    apply_magnify_lens_for_component(
        el,
        theme,
        component,
        radius_dip,
        presence,
        hollow_shadow,
        [1.0, 1.0, 0.0, 0.0],
    )
}

/// Applies the transient **MagnifyLens** refractive droplet driven directly by [`OpticalComponentKind`]'s
/// live [`crate::optical::ComponentTuningSpec`] and optional 2D jelly deformation `[sx, sy, shear, tilt]`.
pub fn apply_magnify_lens_for_component(
    el: El,
    theme: &MacTheme,
    component: OpticalComponentKind,
    radius_dip: f32,
    presence: f32,
    hollow_shadow: bool,
    jelly_deform: [f32; 4],
) -> El {
    let p = if presence.is_finite() {
        presence.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let safe_r = if radius_dip.is_finite() {
        radius_dip.max(0.0)
    } else {
        GlassTier::MagnifyLens.preset().default_radius
    };
    let node = el.continuous_corners().radius(safe_r);
    if p <= 0.001 {
        return node;
    }

    let mut spec = liquid_glass_spec_for_tier(GlassTier::MagnifyLens, theme, None, p);
    if !theme.reduce_transparency {
        let tuning = theme.resolve_component_tuning(component);
        spec.lip_bezel = tuning.optical.profile == SurfaceProfile::Lip;
        spec.dispersion = tuning.optical.dispersion * p;
        spec.frost_radius = if theme.backdrop_mode == GlassBackdropMode::ExternalHostBackdrop {
            0.0
        } else {
            tuning.optical.frost_blur_dip * p
        };
        spec.physical = Some(scale_physical_by_presence(
            physical_params_for_component(component, theme, jelly_deform),
            p,
        ));
        spec.base_fills = [([0.0; 4], macos_optical::FigmaBlendMode::Normal); 3];
    }
    if !hollow_shadow {
        spec.hollow_shadow = None;
    }
    let node = node.liquid_glass(spec);
    if p < 0.9999 {
        node.opacity(p)
    } else {
        node
    }
}

// ---------------------------------------------------------------------------
// 10-Tier `Materials` (`5 Thicknesses × Light/Dark`, Zero-Border Rule & `Ultrathick`)
// ---------------------------------------------------------------------------

/// Returns the official RGBA fill for one of the 10 macOS 27 `Materials` tiers
/// (`5 thicknesses × Light/Dark`), or a high-contrast `>= 0.95` solid fallback when
/// `reduce_transparency` is enabled.
pub fn material_fill(thickness: MaterialThickness, dark: bool, reduce_transparency: bool) -> Color {
    if reduce_transparency {
        return match (thickness, dark) {
            (MaterialThickness::UltraThick, true) => srgb_rgba(24, 25, 30, 0.98),
            (MaterialThickness::Thick, true) => srgb_rgba(28, 30, 36, 0.97),
            (MaterialThickness::Medium, true) => srgb_rgba(32, 34, 42, 0.96),
            (MaterialThickness::Thin, true) => srgb_rgba(38, 40, 48, 0.95),
            (MaterialThickness::UltraThin, true) => srgb_rgba(44, 46, 54, 0.95),
            (MaterialThickness::UltraThick, false) => srgb_rgba(238, 239, 243, 0.99),
            (MaterialThickness::Thick, false) => srgb_rgba(244, 245, 248, 0.98),
            (MaterialThickness::Medium, false) => srgb_rgba(248, 249, 252, 0.97),
            (MaterialThickness::Thin, false) => srgb_rgba(250, 251, 253, 0.96),
            (MaterialThickness::UltraThin, false) => srgb_rgba(252, 253, 255, 0.95),
        };
    }

    match (thickness, dark) {
        (MaterialThickness::UltraThick, false) => material_light_ultra_thick(),
        (MaterialThickness::Thick, false) => material_light_thick(),
        (MaterialThickness::Medium, false) => material_light_medium(),
        (MaterialThickness::Thin, false) => material_light_thin(),
        (MaterialThickness::UltraThin, false) => material_light_ultra_thin(),
        (MaterialThickness::UltraThick, true) => material_dark_ultra_thick(),
        (MaterialThickness::Thick, true) => material_dark_thick(),
        (MaterialThickness::Medium, true) => material_dark_medium(),
        (MaterialThickness::Thin, true) => material_dark_thin(),
        (MaterialThickness::UltraThin, true) => material_dark_ultra_thin(),
    }
}

/// Applies one of the 10 official macOS 27 `Materials` (`BACKGROUND_BLUR r=60 -> sigma=30.0`,
/// official zero-border rule in normal mode, dual-layer `#333333@1.0 LINEAR_DODGE` +
/// `#ECECEC@0.88 NORMAL` for Light `UltraThick`), honoring `backdrop_mode`, `reduce_transparency`,
/// and `high_contrast`.
///
/// Preserves any radius already configured on `el`; use [`apply_material_with_radius`] to set a
/// radius in the same call.
pub fn apply_material(el: El, thickness: MaterialThickness, theme: &MacTheme) -> El {
    let fill = material_fill(thickness, theme.dark, theme.reduce_transparency);
    let mut node = el.continuous_corners().fill(fill);

    if !theme.reduce_transparency && theme.backdrop_mode == GlassBackdropMode::InWindowBlur {
        node = node.backdrop_blur(MATERIAL_BLUR_SIGMA_DIP);
        // Official Light `Materials/Ultrathick` (`4331:12156`): run the `#333333@1.0 LINEAR_DODGE`
        // brightening pass on top of the `r=60` blur pyramid right beneath `#ECECEC@0.88 NORMAL`.
        if !theme.dark && thickness == MaterialThickness::UltraThick {
            node = node.vibrant_blend(
                material_light_ultra_thick_base(),
                macos_optical::FigmaBlendMode::LinearDodge,
            );
        }
    }

    // Official 10-tier `Materials` have zero strokes (`strokes = []`) in normal mode; add a crisp
    // hairline border ONLY under `reduce_transparency` or `high_contrast` accessibility modes.
    if theme.reduce_transparency || theme.high_contrast {
        let hairline = theme.hairline_dip();
        let border = if theme.dark {
            Color::WHITE.alpha(if theme.high_contrast { 0.36 } else { 0.20 })
        } else {
            srgb_rgba(0, 0, 0, if theme.high_contrast { 0.30 } else { 0.16 })
        };
        node = node.border(hairline, border);
    }
    node
}

/// Convenience variant of [`apply_material`] setting an explicit continuous corner `radius_dip`.
#[inline]
pub fn apply_material_with_radius(
    el: El,
    theme: &MacTheme,
    thickness: MaterialThickness,
    radius_dip: f32,
) -> El {
    let safe_r = if radius_dip.is_finite() {
        radius_dip.max(0.0)
    } else {
        0.0
    };
    apply_material(el.radius(safe_r), thickness, theme)
}

// ---------------------------------------------------------------------------
// Progressive Blur (`Scroll Edge Effect - Soft`, `Sidebars/BG`) & `VibrantBlend`
// ---------------------------------------------------------------------------

/// Applies official macOS 27 `Scroll Edge Effect - Soft` (`4363:18554`): linear progressive
/// backdrop blur (`start_sigma = 0.0 -> end_sigma = 5.0`, Figma `r = 0 -> 10`) paired with the
/// `r = 100` `SCREEN` glow layer (`screen_alpha = 0.90`).
///
/// - `from_top == true`: blurs progressively toward the top edge (`y = 1.0 -> 0.0`, sticky header).
/// - `from_top == false`: blurs progressively toward the bottom edge (`y = 0.0 -> 1.0`, sticky footer).
/// - Under `theme.reduce_transparency`: short-circuits to a `>= 0.96` opaque matte edge fade with
///   zero GPU blur passes.
pub fn apply_scroll_edge_soft(el: El, theme: &MacTheme, from_top: bool) -> El {
    let (axis_start_frac, axis_end_frac) = if from_top {
        ([0.5, 1.0], [0.5, 0.0])
    } else {
        ([0.5, 0.0], [0.5, 1.0])
    };
    // `ProgressiveBlurSpec::to_uniform` infers dark matte polarity from `sidebar_lum_tint < 0.45`.
    let dark_hint = if theme.dark {
        Some([0.15, 0.15, 0.17])
    } else {
        None
    };

    el.progressive_blur(ProgressiveBlurSpec {
        axis_start_frac,
        axis_end_frac,
        start_sigma: 0.0,
        end_sigma: 5.0,
        screen_alpha: 0.90,
        sidebar_lum_tint: dark_hint,
        sidebar_sat_tint: None,
        mode: ProgressiveBlurMode::ScrollEdgeSoft,
        reduce_transparency: theme.reduce_transparency,
    })
}

/// Applies official macOS 27 `Sidebars/BG` (`4362:1751`) dual-blur material (`r=80 / sigma=40` +
/// `r=120 / sigma=60`) composited with `Sidebar - BG - Active` (`LUMINOSITY`) and `#808080`
/// (`SATURATION`), with full `Reduce Transparency` opaque matte fallback.
#[inline]
pub fn apply_sidebar_material(el: El, theme: &MacTheme, radius_dip: f32) -> El {
    apply_sidebar_material_state(el, theme, radius_dip, true)
}

/// State-aware variant of [`apply_sidebar_material`] distinguishing Active (`#DAE6F2` / `#141517`)
/// vs Inactive (`#EDF4FA` / `#131414`) window chrome.
pub fn apply_sidebar_material_state(
    el: El,
    theme: &MacTheme,
    radius_dip: f32,
    window_active: bool,
) -> El {
    let safe_r = if radius_dip.is_finite() {
        radius_dip.max(0.0)
    } else {
        0.0
    };
    let pal = theme.palette();
    let sidebar_tint = if window_active {
        pal.sidebar_bg_active
    } else {
        pal.sidebar_bg_inactive
    };

    let mut node = el.continuous_corners().radius(safe_r);
    if !theme.reduce_transparency && theme.backdrop_mode == GlassBackdropMode::ExternalHostBackdrop
    {
        // On transparent Win11 DComp windows where behind-window blur is provided externally,
        // avoid a redundant in-window `sigma=60` blur pyramid and composite the calibrated tint.
        let alpha = if theme.dark { 0.74 } else { 0.80 };
        node = node.fill(sidebar_tint.alpha(alpha));
    } else {
        let sat = 0x80 as f32 / 255.0;
        node = node.progressive_blur(ProgressiveBlurSpec {
            axis_start_frac: [0.5, 0.0],
            axis_end_frac: [0.5, 1.0],
            start_sigma: 40.0,
            end_sigma: 60.0,
            screen_alpha: 1.0,
            sidebar_lum_tint: Some(color_to_srgb3(sidebar_tint)),
            sidebar_sat_tint: Some([sat, sat, sat]),
            mode: ProgressiveBlurMode::SidebarDualBlur,
            reduce_transparency: theme.reduce_transparency,
        });
    }

    if theme.reduce_transparency || theme.high_contrast {
        let hairline = theme.hairline_dip();
        let border = if theme.dark {
            Color::WHITE.alpha(if theme.high_contrast { 0.34 } else { 0.18 })
        } else {
            srgb_rgba(0, 0, 0, if theme.high_contrast { 0.28 } else { 0.14 })
        };
        node = node.border(hairline, border);
    }
    node
}

/// Applies Rune's crisp rounded-rect W3C/Figma sRGB backdrop blend (`El::vibrant_blend` /
/// `MARK_VIBRANT_BLEND`) for Vibrant fills, Over-Glass tints, and `LINEAR_BURN` / `LINEAR_DODGE` /
/// `SATURATION` overlays.
///
/// Under `theme.reduce_transparency`, skips GPU backdrop sampling completely and falls back to
/// an opaque matte fill (`>= 0.95` alpha) pre-blended in sRGB over `theme.window_bg()`.
pub fn apply_vibrant_blend(el: El, theme: &MacTheme, color: Color, blend: FigmaBlendMode) -> El {
    if color.a <= 0.0 {
        return el;
    }
    if theme.reduce_transparency {
        let matte = blend_srgb_over(theme.window_bg(), color, blend).alpha(color.a.max(0.95));
        return el.fill(matte);
    }
    if blend == FigmaBlendMode::Normal {
        return el.fill(color);
    }
    el.vibrant_blend(color, to_rune_blend(blend))
}

// ---------------------------------------------------------------------------
// Multi-Tier Optical Elevation Shadows & Soft-Clip Shadow Wrappers
// ---------------------------------------------------------------------------

/// Complete semantic elevation ladder including all 6 [`FloatingElevation`] tiers plus `Hud` and
/// `Subtle` for compact floating indicators, tooltips, and control knobs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum ShadowElevation {
    /// Active macOS 27 Window / Sheet / Save Dialog (`dy=18, r=54, a=0.57/0.30` + `r=1 a=0.80`).
    WindowActive,
    /// Inactive macOS 27 Window (`dy=7, r=21, a=0.35/0.20` + `r=1 a=0.80`).
    WindowInactive,
    /// Opaque `Utility Panel` (`dy=5, r=20, a=0.30`).
    UtilityPanel,
    /// Official macOS 27 `Menu` / `Popover` / `Notification` deep ambient shadow (`dy=8, r=48`).
    MenuPopover,
    /// Larger compact shell panels (`dy=9, sigma=12.5, a=0.28` + micro-contact).
    Panel,
    /// Compact shell popovers (`dy=7, sigma=10.5, a=0.24` + micro-contact).
    #[default]
    Popover,
    /// Floating HUD / Volume / Toast pill (`dy=6, r=24, a=0.32/0.20` + contact `dy=1.5, r=4`).
    Hud,
    /// Subtle control / tooltip / resting knob drop shadow (`dy=1.5, r=5, a=0.18/0.10` + `r=1`).
    Subtle,
}

impl From<FloatingElevation> for ShadowElevation {
    #[inline]
    fn from(e: FloatingElevation) -> Self {
        match e {
            FloatingElevation::WindowActive => Self::WindowActive,
            FloatingElevation::WindowInactive => Self::WindowInactive,
            FloatingElevation::UtilityPanel => Self::UtilityPanel,
            FloatingElevation::MenuPopover => Self::MenuPopover,
            FloatingElevation::Panel => Self::Panel,
            FloatingElevation::Popover => Self::Popover,
        }
    }
}

impl ShadowElevation {
    /// Resolves exact primary + optional secondary shadow layers and recommended headroom margin.
    #[inline]
    pub const fn shadow_spec(self, dark: bool) -> ElevationShadowSpec {
        match self {
            Self::WindowActive => FloatingElevation::WindowActive.shadow_spec(dark),
            Self::WindowInactive => FloatingElevation::WindowInactive.shadow_spec(dark),
            Self::UtilityPanel => FloatingElevation::UtilityPanel.shadow_spec(dark),
            Self::MenuPopover => FloatingElevation::MenuPopover.shadow_spec(dark),
            Self::Panel => FloatingElevation::Panel.shadow_spec(dark),
            Self::Popover => FloatingElevation::Popover.shadow_spec(dark),
            Self::Hud => ElevationShadowSpec {
                primary: ShadowLayerSpec::new(6.0, 24.0, 12.0, if dark { 0.32 } else { 0.20 }),
                secondary: Some(ShadowLayerSpec::new(
                    1.5,
                    4.0,
                    2.0,
                    if dark { 0.14 } else { 0.09 },
                )),
                recommended_margin_dip: POPOVER_SHADOW_MARGIN_DIP,
            },
            Self::Subtle => ElevationShadowSpec {
                primary: ShadowLayerSpec::new(1.5, 5.0, 2.5, if dark { 0.18 } else { 0.10 }),
                secondary: Some(ShadowLayerSpec::new(
                    0.5,
                    1.0,
                    0.5,
                    if dark { 0.10 } else { 0.06 },
                )),
                recommended_margin_dip: 12.0,
            },
        }
    }
}

fn apply_shadow_spec(el: El, spec: ElevationShadowSpec) -> El {
    let mut node = el.box_shadow(Shadow::core_animation(
        0.0,
        spec.primary.offset_y_dip,
        spec.primary.blur_sigma_dip,
        Color::BLACK.alpha(spec.primary.alpha),
    ));
    if let Some(sec) = spec.secondary {
        node = node.box_shadow(Shadow::core_animation(
            0.0,
            sec.offset_y_dip,
            sec.blur_sigma_dip,
            Color::BLACK.alpha(sec.alpha),
        ));
    }
    node
}

/// Applies calibrated one- or two-layer downward optical shadows (`Ambient + Contact/Contour`)
/// matched to [`FloatingElevation`] (`WindowActive`, `WindowInactive`, `UtilityPanel`,
/// `MenuPopover`, `Panel`, `Popover`) and theme polarity.
///
/// Never applies `.clip_rounded(...)` to the shadowed element (shadow + clip rule).
#[inline]
pub fn apply_elevation_shadow(el: El, elevation: FloatingElevation, dark: bool) -> El {
    apply_shadow_spec(el, elevation.shadow_spec(dark))
}

/// Applies calibrated elevation shadows for any of the 8 [`ShadowElevation`] levels
/// (`WindowActive`, `WindowInactive`, `UtilityPanel`, `MenuPopover`, `Panel`, `Popover`,
/// `Hud`, `Subtle`), reading polarity from `theme.dark`.
#[inline]
pub fn apply_elevation_shadow_level(el: El, theme: &MacTheme, level: ShadowElevation) -> El {
    apply_shadow_spec(el, level.shadow_spec(theme.dark))
}

/// Applies calibrated floating HUD / toast shadows (`dy=6, r=24` + micro-contact).
#[inline]
pub fn apply_hud_shadow(el: El, dark: bool) -> El {
    apply_shadow_spec(el, ShadowElevation::Hud.shadow_spec(dark))
}

/// Applies subtle control / tooltip / knob shadows (`dy=1.5, r=5` + hairline contact).
#[inline]
pub fn apply_subtle_shadow(el: El, dark: bool) -> El {
    apply_shadow_spec(el, ShadowElevation::Subtle.shadow_spec(dark))
}

/// Wraps a floating `card` inside a transparent `margin`-padded soft-clip container so elevation
/// shadows decay cleanly to `< 1 LSB` before clipping and keep the outermost `1px` border strictly
/// `Alpha == 0`.
pub fn shadow_wrapper(margin: f32, card: El) -> El {
    if !margin.is_finite() || margin <= 0.0 {
        return card;
    }
    let outer_pad = 1.0_f32.min(margin);
    let inner_pad = (margin - outer_pad).max(0.0);
    let (fade_edge, fade_bottom) = if margin >= 60.0 {
        (16.0_f32.min(inner_pad * 0.5), 18.0_f32.min(inner_pad * 0.5))
    } else {
        (
            SOFT_CLIP_EDGE.min(inner_pad * 0.5),
            SOFT_CLIP_BOTTOM.min(inner_pad * 0.5),
        )
    };
    let soft_clip = el()
        .transition(Transition::none())
        .motion(Spring::NONE)
        .clip_fade(fade_edge, fade_edge, fade_edge, fade_bottom)
        .padding(inner_pad)
        .child(card);
    el().transition(Transition::none())
        .motion(Spring::NONE)
        .padding(outer_pad)
        .child(soft_clip)
}

/// Wraps `card` with the standard [`POPOVER_SHADOW_MARGIN_DIP`] (`36.0 DIP`) shadow headroom.
#[inline]
pub fn shadow_wrapper_default(card: El) -> El {
    shadow_wrapper(POPOVER_SHADOW_MARGIN_DIP, card)
}

/// Wraps `card` with the extended [`WINDOW_SHADOW_MARGIN_DIP`] (`72.0 DIP`) headroom required by
/// `WindowActive` (`r=54`) and `MenuPopover` (`r=48`) deep shadows.
#[inline]
pub fn shadow_wrapper_window(card: El) -> El {
    shadow_wrapper(WINDOW_SHADOW_MARGIN_DIP, card)
}

/// Wraps `card` using the exact `recommended_margin_dip` of `elevation` (`36.0` or `72.0 DIP`).
#[inline]
pub fn shadow_wrapper_for_elevation(elevation: FloatingElevation, card: El) -> El {
    shadow_wrapper(elevation.shadow_spec(true).recommended_margin_dip, card)
}

// ---------------------------------------------------------------------------
// Bento Cards, `_Control BG`, and `Scroll Edge Effect - Hard`
// ---------------------------------------------------------------------------

/// Styles an inner Bento module card with luminous non-muddy fill (no double `backdrop_blur`!)
/// and a closed top-lit gradient border (`0.18 -> 0.05` resting / `0.26 -> 0.09` active in dark
/// mode, shifting to solid layered contrast under `reduce_transparency`).
pub fn apply_bento_card(el: El, active: bool, theme: &MacTheme) -> El {
    let (fill_top, fill_bot) = if theme.reduce_transparency {
        if theme.dark {
            if active {
                (srgb_rgba(58, 62, 76, 0.98), srgb_rgba(48, 52, 66, 0.98))
            } else {
                (srgb_rgba(44, 46, 56, 0.96), srgb_rgba(38, 40, 50, 0.96))
            }
        } else if active {
            (srgb_rgba(224, 230, 242, 0.98), srgb_rgba(214, 220, 234, 0.98))
        } else {
            (srgb_rgba(238, 240, 246, 0.98), srgb_rgba(230, 233, 240, 0.98))
        }
    } else if theme.dark {
        if active {
            (Color::WHITE.alpha(0.155), Color::WHITE.alpha(0.095))
        } else {
            (Color::WHITE.alpha(0.095), Color::WHITE.alpha(0.055))
        }
    } else if active {
        (Color::WHITE.alpha(0.76), srgb_rgba(236, 240, 248, 0.56))
    } else {
        (Color::WHITE.alpha(0.58), srgb_rgba(238, 241, 248, 0.40))
    };

    let (border_top, border_bottom) = if theme.reduce_transparency || theme.high_contrast {
        if theme.dark {
            let a_top = if active { 0.36 } else { 0.28 };
            let a_bot = if active { 0.20 } else { 0.14 };
            (Color::WHITE.alpha(a_top), Color::WHITE.alpha(a_bot))
        } else {
            let a_top = if active { 0.28 } else { 0.22 };
            let a_bot = if active { 0.32 } else { 0.26 };
            (srgb_rgba(0, 0, 0, a_top), srgb_rgba(0, 0, 0, a_bot))
        }
    } else if theme.dark {
        let a_top = if active { 0.26 } else { 0.18 };
        let a_bot = if active { 0.09 } else { 0.05 };
        (Color::WHITE.alpha(a_top), Color::WHITE.alpha(a_bot))
    } else {
        let a_top = if active { 0.72 } else { 0.58 };
        let a_bot = if active { 0.14 } else { 0.10 };
        (Color::WHITE.alpha(a_top), srgb_rgba(0, 0, 0, a_bot))
    };

    el.continuous_corners()
        .gradient(fill_top, fill_bot)
        .border_gradient(theme.hairline_dip(), border_top, border_bottom)
}

/// Applies the official `_Control BG/*` surface styling (`Bordered`, `Prominent`, `Destructive`,
/// `ProminentDestructive`, `Tinted`, `Toggle`, `Controls`) for `state`, `on`, and `window_active`.
pub fn apply_control_bg(
    el: El,
    role: ControlBgRole,
    state: ControlState,
    on: bool,
    window_active: bool,
    theme: &MacTheme,
) -> El {
    let spec = theme.control_bg(role, state, on, window_active);
    let mut node = el.continuous_corners().fill(spec.fill);

    if state == ControlState::Focus {
        // Directly replace resting grey-white border with `1.0 DIP #007AFF@0.88` + single seamless
        // outer `0..+3.0 DIP` Focus Ring (never stack resting grey border beneath focus stroke).
        node = apply_focus_ring_state(node, true, None, theme);
    } else if spec.border.a > 0.0 {
        node = node.border(theme.hairline_dip(), spec.border);
    }

    if state == ControlState::Rest {
        if spec.hover_overlay.a > 0.0 {
            node = node.hover(over_color(spec.hover_overlay, Color::TRANSPARENT));
        }
        if spec.press_overlay.a > 0.0 {
            node = node.press(spec.press_overlay);
        }
    }

    if spec.layer_opacity < 0.999 {
        node = node.layer_opacity(spec.layer_opacity);
    }

    node
}

/// Applies macOS 27 `Scroll Edge Effect - Hard` (`blur = 6.0`, Light `#FFFFFF@0.85 + 1px #000@0.05`,
/// Dark `#1F1F1F@0.55 + 1px #FFF@0.10`) to a sticky header (`top_edge = true`) or sticky footer
/// (`top_edge = false`).
pub fn apply_scroll_edge_hard(el: El, top_edge: bool, theme: &MacTheme) -> El {
    let fill = if theme.reduce_transparency {
        if theme.dark {
            srgb_rgba(31, 31, 35, 0.97)
        } else {
            srgb_rgba(255, 255, 255, 0.98)
        }
    } else if theme.dark {
        srgb_rgba(31, 31, 31, 0.55)
    } else {
        srgb_rgba(255, 255, 255, 0.85)
    };

    let hairline = theme.hairline_dip();
    let divider_alpha = if theme.high_contrast {
        0.28
    } else if theme.dark {
        0.10
    } else {
        0.05
    };
    let divider = if theme.dark {
        Color::WHITE.alpha(divider_alpha)
    } else {
        Color::BLACK.alpha(divider_alpha)
    };
    let sides = if top_edge {
        [0.0, 0.0, hairline, 0.0]
    } else {
        [hairline, 0.0, 0.0, 0.0]
    };

    let mut node = el.fill(fill).border_sides(sides, divider);
    if !theme.reduce_transparency && theme.backdrop_mode == GlassBackdropMode::InWindowBlur {
        node = node.backdrop_blur(SCROLL_EDGE_HARD_BLUR_SIGMA_DIP);
    }
    node
}

// ---------------------------------------------------------------------------
// Native Single-Layer Seamless Focus Rings (`1.0 DIP #007AFF@0.88` + `0..+3.0 DIP` Halo)
// ---------------------------------------------------------------------------

/// Focused control stroke width (`1.0 DIP`), directly replacing the resting grey-white border so
/// no inner neutral stroke bleeds through when focused.
pub const FOCUS_BORDER_WIDTH_DIP: f32 = 1.0;

/// Focused control stroke opacity (`0.88` on `#007AFF`; elevated to `1.0` under `high_contrast`).
pub const FOCUS_BORDER_ALPHA: f32 = 0.88;

/// Outer single-layer Focus Ring halo spread (`3.0 DIP`), expanding seamlessly from the control's
/// exact outer boundary `d = 0.0 DIP` to `d = +3.0 DIP` with concentric radius `r_ring = r_box + 3.0`.
pub const FOCUS_RING_OUTER_SPREAD_DIP: f32 = 3.0;

/// Outer Focus Ring offset from the control border box (`0.0 DIP` = zero gap, zero inner moat).
pub const FOCUS_RING_OFFSET_DIP: f32 = 0.0;

/// Focused border base RGB (`#007AFF`).
pub const FOCUS_BORDER_BLUE_RGB: (u8, u8, u8) = (0x00, 0x7A, 0xFF);

/// Dark Mode outer Focus Ring halo RGBA (`rgba(10, 132, 255, 0.42)`).
pub const FOCUS_RING_HALO_DARK_RGBA: (u8, u8, u8, f32) = (10, 132, 255, 0.42);

/// Light Mode outer Focus Ring halo RGBA (`rgba(0, 122, 255, 0.36)`).
pub const FOCUS_RING_HALO_LIGHT_RGBA: (u8, u8, u8, f32) = (0, 122, 255, 0.36);

/// Computes the exact concentric outer corner radius (`r_ring = r_box + 3.0 DIP`) for a single-layer
/// Focus Ring flush against a box with corner radius `box_radius_dip`.
#[inline]
pub fn focus_ring_outer_radius_dip(box_radius_dip: f32) -> f32 {
    if box_radius_dip.is_finite() && box_radius_dip > 0.0 {
        box_radius_dip + FOCUS_RING_OUTER_SPREAD_DIP
    } else {
        0.0
    }
}

/// Resolves the `1.0 DIP` focused control stroke color that directly replaces the resting
/// grey-white border (`#007AFF @ 0.88` for default Blue, or Red `@ 0.88` when `invalid`; boosted
/// to `1.0` opacity under `high_contrast`).
#[inline]
pub fn focus_border_color(theme: &MacTheme, invalid: bool) -> Color {
    let alpha = if theme.high_contrast {
        1.0
    } else {
        FOCUS_BORDER_ALPHA
    };
    if invalid {
        MacAccent::Red
            .color(theme.dark, theme.high_contrast)
            .alpha(alpha)
    } else if theme.accent == MacAccent::Blue && !theme.high_contrast {
        srgb_rgba(
            FOCUS_BORDER_BLUE_RGB.0,
            FOCUS_BORDER_BLUE_RGB.1,
            FOCUS_BORDER_BLUE_RGB.2,
            alpha,
        )
    } else {
        theme.accent_color().alpha(alpha)
    }
}

/// Resolves the single-layer continuous outer Focus Ring halo color extending `d = 0.0..+3.0 DIP`:
/// - Dark Mode (default Blue): `rgba(10, 132, 255, 0.42)`
/// - Light Mode (default Blue): `rgba(0, 122, 255, 0.36)`
/// - Invalid fields: matching system Red at `0.42` (Dark) / `0.36` (Light)
/// - Increased Contrast (`high_contrast`): boosted to `0.78` (Dark) / `0.72` (Light)
#[inline]
pub fn focus_ring_halo_color(theme: &MacTheme, invalid: bool) -> Color {
    let base_alpha = if theme.high_contrast {
        if theme.dark { 0.78 } else { 0.72 }
    } else if theme.dark {
        FOCUS_RING_HALO_DARK_RGBA.3
    } else {
        FOCUS_RING_HALO_LIGHT_RGBA.3
    };
    if invalid {
        MacAccent::Red
            .color(theme.dark, theme.high_contrast)
            .alpha(base_alpha)
    } else if theme.accent == MacAccent::Blue && !theme.high_contrast {
        if theme.dark {
            srgb_rgba(
                FOCUS_RING_HALO_DARK_RGBA.0,
                FOCUS_RING_HALO_DARK_RGBA.1,
                FOCUS_RING_HALO_DARK_RGBA.2,
                FOCUS_RING_HALO_DARK_RGBA.3,
            )
        } else {
            srgb_rgba(
                FOCUS_RING_HALO_LIGHT_RGBA.0,
                FOCUS_RING_HALO_LIGHT_RGBA.1,
                FOCUS_RING_HALO_LIGHT_RGBA.2,
                FOCUS_RING_HALO_LIGHT_RGBA.3,
            )
        }
    } else {
        theme.accent_color().alpha(base_alpha)
    }
}

/// Applies the canonical macOS 27 single-layer seamless Focus Ring to `el`:
/// - Replaces the resting grey-white stroke directly with `1.0 DIP #007AFF @ 0.88` (via `.border`
///   when `focused == true` and `.focus_border` for live keyboard focus).
/// - Emits strictly ONE continuous uniform outer halo from `d = 0.0` to `d = +3.0 DIP` with
///   concentric continuous-corner radius `r_ring = r_box + 3.0 DIP` (`offset = 0.0`, `width = 3.0`,
///   Dark `rgba(10, 132, 255, 0.42)`, Light `rgba(0, 122, 255, 0.36)`).
/// - Never emits an extra floating cyan hairline, inset double-ring shadow, or circular `box_shadow`
///   ring that causes a dark seam against continuous squircle corners.
pub fn apply_single_layer_focus_ring(
    el: El,
    focused: bool,
    invalid: bool,
    within: bool,
    box_radius_dip: Option<f32>,
    theme: &MacTheme,
) -> El {
    let border_c = focus_border_color(theme, invalid);
    let halo_c = focus_ring_halo_color(theme, invalid);
    let width = FOCUS_RING_OUTER_SPREAD_DIP;
    let offset = FOCUS_RING_OFFSET_DIP;

    let mut node = el.focus_border(border_c);
    if within {
        if focused {
            node = node
                .no_focus_ring()
                .border(FOCUS_BORDER_WIDTH_DIP, border_c)
                .outline(width, offset, halo_c);
        } else {
            node = node.focus_within_ring(width, offset, halo_c);
        }
    } else {
        node = node.focus_ring(width, offset, halo_c);
        if focused {
            node = node
                .border(FOCUS_BORDER_WIDTH_DIP, border_c)
                .outline(width, offset, halo_c);
        }
    }
    if let Some(r_box) = box_radius_dip {
        node = node.focus_ring_radius(focus_ring_outer_radius_dip(r_box));
    }
    node
}

/// Convenience helper for text input containers (`MacTextField`, `MacSecureField`,
/// `MacSearchField`, `MacComboBox`): applies the `1.0 DIP #007AFF @ 0.88` border replacement +
/// single seamless `0.0..+3.0 DIP` outer halo (`r_ring = r_box + 3.0 DIP`) when focused, and wires
/// a concentric `:focus-within` fallback when unfocused.
#[inline]
pub fn apply_input_focus_ring(
    el: El,
    focused: bool,
    invalid: bool,
    box_radius_dip: f32,
    theme: &MacTheme,
) -> El {
    apply_single_layer_focus_ring(el, focused, invalid, true, Some(box_radius_dip), theme)
}

/// Attaches the canonical macOS 27 single-layer seamless keyboard Focus Ring (`d = 0.0..+3.0 DIP`,
/// concentric `r_ring = r_box + 3.0 DIP`, `#007AFF @ 0.88` focus border) onto `el`.
#[inline]
pub fn apply_focus_ring(el: El, radius: Option<f32>, theme: &MacTheme) -> El {
    apply_focus_ring_state(el, false, radius, theme)
}

/// Attaches the canonical macOS 27 single-layer seamless Focus Ring (`1.0 DIP #007AFF @ 0.88`
/// border replacement + single `0.0..+3.0 DIP` concentric outer halo), drawing it statically when
/// `forced_visible == true` (`ControlState::Focus` / managed focus).
#[inline]
pub fn apply_focus_ring_state(
    el: El,
    forced_visible: bool,
    radius: Option<f32>,
    theme: &MacTheme,
) -> El {
    apply_single_layer_focus_ring(el, forced_visible, false, false, radius, theme)
}

/// Attaches the canonical macOS 27 single-layer seamless Focus Ring onto Toolbar search pills,
/// matching the exact `1.0 DIP #007AFF @ 0.88` border replacement + single `0.0..+3.0 DIP`
/// concentric continuous-corner outer halo with zero stepped double shadows.
#[inline]
pub fn apply_toolbar_focus_ring(
    el: El,
    forced_visible: bool,
    radius: Option<f32>,
    theme: &MacTheme,
) -> El {
    apply_single_layer_focus_ring(el, forced_visible, false, false, radius, theme)
}

#[cfg(test)]
mod tests;

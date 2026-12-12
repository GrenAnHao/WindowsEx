use macos_optical::{CartoucheSpec, LiquidGlassSpec, PhysicalOpticalParams};
use rune::Color;

use crate::optical::{OpticalComponentKind, SurfaceProfile};
use crate::theme::{GlassBackdropMode, MacTheme};
use crate::tokens::colors::{FigmaBlendMode, srgb_rgba};
use crate::tokens::glass::{DOCK_GLASS_PRESET, GlassTier, LiquidGlassPreset, OpticalDensityTier};

use super::blend_bridge::{
    color_to_srgb4, hex_to_srgb4, pack_base_fills, pack_inner_shadows,
    reduce_transparency_matte_srgb, to_rune_blend,
};
use super::density::liquid_glass_spec_for_density_tier;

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
    if kind == OpticalComponentKind::Switch {
        let ch = crate::tokens::sizes::SwitchSizeMetrics::for_size(theme.control_size)
            .knob_clicked_height;
        let size_scale = (ch / 30.0).clamp(0.72, 1.50);
        phys.bezel_width_pt *= size_scale;
        phys.glass_thickness_pt *= size_scale;
    }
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
pub(super) fn scale_physical_by_presence(mut phys: PhysicalOpticalParams, presence: f32) -> PhysicalOpticalParams {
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

pub(super) fn physical_params_for_preset(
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

fn reduce_transparency_preset_spec(
    preset: &LiquidGlassPreset,
    theme: &MacTheme,
    cartouche: Option<CartoucheSpec>,
) -> LiquidGlassSpec {
    let matte = reduce_transparency_matte_srgb(preset.tier, theme);
    let stroke_w = if theme.high_contrast { 1.5 } else { 1.0 };
    LiquidGlassSpec {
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
    }
}

fn preset_base_fills(
    preset: &LiquidGlassPreset,
    theme: &MacTheme,
    has_physical: bool,
    p: f32,
) -> [([f32; 4], macos_optical::FigmaBlendMode); 3] {
    let raw_layers = if theme.dark {
        preset.dark_base_layers
    } else {
        preset.light_base_layers
    };
    let empty_fill = ([0.0; 4], macos_optical::FigmaBlendMode::Normal);
    // `SmallTinted` (`483:9264`/`9276`): preserve the underlying glass base in slot 0, then
    // insert `White Backing #FFF@0.94 NORMAL` (slot 1) + active system accent `LINEAR_BURN` (slot 2).
    if let Some((backing_rgb, backing_alpha)) = preset.tint_backing {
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
    } else if has_physical {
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
    }
}

fn preset_inside_stroke(
    preset: &LiquidGlassPreset,
    theme: &MacTheme,
    p: f32,
) -> Option<(f32, f32, macos_optical::FigmaBlendMode)> {
    // Resolve closed inside hairline contour matched to the exact superellipse / Cartouche SDF:
    // - `MagnifyLens`: verbatim `0.5px #CCC LINEAR_BURN` (`4348:11417`)
    // - `Menu`: verbatim `(0,0) sp=0.5 #262626/#404040 LINEAR_DODGE` (`4353:2523`/`2564`),
    //   calibrated against `liquid_glass.wgsl`'s `0.80` (Light) / `0.65` (Dark) stroke tone
    // - Other tiers: subtle `0.5px` `LINEAR_BURN` contour (boosted under `high_contrast`)
    if let Some((w, _rgb, a, mode)) = preset.inside_stroke {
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
    }
}

/// Converts any official macOS 27 [`LiquidGlassPreset`] row (all 9 rows in
/// `WGSL_LIQUID_GLASS_SPEC.md` §2) into a GPU-ready [`macos_optical::LiquidGlassSpec`], honoring
/// `theme.dark`, `theme.accent`, `theme.backdrop_mode`, `theme.reduce_transparency`,
/// `theme.high_contrast`, optional Popover `cartouche`, and transient `presence ∈ [0.0..=1.0]`.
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
        return reduce_transparency_preset_spec(preset, theme, cartouche);
    }

    let phys_opt = physical_params_for_preset(preset, theme, false, None, [1.0, 1.0, 0.0, 0.0]);
    let raw_shadows = if theme.dark {
        preset.dark_inner_shadows
    } else {
        preset.light_inner_shadows
    };

    let hc_rim_boost = if theme.high_contrast { 1.35 } else { 1.0 };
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
        hollow_shadow: preset
            .hollow_shadow
            .map(|(off_y, blur_r, _op)| (off_y * p, blur_r)),
        unified_drop_shadow: None,
        base_fills: preset_base_fills(preset, theme, phys_opt.is_some(), p),
        inner_shadows: pack_inner_shadows(raw_shadows, p),
        inside_stroke: preset_inside_stroke(preset, theme, p),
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

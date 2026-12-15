//! Style-aware glass surface gradient and unified Liquid Glass shader helpers respecting
//! [`GlassEffectStyle`].

use macos_kit::tokens::glass::DOCK_GLASS_PRESET;
use macos_optical::{FigmaBlendMode, InnerShadowSpec, LiquidGlassSpec, MacosOpticalElExt};
use rune::{Color, El};

use crate::appearance::GlassEffectStyle;

use super::{GlassMaterialVariant, glass_surface_gradient, srgb_rgba};

/// Resolves the unified Liquid Glass shader spec across floating shell chrome (`Dock`,
/// `MenuBar FrostedBar`, `Control Center`, `Menus`, `Apps Launcher`, `Spotlight`,
/// `Notification Center`, `Toast Banner`, and `Settings`), scaled by `refraction_strength_pct`
/// (`0..=150`).
pub fn unified_liquid_glass_spec(
    variant: GlassMaterialVariant,
    dark: bool,
    refraction_strength_pct: u32,
) -> LiquidGlassSpec {
    let p = DOCK_GLASS_PRESET;
    let refraction_scale = (refraction_strength_pct.min(150) as f32) / 100.0;
    let spec_rgb = 0x80 as f32 / 255.0;

    let base_fills = match (variant, dark) {
        (GlassMaterialVariant::Clear, true) => [
            (
                [0x24 as f32 / 255.0, 0x26 as f32 / 255.0, 0x30 as f32 / 255.0, 0.24],
                FigmaBlendMode::Luminosity,
            ),
            (
                [0x1A as f32 / 255.0, 0x1A as f32 / 255.0, 0x1A as f32 / 255.0, 0.10],
                FigmaBlendMode::LinearBurn,
            ),
            ([1.0, 1.0, 1.0, 0.06], FigmaBlendMode::Lighten),
        ],
        (GlassMaterialVariant::Clear, false) => [
            (
                [0xF2 as f32 / 255.0, 0xF4 as f32 / 255.0, 0xF8 as f32 / 255.0, 0.28],
                FigmaBlendMode::Luminosity,
            ),
            (
                [0x1A as f32 / 255.0, 0x1A as f32 / 255.0, 0x1A as f32 / 255.0, 0.06],
                FigmaBlendMode::LinearBurn,
            ),
            ([1.0, 1.0, 1.0, 0.08], FigmaBlendMode::Lighten),
        ],
        (GlassMaterialVariant::Regular, true) => [
            ([0.14, 0.15, 0.19, 0.48], FigmaBlendMode::Luminosity),
            ([0.08, 0.08, 0.10, 0.22], FigmaBlendMode::LinearBurn),
            ([1.0, 1.0, 1.0, 0.06], FigmaBlendMode::Lighten),
        ],
        (GlassMaterialVariant::Regular, false) => [
            ([0.96, 0.97, 0.99, 0.58], FigmaBlendMode::Luminosity),
            ([0.10, 0.10, 0.12, 0.06], FigmaBlendMode::LinearBurn),
            ([1.0, 1.0, 1.0, 0.14], FigmaBlendMode::Lighten),
        ],
        (GlassMaterialVariant::Spotlight, true) => [
            ([0.14, 0.15, 0.19, 0.52], FigmaBlendMode::Luminosity),
            ([0.08, 0.08, 0.10, 0.24], FigmaBlendMode::LinearBurn),
            ([1.0, 1.0, 1.0, 0.06], FigmaBlendMode::Lighten),
        ],
        (GlassMaterialVariant::Spotlight, false) => [
            ([0.96, 0.97, 0.99, 0.62], FigmaBlendMode::Luminosity),
            ([0.10, 0.10, 0.12, 0.06], FigmaBlendMode::LinearBurn),
            ([1.0, 1.0, 1.0, 0.14], FigmaBlendMode::Lighten),
        ],
        (GlassMaterialVariant::NotificationBanner, true) => [
            ([0.14, 0.15, 0.19, 0.56], FigmaBlendMode::Luminosity),
            ([0.08, 0.08, 0.10, 0.24], FigmaBlendMode::LinearBurn),
            ([1.0, 1.0, 1.0, 0.06], FigmaBlendMode::Lighten),
        ],
        (GlassMaterialVariant::NotificationBanner, false) => [
            ([0.96, 0.97, 0.99, 0.64], FigmaBlendMode::Luminosity),
            ([0.10, 0.10, 0.12, 0.06], FigmaBlendMode::LinearBurn),
            ([1.0, 1.0, 1.0, 0.14], FigmaBlendMode::Lighten),
        ],
    };

    LiquidGlassSpec {
        corner_smoothing: 0.6,
        frost_radius: 0.0,
        refraction: p.refraction * refraction_scale,
        depth: p.depth,
        dispersion: p.dispersion * refraction_scale,
        splay: p.splay,
        light_angle_deg: p.light_angle_deg,
        light_intensity: p.light_intensity,
        hollow_shadow: None,
        unified_drop_shadow: None,
        base_fills,
        inner_shadows: [
            Some(InnerShadowSpec {
                offset_y: -2.5,
                blur_radius: 1.5,
                spread: -2.5,
                color: [spec_rgb, spec_rgb, spec_rgb, 1.0],
                blend: FigmaBlendMode::LinearDodge,
            }),
            Some(InnerShadowSpec {
                offset_y: 2.5,
                blur_radius: 1.5,
                spread: -2.5,
                color: [spec_rgb, spec_rgb, spec_rgb, 1.0],
                blend: FigmaBlendMode::LinearDodge,
            }),
        ],
        inside_stroke: Some((
            1.0,
            if dark { 0.26 } else { 0.40 },
            FigmaBlendMode::Normal,
        )),
        cartouche: None,
        lip_bezel: false,
        reduce_transparency: false,
        high_contrast: false,
        dark_mode: dark,
        physical: None,
        directional_specular_rim: true,
    }
}

/// Applies the unified Liquid Glass shader surface when `style == GlassEffectStyle::LiquidGlass` and
/// `!reduce_transparency`; otherwise delegates cleanly to [`apply_glass_surface_for_style`].
#[inline]
pub fn apply_unified_glass_surface(
    el: El,
    variant: GlassMaterialVariant,
    dark: bool,
    reduce_transparency: bool,
    style: GlassEffectStyle,
    refraction_strength_pct: u32,
) -> El {
    if !reduce_transparency && style == GlassEffectStyle::LiquidGlass {
        el.liquid_glass(unified_liquid_glass_spec(
            variant,
            dark,
            refraction_strength_pct,
        ))
    } else {
        apply_glass_surface_for_style(el, variant, dark, reduce_transparency, style)
    }
}

/// Resolves the `(top, bottom)` gradient colors for `variant`, honoring `reduce_transparency`
/// and user-selected [`GlassEffectStyle`].
pub fn glass_surface_gradient_for_style(
    variant: GlassMaterialVariant,
    dark: bool,
    reduce_transparency: bool,
    style: GlassEffectStyle,
) -> (Color, Color) {
    if reduce_transparency || style == GlassEffectStyle::Solid {
        return glass_surface_gradient(variant, dark, true);
    }
    if style == GlassEffectStyle::Translucent {
        return match (variant, dark) {
            (GlassMaterialVariant::Clear, true) => {
                (srgb_rgba(24, 25, 32, 0.68), srgb_rgba(16, 17, 23, 0.64))
            }
            (GlassMaterialVariant::Clear, false) => {
                (srgb_rgba(248, 249, 252, 0.78), srgb_rgba(238, 240, 246, 0.72))
            }
            (GlassMaterialVariant::Regular, true) => {
                (srgb_rgba(32, 34, 43, 0.86), srgb_rgba(24, 26, 34, 0.82))
            }
            (GlassMaterialVariant::Regular, false) => {
                (srgb_rgba(250, 251, 254, 0.90), srgb_rgba(242, 244, 249, 0.86))
            }
            (GlassMaterialVariant::Spotlight, true) => {
                (srgb_rgba(30, 32, 41, 0.88), srgb_rgba(22, 24, 32, 0.84))
            }
            (GlassMaterialVariant::Spotlight, false) => {
                (srgb_rgba(250, 251, 254, 0.92), srgb_rgba(243, 245, 250, 0.88))
            }
            (GlassMaterialVariant::NotificationBanner, true) => {
                (srgb_rgba(34, 35, 42, 0.90), srgb_rgba(26, 28, 35, 0.88))
            }
            (GlassMaterialVariant::NotificationBanner, false) => {
                (srgb_rgba(250, 251, 254, 0.93), srgb_rgba(242, 244, 249, 0.91))
            }
        };
    }
    glass_surface_gradient(variant, dark, false)
}

/// Applies the typed Liquid Glass optical sheen gradient, translucent non-blurred tint, or
/// opaque `Reduce Transparency` matte surface according to `style`.
#[inline]
pub fn apply_glass_surface_for_style(
    el: El,
    variant: GlassMaterialVariant,
    dark: bool,
    reduce_transparency: bool,
    style: GlassEffectStyle,
) -> El {
    let (top, bottom) = glass_surface_gradient_for_style(variant, dark, reduce_transparency, style);
    el.gradient(top, bottom)
}

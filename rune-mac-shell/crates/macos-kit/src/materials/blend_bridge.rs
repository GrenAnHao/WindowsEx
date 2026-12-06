use macos_optical::InnerShadowSpec;
use rune::Color;
use rune::color::srgb_encode;

use crate::theme::MacTheme;
use crate::tokens::colors::FigmaBlendMode;
use crate::tokens::glass::{GlassBlendLayer, GlassInnerShadowSpec, GlassTier};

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
pub(super) fn hex_to_srgb4(rgb: u32, alpha: f32) -> [f32; 4] {
    [
        ((rgb >> 16) & 0xFF) as f32 / 255.0,
        ((rgb >> 8) & 0xFF) as f32 / 255.0,
        (rgb & 0xFF) as f32 / 255.0,
        alpha.clamp(0.0, 1.0),
    ]
}

#[inline]
pub(super) fn color_to_srgb3(c: Color) -> [f32; 3] {
    [
        srgb_encode(c.r.clamp(0.0, 1.0)),
        srgb_encode(c.g.clamp(0.0, 1.0)),
        srgb_encode(c.b.clamp(0.0, 1.0)),
    ]
}

#[inline]
pub(super) fn color_to_srgb4(c: Color) -> [f32; 4] {
    let [r, g, b] = color_to_srgb3(c);
    [r, g, b, c.a.clamp(0.0, 1.0)]
}

#[inline]
pub(super) fn to_rune_inner_shadow(spec: GlassInnerShadowSpec, alpha_scale: f32) -> InnerShadowSpec {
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
pub(super) fn pack_base_fills(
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
pub(super) fn pack_inner_shadows(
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
pub(super) fn reduce_transparency_matte_srgb(tier: GlassTier, theme: &MacTheme) -> [f32; 4] {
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

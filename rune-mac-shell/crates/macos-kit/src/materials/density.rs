use macos_optical::{CartoucheSpec, InnerShadowSpec, LiquidGlassSpec, MacosOpticalElExt};
use rune::{Color, El, Shadow};

use crate::optical::OpticalComponentKind;
use crate::theme::{GlassBackdropMode, MacTheme};
use crate::tokens::glass::{
    FloatingElevation, GlassTier, InputSurfaceState, OpticalDensitySpec, OpticalDensityTier,
    input_surface_spec,
};

use super::focus_ring::apply_input_focus_ring;
use super::glass_spec::physical_params_for_component;

fn reduce_transparency_density_spec(
    tier: OpticalDensityTier,
    theme: &MacTheme,
    cartouche: Option<CartoucheSpec>,
) -> LiquidGlassSpec {
    let empty_fill = ([0.0; 4], macos_optical::FigmaBlendMode::Normal);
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
    LiquidGlassSpec {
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
    }
}

fn transient_lens_density_spec(
    dspec: OpticalDensitySpec,
    theme: &MacTheme,
    cartouche: Option<CartoucheSpec>,
) -> LiquidGlassSpec {
    let empty_fill = ([0.0; 4], macos_optical::FigmaBlendMode::Normal);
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
    LiquidGlassSpec {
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
    }
}

fn frosted_density_base_fills(
    dspec: OpticalDensitySpec,
    theme: &MacTheme,
) -> [([f32; 4], macos_optical::FigmaBlendMode); 3] {
    let empty_fill = ([0.0; 4], macos_optical::FigmaBlendMode::Normal);
    // Authentic macOS Sequoia/Tahoe dual-layer frosted stack:
    // - Layer 0 (`Luminosity`) normalizes backdrop brightness toward the Dark/Light reading plane
    //   while letting warm/cool wallpaper hues & chroma breathe softly through the frosted glass
    //   (zero `[1, 0, 0]` W3C `Saturation` red bleed or 1-LSB dark-gray noise amplification).
    // - Layer 1 (`Normal`) anchors frosted ink contrast, followed by a whisper-thin `Lighten` veil.
    if dspec.vibrancy_saturation > 1.01 {
        let lum_alpha = ((dspec.vibrancy_saturation - 1.0) * 1.10).clamp(0.16, 0.46);
        if theme.dark {
            [
                (
                    [0.15, 0.15, 0.18, lum_alpha],
                    macos_optical::FigmaBlendMode::Luminosity,
                ),
                (dspec.base_tint_srgb, macos_optical::FigmaBlendMode::Normal),
                (
                    [1.0, 1.0, 1.0, 0.03],
                    macos_optical::FigmaBlendMode::Screen,
                ),
            ]
        } else {
            [
                (
                    [0.92, 0.93, 0.95, (lum_alpha * 1.35).clamp(0.24, 0.48)],
                    macos_optical::FigmaBlendMode::Luminosity,
                ),
                (dspec.base_tint_srgb, macos_optical::FigmaBlendMode::Normal),
                (
                    [1.0, 1.0, 1.0, 0.08],
                    macos_optical::FigmaBlendMode::Lighten,
                ),
            ]
        }
    } else {
        [
            (dspec.base_tint_srgb, macos_optical::FigmaBlendMode::Normal),
            empty_fill,
            empty_fill,
        ]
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
pub fn liquid_glass_spec_for_density_tier(
    tier: OpticalDensityTier,
    theme: &MacTheme,
    cartouche: Option<CartoucheSpec>,
) -> LiquidGlassSpec {
    if theme.reduce_transparency {
        return reduce_transparency_density_spec(tier, theme, cartouche);
    }

    let dspec = tier.spec(theme.dark);
    if tier == OpticalDensityTier::TransientLens {
        return transient_lens_density_spec(dspec, theme, cartouche);
    }

    let frost_radius = if theme.backdrop_mode == GlassBackdropMode::ExternalHostBackdrop {
        0.0
    } else {
        dspec.frost_radius_pt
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

    let (refraction, depth, splay, base_light) = match tier {
        OpticalDensityTier::TransientLens => (0.90, 4.0, 0.20, 0.0),
        OpticalDensityTier::FloatingMenuAndPopover => (0.34, 20.0, 0.20, 0.19),
        OpticalDensityTier::ModalPanelAndSheet => (0.28, 20.0, 0.20, 0.17),
        OpticalDensityTier::SystemAlert => (0.22, 18.0, 0.18, 0.16),
    };

    LiquidGlassSpec {
        corner_smoothing: 0.6,
        frost_radius,
        // Curved outer-bevel refraction (`blur_mix -> 1.0` inside `0.45 * bevel_px` ->
        // 0% interior text bleed while restoring authentic Liquid Glass curved-edge refraction).
        refraction,
        depth,
        dispersion: 0.06,
        splay,
        light_angle_deg: -45.0,
        light_intensity: if theme.high_contrast {
            base_light + 0.08
        } else {
            base_light
        },
        hollow_shadow: None,
        unified_drop_shadow: None,
        base_fills: frosted_density_base_fills(dspec, theme),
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

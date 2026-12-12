use macos_optical::{CartoucheSpec, MacosOpticalElExt};
use rune::{Color, El, Shadow};

use crate::optical::{OpticalComponentKind, SurfaceProfile};
use crate::theme::{GlassBackdropMode, MacTheme};
use crate::tokens::glass::{DOCK_GLASS_PRESET, FloatingElevation, GlassTier};

use super::glass_spec::{
    liquid_glass_spec_for_preset, liquid_glass_spec_for_tier, physical_params_for_component,
    scale_physical_by_presence,
};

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
                [30.0 / 255.0, 30.0 / 255.0, 36.0 / 255.0, tint_a.min(0.76) * p]
            } else {
                [246.0 / 255.0, 246.0 / 255.0, 249.0 / 255.0, tint_a.clamp(0.68, 0.78) * p]
            };
            phys.tint_alpha = 0.0;
            spec.base_fills = if theme.dark {
                [
                    ([0.15, 0.15, 0.18, 0.36 * p], macos_optical::FigmaBlendMode::Luminosity),
                    (tint_srgb, macos_optical::FigmaBlendMode::Normal),
                    ([1.0, 1.0, 1.0, 0.03 * p], macos_optical::FigmaBlendMode::Screen),
                ]
            } else {
                [
                    ([0.92, 0.93, 0.95, 0.34 * p], macos_optical::FigmaBlendMode::Luminosity),
                    (tint_srgb, macos_optical::FigmaBlendMode::Normal),
                    ([1.0, 1.0, 1.0, 0.08 * p], macos_optical::FigmaBlendMode::Lighten),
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
    if !hollow_shadow || (!theme.reduce_transparency && p < 0.12) {
        spec.hollow_shadow = None;
    } else if !theme.reduce_transparency
        && p < 0.9999
        && let Some((off_y, rad)) = spec.hollow_shadow
    {
        spec.hollow_shadow = Some((off_y * p, rad * p));
    }
    let node = node.liquid_glass(spec);
    if theme.reduce_transparency && p < 0.9999 {
        node.opacity(p)
    } else {
        node
    }
}

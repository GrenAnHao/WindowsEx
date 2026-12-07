use macos_optical::{MacosOpticalElExt, ProgressiveBlurMode, ProgressiveBlurSpec};
use rune::{Color, El};

use crate::theme::{ControlState, GlassBackdropMode, MacTheme};
use crate::tokens::colors::{
    ControlBgRole, FigmaBlendMode, blend_srgb_over, material_dark_medium, material_dark_thick,
    material_dark_thin, material_dark_ultra_thick, material_dark_ultra_thin,
    material_light_medium, material_light_thick, material_light_thin, material_light_ultra_thick,
    material_light_ultra_thick_base, material_light_ultra_thin, over_color, srgb_rgba,
};
use crate::tokens::glass::{
    MATERIAL_BLUR_SIGMA_DIP, MaterialThickness, SCROLL_EDGE_HARD_BLUR_SIGMA_DIP,
};

use super::blend_bridge::{color_to_srgb3, to_rune_blend};
use super::focus_ring::apply_focus_ring_state;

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

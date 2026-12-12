//! sRGB color helpers and macOS-inspired visual tokens for `shell-ui`.

use rune::{Color, El, Shadow, color::srgb_decode};

use crate::tokens::{
    LIQUID_GLASS_RIM_BOTTOM_ALPHA, LIQUID_GLASS_RIM_SIDE_ALPHA, LIQUID_GLASS_RIM_STROKE_PX,
    LIQUID_GLASS_RIM_TOP_ALPHA, MENUBAR_HAIRLINE_ALPHA, MENUBAR_HOVER_ALPHA, MENUBAR_PRESS_ALPHA,
    PANEL_CONTACT_SHADOW_ALPHA, PANEL_CONTACT_SHADOW_BLUR_DIP, PANEL_CONTACT_SHADOW_OFFSET_Y_DIP,
    PANEL_SHADOW_ALPHA, PANEL_SHADOW_BLUR_DIP, PANEL_SHADOW_OFFSET_Y_DIP,
    POPOVER_CONTACT_SHADOW_ALPHA, POPOVER_CONTACT_SHADOW_BLUR_DIP,
    POPOVER_CONTACT_SHADOW_OFFSET_Y_DIP, POPOVER_INNER_BEZEL_BOTTOM_ALPHA,
    POPOVER_INNER_BEZEL_TOP_ALPHA, POPOVER_OUTLINE_ALPHA, POPOVER_SEPARATOR_ALPHA,
    POPOVER_SHADOW_ALPHA, POPOVER_SHADOW_BLUR_DIP, POPOVER_SHADOW_OFFSET_Y_DIP,
    POPOVER_SHORTCUT_ALPHA,
};

/// Converts 8-bit sRGB channels `(r, g, b)` and straight alpha `a` (`0.0..=1.0`) into Rune's
/// linear-light [`Color`].
#[inline]
pub fn srgb_rgba(r: u8, g: u8, b: u8, a: f32) -> Color {
    Color {
        r: srgb_decode(f32::from(r) / 255.0),
        g: srgb_decode(f32::from(g) / 255.0),
        b: srgb_decode(f32::from(b) / 255.0),
        a: a.clamp(0.0, 1.0),
    }
}

/// Semantic Liquid Glass material hierarchy aligned with Apple HIG `Materials` / WWDC25 219:
/// - [`Self::Clear`]: high-translucency floating chrome over vivid desktop wallpapers (Dock,
///   Frosted MenuBar, Volume HUD).
/// - [`Self::Regular`]: adaptive balanced frosted glass for text/control-dense surfaces (Popovers,
///   Control Center, Apps Launcher, Context Menus).
/// - [`Self::Spotlight`]: dense legibility-first overlay glass for search inputs & ranked lists.
/// - [`Self::NotificationBanner`]: Tier 3 high-legibility frosted glass (`blur = 36px`, Dark `0.88`
///   / Light `0.91` tint) for floating desktop toast notification banners.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlassMaterialVariant {
    Clear,
    Regular,
    Spotlight,
    NotificationBanner,
}

/// Returns the `(top, bottom)` vertical optical fill gradient for a Liquid Glass surface.
///
/// - When `reduce_transparency == false`, produces a subtle top-lit optical sheen gradient matching
///   Apple Liquid Glass over DWM `HostBackdrop`.
/// - When `reduce_transparency == true` (Windows Transparency Effects Off or High Contrast),
///   collapses to a near-opaque, high-legibility matte surface (`alpha >= 0.95`) with zero reliance
///   on live desktop blur.
pub fn glass_surface_gradient(
    variant: GlassMaterialVariant,
    dark: bool,
    reduce_transparency: bool,
) -> (Color, Color) {
    if reduce_transparency {
        return match (variant, dark) {
            (GlassMaterialVariant::Clear, true) => (
                srgb_rgba(24, 25, 31, 0.95),
                srgb_rgba(18, 19, 24, 0.97),
            ),
            (GlassMaterialVariant::Clear, false) => (
                srgb_rgba(244, 245, 248, 0.97),
                srgb_rgba(236, 238, 243, 0.98),
            ),
            (GlassMaterialVariant::Regular, true) => (
                srgb_rgba(32, 34, 42, 0.96),
                srgb_rgba(25, 27, 34, 0.98),
            ),
            (GlassMaterialVariant::Regular, false) => (
                srgb_rgba(248, 249, 252, 0.98),
                srgb_rgba(241, 243, 248, 0.99),
            ),
            (GlassMaterialVariant::Spotlight, true) => (
                srgb_rgba(30, 32, 40, 0.97),
                srgb_rgba(23, 25, 32, 0.98),
            ),
            (GlassMaterialVariant::Spotlight, false) => (
                srgb_rgba(248, 249, 252, 0.98),
                srgb_rgba(242, 244, 249, 0.99),
            ),
            (GlassMaterialVariant::NotificationBanner, true) => (
                srgb_rgba(38, 38, 44, 0.98),
                srgb_rgba(30, 31, 37, 0.98),
            ),
            (GlassMaterialVariant::NotificationBanner, false) => (
                srgb_rgba(248, 249, 252, 0.98),
                srgb_rgba(241, 243, 248, 0.99),
            ),
        };
    }

    match (variant, dark) {
        (GlassMaterialVariant::Clear, true) => (
            srgb_rgba(26, 27, 34, 0.26),
            srgb_rgba(16, 16, 20, 0.22),
        ),
        (GlassMaterialVariant::Clear, false) => (
            srgb_rgba(252, 252, 255, 0.42),
            srgb_rgba(240, 241, 246, 0.32),
        ),
        (GlassMaterialVariant::Regular, true) => (
            srgb_rgba(38, 40, 50, 0.78),
            srgb_rgba(28, 30, 38, 0.74),
        ),
        (GlassMaterialVariant::Regular, false) => (
            srgb_rgba(252, 253, 255, 0.86),
            srgb_rgba(244, 246, 251, 0.80),
        ),
        (GlassMaterialVariant::Spotlight, true) => (
            srgb_rgba(36, 38, 48, 0.80),
            srgb_rgba(28, 30, 40, 0.76),
        ),
        (GlassMaterialVariant::Spotlight, false) => (
            srgb_rgba(252, 253, 255, 0.88),
            srgb_rgba(245, 247, 252, 0.84),
        ),
        (GlassMaterialVariant::NotificationBanner, true) => (
            srgb_rgba(36, 36, 42, 0.88),
            srgb_rgba(30, 31, 37, 0.85),
        ),
        (GlassMaterialVariant::NotificationBanner, false) => (
            srgb_rgba(248, 248, 250, 0.91),
            srgb_rgba(242, 243, 247, 0.88),
        ),
    }
}

/// Applies the typed Liquid Glass optical sheen gradient (or solid `Reduce Transparency` surface)
/// to `el`.
#[inline]
pub fn apply_glass_surface(
    el: El,
    variant: GlassMaterialVariant,
    dark: bool,
    reduce_transparency: bool,
) -> El {
    let (top, bottom) = glass_surface_gradient(variant, dark, reduce_transparency);
    el.gradient(top, bottom)
}

/// Rich dark translucent glass fill for MenuBar and Dock: `rgba(18, 18, 22, 0.28)`.
pub fn glass_fill(dark: bool) -> Color {
    if dark {
        srgb_rgba(18, 18, 22, 0.28)
    } else {
        srgb_rgba(245, 245, 247, 0.34)
    }
}

/// Luminous cool-slate frosted-glass popover card tint: `srgb_rgba(38, 40, 50, 0.54)` over
/// DWM `HostBackdrop` in dark mode.
pub fn popover_fill(dark: bool) -> Color {
    if dark {
        srgb_rgba(36, 38, 48, 0.76)
    } else {
        srgb_rgba(248, 249, 253, 0.82)
    }
}

/// Frosted-glass Spotlight overlay card tint: `srgb_rgba(34, 36, 46, 0.66)` in dark mode.
pub fn spotlight_fill(dark: bool) -> Color {
    if dark {
        srgb_rgba(34, 36, 46, 0.66)
    } else {
        srgb_rgba(248, 249, 253, 0.86)
    }
}

/// Linearly interpolates between linear-light colors `a` and `b` at `t` in `[0.0, 1.0]`,
/// returning exact endpoints at `t <= 0.0` and `t >= 1.0`.
#[inline]
pub fn lerp_color(a: Color, b: Color, t: f32) -> Color {
    if t <= 0.0 {
        a
    } else if t >= 1.0 {
        b
    } else {
        a.mix(b, t.clamp(0.0, 1.0))
    }
}

/// Smoothly blended top-edge legibility scrim (`top -> transparent`) applied to `TahoeTransparent`
/// MenuBar across `light_blend` in `[0.0, 1.0]` (`0.0 = dark wallpaper`, `1.0 = bright wallpaper`).
pub fn menubar_tahoe_scrim_gradient_blended(light_blend: f32) -> (Color, Color) {
    (
        lerp_color(Color::BLACK.alpha(0.16), Color::WHITE.alpha(0.16), light_blend),
        Color::TRANSPARENT,
    )
}

/// Whisper-subtle top-edge legibility scrim (`top -> transparent`) applied to `TahoeTransparent`
/// MenuBar so glyphs remain effortless to read over busy or high-frequency wallpapers without
/// introducing a visible bar boundary.
pub fn menubar_tahoe_scrim_gradient(light_wallpaper: bool) -> (Color, Color) {
    menubar_tahoe_scrim_gradient_blended(if light_wallpaper { 1.0 } else { 0.0 })
}

/// Subtle `1px` specular contour border for active MenuBar trigger capsules.
pub fn menubar_active_pill_border(dark: bool, reduce_transparency: bool) -> Color {
    if dark {
        Color::WHITE.alpha(if reduce_transparency { 0.24 } else { 0.14 })
    } else {
        srgb_rgba(0, 0, 0, if reduce_transparency { 0.22 } else { 0.10 })
    }
}

/// Top-lit specular border highlight for Popovers, Control Center, and Spotlight:
/// matches Liquid Glass top rim alpha (`0.22` in dark mode).
pub fn popover_rim_top(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(LIQUID_GLASS_RIM_TOP_ALPHA)
    } else {
        Color::WHITE.alpha(0.55)
    }
}

/// Bottom specular border falloff for Popovers, Control Center, and Spotlight:
/// matches Liquid Glass bottom rim alpha (`0.07` in dark mode).
pub fn popover_rim_bottom(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(LIQUID_GLASS_RIM_BOTTOM_ALPHA)
    } else {
        srgb_rgba(0, 0, 0, 0.10)
    }
}

/// Luminous elevated inner Bento module card surface inside Control Center (`rgba(255, 255, 255, 0.085)`).
pub fn popover_card_fill(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(0.085)
    } else {
        srgb_rgba(0, 0, 0, 0.05)
    }
}

/// Active toggled inner Bento module card surface (`rgba(255, 255, 255, 0.145)` — luminous glass,
/// never muddy dark-navy).
pub fn popover_card_active_fill(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(0.145)
    } else {
        srgb_rgba(0, 0, 0, 0.09)
    }
}

/// Accessible inner Bento module card fill honoring `reduce_transparency`.
pub fn popover_card_fill_accessible(dark: bool, reduce_transparency: bool) -> Color {
    if reduce_transparency {
        if dark {
            srgb_rgba(44, 46, 56, 0.96)
        } else {
            srgb_rgba(232, 235, 242, 0.98)
        }
    } else {
        popover_card_fill(dark)
    }
}

/// Accessible active toggled inner Bento module card fill honoring `reduce_transparency`.
pub fn popover_card_active_fill_accessible(dark: bool, reduce_transparency: bool) -> Color {
    if reduce_transparency {
        if dark {
            srgb_rgba(58, 62, 76, 0.98)
        } else {
            srgb_rgba(218, 224, 236, 0.98)
        }
    } else {
        popover_card_active_fill(dark)
    }
}

/// Internal luminous press-energize overlay (`WWDC25 323`) for Control Center Bento toggle cards,
/// shifting to clean accessible contrast when `reduce_transparency` is active.
pub fn popover_card_press_energize_fill(
    dark: bool,
    active: bool,
    reduce_transparency: bool,
) -> Color {
    if reduce_transparency {
        if dark {
            Color::WHITE.alpha(if active { 0.16 } else { 0.12 })
        } else {
            srgb_rgba(0, 0, 0, if active { 0.16 } else { 0.12 })
        }
    } else if dark {
        Color::WHITE.alpha(if active { 0.24 } else { 0.18 })
    } else {
        srgb_rgba(0, 0, 0, if active { 0.15 } else { 0.11 })
    }
}

/// Brightened specular border highlight while an interactive Liquid Glass Bento card is pressed.
pub fn popover_card_press_energize_border(dark: bool, reduce_transparency: bool) -> Color {
    if dark {
        Color::WHITE.alpha(if reduce_transparency { 0.38 } else { 0.32 })
    } else {
        srgb_rgba(0, 0, 0, if reduce_transparency { 0.32 } else { 0.20 })
    }
}

/// Internal luminous press-energize overlay for compact Control Center buttons, rows, and pills.
pub fn cc_pill_press_energize_fill(dark: bool, reduce_transparency: bool) -> Color {
    if reduce_transparency {
        if dark {
            Color::WHITE.alpha(0.20)
        } else {
            srgb_rgba(0, 0, 0, 0.18)
        }
    } else if dark {
        Color::WHITE.alpha(0.24)
    } else {
        srgb_rgba(0, 0, 0, 0.15)
    }
}

/// Subtle `1px` inner border for Control Center Bento module cards (`rgba(255, 255, 255, 0.09)`).
pub fn popover_card_border(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(0.09)
    } else {
        srgb_rgba(0, 0, 0, 0.08)
    }
}

/// Applies a delicate top-lit `1px` specular gradient border to inner Control Center Bento cards
/// (`0.16 -> 0.05` dark; elevated crisp contrast when `reduce_transparency == true`).
pub fn apply_bento_card_border(
    el: El,
    dark: bool,
    active: bool,
    reduce_transparency: bool,
) -> El {
    let (top, bottom) = if reduce_transparency {
        if dark {
            let a_top = if active { 0.30 } else { 0.24 };
            let a_bot = if active { 0.16 } else { 0.12 };
            (Color::WHITE.alpha(a_top), Color::WHITE.alpha(a_bot))
        } else {
            let a_top = if active { 0.24 } else { 0.18 };
            let a_bot = if active { 0.28 } else { 0.22 };
            (srgb_rgba(0, 0, 0, a_top), srgb_rgba(0, 0, 0, a_bot))
        }
    } else if dark {
        let a_top = if active { 0.22 } else { 0.16 };
        let a_bot = if active { 0.08 } else { 0.05 };
        (Color::WHITE.alpha(a_top), Color::WHITE.alpha(a_bot))
    } else {
        let a_top = if active { 0.08 } else { 0.055 };
        let a_bot = if active { 0.12 } else { 0.085 };
        (srgb_rgba(0, 0, 0, a_top), srgb_rgba(0, 0, 0, a_bot))
    };
    el.border_gradient(1.0, top, bottom)
}

/// Recessed dark capsule slider trough fill inside the Control Center Sound card.
pub fn cc_slider_trough(dark: bool) -> Color {
    if dark {
        srgb_rgba(12, 13, 18, 0.42)
    } else {
        srgb_rgba(0, 0, 0, 0.12)
    }
}

/// Inactive circular medallion background inside Control Center toggle cards (`rgba(255, 255, 255, 0.14)`).
pub fn cc_medallion_inactive(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(0.14)
    } else {
        srgb_rgba(0, 0, 0, 0.10)
    }
}

/// Official macOS 27 `Accents/Blue` (`#0091FF`) for active Control Center circular medallions and MEM bar.
pub fn cc_medallion_blue() -> Color {
    srgb_rgba(0x00, 0x91, 0xFF, 1.0)
}

/// Apple system green (`#32D74B`) for Control Center CPU telemetry mini bar.
pub fn cc_telemetry_green() -> Color {
    srgb_rgba(50, 215, 75, 0.98)
}

/// Apple Music coral-rose gradient (`#FF375F` -> `#FF2D55`) for the Now Playing artwork squircle.
pub fn cc_music_gradient() -> (Color, Color) {
    (srgb_rgba(255, 55, 95, 1.0), srgb_rgba(255, 45, 85, 1.0))
}

/// Hover / active selection highlight pill inside popovers and Spotlight: `rgba(255, 255, 255, 0.14)`.
pub fn popover_hover_fill(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(0.14)
    } else {
        srgb_rgba(0, 0, 0, 0.09)
    }
}

/// Active trigger pill fill on MenuBar when its popover is currently open.
pub fn menubar_active_pill(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(0.18)
    } else {
        srgb_rgba(0, 0, 0, 0.12)
    }
}

/// Hover capsule background fill for MenuBar buttons, chevron, and tray icons.
pub fn menubar_hover_fill(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(MENUBAR_HOVER_ALPHA)
    } else {
        srgb_rgba(0, 0, 0, 0.09)
    }
}

/// Pressed capsule background fill for MenuBar buttons.
pub fn menubar_press_fill(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(MENUBAR_PRESS_ALPHA)
    } else {
        srgb_rgba(0, 0, 0, 0.14)
    }
}

/// Energized luminous press capsule fill for MenuBar triggers, honoring `reduce_transparency`.
pub fn menubar_press_energize_fill(dark: bool, reduce_transparency: bool) -> Color {
    if reduce_transparency {
        if dark {
            Color::WHITE.alpha(0.26)
        } else {
            srgb_rgba(0, 0, 0, 0.20)
        }
    } else if dark {
        Color::WHITE.alpha(0.24)
    } else {
        srgb_rgba(0, 0, 0, 0.16)
    }
}

/// Higher-contrast hover capsule background fill for System Tray icons and chevron.
pub fn menubar_tray_hover_fill(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(crate::tokens::MENUBAR_TRAY_HOVER_ALPHA)
    } else {
        srgb_rgba(0, 0, 0, 0.16)
    }
}

/// Higher-contrast pressed capsule background fill for System Tray icons and chevron.
pub fn menubar_tray_press_fill(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(crate::tokens::MENUBAR_TRAY_PRESS_ALPHA)
    } else {
        srgb_rgba(0, 0, 0, 0.22)
    }
}

/// Hover hairline contour border color for System Tray icons and chevron.
pub fn menubar_tray_hover_border(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(crate::tokens::MENUBAR_TRAY_HOVER_BORDER_ALPHA)
    } else {
        srgb_rgba(0, 0, 0, 0.14)
    }
}

/// Pressed hairline contour border color for System Tray icons and chevron.
pub fn menubar_tray_press_border(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(crate::tokens::MENUBAR_TRAY_PRESS_BORDER_ALPHA)
    } else {
        srgb_rgba(0, 0, 0, 0.20)
    }
}

/// Horizontal hairline separator inside popovers and Spotlight (`rgba(255,255,255,0.10)`).
pub fn popover_separator(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(POPOVER_SEPARATOR_ALPHA)
    } else {
        srgb_rgba(0, 0, 0, 0.10)
    }
}

/// Vertical macOS Dock divider color (`rgba(255, 255, 255, 0.16)`).
pub fn dock_divider_color(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(0.16)
    } else {
        srgb_rgba(0, 0, 0, 0.18)
    }
}

/// Top specular rim highlight: delicate `0.22` alpha in dark mode.
pub fn rim_top(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(LIQUID_GLASS_RIM_TOP_ALPHA)
    } else {
        Color::WHITE.alpha(0.42)
    }
}

/// Side specular rim highlight: subtle `0.04` alpha in dark mode.
pub fn rim_side(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(LIQUID_GLASS_RIM_SIDE_ALPHA)
    } else {
        srgb_rgba(0, 0, 0, 0.07)
    }
}

/// Bottom specular rim falloff: subtle `0.07` alpha in dark mode.
pub fn rim_bottom(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(LIQUID_GLASS_RIM_BOTTOM_ALPHA)
    } else {
        srgb_rgba(0, 0, 0, 0.09)
    }
}

/// Applies the unified Liquid Glass top-lit specular rim (`<= 1.0px`, `0.22` top -> `0.04` sides
/// -> `0.07` bottom in dark mode) continuously around the full closed contour (`border_gradient`),
/// with zero straight inset bar that cuts off at corner tangents.
pub fn apply_liquid_glass_rim(el: El, dark: bool) -> El {
    el.border_gradient(LIQUID_GLASS_RIM_STROKE_PX, rim_top(dark), rim_bottom(dark))
}

/// Applies DPI-crisp Liquid Glass dual-hairline optics to the floating Dock squircle capsule:
/// - Inner closed specular rim (`1px / scale`, `<= 1.0px` physical): `0.22` top -> `0.07` bottom
///   in dark mode (`border_gradient` following Rune's exact continuous corner SDF).
/// - Outer whisper-thin dark contrast ring (`1px / scale`, `0.38` alpha in dark mode / `0.18` in
///   light mode) that cleanly separates the curved glass perimeter from bright/vivid wallpapers
///   without stair-stepped shimmer.
pub fn apply_dock_liquid_glass_rim(el: El, dpi_scale: f32, dark: bool) -> El {
    apply_dock_liquid_glass_rim_with_accessibility(el, dpi_scale, dark, false)
}

/// Accessibility-aware variant of [`apply_dock_liquid_glass_rim`]. Under `reduce_transparency`,
/// elevates the closed inner and outer hairline strokes so the solid Dock pill retains crisp
/// edge separation against any wallpaper or window chrome.
pub fn apply_dock_liquid_glass_rim_with_accessibility(
    el: El,
    dpi_scale: f32,
    dark: bool,
    reduce_transparency: bool,
) -> El {
    let scale = if dpi_scale.is_finite() && dpi_scale > 0.0 {
        dpi_scale
    } else {
        1.0
    };
    let one_px_dip = (LIQUID_GLASS_RIM_STROKE_PX / scale).clamp(0.25, LIQUID_GLASS_RIM_STROKE_PX);
    let (inner_top, inner_bottom, outer_dark) = if reduce_transparency {
        if dark {
            (
                Color::WHITE.alpha(0.30),
                Color::WHITE.alpha(0.16),
                Color::BLACK.alpha(0.48),
            )
        } else {
            (
                srgb_rgba(0, 0, 0, 0.20),
                srgb_rgba(0, 0, 0, 0.26),
                srgb_rgba(0, 0, 0, 0.24),
            )
        }
    } else {
        let outer = if dark {
            Color::BLACK.alpha(0.26)
        } else {
            srgb_rgba(0, 0, 0, 0.12)
        };
        (rim_top(dark), rim_bottom(dark), outer)
    };
    el.border_gradient(one_px_dip, inner_top, inner_bottom)
        .outline(one_px_dip, 0.0, outer_dark)
}

/// Semantic floating elevation tier governing macOS-style two-layer ambient + contact shadows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FloatingElevation {
    /// Compact floating popovers (`Menu`, `Tooltip`, `DownloadsStack`, `WindowFan`, `VolumeHud`,
    /// inner tile context menus).
    Popover,
    /// Larger floating shell panels (`ControlCenter`, `AboutPc`, `AppsLauncher`, `Spotlight`).
    Panel,
}

/// Applies the calibrated two-layer optical elevation shadow (wide downward-weighted ambient
/// diffusion + crisp tight micro-contact shadow) tailored to `elevation` and theme polarity.
pub fn apply_floating_elevation_shadow(el: El, elevation: FloatingElevation, dark: bool) -> El {
    let (amb_y, amb_r, amb_a, con_y, con_r, con_a) = match elevation {
        FloatingElevation::Popover => (
            POPOVER_SHADOW_OFFSET_Y_DIP,
            POPOVER_SHADOW_BLUR_DIP,
            POPOVER_SHADOW_ALPHA,
            POPOVER_CONTACT_SHADOW_OFFSET_Y_DIP,
            POPOVER_CONTACT_SHADOW_BLUR_DIP,
            POPOVER_CONTACT_SHADOW_ALPHA,
        ),
        FloatingElevation::Panel => (
            PANEL_SHADOW_OFFSET_Y_DIP,
            PANEL_SHADOW_BLUR_DIP,
            PANEL_SHADOW_ALPHA,
            PANEL_CONTACT_SHADOW_OFFSET_Y_DIP,
            PANEL_CONTACT_SHADOW_BLUR_DIP,
            PANEL_CONTACT_SHADOW_ALPHA,
        ),
    };
    let theme_scale = if dark { 1.0 } else { 0.72 };
    el.box_shadow(Shadow::core_animation(
        0.0,
        amb_y,
        amb_r,
        Color::BLACK.alpha(amb_a * theme_scale),
    ))
    .box_shadow(Shadow::core_animation(
        0.0,
        con_y,
        con_r,
        Color::BLACK.alpha(con_a * theme_scale),
    ))
}

/// Applies the Apple Tahoe dual-hairline glass bezel on floating Popover / Control Center /
/// Spotlight cards: a continuous 1px inner top-lit vertical gradient (`0.20 -> 0.07` in dark
/// mode) paired with a whisper-soft `1px` outer contrast contour ring (`0.28` dark / `0.14`
/// light) cleanly aligned with `HostBackdropController`'s circular corner clip.
///
/// Notice `border_gradient` follows the exact rounded corner SDF cleanly around all four corners,
/// completely eliminating top tangent horizontal "一字贴片" discontinuity artifacts.
pub fn apply_popover_dual_hairline_bezel(el: El, dpi_scale: f32, dark: bool) -> El {
    apply_popover_dual_hairline_bezel_with_accessibility(el, dpi_scale, dark, false)
}

/// Accessibility-aware variant of [`apply_popover_dual_hairline_bezel`] elevating edge contrast
/// when `reduce_transparency` is enabled.
pub fn apply_popover_dual_hairline_bezel_with_accessibility(
    el: El,
    dpi_scale: f32,
    dark: bool,
    reduce_transparency: bool,
) -> El {
    let scale = if dpi_scale.is_finite() && dpi_scale > 0.0 {
        dpi_scale
    } else {
        1.0
    };
    let one_px_dip = (1.0 / scale).max(0.25);
    let (inner_top, inner_bottom, outer_dark) = if reduce_transparency {
        if dark {
            (
                Color::WHITE.alpha(0.28),
                Color::WHITE.alpha(0.14),
                Color::BLACK.alpha(0.68),
            )
        } else {
            (
                srgb_rgba(0, 0, 0, 0.18),
                srgb_rgba(0, 0, 0, 0.22),
                srgb_rgba(0, 0, 0, 0.32),
            )
        }
    } else if dark {
        (
            Color::WHITE.alpha(POPOVER_INNER_BEZEL_TOP_ALPHA),
            Color::WHITE.alpha(POPOVER_INNER_BEZEL_BOTTOM_ALPHA),
            Color::BLACK.alpha(POPOVER_OUTLINE_ALPHA),
        )
    } else {
        (
            Color::WHITE.alpha(0.58),
            Color::WHITE.alpha(0.22),
            srgb_rgba(0, 0, 0, 0.14),
        )
    };
    el.border_gradient(one_px_dip, inner_top, inner_bottom)
        .outline(one_px_dip, 0.0, outer_dark)
}

/// Subtle MenuBar bottom hairline (`rgba(255, 255, 255, 0.08)` in dark mode).
pub fn menubar_hairline(dark: bool) -> Color {
    menubar_hairline_accessible(dark, false)
}

/// Accessibility-aware MenuBar bottom hairline (`0.18` crisp edge when `reduce_transparency`).
pub fn menubar_hairline_accessible(dark: bool, reduce_transparency: bool) -> Color {
    let alpha = if reduce_transparency {
        0.18
    } else {
        MENUBAR_HAIRLINE_ALPHA
    };
    if dark {
        Color::WHITE.alpha(alpha)
    } else {
        srgb_rgba(0, 0, 0, alpha)
    }
}

/// Top-left hover close pill fill for floating desktop toast notification banners.
pub fn toast_banner_close_pill_fill(dark: bool, reduce_transparency: bool) -> Color {
    if reduce_transparency {
        if dark {
            srgb_rgba(52, 54, 62, 0.99)
        } else {
            srgb_rgba(246, 247, 250, 0.99)
        }
    } else if dark {
        srgb_rgba(48, 50, 58, 0.94)
    } else {
        srgb_rgba(248, 249, 252, 0.96)
    }
}

/// Top-left hover close pill hovered fill for floating desktop toast notification banners.
pub fn toast_banner_close_pill_hover_fill(dark: bool, reduce_transparency: bool) -> Color {
    if reduce_transparency {
        if dark {
            srgb_rgba(68, 71, 82, 1.0)
        } else {
            srgb_rgba(232, 234, 240, 1.0)
        }
    } else if dark {
        srgb_rgba(64, 67, 78, 0.98)
    } else {
        srgb_rgba(236, 238, 244, 0.98)
    }
}

/// Top-left hover close pill hairline border for floating desktop toast notification banners.
pub fn toast_banner_close_pill_border(dark: bool, reduce_transparency: bool) -> Color {
    if reduce_transparency {
        if dark {
            Color::WHITE.alpha(0.36)
        } else {
            srgb_rgba(0, 0, 0, 0.30)
        }
    } else if dark {
        Color::WHITE.alpha(0.24)
    } else {
        srgb_rgba(0, 0, 0, 0.16)
    }
}

/// Core luminous glass fill for the iPadOS-style bottom Home Indicator capsule.
///
/// Never uses an unbordered flat white fill (which would vanish on `#FFFFFF` documents/browsers):
/// pairs `rgba(255, 255, 255, 0.82)` (subtle cool-gray tint shift over light content) with
/// [`home_indicator_outer_stroke`] and [`home_indicator_drop_shadow`].
pub fn home_indicator_core_fill(
    light_background: bool,
    reduce_transparency: bool,
    opacity: f32,
) -> Color {
    let a = opacity.clamp(0.0, 1.0);
    if reduce_transparency {
        if light_background {
            srgb_rgba(232, 237, 244, 0.96 * a)
        } else {
            srgb_rgba(248, 250, 255, 0.96 * a)
        }
    } else if light_background {
        srgb_rgba(236, 241, 247, 0.84 * a)
    } else {
        srgb_rgba(255, 255, 255, 0.82 * a)
    }
}

/// Soft `1.0 DIP` dark contrast outer stroke (`rgba(0, 0, 0, 0.30)`) ensuring legibility on `#FFFFFF`.
pub fn home_indicator_outer_stroke(
    light_background: bool,
    reduce_transparency: bool,
    opacity: f32,
) -> Color {
    let a = opacity.clamp(0.0, 1.0);
    let base_alpha = if reduce_transparency {
        0.44
    } else if light_background {
        0.34
    } else {
        0.30
    };
    srgb_rgba(0, 0, 0, base_alpha * a)
}

/// Subtle bottom drop shadow (`blur = 4.0 DIP`, `rgba(0, 0, 0, 0.22)`) under the Home Indicator.
pub fn home_indicator_drop_shadow(opacity: f32) -> Color {
    srgb_rgba(0, 0, 0, 0.22 * opacity.clamp(0.0, 1.0))
}

/// Solid `#FFFFFF` backdrop used exclusively by headless `--snap` verification scenes.
pub fn home_indicator_preview_white_bg() -> Color {
    srgb_rgba(0xFF, 0xFF, 0xFF, 1.0)
}

/// Solid `#0D0F14` dark backdrop used exclusively by headless `--snap` verification scenes.
pub fn home_indicator_preview_dark_bg() -> Color {
    srgb_rgba(0x0D, 0x0F, 0x14, 1.0)
}

/// Soft translucent tint applied when hovering a desktop toast banner body.
pub fn toast_banner_body_hover_fill(dark: bool, reduce_transparency: bool) -> Color {
    if reduce_transparency {
        if dark {
            Color::WHITE.alpha(0.08)
        } else {
            srgb_rgba(0, 0, 0, 0.05)
        }
    } else if dark {
        Color::WHITE.alpha(0.05)
    } else {
        srgb_rgba(0, 0, 0, 0.035)
    }
}

/// Tooltip dark frosted capsule fill.
pub fn tooltip_fill(dark: bool) -> Color {
    if dark {
        srgb_rgba(24, 24, 30, 0.88)
    } else {
        srgb_rgba(248, 248, 252, 0.92)
    }
}

/// Tooltip delicate 1px rim top/bottom colors.
pub fn tooltip_border(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(LIQUID_GLASS_RIM_TOP_ALPHA * 0.72)
    } else {
        srgb_rgba(0, 0, 0, 0.12)
    }
}

/// Running dot luminosity color: `#D8FFFFFF` (`alpha = 0.85`), or brighter when active.
pub fn running_dot_color(active: bool, dark: bool) -> Color {
    if dark {
        if active {
            Color::WHITE.alpha(0.98)
        } else {
            // #D8FFFFFF -> alpha 216/255 ≈ 0.847
            Color::WHITE.alpha(216.0 / 255.0)
        }
    } else if active {
        srgb_rgba(24, 24, 28, 0.90)
    } else {
        srgb_rgba(24, 24, 28, 0.62)
    }
}

/// Contrast-adaptive Dock running dot color switching to a high-contrast dark dot over bright
/// wallpapers (`use_dark_dots == true`) while keeping `#D8FFFFFF` on dark wallpapers.
pub fn adaptive_running_dot_color(active: bool, dark_theme: bool, use_dark_dots: bool) -> Color {
    if use_dark_dots {
        if active {
            srgb_rgba(20, 20, 26, 0.94)
        } else {
            srgb_rgba(24, 24, 30, 0.78)
        }
    } else {
        running_dot_color(active, dark_theme)
    }
}

/// Primary foreground ink for text and glyphs.
pub fn fg_primary(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(0.95)
    } else {
        srgb_rgba(18, 18, 22, 0.92)
    }
}

/// Secondary foreground ink for menu items and status metrics.
pub fn fg_secondary(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(0.76)
    } else {
        srgb_rgba(18, 18, 22, 0.72)
    }
}

/// Muted foreground ink for truncated window titles, shortcuts, and subtitles.
pub fn fg_muted(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(0.54)
    } else {
        srgb_rgba(18, 18, 22, 0.50)
    }
}

/// Right-aligned menu keyboard shortcut hint ink (`rgba(255, 255, 255, 0.45)` in dark mode).
pub fn popover_shortcut_fg(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(POPOVER_SHORTCUT_ALPHA)
    } else {
        srgb_rgba(18, 18, 22, 0.45)
    }
}

/// Disabled foreground ink for non-interactive menu entries.
pub fn fg_disabled(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(0.32)
    } else {
        srgb_rgba(18, 18, 22, 0.30)
    }
}

/// Neutral highlighted row fill for an open cascading submenu's parent row when pointer focus has
/// moved into the submenu card (distinct from active key-blue cursor selection).
pub fn menu_submenu_parent_active_bg(dark: bool, reduce_transparency: bool) -> Color {
    if reduce_transparency {
        if dark {
            srgb_rgba(255, 255, 255, 0.16)
        } else {
            srgb_rgba(0, 0, 0, 0.12)
        }
    } else if dark {
        Color::WHITE.alpha(0.11)
    } else {
        srgb_rgba(0, 0, 0, 0.08)
    }
}

/// Official macOS 27 `Accents/Red` (`#FF4245` Dark / `#FF383C` Light) for destructive actions
/// (`Force Quit`, `Empty Recycle Bin`).
pub fn destructive_red_for(dark: bool) -> Color {
    if dark {
        srgb_rgba(0xFF, 0x42, 0x45, 1.0)
    } else {
        srgb_rgba(0xFF, 0x38, 0x3C, 1.0)
    }
}

/// Official macOS 27 dark-mode `Accents/Red` (`#FF4245`) for destructive shell actions.
pub fn destructive_red() -> Color {
    destructive_red_for(true)
}

/// Official macOS 27 `Accents/Blue` (`#0091FF` Dark / `#0088FF` Light) for active shell toggles,
/// Spotlight carets, and slider tracks.
pub fn accent_blue_for(dark: bool) -> Color {
    if dark {
        srgb_rgba(0x00, 0x91, 0xFF, 1.0)
    } else {
        srgb_rgba(0x00, 0x88, 0xFF, 1.0)
    }
}

/// Official macOS 27 dark-mode `Accents/Blue` (`#0091FF`) for active Control Center toggles,
/// Spotlight carets, and slider tracks.
pub fn accent_blue() -> Color {
    accent_blue_for(true)
}

/// Official macOS system amber (`#FF9F0A` Dark / `#E08600` Light) for low-battery & warning states.
pub fn warning_amber_for(dark: bool) -> Color {
    if dark { srgb_rgba(0xFF, 0x9F, 0x0A, 1.0) } else { srgb_rgba(0xE0, 0x86, 0x00, 1.0) }
}

/// Deterministic macOS-style gradient pair `(top, bottom)` for stylized fallback app icon tiles.
pub fn fallback_tile_gradient(app_id: &str) -> (Color, Color) {
    type Rgb = (u8, u8, u8);
    const PALETTE: &[(Rgb, Rgb)] = &[
        ((64, 156, 255), (20, 96, 224)),   // Finder / Safari blue
        ((94, 214, 134), (34, 160, 82)),   // Messages green
        ((255, 132, 92), (226, 68, 52)),   // Mail / Music coral
        ((176, 114, 255), (112, 56, 218)), // Notes / Dev purple
        ((255, 198, 72), (235, 138, 28)),  // Amber
        ((74, 210, 232), (26, 140, 196)),  // Teal
        ((244, 102, 168), (192, 44, 116)), // Rose
        ((120, 132, 152), (66, 74, 92)),   // Slate / Terminal
    ];
    let mut hash: u32 = 2166136261;
    for b in app_id.bytes() {
        hash ^= u32::from(b);
        hash = hash.wrapping_mul(16777619);
    }
    let ((r0, g0, b0), (r1, g1, b1)) = PALETTE[(hash as usize) % PALETTE.len()];
    (srgb_rgba(r0, g0, b0, 1.0), srgb_rgba(r1, g1, b1, 1.0))
}

/// Extracts a clean uppercase monogram character for fallback icon tiles.
pub fn fallback_monogram(title: &str, app_id: &str) -> String {
    let source = if !title.trim().is_empty() {
        title.trim()
    } else {
        app_id.trim()
    };
    source
        .chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "A".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn liquid_glass_variants_and_reduce_transparency_contrast_invariants() {
        for variant in [
            GlassMaterialVariant::Clear,
            GlassMaterialVariant::Regular,
            GlassMaterialVariant::Spotlight,
            GlassMaterialVariant::NotificationBanner,
        ] {
            for dark in [true, false] {
                let (glass_top, glass_bot) = glass_surface_gradient(variant, dark, false);
                assert!(
                    glass_top.a >= glass_bot.a,
                    "Liquid Glass top sheen should have >= alpha than bottom ({variant:?}, dark={dark})"
                );
                assert!(
                    glass_top.a < 0.92,
                    "Liquid Glass normal mode should remain translucent ({variant:?}, dark={dark})"
                );

                let (solid_top, solid_bot) = glass_surface_gradient(variant, dark, true);
                assert!(
                    solid_top.a >= 0.95 && solid_bot.a >= 0.95,
                    "Reduce Transparency must elevate fill opacity >= 0.95 ({variant:?}, dark={dark})"
                );
            }
        }

        let (dark_scrim_top, dark_scrim_bot) = menubar_tahoe_scrim_gradient(false);
        assert!(dark_scrim_top.a > 0.10 && dark_scrim_bot.a == 0.0);
        let (light_scrim_top, light_scrim_bot) = menubar_tahoe_scrim_gradient(true);
        assert!(light_scrim_top.a > 0.10 && light_scrim_bot.a == 0.0);
        assert!(menubar_hairline_accessible(true, true).a > menubar_hairline(true).a);
    }

    #[test]
    fn interactive_press_energize_tokens_and_color_lerp_invariants() {
        let a = fg_primary(true);
        let b = fg_primary(false);
        assert_eq!(lerp_color(a, b, -0.5), a);
        assert_eq!(lerp_color(a, b, 0.0), a);
        assert_eq!(lerp_color(a, b, 1.0), b);
        assert_eq!(lerp_color(a, b, 1.5), b);
        let mid = lerp_color(a, b, 0.5);
        assert!(mid.r > b.r && mid.r < a.r);

        let (scrim_0, _) = menubar_tahoe_scrim_gradient_blended(0.0);
        let (scrim_50, _) = menubar_tahoe_scrim_gradient_blended(0.5);
        let (scrim_100, _) = menubar_tahoe_scrim_gradient_blended(1.0);
        assert_eq!(scrim_0, Color::BLACK.alpha(0.16));
        assert_eq!(scrim_100, Color::WHITE.alpha(0.16));
        assert!(scrim_50.r > scrim_0.r && scrim_50.r < scrim_100.r);

        for dark in [true, false] {
            let hover = popover_hover_fill(dark);
            let card_press = popover_card_press_energize_fill(dark, false, false);
            let active_press = popover_card_press_energize_fill(dark, true, false);
            let pill_press = cc_pill_press_energize_fill(dark, false);
            assert!(
                card_press.a > hover.a && active_press.a > card_press.a,
                "Liquid Glass press energize must exceed rest hover fill (dark={dark})"
            );
            assert!(pill_press.a > hover.a);

            let rt_card = popover_card_press_energize_fill(dark, true, true);
            let rt_pill = cc_pill_press_energize_fill(dark, true);
            assert!(rt_card.a >= 0.14 && rt_pill.a >= 0.18);
            assert!(
                menubar_press_energize_fill(dark, false).a >= menubar_press_fill(dark).a
            );
        }
    }

    #[test]
    fn floating_elevation_shadow_margin_exceeds_decay_budget_and_outline_is_subtle() {
        const {
            assert!(crate::tokens::POPOVER_SHADOW_MARGIN_DIP >= 20.0);
            assert!(crate::tokens::POPOVER_SHADOW_MARGIN_DIP >= 2.5 * PANEL_SHADOW_BLUR_DIP);
            assert!(crate::tokens::POPOVER_SHADOW_MARGIN_DIP >= 2.5 * POPOVER_SHADOW_BLUR_DIP);
            assert!(POPOVER_OUTLINE_ALPHA <= 0.30);
        }

        // Verify upgraded macOS 27 system red/blue accent tokens (`#FF383C/#FF4245`, `#0088FF/#0091FF`).
        assert_eq!(destructive_red_for(false), srgb_rgba(0xFF, 0x38, 0x3C, 1.0));
        assert_eq!(destructive_red_for(true), srgb_rgba(0xFF, 0x42, 0x45, 1.0));
        assert_eq!(destructive_red(), srgb_rgba(0xFF, 0x42, 0x45, 1.0));
        assert_eq!(accent_blue_for(false), srgb_rgba(0x00, 0x88, 0xFF, 1.0));
        assert_eq!(accent_blue_for(true), srgb_rgba(0x00, 0x91, 0xFF, 1.0));
        assert_eq!(accent_blue(), srgb_rgba(0x00, 0x91, 0xFF, 1.0));
        assert_eq!(cc_medallion_blue(), srgb_rgba(0x00, 0x91, 0xFF, 1.0));
    }
}

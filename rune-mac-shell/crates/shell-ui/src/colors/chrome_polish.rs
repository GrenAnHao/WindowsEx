//! Polished macOS Sequoia / Tahoe chrome surface & control tokens for Dock and Control Center.

use rune::Color;

use super::core::srgb_rgba;

/// Vibrant blend tint for the `1px` Dock vertical zone divider:
/// - Dark mode uses subtle white additive `LinearDodge` (`rgba(255, 255, 255, 0.25)`).
/// - Light mode uses crisp charcoal subtractive `LinearBurn` (`rgba(26, 26, 32, 0.18)`) so the
///   divider remains clearly legible over bright `#F2F4F8` Liquid Glass plates.
#[inline]
pub fn dock_divider_vibrant_tint(dark: bool) -> Color {
    if dark {
        srgb_rgba(0xFF, 0xFF, 255, 0x40 as f32 / 255.0)
    } else {
        srgb_rgba(26, 26, 32, 0.18)
    }
}

/// Control Center capsule slider active fill color (macOS Sequoia pure white fill across both
/// Dark and Light themes; subtle neutral tint when muted).
#[inline]
pub fn cc_slider_fill_color(dark: bool, muted: bool) -> Color {
    if muted {
        if dark {
            Color::WHITE.alpha(0.34)
        } else {
            srgb_rgba(24, 26, 34, 0.22)
        }
    } else if dark {
        Color::WHITE.alpha(0.95)
    } else {
        Color::WHITE
    }
}

/// Control Center capsule slider active fill hairline border (provides crisp contrast against
/// light-mode silver troughs when the slider fill is pure white).
#[inline]
pub fn cc_slider_fill_border_color(dark: bool, muted: bool) -> Color {
    if dark || muted {
        Color::TRANSPARENT
    } else {
        srgb_rgba(0, 0, 0, 0.08)
    }
}

/// Control Center capsule slider trough border color across Dark and Light themes.
#[inline]
pub fn cc_slider_trough_border_color(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(0.09)
    } else {
        srgb_rgba(0, 0, 0, 0.08)
    }
}

/// Embedded leading glyph color inside Control Center Sequoia capsule sliders.
#[inline]
pub fn cc_slider_embedded_glyph_color(dark: bool, muted: bool, over_white_fill: bool) -> Color {
    if muted {
        if dark && !over_white_fill {
            Color::WHITE.alpha(0.55)
        } else {
            srgb_rgba(28, 30, 38, 0.52)
        }
    } else if over_white_fill {
        srgb_rgba(28, 30, 38, 0.78)
    } else if dark {
        Color::WHITE.alpha(0.82)
    } else {
        srgb_rgba(28, 30, 38, 0.72)
    }
}

/// Vertical divider line inside the Control Center footer CPU/RAM telemetry pill.
#[inline]
pub fn cc_telemetry_divider_color(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(0.14)
    } else {
        srgb_rgba(0, 0, 0, 0.12)
    }
}

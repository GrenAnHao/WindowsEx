//! Color helpers for the fullscreen Launchpad experience.

use rune::Color;

use crate::appearance::GlassEffectStyle;

use super::srgb_rgba;

/// Full-viewport backdrop scrim fill rendered over the live desktop blur layer (or opaque matte
/// surface under `Reduce Transparency` / `Solid`).
#[inline]
pub fn launchpad_scrim_fill(
    dark: bool,
    reduce_transparency: bool,
    style: GlassEffectStyle,
) -> Color {
    if reduce_transparency || style == GlassEffectStyle::Solid {
        if dark {
            srgb_rgba(18, 20, 26, 0.96)
        } else {
            srgb_rgba(236, 239, 246, 0.96)
        }
    } else if style == GlassEffectStyle::Translucent {
        if dark {
            srgb_rgba(14, 16, 24, 0.82)
        } else {
            srgb_rgba(240, 243, 250, 0.84)
        }
    } else if dark {
        srgb_rgba(12, 14, 22, 0.56)
    } else {
        srgb_rgba(242, 245, 252, 0.62)
    }
}

/// Search capsule fill in fullscreen Launchpad (`320×36 DIP`).
#[inline]
pub fn launchpad_search_pill_fill(dark: bool, reduce_transparency: bool) -> Color {
    if reduce_transparency {
        if dark {
            srgb_rgba(38, 41, 50, 0.98)
        } else {
            srgb_rgba(255, 255, 255, 0.98)
        }
    } else if dark {
        Color::WHITE.alpha(0.14)
    } else {
        srgb_rgba(255, 255, 255, 0.72)
    }
}

/// Search capsule border stroke in fullscreen Launchpad.
#[inline]
pub fn launchpad_search_pill_border(dark: bool, reduce_transparency: bool) -> Color {
    if reduce_transparency {
        if dark {
            Color::WHITE.alpha(0.24)
        } else {
            srgb_rgba(0, 0, 0, 0.16)
        }
    } else if dark {
        Color::WHITE.alpha(0.22)
    } else {
        srgb_rgba(0, 0, 0, 0.12)
    }
}

/// Application icon tile hover/selected pill background in fullscreen Launchpad.
#[inline]
pub fn launchpad_tile_hover_fill(dark: bool, reduce_transparency: bool) -> Color {
    if reduce_transparency {
        if dark {
            Color::WHITE.alpha(0.18)
        } else {
            srgb_rgba(0, 0, 0, 0.10)
        }
    } else if dark {
        Color::WHITE.alpha(0.13)
    } else {
        srgb_rgba(0, 0, 0, 0.08)
    }
}

/// Pagination indicator dot fill (`active` = crisp primary dot, inactive = subtle dot).
#[inline]
pub fn launchpad_page_dot_fill(dark: bool, active: bool) -> Color {
    if active {
        if dark {
            Color::WHITE.alpha(0.95)
        } else {
            srgb_rgba(24, 26, 32, 0.88)
        }
    } else if dark {
        Color::WHITE.alpha(0.32)
    } else {
        srgb_rgba(24, 26, 32, 0.28)
    }
}

/// Flanking prev/next page chevron capsule fill.
#[inline]
pub fn launchpad_nav_btn_fill(dark: bool, hovered: bool) -> Color {
    if hovered {
        if dark {
            Color::WHITE.alpha(0.20)
        } else {
            srgb_rgba(0, 0, 0, 0.12)
        }
    } else if dark {
        Color::WHITE.alpha(0.08)
    } else {
        srgb_rgba(0, 0, 0, 0.05)
    }
}

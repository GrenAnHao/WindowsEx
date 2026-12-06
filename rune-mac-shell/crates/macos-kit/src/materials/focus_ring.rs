use rune::{Color, El};

use crate::theme::MacTheme;
use crate::tokens::colors::{MacAccent, srgb_rgba};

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

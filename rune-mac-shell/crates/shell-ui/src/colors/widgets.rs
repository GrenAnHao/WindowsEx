//! Single source of truth for widget-specific RGBA tokens mapped through [`srgb_rgba`].

use rune::Color;
use shell_widget_ir::WidgetRenderMode;

use super::core::{lerp_color, srgb_rgba};

type RgbaSpec = ([u8; 3], f32);

#[inline]
fn rc((rgb, a): RgbaSpec) -> Color {
    srgb_rgba(rgb[0], rgb[1], rgb[2], a)
}

#[inline]
fn rp(a: RgbaSpec, b: RgbaSpec) -> (Color, Color) {
    (rc(a), rc(b))
}

#[inline]
fn c(r: u8, g: u8, b: u8, a: f32) -> Color {
    srgb_rgba(r, g, b, a)
}

/// Outer card Liquid Glass / opaque substrate gradient: `(top, bottom)`.
pub fn widget_glass_substrate_gradient(
    is_clear: bool,
    is_tinted: bool,
    dark: bool,
    reduce_transparency: bool,
) -> (Color, Color) {
    let (a, b) = match (reduce_transparency, is_clear, is_tinted, dark) {
        (true, _, true, true) => (([24, 38, 58], 0.96), ([18, 28, 44], 0.96)),
        (true, _, true, false) => (([232, 241, 252], 0.96), ([218, 232, 248], 0.96)),
        (true, true, false, true) => (([28, 30, 38], 0.95), ([22, 24, 31], 0.95)),
        (true, true, false, false) => (([245, 246, 250], 0.96), ([235, 237, 243], 0.96)),
        (true, false, false, true) => (([32, 34, 42], 0.96), ([24, 26, 33], 0.96)),
        (true, false, false, false) => (([248, 249, 252], 0.96), ([238, 240, 246], 0.96)),
        (false, _, true, true) => (([22, 46, 80], 0.76), ([16, 32, 58], 0.70)),
        (false, _, true, false) => (([218, 234, 255], 0.74), ([196, 220, 250], 0.66)),
        (false, true, false, true) => (([28, 30, 38], 0.36), ([20, 22, 30], 0.26)),
        (false, true, false, false) => (([255, 255, 255], 0.56), ([244, 248, 255], 0.40)),
        (false, false, false, true) => (([32, 34, 42], 0.76), ([22, 24, 30], 0.70)),
        (false, false, false, false) => (([255, 255, 255], 0.82), ([242, 246, 252], 0.74)),
    };
    rp(a, b)
}

/// Top-lit hairline rim around widget cards (`Clear` enhances specular rim contrast).
pub fn widget_card_rim_color(is_clear: bool, dark: bool, hovered: bool) -> Color {
    rc(match (is_clear, dark, hovered) {
        (true, true, true) => ([255, 255, 255], 0.42),
        (true, true, false) => ([255, 255, 255], 0.30),
        (true, false, true) => ([255, 255, 255], 0.78),
        (true, false, false) => ([255, 255, 255], 0.62),
        (false, true, true) => ([255, 255, 255], 0.24),
        (false, true, false) => ([255, 255, 255], 0.14),
        (false, false, true) => ([0, 0, 0], 0.16),
        (false, false, false) => ([0, 0, 0], 0.09),
    })
}

/// Directional specular perimeter rim gradient (`top_specular`, `bottom_refraction`).
pub fn widget_card_rim_gradient(
    is_clear: bool,
    is_tinted: bool,
    dark: bool,
    hovered: bool,
    reduce_transparency: bool,
) -> (Color, Color) {
    if reduce_transparency {
        let rgb = if dark { [255, 255, 255] } else { [0, 0, 0] };
        let (ta, ba) = match (dark, hovered) {
            (true, true) => (0.34, 0.18), (true, false) => (0.26, 0.14),
            (false, true) => (0.22, 0.28), (false, false) => (0.16, 0.22),
        };
        return rp((rgb, ta), (rgb, ba));
    }
    let (a, b) = match (is_clear, is_tinted, dark, hovered) {
        (true, _, true, true) => (([255, 255, 255], 0.62), ([255, 255, 255], 0.20)),
        (true, _, true, false) => (([255, 255, 255], 0.46), ([255, 255, 255], 0.14)),
        (true, _, false, true) => (([255, 255, 255], 0.94), ([255, 255, 255], 0.42)),
        (true, _, false, false) => (([255, 255, 255], 0.88), ([255, 255, 255], 0.32)),
        (false, true, true, _) => (([120, 194, 255], 0.44), ([64, 156, 255], 0.12)),
        (false, true, false, _) => (([255, 255, 255], 0.84), ([0, 102, 214], 0.18)),
        (false, false, true, true) => (([255, 255, 255], 0.34), ([255, 255, 255], 0.09)),
        (false, false, true, false) => (([255, 255, 255], 0.22), ([255, 255, 255], 0.05)),
        (false, false, false, true) => (([255, 255, 255], 0.92), ([0, 0, 0], 0.12)),
        (false, false, false, false) => (([255, 255, 255], 0.82), ([0, 0, 0], 0.08)),
    };
    rp(a, b)
}

/// Subtle inner bezel rim for concentric `CardSection` platters (`top`, `bottom`).
pub fn widget_inner_platter_rim(dark: bool, on_dark_bg: bool) -> (Color, Color) {
    if on_dark_bg || dark { rp(([255, 255, 255], 0.14), ([255, 255, 255], 0.04)) }
    else { rp(([255, 255, 255], 0.62), ([0, 0, 0], 0.06)) }
}

/// Clock face palette: `(dial_fill, dial_rim, numeral_col, tick_major, tick_minor, hand_col, second_col, pivot_col)`.
pub fn widget_clock_dial_styled_colors(
    dial_style: &str, dark: bool, is_vibrant: bool,
) -> (Color, Color, Color, Color, Color, Color, Color, Color) {
    let r: [RgbaSpec; 8] = if is_vibrant && !dark {
        [([244, 246, 250], 0.92), ([0, 0, 0], 0.16), ([20, 22, 28], 1.0), ([24, 26, 32], 0.85), ([24, 26, 32], 0.36), ([18, 20, 26], 1.0), ([44, 48, 56], 1.0), ([18, 20, 26], 1.0)]
    } else if is_vibrant {
        [([34, 37, 44], 0.88), ([255, 255, 255], 0.18), ([246, 248, 252], 1.0), ([246, 248, 252], 0.86), ([246, 248, 252], 0.36), ([248, 250, 254], 1.0), ([232, 236, 242], 1.0), ([248, 250, 254], 1.0)]
    } else if dial_style.eq_ignore_ascii_case("porcelain") || (!dial_style.eq_ignore_ascii_case("dark") && !dark) {
        [([248, 249, 252], 0.98), ([0, 0, 0], 0.12), ([22, 24, 30], 1.0), ([28, 30, 38], 0.84), ([28, 30, 38], 0.34), ([20, 22, 28], 1.0), ([255, 149, 0], 1.0), ([20, 22, 28], 1.0)]
    } else {
        [([28, 30, 38], 0.96), ([255, 255, 255], 0.14), ([246, 248, 252], 1.0), ([246, 248, 252], 0.88), ([255, 255, 255], 0.34), ([248, 250, 254], 1.0), ([255, 149, 0], 1.0), ([248, 250, 254], 1.0)]
    };
    (rc(r[0]), rc(r[1]), rc(r[2]), rc(r[3]), rc(r[4]), rc(r[5]), rc(r[6]), rc(r[7]))
}

/// Monthly calendar colors: `(today_circle, today_text, weekend_fg, sun_hdr_fg, day_fg)`.
pub fn widget_calendar_colors(dark: bool, on_dark_bg: bool, is_vibrant: bool) -> (Color, Color, Color, Color, Color) {
    let r: [RgbaSpec; 5] = match (is_vibrant, dark || on_dark_bg) {
        (true, true) => [([246, 248, 252], 1.0), ([20, 22, 28], 1.0), ([222, 226, 234], 1.0), ([210, 216, 226], 1.0), ([246, 248, 252], 1.0)],
        (true, false) => [([20, 22, 28], 1.0), ([248, 250, 254], 1.0), ([68, 74, 86], 1.0), ([62, 68, 78], 1.0), ([18, 20, 26], 1.0)],
        (false, true) => [([255, 69, 58], 1.0), ([255, 255, 255], 1.0), ([210, 216, 228], 1.0), ([255, 92, 84], 1.0), ([246, 248, 252], 1.0)],
        (false, false) => [([255, 59, 48], 1.0), ([255, 255, 255], 1.0), ([92, 98, 112], 1.0), ([196, 26, 26], 1.0), ([22, 24, 30], 1.0)],
    };
    (rc(r[0]), rc(r[1]), rc(r[2]), rc(r[3]), rc(r[4]))
}

/// Weather temperature range bar gradient stops: `(track, cool, mid, warm, dot)`.
pub fn widget_temp_bar_colors(is_vibrant: bool, dark: bool) -> (Color, Color, Color, Color, Color) {
    if is_vibrant {
        let fg = rc(if dark { ([246, 248, 252], 1.0) } else { ([24, 28, 36], 1.0) });
        let tr = rc(if dark { ([255, 255, 255], 0.22) } else { ([0, 0, 0], 0.16) });
        return (tr, fg, fg, fg, fg);
    }
    let track = if dark { c(255, 255, 255, 0.22) } else { c(20, 24, 34, 0.12) };
    (track, c(88, 212, 255, 1.0), c(255, 214, 72, 1.0), c(255, 148, 48, 1.0), c(255, 255, 255, 1.0))
}

/// Apple-style Widget Settings accent color swatch presets `(rgb, id)`.
pub fn widget_settings_accent_palette() -> [([u8; 3], &'static str); 6] {
    [([0, 122, 255], "blue"), ([52, 199, 89], "green"), ([255, 149, 0], "orange"), ([255, 59, 48], "red"), ([175, 82, 222], "purple"), ([90, 200, 250], "cyan")]
}

/// Converts an accent swatch `[r, g, b]` into a full-alpha Rune [`Color`].
pub fn widget_settings_swatch_color(rgb: [u8; 3]) -> Color { c(rgb[0], rgb[1], rgb[2], 1.0) }

/// Full-opacity 3-tier monochrome palette (`Primary`, `Secondary`, `Tertiary`, `PlatterFill`).
pub fn widget_vibrant_monochrome_rgb(dark: bool) -> ([u8; 3], [u8; 3], [u8; 3], [u8; 3]) {
    if dark { ([246, 248, 252], [196, 202, 212], [148, 156, 168], [64, 68, 78]) }
    else { ([18, 20, 26], [62, 68, 78], [92, 98, 110], [216, 222, 232]) }
}

/// Monochromatic accented foreground tokens for `Tinted` mode: `(primary, secondary, accent)`.
pub fn widget_tinted_palette_rgb(dark: bool) -> ([u8; 3], [u8; 3], [u8; 3]) {
    if dark { ([236, 244, 255], [176, 214, 255], [96, 174, 255]) } else { ([12, 34, 68], [18, 72, 148], [0, 92, 196]) }
}

/// FullColor semantic role colors mapped to `(r, g, b, a)` via [`srgb_rgba`].
pub fn widget_semantic_color(role_index: u8, dark: bool, on_dark_bg: bool) -> Color {
    let lf = dark || on_dark_bg;
    rc(match role_index {
        0 => if lf { ([248, 250, 254], 1.0) } else { ([20, 22, 28], 1.0) },
        1 => if lf { ([218, 224, 236], 0.92) } else { ([58, 64, 78], 0.94) },
        2 => if lf { ([182, 190, 206], 0.88) } else { ([74, 80, 96], 0.92) },
        3 => if lf { ([64, 168, 255], 1.0) } else { ([0, 96, 212], 1.0) },
        4 => if lf { ([52, 215, 96], 1.0) } else { ([18, 122, 48], 1.0) },
        5 => if lf { ([255, 180, 48], 1.0) } else { ([164, 82, 0], 1.0) },
        6 => if lf { ([255, 86, 82], 1.0) } else { ([196, 26, 26], 1.0) },
        7 => ([255, 255, 255], 1.0),
        _ => if on_dark_bg { ([255, 255, 255], 0.14) } else if dark { ([255, 255, 255], 0.11) } else { ([0, 0, 0], 0.06) },
    })
}

/// Convenience helper for calibrated solid/gradient WidgetBackground sRGB colors.
pub fn widget_rgb_alpha(rgb: [u8; 3], a: f32) -> Color { c(rgb[0], rgb[1], rgb[2], a) }

/// Smart Stack floating dot indicator colors (active/inactive).
pub fn widget_stack_dot_color(active: bool, dark: bool) -> Color {
    rc(match (active, dark) {
        (true, true) => ([255, 255, 255], 0.96), (true, false) => ([24, 28, 36], 0.92),
        (false, true) => ([255, 255, 255], 0.38), (false, false) => ([24, 28, 36], 0.32),
    })
}

/// Drag-to-merge concentric target halo border and glow fill.
pub fn widget_merge_halo_colors() -> (Color, Color) { rp(([40, 168, 255], 0.85), ([40, 168, 255], 0.14)) }

/// Soft neutral skeleton bar color.
pub fn widget_skeleton_fill(dark: bool) -> Color { rc(if dark { ([255, 255, 255], 0.13) } else { ([0, 0, 0], 0.09) }) }

/// Dev Mode status pill colors: `(fill, border, text)` for `Ok`, `Warn`, `Error`.
pub fn widget_dev_pill_colors(level: u8) -> (Color, Color, Color) {
    let r = match level {
        0 => [([20, 44, 30], 0.90), ([52, 215, 96], 0.68), ([128, 245, 158], 1.0)],
        1 => [([52, 36, 14], 0.92), ([255, 179, 64], 0.78), ([255, 212, 120], 1.0)],
        _ => [([58, 18, 22], 0.94), ([255, 82, 82], 0.85), ([255, 178, 178], 1.0)],
    };
    (rc(r[0]), rc(r[1]), rc(r[2]))
}

/// Dev Mode wireframe + safe-margin + R22 caliper overlay colors.
pub fn widget_dev_overlay_colors() -> (Color, Color, Color, Color) {
    (c(0, 210, 255, 0.85), c(255, 168, 40, 0.85), c(92, 240, 156, 0.82), c(255, 68, 96, 0.92))
}

/// Apple iOS/macOS Edit Stack green switch fill and red circular minus button fill.
pub fn widget_stack_editor_controls() -> (Color, Color, Color) {
    (c(52, 199, 89, 1.0), c(255, 59, 48, 1.0), c(255, 255, 255, 1.0))
}

/// Translucent card elevation shadow color matching desktop dark/light polarity and drag state.
pub fn widget_card_shadow_color(dark: bool, dragging: bool) -> Color {
    c(0, 0, 0, match (dark, dragging) { (true, true) => 0.48, (true, false) => 0.34, (false, true) => 0.24, (false, false) => 0.15 })
}

/// Named photo palette presets (`Theme ID -> (top, bottom)`).
pub fn widget_photo_palette_gradient(theme_id: &str) -> (Color, Color) {
    let (t, b) = match theme_id {
        "sunset" => ([234, 108, 72], [128, 42, 92]), "alpine" => ([58, 126, 196], [24, 52, 96]),
        "forest" => ([44, 134, 96], [18, 62, 52]), _ => ([88, 96, 178], [32, 42, 88]),
    };
    rp((t, 1.0), (b, 1.0))
}

/// Liquid Glass outer housing (`bg_top`, `bg_bot`, `rim_top`, `rim_bot`) during relay slide.
pub fn widget_stack_relay_shell_colors(dark: bool, reduce_transparency: bool) -> (Color, Color, Color, Color) {
    let r = match (reduce_transparency, dark) {
        (true, true) => [([24, 26, 34], 0.98), ([18, 20, 26], 0.98), ([255, 255, 255], 0.34), ([255, 255, 255], 0.16)],
        (true, false) => [([234, 238, 246], 0.98), ([220, 226, 236], 0.98), ([255, 255, 255], 0.90), ([0, 0, 0], 0.14)],
        (false, true) => [([44, 48, 60], 0.72), ([24, 27, 36], 0.64), ([255, 255, 255], 0.56), ([255, 255, 255], 0.18)],
        (false, false) => [([255, 255, 255], 0.74), ([224, 232, 244], 0.60), ([255, 255, 255], 0.96), ([0, 0, 0], 0.16)],
    };
    (rc(r[0]), rc(r[1]), rc(r[2]), rc(r[3]))
}

/// Translucent desktop drop-slot preview outline & tint `(fill, border)`.
pub fn widget_drop_slot_colors(dark: bool) -> (Color, Color) {
    if dark { rp(([64, 168, 255], 0.16), ([100, 194, 255], 0.84)) } else { rp(([0, 122, 255], 0.14), ([0, 122, 255], 0.80)) }
}

/// Top-to-bottom readability scrim overlaid on local photo backgrounds (`scrim_alpha` bottom).
pub fn widget_photo_scrim_gradient(scrim_alpha: f32) -> (Color, Color) {
    rp(([8, 10, 16], (scrim_alpha * 0.24).clamp(0.05, 0.30)), ([8, 10, 16], scrim_alpha.clamp(0.25, 0.78)))
}

/// Edit Stack glass well colors: `(well_top, well_bot, rim_top, rim_bot, badge_bg, badge_icon)`.
pub fn widget_stack_carousel_chrome(dark: bool, reduce_transparency: bool) -> (Color, Color, Color, Color, Color, Color) {
    let r = match (reduce_transparency, dark) {
        (true, true) => [([32, 35, 44], 0.96), ([24, 26, 34], 0.96), ([255, 255, 255], 0.30), ([255, 255, 255], 0.14), ([162, 168, 180], 0.96), ([18, 20, 26], 1.0)],
        (true, false) => [([232, 236, 244], 0.96), ([218, 224, 234], 0.96), ([255, 255, 255], 0.88), ([0, 0, 0], 0.14), ([180, 186, 198], 0.96), ([20, 22, 28], 1.0)],
        (false, true) => [([255, 255, 255], 0.11), ([255, 255, 255], 0.05), ([255, 255, 255], 0.44), ([255, 255, 255], 0.14), ([182, 188, 198], 0.88), ([20, 22, 28], 0.96)],
        (false, false) => [([255, 255, 255], 0.62), ([232, 238, 248], 0.44), ([255, 255, 255], 0.92), ([0, 0, 0], 0.12), ([204, 210, 220], 0.92), ([20, 22, 28], 0.96)],
    };
    (rc(r[0]), rc(r[1]), rc(r[2]), rc(r[3]), rc(r[4]), rc(r[5]))
}

/// Widget Gallery showcase pedestal card tokens: `(bg, border, selected_ring)`.
pub fn widget_gallery_pedestal_colors(dark: bool, reduce_transparency: bool) -> (Color, Color, Color) {
    let r = match (reduce_transparency, dark) {
        (true, true) => [([36, 39, 48], 0.96), ([255, 255, 255], 0.14), ([10, 132, 255], 0.85)],
        (true, false) => [([242, 245, 250], 0.98), ([0, 0, 0], 0.12), ([0, 122, 255], 0.85)],
        (false, true) => [([255, 255, 255], 0.06), ([255, 255, 255], 0.12), ([64, 168, 255], 0.78)],
        (false, false) => [([255, 255, 255], 0.56), ([0, 0, 0], 0.08), ([0, 122, 255], 0.78)],
    };
    (rc(r[0]), rc(r[1]), rc(r[2]))
}

/// Interactive button states: `(rest_border, hover_fill, press_fill, hover_border, press_border)`.
pub fn widget_button_interaction_colors(dark: bool, on_dark_bg: bool, accent_col: Option<Color>) -> (Color, Color, Color, Color, Color) {
    if dark || on_dark_bg {
        let (bh, bp) = (c(255, 255, 255, 0.24), c(255, 255, 255, 0.34));
        let (hf, pf) = accent_col.map_or((bh, bp), |a| (lerp_color(bh, a.alpha(0.32), 0.38), lerp_color(bp, a.alpha(0.46), 0.42)));
        (c(255, 255, 255, 0.14), hf, pf, c(255, 255, 255, 0.44), c(255, 255, 255, 0.62))
    } else {
        let (bh, bp) = (c(0, 0, 0, 0.12), c(0, 0, 0, 0.19));
        let (hf, pf) = accent_col.map_or((bh, bp), |a| (lerp_color(bh, a.alpha(0.18), 0.40), lerp_color(bp, a.alpha(0.28), 0.44)));
        (c(0, 0, 0, 0.09), hf, pf, c(0, 0, 0, 0.24), c(0, 0, 0, 0.36))
    }
}

/// Interactive toggle row hover/press colors: `(hover_fill, press_fill, hover_border)`.
pub fn widget_toggle_interaction_colors(dark: bool, on_dark_bg: bool) -> (Color, Color, Color) {
    let (rgb, (a, b, d)) = if dark || on_dark_bg { ([255, 255, 255], (0.13, 0.22, 0.26)) } else { ([0, 0, 0], (0.08, 0.15, 0.18)) };
    (c(rgb[0], rgb[1], rgb[2], a), c(rgb[0], rgb[1], rgb[2], b), c(rgb[0], rgb[1], rgb[2], d))
}

/// Complete Apple Notes widget header band & paper interaction palette.
#[derive(Clone, Copy)]
pub struct NotesHeaderColors {
    pub bg_top: Color, pub bg_bottom: Color, pub ink: Color, pub icon_ink: Color,
    pub btn_hover: Color, pub btn_press: Color, pub sep: Color, pub sep_focused: Color,
    pub pill_bg: Color, pub body_hover: Color, pub body_focused: Color, pub caret: Color, pub text_shadow: Color,
}

/// Returns the `(bg_top, bg_bottom)` sRGB stops of the FullColor Apple Notes header band.
pub fn widget_notes_fullcolor_header_rgb(dark: bool) -> ([u8; 3], [u8; 3]) {
    if dark { ([246, 192, 18], [228, 166, 0]) } else { ([249, 196, 22], [233, 171, 0]) }
}

/// Returns the Apple Notes header band & paper interaction palette for `mode`, `dark`, and `primary_ink`.
pub fn widget_notes_header_colors(mode: WidgetRenderMode, dark: bool, primary_ink: Color) -> NotesHeaderColors {
    if mode != WidgetRenderMode::FullColor {
        let rgb = if dark { [255, 255, 255] } else { [0, 0, 0] };
        let al = if dark { [0.13, 0.07, 0.18, 0.28, 0.20, 0.16, 0.03, 0.05] } else { [0.07, 0.04, 0.10, 0.17, 0.12, 0.08, 0.03, 0.05] };
        let mk = |i: usize| c(rgb[0], rgb[1], rgb[2], al[i]);
        return NotesHeaderColors {
            bg_top: mk(0), bg_bottom: mk(1), ink: primary_ink, icon_ink: primary_ink.alpha((primary_ink.a * 0.86).clamp(0.0, 1.0)),
            btn_hover: mk(2), btn_press: mk(3), sep: mk(4), sep_focused: primary_ink,
            pill_bg: mk(5), body_hover: mk(6), body_focused: mk(7), caret: primary_ink, text_shadow: Color::TRANSPARENT,
        };
    }
    let (top_rgb, bot_rgb) = widget_notes_fullcolor_header_rgb(dark);
    let (sep_rgb, sep_a, sep_f, caret, bh_rgb, bh_a, bf_a) = if dark {
        ([246, 192, 18], 0.36, [255, 212, 42], [255, 212, 42], [246, 192, 18], 0.03, 0.06)
    } else {
        ([204, 152, 8], 0.42, [233, 171, 0], [224, 162, 0], [249, 196, 22], 0.04, 0.07)
    };
    NotesHeaderColors {
        bg_top: c(top_rgb[0], top_rgb[1], top_rgb[2], 1.0), bg_bottom: c(bot_rgb[0], bot_rgb[1], bot_rgb[2], 1.0),
        ink: c(255, 255, 255, 1.0), icon_ink: c(255, 255, 255, 0.95),
        btn_hover: c(0, 0, 0, 0.12), btn_press: c(0, 0, 0, 0.22),
        sep: c(sep_rgb[0], sep_rgb[1], sep_rgb[2], sep_a), sep_focused: c(sep_f[0], sep_f[1], sep_f[2], 1.0),
        pill_bg: c(0, 0, 0, 0.16), body_hover: c(bh_rgb[0], bh_rgb[1], bh_rgb[2], bh_a), body_focused: c(bh_rgb[0], bh_rgb[1], bh_rgb[2], bf_a),
        caret: c(caret[0], caret[1], caret[2], 1.0), text_shadow: c(0, 0, 0, 0.16),
    }
}

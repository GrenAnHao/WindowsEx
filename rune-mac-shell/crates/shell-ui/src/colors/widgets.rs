//! Centralized sRGB color palettes for desktop widgets across all 4 Apple HIG rendering
//! modes (`FullColor`, `Vibrant`, `Clear`, `Tinted`), Smart Stack highlights, Dev Mode calipers,
//! and WCAG contrast verification helpers.

use rune::Color;
use shell_widget_ir::WidgetRenderMode;

use super::core::{lerp_color, srgb_rgba};

/// Returns `(top, bottom)` gradient colors for widget glass substrates by render mode,
/// theme polarity, and `Reduce Transparency` accessibility setting.
pub fn widget_glass_substrate_gradient(
    is_clear: bool,
    is_tinted: bool,
    dark: bool,
    reduce_transparency: bool,
) -> (Color, Color) {
    if reduce_transparency {
        return match (is_clear, is_tinted, dark) {
            (_, true, true) => (srgb_rgba(24, 38, 58, 0.96), srgb_rgba(18, 28, 44, 0.96)),
            (_, true, false) => (srgb_rgba(232, 241, 252, 0.96), srgb_rgba(218, 232, 248, 0.96)),
            (true, false, true) => (srgb_rgba(28, 30, 38, 0.95), srgb_rgba(22, 24, 31, 0.95)),
            (true, false, false) => (srgb_rgba(245, 246, 250, 0.96), srgb_rgba(235, 237, 243, 0.96)),
            (false, false, true) => (srgb_rgba(32, 34, 42, 0.96), srgb_rgba(24, 26, 33, 0.96)),
            (false, false, false) => (srgb_rgba(248, 249, 252, 0.96), srgb_rgba(238, 240, 246, 0.96)),
        };
    }
    match (is_clear, is_tinted, dark) {
        (_, true, true) => (srgb_rgba(22, 46, 80, 0.76), srgb_rgba(16, 32, 58, 0.70)),
        (_, true, false) => (srgb_rgba(218, 234, 255, 0.74), srgb_rgba(196, 220, 250, 0.66)),
        (true, false, true) => (srgb_rgba(28, 30, 38, 0.36), srgb_rgba(20, 22, 30, 0.26)),
        (true, false, false) => (srgb_rgba(255, 255, 255, 0.56), srgb_rgba(244, 248, 255, 0.40)),
        (false, false, true) => (srgb_rgba(32, 34, 42, 0.76), srgb_rgba(22, 24, 30, 0.70)),
        (false, false, false) => (srgb_rgba(255, 255, 255, 0.82), srgb_rgba(242, 246, 252, 0.74)),
    }
}

/// Top-lit hairline rim around widget cards (`Clear` enhances specular rim contrast).
pub fn widget_card_rim_color(is_clear: bool, dark: bool, hovered: bool) -> Color {
    match (is_clear, dark, hovered) {
        (true, true, true) => srgb_rgba(255, 255, 255, 0.42),
        (true, true, false) => srgb_rgba(255, 255, 255, 0.30),
        (true, false, true) => srgb_rgba(255, 255, 255, 0.78),
        (true, false, false) => srgb_rgba(255, 255, 255, 0.62),
        (false, true, true) => srgb_rgba(255, 255, 255, 0.24),
        (false, true, false) => srgb_rgba(255, 255, 255, 0.14),
        (false, false, true) => srgb_rgba(0, 0, 0, 0.16),
        (false, false, false) => srgb_rgba(0, 0, 0, 0.09),
    }
}

/// Directional `(top, bottom)` Liquid Glass specular bezel rim gradient for widget cards.
pub fn widget_card_rim_gradient(
    is_clear: bool,
    is_tinted: bool,
    dark: bool,
    hovered: bool,
    reduce_transparency: bool,
) -> (Color, Color) {
    if reduce_transparency {
        return if dark {
            let top_a = if hovered { 0.34 } else { 0.26 };
            let bot_a = if hovered { 0.18 } else { 0.14 };
            (srgb_rgba(255, 255, 255, top_a), srgb_rgba(255, 255, 255, bot_a))
        } else {
            let top_a = if hovered { 0.22 } else { 0.16 };
            let bot_a = if hovered { 0.28 } else { 0.22 };
            (srgb_rgba(0, 0, 0, top_a), srgb_rgba(0, 0, 0, bot_a))
        };
    }
    match (is_clear, is_tinted, dark, hovered) {
        (true, _, true, true) => (srgb_rgba(255, 255, 255, 0.62), srgb_rgba(255, 255, 255, 0.20)),
        (true, _, true, false) => (srgb_rgba(255, 255, 255, 0.46), srgb_rgba(255, 255, 255, 0.14)),
        (true, _, false, true) => (srgb_rgba(255, 255, 255, 0.94), srgb_rgba(255, 255, 255, 0.42)),
        (true, _, false, false) => (srgb_rgba(255, 255, 255, 0.88), srgb_rgba(255, 255, 255, 0.32)),
        (false, true, true, _) => (srgb_rgba(120, 194, 255, 0.44), srgb_rgba(64, 156, 255, 0.12)),
        (false, true, false, _) => (srgb_rgba(255, 255, 255, 0.84), srgb_rgba(0, 102, 214, 0.18)),
        (false, false, true, true) => {
            (srgb_rgba(255, 255, 255, 0.34), srgb_rgba(255, 255, 255, 0.09))
        }
        (false, false, true, false) => {
            (srgb_rgba(255, 255, 255, 0.22), srgb_rgba(255, 255, 255, 0.05))
        }
        (false, false, false, true) => (srgb_rgba(255, 255, 255, 0.92), srgb_rgba(0, 0, 0, 0.12)),
        (false, false, false, false) => (srgb_rgba(255, 255, 255, 0.82), srgb_rgba(0, 0, 0, 0.08)),
    }
}

/// Delicate `(top, bottom)` inner glass rim gradient for concentric `R8` `CardSection` platters.
pub fn widget_inner_platter_rim(dark: bool, on_dark_bg: bool) -> (Color, Color) {
    if on_dark_bg || dark {
        (srgb_rgba(255, 255, 255, 0.14), srgb_rgba(255, 255, 255, 0.04))
    } else {
        (srgb_rgba(255, 255, 255, 0.62), srgb_rgba(0, 0, 0, 0.06))
    }
}

/// Analog clock dial colors: `(dial_fill, dial_rim, second_hand_orange, pivot_cap)`.
pub fn widget_clock_dial_colors(dark: bool, is_vibrant: bool) -> (Color, Color, Color, Color) {
    let (dial_fill, dial_rim, _, _, _, _, second_col, pivot) =
        widget_clock_dial_styled_colors("auto", dark, is_vibrant);
    (dial_fill, dial_rim, second_col, pivot)
}

/// Full clock face palette supporting `"dark"`, `"porcelain"`, or `"auto"` dial styles:
/// `(dial_fill, dial_rim, numeral_col, tick_major, tick_minor, hand_col, second_col, pivot_col)`.
pub fn widget_clock_dial_styled_colors(
    dial_style: &str,
    dark: bool,
    is_vibrant: bool,
) -> (Color, Color, Color, Color, Color, Color, Color, Color) {
    if is_vibrant {
        let light_dial = !dark;
        if light_dial {
            return (
                srgb_rgba(244, 246, 250, 0.92),
                srgb_rgba(0, 0, 0, 0.16),
                srgb_rgba(20, 22, 28, 1.0),
                srgb_rgba(24, 26, 32, 0.85),
                srgb_rgba(24, 26, 32, 0.36),
                srgb_rgba(18, 20, 26, 1.0),
                srgb_rgba(44, 48, 56, 1.0),
                srgb_rgba(18, 20, 26, 1.0),
            );
        }
        return (
            srgb_rgba(34, 37, 44, 0.88),
            srgb_rgba(255, 255, 255, 0.18),
            srgb_rgba(246, 248, 252, 1.0),
            srgb_rgba(246, 248, 252, 0.86),
            srgb_rgba(246, 248, 252, 0.36),
            srgb_rgba(248, 250, 254, 1.0),
            srgb_rgba(232, 236, 242, 1.0),
            srgb_rgba(248, 250, 254, 1.0),
        );
    }

    let porcelain = dial_style.eq_ignore_ascii_case("porcelain")
        || (!dial_style.eq_ignore_ascii_case("dark") && !dark);
    if porcelain {
        (
            srgb_rgba(248, 249, 252, 0.98),
            srgb_rgba(0, 0, 0, 0.12),
            srgb_rgba(22, 24, 30, 1.0),
            srgb_rgba(28, 30, 38, 0.84),
            srgb_rgba(28, 30, 38, 0.34),
            srgb_rgba(20, 22, 28, 1.0),
            srgb_rgba(255, 149, 0, 1.0),
            srgb_rgba(20, 22, 28, 1.0),
        )
    } else {
        (
            srgb_rgba(28, 30, 38, 0.96),
            srgb_rgba(255, 255, 255, 0.14),
            srgb_rgba(246, 248, 252, 1.0),
            srgb_rgba(246, 248, 252, 0.88),
            srgb_rgba(255, 255, 255, 0.34),
            srgb_rgba(248, 250, 254, 1.0),
            srgb_rgba(255, 149, 0, 1.0),
            srgb_rgba(248, 250, 254, 1.0),
        )
    }
}

/// Monthly calendar grid palette: `(today_circle, today_text, weekend_text, weekday_header, day_text)`.
pub fn widget_calendar_colors(
    dark: bool,
    on_dark_bg: bool,
    is_vibrant: bool,
) -> (Color, Color, Color, Color, Color) {
    let light_fg = dark || on_dark_bg;
    if is_vibrant {
        return if light_fg {
            (
                srgb_rgba(246, 248, 252, 1.0),
                srgb_rgba(20, 22, 28, 1.0),
                srgb_rgba(196, 202, 212, 1.0),
                srgb_rgba(210, 216, 226, 1.0),
                srgb_rgba(246, 248, 252, 1.0),
            )
        } else {
            (
                srgb_rgba(20, 22, 28, 1.0),
                srgb_rgba(248, 250, 254, 1.0),
                srgb_rgba(68, 74, 86, 1.0),
                srgb_rgba(62, 68, 78, 1.0),
                srgb_rgba(18, 20, 26, 1.0),
            )
        };
    }
    if light_fg {
        (
            srgb_rgba(255, 69, 58, 1.0),
            srgb_rgba(255, 255, 255, 1.0),
            srgb_rgba(186, 194, 208, 0.94),
            srgb_rgba(255, 92, 84, 1.0),
            srgb_rgba(246, 248, 252, 1.0),
        )
    } else {
        (
            srgb_rgba(255, 59, 48, 1.0),
            srgb_rgba(255, 255, 255, 1.0),
            srgb_rgba(92, 98, 112, 1.0),
            srgb_rgba(196, 26, 26, 1.0),
            srgb_rgba(22, 24, 30, 1.0),
        )
    }
}

/// Apple Weather temperature range bar palette: `(track_bg, cool_start, mid_yellow, warm_end, current_dot)`.
pub fn widget_temp_bar_colors(is_vibrant: bool, dark: bool) -> (Color, Color, Color, Color, Color) {
    if is_vibrant {
        let fg = if dark {
            srgb_rgba(246, 248, 252, 1.0)
        } else {
            srgb_rgba(24, 28, 36, 1.0)
        };
        let track = if dark {
            srgb_rgba(255, 255, 255, 0.22)
        } else {
            srgb_rgba(0, 0, 0, 0.16)
        };
        return (track, fg, fg, fg, fg);
    }
    (
        srgb_rgba(255, 255, 255, 0.22),
        srgb_rgba(88, 212, 255, 1.0),
        srgb_rgba(255, 214, 72, 1.0),
        srgb_rgba(255, 148, 48, 1.0),
        srgb_rgba(255, 255, 255, 1.0),
    )
}

/// Widget settings sheet card colors: `(tint_blue, section_bg, input_bg, swatch_colors...)`.
pub fn widget_settings_accent_palette() -> [([u8; 3], &'static str); 6] {
    [
        ([0, 122, 255], "blue"),
        ([52, 199, 89], "green"),
        ([255, 149, 0], "orange"),
        ([255, 59, 48], "red"),
        ([175, 82, 222], "purple"),
        ([90, 200, 250], "cyan"),
    ]
}

/// Helper converting an RGB triplet to an opaque Rune `Color` for settings swatches.
pub fn widget_settings_swatch_color(rgb: [u8; 3]) -> Color {
    srgb_rgba(rgb[0], rgb[1], rgb[2], 1.0)
}

/// Full-opacity 3-tier monochrome palette (`Primary`, `Secondary`, `PlatterFill`) used in
/// `Vibrant` desktop mode so foreground stays crisp (`alpha = 1.0`, `>= 4.5:1` contrast).
pub fn widget_vibrant_monochrome_rgb(dark: bool) -> ([u8; 3], [u8; 3], [u8; 3], [u8; 3]) {
    if dark {
        (
            [246, 248, 252], // Primary
            [196, 202, 212], // Secondary
            [148, 156, 168], // Tertiary
            [64, 68, 78],    // PlatterFill (opaque neutral surface)
        )
    } else {
        (
            [18, 20, 26],    // Primary
            [62, 68, 78],    // Secondary
            [92, 98, 110],   // Tertiary
            [216, 222, 232], // PlatterFill (opaque neutral surface)
        )
    }
}

/// Monochromatic accented foreground tokens for `Tinted` rendering mode (`alpha = 1.0` text,
/// WCAG AA `>= 4.5:1` across both dark and light glass substrates).
pub fn widget_tinted_palette_rgb(dark: bool) -> ([u8; 3], [u8; 3], [u8; 3]) {
    if dark {
        ([236, 244, 255], [176, 214, 255], [96, 174, 255])
    } else {
        ([12, 34, 68], [18, 72, 148], [0, 92, 196])
    }
}

/// FullColor semantic role colors mapped to `(r, g, b, a)` via [`srgb_rgba`].
pub fn widget_semantic_color(
    role_index: u8,
    dark: bool,
    on_dark_bg: bool,
) -> Color {
    let light_fg = dark || on_dark_bg;
    match role_index {
        // 0: Primary
        0 => {
            if light_fg {
                srgb_rgba(248, 250, 254, 1.0)
            } else {
                srgb_rgba(20, 22, 28, 1.0)
            }
        }
        // 1: Secondary
        1 => {
            if light_fg {
                srgb_rgba(218, 224, 236, 0.92)
            } else {
                srgb_rgba(58, 64, 78, 0.94)
            }
        }
        // 2: Tertiary
        2 => {
            if light_fg {
                srgb_rgba(182, 190, 206, 0.88)
            } else {
                srgb_rgba(74, 80, 96, 0.92)
            }
        }
        // 3: Accent
        3 => {
            if light_fg {
                srgb_rgba(64, 168, 255, 1.0)
            } else {
                srgb_rgba(0, 96, 212, 1.0)
            }
        }
        // 4: Positive
        4 => {
            if light_fg {
                srgb_rgba(52, 215, 96, 1.0)
            } else {
                srgb_rgba(18, 122, 48, 1.0)
            }
        }
        // 5: Warning
        5 => {
            if light_fg {
                srgb_rgba(255, 180, 48, 1.0)
            } else {
                srgb_rgba(164, 82, 0, 1.0)
            }
        }
        // 6: Critical
        6 => {
            if light_fg {
                srgb_rgba(255, 86, 82, 1.0)
            } else {
                srgb_rgba(196, 26, 26, 1.0)
            }
        }
        // 7: OnColor
        7 => srgb_rgba(255, 255, 255, 1.0),
        // 8+: PlatterFill
        _ => {
            if on_dark_bg {
                srgb_rgba(255, 255, 255, 0.14)
            } else if dark {
                srgb_rgba(255, 255, 255, 0.11)
            } else {
                srgb_rgba(0, 0, 0, 0.06)
            }
        }
    }
}

/// Converts an 8-bit sRGB `[r, g, b]` triple and alpha to linear-light `Color`.
#[inline]
pub fn widget_rgb_alpha(rgb: [u8; 3], a: f32) -> Color {
    srgb_rgba(rgb[0], rgb[1], rgb[2], a)
}

/// Smart Stack floating dot indicator colors (active/inactive), drag-to-merge glow ring, and
/// fault/skeleton platter shades.
pub fn widget_stack_dot_color(active: bool, dark: bool) -> Color {
    match (active, dark) {
        (true, true) => srgb_rgba(255, 255, 255, 0.96),
        (true, false) => srgb_rgba(24, 28, 36, 0.92),
        (false, true) => srgb_rgba(255, 255, 255, 0.38),
        (false, false) => srgb_rgba(24, 28, 36, 0.32),
    }
}

/// Drag-to-merge concentric target halo border and glow fill.
pub fn widget_merge_halo_colors() -> (Color, Color) {
    (srgb_rgba(40, 168, 255, 0.85), srgb_rgba(40, 168, 255, 0.14))
}

/// Soft neutral skeleton bar color.
pub fn widget_skeleton_fill(dark: bool) -> Color {
    if dark {
        srgb_rgba(255, 255, 255, 0.13)
    } else {
        srgb_rgba(0, 0, 0, 0.09)
    }
}

/// Dev Mode status pill colors: `(fill, border, text)` for `Ok`, `Warn`, `Error`.
pub fn widget_dev_pill_colors(level: u8) -> (Color, Color, Color) {
    match level {
        // 0: OK
        0 => (
            srgb_rgba(20, 44, 30, 0.90),
            srgb_rgba(52, 215, 96, 0.68),
            srgb_rgba(128, 245, 158, 1.0),
        ),
        // 1: UI WARN
        1 => (
            srgb_rgba(52, 36, 14, 0.92),
            srgb_rgba(255, 179, 64, 0.78),
            srgb_rgba(255, 212, 120, 1.0),
        ),
        // 2+: Compile ERR / Runtime TRAP
        _ => (
            srgb_rgba(58, 18, 22, 0.94),
            srgb_rgba(255, 82, 82, 0.85),
            srgb_rgba(255, 178, 178, 1.0),
        ),
    }
}

/// Dev Mode optical concentric caliper, wireframe box, and 2Hz diagnostic flash colors.
pub fn widget_dev_overlay_colors() -> (Color, Color, Color, Color) {
    (
        srgb_rgba(0, 210, 255, 0.85),   // Outer R22 caliper arc
        srgb_rgba(255, 168, 40, 0.85),  // Safe margin P14 box
        srgb_rgba(92, 240, 156, 0.82),  // Inner R8 + Element wireframe
        srgb_rgba(255, 68, 96, 0.92),   // 2Hz diagnostic flash highlight
    )
}

/// Apple iOS/macOS Edit Stack green switch fill and red circular minus button fill.
pub fn widget_stack_editor_controls() -> (Color, Color, Color) {
    (
        srgb_rgba(52, 199, 89, 1.0),  // Apple Green toggle active
        srgb_rgba(255, 59, 48, 1.0),  // Destructive circular minus
        srgb_rgba(255, 255, 255, 1.0),
    )
}

/// Translucent card elevation shadow color matching desktop dark/light polarity and drag state.
pub fn widget_card_shadow_color(dark: bool, dragging: bool) -> Color {
    match (dark, dragging) {
        (true, true) => srgb_rgba(0, 0, 0, 0.48),
        (true, false) => srgb_rgba(0, 0, 0, 0.34),
        (false, true) => srgb_rgba(0, 0, 0, 0.24),
        (false, false) => srgb_rgba(0, 0, 0, 0.15),
    }
}

/// Named photo palette presets (`Theme ID -> (top, bottom)`) declared safely via `WidgetBackground`.
pub fn widget_photo_palette_gradient(theme_id: &str) -> (Color, Color) {
    match theme_id {
        "sunset" => (srgb_rgba(234, 108, 72, 1.0), srgb_rgba(128, 42, 92, 1.0)),
        "alpine" => (srgb_rgba(58, 126, 196, 1.0), srgb_rgba(24, 52, 96, 1.0)),
        "forest" => (srgb_rgba(44, 134, 96, 1.0), srgb_rgba(18, 62, 52, 1.0)),
        _ => (srgb_rgba(88, 96, 178, 1.0), srgb_rgba(32, 42, 88, 1.0)),
    }
}

/// Liquid Glass outer housing (`bg_top`, `bg_bot`, `rim_top`, `rim_bot`) revealed while two
/// Smart Stack cards perform a vertical relay slide transition.
pub fn widget_stack_relay_shell_colors(
    dark: bool,
    reduce_transparency: bool,
) -> (Color, Color, Color, Color) {
    if reduce_transparency {
        return if dark {
            (
                srgb_rgba(24, 26, 34, 0.98),
                srgb_rgba(18, 20, 26, 0.98),
                srgb_rgba(255, 255, 255, 0.34),
                srgb_rgba(255, 255, 255, 0.16),
            )
        } else {
            (
                srgb_rgba(234, 238, 246, 0.98),
                srgb_rgba(220, 226, 236, 0.98),
                srgb_rgba(255, 255, 255, 0.90),
                srgb_rgba(0, 0, 0, 0.14),
            )
        };
    }
    if dark {
        (
            srgb_rgba(44, 48, 60, 0.72),
            srgb_rgba(24, 27, 36, 0.64),
            srgb_rgba(255, 255, 255, 0.56),
            srgb_rgba(255, 255, 255, 0.18),
        )
    } else {
        (
            srgb_rgba(255, 255, 255, 0.74),
            srgb_rgba(224, 232, 244, 0.60),
            srgb_rgba(255, 255, 255, 0.96),
            srgb_rgba(0, 0, 0, 0.16),
        )
    }
}

/// Desktop grid drop-slot ghost colors `(fill, border)` shown when dragging a widget out of the
/// Gallery or Stack Editor.
pub fn widget_drop_slot_colors(dark: bool) -> (Color, Color) {
    if dark {
        (srgb_rgba(64, 168, 255, 0.16), srgb_rgba(100, 194, 255, 0.84))
    } else {
        (srgb_rgba(0, 122, 255, 0.14), srgb_rgba(0, 122, 255, 0.80))
    }
}

/// Top-to-bottom readability scrim overlaid on local photo backgrounds (`scrim_alpha` bottom).
pub fn widget_photo_scrim_gradient(scrim_alpha: f32) -> (Color, Color) {
    let top_a = (scrim_alpha * 0.24).clamp(0.05, 0.30);
    let bot_a = scrim_alpha.clamp(0.25, 0.78);
    (srgb_rgba(8, 10, 16, top_a), srgb_rgba(8, 10, 16, bot_a))
}

/// Apple-style visual Edit Stack glass well colors:
/// `(well_top, well_bot, rim_top, rim_bot, badge_bg, badge_icon)`.
pub fn widget_stack_carousel_chrome(
    dark: bool,
    reduce_transparency: bool,
) -> (Color, Color, Color, Color, Color, Color) {
    if reduce_transparency {
        return if dark {
            (
                srgb_rgba(32, 35, 44, 0.96),
                srgb_rgba(24, 26, 34, 0.96),
                srgb_rgba(255, 255, 255, 0.30),
                srgb_rgba(255, 255, 255, 0.14),
                srgb_rgba(162, 168, 180, 0.96),
                srgb_rgba(18, 20, 26, 1.0),
            )
        } else {
            (
                srgb_rgba(232, 236, 244, 0.96),
                srgb_rgba(218, 224, 234, 0.96),
                srgb_rgba(255, 255, 255, 0.88),
                srgb_rgba(0, 0, 0, 0.14),
                srgb_rgba(180, 186, 198, 0.96),
                srgb_rgba(20, 22, 28, 1.0),
            )
        };
    }
    if dark {
        (
            srgb_rgba(255, 255, 255, 0.11),
            srgb_rgba(255, 255, 255, 0.05),
            srgb_rgba(255, 255, 255, 0.44),
            srgb_rgba(255, 255, 255, 0.14),
            srgb_rgba(182, 188, 198, 0.88),
            srgb_rgba(20, 22, 28, 0.96),
        )
    } else {
        (
            srgb_rgba(255, 255, 255, 0.62),
            srgb_rgba(232, 238, 248, 0.44),
            srgb_rgba(255, 255, 255, 0.92),
            srgb_rgba(0, 0, 0, 0.12),
            srgb_rgba(204, 210, 220, 0.92),
            srgb_rgba(20, 22, 28, 0.96),
        )
    }
}

/// Widget Gallery showcase pedestal `(fill, border, highlight_border)`.
pub fn widget_gallery_pedestal_colors(
    dark: bool,
    reduce_transparency: bool,
) -> (Color, Color, Color) {
    if reduce_transparency {
        return if dark {
            (
                srgb_rgba(36, 39, 48, 0.96),
                srgb_rgba(255, 255, 255, 0.14),
                srgb_rgba(10, 132, 255, 0.85),
            )
        } else {
            (
                srgb_rgba(242, 245, 250, 0.98),
                srgb_rgba(0, 0, 0, 0.12),
                srgb_rgba(0, 122, 255, 0.85),
            )
        };
    }
    if dark {
        (
            srgb_rgba(255, 255, 255, 0.06),
            srgb_rgba(255, 255, 255, 0.12),
            srgb_rgba(64, 168, 255, 0.78),
        )
    } else {
        (
            srgb_rgba(255, 255, 255, 0.56),
            srgb_rgba(0, 0, 0, 0.08),
            srgb_rgba(0, 122, 255, 0.78),
        )
    }
}

/// Tactile widget inner button state colors:
/// `(rest_border, hover_fill, press_fill, hover_border, press_border)`.
pub fn widget_button_interaction_colors(
    dark: bool,
    on_dark_bg: bool,
    accent_col: Option<Color>,
) -> (Color, Color, Color, Color, Color) {
    let light_fg = dark || on_dark_bg;
    if light_fg {
        let base_hover = srgb_rgba(255, 255, 255, 0.24);
        let base_press = srgb_rgba(255, 255, 255, 0.34);
        let (hover_fill, press_fill) = match accent_col {
            Some(acc) => (
                lerp_color(base_hover, acc.alpha(0.32), 0.38),
                lerp_color(base_press, acc.alpha(0.46), 0.42),
            ),
            None => (base_hover, base_press),
        };
        (
            srgb_rgba(255, 255, 255, 0.14),
            hover_fill,
            press_fill,
            srgb_rgba(255, 255, 255, 0.44),
            srgb_rgba(255, 255, 255, 0.62),
        )
    } else {
        let base_hover = srgb_rgba(0, 0, 0, 0.12);
        let base_press = srgb_rgba(0, 0, 0, 0.19);
        let (hover_fill, press_fill) = match accent_col {
            Some(acc) => (
                lerp_color(base_hover, acc.alpha(0.18), 0.40),
                lerp_color(base_press, acc.alpha(0.28), 0.44),
            ),
            None => (base_hover, base_press),
        };
        (
            srgb_rgba(0, 0, 0, 0.09),
            hover_fill,
            press_fill,
            srgb_rgba(0, 0, 0, 0.24),
            srgb_rgba(0, 0, 0, 0.36),
        )
    }
}

/// Tactile widget toggle row state colors `(hover_fill, press_fill, hover_border)`.
pub fn widget_toggle_interaction_colors(dark: bool, on_dark_bg: bool) -> (Color, Color, Color) {
    if dark || on_dark_bg {
        (
            srgb_rgba(255, 255, 255, 0.13),
            srgb_rgba(255, 255, 255, 0.22),
            srgb_rgba(255, 255, 255, 0.26),
        )
    } else {
        (
            srgb_rgba(0, 0, 0, 0.08),
            srgb_rgba(0, 0, 0, 0.15),
            srgb_rgba(0, 0, 0, 0.18),
        )
    }
}

/// Interactive scratchpad surface colors `(fill, border, hover_border, placeholder)`.
pub fn widget_notepad_surface_colors(
    dark: bool,
    on_dark_bg: bool,
    focused: bool,
    accent: Color,
) -> (Color, Color, Color, Color) {
    let light_fg = dark || on_dark_bg;
    if light_fg {
        (
            if focused {
                srgb_rgba(255, 255, 255, 0.11)
            } else {
                srgb_rgba(255, 255, 255, 0.07)
            },
            if focused {
                accent.alpha(0.84)
            } else {
                srgb_rgba(255, 255, 255, 0.16)
            },
            if focused {
                accent.alpha(0.95)
            } else {
                srgb_rgba(255, 255, 255, 0.34)
            },
            srgb_rgba(204, 212, 224, 0.72),
        )
    } else {
        (
            if focused {
                srgb_rgba(255, 255, 255, 0.68)
            } else {
                srgb_rgba(255, 255, 255, 0.46)
            },
            if focused {
                accent.alpha(0.86)
            } else {
                srgb_rgba(0, 0, 0, 0.12)
            },
            if focused {
                accent.alpha(0.96)
            } else {
                srgb_rgba(0, 0, 0, 0.28)
            },
            srgb_rgba(74, 82, 96, 0.72),
        )
    }
}

/// Official Apple Notes-inspired widget header & paper interaction palette.
#[derive(Clone, Copy, Debug)]
pub struct NotesHeaderColors {
    pub bg_top: Color,
    pub bg_bottom: Color,
    pub ink: Color,
    pub icon_ink: Color,
    pub btn_hover: Color,
    pub btn_press: Color,
    pub sep: Color,
    pub sep_focused: Color,
    pub pill_bg: Color,
    pub body_hover: Color,
    pub body_focused: Color,
    pub caret: Color,
    pub text_shadow: Color,
}

/// Returns the `(bg_top, bg_bottom)` sRGB stops of the FullColor Apple Notes header band.
pub fn widget_notes_fullcolor_header_rgb(dark: bool) -> ([u8; 3], [u8; 3]) {
    if dark {
        ([246, 192, 18], [228, 166, 0])
    } else {
        ([249, 196, 22], [233, 171, 0])
    }
}

/// Returns the Apple Notes header band & paper interaction palette for `mode`, `dark`, and
/// monochrome fallback `primary_ink`.
pub fn widget_notes_header_colors(
    mode: WidgetRenderMode,
    dark: bool,
    primary_ink: Color,
) -> NotesHeaderColors {
    if mode != WidgetRenderMode::FullColor {
        let (bg_top, bg_bottom, btn_hover, btn_press, sep, pill_bg, body_hover, body_focused) =
            if dark {
                (
                    srgb_rgba(255, 255, 255, 0.13),
                    srgb_rgba(255, 255, 255, 0.07),
                    srgb_rgba(255, 255, 255, 0.18),
                    srgb_rgba(255, 255, 255, 0.28),
                    srgb_rgba(255, 255, 255, 0.20),
                    srgb_rgba(255, 255, 255, 0.16),
                    srgb_rgba(255, 255, 255, 0.03),
                    srgb_rgba(255, 255, 255, 0.05),
                )
            } else {
                (
                    srgb_rgba(0, 0, 0, 0.07),
                    srgb_rgba(0, 0, 0, 0.04),
                    srgb_rgba(0, 0, 0, 0.10),
                    srgb_rgba(0, 0, 0, 0.17),
                    srgb_rgba(0, 0, 0, 0.12),
                    srgb_rgba(0, 0, 0, 0.08),
                    srgb_rgba(0, 0, 0, 0.03),
                    srgb_rgba(0, 0, 0, 0.05),
                )
            };
        return NotesHeaderColors {
            bg_top,
            bg_bottom,
            ink: primary_ink,
            icon_ink: primary_ink.alpha((primary_ink.a * 0.86).clamp(0.0, 1.0)),
            btn_hover,
            btn_press,
            sep,
            sep_focused: primary_ink,
            pill_bg,
            body_hover,
            body_focused,
            caret: primary_ink,
            text_shadow: Color::TRANSPARENT,
        };
    }

    let (top_rgb, bot_rgb) = widget_notes_fullcolor_header_rgb(dark);
    let bg_top = srgb_rgba(top_rgb[0], top_rgb[1], top_rgb[2], 1.0);
    let bg_bottom = srgb_rgba(bot_rgb[0], bot_rgb[1], bot_rgb[2], 1.0);
    let hdr_ink = srgb_rgba(255, 255, 255, 1.0);
    let hdr_icon_ink = srgb_rgba(255, 255, 255, 0.95);
    let hdr_btn_hover = srgb_rgba(0, 0, 0, 0.12);
    let hdr_btn_press = srgb_rgba(0, 0, 0, 0.22);
    let hdr_pill_bg = srgb_rgba(0, 0, 0, 0.16);
    let hdr_text_shadow = srgb_rgba(0, 0, 0, 0.16);
    if dark {
        NotesHeaderColors {
            bg_top,
            bg_bottom,
            ink: hdr_ink,
            icon_ink: hdr_icon_ink,
            btn_hover: hdr_btn_hover,
            btn_press: hdr_btn_press,
            sep: srgb_rgba(246, 192, 18, 0.36),
            sep_focused: srgb_rgba(255, 212, 42, 1.0),
            pill_bg: hdr_pill_bg,
            body_hover: srgb_rgba(246, 192, 18, 0.03),
            body_focused: srgb_rgba(246, 192, 18, 0.06),
            caret: srgb_rgba(255, 212, 42, 1.0),
            text_shadow: hdr_text_shadow,
        }
    } else {
        NotesHeaderColors {
            bg_top,
            bg_bottom,
            ink: hdr_ink,
            icon_ink: hdr_icon_ink,
            btn_hover: hdr_btn_hover,
            btn_press: hdr_btn_press,
            sep: srgb_rgba(204, 152, 8, 0.42),
            sep_focused: srgb_rgba(233, 171, 0, 1.0),
            pill_bg: hdr_pill_bg,
            body_hover: srgb_rgba(249, 196, 22, 0.04),
            body_focused: srgb_rgba(249, 196, 22, 0.07),
            caret: srgb_rgba(224, 162, 0, 1.0),
            text_shadow: hdr_text_shadow,
        }
    }
}

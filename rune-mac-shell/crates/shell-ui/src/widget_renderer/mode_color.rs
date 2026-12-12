use rune::Color;
use shell_widget_ir::{SemanticRole, WidgetBackground, WidgetRenderMode};

use crate::colors::{
    lerp_color, widget_card_rim_color, widget_card_rim_gradient, widget_glass_substrate_gradient,
    widget_photo_palette_gradient, widget_rgb_alpha, widget_semantic_color,
    widget_tinted_palette_rgb, widget_vibrant_monochrome_rgb,
};

/// Resolved surface + semantic foreground palette for one desktop widget card.
#[derive(Clone, Copy, Debug)]
pub struct ResolvedWidgetPalette {
    pub bg_top: Color,
    pub bg_bottom: Color,
    pub rim_color: Color,
    pub rim_top: Color,
    pub rim_bottom: Color,
    pub effective_bg_rgb: [u8; 3],
    pub dark_text_polarity: bool,
    pub mode: WidgetRenderMode,
    pub aod_dim_alpha: f32,
}

/// Computes the effective card substrate and semantic ink palette across `FullColor`, `Vibrant`,
/// `Clear`, `Tinted`, `dark`, `reduce_transparency`, and optional Always-On Display mode.
pub fn resolve_widget_palette(
    bg: &WidgetBackground,
    mode: WidgetRenderMode,
    dark: bool,
    reduce_transparency: bool,
    hovered: bool,
    aod_mode: bool,
) -> ResolvedWidgetPalette {
    let is_clear = mode == WidgetRenderMode::Clear;
    let is_tinted = mode == WidgetRenderMode::Tinted;
    let (glass_top, glass_bot) =
        widget_glass_substrate_gradient(is_clear, is_tinted, dark, reduce_transparency);

    let grad_alpha = if reduce_transparency { 1.0 } else { 0.94 };
    let (bg_top, bg_bottom, bg_rgb, custom_dark_bg) = match bg {
        WidgetBackground::SystemGlass => {
            let est = match (dark, reduce_transparency, is_clear) {
                (true, true, _) => [28, 30, 38],
                (true, false, true) => [92, 96, 108],
                (true, false, false) => [78, 82, 94],
                (false, true, _) => [242, 244, 248],
                (false, false, _) => [226, 230, 238],
            };
            (glass_top, glass_bot, est, dark)
        }
        WidgetBackground::Gradient {
            from_rgb, to_rgb, ..
        } => {
            let blend_t = custom_bg_opacity_weight(mode, reduce_transparency);
            let top = lerp_color(glass_top, widget_rgb_alpha(*from_rgb, grad_alpha), blend_t);
            let bot = lerp_color(glass_bot, widget_rgb_alpha(*to_rgb, grad_alpha), blend_t);
            let mid_rgb = blend_rgb(
                if dark { [30, 32, 40] } else { [242, 244, 248] },
                avg_rgb(*from_rgb, *to_rgb),
                blend_t,
            );
            let dark_bg = relative_luminance(mid_rgb) < 0.36;
            (top, bot, mid_rgb, dark_bg)
        }
        WidgetBackground::SolidRgb(rgb) => {
            let blend_t = custom_bg_opacity_weight(mode, reduce_transparency);
            let col = widget_rgb_alpha(*rgb, grad_alpha);
            let top = lerp_color(glass_top, col, blend_t);
            let bot = lerp_color(glass_bot, col, blend_t);
            let mid_rgb = blend_rgb(
                if dark { [30, 32, 40] } else { [242, 244, 248] },
                *rgb,
                blend_t,
            );
            let dark_bg = relative_luminance(mid_rgb) < 0.36;
            (top, bot, mid_rgb, dark_bg)
        }
        WidgetBackground::PhotoPalette { theme_id, .. }
        | WidgetBackground::LocalPhoto {
            fallback_theme_id: theme_id,
            ..
        } => {
            let blend_t = custom_bg_opacity_weight(mode, reduce_transparency);
            let (p_top, p_bot) = widget_photo_palette_gradient(theme_id);
            let top = lerp_color(glass_top, p_top, blend_t);
            let bot = lerp_color(glass_bot, p_bot, blend_t);
            let dark_bg = blend_t > 0.3 || dark;
            let rgb = if dark_bg { [36, 44, 68] } else { [228, 232, 240] };
            (top, bot, rgb, dark_bg)
        }
    };

    let rim_color = widget_card_rim_color(is_clear, dark, hovered);
    let (rim_top, rim_bottom) =
        widget_card_rim_gradient(is_clear, is_tinted, dark, hovered, reduce_transparency);
    ResolvedWidgetPalette {
        bg_top,
        bg_bottom,
        rim_color,
        rim_top,
        rim_bottom,
        effective_bg_rgb: bg_rgb,
        dark_text_polarity: if mode == WidgetRenderMode::FullColor {
            custom_dark_bg
        } else {
            dark
        },
        mode,
        aod_dim_alpha: if aod_mode { 0.72 } else { 1.0 },
    }
}

/// Custom colored backgrounds fade out completely in `Vibrant` / `Clear` / `Tinted` modes
/// (`1 - vibrant_t`), keeping only subtle system glass/tint on the desktop.
#[inline]
fn custom_bg_opacity_weight(mode: WidgetRenderMode, _reduce_transparency: bool) -> f32 {
    match mode {
        WidgetRenderMode::FullColor => 1.0,
        WidgetRenderMode::Vibrant | WidgetRenderMode::Clear => 0.0,
        WidgetRenderMode::Tinted => 0.14,
    }
}

/// Resolves foreground ink/platter [`Color`] for `role`:
/// In `Vibrant`, guarantees **strictly opaque `alpha = 1.0`** foreground across 3-tier Rec.709
/// grayscale (`Primary` / `Secondary` / `PlatterFill`) with `>= 4.5:1` contrast against the card bg.
pub fn resolve_role_color(palette: &ResolvedWidgetPalette, role: SemanticRole, dark: bool) -> Color {
    match palette.mode {
        WidgetRenderMode::FullColor => {
            let base = widget_semantic_color(role.as_u8(), dark, palette.dark_text_polarity);
            if role == SemanticRole::PlatterFill {
                return base;
            }
            let base_rgb = approx_linear_to_srgb_rgb(base);
            if wcag_contrast_ratio(base_rgb, palette.effective_bg_rgb) >= 4.5 {
                base
            } else {
                let adj = ensure_min_contrast_rgb(
                    base_rgb,
                    palette.effective_bg_rgb,
                    dark || palette.dark_text_polarity,
                );
                widget_rgb_alpha(adj, base.a)
            }
        }
        WidgetRenderMode::Vibrant => {
            let (pri, sec, ter, platter) = widget_vibrant_monochrome_rgb(dark);
            let chosen = match role {
                SemanticRole::Primary
                | SemanticRole::Accent
                | SemanticRole::OnColor
                | SemanticRole::Positive
                | SemanticRole::Warning
                | SemanticRole::Critical => pri,
                SemanticRole::Secondary => sec,
                SemanticRole::Tertiary => ter,
                SemanticRole::PlatterFill => platter,
            };
            let adjusted = ensure_min_contrast_rgb(chosen, palette.effective_bg_rgb, dark);
            widget_rgb_alpha(adjusted, 1.0)
        }
        WidgetRenderMode::Clear => {
            let (pri, sec, ter, platter) = widget_vibrant_monochrome_rgb(dark);
            match role {
                SemanticRole::PlatterFill => widget_rgb_alpha(platter, 0.24),
                SemanticRole::Tertiary => {
                    let adj = ensure_min_contrast_rgb(ter, palette.effective_bg_rgb, dark);
                    widget_rgb_alpha(adj, 1.0)
                }
                SemanticRole::Secondary => {
                    let adj = ensure_min_contrast_rgb(sec, palette.effective_bg_rgb, dark);
                    widget_rgb_alpha(adj, 1.0)
                }
                _ => {
                    let adj = ensure_min_contrast_rgb(pri, palette.effective_bg_rgb, dark);
                    widget_rgb_alpha(adj, 1.0)
                }
            }
        }
        WidgetRenderMode::Tinted => {
            let (pri, sec, acc) = widget_tinted_palette_rgb(dark);
            let (_, _, _, platter) = widget_vibrant_monochrome_rgb(dark);
            match role {
                SemanticRole::PlatterFill => widget_rgb_alpha(platter, 0.22),
                SemanticRole::Accent | SemanticRole::Positive => {
                    let adj = ensure_min_contrast_rgb(acc, palette.effective_bg_rgb, dark);
                    widget_rgb_alpha(adj, 1.0)
                }
                SemanticRole::Secondary | SemanticRole::Tertiary => {
                    let adj = ensure_min_contrast_rgb(sec, palette.effective_bg_rgb, dark);
                    widget_rgb_alpha(adj, 1.0)
                }
                _ => {
                    let adj = ensure_min_contrast_rgb(pri, palette.effective_bg_rgb, dark);
                    widget_rgb_alpha(adj, 1.0)
                }
            }
        }
    }
}

/// Computes ITU-R BT.709 relative luminance (`0.0..=1.0`) from 8-bit sRGB `[r, g, b]`.
pub fn relative_luminance(rgb: [u8; 3]) -> f32 {
    let chan = |c: u8| {
        let s = f32::from(c) / 255.0;
        if s <= 0.03928 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * chan(rgb[0]) + 0.7152 * chan(rgb[1]) + 0.0722 * chan(rgb[2])
}

/// Computes WCAG 2.1 contrast ratio (`1.0..=21.0`) between two sRGB colors.
pub fn wcag_contrast_ratio(fg: [u8; 3], bg: [u8; 3]) -> f32 {
    let l1 = relative_luminance(fg);
    let l2 = relative_luminance(bg);
    let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    (hi + 0.05) / (lo + 0.05)
}

/// Approximates linear Rune [`Color`] to 8-bit sRGB `[r, g, b]` for WCAG auditing.
pub fn approx_linear_to_srgb_rgb(c: Color) -> [u8; 3] {
    let enc = |v: f32| -> u8 {
        let lin = v.clamp(0.0, 1.0);
        let srgb = if lin <= 0.0031308 {
            lin * 12.92
        } else {
            1.055 * lin.powf(1.0 / 2.4) - 0.055
        };
        (srgb * 255.0).round().clamp(0.0, 255.0) as u8
    };
    [enc(c.r), enc(c.g), enc(c.b)]
}

fn ensure_min_contrast_rgb(fg: [u8; 3], bg: [u8; 3], dark: bool) -> [u8; 3] {
    if fg == widget_vibrant_monochrome_rgb(dark).3 {
        return fg;
    }
    if wcag_contrast_ratio(fg, bg) >= 4.5 {
        return fg;
    }
    let target = if relative_luminance(bg) < 0.36 {
        [248, 250, 254]
    } else {
        [16, 18, 24]
    };
    let mut lo = 0.0_f32;
    let mut hi = 1.0_f32;
    let mut best = target;
    for _ in 0..10 {
        let mid = (lo + hi) * 0.5;
        let cand = blend_rgb(fg, target, mid);
        if wcag_contrast_ratio(cand, bg) >= 4.62 {
            best = cand;
            hi = mid;
        } else {
            lo = mid;
        }
    }
    if wcag_contrast_ratio(best, bg) >= 4.55 {
        best
    } else {
        target
    }
}

fn avg_rgb(a: [u8; 3], b: [u8; 3]) -> [u8; 3] {
    [
        ((u16::from(a[0]) + u16::from(b[0])) / 2) as u8,
        ((u16::from(a[1]) + u16::from(b[1])) / 2) as u8,
        ((u16::from(a[2]) + u16::from(b[2])) / 2) as u8,
    ]
}

fn blend_rgb(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    let lerp = |x: u8, y: u8| -> u8 {
        (f32::from(x) + (f32::from(y) - f32::from(x)) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    [lerp(a[0], b[0]), lerp(a[1], b[1]), lerp(a[2], b[2])]
}

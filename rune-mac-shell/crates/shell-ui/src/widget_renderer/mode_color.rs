//! Widget render-mode substrate & WCAG 2.1 contrast-checked semantic color resolver.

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
    pub role_colors: [Color; 9],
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
    resolve_widget_palette_with_luma(bg, mode, dark, reduce_transparency, hovered, aod_mode, None)
}

/// Variant of [`resolve_widget_palette`] accepting a decoded local photo's average linear
/// luminance `[0.0..=1.0]` so light photos flip ink polarity and preserve `>= 4.5:1` contrast.
pub fn resolve_widget_palette_with_luma(
    bg: &WidgetBackground,
    mode: WidgetRenderMode,
    dark: bool,
    reduce_transparency: bool,
    hovered: bool,
    aod_mode: bool,
    bg_luma_hint: Option<f32>,
) -> ResolvedWidgetPalette {
    let is_clear = mode == WidgetRenderMode::Clear;
    let is_tinted = mode == WidgetRenderMode::Tinted;
    let (glass_top, glass_bot) =
        widget_glass_substrate_gradient(is_clear, is_tinted, dark, reduce_transparency);

    let grad_alpha = if reduce_transparency { 1.0 } else { 0.94 };
    let glass_est = match (dark, reduce_transparency, is_clear) {
        (true, true, _) => [28, 30, 38],
        (true, false, true) => [92, 96, 108],
        (true, false, false) => [78, 82, 94],
        (false, true, _) => [242, 244, 248],
        (false, false, _) => [226, 230, 238],
    };
    let (bg_top, bg_bottom, bg_rgb, custom_dark_bg) = match bg {
        WidgetBackground::SystemGlass => (glass_top, glass_bot, glass_est, dark),
        WidgetBackground::Gradient { from_rgb, to_rgb, .. } => {
            let blend_t = custom_bg_opacity_weight(mode);
            let top = lerp_color(glass_top, widget_rgb_alpha(*from_rgb, grad_alpha), blend_t);
            let bot = lerp_color(glass_bot, widget_rgb_alpha(*to_rgb, grad_alpha), blend_t);
            let mid_rgb = blend_rgb(
                if dark { [30, 32, 40] } else { [242, 244, 248] },
                blend_rgb(*from_rgb, *to_rgb, 0.5),
                blend_t,
            );
            (top, bot, mid_rgb, relative_luminance(mid_rgb) < 0.36)
        }
        WidgetBackground::SolidRgb(rgb) => {
            let blend_t = custom_bg_opacity_weight(mode);
            let col = widget_rgb_alpha(*rgb, grad_alpha);
            let top = lerp_color(glass_top, col, blend_t);
            let bot = lerp_color(glass_bot, col, blend_t);
            let mid_rgb = blend_rgb(if dark { [30, 32, 40] } else { [242, 244, 248] }, *rgb, blend_t);
            (top, bot, mid_rgb, relative_luminance(mid_rgb) < 0.36)
        }
        WidgetBackground::PhotoPalette { theme_id, .. } => {
            let blend_t = custom_bg_opacity_weight(mode);
            let (p_top, p_bot) = widget_photo_palette_gradient(theme_id);
            let dark_bg = blend_t > 0.3 || dark;
            let rgb = if dark_bg { [36, 44, 68] } else { [228, 232, 240] };
            (lerp_color(glass_top, p_top, blend_t), lerp_color(glass_bot, p_bot, blend_t), rgb, dark_bg)
        }
        WidgetBackground::LocalPhoto { fallback_theme_id, scrim_alpha, .. } => {
            let blend_t = custom_bg_opacity_weight(mode);
            let (p_top, p_bot) = widget_photo_palette_gradient(fallback_theme_id);
            let (rgb, dark_bg) = if mode == WidgetRenderMode::FullColor
                && let Some(luma) = bg_luma_hint.filter(|v| v.is_finite())
            {
                let scrim_avg = 0.5 * ((scrim_alpha * 0.24).clamp(0.05, 0.30) + scrim_alpha.clamp(0.25, 0.78));
                let post_luma = (luma.clamp(0.0, 1.0) * (1.0 - scrim_avg)).clamp(0.0, 1.0);
                let srgb_v = if post_luma <= 0.0031308 {
                    post_luma * 12.92
                } else {
                    1.055 * post_luma.powf(1.0 / 2.4) - 0.055
                };
                let c = (srgb_v.clamp(0.0, 1.0) * 255.0).round() as u8;
                ([c, c, c], post_luma < 0.36)
            } else {
                let dark_bg = blend_t > 0.3 || dark;
                (if dark_bg { [36, 44, 68] } else { [228, 232, 240] }, dark_bg)
            };
            (lerp_color(glass_top, p_top, blend_t), lerp_color(glass_bot, p_bot, blend_t), rgb, dark_bg)
        }
    };

    let (rim_top, rim_bottom) =
        widget_card_rim_gradient(is_clear, is_tinted, dark, hovered, reduce_transparency);
    let dark_text_polarity = if mode == WidgetRenderMode::FullColor { custom_dark_bg } else { dark };
    let aod_dim_alpha = if aod_mode { 0.72 } else { 1.0 };

    let mut palette = ResolvedWidgetPalette {
        bg_top,
        bg_bottom,
        rim_color: widget_card_rim_color(is_clear, dark, hovered),
        rim_top,
        rim_bottom,
        effective_bg_rgb: bg_rgb,
        dark_text_polarity,
        mode,
        aod_dim_alpha,
        role_colors: [Color::TRANSPARENT; 9],
    };
    const ALL_ROLES: [SemanticRole; 9] = [
        SemanticRole::Primary,
        SemanticRole::Secondary,
        SemanticRole::Tertiary,
        SemanticRole::Accent,
        SemanticRole::Positive,
        SemanticRole::Warning,
        SemanticRole::Critical,
        SemanticRole::OnColor,
        SemanticRole::PlatterFill,
    ];
    for (idx, role) in ALL_ROLES.into_iter().enumerate() {
        let base = compute_role_color(&palette, role, dark);
        palette.role_colors[idx] = if aod_dim_alpha < 0.999 {
            base.alpha((base.a * aod_dim_alpha).clamp(0.0, 1.0))
        } else {
            base
        };
    }
    palette
}

#[inline]
fn custom_bg_opacity_weight(mode: WidgetRenderMode) -> f32 {
    match mode {
        WidgetRenderMode::FullColor => 1.0,
        WidgetRenderMode::Vibrant | WidgetRenderMode::Clear => 0.0,
        WidgetRenderMode::Tinted => 0.14,
    }
}

/// O(1) lookup of precomputed WCAG-checked semantic foreground/platter [`Color`].
#[inline]
pub fn resolve_role_color(palette: &ResolvedWidgetPalette, role: SemanticRole, _dark: bool) -> Color {
    palette.role_colors[usize::from(role.as_u8()).min(8)]
}

fn compute_role_color(palette: &ResolvedWidgetPalette, role: SemanticRole, dark: bool) -> Color {
    let (_, _, _, platter) = widget_vibrant_monochrome_rgb(dark);
    let checked = |rgb: [u8; 3], a: f32, dk: bool| {
        let adj = ensure_min_contrast_rgb(rgb, palette.effective_bg_rgb, dk);
        widget_rgb_alpha(adj, a)
    };
    match palette.mode {
        WidgetRenderMode::FullColor => {
            let base = widget_semantic_color(role.as_u8(), dark, palette.dark_text_polarity);
            if role == SemanticRole::PlatterFill {
                return base;
            }
            let base_rgb = approx_linear_to_srgb_rgb(base);
            checked(base_rgb, base.a, dark || palette.dark_text_polarity)
        }
        WidgetRenderMode::Vibrant => {
            let (pri, sec, ter, _) = widget_vibrant_monochrome_rgb(dark);
            let chosen = match role {
                SemanticRole::Secondary => sec,
                SemanticRole::Tertiary => ter,
                SemanticRole::PlatterFill => platter,
                _ => pri,
            };
            checked(chosen, 1.0, dark)
        }
        WidgetRenderMode::Clear => {
            let (pri, sec, ter, _) = widget_vibrant_monochrome_rgb(dark);
            match role {
                SemanticRole::PlatterFill => widget_rgb_alpha(platter, 0.24),
                SemanticRole::Tertiary => checked(ter, 1.0, dark),
                SemanticRole::Secondary => checked(sec, 1.0, dark),
                _ => checked(pri, 1.0, dark),
            }
        }
        WidgetRenderMode::Tinted => {
            let (pri, sec, acc) = widget_tinted_palette_rgb(dark);
            match role {
                SemanticRole::PlatterFill => widget_rgb_alpha(platter, 0.22),
                SemanticRole::Accent | SemanticRole::Positive => checked(acc, 1.0, dark),
                SemanticRole::Secondary | SemanticRole::Tertiary => checked(sec, 1.0, dark),
                _ => checked(pri, 1.0, dark),
            }
        }
    }
}

/// Computes ITU-R BT.709 relative luminance (`0.0..=1.0`) from 8-bit sRGB `[r, g, b]`.
pub fn relative_luminance(rgb: [u8; 3]) -> f32 {
    let chan = |c: u8| {
        let s = f32::from(c) / 255.0;
        if s <= 0.03928 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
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
        let srgb = if lin <= 0.0031308 { lin * 12.92 } else { 1.055 * lin.powf(1.0 / 2.4) - 0.055 };
        (srgb.clamp(0.0, 1.0) * 255.0).round() as u8
    };
    [enc(c.r), enc(c.g), enc(c.b)]
}

fn ensure_min_contrast_rgb(fg: [u8; 3], bg: [u8; 3], dark: bool) -> [u8; 3] {
    if fg == widget_vibrant_monochrome_rgb(dark).3 || wcag_contrast_ratio(fg, bg) >= 4.5 {
        return fg;
    }
    let target = if relative_luminance(bg) < 0.36 { [248, 250, 254] } else { [16, 18, 24] };
    let (mut lo, mut hi, mut best) = (0.0_f32, 1.0_f32, target);
    for _ in 0..8 {
        let mid = (lo + hi) * 0.5;
        let cand = blend_rgb(fg, target, mid);
        if wcag_contrast_ratio(cand, bg) >= 4.62 {
            best = cand;
            hi = mid;
        } else {
            lo = mid;
        }
    }
    if wcag_contrast_ratio(best, bg) >= 4.55 { best } else { target }
}

/// Ensures any custom foreground color satisfies WCAG AA (`>= 4.5:1`) against `bg`.
pub(super) fn ensure_min_contrast_color(c: Color, bg: [u8; 3], dark: bool) -> Color {
    let adj = ensure_min_contrast_rgb(approx_linear_to_srgb_rgb(c), bg, dark);
    widget_rgb_alpha(adj, c.a)
}

#[inline]
fn blend_rgb(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    let k = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| -> u8 { (f32::from(x) * (1.0 - k) + f32::from(y) * k).round() as u8 };
    [mix(a[0], b[0]), mix(a[1], b[1]), mix(a[2], b[2])]
}

use rune::{Color, color::{srgb_decode, srgb_encode}};

/// Figma / Apple Core Animation sRGB blend mode encoding matching `WGSL_LIQUID_GLASS_SPEC.md` §3.5.
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum FigmaBlendMode {
    #[default]
    Normal = 0,
    Multiply = 1,
    Screen = 2,
    Overlay = 3,
    Darken = 4,
    Lighten = 5,
    ColorDodge = 6,
    /// Apple `plusDarker` / Figma `LINEAR_BURN`.
    LinearBurn = 7,
    /// Apple `plusLighter` / Figma `LINEAR_DODGE`.
    LinearDodge = 8,
    Luminosity = 9,
    Saturation = 10,
}

impl FigmaBlendMode {
    /// Numeric GPU uniform discriminator (`0..=10`) matching `liquid_glass.wgsl`.
    #[inline]
    pub const fn as_u32(self) -> u32 {
        self as u32
    }
}

/// A single fill layer paired with its exact Figma sRGB blend operator.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlendFillLayer {
    pub color: Color,
    pub blend: FigmaBlendMode,
}

impl BlendFillLayer {
    #[inline]
    pub const fn new(color: Color, blend: FigmaBlendMode) -> Self {
        Self { color, blend }
    }
}

/// Applies an sRGB-domain Figma blend operator (`LinearBurn` / `LinearDodge` / `Normal`) onto
/// opaque base color `base` using straight-alpha source `src` for lossless fallback tinting.
#[inline]
pub fn blend_srgb_over(base: Color, src: Color, mode: FigmaBlendMode) -> Color {
    let a = src.a.clamp(0.0, 1.0);
    if a <= 0.0 {
        return base;
    }
    let ch = |b_lin: f32, s_lin: f32| -> f32 {
        let b = srgb_encode(b_lin.clamp(0.0, 1.0));
        let s = srgb_encode(s_lin.clamp(0.0, 1.0));
        let blended = match mode {
            FigmaBlendMode::LinearBurn => (b + s - 1.0).max(0.0),
            FigmaBlendMode::LinearDodge => (b + s).min(1.0),
            FigmaBlendMode::Multiply => b * s,
            FigmaBlendMode::Screen => 1.0 - (1.0 - b) * (1.0 - s),
            FigmaBlendMode::Overlay => {
                if b <= 0.5 {
                    2.0 * b * s
                } else {
                    1.0 - 2.0 * (1.0 - b) * (1.0 - s)
                }
            }
            FigmaBlendMode::Darken => b.min(s),
            FigmaBlendMode::Lighten => b.max(s),
            FigmaBlendMode::ColorDodge => {
                if b <= 0.0 {
                    0.0
                } else if s >= 1.0 {
                    1.0
                } else {
                    (b / (1.0 - s).max(1e-5)).min(1.0)
                }
            }
            FigmaBlendMode::Normal | FigmaBlendMode::Luminosity | FigmaBlendMode::Saturation => s,
        };
        srgb_decode((b + (blended - b) * a).clamp(0.0, 1.0))
    };
    Color {
        r: ch(base.r, src.r),
        g: ch(base.g, src.g),
        b: ch(base.b, src.b),
        a: base.a,
    }
}

/// Converts 8-bit sRGB `(r, g, b)` and straight alpha `a` (`0.0..=1.0`) into Rune's linear-light [`Color`].
#[inline]
pub fn srgb_rgba(r: u8, g: u8, b: u8, a: f32) -> Color {
    Color {
        r: srgb_decode(f32::from(r) / 255.0),
        g: srgb_decode(f32::from(g) / 255.0),
        b: srgb_decode(f32::from(b) / 255.0),
        a: a.clamp(0.0, 1.0),
    }
}

/// Converts packed 24-bit `0xRRGGBB` sRGB and straight alpha `a` into Rune's linear-light [`Color`].
#[inline]
pub fn srgb_hex(rgb: u32, a: f32) -> Color {
    let r = ((rgb >> 16) & 0xFF) as u8;
    let g = ((rgb >> 8) & 0xFF) as u8;
    let b = (rgb & 0xFF) as u8;
    srgb_rgba(r, g, b, a)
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

/// Straight-alpha source-over composite of `top` over `bottom`, matching Rune's active blend space.
#[inline]
pub fn over_color(top: Color, bottom: Color) -> Color {
    let a = top.a + bottom.a * (1.0 - top.a);
    if a <= 0.0 {
        return Color::TRANSPARENT;
    }
    let mix = |t: f32, b: f32| {
        if rune::theme::blends_srgb() {
            let enc = rune::theme::srgb_encode;
            let dec = rune::theme::srgb_decode;
            dec((enc(t) * top.a + enc(b) * bottom.a * (1.0 - top.a)) / a)
        } else {
            (t * top.a + b * bottom.a * (1.0 - top.a)) / a
        }
    };
    Color {
        r: mix(top.r, bottom.r),
        g: mix(top.g, bottom.g),
        b: mix(top.b, bottom.b),
        a: a.clamp(0.0, 1.0),
    }
}

/// Computes WCAG 2.1 relative contrast ratio (`1.0..=21.0`) between two opaque linear colors.
#[inline]
pub fn contrast_ratio(fg: Color, bg: Color) -> f32 {
    let l1 = fg.luminance().max(bg.luminance());
    let l2 = fg.luminance().min(bg.luminance());
    (l1 + 0.05) / (l2 + 0.05)
}

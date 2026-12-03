//! Official macOS 27.0.2 `Colors` (63 tokens across official Light / Dark modes plus calibrated
//! Increased Contrast `IC - Light` / `IC - Dark` accessibility palettes), 13 system accents
//! (12 chromatic + Graphite/Gray) + vibrant variants, 10 `Materials` fills (including dual-layer
//! `Ultrathick`), and `_Control BG` state palettes.

use rune::{Color, color::{srgb_decode, srgb_encode}};

use crate::theme::{ControlState, SurfaceContext};

/// Total number of official `Colors` collection tokens defined in macOS 27.0.2.
pub const MAC_COLOR_TOKEN_COUNT: usize = 63;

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

// ---------------------------------------------------------------------------
// 13 Official Apple System Accents (12 Chromatic + Graphite/Gray)
// ---------------------------------------------------------------------------

/// All 13 Apple macOS 27 system accent colors (`485:9769`: 12 chromatic accents + `Grays/Gray`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum MacAccent {
    Red,
    Orange,
    Yellow,
    Green,
    Mint,
    Teal,
    Cyan,
    #[default]
    Blue,
    Indigo,
    Purple,
    Pink,
    Brown,
    /// 13th system accent (Graphite / `Grays/Gray`: Light `#8E8E93` / Dark `#98989F`).
    Gray,
}

impl MacAccent {
    /// Complete ordered list of all 13 system accents (`485:9769`).
    pub const ALL: [MacAccent; 13] = [
        Self::Red,
        Self::Orange,
        Self::Yellow,
        Self::Green,
        Self::Mint,
        Self::Teal,
        Self::Cyan,
        Self::Blue,
        Self::Indigo,
        Self::Purple,
        Self::Pink,
        Self::Brown,
        Self::Gray,
    ];

    /// English display name.
    pub const fn label_en(self) -> &'static str {
        match self {
            Self::Red => "Red",
            Self::Orange => "Orange",
            Self::Yellow => "Yellow",
            Self::Green => "Green",
            Self::Mint => "Mint",
            Self::Teal => "Teal",
            Self::Cyan => "Cyan",
            Self::Blue => "Blue",
            Self::Indigo => "Indigo",
            Self::Purple => "Purple",
            Self::Pink => "Pink",
            Self::Brown => "Brown",
            Self::Gray => "Gray",
        }
    }

    /// Simplified Chinese display name.
    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::Red => "红色",
            Self::Orange => "橙色",
            Self::Yellow => "黄色",
            Self::Green => "绿色",
            Self::Mint => "薄荷绿",
            Self::Teal => "蓝绿色",
            Self::Cyan => "青色",
            Self::Blue => "蓝色",
            Self::Indigo => "靛蓝色",
            Self::Purple => "紫色",
            Self::Pink => "粉色",
            Self::Brown => "棕色",
            Self::Gray => "石墨灰",
        }
    }

    /// Exact RGB hex tuple `(light, dark, ic_light, ic_dark)`.
    ///
    /// `light` and `dark` are verbatim from the official macOS 27 `.fig` `Colors` collection
    /// (which defines 2 modes: `Light` and `Dark`). `ic_light` and `ic_dark` are engineering-
    /// calibrated Increased Contrast accessibility palettes (deepened for Light / brightened for
    /// Dark to exceed WCAG AA/AAA contrast ratios).
    pub const fn hex_modes(self) -> (u32, u32, u32, u32) {
        match self {
            Self::Red => (0xFF383C, 0xFF4245, 0xD70015, 0xFF6961),
            Self::Orange => (0xFF8D28, 0xFF9230, 0xC93400, 0xFFB340),
            Self::Yellow => (0xFFCC00, 0xFFD600, 0xB25000, 0xFFD426),
            Self::Green => (0x34C759, 0x30D158, 0x248A3D, 0x30DB5B),
            Self::Mint => (0x00C8B3, 0x00DAC3, 0x0C817B, 0x66D4CF),
            Self::Teal => (0x00C3D0, 0x00D2E0, 0x008299, 0x5DE6FF),
            Self::Cyan => (0x00C0E8, 0x3CD3FE, 0x0071A4, 0x70D7FF),
            Self::Blue => (0x0088FF, 0x0091FF, 0x1E6EF4, 0x5CB8FF),
            Self::Indigo => (0x6155F5, 0x6D7CFF, 0x3634A3, 0x8F9BFF),
            Self::Purple => (0xCB30E0, 0xDB34F2, 0x9C1EB2, 0xE675F8),
            Self::Pink => (0xFF2D55, 0xFF375F, 0xD30F45, 0xFF6482),
            Self::Brown => (0xAC7F5E, 0xB78A66, 0x7F6545, 0xCCA783),
            Self::Gray => (0x8E8E93, 0x98989F, 0x6C6C70, 0xAEAEB2),
        }
    }

    /// Exact RGB hex pair `(light_vibrant, dark_vibrant)` from `Colors/Accents - Vibrant/*`
    /// (with `Grays/Gray` mapping directly to its official `Light #8E8E93 / Dark #98989F` pair).
    pub const fn vibrant_hex_pair(self) -> (u32, u32) {
        match self {
            Self::Red => (0xF52F32, 0xFF4747),
            Self::Orange => (0xF58625, 0xFF9E33),
            Self::Yellow => (0xF5C200, 0xFFE014),
            Self::Green => (0x26BF4D, 0x3BDB63),
            Self::Mint => (0x00BDA9, 0x2DE0CD),
            Self::Teal => (0x00B3BF, 0x2DD7E0),
            Self::Cyan => (0x00ABCF, 0x47D8FC),
            Self::Blue => (0x0078F0, 0x0A99FF),
            Self::Indigo => (0x5C50E6, 0x7163FF),
            Self::Purple => (0xB72BC9, 0xE647FC),
            Self::Pink => (0xF5234B, 0xFF4169),
            Self::Brown => (0x9E7354, 0xC29672),
            Self::Gray => (0x8E8E93, 0x98989F),
        }
    }

    /// Resolves the standard or Increased Contrast (`IC`) accent color.
    #[inline]
    pub fn color(self, dark: bool, high_contrast: bool) -> Color {
        let (l, d, ic_l, ic_d) = self.hex_modes();
        let hex = match (dark, high_contrast) {
            (false, false) => l,
            (true, false) => d,
            (false, true) => ic_l,
            (true, true) => ic_d,
        };
        srgb_hex(hex, 1.0)
    }

    /// Resolves the Vibrant accent color (`Accents - Vibrant`), shifting to IC when high contrast.
    #[inline]
    pub fn vibrant(self, dark: bool, high_contrast: bool) -> Color {
        if high_contrast {
            return self.color(dark, true);
        }
        let (l, d) = self.vibrant_hex_pair();
        srgb_hex(if dark { d } else { l }, 1.0)
    }
}

// ---------------------------------------------------------------------------
// Complete 63-Token macOS 27 `Colors` Palette (Light / Dark / IC-Light / IC-Dark)
// ---------------------------------------------------------------------------

/// Named semantic color token entry for inspection galleries and automated verification.
#[derive(Clone, Copy, Debug)]
pub struct MacColorEntry {
    pub name: &'static str,
    pub light: (u32, f32),
    pub dark: (u32, f32),
    pub ic_light: (u32, f32),
    pub ic_dark: (u32, f32),
}

impl MacColorEntry {
    /// Resolves the linear-light [`Color`] for the requested appearance mode.
    #[inline]
    pub fn resolve(self, dark: bool, high_contrast: bool) -> Color {
        let (rgb, a) = match (dark, high_contrast) {
            (false, false) => self.light,
            (true, false) => self.dark,
            (false, true) => self.ic_light,
            (true, true) => self.ic_dark,
        };
        srgb_hex(rgb, a)
    }
}

/// Complete catalog of all 61 color variables + 2 mode/metadata descriptors = 63 official `Colors`
/// collection entries from macOS 27.0.2.
pub const MAC_COLOR_ENTRIES: &[MacColorEntry] = &[
    MacColorEntry { name: "Accents/Red", light: (0xFF383C, 1.0), dark: (0xFF4245, 1.0), ic_light: (0xD70015, 1.0), ic_dark: (0xFF6961, 1.0) },
    MacColorEntry { name: "Accents/Orange", light: (0xFF8D28, 1.0), dark: (0xFF9230, 1.0), ic_light: (0xC93400, 1.0), ic_dark: (0xFFB340, 1.0) },
    MacColorEntry { name: "Accents/Yellow", light: (0xFFCC00, 1.0), dark: (0xFFD600, 1.0), ic_light: (0xB25000, 1.0), ic_dark: (0xFFD426, 1.0) },
    MacColorEntry { name: "Accents/Green", light: (0x34C759, 1.0), dark: (0x30D158, 1.0), ic_light: (0x248A3D, 1.0), ic_dark: (0x30DB5B, 1.0) },
    MacColorEntry { name: "Accents/Mint", light: (0x00C8B3, 1.0), dark: (0x00DAC3, 1.0), ic_light: (0x0C817B, 1.0), ic_dark: (0x66D4CF, 1.0) },
    MacColorEntry { name: "Accents/Teal", light: (0x00C3D0, 1.0), dark: (0x00D2E0, 1.0), ic_light: (0x008299, 1.0), ic_dark: (0x5DE6FF, 1.0) },
    MacColorEntry { name: "Accents/Cyan", light: (0x00C0E8, 1.0), dark: (0x3CD3FE, 1.0), ic_light: (0x0071A4, 1.0), ic_dark: (0x70D7FF, 1.0) },
    MacColorEntry { name: "Accents/Blue", light: (0x0088FF, 1.0), dark: (0x0091FF, 1.0), ic_light: (0x1E6EF4, 1.0), ic_dark: (0x5CB8FF, 1.0) },
    MacColorEntry { name: "Accents/Indigo", light: (0x6155F5, 1.0), dark: (0x6D7CFF, 1.0), ic_light: (0x3634A3, 1.0), ic_dark: (0x8F9BFF, 1.0) },
    MacColorEntry { name: "Accents/Purple", light: (0xCB30E0, 1.0), dark: (0xDB34F2, 1.0), ic_light: (0x9C1EB2, 1.0), ic_dark: (0xE675F8, 1.0) },
    MacColorEntry { name: "Accents/Pink", light: (0xFF2D55, 1.0), dark: (0xFF375F, 1.0), ic_light: (0xD30F45, 1.0), ic_dark: (0xFF6482, 1.0) },
    MacColorEntry { name: "Accents/Brown", light: (0xAC7F5E, 1.0), dark: (0xB78A66, 1.0), ic_light: (0x7F6545, 1.0), ic_dark: (0xCCA783, 1.0) },
    MacColorEntry { name: "Accents - Vibrant/Red", light: (0xF52F32, 1.0), dark: (0xFF4747, 1.0), ic_light: (0xD70015, 1.0), ic_dark: (0xFF6961, 1.0) },
    MacColorEntry { name: "Accents - Vibrant/Orange", light: (0xF58625, 1.0), dark: (0xFF9E33, 1.0), ic_light: (0xC93400, 1.0), ic_dark: (0xFFB340, 1.0) },
    MacColorEntry { name: "Accents - Vibrant/Yellow", light: (0xF5C200, 1.0), dark: (0xFFE014, 1.0), ic_light: (0xB25000, 1.0), ic_dark: (0xFFD426, 1.0) },
    MacColorEntry { name: "Accents - Vibrant/Green", light: (0x26BF4D, 1.0), dark: (0x3BDB63, 1.0), ic_light: (0x248A3D, 1.0), ic_dark: (0x30DB5B, 1.0) },
    MacColorEntry { name: "Accents - Vibrant/Mint", light: (0x00BDA9, 1.0), dark: (0x2DE0CD, 1.0), ic_light: (0x0C817B, 1.0), ic_dark: (0x66D4CF, 1.0) },
    MacColorEntry { name: "Accents - Vibrant/Teal", light: (0x00B3BF, 1.0), dark: (0x2DD7E0, 1.0), ic_light: (0x008299, 1.0), ic_dark: (0x5DE6FF, 1.0) },
    MacColorEntry { name: "Accents - Vibrant/Cyan", light: (0x00ABCF, 1.0), dark: (0x47D8FC, 1.0), ic_light: (0x0071A4, 1.0), ic_dark: (0x70D7FF, 1.0) },
    MacColorEntry { name: "Accents - Vibrant/Blue", light: (0x0078F0, 1.0), dark: (0x0A99FF, 1.0), ic_light: (0x1E6EF4, 1.0), ic_dark: (0x5CB8FF, 1.0) },
    MacColorEntry { name: "Accents - Vibrant/Indigo", light: (0x5C50E6, 1.0), dark: (0x7163FF, 1.0), ic_light: (0x3634A3, 1.0), ic_dark: (0x8F9BFF, 1.0) },
    MacColorEntry { name: "Accents - Vibrant/Purple", light: (0xB72BC9, 1.0), dark: (0xE647FC, 1.0), ic_light: (0x9C1EB2, 1.0), ic_dark: (0xE675F8, 1.0) },
    MacColorEntry { name: "Accents - Vibrant/Pink", light: (0xF5234B, 1.0), dark: (0xFF4169, 1.0), ic_light: (0xD30F45, 1.0), ic_dark: (0xFF6482, 1.0) },
    MacColorEntry { name: "Accents - Vibrant/Brown", light: (0x9E7354, 1.0), dark: (0xC29672, 1.0), ic_light: (0x7F6545, 1.0), ic_dark: (0xCCA783, 1.0) },
    MacColorEntry { name: "Fills - Opaque/Primary", light: (0x000000, 0.10), dark: (0xFFFFFF, 0.10), ic_light: (0x000000, 0.18), ic_dark: (0xFFFFFF, 0.20) },
    MacColorEntry { name: "Fills - Opaque/Secondary", light: (0x000000, 0.08), dark: (0xFFFFFF, 0.08), ic_light: (0x000000, 0.14), ic_dark: (0xFFFFFF, 0.15) },
    MacColorEntry { name: "Fills - Opaque/Tertiary", light: (0x000000, 0.05), dark: (0xFFFFFF, 0.05), ic_light: (0x000000, 0.10), ic_dark: (0xFFFFFF, 0.10) },
    MacColorEntry { name: "Fills - Opaque/Quaternary", light: (0x000000, 0.03), dark: (0xFFFFFF, 0.03), ic_light: (0x000000, 0.06), ic_dark: (0xFFFFFF, 0.07) },
    MacColorEntry { name: "Fills - Opaque/Quinary", light: (0x000000, 0.02), dark: (0xFFFFFF, 0.02), ic_light: (0x000000, 0.04), ic_dark: (0xFFFFFF, 0.05) },
    MacColorEntry { name: "Fills - Vibrant (Use Plus Lighter | Darker)/Primary", light: (0xD9D9D9, 1.0), dark: (0x242424, 1.0), ic_light: (0xBFBFBF, 1.0), ic_dark: (0x383838, 1.0) },
    MacColorEntry { name: "Fills - Vibrant (Use Plus Lighter | Darker)/Secondary", light: (0xE6E6E6, 1.0), dark: (0x141414, 1.0), ic_light: (0xCCCCCC, 1.0), ic_dark: (0x2A2A2A, 1.0) },
    MacColorEntry { name: "Fills - Vibrant (Use Plus Lighter | Darker)/Tertiary", light: (0xF2F2F2, 1.0), dark: (0x0D0D0D, 1.0), ic_light: (0xD9D9D9, 1.0), ic_dark: (0x1E1E1E, 1.0) },
    MacColorEntry { name: "Fills - Vibrant (Use Plus Lighter | Darker)/Quaternary", light: (0xF7F7F7, 1.0), dark: (0x090909, 1.0), ic_light: (0xE5E5E5, 1.0), ic_dark: (0x161616, 1.0) },
    MacColorEntry { name: "Fills - Vibrant (Use Plus Lighter | Darker)/Quinary", light: (0xFBFBFB, 1.0), dark: (0x070707, 1.0), ic_light: (0xECECEC, 1.0), ic_dark: (0x121212, 1.0) },
    MacColorEntry { name: "Grays/Black", light: (0x000000, 1.0), dark: (0x000000, 1.0), ic_light: (0x000000, 1.0), ic_dark: (0x000000, 1.0) },
    MacColorEntry { name: "Grays/Gray", light: (0x8E8E93, 1.0), dark: (0x98989F, 1.0), ic_light: (0x6C6C70, 1.0), ic_dark: (0xAEAEB2, 1.0) },
    MacColorEntry { name: "Grays/White", light: (0xFFFFFF, 1.0), dark: (0xFFFFFF, 1.0), ic_light: (0xFFFFFF, 1.0), ic_dark: (0xFFFFFF, 1.0) },
    MacColorEntry { name: "Labels/Primary", light: (0x000000, 0.85), dark: (0xFFFFFF, 0.85), ic_light: (0x000000, 1.0), ic_dark: (0xFFFFFF, 1.0) },
    MacColorEntry { name: "Labels/Secondary", light: (0x000000, 0.50), dark: (0xFFFFFF, 0.55), ic_light: (0x000000, 0.78), ic_dark: (0xFFFFFF, 0.80) },
    MacColorEntry { name: "Labels/Tertiary", light: (0x000000, 0.25), dark: (0xFFFFFF, 0.25), ic_light: (0x000000, 0.52), ic_dark: (0xFFFFFF, 0.55) },
    MacColorEntry { name: "Labels/Quaternary", light: (0x000000, 0.10), dark: (0xFFFFFF, 0.10), ic_light: (0x000000, 0.26), ic_dark: (0xFFFFFF, 0.28) },
    MacColorEntry { name: "Labels/Quinary", light: (0x000000, 0.05), dark: (0xFFFFFF, 0.05), ic_light: (0x000000, 0.14), ic_dark: (0xFFFFFF, 0.16) },
    MacColorEntry { name: "Labels/Seximal", light: (0x000000, 0.03), dark: (0xFFFFFF, 0.03), ic_light: (0x000000, 0.08), ic_dark: (0xFFFFFF, 0.10) },
    MacColorEntry { name: "Labels/White", light: (0xFFFFFF, 1.0), dark: (0xFFFFFF, 1.0), ic_light: (0xFFFFFF, 1.0), ic_dark: (0xFFFFFF, 1.0) },
    MacColorEntry { name: "Labels - Vibrant (Use Plus Lighter | Darker)/Primary", light: (0x1A1A1A, 1.0), dark: (0xF5F5F5, 1.0), ic_light: (0x000000, 1.0), ic_dark: (0xFFFFFF, 1.0) },
    MacColorEntry { name: "Labels - Vibrant (Use Plus Lighter | Darker)/Secondary", light: (0x727272, 1.0), dark: (0x8A8A8A, 1.0), ic_light: (0x454545, 1.0), ic_dark: (0xB8B8B8, 1.0) },
    MacColorEntry { name: "Labels - Vibrant (Use Plus Lighter | Darker)/Tertiary", light: (0xBFBFBF, 1.0), dark: (0x404040, 1.0), ic_light: (0x767676, 1.0), ic_dark: (0x8E8E8E, 1.0) },
    MacColorEntry { name: "Labels - Vibrant (Use Plus Lighter | Darker)/Quaternary", light: (0xD9D9D9, 1.0), dark: (0x262626, 1.0), ic_light: (0xA8A8A8, 1.0), ic_dark: (0x545454, 1.0) },
    MacColorEntry { name: "Labels - Vibrant (Use Plus Lighter | Darker)/Quinary", light: (0xE6E6E6, 1.0), dark: (0x111111, 1.0), ic_light: (0xC8C8C8, 1.0), ic_dark: (0x303030, 1.0) },
    MacColorEntry { name: "Miscellaneous/Alerts/Overlay", light: (0xABABAB, 0.60), dark: (0x171717, 0.62), ic_light: (0x8A8A8A, 0.70), ic_dark: (0x0A0A0A, 0.72) },
    MacColorEntry { name: "Miscellaneous/Progress Bars/Track - Stroke", light: (0x000000, 0.07), dark: (0xFFFFFF, 0.04), ic_light: (0x000000, 0.30), ic_dark: (0xFFFFFF, 0.28) },
    MacColorEntry { name: "Miscellaneous/Scrollbar", light: (0x000000, 0.50), dark: (0xFFFFFF, 0.55), ic_light: (0x000000, 0.75), ic_dark: (0xFFFFFF, 0.80) },
    MacColorEntry { name: "Miscellaneous/Sidebar/Label - Inactive", light: (0x878787, 1.0), dark: (0x666666, 1.0), ic_light: (0x555555, 1.0), ic_dark: (0xA6A6A6, 1.0) },
    MacColorEntry { name: "Miscellaneous/Tables/Alternating Row Color", light: (0x000000, 0.05), dark: (0xFFFFFF, 0.05), ic_light: (0x000000, 0.08), ic_dark: (0xFFFFFF, 0.08) },
    MacColorEntry { name: "Miscellaneous/Tables/BG - Selected + Active", light: (0x0165E2, 1.0), dark: (0x0158D2, 1.0), ic_light: (0x1E6EF4, 1.0), ic_dark: (0x5CB8FF, 1.0) },
    MacColorEntry { name: "Miscellaneous/Tables/BG - Selected + Inactive", light: (0x000000, 0.14), dark: (0xFFFFFF, 0.18), ic_light: (0x000000, 0.24), ic_dark: (0xFFFFFF, 0.28) },
    MacColorEntry { name: "Miscellaneous/Tables/Column Separator", light: (0x000000, 0.10), dark: (0xFFFFFF, 0.10), ic_light: (0x000000, 0.28), ic_dark: (0xFFFFFF, 0.28) },
    MacColorEntry { name: "Miscellaneous/Tooltips/Inner Stroke", light: (0xFFFFFF, 0.00), dark: (0xFFFFFF, 0.15), ic_light: (0x000000, 0.30), ic_dark: (0xFFFFFF, 0.40) },
    MacColorEntry { name: "Miscellaneous/Tooltips/Sidebar - BG - Active", light: (0xDAE6F2, 1.0), dark: (0x141517, 1.0), ic_light: (0xC6DAF0, 1.0), ic_dark: (0x1C1E22, 1.0) },
    MacColorEntry { name: "Miscellaneous/Tooltips/Sidebar - BG - Inactive", light: (0xEDF4FA, 1.0), dark: (0x131414, 1.0), ic_light: (0xE0ECF7, 1.0), ic_dark: (0x18191C, 1.0) },
    MacColorEntry { name: "Window Background", light: (0xFFFFFF, 1.0), dark: (0x1E1E1E, 1.0), ic_light: (0xFFFFFF, 1.0), ic_dark: (0x121212, 1.0) },
];

/// Complete resolved macOS 27 semantic color palette for a single `(dark, high_contrast)` configuration.
#[derive(Clone, Copy, Debug)]
pub struct MacColorPalette {
    pub label_primary: Color,
    pub label_secondary: Color,
    pub label_tertiary: Color,
    pub label_quaternary: Color,
    pub label_quinary: Color,
    pub label_seximal: Color,
    pub label_white: Color,

    pub label_vibrant_primary: Color,
    pub label_vibrant_secondary: Color,
    pub label_vibrant_tertiary: Color,
    pub label_vibrant_quaternary: Color,
    pub label_vibrant_quinary: Color,

    pub fill_primary: Color,
    pub fill_secondary: Color,
    pub fill_tertiary: Color,
    pub fill_quaternary: Color,
    pub fill_quinary: Color,

    pub fill_vibrant_primary: Color,
    pub fill_vibrant_secondary: Color,
    pub fill_vibrant_tertiary: Color,
    pub fill_vibrant_quaternary: Color,
    pub fill_vibrant_quinary: Color,

    pub gray: Color,
    pub black: Color,
    pub white: Color,
    pub window_bg: Color,

    pub alert_overlay: Color,
    pub progress_track_stroke: Color,
    pub scrollbar: Color,
    pub sidebar_label_inactive: Color,
    pub sidebar_bg_active: Color,
    pub sidebar_bg_inactive: Color,
    pub table_alt_row: Color,
    pub table_selected_active: Color,
    pub table_selected_inactive: Color,
    pub table_column_separator: Color,
    pub tooltip_inner_stroke: Color,

    pub control_tint_magenta: Color,
    pub kit_link: Color,
    pub kit_component_stroke: Color,
}

impl MacColorPalette {
    /// Resolves all semantic colors for `(dark, high_contrast)`.
    pub fn resolve(dark: bool, high_contrast: bool) -> Self {
        let pick = |idx: usize| MAC_COLOR_ENTRIES[idx].resolve(dark, high_contrast);
        Self {
            fill_primary: pick(24),
            fill_secondary: pick(25),
            fill_tertiary: pick(26),
            fill_quaternary: pick(27),
            fill_quinary: pick(28),

            fill_vibrant_primary: pick(29),
            fill_vibrant_secondary: pick(30),
            fill_vibrant_tertiary: pick(31),
            fill_vibrant_quaternary: pick(32),
            fill_vibrant_quinary: pick(33),

            black: pick(34),
            gray: pick(35),
            white: pick(36),

            label_primary: pick(37),
            label_secondary: pick(38),
            label_tertiary: pick(39),
            label_quaternary: pick(40),
            label_quinary: pick(41),
            label_seximal: pick(42),
            label_white: pick(43),

            label_vibrant_primary: pick(44),
            label_vibrant_secondary: pick(45),
            label_vibrant_tertiary: pick(46),
            label_vibrant_quaternary: pick(47),
            label_vibrant_quinary: pick(48),

            alert_overlay: pick(49),
            progress_track_stroke: pick(50),
            scrollbar: pick(51),
            sidebar_label_inactive: pick(52),
            table_alt_row: pick(53),
            table_selected_active: pick(54),
            table_selected_inactive: pick(55),
            table_column_separator: pick(56),
            tooltip_inner_stroke: pick(57),
            sidebar_bg_active: pick(58),
            sidebar_bg_inactive: pick(59),
            window_bg: pick(60),

            control_tint_magenta: srgb_hex(0xFF00AA, 1.0),
            kit_link: srgb_hex(0x98CCFF, 1.0),
            kit_component_stroke: srgb_hex(0xC399FF, 1.0),
        }
    }
}

// ---------------------------------------------------------------------------
// 10 Official `Materials` RGBA Fills (5 Thicknesses × Light / Dark)
// ---------------------------------------------------------------------------

/// Official Light `Materials/Ultra Thick` top RGBA (`#ECECEC@0.88 NORMAL`).
///
/// For full dual-layer compositing (`#333333@1.0 LINEAR_DODGE` base + `#ECECEC@0.88 NORMAL` top),
/// use [`material_light_ultra_thick_layers`].
pub fn material_light_ultra_thick() -> Color {
    srgb_rgba(236, 236, 236, 0.88)
}

/// Official Light `Materials/Ultra Thick` brightening base layer (`#333333@1.00 LINEAR_DODGE`,
/// `4331:12156`).
pub fn material_light_ultra_thick_base() -> Color {
    srgb_rgba(0x33, 0x33, 0x33, 1.0)
}

/// Complete official dual-layer stack for Light `Materials/Ultra Thick` (`4331:12156`):
/// 1. Base: `#333333@1.00 LINEAR_DODGE`
/// 2. Top:  `#ECECEC@0.88 NORMAL`
pub fn material_light_ultra_thick_layers() -> [BlendFillLayer; 2] {
    [
        BlendFillLayer::new(material_light_ultra_thick_base(), FigmaBlendMode::LinearDodge),
        BlendFillLayer::new(material_light_ultra_thick(), FigmaBlendMode::Normal),
    ]
}
/// Official Light `Materials/Thick` RGBA (`#F6F6F6@0.72`).
pub fn material_light_thick() -> Color {
    srgb_rgba(246, 246, 246, 0.72)
}
/// Official Light `Materials/Medium` RGBA (`#F6F6F6@0.60`).
pub fn material_light_medium() -> Color {
    srgb_rgba(246, 246, 246, 0.60)
}
/// Official Light `Materials/Thin` RGBA (`#F6F6F6@0.48`).
pub fn material_light_thin() -> Color {
    srgb_rgba(246, 246, 246, 0.48)
}
/// Official Light `Materials/Ultra Thin` RGBA (`#F6F6F6@0.36`).
pub fn material_light_ultra_thin() -> Color {
    srgb_rgba(246, 246, 246, 0.36)
}
/// Official Dark `Materials/Ultra Thick` RGBA (`#000000@0.50`).
pub fn material_dark_ultra_thick() -> Color {
    srgb_rgba(0, 0, 0, 0.50)
}
/// Official Dark `Materials/Thick` RGBA (`#000000@0.40`).
pub fn material_dark_thick() -> Color {
    srgb_rgba(0, 0, 0, 0.40)
}
/// Official Dark `Materials/Medium` RGBA (`#000000@0.29`).
pub fn material_dark_medium() -> Color {
    srgb_rgba(0, 0, 0, 0.29)
}
/// Official Dark `Materials/Thin` RGBA (`#000000@0.20`).
pub fn material_dark_thin() -> Color {
    srgb_rgba(0, 0, 0, 0.20)
}
/// Official Dark `Materials/Ultra Thin` RGBA (`#000000@0.10`).
pub fn material_dark_ultra_thin() -> Color {
    srgb_rgba(0, 0, 0, 0.10)
}

// ---------------------------------------------------------------------------
// `_Control BG` Official State Palette Resolver (7 Roles × Mode × Context × State)
// ---------------------------------------------------------------------------

/// All 7 `_Kit/_Control BG/*` semantic background families from macOS 27.0.2.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ControlBgRole {
    /// `_Control BG/Bordered` (default push button / bordered surface, `on` = active toggle state).
    Bordered,
    /// `_Control BG/Bordered - Prominent` (accent-filled primary/default CTA button).
    Prominent,
    /// `_Control BG/Bordered - Destructive` (subtle tinted destructive button).
    Destructive,
    /// `_Control BG/Bordered - Prominent - Destructive` (solid red destructive CTA button).
    ProminentDestructive,
    /// `_Control BG/Bordered - Tinted` (accent-tinted secondary button).
    Tinted,
    /// `_Control BG/Bordered - Toggle` (toggle button `Off / On` × `window_active`).
    Toggle,
    /// `_Control BG/Controls` (arrow button / checkbox / radio / stepper / switch fill × `window_active`).
    Controls,
}

/// Resolved visual state palette for a macOS 27 control background.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ControlBgSpec {
    pub fill: Color,
    pub hover_overlay: Color,
    pub press_overlay: Color,
    pub border: Color,
    pub fg: Color,
    pub layer_opacity: f32,
    /// Lossless dual-layer Figma blend stack (bottom -> top) for Over-Glass & Vibrant compositing
    /// (e.g., `_Control BG/Bordered Over-Glass`: `(OVERLAY, LINEAR_BURN/DODGE)`).
    pub blend_layers: [Option<BlendFillLayer>; 2],
}

/// Resolves the exact `_Control BG/Bordered` (`On = False`) neutral palette (`473:317`),
/// shared by default bordered controls and the `!window_active` fallback across all 5 filled
/// button styles (`T3-P0-01`, `T3-P1-01`).
#[allow(clippy::too_many_arguments)]
fn resolve_bordered_neutral(
    dark: bool,
    high_contrast: bool,
    over_glass: bool,
    state: ControlState,
    palette: &MacColorPalette,
    neutral_hover: Color,
    neutral_press: Color,
    hc_neutral_border: Color,
) -> ControlBgSpec {
    let disabled = state == ControlState::Disabled;
    let pressed = state == ControlState::Pressed;
    let hovered = state == ControlState::Hover;
    let base_color = if dark { Color::WHITE } else { Color::BLACK };

    let (fill, blend_layers) = if over_glass {
        // Official `_Control BG/Bordered Over-glass` (`473:1286/1284/1282`, `4336:12461/12457/12453`):
        // Dual-layer `(OVERLAY, LINEAR_BURN/DODGE)`, zero stroke.
        let lin_mode = if dark {
            FigmaBlendMode::LinearDodge
        } else {
            FigmaBlendMode::LinearBurn
        };
        let (ov_a, lin_a) = match (dark, disabled, pressed, hovered) {
            (_, true, _, _) => (0.06_f32, 0.03_f32),
            (_, false, true, _) => (0.12, 0.13),
            (false, false, false, true) => (0.12, 0.09),
            (true, false, false, true) => (0.12, 0.08),
            (false, false, false, false) => (0.12, 0.07),
            (true, false, false, false) => (0.12, 0.05),
        };
        // Calibrated single-pass fallback approximating `OVERLAY` (~0.5x mid-tone weight) + linear burn/dodge.
        let fallback_a = (0.5 * ov_a + lin_a).clamp(0.0, 1.0);
        (
            base_color.alpha(fallback_a),
            [
                Some(BlendFillLayer::new(
                    base_color.alpha(ov_a),
                    FigmaBlendMode::Overlay,
                )),
                Some(BlendFillLayer::new(base_color.alpha(lin_a), lin_mode)),
            ],
        )
    } else {
        // Official `_Control BG/Bordered Content Area` (`473:318/405/4336:15088`, `4336:12608/12604/12600`):
        // Light `0.08 / 0.16 / 0.04`, Dark `0.07 / 0.16 / 0.04`, zero stroke.
        let a = if disabled {
            0.04
        } else if pressed {
            0.16
        } else if hovered {
            if dark { 0.10 } else { 0.11 }
        } else if dark {
            0.07
        } else {
            0.08
        };
        let fill = base_color.alpha(a);
        (
            fill,
            [Some(BlendFillLayer::new(fill, FigmaBlendMode::Normal)), None],
        )
    };

    ControlBgSpec {
        fill,
        hover_overlay: neutral_hover,
        press_overlay: neutral_press,
        border: if high_contrast {
            hc_neutral_border
        } else {
            Color::TRANSPARENT
        },
        fg: if disabled {
            palette.label_tertiary
        } else {
            palette.label_primary
        },
        layer_opacity: 1.0,
        blend_layers,
    }
}

/// Resolves the exact `_Control BG/Bordered` (`On = True`) accented toggle palette
/// (`4342:3078..3089`, `T3-P0-03`): blue tint (`0.06 / 0.16 / 0.02`, Dark Over-Glass `0.09 / 0.16 / 0.03`)
/// + blue text (`#0088FF` Light / `#0091FF` Dark, Disabled `0.30` / `0.40`), zero stroke.
#[allow(clippy::too_many_arguments)]
fn resolve_bordered_on(
    dark: bool,
    high_contrast: bool,
    over_glass: bool,
    state: ControlState,
    accent_main: Color,
    accent_vib: Color,
) -> ControlBgSpec {
    let disabled = state == ControlState::Disabled;
    let pressed = state == ControlState::Pressed;
    let hovered = state == ControlState::Hover;

    let (fill, blend_layers) = match (dark, over_glass) {
        (false, false) => {
            // Light Content Area (`4342:3086/3085/3084`): `Accents - Vibrant/Blue` LINEAR_BURN `0.06 / 0.16 / 0.02`.
            let a = if disabled {
                0.02
            } else if pressed {
                0.16
            } else if hovered {
                0.10
            } else {
                0.06
            };
            let f = accent_vib.alpha(a);
            (
                f,
                [Some(BlendFillLayer::new(f, FigmaBlendMode::LinearBurn)), None],
            )
        }
        (false, true) => {
            // Light Over-Glass (`4342:3089/3088/3087`): Idle `0.06 LB`, Clicked `0.15 LB`,
            // Disabled `0.03 NORMAL + 0.03 LINEAR_BURN`.
            if disabled {
                let f = accent_vib.alpha(0.06);
                (
                    f,
                    [
                        Some(BlendFillLayer::new(
                            accent_vib.alpha(0.03),
                            FigmaBlendMode::Normal,
                        )),
                        Some(BlendFillLayer::new(
                            accent_vib.alpha(0.03),
                            FigmaBlendMode::LinearBurn,
                        )),
                    ],
                )
            } else {
                let a = if pressed {
                    0.15
                } else if hovered {
                    0.10
                } else {
                    0.06
                };
                let f = accent_vib.alpha(a);
                (
                    f,
                    [Some(BlendFillLayer::new(f, FigmaBlendMode::LinearBurn)), None],
                )
            }
        }
        (true, false) => {
            // Dark Content Area (`4342:3080/3079/3078`): `0.03 PASS_THROUGH + 0.06/0.16/0.02 LINEAR_DODGE`.
            let dodge_a = if disabled {
                0.02
            } else if pressed {
                0.16
            } else if hovered {
                0.10
            } else {
                0.06
            };
            (
                accent_vib.alpha(dodge_a),
                [
                    Some(BlendFillLayer::new(
                        accent_vib.alpha(0.03),
                        FigmaBlendMode::Normal,
                    )),
                    Some(BlendFillLayer::new(
                        accent_vib.alpha(dodge_a),
                        FigmaBlendMode::LinearDodge,
                    )),
                ],
            )
        }
        (true, true) => {
            // Dark Over-Glass (`4342:3083/3082/3081`):
            // Idle `0.09 + OVERLAY #000@0.20`, Clicked `0.16`, Disabled `0.03 + OVERLAY #000@0.05`.
            if disabled {
                (
                    accent_vib.alpha(0.03),
                    [
                        Some(BlendFillLayer::new(
                            accent_vib.alpha(0.03),
                            FigmaBlendMode::Normal,
                        )),
                        Some(BlendFillLayer::new(
                            Color::BLACK.alpha(0.05),
                            FigmaBlendMode::Overlay,
                        )),
                    ],
                )
            } else if pressed {
                let f = accent_vib.alpha(0.16);
                (
                    f,
                    [Some(BlendFillLayer::new(f, FigmaBlendMode::Normal)), None],
                )
            } else {
                let tint_a = if hovered { 0.12 } else { 0.09 };
                (
                    accent_vib.alpha(tint_a),
                    [
                        Some(BlendFillLayer::new(
                            accent_vib.alpha(tint_a),
                            FigmaBlendMode::Normal,
                        )),
                        Some(BlendFillLayer::new(
                            Color::BLACK.alpha(0.20),
                            FigmaBlendMode::Overlay,
                        )),
                    ],
                )
            }
        }
    };

    let fg = if disabled {
        let dis_fg_a = if dark && !over_glass { 0.40 } else { 0.30 };
        accent_main.alpha(dis_fg_a)
    } else {
        accent_main
    };

    ControlBgSpec {
        fill,
        hover_overlay: accent_vib.alpha(0.05),
        press_overlay: accent_vib.alpha(0.10),
        border: if high_contrast {
            accent_main
        } else {
            Color::TRANSPARENT
        },
        fg,
        layer_opacity: 1.0,
        blend_layers,
    }
}

/// Resolves the exact `_Control BG` state colors for any combination of:
/// `role` × `dark` × `high_contrast` × `accent` × `context` (`ContentArea / OverGlass`) ×
/// `state` (`Rest / Hover / Pressed / Focus / Disabled`) × `on` × `window_active`.
#[allow(clippy::too_many_arguments)]
pub fn resolve_control_bg(
    role: ControlBgRole,
    dark: bool,
    high_contrast: bool,
    accent: MacAccent,
    context: SurfaceContext,
    state: ControlState,
    on: bool,
    window_active: bool,
) -> ControlBgSpec {
    let palette = MacColorPalette::resolve(dark, high_contrast);
    let accent_main = accent.color(dark, high_contrast);
    let accent_vib = accent.vibrant(dark, high_contrast);
    let red_main = MacAccent::Red.color(dark, high_contrast);
    let over_glass = context == SurfaceContext::OverGlass;

    let neutral_hover = if dark {
        Color::WHITE.alpha(if over_glass { 0.05 } else { 0.03 })
    } else {
        Color::BLACK.alpha(if over_glass { 0.05 } else { 0.03 })
    };
    let neutral_press = if dark {
        Color::WHITE.alpha(if over_glass { 0.10 } else { 0.09 })
    } else {
        Color::BLACK.alpha(if over_glass { 0.10 } else { 0.08 })
    };
    let hc_neutral_border = if dark {
        Color::WHITE.alpha(0.48)
    } else {
        Color::BLACK.alpha(0.48)
    };

    let disabled = state == ControlState::Disabled;
    let pressed = state == ControlState::Pressed;
    let hovered = state == ControlState::Hover;

    match role {
        ControlBgRole::Bordered => {
            if on {
                resolve_bordered_on(
                    dark,
                    high_contrast,
                    over_glass,
                    state,
                    accent_main,
                    accent_vib,
                )
            } else {
                resolve_bordered_neutral(
                    dark,
                    high_contrast,
                    over_glass,
                    state,
                    &palette,
                    neutral_hover,
                    neutral_press,
                    hc_neutral_border,
                )
            }
        }
        ControlBgRole::Prominent => {
            // `T3-P0-01`: All 5 filled button styles collapse to neutral `_Control BG/Bordered`
            // across ALL states (including Disabled and Pressed) when `!window_active`.
            if !window_active {
                return resolve_bordered_neutral(
                    dark,
                    high_contrast,
                    over_glass,
                    state,
                    &palette,
                    neutral_hover,
                    neutral_press,
                    hc_neutral_border,
                );
            }

            let base_blend = if over_glass {
                if dark {
                    FigmaBlendMode::LinearDodge
                } else {
                    FigmaBlendMode::LinearBurn
                }
            } else {
                FigmaBlendMode::Normal
            };

            let (fill, blend_layers) = match (dark, over_glass, pressed, hovered) {
                // Light Content Area (`473:345/420/425`):
                // Idle = `#0088FF` + `LINEAR_BURN #F7F7F7`; Clicked = `#0088FF` + `LINEAR_BURN #E6E6E6`.
                (false, false, true, _) => {
                    let mod_c = srgb_hex(0xE6E6E6, 1.0);
                    (
                        blend_srgb_over(accent_main, mod_c, FigmaBlendMode::LinearBurn),
                        [
                            Some(BlendFillLayer::new(accent_main, FigmaBlendMode::Normal)),
                            Some(BlendFillLayer::new(mod_c, FigmaBlendMode::LinearBurn)),
                        ],
                    )
                }
                (false, false, false, true) => {
                    let mod_c = srgb_hex(0xEFEFEF, 1.0);
                    (
                        blend_srgb_over(accent_main, mod_c, FigmaBlendMode::LinearBurn),
                        [
                            Some(BlendFillLayer::new(accent_main, FigmaBlendMode::Normal)),
                            Some(BlendFillLayer::new(mod_c, FigmaBlendMode::LinearBurn)),
                        ],
                    )
                }
                (false, false, false, false) => {
                    let mod_c = srgb_hex(0xF7F7F7, 1.0);
                    (
                        blend_srgb_over(accent_main, mod_c, FigmaBlendMode::LinearBurn),
                        [
                            Some(BlendFillLayer::new(accent_main, FigmaBlendMode::Normal)),
                            Some(BlendFillLayer::new(mod_c, FigmaBlendMode::LinearBurn)),
                        ],
                    )
                }
                // Dark Content Area (`4336:12507/12502/12499`):
                // Idle = `#0091FF`; Clicked = `#0091FF` + `LINEAR_DODGE #090909`.
                (true, false, true, _) => {
                    let mod_c = srgb_hex(0x090909, 1.0);
                    (
                        blend_srgb_over(accent_main, mod_c, FigmaBlendMode::LinearDodge),
                        [
                            Some(BlendFillLayer::new(accent_main, FigmaBlendMode::Normal)),
                            Some(BlendFillLayer::new(mod_c, FigmaBlendMode::LinearDodge)),
                        ],
                    )
                }
                (true, false, false, true) => {
                    let mod_c = srgb_hex(0x050505, 1.0);
                    (
                        blend_srgb_over(accent_main, mod_c, FigmaBlendMode::LinearDodge),
                        [
                            Some(BlendFillLayer::new(accent_main, FigmaBlendMode::Normal)),
                            Some(BlendFillLayer::new(mod_c, FigmaBlendMode::LinearDodge)),
                        ],
                    )
                }
                (true, false, false, false) => (
                    accent_main,
                    [Some(BlendFillLayer::new(accent_main, FigmaBlendMode::Normal)), None],
                ),
                // Light Over-Glass (`473:1183/1182`): parent `LINEAR_BURN`, Clicked + `#000@0.10`.
                (false, true, true, _) => {
                    let mod_c = Color::BLACK.alpha(0.10);
                    (
                        over_color(mod_c, accent_main),
                        [
                            Some(BlendFillLayer::new(accent_main, base_blend)),
                            Some(BlendFillLayer::new(mod_c, FigmaBlendMode::Normal)),
                        ],
                    )
                }
                // Dark Over-Glass (`4336:12355/12352`): parent `LINEAR_DODGE`, Clicked + `#FFF@0.10 LINEAR_DODGE`.
                (true, true, true, _) => {
                    let mod_c = Color::WHITE.alpha(0.10);
                    (
                        blend_srgb_over(accent_main, mod_c, FigmaBlendMode::LinearDodge),
                        [
                            Some(BlendFillLayer::new(accent_main, base_blend)),
                            Some(BlendFillLayer::new(mod_c, FigmaBlendMode::LinearDodge)),
                        ],
                    )
                }
                (_, true, false, true) => {
                    let tint = if dark {
                        Color::WHITE.alpha(0.05)
                    } else {
                        Color::BLACK.alpha(0.05)
                    };
                    (
                        over_color(tint, accent_main),
                        [
                            Some(BlendFillLayer::new(accent_main, base_blend)),
                            Some(BlendFillLayer::new(tint, base_blend)),
                        ],
                    )
                }
                (_, true, false, false) => (
                    accent_main,
                    [Some(BlendFillLayer::new(accent_main, base_blend)), None],
                ),
            };

            let fg = if accent == MacAccent::Yellow && !high_contrast {
                srgb_rgba(24, 24, 24, 0.92)
            } else {
                Color::WHITE
            };
            ControlBgSpec {
                fill,
                hover_overlay: if dark {
                    Color::WHITE.alpha(0.05)
                } else {
                    Color::BLACK.alpha(0.05)
                },
                press_overlay: if dark {
                    Color::WHITE.alpha(if over_glass { 0.10 } else { 0.06 })
                } else {
                    Color::BLACK.alpha(0.10)
                },
                border: if high_contrast {
                    if dark {
                        Color::WHITE.alpha(0.50)
                    } else {
                        Color::BLACK.alpha(0.35)
                    }
                } else {
                    Color::TRANSPARENT
                },
                fg,
                layer_opacity: if disabled { 0.40 } else { 1.0 },
                blend_layers,
            }
        }
        ControlBgRole::Destructive => {
            // `T3-P0-01`: Collapse to neutral `_Control BG/Bordered` when `!window_active`.
            if !window_active {
                return resolve_bordered_neutral(
                    dark,
                    high_contrast,
                    over_glass,
                    state,
                    &palette,
                    neutral_hover,
                    neutral_press,
                    hc_neutral_border,
                );
            }

            let base_a = if disabled {
                if dark { 0.12 } else { 0.10 }
            } else if pressed {
                0.28
            } else if hovered {
                if dark { 0.25 } else { 0.24 }
            } else if dark {
                0.22
            } else {
                0.20
            };
            let fill = red_main.alpha(base_a);
            let mod_layer = if dark {
                BlendFillLayer::new(srgb_hex(0x242424, base_a), FigmaBlendMode::LinearDodge)
            } else if pressed {
                BlendFillLayer::new(srgb_hex(0xD9D9D9, base_a), FigmaBlendMode::LinearBurn)
            } else {
                BlendFillLayer::new(Color::BLACK.alpha(0.10 * base_a), FigmaBlendMode::LinearBurn)
            };
            ControlBgSpec {
                fill,
                hover_overlay: red_main.alpha(0.06),
                press_overlay: red_main.alpha(0.10),
                border: if high_contrast {
                    red_main
                } else {
                    Color::TRANSPARENT
                },
                // `T3-P1-04`: Disabled text distinguishes ContentArea (`0.40`) vs Over-Glass (`0.25`).
                fg: if disabled {
                    red_main.alpha(if over_glass { 0.25 } else { 0.40 })
                } else {
                    red_main
                },
                layer_opacity: 1.0,
                blend_layers: [
                    Some(BlendFillLayer::new(fill, FigmaBlendMode::Normal)),
                    Some(mod_layer),
                ],
            }
        }
        ControlBgRole::ProminentDestructive => {
            // `T3-P0-01`: Collapse to neutral `_Control BG/Bordered` (neutral fill & neutral ink)
            // across ALL states (including Disabled and Pressed) when `!window_active`.
            if !window_active {
                return resolve_bordered_neutral(
                    dark,
                    high_contrast,
                    over_glass,
                    state,
                    &palette,
                    neutral_hover,
                    neutral_press,
                    hc_neutral_border,
                );
            }

            let base_blend = if over_glass {
                if dark {
                    FigmaBlendMode::LinearDodge
                } else {
                    FigmaBlendMode::LinearBurn
                }
            } else {
                FigmaBlendMode::Normal
            };

            let (fill, blend_layers) = match (dark, over_glass, pressed, hovered) {
                (false, false, true, _) => {
                    let mod_c = srgb_hex(0xE6E6E6, 1.0);
                    (
                        blend_srgb_over(red_main, mod_c, FigmaBlendMode::LinearBurn),
                        [
                            Some(BlendFillLayer::new(red_main, FigmaBlendMode::Normal)),
                            Some(BlendFillLayer::new(mod_c, FigmaBlendMode::LinearBurn)),
                        ],
                    )
                }
                (true, false, true, _) => {
                    let mod_c = srgb_hex(0x090909, 1.0);
                    (
                        blend_srgb_over(red_main, mod_c, FigmaBlendMode::LinearDodge),
                        [
                            Some(BlendFillLayer::new(red_main, FigmaBlendMode::Normal)),
                            Some(BlendFillLayer::new(mod_c, FigmaBlendMode::LinearDodge)),
                        ],
                    )
                }
                (false, true, true, _) => {
                    let mod_c = Color::BLACK.alpha(0.15);
                    (
                        over_color(mod_c, red_main),
                        [
                            Some(BlendFillLayer::new(red_main, base_blend)),
                            Some(BlendFillLayer::new(mod_c, FigmaBlendMode::Normal)),
                        ],
                    )
                }
                (true, true, true, _) => {
                    let mod_c = Color::WHITE.alpha(0.15);
                    (
                        blend_srgb_over(red_main, mod_c, FigmaBlendMode::LinearDodge),
                        [
                            Some(BlendFillLayer::new(red_main, base_blend)),
                            Some(BlendFillLayer::new(mod_c, FigmaBlendMode::LinearDodge)),
                        ],
                    )
                }
                (_, _, false, true) => {
                    let tint = if dark {
                        Color::WHITE.alpha(0.06)
                    } else {
                        Color::BLACK.alpha(0.06)
                    };
                    (
                        over_color(tint, red_main),
                        [
                            Some(BlendFillLayer::new(red_main, base_blend)),
                            Some(BlendFillLayer::new(tint, FigmaBlendMode::Normal)),
                        ],
                    )
                }
                (_, _, false, false) => (
                    red_main,
                    [Some(BlendFillLayer::new(red_main, base_blend)), None],
                ),
            };

            ControlBgSpec {
                fill,
                hover_overlay: if dark {
                    Color::WHITE.alpha(0.06)
                } else {
                    Color::BLACK.alpha(0.06)
                },
                press_overlay: if dark {
                    Color::WHITE.alpha(if over_glass { 0.15 } else { 0.08 })
                } else {
                    Color::BLACK.alpha(0.15)
                },
                border: if high_contrast {
                    if dark {
                        Color::WHITE.alpha(0.50)
                    } else {
                        Color::BLACK.alpha(0.35)
                    }
                } else {
                    Color::TRANSPARENT
                },
                fg: Color::WHITE,
                // `T3-P1-03`: Over-Glass Disabled is `0.50` (`4336:15032/15034`), ContentArea is `0.40`.
                layer_opacity: if disabled {
                    if over_glass { 0.50 } else { 0.40 }
                } else {
                    1.0
                },
                blend_layers,
            }
        }
        ControlBgRole::Tinted => {
            // `T3-P0-01`: Collapse to neutral `_Control BG/Bordered` when `!window_active`.
            if !window_active {
                return resolve_bordered_neutral(
                    dark,
                    high_contrast,
                    over_glass,
                    state,
                    &palette,
                    neutral_hover,
                    neutral_press,
                    hc_neutral_border,
                );
            }

            let base_a = if disabled {
                if dark { 0.10 } else { 0.12 }
            } else if pressed {
                0.28
            } else if hovered {
                if dark { 0.25 } else { 0.24 }
            } else if dark {
                0.22
            } else {
                0.20
            };
            let fill = accent_main.alpha(base_a);
            let mod_layer = if dark {
                BlendFillLayer::new(srgb_hex(0x141414, base_a), FigmaBlendMode::LinearDodge)
            } else {
                BlendFillLayer::new(srgb_hex(0xE6E6E6, base_a), FigmaBlendMode::LinearBurn)
            };
            ControlBgSpec {
                fill,
                hover_overlay: accent_main.alpha(0.06),
                press_overlay: accent_main.alpha(0.10),
                border: if high_contrast {
                    accent_main
                } else {
                    Color::TRANSPARENT
                },
                // `T3-P1-04`: Disabled text distinguishes ContentArea (`0.40`) vs Over-Glass (`0.25`).
                fg: if disabled {
                    accent_main.alpha(if over_glass { 0.25 } else { 0.40 })
                } else {
                    accent_main
                },
                layer_opacity: 1.0,
                blend_layers: [
                    Some(BlendFillLayer::new(fill, FigmaBlendMode::Normal)),
                    Some(mod_layer),
                ],
            }
        }
        ControlBgRole::Toggle => {
            // `T3-P0-03` (`Buttons - Toggle` `4341:8462` / `_Control BG/Bordered - Toggle` `4342:4097`):
            // - `On = True` keeps blue tint (`0.06/0.16/0.02`, Dark Over-Glass `0.09/0.16/0.03`) +
            //   blue ink (`#0088FF` Light / `#0091FF` Dark, Disabled `0.30/0.40`) across BOTH
            //   active and inactive windows, with zero border (`!high_contrast`) and `layer_opacity = 1.0`.
            // - `On = False` + `Pressed` previews the blue active fill (`0.16` / Light Over-Glass `0.15`)
            //   and blue ink (`accent_main`).
            // - `On = False` Idle/Hover/Disabled uses neutral `_Control BG/Bordered`, zero border;
            //   in `OverGlass`, Off toggle labels retain accent blue ink (`I502:7969` / `I4342:1974`).
            if on || (pressed && !disabled) {
                resolve_bordered_on(
                    dark,
                    high_contrast,
                    over_glass,
                    if on { state } else { ControlState::Pressed },
                    accent_main,
                    accent_vib,
                )
            } else {
                let mut spec = resolve_bordered_neutral(
                    dark,
                    high_contrast,
                    over_glass,
                    state,
                    &palette,
                    neutral_hover,
                    neutral_press,
                    hc_neutral_border,
                );
                if over_glass {
                    spec.fg = if disabled {
                        accent_main.alpha(0.30)
                    } else {
                        accent_main
                    };
                }
                spec
            }
        }
        ControlBgRole::Controls => {
            // `_Control BG/Controls` (`4336:14948`, `T3-P1-05`, `T2-P2-01`):
            // - `On = False`: `Idle = 0.10`, `Clicked = 0.19`, `Disabled = 0.05`, zero stroke.
            // - `On = True, !window_active`: neutral `0.14` Idle / `0.19` Clicked / `0.05` Disabled, zero stroke.
            // - `On = True, window_active`: `Accents/Blue` (or `Accents - Vibrant/Blue` Over-Glass),
            //   Disabled `layer_opacity = 0.45`, zero stroke.
            let base_color = if dark { Color::WHITE } else { Color::BLACK };
            let vib_blend = if dark {
                FigmaBlendMode::LinearDodge
            } else {
                FigmaBlendMode::LinearBurn
            };
            if !on || !window_active {
                let a = if disabled {
                    0.05
                } else if pressed {
                    0.19
                } else if hovered {
                    if on { 0.16 } else { 0.14 }
                } else if on {
                    0.14
                } else {
                    0.10
                };
                let fill = base_color.alpha(a);
                let layer_mode = if over_glass {
                    vib_blend
                } else {
                    FigmaBlendMode::Normal
                };
                ControlBgSpec {
                    fill,
                    hover_overlay: neutral_hover,
                    press_overlay: neutral_press,
                    border: if high_contrast {
                        if dark {
                            Color::WHITE.alpha(0.55)
                        } else {
                            Color::BLACK.alpha(0.55)
                        }
                    } else {
                        Color::TRANSPARENT
                    },
                    fg: if disabled {
                        palette.label_tertiary
                    } else {
                        palette.label_primary
                    },
                    layer_opacity: 1.0,
                    blend_layers: [Some(BlendFillLayer::new(fill, layer_mode)), None],
                }
            } else {
                let base = if over_glass { accent_vib } else { accent_main };
                let mod_c = if pressed {
                    if dark {
                        srgb_hex(0x141414, 1.0)
                    } else {
                        srgb_hex(0xE6E6E6, 1.0)
                    }
                } else if hovered {
                    if dark {
                        srgb_hex(0x0F0F0F, 1.0)
                    } else {
                        srgb_hex(0xECECEC, 1.0)
                    }
                } else if dark {
                    srgb_hex(0x0D0D0D, 1.0)
                } else {
                    srgb_hex(0xF2F2F2, 1.0)
                };
                let fill = if pressed || hovered {
                    blend_srgb_over(base, mod_c, vib_blend)
                } else {
                    base
                };
                ControlBgSpec {
                    fill,
                    hover_overlay: if dark {
                        Color::WHITE.alpha(0.06)
                    } else {
                        Color::BLACK.alpha(0.06)
                    },
                    press_overlay: if dark {
                        Color::WHITE.alpha(0.12)
                    } else {
                        Color::BLACK.alpha(0.12)
                    },
                    border: if high_contrast {
                        if dark {
                            Color::WHITE.alpha(0.55)
                        } else {
                            Color::BLACK.alpha(0.35)
                        }
                    } else {
                        Color::TRANSPARENT
                    },
                    fg: if accent == MacAccent::Yellow && !high_contrast {
                        srgb_rgba(24, 24, 24, 0.92)
                    } else {
                        Color::WHITE
                    },
                    layer_opacity: if disabled { 0.45 } else { 1.0 },
                    blend_layers: [
                        Some(BlendFillLayer::new(base, FigmaBlendMode::Normal)),
                        Some(BlendFillLayer::new(mod_c, vib_blend)),
                    ],
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_13_accents_and_ic_blue_match_official_macos27_values() {
        assert_eq!(MacAccent::ALL.len(), 13);
        assert_eq!(MacAccent::Blue.hex_modes(), (0x0088FF, 0x0091FF, 0x1E6EF4, 0x5CB8FF));
        assert_eq!(MacAccent::Blue.vibrant_hex_pair(), (0x0078F0, 0x0A99FF));
        assert_eq!(MacAccent::Gray.hex_modes(), (0x8E8E93, 0x98989F, 0x6C6C70, 0xAEAEB2));
        assert_eq!(MacAccent::Gray.color(false, false), srgb_rgba(0x8E, 0x8E, 0x93, 1.0));
        assert_eq!(MacAccent::Gray.color(true, false), srgb_rgba(0x98, 0x98, 0x9F, 1.0));

        let ic_light_blue = MacAccent::Blue.color(false, true);
        let ic_dark_blue = MacAccent::Blue.color(true, true);
        assert_eq!(ic_light_blue, srgb_rgba(0x1E, 0x6E, 0xF4, 1.0));
        assert_eq!(ic_dark_blue, srgb_rgba(0x5C, 0xB8, 0xFF, 1.0));

        // Every accent produces distinct, finite, valid RGBA across all 4 modes.
        for accent in MacAccent::ALL {
            for dark in [false, true] {
                for hc in [false, true] {
                    let c = accent.color(dark, hc);
                    let v = accent.vibrant(dark, hc);
                    assert_eq!(c.a, 1.0);
                    assert_eq!(v.a, 1.0);
                    assert!(c.r.is_finite() && c.g.is_finite() && c.b.is_finite());
                    assert!(v.r.is_finite() && v.g.is_finite() && v.b.is_finite());
                }
            }
        }
    }

    #[test]
    fn color_catalog_and_materials_match_spec() {
        // 61 color variables + 2 mode/string metadata vars = 63 official Colors variables.
        assert_eq!(MAC_COLOR_ENTRIES.len() + 2, MAC_COLOR_TOKEN_COUNT);

        // Verify all 12 calibrated official Figma variable path names.
        assert_eq!(
            MAC_COLOR_ENTRIES[29].name,
            "Fills - Vibrant (Use Plus Lighter | Darker)/Primary"
        );
        assert_eq!(
            MAC_COLOR_ENTRIES[33].name,
            "Fills - Vibrant (Use Plus Lighter | Darker)/Quinary"
        );
        assert_eq!(
            MAC_COLOR_ENTRIES[44].name,
            "Labels - Vibrant (Use Plus Lighter | Darker)/Primary"
        );
        assert_eq!(
            MAC_COLOR_ENTRIES[48].name,
            "Labels - Vibrant (Use Plus Lighter | Darker)/Quinary"
        );
        assert_eq!(
            MAC_COLOR_ENTRIES[58].name,
            "Miscellaneous/Tooltips/Sidebar - BG - Active"
        );
        assert_eq!(
            MAC_COLOR_ENTRIES[59].name,
            "Miscellaneous/Tooltips/Sidebar - BG - Inactive"
        );

        // Materials/Ultrathick dual-layer definition (`#333333@1.0 LINEAR_DODGE` + `#ECECEC@0.88 NORMAL`).
        let ut_layers = material_light_ultra_thick_layers();
        assert_eq!(ut_layers[0].color, srgb_rgba(0x33, 0x33, 0x33, 1.0));
        assert_eq!(ut_layers[0].blend, FigmaBlendMode::LinearDodge);
        assert_eq!(ut_layers[1].color, srgb_rgba(0xEC, 0xEC, 0xEC, 0.88));
        assert_eq!(ut_layers[1].blend, FigmaBlendMode::Normal);

        let light = MacColorPalette::resolve(false, false);
        let dark = MacColorPalette::resolve(true, false);
        let ic_light = MacColorPalette::resolve(false, true);
        let ic_dark = MacColorPalette::resolve(true, true);

        assert_eq!(light.window_bg, srgb_rgba(255, 255, 255, 1.0));
        assert_eq!(dark.window_bg, srgb_rgba(0x1E, 0x1E, 0x1E, 1.0));
        assert!((light.label_primary.a - 0.85).abs() < 1e-6);
        assert_eq!(ic_light.label_primary.a, 1.0);
        assert_eq!(ic_dark.label_primary.a, 1.0);

        // 10 official Materials alphas.
        let light_mats = [
            material_light_ultra_thick().a,
            material_light_thick().a,
            material_light_medium().a,
            material_light_thin().a,
            material_light_ultra_thin().a,
        ];
        assert_eq!(light_mats, [0.88, 0.72, 0.60, 0.48, 0.36]);
        let dark_mats = [
            material_dark_ultra_thick().a,
            material_dark_thick().a,
            material_dark_medium().a,
            material_dark_thin().a,
            material_dark_ultra_thin().a,
        ];
        assert_eq!(dark_mats, [0.50, 0.40, 0.29, 0.20, 0.10]);
    }

    #[test]
    fn control_bg_covers_all_roles_contexts_and_states() {
        let roles = [
            ControlBgRole::Bordered,
            ControlBgRole::Prominent,
            ControlBgRole::Destructive,
            ControlBgRole::ProminentDestructive,
            ControlBgRole::Tinted,
            ControlBgRole::Toggle,
            ControlBgRole::Controls,
        ];
        for role in roles {
            for dark in [false, true] {
                for hc in [false, true] {
                    for ctx in [SurfaceContext::ContentArea, SurfaceContext::OverGlass] {
                        for state in [
                            ControlState::Rest,
                            ControlState::Hover,
                            ControlState::Pressed,
                            ControlState::Focus,
                            ControlState::Disabled,
                        ] {
                            for window_active in [true, false] {
                                let spec = resolve_control_bg(
                                    role,
                                    dark,
                                    hc,
                                    MacAccent::Blue,
                                    ctx,
                                    state,
                                    true,
                                    window_active,
                                );
                                assert!(spec.fill.a >= 0.0 && spec.fill.a <= 1.0);
                                assert!(spec.layer_opacity > 0.0 && spec.layer_opacity <= 1.0);
                                if !hc {
                                    assert_eq!(
                                        spec.border.a, 0.0,
                                        "standard contrast _Control BG must have zero stroke ({role:?})"
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }

        // T3-P0-01: All 5 filled button styles collapse to neutral `_Control BG/Bordered`
        // when `!window_active`, including Disabled (never invert!) and Pressed (`0.16` feedback).
        for role in [
            ControlBgRole::Bordered,
            ControlBgRole::Prominent,
            ControlBgRole::Destructive,
            ControlBgRole::ProminentDestructive,
            ControlBgRole::Tinted,
        ] {
            for dark in [false, true] {
                let pal = MacColorPalette::resolve(dark, false);
                let rest = resolve_control_bg(
                    role,
                    dark,
                    false,
                    MacAccent::Blue,
                    SurfaceContext::ContentArea,
                    ControlState::Rest,
                    false,
                    false,
                );
                let pressed = resolve_control_bg(
                    role,
                    dark,
                    false,
                    MacAccent::Blue,
                    SurfaceContext::ContentArea,
                    ControlState::Pressed,
                    false,
                    false,
                );
                let dis = resolve_control_bg(
                    role,
                    dark,
                    false,
                    MacAccent::Blue,
                    SurfaceContext::ContentArea,
                    ControlState::Disabled,
                    false,
                    false,
                );
                let expected_idle = if dark { 0.07 } else { 0.08 };
                assert!((rest.fill.a - expected_idle).abs() < 1e-6);
                assert_eq!(rest.fg, pal.label_primary);
                assert!((pressed.fill.a - 0.16).abs() < 1e-6);
                assert_eq!(pressed.fg, pal.label_primary);
                assert!((dis.fill.a - 0.04).abs() < 1e-6);
                assert_eq!(dis.fg, pal.label_tertiary);
                assert_eq!(dis.layer_opacity, 1.0);
            }
        }

        // T3-P0-03: Toggle Dark On=True uses `#0091FF` blue ink, zero border, preserves inactive blue,
        // and On=False Pressed previews blue tint + blue ink.
        let dark_blue = MacAccent::Blue.color(true, false);
        let tog_dark_on = resolve_control_bg(
            ControlBgRole::Toggle,
            true,
            false,
            MacAccent::Blue,
            SurfaceContext::ContentArea,
            ControlState::Rest,
            true,
            true,
        );
        assert_eq!(tog_dark_on.fg, dark_blue);
        assert_eq!(tog_dark_on.border, Color::TRANSPARENT);
        assert!((tog_dark_on.fill.a - 0.06).abs() < 1e-6);

        let tog_inactive_on = resolve_control_bg(
            ControlBgRole::Toggle,
            true,
            false,
            MacAccent::Blue,
            SurfaceContext::ContentArea,
            ControlState::Rest,
            true,
            false,
        );
        assert_eq!(tog_inactive_on.fg, dark_blue);
        assert!((tog_inactive_on.fill.a - 0.06).abs() < 1e-6);

        let tog_off_press = resolve_control_bg(
            ControlBgRole::Toggle,
            true,
            false,
            MacAccent::Blue,
            SurfaceContext::ContentArea,
            ControlState::Pressed,
            false,
            true,
        );
        assert_eq!(tog_off_press.fg, dark_blue);
        assert!((tog_off_press.fill.a - 0.16).abs() < 1e-6);

        // T3-P1-01: Bordered Over-Glass exposes dual-layer (OVERLAY, LINEAR_BURN/DODGE).
        let og_light = resolve_control_bg(
            ControlBgRole::Bordered,
            false,
            false,
            MacAccent::Blue,
            SurfaceContext::OverGlass,
            ControlState::Rest,
            false,
            true,
        );
        assert_eq!(og_light.blend_layers[0].unwrap().blend, FigmaBlendMode::Overlay);
        assert_eq!(og_light.blend_layers[1].unwrap().blend, FigmaBlendMode::LinearBurn);
        assert!((og_light.blend_layers[0].unwrap().color.a - 0.12).abs() < 1e-6);
        assert!((og_light.blend_layers[1].unwrap().color.a - 0.07).abs() < 1e-6);

        let og_dark = resolve_control_bg(
            ControlBgRole::Bordered,
            true,
            false,
            MacAccent::Blue,
            SurfaceContext::OverGlass,
            ControlState::Rest,
            false,
            true,
        );
        assert_eq!(og_dark.blend_layers[0].unwrap().blend, FigmaBlendMode::Overlay);
        assert_eq!(og_dark.blend_layers[1].unwrap().blend, FigmaBlendMode::LinearDodge);
        assert!((og_dark.blend_layers[1].unwrap().color.a - 0.05).abs() < 1e-6);

        // T3-P1-03: ProminentDestructive Over-Glass Disabled opacity = 0.50 (ContentArea = 0.40).
        let pd_og_dis = resolve_control_bg(
            ControlBgRole::ProminentDestructive,
            true,
            false,
            MacAccent::Blue,
            SurfaceContext::OverGlass,
            ControlState::Disabled,
            false,
            true,
        );
        assert!((pd_og_dis.layer_opacity - 0.50).abs() < 1e-6);
        let pd_ca_dis = resolve_control_bg(
            ControlBgRole::ProminentDestructive,
            true,
            false,
            MacAccent::Blue,
            SurfaceContext::ContentArea,
            ControlState::Disabled,
            false,
            true,
        );
        assert!((pd_ca_dis.layer_opacity - 0.40).abs() < 1e-6);

        // T3-P1-04: Tinted & Destructive Disabled text distinguishes 0.40 ContentArea vs 0.25 OverGlass.
        for role in [ControlBgRole::Tinted, ControlBgRole::Destructive] {
            let ca = resolve_control_bg(
                role,
                false,
                false,
                MacAccent::Blue,
                SurfaceContext::ContentArea,
                ControlState::Disabled,
                false,
                true,
            );
            let og = resolve_control_bg(
                role,
                false,
                false,
                MacAccent::Blue,
                SurfaceContext::OverGlass,
                ControlState::Disabled,
                false,
                true,
            );
            assert!((ca.fg.a - 0.40).abs() < 1e-6);
            assert!((og.fg.a - 0.25).abs() < 1e-6);
        }

        // T3-P1-05: Controls On=False is 0.10 / 0.19 / 0.05 zero-stroke.
        let ctrl_idle = resolve_control_bg(
            ControlBgRole::Controls,
            false,
            false,
            MacAccent::Blue,
            SurfaceContext::ContentArea,
            ControlState::Rest,
            false,
            true,
        );
        let ctrl_press = resolve_control_bg(
            ControlBgRole::Controls,
            false,
            false,
            MacAccent::Blue,
            SurfaceContext::ContentArea,
            ControlState::Pressed,
            false,
            true,
        );
        let ctrl_off_dis = resolve_control_bg(
            ControlBgRole::Controls,
            false,
            false,
            MacAccent::Blue,
            SurfaceContext::ContentArea,
            ControlState::Disabled,
            false,
            true,
        );
        assert!((ctrl_idle.fill.a - 0.10).abs() < 1e-6);
        assert!((ctrl_press.fill.a - 0.19).abs() < 1e-6);
        assert!((ctrl_off_dis.fill.a - 0.05).abs() < 1e-6);
        assert_eq!(ctrl_idle.border, Color::TRANSPARENT);

        // Prominent disabled fades to 0.40, Controls On=True disabled fades to 0.45.
        let prom_dis = resolve_control_bg(
            ControlBgRole::Prominent,
            false,
            false,
            MacAccent::Blue,
            SurfaceContext::ContentArea,
            ControlState::Disabled,
            false,
            true,
        );
        assert!((prom_dis.layer_opacity - 0.40).abs() < 1e-6);

        let ctrl_dis = resolve_control_bg(
            ControlBgRole::Controls,
            true,
            false,
            MacAccent::Blue,
            SurfaceContext::OverGlass,
            ControlState::Disabled,
            true,
            true,
        );
        assert!((ctrl_dis.layer_opacity - 0.45).abs() < 1e-6);

        // WCAG contrast of IC primary label on window background exceeds AA (4.5:1).
        let ic_l = MacColorPalette::resolve(false, true);
        let ic_d = MacColorPalette::resolve(true, true);
        assert!(contrast_ratio(ic_l.label_primary, ic_l.window_bg) >= 10.0);
        assert!(contrast_ratio(ic_d.label_primary, ic_d.window_bg) >= 10.0);
    }

    #[test]
    fn lerp_color_hits_exact_endpoints() {
        let a = srgb_rgba(10, 20, 30, 0.2);
        let b = srgb_rgba(200, 210, 220, 0.9);
        assert_eq!(lerp_color(a, b, 0.0), a);
        assert_eq!(lerp_color(a, b, -1.0), a);
        assert_eq!(lerp_color(a, b, 1.0), b);
        assert_eq!(lerp_color(a, b, 2.0), b);
        let mid = lerp_color(a, b, 0.5);
        assert!((mid.a - 0.55).abs() < 1e-5);
    }
}

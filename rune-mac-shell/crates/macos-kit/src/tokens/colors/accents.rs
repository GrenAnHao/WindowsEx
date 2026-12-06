use rune::Color;

use super::blend::srgb_hex;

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

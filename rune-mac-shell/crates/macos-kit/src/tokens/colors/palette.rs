use rune::Color;

use super::blend::srgb_hex;

/// Total number of official `Colors` collection tokens defined in macOS 27.0.2.
pub const MAC_COLOR_TOKEN_COUNT: usize = 63;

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

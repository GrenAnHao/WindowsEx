use serde::{Deserialize, Serialize};

/// Canonical Apple HIG desktop & accessory widget sizes (DIPs).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum WidgetSize { Small, Medium, Large, XLarge, AccCircular, AccCorner, AccRect, AccInline }

struct SizeSpec { dim: (f32, f32), outer_r: f32, pad: f32, span: (u16, u16), id: &'static str, aliases: &'static [&'static str], acc: bool }

const SIZE_SPECS: [SizeSpec; 8] = [
    SizeSpec { dim: (164.0, 164.0), outer_r: 22.0, pad: 14.0, span: (1, 1), id: "small", aliases: &["s", "systemsmall"], acc: false },
    SizeSpec { dim: (344.0, 164.0), outer_r: 22.0, pad: 14.0, span: (2, 1), id: "medium", aliases: &["m", "systemmedium"], acc: false },
    SizeSpec { dim: (344.0, 344.0), outer_r: 22.0, pad: 14.0, span: (2, 2), id: "large", aliases: &["l", "systemlarge"], acc: false },
    SizeSpec { dim: (704.0, 344.0), outer_r: 22.0, pad: 14.0, span: (4, 2), id: "xlarge", aliases: &["xl", "systemextralarge"], acc: false },
    SizeSpec { dim: (76.0, 76.0), outer_r: 38.0, pad: 6.0, span: (1, 1), id: "acc_circular", aliases: &["circular"], acc: true },
    SizeSpec { dim: (76.0, 76.0), outer_r: 16.0, pad: 8.0, span: (1, 1), id: "acc_corner", aliases: &["corner"], acc: true },
    SizeSpec { dim: (168.0, 76.0), outer_r: 16.0, pad: 8.0, span: (1, 1), id: "acc_rect", aliases: &["rectangular"], acc: true },
    SizeSpec { dim: (344.0, 32.0), outer_r: 16.0, pad: 6.0, span: (1, 1), id: "acc_inline", aliases: &["inline"], acc: true },
];

impl WidgetSize {
    pub const ALL_STANDARD: [Self; 4] = [Self::Small, Self::Medium, Self::Large, Self::XLarge];
    pub const ALL_ACCESSORY: [Self; 4] = [Self::AccCircular, Self::AccCorner, Self::AccRect, Self::AccInline];
    pub const ALL: [Self; 8] = [Self::Small, Self::Medium, Self::Large, Self::XLarge, Self::AccCircular, Self::AccCorner, Self::AccRect, Self::AccInline];

    #[inline] pub const fn dimensions_dip(self) -> (f32, f32) { SIZE_SPECS[self as usize].dim }
    #[inline] pub const fn is_accessory(self) -> bool { SIZE_SPECS[self as usize].acc }
    #[inline] pub const fn outer_radius_dip(self) -> f32 { SIZE_SPECS[self as usize].outer_r }
    #[inline] pub const fn inner_padding_dip(self) -> f32 { SIZE_SPECS[self as usize].pad }
    #[inline] pub const fn inner_radius_dip(self) -> f32 { let r = self.outer_radius_dip() - self.inner_padding_dip(); if r > 4.0 { r } else { 4.0 } }
    #[inline] pub const fn grid_span(self) -> (u16, u16) { SIZE_SPECS[self as usize].span }
    pub const fn as_str_id(self) -> &'static str { SIZE_SPECS[self as usize].id }

    /// Parses a widget size identifier (case-insensitive).
    pub fn from_str_id(raw: &str) -> Option<Self> {
        let s = raw.trim();
        Self::ALL.into_iter().find(|&sz| s.eq_ignore_ascii_case(SIZE_SPECS[sz as usize].id) || SIZE_SPECS[sz as usize].aliases.iter().any(|a| s.eq_ignore_ascii_case(a)))
    }
}

/// Active Apple HIG visual rendering treatment applied to a widget card.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum WidgetRenderMode { #[default] FullColor, Vibrant, Clear, Tinted }

impl WidgetRenderMode {
    pub const fn as_str_id(self) -> &'static str {
        match self { Self::FullColor => "full_color", Self::Vibrant => "vibrant", Self::Clear => "clear", Self::Tinted => "tinted" }
    }
    /// Parses a render mode string identifier (case-insensitive).
    pub fn from_str_id(raw: &str) -> Option<Self> {
        let s = raw.trim();
        let pairs: &[(&[&str], Self)] = &[
            (&["full_color", "fullcolor", "full"], Self::FullColor),
            (&["vibrant", "monochrome"], Self::Vibrant),
            (&["clear", "glass"], Self::Clear),
            (&["tinted", "accented"], Self::Tinted),
        ];
        pairs.iter().find(|(ks, _)| ks.iter().any(|k| s.eq_ignore_ascii_case(k))).map(|&(_, m)| m)
    }
}

/// Global user appearance policy governing desktop widgets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum WidgetAppearancePolicy { Auto, #[default] AlwaysFullColor, AlwaysVibrant, AlwaysClear, AlwaysTinted }

impl WidgetAppearancePolicy {
    /// Resolves effective [`WidgetRenderMode`] from the policy and desktop focus state.
    #[inline]
    pub const fn resolve(self, desktop_focused: bool) -> WidgetRenderMode {
        match self {
            Self::Auto => if desktop_focused { WidgetRenderMode::FullColor } else { WidgetRenderMode::Vibrant },
            Self::AlwaysFullColor => WidgetRenderMode::FullColor, Self::AlwaysVibrant => WidgetRenderMode::Vibrant,
            Self::AlwaysClear => WidgetRenderMode::Clear, Self::AlwaysTinted => WidgetRenderMode::Tinted,
        }
    }
}

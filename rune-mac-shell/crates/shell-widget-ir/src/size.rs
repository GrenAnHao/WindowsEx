use serde::{Deserialize, Serialize};

/// Canonical Apple HIG desktop & accessory widget sizes (DIPs).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum WidgetSize {
    /// Standard desktop Small square (`164 x 164 DIP`).
    Small,
    /// Standard desktop Medium wide rectangle (`344 x 164 DIP`).
    Medium,
    /// Standard desktop Large square (`344 x 344 DIP`).
    Large,
    /// Standard desktop Extra Large (`704 x 344 DIP`).
    XLarge,
    /// Accessory circular badge (`76 x 76 DIP`).
    AccCircular,
    /// Accessory corner complication (`76 x 76 DIP`).
    AccCorner,
    /// Accessory rectangular lockscreen / Notification Center slot (`168 x 76 DIP`).
    AccRect,
    /// Accessory single-line header banner (`344 x 32 DIP`).
    AccInline,
}

impl WidgetSize {
    /// All four standard desktop widget sizes.
    pub const ALL_STANDARD: [Self; 4] = [Self::Small, Self::Medium, Self::Large, Self::XLarge];
    /// All four accessory / Notification Center widget sizes.
    pub const ALL_ACCESSORY: [Self; 4] = [
        Self::AccCircular,
        Self::AccCorner,
        Self::AccRect,
        Self::AccInline,
    ];
    /// Every supported widget size variant.
    pub const ALL: [Self; 8] = [
        Self::Small,
        Self::Medium,
        Self::Large,
        Self::XLarge,
        Self::AccCircular,
        Self::AccCorner,
        Self::AccRect,
        Self::AccInline,
    ];

    /// Canonical `(width_dip, height_dip)` matching `SIZE_SPECS` in the HIG specification.
    #[inline]
    pub const fn dimensions_dip(self) -> (f32, f32) {
        match self {
            Self::Small => (164.0, 164.0),
            Self::Medium => (344.0, 164.0),
            Self::Large => (344.0, 344.0),
            Self::XLarge => (704.0, 344.0),
            Self::AccCircular | Self::AccCorner => (76.0, 76.0),
            Self::AccRect => (168.0, 76.0),
            Self::AccInline => (344.0, 32.0),
        }
    }

    /// Returns `true` for accessory-family sizes displayed in Notification Center / AOD preview.
    #[inline]
    pub const fn is_accessory(self) -> bool {
        matches!(
            self,
            Self::AccCircular | Self::AccCorner | Self::AccRect | Self::AccInline
        )
    }

    /// Continuous squircle outer corner radius (DIPs): `22.0` standard, `38.0` circle, `16.0` rect.
    #[inline]
    pub const fn outer_radius_dip(self) -> f32 {
        match self {
            Self::Small | Self::Medium | Self::Large | Self::XLarge => 22.0,
            Self::AccCircular => 38.0,
            Self::AccCorner | Self::AccRect | Self::AccInline => 16.0,
        }
    }

    /// Canonical inner edge margin (DIPs): `14.0` standard concentric (`22 = 14 + 8`).
    #[inline]
    pub const fn inner_padding_dip(self) -> f32 {
        match self {
            Self::Small | Self::Medium | Self::Large | Self::XLarge => 14.0,
            Self::AccCorner | Self::AccRect => 8.0,
            Self::AccCircular | Self::AccInline => 6.0,
        }
    }

    /// Concentric nested platter corner radius (`R_inner = R_outer - Padding`).
    #[inline]
    pub const fn inner_radius_dip(self) -> f32 {
        let r = self.outer_radius_dip() - self.inner_padding_dip();
        if r > 4.0 { r } else { 4.0 }
    }

    /// Desktop slot span `(cols, rows)` on the `180 DIP` grid step (`164 + 16`).
    #[inline]
    pub const fn grid_span(self) -> (u16, u16) {
        match self {
            Self::Small => (1, 1),
            Self::Medium => (2, 1),
            Self::Large => (2, 2),
            Self::XLarge => (4, 2),
            Self::AccCircular | Self::AccCorner | Self::AccRect | Self::AccInline => (1, 1),
        }
    }

    /// Canonical lowercase identifier shared with Rune scripts, CLI flags, and JSON layouts.
    pub const fn as_str_id(self) -> &'static str {
        match self {
            Self::Small => "small",
            Self::Medium => "medium",
            Self::Large => "large",
            Self::XLarge => "xlarge",
            Self::AccCircular => "acc_circular",
            Self::AccCorner => "acc_corner",
            Self::AccRect => "acc_rect",
            Self::AccInline => "acc_inline",
        }
    }

    /// Parses a widget size identifier (case-insensitive).
    pub fn from_str_id(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "small" | "s" | "systemsmall" => Some(Self::Small),
            "medium" | "m" | "systemmedium" => Some(Self::Medium),
            "large" | "l" | "systemlarge" => Some(Self::Large),
            "xlarge" | "xl" | "systemextralarge" => Some(Self::XLarge),
            "acc_circular" | "circular" => Some(Self::AccCircular),
            "acc_corner" | "corner" => Some(Self::AccCorner),
            "acc_rect" | "rectangular" => Some(Self::AccRect),
            "acc_inline" | "inline" => Some(Self::AccInline),
            _ => None,
        }
    }
}

/// Active Apple HIG visual rendering treatment applied to a widget card.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum WidgetRenderMode {
    /// Rich full-color foreground and custom gradients/photo palettes.
    #[default]
    FullColor,
    /// Desktop backgrounded monochrome mode: custom fills fade out while foreground stays crisp
    /// at full opacity (`alpha = 1.0`) across Rec.709 3-tier grayscale.
    Vibrant,
    /// High-translucency Liquid Glass substrate with specular rim highlights.
    Clear,
    /// Accent-tinted monochrome Liquid Glass styling.
    Tinted,
}

impl WidgetRenderMode {
    /// Canonical lowercase name used in CLI arguments and JSON diagnostics.
    pub const fn as_str_id(self) -> &'static str {
        match self {
            Self::FullColor => "full_color",
            Self::Vibrant => "vibrant",
            Self::Clear => "clear",
            Self::Tinted => "tinted",
        }
    }

    /// Parses a render mode string identifier (case-insensitive).
    pub fn from_str_id(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "full_color" | "fullcolor" | "full" => Some(Self::FullColor),
            "vibrant" | "monochrome" => Some(Self::Vibrant),
            "clear" | "glass" => Some(Self::Clear),
            "tinted" | "accented" => Some(Self::Tinted),
            _ => None,
        }
    }
}

/// Global user appearance policy governing desktop widgets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum WidgetAppearancePolicy {
    /// Follows desktop focus automatically (`FullColor` when Desktop active, `Vibrant` when app active).
    Auto,
    #[default]
    AlwaysFullColor,
    AlwaysVibrant,
    AlwaysClear,
    AlwaysTinted,
}

impl WidgetAppearancePolicy {
    /// Resolves effective [`WidgetRenderMode`] from the policy and desktop focus state.
    #[inline]
    pub const fn resolve(self, desktop_focused: bool) -> WidgetRenderMode {
        match self {
            Self::Auto => {
                if desktop_focused {
                    WidgetRenderMode::FullColor
                } else {
                    WidgetRenderMode::Vibrant
                }
            }
            Self::AlwaysFullColor => WidgetRenderMode::FullColor,
            Self::AlwaysVibrant => WidgetRenderMode::Vibrant,
            Self::AlwaysClear => WidgetRenderMode::Clear,
            Self::AlwaysTinted => WidgetRenderMode::Tinted,
        }
    }
}

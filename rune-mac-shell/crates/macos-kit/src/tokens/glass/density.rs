use rune::Color;

use super::presets::GlassTier;
use super::super::colors::srgb_rgba;

/// Tier 1 (`TransientLens`) blur sigma range in DIPs (`0.0..=2.0 px`).
pub const OPTICAL_TIER1_BLUR_SIGMA_PX: f32 = 0.0;
pub const OPTICAL_TIER1_BLUR_SIGMA_MAX_PX: f32 = 2.0;
/// Tier 2 (`FloatingMenuAndPopover`) Gaussian blur sigma in DIPs (`28.0 px`).
pub const OPTICAL_TIER2_BLUR_SIGMA_PX: f32 = 28.0;
/// Tier 3 (`ModalPanelAndSheet`) Gaussian blur sigma in DIPs (`36.0 px`).
pub const OPTICAL_TIER3_BLUR_SIGMA_PX: f32 = 36.0;
/// Tier 4 (`SystemAlert`) Gaussian blur sigma in DIPs (`42.0 px`).
pub const OPTICAL_TIER4_BLUR_SIGMA_PX: f32 = 42.0;
/// Module 6 smoked frosted input surface blur sigma in DIPs (`12.0 px`).
pub const INPUT_BLUR_SIGMA_PX: f32 = 12.0;

/// Four-tier macOS 27 Liquid Glass optical density ladder ensuring crisp legibility on
/// text-bearing overlays while keeping transient refractive lenses crystal-clear.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OpticalDensityTier {
    /// Tier 1: Switch/Slider active thumbs & Optical Lab Free Lens (`blur_sigma: 0..2px`,
    /// Dark `rgba(255,255,255,0.03)` / Light `rgba(255,255,255,0.05)`, full 3D Snell refraction).
    TransientLens,
    /// Tier 2: `MacMenu`, `ContextMenu`, `PopUpButton` dropdown, `MacPopover`, `MacTooltip`
    /// (`blur_sigma: 28px`, Dark `rgba(30,30,36,0.78)` + Vibrancy `1.5x` / Light `rgba(246,246,249,0.84)`,
    /// `3.0 DIP` micro bevel highlight, `0.5 DIP` outer dark ring + `0.5 DIP` top inner highlight).
    FloatingMenuAndPopover,
    /// Tier 3: `MacSaveDialog`, `MacSheet`, `NotificationBanner`, `MiniHud`
    /// (`blur_sigma: 36px`, Dark `rgba(36,36,42,0.88)` / Light `rgba(248,248,250,0.91)`).
    ModalPanelAndSheet,
    /// Tier 4: `MacAlert` modal & inline alert
    /// (`blur_sigma: 42px`, Dark `rgba(42,42,48,0.94)` / Light `rgba(250,250,252,0.96)`).
    SystemAlert,
}

/// Resolved optical parameters for an [`OpticalDensityTier`] in Light or Dark mode.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OpticalDensitySpec {
    pub tier: OpticalDensityTier,
    /// True physical/DIP Gaussian blur standard deviation (`0.0`, `28.0`, `36.0`, `42.0`).
    pub blur_sigma_px: f32,
    /// Value passed to `macos_optical::LiquidGlassSpec::frost_radius` (`2.0 * blur_sigma_px`, compensating
    /// Rune's `0.5 * spec.frost_radius` pyramid sigma factor).
    pub frost_radius_pt: f32,
    /// Locked Frame-0 frost blend ratio (`0.0` for Tier 1, `1.0` for Tiers 2-4).
    pub frost_mix: f32,
    /// Surface sRGB tint `[r, g, b, a]` in `0.0..=1.0`.
    pub base_tint_srgb: [f32; 4],
    /// Backdrop vibrancy chroma saturation boost (`1.5` for Tier 2 Dark, `1.0` otherwise).
    pub vibrancy_saturation: f32,
    /// Micro bevel edge highlight band width in DIPs (`3.0` for Tiers 2-4, `12.0` for Tier 1).
    pub micro_bevel_dip: f32,
    /// Outer dark contrast contour ring width in DIPs (`0.5`).
    pub outer_dark_ring_dip: f32,
    /// Outer dark contrast contour ring alpha (`0.32` Dark / `0.14` Light for Tiers 2-4).
    pub outer_dark_ring_alpha: f32,
    /// Top inner specular highlight thickness in DIPs (`0.5`).
    pub top_inner_highlight_dip: f32,
    /// Top inner specular highlight alpha (`0.22` Dark / `0.60` Light).
    pub top_inner_highlight_alpha: f32,
}

#[inline]
fn srgb4_to_color(c: [f32; 4]) -> Color {
    srgb_rgba(
        (c[0].clamp(0.0, 1.0) * 255.0).round() as u8,
        (c[1].clamp(0.0, 1.0) * 255.0).round() as u8,
        (c[2].clamp(0.0, 1.0) * 255.0).round() as u8,
        c[3].clamp(0.0, 1.0),
    )
}

impl OpticalDensityTier {
    pub const ALL: [Self; 4] = [
        Self::TransientLens,
        Self::FloatingMenuAndPopover,
        Self::ModalPanelAndSheet,
        Self::SystemAlert,
    ];

    /// Target Gaussian blur sigma in DIPs (`0.0`, `28.0`, `36.0`, `42.0`).
    #[inline]
    pub const fn blur_sigma_px(self) -> f32 {
        match self {
            Self::TransientLens => OPTICAL_TIER1_BLUR_SIGMA_PX,
            Self::FloatingMenuAndPopover => OPTICAL_TIER2_BLUR_SIGMA_PX,
            Self::ModalPanelAndSheet => OPTICAL_TIER3_BLUR_SIGMA_PX,
            Self::SystemAlert => OPTICAL_TIER4_BLUR_SIGMA_PX,
        }
    }

    /// Compensated `LiquidGlassSpec::frost_radius` (`2.0 * blur_sigma_px`) so Rune's 7-level
    /// Kawase blur pyramid (`sigma = 0.5 * frost_radius * scale`) hits exact `blur_sigma_px`.
    #[inline]
    pub const fn frost_radius_pt(self) -> f32 {
        self.blur_sigma_px() * 2.0
    }

    /// Resolves the complete [`OpticalDensitySpec`] for Dark (`dark = true`) or Light mode.
    #[inline]
    pub const fn spec(self, dark: bool) -> OpticalDensitySpec {
        match self {
            Self::TransientLens => OpticalDensitySpec {
                tier: self,
                blur_sigma_px: OPTICAL_TIER1_BLUR_SIGMA_PX,
                frost_radius_pt: 0.0,
                frost_mix: 0.0,
                base_tint_srgb: if dark {
                    [1.0, 1.0, 1.0, 0.03]
                } else {
                    [1.0, 1.0, 1.0, 0.05]
                },
                vibrancy_saturation: 1.0,
                micro_bevel_dip: 12.0,
                outer_dark_ring_dip: 0.0,
                outer_dark_ring_alpha: 0.0,
                top_inner_highlight_dip: 0.5,
                top_inner_highlight_alpha: if dark { 0.14 } else { 0.22 },
            },
            Self::FloatingMenuAndPopover => OpticalDensitySpec {
                tier: self,
                blur_sigma_px: OPTICAL_TIER2_BLUR_SIGMA_PX,
                frost_radius_pt: OPTICAL_TIER2_BLUR_SIGMA_PX * 2.0,
                frost_mix: 1.0,
                base_tint_srgb: if dark {
                    [30.0 / 255.0, 30.0 / 255.0, 36.0 / 255.0, 0.72]
                } else {
                    [246.0 / 255.0, 246.0 / 255.0, 249.0 / 255.0, 0.74]
                },
                vibrancy_saturation: if dark { 1.45 } else { 1.18 },
                micro_bevel_dip: 6.0,
                outer_dark_ring_dip: 0.5,
                outer_dark_ring_alpha: if dark { 0.32 } else { 0.12 },
                top_inner_highlight_dip: 0.5,
                top_inner_highlight_alpha: if dark { 0.24 } else { 0.62 },
            },
            Self::ModalPanelAndSheet => OpticalDensitySpec {
                tier: self,
                blur_sigma_px: OPTICAL_TIER3_BLUR_SIGMA_PX,
                frost_radius_pt: OPTICAL_TIER3_BLUR_SIGMA_PX * 2.0,
                frost_mix: 1.0,
                base_tint_srgb: if dark {
                    [36.0 / 255.0, 36.0 / 255.0, 42.0 / 255.0, 0.82]
                } else {
                    [248.0 / 255.0, 248.0 / 255.0, 251.0 / 255.0, 0.80]
                },
                vibrancy_saturation: if dark { 1.25 } else { 1.15 },
                micro_bevel_dip: 6.0,
                outer_dark_ring_dip: 0.5,
                outer_dark_ring_alpha: if dark { 0.32 } else { 0.13 },
                top_inner_highlight_dip: 0.5,
                top_inner_highlight_alpha: if dark { 0.22 } else { 0.62 },
            },
            Self::SystemAlert => OpticalDensitySpec {
                tier: self,
                blur_sigma_px: OPTICAL_TIER4_BLUR_SIGMA_PX,
                frost_radius_pt: OPTICAL_TIER4_BLUR_SIGMA_PX * 2.0,
                frost_mix: 1.0,
                base_tint_srgb: if dark {
                    [40.0 / 255.0, 40.0 / 255.0, 46.0 / 255.0, 0.88]
                } else {
                    [250.0 / 255.0, 250.0 / 255.0, 252.0 / 255.0, 0.86]
                },
                vibrancy_saturation: if dark { 1.16 } else { 1.12 },
                micro_bevel_dip: 5.5,
                outer_dark_ring_dip: 0.5,
                outer_dark_ring_alpha: if dark { 0.36 } else { 0.14 },
                top_inner_highlight_dip: 0.5,
                top_inner_highlight_alpha: if dark { 0.24 } else { 0.66 },
            },
        }
    }

    /// Linear-decoded `rune::Color` for this tier's base tint.
    #[inline]
    pub fn base_tint(self, dark: bool) -> Color {
        srgb4_to_color(self.spec(dark).base_tint_srgb)
    }

    /// Maps legacy [`GlassTier`] variants to the 4-tier optical density ladder so existing
    /// overlay call sites automatically gain full-radius frosted readability.
    #[inline]
    pub const fn from_glass_tier(tier: GlassTier) -> Self {
        match tier {
            GlassTier::MagnifyLens => Self::TransientLens,
            GlassTier::Menu | GlassTier::Popover => Self::FloatingMenuAndPopover,
            GlassTier::Notification | GlassTier::MediumLarge => Self::ModalPanelAndSheet,
            GlassTier::Small | GlassTier::SmallTinted | GlassTier::SmallInactive => {
                Self::FloatingMenuAndPopover
            }
        }
    }
}

/// Three interactive surface states for Module 6 smoked frosted glass inputs
/// (`MacTextField`, `MacSearchField`, `MacTextArea`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum InputSurfaceState {
    #[default]
    Rest,
    Hovered,
    Focused,
}

/// Calibrated smoked frosted glass surface specification for text inputs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InputSurfaceSpec {
    pub blur_sigma_px: f32,
    pub frost_radius_pt: f32,
    pub fill_srgb: [f32; 4],
    pub sheen_srgb: [f32; 4],
    pub fill: Color,
    pub sheen: Color,
    pub top_inner_shadow_dip: f32,
    pub top_inner_shadow: Color,
    pub border_width_dip: f32,
    pub border_color: Color,
    pub placeholder_color: Color,
}

/// Resolves Module 6's 3-state smoked frosted input surface (`Rest` / `Hovered` / `Focused`),
/// honoring Dark/Light polarity, `reduce_transparency` (`>= 0.96` matte, 0 blur), and
/// `high_contrast` border elevation.
pub fn input_surface_spec(
    state: InputSurfaceState,
    dark: bool,
    reduce_transparency: bool,
    high_contrast: bool,
) -> InputSurfaceSpec {
    let border_width_dip = if high_contrast { 1.0 } else { 0.5 };

    if reduce_transparency {
        let fill_srgb = match (state, dark) {
            (InputSurfaceState::Rest, true) => [32.0 / 255.0, 34.0 / 255.0, 42.0 / 255.0, 0.97],
            (InputSurfaceState::Hovered, true) => [40.0 / 255.0, 42.0 / 255.0, 52.0 / 255.0, 0.98],
            (InputSurfaceState::Focused, true) => [44.0 / 255.0, 46.0 / 255.0, 56.0 / 255.0, 0.99],
            (InputSurfaceState::Rest, false) => [1.0, 1.0, 1.0, 0.97],
            (InputSurfaceState::Hovered, false) => [1.0, 1.0, 1.0, 0.98],
            (InputSurfaceState::Focused, false) => [1.0, 1.0, 1.0, 0.99],
        };
        let sheen_srgb = [0.0; 4];
        let border_a = if high_contrast {
            if dark { 0.68 } else { 0.52 }
        } else if dark {
            0.34
        } else {
            0.26
        };
        let border_color = if dark {
            Color::WHITE.alpha(border_a)
        } else {
            Color::BLACK.alpha(border_a)
        };
        let placeholder_color = if dark {
            Color::WHITE.alpha(0.62)
        } else {
            Color::BLACK.alpha(0.56)
        };
        return InputSurfaceSpec {
            blur_sigma_px: 0.0,
            frost_radius_pt: 0.0,
            fill_srgb,
            sheen_srgb,
            fill: srgb4_to_color(fill_srgb),
            sheen: Color::TRANSPARENT,
            top_inner_shadow_dip: 1.0,
            top_inner_shadow: Color::BLACK.alpha(if dark { 0.24 } else { 0.08 }),
            border_width_dip,
            border_color,
            placeholder_color,
        };
    }

    let (fill_srgb, sheen_srgb, border_a, inner_shadow_a, placeholder_a) = match (state, dark) {
        (InputSurfaceState::Rest, true) => (
            [20.0 / 255.0, 22.0 / 255.0, 28.0 / 255.0, 0.58],
            [1.0, 1.0, 1.0, 0.07],
            if high_contrast { 0.44 } else { 0.14 },
            0.28,
            0.56,
        ),
        (InputSurfaceState::Rest, false) => (
            [1.0, 1.0, 1.0, 0.74],
            [0.0, 0.0, 0.0, 0.04],
            if high_contrast { 0.42 } else { 0.14 },
            0.08,
            0.52,
        ),
        (InputSurfaceState::Hovered, true) => (
            [28.0 / 255.0, 30.0 / 255.0, 38.0 / 255.0, 0.66],
            [1.0, 1.0, 1.0, 0.10],
            if high_contrast { 0.56 } else { 0.24 },
            0.26,
            0.62,
        ),
        (InputSurfaceState::Hovered, false) => (
            [1.0, 1.0, 1.0, 0.84],
            [0.0, 0.0, 0.0, 0.05],
            if high_contrast { 0.52 } else { 0.24 },
            0.07,
            0.56,
        ),
        (InputSurfaceState::Focused, true) => (
            [34.0 / 255.0, 36.0 / 255.0, 46.0 / 255.0, 0.88],
            [1.0, 1.0, 1.0, 0.08],
            if high_contrast { 0.66 } else { 0.28 },
            0.22,
            0.52,
        ),
        (InputSurfaceState::Focused, false) => (
            [1.0, 1.0, 1.0, 0.96],
            [0.0, 0.0, 0.0, 0.02],
            if high_contrast { 0.62 } else { 0.26 },
            0.05,
            0.48,
        ),
    };

    InputSurfaceSpec {
        blur_sigma_px: INPUT_BLUR_SIGMA_PX,
        frost_radius_pt: INPUT_BLUR_SIGMA_PX * 2.0,
        fill_srgb,
        sheen_srgb,
        fill: srgb4_to_color(fill_srgb),
        sheen: srgb4_to_color(sheen_srgb),
        top_inner_shadow_dip: 1.0,
        top_inner_shadow: Color::BLACK.alpha(inner_shadow_a),
        border_width_dip,
        border_color: if dark {
            Color::WHITE.alpha(border_a)
        } else {
            Color::BLACK.alpha(border_a)
        },
        placeholder_color: if dark {
            Color::WHITE.alpha(placeholder_a)
        } else {
            Color::BLACK.alpha(placeholder_a)
        },
    }
}

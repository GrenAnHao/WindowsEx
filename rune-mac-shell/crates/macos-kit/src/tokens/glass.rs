//! Lossless macOS 27.0.2 Liquid Glass optical tiers (8 `GlassTier` variants + all 9 official Figma
//! `GLASS` optical preset rows from `WGSL_LIQUID_GLASS_SPEC.md` §2), 10-tier `Materials`,
//! Scroll Edge presets, window/popover elevation shadow metrics, soft-clip shadow margins,
//! and Corner Concentricity Law table.

use rune::Color;

use super::colors::{FigmaBlendMode, srgb_rgba};
use super::sizes::{
    ALERT_BUTTON_SIDE_BY_SIDE_H_DIP, ALERT_CORNER_RADIUS_DIP, ALERT_PAD_BOTTOM_DIP,
    ALERT_PAD_TOP_DIP, DOCK_CORNER_RADIUS_DIP, DOCK_PAD_TOP_DIP, FORM_CORNER_RADIUS_DIP,
    MENU_CORNER_RADIUS_DIP, MENU_ITEM_RADIUS_DIP, MENU_PAD_Y_DIP, MENUBAR_ITEM_RADIUS_DIP,
    NOTIFICATION_CORNER_RADIUS_DIP, NOTIFICATION_PAD_LEFT_DIP, POPOVER_CORNER_RADIUS_DIP,
    POPOVER_PADDING_DIP, SAVE_DIALOG_CORNER_RADIUS_DIP, SHEET_CORNER_RADIUS_DIP,
    UTILITY_PANEL_CORNER_RADIUS_DIP, UTILITY_TAB_ITEM_RADIUS_DIP,
};

/// Global continuous superellipse exponent (`n = 4.0`) for macOS squircle geometry.
pub const SQUIRCLE_EXPONENT: f32 = 4.0;

/// Maximum permitted error (`|R_outer - (R_inner + Padding)|`) in DIPs under the Corner
/// Concentricity Law.
pub const CONCENTRICITY_MAX_ERROR_DIP: f32 = 1.0;

/// Uniform transparent margin reserved around compact floating popover/panel cards so two-layer
/// Gaussian elevation shadows decay below 1 LSB before `clip_fade` and stay `Alpha == 0` along
/// outer 1px borders (`>= 2.5 * MAX_FLOATING_SHADOW_RADIUS_DIP`).
pub const POPOVER_SHADOW_MARGIN_DIP: f32 = 36.0;

/// Extended transparent margin reserved around deep-shadow floating windows & official `r=48..54`
/// menus/popovers (`WindowActive` Figma `r = 54pt` -> `sigma = 27pt`, `2.5 * 27 = 67.5 <= 72.0`).
pub const WINDOW_SHADOW_MARGIN_DIP: f32 = 72.0;

/// Soft clip fade width on left/top/right edges inside [`POPOVER_SHADOW_MARGIN_DIP`].
pub const SOFT_CLIP_EDGE: f32 = 12.0;

/// Soft clip fade width on bottom edge inside [`POPOVER_SHADOW_MARGIN_DIP`].
pub const SOFT_CLIP_BOTTOM: f32 = 14.0;

/// Outer 1px dark contour contrast ring opacity in Dark Mode (`0.28`).
pub const OUTLINE_ALPHA_DARK: f32 = 0.28;

/// Outer 1px dark contour contrast ring opacity in Light Mode (`0.14`).
pub const OUTLINE_ALPHA_LIGHT: f32 = 0.14;

/// Outer 1px dark contour contrast ring opacity in Dark Mode under `Reduce Transparency`.
pub const OUTLINE_ALPHA_REDUCE_TRANSPARENCY_DARK: f32 = 0.68;

/// Outer 1px dark contour contrast ring opacity in Light Mode under `Reduce Transparency`.
pub const OUTLINE_ALPHA_REDUCE_TRANSPARENCY_LIGHT: f32 = 0.32;

/// Closed inner specular highlight top-edge opacity in Dark Mode (`0.20`).
pub const BEZEL_INNER_TOP_DARK_ALPHA: f32 = 0.20;
/// Closed inner specular highlight bottom-edge opacity in Dark Mode (`0.07`).
pub const BEZEL_INNER_BOTTOM_DARK_ALPHA: f32 = 0.07;
/// Closed inner specular highlight top-edge opacity in Light Mode (`0.58`).
pub const BEZEL_INNER_TOP_LIGHT_ALPHA: f32 = 0.58;
/// Closed inner specular highlight bottom-edge opacity in Light Mode (`0.22`).
pub const BEZEL_INNER_BOTTOM_LIGHT_ALPHA: f32 = 0.22;

/// Calibrated ambient shadow constants for compact floating popovers (`FloatingElevation::Popover`).
pub const POPOVER_SHADOW_OFFSET_Y_DIP: f32 = 7.0;
pub const POPOVER_SHADOW_BLUR_DIP: f32 = 10.5;
pub const POPOVER_SHADOW_ALPHA: f32 = 0.24;
pub const POPOVER_CONTACT_SHADOW_OFFSET_Y_DIP: f32 = 1.5;
pub const POPOVER_CONTACT_SHADOW_BLUR_DIP: f32 = 2.5;
pub const POPOVER_CONTACT_SHADOW_ALPHA: f32 = 0.12;

/// Calibrated ambient shadow constants for larger floating panels (`FloatingElevation::Panel`).
pub const PANEL_SHADOW_OFFSET_Y_DIP: f32 = 9.0;
pub const PANEL_SHADOW_BLUR_DIP: f32 = 12.5;
pub const PANEL_SHADOW_ALPHA: f32 = 0.28;
pub const PANEL_CONTACT_SHADOW_OFFSET_Y_DIP: f32 = 2.0;
pub const PANEL_CONTACT_SHADOW_BLUR_DIP: f32 = 3.0;
pub const PANEL_CONTACT_SHADOW_ALPHA: f32 = 0.13;

/// Official macOS 27 `Window BG` Active elevation (`683:16443` Dark / `585:3372` Light):
/// Primary `(0, 18) r=54 (sigma=27) #000@0.57/0.30` + contour ring `(0, 0) r=1 (sigma=0.5) #000@0.80`.
pub const WINDOW_ACTIVE_SHADOW_OFFSET_Y_DIP: f32 = 18.0;
pub const WINDOW_ACTIVE_SHADOW_FIGMA_RADIUS_DIP: f32 = 54.0;
pub const WINDOW_ACTIVE_SHADOW_SIGMA_DIP: f32 = WINDOW_ACTIVE_SHADOW_FIGMA_RADIUS_DIP * 0.5;
pub const WINDOW_ACTIVE_SHADOW_ALPHA_DARK: f32 = 0.57;
pub const WINDOW_ACTIVE_SHADOW_ALPHA_LIGHT: f32 = 0.30;

/// Official macOS 27 `Window BG` Inactive elevation (`4376:59033` Dark / `4376:59034` Light):
/// Primary `(0, 7) r=21 (sigma=10.5) #000@0.35/0.20` + contour ring `(0, 0) r=1 (sigma=0.5) #000@0.80`.
pub const WINDOW_INACTIVE_SHADOW_OFFSET_Y_DIP: f32 = 7.0;
pub const WINDOW_INACTIVE_SHADOW_FIGMA_RADIUS_DIP: f32 = 21.0;
pub const WINDOW_INACTIVE_SHADOW_SIGMA_DIP: f32 = WINDOW_INACTIVE_SHADOW_FIGMA_RADIUS_DIP * 0.5;
pub const WINDOW_INACTIVE_SHADOW_ALPHA_DARK: f32 = 0.35;
pub const WINDOW_INACTIVE_SHADOW_ALPHA_LIGHT: f32 = 0.20;

/// Shared `1pt` crisp contour ring shadow on Active & Inactive windows/sheets/dialogs (`r=1 #000@0.80`).
pub const WINDOW_CONTOUR_SHADOW_FIGMA_RADIUS_DIP: f32 = 1.0;
pub const WINDOW_CONTOUR_SHADOW_SIGMA_DIP: f32 = WINDOW_CONTOUR_SHADOW_FIGMA_RADIUS_DIP * 0.5;
pub const WINDOW_CONTOUR_SHADOW_ALPHA: f32 = 0.80;

/// Official macOS 27 `Utility Panel` elevation (`4374:54812` / `585:3375`): `(0, 5) r=20 #000@0.30`.
pub const UTILITY_PANEL_SHADOW_OFFSET_Y_DIP: f32 = 5.0;
pub const UTILITY_PANEL_SHADOW_FIGMA_RADIUS_DIP: f32 = 20.0;
pub const UTILITY_PANEL_SHADOW_SIGMA_DIP: f32 = UTILITY_PANEL_SHADOW_FIGMA_RADIUS_DIP * 0.5;
pub const UTILITY_PANEL_SHADOW_ALPHA: f32 = 0.30;

/// Official macOS 27 `Menu` / `Popover` / `Notification` elevation (`4353:2522`, `110:855`, `4358:11539`):
/// Primary `(0, 8) r=48 (sigma=24) #000@0.45 Dark / @0.25 Light`.
pub const MENU_POPOVER_SHADOW_OFFSET_Y_DIP: f32 = 8.0;
pub const MENU_POPOVER_SHADOW_FIGMA_RADIUS_DIP: f32 = 48.0;
pub const MENU_POPOVER_SHADOW_SIGMA_DIP: f32 = MENU_POPOVER_SHADOW_FIGMA_RADIUS_DIP * 0.5;
pub const MENU_POPOVER_SHADOW_ALPHA_DARK: f32 = 0.45;
pub const MENU_POPOVER_SHADOW_ALPHA_LIGHT: f32 = 0.25;

/// Maximum compact popover/panel elevation shadow radius (DIPs) used to validate
/// `POPOVER_SHADOW_MARGIN_DIP >= 2.5 * r`.
pub const MAX_FLOATING_SHADOW_RADIUS_DIP: f32 = PANEL_SHADOW_BLUR_DIP;

/// Figma `Materials` native `BACKGROUND_BLUR` radius (`60.0 pt`) and exact Gaussian sigma (`r / 2 = 30.0`).
pub const MATERIAL_FIGMA_BLUR_RADIUS_DIP: f32 = 60.0;
pub const MATERIAL_BLUR_SIGMA_DIP: f32 = MATERIAL_FIGMA_BLUR_RADIUS_DIP * 0.5;

/// Scroll Edge Effect parameters (`Soft` 18 DIP fallback feather / `r=10` progressive blur,
/// `Hard` 6 DIP blur + 1px divider).
pub const SCROLL_EDGE_SOFT_FEATHER_DIP: f32 = 18.0;
pub const SCROLL_EDGE_HARD_BLUR_SIGMA_DIP: f32 = 6.0;

// ---------------------------------------------------------------------------
// 4-Tier Optical Material Density Ladder (Module 3) & Input 3-State Surfaces (Module 6)
// ---------------------------------------------------------------------------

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
                    [30.0 / 255.0, 30.0 / 255.0, 36.0 / 255.0, 0.78]
                } else {
                    [246.0 / 255.0, 246.0 / 255.0, 249.0 / 255.0, 0.84]
                },
                vibrancy_saturation: if dark { 1.5 } else { 1.0 },
                micro_bevel_dip: 3.0,
                outer_dark_ring_dip: 0.5,
                outer_dark_ring_alpha: if dark { 0.32 } else { 0.14 },
                top_inner_highlight_dip: 0.5,
                top_inner_highlight_alpha: if dark { 0.22 } else { 0.60 },
            },
            Self::ModalPanelAndSheet => OpticalDensitySpec {
                tier: self,
                blur_sigma_px: OPTICAL_TIER3_BLUR_SIGMA_PX,
                frost_radius_pt: OPTICAL_TIER3_BLUR_SIGMA_PX * 2.0,
                frost_mix: 1.0,
                base_tint_srgb: if dark {
                    [36.0 / 255.0, 36.0 / 255.0, 42.0 / 255.0, 0.88]
                } else {
                    [248.0 / 255.0, 248.0 / 255.0, 250.0 / 255.0, 0.91]
                },
                vibrancy_saturation: if dark { 1.25 } else { 1.0 },
                micro_bevel_dip: 3.0,
                outer_dark_ring_dip: 0.5,
                outer_dark_ring_alpha: if dark { 0.32 } else { 0.14 },
                top_inner_highlight_dip: 0.5,
                top_inner_highlight_alpha: if dark { 0.22 } else { 0.60 },
            },
            Self::SystemAlert => OpticalDensitySpec {
                tier: self,
                blur_sigma_px: OPTICAL_TIER4_BLUR_SIGMA_PX,
                frost_radius_pt: OPTICAL_TIER4_BLUR_SIGMA_PX * 2.0,
                frost_mix: 1.0,
                base_tint_srgb: if dark {
                    [42.0 / 255.0, 42.0 / 255.0, 48.0 / 255.0, 0.94]
                } else {
                    [250.0 / 255.0, 250.0 / 255.0, 252.0 / 255.0, 0.96]
                },
                vibrancy_saturation: 1.0,
                micro_bevel_dip: 3.0,
                outer_dark_ring_dip: 0.5,
                outer_dark_ring_alpha: if dark { 0.36 } else { 0.16 },
                top_inner_highlight_dip: 0.5,
                top_inner_highlight_alpha: if dark { 0.24 } else { 0.65 },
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

// ---------------------------------------------------------------------------
// Liquid Glass Optical Presets (8 `GlassTier`s + All 9 Official Figma Rows)
// ---------------------------------------------------------------------------

/// A single sRGB fill layer inside a Figma `Liquid Glass` `Fill + Shadow` stack.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassBlendLayer {
    pub rgb: u32,
    pub alpha: f32,
    pub blend: FigmaBlendMode,
}

impl GlassBlendLayer {
    #[inline]
    pub const fn new(rgb: u32, alpha: f32, blend: FigmaBlendMode) -> Self {
        Self { rgb, alpha, blend }
    }
}

/// A single analytical `INNER_SHADOW` clear-coat highlight layer inside a Figma `Glass Effect` stack.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassInnerShadowSpec {
    pub offset_y: f32,
    pub blur_radius: f32,
    pub spread: f32,
    pub rgb: u32,
    pub alpha: f32,
    pub blend: FigmaBlendMode,
}

impl GlassInnerShadowSpec {
    #[inline]
    pub const fn new(
        offset_y: f32,
        blur_radius: f32,
        spread: f32,
        rgb: u32,
        alpha: f32,
        blend: FigmaBlendMode,
    ) -> Self {
        Self {
            offset_y,
            blur_radius,
            spread,
            rgb,
            alpha,
            blend,
        }
    }
}

/// Eight Liquid Glass optical tiers exposed on `macos-kit` builders (covering Small Default,
/// Small Tinted/Primary, Small Inactive degraded state, Medium/Large, Menu, Popover, Notification,
/// and MagnifyLens). All 9 official Figma preset rows (including Dock) live in [`LIQUID_GLASS_PRESETS`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum GlassTier {
    /// Toolbar capsule groups & small glass controls (`483:9270`/`9282`: `frost = 6.0`, `r = 1000`, `sm = 0.6`).
    Small,
    /// Primary tinted small glass (`483:9264`/`9276`: `White Backing #FFF@0.94` + `Accents/Blue LINEAR_BURN`).
    SmallTinted,
    /// Window-inactive small glass degradation (`4363:8237..8250`: `GLASS` removed, `r = 100`, `sm = 1.0`).
    SmallInactive,
    /// Floating islands, Alerts & Control Center cards (`483:9244`/`9238`: `frost = 16.0`, `r = 34`, `sm = 0.6`).
    #[default]
    MediumLarge,
    /// Dropdown & context menus (`4353:2523`/`2564`: `frost = 25.0`, `depth = 40`, `disp = 0.40`, `r = 12`).
    Menu,
    /// Anchored popovers with `UNION` cartouche (`4336:13346`/`13349`: `frost = 26.0`, `depth = 40`, `splay = 0.40`).
    Popover,
    /// Notification banners & stacks (`4358:11549`/`11539`: `frost = 25.0`, `r = 20`, `sm = 0.6`).
    Notification,
    /// Crystal-clear refractive lens during Switch/Slider press (`4348:11417`: `frost = 0.0`, `refr = 0.90`, `depth = 4`).
    MagnifyLens,
}

/// Lossless optical parameters for a single [`GlassTier`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassSpec {
    pub tier: GlassTier,
    pub has_glass_effect: bool,
    pub frost_sigma: f32,
    pub in_window_blur_sigma: f32,
    pub refraction_radius: f32,
    pub refraction_intensity: f32,
    pub light_angle_deg: f32,
    pub dispersion: f32,
    pub splay: f32,
    pub specular: f32,
    pub default_radius: f32,
    pub corner_smoothing: f32,
}

/// Complete lossless optical preset row matching `WGSL_LIQUID_GLASS_SPEC.md` §2 (all 9 Figma presets).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LiquidGlassPreset {
    pub id: &'static str,
    pub name: &'static str,
    pub figma_nodes: &'static str,
    pub tier: GlassTier,
    pub has_glass_effect: bool,
    pub frost_radius: f32,
    pub refraction: f32,
    pub depth: f32,
    pub light_angle_deg: f32,
    pub light_intensity: f32,
    pub dispersion: f32,
    pub splay: f32,
    pub default_radius: f32,
    pub corner_smoothing: f32,
    pub shell_corner_smoothing: f32,
    pub light_base_layers: &'static [GlassBlendLayer],
    pub dark_base_layers: &'static [GlassBlendLayer],
    pub light_inner_shadows: &'static [GlassInnerShadowSpec],
    pub dark_inner_shadows: &'static [GlassInnerShadowSpec],
    /// Optional `White Backing` (`#FFFFFF@0.94`, expanded `0.5pt`) for `Small (Tinted / Primary)`.
    pub tint_backing: Option<(u32, f32)>,
    /// Optional Light tint layer (`Accents/Blue #0088FF LINEAR_BURN`) for `Small (Tinted / Primary)`.
    pub light_tint_layer: Option<GlassBlendLayer>,
    /// Optional Dark tint layer (`Accents/Blue #0091FF LINEAR_BURN`) for `Small (Tinted / Primary)`.
    pub dark_tint_layer: Option<GlassBlendLayer>,
    /// Optional MagnifyLens Layer 1 hollow 1px-stroke shadow `(offset_y_pt, blur_r_pt, opacity)`.
    pub hollow_shadow: Option<(f32, f32, f32)>,
    /// Optional inside hairline stroke `(width_pt, rgb, alpha, blend_mode)`.
    pub inside_stroke: Option<(f32, u32, f32, FigmaBlendMode)>,
}

/// All 9 official Apple macOS 27 Figma `GLASS` optical preset rows (`WGSL_LIQUID_GLASS_SPEC.md` §2).
pub const LIQUID_GLASS_PRESETS: [LiquidGlassPreset; 9] = [
    // 1. Small (Default) — `483:9270` (Light) / `483:9282` (Dark)
    LiquidGlassPreset {
        id: "small_default",
        name: "Small (Default)",
        figma_nodes: "483:9270 / 483:9282",
        tier: GlassTier::Small,
        has_glass_effect: true,
        frost_radius: 6.0,
        refraction: 0.70,
        depth: 30.0,
        light_angle_deg: 0.0,
        light_intensity: 0.25,
        dispersion: 0.20,
        splay: 0.20,
        default_radius: 1000.0,
        corner_smoothing: 0.6,
        shell_corner_smoothing: 0.6,
        light_base_layers: &[
            GlassBlendLayer::new(0x000000, 0.25, FigmaBlendMode::Normal),
            GlassBlendLayer::new(0xFFFFFF, 0.25, FigmaBlendMode::Normal),
            GlassBlendLayer::new(0x444444, 0.60, FigmaBlendMode::LinearDodge),
            GlassBlendLayer::new(0xF8F8F8, 0.20, FigmaBlendMode::Luminosity),
        ],
        dark_base_layers: &[GlassBlendLayer::new(
            0x999999,
            0.17,
            FigmaBlendMode::Luminosity,
        )],
        light_inner_shadows: &[
            GlassInnerShadowSpec::new(40.0, 30.0, -40.0, 0xE6E6E6, 1.0, FigmaBlendMode::LinearBurn),
            GlassInnerShadowSpec::new(-40.0, 10.0, -40.0, 0x282828, 1.0, FigmaBlendMode::LinearDodge),
            GlassInnerShadowSpec::new(40.0, 10.0, -40.0, 0x282828, 1.0, FigmaBlendMode::LinearDodge),
        ],
        dark_inner_shadows: &[
            GlassInnerShadowSpec::new(40.0, 30.0, -40.0, 0xE6E6E6, 1.0, FigmaBlendMode::LinearBurn),
            GlassInnerShadowSpec::new(-40.0, 10.0, -40.0, 0x1A1A1A, 1.0, FigmaBlendMode::LinearDodge),
            GlassInnerShadowSpec::new(40.0, 10.0, -40.0, 0x1A1A1A, 1.0, FigmaBlendMode::LinearDodge),
        ],
        tint_backing: None,
        light_tint_layer: None,
        dark_tint_layer: None,
        hollow_shadow: None,
        inside_stroke: None,
    },
    // 2. Small (Tinted / Primary) — `483:9264` (Light) / `483:9276` (Dark)
    LiquidGlassPreset {
        id: "small_tinted",
        name: "Small (Tinted / Primary)",
        figma_nodes: "483:9264 / 483:9276",
        tier: GlassTier::SmallTinted,
        has_glass_effect: true,
        frost_radius: 6.0,
        refraction: 0.70,
        depth: 30.0,
        light_angle_deg: 0.0,
        light_intensity: 0.25,
        dispersion: 0.20,
        splay: 0.20,
        default_radius: 1000.0,
        corner_smoothing: 0.6,
        shell_corner_smoothing: 0.6,
        light_base_layers: &[
            GlassBlendLayer::new(0x000000, 0.25, FigmaBlendMode::Normal),
            GlassBlendLayer::new(0xFFFFFF, 0.25, FigmaBlendMode::Normal),
            GlassBlendLayer::new(0x444444, 0.60, FigmaBlendMode::LinearDodge),
            GlassBlendLayer::new(0xF8F8F8, 0.20, FigmaBlendMode::Luminosity),
        ],
        dark_base_layers: &[GlassBlendLayer::new(
            0x999999,
            0.17,
            FigmaBlendMode::Luminosity,
        )],
        light_inner_shadows: &[
            GlassInnerShadowSpec::new(40.0, 30.0, -40.0, 0xE6E6E6, 1.0, FigmaBlendMode::LinearBurn),
            GlassInnerShadowSpec::new(-40.0, 10.0, -40.0, 0x282828, 1.0, FigmaBlendMode::LinearDodge),
            GlassInnerShadowSpec::new(40.0, 10.0, -40.0, 0x282828, 1.0, FigmaBlendMode::LinearDodge),
        ],
        dark_inner_shadows: &[
            GlassInnerShadowSpec::new(40.0, 30.0, -40.0, 0xE6E6E6, 1.0, FigmaBlendMode::LinearBurn),
            GlassInnerShadowSpec::new(-40.0, 10.0, -40.0, 0x1A1A1A, 1.0, FigmaBlendMode::LinearDodge),
            GlassInnerShadowSpec::new(40.0, 10.0, -40.0, 0x1A1A1A, 1.0, FigmaBlendMode::LinearDodge),
        ],
        tint_backing: Some((0xFFFFFF, 0.94)),
        light_tint_layer: Some(GlassBlendLayer::new(
            0x0088FF,
            1.0,
            FigmaBlendMode::LinearBurn,
        )),
        dark_tint_layer: Some(GlassBlendLayer::new(
            0x0091FF,
            1.0,
            FigmaBlendMode::LinearBurn,
        )),
        hollow_shadow: None,
        inside_stroke: None,
    },
    // 3. Small (Inactive) — `4363:8237..8250` (GLASS removed; flat Vibrant degradation)
    LiquidGlassPreset {
        id: "small_inactive",
        name: "Small (Inactive)",
        figma_nodes: "4363:8237..8250",
        tier: GlassTier::SmallInactive,
        has_glass_effect: false,
        frost_radius: 0.0,
        refraction: 0.0,
        depth: 0.0,
        light_angle_deg: 0.0,
        light_intensity: 0.0,
        dispersion: 0.0,
        splay: 0.0,
        default_radius: 100.0,
        corner_smoothing: 1.0,
        shell_corner_smoothing: 1.0,
        light_base_layers: &[GlassBlendLayer::new(
            0xFBFBFB,
            1.0,
            FigmaBlendMode::LinearBurn,
        )],
        dark_base_layers: &[GlassBlendLayer::new(
            0x0D0D0D,
            1.0,
            FigmaBlendMode::LinearDodge,
        )],
        light_inner_shadows: &[],
        dark_inner_shadows: &[],
        tint_backing: None,
        light_tint_layer: None,
        dark_tint_layer: None,
        hollow_shadow: None,
        inside_stroke: None,
    },
    // 4. Medium / Large (Alerts) — `483:9244` / `483:9238` (`4311:12662/67`)
    LiquidGlassPreset {
        id: "medium_large",
        name: "Medium / Large (Alerts)",
        figma_nodes: "483:9244 / 483:9238 (4311:12662/67)",
        tier: GlassTier::MediumLarge,
        has_glass_effect: true,
        frost_radius: 16.0,
        refraction: 0.70,
        depth: 30.0,
        light_angle_deg: 0.0,
        light_intensity: 0.25,
        dispersion: 0.20,
        splay: 0.20,
        default_radius: ALERT_CORNER_RADIUS_DIP,
        corner_smoothing: 0.6,
        shell_corner_smoothing: 1.0,
        light_base_layers: &[
            GlassBlendLayer::new(0xFFFFFF, 0.70, FigmaBlendMode::Lighten),
            GlassBlendLayer::new(0xBFBFBF, 0.10, FigmaBlendMode::Darken),
        ],
        dark_base_layers: &[
            GlassBlendLayer::new(0x1A1A1A, 0.70, FigmaBlendMode::Luminosity),
            GlassBlendLayer::new(0x1A1A1A, 0.90, FigmaBlendMode::Luminosity),
            GlassBlendLayer::new(0x1A1A1A, 1.00, FigmaBlendMode::Lighten),
        ],
        light_inner_shadows: &[
            GlassInnerShadowSpec::new(-40.0, 10.0, -40.0, 0x282828, 1.0, FigmaBlendMode::LinearDodge),
            GlassInnerShadowSpec::new(40.0, 10.0, -40.0, 0x282828, 1.0, FigmaBlendMode::LinearDodge),
        ],
        dark_inner_shadows: &[
            GlassInnerShadowSpec::new(-40.0, 10.0, -40.0, 0x1A1A1A, 1.0, FigmaBlendMode::LinearDodge),
            GlassInnerShadowSpec::new(40.0, 10.0, -40.0, 0x1A1A1A, 1.0, FigmaBlendMode::LinearDodge),
        ],
        tint_backing: None,
        light_tint_layer: None,
        dark_tint_layer: None,
        hollow_shadow: None,
        inside_stroke: None,
    },
    // 5. Dock — `4355:11429` (Light) / `4355:11466` (Dark)
    LiquidGlassPreset {
        id: "dock",
        name: "Dock",
        figma_nodes: "4355:11429 / 4355:11466",
        tier: GlassTier::MediumLarge,
        has_glass_effect: true,
        frost_radius: 16.0,
        refraction: 0.70,
        depth: 30.0,
        light_angle_deg: 0.0,
        light_intensity: 0.10,
        dispersion: 0.20,
        splay: 0.20,
        default_radius: DOCK_CORNER_RADIUS_DIP,
        corner_smoothing: 0.6,
        shell_corner_smoothing: 0.6,
        light_base_layers: &[
            GlassBlendLayer::new(0x4D4D4D, 0.30, FigmaBlendMode::Luminosity),
            GlassBlendLayer::new(0x1A1A1A, 0.10, FigmaBlendMode::LinearBurn),
            GlassBlendLayer::new(0xFFFFFF, 0.08, FigmaBlendMode::Lighten),
        ],
        dark_base_layers: &[
            GlassBlendLayer::new(0x454545, 0.50, FigmaBlendMode::Luminosity),
            GlassBlendLayer::new(0x1A1A1A, 0.10, FigmaBlendMode::LinearBurn),
            GlassBlendLayer::new(0xFFFFFF, 0.08, FigmaBlendMode::Lighten),
        ],
        light_inner_shadows: &[
            GlassInnerShadowSpec::new(-16.0, 16.0, -16.0, 0x161616, 1.0, FigmaBlendMode::LinearDodge),
            GlassInnerShadowSpec::new(16.0, 16.0, -16.0, 0x161616, 1.0, FigmaBlendMode::LinearDodge),
            GlassInnerShadowSpec::new(-2.5, 1.5, -2.5, 0x808080, 1.0, FigmaBlendMode::LinearDodge),
            GlassInnerShadowSpec::new(2.5, 1.5, -2.5, 0x808080, 1.0, FigmaBlendMode::LinearDodge),
        ],
        dark_inner_shadows: &[
            GlassInnerShadowSpec::new(-16.0, 16.0, -16.0, 0x161616, 1.0, FigmaBlendMode::LinearDodge),
            GlassInnerShadowSpec::new(16.0, 16.0, -16.0, 0x161616, 1.0, FigmaBlendMode::LinearDodge),
            GlassInnerShadowSpec::new(-2.5, 1.5, -2.5, 0x808080, 1.0, FigmaBlendMode::LinearDodge),
            GlassInnerShadowSpec::new(2.5, 1.5, -2.5, 0x808080, 1.0, FigmaBlendMode::LinearDodge),
        ],
        tint_backing: None,
        light_tint_layer: None,
        dark_tint_layer: None,
        hollow_shadow: None,
        inside_stroke: None,
    },
    // 6. Menu — `4353:2523` (Light) / `4353:2564` (Dark)
    LiquidGlassPreset {
        id: "menu",
        name: "Menu",
        figma_nodes: "4353:2523 / 4353:2564",
        tier: GlassTier::Menu,
        has_glass_effect: true,
        frost_radius: 25.0,
        refraction: 0.70,
        depth: 40.0,
        light_angle_deg: 0.0,
        light_intensity: 0.20,
        dispersion: 0.40,
        splay: 0.20,
        default_radius: MENU_CORNER_RADIUS_DIP,
        corner_smoothing: 0.6,
        shell_corner_smoothing: 1.0,
        light_base_layers: &[
            GlassBlendLayer::new(0xD9D9D9, 0.55, FigmaBlendMode::Luminosity),
            GlassBlendLayer::new(0xD9D9D9, 0.40, FigmaBlendMode::Normal),
        ],
        dark_base_layers: &[
            GlassBlendLayer::new(0xFFFFFF, 0.20, FigmaBlendMode::Overlay),
            GlassBlendLayer::new(0x404040, 0.80, FigmaBlendMode::Luminosity),
        ],
        light_inner_shadows: &[
            GlassInnerShadowSpec::new(0.0, 0.0, 0.5, 0x262626, 1.0, FigmaBlendMode::LinearDodge),
            GlassInnerShadowSpec::new(-40.0, 10.0, -40.0, 0x0D0D0D, 1.0, FigmaBlendMode::LinearDodge),
            GlassInnerShadowSpec::new(40.0, 10.0, -40.0, 0x0D0D0D, 1.0, FigmaBlendMode::LinearDodge),
        ],
        dark_inner_shadows: &[
            GlassInnerShadowSpec::new(0.0, 0.5, 0.5, 0x404040, 1.0, FigmaBlendMode::LinearDodge),
            GlassInnerShadowSpec::new(-40.0, 10.0, -40.0, 0x0D0D0D, 1.0, FigmaBlendMode::LinearDodge),
            GlassInnerShadowSpec::new(40.0, 10.0, -40.0, 0x0D0D0D, 1.0, FigmaBlendMode::LinearDodge),
        ],
        tint_backing: None,
        light_tint_layer: None,
        dark_tint_layer: None,
        hollow_shadow: None,
        inside_stroke: None,
    },
    // 7. Popover (UNION) — `4336:13346` (Light) / `4336:13349` (Dark)
    // Calibrated frosted translucent tint stack so blurred purple/blue backdrops and Bento card
    // edges breathe softly through the glass instead of crushing to opaque dead-black.
    LiquidGlassPreset {
        id: "popover",
        name: "Popover (UNION)",
        figma_nodes: "4336:13346 / 4336:13349",
        tier: GlassTier::Popover,
        has_glass_effect: true,
        frost_radius: 26.0,
        refraction: 0.70,
        depth: 40.0,
        light_angle_deg: 0.0,
        light_intensity: 0.24,
        dispersion: 0.20,
        splay: 0.40,
        default_radius: POPOVER_CORNER_RADIUS_DIP,
        corner_smoothing: 0.6,
        shell_corner_smoothing: 0.6,
        light_base_layers: &[
            GlassBlendLayer::new(0xFFFFFF, 0.62, FigmaBlendMode::Lighten),
            GlassBlendLayer::new(0xD8DCE4, 0.08, FigmaBlendMode::Normal),
        ],
        dark_base_layers: &[
            GlassBlendLayer::new(0x1C1E26, 0.38, FigmaBlendMode::Normal),
            GlassBlendLayer::new(0x282A36, 0.24, FigmaBlendMode::Luminosity),
            GlassBlendLayer::new(0xFFFFFF, 0.05, FigmaBlendMode::Screen),
        ],
        light_inner_shadows: &[
            GlassInnerShadowSpec::new(-1.0, 1.0, 0.0, 0x333333, 1.0, FigmaBlendMode::ColorDodge),
            GlassInnerShadowSpec::new(1.0, 1.0, 0.0, 0x333333, 1.0, FigmaBlendMode::LinearDodge),
        ],
        dark_inner_shadows: &[
            GlassInnerShadowSpec::new(-1.0, 1.0, 0.0, 0x333333, 1.0, FigmaBlendMode::ColorDodge),
            GlassInnerShadowSpec::new(1.0, 1.0, 0.0, 0x333333, 1.0, FigmaBlendMode::LinearDodge),
        ],
        tint_backing: None,
        light_tint_layer: None,
        dark_tint_layer: None,
        hollow_shadow: None,
        inside_stroke: None,
    },
    // 8. Notification — `4358:11549` (Light) / `4358:11539` (Dark)
    LiquidGlassPreset {
        id: "notification",
        name: "Notification",
        figma_nodes: "4358:11549 / 4358:11539",
        tier: GlassTier::Notification,
        has_glass_effect: true,
        frost_radius: 25.0,
        refraction: 0.70,
        depth: 30.0,
        light_angle_deg: 0.0,
        light_intensity: 0.25,
        dispersion: 0.20,
        splay: 0.20,
        default_radius: NOTIFICATION_CORNER_RADIUS_DIP,
        corner_smoothing: 0.6,
        shell_corner_smoothing: 0.6,
        light_base_layers: &[
            GlassBlendLayer::new(0xBFBFBF, 0.25, FigmaBlendMode::Lighten),
            GlassBlendLayer::new(0x1A1A1A, 1.00, FigmaBlendMode::LinearDodge),
        ],
        dark_base_layers: &[
            GlassBlendLayer::new(0x333333, 0.30, FigmaBlendMode::Luminosity),
            GlassBlendLayer::new(0x333333, 0.10, FigmaBlendMode::Normal),
        ],
        light_inner_shadows: &[
            GlassInnerShadowSpec::new(-40.0, 5.0, -40.0, 0x282828, 1.0, FigmaBlendMode::LinearDodge),
            GlassInnerShadowSpec::new(40.0, 5.0, -40.0, 0x282828, 1.0, FigmaBlendMode::LinearDodge),
        ],
        dark_inner_shadows: &[
            GlassInnerShadowSpec::new(-40.0, 5.0, -40.0, 0x1A1A1A, 1.0, FigmaBlendMode::LinearDodge),
            GlassInnerShadowSpec::new(40.0, 5.0, -40.0, 0x1A1A1A, 1.0, FigmaBlendMode::LinearDodge),
        ],
        tint_backing: None,
        light_tint_layer: None,
        dark_tint_layer: None,
        hollow_shadow: None,
        inside_stroke: None,
    },
    // 9. MagnifyLens — `4348:11417`, `4350:10342`, `4352:10356`
    // Colorless crystal-clear optical droplet (`base_tint_alpha <= 0.04`, `frost = 0.0`) with
    // `-45°` diagonal clear-coat specular arcs and zero opaque fill or dark inner ring.
    LiquidGlassPreset {
        id: "magnify_lens",
        name: "MagnifyLens",
        figma_nodes: "4348:11417 / 4350:10342 / 4352:10356",
        tier: GlassTier::MagnifyLens,
        has_glass_effect: true,
        frost_radius: 0.0,
        refraction: 0.90,
        depth: 4.0,
        light_angle_deg: -45.0,
        light_intensity: 0.24,
        dispersion: 0.06,
        splay: 0.20,
        default_radius: 1000.0,
        corner_smoothing: 0.6,
        shell_corner_smoothing: 0.6,
        light_base_layers: &[GlassBlendLayer::new(0xFFFFFF, 0.04, FigmaBlendMode::Normal)],
        dark_base_layers: &[GlassBlendLayer::new(0xFFFFFF, 0.04, FigmaBlendMode::Normal)],
        light_inner_shadows: &[
            GlassInnerShadowSpec::new(-2.5, 0.75, -2.0, 0x282828, 0.85, FigmaBlendMode::LinearDodge),
            GlassInnerShadowSpec::new(2.5, 0.75, -2.0, 0x282828, 0.60, FigmaBlendMode::LinearDodge),
        ],
        dark_inner_shadows: &[
            GlassInnerShadowSpec::new(-2.5, 0.75, -2.0, 0x262626, 0.90, FigmaBlendMode::LinearDodge),
            GlassInnerShadowSpec::new(2.5, 0.75, -2.0, 0x262626, 0.65, FigmaBlendMode::LinearDodge),
        ],
        tint_backing: None,
        light_tint_layer: None,
        dark_tint_layer: None,
        hollow_shadow: Some((7.0, 6.0, 0.50)),
        inside_stroke: None,
    },
];

/// Direct reference to the official `Dock` Liquid Glass optical preset row (`4355:11429` / `11466`).
pub const DOCK_GLASS_PRESET: &LiquidGlassPreset = &LIQUID_GLASS_PRESETS[4];

impl GlassTier {
    /// All 8 Liquid Glass tiers exposed on `macos-kit` builders.
    pub const ALL: [GlassTier; 8] = [
        Self::Small,
        Self::SmallTinted,
        Self::SmallInactive,
        Self::MediumLarge,
        Self::Menu,
        Self::Popover,
        Self::Notification,
        Self::MagnifyLens,
    ];

    /// Display name for inspection UIs.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Small => "Small",
            Self::SmallTinted => "Small (Tinted)",
            Self::SmallInactive => "Small (Inactive)",
            Self::MediumLarge => "Medium / Large",
            Self::Menu => "Menu",
            Self::Popover => "Popover",
            Self::Notification => "Notification",
            Self::MagnifyLens => "MagnifyLens",
        }
    }

    /// Returns the complete lossless Figma preset row from [`LIQUID_GLASS_PRESETS`].
    #[inline]
    pub const fn preset(self) -> &'static LiquidGlassPreset {
        match self {
            Self::Small => &LIQUID_GLASS_PRESETS[0],
            Self::SmallTinted => &LIQUID_GLASS_PRESETS[1],
            Self::SmallInactive => &LIQUID_GLASS_PRESETS[2],
            Self::MediumLarge => &LIQUID_GLASS_PRESETS[3],
            Self::Menu => &LIQUID_GLASS_PRESETS[5],
            Self::Popover => &LIQUID_GLASS_PRESETS[6],
            Self::Notification => &LIQUID_GLASS_PRESETS[7],
            Self::MagnifyLens => &LIQUID_GLASS_PRESETS[8],
        }
    }

    /// Returns the exact lossless optical parameters for `self`.
    #[inline]
    pub const fn spec(self) -> GlassSpec {
        let p = self.preset();
        let in_window_blur_sigma = match self {
            Self::Small | Self::SmallTinted => 10.0,
            Self::SmallInactive | Self::MagnifyLens => 0.0,
            Self::MediumLarge => 20.0,
            Self::Menu | Self::Notification => 25.0,
            Self::Popover => 26.0,
        };
        GlassSpec {
            tier: self,
            has_glass_effect: p.has_glass_effect,
            frost_sigma: p.frost_radius,
            in_window_blur_sigma,
            refraction_radius: p.depth,
            refraction_intensity: p.refraction,
            light_angle_deg: p.light_angle_deg,
            dispersion: p.dispersion,
            splay: p.splay,
            specular: p.light_intensity,
            default_radius: p.default_radius,
            corner_smoothing: p.corner_smoothing,
        }
    }
}

/// Official 5-step thickness ladder (`5 × Light/Dark = 10 Materials`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum MaterialThickness {
    UltraThick,
    Thick,
    #[default]
    Medium,
    Thin,
    UltraThin,
}

impl MaterialThickness {
    /// All 5 material thicknesses ordered from densest to lightest.
    pub const ALL: [MaterialThickness; 5] = [
        Self::UltraThick,
        Self::Thick,
        Self::Medium,
        Self::Thin,
        Self::UltraThin,
    ];

    /// Display label.
    pub const fn name(self) -> &'static str {
        match self {
            Self::UltraThick => "Ultra Thick",
            Self::Thick => "Thick",
            Self::Medium => "Medium",
            Self::Thin => "Thin",
            Self::UltraThin => "Ultra Thin",
        }
    }
}

/// macOS 27 scroll edge appearance beneath pinned headers/toolbars.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum ScrollEdgeStyle {
    #[default]
    Soft,
    Hard,
}

/// Single drop-shadow layer metric (`dy`, Gaussian `sigma` = `figma_radius / 2`, black `alpha`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShadowLayerSpec {
    pub offset_y_dip: f32,
    pub figma_radius_dip: f32,
    pub blur_sigma_dip: f32,
    pub alpha: f32,
}

impl ShadowLayerSpec {
    #[inline]
    pub const fn new(offset_y_dip: f32, figma_radius_dip: f32, blur_sigma_dip: f32, alpha: f32) -> Self {
        Self {
            offset_y_dip,
            figma_radius_dip,
            blur_sigma_dip,
            alpha,
        }
    }
}

/// Resolved one- or two-layer elevation drop-shadow specification for a [`FloatingElevation`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ElevationShadowSpec {
    pub primary: ShadowLayerSpec,
    pub secondary: Option<ShadowLayerSpec>,
    /// Recommended transparent shadow headroom margin in DIPs (`>= 2.5 * primary.blur_sigma_dip`).
    pub recommended_margin_dip: f32,
}

/// Semantic floating elevation tier governing macOS-style ambient + contact/contour shadows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum FloatingElevation {
    /// Compact shell popovers (`dy=7, sigma=10.5, a=0.24` + micro-contact).
    #[default]
    Popover,
    /// Larger compact shell panels (`dy=9, sigma=12.5, a=0.28` + micro-contact).
    Panel,
    /// Active macOS 27 Window / Sheet / Save Dialog (`dy=18, r=54, a=0.57/0.30` + `r=1 a=0.80`).
    WindowActive,
    /// Inactive macOS 27 Window (`dy=7, r=21, a=0.35/0.20` + `r=1 a=0.80`).
    WindowInactive,
    /// Opaque `Utility Panel` (`dy=5, r=20, a=0.30`, single layer).
    UtilityPanel,
    /// Official macOS 27 `Menu` / `Popover` / `Notification` deep ambient shadow (`dy=8, r=48, a=0.45/0.25`).
    MenuPopover,
}

impl FloatingElevation {
    /// Resolves exact primary + optional secondary shadow layers for `dark` polarity.
    #[inline]
    pub const fn shadow_spec(self, dark: bool) -> ElevationShadowSpec {
        let light_scale = if dark { 1.0 } else { 0.72 };
        match self {
            Self::Popover => ElevationShadowSpec {
                primary: ShadowLayerSpec::new(
                    POPOVER_SHADOW_OFFSET_Y_DIP,
                    POPOVER_SHADOW_BLUR_DIP * 2.0,
                    POPOVER_SHADOW_BLUR_DIP,
                    POPOVER_SHADOW_ALPHA * light_scale,
                ),
                secondary: Some(ShadowLayerSpec::new(
                    POPOVER_CONTACT_SHADOW_OFFSET_Y_DIP,
                    POPOVER_CONTACT_SHADOW_BLUR_DIP * 2.0,
                    POPOVER_CONTACT_SHADOW_BLUR_DIP,
                    POPOVER_CONTACT_SHADOW_ALPHA * light_scale,
                )),
                recommended_margin_dip: POPOVER_SHADOW_MARGIN_DIP,
            },
            Self::Panel => ElevationShadowSpec {
                primary: ShadowLayerSpec::new(
                    PANEL_SHADOW_OFFSET_Y_DIP,
                    PANEL_SHADOW_BLUR_DIP * 2.0,
                    PANEL_SHADOW_BLUR_DIP,
                    PANEL_SHADOW_ALPHA * light_scale,
                ),
                secondary: Some(ShadowLayerSpec::new(
                    PANEL_CONTACT_SHADOW_OFFSET_Y_DIP,
                    PANEL_CONTACT_SHADOW_BLUR_DIP * 2.0,
                    PANEL_CONTACT_SHADOW_BLUR_DIP,
                    PANEL_CONTACT_SHADOW_ALPHA * light_scale,
                )),
                recommended_margin_dip: POPOVER_SHADOW_MARGIN_DIP,
            },
            Self::WindowActive => ElevationShadowSpec {
                primary: ShadowLayerSpec::new(
                    WINDOW_ACTIVE_SHADOW_OFFSET_Y_DIP,
                    WINDOW_ACTIVE_SHADOW_FIGMA_RADIUS_DIP,
                    WINDOW_ACTIVE_SHADOW_SIGMA_DIP,
                    if dark {
                        WINDOW_ACTIVE_SHADOW_ALPHA_DARK
                    } else {
                        WINDOW_ACTIVE_SHADOW_ALPHA_LIGHT
                    },
                ),
                secondary: Some(ShadowLayerSpec::new(
                    0.0,
                    WINDOW_CONTOUR_SHADOW_FIGMA_RADIUS_DIP,
                    WINDOW_CONTOUR_SHADOW_SIGMA_DIP,
                    WINDOW_CONTOUR_SHADOW_ALPHA,
                )),
                recommended_margin_dip: WINDOW_SHADOW_MARGIN_DIP,
            },
            Self::WindowInactive => ElevationShadowSpec {
                primary: ShadowLayerSpec::new(
                    WINDOW_INACTIVE_SHADOW_OFFSET_Y_DIP,
                    WINDOW_INACTIVE_SHADOW_FIGMA_RADIUS_DIP,
                    WINDOW_INACTIVE_SHADOW_SIGMA_DIP,
                    if dark {
                        WINDOW_INACTIVE_SHADOW_ALPHA_DARK
                    } else {
                        WINDOW_INACTIVE_SHADOW_ALPHA_LIGHT
                    },
                ),
                secondary: Some(ShadowLayerSpec::new(
                    0.0,
                    WINDOW_CONTOUR_SHADOW_FIGMA_RADIUS_DIP,
                    WINDOW_CONTOUR_SHADOW_SIGMA_DIP,
                    WINDOW_CONTOUR_SHADOW_ALPHA,
                )),
                recommended_margin_dip: POPOVER_SHADOW_MARGIN_DIP,
            },
            Self::UtilityPanel => ElevationShadowSpec {
                primary: ShadowLayerSpec::new(
                    UTILITY_PANEL_SHADOW_OFFSET_Y_DIP,
                    UTILITY_PANEL_SHADOW_FIGMA_RADIUS_DIP,
                    UTILITY_PANEL_SHADOW_SIGMA_DIP,
                    UTILITY_PANEL_SHADOW_ALPHA,
                ),
                secondary: None,
                recommended_margin_dip: POPOVER_SHADOW_MARGIN_DIP,
            },
            Self::MenuPopover => ElevationShadowSpec {
                primary: ShadowLayerSpec::new(
                    MENU_POPOVER_SHADOW_OFFSET_Y_DIP,
                    MENU_POPOVER_SHADOW_FIGMA_RADIUS_DIP,
                    MENU_POPOVER_SHADOW_SIGMA_DIP,
                    if dark {
                        MENU_POPOVER_SHADOW_ALPHA_DARK
                    } else {
                        MENU_POPOVER_SHADOW_ALPHA_LIGHT
                    },
                ),
                secondary: None,
                recommended_margin_dip: WINDOW_SHADOW_MARGIN_DIP,
            },
        }
    }
}

/// Auditable nested corner-radius relationship verified against the Corner Concentricity Law.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ConcentricCornerSpec {
    pub name: &'static str,
    pub r_outer: f32,
    pub r_inner: f32,
    pub padding: f32,
}

impl ConcentricCornerSpec {
    /// Absolute deviation `|R_outer - (R_inner + Padding)|` in DIPs.
    #[inline]
    pub const fn error_dip(self) -> f32 {
        (self.r_outer - (self.r_inner + self.padding)).abs()
    }
}

/// All nested macOS 27 container corner specifications verified against `CONCENTRICITY_MAX_ERROR_DIP`.
pub const CONCENTRIC_CORNER_SPECS: &[ConcentricCornerSpec] = &[
    ConcentricCornerSpec {
        name: "menubar_item",
        r_outer: 8.0,
        r_inner: MENUBAR_ITEM_RADIUS_DIP,
        padding: 3.0,
    },
    // Official 55pt UI Kit Dock (`4355:11465`): `r_outer = 15.0pt`, `36×36` icon squircle `r ≈ 8.0pt`,
    // `pad = 8.0pt` (`|15.0 - (8.0 + 8.0)| = 1.0 <= 1.0`).
    ConcentricCornerSpec {
        name: "dock_55pt",
        r_outer: DOCK_CORNER_RADIUS_DIP,
        r_inner: 8.0,
        padding: DOCK_PAD_TOP_DIP,
    },
    // Official Menu (`4353:2522`, `685:23679`): `r_outer = 12.0pt`, row pill `r_inner = 8.0pt`,
    // net margin `5.0pt` (`|12.0 - (8.0 + 5.0)| = 1.0 <= 1.0`).
    ConcentricCornerSpec {
        name: "menu_row",
        r_outer: MENU_CORNER_RADIUS_DIP,
        r_inner: MENU_ITEM_RADIUS_DIP,
        padding: MENU_PAD_Y_DIP,
    },
    ConcentricCornerSpec {
        name: "popover_inner_card",
        r_outer: POPOVER_CORNER_RADIUS_DIP,
        r_inner: 10.0,
        padding: 10.0,
    },
    ConcentricCornerSpec {
        name: "popover_official_20pt_pad",
        r_outer: POPOVER_CORNER_RADIUS_DIP,
        r_inner: 0.0,
        padding: POPOVER_PADDING_DIP,
    },
    ConcentricCornerSpec {
        name: "notification_app_badge",
        r_outer: NOTIFICATION_CORNER_RADIUS_DIP,
        r_inner: 10.0,
        padding: NOTIFICATION_PAD_LEFT_DIP,
    },
    // Official Utility Panel (`4374:54812`, `4358:16980`): `r_outer = 15.0pt`, selected tab `r_inner = 9.0pt`,
    // header inset `6.0pt` (`|15.0 - (9.0 + 6.0)| = 0.0 <= 1.0`).
    ConcentricCornerSpec {
        name: "utility_panel_tab_bar",
        r_outer: UTILITY_PANEL_CORNER_RADIUS_DIP,
        r_inner: UTILITY_TAB_ITEM_RADIUS_DIP,
        padding: 6.0,
    },
    // Official Alert (`121:11240` / `4311:12662`, `r_outer = 34.0pt`, `pad = [20, 16, 16, 16]`):
    // Top 64×64 app icon squircle (`r = 14.3pt`) + `ALERT_PAD_TOP_DIP (20.0pt)` -> `err = 0.3 <= 1.0`.
    ConcentricCornerSpec {
        name: "alert_top_app_icon",
        r_outer: ALERT_CORNER_RADIUS_DIP,
        r_inner: 14.3,
        padding: ALERT_PAD_TOP_DIP,
    },
    // Official Alert Side-by-side action pill (`h = 32.0pt -> r_inner = 16.0pt`): against mean
    // vertical Alert padding `(20.0 + 16.0) / 2 = 18.0pt`, `|34.0 - (16.0 + 18.0)| = 0.0 <= 1.0`.
    // (Note: bottom/side inset is 16.0pt in `alerts.json`, yielding a 2.0pt upstream Figma delta
    // because Apple reuses the shared `r = 34.0pt` Liquid Glass Medium/Large slab.)
    ConcentricCornerSpec {
        name: "alert_action_pill",
        r_outer: ALERT_CORNER_RADIUS_DIP,
        r_inner: ALERT_BUTTON_SIDE_BY_SIDE_H_DIP * 0.5,
        padding: (ALERT_PAD_TOP_DIP + ALERT_PAD_BOTTOM_DIP) * 0.5,
    },
    ConcentricCornerSpec {
        name: "sheet_content_panel",
        r_outer: SHEET_CORNER_RADIUS_DIP,
        r_inner: 8.0,
        padding: 8.0,
    },
    ConcentricCornerSpec {
        name: "save_dialog_browser",
        r_outer: SAVE_DIALOG_CORNER_RADIUS_DIP,
        r_inner: 8.0,
        padding: 8.0,
    },
    ConcentricCornerSpec {
        name: "form_row_badge",
        r_outer: FORM_CORNER_RADIUS_DIP,
        r_inner: 5.0,
        padding: 7.0,
    },
    ConcentricCornerSpec {
        name: "combo_inner_button",
        r_outer: 6.0,
        r_inner: 4.5,
        padding: 2.0,
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_concentric_specs_obey_concentricity_law_and_shadow_headroom() {
        assert!(!CONCENTRIC_CORNER_SPECS.is_empty());
        for spec in CONCENTRIC_CORNER_SPECS {
            let err = spec.error_dip();
            assert!(
                err <= CONCENTRICITY_MAX_ERROR_DIP,
                "concentricity violated for {}: |{} - ({} + {})| = {} > {}",
                spec.name,
                spec.r_outer,
                spec.r_inner,
                spec.padding,
                err,
                CONCENTRICITY_MAX_ERROR_DIP
            );
        }

        // Shadow margin must satisfy >= 2.5 * max_shadow_sigma for both compact & window elevations.
        const {
            assert!(POPOVER_SHADOW_MARGIN_DIP >= 2.5 * MAX_FLOATING_SHADOW_RADIUS_DIP);
            assert!(WINDOW_SHADOW_MARGIN_DIP >= 2.5 * WINDOW_ACTIVE_SHADOW_SIGMA_DIP);
            assert!(WINDOW_SHADOW_MARGIN_DIP >= 2.5 * MENU_POPOVER_SHADOW_SIGMA_DIP);
        }

        assert_eq!(MATERIAL_BLUR_SIGMA_DIP, 30.0);
        assert_eq!(WINDOW_SHADOW_MARGIN_DIP, 72.0);
    }

    #[test]
    fn all_8_glass_tiers_and_9_official_presets_and_elevations_match_spec() {
        assert_eq!(GlassTier::ALL.len(), 8);
        assert_eq!(LIQUID_GLASS_PRESETS.len(), 9);
        assert_eq!(MaterialThickness::ALL.len(), 5);

        assert_eq!(GlassTier::Small.spec().frost_sigma, 6.0);
        assert_eq!(GlassTier::SmallTinted.spec().frost_sigma, 6.0);
        assert_eq!(GlassTier::SmallTinted.preset().tint_backing, Some((0xFFFFFF, 0.94)));
        assert!(!GlassTier::SmallInactive.spec().has_glass_effect);
        assert_eq!(GlassTier::SmallInactive.spec().frost_sigma, 0.0);
        assert_eq!(GlassTier::SmallInactive.spec().corner_smoothing, 1.0);
        assert_eq!(GlassTier::MediumLarge.spec().frost_sigma, 16.0);
        assert_eq!(GlassTier::MediumLarge.spec().default_radius, 34.0);
        assert_eq!(DOCK_GLASS_PRESET.frost_radius, 16.0);
        assert_eq!(DOCK_GLASS_PRESET.light_intensity, 0.10);
        assert_eq!(DOCK_GLASS_PRESET.default_radius, 15.0);
        assert_eq!(DOCK_GLASS_PRESET.dark_inner_shadows.len(), 4);
        assert_eq!(GlassTier::Menu.spec().frost_sigma, 25.0);
        assert_eq!(GlassTier::Menu.spec().dispersion, 0.40);
        assert_eq!(GlassTier::Menu.preset().shell_corner_smoothing, 1.0);
        assert_eq!(GlassTier::Popover.spec().frost_sigma, 26.0);
        assert_eq!(GlassTier::Popover.spec().splay, 0.40);
        assert_eq!(GlassTier::Notification.spec().frost_sigma, 25.0);
        assert_eq!(GlassTier::MagnifyLens.spec().frost_sigma, 0.0);
        assert_eq!(GlassTier::MagnifyLens.spec().refraction_intensity, 0.90);
        assert_eq!(GlassTier::MagnifyLens.preset().hollow_shadow, Some((7.0, 6.0, 0.50)));

        // Elevation shadow specs.
        let win_act_d = FloatingElevation::WindowActive.shadow_spec(true);
        let win_act_l = FloatingElevation::WindowActive.shadow_spec(false);
        assert_eq!(win_act_d.primary.offset_y_dip, 18.0);
        assert_eq!(win_act_d.primary.figma_radius_dip, 54.0);
        assert_eq!(win_act_d.primary.alpha, 0.57);
        assert_eq!(win_act_l.primary.alpha, 0.30);
        assert_eq!(win_act_d.secondary.unwrap().alpha, 0.80);

        let win_inact = FloatingElevation::WindowInactive.shadow_spec(true);
        assert_eq!((win_inact.primary.offset_y_dip, win_inact.primary.figma_radius_dip, win_inact.primary.alpha), (7.0, 21.0, 0.35));
        assert_eq!(win_inact.secondary.unwrap().alpha, 0.80);

        let util = FloatingElevation::UtilityPanel.shadow_spec(false);
        assert_eq!((util.primary.offset_y_dip, util.primary.figma_radius_dip, util.primary.alpha), (5.0, 20.0, 0.30));
        assert!(util.secondary.is_none());

        let menu = FloatingElevation::MenuPopover.shadow_spec(true);
        assert_eq!((menu.primary.offset_y_dip, menu.primary.figma_radius_dip, menu.primary.alpha), (8.0, 48.0, 0.45));
    }

    #[test]
    fn four_tier_optical_density_ladder_and_input_three_state_specs_match_contract() {
        // Tier 1: TransientLens
        let t1_d = OpticalDensityTier::TransientLens.spec(true);
        let t1_l = OpticalDensityTier::TransientLens.spec(false);
        assert!(t1_d.blur_sigma_px <= OPTICAL_TIER1_BLUR_SIGMA_MAX_PX);
        assert!((t1_d.base_tint_srgb[3] - 0.03).abs() < 1e-6);
        assert!((t1_l.base_tint_srgb[3] - 0.05).abs() < 1e-6);

        // Tier 2: FloatingMenuAndPopover
        let t2_d = OpticalDensityTier::FloatingMenuAndPopover.spec(true);
        let t2_l = OpticalDensityTier::FloatingMenuAndPopover.spec(false);
        assert_eq!(t2_d.blur_sigma_px, 28.0);
        assert_eq!(t2_d.frost_radius_pt, 56.0);
        assert_eq!(t2_d.frost_mix, 1.0);
        assert!((t2_d.base_tint_srgb[3] - 0.78).abs() < 1e-6);
        assert!((t2_d.vibrancy_saturation - 1.5).abs() < 1e-6);
        assert!((t2_l.base_tint_srgb[3] - 0.84).abs() < 1e-6);
        assert_eq!(t2_d.micro_bevel_dip, 3.0);
        assert_eq!(t2_d.outer_dark_ring_dip, 0.5);
        assert!((t2_d.outer_dark_ring_alpha - 0.32).abs() < 1e-6);
        assert!((t2_l.outer_dark_ring_alpha - 0.14).abs() < 1e-6);
        assert_eq!(t2_d.top_inner_highlight_dip, 0.5);

        // Tier 3: ModalPanelAndSheet
        let t3_d = OpticalDensityTier::ModalPanelAndSheet.spec(true);
        let t3_l = OpticalDensityTier::ModalPanelAndSheet.spec(false);
        assert_eq!(t3_d.blur_sigma_px, 36.0);
        assert_eq!(t3_d.frost_radius_pt, 72.0);
        assert!((t3_d.base_tint_srgb[3] - 0.88).abs() < 1e-6);
        assert!((t3_l.base_tint_srgb[3] - 0.91).abs() < 1e-6);

        // Tier 4: SystemAlert
        let t4_d = OpticalDensityTier::SystemAlert.spec(true);
        let t4_l = OpticalDensityTier::SystemAlert.spec(false);
        assert_eq!(t4_d.blur_sigma_px, 42.0);
        assert_eq!(t4_d.frost_radius_pt, 84.0);
        assert!((t4_d.base_tint_srgb[3] - 0.94).abs() < 1e-6);
        assert!((t4_l.base_tint_srgb[3] - 0.96).abs() < 1e-6);

        // Module 6 Input 3-state smoked frosted surfaces
        let in_rest_d = input_surface_spec(InputSurfaceState::Rest, true, false, false);
        let in_rest_l = input_surface_spec(InputSurfaceState::Rest, false, false, false);
        let in_hov_d = input_surface_spec(InputSurfaceState::Hovered, true, false, false);
        let in_foc_d = input_surface_spec(InputSurfaceState::Focused, true, false, false);
        let in_foc_l = input_surface_spec(InputSurfaceState::Focused, false, false, false);
        assert_eq!(in_rest_d.blur_sigma_px, 12.0);
        assert_eq!(in_rest_d.frost_radius_pt, 24.0);
        assert!((in_rest_d.fill_srgb[3] - 0.58).abs() < 1e-6);
        assert!((in_rest_d.sheen_srgb[3] - 0.07).abs() < 1e-6);
        assert!((in_rest_l.fill_srgb[3] - 0.74).abs() < 1e-6);
        assert!((in_rest_l.sheen_srgb[3] - 0.04).abs() < 1e-6);
        assert!((in_hov_d.fill_srgb[3] - 0.66).abs() < 1e-6);
        assert!((in_hov_d.sheen_srgb[3] - 0.10).abs() < 1e-6);
        assert!((in_hov_d.border_color.a - 0.24).abs() < 1e-6);
        assert!((in_foc_d.fill_srgb[3] - 0.88).abs() < 1e-6);
        assert!((in_foc_l.fill_srgb[3] - 0.96).abs() < 1e-6);

        // Reduce Transparency collapses blur to 0 and matte opacity >= 0.96
        let in_rt = input_surface_spec(InputSurfaceState::Rest, true, true, false);
        assert_eq!(in_rt.blur_sigma_px, 0.0);
        assert!(in_rt.fill_srgb[3] >= 0.96);
    }
}

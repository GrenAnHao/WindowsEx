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

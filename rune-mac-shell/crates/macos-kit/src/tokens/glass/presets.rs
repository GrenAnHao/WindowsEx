use super::super::colors::FigmaBlendMode;
use super::super::sizes::{
    ALERT_CORNER_RADIUS_DIP, DOCK_CORNER_RADIUS_DIP, MENU_CORNER_RADIUS_DIP,
    NOTIFICATION_CORNER_RADIUS_DIP, POPOVER_CORNER_RADIUS_DIP,
};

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

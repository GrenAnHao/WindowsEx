//! Unified macOS 27 (Liquid Glass) optical heightfield & jelly-physics single source of truth.
//!
//! Shared identically across `macos-kit` live components (`MacSwitch`, `MacSlider`,
//! `MacSegmentedControl`, `MacButton`, `MacPopover`), `shell-ui::optical_lab` (`Optical & Physics
//! Lab`), `motion_config.json` hot-reload, and `macos-kit-studio`.

use std::collections::HashMap;
use std::f32::consts::PI;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, RwLock};

use crate::tokens::sizes::ControlSize;

/// Global monotonic backdrop invalidation epoch bumped on route changes or explicit clears so
/// glass surfaces and backdrop caches never sample stale pixels from a previous view.
static BACKDROP_CACHE_EPOCH: AtomicU64 = AtomicU64::new(1);

/// Invalidates all backdrop-dependent caches by bumping the monotonic backdrop epoch and returns
/// the new epoch number. Call on every studio/shell route change or overlay surface reset.
#[inline]
pub fn invalidate_backdrop_caches() -> u64 {
    BACKDROP_CACHE_EPOCH.fetch_add(1, Ordering::AcqRel) + 1
}

/// Returns the current monotonic backdrop invalidation epoch.
#[inline]
pub fn backdrop_cache_epoch() -> u64 {
    BACKDROP_CACHE_EPOCH.load(Ordering::Acquire)
}

/// Five analytic Liquid Glass bevel heightfield profiles shared bit-for-bit between CPU raytracing
/// (`shell_ui::optical_lab::math`), the Optical Lab 2-pass pipeline, and Rune's native WGSL
/// component compositor (`liquid_glass.wgsl`).
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum SurfaceProfile {
    /// Quarter-circle convex arc: `z(u) = sqrt(2u - u^2)`.
    ConvexCircle = 0,
    /// Apple G2-continuous superellipse convex profile (Slider / Button / Popover default).
    #[default]
    ConvexSquircle = 1,
    /// Concave bevel slope (kube.io Concave): `z(u) = 1 - sqrt(1 - u^2)`.
    ConcaveBevel = 2,
    /// Plano-concave diverging lens (thicker rim, thinner center): `z(u) = 1 - 0.80 * s(u)`.
    DivergingLens = 3,
    /// Dual-curvature Lip bezel (outer convex magnification + inner concave trough; Switch default).
    Lip = 4,
}

impl SurfaceProfile {
    pub const ALL: [Self; 5] = [
        Self::ConvexCircle,
        Self::ConvexSquircle,
        Self::ConcaveBevel,
        Self::DivergingLens,
        Self::Lip,
    ];

    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }

    #[inline]
    pub const fn from_u32(v: u32) -> Self {
        match v {
            0 => Self::ConvexCircle,
            1 => Self::ConvexSquircle,
            2 => Self::ConcaveBevel,
            3 => Self::DivergingLens,
            _ => Self::Lip,
        }
    }

    #[inline]
    pub const fn label(self, zh: bool) -> &'static str {
        match (self, zh) {
            (Self::ConvexCircle, false) => "Convex Circle",
            (Self::ConvexCircle, true) => "圆弧凸面",
            (Self::ConvexSquircle, false) => "Convex Squircle",
            (Self::ConvexSquircle, true) => "超椭圆凸面",
            (Self::ConcaveBevel, false) => "Concave Bevel",
            (Self::ConcaveBevel, true) => "内凹坡面",
            (Self::DivergingLens, false) => "Diverging Lens",
            (Self::DivergingLens, true) => "发散凹镜",
            (Self::Lip, false) => "Lip Bezel",
            (Self::Lip, true) => "唇形双曲面",
        }
    }

    #[inline]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::ConvexCircle => "Circle",
            Self::ConvexSquircle => "Squircle",
            Self::ConcaveBevel => "Concave",
            Self::DivergingLens => "Diverge",
            Self::Lip => "Lip",
        }
    }
}

/// Ten testable & live-tunable Liquid Glass component families shared between `Optical & Physics
/// Lab` and `macos-kit`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum OpticalComponentKind {
    #[default]
    Switch,
    Slider,
    CenterSlider,
    Segmented,
    SearchField,
    TextField,
    GlassButton,
    Popover12Way,
    FloatingBar,
    FreeLens,
}

impl OpticalComponentKind {
    pub const ALL: [Self; 10] = [
        Self::Switch,
        Self::Slider,
        Self::CenterSlider,
        Self::Segmented,
        Self::SearchField,
        Self::TextField,
        Self::GlassButton,
        Self::Popover12Way,
        Self::FloatingBar,
        Self::FreeLens,
    ];

    pub const COUNT: usize = Self::ALL.len();

    #[inline]
    pub const fn index(self) -> usize {
        match self {
            Self::Switch => 0,
            Self::Slider => 1,
            Self::CenterSlider => 2,
            Self::Segmented => 3,
            Self::SearchField => 4,
            Self::TextField => 5,
            Self::GlassButton => 6,
            Self::Popover12Way => 7,
            Self::FloatingBar => 8,
            Self::FreeLens => 9,
        }
    }

    #[inline]
    pub const fn from_index(idx: usize) -> Self {
        match idx {
            0 => Self::Switch,
            1 => Self::Slider,
            2 => Self::CenterSlider,
            3 => Self::Segmented,
            4 => Self::SearchField,
            5 => Self::TextField,
            6 => Self::GlassButton,
            7 => Self::Popover12Way,
            8 => Self::FloatingBar,
            _ => Self::FreeLens,
        }
    }

    #[inline]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Switch => "switch",
            Self::Slider => "slider",
            Self::CenterSlider => "center-slider",
            Self::Segmented => "segmented",
            Self::SearchField => "search-field",
            Self::TextField => "text-field",
            Self::GlassButton => "glass-button",
            Self::Popover12Way => "popover-12way",
            Self::FloatingBar => "floating-bar",
            Self::FreeLens => "free-lens",
        }
    }

    pub fn from_slug(raw: &str) -> Option<Self> {
        let s = raw.trim().to_ascii_lowercase().replace(['_', '-'], "");
        match s.as_str() {
            "switch" | "toggle" => Some(Self::Switch),
            "slider" => Some(Self::Slider),
            "centerslider" | "center" | "centerbiased" => Some(Self::CenterSlider),
            "segmented" | "seg" => Some(Self::Segmented),
            "searchfield" | "search" | "searchbox" => Some(Self::SearchField),
            "textfield" | "input" | "textinput" | "field" => Some(Self::TextField),
            "glassbutton" | "button" => Some(Self::GlassButton),
            "popover12way" | "popover" => Some(Self::Popover12Way),
            "floatingbar" | "player" | "music" | "bar" | "card" => Some(Self::FloatingBar),
            "freelens" | "lens" | "free" => Some(Self::FreeLens),
            _ => None,
        }
    }

    #[inline]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Switch => "Switch",
            Self::Slider => "Slider",
            Self::CenterSlider => "Center",
            Self::Segmented => "Segmented",
            Self::SearchField => "Search",
            Self::TextField => "Input",
            Self::GlassButton => "Button",
            Self::Popover12Way => "Popover",
            Self::FloatingBar => "Player",
            Self::FreeLens => "Free Lens",
        }
    }
}

/// Optical & clear-coat material tuning parameters for a Liquid Glass surface.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct OpticalTuning {
    pub profile: SurfaceProfile,
    pub bezel_width_px: f32,
    pub glass_thickness_px: f32,
    pub ior: f32,
    pub dispersion: f32,
    pub lip_mix: f32,
    pub frost_blur_dip: f32,
    pub frost_mix: f32,
    pub tint_alpha: f32,
    pub squircle_n: f32,
    pub light_angle_deg: f32,
    pub specular_opacity: f32,
    pub specular_falloff: f32,
    pub specular_saturation: f32,
    pub opposite_rim_gain: f32,
}

impl Default for OpticalTuning {
    fn default() -> Self {
        Self {
            profile: SurfaceProfile::Lip,
            bezel_width_px: 12.0,
            glass_thickness_px: 16.0,
            ior: 1.50,
            dispersion: 0.06,
            lip_mix: 1.00,
            frost_blur_dip: 0.0,
            frost_mix: 0.0,
            tint_alpha: 0.03,
            squircle_n: 2.0,
            light_angle_deg: -45.0,
            specular_opacity: 0.30,
            specular_falloff: 5.0,
            specular_saturation: 1.45,
            opposite_rim_gain: 0.24,
        }
    }
}

impl OpticalTuning {
    #[inline]
    pub fn light_angle_rad(self) -> f32 {
        self.light_angle_deg * (PI / 180.0)
    }

    /// Converts this optical tuning + 2D jelly deformation vector `[sx_eff, sy_eff, shear, tilt_rad]`
    /// directly into the GPU [`macos_optical::PhysicalOpticalParams`].
    #[inline]
    pub fn to_physical_params(self, jelly_deform: [f32; 4]) -> macos_optical::PhysicalOpticalParams {
        macos_optical::PhysicalOpticalParams {
            profile_mode: self.profile as u32,
            bezel_width_pt: self.bezel_width_px.clamp(2.0, 72.0),
            glass_thickness_pt: self.glass_thickness_px.clamp(0.0, 96.0),
            ior: self.ior.clamp(1.0, 2.2),
            dispersion: self.dispersion.clamp(0.0, 0.25),
            lip_mix: self.lip_mix.clamp(0.0, 1.2),
            frost_mix: self.frost_mix.clamp(0.0, 1.0),
            tint_alpha: self.tint_alpha.clamp(0.0, 1.0),
            squircle_n: self.squircle_n.clamp(2.0, 5.0),
            light_angle_deg: self.light_angle_deg,
            specular_opacity: self.specular_opacity.clamp(0.0, 1.0),
            specular_falloff: self.specular_falloff.clamp(1.5, 12.0),
            specular_saturation: self.specular_saturation.clamp(1.0, 8.0),
            opposite_rim_gain: self.opposite_rim_gain.clamp(0.0, 1.0),
            jelly_deform,
        }
    }
}

/// Spring dynamics, transient press swell, jelly wobble damping, metaball liquid merge, velocity
/// stretch, and rubber-band tuning constants.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct PhysicsTuning {
    /// `None` = follow live gesture; `Some(0.5)` / `Some(1.0)` locks active lens presence for scrubbing.
    pub active_lock: Option<f32>,
    pub press_response_s: f32,
    pub press_damping: f32,
    pub settle_response_s: f32,
    pub settle_damping: f32,
    pub lens_expand_scale: f32,
    pub velocity_stretch: f32,
    pub rubber_limit: f32,
    pub rubber_coeff: f32,
    pub time_scale: f32,
    /// Under-damped jelly wobble damping ratio (`0.22..=1.00`, lower = more elastic overshoot).
    pub jelly_damping: f32,
    /// Smooth-minimum liquid bridge merge radius (`0.0..=48.0 px`, `FreeLens` anchor orb default `26.0`).
    pub liquid_merge_px: f32,
}

impl Default for PhysicsTuning {
    fn default() -> Self {
        Self {
            active_lock: Some(1.0),
            press_response_s: 0.15,
            press_damping: 0.86,
            settle_response_s: 0.28,
            settle_damping: 0.84,
            lens_expand_scale: 1.55,
            velocity_stretch: 0.14,
            rubber_limit: 0.09,
            rubber_coeff: 0.25,
            time_scale: 1.0,
            jelly_damping: 0.46,
            liquid_merge_px: 0.0,
        }
    }
}

/// Complete strongly typed optical + physics tuning specification for one component family.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct ComponentTuningSpec {
    pub kind: OpticalComponentKind,
    pub optical: OpticalTuning,
    pub physics: PhysicsTuning,
}

impl Default for ComponentTuningSpec {
    fn default() -> Self {
        Self::official_preset(OpticalComponentKind::Switch, ControlSize::Medium)
    }
}

/// Identifiers for every tunable scalar row in the Optical & Physics Rack (for double-click reset).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LabParamId {
    BezelWidthPx,
    GlassThicknessPx,
    Ior,
    LipMix,
    FrostBlurDip,
    FrostMix,
    TintAlpha,
    SquircleN,
    Dispersion,
    LightAngleDeg,
    SpecularOpacity,
    SpecularFalloff,
    SpecularSaturation,
    OppositeRimGain,
    PressResponseS,
    PressDamping,
    SettleResponseS,
    SettleDamping,
    LensExpandScale,
    VelocityStretch,
    RubberLimit,
    RubberCoeff,
    JellyDamping,
    LiquidMergePx,
}

fn control_size_scale(control_size: ControlSize) -> f32 {
    match control_size {
        ControlSize::Mini => 0.78,
        ControlSize::Small => 0.88,
        ControlSize::Medium => 1.0,
        ControlSize::Large => 1.12,
        ControlSize::ExtraLarge => 1.25,
    }
}

fn default_physics_tuning(kind: OpticalComponentKind) -> PhysicsTuning {
    PhysicsTuning {
        active_lock: None,
        press_response_s: 0.15,
        press_damping: 0.86,
        settle_response_s: 0.28,
        settle_damping: 0.84,
        lens_expand_scale: 1.55,
        velocity_stretch: 0.14,
        rubber_limit: 0.09,
        rubber_coeff: 0.25,
        time_scale: 1.0,
        jelly_damping: if kind == OpticalComponentKind::FreeLens {
            0.36
        } else {
            0.46
        },
        liquid_merge_px: if kind == OpticalComponentKind::FreeLens {
            26.0
        } else {
            0.0
        },
    }
}

fn interactive_control_optical_preset(kind: OpticalComponentKind, size_scale: f32) -> OpticalTuning {
    match kind {
        OpticalComponentKind::Switch => OpticalTuning {
            profile: SurfaceProfile::Lip,
            bezel_width_px: (12.0 * size_scale).clamp(6.0, 24.0),
            glass_thickness_px: (16.0 * size_scale).clamp(8.0, 32.0),
            ior: 1.50,
            dispersion: 0.05,
            lip_mix: 1.00,
            frost_blur_dip: 0.0,
            frost_mix: 0.0,
            tint_alpha: 0.03,
            squircle_n: 2.0,
            light_angle_deg: -45.0,
            specular_opacity: 0.30,
            specular_falloff: 5.0,
            specular_saturation: 1.45,
            opposite_rim_gain: 0.24,
        },
        OpticalComponentKind::Slider | OpticalComponentKind::CenterSlider => OpticalTuning {
            profile: SurfaceProfile::ConvexSquircle,
            bezel_width_px: (10.5 * size_scale).clamp(6.0, 22.0),
            glass_thickness_px: (16.0 * size_scale).clamp(8.0, 32.0),
            ior: 1.52,
            dispersion: 0.05,
            lip_mix: 0.0,
            frost_blur_dip: 0.0,
            frost_mix: 0.0,
            tint_alpha: 0.02,
            squircle_n: 2.0,
            light_angle_deg: -45.0,
            specular_opacity: 0.28,
            specular_falloff: 5.0,
            specular_saturation: 1.45,
            opposite_rim_gain: 0.24,
        },
        OpticalComponentKind::Segmented => OpticalTuning {
            profile: SurfaceProfile::ConvexSquircle,
            bezel_width_px: (11.0 * size_scale).clamp(6.0, 22.0),
            glass_thickness_px: (14.0 * size_scale).clamp(8.0, 28.0),
            ior: 1.48,
            dispersion: 0.04,
            lip_mix: 0.0,
            frost_blur_dip: 1.5,
            frost_mix: 0.12,
            tint_alpha: 0.04,
            squircle_n: 2.0,
            light_angle_deg: -45.0,
            specular_opacity: 0.32,
            specular_falloff: 4.8,
            specular_saturation: 1.50,
            opposite_rim_gain: 0.25,
        },
        OpticalComponentKind::GlassButton => OpticalTuning {
            profile: SurfaceProfile::ConvexSquircle,
            bezel_width_px: (12.0 * size_scale).clamp(6.0, 24.0),
            glass_thickness_px: (16.0 * size_scale).clamp(8.0, 32.0),
            ior: 1.50,
            dispersion: 0.06,
            lip_mix: 0.0,
            frost_blur_dip: 6.0,
            frost_mix: 0.34,
            tint_alpha: 0.06,
            squircle_n: 4.0,
            light_angle_deg: -45.0,
            specular_opacity: 0.68,
            specular_falloff: 4.5,
            specular_saturation: 3.0,
            opposite_rim_gain: 0.48,
        },
        _ => unreachable!("handled by surface_optical_preset"),
    }
}

fn surface_optical_preset(kind: OpticalComponentKind) -> OpticalTuning {
    match kind {
        OpticalComponentKind::SearchField => OpticalTuning {
            profile: SurfaceProfile::ConvexSquircle,
            bezel_width_px: 3.0,
            glass_thickness_px: 4.0,
            ior: 1.35,
            dispersion: 0.0,
            lip_mix: 0.0,
            frost_blur_dip: 12.0,
            frost_mix: 1.0,
            tint_alpha: 0.58,
            squircle_n: 2.0,
            light_angle_deg: -45.0,
            specular_opacity: 0.28,
            specular_falloff: 4.6,
            specular_saturation: 1.8,
            opposite_rim_gain: 0.26,
        },
        OpticalComponentKind::TextField => OpticalTuning {
            profile: SurfaceProfile::ConvexSquircle,
            bezel_width_px: 3.0,
            glass_thickness_px: 4.0,
            ior: 1.35,
            dispersion: 0.0,
            lip_mix: 0.0,
            frost_blur_dip: 12.0,
            frost_mix: 1.0,
            tint_alpha: 0.58,
            squircle_n: 4.0,
            light_angle_deg: -45.0,
            specular_opacity: 0.26,
            specular_falloff: 4.8,
            specular_saturation: 1.6,
            opposite_rim_gain: 0.24,
        },
        OpticalComponentKind::Popover12Way => OpticalTuning {
            profile: SurfaceProfile::ConvexSquircle,
            bezel_width_px: 3.0,
            glass_thickness_px: 4.0,
            ior: 1.35,
            dispersion: 0.01,
            lip_mix: 0.0,
            frost_blur_dip: 28.0,
            frost_mix: 1.0,
            tint_alpha: 0.78,
            squircle_n: 4.0,
            light_angle_deg: -45.0,
            specular_opacity: 0.34,
            specular_falloff: 4.2,
            specular_saturation: 1.5,
            opposite_rim_gain: 0.24,
        },
        OpticalComponentKind::FloatingBar => OpticalTuning {
            profile: SurfaceProfile::ConvexSquircle,
            bezel_width_px: 16.0,
            glass_thickness_px: 20.0,
            ior: 1.48,
            dispersion: 0.06,
            lip_mix: 0.0,
            frost_blur_dip: 10.0,
            frost_mix: 0.36,
            tint_alpha: 0.08,
            squircle_n: 4.0,
            light_angle_deg: -45.0,
            specular_opacity: 0.60,
            specular_falloff: 4.4,
            specular_saturation: 2.8,
            opposite_rim_gain: 0.46,
        },
        OpticalComponentKind::FreeLens => OpticalTuning {
            profile: SurfaceProfile::ConvexSquircle,
            bezel_width_px: 16.0,
            glass_thickness_px: 24.0,
            ior: 1.52,
            dispersion: 0.08,
            lip_mix: 0.0,
            frost_blur_dip: 0.0,
            frost_mix: 0.0,
            tint_alpha: 0.03,
            squircle_n: 2.0,
            light_angle_deg: -45.0,
            specular_opacity: 0.68,
            specular_falloff: 5.0,
            specular_saturation: 3.2,
            opposite_rim_gain: 0.45,
        },
        _ => unreachable!("handled by interactive_control_optical_preset"),
    }
}

impl ComponentTuningSpec {
    /// Returns the official Apple macOS 27 strongly typed preset for `(kind, control_size)`.
    pub fn official_preset(kind: OpticalComponentKind, control_size: ControlSize) -> Self {
        let size_scale = control_size_scale(control_size);
        let base_physics = default_physics_tuning(kind);
        let optical = match kind {
            OpticalComponentKind::Switch
            | OpticalComponentKind::Slider
            | OpticalComponentKind::CenterSlider
            | OpticalComponentKind::Segmented
            | OpticalComponentKind::GlassButton => {
                interactive_control_optical_preset(kind, size_scale)
            }
            OpticalComponentKind::SearchField
            | OpticalComponentKind::TextField
            | OpticalComponentKind::Popover12Way
            | OpticalComponentKind::FloatingBar
            | OpticalComponentKind::FreeLens => surface_optical_preset(kind),
        };

        Self {
            kind,
            optical,
            physics: base_physics,
        }
    }

    /// Dual-track override combinator: returns the active lab override when provided, otherwise
    /// preserves `self` (the official preset).
    #[inline]
    pub fn with_lab_override(self, spec: Option<&ComponentTuningSpec>) -> Self {
        match spec {
            Some(ov) => *ov,
            None => self,
        }
    }

    /// Resets a single tunable parameter row back to the official preset value (double-click reset).
    pub fn reset_param_to_preset(&mut self, param: LabParamId, size: ControlSize) {
        let def = Self::official_preset(self.kind, size);
        match param {
            LabParamId::BezelWidthPx => self.optical.bezel_width_px = def.optical.bezel_width_px,
            LabParamId::GlassThicknessPx => {
                self.optical.glass_thickness_px = def.optical.glass_thickness_px;
            }
            LabParamId::Ior => self.optical.ior = def.optical.ior,
            LabParamId::LipMix => self.optical.lip_mix = def.optical.lip_mix,
            LabParamId::FrostBlurDip => self.optical.frost_blur_dip = def.optical.frost_blur_dip,
            LabParamId::FrostMix => self.optical.frost_mix = def.optical.frost_mix,
            LabParamId::TintAlpha => self.optical.tint_alpha = def.optical.tint_alpha,
            LabParamId::SquircleN => self.optical.squircle_n = def.optical.squircle_n,
            LabParamId::Dispersion => self.optical.dispersion = def.optical.dispersion,
            LabParamId::LightAngleDeg => self.optical.light_angle_deg = def.optical.light_angle_deg,
            LabParamId::SpecularOpacity => {
                self.optical.specular_opacity = def.optical.specular_opacity;
            }
            LabParamId::SpecularFalloff => {
                self.optical.specular_falloff = def.optical.specular_falloff;
            }
            LabParamId::SpecularSaturation => {
                self.optical.specular_saturation = def.optical.specular_saturation;
            }
            LabParamId::OppositeRimGain => {
                self.optical.opposite_rim_gain = def.optical.opposite_rim_gain;
            }
            LabParamId::PressResponseS => {
                self.physics.press_response_s = def.physics.press_response_s;
            }
            LabParamId::PressDamping => self.physics.press_damping = def.physics.press_damping,
            LabParamId::SettleResponseS => {
                self.physics.settle_response_s = def.physics.settle_response_s;
            }
            LabParamId::SettleDamping => self.physics.settle_damping = def.physics.settle_damping,
            LabParamId::LensExpandScale => {
                self.physics.lens_expand_scale = def.physics.lens_expand_scale;
            }
            LabParamId::VelocityStretch => {
                self.physics.velocity_stretch = def.physics.velocity_stretch;
            }
            LabParamId::RubberLimit => self.physics.rubber_limit = def.physics.rubber_limit,
            LabParamId::RubberCoeff => self.physics.rubber_coeff = def.physics.rubber_coeff,
            LabParamId::JellyDamping => self.physics.jelly_damping = def.physics.jelly_damping,
            LabParamId::LiquidMergePx => self.physics.liquid_merge_px = def.physics.liquid_merge_px,
        }
    }

    /// Formats a ready-to-paste Rust constant definition for `[ Copy Rust ]`.
    pub fn to_rust_constants_snippet(&self) -> String {
        let o = self.optical;
        let p = self.physics;
        format!(
            "pub const LAB_{kind_upper}_PRESET: ComponentTuningSpec = ComponentTuningSpec {{\n\
             \x20   kind: OpticalComponentKind::{kind:?},\n\
             \x20   optical: OpticalTuning {{\n\
             \x20       profile: SurfaceProfile::{profile:?},\n\
             \x20       bezel_width_px: {bezel:.2},\n\
             \x20       glass_thickness_px: {thick:.2},\n\
             \x20       ior: {ior:.3},\n\
             \x20       dispersion: {disp:.3},\n\
             \x20       lip_mix: {lip:.2},\n\
             \x20       frost_blur_dip: {fblur:.2},\n\
             \x20       frost_mix: {fmix:.2},\n\
             \x20       tint_alpha: {tint:.3},\n\
             \x20       squircle_n: {sq:.2},\n\
             \x20       light_angle_deg: {ang:.1},\n\
             \x20       specular_opacity: {sop:.2},\n\
             \x20       specular_falloff: {sfall:.2},\n\
             \x20       specular_saturation: {ssat:.2},\n\
             \x20       opposite_rim_gain: {opp:.2},\n\
             \x20   }},\n\
             \x20   physics: PhysicsTuning {{\n\
             \x20       active_lock: None,\n\
             \x20       press_response_s: {pr:.3},\n\
             \x20       press_damping: {pd:.3},\n\
             \x20       settle_response_s: {sr:.3},\n\
             \x20       settle_damping: {sd:.3},\n\
             \x20       lens_expand_scale: {les:.2},\n\
             \x20       velocity_stretch: {vs:.3},\n\
             \x20       rubber_limit: {rl:.3},\n\
             \x20       rubber_coeff: {rc:.3},\n\
             \x20       time_scale: 1.0,\n\
             \x20       jelly_damping: {jd:.3},\n\
             \x20       liquid_merge_px: {lm:.2},\n\
             \x20   }},\n\
             }};",
            kind_upper = self.kind.slug().replace('-', "_").to_ascii_uppercase(),
            kind = self.kind,
            profile = o.profile,
            bezel = o.bezel_width_px,
            thick = o.glass_thickness_px,
            ior = o.ior,
            disp = o.dispersion,
            lip = o.lip_mix,
            fblur = o.frost_blur_dip,
            fmix = o.frost_mix,
            tint = o.tint_alpha,
            sq = o.squircle_n,
            ang = o.light_angle_deg,
            sop = o.specular_opacity,
            sfall = o.specular_falloff,
            ssat = o.specular_saturation,
            opp = o.opposite_rim_gain,
            pr = p.press_response_s,
            pd = p.press_damping,
            sr = p.settle_response_s,
            sd = p.settle_damping,
            les = p.lens_expand_scale,
            vs = p.velocity_stretch,
            rl = p.rubber_limit,
            rc = p.rubber_coeff,
            jd = p.jelly_damping,
            lm = p.liquid_merge_px,
        )
    }
}

/// Computes strictly area-preserving `(sx_eff, sy_eff)` from log-strain `(deform_x, deform_y)` and
/// transient `press_scale`.
#[inline]
pub fn area_preserving_jelly_scales(deform_x: f32, deform_y: f32, press_scale: f32) -> (f32, f32) {
    let sx_raw = if deform_x.is_finite() {
        deform_x.clamp(-0.34, 0.38).exp()
    } else {
        1.0
    };
    let sy_raw = if deform_y.is_finite() {
        deform_y.clamp(-0.34, 0.38).exp()
    } else {
        1.0
    };
    let geo = (sx_raw * sy_raw).sqrt().max(1e-4);
    let ps = if press_scale.is_finite() {
        press_scale.clamp(0.82, 1.30)
    } else {
        1.0
    };
    ((sx_raw / geo) * ps, (sy_raw / geo) * ps)
}

// ---------------------------------------------------------------------------
// Thread-Safe Per-Window Live Optical Tuning Registry (`OpticalTuningHandle`)
// ---------------------------------------------------------------------------

static NEXT_OPTICAL_PROFILE_ID: AtomicU32 = AtomicU32::new(1);
static OPTICAL_PROFILES: OnceLock<
    RwLock<HashMap<u32, [Option<ComponentTuningSpec>; OpticalComponentKind::COUNT]>>,
> = OnceLock::new();

#[inline]
fn optical_profiles()
-> &'static RwLock<HashMap<u32, [Option<ComponentTuningSpec>; OpticalComponentKind::COUNT]>> {
    OPTICAL_PROFILES.get_or_init(|| RwLock::new(HashMap::new()))
}

#[derive(Debug)]
struct OpticalProfileSlot {
    id: u32,
}

impl Drop for OpticalProfileSlot {
    fn drop(&mut self) {
        if let Ok(mut map) = optical_profiles().write() {
            map.remove(&self.id);
        }
    }
}

/// Owns an isolated live tuning profile slot (`profile_id > 0`) shared cleanly into [`MacTheme`]
/// without polluting sibling tests or windows.
#[derive(Clone, Debug)]
pub struct OpticalTuningHandle {
    slot: Arc<OpticalProfileSlot>,
}

impl Default for OpticalTuningHandle {
    fn default() -> Self {
        Self::new()
    }
}

impl OpticalTuningHandle {
    /// Allocates a fresh isolated tuning profile slot initially inheriting official presets.
    pub fn new() -> Self {
        let id = loop {
            let candidate = NEXT_OPTICAL_PROFILE_ID.fetch_add(1, Ordering::Relaxed);
            if candidate != 0 {
                break candidate;
            }
        };
        if let Ok(mut map) = optical_profiles().write() {
            map.insert(id, [None; OpticalComponentKind::COUNT]);
        }
        Self {
            slot: Arc::new(OpticalProfileSlot { id }),
        }
    }

    #[inline]
    pub fn id(&self) -> u32 {
        self.slot.id
    }

    pub fn get(&self, kind: OpticalComponentKind, size: ControlSize) -> ComponentTuningSpec {
        resolve_registered_tuning(self.slot.id, kind, size)
    }

    pub fn set(&self, spec: ComponentTuningSpec) {
        if let Ok(mut map) = optical_profiles().write() {
            let entry = map
                .entry(self.slot.id)
                .or_insert([None; OpticalComponentKind::COUNT]);
            entry[spec.kind.index()] = Some(spec);
        }
    }

    pub fn reset(&self, kind: OpticalComponentKind, size: ControlSize) {
        let _ = size;
        if let Ok(mut map) = optical_profiles().write()
            && let Some(entry) = map.get_mut(&self.slot.id)
        {
            entry[kind.index()] = None;
        }
    }

    pub fn reset_all(&self) {
        if let Ok(mut map) = optical_profiles().write()
            && let Some(entry) = map.get_mut(&self.slot.id)
        {
            *entry = [None; OpticalComponentKind::COUNT];
        }
    }

    pub fn load_overrides<'a>(&self, specs: impl IntoIterator<Item = &'a ComponentTuningSpec>) {
        if let Ok(mut map) = optical_profiles().write() {
            let entry = map
                .entry(self.slot.id)
                .or_insert([None; OpticalComponentKind::COUNT]);
            for spec in specs {
                entry[spec.kind.index()] = Some(*spec);
            }
        }
    }
}

/// Resolves component tuning for `(profile_id, kind, size)`: returns the live override when
/// `profile_id > 0` has an override registered for `kind`, otherwise falls back cleanly to
/// [`ComponentTuningSpec::official_preset`].
pub fn resolve_registered_tuning(
    profile_id: u32,
    kind: OpticalComponentKind,
    size: ControlSize,
) -> ComponentTuningSpec {
    if profile_id != 0
        && let Ok(map) = optical_profiles().read()
        && let Some(slots) = map.get(&profile_id)
        && let Some(ov) = slots[kind.index()]
    {
        return ov;
    }
    ComponentTuningSpec::official_preset(kind, size)
}

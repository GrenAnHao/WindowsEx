//! Dual-track component tuning specifications and 16-byte-aligned 96-byte GPU uniform contract
//! for the macOS 27 Optical & Physics Lab.
//!
//! Core optical/physics tuning structs (`SurfaceProfile`, `LabSpecimenKind` =
//! `OpticalComponentKind`, `OpticalTuning`, `PhysicsTuning`, `ComponentTuningSpec`, `LabParamId`)
//! live in `macos_kit::optical` as the single source of truth shared between `macos-kit` live
//! controls and `shell-ui::optical_lab`.

use std::f32::consts::PI;

use macos_kit::ControlSize;
pub use macos_kit::optical::{
    ComponentTuningSpec, LabParamId, OpticalComponentKind as LabSpecimenKind, OpticalTuning,
    PhysicsTuning, SurfaceProfile,
};
use serde::{Deserialize, Serialize};

/// Five GPU fragment shader diagnostic inspection channels.
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
pub enum ShaderDebugView {
    /// Final composited Liquid Glass render.
    #[default]
    FinalComposite = 0,
    /// Signed distance field iso-contours and zero level-set contour check.
    SdfIsoContours = 1,
    /// 3D optical surface normal RGB visualization (`N * 0.5 + 0.5`).
    NormalMapXY = 2,
    /// Refractive pixel displacement magnitude heatmap (Turbo/Inferno ramp).
    UvShiftHeatmap = 3,
    /// Isolated clear-coat specular, ambient chroma boost, and 0.5pt rim mask.
    SpecularAndRim = 4,
}

impl ShaderDebugView {
    pub const ALL: [Self; 5] = [
        Self::FinalComposite,
        Self::SdfIsoContours,
        Self::NormalMapXY,
        Self::UvShiftHeatmap,
        Self::SpecularAndRim,
    ];

    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }

    #[inline]
    pub const fn from_u32(v: u32) -> Self {
        match v {
            0 => Self::FinalComposite,
            1 => Self::SdfIsoContours,
            2 => Self::NormalMapXY,
            3 => Self::UvShiftHeatmap,
            _ => Self::SpecularAndRim,
        }
    }

    pub fn from_slug(raw: &str) -> Option<Self> {
        let s = raw.trim().to_ascii_lowercase().replace(['_', '-'], "");
        match s.as_str() {
            "final" | "composite" | "finalcomposite" | "0" => Some(Self::FinalComposite),
            "sdf" | "iso" | "sdfisocontours" | "1" => Some(Self::SdfIsoContours),
            "normal" | "normalmap" | "normalmapxy" | "normals" | "2" => Some(Self::NormalMapXY),
            "uv" | "shift" | "heatmap" | "uvshiftheatmap" | "3" => Some(Self::UvShiftHeatmap),
            "specular" | "rim" | "specularandrim" | "4" => Some(Self::SpecularAndRim),
            _ => None,
        }
    }

    #[inline]
    pub const fn label(self, zh: bool) -> &'static str {
        match (self, zh) {
            (Self::FinalComposite, false) => "Final",
            (Self::FinalComposite, true) => "合成",
            (Self::SdfIsoContours, false) => "SDF",
            (Self::SdfIsoContours, true) => "SDF",
            (Self::NormalMapXY, false) => "Normal",
            (Self::NormalMapXY, true) => "法线",
            (Self::UvShiftHeatmap, false) => "UV Shift",
            (Self::UvShiftHeatmap, true) => "位移",
            (Self::SpecularAndRim, false) => "Specular",
            (Self::SpecularAndRim, true) => "高光",
        }
    }
}

/// Five optical test backdrops rendered into Pass 1A (`stage_backdrop_sharp_tex`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
pub enum LabBackdropKind {
    /// 45° high-contrast color stripes + horizontal mm ruler.
    #[default]
    DiagonalStripesRuler,
    /// Dense bilingual EN/ZH typography paragraph for legibility & dispersion testing.
    BilingualTypography,
    /// Vivid Lake Tahoe aurora gradient wallpaper.
    TahoeWallpaper,
    /// Crisp 8px high-contrast optical checkerboard.
    FineCheckerboard,
    /// 50% Light / 50% Dark vertical split seam.
    SplitLightDark,
}

impl LabBackdropKind {
    pub const ALL: [Self; 5] = [
        Self::DiagonalStripesRuler,
        Self::BilingualTypography,
        Self::TahoeWallpaper,
        Self::FineCheckerboard,
        Self::SplitLightDark,
    ];

    #[inline]
    pub const fn index(self) -> usize {
        match self {
            Self::DiagonalStripesRuler => 0,
            Self::BilingualTypography => 1,
            Self::TahoeWallpaper => 2,
            Self::FineCheckerboard => 3,
            Self::SplitLightDark => 4,
        }
    }

    #[inline]
    pub const fn from_index(idx: usize) -> Self {
        match idx {
            0 => Self::DiagonalStripesRuler,
            1 => Self::BilingualTypography,
            2 => Self::TahoeWallpaper,
            3 => Self::FineCheckerboard,
            _ => Self::SplitLightDark,
        }
    }

    pub fn from_slug(raw: &str) -> Option<Self> {
        let s = raw.trim().to_ascii_lowercase().replace(['_', '-'], "");
        match s.as_str() {
            "stripes" | "diagonal" | "ruler" | "diagonalstripesruler" | "0" => {
                Some(Self::DiagonalStripesRuler)
            }
            "typography" | "text" | "bilingual" | "bilingualtypography" | "1" => {
                Some(Self::BilingualTypography)
            }
            "tahoe" | "wallpaper" | "tahoewallpaper" | "2" => Some(Self::TahoeWallpaper),
            "checker" | "checkerboard" | "finecheckerboard" | "3" => Some(Self::FineCheckerboard),
            "split" | "splitlightdark" | "4" => Some(Self::SplitLightDark),
            _ => None,
        }
    }

    #[inline]
    pub const fn label(self, zh: bool) -> &'static str {
        match (self, zh) {
            (Self::DiagonalStripesRuler, false) => "45° Stripes & mm Ruler",
            (Self::DiagonalStripesRuler, true) => "45° 彩色斜纹 + 毫米标尺",
            (Self::BilingualTypography, false) => "Bilingual Typography",
            (Self::BilingualTypography, true) => "密集双语排版段落",
            (Self::TahoeWallpaper, false) => "Tahoe Gradient",
            (Self::TahoeWallpaper, true) => "Tahoe 渐变壁纸",
            (Self::FineCheckerboard, false) => "8px Checkerboard",
            (Self::FineCheckerboard, true) => "8px 精细棋盘格",
            (Self::SplitLightDark, false) => "50% Light / Dark Split",
            (Self::SplitLightDark, true) => "亮/暗 50% 垂直分界",
        }
    }
}

/// Packed Popover arrow side (`0 = None`, `1 = Top`, `2 = Bottom`, `3 = Left`, `4 = Right`).
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
pub enum PopoverArrowSide {
    None = 0,
    #[default]
    Top = 1,
    Bottom = 2,
    Left = 3,
    Right = 4,
}

impl PopoverArrowSide {
    pub const SIDES_4: [Self; 4] = [Self::Top, Self::Bottom, Self::Left, Self::Right];

    #[inline]
    pub const fn from_four_index(idx: usize) -> Self {
        match idx {
            0 => Self::Top,
            1 => Self::Bottom,
            2 => Self::Left,
            _ => Self::Right,
        }
    }

    #[inline]
    pub const fn four_index(self) -> usize {
        match self {
            Self::Top | Self::None => 0,
            Self::Bottom => 1,
            Self::Left => 2,
            Self::Right => 3,
        }
    }

    #[inline]
    pub const fn short_label(self, zh: bool) -> &'static str {
        match (self, zh) {
            (Self::Top | Self::None, false) => "T",
            (Self::Top | Self::None, true) => "上",
            (Self::Bottom, false) => "B",
            (Self::Bottom, true) => "下",
            (Self::Left, false) => "L",
            (Self::Left, true) => "左",
            (Self::Right, false) => "R",
            (Self::Right, true) => "右",
        }
    }
}

/// Popover arrow tangent alignment (`Start`, `Center`, `End`), always safe-clamped outside corner arcs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
pub enum PopoverArrowAlign {
    #[default]
    Start,
    Center,
    End,
}

impl PopoverArrowAlign {
    pub const ALL: [Self; 3] = [Self::Start, Self::Center, Self::End];

    #[inline]
    pub const fn index(self) -> usize {
        match self {
            Self::Start => 0,
            Self::Center => 1,
            Self::End => 2,
        }
    }

    #[inline]
    pub const fn from_index(idx: usize) -> Self {
        match idx {
            0 => Self::Start,
            1 => Self::Center,
            _ => Self::End,
        }
    }

    #[inline]
    pub const fn short_label(self, zh: bool) -> &'static str {
        match (self, zh) {
            (Self::Start, false) => "Start",
            (Self::Start, true) => "始",
            (Self::Center, false) => "Mid",
            (Self::Center, true) => "中",
            (Self::End, false) => "End",
            (Self::End, true) => "末",
        }
    }
}

/// Strict 16-byte-aligned 96-byte GPU Uniform contract shared between Rust (`crates/shell-ui`)
/// and WGSL (`shaders.wgsl`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct LiquidGlassUniforms {
    // Offset 0..16
    pub rect_center: [f32; 2],
    pub half_size: [f32; 2],
    // Offset 16..32
    pub viewport_size: [f32; 2],
    pub corner_radius: f32,
    pub squircle_n: f32,
    // Offset 32..48
    pub bezel_width_px: f32,
    pub glass_thickness_px: f32,
    pub ior: f32,
    pub dispersion: f32,
    // Offset 48..64
    pub lip_mix: f32,
    pub frost_mix: f32,
    pub tint_alpha: f32,
    pub light_angle_rad: f32,
    // Offset 64..80
    pub specular_opacity: f32,
    pub specular_falloff: f32,
    pub specular_saturation: f32,
    pub opposite_rim_gain: f32,
    // Offset 80..96
    pub profile_mode: u32,
    pub debug_view: u32,
    pub arrow_packed_side: u32,
    pub arrow_offset_px: f32,
}

const _: () = assert!(std::mem::size_of::<LiquidGlassUniforms>() == 96);

/// Packs `OpticalTuning` + laid-out pixel geometry into the 96-byte GPU uniform block.
#[allow(clippy::too_many_arguments)]
pub fn optical_to_uniforms(
    optical: OpticalTuning,
    rect_center: [f32; 2],
    half_size: [f32; 2],
    viewport_size: [f32; 2],
    corner_radius: f32,
    debug_view: ShaderDebugView,
    arrow_side: PopoverArrowSide,
    arrow_offset_px: f32,
    dpi_scale: f32,
) -> LiquidGlassUniforms {
    let s = dpi_scale.max(0.5);
    LiquidGlassUniforms {
        rect_center,
        half_size,
        viewport_size,
        corner_radius,
        squircle_n: optical.squircle_n.clamp(2.0, 5.0),
        bezel_width_px: (optical.bezel_width_px * s).clamp(2.0, 72.0),
        glass_thickness_px: (optical.glass_thickness_px * s).clamp(0.0, 96.0),
        ior: optical.ior.clamp(1.0, 2.2),
        dispersion: optical.dispersion.clamp(0.0, 0.25),
        lip_mix: optical.lip_mix.clamp(0.0, 1.2),
        frost_mix: optical.frost_mix.clamp(0.0, 1.0),
        tint_alpha: optical.tint_alpha.clamp(0.0, 1.0),
        light_angle_rad: optical.light_angle_deg * (PI / 180.0),
        specular_opacity: optical.specular_opacity.clamp(0.0, 1.0),
        specular_falloff: optical.specular_falloff.clamp(1.5, 12.0),
        specular_saturation: optical.specular_saturation.clamp(1.0, 8.0),
        opposite_rim_gain: optical.opposite_rim_gain.clamp(0.0, 1.0),
        profile_mode: optical.profile as u32,
        debug_view: debug_view as u32,
        arrow_packed_side: arrow_side as u32,
        arrow_offset_px,
    }
}

/// Dual-track resolver used by business components and laboratory previews alike.
#[inline]
pub fn resolve_component_tuning(
    kind: LabSpecimenKind,
    size: ControlSize,
    lab_override: Option<&ComponentTuningSpec>,
) -> ComponentTuningSpec {
    ComponentTuningSpec::official_preset(kind, size).with_lab_override(lab_override)
}

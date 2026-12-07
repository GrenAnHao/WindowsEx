//! Independent 2-Pass offscreen `wgpu` optical pipeline (`Pass 1A` sharp backdrop + base track ->
//! `Pass 1B` separable GPU Gaussian blur -> `Pass 2` 3D Snell Liquid Glass composite + 5 shader
//! debug views -> `Pass 3` true `wgpu::FilterMode::Nearest` 4x Texel Loupe) housed cleanly in
//! `crates/shell-ui` with ZERO modifications to `vendor/rune`.

use rune::Pixels;

use super::spec::{
    LabBackdropKind, LabSpecimenKind, OpticalTuning, PopoverArrowAlign, PopoverArrowSide,
    ShaderDebugView,
};

#[path = "pipeline_stages/backdrop.rs"]
mod backdrop;
#[path = "pipeline_stages/geometry.rs"]
mod geometry;
#[path = "pipeline_stages/gpu_targets.rs"]
mod gpu_targets;
#[path = "pipeline_stages/render.rs"]
mod render;

/// Logical DIP size of the 1x interactive stage (`360×360 DIP`, rendered at `1x` = `360×360 px`
/// or `2x` = `720×720 px` for retina crispness; loupe samples `90×90 px` at true 4x = `360×360 px`).
pub const LAB_STAGE_DIP: u32 = 360;
/// Logical & physical texel resolution of the 4x Nearest Texel Loupe (`360×360 px` showing `90×90 px`).
pub const LAB_LOUPE_PX: u32 = 360;
/// Native source crop width/height sampled by `wgpu::FilterMode::Nearest` into `LAB_LOUPE_PX` (`4.0×`).
pub const LAB_LOUPE_CROP_PX: u32 = 90;

pub(super) const LAB_SHADER_WGSL: &str = include_str!("shaders.wgsl");

/// Parameters describing one frame of the 2-pass offscreen lab renderer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LabRenderRequest {
    pub specimen: LabSpecimenKind,
    pub backdrop: LabBackdropKind,
    pub optical: OpticalTuning,
    pub debug_view: ShaderDebugView,
    pub dark_mode: bool,
    pub reduce_transparency: bool,
    /// Continuous position `t` (Switch/Slider `[0..1]`, CenterSlider `[-1..1]`, Segmented `[0..2]`).
    pub position: f32,
    /// Continuous active lens presence `[0..1]` (locked or driven by `active_spring`).
    pub active_presence: f32,
    /// Dynamic lens expansion multiplier from `PhysicsTuning::lens_expand_scale` (default `1.55`).
    pub lens_expand_scale: f32,
    /// Horizontal velocity stretch factor `[1.0..1.16]`.
    pub velocity_stretch_x: f32,
    /// `FreeLens` center offset `(dx, dy)` in DIP relative to stage center.
    pub free_lens_offset_dip: [f32; 2],
    /// 2D area-preserving jelly deformation `[sx, sy, shear, glare_tilt_rad]`.
    pub jelly_deform: [f32; 4],
    /// Optional companion anchor orb `[cx_dip, cy_dip, radius_dip, merge_k_dip]` for `smin_quad`
    /// liquid bridge merging in `FreeLens`.
    pub merge_orb_dip: Option<[f32; 4]>,
    /// Optional explicit pointer hotspot in stage DIPs for the 4x Loupe (`None` = track lens center).
    pub loupe_focus_dip: Option<[f32; 2]>,
    pub popover_side: PopoverArrowSide,
    pub popover_align: PopoverArrowAlign,
    /// Physical supersample scale (`1` = `360×360` px, `2` = `720×720` px).
    pub scale: u32,
}

impl Default for LabRenderRequest {
    fn default() -> Self {
        Self {
            specimen: LabSpecimenKind::Switch,
            backdrop: LabBackdropKind::DiagonalStripesRuler,
            optical: OpticalTuning::default(),
            debug_view: ShaderDebugView::FinalComposite,
            dark_mode: true,
            reduce_transparency: false,
            position: 1.0,
            active_presence: 1.0,
            lens_expand_scale: 1.55,
            velocity_stretch_x: 1.0,
            free_lens_offset_dip: [0.0, 0.0],
            jelly_deform: [1.0, 1.0, 0.0, 0.0],
            merge_orb_dip: None,
            loupe_focus_dip: None,
            popover_side: PopoverArrowSide::Top,
            popover_align: PopoverArrowAlign::Start,
            scale: 1,
        }
    }
}

/// Complete output of one 2-pass GPU render + 4x Nearest Texel Loupe pass.
#[derive(Clone)]
pub struct LabRenderOutput {
    pub stage_w: u32,
    pub stage_h: u32,
    pub loupe_w: u32,
    pub loupe_h: u32,
    pub stage_rgba: Vec<u8>,
    pub loupe_rgba: Vec<u8>,
    pub stage_pixels: Pixels,
    pub loupe_pixels: Pixels,
    pub crosshair_rgb: [u8; 3],
    pub crosshair_uv_shift_px: [f32; 2],
    pub lens_center_dip: [f32; 2],
}

/// Resolved Pass-1 / Pass-2 geometry in stage DIPs for a specimen.
#[derive(Clone, Copy, Debug)]
pub struct SpecimenGeometryDip {
    pub lens_center: [f32; 2],
    pub lens_half: [f32; 2],
    pub corner_radius: f32,
    /// Optional resting opaque white knob `(cx, cy, hw, hh)` when `active_presence < 1.0`.
    pub rest_knob: Option<[f32; 4]>,
    pub arrow_side: PopoverArrowSide,
    pub arrow_offset_dip: f32,
}

mod palette {
    use macos_kit::tokens::colors::srgb_rgba;
    use rune::Color;

    #[inline]
    pub(super) fn typo_bg(dark: bool) -> Color {
        if dark {
            srgb_rgba(20, 22, 30, 1.0)
        } else {
            srgb_rgba(248, 247, 244, 1.0)
        }
    }

    #[inline]
    pub(super) fn typo_fg_primary(dark: bool) -> Color {
        if dark {
            srgb_rgba(244, 246, 252, 0.94)
        } else {
            srgb_rgba(22, 24, 32, 0.92)
        }
    }

    #[inline]
    pub(super) fn typo_fg_secondary(dark: bool) -> Color {
        if dark {
            srgb_rgba(164, 186, 226, 0.85)
        } else {
            srgb_rgba(44, 62, 102, 0.82)
        }
    }

    #[inline]
    pub(super) fn typo_accent(dark: bool) -> Color {
        if dark {
            srgb_rgba(42, 168, 255, 1.0)
        } else {
            srgb_rgba(0, 118, 245, 1.0)
        }
    }

    #[inline]
    pub(super) fn typo_trough_bg(dark: bool) -> Color {
        if dark {
            srgb_rgba(255, 255, 255, 0.10)
        } else {
            srgb_rgba(0, 0, 0, 0.07)
        }
    }

    #[inline]
    pub(super) fn typo_divider(dark: bool) -> Color {
        if dark {
            srgb_rgba(255, 255, 255, 0.18)
        } else {
            srgb_rgba(0, 0, 0, 0.16)
        }
    }
}

pub use backdrop::build_pass1_backdrop_rgba;
pub use geometry::resolve_specimen_geometry;
pub use render::{
    invalidate_optical_backdrop_caches, measure_air_identity_gpu_mae, release_lab_gpu_resources,
    render_lab_stage_and_loupe, render_pure_backdrop_pixels,
};

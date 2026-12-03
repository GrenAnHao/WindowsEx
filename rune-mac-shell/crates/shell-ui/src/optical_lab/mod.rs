//! macOS 27 Optical & Physics Laboratory (`crates/shell-ui::optical_lab`).
//!
//! Houses the dual-track [`ComponentTuningSpec`] architecture, exact shared CPU/WGSL 5-profile
//! analytic heightfield & 3D Snell refraction equations, momentum-inheriting [`OpticalSpring1D`]
//! with `120Hz` [`DualSpringOscilloscope`], and the independent 2-Pass offscreen `wgpu` pipeline
//! with a true `wgpu::FilterMode::Nearest` `4x` Texel Loupe.

pub mod math;
pub mod physics;
pub mod pipeline;
pub mod spec;

pub use math::{
    CrossSectionRay, CrossSectionTrace, RayConvergence, cauchy_rgb_iors, eval_cauchy_shifts_px,
    eval_normal_3d, eval_snell_shift_px, eval_surface_profile, popover_safe_arrow_offset,
    refract_3d, smootherstep_with_deriv, trace_cross_section_17_rays,
};
pub use physics::{
    AutoFlickSequence, AutoJellyTossSequence, DualSpringOscilloscope,
    FREE_LENS_ANCHOR_ORB_CENTER_DIP, FREE_LENS_ANCHOR_ORB_RADIUS_DIP, FREE_LENS_ROAM_LIMIT_DIP,
    FreeLensJelly2D, OSCILLOSCOPE_CAPACITY, OSCILLOSCOPE_HZ, OSCILLOSCOPE_WINDOW_SECS,
    OpticalSpring1D, OscilloscopeSample, REDUCE_MOTION_SNAP_SECS, SPRING_SETTLE_POS_EPS,
    SPRING_SETTLE_VEL_EPS, rubber_band_asymptotic,
};
pub use pipeline::{
    LAB_LOUPE_CROP_PX, LAB_LOUPE_PX, LAB_STAGE_DIP, LabRenderOutput, LabRenderRequest,
    SpecimenGeometryDip, build_pass1_backdrop_rgba, invalidate_optical_backdrop_caches,
    measure_air_identity_gpu_mae, release_lab_gpu_resources, render_lab_stage_and_loupe,
    render_pure_backdrop_pixels, resolve_specimen_geometry,
};
pub use spec::{
    ComponentTuningSpec, LabBackdropKind, LabParamId, LabSpecimenKind, LiquidGlassUniforms,
    OpticalTuning, PhysicsTuning, PopoverArrowAlign, PopoverArrowSide, ShaderDebugView,
    SurfaceProfile, optical_to_uniforms, resolve_component_tuning,
};

#[cfg(test)]
mod tests;

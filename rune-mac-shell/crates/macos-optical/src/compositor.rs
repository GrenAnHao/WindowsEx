//! Per-device shared optical pipeline caches, `OpticalCompositor` implementing
//! [`rune::compose::Compositor`], and startup GPU prewarming.

mod descriptors;
mod device_cache;
mod optical_compositor;
mod pass;
mod pass_draw;
mod pass_prepare;
mod program_cache;

pub(crate) use device_cache::shared_cache_for_offscreen;
#[cfg(test)]
pub(crate) use device_cache::shared_cache_for_compositor;
pub use device_cache::{
    OpticalShaderStage, compile_wgsl_stage_now, compile_wgsl_stages_now, evict_device_cache,
    prewarm_optical_pipelines,
};
pub use optical_compositor::OpticalCompositor;
pub(crate) use pass::OpticalPass;

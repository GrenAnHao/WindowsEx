//! Standalone macOS 27 optical materials crate (`LiquidGlass`, `ProgressiveBlur`,
//! `VibrantBlend`, `ConicWheel`) layered purely atop Rune's public `Compositor`, `El::effect`,
//! and `Renderer::draw_with_backdrop` APIs.

#![allow(clippy::too_many_arguments)]

mod compositor;
mod dxbc;
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
mod dxbc_hash;
mod offscreen;
mod pyramid;
mod spec;

pub use compositor::{
    OpticalCompositor, OpticalShaderStage, compile_wgsl_stage_now, compile_wgsl_stages_now,
    evict_device_cache, prewarm_optical_pipelines,
};
pub use dxbc::precompiled_misses;
pub use offscreen::render_runtime_to_offscreen;
pub use spec::{
    CartoucheSpec, ConicWheelSpec, ConicWheelUniform, FigmaBlendMode, InnerShadowSpec,
    LiquidGlassSpec, LiquidGlassUniform, MARK_CONIC_WHEEL, MARK_LIQUID_GLASS,
    MARK_PROGRESSIVE_BLUR, MARK_VIBRANT_BLEND, MacosOpticalElExt, PhysicalOpticalParams,
    ProgressiveBlurMode, ProgressiveBlurSpec, ProgressiveBlurUniform, is_optical_effect_mark,
};

#[cfg(test)]
mod tests;

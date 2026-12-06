//! Standalone macOS 27 optical materials crate (`LiquidGlass`, `ProgressiveBlur`,
//! `VibrantBlend`, `ConicWheel`) layered purely atop Rune's public `Compositor`, `El::effect`,
//! and `Renderer::draw_with_backdrop` APIs.

#![allow(clippy::too_many_arguments)]
#![cfg_attr(not(test), warn(clippy::too_many_lines))]

mod compositor;
mod dxbc;
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
mod dxbc_hash;
pub mod mip_icon;
mod offscreen;
mod pyramid;
mod spec;

pub use compositor::{
    OpticalCompositor, OpticalShaderStage, compile_wgsl_stage_now, compile_wgsl_stages_now,
    evict_device_cache, prewarm_optical_pipelines,
};
pub use dxbc::precompiled_misses;
pub use mip_icon::{
    MipLevel, MipmapIconHandle, MipmapIconPayload, build_linear_premul_mipmaps, linear_to_srgb,
    srgb_to_linear,
};
pub use offscreen::render_runtime_to_offscreen;
pub use spec::{
    AnalyticDotSpec, AnalyticDotUniform, CartoucheSpec, ConicWheelSpec, ConicWheelUniform,
    FigmaBlendMode, InnerShadowSpec, LiquidGlassSpec, LiquidGlassUniform, MARK_ANALYTIC_DOT,
    MARK_CONIC_WHEEL, MARK_LIQUID_GLASS, MARK_PROGRESSIVE_BLUR, MARK_SQUIRCLE_ICON,
    MARK_VIBRANT_BLEND, MacosOpticalElExt, PhysicalOpticalParams, ProgressiveBlurMode,
    ProgressiveBlurSpec, ProgressiveBlurUniform, SquircleIconSpec, SquircleIconUniform,
    eval_conjoined_tooltip_sdf, is_optical_effect_mark,
};

#[cfg(test)]
mod tests;

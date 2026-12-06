//! Public macOS 27 optical specifications, GPU uniforms, spec interning pool,
//! and [`MacosOpticalElExt`] builder methods layered on Rune's `El::effect`.

mod el_ext;
mod hash_eq;
mod liquid_glass;
mod pool;
mod primitives;
mod progressive_blur;
mod shaders;
mod uniforms;

#[cfg(test)]
pub(crate) use el_ext::encode_icon_generation_f32;
pub use el_ext::MacosOpticalElExt;
pub use liquid_glass::{
    CartoucheSpec, FigmaBlendMode, InnerShadowSpec, LiquidGlassSpec, PhysicalOpticalParams,
    eval_conjoined_tooltip_sdf,
};
pub(crate) use pool::{
    lookup_analytic_dot, lookup_conic_wheel, lookup_liquid_glass, lookup_progressive_blur,
    lookup_squircle_icon,
};
pub use primitives::{AnalyticDotSpec, ConicWheelSpec, SquircleIconSpec};
pub use progressive_blur::{ProgressiveBlurMode, ProgressiveBlurSpec};
pub use shaders::{
    MARK_ANALYTIC_DOT, MARK_CONIC_WHEEL, MARK_LIQUID_GLASS, MARK_PROGRESSIVE_BLUR,
    MARK_SQUIRCLE_ICON, MARK_VIBRANT_BLEND, is_optical_effect_mark,
};
pub(crate) use shaders::{
    BACKDROP_BLUR_WGSL, analytic_dot_wgsl, conic_wheel_wgsl, liquid_glass_wgsl,
    progressive_blur_wgsl, squircle_icon_wgsl,
};
pub(crate) use uniforms::SlotFrameUniform;
pub use uniforms::{
    AnalyticDotUniform, ConicWheelUniform, LiquidGlassUniform, ProgressiveBlurUniform,
    SquircleIconUniform,
};

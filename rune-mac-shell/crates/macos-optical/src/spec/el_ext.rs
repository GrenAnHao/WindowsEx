use super::liquid_glass::{FigmaBlendMode, LiquidGlassSpec};
use super::pool::{
    intern_analytic_dot, intern_conic_wheel, intern_liquid_glass, intern_progressive_blur,
    intern_squircle_icon,
};
use super::primitives::{AnalyticDotSpec, ConicWheelSpec, SquircleIconSpec};
use super::progressive_blur::{ProgressiveBlurMode, ProgressiveBlurSpec};
use super::shaders::{
    MARK_ANALYTIC_DOT, MARK_CONIC_WHEEL, MARK_LIQUID_GLASS, MARK_SQUIRCLE_ICON,
};

/// Extension methods attaching macOS 27 optical shaders onto [`rune::El`] via Rune's public
/// `El::effect` API.
pub trait MacosOpticalElExt: Sized {
    /// Backs this element with the macOS 27 Liquid Glass shader (`liquid_glass.wgsl`).
    fn liquid_glass(self, spec: LiquidGlassSpec) -> Self;

    /// Backs this element with progressive blur (`Scroll Edge Soft`), dual-blur sidebar
    /// (`Sidebars/BG`), or vibrant blend (`progressive_blur.wgsl`).
    fn progressive_blur(self, spec: ProgressiveBlurSpec) -> Self;

    /// Backs this element with a crisp rounded-rect W3C/Figma sRGB backdrop blend
    /// (`MARK_VIBRANT_BLEND`), converting linear [`rune::Color`] to straight sRGB.
    fn vibrant_blend(self, color: rune::Color, blend: FigmaBlendMode) -> Self;

    /// Renders a 360° angular rainbow color wheel (`conic_wheel.wgsl`, `Color Picker - Wheel`).
    fn conic_wheel(self, spec: ConicWheelSpec) -> Self;

    /// Renders a linear-light premultiplied mipmapped icon clipped analytically to an `n = 4.0`
    /// superellipse with a `0.8 px` inner specular highlight (`squircle_icon.wgsl`).
    fn squircle_icon(self, spec: SquircleIconSpec) -> Self;

    /// Renders an analytic radial SDF indicator dot (`analytic_dot.wgsl`).
    fn analytic_dot(self, spec: AnalyticDotSpec) -> Self;
}

#[inline]
pub(crate) fn encode_icon_generation_f32(generation: u64) -> (f32, f32) {
    let lo = f32::from_bits(((generation as u32) & 0x00FF_FFFF) | 0x3F80_0000);
    let hi = f32::from_bits((((generation >> 24) as u32) & 0x00FF_FFFF) | 0x3F80_0000);
    (lo, hi)
}

impl MacosOpticalElExt for rune::El {
    fn liquid_glass(mut self, spec: LiquidGlassSpec) -> Self {
        if spec.corner_smoothing > 0.001 {
            self = self.continuous_corners();
        }
        let handle = intern_liquid_glass(spec);
        // Always set `effect_backdrop(true)` so Rune emits the slot before fill/border/shadows
        // and punches the outer-shadow interior hole even under `reduce_transparency`.
        self.effect(MARK_LIQUID_GLASS)
            .effect_backdrop(true)
            .effect_applies_opacity(true)
            .effect_bleed(spec.bleed_pt())
            .effect_data([f32::from_bits(handle), 0.0, 0.0, 0.0])
    }

    fn progressive_blur(self, spec: ProgressiveBlurSpec) -> Self {
        let handle = intern_progressive_blur(spec);
        self.effect(spec.mark())
            .effect_backdrop(true)
            .effect_applies_opacity(true)
            .effect_data([f32::from_bits(handle), 0.0, 0.0, 0.0])
    }

    fn vibrant_blend(self, color: rune::Color, blend: FigmaBlendMode) -> Self {
        let srgb = [
            rune::color::srgb_encode(color.r),
            rune::color::srgb_encode(color.g),
            rune::color::srgb_encode(color.b),
            color.a.clamp(0.0, 1.0),
        ];
        <Self as MacosOpticalElExt>::progressive_blur(
            self,
            ProgressiveBlurSpec {
                mode: ProgressiveBlurMode::VibrantBlend { color: srgb, blend },
                ..ProgressiveBlurSpec::default()
            },
        )
    }

    fn conic_wheel(self, spec: ConicWheelSpec) -> Self {
        let handle = intern_conic_wheel(spec);
        self.effect(MARK_CONIC_WHEEL)
            .effect_backdrop(false)
            .effect_applies_opacity(true)
            .effect_data([f32::from_bits(handle), 0.0, 0.0, 0.0])
    }

    fn squircle_icon(self, spec: SquircleIconSpec) -> Self {
        let icon_gen = spec.icon.generation();
        let (gen_lo, gen_hi) = encode_icon_generation_f32(icon_gen);
        let handle = intern_squircle_icon(spec);
        self.effect(MARK_SQUIRCLE_ICON)
            .effect_backdrop(false)
            .effect_applies_opacity(true)
            .effect_bleed(2.0)
            .effect_data([f32::from_bits(handle), gen_lo, gen_hi, 0.0])
    }

    fn analytic_dot(self, spec: AnalyticDotSpec) -> Self {
        let handle = intern_analytic_dot(spec);
        self.effect(MARK_ANALYTIC_DOT)
            .effect_backdrop(false)
            .effect_applies_opacity(true)
            .effect_bleed(2.0)
            .effect_data([f32::from_bits(handle), 0.0, 0.0, 0.0])
    }
}

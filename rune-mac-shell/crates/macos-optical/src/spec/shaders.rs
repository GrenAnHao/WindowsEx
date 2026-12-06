/// Reserved `El::effect` mark for [`super::MacosOpticalElExt::liquid_glass`].
pub const MARK_LIQUID_GLASS: u32 = 0xFF27_0001;
/// Reserved `El::effect` mark for [`super::MacosOpticalElExt::progressive_blur`].
pub const MARK_PROGRESSIVE_BLUR: u32 = 0xFF27_0002;
/// Reserved `El::effect` mark for [`super::MacosOpticalElExt::vibrant_blend`] and
/// [`super::ProgressiveBlurMode::VibrantBlend`].
pub const MARK_VIBRANT_BLEND: u32 = 0xFF27_0003;
/// Reserved `El::effect` mark for [`super::MacosOpticalElExt::conic_wheel`].
pub const MARK_CONIC_WHEEL: u32 = 0xFF27_0004;
/// Reserved `El::effect` mark for [`super::MacosOpticalElExt::squircle_icon`].
pub const MARK_SQUIRCLE_ICON: u32 = 0xFF27_0005;
/// Reserved `El::effect` mark for [`super::MacosOpticalElExt::analytic_dot`].
pub const MARK_ANALYTIC_DOT: u32 = 0xFF27_0006;

const CLIP_WGSL: &str = include_str!("../../shaders/clip.wgsl");
pub(crate) const BACKDROP_BLUR_WGSL: &str = include_str!("../../shaders/backdrop_blur.wgsl");

/// Returns `true` when `mark` is one of this crate's reserved macOS 27 effect marks.
#[inline]
pub const fn is_optical_effect_mark(mark: u32) -> bool {
    mark >= MARK_LIQUID_GLASS && mark <= MARK_ANALYTIC_DOT
}

#[inline]
pub(crate) fn liquid_glass_wgsl() -> String {
    format!("{CLIP_WGSL}\n{}", include_str!("../../shaders/liquid_glass.wgsl"))
}

#[inline]
pub(crate) fn progressive_blur_wgsl() -> String {
    format!(
        "{CLIP_WGSL}\n{}",
        include_str!("../../shaders/progressive_blur.wgsl")
    )
}

#[inline]
pub(crate) fn conic_wheel_wgsl() -> String {
    format!("{CLIP_WGSL}\n{}", include_str!("../../shaders/conic_wheel.wgsl"))
}

#[inline]
pub(crate) fn squircle_icon_wgsl() -> String {
    format!("{CLIP_WGSL}\n{}", include_str!("../../shaders/squircle_icon.wgsl"))
}

#[inline]
pub(crate) fn analytic_dot_wgsl() -> String {
    format!("{CLIP_WGSL}\n{}", include_str!("../../shaders/analytic_dot.wgsl"))
}

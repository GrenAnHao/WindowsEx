use std::mem::{offset_of, size_of};

use bytemuck::{Pod, Zeroable};

/// Standalone `liquid_glass.wgsl` fragment uniform block (320 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct LiquidGlassUniform {
    pub rect_px: [f32; 4],
    pub radii_px: [f32; 4],
    pub shape_params: [f32; 4],
    pub optics: [f32; 4],
    pub light_shadow: [f32; 4],
    pub pyramid_place: [f32; 4],
    pub viewport_flags: [f32; 4],
    pub base_fill0_rgba: [f32; 4],
    pub base_fill1_rgba: [f32; 4],
    pub base_fill2_rgba: [f32; 4],
    pub blend_modes: [u32; 4],
    pub inner0_geom: [f32; 4],
    pub inner0_rgba: [f32; 4],
    pub inner1_geom: [f32; 4],
    pub inner1_rgba: [f32; 4],
    pub stroke_cartouche: [f32; 4],
    pub phys_geom: [f32; 4],
    pub phys_surf: [f32; 4],
    pub phys_spec: [f32; 4],
    pub phys_meta: [f32; 4],
}

const _: () = {
    assert!(size_of::<LiquidGlassUniform>() == 320);
    assert!(offset_of!(LiquidGlassUniform, rect_px) == 0);
    assert!(offset_of!(LiquidGlassUniform, radii_px) == 16);
    assert!(offset_of!(LiquidGlassUniform, shape_params) == 32);
    assert!(offset_of!(LiquidGlassUniform, optics) == 48);
    assert!(offset_of!(LiquidGlassUniform, light_shadow) == 64);
    assert!(offset_of!(LiquidGlassUniform, pyramid_place) == 80);
    assert!(offset_of!(LiquidGlassUniform, viewport_flags) == 96);
    assert!(offset_of!(LiquidGlassUniform, base_fill0_rgba) == 112);
    assert!(offset_of!(LiquidGlassUniform, base_fill1_rgba) == 128);
    assert!(offset_of!(LiquidGlassUniform, base_fill2_rgba) == 144);
    assert!(offset_of!(LiquidGlassUniform, blend_modes) == 160);
    assert!(offset_of!(LiquidGlassUniform, inner0_geom) == 176);
    assert!(offset_of!(LiquidGlassUniform, inner0_rgba) == 192);
    assert!(offset_of!(LiquidGlassUniform, inner1_geom) == 208);
    assert!(offset_of!(LiquidGlassUniform, inner1_rgba) == 224);
    assert!(offset_of!(LiquidGlassUniform, stroke_cartouche) == 240);
    assert!(offset_of!(LiquidGlassUniform, phys_geom) == 256);
    assert!(offset_of!(LiquidGlassUniform, phys_surf) == 272);
    assert!(offset_of!(LiquidGlassUniform, phys_spec) == 288);
    assert!(offset_of!(LiquidGlassUniform, phys_meta) == 304);
};

/// `progressive_blur.wgsl` uniform block (64 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct ProgressiveBlurUniform {
    pub axis_px: [f32; 4],
    pub blur_range: [f32; 4],
    pub dims: [f32; 4],
    pub tint_flags: [f32; 4],
}

const _: () = {
    assert!(size_of::<ProgressiveBlurUniform>() == 64);
    assert!(offset_of!(ProgressiveBlurUniform, axis_px) == 0);
    assert!(offset_of!(ProgressiveBlurUniform, blur_range) == 16);
    assert!(offset_of!(ProgressiveBlurUniform, dims) == 32);
    assert!(offset_of!(ProgressiveBlurUniform, tint_flags) == 48);
};

/// `conic_wheel.wgsl` uniform block (32 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct ConicWheelUniform {
    pub params: [f32; 4],
    pub style: [f32; 4],
}

const _: () = {
    assert!(size_of::<ConicWheelUniform>() == 32);
    assert!(size_of::<ConicWheelUniform>().is_multiple_of(16));
    assert!(offset_of!(ConicWheelUniform, params) == 0);
    assert!(offset_of!(ConicWheelUniform, style) == 16);
};

/// `squircle_icon.wgsl` uniform block (32 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct SquircleIconUniform {
    pub params: [f32; 4],
    pub style: [f32; 4],
}

const _: () = {
    assert!(size_of::<SquircleIconUniform>() == 32);
    assert!(size_of::<SquircleIconUniform>().is_multiple_of(16));
    assert!(offset_of!(SquircleIconUniform, params) == 0);
    assert!(offset_of!(SquircleIconUniform, style) == 16);
};

/// `analytic_dot.wgsl` uniform block (32 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct AnalyticDotUniform {
    pub rgba: [f32; 4],
    pub style: [f32; 4],
}

const _: () = {
    assert!(size_of::<AnalyticDotUniform>() == 32);
    assert!(size_of::<AnalyticDotUniform>().is_multiple_of(16));
    assert!(offset_of!(AnalyticDotUniform, rgba) == 0);
    assert!(offset_of!(AnalyticDotUniform, style) == 16);
};

/// Per-slot projection/rect/radii/clip/fade/presence/data uniform replacing Rune's group-0
/// globals and vertex instance attributes (112 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(crate) struct SlotFrameUniform {
    pub projection: [f32; 4],
    pub rect: [f32; 4],
    pub radii: [f32; 4],
    pub clip: [f32; 4],
    pub fade: [u32; 4],
    pub param0: [f32; 4],
    pub data: [f32; 4],
}

const _: () = {
    assert!(size_of::<SlotFrameUniform>() == 112);
    assert!(offset_of!(SlotFrameUniform, projection) == 0);
    assert!(offset_of!(SlotFrameUniform, rect) == 16);
    assert!(offset_of!(SlotFrameUniform, radii) == 32);
    assert!(offset_of!(SlotFrameUniform, clip) == 48);
    assert!(offset_of!(SlotFrameUniform, fade) == 64);
    assert!(offset_of!(SlotFrameUniform, param0) == 80);
    assert!(offset_of!(SlotFrameUniform, data) == 96);
};

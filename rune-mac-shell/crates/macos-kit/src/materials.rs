//! macOS 27 Liquid Glass GPU compositor bridge (`El::liquid_glass`), Progressive Blur
//! (`Scroll Edge Soft` & `Sidebars/BG`), `VibrantBlend`, 10-tier `Materials` (zero-border rule &
//! dual-layer `Ultrathick`), Bento inner cards, multi-tier optical elevation shadows, soft-clip
//! shadow wrappers, `_Control BG`, Scroll Edge Hard, and zero-gap / toolbar Focus Rings.
//!
//! Strictly follows `docs/APPLE_LIQUID_GLASS_SPEC.md` and `docs/macos27-audit/WGSL_LIQUID_GLASS_SPEC.md`:
//! - Drives Rune's native WGSL Liquid Glass (`liquid_glass.wgsl`) and Progressive Blur
//!   (`progressive_blur.wgsl`) pipelines without mutating any BLAKE3-locked shader.
//! - Never places `.clip_rounded(...)` on an `El` that carries outer elevation shadows.
//! - Honors `GlassBackdropMode::InWindowBlur` vs `ExternalHostBackdrop`.
//! - Honors `reduce_transparency` (`>= 0.95` opaque matte, 0 GPU blur/refraction passes) and
//!   `high_contrast` (`IC` accent/border contrast boost).

mod blend_bridge;
mod density;
mod elevation;
mod focus_ring;
mod glass_apply;
mod glass_spec;
mod surface_effects;

#[cfg(test)]
use macos_optical::CartoucheSpec;
#[cfg(test)]
use rune::{El, el};
#[cfg(test)]
use crate::optical::OpticalComponentKind;
#[cfg(test)]
use crate::theme::{ControlState, GlassBackdropMode, MacTheme};
#[cfg(test)]
use crate::tokens::colors::{ControlBgRole, FigmaBlendMode, srgb_rgba};
#[cfg(test)]
use crate::tokens::glass::{
    DOCK_GLASS_PRESET, FloatingElevation, GlassTier, MaterialThickness, OpticalDensityTier,
};

#[cfg(test)]
mod tests;

pub use blend_bridge::{from_rune_blend, to_rune_blend};
pub use density::{
    apply_density_glass, apply_input_glass_surface, apply_popover_density_glass,
    liquid_glass_spec_for_density_tier, liquid_glass_spec_for_input,
};
pub use elevation::{
    ShadowElevation, apply_elevation_shadow, apply_elevation_shadow_level, apply_hud_shadow,
    apply_subtle_shadow, shadow_wrapper, shadow_wrapper_default, shadow_wrapper_for_elevation,
    shadow_wrapper_window,
};
pub use focus_ring::{
    FOCUS_BORDER_ALPHA, FOCUS_BORDER_BLUE_RGB, FOCUS_BORDER_WIDTH_DIP, FOCUS_RING_HALO_DARK_RGBA,
    FOCUS_RING_HALO_LIGHT_RGBA, FOCUS_RING_OFFSET_DIP, FOCUS_RING_OUTER_SPREAD_DIP,
    apply_focus_ring, apply_focus_ring_state, apply_input_focus_ring,
    apply_single_layer_focus_ring, apply_toolbar_focus_ring, focus_border_color,
    focus_ring_halo_color, focus_ring_outer_radius_dip,
};
pub use glass_apply::{
    apply_liquid_glass, apply_liquid_glass_dock, apply_liquid_glass_for_component,
    apply_liquid_glass_with_spec, apply_magnify_lens, apply_magnify_lens_for_component,
    apply_magnify_lens_profile, apply_popover_unified_glass,
};
pub use glass_spec::{
    liquid_glass_gradient, liquid_glass_spec_for_preset, liquid_glass_spec_for_tier,
    physical_params_for_component,
};
pub use surface_effects::{
    apply_bento_card, apply_control_bg, apply_material, apply_material_with_radius,
    apply_scroll_edge_hard, apply_scroll_edge_soft, apply_sidebar_material,
    apply_sidebar_material_state, apply_vibrant_blend, material_fill,
};

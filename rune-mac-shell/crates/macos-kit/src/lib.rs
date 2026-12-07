//! Apple macOS 27 (Liquid Glass) native Rune design system and modular component library.
//!
//! Zero Win32 dependencies and `#![forbid(unsafe_code)]`, supporting all 5 `ControlSize` tiers,
//! Light/Dark polarity, Increased Contrast (`IC`), all 13 Apple accents, `ContentArea` vs
//! `OverGlass` contexts, `Reduce Transparency`, `Reduce Motion`, and bilingual `En / Zh` UI.

#![forbid(unsafe_code)]
#![cfg_attr(not(test), warn(clippy::too_many_lines))]

pub mod chrome;
pub mod containers;
pub mod controls;
pub mod icons;
pub mod interaction;
pub mod materials;
pub mod motion;
pub mod optical;
pub mod overlay_host;
pub mod overlays;
pub mod theme;
pub mod tokens;

pub use containers::{MacSplitView, SplitViewPreset};
pub use icons::{MacIcon, PointerKind};
pub use interaction::{
    DRAG_SLOP_PX, HOLD_INITIAL_DELAY_MS, HOLD_REPEAT_INTERVAL_MS, HOLD_TURBO_INTERVAL_MS,
    HOLD_TURBO_THRESHOLD_MS, HoldRepeater, PointerEndOutcome, PointerPhase, PointerSession,
    RUBBER_BAND_CONTROL_COEFF, RUBBER_BAND_CONTROL_LIMIT, RUBBER_BAND_SCROLL_COEFF, Spring1D,
    Spring2D, SpringPreset, TransientGlassDriver, TransientGlassSample, VELOCITY_WINDOW_MS,
    VelocityTracker, rubber_band, rubber_band_signed,
};
pub use materials::{
    ShadowElevation, apply_bento_card, apply_control_bg, apply_elevation_shadow,
    apply_elevation_shadow_level, apply_focus_ring, apply_focus_ring_state, apply_hud_shadow,
    apply_liquid_glass, apply_liquid_glass_dock, apply_liquid_glass_for_component,
    apply_liquid_glass_with_spec, apply_magnify_lens, apply_magnify_lens_for_component,
    apply_magnify_lens_profile, apply_material, apply_material_with_radius, apply_scroll_edge_hard,
    apply_scroll_edge_soft, apply_sidebar_material, apply_sidebar_material_state,
    apply_subtle_shadow, apply_toolbar_focus_ring, apply_vibrant_blend, from_rune_blend,
    liquid_glass_gradient, liquid_glass_spec_for_preset, liquid_glass_spec_for_tier,
    material_fill, physical_params_for_component, shadow_wrapper, shadow_wrapper_default,
    shadow_wrapper_for_elevation, shadow_wrapper_window, to_rune_blend,
};
pub use motion::{
    AnalyticSpring1D, MacMotion, MacMotionProfile, apply_glass_press_energize,
    container_leads_content_anim,
};
pub use optical::{
    ComponentTuningSpec, LabParamId, OpticalComponentKind, OpticalTuning, OpticalTuningHandle,
    PhysicsTuning, SurfaceProfile, area_preserving_jelly_scales, resolve_registered_tuning,
};
pub use overlay_host::{
    AnchorRect, AnchorRegistry, DualPlaneOverlayHost, FocusManager, MenuInstanceState,
    OverlayPlane, SUBMENU_HOVER_OPEN_DELAY_MS, SaveDialogInstanceState, SaveDialogPopupKind,
    WidgetId,
};
pub use theme::{
    ControlState, GlassBackdropMode, MacLanguage, MacTheme, SurfaceContext,
};
pub use tokens::{
    BlendFillLayer, BySize, CONCENTRIC_CORNER_SPECS, CONCENTRICITY_MAX_ERROR_DIP,
    ConcentricCornerSpec, ControlBgRole, ControlBgSpec, ControlSize, DOCK_GLASS_PRESET,
    ElevationShadowSpec, FigmaBlendMode, FloatingElevation, GlassBlendLayer, GlassInnerShadowSpec,
    GlassSpec, GlassTier, LIQUID_GLASS_PRESETS, LiquidGlassPreset, MacAccent, MacColorEntry,
    MacColorPalette, MacTextRole, MacTextStyleExt, MacTypography, MaterialThickness,
    OUTLINE_ALPHA_DARK, OUTLINE_ALPHA_LIGHT, POPOVER_SHADOW_MARGIN_DIP, SOFT_CLIP_BOTTOM,
    SOFT_CLIP_EDGE, SQUIRCLE_EXPONENT, ScrollEdgeStyle, ShadowLayerSpec, TextEmphasis,
    WINDOW_SHADOW_MARGIN_DIP, blend_srgb_over, lerp_color, material_light_ultra_thick_base,
    material_light_ultra_thick_layers, over_color, resolve_control_bg, srgb_rgba,
};

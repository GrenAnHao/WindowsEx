//! Apple macOS HIG-compliant `DockView`: floating continuous squircle glass pill,
//! zero-lag cosine-bell fisheye magnification with Rune analytic envelope spring, launch bounce,
//! flat running dots, macOS vertical divider + live Recycle Bin, Smart Auto-Hide slide, and
//! hovering `TooltipPill`.

use macos_kit::materials::liquid_glass_spec_for_tier;
use macos_kit::tokens::glass::DOCK_GLASS_PRESET;
use macos_kit::{GlassBackdropMode, GlassTier, MacTheme};
use macos_optical::{FigmaBlendMode, InnerShadowSpec, LiquidGlassSpec, MacosOpticalElExt, CartoucheSpec};
use rune::{Color, Cx, El, PointerEvent, Shadow, TextStyle, Transition, Tx, el, text};

use crate::colors::{
    GlassMaterialVariant, apply_dock_liquid_glass_rim_with_accessibility, apply_glass_surface,
    dock_divider_color,
};
use crate::motion::REDUCE_MOTION_MAX_FADE_MS;
#[cfg(test)]
use crate::state::DockItemState;
use crate::state::DockState;
#[cfg(test)]
use crate::tokens::POPOVER_SHADOW_MARGIN_DIP;
pub use crate::tokens::{
    DOCK_APPS_LAUNCHER_APP_ID, DOCK_ATTENTION_BOUNCE_CYCLE_SECS, DOCK_ATTENTION_BOUNCE_HOP_SECS,
    DOCK_ATTENTION_BOUNCE_HOPS, DOCK_ATTENTION_BOUNCE_PEAK_DIP, DOCK_AUTO_HIDE_OFFSET_Y_DIP,
    DOCK_BOTTOM_MARGIN_DIP, DOCK_CONFIG_MAX_ICON_SIZE_DIP, DOCK_CONFIG_MIN_ICON_SIZE_DIP,
    DOCK_CORNER_RADIUS_DIP, DOCK_DIVIDER_HEIGHT_DIP, DOCK_DIVIDER_SIDE_MARGIN_DIP,
    DOCK_DIVIDER_SLOT_SPAN_DIP, DOCK_DIVIDER_WIDTH_DIP, DOCK_DOT_GAP_DIP,
    DOCK_DOT_LIGHT_LUMA_HIGH, DOCK_DOT_LIGHT_LUMA_LOW, DOCK_DOT_SIZE_DIP, DOCK_DRAG_OUT_ALPHA,
    DOCK_DRAG_OUT_THRESHOLD_DIP, DOCK_DRAG_THRESHOLD_DIP,
    DOCK_FISHEYE_MAX_SCALE as DOCK_MAX_SCALE, DOCK_FISHEYE_RADIUS_DIP,
    DOCK_HOVER_HYSTERESIS_BOTTOM_DIP, DOCK_HOVER_HYSTERESIS_TOP_DIP, DOCK_HOVER_HYSTERESIS_X_DIP,
    DOCK_ICON_BASE_SIZE_DIP, DOCK_ICON_CORNER_RADIUS_DIP, DOCK_ICON_GAP_DIP,
    DOCK_MAX_MAGNIFY_SCALE, DOCK_MIN_ICON_SIZE_DIP, DOCK_MIN_MAGNIFY_SCALE,
    DOCK_MIN_WINDOW_HEIGHT_DIP, DOCK_PAD_BOTTOM_DIP, DOCK_PAD_TOP_DIP, DOCK_PAD_X_DIP,
    DOCK_PILL_HEIGHT_DIP, DOCK_SCREEN_EDGE_MARGIN_DIP, DOCK_SHADOW_MARGIN_DIP,
    DOCK_TOOLTIP_ARROW_CLEARANCE_DIP, DOCK_TOOLTIP_GAP_DIP, DOCK_TOOLTIP_HEIGHT_DIP,
    DOCK_TOOLTIP_MIN_WIDTH_DIP, DOCK_TOOLTIP_PAD_X_DIP, DOCK_TOOLTIP_RADIUS_DIP,
    DOCK_TOOLTIP_SIDE_MARGIN_DIP, DOCK_WINDOW_HEADROOM_EXTRA_DIP, DOCK_WINDOW_HEIGHT_DIP,
};

#[path = "dock_sections/fisheye.rs"]
mod fisheye;
#[path = "dock_sections/items.rs"]
mod items;
#[path = "dock_sections/layout_metrics.rs"]
mod layout_metrics;

pub use fisheye::{
    DOCK_GAUSSIAN_SIGMA_DIP, DockAxisSegment, DockAxisSegmentKind, DockFisheyeParams,
    DockSolvedDivider, DockSolvedFrame, DockSolvedSlot, DockSolvedTooltip, compute_dock_fisheye,
    compute_dock_fisheye_anchored_with_envelope_and_scale, compute_dock_fisheye_with_envelope,
    compute_dock_fisheye_with_envelope_and_scale, compute_dock_fisheye_with_envelope_scaled,
    compute_dock_fisheye_with_trash, cosine_bell_weight, dock_divider_offset_x,
    dock_divider_offset_x_scaled, dock_hide_opacity_for_progress, fisheye_displacement_kernel,
    fisheye_map_x, gaussian_magnification, soft_clamp_fisheye_u_c, solve_dock_fisheye_frame,
};
pub use items::format_dock_badge_label;
pub use layout_metrics::{
    DOCK_DIVIDER_EXTRA_SPAN_DIP, DockLayoutConfig, DockScaleMetrics,
    compute_dock_max_canvas_size_dip, compute_dock_pill_bounds,
    compute_dock_pill_bounds_for_layout, compute_dock_pill_bounds_for_layout_with_metrics,
    compute_dock_pill_bounds_with_metrics, compute_dock_pill_bounds_with_trash,
    compute_dock_window_height_dip, dock_icon_center_x, dock_slot_center_x,
    dock_slot_center_x_with_metrics,
};

use items::{
    DockItemAppearance, build_dock_icon_visual, dock_icon_and_dot, downloads_stack_icon_and_dot,
    recycle_bin_icon_and_dot,
};

mod palette {
    use rune::Color;

    use crate::colors::srgb_rgba;

    #[inline]
    pub(super) fn unread_badge_fill() -> Color {
        srgb_rgba(255, 59, 48, 1.0)
    }

    #[inline]
    pub(super) fn apps_launcher_grid_colors() -> [[Color; 3]; 3] {
        [
            [
                srgb_rgba(255, 95, 86, 0.98),
                srgb_rgba(255, 189, 46, 0.98),
                srgb_rgba(40, 205, 65, 0.98),
            ],
            [
                srgb_rgba(50, 173, 230, 0.98),
                srgb_rgba(10, 132, 255, 0.98),
                srgb_rgba(94, 92, 230, 0.98),
            ],
            [
                srgb_rgba(191, 90, 242, 0.98),
                srgb_rgba(255, 55, 95, 0.98),
                srgb_rgba(255, 159, 10, 0.98),
            ],
        ]
    }

    #[inline]
    pub(super) fn apps_launcher_tile_gradient() -> (Color, Color) {
        (srgb_rgba(46, 52, 68, 0.96), srgb_rgba(24, 28, 40, 0.98))
    }

    #[inline]
    pub(super) fn flashing_dot_fill() -> Color {
        srgb_rgba(255, 196, 72, 0.96)
    }

    #[inline]
    pub(super) fn downloads_fallback_gradient() -> (Color, Color) {
        (srgb_rgba(94, 200, 255, 0.96), srgb_rgba(29, 130, 230, 0.98))
    }

    #[inline]
    pub(super) fn recycle_bin_gradient(is_empty: bool) -> (Color, Color) {
        if is_empty {
            (srgb_rgba(148, 158, 174, 0.88), srgb_rgba(88, 96, 112, 0.92))
        } else {
            (srgb_rgba(176, 186, 202, 0.94), srgb_rgba(104, 114, 132, 0.96))
        }
    }

    #[inline]
    pub(super) fn recycle_bin_glyph_light() -> Color {
        srgb_rgba(24, 24, 30, 0.90)
    }
}

#[inline]
fn migration_fade_spring(s: &DockState) -> rune::Spring {
    if s.reduce_motion && s.migration_fade_ms > 0 {
        rune::Spring::new(
            (s.migration_fade_ms.min(REDUCE_MOTION_MAX_FADE_MS) as f32) / 1000.0,
            0.0,
        )
    } else {
        rune::Spring::NONE
    }
}

#[inline]
fn tooltip_fade_spring(s: &DockState) -> rune::Spring {
    if s.reduce_motion {
        rune::Spring::NONE
    } else {
        crate::motion::SPRING_DOCK_TOOLTIP_FADE
    }
}

/// Canonical typography style shared by Dock tooltip rendering and one-time text-width caching.
#[inline]
pub fn dock_tooltip_text_style() -> TextStyle {
    TextStyle::new(12.0, 560.0)
}

/// Measures single-line Dock tooltip text `(width_dip, height_dip)` via Rune's font shaper.
/// Callers must invoke this ONLY on item title / locale changes and cache per slot.
#[inline]
pub fn measure_dock_tooltip_text_dip(label: &str) -> (f32, f32) {
    if label.is_empty() {
        return (0.0, 14.0);
    }
    let (w, h) = rune::text::measure(label, &[], dock_tooltip_text_style(), None);
    (w.max(0.0), h.max(12.0))
}

/// Computes the exact capsule width in DIPs for a cached tooltip text width.
#[inline]
pub fn dock_tooltip_capsule_width_dip(text_w_dip: f32) -> f32 {
    (text_w_dip + DOCK_TOOLTIP_PAD_X_DIP * 2.0).max(DOCK_TOOLTIP_MIN_WIDTH_DIP)
}

/// Builds the calibrated Windows 11 DirectComposition `HostBackdrop`-aware Liquid Glass spec for
/// `dock-pill-bg` (`DOCK_GLASS_PRESET`: `4355:11429` Light / `4355:11466` Dark, Track 3 `T3-P1-16`).
///
/// - Sets `frost_radius = 0.0` (Windows 11 DComp `HostBackdrop` supplies desktop blur behind the
///   transparent Dock HWND) and `corner_smoothing = 0.6` (`CONTINUOUS_K`), staying geometry-locked
///   with `HostBackdropController::update_region`.
/// - Calibrates the 3-layer Figma blend stack (`LUMINOSITY` + `LINEAR_BURN` + `LIGHTEN`) so the
///   translucent Dock pill preserves `HostBackdrop` alpha translucency (`~70..105 / 255`).
/// - Wires the exact symmetric top/bottom `(0, ±2.5) r=1.5 sp=-2.5 #808080 LINEAR_DODGE`
///   clear-coat specular highlight bands.
pub fn dock_liquid_glass_spec(dark: bool) -> LiquidGlassSpec {
    let p = DOCK_GLASS_PRESET;
    let spec_rgb = 0x80 as f32 / 255.0;
    let base_fills = if dark {
        [
            (
                [0x24 as f32 / 255.0, 0x26 as f32 / 255.0, 0x30 as f32 / 255.0, 0.24],
                FigmaBlendMode::Luminosity,
            ),
            (
                [0x1A as f32 / 255.0, 0x1A as f32 / 255.0, 0x1A as f32 / 255.0, 0.10],
                FigmaBlendMode::LinearBurn,
            ),
            ([1.0, 1.0, 1.0, 0.06], FigmaBlendMode::Lighten),
        ]
    } else {
        [
            (
                [0xF2 as f32 / 255.0, 0xF4 as f32 / 255.0, 0xF8 as f32 / 255.0, 0.28],
                FigmaBlendMode::Luminosity,
            ),
            (
                [0x1A as f32 / 255.0, 0x1A as f32 / 255.0, 0x1A as f32 / 255.0, 0.06],
                FigmaBlendMode::LinearBurn,
            ),
            ([1.0, 1.0, 1.0, 0.08], FigmaBlendMode::Lighten),
        ]
    };
    LiquidGlassSpec {
        corner_smoothing: 0.6,
        frost_radius: 0.0,
        refraction: p.refraction,
        depth: p.depth,
        dispersion: p.dispersion,
        splay: p.splay,
        light_angle_deg: p.light_angle_deg,
        light_intensity: p.light_intensity,
        hollow_shadow: None,
        unified_drop_shadow: None,
        base_fills,
        inner_shadows: [
            Some(InnerShadowSpec {
                offset_y: -2.5,
                blur_radius: 1.5,
                spread: -2.5,
                color: [spec_rgb, spec_rgb, spec_rgb, 1.0],
                blend: FigmaBlendMode::LinearDodge,
            }),
            Some(InnerShadowSpec {
                offset_y: 2.5,
                blur_radius: 1.5,
                spread: -2.5,
                color: [spec_rgb, spec_rgb, spec_rgb, 1.0],
                blend: FigmaBlendMode::LinearDodge,
            }),
        ],
        inside_stroke: Some((
            1.0,
            if dark { 0.26 } else { 0.42 },
            FigmaBlendMode::Normal,
        )),
        cartouche: None,
        lip_bezel: false,
        reduce_transparency: false,
        high_contrast: false,
        dark_mode: dark,
        physical: None,
        directional_specular_rim: true,
    }
}

/// Builds a pure `f32` subpixel vertical Dock zone divider (`dock-divider-pinned` or `dock-divider`)
/// positioned directly via `live_rect` (`[cx - 0.5, y, 1.0, height]`) with unmagnified `1.0 DIP` width.
/// Uses macOS 27 `#404040 LINEAR_DODGE` (`T3-P1-17`) over Liquid Glass when `!reduce_transparency`,
/// falling back to solid high-contrast `dock_divider_color(dark)` under `Reduce Transparency`.
fn dock_divider_el(
    key: &'static str,
    live_rect: &rune::Live<[f32; 4]>,
    live_opacity: &rune::Live<f32>,
    dark: bool,
    reduce_transparency: bool,
) -> El {
    let base = el()
        .key(key)
        .absolute(0.0, 0.0)
        .size(DOCK_DIVIDER_WIDTH_DIP, DOCK_DIVIDER_HEIGHT_DIP)
        .live_rect(live_rect)
        .radius(0.5)
        .live_opacity(live_opacity)
        .transition(Transition::none())
        .inert();
    if reduce_transparency {
        base.fill(dock_divider_color(dark))
    } else if dark {
        base.vibrant_blend(
            crate::colors::dock_divider_vibrant_tint(true),
            FigmaBlendMode::LinearDodge,
        )
    } else {
        base.vibrant_blend(
            crate::colors::dock_divider_vibrant_tint(false),
            FigmaBlendMode::LinearBurn,
        )
    }
}

fn build_dock_glass_pill(s: &DockState, metrics: &DockScaleMetrics, dpi_scale: f32) -> El {
    let dark = s.dark;
    let base_pill = el()
        .key("dock-pill-bg")
        .absolute(0.0, 0.0)
        .size(1.0, 1.0)
        .live_rect(&s.pill_rect)
        .radius(metrics.pill_radius_dip)
        .continuous_corners();
    if s.reduce_transparency {
        let matte = apply_glass_surface(base_pill, GlassMaterialVariant::Clear, dark, true);
        apply_dock_liquid_glass_rim_with_accessibility(matte, dpi_scale, dark, true)
    } else {
        base_pill.liquid_glass(dock_liquid_glass_spec(dark))
    }
    .box_shadow(Shadow::core_animation(
        0.0,
        6.0,
        14.0,
        Color::BLACK.alpha(0.32),
    ))
    .box_shadow(Shadow::core_animation(
        0.0,
        1.0,
        3.0,
        Color::BLACK.alpha(0.20),
    ))
    .live_opacity(&s.pill_hide_opacity)
    .hit()
}

fn build_dock_tooltip_elements(s: &DockState, dark: bool, dpi_scale: f32) -> (El, El) {
    // Same-canvas `0ms` hard-snapped arrowed `TooltipPill` + pre-cached `LiveText` label.
    // Zero horizontal spring lag, zero Taffy relayout, zero view rebuild on icon switch!
    let tooltip_theme = MacTheme {
        dark,
        reduce_transparency: s.reduce_transparency,
        reduce_motion: s.reduce_motion,
        dpi_scale,
        backdrop_mode: GlassBackdropMode::InWindowBlur,
        ..MacTheme::default()
    };
    let mut tooltip_spec = liquid_glass_spec_for_tier(
        GlassTier::Popover,
        &tooltip_theme,
        Some(CartoucheSpec {
            edge: 1,
            offset: 0.0,
            corner_anchored: false,
            compact_tooltip: true,
        }),
        1.0,
    );
    tooltip_spec.corner_smoothing = 0.6;
    tooltip_spec.physical = None;
    tooltip_spec.directional_specular_rim = true;
    if !s.reduce_transparency {
        tooltip_spec.frost_radius = 18.0;
        tooltip_spec.refraction = 0.0;
        tooltip_spec.light_intensity = 0.45;
        tooltip_spec.base_fills[0] = if dark {
            (
                [28.0 / 255.0, 30.0 / 255.0, 38.0 / 255.0, 0.78],
                FigmaBlendMode::Normal,
            )
        } else {
            (
                [246.0 / 255.0, 248.0 / 255.0, 252.0 / 255.0, 0.84],
                FigmaBlendMode::Normal,
            )
        };
        tooltip_spec.inside_stroke = Some((
            1.0,
            if dark { 0.24 } else { 0.36 },
            FigmaBlendMode::Normal,
        ));
        tooltip_spec.unified_drop_shadow = Some((4.0, 10.0));
    }
    let fade_spring = tooltip_fade_spring(s);
    let tooltip_capsule = el()
        .key("dock-tooltip-capsule")
        .absolute(0.0, 0.0)
        .size(DOCK_TOOLTIP_MIN_WIDTH_DIP, DOCK_TOOLTIP_HEIGHT_DIP)
        .live_rect(&s.tooltip_rect)
        .live_opacity(s.tooltip_opacity.smooth(fade_spring))
        .radius(DOCK_TOOLTIP_RADIUS_DIP)
        .continuous_corners()
        .liquid_glass(tooltip_spec)
        .transition(Transition::none())
        .inert();

    let tooltip_label = text(" ")
        .key("dock-tooltip-label")
        .absolute(0.0, 0.0)
        .size(DOCK_TOOLTIP_MIN_WIDTH_DIP, DOCK_TOOLTIP_HEIGHT_DIP)
        .live_rect(&s.tooltip_label_rect)
        .live_opacity(s.tooltip_opacity.smooth(fade_spring))
        .live_text(&s.tooltip_live_text)
        .font(dock_tooltip_text_style())
        .color(if dark {
            Color::WHITE.alpha(0.95)
        } else {
            Color::BLACK.alpha(0.88)
        })
        .transition(Transition::none())
        .inert();
    (tooltip_capsule, tooltip_label)
}

fn build_dock_drag_overlay(s: &DockState, metrics: &DockScaleMetrics) -> Option<El> {
    let (drag_idx, _, _, _, pending_unpin) = s.drag_overlay_geometry()?;
    let item = s.items.get(drag_idx)?;
    let eff = metrics.effective_icon_dip;
    let drag_scale = if s.reduce_motion {
        1.0
    } else if pending_unpin {
        0.94
    } else {
        1.06
    };
    let visual = build_dock_icon_visual(
        item,
        eff,
        metrics.icon_radius_dip,
        true,
        "dock-drag",
    );
    Some(
        el()
            .key(format!("dock-drag-overlay-{}", item.app_id))
            .absolute(0.0, 0.0)
            .size(eff, eff)
            .origin(0.5, 0.5)
            .scale(drag_scale)
            .live_offset(&s.drag_overlay_offset)
            .live_opacity(&s.drag_overlay_opacity)
            .transition(Transition::none())
            .inert()
            .child(visual),
    )
}

fn build_dock_root(dock_content_layer: El) -> El {
    el()
        .key("dock-root")
        .pixel_snap(false)
        .motion(rune::Spring::NONE)
        .transition(Transition::none())
        .w_full()
        .h_full()
        .clip_rounded(0.0)
        .hit()
        .on_layout(|state: &mut DockState, rect: [f32; 4]| {
            if rect[2] > 0.0 && rect[3] > 0.0 {
                state.set_window_size(rect[2], rect[3]);
            }
        })
        .on_pointer_move_local(|state: &mut DockState, ev: PointerEvent, tx: &mut Tx| {
            if state.is_drag_pending_or_active() && state.on_pointer_move_drag(ev.window_x, ev.window_y) {
                if state.is_animating() {
                    tx.wake_after(std::time::Duration::ZERO);
                }
                return;
            }
            if state.uses_external_cursor_sampling() {
                // Live Win32 mode samples the latest cursor once per VSync frame inside
                // `dock_poll_with_cursor`, eliminating 500-1000Hz WM_MOUSEMOVE rebuild floods.
                tx.live_only();
                return;
            }
            state.update_hover_pointer_dip(Some((ev.window_x, ev.window_y)));
            tx.live_only();
            if state.is_animating() {
                tx.wake_after(std::time::Duration::ZERO);
            }
        })
        .on_hover_change(|state: &mut DockState, inside: bool, tx: &mut Tx| {
            if !inside && !state.uses_external_cursor_sampling() {
                state.on_pointer_leave();
                tx.live_only();
                if state.is_animating() {
                    tx.wake_after(std::time::Duration::ZERO);
                }
            }
        })
        .child(dock_content_layer)
}

/// Declarative floating Liquid Glass macOS Dock view (`64 DIP` pill height at `44 DIP` base icon).
///
/// All dynamic Dock primitives (`dock-pill-bg`, icons `dock-btn-*`, running dots `dock-dot-*`,
/// vertical dividers `dock-divider*`, and same-canvas `0ms` hard-snapped `dock-tooltip-capsule` /
/// `dock-tooltip-label`) bypass Flex/Taffy layout completely via `.absolute(0.0, 0.0)` + `Live`
/// bindings under `.pixel_snap(false)` for zero staircasing, zero view rebuilds on hover, and
/// exact continuous analytical integral geometry.
pub fn dock_view(s: &DockState, cx: &mut Cx<DockState>) -> El {
    let dark = s.dark;
    let layout = s.compute_slot_layout();
    let metrics = layout.metrics;

    // Sync logical DPI scale for 1-physical-pixel hairline rim optics.
    let dpi_scale = cx.env().scale.max(0.5);

    // 1. Floating Dock glass squircle background driven directly in pure `f32` by `s.pill_rect`
    //    (`[pill_left, pill_top + hide_y, pill_right - pill_left, pill_height]`), staying
    //    subpixel-locked with DirectComposition `HostBackdrop`.
    let glass_pill = build_dock_glass_pill(s, &metrics, dpi_scale);

    // 2. Direct absolute-positioned Dock canvas layer (`dock-pill-origin`) restoring `(0, 0)`
    //    window DIP coordinates inside the 1 DIP soft shadow clip. Zero Flex/Taffy layout for
    //    icons, dots, or dividers!
    let mut origin_layer = el()
        .key("dock-pill-origin")
        .absolute(-1.0, -1.0)
        .size(s.window_size.0, s.window_size.1)
        .child(glass_pill);

    // Vertical dividers (width locked to 1.0 DIP, centered at `0.5 * (X(u_j) + X(u_{j+1}))`).
    if layout.pinned_divider_before_idx.is_some() && layout.pinned_divider_weight > 0.001 {
        origin_layer = origin_layer.child(dock_divider_el(
            "dock-divider-pinned",
            &s.divider_pinned_rect,
            &s.divider_pinned_opacity,
            dark,
            s.reduce_transparency,
        ));
    }
    if !s.items.is_empty() && layout.trailing_divider_weight > 0.001 {
        origin_layer = origin_layer.child(dock_divider_el(
            "dock-divider",
            &s.divider_trailing_rect,
            &s.divider_trailing_opacity,
            dark,
            s.reduce_transparency,
        ));
    }

    // Application icons + independent flat-baseline `4x4 DIP` running dots (`(cx - 2.0, dot_y)`).
    let active_drag_idx = s.active_drag_slot_index();
    for (idx, item) in s.items.iter().enumerate() {
        let slot = s.slots.get(idx);
        let presence = s.slot_presence(idx);
        let leaving = s.is_slot_leaving(idx);
        let appearance = DockItemAppearance {
            presence,
            leaving,
            is_dragged: active_drag_idx == Some(idx),
            dark,
            use_dark_running_dots: s.use_dark_running_dots,
            reduce_motion: s.reduce_motion,
            is_drop_target: !leaving && s.drag_drop_hover_index == Some(idx),
        };
        let (icon_el, dot_el) = dock_icon_and_dot(item, slot, &metrics, &appearance);
        origin_layer = origin_layer.child(dot_el).child(icon_el);
    }

    // Optional Downloads Stack folder slot immediately left of Recycle Bin.
    if let Some(dl_idx) = s.downloads_stack_slot_index() {
        let dl_slot = s.slots.get(dl_idx);
        let (dl_icon, dl_dot) = downloads_stack_icon_and_dot(
            dl_idx,
            &s.downloads_stack,
            s.locale,
            dl_slot,
            &metrics,
            s.reduce_motion,
        );
        origin_layer = origin_layer.child(dl_dot).child(dl_icon);
    }

    // Live Recycle Bin slot at the right end of the Dock.
    let trash_idx = s.recycle_bin_slot_index();
    let trash_slot = s.slots.get(trash_idx);
    let trash_appearance = DockItemAppearance {
        presence: 1.0,
        leaving: false,
        is_dragged: false,
        dark,
        use_dark_running_dots: s.use_dark_running_dots,
        reduce_motion: s.reduce_motion,
        is_drop_target: s.drag_drop_hover_index == Some(trash_idx),
    };
    let (trash_icon, trash_dot) = recycle_bin_icon_and_dot(
        trash_idx,
        &s.recycle_bin,
        s.locale,
        trash_slot,
        &metrics,
        &trash_appearance,
    );
    origin_layer = origin_layer.child(trash_dot).child(trash_icon);

    // 3. Same-canvas `0ms` hard-snapped arrowed `TooltipPill` + pre-cached `LiveText` label.
    let (tooltip_capsule, tooltip_label) = build_dock_tooltip_elements(s, dark, dpi_scale);
    origin_layer = origin_layer.child(tooltip_capsule).child(tooltip_label);

    // Wrap `origin_layer` in a `1.0 DIP`-inset soft edge fade (`6 DIP` sides, `4 DIP` top/bottom —
    // strictly outside the pill, icons, running dots, and tooltip) so every outer `1px` canvas
    // border fades cleanly to exact `Alpha == 0` across all DPI scales.
    let clip_w = (s.window_size.0 - 2.0).max(0.0);
    let clip_h = (s.window_size.1 - 2.0).max(0.0);
    let dock_content_layer = el()
        .key("dock-pill-shadow-clip")
        .absolute(1.0, 1.0)
        .size(clip_w, clip_h)
        .clip_fade(6.0, 4.0, 6.0, 4.0)
        .live_opacity(s.migration_opacity.smooth(migration_fade_spring(s)))
        .child(origin_layer);

    // 4. Transparent full-capacity Dock canvas with `.pixel_snap(false)` disabling all device-pixel
    //    rounding across the entire Dock subtree, `.clip_rounded(0.0)` enforcing strict hardware
    //    clipping along `[0, 0, canvas_w, canvas_h]`, and `.motion(Spring::NONE)` so DockState's
    //    own critically damped springs and pure `f32` `Live` handles own 100% of Dock motion.
    let mut root = build_dock_root(dock_content_layer);

    // 5. Elevated top-layer dragged icon rendered AFTER sibling icons so it always paints on top.
    if let Some(overlay) = build_dock_drag_overlay(s, &metrics) {
        root = root.child(overlay);
    }

    root
}

#[cfg(test)]
mod tests;

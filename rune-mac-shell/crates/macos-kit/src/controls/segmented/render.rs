//! Visual rendering helpers for `MacSegmentedControl` (indicators, segments, separators, scrub lens).

use std::rc::Rc;
use std::sync::Arc;

use rune::{
    Anim, Color, Curve, Drag, Easing, El, Shadow, Spring, TextStyle, Tx, el, icon, row, text,
};

use crate::materials::{
    apply_focus_ring_state, apply_magnify_lens_for_component, apply_vibrant_blend,
};
use crate::motion::MacMotion;
use crate::optical::OpticalComponentKind;
use crate::theme::{ControlState, MacTheme, SurfaceContext};
use crate::tokens::colors::{FigmaBlendMode, MacAccent, blend_srgb_over, srgb_rgba};
use crate::tokens::sizes::{
    BUTTON_RADIUS, ControlSize, GLOBAL_FONT_SIZE, GLOBAL_HEIGHT, SEGMENTED_MARGINS,
    SEGMENTED_SEPARATOR_HEIGHT,
};

use crate::controls::{ControlActs, hover_overlay_color, press_overlay_color};

use super::{
    MacSegment, MacSegmentedControl, SEGMENTED_SEPARATOR_FADE_SECS, SegScrubEnv,
    SegmentedSeparatorTracker, cached_seg_tracker, estimate_segment_label_width_dip,
    step_segmented_scrub_live,
};

pub(super) type BindSegScrubFn = Rc<dyn Fn(El, Arc<SegmentedSeparatorTracker>, SegScrubEnv) -> El>;

pub(super) struct SegmentedMetrics {
    pub(super) h: f32,
    pub(super) sep_h: f32,
    pub(super) n: usize,
    pub(super) glide: Spring,
    pub(super) lens_spring: Spring,
    pub(super) jelly_spring: Spring,
    pub(super) sep_fade_anim: Anim,
    pub(super) sep_fade_spring: Spring,
    pub(super) resolved_track_r: f32,
    pub(super) is_full_capsule: bool,
    pub(super) font_pt: f32,
    pub(super) ic_size: f32,
    pub(super) cell_px: f32,
    pub(super) measured_widths: Vec<f32>,
    pub(super) use_proportional: bool,
    pub(super) total_width_hint: f32,
    pub(super) velocity_stretch: f32,
    pub(super) lens_expand_scale: f32,
    pub(super) rubber_limit: f32,
    pub(super) rubber_coeff: f32,
    pub(super) track_fill: Color,
}

pub(super) struct IndicatorArgs<'a> {
    pub(super) sel: usize,
    pub(super) resolved_rect: Option<(f32, f32)>,
    pub(super) flex_fill_unmeasured: bool,
    pub(super) snap_indicator: bool,
    pub(super) sel_disabled: bool,
    pub(super) sel_pressed: bool,
    pub(super) use_accent_pill: bool,
    pub(super) use_elevated_pill: bool,
    pub(super) lens_active: bool,
    pub(super) scrub_lens_presence: f32,
    pub(super) metrics: &'a SegmentedMetrics,
    pub(super) theme: &'a MacTheme,
}

pub(super) struct SegmentItemArgs<'a> {
    pub(super) idx: usize,
    pub(super) eff_state: ControlState,
    pub(super) all_disabled: bool,
    pub(super) active_sel: Option<usize>,
    pub(super) forced_hovered: Option<usize>,
    pub(super) scrubbing: Option<usize>,
    pub(super) use_accent_pill: bool,
    pub(super) use_elevated_pill: bool,
    pub(super) lens_active: bool,
    pub(super) live_scrub_enabled: bool,
    pub(super) has_explicit_width: bool,
    pub(super) key_prefix: Option<&'a str>,
    pub(super) sep_tracker: &'a Arc<SegmentedSeparatorTracker>,
    pub(super) on_select: Option<&'a Rc<dyn Fn(usize) -> ControlActs>>,
    pub(super) on_scrub_bind: Option<&'a BindSegScrubFn>,
    pub(super) metrics: &'a SegmentedMetrics,
    pub(super) theme: &'a MacTheme,
}

pub(super) fn resolve_segmented_metrics(
    segments: &[MacSegment],
    width: Option<f32>,
    fill_width: bool,
    theme: &MacTheme,
) -> SegmentedMetrics {
    let sz = theme.control_size;
    let h = GLOBAL_HEIGHT.for_size(sz);
    let margin_x = SEGMENTED_MARGINS.for_size(sz);
    let sep_h = SEGMENTED_SEPARATOR_HEIGHT.for_size(sz);
    let n = segments.len().max(1);
    let seg_phys = theme
        .resolve_component_tuning(OpticalComponentKind::Segmented)
        .physics;
    let glide = MacMotion::resolve(
        Spring::new(
            seg_phys.settle_response_s.clamp(0.06, 0.80),
            (1.0 - seg_phys.settle_damping).clamp(0.0, 0.45),
        ),
        theme.reduce_motion,
    );
    let lens_spring = MacMotion::resolve(
        Spring::new(
            seg_phys.press_response_s.clamp(0.05, 0.60),
            (1.0 - seg_phys.press_damping).clamp(0.0, 0.45),
        ),
        theme.reduce_motion,
    );
    let jelly_spring = MacMotion::resolve(
        Spring::new(0.24, (1.0 - seg_phys.jelly_damping).clamp(0.0, 0.72)),
        theme.reduce_motion,
    );
    let sep_fade_anim: Anim = if theme.reduce_motion {
        Anim::INSTANT
    } else {
        Curve::tween(SEGMENTED_SEPARATOR_FADE_SECS, Easing::EASE_OUT).into()
    };
    let sep_fade_spring = MacMotion::resolve(
        Spring::new(SEGMENTED_SEPARATOR_FADE_SECS, 0.0),
        theme.reduce_motion,
    );

    let corner_r = BUTTON_RADIUS.for_size(sz);
    let is_full_capsule = corner_r >= h * 0.48;
    let resolved_track_r = if is_full_capsule { h * 0.5 } else { corner_r };
    let track_fill = MacSegmentedControl::resolved_track_fill(theme);

    let font_pt = GLOBAL_FONT_SIZE.for_size(sz);
    let ic_size = match sz {
        ControlSize::Mini => 10.0,
        ControlSize::Small => 12.0,
        ControlSize::Medium => 13.0,
        ControlSize::Large | ControlSize::ExtraLarge => 14.0,
    };
    let cell_px = if width.is_some() || fill_width {
        (margin_x * 0.80).clamp(7.0, 11.0)
    } else {
        margin_x
    };
    let measured_widths: Vec<f32> = segments
        .iter()
        .map(|seg| {
            let text_w = estimate_segment_label_width_dip(&seg.label, font_pt);
            let icon_w = if seg.icon.is_some() {
                ic_size + if seg.label.is_empty() { 0.0 } else { 5.0 }
            } else {
                0.0
            };
            (text_w + icon_w + cell_px * 2.0).max(24.0)
        })
        .collect();
    let min_w = measured_widths.iter().copied().fold(f32::INFINITY, f32::min);
    let max_w = measured_widths.iter().copied().fold(0.0_f32, f32::max);
    // Use proportional layout whenever labels differ meaningfully in width so longer labels
    // never wrap/squeeze while hit-testing & indicator springs read the exact same box cache.
    let use_proportional = n > 1 && max_w > min_w * 1.18;
    let total_width_hint =
        width.unwrap_or_else(|| measured_widths.iter().sum::<f32>().max(n as f32 * 24.0));

    SegmentedMetrics {
        h,
        sep_h,
        n,
        glide,
        lens_spring,
        jelly_spring,
        sep_fade_anim,
        sep_fade_spring,
        resolved_track_r,
        is_full_capsule,
        font_pt,
        ic_size,
        cell_px,
        measured_widths,
        use_proportional,
        total_width_hint,
        velocity_stretch: seg_phys.velocity_stretch,
        lens_expand_scale: seg_phys.lens_expand_scale,
        rubber_limit: seg_phys.rubber_limit,
        rubber_coeff: seg_phys.rubber_coeff,
        track_fill,
    }
}

pub(super) fn create_synced_sep_tracker(
    key_prefix: Option<&str>,
    metrics: &SegmentedMetrics,
    active_sel: Option<usize>,
    forced_hovered: Option<usize>,
    scrubbing: Option<usize>,
    reduce_motion: bool,
) -> Arc<SegmentedSeparatorTracker> {
    let sep_count = metrics.n.saturating_sub(1);
    let tracker = cached_seg_tracker(
        key_prefix,
        sep_count,
        &metrics.measured_widths,
        active_sel,
        forced_hovered,
        scrubbing,
    );
    tracker.sync(active_sel, forced_hovered, scrubbing, reduce_motion);
    tracker
}

fn build_elevated_indicator(args: &IndicatorArgs<'_>) -> El {
    let m = args.metrics;
    let theme = args.theme;
    let motion = if args.snap_indicator {
        Spring::NONE
    } else {
        m.glide
    };
    // macOS 27 standard elevated segmented capsule: crisp inset white (Light) or
    // neutral translucent light-grey `rgba(255,255,255,0.20)` + micro-shadow + 0.5pt
    // top inner highlight (Dark) — never glaring solid blue.
    let inset = if theme.control_size == ControlSize::Mini { 1.0 } else { 1.5 };
    let pill_h = (m.h - inset * 2.0).max(8.0);
    let pill_r = if m.is_full_capsule {
        pill_h * 0.5
    } else {
        (m.resolved_track_r - inset).max(2.0)
    };
    let mut inner_pill = el()
        .key("indicator")
        .w_full()
        .h(pill_h)
        .radius(pill_r)
        .token_motion(motion)
        .a11y_hidden();
    if !m.is_full_capsule {
        inner_pill = inner_pill.continuous_corners();
    }

    if theme.reduce_transparency {
        let (fill_c, rim_c) = if theme.dark {
            (srgb_rgba(92, 96, 108, 0.98), Color::WHITE.alpha(0.32))
        } else {
            (Color::WHITE, Color::BLACK.alpha(0.24))
        };
        inner_pill = inner_pill
            .fill(fill_c)
            .border(theme.hairline_dip(), rim_c);
    } else if theme.dark {
        let fill_c = if args.sel_pressed {
            srgb_rgba(255, 255, 255, 0.26)
        } else {
            srgb_rgba(255, 255, 255, 0.20)
        };
        inner_pill = inner_pill
            .fill(fill_c)
            .border_gradient(0.5, Color::WHITE.alpha(0.30), Color::WHITE.alpha(0.06))
            .box_shadow(Shadow {
                x: 0.0,
                y: 1.0,
                blur: 3.5,
                spread: 0.0,
                color: Color::BLACK.alpha(0.28),
                inset: false,
            });
    } else {
        let fill_c = if args.sel_pressed {
            srgb_rgba(244, 245, 248, 0.99)
        } else {
            srgb_rgba(255, 255, 255, 0.99)
        };
        inner_pill = inner_pill
            .fill(fill_c)
            .border(theme.hairline_dip(), Color::BLACK.alpha(0.05))
            .box_shadow(Shadow {
                x: 0.0,
                y: 1.0,
                blur: 3.0,
                spread: 0.0,
                color: Color::BLACK.alpha(0.12),
                inset: false,
            })
            .box_shadow(Shadow {
                x: 0.0,
                y: 0.5,
                blur: 1.0,
                spread: 0.0,
                color: Color::BLACK.alpha(0.06),
                inset: false,
            });
    }
    if args.sel_disabled {
        inner_pill = inner_pill.layer_opacity(0.45);
    }

    let mut slot = el()
        .key("indicator-slot")
        .paint_order(-1)
        .h(m.h)
        .padding(inset)
        .token_motion(motion)
        .a11y_hidden()
        .child(inner_pill);
    if args.flex_fill_unmeasured {
        return slot.pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0));
    }
    if let Some((rx, rw)) = args.resolved_rect {
        slot = slot.absolute(rx, 0.0).w(rw);
    } else {
        slot = slot.grid_cell(args.sel);
    }
    slot
}

pub(super) fn build_segmented_indicator(args: &IndicatorArgs<'_>) -> El {
    let m = args.metrics;
    let theme = args.theme;
    let motion = if args.snap_indicator {
        Spring::NONE
    } else {
        m.glide
    };
    if args.lens_active {
        let mut pill = el()
            .key("indicator")
            .paint_order(-1)
            .h(m.h)
            .token_motion(motion)
            .a11y_hidden();
        if args.flex_fill_unmeasured && args.resolved_rect.is_none() {
            pill = pill.pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0));
        } else if let Some((rx, rw)) = args.resolved_rect {
            pill = pill.absolute(rx, 0.0).w(rw);
        } else {
            pill = pill.grid_cell(args.sel);
        }
        return apply_magnify_lens_for_component(
            pill,
            theme,
            OpticalComponentKind::Segmented,
            m.resolved_track_r,
            args.scrub_lens_presence,
            true,
            [1.0, 1.0, 0.0, 0.0],
        );
    }
    if args.use_elevated_pill {
        return build_elevated_indicator(args);
    }

    let mut pill = el()
        .key("indicator")
        .paint_order(-1)
        .h(m.h)
        .radius(m.resolved_track_r)
        .token_motion(motion)
        .a11y_hidden();
    if !m.is_full_capsule {
        pill = pill.continuous_corners();
    }
    if args.flex_fill_unmeasured && args.resolved_rect.is_none() {
        pill = pill.pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0));
    } else if let Some((rx, rw)) = args.resolved_rect {
        pill = pill.absolute(rx, 0.0).w(rw);
    } else {
        pill = pill.grid_cell(args.sel);
    }

    if args.use_accent_pill {
        if theme.context == SurfaceContext::OverGlass {
            let vib_accent = theme.accent_vibrant();
            let blend = if theme.dark {
                FigmaBlendMode::LinearDodge
            } else {
                FigmaBlendMode::LinearBurn
            };
            let fill_c = if args.sel_pressed {
                if theme.dark {
                    blend_srgb_over(vib_accent, Color::WHITE.alpha(0.1412), FigmaBlendMode::Normal)
                } else {
                    blend_srgb_over(vib_accent, Color::BLACK.alpha(0.1490), FigmaBlendMode::Normal)
                }
            } else {
                vib_accent
            };
            pill = apply_vibrant_blend(pill, theme, fill_c, blend);
        } else {
            let accent = theme.accent_color();
            let pill_fill = if theme.dark {
                let a = if args.sel_pressed { 0.1412 } else { 0.0392 };
                blend_srgb_over(accent, Color::WHITE.alpha(a), FigmaBlendMode::Normal)
            } else {
                let a = if args.sel_pressed { 0.1490 } else { 0.0314 };
                blend_srgb_over(accent, Color::BLACK.alpha(a), FigmaBlendMode::Normal)
            };
            pill = pill.fill(pill_fill);
        }
    } else {
        // Inactive window selected segment (`498:11562`, `T3-P1-07`): full-height `0.10`, no shadow.
        pill = pill.fill(theme.palette().fill_primary);
    }
    if args.sel_disabled {
        pill = pill.layer_opacity(0.45);
    }
    pill
}

fn resolve_segment_fg(seg_enabled: bool, is_sel: bool, args: &SegmentItemArgs<'_>) -> Color {
    let palette = args.theme.palette();
    if !seg_enabled {
        if is_sel && args.use_accent_pill {
            Color::WHITE.alpha(0.60)
        } else {
            palette.label_tertiary
        }
    } else if is_sel && args.use_accent_pill && !args.lens_active {
        if args.theme.accent == MacAccent::Yellow && !args.theme.high_contrast {
            srgb_rgba(24, 24, 24, 0.92)
        } else {
            Color::WHITE
        }
    } else if is_sel && args.use_elevated_pill && !args.lens_active && args.theme.dark {
        Color::WHITE
    } else {
        // Official `498:4497` (`T3-P2-01`): direct `Labels/Primary` (`0.85`), NO secondary alpha multiply.
        palette.label_primary
    }
}

fn build_segment_separator(args: &SegmentItemArgs<'_>) -> El {
    let m = args.metrics;
    let i = args.idx;
    // Official `_Separator` (`4346:9185`, `T3-P2-01`): fixed `1.0pt` width, `Labels/Tertiary` (`0.25`).
    let sep_color = args.theme.palette().label_tertiary;
    let sep_y = (m.h - m.sep_h) * 0.5;
    let show_sep = MacSegmentedControl::is_separator_visible_with_hover(
        args.active_sel,
        args.forced_hovered,
        args.scrubbing,
        i,
    );
    let sep = el()
        .key(format!("separator-{i}"))
        .size(1.0, m.sep_h)
        .pin(None, Some(sep_y), Some(0.0), None)
        .fill(sep_color)
        .a11y_hidden();
    if i < args.sep_tracker.seps.len() {
        sep.live_opacity(args.sep_tracker.seps[i].smooth(m.sep_fade_spring))
    } else {
        sep.opacity(if show_sep { 1.0 } else { 0.0 })
            .opacity_motion(m.sep_fade_anim)
    }
}

pub(super) fn build_segment_item(
    args: &SegmentItemArgs<'_>,
    seg_meta: MacSegment,
    as_tabs: bool,
    embedded_indicator: Option<El>,
) -> El {
    let m = args.metrics;
    let theme = args.theme;
    let i = args.idx;
    let seg_role = if as_tabs { "tab" } else { "radio" };
    let seg_state = if args.all_disabled || seg_meta.disabled {
        ControlState::Disabled
    } else {
        seg_meta.state.unwrap_or(args.eff_state)
    };
    let seg_enabled = seg_state != ControlState::Disabled;
    let is_sel = args.active_sel == Some(i);
    let fg = resolve_segment_fg(seg_enabled, is_sel, args);

    // Official `498:4491` (`T3-P1-07`): selected segment weight `500.0` (SF Pro Medium, not 600).
    let font = TextStyle::new(m.font_pt, if is_sel { 500.0 } else { 510.0 });
    let seg_key = match args.key_prefix {
        Some(prefix) => format!("{prefix}-segment-{i}"),
        None => format!("segment-{i}"),
    };
    let mut seg = row()
        .key(seg_key)
        .role(seg_role)
        .position_in_set(i + 1, m.n)
        .focusable(seg_enabled)
        .focus_selected(is_sel)
        .disabled(!seg_enabled)
        .min_w(0.0)
        .h(m.h)
        .px(m.cell_px)
        .gap(5.0)
        .center()
        .radius(m.resolved_track_r)
        .token_motion(m.glide);

    if m.use_proportional {
        let mw = m.measured_widths[i];
        if args.has_explicit_width {
            seg = seg.grow(mw).shrink();
        } else {
            seg = seg.w_fit().min_w(mw);
        }
        let tr_seg = Arc::clone(args.sep_tracker);
        seg = seg.on_layout_any(move |rect: [f32; 4], tx: &mut Tx| {
            let changed = tr_seg.record_segment(i, rect[0], rect[2]);
            if !changed {
                tx.live_only();
            }
        });
    } else {
        seg = seg.grid_cell(i);
    }

    if !seg_meta.label.is_empty() {
        seg = seg.label(seg_meta.label.clone());
    } else if let Some(h_txt) = &seg_meta.help {
        seg = seg.label(h_txt.clone());
    }
    if let Some(h_txt) = seg_meta.help {
        seg = seg.help(h_txt);
    }

    if !is_sel {
        let hover_c = hover_overlay_color(theme);
        let press_c = press_overlay_color(theme);
        if seg_state == ControlState::Hover {
            seg = seg.fill(hover_c);
        } else if seg_state == ControlState::Pressed {
            seg = seg.fill(press_c);
        } else if seg_state == ControlState::Rest && seg_enabled {
            seg = seg.hover(hover_c).press(press_c);
        }
    }
    seg = apply_focus_ring_state(
        seg,
        seg_state == ControlState::Focus,
        Some(m.resolved_track_r),
        theme,
    );

    if let Some(ind) = embedded_indicator {
        seg = seg.child(ind);
    }
    if let Some(ic) = seg_meta.icon {
        seg = seg.child(icon(ic, m.ic_size).key("icon").color(fg).a11y_hidden());
    }
    if !seg_meta.label.is_empty() {
        seg = seg.child(
            text(seg_meta.label)
                .key("label")
                .font(font)
                .color(fg)
                .truncate()
                .a11y_hidden(),
        );
    }

    // Live hover auto-fades BOTH left (`i - 1`) and right (`i`) neighboring separators to 0.0!
    let sep_count = m.n.saturating_sub(1);
    if seg_enabled && args.forced_hovered.is_none() && sep_count > 0 {
        let tracker_cb = Arc::clone(args.sep_tracker);
        let active_sel = args.active_sel;
        let scrubbing_cb = args.scrubbing;
        let reduce_motion_cb = theme.reduce_motion;
        seg = seg.on_hover_change_any(move |entered: bool, tx: &mut Tx| {
            tracker_cb.set_hover(i, entered, active_sel, scrubbing_cb, reduce_motion_cb);
            tx.live_only();
        });
    }

    if i + 1 < m.n {
        seg = seg.child(build_segment_separator(args));
    }

    if let Some(cb) = args.on_select {
        let acts = cb(i);
        seg = acts.apply(seg, seg_enabled);
    }
    if args.live_scrub_enabled && is_sel && seg_enabled {
        let env = SegScrubEnv {
            seg_count: m.n,
            use_proportional: m.use_proportional,
            sel_idx: i,
            track_h: m.h,
            reduce_motion: theme.reduce_motion,
            velocity_stretch: m.velocity_stretch,
            lens_expand_scale: m.lens_expand_scale,
            rubber_limit: m.rubber_limit,
            rubber_coeff: m.rubber_coeff,
            total_width_hint: m.total_width_hint,
        };
        if let Some(bind) = args.on_scrub_bind {
            seg = bind(seg, Arc::clone(args.sep_tracker), env);
        } else {
            let tr_drag = Arc::clone(args.sep_tracker);
            seg = seg.on_drag_any(move |d: &mut Drag, tx: &mut Tx| {
                let _ = step_segmented_scrub_live(&tr_drag, env, d, tx);
            });
        }
    }
    seg
}

pub(super) fn build_scrub_lens_overlay(
    sep_tracker: &SegmentedSeparatorTracker,
    m: &SegmentedMetrics,
    sel_idx: usize,
    theme: &MacTheme,
) -> El {
    let rects = sep_tracker.resolved_rects(m.n, m.use_proportional, m.total_width_hint);
    let (rx, rw) = rects.get(sel_idx).copied().unwrap_or((0.0, 48.0));
    let rest_rect = [rx, 0.0, rw, m.h];
    sep_tracker.sync_scrub_rest(rest_rect, theme.reduce_motion);
    apply_magnify_lens_for_component(
        el().key("scrub-lens")
            .size(rw, m.h)
            .absolute(rx, 0.0)
            .token_motion(m.jelly_spring)
            .a11y_hidden(),
        theme,
        OpticalComponentKind::Segmented,
        m.resolved_track_r,
        1.0,
        true,
        [1.0, 1.0, 0.0, 0.0],
    )
    .live_rect(sep_tracker.scrub_lens_rect.smooth(m.jelly_spring))
    .live_opacity(sep_tracker.scrub_lens_opacity.smooth(m.lens_spring))
}

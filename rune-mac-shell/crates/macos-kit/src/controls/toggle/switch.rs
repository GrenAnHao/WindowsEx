use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rune::{Color, Drag, El, Phase, Shadow, Spring, Tx, col, el, row, text};

use crate::materials::{
    apply_focus_ring_state, apply_magnify_lens_for_component, apply_vibrant_blend,
};
use crate::motion::{MacMotion, SPRING_CONTROL};
use crate::optical::{OpticalComponentKind, PhysicsTuning};
use crate::theme::{ControlState, MacTheme, SurfaceContext};
use crate::tokens::colors::{FigmaBlendMode, lerp_color};
use crate::tokens::sizes::{CAPSULE_RADIUS_DIP, ControlSize, SwitchSizeMetrics};
use crate::tokens::typography::MacTypography;

use super::super::{ControlActs, effective_state, resolved_theme};
use super::interaction::SwitchFrameSample;
use super::shared::kit_knob_idle_fill;
use super::switch_tracker::{
    BindSwitchToggleFn, SwitchDragEnv, SwitchLiveTracker, SwitchTrackColors,
    cached_switch_tracker, resolve_switch_track_colors, rt_switch_knob_rect_at,
    scaled_switch_lens_rect, step_switch_drag_live, switch_clicked_overhang_outside,
    switch_knob_rect_at,
};

/// Pure macOS 27 `Off / On` liquid switch with real 3-layer WGSL `MagnifyLens` pressed expansion
/// and continuous drag/flick physics (`interactions.md` §1.1).
pub struct MacSwitch {
    on: bool,
    label: Option<String>,
    hide_label: bool,
    description: Option<String>,
    size: Option<ControlSize>,
    context: Option<SurfaceContext>,
    state: ControlState,
    disabled: bool,
    window_active: bool,
    lens_active: bool,
    sample_override: Option<SwitchFrameSample>,
    key: Option<String>,
    acts: ControlActs,
    bind_toggle: Option<BindSwitchToggleFn>,
}

impl MacSwitch {
    pub fn new(on: bool) -> Self {
        Self {
            on,
            label: None,
            hide_label: false,
            description: None,
            size: None,
            context: None,
            state: ControlState::Rest,
            disabled: false,
            window_active: true,
            lens_active: false,
            sample_override: None,
            key: None,
            acts: ControlActs::default(),
            bind_toggle: None,
        }
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn hide_label(mut self) -> Self {
        self.hide_label = true;
        self
    }

    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn size(mut self, size: ControlSize) -> Self {
        self.size = Some(size);
        self
    }

    pub fn context(mut self, context: SurfaceContext) -> Self {
        self.context = Some(context);
        self
    }

    pub fn state(mut self, state: ControlState) -> Self {
        self.state = state;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn window_active(mut self, active: bool) -> Self {
        self.window_active = active;
        self
    }

    /// Forces the pressed `MagnifyLens` state even when `state` is `Rest`.
    pub fn lens_active(mut self, active: bool) -> Self {
        self.lens_active = active;
        self
    }

    /// Drives the switch geometry, `MagnifyLens` presence, velocity stretch, and track blend
    /// directly from a stateful [`MacSwitchInteraction`] snapshot.
    pub fn interaction_sample(mut self, sample: SwitchFrameSample) -> Self {
        self.sample_override = Some(sample);
        self
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn on_toggle<S: 'static>(self, f: impl Fn(&mut S) + 'static) -> Self {
        self.on_toggle_tx(move |s: &mut S, _| f(s))
    }

    pub fn on_toggle_tx<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        let f = Rc::new(f);
        let f_press = Rc::clone(&f);
        let f_drag = Rc::clone(&f);
        self.acts.press_tx(move |s: &mut S, tx: &mut Tx| f_press(s, tx));
        self.bind_toggle = Some(Box::new(
            move |root: El, tracker: Arc<SwitchLiveTracker>, env: SwitchDragEnv| {
                let handled_by_drag = Rc::new(AtomicBool::new(false));
                let flag_drag = Rc::clone(&handled_by_drag);
                let flag_press = Rc::clone(&handled_by_drag);
                let cb_drag = Rc::clone(&f_drag);
                let cb_press = Rc::clone(&f_drag);
                root.on_drag(move |s: &mut S, d: &mut Drag, tx: &mut Tx| {
                    if d.phase == Phase::Down {
                        flag_drag.store(false, Ordering::SeqCst);
                    }
                    if let Some(_next) = step_switch_drag_live(&tracker, env, d, tx) {
                        flag_drag.store(true, Ordering::SeqCst);
                        cb_drag(s, tx);
                    }
                })
                .on_press(move |s: &mut S, tx: &mut Tx| {
                    if flag_press.swap(false, Ordering::SeqCst) {
                        return;
                    }
                    cb_press(s, tx);
                })
            },
        ));
        self
    }

    /// Computes exact macOS 27 `(rest_rect, clicked_rect)` as `[x, y, w, h]` inside the switch track.
    ///
    /// Clicked horizontal coordinates match official `_Knob 475:191` symmetric overhang across all
    /// 5 sizes: `(-5, 8) / (-5, 9) / (-6, 10) / (-6.5, 11.5) / (-9, 16)`.
    pub fn knob_geometries(metrics: SwitchSizeMetrics, on: bool) -> ([f32; 4], [f32; 4]) {
        let inset_y = (metrics.track_height - metrics.knob_height) * 0.5;
        let rest_x = if on {
            metrics.track_width - inset_y - metrics.knob_width
        } else {
            inset_y
        };
        let cw = metrics.knob_clicked_width;
        let ch = metrics.knob_clicked_height;
        let clicked_y = (metrics.track_height - ch) * 0.5;
        let overhang = switch_clicked_overhang_outside(metrics);
        let clicked_x = if on {
            metrics.track_width - cw + overhang
        } else {
            -overhang
        };
        (
            [rest_x, inset_y, metrics.knob_width, metrics.knob_height],
            [clicked_x, clicked_y, cw, ch],
        )
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let eff_theme = resolved_theme(theme, self.size, self.context);
        let eff_state = effective_state(self.state, self.disabled);
        let enabled = eff_state != ControlState::Disabled;
        let metrics = SwitchSizeMetrics::for_size(eff_theme.control_size);
        let phys = eff_theme
            .resolve_component_tuning(OpticalComponentKind::Switch)
            .physics;
        let motions = resolve_switch_motions(phys, eff_theme.reduce_motion);

        let (rest_rect, clicked_rect_raw) = Self::knob_geometries(metrics, self.on);
        let clicked_rect = scaled_switch_lens_rect(clicked_rect_raw, phys.lens_expand_scale);
        let forced_lens = eff_state == ControlState::Pressed || (self.lens_active && enabled);
        let colors = resolve_switch_track_colors(&eff_theme, eff_state, !enabled);
        let static_track_fill =
            resolve_static_track_fill(self.sample_override, self.on, forced_lens, colors);

        let idle_knob_fill = kit_knob_idle_fill(&eff_theme, enabled);
        let idle_shadow = Shadow {
            x: 0.0,
            y: 3.0,
            blur: 36.0,
            spread: 0.0,
            color: Color::BLACK.alpha(0.05),
            inset: false,
        };

        // Static / explicitly driven rendering path (gallery states, disabled, or external sample).
        let use_live_tracker =
            enabled && eff_state == ControlState::Rest && !forced_lens && self.sample_override.is_none();

        let ctx = SwitchRenderCtx {
            eff_theme: &eff_theme,
            eff_state,
            enabled,
            metrics,
            motions,
            colors,
            static_track_fill,
            idle_knob_fill,
            idle_shadow,
            rest_rect,
            clicked_rect,
            use_live_tracker,
        };

        let track_base = build_switch_track_base(&ctx, self.on);

        let mut root = row()
            .role("switch")
            .checked(self.on)
            .gap(8.0)
            .center_y()
            .focusable(enabled)
            .disabled(!enabled);

        if let Some(k) = self.key.clone() {
            root = root.key(k);
        }

        if let Some(sample) = self.sample_override {
            let mut track = track_base;
            if eff_theme.reduce_transparency {
                let rt_rect =
                    rt_switch_knob_rect_at(metrics, sample.position, sample.lens_presence);
                track = track.child(make_switch_idle_knob(&ctx, rt_rect));
            } else {
                let rect = switch_knob_rect_at(
                    metrics,
                    sample.position,
                    sample.lens_presence,
                    sample.scale_x,
                    sample.scale_y,
                );
                if sample.lens_presence < 0.999 {
                    let u = ((sample.lens_presence - 0.42) / (0.94 - 0.42)).clamp(0.0, 1.0);
                    let idle_alpha = 1.0 - u * u * (3.0 - 2.0 * u);
                    if idle_alpha > 0.001 {
                        track = track.child(make_switch_idle_knob(&ctx, rect).opacity(idle_alpha));
                    }
                }
                if sample.lens_presence > 0.001 {
                    track = track.child(make_switch_lens_knob(&ctx, rect, sample.lens_presence));
                }
            }
            root = root.child(track);
            root = append_switch_label_children(root, self.label, self.description, self.hide_label, &ctx);
            return self.acts.apply(root, enabled);
        }

        if !use_live_tracker {
            let track = if forced_lens {
                if eff_theme.reduce_transparency {
                    let rt_rect = rt_switch_knob_rect_at(
                        metrics,
                        if self.on { 1.0 } else { 0.0 },
                        1.0,
                    );
                    track_base.child(make_switch_idle_knob(&ctx, rt_rect))
                } else {
                    track_base.child(make_switch_lens_knob(&ctx, clicked_rect, 1.0))
                }
            } else {
                track_base.child(make_switch_idle_knob(&ctx, rest_rect))
            };
            root = root.child(track);
            root = append_switch_label_children(root, self.label, self.description, self.hide_label, &ctx);
            return self.acts.apply(root, enabled);
        }

        // Live interactive switch: uses per-key cached `SwitchLiveTracker` (or an isolated
        // per-instance tracker when unkeyed so sibling switches in galleries never collide) so
        // pointer down/drag expands cleanly into the real 3-layer WGSL `MagnifyLens` capsule.
        let drag_env = SwitchDragEnv {
            metrics,
            initial_on: self.on,
            colors,
            reduce_motion: eff_theme.reduce_motion,
            reduce_transparency: eff_theme.reduce_transparency,
            velocity_stretch: phys.velocity_stretch,
            lens_expand_scale: phys.lens_expand_scale,
            rubber_limit: phys.rubber_limit,
            rubber_coeff: phys.rubber_coeff,
        };
        let label = self.label;
        let desc = self.description;
        let bind_toggle = self.bind_toggle;
        let initial_tracker = resolve_live_switch_tracker(self.key.as_ref(), &ctx, self.on);
        let track = build_live_switch_track(&ctx, track_base, self.on, &initial_tracker);

        root = root.child(track);
        root = append_switch_label_children(root, label, desc, self.hide_label, &ctx);

        if let Some(bind) = bind_toggle {
            bind(root, initial_tracker, drag_env)
        } else {
            root.on_drag_any(move |d: &mut Drag, tx: &mut Tx| {
                let _ = step_switch_drag_live(&initial_tracker, drag_env, d, tx);
            })
        }
    }
}

#[derive(Clone, Copy)]
struct SwitchMotions {
    motion: Spring,
    lens_spring: Spring,
    jelly_spring: Spring,
    color_spring: Spring,
}

struct SwitchRenderCtx<'a> {
    eff_theme: &'a MacTheme,
    eff_state: ControlState,
    enabled: bool,
    metrics: SwitchSizeMetrics,
    motions: SwitchMotions,
    colors: SwitchTrackColors,
    static_track_fill: Color,
    idle_knob_fill: Color,
    idle_shadow: Shadow,
    rest_rect: [f32; 4],
    clicked_rect: [f32; 4],
    use_live_tracker: bool,
}

fn resolve_switch_motions(phys: PhysicsTuning, reduce_motion: bool) -> SwitchMotions {
    let settle_bounce = (1.0 - phys.settle_damping).clamp(0.0, 0.45);
    let motion = MacMotion::resolve(
        Spring::new(phys.settle_response_s.clamp(0.06, 0.80), settle_bounce),
        reduce_motion,
    );
    let press_bounce = (1.0 - phys.press_damping).clamp(0.0, 0.45);
    let lens_spring = MacMotion::resolve(
        Spring::new(phys.press_response_s.clamp(0.05, 0.60), press_bounce),
        reduce_motion,
    );
    let jelly_bounce = (1.0 - phys.jelly_damping).clamp(0.0, 0.72);
    let jelly_spring = MacMotion::resolve(Spring::new(0.24, jelly_bounce), reduce_motion);
    let color_spring = MacMotion::resolve(SPRING_CONTROL, reduce_motion);
    SwitchMotions {
        motion,
        lens_spring,
        jelly_spring,
        color_spring,
    }
}

fn resolve_static_track_fill(
    sample_override: Option<SwitchFrameSample>,
    on: bool,
    forced_lens: bool,
    colors: SwitchTrackColors,
) -> Color {
    if let Some(sample) = sample_override {
        let off_c = if sample.lens_presence > 0.25 {
            colors.off_pressed
        } else {
            colors.off_idle
        };
        let on_c = if sample.lens_presence > 0.25 {
            colors.on_pressed
        } else {
            colors.on_idle
        };
        lerp_color(off_c, on_c, sample.track_blend)
    } else if on {
        if forced_lens {
            colors.on_pressed
        } else {
            colors.on_idle
        }
    } else if forced_lens {
        colors.off_pressed
    } else {
        colors.off_idle
    }
}

fn make_switch_idle_knob(ctx: &SwitchRenderCtx<'_>, rect: [f32; 4]) -> El {
    // True horizontal stadium capsule (`r = h / 2`, NO continuous-corner egg squishing!)
    // preserving macOS 27's sleek ~1.60:1 elongated horizontal pill proportions.
    let pill_r = rect[3] * 0.5;
    let mut k = el()
        .key("thumb")
        .size(rect[2], rect[3])
        .absolute(rect[0], rect[1])
        .radius(pill_r)
        .fill(ctx.idle_knob_fill)
        .box_shadow(ctx.idle_shadow)
        .token_motion(ctx.motions.motion)
        .a11y_hidden();
    if ctx.eff_theme.high_contrast || ctx.eff_theme.reduce_transparency {
        let ring = if ctx.eff_theme.dark {
            Color::BLACK.alpha(0.32)
        } else {
            Color::BLACK.alpha(0.24)
        };
        k = k.border(ctx.eff_theme.hairline_dip(), ring);
    }
    k
}

fn make_switch_lens_knob(ctx: &SwitchRenderCtx<'_>, rect: [f32; 4], presence: f32) -> El {
    // Official `4348:9096` `Glass Effect` expands `+1.0 DIP` on all 4 sides around
    // `_Knob Clicked` (`(W+2)×(H+2)`), rendered with `Switch` live optical tuning (`Lip Bezel`
    // by default) from the unified Optical & Physics registry.
    let gw = rect[2] + 2.0;
    let gh = rect[3] + 2.0;
    let lens_base = el()
        .key("thumb-lens")
        .size(gw, gh)
        .absolute(rect[0] - 1.0, rect[1] - 1.0)
        .token_motion(ctx.motions.jelly_spring)
        .a11y_hidden();
    apply_magnify_lens_for_component(
        lens_base,
        ctx.eff_theme,
        OpticalComponentKind::Switch,
        gh * 0.5,
        presence,
        true,
        [1.0, 1.0, 0.0, 0.0],
    )
}

fn build_switch_track_base(ctx: &SwitchRenderCtx<'_>, on: bool) -> El {
    let track_pill_r = ctx.metrics.track_height * 0.5;
    let mut track_base = el()
        .key("track")
        .size(ctx.metrics.track_width, ctx.metrics.track_height)
        .radius(track_pill_r)
        .token_motion(ctx.motions.color_spring)
        .focus_ring_radius(track_pill_r);

    if ctx.colors.border.a > 0.0 {
        track_base = track_base.border(ctx.eff_theme.hairline_dip(), ctx.colors.border);
    }
    if ctx.colors.use_over_glass_blend && !on && !ctx.use_live_tracker {
        let blend = if ctx.eff_theme.dark {
            FigmaBlendMode::LinearDodge
        } else {
            FigmaBlendMode::LinearBurn
        };
        track_base = apply_vibrant_blend(track_base, ctx.eff_theme, ctx.static_track_fill, blend);
    } else if !ctx.use_live_tracker {
        track_base = track_base.fill(ctx.static_track_fill);
    }

    apply_focus_ring_state(
        track_base,
        ctx.eff_state == ControlState::Focus,
        Some(CAPSULE_RADIUS_DIP),
        ctx.eff_theme,
    )
}

fn append_switch_label_children(
    mut r: El,
    label: Option<String>,
    desc: Option<String>,
    hide_label: bool,
    ctx: &SwitchRenderCtx<'_>,
) -> El {
    let palette = ctx.eff_theme.palette();
    if let Some(l) = label {
        r = r.label(l.clone());
        if !hide_label || desc.is_some() {
            let mut text_col = col().key("content").gap(2.0).shrink().a11y_hidden();
            if !hide_label {
                let style = MacTypography::control_label(ctx.eff_theme.control_size, false);
                let fg = if ctx.enabled {
                    palette.label_primary
                } else {
                    palette.label_tertiary
                };
                text_col = text_col.child(text(l).key("label").font(style).color(fg));
            }
            if let Some(d) = &desc {
                let style = MacTypography::style(
                    crate::tokens::typography::MacTextRole::Subheadline,
                    false,
                );
                text_col = text_col.child(
                    text(d.clone())
                        .key("description")
                        .font(style)
                        .color(palette.label_secondary)
                        .wrap(),
                );
            }
            r = r.child(text_col);
        }
    }
    if let Some(d) = desc {
        r = r.description(d);
    }
    r
}

fn resolve_live_switch_tracker(
    key: Option<&String>,
    ctx: &SwitchRenderCtx<'_>,
    on: bool,
) -> Arc<SwitchLiveTracker> {
    if let Some(k) = key {
        let t = cached_switch_tracker(
            k,
            ctx.rest_rect,
            ctx.clicked_rect,
            on,
            ctx.static_track_fill,
        );
        t.sync_rest(
            ctx.metrics,
            on,
            false,
            ctx.static_track_fill,
            ctx.eff_theme.reduce_motion,
        );
        t
    } else {
        Arc::new(SwitchLiveTracker::new(
            ctx.rest_rect,
            ctx.clicked_rect,
            on,
            ctx.static_track_fill,
        ))
    }
}

fn build_live_switch_track(
    ctx: &SwitchRenderCtx<'_>,
    track_base: El,
    on: bool,
    initial_tracker: &SwitchLiveTracker,
) -> El {
    let idle_knob = make_switch_idle_knob(ctx, ctx.rest_rect)
        .live_rect(initial_tracker.idle_rect.smooth(ctx.motions.motion))
        .live_opacity(initial_tracker.idle_opacity.smooth(ctx.motions.lens_spring));

    let mut track = track_base;
    if ctx.colors.use_over_glass_blend && !on {
        let blend = if ctx.eff_theme.dark {
            FigmaBlendMode::LinearDodge
        } else {
            FigmaBlendMode::LinearBurn
        };
        track = apply_vibrant_blend(track, ctx.eff_theme, ctx.static_track_fill, blend);
    }
    track = track
        .live_fill(initial_tracker.track_fill.smooth(ctx.motions.color_spring))
        .child(idle_knob);
    if !ctx.eff_theme.reduce_transparency {
        let lens_knob = make_switch_lens_knob(ctx, ctx.clicked_rect, 1.0)
            .live_rect(initial_tracker.lens_rect.smooth(ctx.motions.jelly_spring))
            .live_opacity(initial_tracker.lens_opacity.smooth(ctx.motions.lens_spring));
        track = track.child(lens_knob);
    }
    track
}

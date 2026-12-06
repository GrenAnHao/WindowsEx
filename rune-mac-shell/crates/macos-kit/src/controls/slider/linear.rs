//! `MacSlider`: macOS 27 linear slider (`Continuous`, `Ticked`, `CenterBiased`, `CenterBiasedTicked`).

use std::cell::RefCell;
use std::ops::RangeInclusive;
use std::rc::Rc;
use std::sync::Arc;

use rune::{Color, Drag, El, Shadow, Spring, Tx, WheelEvent, col, el, text};

use crate::controls::toggle::kit_knob_idle_fill;
use crate::materials::{
    apply_focus_ring_state, apply_magnify_lens_for_component, apply_vibrant_blend,
};
use crate::motion::MacMotion;
use crate::optical::OpticalComponentKind;
use crate::theme::{ControlState, MacTheme, SurfaceContext};
use crate::tokens::colors::{FigmaBlendMode, over_color, srgb_rgba};
use crate::tokens::sizes::{ControlSize, GLOBAL_HEIGHT, SliderSizeMetrics};
use crate::tokens::typography::MacTypography;

use crate::controls::{effective_state, read_ref, resolved_theme, write_ref};

use super::{
    SliderBinding, SliderLiveTracker, SliderMode, SliderVisualEnv, cached_slider_tracker,
    handle_slider_drag,
};

type BindSliderFn = Box<dyn FnOnce(El, SliderBinding, Arc<SliderLiveTracker>, SliderVisualEnv) -> El>;

struct SliderBuildMetrics {
    sz: ControlSize,
    m: SliderSizeMetrics,
    hit_h: f32,
    bar_h: f32,
    rest_kw: f32,
    rest_kh: f32,
    clicked_kw: f32,
    clicked_kh: f32,
    w: f32,
    travel: f32,
    knob_center_x: f32,
    slider_kind: OpticalComponentKind,
    motion: Spring,
    lens_spring: Spring,
    jelly_spring: Spring,
    track_idle_fill: Color,
    track_pressed_fill: Color,
    active_track_fill: Color,
    fill_color: Color,
    fill_uses_vib_blend: bool,
    track_y: f32,
    track_box_y: f32,
    track_x: f32,
    track_w: f32,
    use_live_tracker: bool,
    lens_active: bool,
    lens_gw: f32,
    lens_gh: f32,
    initial_lens_rect: [f32; 4],
    velocity_stretch: f32,
    lens_expand_scale: f32,
    rubber_limit: f32,
    rubber_coeff: f32,
}

fn resolve_slider_build_metrics(
    slider: &MacSlider,
    b: SliderBinding,
    eff_state: ControlState,
    enabled: bool,
    theme: &MacTheme,
) -> SliderBuildMetrics {
    let sz = theme.control_size;
    let m = SliderSizeMetrics::for_size(sz);
    let hit_h = GLOBAL_HEIGHT.for_size(sz);
    let bar_h = MacSlider::track_height(sz);
    let (rest_kw, rest_kh, clicked_kw, clicked_kh) =
        MacSlider::knob_dimensions_for(m, slider.ticks.is_some());
    let lens_active = eff_state == ControlState::Pressed || (slider.dragging && enabled);

    let w = slider.width.max(rest_kw);
    let travel = if slider.edge_to_edge_scale {
        w
    } else {
        (w - rest_kw).max(0.0)
    };
    let frac = b.frac(b.value);
    let knob_center_x = if slider.edge_to_edge_scale {
        frac * w
    } else {
        rest_kw * 0.5 + frac * travel
    };
    let slider_kind = if slider.center_biased {
        OpticalComponentKind::CenterSlider
    } else {
        OpticalComponentKind::Slider
    };
    let phys = theme.resolve_component_tuning(slider_kind).physics;
    let motion = MacMotion::resolve(
        Spring::new(
            phys.settle_response_s.clamp(0.06, 0.80),
            (1.0 - phys.settle_damping).clamp(0.0, 0.45),
        ),
        theme.reduce_motion,
    );
    let lens_spring = MacMotion::resolve(
        Spring::new(
            phys.press_response_s.clamp(0.05, 0.60),
            (1.0 - phys.press_damping).clamp(0.0, 0.45),
        ),
        theme.reduce_motion,
    );
    let jelly_spring = MacMotion::resolve(
        Spring::new(0.24, (1.0 - phys.jelly_damping).clamp(0.0, 0.72)),
        theme.reduce_motion,
    );

    let over_glass = theme.context == SurfaceContext::OverGlass;
    let base_ink = if theme.dark { Color::WHITE } else { Color::BLACK };

    // `_Tracks - Unfilled (4346:10438)`: Labels/Primary (0.85) × {0.10 Idle, 0.19 Clicked,
    // 0.06 Disabled/Inactive Idle, 0.10 Inactive Disabled}; Over-Glass uses LINEAR_BURN/DODGE.
    let (track_idle_fill, track_pressed_fill) = if theme.reduce_transparency {
        let idle = if theme.dark {
            srgb_rgba(56, 58, 66, 0.97)
        } else {
            srgb_rgba(220, 222, 228, 0.98)
        };
        let pressed = if theme.dark {
            srgb_rgba(74, 76, 86, 0.98)
        } else {
            srgb_rgba(196, 198, 206, 0.98)
        };
        (idle, pressed)
    } else {
        let idle_op = match (slider.window_active, enabled) {
            (true, false) => 0.06,
            (true, true) | (false, _) => 0.10,
        };
        (base_ink.alpha(0.85 * idle_op), base_ink.alpha(0.85 * 0.19))
    };
    let active_track_fill = if lens_active {
        track_pressed_fill
    } else {
        track_idle_fill
    };

    // `_Tracks - Filled (4346:10480)`: Active Content Area `Accents/Blue`, Active Over-Glass
    // `Accents - Vibrant/Blue`, Clicked overlays `0.08` (also activates on click-through in
    // inactive windows, matching Figma `293:1110` / `4348:4625` Inactive+Clicked rows);
    // Inactive Idle & Disabled render neutral `0.85 * 0.06` over the `0.10` track (`221` Light / `60` Dark).
    let (fill_color, fill_uses_vib_blend) = if theme.reduce_transparency {
        let c = if (slider.window_active || lens_active) && enabled {
            theme.accent_color().alpha(0.99)
        } else if theme.dark {
            srgb_rgba(110, 112, 122, 0.97)
        } else {
            srgb_rgba(154, 156, 164, 0.97)
        };
        (c, false)
    } else if (slider.window_active || lens_active) && enabled {
        let base = if over_glass {
            theme.accent.vibrant(theme.dark, theme.high_contrast)
        } else {
            theme.accent_color()
        };
        let c = if lens_active {
            over_color(base_ink.alpha(0.08), base)
        } else {
            base
        };
        (c, false)
    } else {
        (base_ink.alpha(0.85 * 0.06), over_glass)
    };

    let track_y = (hit_h - bar_h) * 0.5;
    let track_box_y = (hit_h - 6.0) * 0.5;
    let (track_x, track_w) = if slider.edge_to_edge_scale {
        let ext = 3.0 - m.track_inset_x;
        (-ext, w + ext * 2.0)
    } else {
        (0.0, w)
    };
    let use_live_tracker = enabled && eff_state == ControlState::Rest;

    // Official `4350:10340` / `4352:10354` `Glass Effect` envelope expands `+1.0 DIP` on all
    // 4 sides around `_Knob Clicked` (`(W+2)×(H+2)`), scaled dynamically by `lens_expand_scale`.
    let exp_mul = (phys.lens_expand_scale / 1.55).clamp(0.82, 1.32);
    let lens_gw = clicked_kw * exp_mul + 2.0;
    let lens_gh = clicked_kh * exp_mul + 2.0;
    let initial_lens_rect = [
        knob_center_x - lens_gw * 0.5,
        (hit_h - lens_gh) * 0.5,
        lens_gw,
        lens_gh,
    ];

    SliderBuildMetrics {
        sz,
        m,
        hit_h,
        bar_h,
        rest_kw,
        rest_kh,
        clicked_kw,
        clicked_kh,
        w,
        travel,
        knob_center_x,
        slider_kind,
        motion,
        lens_spring,
        jelly_spring,
        track_idle_fill,
        track_pressed_fill,
        active_track_fill,
        fill_color,
        fill_uses_vib_blend,
        track_y,
        track_box_y,
        track_x,
        track_w,
        use_live_tracker,
        lens_active,
        lens_gw,
        lens_gh,
        initial_lens_rect,
        velocity_stretch: phys.velocity_stretch,
        lens_expand_scale: phys.lens_expand_scale,
        rubber_limit: phys.rubber_limit,
        rubber_coeff: phys.rubber_coeff,
    }
}

fn build_slider_track_and_fill(
    sm: &SliderBuildMetrics,
    center_biased: bool,
    tracker: &SliderLiveTracker,
    vib_blend: FigmaBlendMode,
    theme: &MacTheme,
) -> (El, El) {
    let over_glass = theme.context == SurfaceContext::OverGlass;
    let mut track = el()
        .key("track")
        .size(sm.track_w, sm.bar_h)
        .absolute(sm.track_x, sm.track_y)
        .radius(sm.bar_h * 0.5)
        .a11y_hidden();

    if over_glass && !theme.reduce_transparency {
        track = apply_vibrant_blend(track, theme, sm.active_track_fill, vib_blend);
        if sm.use_live_tracker {
            track = track.live_fill(tracker.track_fill.smooth(sm.lens_spring));
        }
    } else if sm.use_live_tracker {
        track = track.live_fill(tracker.track_fill.smooth(sm.lens_spring));
    } else {
        track = track.fill(sm.active_track_fill);
    }

    // Single-end square-anchor `r = MIXED` fill for Center-biased sliders (`532:19512`),
    // spanning beneath the `2.0pt` center `Midline` (`mid - 1 .. mid + 1`) so `LINEAR_BURN`
    // blends the midline directly over the active blue fill (`(0, 72, 191)` on `#0088FF`).
    let half_r = sm.bar_h * 0.5;
    let (fill_x, fill_w, fill_corners) = if center_biased {
        let mid = sm.w * 0.5;
        if sm.knob_center_x >= mid + 0.5 {
            let start = (mid - 1.0).max(sm.track_x);
            (
                start,
                (sm.knob_center_x - start)
                    .min(sm.track_x + sm.track_w - start)
                    .max(0.0),
                [0.0, half_r, half_r, 0.0],
            )
        } else if sm.knob_center_x <= mid - 0.5 {
            let end = (mid + 1.0).min(sm.track_x + sm.track_w);
            let left = sm.knob_center_x.max(sm.track_x);
            (left, (end - left).max(0.0), [half_r, 0.0, 0.0, half_r])
        } else {
            (mid, 0.0, [0.0; 4])
        }
    } else {
        (
            sm.track_x,
            (sm.knob_center_x - sm.track_x).clamp(0.0, sm.track_w),
            [half_r; 4],
        )
    };

    let mut fill = el()
        .key("fill")
        .size(fill_w, sm.bar_h)
        .absolute(fill_x, sm.track_y)
        .corners(fill_corners)
        .token_motion(sm.motion)
        .a11y_hidden();
    if sm.fill_uses_vib_blend {
        fill = apply_vibrant_blend(fill, theme, sm.fill_color, vib_blend);
    } else {
        fill = fill.fill(sm.fill_color);
    }
    (track, fill)
}

fn append_center_midline(
    control: El,
    sm: &SliderBuildMetrics,
    enabled: bool,
    window_active: bool,
    vib_blend: FigmaBlendMode,
    theme: &MacTheme,
) -> El {
    let over_glass = theme.context == SurfaceContext::OverGlass;
    let base_ink = if theme.dark { Color::WHITE } else { Color::BLACK };
    let palette = theme.palette();
    let mid_x = (sm.w * 0.5 - 1.0).max(0.0);

    let mut on_track_mid = el()
        .key("center-midline-track")
        .size(2.0, sm.bar_h)
        .absolute(mid_x, sm.track_y)
        .radius(0.0)
        .a11y_hidden();
    if theme.reduce_transparency {
        on_track_mid = on_track_mid.fill(palette.label_secondary.alpha(0.95));
    } else if (window_active || sm.lens_active) && enabled {
        let mid_c = if theme.dark {
            srgb_rgba(0x40, 0x40, 0x40, 1.0)
        } else {
            srgb_rgba(0xBF, 0xBF, 0xBF, 1.0)
        };
        on_track_mid = apply_vibrant_blend(on_track_mid, theme, mid_c, vib_blend);
    } else {
        on_track_mid = on_track_mid.fill(base_ink.alpha(0.85 * 0.17));
    }

    // Sub-track center tick (`293:1110`): `2.0 × 2.0 DIP`, `r = 1.0`, `Labels/Primary * 0.25`
    // aligned on the exact same baseline (`track_box_y + 7.0 + m.tick_spacing`) as regular ticks.
    let sub_tick_y = sm.track_box_y + 7.0 + sm.m.tick_spacing;
    let sub_tick_c = base_ink.alpha(if enabled { 0.85 * 0.25 } else { 0.85 * 0.10 });
    let mut center_tick = el()
        .key("center-midline")
        .size(2.0, 2.0)
        .absolute(mid_x, sub_tick_y)
        .radius(1.0)
        .a11y_hidden();
    if over_glass && !theme.reduce_transparency {
        center_tick = apply_vibrant_blend(center_tick, theme, sub_tick_c, vib_blend);
    } else {
        center_tick = center_tick.fill(sub_tick_c);
    }

    control.child(on_track_mid).child(center_tick)
}

fn append_slider_ticks(
    mut control: El,
    sm: &SliderBuildMetrics,
    slider: &MacSlider,
    enabled: bool,
    vib_blend: FigmaBlendMode,
    theme: &MacTheme,
) -> El {
    let Some(count) = slider.ticks else {
        return control;
    };
    let over_glass = theme.context == SurfaceContext::OverGlass;
    let base_ink = if theme.dark { Color::WHITE } else { Color::BLACK };
    let ticks = count.clamp(2, 25);
    let tick_y = sm.track_box_y + 7.0 + sm.m.tick_spacing;
    let tick_c = base_ink.alpha(if enabled { 0.85 * 0.25 } else { 0.85 * 0.10 });
    let mid_x = sm.w * 0.5 - 1.0;

    for i in 0..ticks {
        let tf = i as f32 / (ticks - 1) as f32;
        let tx = if slider.edge_to_edge_scale {
            tf * sm.w - 1.0
        } else {
            (sm.rest_kw * 0.5 + tf * sm.travel - 1.0).clamp(0.0, sm.w - 2.0)
        };
        // Column 4 (`Center-biased + Ticked`): center position already carries `Tick - Center 2×4`.
        if slider.center_biased && (tx - mid_x).abs() < 0.75 {
            continue;
        }
        let mut dot = el()
            .key(format!("tick-{i}"))
            .size(2.0, 2.0)
            .absolute(tx, tick_y)
            .radius(1.0)
            .a11y_hidden();
        if over_glass && !theme.reduce_transparency {
            dot = apply_vibrant_blend(dot, theme, tick_c, vib_blend);
        } else {
            dot = dot.fill(tick_c);
        }
        control = control.child(dot);
    }
    control
}

fn append_slider_knobs(
    control: El,
    sm: &SliderBuildMetrics,
    tracker: &SliderLiveTracker,
    eff_state: ControlState,
    enabled: bool,
    theme: &MacTheme,
) -> El {
    // Idle solid stadium capsule knob (`16×12..24×20` horizontal or `8×16/10×18` vertical ticked,
    // true circular end-caps `r = min(w,h)/2` with NO continuous-corner egg squishing!)
    // + real 2-pass WGSL `Convex Squircle` `MagnifyLens` (`hollow_shadow = true`).
    let rest_x = sm.knob_center_x - sm.rest_kw * 0.5;
    let rest_y = (sm.hit_h - sm.rest_kh) * 0.5;
    let rest_radius = (sm.rest_kw.min(sm.rest_kh) * 0.5).max(3.0);
    let idle_fill = kit_knob_idle_fill(theme, enabled);
    let idle_fill = if eff_state == ControlState::Hover && enabled {
        over_color(Color::BLACK.alpha(0.04), idle_fill)
    } else {
        idle_fill
    };
    let idle_shadow = Shadow {
        x: 0.0,
        y: 0.5,
        blur: 6.0,
        spread: 0.0,
        color: Color::BLACK.alpha(0.12),
        inset: false,
    };

    let mut idle_knob = el()
        .key("knob")
        .size(sm.rest_kw, sm.rest_kh)
        .absolute(rest_x, rest_y)
        .radius(rest_radius)
        .fill(idle_fill)
        .box_shadow(idle_shadow)
        .token_motion(sm.motion)
        .focus_ring_radius(rest_radius)
        .a11y_hidden();
    if theme.high_contrast || theme.reduce_transparency {
        let ring = if theme.dark {
            Color::BLACK.alpha(0.32)
        } else {
            Color::BLACK.alpha(0.24)
        };
        idle_knob = idle_knob.border(theme.hairline_dip(), ring);
    }
    idle_knob = apply_focus_ring_state(
        idle_knob,
        eff_state == ControlState::Focus,
        Some(rest_radius),
        theme,
    );

    let lens_radius = (sm.lens_gw.min(sm.lens_gh) * 0.5).max(4.0);
    let lens_el = apply_magnify_lens_for_component(
        el().key("knob-lens")
            .size(sm.lens_gw, sm.lens_gh)
            .absolute(sm.initial_lens_rect[0], sm.initial_lens_rect[1])
            .token_motion(sm.jelly_spring)
            .a11y_hidden(),
        theme,
        sm.slider_kind,
        lens_radius,
        1.0,
        true,
        [1.0, 1.0, 0.0, 0.0],
    );

    if sm.use_live_tracker {
        let live_idle = idle_knob.live_opacity(tracker.idle_opacity.smooth(sm.lens_spring));
        let live_lens = lens_el
            .live_rect(tracker.lens_rect.smooth(sm.jelly_spring))
            .live_opacity(tracker.lens_opacity.smooth(sm.lens_spring));
        control.child(live_idle).child(live_lens)
    } else if sm.lens_active {
        control.child(lens_el)
    } else {
        control.child(idle_knob)
    }
}

/// Official macOS 27 linear slider supporting orthogonal `center_biased` + `ticks` (all 4 official
/// columns) and real 3-layer WGSL `MagnifyLens` convex squircle refraction.
pub struct MacSlider {
    key: String,
    value: f32,
    range: RangeInclusive<f32>,
    step: f32,
    center_biased: bool,
    ticks: Option<usize>,
    width: f32,
    label: Option<String>,
    hide_label: bool,
    value_text: Option<String>,
    size: Option<ControlSize>,
    context: Option<SurfaceContext>,
    state: ControlState,
    disabled: bool,
    window_active: bool,
    dragging: bool,
    edge_to_edge_scale: bool,
    bind: Option<BindSliderFn>,
}

impl MacSlider {
    pub fn new(key: impl Into<String>, value: f32) -> Self {
        Self {
            key: key.into(),
            value,
            range: 0.0..=1.0,
            step: 0.0,
            center_biased: false,
            ticks: None,
            width: 180.0,
            label: None,
            hide_label: false,
            value_text: None,
            size: None,
            context: None,
            state: ControlState::Rest,
            disabled: false,
            window_active: true,
            dragging: false,
            edge_to_edge_scale: false,
            bind: None,
        }
    }

    pub fn range(mut self, range: RangeInclusive<f32>) -> Self {
        self.range = range;
        self
    }

    pub fn step(mut self, step: f32) -> Self {
        self.step = step;
        self
    }

    /// Sets mode using the [`SliderMode`] shorthand (`Continuous`, `Ticked`, `CenterBiased`, or
    /// `CenterBiasedTicked`). For orthogonal composition, also see [`Self::center_biased`] and
    /// [`Self::ticks`].
    pub fn mode(mut self, mode: SliderMode) -> Self {
        self.center_biased = mode.is_center_biased();
        self.ticks = mode.tick_count();
        self
    }

    /// Enables or disables bidirectional center-zero anchoring (orthogonal to [`Self::ticks`]).
    pub fn center_biased(mut self, center_biased: bool) -> Self {
        self.center_biased = center_biased;
        self
    }

    /// Sets or clears tick marks below the track (orthogonal to [`Self::center_biased`]).
    /// When `Some(count)`, Mini/Small automatically adopt vertical ticked capsules (`8×16`, `10×18`).
    pub fn ticks(mut self, ticks: Option<usize>) -> Self {
        self.ticks = ticks;
        self
    }

    /// Convenience shorthand for `.ticks(Some(count))`.
    pub fn tick_count(mut self, count: usize) -> Self {
        self.ticks = Some(count);
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = if width.is_finite() {
            width.max(40.0)
        } else {
            180.0
        };
        self
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn hide_label(mut self) -> Self {
        self.hide_label = true;
        self
    }

    pub fn value_text(mut self, text: impl Into<String>) -> Self {
        self.value_text = Some(text.into());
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

    /// Engages the `GlassTier::MagnifyLens` pressed/dragged knob swell (`!done` from `on_change`).
    pub fn dragging(mut self, dragging: bool) -> Self {
        self.dragging = dragging;
        self
    }

    /// Enables exact Figma `293:1110` edge-to-edge `[0..width]` knob-center & tick span with
    /// `[-3 + track_inset_x .. width + 3 - track_inset_x]` track overhang (used by 1:1 Figma
    /// alignment benches while keeping standard layout-contained padding by default).
    pub fn edge_to_edge_scale(mut self, enabled: bool) -> Self {
        self.edge_to_edge_scale = enabled;
        self
    }

    pub fn on_change<S: 'static>(self, f: impl Fn(&mut S, f32, bool) + 'static) -> Self {
        self.on_change_tx(move |s: &mut S, value, done, _| f(s, value, done))
    }

    pub fn on_change_tx<S: 'static>(
        mut self,
        f: impl Fn(&mut S, f32, bool, &mut Tx) + 'static,
    ) -> Self {
        let f = Rc::new(f);
        self.bind = Some(Box::new(
            move |el_in: El,
                  b: SliderBinding,
                  tracker: Arc<SliderLiveTracker>,
                  vis: SliderVisualEnv| {
                let live = Rc::new(RefCell::new(b.value));
                let (f_drag, live_drag) = (Rc::clone(&f), Rc::clone(&live));
                let node = el_in.on_drag(move |s: &mut S, d: &mut Drag, tx: &mut Tx| {
                    handle_slider_drag(b, &live_drag, &tracker, vis, d, tx, |v, done, tx| {
                        f_drag(s, v, done, tx)
                    });
                });
                let (f_step, live_step) = (Rc::clone(&f), Rc::clone(&live));
                let node = node.on_step(move |s: &mut S, delta: i32, tx: &mut Tx| {
                    let next = b.step_by(read_ref(&live_step), delta);
                    write_ref(&live_step, next);
                    f_step(s, next, true, tx);
                });
                let (f_limit, live_limit) = (Rc::clone(&f), Rc::clone(&live));
                let node = node.on_step_limit(move |s: &mut S, to_max: bool, tx: &mut Tx| {
                    let next = if to_max { b.max } else { b.min };
                    write_ref(&live_limit, next);
                    f_limit(s, next, true, tx);
                });
                let (f_set, live_set) = (Rc::clone(&f), Rc::clone(&live));
                let node = node.on_set_value(move |s: &mut S, target: f64, tx: &mut Tx| {
                    let next = b.value_from_a11y(read_ref(&live_set), target);
                    write_ref(&live_set, next);
                    f_set(s, next, true, tx);
                });
                // Hover wheel micro-stepping (`interactions.md` §1.3).
                let (f_wheel, live_wheel) = (Rc::clone(&f), Rc::clone(&live));
                node.on_wheel(move |s: &mut S, ev: WheelEvent, tx: &mut Tx| {
                    let primary = if ev.dx.abs() > ev.dy.abs() {
                        ev.dx
                    } else {
                        -ev.dy
                    };
                    if primary.abs() < 0.01 {
                        return false;
                    }
                    let delta = if primary > 0.0 { 1 } else { -1 };
                    let next = b.step_by(read_ref(&live_wheel), delta);
                    write_ref(&live_wheel, next);
                    f_wheel(s, next, true, tx);
                    true
                })
            },
        ));
        self
    }

    /// Official macOS 27 linear slider track height (`VariableID:512:2985`): `[4, 4, 4, 6, 6]`.
    #[inline]
    pub const fn track_height(size: ControlSize) -> f32 {
        match size {
            ControlSize::Mini | ControlSize::Small | ControlSize::Medium => 4.0,
            ControlSize::Large | ControlSize::ExtraLarge => 6.0,
        }
    }

    /// Returns `(rest_w, rest_h, clicked_w, clicked_h)` from official macOS 27 `SliderSizeMetrics`.
    #[inline]
    pub fn knob_dimensions(metrics: SliderSizeMetrics, mode: SliderMode) -> (f32, f32, f32, f32) {
        Self::knob_dimensions_for(metrics, mode.tick_count().is_some())
    }

    /// Orthogonal helper returning `(rest_w, rest_h, clicked_w, clicked_h)` for `has_ticks`.
    #[inline]
    pub const fn knob_dimensions_for(
        metrics: SliderSizeMetrics,
        has_ticks: bool,
    ) -> (f32, f32, f32, f32) {
        if has_ticks {
            (
                metrics.ticked_width,
                metrics.ticked_height,
                metrics.ticked_clicked_width,
                metrics.ticked_clicked_height,
            )
        } else {
            (
                metrics.knob_width,
                metrics.knob_height,
                metrics.knob_clicked_width,
                metrics.knob_clicked_height,
            )
        }
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let eff_theme = resolved_theme(theme, self.size, self.context);
        let eff_state = effective_state(self.state, self.disabled);
        let enabled = eff_state != ControlState::Disabled;
        let palette = eff_theme.palette();

        let pre_sz = eff_theme.control_size;
        let (rest_kw, _, _, _) =
            Self::knob_dimensions_for(SliderSizeMetrics::for_size(pre_sz), self.ticks.is_some());
        let b = SliderBinding::new(
            self.value,
            self.range.clone(),
            self.step,
            self.center_biased,
            self.ticks,
            rest_kw,
        );
        let sm = resolve_slider_build_metrics(&self, b, eff_state, enabled, &eff_theme);

        let tracker = cached_slider_tracker(&self.key, sm.initial_lens_rect, sm.active_track_fill);
        tracker.sync_rest(
            sm.initial_lens_rect,
            sm.lens_active,
            sm.active_track_fill,
            eff_theme.reduce_motion,
        );

        let vib_blend = if eff_theme.dark {
            FigmaBlendMode::LinearDodge
        } else {
            FigmaBlendMode::LinearBurn
        };
        let (track, fill) =
            build_slider_track_and_fill(&sm, self.center_biased, &tracker, vib_blend, &eff_theme);

        let mut control = el()
            .key(self.key.clone())
            .role("slider")
            .range_value(f64::from(b.value), b.min64(), b.max64())
            .size(sm.w, sm.hit_h)
            .token_motion(sm.motion)
            .child(track)
            .child(fill);

        if b.kbd_step > 0.0 {
            control = control.range_step(b.kbd_step);
        }
        if self.center_biased {
            control = append_center_midline(
                control,
                &sm,
                enabled,
                self.window_active,
                vib_blend,
                &eff_theme,
            );
        }
        control = append_slider_ticks(control, &sm, &self, enabled, vib_blend, &eff_theme);
        control = append_slider_knobs(control, &sm, &tracker, eff_state, enabled, &eff_theme);

        if let Some(l) = &self.label {
            control = control.label(l.clone());
        }
        if let Some(vt) = self.value_text {
            control = control.a11y_value(vt);
        }
        if !enabled {
            control = control.focusable(false).disabled(true);
        } else {
            control = control.focusable(true).disabled(false);
            let vis_env = SliderVisualEnv {
                rest_kw: sm.rest_kw,
                clicked_kw: sm.clicked_kw,
                clicked_kh: sm.clicked_kh,
                hit_h: sm.hit_h,
                edge_to_edge: self.edge_to_edge_scale,
                track_idle_fill: sm.track_idle_fill,
                track_pressed_fill: sm.track_pressed_fill,
                reduce_motion: eff_theme.reduce_motion,
                velocity_stretch: sm.velocity_stretch,
                lens_expand_scale: sm.lens_expand_scale,
                rubber_limit: sm.rubber_limit,
                rubber_coeff: sm.rubber_coeff,
            };
            if let Some(bind) = self.bind {
                control = bind(control, b, tracker, vis_env);
            } else {
                let live_preview = Rc::new(RefCell::new(b.value));
                control = control.on_drag_any(move |d: &mut Drag, tx: &mut Tx| {
                    handle_slider_drag(b, &live_preview, &tracker, vis_env, d, tx, |_, _, _| {});
                });
            }
        }

        match (self.label, self.hide_label) {
            (Some(l), false) => col()
                .key(format!("{}-field", self.key))
                .gap(4.0)
                .items_start()
                .child(
                    text(l)
                        .key("label")
                        .font(MacTypography::control_label(sm.sz, false))
                        .color(if enabled {
                            palette.label_primary
                        } else {
                            palette.label_tertiary
                        })
                        .a11y_hidden(),
                )
                .child(control),
            _ => control,
        }
    }
}

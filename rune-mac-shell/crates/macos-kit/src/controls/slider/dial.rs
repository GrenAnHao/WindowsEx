//! `MacDial` & `MacDialInteraction`: circular rotary dial (`121:12063`) and vertical linear drag.

use std::cell::RefCell;
use std::f32::consts::{FRAC_PI_2, TAU};
use std::ops::RangeInclusive;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use rune::{Color, Drag, El, Live, Phase, Spring, Tx, WheelEvent, col, el, text};

use crate::interaction::{PointerSession, Spring1D, rubber_band};
use crate::materials::{apply_focus_ring_state, apply_vibrant_blend};
use crate::motion::{MacMotion, SPRING_SLIDER_MAGNIFY};
use crate::theme::{ControlState, MacTheme, SurfaceContext};
use crate::tokens::colors::{FigmaBlendMode, srgb_rgba};
use crate::tokens::sizes::{
    CAPSULE_RADIUS_DIP, ControlSize, DIAL_KNOB_HEIGHT, DIAL_KNOB_INSET, GLOBAL_HEIGHT,
};
use crate::tokens::typography::{MacTextStyleExt, MacTypography};

use crate::controls::{effective_state, read_ref, resolved_theme, write_ref};

use super::{
    DIAL_DRAG_RANGE_PX, DIAL_FINE_SCRUB_SCALE, DIAL_MAX_ANGLE_DEG, DIAL_MIN_ANGLE_DEG,
    DIAL_PIP_WIDTH_DIP, DIAL_RUBBER_BAND_MAX_DEG, SliderBinding,
};

/// Stateful macOS 27 vertical linear drag physics controller for [`MacDial`] (`interactions.md` §1.3):
/// - Dragging UP increases value, dragging DOWN decreases value (`150px` full range).
/// - `Shift` scales sensitivity to `0.2x`.
/// - Hard stops at `-135°..+135°` with `±6°` asymptotic rubber-band damping (zero bottom dead-zone jump).
#[derive(Clone, Debug)]
pub struct MacDialInteraction {
    pub session: PointerSession,
    pub angle_overshoot: Spring1D,
    start_frac: f32,
    current_frac: f32,
    anchor_y: f32,
    anchor_frac: f32,
    last_shift: bool,
    wrap: bool,
}

impl MacDialInteraction {
    pub fn new(initial_frac: f32, wrap: bool) -> Self {
        let f = initial_frac.clamp(0.0, 1.0);
        Self {
            session: PointerSession::new(),
            angle_overshoot: Spring1D::interactive(0.0),
            start_frac: f,
            current_frac: f,
            anchor_y: 0.0,
            anchor_frac: f,
            last_shift: false,
            wrap,
        }
    }

    pub fn pointer_down(&mut self, pos: [f32; 2], current_frac: f32, shift: bool) {
        let f = current_frac.clamp(0.0, 1.0);
        self.session.begin(pos);
        self.start_frac = f;
        self.current_frac = f;
        self.anchor_y = pos[1];
        self.anchor_frac = f;
        self.last_shift = shift;
        self.angle_overshoot.snap(0.0);
    }

    /// Updates vertical drag at `pos`, returning `(logical_frac, visual_angle_deg)`.
    pub fn pointer_move(
        &mut self,
        pos: [f32; 2],
        shift: bool,
        reduce_motion: bool,
    ) -> (f32, f32) {
        self.session.update(pos, true);
        if shift != self.last_shift {
            self.anchor_y = pos[1];
            self.anchor_frac = self.current_frac;
            self.last_shift = shift;
        }
        let scale = if shift { DIAL_FINE_SCRUB_SCALE } else { 1.0 };
        let dy_up = self.anchor_y - pos[1];
        let raw_frac = self.anchor_frac + (dy_up * scale) / DIAL_DRAG_RANGE_PX;

        if self.wrap {
            self.current_frac = raw_frac.rem_euclid(1.0);
            self.angle_overshoot.snap(0.0);
            return (self.current_frac, self.current_frac * 360.0);
        }

        let clamped = raw_frac.clamp(0.0, 1.0);
        self.current_frac = clamped;
        let overshoot_deg = if reduce_motion {
            0.0
        } else if raw_frac < 0.0 {
            let over_deg = (-raw_frac) * (DIAL_MAX_ANGLE_DEG - DIAL_MIN_ANGLE_DEG);
            -rubber_band(over_deg, DIAL_RUBBER_BAND_MAX_DEG, 0.35)
        } else if raw_frac > 1.0 {
            let over_deg = (raw_frac - 1.0) * (DIAL_MAX_ANGLE_DEG - DIAL_MIN_ANGLE_DEG);
            rubber_band(over_deg, DIAL_RUBBER_BAND_MAX_DEG, 0.35)
        } else {
            0.0
        };
        self.angle_overshoot.snap(overshoot_deg);
        (clamped, self.visual_angle_deg())
    }

    pub fn pointer_up(&mut self, cancelled: bool, reduce_motion: bool) -> f32 {
        if cancelled {
            self.session.cancel();
            self.current_frac = self.start_frac;
        } else {
            let pos = self.session.current_pos();
            self.session.end(pos, true);
        }
        self.angle_overshoot
            .set_target_with_motion(0.0, reduce_motion);
        self.current_frac
    }

    #[inline]
    pub fn visual_angle_deg(&self) -> f32 {
        MacDial::angle_deg_for_frac(self.current_frac, self.wrap) + self.angle_overshoot.value()
    }

    pub fn step(&mut self, dt: f32, reduce_motion: bool) -> f32 {
        self.angle_overshoot.step_with_motion(dt, reduce_motion);
        self.visual_angle_deg()
    }
}

struct DialLiveTracker {
    rotation: Live<f32>,
    interaction: Mutex<MacDialInteraction>,
}

impl DialLiveTracker {
    fn new(angle_rad: f32, frac: f32, wrap: bool) -> Self {
        Self {
            rotation: Live::new(angle_rad),
            interaction: Mutex::new(MacDialInteraction::new(frac, wrap)),
        }
    }
}

type BindDialFn = Box<dyn FnOnce(El, SliderBinding, Arc<DialLiveTracker>, bool, bool) -> El>;

fn style_dial_surface(
    mut dial: El,
    diameter: f32,
    radius: f32,
    eff_state: ControlState,
    theme: &MacTheme,
) -> El {
    let base_ink = if theme.dark { Color::WHITE } else { Color::BLACK };
    let burn_or_dodge = if theme.dark {
        FigmaBlendMode::LinearDodge
    } else {
        FigmaBlendMode::LinearBurn
    };

    if theme.reduce_transparency {
        let matte = match (theme.dark, eff_state) {
            (true, ControlState::Pressed) => srgb_rgba(78, 80, 90, 0.98),
            (true, ControlState::Hover) => srgb_rgba(64, 66, 75, 0.98),
            (true, ControlState::Disabled) => srgb_rgba(44, 46, 52, 0.95),
            (true, _) => srgb_rgba(54, 56, 64, 0.97),
            (false, ControlState::Pressed) => srgb_rgba(198, 200, 208, 0.98),
            (false, ControlState::Hover) => srgb_rgba(216, 218, 224, 0.98),
            (false, ControlState::Disabled) => srgb_rgba(232, 234, 238, 0.95),
            (false, _) => srgb_rgba(224, 226, 232, 0.97),
        };
        dial = dial
            .fill(matte)
            .border(theme.hairline_dip(), base_ink.alpha(0.28));
    } else if theme.context == SurfaceContext::OverGlass {
        // Official `Dial (121:12063)` Over-Glass: ZERO `apply_liquid_glass`, ZERO drop shadow.
        // Exact dual blend: `OVERLAY` (`0.12` / `0.06` Disabled) + `LINEAR_BURN/DODGE`
        // (`0.07` Idle, `0.13` Clicked, `0.03` Disabled).
        let (ov_a, bd_a) = match eff_state {
            ControlState::Disabled => (0.06, 0.03),
            ControlState::Pressed => (0.12, 0.13),
            ControlState::Hover => (0.12, 0.10),
            _ => (0.12, 0.07),
        };
        dial = apply_vibrant_blend(dial, theme, base_ink.alpha(ov_a), FigmaBlendMode::Overlay);
        let inner_blend = apply_vibrant_blend(
            el().key("dial-blend")
                .size(diameter, diameter)
                .absolute(0.0, 0.0)
                .radius(radius)
                .a11y_hidden(),
            theme,
            base_ink.alpha(bd_a),
            burn_or_dodge,
        );
        dial = dial.child(inner_blend);
    } else if eff_state == ControlState::Disabled {
        // Official Content Area Disabled (`4350:9305`): `OVERLAY(0.06)` + `LINEAR_BURN/DODGE(0.03)`.
        dial = apply_vibrant_blend(dial, theme, base_ink.alpha(0.06), FigmaBlendMode::Overlay);
        let inner_blend = apply_vibrant_blend(
            el().key("dial-blend")
                .size(diameter, diameter)
                .absolute(0.0, 0.0)
                .radius(radius)
                .a11y_hidden(),
            theme,
            base_ink.alpha(0.03),
            burn_or_dodge,
        );
        dial = dial.child(inner_blend);
    } else {
        // Official Content Area (`4350:9311` Idle `0.08`, `4350:9308` Clicked `0.16`).
        let alpha = match eff_state {
            ControlState::Pressed => 0.16,
            ControlState::Hover => 0.11,
            _ => 0.08,
        };
        dial = dial.fill(base_ink.alpha(alpha));
        if eff_state == ControlState::Rest {
            dial = dial
                .hover(base_ink.alpha(0.03))
                .press(base_ink.alpha(0.08));
        }
    }

    if theme.high_contrast && !theme.reduce_transparency {
        dial = dial.border(theme.hairline_dip(), base_ink.alpha(0.45));
    }

    apply_focus_ring_state(dial, eff_state == ControlState::Focus, Some(radius), theme)
}

fn build_dial_rotor(
    diameter: f32,
    enabled: bool,
    window_active: bool,
    tracker: &DialLiveTracker,
    motion: Spring,
    theme: &MacTheme,
) -> El {
    let sz = theme.control_size;
    let palette = theme.palette();
    let pip_h = DIAL_KNOB_HEIGHT.for_size(sz);
    let pip_inset = DIAL_KNOB_INSET.for_size(sz);
    // Continuous arbitrary-angle radial indicator pip (`Knob`, constant `2.0 DIP` width,
    // `DIAL_KNOB_HEIGHT`, `DIAL_KNOB_INSET`, `r = 1000`, zero 0°/90° snapping!).
    let pip_fill = if !enabled {
        palette.label_tertiary
    } else if window_active {
        palette.label_primary
    } else {
        palette.label_secondary
    };
    let pip_x = (diameter - DIAL_PIP_WIDTH_DIP) * 0.5;
    let pip = el()
        .key("dial-pip")
        .size(DIAL_PIP_WIDTH_DIP, pip_h)
        .absolute(pip_x, pip_inset)
        .radius(CAPSULE_RADIUS_DIP)
        .fill(pip_fill)
        .a11y_hidden();
    el().key("dial-rotor")
        .size(diameter, diameter)
        .absolute(0.0, 0.0)
        .origin(0.5, 0.5)
        .live_rotation(tracker.rotation.smooth(motion))
        .a11y_hidden()
        .child(pip)
}

fn wrap_dial_with_label(
    dial: El,
    key: String,
    visible_label: Option<String>,
    external_value: Option<El>,
    enabled: bool,
    theme: &MacTheme,
) -> El {
    let palette = theme.palette();
    if visible_label.is_some() || external_value.is_some() {
        let mut wrap = col()
            .key(format!("{key}-wrap"))
            .gap(3.0)
            .items_center()
            .child(dial);
        if let Some(val_node) = external_value {
            wrap = wrap.child(val_node);
        }
        if let Some(l) = visible_label {
            wrap = wrap.child(
                text(l)
                    .key("label")
                    .font(MacTypography::control_label(ControlSize::Small, false))
                    .color(if enabled {
                        palette.label_secondary
                    } else {
                        palette.label_tertiary
                    })
                    .a11y_hidden(),
            );
        }
        wrap
    } else {
        dial
    }
}

/// Official macOS 27 circular rotary dial (`Dial (Circular Slider) 121:12063`):
/// - Exact diameters `16 / 20 / 24 / 28 / 36 DIP` (`GLOBAL_HEIGHT`)
/// - Zero internal tick dots
/// - Shadowless Over-Glass `OVERLAY + LINEAR_BURN / LINEAR_DODGE`
/// - Constant `2.0 DIP` width continuously rotated radial indicator pip
/// - Vertical linear drag (`150px` full range, `Shift` `0.2x`, `-135°..+135°` hard stops + `±6°` rubber-band)
pub struct MacDial {
    key: String,
    value: f32,
    range: RangeInclusive<f32>,
    step: f32,
    wrap: bool,
    diameter: Option<f32>,
    show_value: bool,
    label: Option<String>,
    hide_label: bool,
    size: Option<ControlSize>,
    context: Option<SurfaceContext>,
    state: ControlState,
    disabled: bool,
    window_active: bool,
    bind: Option<BindDialFn>,
}

impl MacDial {
    pub fn new(key: impl Into<String>, value: f32) -> Self {
        Self {
            key: key.into(),
            value,
            range: 0.0..=360.0,
            step: 1.0,
            wrap: false,
            diameter: None,
            show_value: false,
            label: None,
            hide_label: false,
            size: None,
            context: None,
            state: ControlState::Rest,
            disabled: false,
            window_active: true,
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

    pub fn wrap(mut self, wrap: bool) -> Self {
        self.wrap = wrap;
        self
    }

    pub fn diameter(mut self, diameter: f32) -> Self {
        self.diameter = diameter.is_finite().then_some(diameter.clamp(12.0, 140.0));
        self
    }

    pub fn show_value(mut self, show: bool) -> Self {
        self.show_value = show;
        self
    }

    /// Retained for builder compatibility; macOS 27 `Dial (121:12063)` has zero internal tick dots.
    pub fn tick_count(self, _count: usize) -> Self {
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

    /// Official macOS 27 `Dial (Circular Slider)` diameter (`Global/Height VariableID:465:61`):
    /// `16 / 20 / 24 / 28 / 36 DIP`.
    #[inline]
    pub const fn official_diameter(size: ControlSize) -> f32 {
        GLOBAL_HEIGHT.for_size(size)
    }

    /// Maps normalized fraction `[0.0, 1.0]` to continuous clockwise degrees from 12 o'clock:
    /// `-135°..+135°` with hard stops when `!wrap`, or `0°..360°` when `wrap`.
    #[inline]
    pub fn angle_deg_for_frac(frac: f32, wrap: bool) -> f32 {
        let f = frac.clamp(0.0, 1.0);
        if wrap {
            f * 360.0
        } else {
            DIAL_MIN_ANGLE_DEG + f * (DIAL_MAX_ANGLE_DEG - DIAL_MIN_ANGLE_DEG)
        }
    }

    /// Maps local pointer `(x, y)` inside a `diameter × diameter` box to `[0.0, 1.0]` clockwise
    /// from 12 o'clock (retained for callers computing angular coordinates).
    pub fn fraction_from_point(x: f32, y: f32, diameter: f32) -> f32 {
        let half = diameter * 0.5;
        let dx = x - half;
        let dy = y - half;
        if dx.abs() < 1e-4 && dy.abs() < 1e-4 {
            return 0.0;
        }
        let angle = dy.atan2(dx) + FRAC_PI_2;
        let normalized = angle.rem_euclid(TAU) / TAU;
        normalized.clamp(0.0, 1.0)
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
                  tracker: Arc<DialLiveTracker>,
                  wrap: bool,
                  reduce_motion: bool| {
                let live = Rc::new(RefCell::new(b.value));
                let (f_drag, live_drag) = (Rc::clone(&f), Rc::clone(&live));
                let node = el_in.on_drag(move |s: &mut S, d: &mut Drag, tx: &mut Tx| {
                    let shift = tx.mods().shift;
                    let mut inter = tracker
                        .interaction
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    match d.phase {
                        Phase::Down => {
                            let pre = read_ref(&live_drag);
                            d.data = pre;
                            inter.pointer_down([d.x, d.y], b.frac(pre), shift);
                            tx.live_only();
                        }
                        Phase::Move => {
                            let (frac, visual_deg) =
                                inter.pointer_move([d.x, d.y], shift, reduce_motion);
                            let next = b.value_for_frac(frac, !shift);
                            write_ref(&live_drag, next);
                            tracker.rotation.snap(visual_deg.to_radians());
                            tx.instant();
                            f_drag(s, next, false, tx);
                        }
                        Phase::Up => {
                            let frac = inter.pointer_up(d.cancelled(), reduce_motion);
                            let next = if d.cancelled() {
                                d.data
                            } else {
                                b.value_for_frac(frac, !shift)
                            };
                            write_ref(&live_drag, next);
                            let settled_rad =
                                MacDial::angle_deg_for_frac(b.frac(next), wrap).to_radians();
                            if reduce_motion {
                                tracker.rotation.snap(settled_rad);
                            } else {
                                tracker.rotation.set(settled_rad);
                            }
                            f_drag(s, next, true, tx);
                        }
                    }
                });

                let (f_step, live_step) = (Rc::clone(&f), Rc::clone(&live));
                let node = node.on_step(move |s: &mut S, delta: i32, tx: &mut Tx| {
                    let cur = read_ref(&live_step);
                    let next = if wrap && b.span64() > 0.0 && b.kbd_step > 0.0 {
                        let raw = f64::from(cur) + f64::from(delta) * b.kbd_step;
                        let wrapped = (raw - b.min64()).rem_euclid(b.span64()) + b.min64();
                        b.snap(wrapped, true)
                    } else {
                        b.step_by(cur, delta)
                    };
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
                let (f_wheel, live_wheel) = (Rc::clone(&f), Rc::clone(&live));
                node.on_wheel(move |s: &mut S, ev: WheelEvent, tx: &mut Tx| {
                    if ev.dy.abs() < 0.01 {
                        return false;
                    }
                    let delta = if ev.dy < 0.0 { 1 } else { -1 };
                    let next = b.step_by(read_ref(&live_wheel), delta);
                    write_ref(&live_wheel, next);
                    f_wheel(s, next, true, tx);
                    true
                })
            },
        ));
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let eff_theme = resolved_theme(theme, self.size, self.context);
        let eff_state = effective_state(self.state, self.disabled);
        let enabled = eff_state != ControlState::Disabled;
        let palette = eff_theme.palette();
        let sz = eff_theme.control_size;

        let diameter = self.diameter.unwrap_or_else(|| Self::official_diameter(sz));
        let pip_h = DIAL_KNOB_HEIGHT.for_size(sz);
        let b = SliderBinding::new(self.value, self.range, self.step, false, None, pip_h);
        let frac = b.frac(b.value);
        let angle_rad = Self::angle_deg_for_frac(frac, self.wrap).to_radians();
        let radius = diameter * 0.5;
        let motion = MacMotion::resolve(SPRING_SLIDER_MAGNIFY, eff_theme.reduce_motion);

        let tracker = Arc::new(DialLiveTracker::new(angle_rad, frac, self.wrap));

        let mut dial = el()
            .key(self.key.clone())
            .role("slider")
            .range_value(f64::from(b.value), b.min64(), b.max64())
            .size(diameter, diameter)
            .radius(radius)
            .focus_ring_radius(radius)
            .token_motion(motion);

        dial = style_dial_surface(dial, diameter, radius, eff_state, &eff_theme);
        dial = dial.child(build_dial_rotor(
            diameter,
            enabled,
            self.window_active,
            &tracker,
            motion,
            &eff_theme,
        ));

        // Place inline numeric readout inside the face ONLY on oversized custom dials (`>= 44pt`);
        // on all 5 official macOS 27 sizes (`16..36pt`), render the tabular readout cleanly beneath
        // the dial face so it never collides with the rotating `2.0pt` radial indicator pip.
        let value_el = if self.show_value {
            let style = MacTypography::control_label(ControlSize::Mini, true).tabular_nums();
            Some(
                text(format!("{:.0}", b.value))
                    .key("dial-value")
                    .font(style)
                    .color(palette.label_secondary)
                    .a11y_hidden(),
            )
        } else {
            None
        };
        let mut external_value: Option<El> = None;
        if let Some(val_node) = value_el {
            if diameter >= 44.0 {
                dial = dial.center().child(val_node);
            } else {
                external_value = Some(val_node);
            }
        }

        if let Some(l) = &self.label {
            dial = dial.label(l.clone());
        }
        if !enabled {
            dial = dial.focusable(false).disabled(true);
        } else {
            dial = dial.focusable(true).disabled(false);
            if let Some(bind) = self.bind {
                dial = bind(dial, b, tracker, self.wrap, eff_theme.reduce_motion);
            }
        }

        let visible_label = if self.hide_label { None } else { self.label };
        wrap_dial_with_label(dial, self.key, visible_label, external_value, enabled, &eff_theme)
    }
}

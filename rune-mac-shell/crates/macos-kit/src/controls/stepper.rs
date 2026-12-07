//! macOS 27.0.2 `MacStepper` supporting ALL 3 official layouts:
//! `NoField` (`20×24` at Medium), `InsideField` (`62×24` at Medium), and `OutsideField` (`66×24` at Medium).
//!
//! Enforces `track-2-glass-controls.md` & `interactions.md` §1.5:
//! - `InsideField` rocker uses mixed corners `[0, r, r, 0]` (square left flush against field,
//!   rounded right) with zero redundant vertical divider.
//! - Split `ClickedUp` / `ClickedDown` independent half-block shading (`0.08` rest / `0.16` pressed
//!   half only / `0.04` disabled) with zero outer stroke and `14 × 1.0 r = 10` capsule divider.
//! - Full `STEPPER_FONT_SIZE` (`8 / 9 / 12 / 12 / 12 pt`, no `11.0` clamp) chevrons.
//! - Integrated [`HoldRepeater`] (`400ms -> 90ms -> 1500ms/35ms` turbo, pausing outside hit zone)
//!   and vertical `8px`-per-step drag scrubbing with Escape restore.

use std::cell::RefCell;
use std::ops::RangeInclusive;
use std::rc::Rc;
use std::time::{Duration, Instant};

use rune::{Align, Color, Drag, El, Icon, Phase, Tx, col, el, icon, row, text};

use crate::icons::MacIcon;
use crate::interaction::{
    HOLD_INITIAL_DELAY_MS, HOLD_REPEAT_INTERVAL_MS, HOLD_TURBO_INTERVAL_MS,
    HOLD_TURBO_THRESHOLD_MS, HoldRepeater, PointerSession,
};
use crate::materials::{apply_focus_ring_state, apply_vibrant_blend};
use crate::motion::{MacMotion, SPRING_CONTROL};
use crate::theme::{ControlState, MacTheme, SurfaceContext};
use crate::tokens::colors::{FigmaBlendMode, srgb_rgba};
use crate::tokens::sizes::{
    ControlSize, GLOBAL_HEIGHT, STEPPER_FONT_SIZE, STEPPER_INSIDE_FIELD_W_DIP,
    STEPPER_NO_FIELD_W_DIP, STEPPER_OUTSIDE_FIELD_W_DIP, STEPPER_RADIUS, STEPPER_SEPARATOR_WIDTH,
    STEPPER_WIDTH,
};
use crate::tokens::typography::{MacTextStyleExt, MacTypography};

use super::{effective_state, read_ref, resolved_theme, write_ref};

/// Vertical drag distance (px) per discrete stepper increment/decrement (`interactions.md` §1.5).
pub const STEPPER_DRAG_PX_PER_STEP: f32 = 8.0;

/// Official macOS 27 `Steppers` layout modes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum StepperLayout {
    /// Standalone dual up/down rocker (`20×24` at Medium).
    NoField,
    /// Numeric field with centered text and stepper embedded inside trailing edge (`62×24` at Medium).
    #[default]
    InsideField,
    /// Separate centered numeric field + 4pt gap + stepper rocker (`66×24` at Medium).
    OutsideField,
}

/// Independent upper (`+`) vs lower (`-`) half-press state for [`MacStepper`] (`538:13251 / 13265`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum StepperPressPart {
    #[default]
    None,
    Up,
    Down,
}

/// Stateful macOS 27 interaction controller for [`MacStepper`] combining [`HoldRepeater`]
/// (`400ms -> 90ms -> 35ms`) and vertical `8px`-per-step drag scrubbing (`interactions.md` §1.5).
#[derive(Clone, Debug, Default)]
pub struct MacStepperInteraction {
    pub session: PointerSession,
    pub repeater: HoldRepeater,
    active_part: StepperPressPart,
    scrubbing: bool,
    last_scrub_steps: i32,
    start_y: f32,
}

impl MacStepperInteraction {
    pub fn new() -> Self {
        Self::default()
    }

    /// Currently active pressed rocker half (`Up`, `Down`, or `None`).
    #[inline]
    pub const fn active_part(&self) -> StepperPressPart {
        self.active_part
    }

    /// Returns `true` once vertical drag distance crossed [`STEPPER_DRAG_PX_PER_STEP`].
    #[inline]
    pub const fn is_scrubbing(&self) -> bool {
        self.scrubbing
    }

    /// Begins press on `part` (`Up` -> `+1`, `Down` -> `-1`), firing the initial step immediately.
    #[inline]
    pub fn pointer_down(&mut self, part: StepperPressPart, pos: [f32; 2]) -> i32 {
        self.pointer_down_at(Instant::now(), part, pos)
    }

    /// Deterministic timestamped variant of [`Self::pointer_down`].
    pub fn pointer_down_at(&mut self, now: Instant, part: StepperPressPart, pos: [f32; 2]) -> i32 {
        self.active_part = part;
        self.scrubbing = false;
        self.last_scrub_steps = 0;
        self.start_y = pos[1];
        self.session.begin_at(now, pos);
        let fired = self.repeater.start_at(now);
        if !fired {
            return 0;
        }
        match part {
            StepperPressPart::Up => 1,
            StepperPressPart::Down => -1,
            StepperPressPart::None => 0,
        }
    }

    /// Updates pointer position during hold/drag, returning the incremental step delta emitted
    /// by vertical `8px`-per-step drag scrubbing (or `0` when still in click/hold-repeat zone).
    #[inline]
    pub fn pointer_move(&mut self, pos: [f32; 2], inside_part: bool) -> i32 {
        self.pointer_move_at(Instant::now(), pos, inside_part)
    }

    /// Deterministic timestamped variant of [`Self::pointer_move`].
    pub fn pointer_move_at(&mut self, now: Instant, pos: [f32; 2], inside_part: bool) -> i32 {
        if self.active_part == StepperPressPart::None {
            return 0;
        }
        self.session.update_at(now, pos, inside_part, true);
        let dy_up = self.start_y - pos[1];
        if !self.scrubbing && dy_up.abs() >= STEPPER_DRAG_PX_PER_STEP {
            self.scrubbing = true;
            self.repeater.stop();
        }
        if self.scrubbing {
            let total_steps = (dy_up / STEPPER_DRAG_PX_PER_STEP).trunc() as i32;
            let delta = total_steps - self.last_scrub_steps;
            self.last_scrub_steps = total_steps;
            delta
        } else {
            self.repeater.set_armed_inside_at(now, inside_part);
            0
        }
    }

    /// Polls the [`HoldRepeater`], returning `+1`, `-1`, or `0` (suppressed while vertical
    /// scrubbing or when the pointer moved outside the armed half).
    #[inline]
    pub fn tick_repeat(&mut self) -> i32 {
        self.tick_repeat_at(Instant::now())
    }

    /// Deterministic timestamped variant of [`Self::tick_repeat`].
    pub fn tick_repeat_at(&mut self, now: Instant) -> i32 {
        if self.scrubbing || self.active_part == StepperPressPart::None {
            return 0;
        }
        if self.repeater.tick_at(now) {
            match self.active_part {
                StepperPressPart::Up => 1,
                StepperPressPart::Down => -1,
                StepperPressPart::None => 0,
            }
        } else {
            0
        }
    }

    /// Recommended delay until the next `HoldRepeater` tick (`400ms`, `90ms`, or `35ms` turbo).
    #[inline]
    pub fn next_repeat_delay(&self) -> Option<Duration> {
        if self.scrubbing || !self.repeater.is_active() {
            return None;
        }
        let held = self.repeater.held_active_ms();
        let ms = if held < HOLD_INITIAL_DELAY_MS {
            (HOLD_INITIAL_DELAY_MS - held).max(1)
        } else if held >= HOLD_TURBO_THRESHOLD_MS {
            HOLD_TURBO_INTERVAL_MS
        } else {
            HOLD_REPEAT_INTERVAL_MS
        };
        Some(Duration::from_millis(ms as u64))
    }

    /// Ends the hold/scrub gesture and resets timers.
    pub fn pointer_up(&mut self, cancelled: bool) {
        if cancelled {
            self.session.cancel();
        } else {
            let pos = self.session.current_pos();
            self.session.end(pos, true);
        }
        self.repeater.stop();
        self.active_part = StepperPressPart::None;
        self.scrubbing = false;
        self.last_scrub_steps = 0;
    }
}

type ChangeFn = Rc<dyn Fn(&mut dyn std::any::Any, f64, &mut Tx)>;
type BindStepperFn = Box<dyn FnOnce(El, El, El) -> (El, El, El)>;

struct StepperHalfArgs<'a> {
    key: &'static str,
    label: &'static str,
    glyph: &'static Icon,
    corners: [f32; 4],
    fill: Color,
    can_step: bool,
    eff_state: ControlState,
    theme: &'a MacTheme,
}

fn stepper_half_bg(
    theme: &MacTheme,
    enabled: bool,
    eff_state: ControlState,
    is_pressed: bool,
) -> Color {
    let base_ink = if theme.dark { Color::WHITE } else { Color::BLACK };
    if theme.reduce_transparency {
        return match (theme.dark, enabled, is_pressed) {
            (true, false, _) => srgb_rgba(44, 46, 52, 0.95),
            (true, true, true) => srgb_rgba(78, 80, 90, 0.98),
            (true, true, false) => srgb_rgba(56, 58, 66, 0.97),
            (false, false, _) => srgb_rgba(234, 236, 240, 0.95),
            (false, true, true) => srgb_rgba(202, 204, 212, 0.98),
            (false, true, false) => srgb_rgba(226, 228, 234, 0.97),
        };
    }
    let alpha = if !enabled {
        0.04
    } else if is_pressed {
        0.16
    } else if eff_state == ControlState::Hover {
        0.11
    } else {
        0.08
    };
    base_ink.alpha(alpha)
}

fn build_stepper_half(args: StepperHalfArgs<'_>) -> El {
    let theme = args.theme;
    let sz = theme.control_size;
    let palette = theme.palette();
    let h = GLOBAL_HEIGHT.for_size(sz);
    let rocker_w = STEPPER_WIDTH.for_size(sz);
    // Official `Stepper/Font Size (538:13204)`: `8 / 9 / 12 / 12 / 12 pt` (no `11.0` clamp!).
    let chev_sz = STEPPER_FONT_SIZE.for_size(sz);
    let half_h = h * 0.5;
    let over_glass = theme.context == SurfaceContext::OverGlass;
    let base_ink = if theme.dark { Color::WHITE } else { Color::BLACK };
    let vib_blend = if theme.dark {
        FigmaBlendMode::LinearDodge
    } else {
        FigmaBlendMode::LinearBurn
    };
    let hover_delta = base_ink.alpha(if over_glass { 0.04 } else { 0.03 });
    let press_delta = base_ink.alpha(0.08);

    let mut btn = el()
        .key(args.key)
        .role("button")
        .label(args.label)
        .w(rocker_w)
        .h(half_h)
        .center()
        .corners(args.corners)
        .continuous_corners()
        .focusable(false)
        .disabled(!args.can_step)
        .child(
            icon(args.glyph, chev_sz)
                .color(if args.can_step {
                    palette.label_primary
                } else {
                    palette.label_tertiary
                })
                .a11y_hidden(),
        );
    if over_glass && !theme.reduce_transparency {
        btn = apply_vibrant_blend(btn, theme, args.fill, vib_blend);
    } else {
        btn = btn.fill(args.fill);
    }
    if args.can_step && args.eff_state == ControlState::Rest {
        btn = btn.hover(hover_delta).press(press_delta);
    }
    btn
}

fn build_stepper_rocker(
    theme: &MacTheme,
    layout: StepperLayout,
    enabled: bool,
    up_btn: El,
    down_btn: El,
) -> El {
    let sz = theme.control_size;
    let h = GLOBAL_HEIGHT.for_size(sz);
    let rocker_w = STEPPER_WIDTH.for_size(sz);
    let radius = STEPPER_RADIUS.for_size(sz);
    let sep_w = STEPPER_SEPARATOR_WIDTH.for_size(sz);
    let base_ink = if theme.dark { Color::WHITE } else { Color::BLACK };
    let rocker_corners = if layout == StepperLayout::InsideField {
        [0.0, radius, radius, 0.0]
    } else {
        [radius; 4]
    };

    // Official `Separator (121:12090)`: fixed `sep_w × 1.0 DIP` (`14×1.0` at Medium),
    // `r = 10` capsule ends, `#000@0.12` Light / `#FFF@0.14` Dark (`0.06` Disabled).
    let sep_alpha = if !enabled {
        0.06
    } else if theme.dark {
        0.14
    } else {
        0.12
    };
    let sep = el()
        .key("stepper-sep")
        .size(sep_w, 1.0)
        .absolute((rocker_w - sep_w) * 0.5, (h - 1.0) * 0.5)
        .radius(10.0)
        .fill(base_ink.alpha(sep_alpha))
        .a11y_hidden();

    let mut rocker = col()
        .key("rocker")
        .w(rocker_w)
        .h(h)
        .corners(rocker_corners)
        .continuous_corners()
        .child(up_btn)
        .child(down_btn)
        .child(sep);

    if theme.high_contrast || theme.reduce_transparency {
        let hc_border = base_ink.alpha(if theme.high_contrast { 0.48 } else { 0.24 });
        rocker = rocker.border(theme.hairline_dip(), hc_border);
    }
    rocker
}

fn build_stepper_layout_root(
    root: El,
    rocker: El,
    layout: StepperLayout,
    formatted: String,
    enabled: bool,
    theme: &MacTheme,
) -> El {
    let sz = theme.control_size;
    let palette = theme.palette();
    let (total_w, h) = MacStepper::layout_dimensions(layout, sz);
    let rocker_w = STEPPER_WIDTH.for_size(sz);
    let radius = STEPPER_RADIUS.for_size(sz);
    let field_w = (total_w - rocker_w).max(0.0);
    let base_ink = if theme.dark { Color::WHITE } else { Color::BLACK };

    // Official `Text Field (540:4632)`: Disabled drops field fill to 0.50 (`>= 0.95` under RT)
    // while keeping `Labels/Primary` numeric readability without whole-widget `layer_opacity`.
    let field_fill = if theme.reduce_transparency {
        if theme.dark {
            srgb_rgba(30, 31, 36, if enabled { 0.98 } else { 0.95 })
        } else {
            srgb_rgba(255, 255, 255, if enabled { 0.99 } else { 0.95 })
        }
    } else if theme.dark {
        srgb_rgba(30, 30, 30, if enabled { 1.0 } else { 0.50 })
    } else {
        srgb_rgba(255, 255, 255, if enabled { 1.0 } else { 0.50 })
    };
    let field_border = if theme.high_contrast {
        base_ink.alpha(0.45)
    } else if theme.dark {
        Color::WHITE.alpha(0.04)
    } else {
        Color::BLACK.alpha(0.08)
    };
    let num_style = MacTypography::control_label(sz, false).tabular_nums();
    let num_fg = if enabled {
        palette.label_primary
    } else {
        palette.label_primary.alpha(0.75)
    };

    match layout {
        StepperLayout::NoField => root.child(rocker),
        StepperLayout::InsideField => {
            // `540:1629`: flush square-left rocker (`r = [0, r, r, 0]`) with ZERO vertical divider.
            let num_box = row()
                .key("stepper-field")
                .grow(1.0)
                .h(h)
                .center()
                .child(
                    text(formatted)
                        .key("stepper-value")
                        .font(num_style)
                        .color(num_fg)
                        .align(Align::Center)
                        .a11y_hidden(),
                );
            root.radius(radius)
                .continuous_corners()
                .fill(field_fill)
                .border(1.0, field_border)
                .child(num_box)
                .child(rocker)
        }
        StepperLayout::OutsideField => {
            let gap = STEPPER_OUTSIDE_FIELD_W_DIP - STEPPER_INSIDE_FIELD_W_DIP;
            let outside_field_w = (field_w - gap).max(24.0);
            let num_box = row()
                .key("stepper-field")
                .size(outside_field_w, h)
                .center()
                .radius(radius)
                .continuous_corners()
                .fill(field_fill)
                .border(1.0, field_border)
                .child(
                    text(formatted)
                        .key("stepper-value")
                        .font(num_style)
                        .color(num_fg)
                        .align(Align::Center)
                        .a11y_hidden(),
                );
            root.gap(gap).child(num_box).child(rocker)
        }
    }
}

/// Official macOS 27 numeric stepper (`NoField`, `InsideField`, `OutsideField`) with split
/// `ClickedUp`/`ClickedDown` shading, `HoldRepeater`, and `8px`-per-step vertical drag scrubbing.
pub struct MacStepper {
    value: f64,
    range: RangeInclusive<f64>,
    step: f64,
    decimals: usize,
    wrap: bool,
    layout: StepperLayout,
    label: Option<String>,
    size: Option<ControlSize>,
    context: Option<SurfaceContext>,
    state: ControlState,
    pressed_part: StepperPressPart,
    disabled: bool,
    window_active: bool,
    key: Option<String>,
    bind: Option<BindStepperFn>,
    _phantom: std::marker::PhantomData<ChangeFn>,
}

impl MacStepper {
    pub fn new(value: f64) -> Self {
        Self {
            value,
            range: 0.0..=100.0,
            step: 1.0,
            decimals: 0,
            wrap: false,
            layout: StepperLayout::InsideField,
            label: None,
            size: None,
            context: None,
            state: ControlState::Rest,
            pressed_part: StepperPressPart::None,
            disabled: false,
            window_active: true,
            key: None,
            bind: None,
            _phantom: std::marker::PhantomData,
        }
    }

    pub fn range(mut self, range: RangeInclusive<f64>) -> Self {
        self.range = range;
        self
    }

    pub fn step(mut self, step: f64) -> Self {
        self.step = step;
        self
    }

    pub fn decimals(mut self, decimals: usize) -> Self {
        self.decimals = decimals.min(6);
        self
    }

    pub fn wrap(mut self, wrap: bool) -> Self {
        self.wrap = wrap;
        self
    }

    pub fn layout(mut self, layout: StepperLayout) -> Self {
        self.layout = layout;
        self
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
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

    /// Highlights only the specified rocker half (`Up` or `Down`) as pressed (`0.16` vs `0.08`).
    pub fn pressed_part(mut self, part: StepperPressPart) -> Self {
        self.pressed_part = part;
        self
    }

    /// Convenience setter for `ClickedUp` (`StepperPressPart::Up`).
    pub fn clicked_up(mut self) -> Self {
        self.pressed_part = StepperPressPart::Up;
        self.state = ControlState::Pressed;
        self
    }

    /// Convenience setter for `ClickedDown` (`StepperPressPart::Down`).
    pub fn clicked_down(mut self) -> Self {
        self.pressed_part = StepperPressPart::Down;
        self.state = ControlState::Pressed;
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

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// Pure deterministic stepper increment/decrement with `min..=max` clamping or wrap-around.
    pub fn step_value(
        current: f64,
        delta: i32,
        min: f64,
        max: f64,
        step: f64,
        wrap: bool,
    ) -> f64 {
        let (lo, hi) = if !min.is_finite() || !max.is_finite() {
            (0.0, 100.0)
        } else if min <= max {
            (min, max)
        } else {
            (min, min)
        };
        let cur = if current.is_finite() {
            current.clamp(lo, hi)
        } else {
            lo
        };
        let safe_step = if step.is_finite() && step > 0.0 {
            step
        } else {
            1.0
        };
        let raw = cur + f64::from(delta) * safe_step;
        if wrap && hi > lo {
            if raw > hi {
                lo
            } else if raw < lo {
                hi
            } else {
                raw.clamp(lo, hi)
            }
        } else {
            raw.clamp(lo, hi)
        }
    }

    /// Official `(total_width, height)` dimensions for `layout` and `size` (`20×24`, `62×24`, `66×24` at Medium).
    pub fn layout_dimensions(layout: StepperLayout, size: ControlSize) -> (f32, f32) {
        let h = GLOBAL_HEIGHT.for_size(size);
        let rocker_w = STEPPER_WIDTH.for_size(size);
        let field_w = match size {
            ControlSize::Mini => 32.0,
            ControlSize::Small => 38.0,
            ControlSize::Medium => STEPPER_INSIDE_FIELD_W_DIP - STEPPER_NO_FIELD_W_DIP,
            ControlSize::Large => 46.0,
            ControlSize::ExtraLarge => 54.0,
        };
        let w = match layout {
            StepperLayout::NoField => rocker_w,
            StepperLayout::InsideField => field_w + rocker_w,
            StepperLayout::OutsideField => {
                let gap = STEPPER_OUTSIDE_FIELD_W_DIP - STEPPER_INSIDE_FIELD_W_DIP;
                field_w + gap + rocker_w
            }
        };
        (w, h)
    }

    pub fn on_change<S: 'static>(self, f: impl Fn(&mut S, f64) + 'static) -> Self {
        self.on_change_tx(move |s: &mut S, val, _| f(s, val))
    }

    pub fn on_change_tx<S: 'static>(mut self, f: impl Fn(&mut S, f64, &mut Tx) + 'static) -> Self {
        let f = Rc::new(f);
        let (min, max) = (*self.range.start(), *self.range.end());
        let step = self.step;
        let wrap = self.wrap;
        let initial = Self::step_value(self.value, 0, min, max, step, wrap);

        self.bind = Some(Box::new(move |root: El, up: El, down: El| {
            let live = Rc::new(RefCell::new(initial));

            let attach_half = |btn: El, part: StepperPressPart| -> El {
                let f_cb = Rc::clone(&f);
                let l_val = Rc::clone(&live);
                let inter = Rc::new(RefCell::new(MacStepperInteraction::new()));
                let pre_drag_val = Rc::new(RefCell::new(initial));
                btn.on_drag(move |s: &mut S, d: &mut Drag, tx: &mut Tx| {
                    let inside = d.x >= 0.0 && d.x <= d.w && d.y >= 0.0 && d.y <= d.h;
                    let mut ctrl = inter.borrow_mut();
                    match d.phase {
                        Phase::Down => {
                            let pre = read_ref(&l_val);
                            write_ref(&pre_drag_val, pre);
                            let delta = ctrl.pointer_down(part, [d.x, d.y]);
                            if delta != 0 {
                                let next = Self::step_value(pre, delta, min, max, step, wrap);
                                write_ref(&l_val, next);
                                f_cb(s, next, tx);
                            }
                            if let Some(delay) = ctrl.next_repeat_delay() {
                                tx.drag_repeat_after(delay);
                            }
                        }
                        Phase::Move => {
                            let delta = if tx.drag_repeat() {
                                ctrl.repeater.set_armed_inside(inside);
                                ctrl.tick_repeat()
                            } else {
                                ctrl.pointer_move([d.x, d.y], inside)
                            };
                            if delta != 0 {
                                let next =
                                    Self::step_value(read_ref(&l_val), delta, min, max, step, wrap);
                                write_ref(&l_val, next);
                                tx.instant();
                                f_cb(s, next, tx);
                            }
                            if let Some(delay) = ctrl.next_repeat_delay() {
                                tx.drag_repeat_after(delay);
                            }
                        }
                        Phase::Up => {
                            let cancelled = d.cancelled();
                            ctrl.pointer_up(cancelled);
                            if cancelled {
                                let orig = read_ref(&pre_drag_val);
                                write_ref(&l_val, orig);
                                f_cb(s, orig, tx);
                            }
                        }
                    }
                })
            };

            let up = attach_half(up, StepperPressPart::Up);
            let down = attach_half(down, StepperPressPart::Down);

            let (f_step, l_step) = (Rc::clone(&f), Rc::clone(&live));
            let root = root.on_step(move |s: &mut S, delta: i32, tx: &mut Tx| {
                let next = Self::step_value(read_ref(&l_step), delta, min, max, step, wrap);
                write_ref(&l_step, next);
                f_step(s, next, tx);
            });

            let (f_lim, l_lim) = (Rc::clone(&f), Rc::clone(&live));
            let root = root.on_step_limit(move |s: &mut S, to_max: bool, tx: &mut Tx| {
                let next = Self::step_value(
                    if to_max { max } else { min },
                    0,
                    min,
                    max,
                    step,
                    wrap,
                );
                write_ref(&l_lim, next);
                f_lim(s, next, tx);
            });

            let (f_set, l_set) = (Rc::clone(&f), Rc::clone(&live));
            let root = root.on_set_value(move |s: &mut S, target: f64, tx: &mut Tx| {
                let next = Self::step_value(target, 0, min, max, step, false);
                write_ref(&l_set, next);
                f_set(s, next, tx);
            });

            (root, up, down)
        }));
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let eff_theme = resolved_theme(theme, self.size, self.context);
        let eff_state = effective_state(self.state, self.disabled);
        let enabled = eff_state != ControlState::Disabled;
        let sz = eff_theme.control_size;

        let (lo, hi) = if !self.range.start().is_finite() || !self.range.end().is_finite() {
            (0.0, 100.0)
        } else if self.range.start() <= self.range.end() {
            (*self.range.start(), *self.range.end())
        } else {
            (*self.range.start(), *self.range.start())
        };
        let clamped = Self::step_value(self.value, 0, lo, hi, self.step, false);

        let (total_w, h) = Self::layout_dimensions(self.layout, sz);
        let radius = STEPPER_RADIUS.for_size(sz);
        let formatted = format!("{:.prec$}", clamped, prec = self.decimals);

        let active_pressed_part = if !enabled {
            StepperPressPart::None
        } else if self.pressed_part != StepperPressPart::None {
            self.pressed_part
        } else if eff_state == ControlState::Pressed {
            StepperPressPart::Up
        } else {
            StepperPressPart::None
        };

        let can_inc = enabled && (self.wrap || clamped < hi - 1e-9);
        let can_dec = enabled && (self.wrap || clamped > lo + 1e-9);
        let is_inside_field = self.layout == StepperLayout::InsideField;
        let top_corners = if is_inside_field {
            [0.0, radius, 0.0, 0.0]
        } else {
            [radius, radius, 0.0, 0.0]
        };
        let bot_corners = if is_inside_field {
            [0.0, 0.0, radius, 0.0]
        } else {
            [0.0, 0.0, radius, radius]
        };

        let mut up_btn = build_stepper_half(StepperHalfArgs {
            key: "stepper-up",
            label: eff_theme.tr("Increment", "增加"),
            glyph: &MacIcon::CHEVRON_UP,
            corners: top_corners,
            fill: stepper_half_bg(
                &eff_theme,
                enabled,
                eff_state,
                active_pressed_part == StepperPressPart::Up,
            ),
            can_step: can_inc,
            eff_state,
            theme: &eff_theme,
        });
        let mut down_btn = build_stepper_half(StepperHalfArgs {
            key: "stepper-down",
            label: eff_theme.tr("Decrement", "减少"),
            glyph: &MacIcon::CHEVRON_DOWN,
            corners: bot_corners,
            fill: stepper_half_bg(
                &eff_theme,
                enabled,
                eff_state,
                active_pressed_part == StepperPressPart::Down,
            ),
            can_step: can_dec,
            eff_state,
            theme: &eff_theme,
        });

        let mut root = row()
            .role("spinbutton")
            .range_value(clamped, lo, hi)
            .range_step(if self.step.is_finite() && self.step > 0.0 {
                self.step
            } else {
                1.0
            })
            .a11y_value(formatted.clone())
            .h(h)
            .w(total_w)
            .center_y()
            .focusable(enabled)
            .disabled(!enabled)
            .focus_ring_radius(radius)
            .token_motion(MacMotion::resolve(SPRING_CONTROL, eff_theme.reduce_motion));

        if let Some(k) = self.key {
            root = root.key(k);
        }
        if let Some(l) = self.label {
            root = root.label(l);
        }

        if let Some(bind) = self.bind
            && enabled
        {
            let (r, u, d) = bind(root, up_btn, down_btn);
            root = r;
            up_btn = u;
            down_btn = d;
        }

        let rocker = build_stepper_rocker(&eff_theme, self.layout, enabled, up_btn, down_btn);
        let root = build_stepper_layout_root(
            root,
            rocker,
            self.layout,
            formatted,
            enabled,
            &eff_theme,
        );

        apply_focus_ring_state(
            root,
            eff_state == ControlState::Focus,
            Some(radius),
            &eff_theme,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Cx, Env, Key, KeyEvent, Mods, Runtime};

    #[derive(Default)]
    struct App {
        val: f64,
    }

    fn rect_of(rt: &Runtime<App>, key: &str) -> [f32; 4] {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .expect("keyed element")
            .rect
    }

    #[test]
    fn stepper_hold_repeater_and_8px_vertical_scrub_match_spec() {
        let t0 = Instant::now();
        let mut inter = MacStepperInteraction::new();

        // Press Up fires +1 immediately.
        assert_eq!(inter.pointer_down_at(t0, StepperPressPart::Up, [10.0, 6.0]), 1);
        assert_eq!(inter.active_part(), StepperPressPart::Up);
        // Silent during 400ms dwell.
        assert_eq!(inter.tick_repeat_at(t0 + Duration::from_millis(350)), 0);
        // Fires at 400ms, then every 90ms.
        assert_eq!(inter.tick_repeat_at(t0 + Duration::from_millis(400)), 1);
        assert_eq!(inter.tick_repeat_at(t0 + Duration::from_millis(480)), 0);
        assert_eq!(inter.tick_repeat_at(t0 + Duration::from_millis(490)), 1);
        // Turbo after 1500ms fires every 35ms.
        assert_eq!(inter.tick_repeat_at(t0 + Duration::from_millis(1600)), 1);
        assert_eq!(inter.tick_repeat_at(t0 + Duration::from_millis(1635)), 1);
        inter.pointer_up(false);
        assert_eq!(inter.active_part(), StepperPressPart::None);

        // Vertical drag scrubbing: every 8px up = +1 step, down = -1 step.
        assert_eq!(inter.pointer_down_at(t0, StepperPressPart::Up, [10.0, 50.0]), 1);
        assert_eq!(inter.pointer_move_at(t0 + Duration::from_millis(10), [10.0, 44.0], true), 0);
        assert!(!inter.is_scrubbing());
        assert_eq!(inter.pointer_move_at(t0 + Duration::from_millis(20), [10.0, 26.0], true), 3);
        assert!(inter.is_scrubbing());
        assert_eq!(inter.tick_repeat_at(t0 + Duration::from_millis(600)), 0);
        assert_eq!(inter.pointer_move_at(t0 + Duration::from_millis(30), [10.0, 42.0], true), -2);
    }

    #[test]
    fn stepper_three_official_layouts_have_exact_medium_dimensions_and_clamp() {
        assert_eq!(
            MacStepper::layout_dimensions(StepperLayout::NoField, ControlSize::Medium),
            (20.0, 24.0)
        );
        assert_eq!(
            MacStepper::layout_dimensions(StepperLayout::InsideField, ControlSize::Medium),
            (62.0, 24.0)
        );
        assert_eq!(
            MacStepper::layout_dimensions(StepperLayout::OutsideField, ControlSize::Medium),
            (66.0, 24.0)
        );

        assert_eq!(MacStepper::step_value(5.0, 1, 0.0, 5.0, 1.0, false), 5.0);
        assert_eq!(MacStepper::step_value(5.0, 1, 0.0, 5.0, 1.0, true), 0.0);
        assert_eq!(MacStepper::step_value(0.0, -1, 0.0, 5.0, 1.0, true), 5.0);
        assert_eq!(MacStepper::step_value(f64::NAN, 1, 10.0, 20.0, 2.0, false), 12.0);

        fn view(s: &App, _: &mut Cx<App>) -> El {
            let th = MacTheme::light();
            col()
                .gap(8.0)
                .child(
                    MacStepper::new(s.val)
                        .key("st-no")
                        .layout(StepperLayout::NoField)
                        .range(0.0..=10.0)
                        .step(2.0)
                        .on_change(|s: &mut App, v| s.val = v)
                        .build(&th),
                )
                .child(
                    MacStepper::new(s.val)
                        .key("st-in")
                        .layout(StepperLayout::InsideField)
                        .clicked_up()
                        .build(&th),
                )
                .child(
                    MacStepper::new(s.val)
                        .key("st-out")
                        .layout(StepperLayout::OutsideField)
                        .clicked_down()
                        .build(&th),
                )
        }

        let mut rt = Runtime::new(App { val: 4.0 }, view, (320.0, 200.0), Env::new(false, 1.0));
        rt.frame(0.0);

        assert_eq!(rect_of(&rt, "st-no")[2], 20.0);
        assert_eq!(rect_of(&rt, "st-in")[2], 62.0);
        assert_eq!(rect_of(&rt, "st-out")[2], 66.0);

        // Separator is exact 14.0 × 1.0 DIP at Medium.
        let sep_r = rect_of(&rt, "stepper-sep");
        assert!((sep_r[2] - 14.0).abs() < 0.1 && (sep_r[3] - 1.0).abs() < 0.1);

        let ur = rect_of(&rt, "stepper-up");
        rt.pointer_down(ur[0] + ur[2] * 0.5, ur[1] + ur[3] * 0.5);
        rt.pointer_up(ur[0] + ur[2] * 0.5, ur[1] + ur[3] * 0.5);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.val, 6.0);

        // Vertical drag scrub upward by 16px (+2 steps -> +4.0 -> 10.0).
        rt.pointer_down(ur[0] + ur[2] * 0.5, ur[1] + ur[3] * 0.5);
        rt.pointer_move(ur[0] + ur[2] * 0.5, ur[1] + ur[3] * 0.5 - 16.0);
        rt.pointer_up(ur[0] + ur[2] * 0.5, ur[1] + ur[3] * 0.5 - 16.0);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.val, 10.0);

        rt.update(|_, tx| tx.focus("st-no", true));
        rt.frame(0.0);
        rt.key(KeyEvent {
            key: Key::Down,
            mods: Mods::default(),
        });
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.val, 8.0);
    }
}

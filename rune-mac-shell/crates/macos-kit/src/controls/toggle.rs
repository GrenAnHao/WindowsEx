//! macOS 27.0.2 toggle controls: `MacSwitch`, `MacCheckbox`, `MacRadio`, and `MacRadioGroup`.
//!
//! Enforces macOS 27 Liquid Glass specification rules (`track-2-glass-controls.md` & `interactions.md` §1.1–1.2):
//! - `MacSwitch`: strict `Off / On`, exact 5-size symmetric pressed `MagnifyLens` overhang
//!   `(-5,8) / (-5,9) / (-6,10) / (-6.5,11.5) / (-9,16)`, real 3-layer WGSL `apply_magnify_lens`
//!   (`hollow_shadow = true`), `_Kit/Knobs` `1.00 / 0.8753` idle opacity with `(0,3) r=36 a=0.05`
//!   soft shadow and zero stroke, continuous pointer drag + rubber-band + velocity stretch +
//!   inertial flick (`MacSwitchInteraction`).
//! - `MacCheckbox`: tri-state `Unchecked / Checked / Mixed`, official `3/3/3/5/7 DIP` label gap,
//!   proportional variable-width checkmark glyph, `_Kit/Glyphs` inactive neutral `0.70 / 0.22`,
//!   and armed-inside `0.94` press shrink with escape-cancel.
//! - `MacRadio` / `MacRadioGroup`: tri-state `Unchecked / Checked / Mixed` (`RADIO_DOT_WIDTH` dot
//!   with zero shadow, `RADIO_DASH_WIDTH × RADIO_DASH_HEIGHT` dash), `3/3/3/5/7 DIP` label gap,
//!   decoupled group row/column gaps, and roving keyboard arrow selection.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use rune::{
    Color, Direction, Drag, El, Key, KeyEvent, Live, Orientation, Phase, Shadow, Spring, Tx, col, el,
    icon, row, text,
};

use crate::icons::MacIcon;
use crate::interaction::{
    PointerEndOutcome, PointerPhase, PointerSession, RUBBER_BAND_CONTROL_COEFF,
    RUBBER_BAND_CONTROL_LIMIT, Spring1D, SpringPreset, TransientGlassDriver, rubber_band_signed,
};
use crate::materials::{
    apply_focus_ring_state, apply_magnify_lens_for_component, apply_vibrant_blend,
};
use crate::motion::{MacMotion, SPRING_CONTROL};
use crate::optical::OpticalComponentKind;
use crate::theme::{ControlState, MacTheme, SurfaceContext};
use crate::tokens::colors::{
    ControlBgRole, FigmaBlendMode, blend_srgb_over, lerp_color, over_color, srgb_rgba,
};
use crate::tokens::sizes::{
    BySize, CAPSULE_RADIUS_DIP, CHECKBOX_CHECKMARK_HEIGHT, CHECKBOX_CHECKMARK_WIDTH,
    CHECKBOX_RADIUS, CHECKBOX_WIDTH, ControlSize, RADIO_DASH_HEIGHT, RADIO_DASH_WIDTH,
    RADIO_DOT_WIDTH, RADIO_SPACING, RADIO_WIDTH, SwitchSizeMetrics,
};
use crate::tokens::typography::MacTypography;

use super::{ControlActs, effective_state, resolved_theme};

/// Porter-Duff 3-layer white composite opacity (`1 - (1-0.651)(1-0.451)(1-0.349)`) from
/// `_Kit/Knobs` (`4348:4744`) used for Dark, Over-Glass, and Disabled resting knobs.
pub const KIT_KNOB_COMPOSITE_ALPHA: f32 = 0.8753;

/// Maximum click dwell duration (ms) that still commits a binary tap toggle (`interactions.md` §1.1).
pub const SWITCH_TAP_MAX_DURATION_MS: u128 = 350;

/// Pre-press normalized micro-retraction distance (`0.06` from Off, `0.94` from On).
pub const SWITCH_PRE_PRESS_INSET: f32 = 0.06;

/// Flick velocity projection horizon (seconds) from `interactions.md` §1.1 (`pos + vt * 0.12`).
pub const SWITCH_FLICK_PROJECTION_SECS: f32 = 0.12;

/// Armed-inside press shrink factor for Checkbox and Radio controls (`interactions.md` §1.2).
pub const TOGGLE_ARMED_PRESS_SCALE: f32 = 0.94;

/// Dedicated vertical row spacing between items inside a vertical [`MacRadioGroup`] (decoupled
/// from horizontal `RADIO_SPACING`).
pub const RADIO_GROUP_VERTICAL_GAP: BySize<f32> = BySize::new(6.0, 6.0, 8.0, 8.0, 10.0);

/// Dedicated horizontal item spacing inside a horizontal [`MacRadioGroup`] (decoupled from
/// label-to-control `RADIO_SPACING`).
pub const RADIO_GROUP_HORIZONTAL_GAP: BySize<f32> = BySize::new(12.0, 14.0, 16.0, 18.0, 20.0);

/// Ratio of `MacIcon::CHECKMARK` painted glyph width to its `16.0` SVG viewBox (`10.706 / 16.0`).
const CHECKMARK_VIEWBOX_FILL_RATIO: f32 = 10.706 / 16.0;

const MAX_CACHED_SWITCH_TRACKERS: usize = 256;

/// Checkbox and Radio tri-state value (`Unchecked`, `Checked`, `Mixed`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum CheckState {
    #[default]
    Unchecked,
    Checked,
    Mixed,
}

impl CheckState {
    #[inline]
    pub const fn is_on(self) -> bool {
        !matches!(self, Self::Unchecked)
    }

    /// Standard user click cycle (`Unchecked <-> Checked`, `Mixed -> Checked`).
    #[inline]
    pub const fn toggled(self) -> Self {
        match self {
            Self::Unchecked | Self::Mixed => Self::Checked,
            Self::Checked => Self::Unchecked,
        }
    }
}

impl From<bool> for CheckState {
    #[inline]
    fn from(checked: bool) -> Self {
        if checked {
            Self::Checked
        } else {
            Self::Unchecked
        }
    }
}

/// Official `_Kit/Knobs` (`4348:4744`) resting solid knob fill: pure `1.00` white for Content Area
/// switches/sliders (matching Figma's rendered `(255,255,255)` pixels in both Light & Dark across
/// Idle and Disabled rows), and 3-layer composite `0.8753` white for Over-Glass knobs.
#[inline]
pub(crate) fn kit_knob_idle_fill(theme: &MacTheme, enabled: bool) -> Color {
    if theme.reduce_transparency {
        return if enabled {
            Color::WHITE
        } else {
            Color::WHITE.alpha(0.95)
        };
    }
    if theme.context == SurfaceContext::ContentArea {
        Color::WHITE
    } else {
        Color::WHITE.alpha(KIT_KNOB_COMPOSITE_ALPHA)
    }
}

/// Official macOS 27 5-size horizontal overhang outside each switch track edge during `MagnifyLens`
/// press (`_Knob 475:191`: `(-5,8) / (-5,9) / (-6,10) / (-6.5,11.5) / (-9,16)`).
#[inline]
fn switch_clicked_overhang_outside(metrics: SwitchSizeMetrics) -> f32 {
    let is_mini = (metrics.track_width - 36.0).abs() < 0.25
        && (metrics.knob_clicked_width - 33.0).abs() < 0.25;
    let is_small = (metrics.track_width - 44.0).abs() < 0.25
        && (metrics.knob_clicked_width - 40.0).abs() < 0.25;
    if is_mini || is_small {
        5.0
    } else if (metrics.track_width - 54.0).abs() < 0.25
        && (metrics.knob_clicked_width - 50.0).abs() < 0.25
    {
        6.0
    } else if (metrics.track_width - 64.0).abs() < 0.25
        && (metrics.knob_clicked_width - 59.0).abs() < 0.25
    {
        6.5
    } else if (metrics.track_width - 80.0).abs() < 0.25
        && (metrics.knob_clicked_width - 73.0).abs() < 0.25
    {
        9.0
    } else {
        let inset_y = (metrics.track_height - metrics.knob_height) * 0.5;
        ((metrics.knob_clicked_width - metrics.knob_width) * 0.5 - inset_y).max(0.0)
    }
}

/// Interpolates the switch knob `[x, y, w, h]` continuously across normalized track position
/// `t` (allowing rubber-band overshoot outside `[0, 1]`), `presence` (`0.0` rest -> `1.0` clicked
/// `MagnifyLens`), and area-preserving velocity stretch `(scale_x, scale_y)`.
pub fn switch_knob_rect_at(
    metrics: SwitchSizeMetrics,
    t: f32,
    presence: f32,
    scale_x: f32,
    scale_y: f32,
) -> [f32; 4] {
    let p = presence.clamp(0.0, 1.0);
    let (rest_off, clicked_off) = MacSwitch::knob_geometries(metrics, false);
    let (rest_on, clicked_on) = MacSwitch::knob_geometries(metrics, true);

    let rest_x = rest_off[0] + (rest_on[0] - rest_off[0]) * t;
    let clicked_x = clicked_off[0] + (clicked_on[0] - clicked_off[0]) * t;

    let base_w = rest_off[2] + (clicked_off[2] - rest_off[2]) * p;
    let base_h = rest_off[3] + (clicked_off[3] - rest_off[3]) * p;
    let sx = if scale_x.is_finite() {
        scale_x.clamp(1.0, 1.14)
    } else {
        1.0
    };
    let sy = if scale_y.is_finite() {
        scale_y.clamp(0.85, 1.0)
    } else {
        1.0
    };
    let w = base_w * sx;
    let h = base_h * sy;

    let base_x = rest_x + (clicked_x - rest_x) * p;
    let base_y = rest_off[1] + (clicked_off[1] - rest_off[1]) * p;
    let cx = base_x + base_w * 0.5;
    let cy = base_y + base_h * 0.5;
    [cx - w * 0.5, cy - h * 0.5, w, h]
}

// ---------------------------------------------------------------------------
// Continuous Switch Interaction Physics (`interactions.md` §1.1)
// ---------------------------------------------------------------------------

/// Evaluated frame snapshot from [`MacSwitchInteraction`] for live rendering and tests.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SwitchFrameSample {
    /// Continuous normalized knob position (may rubber-band slightly outside `[0.0, 1.0]`).
    pub position: f32,
    /// Clamped `[0.0, 1.0]` track color blend progress.
    pub track_blend: f32,
    /// Continuous `MagnifyLens` activation presence (`0.0` rest -> `1.0` full lens).
    pub lens_presence: f32,
    /// Area-preserving horizontal velocity stretch `[1.0..=1.14]`.
    pub scale_x: f32,
    /// Area-preserving vertical companion scale `1 / sqrt(scale_x)`.
    pub scale_y: f32,
    /// Whether any internal spring still requires animation frames.
    pub is_animating: bool,
}

/// Stateful macOS 27 continuous physics controller for [`MacSwitch`] (`interactions.md` §1.1):
/// - `MouseDown`: `active_spring -> 1.0` (`0.15s` `MagnifyLens` swell) + `0.06 / 0.94` pre-press.
/// - `Dragging` (`|dx| > 3px`): continuous relative tracking + `rubber_band(..., 0.09, 0.25)` +
///   area-preserving velocity stretch `scale_x = 1 + clamp(|vx| * 0.00018, 0, 0.14)`.
/// - `MouseUp`: tap (`< 350ms`, no drag, inside) flips `!checked`; drag commits
///   `projected_t = pos + (vx / travel) * 0.12 >= 0.5` with momentum handoff to `0.28s` spring.
#[derive(Clone, Debug)]
pub struct MacSwitchInteraction {
    pub session: PointerSession,
    pub position: Spring1D,
    pub glass: TransientGlassDriver,
    checked: bool,
    start_t: f32,
    travel_px: f32,
}

impl Default for MacSwitchInteraction {
    fn default() -> Self {
        Self::new(false)
    }
}

impl MacSwitchInteraction {
    /// Creates a settled switch interaction controller for initial `checked` state.
    pub fn new(checked: bool) -> Self {
        let t = if checked { 1.0 } else { 0.0 };
        Self {
            session: PointerSession::new(),
            position: Spring1D::from_preset(t, SpringPreset::SNAPPY_CONTROL),
            glass: TransientGlassDriver::switch_lens(),
            checked,
            start_t: t,
            travel_px: 18.0,
        }
    }

    /// Synchronizes external checked state when no pointer gesture is in progress.
    pub fn sync_checked(&mut self, checked: bool, reduce_motion: bool) {
        self.checked = checked;
        if !self.session.is_active() {
            let target = if checked { 1.0 } else { 0.0 };
            self.position.set_target_with_motion(target, reduce_motion);
        }
    }

    /// Begins a pointer press at `(x, y)` with normalized knob `travel_px`.
    #[inline]
    pub fn pointer_down(
        &mut self,
        pos: [f32; 2],
        travel_px: f32,
        checked: bool,
        reduce_motion: bool,
    ) {
        self.pointer_down_at(Instant::now(), pos, travel_px, checked, reduce_motion);
    }

    /// Deterministic timestamped variant of [`Self::pointer_down`].
    pub fn pointer_down_at(
        &mut self,
        now: Instant,
        pos: [f32; 2],
        travel_px: f32,
        checked: bool,
        reduce_motion: bool,
    ) {
        self.checked = checked;
        self.travel_px = travel_px.max(1.0);
        self.start_t = if checked { 1.0 } else { 0.0 };
        self.session.begin_at(now, pos);
        self.glass.set_active(true, reduce_motion);
        let pre_target = if reduce_motion {
            self.start_t
        } else if checked {
            1.0 - SWITCH_PRE_PRESS_INSET
        } else {
            SWITCH_PRE_PRESS_INSET
        };
        self.position.set_target_with_motion(pre_target, reduce_motion);
    }

    /// Updates an active pointer press/drag at `(x, y)` (`inside_hit_zone` controls armed retract).
    #[inline]
    pub fn pointer_move(
        &mut self,
        pos: [f32; 2],
        inside_hit_zone: bool,
        reduce_motion: bool,
    ) -> PointerPhase {
        self.pointer_move_at(Instant::now(), pos, inside_hit_zone, reduce_motion)
    }

    /// Deterministic timestamped variant of [`Self::pointer_move`].
    pub fn pointer_move_at(
        &mut self,
        now: Instant,
        pos: [f32; 2],
        inside_hit_zone: bool,
        reduce_motion: bool,
    ) -> PointerPhase {
        let phase = self.session.update_at(now, pos, inside_hit_zone, true);
        match phase {
            PointerPhase::Dragging => {
                let dx = self.session.delta()[0];
                let raw_t = self.start_t + dx / self.travel_px;
                let damped_t = rubber_band_signed(
                    raw_t,
                    0.0,
                    1.0,
                    RUBBER_BAND_CONTROL_LIMIT,
                    RUBBER_BAND_CONTROL_COEFF,
                );
                let vx = self.session.velocity_px_per_sec()[0];
                self.glass.set_active(true, reduce_motion);
                self.glass.set_drag_velocity(vx, reduce_motion);
                self.position.snap(damped_t);
            }
            PointerPhase::ArmedInside => {
                self.glass.set_active(true, reduce_motion);
                self.glass.set_drag_velocity(0.0, reduce_motion);
                let pre = if reduce_motion {
                    self.start_t
                } else if self.checked {
                    1.0 - SWITCH_PRE_PRESS_INSET
                } else {
                    SWITCH_PRE_PRESS_INSET
                };
                self.position.set_target_with_motion(pre, reduce_motion);
            }
            PointerPhase::ArmedOutside => {
                self.glass.set_active(false, reduce_motion);
                self.glass.set_drag_velocity(0.0, reduce_motion);
                self.position
                    .set_target_with_motion(self.start_t, reduce_motion);
            }
            PointerPhase::Idle => {}
        }
        phase
    }

    /// Finishes the pointer gesture, returning `Some(new_checked)` when the gesture resolves to a
    /// committed state (or `None` when cancelled outside the hit zone).
    #[inline]
    pub fn pointer_up(
        &mut self,
        pos: [f32; 2],
        inside_hit_zone: bool,
        reduce_motion: bool,
    ) -> Option<bool> {
        self.pointer_up_at(Instant::now(), pos, inside_hit_zone, reduce_motion)
    }

    /// Deterministic timestamped variant of [`Self::pointer_up`].
    pub fn pointer_up_at(
        &mut self,
        now: Instant,
        pos: [f32; 2],
        inside_hit_zone: bool,
        reduce_motion: bool,
    ) -> Option<bool> {
        let held_ms = self
            .session
            .press_duration_at(now)
            .map_or(0, |d| d.as_millis());
        let outcome = self.session.end_at(now, pos, inside_hit_zone);
        let vx = self.session.velocity_px_per_sec()[0];
        self.glass.set_active(false, reduce_motion);
        self.glass.set_drag_velocity(0.0, reduce_motion);

        match outcome {
            PointerEndOutcome::Clicked => {
                let next = if held_ms <= SWITCH_TAP_MAX_DURATION_MS || inside_hit_zone {
                    !self.checked
                } else {
                    self.checked
                };
                self.checked = next;
                self.position
                    .set_target_with_motion(if next { 1.0 } else { 0.0 }, reduce_motion);
                Some(next)
            }
            PointerEndOutcome::DragEnded => {
                let vt = vx / self.travel_px;
                let projected_t = self.position.value() + vt * SWITCH_FLICK_PROJECTION_SECS;
                let next = projected_t >= 0.5;
                self.checked = next;
                if !reduce_motion {
                    self.position.set_velocity(vt.clamp(-14.0, 14.0));
                }
                self.position
                    .set_target_with_motion(if next { 1.0 } else { 0.0 }, reduce_motion);
                Some(next)
            }
            PointerEndOutcome::Cancelled | PointerEndOutcome::None => {
                self.position
                    .set_target_with_motion(if self.checked { 1.0 } else { 0.0 }, reduce_motion);
                None
            }
        }
    }

    /// Aborts an active gesture (e.g. `Escape` or focus loss) and reverts smoothly.
    pub fn cancel(&mut self, reduce_motion: bool) {
        self.session.cancel();
        self.glass.set_active(false, reduce_motion);
        self.glass.set_drag_velocity(0.0, reduce_motion);
        self.position
            .set_target_with_motion(if self.checked { 1.0 } else { 0.0 }, reduce_motion);
    }

    /// Advances all internal springs by `dt` seconds and returns the evaluated frame snapshot.
    pub fn step(&mut self, dt: f32, reduce_motion: bool) -> SwitchFrameSample {
        let pos = self.position.step_with_motion(dt, reduce_motion);
        let glass = self.glass.step(dt, reduce_motion);
        SwitchFrameSample {
            position: pos,
            track_blend: pos.clamp(0.0, 1.0),
            lens_presence: glass.presence,
            scale_x: glass.scale_x,
            scale_y: glass.scale_y,
            is_animating: self.is_animating(),
        }
    }

    /// Evaluates the current frame snapshot without advancing time.
    pub fn sample(&self, reduce_motion: bool) -> SwitchFrameSample {
        let pos = self.position.value();
        let glass = self.glass.sample(reduce_motion);
        SwitchFrameSample {
            position: pos,
            track_blend: pos.clamp(0.0, 1.0),
            lens_presence: glass.presence,
            scale_x: glass.scale_x,
            scale_y: glass.scale_y,
            is_animating: self.is_animating(),
        }
    }

    /// Returns `true` when any spring needs further frames (zero idle GPU work when `false`).
    #[inline]
    pub fn is_animating(&self) -> bool {
        self.position.is_animating() || self.glass.is_animating()
    }
}

/// Armed-inside press shrink & escape-cancel state machine shared by [`MacCheckbox`] & [`MacRadio`]
/// (`interactions.md` §1.2).
#[derive(Clone, Debug)]
pub struct MacPressArmInteraction {
    pub session: PointerSession,
    pub scale: Spring1D,
    pub check_reveal: Spring1D,
}

impl Default for MacPressArmInteraction {
    fn default() -> Self {
        Self::new(false)
    }
}

impl MacPressArmInteraction {
    /// Creates a settled armed-press controller (`check_reveal` seeded to `1.0` when `checked`).
    pub fn new(checked: bool) -> Self {
        Self {
            session: PointerSession::new(),
            scale: Spring1D::interactive(1.0),
            check_reveal: Spring1D::from_apple(if checked { 1.0 } else { 0.0 }, 0.14, 1.0),
        }
    }

    /// Starts press capture inside the hit zone (shrinks to `0.94` unless `reduce_motion`).
    pub fn pointer_down(&mut self, pos: [f32; 2], reduce_motion: bool) {
        self.session.begin(pos);
        let target = if reduce_motion {
            1.0
        } else {
            TOGGLE_ARMED_PRESS_SCALE
        };
        self.scale.set_target_with_motion(target, reduce_motion);
    }

    /// Updates armed state as the pointer enters/exits the hit zone (`ArmedOutside` restores `1.0`).
    pub fn pointer_move(&mut self, pos: [f32; 2], inside_hit_zone: bool, reduce_motion: bool) {
        let phase = self.session.update_button(pos, inside_hit_zone);
        let target = if !reduce_motion && phase == PointerPhase::ArmedInside {
            TOGGLE_ARMED_PRESS_SCALE
        } else {
            1.0
        };
        self.scale.set_target_with_motion(target, reduce_motion);
    }

    /// Ends press capture, returning `true` only when released inside the hit zone.
    pub fn pointer_up(&mut self, pos: [f32; 2], inside_hit_zone: bool, reduce_motion: bool) -> bool {
        let outcome = self.session.end(pos, inside_hit_zone);
        self.scale.set_target_with_motion(1.0, reduce_motion);
        outcome == PointerEndOutcome::Clicked
    }

    /// Cancels an active press (`Escape` or focus loss), restoring `1.0` without triggering.
    pub fn cancel(&mut self, reduce_motion: bool) {
        self.session.cancel();
        self.scale.set_target_with_motion(1.0, reduce_motion);
    }

    /// Updates checkmark reveal target (`140ms` stroke growth, instant under `reduce_motion`).
    pub fn set_checked(&mut self, checked: bool, reduce_motion: bool) {
        self.check_reveal
            .set_target_with_motion(if checked { 1.0 } else { 0.0 }, reduce_motion);
    }

    /// Advances springs by `dt` seconds and returns `(scale, check_reveal)`.
    pub fn step(&mut self, dt: f32, reduce_motion: bool) -> (f32, f32) {
        (
            self.scale.step_with_motion(dt, reduce_motion),
            self.check_reveal.step_with_motion(dt, reduce_motion),
        )
    }

    /// Current press scale (`1.0` at rest, `0.94` while armed inside).
    #[inline]
    pub const fn current_scale(&self) -> f32 {
        self.scale.value()
    }

    /// Current checkmark reveal progress in `[0.0, 1.0]`.
    #[inline]
    pub fn current_check_reveal(&self) -> f32 {
        self.check_reveal.value().clamp(0.0, 1.0)
    }

    /// Returns `true` while any animation spring is active.
    #[inline]
    pub fn is_animating(&self) -> bool {
        self.scale.is_animating() || self.check_reveal.is_animating()
    }
}

// ---------------------------------------------------------------------------
// Internal Switch Track Palette & Live MagnifyLens Tracker
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
struct SwitchTrackColors {
    off_idle: Color,
    off_pressed: Color,
    on_idle: Color,
    on_pressed: Color,
    use_over_glass_blend: bool,
    border: Color,
}

fn resolve_switch_track_colors(
    theme: &MacTheme,
    state: ControlState,
    disabled: bool,
) -> SwitchTrackColors {
    let over_glass = theme.context == SurfaceContext::OverGlass;
    let base_ink = if theme.dark { Color::WHITE } else { Color::BLACK };

    if theme.reduce_transparency {
        let off_idle = if theme.dark {
            srgb_rgba(58, 60, 68, if disabled { 0.95 } else { 0.98 })
        } else {
            srgb_rgba(218, 220, 226, if disabled { 0.95 } else { 0.98 })
        };
        let off_pressed = if theme.dark {
            srgb_rgba(74, 76, 86, 0.98)
        } else {
            srgb_rgba(196, 198, 206, 0.98)
        };
        let accent = theme.accent_color();
        let on_idle = accent.alpha(if disabled { 0.95 } else { 0.99 });
        let press_tint = if theme.dark {
            Color::WHITE.alpha(0.08)
        } else {
            Color::BLACK.alpha(0.08)
        };
        let on_pressed = over_color(press_tint, on_idle).alpha(0.99);
        let border = if theme.dark {
            Color::WHITE.alpha(if theme.high_contrast { 0.55 } else { 0.24 })
        } else {
            Color::BLACK.alpha(if theme.high_contrast { 0.55 } else { 0.22 })
        };
        return SwitchTrackColors {
            off_idle,
            off_pressed,
            on_idle,
            on_pressed,
            use_over_glass_blend: false,
            border,
        };
    }

    // Official `Toggles - Switches (121:12161)`:
    // - Off: Labels/Primary (0.85) × 0.10 = 0.085 Idle (`468:810`), × 0.19 = 0.1615 Clicked
    //   (`474:1096`), × 0.06 = 0.051 Disabled (`468:806`, blends softly into `#1E1E1E`).
    // - On (`468:808` Idle, `474:1111` Clicked, `468:812` Disabled): Accents/Blue (or vibrant blue
    //   Over-Glass) with `opacity = 1.0` matching `4347:10671` / `478:932` pixel ground truth;
    //   Clicked overlays Fills - Opaque/Secondary (`0.08`).
    let off_alpha = if disabled {
        0.85 * 0.06
    } else if state == ControlState::Hover {
        0.85 * 0.13
    } else {
        0.85 * 0.10
    };
    let off_idle = base_ink.alpha(off_alpha);
    let off_pressed = base_ink.alpha(0.85 * 0.19);

    let accent_base = if over_glass {
        theme.accent.vibrant(theme.dark, theme.high_contrast)
    } else {
        theme.accent_color()
    };
    let on_idle = accent_base;
    let press_mod = if theme.dark {
        Color::WHITE.alpha(0.08)
    } else {
        Color::BLACK.alpha(0.08)
    };
    let on_pressed = if disabled {
        on_idle
    } else {
        over_color(press_mod, accent_base)
    };

    let border = if theme.high_contrast {
        base_ink.alpha(0.55)
    } else {
        Color::TRANSPARENT
    };

    SwitchTrackColors {
        off_idle,
        off_pressed,
        on_idle,
        on_pressed,
        use_over_glass_blend: over_glass,
        border,
    }
}

#[inline]
fn expand_switch_lens_rect(rect: [f32; 4]) -> [f32; 4] {
    [rect[0] - 1.0, rect[1] - 1.0, rect[2] + 2.0, rect[3] + 2.0]
}

struct SwitchLiveTracker {
    interaction: Mutex<MacSwitchInteraction>,
    idle_rect: Live<[f32; 4]>,
    lens_rect: Live<[f32; 4]>,
    idle_opacity: Live<f32>,
    lens_opacity: Live<f32>,
    track_fill: Live<Color>,
    dragging_active: AtomicBool,
}

impl SwitchLiveTracker {
    fn new(rest_rect: [f32; 4], clicked_rect: [f32; 4], on: bool, fill: Color) -> Self {
        Self {
            interaction: Mutex::new(MacSwitchInteraction::new(on)),
            idle_rect: Live::new(rest_rect),
            lens_rect: Live::new(expand_switch_lens_rect(clicked_rect)),
            idle_opacity: Live::new(1.0),
            lens_opacity: Live::new(0.0),
            track_fill: Live::new(fill),
            dragging_active: AtomicBool::new(false),
        }
    }

    fn sync_rest(
        &self,
        metrics: SwitchSizeMetrics,
        on: bool,
        forced_lens: bool,
        fill: Color,
        reduce_motion: bool,
    ) {
        if self.dragging_active.load(Ordering::Relaxed) {
            return;
        }
        let (rest_rect, clicked_rect) = MacSwitch::knob_geometries(metrics, on);
        let lens_rect = expand_switch_lens_rect(clicked_rect);
        if let Ok(mut inter) = self.interaction.lock() {
            inter.sync_checked(on, reduce_motion);
        }
        if forced_lens {
            self.idle_rect.snap(rest_rect);
            self.lens_rect.snap(lens_rect);
            self.idle_opacity.snap(0.0);
            self.lens_opacity.snap(1.0);
            self.track_fill.snap(fill);
        } else if reduce_motion {
            self.idle_rect.snap(rest_rect);
            self.lens_rect.snap(lens_rect);
            self.idle_opacity.snap(1.0);
            self.lens_opacity.snap(0.0);
            self.track_fill.snap(fill);
        } else {
            self.idle_rect.set(rest_rect);
            self.lens_rect.set(lens_rect);
            self.idle_opacity.set(1.0);
            self.lens_opacity.set(0.0);
            self.track_fill.set(fill);
        }
    }
}

type SwitchTrackerCache = Vec<((u64, String), Arc<SwitchLiveTracker>)>;

thread_local! {
    static SWITCH_TRACKERS: RefCell<SwitchTrackerCache> = const { RefCell::new(Vec::new()) };
}

fn cached_switch_tracker(
    path: &str,
    rest_rect: [f32; 4],
    clicked_rect: [f32; 4],
    on: bool,
    fill: Color,
) -> Arc<SwitchLiveTracker> {
    let key = (rune::current_runtime_id(), path.to_owned());
    SWITCH_TRACKERS.with(|cache| {
        let mut entries = cache.borrow_mut();
        if let Some((_, existing)) = entries.iter().find(|(k, _)| *k == key) {
            return Arc::clone(existing);
        }
        if entries.len() >= MAX_CACHED_SWITCH_TRACKERS {
            entries.retain(|(_, t)| Arc::strong_count(t) > 1);
            if entries.len() >= MAX_CACHED_SWITCH_TRACKERS {
                entries.clear();
            }
        }
        let tracker = Arc::new(SwitchLiveTracker::new(rest_rect, clicked_rect, on, fill));
        entries.push((key, Arc::clone(&tracker)));
        tracker
    })
}

#[derive(Clone, Copy)]
struct SwitchDragEnv {
    metrics: SwitchSizeMetrics,
    initial_on: bool,
    colors: SwitchTrackColors,
    reduce_motion: bool,
    velocity_stretch: f32,
    lens_expand_scale: f32,
    rubber_limit: f32,
    rubber_coeff: f32,
}

#[inline]
fn scaled_switch_lens_rect(rect: [f32; 4], expand_scale: f32) -> [f32; 4] {
    let mul = (expand_scale / 1.55).clamp(0.82, 1.32);
    if (mul - 1.0).abs() < 1e-4 {
        return rect;
    }
    let cx = rect[0] + rect[2] * 0.5;
    let cy = rect[1] + rect[3] * 0.5;
    let w = rect[2] * mul;
    let h = rect[3] * mul;
    [cx - w * 0.5, cy - h * 0.5, w, h]
}

fn step_switch_drag_live(
    tracker: &SwitchLiveTracker,
    env: SwitchDragEnv,
    d: &mut Drag,
    tx: &mut Tx,
) -> Option<bool> {
    let rtl = d.direction() == Direction::Rtl;
    let logical_x = if rtl { d.w - d.x } else { d.x };
    let inside = d.x >= -6.0 && d.x <= d.w + 6.0 && d.y >= -6.0 && d.y <= d.h + 6.0;
    let (rest_off, _) = MacSwitch::knob_geometries(env.metrics, false);
    let (rest_on, _) = MacSwitch::knob_geometries(env.metrics, true);
    let travel = (rest_on[0] - rest_off[0]).abs().max(1.0);

    let mut inter = tracker
        .interaction
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    match d.phase {
        Phase::Down => {
            tracker.dragging_active.store(true, Ordering::Relaxed);
            inter.pointer_down([logical_x, d.y], travel, env.initial_on, env.reduce_motion);
            let pre_t = inter.position.target();
            let clicked_rect = expand_switch_lens_rect(scaled_switch_lens_rect(
                switch_knob_rect_at(env.metrics, pre_t, 1.0, 1.0, 1.0),
                env.lens_expand_scale,
            ));
            let active_fill = lerp_color(
                env.colors.off_pressed,
                env.colors.on_pressed,
                pre_t.clamp(0.0, 1.0),
            );
            if env.reduce_motion {
                tracker.lens_rect.snap(clicked_rect);
                tracker.idle_opacity.snap(0.0);
                tracker.lens_opacity.snap(1.0);
                tracker.track_fill.snap(active_fill);
            } else {
                tracker.lens_rect.set(clicked_rect);
                tracker.idle_opacity.set(0.0);
                tracker.lens_opacity.set(1.0);
                tracker.track_fill.set(active_fill);
            }
            tx.live_only();
            None
        }
        Phase::Move => {
            let phase = inter.pointer_move([logical_x, d.y], inside, env.reduce_motion);
            let engaged = matches!(phase, PointerPhase::Dragging | PointerPhase::ArmedInside);
            let raw_t = if phase == PointerPhase::Dragging {
                let dx = inter.session.delta()[0];
                let start_t = if env.initial_on { 1.0 } else { 0.0 };
                let unclamped = start_t + dx / travel;
                if env.reduce_motion {
                    unclamped.clamp(0.0, 1.0)
                } else {
                    rubber_band_signed(unclamped, 0.0, 1.0, env.rubber_limit, env.rubber_coeff)
                }
            } else {
                inter.position.target()
            };
            let t = raw_t;
            let [sx, sy] = if phase == PointerPhase::Dragging && !env.reduce_motion {
                let vx = inter.session.velocity_px_per_sec()[0].abs();
                let gain = (env.velocity_stretch / 0.14).clamp(0.0, 3.0);
                let extra = (vx * 0.00018 * gain).clamp(0.0, 0.18);
                let sx = 1.0 + extra;
                [sx, 1.0 / sx.sqrt()]
            } else {
                [1.0, 1.0]
            };
            let lens_rect = expand_switch_lens_rect(scaled_switch_lens_rect(
                switch_knob_rect_at(env.metrics, t, 1.0, sx, sy),
                env.lens_expand_scale,
            ));
            let rest_rect = switch_knob_rect_at(env.metrics, t, 0.0, 1.0, 1.0);
            let fill = if engaged {
                lerp_color(
                    env.colors.off_pressed,
                    env.colors.on_pressed,
                    t.clamp(0.0, 1.0),
                )
            } else {
                lerp_color(env.colors.off_idle, env.colors.on_idle, t.clamp(0.0, 1.0))
            };
            if env.reduce_motion {
                tracker.lens_rect.snap(lens_rect);
                tracker.idle_rect.snap(rest_rect);
                tracker.track_fill.snap(fill);
            } else if phase == PointerPhase::Dragging {
                tracker.lens_rect.set(lens_rect);
                tracker.idle_rect.snap(rest_rect);
                tracker.track_fill.snap(fill);
            } else {
                tracker.lens_rect.set(lens_rect);
                tracker.idle_rect.set(rest_rect);
                tracker.track_fill.set(fill);
            }
            if engaged {
                tracker.idle_opacity.set(0.0);
                tracker.lens_opacity.set(1.0);
            } else {
                tracker.idle_opacity.set(1.0);
                tracker.lens_opacity.set(0.0);
            }
            tx.live_only();
            None
        }
        Phase::Up => {
            tracker.dragging_active.store(false, Ordering::Relaxed);
            let committed = if d.cancelled() {
                inter.cancel(env.reduce_motion);
                None
            } else {
                inter.pointer_up([logical_x, d.y], inside, env.reduce_motion)
            };
            let final_on = committed.unwrap_or(env.initial_on);
            let (final_rest, final_clicked) = MacSwitch::knob_geometries(env.metrics, final_on);
            let final_clicked = expand_switch_lens_rect(scaled_switch_lens_rect(
                final_clicked,
                env.lens_expand_scale,
            ));
            let final_fill = if final_on {
                env.colors.on_idle
            } else {
                env.colors.off_idle
            };
            if env.reduce_motion {
                tracker.idle_rect.snap(final_rest);
                tracker.lens_rect.snap(final_clicked);
                tracker.idle_opacity.snap(1.0);
                tracker.lens_opacity.snap(0.0);
                tracker.track_fill.snap(final_fill);
            } else {
                tracker.idle_rect.set(final_rest);
                tracker.lens_rect.set(final_clicked);
                tracker.idle_opacity.set(1.0);
                tracker.lens_opacity.set(0.0);
                tracker.track_fill.set(final_fill);
            }
            let toggled = committed.is_some_and(|next| next != env.initial_on);
            if !toggled {
                tx.live_only();
            }
            committed.filter(|&next| next != env.initial_on)
        }
    }
}

type BindSwitchToggleFn = Box<dyn FnOnce(El, Arc<SwitchLiveTracker>, SwitchDragEnv) -> El>;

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
                .on_press_tx(move |s: &mut S, tx: &mut Tx| {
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

    #[allow(clippy::too_many_lines)]
    pub fn build(self, theme: &MacTheme) -> El {
        let eff_theme = resolved_theme(theme, self.size, self.context);
        let eff_state = effective_state(self.state, self.disabled);
        let enabled = eff_state != ControlState::Disabled;
        let metrics = SwitchSizeMetrics::for_size(eff_theme.control_size);
        let phys = eff_theme
            .resolve_component_tuning(OpticalComponentKind::Switch)
            .physics;
        let palette = eff_theme.palette();
        let settle_bounce = (1.0 - phys.settle_damping).clamp(0.0, 0.45);
        let motion = MacMotion::resolve(
            Spring::new(phys.settle_response_s.clamp(0.06, 0.80), settle_bounce),
            eff_theme.reduce_motion,
        );
        let press_bounce = (1.0 - phys.press_damping).clamp(0.0, 0.45);
        let lens_spring = MacMotion::resolve(
            Spring::new(phys.press_response_s.clamp(0.05, 0.60), press_bounce),
            eff_theme.reduce_motion,
        );
        let jelly_bounce = (1.0 - phys.jelly_damping).clamp(0.0, 0.72);
        let jelly_spring = MacMotion::resolve(
            Spring::new(0.24, jelly_bounce),
            eff_theme.reduce_motion,
        );
        let color_spring = MacMotion::resolve(SPRING_CONTROL, eff_theme.reduce_motion);

        let (rest_rect, clicked_rect_raw) = Self::knob_geometries(metrics, self.on);
        let clicked_rect = scaled_switch_lens_rect(clicked_rect_raw, phys.lens_expand_scale);
        let forced_lens = eff_state == ControlState::Pressed || (self.lens_active && enabled);
        let colors = resolve_switch_track_colors(&eff_theme, eff_state, !enabled);

        let static_track_fill = if let Some(sample) = self.sample_override {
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
        } else if self.on {
            if forced_lens {
                colors.on_pressed
            } else {
                colors.on_idle
            }
        } else if forced_lens {
            colors.off_pressed
        } else {
            colors.off_idle
        };

        let idle_knob_fill = kit_knob_idle_fill(&eff_theme, enabled);
        let idle_shadow = Shadow {
            x: 0.0,
            y: 3.0,
            blur: 36.0,
            spread: 0.0,
            color: Color::BLACK.alpha(0.05),
            inset: false,
        };

        let make_idle_knob = |rect: [f32; 4]| {
            // True horizontal stadium capsule (`r = h / 2`, NO continuous-corner egg squishing!)
            // preserving macOS 27's sleek ~1.60:1 elongated horizontal pill proportions.
            let pill_r = rect[3] * 0.5;
            let mut k = el()
                .key("thumb")
                .size(rect[2], rect[3])
                .absolute(rect[0], rect[1])
                .radius(pill_r)
                .fill(idle_knob_fill)
                .box_shadow(idle_shadow)
                .token_motion(motion)
                .a11y_hidden();
            if eff_theme.high_contrast || eff_theme.reduce_transparency {
                let ring = if eff_theme.dark {
                    Color::BLACK.alpha(0.32)
                } else {
                    Color::BLACK.alpha(0.24)
                };
                k = k.border(eff_theme.hairline_dip(), ring);
            }
            k
        };

        let make_lens_knob = |rect: [f32; 4], presence: f32| {
            // Official `4348:9096` `Glass Effect` expands `+1.0 DIP` on all 4 sides around
            // `_Knob Clicked` (`(W+2)×(H+2)`), rendered with `Switch` live optical tuning (`Lip Bezel`
            // by default) from the unified Optical & Physics registry.
            let gw = rect[2] + 2.0;
            let gh = rect[3] + 2.0;
            let lens_base = el()
                .key("thumb-lens")
                .size(gw, gh)
                .absolute(rect[0] - 1.0, rect[1] - 1.0)
                .token_motion(jelly_spring)
                .a11y_hidden();
            apply_magnify_lens_for_component(
                lens_base,
                &eff_theme,
                OpticalComponentKind::Switch,
                gh * 0.5,
                presence,
                true,
                [1.0, 1.0, 0.0, 0.0],
            )
        };

        // Static / explicitly driven rendering path (gallery states, disabled, or external sample).
        let use_live_tracker =
            enabled && eff_state == ControlState::Rest && !forced_lens && self.sample_override.is_none();

        let track_pill_r = metrics.track_height * 0.5;
        let mut track_base = el()
            .key("track")
            .size(metrics.track_width, metrics.track_height)
            .radius(track_pill_r)
            .token_motion(color_spring)
            .focus_ring_radius(track_pill_r);

        if colors.border.a > 0.0 {
            track_base = track_base.border(eff_theme.hairline_dip(), colors.border);
        }
        if colors.use_over_glass_blend && !self.on && !use_live_tracker {
            let blend = if eff_theme.dark {
                FigmaBlendMode::LinearDodge
            } else {
                FigmaBlendMode::LinearBurn
            };
            track_base = apply_vibrant_blend(track_base, &eff_theme, static_track_fill, blend);
        } else if !use_live_tracker {
            track_base = track_base.fill(static_track_fill);
        }

        let track_base = apply_focus_ring_state(
            track_base,
            eff_state == ControlState::Focus,
            Some(CAPSULE_RADIUS_DIP),
            &eff_theme,
        );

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

        let build_label_children = |mut r: El, label: Option<String>, desc: Option<String>| {
            if let Some(l) = label {
                r = r.label(l.clone());
                if !self.hide_label || desc.is_some() {
                    let mut text_col = col().key("content").gap(2.0).shrink().a11y_hidden();
                    if !self.hide_label {
                        let style = MacTypography::control_label(eff_theme.control_size, false);
                        let fg = if enabled {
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
        };

        if let Some(sample) = self.sample_override {
            let rect = switch_knob_rect_at(
                metrics,
                sample.position,
                sample.lens_presence,
                sample.scale_x,
                sample.scale_y,
            );
            let mut track = track_base;
            if sample.lens_presence < 0.999 {
                track = track.child(make_idle_knob(rect).opacity(1.0 - sample.lens_presence));
            }
            if sample.lens_presence > 0.001 {
                track = track.child(make_lens_knob(rect, sample.lens_presence));
            }
            root = root.child(track);
            root = build_label_children(root, self.label, self.description);
            return self.acts.apply(root, enabled);
        }

        if !use_live_tracker {
            let track = if forced_lens {
                track_base.child(make_lens_knob(clicked_rect, 1.0))
            } else {
                track_base.child(make_idle_knob(rest_rect))
            };
            root = root.child(track);
            root = build_label_children(root, self.label, self.description);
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
            velocity_stretch: phys.velocity_stretch,
            lens_expand_scale: phys.lens_expand_scale,
            rubber_limit: phys.rubber_limit,
            rubber_coeff: phys.rubber_coeff,
        };
        let label = self.label;
        let desc = self.description;
        let bind_toggle = self.bind_toggle;
        let initial_tracker = if let Some(ref k) = self.key {
            let t = cached_switch_tracker(k, rest_rect, clicked_rect, self.on, static_track_fill);
            t.sync_rest(
                metrics,
                self.on,
                false,
                static_track_fill,
                eff_theme.reduce_motion,
            );
            t
        } else {
            Arc::new(SwitchLiveTracker::new(
                rest_rect,
                clicked_rect,
                self.on,
                static_track_fill,
            ))
        };

        let idle_knob = make_idle_knob(rest_rect)
            .live_rect(initial_tracker.idle_rect.smooth(motion))
            .live_opacity(initial_tracker.idle_opacity.smooth(lens_spring));
        let lens_knob = make_lens_knob(clicked_rect, 1.0)
            .live_rect(initial_tracker.lens_rect.smooth(jelly_spring))
            .live_opacity(initial_tracker.lens_opacity.smooth(lens_spring));

        let mut track = track_base;
        if colors.use_over_glass_blend && !self.on {
            let blend = if eff_theme.dark {
                FigmaBlendMode::LinearDodge
            } else {
                FigmaBlendMode::LinearBurn
            };
            track = apply_vibrant_blend(track, &eff_theme, static_track_fill, blend);
        }
        let track = track
            .live_fill(initial_tracker.track_fill.smooth(color_spring))
            .child(idle_knob)
            .child(lens_knob);

        root = root.child(track);
        root = build_label_children(root, label, desc);

        if let Some(bind) = bind_toggle {
            bind(root, initial_tracker, drag_env)
        } else {
            root.on_drag_any(move |d: &mut Drag, tx: &mut Tx| {
                let _ = step_switch_drag_live(&initial_tracker, drag_env, d, tx);
            })
        }
    }
}

// ---------------------------------------------------------------------------
// Shared Checkbox & Radio Color / Blend Helpers (`497:3757`, `121:12141`, `_Kit/Glyphs`)
// ---------------------------------------------------------------------------

struct ToggleBoxStyle {
    fill: Color,
    glyph_color: Color,
    border: Color,
    use_over_glass_blend: bool,
    hover_overlay: Color,
    press_overlay: Color,
}

fn resolve_toggle_box_style(
    theme: &MacTheme,
    state: ControlState,
    on: bool,
    window_active: bool,
    is_radio: bool,
) -> ToggleBoxStyle {
    let over_glass = theme.context == SurfaceContext::OverGlass;
    let disabled = state == ControlState::Disabled;
    let pressed = state == ControlState::Pressed;
    let hovered = state == ControlState::Hover;
    let base_ink = if theme.dark { Color::WHITE } else { Color::BLACK };
    let vib_blend = if theme.dark {
        FigmaBlendMode::LinearDodge
    } else {
        FigmaBlendMode::LinearBurn
    };

    if theme.reduce_transparency {
        let fill = if on && window_active {
            let a = theme.accent_color();
            if disabled {
                a.alpha(0.95)
            } else if pressed {
                over_color(base_ink.alpha(0.14), a).alpha(0.99)
            } else {
                a.alpha(0.99)
            }
        } else if theme.dark {
            srgb_rgba(52, 54, 62, if disabled { 0.95 } else { 0.98 })
        } else {
            srgb_rgba(224, 226, 232, if disabled { 0.95 } else { 0.98 })
        };
        let glyph_color = if on && window_active {
            Color::WHITE.alpha(if disabled { 0.72 } else { 1.0 })
        } else if disabled {
            base_ink.alpha(0.45)
        } else {
            base_ink.alpha(0.85)
        };
        let border = base_ink.alpha(if theme.high_contrast { 0.60 } else { 0.28 });
        return ToggleBoxStyle {
            fill,
            glyph_color,
            border,
            use_over_glass_blend: false,
            hover_overlay: base_ink.alpha(0.06),
            press_overlay: base_ink.alpha(0.12),
        };
    }

    if on && window_active {
        let spec = theme.control_bg(ControlBgRole::Controls, state, true, true);
        // Official `497:3837` / `497:3130`: Active Disabled On applies `0.45` ONLY to the BG layer
        // and `0.50` to the white glyph, while keeping label at `Labels/Tertiary` without
        // compounding `layer_opacity`.
        let fill = if disabled {
            spec.fill.alpha(0.45)
        } else if pressed {
            let mod_c = if theme.dark {
                srgb_rgba(20, 20, 20, 1.0)
            } else {
                srgb_rgba(230, 230, 230, 1.0)
            };
            blend_srgb_over(
                if over_glass {
                    theme.accent.vibrant(theme.dark, theme.high_contrast)
                } else {
                    theme.accent_color()
                },
                mod_c,
                vib_blend,
            )
        } else {
            spec.fill
        };
        let glyph_color = if disabled {
            spec.fg.alpha(0.50)
        } else {
            spec.fg
        };
        return ToggleBoxStyle {
            fill,
            glyph_color,
            border: spec.border,
            use_over_glass_blend: false,
            hover_overlay: spec.hover_overlay,
            press_overlay: spec.press_overlay,
        };
    }

    // Off or Inactive On (`!window_active`):
    // - Inactive Idle On: Checkbox BG `0.14` (`497:3787`), Radio BG `0.10` (`495:6876`).
    // - Off Idle: `0.10`, Pressed: `0.19`, Disabled: `0.05`, zero stroke.
    // - Glyph (`_Kit/Glyphs Style=Neutral`): `0.70` Idle/Pressed, `0.22` Disabled.
    let bg_alpha = if disabled {
        0.05
    } else if pressed {
        0.19
    } else if hovered {
        if on {
            if is_radio { 0.14 } else { 0.17 }
        } else {
            0.14
        }
    } else if on {
        if is_radio { 0.10 } else { 0.14 }
    } else {
        0.10
    };
    let glyph_alpha = if disabled { 0.22 } else { 0.70 };
    let border = if theme.high_contrast {
        base_ink.alpha(0.55)
    } else {
        Color::TRANSPARENT
    };

    ToggleBoxStyle {
        fill: base_ink.alpha(bg_alpha),
        glyph_color: base_ink.alpha(glyph_alpha),
        border,
        use_over_glass_blend: over_glass,
        hover_overlay: base_ink.alpha(if over_glass { 0.05 } else { 0.03 }),
        press_overlay: base_ink.alpha(if over_glass { 0.10 } else { 0.09 }),
    }
}

/// Official macOS 27 tri-state checkbox (`Unchecked / Checked / Mixed`).
pub struct MacCheckbox {
    check: CheckState,
    label: Option<String>,
    hide_label: bool,
    description: Option<String>,
    size: Option<ControlSize>,
    context: Option<SurfaceContext>,
    state: ControlState,
    disabled: bool,
    window_active: bool,
    key: Option<String>,
    acts: ControlActs,
}

impl MacCheckbox {
    pub fn new(check: CheckState) -> Self {
        Self {
            check,
            label: None,
            hide_label: false,
            description: None,
            size: None,
            context: None,
            state: ControlState::Rest,
            disabled: false,
            window_active: true,
            key: None,
            acts: ControlActs::default(),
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

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn on_toggle<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.acts.press(f);
        self
    }

    pub fn on_toggle_tx<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.acts.press_tx(f);
        self
    }

    /// Official icon box size so `MacIcon::CHECKMARK`'s filled bezier renders at exact
    /// `CHECKBOX_CHECKMARK_WIDTH × CHECKBOX_CHECKMARK_HEIGHT` (`7.78×7.55`..`11.72×11.30`).
    #[inline]
    pub fn checkmark_icon_size(size: ControlSize) -> f32 {
        let box_side = CHECKBOX_WIDTH.for_size(size);
        let check_w = CHECKBOX_CHECKMARK_WIDTH.for_size(size);
        let check_h = CHECKBOX_CHECKMARK_HEIGHT.for_size(size);
        let target = check_w.max(check_h);
        (target / CHECKMARK_VIEWBOX_FILL_RATIO).min(box_side * 0.94)
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let eff_theme = resolved_theme(theme, self.size, self.context);
        let eff_state = effective_state(self.state, self.disabled);
        let enabled = eff_state != ControlState::Disabled;
        let palette = eff_theme.palette();
        let sz = eff_theme.control_size;

        let box_side = CHECKBOX_WIDTH.for_size(sz);
        let radius = CHECKBOX_RADIUS.for_size(sz);
        let label_gap = RADIO_SPACING.for_size(sz);
        let dash_w = RADIO_DASH_WIDTH.for_size(sz);
        let dash_h = RADIO_DASH_HEIGHT.for_size(sz);
        let on = self.check.is_on();
        let style = resolve_toggle_box_style(&eff_theme, eff_state, on, self.window_active, false);

        let glyph = match self.check {
            CheckState::Checked => icon(&MacIcon::CHECKMARK, Self::checkmark_icon_size(sz))
                .key("mark")
                .color(style.glyph_color)
                .a11y_hidden(),
            CheckState::Mixed => el()
                .key("mark")
                .size(dash_w, dash_h)
                .radius(dash_h * 0.5)
                .fill(style.glyph_color)
                .a11y_hidden(),
            CheckState::Unchecked => el().key("mark").opacity(0.0).a11y_hidden(),
        };

        let mut box_el = el()
            .key("control")
            .size(box_side, box_side)
            .center()
            .radius(radius)
            .continuous_corners()
            .token_motion(MacMotion::resolve(SPRING_CONTROL, eff_theme.reduce_motion))
            .focus_ring_radius(radius);

        if style.use_over_glass_blend {
            let blend = if eff_theme.dark {
                FigmaBlendMode::LinearDodge
            } else {
                FigmaBlendMode::LinearBurn
            };
            box_el = apply_vibrant_blend(box_el, &eff_theme, style.fill, blend);
        } else {
            box_el = box_el.fill(style.fill);
        }
        if style.border.a > 0.0 {
            box_el = box_el.border(eff_theme.hairline_dip(), style.border);
        }
        if eff_state == ControlState::Rest && enabled {
            box_el = box_el
                .hover(style.hover_overlay)
                .press(style.press_overlay);
            let (down, up) = MacMotion::press_pair(eff_theme.reduce_motion);
            box_el = box_el.press_motion(down, up);
            if !eff_theme.reduce_motion {
                box_el = box_el.press_scale(TOGGLE_ARMED_PRESS_SCALE);
            }
        }
        box_el = apply_focus_ring_state(
            box_el,
            eff_state == ControlState::Focus,
            Some(radius),
            &eff_theme,
        )
        .child(glyph);

        let mut root = row()
            .role("checkbox")
            .gap(label_gap)
            .center_y()
            .focusable(enabled)
            .disabled(!enabled)
            .child(box_el);

        root = match self.check {
            CheckState::Unchecked => root.checked(false),
            CheckState::Checked => root.checked(true),
            CheckState::Mixed => root.checked_mixed(),
        };

        if let Some(k) = self.key {
            root = root.key(k);
        }

        if let Some(l) = self.label {
            root = root.label(l.clone());
            if !self.hide_label || self.description.is_some() {
                let mut text_col = col().key("content").gap(2.0).shrink().a11y_hidden();
                if !self.hide_label {
                    let font = MacTypography::control_label(sz, false);
                    let fg = if enabled {
                        palette.label_primary
                    } else {
                        palette.label_tertiary
                    };
                    text_col = text_col.child(text(l).key("label").font(font).color(fg));
                }
                if let Some(d) = &self.description {
                    let desc_font = MacTypography::style(
                        crate::tokens::typography::MacTextRole::Subheadline,
                        false,
                    );
                    text_col = text_col.child(
                        text(d.clone())
                            .key("description")
                            .font(desc_font)
                            .color(palette.label_secondary)
                            .wrap(),
                    );
                }
                root = root.child(text_col);
            }
        }
        if let Some(d) = self.description {
            root = root.description(d);
        }

        self.acts.apply(root, enabled)
    }
}

/// Official macOS 27 circular radio button supporting `Unchecked / Checked / Mixed` tri-state
/// (`Toggles - Radio Buttons 121:12141`).
pub struct MacRadio {
    label: String,
    check: CheckState,
    description: Option<String>,
    size: Option<ControlSize>,
    context: Option<SurfaceContext>,
    state: ControlState,
    disabled: bool,
    window_active: bool,
    key: Option<String>,
    acts: ControlActs,
}

impl MacRadio {
    /// Creates a binary radio button (`selected == true` -> `CheckState::Checked`).
    pub fn new(label: impl Into<String>, selected: bool) -> Self {
        Self::with_state(label, CheckState::from(selected))
    }

    /// Creates a tri-state radio button (`Unchecked`, `Checked`, or `Mixed` dash).
    pub fn with_state(label: impl Into<String>, check: CheckState) -> Self {
        Self {
            label: label.into(),
            check,
            description: None,
            size: None,
            context: None,
            state: ControlState::Rest,
            disabled: false,
            window_active: true,
            key: None,
            acts: ControlActs::default(),
        }
    }

    /// Overrides the tri-state selection (`Unchecked / Checked / Mixed`).
    pub fn check_state(mut self, check: CheckState) -> Self {
        self.check = check;
        self
    }

    /// Convenience toggle for `CheckState::Mixed` horizontal dash state.
    pub fn mixed(mut self, mixed: bool) -> Self {
        if mixed {
            self.check = CheckState::Mixed;
        }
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

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn on_select<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.acts.press(f);
        self
    }

    pub fn on_select_tx<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.acts.press_tx(f);
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let eff_theme = resolved_theme(theme, self.size, self.context);
        let eff_state = effective_state(self.state, self.disabled);
        let enabled = eff_state != ControlState::Disabled;
        let palette = eff_theme.palette();
        let sz = eff_theme.control_size;

        let outer = RADIO_WIDTH.for_size(sz);
        let dot_side = RADIO_DOT_WIDTH.for_size(sz);
        let dash_w = RADIO_DASH_WIDTH.for_size(sz);
        let dash_h = RADIO_DASH_HEIGHT.for_size(sz);
        let label_gap = RADIO_SPACING.for_size(sz);
        let radius = outer * 0.5;
        let on = self.check.is_on();
        let style = resolve_toggle_box_style(&eff_theme, eff_state, on, self.window_active, true);

        let mut circle = el()
            .key("control")
            .size(outer, outer)
            .center()
            .radius(radius)
            .token_motion(MacMotion::resolve(SPRING_CONTROL, eff_theme.reduce_motion))
            .focus_ring_radius(radius);

        if style.use_over_glass_blend {
            let blend = if eff_theme.dark {
                FigmaBlendMode::LinearDodge
            } else {
                FigmaBlendMode::LinearBurn
            };
            circle = apply_vibrant_blend(circle, &eff_theme, style.fill, blend);
        } else {
            circle = circle.fill(style.fill);
        }
        if style.border.a > 0.0 {
            circle = circle.border(eff_theme.hairline_dip(), style.border);
        }
        if eff_state == ControlState::Rest && enabled {
            circle = circle
                .hover(style.hover_overlay)
                .press(style.press_overlay);
            let (down, up) = MacMotion::press_pair(eff_theme.reduce_motion);
            circle = circle.press_motion(down, up);
            if !eff_theme.reduce_motion {
                circle = circle.press_scale(TOGGLE_ARMED_PRESS_SCALE);
            }
        }
        circle = apply_focus_ring_state(
            circle,
            eff_state == ControlState::Focus,
            Some(radius),
            &eff_theme,
        );

        // Official `Dot (4348:8545)` has ZERO shadow (`effects: []`); `Mixed` renders rounded dash.
        match self.check {
            CheckState::Checked => {
                let dot = el()
                    .key("dot")
                    .size(dot_side, dot_side)
                    .radius(dot_side * 0.5)
                    .fill(style.glyph_color)
                    .a11y_hidden();
                circle = circle.child(dot);
            }
            CheckState::Mixed => {
                let dash = el()
                    .key("dash")
                    .size(dash_w, dash_h)
                    .radius(dash_h * 0.5)
                    .fill(style.glyph_color)
                    .a11y_hidden();
                circle = circle.child(dash);
            }
            CheckState::Unchecked => {}
        }

        let label_style = MacTypography::control_label(sz, false);
        let label_fg = if enabled {
            palette.label_primary
        } else {
            palette.label_tertiary
        };
        let mut words = col()
            .key("content")
            .gap(2.0)
            .shrink()
            .a11y_hidden()
            .child(
                text(self.label.clone())
                    .key("label")
                    .font(label_style)
                    .color(label_fg),
            );
        if let Some(d) = &self.description {
            let desc_style = MacTypography::style(
                crate::tokens::typography::MacTextRole::Subheadline,
                false,
            );
            words = words.child(
                text(d.clone())
                    .key("description")
                    .font(desc_style)
                    .color(palette.label_secondary)
                    .wrap(),
            );
        }

        let mut root = row()
            .role("radio")
            .label(self.label)
            .gap(label_gap)
            .center_y()
            .focusable(enabled)
            .focus_selected(self.check == CheckState::Checked)
            .disabled(!enabled)
            .child(circle)
            .child(words);

        root = match self.check {
            CheckState::Unchecked => root.checked(false),
            CheckState::Checked => root.checked(true),
            CheckState::Mixed => root.checked_mixed(),
        };

        if let Some(d) = self.description {
            root = root.description(d);
        }
        if let Some(k) = self.key {
            root = root.key(k);
        }

        self.acts.apply(root, enabled)
    }
}

type BindRadioGroupKeysFn = Box<dyn FnOnce(El, usize, Option<usize>) -> El>;

/// Group of mutually exclusive [`MacRadio`] options with single-Tab-stop roving focus,
/// keyboard arrow selection wrap-around (`interactions.md` §1.2), and dedicated row/column gaps.
pub struct MacRadioGroup {
    options: Vec<String>,
    selected: Option<usize>,
    label: Option<String>,
    orientation: Orientation,
    size: Option<ControlSize>,
    context: Option<SurfaceContext>,
    state: ControlState,
    disabled: bool,
    window_active: bool,
    key: Option<String>,
    on_select: Option<Rc<dyn Fn(usize) -> ControlActs>>,
    bind_keys: Option<BindRadioGroupKeysFn>,
}

impl MacRadioGroup {
    pub fn new<S: AsRef<str>>(options: &[S], selected: Option<usize>) -> Self {
        Self {
            options: options.iter().map(|s| s.as_ref().to_owned()).collect(),
            selected,
            label: None,
            orientation: Orientation::Vertical,
            size: None,
            context: None,
            state: ControlState::Rest,
            disabled: false,
            window_active: true,
            key: None,
            on_select: None,
            bind_keys: None,
        }
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn orientation(mut self, orientation: Orientation) -> Self {
        self.orientation = orientation;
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

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn on_select<S: 'static>(self, f: impl Fn(&mut S, usize) + Clone + 'static) -> Self {
        self.on_select_tx(move |s: &mut S, idx, _| f(s, idx))
    }

    pub fn on_select_tx<S: 'static>(
        mut self,
        f: impl Fn(&mut S, usize, &mut Tx) + Clone + 'static,
    ) -> Self {
        let f_item = f.clone();
        self.on_select = Some(Rc::new(move |idx| {
            let f_cb = f_item.clone();
            let mut acts = ControlActs::default();
            acts.press_tx(move |s: &mut S, tx: &mut Tx| f_cb(s, idx, tx));
            acts
        }));
        self.bind_keys = Some(Box::new(move |el_in: El, count: usize, selected: Option<usize>| {
            if count == 0 {
                return el_in;
            }
            let f_key = f.clone();
            el_in.on_key(move |s: &mut S, ev: &KeyEvent, tx: &mut Tx| {
                let step = match ev.key {
                    Key::Down | Key::Right => 1isize,
                    Key::Up | Key::Left => -1isize,
                    _ => return false,
                };
                let cur = selected.unwrap_or(0).min(count - 1) as isize;
                let next = (cur + step).rem_euclid(count as isize) as usize;
                f_key(s, next, tx);
                tx.focus(format!("radio-{next}"), true);
                true
            })
        }));
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let eff_theme = resolved_theme(theme, self.size, self.context);
        let eff_state = effective_state(self.state, self.disabled);
        let enabled = eff_state != ControlState::Disabled;
        let palette = eff_theme.palette();
        let sz = eff_theme.control_size;

        let mut items = match self.orientation {
            Orientation::Vertical => col()
                .gap(RADIO_GROUP_VERTICAL_GAP.for_size(sz))
                .items_start(),
            Orientation::Horizontal => row()
                .gap(RADIO_GROUP_HORIZONTAL_GAP.for_size(sz))
                .center_y(),
        };

        let n = self.options.len();
        for (i, opt) in self.options.into_iter().enumerate() {
            let is_sel = self.selected == Some(i);
            let mut radio = MacRadio::new(opt, is_sel)
                .key(format!("radio-{i}"))
                .size(sz)
                .context(eff_theme.context)
                .state(eff_state)
                .disabled(!enabled)
                .window_active(self.window_active);
            if let Some(cb) = &self.on_select {
                radio.acts = cb(i);
            }
            items = items.child(radio.build(&eff_theme).position_in_set(i + 1, n));
        }

        let mut root = col()
            .role("radiogroup")
            .orientation(self.orientation)
            .focus_group()
            .gap(6.0)
            .items_start()
            .disabled(!enabled);

        if let Some(k) = self.key {
            root = root.key(k);
        }
        if let Some(l) = self.label {
            let style = MacTypography::control_label(sz, true);
            root = root.label(l.clone()).child(
                text(l)
                    .key("group-label")
                    .font(style)
                    .color(palette.label_secondary)
                    .a11y_hidden(),
            );
        }

        root = root.child(items);
        if enabled && let Some(bind) = self.bind_keys {
            root = bind(root, n, self.selected);
        }
        root
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use rune::{Cx, Env, Mods, Runtime};

    #[derive(Default)]
    struct App {
        sw: bool,
        chk: CheckState,
        radio_idx: usize,
    }

    fn rect_of(rt: &Runtime<App>, key: &str) -> [f32; 4] {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .expect("keyed element")
            .rect
    }

    #[test]
    fn switch_magnify_lens_geometry_matches_exact_macos27_five_size_overhang() {
        let expected = [
            (ControlSize::Mini, (21.0, 13.0), (33.0, 20.0), -5.0, 8.0, -2.0),
            (ControlSize::Small, (26.0, 16.0), (40.0, 26.0), -5.0, 9.0, -3.0),
            (ControlSize::Medium, (32.0, 20.0), (50.0, 31.0), -6.0, 10.0, -3.5),
            (ControlSize::Large, (38.0, 24.0), (59.0, 37.0), -6.5, 11.5, -4.5),
            (ControlSize::ExtraLarge, (47.0, 30.0), (73.0, 46.0), -9.0, 16.0, -5.0),
        ];

        for (sz, (rw, rh), (cw, ch), off_x, on_x, cy) in expected {
            let m = SwitchSizeMetrics::for_size(sz);
            let (rest_off, clicked_off) = MacSwitch::knob_geometries(m, false);
            let (rest_on, clicked_on) = MacSwitch::knob_geometries(m, true);

            assert_eq!((rest_off[2], rest_off[3]), (rw, rh), "rest size {sz:?}");
            assert_eq!((clicked_off[2], clicked_off[3]), (cw, ch), "clicked size {sz:?}");
            assert!((clicked_off[0] - off_x).abs() < 1e-4, "off_x {sz:?}: {}", clicked_off[0]);
            assert!((clicked_on[0] - on_x).abs() < 1e-4, "on_x {sz:?}: {}", clicked_on[0]);
            assert!((clicked_off[1] - cy).abs() < 1e-4, "cy {sz:?}: {}", clicked_off[1]);
            assert!(clicked_on[0] < rest_on[0], "clicked on overhangs inward too {sz:?}");
        }
    }

    #[test]
    fn switch_interaction_physics_supports_prepress_rubberband_stretch_and_flick() {
        let t0 = Instant::now();
        let mut inter = MacSwitchInteraction::new(false);

        // Press engages MagnifyLens and pre-press micro-retraction to 0.06.
        inter.pointer_down_at(t0, [10.0, 10.0], 18.0, false, false);
        assert!((inter.position.target() - 0.06).abs() < 1e-5);
        assert!((inter.glass.active_spring.target() - 1.0).abs() < 1e-5);

        // Drag far right past 1.0 -> rubber-band caps below 1.09, velocity stretches scale_x > 1.0.
        inter.pointer_move_at(t0 + Duration::from_millis(20), [28.0, 10.0], true, false);
        inter.pointer_move_at(t0 + Duration::from_millis(40), [46.0, 10.0], true, false);
        let sample = inter.step(1.0 / 60.0, false);
        assert!(sample.position > 1.0 && sample.position < 1.0 + RUBBER_BAND_CONTROL_LIMIT);
        assert!(sample.scale_x > 1.0 && sample.scale_x <= 1.14);
        assert!((sample.scale_x * sample.scale_y * sample.scale_y - 1.0).abs() < 1e-4);

        // Release commits On and collapses MagnifyLens.
        let committed = inter.pointer_up_at(t0 + Duration::from_millis(50), [46.0, 10.0], true, false);
        assert_eq!(committed, Some(true));
        assert_eq!(inter.glass.active_spring.target(), 0.0);

        // Flick test from Off: move only 40% of travel quickly -> inertial projection crosses 0.5!
        let mut flick = MacSwitchInteraction::new(false);
        flick.pointer_down_at(t0, [0.0, 10.0], 20.0, false, false);
        flick.pointer_move_at(t0 + Duration::from_millis(20), [8.0, 10.0], true, false);
        let flick_res = flick.pointer_up_at(t0 + Duration::from_millis(30), [8.0, 10.0], true, false);
        assert_eq!(flick_res, Some(true), "fast 40% flick must project past 0.5");

        // Reduce Motion suppresses pre-press & velocity stretch and snaps immediately.
        let mut rm = MacSwitchInteraction::new(false);
        rm.pointer_down_at(t0, [0.0, 10.0], 20.0, false, true);
        let s_rm = rm.step(1.0 / 60.0, true);
        assert_eq!(s_rm.scale_x, 1.0);
        assert_eq!(s_rm.scale_y, 1.0);
        assert_eq!(s_rm.lens_presence, 1.0);
    }

    #[test]
    fn checkbox_and_radio_armed_press_escape_cancel_and_mixed_state_work() {
        let mut arm = MacPressArmInteraction::new(false);
        arm.pointer_down([8.0, 8.0], false);
        assert!((arm.scale.target() - 0.94).abs() < 1e-5);
        arm.pointer_move([80.0, 8.0], false, false);
        assert!((arm.scale.target() - 1.0).abs() < 1e-5);
        assert!(!arm.pointer_up([80.0, 8.0], false, false));

        arm.pointer_down([8.0, 8.0], false);
        arm.cancel(false);
        assert!((arm.scale.target() - 1.0).abs() < 1e-5);

        // Tri-state MacRadio Mixed renders centered dash with official RADIO_SPACING.
        fn radio_view(_: &(), _: &mut Cx<()>) -> El {
            let th = MacTheme::light();
            MacRadio::with_state("Mixed Option", CheckState::Mixed)
                .key("rad-mix")
                .build(&th)
        }
        let mut r_rt = Runtime::new((), radio_view, (200.0, 60.0), Env::new(false, 1.0));
        r_rt.frame(0.0);
        let dash = r_rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("dash"))
            .expect("mixed radio renders dash");
        assert!((dash.rect[2] - 6.5).abs() < 0.1 && (dash.rect[3] - 2.0).abs() < 0.1);
        let ctrl = r_rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("control"))
            .expect("radio control");
        let content = r_rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("content"))
            .expect("radio label content");
        assert!(
            ((content.rect[0] - (ctrl.rect[0] + ctrl.rect[2])) - 3.0).abs() < 0.25,
            "Medium radio label gap must equal RADIO_SPACING = 3.0 DIP"
        );
    }

    #[test]
    fn switch_checkbox_and_radio_group_interact_cleanly() {
        fn view(s: &App, _: &mut Cx<App>) -> El {
            let th = MacTheme::dark();
            col()
                .gap(10.0)
                .child(
                    MacSwitch::new(s.sw)
                        .key("sw")
                        .label("Wi-Fi")
                        .on_toggle(|s: &mut App| s.sw = !s.sw)
                        .build(&th),
                )
                .child(
                    MacCheckbox::new(s.chk)
                        .key("chk")
                        .label("Enable")
                        .on_toggle(|s: &mut App| s.chk = s.chk.toggled())
                        .build(&th),
                )
                .child(
                    MacRadioGroup::new(&["One", "Two", "Three"], Some(s.radio_idx))
                        .key("rg")
                        .on_select(|s: &mut App, i| s.radio_idx = i)
                        .build(&th),
                )
        }

        let mut rt = Runtime::new(
            App {
                sw: false,
                chk: CheckState::Mixed,
                radio_idx: 0,
            },
            view,
            (320.0, 280.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);

        let swr = rect_of(&rt, "sw");
        rt.pointer_down(swr[0] + 10.0, swr[1] + swr[3] * 0.5);
        rt.pointer_up(swr[0] + 10.0, swr[1] + swr[3] * 0.5);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.sw);

        let ckr = rect_of(&rt, "chk");
        rt.pointer_down(ckr[0] + 8.0, ckr[1] + ckr[3] * 0.5);
        rt.pointer_up(ckr[0] + 8.0, ckr[1] + ckr[3] * 0.5);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.chk, CheckState::Checked);

        let r2 = rect_of(&rt, "radio-2");
        rt.pointer_down(r2[0] + 8.0, r2[1] + r2[3] * 0.5);
        rt.pointer_up(r2[0] + 8.0, r2[1] + r2[3] * 0.5);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.radio_idx, 2);

        // Arrow key inside focused RadioGroup wraps around from 2 -> 0.
        rt.update(|_, tx| tx.focus("radio-2", true));
        rt.frame(0.0);
        rt.key(KeyEvent {
            key: Key::Down,
            mods: Mods::default(),
        });
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.radio_idx, 0);
    }
}

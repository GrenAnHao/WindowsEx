//! iPadOS-style bottom Home Indicator state machine, bidirectional morph choreography,
//! dual-contrast optical capsule rendering, and zero-FPS idle poll driver.
//!
//! Pure declarative Rune UI (`#![forbid(unsafe_code)]`, zero `windows*` dependencies).
//! All color values live in [`crate::colors`] and all spring presets live in [`crate::motion`]
//! per `architecture_lints` Gate 20.

use std::time::Duration;

use rune::{Color, Cx, El, Shadow, Spring, Transition, Tx, el};

use crate::colors::{
    home_indicator_core_fill, home_indicator_drop_shadow, home_indicator_outer_stroke,
};
use crate::motion::{
    AnalyticSpring1D, REDUCE_MOTION_MAX_FADE_MS, SPRING_HOME_INDICATOR_EMERGE,
};
use crate::tokens::{
    HOME_INDICATOR_ACTIVE_OPACITY, HOME_INDICATOR_BOTTOM_GAP_DIP,
    HOME_INDICATOR_EMERGE_OFFSET_Y_DIP, HOME_INDICATOR_EMERGE_START_WIDTH_DIP,
    HOME_INDICATOR_FULLSCREEN_IDLE_OPACITY, HOME_INDICATOR_HEIGHT_DIP,
    HOME_INDICATOR_IDLE_DELAY_SECS, HOME_INDICATOR_IDLE_FADE_SECS, HOME_INDICATOR_IDLE_OPACITY,
    HOME_INDICATOR_IMMERSIVE_FADE_SECS, HOME_INDICATOR_RADIUS_DIP, HOME_INDICATOR_SHADOW_BLUR_DIP,
    HOME_INDICATOR_STROKE_WIDTH_DIP, HOME_INDICATOR_WAKE_EXPAND_WIDTH_DIP,
    HOME_INDICATOR_WAKE_FADE_SECS, HOME_INDICATOR_WIDTH_DIP, HOME_INDICATOR_WINDOW_HEIGHT_DIP,
    HOME_INDICATOR_WINDOW_WIDTH_DIP,
};

const REDUCE_MOTION_FADE_SECS: f32 = (REDUCE_MOTION_MAX_FADE_MS as f32) / 1000.0;
const FRAME_INTERVAL_SECS: f64 = 1.0 / 120.0;

/// Lifecycle phase of the bottom Home Indicator capsule.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HomeIndicatorPhase {
    /// Fully hidden (`opacity == 0.0`); 0 fps sleep.
    Hidden,
    /// Emerging from bottom (`+8 DIP -> 0 DIP`, `96 -> 134 DIP`) as Dock finishes retracting.
    Emerging,
    /// Holding crisp guidance opacity (`0.80`) for `2.5 s` with 0 intermediate redraws.
    ActiveHold,
    /// Smooth `300 ms` dim from `0.80` down to resting opacity (`0.42` normal / `0.28` fullscreen).
    DimmingToIdle,
    /// Resting subtle state (`0.42` / `0.28`); strictly 0 fps zero-redraw sleep.
    IdleSettled,
    /// Waking Dock (`90 ms` expand `134 -> 184 DIP` + fade to `0.0`), then transitions to [`Self::Hidden`].
    WakeMorphing,
    /// Soft fadeout (`140 ms`) when immersive fullscreen game/video auto-hide engages.
    ImmersiveHiding,
}

/// Step outcome returned by [`HomeIndicatorState::step_secs`] and [`HomeIndicatorState::tick_at`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HomeIndicatorTickResult {
    /// `true` when visual capsule geometry or opacity changed and Rune should rebuild.
    pub visual_changed: bool,
    /// `Some(delay)` to schedule the next wakeup (either `1/120 s` while animating or a single
    /// long sleep across the `2.5 s` active hold); `None` when settled into 0 fps idle/hidden.
    pub next_wake: Option<Duration>,
}

/// Complete state of a single monitor's bottom Home Indicator capsule.
#[derive(Clone, Debug)]
pub struct HomeIndicatorState {
    pub window_size: (f32, f32),
    pub light_background: bool,
    pub fullscreen_mode: bool,
    pub reduce_transparency: bool,
    pub reduce_motion: bool,
    pub preview_backdrop: Option<Color>,
    phase: HomeIndicatorPhase,
    width_spring: AnalyticSpring1D,
    translate_y_spring: AnalyticSpring1D,
    current_width_dip: f32,
    current_translate_y_dip: f32,
    current_opacity: f32,
    phase_elapsed_secs: f32,
    phase_start_opacity: f32,
    phase_start_width_dip: f32,
    last_poll_now: Option<f64>,
    dirty_pending: bool,
}

impl Default for HomeIndicatorState {
    fn default() -> Self {
        Self::new((
            HOME_INDICATOR_WINDOW_WIDTH_DIP,
            HOME_INDICATOR_WINDOW_HEIGHT_DIP,
        ))
    }
}

impl HomeIndicatorState {
    /// Creates a new Home Indicator state starting in [`HomeIndicatorPhase::Hidden`] (`0 fps`).
    pub fn new(window_size: (f32, f32)) -> Self {
        Self {
            window_size,
            light_background: false,
            fullscreen_mode: false,
            reduce_transparency: false,
            reduce_motion: false,
            preview_backdrop: None,
            phase: HomeIndicatorPhase::Hidden,
            width_spring: AnalyticSpring1D::new(HOME_INDICATOR_WIDTH_DIP),
            translate_y_spring: AnalyticSpring1D::new(0.0),
            current_width_dip: HOME_INDICATOR_WIDTH_DIP,
            current_translate_y_dip: 0.0,
            current_opacity: 0.0,
            phase_elapsed_secs: 0.0,
            phase_start_opacity: 0.0,
            phase_start_width_dip: HOME_INDICATOR_WIDTH_DIP,
            last_poll_now: None,
            dirty_pending: false,
        }
    }

    #[inline]
    pub const fn phase(&self) -> HomeIndicatorPhase {
        self.phase
    }

    #[inline]
    pub fn resting_opacity(&self) -> f32 {
        if self.fullscreen_mode {
            HOME_INDICATOR_FULLSCREEN_IDLE_OPACITY
        } else {
            HOME_INDICATOR_IDLE_OPACITY
        }
    }

    /// Updates logical window canvas size in DIP and marks layout dirty when it changed.
    pub fn set_window_size(&mut self, window_size: (f32, f32)) {
        if !window_size.0.is_finite() || !window_size.1.is_finite() {
            return;
        }
        let next = (window_size.0.max(1.0), window_size.1.max(1.0));
        if (self.window_size.0 - next.0).abs() > 0.25 || (self.window_size.1 - next.1).abs() > 0.25
        {
            self.window_size = next;
            self.dirty_pending = true;
        }
    }

    #[inline]
    pub const fn current_width_dip(&self) -> f32 {
        self.current_width_dip
    }

    #[inline]
    pub const fn current_translate_y_dip(&self) -> f32 {
        self.current_translate_y_dip
    }

    #[inline]
    pub const fn current_opacity(&self) -> f32 {
        self.current_opacity
    }

    #[inline]
    pub fn is_visible(&self) -> bool {
        self.phase != HomeIndicatorPhase::Hidden || self.current_opacity > 0.004
    }

    #[inline]
    pub fn is_animating(&self) -> bool {
        matches!(
            self.phase,
            HomeIndicatorPhase::Emerging
                | HomeIndicatorPhase::DimmingToIdle
                | HomeIndicatorPhase::WakeMorphing
                | HomeIndicatorPhase::ImmersiveHiding
        )
    }

    #[inline]
    pub fn is_settled_zero_fps(&self) -> bool {
        matches!(
            self.phase,
            HomeIndicatorPhase::Hidden | HomeIndicatorPhase::IdleSettled
        )
    }

    /// Computes `[x, y, width, height]` of the visual capsule inside [`Self::window_size`] DIPs.
    #[inline]
    pub fn capsule_rect_dip(&self) -> [f32; 4] {
        let w = self.current_width_dip.max(1.0);
        let h = HOME_INDICATOR_HEIGHT_DIP;
        let x = (self.window_size.0 - w) * 0.5;
        let y = (self.window_size.1 - HOME_INDICATOR_BOTTOM_GAP_DIP - h)
            + self.current_translate_y_dip;
        [x, y, w, h]
    }

    /// Starts emergence (`translate_y: +8 -> 0`, `width: 96 -> 134` with `SPRING_HOME_INDICATOR_EMERGE`,
    /// or `<= 80 ms` pure opacity fade under `reduce_motion`), holding `0.80` for `2.5 s` afterward.
    pub fn begin_emerge(&mut self) {
        self.phase = HomeIndicatorPhase::Emerging;
        self.phase_elapsed_secs = 0.0;
        self.last_poll_now = None;
        self.dirty_pending = true;
        self.phase_start_opacity = self.current_opacity.clamp(0.0, 1.0);

        if self.reduce_motion {
            self.current_width_dip = HOME_INDICATOR_WIDTH_DIP;
            self.current_translate_y_dip = 0.0;
            self.width_spring.snap_to(HOME_INDICATOR_WIDTH_DIP);
            self.translate_y_spring.snap_to(0.0);
        } else {
            let start_w = if self.current_opacity <= 0.02 {
                HOME_INDICATOR_EMERGE_START_WIDTH_DIP
            } else {
                self.current_width_dip
                    .clamp(HOME_INDICATOR_EMERGE_START_WIDTH_DIP, HOME_INDICATOR_WAKE_EXPAND_WIDTH_DIP)
            };
            let start_y = if self.current_opacity <= 0.02 {
                HOME_INDICATOR_EMERGE_OFFSET_Y_DIP
            } else {
                self.current_translate_y_dip
            };
            self.width_spring.snap_to(start_w);
            self.width_spring.retarget(HOME_INDICATOR_WIDTH_DIP);
            self.translate_y_spring.snap_to(start_y);
            self.translate_y_spring.retarget(0.0);
            self.current_width_dip = start_w;
            self.current_translate_y_dip = start_y;
        }
    }

    /// Starts the `90 ms` wake morph (`width: 134 -> 184 DIP`, `opacity -> 0.0`, or `<= 80 ms`
    /// pure fade under `reduce_motion`) as the Dock springs up from center.
    pub fn begin_wake_morph(&mut self) {
        if self.phase == HomeIndicatorPhase::Hidden && self.current_opacity <= 0.004 {
            return;
        }
        self.phase = HomeIndicatorPhase::WakeMorphing;
        self.phase_elapsed_secs = 0.0;
        self.last_poll_now = None;
        self.dirty_pending = true;
        self.phase_start_opacity = self.current_opacity.clamp(0.0, 1.0);
        self.phase_start_width_dip = if self.reduce_motion {
            HOME_INDICATOR_WIDTH_DIP
        } else {
            self.current_width_dip.max(HOME_INDICATOR_WIDTH_DIP)
        };
        self.current_translate_y_dip = 0.0;
        self.translate_y_spring.snap_to(0.0);
        self.width_spring.snap_to(self.phase_start_width_dip);
    }

    /// Engages or releases immersive fullscreen suppression (smoothly fades out to `0.0` when
    /// suppressed, or gently emerges back when restored). Returns `true` if state changed.
    pub fn set_immersive_suppressed(&mut self, suppressed: bool) -> bool {
        if suppressed {
            if matches!(
                self.phase,
                HomeIndicatorPhase::Hidden
                    | HomeIndicatorPhase::ImmersiveHiding
                    | HomeIndicatorPhase::WakeMorphing
            ) {
                return false;
            }
            self.phase = HomeIndicatorPhase::ImmersiveHiding;
            self.phase_elapsed_secs = 0.0;
            self.phase_start_opacity = self.current_opacity.clamp(0.0, 1.0);
            self.phase_start_width_dip = self.current_width_dip;
            self.last_poll_now = None;
            self.dirty_pending = true;
            true
        } else if self.phase == HomeIndicatorPhase::ImmersiveHiding {
            self.begin_emerge();
            true
        } else {
            false
        }
    }

    /// Snaps immediately to crisp active guidance pose (`134x5`, `y=0`, `opacity=0.80`), 0 fps.
    pub fn snap_active(&mut self) {
        self.phase = HomeIndicatorPhase::ActiveHold;
        self.phase_elapsed_secs = 0.0;
        self.current_width_dip = HOME_INDICATOR_WIDTH_DIP;
        self.current_translate_y_dip = 0.0;
        self.current_opacity = HOME_INDICATOR_ACTIVE_OPACITY;
        self.width_spring.snap_to(HOME_INDICATOR_WIDTH_DIP);
        self.translate_y_spring.snap_to(0.0);
        self.last_poll_now = None;
        self.dirty_pending = true;
    }

    /// Snaps immediately to settled resting opacity (`0.42` normal or `0.28` fullscreen), 0 fps.
    pub fn snap_idle(&mut self) {
        self.phase = HomeIndicatorPhase::IdleSettled;
        self.phase_elapsed_secs = 0.0;
        self.current_width_dip = HOME_INDICATOR_WIDTH_DIP;
        self.current_translate_y_dip = 0.0;
        self.current_opacity = self.resting_opacity();
        self.width_spring.snap_to(HOME_INDICATOR_WIDTH_DIP);
        self.translate_y_spring.snap_to(0.0);
        self.last_poll_now = None;
        self.dirty_pending = true;
    }

    /// Snaps immediately to [`HomeIndicatorPhase::Hidden`] (`opacity = 0.0`), 0 fps.
    pub fn snap_hidden(&mut self) {
        self.phase = HomeIndicatorPhase::Hidden;
        self.phase_elapsed_secs = 0.0;
        self.current_width_dip = HOME_INDICATOR_WIDTH_DIP;
        self.current_translate_y_dip = 0.0;
        self.current_opacity = 0.0;
        self.width_spring.snap_to(HOME_INDICATOR_WIDTH_DIP);
        self.translate_y_spring.snap_to(0.0);
        self.last_poll_now = None;
        self.dirty_pending = true;
    }

    /// Updates visual mode flags without restarting active animations; adjusts settled opacity
    /// when `fullscreen_mode` changes while resting. Returns `true` if a redraw is warranted.
    pub fn sync_flags(
        &mut self,
        light_background: bool,
        fullscreen_mode: bool,
        reduce_transparency: bool,
        reduce_motion: bool,
    ) -> bool {
        let mut changed = false;
        if self.light_background != light_background {
            self.light_background = light_background;
            changed = true;
        }
        if self.fullscreen_mode != fullscreen_mode {
            self.fullscreen_mode = fullscreen_mode;
            if self.phase == HomeIndicatorPhase::IdleSettled {
                self.current_opacity = self.resting_opacity();
            }
            changed = true;
        }
        if self.reduce_transparency != reduce_transparency {
            self.reduce_transparency = reduce_transparency;
            changed = true;
        }
        if self.reduce_motion != reduce_motion {
            self.reduce_motion = reduce_motion;
            if reduce_motion && self.phase == HomeIndicatorPhase::Emerging {
                self.current_width_dip = HOME_INDICATOR_WIDTH_DIP;
                self.current_translate_y_dip = 0.0;
                self.width_spring.snap_to(HOME_INDICATOR_WIDTH_DIP);
                self.translate_y_spring.snap_to(0.0);
            }
            changed = true;
        }
        if changed {
            self.dirty_pending = true;
        }
        changed
    }

    /// Advances the Home Indicator timeline using wall-clock timestamp `now_secs`.
    pub fn tick_at(&mut self, now_secs: f64) -> HomeIndicatorTickResult {
        let dt = match self.last_poll_now {
            Some(prev) if now_secs > prev => (now_secs - prev) as f32,
            _ => 0.0,
        };
        self.last_poll_now = Some(now_secs);
        self.step_secs(dt)
    }

    /// Advances the Home Indicator timeline deterministically by `dt_secs` seconds.
    #[allow(clippy::too_many_lines)]
    pub fn step_secs(&mut self, dt_secs: f32) -> HomeIndicatorTickResult {
        let dt = if dt_secs.is_finite() {
            dt_secs.max(0.0)
        } else {
            0.0
        };
        let mut visual_changed = std::mem::take(&mut self.dirty_pending);

        match self.phase {
            HomeIndicatorPhase::Hidden | HomeIndicatorPhase::IdleSettled => {
                self.last_poll_now = None;
                HomeIndicatorTickResult {
                    visual_changed,
                    next_wake: None,
                }
            }
            HomeIndicatorPhase::Emerging => {
                if self.reduce_motion {
                    let dur = REDUCE_MOTION_FADE_SECS.max(0.01);
                    self.phase_elapsed_secs += dt;
                    let u = (self.phase_elapsed_secs / dur).clamp(0.0, 1.0);
                    let eased = smoothstep(u);
                    let next_op = lerp_f32(
                        self.phase_start_opacity,
                        HOME_INDICATOR_ACTIVE_OPACITY,
                        eased,
                    );
                    if (next_op - self.current_opacity).abs() > 1e-4 {
                        self.current_opacity = next_op;
                        visual_changed = true;
                    }
                    if u >= 1.0 {
                        self.current_opacity = HOME_INDICATOR_ACTIVE_OPACITY;
                        self.phase = HomeIndicatorPhase::ActiveHold;
                        self.phase_elapsed_secs = 0.0;
                        visual_changed = true;
                        return HomeIndicatorTickResult {
                            visual_changed,
                            next_wake: Some(Duration::from_secs_f32(
                                HOME_INDICATOR_IDLE_DELAY_SECS,
                            )),
                        };
                    }
                    return HomeIndicatorTickResult {
                        visual_changed: visual_changed || dt == 0.0,
                        next_wake: Some(Duration::from_secs_f64(FRAME_INTERVAL_SECS)),
                    };
                }

                // Sub-step analytic spring cleanly even if caller passes a coarse delta.
                self.phase_elapsed_secs += dt;
                let mut rem = dt.min(0.25);
                let step_cap = 1.0 / 120.0;
                while rem > 1e-6 {
                    let sub = rem.min(step_cap);
                    rem -= sub;
                    if self.width_spring.step(SPRING_HOME_INDICATOR_EMERGE, sub) {
                        visual_changed = true;
                    }
                    if self
                        .translate_y_spring
                        .step(SPRING_HOME_INDICATOR_EMERGE, sub)
                    {
                        visual_changed = true;
                    }
                }
                let op_u = (self.phase_elapsed_secs / 0.12).clamp(0.0, 1.0);
                let next_op = lerp_f32(
                    self.phase_start_opacity,
                    HOME_INDICATOR_ACTIVE_OPACITY,
                    smoothstep(op_u),
                );
                if (next_op - self.current_opacity).abs() > 1e-4 {
                    self.current_opacity = next_op;
                    visual_changed = true;
                }
                self.current_width_dip = self.width_spring.pos;
                self.current_translate_y_dip = self.translate_y_spring.pos;

                if self.width_spring.settled && self.translate_y_spring.settled && op_u >= 1.0 {
                    self.current_width_dip = HOME_INDICATOR_WIDTH_DIP;
                    self.current_translate_y_dip = 0.0;
                    self.current_opacity = HOME_INDICATOR_ACTIVE_OPACITY;
                    self.phase = HomeIndicatorPhase::ActiveHold;
                    self.phase_elapsed_secs = 0.0;
                    visual_changed = true;
                    return HomeIndicatorTickResult {
                        visual_changed,
                        next_wake: Some(Duration::from_secs_f32(HOME_INDICATOR_IDLE_DELAY_SECS)),
                    };
                }

                HomeIndicatorTickResult {
                    visual_changed: visual_changed || dt == 0.0,
                    next_wake: Some(Duration::from_secs_f64(FRAME_INTERVAL_SECS)),
                }
            }
            HomeIndicatorPhase::ActiveHold => {
                self.phase_elapsed_secs += dt;
                if self.phase_elapsed_secs >= HOME_INDICATOR_IDLE_DELAY_SECS {
                    let overflow = self.phase_elapsed_secs - HOME_INDICATOR_IDLE_DELAY_SECS;
                    self.phase = HomeIndicatorPhase::DimmingToIdle;
                    self.phase_elapsed_secs = 0.0;
                    self.phase_start_opacity = self.current_opacity;
                    // Immediately advance through overflow so long timer wakes stay exact.
                    if overflow > 0.0 {
                        let mut res = self.step_secs(overflow);
                        res.visual_changed |= visual_changed;
                        return res;
                    }
                    return HomeIndicatorTickResult {
                        visual_changed: true,
                        next_wake: Some(Duration::from_secs_f64(FRAME_INTERVAL_SECS)),
                    };
                }
                let rem = (HOME_INDICATOR_IDLE_DELAY_SECS - self.phase_elapsed_secs).max(0.01);
                HomeIndicatorTickResult {
                    visual_changed,
                    next_wake: Some(Duration::from_secs_f32(rem)),
                }
            }
            HomeIndicatorPhase::DimmingToIdle => {
                let dur = if self.reduce_motion {
                    REDUCE_MOTION_FADE_SECS
                } else {
                    HOME_INDICATOR_IDLE_FADE_SECS
                };
                self.phase_elapsed_secs += dt;
                let u = (self.phase_elapsed_secs / dur.max(0.01)).clamp(0.0, 1.0);
                let target_op = self.resting_opacity();
                let next_op = lerp_f32(self.phase_start_opacity, target_op, smoothstep(u));
                if (next_op - self.current_opacity).abs() > 1e-4 {
                    self.current_opacity = next_op;
                    visual_changed = true;
                }
                if u >= 1.0 {
                    self.current_opacity = target_op;
                    self.phase = HomeIndicatorPhase::IdleSettled;
                    self.phase_elapsed_secs = 0.0;
                    self.last_poll_now = None;
                    return HomeIndicatorTickResult {
                        visual_changed: true,
                        next_wake: None,
                    };
                }
                HomeIndicatorTickResult {
                    visual_changed: visual_changed || dt == 0.0,
                    next_wake: Some(Duration::from_secs_f64(FRAME_INTERVAL_SECS)),
                }
            }
            HomeIndicatorPhase::WakeMorphing => {
                let dur = if self.reduce_motion {
                    REDUCE_MOTION_FADE_SECS
                } else {
                    HOME_INDICATOR_WAKE_FADE_SECS
                };
                self.phase_elapsed_secs += dt;
                let u = (self.phase_elapsed_secs / dur.max(0.01)).clamp(0.0, 1.0);
                let ease_out = 1.0 - (1.0 - u) * (1.0 - u) * (1.0 - u);
                let target_w = if self.reduce_motion {
                    HOME_INDICATOR_WIDTH_DIP
                } else {
                    HOME_INDICATOR_WAKE_EXPAND_WIDTH_DIP
                };
                let next_w = lerp_f32(self.phase_start_width_dip, target_w, ease_out);
                let next_op = lerp_f32(self.phase_start_opacity, 0.0, smoothstep(u));
                if (next_w - self.current_width_dip).abs() > 1e-3
                    || (next_op - self.current_opacity).abs() > 1e-4
                {
                    self.current_width_dip = next_w;
                    self.current_opacity = next_op;
                    visual_changed = true;
                }
                if u >= 1.0 {
                    self.snap_hidden();
                    self.dirty_pending = false;
                    return HomeIndicatorTickResult {
                        visual_changed: true,
                        next_wake: None,
                    };
                }
                HomeIndicatorTickResult {
                    visual_changed: visual_changed || dt == 0.0,
                    next_wake: Some(Duration::from_secs_f64(FRAME_INTERVAL_SECS)),
                }
            }
            HomeIndicatorPhase::ImmersiveHiding => {
                let dur = if self.reduce_motion {
                    REDUCE_MOTION_FADE_SECS
                } else {
                    HOME_INDICATOR_IMMERSIVE_FADE_SECS
                };
                self.phase_elapsed_secs += dt;
                let u = (self.phase_elapsed_secs / dur.max(0.01)).clamp(0.0, 1.0);
                let next_op = lerp_f32(self.phase_start_opacity, 0.0, smoothstep(u));
                if (next_op - self.current_opacity).abs() > 1e-4 {
                    self.current_opacity = next_op;
                    visual_changed = true;
                }
                if u >= 1.0 {
                    self.snap_hidden();
                    self.dirty_pending = false;
                    return HomeIndicatorTickResult {
                        visual_changed: true,
                        next_wake: None,
                    };
                }
                HomeIndicatorTickResult {
                    visual_changed: visual_changed || dt == 0.0,
                    next_wake: Some(Duration::from_secs_f64(FRAME_INTERVAL_SECS)),
                }
            }
        }
    }
}

#[inline]
fn smoothstep(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

#[inline]
fn lerp_f32(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t.clamp(0.0, 1.0)
}

/// Frame poll hook for [`HomeIndicatorState`]: drives 120 Hz spring/morph frames while in
/// motion, sleeps at **0 fps** during the `2.5 s` active hold until dim time, and stops all
/// wakeups once settled or hidden.
pub fn home_indicator_poll(s: &mut HomeIndicatorState, now: f64, tx: &mut Tx) -> bool {
    let res = s.tick_at(now);
    if res.visual_changed {
        tx.instant();
    }
    if let Some(wake_after) = res.next_wake {
        tx.wake_at(now + wake_after.as_secs_f64().max(FRAME_INTERVAL_SECS));
    }
    res.visual_changed
}

/// Declarative Rune view rendering the iPadOS-style dual-contrast Home Indicator capsule.
pub fn home_indicator_view(s: &HomeIndicatorState, _cx: &mut Cx<HomeIndicatorState>) -> El {
    let mut root = el()
        .key("home-indicator-root")
        .size(s.window_size.0, s.window_size.1)
        .transition(Transition::none())
        .motion(Spring::NONE);

    if let Some(bg) = s.preview_backdrop {
        root = root.fill(bg);
    }

    let op = s.current_opacity.clamp(0.0, 1.0);
    if op <= 0.004 {
        return root;
    }

    let [x, y, w, h] = s.capsule_rect_dip();
    let core = home_indicator_core_fill(s.light_background, s.reduce_transparency, op);
    let stroke = home_indicator_outer_stroke(s.light_background, s.reduce_transparency, op);
    let shadow_color = home_indicator_drop_shadow(op);

    let pill = el()
        .key("home-indicator-pill")
        .absolute(x, y)
        .size(w, h)
        .radius(HOME_INDICATOR_RADIUS_DIP)
        .fill(core)
        .border(HOME_INDICATOR_STROKE_WIDTH_DIP, stroke)
        .box_shadow(Shadow::core_animation(
            0.0,
            1.0,
            HOME_INDICATOR_SHADOW_BLUR_DIP,
            shadow_color,
        ))
        .transition(Transition::none())
        .motion(Spring::NONE)
        .inert();

    root.child(pill)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::colors::{home_indicator_preview_dark_bg, home_indicator_preview_white_bg};
    use crate::state::DockState;

    #[test]
    fn capsule_geometry_is_centered_with_7dip_bottom_gap() {
        let mut st = HomeIndicatorState::default();
        st.snap_active();
        assert_eq!(
            st.window_size,
            (HOME_INDICATOR_WINDOW_WIDTH_DIP, HOME_INDICATOR_WINDOW_HEIGHT_DIP)
        );
        let [x, y, w, h] = st.capsule_rect_dip();
        assert!((w - 134.0).abs() < 1e-4);
        assert!((h - 5.0).abs() < 1e-4);
        assert!((x - (180.0 - 134.0) * 0.5).abs() < 1e-4);
        // Bottom inside 20 DIP window is y + h = 13.0 -> 20.0 - 13.0 = 7.0 DIP clearance!
        assert!((st.window_size.1 - (y + h) - 7.0).abs() < 1e-4);
    }

    #[test]
    fn adaptive_dual_contrast_material_visible_on_white_and_black_backdrops() {
        for light_bg in [false, true] {
            for rt in [false, true] {
                let core = home_indicator_core_fill(light_bg, rt, 0.80);
                let stroke = home_indicator_outer_stroke(light_bg, rt, 0.80);
                let shadow = home_indicator_drop_shadow(0.80);
                assert!(core.a > 0.60, "core fill must be visible (light={light_bg}, rt={rt})");
                assert!(
                    stroke.a > 0.20,
                    "outer stroke must provide contrast on #FFFFFF (light={light_bg}, rt={rt})"
                );
                assert!(shadow.a > 0.15);
            }
        }
        assert_ne!(
            home_indicator_preview_white_bg(),
            home_indicator_preview_dark_bg()
        );
    }

    #[test]
    fn emerge_hold_dim_and_zero_fps_sleep_timeline() {
        let mut st = HomeIndicatorState {
            fullscreen_mode: false,
            ..Default::default()
        };
        st.begin_emerge();
        assert_eq!(st.phase(), HomeIndicatorPhase::Emerging);
        assert!((st.current_width_dip() - 96.0).abs() < 1e-3);
        assert!((st.current_translate_y_dip() - 8.0).abs() < 1e-3);

        let mut t = 0.0_f64;
        let _ = st.tick_at(t);
        for _ in 0..80 {
            t += 1.0 / 120.0;
            let res = st.tick_at(t);
            if st.phase() == HomeIndicatorPhase::ActiveHold {
                // Should schedule a single long sleep across the 2.5s hold!
                let wake = res.next_wake.expect("active hold wake");
                assert!((wake.as_secs_f32() - 2.5).abs() < 0.05);
                break;
            }
        }
        assert_eq!(st.phase(), HomeIndicatorPhase::ActiveHold);
        assert!((st.current_opacity() - 0.80).abs() < 1e-4);
        assert!((st.current_width_dip() - 134.0).abs() < 1e-3);
        assert!(st.current_translate_y_dip().abs() < 1e-3);

        // Midway during 2.5s hold: stays at 0.80 with zero redraws.
        t += 1.5;
        let mid_hold = st.tick_at(t);
        assert_eq!(st.phase(), HomeIndicatorPhase::ActiveHold);
        assert!(!mid_hold.visual_changed);
        assert!((st.current_opacity() - 0.80).abs() < 1e-4);

        // Pass remaining 1.0s + 1ms to trigger 300ms dim.
        t += 1.001;
        let start_dim = st.tick_at(t);
        assert_eq!(st.phase(), HomeIndicatorPhase::DimmingToIdle);
        assert!(start_dim.next_wake.is_some());

        // Step ~320ms at 120 Hz -> settles to 0.42 at 0 fps.
        for _ in 0..45 {
            t += 1.0 / 120.0;
            let _ = st.tick_at(t);
            if st.phase() == HomeIndicatorPhase::IdleSettled {
                break;
            }
        }
        assert_eq!(st.phase(), HomeIndicatorPhase::IdleSettled);
        assert!((st.current_opacity() - 0.42).abs() < 1e-4);
        let settled = st.tick_at(t + 1.0);
        assert!(settled.next_wake.is_none());
        assert!(!settled.visual_changed);
        assert!(st.is_settled_zero_fps());

        // TrueFullscreen idle lowers resting opacity cleanly to 0.28.
        assert!(st.sync_flags(false, true, false, false));
        assert!((st.current_opacity() - 0.28).abs() < 1e-4);
    }

    #[test]
    fn wake_morph_expands_to_184dip_and_fades_in_90ms_and_reduce_motion_caps_fade_at_80ms() {
        let mut st = HomeIndicatorState::default();
        st.snap_active();
        st.begin_wake_morph();
        assert_eq!(st.phase(), HomeIndicatorPhase::WakeMorphing);

        let mid = st.step_secs(0.045);
        assert!(mid.visual_changed);
        assert!(st.current_width_dip() > 134.0 && st.current_width_dip() < 184.0);
        assert!(st.current_opacity() > 0.0 && st.current_opacity() < 0.80);

        let end = st.step_secs(0.050);
        assert!(end.next_wake.is_none());
        assert_eq!(st.phase(), HomeIndicatorPhase::Hidden);
        assert_eq!(st.current_opacity(), 0.0);

        // Reduce motion: <= 80ms pure opacity fade, zero translation/stretching.
        let mut rm = HomeIndicatorState {
            reduce_motion: true,
            ..Default::default()
        };
        rm.begin_emerge();
        assert_eq!(rm.current_translate_y_dip(), 0.0);
        assert_eq!(rm.current_width_dip(), 134.0);
        let _ = rm.step_secs(0.080);
        assert_eq!(rm.phase(), HomeIndicatorPhase::ActiveHold);
        assert!((rm.current_opacity() - 0.80).abs() < 1e-4);
    }

    #[test]
    fn dock_hide_progress_and_wake_from_home_indicator_integrate_bidirectionally() {
        let mut dock = DockState::default();
        assert_eq!(dock.hide_progress(), 0.0);
        dock.set_auto_hidden(true);
        // Step ~60% through retract spring.
        let mut saw_past_60 = false;
        for _ in 0..40 {
            let _ = dock.step_animations(1.0 / 60.0);
            if dock.hide_progress() >= crate::tokens::HOME_INDICATOR_DOCK_RETRACT_EMERGE_PROGRESS {
                saw_past_60 = true;
                break;
            }
        }
        assert!(saw_past_60, "Dock retract must cross 0.60 progress threshold");

        dock.snap_auto_hidden(true);
        assert!((dock.hide_progress() - 1.0).abs() < 1e-4);

        dock.wake_from_home_indicator();
        assert!(!dock.is_auto_hidden());
        assert!(dock.is_animating());
        for _ in 0..60 {
            if !dock.step_animations(1.0 / 60.0) {
                break;
            }
        }
        assert!((dock.hide_progress() - 0.0).abs() < 1e-3);
    }
}

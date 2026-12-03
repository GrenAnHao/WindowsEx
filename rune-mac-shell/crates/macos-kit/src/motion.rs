//! WWDC25 calibrated analytic spring presets, `MacMotion` Reduce Motion resolver,
//! `apply_glass_press_energize`, `container_leads_content_anim`, and `AnalyticSpring1D`.

use rune::{Anim, Color, El, Spring};

use crate::theme::MacTheme;

/// Maximum permitted pure-opacity crossfade duration (ms) when `Reduce Motion` is enabled.
pub const REDUCE_MOTION_MAX_FADE_MS: u32 = 80;
/// Default pure-opacity crossfade duration (ms) under `Reduce Motion`.
pub const REDUCE_MOTION_DEFAULT_FADE_MS: u32 = 75;
/// Pure-opacity crossfade spring (`75 ms`, critically damped) used under `Reduce Motion`.
pub const REDUCE_MOTION_FADE_SPRING: Spring = Spring::new(0.075, 0.0);

/// Initial scale factor when floating panels pop in (`0.96 -> 1.0`).
pub const PANEL_POP_INITIAL_SCALE: f32 = 0.96;

/// Control state transitions (`T = 0.16s`, `zeta = 0.92`, `bounce = 0.08`).
pub const SPRING_CONTROL: Spring = Spring::new(0.16, 0.08);

/// Liquid Switch knob horizontal stretch & snap (`T = 0.18s`, `zeta = 0.82`, `bounce = 0.18`).
pub const SPRING_SWITCH_STRETCH: Spring = Spring::new(0.18, 0.18);

/// Liquid Slider thumb MagnifyLens swell (`T = 0.16s`, `zeta = 0.86`, `bounce = 0.14`).
pub const SPRING_SLIDER_MAGNIFY: Spring = Spring::new(0.16, 0.14);

/// Segmented control active pill glide (`T = 0.22s`, `zeta = 0.90`, `bounce = 0.10`).
pub const SPRING_SEGMENT_GLIDE: Spring = Spring::new(0.22, 0.10);

/// Popover & floating panel entrance (`T = 0.20s`, `zeta = 0.92`, `bounce = 0.08`).
pub const SPRING_PANEL_POP: Spring = Spring::new(0.20, 0.08);

/// Fast dropdown / context menu open transition (`T = 0.08s`, `zeta = 1.00`).
pub const SPRING_MENU_OPEN: Spring = Spring::new(0.08, 0.0);

/// Instant horizontal MenuBar hover-to-switch transition (`0.00s`).
pub const TRANSITION_MENU_HOVER_SWITCH: Spring = Spring::NONE;

/// Interactive Liquid Glass press down / energize curve (`T = 0.10s`, `ζ = 1.00`, zero bounce).
pub const SPRING_PRESS_DOWN: Spring = Spring::new(0.10, 0.0);

/// Interactive Liquid Glass release curve (`T = 0.090s`, `ζ = 1.00`, critically damped, zero bounce).
///
/// Calibrated directly against Rune's analytic spring settle thresholds (`PropClass::Opacity`
/// `1/1024`, `PropClass::Scale` `1e-5` / velocity `1e-4`):
/// - `P_PRESS` (`1.0 -> 0.0`) settles strictly monotonically in `~162ms` with zero negative overshoot.
/// - `P_PRESS_SCALE` (`0.97 -> 1.0`) settles strictly monotonically in `~179ms` (`<= 180ms <= 200ms`),
///   leaving buttons pixel-motionless with zero idle GPU wakeups after `180ms`.
pub const SPRING_PRESS_RELEASE: Spring = Spring::new(0.090, 0.0);

/// Disclosure chevron rotation & section expand/collapse (`T = 0.20s`, `zeta = 1.00`).
pub const SPRING_DISCLOSURE: Spring = Spring::new(0.20, 0.0);

/// Modal Sheet slide & settle spring (`T = 0.28s`, `zeta = 0.94`, `bounce = 0.06`).
pub const SPRING_SHEET: Spring = Spring::new(0.28, 0.06);

/// Adaptive `TahoeTransparent` MenuBar wallpaper polarity transition (`T = 0.28s`, `zeta = 1.00`).
pub const SPRING_MENUBAR_POLARITY: Spring = Spring::new(0.28, 0.0);

/// Dock cosine-bell fisheye envelope (`T = 0.16s`, `zeta = 0.95`, `bounce = 0.05`).
pub const SPRING_DOCK_ENVELOPE: Spring = Spring::new(0.16, 0.05);

/// Dock Smart Auto-Hide slide (`T = 0.26s`, `zeta = 1.00`).
pub const SPRING_DOCK_AUTOHIDE: Spring = Spring::new(0.26, 0.0);

/// Dock TooltipPill glide between adjacent icons (`T = 0.14s`, `zeta = 1.00`).
pub const SPRING_DOCK_TOOLTIP_GLIDE: Spring = Spring::new(0.14, 0.0);

/// Critically damped inner popover content fade-in (`T = 0.11s`, `zeta = 1.00`).
pub const SPRING_POPOVER_CONTENT_FADE_IN: Spring = Spring::new(0.11, 0.0);

/// WWDC25 measured glass materialize entrance (`10% -> 90% = 267ms`, `T = 0.435s`, `zeta = 1.105`).
pub const SPRING_MATERIALIZE_ENTER: Spring = Spring::new(0.435, -0.095);

/// WWDC25 measured glass materialize exit (`38%` faster than enter, `T = 0.315s`, `zeta = 0.995`).
pub const SPRING_MATERIALIZE_EXIT: Spring = Spring::new(0.315, 0.005);

/// Container-leads-content delay (seconds) for panels (`32ms`) and compact menus (`18ms`).
pub const POPOVER_CONTENT_OPEN_DELAY_SECS: f32 = 0.032;
pub const POPOVER_MENU_CONTENT_OPEN_DELAY_SECS: f32 = 0.018;
pub const POPOVER_DISMISS_CONTENT_LEAD_RATIO: f32 = 0.60;

/// Dropdown menu click confirmation flash timings (`45 + 45 + 100 = 190ms`).
pub const MENU_CONFIRM_FLASH_OFF_MS: u64 = 45;
pub const MENU_CONFIRM_FLASH_ON_MS: u64 = 45;
pub const MENU_CONFIRM_FADEOUT_MS: u64 = 100;
pub const MENU_CONFIRM_TOTAL_MS: u64 =
    MENU_CONFIRM_FLASH_OFF_MS + MENU_CONFIRM_FLASH_ON_MS + MENU_CONFIRM_FADEOUT_MS;

/// Calibrated outward press-swell scales per component category (`WWDC25 323`).
pub const GLASS_PRESS_BUTTON_SCALE: f32 = 1.02;
pub const GLASS_PRESS_CARD_SCALE: f32 = 1.018;
pub const GLASS_PRESS_ROW_SCALE: f32 = 1.015;
pub const GLASS_PRESS_PILL_SCALE: f32 = 1.06;
pub const GLASS_PRESS_DOCK_ICON_SCALE: f32 = 1.04;

/// Runtime motion policy profile derived from `MacTheme::reduce_motion`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MacMotionProfile {
    pub reduce_motion: bool,
    pub reduce_motion_fade_ms: u32,
}

impl Default for MacMotionProfile {
    fn default() -> Self {
        Self::new(false)
    }
}

impl MacMotionProfile {
    #[inline]
    pub const fn new(reduce_motion: bool) -> Self {
        Self {
            reduce_motion,
            reduce_motion_fade_ms: REDUCE_MOTION_DEFAULT_FADE_MS,
        }
    }

    #[inline]
    pub const fn spring(self, normal: Spring) -> Spring {
        MacMotion::resolve(normal, self.reduce_motion)
    }

    #[inline]
    pub fn opacity_spring(self, normal: Spring) -> Spring {
        MacMotion::resolve_opacity_with_ms(normal, self.reduce_motion, self.reduce_motion_fade_ms)
    }
}

/// Pure helpers resolving WWDC25 springs and Reduce Motion convergence rules.
pub struct MacMotion;

impl MacMotion {
    /// Resolves spatial motion: collapses immediately to [`Spring::NONE`] when `reduce_motion` is true.
    #[inline]
    pub const fn resolve(spring: Spring, reduce_motion: bool) -> Spring {
        if reduce_motion {
            Spring::NONE
        } else {
            spring
        }
    }

    /// Resolves opacity transitions: caps to a `<= 80ms` pure-opacity fade when `reduce_motion` is true.
    #[inline]
    pub fn resolve_opacity(spring: Spring, reduce_motion: bool) -> Spring {
        Self::resolve_opacity_with_ms(spring, reduce_motion, REDUCE_MOTION_DEFAULT_FADE_MS)
    }

    /// Resolves opacity transitions using an explicit clamped fade duration (`<= 80ms`).
    #[inline]
    pub fn resolve_opacity_with_ms(spring: Spring, reduce_motion: bool, fade_ms: u32) -> Spring {
        if reduce_motion {
            let clamped_ms = if fade_ms > REDUCE_MOTION_MAX_FADE_MS {
                REDUCE_MOTION_MAX_FADE_MS
            } else {
                fade_ms
            };
            if clamped_ms == 0 {
                Spring::NONE
            } else {
                Spring::new(clamped_ms as f32 / 1000.0, 0.0)
            }
        } else {
            spring
        }
    }

    /// Converts a spring to Rune [`Anim`], collapsing to [`Anim::INSTANT`] under `reduce_motion`.
    #[inline]
    pub fn resolve_anim(spring: Spring, reduce_motion: bool) -> Anim {
        if reduce_motion {
            Anim::INSTANT
        } else {
            spring.into()
        }
    }

    /// Returns `(down, up)` press curves honoring `reduce_motion`.
    #[inline]
    pub fn press_pair(reduce_motion: bool) -> (Anim, Anim) {
        if reduce_motion {
            (
                Anim::INSTANT,
                Self::resolve_opacity(SPRING_PRESS_RELEASE, true).into(),
            )
        } else {
            (SPRING_PRESS_DOWN.into(), SPRING_PRESS_RELEASE.into())
        }
    }

    /// Sanitizes an interactive time scale multiplier (`0.0` freeze, `0.25`, `0.5`, `1.0`).
    #[inline]
    pub fn effective_time_scale(multiplier: f32, reduce_motion: bool) -> f32 {
        if reduce_motion {
            return 1.0;
        }
        if multiplier.is_finite() && multiplier >= 0.0 {
            multiplier
        } else {
            1.0
        }
    }
}

/// Applies interactive Liquid Glass press swell & internal luminous illumination (`WWDC25 323`).
///
/// Under `theme.reduce_motion`, suppresses spatial scaling (`scale`) and falls back to a crisp
/// non-spatial press highlight (`<= 80ms` release fade).
pub fn apply_glass_press_energize(el: El, scale: f32, theme: &MacTheme) -> El {
    let energize_tint = if theme.reduce_transparency {
        if theme.dark {
            Color::WHITE.alpha(0.18)
        } else {
            Color::BLACK.alpha(0.14)
        }
    } else if theme.dark {
        Color::WHITE.alpha(0.16)
    } else {
        Color::BLACK.alpha(0.10)
    };

    let (down, up) = MacMotion::press_pair(theme.reduce_motion);
    let node = el.press(energize_tint).press_motion(down, up);
    if theme.reduce_motion || !scale.is_finite() || (scale - 1.0).abs() < 1e-4 {
        node
    } else {
        node.press_scale(scale)
    }
}

/// Builds a WWDC25 **Container-Leads-Content** delayed entrance [`Anim`] for inner popover /
/// sheet content, collapsing to [`Anim::INSTANT`] when `reduce_motion` is true.
#[inline]
pub fn container_leads_content_anim(delay_secs: f32, reduce_motion: bool) -> Anim {
    if reduce_motion {
        return Anim::INSTANT;
    }
    let mut anim: Anim = SPRING_POPOVER_CONTENT_FADE_IN.into();
    anim.delay = if delay_secs.is_finite() && delay_secs > 0.0 {
        delay_secs
    } else {
        0.0
    };
    anim
}

/// Closed-form 1D analytic spring stepped deterministically for custom continuous physics
/// (Dock fisheye, Switch stretch, Slider lens, Dial drag).
#[derive(Clone, Copy, Debug)]
pub struct AnalyticSpring1D {
    pub pos: f32,
    pub vel: f32,
    pub target: f32,
    pub settled: bool,
    pos_eps: f32,
    vel_eps: f32,
}

impl AnalyticSpring1D {
    /// Creates a DIP-scale settled spring (`pos_eps = 0.05`, `vel_eps = 0.5`).
    #[inline]
    pub const fn new(value: f32) -> Self {
        Self::with_tolerance(value, 0.05, 0.5)
    }

    /// Creates a unit-normalized `[0.0..=1.0]` spring (`pos_eps = 0.002`, `vel_eps = 0.02`).
    #[inline]
    pub const fn normalized(value: f32) -> Self {
        Self::with_tolerance(value, 0.002, 0.02)
    }

    /// Creates a spring with explicit settling tolerances.
    #[inline]
    pub const fn with_tolerance(value: f32, pos_eps: f32, vel_eps: f32) -> Self {
        Self {
            pos: value,
            vel: 0.0,
            target: value,
            settled: true,
            pos_eps,
            vel_eps,
        }
    }

    /// Immediately snaps position and velocity to `value` and marks settled.
    #[inline]
    pub fn snap(&mut self, value: f32) {
        self.pos = value;
        self.vel = 0.0;
        self.target = value;
        self.settled = true;
    }

    /// Interruptible retarget preserving current velocity and momentum.
    #[inline]
    pub fn retarget(&mut self, target: f32) {
        self.target = target;
        if (self.pos - target).abs() > self.pos_eps || self.vel.abs() > self.vel_eps {
            self.settled = false;
        } else {
            self.pos = target;
            self.vel = 0.0;
            self.settled = true;
        }
    }

    /// Advances the spring by `dt` seconds using Rune's exact closed-form `Spring::sample`.
    /// Returns `true` if state changed during this step.
    #[inline]
    pub fn step(&mut self, spring: Spring, dt: f32) -> bool {
        if self.settled || dt <= 0.0 {
            return false;
        }
        let (next_pos, next_vel) = spring.sample(self.pos, self.vel, self.target, dt);
        if (next_pos - self.target).abs() <= self.pos_eps && next_vel.abs() <= self.vel_eps {
            self.pos = self.target;
            self.vel = 0.0;
            self.settled = true;
        } else {
            self.pos = next_pos;
            self.vel = next_vel;
        }
        true
    }

    /// Retargets normally, or snaps immediately when `reduce_motion` is true.
    #[inline]
    pub fn set_target_with_motion(&mut self, target: f32, reduce_motion: bool) {
        if reduce_motion {
            self.snap(target);
        } else {
            self.retarget(target);
        }
    }

    /// Steps normally, or snaps immediately when `reduce_motion` is true.
    #[inline]
    pub fn step_with_motion(&mut self, spring: Spring, dt: f32, reduce_motion: bool) -> bool {
        if reduce_motion {
            let changed = !self.settled || (self.pos - self.target).abs() > 0.0 || self.vel != 0.0;
            self.snap(self.target);
            return changed;
        }
        self.step(spring, dt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wwdc25_springs_match_exact_zeta_and_duration() {
        assert!((SPRING_CONTROL.duration - 0.16).abs() < 1e-6);
        assert!((SPRING_CONTROL.zeta() - 0.92).abs() < 1e-5);
        assert!((SPRING_SWITCH_STRETCH.duration - 0.18).abs() < 1e-6);
        assert!((SPRING_SWITCH_STRETCH.zeta() - 0.82).abs() < 1e-5);
        assert!((SPRING_SLIDER_MAGNIFY.duration - 0.16).abs() < 1e-6);
        assert!((SPRING_SLIDER_MAGNIFY.zeta() - 0.86).abs() < 1e-5);
        assert!((SPRING_SEGMENT_GLIDE.duration - 0.22).abs() < 1e-6);
        assert!((SPRING_SEGMENT_GLIDE.zeta() - 0.90).abs() < 1e-5);
        assert!((SPRING_PANEL_POP.duration - 0.20).abs() < 1e-6);
        assert!((SPRING_PANEL_POP.zeta() - 0.92).abs() < 1e-5);
        assert!((SPRING_MENU_OPEN.duration - 0.08).abs() < 1e-6);
        assert!((SPRING_MENU_OPEN.zeta() - 1.00).abs() < 1e-5);
        assert!((SPRING_PRESS_DOWN.duration - 0.10).abs() < 1e-6);
        assert!((SPRING_PRESS_DOWN.zeta() - 1.00).abs() < 1e-5);
        assert_eq!(SPRING_PRESS_DOWN.bounce, 0.0);
        assert!((SPRING_PRESS_RELEASE.duration - 0.090).abs() < 1e-6);
        assert!((SPRING_PRESS_RELEASE.zeta() - 1.00).abs() < 1e-5);
        assert_eq!(SPRING_PRESS_RELEASE.bounce, 0.0);
        assert!((SPRING_DISCLOSURE.duration - 0.20).abs() < 1e-6);
        assert!((SPRING_DISCLOSURE.zeta() - 1.00).abs() < 1e-5);
        assert!((SPRING_SHEET.duration - 0.28).abs() < 1e-6);
        assert!((SPRING_SHEET.zeta() - 0.94).abs() < 1e-5);
        assert!((SPRING_MENUBAR_POLARITY.duration - 0.28).abs() < 1e-6);
        assert!((SPRING_MENUBAR_POLARITY.zeta() - 1.00).abs() < 1e-5);
    }

    #[test]
    fn reduce_motion_collapses_spatial_springs_and_caps_opacity_to_80ms() {
        assert_eq!(MacMotion::resolve(SPRING_PANEL_POP, true), Spring::NONE);
        assert_eq!(MacMotion::resolve(SPRING_PANEL_POP, false), SPRING_PANEL_POP);

        let rm_opacity = MacMotion::resolve_opacity_with_ms(SPRING_PANEL_POP, true, 160);
        assert!(rm_opacity.duration <= 0.08 + 1e-6);

        assert_eq!(container_leads_content_anim(0.032, true), Anim::INSTANT);
        let normal_anim = container_leads_content_anim(0.032, false);
        assert!((normal_anim.delay - 0.032).abs() < 1e-6);

        let mut s = AnalyticSpring1D::normalized(0.0);
        s.set_target_with_motion(1.0, true);
        assert!(s.settled);
        assert_eq!(s.pos, 1.0);
        assert!(!s.step_with_motion(SPRING_SWITCH_STRETCH, 1.0 / 120.0, true));
    }

    #[test]
    fn analytic_spring_settles_and_supports_interruptible_retarget() {
        let mut s = AnalyticSpring1D::normalized(0.0);
        s.retarget(1.0);
        assert!(!s.settled);
        for _ in 0..10 {
            s.step(SPRING_SWITCH_STRETCH, 1.0 / 120.0);
        }
        // Interrupt mid-flight back toward 0.0; velocity continuity holds.
        let mid_pos = s.pos;
        assert!(mid_pos > 0.0 && mid_pos < 1.0);
        s.retarget(0.0);
        for _ in 0..240 {
            if !s.step(SPRING_SWITCH_STRETCH, 1.0 / 120.0) {
                break;
            }
        }
        assert!(s.settled);
        assert_eq!(s.pos, 0.0);
    }
}

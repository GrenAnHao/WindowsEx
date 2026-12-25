//! Calibrated Rune analytic spring & transition presets (`docs/MACOS_DESIGN_BASELINE.md`).
//!
//! All motion curves in `shell-ui` reference these constants so physical timing and damping
//! stay uniform across the MenuBar, Floating Dock, Popovers, Control Center, and Spotlight.

use rune::{Anim, Curve, Easing, Live, Spring};

use crate::motion_config::MotionConfig;

/// Maximum permitted pure-opacity crossfade duration (ms) when `Reduce Motion` is enabled.
pub const REDUCE_MOTION_MAX_FADE_MS: u32 = 80;

/// Scale factor used when Control Center and Spotlight pop in (`0.96 -> 1.0`).
pub const PANEL_POP_INITIAL_SCALE: f32 = 0.96;

/// Critically damped Dock fisheye hover enter envelope spring (`response = 0.13s`, `zeta = 1.00`).
pub const SPRING_DOCK_ENVELOPE_ENTER: Spring = Spring::new(0.13, 0.0);

/// Critically damped Dock fisheye hover exit envelope spring (`response = 0.15s`, `zeta = 1.00`).
pub const SPRING_DOCK_ENVELOPE_EXIT: Spring = Spring::new(0.15, 0.0);

/// Canonical critically damped Dock fisheye envelope spring alias (`response = 0.13s`, `zeta = 1.00`).
pub const SPRING_DOCK_ENVELOPE: Spring = SPRING_DOCK_ENVELOPE_ENTER;

/// Critically damped Dock horizontal fisheye anchor smoothing spring for remote/coarse pointer input
/// (`response = 0.060s`, `zeta = 1.00`).
pub const SPRING_DOCK_REMOTE_HOVER_X: Spring = Spring::new(0.060, 0.0);

/// Dock asymmetric entrance spring (`T = 0.23s`, `zeta = 0.87`, subtle `< 1.2%` breathing overshoot).
pub const SPRING_DOCK_ENTER: Spring = Spring::new(0.23, 0.13);

/// Dock asymmetric exit spring (`T = 0.24s`, `zeta = 1.00`, strictly critically damped zero overshoot).
pub const SPRING_DOCK_EXIT: Spring = Spring::new(0.24, 0.0);

/// Dock fast critically damped retraction spring for cross-monitor handoff (`95 ms`, `zeta = 1.00`).
pub const SPRING_DOCK_MIGRATE_RETRACT: Spring = Spring::new(0.095, 0.0);

/// Dock cross-monitor presentation spring on the destination display (`T = 0.21s`, `zeta = 0.86`).
pub const SPRING_DOCK_MIGRATE_PRESENT: Spring = Spring::new(0.21, 0.14);

/// Legacy Dock Smart Auto-Hide slide spring alias (`T = 0.24s`, `zeta = 1.00`, critically damped).
pub const SPRING_DOCK_AUTOHIDE: Spring = SPRING_DOCK_EXIT;

/// Critically damped bottom Home Indicator emergence spring (`response = 0.20s`, `zeta = 1.00`).
pub const SPRING_HOME_INDICATOR_EMERGE: Spring = Spring::new(0.20, 0.0);

/// Responsive spring driving the Dock upward from the Home Indicator center on wake
/// (`response = 0.22s`, `zeta = 0.94`).
pub const SPRING_DOCK_WAKE_FROM_INDICATOR: Spring = Spring::new(0.22, 0.06);

/// Dock TooltipPill glide between hovered icons (`T = 0.14s`, `zeta = 1.00`, critically damped).
pub const SPRING_DOCK_TOOLTIP_GLIDE: Spring = Spring::new(0.14, 0.0);

/// Fast critically damped Dock TooltipPill fade-out spring on pointer leave (`T = 0.08s`, `zeta = 1.00`).
pub const SPRING_DOCK_TOOLTIP_FADE: Spring = Spring::new(0.08, 0.0);

/// MenuBar & Dock fullscreen slide-out / slide-in spring (`T = 0.26s`, `zeta = 1.00`, critically damped).
pub const SPRING_FULLSCREEN_SLIDE: Spring = Spring::new(0.26, 0.0);

/// System Tray dual-zone expand/collapse compact high-damping spring (`T = 0.18s`, `zeta = 0.94`).
pub const SPRING_TRAY_EXPAND: Spring = Spring::new(0.18, 0.06);

/// System Tray drag-reorder sibling & divider displacement spring (`T = 0.14s`, `zeta = 0.95`).
pub const SPRING_TRAY_REORDER: Spring = Spring::new(0.14, 0.05);

/// Desktop toast notification banner entrance spring (`T = 0.22s`, `zeta = 0.92`, matching
/// `macos_kit::overlay_host::SPRING_OVERLAY_LANE_ENTER`).
pub const SPRING_TOAST_ENTER: Spring = Spring::new(0.22, 0.08);

/// Desktop toast notification banner exit spring (`T = 0.14s`, `zeta = 1.00`, critically damped
/// zero overshoot, matching `macos_kit::overlay_host::SPRING_OVERLAY_LANE_EXIT`).
pub const SPRING_TOAST_EXIT: Spring = Spring::new(0.14, 0.0);

/// Desktop toast notification stack vertical reflow spring when a sibling dismisses
/// (`T = 0.20s`, `zeta = 0.95`).
pub const SPRING_TOAST_REFLOW: Spring = Spring::new(0.20, 0.05);

/// Settle delay (ms) after fullscreen slide begins before hiding or finalizing OS overlay windows.
pub const FULLSCREEN_SLIDE_SETTLE_MS: u64 = 300;

/// Pop-up panel entrance spring for Control Center & Spotlight (`T = 0.20s`, `zeta = 0.92`).
pub const SPRING_PANEL_POP: Spring = Spring::new(0.20, 0.08);

/// iOS-style Control Center morphing floating sheet expand/collapse spring (`T = 0.22s`, `zeta = 0.94`).
pub const SPRING_CC_FLOATING_SHEET: Spring = Spring::new(0.22, 0.06);

/// Control Center `CircleToggleZone` press rebound spring (`T = 0.11s`, `zeta = 1.00`, critically damped).
pub const SPRING_CC_CIRCLE_PRESS: Spring = Spring::new(0.11, 0.0);

/// Control Center slider thumb glide & `MagnifyLens` morph spring (`T = 0.10s`, `zeta = 1.00`).
pub const SPRING_CC_SLIDER_THUMB: Spring = Spring::new(0.10, 0.0);

/// Control Center Bento toggle tile active fill transition spring (`T = 0.055s`, `zeta = 1.00`).
pub const SPRING_CC_TOGGLE_FILL: Spring = Spring::new(0.055, 0.0);

/// Control Center `CircleToggleZone` press scale (`0.92 -> 1.0`).
pub const CC_CIRCLE_PRESS_SCALE: f32 = 0.92;

/// Fast dropdown / context menu open transition (`T = 0.08s`, `zeta = 1.00`).
pub const TRANSITION_MENU_OPEN: Spring = Spring::new(0.08, 0.0);

/// Multi-window dock fan arc open spread spring (`T = 0.26s`, `zeta = 0.94`).
pub const SPRING_WINDOW_FAN_OPEN: Spring = Spring::new(0.26, 0.06);

/// Multi-window dock fan single-card hover lift spring (`T = 0.16s`, `zeta = 1.00`, critically damped).
pub const SPRING_WINDOW_FAN_LIFT: Spring = Spring::new(0.16, 0.0);

/// Desktop widget slot-grid alignment spring (`T = 0.24s`, subtle crisp settle).
pub const SPRING_WIDGET_GRID_SNAP: Spring = Spring::new(0.24, 0.10);

/// Desktop widget Smart Stack vertical page-flip spring (`T = 0.28s`, tactile flip bounce).
pub const SPRING_WIDGET_STACK_FLIP: Spring = Spring::new(0.28, 0.14);

/// Desktop widget Smart Stack dual-layer relay transition spring (`T = 0.30s`, subtle settle).
pub const SPRING_WIDGET_STACK_RELAY: Spring = Spring::new(0.30, 0.06);

/// Apple-style visual Edit Stack carousel vertical scroll spring (`T = 0.26s`, gentle settle).
pub const SPRING_STACK_EDITOR_CAROUSEL: Spring = Spring::new(0.26, 0.08);

/// Desktop widget Smart Stack drag-to-merge halo & lift spring (`T = 0.20s`, `bounce = 0.12`).
pub const SPRING_WIDGET_MERGE_HALO: Spring = Spring::new(0.20, 0.12);

/// Desktop widget Smart Stack hover indicator reveal & auto-hide spring (`T = 0.18s`, critically damped).
pub const SPRING_WIDGET_DOTS_REVEAL: Spring = Spring::new(0.18, 0.0);

/// Desktop widget smooth gauge / ring metric value transition spring (`T = 0.24s`, critically damped).
pub const SPRING_WIDGET_VALUE_SMOOTH: Spring = Spring::new(0.24, 0.0);

/// Desktop widget subtle hover elevation & scale spring (`T = 0.14s`, critically damped).
pub const SPRING_WIDGET_HOVER_SCALE: Spring = Spring::new(0.14, 0.0);

/// Instant horizontal MenuBar hover-to-switch transition (`0.00s`).
pub const TRANSITION_MENU_HOVER_SWITCH: Spring = Spring::NONE;

/// Dropdown menu click confirmation flash: off phase (`45ms`).
pub const MENU_CONFIRM_FLASH_OFF_MS: u64 = 45;
/// Dropdown menu click confirmation flash: on phase (`45ms`).
pub const MENU_CONFIRM_FLASH_ON_MS: u64 = 45;
/// Dropdown menu click confirmation fadeout duration (`100ms`).
pub const MENU_CONFIRM_FADEOUT_MS: u64 = 100;
/// Total confirmation sequence duration (`45 + 45 + 100 = 190ms`).
pub const MENU_CONFIRM_TOTAL_MS: u64 =
    MENU_CONFIRM_FLASH_OFF_MS + MENU_CONFIRM_FLASH_ON_MS + MENU_CONFIRM_FADEOUT_MS;

/// Delay (seconds) before inner panel content fades in after the glass container starts popping open
/// (`WWDC25 219`: container leads content cleanly into focus).
pub const POPOVER_CONTENT_OPEN_DELAY_SECS: f32 = 0.032;

/// Delay (seconds) before fast dropdown menu items fade in inside the opening glass menu shell.
pub const POPOVER_MENU_CONTENT_OPEN_DELAY_SECS: f32 = 0.018;

/// Critically damped fade-in curve for inner popover content (`T = 0.11s`, `zeta = 1.00`).
pub const SPRING_POPOVER_CONTENT_FADE_IN: Spring = Spring::new(0.11, 0.0);

/// Normalized fadeout cutoff ratio (`0.60`): during confirm-flash dismiss, inner menu content clears
/// at `60%` of `MENU_CONFIRM_FADEOUT_MS` (`~60ms`) while the glass shell settles over `100%` (`100ms`).
pub const POPOVER_DISMISS_CONTENT_LEAD_RATIO: f32 = 0.60;

/// Interactive Liquid Glass press swell + internal illumination rise curve (`T = 0.10s`, `zeta = 1.00`,
/// critically damped with zero trigger delay per `WWDC25 323`).
pub const SPRING_GLASS_PRESS_DOWN: Spring = Spring::new(0.10, 0.0);

/// Interactive Liquid Glass release spring (`T = 0.092s`, `zeta = 1.00`, strictly critically damped
/// zero bounce so Rune `P_PRESS` / `P_PRESS_SCALE` settles monotonically in `<= 180ms` <= `200ms`).
pub const SPRING_GLASS_PRESS_RELEASE: Spring = Spring::new(0.092, 0.0);

/// Outward press swell scale for Control Center Bento toggle cards (`+1.8%`, safe within `8 DIP` gaps).
pub const GLASS_PRESS_CARD_SCALE: f32 = 1.018;

/// Outward press swell scale for compact rows & segmented pills (`+1.5%`).
pub const GLASS_PRESS_ROW_SCALE: f32 = 1.015;

/// Outward press swell scale for circular transport/mute medallions & MenuBar tray capsules (`+6.0%`).
pub const GLASS_PRESS_PILL_SCALE: f32 = 1.06;

/// Outward press swell scale for Dock icons anchored at bottom center (`+4.0%`, fits inside headroom).
pub const GLASS_PRESS_DOCK_ICON_SCALE: f32 = 1.04;

/// Smooth `TahoeTransparent` MenuBar adaptive wallpaper polarity transition duration (`280ms`, `WWDC25 310/219`).
pub const MENUBAR_POLARITY_TRANSITION_SECS: f32 = 0.28;

/// Critically damped spring (`T = 0.28s`, `zeta = 1.00`) driving `MenuBarState::light_wallpaper_blend`.
pub const SPRING_MENUBAR_POLARITY: Spring = Spring::new(MENUBAR_POLARITY_TRANSITION_SECS, 0.0);

/// Critically damped spring (`T = 0.18s`, `zeta = 1.00`) dimming inactive secondary MenuBars.
pub const SPRING_MENUBAR_FOCUS: Spring = Spring::new(0.18, 0.0);

/// Target foreground text/icon opacity for unfocused displays' MenuBars (macOS parity: `0.55`).
pub const MENUBAR_INACTIVE_FOREGROUND_ALPHA: f32 = 0.55;

/// Closed-form 1D analytic spring stepped deterministically inside poll callbacks or simulations.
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

    /// Immediately snaps position and velocity to `value` and marks the spring settled.
    #[inline]
    pub fn snap(&mut self, value: f32) {
        self.snap_to(value);
    }

    /// Immediately sets `pos = target`, `target = target`, `vel = 0.0`, and `settled = true`.
    #[inline]
    pub fn snap_to(&mut self, target: f32) {
        self.pos = target;
        self.vel = 0.0;
        self.target = target;
        self.settled = true;
    }

    /// Retargets the spring without resetting velocity, preserving continuous momentum.
    #[inline]
    pub fn retarget(&mut self, target: f32) {
        self.target = target;
        if (self.pos - target).abs() > self.pos_eps || self.vel.abs() > self.vel_eps {
            self.settled = false;
        } else {
            self.snap_to(target);
        }
    }

    /// Retargets a unit-normalized `[0.0, 1.0]` interactive progress spring toward
    /// `target.clamp(0.0, 1.0)`, zeroing opposing residual velocity on release (`target == 0.0`)
    /// or press (`target == 1.0`) so transitions stay strictly monotonic even on 1-frame taps.
    #[inline]
    pub fn retarget_unit_progress(&mut self, target: f32) {
        let clamped_target = target.clamp(0.0, 1.0);
        self.pos = self.pos.clamp(0.0, 1.0);
        if (clamped_target <= 0.0 && self.vel > 0.0) || (clamped_target >= 1.0 && self.vel < 0.0) {
            self.vel = 0.0;
        }
        self.retarget(clamped_target);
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
            self.snap_to(self.target);
        } else {
            self.pos = next_pos;
            self.vel = next_vel;
        }
        true
    }

    /// Advances a unit-normalized `[0.0, 1.0]` progress spring using a strictly critically damped
    /// (`zeta >= 1.00`, zero bounce) closed-form step with `[0.0, 1.0]` clamping and
    /// Snap-and-Freeze deadzone locking:
    /// - Never overshoots below `0.0` or above `1.0`, and never re-wakes via `.abs()`.
    /// - Zeros opposing velocity when targeting `0.0` (`vel > 0.0`) or `1.0` (`vel < 0.0`) so
    ///   release is strictly monotonically non-increasing (`p[i+1] <= p[i]`) for any hold duration.
    /// - Immediately calls [`Self::snap_to`] when:
    ///   - `(target == 0.0 && pos < 0.003 && vel <= 0.0)`, OR
    ///   - `((pos - target).abs() < 0.002 && vel.abs() < 0.01)`.
    #[inline]
    pub fn step_unit_progress(&mut self, spring: Spring, dt: f32) -> bool {
        if self.settled || dt <= 0.0 {
            return false;
        }
        let target = self.target.clamp(0.0, 1.0);
        self.target = target;
        let pos0 = self.pos.clamp(0.0, 1.0);
        let vel0 = if (target == 0.0 && self.vel > 0.0) || (target == 1.0 && self.vel < 0.0) {
            0.0
        } else {
            self.vel
        };
        let damped_spring = if spring.bounce > 0.0 {
            Spring::new(spring.duration, 0.0)
        } else {
            spring
        };
        let (raw_pos, raw_vel) = damped_spring.sample(pos0, vel0, target, dt);
        let next_pos = raw_pos.clamp(0.0, 1.0);
        let next_vel = if (next_pos <= 0.0 && raw_vel < 0.0) || (next_pos >= 1.0 && raw_vel > 0.0)
        {
            0.0
        } else {
            raw_vel
        };

        if (target == 0.0 && next_pos < 0.003 && next_vel <= 0.0)
            || ((next_pos - target).abs() < 0.002 && next_vel.abs() < 0.01)
        {
            self.snap_to(target);
        } else {
            self.pos = next_pos;
            self.vel = next_vel;
        }
        true
    }

    /// Retargets the spring, or snaps immediately to `target` when `reduce_motion` is active.
    #[inline]
    pub fn set_target_with_motion(&mut self, target: f32, reduce_motion: bool) {
        if reduce_motion {
            self.snap(target);
        } else {
            self.retarget(target);
        }
    }

    /// Steps the spring normally, or snaps immediately to `self.target` when `reduce_motion` is active.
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

/// Runtime motion policy profile derived from [`MotionConfig`] and OS `Reduce Motion` status.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShellMotionProfile {
    pub reduce_motion: bool,
    pub reduce_motion_fade_ms: u32,
}

impl Default for ShellMotionProfile {
    fn default() -> Self {
        Self {
            reduce_motion: false,
            reduce_motion_fade_ms: 75,
        }
    }
}

impl ShellMotionProfile {
    /// Builds a [`ShellMotionProfile`] from [`MotionConfig`] and OS `Reduce Motion` flag.
    #[inline]
    pub const fn from_config(cfg: &MotionConfig, os_reduce_motion: bool) -> Self {
        Self {
            reduce_motion: cfg.resolve_effective_reduce_motion(os_reduce_motion),
            reduce_motion_fade_ms: cfg.effective_reduce_motion_fade_ms(),
        }
    }

    /// Returns `Spring::NONE` for spatial properties when `reduce_motion` is true, else `spring`.
    #[inline]
    pub const fn spring_or_instant(&self, spring: Spring) -> Spring {
        spring_for_motion(spring, self.reduce_motion)
    }

    /// Returns the pure-opacity fade transition (`<= 80ms`) when `reduce_motion` is true, or `normal`.
    #[inline]
    pub fn opacity_spring(&self, normal: Spring) -> Spring {
        if self.reduce_motion {
            let secs = (self.reduce_motion_fade_ms.min(REDUCE_MOTION_MAX_FADE_MS) as f32) / 1000.0;
            if secs <= 0.0 {
                Spring::NONE
            } else {
                Spring::new(secs, 0.0)
            }
        } else {
            normal
        }
    }
}

/// Returns `Spring::NONE` when `reduce_motion` is true, preserving immediate spatial updates.
#[inline]
pub const fn spring_for_motion(spring: Spring, reduce_motion: bool) -> Spring {
    if reduce_motion {
        Spring::NONE
    } else {
        spring
    }
}

/// Updates a `Live<f32>` handle, snapping immediately when `reduce_motion` is active.
#[inline]
pub fn set_live_with_motion(live: &Live<f32>, target: f32, reduce_motion: bool) {
    if reduce_motion {
        live.snap(target);
    } else {
        live.set(target);
    }
}

/// Updates a `Live<[f32; 2]>` handle, snapping immediately when `reduce_motion` is active.
#[inline]
pub fn set_live2_with_motion(live: &Live<[f32; 2]>, target: [f32; 2], reduce_motion: bool) {
    if reduce_motion {
        live.snap(target);
    } else {
        live.set(target);
    }
}

/// Returns the container-leads-content entrance animation for inner popover content (`Anim::INSTANT`
/// on instant hover-switch or `Reduce Motion`, otherwise delayed fade-in inside the opening glass).
#[inline]
pub fn popover_content_open_anim(
    is_panel: bool,
    hover_switch_instant: bool,
    reduce_motion: bool,
) -> Anim {
    if hover_switch_instant || reduce_motion {
        return Anim::INSTANT;
    }
    let mut anim: Anim = if is_panel {
        SPRING_POPOVER_CONTENT_FADE_IN.into()
    } else {
        TRANSITION_MENU_OPEN.into()
    };
    anim.delay = if is_panel {
        POPOVER_CONTENT_OPEN_DELAY_SECS
    } else {
        POPOVER_MENU_CONTENT_OPEN_DELAY_SECS
    };
    anim
}

/// Returns the `(down, up)` `Anim` pair for interactive Liquid Glass press swell & energize feedback.
/// Under `Reduce Motion`, press down snaps cleanly and release uses a `<= 80ms` opacity/fill return.
#[inline]
pub fn glass_press_motion_pair(profile: ShellMotionProfile) -> (Anim, Anim) {
    if profile.reduce_motion {
        (
            Anim::INSTANT,
            profile.opacity_spring(SPRING_GLASS_PRESS_RELEASE).into(),
        )
    } else {
        (
            SPRING_GLASS_PRESS_DOWN.into(),
            SPRING_GLASS_PRESS_RELEASE.into(),
        )
    }
}

/// Finite-duration `(down, up)` `Anim` pair for Control Center rapid interactive tiles/buttons.
/// Matches tactile ease-out press feel while landing cleanly in `65ms` / `85ms` with zero
/// asymptotic sub-1-LSB spring tail at high display refresh rates.
#[inline]
pub fn cc_press_motion_pair(profile: ShellMotionProfile) -> (Anim, Anim) {
    if profile.reduce_motion {
        (Anim::INSTANT, Anim::INSTANT)
    } else {
        (
            Curve::tween(0.065, Easing::EASE_OUT).into(),
            Curve::tween(0.085, Easing::EASE_OUT).into(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calibrated_springs_match_exact_zeta_and_duration() {
        assert!((SPRING_DOCK_ENVELOPE_ENTER.duration - 0.13).abs() < 1e-6);
        assert!((SPRING_DOCK_ENVELOPE_ENTER.zeta() - 1.00).abs() < 1e-5);
        assert_eq!(SPRING_DOCK_ENVELOPE_ENTER.bounce, 0.0);
        assert!((SPRING_DOCK_ENVELOPE_EXIT.duration - 0.15).abs() < 1e-6);
        assert!((SPRING_DOCK_ENVELOPE_EXIT.zeta() - 1.00).abs() < 1e-5);
        assert_eq!(SPRING_DOCK_ENVELOPE_EXIT.bounce, 0.0);
        assert!((SPRING_DOCK_ENVELOPE.duration - 0.13).abs() < 1e-6);
        assert!((SPRING_DOCK_ENVELOPE.zeta() - 1.00).abs() < 1e-5);
        assert!((SPRING_DOCK_ENTER.duration - 0.23).abs() < 1e-6);
        assert!((SPRING_DOCK_ENTER.zeta() - 0.87).abs() < 1e-5);
        assert!((SPRING_DOCK_EXIT.duration - 0.24).abs() < 1e-6);
        assert!((SPRING_DOCK_EXIT.zeta() - 1.00).abs() < 1e-5);
        assert!((SPRING_DOCK_MIGRATE_RETRACT.duration - 0.095).abs() < 1e-6);
        assert!((SPRING_DOCK_MIGRATE_RETRACT.zeta() - 1.00).abs() < 1e-5);
        assert!((SPRING_DOCK_MIGRATE_PRESENT.duration - 0.21).abs() < 1e-6);
        assert!((SPRING_DOCK_MIGRATE_PRESENT.zeta() - 0.86).abs() < 1e-5);
        assert!((SPRING_DOCK_AUTOHIDE.duration - 0.24).abs() < 1e-6);
        assert!((SPRING_DOCK_AUTOHIDE.zeta() - 1.00).abs() < 1e-5);
        assert!((SPRING_DOCK_TOOLTIP_GLIDE.duration - 0.14).abs() < 1e-6);
        assert!((SPRING_DOCK_TOOLTIP_GLIDE.zeta() - 1.00).abs() < 1e-5);
        assert!((SPRING_PANEL_POP.duration - 0.20).abs() < 1e-6);
        assert!((SPRING_PANEL_POP.zeta() - 0.92).abs() < 1e-5);
        assert!((SPRING_CC_FLOATING_SHEET.duration - 0.22).abs() < 1e-6);
        assert!((SPRING_CC_FLOATING_SHEET.zeta() - 0.94).abs() < 1e-5);
        assert!((SPRING_CC_CIRCLE_PRESS.duration - 0.11).abs() < 1e-6);
        assert!((SPRING_CC_CIRCLE_PRESS.zeta() - 1.00).abs() < 1e-5);
        assert!((SPRING_TRAY_EXPAND.duration - 0.18).abs() < 1e-6);
        assert!((SPRING_TRAY_EXPAND.zeta() - 0.94).abs() < 1e-5);
        assert!((SPRING_TRAY_REORDER.duration - 0.14).abs() < 1e-6);
        assert!((SPRING_TRAY_REORDER.zeta() - 0.95).abs() < 1e-5);
        assert!((TRANSITION_MENU_OPEN.duration - 0.08).abs() < 1e-6);
        assert_eq!(TRANSITION_MENU_HOVER_SWITCH, Spring::NONE);
        assert!((SPRING_HOME_INDICATOR_EMERGE.duration - 0.20).abs() < 1e-6);
        assert!((SPRING_HOME_INDICATOR_EMERGE.zeta() - 1.00).abs() < 1e-5);
        assert!((SPRING_DOCK_WAKE_FROM_INDICATOR.duration - 0.22).abs() < 1e-6);
        assert!((SPRING_DOCK_WAKE_FROM_INDICATOR.zeta() - 0.94).abs() < 1e-5);
        assert!((SPRING_WINDOW_FAN_OPEN.duration - 0.26).abs() < 1e-6);
        assert!((SPRING_WINDOW_FAN_OPEN.zeta() - 0.94).abs() < 1e-5);
        assert!((SPRING_WINDOW_FAN_LIFT.duration - 0.16).abs() < 1e-6);
        assert!((SPRING_WINDOW_FAN_LIFT.zeta() - 1.00).abs() < 1e-5);
    }

    #[test]
    fn wwdc25_fine_polish_springs_and_helpers_match_spec() {
        assert!((SPRING_GLASS_PRESS_DOWN.duration - 0.10).abs() < 1e-6);
        assert!((SPRING_GLASS_PRESS_DOWN.zeta() - 1.00).abs() < 1e-5);
        assert_eq!(SPRING_GLASS_PRESS_DOWN.bounce, 0.0);
        assert!((SPRING_GLASS_PRESS_RELEASE.duration - 0.092).abs() < 1e-6);
        assert!((SPRING_GLASS_PRESS_RELEASE.zeta() - 1.00).abs() < 1e-5);
        assert_eq!(SPRING_GLASS_PRESS_RELEASE.bounce, 0.0);
        assert!((SPRING_MENUBAR_POLARITY.duration - 0.28).abs() < 1e-6);
        assert!((SPRING_MENUBAR_POLARITY.zeta() - 1.00).abs() < 1e-5);
        assert!((POPOVER_DISMISS_CONTENT_LEAD_RATIO - 0.60).abs() < 1e-6);

        let panel_open = popover_content_open_anim(true, false, false);
        assert!((panel_open.delay - POPOVER_CONTENT_OPEN_DELAY_SECS).abs() < 1e-6);
        let menu_open = popover_content_open_anim(false, false, false);
        assert!((menu_open.delay - POPOVER_MENU_CONTENT_OPEN_DELAY_SECS).abs() < 1e-6);
        assert_eq!(popover_content_open_anim(true, true, false), Anim::INSTANT);
        assert_eq!(popover_content_open_anim(true, false, true), Anim::INSTANT);

        let normal_pair = glass_press_motion_pair(ShellMotionProfile::default());
        assert_eq!(normal_pair.0, SPRING_GLASS_PRESS_DOWN.into());
        assert_eq!(normal_pair.1, SPRING_GLASS_PRESS_RELEASE.into());

        let rm_profile = ShellMotionProfile {
            reduce_motion: true,
            reduce_motion_fade_ms: 150,
        };
        let rm_pair = glass_press_motion_pair(rm_profile);
        assert_eq!(rm_pair.0, Anim::INSTANT);
        assert!(match rm_pair.1.curve {
            rune::Curve::Spring(s) => s.duration <= 0.08 + 1e-6,
            _ => false,
        });
    }

    #[test]
    fn analytic_spring_settles_cleanly_to_zero_wakeups() {
        let mut s = AnalyticSpring1D::normalized(0.0);
        s.retarget(1.0);
        assert!(!s.settled);
        for _ in 0..240 {
            if !s.step(SPRING_DOCK_ENVELOPE, 1.0 / 120.0) {
                break;
            }
        }
        assert!(s.settled);
        assert_eq!(s.pos, 1.0);
        assert!(!s.step(SPRING_DOCK_ENVELOPE, 1.0 / 120.0));
    }

    #[test]
    fn reduce_motion_snaps_springs_immediately_and_caps_fade_to_80ms() {
        let mut s = AnalyticSpring1D::normalized(0.0);
        s.set_target_with_motion(1.0, true);
        assert!(s.settled);
        assert_eq!(s.pos, 1.0);
        assert!(!s.step_with_motion(SPRING_DOCK_ENVELOPE, 1.0 / 120.0, true));

        let mut cfg = MotionConfig::default();
        cfg.tunables.reduce_motion_fade_ms = 200;
        let profile = ShellMotionProfile::from_config(&cfg, true);
        assert!(profile.reduce_motion);
        assert_eq!(profile.spring_or_instant(SPRING_PANEL_POP), Spring::NONE);
        let fade = profile.opacity_spring(SPRING_PANEL_POP);
        assert!(fade.duration <= 0.08 + 1e-6);
    }

    #[test]
    fn glass_press_pointer_down_up_monotonic_release_and_snap_freeze() {
        let dt = 0.0166_f32;
        // Verify both a saturated hold (12 frames) and an ultra-short 1-frame tap release strictly
        // monotonically (`p[i+1] <= p[i]`, zero bounce/negative overshoot) and Snap-and-Freeze to
        // exact `0.0` within `<= 200ms`.
        for hold_frames in [1usize, 3, 6, 12] {
            let mut press_progress = AnalyticSpring1D::normalized(0.0);
            // PointerDown
            press_progress.retarget_unit_progress(1.0);
            let mut prev_down = press_progress.pos;
            for _ in 0..hold_frames {
                press_progress.step_unit_progress(SPRING_GLASS_PRESS_DOWN, dt);
                assert!(
                    press_progress.pos >= prev_down - 1e-6 && press_progress.pos <= 1.0,
                    "hold={hold_frames}: press down must rise monotonically in [0, 1] (prev={prev_down}, now={})",
                    press_progress.pos
                );
                prev_down = press_progress.pos;
            }
            assert!(press_progress.pos > 0.0);

            // PointerUp -> step 0..500ms at dt = 0.0166s
            press_progress.retarget_unit_progress(0.0);
            let mut samples = vec![press_progress.pos];
            let mut settled_ms: Option<f32> = None;
            let total_steps = (0.500 / dt).ceil() as usize;
            for step in 1..=total_steps {
                let changed = press_progress.step_unit_progress(SPRING_GLASS_PRESS_RELEASE, dt);
                let p = press_progress.pos;
                assert!(
                    (0.0..=1.0).contains(&p),
                    "hold={hold_frames} step={step}: progress out of [0, 1]: {p}"
                );
                let prev = *samples.last().unwrap();
                assert!(
                    p <= prev,
                    "hold={hold_frames} step={step}: release bounced upward (prev={prev}, next={p})"
                );
                samples.push(p);
                if press_progress.settled && settled_ms.is_none() {
                    settled_ms = Some(step as f32 * dt * 1000.0);
                } else if settled_ms.is_some() {
                    assert!(
                        !changed,
                        "hold={hold_frames} step={step}: settled spring must stay frozen (zero re-wake)"
                    );
                    assert_eq!(press_progress.pos, 0.0);
                    assert_eq!(press_progress.vel, 0.0);
                }
            }
            let ms = settled_ms.expect("press release must settle within 500ms");
            assert!(
                ms <= 200.0,
                "hold={hold_frames}: press release took {ms:.2}ms (must settle <= 200ms)"
            );
            assert_eq!(press_progress.pos, 0.0);
            assert_eq!(press_progress.vel, 0.0);
            assert!(press_progress.settled);
        }

        // Verify `snap_to` immediately freezes position, target, and velocity.
        let mut s = AnalyticSpring1D::normalized(0.0);
        s.retarget(1.0);
        s.step(SPRING_GLASS_PRESS_DOWN, dt);
        assert!(!s.settled);
        s.snap_to(0.0);
        assert_eq!(s.pos, 0.0);
        assert_eq!(s.target, 0.0);
        assert_eq!(s.vel, 0.0);
        assert!(s.settled);
        assert!(!s.step_unit_progress(SPRING_GLASS_PRESS_RELEASE, dt));
    }
}

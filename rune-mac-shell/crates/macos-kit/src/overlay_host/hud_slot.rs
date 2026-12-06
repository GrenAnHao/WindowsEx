//! Channel B (`SystemHudSlot`): bottom-center transient system HUD slot.

use rune::{Anim, El, Spring, Transition, el};

use crate::motion::{AnalyticSpring1D, REDUCE_MOTION_FADE_SPRING};

use super::focus_anchor::AnchorRect;
use super::lifecycle::{
    OverlayAnchorMode, OverlayInstanceId, OverlayLifecyclePhase, SPRING_OVERLAY_LANE_ENTER,
    SPRING_OVERLAY_LANE_EXIT,
};
use super::transitions::{OVERLAY_PANEL_ENTER_ALPHA, OVERLAY_PANEL_ENTER_SCALE};

/// Channel B instance: self-contained bottom-center system HUD with its own [`OverlayInstanceId`],
/// immutable-on-dismiss [`AnchorRect`], [`OverlayAnchorMode::BottomCenterHud`], and independent
/// enter/exit [`AnalyticSpring1D`].
#[derive(Clone, Debug)]
pub struct SystemHudInstance<T> {
    pub id: OverlayInstanceId,
    pub payload: T,
    pub anchor_mode: OverlayAnchorMode,
    pub frozen_rect: AnchorRect,
    pub enter_exit_spring: AnalyticSpring1D,
    pub phase: OverlayLifecyclePhase,
    pub remaining_secs: Option<f32>,
}

impl<T> SystemHudInstance<T> {
    #[inline]
    pub fn is_active(&self) -> bool {
        self.phase != OverlayLifecyclePhase::Dismissing
    }

    #[inline]
    pub fn is_dismissing(&self) -> bool {
        self.phase == OverlayLifecyclePhase::Dismissing
    }

    /// Transitions this HUD into [`OverlayLifecyclePhase::Dismissing`], permanently freezing
    /// `frozen_rect` and retargeting `enter_exit_spring` toward `0.0` preserving velocity.
    pub fn begin_dismiss(&mut self, reduce_motion: bool) {
        if self.phase == OverlayLifecyclePhase::Dismissing {
            return;
        }
        self.phase = OverlayLifecyclePhase::Dismissing;
        self.remaining_secs = None;
        if reduce_motion && self.enter_exit_spring.pos <= 0.01 {
            self.enter_exit_spring.snap(0.0);
        } else {
            self.enter_exit_spring.retarget(0.0);
        }
    }

    /// Frame-0 locked `1.0` opacity during entrance/active and `1.0 -> 0.0` during dismissal.
    #[inline]
    pub fn visual_opacity(&self) -> f32 {
        match self.phase {
            OverlayLifecyclePhase::Entering | OverlayLifecyclePhase::Active => {
                OVERLAY_PANEL_ENTER_ALPHA
            }
            OverlayLifecyclePhase::Dismissing => self.enter_exit_spring.pos.clamp(0.0, 1.0),
        }
    }

    /// Subtle anchor micro-scale (`0.96 -> 1.0`) centered on the HUD's bottom-center origin
    /// (collapsed to `1.0` under `reduce_motion`).
    #[inline]
    pub fn visual_scale(&self, reduce_motion: bool) -> f32 {
        if reduce_motion {
            return 1.0;
        }
        let progress = self.enter_exit_spring.pos.clamp(0.0, 1.0);
        OVERLAY_PANEL_ENTER_SCALE + (1.0 - OVERLAY_PANEL_ENTER_SCALE) * progress
    }

    /// Wraps `content` in an explicitly keyed, `frozen_rect`-positioned container for
    /// [`super::DualPlaneOverlayHost::push_system_hud`].
    pub fn mount_positioned(&self, content: El, reduce_motion: bool) -> El {
        let scale = self.visual_scale(reduce_motion);
        let opacity = self.visual_opacity();
        let mut slot = el()
            .key(self.id.scoped_key("macos-hud-inst"))
            .absolute(self.frozen_rect.x, self.frozen_rect.y)
            .origin(0.5, 1.0)
            .transition(Transition::none())
            .motion(Spring::NONE)
            .scale_motion(Anim::INSTANT)
            .instant_changes()
            .child(content);
        if (scale - 1.0).abs() > 0.001 {
            slot = slot.scale(scale);
        }
        if opacity < 0.999 {
            slot = slot.opacity(opacity);
        }
        slot
    }
}

/// **Channel B (`SystemHudSlot`)**: physically isolated bottom-center system HUD slot inside
/// `TopmostFloatingLayer`. Replaces only same-kind HUD instances (letting outgoing HUDs finish
/// fading strictly at their own `frozen_rect`), and NEVER touches or evicts [`super::NotificationLane`].
#[derive(Clone, Debug)]
pub struct SystemHudSlot<T> {
    active: Option<SystemHudInstance<T>>,
    dismissing: Vec<SystemHudInstance<T>>,
}

impl<T> Default for SystemHudSlot<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> SystemHudSlot<T> {
    pub fn new() -> Self {
        Self {
            active: None,
            dismissing: Vec::new(),
        }
    }

    /// Shows a new bottom-center HUD instance with a fresh unique [`OverlayInstanceId`].
    /// Any previously active HUD moves into `dismissing` and finishes fading strictly at its own
    /// `frozen_rect`.
    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &mut self,
        payload: T,
        window_w: f32,
        window_h: f32,
        titlebar_h: f32,
        hud_w: f32,
        hud_h: f32,
        lifetime_secs: Option<f32>,
        reduce_motion: bool,
    ) -> OverlayInstanceId {
        if let Some(mut prev) = self.active.take() {
            prev.begin_dismiss(reduce_motion);
            self.dismissing.push(prev);
        }

        let id = OverlayInstanceId::next();
        let frozen_rect = OverlayAnchorMode::BottomCenterHud.compute_rect(
            window_w,
            window_h,
            titlebar_h,
            hud_w,
            hud_h,
            0.0,
        );
        let mut spring = AnalyticSpring1D::normalized(if reduce_motion { 1.0 } else { 0.0 });
        let phase = if reduce_motion {
            OverlayLifecyclePhase::Active
        } else {
            spring.retarget(1.0);
            OverlayLifecyclePhase::Entering
        };
        let sanitized_lifetime = lifetime_secs.filter(|s| s.is_finite() && *s > 0.0);

        self.active = Some(SystemHudInstance {
            id,
            payload,
            anchor_mode: OverlayAnchorMode::BottomCenterHud,
            frozen_rect,
            enter_exit_spring: spring,
            phase,
            remaining_secs: sanitized_lifetime,
        });
        id
    }

    /// Snaps the active HUD immediately to settled [`OverlayLifecyclePhase::Active`] (for
    /// deterministic static CLI `--overlay` snapshot setups).
    pub fn snap_active(&mut self) {
        if let Some(active) = &mut self.active
            && active.phase == OverlayLifecyclePhase::Entering
        {
            active.enter_exit_spring.snap(1.0);
            active.phase = OverlayLifecyclePhase::Active;
        }
    }

    /// Begins dismissing the active HUD strictly at its own bottom-center `frozen_rect`.
    pub fn dismiss(&mut self, reduce_motion: bool) -> bool {
        if let Some(mut prev) = self.active.take() {
            prev.begin_dismiss(reduce_motion);
            self.dismissing.push(prev);
            true
        } else {
            false
        }
    }

    /// Dismisses the active HUD only if its [`OverlayInstanceId`] matches `id`.
    pub fn dismiss_id(&mut self, id: OverlayInstanceId, reduce_motion: bool) -> bool {
        if self.active.as_ref().is_some_and(|inst| inst.id == id) {
            self.dismiss(reduce_motion)
        } else {
            false
        }
    }

    /// Immediately clears active and dismissing HUD instances (for atomic `0 ms` route switches).
    pub fn clear_immediate(&mut self) {
        self.active = None;
        self.dismissing.clear();
    }

    /// Recomputes bottom-center anchor coordinates for the active HUD on viewport resize.
    /// Outgoing `dismissing` HUDs NEVER mutate their `frozen_rect`.
    pub fn sync_viewport(&mut self, window_w: f32, window_h: f32, titlebar_h: f32) {
        if let Some(active) = &mut self.active {
            active.frozen_rect = active.anchor_mode.compute_rect(
                window_w,
                window_h,
                titlebar_h,
                active.frozen_rect.w,
                active.frozen_rect.h,
                0.0,
            );
        }
    }

    /// Updates the active HUD's measured dimensions so its `56.0 DIP` bottom margin is exact.
    /// Ignored for dismissing HUDs so their `frozen_rect` stays immutable during fade-out.
    pub fn update_measured_size(
        &mut self,
        id: OverlayInstanceId,
        measured_w: f32,
        measured_h: f32,
        window_w: f32,
        window_h: f32,
        titlebar_h: f32,
    ) -> bool {
        if !measured_w.is_finite()
            || !measured_h.is_finite()
            || measured_w <= 1.0
            || measured_h <= 1.0
        {
            return false;
        }
        if let Some(active) = &mut self.active
            && active.id == id
            && ((active.frozen_rect.w - measured_w).abs() > 0.5
                || (active.frozen_rect.h - measured_h).abs() > 0.5)
        {
            active.frozen_rect = active.anchor_mode.compute_rect(
                window_w,
                window_h,
                titlebar_h,
                measured_w,
                measured_h,
                0.0,
            );
            return true;
        }
        false
    }

    /// Advances active and dismissing HUD springs plus auto-dismiss countdown.
    /// Returns `true` only when visible state changed.
    pub fn step(&mut self, dt: f32, reduce_motion: bool) -> bool {
        if self.is_empty() || !dt.is_finite() || dt <= 0.0 {
            return false;
        }
        let mut visual_changed = false;

        let mut expired_active = false;
        if let Some(active) = &mut self.active {
            match active.phase {
                OverlayLifecyclePhase::Entering => {
                    if active.enter_exit_spring.step_with_motion(
                        SPRING_OVERLAY_LANE_ENTER,
                        dt,
                        reduce_motion,
                    ) {
                        visual_changed = true;
                    }
                    if active.enter_exit_spring.settled {
                        active.phase = OverlayLifecyclePhase::Active;
                        visual_changed = true;
                    }
                }
                OverlayLifecyclePhase::Active => {
                    if let Some(rem) = &mut active.remaining_secs {
                        *rem -= dt;
                        if *rem <= 0.0 {
                            expired_active = true;
                        }
                    }
                }
                OverlayLifecyclePhase::Dismissing => {
                    expired_active = true;
                }
            }
        }
        if expired_active && let Some(mut prev) = self.active.take() {
            prev.begin_dismiss(reduce_motion);
            self.dismissing.push(prev);
            visual_changed = true;
        }

        let exit_spring = if reduce_motion {
            REDUCE_MOTION_FADE_SPRING
        } else {
            SPRING_OVERLAY_LANE_EXIT
        };
        for inst in &mut self.dismissing {
            if inst.enter_exit_spring.step(exit_spring, dt) {
                visual_changed = true;
            }
        }
        let prev_len = self.dismissing.len();
        self.dismissing.retain(|inst| {
            !(inst.enter_exit_spring.settled && inst.enter_exit_spring.pos <= 0.01)
        });
        if self.dismissing.len() != prev_len {
            visual_changed = true;
        }

        visual_changed
    }

    /// Returns `true` while any HUD spring is in motion or an auto-dismiss countdown is running.
    #[inline]
    pub fn needs_poll(&self) -> bool {
        !self.dismissing.is_empty()
            || self.active.as_ref().is_some_and(|inst| {
                inst.phase != OverlayLifecyclePhase::Active || inst.remaining_secs.is_some()
            })
    }

    #[inline]
    pub fn active(&self) -> Option<&SystemHudInstance<T>> {
        self.active.as_ref()
    }

    #[inline]
    pub fn dismissing(&self) -> &[SystemHudInstance<T>] {
        &self.dismissing
    }

    /// Yields dismissing HUDs first, then the active HUD on top, in deterministic paint order.
    pub fn iter_render_order(&self) -> impl Iterator<Item = &SystemHudInstance<T>> {
        self.dismissing.iter().chain(self.active.iter())
    }

    #[inline]
    pub fn has_active(&self) -> bool {
        self.active.is_some()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.active.is_none() && self.dismissing.is_empty()
    }

    #[inline]
    pub fn total_count(&self) -> usize {
        usize::from(self.active.is_some()) + self.dismissing.len()
    }
}

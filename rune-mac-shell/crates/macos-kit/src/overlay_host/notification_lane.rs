//! Channel A (`NotificationLane`): top-right transient notification stack.

use rune::{Anim, El, Spring, Transition, el};

use crate::motion::{AnalyticSpring1D, REDUCE_MOTION_FADE_SPRING};

use super::focus_anchor::AnchorRect;
use super::lifecycle::{
    NOTIFICATION_LANE_SLIDE_X_DIP, NOTIFICATION_LANE_STACK_GAP_DIP, OverlayAnchorMode,
    OverlayInstanceId, OverlayLifecyclePhase, SPRING_OVERLAY_LANE_ENTER, SPRING_OVERLAY_LANE_EXIT,
};
use super::transitions::OVERLAY_PANEL_ENTER_ALPHA;

/// Channel A instance: self-contained top-right notification with its own [`OverlayInstanceId`],
/// immutable-on-dismiss [`AnchorRect`], [`OverlayAnchorMode::TopRightNotification`], and
/// independent enter/exit [`AnalyticSpring1D`].
#[derive(Clone, Debug)]
pub struct NotificationInstance<T> {
    pub id: OverlayInstanceId,
    pub payload: T,
    pub anchor_mode: OverlayAnchorMode,
    pub frozen_rect: AnchorRect,
    pub enter_exit_spring: AnalyticSpring1D,
    pub phase: OverlayLifecyclePhase,
    pub remaining_secs: Option<f32>,
}

impl<T> NotificationInstance<T> {
    #[inline]
    pub fn is_active(&self) -> bool {
        self.phase != OverlayLifecyclePhase::Dismissing
    }

    #[inline]
    pub fn is_dismissing(&self) -> bool {
        self.phase == OverlayLifecyclePhase::Dismissing
    }

    /// Transitions this notification into [`OverlayLifecyclePhase::Dismissing`], permanently
    /// freezing `frozen_rect` and retargeting `enter_exit_spring` toward `0.0` while preserving
    /// instantaneous spring velocity (zero snap/reset on mid-flight interruption).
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

    /// Frame-0 locked `1.0` opacity during entrance/active (zero linear-light glass bleed) and
    /// smooth `1.0 -> 0.0` fade during [`OverlayLifecyclePhase::Dismissing`].
    #[inline]
    pub fn visual_opacity(&self) -> f32 {
        match self.phase {
            OverlayLifecyclePhase::Entering | OverlayLifecyclePhase::Active => {
                OVERLAY_PANEL_ENTER_ALPHA
            }
            OverlayLifecyclePhase::Dismissing => self.enter_exit_spring.pos.clamp(0.0, 1.0),
        }
    }

    /// Horizontal slide travel along the top-right X axis (`+24 -> 0` on enter, `0 -> +24` on
    /// dismiss; collapsed to `0.0` in-place fade under `reduce_motion`).
    #[inline]
    pub fn visual_slide_offset_x(&self, reduce_motion: bool) -> f32 {
        if reduce_motion {
            return 0.0;
        }
        let progress = self.enter_exit_spring.pos.clamp(0.0, 1.0);
        (1.0 - progress) * NOTIFICATION_LANE_SLIDE_X_DIP
    }

    /// Effective visual window-space rect (`x + slide_x, y, w, h`) strictly locked to top-right.
    #[inline]
    pub fn visual_rect(&self, reduce_motion: bool) -> AnchorRect {
        AnchorRect::new(
            self.frozen_rect.x + self.visual_slide_offset_x(reduce_motion),
            self.frozen_rect.y,
            self.frozen_rect.w,
            self.frozen_rect.h,
        )
    }

    /// Wraps `content` in an explicitly keyed, `frozen_rect`-positioned container for
    /// [`super::DualPlaneOverlayHost::push_notification`].
    pub fn mount_positioned(&self, content: El, reduce_motion: bool) -> El {
        let slide_x = self.visual_slide_offset_x(reduce_motion);
        let opacity = self.visual_opacity();
        let mut slot = el()
            .key(self.id.scoped_key("macos-notif-inst"))
            .absolute(self.frozen_rect.x, self.frozen_rect.y)
            .transition(Transition::none())
            .motion(Spring::NONE)
            .offset_motion(Anim::INSTANT)
            .instant_changes()
            .child(content);
        if slide_x.abs() > 0.001 {
            slot = slot.offset(slide_x, 0.0);
        }
        if opacity < 0.999 {
            slot = slot.opacity(opacity);
        }
        slot
    }
}

/// **Channel A (`NotificationLane`)**: physically isolated top-right notification stack inside
/// `TopmostFloatingLayer`. Owns per-instance [`OverlayInstanceId`], `frozen_rect`, and
/// `enter_exit_spring`; completely decoupled from [`super::SystemHudSlot`].
#[derive(Clone, Debug)]
pub struct NotificationLane<T> {
    instances: Vec<NotificationInstance<T>>,
    max_active: usize,
}

impl<T> Default for NotificationLane<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> NotificationLane<T> {
    pub const DEFAULT_MAX_ACTIVE: usize = 3;

    pub fn new() -> Self {
        Self {
            instances: Vec::new(),
            max_active: Self::DEFAULT_MAX_ACTIVE,
        }
    }

    pub fn with_max_active(mut self, max_active: usize) -> Self {
        self.max_active = max_active.max(1);
        self
    }

    /// Spawns a new top-right notification instance with a fresh unique [`OverlayInstanceId`].
    /// If active stack capacity is reached, the oldest active notification transitions to
    /// [`OverlayLifecyclePhase::Dismissing`] strictly at its own `frozen_rect`.
    #[allow(clippy::too_many_arguments)]
    pub fn push(
        &mut self,
        payload: T,
        window_w: f32,
        window_h: f32,
        titlebar_h: f32,
        banner_w: f32,
        banner_h: f32,
        lifetime_secs: Option<f32>,
        reduce_motion: bool,
    ) -> OverlayInstanceId {
        let active_cnt = self.active_count();
        if active_cnt >= self.max_active
            && let Some(oldest) = self.instances.iter_mut().find(|inst| inst.is_active())
        {
            oldest.begin_dismiss(reduce_motion);
        }
        self.reflow_active_stack(window_w, window_h, titlebar_h);

        let stack_offset_y: f32 = self
            .instances
            .iter()
            .filter(|inst| inst.is_active())
            .map(|inst| inst.frozen_rect.h + NOTIFICATION_LANE_STACK_GAP_DIP)
            .sum();

        let id = OverlayInstanceId::next();
        let frozen_rect = OverlayAnchorMode::TopRightNotification.compute_rect(
            window_w,
            window_h,
            titlebar_h,
            banner_w,
            banner_h,
            stack_offset_y,
        );
        let mut spring = AnalyticSpring1D::normalized(if reduce_motion { 1.0 } else { 0.0 });
        let phase = if reduce_motion {
            OverlayLifecyclePhase::Active
        } else {
            spring.retarget(1.0);
            OverlayLifecyclePhase::Entering
        };
        let sanitized_lifetime = lifetime_secs.filter(|s| s.is_finite() && *s > 0.0);

        self.instances.push(NotificationInstance {
            id,
            payload,
            anchor_mode: OverlayAnchorMode::TopRightNotification,
            frozen_rect,
            enter_exit_spring: spring,
            phase,
            remaining_secs: sanitized_lifetime,
        });
        id
    }

    /// Snaps all currently entering notifications directly to settled [`OverlayLifecyclePhase::Active`]
    /// (for deterministic static CLI `--overlay` snapshot setups).
    pub fn snap_all_active(&mut self) {
        for inst in &mut self.instances {
            if inst.phase == OverlayLifecyclePhase::Entering {
                inst.enter_exit_spring.snap(1.0);
                inst.phase = OverlayLifecyclePhase::Active;
            }
        }
    }

    /// Begins dismissing a specific notification by [`OverlayInstanceId`] strictly at its own
    /// `frozen_rect`.
    pub fn dismiss(&mut self, id: OverlayInstanceId, reduce_motion: bool) -> bool {
        if let Some(inst) = self
            .instances
            .iter_mut()
            .find(|inst| inst.id == id && inst.is_active())
        {
            inst.begin_dismiss(reduce_motion);
            true
        } else {
            false
        }
    }

    /// Begins dismissing the most recently spawned active notification (for layer-by-layer Escape).
    pub fn dismiss_latest(&mut self, reduce_motion: bool) -> bool {
        if let Some(inst) = self
            .instances
            .iter_mut()
            .rev()
            .find(|inst| inst.is_active())
        {
            inst.begin_dismiss(reduce_motion);
            true
        } else {
            false
        }
    }

    /// Begins dismissing all currently active notifications strictly at their respective
    /// `frozen_rect` anchors.
    pub fn dismiss_all_active(&mut self, reduce_motion: bool) -> bool {
        let mut any = false;
        for inst in &mut self.instances {
            if inst.is_active() {
                inst.begin_dismiss(reduce_motion);
                any = true;
            }
        }
        any
    }

    /// Immediately clears all active and dismissing notifications (for atomic `0 ms` route switches).
    pub fn clear_immediate(&mut self) {
        self.instances.clear();
    }

    /// Recomputes top-right coordinates for non-dismissing notifications when the viewport resizes.
    /// Instances already in [`OverlayLifecyclePhase::Dismissing`] keep their `frozen_rect` immutable.
    pub fn sync_viewport(&mut self, window_w: f32, window_h: f32, titlebar_h: f32) {
        self.reflow_active_stack(window_w, window_h, titlebar_h);
    }

    /// Updates a live non-dismissing notification's measured height and reflows active items below
    /// it. Returns `true` if any active rect changed by `> 0.5 pt`.
    pub fn update_measured_height(
        &mut self,
        id: OverlayInstanceId,
        measured_h: f32,
        window_w: f32,
        window_h: f32,
        titlebar_h: f32,
    ) -> bool {
        if !measured_h.is_finite() || measured_h <= 1.0 {
            return false;
        }
        let mut changed = false;
        if let Some(inst) = self
            .instances
            .iter_mut()
            .find(|inst| inst.id == id && inst.is_active())
            && (inst.frozen_rect.h - measured_h).abs() > 0.5
        {
            inst.frozen_rect.h = measured_h;
            changed = true;
        }
        if changed {
            self.reflow_active_stack(window_w, window_h, titlebar_h);
        }
        changed
    }

    fn reflow_active_stack(&mut self, window_w: f32, window_h: f32, titlebar_h: f32) {
        let mut stack_y = 0.0_f32;
        for inst in &mut self.instances {
            if !inst.is_active() {
                // Dismissing instances NEVER mutate `frozen_rect`.
                continue;
            }
            inst.frozen_rect = inst.anchor_mode.compute_rect(
                window_w,
                window_h,
                titlebar_h,
                inst.frozen_rect.w,
                inst.frozen_rect.h,
                stack_y,
            );
            stack_y += inst.frozen_rect.h + NOTIFICATION_LANE_STACK_GAP_DIP;
        }
    }

    /// Advances all enter/exit springs and auto-dismiss lifetimes.
    /// Returns `true` only when visible state (spring value, phase transition, or pruning) changed
    /// so resting active notifications trigger zero redundant view rebuilds.
    pub fn step(&mut self, dt: f32, reduce_motion: bool) -> bool {
        if self.instances.is_empty() || !dt.is_finite() || dt <= 0.0 {
            return false;
        }
        let mut visual_changed = false;
        for inst in &mut self.instances {
            match inst.phase {
                OverlayLifecyclePhase::Entering => {
                    if inst.enter_exit_spring.step_with_motion(
                        SPRING_OVERLAY_LANE_ENTER,
                        dt,
                        reduce_motion,
                    ) {
                        visual_changed = true;
                    }
                    if inst.enter_exit_spring.settled {
                        inst.phase = OverlayLifecyclePhase::Active;
                        visual_changed = true;
                    }
                }
                OverlayLifecyclePhase::Active => {
                    if let Some(rem) = &mut inst.remaining_secs {
                        *rem -= dt;
                        if *rem <= 0.0 {
                            inst.begin_dismiss(reduce_motion);
                            visual_changed = true;
                        }
                    }
                }
                OverlayLifecyclePhase::Dismissing => {
                    let exit_spring = if reduce_motion {
                        REDUCE_MOTION_FADE_SPRING
                    } else {
                        SPRING_OVERLAY_LANE_EXIT
                    };
                    if inst.enter_exit_spring.step(exit_spring, dt) {
                        visual_changed = true;
                    }
                }
            }
        }
        let prev_len = self.instances.len();
        self.instances.retain(|inst| {
            !(inst.phase == OverlayLifecyclePhase::Dismissing
                && inst.enter_exit_spring.settled
                && inst.enter_exit_spring.pos <= 0.01)
        });
        if self.instances.len() != prev_len {
            visual_changed = true;
        }
        visual_changed
    }

    /// Returns `true` while any instance still needs animation stepping or countdown polling.
    #[inline]
    pub fn needs_poll(&self) -> bool {
        self.instances.iter().any(|inst| {
            inst.phase != OverlayLifecyclePhase::Active || inst.remaining_secs.is_some()
        })
    }

    #[inline]
    pub fn instances(&self) -> &[NotificationInstance<T>] {
        &self.instances
    }

    #[inline]
    pub fn get(&self, id: OverlayInstanceId) -> Option<&NotificationInstance<T>> {
        self.instances.iter().find(|inst| inst.id == id)
    }

    #[inline]
    pub fn active_count(&self) -> usize {
        self.instances.iter().filter(|inst| inst.is_active()).count()
    }

    #[inline]
    pub fn dismissing_count(&self) -> usize {
        self.instances
            .iter()
            .filter(|inst| inst.is_dismissing())
            .count()
    }

    #[inline]
    pub fn has_active(&self) -> bool {
        self.active_count() > 0
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.instances.is_empty()
    }
}

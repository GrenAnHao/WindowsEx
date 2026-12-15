use std::fmt;

use macos_kit::overlay_host::{
    AnchorRect, OverlayAnchorMode, OverlayInstanceId, OverlayLifecyclePhase,
};
use rune::Spring;

use crate::appearance::GlassEffectStyle;
use crate::i18n::UiLocale;
use crate::motion::{
    AnalyticSpring1D, SPRING_TOAST_ENTER, SPRING_TOAST_EXIT, SPRING_TOAST_REFLOW,
    ShellMotionProfile,
};
use crate::motion_config::MotionConfig;
use crate::tokens::{
    POPOVER_SHADOW_MARGIN_DIP, TOAST_BANNER_DEFAULT_HEIGHT_DIP, TOAST_BANNER_DEFAULT_LIFETIME_SECS,
    TOAST_BANNER_DEFAULT_MAX_ACTIVE, TOAST_BANNER_MARGIN_RIGHT_DIP, TOAST_BANNER_MIN_HEIGHT_DIP,
    TOAST_BANNER_STACK_GAP_DIP, TOAST_BANNER_TOP_GAP_DIP, TOAST_BANNER_WIDTH_DIP,
};

use super::model::{
    ToastBannerCallbacks, ToastBannerInput, ToastBannerItem, ToastBannerTickResult,
    ToastPushOutcome, estimate_toast_card_height_dip, sanitize_lifetime,
};
use super::policy::{ToastPresentationDecision, ToastPresentationPolicy};
use super::reduce_motion_fade_spring;
use super::slot::ToastBannerSlot;

/// Complete live state for the desktop Toast Notification Banner overlay surface.
pub struct ToastBannerState {
    pub(super) slots: Vec<ToastBannerSlot>,
    max_active: usize,
    default_lifetime_secs: f32,
    pub pause_entire_stack_on_hover: bool,
    stack_hovered: bool,
    pub dark: bool,
    pub reduce_motion: bool,
    pub reduce_transparency: bool,
    pub glass_effect_style: GlassEffectStyle,
    pub glass_refraction_strength: u32,
    pub locale: UiLocale,
    pub motion_config: MotionConfig,
    pub shadow_margin_dip: f32,
    pub now_unix_secs: i64,
    pub(super) clock_now: f64,
    pub callbacks: ToastBannerCallbacks,
    last_emitted_visible: bool,
    last_emitted_hit_rects: Vec<[f32; 4]>,
    last_emitted_backdrop_rects: Vec<[f32; 4]>,
}

impl fmt::Debug for ToastBannerState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ToastBannerState")
            .field("slots", &self.slots)
            .field("max_active", &self.max_active)
            .field("default_lifetime_secs", &self.default_lifetime_secs)
            .field("pause_entire_stack_on_hover", &self.pause_entire_stack_on_hover)
            .field("stack_hovered", &self.stack_hovered)
            .field("dark", &self.dark)
            .field("reduce_motion", &self.reduce_motion)
            .field("reduce_transparency", &self.reduce_transparency)
            .field("glass_effect_style", &self.glass_effect_style)
            .field("locale", &self.locale)
            .field("shadow_margin_dip", &self.shadow_margin_dip)
            .field("now_unix_secs", &self.now_unix_secs)
            .field("callbacks", &self.callbacks)
            .finish()
    }
}

impl Default for ToastBannerState {
    fn default() -> Self {
        Self::new(ToastBannerCallbacks::default())
    }
}

impl ToastBannerState {
    /// Creates an empty desktop toast banner state with macOS 27 defaults (`max_active = 3`,
    /// `lifetime = 5.0 s`, `shadow_margin = 36.0 DIP`, `pause_entire_stack_on_hover = true`).
    pub fn new(callbacks: ToastBannerCallbacks) -> Self {
        Self {
            slots: Vec::new(),
            max_active: TOAST_BANNER_DEFAULT_MAX_ACTIVE,
            default_lifetime_secs: TOAST_BANNER_DEFAULT_LIFETIME_SECS,
            pause_entire_stack_on_hover: true,
            stack_hovered: false,
            dark: true,
            reduce_motion: false,
            reduce_transparency: false,
            glass_effect_style: GlassEffectStyle::LiquidGlass,
            glass_refraction_strength: 100,
            locale: UiLocale::default(),
            motion_config: MotionConfig::default(),
            shadow_margin_dip: POPOVER_SHADOW_MARGIN_DIP,
            now_unix_secs: 0,
            clock_now: 0.0,
            callbacks,
            last_emitted_visible: false,
            last_emitted_hit_rects: Vec::new(),
            last_emitted_backdrop_rects: Vec::new(),
        }
    }

    pub fn with_max_active(mut self, max_active: usize) -> Self {
        self.max_active = max_active.max(1);
        self
    }

    pub fn with_default_lifetime_secs(mut self, secs: f32) -> Self {
        if secs.is_finite() && secs > 0.0 {
            self.default_lifetime_secs = secs;
        }
        self
    }

    pub fn set_dark(&mut self, dark: bool) {
        self.dark = dark;
    }

    pub fn set_locale(&mut self, locale: UiLocale) {
        self.locale = locale;
    }

    pub fn set_reduce_motion(&mut self, reduce_motion: bool) {
        self.reduce_motion = reduce_motion;
    }

    pub fn set_reduce_transparency(&mut self, reduce_transparency: bool) {
        self.reduce_transparency = reduce_transparency;
    }

    pub fn set_glass_effect_style(&mut self, style: GlassEffectStyle) {
        self.glass_effect_style = style;
    }

    pub fn set_glass_refraction_strength(&mut self, strength: u32) {
        self.glass_refraction_strength = strength.min(150);
    }

    pub fn set_motion_config(&mut self, cfg: MotionConfig) {
        self.motion_config = cfg;
    }

    pub fn set_shadow_margin_dip(&mut self, margin_dip: f32) {
        self.shadow_margin_dip = if margin_dip.is_finite() {
            margin_dip.max(0.0)
        } else {
            POPOVER_SHADOW_MARGIN_DIP
        };
    }

    pub fn set_now_unix_secs(&mut self, now_unix_secs: i64) {
        self.now_unix_secs = now_unix_secs;
    }

    /// Returns the resolved [`ShellMotionProfile`] combining `MotionConfig` and OS `Reduce Motion`.
    #[inline]
    pub fn motion_profile(&self) -> ShellMotionProfile {
        ShellMotionProfile::from_config(&self.motion_config, self.reduce_motion)
    }

    /// Returns whether `Reduce Motion` is effectively active for this surface.
    #[inline]
    pub fn effective_reduce_motion(&self) -> bool {
        self.motion_profile().reduce_motion
    }

    /// Evaluates [`ToastPresentationPolicy`] and pushes/updates the banner only when permitted.
    ///
    /// Note: Even when `policy` suppresses the banner (`NotificationCenterOnly`), an empty-body
    /// withdrawal payload still dismisses any currently visible matching card so retracted bubbles
    /// never linger on screen.
    pub fn push_with_policy(
        &mut self,
        input: ToastBannerInput,
        policy: ToastPresentationPolicy,
    ) -> (ToastPresentationDecision, Option<ToastPushOutcome>) {
        if input.body.trim().is_empty() {
            let outcome = self.push_or_update(input);
            return (policy.evaluate(), Some(outcome));
        }
        let decision = policy.evaluate();
        if !decision.should_show_banner() {
            return (decision, None);
        }
        let outcome = self.push_or_update(input);
        (decision, Some(outcome))
    }

    /// Inserts a new desktop toast banner, refreshes an existing `(aumid, tag)` (or matching `id`)
    /// card in-place, or dismisses matching card(s) when `input.body` is empty (e.g. `NIF_INFO`
    /// balloon withdrawal).
    pub fn push_or_update(&mut self, input: ToastBannerInput) -> ToastPushOutcome {
        let rm = self.effective_reduce_motion();

        // Empty body triggers dismissal of matching card(s) without spawning a blank banner.
        if input.body.trim().is_empty() {
            let dismissed = if (!input.tag.trim().is_empty()
                && self.dismiss_by_tag(&input.aumid, &input.tag))
                || (input.id != 0 && self.dismiss_by_id(input.id))
            {
                1
            } else if !input.aumid.trim().is_empty() {
                self.dismiss_by_aumid(&input.aumid)
            } else {
                0
            };
            return ToastPushOutcome::DismissedEmptyBody {
                dismissed_count: dismissed,
            };
        }

        // Priority 1: Same `(aumid, tag)` when `tag` is non-empty -> refresh in-place & reset timer.
        let existing_idx = if !input.tag.trim().is_empty() {
            self.slots.iter().position(|slot| {
                slot.is_active()
                    && slot.item.aumid == input.aumid
                    && slot.item.tag == input.tag
            })
        } else {
            None
        }
        // Priority 2: Same non-zero `id` -> refresh in-place (handles WPN `Updated` events).
        .or_else(|| {
            if input.id != 0 {
                self.slots
                    .iter()
                    .position(|slot| slot.is_active() && slot.item.id == input.id)
            } else {
                None
            }
        });

        if let Some(idx) = existing_idx {
            let lifetime = sanitize_lifetime(input.lifetime_secs, self.default_lifetime_secs);
            let icon_changed = self.slots[idx].item.icon_rgba != input.icon_rgba;
            let slot = &mut self.slots[idx];
            slot.item.id = input.id;
            slot.item.aumid = input.aumid;
            slot.item.app_name = input.app_name;
            slot.item.title = input.title;
            slot.item.body = input.body;
            slot.item.tag = input.tag;
            slot.item.group = input.group;
            slot.item.arrival_time = input.arrival_time;
            slot.item.lifetime_secs = lifetime;
            slot.item.remaining_secs = Some(lifetime);
            if icon_changed {
                slot.item.icon_rgba = input.icon_rgba;
                slot.upload_icon_from_item();
            }
            slot.estimated_height_dip = estimate_toast_card_height_dip(&slot.item);
            slot.measured_height_dip = None;
            let instance_id = slot.instance_id;
            let id = slot.item.id;
            self.sync_hover_pause_flags();
            self.reflow_active_targets(rm);
            self.emit_geometry_and_visibility();
            return ToastPushOutcome::UpdatedInPlace { instance_id, id };
        }

        // Evict the oldest active card if stack capacity is reached.
        if self.active_count() >= self.max_active
            && let Some(oldest) = self.slots.iter_mut().find(|slot| slot.is_active())
        {
            oldest.begin_dismiss(rm);
        }

        let item = ToastBannerItem::from_input(input, self.default_lifetime_secs);
        let id = item.id;
        let est_h = estimate_toast_card_height_dip(&item);
        let instance_id = OverlayInstanceId::next();

        // Compute stack_y below currently active cards (`10 DIP` gap matching `NotificationLane`).
        self.reflow_active_targets(rm);
        let stack_y = self.next_active_stack_y();
        let target_rect = compute_lane_content_rect(est_h, stack_y);

        let mut enter_spring = AnalyticSpring1D::normalized(0.0);
        enter_spring.retarget(1.0);

        let mut slot = ToastBannerSlot {
            instance_id,
            item,
            anchor_mode: OverlayAnchorMode::TopRightNotification,
            phase: OverlayLifecyclePhase::Entering,
            target_rect,
            y_spring: AnalyticSpring1D::new(stack_y),
            enter_exit_spring: enter_spring,
            estimated_height_dip: est_h,
            measured_height_dip: None,
            icon_pixels: None,
        };
        slot.upload_icon_from_item();
        self.slots.push(slot);
        self.sync_hover_pause_flags();
        self.emit_geometry_and_visibility();

        ToastPushOutcome::Inserted { instance_id, id }
    }

    /// Transitions the active banner with notification `id` into `Dismissing` and smoothly reflows
    /// remaining active banners upward via [`SPRING_TOAST_REFLOW`].
    pub fn dismiss_by_id(&mut self, id: u32) -> bool {
        let rm = self.effective_reduce_motion();
        let mut found = false;
        for slot in &mut self.slots {
            if slot.is_active() && slot.item.id == id {
                slot.begin_dismiss(rm);
                found = true;
            }
        }
        if found {
            self.sync_hover_pause_flags();
            self.reflow_active_targets(rm);
            self.emit_geometry_and_visibility();
        }
        found
    }

    /// Transitions the active banner matching `(aumid, tag)` (`tag` non-empty) into `Dismissing`
    /// and smoothly reflows remaining banners.
    pub fn dismiss_by_tag(&mut self, aumid: &str, tag: &str) -> bool {
        if tag.trim().is_empty() {
            return false;
        }
        let rm = self.effective_reduce_motion();
        let mut found = false;
        for slot in &mut self.slots {
            if slot.is_active() && slot.item.aumid == aumid && slot.item.tag == tag {
                slot.begin_dismiss(rm);
                found = true;
            }
        }
        if found {
            self.sync_hover_pause_flags();
            self.reflow_active_targets(rm);
            self.emit_geometry_and_visibility();
        }
        found
    }

    /// Transitions all active banners belonging to `aumid` into `Dismissing` (used for empty-body
    /// `NIF_INFO` tray balloon retraction when `tag` is empty). Returns the number dismissed.
    pub fn dismiss_by_aumid(&mut self, aumid: &str) -> usize {
        if aumid.trim().is_empty() {
            return 0;
        }
        let rm = self.effective_reduce_motion();
        let mut count = 0usize;
        for slot in &mut self.slots {
            if slot.is_active() && slot.item.aumid == aumid {
                slot.begin_dismiss(rm);
                count += 1;
            }
        }
        if count > 0 {
            self.sync_hover_pause_flags();
            self.reflow_active_targets(rm);
            self.emit_geometry_and_visibility();
        }
        count
    }

    /// Transitions all currently active banners into `Dismissing`.
    pub fn dismiss_all(&mut self) -> bool {
        let rm = self.effective_reduce_motion();
        let mut any = false;
        for slot in &mut self.slots {
            if slot.is_active() {
                slot.begin_dismiss(rm);
                any = true;
            }
        }
        if any {
            self.stack_hovered = false;
            self.sync_hover_pause_flags();
            self.emit_geometry_and_visibility();
        }
        any
    }

    /// Immediately clears all active and dismissing banners without exit animations.
    pub fn clear_immediate(&mut self) {
        self.slots.clear();
        self.stack_hovered = false;
        self.emit_geometry_and_visibility();
    }

    /// Updates pointer hover state on a specific banner card (`id`), freezing/resuming countdown
    /// timers accordingly and updating interactive hit rectangles for the overhanging close pill.
    pub fn set_card_hovered(&mut self, id: u32, hovered: bool) -> bool {
        let mut changed = false;
        for slot in &mut self.slots {
            if slot.is_active() && slot.item.id == id && slot.item.hovered != hovered {
                slot.item.hovered = hovered;
                changed = true;
            }
        }
        if changed {
            self.sync_hover_pause_flags();
            self.emit_geometry_and_visibility();
        }
        changed
    }

    /// Updates whole-stack hover state (for example from a Win32 surface hook).
    pub fn set_stack_hovered(&mut self, hovered: bool) -> bool {
        if self.stack_hovered == hovered {
            return false;
        }
        self.stack_hovered = hovered;
        self.sync_hover_pause_flags();
        true
    }

    /// Clears hover state across the entire stack (call on Win32 `WM_MOUSELEAVE` / `PointerLeave`).
    pub fn clear_all_hover(&mut self) -> bool {
        let mut changed = self.stack_hovered;
        self.stack_hovered = false;
        for slot in &mut self.slots {
            if slot.item.hovered {
                slot.item.hovered = false;
                changed = true;
            }
        }
        if changed {
            self.sync_hover_pause_flags();
            self.emit_geometry_and_visibility();
        }
        changed
    }

    /// Forces the top-left close pill (`×`) visible on banner `id` (used for deterministic
    /// headless hover-state visual snapshots).
    pub fn set_force_close_visible(&mut self, id: u32, visible: bool) -> bool {
        let mut changed = false;
        for slot in &mut self.slots {
            if slot.item.id == id && slot.item.force_close_visible != visible {
                slot.item.force_close_visible = visible;
                changed = true;
            }
        }
        if changed {
            self.emit_geometry_and_visibility();
        }
        changed
    }

    /// Returns `true` if any active card or the stack itself is currently hovered.
    #[inline]
    pub fn is_any_hovered(&self) -> bool {
        self.stack_hovered || self.slots.iter().any(|s| s.is_active() && s.item.hovered)
    }

    /// Snaps all currently entering banners directly to settled `Active` and snaps vertical reflow
    /// springs to their targets (used for deterministic static GPU snapshots).
    pub fn snap_all_active(&mut self) {
        let rm = self.effective_reduce_motion();
        self.reflow_active_targets(rm);
        for slot in &mut self.slots {
            if slot.phase == OverlayLifecyclePhase::Entering {
                slot.enter_exit_spring.snap_to(1.0);
                slot.phase = OverlayLifecyclePhase::Active;
            }
            if slot.is_active() {
                slot.y_spring.snap_to(slot.target_rect.y);
            }
        }
        self.emit_geometry_and_visibility();
    }

    /// Records a real GPU-laid-out card height from Rune `El::on_layout`, triggering smooth reflow
    /// for sibling banners below if height changed by `> 0.5 DIP`.
    pub fn update_measured_card_height(
        &mut self,
        instance_id: OverlayInstanceId,
        measured_h: f32,
    ) -> bool {
        if !measured_h.is_finite() || measured_h < 16.0 {
            return false;
        }
        let clamped_h = measured_h.max(TOAST_BANNER_MIN_HEIGHT_DIP);
        let mut changed = false;
        for slot in &mut self.slots {
            if slot.instance_id == instance_id && slot.is_active() {
                let prev = slot.effective_height_dip();
                if (prev - clamped_h).abs() > 0.5 {
                    slot.measured_height_dip = Some(clamped_h);
                    changed = true;
                }
                break;
            }
        }
        if changed {
            let rm = self.effective_reduce_motion();
            self.reflow_active_targets(rm);
            self.emit_geometry_and_visibility();
        }
        changed
    }

    /// Advances all enter/exit springs, vertical reflow springs, and unpaused auto-dismiss
    /// countdowns by `dt` seconds.
    pub fn step(&mut self, dt: f32) -> ToastBannerTickResult {
        if self.slots.is_empty() || !dt.is_finite() || dt <= 0.0 {
            return ToastBannerTickResult::default();
        }

        let profile = self.motion_profile();
        let rm = profile.reduce_motion;
        let rm_fade_spring = reduce_motion_fade_spring(profile);

        self.sync_hover_pause_flags();

        let mut visual_changed = false;
        let mut expired_ids = Vec::new();
        let mut any_newly_dismissing = false;

        for slot in &mut self.slots {
            // 1. Advance vertical reflow spring for active cards (instant snap under Reduce Motion).
            if slot.is_active() && slot.y_spring.step_with_motion(SPRING_TOAST_REFLOW, dt, rm) {
                visual_changed = true;
            }

            // 2. Advance lifecycle phase & enter/exit spring.
            match slot.phase {
                OverlayLifecyclePhase::Entering => {
                    let spring = if rm { rm_fade_spring } else { SPRING_TOAST_ENTER };
                    if spring == Spring::NONE {
                        slot.enter_exit_spring.snap_to(1.0);
                        slot.phase = OverlayLifecyclePhase::Active;
                        visual_changed = true;
                    } else {
                        if slot.enter_exit_spring.step(spring, dt) {
                            visual_changed = true;
                        }
                        if slot.enter_exit_spring.settled {
                            slot.phase = OverlayLifecyclePhase::Active;
                            visual_changed = true;
                        }
                    }
                }
                OverlayLifecyclePhase::Active => {
                    if !slot.item.countdown_paused
                        && let Some(rem) = &mut slot.item.remaining_secs
                    {
                        *rem -= dt;
                        if *rem <= 0.0 {
                            let id = slot.item.id;
                            slot.begin_dismiss(rm);
                            expired_ids.push(id);
                            any_newly_dismissing = true;
                            visual_changed = true;
                        }
                    }
                }
                OverlayLifecyclePhase::Dismissing => {
                    let spring = if rm { rm_fade_spring } else { SPRING_TOAST_EXIT };
                    if spring == Spring::NONE {
                        slot.enter_exit_spring.snap_to(0.0);
                        visual_changed = true;
                    } else if slot.enter_exit_spring.step(spring, dt) {
                        visual_changed = true;
                    }
                }
            }
        }

        if any_newly_dismissing {
            self.sync_hover_pause_flags();
            self.reflow_active_targets(rm);
        }

        let prev_len = self.slots.len();
        self.slots.retain(|slot| {
            !(slot.phase == OverlayLifecyclePhase::Dismissing
                && slot.enter_exit_spring.settled
                && slot.enter_exit_spring.pos <= 0.01)
        });
        if self.slots.len() != prev_len {
            visual_changed = true;
        }

        let became_empty = prev_len > 0 && self.slots.is_empty();
        if became_empty {
            self.stack_hovered = false;
        }

        if visual_changed || became_empty {
            self.emit_geometry_and_visibility();
        }

        if !expired_ids.is_empty()
            && let Some(cb) = &self.callbacks.on_expired
        {
            for &id in &expired_ids {
                cb(id);
            }
        }

        let needs_animation_frame = self.any_spring_animating();
        let next_expiry_secs = self.min_active_unpaused_remaining_secs();

        ToastBannerTickResult {
            visual_changed,
            needs_animation_frame,
            next_expiry_secs,
            expired_ids,
            became_empty,
        }
    }

    #[inline]
    pub fn slots(&self) -> &[ToastBannerSlot] {
        &self.slots
    }

    #[inline]
    pub fn active_count(&self) -> usize {
        self.slots.iter().filter(|s| s.is_active()).count()
    }

    #[inline]
    pub fn dismissing_count(&self) -> usize {
        self.slots.iter().filter(|s| s.is_dismissing()).count()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// Returns `true` if any enter, exit, or vertical reflow spring is currently moving.
    #[inline]
    pub fn any_spring_animating(&self) -> bool {
        self.slots.iter().any(|slot| {
            slot.phase != OverlayLifecyclePhase::Active
                || !slot.enter_exit_spring.settled
                || (slot.is_active() && !slot.y_spring.settled)
        })
    }

    /// Returns `true` while any animation spring is running OR any unpaused countdown is ticking.
    /// Returns `false` when empty (guaranteeing 0 fps idle wakeups) or while all timers are paused.
    #[inline]
    pub fn needs_poll(&self) -> bool {
        self.any_spring_animating() || self.min_active_unpaused_remaining_secs().is_some()
    }

    /// Minimum remaining auto-dismiss duration (seconds) across active unpaused cards.
    #[inline]
    pub fn min_active_unpaused_remaining_secs(&self) -> Option<f32> {
        self.slots
            .iter()
            .filter(|s| s.phase == OverlayLifecyclePhase::Active && !s.item.countdown_paused)
            .filter_map(|s| s.item.remaining_secs)
            .filter(|&rem| rem.is_finite() && rem > 0.0)
            .reduce(f32::min)
    }

    /// Logical content bounding size `(width_dip, height_dip)` of the card column (excluding the
    /// surrounding `shadow_margin_dip`). Returns `(0.0, 0.0)` when empty.
    pub fn content_size_dip(&self) -> (f32, f32) {
        if self.slots.is_empty() {
            return (0.0, 0.0);
        }
        let max_bottom = self
            .slots
            .iter()
            .map(|s| {
                let y = s.y_spring.pos.max(s.target_rect.y).max(0.0);
                y + s.effective_height_dip()
            })
            .fold(0.0_f32, f32::max);
        (
            TOAST_BANNER_WIDTH_DIP,
            max_bottom.max(TOAST_BANNER_DEFAULT_HEIGHT_DIP).ceil(),
        )
    }

    /// Full expanded transparent overlay window size `(width_dip, height_dip)` including
    /// `shadow_margin_dip` (`POPOVER_SHADOW_MARGIN_DIP = 36.0`) on all four sides.
    /// Returns `(0.0, 0.0)` when empty.
    pub fn window_size_dip(&self) -> (f32, f32) {
        let (cw, ch) = self.content_size_dip();
        if cw <= 0.0 || ch <= 0.0 {
            return (0.0, 0.0);
        }
        let margin = self.shadow_margin_dip.max(0.0);
        (cw + margin * 2.0, ch + margin * 2.0)
    }

    /// Returns all currently interactive `HTCLIENT` rectangles (`[x, y, w, h]` in window-local DIPs)
    /// for `shell-compositor`'s `InteractiveHitRegions`. Empty shadow margins and `10 DIP` gaps
    /// between cards stay excluded (`HTTRANSPARENT`).
    pub fn interactive_card_rects_dip(&self) -> Vec<[f32; 4]> {
        let rm = self.effective_reduce_motion();
        let margin = self.shadow_margin_dip.max(0.0);
        let mut rects = Vec::with_capacity(self.slots.len() * 2);
        for slot in &self.slots {
            rects.extend(slot.interactive_hit_rects_in_window(margin, rm));
        }
        rects
    }

    /// Returns exact visual card rectangles (`[x, y, w, h]` in window-local DIPs) for
    /// `shell-compositor`'s multi-region DirectComposition `HostBackdropController`.
    pub fn backdrop_card_rects_dip(&self) -> Vec<[f32; 4]> {
        let rm = self.effective_reduce_motion();
        let margin = self.shadow_margin_dip.max(0.0);
        self.slots
            .iter()
            .filter(|slot| slot.visual_opacity(rm) > 0.02)
            .map(|slot| slot.visual_card_rect_in_window(margin, rm))
            .collect()
    }

    fn next_active_stack_y(&self) -> f32 {
        self.slots
            .iter()
            .filter(|s| s.is_active())
            .map(|s| s.effective_height_dip() + TOAST_BANNER_STACK_GAP_DIP)
            .sum()
    }

    fn sync_hover_pause_flags(&mut self) {
        let any_hovered = self.is_any_hovered();
        for slot in &mut self.slots {
            if slot.is_active() {
                slot.item.countdown_paused = if self.pause_entire_stack_on_hover {
                    any_hovered
                } else {
                    self.stack_hovered || slot.item.hovered
                };
            } else {
                slot.item.countdown_paused = false;
            }
        }
    }

    fn reflow_active_targets(&mut self, reduce_motion: bool) {
        let mut stack_y = 0.0_f32;
        for slot in &mut self.slots {
            if !slot.is_active() {
                continue;
            }
            let h = slot.effective_height_dip();
            slot.target_rect = compute_lane_content_rect(h, stack_y);
            slot.y_spring.set_target_with_motion(stack_y, reduce_motion);
            stack_y += h + TOAST_BANNER_STACK_GAP_DIP;
        }
    }

    fn emit_geometry_and_visibility(&mut self) {
        let visible = !self.slots.is_empty();
        if visible != self.last_emitted_visible {
            self.last_emitted_visible = visible;
            if let Some(cb) = &self.callbacks.on_visibility_changed {
                cb(visible);
            }
        }
        let hit_rects = self.interactive_card_rects_dip();
        let backdrop_rects = self.backdrop_card_rects_dip();
        if hit_rects != self.last_emitted_hit_rects
            || backdrop_rects != self.last_emitted_backdrop_rects
        {
            self.last_emitted_hit_rects = hit_rects.clone();
            self.last_emitted_backdrop_rects = backdrop_rects.clone();
            if let Some(cb) = &self.callbacks.on_rects_changed {
                cb(&hit_rects, &backdrop_rects);
            }
        }
    }

    pub(super) fn handle_user_activate(&mut self, id: u32) {
        if let Some(cb) = &self.callbacks.on_activate {
            cb(id);
        }
        let _ = self.dismiss_by_id(id);
    }

    pub(super) fn handle_user_dismiss(&mut self, id: u32) {
        let _ = self.dismiss_by_id(id);
        if let Some(cb) = &self.callbacks.on_dismiss {
            cb(id);
        }
    }
}

/// Computes content-local [`AnchorRect`] via `OverlayAnchorMode::TopRightNotification` so the
/// vertical stack coordinate math stays locked to `macos-kit::overlay_host::NotificationLane`.
#[inline]
fn compute_lane_content_rect(card_h: f32, stack_y: f32) -> AnchorRect {
    let raw = OverlayAnchorMode::TopRightNotification.compute_rect(
        TOAST_BANNER_WIDTH_DIP + TOAST_BANNER_MARGIN_RIGHT_DIP,
        0.0,
        0.0,
        TOAST_BANNER_WIDTH_DIP,
        card_h,
        stack_y,
    );
    AnchorRect::new(
        raw.x,
        (raw.y - TOAST_BANNER_TOP_GAP_DIP).max(0.0),
        raw.w,
        raw.h,
    )
}

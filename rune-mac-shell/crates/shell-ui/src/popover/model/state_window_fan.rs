//! `PopoverState` methods managing `PopoverContent::WindowFan` textures, arc-lift springs,
//! rotated hit-testing, card selection, and live hover-peek (`on_window_fan_hover`) dispatch.

use std::collections::HashSet;
use std::time::Duration;

use rune::Tx;

use crate::motion::{AnalyticSpring1D, SPRING_WINDOW_FAN_LIFT, SPRING_WINDOW_FAN_OPEN};
use crate::state::load_straight_rgba;
use crate::tokens::{WINDOW_FAN_ARC_DEFAULT_ASPECT, WINDOW_FAN_MAX_CARDS};

use super::super::hit_test::hit_test_window_fan_card_with_motion;
use super::super::window_fan::{
    WINDOW_FAN_SELECT_PREFIX, WindowFanCard, WindowFanCardHit, WindowFanHoverCallback,
    WindowFanSelectCallback,
};
use super::super::window_fan_layout::{compute_window_fan_arc_layout, hover_card_at};
use super::content::{PopoverContent, RgbaImage};
use super::state::PopoverState;

impl PopoverState {
    /// Registers an optional dedicated callback invoked with `(hwnd, is_minimized)` when a card
    /// inside [`PopoverContent::WindowFan`] is clicked (falls back to `callbacks.on_menu_action`
    /// with `"window_fan:select:<hwnd>:<0|1>"` when unset).
    pub fn set_on_window_fan_select(&mut self, cb: Option<WindowFanSelectCallback>) {
        self.on_window_fan_select = cb;
    }

    /// Registers an optional callback invoked with `Some((hwnd, is_minimized))` when pointer hover
    /// enters/switches between [`PopoverContent::WindowFan`] preview cards, or `None` when hover
    /// leaves all cards or the Window Fan closes.
    pub fn set_on_window_fan_hover(&mut self, cb: Option<WindowFanHoverCallback>) {
        self.on_window_fan_hover = cb;
    }

    /// Returns `(hwnd, is_minimized)` for the currently hovered [`WindowFanCard`], if any.
    pub fn hovered_window_fan_target(&self) -> Option<(isize, bool)> {
        let idx = self.window_fan_hovered?;
        let PopoverContent::WindowFan { ref windows, .. } = self.content else {
            return None;
        };
        let visible = &windows[..windows.len().min(WINDOW_FAN_MAX_CARDS)];
        visible.get(idx).map(|c| (c.hwnd, c.is_minimized))
    }

    pub(crate) fn emit_window_fan_hover(&self, target: Option<(isize, bool)>) {
        if let Some(cb) = &self.on_window_fan_hover {
            cb(target);
        }
    }

    /// Clears `window_fan_hovered` if active and notifies `on_window_fan_hover(None)` once.
    pub(crate) fn clear_window_fan_hover_notify(&mut self) {
        if self.window_fan_hovered.take().is_some() {
            self.emit_window_fan_hover(None);
        }
    }

    pub(crate) fn emit_window_fan_select(&mut self, hwnd: isize, is_minimized: bool) {
        if let Some(cb) = &self.on_window_fan_select {
            cb(hwnd, is_minimized);
        } else if let Some(cb) = &self.callbacks.on_menu_action {
            let id = format!(
                "{WINDOW_FAN_SELECT_PREFIX}{hwnd}:{}",
                u8::from(is_minimized)
            );
            cb(&id);
        }
        self.clear_window_fan_hover_notify();
        if let Some(cb) = &self.callbacks.on_dismiss {
            cb();
        }
    }

    /// Hydrates or replaces a Window Fan card's thumbnail texture in place and returns its
    /// shared [`rune::Pixels`] handle for direct background-thread frame streaming (`Pixels::replace`).
    pub fn bind_window_fan_thumbnail_stream(
        &mut self,
        hwnd: isize,
        thumbnail: RgbaImage,
    ) -> Option<rune::Pixels> {
        if !thumbnail.is_valid() {
            return None;
        }
        let PopoverContent::WindowFan {
            ref mut windows, ..
        } = self.content
        else {
            return None;
        };
        let card = windows.iter_mut().find(|c| c.hwnd == hwnd)?;
        let px = self.window_fan_thumbs.entry(hwnd).or_default().clone();
        px.set(thumbnail.width, thumbnail.height, thumbnail.rgba.clone());
        if card.aspect_ratio_milli.is_none() && card.thumbnail.is_none() {
            card.aspect_ratio_milli = Some((WINDOW_FAN_ARC_DEFAULT_ASPECT * 1000.0).round() as u16);
        }
        card.thumbnail = Some(thumbnail);
        Some(px)
    }

    /// Hydrates or replaces a single Window Fan card's thumbnail texture in place (zero reopen
    /// animation or generation bump) when the background capture worker completes.
    /// Returns `true` if a matching card was found and updated.
    pub fn update_window_fan_thumbnail(&mut self, hwnd: isize, thumbnail: RgbaImage) -> bool {
        self.bind_window_fan_thumbnail_stream(hwnd, thumbnail)
            .is_some()
    }

    /// Replaces the card list of an already-open [`PopoverContent::WindowFan`] in place while
    /// preserving active textures and avoiding entrance re-animation.
    pub fn update_window_fan_cards(&mut self, next_windows: Vec<WindowFanCard>) -> bool {
        let prev_target = self.hovered_window_fan_target();
        let PopoverContent::WindowFan {
            ref mut windows, ..
        } = self.content
        else {
            return false;
        };
        *windows = next_windows;
        self.sync_window_fan_textures();
        self.sync_window_fan_motion_slots(false);
        let next_target = self.hovered_window_fan_target();
        if next_target != prev_target {
            self.emit_window_fan_hover(next_target);
        }
        true
    }

    /// Hit-tests `(local_x_dip, local_y_dip)` in popover-window DIPs against any active
    /// [`PopoverContent::WindowFan`] cards after subtracting [`Self::shadow_margin_dip`].
    pub fn hit_test_window_fan_card_at(
        &self,
        local_x_dip: f32,
        local_y_dip: f32,
    ) -> Option<WindowFanCardHit> {
        let m = self.shadow_margin_dip.max(0.0);
        let lifts = self.window_fan_lifts_pos();
        hit_test_window_fan_card_with_motion(
            &self.content,
            &lifts,
            self.window_fan_top,
            local_x_dip - m,
            local_y_dip - m,
        )
    }

    pub(crate) fn window_fan_lifts_pos(&self) -> Vec<f32> {
        self.window_fan_lifts.iter().map(|s| s.pos).collect()
    }

    pub(crate) fn sync_window_fan_motion_slots(&mut self, reset_open: bool) {
        let count = match &self.content {
            PopoverContent::WindowFan { windows, .. } => windows.len().min(WINDOW_FAN_MAX_CARDS),
            _ => 0,
        };
        if count == 0 {
            self.window_fan_lifts.clear();
            self.window_fan_hovered = None;
            self.window_fan_top = None;
            self.window_fan_last_step_now = 0.0;
            self.window_fan_open.snap_to(1.0);
            return;
        }
        if reset_open {
            self.window_fan_hovered = None;
            self.window_fan_top = None;
            self.window_fan_last_step_now = 0.0;
            self.window_fan_lifts = vec![AnalyticSpring1D::normalized(0.0); count];
            if self.reduce_motion {
                self.window_fan_open.snap_to(1.0);
            } else {
                self.window_fan_open.snap_to(0.0);
                self.window_fan_open.retarget(1.0);
            }
        } else {
            self.window_fan_lifts
                .resize(count, AnalyticSpring1D::normalized(0.0));
            if self.window_fan_hovered.is_some_and(|i| i >= count) {
                self.window_fan_hovered = None;
            }
            if self.window_fan_top.is_some_and(|i| i >= count) {
                self.window_fan_top = None;
            }
        }
    }

    /// Updates anti-oscillation hover focus inside an open [`PopoverContent::WindowFan`] and
    /// notifies `on_window_fan_hover` when the hovered preview card changes.
    pub fn update_window_fan_pointer(
        &mut self,
        stage_x_dip: f32,
        stage_y_dip: f32,
        tx: Option<&mut Tx>,
    ) -> bool {
        let (next, next_target) = {
            let PopoverContent::WindowFan { ref windows, .. } = self.content else {
                return false;
            };
            let visible = &windows[..windows.len().min(WINDOW_FAN_MAX_CARDS)];
            if visible.is_empty() {
                return false;
            }
            let layout = compute_window_fan_arc_layout(visible);
            let lifts = self.window_fan_lifts_pos();
            let next = hover_card_at(
                &layout,
                &lifts,
                self.window_fan_hovered,
                stage_x_dip,
                stage_y_dip,
            );
            let target = next
                .and_then(|i| visible.get(i))
                .map(|c| (c.hwnd, c.is_minimized));
            (next, target)
        };
        if next == self.window_fan_hovered {
            return false;
        }
        self.window_fan_hovered = next;
        if let Some(i) = next {
            self.window_fan_top = Some(i);
        }
        for (i, spring) in self.window_fan_lifts.iter_mut().enumerate() {
            let target = if next == Some(i) { 1.0 } else { 0.0 };
            spring.set_target_with_motion(target, self.reduce_motion);
        }
        self.window_fan_last_step_now = 0.0;
        if let Some(t) = tx {
            t.wake_after(Duration::ZERO);
        }
        self.emit_window_fan_hover(next_target);
        true
    }

    /// Clears hover focus inside [`PopoverContent::WindowFan`] while letting elevated `top` settle,
    /// and notifies `on_window_fan_hover(None)` so DWM Live Preview exits immediately.
    pub fn clear_window_fan_hover(&mut self, tx: Option<&mut Tx>) -> bool {
        if self.window_fan_hovered.is_none() {
            return false;
        }
        self.window_fan_hovered = None;
        for spring in &mut self.window_fan_lifts {
            spring.set_target_with_motion(0.0, self.reduce_motion);
        }
        if self.reduce_motion {
            self.window_fan_top = None;
        }
        if let Some(t) = tx {
            t.wake_after(Duration::ZERO);
        }
        self.emit_window_fan_hover(None);
        true
    }

    /// Snaps a specific fan card to its lifted & top-ordered hover state (for headless snapshot
    /// scenes; intentionally side-effect-free on `on_window_fan_hover`).
    pub fn snap_window_fan_hovered_for_scene(&mut self, idx: Option<usize>) {
        self.snap_open_settled();
        let count = self.window_fan_lifts.len();
        let valid = idx.filter(|&i| i < count);
        self.window_fan_hovered = valid;
        self.window_fan_top = valid;
        for (i, spring) in self.window_fan_lifts.iter_mut().enumerate() {
            spring.snap_to(if valid == Some(i) { 1.0 } else { 0.0 });
        }
    }

    pub(crate) fn step_window_fan_springs(&mut self, now: f64, fallback_dt: f32) -> (bool, bool) {
        if !matches!(self.content, PopoverContent::WindowFan { .. }) {
            return (false, false);
        }
        let open_moving = !self.window_fan_open.settled;
        let lift_moving = self.window_fan_lifts.iter().any(|s| !s.settled);
        if !open_moving && !lift_moving {
            if self.window_fan_hovered.is_none()
                && self
                    .window_fan_top
                    .is_some_and(|i| self.window_fan_lifts.get(i).is_none_or(|s| s.pos <= 0.005))
            {
                self.window_fan_top = None;
                return (true, false);
            }
            return (false, false);
        }
        let step_dt = if self.window_fan_last_step_now > 0.0 && now > self.window_fan_last_step_now
        {
            (now - self.window_fan_last_step_now).clamp(1.0 / 360.0, 0.05) as f32
        } else {
            fallback_dt
        };
        let mut changed = false;
        if open_moving {
            changed |=
                self.window_fan_open
                    .step_with_motion(SPRING_WINDOW_FAN_OPEN, step_dt, self.reduce_motion);
        }
        for spring in &mut self.window_fan_lifts {
            if !spring.settled {
                changed |= spring.step_with_motion(SPRING_WINDOW_FAN_LIFT, step_dt, self.reduce_motion);
            }
        }
        self.window_fan_last_step_now = now;
        if self.window_fan_hovered.is_none()
            && self
                .window_fan_top
                .is_some_and(|i| self.window_fan_lifts.get(i).is_none_or(|s| s.pos <= 0.005))
        {
            self.window_fan_top = None;
            changed = true;
        }
        let still_active =
            !self.window_fan_open.settled || self.window_fan_lifts.iter().any(|s| !s.settled);
        if !still_active {
            self.window_fan_last_step_now = 0.0;
        }
        (changed, still_active)
    }

    pub(crate) fn sync_window_fan_textures(&mut self) {
        let PopoverContent::WindowFan { ref windows, .. } = self.content else {
            self.window_fan_thumbs.clear();
            self.window_fan_icons.clear();
            return;
        };
        let visible = &windows[..windows.len().min(WINDOW_FAN_MAX_CARDS)];
        let live_hwnds: HashSet<isize> = visible.iter().map(|c| c.hwnd).collect();
        self.window_fan_thumbs
            .retain(|hwnd, _| live_hwnds.contains(hwnd));
        self.window_fan_icons
            .retain(|hwnd, _| live_hwnds.contains(hwnd));

        for card in visible {
            if let Some(ref thumb) = card.thumbnail
                && thumb.is_valid()
            {
                let px = self.window_fan_thumbs.entry(card.hwnd).or_default();
                px.set(thumb.width, thumb.height, thumb.rgba.clone());
            } else {
                self.window_fan_thumbs.remove(&card.hwnd);
            }

            if let Some(ref icon_img) = card.app_icon
                && icon_img.is_valid()
            {
                let px = self.window_fan_icons.entry(card.hwnd).or_default();
                let _ = load_straight_rgba(
                    px,
                    icon_img.width,
                    icon_img.height,
                    icon_img.rgba.clone(),
                );
            } else {
                self.window_fan_icons.remove(&card.hwnd);
            }
        }
    }
}

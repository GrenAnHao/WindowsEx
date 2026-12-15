use rune::Pixels;

use crate::motion::POPOVER_DISMISS_CONTENT_LEAD_RATIO;
use crate::state::{load_straight_rgba, load_straight_rgba_unpadded};

use super::super::hit_test::hit_test_menu_with_submenu_at;
use super::super::layout::compute_menu_submenu_layout_dip;
use super::content::{PopoverContent, RgbaImage};
use super::menu_items::{
    MenuConfirmFlash, MenuConfirmFlashPhase, MenuItemHit, MenuSubmenuLayoutDip, MenuSubmenuSide,
    PopoverMenuItem,
};
use super::state::PopoverState;

impl PopoverState {
    /// Sets the preferred horizontal cascade side (`Right` / `Left`) for [`PopoverContent::Menu`]
    /// submenus so screens near the right monitor edge expand cleanly leftward.
    pub fn set_submenu_side(&mut self, side: MenuSubmenuSide) {
        self.submenu_side = side;
    }

    /// Returns the active parent + optional cascading submenu card layout geometry in card-local DIPs.
    pub fn active_menu_layout_dip(&self) -> Option<MenuSubmenuLayoutDip> {
        compute_menu_submenu_layout_dip(&self.content, self.open_submenu_index, self.submenu_side)
    }

    /// Expands the enabled [`PopoverMenuItem::Submenu`] at `index`, notifying `on_submenu_changed`
    /// only when the active submenu actually changes.
    pub fn open_submenu(&mut self, index: usize) {
        let valid = matches!(
            &self.content,
            PopoverContent::Menu { items, .. }
                if matches!(
                    items.get(index),
                    Some(PopoverMenuItem::Submenu { items: sub, enabled: true, .. }) if !sub.is_empty()
                )
        );
        if !valid {
            self.close_submenu();
            return;
        }
        if self.open_submenu_index != Some(index) {
            self.open_submenu_index = Some(index);
            self.hovered_submenu_item_index = None;
            if let Some(cb) = &self.on_submenu_changed {
                cb(Some(index));
            }
        }
    }

    /// Collapses any currently open cascading submenu, notifying `on_submenu_changed(None)`.
    pub fn close_submenu(&mut self) {
        if self.open_submenu_index.take().is_some() {
            self.hovered_submenu_item_index = None;
            if let Some(cb) = &self.on_submenu_changed {
                cb(None);
            }
        }
    }

    /// Deterministically snaps the menu settled open with submenu `index` expanded (for headless
    /// visual snapshot tests and deterministic UI specs).
    pub fn snap_submenu_open(&mut self, index: usize) {
        self.snap_open_settled();
        self.open_submenu(index);
    }

    /// Hit-tests `(local_x_dip, local_y_dip)` in popover-window DIPs against the active menu items
    /// (including any open cascading submenu card) after subtracting [`Self::shadow_margin_dip`].
    pub fn hit_test_menu_item_at(&self, local_x_dip: f32, local_y_dip: f32) -> Option<MenuItemHit> {
        let m = self.shadow_margin_dip.max(0.0);
        hit_test_menu_with_submenu_at(
            &self.content,
            self.open_submenu_index,
            self.submenu_side,
            local_x_dip - m,
            local_y_dip - m,
            self.option_alt_held,
        )
    }

    /// Updates live pointer-drag hover state for Press-Drag-Release, automatically expanding/closing
    /// cascading submenus and highlighting ONLY enabled action or submenu items.
    pub fn set_drag_hover_point(&mut self, point_dip: Option<(f32, f32)>) -> Option<MenuItemHit> {
        let hit = point_dip.and_then(|(x, y)| self.hit_test_menu_item_at(x, y));
        match hit.as_ref() {
            Some(h) if h.submenu_parent_index.is_some() => {
                self.hovered_menu_index = None;
                self.hovered_submenu_item_index = h.enabled.then_some(h.index);
            }
            Some(h) => {
                self.hovered_submenu_item_index = None;
                self.hovered_menu_index = h.enabled.then_some(h.index);
                if h.enabled {
                    if h.is_submenu {
                        self.open_submenu(h.index);
                    } else {
                        self.close_submenu();
                    }
                }
            }
            None => {
                self.hovered_menu_index = None;
                self.hovered_submenu_item_index = None;
            }
        }
        hit
    }

    /// Begins the menu confirmation flash for a hit-tested enabled item (expanding a submenu row
    /// in-place and returning `false` so parent triggers never close the menu).
    pub fn execute_menu_hit_with_flash(&mut self, hit: &MenuItemHit) -> bool {
        if !hit.enabled {
            return false;
        }
        if hit.is_submenu {
            self.open_submenu(hit.index);
            return false;
        }
        self.begin_menu_confirm_flash(hit.id.clone());
        true
    }

    /// Starts the menu confirmation flash (`menu_confirm_flash_pulses` pulses + fadeout, or
    /// pure `<= 80ms` fade under Reduce Motion) for `action_id`.
    pub fn begin_menu_confirm_flash(&mut self, action_id: impl Into<String>) {
        self.hovered_menu_index = None;
        self.hovered_submenu_item_index = None;
        let initial_phase =
            if self.reduce_motion || self.motion_config.tunables.menu_confirm_flash_pulses == 0 {
                MenuConfirmFlashPhase::FadeOut
            } else {
                MenuConfirmFlashPhase::Off
            };
        self.confirm_flash = Some(MenuConfirmFlash {
            action_id: action_id.into(),
            started_at: None,
            phase: initial_phase,
        });
        self.enter_opacity.snap(1.0);
        self.content_opacity.snap(1.0);
    }

    /// Returns the active confirmation flash `(action_id, phase)` if currently running.
    pub fn active_confirm_flash(&self) -> Option<(&str, MenuConfirmFlashPhase)> {
        self.confirm_flash
            .as_ref()
            .map(|f| (f.action_id.as_str(), f.phase))
    }

    /// Immediately finishes any in-flight menu confirmation flash and dispatches its committed
    /// `on_menu_action` callback (preventing outside-click dismissal during the 190ms flash from
    /// silently dropping an already-clicked menu item). Returns `true` if a pending action ran.
    pub fn flush_confirm_flash_action(&mut self) -> bool {
        let Some(flash) = self.confirm_flash.take() else {
            return false;
        };
        self.enter_opacity.snap(0.0);
        self.content_opacity.snap(0.0);
        if let Some(cb) = &self.callbacks.on_menu_action {
            cb(&flash.action_id);
        }
        true
    }

    /// Stores a decoded straight-alpha RGBA photo texture in a bounded 16-entry LRU cache so
    /// Gallery & Stack Editor render local folder photo backgrounds and cover artwork.
    pub fn set_photo_rgba(&mut self, path: String, width: u32, height: u32, rgba: Vec<u8>) {
        const POPOVER_PHOTO_CACHE_MAX: usize = 16;
        if path.is_empty() || width == 0 || height == 0 {
            return;
        }
        self.photo_cache_order.retain(|k| k != &path);
        self.photo_cache_order.push_back(path.clone());
        let is_media_art = path == shell_widget_ir::MEDIA_ARTWORK_PHOTO_KEY;
        let px = self.photo_cache.entry(path).or_default();
        if is_media_art {
            let _ = load_straight_rgba_unpadded(px, width, height, rgba);
        } else {
            let _ = load_straight_rgba(px, width, height, rgba);
        }
        while self.photo_cache_order.len() > POPOVER_PHOTO_CACHE_MAX {
            if let Some(evicted) = self.photo_cache_order.pop_front() {
                self.photo_cache.remove(&evicted);
            }
        }
    }

    /// Removes a previously cached photo entry by key (e.g. when playback stops).
    pub fn remove_photo_rgba(&mut self, path: &str) {
        self.photo_cache.remove(path);
        self.photo_cache_order.retain(|k| k != path);
    }

    pub(crate) fn clear_photo_cache(&mut self) {
        self.photo_cache.clear();
        self.photo_cache_order.clear();
    }

    pub(crate) fn sync_photo_cache_for_content(&mut self) {
        if !matches!(
            self.content,
            PopoverContent::WidgetGallery(_)
                | PopoverContent::StackEditor(_)
                | PopoverContent::WidgetSettings(_)
                | PopoverContent::NotificationCenter(_)
        ) {
            self.clear_photo_cache();
        }
    }

    pub(super) fn sync_notification_icons(&mut self) {
        let PopoverContent::NotificationCenter(ref nc) = self.content else {
            self.notification_icons.clear();
            return;
        };
        let mut live_keys: std::collections::HashSet<&str> = std::collections::HashSet::new();
        for item in &nc.items {
            if !item.icon_key.is_empty() && item.icon.as_ref().is_some_and(RgbaImage::is_valid) {
                live_keys.insert(item.icon_key.as_str());
            }
        }
        self.notification_icons
            .retain(|k, _| live_keys.contains(k.as_str()));

        for item in &nc.items {
            if item.icon_key.is_empty() {
                continue;
            }
            if let Some(ref img) = item.icon
                && img.is_valid()
                && !self.notification_icons.contains_key(&item.icon_key)
            {
                let px = Pixels::new();
                if load_straight_rgba(&px, img.width, img.height, img.rgba.clone()) {
                    self.notification_icons.insert(item.icon_key.clone(), px);
                }
            }
        }
    }

    /// Advances an active menu confirmation flash to monotonic timestamp `now_secs`.
    /// Returns `true` if the flash is still in flight (caller should continue polling), or `false`
    /// once complete or idle.
    pub fn advance_confirm_flash(&mut self, now_secs: f64) -> bool {
        self.clock_now = now_secs;
        let Some(ref mut flash) = self.confirm_flash else {
            return false;
        };
        let started_at = *flash.started_at.get_or_insert(now_secs);
        let elapsed_ms = ((now_secs - started_at).max(0.0) * 1000.0) as u64;
        if self.reduce_motion {
            let fade_ms = u64::from(self.motion_config.effective_reduce_motion_fade_ms());
            if elapsed_ms < fade_ms && fade_ms > 0 {
                flash.phase = MenuConfirmFlashPhase::FadeOut;
                let alpha = (1.0 - elapsed_ms as f32 / fade_ms as f32).clamp(0.0, 1.0);
                self.enter_opacity.set(alpha);
                self.content_opacity.snap(1.0);
                return true;
            }
            let action_id = flash.action_id.clone();
            self.confirm_flash = None;
            self.enter_opacity.snap(0.0);
            self.content_opacity.snap(0.0);
            if let Some(cb) = &self.callbacks.on_menu_action {
                cb(&action_id);
            }
            return false;
        }

        let pulses = u64::from(self.motion_config.tunables.menu_confirm_flash_pulses);
        let pulse_ms = u64::from(self.motion_config.tunables.menu_confirm_pulse_ms.max(1));
        let fadeout_ms = u64::from(self.motion_config.tunables.menu_confirm_fadeout_ms);
        let cycle_ms = pulse_ms * 2;
        let flash_total_ms = pulses * cycle_ms;
        let total_ms = flash_total_ms + fadeout_ms;

        if elapsed_ms < flash_total_ms {
            let in_cycle = elapsed_ms % cycle_ms;
            flash.phase = if in_cycle < pulse_ms {
                MenuConfirmFlashPhase::Off
            } else {
                MenuConfirmFlashPhase::On
            };
            self.enter_opacity.set(1.0);
            self.content_opacity.set(1.0);
            true
        } else if elapsed_ms < total_ms && fadeout_ms > 0 {
            flash.phase = MenuConfirmFlashPhase::FadeOut;
            let fade_elapsed = (elapsed_ms - flash_total_ms) as f32;
            let fade_progress = (fade_elapsed / (fadeout_ms as f32)).clamp(0.0, 1.0);
            let shell_alpha = (1.0 - fade_progress).clamp(0.0, 1.0);
            let content_alpha =
                (1.0 - fade_progress / POPOVER_DISMISS_CONTENT_LEAD_RATIO).clamp(0.0, 1.0);
            self.enter_opacity.set(shell_alpha);
            self.content_opacity.set(content_alpha);
            true
        } else {
            let action_id = flash.action_id.clone();
            self.confirm_flash = None;
            self.enter_opacity.snap(0.0);
            self.content_opacity.snap(0.0);
            if let Some(cb) = &self.callbacks.on_menu_action {
                cb(&action_id);
            }
            false
        }
    }
}

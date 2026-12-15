use crate::dock::{
    DOCK_CONFIG_MAX_ICON_SIZE_DIP, DOCK_CONFIG_MIN_ICON_SIZE_DIP, DOCK_MAX_MAGNIFY_SCALE,
    DOCK_MIN_MAGNIFY_SCALE, DockLayoutConfig, DockScaleMetrics, compute_dock_window_height_dip,
};
use crate::i18n::UiLocale;
use crate::motion_config::MotionConfig;

use super::super::common::next_dark_running_dots_for_luma;
use super::types::{DockItemState, DockMotionSlot, DockSlotLayout, DockState, DownloadsStackViewState, RecycleBinViewState};

impl DockState {
    /// Number of trailing utility slots (`1` for Trash only, `2` when Downloads Stack is enabled).
    #[inline]
    pub fn trailing_utility_count(&self) -> usize {
        1 + usize::from(self.downloads_stack.enabled)
    }

    /// Total number of slots across all three zones (`items.len() + trailing_utility_count()`).
    #[inline]
    pub fn total_slot_count(&self) -> usize {
        self.items.len() + self.trailing_utility_count()
    }

    /// Slot index of the optional Downloads Stack folder immediately left of Recycle Bin, if enabled.
    #[inline]
    pub fn downloads_stack_slot_index(&self) -> Option<usize> {
        self.downloads_stack.enabled.then_some(self.items.len())
    }

    /// Index of the Recycle Bin slot in the Dock's unified slot space.
    #[inline]
    pub fn recycle_bin_slot_index(&self) -> usize {
        self.items.len() + usize::from(self.downloads_stack.enabled)
    }

    /// Returns the active [`DockLayoutConfig`] reflecting resting icon size, hover magnification,
    /// Zone 1 pinned count, and trailing utility count (`1` or `2`).
    pub fn layout_config(&self) -> DockLayoutConfig {
        let zone1_count = self
            .items
            .iter()
            .enumerate()
            .filter(|(i, item)| {
                item.is_pinned
                    || (self.is_slot_leaving(*i)
                        && self.slots.get(*i).is_some_and(|s| s.was_pinned))
            })
            .count();
        DockLayoutConfig {
            base_icon_dip: self.base_icon_dip,
            max_scale: self.max_scale,
            pinned_count: zone1_count,
            trailing_utility_count: self.trailing_utility_count(),
        }
        .normalized()
    }

    /// Updates the Downloads Stack folder slot state (inheriting `self.locale`), adding or removing
    /// its trailing utility motion slot immediately without disturbing pinned apps or Recycle Bin.
    pub fn set_downloads_stack(&mut self, mut stack: DownloadsStackViewState) {
        stack.locale = self.locale;
        let was_enabled = self.downloads_stack.enabled;
        let now_enabled = stack.enabled;
        self.downloads_stack = stack;
        self.prewarm_tooltip_widths();
        self.reconcile_downloads_stack_slot(was_enabled, now_enabled);
    }

    /// Enables or disables the Downloads Stack folder slot immediately left of Recycle Bin.
    pub fn set_downloads_stack_enabled(&mut self, enabled: bool) {
        let was_enabled = self.downloads_stack.enabled;
        if was_enabled == enabled {
            return;
        }
        self.downloads_stack.enabled = enabled;
        self.reconcile_downloads_stack_slot(was_enabled, enabled);
    }

    fn reconcile_downloads_stack_slot(&mut self, was_enabled: bool, now_enabled: bool) {
        let app_count = self.items.len();
        if !was_enabled && now_enabled {
            let insert_at = app_count.min(self.slots.len());
            self.slots.insert(insert_at, DockMotionSlot::default());
        } else if was_enabled && !now_enabled && self.slots.len() > app_count + 1 {
            self.slots.remove(app_count);
        }
        self.sync_slot_count();
        if was_enabled != now_enabled {
            if self.hovered_index.is_some_and(|h| h >= app_count) {
                self.hovered_index = None;
            }
            if self
                .drag_drop_hover_index
                .is_some_and(|d| !self.accepts_file_drop_at_slot(d))
            {
                self.drag_drop_hover_index = None;
            }
        }
        let _ = self.refresh_live_transforms();
        self.publish_current_pill_rect();
        self.sync_animation_active();
    }

    /// Configures an explicit monitor logical width (DIPs) used for auto-shrink alongside
    /// `window_size.0`, refreshing live geometry immediately.
    pub fn set_monitor_width_dip(&mut self, monitor_width_dip: f32) {
        if !monitor_width_dip.is_finite() || monitor_width_dip <= 0.0 {
            return;
        }
        if self
            .monitor_width_dip
            .is_some_and(|prev| (prev - monitor_width_dip).abs() < 0.01)
        {
            return;
        }
        self.monitor_width_dip = Some(monitor_width_dip);
        let _ = self.refresh_live_transforms();
        self.publish_current_pill_rect();
        self.sync_animation_active();
    }

    /// Configures the resting baseline icon size in DIPs (`32.0..=72.0 DIP`, default `44.0 DIP`).
    pub fn set_base_icon_size_dip(&mut self, base_icon_dip: f32) {
        if !base_icon_dip.is_finite() {
            return;
        }
        let clamped =
            base_icon_dip.clamp(DOCK_CONFIG_MIN_ICON_SIZE_DIP, DOCK_CONFIG_MAX_ICON_SIZE_DIP);
        if (self.base_icon_dip - clamped).abs() < 0.01 {
            return;
        }
        self.base_icon_dip = clamped;
        let _ = self.refresh_live_transforms();
        self.publish_current_pill_rect();
        self.sync_animation_active();
    }

    /// Returns the configured resting baseline icon size in DIPs (`32.0..=72.0 DIP`).
    #[inline]
    pub fn base_icon_size_dip(&self) -> f32 {
        self.base_icon_dip
    }

    /// Configures the peak cosine-bell hover magnification factor (`1.0..=2.0`, default `1.48`).
    /// Setting `1.0` cleanly disables magnification and horizontal capsule expansion while keeping
    /// hover tooltips and click interactions intact.
    pub fn set_max_scale(&mut self, max_scale: f32) {
        if !max_scale.is_finite() {
            return;
        }
        let clamped = max_scale.clamp(DOCK_MIN_MAGNIFY_SCALE, DOCK_MAX_MAGNIFY_SCALE);
        if (self.max_scale - clamped).abs() < 1e-4 {
            return;
        }
        self.max_scale = clamped;
        let _ = self.refresh_live_transforms();
        self.publish_current_pill_rect();
        self.sync_animation_active();
    }

    /// Returns the configured peak hover magnification factor (`1.0..=2.0`).
    #[inline]
    pub fn max_scale(&self) -> f32 {
        self.max_scale
    }

    /// Returns the required logical Dock overlay window height in DIPs for the current effective
    /// icon size and magnification factor: `(effective_icon_dip * max_scale + 64.0).max(128.0)`.
    #[inline]
    pub fn recommended_window_height_dip(&self) -> f32 {
        compute_dock_window_height_dip(self.effective_icon_dip(), self.max_scale)
    }

    /// Updates the set of `app_id`s currently displayed in the Recent Apps section.
    pub fn set_recent_app_ids(&mut self, ids: impl IntoIterator<Item = String>) {
        self.recent_app_ids = ids.into_iter().collect();
    }

    /// Returns `true` when slot `index` is a live non-running Recent Apps entry.
    pub fn is_slot_recent(&self, index: usize) -> bool {
        if index >= self.items.len() || self.is_slot_leaving(index) {
            return false;
        }
        let item = &self.items[index];
        !item.is_pinned && (!item.is_running || self.recent_app_ids.contains(&item.app_id))
    }

    /// Promotes a non-running Recent Apps slot matching `app_id` to running in place (`is_running = true`)
    /// without shifting its slot index or triggering an entrance fade-in pop.
    pub fn promote_recent_to_running(&mut self, app_id: &str) -> Option<usize> {
        let idx = self.find_live_app_index(app_id)?;
        if let Some(item) = self.items.get_mut(idx) {
            item.is_running = true;
        }
        self.recent_app_ids.remove(app_id);
        if let Some(slot) = self.slots.get_mut(idx) {
            slot.leaving = false;
            slot.presence = 1.0;
            slot.opacity.snap(1.0);
        }
        let _ = self.refresh_live_transforms();
        Some(idx)
    }

    /// Explicitly sets whether running indicator dots use high-contrast dark fill (`true` on bright
    /// wallpapers, `false` for `#D8FFFFFF` light dots on dark wallpapers).
    pub fn set_use_dark_running_dots(&mut self, use_dark: bool) {
        self.use_dark_running_dots = use_dark;
    }

    /// Updates `use_dark_running_dots` from a sampled desktop wallpaper strip mean luminance (`0..=1`)
    /// with hysteresis (`> 0.53 -> true`, `<= 0.45 -> false`) and returns the new flag.
    pub fn update_running_dot_contrast_for_luma(&mut self, mean_luma: f32) -> bool {
        let next = next_dark_running_dots_for_luma(self.use_dark_running_dots, mean_luma);
        self.use_dark_running_dots = next;
        next
    }

    /// Returns whether slot `slot_index` accepts external OLE file drops (`true` for live regular
    /// apps and Recycle Bin; `false` for leaving tombstones, virtual `rune:apps` launcher,
    /// Downloads Stack, and out-of-range indices).
    #[inline]
    pub fn accepts_file_drop_at_slot(&self, slot_index: usize) -> bool {
        if slot_index < self.items.len() {
            !self.is_slot_leaving(slot_index) && !self.items[slot_index].is_virtual_apps_launcher()
        } else {
            slot_index == self.recycle_bin_slot_index()
        }
    }

    /// Returns the active [`DockScaleMetrics`] computed for the current three-zone layout and
    /// monitor width budget. When `monitor_width_dip` has been set explicitly by `shell-app`, it is
    /// used directly so bucketed SwapChain window widths (`window_size.0 < monitor_width_dip`) never
    /// trigger premature auto-shrink before window resize completes; otherwise falls back to
    /// `window_size.0`.
    pub fn scale_metrics(&self) -> DockScaleMetrics {
        let budget_w = match self.monitor_width_dip {
            Some(mw) if mw.is_finite() && mw > 0.0 => mw,
            _ => self.window_size.0,
        };
        let cfg = self.layout_config();
        DockScaleMetrics::for_layout(self.items.len(), &cfg, budget_w)
    }

    /// Returns the active effective resting icon size in DIPs (`24.0..=base_icon_dip`).
    #[inline]
    pub fn effective_icon_dip(&self) -> f32 {
        self.scale_metrics().effective_icon_dip
    }

    /// Returns the active resting Dock pill height in DIPs (`64.0` when unshrunk at `44.0 DIP`).
    #[inline]
    pub fn current_pill_height_dip(&self) -> f32 {
        self.scale_metrics().pill_height_dip
    }

    /// Returns slot `index`'s current presence (`0.0..=1.0`; `1.0` for the trailing Recycle Bin).
    #[inline]
    pub fn slot_presence(&self, index: usize) -> f32 {
        if index < self.items.len() {
            self.slots
                .get(index)
                .map_or(1.0, |slot| slot.presence.clamp(0.0, 1.0))
        } else {
            1.0
        }
    }

    /// Returns `true` if slot `index` is currently a departing tombstone animating out to `0.0`.
    #[inline]
    pub fn is_slot_leaving(&self, index: usize) -> bool {
        index < self.items.len() && self.slots.get(index).is_some_and(|slot| slot.leaving)
    }

    /// Returns the number of live (non-leaving) application items currently on the Dock.
    pub fn live_item_count(&self) -> usize {
        (0..self.items.len())
            .filter(|&i| !self.is_slot_leaving(i))
            .count()
    }

    /// Returns references to all live (non-leaving) application items in slot order.
    pub fn live_items(&self) -> Vec<&DockItemState> {
        self.items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| (!self.is_slot_leaving(i)).then_some(item))
            .collect()
    }

    /// Returns the number of live (non-leaving) pinned application items.
    pub fn pinned_count(&self) -> usize {
        self.items
            .iter()
            .enumerate()
            .filter(|(i, item)| item.is_pinned && !self.is_slot_leaving(*i))
            .count()
    }

    /// Finds the visual slot index of a live (non-leaving) app matching `app_id`.
    pub fn find_live_app_index(&self, app_id: &str) -> Option<usize> {
        self.items
            .iter()
            .enumerate()
            .find_map(|(i, item)| (item.app_id == app_id && !self.is_slot_leaving(i)).then_some(i))
    }

    /// Returns whether any app slot has an active `presence` entrance or exit transition.
    pub fn has_active_presence_transitions(&self) -> bool {
        let app_count = self.items.len();
        self.slots.iter().take(app_count).any(|slot| {
            let target = if slot.leaving { 0.0 } else { 1.0 };
            slot.leaving || (slot.presence - target).abs() > 1e-4
        })
    }

    /// Returns whether any sibling slot still has a non-zero horizontal drag-reorder slide offset.
    pub fn has_active_drag_slide(&self) -> bool {
        self.slots.iter().any(|slot| slot.drag_shift_x.abs() > 1e-3)
    }

    /// Computes exact per-slot resting centers, presence-weighted gaps, dual divider weights, and
    /// resting pill width in one shared pure pass used by layout, hit-testing, fisheye, and view.
    pub(crate) fn compute_slot_layout(&self) -> DockSlotLayout {
        let metrics = self.scale_metrics();
        let app_count = self.items.len();
        let trailing_count = self.trailing_utility_count();

        let mut zone1_max_p = 0.0_f32;
        let mut zone2_max_p = 0.0_f32;
        let mut has_zone1 = false;
        let mut first_zone2: Option<usize> = None;
        for i in 0..app_count {
            let p = self.slot_presence(i);
            let in_zone1 = self.items[i].is_pinned
                || (self.is_slot_leaving(i) && self.slots.get(i).is_some_and(|s| s.was_pinned));
            if in_zone1 {
                has_zone1 = true;
                zone1_max_p = zone1_max_p.max(p);
            } else {
                if first_zone2.is_none() {
                    first_zone2 = Some(i);
                }
                zone2_max_p = zone2_max_p.max(p);
            }
        }
        let (pinned_divider_before_idx, pinned_divider_weight) = match (has_zone1, first_zone2) {
            (true, Some(split_idx)) => (Some(split_idx), zone1_max_p * zone2_max_p),
            _ => (None, 0.0),
        };

        let mut cursor_x = metrics.pad_x_dip;
        let mut centers = Vec::with_capacity(app_count + trailing_count);
        let mut zone_prev_max_p = 0.0_f32;
        let mut all_prev_max_p = 0.0_f32;

        for i in 0..app_count {
            let p = self.slot_presence(i);
            if pinned_divider_before_idx == Some(i) {
                if pinned_divider_weight > 0.0 {
                    cursor_x += (metrics.divider_side_margin_dip * 2.0 + metrics.divider_width_dip)
                        * pinned_divider_weight;
                }
                zone_prev_max_p = 0.0;
            }
            let gap_before = if i == 0 || pinned_divider_before_idx == Some(i) {
                0.0
            } else {
                metrics.icon_gap_dip * p * zone_prev_max_p
            };
            cursor_x += gap_before;
            let slot_w = metrics.effective_icon_dip * p;
            centers.push(cursor_x + slot_w * 0.5);
            cursor_x += slot_w;
            zone_prev_max_p = zone_prev_max_p.max(p);
            all_prev_max_p = all_prev_max_p.max(p);
        }

        let trailing_divider_weight = if app_count == 0 { 0.0 } else { all_prev_max_p };
        if trailing_divider_weight > 0.0 {
            cursor_x += (metrics.divider_side_margin_dip * 2.0 + metrics.divider_width_dip)
                * trailing_divider_weight;
        }
        if self.downloads_stack.enabled {
            centers.push(cursor_x + metrics.effective_icon_dip * 0.5);
            cursor_x += metrics.effective_icon_dip + metrics.icon_gap_dip;
        }
        centers.push(cursor_x + metrics.effective_icon_dip * 0.5);
        cursor_x += metrics.effective_icon_dip;
        let pill_width = (cursor_x + metrics.pad_x_dip).min(self.window_size.0.max(0.0));

        DockSlotLayout {
            metrics,
            centers,
            pinned_divider_before_idx,
            pinned_divider_weight,
            trailing_divider_weight,
            pill_width,
        }
    }

    /// Updates the Recycle Bin visual state (inheriting `self.locale`) and refreshes the tooltip
    /// if currently hovered.
    pub fn set_recycle_bin(&mut self, mut recycle_bin: RecycleBinViewState) {
        recycle_bin.locale = self.locale;
        self.recycle_bin = recycle_bin;
        self.prewarm_tooltip_widths();
        let _ = self.refresh_live_transforms();
    }

    /// Updates the active [`UiLocale`] for the Dock, Downloads Stack, and Recycle Bin tooltips.
    pub fn set_locale(&mut self, locale: UiLocale) {
        self.locale = locale;
        self.downloads_stack.locale = locale;
        self.recycle_bin.locale = locale;
        self.prewarm_tooltip_widths();
        let _ = self.refresh_live_transforms();
    }

    /// Updates `reduce_motion` and immediately settles/suppresses spatial animations and presence
    /// transitions if enabled.
    pub fn set_reduce_motion(&mut self, reduce_motion: bool) {
        self.reduce_motion = reduce_motion;
        if reduce_motion {
            self.envelope_spring.snap(0.0);
            self.prune_leaving_slots_immediately();
            for slot in &mut self.slots {
                slot.bounce_phase = None;
                slot.presence = 1.0;
                slot.leaving = false;
                slot.drag_shift_x = 0.0;
                slot.opacity.snap(1.0);
            }
            let target_y = self.auto_hide_target_y();
            self.hide_spring_y.snap(target_y);
            self.hide_fade_spring
                .snap(if self.auto_hidden { 0.0 } else { 1.0 });
        } else {
            self.hide_fade_spring.snap(1.0);
        }
        let _ = self.refresh_live_transforms();
        self.publish_current_pill_rect();
        self.sync_animation_active();
    }

    /// Updates `reduce_transparency` (Windows Transparency Effects Off / High Contrast).
    pub fn set_reduce_transparency(&mut self, reduce_transparency: bool) {
        self.reduce_transparency = reduce_transparency;
    }

    /// Updates the active [`crate::appearance::GlassEffectStyle`] preset for the Dock.
    pub fn set_glass_effect_style(&mut self, style: crate::appearance::GlassEffectStyle) {
        self.glass_effect_style = style;
    }

    /// Updates Liquid Glass edge refraction intensity (`0..=150%`) for the Dock pill.
    pub fn set_glass_refraction_strength(&mut self, strength: u32) {
        self.glass_refraction_strength = strength.min(150);
    }

    /// Updates the 3-tier [`MotionConfig`] for the Dock.
    pub fn set_motion_config(&mut self, cfg: MotionConfig) {
        self.motion_config = cfg;
    }

    /// Highlights a live Dock slot (app or Recycle Bin) as a file drag-and-drop target without
    /// shifting the bottom running-dot baseline. Leaving tombstones and the Downloads Stack slot
    /// are strictly excluded (`DROPEFFECT_NONE`).
    pub fn set_drag_drop_hover_index(&mut self, index: Option<usize>) {
        self.drag_drop_hover_index = index.filter(|&i| self.accepts_file_drop_at_slot(i));
    }

    /// Updates `unread_count` badges across existing Dock items in place without rebuilding icons,
    /// returning `true` if any badge value changed.
    pub fn sync_unread_counts(&mut self, counts: &[u32]) -> bool {
        let mut changed = false;
        for (item, &next_count) in self.items.iter_mut().zip(counts.iter()) {
            if item.unread_count != next_count {
                item.unread_count = next_count;
                changed = true;
            }
        }
        changed
    }

    /// Stores the active physical DPI scale factor metadata (`> 0.0`). Dock geometry remains
    /// pure unrounded `f32` subpixel coordinates across all DPI scales.
    pub fn set_pixel_scale(&mut self, scale: f32) {
        if !scale.is_finite() || scale <= 0.0 {
            return;
        }
        if (self.pixel_scale - scale).abs() <= 1e-4 {
            return;
        }
        self.pixel_scale = scale;
    }

    /// Updates the cached logical window size (DIPs) and refreshes pure `f32` pill bounds immediately.
    pub fn set_window_size(&mut self, width_dip: f32, height_dip: f32) {
        if (self.window_size.0 - width_dip).abs() < 0.01
            && (self.window_size.1 - height_dip).abs() < 0.01
        {
            return;
        }
        self.window_size = (width_dip, height_dip);
        let _ = self.refresh_live_transforms();
        self.publish_current_pill_rect();
        self.sync_animation_active();
    }
}

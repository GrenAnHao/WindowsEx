use rune::Live;

use crate::dock::{
    DOCK_AUTO_HIDE_OFFSET_Y_DIP, DOCK_BOTTOM_MARGIN_DIP, dock_hide_opacity_for_progress,
};
use crate::motion::{
    REDUCE_MOTION_MAX_FADE_MS, SPRING_DOCK_MIGRATE_PRESENT, SPRING_DOCK_MIGRATE_RETRACT,
    SPRING_DOCK_WAKE_FROM_INDICATOR,
};
use crate::tokens::POPOVER_SHADOW_MARGIN_DIP;

use super::types::DockState;

impl DockState {
    /// Full vertical hide travel distance (DIPs), clearing pill height + bottom margin + full
    /// `POPOVER_SHADOW_MARGIN_DIP` (`36.0 DIP`) so zero soft-shadow bleed remains at bottom edge.
    #[inline]
    pub fn auto_hide_hidden_offset_y(&self) -> f32 {
        (self.scale_metrics().pill_height_dip
            + DOCK_BOTTOM_MARGIN_DIP
            + POPOVER_SHADOW_MARGIN_DIP)
            .max(DOCK_AUTO_HIDE_OFFSET_Y_DIP)
    }

    #[inline]
    pub(super) fn auto_hide_target_y(&self) -> f32 {
        if self.auto_hidden {
            self.auto_hide_hidden_offset_y()
        } else {
            0.0
        }
    }

    #[inline]
    pub(super) fn effective_hide_opacity(&self) -> f32 {
        if self.reduce_motion {
            self.hide_fade_spring.pos.clamp(0.0, 1.0)
        } else {
            let hidden_off = self.auto_hide_hidden_offset_y().max(1.0);
            dock_hide_opacity_for_progress(self.hide_spring_y.pos / hidden_off)
        }
    }

    pub(in crate::state) fn sync_pill_hide_opacity_handles(&mut self) -> f32 {
        let eff = self.effective_hide_opacity();
        self.current_pill_hide_opacity = eff;
        self.pill_hide_opacity.set(eff);
        self.divider_pinned_opacity
            .set(self.last_divider_pinned_weight * eff);
        self.divider_trailing_opacity
            .set(self.last_divider_trailing_weight * eff);
        eff
    }

    /// Returns the current pill & baseline running-dot opacity multiplier (`0.0..=1.0`).
    #[inline]
    pub fn pill_hide_opacity_value(&self) -> f32 {
        self.current_pill_hide_opacity
    }

    /// Enables or disables Smart Auto-Hide slide (`0.0 <-> auto_hide_hidden_offset_y()`)
    /// using asymmetric springs (`SPRING_DOCK_ENTER` on reveal, critically damped `SPRING_DOCK_EXIT`
    /// `ζ = 1.00` on hide, or `<= 80 ms` pure in-place opacity fade under `reduce_motion`).
    /// Preserves instantaneous velocity on mid-flight reversals and cancels active pointer drag on hide.
    pub fn set_auto_hidden(&mut self, hidden: bool) {
        let prev_hidden = self.auto_hidden;
        self.auto_hidden = hidden;
        self.hide_spring_override = None;
        if self.reduce_motion {
            if !hidden {
                self.hide_spring_y.snap(0.0);
                if prev_hidden && self.hide_fade_spring.pos < 0.99 {
                    self.hide_fade_spring.snap(0.0);
                    self.hide_fade_spring.retarget(1.0);
                } else {
                    self.hide_fade_spring.snap(1.0);
                }
            } else if !prev_hidden && self.hide_fade_spring.pos > 0.01 {
                self.hide_spring_y.snap(0.0);
                self.hide_fade_spring.retarget(0.0);
            } else {
                self.hide_spring_y.snap(self.auto_hide_hidden_offset_y());
                self.hide_fade_spring.snap(0.0);
            }
        } else {
            self.hide_fade_spring.snap(1.0);
            let target_y = self.auto_hide_target_y();
            self.hide_spring_y.retarget(target_y);
        }
        if hidden {
            self.cancel_drag();
            self.clear_hover_state_immediately();
        }
        let _ = self.refresh_live_transforms();
        if self.reduce_motion {
            self.publish_current_pill_rect();
        }
        self.sync_animation_active();
    }

    /// Immediately snaps Smart Auto-Hide to its settled pose (`0.0` visible or
    /// `auto_hide_hidden_offset_y()` hidden) and publishes the updated pill rect to
    /// `on_bounds_changed` without waiting for poll ticks.
    pub fn snap_auto_hidden(&mut self, hidden: bool) {
        self.auto_hidden = hidden;
        self.hide_spring_override = None;
        self.migration_fade_ms = 0;
        self.migration_opacity.snap(1.0);
        let target_y = self.auto_hide_target_y();
        self.hide_spring_y.snap(target_y);
        self.hide_fade_spring.snap(if hidden { 0.0 } else { 1.0 });
        if hidden {
            self.cancel_drag();
            self.clear_hover_state_immediately();
        }
        let _ = self.refresh_live_transforms();
        self.publish_current_pill_rect();
        self.sync_animation_active();
    }

    /// Starts the `RetractOld` slide-down phase off the previous monitor (`duration_ms = 95ms`
    /// critically damped `ζ = 1.00`, or instant `0ms` when `reduce_motion` / already hidden).
    pub fn start_migration_retract(&mut self, duration_ms: u32) {
        self.auto_hidden = true;
        self.cancel_drag();
        self.clear_hover_state_immediately();
        let target_y = self.auto_hide_target_y();
        if duration_ms == 0 || self.reduce_motion {
            self.hide_spring_override = None;
            self.hide_spring_y.snap(target_y);
            self.hide_fade_spring.snap(0.0);
            let _ = self.refresh_live_transforms();
            self.publish_current_pill_rect();
        } else {
            self.hide_fade_spring.snap(1.0);
            let spring = if duration_ms == 95 {
                SPRING_DOCK_MIGRATE_RETRACT
            } else {
                super::DOCK_MIGRATE_RETRACT_BASE_SPRING
                    .with_duration((duration_ms as f32 / 1000.0).max(0.05))
            };
            self.hide_spring_override = Some(spring);
            self.hide_spring_y.retarget(target_y);
            let _ = self.refresh_live_transforms();
        }
        self.sync_animation_active();
    }

    /// Starts the `PresentNew` reveal phase after single-HWND relocation onto a new monitor:
    /// - Under normal motion: begins tucked below the screen and springs up via `SPRING_DOCK_MIGRATE_PRESENT` (`0.21s, ζ = 0.86`).
    /// - Under `Reduce Motion`: places immediately at resting position and runs a `<= 80ms` opacity fade.
    pub fn start_migration_present(&mut self, duration_ms: u32, reduce_motion_fade_ms: u32) {
        self.cancel_drag();
        self.clear_hover_state_immediately();
        if self.reduce_motion {
            self.snap_auto_hidden(false);
            let fade_ms = reduce_motion_fade_ms.min(REDUCE_MOTION_MAX_FADE_MS);
            self.migration_fade_ms = fade_ms;
            if fade_ms > 0 {
                self.migration_opacity.snap(0.0);
                self.migration_opacity.set(1.0);
            } else {
                self.migration_opacity.snap(1.0);
            }
        } else {
            self.migration_fade_ms = 0;
            self.migration_opacity.snap(1.0);
            self.snap_auto_hidden(true);
            self.auto_hidden = false;
            self.hide_fade_spring.snap(1.0);
            let spring = if duration_ms == 210 {
                SPRING_DOCK_MIGRATE_PRESENT
            } else {
                super::DOCK_MIGRATE_PRESENT_BASE_SPRING
                    .with_duration((duration_ms as f32 / 1000.0).max(0.08))
            };
            self.hide_spring_override = Some(spring);
            self.hide_spring_y.retarget(0.0);
        }
        let _ = self.refresh_live_transforms();
        self.sync_animation_active();
    }

    /// Returns the live animated Dock pill rectangle handle (`[x, y, width, height]` in DIPs)
    /// stepped frame-by-frame by [`dock_poll`](super::super::dock_poll).
    pub fn pill_rect_live(&self) -> &Live<[f32; 4]> {
        &self.pill_rect
    }

    /// Returns whether Smart Auto-Hide is currently hiding the Dock.
    pub fn is_auto_hidden(&self) -> bool {
        self.auto_hidden
    }

    /// Returns normalized Dock retraction progress in `[0.0, 1.0]` (`0.0` expanded, `1.0` hidden).
    #[inline]
    pub fn hide_progress(&self) -> f32 {
        if self.reduce_motion {
            (1.0 - self.hide_fade_spring.pos).clamp(0.0, 1.0)
        } else {
            let max_off = self.auto_hide_hidden_offset_y().max(1.0);
            (self.hide_spring_y.pos / max_off).clamp(0.0, 1.0)
        }
    }

    /// Reveals the Dock smoothly from the bottom Home Indicator center using
    /// [`SPRING_DOCK_WAKE_FROM_INDICATOR`] (`response = 0.22s, ζ = 0.94`), or a `<= 80 ms` pure
    /// opacity fade when `reduce_motion` is active.
    pub fn wake_from_home_indicator(&mut self) {
        let prev_hidden = self.auto_hidden;
        self.auto_hidden = false;
        self.cancel_drag();
        self.clear_hover_state_immediately();
        self.migration_fade_ms = 0;
        self.migration_opacity.snap(1.0);
        if self.reduce_motion {
            self.hide_spring_override = None;
            self.hide_spring_y.snap(0.0);
            if prev_hidden && self.hide_fade_spring.pos < 0.99 {
                self.hide_fade_spring.snap(0.0);
                self.hide_fade_spring.retarget(1.0);
            } else {
                self.hide_fade_spring.snap(1.0);
            }
        } else {
            self.hide_fade_spring.snap(1.0);
            self.hide_spring_override = Some(SPRING_DOCK_WAKE_FROM_INDICATOR);
            self.hide_spring_y.retarget(0.0);
        }
        let _ = self.refresh_live_transforms();
        if self.reduce_motion {
            self.publish_current_pill_rect();
        }
        self.sync_animation_active();
    }

    /// Returns the current animated vertical slide offset in DIPs (`0.0` visible ..
    /// `DOCK_AUTO_HIDE_OFFSET_Y_DIP` hidden).
    pub fn auto_hide_offset_y(&self) -> f32 {
        self.hide_spring_y.pos
    }
}

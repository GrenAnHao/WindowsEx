use macos_kit::overlay_host::{
    NOTIFICATION_DEFAULT_LIFETIME_SECS, OverlayInstanceId, SYSTEM_HUD_DEFAULT_LIFETIME_SECS,
    SaveDialogPopupKind, notify_overlay_opened,
};
use macos_kit::overlays::{MINI_HUD_SUBTITLE_HEIGHT_DIP, MINI_HUD_WIDTH_DIP};
use macos_kit::tokens::{NOTIFICATION_H_DIP, NOTIFICATION_W_DIP};

use super::model::StudioState;
use super::types::{
    OverlayKind, STUDIO_TOPBAR_HEIGHT_DIP, StudioHudPayload, StudioNotificationPayload,
};

impl StudioState {
    /// Monotonic scaled clock in milliseconds for tooltip warmup & dwell timers.
    #[inline]
    pub fn clock_ms(&self) -> u64 {
        (self.scaled_clock_secs.max(0.0) * 1000.0).round() as u64
    }

    /// Triggers a live top-right Notification Banner exclusively in Channel A
    /// (`NotificationLane`). Never evicts or mutates Channel B (`SystemHudSlot`).
    pub fn trigger_notification(&mut self) -> OverlayInstanceId {
        let payload = StudioNotificationPayload {
            title_en: "Export Complete",
            title_zh: "导出已完成",
            body_en: "Tahoe-27.tokens.json was saved to Documents.",
            body_zh: "Tahoe-27.tokens.json 已存储至文稿。",
            timestamp_en: "now",
            timestamp_zh: "刚刚",
            stacked: self.overlay_notif_stacked,
            thumbnail: self.overlay_notif_thumbnail,
        };
        let est_h = NOTIFICATION_H_DIP + if payload.stacked { 8.0 } else { 0.0 };
        let id = self.notification_lane.push(
            payload,
            self.window_width,
            self.window_height,
            STUDIO_TOPBAR_HEIGHT_DIP,
            NOTIFICATION_W_DIP,
            est_h,
            Some(NOTIFICATION_DEFAULT_LIFETIME_SECS),
            self.theme.reduce_motion,
        );
        notify_overlay_opened();
        id
    }

    /// Dismisses a single live notification by its unique [`OverlayInstanceId`] strictly at its
    /// own frozen top-right rect.
    pub fn dismiss_notification(&mut self, id: OverlayInstanceId) -> bool {
        self.notification_lane.dismiss(id, self.theme.reduce_motion)
    }

    /// Updates measured height for an active (non-dismissing) notification banner.
    pub fn on_notification_layout(&mut self, id: OverlayInstanceId, measured_h: f32) -> bool {
        self.notification_lane.update_measured_height(
            id,
            measured_h,
            self.window_width,
            self.window_height,
            STUDIO_TOPBAR_HEIGHT_DIP,
        )
    }

    /// Triggers a live bottom-center MiniHud exclusively in Channel B (`SystemHudSlot`).
    /// Replaces only same-kind HUD instances and NEVER touches or evicts `notification_lane`.
    pub fn trigger_system_hud(&mut self) -> OverlayInstanceId {
        let payload = StudioHudPayload {
            brightness: self.overlay_hud_brightness,
            level: self.overlay_hud_level,
            muted: self.overlay_hud_muted,
        };
        let id = self.system_hud_slot.show(
            payload,
            self.window_width,
            self.window_height,
            STUDIO_TOPBAR_HEIGHT_DIP,
            MINI_HUD_WIDTH_DIP,
            MINI_HUD_SUBTITLE_HEIGHT_DIP,
            Some(SYSTEM_HUD_DEFAULT_LIFETIME_SECS),
            self.theme.reduce_motion,
        );
        notify_overlay_opened();
        id
    }

    /// Dismisses the active bottom-center MiniHud strictly at its frozen bottom-center rect.
    pub fn dismiss_system_hud(&mut self) -> bool {
        self.system_hud_slot.dismiss(self.theme.reduce_motion)
    }

    /// Updates measured dimensions for an active (non-dismissing) system HUD.
    pub fn on_system_hud_layout(
        &mut self,
        id: OverlayInstanceId,
        measured_w: f32,
        measured_h: f32,
    ) -> bool {
        self.system_hud_slot.update_measured_size(
            id,
            measured_w,
            measured_h,
            self.window_width,
            self.window_height,
            STUDIO_TOPBAR_HEIGHT_DIP,
        )
    }

    /// Records a real layout bounding box for trigger/menu/popover anchoring.
    pub fn record_anchor(&mut self, key: &str, rect: [f32; 4]) {
        self.anchors.record(key, rect);
    }

    /// Returns whether the live `MacTooltip` is currently visible (either via `650ms` hover
    /// warmup OR immediate click demonstration).
    #[inline]
    pub fn is_tooltip_visible(&self) -> bool {
        self.tooltip_demo_open
            || self.active_overlay == OverlayKind::Tooltip
            || self.tooltip_pool.visible_target() == Some("ov-trig-tooltip")
    }

    /// Total count of currently mounted floating overlays across both Z planes and isolated
    /// transient channels (`NotificationLane` + `SystemHudSlot`).
    pub fn active_overlay_count(&self) -> usize {
        let mut count = usize::from(self.active_overlay != OverlayKind::None);
        if self.active_overlay != OverlayKind::Tooltip && self.is_tooltip_visible() {
            count += 1;
        }
        if self.modal_save_dialog.open_popup.is_some() {
            count += 1;
        }
        if self.inline_save_dialog.open_popup.is_some() {
            count += 1;
        }
        if self.active_overlay == OverlayKind::Menu && self.popup_menu.open_submenu_id.is_some() {
            count += 1;
        }
        if self.inline_menu.open_submenu_id.is_some() {
            count += 1;
        }
        count += self.notification_lane.active_count();
        count += usize::from(self.system_hud_slot.has_active());
        count
    }

    /// Returns `true` when any transient overlay, popup menu, submenu, tooltip, notification, HUD,
    /// or dropdown is open.
    pub fn has_open_transient_overlay(&self) -> bool {
        self.lab_backdrop_menu_open
            || self.combo_open
            || self.popup_open
            || self.popup_chevron_open
            || self.pulldown_open
            || self.well_open
            || self.modal_save_dialog.open_popup.is_some()
            || self.inline_save_dialog.open_popup.is_some()
            || self.popup_menu.open_submenu_id.is_some()
            || self.inline_menu.open_submenu_id.is_some()
            || self.tooltip_demo_open
            || self.active_overlay != OverlayKind::None
            || self.notification_lane.has_active()
            || self.system_hud_slot.has_active()
    }

    /// Layer-by-layer `Escape` dismissal: closes the topmost transient popup/submenu first, then
    /// active tooltip/overlay/modal, and finally blurs focused inputs/lists.
    pub fn dismiss_topmost_overlay(&mut self) -> bool {
        if self.lab_backdrop_menu_open {
            self.lab_backdrop_menu_open = false;
            return true;
        }
        if self.combo_open
            || self.popup_open
            || self.popup_chevron_open
            || self.pulldown_open
            || self.well_open
        {
            self.combo_open = false;
            self.popup_open = false;
            self.popup_chevron_open = false;
            self.pulldown_open = false;
            self.well_open = false;
            return true;
        }
        if self.modal_save_dialog.close_popup() || self.inline_save_dialog.close_popup() {
            return true;
        }
        if self.popup_menu.open_submenu_id.take().is_some() {
            self.popup_menu.safe_triangle = None;
            return true;
        }
        if self.inline_menu.open_submenu_id.take().is_some() {
            self.inline_menu.safe_triangle = None;
            return true;
        }
        if self.tooltip_demo_open {
            self.tooltip_demo_open = false;
            if self.active_overlay == OverlayKind::Tooltip {
                self.active_overlay = OverlayKind::None;
            }
            return true;
        }
        if self.active_overlay != OverlayKind::None {
            if self.active_overlay == OverlayKind::Sheet {
                self.overlay_sheet_motion
                    .set_open(false, self.theme.reduce_motion);
            }
            if self.active_overlay == OverlayKind::Menu {
                self.popup_menu.reset_transient();
            }
            self.active_overlay = OverlayKind::None;
            return true;
        }
        if self.system_hud_slot.dismiss(self.theme.reduce_motion)
            || self
                .notification_lane
                .dismiss_latest(self.theme.reduce_motion)
        {
            return true;
        }
        if self.focus.blur() {
            self.sync_all_focus();
            self.caret_was_solid = true;
            return true;
        }
        false
    }

    /// Opens or closes a `SaveDialog`'s `Pop-Up Button` menu while closing the sibling dialog's
    /// popup so only one dropdown menu floats in `TopmostFloatingLayer` at a time.
    pub fn toggle_save_dialog_popup(&mut self, is_modal: bool, kind: SaveDialogPopupKind) {
        if is_modal {
            self.inline_save_dialog.close_popup();
            self.modal_save_dialog.toggle_popup(kind);
        } else {
            self.modal_save_dialog.close_popup();
            self.inline_save_dialog.toggle_popup(kind);
        }
    }
}

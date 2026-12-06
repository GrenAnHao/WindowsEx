use std::fmt;

use macos_kit::overlay_host::{
    AnchorRect, OVERLAY_PANEL_ENTER_ALPHA, OverlayAnchorMode, OverlayInstanceId,
    OverlayLifecyclePhase,
};
use rune::Pixels;

use crate::motion::AnalyticSpring1D;
use crate::state::load_straight_rgba;
use crate::tokens::{
    TOAST_BANNER_CLOSE_BUTTON_OFFSET_DIP, TOAST_BANNER_CLOSE_BUTTON_SIZE_DIP,
    TOAST_BANNER_MIN_HEIGHT_DIP, TOAST_BANNER_SLIDE_X_DIP, TOAST_BANNER_WIDTH_DIP,
};

use super::model::ToastBannerItem;

/// Live animated slot inside [`super::ToastBannerState`] carrying its own [`OverlayInstanceId`],
/// `macos_kit::overlay_host::OverlayAnchorMode::TopRightNotification` geometry, vertical reflow
/// spring, and enter/exit spring.
#[derive(Clone)]
pub struct ToastBannerSlot {
    pub instance_id: OverlayInstanceId,
    pub item: ToastBannerItem,
    pub anchor_mode: OverlayAnchorMode,
    pub phase: OverlayLifecyclePhase,
    /// Target top-right card rect in content-local DIPs (`x = 0`, `y = stack_offset_y`,
    /// `w = 344`, `h = effective_height`).
    pub target_rect: AnchorRect,
    /// Smooth vertical reflow spring (`SPRING_TOAST_REFLOW`, snaps under `reduce_motion`).
    pub y_spring: AnalyticSpring1D,
    /// Enter (`0 -> 1`) / Dismiss (`1 -> 0`) progress spring preserving velocity on interruption.
    pub enter_exit_spring: AnalyticSpring1D,
    pub estimated_height_dip: f32,
    pub measured_height_dip: Option<f32>,
    pub(super) icon_pixels: Option<Pixels>,
}

impl fmt::Debug for ToastBannerSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ToastBannerSlot")
            .field("instance_id", &self.instance_id)
            .field("item", &self.item)
            .field("anchor_mode", &self.anchor_mode)
            .field("phase", &self.phase)
            .field("target_rect", &self.target_rect)
            .field("y_spring", &self.y_spring)
            .field("enter_exit_spring", &self.enter_exit_spring)
            .field("estimated_height_dip", &self.estimated_height_dip)
            .field("measured_height_dip", &self.measured_height_dip)
            .field("has_icon_pixels", &self.icon_pixels.is_some())
            .finish()
    }
}

impl ToastBannerSlot {
    #[inline]
    pub fn is_active(&self) -> bool {
        self.phase != OverlayLifecyclePhase::Dismissing
    }

    #[inline]
    pub fn is_dismissing(&self) -> bool {
        self.phase == OverlayLifecyclePhase::Dismissing
    }

    #[inline]
    pub fn effective_height_dip(&self) -> f32 {
        self.measured_height_dip
            .unwrap_or(self.estimated_height_dip)
            .max(TOAST_BANNER_MIN_HEIGHT_DIP)
    }

    /// Current visual opacity:
    /// - Under normal motion: Frame-0 locked `1.0` (`OVERLAY_PANEL_ENTER_ALPHA`) during
    ///   `Entering`/`Active` (zero glass bleed-through), smoothly fading `1.0 -> 0.0` on dismiss.
    /// - Under `Reduce Motion`: pure `<= 80 ms` opacity fade on BOTH entrance (`0 -> 1`) and
    ///   dismissal (`1 -> 0`) with zero spatial slide or bounce.
    #[inline]
    pub fn visual_opacity(&self, reduce_motion: bool) -> f32 {
        if reduce_motion {
            match self.phase {
                OverlayLifecyclePhase::Active => 1.0,
                OverlayLifecyclePhase::Entering | OverlayLifecyclePhase::Dismissing => {
                    self.enter_exit_spring.pos.clamp(0.0, 1.0)
                }
            }
        } else {
            match self.phase {
                OverlayLifecyclePhase::Entering | OverlayLifecyclePhase::Active => {
                    OVERLAY_PANEL_ENTER_ALPHA
                }
                OverlayLifecyclePhase::Dismissing => self.enter_exit_spring.pos.clamp(0.0, 1.0),
            }
        }
    }

    /// Horizontal slide displacement along the top-right X axis (`+24 -> 0 DIP` on enter,
    /// `0 -> +24 DIP` on dismiss; strictly `0.0` under `reduce_motion`).
    #[inline]
    pub fn visual_slide_offset_x(&self, reduce_motion: bool) -> f32 {
        if reduce_motion {
            return 0.0;
        }
        let progress = self.enter_exit_spring.pos.clamp(0.0, 1.0);
        (1.0 - progress) * TOAST_BANNER_SLIDE_X_DIP
    }

    /// Current live card rectangle `[x, y, w, h]` in expanded window-local client DIPs (including
    /// `shadow_margin_dip` and active spring transforms).
    #[inline]
    pub fn visual_card_rect_in_window(
        &self,
        shadow_margin_dip: f32,
        reduce_motion: bool,
    ) -> [f32; 4] {
        let margin = shadow_margin_dip.max(0.0);
        let x = margin + self.visual_slide_offset_x(reduce_motion);
        let y = margin + self.y_spring.pos.max(0.0);
        [x, y, TOAST_BANNER_WIDTH_DIP, self.effective_height_dip()]
    }

    /// Interactive `WM_NCHITTEST` `HTCLIENT` rectangles in window-local client DIPs for this slot.
    /// Returns the card body rectangle plus (when the top-left close pill is visible or hovered)
    /// the overhanging `20×20 DIP` close-button hitbox so clicks on the `×` pill never pass through.
    pub fn interactive_hit_rects_in_window(
        &self,
        shadow_margin_dip: f32,
        reduce_motion: bool,
    ) -> Vec<[f32; 4]> {
        if !self.is_active() {
            return Vec::new();
        }
        let card = self.visual_card_rect_in_window(shadow_margin_dip, reduce_motion);
        let mut rects = Vec::with_capacity(2);
        rects.push(card);
        if self.item.hovered || self.item.force_close_visible {
            rects.push([
                (card[0] + TOAST_BANNER_CLOSE_BUTTON_OFFSET_DIP).max(0.0),
                (card[1] + TOAST_BANNER_CLOSE_BUTTON_OFFSET_DIP).max(0.0),
                TOAST_BANNER_CLOSE_BUTTON_SIZE_DIP,
                TOAST_BANNER_CLOSE_BUTTON_SIZE_DIP,
            ]);
        }
        rects
    }

    pub(super) fn upload_icon_from_item(&mut self) {
        self.icon_pixels = self.item.icon_rgba.as_ref().and_then(|img| {
            if !img.is_valid() {
                return None;
            }
            let px = Pixels::new();
            if load_straight_rgba(&px, img.width, img.height, img.rgba.clone()) {
                Some(px)
            } else {
                None
            }
        });
    }

    pub(super) fn begin_dismiss(&mut self, reduce_motion: bool) {
        if self.phase == OverlayLifecyclePhase::Dismissing {
            return;
        }
        self.phase = OverlayLifecyclePhase::Dismissing;
        self.item.remaining_secs = None;
        self.item.hovered = false;
        self.item.countdown_paused = false;
        // Freeze Y position during dismiss (matching `NotificationLane` frozen_rect contract).
        self.y_spring.snap_to(self.y_spring.pos);
        if reduce_motion && self.enter_exit_spring.pos <= 0.01 {
            self.enter_exit_spring.snap_to(0.0);
        } else {
            // Preserves instantaneous spring velocity on mid-flight interruption!
            self.enter_exit_spring.retarget(0.0);
        }
    }
}

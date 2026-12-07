//! Transient overlay lanes (notifications + system HUD) for Window-Level Plane B.

use macos_kit::icons::MacIcon;
use macos_kit::overlay_host::DualPlaneOverlayHost;
use macos_kit::overlays::{MacMiniHud, MacNotificationBanner, NotificationPresentation};
use macos_kit::tokens::colors::MacAccent;

use crate::state::StudioState;

/// Populates the two physically isolated transient overlay channels inside Window-Level Plane B
/// (`TopmostFloatingLayer`):
/// - **Channel A (`NotificationLane`)**: top-right independent stack (`x = window_w - w - 16`,
///   `y = titlebar_h + 12 + stack_y`), per-instance `OverlayInstanceId` + immutable `frozen_rect`.
/// - **Channel B (`SystemHudSlot`)**: bottom-center independent slot (`x = (window_w - w) * 0.5`,
///   `y = window_h - h - 56`), replacing only same-kind HUDs without ever touching notifications.
pub fn push_transient_lanes(state: &StudioState, host: &mut DualPlaneOverlayHost) {
    let theme = &state.theme;

    for inst in state.notification_lane.instances() {
        let id = inst.id;
        let banner_key = id.scoped_key("ov-live-notification");
        let pres = if inst.payload.stacked {
            NotificationPresentation::Stack { count: 3 }
        } else {
            NotificationPresentation::Single
        };
        let mut banner = MacNotificationBanner::new(
            theme.tr(inst.payload.title_en, inst.payload.title_zh),
            theme.tr(inst.payload.body_en, inst.payload.body_zh),
        )
        .key(banner_key.clone())
        .key_prefix(banner_key)
        .animated(false)
        .timestamp(theme.tr(inst.payload.timestamp_en, inst.payload.timestamp_zh))
        .app_icon(&MacIcon::SPARKLES, theme.accent)
        .presentation(pres)
        .close_visible(false)
        .on_close(move |s: &mut StudioState| {
            s.dismiss_notification(id);
        });
        if inst.payload.thumbnail {
            banner = banner.attachment_thumbnail(&MacIcon::SUN, MacAccent::Orange);
        }
        let banner_el = banner.build(theme).on_layout_tx(move |s: &mut StudioState, rect, tx| {
            if !s.on_notification_layout(id, rect[3]) {
                tx.live_only();
            }
        });
        host.push_notification(inst.mount_positioned(banner_el, theme.reduce_motion));
    }

    for inst in state.system_hud_slot.iter_render_order() {
        let id = inst.id;
        let hud_key = id.scoped_key("ov-live-minihud");
        let hud_el = if inst.payload.brightness {
            MacMiniHud::brightness(inst.payload.level).subtitle(theme.tr(
                "Built-in Retina Display",
                "内建视网膜显示器",
            ))
        } else {
            MacMiniHud::volume(inst.payload.level, inst.payload.muted).subtitle(
                theme.tr("MacBook Pro Speakers", "MacBook Pro 扬声器"),
            )
        }
        .key(hud_key.clone())
        .key_prefix(hud_key)
        .animated(false)
        .build(theme)
        .on_layout_tx(move |s: &mut StudioState, rect, tx| {
            if !s.on_system_hud_layout(id, rect[2], rect[3]) {
                tx.live_only();
            }
        });
        host.push_system_hud(inst.mount_positioned(hud_el, theme.reduce_motion));
    }
}

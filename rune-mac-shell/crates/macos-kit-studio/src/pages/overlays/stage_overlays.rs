//! Anchored & floating stage overlays pushed into Window-Level Plane B (`TopmostFloatingLayer`).

use macos_kit::controls::MacSwitch;
use macos_kit::overlays::{MacPopover, MacTooltip, PopoverArrowAlignment, PopoverEdge};
use macos_kit::tokens::typography::{MacTextRole, MacTypography};
use macos_kit::ControlSize;
use rune::{Align, El, Key, KeyEvent, Side, col, row, text};

use crate::state::{OverlayKind, StudioState};

use super::menu::build_menu_for_instance;

/// Pushes anchored & floating overlays (`Menu`, `Popover`, `Tooltip`, `Notification`, `MiniHud`)
/// into Window-Level Plane B `TopmostFloatingLayer`.
pub fn push_stage_overlays(state: &StudioState, overlay_layer: &mut Vec<El>) {
    let theme = &state.theme;
    let palette = theme.palette();

    match state.active_overlay {
        OverlayKind::Menu => {
            let menu_el = build_menu_for_instance(state, true)
                .no_shadow_margin()
                .animated(true)
                .build(theme)
                .anchored_fit("ov-trig-menu", Side::Bottom, Align::Start, 6.0)
                .on_key_preview(|s: &mut StudioState, ev: &KeyEvent, _| {
                    if ev.key == Key::Escape && s.popup_menu.open_submenu_id.take().is_some() {
                        s.popup_menu.safe_triangle = None;
                        true
                    } else {
                        false
                    }
                })
                .modal(true, |s: &mut StudioState| {
                    s.popup_menu.reset_transient();
                    s.active_overlay = OverlayKind::None;
                });
            overlay_layer.push(menu_el);
        }
        OverlayKind::Popover => {
            // Arrow tip points straight up at `ov-trig-popover` bottom-center (`sideOffset = 6pt`),
            // with natural macOS quick settings (zero full-width blue close button!) and outside-
            // click / Escape spring dismiss.
            let pop = MacPopover::new()
                .key("ov-live-popover")
                .title(theme.tr("Display & Appearance", "显示与外观"))
                .edge(PopoverEdge::Top)
                .arrow_alignment(PopoverArrowAlignment::Center)
                .show_arrow(true)
                .no_shadow_margin()
                .width(268.0)
                .anchor("ov-trig-popover", Align::Center, 2.0)
                .child(
                    text(theme.tr(
                        "Quickly adjust display tone and adaptive luminance for this workspace.",
                        "快速调节当前工作区的显示色温与自适应亮度。",
                    ))
                    .font(MacTypography::style(MacTextRole::Footnote, false))
                    .color(palette.label_secondary)
                    .wrap(),
                )
                .child(
                    col()
                        .w_full()
                        .gap(8.0)
                        .pt(2.0)
                        .child(
                            row()
                                .w_full()
                                .justify_between()
                                .center_y()
                                .child(
                                    text(theme.tr("True Tone", "原彩显示"))
                                        .font(MacTypography::style(MacTextRole::Subheadline, false))
                                        .color(palette.label_primary),
                                )
                                .child(
                                    MacSwitch::new(state.overlay_popover_true_tone)
                                        .key("ov-pop-true-tone")
                                        .size(ControlSize::Small)
                                        .label(theme.tr("True Tone", "原彩显示"))
                                        .hide_label()
                                        .on_toggle(|s: &mut StudioState| {
                                            s.overlay_popover_true_tone =
                                                !s.overlay_popover_true_tone;
                                        })
                                        .build(theme),
                                ),
                        )
                        .child(
                            row()
                                .w_full()
                                .justify_between()
                                .center_y()
                                .child(
                                    text(theme.tr("Auto-Brightness", "自动调节亮度"))
                                        .font(MacTypography::style(MacTextRole::Subheadline, false))
                                        .color(palette.label_primary),
                                )
                                .child(
                                    MacSwitch::new(state.overlay_popover_auto_bright)
                                        .key("ov-pop-auto-bright")
                                        .size(ControlSize::Small)
                                        .label(theme.tr("Auto-Brightness", "自动调节亮度"))
                                        .hide_label()
                                        .on_toggle(|s: &mut StudioState| {
                                            s.overlay_popover_auto_bright =
                                                !s.overlay_popover_auto_bright;
                                        })
                                        .build(theme),
                                ),
                        ),
                )
                .build(theme)
                .modal(true, |s: &mut StudioState| {
                    s.active_overlay = OverlayKind::None;
                });
            overlay_layer.push(pop);
        }
        OverlayKind::None
        | OverlayKind::Tooltip
        | OverlayKind::Alert
        | OverlayKind::SaveDialog
        | OverlayKind::Sheet
        | OverlayKind::Notification
        | OverlayKind::MiniHud => {}
    }

    // Live MacTooltip renders in TopmostFloatingLayer whenever triggered via `650ms` hover OR
    // immediate click demo on `ov-trig-tooltip`.
    if state.is_tooltip_visible() {
        let tip = MacTooltip::new(theme.tr("Quick Preview", "快速预览"))
            .key("ov-live-tooltip")
            .shortcut("⌘I")
            .corner_radius(6.0)
            .anchor("ov-trig-tooltip", Side::Top, Align::Center, 8.0)
            .build(theme);
        overlay_layer.push(tip);
    }
}

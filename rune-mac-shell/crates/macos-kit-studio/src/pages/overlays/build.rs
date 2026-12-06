//! Assembles the Overlays & Dialogs workbench page from its section cards.

use macos_kit::controls::{ButtonRole, MacButton, MacSegmentedControl, MacSwitch};
use macos_kit::icons::MacIcon;
use macos_kit::overlay_host::notify_overlay_opened;
use macos_kit::overlays::{
    AlertAction, AlertLayout, MacAlert, MacMiniHud, MacNotificationBanner, MacPopover,
    NotificationPresentation, PopoverArrowAlignment, PopoverEdge, SaveDialogSize, SheetMotionState,
};
use macos_kit::tokens::colors::MacAccent;
use macos_kit::tokens::typography::{MacTextRole, MacTypography};
use macos_kit::{ControlSize, ControlState, MacLanguage};
use rune::{El, col, row, text};

use crate::stage::{
    inner_bento_panel_with_header, page_header, stage_card, stage_card_with_header_actions,
    stage_heading_colors,
};
use crate::state::{OverlayKind, StudioPageId, StudioState};

use super::menu::build_menu_for_instance;
use super::save_dialog::build_interactive_save_dialog;

/// Renders the Overlays & Dialogs workbench page and emits any open inline `Pop-Up Button` menus
/// straight into Window-Level Plane B (`topmost_layer`).
pub fn build(state: &StudioState, topmost_layer: &mut Vec<El>) -> El {
    let theme = &state.theme;
    let (_, sub_c, _) = stage_heading_colors(state.backdrop, theme);

    // Quiet, unobtrusive status telemetry (replaces loud pill badges).
    let active_cnt = state.active_overlay_count();
    let quiet_status = text(format!(
        "{}: {}",
        theme.tr("Active Overlays", "活跃浮层"),
        active_cnt
    ))
    .key("ov-active-count-label")
    .font(MacTypography::single_line(MacTextRole::Caption1, false))
    .color(sub_c);

    let header = page_header(StudioPageId::Overlays, theme, state.backdrop, Some(quiet_status));

    col()
        .key("page-overlays-root")
        .w_full()
        .gap(16.0)
        .child(header)
        .child(triggers_card(state))
        .child(gallery_card(state))
        .child(save_dialog_card(state, topmost_layer))
        .child(popover_matrix_card(state))
}

/// Resets any sibling transient popups so only one live overlay is active at a time.
fn clear_sibling_popups(s: &mut StudioState) {
    s.popup_menu.reset_transient();
    s.modal_save_dialog.close_popup();
    s.inline_save_dialog.close_popup();
    s.tooltip_demo_open = false;
}

/// Wraps a trigger control so its layout rect is recorded as an overlay anchor.
fn anchor_trigger(key: &'static str, btn: El) -> El {
    btn.on_layout(move |s: &mut StudioState, rect| {
        s.record_anchor(key, rect);
    })
}

/// Builds a toggleable trigger button for overlays backed directly by [`OverlayKind`].
fn overlay_kind_trigger(
    state: &StudioState,
    key: &'static str,
    label: &'static str,
    kind: OverlayKind,
) -> El {
    let theme = &state.theme;
    anchor_trigger(
        key,
        MacButton::new(label)
            .key(key)
            .role(if state.active_overlay == kind {
                ButtonRole::Prominent
            } else {
                ButtonRole::Glass
            })
            .on_press(move |s: &mut StudioState| {
                clear_sibling_popups(s);
                if s.active_overlay == kind {
                    s.active_overlay = OverlayKind::None;
                } else {
                    s.active_overlay = kind;
                    notify_overlay_opened();
                }
            })
            .build(theme),
    )
}

fn save_dialog_trigger(state: &StudioState) -> El {
    let theme = &state.theme;
    anchor_trigger(
        "ov-trig-save",
        MacButton::new("MacSaveDialog")
            .key("ov-trig-save")
            .role(if state.active_overlay == OverlayKind::SaveDialog {
                ButtonRole::Prominent
            } else {
                ButtonRole::Glass
            })
            .on_press(move |s: &mut StudioState| {
                clear_sibling_popups(s);
                s.active_overlay = OverlayKind::SaveDialog;
                let fn_id = s.modal_save_dialog.filename_id().as_str().to_owned();
                s.set_widget_focus(Some(&fn_id));
                notify_overlay_opened();
            })
            .build(theme),
    )
}

fn sheet_trigger(state: &StudioState) -> El {
    let theme = &state.theme;
    anchor_trigger(
        "ov-trig-sheet",
        MacButton::new("MacSheet")
            .key("ov-trig-sheet")
            .role(if state.active_overlay == OverlayKind::Sheet {
                ButtonRole::Prominent
            } else {
                ButtonRole::Glass
            })
            .on_press(move |s: &mut StudioState| {
                clear_sibling_popups(s);
                if s.active_overlay == OverlayKind::Sheet {
                    s.overlay_sheet_motion
                        .set_open(false, s.theme.reduce_motion);
                    s.active_overlay = OverlayKind::None;
                } else {
                    s.overlay_sheet_motion = SheetMotionState::new(true, 12.0);
                    s.overlay_sheet_motion.set_open(true, s.theme.reduce_motion);
                    s.active_overlay = OverlayKind::Sheet;
                    notify_overlay_opened();
                }
            })
            .build(theme),
    )
}

fn tooltip_trigger(state: &StudioState) -> El {
    let theme = &state.theme;
    anchor_trigger(
        "ov-trig-tooltip",
        MacButton::new("MacTooltip")
            .key("ov-trig-tooltip")
            .role(if state.is_tooltip_visible() {
                ButtonRole::Prominent
            } else {
                ButtonRole::Glass
            })
            .on_press(|s: &mut StudioState| {
                s.tooltip_demo_open = !s.tooltip_demo_open;
                if s.tooltip_demo_open {
                    s.active_overlay = OverlayKind::Tooltip;
                    notify_overlay_opened();
                } else if s.active_overlay == OverlayKind::Tooltip {
                    s.active_overlay = OverlayKind::None;
                }
            })
            .build(theme)
            .on_hover_change(|s: &mut StudioState, hovered, _tx| {
                s.tooltip_hovered = hovered;
                let now_ms = s.clock_ms();
                if hovered {
                    let _ = s.tooltip_pool.enter_target("ov-trig-tooltip", now_ms);
                } else {
                    s.tooltip_pool.leave_target(now_ms);
                }
            }),
    )
}

fn transient_triggers(state: &StudioState) -> (El, El, El) {
    let theme = &state.theme;
    let active_cnt = state.active_overlay_count();
    let notif = anchor_trigger(
        "ov-trig-notif",
        MacButton::new("Notification")
            .key("ov-trig-notif")
            .role(if state.notification_lane.has_active() {
                ButtonRole::Prominent
            } else {
                ButtonRole::Glass
            })
            .on_press(move |s: &mut StudioState| {
                clear_sibling_popups(s);
                s.trigger_notification();
            })
            .build(theme),
    );
    let hud = anchor_trigger(
        "ov-trig-hud",
        MacButton::new("MiniHud")
            .key("ov-trig-hud")
            .role(if state.system_hud_slot.has_active() {
                ButtonRole::Prominent
            } else {
                ButtonRole::Glass
            })
            .on_press(move |s: &mut StudioState| {
                clear_sibling_popups(s);
                s.trigger_system_hud();
            })
            .build(theme),
    );
    let clear = MacButton::new(theme.tr("Clear", "清除"))
        .key("ov-trig-clear")
        .role(ButtonRole::Default)
        .state(if active_cnt == 0 {
            ControlState::Disabled
        } else {
            ControlState::Rest
        })
        .on_press(|s: &mut StudioState| {
            s.active_overlay = OverlayKind::None;
            s.tooltip_demo_open = false;
            s.popup_menu.reset_transient();
            s.modal_save_dialog.close_popup();
            s.inline_save_dialog.close_popup();
            s.notification_lane
                .dismiss_all_active(s.theme.reduce_motion);
            s.dismiss_system_hud();
        })
        .build(theme);
    (notif, hud, clear)
}

/// Section 1: the clean top trigger strip of live overlay launchers.
fn triggers_card(state: &StudioState) -> El {
    let theme = &state.theme;
    let (notif_btn, hud_btn, clear_btn) = transient_triggers(state);

    let trigger_row = row()
        .gaps(8.0, 8.0)
        .flex_wrap()
        .items_center()
        .child(overlay_kind_trigger(state, "ov-trig-menu", "MacMenu", OverlayKind::Menu))
        .child(overlay_kind_trigger(
            state,
            "ov-trig-popover",
            "MacPopover",
            OverlayKind::Popover,
        ))
        .child(overlay_kind_trigger(
            state,
            "ov-trig-alert",
            "MacAlert",
            OverlayKind::Alert,
        ))
        .child(save_dialog_trigger(state))
        .child(sheet_trigger(state))
        .child(tooltip_trigger(state))
        .child(notif_btn)
        .child(hud_btn)
        .child(clear_btn);

    stage_card(
        theme.tr("Live Overlay Triggers", "一键现场浮层演示"),
        Some(theme.tr(
            "Launch real macOS overlays in their native Z plane. Hover MacTooltip for 650ms or click directly; press Esc to dismiss layer by layer.",
            "在真实窗口层级中触发各项浮层：悬停 MacTooltip 650ms 或点击即时预览，按 Esc 逐层关闭。",
        )),
        theme,
        trigger_row,
    )
}

/// Section 2: the live specimen gallery (menu, popover, alert, notification, HUD).
fn gallery_card(state: &StudioState) -> El {
    let theme = &state.theme;

    let gallery_row_a = row()
        .w_full()
        .gaps(16.0, 14.0)
        .flex_wrap()
        .items_start()
        .child(menu_specimen(state))
        .child(popover_specimen(state))
        .child(alert_specimen(state));

    let gallery_row_b = row()
        .w_full()
        .gaps(16.0, 14.0)
        .flex_wrap()
        .items_start()
        .child(notif_specimen(state))
        .child(hud_specimen(state));

    stage_card(
        theme.tr("Interactive Overlay Specimens", "交互式浮层与弹窗原位标本"),
        Some(theme.tr(
            "Every specimen maintains isolated state and live native interaction without affecting window-level popups.",
            "所有原位标本均独立维护状态并支持完整交互，与顶层弹出浮层互不串台。",
        )),
        theme,
        col().w_full().gap(14.0).child(gallery_row_a).child(gallery_row_b),
    )
}

/// Context-menu specimen panel with its Option(Alt) toggle header.
fn menu_specimen(state: &StudioState) -> El {
    let theme = &state.theme;

    let inline_menu_header = MacSwitch::new(state.overlay_menu_alt_override)
        .key("ov-opt-alt-sw")
        .label("Option (Alt)")
        .size(ControlSize::Small)
        .on_toggle(|s: &mut StudioState| {
            s.overlay_menu_alt_override = !s.overlay_menu_alt_override;
        })
        .build(theme);

    let inline_menu = build_menu_for_instance(state, false)
        .width(244.0)
        .no_shadow_margin()
        .animated(false)
        .build(theme);

    inner_bento_panel_with_header(
        theme.tr("Context Menu", "上下文菜单"),
        true,
        Some(inline_menu_header),
        theme,
        inline_menu,
    )
}

/// Popover specimen panel with 12-direction edge/alignment controls.
fn popover_specimen(state: &StudioState) -> El {
    let theme = &state.theme;
    let palette = theme.palette();

    let edge_idx = match state.overlay_popover_edge {
        PopoverEdge::Top => 0,
        PopoverEdge::Bottom => 1,
        PopoverEdge::Leading => 2,
        PopoverEdge::Trailing => 3,
    };
    let align_idx = match state.overlay_popover_align {
        PopoverArrowAlignment::Start => 0,
        PopoverArrowAlignment::Center => 1,
        PopoverArrowAlignment::End => 2,
    };
    let edge_labels: [&str; 4] = match theme.language {
        MacLanguage::En => ["Top", "Bot", "Left", "Right"],
        MacLanguage::Zh => ["上", "下", "左", "右"],
    };
    let align_labels: [&str; 3] = match theme.language {
        MacLanguage::En => ["Start", "Mid", "End"],
        MacLanguage::Zh => ["始", "中", "末"],
    };

    // Split 12-way controls cleanly into `方向 [上|下|左|右]` + `对齐 [始|中|末]`.
    let popover_controls = row()
        .gaps(8.0, 6.0)
        .flex_wrap()
        .items_center()
        .child(
            row()
                .gap(5.0)
                .center_y()
                .child(
                    text(theme.tr("Dir", "方向"))
                        .font(MacTypography::single_line(MacTextRole::Caption1, false))
                        .color(palette.label_secondary),
                )
                .child(
                    MacSegmentedControl::new(&edge_labels, Some(edge_idx))
                        .key("ov-pop-edge-seg")
                        .size(ControlSize::Small)
                        .on_select(|s: &mut StudioState, idx| {
                            s.overlay_popover_edge = match idx {
                                0 => PopoverEdge::Top,
                                1 => PopoverEdge::Bottom,
                                2 => PopoverEdge::Leading,
                                _ => PopoverEdge::Trailing,
                            };
                        })
                        .build(theme),
                ),
        )
        .child(
            row()
                .gap(5.0)
                .center_y()
                .child(
                    text(theme.tr("Align", "对齐"))
                        .font(MacTypography::single_line(MacTextRole::Caption1, false))
                        .color(palette.label_secondary),
                )
                .child(
                    MacSegmentedControl::new(&align_labels, Some(align_idx))
                        .key("ov-pop-align-seg")
                        .size(ControlSize::Small)
                        .on_select(|s: &mut StudioState, idx| {
                            s.overlay_popover_align = match idx {
                                0 => PopoverArrowAlignment::Start,
                                1 => PopoverArrowAlignment::Center,
                                _ => PopoverArrowAlignment::End,
                            };
                        })
                        .build(theme),
                ),
        );

    let inline_popover = MacPopover::new()
        .key("ov-inline-popover")
        .title(theme.tr("Display & Appearance", "显示与外观"))
        .edge(state.overlay_popover_edge)
        .arrow_alignment(state.overlay_popover_align)
        .show_arrow(true)
        .width(264.0)
        .shadow_margin(14.0)
        .child(
            text(theme.tr(
                "Adaptive Liquid Glass popover with seamless single-pass arrow fusion.",
                "自适应液态玻璃弹出气泡，箭头与圆角轮廓一体无缝融合。",
            ))
            .font(MacTypography::style(MacTextRole::Footnote, false))
            .color(palette.label_secondary)
            .wrap(),
        )
        .build(theme);

    inner_bento_panel_with_header(
        theme.tr("Popover (12 Directions)", "弹出气泡（12 向箭头）"),
        true,
        Some(popover_controls),
        theme,
        row().w_full().justify_center().child(inline_popover),
    )
}

/// Alert-dialog specimen panel with a side-by-side / stacked layout toggle.
fn alert_specimen(state: &StudioState) -> El {
    let theme = &state.theme;

    let alert_layout_labels: [&str; 2] = match theme.language {
        MacLanguage::En => ["Side by Side", "Stacked"],
        MacLanguage::Zh => ["并排", "堆叠"],
    };
    let alert_header = MacSegmentedControl::new(
        &alert_layout_labels,
        Some(usize::from(
            state.overlay_alert_layout == AlertLayout::Stacked,
        )),
    )
    .key("ov-alert-layout-seg")
    .size(ControlSize::Small)
    .on_select(|s: &mut StudioState, idx| {
        s.overlay_alert_layout = if idx == 0 {
            AlertLayout::SideBySide
        } else {
            AlertLayout::Stacked
        };
    })
    .build(theme);

    // HIG order strictly enforced: `[ Cancel ]` LEFT, `[ Save ]` (blue Primary) RIGHT,
    // top-centered `56×56 DIP` app icon, Tier 4 `SystemAlert` material, human copy only.
    let inline_alert = MacAlert::new(
        theme.tr("Save Changes?", "存储更改吗？"),
        theme.tr(
            "Your recent changes to this document will be lost if you close without saving.",
            "如果不存储，您最近对此文稿所做的更改将会丢失。",
        ),
    )
    .key("ov-inline-alert")
    .key_prefix("ov-inline-alert")
    .icon(&MacIcon::SPARKLES)
    .layout(state.overlay_alert_layout)
    .no_shadow_margin()
    .action(
        AlertAction::cancel(theme.tr("Cancel", "取消")).on_press(|s: &mut StudioState| {
            s.overlay_menu_last_action = "Alert: Cancel".to_owned();
        }),
    )
    .action(
        AlertAction::primary(theme.tr("Save", "存储")).on_press(|s: &mut StudioState| {
            s.overlay_menu_last_action = "Alert: Save".to_owned();
        }),
    )
    .build(theme);

    inner_bento_panel_with_header(
        theme.tr("Alert Dialog", "警告弹窗"),
        true,
        Some(alert_header),
        theme,
        inline_alert,
    )
}

/// Notification-banner specimen panel with stack / thumbnail toggles.
fn notif_specimen(state: &StudioState) -> El {
    let theme = &state.theme;

    let notif_header = row()
        .gap(10.0)
        .center_y()
        .child(
            MacSwitch::new(state.overlay_notif_stacked)
                .key("ov-notif-stack-sw")
                .label(theme.tr("Stack", "堆叠"))
                .size(ControlSize::Small)
                .on_toggle(|s: &mut StudioState| {
                    s.overlay_notif_stacked = !s.overlay_notif_stacked;
                })
                .build(theme),
        )
        .child(
            MacSwitch::new(state.overlay_notif_thumbnail)
                .key("ov-notif-thumb-sw")
                .label(theme.tr("Thumb", "缩略图"))
                .size(ControlSize::Small)
                .on_toggle(|s: &mut StudioState| {
                    s.overlay_notif_thumbnail = !s.overlay_notif_thumbnail;
                })
                .build(theme),
        );

    let mut inline_notif_builder = MacNotificationBanner::new(
        theme.tr("Export Complete", "导出已完成"),
        theme.tr(
            "Tahoe-27.tokens.json was saved to Documents.",
            "Tahoe-27.tokens.json 已存储至文稿。",
        ),
    )
    .key("ov-inline-notif")
    .key_prefix("ov-inline-notif")
    .animated(false)
    .timestamp("9:41")
    .app_icon(&MacIcon::BELL, MacAccent::Red)
    .close_visible(false)
    .presentation(if state.overlay_notif_stacked {
        NotificationPresentation::Stack { count: 3 }
    } else {
        NotificationPresentation::Single
    })
    .shadow_margin(12.0);
    if state.overlay_notif_thumbnail {
        inline_notif_builder =
            inline_notif_builder.attachment_thumbnail(&MacIcon::SPARKLES, MacAccent::Purple);
    }
    let inline_notif = inline_notif_builder.build(theme);

    inner_bento_panel_with_header(
        theme.tr("Notification Banner", "通知横幅"),
        false,
        Some(notif_header),
        theme,
        inline_notif,
    )
}

/// Mini-HUD specimen panel with a volume / brightness kind toggle.
fn hud_specimen(state: &StudioState) -> El {
    let theme = &state.theme;

    let hud_kind_labels: [&str; 2] = match theme.language {
        MacLanguage::En => ["Volume", "Brightness"],
        MacLanguage::Zh => ["音量", "亮度"],
    };
    let hud_header = MacSegmentedControl::new(
        &hud_kind_labels,
        Some(usize::from(state.overlay_hud_brightness)),
    )
    .key("ov-hud-kind-seg")
    .size(ControlSize::Small)
    .on_select(|s: &mut StudioState, idx| {
        s.overlay_hud_brightness = idx == 1;
        if s.system_hud_slot.has_active() {
            s.trigger_system_hud();
        }
    })
    .build(theme);

    let inline_hud = col()
        .gap(10.0)
        .child(
            MacMiniHud::volume(state.overlay_hud_level, state.overlay_hud_muted)
                .key("ov-inline-hud-vol")
                .key_prefix("ov-inline-hud-vol")
                .animated(false)
                .subtitle(theme.tr("MacBook Pro Speakers", "MacBook Pro 扬声器"))
                .shadow_margin(8.0)
                .build(theme),
        )
        .child(
            MacMiniHud::brightness(state.overlay_hud_level)
                .key("ov-inline-hud-bri")
                .key_prefix("ov-inline-hud-bri")
                .animated(false)
                .subtitle(theme.tr("Built-in Retina Display", "内建视网膜显示器"))
                .shadow_margin(8.0)
                .build(theme),
        );

    inner_bento_panel_with_header(
        theme.tr("Mini HUD", "迷你 HUD"),
        false,
        Some(hud_header),
        theme,
        inline_hud,
    )
}

/// Section 3: the dedicated full-width centered Save Dialog showcase.
fn save_dialog_card(state: &StudioState, topmost_layer: &mut Vec<El>) -> El {
    let theme = &state.theme;

    let save_size_labels: [&str; 2] = match theme.language {
        MacLanguage::En => ["Compact (Small)", "Expanded (Large)"],
        MacLanguage::Zh => ["紧凑 (Small)", "展开 (Large)"],
    };
    let save_size_seg = MacSegmentedControl::new(
        &save_size_labels,
        Some(usize::from(state.overlay_save_size == SaveDialogSize::Large)),
    )
    .key("ov-save-size-seg")
    .size(ControlSize::Small)
    .on_select(|s: &mut StudioState, idx| {
        s.overlay_save_size = if idx == 0 {
            SaveDialogSize::Small
        } else {
            SaveDialogSize::Large
        };
    })
    .build(theme);

    let inline_save = build_interactive_save_dialog(state, false, topmost_layer);
    stage_card_with_header_actions(
        theme.tr("Save Dialog", "存储对话框"),
        Some(theme.tr(
            "Real editable Save As / Tags text fields with FocusManager + baseline-aligned File Format & Where pop-up menus.",
            "支持真实可编辑存储为/标签输入框（全局焦点互斥与光标闪烁）以及原生基线对齐文件格式/位置下拉菜单。",
        )),
        Some(save_size_seg),
        theme,
        row()
            .key("ov-save-dialog-stage")
            .w_full()
            .py(10.0)
            .justify_center()
            .child(inline_save),
    )
}

/// Section 4: the complete 12-direction unified single-pass SDF popover verification matrix.
fn popover_matrix_card(state: &StudioState) -> El {
    let theme = &state.theme;
    let palette = theme.palette();

    let mut pop12_grid = row().w_full().gaps(12.0, 12.0).flex_wrap().items_center();
    for (edge, align) in PopoverEdge::ALL_12_PLACEMENTS {
        let edge_tag = match edge {
            PopoverEdge::Top => "Top",
            PopoverEdge::Bottom => "Bottom",
            PopoverEdge::Leading => "Left",
            PopoverEdge::Trailing => "Right",
        };
        let align_tag = match align {
            PopoverArrowAlignment::Start => "Start",
            PopoverArrowAlignment::Center => "Center",
            PopoverArrowAlignment::End => "End",
        };
        let card = MacPopover::new()
            .key(format!("ov-pop12-{edge_tag}-{align_tag}"))
            .title(format!("{edge_tag} · {align_tag}"))
            .edge(edge)
            .arrow_alignment(align)
            .show_arrow(true)
            .size(164.0, 108.0)
            .padding(14.0)
            .shadow_margin(36.0)
            .child(
                text(theme.tr("Seamless Glass", "一体融合玻璃"))
                    .font(MacTypography::style(MacTextRole::Caption1, false))
                    .color(palette.label_secondary),
            )
            .build(theme);
        pop12_grid = pop12_grid.child(card);
    }

    stage_card(
        theme.tr("12-Direction Popover Matrix", "12 向弹出气泡完整矩阵"),
        Some(theme.tr(
            "All 4 edges × 3 alignments share a unified single-pass squircle + arrow SDF with safe corner inset and side min-height guard.",
            "4 个方向 × 3 种对齐共用单遍融合超椭圆与圆尖箭头 SDF，自动保护圆角安全内缩与左右最小高度。",
        )),
        theme,
        pop12_grid,
    )
}

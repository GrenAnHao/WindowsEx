//! Overlays & Dialogs Page: Real interactive macOS 27 overlays mounted via Window-Level
//! Dual-Plane `OverlayHost` (`ContentModalLayer` for `MacSheet`, `TopmostFloatingLayer` for
//! `MacMenu` + cascading submenus, `PopUpButton` dropdowns, anchored `MacPopover`, hover+click
//! `MacTooltip`, `MacNotificationBanner`, and `MacMiniHud`), isolated per-`WidgetId` instance
//! states, and global `FocusManager` text input focus.

use macos_kit::controls::{
    ButtonRole, MacButton, MacPopUpButton, MacSegmentedControl, MacSwitch, MacTextField,
};
use macos_kit::icons::MacIcon;
use macos_kit::overlay_host::{DualPlaneOverlayHost, SaveDialogPopupKind, notify_overlay_opened};
use macos_kit::overlays::{
    AlertAction, AlertLayout, MacAlert, MacMenu, MacMenuEntry, MacMenuItem, MacMiniHud,
    MacNotificationBanner, MacPopover, MacSaveDialog, MacTooltip, NotificationPresentation,
    PopoverArrowAlignment, PopoverEdge, SaveDialogSize, SheetMotionState,
};
use macos_kit::tokens::colors::MacAccent;
use macos_kit::tokens::typography::{MacTextRole, MacTypography};
use macos_kit::{ControlSize, ControlState, MacLanguage};
use rune::{Align, El, Key, KeyEvent, Side, col, row, text};

use crate::stage::{
    inner_bento_panel_with_header, page_header, stage_card, stage_card_with_header_actions,
    stage_heading_colors,
};
use crate::state::{OverlayKind, StudioPageId, StudioState};

/// Localized `File Format` pop-up menu options shared by modal and inline `MacSaveDialog`s.
pub fn save_format_options(lang: MacLanguage) -> [&'static str; 4] {
    match lang {
        MacLanguage::En => [
            "JSON Design Tokens (.json)",
            "Rich Text Document (.rtf)",
            "Plain Text (.txt)",
            "SVG Vector Bundle (.svg)",
        ],
        MacLanguage::Zh => [
            "JSON 设计规范 (.json)",
            "多信息文本文稿 (.rtf)",
            "纯文本文稿 (.txt)",
            "SVG 矢量包 (.svg)",
        ],
    }
}

/// Localized `Where` folder pop-up menu options shared by modal and inline `MacSaveDialog`s.
pub fn save_location_options(lang: MacLanguage) -> [&'static str; 4] {
    match lang {
        MacLanguage::En => ["Documents", "Desktop", "Downloads", "iCloud Drive"],
        MacLanguage::Zh => ["文稿", "桌面", "下载", "iCloud 云盘"],
    }
}

/// Builds a fully interactive [`MacSaveDialog`] (either the modal instance or the inline specimen)
/// backed by its own isolated [`macos_kit::overlay_host::SaveDialogInstanceState`], global
/// [`macos_kit::overlay_host::FocusManager`], real editable [`MacTextField`]s, and real baseline-
/// aligned [`MacPopUpButton`]s emitting dropdown menus into Window-Level `TopmostFloatingLayer`.
#[allow(clippy::too_many_lines)]
pub fn build_interactive_save_dialog(
    state: &StudioState,
    is_modal: bool,
    topmost_layer: &mut Vec<El>,
) -> El {
    let theme = &state.theme;
    let inst = if is_modal {
        &state.modal_save_dialog
    } else {
        &state.inline_save_dialog
    };
    let kp = if is_modal { "modal-save" } else { "inline-save" };
    let dlg_key = if is_modal {
        "studio-modal-save"
    } else {
        "ov-inline-save"
    };
    let size = state.overlay_save_size;
    let field_w = if size == SaveDialogSize::Large {
        330.0
    } else {
        223.0
    };
    let where_w = if size == SaveDialogSize::Large {
        184.0
    } else {
        191.0
    };

    let fn_id = inst.filename_id();
    let fn_key = fn_id.as_str().to_owned();
    let fn_focus_id = fn_key.clone();
    let fn_focused = state.focus.is_focused(fn_id.as_str());
    let filename_field = MacTextField::new(&inst.filename)
        .key(fn_key)
        .label(theme.tr("Save As", "存储为"))
        .width(Some(field_w))
        .size(ControlSize::Medium)
        .state(if fn_focused {
            ControlState::Focus
        } else {
            ControlState::Rest
        })
        .on_focus(move |s: &mut StudioState, focused, _tx| {
            if focused {
                s.set_widget_focus(Some(&fn_focus_id));
            } else if s.focus.is_focused(&fn_focus_id) {
                s.set_widget_focus(None);
            }
        })
        .on_edit(move |s: &mut StudioState| {
            if is_modal {
                &mut s.modal_save_dialog.filename
            } else {
                &mut s.inline_save_dialog.filename
            }
        })
        .build(theme);

    let tags_id = inst.tags_id();
    let tags_key = tags_id.as_str().to_owned();
    let tags_focus_id = tags_key.clone();
    let tags_focused = state.focus.is_focused(tags_id.as_str());
    let tags_field = MacTextField::new(&inst.tags)
        .key(tags_key)
        .label(theme.tr("Tags", "标签"))
        .width(Some(field_w))
        .size(ControlSize::Medium)
        .placeholder(theme.tr("Add Tags…", "添加标签…"))
        .state(if tags_focused {
            ControlState::Focus
        } else {
            ControlState::Rest
        })
        .on_focus(move |s: &mut StudioState, focused, _tx| {
            if focused {
                s.set_widget_focus(Some(&tags_focus_id));
            } else if s.focus.is_focused(&tags_focus_id) {
                s.set_widget_focus(None);
            }
        })
        .on_edit(move |s: &mut StudioState| {
            if is_modal {
                &mut s.modal_save_dialog.tags
            } else {
                &mut s.inline_save_dialog.tags
            }
        })
        .build(theme);

    let format_opts = save_format_options(theme.language);
    let format_sel = inst.format_idx.min(format_opts.len() - 1);
    let format_popup = MacPopUpButton::new(
        inst.format_popup_id().as_str(),
        &format_opts,
        Some(format_sel),
    )
    .size(ControlSize::Medium)
    .width(223.0)
    .baseline_align(true)
    .open(inst.open_popup == Some(SaveDialogPopupKind::FileFormat))
    .on_toggle(move |s: &mut StudioState| {
        s.toggle_save_dialog_popup(is_modal, SaveDialogPopupKind::FileFormat);
        notify_overlay_opened();
    })
    .on_select(move |s: &mut StudioState, idx, lbl| {
        let target = if is_modal {
            &mut s.modal_save_dialog
        } else {
            &mut s.inline_save_dialog
        };
        target.format_idx = idx;
        target.close_popup();
        s.overlay_menu_last_action = format!("Format: {lbl}");
    })
    .on_close(move |s: &mut StudioState| {
        if is_modal {
            s.modal_save_dialog.close_popup();
        } else {
            s.inline_save_dialog.close_popup();
        }
    })
    .build_with_layer(theme, topmost_layer);

    let location_opts = save_location_options(theme.language);
    let location_sel = inst.location_idx.min(location_opts.len() - 1);
    let location_popup = MacPopUpButton::new(
        inst.location_popup_id().as_str(),
        &location_opts,
        Some(location_sel),
    )
    .leading_icon(&MacIcon::FOLDER)
    .size(ControlSize::Medium)
    .width(where_w)
    .baseline_align(true)
    .open(inst.open_popup == Some(SaveDialogPopupKind::Location))
    .on_toggle(move |s: &mut StudioState| {
        s.toggle_save_dialog_popup(is_modal, SaveDialogPopupKind::Location);
        notify_overlay_opened();
    })
    .on_select(move |s: &mut StudioState, idx, lbl| {
        let target = if is_modal {
            &mut s.modal_save_dialog
        } else {
            &mut s.inline_save_dialog
        };
        target.location_idx = idx;
        target.close_popup();
        s.overlay_menu_last_action = format!("Where: {lbl}");
    })
    .on_close(move |s: &mut StudioState| {
        if is_modal {
            s.modal_save_dialog.close_popup();
        } else {
            s.inline_save_dialog.close_popup();
        }
    })
    .build_with_layer(theme, topmost_layer);

    let mut dlg = MacSaveDialog::new(size)
        .key(dlg_key)
        .key_prefix(kp)
        .title(theme.tr("Export Palette", "存储色板"))
        .description(theme.tr(
            "Enter a filename and choose a format and destination folder.",
            "输入文件名并选择导出的格式与目标文件夹。",
        ))
        .filename(inst.filename.text.clone())
        .tags(inst.tags.text.clone())
        .file_format(format_opts[format_sel])
        .location(location_opts[location_sel])
        .filename_field(filename_field)
        .tags_field(tags_field)
        .format_popup(format_popup)
        .location_popup(location_popup)
        .delete_label(theme.tr("Revert", "复原"))
        .overlay(is_modal)
        .on_toggle_expand(|s: &mut StudioState| {
            s.overlay_save_size = if s.overlay_save_size == SaveDialogSize::Small {
                SaveDialogSize::Large
            } else {
                SaveDialogSize::Small
            };
        })
        .on_save(move |s: &mut StudioState| {
            let name = if is_modal {
                s.modal_save_dialog.close_popup();
                s.active_overlay = OverlayKind::None;
                s.modal_save_dialog.filename.text.clone()
            } else {
                s.inline_save_dialog.close_popup();
                s.inline_save_dialog.filename.text.clone()
            };
            s.overlay_menu_last_action = format!("Saved {name}");
        })
        .on_cancel(move |s: &mut StudioState| {
            if is_modal {
                s.modal_save_dialog.close_popup();
                s.active_overlay = OverlayKind::None;
            } else {
                s.inline_save_dialog.close_popup();
            }
            s.overlay_menu_last_action = "Canceled".to_owned();
        })
        .on_delete(move |s: &mut StudioState| {
            let target = if is_modal {
                &mut s.modal_save_dialog
            } else {
                &mut s.inline_save_dialog
            };
            target.filename.replace_text("Tahoe-27.tokens.json");
            target.tags.replace_text("Liquid Glass");
            target.format_idx = 0;
            target.location_idx = 0;
            target.close_popup();
            s.overlay_menu_last_action = "Reverted".to_owned();
        })
        .on_new_folder(|s: &mut StudioState| {
            s.overlay_menu_last_action = "New Folder".to_owned();
        })
        .show_new_folder(size == SaveDialogSize::Large);

    if !is_modal {
        dlg = dlg.no_shadow_margin();
    }
    dlg.build(theme)
}

/// Builds a real interactive [`MacMenu`] bound to either the floating popup instance (`is_popup =
/// true`) or the persistent inline specimen (`is_popup = false`).
///
/// Features:
/// - Uniform `18pt` leading checkmark gutter (`✓` checked, BLANK unchecked — zero `○`).
/// - Real hover pill on enabled items; disabled `Paste and Match Style` never highlights or closes.
/// - `140ms` hover dwell + click cascading level-2 submenu on `Export Snapshot… ▸` (3 leaf items)
///   with `180ms` Safe Triangle grace; clicking parent `▸` NEVER closes the main menu.
/// - `60ms` leaf confirmation blink; inline instance stays mounted and interactive forever.
#[allow(clippy::too_many_lines)]
pub fn build_menu_for_instance(state: &StudioState, is_popup: bool) -> MacMenu {
    let theme = &state.theme;
    let alt_on = state.menu_alt_active();
    let inst = if is_popup {
        &state.popup_menu
    } else {
        &state.inline_menu
    };
    let prefix = if is_popup {
        "ov-popup-menu"
    } else {
        "ov-inline-menu"
    };

    let sub_entries = vec![
        MacMenuEntry::Item(
            MacMenuItem::new("export-png-4x", theme.tr("Export 4x PNG", "导出 4x PNG"))
                .shortcut("⇧⌘P")
                .on_select(move |s: &mut StudioState| {
                    let reduce = s.theme.reduce_motion;
                    let menu = if is_popup {
                        &mut s.popup_menu
                    } else {
                        &mut s.inline_menu
                    };
                    menu.trigger_leaf_action("export-png-4x", reduce);
                }),
        ),
        MacMenuEntry::Item(
            MacMenuItem::new(
                "export-svg",
                theme.tr("Export Vector SVG", "导出矢量 SVG"),
            )
            .shortcut("⇧⌘S")
            .on_select(move |s: &mut StudioState| {
                let reduce = s.theme.reduce_motion;
                let menu = if is_popup {
                    &mut s.popup_menu
                } else {
                    &mut s.inline_menu
                };
                menu.trigger_leaf_action("export-svg", reduce);
            }),
        ),
        MacMenuEntry::Item(
            MacMenuItem::new(
                "export-json",
                theme.tr("Export Token JSON", "导出 Token JSON"),
            )
            .shortcut("⇧⌘J")
            .on_select(move |s: &mut StudioState| {
                let reduce = s.theme.reduce_motion;
                let menu = if is_popup {
                    &mut s.popup_menu
                } else {
                    &mut s.inline_menu
                };
                menu.trigger_leaf_action("export-json", reduce);
            }),
        ),
    ];

    MacMenu::new()
        .key(prefix)
        .item_key_prefix(prefix)
        .reserve_check_gutter(true)
        .open_submenu(inst.open_submenu_id.as_deref())
        .option_alt_held(alt_on)
        .confirm_flash(inst.confirm_flash.clone())
        .header(theme.tr("File Actions", "文件操作"))
        .item(
            MacMenuItem::new("new-window", theme.tr("New Window", "新建窗口"))
                .shortcut("⌘N")
                .alt(
                    "new-tab-group",
                    theme.tr("New Tab in Group", "在标签组中新建"),
                )
                .alt_shortcut("⌥⌘N")
                .on_hover_change(move |s: &mut StudioState, hovered, _tx| {
                    if hovered {
                        let now = s.scaled_clock_secs;
                        let menu = if is_popup {
                            &mut s.popup_menu
                        } else {
                            &mut s.inline_menu
                        };
                        menu.on_hover_sibling(None, now);
                    }
                })
                .on_select(move |s: &mut StudioState| {
                    let reduce = s.theme.reduce_motion;
                    let act = if s.menu_alt_active() {
                        "new-tab-group"
                    } else {
                        "new-window"
                    };
                    let menu = if is_popup {
                        &mut s.popup_menu
                    } else {
                        &mut s.inline_menu
                    };
                    menu.trigger_leaf_action(act, reduce);
                }),
        )
        .item(
            MacMenuItem::new(
                "liquid-refraction",
                theme.tr("Liquid Refraction", "启用液态折射"),
            )
            .checkable(true)
            .checked(inst.is_checked("liquid-refraction"))
            .on_hover_change(move |s: &mut StudioState, hovered, _tx| {
                if hovered {
                    let now = s.scaled_clock_secs;
                    let menu = if is_popup {
                        &mut s.popup_menu
                    } else {
                        &mut s.inline_menu
                    };
                    menu.on_hover_sibling(None, now);
                }
            })
            .on_select(move |s: &mut StudioState| {
                let reduce = s.theme.reduce_motion;
                let menu = if is_popup {
                    &mut s.popup_menu
                } else {
                    &mut s.inline_menu
                };
                let now_on = menu.toggle_checked("liquid-refraction");
                if is_popup {
                    s.overlay_menu_checked = now_on;
                }
                menu.trigger_leaf_action("liquid-refraction", reduce);
            }),
        )
        .item(
            MacMenuItem::new(
                "export-snapshot",
                theme.tr("Export Snapshot…", "导出快照…"),
            )
            .submenu(true)
            .submenu_items(sub_entries)
            .on_hover_change(move |s: &mut StudioState, hovered, _tx| {
                let now = s.scaled_clock_secs;
                let menu = if is_popup {
                    &mut s.popup_menu
                } else {
                    &mut s.inline_menu
                };
                if hovered {
                    menu.on_hover_submenu_parent("export-snapshot", now);
                } else {
                    menu.hovered_parent_id = None;
                    menu.hover_parent_since_secs = None;
                }
            })
            .on_select(move |s: &mut StudioState| {
                let menu = if is_popup {
                    &mut s.popup_menu
                } else {
                    &mut s.inline_menu
                };
                menu.on_click_submenu_parent("export-snapshot");
            }),
        )
        .separator()
        .item(
            MacMenuItem::new(
                "paste-match-style",
                theme.tr("Paste and Match Style", "粘贴并匹配样式"),
            )
            .shortcut("⌥⇧⌘V")
            .disabled(true),
        )
        .item(
            MacMenuItem::new("close-window", theme.tr("Close Window", "关闭窗口"))
                .shortcut("⌘W")
                .alt("force-quit", theme.tr("Force Quit", "强制退出"))
                .alt_shortcut("⌥⌘W")
                .alt_destructive(true)
                .on_hover_change(move |s: &mut StudioState, hovered, _tx| {
                    if hovered {
                        let now = s.scaled_clock_secs;
                        let menu = if is_popup {
                            &mut s.popup_menu
                        } else {
                            &mut s.inline_menu
                        };
                        menu.on_hover_sibling(None, now);
                    }
                })
                .on_select(move |s: &mut StudioState| {
                    let reduce = s.theme.reduce_motion;
                    let act = if s.menu_alt_active() {
                        "force-quit"
                    } else {
                        "close-window"
                    };
                    let menu = if is_popup {
                        &mut s.popup_menu
                    } else {
                        &mut s.inline_menu
                    };
                    menu.trigger_leaf_action(act, reduce);
                }),
        )
}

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

/// Renders the Overlays & Dialogs workbench page and emits any open inline `Pop-Up Button` menus
/// straight into Window-Level Plane B (`topmost_layer`).
#[allow(clippy::too_many_lines)]
pub fn build(state: &StudioState, topmost_layer: &mut Vec<El>) -> El {
    let theme = &state.theme;
    let palette = theme.palette();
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

    // 1. Clean Top Trigger Strip — ONLY live overlay triggers (no parameter toggle clutter!),
    // each recording its real window-coordinate `AnchorRect` via `on_layout`.
    let anchor_wrap = |key: &'static str, btn: El| {
        btn.on_layout(move |s: &mut StudioState, rect| {
            s.record_anchor(key, rect);
        })
    };

    fn clear_sibling_popups(s: &mut StudioState) {
        s.popup_menu.reset_transient();
        s.modal_save_dialog.close_popup();
        s.inline_save_dialog.close_popup();
        s.tooltip_demo_open = false;
    }

    let trigger_row = row()
        .gaps(8.0, 8.0)
        .flex_wrap()
        .items_center()
        .child(anchor_wrap(
            "ov-trig-menu",
            MacButton::new("MacMenu")
                .key("ov-trig-menu")
                .role(if state.active_overlay == OverlayKind::Menu {
                    ButtonRole::Prominent
                } else {
                    ButtonRole::Glass
                })
                .on_press(move |s: &mut StudioState| {
                    clear_sibling_popups(s);
                    if s.active_overlay == OverlayKind::Menu {
                        s.active_overlay = OverlayKind::None;
                    } else {
                        s.active_overlay = OverlayKind::Menu;
                        notify_overlay_opened();
                    }
                })
                .build(theme),
        ))
        .child(anchor_wrap(
            "ov-trig-popover",
            MacButton::new("MacPopover")
                .key("ov-trig-popover")
                .role(if state.active_overlay == OverlayKind::Popover {
                    ButtonRole::Prominent
                } else {
                    ButtonRole::Glass
                })
                .on_press(move |s: &mut StudioState| {
                    clear_sibling_popups(s);
                    if s.active_overlay == OverlayKind::Popover {
                        s.active_overlay = OverlayKind::None;
                    } else {
                        s.active_overlay = OverlayKind::Popover;
                        notify_overlay_opened();
                    }
                })
                .build(theme),
        ))
        .child(anchor_wrap(
            "ov-trig-alert",
            MacButton::new("MacAlert")
                .key("ov-trig-alert")
                .role(if state.active_overlay == OverlayKind::Alert {
                    ButtonRole::Prominent
                } else {
                    ButtonRole::Glass
                })
                .on_press(move |s: &mut StudioState| {
                    clear_sibling_popups(s);
                    if s.active_overlay == OverlayKind::Alert {
                        s.active_overlay = OverlayKind::None;
                    } else {
                        s.active_overlay = OverlayKind::Alert;
                        notify_overlay_opened();
                    }
                })
                .build(theme),
        ))
        .child(anchor_wrap(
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
        ))
        .child(anchor_wrap(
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
        ))
        .child(anchor_wrap(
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
        ))
        .child(anchor_wrap(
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
        ))
        .child(anchor_wrap(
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
        ))
        .child(
            MacButton::new(theme.tr("Clear", "清除"))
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
                .build(theme),
        );

    let trigger_card = stage_card(
        theme.tr("Live Overlay Triggers", "一键现场浮层演示"),
        Some(theme.tr(
            "Launch real macOS overlays in their native Z plane. Hover MacTooltip for 650ms or click directly; press Esc to dismiss layer by layer.",
            "在真实窗口层级中触发各项浮层：悬停 MacTooltip 650ms 或点击即时预览，按 Esc 逐层关闭。",
        )),
        theme,
        trigger_row,
    );

    // 2. Live Specimen Gallery — local parameter toggles colocated cleanly inside each card header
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

    let gallery_row_a = row()
        .w_full()
        .gaps(16.0, 14.0)
        .flex_wrap()
        .items_start()
        .child(inner_bento_panel_with_header(
            theme.tr("Context Menu", "上下文菜单"),
            true,
            Some(inline_menu_header),
            theme,
            inline_menu,
        ))
        .child(inner_bento_panel_with_header(
            theme.tr("Popover (12 Directions)", "弹出气泡（12 向箭头）"),
            true,
            Some(popover_controls),
            theme,
            row().w_full().justify_center().child(inline_popover),
        ))
        .child(inner_bento_panel_with_header(
            theme.tr("Alert Dialog", "警告弹窗"),
            true,
            Some(alert_header),
            theme,
            inline_alert,
        ));

    let gallery_row_b = row()
        .w_full()
        .gaps(16.0, 14.0)
        .flex_wrap()
        .items_start()
        .child(inner_bento_panel_with_header(
            theme.tr("Notification Banner", "通知横幅"),
            false,
            Some(notif_header),
            theme,
            inline_notif,
        ))
        .child(inner_bento_panel_with_header(
            theme.tr("Mini HUD", "迷你 HUD"),
            false,
            Some(hud_header),
            theme,
            inline_hud,
        ));

    let gallery_card = stage_card(
        theme.tr("Interactive Overlay Specimens", "交互式浮层与弹窗原位标本"),
        Some(theme.tr(
            "Every specimen maintains isolated state and live native interaction without affecting window-level popups.",
            "所有原位标本均独立维护状态并支持完整交互，与顶层弹出浮层互不串台。",
        )),
        theme,
        col().w_full().gap(14.0).child(gallery_row_a).child(gallery_row_b),
    );

    // 3. Dedicated Full-Width Centered Save Dialog Showcase Card (zero squeeze / zero truncation!)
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
    let save_dialog_card = stage_card_with_header_actions(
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
    );

    // 4. Complete 12-Direction Unified Single-Pass SDF Popover Verification Matrix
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

    let popover_12way_card = stage_card(
        theme.tr("12-Direction Popover Matrix", "12 向弹出气泡完整矩阵"),
        Some(theme.tr(
            "All 4 edges × 3 alignments share a unified single-pass squircle + arrow SDF with safe corner inset and side min-height guard.",
            "4 个方向 × 3 种对齐共用单遍融合超椭圆与圆尖箭头 SDF，自动保护圆角安全内缩与左右最小高度。",
        )),
        theme,
        pop12_grid,
    );

    col()
        .key("page-overlays-root")
        .w_full()
        .gap(16.0)
        .child(header)
        .child(trigger_card)
        .child(gallery_card)
        .child(save_dialog_card)
        .child(popover_12way_card)
}

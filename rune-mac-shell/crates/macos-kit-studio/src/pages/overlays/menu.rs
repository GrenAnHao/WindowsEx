//! Interactive `MacMenu` specimen (floating popup and persistent inline instances).

use macos_kit::overlays::{MacMenu, MacMenuEntry, MacMenuItem};

use crate::state::StudioState;

fn export_submenu_entries(state: &StudioState, is_popup: bool) -> Vec<MacMenuEntry> {
    let theme = &state.theme;
    let export_leaf = |id: &'static str, label: &'static str, shortcut: &'static str| {
        MacMenuEntry::Item(
            MacMenuItem::new(id, label)
                .shortcut(shortcut)
                .on_select(move |s: &mut StudioState| {
                    let reduce = s.theme.reduce_motion;
                    let menu = if is_popup {
                        &mut s.popup_menu
                    } else {
                        &mut s.inline_menu
                    };
                    menu.trigger_leaf_action(id, reduce);
                }),
        )
    };
    vec![
        export_leaf(
            "export-png-4x",
            theme.tr("Export 4x PNG", "导出 4x PNG"),
            "⇧⌘P",
        ),
        export_leaf(
            "export-svg",
            theme.tr("Export Vector SVG", "导出矢量 SVG"),
            "⇧⌘S",
        ),
        export_leaf(
            "export-json",
            theme.tr("Export Token JSON", "导出 Token JSON"),
            "⇧⌘J",
        ),
    ]
}

fn new_window_item(state: &StudioState, is_popup: bool) -> MacMenuItem {
    let theme = &state.theme;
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
        })
}

fn liquid_refraction_item(state: &StudioState, is_popup: bool, checked: bool) -> MacMenuItem {
    let theme = &state.theme;
    MacMenuItem::new(
        "liquid-refraction",
        theme.tr("Liquid Refraction", "启用液态折射"),
    )
    .checkable(true)
    .checked(checked)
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
    })
}

fn export_submenu_item(state: &StudioState, is_popup: bool) -> MacMenuItem {
    let theme = &state.theme;
    MacMenuItem::new(
        "export-snapshot",
        theme.tr("Export Snapshot…", "导出快照…"),
    )
    .submenu(true)
    .submenu_items(export_submenu_entries(state, is_popup))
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
    })
}

fn close_window_item(state: &StudioState, is_popup: bool) -> MacMenuItem {
    let theme = &state.theme;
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
        })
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

    MacMenu::new()
        .key(prefix)
        .item_key_prefix(prefix)
        .reserve_check_gutter(true)
        .open_submenu(inst.open_submenu_id.as_deref())
        .option_alt_held(alt_on)
        .confirm_flash(inst.confirm_flash.clone())
        .header(theme.tr("File Actions", "文件操作"))
        .item(new_window_item(state, is_popup))
        .item(liquid_refraction_item(
            state,
            is_popup,
            inst.is_checked("liquid-refraction"),
        ))
        .item(export_submenu_item(state, is_popup))
        .separator()
        .item(
            MacMenuItem::new(
                "paste-match-style",
                theme.tr("Paste and Match Style", "粘贴并匹配样式"),
            )
            .shortcut("⌥⇧⌘V")
            .disabled(true),
        )
        .item(close_window_item(state, is_popup))
}

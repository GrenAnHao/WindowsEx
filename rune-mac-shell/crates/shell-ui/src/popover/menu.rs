use std::time::Duration;

use macos_kit::icons::MacIcon;
use macos_kit::overlays::menu::MENU_HOVER_KEY_BLUE_HEX;
use macos_kit::tokens::typography::{FONT_WEIGHT_BOLD, FONT_WEIGHT_MEDIUM};
use rune::{Anim, Color, El, Spring, TextStyle, Tx, col, el, icon, row, spacer, text};

use crate::colors::{
    destructive_red_for, fg_disabled, fg_muted, fg_primary, fg_secondary,
    menu_submenu_parent_active_bg, popover_separator, popover_shortcut_fg, srgb_rgba,
};
use crate::tokens::{
    POPOVER_MENU_FONT_SIZE_DIP, POPOVER_MENU_HEADER_HEIGHT_DIP, POPOVER_MENU_ICON_SLOT_WIDTH_DIP,
    POPOVER_MENU_ITEM_GAP_DIP, POPOVER_MENU_PADDING_DIP, POPOVER_MENU_ROW_HEIGHT_DIP,
    POPOVER_MENU_ROW_RADIUS_DIP, POPOVER_MENU_SEPARATOR_SLOT_HEIGHT_DIP,
    POPOVER_MENU_SHORTCUT_FONT_SIZE_DIP, POPOVER_MENU_TITLE_HEIGHT_DIP,
};

use super::model::{MenuConfirmFlashPhase, PopoverMenuItem, PopoverState};

/// macOS 27 menu fixed monospace keycap cell width (`12.0pt`, Track 3 `T3-P1-14`).
pub(super) const MENU_SHORTCUT_KEYCAP_W_DIP: f32 = 12.0;
/// macOS 27 menu fixed monospace keycap cell height (`16.0pt`, Track 3 `T3-P1-14`).
const MENU_SHORTCUT_KEYCAP_H_DIP: f32 = 16.0;
/// macOS 27 menu separator horizontal inset (`6.0 - 1.333` bleed, Track 3 `T3-P1-15`).
const MENU_SEPARATOR_INSET_X_DIP: f32 = 4.667;

#[inline]
fn menu_hover_key_blue() -> Color {
    srgb_rgba(
        ((MENU_HOVER_KEY_BLUE_HEX >> 16) & 0xFF) as u8,
        ((MENU_HOVER_KEY_BLUE_HEX >> 8) & 0xFF) as u8,
        (MENU_HOVER_KEY_BLUE_HEX & 0xFF) as u8,
        1.0,
    )
}

#[derive(Clone, Copy)]
enum MenuCardTarget {
    Parent {
        open_submenu_index: Option<usize>,
        hovered_index: Option<usize>,
        reduce_transparency: bool,
    },
    Submenu {
        hovered_index: Option<usize>,
    },
}

/// Renders a macOS 27 fixed-cell monospace keycap shortcut grid (`T3-P1-14`).
///
/// Pure macOS modifier/glyph shortcuts (e.g. `⇧⌘V`, `⌘Q`) use exact `12×16` cells with `1pt` gap
/// (`13pt` Medium `510`). Multi-character Windows `+`-delimited combos (e.g. `Alt+F4`,
/// `Ctrl+Shift+Esc`) render in aligned `16pt`-tall tabular keycap cells without glyph overlap.
fn render_menu_shortcut_grid(shortcut: &str, color: Color) -> El {
    let mut grid = row().key("menu-shortcut-grid").gap(1.0).center_y();
    let is_macos_glyph_seq = !shortcut.contains('+') && shortcut.chars().count() <= 4;
    if is_macos_glyph_seq {
        let style = TextStyle::new(POPOVER_MENU_FONT_SIZE_DIP, FONT_WEIGHT_MEDIUM)
            .features("'tnum' 1");
        for ch in shortcut.chars() {
            grid = grid.child(
                el().size(MENU_SHORTCUT_KEYCAP_W_DIP, MENU_SHORTCUT_KEYCAP_H_DIP)
                    .center()
                    .child(text(ch.to_string()).font(style).color(color).motion(Spring::NONE)),
            );
        }
    } else {
        let mut win_grid = row().key("menu-shortcut-grid").gap(0.0).center_y();
        let style = TextStyle::new(POPOVER_MENU_SHORTCUT_FONT_SIZE_DIP, FONT_WEIGHT_MEDIUM)
            .features("'tnum' 1");
        for (tok_idx, token) in shortcut.split('+').enumerate() {
            if tok_idx > 0 {
                win_grid = win_grid.child(
                    el().size(6.0, MENU_SHORTCUT_KEYCAP_H_DIP)
                        .center()
                        .child(
                            text("+")
                                .font(style)
                                .color(color.alpha(color.a * 0.72))
                                .motion(Spring::NONE),
                        ),
                );
            }
            let cell = if token.chars().count() <= 1 {
                el().size(MENU_SHORTCUT_KEYCAP_W_DIP, MENU_SHORTCUT_KEYCAP_H_DIP)
                    .center()
            } else {
                el().min_w(MENU_SHORTCUT_KEYCAP_W_DIP)
                    .h(MENU_SHORTCUT_KEYCAP_H_DIP)
                    .px(0.5)
                    .center()
            };
            win_grid = win_grid.child(
                cell.child(text(token).font(style).color(color).motion(Spring::NONE)),
            );
        }
        return win_grid;
    }
    grid
}

#[allow(clippy::too_many_arguments)]
pub(super) fn menu_body(
    title: Option<&str>,
    items: &[PopoverMenuItem],
    dark: bool,
    flash: Option<(&str, MenuConfirmFlashPhase)>,
    option_alt_held: bool,
    hovered_menu_index: Option<usize>,
    open_submenu_index: Option<usize>,
    reduce_transparency: bool,
) -> El {
    render_menu_list(
        title,
        items,
        dark,
        flash,
        option_alt_held,
        MenuCardTarget::Parent {
            open_submenu_index,
            hovered_index: hovered_menu_index,
            reduce_transparency,
        },
        "popover-menu-list",
    )
}

pub(super) fn submenu_body(
    items: &[PopoverMenuItem],
    dark: bool,
    flash: Option<(&str, MenuConfirmFlashPhase)>,
    option_alt_held: bool,
    hovered_submenu_item_index: Option<usize>,
) -> El {
    render_menu_list(
        None,
        items,
        dark,
        flash,
        option_alt_held,
        MenuCardTarget::Submenu {
            hovered_index: hovered_submenu_item_index,
        },
        "popover-submenu-list",
    )
}

#[allow(clippy::too_many_lines)]
fn render_menu_list(
    title: Option<&str>,
    items: &[PopoverMenuItem],
    dark: bool,
    flash: Option<(&str, MenuConfirmFlashPhase)>,
    option_alt_held: bool,
    target: MenuCardTarget,
    list_key: &'static str,
) -> El {
    let primary = fg_primary(dark);
    let secondary = fg_secondary(dark);
    let muted = fg_muted(dark);
    let shortcut_fg = popover_shortcut_fg(dark);
    let disabled_fg = fg_disabled(dark);
    let hover_key_blue = menu_hover_key_blue();
    let sep_color = popover_separator(dark);

    let (is_submenu_card, hovered_index, open_submenu_index, reduce_transparency) = match target {
        MenuCardTarget::Parent {
            open_submenu_index,
            hovered_index,
            reduce_transparency,
        } => (false, hovered_index, open_submenu_index, reduce_transparency),
        MenuCardTarget::Submenu { hovered_index } => (true, hovered_index, None, false),
    };
    let key_prefix = if is_submenu_card {
        "popover-subitem-"
    } else {
        "popover-item-"
    };

    let mut list = col()
        .key(list_key)
        .w_full()
        .h_full()
        .padding(POPOVER_MENU_PADDING_DIP)
        .gap(POPOVER_MENU_ITEM_GAP_DIP)
        .hover_motion_within(Anim::INSTANT, Anim::INSTANT);

    if let Some(title_text) = title {
        list = list.child(
            row()
                .key("popover-menu-title")
                .w_full()
                .h(POPOVER_MENU_TITLE_HEIGHT_DIP)
                .px(8.0)
                .center_y()
                .child(
                    text(title_text)
                        .font(TextStyle::new(POPOVER_MENU_FONT_SIZE_DIP, FONT_WEIGHT_BOLD))
                        .color(secondary),
                ),
        );
    }

    for (idx, item) in items.iter().enumerate() {
        match item {
            PopoverMenuItem::Header(header) => {
                let hdr_prefix = if is_submenu_card {
                    "popover-subhdr-"
                } else {
                    "popover-header-"
                };
                list = list.child(
                    row()
                        .key(format!("{hdr_prefix}{idx}"))
                        .w_full()
                        .h(POPOVER_MENU_HEADER_HEIGHT_DIP)
                        .px(8.0)
                        .center_y()
                        .child(
                            text(header.as_str())
                                .font(TextStyle::new(
                                    POPOVER_MENU_FONT_SIZE_DIP,
                                    FONT_WEIGHT_BOLD,
                                ))
                                .color(secondary),
                        ),
                );
            }
            PopoverMenuItem::Separator => {
                let sep_prefix = if is_submenu_card {
                    "popover-subsep-"
                } else {
                    "popover-sep-"
                };
                list = list.child(
                    row()
                        .key(format!("{sep_prefix}{idx}"))
                        .w_full()
                        .h(POPOVER_MENU_SEPARATOR_SLOT_HEIGHT_DIP)
                        .px(MENU_SEPARATOR_INSET_X_DIP)
                        .center_y()
                        .child(el().w_full().h(1.0).fill(sep_color)),
                );
            }
            PopoverMenuItem::Action {
                id,
                label,
                shortcut,
                checked,
                destructive,
                enabled,
                alt_id,
                alt_label,
                alt_destructive,
            } => {
                let effective_id = if option_alt_held {
                    alt_id.as_deref().unwrap_or(id.as_str())
                } else {
                    id.as_str()
                };
                let effective_label = if option_alt_held {
                    alt_label.as_deref().unwrap_or(label.as_str())
                } else {
                    label.as_str()
                };
                let effective_destructive = if option_alt_held {
                    alt_destructive.unwrap_or(*destructive)
                } else {
                    *destructive
                };

                let flash_match = flash
                    .filter(|(fid, _)| *fid == effective_id || *fid == id.as_str())
                    .map(|(_, p)| p);
                let drag_hovered = *enabled && flash.is_none() && hovered_index == Some(idx);
                let row_highlighted = matches!(
                    flash_match,
                    Some(MenuConfirmFlashPhase::On | MenuConfirmFlashPhase::FadeOut)
                ) || drag_hovered;
                let row_fill = if row_highlighted {
                    hover_key_blue
                } else {
                    Color::TRANSPARENT
                };

                let ink = if !enabled {
                    disabled_fg
                } else if row_highlighted {
                    Color::WHITE
                } else if effective_destructive {
                    destructive_red_for(dark)
                } else {
                    primary
                };
                let shortcut_ink = if !enabled {
                    disabled_fg
                } else if row_highlighted {
                    Color::WHITE.alpha(0.92)
                } else {
                    shortcut_fg
                };

                let safe_key_id = id.replace('/', "_");
                let mut item_row = row()
                    .key(format!("{key_prefix}{safe_key_id}"))
                    .role("menuitem")
                    .label(effective_label.to_string())
                    .w_full()
                    .h(POPOVER_MENU_ROW_HEIGHT_DIP)
                    .px(6.0)
                    .gap(4.0)
                    .center_y()
                    .radius(POPOVER_MENU_ROW_RADIUS_DIP)
                    .continuous_corners()
                    .motion(Spring::NONE)
                    .fill(row_fill);

                if *enabled && flash.is_none() {
                    let action_id = effective_id.to_string();
                    item_row = item_row
                        .hit()
                        .on_hover_change(move |state: &mut PopoverState, hovered: bool, tx: &mut Tx| {
                            if is_submenu_card {
                                if hovered {
                                    if state.hovered_submenu_item_index != Some(idx)
                                        || state.hovered_menu_index.is_some()
                                    {
                                        state.hovered_submenu_item_index = Some(idx);
                                        state.hovered_menu_index = None;
                                        tx.instant();
                                    }
                                } else if state.hovered_submenu_item_index == Some(idx) {
                                    state.hovered_submenu_item_index = None;
                                    tx.instant();
                                }
                            } else if hovered {
                                let closed_sub = state.open_submenu_index.is_some();
                                if state.hovered_menu_index != Some(idx)
                                    || state.hovered_submenu_item_index.is_some()
                                    || closed_sub
                                {
                                    state.hovered_menu_index = Some(idx);
                                    state.hovered_submenu_item_index = None;
                                    if closed_sub {
                                        state.close_submenu();
                                    }
                                    tx.instant();
                                }
                            } else if state.hovered_menu_index == Some(idx) {
                                state.hovered_menu_index = None;
                                tx.instant();
                            }
                        })
                        .on_press_tx(move |state: &mut PopoverState, tx: &mut Tx| {
                            state.begin_menu_confirm_flash(action_id.clone());
                            tx.wake_after(Duration::from_millis(8));
                        });
                }

                // Always reserve the fixed 20.0 DIP left status/icon slot for clean macOS column alignment.
                let check_slot = el()
                    .w(POPOVER_MENU_ICON_SLOT_WIDTH_DIP)
                    .h(14.0)
                    .center()
                    .children(checked.then(|| {
                        icon(&MacIcon::CHECKMARK, 12.0)
                            .color(ink)
                            .motion(Spring::NONE)
                    }));
                item_row = item_row.child(check_slot);

                item_row = item_row.child(
                    text(effective_label)
                        .font(TextStyle::new(
                            POPOVER_MENU_FONT_SIZE_DIP,
                            if effective_destructive { 540.0 } else { FONT_WEIGHT_MEDIUM },
                        ))
                        .color(ink)
                        .motion(Spring::NONE)
                        .truncate()
                        .shrink(),
                );

                item_row = item_row.child(spacer());

                if let Some(sc) = shortcut {
                    item_row = item_row.child(render_menu_shortcut_grid(sc.as_str(), shortcut_ink));
                }

                list = list.child(item_row);
            }
            PopoverMenuItem::Submenu {
                id, label, enabled, ..
            } => {
                let is_open_parent =
                    !is_submenu_card && open_submenu_index == Some(idx);
                let drag_hovered = *enabled && flash.is_none() && hovered_index == Some(idx);
                let row_fill = if drag_hovered {
                    hover_key_blue
                } else if is_open_parent {
                    menu_submenu_parent_active_bg(dark, reduce_transparency)
                } else {
                    Color::TRANSPARENT
                };

                let ink = if !enabled {
                    disabled_fg
                } else if drag_hovered {
                    Color::WHITE
                } else {
                    primary
                };
                let chevron_ink = if !enabled {
                    disabled_fg
                } else if drag_hovered {
                    Color::WHITE
                } else {
                    shortcut_fg
                };

                let safe_key_id = id.replace('/', "_");
                let mut item_row = row()
                    .key(format!("{key_prefix}{safe_key_id}"))
                    .role("menuitem")
                    .label(label.clone())
                    .w_full()
                    .h(POPOVER_MENU_ROW_HEIGHT_DIP)
                    .px(6.0)
                    .gap(4.0)
                    .center_y()
                    .radius(POPOVER_MENU_ROW_RADIUS_DIP)
                    .continuous_corners()
                    .motion(Spring::NONE)
                    .fill(row_fill);

                if *enabled && flash.is_none() && !is_submenu_card {
                    item_row = item_row
                        .hit()
                        .on_hover_change(move |state: &mut PopoverState, hovered: bool, tx: &mut Tx| {
                            if hovered {
                                let need_open = state.open_submenu_index != Some(idx);
                                if state.hovered_menu_index != Some(idx)
                                    || state.hovered_submenu_item_index.is_some()
                                    || need_open
                                {
                                    state.hovered_menu_index = Some(idx);
                                    state.hovered_submenu_item_index = None;
                                    if need_open {
                                        state.open_submenu(idx);
                                    }
                                    tx.instant();
                                }
                            } else if state.hovered_menu_index == Some(idx) {
                                state.hovered_menu_index = None;
                                tx.instant();
                            }
                        })
                        .on_press_tx(move |state: &mut PopoverState, tx: &mut Tx| {
                            state.hovered_menu_index = Some(idx);
                            state.open_submenu(idx);
                            tx.instant();
                        });
                }

                let check_slot = el().w(POPOVER_MENU_ICON_SLOT_WIDTH_DIP).h(14.0).center();
                item_row = item_row
                    .child(check_slot)
                    .child(
                        text(label.as_str())
                            .font(TextStyle::new(
                                POPOVER_MENU_FONT_SIZE_DIP,
                                FONT_WEIGHT_MEDIUM,
                            ))
                            .color(ink)
                            .motion(Spring::NONE)
                            .truncate()
                            .shrink(),
                    )
                    .child(spacer())
                    .child(
                        el().size(MENU_SHORTCUT_KEYCAP_W_DIP, MENU_SHORTCUT_KEYCAP_H_DIP)
                            .center()
                            .child(
                                icon(&MacIcon::CHEVRON_RIGHT, 11.0)
                                    .color(chevron_ink)
                                    .motion(Spring::NONE),
                            ),
                    );

                list = list.child(item_row);
            }
        }
    }

    let _ = muted;
    list
}

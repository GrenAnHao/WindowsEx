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
        let mut win_grid = row().key("menu-shortcut-grid").gap(1.0).center_y().pr(2.0);
        let style = TextStyle::new(POPOVER_MENU_SHORTCUT_FONT_SIZE_DIP, FONT_WEIGHT_MEDIUM)
            .features("'tnum' 1");
        for (tok_idx, token) in shortcut.split('+').enumerate() {
            if tok_idx > 0 {
                win_grid = win_grid.child(
                    text("+")
                        .font(style)
                        .color(color.alpha(color.a * 0.72))
                        .motion(Spring::NONE),
                );
            }
            win_grid = win_grid.child(
                text(token).font(style).color(color).motion(Spring::NONE),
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

struct MenuRowPalette {
    primary: Color,
    secondary: Color,
    shortcut_fg: Color,
    disabled_fg: Color,
    hover_key_blue: Color,
    sep_color: Color,
    dark: bool,
    reduce_transparency: bool,
}

#[derive(Clone, Copy)]
struct MenuListContext {
    is_submenu_card: bool,
    key_prefix: &'static str,
    hovered_index: Option<usize>,
    open_submenu_index: Option<usize>,
    option_alt_held: bool,
    has_check_gutter: bool,
}

fn render_menu_header_row(
    idx: usize,
    header: &str,
    is_submenu_card: bool,
    has_check_gutter: bool,
    secondary: Color,
) -> El {
    let hdr_prefix = if is_submenu_card {
        "popover-subhdr-"
    } else {
        "popover-header-"
    };
    let lead_pad = if has_check_gutter {
        6.0 + POPOVER_MENU_ICON_SLOT_WIDTH_DIP + 4.0
    } else {
        10.0
    };
    row()
        .key(format!("{hdr_prefix}{idx}"))
        .w_full()
        .h(POPOVER_MENU_HEADER_HEIGHT_DIP)
        .pl(lead_pad)
        .pr(10.0)
        .center_y()
        .child(
            text(header)
                .font(TextStyle::new(POPOVER_MENU_FONT_SIZE_DIP, FONT_WEIGHT_BOLD))
                .color(secondary),
        )
}

fn render_menu_separator_row(idx: usize, is_submenu_card: bool, sep_color: Color) -> El {
    let sep_prefix = if is_submenu_card {
        "popover-subsep-"
    } else {
        "popover-sep-"
    };
    row()
        .key(format!("{sep_prefix}{idx}"))
        .w_full()
        .h(POPOVER_MENU_SEPARATOR_SLOT_HEIGHT_DIP)
        .px(MENU_SEPARATOR_INSET_X_DIP)
        .center_y()
        .child(el().w_full().h(1.0).fill(sep_color))
}

fn attach_menu_action_handlers(
    item_row: El,
    idx: usize,
    is_submenu_card: bool,
    action_id: String,
    label: &str,
) -> El {
    item_row
        .role("menuitem")
        .label(label)
        .hit()
        .on_press(move |state: &mut PopoverState, tx: &mut Tx| {
            state.begin_menu_confirm_flash(action_id.clone());
            tx.wake_after(Duration::ZERO);
        })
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
}

fn render_menu_action_row(
    idx: usize,
    item: &PopoverMenuItem,
    flash: Option<(&str, MenuConfirmFlashPhase)>,
    palette: &MenuRowPalette,
    ctx: MenuListContext,
) -> El {
    let PopoverMenuItem::Action {
        id,
        label,
        shortcut,
        checked,
        destructive,
        enabled,
        alt_id,
        alt_label,
        alt_destructive,
    } = item
    else {
        unreachable!("render_menu_action_row expects Action");
    };

    let effective_id = if ctx.option_alt_held {
        alt_id.as_deref().unwrap_or(id.as_str())
    } else {
        id.as_str()
    };
    let effective_label = if ctx.option_alt_held {
        alt_label.as_deref().unwrap_or(label.as_str())
    } else {
        label.as_str()
    };
    let effective_destructive = if ctx.option_alt_held {
        alt_destructive.unwrap_or(*destructive)
    } else {
        *destructive
    };

    let flash_match = flash
        .filter(|(fid, _)| *fid == effective_id || *fid == id.as_str())
        .map(|(_, p)| p);
    let drag_hovered = *enabled && flash.is_none() && ctx.hovered_index == Some(idx);
    let row_highlighted = matches!(
        flash_match,
        Some(MenuConfirmFlashPhase::On | MenuConfirmFlashPhase::FadeOut)
    ) || drag_hovered;
    let row_fill = if row_highlighted {
        palette.hover_key_blue
    } else {
        Color::TRANSPARENT
    };

    let ink = if !enabled {
        palette.disabled_fg
    } else if row_highlighted {
        Color::WHITE
    } else if effective_destructive {
        destructive_red_for(palette.dark)
    } else {
        palette.primary
    };
    let shortcut_ink = if !enabled {
        palette.disabled_fg
    } else if row_highlighted {
        Color::WHITE.alpha(0.92)
    } else {
        palette.shortcut_fg
    };

    let safe_key_id = id.replace('/', "_");
    let row_px = if ctx.has_check_gutter { 6.0 } else { 10.0 };
    let mut item_row = row()
        .key(format!("{}{safe_key_id}", ctx.key_prefix))
        .role("menuitem")
        .label(effective_label.to_string())
        .w_full()
        .h(POPOVER_MENU_ROW_HEIGHT_DIP)
        .px(row_px)
        .gap(4.0)
        .center_y()
        .radius(POPOVER_MENU_ROW_RADIUS_DIP)
        .continuous_corners()
        .motion(Spring::NONE)
        .fill(row_fill);

    if *enabled && flash.is_none() {
        item_row = attach_menu_action_handlers(
            item_row,
            idx,
            ctx.is_submenu_card,
            effective_id.to_string(),
            effective_label,
        );
    }

    if ctx.has_check_gutter {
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
    }
    item_row = item_row
        .child(
            text(effective_label)
                .font(TextStyle::new(
                    POPOVER_MENU_FONT_SIZE_DIP,
                    if effective_destructive { 540.0 } else { FONT_WEIGHT_MEDIUM },
                ))
                .color(ink)
                .motion(Spring::NONE)
                .truncate()
                .shrink(),
        )
        .child(spacer());

    if let Some(sc) = shortcut {
        item_row = item_row.child(render_menu_shortcut_grid(sc.as_str(), shortcut_ink));
    }

    item_row
}

fn render_menu_submenu_row(
    idx: usize,
    id: &str,
    label: &str,
    enabled: bool,
    flash: Option<(&str, MenuConfirmFlashPhase)>,
    palette: &MenuRowPalette,
    ctx: MenuListContext,
) -> El {
    let is_open_parent = !ctx.is_submenu_card && ctx.open_submenu_index == Some(idx);
    let drag_hovered = enabled && flash.is_none() && ctx.hovered_index == Some(idx);
    let row_fill = if drag_hovered {
        palette.hover_key_blue
    } else if is_open_parent {
        menu_submenu_parent_active_bg(palette.dark, palette.reduce_transparency)
    } else {
        Color::TRANSPARENT
    };

    let ink = if !enabled {
        palette.disabled_fg
    } else if drag_hovered {
        Color::WHITE
    } else {
        palette.primary
    };
    let chevron_ink = if !enabled {
        palette.disabled_fg
    } else if drag_hovered {
        Color::WHITE
    } else {
        palette.shortcut_fg
    };

    let safe_key_id = id.replace('/', "_");
    let row_px = if ctx.has_check_gutter { 6.0 } else { 10.0 };
    let mut item_row = row()
        .key(format!("{}{safe_key_id}", ctx.key_prefix))
        .role("menuitem")
        .label(label.to_string())
        .w_full()
        .h(POPOVER_MENU_ROW_HEIGHT_DIP)
        .px(row_px)
        .gap(4.0)
        .center_y()
        .radius(POPOVER_MENU_ROW_RADIUS_DIP)
        .continuous_corners()
        .motion(Spring::NONE)
        .fill(row_fill);

    if enabled && flash.is_none() && !ctx.is_submenu_card {
        item_row = item_row
            .role("menuitem")
            .label(label.to_string())
            .hit()
            .on_press(move |state: &mut PopoverState, tx: &mut Tx| {
                state.hovered_menu_index = Some(idx);
                state.open_submenu(idx);
                tx.instant();
            })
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
            });
    }

    if ctx.has_check_gutter {
        let check_slot = el().w(POPOVER_MENU_ICON_SLOT_WIDTH_DIP).h(14.0).center();
        item_row = item_row.child(check_slot);
    }
    item_row
        .child(
            text(label)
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
        )
}

fn render_menu_list(
    title: Option<&str>,
    items: &[PopoverMenuItem],
    dark: bool,
    flash: Option<(&str, MenuConfirmFlashPhase)>,
    option_alt_held: bool,
    target: MenuCardTarget,
    list_key: &'static str,
) -> El {
    let muted = fg_muted(dark);
    let (is_submenu_card, hovered_index, open_submenu_index, reduce_transparency) = match target {
        MenuCardTarget::Parent {
            open_submenu_index,
            hovered_index,
            reduce_transparency,
        } => (false, hovered_index, open_submenu_index, reduce_transparency),
        MenuCardTarget::Submenu { hovered_index } => (true, hovered_index, None, false),
    };
    let palette = MenuRowPalette {
        primary: fg_primary(dark),
        secondary: fg_secondary(dark),
        shortcut_fg: popover_shortcut_fg(dark),
        disabled_fg: fg_disabled(dark),
        hover_key_blue: menu_hover_key_blue(),
        sep_color: popover_separator(dark),
        dark,
        reduce_transparency,
    };
    let has_check_gutter = items
        .iter()
        .any(|it| matches!(it, PopoverMenuItem::Action { checked: true, .. }));
    let ctx = MenuListContext {
        is_submenu_card,
        key_prefix: if is_submenu_card {
            "popover-subitem-"
        } else {
            "popover-item-"
        },
        hovered_index,
        open_submenu_index,
        option_alt_held,
        has_check_gutter,
    };

    let mut list = col()
        .key(list_key)
        .w_full()
        .h_full()
        .padding(POPOVER_MENU_PADDING_DIP)
        .gap(POPOVER_MENU_ITEM_GAP_DIP)
        .hover_motion_within(Anim::INSTANT, Anim::INSTANT);

    if let Some(title_text) = title {
        let title_pl = if has_check_gutter {
            6.0 + POPOVER_MENU_ICON_SLOT_WIDTH_DIP + 4.0
        } else {
            10.0
        };
        list = list.child(
            row()
                .key("popover-menu-title")
                .w_full()
                .h(POPOVER_MENU_TITLE_HEIGHT_DIP)
                .pl(title_pl)
                .pr(10.0)
                .center_y()
                .child(
                    text(title_text)
                        .font(TextStyle::new(POPOVER_MENU_FONT_SIZE_DIP, FONT_WEIGHT_BOLD))
                        .color(palette.secondary),
                ),
        );
    }

    for (idx, item) in items.iter().enumerate() {
        let child = match item {
            PopoverMenuItem::Header(header) => render_menu_header_row(
                idx,
                header.as_str(),
                is_submenu_card,
                has_check_gutter,
                palette.secondary,
            ),
            PopoverMenuItem::Separator => {
                render_menu_separator_row(idx, is_submenu_card, palette.sep_color)
            }
            PopoverMenuItem::Action { .. } => {
                render_menu_action_row(idx, item, flash, &palette, ctx)
            }
            PopoverMenuItem::Submenu {
                id, label, enabled, ..
            } => render_menu_submenu_row(
                idx,
                id.as_str(),
                label.as_str(),
                *enabled,
                flash,
                &palette,
                ctx,
            ),
        };
        list = list.child(child);
    }

    let _ = muted;
    list
}

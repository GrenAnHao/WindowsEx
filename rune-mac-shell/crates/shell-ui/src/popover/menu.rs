use std::time::Duration;

use macos_kit::icons::MacIcon;
use macos_kit::overlays::menu::MENU_HOVER_KEY_BLUE_HEX;
use macos_kit::tokens::typography::{FONT_WEIGHT_BOLD, FONT_WEIGHT_MEDIUM};
use rune::{Anim, Color, El, Spring, TextStyle, Tx, col, el, icon, row, spacer, text};

use crate::colors::{
    destructive_red_for, fg_disabled, fg_muted, fg_primary, fg_secondary, popover_separator,
    popover_shortcut_fg, srgb_rgba,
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

pub(super) fn menu_body(
    title: Option<&str>,
    items: &[PopoverMenuItem],
    dark: bool,
    flash: Option<(&str, MenuConfirmFlashPhase)>,
    option_alt_held: bool,
    hovered_menu_index: Option<usize>,
) -> El {
    let primary = fg_primary(dark);
    let secondary = fg_secondary(dark);
    let muted = fg_muted(dark);
    let shortcut_fg = popover_shortcut_fg(dark);
    let disabled_fg = fg_disabled(dark);
    let hover_key_blue = menu_hover_key_blue();
    let sep_color = popover_separator(dark);

    let mut list = col()
        .key("popover-menu-list")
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
                list = list.child(
                    row()
                        .key(format!("popover-header-{idx}"))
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
                list = list.child(
                    row()
                        .key(format!("popover-sep-{idx}"))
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
                let drag_hovered = *enabled && flash.is_none() && hovered_menu_index == Some(idx);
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
                    .key(format!("popover-item-{safe_key_id}"))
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
                            if hovered {
                                if state.hovered_menu_index != Some(idx) {
                                    state.hovered_menu_index = Some(idx);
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
        }
    }

    let _ = muted;
    list
}

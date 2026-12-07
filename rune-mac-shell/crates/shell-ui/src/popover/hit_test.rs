use crate::tokens::{
    POPOVER_MENU_HEADER_HEIGHT_DIP, POPOVER_MENU_ITEM_GAP_DIP, POPOVER_MENU_PADDING_DIP,
    POPOVER_MENU_ROW_HEIGHT_DIP, POPOVER_MENU_SEPARATOR_SLOT_HEIGHT_DIP,
    POPOVER_MENU_TITLE_HEIGHT_DIP, WINDOW_FAN_MAX_CARDS,
};

use super::layout::compute_menu_submenu_layout_dip;
use super::model::{MenuItemHit, MenuSubmenuSide, PopoverContent, PopoverMenuItem};
use super::window_fan::WindowFanCardHit;
use super::window_fan_layout::{
    compute_window_fan_arc_layout, hit_test_arc_card, pose_bounding_rect,
};

/// Pure hit-testing helper for [`PopoverContent::WindowFan`] arc-fanned card geometry
/// (in stage-local DIPs) accounting for active hover lifts and top z-order card.
pub(crate) fn hit_test_window_fan_card_with_motion(
    content: &PopoverContent,
    lifts: &[f32],
    top_idx: Option<usize>,
    x_dip: f32,
    y_dip: f32,
) -> Option<WindowFanCardHit> {
    let PopoverContent::WindowFan { windows, .. } = content else {
        return None;
    };
    let visible = &windows[..windows.len().min(WINDOW_FAN_MAX_CARDS)];
    if visible.is_empty() {
        return None;
    }
    let layout = compute_window_fan_arc_layout(visible);
    let (idx, pose) = hit_test_arc_card(&layout, lifts, top_idx, x_dip, y_dip)?;
    let card = &visible[idx];
    Some(WindowFanCardHit {
        index: idx,
        hwnd: card.hwnd,
        is_active: card.is_active,
        is_minimized: card.is_minimized,
        rect_dip: pose_bounding_rect(&pose),
    })
}

/// Pure hit-testing helper for resting [`PopoverContent::WindowFan`] card geometry (in stage-local DIPs).
pub fn hit_test_window_fan_card_at(
    content: &PopoverContent,
    x_dip: f32,
    y_dip: f32,
) -> Option<WindowFanCardHit> {
    hit_test_window_fan_card_with_motion(content, &[], None, x_dip, y_dip)
}

fn hit_test_menu_slice(
    title: Option<&str>,
    items: &[PopoverMenuItem],
    menu_w: f32,
    x_dip: f32,
    y_dip: f32,
    option_alt_held: bool,
    submenu_parent_index: Option<usize>,
) -> Option<MenuItemHit> {
    let inner_x0 = POPOVER_MENU_PADDING_DIP;
    let inner_x1 = (menu_w - POPOVER_MENU_PADDING_DIP).max(inner_x0);
    if x_dip < inner_x0 || x_dip > inner_x1 {
        return None;
    }

    let mut cur_y = POPOVER_MENU_PADDING_DIP;
    if title.is_some() {
        cur_y += POPOVER_MENU_TITLE_HEIGHT_DIP + POPOVER_MENU_ITEM_GAP_DIP;
    }

    for (idx, item) in items.iter().enumerate() {
        let row_h = match item {
            PopoverMenuItem::Action { .. } | PopoverMenuItem::Submenu { .. } => {
                POPOVER_MENU_ROW_HEIGHT_DIP
            }
            PopoverMenuItem::Header(_) => POPOVER_MENU_HEADER_HEIGHT_DIP,
            PopoverMenuItem::Separator => POPOVER_MENU_SEPARATOR_SLOT_HEIGHT_DIP,
        };
        if y_dip >= cur_y && y_dip <= cur_y + row_h {
            match item {
                PopoverMenuItem::Action { enabled, .. } => {
                    let id = item
                        .effective_id(option_alt_held)
                        .unwrap_or_default()
                        .to_string();
                    let destructive = item.effective_destructive(option_alt_held);
                    return Some(MenuItemHit {
                        index: idx,
                        id,
                        enabled: *enabled,
                        destructive,
                        rect_dip: [inner_x0, cur_y, inner_x1 - inner_x0, row_h],
                        is_submenu: false,
                        submenu_parent_index,
                    });
                }
                PopoverMenuItem::Submenu { id, enabled, .. } => {
                    return Some(MenuItemHit {
                        index: idx,
                        id: id.clone(),
                        enabled: *enabled,
                        destructive: false,
                        rect_dip: [inner_x0, cur_y, inner_x1 - inner_x0, row_h],
                        is_submenu: true,
                        submenu_parent_index,
                    });
                }
                PopoverMenuItem::Header(_) | PopoverMenuItem::Separator => {}
            }
        }
        cur_y += row_h + POPOVER_MENU_ITEM_GAP_DIP;
    }
    None
}

/// Pure hit-testing helper for Press-Drag-Release over a [`PopoverContent::Menu`] surface.
/// Returns `Some(MenuItemHit)` when `(x_dip, y_dip)` falls over an [`PopoverMenuItem::Action`] or
/// [`PopoverMenuItem::Submenu`] row (including disabled rows, with `enabled: false`).
pub fn hit_test_menu_item_at(
    content: &PopoverContent,
    x_dip: f32,
    y_dip: f32,
    option_alt_held: bool,
) -> Option<MenuItemHit> {
    hit_test_menu_with_submenu_at(
        content,
        None,
        MenuSubmenuSide::Right,
        x_dip,
        y_dip,
        option_alt_held,
    )
}

/// Submenu-aware menu hit-testing helper testing an open cascading submenu card first (if any),
/// then falling back to the parent menu card, returning row coordinates in card-group DIPs.
pub fn hit_test_menu_with_submenu_at(
    content: &PopoverContent,
    open_submenu_index: Option<usize>,
    side: MenuSubmenuSide,
    x_dip: f32,
    y_dip: f32,
    option_alt_held: bool,
) -> Option<MenuItemHit> {
    let PopoverContent::Menu { title, items } = content else {
        return None;
    };
    let layout = compute_menu_submenu_layout_dip(content, open_submenu_index, side)?;

    if let (Some(sub_idx), Some(sr)) = (open_submenu_index, layout.submenu_rect)
        && x_dip >= sr[0]
        && x_dip <= sr[0] + sr[2]
        && y_dip >= sr[1]
        && y_dip <= sr[1] + sr[3]
        && let Some(PopoverMenuItem::Submenu {
            items: sub_items,
            enabled: true,
            ..
        }) = items.get(sub_idx)
        && let Some(mut hit) = hit_test_menu_slice(
            None,
            sub_items,
            sr[2],
            x_dip - sr[0],
            y_dip - sr[1],
            option_alt_held,
            Some(sub_idx),
        )
    {
        hit.rect_dip[0] += sr[0];
        hit.rect_dip[1] += sr[1];
        return Some(hit);
    }

    let pr = layout.parent_rect;
    if x_dip >= pr[0] && x_dip <= pr[0] + pr[2] && y_dip >= pr[1] && y_dip <= pr[1] + pr[3]
        && let Some(mut hit) = hit_test_menu_slice(
            title.as_deref(),
            items,
            pr[2],
            x_dip - pr[0],
            y_dip - pr[1],
            option_alt_held,
            None,
        )
    {
        hit.rect_dip[0] += pr[0];
        hit.rect_dip[1] += pr[1];
        return Some(hit);
    }

    None
}

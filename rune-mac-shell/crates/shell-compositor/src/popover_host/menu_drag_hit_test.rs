//! Cross-surface press-drag-release hit-testing across `MenuBar` and `PopoverWindow`.

use crate::hit_test::RectPx;
use crate::window_style::get_hwnd_dpi_scale;

use super::dismiss_tracker::get_window_rect_px;
use super::placement::sanitize_dpi_scale;

/// Result of cross-surface press-drag-release hit-testing across `MenuBar` and an open
/// `PopoverWindow` using physical screen coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MenuDragTarget {
    /// Cursor lies inside `MenuBar` bounds.
    MenuBar {
        client_px: (i32, i32),
        client_dip: (f32, f32),
    },
    /// Cursor lies inside the open `PopoverWindow` bounds.
    Popover {
        client_px: (i32, i32),
        client_dip: (f32, f32),
    },
    /// Cursor lies outside both `MenuBar` and `PopoverWindow`.
    Outside,
}

/// Pure rect hit-test mapping physical screen `(screen_x, screen_y)` onto `MenuBar` or
/// `PopoverWindow` local physical pixels and DIPs.
///
/// Always checks `menubar_rect_px` before `popover_rect_px` so an expanded `PopoverWindow`'s
/// `HTTRANSPARENT` top shadow margin overlapping `MenuBar` never steals MenuBar hits.
pub fn hit_test_menubar_and_popover_rects(
    screen_x: i32,
    screen_y: i32,
    menubar_rect_px: Option<(RectPx, f32)>,
    popover_rect_px: Option<(RectPx, f32)>,
) -> MenuDragTarget {
    if let Some((rc, scale)) = menubar_rect_px
        && rc.contains(screen_x, screen_y)
    {
        let s = sanitize_dpi_scale(scale);
        let cx = screen_x - rc.left;
        let cy = screen_y - rc.top;
        return MenuDragTarget::MenuBar {
            client_px: (cx, cy),
            client_dip: (cx as f32 / s, cy as f32 / s),
        };
    }
    if let Some((rc, scale)) = popover_rect_px
        && rc.contains(screen_x, screen_y)
    {
        let s = sanitize_dpi_scale(scale);
        let cx = screen_x - rc.left;
        let cy = screen_y - rc.top;
        return MenuDragTarget::Popover {
            client_px: (cx, cy),
            client_dip: (cx as f32 / s, cy as f32 / s),
        };
    }
    MenuDragTarget::Outside
}

/// Queries live `GetWindowRect` and DPI scales for `menubar_hwnd` and `popover_hwnd` and
/// hit-tests physical screen `(screen_x, screen_y)` across both surfaces.
pub fn hit_test_menubar_and_popover_screen_pt(
    screen_x: i32,
    screen_y: i32,
    menubar_hwnd: isize,
    popover_hwnd: isize,
) -> MenuDragTarget {
    let popover_info =
        get_window_rect_px(popover_hwnd).map(|rc| (rc, get_hwnd_dpi_scale(popover_hwnd)));
    let menubar_info =
        get_window_rect_px(menubar_hwnd).map(|rc| (rc, get_hwnd_dpi_scale(menubar_hwnd)));
    hit_test_menubar_and_popover_rects(screen_x, screen_y, menubar_info, popover_info)
}

/// Queries live `GetWindowRect` and DPI scales for `menubar_hwnd` and `popover_hwnd`, checking
/// `menubar_hwnd` first and classifying hits on `popover_hwnd` as [`MenuDragTarget::Popover`]
/// only when `(screen_x, screen_y)` lies inside `popover_card_rect_px` (or `popover_win_rect`
/// when `None`), with `client_px`/`client_dip` computed relative to `popover_hwnd`'s outer window
/// origin.
pub fn hit_test_menubar_and_popover_with_card_px(
    screen_x: i32,
    screen_y: i32,
    menubar_hwnd: isize,
    popover_hwnd: isize,
    popover_card_rect_px: Option<RectPx>,
) -> MenuDragTarget {
    match popover_card_rect_px {
        Some(rect) => hit_test_menubar_and_popover_with_cards_px(
            screen_x,
            screen_y,
            menubar_hwnd,
            popover_hwnd,
            &[rect],
        ),
        None => hit_test_menubar_and_popover_with_cards_px(
            screen_x,
            screen_y,
            menubar_hwnd,
            popover_hwnd,
            &[],
        ),
    }
}

/// Multi-card variant of [`hit_test_menubar_and_popover_with_card_px`] supporting cascading submenus
/// (accepts `screen_x, screen_y` inside any rectangle in `popover_card_rects_px`, or the full
/// `popover_hwnd` window rect when empty).
pub fn hit_test_menubar_and_popover_with_cards_px(
    screen_x: i32,
    screen_y: i32,
    menubar_hwnd: isize,
    popover_hwnd: isize,
    popover_card_rects_px: &[RectPx],
) -> MenuDragTarget {
    if let Some(bar_rc) = get_window_rect_px(menubar_hwnd)
        && bar_rc.contains(screen_x, screen_y)
    {
        let s = sanitize_dpi_scale(get_hwnd_dpi_scale(menubar_hwnd));
        let cx = screen_x - bar_rc.left;
        let cy = screen_y - bar_rc.top;
        return MenuDragTarget::MenuBar {
            client_px: (cx, cy),
            client_dip: (cx as f32 / s, cy as f32 / s),
        };
    }
    if let Some(pop_win_rc) = get_window_rect_px(popover_hwnd) {
        let hit = if popover_card_rects_px.is_empty() {
            pop_win_rc.contains(screen_x, screen_y)
        } else {
            popover_card_rects_px
                .iter()
                .any(|rc| rc.contains(screen_x, screen_y))
        };
        if hit {
            let s = sanitize_dpi_scale(get_hwnd_dpi_scale(popover_hwnd));
            let cx = screen_x - pop_win_rc.left;
            let cy = screen_y - pop_win_rc.top;
            return MenuDragTarget::Popover {
                client_px: (cx, cy),
                client_dip: (cx as f32 / s, cy as f32 / s),
            };
        }
    }
    MenuDragTarget::Outside
}

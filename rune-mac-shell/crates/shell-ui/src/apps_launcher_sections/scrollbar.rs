use std::sync::atomic::Ordering;

use macos_kit::containers::scroll::{
    SCROLLBAR_MIN_THUMB_DIP, SCROLLBAR_THUMB_EXPANDED_WIDTH_DIP,
};
use macos_kit::tokens::sizes::{
    CAPSULE_RADIUS_DIP, SCROLLBAR_INSET_DIP, SCROLLBAR_THUMB_REST_WIDTH_DIP,
};
use rune::{Color, Drag, El, Phase, ScrollPos, Tx, el};

use crate::tokens::{
    APPS_LAUNCHER_GRID_COLUMNS, APPS_LAUNCHER_PADDING_DIP, APPS_LAUNCHER_SCROLLBAR_GUTTER_DIP,
    APPS_LAUNCHER_TILE_GAP_DIP, APPS_LAUNCHER_TILE_HEIGHT_DIP, APPS_LAUNCHER_WIDTH_DIP,
};

use super::state::AppsLauncherState;
use super::{APPS_LAUNCHER_SCROLL_KEY, scrollbar_thumb_tint_spring};

#[inline]
pub(super) fn first_visible_item_index_for_offset(scroll_y: f32) -> usize {
    let row_pitch = APPS_LAUNCHER_TILE_HEIGHT_DIP + APPS_LAUNCHER_TILE_GAP_DIP;
    if row_pitch <= 0.0 || !scroll_y.is_finite() {
        return 0;
    }
    let first_row = (scroll_y / row_pitch).floor().max(0.0) as usize;
    first_row.saturating_mul(APPS_LAUNCHER_GRID_COLUMNS)
}

#[inline]
pub(super) fn scrollbar_thumb_color(dark: bool, hovered: bool, dragging: bool) -> Color {
    if dark {
        let a = if dragging {
            0.72
        } else if hovered {
            0.54
        } else {
            0.32
        };
        Color::WHITE.alpha(a)
    } else {
        let a = if dragging {
            0.62
        } else if hovered {
            0.46
        } else {
            0.28
        };
        Color::BLACK.alpha(a)
    }
}

#[inline]
pub(super) fn scrollbar_track_color(dark: bool, active: bool) -> Color {
    if !active {
        Color::TRANSPARENT
    } else if dark {
        Color::WHITE.alpha(0.07)
    } else {
        Color::BLACK.alpha(0.06)
    }
}

/// Computes `(thumb_top_dip, thumb_height_dip, travel_span_dip)` inside the vertical scrollbar
/// track for `pos`, returning `None` when the content fits without overflowing.
pub(super) fn compute_scrollbar_thumb_metrics(
    pos: ScrollPos,
    pad_y: f32,
    min_thumb_h: f32,
) -> Option<(f32, f32, f32)> {
    let max_scroll = pos.max[1];
    let viewport_h = if pos.drawn[1] > 1.0 {
        pos.drawn[1]
    } else {
        pos.viewport[1]
    };
    if !max_scroll.is_finite()
        || !viewport_h.is_finite()
        || max_scroll <= 0.5
        || viewport_h <= pad_y * 2.0 + 4.0
    {
        return None;
    }
    let track_len = (viewport_h - pad_y * 2.0).max(1.0);
    let content_h = (viewport_h + max_scroll).max(viewport_h);
    let thumb_h =
        ((viewport_h / content_h) * track_len).clamp(min_thumb_h.min(track_len), track_len);
    let travel = (track_len - thumb_h).max(0.0);
    let progress = (pos.offset[1] / max_scroll).clamp(0.0, 1.0);
    let thumb_top = pad_y + progress * travel;
    Some((thumb_top, thumb_h, travel))
}

#[inline]
pub(super) fn scrollbar_thumb_rect_for(top: f32, height: f32, active: bool) -> [f32; 4] {
    let w = if active {
        SCROLLBAR_THUMB_EXPANDED_WIDTH_DIP
    } else {
        SCROLLBAR_THUMB_REST_WIDTH_DIP
    };
    let x = (APPS_LAUNCHER_SCROLLBAR_GUTTER_DIP - SCROLLBAR_INSET_DIP - w).max(0.0);
    [x, top, w, height]
}

pub(super) fn build_scrollbar_track(s: &AppsLauncherState) -> El {
    let thumb_tint_spring = scrollbar_thumb_tint_spring(s.reduce_motion);
    let track_x = APPS_LAUNCHER_WIDTH_DIP
        - APPS_LAUNCHER_PADDING_DIP * 2.0
        - APPS_LAUNCHER_SCROLLBAR_GUTTER_DIP;
    el().key("apps-launcher-scrollbar-track")
        .absolute(track_x, 0.0)
        .w(APPS_LAUNCHER_SCROLLBAR_GUTTER_DIP)
        .h_full()
        .radius(APPS_LAUNCHER_SCROLLBAR_GUTTER_DIP * 0.5)
        .live_fill(s.scrollbar_track_fill.smooth(thumb_tint_spring))
        .live_opacity(&s.scrollbar_opacity)
        .wheel_scrolls(APPS_LAUNCHER_SCROLL_KEY)
        .hit()
        .on_hover_change(|state: &mut AppsLauncherState, inside: bool, tx: &mut Tx| {
            tx.live_only();
            state.scrollbar_hovered.store(inside, Ordering::Relaxed);
            state.sync_scrollbar_visuals(false);
        })
        .on_drag(|state: &mut AppsLauncherState, d: &mut Drag, tx: &mut Tx| {
            tx.live_only();
            let pos = state.effective_scroll_pos();
            let Some((thumb_top, thumb_h, travel)) =
                compute_scrollbar_thumb_metrics(pos, SCROLLBAR_INSET_DIP, SCROLLBAR_MIN_THUMB_DIP)
            else {
                state.scrollbar_dragging.store(false, Ordering::Relaxed);
                return;
            };
            match d.phase {
                Phase::Down => {
                    state.scrollbar_dragging.store(true, Ordering::Relaxed);
                    state.context_menu_app_id = None;
                    let on_thumb =
                        d.y >= thumb_top - 6.0 && d.y <= thumb_top + thumb_h + 6.0;
                    if on_thumb {
                        state.scrollbar_grab_y_dip = (d.y - thumb_top).clamp(0.0, thumb_h);
                        state.sync_scrollbar_visuals(false);
                        return;
                    }
                    state.scrollbar_grab_y_dip = thumb_h * 0.5;
                    let target_top = (d.y - state.scrollbar_grab_y_dip)
                        .clamp(SCROLLBAR_INSET_DIP, SCROLLBAR_INSET_DIP + travel);
                    let frac = if travel > 0.0 {
                        ((target_top - SCROLLBAR_INSET_DIP) / travel).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let target_y = frac * pos.max[1];
                    state.scroll_offset_y = target_y;
                    tx.scroll_bar_to(APPS_LAUNCHER_SCROLL_KEY, 0.0, target_y);
                    state.sync_scrollbar_visuals(false);
                }
                Phase::Move => {
                    if !state.scrollbar_dragging.load(Ordering::Relaxed) {
                        return;
                    }
                    let target_top = (d.y - state.scrollbar_grab_y_dip)
                        .clamp(SCROLLBAR_INSET_DIP, SCROLLBAR_INSET_DIP + travel);
                    let frac = if travel > 0.0 {
                        ((target_top - SCROLLBAR_INSET_DIP) / travel).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let target_y = frac * pos.max[1];
                    state.scroll_offset_y = target_y;
                    tx.scroll_bar_to(APPS_LAUNCHER_SCROLL_KEY, 0.0, target_y);
                }
                Phase::Up => {
                    state.scrollbar_dragging.store(false, Ordering::Relaxed);
                    state.sync_scrollbar_visuals(false);
                }
            }
        })
        .child(
            el().key("apps-launcher-scroll-thumb")
                .absolute(0.0, 0.0)
                .live_rect(&s.scrollbar_thumb_rect)
                .radius(CAPSULE_RADIUS_DIP)
                .live_fill(s.scrollbar_thumb_fill.smooth(thumb_tint_spring)),
        )
}

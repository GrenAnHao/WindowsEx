use std::sync::Arc;
use std::sync::atomic::Ordering;

use macos_kit::containers::scroll::SCROLLBAR_MIN_THUMB_DIP;
use macos_kit::icons::MacIcon;
use macos_kit::tokens::sizes::SCROLLBAR_INSET_DIP;
use macos_optical::{MacosOpticalElExt, SquircleIconSpec};
use rune::{
    Align, Anim, Color, El, Icon, Key, KeyEvent, ScrollFade, ScrollPos, ScrollSpec, Shadow,
    SurfaceFit, TextStyle, Tx, col, el, icon, row, spacer, text, text_input,
};

use crate::appearance::GlassEffectStyle;
use crate::colors::{
    FloatingElevation, GlassMaterialVariant, accent_blue, accent_blue_for,
    apply_floating_elevation_shadow, apply_popover_dual_hairline_bezel_with_accessibility,
    apply_unified_glass_surface, fallback_monogram, fallback_tile_gradient,
};
use crate::i18n::I18nStrings;
use crate::tokens::{
    APPS_LAUNCHER_CHIPS_HEIGHT_DIP, APPS_LAUNCHER_GRID_COLUMNS, APPS_LAUNCHER_HEIGHT_DIP,
    APPS_LAUNCHER_INNER_RADIUS_DIP, APPS_LAUNCHER_MAX_RECENT, APPS_LAUNCHER_PADDING_DIP,
    APPS_LAUNCHER_RECENT_SECTION_HEIGHT_DIP, APPS_LAUNCHER_SCROLLBAR_GUTTER_DIP,
    APPS_LAUNCHER_SEARCH_HEIGHT_DIP, APPS_LAUNCHER_SECTION_HEADER_HEIGHT_DIP,
    APPS_LAUNCHER_TILE_GAP_DIP, APPS_LAUNCHER_TILE_HEIGHT_DIP, APPS_LAUNCHER_TILE_ICON_SIZE_DIP,
    APPS_LAUNCHER_TILE_WIDTH_DIP,
};

use super::APPS_LAUNCHER_SCROLL_KEY;
use super::model::{AppsLauncherCategory, AppsLauncherItem};
use super::palette;
use super::scrollbar::{
    compute_scrollbar_thumb_metrics, first_visible_item_index_for_offset, scrollbar_thumb_rect_for,
};
use super::state::AppsLauncherState;

static LAUNCHER_PIN_ICON: Icon = Icon {
    name: "apps-launcher-pin",
    view: 16.0,
    body: r#"<path d="M5.5 2.5h5l-.8 4.2 2.1 2.1v1.2H8.6v3.5L8 14.5l-.6-1V10H4.2V8.8l2.1-2.1-.8-4.2z" fill="currentColor"/>"#,
};

pub(super) struct LauncherThemeCtx {
    pub(super) dark: bool,
    pub(super) scale: f32,
    pub(super) reduce_transparency: bool,
    pub(super) strings: &'static I18nStrings,
    pub(super) primary: Color,
    pub(super) secondary: Color,
    pub(super) muted: Color,
    pub(super) hover_bg: Color,
    pub(super) sep: Color,
    pub(super) card_well: Color,
    pub(super) card_border: Color,
}

pub(super) fn reveal_selected_row(state: &AppsLauncherState, tx: &mut Tx) {
    let row_idx = state.selected_index / APPS_LAUNCHER_GRID_COLUMNS;
    tx.scroll_into_view_in(APPS_LAUNCHER_SCROLL_KEY, format!("apps-grid-row-{row_idx}"));
}

pub(super) fn launcher_tile_icon(item: &AppsLauncherItem, size_dip: f32, key_prefix: &str) -> El {
    // `apply_squircle_tile` renders the macOS continuous squircle at 88% of its canvas (`r = 0.44`)
    // leaving symmetric shadow headroom around the perimeter. Match fallback monogram tiles to the
    // exact same 88% visual footprint centered inside `size_dip x size_dip` so every tile aligns.
    let visual_sq = (size_dip * 0.88).round();
    let radius = (visual_sq * 10.0 / 44.0).clamp(6.0, 22.0);
    let base = if item.has_icon {
        let icon_el = el()
            .key(format!("{key_prefix}-img-{}", item.id))
            .size(size_dip, size_dip);
        if item.gpu_icon.generation() > 0 {
            icon_el.squircle_icon(
                SquircleIconSpec::new(item.gpu_icon.clone()).with_squircle_mask(true),
            )
        } else {
            icon_el
                .pixels_fit(&item.icon, SurfaceFit::Fit)
                .surface_anchor(Align::Center, Align::Center)
        }
    } else {
        let (top, bottom) = fallback_tile_gradient(&item.id);
        let letter = fallback_monogram(&item.title, &item.id);
        let font_sz = (visual_sq * 0.44).clamp(12.0, 38.0);
        el().key(format!("{key_prefix}-fallback-{}", item.id))
            .size(size_dip, size_dip)
            .center()
            .child(
                el().size(visual_sq, visual_sq)
                    .center()
                    .radius(radius)
                    .continuous_corners()
                    .gradient(top, bottom)
                    .border_gradient(1.0, Color::WHITE.alpha(0.22), Color::WHITE.alpha(0.06))
                    .box_shadow(Shadow::core_animation(
                        0.0,
                        2.0,
                        5.0,
                        Color::BLACK.alpha(0.26),
                    ))
                    .child(
                        text(letter)
                            .font(TextStyle::new(font_sz, 680.0))
                            .color(Color::WHITE.alpha(0.95)),
                    ),
            )
    };
    if item.is_pinned {
        let inset = (size_dip - visual_sq) * 0.5;
        let badge_sz = (size_dip * 0.21).clamp(13.0, 17.0);
        let badge_icon = (badge_sz * 0.62).clamp(8.0, 10.5);
        base.child(
            el().key(format!("{key_prefix}-pinned-dot-{}", item.id))
                .absolute(
                    size_dip - inset - badge_sz + 2.0,
                    (inset - 2.0).max(-1.0),
                )
                .size(badge_sz, badge_sz)
                .center()
                .radius(badge_sz * 0.5)
                .fill(accent_blue().alpha(0.95))
                .border(1.0, Color::WHITE.alpha(0.45))
                .child(icon(&LAUNCHER_PIN_ICON, badge_icon).color(Color::WHITE)),
        )
    } else {
        base
    }
}

pub(super) fn build_search_bar(s: &AppsLauncherState, ctx: &LauncherThemeCtx) -> El {
    let caret_blue = accent_blue_for(ctx.dark);
    let search_input = text_input(&s.query, TextStyle::new(15.0, 460.0).lh(20.0))
        .key("apps-launcher-search-input")
        .label(ctx.strings.apps_launcher_title)
        .single_line()
        .grow(1.0)
        .color(ctx.primary)
        .caret(caret_blue, caret_blue.alpha(0.32))
        .placeholder(ctx.strings.apps_search_placeholder, ctx.muted)
        .on_edit(|state: &mut AppsLauncherState| &mut state.query)
        .on_input_key(
            |state: &mut AppsLauncherState, ev: &KeyEvent, tx: &mut Tx| match ev.key {
                Key::Down => {
                    state.move_down();
                    reveal_selected_row(state, tx);
                    true
                }
                Key::Up => {
                    state.move_up();
                    reveal_selected_row(state, tx);
                    true
                }
                Key::Left if state.query.text.is_empty() => {
                    state.move_left();
                    reveal_selected_row(state, tx);
                    true
                }
                Key::Right if state.query.text.is_empty() => {
                    state.move_right();
                    reveal_selected_row(state, tx);
                    true
                }
                Key::Escape => {
                    if state.context_menu_app_id.is_some() {
                        state.dismiss_tile_context_menu();
                    } else if let Some(cb) = &state.callbacks.on_dismiss {
                        cb();
                    }
                    true
                }
                _ => false,
            },
        )
        .on_input_change(|state: &mut AppsLauncherState, tx: &mut Tx| {
            state.selected_index = 0;
            state.context_menu_app_id = None;
            state.reset_scroll_tracking();
            tx.scroll_to_instant(APPS_LAUNCHER_SCROLL_KEY, 0.0, 0.0);
            state.dispatch_query_or_category_change();
        })
        .on_submit(|state: &mut AppsLauncherState, _tx: &mut Tx| {
            state.activate_selected();
        });

    row()
        .key("apps-launcher-search-bar")
        .w_full()
        .h(APPS_LAUNCHER_SEARCH_HEIGHT_DIP)
        .px(12.0)
        .gap(9.0)
        .center_y()
        .radius(APPS_LAUNCHER_INNER_RADIUS_DIP)
        .continuous_corners()
        .fill(ctx.card_well)
        .border(1.0, ctx.card_border)
        .child(icon(&MacIcon::SEARCH, 16.0).color(ctx.secondary))
        .child(search_input)
}

pub(super) fn build_category_chips_row(s: &AppsLauncherState, ctx: &LauncherThemeCtx) -> El {
    let mut chips_row = row()
        .key("apps-launcher-chips")
        .w_full()
        .h(APPS_LAUNCHER_CHIPS_HEIGHT_DIP)
        .gap(6.0)
        .center_y()
        .hover_motion_within(Anim::INSTANT, Anim::INSTANT);

    for category in AppsLauncherCategory::ALL {
        let active = s.selected_category == category;
        let label = category.label(s.locale);
        let chip = row()
            .key(format!("apps-cat-{}", category.as_str()))
            .role("tab")
            .label(label)
            .h(26.0)
            .px(10.0)
            .center()
            .radius(13.0)
            .fill(if active {
                accent_blue().alpha(0.92)
            } else {
                palette::chip_inactive_bg(ctx.dark)
            })
            .border(
                1.0,
                if active {
                    Color::WHITE.alpha(0.22)
                } else {
                    ctx.card_border
                },
            )
            .hover(if active {
                Color::TRANSPARENT
            } else {
                ctx.hover_bg
            })
            .hit()
            .on_press(move |state: &mut AppsLauncherState, tx: &mut Tx| {
                state.set_category(category);
                tx.scroll_to_instant(APPS_LAUNCHER_SCROLL_KEY, 0.0, 0.0);
            })
            .child(
                text(label)
                    .font(TextStyle::new(11.5, if active { 640.0 } else { 520.0 }))
                    .color(if active { Color::WHITE } else { ctx.secondary }),
            );
        chips_row = chips_row.child(chip);
    }

    chips_row
}

pub(super) fn build_recent_section(s: &AppsLauncherState, ctx: &LauncherThemeCtx) -> El {
    let recent_y_base = APPS_LAUNCHER_PADDING_DIP
        + APPS_LAUNCHER_SEARCH_HEIGHT_DIP
        + 8.0
        + APPS_LAUNCHER_CHIPS_HEIGHT_DIP
        + 8.0;
    let mut recent_tiles = row()
        .key("apps-launcher-recent-row")
        .w_full()
        .h(70.0)
        .gap(APPS_LAUNCHER_TILE_GAP_DIP)
        .hover_motion_within(Anim::INSTANT, Anim::INSTANT);

    for (ridx, item) in s.recent_apps.iter().take(APPS_LAUNCHER_MAX_RECENT).enumerate() {
        let app_id_click = item.id.clone();
        let app_id_sec = item.id.clone();
        let anchor_x = APPS_LAUNCHER_PADDING_DIP
            + (ridx as f32) * (APPS_LAUNCHER_TILE_WIDTH_DIP + APPS_LAUNCHER_TILE_GAP_DIP)
            + 10.0;
        let anchor_y = recent_y_base + 48.0;
        let tile = col()
            .key(format!("apps-recent-tile-{}", item.id))
            .role("button")
            .label(item.title.clone())
            .size(APPS_LAUNCHER_TILE_WIDTH_DIP, 70.0)
            .px(6.0)
            .py(6.0)
            .gap(5.0)
            .center()
            .radius(APPS_LAUNCHER_INNER_RADIUS_DIP)
            .continuous_corners()
            .fill(ctx.card_well)
            .border(1.0, ctx.card_border)
            .hover(ctx.hover_bg)
            .hit()
            .on_press(move |state: &mut AppsLauncherState| {
                state.dismiss_tile_context_menu();
                if let Some(cb) = &state.callbacks.on_launch_app {
                    cb(&app_id_click);
                }
            })
            .on_secondary_press(move |state: &mut AppsLauncherState, _pt, _| {
                state.open_tile_context_menu(app_id_sec.clone(), anchor_x, anchor_y);
            })
            .child(launcher_tile_icon(item, 38.0, "apps-recent"))
            .child(
                text(item.title.as_str())
                    .truncate()
                    .max_w(APPS_LAUNCHER_TILE_WIDTH_DIP - 10.0)
                    .font(TextStyle::new(11.0, 520.0))
                    .color(ctx.primary),
            );
        recent_tiles = recent_tiles.child(tile);
    }

    col()
        .key("apps-launcher-recent-section")
        .w_full()
        .h(APPS_LAUNCHER_RECENT_SECTION_HEIGHT_DIP)
        .gap(4.0)
        .child(
            row()
                .w_full()
                .h(18.0)
                .px(2.0)
                .center_y()
                .child(
                    text(ctx.strings.apps_recent_header)
                        .key("apps-launcher-recent-header")
                        .font(TextStyle::new(11.0, 620.0))
                        .color(ctx.muted),
                ),
        )
        .child(recent_tiles)
        .child(el().w_full().h(1.0).fill(ctx.sep))
}

pub(super) fn build_grid_section_header(
    s: &AppsLauncherState,
    visible_len: usize,
    ctx: &LauncherThemeCtx,
) -> El {
    let grid_title =
        if !s.query.text.trim().is_empty() || s.selected_category == AppsLauncherCategory::All {
            ctx.strings.apps_all_header
        } else {
            s.selected_category.label(s.locale)
        };
    row()
        .key("apps-launcher-grid-header")
        .w_full()
        .h(APPS_LAUNCHER_SECTION_HEADER_HEIGHT_DIP)
        .px(2.0)
        .center_y()
        .child(
            text(grid_title)
                .font(TextStyle::new(11.0, 620.0))
                .color(ctx.muted),
        )
        .child(spacer())
        .child(
            text(visible_len.to_string())
                .key("apps-launcher-grid-count")
                .font(TextStyle::new(11.0, 560.0).features("'tnum' 1"))
                .color(ctx.muted),
        )
}

fn build_grid_tile(
    item: &AppsLauncherItem,
    row_idx: usize,
    col_idx: usize,
    selected: bool,
    grid_top_in_card: f32,
    ctx: &LauncherThemeCtx,
) -> El {
    let global_idx = row_idx * APPS_LAUNCHER_GRID_COLUMNS + col_idx;
    let row_pitch = APPS_LAUNCHER_TILE_HEIGHT_DIP + APPS_LAUNCHER_TILE_GAP_DIP;
    let app_id_click = item.id.clone();
    let app_id_sec = item.id.clone();
    let anchor_x = APPS_LAUNCHER_PADDING_DIP
        + (col_idx as f32) * (APPS_LAUNCHER_TILE_WIDTH_DIP + APPS_LAUNCHER_TILE_GAP_DIP)
        + 12.0;

    col()
        .key(format!("apps-tile-{}", item.id))
        .role("option")
        .label(item.title.clone())
        .size(APPS_LAUNCHER_TILE_WIDTH_DIP, APPS_LAUNCHER_TILE_HEIGHT_DIP)
        .px(6.0)
        .py(7.0)
        .gap(5.0)
        .center()
        .radius(APPS_LAUNCHER_INNER_RADIUS_DIP)
        .continuous_corners()
        .fill(if selected {
            ctx.hover_bg
        } else {
            Color::TRANSPARENT
        })
        .border(
            1.0,
            if selected {
                accent_blue().alpha(0.65)
            } else {
                Color::TRANSPARENT
            },
        )
        .hover(if selected {
            Color::TRANSPARENT
        } else {
            ctx.hover_bg
        })
        .hit()
        .on_press(move |state: &mut AppsLauncherState| {
            state.selected_index = global_idx;
            state.dismiss_tile_context_menu();
            if let Some(cb) = &state.callbacks.on_launch_app {
                cb(&app_id_click);
            }
        })
        .on_secondary_press(move |state: &mut AppsLauncherState, _pt, _| {
            state.selected_index = global_idx;
            let scroll_y = state.current_scroll_offset_y();
            let row_y = (row_idx as f32) * row_pitch - scroll_y;
            let anchor_y = grid_top_in_card + row_y + APPS_LAUNCHER_TILE_HEIGHT_DIP - 18.0;
            state.open_tile_context_menu(app_id_sec.clone(), anchor_x, anchor_y);
        })
        .child(launcher_tile_icon(
            item,
            APPS_LAUNCHER_TILE_ICON_SIZE_DIP,
            "apps-grid",
        ))
        .child(
            text(item.title.as_str())
                .truncate()
                .max_w(APPS_LAUNCHER_TILE_WIDTH_DIP - 10.0)
                .font(TextStyle::new(11.5, 520.0))
                .color(ctx.primary),
        )
}

pub(super) fn build_grid_scroll_viewport(
    s: &AppsLauncherState,
    visible: &[&AppsLauncherItem],
    ctx: &LauncherThemeCtx,
) -> El {
    let viewport_h = s.grid_viewport_height_dip();
    let grid_top_in_card = APPS_LAUNCHER_HEIGHT_DIP - APPS_LAUNCHER_PADDING_DIP - viewport_h;

    let watch_pos = Arc::clone(&s.live_scroll_pos);
    let watch_vis_idx = Arc::clone(&s.last_reported_vis_idx);
    let watch_vis_cb = s.callbacks.on_visible_range_change.clone();
    let watch_hovered = Arc::clone(&s.scrollbar_hovered);
    let watch_dragging = Arc::clone(&s.scrollbar_dragging);
    let watch_thumb_rect = s.scrollbar_thumb_rect.clone();
    let watch_opacity = s.scrollbar_opacity.clone();

    let scroll_viewport = col()
        .key(APPS_LAUNCHER_SCROLL_KEY)
        .w_full()
        .h_full()
        .min_h(0.0)
        .pr(APPS_LAUNCHER_SCROLLBAR_GUTTER_DIP)
        .scroll(ScrollSpec::default())
        .scroll_fade(ScrollFade::feather(18.0))
        .on_wheel(|_state: &mut AppsLauncherState, _ev, tx: &mut Tx| {
            tx.wake_after(std::time::Duration::ZERO);
            false
        })
        .on_scroll_offset(move |pos: ScrollPos| {
            if let Ok(mut slot) = watch_pos.lock() {
                *slot = pos;
            }
            if let Some((top, h, _)) =
                compute_scrollbar_thumb_metrics(pos, SCROLLBAR_INSET_DIP, SCROLLBAR_MIN_THUMB_DIP)
            {
                let active = watch_hovered.load(Ordering::Relaxed)
                    || watch_dragging.load(Ordering::Relaxed);
                watch_thumb_rect.snap(scrollbar_thumb_rect_for(top, h, active));
                watch_opacity.snap(1.0);
            } else {
                watch_opacity.snap(0.0);
                watch_thumb_rect.snap([0.0; 4]);
            }
            let first_idx = first_visible_item_index_for_offset(pos.offset[1]);
            let prev = watch_vis_idx.swap(first_idx, Ordering::Relaxed);
            if first_idx != prev
                && let Some(ref cb) = watch_vis_cb
            {
                cb(first_idx);
            }
        });

    if visible.is_empty() {
        let empty_msg = if s.query.text.trim().is_empty() {
            ctx.strings.apps_empty_category
        } else {
            ctx.strings.apps_empty_search
        };
        return scroll_viewport.child(
            row()
                .key("apps-launcher-empty")
                .w_full()
                .h(viewport_h)
                .center()
                .child(
                    text(empty_msg)
                        .font(TextStyle::new(13.0, 500.0))
                        .color(ctx.muted),
                ),
        );
    }

    let total_rows = visible.len().div_ceil(APPS_LAUNCHER_GRID_COLUMNS);
    let (vis_start, vis_end) = s.compute_virtual_row_window(total_rows);
    let row_stride = APPS_LAUNCHER_TILE_HEIGHT_DIP + APPS_LAUNCHER_TILE_GAP_DIP;
    let mut rows_col = col()
        .key("apps-launcher-grid-rows")
        .w_full()
        .gap(APPS_LAUNCHER_TILE_GAP_DIP)
        .hover_motion_within(Anim::INSTANT, Anim::INSTANT);

    if vis_start > 0 {
        let top_pad_dip = (vis_start as f32) * row_stride - APPS_LAUNCHER_TILE_GAP_DIP;
        rows_col = rows_col.child(el().key("apps-grid-top-spacer").w_full().h(top_pad_dip));
    }

    for row_idx in vis_start..=vis_end {
        let start = row_idx * APPS_LAUNCHER_GRID_COLUMNS;
        let end = (start + APPS_LAUNCHER_GRID_COLUMNS).min(visible.len());
        let mut grid_row = row()
            .key(format!("apps-grid-row-{row_idx}"))
            .w_full()
            .h(APPS_LAUNCHER_TILE_HEIGHT_DIP)
            .gap(APPS_LAUNCHER_TILE_GAP_DIP);

        for (col_idx, item) in visible[start..end].iter().enumerate() {
            let selected =
                s.keyboard_nav_active && (start + col_idx) == s.selected_index;
            grid_row = grid_row.child(build_grid_tile(
                item,
                row_idx,
                col_idx,
                selected,
                grid_top_in_card,
                ctx,
            ));
        }
        rows_col = rows_col.child(grid_row);
    }

    let bottom_rows = total_rows.saturating_sub(vis_end + 1);
    if bottom_rows > 0 {
        let bot_pad_dip = (bottom_rows as f32) * row_stride - APPS_LAUNCHER_TILE_GAP_DIP;
        rows_col = rows_col.child(el().key("apps-grid-bottom-spacer").w_full().h(bot_pad_dip));
    }

    scroll_viewport.child(rows_col.on_layout_tx(
        |state: &mut AppsLauncherState, _rect, tx: &mut Tx| {
            if !state.sync_virtual_row_window() {
                tx.live_only();
            }
        },
    ))
}

pub(super) fn build_tile_context_menu(
    s: &AppsLauncherState,
    target_id: &str,
    ctx: &LauncherThemeCtx,
) -> El {
    let pinned = s.is_app_pinned(target_id);
    let menu_label = if pinned {
        ctx.strings.apps_unpin_from_dock
    } else {
        ctx.strings.apps_pin_to_dock
    };
    let [mx, my] = s.context_menu_anchor_dip;
    let mut menu_shell = apply_floating_elevation_shadow(
        apply_unified_glass_surface(
            row()
                .key("apps-launcher-tile-context-menu")
                .absolute(mx, my)
                .w(176.0)
                .h(36.0)
                .padding(5.0)
                .radius(10.0),
            GlassMaterialVariant::Regular,
            ctx.dark,
            ctx.reduce_transparency,
            s.glass_effect_style,
            s.glass_refraction_strength,
        ),
        FloatingElevation::Popover,
        ctx.dark,
    );
    if ctx.reduce_transparency || s.glass_effect_style != GlassEffectStyle::LiquidGlass {
        menu_shell = apply_popover_dual_hairline_bezel_with_accessibility(
            menu_shell,
            ctx.scale,
            ctx.dark,
            ctx.reduce_transparency,
        );
    }
    menu_shell
    .child(
        row()
            .key("apps-launcher-ctx-pin-toggle")
            .role("menuitem")
            .label(menu_label)
            .w_full()
            .h_full()
            .px(8.0)
            .gap(7.0)
            .center_y()
            .radius(6.0)
            .hover(ctx.hover_bg)
            .hit()
            .on_press(|state: &mut AppsLauncherState| {
                let _ = state.trigger_context_menu_pin_toggle();
            })
            .child(
                icon(&LAUNCHER_PIN_ICON, 13.0)
                    .color(if pinned { ctx.secondary } else { accent_blue() }),
            )
            .child(
                text(menu_label)
                    .font(TextStyle::new(12.5, 560.0))
                    .color(ctx.primary),
            ),
    )
}

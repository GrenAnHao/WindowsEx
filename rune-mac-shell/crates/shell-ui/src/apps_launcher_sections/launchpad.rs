//! Classic macOS-style fullscreen Launchpad view (`7×5` default paged grid) with centered
//! capsule search bar, wheel/keyboard/arrow paging, interactive pagination dots, click-blank
//! dismissal, and right-click Pin/Unpin context menu.

use macos_kit::icons::MacIcon;
use rune::{
    Color, Cx, El, Icon, Key, KeyEvent, TextStyle, Tx, col, el, icon, row, text, text_input,
};

use crate::colors::{
    accent_blue_for, fg_muted, fg_primary, fg_secondary, launchpad_nav_btn_fill,
    launchpad_page_dot_fill, launchpad_scrim_fill, launchpad_search_pill_border,
    launchpad_search_pill_fill, launchpad_tile_hover_fill, popover_card_border, popover_card_fill,
    popover_hover_fill, popover_separator,
};

use super::model::AppsLauncherItem;
use super::sections::{LauncherThemeCtx, build_tile_context_menu, launcher_tile_icon};
use super::state::AppsLauncherState;

static CHEVRON_PREV_ICON: Icon = Icon {
    name: "launchpad-chevron-prev",
    view: 16.0,
    body: r#"<path d="M10.2 3.2L5.4 8l4.8 4.8" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static CHEVRON_NEXT_ICON: Icon = Icon {
    name: "launchpad-chevron-next",
    view: 16.0,
    body: r#"<path d="M5.8 3.2L10.6 8l-4.8 4.8" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

fn build_launchpad_search_pill(
    s: &AppsLauncherState,
    search_w: f32,
    primary: Color,
    muted: Color,
) -> El {
    let dark = s.dark;
    let rt = s.reduce_transparency;
    let strings = s.locale.strings();
    let caret_blue = accent_blue_for(dark);
    let hover_fill = launchpad_tile_hover_fill(dark, rt);

    let field = text_input(&s.query, TextStyle::new(14.0, 480.0).lh(18.0))
        .key("launchpad-search-input")
        .label(strings.apps_launcher_title)
        .single_line()
        .no_focus_ring()
        .grow(1.0)
        .color(primary)
        .caret(caret_blue, caret_blue.alpha(0.32))
        .placeholder(strings.apps_search_placeholder, muted)
        .on_edit(|state: &mut AppsLauncherState| &mut state.query)
        .on_input_key(|state: &mut AppsLauncherState, ev: &KeyEvent, _tx: &mut Tx| match ev.key {
            Key::Escape => {
                if state.context_menu_app_id.is_some() {
                    state.dismiss_tile_context_menu();
                } else if let Some(cb) = &state.callbacks.on_dismiss {
                    cb();
                }
                true
            }
            Key::PageDown => {
                state.next_launchpad_page();
                true
            }
            Key::PageUp => {
                state.prev_launchpad_page();
                true
            }
            Key::Right if state.query.text.is_empty() => {
                state.next_launchpad_page();
                true
            }
            Key::Left if state.query.text.is_empty() => {
                state.prev_launchpad_page();
                true
            }
            _ => false,
        })
        .on_input_change(|state: &mut AppsLauncherState, _tx: &mut Tx| {
            state.selected_index = 0;
            state.set_launchpad_page(0);
            state.dismiss_tile_context_menu();
            state.dispatch_query_or_category_change();
        })
        .on_submit(|state: &mut AppsLauncherState, _tx: &mut Tx| {
            let page_items = state.launchpad_page_items();
            let visible = state.visible_apps();
            let target = visible
                .get(state.selected_index)
                .or_else(|| page_items.first())
                .map(|it| it.id.clone());
            if let Some(id) = target
                && let Some(cb) = &state.callbacks.on_launch_app
            {
                cb(&id);
            }
        });

    let mut pill = row()
        .key("launchpad-search-pill")
        .w(search_w)
        .h(36.0)
        .px(14.0)
        .gap(8.0)
        .center_y()
        .radius(18.0)
        .continuous_corners()
        .fill(launchpad_search_pill_fill(dark, rt))
        .border(1.0, launchpad_search_pill_border(dark, rt))
        .hit()
        .child(icon(&MacIcon::SEARCH, 15.0).color(muted))
        .child(field);

    if !s.query.text.is_empty() {
        pill = pill.child(
            row()
                .key("launchpad-search-clear")
                .role("button")
                .label(strings.cc_cancel)
                .size(20.0, 20.0)
                .center()
                .radius(10.0)
                .hover(hover_fill)
                .hit()
                .on_press(|state: &mut AppsLauncherState| {
                    state.set_query("");
                })
                .child(icon(&MacIcon::XMARK_CIRCLE_FILL, 14.0).color(muted)),
        );
    }

    pill
}

pub(crate) struct LaunchpadGridMetrics {
    pub(crate) cols: usize,
    pub(crate) rows: usize,
    pub(crate) header_h: f32,
    pub(crate) header_pt: f32,
    pub(crate) footer_h: f32,
    pub(crate) footer_pb: f32,
    pub(crate) search_w: f32,
    pub(crate) arrow_gap: f32,
    pub(crate) grid_w: f32,
    pub(crate) grid_h: f32,
    pub(crate) tile_w: f32,
    pub(crate) tile_h: f32,
    pub(crate) icon_sz: f32,
    pub(crate) label_font: f32,
    pub(crate) tile_gap: f32,
    pub(crate) grid_left_x: f32,
    pub(crate) grid_top_y: f32,
}

pub(crate) fn compute_launchpad_grid_metrics(
    s: &AppsLauncherState,
    vw: f32,
    vh: f32,
) -> LaunchpadGridMetrics {
    let cols = usize::from(s.grid_cols.clamp(5, 9));
    let rows = usize::from(s.grid_rows.clamp(3, 6));
    let header_h = (vh * 0.11).clamp(76.0, 136.0);
    let header_pt = (header_h * 0.36).clamp(24.0, 48.0);
    let footer_h = (vh * 0.10).clamp(64.0, 120.0);
    let footer_pb = (footer_h * 0.34).clamp(20.0, 40.0);
    let search_w = (vw * 0.21).clamp(280.0, 380.0);
    let arrow_gap = (vw * 0.016).clamp(16.0, 40.0);
    let side_pad = (vw * 0.125).clamp(84.0, 320.0);
    let min_side_for_arrows = (56.0 + arrow_gap) * 2.0 + 32.0;
    let avail_w = (vw - (side_pad * 2.0).max(min_side_for_arrows)).clamp(480.0, 2400.0);
    let vert_pad = (vh * 0.035).clamp(16.0, 48.0);
    let avail_h = (vh - header_h - footer_h - vert_pad).max(320.0);
    let tile_w = (avail_w / cols as f32).clamp(92.0, 280.0);
    let tile_h = (avail_h / rows as f32).clamp(96.0, 218.0);
    let icon_sz = (tile_h * 0.50).min(tile_w * 0.48).clamp(52.0, 96.0);
    let label_font = (12.0 + (icon_sz - 56.0) * 0.055).clamp(12.5, 14.5);
    let tile_gap = (icon_sz * 0.125).clamp(8.0, 12.0);
    let grid_w = tile_w * cols as f32;
    let grid_h = tile_h * rows as f32;
    let body_h = (vh - header_h - footer_h).max(grid_h);
    let grid_left_x = ((vw - grid_w) * 0.5).max(16.0);
    let grid_top_y = header_h + ((body_h - grid_h) * 0.5).max(0.0);
    LaunchpadGridMetrics {
        cols,
        rows,
        header_h,
        header_pt,
        footer_h,
        footer_pb,
        search_w,
        arrow_gap,
        grid_w,
        grid_h,
        tile_w,
        tile_h,
        icon_sz,
        label_font,
        tile_gap,
        grid_left_x,
        grid_top_y,
    }
}

fn build_launchpad_tile(
    item: &AppsLauncherItem,
    global_idx: usize,
    row_idx: usize,
    col_idx: usize,
    m: &LaunchpadGridMetrics,
    hover_fill: Color,
    label_color: Color,
) -> El {
    let app_id_click = item.id.clone();
    let app_id_sec = item.id.clone();
    let anchor_x = m.grid_left_x + (col_idx as f32) * m.tile_w + 16.0;
    let anchor_y = m.grid_top_y + (row_idx as f32) * m.tile_h + m.tile_h - 14.0;

    col()
        .key(format!("launchpad-tile-{}", item.id))
        .role("option")
        .label(item.title.clone())
        .size(m.tile_w, m.tile_h)
        .px(8.0)
        .py(8.0)
        .gap(m.tile_gap)
        .center()
        .radius(16.0)
        .continuous_corners()
        .fill(Color::TRANSPARENT)
        .hover(hover_fill)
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
            state.open_tile_context_menu(app_id_sec.clone(), anchor_x, anchor_y);
        })
        .child(launcher_tile_icon(item, m.icon_sz, "launchpad"))
        .child(
            text(item.title.as_str())
                .truncate()
                .max_w((m.tile_w - 20.0).max(56.0))
                .font(TextStyle::new(m.label_font, 520.0))
                .color(label_color),
        )
}

fn build_page_arrow_slot(
    key: &'static str,
    label: &'static str,
    is_next: bool,
    visible: bool,
    dark: bool,
    icon_color: Color,
) -> El {
    let slot = el().size(56.0, 56.0).center();
    if !visible {
        return slot;
    }
    let glyph = if is_next {
        &CHEVRON_NEXT_ICON
    } else {
        &CHEVRON_PREV_ICON
    };
    slot.child(
        row()
            .key(key)
            .role("button")
            .label(label)
            .size(44.0, 44.0)
            .center()
            .radius(22.0)
            .fill(launchpad_nav_btn_fill(dark, false))
            .hover(launchpad_nav_btn_fill(dark, true))
            .hit()
            .on_press(move |state: &mut AppsLauncherState| {
                if is_next {
                    state.next_launchpad_page();
                } else {
                    state.prev_launchpad_page();
                }
            })
            .child(icon(glyph, 20.0).color(icon_color)),
    )
}

fn build_page_dots_row(
    page_count: usize,
    current_page: usize,
    dark: bool,
    strings: &'static crate::i18n::I18nStrings,
) -> El {
    let mut dots = row()
        .key("launchpad-page-dots")
        .h(32.0)
        .px(12.0)
        .gap(10.0)
        .center();
    if page_count <= 1 {
        return dots;
    }
    for page_idx in 0..page_count {
        let active = page_idx == current_page;
        let dot_w = if active { 18.0 } else { 8.0 };
        dots = dots.child(
            el().key(format!("launchpad-page-dot-{page_idx}"))
                .role("tab")
                .label(format!("{} {}", strings.apps_launcher_title, page_idx + 1))
                .size(dot_w, 8.0)
                .radius(4.0)
                .fill(launchpad_page_dot_fill(dark, active))
                .hit()
                .on_press(move |state: &mut AppsLauncherState| {
                    state.set_launchpad_page(page_idx);
                }),
        );
    }
    dots
}

fn build_launchpad_grid_el(
    s: &AppsLauncherState,
    page_items: &[&AppsLauncherItem],
    page_offset: usize,
    m: &LaunchpadGridMetrics,
    hover_fill: Color,
    primary: Color,
) -> El {
    let strings = s.locale.strings();
    let muted = fg_muted(s.dark);
    let mut grid_col = col().key("launchpad-grid").size(m.grid_w, m.grid_h);
    if page_items.is_empty() {
        let empty_msg = if s.query.text.trim().is_empty() {
            strings.apps_empty_category
        } else {
            strings.apps_empty_search
        };
        return grid_col.center().child(
            text(empty_msg)
                .font(TextStyle::new(15.0, 520.0))
                .color(muted),
        );
    }
    for r in 0..m.rows {
        let start = r * m.cols;
        if start >= page_items.len() {
            break;
        }
        let end = (start + m.cols).min(page_items.len());
        let mut row_el = row()
            .key(format!("launchpad-grid-row-{r}"))
            .w(m.grid_w)
            .h(m.tile_h);
        for (c, item) in page_items[start..end].iter().enumerate() {
            row_el = row_el.child(build_launchpad_tile(
                item,
                page_offset + start + c,
                r,
                c,
                m,
                hover_fill,
                primary,
            ));
        }
        grid_col = grid_col.child(row_el);
    }
    grid_col
}

fn wrap_fullscreen_launchpad_root(
    s: &AppsLauncherState,
    scale: f32,
    content_col: El,
) -> El {
    let dark = s.dark;
    let rt = s.reduce_transparency;
    let (vw, vh) = s.window_size_dip();
    let strings = s.locale.strings();
    let muted = fg_muted(dark);

    // Backdrop dismiss layer sits underneath foreground controls so clicking any blank area
    // dismisses Launchpad (or an active tile context menu) without interfering with tiles.
    let backdrop_hit = el()
        .key("launchpad-backdrop-dismiss")
        .absolute(0.0, 0.0)
        .size(vw, vh)
        .hit()
        .on_press(|state: &mut AppsLauncherState| {
            if state.context_menu_app_id.is_some() {
                state.dismiss_tile_context_menu();
            } else if let Some(cb) = &state.callbacks.on_dismiss {
                cb();
            }
        });

    let mut root = el()
        .key(format!("launchpad-root-{}", s.open_generation))
        .size(vw, vh)
        .fill(launchpad_scrim_fill(dark, rt, s.glass_effect_style))
        .focusable(true)
        .no_focus_ring()
        .live_opacity(&s.enter_opacity)
        .on_key_preview(
            |state: &mut AppsLauncherState, ev: &KeyEvent, _tx: &mut Tx| match ev.key {
                Key::Escape => {
                    if state.context_menu_app_id.is_some() {
                        state.dismiss_tile_context_menu();
                    } else if let Some(cb) = &state.callbacks.on_dismiss {
                        cb();
                    }
                    true
                }
                Key::PageDown => {
                    state.next_launchpad_page();
                    true
                }
                Key::PageUp => {
                    state.prev_launchpad_page();
                    true
                }
                Key::Right if !state.query.focused || state.query.text.is_empty() => {
                    state.next_launchpad_page();
                    true
                }
                Key::Left if !state.query.focused || state.query.text.is_empty() => {
                    state.prev_launchpad_page();
                    true
                }
                _ => false,
            },
        )
        .on_wheel(|state: &mut AppsLauncherState, ev, _tx: &mut Tx| {
            let _ = state.accumulate_launchpad_wheel(ev.dx, ev.dy);
            true
        })
        .child(backdrop_hit)
        .child(content_col);

    if let Some(ref target_id) = s.context_menu_app_id {
        let ctx = LauncherThemeCtx {
            dark,
            scale,
            reduce_transparency: rt,
            strings,
            primary: fg_primary(dark),
            secondary: fg_secondary(dark),
            muted,
            hover_bg: popover_hover_fill(dark),
            sep: popover_separator(dark),
            card_well: popover_card_fill(dark),
            card_border: popover_card_border(dark),
        };
        root = root.child(build_tile_context_menu(s, target_id, &ctx));
    }

    root
}

/// Renders the classic macOS fullscreen paged Launchpad view over the blurred desktop wallpaper.
pub(super) fn build_fullscreen_launchpad_view(
    s: &AppsLauncherState,
    cx: &mut Cx<AppsLauncherState>,
) -> El {
    let dark = s.dark;
    let rt = s.reduce_transparency;
    let scale = cx.env().scale.max(0.5);
    let (vw, vh) = s.window_size_dip();
    let strings = s.locale.strings();
    let primary = if dark {
        Color::WHITE.alpha(0.95)
    } else {
        fg_primary(false)
    };
    let muted = fg_muted(dark);
    let hover_fill = launchpad_tile_hover_fill(dark, rt);

    let page_count = s.launchpad_page_count();
    let current_page = s.current_page.min(page_count.saturating_sub(1));
    let page_offset = current_page * s.launchpad_page_size();
    let page_items = s.launchpad_page_items();
    let m = compute_launchpad_grid_metrics(s, vw, vh);

    let header = row()
        .key("launchpad-header")
        .w_full()
        .h(m.header_h)
        .pt(m.header_pt)
        .center()
        .child(build_launchpad_search_pill(s, m.search_w, primary, muted));

    let grid_col = build_launchpad_grid_el(s, &page_items, page_offset, &m, hover_fill, primary);

    let left_arrow = build_page_arrow_slot(
        "launchpad-prev-page",
        strings.apps_launcher_title,
        false,
        page_count > 1 && current_page > 0,
        dark,
        primary,
    );
    let right_arrow = build_page_arrow_slot(
        "launchpad-next-page",
        strings.apps_launcher_title,
        true,
        page_count > 1 && current_page + 1 < page_count,
        dark,
        primary,
    );

    let middle = row()
        .key("launchpad-middle")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .center()
        .gap(m.arrow_gap)
        .child(left_arrow)
        .child(grid_col)
        .child(right_arrow);

    let footer = row()
        .key("launchpad-footer")
        .w_full()
        .h(m.footer_h)
        .pb(m.footer_pb)
        .center()
        .child(build_page_dots_row(page_count, current_page, dark, strings));

    let content_col = col()
        .key("launchpad-content")
        .w_full()
        .h_full()
        .origin(0.5, 0.5)
        .live_scale(&s.enter_scale)
        .child(header)
        .child(middle)
        .child(footer);

    wrap_fullscreen_launchpad_root(s, scale, content_col)
}

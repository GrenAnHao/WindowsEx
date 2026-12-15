//! Scroll-virtualized 2-column Widget Gallery showcase grid (`BrowseGrid`) and shared preview
//! card face renderer for both Widget Gallery and Apple-style visual Edit Stack.

use std::collections::HashMap;
use std::sync::atomic::Ordering;

use rune::{
    Color, El, Phase, Pixels, ScrollFade, ScrollPos, ScrollSpec, Spring, SurfaceFit, TextStyle,
    Transition, Tx, col, el, icon, row, spacer, text,
};
use shell_widget_ir::{
    SfSymbol, WidgetBackground, WidgetCategory, WidgetRenderMode, WidgetSize, WidgetTree,
};

use crate::colors::{
    fg_muted, fg_primary, fg_secondary, popover_card_border, popover_card_fill_accessible,
    widget_card_shadow_color, widget_gallery_pedestal_colors, widget_photo_scrim_gradient,
};
use crate::i18n::UiLocale;
use crate::tokens::CC_GAP_DIP;
use crate::widget_renderer::{
    WidgetGalleryTemplate, icon_for_sf_symbol, render_widget_skeleton_card,
    render_widget_tree_localized_with_photos, resolve_widget_palette,
};

use super::model::{
    PopoverContent, PopoverState, PopoverWidgetDragEvent, PopoverWidgetDragSource,
};
use super::widget_gallery::{
    WidgetGalleryActiveDrag, WidgetGalleryMode, WidgetGallerySizeFilter, WidgetGalleryState,
    localized_size_label,
};

pub(super) const GALLERY_ROW_HEIGHT_DIP: f32 = 228.0;
pub(super) const GALLERY_ROW_GAP_DIP: f32 = 12.0;

/// Filters `gal.templates` by active category, search query, and size filter, returning
/// `(template, display_size)` pairs in display order.
pub(super) fn filtered_gallery_entries(
    gal: &WidgetGalleryState,
    live_query: &str,
) -> Vec<(WidgetGalleryTemplate, WidgetSize)> {
    let q_src = if !live_query.is_empty() {
        live_query
    } else {
        gal.search_query.as_str()
    };
    let q = q_src.trim().to_ascii_lowercase();
    gal.templates
        .iter()
        .filter(|t| gal.selected_category.is_none_or(|c| t.category == c))
        .filter(|t| {
            q.is_empty()
                || t.display_name.to_ascii_lowercase().contains(&q)
                || t.description.to_ascii_lowercase().contains(&q)
                || t.widget_id.to_ascii_lowercase().contains(&q)
        })
        .filter_map(|t| {
            let pick = match gal.size_filter {
                WidgetGallerySizeFilter::AllDesktop => t
                    .supported_sizes
                    .iter()
                    .copied()
                    .find(|s| !s.is_accessory())
                    .or_else(|| t.supported_sizes.first().copied()),
                WidgetGallerySizeFilter::Small => {
                    t.supported_sizes.contains(&WidgetSize::Small).then_some(WidgetSize::Small)
                }
                WidgetGallerySizeFilter::Medium => {
                    t.supported_sizes.contains(&WidgetSize::Medium).then_some(WidgetSize::Medium)
                }
                WidgetGallerySizeFilter::Large => {
                    t.supported_sizes.contains(&WidgetSize::Large).then_some(WidgetSize::Large)
                }
                WidgetGallerySizeFilter::Accessory => t
                    .supported_sizes
                    .iter()
                    .copied()
                    .find(|s| *s == WidgetSize::AccRect)
                    .or_else(|| t.supported_sizes.iter().copied().find(|s| s.is_accessory())),
            }?;
            Some((t.clone(), pick))
        })
        .collect()
}

/// Renders one scaled live widget card face (`disp_w x disp_h`), shared by Widget Gallery
/// showcase tiles, Gallery detail stage, and the visual Smart Stack Editor carousel.
#[allow(clippy::too_many_arguments)]
pub(super) fn render_widget_preview_card(
    photo_cache: &HashMap<String, Pixels>,
    key: &str,
    inst_id: u64,
    size: WidgetSize,
    disp_w: f32,
    disp_h: f32,
    fit_scale: f32,
    tree: Option<&WidgetTree>,
    fallback_name: &str,
    locale: UiLocale,
    dark: bool,
    reduce_transparency: bool,
    card_border: Color,
    pri: Color,
    sec: Color,
    muted: Color,
    dim_disabled: bool,
) -> El {
    let (raw_w, raw_h) = size.dimensions_dip();
    let outer_r = size.outer_radius_dip();
    let content = if let Some(tree) = tree {
        let palette = resolve_widget_palette(
            &tree.background,
            WidgetRenderMode::FullColor,
            dark,
            reduce_transparency,
            false,
            false,
        );
        let body = if tree.skeleton_loading || tree.size != size {
            render_widget_skeleton_card(inst_id, size, &tree.manifest_id, dark, true, 0.4)
        } else {
            render_widget_tree_localized_with_photos(
                inst_id,
                tree,
                &palette,
                dark,
                locale,
                None,
                Some(photo_cache),
            )
        };
        let card = if let WidgetBackground::LocalPhoto {
            path, scrim_alpha, ..
        } = &tree.background
            && let Some(px) = photo_cache.get(path)
        {
            let (scrim_top, scrim_bot) = widget_photo_scrim_gradient(*scrim_alpha);
            el().key(format!("{key}-face"))
                .size(raw_w, raw_h)
                .radius(outer_r)
                .continuous_corners()
                .clip_rounded(outer_r)
                .border(1.0, card_border)
                .scale(fit_scale)
                .child(
                    el().absolute(0.0, 0.0)
                        .size(raw_w, raw_h)
                        .pixels_fit(px, SurfaceFit::Fill),
                )
                .child(
                    el().absolute(0.0, 0.0)
                        .size(raw_w, raw_h)
                        .gradient(scrim_top, scrim_bot),
                )
                .child(el().absolute(0.0, 0.0).size(raw_w, raw_h).child(body))
        } else {
            col()
                .key(format!("{key}-face"))
                .size(raw_w, raw_h)
                .radius(outer_r)
                .continuous_corners()
                .clip_rounded(outer_r)
                .gradient(palette.bg_top, palette.bg_bottom)
                .border(1.0, card_border)
                .scale(fit_scale)
                .child(body)
        };
        col()
            .size(disp_w, disp_h)
            .radius(outer_r * fit_scale)
            .continuous_corners()
            .center()
            .child(card)
    } else {
        let mut ph = col()
            .key(format!("{key}-ph"))
            .size(disp_w, disp_h)
            .radius(outer_r * fit_scale)
            .continuous_corners()
            .border(1.0, card_border)
            .center()
            .gap(4.0);
        if fallback_name.is_empty() {
            ph = ph.child(render_widget_skeleton_card(
                inst_id,
                size,
                "preview",
                dark,
                true,
                0.4,
            ));
        } else {
            ph = ph
                .child(icon(icon_for_sf_symbol(SfSymbol::Layers), 18.0).color(sec))
                .child(
                    text(fallback_name.to_string())
                        .font(TextStyle::new(12.0, 600.0))
                        .color(pri)
                        .truncate(),
                )
                .child(
                    text(format!("{} × {}", raw_w as i32, raw_h as i32))
                        .font(TextStyle::new(10.5, 500.0))
                        .color(muted),
                );
        }
        ph
    };
    content.opacity(if dim_disabled { 0.48 } else { 1.0 })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_gallery_browse_pane(
    s: &PopoverState,
    gal: &WidgetGalleryState,
    dark: bool,
    reduce_transparency: bool,
    pri: Color,
    sec: Color,
    muted: Color,
    card_bg: Color,
    card_border: Color,
    hover_bg: Color,
    accent: Color,
) -> El {
    let entries = filtered_gallery_entries(gal, &s.gallery_search_edit.text);
    let header = render_browse_header(
        gal,
        entries.len(),
        pri,
        sec,
        card_bg,
        card_border,
        hover_bg,
        accent,
    );
    let scroll_stage = render_virtual_scroll_grid(
        s,
        gal,
        &entries,
        dark,
        reduce_transparency,
        pri,
        sec,
        muted,
        hover_bg,
        accent,
    );

    col()
        .key("gal-browse-pane")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .min_h(0.0)
        .gap(10.0)
        .child(header)
        .child(scroll_stage)
}

#[allow(clippy::too_many_arguments)]
fn render_browse_header(
    gal: &WidgetGalleryState,
    entry_count: usize,
    pri: Color,
    sec: Color,
    card_bg: Color,
    card_border: Color,
    hover_bg: Color,
    accent: Color,
) -> El {
    let strings = gal.locale.strings();
    let title_lbl = match gal.selected_category {
        None => strings.widget_cat_all,
        Some(WidgetCategory::Clock) => strings.widget_cat_clock,
        Some(WidgetCategory::Weather) => strings.widget_cat_weather,
        Some(WidgetCategory::Productivity) => strings.widget_cat_productivity,
        Some(WidgetCategory::System) => strings.widget_cat_system,
        Some(WidgetCategory::Media) => strings.widget_cat_media,
        Some(WidgetCategory::Finance) => strings.widget_cat_finance,
        Some(WidgetCategory::Photos) => strings.widget_cat_photos,
        Some(WidgetCategory::Utilities) => strings.widget_cat_utilities,
    };

    let size_filters = [
        (WidgetGallerySizeFilter::AllDesktop, strings.widget_gallery_filter_all),
        (WidgetGallerySizeFilter::Small, strings.menu_widgets_size_s),
        (WidgetGallerySizeFilter::Medium, strings.menu_widgets_size_m),
        (WidgetGallerySizeFilter::Large, strings.menu_widgets_size_l),
        (WidgetGallerySizeFilter::Accessory, strings.widget_gallery_filter_nc),
    ];
    let mut filter_bar = row().gap(4.0).items_center();
    for (idx, (flt, lbl)) in size_filters.into_iter().enumerate() {
        let active = gal.size_filter == flt;
        filter_bar = filter_bar.child(
            row()
                .key(format!("gal-flt-{idx}"))
                .role("button")
                .label(format!("Filter {lbl}"))
                .h(26.0)
                .px(9.0)
                .center()
                .radius(7.0)
                .fill(if active { accent } else { card_bg })
                .hover(if active { accent } else { hover_bg })
                .border(1.0, if active { accent } else { card_border })
                .hit()
                .on_press(move |st: &mut PopoverState| {
                    let query_now = st.gallery_search_edit.text.clone();
                    let mut req = Vec::new();
                    if let PopoverContent::WidgetGallery(inner) = &mut st.content {
                        inner.size_filter = flt;
                        inner.visible_row_range = (0, 3);
                        inner.active_drag = None;
                        req = collect_missing_previews(inner, &query_now, 0, 3);
                    }
                    if !req.is_empty()
                        && let Some(cb) = &st.callbacks.on_widget_gallery_request_previews
                    {
                        cb(req);
                    }
                })
                .motion(Spring::NONE)
                .child(
                    text(lbl)
                        .font(TextStyle::new(11.0, 620.0))
                        .color(if active { Color::WHITE } else { pri }),
                ),
        );
    }

    row()
        .w_full()
        .items_center()
        .gap(8.0)
        .child(text(title_lbl).font(TextStyle::new(16.0, 700.0)).color(pri))
        .child(
            row()
                .h(20.0)
                .px(7.0)
                .center()
                .radius(10.0)
                .fill(card_bg)
                .child(
                    text(format!("{entry_count}"))
                        .font(TextStyle::new(11.0, 600.0))
                        .color(sec),
                ),
        )
        .child(spacer())
        .child(filter_bar)
}

#[allow(clippy::too_many_arguments)]
fn render_virtual_scroll_grid(
    s: &PopoverState,
    gal: &WidgetGalleryState,
    entries: &[(WidgetGalleryTemplate, WidgetSize)],
    dark: bool,
    reduce_transparency: bool,
    pri: Color,
    sec: Color,
    muted: Color,
    hover_bg: Color,
    accent: Color,
) -> El {
    let strings = gal.locale.strings();
    let (pedestal_bg, pedestal_border, _) =
        widget_gallery_pedestal_colors(dark, reduce_transparency);
    let rows_vec: Vec<&[(WidgetGalleryTemplate, WidgetSize)]> = entries.chunks(2).collect();
    let total_rows = rows_vec.len();
    let (vis_start, vis_end) = gal.visible_row_range;
    let vis_end = if total_rows == 0 {
        0
    } else {
        vis_end.min(total_rows - 1)
    };
    let vis_start = vis_start.min(vis_end);

    let mut grid = col().w_full().gap(GALLERY_ROW_GAP_DIP);
    if rows_vec.is_empty() {
        grid = grid.child(
            col()
                .w_full()
                .h(240.0)
                .center()
                .gap(6.0)
                .child(icon(icon_for_sf_symbol(SfSymbol::Search), 24.0).color(muted))
                .child(
                    text(strings.widget_gallery_empty)
                        .font(TextStyle::new(13.0, 520.0))
                        .color(sec),
                ),
        );
    } else {
        for (row_idx, pair) in rows_vec.iter().enumerate() {
            if row_idx < vis_start || row_idx > vis_end {
                grid = grid.child(
                    el().key(format!("gal-row-ph-{row_idx}"))
                        .w_full()
                        .h(GALLERY_ROW_HEIGHT_DIP),
                );
                continue;
            }
            let mut r = row()
                .key(format!("gal-row-{row_idx}"))
                .w_full()
                .h(GALLERY_ROW_HEIGHT_DIP)
                .gap(CC_GAP_DIP);
            for (col_idx, (tpl, display_sz)) in pair.iter().enumerate() {
                r = r.child(render_gallery_showcase_tile(
                    s,
                    gal,
                    tpl,
                    *display_sz,
                    row_idx * 2 + col_idx,
                    dark,
                    reduce_transparency,
                    pri,
                    sec,
                    muted,
                    pedestal_bg,
                    pedestal_border,
                    hover_bg,
                    accent,
                ));
            }
            if pair.len() == 1 {
                r = r.child(el().grow(1.0).min_w(0.0).h(GALLERY_ROW_HEIGHT_DIP));
            }
            grid = grid.child(r);
        }
    }

    let scroll_bits_write = s.gallery_scroll_bits.clone();
    col()
        .key("gal-browse-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .scroll_fade(ScrollFade::feather(18.0))
        .on_scroll_offset(move |pos: ScrollPos| {
            scroll_bits_write
                .0
                .store(pos.offset[1].max(0.0).to_bits(), Ordering::Relaxed);
            scroll_bits_write
                .1
                .store(pos.viewport[1].max(260.0).to_bits(), Ordering::Relaxed);
        })
        .child(grid.on_layout_tx(|st: &mut PopoverState, _rect, tx: &mut Tx| {
            let scroll_y =
                f32::from_bits(st.gallery_scroll_bits.0.load(Ordering::Relaxed)).max(0.0);
            let viewport_h =
                f32::from_bits(st.gallery_scroll_bits.1.load(Ordering::Relaxed)).max(360.0);
            let stride = GALLERY_ROW_HEIGHT_DIP + GALLERY_ROW_GAP_DIP;
            let live_query = st.gallery_search_edit.text.clone();
            let mut req = Vec::new();
            let changed = if let PopoverContent::WidgetGallery(inner) = &mut st.content {
                let n_rows = filtered_gallery_entries(inner, &live_query).len().div_ceil(2);
                if n_rows == 0 {
                    let c = inner.visible_row_range != (0, 0);
                    inner.visible_row_range = (0, 0);
                    c
                } else {
                    let first = ((scroll_y - 160.0).max(0.0) / stride).floor() as usize;
                    let last = ((scroll_y + viewport_h + 160.0) / stride)
                        .ceil()
                        .min((n_rows - 1) as f32) as usize;
                    let first = first.min(last);
                    if (first, last) == inner.visible_row_range {
                        false
                    } else {
                        inner.visible_row_range = (first, last);
                        req = collect_missing_previews(inner, &live_query, first, last);
                        true
                    }
                }
            } else {
                false
            };
            if !changed {
                tx.live_only();
            } else if !req.is_empty()
                && let Some(cb) = &st.callbacks.on_widget_gallery_request_previews
            {
                cb(req);
            }
        }))
}

#[allow(clippy::too_many_arguments)]
fn render_gallery_showcase_tile(
    s: &PopoverState,
    gal: &WidgetGalleryState,
    tpl: &WidgetGalleryTemplate,
    display_sz: WidgetSize,
    slot_idx: usize,
    dark: bool,
    reduce_transparency: bool,
    pri: Color,
    sec: Color,
    muted: Color,
    pedestal_bg: Color,
    pedestal_border: Color,
    hover_bg: Color,
    accent: Color,
) -> El {
    let strings = gal.locale.strings();
    let (raw_w, raw_h) = display_sz.dimensions_dip();
    let fit_scale = (232.0 / raw_w).min(130.0 / raw_h).min(1.0);
    let disp_w = raw_w * fit_scale;
    let disp_h = raw_h * fit_scale;
    let cached_tree = gal.preview_cache.get(&(tpl.widget_id.clone(), display_sz));

    let preview = render_widget_preview_card(
        &s.photo_cache,
        &format!("gal-card-{}-{}", tpl.widget_id, slot_idx),
        90_000 + slot_idx as u64,
        display_sz,
        disp_w,
        disp_h,
        fit_scale,
        cached_tree,
        &tpl.display_name,
        gal.locale,
        dark,
        reduce_transparency,
        pedestal_border,
        pri,
        sec,
        muted,
        false,
    );
    let is_being_dragged = gal
        .active_drag
        .as_ref()
        .is_some_and(|d| !d.outside && d.widget_id == tpl.widget_id && d.size == display_sz);
    let drag_stage = render_tile_drag_stage(
        slot_idx,
        tpl,
        display_sz,
        cached_tree.cloned(),
        strings.widget_gallery_drag_hint,
        preview.opacity(if is_being_dragged { 0.28 } else { 1.0 }),
    );

    let add_wid = tpl.widget_id.clone();
    let quick_add = row()
        .key(format!("gal-quick-add-{slot_idx}"))
        .role("button")
        .label(format!("{} {}", strings.widget_stack_add, tpl.display_name))
        .size(24.0, 24.0)
        .center()
        .radius(12.0)
        .fill(accent.alpha(0.18))
        .hover(accent.alpha(0.32))
        .hit()
        .on_press(move |st: &mut PopoverState| {
            if let Some(cb) = &st.callbacks.on_widget_gallery_add {
                cb(&add_wid, display_sz);
            }
        })
        .motion(Spring::NONE)
        .child(icon(icon_for_sf_symbol(SfSymbol::Plus), 12.0).color(accent));

    let meta = row()
        .w_full()
        .items_center()
        .gap(6.0)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(tpl.display_name.clone())
                        .font(TextStyle::new(12.5, 680.0))
                        .color(pri)
                        .truncate(),
                )
                .child(
                    text(tpl.description.clone())
                        .font(TextStyle::new(10.8, 450.0))
                        .color(sec)
                        .max_lines(2),
                ),
        )
        .child(
            row()
                .h(20.0)
                .px(7.0)
                .center()
                .radius(6.0)
                .fill(pedestal_border)
                .child(
                    text(localized_size_label(gal.locale, display_sz))
                        .font(TextStyle::new(10.5, 600.0))
                        .color(sec),
                ),
        )
        .child(quick_add);

    col()
        .key(format!("gal-tile-{slot_idx}"))
        .grow(1.0)
        .min_w(0.0)
        .h(GALLERY_ROW_HEIGHT_DIP)
        .padding(12.0)
        .gap(8.0)
        .radius(16.0)
        .continuous_corners()
        .fill(pedestal_bg)
        .hover(hover_bg)
        .border(1.0, pedestal_border)
        .hit()
        .child(drag_stage)
        .child(meta)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn handle_gallery_card_drag(
    st: &mut PopoverState,
    d: &rune::Drag,
    tx: &mut Tx,
    wid_drag: &str,
    name_drag: &str,
    sz_drag: WidgetSize,
    tree_drag: &Option<WidgetTree>,
    open_detail_on_click: bool,
) {
    let moved = (d.dx * d.dx + d.dy * d.dy).sqrt() > 6.0;
    match d.phase {
        Phase::Down => {}
        Phase::Move => {
            if !moved || sz_drag.is_accessory() {
                return;
            }
            let [wx, wy] = d.window_point();
            let outside = !st.is_point_in_card_dip(wx, wy);
            st.drag_out_dimmed = outside;
            if let PopoverContent::WidgetGallery(inner) = &mut st.content {
                inner.active_drag = Some(WidgetGalleryActiveDrag {
                    widget_id: wid_drag.to_string(),
                    display_name: name_drag.to_string(),
                    size: sz_drag,
                    tree: tree_drag.clone(),
                    pointer_window_dip: [wx, wy],
                    outside,
                });
            }
            if let Some(screen_px) = d.screen_point()
                && let Some(cb) = &st.callbacks.on_widget_drag_event
            {
                cb(PopoverWidgetDragEvent::Move {
                    source: PopoverWidgetDragSource::Gallery,
                    widget_id: wid_drag.to_string(),
                    display_name: name_drag.to_string(),
                    size: sz_drag,
                    tree: tree_drag.clone().map(Box::new),
                    screen_px,
                });
            }
            tx.wake_after(std::time::Duration::ZERO);
        }
        Phase::Up => {
            st.drag_out_dimmed = false;
            if let PopoverContent::WidgetGallery(inner) = &mut st.content {
                inner.active_drag = None;
            }
            if open_detail_on_click && !d.cancelled() && !moved {
                if let Some(cb) = &st.callbacks.on_widget_drag_event {
                    cb(PopoverWidgetDragEvent::Cancel);
                }
                if let PopoverContent::WidgetGallery(inner) = &mut st.content {
                    inner.selected_widget_id = wid_drag.to_string();
                    inner.selected_size = sz_drag;
                    inner.preview_tree = inner
                        .preview_cache
                        .get(&(wid_drag.to_string(), sz_drag))
                        .cloned();
                    inner.mode = WidgetGalleryMode::Detail;
                }
                if let Some(cb) = &st.callbacks.on_widget_gallery_select_size {
                    cb(wid_drag, sz_drag);
                }
                return;
            }
            if !d.cancelled()
                && moved
                && !sz_drag.is_accessory()
                && let Some(screen_px) = d.screen_point()
            {
                if let Some(cb) = &st.callbacks.on_widget_drag_event {
                    cb(PopoverWidgetDragEvent::Drop {
                        source: PopoverWidgetDragSource::Gallery,
                        widget_id: wid_drag.to_string(),
                        size: sz_drag,
                        screen_px,
                    });
                }
            } else if let Some(cb) = &st.callbacks.on_widget_drag_event {
                cb(PopoverWidgetDragEvent::Cancel);
            }
        }
    }
}

pub(super) fn render_gallery_drag_overlay(
    s: &PopoverState,
    gal: &WidgetGalleryState,
    dark: bool,
    reduce_transparency: bool,
) -> Option<El> {
    if s.drag_out_dimmed {
        return None;
    }
    let drag = gal.active_drag.as_ref().filter(|d| !d.outside)?;
    let (raw_w, raw_h) = drag.size.dimensions_dip();
    let fit_scale = (360.0 / raw_w).min(240.0 / raw_h).min(1.0);
    let disp_w = raw_w * fit_scale;
    let disp_h = raw_h * fit_scale;
    let live_tree = drag
        .tree
        .as_ref()
        .or_else(|| gal.preview_cache.get(&(drag.widget_id.clone(), drag.size)));
    let pri = fg_primary(dark);
    let sec = fg_secondary(dark);
    let muted = fg_muted(dark);
    let border = popover_card_border(dark);
    let mut face = render_widget_preview_card(
        &s.photo_cache,
        "gal-drag-ghost-card",
        98_765,
        drag.size,
        disp_w,
        disp_h,
        fit_scale,
        live_tree,
        &drag.display_name,
        gal.locale,
        dark,
        reduce_transparency,
        border,
        pri,
        sec,
        muted,
        false,
    );
    let outer_r = drag.size.outer_radius_dip() * fit_scale;
    if live_tree.is_none() {
        face = face.fill(popover_card_fill_accessible(dark, reduce_transparency));
    }
    Some(
        el().key("gal-drag-ghost")
            .absolute(
                drag.pointer_window_dip[0] - disp_w * 0.5,
                drag.pointer_window_dip[1] - disp_h * 0.5,
            )
            .size(disp_w, disp_h)
            .radius(outer_r)
            .continuous_corners()
            .scale(1.02)
            .shadow(16.0, 36.0, widget_card_shadow_color(dark, true))
            .shadow_outside()
            .motion(Spring::NONE)
            .transition(Transition::none())
            .a11y_hidden()
            .child(face),
    )
}

fn render_tile_drag_stage(
    slot_idx: usize,
    tpl: &WidgetGalleryTemplate,
    sz_drag: WidgetSize,
    tree_drag: Option<WidgetTree>,
    drag_hint: &str,
    preview: El,
) -> El {
    let wid_drag = tpl.widget_id.clone();
    let name_drag = tpl.display_name.clone();
    col()
        .key(format!("gal-tile-drag-{slot_idx}"))
        .role("button")
        .label(format!("{} {drag_hint}", tpl.display_name))
        .w_full()
        .h(140.0)
        .center()
        .hit()
        .on_drag(move |st: &mut PopoverState, d, tx| {
            handle_gallery_card_drag(
                st,
                d,
                tx,
                &wid_drag,
                &name_drag,
                sz_drag,
                &tree_drag,
                true,
            );
        })
        .motion(Spring::NONE)
        .child(preview)
}

pub(super) fn collect_missing_previews(
    gal: &WidgetGalleryState,
    live_query: &str,
    first_row: usize,
    last_row: usize,
) -> Vec<(String, WidgetSize)> {
    let entries = filtered_gallery_entries(gal, live_query);
    let start_idx = first_row.saturating_mul(2);
    let end_idx = (last_row.saturating_add(1).saturating_mul(2)).min(entries.len());
    if start_idx >= end_idx {
        return Vec::new();
    }
    entries[start_idx..end_idx]
        .iter()
        .filter(|(tpl, sz)| !gal.preview_cache.contains_key(&(tpl.widget_id.clone(), *sz)))
        .map(|(tpl, sz)| (tpl.widget_id.clone(), *sz))
        .collect()
}

//! `El::virtual_rows` virtualized 2-column Widget Gallery showcase grid & shared card preview face.

use std::borrow::Cow;
use std::collections::{HashMap, hash_map::DefaultHasher};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use rune::{Color, El, GrowthSpec, Phase, Pixels, ScrollFade, ScrollSpec, Spring, SurfaceFit, TextStyle, Transition, Tx, col, el, icon, row, spacer, text};
use shell_widget_ir::{SfSymbol, WidgetBackground, WidgetCategory, WidgetRenderMode, WidgetSize, WidgetTree};

use crate::colors::{fg_muted, fg_primary, fg_secondary, popover_card_border, popover_card_fill_accessible, widget_card_shadow_color, widget_gallery_pedestal_colors, widget_photo_scrim_gradient};
use crate::i18n::UiLocale;
use crate::tokens::CC_GAP_DIP;
use crate::widget_renderer::{WidgetGalleryTemplate, icon_for_sf_symbol, render_widget_skeleton_card, render_widget_tree_localized_with_photos, resolve_widget_palette};

use super::model::{PopoverContent, PopoverState, PopoverWidgetDragEvent, PopoverWidgetDragSource};
use super::widget_gallery::{GalleryPalette, WidgetGalleryActiveDrag, WidgetGalleryMode, WidgetGallerySizeFilter, WidgetGalleryState, localized_size_label};

pub(super) const GALLERY_ROW_HEIGHT_DIP: f32 = 228.0;
pub(super) const GALLERY_ROW_GAP_DIP: f32 = 12.0;

pub(super) fn filter_gallery_for_category(gal: &WidgetGalleryState, cat: Option<WidgetCategory>, live_query: &str) -> Vec<(WidgetGalleryTemplate, WidgetSize)> {
    let q = live_query.trim().to_ascii_lowercase();
    gal.templates.iter()
        .filter(|t| cat.is_none_or(|c| t.category == c))
        .filter(|t| q.is_empty() || t.display_name.to_ascii_lowercase().contains(&q) || t.description.to_ascii_lowercase().contains(&q) || t.widget_id.to_ascii_lowercase().contains(&q))
        .filter_map(|t| {
            let pick = match gal.size_filter {
                WidgetGallerySizeFilter::AllDesktop => t.supported_sizes.iter().copied().find(|s| !s.is_accessory()).or_else(|| t.supported_sizes.first().copied()),
                WidgetGallerySizeFilter::Small => t.supported_sizes.contains(&WidgetSize::Small).then_some(WidgetSize::Small),
                WidgetGallerySizeFilter::Medium => t.supported_sizes.contains(&WidgetSize::Medium).then_some(WidgetSize::Medium),
                WidgetGallerySizeFilter::Large => t.supported_sizes.contains(&WidgetSize::Large).then_some(WidgetSize::Large),
                WidgetGallerySizeFilter::Accessory => t.supported_sizes.iter().copied().find(|s| *s == WidgetSize::AccRect).or_else(|| t.supported_sizes.iter().copied().find(|s| s.is_accessory())),
            }?;
            Some((t.clone(), pick))
        }).collect()
}

pub(super) fn filtered_gallery_entries(gal: &WidgetGalleryState, live_query: &str) -> Vec<(WidgetGalleryTemplate, WidgetSize)> {
    filter_gallery_for_category(gal, gal.selected_category, live_query)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_widget_preview_card(
    photo_cache: &HashMap<String, Pixels>, key: &str, inst_id: u64, size: WidgetSize, disp_w: f32, disp_h: f32, fit_scale: f32,
    tree: Option<&WidgetTree>, fallback_name: &str, locale: UiLocale, dark: bool, reduce_transparency: bool,
    card_border: Color, pri: Color, sec: Color, muted: Color, dim_disabled: bool,
) -> El {
    let ((raw_w, raw_h), outer_r) = (size.dimensions_dip(), size.outer_radius_dip());
    let content = if let Some(tree) = tree {
        let palette = resolve_widget_palette(&tree.background, WidgetRenderMode::FullColor, dark, reduce_transparency, false, false);
        let body = if tree.skeleton_loading || tree.size != size { render_widget_skeleton_card(inst_id, size, &tree.manifest_id, dark, true, 0.4) }
                   else { render_widget_tree_localized_with_photos(inst_id, tree, &palette, dark, locale, None, Some(photo_cache)) };
        let card = if let WidgetBackground::LocalPhoto { path, scrim_alpha, .. } = &tree.background && let Some(px) = photo_cache.get(path) {
            let (st, sb) = widget_photo_scrim_gradient(*scrim_alpha);
            el().key(format!("{key}-face")).size(raw_w, raw_h).radius(outer_r).continuous_corners().clip_rounded(outer_r).border(1.0, card_border).scale(fit_scale)
                .child(el().absolute(0.0, 0.0).size(raw_w, raw_h).pixels_fit(px, SurfaceFit::Fill))
                .child(el().absolute(0.0, 0.0).size(raw_w, raw_h).gradient(st, sb))
                .child(el().absolute(0.0, 0.0).size(raw_w, raw_h).child(body))
        } else {
            col().key(format!("{key}-face")).size(raw_w, raw_h).radius(outer_r).continuous_corners().clip_rounded(outer_r)
                .gradient(palette.bg_top, palette.bg_bottom).border(1.0, card_border).scale(fit_scale).child(body)
        };
        col().size(disp_w, disp_h).radius(outer_r * fit_scale).continuous_corners().center().child(card)
    } else {
        let mut ph = col().key(format!("{key}-ph")).size(disp_w, disp_h).radius(outer_r * fit_scale).continuous_corners().border(1.0, card_border).center().gap(4.0);
        if fallback_name.is_empty() { ph = ph.child(render_widget_skeleton_card(inst_id, size, "preview", dark, true, 0.4)); }
        else {
            ph = ph.child(icon(icon_for_sf_symbol(SfSymbol::Layers), 18.0).color(sec))
                .child(text(fallback_name.to_string()).font(TextStyle::new(12.0, 600.0)).color(pri).truncate())
                .child(text(format!("{} × {}", raw_w as i32, raw_h as i32)).font(TextStyle::new(10.5, 500.0)).color(muted));
        }
        ph
    };
    content.opacity(if dim_disabled { 0.48 } else { 1.0 })
}

pub(super) fn render_gallery_browse_pane(s: &PopoverState, gal: &WidgetGalleryState, dark: bool, reduce_transparency: bool, pal: &GalleryPalette) -> El {
    let entries = filtered_gallery_entries(gal, &s.gallery_search_edit.text);
    let strings = gal.locale.strings();
    let title_lbl = match gal.selected_category {
        None => strings.widget_cat_all, Some(WidgetCategory::Clock) => strings.widget_cat_clock,
        Some(WidgetCategory::Weather) => strings.widget_cat_weather, Some(WidgetCategory::Productivity) => strings.widget_cat_productivity,
        Some(WidgetCategory::System) => strings.widget_cat_system, Some(WidgetCategory::Media) => strings.widget_cat_media,
        Some(WidgetCategory::Finance) => strings.widget_cat_finance, Some(WidgetCategory::Photos) => strings.widget_cat_photos,
        Some(WidgetCategory::Utilities) => strings.widget_cat_utilities,
    };
    let filters = [
        (WidgetGallerySizeFilter::AllDesktop, strings.widget_gallery_filter_all), (WidgetGallerySizeFilter::Small, strings.menu_widgets_size_s),
        (WidgetGallerySizeFilter::Medium, strings.menu_widgets_size_m), (WidgetGallerySizeFilter::Large, strings.menu_widgets_size_l),
        (WidgetGallerySizeFilter::Accessory, strings.widget_gallery_filter_nc),
    ];
    let mut filter_bar = row().gap(4.0).items_center();
    for (idx, (flt, lbl)) in filters.into_iter().enumerate() {
        let active = gal.size_filter == flt;
        let a11y_lbl = match gal.locale { UiLocale::ZhCn => format!("筛选 {lbl}"), UiLocale::ZhTw | UiLocale::ZhHk => format!("篩選 {lbl}"), UiLocale::EnUs => format!("Filter {lbl}") };
        filter_bar = filter_bar.child(
            row().key(format!("gal-flt-{idx}")).role("button").label(a11y_lbl).h(26.0).px(9.0).center().radius(7.0)
                .fill(if active { pal.accent } else { pal.card_bg }).hover(if active { pal.accent } else { pal.hover_bg })
                .border(1.0, if active { pal.accent } else { pal.card_border }).hit()
                .on_press(move |st: &mut PopoverState| {
                    let q = st.gallery_search_edit.text.clone();
                    let mut req = Vec::new();
                    if let PopoverContent::WidgetGallery(inner) = &mut st.content {
                        inner.size_filter = flt; inner.visible_row_range = (0, 3); inner.active_drag = None;
                        req = collect_missing_previews(inner, &q, 0, 3);
                    }
                    if !req.is_empty() && let Some(cb) = &st.callbacks.on_widget_gallery_request_previews { cb(req); }
                })
                .motion(Spring::NONE).child(text(lbl).font(TextStyle::new(11.0, 620.0)).color(if active { Color::WHITE } else { pal.pri })),
        );
    }
    let header = row().w_full().items_center().gap(8.0)
        .child(text(title_lbl).font(TextStyle::new(16.0, 700.0)).color(pal.pri))
        .child(row().h(20.0).px(7.0).center().radius(10.0).fill(pal.card_bg).child(text(format!("{}", entries.len())).font(TextStyle::new(11.0, 600.0)).color(pal.sec)))
        .child(spacer()).child(filter_bar);

    col().key("gal-browse-pane").grow(1.0).min_w(0.0).h_full().min_h(0.0).gap(10.0)
        .child(header).child(render_virtual_scroll_grid(s, gal, entries.len(), dark, reduce_transparency, pal))
}

fn render_virtual_scroll_grid(s: &PopoverState, gal: &WidgetGalleryState, entry_count: usize, dark: bool, reduce_transparency: bool, pal: &GalleryPalette) -> El {
    let total_rows = entry_count.div_ceil(2);
    if total_rows == 0 {
        return col().key("gal-browse-scroll").w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::default()).scroll_fade(ScrollFade::feather(18.0))
            .child(col().w_full().h(240.0).center().gap(6.0).child(icon(icon_for_sf_symbol(SfSymbol::Search), 24.0).color(pal.mut_fg))
                .child(text(gal.locale.strings().widget_gallery_empty).font(TextStyle::new(13.0, 520.0)).color(pal.sec)));
    }
    let mut h = DefaultHasher::new();
    (entry_count, std::mem::discriminant(&gal.selected_category), gal.selected_category, std::mem::discriminant(&gal.size_filter),
     &s.gallery_search_edit.text, gal.preview_cache.len(), s.photo_cache.len(), dark, reduce_transparency, gal.locale,
     gal.active_drag.as_ref().map(|d| (&d.widget_id, d.size, d.outside))).hash(&mut h);
    for k in gal.preview_cache.keys() { k.hash(&mut h); }
    let ver = h.finish();

    let grid = col().key("gal-vlist").w_full().growth(GrowthSpec::default()).gap(GALLERY_ROW_GAP_DIP)
        .virtual_rows(total_rows, GALLERY_ROW_HEIGHT_DIP + GALLERY_ROW_GAP_DIP, |_, i| Cow::Owned(format!("gal-row-{i}")), move |st: &PopoverState, row_idx| {
            let PopoverContent::WidgetGallery(g) = &st.content else { return el().h(GALLERY_ROW_HEIGHT_DIP); };
            let list = filtered_gallery_entries(g, &st.gallery_search_edit.text);
            let Some(pair) = list.chunks(2).nth(row_idx) else { return el().h(GALLERY_ROW_HEIGHT_DIP); };
            let (ped_bg, ped_border, _) = widget_gallery_pedestal_colors(dark, reduce_transparency);
            let (pri, sec, muted, hover_bg, accent) = (fg_primary(dark), fg_secondary(dark), fg_muted(dark), crate::colors::popover_hover_fill(dark), crate::colors::accent_blue_for(dark));
            let mut r = row().w_full().h(GALLERY_ROW_HEIGHT_DIP).gap(CC_GAP_DIP);
            for (ci, (tpl, dsz)) in pair.iter().enumerate() {
                r = r.child(render_tile(st, g, tpl, *dsz, row_idx * 2 + ci, dark, reduce_transparency, pri, sec, muted, ped_bg, ped_border, hover_bg, accent));
            }
            if pair.len() == 1 { r = r.child(el().grow(1.0).min_w(0.0).h(GALLERY_ROW_HEIGHT_DIP)); }
            r
        })
        .virtual_rows_version(ver)
        .virtual_overscan(0.5, 0.25)
        .on_visible_rows(|st: &mut PopoverState, range| {
            let q = st.gallery_search_edit.text.clone();
            let (first, last) = (range.start, range.end.saturating_sub(1));
            let mut req = Vec::new();
            if let PopoverContent::WidgetGallery(inner) = &mut st.content {
                let next = if range.is_empty() { (0, 0) } else { (first, last) };
                if inner.visible_row_range != next {
                    inner.visible_row_range = next;
                    if !range.is_empty() { req = collect_missing_previews(inner, &q, next.0, next.1); }
                }
            }
            if !req.is_empty() && let Some(cb) = &st.callbacks.on_widget_gallery_request_previews { cb(req); }
            false
        });
    col().key("gal-browse-scroll").w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::default()).scroll_fade(ScrollFade::feather(18.0)).child(grid)
}

#[allow(clippy::too_many_arguments)]
fn render_tile(
    s: &PopoverState, gal: &WidgetGalleryState, tpl: &WidgetGalleryTemplate, dsz: WidgetSize, slot_idx: usize, dark: bool, reduce_transparency: bool,
    pri: Color, sec: Color, muted: Color, ped_bg: Color, ped_border: Color, hover_bg: Color, accent: Color,
) -> El {
    let strings = gal.locale.strings();
    let (raw_w, raw_h) = dsz.dimensions_dip();
    let fit = (232.0 / raw_w).min(130.0 / raw_h).min(1.0);
    let cached = gal.preview_cache.get(&(tpl.widget_id.clone(), dsz)).cloned();
    let dragging = gal.active_drag.as_ref().is_some_and(|d| !d.outside && d.widget_id == tpl.widget_id && d.size == dsz);
    let preview = render_widget_preview_card(
        &s.photo_cache, &format!("gal-card-{}-{}", tpl.widget_id, slot_idx), 90_000 + slot_idx as u64,
        dsz, raw_w * fit, raw_h * fit, fit, cached.as_deref(), &tpl.display_name, gal.locale, dark, reduce_transparency,
        ped_border, pri, sec, muted, false,
    ).opacity(if dragging { 0.28 } else { 1.0 });
    let (wid_d, name_d, wid_a) = (tpl.widget_id.clone(), tpl.display_name.clone(), tpl.widget_id.clone());
    let drag_stage = col().key(format!("gal-tile-drag-{slot_idx}")).role("button").label(format!("{} {}", tpl.display_name, strings.widget_gallery_drag_hint))
        .w_full().h(140.0).center().hit()
        .on_drag(move |st: &mut PopoverState, d, tx| handle_gallery_card_drag(st, d, tx, &wid_d, &name_d, dsz, &cached, true))
        .motion(Spring::NONE).child(preview);
    let quick_add = row().key(format!("gal-quick-add-{slot_idx}")).role("button").label(format!("{} {}", strings.widget_stack_add, tpl.display_name))
        .size(24.0, 24.0).center().radius(12.0).fill(accent.alpha(0.18)).hover(accent.alpha(0.32)).hit()
        .on_press(move |st: &mut PopoverState| { if let Some(cb) = &st.callbacks.on_widget_gallery_add { cb(&wid_a, dsz); } })
        .motion(Spring::NONE).child(icon(icon_for_sf_symbol(SfSymbol::Plus), 12.0).color(accent));
    let meta = row().w_full().items_center().gap(6.0)
        .child(col().grow(1.0).min_w(0.0).gap(2.0).child(text(tpl.display_name.clone()).font(TextStyle::new(12.5, 680.0)).color(pri).truncate())
            .child(text(tpl.description.clone()).font(TextStyle::new(10.8, 450.0)).color(sec).max_lines(2)))
        .child(row().h(20.0).px(7.0).center().radius(6.0).fill(ped_border).child(text(localized_size_label(gal.locale, dsz)).font(TextStyle::new(10.5, 600.0)).color(sec)))
        .child(quick_add);
    col().key(format!("gal-tile-{slot_idx}")).grow(1.0).min_w(0.0).h(GALLERY_ROW_HEIGHT_DIP).padding(12.0).gap(8.0)
        .radius(16.0).continuous_corners().fill(ped_bg).hover(hover_bg).border(1.0, ped_border).hit().child(drag_stage).child(meta)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn handle_gallery_card_drag(st: &mut PopoverState, d: &rune::Drag, tx: &mut Tx, wid: &str, name: &str, sz: WidgetSize, tree: &Option<Arc<WidgetTree>>, open_detail: bool) {
    let moved = (d.dx * d.dx + d.dy * d.dy).sqrt() > 6.0;
    match d.phase {
        Phase::Down => {}
        Phase::Move => {
            if !moved || sz.is_accessory() { return; }
            let [wx, wy] = d.window_point();
            let outside = !st.is_point_in_card_dip(wx, wy);
            st.drag_out_dimmed = outside;
            if let PopoverContent::WidgetGallery(inner) = &mut st.content {
                inner.active_drag = Some(WidgetGalleryActiveDrag { widget_id: wid.into(), display_name: name.into(), size: sz, tree: tree.clone(), pointer_window_dip: [wx, wy], outside });
            }
            if let Some(screen_px) = d.screen_point() && let Some(cb) = &st.callbacks.on_widget_drag_event {
                cb(PopoverWidgetDragEvent::Move { source: PopoverWidgetDragSource::Gallery, widget_id: wid.into(), display_name: name.into(), size: sz, tree: tree.clone(), screen_px });
            }
            tx.wake_after(std::time::Duration::ZERO);
        }
        Phase::Up => {
            st.drag_out_dimmed = false;
            if let PopoverContent::WidgetGallery(inner) = &mut st.content { inner.active_drag = None; }
            if open_detail && !d.cancelled() && !moved {
                if let Some(cb) = &st.callbacks.on_widget_drag_event { cb(PopoverWidgetDragEvent::Cancel); }
                if let PopoverContent::WidgetGallery(inner) = &mut st.content {
                    inner.selected_widget_id = wid.into(); inner.selected_size = sz;
                    inner.preview_tree = inner.preview_cache.get(&(wid.into(), sz)).cloned();
                    inner.mode = WidgetGalleryMode::Detail;
                }
                if let Some(cb) = &st.callbacks.on_widget_gallery_select_size { cb(wid, sz); }
                return;
            }
            if !d.cancelled() && moved && !sz.is_accessory() && let Some(screen_px) = d.screen_point() {
                if let Some(cb) = &st.callbacks.on_widget_drag_event { cb(PopoverWidgetDragEvent::Drop { source: PopoverWidgetDragSource::Gallery, widget_id: wid.into(), size: sz, screen_px }); }
            } else if let Some(cb) = &st.callbacks.on_widget_drag_event { cb(PopoverWidgetDragEvent::Cancel); }
        }
    }
}

pub(super) fn render_gallery_drag_overlay(s: &PopoverState, gal: &WidgetGalleryState, dark: bool, reduce_transparency: bool) -> Option<El> {
    if s.drag_out_dimmed { return None; }
    let drag = gal.active_drag.as_ref().filter(|d| !d.outside)?;
    let (raw_w, raw_h) = drag.size.dimensions_dip();
    let fit = (360.0 / raw_w).min(240.0 / raw_h).min(1.0);
    let (disp_w, disp_h) = (raw_w * fit, raw_h * fit);
    let live_tree = drag.tree.as_ref().or_else(|| gal.preview_cache.get(&(drag.widget_id.clone(), drag.size)));
    let mut face = render_widget_preview_card(
        &s.photo_cache, "gal-drag-ghost-card", 98_765, drag.size, disp_w, disp_h, fit,
        live_tree.map(Arc::as_ref), &drag.display_name, gal.locale, dark, reduce_transparency,
        popover_card_border(dark), fg_primary(dark), fg_secondary(dark), fg_muted(dark), false,
    );
    if live_tree.is_none() { face = face.fill(popover_card_fill_accessible(dark, reduce_transparency)); }
    Some(el().key("gal-drag-ghost").absolute(drag.pointer_window_dip[0] - disp_w * 0.5, drag.pointer_window_dip[1] - disp_h * 0.5)
        .size(disp_w, disp_h).radius(drag.size.outer_radius_dip() * fit).continuous_corners().scale(1.02)
        .shadow(16.0, 36.0, widget_card_shadow_color(dark, true)).shadow_outside().motion(Spring::NONE).transition(Transition::none()).a11y_hidden().child(face))
}

pub(super) fn collect_missing_previews(gal: &WidgetGalleryState, live_query: &str, first_row: usize, last_row: usize) -> Vec<(String, WidgetSize)> {
    let entries = filtered_gallery_entries(gal, live_query);
    let (start, end) = (first_row.saturating_mul(2), last_row.saturating_add(1).saturating_mul(2).min(entries.len()));
    if start >= end { return Vec::new(); }
    entries[start..end].iter().filter(|(tpl, sz)| !gal.preview_cache.contains_key(&(tpl.widget_id.clone(), *sz)))
        .map(|(tpl, sz)| (tpl.widget_id.clone(), *sz)).collect()
}

//! macOS Sequoia-style Widget Gallery (`780 x 540 DIP`) with live search sidebar, category
//! badges, virtualized showcase grid with direct drag-to-desktop placement, and full detail pane.

use std::collections::BTreeMap;

use rune::{
    Color, El, ScrollFade, ScrollSpec, Spring, TextStyle, col, el, icon, row, spacer, text,
    text_input,
};
use shell_widget_ir::{SfSymbol, WidgetCategory, WidgetSize, WidgetTree};

use crate::colors::{
    accent_blue_for, fg_muted, fg_primary, fg_secondary, popover_card_border,
    popover_card_fill_accessible, popover_hover_fill, popover_separator,
    widget_settings_accent_palette, widget_settings_swatch_color,
};
use crate::i18n::UiLocale;
use crate::tokens::{CC_GAP_DIP, CC_PAD_DIP};
use crate::widget_renderer::{WidgetGalleryTemplate, icon_for_sf_symbol};

use super::model::{PopoverContent, PopoverState};
use super::widget_gallery_grid::{
    collect_missing_previews, handle_gallery_card_drag, render_gallery_browse_pane,
    render_widget_preview_card,
};

/// Width (DIPs) of the Widget Gallery popover window.
pub const WIDGET_GALLERY_WIDTH_DIP: f32 = 780.0;
/// Height (DIPs) of the Widget Gallery popover window.
pub const WIDGET_GALLERY_HEIGHT_DIP: f32 = 540.0;

/// Active view mode inside the Widget Gallery detail stage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum WidgetGalleryMode {
    #[default]
    BrowseGrid,
    Detail,
}

/// Optional size filter chip active inside `BrowseGrid` mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum WidgetGallerySizeFilter {
    #[default]
    AllDesktop,
    Small,
    Medium,
    Large,
    Accessory,
}

/// Live in-gallery pointer drag session lifted above the Widget Gallery grid/detail card.
#[derive(Clone, Debug, PartialEq)]
pub struct WidgetGalleryActiveDrag {
    pub widget_id: String,
    pub display_name: String,
    pub size: WidgetSize,
    pub tree: Option<WidgetTree>,
    pub pointer_window_dip: [f32; 2],
    pub outside: bool,
}

/// Interactive state rendered inside [`PopoverContent::WidgetGallery`].
#[derive(Clone, Debug, PartialEq)]
pub struct WidgetGalleryState {
    pub templates: Vec<WidgetGalleryTemplate>,
    pub selected_category: Option<WidgetCategory>,
    pub selected_widget_id: String,
    pub selected_size: WidgetSize,
    pub preview_tree: Option<WidgetTree>,
    pub mode: WidgetGalleryMode,
    pub size_filter: WidgetGallerySizeFilter,
    pub search_query: String,
    pub visible_row_range: (usize, usize),
    pub preview_cache: BTreeMap<(String, WidgetSize), WidgetTree>,
    pub active_drag: Option<WidgetGalleryActiveDrag>,
    pub locale: UiLocale,
}

pub(super) fn localized_size_label(locale: UiLocale, sz: WidgetSize) -> &'static str {
    match (locale, sz) {
        (UiLocale::EnUs, WidgetSize::Small) => "S",
        (UiLocale::EnUs, WidgetSize::Medium) => "M",
        (UiLocale::EnUs, WidgetSize::Large) => "L",
        (UiLocale::EnUs, WidgetSize::XLarge) => "XL",
        (UiLocale::EnUs, WidgetSize::AccCircular) => "Circle",
        (UiLocale::EnUs, WidgetSize::AccCorner) => "Corner",
        (UiLocale::EnUs, WidgetSize::AccRect) => "Rect",
        (UiLocale::EnUs, WidgetSize::AccInline) => "Inline",
        (UiLocale::ZhTw | UiLocale::ZhHk, WidgetSize::Small) => "小",
        (UiLocale::ZhTw | UiLocale::ZhHk, WidgetSize::Medium) => "中",
        (UiLocale::ZhTw | UiLocale::ZhHk, WidgetSize::Large) => "大",
        (UiLocale::ZhTw | UiLocale::ZhHk, WidgetSize::XLarge) => "特大",
        (UiLocale::ZhTw | UiLocale::ZhHk, WidgetSize::AccCircular) => "圓形",
        (UiLocale::ZhTw | UiLocale::ZhHk, WidgetSize::AccCorner) => "角標",
        (UiLocale::ZhTw | UiLocale::ZhHk, WidgetSize::AccRect) => "緊湊",
        (UiLocale::ZhTw | UiLocale::ZhHk, WidgetSize::AccInline) => "單行",
        (UiLocale::ZhCn, WidgetSize::Small) => "小",
        (UiLocale::ZhCn, WidgetSize::Medium) => "中",
        (UiLocale::ZhCn, WidgetSize::Large) => "大",
        (UiLocale::ZhCn, WidgetSize::XLarge) => "特大",
        (UiLocale::ZhCn, WidgetSize::AccCircular) => "圆形",
        (UiLocale::ZhCn, WidgetSize::AccCorner) => "角标",
        (UiLocale::ZhCn, WidgetSize::AccRect) => "紧凑",
        (UiLocale::ZhCn, WidgetSize::AccInline) => "单行",
    }
}

pub(super) fn widget_gallery_body(
    s: &PopoverState,
    gal: &WidgetGalleryState,
    dark: bool,
    reduce_transparency: bool,
) -> El {
    let strings = gal.locale.strings();
    let pri = fg_primary(dark);
    let sec = fg_secondary(dark);
    let mut_fg = fg_muted(dark);
    let card_bg = popover_card_fill_accessible(dark, reduce_transparency);
    let card_border = popover_card_border(dark);
    let hover_bg = popover_hover_fill(dark);
    let sep = popover_separator(dark);
    let accent = accent_blue_for(dark);

    let sidebar = render_category_sidebar(
        s,
        gal,
        pri,
        sec,
        mut_fg,
        card_bg,
        card_border,
        hover_bg,
        accent,
    );
    let right_stage = match gal.mode {
        WidgetGalleryMode::BrowseGrid => render_gallery_browse_pane(
            s,
            gal,
            dark,
            reduce_transparency,
            pri,
            sec,
            mut_fg,
            card_bg,
            card_border,
            hover_bg,
            accent,
        ),
        WidgetGalleryMode::Detail => {
            let selected_tpl = gal
                .templates
                .iter()
                .find(|t| t.widget_id == gal.selected_widget_id)
                .or_else(|| gal.templates.first());
            match selected_tpl {
                Some(tpl) => render_gallery_detail(
                    s,
                    gal,
                    tpl,
                    dark,
                    reduce_transparency,
                    pri,
                    sec,
                    mut_fg,
                    card_bg,
                    card_border,
                    hover_bg,
                    accent,
                ),
                None => col()
                    .grow(1.0)
                    .h_full()
                    .center()
                    .child(text(strings.widget_gallery_empty).font(TextStyle::new(13.0, 500.0)).color(sec)),
            }
        }
    };

    row()
        .key("popover-widget-gallery")
        .w_full()
        .h_full()
        .padding(CC_PAD_DIP)
        .gap(CC_GAP_DIP)
        .child(sidebar)
        .child(el().w(1.0).h_full().fill(sep))
        .child(right_stage)
}

#[allow(clippy::too_many_arguments)]
fn render_gallery_search_box(
    s: &PopoverState,
    placeholder: &str,
    pri: Color,
    mut_fg: Color,
    card_bg: Color,
    card_border: Color,
    accent: Color,
) -> El {
    let search_input = text_input(&s.gallery_search_edit, TextStyle::new(12.0, 480.0))
        .key("gal-search-input")
        .label(placeholder)
        .single_line()
        .grow(1.0)
        .min_w(0.0)
        .color(pri)
        .caret(accent, accent.alpha(0.32))
        .placeholder(placeholder, mut_fg)
        .on_edit(|st: &mut PopoverState| &mut st.gallery_search_edit)
        .on_input_change(|st: &mut PopoverState, _tx| {
            let mut req = Vec::new();
            let q = st.gallery_search_edit.text.clone();
            if let PopoverContent::WidgetGallery(inner) = &mut st.content {
                inner.search_query = q.clone();
                inner.visible_row_range = (0, 3);
                inner.mode = WidgetGalleryMode::BrowseGrid;
                inner.active_drag = None;
                req = collect_missing_previews(inner, &q, 0, 3);
            }
            if !req.is_empty()
                && let Some(cb) = &st.callbacks.on_widget_gallery_request_previews
            {
                cb(req);
            }
        });

    row()
        .key("gal-search-box")
        .w_full()
        .h(30.0)
        .px(8.0)
        .gap(6.0)
        .items_center()
        .radius(8.0)
        .fill(card_bg)
        .border(1.0, card_border)
        .child(icon(icon_for_sf_symbol(SfSymbol::Search), 12.0).color(mut_fg))
        .child(search_input)
}

#[allow(clippy::too_many_arguments)]
fn render_category_sidebar(
    s: &PopoverState,
    gal: &WidgetGalleryState,
    pri: Color,
    sec: Color,
    mut_fg: Color,
    card_bg: Color,
    card_border: Color,
    hover_bg: Color,
    accent: Color,
) -> El {
    let strings = gal.locale.strings();
    let palette = widget_settings_accent_palette();
    let badge_col = |i: usize| widget_settings_swatch_color(palette[i % palette.len()].0);
    let categories = [
        (None, strings.widget_cat_all, SfSymbol::Layers, accent),
        (Some(WidgetCategory::Clock), strings.widget_cat_clock, SfSymbol::Clock, badge_col(3)),
        (Some(WidgetCategory::Weather), strings.widget_cat_weather, SfSymbol::CloudSun, badge_col(5)),
        (
            Some(WidgetCategory::Productivity),
            strings.widget_cat_productivity,
            SfSymbol::CheckCircle,
            badge_col(2),
        ),
        (Some(WidgetCategory::System), strings.widget_cat_system, SfSymbol::Cpu, badge_col(1)),
        (Some(WidgetCategory::Media), strings.widget_cat_media, SfSymbol::MusicNote, badge_col(4)),
        (Some(WidgetCategory::Finance), strings.widget_cat_finance, SfSymbol::ChartLineUp, badge_col(1)),
        (Some(WidgetCategory::Photos), strings.widget_cat_photos, SfSymbol::Photo, badge_col(4)),
        (Some(WidgetCategory::Utilities), strings.widget_cat_utilities, SfSymbol::Bolt, badge_col(0)),
    ];

    let mut list = col().w_full().gap(2.0);
    for (idx, (cat, name, sym, dot_col)) in categories.into_iter().enumerate() {
        let selected = gal.selected_category == cat;
        let count = gal
            .templates
            .iter()
            .filter(|t| cat.is_none_or(|c| t.category == c))
            .count();
        let pill = row()
            .size(20.0, 20.0)
            .center()
            .radius(5.5)
            .fill(if selected {
                Color::WHITE.alpha(0.24)
            } else {
                dot_col.alpha(0.18)
            })
            .child(icon(icon_for_sf_symbol(sym), 11.5).color(if selected {
                Color::WHITE
            } else {
                dot_col
            }));

        list = list.child(
            row()
                .key(format!("gal-cat-{idx}"))
                .role("button")
                .label(name)
                .w_full()
                .min_h(30.0)
                .px(7.0)
                .gap(7.0)
                .items_center()
                .radius(8.0)
                .fill(if selected { accent } else { Color::TRANSPARENT })
                .hover(if selected { accent } else { hover_bg })
                .hit()
                .on_press(move |st: &mut PopoverState| {
                    let q = st.gallery_search_edit.text.clone();
                    let mut req = Vec::new();
                    if let PopoverContent::WidgetGallery(inner) = &mut st.content {
                        inner.selected_category = cat;
                        inner.mode = WidgetGalleryMode::BrowseGrid;
                        inner.visible_row_range = (0, 3);
                        inner.active_drag = None;
                        if let Some(first) = inner
                            .templates
                            .iter()
                            .find(|t| cat.is_none_or(|c| t.category == c))
                        {
                            inner.selected_widget_id = first.widget_id.clone();
                            inner.selected_size = first.default_size;
                        }
                        req = collect_missing_previews(inner, &q, 0, 3);
                    }
                    if let Some(cb) = &st.callbacks.on_widget_gallery_select_category {
                        cb(cat);
                    }
                    if !req.is_empty()
                        && let Some(cb) = &st.callbacks.on_widget_gallery_request_previews
                    {
                        cb(req);
                    }
                })
                .motion(Spring::NONE)
                .child(pill)
                .child(
                    text(name)
                        .font(TextStyle::new(12.0, if selected { 620.0 } else { 500.0 }))
                        .color(if selected { Color::WHITE } else { pri })
                        .grow(1.0)
                        .truncate(),
                )
                .child(
                    text(format!("{count}"))
                        .font(TextStyle::new(10.5, 550.0))
                        .color(if selected { Color::WHITE.alpha(0.82) } else { mut_fg }),
                ),
        );
    }

    col()
        .w(184.0)
        .h_full()
        .min_h(0.0)
        .gap(8.0)
        .child(
            text(strings.widget_gallery_title)
                .font(TextStyle::new(15.0, 720.0))
                .color(pri),
        )
        .child(render_gallery_search_box(
            s,
            strings.widget_gallery_search,
            pri,
            mut_fg,
            card_bg,
            card_border,
            accent,
        ))
        .child(
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .scroll_fade(ScrollFade::feather(14.0))
                .child(list),
        )
        .child(
            row()
                .w_full()
                .padding(8.0)
                .gap(6.0)
                .items_center()
                .radius(9.0)
                .fill(card_bg)
                .border(1.0, card_border)
                .child(icon(icon_for_sf_symbol(SfSymbol::Sparkles), 12.0).color(accent))
                .child(
                    text(strings.widget_gallery_drag_hint)
                        .font(TextStyle::new(10.5, 500.0))
                        .color(sec)
                        .max_lines(2)
                        .grow(1.0),
                ),
        )
}

#[allow(clippy::too_many_arguments)]
fn render_gallery_detail(
    s: &PopoverState,
    gal: &WidgetGalleryState,
    tpl: &WidgetGalleryTemplate,
    dark: bool,
    reduce_transparency: bool,
    pri: Color,
    sec: Color,
    mut_fg: Color,
    card_bg: Color,
    card_border: Color,
    hover_bg: Color,
    accent: Color,
) -> El {
    let strings = gal.locale.strings();
    let size_chips = render_size_selector(gal, tpl, card_bg, hover_bg, pri, accent);
    let active_tree = gal
        .preview_cache
        .get(&(tpl.widget_id.clone(), gal.selected_size))
        .or(gal.preview_tree.as_ref());
    let (raw_w, raw_h) = gal.selected_size.dimensions_dip();
    let stage = render_detail_stage(
        s,
        gal,
        tpl,
        active_tree,
        dark,
        reduce_transparency,
        pri,
        sec,
        mut_fg,
        card_bg,
        card_border,
    );

    let add_wid = tpl.widget_id.clone();
    let add_sz = gal.selected_size;
    let add_btn_lbl = if add_sz.is_accessory() {
        strings.widget_gallery_add_nc
    } else {
        strings.widget_gallery_add
    };

    col()
        .key("gal-detail-pane")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .min_h(0.0)
        .gap(10.0)
        .child(
            row()
                .w_full()
                .items_center()
                .gap(8.0)
                .child(
                    row()
                        .key("gal-back-browse")
                        .role("button")
                        .label(strings.widget_gallery_back_all)
                        .h(26.0)
                        .px(10.0)
                        .gap(4.0)
                        .center()
                        .radius(8.0)
                        .fill(card_bg)
                        .hover(hover_bg)
                        .border(1.0, card_border)
                        .hit()
                        .on_press(|st: &mut PopoverState| {
                            if let PopoverContent::WidgetGallery(inner) = &mut st.content {
                                inner.mode = WidgetGalleryMode::BrowseGrid;
                                inner.active_drag = None;
                            }
                        })
                        .motion(Spring::NONE)
                        .child(icon(icon_for_sf_symbol(SfSymbol::ChevronUp), 11.0).color(sec))
                        .child(
                            text(strings.widget_gallery_back_all)
                                .font(TextStyle::new(11.5, 600.0))
                                .color(pri),
                        ),
                )
                .child(spacer())
                .child(
                    text(format!("{} × {}", raw_w as i32, raw_h as i32))
                        .font(TextStyle::new(11.0, 500.0))
                        .color(mut_fg),
                ),
        )
        .child(
            col()
                .w_full()
                .gap(2.0)
                .child(
                    text(tpl.display_name.clone())
                        .font(TextStyle::new(17.0, 720.0))
                        .color(pri),
                )
                .child(
                    text(tpl.description.clone())
                        .font(TextStyle::new(12.0, 450.0))
                        .color(sec)
                        .max_lines(2),
                ),
        )
        .child(size_chips)
        .child(stage)
        .child(
            row()
                .w_full()
                .items_center()
                .child(
                    text(if add_sz.is_accessory() {
                        ""
                    } else {
                        strings.widget_gallery_drag_hint
                    })
                    .font(TextStyle::new(11.0, 480.0))
                    .color(mut_fg),
                )
                .child(spacer())
                .child(
                    row()
                        .key("gal-add-widget-btn")
                        .role("button")
                        .label(add_btn_lbl)
                        .min_h(32.0)
                        .px(16.0)
                        .center()
                        .radius(9.0)
                        .fill(accent)
                        .hover(accent)
                        .hit()
                        .on_press(move |st: &mut PopoverState| {
                            if let Some(cb) = &st.callbacks.on_widget_gallery_add {
                                cb(&add_wid, add_sz);
                            }
                        })
                        .motion(Spring::NONE)
                        .child(
                            text(add_btn_lbl)
                                .font(TextStyle::new(12.5, 650.0))
                                .color(Color::WHITE),
                        ),
                ),
        )
}

#[allow(clippy::too_many_arguments)]
fn render_detail_stage(
    s: &PopoverState,
    gal: &WidgetGalleryState,
    tpl: &WidgetGalleryTemplate,
    active_tree: Option<&WidgetTree>,
    dark: bool,
    reduce_transparency: bool,
    pri: Color,
    sec: Color,
    mut_fg: Color,
    card_bg: Color,
    card_border: Color,
) -> El {
    let (raw_w, raw_h) = gal.selected_size.dimensions_dip();
    let fit_scale = (440.0 / raw_w).min(248.0 / raw_h).min(1.0);
    let disp_w = raw_w * fit_scale;
    let disp_h = raw_h * fit_scale;

    let is_dragging_detail = gal.active_drag.as_ref().is_some_and(|d| !d.outside);
    let preview_card = render_widget_preview_card(
        &s.photo_cache,
        "gal-detail-card",
        99_999,
        gal.selected_size,
        disp_w,
        disp_h,
        fit_scale,
        active_tree,
        &tpl.display_name,
        gal.locale,
        dark,
        reduce_transparency,
        card_border,
        pri,
        sec,
        mut_fg,
        false,
    )
    .opacity(if is_dragging_detail { 0.28 } else { 1.0 });

    let wid_drag = tpl.widget_id.clone();
    let name_drag = tpl.display_name.clone();
    let tree_drag = active_tree.cloned();
    let sz_drag = gal.selected_size;

    col()
        .key("gal-detail-stage")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .radius(18.0)
        .continuous_corners()
        .fill(card_bg)
        .border(1.0, card_border)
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
                false,
            );
        })
        .motion(Spring::NONE)
        .child(preview_card)
}

fn render_size_selector(
    gal: &WidgetGalleryState,
    tpl: &WidgetGalleryTemplate,
    card_bg: Color,
    hover_bg: Color,
    pri: Color,
    accent: Color,
) -> El {
    let mut r = row().w_full().gap(5.0);
    for (idx, &sz) in tpl.supported_sizes.iter().enumerate() {
        let selected = gal.selected_size == sz;
        let wid = tpl.widget_id.clone();
        let lbl = localized_size_label(gal.locale, sz);
        r = r.child(
            row()
                .key(format!("gal-sz-{idx}"))
                .role("button")
                .label(format!("Size {lbl}"))
                .min_h(26.0)
                .px(10.0)
                .center()
                .radius(7.0)
                .fill(if selected { accent } else { card_bg })
                .hover(if selected { accent } else { hover_bg })
                .hit()
                .on_press(move |st: &mut PopoverState| {
                    if let PopoverContent::WidgetGallery(inner) = &mut st.content {
                        inner.selected_size = sz;
                        inner.preview_tree = inner.preview_cache.get(&(wid.clone(), sz)).cloned();
                    }
                    if let Some(cb) = &st.callbacks.on_widget_gallery_select_size {
                        cb(&wid, sz);
                    }
                })
                .motion(Spring::NONE)
                .child(
                    text(lbl)
                        .font(TextStyle::new(11.5, 650.0))
                        .color(if selected { Color::WHITE } else { pri }),
                ),
        );
    }
    r
}

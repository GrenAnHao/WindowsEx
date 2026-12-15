//! Notification Center top shelf rendering up to 4 Accessory widget tiles (`AccRect`) in a
//! strictly clipped 2-column Bento grid with interactive widget & Gallery/AOD controls.

use std::collections::HashMap;

use rune::{El, Pixels, Spring, TextStyle, col, icon, row, spacer, text};
use shell_widget_ir::{SfSymbol, WidgetBackground, WidgetRenderMode};

use crate::colors::{
    accent_blue_for, fg_primary, fg_secondary, popover_card_fill_accessible,
    popover_hover_fill, widget_inner_platter_rim,
};
use crate::i18n::UiLocale;
use crate::tokens::CC_GAP_DIP;
use crate::widget_renderer::{
    DesktopWidgetItemView, WidgetNodeActionCallback, icon_for_sf_symbol,
    render_accessory_skeleton, render_widget_tree_localized_with_photos, resolve_widget_palette,
};

use super::model::{PopoverContent, PopoverState};
use super::notification::NotificationCenterState;

const NC_ACCESSORY_HEADER_HEIGHT_DIP: f32 = 24.0;
const NC_ACCESSORY_TILE_HEIGHT_DIP: f32 = 66.0;
const NC_ACCESSORY_ROW_GAP_DIP: f32 = 6.0;

/// Maximum strip height (DIPs) occupied when 3–4 Accessory widgets are mounted in a 2×2 grid.
pub const NC_ACCESSORY_STRIP_HEIGHT_DIP: f32 = NC_ACCESSORY_HEADER_HEIGHT_DIP
    + NC_ACCESSORY_ROW_GAP_DIP
    + NC_ACCESSORY_TILE_HEIGHT_DIP * 2.0
    + NC_ACCESSORY_ROW_GAP_DIP;

/// Returns rendered height (DIPs) of the Accessory shelf alone (`0.0` / `96.0` / `168.0`).
pub fn nc_accessory_strip_height_for_count(count: usize) -> f32 {
    if count == 0 {
        0.0
    } else if count <= 2 {
        NC_ACCESSORY_HEADER_HEIGHT_DIP + NC_ACCESSORY_ROW_GAP_DIP + NC_ACCESSORY_TILE_HEIGHT_DIP
    } else {
        NC_ACCESSORY_STRIP_HEIGHT_DIP
    }
}

/// Returns additional height (DIPs) reserved in Notification Center when `accessory_widgets` is
/// populated (`0.0` when empty so legacy Notification Center dimensions stay unchanged).
pub fn compute_nc_accessory_section_height_dip(nc: &NotificationCenterState) -> f32 {
    let strip_h = nc_accessory_strip_height_for_count(nc.accessory_widgets.len());
    if strip_h <= 0.0 {
        0.0
    } else {
        strip_h + CC_GAP_DIP
    }
}

struct NcAccessorySlotCtx<'a> {
    mode: WidgetRenderMode,
    dark: bool,
    reduce_transparency: bool,
    aod_mode: bool,
    card_bg: rune::Color,
    locale: UiLocale,
    photo_cache: &'a HashMap<String, Pixels>,
    on_widget_node_action: &'a Option<WidgetNodeActionCallback>,
}

/// Renders the compact 2-column Bento Accessory shelf + Add/AOD pills inside Notification Center.
pub(super) fn render_nc_accessory_strip(
    nc: &NotificationCenterState,
    photo_cache: &HashMap<String, Pixels>,
    dark: bool,
    reduce_transparency: bool,
    on_widget_node_action: Option<WidgetNodeActionCallback>,
) -> El {
    let s = nc.locale.strings();
    let pri = fg_primary(dark);
    let sec = fg_secondary(dark);
    let card_bg = popover_card_fill_accessible(dark, reduce_transparency);
    let hover_bg = popover_hover_fill(dark);
    let accent = accent_blue_for(dark);
    let next_aod = !nc.aod_mode;
    let gallery_lbl = s.widget_gallery_title;

    let top_row = row()
        .w_full()
        .h(NC_ACCESSORY_HEADER_HEIGHT_DIP)
        .items_center()
        .child(
            text(s.menubar_widgets)
                .font(TextStyle::new(11.5, 650.0))
                .color(sec),
        )
        .child(spacer())
        .child(
            row()
                .gap(6.0)
                .items_center()
                .child(
                    row()
                        .key("nc-edit-widgets")
                        .role("button")
                        .label(gallery_lbl)
                        .h(22.0)
                        .px(8.0)
                        .gap(4.0)
                        .items_center()
                        .radius(11.0)
                        .continuous_corners()
                        .fill(card_bg)
                        .hover(hover_bg)
                        .hit()
                        .on_press(|st: &mut PopoverState| {
                            if let Some(cb) = &st.callbacks.on_menu_action {
                                cb("widgets:gallery");
                            }
                        })
                        .motion(Spring::NONE)
                        .child(icon(icon_for_sf_symbol(SfSymbol::Plus), 11.0).color(sec))
                        .child(text(gallery_lbl).font(TextStyle::new(11.0, 600.0)).color(pri)),
                )
                .child(
                    row()
                        .key("nc-toggle-aod")
                        .role("button")
                        .label(s.widget_nc_aod)
                        .h(22.0)
                        .px(8.0)
                        .gap(4.0)
                        .items_center()
                        .radius(11.0)
                        .continuous_corners()
                        .fill(if nc.aod_mode { accent } else { card_bg })
                        .hover(if nc.aod_mode { accent } else { hover_bg })
                        .hit()
                        .on_press(move |st: &mut PopoverState| {
                            if let PopoverContent::NotificationCenter(inner) = &mut st.content {
                                inner.aod_mode = next_aod;
                            }
                            if let Some(cb) = &st.callbacks.on_toggle_nc_aod {
                                cb(next_aod);
                            }
                        })
                        .motion(Spring::NONE)
                        .child(icon(icon_for_sf_symbol(SfSymbol::Moon), 11.0).color(
                            if nc.aod_mode { rune::Color::WHITE } else { sec },
                        ))
                        .child(
                            text(s.widget_nc_aod)
                                .font(TextStyle::new(11.0, 600.0))
                                .color(if nc.aod_mode { rune::Color::WHITE } else { pri }),
                        ),
                ),
        );

    let mode = if nc.aod_mode {
        WidgetRenderMode::Vibrant
    } else {
        WidgetRenderMode::FullColor
    };
    let slot_ctx = NcAccessorySlotCtx {
        mode,
        dark,
        reduce_transparency,
        aod_mode: nc.aod_mode,
        card_bg,
        locale: nc.locale,
        photo_cache,
        on_widget_node_action: &on_widget_node_action,
    };

    let visible: Vec<(usize, &DesktopWidgetItemView)> =
        nc.accessory_widgets.iter().take(4).enumerate().collect();
    let strip_h = nc_accessory_strip_height_for_count(visible.len());

    let mut strip = col()
        .key("nc-accessory-widgets")
        .w_full()
        .h(strip_h)
        .gap(NC_ACCESSORY_ROW_GAP_DIP)
        .radius(10.0)
        .continuous_corners()
        .clip_rounded(10.0)
        .child(top_row);

    for chunk in visible.chunks(2) {
        let mut r = row().w_full().h(NC_ACCESSORY_TILE_HEIGHT_DIP).gap(6.0);
        for &(idx, item) in chunk {
            r = r.child(render_accessory_slot(idx, item, &slot_ctx));
        }
        strip = strip.child(r);
    }

    strip
}

fn render_accessory_slot(
    idx: usize,
    item: &DesktopWidgetItemView,
    ctx: &NcAccessorySlotCtx<'_>,
) -> El {
    let widget_id = item.widget_id.clone();
    let custom_bg = item
        .tree
        .as_ref()
        .map(|t| &t.background)
        .unwrap_or(&WidgetBackground::SystemGlass);
    let palette = resolve_widget_palette(
        custom_bg,
        ctx.mode,
        ctx.dark,
        ctx.reduce_transparency,
        false,
        ctx.aod_mode,
    );
    let has_custom_gradient =
        !ctx.aod_mode && !matches!(custom_bg, WidgetBackground::SystemGlass);

    let (rim_top, rim_bot) = if has_custom_gradient {
        (palette.rim_top, palette.rim_bottom)
    } else {
        widget_inner_platter_rim(ctx.dark, ctx.dark)
    };

    let mut slot = col()
        .key(format!("nc-acc-{idx}"))
        .role("button")
        .label(item.display_name.clone())
        .grow(1.0)
        .min_w(0.0)
        .h(NC_ACCESSORY_TILE_HEIGHT_DIP)
        .radius(10.0)
        .continuous_corners()
        .clip_rounded(10.0)
        .border_gradient(0.75, rim_top, rim_bot)
        .hover_brightness(1.08)
        .hit()
        .on_press(move |st: &mut PopoverState| {
            if let Some(cb) = &st.callbacks.on_menu_action {
                cb(&format!("widgets:nc_tap:{widget_id}"));
            }
        })
        .motion(Spring::NONE);

    slot = if has_custom_gradient {
        slot.gradient(palette.bg_top, palette.bg_bottom)
    } else {
        slot.fill(ctx.card_bg)
    };

    if let Some(tree) = item.tree.as_ref().filter(|t| !t.skeleton_loading) {
        slot.child(render_widget_tree_localized_with_photos(
            item.instance_id,
            tree,
            &palette,
            ctx.dark,
            ctx.locale,
            ctx.on_widget_node_action.clone(),
            Some(ctx.photo_cache),
        ))
    } else {
        slot.child(render_accessory_skeleton(
            item.instance_id,
            shell_widget_ir::WidgetSize::AccRect,
            ctx.dark,
        ))
    }
}

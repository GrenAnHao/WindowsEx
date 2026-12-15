use std::collections::HashMap;

use rune::{
    Color, El, Pixels, ScrollFade, ScrollSpec, Spring, SurfaceFit, TextStyle, col, el, icon, row,
    spacer, text,
};

use crate::colors::{
    accent_blue, cc_pill_press_energize_fill, fallback_monogram, fallback_tile_gradient, fg_muted,
    fg_primary, fg_secondary, popover_card_border, popover_card_fill_accessible,
    popover_hover_fill, popover_separator, srgb_rgba,
};
use crate::i18n::{I18nStrings, UiLocale};
use crate::motion::{
    GLASS_PRESS_PILL_SCALE, GLASS_PRESS_ROW_SCALE, ShellMotionProfile, glass_press_motion_pair,
};
use crate::tokens::{CC_GAP_DIP, CC_PAD_DIP, CONTROL_CENTER_WIDTH_DIP};

use super::icons::{CC_CHEVRON_RIGHT_ICON, DND_MOON_ICON, NC_BELL_ICON, NC_DISMISS_X_ICON};
use super::model::{PopoverContent, PopoverState, RgbaImage};

/// Width (DIPs) of the Notification Center popover anchored beneath the MenuBar clock.
pub const NOTIFICATION_CENTER_WIDTH_DIP: f32 = CONTROL_CENTER_WIDTH_DIP;
/// Header bar height (DIPs) inside the Notification Center popover.
pub const NC_HEADER_HEIGHT_DIP: f32 = 34.0;
/// Application group header row height (DIPs) (`[16×16 icon] App Name [Clear Group]`).
pub const NC_GROUP_HEADER_HEIGHT_DIP: f32 = 24.0;
/// Vertical gap (DIPs) between distinct application notification groups.
pub const NC_GROUP_GAP_DIP: f32 = 10.0;
/// Base height (DIPs) of a single notification card (time row + title + body).
pub const NC_CARD_HEIGHT_DIP: f32 = 72.0;
/// Extra height (DIPs) added when a notification card includes an attribution row (e.g. `通过 Microsoft Edge`).
pub const NC_CARD_ATTRIBUTION_EXTRA_DIP: f32 = 16.0;
/// Extra height (DIPs) added when a collapsed group card displays the `+N 个通知` pill.
pub const NC_CARD_MORE_BADGE_EXTRA_DIP: f32 = 28.0;
/// Vertical gap (DIPs) between notification cards inside an expanded group.
pub const NC_CARD_GAP_DIP: f32 = 6.0;
/// Empty-state canvas height (DIPs) when no notifications are present.
pub const NC_EMPTY_HEIGHT_DIP: f32 = 132.0;
/// Footer action row height (DIPs) for `"Notification Settings…"`.
pub const NC_FOOTER_HEIGHT_DIP: f32 = 30.0;
/// Maximum height (DIPs) of the scrollable grouped notification list viewport.
pub const NC_MAX_LIST_HEIGHT_DIP: f32 = 460.0;
/// Legacy constant preserved for backwards compatibility.
pub const NC_MAX_VISIBLE_CARDS: usize = 5;

/// Pure-Rust notification card payload rendered inside [`PopoverContent::NotificationCenter`].
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct NotificationItemView {
    pub id: u32,
    pub group_key: String,
    pub app_name: String,
    pub attribution: String,
    pub title: String,
    pub body: String,
    pub relative_time: String,
    pub icon_key: String,
    pub icon: Option<RgbaImage>,
}

/// Live state for the MenuBar Clock Notification Center popover (`320 DIP` Liquid Glass panel)
/// with per-application grouped aggregation, inline icons, and click-to-activate support.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct NotificationCenterState {
    pub items: Vec<NotificationItemView>,
    pub expanded_groups: Vec<String>,
    pub do_not_disturb: bool,
    pub accessory_widgets: Vec<crate::widget_renderer::DesktopWidgetItemView>,
    pub aod_mode: bool,
    pub locale: UiLocale,
}

/// Aggregated application group derived deterministically from [`NotificationCenterState::items`].
pub struct NotificationGroup<'a> {
    pub group_key: String,
    pub app_name: &'a str,
    pub icon_key: &'a str,
    pub items: Vec<&'a NotificationItemView>,
}

/// Groups notification items by canonical `group_key` (falling back to lowercased `app_name`),
/// preserving newest-application-first order.
pub fn group_notification_items(items: &[NotificationItemView]) -> Vec<NotificationGroup<'_>> {
    let mut index_by_key: HashMap<String, usize> = HashMap::new();
    let mut groups: Vec<NotificationGroup<'_>> = Vec::new();

    for item in items {
        let key = if !item.group_key.trim().is_empty() {
            item.group_key.trim().to_ascii_lowercase()
        } else if !item.app_name.trim().is_empty() {
            item.app_name.trim().to_ascii_lowercase()
        } else {
            "windows".to_string()
        };
        if let Some(&idx) = index_by_key.get(&key) {
            groups[idx].items.push(item);
        } else {
            let idx = groups.len();
            index_by_key.insert(key.clone(), idx);
            let app_name = if item.app_name.trim().is_empty() {
                "Windows"
            } else {
                item.app_name.as_str()
            };
            groups.push(NotificationGroup {
                group_key: key,
                app_name,
                icon_key: item.icon_key.as_str(),
                items: vec![item],
            });
        }
    }
    groups
}

fn notification_card_height_dip(item: &NotificationItemView, show_more_pill: bool) -> f32 {
    let mut h = NC_CARD_HEIGHT_DIP;
    if !item.attribution.trim().is_empty() {
        h += NC_CARD_ATTRIBUTION_EXTRA_DIP;
    }
    if show_more_pill {
        h += NC_CARD_MORE_BADGE_EXTRA_DIP;
    }
    h
}

/// Computes `(viewport_height_dip, needs_scroll)` for [`NotificationCenterState`]'s grouped list.
pub fn compute_notification_center_list_height_dip(nc: &NotificationCenterState) -> (f32, bool) {
    if nc.items.is_empty() {
        return (NC_EMPTY_HEIGHT_DIP, false);
    }
    let groups = group_notification_items(&nc.items);
    let mut total_h = 0.0_f32;
    for (g_idx, grp) in groups.iter().enumerate() {
        if g_idx > 0 {
            total_h += NC_GROUP_GAP_DIP;
        }
        total_h += NC_GROUP_HEADER_HEIGHT_DIP + 4.0;
        let is_expanded = nc.expanded_groups.iter().any(|k| k == &grp.group_key);
        if is_expanded {
            for (c_idx, item) in grp.items.iter().enumerate() {
                if c_idx > 0 {
                    total_h += NC_CARD_GAP_DIP;
                }
                total_h += notification_card_height_dip(item, false);
            }
        } else if let Some(first) = grp.items.first() {
            total_h += notification_card_height_dip(first, grp.items.len() > 1);
        }
    }
    if total_h > NC_MAX_LIST_HEIGHT_DIP {
        (NC_MAX_LIST_HEIGHT_DIP, true)
    } else {
        (total_h.max(NC_CARD_HEIGHT_DIP), false)
    }
}

fn render_notification_icon_badge(
    icon_key: &str,
    app_name: &str,
    size_dip: f32,
    radius_dip: f32,
    icon_map: &HashMap<String, Pixels>,
    dark: bool,
) -> El {
    if !icon_key.is_empty()
        && let Some(px) = icon_map.get(icon_key)
    {
        return el()
            .size(size_dip, size_dip)
            .radius(radius_dip)
            .clip_rounded(radius_dip)
            .pixels_fit(px, SurfaceFit::Fit)
            .motion(Spring::NONE);
    }
    let monogram = fallback_monogram(app_name, icon_key);
    let (top, bot) = fallback_tile_gradient(app_name);
    el().size(size_dip, size_dip)
        .center()
        .radius(radius_dip)
        .continuous_corners()
        .gradient(top, bot)
        .border(
            1.0,
            if dark {
                Color::WHITE.alpha(0.16)
            } else {
                srgb_rgba(0, 0, 0, 0.12)
            },
        )
        .child(
            text(monogram)
                .font(TextStyle::new((size_dip * 0.56).max(9.0), 650.0))
                .color(Color::WHITE.alpha(0.95))
                .motion(Spring::NONE),
        )
}

struct NotificationPalette {
    primary: Color,
    secondary: Color,
    muted: Color,
    hover_bg: Color,
    pill_press: Color,
    card_bg: Color,
    card_border: Color,
    card_hover_bg: Color,
    pill_bg: Color,
    dnd_active_bg: Color,
    dark: bool,
    reduce_motion: bool,
    press_down_anim: rune::Anim,
    press_up_anim: rune::Anim,
}

fn render_notification_header(
    nc: &NotificationCenterState,
    strings: &I18nStrings,
    p: &NotificationPalette,
) -> El {
    let mut header_left = row().gap(6.0).center_y().child(
        text(strings.nc_title)
            .font(TextStyle::new(15.0, 660.0))
            .color(p.primary)
            .motion(Spring::NONE),
    );
    if !nc.items.is_empty() {
        header_left = header_left.child(
            el().key("nc-count-pill")
                .h(18.0)
                .px(6.0)
                .center()
                .radius(9.0)
                .fill(if p.dark {
                    Color::WHITE.alpha(0.12)
                } else {
                    srgb_rgba(0, 0, 0, 0.08)
                })
                .child(
                    text(nc.items.len().to_string())
                        .font(TextStyle::new(10.5, 620.0).features("'tnum' 1"))
                        .color(p.secondary)
                        .motion(Spring::NONE),
                ),
        );
    }

    let dnd_btn = row()
        .key("nc-toggle-dnd")
        .role("button")
        .label(strings.cc_do_not_disturb)
        .size(26.0, 26.0)
        .center()
        .radius(13.0)
        .fill(if nc.do_not_disturb {
            p.dnd_active_bg
        } else if p.dark {
            Color::WHITE.alpha(0.10)
        } else {
            srgb_rgba(0, 0, 0, 0.06)
        })
        .hover(if nc.do_not_disturb {
            p.dnd_active_bg
        } else {
            p.hover_bg
        })
        .press(p.pill_press)
        .press_scale(if p.reduce_motion {
            1.0
        } else {
            GLASS_PRESS_PILL_SCALE
        })
        .press_motion(p.press_down_anim, p.press_up_anim)
        .hit()
        .on_press(|state: &mut PopoverState| {
            if let PopoverContent::NotificationCenter(inner) = &mut state.content {
                inner.do_not_disturb = !inner.do_not_disturb;
            }
            if let Some(cb) = &state.callbacks.on_toggle_do_not_disturb {
                cb();
            }
        })
        .child(
            icon(&DND_MOON_ICON, 13.0)
                .color(if nc.do_not_disturb {
                    Color::WHITE
                } else {
                    p.secondary
                })
                .motion(Spring::NONE),
        );

    let mut header_right = row().gap(6.0).center_y().child(dnd_btn);
    if !nc.items.is_empty() {
        let clear_btn = row()
            .key("nc-clear-all")
            .role("button")
            .label(strings.nc_clear_all)
            .h(26.0)
            .px(10.0)
            .center()
            .radius(13.0)
            .fill(if p.dark {
                Color::WHITE.alpha(0.10)
            } else {
                srgb_rgba(0, 0, 0, 0.06)
            })
            .hover(p.hover_bg)
            .press(p.pill_press)
            .press_scale(if p.reduce_motion {
                1.0
            } else {
                GLASS_PRESS_PILL_SCALE
            })
            .press_motion(p.press_down_anim, p.press_up_anim)
            .hit()
            .on_press(|state: &mut PopoverState| {
                if let PopoverContent::NotificationCenter(inner) = &mut state.content {
                    inner.items.clear();
                    inner.expanded_groups.clear();
                }
                if let Some(cb) = &state.callbacks.on_clear_all_notifications {
                    cb();
                }
            })
            .child(
                text(strings.nc_clear_all)
                    .font(TextStyle::new(11.5, 560.0))
                    .color(p.primary)
                    .motion(Spring::NONE),
            );
        header_right = header_right.child(clear_btn);
    }

    row()
        .key("nc-header")
        .w_full()
        .h(NC_HEADER_HEIGHT_DIP)
        .px(4.0)
        .center_y()
        .child(header_left)
        .child(spacer())
        .child(header_right)
}

fn render_notification_empty_state(
    nc: &NotificationCenterState,
    strings: &I18nStrings,
    p: &NotificationPalette,
) -> El {
    let empty_icon = if nc.do_not_disturb {
        &DND_MOON_ICON
    } else {
        &NC_BELL_ICON
    };
    let empty_title = if nc.do_not_disturb {
        strings.nc_empty_dnd_title
    } else {
        strings.nc_empty_title
    };
    col()
        .key("nc-empty-state")
        .w_full()
        .h(NC_EMPTY_HEIGHT_DIP)
        .center()
        .gap(8.0)
        .child(
            el().size(38.0, 38.0)
                .center()
                .radius(19.0)
                .fill(if p.dark {
                    Color::WHITE.alpha(0.08)
                } else {
                    srgb_rgba(0, 0, 0, 0.06)
                })
                .child(icon(empty_icon, 18.0).color(p.muted).motion(Spring::NONE)),
        )
        .child(
            text(empty_title)
                .font(TextStyle::new(13.0, 600.0))
                .color(p.primary)
                .motion(Spring::NONE),
        )
        .child(
            text(strings.nc_empty_hint)
                .font(TextStyle::new(11.0, 460.0))
                .color(p.muted)
                .motion(Spring::NONE),
        )
}

fn render_notification_group_header(
    g_idx: usize,
    grp: &NotificationGroup<'_>,
    group_key: &str,
    is_expanded: bool,
    notification_icons: &HashMap<String, Pixels>,
    strings: &I18nStrings,
    p: &NotificationPalette,
) -> El {
    let app_icon_el = render_notification_icon_badge(
        grp.icon_key,
        grp.app_name,
        16.0,
        4.0,
        notification_icons,
        p.dark,
    );

    let mut grp_header = row()
        .key(format!("nc-group-header-{g_idx}"))
        .w_full()
        .h(NC_GROUP_HEADER_HEIGHT_DIP)
        .px(4.0)
        .gap(7.0)
        .center_y()
        .child(app_icon_el)
        .child(
            text(grp.app_name)
                .font(TextStyle::new(12.0, 600.0))
                .color(p.primary)
                .truncate()
                .grow(1.0)
                .min_w(0.0)
                .motion(Spring::NONE),
        );

    if is_expanded && grp.items.len() > 1 {
        let collapse_key = group_key.to_string();
        grp_header = grp_header.child(
            row()
                .key(format!("nc-group-collapse-{g_idx}"))
                .role("button")
                .label(strings.nc_collapse_group)
                .h(20.0)
                .px(7.0)
                .center()
                .radius(10.0)
                .fill(p.pill_bg)
                .hover(p.hover_bg)
                .press(p.pill_press)
                .hit()
                .on_press(move |state: &mut PopoverState| {
                    if let PopoverContent::NotificationCenter(inner) = &mut state.content {
                        inner.expanded_groups.retain(|k| k != &collapse_key);
                    }
                    if let Some(cb) = &state.callbacks.on_toggle_notification_group {
                        cb(&collapse_key);
                    }
                })
                .child(
                    text(strings.nc_collapse_group)
                        .font(TextStyle::new(10.5, 560.0))
                        .color(p.secondary)
                        .motion(Spring::NONE),
                ),
        );
    }

    let clear_group_key = group_key.to_string();
    grp_header.child(
        row()
            .key(format!("nc-group-dismiss-{g_idx}"))
            .role("button")
            .label(strings.nc_dismiss_group)
            .size(20.0, 20.0)
            .center()
            .radius(10.0)
            .fill(Color::TRANSPARENT)
            .hover(p.hover_bg)
            .press(p.pill_press)
            .hit()
            .on_press(move |state: &mut PopoverState| {
                if let PopoverContent::NotificationCenter(inner) = &mut state.content {
                    inner.items.retain(|n| {
                        let k = if !n.group_key.trim().is_empty() {
                            n.group_key.trim().to_ascii_lowercase()
                        } else {
                            n.app_name.trim().to_ascii_lowercase()
                        };
                        k != clear_group_key
                    });
                    inner.expanded_groups.retain(|k| k != &clear_group_key);
                }
                if let Some(cb) = &state.callbacks.on_dismiss_notification_group {
                    cb(&clear_group_key);
                }
            })
            .child(icon(&NC_DISMISS_X_ICON, 10.5).color(p.muted).motion(Spring::NONE)),
    )
}

fn render_notification_card_top_row(
    g_idx: usize,
    c_idx: usize,
    notif_id: u32,
    relative_time: &str,
    strings: &I18nStrings,
    p: &NotificationPalette,
) -> El {
    let dismiss_btn = row()
        .key(format!("nc-dismiss-{g_idx}-{c_idx}"))
        .role("button")
        .label(strings.nc_dismiss)
        .size(20.0, 20.0)
        .center()
        .radius(10.0)
        .fill(Color::TRANSPARENT)
        .hover(p.hover_bg)
        .press(p.pill_press)
        .hit()
        .on_press(move |state: &mut PopoverState| {
            if let PopoverContent::NotificationCenter(inner) = &mut state.content {
                inner.items.retain(|n| n.id != notif_id);
            }
            if let Some(cb) = &state.callbacks.on_dismiss_notification {
                cb(notif_id);
            }
        })
        .child(icon(&NC_DISMISS_X_ICON, 10.5).color(p.muted).motion(Spring::NONE));

    let time_label = if relative_time.is_empty() {
        strings.nc_just_now
    } else {
        relative_time
    };
    row()
        .w_full()
        .h(18.0)
        .gap(6.0)
        .center_y()
        .child(
            text(time_label)
                .font(TextStyle::new(10.5, 500.0).features("'tnum' 1"))
                .color(p.muted)
                .motion(Spring::NONE),
        )
        .child(spacer())
        .child(dismiss_btn)
}

fn render_notification_card_more_pill(
    g_idx: usize,
    group_key: &str,
    extra_count: usize,
    locale: UiLocale,
    p: &NotificationPalette,
) -> El {
    let expand_key = group_key.to_string();
    let more_text = locale.format_more_notifications(extra_count);
    let more_pill = row()
        .key(format!("nc-group-expand-{g_idx}"))
        .role("button")
        .label(more_text.clone())
        .h(22.0)
        .px(9.0)
        .center_y()
        .radius(7.0)
        .continuous_corners()
        .fill(p.pill_bg)
        .hover(p.hover_bg)
        .press(p.pill_press)
        .hit()
        .on_press(move |state: &mut PopoverState| {
            if let PopoverContent::NotificationCenter(inner) = &mut state.content
                && !inner.expanded_groups.iter().any(|k| k == &expand_key)
            {
                inner.expanded_groups.push(expand_key.clone());
            }
            if let Some(cb) = &state.callbacks.on_toggle_notification_group {
                cb(&expand_key);
            }
        })
        .child(
            text(more_text)
                .font(TextStyle::new(11.0, 560.0).features("'tnum' 1"))
                .color(p.primary)
                .motion(Spring::NONE),
        );
    row().w_full().child(more_pill).child(spacer())
}

#[allow(clippy::too_many_arguments)]
fn render_notification_card(
    g_idx: usize,
    c_idx: usize,
    item: &NotificationItemView,
    app_name: &str,
    group_key: &str,
    extra_count: usize,
    locale: UiLocale,
    notification_icons: &HashMap<String, Pixels>,
    p: &NotificationPalette,
) -> El {
    let strings = locale.strings();
    let notif_id = item.id;
    let card_h = notification_card_height_dip(item, extra_count > 0);
    let title_repeats_app = !item.title.trim().is_empty()
        && item.title.trim().eq_ignore_ascii_case(app_name.trim())
        && !item.body.trim().is_empty();
    let (title_text, body_text, promote_body_as_primary) = if title_repeats_app {
        (item.body.as_str(), "", true)
    } else if !item.title.is_empty() {
        (item.title.as_str(), item.body.as_str(), false)
    } else if !item.body.is_empty() {
        (item.body.as_str(), "", true)
    } else {
        (app_name, "", false)
    };

    // Sibling 1: Top metadata row (relative time + independent single-dismiss `×`).
    let top_row = render_notification_card_top_row(
        g_idx,
        c_idx,
        notif_id,
        item.relative_time.as_str(),
        strings,
        p,
    );

    // Sibling 2: Clickable notification body (triggers native app activation!).
    // If this notification carries a dedicated avatar/logo (`logo:...`), display it inline.
    let has_dedicated_logo =
        item.icon_key.starts_with("logo:") && notification_icons.contains_key(&item.icon_key);

    let primary_el = if promote_body_as_primary {
        text(title_text)
            .font(TextStyle::new(12.0, 520.0))
            .color(p.primary)
            .max_lines(2)
            .w_full()
            .motion(Spring::NONE)
    } else {
        text(title_text)
            .font(TextStyle::new(12.5, 620.0))
            .color(p.primary)
            .truncate()
            .w_full()
            .motion(Spring::NONE)
    };
    let mut text_stack = col().grow(1.0).min_w(0.0).gap(2.0).child(primary_el);
    if !body_text.is_empty() {
        text_stack = text_stack.child(
            text(body_text)
                .font(TextStyle::new(11.5, 460.0))
                .color(p.secondary)
                .truncate()
                .w_full()
                .motion(Spring::NONE),
        );
    }
    if !item.attribution.trim().is_empty() {
        text_stack = text_stack.child(
            text(item.attribution.as_str())
                .font(TextStyle::new(10.5, 480.0))
                .color(p.muted)
                .truncate()
                .w_full()
                .motion(Spring::NONE),
        );
    }

    let mut body_click_row = row()
        .key(format!("nc-card-open-{g_idx}-{c_idx}"))
        .role("button")
        .label(title_text)
        .w_full()
        .grow(1.0)
        .gap(8.0)
        .center_y()
        .radius(6.0)
        .hit()
        .on_press(move |state: &mut PopoverState| {
            if let Some(cb) = &state.callbacks.on_activate_notification {
                cb(notif_id);
            }
        });
    if has_dedicated_logo {
        body_click_row = body_click_row.child(render_notification_icon_badge(
            &item.icon_key,
            app_name,
            30.0,
            8.0,
            notification_icons,
            p.dark,
        ));
    }
    body_click_row = body_click_row.child(text_stack);

    let mut card = col()
        .key(format!("nc-card-{g_idx}-{c_idx}"))
        .w_full()
        .h(card_h)
        .px(10.0)
        .py(7.0)
        .gap(3.0)
        .radius(10.0)
        .continuous_corners()
        .fill(p.card_bg)
        .border(1.0, p.card_border)
        .hover(p.card_hover_bg)
        .child(top_row)
        .child(body_click_row);

    // Sibling 3 (optional): `+N 个通知` expand pill for collapsed multi-notification groups.
    if extra_count > 0 {
        card = card.child(render_notification_card_more_pill(
            g_idx,
            group_key,
            extra_count,
            locale,
            p,
        ));
    }

    card
}

fn render_notification_list_section(
    nc: &NotificationCenterState,
    notification_icons: &HashMap<String, Pixels>,
    strings: &I18nStrings,
    p: &NotificationPalette,
) -> El {
    if nc.items.is_empty() {
        return render_notification_empty_state(nc, strings, p);
    }

    let (list_h, needs_scroll) = compute_notification_center_list_height_dip(nc);
    let groups = group_notification_items(&nc.items);
    let mut groups_col = col().key("nc-groups-col").w_full().gap(NC_GROUP_GAP_DIP);

    for (g_idx, grp) in groups.iter().enumerate() {
        let group_key = grp.group_key.as_str();
        let is_expanded = nc.expanded_groups.iter().any(|k| k == group_key);
        let total_in_group = grp.items.len();

        let grp_header = render_notification_group_header(
            g_idx,
            grp,
            group_key,
            is_expanded,
            notification_icons,
            strings,
            p,
        );

        let visible_items: &[&NotificationItemView] = if is_expanded {
            &grp.items
        } else {
            &grp.items[..1]
        };

        let mut cards_col = col().w_full().gap(NC_CARD_GAP_DIP);
        for (c_idx, item) in visible_items.iter().enumerate() {
            let extra_count = if !is_expanded && total_in_group > 1 {
                total_in_group - 1
            } else {
                0
            };
            cards_col = cards_col.child(render_notification_card(
                g_idx,
                c_idx,
                item,
                grp.app_name,
                group_key,
                extra_count,
                nc.locale,
                notification_icons,
                p,
            ));
        }

        let group_block = col()
            .key(format!("nc-group-{g_idx}"))
            .w_full()
            .gap(4.0)
            .child(grp_header)
            .child(cards_col);
        groups_col = groups_col.child(group_block);
    }

    if needs_scroll {
        col()
            .key("nc-scroll-viewport")
            .w_full()
            .h(list_h)
            .radius(10.0)
            .clip_rounded(10.0)
            .scroll(ScrollSpec::default())
            .scroll_fade(ScrollFade::feather(18.0))
            .child(groups_col)
    } else {
        col()
            .key("nc-list-viewport")
            .w_full()
            .h(list_h)
            .child(groups_col)
    }
}

fn render_notification_footer(strings: &I18nStrings, p: &NotificationPalette) -> El {
    row()
        .key("nc-open-settings")
        .role("button")
        .label(strings.nc_open_settings)
        .w_full()
        .h(NC_FOOTER_HEIGHT_DIP)
        .px(8.0)
        .gap(7.0)
        .center_y()
        .radius(8.0)
        .continuous_corners()
        .fill(Color::TRANSPARENT)
        .hover(p.hover_bg)
        .press(p.pill_press)
        .press_scale(if p.reduce_motion {
            1.0
        } else {
            GLASS_PRESS_ROW_SCALE
        })
        .press_motion(p.press_down_anim, p.press_up_anim)
        .hit()
        .on_press(|state: &mut PopoverState| {
            if let Some(cb) = &state.callbacks.on_open_notification_settings {
                cb();
            }
        })
        .child(icon(&NC_BELL_ICON, 13.5).color(p.secondary).motion(Spring::NONE))
        .child(
            text(strings.nc_open_settings)
                .font(TextStyle::new(12.0, 540.0))
                .color(p.primary)
                .motion(Spring::NONE),
        )
        .child(spacer())
        .child(
            icon(&CC_CHEVRON_RIGHT_ICON, 12.0)
                .color(p.muted)
                .motion(Spring::NONE),
        )
}

pub(super) fn notification_center_body(
    nc: &NotificationCenterState,
    notification_icons: &HashMap<String, Pixels>,
    photo_cache: &HashMap<String, Pixels>,
    dark: bool,
    reduce_transparency: bool,
    motion_profile: ShellMotionProfile,
    on_widget_node_action: Option<crate::widget_renderer::WidgetNodeActionCallback>,
) -> El {
    let strings = nc.locale.strings();
    let reduce_motion = motion_profile.reduce_motion;
    let (press_down_anim, press_up_anim) = glass_press_motion_pair(motion_profile);
    let sep = popover_separator(dark);
    let p = NotificationPalette {
        primary: fg_primary(dark),
        secondary: fg_secondary(dark),
        muted: fg_muted(dark),
        hover_bg: popover_hover_fill(dark),
        pill_press: cc_pill_press_energize_fill(dark, reduce_transparency),
        card_bg: popover_card_fill_accessible(dark, reduce_transparency),
        card_border: popover_card_border(dark),
        card_hover_bg: if dark {
            Color::WHITE.alpha(0.11)
        } else {
            srgb_rgba(0, 0, 0, 0.07)
        },
        pill_bg: if dark {
            Color::WHITE.alpha(0.11)
        } else {
            srgb_rgba(0, 0, 0, 0.07)
        },
        dnd_active_bg: accent_blue(),
        dark,
        reduce_motion,
        press_down_anim,
        press_up_anim,
    };

    let header = render_notification_header(nc, strings, &p);
    let list_section = render_notification_list_section(nc, notification_icons, strings, &p);
    let footer = render_notification_footer(strings, &p);

    let mut root = col()
        .key("popover-notification-center")
        .w_full()
        .h_full()
        .padding(CC_PAD_DIP)
        .gap(0.0)
        .child(header)
        .child(el().h(CC_GAP_DIP));
    if !nc.accessory_widgets.is_empty() {
        root = root
            .child(super::notification_widgets::render_nc_accessory_strip(
                nc,
                photo_cache,
                dark,
                reduce_transparency,
                on_widget_node_action,
            ))
            .child(el().h(CC_GAP_DIP));
    }
    root.child(list_section)
        .child(el().h(CC_GAP_DIP))
        .child(el().w_full().h(1.0).fill(sep))
        .child(el().h(6.0))
        .child(footer)
}

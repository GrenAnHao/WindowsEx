use rune::{
    Color, Drag, El, Icon, Spring, TextStyle, Transition, Tx, WheelEvent, col, el, icon, memo,
    row, text,
};

use crate::colors::{
    popover_card_press_energize_border, popover_card_press_energize_fill,
};
use crate::motion::{
    CC_CIRCLE_PRESS_SCALE, GLASS_PRESS_CARD_SCALE, SPRING_CC_CIRCLE_PRESS, SPRING_CC_TOGGLE_FILL,
};
use crate::tokens::{
    CC_BENTO_COL_W_DIP, CC_BENTO_ROW1_HEIGHT_DIP, CC_BENTO_ROW2_HEIGHT_DIP,
    CC_CONNECTIVITY_CIRCLE_SIZE_DIP, CC_CONNECTIVITY_PAD_DIP, CC_CONNECTIVITY_ROW_GAP_DIP,
    CC_CONNECTIVITY_ROW_HEIGHT_DIP, CC_CONNECTIVITY_ROW_RADIUS_DIP, CC_GAP_DIP,
    CC_MEDALLION_SIZE_DIP, CC_MODULE_RADIUS_DIP, CC_PAD_DIP, CC_PULL_DOWN_OPEN_THRESHOLD_DIP,
    CC_TOGGLE_CARD_HEIGHT_DIP, CC_TOGGLE_GAP_DIP, CC_TOGGLE_PAD_X_DIP,
    CC_TOGGLE_SUBTITLE_FONT_SIZE_DIP, CC_TOGGLE_TITLE_FONT_SIZE_DIP, CONTROL_CENTER_WIDTH_DIP,
};

use super::super::icons::{
    BLUETOOTH_ICON, CC_CHEVRON_DOWN_ICON, CC_CHEVRON_RIGHT_ICON, CC_ENERGY_SAVER_ICON,
    CC_NIGHT_SHIFT_ICON, CC_STAGE_MANAGER_ICON, DESKTOP_TOGGLE_ICON, DND_MOON_ICON,
    DOCK_TOGGLE_ICON, ETHERNET_RJ45_ICON, REDUCE_MOTION_ICON, wifi_signal_icon_for_bars,
};
use super::super::model::{
    ControlCenterHitZone, ControlCenterSheetKind, ControlCenterState, PopoverContent, PopoverState,
    format_bluetooth_subtitle, format_wifi_subtitle, format_wired_subtitle,
};
use super::{CcThemeContext, bento_card_frame, cc_pull_motion, f32_bits, palette};

struct ConnectivityRowSpec<'a> {
    kind: ControlCenterSheetKind,
    row_key: &'static str,
    circle_key: &'static str,
    outer_key: &'static str,
    title: &'static str,
    subtitle: &'a str,
    active: bool,
    circle_dimmed: bool,
    glyph: &'static Icon,
}

fn render_connectivity_circle(
    s: &PopoverState,
    spec: &ConnectivityRowSpec<'_>,
    circle_hovered: bool,
    ctx: &CcThemeContext,
) -> El {
    let kind = spec.kind;
    let circle_pressed = s.cc_pressed_circle == Some(kind) && !ctx.sheet_open;
    let circle_base_fill = if spec.active {
        if circle_hovered {
            ctx.medallion_blue.mix(Color::WHITE, 0.16)
        } else {
            ctx.medallion_blue
        }
    } else if circle_hovered {
        palette::circle_hover_inactive_fill(ctx.dark)
    } else {
        ctx.medallion_off
    };
    let circle_border = if circle_hovered {
        palette::circle_hover_border(ctx.dark)
    } else if spec.active {
        Color::WHITE.alpha(0.16)
    } else {
        Color::WHITE.alpha(if ctx.dark { 0.08 } else { 0.12 })
    };
    let circle_scale = if circle_pressed && !ctx.reduce_motion {
        CC_CIRCLE_PRESS_SCALE
    } else {
        1.0
    };
    let circle_spring = if ctx.reduce_motion {
        Spring::NONE
    } else {
        SPRING_CC_CIRCLE_PRESS
    };

    let circle_disc = el()
        .key(spec.circle_key)
        .role("button")
        .label(spec.title)
        .size(CC_CONNECTIVITY_CIRCLE_SIZE_DIP, CC_CONNECTIVITY_CIRCLE_SIZE_DIP)
        .radius(CC_CONNECTIVITY_CIRCLE_SIZE_DIP * 0.5)
        .fill(circle_base_fill)
        .border(1.0, circle_border)
        .opacity(if spec.circle_dimmed { 0.52 } else { 1.0 })
        .scale(circle_scale)
        .motion(circle_spring)
        .hit()
        .on_hover_change(move |state: &mut PopoverState, hovered: bool, tx: &mut Tx| {
            if hovered {
                if state.cc_hovered_circle != Some(kind) {
                    state.cc_hovered_circle = Some(kind);
                    tx.instant();
                }
            } else if state.cc_hovered_circle == Some(kind) {
                state.cc_hovered_circle = None;
                tx.instant();
            }
        })
        .on_drag(move |state: &mut PopoverState, d: &mut Drag, tx: &mut Tx| {
            state.handle_cc_row_drag(kind, ControlCenterHitZone::CircleToggleZone, d, tx);
        });

    el().key(format!("{}-wrap", spec.circle_key))
        .size(CC_CONNECTIVITY_CIRCLE_SIZE_DIP, CC_CONNECTIVITY_CIRCLE_SIZE_DIP)
        .child(circle_disc)
        .child(
            el().key(format!("{}-icon", spec.circle_key))
                .absolute(0.0, 0.0)
                .size(CC_CONNECTIVITY_CIRCLE_SIZE_DIP, CC_CONNECTIVITY_CIRCLE_SIZE_DIP)
                .center()
                .inert()
                .opacity(if spec.circle_dimmed { 0.65 } else { 1.0 })
                .child(icon(spec.glyph, 15.0).motion(Spring::NONE).color(if spec.active {
                    Color::WHITE.alpha(0.98)
                } else {
                    ctx.secondary
                })),
        )
}

fn render_connectivity_row(
    s: &PopoverState,
    spec: ConnectivityRowSpec<'_>,
    ctx: &CcThemeContext,
) -> El {
    let kind = spec.kind;
    let circle_hovered =
        s.cc_hovered_circle == Some(kind) && !ctx.sheet_open && !ctx.lock_other_controls;
    let outer_hovered = s.cc_hovered_outer == Some(kind)
        && s.cc_hovered_circle != Some(kind)
        && !ctx.sheet_open
        && !ctx.lock_other_controls;
    let pull_dy = s
        .cc_pull_preview
        .filter(|(k, _)| *k == kind)
        .map(|(_, dy)| dy)
        .unwrap_or(0.0);
    let pull_frac = (pull_dy / CC_PULL_DOWN_OPEN_THRESHOLD_DIP).clamp(0.0, 1.0);

    let circle_wrap = render_connectivity_circle(s, &spec, circle_hovered, ctx);

    let mut outer_col = row()
        .key(spec.outer_key)
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .gap(4.0)
        .center_y()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.5)
                .child(
                    text(spec.title)
                        .motion(Spring::NONE)
                        .font(TextStyle::new(12.2, 620.0))
                        .color(ctx.primary)
                        .truncate(),
                )
                .child(
                    text(spec.subtitle)
                        .key(format!("{}-subtitle", spec.row_key))
                        .motion(Spring::NONE)
                        .font(TextStyle::new(10.2, 470.0))
                        .color(ctx.muted)
                        .truncate(),
                ),
        );
    if outer_hovered || pull_frac > 0.05 {
        outer_col = outer_col.child(
            icon(&CC_CHEVRON_DOWN_ICON, 11.0)
                .key(format!("{}-chevron", spec.row_key))
                .motion(Spring::NONE)
                .transition(Transition::none())
                .color(ctx.muted.alpha(0.75 + 0.20 * pull_frac)),
        );
    }

    let row_bg = if pull_frac > 0.02 {
        palette::connectivity_pull_bg(ctx.dark, pull_frac)
    } else if outer_hovered {
        ctx.hover_bg
    } else {
        Color::TRANSPARENT
    };
    let pull_scale = if ctx.reduce_motion {
        1.0
    } else {
        1.0 + 0.03 * pull_frac
    };

    row()
        .key(spec.row_key)
        .role("group")
        .label(spec.title)
        .w_full()
        .h(CC_CONNECTIVITY_ROW_HEIGHT_DIP)
        .px(6.0)
        .gap(8.0)
        .center_y()
        .radius(CC_CONNECTIVITY_ROW_RADIUS_DIP)
        .continuous_corners()
        .fill(row_bg)
        .scale(pull_scale)
        .offset(0.0, if ctx.reduce_motion { 0.0 } else { pull_dy * 0.25 })
        .motion(cc_pull_motion(ctx.reduce_motion))
        .on_layout_tx(move |state: &mut PopoverState, rect: [f32; 4], tx: &mut Tx| {
            if rect[2] > 0.5 && rect[3] > 0.5 {
                let m = state.shadow_margin_dip.max(0.0);
                state
                    .cc_row_rects_dip
                    .insert(kind, [rect[0] - m, rect[1] - m, rect[2], rect[3]]);
            }
            tx.live_only();
        })
        .hit()
        .on_hover_change(move |state: &mut PopoverState, hovered: bool, tx: &mut Tx| {
            if hovered {
                if state.cc_hovered_outer != Some(kind) {
                    state.cc_hovered_outer = Some(kind);
                    tx.instant();
                }
            } else if state.cc_hovered_outer == Some(kind) {
                state.cc_hovered_outer = None;
                tx.instant();
            }
        })
        .on_drag(move |state: &mut PopoverState, d: &mut Drag, tx: &mut Tx| {
            state.handle_cc_row_drag(kind, ControlCenterHitZone::OuterExpandZone, d, tx);
        })
        .on_wheel(move |state: &mut PopoverState, ev: WheelEvent, tx: &mut Tx| {
            state.handle_cc_row_wheel(kind, ev, tx)
        })
        .child(circle_wrap)
        .child(outer_col)
}

pub(super) fn build_connectivity_card(
    s: &PopoverState,
    cc: &ControlCenterState,
    ctx: &CcThemeContext,
) -> El {
    let strings = cc.locale.strings();
    let wired_active =
        cc.ethernet_connected || cc.ethernet_adapters.iter().any(|a| a.connected);
    let wired_dimmed = !cc.ethernet_admin_enabled && !wired_active;
    let wired_sub = format_wired_subtitle(cc);

    let wifi_active = cc.wifi_adapter_present && (cc.wifi_connected || cc.wifi_radio_on);
    let wifi_dimmed = !cc.wifi_adapter_present;
    let wifi_sub = format_wifi_subtitle(cc);

    let bluetooth_active = cc.bluetooth_available && cc.bluetooth_enabled;
    let bluetooth_dimmed = !cc.bluetooth_available;
    let bluetooth_sub = format_bluetooth_subtitle(cc);

    let is_conn_kind = |k: ControlCenterSheetKind| {
        matches!(
            k,
            ControlCenterSheetKind::Wired
                | ControlCenterSheetKind::Wifi
                | ControlCenterSheetKind::Bluetooth
        )
    };
    let conn_hovered_circle = s.cc_hovered_circle.filter(|&k| is_conn_kind(k));
    let conn_hovered_outer = s.cc_hovered_outer.filter(|&k| is_conn_kind(k));
    let conn_pressed_circle = s.cc_pressed_circle.filter(|&k| is_conn_kind(k));
    let conn_pull_preview = s
        .cc_pull_preview
        .filter(|(k, _)| is_conn_kind(*k))
        .map(|(k, dy)| (k, f32_bits(dy)));

    memo(
        "cc-connectivity-card",
        (
            ctx.tile_ver,
            (wired_active, wired_dimmed, wired_sub.as_str()),
            (
                wifi_active,
                wifi_dimmed,
                cc.wifi_adapter_present,
                cc.wifi_radio_on,
                cc.wifi_connected,
                cc.wifi_signal_bars,
                wifi_sub.as_str(),
            ),
            (bluetooth_active, bluetooth_dimmed, bluetooth_sub.as_str()),
            (
                conn_hovered_circle,
                conn_hovered_outer,
                conn_pressed_circle,
                conn_pull_preview,
            ),
        ),
        || {
            let wired_row = render_connectivity_row(
                s,
                ConnectivityRowSpec {
                    kind: ControlCenterSheetKind::Wired,
                    row_key: "cc-row-wired",
                    circle_key: "cc-circle-wired",
                    outer_key: "cc-outer-wired",
                    title: strings.cc_wired_network,
                    subtitle: wired_sub.as_str(),
                    active: wired_active,
                    circle_dimmed: wired_dimmed,
                    glyph: &ETHERNET_RJ45_ICON,
                },
                ctx,
            );

            let wifi_icon = wifi_signal_icon_for_bars(
                cc.wifi_adapter_present,
                cc.wifi_radio_on,
                cc.wifi_connected,
                cc.wifi_signal_bars,
            );
            let wifi_row = render_connectivity_row(
                s,
                ConnectivityRowSpec {
                    kind: ControlCenterSheetKind::Wifi,
                    row_key: "cc-row-wifi",
                    circle_key: "cc-circle-wifi",
                    outer_key: "cc-outer-wifi",
                    title: strings.cc_wireless_network,
                    subtitle: wifi_sub.as_str(),
                    active: wifi_active,
                    circle_dimmed: wifi_dimmed,
                    glyph: wifi_icon,
                },
                ctx,
            );

            let bluetooth_row = render_connectivity_row(
                s,
                ConnectivityRowSpec {
                    kind: ControlCenterSheetKind::Bluetooth,
                    row_key: "cc-row-bluetooth",
                    circle_key: "cc-circle-bluetooth",
                    outer_key: "cc-outer-bluetooth",
                    title: strings.cc_bluetooth,
                    subtitle: bluetooth_sub.as_str(),
                    active: bluetooth_active,
                    circle_dimmed: bluetooth_dimmed,
                    glyph: &BLUETOOTH_ICON,
                },
                ctx,
            );

            bento_card_frame(
                col()
                    .key("cc-connectivity-card")
                    .w(CC_BENTO_COL_W_DIP)
                    .h(CC_BENTO_ROW1_HEIGHT_DIP)
                    .px(CC_CONNECTIVITY_PAD_DIP)
                    .py(CC_CONNECTIVITY_PAD_DIP)
                    .gap(CC_CONNECTIVITY_ROW_GAP_DIP)
                    .radius(CC_MODULE_RADIUS_DIP)
                    .continuous_corners()
                    .fill(ctx.card_bg),
                ctx.dark,
                false,
                ctx.reduce_transparency,
            )
            .child(wired_row)
            .child(wifi_row)
            .child(bluetooth_row)
        },
    )
}

fn render_bento_toggle_card(
    key: &'static str,
    title: &'static str,
    subtitle: &'static str,
    active: bool,
    glyph: &'static Icon,
    ctx: &CcThemeContext,
) -> El {
    let toggle_spring = if ctx.reduce_motion {
        Spring::NONE
    } else {
        SPRING_CC_TOGGLE_FILL
    };
    let mut r = bento_card_frame(
        row()
            .key(key)
            .role("button")
            .label(title)
            .w(CC_BENTO_COL_W_DIP)
            .h(CC_TOGGLE_CARD_HEIGHT_DIP)
            .px(CC_TOGGLE_PAD_X_DIP)
            .gap(CC_TOGGLE_GAP_DIP)
            .center_y()
            .radius(CC_MODULE_RADIUS_DIP)
            .continuous_corners()
            .fill(if active { ctx.card_active_bg } else { ctx.card_bg })
            .motion(toggle_spring),
        ctx.dark,
        active,
        ctx.reduce_transparency,
    );
    if !ctx.lock_other_controls && !ctx.sheet_open {
        r = r
            .hover(if active {
                palette::bento_toggle_active_hover(ctx.dark)
            } else {
                ctx.hover_bg
            })
            .press(popover_card_press_energize_fill(
                ctx.dark,
                active,
                ctx.reduce_transparency,
            ))
            .press_border(popover_card_press_energize_border(
                ctx.dark,
                ctx.reduce_transparency,
            ))
            .press_scale(if ctx.reduce_motion {
                1.0
            } else {
                GLASS_PRESS_CARD_SCALE
            })
            .press_motion(ctx.press_down_anim, ctx.press_up_anim);
    }
    r.child(
        el().size(CC_MEDALLION_SIZE_DIP, CC_MEDALLION_SIZE_DIP)
            .center()
            .radius(CC_MEDALLION_SIZE_DIP * 0.5)
            .fill(if active {
                ctx.medallion_blue
            } else {
                ctx.medallion_off
            })
            .motion(toggle_spring)
            .child(icon(glyph, 14.0).motion(Spring::NONE).color(if active || ctx.dark {
                Color::WHITE.alpha(0.96)
            } else {
                ctx.primary
            })),
    )
    .child(
        col()
            .gap(1.5)
            .shrink()
            .child(
                text(title)
                    .motion(Spring::NONE)
                    .font(TextStyle::new(CC_TOGGLE_TITLE_FONT_SIZE_DIP, 620.0))
                    .color(ctx.primary)
                    .truncate(),
            )
            .child(
                text(subtitle)
                    .motion(Spring::NONE)
                    .font(TextStyle::new(CC_TOGGLE_SUBTITLE_FONT_SIZE_DIP, 480.0))
                    .color(if active { ctx.secondary } else { ctx.muted })
                    .truncate(),
            ),
    )
}

pub(super) fn build_right_toggles_col(
    cc: &ControlCenterState,
    ctx: &CcThemeContext,
) -> El {
    let strings = cc.locale.strings();
    let autohide_btn = memo("cc-toggle-autohide", (ctx.tile_ver, cc.dock_auto_hide), || {
        render_bento_toggle_card(
            "cc-toggle-autohide",
            strings.cc_autohide,
            if cc.dock_auto_hide {
                strings.cc_on
            } else {
                strings.cc_off
            },
            cc.dock_auto_hide,
            &DOCK_TOGGLE_ICON,
            ctx,
        )
        .on_press(|state: &mut PopoverState| {
            if state.active_slider_drag || state.active_floating_sheet.is_some() {
                return;
            }
            if let PopoverContent::ControlCenter(inner) = &mut state.content {
                inner.dock_auto_hide = !inner.dock_auto_hide;
            }
            if let Some(cb) = &state.callbacks.on_toggle_autohide {
                cb();
            }
        })
    });

    let desktop_icons_btn = memo(
        "cc-toggle-desktop-icons",
        (ctx.tile_ver, cc.desktop_icons_visible),
        || {
            render_bento_toggle_card(
                "cc-toggle-desktop-icons",
                strings.cc_desktop_icons,
                if cc.desktop_icons_visible {
                    strings.cc_visible
                } else {
                    strings.cc_hidden
                },
                cc.desktop_icons_visible,
                &DESKTOP_TOGGLE_ICON,
                ctx,
            )
            .on_press(|state: &mut PopoverState| {
                if state.active_slider_drag || state.active_floating_sheet.is_some() {
                    return;
                }
                if let PopoverContent::ControlCenter(inner) = &mut state.content {
                    inner.desktop_icons_visible = !inner.desktop_icons_visible;
                }
                if let Some(cb) = &state.callbacks.on_toggle_desktop_icons {
                    cb();
                }
            })
        },
    );

    let dnd_btn = memo("cc-toggle-dnd", (ctx.tile_ver, cc.do_not_disturb), || {
        render_bento_toggle_card(
            "cc-toggle-dnd",
            strings.cc_do_not_disturb,
            if cc.do_not_disturb {
                strings.cc_on
            } else {
                strings.cc_off
            },
            cc.do_not_disturb,
            &DND_MOON_ICON,
            ctx,
        )
        .on_press(|state: &mut PopoverState| {
            if state.active_slider_drag || state.active_floating_sheet.is_some() {
                return;
            }
            if let PopoverContent::ControlCenter(inner) = &mut state.content {
                inner.do_not_disturb = !inner.do_not_disturb;
            }
            if let Some(cb) = &state.callbacks.on_toggle_do_not_disturb {
                cb();
            }
        })
    });

    col()
        .key("cc-toggles-col")
        .w(CC_BENTO_COL_W_DIP)
        .h(CC_BENTO_ROW1_HEIGHT_DIP)
        .gap(CC_GAP_DIP)
        .child(autohide_btn)
        .child(desktop_icons_btn)
        .child(dnd_btn)
}

pub(super) fn build_bento_row2(cc: &ControlCenterState, ctx: &CcThemeContext) -> El {
    let strings = cc.locale.strings();
    let reduce_motion_btn = memo("cc-toggle-reduce-motion", (ctx.tile_ver, cc.reduce_motion), || {
        render_bento_toggle_card(
            "cc-toggle-reduce-motion",
            strings.cc_reduce_motion,
            if cc.reduce_motion {
                strings.cc_on
            } else {
                strings.cc_off
            },
            cc.reduce_motion,
            &REDUCE_MOTION_ICON,
            ctx,
        )
        .on_press(|state: &mut PopoverState| {
            if state.active_slider_drag || state.active_floating_sheet.is_some() {
                return;
            }
            if let PopoverContent::ControlCenter(inner) = &mut state.content {
                inner.reduce_motion = !inner.reduce_motion;
                state.reduce_motion = inner.reduce_motion;
            }
            if let Some(cb) = &state.callbacks.on_toggle_reduce_motion {
                cb();
            }
        })
    });

    let energy_saver_on = cc.energy_saver_enabled.unwrap_or(false);
    let energy_saver_btn = memo("cc-toggle-energy-saver", (ctx.tile_ver, energy_saver_on), || {
        render_bento_toggle_card(
            "cc-toggle-energy-saver",
            strings.cc_energy_saver,
            if energy_saver_on {
                strings.cc_on
            } else {
                strings.cc_off
            },
            energy_saver_on,
            &CC_ENERGY_SAVER_ICON,
            ctx,
        )
        .on_press(|state: &mut PopoverState| {
            if state.active_slider_drag || state.active_floating_sheet.is_some() {
                return;
            }
            if let PopoverContent::ControlCenter(inner) = &mut state.content {
                let next = !inner.energy_saver_enabled.unwrap_or(false);
                inner.energy_saver_enabled = Some(next);
            }
            if let Some(cb) = &state.callbacks.on_toggle_energy_saver {
                cb();
            }
        })
    });

    row()
        .key("cc-bento-row2")
        .w_full()
        .h(CC_BENTO_ROW2_HEIGHT_DIP)
        .gap(CC_GAP_DIP)
        .child(reduce_motion_btn)
        .child(energy_saver_btn)
}

struct StageManagerTileInteraction {
    circle_hovered: bool,
    outer_hovered: bool,
    circle_pressed: bool,
    pull_dy: f32,
}

fn set_stage_manager_hover(
    slot: &mut Option<ControlCenterSheetKind>,
    hovered: bool,
    tx: &mut Tx,
) {
    let kind = ControlCenterSheetKind::StageManager;
    let next = if hovered {
        Some(kind)
    } else if *slot == Some(kind) {
        None
    } else {
        return;
    };
    if *slot != next {
        *slot = next;
        tx.instant();
    }
}

fn render_stage_manager_medallion(
    sm_on: bool,
    inter: &StageManagerTileInteraction,
    title: &'static str,
    ctx: &CcThemeContext,
) -> El {
    let circle_spring = if ctx.reduce_motion { Spring::NONE } else { SPRING_CC_CIRCLE_PRESS };
    let medallion_fill = if sm_on {
        if inter.circle_hovered {
            ctx.medallion_blue.mix(Color::WHITE, 0.16)
        } else {
            ctx.medallion_blue
        }
    } else if inter.circle_hovered {
        palette::circle_hover_inactive_fill(ctx.dark)
    } else {
        ctx.medallion_off
    };
    let medallion_border = if inter.circle_hovered {
        palette::circle_hover_border(ctx.dark)
    } else if sm_on {
        Color::WHITE.alpha(0.16)
    } else {
        Color::WHITE.alpha(if ctx.dark { 0.08 } else { 0.12 })
    };
    let circle_scale = if inter.circle_pressed && !ctx.reduce_motion { CC_CIRCLE_PRESS_SCALE } else { 1.0 };

    let circle_disc = el()
        .key("cc-stage-circle-toggle")
        .role("button")
        .label(title)
        .size(CC_MEDALLION_SIZE_DIP, CC_MEDALLION_SIZE_DIP)
        .radius(CC_MEDALLION_SIZE_DIP * 0.5)
        .fill(medallion_fill)
        .border(1.0, medallion_border)
        .scale(circle_scale)
        .motion(circle_spring)
        .hit()
        .on_hover_change(|state: &mut PopoverState, hovered: bool, tx: &mut Tx| {
            set_stage_manager_hover(&mut state.cc_hovered_circle, hovered, tx);
        })
        .on_drag(|state: &mut PopoverState, d: &mut Drag, tx: &mut Tx| {
            state.handle_cc_row_drag(
                ControlCenterSheetKind::StageManager,
                ControlCenterHitZone::CircleToggleZone,
                d,
                tx,
            );
        });

    el().key("cc-stage-circle-toggle-wrap")
        .size(CC_MEDALLION_SIZE_DIP, CC_MEDALLION_SIZE_DIP)
        .child(circle_disc)
        .child(
            el().key("cc-stage-circle-toggle-icon")
                .absolute(0.0, 0.0)
                .size(CC_MEDALLION_SIZE_DIP, CC_MEDALLION_SIZE_DIP)
                .center()
                .inert()
                .child(icon(&CC_STAGE_MANAGER_ICON, 14.0).motion(Spring::NONE).color(
                    if sm_on || ctx.dark {
                        Color::WHITE.alpha(0.96)
                    } else {
                        ctx.primary
                    },
                )),
        )
}

fn render_stage_manager_expand_content(
    sm_on: bool,
    is_full_width: bool,
    outer_hovered: bool,
    pull_frac: f32,
    cc: &ControlCenterState,
    ctx: &CcThemeContext,
) -> El {
    let strings = cc.locale.strings();
    let chevron_color = if outer_hovered || pull_frac > 0.05 { ctx.primary } else { ctx.secondary };
    let (slot_w, icon_sz) = if is_full_width { (24.0, 13.5) } else { (16.0, 12.0) };
    let chevron_slot = el()
        .size(slot_w, 24.0)
        .center()
        .child(icon(&CC_CHEVRON_RIGHT_ICON, icon_sz).motion(Spring::NONE).color(chevron_color));

    let mut expand_zone = row()
        .key("cc-stage-expand-zone")
        .role("button")
        .label(strings.cc_stage_manager_options)
        .grow(1.0)
        .h_full()
        .min_w(0.0)
        .center_y()
        .gap(4.0);
    if is_full_width {
        expand_zone = expand_zone.pr(4.0);
    }
    expand_zone
        .child(
            col()
                .gap(1.5)
                .grow(1.0)
                .min_w(0.0)
                .child(
                    text(strings.cc_stage_manager)
                        .motion(Spring::NONE)
                        .font(TextStyle::new(CC_TOGGLE_TITLE_FONT_SIZE_DIP, 620.0))
                        .color(ctx.primary)
                        .truncate(),
                )
                .child(
                    text(if sm_on { strings.cc_on } else { strings.cc_off })
                        .motion(Spring::NONE)
                        .font(TextStyle::new(CC_TOGGLE_SUBTITLE_FONT_SIZE_DIP, 480.0))
                        .color(if sm_on { ctx.secondary } else { ctx.muted })
                        .truncate(),
                ),
        )
        .child(chevron_slot)
}

fn stage_manager_card_fill(
    sm_on: bool,
    outer_hovered: bool,
    pull_frac: f32,
    ctx: &CcThemeContext,
) -> Color {
    let base_fill = if sm_on { ctx.card_active_bg } else { ctx.card_bg };
    let mix_rt = |dark_amt: f32, light_amt: f32| {
        if ctx.dark { base_fill.mix(Color::WHITE, dark_amt) } else { base_fill.mix(Color::BLACK, light_amt) }
    };
    if pull_frac > 0.02 {
        if ctx.reduce_transparency {
            mix_rt(0.08 + 0.06 * pull_frac, 0.05 + 0.04 * pull_frac)
        } else {
            palette::connectivity_pull_bg(ctx.dark, pull_frac)
        }
    } else if outer_hovered {
        if ctx.reduce_transparency {
            mix_rt(0.09, 0.06)
        } else if sm_on {
            palette::bento_toggle_active_hover(ctx.dark)
        } else {
            ctx.hover_bg
        }
    } else {
        base_fill
    }
}

fn build_stage_manager_bento_tile(
    sm_on: bool,
    width_dip: f32,
    inter: StageManagerTileInteraction,
    cc: &ControlCenterState,
    ctx: &CcThemeContext,
) -> El {
    let strings = cc.locale.strings();
    let is_full_width = width_dip > CC_BENTO_COL_W_DIP + 1.0;
    let pull_frac = (inter.pull_dy / CC_PULL_DOWN_OPEN_THRESHOLD_DIP).clamp(0.0, 1.0);
    let toggle_spring = if ctx.reduce_motion { Spring::NONE } else { SPRING_CC_TOGGLE_FILL };
    let medallion_wrap =
        render_stage_manager_medallion(sm_on, &inter, strings.cc_stage_manager, ctx);
    let expand_zone = render_stage_manager_expand_content(
        sm_on,
        is_full_width,
        inter.outer_hovered,
        pull_frac,
        cc,
        ctx,
    );

    let card_fill = stage_manager_card_fill(sm_on, inter.outer_hovered, pull_frac, ctx);
    let pull_scale = if ctx.reduce_motion { 1.0 } else { 1.0 + 0.025 * pull_frac };
    let pull_offset_y = if ctx.reduce_motion { 0.0 } else { inter.pull_dy * 0.25 };
    let card_motion =
        if pull_frac > 0.0 || inter.outer_hovered { cc_pull_motion(ctx.reduce_motion) } else { toggle_spring };

    bento_card_frame(
        row()
            .key("cc-toggle-stage-manager")
            .role("group")
            .label(strings.cc_stage_manager)
            .w(width_dip)
            .h(CC_TOGGLE_CARD_HEIGHT_DIP)
            .px(CC_TOGGLE_PAD_X_DIP)
            .gap(CC_TOGGLE_GAP_DIP)
            .center_y()
            .radius(CC_MODULE_RADIUS_DIP)
            .continuous_corners()
            .fill(card_fill)
            .scale(pull_scale)
            .offset(0.0, pull_offset_y)
            .motion(card_motion),
        ctx.dark,
        sm_on,
        ctx.reduce_transparency,
    )
    .on_layout_tx(|state: &mut PopoverState, rect: [f32; 4], tx: &mut Tx| {
        if rect[2] > 0.5 && rect[3] > 0.5 {
            let m = state.shadow_margin_dip.max(0.0);
            state.cc_row_rects_dip.insert(
                ControlCenterSheetKind::StageManager,
                [rect[0] - m, rect[1] - m, rect[2], rect[3]],
            );
        }
        tx.live_only();
    })
    .hit()
    .on_hover_change(|state: &mut PopoverState, hovered: bool, tx: &mut Tx| {
        set_stage_manager_hover(&mut state.cc_hovered_outer, hovered, tx);
    })
    .on_drag(|state: &mut PopoverState, d: &mut Drag, tx: &mut Tx| {
        state.handle_cc_row_drag(
            ControlCenterSheetKind::StageManager,
            ControlCenterHitZone::OuterExpandZone,
            d,
            tx,
        );
    })
    .on_wheel(|state: &mut PopoverState, ev: WheelEvent, tx: &mut Tx| {
        state.handle_cc_row_wheel(ControlCenterSheetKind::StageManager, ev, tx)
    })
    .child(medallion_wrap)
    .child(expand_zone)
}

fn build_night_light_card(
    nl_on: bool,
    width_dip: f32,
    cc: &ControlCenterState,
    ctx: &CcThemeContext,
) -> El {
    let strings = cc.locale.strings();
    render_bento_toggle_card(
        "cc-toggle-night-light",
        strings.cc_night_light,
        if nl_on { strings.cc_on } else { strings.cc_off },
        nl_on,
        &CC_NIGHT_SHIFT_ICON,
        ctx,
    )
    .w(width_dip)
    .role("switch")
    .label(strings.cc_night_light)
    .on_press(|state: &mut PopoverState| {
        if state.active_slider_drag || state.active_floating_sheet.is_some() {
            return;
        }
        if let PopoverContent::ControlCenter(inner) = &mut state.content
            && let Some(cur) = inner.night_light_enabled
        {
            inner.night_light_enabled = Some(!cur);
        }
        if let Some(cb) = &state.callbacks.on_toggle_night_light {
            cb();
        }
    })
}

pub(super) fn build_night_light_row(
    s: &PopoverState,
    cc: &ControlCenterState,
    ctx: &CcThemeContext,
) -> Option<El> {
    let full_w = CONTROL_CENTER_WIDTH_DIP - CC_PAD_DIP * 2.0;
    let sm_on_opt = cc.stage_manager.as_ref().map(|sm| sm.enabled);
    let sm_kind = ControlCenterSheetKind::StageManager;
    let sm_circle_hovered =
        s.cc_hovered_circle == Some(sm_kind) && !ctx.sheet_open && !ctx.lock_other_controls;
    let sm_outer_hovered = s.cc_hovered_outer == Some(sm_kind)
        && s.cc_hovered_circle != Some(sm_kind)
        && !ctx.sheet_open
        && !ctx.lock_other_controls;
    let sm_circle_pressed = s.cc_pressed_circle == Some(sm_kind) && !ctx.sheet_open;
    let sm_pull_dy = s
        .cc_pull_preview
        .filter(|(k, _)| *k == sm_kind)
        .map(|(_, dy)| dy)
        .unwrap_or(0.0);
    let sm_inter = StageManagerTileInteraction {
        circle_hovered: sm_circle_hovered,
        outer_hovered: sm_outer_hovered,
        circle_pressed: sm_circle_pressed,
        pull_dy: sm_pull_dy,
    };
    let sm_memo_key = (
        sm_circle_hovered,
        sm_outer_hovered,
        sm_circle_pressed,
        f32_bits(sm_pull_dy),
    );

    match (cc.night_light_enabled, sm_on_opt) {
        (None, None) => None,
        (Some(nl_on), None) => Some(memo("cc-toggle-night-light", (ctx.tile_ver, nl_on), || {
            build_night_light_card(nl_on, full_w, cc, ctx)
        })),
        (None, Some(sm_on)) => Some(memo(
            "cc-toggle-stage-manager",
            (ctx.tile_ver, sm_on, sm_memo_key),
            || build_stage_manager_bento_tile(sm_on, full_w, sm_inter, cc, ctx),
        )),
        (Some(nl_on), Some(sm_on)) => Some(memo(
            "cc-bento-row-nl-stage",
            (ctx.tile_ver, nl_on, sm_on, sm_memo_key),
            || {
                let nl_card = build_night_light_card(nl_on, CC_BENTO_COL_W_DIP, cc, ctx);
                let sm_card =
                    build_stage_manager_bento_tile(sm_on, CC_BENTO_COL_W_DIP, sm_inter, cc, ctx);
                row()
                    .key("cc-bento-row-nl-stage")
                    .w_full()
                    .h(CC_TOGGLE_CARD_HEIGHT_DIP)
                    .gap(CC_GAP_DIP)
                    .child(nl_card)
                    .child(sm_card)
            },
        )),
    }
}

use macos_kit::materials::apply_magnify_lens;
use macos_kit::theme::{GlassBackdropMode, MacTheme};
use macos_kit::tokens::sizes::CAPSULE_RADIUS_DIP;
use rune::{
    Anim, Color, Drag, El, Icon, Phase, ScrollFade, ScrollSpec, Shadow, Spring, TextStyle,
    Transition, Tx, WheelEvent, col, el, icon, memo, row, spacer, text,
};

use crate::colors::{
    FloatingElevation, accent_blue_for, apply_bento_card_border, apply_floating_elevation_shadow,
    apply_popover_dual_hairline_bezel_with_accessibility, cc_medallion_blue, cc_medallion_inactive,
    cc_music_gradient, cc_pill_press_energize_fill, cc_slider_trough, cc_telemetry_green,
    destructive_red, fg_muted, fg_primary, fg_secondary, popover_card_active_fill_accessible,
    popover_card_fill_accessible, popover_card_press_energize_border,
    popover_card_press_energize_fill, popover_hover_fill, popover_separator, srgb_rgba,
};
use crate::i18n::UiLocale;
use crate::motion::{
    CC_CIRCLE_PRESS_SCALE, GLASS_PRESS_CARD_SCALE, GLASS_PRESS_PILL_SCALE, GLASS_PRESS_ROW_SCALE,
    SPRING_CC_CIRCLE_PRESS, SPRING_CC_SLIDER_THUMB, SPRING_CC_TOGGLE_FILL, ShellMotionProfile,
    cc_press_motion_pair,
};
use crate::tokens::{
    CC_BENTO_COL_W_DIP, CC_BENTO_ROW1_HEIGHT_DIP, CC_BENTO_ROW2_HEIGHT_DIP,
    CC_CONNECTIVITY_CIRCLE_SIZE_DIP, CC_CONNECTIVITY_PAD_DIP, CC_CONNECTIVITY_ROW_GAP_DIP,
    CC_CONNECTIVITY_ROW_HEIGHT_DIP, CC_CONNECTIVITY_ROW_RADIUS_DIP,
    CC_FLOATING_SHEET_GRABBER_H_DIP,
    CC_FLOATING_SHEET_GRABBER_W_DIP, CC_FLOATING_SHEET_HEADER_CIRCLE_DIP,
    CC_FLOATING_SHEET_RADIUS_DIP, CC_FLOATING_SHEET_SCRIM_ALPHA, CC_FLOATING_SHEET_WIDTH_DIP,
    CC_FOOTER_HEIGHT_DIP, CC_FULL_CARD_HEIGHT_DIP, CC_GAP_DIP, CC_LANG_PAD_DIP,
    CC_LANG_SEGMENT_RADIUS_DIP, CC_LOCALE_PILL_W_DIP, CC_MEDALLION_SIZE_DIP, CC_MODULE_RADIUS_DIP,
    CC_PAD_DIP, CC_PULL_DOWN_OPEN_THRESHOLD_DIP, CC_SHEET_PUSH_UP_CLOSE_THRESHOLD_DIP,
    CC_TELEMETRY_PILL_W_DIP, CC_TOGGLE_CARD_HEIGHT_DIP, CC_TOGGLE_GAP_DIP, CC_TOGGLE_PAD_X_DIP,
    CC_TOGGLE_SUBTITLE_FONT_SIZE_DIP, CC_TOGGLE_TITLE_FONT_SIZE_DIP, CONTROL_CENTER_WIDTH_DIP,
    POPOVER_CORNER_RADIUS_DIP,
};

use super::control_center_sheets::{
    build_bluetooth_sheet_content, build_sound_sheet_content, build_wifi_sheet_content,
    build_wired_sheet_content,
};
use super::icons::{
    BLUETOOTH_ICON, CC_CHEVRON_DOWN_ICON, CC_CHEVRON_RIGHT_ICON,
    CC_ENERGY_SAVER_ICON, CC_NIGHT_SHIFT_ICON, DESKTOP_TOGGLE_ICON, DND_MOON_ICON,
    DOCK_TOGGLE_ICON,
    ETHERNET_RJ45_ICON, MEDIA_NEXT_ICON, MEDIA_PAUSE_ICON, MEDIA_PLAY_ICON, MEDIA_PREV_ICON,
    MUSIC_NOTE_ICON, REDUCE_MOTION_ICON, SPEAKER_ICON, SPEAKER_MUTED_ICON, SUN_ICON,
    wifi_signal_icon_for_bars,
};
use super::layout::compute_popover_size_dip;
use super::model::{
    CC_SLIDER_LENS_H_DIP, CC_SLIDER_LENS_W_DIP, CC_SLIDER_THUMB_REST_H_DIP,
    CC_SLIDER_THUMB_REST_W_DIP, ControlCenterHitZone, ControlCenterSheetKind,
    ControlCenterSliderKind, ControlCenterState, PopoverContent, PopoverState,
    format_bluetooth_subtitle, format_wifi_subtitle, format_wired_subtitle,
};

#[inline]
fn f32_bits(v: f32) -> u32 {
    if v == 0.0 { 0 } else { v.to_bits() }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_cc_slider_thumb(
    key: &'static str,
    center_x: f32,
    track_w: f32,
    track_h: f32,
    is_dragging: bool,
    thumb_color: Color,
    dark: bool,
    reduce_transparency: bool,
    reduce_motion: bool,
) -> El {
    let thumb_motion = if reduce_motion {
        Spring::NONE
    } else {
        SPRING_CC_SLIDER_THUMB
    };
    if is_dragging {
        let w = CC_SLIDER_LENS_W_DIP;
        let h = CC_SLIDER_LENS_H_DIP;
        let x = (center_x - w * 0.5).clamp(-2.0, (track_w - w + 2.0).max(-2.0));
        let y = (track_h - h) * 0.5;
        if reduce_transparency {
            let rim = if dark {
                Color::BLACK.alpha(0.38)
            } else {
                Color::BLACK.alpha(0.28)
            };
            return el()
                .key(key)
                .absolute(x, y)
                .size(w, h)
                .motion(thumb_motion)
                .radius(h * 0.5)
                .continuous_corners()
                .fill(thumb_color)
                .border(1.0, rim)
                .box_shadow(Shadow::core_animation(
                    0.0,
                    2.0,
                    6.0,
                    Color::BLACK.alpha(0.32),
                ));
        }
        let lens_theme = MacTheme {
            dark,
            reduce_transparency,
            reduce_motion,
            backdrop_mode: GlassBackdropMode::InWindowBlur,
            ..MacTheme::default()
        };
        apply_magnify_lens(
            el().key(key).absolute(x, y).size(w, h).motion(thumb_motion),
            &lens_theme,
            CAPSULE_RADIUS_DIP,
            1.0,
            true,
        )
    } else {
        let w = CC_SLIDER_THUMB_REST_W_DIP;
        let h = CC_SLIDER_THUMB_REST_H_DIP;
        let x = (center_x - w * 0.5).clamp(2.0, (track_w - w - 2.0).max(2.0));
        let y = (track_h - h) * 0.5;
        let border_color = if reduce_transparency {
            if dark {
                Color::BLACK.alpha(0.35)
            } else {
                Color::BLACK.alpha(0.24)
            }
        } else {
            Color::BLACK.alpha(0.10)
        };
        el().key(key)
            .absolute(x, y)
            .size(w, h)
            .motion(thumb_motion)
            .radius(h * 0.5)
            .continuous_corners()
            .fill(thumb_color)
            .border(0.5, border_color)
            .box_shadow(Shadow::core_animation(
                0.0,
                1.0,
                3.0,
                Color::BLACK.alpha(0.30),
            ))
    }
}

#[allow(clippy::too_many_lines)]
pub(super) fn control_center_body(
    s: &PopoverState,
    cc: &ControlCenterState,
    dark: bool,
    scale: f32,
    reduce_transparency: bool,
    motion_profile: ShellMotionProfile,
) -> El {
    let lock_other_controls = s.active_slider_drag;
    let active_slider_target = s.active_slider_target;
    let sheet_open = s.active_floating_sheet.is_some();
    let sheet_progress = s.sheet_anim.pos.clamp(0.0, 1.05);
    let sheet_visible = s.sheet_render_kind.is_some() && (sheet_open || sheet_progress > 0.002);

    let strings = cc.locale.strings();
    let primary = fg_primary(dark);
    let secondary = fg_secondary(dark);
    let muted = fg_muted(dark);
    let card_bg = popover_card_fill_accessible(dark, reduce_transparency);
    let card_active_bg = popover_card_active_fill_accessible(dark, reduce_transparency);
    let hover_bg = popover_hover_fill(dark);
    let medallion_blue = cc_medallion_blue();
    let medallion_off = cc_medallion_inactive(dark);
    let reduce_motion = motion_profile.reduce_motion;
    let (press_down_anim, press_up_anim) = cc_press_motion_pair(motion_profile);
    let pill_press = cc_pill_press_energize_fill(dark, reduce_transparency);

    // =========================================================================
    // Row 1 — Pixel-Symmetric 2-Column Bento Grid (`height = 178 DIP`, `gap = 8 DIP`)
    // Left: 3 independent connectivity capsules (`有线网络`, `无线网络`, `蓝牙`)
    // Right: 3 independent stacked tiles (`自动隐藏`, `桌面图标`, `勿扰模式`)
    // =========================================================================
    let build_connectivity_row = |kind: ControlCenterSheetKind,
                                  row_key: &'static str,
                                  circle_key: &'static str,
                                  outer_key: &'static str,
                                  title: &'static str,
                                  subtitle: &str,
                                  active: bool,
                                  circle_dimmed: bool,
                                  glyph: &'static Icon|
     -> El {
        let circle_hovered =
            s.cc_hovered_circle == Some(kind) && !sheet_open && !lock_other_controls;
        let outer_hovered = s.cc_hovered_outer == Some(kind)
            && s.cc_hovered_circle != Some(kind)
            && !sheet_open
            && !lock_other_controls;
        let circle_pressed = s.cc_pressed_circle == Some(kind) && !sheet_open;
        let pull_dy = s
            .cc_pull_preview
            .filter(|(k, _)| *k == kind)
            .map(|(_, dy)| dy)
            .unwrap_or(0.0);
        let pull_frac = (pull_dy / CC_PULL_DOWN_OPEN_THRESHOLD_DIP).clamp(0.0, 1.0);

        // CircleToggleZone (`32×32 DIP`): independent hover glow + critically damped press rebound.
        let circle_base_fill = if active {
            if circle_hovered {
                medallion_blue.mix(Color::WHITE, 0.16)
            } else {
                medallion_blue
            }
        } else if circle_hovered {
            if dark {
                Color::WHITE.alpha(0.24)
            } else {
                srgb_rgba(0, 0, 0, 0.16)
            }
        } else {
            medallion_off
        };
        let circle_border = if circle_hovered {
            if dark {
                Color::WHITE.alpha(0.42)
            } else {
                srgb_rgba(0, 0, 0, 0.22)
            }
        } else if active {
            Color::WHITE.alpha(0.16)
        } else {
            Color::WHITE.alpha(if dark { 0.08 } else { 0.12 })
        };
        let circle_scale = if circle_pressed && !reduce_motion {
            CC_CIRCLE_PRESS_SCALE
        } else {
            1.0
        };
        let circle_spring = if reduce_motion {
            Spring::NONE
        } else {
            SPRING_CC_CIRCLE_PRESS
        };

        let circle_disc = el()
            .key(circle_key)
            .role("button")
            .label(title)
            .size(CC_CONNECTIVITY_CIRCLE_SIZE_DIP, CC_CONNECTIVITY_CIRCLE_SIZE_DIP)
            .radius(CC_CONNECTIVITY_CIRCLE_SIZE_DIP * 0.5)
            .fill(circle_base_fill)
            .border(1.0, circle_border)
            .opacity(if circle_dimmed { 0.52 } else { 1.0 })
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

        let circle_wrap = el()
            .key(format!("{circle_key}-wrap"))
            .size(CC_CONNECTIVITY_CIRCLE_SIZE_DIP, CC_CONNECTIVITY_CIRCLE_SIZE_DIP)
            .child(circle_disc)
            .child(
                el().key(format!("{circle_key}-icon"))
                    .absolute(0.0, 0.0)
                    .size(CC_CONNECTIVITY_CIRCLE_SIZE_DIP, CC_CONNECTIVITY_CIRCLE_SIZE_DIP)
                    .center()
                    .inert()
                    .opacity(if circle_dimmed { 0.65 } else { 1.0 })
                    .child(icon(glyph, 15.0).motion(Spring::NONE).color(if active {
                        Color::WHITE.alpha(0.98)
                    } else {
                        secondary
                    })),
            );

        // OuterExpandZone: title + subtitle + subtle pull-down chevron indicator on hover.
        let mut outer_col = row()
            .key(outer_key)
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
                        text(title)
                            .motion(Spring::NONE)
                            .font(TextStyle::new(12.2, 620.0))
                            .color(primary)
                            .truncate(),
                    )
                    .child(
                        text(subtitle)
                            .key(format!("{row_key}-subtitle"))
                            .motion(Spring::NONE)
                            .font(TextStyle::new(10.2, 470.0))
                            .color(muted)
                            .truncate(),
                    ),
            );
        if outer_hovered || pull_frac > 0.05 {
            outer_col = outer_col.child(
                icon(&CC_CHEVRON_DOWN_ICON, 11.0)
                    .key(format!("{row_key}-chevron"))
                    .motion(Spring::NONE)
                    .transition(Transition::none())
                    .color(muted.alpha(0.75 + 0.20 * pull_frac)),
            );
        }

        let row_bg = if pull_frac > 0.02 {
            if dark {
                Color::WHITE.alpha(0.11 + 0.07 * pull_frac)
            } else {
                srgb_rgba(0, 0, 0, 0.07 + 0.05 * pull_frac)
            }
        } else if outer_hovered {
            hover_bg
        } else {
            Color::TRANSPARENT
        };
        let pull_scale = if reduce_motion {
            1.0
        } else {
            1.0 + 0.03 * pull_frac
        };

        row()
            .key(row_key)
            .role("group")
            .label(title)
            .w_full()
            .h(CC_CONNECTIVITY_ROW_HEIGHT_DIP)
            .px(6.0)
            .gap(8.0)
            .center_y()
            .radius(CC_CONNECTIVITY_ROW_RADIUS_DIP)
            .continuous_corners()
            .fill(row_bg)
            .scale(pull_scale)
            .offset(0.0, if reduce_motion { 0.0 } else { pull_dy * 0.25 })
            .motion(if reduce_motion {
                Spring::NONE
            } else {
                Spring::new(0.12, 0.0)
            })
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
    };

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

    let tile_ver = (
        dark,
        reduce_transparency,
        reduce_motion,
        cc.locale,
        lock_other_controls,
        sheet_open,
    );

    let connectivity_card = memo(
        "cc-connectivity-card",
        (
            tile_ver,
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
            let wired_row = build_connectivity_row(
                ControlCenterSheetKind::Wired,
                "cc-row-wired",
                "cc-circle-wired",
                "cc-outer-wired",
                strings.cc_wired_network,
                wired_sub.as_str(),
                wired_active,
                wired_dimmed,
                &ETHERNET_RJ45_ICON,
            );

            let wifi_icon = wifi_signal_icon_for_bars(
                cc.wifi_adapter_present,
                cc.wifi_radio_on,
                cc.wifi_connected,
                cc.wifi_signal_bars,
            );
            let wifi_row = build_connectivity_row(
                ControlCenterSheetKind::Wifi,
                "cc-row-wifi",
                "cc-circle-wifi",
                "cc-outer-wifi",
                strings.cc_wireless_network,
                wifi_sub.as_str(),
                wifi_active,
                wifi_dimmed,
                wifi_icon,
            );

            let bluetooth_row = build_connectivity_row(
                ControlCenterSheetKind::Bluetooth,
                "cc-row-bluetooth",
                "cc-circle-bluetooth",
                "cc-outer-bluetooth",
                strings.cc_bluetooth,
                bluetooth_sub.as_str(),
                bluetooth_active,
                bluetooth_dimmed,
                &BLUETOOTH_ICON,
            );

            apply_bento_card_border(
                col()
                    .key("cc-connectivity-card")
                    .w(CC_BENTO_COL_W_DIP)
                    .h(CC_BENTO_ROW1_HEIGHT_DIP)
                    .px(CC_CONNECTIVITY_PAD_DIP)
                    .py(CC_CONNECTIVITY_PAD_DIP)
                    .gap(CC_CONNECTIVITY_ROW_GAP_DIP)
                    .radius(CC_MODULE_RADIUS_DIP)
                    .continuous_corners()
                    .fill(card_bg),
                dark,
                false,
                reduce_transparency,
            )
            .child(wired_row)
            .child(wifi_row)
            .child(bluetooth_row)
        },
    );

    let bento_toggle_card = |key: &'static str,
                             title: &'static str,
                             subtitle: &'static str,
                             active: bool,
                             glyph: &'static Icon| {
        let toggle_spring = if reduce_motion {
            Spring::NONE
        } else {
            SPRING_CC_TOGGLE_FILL
        };
        let mut r = apply_bento_card_border(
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
                .fill(if active { card_active_bg } else { card_bg })
                .motion(toggle_spring),
            dark,
            active,
            reduce_transparency,
        );
        if !lock_other_controls && !sheet_open {
            r = r
                .hover(if active {
                    if dark {
                        Color::WHITE.alpha(0.19)
                    } else {
                        srgb_rgba(0, 0, 0, 0.13)
                    }
                } else {
                    hover_bg
                })
                .press(popover_card_press_energize_fill(
                    dark,
                    active,
                    reduce_transparency,
                ))
                .press_border(popover_card_press_energize_border(
                    dark,
                    reduce_transparency,
                ))
                .press_scale(if reduce_motion {
                    1.0
                } else {
                    GLASS_PRESS_CARD_SCALE
                })
                .press_motion(press_down_anim, press_up_anim);
        }
        r.child(
            el().size(CC_MEDALLION_SIZE_DIP, CC_MEDALLION_SIZE_DIP)
                .center()
                .radius(CC_MEDALLION_SIZE_DIP * 0.5)
                .fill(if active { medallion_blue } else { medallion_off })
                .motion(toggle_spring)
                .child(icon(glyph, 14.0).motion(Spring::NONE).color(if active || dark {
                    Color::WHITE.alpha(0.96)
                } else {
                    primary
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
                        .color(primary)
                        .truncate(),
                )
                .child(
                    text(subtitle)
                        .motion(Spring::NONE)
                        .font(TextStyle::new(CC_TOGGLE_SUBTITLE_FONT_SIZE_DIP, 480.0))
                        .color(if active { secondary } else { muted })
                        .truncate(),
                ),
        )
    };

    let autohide_btn = memo("cc-toggle-autohide", (tile_ver, cc.dock_auto_hide), || {
        bento_toggle_card(
            "cc-toggle-autohide",
            strings.cc_autohide,
            if cc.dock_auto_hide {
                strings.cc_on
            } else {
                strings.cc_off
            },
            cc.dock_auto_hide,
            &DOCK_TOGGLE_ICON,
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
        (tile_ver, cc.desktop_icons_visible),
        || {
            bento_toggle_card(
                "cc-toggle-desktop-icons",
                strings.cc_desktop_icons,
                if cc.desktop_icons_visible {
                    strings.cc_visible
                } else {
                    strings.cc_hidden
                },
                cc.desktop_icons_visible,
                &DESKTOP_TOGGLE_ICON,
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

    let dnd_btn = memo("cc-toggle-dnd", (tile_ver, cc.do_not_disturb), || {
        bento_toggle_card(
            "cc-toggle-dnd",
            strings.cc_do_not_disturb,
            if cc.do_not_disturb {
                strings.cc_on
            } else {
                strings.cc_off
            },
            cc.do_not_disturb,
            &DND_MOON_ICON,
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

    let right_toggles_col = col()
        .key("cc-toggles-col")
        .w(CC_BENTO_COL_W_DIP)
        .h(CC_BENTO_ROW1_HEIGHT_DIP)
        .gap(CC_GAP_DIP)
        .child(autohide_btn)
        .child(desktop_icons_btn)
        .child(dnd_btn);

    let bento_row1 = row()
        .key("cc-bento-row1")
        .w_full()
        .h(CC_BENTO_ROW1_HEIGHT_DIP)
        .gap(CC_GAP_DIP)
        .child(connectivity_card)
        .child(right_toggles_col);

    // =========================================================================
    // Row 2 — Strictly Symmetric 2-Column Row (`54 DIP`):
    // Left `[ 减弱动态效果 ]` + Right `[ 节能模式 ]`
    // =========================================================================
    let reduce_motion_btn = memo("cc-toggle-reduce-motion", (tile_ver, cc.reduce_motion), || {
        bento_toggle_card(
            "cc-toggle-reduce-motion",
            strings.cc_reduce_motion,
            if cc.reduce_motion {
                strings.cc_on
            } else {
                strings.cc_off
            },
            cc.reduce_motion,
            &REDUCE_MOTION_ICON,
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
    let energy_saver_btn = memo("cc-toggle-energy-saver", (tile_ver, energy_saver_on), || {
        bento_toggle_card(
            "cc-toggle-energy-saver",
            strings.cc_energy_saver,
            if energy_saver_on {
                strings.cc_on
            } else {
                strings.cc_off
            },
            energy_saver_on,
            &CC_ENERGY_SAVER_ICON,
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

    let bento_row2 = row()
        .key("cc-bento-row2")
        .w_full()
        .h(CC_BENTO_ROW2_HEIGHT_DIP)
        .gap(CC_GAP_DIP)
        .child(reduce_motion_btn)
        .child(energy_saver_btn);

    // Optional Night Shift tile row ONLY when Night Shift is explicitly populated.
    let night_light_row: Option<El> = cc.night_light_enabled.map(|nl_on| {
        memo("cc-toggle-night-light", (tile_ver, nl_on), || {
            let full_w = CONTROL_CENTER_WIDTH_DIP - CC_PAD_DIP * 2.0;
            bento_toggle_card(
                "cc-toggle-night-light",
                strings.cc_night_light,
                if nl_on { strings.cc_on } else { strings.cc_off },
                nl_on,
                &CC_NIGHT_SHIFT_ICON,
            )
            .w(full_w)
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
        })
    });

    // =========================================================================
    // Row 3 — Sound Card (`300 x 68 DIP`) with iOS Hotzone + Pull-Down -> Sound Floating Sheet
    // =========================================================================
    let vol = cc.volume_percent.min(100);
    let sound_chevron_w = 24.0_f32;
    let sound_chevron_gap = 6.0_f32;
    let full_slider_track_w = (CONTROL_CENTER_WIDTH_DIP - CC_PAD_DIP * 2.0) - 24.0 - 26.0 - 8.0;
    let slider_track_w = full_slider_track_w - sound_chevron_gap - sound_chevron_w;
    let slider_track_h = 24.0_f32;
    let pointer_thumb_size = 20.0_f32;
    let thumb_inset = 2.0_f32;
    let visual_travel_w = (slider_track_w - CC_SLIDER_THUMB_REST_W_DIP - thumb_inset * 2.0).max(1.0);
    let full_visual_travel_w =
        (full_slider_track_w - CC_SLIDER_THUMB_REST_W_DIP - thumb_inset * 2.0).max(1.0);
    let fill_frac = f32::from(vol) / 100.0;
    let thumb_center_x = thumb_inset + CC_SLIDER_THUMB_REST_W_DIP * 0.5 + visual_travel_w * fill_frac;
    let volume_dragging =
        lock_other_controls && active_slider_target != Some(ControlCenterSliderKind::Brightness);
    let fill_pill_w = if volume_dragging && !reduce_transparency {
        (thumb_center_x - thumb_inset).clamp(2.0, slider_track_w - 4.0)
    } else {
        (thumb_center_x - thumb_inset + CC_SLIDER_THUMB_REST_W_DIP * 0.5)
            .clamp(CC_SLIDER_THUMB_REST_W_DIP, slider_track_w - 4.0)
    };

    let mute_hovered =
        s.cc_hovered_circle == Some(ControlCenterSheetKind::Sound) && !sheet_open && !lock_other_controls;
    let sound_header_hovered = s.cc_hovered_outer == Some(ControlCenterSheetKind::Sound)
        && s.cc_hovered_circle != Some(ControlCenterSheetKind::Sound)
        && !sheet_open
        && !lock_other_controls;
    let sound_pull_dy = s
        .cc_pull_preview
        .filter(|(k, _)| *k == ControlCenterSheetKind::Sound)
        .map(|(_, dy)| dy)
        .unwrap_or(0.0);
    let sound_pull_frac = (sound_pull_dy / CC_PULL_DOWN_OPEN_THRESHOLD_DIP).clamp(0.0, 1.0);

    let sound_card = memo(
        "cc-sound-card",
        (
            tile_ver,
            vol,
            cc.is_muted,
            volume_dragging,
            mute_hovered,
            sound_header_hovered,
            f32_bits(sound_pull_dy),
        ),
        || {
            let mut mute_disc = el()
                .key("cc-mute-btn")
                .role("button")
                .label(if cc.is_muted {
                    strings.cc_unmute
                } else {
                    strings.cc_mute
                })
                .size(26.0, 24.0)
                .radius(12.0)
                .fill(if cc.is_muted {
                    destructive_red().alpha(if mute_hovered { 0.28 } else { 0.18 })
                } else if mute_hovered {
                    hover_bg
                } else {
                    Color::TRANSPARENT
                });
            if !lock_other_controls && !sheet_open {
                mute_disc = mute_disc
                    .press(pill_press)
                    .press_scale(if reduce_motion {
                        1.0
                    } else {
                        GLASS_PRESS_PILL_SCALE
                    })
                    .press_motion(press_down_anim, press_up_anim);
            }
            let mute_disc = mute_disc
                .hit()
                .on_hover_change(|state: &mut PopoverState, hovered: bool, tx: &mut Tx| {
                    if hovered {
                        if state.cc_hovered_circle != Some(ControlCenterSheetKind::Sound) {
                            state.cc_hovered_circle = Some(ControlCenterSheetKind::Sound);
                            tx.instant();
                        }
                    } else if state.cc_hovered_circle == Some(ControlCenterSheetKind::Sound) {
                        state.cc_hovered_circle = None;
                        tx.instant();
                    }
                })
                .on_drag(|state: &mut PopoverState, d: &mut Drag, tx: &mut Tx| {
                    state.handle_cc_row_drag(
                        ControlCenterSheetKind::Sound,
                        ControlCenterHitZone::CircleToggleZone,
                        d,
                        tx,
                    );
                });
            let mute_btn = el()
                .key("cc-mute-btn-wrap")
                .size(26.0, 24.0)
                .child(mute_disc)
                .child(
                    el().key("cc-mute-btn-icon")
                        .absolute(0.0, 0.0)
                        .size(26.0, 24.0)
                        .center()
                        .inert()
                        .child(
                            icon(
                                if cc.is_muted || vol == 0 {
                                    &SPEAKER_MUTED_ICON
                                } else {
                                    &SPEAKER_ICON
                                },
                                14.5,
                            )
                            .motion(Spring::NONE)
                            .color(if cc.is_muted {
                                destructive_red()
                            } else {
                                secondary
                            }),
                        ),
                );

            let slider_fill_color = if cc.is_muted {
                Color::WHITE.alpha(0.32)
            } else if dark {
                Color::WHITE.alpha(0.92)
            } else {
                medallion_blue
            };
            let thumb_color = if cc.is_muted && dark {
                Color::WHITE.alpha(0.84)
            } else {
                Color::WHITE
            };

            let volume_slider = el()
                .key("cc-volume-slider")
                .role("slider")
                .label(strings.cc_sound)
                .size(slider_track_w, slider_track_h)
                .on_layout_tx(|state: &mut PopoverState, rect: [f32; 4], tx: &mut Tx| {
                    if rect[2] > 0.5 && rect[3] > 0.5 {
                        let m = state.shadow_margin_dip.max(0.0);
                        state.volume_slider_card_rect_dip =
                            Some((rect[0] - m, rect[1] - m, rect[2], rect[3]));
                    }
                    tx.live_only();
                })
                .hit()
                .on_drag(move |state: &mut PopoverState, d: &mut Drag, _tx: &mut Tx| {
                    if state.active_floating_sheet.is_some() {
                        return;
                    }
                    if d.phase == Phase::Up {
                        state.active_slider_drag = false;
                        state.active_slider_target = None;
                        if d.cancelled() {
                            return;
                        }
                    } else {
                        state.active_slider_drag = true;
                        state.active_slider_target = Some(ControlCenterSliderKind::Volume);
                    }
                    let min_center = thumb_inset + pointer_thumb_size * 0.5;
                    let span = (d.w - pointer_thumb_size - thumb_inset * 2.0).max(1.0);
                    let frac = ((d.x - min_center) / span).clamp(0.0, 1.0);
                    state.apply_volume_from_fraction(frac);
                })
                .on_wheel(|state: &mut PopoverState, ev: WheelEvent, _tx: &mut Tx| {
                    if state.active_floating_sheet.is_some() || ev.dy.abs() < 0.01 {
                        return false;
                    }
                    let delta: i16 = if ev.dy > 0.0 { 4 } else { -4 };
                    let cur = match &state.content {
                        PopoverContent::ControlCenter(inner) => i16::from(inner.volume_percent),
                        _ => return false,
                    };
                    let next = (cur + delta).clamp(0, 100) as f32 / 100.0;
                    state.apply_volume_from_fraction(next);
                    true
                })
                .child(
                    el().absolute(0.0, 0.0)
                        .size(slider_track_w, slider_track_h)
                        .radius(12.0)
                        .child(
                            el().absolute(0.0, 0.0)
                                .size(slider_track_w, slider_track_h)
                                .radius(12.0)
                                .fill(cc_slider_trough(dark))
                                .border(1.0, Color::WHITE.alpha(0.09)),
                        )
                        .children((vol > 0).then(|| {
                            el().key("cc-volume-fill")
                                .absolute(thumb_inset, thumb_inset)
                                .size(fill_pill_w, pointer_thumb_size)
                                .radius(pointer_thumb_size * 0.5)
                                .fill(slider_fill_color)
                                .motion(Spring::NONE)
                        })),
                )
                .child(build_cc_slider_thumb(
                    "cc-volume-thumb",
                    thumb_center_x,
                    slider_track_w,
                    slider_track_h,
                    volume_dragging,
                    thumb_color,
                    dark,
                    reduce_transparency,
                    reduce_motion,
                ));

            // Clicking the right `›` audio output button opens the Sound iOS floating sheet.
            let mut sound_outputs_disc = el()
                .key("cc-sound-outputs-toggle")
                .role("button")
                .label(strings.cc_output_devices)
                .size(sound_chevron_w, 24.0)
                .radius(12.0)
                .fill(Color::TRANSPARENT);
            if !lock_other_controls && !sheet_open {
                sound_outputs_disc = sound_outputs_disc
                    .hover(hover_bg)
                    .press(pill_press)
                    .press_scale(if reduce_motion {
                        1.0
                    } else {
                        GLASS_PRESS_PILL_SCALE
                    })
                    .press_motion(press_down_anim, press_up_anim);
            }
            let sound_outputs_disc =
                sound_outputs_disc
                    .hit()
                    .on_press_tx(|state: &mut PopoverState, tx: &mut Tx| {
                        if state.active_slider_drag || state.active_floating_sheet.is_some() {
                            return;
                        }
                        state.open_cc_floating_sheet(ControlCenterSheetKind::Sound, Some(tx));
                        if let Some(cb) = &state.callbacks.on_toggle_sound_outputs {
                            cb();
                        }
                    });
            let sound_outputs_btn = el()
                .key("cc-sound-outputs-toggle-wrap")
                .size(sound_chevron_w, 24.0)
                .child(sound_outputs_disc)
                .child(
                    el().key("cc-sound-outputs-toggle-icon")
                        .absolute(0.0, 0.0)
                        .size(sound_chevron_w, 24.0)
                        .center()
                        .inert()
                        .child(
                            icon(&CC_CHEVRON_RIGHT_ICON, 14.0)
                                .motion(Spring::NONE)
                                .color(secondary),
                        ),
                );

            let sound_header_row = row()
                .key("cc-sound-header")
                .w_full()
                .h(20.0)
                .px(4.0)
                .gap(5.0)
                .center_y()
                .radius(6.0)
                .fill(if sound_header_hovered || sound_pull_frac > 0.02 {
                    hover_bg
                } else {
                    Color::TRANSPARENT
                })
                .hit()
                .on_hover_change(|state: &mut PopoverState, hovered: bool, tx: &mut Tx| {
                    if hovered {
                        if state.cc_hovered_outer != Some(ControlCenterSheetKind::Sound) {
                            state.cc_hovered_outer = Some(ControlCenterSheetKind::Sound);
                            tx.instant();
                        }
                    } else if state.cc_hovered_outer == Some(ControlCenterSheetKind::Sound) {
                        state.cc_hovered_outer = None;
                        tx.instant();
                    }
                })
                .on_drag(|state: &mut PopoverState, d: &mut Drag, tx: &mut Tx| {
                    state.handle_cc_row_drag(
                        ControlCenterSheetKind::Sound,
                        ControlCenterHitZone::OuterExpandZone,
                        d,
                        tx,
                    );
                })
                .on_wheel(|state: &mut PopoverState, ev: WheelEvent, tx: &mut Tx| {
                    state.handle_cc_row_wheel(ControlCenterSheetKind::Sound, ev, tx)
                })
                .child(
                    text(strings.cc_sound)
                        .font(TextStyle::new(12.0, 620.0))
                        .color(primary),
                )
                .children((sound_header_hovered || sound_pull_frac > 0.05).then(|| {
                    icon(&CC_CHEVRON_DOWN_ICON, 11.0)
                        .motion(Spring::NONE)
                        .color(muted.alpha(0.8))
                }))
                .child(spacer())
                .child(
                    text(if cc.is_muted {
                        strings.cc_muted.to_string()
                    } else {
                        format!("{vol}%")
                    })
                    .key("cc-volume-label")
                    .font(TextStyle::new(11.5, 560.0).features("'tnum' 1"))
                    .color(if cc.is_muted { muted } else { secondary }),
                );

            apply_bento_card_border(
                col()
                    .key("cc-sound-card")
                    .w_full()
                    .h(CC_FULL_CARD_HEIGHT_DIP)
                    .px(10.0)
                    .py(9.0)
                    .gap(6.0)
                    .radius(CC_MODULE_RADIUS_DIP)
                    .continuous_corners()
                    .fill(card_bg)
                    .scale(if reduce_motion {
                        1.0
                    } else {
                        1.0 + 0.02 * sound_pull_frac
                    }),
                dark,
                false,
                reduce_transparency,
            )
            .on_layout_tx(|state: &mut PopoverState, rect: [f32; 4], tx: &mut Tx| {
                if rect[2] > 0.5 && rect[3] > 0.5 {
                    let m = state.shadow_margin_dip.max(0.0);
                    state.cc_row_rects_dip.insert(
                        ControlCenterSheetKind::Sound,
                        [rect[0] - m, rect[1] - m, rect[2], rect[3]],
                    );
                }
                tx.live_only();
            })
            .child(sound_header_row)
            .child(
                row()
                    .w_full()
                    .h(24.0)
                    .px(2.0)
                    .center_y()
                    .child(mute_btn)
                    .child(el().w(8.0))
                    .child(volume_slider)
                    .child(el().w(sound_chevron_gap))
                    .child(sound_outputs_btn),
            )
        },
    );

    // Optional built-in LCD / External DDC-CI Display Brightness capsule card (`300 x 68 DIP`).
    let display_card: Option<El> = cc.brightness_percent.map(|raw_bright| {
        let bright = raw_bright.min(100);
        let brightness_dragging =
            lock_other_controls && active_slider_target == Some(ControlCenterSliderKind::Brightness);
        memo(
            "cc-display-card",
            (tile_ver, bright, brightness_dragging),
            || {
                let b_center_x = thumb_inset
                    + CC_SLIDER_THUMB_REST_W_DIP * 0.5
                    + full_visual_travel_w * (f32::from(bright) / 100.0);
                let b_fill_w = if brightness_dragging && !reduce_transparency {
                    (b_center_x - thumb_inset).clamp(2.0, full_slider_track_w - 4.0)
                } else {
                    (b_center_x - thumb_inset + CC_SLIDER_THUMB_REST_W_DIP * 0.5)
                        .clamp(CC_SLIDER_THUMB_REST_W_DIP, full_slider_track_w - 4.0)
                };
                let b_fill_color = if dark {
                    Color::WHITE.alpha(0.92)
                } else {
                    medallion_blue
                };

                let display_badge = el()
                    .size(26.0, 24.0)
                    .center()
                    .child(icon(&SUN_ICON, 14.5).color(secondary));

                let brightness_slider = el()
                    .key("cc-brightness-slider")
                    .role("slider")
                    .label(strings.cc_display)
                    .size(full_slider_track_w, slider_track_h)
                    .hit()
                    .on_drag(move |state: &mut PopoverState, d: &mut Drag, _tx: &mut Tx| {
                        if state.active_floating_sheet.is_some() {
                            return;
                        }
                        if d.phase == Phase::Up {
                            state.active_slider_drag = false;
                            state.active_slider_target = None;
                            if d.cancelled() {
                                return;
                            }
                        } else {
                            state.active_slider_drag = true;
                            state.active_slider_target = Some(ControlCenterSliderKind::Brightness);
                        }
                        let min_center = thumb_inset + pointer_thumb_size * 0.5;
                        let span = (d.w - pointer_thumb_size - thumb_inset * 2.0).max(1.0);
                        let frac = ((d.x - min_center) / span).clamp(0.0, 1.0);
                        state.apply_brightness_from_fraction(frac);
                    })
                    .on_wheel(|state: &mut PopoverState, ev: WheelEvent, _tx: &mut Tx| {
                        if state.active_floating_sheet.is_some() || ev.dy.abs() < 0.01 {
                            return false;
                        }
                        let delta: i16 = if ev.dy > 0.0 { 4 } else { -4 };
                        let cur = match &state.content {
                            PopoverContent::ControlCenter(inner) => {
                                inner.brightness_percent.map(i16::from).unwrap_or(50)
                            }
                            _ => return false,
                        };
                        let next = (cur + delta).clamp(0, 100) as f32 / 100.0;
                        state.apply_brightness_from_fraction(next);
                        true
                    })
                    .child(
                        el().absolute(0.0, 0.0)
                            .size(full_slider_track_w, slider_track_h)
                            .radius(12.0)
                            .child(
                                el().absolute(0.0, 0.0)
                                    .size(full_slider_track_w, slider_track_h)
                                    .radius(12.0)
                                    .fill(cc_slider_trough(dark))
                                    .border(1.0, Color::WHITE.alpha(0.09)),
                            )
                            .children((bright > 0).then(|| {
                                el().key("cc-brightness-fill")
                                    .absolute(thumb_inset, thumb_inset)
                                    .size(b_fill_w, pointer_thumb_size)
                                    .radius(pointer_thumb_size * 0.5)
                                    .fill(b_fill_color)
                                    .motion(Spring::NONE)
                            })),
                    )
                    .child(build_cc_slider_thumb(
                        "cc-brightness-thumb",
                        b_center_x,
                        full_slider_track_w,
                        slider_track_h,
                        brightness_dragging,
                        Color::WHITE,
                        dark,
                        reduce_transparency,
                        reduce_motion,
                    ));

                apply_bento_card_border(
                    col()
                        .key("cc-display-card")
                        .w_full()
                        .h(CC_FULL_CARD_HEIGHT_DIP)
                        .px(12.0)
                        .py(10.0)
                        .gap(7.0)
                        .radius(CC_MODULE_RADIUS_DIP)
                        .continuous_corners()
                        .fill(card_bg),
                    dark,
                    false,
                    reduce_transparency,
                )
                .child(
                    row()
                        .w_full()
                        .h(17.0)
                        .center_y()
                        .child(
                            text(strings.cc_display)
                                .font(TextStyle::new(12.0, 620.0))
                                .color(primary),
                        )
                        .child(spacer())
                        .child(
                            text(format!("{bright}%"))
                                .key("cc-brightness-label")
                                .font(TextStyle::new(11.5, 560.0).features("'tnum' 1"))
                                .color(secondary),
                        ),
                )
                .child(
                    row()
                        .w_full()
                        .h(24.0)
                        .gap(8.0)
                        .center_y()
                        .child(display_badge)
                        .child(brightness_slider),
                )
            },
        )
    });

    // =========================================================================
    // Row 4 — Sleek Now Playing Media Card (`300 x 68 DIP`)
    // =========================================================================
    let media_title = cc
        .media_title
        .as_deref()
        .filter(|t| !t.trim().is_empty())
        .unwrap_or(strings.cc_not_playing);
    let media_artist = cc
        .media_artist
        .as_deref()
        .filter(|a| !a.trim().is_empty())
        .unwrap_or(strings.cc_media_subtitle);

    let media_card = memo(
        "cc-media-card",
        (
            tile_ver,
            media_title,
            media_artist,
            cc.media_is_playing,
            cc.media_can_prev,
            cc.media_can_next,
        ),
        || {
            let (music_top, music_bot) = cc_music_gradient();
            let art_tile = el()
                .size(40.0, 40.0)
                .center()
                .radius(10.0)
                .continuous_corners()
                .gradient(music_top, music_bot)
                .border(1.0, Color::WHITE.alpha(0.20))
                .child(icon(&MUSIC_NOTE_ICON, 18.0).color(Color::WHITE.alpha(0.96)));

            let transport_hover = if dark {
                Color::WHITE.alpha(0.15)
            } else {
                srgb_rgba(0, 0, 0, 0.10)
            };
            let media_btn = |key: &'static str,
                             label: &'static str,
                             glyph: &'static Icon,
                             enabled: bool,
                             on_press: fn(&mut PopoverState)| {
                let mut disc = el()
                    .key(key)
                    .role("button")
                    .label(label)
                    .size(28.0, 28.0)
                    .radius(14.0)
                    .fill(Color::TRANSPARENT);
                if enabled && !lock_other_controls && !sheet_open {
                    disc = disc
                        .hover(transport_hover)
                        .press(pill_press)
                        .press_scale(if reduce_motion {
                            1.0
                        } else {
                            GLASS_PRESS_PILL_SCALE
                        })
                        .press_motion(press_down_anim, press_up_anim);
                }
                let disc = disc.hit().on_press(on_press);
                el().key(format!("{key}-wrap"))
                    .size(28.0, 28.0)
                    .child(disc)
                    .child(
                        el().key(format!("{key}-icon"))
                            .absolute(0.0, 0.0)
                            .size(28.0, 28.0)
                            .center()
                            .inert()
                            .child(icon(glyph, 13.5).motion(Spring::NONE).color(if enabled {
                                primary
                            } else {
                                muted.alpha(0.45)
                            })),
                    )
            };

            let prev_btn = media_btn(
                "cc-media-prev",
                strings.cc_prev_track,
                &MEDIA_PREV_ICON,
                cc.media_can_prev,
                |state: &mut PopoverState| {
                    if state.active_slider_drag || state.active_floating_sheet.is_some() {
                        return;
                    }
                    if !matches!(
                        &state.content,
                        PopoverContent::ControlCenter(inner) if inner.media_can_prev
                    ) {
                        return;
                    }
                    if let Some(cb) = &state.callbacks.on_media_prev {
                        cb();
                    }
                },
            );
            let play_pause_btn = media_btn(
                "cc-media-play-pause",
                if cc.media_is_playing {
                    strings.cc_pause
                } else {
                    strings.cc_play
                },
                if cc.media_is_playing {
                    &MEDIA_PAUSE_ICON
                } else {
                    &MEDIA_PLAY_ICON
                },
                true,
                |state: &mut PopoverState| {
                    if state.active_slider_drag || state.active_floating_sheet.is_some() {
                        return;
                    }
                    if let PopoverContent::ControlCenter(inner) = &mut state.content {
                        inner.media_is_playing = !inner.media_is_playing;
                    }
                    if let Some(cb) = &state.callbacks.on_media_play_pause {
                        cb();
                    }
                },
            );
            let next_btn = media_btn(
                "cc-media-next",
                strings.cc_next_track,
                &MEDIA_NEXT_ICON,
                cc.media_can_next,
                |state: &mut PopoverState| {
                    if state.active_slider_drag || state.active_floating_sheet.is_some() {
                        return;
                    }
                    if !matches!(
                        &state.content,
                        PopoverContent::ControlCenter(inner) if inner.media_can_next
                    ) {
                        return;
                    }
                    if let Some(cb) = &state.callbacks.on_media_next {
                        cb();
                    }
                },
            );

            apply_bento_card_border(
                row()
                    .key("cc-media-card")
                    .w_full()
                    .h(CC_FULL_CARD_HEIGHT_DIP)
                    .px(12.0)
                    .gap(10.0)
                    .center_y()
                    .radius(CC_MODULE_RADIUS_DIP)
                    .continuous_corners()
                    .fill(card_bg),
                dark,
                false,
                reduce_transparency,
            )
            .child(art_tile)
            .child(
                col()
                    .grow(1.0)
                    .shrink()
                    .gap(2.0)
                    .child(
                        text(media_title)
                            .key("cc-media-title")
                            .font(TextStyle::new(12.5, 620.0))
                            .color(primary)
                            .truncate(),
                    )
                    .child(
                        text(media_artist)
                            .key("cc-media-artist")
                            .font(TextStyle::new(10.5, 460.0))
                            .color(muted)
                            .truncate(),
                    ),
            )
            .child(
                row()
                    .gap(2.0)
                    .center_y()
                    .child(prev_btn)
                    .child(play_pause_btn)
                    .child(next_btn),
            )
        },
    );

    // =========================================================================
    // Row 5 — Compact Telemetry (`196 × 42`) + Language Segmented Pill (`96 × 42`)
    // =========================================================================
    let footer_row = memo(
        "cc-footer-row",
        (tile_ver, cc.cpu_percent, cc.memory_percent),
        || {
            let mini_bar_w = (CC_TELEMETRY_PILL_W_DIP - 20.0 - 19.0) * 0.5;
            let telemetry_metric =
                |key: &'static str, label: &'static str, pct: u8, bar_color: Color| -> El {
                    let clamped = pct.min(100);
                    let fill_w = (mini_bar_w * (f32::from(clamped) / 100.0)).clamp(3.0, mini_bar_w);
                    col()
                        .key(key)
                        .w(mini_bar_w)
                        .gap(4.5)
                        .child(
                            row()
                                .w_full()
                                .center_y()
                                .child(
                                    text(label)
                                        .font(TextStyle::new(10.5, 580.0))
                                        .color(muted),
                                )
                                .child(spacer())
                                .child(
                                    text(format!("{clamped}%"))
                                        .font(TextStyle::new(11.0, 640.0).features("'tnum' 1"))
                                        .color(primary),
                                ),
                        )
                        .child(
                            el().w(mini_bar_w)
                                .h(4.0)
                                .radius(2.0)
                                .fill(if dark {
                                    Color::WHITE.alpha(0.12)
                                } else {
                                    srgb_rgba(0, 0, 0, 0.10)
                                })
                                .child(el().size(fill_w, 4.0).radius(2.0).fill(bar_color)),
                        )
                };

            let telemetry_pill = apply_bento_card_border(
                row()
                    .key("cc-telemetry-row")
                    .w(CC_TELEMETRY_PILL_W_DIP)
                    .h(CC_FOOTER_HEIGHT_DIP)
                    .px(10.0)
                    .gap(9.0)
                    .center_y()
                    .radius(CC_MODULE_RADIUS_DIP)
                    .continuous_corners()
                    .fill(card_bg),
                dark,
                false,
                reduce_transparency,
            )
            .child(telemetry_metric(
                "cc-cpu-badge",
                strings.cc_cpu,
                cc.cpu_percent,
                cc_telemetry_green(),
            ))
            .child(
                el().size(1.0, 20.0)
                    .fill(Color::WHITE.alpha(if dark { 0.10 } else { 0.16 })),
            )
            .child(telemetry_metric(
                "cc-mem-badge",
                strings.cc_mem,
                cc.memory_percent,
                medallion_blue,
            ));

            let seg_active_bg = if dark {
                Color::WHITE.alpha(0.22)
            } else {
                srgb_rgba(0, 0, 0, 0.12)
            };
            let seg_hover_bg = if dark {
                Color::WHITE.alpha(0.10)
            } else {
                srgb_rgba(0, 0, 0, 0.06)
            };

            let locale_segment = |key: &'static str, label: &'static str, target: UiLocale| {
                let active = cc.locale == target;
                let mut r = row()
                    .key(key)
                    .role("button")
                    .label(label)
                    .grow(1.0)
                    .h_full()
                    .center()
                    .radius(CC_LANG_SEGMENT_RADIUS_DIP)
                    .continuous_corners()
                    .fill(if active {
                        seg_active_bg
                    } else {
                        Color::TRANSPARENT
                    });
                if !lock_other_controls && !sheet_open {
                    r = r
                        .hover(if active { seg_active_bg } else { seg_hover_bg })
                        .press(pill_press)
                        .press_scale(if reduce_motion {
                            1.0
                        } else {
                            GLASS_PRESS_ROW_SCALE
                        })
                        .press_motion(press_down_anim, press_up_anim);
                }
                r.on_press(move |state: &mut PopoverState| {
                    if state.active_slider_drag || state.active_floating_sheet.is_some() {
                        return;
                    }
                    let changed = state.locale != target
                        || matches!(
                            &state.content,
                            PopoverContent::ControlCenter(inner) if inner.locale != target
                        );
                    state.set_locale(target);
                    if changed && let Some(cb) = &state.callbacks.on_set_locale {
                        cb(target);
                    }
                })
                .child(
                    text(label)
                        .font(TextStyle::new(11.5, if active { 650.0 } else { 520.0 }))
                        .color(if active { primary } else { muted }),
                )
            };

            let language_pill = apply_bento_card_border(
                row()
                    .key("cc-locale-switch")
                    .w(CC_LOCALE_PILL_W_DIP)
                    .h(CC_FOOTER_HEIGHT_DIP)
                    .padding(CC_LANG_PAD_DIP)
                    .gap(2.0)
                    .center_y()
                    .radius(CC_MODULE_RADIUS_DIP)
                    .continuous_corners()
                    .fill(card_bg),
                dark,
                false,
                reduce_transparency,
            )
            .child(locale_segment("cc-lang-zh", "中文", UiLocale::ZhCn))
            .child(locale_segment("cc-lang-en", "EN", UiLocale::EnUs));

            row()
                .key("cc-footer-row")
                .w_full()
                .h(CC_FOOTER_HEIGHT_DIP)
                .gap(CC_GAP_DIP)
                .center_y()
                .child(telemetry_pill)
                .child(language_pill)
        },
    );

    // Layer 0 — Bento grid stays crisp at `1.0` scale behind the dimmed depth scrim so
    // `popover_poll` never triggers Rune's `STATIC_SCALE_SETTLE` / `pixel_snap` 166 Hz loop.
    let mut bento_grid = col()
        .key("popover-control-center")
        .w_full()
        .h_full()
        .padding(CC_PAD_DIP)
        .gap(CC_GAP_DIP)
        .motion(Spring::NONE)
        .child(bento_row1)
        .child(bento_row2)
        .children(night_light_row)
        .children(display_card)
        .child(sound_card)
        .child(media_card)
        .child(footer_row);
    if sheet_open {
        bento_grid = bento_grid.inert();
    }

    let mut host = el()
        .key("popover-control-center-host")
        .w_full()
        .h_full()
        .instant_entrances()
        .child(bento_grid);

    if sheet_visible
        && let Some(kind) = s.sheet_render_kind
    {
        let p_clamped = sheet_progress.clamp(0.0, 1.0);
        // Layer 1 — Dimmed depth scrim (`rgba(0, 0, 0, 0.40)`). Clicking outside collapses sheet.
        let scrim = el()
            .key("cc-sheet-scrim")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .radius(POPOVER_CORNER_RADIUS_DIP)
            .continuous_corners()
            .fill(Color::BLACK.alpha(CC_FLOATING_SHEET_SCRIM_ALPHA * p_clamped))
            .motion(Spring::NONE)
            .transition(Transition::none())
            .hit()
            .on_background_press_tx(|state: &mut PopoverState, tx: &mut Tx| {
                state.close_cc_floating_sheet(Some(tx));
            });

        // Layer 2 — Independent Liquid Glass Morphing Floating Sheet (`306 DIP`, `r = 22 DIP`).
        let floating_sheet = build_cc_floating_sheet(
            s,
            cc,
            kind,
            sheet_progress,
            dark,
            scale,
            reduce_transparency,
            motion_profile,
        );

        host = host.child(scrim).child(floating_sheet);
    }

    host
}

#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_lines)]
fn build_cc_floating_sheet(
    s: &PopoverState,
    cc: &ControlCenterState,
    kind: ControlCenterSheetKind,
    sheet_progress: f32,
    dark: bool,
    scale: f32,
    reduce_transparency: bool,
    motion_profile: ShellMotionProfile,
) -> El {
    let strings = cc.locale.strings();
    let reduce_motion = motion_profile.reduce_motion;
    let primary = fg_primary(dark);
    let secondary = fg_secondary(dark);
    let muted = fg_muted(dark);
    let hover_bg = popover_hover_fill(dark);
    let sep_color = popover_separator(dark);
    let medallion_blue = cc_medallion_blue();
    let medallion_off = cc_medallion_inactive(dark);
    let caret_blue = accent_blue_for(dark);
    let (_, card_h) = compute_popover_size_dip(&s.content);

    let sheet_w = CC_FLOATING_SHEET_WIDTH_DIP;
    let sheet_h = (card_h - 32.0).clamp(356.0, 434.0);
    let target_x = ((CONTROL_CENTER_WIDTH_DIP - sheet_w) * 0.5).max(4.0);
    let target_y = ((card_h - sheet_h) * 0.5).max(12.0);

    let [_ox, oy, _ow, oh] = s.sheet_origin_rect_dip;
    let origin_cy = oy + oh * 0.5;
    let target_cy = target_y + sheet_h * 0.5;

    let p = sheet_progress;
    let p_clamped = p.clamp(0.0, 1.0);
    let push_up_offset = s.sheet_push_up_dy.min(0.0) * 0.65;
    let max_slide = (target_y - 4.0).clamp(6.0, 18.0);
    let travel_y = (origin_cy - target_cy).clamp(-max_slide, max_slide);
    let (sheet_dy, sheet_opacity) = if reduce_motion {
        (push_up_offset, p_clamped)
    } else {
        let dy = travel_y * (1.0 - p) + push_up_offset;
        let op = (p_clamped / 0.40).clamp(0.0, 1.0);
        (dy, op)
    };

    // Tier-3 Liquid Glass floating sheet fill (`blur = 36px`, dark `0.88..0.90` / light `0.91..0.93`;
    // near-solid matte `>= 0.98` when `reduce_transparency` is active).
    let (sheet_top, sheet_bot) = if reduce_transparency {
        if dark {
            (srgb_rgba(30, 32, 40, 0.98), srgb_rgba(24, 26, 34, 0.99))
        } else {
            (srgb_rgba(248, 249, 253, 0.99), srgb_rgba(240, 242, 248, 0.99))
        }
    } else if dark {
        (srgb_rgba(38, 41, 53, 0.91), srgb_rgba(26, 28, 38, 0.94))
    } else {
        (srgb_rgba(250, 251, 255, 0.93), srgb_rgba(242, 244, 250, 0.95))
    };

    let item_card_bg = if dark {
        Color::WHITE.alpha(if reduce_transparency { 0.10 } else { 0.075 })
    } else {
        srgb_rgba(0, 0, 0, if reduce_transparency { 0.07 } else { 0.045 })
    };
    let emerald = srgb_rgba(48, 209, 88, 1.0);

    // 1. Top centered iOS grabber pill (`36×4 DIP`) + push-up close gesture (`dy <= -14 DIP`).
    let grabber_row = row()
        .key("cc-sheet-grabber-bar")
        .w_full()
        .h(16.0)
        .center()
        .child(
            el().key("cc-sheet-grabber")
                .size(
                    CC_FLOATING_SHEET_GRABBER_W_DIP,
                    CC_FLOATING_SHEET_GRABBER_H_DIP,
                )
                .radius(CC_FLOATING_SHEET_GRABBER_H_DIP * 0.5)
                .fill(if dark {
                    Color::WHITE.alpha(0.32)
                } else {
                    srgb_rgba(0, 0, 0, 0.22)
                }),
        );

    // 2. Network sheets top segmented pill `[ 无线网络 | 有线网络 ]` (neutral elevated active pill, 10% accent discipline).
    let network_switcher: Option<El> = matches!(
        kind,
        ControlCenterSheetKind::Wired | ControlCenterSheetKind::Wifi
    )
    .then(|| {
        let seg_trough = if dark {
            Color::WHITE.alpha(0.09)
        } else {
            srgb_rgba(0, 0, 0, 0.065)
        };
        let seg_active = if dark {
            Color::WHITE.alpha(0.20)
        } else {
            Color::WHITE.alpha(0.95)
        };
        let seg_tab = |tab_key: &'static str,
                       label: &'static str,
                       tab_kind: ControlCenterSheetKind| {
            let active = kind == tab_kind;
            let mut tab = row()
                .key(tab_key)
                .role("button")
                .label(label)
                .grow(1.0)
                .h_full()
                .center()
                .radius(7.5)
                .continuous_corners()
                .fill(if active { seg_active } else { Color::TRANSPARENT })
                .hit()
                .on_press(move |state: &mut PopoverState| {
                    state.switch_cc_network_sheet(tab_kind);
                });
            if active && !dark {
                tab = tab.box_shadow(Shadow::core_animation(
                    0.0,
                    1.0,
                    2.5,
                    Color::BLACK.alpha(0.10),
                ));
            }
            tab.child(
                text(label)
                    .font(TextStyle::new(11.5, if active { 640.0 } else { 520.0 }))
                    .color(if active { primary } else { muted }),
            )
        };
        row()
            .key("cc-net-sheet-switcher")
            .w_full()
            .h(28.0)
            .padding(2.5)
            .gap(2.0)
            .radius(10.0)
            .continuous_corners()
            .fill(seg_trough)
            .border(1.0, Color::WHITE.alpha(if dark { 0.08 } else { 0.14 }))
            .child(seg_tab(
                "cc-net-tab-wifi",
                strings.cc_wireless_network,
                ControlCenterSheetKind::Wifi,
            ))
            .child(seg_tab(
                "cc-net-tab-wired",
                strings.cc_wired_network,
                ControlCenterSheetKind::Wired,
            ))
    });

    // 3. Common Sheet Header (`36×36 DIP` circular master toggle + bold title + live subtitle + status badge).
    let (header_title, header_subtitle, header_active, header_icon, header_dimmed): (
        &'static str,
        String,
        bool,
        &'static Icon,
        bool,
    ) = match kind {
        ControlCenterSheetKind::Wired => {
            let active =
                cc.ethernet_connected || cc.ethernet_adapters.iter().any(|a| a.connected);
            (
                strings.cc_wired_network,
                format_wired_subtitle(cc),
                active,
                &ETHERNET_RJ45_ICON,
                !cc.ethernet_admin_enabled && !active,
            )
        }
        ControlCenterSheetKind::Wifi => {
            let active = cc.wifi_adapter_present && (cc.wifi_connected || cc.wifi_radio_on);
            (
                strings.cc_wireless_network,
                format_wifi_subtitle(cc),
                active,
                wifi_signal_icon_for_bars(
                    cc.wifi_adapter_present,
                    cc.wifi_radio_on,
                    cc.wifi_connected,
                    cc.wifi_signal_bars,
                ),
                !cc.wifi_adapter_present,
            )
        }
        ControlCenterSheetKind::Bluetooth => {
            let active = cc.bluetooth_available && cc.bluetooth_enabled;
            (
                strings.cc_bluetooth,
                format_bluetooth_subtitle(cc),
                active,
                &BLUETOOTH_ICON,
                !cc.bluetooth_available,
            )
        }
        ControlCenterSheetKind::Sound => {
            let vol = cc.volume_percent.min(100);
            let sub = if cc.is_muted {
                strings.cc_muted.to_string()
            } else {
                format!("{vol}%")
            };
            (
                strings.cc_sound,
                sub,
                !cc.is_muted && vol > 0,
                if cc.is_muted || vol == 0 {
                    &SPEAKER_MUTED_ICON
                } else {
                    &SPEAKER_ICON
                },
                false,
            )
        }
    };

    let master_toggle = el()
        .key("cc-sheet-master-toggle")
        .role("button")
        .label(header_title)
        .size(
            CC_FLOATING_SHEET_HEADER_CIRCLE_DIP,
            CC_FLOATING_SHEET_HEADER_CIRCLE_DIP,
        )
        .radius(CC_FLOATING_SHEET_HEADER_CIRCLE_DIP * 0.5)
        .center()
        .fill(if header_active {
            medallion_blue
        } else {
            medallion_off
        })
        .border(1.0, Color::WHITE.alpha(if header_active { 0.22 } else { 0.10 }))
        .opacity(if header_dimmed { 0.52 } else { 1.0 })
        .hit()
        .on_press_tx(move |state: &mut PopoverState, tx: &mut Tx| match kind {
            ControlCenterSheetKind::Wired => state.trigger_wired_circle_toggle(Some(tx)),
            ControlCenterSheetKind::Wifi => state.trigger_wifi_circle_toggle(),
            ControlCenterSheetKind::Bluetooth => state.trigger_bluetooth_circle_toggle(),
            ControlCenterSheetKind::Sound => {
                if let PopoverContent::ControlCenter(inner) = &mut state.content {
                    inner.is_muted = !inner.is_muted;
                }
                if let Some(cb) = &state.callbacks.on_toggle_mute {
                    cb();
                }
            }
        })
        .child(icon(header_icon, 17.0).color(if header_active {
            Color::WHITE.alpha(0.98)
        } else {
            secondary
        }));

    let mut header_row = row()
        .key("cc-sheet-header")
        .w_full()
        .gap(10.0)
        .center_y()
        .child(master_toggle)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(header_title)
                        .font(TextStyle::new(14.5, 660.0))
                        .color(primary)
                        .truncate(),
                )
                .child(
                    text(header_subtitle)
                        .key("cc-sheet-header-subtitle")
                        .font(TextStyle::new(11.0, 480.0))
                        .color(muted)
                        .truncate(),
                ),
        );

    if kind == ControlCenterSheetKind::Wired && cc.ethernet_tun_proxy_active {
        header_row = header_row.child(
            row()
                .key("cc-wired-tun-badge")
                .transition(Transition::none())
                .h(20.0)
                .px(7.0)
                .gap(4.5)
                .center_y()
                .radius(10.0)
                .fill(emerald.alpha(0.16))
                .border(1.0, emerald.alpha(0.32))
                .child(el().size(5.5, 5.5).radius(2.75).fill(emerald))
                .child(
                    text(strings.cc_tun_proxy_active)
                        .font(TextStyle::new(9.8, 600.0))
                        .color(if dark {
                            srgb_rgba(110, 238, 144, 0.96)
                        } else {
                            srgb_rgba(22, 130, 56, 0.98)
                        }),
                ),
        );
    } else if (kind == ControlCenterSheetKind::Wifi && cc.wifi_scanning)
        || (kind == ControlCenterSheetKind::Bluetooth && cc.bluetooth_scanning_nearby)
    {
        header_row = header_row.child(
            text(strings.cc_scanning)
                .key("cc-sheet-scanning-badge")
                .transition(Transition::none())
                .font(TextStyle::new(10.5, 520.0))
                .color(muted),
        );
    }

    // Draggable top chrome (`grabber` + optional network switcher + header): pushing up >= 14 DIP closes sheet.
    let top_drag_zone = col()
        .key("cc-sheet-drag-zone")
        .w_full()
        .gap(8.0)
        .hit()
        .on_drag(|state: &mut PopoverState, d: &mut Drag, tx: &mut Tx| match d.phase {
            Phase::Down => {
                state.sheet_push_up_dy = 0.0;
            }
            Phase::Move => {
                if d.dy < 0.0 {
                    state.sheet_push_up_dy = d.dy.max(-44.0);
                    if d.dy <= -CC_SHEET_PUSH_UP_CLOSE_THRESHOLD_DIP {
                        state.close_cc_floating_sheet(Some(tx));
                    }
                } else {
                    state.sheet_push_up_dy = 0.0;
                }
            }
            Phase::Up => {
                let dy = d.dy;
                state.sheet_push_up_dy = 0.0;
                if !d.cancelled() && dy <= -CC_SHEET_PUSH_UP_CLOSE_THRESHOLD_DIP {
                    state.close_cc_floating_sheet(Some(tx));
                }
            }
        })
        .child(grabber_row)
        .children(network_switcher)
        .child(header_row);

    // 4. Scrollable Content Body (`ScrollFade::feather(18.0)`).
    let content_list = match kind {
        ControlCenterSheetKind::Wired => {
            build_wired_sheet_content(s, cc, dark, item_card_bg, emerald)
        }
        ControlCenterSheetKind::Wifi => {
            build_wifi_sheet_content(s, cc, dark, item_card_bg, hover_bg, medallion_blue, caret_blue)
        }
        ControlCenterSheetKind::Bluetooth => {
            build_bluetooth_sheet_content(cc, dark, item_card_bg, hover_bg, medallion_blue, medallion_off)
        }
        ControlCenterSheetKind::Sound => {
            build_sound_sheet_content(s, cc, dark, item_card_bg, hover_bg, medallion_blue, medallion_off, reduce_transparency, reduce_motion)
        }
    };

    let mut scroll_body = col()
        .key("cc-sheet-scroll-body")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default());
    if s.sheet_anim.settled {
        scroll_body = scroll_body.scroll_fade(ScrollFade::feather(18.0));
    }
    let scroll_body = scroll_body.child(content_list);

    // 5. Bottom Settings Footer Row (ONLY location in Control Center permitted to open `ms-settings:`).
    let footer_label = match kind {
        ControlCenterSheetKind::Wired => strings.cc_open_ethernet_settings,
        ControlCenterSheetKind::Wifi => strings.cc_open_wifi_settings,
        ControlCenterSheetKind::Bluetooth => strings.cc_open_bluetooth_settings,
        ControlCenterSheetKind::Sound => strings.cc_open_sound_settings,
    };
    let settings_footer = col()
        .key("cc-sheet-footer-wrap")
        .w_full()
        .gap(6.0)
        .child(el().w_full().h(1.0).fill(sep_color))
        .child(
            row()
                .key("cc-sheet-settings-footer")
                .role("button")
                .label(footer_label)
                .w_full()
                .h(30.0)
                .px(8.0)
                .center_y()
                .radius(8.0)
                .continuous_corners()
                .hover(hover_bg)
                .hit()
                .on_press(move |state: &mut PopoverState| {
                    let cb = match kind {
                        ControlCenterSheetKind::Wired => &state.callbacks.on_open_ethernet_settings,
                        ControlCenterSheetKind::Wifi => &state.callbacks.on_open_wifi_settings,
                        ControlCenterSheetKind::Bluetooth => {
                            &state.callbacks.on_open_bluetooth_settings
                        }
                        ControlCenterSheetKind::Sound => &state.callbacks.on_open_sound_settings,
                    };
                    if let Some(f) = cb {
                        f();
                    }
                    if let Some(dismiss) = &state.callbacks.on_dismiss {
                        dismiss();
                    }
                })
                .child(
                    text(footer_label)
                        .font(TextStyle::new(12.0, 520.0))
                        .color(secondary)
                        .truncate(),
                )
                .child(spacer())
                .child(icon(&CC_CHEVRON_RIGHT_ICON, 12.0).color(muted)),
        );

    let sheet_inner = col()
        .key("cc-floating-sheet-inner")
        .w_full()
        .h_full()
        .px(12.0)
        .pt(4.0)
        .pb(10.0)
        .gap(8.0)
        .radius(CC_FLOATING_SHEET_RADIUS_DIP)
        .child(top_drag_zone)
        .child(el().w_full().h(1.0).fill(sep_color))
        .child(scroll_body)
        .child(settings_footer);

    let sheet_opacity_clamped = if sheet_opacity >= 0.99 {
        1.0
    } else {
        sheet_opacity
    };
    let sheet_base = col()
        .key("cc-floating-sheet")
        .absolute(target_x, target_y)
        .size(sheet_w, sheet_h)
        .radius(CC_FLOATING_SHEET_RADIUS_DIP)
        .continuous_corners()
        .gradient(sheet_top, sheet_bot)
        .offset(0.0, sheet_dy)
        .offset_motion(Anim::INSTANT)
        .opacity(sheet_opacity_clamped)
        .motion(Spring::NONE)
        .instant_entrances()
        .transition(Transition::none());

    apply_popover_dual_hairline_bezel_with_accessibility(
        apply_floating_elevation_shadow(sheet_base, FloatingElevation::Panel, dark),
        scale,
        dark,
        reduce_transparency,
    )
    .child(sheet_inner)
}

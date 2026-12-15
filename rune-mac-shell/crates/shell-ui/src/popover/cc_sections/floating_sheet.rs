use rune::{
    Anim, Color, Drag, El, Icon, Phase, ScrollFade, ScrollSpec, Shadow, Spring, TextStyle,
    Transition, Tx, col, el, icon, row, spacer, text,
};

use crate::appearance::GlassEffectStyle;
use crate::colors::{
    FloatingElevation, accent_blue_for, apply_floating_elevation_shadow,
    apply_popover_dual_hairline_bezel_with_accessibility, cc_medallion_blue, cc_medallion_inactive,
    fg_muted, fg_primary, fg_secondary, popover_hover_fill, popover_separator,
};
use crate::i18n::I18nStrings;
use crate::motion::ShellMotionProfile;
use crate::tokens::{
    CC_FLOATING_SHEET_GRABBER_H_DIP, CC_FLOATING_SHEET_GRABBER_W_DIP,
    CC_FLOATING_SHEET_HEADER_CIRCLE_DIP, CC_FLOATING_SHEET_RADIUS_DIP,
    CC_FLOATING_SHEET_WIDTH_DIP, CC_SHEET_PUSH_UP_CLOSE_THRESHOLD_DIP, CONTROL_CENTER_WIDTH_DIP,
};

use super::super::control_center_sheets::{
    build_bluetooth_sheet_content, build_sound_sheet_content, build_stage_manager_sheet_content,
    build_visual_effects_sheet_content, build_wifi_sheet_content, build_wired_sheet_content,
};
use super::super::icons::{
    BLUETOOTH_ICON, CC_CHEVRON_RIGHT_ICON, CC_STAGE_MANAGER_ICON, ETHERNET_RJ45_ICON,
    REDUCE_MOTION_ICON, SPEAKER_ICON, SPEAKER_MUTED_ICON, wifi_signal_icon_for_bars,
};
use super::super::layout::compute_popover_size_dip;
use super::super::model::{
    ControlCenterSheetKind, ControlCenterState, PopoverContent, PopoverState,
    format_bluetooth_subtitle, format_wifi_subtitle, format_wired_subtitle,
};
use super::palette;

struct SheetHeaderMeta {
    title: &'static str,
    subtitle: String,
    active: bool,
    glyph: &'static Icon,
    dimmed: bool,
}

fn resolve_sheet_header_meta(
    cc: &ControlCenterState,
    kind: ControlCenterSheetKind,
    strings: &I18nStrings,
) -> SheetHeaderMeta {
    match kind {
        ControlCenterSheetKind::Wired => {
            let active =
                cc.ethernet_connected || cc.ethernet_adapters.iter().any(|a| a.connected);
            SheetHeaderMeta {
                title: strings.cc_wired_network,
                subtitle: format_wired_subtitle(cc),
                active,
                glyph: &ETHERNET_RJ45_ICON,
                dimmed: !cc.ethernet_admin_enabled && !active,
            }
        }
        ControlCenterSheetKind::Wifi => {
            let active = cc.wifi_adapter_present && (cc.wifi_connected || cc.wifi_radio_on);
            SheetHeaderMeta {
                title: strings.cc_wireless_network,
                subtitle: format_wifi_subtitle(cc),
                active,
                glyph: wifi_signal_icon_for_bars(
                    cc.wifi_adapter_present,
                    cc.wifi_radio_on,
                    cc.wifi_connected,
                    cc.wifi_signal_bars,
                ),
                dimmed: !cc.wifi_adapter_present,
            }
        }
        ControlCenterSheetKind::Bluetooth => SheetHeaderMeta {
            title: strings.cc_bluetooth,
            subtitle: format_bluetooth_subtitle(cc),
            active: cc.bluetooth_available && cc.bluetooth_enabled,
            glyph: &BLUETOOTH_ICON,
            dimmed: !cc.bluetooth_available,
        },
        ControlCenterSheetKind::Sound => {
            let vol = cc.volume_percent.min(100);
            let subtitle = if cc.is_muted {
                strings.cc_muted.to_string()
            } else {
                format!("{vol}%")
            };
            SheetHeaderMeta {
                title: strings.cc_sound,
                subtitle,
                active: !cc.is_muted && vol > 0,
                glyph: if cc.is_muted || vol == 0 {
                    &SPEAKER_MUTED_ICON
                } else {
                    &SPEAKER_ICON
                },
                dimmed: false,
            }
        }
        ControlCenterSheetKind::StageManager => {
            let enabled = cc.stage_manager.as_ref().is_some_and(|s| s.enabled);
            SheetHeaderMeta {
                title: strings.cc_stage_manager,
                subtitle: if enabled {
                    strings.cc_on.to_string()
                } else {
                    strings.cc_off.to_string()
                },
                active: enabled,
                glyph: &CC_STAGE_MANAGER_ICON,
                dimmed: false,
            }
        }
        ControlCenterSheetKind::VisualEffects => {
            let glass_label = match cc.glass_effect_style {
                GlassEffectStyle::LiquidGlass => strings.cc_glass_liquid,
                GlassEffectStyle::LightBlur => strings.cc_glass_light_blur,
                GlassEffectStyle::Translucent => strings.cc_glass_translucent,
                GlassEffectStyle::Solid => strings.cc_glass_solid,
            };
            SheetHeaderMeta {
                title: strings.cc_visual_effects_title,
                subtitle: glass_label.to_string(),
                active: !cc.reduce_motion,
                glyph: &REDUCE_MOTION_ICON,
                dimmed: false,
            }
        }
    }
}

fn render_sheet_network_switcher(
    kind: ControlCenterSheetKind,
    dark: bool,
    primary: Color,
    muted: Color,
    strings: &I18nStrings,
) -> Option<El> {
    matches!(
        kind,
        ControlCenterSheetKind::Wired | ControlCenterSheetKind::Wifi
    )
    .then(|| {
        let seg_trough = palette::sheet_seg_trough(dark);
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
    })
}

fn render_sheet_header_row(
    cc: &ControlCenterState,
    kind: ControlCenterSheetKind,
    dark: bool,
    medallion_blue: Color,
    medallion_off: Color,
    emerald: Color,
    strings: &I18nStrings,
) -> El {
    let primary = fg_primary(dark);
    let secondary = fg_secondary(dark);
    let muted = fg_muted(dark);
    let meta = resolve_sheet_header_meta(cc, kind, strings);

    let master_toggle = el()
        .key("cc-sheet-master-toggle")
        .role("button")
        .label(meta.title)
        .size(
            CC_FLOATING_SHEET_HEADER_CIRCLE_DIP,
            CC_FLOATING_SHEET_HEADER_CIRCLE_DIP,
        )
        .radius(CC_FLOATING_SHEET_HEADER_CIRCLE_DIP * 0.5)
        .center()
        .fill(if meta.active {
            medallion_blue
        } else {
            medallion_off
        })
        .border(1.0, Color::WHITE.alpha(if meta.active { 0.22 } else { 0.10 }))
        .opacity(if meta.dimmed { 0.52 } else { 1.0 })
        .hit()
        .on_press(move |state: &mut PopoverState, tx: &mut Tx| match kind {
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
            ControlCenterSheetKind::StageManager => {
                if let PopoverContent::ControlCenter(inner) = &mut state.content
                    && let Some(ref mut sm) = inner.stage_manager
                {
                    sm.enabled = !sm.enabled;
                }
                if let Some(cb) = &state.callbacks.on_toggle_stage_manager {
                    cb();
                }
            }
            ControlCenterSheetKind::VisualEffects => {
                if let PopoverContent::ControlCenter(inner) = &mut state.content {
                    inner.reduce_motion = !inner.reduce_motion;
                    state.reduce_motion = inner.reduce_motion;
                }
                if let Some(cb) = &state.callbacks.on_toggle_reduce_motion {
                    cb();
                }
            }
        })
        .child(icon(meta.glyph, 17.0).color(if meta.active {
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
                    text(meta.title)
                        .font(TextStyle::new(14.5, 660.0))
                        .color(primary)
                        .truncate(),
                )
                .child(
                    text(meta.subtitle)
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
                        .color(palette::tun_badge_text(dark)),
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

    header_row
}

fn render_sheet_settings_footer(
    kind: ControlCenterSheetKind,
    footer_label: &'static str,
    sep_color: Color,
    hover_bg: Color,
    secondary: Color,
    muted: Color,
) -> El {
    col()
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
                        ControlCenterSheetKind::VisualEffects => &state.callbacks.on_open_settings,
                        ControlCenterSheetKind::StageManager => &None,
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
        )
}

fn render_sheet_top_drag_zone(
    cc: &ControlCenterState,
    kind: ControlCenterSheetKind,
    dark: bool,
    medallion_blue: Color,
    medallion_off: Color,
    emerald: Color,
    strings: &I18nStrings,
) -> El {
    let primary = fg_primary(dark);
    let muted = fg_muted(dark);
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
                .fill(palette::sheet_grabber_bg(dark)),
        );

    let network_switcher = render_sheet_network_switcher(kind, dark, primary, muted, strings);
    let header_row = render_sheet_header_row(
        cc,
        kind,
        dark,
        medallion_blue,
        medallion_off,
        emerald,
        strings,
    );

    col()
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
        .child(header_row)
}

#[allow(clippy::too_many_arguments)]
fn render_sheet_scroll_body(
    s: &PopoverState,
    cc: &ControlCenterState,
    kind: ControlCenterSheetKind,
    dark: bool,
    item_card_bg: Color,
    emerald: Color,
    reduce_transparency: bool,
    reduce_motion: bool,
) -> El {
    let hover_bg = popover_hover_fill(dark);
    let medallion_blue = cc_medallion_blue();
    let medallion_off = cc_medallion_inactive(dark);
    let caret_blue = accent_blue_for(dark);
    let content_list = match kind {
        ControlCenterSheetKind::Wired => {
            build_wired_sheet_content(s, cc, dark, item_card_bg, emerald)
        }
        ControlCenterSheetKind::Wifi => build_wifi_sheet_content(
            s,
            cc,
            dark,
            item_card_bg,
            hover_bg,
            medallion_blue,
            caret_blue,
        ),
        ControlCenterSheetKind::Bluetooth => build_bluetooth_sheet_content(
            cc,
            dark,
            item_card_bg,
            hover_bg,
            medallion_blue,
            medallion_off,
        ),
        ControlCenterSheetKind::Sound => build_sound_sheet_content(
            s,
            cc,
            dark,
            item_card_bg,
            hover_bg,
            medallion_blue,
            medallion_off,
            reduce_transparency,
            reduce_motion,
        ),
        ControlCenterSheetKind::StageManager => build_stage_manager_sheet_content(
            cc,
            dark,
            item_card_bg,
            hover_bg,
            medallion_blue,
            reduce_transparency,
        ),
        ControlCenterSheetKind::VisualEffects => build_visual_effects_sheet_content(
            cc,
            dark,
            item_card_bg,
            hover_bg,
            medallion_blue,
            reduce_transparency,
        ),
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
    scroll_body.child(content_list)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_cc_floating_sheet(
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
    let secondary = fg_secondary(dark);
    let muted = fg_muted(dark);
    let hover_bg = popover_hover_fill(dark);
    let sep_color = popover_separator(dark);
    let medallion_blue = cc_medallion_blue();
    let medallion_off = cc_medallion_inactive(dark);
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

    let (sheet_top, sheet_bot) = palette::floating_sheet_gradient(dark, reduce_transparency);
    let item_card_bg = palette::item_card_bg(dark, reduce_transparency);
    let emerald = palette::emerald();

    let top_drag_zone = render_sheet_top_drag_zone(
        cc,
        kind,
        dark,
        medallion_blue,
        medallion_off,
        emerald,
        strings,
    );
    let scroll_body = render_sheet_scroll_body(
        s,
        cc,
        kind,
        dark,
        item_card_bg,
        emerald,
        reduce_transparency,
        reduce_motion,
    );

    let footer_label = match kind {
        ControlCenterSheetKind::Wired => Some(strings.cc_open_ethernet_settings),
        ControlCenterSheetKind::Wifi => Some(strings.cc_open_wifi_settings),
        ControlCenterSheetKind::Bluetooth => Some(strings.cc_open_bluetooth_settings),
        ControlCenterSheetKind::Sound => Some(strings.cc_open_sound_settings),
        ControlCenterSheetKind::VisualEffects => Some(strings.cc_open_settings),
        ControlCenterSheetKind::StageManager => None,
    };
    let settings_footer = footer_label.map(|lbl| {
        render_sheet_settings_footer(kind, lbl, sep_color, hover_bg, secondary, muted)
    });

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
        .children(settings_footer);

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

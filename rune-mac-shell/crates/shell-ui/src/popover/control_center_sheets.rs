use rune::{
    Color, El, Icon, ScrollFade, ScrollSpec, Shadow, TextStyle, Tx, col, el, icon, row, spacer,
    text,
};

use crate::colors::{
    accent_blue_for, cc_medallion_blue, cc_medallion_inactive, fg_muted, fg_primary,
    fg_secondary, popover_hover_fill, popover_separator,
};
use crate::i18n::I18nStrings;
use crate::tokens::CC_FLOATING_SHEET_HEADER_CIRCLE_DIP;

use super::icons::{
    CC_CHEVRON_RIGHT_ICON, ETHERNET_RJ45_ICON, wifi_signal_icon_for_bars,
};
use super::model::{
    ControlCenterSheetKind, NetworkMenuState, NetworkMenuTab, PopoverState,
    format_wifi_subtitle, format_wired_subtitle,
};

#[path = "cc_sheets/bluetooth.rs"]
mod bluetooth;
#[path = "cc_sheets/sound.rs"]
mod sound;
#[path = "cc_sheets/stage_manager.rs"]
mod stage_manager;
#[path = "cc_sheets/visual_effects.rs"]
mod visual_effects;
#[path = "cc_sheets/wifi.rs"]
mod wifi;
#[path = "cc_sheets/wired.rs"]
mod wired;

pub(super) use bluetooth::build_bluetooth_sheet_content;
pub(super) use sound::build_sound_sheet_content;
pub(in crate::popover) use stage_manager::build_stage_manager_sheet_content;
pub(in crate::popover) use visual_effects::build_visual_effects_sheet_content;
pub(super) use wifi::build_wifi_sheet_content;
pub(super) use wired::build_wired_sheet_content;

mod palette {
    use rune::Color;

    use crate::colors::srgb_rgba;

    #[inline]
    pub(super) fn emerald() -> Color {
        srgb_rgba(48, 209, 88, 1.0)
    }

    #[inline]
    pub(super) fn item_card_bg(dark: bool, reduce_transparency: bool) -> Color {
        if dark {
            Color::WHITE.alpha(if reduce_transparency { 0.10 } else { 0.075 })
        } else {
            srgb_rgba(0, 0, 0, if reduce_transparency { 0.07 } else { 0.045 })
        }
    }

    #[inline]
    pub(super) fn seg_trough(dark: bool) -> Color {
        if dark {
            Color::WHITE.alpha(0.09)
        } else {
            srgb_rgba(0, 0, 0, 0.065)
        }
    }

    #[inline]
    pub(super) fn tun_badge_text(dark: bool) -> Color {
        if dark {
            srgb_rgba(110, 238, 144, 0.96)
        } else {
            srgb_rgba(22, 130, 56, 0.98)
        }
    }

    #[inline]
    pub(super) fn wired_perm_banner_fill(dark: bool) -> Color {
        srgb_rgba(255, 189, 46, if dark { 0.16 } else { 0.14 })
    }

    #[inline]
    pub(super) fn wired_perm_banner_border() -> Color {
        srgb_rgba(255, 189, 46, 0.30)
    }

    #[inline]
    pub(super) fn wired_perm_banner_text(dark: bool) -> Color {
        if dark {
            srgb_rgba(255, 224, 140, 0.96)
        } else {
            srgb_rgba(148, 92, 0, 0.96)
        }
    }

    #[inline]
    pub(super) fn wired_speed_text(dark: bool) -> Color {
        if dark {
            srgb_rgba(116, 240, 148, 0.98)
        } else {
            srgb_rgba(20, 132, 54, 0.98)
        }
    }

    #[inline]
    pub(super) fn wired_copy_idle_bg(dark: bool) -> Color {
        if dark {
            Color::WHITE.alpha(0.11)
        } else {
            srgb_rgba(0, 0, 0, 0.07)
        }
    }

    #[inline]
    pub(super) fn wired_copied_text(dark: bool) -> Color {
        if dark {
            srgb_rgba(120, 242, 152, 0.98)
        } else {
            srgb_rgba(20, 132, 54, 0.98)
        }
    }

    #[inline]
    pub(super) fn wired_mode_badge_bg(dark: bool) -> Color {
        if dark {
            Color::WHITE.alpha(0.09)
        } else {
            srgb_rgba(0, 0, 0, 0.06)
        }
    }

    #[inline]
    pub(super) fn wifi_row_circle_bg(dark: bool) -> Color {
        if dark {
            Color::WHITE.alpha(0.11)
        } else {
            srgb_rgba(0, 0, 0, 0.07)
        }
    }

    #[inline]
    pub(super) fn wifi_phy_tag_bg(dark: bool) -> Color {
        if dark {
            Color::WHITE.alpha(0.10)
        } else {
            srgb_rgba(0, 0, 0, 0.065)
        }
    }

    #[inline]
    pub(super) fn wifi_disconnect_bg(dark: bool) -> Color {
        if dark {
            Color::WHITE.alpha(0.13)
        } else {
            srgb_rgba(0, 0, 0, 0.08)
        }
    }

    #[inline]
    pub(super) fn pw_input_box_fill(dark: bool) -> Color {
        if dark {
            srgb_rgba(16, 18, 24, 0.88)
        } else {
            srgb_rgba(255, 255, 255, 0.96)
        }
    }

    #[inline]
    pub(super) fn pw_cancel_bg(dark: bool) -> Color {
        if dark {
            Color::WHITE.alpha(0.12)
        } else {
            srgb_rgba(0, 0, 0, 0.08)
        }
    }

    #[inline]
    pub(super) fn pw_drawer_bg(dark: bool) -> Color {
        if dark {
            Color::WHITE.alpha(0.065)
        } else {
            srgb_rgba(0, 0, 0, 0.04)
        }
    }

    #[inline]
    pub(super) fn bt_pair_btn_bg(dark: bool) -> Color {
        if dark {
            Color::WHITE.alpha(0.12)
        } else {
            srgb_rgba(0, 0, 0, 0.07)
        }
    }
}

fn render_network_menu_switcher(
    kind: ControlCenterSheetKind,
    dark: bool,
    primary: Color,
    muted: Color,
    strings: &I18nStrings,
) -> El {
    let seg_trough = palette::seg_trough(dark);
    let seg_active = if dark {
        Color::WHITE.alpha(0.20)
    } else {
        Color::WHITE.alpha(0.95)
    };
    let seg_tab = |tab_key: &'static str, label: &'static str, tab_kind: ControlCenterSheetKind| {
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
            .fill(if active {
                seg_active
            } else {
                Color::TRANSPARENT
            })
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
}

fn render_network_menu_header(
    net: &NetworkMenuState,
    kind: ControlCenterSheetKind,
    dark: bool,
    medallion_blue: Color,
    medallion_off: Color,
    emerald: Color,
    strings: &I18nStrings,
) -> El {
    let cc = &net.cc;
    let primary = fg_primary(dark);
    let secondary = fg_secondary(dark);
    let muted = fg_muted(dark);

    let (header_title, header_subtitle, header_active, header_icon, header_dimmed): (
        &'static str,
        String,
        bool,
        &'static Icon,
        bool,
    ) = match net.active_tab {
        NetworkMenuTab::Wired => {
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
        NetworkMenuTab::Wifi => {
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
        .on_press(move |state: &mut PopoverState, tx: &mut Tx| match kind {
            ControlCenterSheetKind::Wired => state.trigger_wired_circle_toggle(Some(tx)),
            ControlCenterSheetKind::Wifi => state.trigger_wifi_circle_toggle(),
            _ => {}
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

    if net.active_tab == NetworkMenuTab::Wired && cc.ethernet_tun_proxy_active {
        header_row = header_row.child(
            row()
                .key("cc-wired-tun-badge")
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
    } else if net.active_tab == NetworkMenuTab::Wifi && cc.wifi_scanning {
        header_row = header_row.child(
            text(strings.cc_scanning)
                .key("cc-sheet-scanning-badge")
                .font(TextStyle::new(10.5, 520.0))
                .color(muted),
        );
    }

    header_row
}

fn render_network_menu_footer(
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
                        _ => &None,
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

/// Standalone MenuBar Network Switcher popover body (`306 × 418 DIP`) anchored directly beneath
/// the top MenuBar network status icon. Reuses the exact Wi-Fi / Wired content builders and
/// interactions from the Control Center network floating sheets without any duplication.
pub(super) fn network_menu_body(
    s: &PopoverState,
    net: &NetworkMenuState,
    dark: bool,
    reduce_transparency: bool,
) -> El {
    let cc = &net.cc;
    let kind = match net.active_tab {
        NetworkMenuTab::Wifi => ControlCenterSheetKind::Wifi,
        NetworkMenuTab::Wired => ControlCenterSheetKind::Wired,
    };
    let strings = cc.locale.strings();
    let primary = fg_primary(dark);
    let secondary = fg_secondary(dark);
    let muted = fg_muted(dark);
    let hover_bg = popover_hover_fill(dark);
    let sep_color = popover_separator(dark);
    let medallion_blue = cc_medallion_blue();
    let medallion_off = cc_medallion_inactive(dark);
    let caret_blue = accent_blue_for(dark);
    let emerald = palette::emerald();
    let item_card_bg = palette::item_card_bg(dark, reduce_transparency);

    let network_switcher = render_network_menu_switcher(kind, dark, primary, muted, strings);
    let header_row = render_network_menu_header(
        net,
        kind,
        dark,
        medallion_blue,
        medallion_off,
        emerald,
        strings,
    );

    let content_list = match net.active_tab {
        NetworkMenuTab::Wired => build_wired_sheet_content(s, cc, dark, item_card_bg, emerald),
        NetworkMenuTab::Wifi => {
            build_wifi_sheet_content(s, cc, dark, item_card_bg, hover_bg, medallion_blue, caret_blue)
        }
    };
    let scroll_body = col()
        .key("cc-sheet-scroll-body")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .scroll_fade(ScrollFade::feather(18.0))
        .child(content_list);

    let footer_label = match net.active_tab {
        NetworkMenuTab::Wired => strings.cc_open_ethernet_settings,
        NetworkMenuTab::Wifi => strings.cc_open_wifi_settings,
    };
    let settings_footer =
        render_network_menu_footer(kind, footer_label, sep_color, hover_bg, secondary, muted);

    col()
        .key("popover-network-menu")
        .w_full()
        .h_full()
        .px(12.0)
        .py(11.0)
        .gap(8.0)
        .child(network_switcher)
        .child(header_row)
        .child(el().w_full().h(1.0).fill(sep_color))
        .child(scroll_body)
        .child(settings_footer)
}

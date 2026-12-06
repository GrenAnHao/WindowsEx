use std::time::Duration;

use rune::{
    Color, Drag, El, Icon, Key, KeyEvent, Phase, ScrollFade, ScrollSpec, Shadow, Spring, TextStyle,
    Tx, col, el, icon, row, spacer, text, text_input,
};

use crate::colors::{
    accent_blue_for, cc_medallion_blue, cc_medallion_inactive, cc_slider_trough, destructive_red,
    destructive_red_for, fg_muted, fg_primary, fg_secondary, popover_hover_fill, popover_separator,
    srgb_rgba,
};
use crate::tokens::{CC_FLOATING_SHEET_HEADER_CIRCLE_DIP, CC_FLOATING_SHEET_WIDTH_DIP};

use super::control_center::build_cc_slider_thumb;
use super::icons::{
    BLUETOOTH_ICON, BT_AUDIO_ICON, BT_DEVICE_ICON, CC_CHECKMARK_ICON, CC_CHEVRON_RIGHT_ICON,
    COPY_ICON, ETHERNET_RJ45_ICON, EYE_CLOSED_ICON, EYE_OPEN_ICON, SPEAKER_ICON, WIFI_BARS_3_ICON,
    WIFI_LOCK_ICON, WIFI_OFF_SLASH_ICON, wifi_signal_icon_for_bars,
};
use super::model::{
    CC_SLIDER_THUMB_REST_W_DIP, ControlCenterSheetKind, ControlCenterSliderKind,
    ControlCenterState, NetworkMenuState, NetworkMenuTab, PopoverContent, PopoverState,
    WifiNetworkViewItem, format_wifi_subtitle, format_wired_subtitle,
};

/// Standalone MenuBar Network Switcher popover body (`306 × 418 DIP`) anchored directly beneath
/// the top MenuBar network status icon. Reuses the exact Wi-Fi / Wired content builders and
/// interactions from the Control Center network floating sheets without any duplication.
#[allow(clippy::too_many_lines)]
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
    let emerald = srgb_rgba(48, 209, 88, 1.0);
    let item_card_bg = if dark {
        Color::WHITE.alpha(if reduce_transparency { 0.10 } else { 0.075 })
    } else {
        srgb_rgba(0, 0, 0, if reduce_transparency { 0.07 } else { 0.045 })
    };

    // 1. Top segmented switcher `[ 无线网络 | 有线网络 ]` (neutral elevated active pill, 10% accent discipline).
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
    let network_switcher = row()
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
        ));

    // 2. Header (`36×36 DIP` circular master toggle + bold title + live subtitle + status badge).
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
        .on_press_tx(move |state: &mut PopoverState, tx: &mut Tx| match kind {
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
                        .color(if dark {
                            srgb_rgba(110, 238, 144, 0.96)
                        } else {
                            srgb_rgba(22, 130, 56, 0.98)
                        }),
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

    // 3. Scrollable Content Body (`ScrollFade::feather(18.0)`).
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

    // 4. Bottom Settings Footer Row (ONLY location permitted to open `ms-settings:`).
    let footer_label = match net.active_tab {
        NetworkMenuTab::Wired => strings.cc_open_ethernet_settings,
        NetworkMenuTab::Wifi => strings.cc_open_wifi_settings,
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
        );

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

#[allow(clippy::too_many_lines)]
pub(super) fn build_wired_sheet_content(
    s: &PopoverState,
    cc: &ControlCenterState,
    dark: bool,
    item_card_bg: Color,
    emerald: Color,
) -> El {
    let strings = cc.locale.strings();
    let primary = fg_primary(dark);
    let secondary = fg_secondary(dark);
    let muted = fg_muted(dark);
    let hover_bg = popover_hover_fill(dark);

    let mut list = col().key("cc-wired-list").w_full().gap(8.0).py(2.0);

    if let Some(hint) = cc
        .wired_permission_hint
        .as_deref()
        .filter(|h| !h.trim().is_empty())
    {
        list = list.child(
            row()
                .key("cc-wired-permission-banner")
                .w_full()
                .px(10.0)
                .py(7.0)
                .radius(10.0)
                .continuous_corners()
                .fill(srgb_rgba(255, 189, 46, if dark { 0.16 } else { 0.14 }))
                .border(1.0, srgb_rgba(255, 189, 46, 0.30))
                .child(
                    text(hint)
                        .font(TextStyle::new(11.0, 500.0))
                        .color(if dark {
                            srgb_rgba(255, 224, 140, 0.96)
                        } else {
                            srgb_rgba(148, 92, 0, 0.96)
                        }),
                ),
        );
    }

    if cc.ethernet_adapters.is_empty() {
        return list.child(
            col()
                .key("cc-wired-empty")
                .w_full()
                .py(36.0)
                .gap(8.0)
                .center()
                .child(icon(&ETHERNET_RJ45_ICON, 28.0).color(muted.alpha(0.65)))
                .child(
                    text(strings.cc_no_wired_adapter)
                        .font(TextStyle::new(12.0, 520.0))
                        .color(muted),
                ),
        );
    }

    for (idx, adapter) in cc.ethernet_adapters.iter().enumerate() {
        let speed_text = if adapter.connected {
            if !adapter.speed_detail.is_empty() {
                adapter.speed_detail.as_str()
            } else {
                strings.cc_connected
            }
        } else if !adapter.admin_enabled {
            strings.cc_disabled
        } else {
            strings.cc_unplugged
        };

        let mut card = col()
            .key(format!("cc-wired-adapter-card-{idx}"))
            .w_full()
            .px(10.0)
            .py(9.0)
            .gap(6.0)
            .radius(12.0)
            .continuous_corners()
            .fill(item_card_bg)
            .border(1.0, Color::WHITE.alpha(if dark { 0.08 } else { 0.12 }))
            .child(
                row()
                    .w_full()
                    .gap(7.0)
                    .center_y()
                    .child(
                        el().size(7.0, 7.0)
                            .radius(3.5)
                            .fill(if adapter.connected { emerald } else { muted.alpha(0.45) }),
                    )
                    .child(
                        text(adapter.name.as_str())
                            .grow(1.0)
                            .min_w(0.0)
                            .truncate()
                            .font(TextStyle::new(12.2, 640.0))
                            .color(primary),
                    )
                    .child(
                        el().h(19.0)
                            .px(6.5)
                            .center()
                            .radius(6.5)
                            .fill(if adapter.connected {
                                emerald.alpha(0.16)
                            } else {
                                Color::WHITE.alpha(if dark { 0.08 } else { 0.06 })
                            })
                            .child(
                                text(speed_text)
                                    .font(TextStyle::new(10.2, 600.0).features("'tnum' 1"))
                                    .color(if adapter.connected {
                                        if dark {
                                            srgb_rgba(116, 240, 148, 0.98)
                                        } else {
                                            srgb_rgba(20, 132, 54, 0.98)
                                        }
                                    } else {
                                        muted
                                    }),
                            ),
                    ),
            );

        // IPv4 row with `[ 复制 IP ]` quick pill flashing `"已复制"`.
        if let Some(ref ipv4) = adapter.ipv4_address {
            let ip_clone = ipv4.clone();
            let is_copied = s
                .cc_copied_ip_flash
                .as_ref()
                .is_some_and(|(copied_ip, _)| copied_ip == ipv4);
            let copy_btn = row()
                .key(format!("cc-wired-copy-ip-{idx}"))
                .role("button")
                .label(if is_copied {
                    strings.cc_copied
                } else {
                    strings.cc_copy_ip
                })
                .h(20.0)
                .px(6.5)
                .gap(4.0)
                .center_y()
                .radius(6.5)
                .fill(if is_copied {
                    emerald.alpha(0.20)
                } else if dark {
                    Color::WHITE.alpha(0.11)
                } else {
                    srgb_rgba(0, 0, 0, 0.07)
                })
                .hover(if is_copied { emerald.alpha(0.24) } else { hover_bg })
                .hit()
                .on_press_tx(move |state: &mut PopoverState, tx: &mut Tx| {
                    if let Some(cb) = &state.callbacks.on_copy_ip {
                        cb(&ip_clone);
                    }
                    let expiry = state.clock_now + 1.4;
                    state.cc_copied_ip_flash = Some((ip_clone.clone(), expiry));
                    tx.wake_after(Duration::from_millis(1400));
                })
                .child(
                    icon(
                        if is_copied {
                            &CC_CHECKMARK_ICON
                        } else {
                            &COPY_ICON
                        },
                        10.5,
                    )
                    .color(if is_copied { emerald } else { secondary }),
                )
                .child(
                    text(if is_copied {
                        strings.cc_copied
                    } else {
                        strings.cc_copy_ip
                    })
                    .font(TextStyle::new(10.0, 580.0))
                    .color(if is_copied {
                        if dark {
                            srgb_rgba(120, 242, 152, 0.98)
                        } else {
                            srgb_rgba(20, 132, 54, 0.98)
                        }
                    } else {
                        primary
                    }),
                );

            card = card.child(
                row()
                    .w_full()
                    .gap(6.0)
                    .center_y()
                    .child(
                        text(strings.cc_ipv4)
                            .font(TextStyle::new(10.8, 500.0))
                            .color(muted),
                    )
                    .child(spacer())
                    .child(
                        text(ipv4.as_str())
                            .font(TextStyle::new(11.2, 580.0).features("'tnum' 1"))
                            .color(primary),
                    )
                    .child(copy_btn),
            );
        }

        if let Some(ref gw) = adapter.gateway_ipv4 {
            card = card.child(
                row()
                    .w_full()
                    .center_y()
                    .child(
                        text(strings.cc_gateway)
                            .font(TextStyle::new(10.8, 500.0))
                            .color(muted),
                    )
                    .child(spacer())
                    .child(
                        text(gw.as_str())
                            .font(TextStyle::new(11.0, 520.0).features("'tnum' 1"))
                            .color(secondary),
                    ),
            );
        }

        if !adapter.dns_servers.is_empty() {
            let dns_joined = adapter
                .dns_servers
                .iter()
                .take(2)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            card = card.child(
                row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(
                        text(strings.cc_dns)
                            .font(TextStyle::new(10.8, 500.0))
                            .color(muted),
                    )
                    .child(spacer())
                    .child(
                        text(dns_joined)
                            .truncate()
                            .font(TextStyle::new(10.8, 500.0).features("'tnum' 1"))
                            .color(secondary),
                    ),
            );
        }

        // Bottom line: Friendly name + DHCP/Static badge
        let mode_label = if adapter.dhcp_enabled {
            strings.cc_dhcp
        } else {
            strings.cc_static_ip
        };
        card = card.child(
            row()
                .w_full()
                .center_y()
                .child(
                    text(adapter.friendly_name.as_str())
                        .font(TextStyle::new(10.2, 480.0))
                        .color(muted)
                        .truncate(),
                )
                .child(spacer())
                .child(
                    el().h(17.0)
                        .px(6.0)
                        .center()
                        .radius(5.0)
                        .fill(if dark {
                            Color::WHITE.alpha(0.09)
                        } else {
                            srgb_rgba(0, 0, 0, 0.06)
                        })
                        .child(
                            text(mode_label)
                                .font(TextStyle::new(9.8, 580.0))
                                .color(secondary),
                        ),
                ),
        );

        list = list.child(card);
    }

    list
}

#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_lines)]
pub(super) fn build_wifi_sheet_content(
    s: &PopoverState,
    cc: &ControlCenterState,
    dark: bool,
    item_card_bg: Color,
    hover_bg: Color,
    medallion_blue: Color,
    caret_blue: Color,
) -> El {
    let strings = cc.locale.strings();
    let primary = fg_primary(dark);
    let secondary = fg_secondary(dark);
    let muted = fg_muted(dark);

    if !cc.wifi_adapter_present {
        return col()
            .key("cc-wifi-no-adapter")
            .w_full()
            .py(46.0)
            .gap(10.0)
            .center()
            .child(icon(&WIFI_OFF_SLASH_ICON, 30.0).color(muted.alpha(0.70)))
            .child(
                text(strings.cc_no_wifi_adapter_detail)
                    .font(TextStyle::new(12.2, 540.0))
                    .color(muted),
            );
    }

    if !cc.wifi_radio_on {
        return col()
            .key("cc-wifi-off-state")
            .w_full()
            .py(46.0)
            .gap(10.0)
            .center()
            .child(icon(&WIFI_OFF_SLASH_ICON, 30.0).color(muted.alpha(0.70)))
            .child(
                text(strings.cc_wifi_off_hint)
                    .font(TextStyle::new(12.0, 520.0))
                    .color(muted),
            );
    }

    let mut list = col().key("cc-wifi-list").w_full().gap(6.0).py(2.0);

    if let Some(err) = s
        .wifi_password_error
        .as_deref()
        .or(cc.wifi_status_error.as_deref())
        .filter(|e| !e.trim().is_empty())
    {
        list = list.child(
            row()
                .key("cc-wifi-error-banner")
                .w_full()
                .px(10.0)
                .py(7.0)
                .radius(10.0)
                .continuous_corners()
                .fill(destructive_red().alpha(0.16))
                .border(1.0, destructive_red().alpha(0.32))
                .child(
                    text(err)
                        .font(TextStyle::new(11.0, 540.0))
                        .color(destructive_red_for(dark)),
                ),
        );
    }

    let known: Vec<&WifiNetworkViewItem> = cc
        .wifi_networks
        .iter()
        .filter(|n| n.connected || n.has_profile)
        .collect();
    let others: Vec<&WifiNetworkViewItem> = cc
        .wifi_networks
        .iter()
        .filter(|n| !n.connected && !n.has_profile)
        .collect();

    if known.is_empty() && others.is_empty() {
        return list.child(
            col()
                .key("cc-wifi-empty")
                .w_full()
                .py(38.0)
                .gap(8.0)
                .center()
                .child(icon(&WIFI_BARS_3_ICON, 26.0).color(muted.alpha(0.6)))
                .child(
                    text(if cc.wifi_scanning {
                        strings.cc_scanning
                    } else {
                        strings.cc_no_wifi_networks
                    })
                    .font(TextStyle::new(12.0, 520.0))
                    .color(muted),
                ),
        );
    }

    let render_wifi_row = |idx: usize, prefix: &'static str, net: &WifiNetworkViewItem| -> El {
        let is_connecting = cc
            .wifi_connecting_ssid
            .as_deref()
            .is_some_and(|c| c == net.ssid);
        let is_pw_target = s
            .wifi_password_target_ssid
            .as_deref()
            .is_some_and(|t| t == net.ssid);
        let sig_icon = wifi_signal_icon_for_bars(true, true, true, Some(net.signal_bars));

        let ssid_click = net.ssid.clone();
        let sec_click = net.security_tag.clone();
        let cipher_click = net.cipher_tag.clone();
        let guid_click = net.interface_guid_u128;
        let is_connected = net.connected;
        let has_profile = net.has_profile;
        let is_secured = net.secured;

        let mut row_el = row()
            .key(format!("cc-wifi-{prefix}-{idx}"))
            .role("button")
            .label(net.ssid.clone())
            .w_full()
            .h(38.0)
            .px(8.0)
            .gap(8.0)
            .center_y()
            .radius(10.0)
            .continuous_corners()
            .fill(if is_connected || is_pw_target {
                item_card_bg
            } else {
                Color::TRANSPARENT
            })
            .hover(hover_bg)
            .hit()
            .on_press_tx(move |state: &mut PopoverState, tx: &mut Tx| {
                if is_connected {
                    return;
                }
                if has_profile || !is_secured {
                    state.close_wifi_password(true);
                    if let Some(inner) = state.control_center_mut() {
                        inner.wifi_connecting_ssid = Some(ssid_click.clone());
                        inner.wifi_status_error = None;
                    }
                    if has_profile {
                        if let Some(cb) = &state.callbacks.on_wifi_connect_saved {
                            cb(&ssid_click, guid_click);
                        }
                    } else if let Some(cb) = &state.callbacks.on_wifi_connect_password {
                        cb(&ssid_click, &[], &sec_click, &cipher_click, guid_click);
                    }
                } else {
                    state.open_wifi_password_for(
                        ssid_click.clone(),
                        sec_click.clone(),
                        cipher_click.clone(),
                        guid_click,
                        Some(tx),
                    );
                }
            })
            .child(
                el().size(24.0, 24.0)
                    .center()
                    .radius(12.0)
                    .fill(if is_connected {
                        medallion_blue
                    } else if dark {
                        Color::WHITE.alpha(0.11)
                    } else {
                        srgb_rgba(0, 0, 0, 0.07)
                    })
                    .child(icon(sig_icon, 13.0).color(if is_connected {
                        Color::WHITE
                    } else {
                        secondary
                    })),
            )
            .child(
                text(net.ssid.as_str())
                    .grow(1.0)
                    .min_w(0.0)
                    .truncate()
                    .font(TextStyle::new(12.2, if is_connected { 640.0 } else { 520.0 }))
                    .color(primary),
            );

        if !net.phy_generation.is_empty() {
            row_el = row_el.child(
                el().h(16.0)
                    .px(5.0)
                    .center()
                    .radius(5.0)
                    .fill(if dark {
                        Color::WHITE.alpha(0.10)
                    } else {
                        srgb_rgba(0, 0, 0, 0.065)
                    })
                    .child(
                        text(net.phy_generation.as_str())
                            .font(TextStyle::new(9.2, 580.0))
                            .color(muted),
                    ),
            );
        }

        if net.secured {
            row_el = row_el.child(icon(&WIFI_LOCK_ICON, 11.5).color(muted.alpha(0.85)));
        }

        if is_connected {
            row_el = row_el.child(
                row()
                    .key(format!("cc-wifi-disconnect-{idx}"))
                    .role("button")
                    .label(strings.cc_disconnect)
                    .h(22.0)
                    .px(8.0)
                    .center()
                    .radius(7.0)
                    .fill(if dark {
                        Color::WHITE.alpha(0.13)
                    } else {
                        srgb_rgba(0, 0, 0, 0.08)
                    })
                    .hover(hover_bg)
                    .hit()
                    .on_press(|state: &mut PopoverState| {
                        if let Some(inner) = state.control_center_mut() {
                            inner.wifi_connected = false;
                            inner.wifi_ssid = None;
                            for item in &mut inner.wifi_networks {
                                item.connected = false;
                            }
                        }
                        if let Some(cb) = &state.callbacks.on_wifi_disconnect {
                            cb();
                        }
                    })
                    .child(
                        text(strings.cc_disconnect)
                            .font(TextStyle::new(10.5, 580.0))
                            .color(primary),
                    ),
            );
        } else if is_connecting {
            row_el = row_el.child(
                text(strings.cc_connecting)
                    .font(TextStyle::new(10.5, 520.0))
                    .color(muted),
            );
        }

        if !is_pw_target {
            return row_el;
        }

        // Inline password drawer directly beneath the selected secured SSID.
        let pw_field = text_input(&s.wifi_password_edit, TextStyle::new(12.2, 480.0))
            .key("cc-wifi-password-input")
            .label(strings.cc_password_placeholder)
            .single_line()
            .secure()
            .revealed(s.wifi_password_revealed)
            .grow(1.0)
            .min_w(0.0)
            .color(primary)
            .caret(caret_blue, caret_blue.alpha(0.32))
            .placeholder(strings.cc_password_placeholder, muted)
            .on_edit(|state: &mut PopoverState| &mut state.wifi_password_edit)
            .on_input_key(|state: &mut PopoverState, ev: &KeyEvent, _tx: &mut Tx| {
                if ev.key == Key::Enter {
                    state.submit_wifi_password();
                    return true;
                }
                if ev.key == Key::Escape {
                    state.close_wifi_password(true);
                    return true;
                }
                false
            });

        let reveal_btn = el()
            .key("cc-wifi-password-reveal")
            .role("button")
            .size(22.0, 22.0)
            .center()
            .radius(6.0)
            .hover(hover_bg)
            .hit()
            .on_press(|state: &mut PopoverState| {
                state.wifi_password_revealed = !state.wifi_password_revealed;
            })
            .child(
                icon(
                    if s.wifi_password_revealed {
                        &EYE_OPEN_ICON
                    } else {
                        &EYE_CLOSED_ICON
                    },
                    13.0,
                )
                .color(muted),
            );

        let pw_input_box = row()
            .key("cc-wifi-password-box")
            .w_full()
            .h(30.0)
            .px(8.0)
            .gap(6.0)
            .center_y()
            .radius(8.0)
            .continuous_corners()
            .fill(if dark {
                srgb_rgba(16, 18, 24, 0.88)
            } else {
                srgb_rgba(255, 255, 255, 0.96)
            })
            .border(1.5, medallion_blue.alpha(0.88))
            .child(pw_field)
            .child(reveal_btn);

        // Strict HIG button order: `[ Cancel ]` on the LEFT, `[ Join ]` primary CTA (`#007AFF`) on the RIGHT.
        let cancel_btn = row()
            .key("cc-wifi-password-cancel")
            .role("button")
            .label(strings.cc_cancel)
            .h(26.0)
            .px(12.0)
            .center()
            .radius(7.5)
            .continuous_corners()
            .fill(if dark {
                Color::WHITE.alpha(0.12)
            } else {
                srgb_rgba(0, 0, 0, 0.08)
            })
            .hover(hover_bg)
            .hit()
            .on_press(|state: &mut PopoverState| {
                state.close_wifi_password(true);
            })
            .child(
                text(strings.cc_cancel)
                    .font(TextStyle::new(11.5, 560.0))
                    .color(primary),
            );

        let join_btn = row()
            .key("cc-wifi-password-join")
            .role("button")
            .label(strings.cc_join)
            .h(26.0)
            .px(14.0)
            .center()
            .radius(7.5)
            .continuous_corners()
            .fill(medallion_blue)
            .hover(medallion_blue.mix(Color::WHITE, 0.14))
            .hit()
            .on_press(|state: &mut PopoverState| {
                state.submit_wifi_password();
            })
            .child(
                text(strings.cc_join)
                    .font(TextStyle::new(11.5, 640.0))
                    .color(Color::WHITE),
            );

        let drawer = col()
            .key("cc-wifi-password-drawer")
            .w_full()
            .px(8.0)
            .py(8.0)
            .gap(8.0)
            .radius(10.0)
            .continuous_corners()
            .fill(if dark {
                Color::WHITE.alpha(0.065)
            } else {
                srgb_rgba(0, 0, 0, 0.04)
            })
            .border(1.0, Color::WHITE.alpha(if dark { 0.10 } else { 0.12 }))
            .child(pw_input_box)
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .child(spacer())
                    .child(cancel_btn)
                    .child(join_btn),
            );

        col().w_full().gap(4.0).child(row_el).child(drawer)
    };

    if !known.is_empty() {
        list = list.child(
            row().w_full().px(4.0).pt(2.0).child(
                text(strings.cc_known_networks)
                    .font(TextStyle::new(10.5, 620.0))
                    .color(muted),
            ),
        );
        for (idx, net) in known.iter().enumerate() {
            list = list.child(render_wifi_row(idx, "known", net));
        }
    }

    if !others.is_empty() {
        list = list.child(
            row().w_full().px(4.0).pt(4.0).child(
                text(strings.cc_other_networks)
                    .font(TextStyle::new(10.5, 620.0))
                    .color(muted),
            ),
        );
        for (idx, net) in others.iter().enumerate() {
            list = list.child(render_wifi_row(idx, "other", net));
        }
    }

    list
}

#[allow(clippy::too_many_lines)]
pub(super) fn build_bluetooth_sheet_content(
    cc: &ControlCenterState,
    dark: bool,
    item_card_bg: Color,
    hover_bg: Color,
    medallion_blue: Color,
    medallion_off: Color,
) -> El {
    let strings = cc.locale.strings();
    let primary = fg_primary(dark);
    let secondary = fg_secondary(dark);
    let muted = fg_muted(dark);

    if !cc.bluetooth_available {
        return col()
            .key("cc-bt-unavailable")
            .w_full()
            .py(46.0)
            .gap(10.0)
            .center()
            .child(icon(&BLUETOOTH_ICON, 28.0).color(muted.alpha(0.6)))
            .child(
                text(strings.cc_bluetooth_unavailable)
                    .font(TextStyle::new(12.2, 540.0))
                    .color(muted),
            );
    }

    if !cc.bluetooth_enabled {
        return col()
            .key("cc-bt-off-state")
            .w_full()
            .py(46.0)
            .gap(10.0)
            .center()
            .child(icon(&BLUETOOTH_ICON, 28.0).color(muted.alpha(0.6)))
            .child(
                text(strings.cc_bt_off_hint)
                    .font(TextStyle::new(12.0, 520.0))
                    .color(muted),
            );
    }

    let mut list = col().key("cc-bt-list").w_full().gap(6.0).py(2.0);

    if let Some(hint) = cc
        .bluetooth_status_hint
        .as_deref()
        .filter(|h| !h.trim().is_empty())
    {
        list = list.child(
            row()
                .key("cc-bt-status-hint")
                .w_full()
                .px(10.0)
                .py(6.0)
                .radius(9.0)
                .fill(item_card_bg)
                .child(
                    text(hint)
                        .font(TextStyle::new(10.8, 500.0))
                        .color(secondary),
                ),
        );
    }

    // Section 1: My Devices (paired, ContainerId-deduplicated).
    list = list.child(
        row().w_full().px(4.0).pt(2.0).child(
            text(strings.cc_my_devices)
                .font(TextStyle::new(10.5, 620.0))
                .color(muted),
        ),
    );
    if cc.bluetooth_paired_devices.is_empty() {
        list = list.child(
            row()
                .key("cc-bt-my-empty")
                .w_full()
                .h(32.0)
                .px(8.0)
                .center_y()
                .child(
                    text(strings.cc_bt_no_paired)
                        .font(TextStyle::new(11.5, 480.0))
                        .color(muted),
                ),
        );
    } else {
        for (idx, dev) in cc.bluetooth_paired_devices.iter().enumerate() {
            let dev_id = dev.id.clone();
            let container_id = dev.container_id.clone();
            let is_connected = dev.is_connected;
            let glyph = if dev.is_audio {
                &BT_AUDIO_ICON
            } else {
                &BT_DEVICE_ICON
            };
            let status_text = if dev.is_connecting {
                strings.cc_connecting.to_string()
            } else if dev.is_connected {
                match dev.battery_percent {
                    Some(pct) => format!("{} · {pct}%", strings.cc_connected),
                    None => strings.cc_connected.to_string(),
                }
            } else {
                strings.cc_bt_not_connected.to_string()
            };

            let dev_row = row()
                .key(format!("cc-bt-paired-{idx}"))
                .role("button")
                .label(dev.name.clone())
                .w_full()
                .h(42.0)
                .px(8.0)
                .gap(9.0)
                .center_y()
                .radius(10.0)
                .continuous_corners()
                .fill(if is_connected {
                    item_card_bg
                } else {
                    Color::TRANSPARENT
                })
                .hover(hover_bg)
                .hit()
                .on_press(move |state: &mut PopoverState| {
                    if let PopoverContent::ControlCenter(inner) = &mut state.content
                        && let Some(item) = inner
                            .bluetooth_paired_devices
                            .iter_mut()
                            .find(|d| d.id == dev_id)
                    {
                        item.is_connecting = true;
                    }
                    if let Some(cb) = &state.callbacks.on_bt_toggle_device {
                        cb(&dev_id, container_id.as_deref(), is_connected);
                    }
                })
                .child(
                    el().size(28.0, 28.0)
                        .center()
                        .radius(14.0)
                        .fill(if is_connected {
                            medallion_blue
                        } else {
                            medallion_off
                        })
                        .child(icon(glyph, 14.5).color(if is_connected {
                            Color::WHITE
                        } else {
                            secondary
                        })),
                )
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(1.5)
                        .child(
                            text(dev.name.as_str())
                                .font(TextStyle::new(12.2, if is_connected { 640.0 } else { 540.0 }))
                                .color(primary)
                                .truncate(),
                        )
                        .child(
                            text(status_text)
                                .font(TextStyle::new(10.4, 480.0))
                                .color(if dev.is_connecting {
                                    secondary
                                } else if is_connected {
                                    medallion_blue.mix(Color::WHITE, if dark { 0.35 } else { 0.0 })
                                } else {
                                    muted
                                })
                                .truncate(),
                        ),
                );
            list = list.child(dev_row);
        }
    }

    // Section 2: Other Devices (nearby scan active ONLY while Bluetooth sheet is open).
    list = list.child(
        row().w_full().px(4.0).pt(6.0).child(
            text(strings.cc_other_devices)
                .font(TextStyle::new(10.5, 620.0))
                .color(muted),
        ),
    );
    if cc.bluetooth_nearby_devices.is_empty() {
        list = list.child(
            row()
                .key("cc-bt-nearby-empty")
                .w_full()
                .h(32.0)
                .px(8.0)
                .center_y()
                .child(
                    text(if cc.bluetooth_scanning_nearby {
                        strings.cc_scanning
                    } else {
                        strings.cc_bt_no_nearby
                    })
                    .font(TextStyle::new(11.5, 480.0))
                    .color(muted),
                ),
        );
    } else {
        for (idx, dev) in cc.bluetooth_nearby_devices.iter().enumerate() {
            let dev_id = dev.id.clone();
            let glyph = if dev.is_audio {
                &BT_AUDIO_ICON
            } else {
                &BT_DEVICE_ICON
            };
            let nearby_row = row()
                .key(format!("cc-bt-nearby-{idx}"))
                .role("button")
                .label(dev.name.clone())
                .w_full()
                .h(38.0)
                .px(8.0)
                .gap(9.0)
                .center_y()
                .radius(10.0)
                .continuous_corners()
                .hover(hover_bg)
                .hit()
                .on_press(move |state: &mut PopoverState| {
                    if let PopoverContent::ControlCenter(inner) = &mut state.content
                        && let Some(item) = inner
                            .bluetooth_nearby_devices
                            .iter_mut()
                            .find(|d| d.id == dev_id)
                    {
                        item.is_connecting = true;
                    }
                    if let Some(cb) = &state.callbacks.on_bt_pair_device {
                        cb(&dev_id);
                    }
                })
                .child(
                    el().size(26.0, 26.0)
                        .center()
                        .radius(13.0)
                        .fill(medallion_off)
                        .child(icon(glyph, 13.5).color(secondary)),
                )
                .child(
                    text(dev.name.as_str())
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate()
                        .font(TextStyle::new(12.0, 520.0))
                        .color(primary),
                )
                .child(
                    el().h(22.0)
                        .px(8.0)
                        .center()
                        .radius(7.0)
                        .fill(if dark {
                            Color::WHITE.alpha(0.12)
                        } else {
                            srgb_rgba(0, 0, 0, 0.07)
                        })
                        .child(
                            text(if dev.is_connecting {
                                strings.cc_bt_pairing
                            } else {
                                strings.cc_bt_pair
                            })
                            .font(TextStyle::new(10.5, 580.0))
                            .color(primary),
                        ),
                );
            list = list.child(nearby_row);
        }
    }

    list
}

#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_lines)]
pub(super) fn build_sound_sheet_content(
    s: &PopoverState,
    cc: &ControlCenterState,
    dark: bool,
    item_card_bg: Color,
    hover_bg: Color,
    medallion_blue: Color,
    medallion_off: Color,
    reduce_transparency: bool,
    reduce_motion: bool,
) -> El {
    let strings = cc.locale.strings();
    let primary = fg_primary(dark);
    let secondary = fg_secondary(dark);
    let muted = fg_muted(dark);

    let vol = cc.volume_percent.min(100);
    let track_w = CC_FLOATING_SHEET_WIDTH_DIP - 24.0;
    let track_h = 24.0_f32;
    let thumb_inset = 2.0_f32;
    let pointer_thumb_size = 20.0_f32;
    let visual_travel_w = (track_w - CC_SLIDER_THUMB_REST_W_DIP - thumb_inset * 2.0).max(1.0);
    let thumb_center_x =
        thumb_inset + CC_SLIDER_THUMB_REST_W_DIP * 0.5 + visual_travel_w * (f32::from(vol) / 100.0);
    let fill_w = (thumb_center_x - thumb_inset + CC_SLIDER_THUMB_REST_W_DIP * 0.5)
        .clamp(CC_SLIDER_THUMB_REST_W_DIP, track_w - 4.0);
    let fill_color = if cc.is_muted {
        Color::WHITE.alpha(0.32)
    } else if dark {
        Color::WHITE.alpha(0.92)
    } else {
        medallion_blue
    };

    let sheet_slider = el()
        .key("cc-sheet-volume-slider")
        .role("slider")
        .label(strings.cc_sound)
        .size(track_w, track_h)
        .hit()
        .on_drag(move |state: &mut PopoverState, d: &mut Drag, _tx: &mut Tx| {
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
        .child(
            el().absolute(0.0, 0.0)
                .size(track_w, track_h)
                .radius(12.0)
                .child(
                    el().absolute(0.0, 0.0)
                        .size(track_w, track_h)
                        .radius(12.0)
                        .fill(cc_slider_trough(dark))
                        .border(1.0, Color::WHITE.alpha(0.09)),
                )
                .children((vol > 0).then(|| {
                    el().absolute(thumb_inset, thumb_inset)
                        .size(fill_w, pointer_thumb_size)
                        .radius(pointer_thumb_size * 0.5)
                        .fill(fill_color)
                        .motion(Spring::NONE)
                })),
        )
        .child(build_cc_slider_thumb(
            "cc-sheet-volume-thumb",
            thumb_center_x,
            track_w,
            track_h,
            s.active_slider_drag,
            Color::WHITE,
            dark,
            reduce_transparency,
            reduce_motion,
        ));

    let mut list = col()
        .key("cc-sound-sheet-list")
        .w_full()
        .gap(8.0)
        .py(4.0)
        .child(sheet_slider)
        .child(
            row().w_full().px(4.0).pt(4.0).child(
                text(strings.cc_output_devices)
                    .font(TextStyle::new(10.5, 620.0))
                    .color(muted),
            ),
        );

    if cc.audio_output_devices.is_empty() {
        list = list.child(
            row()
                .key("cc-sound-output-empty")
                .w_full()
                .h(34.0)
                .px(8.0)
                .center_y()
                .child(
                    text(strings.cc_no_output_devices)
                        .font(TextStyle::new(11.8, 480.0))
                        .color(muted),
                ),
        );
    } else {
        for (idx, dev) in cc.audio_output_devices.iter().enumerate() {
            let dev_id = dev.id.clone();
            let is_default = dev.is_default;
            let mut dev_row = row()
                .key(format!("cc-sound-output-{idx}"))
                .role("button")
                .label(dev.name.clone())
                .w_full()
                .h(38.0)
                .px(8.0)
                .gap(9.0)
                .center_y()
                .radius(10.0)
                .continuous_corners()
                .fill(if is_default {
                    item_card_bg
                } else {
                    Color::TRANSPARENT
                })
                .hover(hover_bg)
                .hit()
                .on_press(move |state: &mut PopoverState| {
                    if let PopoverContent::ControlCenter(inner) = &mut state.content {
                        for item in &mut inner.audio_output_devices {
                            item.is_default = item.id == dev_id;
                        }
                    }
                    if let Some(cb) = &state.callbacks.on_select_audio_output {
                        cb(&dev_id);
                    }
                })
                .child(
                    el().size(24.0, 24.0)
                        .center()
                        .radius(12.0)
                        .fill(if is_default {
                            medallion_blue
                        } else {
                            medallion_off
                        })
                        .child(icon(&SPEAKER_ICON, 12.5).color(if is_default {
                            Color::WHITE
                        } else {
                            secondary
                        })),
                )
                .child(
                    text(dev.name.as_str())
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate()
                        .font(TextStyle::new(12.0, if is_default { 640.0 } else { 520.0 }))
                        .color(if is_default { primary } else { secondary }),
                );
            if is_default {
                dev_row = dev_row.child(
                    icon(&CC_CHECKMARK_ICON, 13.5)
                        .key(format!("cc-sound-output-check-{idx}"))
                        .color(medallion_blue),
                );
            }
            list = list.child(dev_row);
        }
    }

    list
}

use rune::{Color, El, Key, KeyEvent, TextStyle, Tx, col, el, icon, row, spacer, text, text_input};

use crate::colors::{destructive_red, destructive_red_for, fg_muted, fg_primary, fg_secondary};
use crate::i18n::I18nStrings;

use super::super::icons::{
    EYE_CLOSED_ICON, EYE_OPEN_ICON, WIFI_BARS_3_ICON, WIFI_LOCK_ICON, WIFI_OFF_SLASH_ICON,
    wifi_signal_icon_for_bars,
};
use super::super::model::{ControlCenterState, PopoverState, WifiNetworkViewItem};
use super::palette;

struct WifiSheetPalette {
    dark: bool,
    primary: Color,
    secondary: Color,
    muted: Color,
    item_card_bg: Color,
    hover_bg: Color,
    medallion_blue: Color,
    caret_blue: Color,
}

fn render_wifi_disconnect_button(
    idx: usize,
    strings: &I18nStrings,
    p: &WifiSheetPalette,
) -> El {
    row()
        .key(format!("cc-wifi-disconnect-{idx}"))
        .role("button")
        .label(strings.cc_disconnect)
        .h(22.0)
        .px(8.0)
        .center()
        .radius(7.0)
        .fill(palette::wifi_disconnect_bg(p.dark))
        .hover(p.hover_bg)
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
                .color(p.primary),
        )
}

fn render_wifi_password_drawer(
    s: &PopoverState,
    strings: &I18nStrings,
    p: &WifiSheetPalette,
) -> El {
    let pw_field = text_input(&s.wifi_password_edit, TextStyle::new(12.2, 480.0))
        .key("cc-wifi-password-input")
        .label(strings.cc_password_placeholder)
        .single_line()
        .secure()
        .revealed(s.wifi_password_revealed)
        .grow(1.0)
        .min_w(0.0)
        .color(p.primary)
        .caret(p.caret_blue, p.caret_blue.alpha(0.32))
        .placeholder(strings.cc_password_placeholder, p.muted)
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
        .hover(p.hover_bg)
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
            .color(p.muted),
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
        .fill(palette::pw_input_box_fill(p.dark))
        .border(1.5, p.medallion_blue.alpha(0.88))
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
        .fill(palette::pw_cancel_bg(p.dark))
        .hover(p.hover_bg)
        .hit()
        .on_press(|state: &mut PopoverState| {
            state.close_wifi_password(true);
        })
        .child(
            text(strings.cc_cancel)
                .font(TextStyle::new(11.5, 560.0))
                .color(p.primary),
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
        .fill(p.medallion_blue)
        .hover(p.medallion_blue.mix(Color::WHITE, 0.14))
        .hit()
        .on_press(|state: &mut PopoverState| {
            state.submit_wifi_password();
        })
        .child(
            text(strings.cc_join)
                .font(TextStyle::new(11.5, 640.0))
                .color(Color::WHITE),
        );

    col()
        .key("cc-wifi-password-drawer")
        .w_full()
        .px(8.0)
        .py(8.0)
        .gap(8.0)
        .radius(10.0)
        .continuous_corners()
        .fill(palette::pw_drawer_bg(p.dark))
        .border(1.0, Color::WHITE.alpha(if p.dark { 0.10 } else { 0.12 }))
        .child(pw_input_box)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .child(spacer())
                .child(cancel_btn)
                .child(join_btn),
        )
}

fn render_wifi_network_row(
    s: &PopoverState,
    cc: &ControlCenterState,
    idx: usize,
    prefix: &'static str,
    net: &WifiNetworkViewItem,
    strings: &I18nStrings,
    p: &WifiSheetPalette,
) -> El {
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
            p.item_card_bg
        } else {
            Color::TRANSPARENT
        })
        .hover(p.hover_bg)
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
                    p.medallion_blue
                } else {
                    palette::wifi_row_circle_bg(p.dark)
                })
                .child(icon(sig_icon, 13.0).color(if is_connected {
                    Color::WHITE
                } else {
                    p.secondary
                })),
        )
        .child(
            text(net.ssid.as_str())
                .grow(1.0)
                .min_w(0.0)
                .truncate()
                .font(TextStyle::new(12.2, if is_connected { 640.0 } else { 520.0 }))
                .color(p.primary),
        );

    if !net.phy_generation.is_empty() {
        row_el = row_el.child(
            el().h(16.0)
                .px(5.0)
                .center()
                .radius(5.0)
                .fill(palette::wifi_phy_tag_bg(p.dark))
                .child(
                    text(net.phy_generation.as_str())
                        .font(TextStyle::new(9.2, 580.0))
                        .color(p.muted),
                ),
        );
    }

    if net.secured {
        row_el = row_el.child(icon(&WIFI_LOCK_ICON, 11.5).color(p.muted.alpha(0.85)));
    }

    if is_connected {
        row_el = row_el.child(render_wifi_disconnect_button(idx, strings, p));
    } else if is_connecting {
        row_el = row_el.child(
            text(strings.cc_connecting)
                .font(TextStyle::new(10.5, 520.0))
                .color(p.muted),
        );
    }

    if !is_pw_target {
        return row_el;
    }

    let drawer = render_wifi_password_drawer(s, strings, p);
    col().w_full().gap(4.0).child(row_el).child(drawer)
}

#[allow(clippy::too_many_arguments)]
pub(in super::super) fn build_wifi_sheet_content(
    s: &PopoverState,
    cc: &ControlCenterState,
    dark: bool,
    item_card_bg: Color,
    hover_bg: Color,
    medallion_blue: Color,
    caret_blue: Color,
) -> El {
    let strings = cc.locale.strings();
    let p = WifiSheetPalette {
        dark,
        primary: fg_primary(dark),
        secondary: fg_secondary(dark),
        muted: fg_muted(dark),
        item_card_bg,
        hover_bg,
        medallion_blue,
        caret_blue,
    };

    if !cc.wifi_adapter_present {
        return col()
            .key("cc-wifi-no-adapter")
            .w_full()
            .py(46.0)
            .gap(10.0)
            .center()
            .child(icon(&WIFI_OFF_SLASH_ICON, 30.0).color(p.muted.alpha(0.70)))
            .child(
                text(strings.cc_no_wifi_adapter_detail)
                    .font(TextStyle::new(12.2, 540.0))
                    .color(p.muted),
            );
    }

    if !cc.wifi_radio_on {
        return col()
            .key("cc-wifi-off-state")
            .w_full()
            .py(46.0)
            .gap(10.0)
            .center()
            .child(icon(&WIFI_OFF_SLASH_ICON, 30.0).color(p.muted.alpha(0.70)))
            .child(
                text(strings.cc_wifi_off_hint)
                    .font(TextStyle::new(12.0, 520.0))
                    .color(p.muted),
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
                .child(icon(&WIFI_BARS_3_ICON, 26.0).color(p.muted.alpha(0.6)))
                .child(
                    text(if cc.wifi_scanning {
                        strings.cc_scanning
                    } else {
                        strings.cc_no_wifi_networks
                    })
                    .font(TextStyle::new(12.0, 520.0))
                    .color(p.muted),
                ),
        );
    }

    if !known.is_empty() {
        list = list.child(
            row().w_full().px(4.0).pt(2.0).child(
                text(strings.cc_known_networks)
                    .font(TextStyle::new(10.5, 620.0))
                    .color(p.muted),
            ),
        );
        for (idx, net) in known.iter().enumerate() {
            list = list.child(render_wifi_network_row(
                s, cc, idx, "known", net, strings, &p,
            ));
        }
    }

    if !others.is_empty() {
        list = list.child(
            row().w_full().px(4.0).pt(4.0).child(
                text(strings.cc_other_networks)
                    .font(TextStyle::new(10.5, 620.0))
                    .color(p.muted),
            ),
        );
        for (idx, net) in others.iter().enumerate() {
            list = list.child(render_wifi_network_row(
                s, cc, idx, "other", net, strings, &p,
            ));
        }
    }

    list
}

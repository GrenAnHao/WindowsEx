use std::time::Duration;

use rune::{Color, El, TextStyle, Tx, col, el, icon, row, spacer, text};

use crate::colors::{fg_muted, fg_primary, fg_secondary, popover_hover_fill};
use crate::i18n::I18nStrings;

use super::super::icons::{CC_CHECKMARK_ICON, COPY_ICON, ETHERNET_RJ45_ICON};
use super::super::model::{ControlCenterState, EthernetAdapterViewItem, PopoverState};
use super::palette;

#[derive(Clone, Copy)]
struct WiredCardStyle {
    dark: bool,
    item_card_bg: Color,
    emerald: Color,
    hover_bg: Color,
}

fn render_wired_permission_banner(hint: &str, dark: bool) -> El {
    row()
        .key("cc-wired-permission-banner")
        .w_full()
        .px(10.0)
        .py(7.0)
        .radius(10.0)
        .continuous_corners()
        .fill(palette::wired_perm_banner_fill(dark))
        .border(1.0, palette::wired_perm_banner_border())
        .child(
            text(hint)
                .font(TextStyle::new(11.0, 500.0))
                .color(palette::wired_perm_banner_text(dark)),
        )
}

fn render_wired_ipv4_row(
    s: &PopoverState,
    idx: usize,
    ipv4: &str,
    style: WiredCardStyle,
    strings: &I18nStrings,
) -> El {
    let dark = style.dark;
    let emerald = style.emerald;
    let hover_bg = style.hover_bg;
    let primary = fg_primary(dark);
    let secondary = fg_secondary(dark);
    let muted = fg_muted(dark);
    let ip_clone = ipv4.to_string();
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
        } else {
            palette::wired_copy_idle_bg(dark)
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
                palette::wired_copied_text(dark)
            } else {
                primary
            }),
        );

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
            text(ipv4)
                .font(TextStyle::new(11.2, 580.0).features("'tnum' 1"))
                .color(primary),
        )
        .child(copy_btn)
}

fn render_wired_adapter_card(
    s: &PopoverState,
    idx: usize,
    adapter: &EthernetAdapterViewItem,
    style: WiredCardStyle,
    strings: &I18nStrings,
) -> El {
    let dark = style.dark;
    let item_card_bg = style.item_card_bg;
    let emerald = style.emerald;
    let primary = fg_primary(dark);
    let secondary = fg_secondary(dark);
    let muted = fg_muted(dark);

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
                                    palette::wired_speed_text(dark)
                                } else {
                                    muted
                                }),
                        ),
                ),
        );

    if let Some(ref ipv4) = adapter.ipv4_address {
        card = card.child(render_wired_ipv4_row(s, idx, ipv4, style, strings));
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

    let mode_label = if adapter.dhcp_enabled {
        strings.cc_dhcp
    } else {
        strings.cc_static_ip
    };
    card.child(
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
                    .fill(palette::wired_mode_badge_bg(dark))
                    .child(
                        text(mode_label)
                            .font(TextStyle::new(9.8, 580.0))
                            .color(secondary),
                    ),
            ),
    )
}

pub(in super::super) fn build_wired_sheet_content(
    s: &PopoverState,
    cc: &ControlCenterState,
    dark: bool,
    item_card_bg: Color,
    emerald: Color,
) -> El {
    let strings = cc.locale.strings();
    let muted = fg_muted(dark);
    let hover_bg = popover_hover_fill(dark);

    let mut list = col().key("cc-wired-list").w_full().gap(8.0).py(2.0);

    if let Some(hint) = cc
        .wired_permission_hint
        .as_deref()
        .filter(|h| !h.trim().is_empty())
    {
        list = list.child(render_wired_permission_banner(hint, dark));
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

    let style = WiredCardStyle {
        dark,
        item_card_bg,
        emerald,
        hover_bg,
    };
    for (idx, adapter) in cc.ethernet_adapters.iter().enumerate() {
        list = list.child(render_wired_adapter_card(s, idx, adapter, style, strings));
    }

    list
}

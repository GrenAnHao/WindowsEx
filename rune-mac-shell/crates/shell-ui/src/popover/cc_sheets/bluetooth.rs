use rune::{Color, El, TextStyle, col, el, icon, row, text};

use crate::colors::{fg_muted, fg_primary, fg_secondary};
use crate::i18n::I18nStrings;

use super::super::icons::{BLUETOOTH_ICON, BT_AUDIO_ICON, BT_DEVICE_ICON};
use super::super::model::{
    BluetoothDeviceViewItem, ControlCenterState, PopoverContent, PopoverState,
};
use super::palette;

struct BluetoothPalette {
    dark: bool,
    primary: Color,
    secondary: Color,
    muted: Color,
    item_card_bg: Color,
    hover_bg: Color,
    medallion_blue: Color,
    medallion_off: Color,
}

fn render_bt_paired_device_row(
    idx: usize,
    dev: &BluetoothDeviceViewItem,
    strings: &I18nStrings,
    p: &BluetoothPalette,
) -> El {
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

    row()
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
            p.item_card_bg
        } else {
            Color::TRANSPARENT
        })
        .hover(p.hover_bg)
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
                    p.medallion_blue
                } else {
                    p.medallion_off
                })
                .child(icon(glyph, 14.5).color(if is_connected {
                    Color::WHITE
                } else {
                    p.secondary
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
                        .color(p.primary)
                        .truncate(),
                )
                .child(
                    text(status_text)
                        .font(TextStyle::new(10.4, 480.0))
                        .color(if dev.is_connecting {
                            p.secondary
                        } else if is_connected {
                            p.medallion_blue.mix(Color::WHITE, if p.dark { 0.35 } else { 0.0 })
                        } else {
                            p.muted
                        })
                        .truncate(),
                ),
        )
}

fn render_bt_nearby_device_row(
    idx: usize,
    dev: &BluetoothDeviceViewItem,
    strings: &I18nStrings,
    p: &BluetoothPalette,
) -> El {
    let dev_id = dev.id.clone();
    let glyph = if dev.is_audio {
        &BT_AUDIO_ICON
    } else {
        &BT_DEVICE_ICON
    };

    row()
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
        .hover(p.hover_bg)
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
                .fill(p.medallion_off)
                .child(icon(glyph, 13.5).color(p.secondary)),
        )
        .child(
            text(dev.name.as_str())
                .grow(1.0)
                .min_w(0.0)
                .truncate()
                .font(TextStyle::new(12.0, 520.0))
                .color(p.primary),
        )
        .child(
            el().h(22.0)
                .px(8.0)
                .center()
                .radius(7.0)
                .fill(palette::bt_pair_btn_bg(p.dark))
                .child(
                    text(if dev.is_connecting {
                        strings.cc_bt_pairing
                    } else {
                        strings.cc_bt_pair
                    })
                    .font(TextStyle::new(10.5, 580.0))
                    .color(p.primary),
                ),
        )
}

pub(in super::super) fn build_bluetooth_sheet_content(
    cc: &ControlCenterState,
    dark: bool,
    item_card_bg: Color,
    hover_bg: Color,
    medallion_blue: Color,
    medallion_off: Color,
) -> El {
    let strings = cc.locale.strings();
    let p = BluetoothPalette {
        dark,
        primary: fg_primary(dark),
        secondary: fg_secondary(dark),
        muted: fg_muted(dark),
        item_card_bg,
        hover_bg,
        medallion_blue,
        medallion_off,
    };

    if !cc.bluetooth_available {
        return col()
            .key("cc-bt-unavailable")
            .w_full()
            .py(46.0)
            .gap(10.0)
            .center()
            .child(icon(&BLUETOOTH_ICON, 28.0).color(p.muted.alpha(0.6)))
            .child(
                text(strings.cc_bluetooth_unavailable)
                    .font(TextStyle::new(12.2, 540.0))
                    .color(p.muted),
            );
    }

    if !cc.bluetooth_enabled {
        return col()
            .key("cc-bt-off-state")
            .w_full()
            .py(46.0)
            .gap(10.0)
            .center()
            .child(icon(&BLUETOOTH_ICON, 28.0).color(p.muted.alpha(0.6)))
            .child(
                text(strings.cc_bt_off_hint)
                    .font(TextStyle::new(12.0, 520.0))
                    .color(p.muted),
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
                .fill(p.item_card_bg)
                .child(
                    text(hint)
                        .font(TextStyle::new(10.8, 500.0))
                        .color(p.secondary),
                ),
        );
    }

    // Section 1: My Devices (paired, ContainerId-deduplicated).
    list = list.child(
        row().w_full().px(4.0).pt(2.0).child(
            text(strings.cc_my_devices)
                .font(TextStyle::new(10.5, 620.0))
                .color(p.muted),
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
                        .color(p.muted),
                ),
        );
    } else {
        for (idx, dev) in cc.bluetooth_paired_devices.iter().enumerate() {
            list = list.child(render_bt_paired_device_row(idx, dev, strings, &p));
        }
    }

    // Section 2: Other Devices (nearby scan active ONLY while Bluetooth sheet is open).
    list = list.child(
        row().w_full().px(4.0).pt(6.0).child(
            text(strings.cc_other_devices)
                .font(TextStyle::new(10.5, 620.0))
                .color(p.muted),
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
                    .color(p.muted),
                ),
        );
    } else {
        for (idx, dev) in cc.bluetooth_nearby_devices.iter().enumerate() {
            list = list.child(render_bt_nearby_device_row(idx, dev, strings, &p));
        }
    }

    list
}

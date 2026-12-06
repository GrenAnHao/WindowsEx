use rune::{Color, Drag, El, Phase, Spring, TextStyle, Tx, col, el, icon, row, text};

use crate::colors::{cc_slider_trough, fg_muted, fg_primary, fg_secondary};
use crate::tokens::CC_FLOATING_SHEET_WIDTH_DIP;

use super::super::control_center::build_cc_slider_thumb;
use super::super::icons::{CC_CHECKMARK_ICON, SPEAKER_ICON};
use super::super::model::{
    AudioOutputDeviceItem, CC_SLIDER_THUMB_REST_W_DIP, ControlCenterSliderKind,
    ControlCenterState, PopoverContent, PopoverState,
};

struct SoundSheetStyle {
    dark: bool,
    primary: Color,
    secondary: Color,
    item_card_bg: Color,
    hover_bg: Color,
    medallion_blue: Color,
    medallion_off: Color,
    reduce_transparency: bool,
    reduce_motion: bool,
}

fn render_sound_sheet_slider(
    s: &PopoverState,
    cc: &ControlCenterState,
    label: &'static str,
    style: &SoundSheetStyle,
) -> El {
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
    } else if style.dark {
        Color::WHITE.alpha(0.92)
    } else {
        style.medallion_blue
    };

    el().key("cc-sheet-volume-slider")
        .role("slider")
        .label(label)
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
                        .fill(cc_slider_trough(style.dark))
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
            style.dark,
            style.reduce_transparency,
            style.reduce_motion,
        ))
}

fn render_sound_output_row(
    idx: usize,
    dev: &AudioOutputDeviceItem,
    style: &SoundSheetStyle,
) -> El {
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
            style.item_card_bg
        } else {
            Color::TRANSPARENT
        })
        .hover(style.hover_bg)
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
                    style.medallion_blue
                } else {
                    style.medallion_off
                })
                .child(icon(&SPEAKER_ICON, 12.5).color(if is_default {
                    Color::WHITE
                } else {
                    style.secondary
                })),
        )
        .child(
            text(dev.name.as_str())
                .grow(1.0)
                .min_w(0.0)
                .truncate()
                .font(TextStyle::new(12.0, if is_default { 640.0 } else { 520.0 }))
                .color(if is_default {
                    style.primary
                } else {
                    style.secondary
                }),
        );
    if is_default {
        dev_row = dev_row.child(
            icon(&CC_CHECKMARK_ICON, 13.5)
                .key(format!("cc-sound-output-check-{idx}"))
                .color(style.medallion_blue),
        );
    }
    dev_row
}

#[allow(clippy::too_many_arguments)]
pub(in super::super) fn build_sound_sheet_content(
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
    let muted = fg_muted(dark);
    let style = SoundSheetStyle {
        dark,
        primary: fg_primary(dark),
        secondary: fg_secondary(dark),
        item_card_bg,
        hover_bg,
        medallion_blue,
        medallion_off,
        reduce_transparency,
        reduce_motion,
    };

    let sheet_slider = render_sound_sheet_slider(s, cc, strings.cc_sound, &style);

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
            list = list.child(render_sound_output_row(idx, dev, &style));
        }
    }

    list
}

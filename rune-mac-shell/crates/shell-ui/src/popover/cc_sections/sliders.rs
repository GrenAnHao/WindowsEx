use rune::{Color, Drag, El, Phase, Spring, TextStyle, Tx, WheelEvent, col, el, icon, memo, row, spacer, text};

use crate::colors::{cc_slider_trough, destructive_red};
use crate::i18n::I18nStrings;
use crate::motion::GLASS_PRESS_PILL_SCALE;
use crate::tokens::{
    CC_FULL_CARD_HEIGHT_DIP, CC_MODULE_RADIUS_DIP, CC_PAD_DIP, CC_PULL_DOWN_OPEN_THRESHOLD_DIP,
    CONTROL_CENTER_WIDTH_DIP,
};

use super::super::icons::{
    CC_CHEVRON_DOWN_ICON, CC_CHEVRON_RIGHT_ICON, SPEAKER_ICON, SPEAKER_MUTED_ICON, SUN_ICON,
};
use super::super::model::{
    CC_SLIDER_THUMB_REST_W_DIP, ControlCenterHitZone, ControlCenterSheetKind,
    ControlCenterSliderKind, ControlCenterState, PopoverContent, PopoverState,
};
use super::{CcThemeContext, bento_card_frame, build_cc_slider_thumb, f32_bits};

const SLIDER_TRACK_H: f32 = 24.0;
const POINTER_THUMB_SIZE: f32 = 20.0;
const THUMB_INSET: f32 = 2.0;
const SOUND_CHEVRON_W: f32 = 24.0;
const SOUND_CHEVRON_GAP: f32 = 6.0;

fn render_mute_button(
    vol: u8,
    is_muted: bool,
    mute_hovered: bool,
    strings: &I18nStrings,
    ctx: &CcThemeContext,
) -> El {
    let mut mute_disc = el()
        .key("cc-mute-btn")
        .role("button")
        .label(if is_muted {
            strings.cc_unmute
        } else {
            strings.cc_mute
        })
        .size(26.0, 24.0)
        .radius(12.0)
        .fill(if is_muted {
            destructive_red().alpha(if mute_hovered { 0.28 } else { 0.18 })
        } else if mute_hovered {
            ctx.hover_bg
        } else {
            Color::TRANSPARENT
        });
    if !ctx.lock_other_controls && !ctx.sheet_open {
        mute_disc = mute_disc
            .press(ctx.pill_press)
            .press_scale(if ctx.reduce_motion {
                1.0
            } else {
                GLASS_PRESS_PILL_SCALE
            })
            .press_motion(ctx.press_down_anim, ctx.press_up_anim);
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

    el().key("cc-mute-btn-wrap")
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
                        if is_muted || vol == 0 {
                            &SPEAKER_MUTED_ICON
                        } else {
                            &SPEAKER_ICON
                        },
                        14.5,
                    )
                    .motion(Spring::NONE)
                    .color(if is_muted {
                        destructive_red()
                    } else {
                        ctx.secondary
                    }),
                ),
        )
}

fn render_volume_slider(
    vol: u8,
    is_muted: bool,
    slider_track_w: f32,
    volume_dragging: bool,
    strings: &I18nStrings,
    ctx: &CcThemeContext,
) -> El {
    let visual_travel_w = (slider_track_w - CC_SLIDER_THUMB_REST_W_DIP - THUMB_INSET * 2.0).max(1.0);
    let fill_frac = f32::from(vol) / 100.0;
    let thumb_center_x = THUMB_INSET + CC_SLIDER_THUMB_REST_W_DIP * 0.5 + visual_travel_w * fill_frac;
    let fill_pill_w = if volume_dragging && !ctx.reduce_transparency {
        (thumb_center_x - THUMB_INSET).clamp(2.0, slider_track_w - 4.0)
    } else {
        (thumb_center_x - THUMB_INSET + CC_SLIDER_THUMB_REST_W_DIP * 0.5)
            .clamp(CC_SLIDER_THUMB_REST_W_DIP, slider_track_w - 4.0)
    };
    let slider_fill_color = if is_muted {
        Color::WHITE.alpha(0.32)
    } else if ctx.dark {
        Color::WHITE.alpha(0.92)
    } else {
        ctx.medallion_blue
    };
    let thumb_color = if is_muted && ctx.dark {
        Color::WHITE.alpha(0.84)
    } else {
        Color::WHITE
    };

    el().key("cc-volume-slider")
        .role("slider")
        .label(strings.cc_sound)
        .size(slider_track_w, SLIDER_TRACK_H)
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
            let min_center = THUMB_INSET + POINTER_THUMB_SIZE * 0.5;
            let span = (d.w - POINTER_THUMB_SIZE - THUMB_INSET * 2.0).max(1.0);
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
                .size(slider_track_w, SLIDER_TRACK_H)
                .radius(12.0)
                .child(
                    el().absolute(0.0, 0.0)
                        .size(slider_track_w, SLIDER_TRACK_H)
                        .radius(12.0)
                        .fill(cc_slider_trough(ctx.dark))
                        .border(1.0, Color::WHITE.alpha(0.09)),
                )
                .children((vol > 0).then(|| {
                    el().key("cc-volume-fill")
                        .absolute(THUMB_INSET, THUMB_INSET)
                        .size(fill_pill_w, POINTER_THUMB_SIZE)
                        .radius(POINTER_THUMB_SIZE * 0.5)
                        .fill(slider_fill_color)
                        .motion(Spring::NONE)
                })),
        )
        .child(build_cc_slider_thumb(
            "cc-volume-thumb",
            thumb_center_x,
            slider_track_w,
            SLIDER_TRACK_H,
            volume_dragging,
            thumb_color,
            ctx.dark,
            ctx.reduce_transparency,
            ctx.reduce_motion,
        ))
}

fn render_sound_outputs_button(strings: &I18nStrings, ctx: &CcThemeContext) -> El {
    let mut sound_outputs_disc = el()
        .key("cc-sound-outputs-toggle")
        .role("button")
        .label(strings.cc_output_devices)
        .size(SOUND_CHEVRON_W, 24.0)
        .radius(12.0)
        .fill(Color::TRANSPARENT);
    if !ctx.lock_other_controls && !ctx.sheet_open {
        sound_outputs_disc = sound_outputs_disc
            .hover(ctx.hover_bg)
            .press(ctx.pill_press)
            .press_scale(if ctx.reduce_motion {
                1.0
            } else {
                GLASS_PRESS_PILL_SCALE
            })
            .press_motion(ctx.press_down_anim, ctx.press_up_anim);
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
    el().key("cc-sound-outputs-toggle-wrap")
        .size(SOUND_CHEVRON_W, 24.0)
        .child(sound_outputs_disc)
        .child(
            el().key("cc-sound-outputs-toggle-icon")
                .absolute(0.0, 0.0)
                .size(SOUND_CHEVRON_W, 24.0)
                .center()
                .inert()
                .child(
                    icon(&CC_CHEVRON_RIGHT_ICON, 14.0)
                        .motion(Spring::NONE)
                        .color(ctx.secondary),
                ),
        )
}

fn render_sound_header_row(
    vol: u8,
    is_muted: bool,
    sound_header_hovered: bool,
    sound_pull_frac: f32,
    strings: &I18nStrings,
    ctx: &CcThemeContext,
) -> El {
    row()
        .key("cc-sound-header")
        .w_full()
        .h(20.0)
        .px(4.0)
        .gap(5.0)
        .center_y()
        .radius(6.0)
        .fill(if sound_header_hovered || sound_pull_frac > 0.02 {
            ctx.hover_bg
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
                .color(ctx.primary),
        )
        .children((sound_header_hovered || sound_pull_frac > 0.05).then(|| {
            icon(&CC_CHEVRON_DOWN_ICON, 11.0)
                .motion(Spring::NONE)
                .color(ctx.muted.alpha(0.8))
        }))
        .child(spacer())
        .child(
            text(if is_muted {
                strings.cc_muted.to_string()
            } else {
                format!("{vol}%")
            })
            .key("cc-volume-label")
            .font(TextStyle::new(11.5, 560.0).features("'tnum' 1"))
            .color(if is_muted { ctx.muted } else { ctx.secondary }),
        )
}

pub(super) fn build_sound_card(
    s: &PopoverState,
    cc: &ControlCenterState,
    ctx: &CcThemeContext,
) -> El {
    let strings = cc.locale.strings();
    let vol = cc.volume_percent.min(100);
    let full_slider_track_w = (CONTROL_CENTER_WIDTH_DIP - CC_PAD_DIP * 2.0) - 24.0 - 26.0 - 8.0;
    let slider_track_w = full_slider_track_w - SOUND_CHEVRON_GAP - SOUND_CHEVRON_W;
    let volume_dragging =
        ctx.lock_other_controls && ctx.active_slider_target != Some(ControlCenterSliderKind::Brightness);

    let mute_hovered = s.cc_hovered_circle == Some(ControlCenterSheetKind::Sound)
        && !ctx.sheet_open
        && !ctx.lock_other_controls;
    let sound_header_hovered = s.cc_hovered_outer == Some(ControlCenterSheetKind::Sound)
        && s.cc_hovered_circle != Some(ControlCenterSheetKind::Sound)
        && !ctx.sheet_open
        && !ctx.lock_other_controls;
    let sound_pull_dy = s
        .cc_pull_preview
        .filter(|(k, _)| *k == ControlCenterSheetKind::Sound)
        .map(|(_, dy)| dy)
        .unwrap_or(0.0);
    let sound_pull_frac = (sound_pull_dy / CC_PULL_DOWN_OPEN_THRESHOLD_DIP).clamp(0.0, 1.0);

    memo(
        "cc-sound-card",
        (
            ctx.tile_ver,
            vol,
            cc.is_muted,
            volume_dragging,
            mute_hovered,
            sound_header_hovered,
            f32_bits(sound_pull_dy),
        ),
        || {
            let mute_btn = render_mute_button(vol, cc.is_muted, mute_hovered, strings, ctx);
            let volume_slider = render_volume_slider(
                vol,
                cc.is_muted,
                slider_track_w,
                volume_dragging,
                strings,
                ctx,
            );
            let sound_outputs_btn = render_sound_outputs_button(strings, ctx);
            let sound_header_row = render_sound_header_row(
                vol,
                cc.is_muted,
                sound_header_hovered,
                sound_pull_frac,
                strings,
                ctx,
            );

            bento_card_frame(
                col()
                    .key("cc-sound-card")
                    .w_full()
                    .h(CC_FULL_CARD_HEIGHT_DIP)
                    .px(10.0)
                    .py(9.0)
                    .gap(6.0)
                    .radius(CC_MODULE_RADIUS_DIP)
                    .continuous_corners()
                    .fill(ctx.card_bg)
                    .scale(if ctx.reduce_motion {
                        1.0
                    } else {
                        1.0 + 0.02 * sound_pull_frac
                    }),
                ctx.dark,
                false,
                ctx.reduce_transparency,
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
                    .child(el().w(SOUND_CHEVRON_GAP))
                    .child(sound_outputs_btn),
            )
        },
    )
}

fn render_brightness_slider(
    bright: u8,
    full_slider_track_w: f32,
    brightness_dragging: bool,
    strings: &I18nStrings,
    ctx: &CcThemeContext,
) -> El {
    let full_visual_travel_w =
        (full_slider_track_w - CC_SLIDER_THUMB_REST_W_DIP - THUMB_INSET * 2.0).max(1.0);
    let b_center_x = THUMB_INSET
        + CC_SLIDER_THUMB_REST_W_DIP * 0.5
        + full_visual_travel_w * (f32::from(bright) / 100.0);
    let b_fill_w = if brightness_dragging && !ctx.reduce_transparency {
        (b_center_x - THUMB_INSET).clamp(2.0, full_slider_track_w - 4.0)
    } else {
        (b_center_x - THUMB_INSET + CC_SLIDER_THUMB_REST_W_DIP * 0.5)
            .clamp(CC_SLIDER_THUMB_REST_W_DIP, full_slider_track_w - 4.0)
    };
    let b_fill_color = if ctx.dark {
        Color::WHITE.alpha(0.92)
    } else {
        ctx.medallion_blue
    };

    el().key("cc-brightness-slider")
        .role("slider")
        .label(strings.cc_display)
        .size(full_slider_track_w, SLIDER_TRACK_H)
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
            let min_center = THUMB_INSET + POINTER_THUMB_SIZE * 0.5;
            let span = (d.w - POINTER_THUMB_SIZE - THUMB_INSET * 2.0).max(1.0);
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
                .size(full_slider_track_w, SLIDER_TRACK_H)
                .radius(12.0)
                .child(
                    el().absolute(0.0, 0.0)
                        .size(full_slider_track_w, SLIDER_TRACK_H)
                        .radius(12.0)
                        .fill(cc_slider_trough(ctx.dark))
                        .border(1.0, Color::WHITE.alpha(0.09)),
                )
                .children((bright > 0).then(|| {
                    el().key("cc-brightness-fill")
                        .absolute(THUMB_INSET, THUMB_INSET)
                        .size(b_fill_w, POINTER_THUMB_SIZE)
                        .radius(POINTER_THUMB_SIZE * 0.5)
                        .fill(b_fill_color)
                        .motion(Spring::NONE)
                })),
        )
        .child(build_cc_slider_thumb(
            "cc-brightness-thumb",
            b_center_x,
            full_slider_track_w,
            SLIDER_TRACK_H,
            brightness_dragging,
            Color::WHITE,
            ctx.dark,
            ctx.reduce_transparency,
            ctx.reduce_motion,
        ))
}

pub(super) fn build_display_card(
    cc: &ControlCenterState,
    ctx: &CcThemeContext,
) -> Option<El> {
    let strings = cc.locale.strings();
    let full_slider_track_w = (CONTROL_CENTER_WIDTH_DIP - CC_PAD_DIP * 2.0) - 24.0 - 26.0 - 8.0;
    cc.brightness_percent.map(|raw_bright| {
        let bright = raw_bright.min(100);
        let brightness_dragging = ctx.lock_other_controls
            && ctx.active_slider_target == Some(ControlCenterSliderKind::Brightness);
        memo(
            "cc-display-card",
            (ctx.tile_ver, bright, brightness_dragging),
            || {
                let display_badge = el()
                    .size(26.0, 24.0)
                    .center()
                    .child(icon(&SUN_ICON, 14.5).color(ctx.secondary));
                let brightness_slider = render_brightness_slider(
                    bright,
                    full_slider_track_w,
                    brightness_dragging,
                    strings,
                    ctx,
                );

                bento_card_frame(
                    col()
                        .key("cc-display-card")
                        .w_full()
                        .h(CC_FULL_CARD_HEIGHT_DIP)
                        .px(12.0)
                        .py(10.0)
                        .gap(7.0)
                        .radius(CC_MODULE_RADIUS_DIP)
                        .continuous_corners()
                        .fill(ctx.card_bg),
                    ctx.dark,
                    false,
                    ctx.reduce_transparency,
                )
                .child(
                    row()
                        .w_full()
                        .h(17.0)
                        .center_y()
                        .child(
                            text(strings.cc_display)
                                .font(TextStyle::new(12.0, 620.0))
                                .color(ctx.primary),
                        )
                        .child(spacer())
                        .child(
                            text(format!("{bright}%"))
                                .key("cc-brightness-label")
                                .font(TextStyle::new(11.5, 560.0).features("'tnum' 1"))
                                .color(ctx.secondary),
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
    })
}

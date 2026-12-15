use rune::{Align, Color, El, Icon, Spring, SurfaceFit, TextStyle, col, el, icon, memo, row, spacer, text};

use crate::colors::{cc_music_gradient, cc_telemetry_divider_color, cc_telemetry_green};
use crate::i18n::UiLocale;
use crate::motion::{GLASS_PRESS_PILL_SCALE, GLASS_PRESS_ROW_SCALE};
use crate::tokens::{
    CC_FOOTER_HEIGHT_DIP, CC_FULL_CARD_HEIGHT_DIP, CC_GAP_DIP, CC_LANG_PAD_DIP,
    CC_LANG_SEGMENT_RADIUS_DIP, CC_LOCALE_PILL_W_DIP, CC_MODULE_RADIUS_DIP,
    CC_TELEMETRY_PILL_W_DIP,
};

use super::super::icons::{MEDIA_NEXT_ICON, MEDIA_PAUSE_ICON, MEDIA_PLAY_ICON, MEDIA_PREV_ICON, MUSIC_NOTE_ICON};
use super::super::model::{ControlCenterState, PopoverContent, PopoverState};
use super::{CcThemeContext, bento_card_frame, palette};

fn render_media_transport_btn(
    key: &'static str,
    label: &'static str,
    glyph: &'static Icon,
    enabled: bool,
    on_press: fn(&mut PopoverState),
    ctx: &CcThemeContext,
) -> El {
    let transport_hover = palette::media_transport_hover(ctx.dark);
    let mut disc = el()
        .key(key)
        .role("button")
        .label(label)
        .size(28.0, 28.0)
        .radius(14.0)
        .fill(Color::TRANSPARENT);
    if enabled && !ctx.lock_other_controls && !ctx.sheet_open {
        disc = disc
            .hover(transport_hover)
            .press(ctx.pill_press)
            .press_scale(if ctx.reduce_motion {
                1.0
            } else {
                GLASS_PRESS_PILL_SCALE
            })
            .press_motion(ctx.press_down_anim, ctx.press_up_anim);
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
                    ctx.primary
                } else {
                    ctx.muted.alpha(0.45)
                })),
        )
}

fn build_media_art_tile(art_px: Option<&rune::Pixels>, dark: bool) -> El {
    if let Some(px) = art_px {
        let rim_color = if dark {
            Color::WHITE.alpha(0.22)
        } else {
            Color::BLACK.alpha(0.10)
        };
        return el()
            .key("cc-media-artwork")
            .size(40.0, 40.0)
            .shrink_by(0.0)
            .radius(10.0)
            .continuous_corners()
            .clip_rounded(10.0)
            .child(
                el().absolute(0.0, 0.0)
                    .size(40.0, 40.0)
                    .pixels_fit(px, SurfaceFit::Fill)
                    .surface_anchor(Align::Center, Align::Center),
            )
            .child(
                el().absolute(0.0, 0.0)
                    .size(40.0, 40.0)
                    .radius(10.0)
                    .continuous_corners()
                    .border(0.75, rim_color),
            );
    }
    let (music_top, music_bot) = cc_music_gradient();
    el().key("cc-media-artwork-fallback")
        .size(40.0, 40.0)
        .shrink_by(0.0)
        .center()
        .radius(10.0)
        .continuous_corners()
        .gradient(music_top, music_bot)
        .border(1.0, Color::WHITE.alpha(0.20))
        .child(icon(&MUSIC_NOTE_ICON, 18.0).color(Color::WHITE.alpha(0.96)))
}

pub(super) fn build_media_card(
    s: &PopoverState,
    cc: &ControlCenterState,
    ctx: &CcThemeContext,
) -> El {
    let strings = cc.locale.strings();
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
    let (art_px, art_hash) = s.cc_media_artwork_texture();

    memo(
        "cc-media-card",
        (
            ctx.tile_ver,
            media_title,
            media_artist,
            art_hash,
            cc.media_is_playing,
            cc.media_can_prev,
            cc.media_can_next,
        ),
        || {
            let art_tile = build_media_art_tile(art_px, ctx.dark);

            let prev_btn = render_media_transport_btn(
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
                ctx,
            );
            let play_pause_btn = render_media_transport_btn(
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
                ctx,
            );
            let next_btn = render_media_transport_btn(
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
                ctx,
            );

            bento_card_frame(
                row()
                    .key("cc-media-card")
                    .w_full()
                    .h(CC_FULL_CARD_HEIGHT_DIP)
                    .px(10.0)
                    .gap(10.0)
                    .center_y()
                    .radius(CC_MODULE_RADIUS_DIP)
                    .continuous_corners()
                    .fill(ctx.card_bg),
                ctx.dark,
                false,
                ctx.reduce_transparency,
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
                            .color(ctx.primary)
                            .truncate(),
                    )
                    .child(
                        text(media_artist)
                            .key("cc-media-artist")
                            .font(TextStyle::new(10.5, 460.0))
                            .color(ctx.muted)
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
    )
}

fn render_telemetry_metric(
    key: &'static str,
    label: &'static str,
    pct: u8,
    bar_color: Color,
    mini_bar_w: f32,
    ctx: &CcThemeContext,
) -> El {
    let clamped = pct.min(100);
    let fill_w = (mini_bar_w * (f32::from(clamped) / 100.0)).clamp(3.0, mini_bar_w);
    col()
        .key(key)
        .w(mini_bar_w)
        .gap(3.0)
        .child(
            row()
                .w_full()
                .center_y()
                .child(
                    text(label)
                        .font(TextStyle::new(10.0, 580.0))
                        .color(ctx.muted),
                )
                .child(spacer())
                .child(
                    text(format!("{clamped}%"))
                        .font(TextStyle::new(10.5, 640.0).features("'tnum' 1"))
                        .color(ctx.primary),
                ),
        )
        .child(
            el().w(mini_bar_w)
                .h(3.5)
                .radius(1.75)
                .fill(palette::telemetry_bar_trough(ctx.dark))
                .child(el().size(fill_w, 3.5).radius(1.75).fill(bar_color)),
        )
}

fn render_locale_segment(
    key: &'static str,
    label: &'static str,
    a11y_label: &'static str,
    target: UiLocale,
    current_locale: UiLocale,
    ctx: &CcThemeContext,
) -> El {
    let seg_active_bg = palette::locale_seg_active_bg(ctx.dark);
    let seg_hover_bg = palette::locale_seg_hover_bg(ctx.dark);
    let active = current_locale == target;
    let mut r = row()
        .key(key)
        .role("button")
        .label(a11y_label)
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
    if !ctx.lock_other_controls && !ctx.sheet_open {
        r = r
            .hover(if active { seg_active_bg } else { seg_hover_bg })
            .press(ctx.pill_press)
            .press_scale(if ctx.reduce_motion {
                1.0
            } else {
                GLASS_PRESS_ROW_SCALE
            })
            .press_motion(ctx.press_down_anim, ctx.press_up_anim);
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
            .font(TextStyle::new(11.0, if active { 650.0 } else { 520.0 }))
            .color(if active { ctx.primary } else { ctx.muted }),
    )
}

pub(super) fn build_footer_row(cc: &ControlCenterState, ctx: &CcThemeContext) -> El {
    let strings = cc.locale.strings();
    memo(
        "cc-footer-row",
        (ctx.tile_ver, cc.cpu_percent, cc.memory_percent),
        || {
            let mini_bar_w = (CC_TELEMETRY_PILL_W_DIP - 18.0 - 17.0) * 0.5;
            let telemetry_pill = bento_card_frame(
                row()
                    .key("cc-telemetry-row")
                    .w(CC_TELEMETRY_PILL_W_DIP)
                    .h(CC_FOOTER_HEIGHT_DIP)
                    .px(9.0)
                    .gap(8.0)
                    .center_y()
                    .radius(CC_MODULE_RADIUS_DIP)
                    .continuous_corners()
                    .fill(ctx.card_bg),
                ctx.dark,
                false,
                ctx.reduce_transparency,
            )
            .child(render_telemetry_metric(
                "cc-cpu-badge",
                strings.cc_cpu,
                cc.cpu_percent,
                cc_telemetry_green(),
                mini_bar_w,
                ctx,
            ))
            .child(
                el().size(1.0, 16.0)
                    .fill(cc_telemetry_divider_color(ctx.dark)),
            )
            .child(render_telemetry_metric(
                "cc-mem-badge",
                strings.cc_mem,
                cc.memory_percent,
                ctx.medallion_blue,
                mini_bar_w,
                ctx,
            ));

            let mut language_pill = bento_card_frame(
                row()
                    .key("cc-locale-switch")
                    .w(CC_LOCALE_PILL_W_DIP)
                    .h(CC_FOOTER_HEIGHT_DIP)
                    .padding(CC_LANG_PAD_DIP)
                    .gap(2.0)
                    .center_y()
                    .radius(CC_MODULE_RADIUS_DIP)
                    .continuous_corners()
                    .fill(ctx.card_bg),
                ctx.dark,
                false,
                ctx.reduce_transparency,
            );
            for &loc in UiLocale::ALL {
                language_pill = language_pill.child(render_locale_segment(
                    loc.cc_segment_key(),
                    loc.short_label(),
                    loc.native_name(),
                    loc,
                    cc.locale,
                    ctx,
                ));
            }

            row()
                .key("cc-footer-row")
                .w_full()
                .h(CC_FOOTER_HEIGHT_DIP)
                .gap(CC_GAP_DIP)
                .center_y()
                .child(telemetry_pill)
                .child(language_pill)
        },
    )
}

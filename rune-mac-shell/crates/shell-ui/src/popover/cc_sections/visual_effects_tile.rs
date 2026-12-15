use rune::{Color, El, Spring, TextStyle, Tx, col, el, icon, memo, row, text};

use crate::colors::{popover_card_press_energize_border, popover_card_press_energize_fill};
use crate::motion::{GLASS_PRESS_CARD_SCALE, SPRING_CC_TOGGLE_FILL};
use crate::tokens::{
    CC_BENTO_COL_W_DIP, CC_MEDALLION_SIZE_DIP, CC_MODULE_RADIUS_DIP, CC_TOGGLE_CARD_HEIGHT_DIP,
    CC_TOGGLE_PAD_X_DIP, CC_TOGGLE_SUBTITLE_FONT_SIZE_DIP, CC_TOGGLE_TITLE_FONT_SIZE_DIP,
};

use super::super::icons::{CC_CHEVRON_RIGHT_ICON, REDUCE_MOTION_ICON};
use super::super::model::{
    ControlCenterSheetKind, ControlCenterState, PopoverContent, PopoverState,
};
use super::{CcThemeContext, bento_card_frame, palette};

pub(super) fn build_reduce_motion_tile(cc: &ControlCenterState, ctx: &CcThemeContext) -> El {
    let strings = cc.locale.strings();
    let active = cc.reduce_motion;
    memo("cc-toggle-reduce-motion", (ctx.tile_ver, active), || {
        let toggle_spring = if ctx.reduce_motion {
            Spring::NONE
        } else {
            SPRING_CC_TOGGLE_FILL
        };
        let interactive = !ctx.lock_other_controls && !ctx.sheet_open;
        let zone_hover = if !interactive {
            Color::TRANSPARENT
        } else if active {
            palette::bento_toggle_active_hover(ctx.dark)
        } else {
            ctx.hover_bg
        };
        let zone_press = if interactive {
            popover_card_press_energize_fill(ctx.dark, active, ctx.reduce_transparency)
        } else {
            Color::TRANSPARENT
        };
        let zone_press_border = if interactive {
            popover_card_press_energize_border(ctx.dark, ctx.reduce_transparency)
        } else {
            Color::TRANSPARENT
        };
        let zone_press_scale = if !interactive || ctx.reduce_motion {
            1.0
        } else {
            GLASS_PRESS_CARD_SCALE
        };

        let toggle_zone = row()
            .key("cc-reduce-motion-toggle-zone")
            .role("button")
            .label(strings.cc_reduce_motion)
            .grow(1.0)
            .min_w(0.0)
            .h_full()
            .pl(CC_TOGGLE_PAD_X_DIP)
            .pr(0.0)
            .gap(6.0)
            .center_y()
            .radius(CC_MODULE_RADIUS_DIP)
            .continuous_corners()
            .hit()
            .hover(zone_hover)
            .press(zone_press)
            .press_border(zone_press_border)
            .press_scale(zone_press_scale)
            .press_motion(ctx.press_down_anim, ctx.press_up_anim)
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
            .child(
                el().size(CC_MEDALLION_SIZE_DIP, CC_MEDALLION_SIZE_DIP)
                    .center()
                    .radius(CC_MEDALLION_SIZE_DIP * 0.5)
                    .fill(if active {
                        ctx.medallion_blue
                    } else {
                        ctx.medallion_off
                    })
                    .motion(toggle_spring)
                    .child(icon(&REDUCE_MOTION_ICON, 14.0).motion(Spring::NONE).color(
                        if active || ctx.dark {
                            Color::WHITE.alpha(0.96)
                        } else {
                            ctx.primary
                        },
                    )),
            )
            .child(
                col()
                    .gap(1.5)
                    .grow(1.0)
                    .min_w(0.0)
                    .child(
                        text(strings.cc_reduce_motion)
                            .motion(Spring::NONE)
                            .font(TextStyle::new(CC_TOGGLE_TITLE_FONT_SIZE_DIP, 620.0))
                            .color(ctx.primary)
                            .truncate(),
                    )
                    .child(
                        text(if active { strings.cc_on } else { strings.cc_off })
                            .motion(Spring::NONE)
                            .font(TextStyle::new(CC_TOGGLE_SUBTITLE_FONT_SIZE_DIP, 480.0))
                            .color(if active { ctx.secondary } else { ctx.muted })
                            .truncate(),
                    ),
            );

        let expand_hover = if interactive {
            ctx.hover_bg
        } else {
            Color::TRANSPARENT
        };
        let expand_btn = row()
            .key("cc-visual-effects-expand")
            .role("button")
            .label(strings.cc_visual_effects_open_aria)
            .size(18.0, 32.0)
            .mr(4.0)
            .center()
            .radius(8.0)
            .continuous_corners()
            .hit()
            .hover(expand_hover)
            .on_press(|state: &mut PopoverState, tx: &mut Tx| {
                if state.active_slider_drag || state.active_floating_sheet.is_some() {
                    return;
                }
                state.open_cc_floating_sheet(ControlCenterSheetKind::VisualEffects, Some(tx));
            })
            .child(
                icon(&CC_CHEVRON_RIGHT_ICON, 12.0)
                    .motion(Spring::NONE)
                    .color(ctx.secondary),
            );

        bento_card_frame(
            row()
                .key("cc-toggle-reduce-motion")
                .w(CC_BENTO_COL_W_DIP)
                .h(CC_TOGGLE_CARD_HEIGHT_DIP)
                .center_y()
                .radius(CC_MODULE_RADIUS_DIP)
                .continuous_corners()
                .fill(if active {
                    ctx.card_active_bg
                } else {
                    ctx.card_bg
                })
                .motion(toggle_spring)
                .child(toggle_zone)
                .child(expand_btn),
            ctx.dark,
            active,
            ctx.reduce_transparency,
        )
    })
}

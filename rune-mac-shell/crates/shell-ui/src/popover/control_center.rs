use macos_kit::materials::apply_magnify_lens;
use macos_kit::theme::{GlassBackdropMode, MacTheme};
use macos_kit::tokens::sizes::CAPSULE_RADIUS_DIP;
use rune::{Anim, Color, El, Shadow, Spring, Transition, Tx, col, el, row};

use crate::colors::{
    apply_bento_card_border, cc_medallion_blue, cc_medallion_inactive, cc_pill_press_energize_fill,
    fg_muted, fg_primary, fg_secondary, popover_card_active_fill_accessible,
    popover_card_fill_accessible, popover_hover_fill,
};
use crate::i18n::UiLocale;
use crate::motion::{SPRING_CC_SLIDER_THUMB, ShellMotionProfile, cc_press_motion_pair};
use crate::tokens::{
    CC_BENTO_ROW1_HEIGHT_DIP, CC_FLOATING_SHEET_SCRIM_ALPHA, CC_GAP_DIP, CC_PAD_DIP,
    POPOVER_CORNER_RADIUS_DIP,
};

use super::model::{
    CC_SLIDER_LENS_H_DIP, CC_SLIDER_LENS_W_DIP, CC_SLIDER_THUMB_REST_H_DIP,
    CC_SLIDER_THUMB_REST_W_DIP, ControlCenterSliderKind, ControlCenterState, PopoverState,
};

#[path = "cc_sections/connectivity_and_toggles.rs"]
mod connectivity_and_toggles;
#[path = "cc_sections/floating_sheet.rs"]
mod floating_sheet;
#[path = "cc_sections/media_and_footer.rs"]
mod media_and_footer;
#[path = "cc_sections/sliders.rs"]
mod sliders;
#[path = "cc_sections/visual_effects_tile.rs"]
mod visual_effects_tile;

const CC_PULL_SPRING: Spring = Spring::new(0.12, 0.0);

#[inline]
pub(super) fn f32_bits(v: f32) -> u32 {
    if v == 0.0 { 0 } else { v.to_bits() }
}

#[inline]
pub(super) fn cc_pull_motion(reduce_motion: bool) -> Spring {
    if reduce_motion {
        Spring::NONE
    } else {
        CC_PULL_SPRING
    }
}

#[inline]
pub(super) fn bento_card_frame(
    card: El,
    dark: bool,
    active: bool,
    reduce_transparency: bool,
) -> El {
    apply_bento_card_border(card, dark, active, reduce_transparency)
}

mod palette {
    use rune::Color;

    use crate::colors::srgb_rgba;

    #[inline]
    pub(super) fn circle_hover_inactive_fill(dark: bool) -> Color {
        if dark {
            Color::WHITE.alpha(0.24)
        } else {
            srgb_rgba(0, 0, 0, 0.16)
        }
    }

    #[inline]
    pub(super) fn circle_hover_border(dark: bool) -> Color {
        if dark {
            Color::WHITE.alpha(0.42)
        } else {
            srgb_rgba(0, 0, 0, 0.22)
        }
    }

    #[inline]
    pub(super) fn connectivity_pull_bg(dark: bool, pull_frac: f32) -> Color {
        if dark {
            Color::WHITE.alpha(0.11 + 0.07 * pull_frac)
        } else {
            srgb_rgba(0, 0, 0, 0.07 + 0.05 * pull_frac)
        }
    }

    #[inline]
    pub(super) fn bento_toggle_active_hover(dark: bool) -> Color {
        if dark {
            Color::WHITE.alpha(0.19)
        } else {
            srgb_rgba(0, 0, 0, 0.13)
        }
    }

    #[inline]
    pub(super) fn media_transport_hover(dark: bool) -> Color {
        if dark {
            Color::WHITE.alpha(0.15)
        } else {
            srgb_rgba(0, 0, 0, 0.10)
        }
    }

    #[inline]
    pub(super) fn telemetry_bar_trough(dark: bool) -> Color {
        if dark {
            Color::WHITE.alpha(0.12)
        } else {
            srgb_rgba(0, 0, 0, 0.10)
        }
    }

    #[inline]
    pub(super) fn locale_seg_active_bg(dark: bool) -> Color {
        if dark {
            Color::WHITE.alpha(0.22)
        } else {
            srgb_rgba(0, 0, 0, 0.12)
        }
    }

    #[inline]
    pub(super) fn locale_seg_hover_bg(dark: bool) -> Color {
        if dark {
            Color::WHITE.alpha(0.10)
        } else {
            srgb_rgba(0, 0, 0, 0.06)
        }
    }

    /// Tier-3 Liquid Glass floating sheet fill (`blur = 36px`, dark `0.88..0.90` / light `0.91..0.93`;
    /// near-solid matte `>= 0.98` when `reduce_transparency` is active).
    #[inline]
    pub(super) fn floating_sheet_gradient(dark: bool, reduce_transparency: bool) -> (Color, Color) {
        if reduce_transparency {
            if dark {
                (srgb_rgba(30, 32, 40, 0.98), srgb_rgba(24, 26, 34, 0.99))
            } else {
                (srgb_rgba(248, 249, 253, 0.99), srgb_rgba(240, 242, 248, 0.99))
            }
        } else if dark {
            (srgb_rgba(38, 41, 53, 0.91), srgb_rgba(26, 28, 38, 0.94))
        } else {
            (srgb_rgba(250, 251, 255, 0.93), srgb_rgba(242, 244, 250, 0.95))
        }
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
    pub(super) fn emerald() -> Color {
        srgb_rgba(48, 209, 88, 1.0)
    }

    #[inline]
    pub(super) fn sheet_grabber_bg(dark: bool) -> Color {
        if dark {
            Color::WHITE.alpha(0.32)
        } else {
            srgb_rgba(0, 0, 0, 0.22)
        }
    }

    #[inline]
    pub(super) fn sheet_seg_trough(dark: bool) -> Color {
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
}

pub(super) struct CcThemeContext {
    pub(super) dark: bool,
    pub(super) reduce_transparency: bool,
    pub(super) reduce_motion: bool,
    pub(super) lock_other_controls: bool,
    pub(super) active_slider_target: Option<ControlCenterSliderKind>,
    pub(super) sheet_open: bool,
    pub(super) primary: Color,
    pub(super) secondary: Color,
    pub(super) muted: Color,
    pub(super) card_bg: Color,
    pub(super) card_active_bg: Color,
    pub(super) hover_bg: Color,
    pub(super) medallion_blue: Color,
    pub(super) medallion_off: Color,
    pub(super) press_down_anim: Anim,
    pub(super) press_up_anim: Anim,
    pub(super) pill_press: Color,
    pub(super) tile_ver: (bool, bool, bool, UiLocale, bool, bool),
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_cc_slider_thumb(
    key: &'static str,
    center_x: f32,
    track_w: f32,
    track_h: f32,
    is_dragging: bool,
    thumb_color: Color,
    dark: bool,
    reduce_transparency: bool,
    reduce_motion: bool,
) -> El {
    let thumb_motion = if reduce_motion {
        Spring::NONE
    } else {
        SPRING_CC_SLIDER_THUMB
    };
    if is_dragging {
        let w = CC_SLIDER_LENS_W_DIP;
        let h = CC_SLIDER_LENS_H_DIP;
        let x = (center_x - w * 0.5).clamp(-2.0, (track_w - w + 2.0).max(-2.0));
        let y = (track_h - h) * 0.5;
        if reduce_transparency {
            let rim = if dark {
                Color::BLACK.alpha(0.38)
            } else {
                Color::BLACK.alpha(0.28)
            };
            return el()
                .key(key)
                .absolute(x, y)
                .size(w, h)
                .motion(thumb_motion)
                .radius(h * 0.5)
                .continuous_corners()
                .fill(thumb_color)
                .border(1.0, rim)
                .box_shadow(Shadow::core_animation(
                    0.0,
                    2.0,
                    6.0,
                    Color::BLACK.alpha(0.32),
                ));
        }
        let lens_theme = MacTheme {
            dark,
            reduce_transparency,
            reduce_motion,
            backdrop_mode: GlassBackdropMode::InWindowBlur,
            ..MacTheme::default()
        };
        apply_magnify_lens(
            el().key(key).absolute(x, y).size(w, h).motion(thumb_motion),
            &lens_theme,
            CAPSULE_RADIUS_DIP,
            1.0,
            true,
        )
    } else {
        let w = CC_SLIDER_THUMB_REST_W_DIP;
        let h = CC_SLIDER_THUMB_REST_H_DIP;
        let x = (center_x - w * 0.5).clamp(2.0, (track_w - w - 2.0).max(2.0));
        let y = (track_h - h) * 0.5;
        let border_color = if reduce_transparency {
            if dark {
                Color::BLACK.alpha(0.35)
            } else {
                Color::BLACK.alpha(0.24)
            }
        } else {
            Color::BLACK.alpha(0.10)
        };
        el().key(key)
            .absolute(x, y)
            .size(w, h)
            .motion(thumb_motion)
            .radius(h * 0.5)
            .continuous_corners()
            .fill(thumb_color)
            .border(0.5, border_color)
            .box_shadow(Shadow::core_animation(
                0.0,
                1.0,
                3.0,
                Color::BLACK.alpha(0.30),
            ))
    }
}

pub(super) fn control_center_body(
    s: &PopoverState,
    cc: &ControlCenterState,
    dark: bool,
    scale: f32,
    reduce_transparency: bool,
    motion_profile: ShellMotionProfile,
) -> El {
    let lock_other_controls = s.active_slider_drag;
    let sheet_open = s.active_floating_sheet.is_some();
    let sheet_progress = s.sheet_anim.pos.clamp(0.0, 1.05);
    let sheet_visible = s.sheet_render_kind.is_some() && (sheet_open || sheet_progress > 0.002);
    let reduce_motion = motion_profile.reduce_motion;
    let (press_down_anim, press_up_anim) = cc_press_motion_pair(motion_profile);

    let ctx = CcThemeContext {
        dark,
        reduce_transparency,
        reduce_motion,
        lock_other_controls,
        active_slider_target: s.active_slider_target,
        sheet_open,
        primary: fg_primary(dark),
        secondary: fg_secondary(dark),
        muted: fg_muted(dark),
        card_bg: popover_card_fill_accessible(dark, reduce_transparency),
        card_active_bg: popover_card_active_fill_accessible(dark, reduce_transparency),
        hover_bg: popover_hover_fill(dark),
        medallion_blue: cc_medallion_blue(),
        medallion_off: cc_medallion_inactive(dark),
        press_down_anim,
        press_up_anim,
        pill_press: cc_pill_press_energize_fill(dark, reduce_transparency),
        tile_ver: (
            dark,
            reduce_transparency,
            reduce_motion,
            cc.locale,
            lock_other_controls,
            sheet_open,
        ),
    };

    let connectivity_card = connectivity_and_toggles::build_connectivity_card(s, cc, &ctx);
    let right_toggles_col = connectivity_and_toggles::build_right_toggles_col(cc, &ctx);
    let bento_row1 = row()
        .key("cc-bento-row1")
        .w_full()
        .h(CC_BENTO_ROW1_HEIGHT_DIP)
        .gap(CC_GAP_DIP)
        .child(connectivity_card)
        .child(right_toggles_col);
    let bento_row2 = connectivity_and_toggles::build_bento_row2(cc, &ctx);
    let night_light_row = connectivity_and_toggles::build_night_light_row(s, cc, &ctx);
    let sound_card = sliders::build_sound_card(s, cc, &ctx);
    let display_card = sliders::build_display_card(cc, &ctx);
    let media_card = media_and_footer::build_media_card(s, cc, &ctx);
    let footer_row = media_and_footer::build_footer_row(cc, &ctx);

    // Layer 0 — Bento grid stays crisp at `1.0` scale behind the dimmed depth scrim so
    // `popover_poll` never triggers Rune's `STATIC_SCALE_SETTLE` / `pixel_snap` 166 Hz loop.
    let mut bento_grid = col()
        .key("popover-control-center")
        .w_full()
        .h_full()
        .padding(CC_PAD_DIP)
        .gap(CC_GAP_DIP)
        .motion(Spring::NONE)
        .child(bento_row1)
        .child(bento_row2)
        .children(night_light_row)
        .children(display_card)
        .child(sound_card)
        .child(media_card)
        .child(footer_row);
    if sheet_open {
        bento_grid = bento_grid.inert();
    }

    let mut host = el()
        .key("popover-control-center-host")
        .w_full()
        .h_full()
        .instant_entrances()
        .child(bento_grid);

    if sheet_visible
        && let Some(kind) = s.sheet_render_kind
    {
        let p_clamped = sheet_progress.clamp(0.0, 1.0);
        // Layer 1 — Dimmed depth scrim (`rgba(0, 0, 0, 0.40)`). Clicking outside collapses sheet.
        let scrim = el()
            .key("cc-sheet-scrim")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .radius(POPOVER_CORNER_RADIUS_DIP)
            .continuous_corners()
            .fill(Color::BLACK.alpha(CC_FLOATING_SHEET_SCRIM_ALPHA * p_clamped))
            .motion(Spring::NONE)
            .transition(Transition::none())
            .hit()
            .on_background_press(|state: &mut PopoverState, tx: &mut Tx| {
                state.close_cc_floating_sheet(Some(tx));
            });

        // Layer 2 — Independent Liquid Glass Morphing Floating Sheet (`306 DIP`, `r = 22 DIP`).
        let floating_sheet = floating_sheet::build_cc_floating_sheet(
            s,
            cc,
            kind,
            sheet_progress,
            dark,
            scale,
            reduce_transparency,
            motion_profile,
        );

        host = host.child(scrim).child(floating_sheet);
    }

    host
}

use rune::{Color, El, Shadow, TextStyle, col, el, row, text};

use crate::appearance::{GlassEffectStyle, WindowAnimationStyle};
use crate::colors::{fg_muted, fg_primary};
use crate::i18n::I18nStrings;

use super::super::model::{ControlCenterState, PopoverContent, PopoverState};
use super::palette;

struct SegmentItem<T: Copy> {
    key: &'static str,
    label: &'static str,
    value: T,
}

#[derive(Clone, Copy)]
struct VisualEffectsTheme {
    dark: bool,
    reduce_transparency: bool,
    item_card_bg: Color,
    hover_bg: Color,
    medallion_blue: Color,
    primary: Color,
    muted: Color,
}

fn render_switch_pill(checked: bool, medallion_blue: Color, dark: bool) -> El {
    let w = 34.0_f32;
    let h = 20.0_f32;
    let knob = 16.0_f32;
    let track_fill = if checked {
        medallion_blue
    } else if dark {
        Color::WHITE.alpha(0.18)
    } else {
        Color::BLACK.alpha(0.16)
    };
    let knob_x = if checked { w - knob - 2.0 } else { 2.0 };
    el().size(w, h)
        .radius(h * 0.5)
        .fill(track_fill)
        .border(1.0, Color::WHITE.alpha(if dark { 0.12 } else { 0.22 }))
        .child(
            el().absolute(knob_x, 2.0)
                .size(knob, knob)
                .radius(knob * 0.5)
                .fill(Color::WHITE),
        )
}

#[allow(clippy::too_many_arguments)]
fn render_segmented_group<T: Copy + PartialEq + 'static>(
    card_key: &'static str,
    title: &'static str,
    is_selected: impl Fn(T) -> bool,
    items: &[SegmentItem<T>],
    dimmed: bool,
    theme: VisualEffectsTheme,
    on_select: fn(&mut PopoverState, T),
) -> El {
    let (dark, reduce_transparency) = (theme.dark, theme.reduce_transparency);
    let card_bg = palette::item_card_bg(dark, reduce_transparency);
    let seg_trough = if reduce_transparency && !dark {
        Color::BLACK.alpha(0.09)
    } else {
        palette::seg_trough(dark)
    };
    let seg_active = if dark {
        Color::WHITE.alpha(if reduce_transparency { 0.28 } else { 0.20 })
    } else {
        Color::WHITE.alpha(if reduce_transparency { 1.0 } else { 0.96 })
    };
    let font_size = if items.len() >= 4 { 10.0 } else { 10.8 };
    let pad_x = if items.len() >= 4 { 1.5 } else { 3.0 };

    let mut seg_row = row()
        .key(format!("{card_key}-trough"))
        .w_full()
        .h(28.0)
        .padding(2.5)
        .gap(if items.len() >= 4 { 1.5 } else { 2.0 })
        .radius(8.5)
        .continuous_corners()
        .fill(seg_trough)
        .border(1.0, Color::WHITE.alpha(if dark { 0.08 } else { 0.14 }));

    for item in items {
        let active = is_selected(item.value);
        let val = item.value;
        let mut tab = row()
            .key(item.key)
            .role("radio")
            .label(item.label)
            .grow(1.0)
            .min_w(0.0)
            .h_full()
            .px(pad_x)
            .center()
            .radius(6.5)
            .continuous_corners()
            .fill(if active { seg_active } else { Color::TRANSPARENT })
            .hit()
            .hover(if active { seg_active } else { theme.hover_bg })
            .on_press(move |state: &mut PopoverState| {
                on_select(state, val);
            });
        if active && reduce_transparency {
            tab = tab.border(
                1.0,
                if dark {
                    Color::WHITE.alpha(0.24)
                } else {
                    Color::BLACK.alpha(0.14)
                },
            );
        } else if active && !dark {
            tab = tab.box_shadow(Shadow::core_animation(
                0.0,
                1.0,
                2.5,
                Color::BLACK.alpha(0.10),
            ));
        }
        seg_row = seg_row.child(
            tab.child(
                text(item.label)
                    .font(TextStyle::new(font_size, if active { 640.0 } else { 520.0 }))
                    .color(if active { theme.primary } else { theme.muted })
                    .truncate(),
            ),
        );
    }

    let mut card = col()
        .key(card_key)
        .w_full()
        .px(9.0)
        .py(7.0)
        .gap(5.0)
        .radius(10.0)
        .continuous_corners()
        .fill(card_bg)
        .child(
            text(title)
                .font(TextStyle::new(11.0, 560.0))
                .color(theme.muted)
                .truncate(),
        )
        .child(seg_row);
    if dimmed {
        card = card.opacity(0.50);
    }
    card
}

fn render_toggle_row(
    key: &'static str,
    label: &'static str,
    checked: bool,
    theme: VisualEffectsTheme,
    on_toggle: fn(&mut PopoverState),
) -> El {
    let row_bg = if checked && !theme.reduce_transparency {
        theme.item_card_bg
    } else {
        palette::item_card_bg(theme.dark, theme.reduce_transparency)
    };
    row()
        .key(key)
        .role("switch")
        .label(label)
        .w_full()
        .h(36.0)
        .px(10.0)
        .gap(8.0)
        .center_y()
        .radius(10.0)
        .continuous_corners()
        .fill(row_bg)
        .hover(theme.hover_bg)
        .hit()
        .on_press(on_toggle)
        .child(
            text(label)
                .font(TextStyle::new(11.8, 540.0))
                .color(if checked { theme.primary } else { theme.muted })
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
        .child(render_switch_pill(checked, theme.medallion_blue, theme.dark))
}

fn render_window_anim_card(
    cc: &ControlCenterState,
    strings: &I18nStrings,
    theme: VisualEffectsTheme,
) -> El {
    let anim_items = [
        SegmentItem {
            key: "cc-ve-anim-genie",
            label: strings.cc_anim_genie,
            value: WindowAnimationStyle::Genie,
        },
        SegmentItem {
            key: "cc-ve-anim-scale",
            label: strings.cc_anim_scale,
            value: WindowAnimationStyle::Scale,
        },
        SegmentItem {
            key: "cc-ve-anim-fade",
            label: strings.cc_anim_fade,
            value: WindowAnimationStyle::Fade,
        },
        SegmentItem {
            key: "cc-ve-anim-off",
            label: strings.cc_anim_off,
            value: WindowAnimationStyle::Off,
        },
    ];
    render_segmented_group(
        "cc-ve-anim-style",
        strings.cc_window_animation_heading,
        |v| v == cc.window_animation_style,
        &anim_items,
        false,
        theme,
        |state, val| {
            if let PopoverContent::ControlCenter(inner) = &mut state.content {
                inner.window_animation_style = val;
            }
            if let Some(ref cb) = state.callbacks.on_set_window_animation_style {
                cb(val);
            }
        },
    )
}

fn render_glass_style_card(
    cc: &ControlCenterState,
    strings: &I18nStrings,
    theme: VisualEffectsTheme,
) -> El {
    let glass_items = [
        SegmentItem {
            key: "cc-ve-glass-liquid",
            label: strings.cc_glass_liquid,
            value: GlassEffectStyle::LiquidGlass,
        },
        SegmentItem {
            key: "cc-ve-glass-light",
            label: strings.cc_glass_light_blur,
            value: GlassEffectStyle::LightBlur,
        },
        SegmentItem {
            key: "cc-ve-glass-translucent",
            label: strings.cc_glass_translucent,
            value: GlassEffectStyle::Translucent,
        },
        SegmentItem {
            key: "cc-ve-glass-solid",
            label: strings.cc_glass_solid,
            value: GlassEffectStyle::Solid,
        },
    ];
    render_segmented_group(
        "cc-ve-glass-style",
        strings.cc_glass_effect_heading,
        |v| v == cc.glass_effect_style,
        &glass_items,
        false,
        theme,
        |state, val| {
            if let PopoverContent::ControlCenter(inner) = &mut state.content {
                inner.glass_effect_style = val;
            }
            state.set_glass_effect_style(val);
            if let Some(ref cb) = state.callbacks.on_set_glass_effect_style {
                cb(val);
            }
        },
    )
}

fn render_blur_strength_card(
    cc: &ControlCenterState,
    strings: &I18nStrings,
    theme: VisualEffectsTheme,
) -> El {
    let blur_items = [
        SegmentItem {
            key: "cc-ve-blur-low",
            label: strings.cc_blur_low,
            value: 60_u32,
        },
        SegmentItem {
            key: "cc-ve-blur-medium",
            label: strings.cc_blur_medium,
            value: 100_u32,
        },
        SegmentItem {
            key: "cc-ve-blur-high",
            label: strings.cc_blur_high,
            value: 140_u32,
        },
    ];
    let strength = cc.glass_blur_strength;
    let blur_inactive = matches!(
        cc.glass_effect_style,
        GlassEffectStyle::Translucent | GlassEffectStyle::Solid
    );
    render_segmented_group(
        "cc-ve-blur-strength",
        strings.cc_blur_strength_heading,
        |v| match v {
            60 => strength <= 75,
            100 => (76..=120).contains(&strength),
            _ => strength > 120,
        },
        &blur_items,
        blur_inactive,
        theme,
        |state, val| {
            if let PopoverContent::ControlCenter(inner) = &mut state.content {
                inner.glass_blur_strength = val;
            }
            if let Some(ref cb) = state.callbacks.on_set_glass_blur_strength {
                cb(val);
            }
        },
    )
}

pub(in crate::popover) fn build_visual_effects_sheet_content(
    cc: &ControlCenterState,
    dark: bool,
    item_card_bg: Color,
    hover_bg: Color,
    medallion_blue: Color,
    reduce_transparency: bool,
) -> El {
    let strings: &I18nStrings = cc.locale.strings();
    let theme = VisualEffectsTheme {
        dark,
        reduce_transparency,
        item_card_bg,
        hover_bg,
        medallion_blue,
        primary: fg_primary(dark),
        muted: fg_muted(dark),
    };

    let anim_card = render_window_anim_card(cc, strings, theme);
    let glass_card = render_glass_style_card(cc, strings, theme);
    let blur_card = render_blur_strength_card(cc, strings, theme);

    let reduce_motion_row = render_toggle_row(
        "cc-ve-opt-reduce-motion",
        strings.cc_reduce_motion,
        cc.reduce_motion,
        theme,
        |state| {
            if let PopoverContent::ControlCenter(inner) = &mut state.content {
                inner.reduce_motion = !inner.reduce_motion;
                state.reduce_motion = inner.reduce_motion;
            }
            if let Some(ref cb) = state.callbacks.on_toggle_reduce_motion {
                cb();
            }
        },
    );

    let dock_magnify_row = render_toggle_row(
        "cc-ve-opt-dock-magnify",
        strings.cc_dock_magnify,
        cc.dock_magnify_enabled,
        theme,
        |state| {
            if let PopoverContent::ControlCenter(inner) = &mut state.content {
                inner.dock_magnify_enabled = !inner.dock_magnify_enabled;
            }
            if let Some(ref cb) = state.callbacks.on_toggle_dock_magnify {
                cb();
            }
        },
    );

    col()
        .key("cc-visual-effects-sheet-body")
        .w_full()
        .gap(5.0)
        .child(anim_card)
        .child(glass_card)
        .child(blur_card)
        .child(reduce_motion_row)
        .child(dock_magnify_row)
}

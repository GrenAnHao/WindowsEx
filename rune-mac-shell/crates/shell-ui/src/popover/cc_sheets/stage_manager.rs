use rune::{Color, El, Shadow, TextStyle, col, el, row, text};

use crate::colors::{fg_muted, fg_primary};
use crate::i18n::I18nStrings;
use crate::{StageAnimMode, StageSpringPreset};

use super::super::model::{ControlCenterState, PopoverContent, PopoverState, StageManagerCcState};
use super::palette;

struct StageSwitchRowSpec {
    key: &'static str,
    label: &'static str,
    checked: bool,
    apply_local: fn(&mut StageManagerCcState),
    get_cb: fn(&PopoverState) -> Option<crate::popover::PopoverSimpleCallback>,
}

struct SegmentItem<T: Copy> {
    key: &'static str,
    label: &'static str,
    value: T,
}

#[derive(Clone, Copy)]
struct StageSheetTheme {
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

fn render_segmented_group_card<T: Copy + PartialEq + 'static>(
    card_key: &'static str,
    title: &'static str,
    selected: T,
    items: [SegmentItem<T>; 3],
    theme: StageSheetTheme,
    apply_local: fn(&mut StageManagerCcState, T),
    emit_cb: fn(&PopoverState, T),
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

    let mut seg_row = row()
        .key(format!("{card_key}-trough"))
        .w_full()
        .h(28.0)
        .padding(2.5)
        .gap(2.0)
        .radius(8.5)
        .continuous_corners()
        .fill(seg_trough)
        .border(1.0, Color::WHITE.alpha(if dark { 0.08 } else { 0.14 }));

    for item in items {
        let active = selected == item.value;
        let val = item.value;
        let mut tab = row()
            .key(item.key)
            .role("radio")
            .label(item.label)
            .grow(1.0)
            .min_w(0.0)
            .h_full()
            .px(3.0)
            .center()
            .radius(6.5)
            .continuous_corners()
            .fill(if active { seg_active } else { Color::TRANSPARENT })
            .hit()
            .hover(if active { seg_active } else { theme.hover_bg })
            .on_press(move |state: &mut PopoverState| {
                if let PopoverContent::ControlCenter(inner) = &mut state.content
                    && let Some(ref mut cfg) = inner.stage_manager
                {
                    apply_local(cfg, val);
                }
                emit_cb(state, val);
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
                    .font(TextStyle::new(10.8, if active { 640.0 } else { 520.0 }))
                    .color(if active { theme.primary } else { theme.muted })
                    .truncate(),
            ),
        );
    }

    col()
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
        .child(seg_row)
}

fn render_anim_mode_card(
    sm: &StageManagerCcState,
    strings: &I18nStrings,
    theme: StageSheetTheme,
) -> El {
    render_segmented_group_card(
        "cc-sm-anim-mode",
        strings.cc_stage_anim_mode,
        sm.anim_mode,
        [
            SegmentItem {
                key: "cc-sm-anim-native",
                label: strings.cc_stage_anim_native,
                value: StageAnimMode::Native,
            },
            SegmentItem {
                key: "cc-sm-anim-strip",
                label: strings.cc_stage_anim_strip,
                value: StageAnimMode::Strip,
            },
            SegmentItem {
                key: "cc-sm-anim-arc",
                label: strings.cc_stage_anim_arc,
                value: StageAnimMode::Arc,
            },
        ],
        theme,
        |cfg, v| cfg.anim_mode = v,
        |st, v| {
            if let Some(ref cb) = st.callbacks.on_set_stage_anim_mode {
                cb(v);
            }
        },
    )
}

fn render_spring_preset_card(
    sm: &StageManagerCcState,
    strings: &I18nStrings,
    theme: StageSheetTheme,
) -> El {
    render_segmented_group_card(
        "cc-sm-spring-preset",
        strings.cc_stage_spring_preset,
        sm.spring_preset,
        [
            SegmentItem {
                key: "cc-sm-spring-apple",
                label: strings.cc_stage_spring_apple,
                value: StageSpringPreset::Apple,
            },
            SegmentItem {
                key: "cc-sm-spring-bouncy",
                label: strings.cc_stage_spring_bouncy,
                value: StageSpringPreset::Bouncy,
            },
            SegmentItem {
                key: "cc-sm-spring-smooth",
                label: strings.cc_stage_spring_smooth,
                value: StageSpringPreset::Smooth,
            },
        ],
        theme,
        |cfg, v| cfg.spring_preset = v,
        |st, v| {
            if let Some(ref cb) = st.callbacks.on_set_stage_spring_preset {
                cb(v);
            }
        },
    )
}

fn render_switch_row(spec: StageSwitchRowSpec, theme: StageSheetTheme) -> El {
    let apply_local = spec.apply_local;
    let get_cb = spec.get_cb;
    let row_bg = if spec.checked && !theme.reduce_transparency {
        theme.item_card_bg
    } else {
        palette::item_card_bg(theme.dark, theme.reduce_transparency)
    };
    row()
        .key(spec.key)
        .role("switch")
        .label(spec.label)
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
        .on_press(move |state: &mut PopoverState| {
            if let PopoverContent::ControlCenter(inner) = &mut state.content
                && let Some(ref mut cfg) = inner.stage_manager
            {
                apply_local(cfg);
            }
            if let Some(cb) = get_cb(state) {
                cb();
            }
        })
        .child(
            text(spec.label)
                .font(TextStyle::new(11.8, 540.0))
                .color(if spec.checked { theme.primary } else { theme.muted })
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
        .child(render_switch_pill(spec.checked, theme.medallion_blue, theme.dark))
}

pub(in crate::popover) fn build_stage_manager_sheet_content(
    cc: &ControlCenterState,
    dark: bool,
    item_card_bg: Color,
    hover_bg: Color,
    medallion_blue: Color,
    reduce_transparency: bool,
) -> El {
    let strings: &I18nStrings = cc.locale.strings();
    let sm = cc.stage_manager.clone().unwrap_or_default();
    let theme = StageSheetTheme {
        dark,
        reduce_transparency,
        item_card_bg,
        hover_bg,
        medallion_blue,
        primary: fg_primary(dark),
        muted: fg_muted(dark),
    };

    let anim_card = render_anim_mode_card(&sm, strings, theme);
    let spring_card = render_spring_preset_card(&sm, strings, theme);

    let specs = [
        StageSwitchRowSpec {
            key: "cc-sm-opt-sidebar",
            label: strings.cc_stage_show_sidebar,
            checked: sm.show_recent_apps_sidebar,
            apply_local: |cfg| cfg.show_recent_apps_sidebar = !cfg.show_recent_apps_sidebar,
            get_cb: |st| st.callbacks.on_toggle_stage_sidebar.clone(),
        },
        StageSwitchRowSpec {
            key: "cc-sm-opt-wallpaper",
            label: strings.cc_stage_click_wallpaper,
            checked: sm.click_wallpaper_to_reveal_desktop,
            apply_local: |cfg| {
                cfg.click_wallpaper_to_reveal_desktop = !cfg.click_wallpaper_to_reveal_desktop;
            },
            get_cb: |st| st.callbacks.on_toggle_stage_wallpaper_reveal.clone(),
        },
        StageSwitchRowSpec {
            key: "cc-sm-opt-group-app",
            label: strings.cc_stage_group_same_app,
            checked: sm.group_same_app_windows_together,
            apply_local: |cfg| {
                cfg.group_same_app_windows_together = !cfg.group_same_app_windows_together;
            },
            get_cb: |st| st.callbacks.on_toggle_stage_group_same_app.clone(),
        },
        StageSwitchRowSpec {
            key: "cc-sm-opt-force-left",
            label: strings.cc_stage_force_left_all,
            checked: sm.force_left_on_all_monitors,
            apply_local: |cfg| cfg.force_left_on_all_monitors = !cfg.force_left_on_all_monitors,
            get_cb: |st| st.callbacks.on_toggle_stage_force_left_all.clone(),
        },
    ];

    let mut list = col()
        .key("cc-stage-sheet-body")
        .w_full()
        .gap(5.0)
        .child(anim_card)
        .child(spring_card);

    for spec in specs {
        list = list.child(render_switch_row(spec, theme));
    }
    list
}

//! Reusable macOS System Settings card, toggle switch, segmented control, and stepper rows.

use rune::{Color, El, TextStyle, col, el, row, spacer, text};

use crate::colors::{
    accent_blue_for, fg_muted, fg_primary, fg_secondary, popover_hover_fill, settings_card_border,
    settings_card_divider, settings_card_fill, settings_control_track_fill, settings_row_hover_fill,
    settings_segment_active_fill, settings_stepper_btn_fill, settings_stepper_btn_hover_fill,
    settings_toggle_off_fill,
};
use crate::tokens::SETTINGS_CARD_CORNER_RADIUS_DIP;

use super::state::SettingsWindowState;

#[derive(Clone, Copy)]
pub(super) struct SettingsTheme {
    pub dark: bool,
    pub reduce_transparency: bool,
    pub primary: Color,
    pub secondary: Color,
    pub muted: Color,
    pub accent: Color,
}

impl SettingsTheme {
    pub fn new(dark: bool, reduce_transparency: bool) -> Self {
        Self {
            dark,
            reduce_transparency,
            primary: fg_primary(dark),
            secondary: fg_secondary(dark),
            muted: fg_muted(dark),
            accent: accent_blue_for(dark),
        }
    }
}

pub(super) struct ToggleRowSpec<'a> {
    pub key: &'a str,
    pub label: &'a str,
    pub hint: Option<&'a str>,
    pub checked: bool,
    pub disabled: bool,
}

pub(super) struct SegmentOption<'a, T: Copy> {
    pub key: &'a str,
    pub label: &'a str,
    pub value: T,
}

pub(super) struct StepperRowSpec<'a> {
    pub key: &'a str,
    pub label: &'a str,
    pub value_text: String,
    pub can_dec: bool,
    pub can_inc: bool,
}

pub(super) struct ActionRowSpec<'a> {
    pub key: &'a str,
    pub label: &'a str,
    pub hint: Option<&'a str>,
    pub button_label: &'a str,
}

/// Renders a rounded macOS grouped section with header title and divider-separated rows.
pub(super) fn settings_section_card(
    key: &str,
    title: &str,
    rows: Vec<El>,
    theme: SettingsTheme,
) -> El {
    let inner_r = (SETTINGS_CARD_CORNER_RADIUS_DIP - 1.0).max(0.0);
    let mut inner_rows = col()
        .key(format!("{key}-card-clip"))
        .w_full()
        .radius(inner_r)
        .continuous_corners()
        .clip_rounded(inner_r);

    let divider_color = settings_card_divider(theme.dark);
    let len = rows.len();
    for (idx, row_el) in rows.into_iter().enumerate() {
        inner_rows = inner_rows.child(row_el);
        if idx + 1 < len {
            inner_rows = inner_rows.child(
                row()
                    .w_full()
                    .px(14.0)
                    .child(el().w_full().h(1.0).fill(divider_color)),
            );
        }
    }

    let card = col()
        .key(format!("{key}-card"))
        .w_full()
        .radius(SETTINGS_CARD_CORNER_RADIUS_DIP)
        .continuous_corners()
        .fill(settings_card_fill(theme.dark, theme.reduce_transparency))
        .border(1.0, settings_card_border(theme.dark))
        .padding(1.0)
        .child(inner_rows);

    col().key(key).w_full().gap(7.0).child(
        text(title)
            .font(TextStyle::new(12.2, 620.0))
            .color(theme.secondary)
            .px(4.0),
    )
    .child(card)
}

fn render_toggle_pill(checked: bool, disabled: bool, theme: SettingsTheme) -> El {
    let w = 36.0_f32;
    let h = 20.0_f32;
    let knob = 16.0_f32;
    let track_fill = if checked {
        theme.accent
    } else {
        settings_toggle_off_fill(theme.dark)
    };
    let knob_x = if checked { w - knob - 2.0 } else { 2.0 };
    el().size(w, h)
        .radius(h * 0.5)
        .fill(if disabled { track_fill.alpha(0.45) } else { track_fill })
        .child(
            el().absolute(knob_x, 2.0)
                .size(knob, knob)
                .radius(knob * 0.5)
                .fill(Color::WHITE.alpha(if disabled { 0.72 } else { 1.0 })),
        )
}

pub(super) fn settings_toggle_row(
    spec: ToggleRowSpec<'_>,
    theme: SettingsTheme,
    on_toggle: fn(&mut SettingsWindowState),
) -> El {
    let mut label_col = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(
            text(spec.label)
                .font(TextStyle::new(13.0, 520.0))
                .color(if spec.disabled {
                    theme.muted
                } else {
                    theme.primary
                })
                .truncate(),
        );
    if let Some(hint) = spec.hint {
        label_col = label_col.child(
            text(hint)
                .font(TextStyle::new(11.0, 440.0))
                .color(theme.muted)
                .wrap(),
        );
    }

    let base = row()
        .key(spec.key)
        .role("switch")
        .label(spec.label)
        .w_full()
        .min_h(if spec.hint.is_some() { 52.0 } else { 42.0 })
        .px(14.0)
        .py(8.0)
        .gap(12.0)
        .center_y()
        .child(label_col)
        .child(render_toggle_pill(spec.checked, spec.disabled, theme));

    if spec.disabled {
        base
    } else {
        base.hover(settings_row_hover_fill(theme.dark))
            .hit()
            .on_press(on_toggle)
    }
}

pub(super) fn settings_segmented_row<T: Copy + PartialEq + 'static>(
    key: &str,
    label: &str,
    active_val: T,
    options: &[SegmentOption<'_, T>],
    theme: SettingsTheme,
    on_select: fn(&mut SettingsWindowState, T),
) -> El {
    let seg_active = settings_segment_active_fill(theme.dark);
    let hover = popover_hover_fill(theme.dark);
    let mut bar = row()
        .padding(2.0)
        .gap(2.0)
        .radius(8.0)
        .continuous_corners()
        .fill(settings_control_track_fill(theme.dark));

    for opt in options {
        let val = opt.value;
        let selected = active_val == val;
        let mut chip = row()
            .key(opt.key)
            .role("button")
            .label(opt.label)
            .h(24.0)
            .px(10.0)
            .center()
            .radius(6.0)
            .continuous_corners()
            .hit()
            .on_press(move |s: &mut SettingsWindowState| on_select(s, val));
        chip = if selected {
            chip.fill(seg_active)
        } else {
            chip.hover(hover)
        };
        chip = chip.child(
            text(opt.label)
                .font(TextStyle::new(11.6, if selected { 620.0 } else { 480.0 }))
                .color(if selected { theme.primary } else { theme.secondary }),
        );
        bar = bar.child(chip);
    }

    row()
        .key(key)
        .w_full()
        .min_h(44.0)
        .px(14.0)
        .py(8.0)
        .gap(10.0)
        .center_y()
        .child(
            text(label)
                .font(TextStyle::new(13.0, 520.0))
                .color(theme.primary)
                .truncate(),
        )
        .child(spacer())
        .child(bar)
}

fn stepper_button(
    key: &str,
    symbol: &'static str,
    enabled: bool,
    theme: SettingsTheme,
    on_press: fn(&mut SettingsWindowState),
) -> El {
    let mut btn = row()
        .key(key)
        .role("button")
        .label(symbol)
        .size(26.0, 24.0)
        .center()
        .radius(6.0)
        .continuous_corners()
        .fill(settings_stepper_btn_fill(theme.dark, enabled))
        .border(1.0, settings_card_border(theme.dark));
    if enabled {
        btn = btn
            .hover(settings_stepper_btn_hover_fill(theme.dark))
            .hit()
            .on_press(on_press);
    }
    btn.child(
        text(symbol)
            .font(TextStyle::new(14.0, 600.0))
            .color(if enabled { theme.primary } else { theme.muted }),
    )
}

pub(super) fn settings_stepper_row(
    spec: StepperRowSpec<'_>,
    theme: SettingsTheme,
    on_dec: fn(&mut SettingsWindowState),
    on_inc: fn(&mut SettingsWindowState),
) -> El {
    let dec_key = format!("{}-dec", spec.key);
    let inc_key = format!("{}-inc", spec.key);
    let controls = row()
        .gap(6.0)
        .center_y()
        .child(stepper_button(&dec_key, "-", spec.can_dec, theme, on_dec))
        .child(
            row()
                .min_w(54.0)
                .h(24.0)
                .px(8.0)
                .center()
                .radius(6.0)
                .fill(settings_control_track_fill(theme.dark))
                .child(
                    text(spec.value_text)
                        .font(TextStyle::new(12.2, 600.0))
                        .color(theme.primary),
                ),
        )
        .child(stepper_button(&inc_key, "+", spec.can_inc, theme, on_inc));

    row()
        .key(spec.key)
        .w_full()
        .min_h(44.0)
        .px(14.0)
        .py(8.0)
        .gap(12.0)
        .center_y()
        .child(
            text(spec.label)
                .font(TextStyle::new(13.0, 520.0))
                .color(theme.primary)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
        .child(controls)
}

pub(super) fn settings_note_row(key: &str, note: &str, theme: SettingsTheme) -> El {
    row().key(key).w_full().px(14.0).py(10.0).child(
        text(note)
            .font(TextStyle::new(11.6, 460.0))
            .color(theme.muted)
            .wrap(),
    )
}

pub(super) fn settings_action_row(
    spec: ActionRowSpec<'_>,
    theme: SettingsTheme,
    on_press: fn(&mut SettingsWindowState),
) -> El {
    let mut label_col = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(
            text(spec.label)
                .font(TextStyle::new(13.0, 520.0))
                .color(theme.primary)
                .truncate(),
        );
    if let Some(hint) = spec.hint {
        label_col = label_col.child(
            text(hint)
                .font(TextStyle::new(11.0, 440.0))
                .color(theme.muted)
                .wrap(),
        );
    }

    let btn_key = format!("{}-btn", spec.key);
    let btn = row()
        .key(btn_key)
        .role("button")
        .label(spec.button_label)
        .h(28.0)
        .px(12.0)
        .center()
        .radius(7.0)
        .continuous_corners()
        .fill(settings_stepper_btn_fill(theme.dark, true))
        .hover(settings_stepper_btn_hover_fill(theme.dark))
        .border(1.0, settings_card_border(theme.dark))
        .hit()
        .on_press(on_press)
        .child(
            text(spec.button_label)
                .font(TextStyle::new(12.2, 580.0))
                .color(theme.primary),
        );

    row()
        .key(spec.key)
        .w_full()
        .min_h(if spec.hint.is_some() { 52.0 } else { 42.0 })
        .px(14.0)
        .py(8.0)
        .gap(12.0)
        .center_y()
        .child(label_col)
        .child(btn)
}

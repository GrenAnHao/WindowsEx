//! Segmented controls, pop-up/pull-down menus, steppers, color wells/wheel, and image well.

use macos_kit::ControlState;
use macos_kit::controls::{
    BadgeStyle, ColorWellStyle, MacBadge, MacColorWell, MacColorWheel, MacImageWell,
    MacPopUpButton, MacPullDownButton, MacSegmentedControl, MacStepper, SegmentedMode,
    StepperLayout,
};
use macos_kit::icons::MacIcon;
use macos_kit::tokens::colors::MacAccent;
use macos_kit::tokens::typography::{MacTextRole, MacTypography};
use rune::{El, col, row, text};

use crate::state::StudioState;

const POPUP_OPTIONS: [&str; 4] = ["Automatic", "Liquid Glass", "Matte Opaque", "High Contrast"];
const CHEVRON_OPTIONS: [&str; 3] = ["Small", "Medium", "Large"];
const PULLDOWN_ITEMS: [&str; 4] = ["New Preset", "Duplicate", "Export JSON", "Reset Defaults"];

pub(super) fn build_segmented_row(state: &StudioState) -> El {
    let theme = &state.theme;
    let seg_select =
        MacSegmentedControl::new(&["Day", "Week", "Month", "Year"], Some(state.seg_selected))
            .key("inp-seg-select")
            .mode(SegmentedMode::Selectable)
            .icon(0, &MacIcon::STAR)
            .on_select_tx(|s: &mut StudioState, idx, tx| {
                s.seg_selected = idx;
                s.close_inputs_popups();
                s.set_widget_focus_tx(None, tx);
            })
            .build(theme);

    let seg_action = MacSegmentedControl::new(&["Bold", "Italic", "Code"], None)
        .key("inp-seg-action")
        .mode(SegmentedMode::Action)
        .on_select_tx(|s: &mut StudioState, idx, tx| {
            let names = ["Bold", "Italic", "Code"];
            if idx < names.len() {
                s.seg_action_last = names[idx].to_owned();
            }
            s.close_inputs_popups();
            s.set_widget_focus_tx(None, tx);
        })
        .build(theme);

    row()
        .gaps(16.0, 10.0)
        .flex_wrap()
        .items_center()
        .child(seg_select)
        .child(seg_action)
        .child(
            MacBadge::new(format!(
                "{}: {}",
                theme.tr("Last Action", "最近操作"),
                state.seg_action_last
            ))
            .badge_style(BadgeStyle::Subtle)
            .build(theme),
        )
}

fn build_popup_button(state: &StudioState, overlay_layer: &mut Vec<El>) -> El {
    let theme = &state.theme;
    let popup_focused = state.focus.is_focused("inp-popup");
    MacPopUpButton::new("inp-popup", &POPUP_OPTIONS, Some(state.popup_selected))
        .open(state.popup_open)
        .state(if popup_focused {
            ControlState::Focus
        } else {
            ControlState::Rest
        })
        .on_focus(|s: &mut StudioState, focused, tx| {
            if focused {
                if tx.focus_visible() {
                    s.set_widget_focus(Some("inp-popup"));
                } else {
                    s.set_widget_focus(None);
                }
            } else if s.focus.is_focused("inp-popup") {
                s.set_widget_focus(None);
            }
        })
        .on_toggle_tx(|s: &mut StudioState, tx| {
            let next = !s.popup_open;
            s.close_inputs_popups();
            s.popup_open = next;
            s.set_widget_focus_tx(None, tx);
        })
        .on_select(|s: &mut StudioState, idx, _val| {
            s.popup_selected = idx;
            s.popup_open = false;
            s.set_widget_focus(None);
        })
        .on_close(|s: &mut StudioState| {
            s.popup_open = false;
            s.set_widget_focus(None);
        })
        .build_with_layer(theme, overlay_layer)
}

fn build_chevron_popup(state: &StudioState, overlay_layer: &mut Vec<El>) -> El {
    let theme = &state.theme;
    let chevron_popup_focused = state.focus.is_focused("inp-popup-chev");
    MacPopUpButton::chevron_only(
        "inp-popup-chev",
        &CHEVRON_OPTIONS,
        Some(state.popup_chevron_selected),
    )
    .open(state.popup_chevron_open)
    .state(if chevron_popup_focused {
        ControlState::Focus
    } else {
        ControlState::Rest
    })
    .on_focus(|s: &mut StudioState, focused, tx| {
        if focused {
            if tx.focus_visible() {
                s.set_widget_focus(Some("inp-popup-chev"));
            } else {
                s.set_widget_focus(None);
            }
        } else if s.focus.is_focused("inp-popup-chev") {
            s.set_widget_focus(None);
        }
    })
    .on_toggle_tx(|s: &mut StudioState, tx| {
        let next = !s.popup_chevron_open;
        s.close_inputs_popups();
        s.popup_chevron_open = next;
        s.set_widget_focus_tx(None, tx);
    })
    .on_select(|s: &mut StudioState, idx, _val| {
        s.popup_chevron_selected = idx;
        s.popup_chevron_open = false;
        s.set_widget_focus(None);
    })
    .on_close(|s: &mut StudioState| {
        s.popup_chevron_open = false;
        s.set_widget_focus(None);
    })
    .build_with_layer(theme, overlay_layer)
}

fn build_pulldown_button(state: &StudioState, overlay_layer: &mut Vec<El>) -> El {
    let theme = &state.theme;
    let pulldown_focused = state.focus.is_focused("inp-pulldown");
    MacPullDownButton::new(
        "inp-pulldown",
        theme.tr("Actions", "操作菜单"),
        &PULLDOWN_ITEMS,
    )
    .icon(&MacIcon::INFO_CIRCLE)
    .open(state.pulldown_open)
    .state(if pulldown_focused {
        ControlState::Focus
    } else {
        ControlState::Rest
    })
    .on_focus(|s: &mut StudioState, focused, tx| {
        if focused {
            if tx.focus_visible() {
                s.set_widget_focus(Some("inp-pulldown"));
            } else {
                s.set_widget_focus(None);
            }
        } else if s.focus.is_focused("inp-pulldown") {
            s.set_widget_focus(None);
        }
    })
    .on_toggle_tx(|s: &mut StudioState, tx| {
        let next = !s.pulldown_open;
        s.close_inputs_popups();
        s.pulldown_open = next;
        s.set_widget_focus_tx(None, tx);
    })
    .on_select(|s: &mut StudioState, _idx, val| {
        s.pulldown_last = val.to_owned();
        s.pulldown_open = false;
        s.set_widget_focus(None);
    })
    .on_close(|s: &mut StudioState| {
        s.pulldown_open = false;
        s.set_widget_focus(None);
    })
    .build_with_layer(theme, overlay_layer)
}

pub(super) fn build_menus_row(state: &StudioState, overlay_layer: &mut Vec<El>) -> El {
    let theme = &state.theme;
    let popup_btn = build_popup_button(state, overlay_layer);
    let chevron_popup = build_chevron_popup(state, overlay_layer);
    let pulldown_btn = build_pulldown_button(state, overlay_layer);

    row()
        .gaps(14.0, 10.0)
        .flex_wrap()
        .items_center()
        .child(popup_btn)
        .child(chevron_popup)
        .child(pulldown_btn)
        .child(
            MacBadge::new(format!(
                "{}: {}",
                theme.tr("Selected", "已选"),
                state.pulldown_last
            ))
            .badge_style(BadgeStyle::Subtle)
            .build(theme),
        )
}

pub(super) fn build_steppers_row(state: &StudioState) -> El {
    let theme = &state.theme;
    row()
        .gaps(16.0, 10.0)
        .flex_wrap()
        .items_center()
        .child(
            MacStepper::new(state.stepper_no_field)
                .key("inp-step-none")
                .label(theme.tr("Standalone", "独立步进器"))
                .layout(StepperLayout::NoField)
                .range(0.0..=20.0)
                .step(1.0)
                .on_change(|s: &mut StudioState, v| {
                    s.stepper_no_field = v;
                    s.set_widget_focus(None);
                })
                .build(theme),
        )
        .child(
            MacStepper::new(state.stepper_inside)
                .key("inp-step-inside")
                .label(theme.tr("Embedded", "内置数值框"))
                .layout(StepperLayout::InsideField)
                .range(0.0..=100.0)
                .step(2.0)
                .on_change(|s: &mut StudioState, v| {
                    s.stepper_inside = v;
                    s.set_widget_focus(None);
                })
                .build(theme),
        )
        .child(
            MacStepper::new(state.stepper_outside)
                .key("inp-step-outside")
                .label(theme.tr("Paired Field", "外置数值框"))
                .layout(StepperLayout::OutsideField)
                .range(0.0..=64.0)
                .step(0.5)
                .decimals(1)
                .on_change(|s: &mut StudioState, v| {
                    s.stepper_outside = v;
                    s.set_widget_focus(None);
                })
                .build(theme),
        )
}

pub(super) fn build_wells_row(state: &StudioState, overlay_layer: &mut Vec<El>) -> El {
    let theme = &state.theme;
    let palette = theme.palette();
    let swatches: Vec<_> = MacAccent::ALL
        .iter()
        .take(8)
        .map(|a| a.color(theme.dark, theme.high_contrast))
        .collect();

    row()
        .gaps(18.0, 12.0)
        .flex_wrap()
        .items_center()
        .child(
            MacColorWell::new("inp-well-min", state.well_color)
                .well_style(ColorWellStyle::Minimal)
                .label(theme.tr("Minimal", "简洁样式"))
                .open(state.well_open)
                .swatches(swatches.clone())
                .on_press(|s: &mut StudioState| {
                    s.well_open = !s.well_open;
                    s.set_widget_focus(None);
                })
                .on_pick_color(|s: &mut StudioState, c| {
                    s.well_color = c;
                    s.well_open = false;
                    s.set_widget_focus(None);
                })
                .on_close(|s: &mut StudioState| {
                    s.well_open = false;
                    s.set_widget_focus(None);
                })
                .build_with_layer(theme, overlay_layer),
        )
        .child(
            MacColorWell::new("inp-well-exp", state.well_color)
                .well_style(ColorWellStyle::Expanded)
                .label(theme.tr("Expanded", "展开样式"))
                .swatches(swatches)
                .on_press(|s: &mut StudioState| {
                    s.well_open = !s.well_open;
                    s.set_widget_focus(None);
                })
                .build(theme),
        )
        .child(
            col()
                .gap(4.0)
                .items_center()
                .child(
                    MacColorWheel::new("inp-wheel-full")
                        .label(theme.tr("Color Spectrum", "全色谱色轮"))
                        .active(state.well_wheel_active)
                        .on_press(|s: &mut StudioState| {
                            s.well_wheel_active = !s.well_wheel_active;
                            s.set_widget_focus(None);
                        })
                        .build(theme),
                )
                .child(
                    text(theme.tr("Spectrum", "全色谱"))
                        .font(MacTypography::style(MacTextRole::Caption2, false))
                        .color(palette.label_secondary),
                ),
        )
        .child(
            col()
                .gap(4.0)
                .items_center()
                .child(
                    MacColorWheel::new("inp-wheel-swatch")
                        .color(Some(state.well_color))
                        .label(theme.tr("Selected Color", "当前选中色"))
                        .active(state.well_open)
                        .on_press(|s: &mut StudioState| {
                            s.well_open = !s.well_open;
                            s.set_widget_focus(None);
                        })
                        .build(theme),
                )
                .child(
                    text(theme.tr("Swatch Ring", "选中色环"))
                        .font(MacTypography::style(MacTextRole::Caption2, false))
                        .color(palette.label_secondary),
                ),
        )
        .child(
            MacImageWell::new()
                .key("inp-image-well")
                .icon(&MacIcon::SPARKLES)
                .label(theme.tr("Drop Image", "拖放图像"))
                .drop_targeted(state.image_well_targeted)
                .on_press(|s: &mut StudioState| {
                    s.image_well_targeted = !s.image_well_targeted;
                    s.set_widget_focus(None);
                })
                .build(theme),
        )
}

//! Toggles Page: 3-band showcase for `MacSwitch` (strict Off/On + `MagnifyLens`),
//! tri-state `MacCheckbox`, and `MacRadio` / `MacRadioGroup`.

use macos_kit::controls::{
    BadgeStyle, CheckState, MacBadge, MacCheckbox, MacRadio, MacRadioGroup, MacSwitch,
};
use macos_kit::tokens::sizes::SwitchSizeMetrics;
use macos_kit::tokens::typography::{MacTextRole, MacTypography};
use macos_kit::ControlState;
use rune::{El, Orientation, col, row, text};

use crate::bench::{BenchKind, build_alignment_bench, build_refraction_sandbox};
use crate::stage::{
    build_five_size_strip, build_forced_state_row, header_badge_theme, page_header, stage_card,
};
use crate::state::{StudioPageId, StudioState};

/// Renders the Toggles page.
pub fn build(state: &StudioState) -> El {
    let theme = &state.theme;

    let chk_label = match state.checkbox_state {
        CheckState::Unchecked => theme.tr("Unchecked", "未选"),
        CheckState::Checked => theme.tr("Checked", "已选"),
        CheckState::Mixed => theme.tr("Mixed", "混合"),
    };
    let readout = MacBadge::new(format!(
        "{}: {} | {}: {} | {}: #{}",
        theme.tr("Switch", "开关"),
        if state.switch_wifi {
            theme.tr("On", "开")
        } else {
            theme.tr("Off", "关")
        },
        theme.tr("Check", "复选"),
        chk_label,
        theme.tr("Radio", "单选"),
        state.radio_selected + 1
    ))
    .badge_style(BadgeStyle::Neutral)
    .build(&header_badge_theme(state.backdrop, theme));

    let header = page_header(StudioPageId::Toggles, theme, state.backdrop, Some(readout));
    let alignment_bench = build_alignment_bench(BenchKind::Switches, state);
    let refraction_lab = build_refraction_sandbox(BenchKind::Switches, state);

    col()
        .w_full()
        .gap(16.0)
        .child(header)
        .child(alignment_bench)
        .child(refraction_lab)
        .child(build_live_band(state))
        .child(build_scale_band(state))
        .child(build_matrix_band(state))
}

fn build_live_band(state: &StudioState) -> El {
    let theme = &state.theme;
    stage_card(
        theme.tr("Live Interactive Demo", "实时交互演示"),
        Some(theme.tr(
            "MacSwitch enforces strictly Off/On (no Mixed) and expands into a crystal-clear MagnifyLens capsule on press.",
            "MacSwitch 严格仅支持 Off/On（无 Mixed），按下瞬间膨胀为通透 MagnifyLens 液态玻璃透镜。",
        )),
        theme,
        row()
            .w_full()
            .gaps(24.0, 14.0)
            .flex_wrap()
            .items_start()
            .child(
                col()
                    .gap(10.0)
                    .child(
                        MacSwitch::new(state.switch_wifi)
                            .key("live-sw-wifi")
                            .label("Wi-Fi")
                            .description(theme.tr(
                                "Click & hold to inspect MagnifyLens",
                                "长按观察液态放大透镜",
                            ))
                            .window_active(state.window_active)
                            .on_toggle(|s: &mut StudioState| {
                                s.switch_wifi = !s.switch_wifi;
                                s.set_widget_focus(None);
                            })
                            .build(theme),
                    )
                    .child(
                        MacSwitch::new(state.switch_bluetooth)
                            .key("live-sw-bt")
                            .label(theme.tr("Bluetooth", "蓝牙"))
                            .window_active(state.window_active)
                            .on_toggle(|s: &mut StudioState| {
                                s.switch_bluetooth = !s.switch_bluetooth;
                                s.set_widget_focus(None);
                            })
                            .build(theme),
                    ),
            )
            .child(
                col()
                    .gap(10.0)
                    .child(
                        MacCheckbox::new(state.checkbox_state)
                            .key("live-chk-primary")
                            .label(theme.tr("Enable Liquid Glass", "启用液态玻璃"))
                            .description(theme.tr(
                                "Supports Unchecked / Checked / Mixed",
                                "支持未选 / 选中 / 混合三态",
                            ))
                            .window_active(state.window_active)
                            .on_toggle(|s: &mut StudioState| {
                                s.checkbox_state = s.checkbox_state.toggled();
                                s.set_widget_focus(None);
                            })
                            .build(theme),
                    )
                    .child(
                        MacCheckbox::new(state.checkbox_secondary)
                            .key("live-chk-mixed")
                            .label(theme.tr("Mixed Selection", "混合部分选中"))
                            .window_active(state.window_active)
                            .on_toggle(|s: &mut StudioState| {
                                s.checkbox_secondary = s.checkbox_secondary.toggled();
                                s.set_widget_focus(None);
                            })
                            .build(theme),
                    ),
            )
            .child(
                MacRadioGroup::new(
                    &[
                        theme.tr("Automatic", "自动"),
                        theme.tr("Light", "浅色"),
                        theme.tr("Dark", "深色"),
                    ],
                    Some(state.radio_selected),
                )
                .key("live-radio-group")
                .label(theme.tr("Appearance Mode", "外观模式"))
                .orientation(Orientation::Vertical)
                .window_active(state.window_active)
                .on_select(|s: &mut StudioState, idx| {
                    s.radio_selected = idx;
                    s.set_widget_focus(None);
                })
                .build(theme),
            ),
    )
}

fn build_scale_band(state: &StudioState) -> El {
    let theme = &state.theme;
    let palette = theme.palette();
    stage_card(
        theme.tr("5-Size Scale Strip", "五档 ControlSize 尺寸梯度"),
        Some(theme.tr(
            "Official Switch track 36×16 .. 80×36, Checkbox 12 .. 18, Radio 12 .. 18.",
            "官方 Switch 轨道 36×16 .. 80×36、Checkbox 12 .. 18、Radio 12 .. 18。",
        )),
        theme,
        build_five_size_strip(theme, |sz| {
            let swm = SwitchSizeMetrics::for_size(sz);
            col()
                .gap(8.0)
                .items_start()
                .child(
                    MacSwitch::new(true)
                        .label("Switch")
                        .hide_label()
                        .size(sz)
                        .window_active(state.window_active)
                        .build(theme),
                )
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(
                            MacCheckbox::new(CheckState::Checked)
                                .label(theme.tr("Check", "复选"))
                                .size(sz)
                                .window_active(state.window_active)
                                .build(theme),
                        )
                        .child(
                            MacRadio::new(theme.tr("Radio", "单选"), true)
                                .size(sz)
                                .window_active(state.window_active)
                                .build(theme),
                        ),
                )
                .child(
                    text(format!(
                        "{:.0}×{:.0} → {:.0}×{:.0}",
                        swm.knob_width,
                        swm.knob_height,
                        swm.knob_clicked_width,
                        swm.knob_clicked_height
                    ))
                    .font(MacTypography::style(MacTextRole::Caption2, false))
                    .color(palette.label_tertiary),
                )
        }),
    )
}

fn build_matrix_band(state: &StudioState) -> El {
    let theme = &state.theme;
    stage_card(
        theme.tr(
            "Forced State Matrix (Pressed = MagnifyLens)",
            "强制状态矩阵（Pressed 展示 MagnifyLens 液态膨胀）",
        ),
        None,
        theme,
        col()
            .w_full()
            .gap(14.0)
            .child(build_forced_state_row(
                theme.tr(
                    "MacSwitch (On) — Pressed = 50×31 MagnifyLens",
                    "开关（开）— 按下 = 50×31 液态放大透镜",
                ),
                theme,
                |st| {
                    row().h(38.0).center_y().child(
                        MacSwitch::new(true)
                            .label("Switch On")
                            .hide_label()
                            .state(st)
                            .lens_active(st == ControlState::Pressed)
                            .window_active(state.window_active)
                            .build(theme),
                    )
                },
            ))
            .child(build_forced_state_row(
                theme.tr(
                    "MacSwitch (Off) — Pressed = MagnifyLens",
                    "开关（关）— 按下 = 液态放大透镜",
                ),
                theme,
                |st| {
                    row().h(38.0).center_y().child(
                        MacSwitch::new(false)
                            .label("Switch Off")
                            .hide_label()
                            .state(st)
                            .lens_active(st == ControlState::Pressed)
                            .window_active(state.window_active)
                            .build(theme),
                    )
                },
            ))
            .child(build_forced_state_row(
                theme.tr("MacCheckbox (Checked & Mixed)", "复选框（选中 / 混合）"),
                theme,
                |st| {
                    row()
                        .gap(8.0)
                        .child(
                            MacCheckbox::new(CheckState::Checked)
                                .state(st)
                                .window_active(state.window_active)
                                .build(theme),
                        )
                        .child(
                            MacCheckbox::new(CheckState::Mixed)
                                .state(st)
                                .window_active(state.window_active)
                                .build(theme),
                        )
                },
            ))
            .child(build_forced_state_row(
                theme.tr("MacRadio (Selected & Mixed)", "单选框（选中态 / 混合态）"),
                theme,
                |st| {
                    row()
                        .gap(10.0)
                        .child(
                            MacRadio::new(theme.tr("Option", "选项"), true)
                                .state(st)
                                .window_active(state.window_active)
                                .build(theme),
                        )
                        .child(
                            MacRadio::with_state(theme.tr("Mixed", "混合"), CheckState::Mixed)
                                .state(st)
                                .window_active(state.window_active)
                                .build(theme),
                        )
                },
            )),
    )
}

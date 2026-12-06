//! 3-State Liquid Glass Input showcase (`Rest` / `Hovered` / `Focused`) over diagonal backdrop.

use macos_kit::tokens::colors::srgb_rgba;
use macos_kit::tokens::typography::{MacTextRole, MacTypography};
use macos_kit::{ControlSize, ControlState, MacTheme};
use macos_kit::controls::MacTextField;
use rune::{Color, El, TextEdit, col, el, row, text};

use crate::state::StudioState;

fn showcase_cell(theme: &MacTheme, key: &str, title: &str, caption: &str, field: El) -> El {
    let label_c = if theme.dark {
        srgb_rgba(245, 246, 252, 0.92)
    } else {
        srgb_rgba(20, 22, 28, 0.88)
    };
    let sub_c = if theme.dark {
        srgb_rgba(235, 235, 245, 0.68)
    } else {
        srgb_rgba(44, 46, 56, 0.68)
    };
    col()
        .key(key)
        .w(212.0)
        .gap(6.0)
        .items_start()
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(
                    text(title)
                        .font(MacTypography::single_line(MacTextRole::Caption1, true))
                        .color(label_c),
                )
                .child(
                    text(caption)
                        .font(MacTypography::single_line(MacTextRole::Caption2, false))
                        .color(sub_c),
                ),
        )
        .child(field)
}

fn demo_text_field(
    state: &StudioState,
    key: &'static str,
    label: &str,
    placeholder: Option<&str>,
    edit: &TextEdit,
    unfocused_state: ControlState,
    on_edit: fn(&mut StudioState) -> &mut TextEdit,
) -> El {
    let theme = &state.theme;
    let focused = state.focus.is_focused(key);
    let mut tf = MacTextField::new(edit)
        .key(key)
        .label(label)
        .width(Some(212.0))
        .size(ControlSize::Large)
        .state(if focused {
            ControlState::Focus
        } else {
            unfocused_state
        })
        .caret_blink(&state.caret_blink)
        .on_caret_blink(|s: &mut StudioState| &mut s.caret_blink)
        .on_edit(on_edit)
        .on_focus(move |s: &mut StudioState, is_focused, _tx| {
            if is_focused {
                s.set_widget_focus(Some(key));
            } else if s.focus.is_focused(key) {
                s.set_widget_focus(None);
            }
        });
    if let Some(ph) = placeholder {
        tf = tf.placeholder(ph);
    }
    tf.build(theme)
}

fn three_state_backdrop(theme: &MacTheme) -> El {
    el().key("inp-3state-backdrop")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .clip_rounded(10.0)
        .linear_gradient(
            0.785,
            if theme.dark {
                [
                    (0.00, srgb_rgba(255, 69, 58, 0.72)),
                    (0.24, srgb_rgba(255, 159, 10, 0.70)),
                    (0.48, srgb_rgba(48, 209, 88, 0.68)),
                    (0.74, srgb_rgba(10, 132, 255, 0.74)),
                    (1.00, srgb_rgba(191, 90, 242, 0.74)),
                ]
            } else {
                [
                    (0.00, srgb_rgba(255, 105, 97, 0.56)),
                    (0.24, srgb_rgba(255, 179, 64, 0.54)),
                    (0.48, srgb_rgba(76, 217, 100, 0.52)),
                    (0.74, srgb_rgba(64, 156, 255, 0.56)),
                    (1.00, srgb_rgba(196, 120, 245, 0.56)),
                ]
            },
        )
        .a11y_hidden()
}

/// Renders a high-contrast diagonal color backdrop behind the 3-State Liquid Glass Input showcase
/// so `Rest` (`0.58` smoked glass), `Hovered` (`0.66`), and `Focused` (`0.88` Dark / `0.96` Light)
/// contrast differences are immediately verifiable interactively and in `--snap` screenshots.
pub(super) fn build_three_state_input_showcase(state: &StudioState) -> El {
    let theme = &state.theme;

    // Strict Global Single-Responder Exclusivity: NEVER hardcode always-on `ControlState::Focus`
    // on showcase sample cards. Every sample binds a real `StudioState` `TextEdit` and participates
    // in the single window-wide `FocusManager`, showing a Focus Ring & caret ONLY when actively
    // focused (so at most 1 control glows window-wide at any instant).
    let rest_field = demo_text_field(
        state,
        "inp-demo-rest",
        theme.tr("Rest Sample", "静息样本输入框"),
        Some(theme.tr("Type a title…", "输入标题…")),
        &state.demo_rest_edit,
        ControlState::Rest,
        |s| &mut s.demo_rest_edit,
    );
    let hover_field = demo_text_field(
        state,
        "inp-demo-hover",
        theme.tr("Hovered Sample", "悬停样本输入框"),
        None,
        &state.demo_hover_edit,
        ControlState::Hover,
        |s| &mut s.demo_hover_edit,
    );
    let focused_solid_field = demo_text_field(
        state,
        "inp-demo-focus-solid",
        theme.tr("Solid Caret Sample", "实心光标样本输入框"),
        None,
        &state.demo_solid_edit,
        ControlState::Rest,
        |s| &mut s.demo_solid_edit,
    );
    let focused_breath_field = demo_text_field(
        state,
        "inp-demo-focus-breath",
        theme.tr("Breathing Caret Sample", "呼吸光标样本输入框"),
        None,
        &state.demo_breath_edit,
        ControlState::Rest,
        |s| &mut s.demo_breath_edit,
    );

    let cells = row()
        .key("inp-3state-row")
        .w_full()
        .gaps(16.0, 14.0)
        .flex_wrap()
        .items_end()
        .child(showcase_cell(
            theme,
            "inp-cell-rest",
            theme.tr("Rest (Unfocused)", "静息（未聚焦）"),
            theme.tr("Frosted backing", "烟熏磨砂底衬"),
            rest_field,
        ))
        .child(showcase_cell(
            theme,
            "inp-cell-hover",
            theme.tr("Hovered", "悬停提亮"),
            theme.tr("120 ms lift", "120 ms 平滑提亮"),
            hover_field,
        ))
        .child(showcase_cell(
            theme,
            "inp-cell-focus-solid",
            theme.tr("Focus · Active Caret", "聚焦样本 · 实心光标"),
            theme.tr("Click to focus", "点击聚焦预览"),
            focused_solid_field,
        ))
        .child(showcase_cell(
            theme,
            "inp-cell-focus-breath",
            theme.tr("Focus · Breathing Caret", "聚焦样本 · 呼吸光标"),
            theme.tr("Click to focus", "点击聚焦预览"),
            focused_breath_field,
        ));

    el().key("inp-3state-stage")
        .w_full()
        .radius(10.0)
        .continuous_corners()
        .padding(14.0)
        .border(
            theme.hairline_dip(),
            if theme.dark {
                Color::WHITE.alpha(0.14)
            } else {
                Color::BLACK.alpha(0.10)
            },
        )
        .child(three_state_backdrop(theme))
        .child(cells)
}

//! 5-size control scale strip and focus-exclusive interactive state matrix.

use macos_kit::ControlState;
use macos_kit::controls::{MacPopUpButton, MacSegmentedControl, MacStepper, MacTextField, StepperLayout};
use rune::{El, TextEdit, col, row};

use crate::stage::{build_five_size_strip, build_forced_state_row};
use crate::state::StudioState;

pub(super) fn build_size_strip(state: &StudioState) -> El {
    let theme = &state.theme;
    let sample_edit = TextEdit::new("Tahoe 27.0");
    stage_card_size_strip(state, &sample_edit, theme)
}

fn stage_card_size_strip(
    _state: &StudioState,
    sample_edit: &TextEdit,
    theme: &macos_kit::MacTheme,
) -> El {
    crate::stage::stage_card(
        theme.tr("Control Size Scale", "五档尺寸阶梯"),
        None,
        theme,
        col()
            .w_full()
            .gap(14.0)
            .child(build_five_size_strip(theme, |sz| {
                MacSegmentedControl::new(&["A", "B", "C"], Some(0))
                    .key(format!("inp-sz-seg-{}", sz.mode_name()))
                    .size(sz)
                    .build(theme)
            }))
            .child(build_five_size_strip(theme, |sz| {
                MacTextField::new(sample_edit)
                    .key(format!("inp-sz-tf-{}", sz.mode_name()))
                    .width(Some(112.0))
                    .size(sz)
                    .build(theme)
            }))
            .child(build_five_size_strip(theme, |sz| {
                row()
                    .gap(8.0)
                    .items_center()
                    .child(
                        MacPopUpButton::new(
                            format!("inp-sz-pop-{}", sz.mode_name()),
                            &["Item"],
                            Some(0),
                        )
                        .size(sz)
                        .build(theme),
                    )
                    .child(
                        MacStepper::new(8.0)
                            .key(format!("inp-sz-step-{}", sz.mode_name()))
                            .layout(StepperLayout::InsideField)
                            .size(sz)
                            .build(theme),
                    )
            })),
    )
}

fn effective_matrix_state(state: &StudioState, st: ControlState, key: &str) -> ControlState {
    if st == ControlState::Focus {
        if state.focus.is_focused(key) {
            ControlState::Focus
        } else {
            ControlState::Rest
        }
    } else {
        st
    }
}

pub(super) fn build_state_matrix(state: &StudioState) -> El {
    let theme = &state.theme;
    let sample_edit = TextEdit::new("Tahoe 27.0");

    // Focus specimens strictly obey global FocusManager so scrolling or inspecting the page NEVER
    // mounts simultaneous fake blue rings / carets.
    crate::stage::stage_card(
        theme.tr("Interactive State Matrix", "五态交互状态矩阵"),
        None,
        theme,
        col()
            .w_full()
            .gap(12.0)
            .child(build_forced_state_row("Text Field", theme, |st| {
                let key = format!("inp-mat-tf-{st:?}");
                let eff = effective_matrix_state(state, st, &key);
                let mut tf = MacTextField::new(&sample_edit)
                    .key(key.clone())
                    .width(Some(124.0))
                    .state(eff)
                    .caret_elapsed_secs(0.10);
                if st == ControlState::Focus {
                    let focus_key = key;
                    tf = tf.on_focus(move |s: &mut StudioState, focused, _tx| {
                        if focused {
                            s.set_widget_focus(Some(&focus_key));
                        } else if s.focus.is_focused(&focus_key) {
                            s.set_widget_focus(None);
                        }
                    });
                }
                tf.build(theme)
            }))
            .child(build_forced_state_row("Pop-Up Button", theme, |st| {
                let key = format!("inp-mat-pop-{st:?}");
                let eff = effective_matrix_state(state, st, &key);
                let mut pop = MacPopUpButton::new(key.clone(), &["Automatic"], Some(0)).state(eff);
                if st == ControlState::Focus {
                    let focus_key = key;
                    pop = pop.on_toggle_tx(move |s: &mut StudioState, tx| {
                        tx.blur();
                        if s.focus.is_focused(&focus_key) {
                            s.set_widget_focus(None);
                        } else {
                            s.set_widget_focus(Some(&focus_key));
                        }
                    });
                }
                pop.build(theme)
            }))
            .child(build_forced_state_row("Segmented Control", theme, |st| {
                let key = format!("inp-mat-seg-{st:?}");
                let eff = effective_matrix_state(state, st, &key);
                let mut seg = MacSegmentedControl::new(&["One", "Two"], Some(0))
                    .key(key.clone())
                    .state(eff);
                if st == ControlState::Focus {
                    let focus_key = key;
                    seg = seg.on_select_tx(move |s: &mut StudioState, _idx, tx| {
                        tx.blur();
                        s.set_widget_focus(Some(&focus_key));
                    });
                }
                seg.build(theme)
            })),
    )
}

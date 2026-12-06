//! Live interactive text, password, search, and combo-box input fields.

use macos_kit::controls::{
    MacComboBox, MacSearchField, MacSecureField, MacSwitch, MacTextField, SearchFieldStyle,
};
use macos_kit::{ControlSize, ControlState};
use rune::{El, TextEdit, col, row};

use crate::state::StudioState;

const COMBO_OPTIONS: [&str; 5] = [
    "Window Chrome",
    "Sidebar Navigation",
    "Grouped Form",
    "Data Table",
    "Popover Panel",
];

fn build_text_and_invalid_column(state: &StudioState) -> El {
    let theme = &state.theme;
    let text_focused = state.focus.is_focused("inp-text");
    let text_field = MacTextField::new(&state.text_edit)
        .key("inp-text")
        .label(theme.tr("Document Title", "文稿标题"))
        .show_label(true)
        .placeholder(theme.tr("Enter document title…", "输入文稿标题…"))
        .width(Some(240.0))
        .clear_button(true)
        .invalid(state.text_invalid)
        .state(if text_focused {
            ControlState::Focus
        } else {
            ControlState::Rest
        })
        .caret_blink(&state.caret_blink)
        .on_caret_blink(|s: &mut StudioState| &mut s.caret_blink)
        .on_edit(|s: &mut StudioState| &mut s.text_edit)
        .on_clear(|s: &mut StudioState, _tx| {
            s.set_widget_focus(Some("inp-text"));
        })
        .on_focus(|s: &mut StudioState, focused, _tx| {
            if focused {
                s.set_widget_focus(Some("inp-text"));
            } else if s.focus.is_focused("inp-text") {
                s.set_widget_focus(None);
            }
        })
        .build(theme);

    let invalid_switch = MacSwitch::new(state.text_invalid)
        .key("inp-text-invalid-sw")
        .label(theme.tr("Validation Error", "校验错误提示"))
        .size(ControlSize::Small)
        .on_toggle(|s: &mut StudioState| {
            s.text_invalid = !s.text_invalid;
            s.set_widget_focus(None);
        })
        .build(theme);

    col().gap(6.0).child(text_field).child(invalid_switch)
}

fn build_secure_field(state: &StudioState) -> El {
    let theme = &state.theme;
    let secure_focused = state.focus.is_focused("inp-secure");
    MacSecureField::new(&state.secure_edit)
        .key("inp-secure")
        .label(theme.tr("Password", "密码"))
        .placeholder(theme.tr("Enter password…", "输入密码…"))
        .width(Some(220.0))
        .revealed(state.secure_revealed)
        .reveal_toggle(true)
        .state(if secure_focused {
            ControlState::Focus
        } else {
            ControlState::Rest
        })
        .caret_blink(&state.caret_blink)
        .on_caret_blink(|s: &mut StudioState| &mut s.caret_blink)
        .on_edit(|s: &mut StudioState| &mut s.secure_edit)
        .on_focus(|s: &mut StudioState, focused, _tx| {
            if focused {
                s.set_widget_focus(Some("inp-secure"));
            } else if s.focus.is_focused("inp-secure") {
                s.set_widget_focus(None);
            }
        })
        .on_toggle_reveal(|s: &mut StudioState| s.secure_revealed = !s.secure_revealed)
        .build(theme)
}

fn build_search_field(
    state: &StudioState,
    key: &'static str,
    label: &str,
    style: SearchFieldStyle,
    placeholder: &str,
    edit: &TextEdit,
    on_edit: fn(&mut StudioState) -> &mut TextEdit,
) -> El {
    let theme = &state.theme;
    let focused = state.focus.is_focused(key);
    MacSearchField::new(edit)
        .key(key)
        .label(label)
        .field_style(style)
        .width(Some(204.0))
        .placeholder(placeholder)
        .state(if focused {
            ControlState::Focus
        } else {
            ControlState::Rest
        })
        .caret_blink(&state.caret_blink)
        .on_caret_blink(|s: &mut StudioState| &mut s.caret_blink)
        .on_edit(on_edit)
        .on_clear(move |s: &mut StudioState, _tx| {
            s.set_widget_focus(Some(key));
        })
        .on_focus(move |s: &mut StudioState, is_focused, _tx| {
            if is_focused {
                s.set_widget_focus(Some(key));
            } else if s.focus.is_focused(key) {
                s.set_widget_focus(None);
            }
        })
        .build(theme)
}

fn build_combo_field(state: &StudioState, overlay_layer: &mut Vec<El>) -> El {
    let theme = &state.theme;
    let combo_focused = state.focus.is_focused("inp-combo");
    MacComboBox::new("inp-combo", &state.combo_edit, &COMBO_OPTIONS)
        .label(theme.tr("Category", "类别"))
        .width(Some(220.0))
        .open(state.combo_open)
        .state(if combo_focused {
            ControlState::Focus
        } else {
            ControlState::Rest
        })
        .caret_blink(&state.caret_blink)
        .on_caret_blink(|s: &mut StudioState| &mut s.caret_blink)
        .on_edit(|s: &mut StudioState| &mut s.combo_edit)
        .on_focus(|s: &mut StudioState, focused, _tx| {
            if focused {
                s.set_widget_focus(Some("inp-combo"));
            } else if s.focus.is_focused("inp-combo") {
                s.set_widget_focus(None);
            }
        })
        .on_toggle_tx(|s: &mut StudioState, tx| {
            let next = !s.combo_open;
            s.close_inputs_popups();
            s.combo_open = next;
            if next {
                s.set_widget_focus(Some("inp-combo"));
                tx.focus("inp-combo", false);
            }
        })
        .on_select(|s: &mut StudioState, _idx, val| {
            s.combo_edit.replace_text(val);
            s.combo_edit.set_caret(s.combo_edit.text.len());
            s.combo_open = false;
            s.set_widget_focus(Some("inp-combo"));
        })
        .on_close(|s: &mut StudioState| {
            s.combo_open = false;
            s.set_widget_focus(None);
        })
        .build_with_layer(theme, overlay_layer)
}

pub(super) fn build_fields_grid(state: &StudioState, overlay_layer: &mut Vec<El>) -> El {
    let theme = &state.theme;
    let search_content = build_search_field(
        state,
        "inp-search-content",
        theme.tr("Search Documents", "搜索文稿"),
        SearchFieldStyle::ContentAreaPill,
        theme.tr("Search notes…", "搜索笔记…"),
        &state.search_content_edit,
        |s| &mut s.search_content_edit,
    );
    let search_pill = build_search_field(
        state,
        "inp-search-pill",
        theme.tr("Toolbar Search", "工具栏搜索"),
        SearchFieldStyle::ToolbarPill,
        theme.tr("Search toolbar…", "工具栏搜索…"),
        &state.search_demo_edit,
        |s| &mut s.search_demo_edit,
    );
    let search_sidebar = build_search_field(
        state,
        "inp-search-rect",
        theme.tr("Sidebar Filter", "侧边栏筛选"),
        SearchFieldStyle::Sidebar,
        theme.tr("Filter items…", "筛选列表…"),
        &state.search_dialog_edit,
        |s| &mut s.search_dialog_edit,
    );

    row()
        .w_full()
        .gaps(16.0, 12.0)
        .flex_wrap()
        .items_end()
        .child(build_text_and_invalid_column(state))
        .child(build_secure_field(state))
        .child(search_content)
        .child(search_pill)
        .child(search_sidebar)
        .child(build_combo_field(state, overlay_layer))
}

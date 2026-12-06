//! Inputs & Steppers Page: 3-state smoked Liquid Glass input showcase (`Rest` / `Hovered` /
//! `Focused` with native `2pt` `#007AFF` cosine-breathing GPU caret), window-wide `FocusManager`
//! exclusive focus handoff across `MacTextField`, `MacSecureField`, all 4 `MacSearchField` styles
//! (`ContentAreaPill` / `ToolbarPill` / `DialogRoundedRect` / `Sidebar`), and `MacComboBox`, plus
//! `MacSegmentedControl`, `MacPopUpButton`, `MacPullDownButton`, `MacStepper`, `MacColorWell`,
//! `MacColorWheel`, and `MacImageWell`.

use macos_kit::controls::{
    BadgeStyle, ColorWellStyle, MacBadge, MacColorWell, MacColorWheel, MacComboBox, MacImageWell,
    MacPopUpButton, MacPullDownButton, MacSearchField, MacSecureField, MacSegmentedControl,
    MacStepper, MacSwitch, MacTextField, SearchFieldStyle, SegmentedMode, StepperLayout,
};
use macos_kit::icons::MacIcon;
use macos_kit::tokens::colors::{MacAccent, srgb_rgba};
use macos_kit::tokens::typography::{MacTextRole, MacTypography};
use macos_kit::{ControlSize, ControlState};
use rune::{Color, El, TextEdit, col, el, row, text};

use crate::bench::{BenchKind, build_alignment_bench, build_refraction_sandbox};
use crate::stage::{
    build_five_size_strip, build_forced_state_row, header_badge_theme, inner_bento_panel,
    page_header, stage_card,
};
use crate::state::{StudioPageId, StudioState};

const COMBO_OPTIONS: [&str; 5] = [
    "Window Chrome",
    "Sidebar Navigation",
    "Grouped Form",
    "Data Table",
    "Popover Panel",
];

const POPUP_OPTIONS: [&str; 4] = ["Automatic", "Liquid Glass", "Matte Opaque", "High Contrast"];
const CHEVRON_OPTIONS: [&str; 3] = ["Small", "Medium", "Large"];
const PULLDOWN_ITEMS: [&str; 4] = ["New Preset", "Duplicate", "Export JSON", "Reset Defaults"];

/// Renders a high-contrast diagonal color backdrop behind the 3-State Liquid Glass Input showcase
/// so `Rest` (`0.58` smoked glass), `Hovered` (`0.66`), and `Focused` (`0.88` Dark / `0.96` Light)
/// contrast differences are immediately verifiable interactively and in `--snap` screenshots.
#[allow(clippy::too_many_lines)]
fn build_three_state_input_showcase(state: &StudioState) -> El {
    let theme = &state.theme;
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

    let make_cell = |key: &str, title: &str, caption: &str, field: El| {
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
    };

    // Strict Global Single-Responder Exclusivity: NEVER hardcode always-on `ControlState::Focus`
    // on showcase sample cards. Every sample binds a real `StudioState` `TextEdit` and participates
    // in the single window-wide `FocusManager`, showing a Focus Ring & caret ONLY when actively
    // focused (so at most 1 control glows window-wide at any instant).
    let rest_focused = state.focus.is_focused("inp-demo-rest");
    let rest_field = MacTextField::new(&state.demo_rest_edit)
        .key("inp-demo-rest")
        .label(theme.tr("Rest Sample", "静息样本输入框"))
        .placeholder(theme.tr("Type a title…", "输入标题…"))
        .width(Some(212.0))
        .size(ControlSize::Large)
        .state(if rest_focused {
            ControlState::Focus
        } else {
            ControlState::Rest
        })
        .caret_blink(&state.caret_blink)
        .on_caret_blink(|s: &mut StudioState| &mut s.caret_blink)
        .on_edit(|s: &mut StudioState| &mut s.demo_rest_edit)
        .on_focus(|s: &mut StudioState, focused, _tx| {
            if focused {
                s.set_widget_focus(Some("inp-demo-rest"));
            } else if s.focus.is_focused("inp-demo-rest") {
                s.set_widget_focus(None);
            }
        })
        .build(theme);

    let hover_focused = state.focus.is_focused("inp-demo-hover");
    let hover_field = MacTextField::new(&state.demo_hover_edit)
        .key("inp-demo-hover")
        .label(theme.tr("Hovered Sample", "悬停样本输入框"))
        .width(Some(212.0))
        .size(ControlSize::Large)
        .state(if hover_focused {
            ControlState::Focus
        } else {
            ControlState::Hover
        })
        .caret_blink(&state.caret_blink)
        .on_caret_blink(|s: &mut StudioState| &mut s.caret_blink)
        .on_edit(|s: &mut StudioState| &mut s.demo_hover_edit)
        .on_focus(|s: &mut StudioState, focused, _tx| {
            if focused {
                s.set_widget_focus(Some("inp-demo-hover"));
            } else if s.focus.is_focused("inp-demo-hover") {
                s.set_widget_focus(None);
            }
        })
        .build(theme);

    let solid_focused = state.focus.is_focused("inp-demo-focus-solid");
    let focused_solid_field = MacTextField::new(&state.demo_solid_edit)
        .key("inp-demo-focus-solid")
        .label(theme.tr("Solid Caret Sample", "实心光标样本输入框"))
        .width(Some(212.0))
        .size(ControlSize::Large)
        .state(if solid_focused {
            ControlState::Focus
        } else {
            ControlState::Rest
        })
        .caret_blink(&state.caret_blink)
        .on_caret_blink(|s: &mut StudioState| &mut s.caret_blink)
        .on_edit(|s: &mut StudioState| &mut s.demo_solid_edit)
        .on_focus(|s: &mut StudioState, focused, _tx| {
            if focused {
                s.set_widget_focus(Some("inp-demo-focus-solid"));
            } else if s.focus.is_focused("inp-demo-focus-solid") {
                s.set_widget_focus(None);
            }
        })
        .build(theme);

    let breath_focused = state.focus.is_focused("inp-demo-focus-breath");
    let focused_breath_field = MacTextField::new(&state.demo_breath_edit)
        .key("inp-demo-focus-breath")
        .label(theme.tr("Breathing Caret Sample", "呼吸光标样本输入框"))
        .width(Some(212.0))
        .size(ControlSize::Large)
        .state(if breath_focused {
            ControlState::Focus
        } else {
            ControlState::Rest
        })
        .caret_blink(&state.caret_blink)
        .on_caret_blink(|s: &mut StudioState| &mut s.caret_blink)
        .on_edit(|s: &mut StudioState| &mut s.demo_breath_edit)
        .on_focus(|s: &mut StudioState, focused, _tx| {
            if focused {
                s.set_widget_focus(Some("inp-demo-focus-breath"));
            } else if s.focus.is_focused("inp-demo-focus-breath") {
                s.set_widget_focus(None);
            }
        })
        .build(theme);

    let backdrop = el()
        .key("inp-3state-backdrop")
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
        .a11y_hidden();

    let cells = row()
        .key("inp-3state-row")
        .w_full()
        .gaps(16.0, 14.0)
        .flex_wrap()
        .items_end()
        .child(make_cell(
            "inp-cell-rest",
            theme.tr("Rest (Unfocused)", "静息（未聚焦）"),
            theme.tr("Frosted backing", "烟熏磨砂底衬"),
            rest_field,
        ))
        .child(make_cell(
            "inp-cell-hover",
            theme.tr("Hovered", "悬停提亮"),
            theme.tr("120 ms lift", "120 ms 平滑提亮"),
            hover_field,
        ))
        .child(make_cell(
            "inp-cell-focus-solid",
            theme.tr("Focus · Active Caret", "聚焦样本 · 实心光标"),
            theme.tr("Click to focus", "点击聚焦预览"),
            focused_solid_field,
        ))
        .child(make_cell(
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
        .child(backdrop)
        .child(cells)
}

/// Renders the Inputs & Steppers workbench page (`overlay_layer` receives live popup menus).
#[allow(clippy::too_many_lines)]
pub fn build(state: &StudioState, overlay_layer: &mut Vec<El>) -> El {
    let theme = &state.theme;
    let palette = theme.palette();

    let focused_badge_text = match state.focus.focused() {
        Some(id) => format!("{}: {}", theme.tr("Focused", "焦点"), id.as_str()),
        None => theme.tr("No active field", "无聚焦输入框").to_owned(),
    };
    let readout = MacBadge::new(focused_badge_text)
        .badge_style(BadgeStyle::Neutral)
        .build(&header_badge_theme(state.backdrop, theme));

    let header = page_header(StudioPageId::Inputs, theme, state.backdrop, Some(readout));

    // Band 1: 3-State Liquid Glass Input Showcase + Live Interactive Fields (exclusive FocusManager)
    let three_state_showcase = build_three_state_input_showcase(state);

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

    let secure_focused = state.focus.is_focused("inp-secure");
    let secure_field = MacSecureField::new(&state.secure_edit)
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
        .build(theme);

    let search_content_focused = state.focus.is_focused("inp-search-content");
    let search_content = MacSearchField::new(&state.search_content_edit)
        .key("inp-search-content")
        .label(theme.tr("Search Documents", "搜索文稿"))
        .field_style(SearchFieldStyle::ContentAreaPill)
        .width(Some(204.0))
        .placeholder(theme.tr("Search notes…", "搜索笔记…"))
        .state(if search_content_focused {
            ControlState::Focus
        } else {
            ControlState::Rest
        })
        .caret_blink(&state.caret_blink)
        .on_caret_blink(|s: &mut StudioState| &mut s.caret_blink)
        .on_edit(|s: &mut StudioState| &mut s.search_content_edit)
        .on_clear(|s: &mut StudioState, _tx| {
            s.set_widget_focus(Some("inp-search-content"));
        })
        .on_focus(|s: &mut StudioState, focused, _tx| {
            if focused {
                s.set_widget_focus(Some("inp-search-content"));
            } else if s.focus.is_focused("inp-search-content") {
                s.set_widget_focus(None);
            }
        })
        .build(theme);

    let search_pill_focused = state.focus.is_focused("inp-search-pill");
    let search_pill = MacSearchField::new(&state.search_demo_edit)
        .key("inp-search-pill")
        .label(theme.tr("Toolbar Search", "工具栏搜索"))
        .field_style(SearchFieldStyle::ToolbarPill)
        .width(Some(204.0))
        .placeholder(theme.tr("Search toolbar…", "工具栏搜索…"))
        .state(if search_pill_focused {
            ControlState::Focus
        } else {
            ControlState::Rest
        })
        .caret_blink(&state.caret_blink)
        .on_caret_blink(|s: &mut StudioState| &mut s.caret_blink)
        .on_edit(|s: &mut StudioState| &mut s.search_demo_edit)
        .on_clear(|s: &mut StudioState, _tx| {
            s.set_widget_focus(Some("inp-search-pill"));
        })
        .on_focus(|s: &mut StudioState, focused, _tx| {
            if focused {
                s.set_widget_focus(Some("inp-search-pill"));
            } else if s.focus.is_focused("inp-search-pill") {
                s.set_widget_focus(None);
            }
        })
        .build(theme);

    let search_sidebar_focused = state.focus.is_focused("inp-search-rect");
    let search_sidebar = MacSearchField::new(&state.search_dialog_edit)
        .key("inp-search-rect")
        .label(theme.tr("Sidebar Filter", "侧边栏筛选"))
        .field_style(SearchFieldStyle::Sidebar)
        .width(Some(204.0))
        .placeholder(theme.tr("Filter items…", "筛选列表…"))
        .state(if search_sidebar_focused {
            ControlState::Focus
        } else {
            ControlState::Rest
        })
        .caret_blink(&state.caret_blink)
        .on_caret_blink(|s: &mut StudioState| &mut s.caret_blink)
        .on_edit(|s: &mut StudioState| &mut s.search_dialog_edit)
        .on_clear(|s: &mut StudioState, _tx| {
            s.set_widget_focus(Some("inp-search-rect"));
        })
        .on_focus(|s: &mut StudioState, focused, _tx| {
            if focused {
                s.set_widget_focus(Some("inp-search-rect"));
            } else if s.focus.is_focused("inp-search-rect") {
                s.set_widget_focus(None);
            }
        })
        .build(theme);

    let combo_focused = state.focus.is_focused("inp-combo");
    let combo = MacComboBox::new("inp-combo", &state.combo_edit, &COMBO_OPTIONS)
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
        .build_with_layer(theme, overlay_layer);

    let fields_grid = row()
        .w_full()
        .gaps(16.0, 12.0)
        .flex_wrap()
        .items_end()
        .child(col().gap(6.0).child(text_field).child(invalid_switch))
        .child(secure_field)
        .child(search_content)
        .child(search_pill)
        .child(search_sidebar)
        .child(combo);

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

    let seg_row = row()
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
        );

    let popup_focused = state.focus.is_focused("inp-popup");
    let popup_btn = MacPopUpButton::new("inp-popup", &POPUP_OPTIONS, Some(state.popup_selected))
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
        .build_with_layer(theme, overlay_layer);

    let chevron_popup_focused = state.focus.is_focused("inp-popup-chev");
    let chevron_popup = MacPopUpButton::chevron_only(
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
    .build_with_layer(theme, overlay_layer);

    let pulldown_focused = state.focus.is_focused("inp-pulldown");
    let pulldown_btn = MacPullDownButton::new(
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
    .build_with_layer(theme, overlay_layer);

    let menus_row = row()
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
        );

    let steppers_row = row()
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
        );

    let swatches: Vec<_> = MacAccent::ALL
        .iter()
        .take(8)
        .map(|a| a.color(theme.dark, theme.high_contrast))
        .collect();

    let wells_row = row()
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
        );

    let band_live = stage_card(
        theme.tr(
            "3-State Liquid Glass Inputs & Live Focus Handoff",
            "三态液态玻璃输入框与全局焦点交接",
        ),
        Some(theme.tr(
            "Click any field to type, move the accent-blue caret with arrow keys or pointer clicks, or clear a search query while keeping focus.",
            "点击任意输入框即可输入文本，支持方向键与鼠标定位蓝色呼吸光标，点击搜索清除按钮后焦点自动保留。",
        )),
        theme,
        col()
            .w_full()
            .gap(14.0)
            .child(inner_bento_panel(
                theme.tr(
                    "Rest · Hovered · Focused (Solid & Breathing Caret)",
                    "静息 · 悬停 · 聚焦（实心与呼吸光标对照）",
                ),
                true,
                theme,
                three_state_showcase,
            ))
            .child(inner_bento_panel(
                theme.tr(
                    "Text, Password, Search Fields & Combo Box",
                    "文本、密码、多样式搜索框与组合框",
                ),
                true,
                theme,
                fields_grid,
            ))
            .child(inner_bento_panel(
                theme.tr("Segmented Controls", "分段控制器"),
                false,
                theme,
                seg_row,
            ))
            .child(inner_bento_panel(
                theme.tr("Pop-Up & Pull-Down Menus", "弹出与下拉菜单按钮"),
                false,
                theme,
                menus_row,
            ))
            .child(inner_bento_panel(
                theme.tr("Steppers", "数值步进器"),
                false,
                theme,
                steppers_row,
            ))
            .child(inner_bento_panel(
                theme.tr("Color Wells, Color Wheel & Image Well", "颜色井、色轮与图像井"),
                false,
                theme,
                wells_row,
            )),
    );

    // Band 2: 5-Size Scale Strip
    let sample_edit = TextEdit::new("Tahoe 27.0");
    let size_strip = stage_card(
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
                MacTextField::new(&sample_edit)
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
    );

    // Band 3: Interactive State Matrix (Focus specimens strictly obey global FocusManager so
    // scrolling or inspecting the page NEVER mounts simultaneous fake blue rings / carets!)
    let state_matrix = stage_card(
        theme.tr(
            "Interactive State Matrix",
            "五态交互状态矩阵",
        ),
        None,
        theme,
        col()
            .w_full()
            .gap(12.0)
            .child(build_forced_state_row("Text Field", theme, |st| {
                let key = format!("inp-mat-tf-{st:?}");
                let eff = if st == ControlState::Focus {
                    if state.focus.is_focused(&key) {
                        ControlState::Focus
                    } else {
                        ControlState::Rest
                    }
                } else {
                    st
                };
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
                let eff = if st == ControlState::Focus {
                    if state.focus.is_focused(&key) {
                        ControlState::Focus
                    } else {
                        ControlState::Rest
                    }
                } else {
                    st
                };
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
                let eff = if st == ControlState::Focus {
                    if state.focus.is_focused(&key) {
                        ControlState::Focus
                    } else {
                        ControlState::Rest
                    }
                } else {
                    st
                };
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
    );

    let alignment_bench = build_alignment_bench(BenchKind::Segmented, state);
    let refraction_lab = build_refraction_sandbox(BenchKind::Segmented, state);

    col()
        .key("page-inputs-root")
        .w_full()
        .gap(16.0)
        .child(header)
        .child(band_live)
        .child(size_strip)
        .child(state_matrix)
        .child(alignment_bench)
        .child(refraction_lab)
        .child(
            text(theme.tr(
                "Tip: open dropdown menus and color pickers float above the canvas layer.",
                "提示：弹出菜单与取色面板会在画布顶层浮起展示。",
            ))
            .font(MacTypography::style(MacTextRole::Caption1, false))
            .color(palette.label_tertiary),
        )
}

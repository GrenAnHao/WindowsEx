//! Apple-style visual Smart Stack Editor with Liquid Glass carousel preview, overhanging
//! circular remove badges, wheel page relay, one-click / drag-to-desktop detach, and `2x5`
//! matching-size Add Widget grid.

use rune::{Color, El, ScrollFade, ScrollSpec, Spring, TextStyle, col, el, icon, row, spacer, text};
use shell_widget_ir::{SfSymbol, WidgetSize, WidgetTree};

use crate::colors::{
    accent_blue_for, fg_muted, fg_primary, fg_secondary, popover_card_border,
    popover_card_fill_accessible, popover_hover_fill, popover_separator,
    widget_stack_editor_controls,
};
use crate::i18n::UiLocale;
use crate::tokens::{CC_GAP_DIP, CC_PAD_DIP};
use crate::widget_renderer::{WidgetGalleryTemplate, icon_for_sf_symbol};

use super::model::{PopoverContent, PopoverState};
use super::stack_editor_carousel::render_carousel_row;

/// Default width (DIPs) of the visual Smart Stack Editor popover panel.
pub const STACK_EDITOR_WIDTH_DIP: f32 = 368.0;
/// Default height (DIPs) of the visual Smart Stack Editor popover panel.
pub const STACK_EDITOR_HEIGHT_DIP: f32 = 486.0;

/// Single widget slot inside an active Smart Stack.
#[derive(Clone, Debug, PartialEq)]
pub struct StackEditorEntryView {
    pub instance_id: u64,
    pub widget_id: String,
    pub display_name: String,
    pub enabled: bool,
    pub tree: Option<WidgetTree>,
}

/// Interactive Smart Stack mutation emitted by [`StackEditorState`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StackEditorAction {
    ToggleSmartRotate(u64, bool),
    SelectActive {
        card_id: u64,
        index: usize,
    },
    ToggleEntryEnabled {
        card_id: u64,
        instance_id: u64,
        enabled: bool,
    },
    RemoveEntry {
        card_id: u64,
        instance_id: u64,
    },
    DetachEntry {
        card_id: u64,
        instance_id: u64,
        screen_px: Option<(i32, i32)>,
    },
    MoveEntry {
        card_id: u64,
        instance_id: u64,
        delta: i32,
    },
    AddWidget {
        card_id: u64,
        widget_id: String,
    },
}

/// Interactive state rendered inside [`PopoverContent::StackEditor`].
#[derive(Clone, Debug, PartialEq)]
pub struct StackEditorState {
    pub card_id: u64,
    pub size: WidgetSize,
    pub smart_rotate: bool,
    pub active_index: usize,
    pub entries: Vec<StackEditorEntryView>,
    pub available_templates: Vec<WidgetGalleryTemplate>,
    pub show_add_grid: bool,
    pub drag_active_instance: Option<u64>,
    pub drag_offset_dip: [f32; 2],
    pub drag_outside: bool,
    pub locale: UiLocale,
}

/// Returns dynamic `(width, height)` DIPs tuned to the stack card's preview aspect ratio.
pub fn stack_editor_size_dip(ed: &StackEditorState) -> (f32, f32) {
    if matches!(
        ed.size,
        WidgetSize::Medium | WidgetSize::Large | WidgetSize::XLarge
    ) {
        (424.0, 496.0)
    } else {
        (STACK_EDITOR_WIDTH_DIP, STACK_EDITOR_HEIGHT_DIP)
    }
}

pub(super) fn stack_editor_body(
    s: &PopoverState,
    ed: &StackEditorState,
    dark: bool,
    reduce_transparency: bool,
) -> El {
    let strings = ed.locale.strings();
    let pri = fg_primary(dark);
    let sec = fg_secondary(dark);
    let mut_fg = fg_muted(dark);
    let card_bg = popover_card_fill_accessible(dark, reduce_transparency);
    let card_border = popover_card_border(dark);
    let hover_bg = popover_hover_fill(dark);
    let sep = popover_separator(dark);
    let accent = accent_blue_for(dark);
    let (apple_green, _red_minus, knob_white) = widget_stack_editor_controls();

    let header = render_stack_editor_header(ed, pri, sec, card_bg, hover_bg, accent);

    let body = if ed.show_add_grid {
        render_add_2x5_grid(ed, pri, mut_fg, card_bg, card_border, hover_bg)
    } else {
        let total = ed.entries.len();
        let active_idx = if total > 0 { ed.active_index % total } else { 0 };
        let carousel = render_carousel_row(
            s,
            ed,
            active_idx,
            dark,
            reduce_transparency,
            pri,
            sec,
            mut_fg,
            card_border,
            knob_white,
        );
        let action_bar = render_stack_action_bar(
            ed,
            active_idx,
            pri,
            sec,
            card_bg,
            card_border,
            hover_bg,
            sep,
            apple_green,
            knob_white,
        );
        let rotate_row = render_smart_rotate_switch(
            ed,
            pri,
            card_bg,
            card_border,
            hover_bg,
            sep,
            apple_green,
            knob_white,
        );
        col()
            .w_full()
            .gap(8.0)
            .child(carousel)
            .child(
                row()
                    .w_full()
                    .center()
                    .child(
                        text(strings.widget_stack_detach_hint)
                            .font(TextStyle::new(10.8, 480.0))
                            .color(mut_fg),
                    ),
            )
            .child(action_bar)
            .child(rotate_row)
    };

    col()
        .key("popover-stack-editor")
        .w_full()
        .h_full()
        .padding(CC_PAD_DIP)
        .gap(CC_GAP_DIP)
        .child(header)
        .child(el().w_full().h(1.0).fill(sep))
        .child(body.grow(1.0).min_h(0.0))
}

fn render_stack_editor_header(
    ed: &StackEditorState,
    pri: Color,
    sec: Color,
    card_bg: Color,
    hover_bg: Color,
    accent: Color,
) -> El {
    let strings = ed.locale.strings();
    row()
        .w_full()
        .items_center()
        .gap(8.0)
        .child(
            row()
                .key("stack-ed-toggle-add")
                .role("button")
                .label(if ed.show_add_grid {
                    strings.widget_stack_back
                } else {
                    strings.widget_stack_add
                })
                .size(28.0, 28.0)
                .center()
                .radius(14.0)
                .fill(card_bg)
                .hover(hover_bg)
                .hit()
                .on_press(|st: &mut PopoverState| {
                    if let PopoverContent::StackEditor(inner) = &mut st.content {
                        inner.show_add_grid = !inner.show_add_grid;
                    }
                })
                .motion(Spring::NONE)
                .child(
                    icon(
                        icon_for_sf_symbol(if ed.show_add_grid {
                            SfSymbol::ChevronUp
                        } else {
                            SfSymbol::Plus
                        }),
                        13.0,
                    )
                    .color(pri),
                ),
        )
        .child(
            row()
                .grow(1.0)
                .min_w(0.0)
                .gap(6.0)
                .items_center()
                .child(
                    text(if ed.show_add_grid {
                        strings.widget_stack_add_grid_title
                    } else {
                        strings.widget_stack_edit_title
                    })
                    .font(TextStyle::new(14.5, 700.0))
                    .color(pri)
                    .truncate(),
                )
                .child(
                    row()
                        .h(18.0)
                        .px(6.0)
                        .center()
                        .radius(9.0)
                        .fill(card_bg)
                        .child(
                            text(format!("{}", ed.entries.len()))
                                .font(TextStyle::new(10.5, 650.0))
                                .color(sec),
                        ),
                ),
        )
        .child(
            row()
                .key("stack-ed-done")
                .role("button")
                .label(strings.widget_stack_done)
                .h(28.0)
                .px(12.0)
                .center()
                .radius(14.0)
                .fill(accent)
                .hover(accent)
                .hit()
                .on_press(|st: &mut PopoverState| {
                    if let Some(cb) = &st.callbacks.on_dismiss {
                        cb();
                    }
                })
                .motion(Spring::NONE)
                .child(
                    text(strings.widget_stack_done)
                        .font(TextStyle::new(12.0, 650.0))
                        .color(Color::WHITE),
                ),
        )
}

#[allow(clippy::too_many_arguments)]
fn render_stack_action_bar(
    ed: &StackEditorState,
    active_idx: usize,
    pri: Color,
    sec: Color,
    card_bg: Color,
    card_border: Color,
    hover_bg: Color,
    sep: Color,
    apple_green: Color,
    knob_white: Color,
) -> El {
    let strings = ed.locale.strings();
    let card_id = ed.card_id;
    let total = ed.entries.len();
    let can_remove = total > 1;
    let active_entry = ed.entries.get(active_idx);
    let active_inst = active_entry.map(|e| e.instance_id).unwrap_or(0);
    let active_enabled = active_entry.is_some_and(|e| e.enabled);
    let next_enabled = !active_enabled;

    let mut action_bar = row()
        .w_full()
        .h(34.0)
        .px(10.0)
        .gap(6.0)
        .items_center()
        .radius(11.0)
        .fill(card_bg)
        .border(1.0, card_border);

    if can_remove {
        action_bar = action_bar.child(
            row()
                .key("stack-ed-detach")
                .role("button")
                .label(strings.widget_stack_detach)
                .h(24.0)
                .px(10.0)
                .gap(4.0)
                .center()
                .radius(7.0)
                .hover(hover_bg)
                .hit()
                .on_press(move |st: &mut PopoverState| {
                    if let Some(cb) = &st.callbacks.on_stack_editor_action {
                        cb(StackEditorAction::DetachEntry {
                            card_id,
                            instance_id: active_inst,
                            screen_px: None,
                        });
                    }
                })
                .motion(Spring::NONE)
                .child(icon(icon_for_sf_symbol(SfSymbol::ExternalLink), 11.5).color(pri))
                .child(
                    text(strings.widget_stack_detach)
                        .font(TextStyle::new(11.5, 600.0))
                        .color(pri),
                ),
        );
    }

    action_bar
        .child(spacer())
        .child(render_stack_reorder_button(
            card_id,
            active_inst,
            active_idx,
            total,
            -1,
            sec,
            hover_bg,
        ))
        .child(render_stack_reorder_button(
            card_id,
            active_inst,
            active_idx,
            total,
            1,
            sec,
            hover_bg,
        ))
        .child(
            text(strings.widget_stack_enabled)
                .font(TextStyle::new(11.5, 520.0))
                .color(sec),
        )
        .child(
            row()
                .key(format!("stack-ed-en-{active_inst}"))
                .role("switch")
                .label(strings.widget_stack_enabled)
                .w(34.0)
                .h(20.0)
                .padding(2.0)
                .radius(10.0)
                .fill(if active_enabled { apple_green } else { sep })
                .items_center()
                .hit()
                .on_press(move |st: &mut PopoverState| {
                    if let PopoverContent::StackEditor(inner) = &mut st.content
                        && let Some(e) = inner.entries.iter_mut().find(|x| x.instance_id == active_inst)
                    {
                        e.enabled = next_enabled;
                    }
                    if let Some(cb) = &st.callbacks.on_stack_editor_action {
                        cb(StackEditorAction::ToggleEntryEnabled {
                            card_id,
                            instance_id: active_inst,
                            enabled: next_enabled,
                        });
                    }
                })
                .motion(Spring::NONE)
                .child(if active_enabled {
                    el().grow(1.0)
                } else {
                    el().w(0.0)
                })
                .child(el().size(16.0, 16.0).radius(8.0).fill(knob_white)),
        )
}

fn render_stack_reorder_button(
    card_id: u64,
    active_inst: u64,
    active_idx: usize,
    total: usize,
    delta: i32,
    sec: Color,
    hover_bg: Color,
) -> El {
    let (key_tag, lbl, sym) = if delta < 0 {
        ("up", "Move up", SfSymbol::ChevronUp)
    } else {
        ("down", "Move down", SfSymbol::ChevronDown)
    };
    row()
        .key(format!("stack-ed-{key_tag}-{active_inst}"))
        .role("button")
        .label(lbl)
        .size(24.0, 24.0)
        .center()
        .radius(6.0)
        .hover(hover_bg)
        .hit()
        .on_press(move |st: &mut PopoverState| {
            let can_move = if delta < 0 {
                active_idx > 0
            } else {
                active_idx + 1 < total
            };
            if can_move {
                let target_idx = if delta < 0 { active_idx - 1 } else { active_idx + 1 };
                st.stack_editor_scroll.retarget(target_idx as f32);
                if let PopoverContent::StackEditor(inner) = &mut st.content
                    && active_idx < inner.entries.len()
                    && target_idx < inner.entries.len()
                {
                    inner.entries.swap(active_idx, target_idx);
                    inner.active_index = target_idx;
                }
                if let Some(cb) = &st.callbacks.on_stack_editor_action {
                    cb(StackEditorAction::MoveEntry {
                        card_id,
                        instance_id: active_inst,
                        delta,
                    });
                }
            }
        })
        .motion(Spring::NONE)
        .child(icon(icon_for_sf_symbol(sym), 11.5).color(sec))
}

#[allow(clippy::too_many_arguments)]
fn render_smart_rotate_switch(
    ed: &StackEditorState,
    pri: Color,
    card_bg: Color,
    card_border: Color,
    hover_bg: Color,
    sep: Color,
    apple_green: Color,
    knob_white: Color,
) -> El {
    let strings = ed.locale.strings();
    let card_id = ed.card_id;
    let next_rotate = !ed.smart_rotate;
    row()
        .key("stack-ed-smart-rotate")
        .role("switch")
        .label(strings.widget_stack_smart_rotate)
        .w_full()
        .h(38.0)
        .px(12.0)
        .items_center()
        .radius(11.0)
        .fill(card_bg)
        .hover(hover_bg)
        .border(1.0, card_border)
        .hit()
        .on_press(move |st: &mut PopoverState| {
            if let PopoverContent::StackEditor(inner) = &mut st.content {
                inner.smart_rotate = next_rotate;
            }
            if let Some(cb) = &st.callbacks.on_stack_editor_action {
                cb(StackEditorAction::ToggleSmartRotate(card_id, next_rotate));
            }
        })
        .motion(Spring::NONE)
        .child(
            text(strings.widget_stack_smart_rotate)
                .font(TextStyle::new(13.0, 560.0))
                .color(pri)
                .grow(1.0),
        )
        .child(
            row()
                .w(40.0)
                .h(22.0)
                .padding(2.0)
                .radius(11.0)
                .fill(if ed.smart_rotate { apple_green } else { sep })
                .items_center()
                .child(if ed.smart_rotate {
                    el().grow(1.0)
                } else {
                    el().w(0.0)
                })
                .child(el().size(18.0, 18.0).radius(9.0).fill(knob_white)),
        )
}

fn render_add_2x5_grid(
    ed: &StackEditorState,
    pri: Color,
    mut_fg: Color,
    card_bg: Color,
    card_border: Color,
    hover_bg: Color,
) -> El {
    let matching: Vec<&WidgetGalleryTemplate> = ed
        .available_templates
        .iter()
        .filter(|t| t.supported_sizes.contains(&ed.size))
        .take(12)
        .collect();
    let card_id = ed.card_id;

    let mut grid = col().w_full().gap(8.0);
    for pair in matching.chunks(2) {
        let mut r = row().w_full().gap(8.0);
        for (idx, tpl) in pair.iter().enumerate() {
            let wid = tpl.widget_id.clone();
            r = r.child(
                col()
                    .key(format!("stack-add-{wid}-{idx}"))
                    .role("button")
                    .label(format!("Add {}", tpl.display_name))
                    .grow(1.0)
                    .min_w(0.0)
                    .min_h(60.0)
                    .padding(10.0)
                    .gap(4.0)
                    .center()
                    .radius(12.0)
                    .fill(card_bg)
                    .hover(hover_bg)
                    .border(1.0, card_border)
                    .hit()
                    .on_press(move |st: &mut PopoverState| {
                        let next_idx = if let PopoverContent::StackEditor(inner) = &mut st.content {
                            inner.show_add_grid = false;
                            inner.entries.len()
                        } else {
                            0
                        };
                        st.stack_editor_scroll.retarget(next_idx as f32);
                        if let Some(cb) = &st.callbacks.on_stack_editor_action {
                            cb(StackEditorAction::AddWidget {
                                card_id,
                                widget_id: wid.clone(),
                            });
                        }
                    })
                    .motion(Spring::NONE)
                    .child(icon(icon_for_sf_symbol(SfSymbol::Plus), 14.0).color(pri))
                    .child(
                        text(tpl.display_name.clone())
                            .font(TextStyle::new(12.0, 600.0))
                            .color(pri)
                            .truncate(),
                    ),
            );
        }
        if pair.len() == 1 {
            r = r.child(el().grow(1.0).min_w(0.0));
        }
        grid = grid.child(r);
    }

    if matching.is_empty() {
        grid = grid.child(
            text("No compatible widgets for this card size.")
                .font(TextStyle::new(12.0, 450.0))
                .color(mut_fg),
        );
    }

    col()
        .w_full()
        .scroll(ScrollSpec::default())
        .scroll_fade(ScrollFade::feather(18.0))
        .child(grid)
}

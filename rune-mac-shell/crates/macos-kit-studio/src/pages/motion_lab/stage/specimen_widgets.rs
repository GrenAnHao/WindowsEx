//! Specimen status badge and 1x live interactive control builders for Motion Lab.

use std::time::Duration;

use macos_kit::controls::{
    ButtonRole, MacButton, MacIconButton, MacSearchField, MacSegmentedControl, MacSlider,
    MacSwitch, SearchFieldStyle, SwitchFrameSample,
};
use macos_kit::icons::MacIcon;
use macos_kit::materials::{apply_liquid_glass_for_component, apply_toolbar_focus_ring};
use macos_kit::overlays::{MacPopover, PopoverArrowAlignment, PopoverEdge};
use macos_kit::tokens::colors::srgb_rgba;
use macos_kit::tokens::glass::{GlassTier, InputSurfaceState, input_surface_spec};
use macos_kit::tokens::sizes::CURSOR_HEIGHT;
use macos_kit::tokens::typography::{MacTextRole, MacTextStyleExt, MacTypography};
use macos_kit::{ControlSize, MacTheme, OpticalComponentKind, SurfaceContext};
use rune::{Color, El, Key, KeyEvent, Tx, col, el, icon, row, text, text_input};
use shell_ui::optical_lab::{LabSpecimenKind, PopoverArrowAlign, PopoverArrowSide};

use crate::state::StudioState;

pub(super) fn build_stage_status_badge(state: &StudioState, theme: &MacTheme) -> El {
    let pal = theme.palette();
    let label = match state.lab_specimen {
        LabSpecimenKind::Switch => {
            if state.lab_switch_on {
                "ON".to_owned()
            } else {
                "OFF".to_owned()
            }
        }
        LabSpecimenKind::Slider => format!("{:.0}%", state.lab_slider_val * 100.0),
        LabSpecimenKind::CenterSlider => format!("{:+.2}", state.lab_center_slider_val),
        LabSpecimenKind::Segmented => ["Compact", "Standard", "Liquid"]
            [state.lab_segmented_idx.min(2)]
        .to_owned(),
        LabSpecimenKind::SearchField => {
            let n = state.lab_search_edit.text.chars().count();
            if n == 0 {
                theme.tr("Empty", "空").to_owned()
            } else {
                format!("{n} chars")
            }
        }
        LabSpecimenKind::TextField => {
            let n = state.lab_input_edit.text.chars().count();
            format!("{n} chars")
        }
        LabSpecimenKind::GlassButton => format!("×{}", state.lab_button_clicks),
        LabSpecimenKind::Popover12Way => "12-Way".to_owned(),
        LabSpecimenKind::FloatingBar => {
            if state.lab_player_playing {
                format!("Playing {:.0}%", state.lab_player_progress * 100.0)
            } else {
                format!("Paused {:.0}%", state.lab_player_progress * 100.0)
            }
        }
        LabSpecimenKind::FreeLens => format!(
            "({:+.0}, {:+.0}) px",
            state.lab_free_lens_offset[0], state.lab_free_lens_offset[1]
        ),
    };
    text(label)
        .font(MacTypography::single_line(MacTextRole::Caption2, false).tabular_nums())
        .color(pal.label_tertiary)
}

pub(super) fn build_real_stage_widget(state: &StudioState) -> El {
    let theme = &state.theme;
    let stage_ui_theme = theme
        .with_size(ControlSize::ExtraLarge)
        .with_context(SurfaceContext::OverGlass);
    let compact_ui_theme = theme
        .with_size(ControlSize::Small)
        .with_context(SurfaceContext::OverGlass);
    let hairline = stage_ui_theme.hairline_dip();
    let eff_ts = if theme.reduce_motion {
        1.0
    } else {
        state.lab_spec.physics.time_scale.clamp(0.05, 4.0)
    };
    let active_presence = state
        .lab_spec
        .physics
        .active_lock
        .unwrap_or(state.lab_osc.active_spring.value)
        .clamp(0.0, 1.0);

    let widget = match state.lab_specimen {
        LabSpecimenKind::Switch => build_switch_specimen(state, theme, active_presence),
        LabSpecimenKind::Slider => build_slider_specimen(state, &stage_ui_theme),
        LabSpecimenKind::CenterSlider => build_center_slider_specimen(state, &stage_ui_theme),
        LabSpecimenKind::Segmented => build_segmented_specimen(state, &stage_ui_theme),
        LabSpecimenKind::SearchField => {
            build_search_field_specimen(state, &stage_ui_theme, hairline)
        }
        LabSpecimenKind::TextField => build_text_field_specimen(state, &stage_ui_theme, hairline),
        LabSpecimenKind::GlassButton => {
            build_glass_button_specimen(state, &stage_ui_theme, hairline)
        }
        LabSpecimenKind::Popover12Way => {
            build_popover_12way_specimen(state, &stage_ui_theme, &compact_ui_theme)
        }
        LabSpecimenKind::FloatingBar => {
            build_floating_bar_specimen(state, &stage_ui_theme, &compact_ui_theme, hairline)
        }
        LabSpecimenKind::FreeLens => el(),
    };

    el().key("lab-1x-real-widget-host")
        .w_full()
        .h_full()
        .center()
        .time_scale(eff_ts)
        .child(widget)
}

fn stage_caption_pill(label: String, theme: &MacTheme, hairline: f32) -> El {
    let pal = theme.palette();
    row()
        .px(10.0)
        .h(22.0)
        .center_y()
        .radius(11.0)
        .fill(if theme.dark {
            srgb_rgba(18, 20, 28, 0.56)
        } else {
            srgb_rgba(255, 255, 255, 0.72)
        })
        .border(hairline, Color::WHITE.alpha(0.18))
        .child(
            text(label)
                .font(MacTypography::single_line(MacTextRole::Caption2, false))
                .color(pal.label_primary),
        )
}

fn switch_frame_sample(state: &StudioState, theme: &MacTheme, lens_presence: f32) -> SwitchFrameSample {
    let vel_sx = if theme.reduce_motion {
        1.0
    } else {
        1.0 + (state.lab_osc.pos_spring.velocity.abs()
            * 0.08
            * state.lab_spec.physics.velocity_stretch)
            .clamp(0.0, 0.14)
    };
    SwitchFrameSample {
        position: state.lab_osc.pos_spring.value,
        track_blend: state.lab_osc.pos_spring.value.clamp(0.0, 1.0),
        lens_presence,
        scale_x: vel_sx,
        scale_y: 1.0 / vel_sx.sqrt(),
        is_animating: true,
    }
}

fn build_switch_specimen(state: &StudioState, theme: &MacTheme, active_presence: f32) -> El {
    let sw_theme = theme
        .with_size(ControlSize::ExtraLarge)
        .with_context(SurfaceContext::ContentArea);
    let mut sw = MacSwitch::new(state.lab_switch_on)
        .key("lab-live-switch")
        .size(ControlSize::ExtraLarge)
        .hide_label()
        .on_toggle_tx(|s: &mut StudioState, tx: &mut Tx| {
            let next = !s.lab_switch_on;
            s.trigger_lab_switch_toggle(next);
            tx.wake_after(Duration::ZERO);
        });
    match state.lab_spec.physics.active_lock {
        Some(lock) => {
            sw = sw.interaction_sample(switch_frame_sample(state, theme, lock.clamp(0.0, 1.0)));
        }
        None if state.lab_osc.flick.active => {
            sw = sw.interaction_sample(switch_frame_sample(state, theme, active_presence));
        }
        None => {}
    }
    sw.build(&sw_theme)
}

fn build_slider_specimen(state: &StudioState, stage_ui_theme: &MacTheme) -> El {
    let val = if state.lab_osc.flick.active {
        state.lab_osc.pos_spring.value.clamp(0.0, 1.0)
    } else {
        state.lab_slider_val
    };
    MacSlider::new("lab-live-slider", val)
        .size(ControlSize::ExtraLarge)
        .width(244.0)
        .hide_label()
        .dragging(
            state.lab_spec.physics.active_lock.is_some()
                || state.lab_slider_dragging
                || state.lab_osc.flick.active,
        )
        .on_change_tx(|s: &mut StudioState, v, done, tx| {
            s.lab_slider_val = v;
            s.lab_slider_dragging = !done;
            s.lab_dragging = !done;
            if !done {
                s.lab_osc.pos_spring.snap(v);
                if s.lab_spec.physics.active_lock.is_none() {
                    s.lab_osc
                        .active_spring
                        .set_target_with_motion(1.0, s.theme.reduce_motion);
                }
            } else {
                s.lab_osc
                    .set_position_target(v, &s.lab_spec.physics, s.theme.reduce_motion);
                if s.lab_spec.physics.active_lock.is_none() {
                    s.lab_osc
                        .active_spring
                        .set_target_with_motion(0.0, s.theme.reduce_motion);
                }
            }
            tx.wake_after(Duration::ZERO);
        })
        .build(stage_ui_theme)
}

fn build_center_slider_specimen(state: &StudioState, stage_ui_theme: &MacTheme) -> El {
    let val = if state.lab_osc.flick.active {
        state.lab_osc.pos_spring.value.clamp(-1.0, 1.0)
    } else {
        state.lab_center_slider_val
    };
    MacSlider::new("lab-live-center-slider", val)
        .range(-1.0..=1.0)
        .center_biased(true)
        .ticks(Some(9))
        .size(ControlSize::ExtraLarge)
        .width(244.0)
        .hide_label()
        .dragging(
            state.lab_spec.physics.active_lock.is_some()
                || state.lab_center_slider_dragging
                || state.lab_osc.flick.active,
        )
        .on_change_tx(|s: &mut StudioState, v, done, tx| {
            s.lab_center_slider_val = v;
            s.lab_center_slider_dragging = !done;
            s.lab_dragging = !done;
            if !done {
                s.lab_osc.pos_spring.snap(v);
                if s.lab_spec.physics.active_lock.is_none() {
                    s.lab_osc
                        .active_spring
                        .set_target_with_motion(1.0, s.theme.reduce_motion);
                }
            } else {
                s.lab_osc
                    .set_position_target(v, &s.lab_spec.physics, s.theme.reduce_motion);
                if s.lab_spec.physics.active_lock.is_none() {
                    s.lab_osc
                        .active_spring
                        .set_target_with_motion(0.0, s.theme.reduce_motion);
                }
            }
            tx.wake_after(Duration::ZERO);
        })
        .build(stage_ui_theme)
}

fn build_segmented_specimen(state: &StudioState, stage_ui_theme: &MacTheme) -> El {
    let mut seg = MacSegmentedControl::new(
        &["Compact", "Standard", "Liquid"],
        Some(state.lab_segmented_idx),
    )
    .key("lab-live-segmented")
    .size(ControlSize::ExtraLarge)
    .width(264.0)
    .on_select_tx(|s: &mut StudioState, idx, tx| {
        s.trigger_lab_segmented_select(idx);
        tx.wake_after(Duration::ZERO);
    });
    if let Some(lock) = state.lab_spec.physics.active_lock {
        seg = seg.scrub_lens_presence(lock.clamp(0.0, 1.0));
    }
    seg.build(stage_ui_theme)
}

fn build_search_field_specimen(
    state: &StudioState,
    stage_ui_theme: &MacTheme,
    hairline: f32,
) -> El {
    let field = MacSearchField::new(&state.lab_search_edit)
        .key("lab-live-search")
        .field_style(SearchFieldStyle::ToolbarPill)
        .size(ControlSize::ExtraLarge)
        .width(Some(252.0))
        .placeholder(stage_ui_theme.tr("Search Liquid Glass...", "搜索液态玻璃..."))
        .on_edit(|s: &mut StudioState| &mut s.lab_search_edit)
        .on_change(|s: &mut StudioState, tx| {
            let t = if s.lab_search_edit.text.is_empty() {
                0.0
            } else {
                1.0
            };
            s.lab_osc
                .set_position_target(t, &s.lab_spec.physics, s.theme.reduce_motion);
            tx.wake_after(Duration::ZERO);
        })
        .on_submit(|s: &mut StudioState, tx| {
            s.lab_search_submitted = Some(s.lab_search_edit.text.clone());
            s.trigger_lab_button_pulse();
            tx.wake_after(Duration::ZERO);
        })
        .on_clear(|s: &mut StudioState, tx| {
            s.lab_search_edit.clear();
            s.lab_search_submitted = None;
            s.lab_osc
                .set_position_target(0.0, &s.lab_spec.physics, s.theme.reduce_motion);
            tx.wake_after(Duration::ZERO);
        })
        .build(stage_ui_theme);

    let sub = if let Some(q) = &state.lab_search_submitted
        && !q.is_empty()
    {
        format!("{}: {q}", stage_ui_theme.tr("Submitted", "已提交搜索"))
    } else {
        stage_ui_theme
            .tr("Type to search · Press Return", "输入关键词 · 按回车提交")
            .to_owned()
    };
    col()
        .gap(10.0)
        .center()
        .child(field)
        .child(stage_caption_pill(sub, &state.theme, hairline))
}

fn build_text_field_editor(
    state: &StudioState,
    stage_ui_theme: &MacTheme,
    placeholder_color: Color,
) -> El {
    let pal = stage_ui_theme.palette();
    let style = MacTypography::control_label(ControlSize::ExtraLarge, false).lh(16.0);
    let cursor_h = CURSOR_HEIGHT.for_size(ControlSize::ExtraLarge);
    let caret_c = state.theme.accent_color();
    let sel_bg = caret_c.alpha(0.28);
    let editor = text_input(&state.lab_input_edit, style)
        .single_line()
        .role("textbox")
        .key("lab-live-textfield-input")
        .label(stage_ui_theme.tr("Liquid Glass Input", "液态玻璃文本输入框"))
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .min_h(cursor_h)
        .color(pal.label_primary)
        .placeholder(
            stage_ui_theme.tr("Type anything here...", "在这里直接输入文字..."),
            placeholder_color,
        )
        .caret(caret_c, sel_bg)
        .on_edit(|s: &mut StudioState| &mut s.lab_input_edit)
        .on_input_change(|s: &mut StudioState, tx| {
            let t = if s.lab_input_edit.text.is_empty() {
                0.0
            } else {
                1.0
            };
            s.lab_osc
                .set_position_target(t, &s.lab_spec.physics, s.theme.reduce_motion);
            tx.wake_after(Duration::ZERO);
        })
        .on_submit(|s: &mut StudioState, tx| {
            s.lab_input_submitted = Some(s.lab_input_edit.text.clone());
            s.trigger_lab_button_pulse();
            tx.wake_after(Duration::ZERO);
        })
        .on_input_key(|s: &mut StudioState, ev: &KeyEvent, tx: &mut Tx| {
            if ev.key == Key::Escape {
                if !s.lab_input_edit.text.is_empty() {
                    s.lab_input_edit.clear();
                    s.lab_input_edit.focused = true;
                    tx.instant();
                } else {
                    s.lab_input_edit.focused = false;
                    tx.blur();
                }
                return true;
            }
            false
        });

    row()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .h(38.0)
        .center_y()
        .clip_rounded(0.0)
        .child(editor)
}

fn build_text_field_specimen(
    state: &StudioState,
    stage_ui_theme: &MacTheme,
    hairline: f32,
) -> El {
    let theme = &state.theme;
    let pal = stage_ui_theme.palette();
    let input_state = if state.lab_input_edit.focused {
        InputSurfaceState::Focused
    } else {
        InputSurfaceState::Rest
    };
    let ispec = input_surface_spec(
        input_state,
        stage_ui_theme.dark,
        stage_ui_theme.reduce_transparency,
        stage_ui_theme.high_contrast,
    );
    let value_row = build_text_field_editor(state, stage_ui_theme, ispec.placeholder_color);

    let mut input_row = row()
        .key("lab-live-textfield")
        .w(248.0)
        .h(38.0)
        .px(12.0)
        .gap(6.0)
        .center_y()
        .child(value_row);

    if !state.lab_input_edit.text.is_empty() {
        input_row = input_row.child(
            el().key("lab-live-textfield-clear")
                .role("button")
                .label(stage_ui_theme.tr("Clear input", "清除输入"))
                .size(16.0, 16.0)
                .center()
                .radius(8.0)
                .focusable(false)
                .hit()
                .on_press_tx(|s: &mut StudioState, tx: &mut Tx| {
                    s.lab_input_edit.clear();
                    s.lab_input_edit.focused = true;
                    s.lab_input_submitted = None;
                    s.lab_osc.set_position_target(
                        0.0,
                        &s.lab_spec.physics,
                        s.theme.reduce_motion,
                    );
                    tx.wake_after(Duration::ZERO);
                })
                .child(
                    icon(&MacIcon::XMARK_CIRCLE_FILL, 14.0)
                        .color(pal.label_secondary)
                        .a11y_hidden(),
                ),
        );
    }

    // Honor live Optical Lab tuning sliders (`Blur >= 12pt`, `Frost = 1.0`, `Tint >= 0.58`)
    // while elevating smoked background fill when focused so white/dark text stays >= 4.5:1
    // legible over the 45-degree rainbow stripes.
    let styled_row = if state.lab_input_edit.focused && !stage_ui_theme.reduce_transparency {
        input_row.fill(if stage_ui_theme.dark {
            srgb_rgba(34, 36, 46, 0.42)
        } else {
            srgb_rgba(255, 255, 255, 0.52)
        })
    } else {
        input_row
    };
    let glass_box = apply_liquid_glass_for_component(
        styled_row,
        stage_ui_theme,
        GlassTier::Small,
        OpticalComponentKind::TextField,
        11.0,
        None,
        1.0,
        [1.0, 1.0, 0.0, 0.0],
    )
    .border(ispec.border_width_dip, ispec.border_color);
    let mut glass_box = apply_toolbar_focus_ring(
        glass_box,
        state.lab_input_edit.focused,
        Some(11.0),
        stage_ui_theme,
    );
    if !state.lab_input_edit.focused {
        let ring_alpha = if theme.high_contrast { 0.85 } else { 0.40 };
        glass_box = glass_box
            .focus_within_ring(3.5, 0.0, theme.accent_color().alpha(ring_alpha))
            .focus_ring_radius(11.0);
    }

    let sub = if let Some(val) = &state.lab_input_submitted
        && !val.is_empty()
    {
        format!("{}: {val}", stage_ui_theme.tr("Confirmed", "已确认文本"))
    } else {
        stage_ui_theme
            .tr("Click to edit · Press Return", "点击编辑文字 · 按回车确认")
            .to_owned()
    };
    col()
        .gap(10.0)
        .center()
        .child(glass_box)
        .child(stage_caption_pill(sub, theme, hairline))
}

fn build_glass_button_specimen(
    state: &StudioState,
    stage_ui_theme: &MacTheme,
    hairline: f32,
) -> El {
    let theme = &state.theme;
    let pal = stage_ui_theme.palette();
    let main_btn = MacButton::new(stage_ui_theme.tr("Liquid Glass", "液态玻璃"))
        .key("lab-live-glass-btn")
        .icon(&MacIcon::SPARKLES)
        .role(ButtonRole::Glass)
        .size(ControlSize::ExtraLarge)
        .on_press_tx(|s: &mut StudioState, tx: &mut Tx| {
            s.trigger_lab_button_pulse();
            tx.wake_after(Duration::ZERO);
        })
        .build(stage_ui_theme);

    let orb_btn = MacIconButton::new(&MacIcon::PLAY)
        .key("lab-live-glass-icon-btn")
        .role(ButtonRole::Glass)
        .size(ControlSize::ExtraLarge)
        .circular(true)
        .label(stage_ui_theme.tr("Pulse", "脉冲测试"))
        .on_press_tx(|s: &mut StudioState, tx: &mut Tx| {
            s.trigger_lab_button_pulse();
            tx.wake_after(Duration::ZERO);
        })
        .build(stage_ui_theme);

    col()
        .gap(12.0)
        .center()
        .child(row().gap(10.0).center().child(main_btn).child(orb_btn))
        .child(
            row()
                .px(10.0)
                .h(22.0)
                .center_y()
                .radius(11.0)
                .fill(if theme.dark {
                    srgb_rgba(18, 20, 28, 0.56)
                } else {
                    srgb_rgba(255, 255, 255, 0.72)
                })
                .border(hairline, Color::WHITE.alpha(0.18))
                .child(
                    text(format!(
                        "{}: {}",
                        stage_ui_theme.tr("Presses", "点击次数"),
                        state.lab_button_clicks
                    ))
                    .font(MacTypography::single_line(MacTextRole::Caption2, false).tabular_nums())
                    .color(pal.label_primary),
                ),
        )
}

fn build_popover_12way_specimen(
    state: &StudioState,
    stage_ui_theme: &MacTheme,
    compact_ui_theme: &MacTheme,
) -> El {
    let pal = stage_ui_theme.palette();
    let pop_edge = match state.lab_popover_side {
        PopoverArrowSide::Top | PopoverArrowSide::None => PopoverEdge::Top,
        PopoverArrowSide::Bottom => PopoverEdge::Bottom,
        PopoverArrowSide::Left => PopoverEdge::Leading,
        PopoverArrowSide::Right => PopoverEdge::Trailing,
    };
    let pop_align = match state.lab_popover_align {
        PopoverArrowAlign::Start => PopoverArrowAlignment::Start,
        PopoverArrowAlign::Center => PopoverArrowAlignment::Center,
        PopoverArrowAlign::End => PopoverArrowAlignment::End,
    };
    let true_tone_row = row()
        .w_full()
        .justify_between()
        .center_y()
        .child(
            text(compact_ui_theme.tr("True Tone", "原彩显示"))
                .font(MacTypography::single_line(MacTextRole::Caption1, true))
                .color(pal.label_primary),
        )
        .child(
            MacSwitch::new(state.lab_popover_true_tone)
                .key("lab-live-pop-switch")
                .size(ControlSize::Small)
                .hide_label()
                .on_toggle_tx(|s: &mut StudioState, tx: &mut Tx| {
                    s.lab_popover_true_tone = !s.lab_popover_true_tone;
                    let target = if s.lab_popover_true_tone { 1.0 } else { 0.0 };
                    s.lab_osc.trigger_click_transit(
                        target,
                        &s.lab_spec.physics,
                        s.theme.reduce_motion,
                    );
                    tx.wake_after(Duration::ZERO);
                })
                .build(compact_ui_theme),
        );
    let exposure_slider = MacSlider::new("lab-live-pop-slider", state.lab_popover_exposure)
        .size(ControlSize::Small)
        .width(184.0)
        .hide_label()
        .on_change_tx(|s: &mut StudioState, v, done, tx| {
            s.lab_popover_exposure = v;
            if !done {
                s.lab_osc.pos_spring.snap(v);
            } else {
                s.lab_osc
                    .set_position_target(v, &s.lab_spec.physics, s.theme.reduce_motion);
            }
            tx.wake_after(Duration::ZERO);
        })
        .build(compact_ui_theme);

    MacPopover::new()
        .key("lab-live-popover")
        .title(compact_ui_theme.tr("Display Optics", "显示光学"))
        .edge(pop_edge)
        .arrow_alignment(pop_align)
        .show_arrow(true)
        .transient(false)
        .no_shadow_margin()
        .width(214.0)
        .padding(14.0)
        .gap(8.0)
        .child(true_tone_row)
        .child(exposure_slider)
        .build(stage_ui_theme)
}

fn build_floating_bar_specimen(
    state: &StudioState,
    stage_ui_theme: &MacTheme,
    compact_ui_theme: &MacTheme,
    hairline: f32,
) -> El {
    const TRACKS: [(&str, &str); 3] = [
        ("Tahoe Nocturne", "Spatial Audio · 03:42"),
        ("Snell Dispersion", "Optical Lab · 04:18"),
        ("Cupertino Dawn", "Mac Studio · 02:56"),
    ];
    let pal = stage_ui_theme.palette();
    let (title, subtitle) = TRACKS[state.lab_player_track_idx % TRACKS.len()];
    let play_icon = if state.lab_player_playing {
        &MacIcon::PAUSE
    } else {
        &MacIcon::PLAY
    };

    let artwork = el()
        .size(34.0, 34.0)
        .radius(9.0)
        .continuous_corners()
        .center()
        .gradient(srgb_rgba(0, 140, 255, 0.92), srgb_rgba(94, 92, 230, 0.92))
        .border(hairline, Color::WHITE.alpha(0.32))
        .child(
            icon(&MacIcon::SPEAKER_WAVE, 15.0)
                .color(Color::WHITE)
                .a11y_hidden(),
        );

    let prev_btn = MacIconButton::new(&MacIcon::CHEVRON_LEFT)
        .key("lab-player-prev")
        .role(ButtonRole::Glass)
        .size(ControlSize::Small)
        .circular(true)
        .label(compact_ui_theme.tr("Previous track", "上一首"))
        .on_press_tx(|s: &mut StudioState, tx: &mut Tx| {
            s.lab_player_track_idx = (s.lab_player_track_idx + 2) % 3;
            s.lab_player_progress = 0.0;
            s.trigger_lab_button_pulse();
            tx.wake_after(Duration::ZERO);
        })
        .build(compact_ui_theme);

    let play_btn = MacIconButton::new(play_icon)
        .key("lab-player-play")
        .role(ButtonRole::Glass)
        .size(ControlSize::Small)
        .circular(true)
        .on(state.lab_player_playing)
        .label(if state.lab_player_playing {
            compact_ui_theme.tr("Pause", "暂停")
        } else {
            compact_ui_theme.tr("Play", "播放")
        })
        .on_press_tx(|s: &mut StudioState, tx: &mut Tx| {
            s.lab_player_playing = !s.lab_player_playing;
            s.trigger_lab_button_pulse();
            tx.wake_after(Duration::ZERO);
        })
        .build(compact_ui_theme);

    let next_btn = MacIconButton::new(&MacIcon::CHEVRON_RIGHT)
        .key("lab-player-next")
        .role(ButtonRole::Glass)
        .size(ControlSize::Small)
        .circular(true)
        .label(compact_ui_theme.tr("Next track", "下一首"))
        .on_press_tx(|s: &mut StudioState, tx: &mut Tx| {
            s.lab_player_track_idx = (s.lab_player_track_idx + 1) % 3;
            s.lab_player_progress = 0.0;
            s.trigger_lab_button_pulse();
            tx.wake_after(Duration::ZERO);
        })
        .build(compact_ui_theme);

    let scrubber = MacSlider::new("lab-player-scrubber", state.lab_player_progress)
        .size(ControlSize::Small)
        .width(248.0)
        .hide_label()
        .on_change_tx(|s: &mut StudioState, v, done, tx| {
            s.lab_player_progress = v;
            if !done {
                s.lab_osc.pos_spring.snap(v);
            } else {
                s.lab_osc
                    .set_position_target(v, &s.lab_spec.physics, s.theme.reduce_motion);
            }
            tx.wake_after(Duration::ZERO);
        })
        .build(compact_ui_theme);

    let card_body = col()
        .key("lab-live-floating-bar")
        .w(276.0)
        .px(12.0)
        .py(10.0)
        .gap(8.0)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(artwork)
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .clip_rounded(0.0)
                        .gap(1.0)
                        .child(
                            text(title)
                                .font(MacTypography::single_line(MacTextRole::Caption1, true))
                                .color(pal.label_primary),
                        )
                        .child(
                            text(subtitle)
                                .font(MacTypography::single_line(MacTextRole::Caption2, false))
                                .color(pal.label_secondary),
                        ),
                )
                .child(
                    row()
                        .gap(4.0)
                        .center_y()
                        .child(prev_btn)
                        .child(play_btn)
                        .child(next_btn),
                ),
        )
        .child(scrubber);

    apply_liquid_glass_for_component(
        card_body,
        stage_ui_theme,
        GlassTier::MediumLarge,
        OpticalComponentKind::FloatingBar,
        22.0,
        None,
        1.0,
        [1.0, 1.0, 0.0, 0.0],
    )
}

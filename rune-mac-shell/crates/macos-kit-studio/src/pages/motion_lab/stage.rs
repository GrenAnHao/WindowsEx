use std::time::Duration;

use macos_kit::controls::{
    ButtonRole, MacButton, MacIconButton, MacSearchField, MacSegmentedControl, MacSlider,
    MacSwitch, SearchFieldStyle,
};
use macos_kit::icons::MacIcon;
use macos_kit::materials::{apply_liquid_glass_for_component, apply_toolbar_focus_ring};
use macos_kit::overlays::{MacPopover, PopoverArrowAlignment, PopoverEdge};
use macos_kit::tokens::colors::srgb_rgba;
use macos_kit::tokens::glass::{GlassTier, InputSurfaceState, input_surface_spec};
use macos_kit::tokens::sizes::CURSOR_HEIGHT;
use macos_kit::tokens::typography::{MacTextRole, MacTextStyleExt, MacTypography};
use macos_kit::{ControlSize, MacLanguage, MacTheme, OpticalComponentKind, SurfaceContext};
use rune::{Color, Drag, El, Key, KeyEvent, Phase, Tx, col, el, icon, row, text, text_input};
use shell_ui::optical_lab::{
    LAB_STAGE_DIP, LabSpecimenKind, PopoverArrowAlign, PopoverArrowSide, ShaderDebugView,
    render_pure_backdrop_pixels, rubber_band_asymptotic,
};

use crate::state::StudioState;

use super::layout::{LAB_LOUPE_DISPLAY_DIP, LAB_STAGE_DISPLAY_DIP, lab_panel_card, neutral_pill_colors};
use super::plots::{render_cross_section_pixels, render_oscilloscope_pixels};

// ---------------------------------------------------------------------------
// 2. Upper Split (348 DIP): 1x Real Interactive Stage + 4x Nearest Texel Loupe
// ---------------------------------------------------------------------------

fn build_stage_status_badge(state: &StudioState, theme: &MacTheme) -> El {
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

#[allow(clippy::too_many_lines)]
fn build_real_stage_widget(state: &StudioState) -> El {
    let theme = &state.theme;
    let stage_ui_theme = theme
        .with_size(ControlSize::ExtraLarge)
        .with_context(SurfaceContext::OverGlass);
    let compact_ui_theme = theme
        .with_size(ControlSize::Small)
        .with_context(SurfaceContext::OverGlass);
    let pal = stage_ui_theme.palette();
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
        LabSpecimenKind::Switch => {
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
                    let vel_sx = if theme.reduce_motion {
                        1.0
                    } else {
                        1.0 + (state.lab_osc.pos_spring.velocity.abs()
                            * 0.08
                            * state.lab_spec.physics.velocity_stretch)
                            .clamp(0.0, 0.14)
                    };
                    sw = sw.interaction_sample(macos_kit::controls::SwitchFrameSample {
                        position: state.lab_osc.pos_spring.value,
                        track_blend: state.lab_osc.pos_spring.value.clamp(0.0, 1.0),
                        lens_presence: lock.clamp(0.0, 1.0),
                        scale_x: vel_sx,
                        scale_y: 1.0 / vel_sx.sqrt(),
                        is_animating: true,
                    });
                }
                None if state.lab_osc.flick.active => {
                    let vel_sx = if theme.reduce_motion {
                        1.0
                    } else {
                        1.0 + (state.lab_osc.pos_spring.velocity.abs()
                            * 0.08
                            * state.lab_spec.physics.velocity_stretch)
                            .clamp(0.0, 0.14)
                    };
                    sw = sw.interaction_sample(macos_kit::controls::SwitchFrameSample {
                        position: state.lab_osc.pos_spring.value,
                        track_blend: state.lab_osc.pos_spring.value.clamp(0.0, 1.0),
                        lens_presence: active_presence,
                        scale_x: vel_sx,
                        scale_y: 1.0 / vel_sx.sqrt(),
                        is_animating: true,
                    });
                }
                None => {}
            }
            sw.build(&sw_theme)
        }
        LabSpecimenKind::Slider => {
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
                .build(&stage_ui_theme)
        }
        LabSpecimenKind::CenterSlider => {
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
                .build(&stage_ui_theme)
        }
        LabSpecimenKind::Segmented => {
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
            seg.build(&stage_ui_theme)
        }
        LabSpecimenKind::SearchField => {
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
                .build(&stage_ui_theme);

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
                            text(sub)
                                .font(MacTypography::single_line(MacTextRole::Caption2, false))
                                .color(pal.label_primary),
                        ),
                )
        }
        LabSpecimenKind::TextField => {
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
            let style = MacTypography::control_label(ControlSize::ExtraLarge, false).lh(16.0);
            let cursor_h = CURSOR_HEIGHT.for_size(ControlSize::ExtraLarge);
            let caret_c = theme.accent_color();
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
                    ispec.placeholder_color,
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

            let value_row = row()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .h(38.0)
                .center_y()
                .clip_rounded(0.0)
                .child(editor);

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
            let styled_row = if state.lab_input_edit.focused && !stage_ui_theme.reduce_transparency
            {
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
                &stage_ui_theme,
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
                &stage_ui_theme,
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
                            text(sub)
                                .font(MacTypography::single_line(MacTextRole::Caption2, false))
                                .color(pal.label_primary),
                        ),
                )
        }
        LabSpecimenKind::GlassButton => {
            let main_btn = MacButton::new(stage_ui_theme.tr("Liquid Glass", "液态玻璃"))
                .key("lab-live-glass-btn")
                .icon(&MacIcon::SPARKLES)
                .role(ButtonRole::Glass)
                .size(ControlSize::ExtraLarge)
                .on_press_tx(|s: &mut StudioState, tx: &mut Tx| {
                    s.trigger_lab_button_pulse();
                    tx.wake_after(Duration::ZERO);
                })
                .build(&stage_ui_theme);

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
                .build(&stage_ui_theme);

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
                            .font(
                                MacTypography::single_line(MacTextRole::Caption2, false)
                                    .tabular_nums(),
                            )
                            .color(pal.label_primary),
                        ),
                )
        }
        LabSpecimenKind::Popover12Way => {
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
                        .build(&compact_ui_theme),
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
                        s.lab_osc.set_position_target(
                            v,
                            &s.lab_spec.physics,
                            s.theme.reduce_motion,
                        );
                    }
                    tx.wake_after(Duration::ZERO);
                })
                .build(&compact_ui_theme);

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
                .build(&stage_ui_theme)
        }
        LabSpecimenKind::FloatingBar => {
            const TRACKS: [(&str, &str); 3] = [
                ("Tahoe Nocturne", "Spatial Audio · 03:42"),
                ("Snell Dispersion", "Optical Lab · 04:18"),
                ("Cupertino Dawn", "Mac Studio · 02:56"),
            ];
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
                .build(&compact_ui_theme);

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
                .build(&compact_ui_theme);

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
                .build(&compact_ui_theme);

            let scrubber = MacSlider::new("lab-player-scrubber", state.lab_player_progress)
                .size(ControlSize::Small)
                .width(248.0)
                .hide_label()
                .on_change_tx(|s: &mut StudioState, v, done, tx| {
                    s.lab_player_progress = v;
                    if !done {
                        s.lab_osc.pos_spring.snap(v);
                    } else {
                        s.lab_osc.set_position_target(
                            v,
                            &s.lab_spec.physics,
                            s.theme.reduce_motion,
                        );
                    }
                    tx.wake_after(Duration::ZERO);
                })
                .build(&compact_ui_theme);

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
                                        .font(MacTypography::single_line(
                                            MacTextRole::Caption1,
                                            true,
                                        ))
                                        .color(pal.label_primary),
                                )
                                .child(
                                    text(subtitle)
                                        .font(MacTypography::single_line(
                                            MacTextRole::Caption2,
                                            false,
                                        ))
                                        .color(pal.label_secondary),
                                ),
                        )
                        .child(row().gap(4.0).center_y().child(prev_btn).child(play_btn).child(next_btn)),
                )
                .child(scrubber);

            apply_liquid_glass_for_component(
                card_body,
                &stage_ui_theme,
                GlassTier::MediumLarge,
                OpticalComponentKind::FloatingBar,
                22.0,
                None,
                1.0,
                [1.0, 1.0, 0.0, 0.0],
            )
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

#[allow(clippy::too_many_lines)]
pub(super) fn build_upper_stage_split(
    state: &StudioState,
    render_out: Option<&shell_ui::optical_lab::LabRenderOutput>,
) -> El {
    let theme = &state.theme;
    let pal = theme.palette();
    let zh = theme.language == MacLanguage::Zh;
    let hairline = theme.hairline_dip();

    // Left Card Header: Title + Inline 12-Way Popover controls, Toast, or Live Value Badge
    let stage_header_right = if state.lab_specimen == LabSpecimenKind::Popover12Way {
        let mut side_grp = row().key("lab-popover-12way-sides").gap(2.0).center_y();
        for (i, side) in PopoverArrowSide::SIDES_4.iter().copied().enumerate() {
            let sel = state.lab_popover_side == side;
            let (bg, bdr, fg) = neutral_pill_colors(sel, theme);
            side_grp = side_grp.child(
                row()
                    .key(format!("lab-pop-side-{i}"))
                    .role("button")
                    .label(side.short_label(zh))
                    .h(20.0)
                    .px(6.0)
                    .center()
                    .radius(5.0)
                    .fill(bg)
                    .border(hairline, bdr)
                    .hit()
                    .on_press(move |s: &mut StudioState| {
                        s.lab_popover_side = side;
                        s.lab_loupe_focus = None;
                    })
                    .child(
                        text(side.short_label(zh))
                            .font(MacTypography::single_line(MacTextRole::Caption2, sel))
                            .color(fg),
                    ),
            );
        }
        let mut align_grp = row().key("lab-popover-12way-aligns").gap(2.0).center_y();
        for (i, align) in PopoverArrowAlign::ALL.iter().copied().enumerate() {
            let sel = state.lab_popover_align == align;
            let (bg, bdr, fg) = neutral_pill_colors(sel, theme);
            align_grp = align_grp.child(
                row()
                    .key(format!("lab-pop-align-{i}"))
                    .role("button")
                    .label(align.short_label(zh))
                    .h(20.0)
                    .px(6.0)
                    .center()
                    .radius(5.0)
                    .fill(bg)
                    .border(hairline, bdr)
                    .hit()
                    .on_press(move |s: &mut StudioState| {
                        s.lab_popover_align = align;
                        s.lab_loupe_focus = None;
                    })
                    .child(
                        text(align.short_label(zh))
                            .font(MacTypography::single_line(MacTextRole::Caption2, sel))
                            .color(fg),
                    ),
            );
        }
        row()
            .gap(6.0)
            .center_y()
            .child(side_grp)
            .child(align_grp)
    } else if let Some((toast_msg, _)) = &state.lab_toast {
        row()
            .key("lab-inline-toast")
            .gap(4.0)
            .px(7.0)
            .h(20.0)
            .center_y()
            .radius(10.0)
            .fill(srgb_rgba(40, 205, 110, if theme.dark { 0.22 } else { 0.16 }))
            .border(hairline, srgb_rgba(48, 209, 120, 0.55))
            .child(
                icon(&MacIcon::CHECKMARK, 10.0)
                    .color(srgb_rgba(52, 224, 130, 1.0))
                    .a11y_hidden(),
            )
            .child(
                text(toast_msg.clone())
                    .font(MacTypography::single_line(MacTextRole::Caption2, true))
                    .color(if theme.dark {
                        srgb_rgba(140, 245, 182, 1.0)
                    } else {
                        srgb_rgba(16, 118, 58, 1.0)
                    }),
            )
    } else {
        build_stage_status_badge(state, theme)
    };

    // Left 1x Interactive Stage:
    // - FinalComposite (except FreeLens): REAL interactive `macos-kit` control over crisp backdrop!
    // - FreeLens OR diagnostic channels (SDF / Normal / UV Shift / Specular): offscreen 2-pass GPU
    //   visualizer supporting click-to-leap, drag-to-toss, & ⌥ 0.25x inspection.
    let use_real_stage = state.lab_debug_view == ShaderDebugView::FinalComposite
        && state.lab_specimen != LabSpecimenKind::FreeLens;

    let stage_canvas = if use_real_stage {
        let backdrop_px = render_pure_backdrop_pixels(state.lab_backdrop, theme.dark);
        let backdrop_el = el()
            .absolute(0.0, 0.0)
            .size(LAB_STAGE_DISPLAY_DIP, LAB_STAGE_DISPLAY_DIP)
            .pixels(&backdrop_px);
        let fg_el = build_real_stage_widget(state);
        el().key("lab-1x-stage-canvas")
            .size(LAB_STAGE_DISPLAY_DIP, LAB_STAGE_DISPLAY_DIP)
            .radius(10.0)
            .continuous_corners()
            .clip_rounded(10.0)
            .border(
                hairline,
                if theme.dark {
                    Color::WHITE.alpha(0.14)
                } else {
                    Color::BLACK.alpha(0.12)
                },
            )
            .child(backdrop_el)
            .child(fg_el)
    } else {
        let stage_canvas_body = if let Some(out) = render_out {
            el().w(LAB_STAGE_DISPLAY_DIP)
                .h(LAB_STAGE_DISPLAY_DIP)
                .pixels(&out.stage_pixels)
        } else {
            el().w(LAB_STAGE_DISPLAY_DIP)
                .h(LAB_STAGE_DISPLAY_DIP)
                .fill(srgb_rgba(20, 22, 30, 1.0))
                .center()
                .child(
                    text(theme.tr("GPU pipeline unavailable", "离屏 GPU 管线不可用"))
                        .font(MacTypography::single_line(MacTextRole::Caption1, false))
                        .color(pal.label_secondary),
                )
        };

        el().key("lab-1x-stage-canvas")
            .size(LAB_STAGE_DISPLAY_DIP, LAB_STAGE_DISPLAY_DIP)
            .radius(10.0)
            .continuous_corners()
            .clip_rounded(10.0)
            .border(
                hairline,
                if theme.dark {
                    Color::WHITE.alpha(0.14)
                } else {
                    Color::BLACK.alpha(0.12)
                },
            )
            .hit()
            .on_drag(handle_stage_drag)
            .child(stage_canvas_body)
    };

    let left_card_inner = col()
        .w_full()
        .h_full()
        .padding(10.0)
        .gap(6.0)
        .child(
            row()
                .w_full()
                .h(22.0)
                .justify_between()
                .center_y()
                .child(
                    text(theme.tr("1x Live Stage", "1x 真实组件舞台"))
                        .font(MacTypography::single_line(MacTextRole::Subheadline, true))
                        .color(pal.label_primary),
                )
                .child(stage_header_right),
        )
        .child(el().w_full().grow(1.0).center().child(stage_canvas));

    let left_card = lab_panel_card("lab-stage-1x-card", theme, left_card_inner)
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .h(348.0);

    // Right Card: True 4x Nearest-Texel Loupe + Crosshair RGB & ΔUV telemetry
    let (rgb, duv) = render_out
        .map(|o| (o.crosshair_rgb, o.crosshair_uv_shift_px))
        .unwrap_or(([0, 0, 0], [0.0, 0.0]));

    let loupe_canvas_body = if let Some(out) = render_out {
        el().w(LAB_LOUPE_DISPLAY_DIP)
            .h(LAB_LOUPE_DISPLAY_DIP)
            .pixels(&out.loupe_pixels)
    } else {
        el().w(LAB_LOUPE_DISPLAY_DIP)
            .h(LAB_LOUPE_DISPLAY_DIP)
            .fill(srgb_rgba(20, 22, 30, 1.0))
    };

    let loupe_canvas = el()
        .key("lab-4x-loupe-canvas")
        .size(LAB_LOUPE_DISPLAY_DIP, LAB_LOUPE_DISPLAY_DIP)
        .radius(10.0)
        .continuous_corners()
        .clip_rounded(10.0)
        .border(
            hairline,
            if theme.dark {
                Color::WHITE.alpha(0.16)
            } else {
                Color::BLACK.alpha(0.14)
            },
        )
        .child(loupe_canvas_body);

    let swatch = el()
        .size(10.0, 10.0)
        .radius(3.0)
        .fill(srgb_rgba(rgb[0], rgb[1], rgb[2], 1.0))
        .border(hairline, Color::WHITE.alpha(0.35));

    let telemetry_bar = row()
        .key("lab-loupe-telemetry")
        .w_full()
        .h(18.0)
        .px(4.0)
        .justify_between()
        .center_y()
        .child(
            row()
                .gap(6.0)
                .center_y()
                .child(swatch)
                .child(
                    text(format!("RGB({:3},{:3},{:3})", rgb[0], rgb[1], rgb[2]))
                        .font(MacTypography::single_line(MacTextRole::Caption2, false).tabular_nums())
                        .color(pal.label_primary),
                ),
        )
        .child(
            text(format!("ΔUV({:+.1}, {:+.1}) px", duv[0], duv[1]))
                .font(MacTypography::single_line(MacTextRole::Caption2, true).tabular_nums())
                .color(if theme.dark {
                    srgb_rgba(92, 222, 255, 1.0)
                } else {
                    srgb_rgba(0, 114, 212, 1.0)
                }),
        );

    let right_card_inner = col()
        .w_full()
        .h_full()
        .padding(10.0)
        .gap(5.0)
        .child(
            row()
                .w_full()
                .h(22.0)
                .justify_between()
                .center_y()
                .child(
                    text(theme.tr("4x Nearest Loupe", "4x 纹素放大镜"))
                        .font(MacTypography::single_line(MacTextRole::Subheadline, true))
                        .color(pal.label_primary),
                )
                .child(
                    text("90×90 → 4x Nearest")
                        .font(MacTypography::single_line(MacTextRole::Caption2, false).tabular_nums())
                        .color(pal.label_tertiary),
                ),
        )
        .child(el().w_full().grow(1.0).center().child(loupe_canvas))
        .child(telemetry_bar);

    let right_card = lab_panel_card("lab-loupe-4x-card", theme, right_card_inner)
        .w(346.0)
        .h(348.0);

    row()
        .key("lab-upper-stage-split")
        .w_full()
        .h(348.0)
        .gap(12.0)
        .child(left_card)
        .child(right_card)
}

/// Interactive drag, click-to-leap, inertial flick-toss, `Option` 0.25x fine scrub, rubber-band
/// overscroll & Free Lens roam handler wired directly to `lab-1x-stage-canvas` (used in
/// `FreeLens` and shader debug channels; schedules `tx.wake_after(Duration::ZERO)` so animations
/// run smoothly at display refresh rate even after pointer input stops).
#[allow(clippy::too_many_lines)]
fn handle_stage_drag(s: &mut StudioState, d: &mut Drag, tx: &mut Tx) {
    let to_stage_dip = |px: f32| -> f32 { (px / LAB_STAGE_DISPLAY_DIP) * LAB_STAGE_DIP as f32 };
    let sx = to_stage_dip(d.x);
    let sy = to_stage_dip(d.y);
    let fine_mul = if tx.mods().alt || s.option_alt_held {
        0.25_f32
    } else {
        1.0_f32
    };
    let rm = s.theme.reduce_motion;
    let phys = s.lab_spec.physics;

    match d.phase {
        Phase::Down => {
            s.lab_dragging = true;
            s.lab_drag_start_pos = s.lab_osc.pos_spring.value;
            s.lab_drag_start_offset = s.lab_free_lens_offset;
            if s.lab_specimen == LabSpecimenKind::FreeLens {
                s.lab_free_lens_last_drag = Some((s.wall_clock_secs, sx, sy));
                s.lab_free_lens_drag_vel = [0.0, 0.0];
                s.lab_jelly.pointer_down(&phys, rm);
                s.lab_loupe_focus = None;
            } else {
                s.lab_loupe_focus = Some([sx.clamp(45.0, 315.0), sy.clamp(45.0, 315.0)]);
            }
            if phys.active_lock.is_none() {
                s.lab_osc.active_spring.set_target_with_motion(1.0, rm);
            }
            tx.instant();
            tx.wake_after(Duration::ZERO);
        }
        Phase::Move => {
            let dx_dip = to_stage_dip(d.x - d.start_x) * fine_mul;
            let dy_dip = to_stage_dip(d.y - d.start_y) * fine_mul;
            match s.lab_specimen {
                LabSpecimenKind::FreeLens => {
                    let now = s.wall_clock_secs;
                    if let Some((prev_t, prev_x, prev_y)) = s.lab_free_lens_last_drag {
                        let dt_v = if now > prev_t {
                            (now - prev_t) as f32
                        } else {
                            1.0 / 60.0
                        }
                        .max(0.008);
                        let vx = ((sx - prev_x) / dt_v) * fine_mul;
                        let vy = ((sy - prev_y) / dt_v) * fine_mul;
                        s.lab_free_lens_drag_vel = [
                            s.lab_free_lens_drag_vel[0] * 0.45 + vx * 0.55,
                            s.lab_free_lens_drag_vel[1] * 0.45 + vy * 0.55,
                        ];
                    }
                    s.lab_free_lens_last_drag = Some((now, sx, sy));
                    s.lab_jelly.set_drag_target(dx_dip, dy_dip, &phys, rm);
                    s.lab_free_lens_offset = s.lab_jelly.offset_dip();
                    s.lab_loupe_focus = None;
                }
                LabSpecimenKind::Switch => {
                    let raw = s.lab_drag_start_pos + dx_dip / 64.0;
                    let damped = if rm {
                        raw.clamp(0.0, 1.0)
                    } else {
                        rubber_band_asymptotic(raw, 0.0, 1.0, phys.rubber_limit, phys.rubber_coeff)
                    };
                    s.lab_osc.pos_spring.snap(damped);
                    s.lab_switch_on = damped >= 0.5;
                    s.lab_loupe_focus = None;
                }
                LabSpecimenKind::Slider => {
                    let raw = s.lab_drag_start_pos + dx_dip / 244.0;
                    let damped = if rm {
                        raw.clamp(0.0, 1.0)
                    } else {
                        rubber_band_asymptotic(raw, 0.0, 1.0, phys.rubber_limit, phys.rubber_coeff)
                    };
                    s.lab_osc.pos_spring.snap(damped);
                    s.lab_slider_val = damped.clamp(0.0, 1.0);
                    s.lab_loupe_focus = None;
                }
                LabSpecimenKind::CenterSlider => {
                    let raw = s.lab_drag_start_pos + dx_dip / 122.0;
                    let damped = if rm {
                        raw.clamp(-1.0, 1.0)
                    } else {
                        rubber_band_asymptotic(
                            raw,
                            -1.0,
                            1.0,
                            phys.rubber_limit * 2.0,
                            phys.rubber_coeff,
                        )
                    };
                    s.lab_osc.pos_spring.snap(damped);
                    s.lab_center_slider_val = damped.clamp(-1.0, 1.0);
                    s.lab_loupe_focus = None;
                }
                LabSpecimenKind::Segmented => {
                    let raw = s.lab_drag_start_pos + dx_dip / 90.0;
                    let damped = if rm {
                        raw.clamp(0.0, 2.0)
                    } else {
                        rubber_band_asymptotic(
                            raw,
                            0.0,
                            2.0,
                            phys.rubber_limit * 2.0,
                            phys.rubber_coeff,
                        )
                    };
                    s.lab_osc.pos_spring.snap(damped);
                    s.lab_segmented_idx = damped.round().clamp(0.0, 2.0) as usize;
                    s.lab_loupe_focus = None;
                }
                LabSpecimenKind::SearchField
                | LabSpecimenKind::TextField
                | LabSpecimenKind::GlassButton
                | LabSpecimenKind::Popover12Way
                | LabSpecimenKind::FloatingBar => {
                    s.lab_loupe_focus = Some([sx.clamp(45.0, 315.0), sy.clamp(45.0, 315.0)]);
                }
            }
            tx.instant();
            tx.wake_after(Duration::ZERO);
        }
        Phase::Up => {
            s.lab_dragging = false;
            let moved = (d.x - d.start_x).hypot(d.y - d.start_y);
            if !d.cancelled() {
                match s.lab_specimen {
                    LabSpecimenKind::Switch => {
                        let target = if moved < 4.0 {
                            if s.lab_drag_start_pos >= 0.5 { 0.0 } else { 1.0 }
                        } else if s.lab_osc.pos_spring.value >= 0.5 {
                            1.0
                        } else {
                            0.0
                        };
                        s.lab_switch_on = target >= 0.5;
                        s.lab_osc.set_position_target(target, &phys, rm);
                    }
                    LabSpecimenKind::Slider => {
                        let clamped = s.lab_osc.pos_spring.value.clamp(0.0, 1.0);
                        s.lab_slider_val = clamped;
                        s.lab_osc.set_position_target(clamped, &phys, rm);
                    }
                    LabSpecimenKind::CenterSlider => {
                        let clamped = s.lab_osc.pos_spring.value.clamp(-1.0, 1.0);
                        s.lab_center_slider_val = clamped;
                        s.lab_osc.set_position_target(clamped, &phys, rm);
                    }
                    LabSpecimenKind::Segmented => {
                        let target = if moved < 4.0 {
                            ((s.lab_drag_start_pos.round() as i32 + 1) % 3) as f32
                        } else {
                            s.lab_osc.pos_spring.value.round().clamp(0.0, 2.0)
                        };
                        s.lab_segmented_idx = target.round().clamp(0.0, 2.0) as usize;
                        s.lab_osc.set_position_target(target, &phys, rm);
                    }
                    LabSpecimenKind::FreeLens => {
                        if moved < 4.0 {
                            s.lab_jelly.click_leap_to(sx - 180.0, sy - 180.0, &phys, rm);
                        } else {
                            s.lab_jelly.pointer_up_with_velocity(
                                false,
                                s.lab_free_lens_drag_vel[0],
                                s.lab_free_lens_drag_vel[1],
                                &phys,
                                rm,
                            );
                        }
                        s.lab_free_lens_offset = s.lab_jelly.offset_dip();
                    }
                    LabSpecimenKind::SearchField
                    | LabSpecimenKind::TextField
                    | LabSpecimenKind::GlassButton
                    | LabSpecimenKind::Popover12Way
                    | LabSpecimenKind::FloatingBar => {}
                }
            } else if s.lab_specimen == LabSpecimenKind::FreeLens {
                s.lab_jelly.pointer_up(true, &phys, rm);
                s.lab_free_lens_offset = s.lab_jelly.offset_dip();
            }
            s.lab_free_lens_last_drag = None;
            if phys.active_lock.is_none() {
                s.lab_osc.active_spring.set_target_with_motion(0.0, rm);
            }
            tx.instant();
            tx.wake_after(Duration::ZERO);
        }
    }
}

// ---------------------------------------------------------------------------
// 3. Lower Split: 2D Cross-Section 17-Ray Snell + Shader 5-View & Oscilloscope
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_lines)]
pub(super) fn build_lower_analyzer_split(state: &StudioState) -> El {
    let theme = &state.theme;
    let pal = theme.palette();
    let zh = theme.language == MacLanguage::Zh;

    // Bottom-Left: 2D Cross-Section & 17-Ray Snell Raytracer
    let trace_pixels = render_cross_section_pixels(state, 660, 460);
    let legend_dot = |col_rgba: Color, lbl: &str| -> El {
        row()
            .gap(4.0)
            .center_y()
            .child(el().size(7.0, 7.0).radius(3.5).fill(col_rgba))
            .child(
                text(lbl)
                    .font(MacTypography::single_line(MacTextRole::Caption2, false))
                    .color(pal.label_secondary),
            )
    };

    let opt = state.lab_spec.optical;
    let cross_footer = text(format!(
        "{} · IOR {:.2} · Bezel {:.0}px · Thick {:.0}px",
        opt.profile.short_label(),
        opt.ior,
        opt.bezel_width_px,
        opt.glass_thickness_px,
    ))
    .font(MacTypography::single_line(MacTextRole::Caption2, false).tabular_nums())
    .color(pal.label_secondary);

    let cross_inner = col()
        .w_full()
        .h_full()
        .padding(10.0)
        .gap(6.0)
        .child(
            row()
                .w_full()
                .h(20.0)
                .justify_between()
                .center_y()
                .child(
                    text(theme.tr("2D Cross-Section & Snell Rays", "2D 横截面 & 17 光束光追"))
                        .font(MacTypography::single_line(MacTextRole::Subheadline, true))
                        .color(pal.label_primary),
                )
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(legend_dot(
                            srgb_rgba(56, 224, 255, 1.0),
                            theme.tr("Magnify", "凸聚放大"),
                        ))
                        .child(legend_dot(
                            srgb_rgba(255, 168, 48, 1.0),
                            theme.tr("Diverge", "凹散微缩"),
                        )),
                ),
        )
        .child(
            el().key("lab-cross-section-canvas")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .radius(8.0)
                .clip_rounded(8.0)
                .child(el().w_full().h_full().pixels(&trace_pixels)),
        )
        .child(row().w_full().h(16.0).center_y().child(cross_footer));

    let left_card = lab_panel_card("lab-cross-section-card", theme, cross_inner)
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .h_full();

    // Bottom-Right: Shader 5-Channel Debug Switcher (crisp equal-flex neutral bar, zero indicator drift)
    let hairline = theme.hairline_dip();
    let mut debug_seg = row()
        .key("lab-debug-view-seg")
        .w_full()
        .gap(2.0)
        .padding(2.0)
        .radius(7.0)
        .continuous_corners()
        .fill(if theme.reduce_transparency {
            if theme.dark {
                srgb_rgba(34, 38, 48, 0.98)
            } else {
                srgb_rgba(232, 235, 242, 0.98)
            }
        } else if theme.dark {
            Color::WHITE.alpha(0.07)
        } else {
            Color::BLACK.alpha(0.06)
        });
    for view in ShaderDebugView::ALL {
        let sel = state.lab_debug_view == view;
        let (bg, bdr, fg) = neutral_pill_colors(sel, theme);
        debug_seg = debug_seg.child(
            row()
                .key(format!("lab-dbg-{}", view.index()))
                .role("button")
                .label(view.label(zh))
                .grow(1.0)
                .min_w(0.0)
                .h(22.0)
                .center()
                .radius(5.0)
                .continuous_corners()
                .fill(bg)
                .border(hairline, bdr)
                .hit()
                .on_press(move |s: &mut StudioState| {
                    s.lab_debug_view = view;
                })
                .child(
                    text(view.label(zh))
                        .font(MacTypography::single_line(MacTextRole::Caption1, sel))
                        .color(fg),
                ),
        );
    }

    let osc_pixels = render_oscilloscope_pixels(state, 660, 440);
    let (lbl_pos, lbl_active, lbl_target) = if state.lab_specimen == LabSpecimenKind::FreeLens {
        ("stretchX", "press", "stretchY")
    } else {
        ("pos", "active", "target")
    };
    let osc_telemetry = row()
        .key("lab-osc-telemetry")
        .w_full()
        .h(18.0)
        .justify_between()
        .center_y()
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(legend_dot(srgb_rgba(52, 208, 255, 1.0), lbl_pos))
                .child(legend_dot(srgb_rgba(48, 218, 130, 1.0), lbl_active))
                .child(legend_dot(srgb_rgba(160, 168, 184, 0.8), lbl_target)),
        )
        .child(
            text(format!(
                "Peak +{:.1}% · Settle {:.0}ms",
                state.lab_osc.peak_overshoot_pct, state.lab_osc.settling_time_ms
            ))
            .font(MacTypography::single_line(MacTextRole::Caption2, true).tabular_nums())
            .color(pal.label_primary),
        );

    let right_inner = col()
        .w_full()
        .h_full()
        .padding(10.0)
        .gap(6.0)
        .child(debug_seg)
        .child(
            el().key("lab-oscilloscope-canvas")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .radius(8.0)
                .clip_rounded(8.0)
                .child(el().w_full().h_full().pixels(&osc_pixels)),
        )
        .child(osc_telemetry);

    let right_card = lab_panel_card("lab-oscilloscope-card", theme, right_inner)
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .h_full();

    row()
        .key("lab-lower-analyzer-split")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(12.0)
        .child(left_card)
        .child(right_card)
}


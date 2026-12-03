//! Industrial-Grade Optical & Physics Laboratory (`Optical & Physics Lab`).
//!
//! Precision instrument layout calibrated for `1280×820 DIP` (`210` left nav + `726` center lab +
//! `320` right independently scrollable tuning rack + `24` margins):
//! - Top Bar (`64 DIP`): 10 neutral specimen capsules + contextual status + real `MacPopUpButton`
//!   5-backdrop menu + `[ ▶ Auto Flick ]`.
//! - Upper Split (`348 DIP`): `1x Live Stage` hosting real interactive `macos-kit` controls over live
//!   refraction backdrops (plus real GPU `Free Lens` click-leap/drag-toss & 5-channel `ShaderDebugView`)
//!   & true `wgpu::FilterMode::Nearest` `4x` Texel Loupe with crosshair `RGB` & `ΔUV (px)` readout.
//! - Lower Split (`grow(1.0)` ~`318 DIP`): Left `2D Cross-Section & 17-Ray Snell Raytracer` &
//!   Right `5-Channel ShaderDebugView` + `120Hz` `2.5s` Dual-Spring Oscilloscope.
//! - Right Fixed `320 DIP` Tuning Rack (`MacScrollArea` + native `Overlay Scrollbar`): Sticky Header
//!   (`Active Lock`, `Time Scale`, Reset `↺`), 3 collapsible drawers (`28 DIP` rows, `Option+drag`
//!   fine scrub, double-click row resets single param), Sticky Footer (`Copy Rust Constants` &
//!   `Save to motion_config.json`).

use std::sync::Mutex;
use std::time::Duration;

use macos_kit::containers::MacScrollArea;
use macos_kit::controls::{
    ButtonRole, MacButton, MacIconButton, MacPopUpButton, MacSearchField, MacSegmentedControl,
    MacSlider, MacSwitch, SearchFieldStyle,
};
use macos_kit::icons::MacIcon;
use macos_kit::materials::{apply_liquid_glass_for_component, apply_toolbar_focus_ring};
use macos_kit::overlays::{MacPopover, PopoverArrowAlignment, PopoverEdge};
use macos_kit::tokens::colors::srgb_rgba;
use macos_kit::tokens::glass::{GlassTier, InputSurfaceState, ScrollEdgeStyle, input_surface_spec};
use macos_kit::tokens::sizes::CURSOR_HEIGHT;
use macos_kit::tokens::typography::{MacTextRole, MacTextStyleExt, MacTypography};
use macos_kit::{
    ControlSize, GlassBackdropMode, MacLanguage, MacTheme, OpticalComponentKind, SurfaceContext,
};
use rune::{Color, Drag, El, Key, KeyEvent, Phase, Pixels, Spring, Tx, col, el, icon, row, spacer, text, text_input};
use shell_ui::optical_lab::{
    LAB_STAGE_DIP, LabBackdropKind, LabParamId, LabSpecimenKind, PopoverArrowAlign,
    PopoverArrowSide, RayConvergence, ShaderDebugView, SurfaceProfile, render_lab_stage_and_loupe,
    render_pure_backdrop_pixels, rubber_band_asymptotic, trace_cross_section_17_rays,
};

use crate::state::StudioState;

/// Fixed width of the right-hand Optical & Physics Tuning Rack (`1280 - 210 - 320 - 24 = 726`).
pub const LAB_RACK_WIDTH_DIP: f32 = 320.0;
const LAB_STAGE_DISPLAY_DIP: f32 = 296.0;
const LAB_LOUPE_DISPLAY_DIP: f32 = 278.0;
const LAB_TIME_SCALES: [f32; 4] = [0.10, 0.25, 0.50, 1.00];

/// Renders the full Optical & Physics Lab instrument view (`overlay_layer` hosts the Plane-B
/// backdrop `MacPopUpButton` dropdown menu).
pub fn build(state: &StudioState, overlay_layer: &mut Vec<El>) -> El {
    let theme = &state.theme;
    let req = state.lab_render_request();
    let render_out = render_lab_stage_and_loupe(&req);

    let top_bar = build_center_topbar(state, overlay_layer);
    let upper_stage = build_upper_stage_split(state, render_out.as_ref().ok());
    let lower_analyzers = build_lower_analyzer_split(state);

    let center_col = col()
        .key("lab-center-column")
        .motion(Spring::NONE)
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .h_full()
        .min_h(0.0)
        .padding(12.0)
        .gap(10.0)
        .child(top_bar)
        .child(upper_stage)
        .child(lower_analyzers);

    let right_rack = build_right_tuning_rack(state);

    row()
        .key("lab-instrument-root")
        .motion(Spring::NONE)
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(center_col)
        .child(right_rack)
        .border_sides(
            [0.0, 0.0, 0.0, 0.0],
            if theme.dark {
                Color::WHITE.alpha(0.08)
            } else {
                Color::BLACK.alpha(0.08)
            },
        )
}

// ---------------------------------------------------------------------------
// Shared Instrument Panel Styling (Honors Reduce Transparency WCAG AA)
// ---------------------------------------------------------------------------

fn lab_panel_card(key: &str, theme: &MacTheme, content: El) -> El {
    let hairline = theme.hairline_dip();
    let mut card = el()
        .key(key)
        .motion(Spring::NONE)
        .radius(12.0)
        .continuous_corners()
        .clip_rounded(12.0)
        .child(content);

    if theme.reduce_transparency {
        let (fill, border) = if theme.dark {
            (srgb_rgba(24, 26, 33, 0.98), Color::WHITE.alpha(0.22))
        } else {
            (srgb_rgba(250, 250, 252, 0.98), Color::BLACK.alpha(0.18))
        };
        card = card.fill(fill).border(hairline, border);
    } else {
        let (top_c, bot_c, rim_t, rim_b) = if theme.dark {
            (
                srgb_rgba(24, 28, 40, 0.72),
                srgb_rgba(16, 19, 28, 0.78),
                Color::WHITE.alpha(0.18),
                Color::WHITE.alpha(0.05),
            )
        } else {
            (
                srgb_rgba(255, 255, 255, 0.86),
                srgb_rgba(246, 248, 253, 0.80),
                Color::WHITE.alpha(0.90),
                Color::BLACK.alpha(0.10),
            )
        };
        card = card
            .gradient(top_c, bot_c)
            .border_gradient(hairline, rim_t, rim_b);
        if theme.backdrop_mode == GlassBackdropMode::InWindowBlur {
            card = card.backdrop_blur(14.0);
        }
    }
    card
}

fn neutral_pill_colors(selected: bool, theme: &MacTheme) -> (Color, Color, Color) {
    let pal = theme.palette();
    if selected {
        if theme.reduce_transparency {
            if theme.dark {
                (
                    srgb_rgba(68, 74, 88, 0.98),
                    Color::WHITE.alpha(0.32),
                    Color::WHITE,
                )
            } else {
                (
                    srgb_rgba(255, 255, 255, 1.0),
                    Color::BLACK.alpha(0.24),
                    srgb_rgba(14, 16, 22, 1.0),
                )
            }
        } else if theme.dark {
            (
                Color::WHITE.alpha(0.20),
                Color::WHITE.alpha(0.28),
                Color::WHITE,
            )
        } else {
            (
                Color::WHITE.alpha(0.96),
                Color::BLACK.alpha(0.14),
                srgb_rgba(18, 20, 26, 1.0),
            )
        }
    } else if theme.dark {
        (
            Color::WHITE.alpha(0.03),
            Color::TRANSPARENT,
            pal.label_secondary,
        )
    } else {
        (
            Color::BLACK.alpha(0.02),
            Color::TRANSPARENT,
            pal.label_secondary,
        )
    }
}

// ---------------------------------------------------------------------------
// 1. Center Top Toolbar (64 DIP): 10 Specimens + Hint + Backdrop PopUpButton + Auto Flick
// ---------------------------------------------------------------------------

fn build_center_topbar(state: &StudioState, overlay_layer: &mut Vec<El>) -> El {
    let theme = &state.theme;
    let ui_theme = theme
        .with_size(ControlSize::Small)
        .with_context(SurfaceContext::ContentArea);
    let pal = theme.palette();
    let zh = theme.language == MacLanguage::Zh;
    let hairline = theme.hairline_dip();

    // 10 compact neutral specimen pills spanning full bar width evenly (zero clipping at 1280×820)
    let mut pills = row()
        .key("lab-specimen-pills")
        .w_full()
        .gap(2.0)
        .padding(2.0)
        .radius(8.0)
        .continuous_corners()
        .center_y()
        .fill(if theme.reduce_transparency {
            if theme.dark {
                srgb_rgba(32, 35, 44, 0.98)
            } else {
                srgb_rgba(232, 235, 242, 0.98)
            }
        } else if theme.dark {
            Color::WHITE.alpha(0.08)
        } else {
            Color::BLACK.alpha(0.06)
        })
        .border(
            hairline,
            if theme.dark {
                Color::WHITE.alpha(0.12)
            } else {
                Color::BLACK.alpha(0.08)
            },
        );

    for kind in LabSpecimenKind::ALL {
        let selected = state.lab_specimen == kind;
        let (bg, bdr, fg) = neutral_pill_colors(selected, theme);
        pills = pills.child(
            row()
                .key(format!("lab-spec-{}", kind.slug()))
                .role("button")
                .label(kind.short_label())
                .grow(1.0)
                .min_w(0.0)
                .h(22.0)
                .px(4.0)
                .center()
                .radius(6.0)
                .continuous_corners()
                .fill(bg)
                .border(hairline, bdr)
                .hit()
                .on_press_tx(move |s: &mut StudioState, tx: &mut Tx| {
                    s.select_lab_specimen(kind);
                    tx.instant();
                })
                .child(
                    text(kind.short_label())
                        .font(MacTypography::single_line(MacTextRole::Caption2, selected))
                        .color(fg),
                ),
        );
    }

    // Real MacPopUpButton (`⌃⌄`) opening a floating 5-backdrop menu in Plane B (`overlay_layer`)
    let bd_options: [&str; 5] = [
        LabBackdropKind::DiagonalStripesRuler.label(zh),
        LabBackdropKind::BilingualTypography.label(zh),
        LabBackdropKind::TahoeWallpaper.label(zh),
        LabBackdropKind::FineCheckerboard.label(zh),
        LabBackdropKind::SplitLightDark.label(zh),
    ];
    let backdrop_popup = MacPopUpButton::new(
        "lab-backdrop-popup",
        &bd_options,
        Some(state.lab_backdrop.index()),
    )
    .width(152.0)
    .open(state.lab_backdrop_menu_open)
    .on_toggle(|s: &mut StudioState| {
        s.lab_backdrop_menu_open = !s.lab_backdrop_menu_open;
    })
    .on_select(|s: &mut StudioState, idx, _| {
        s.lab_backdrop = LabBackdropKind::from_index(idx);
        s.lab_backdrop_menu_open = false;
    })
    .on_close(|s: &mut StudioState| {
        s.lab_backdrop_menu_open = false;
    })
    .build_with_layer(&ui_theme, overlay_layer);

    // Primary CTA: `[ ▶ Auto Flick ]`
    let flick_btn = MacButton::new(ui_theme.tr("Auto Flick", "轻拂测试"))
        .key("lab-auto-flick-btn")
        .icon(&MacIcon::PLAY)
        .role(ButtonRole::Prominent)
        .size(ControlSize::Small)
        .on_press_tx(|s: &mut StudioState, tx: &mut Tx| {
            s.trigger_lab_auto_flick();
            tx.wake_after(Duration::ZERO);
        })
        .build(&ui_theme);

    let hint_text = match state.lab_specimen {
        LabSpecimenKind::Switch => ui_theme.tr(
            "Click switch to toggle with live glass animation, or drag knob across track",
            "直接点击开关即触发切换动画，或按住滑块左右拖拽拉伸",
        ),
        LabSpecimenKind::Slider | LabSpecimenKind::CenterSlider => ui_theme.tr(
            "Click anywhere on track or drag thumb · Hold ⌥ for 0.25x precision scrub",
            "点击轨道或拖拽滑块实时折射 · 按住 ⌥ 进入 0.25x 精细调节",
        ),
        LabSpecimenKind::Segmented => ui_theme.tr(
            "Click any segment or drag & scrub pill to inspect glass refraction",
            "点击分段切换选项，或按住选中胶囊左右扫动检视折射",
        ),
        LabSpecimenKind::SearchField | LabSpecimenKind::TextField => ui_theme.tr(
            "Click inside field and type text · Press Enter to submit or Esc to clear",
            "点击输入框直接键盘输入 · 按 Enter 提交，按 Esc 清空或失焦",
        ),
        LabSpecimenKind::GlassButton => ui_theme.tr(
            "Click buttons below for real spring recoil & edge specular highlight",
            "点击玻璃按钮体验按压回弹、桌面背光折射与边缘清漆高光",
        ),
        LabSpecimenKind::Popover12Way => ui_theme.tr(
            "Interact with controls inside popover or switch 12-way arrow beak below",
            "可直接操作浮层内真实开关与滑块，或切换 12 向一体化箭头",
        ),
        LabSpecimenKind::FloatingBar => ui_theme.tr(
            "Live translucent media bar — play/pause, skip tracks, or scrub timeline",
            "真实悬浮毛玻璃播放器 —— 支持播放/暂停、切歌与进度拖拽",
        ),
        LabSpecimenKind::FreeLens => ui_theme.tr(
            "Click anywhere on stage to leap, or drag & flick to toss elastic droplet",
            "点击舞台任意处弹性跃迁，或拖拽甩掷体验液桥融合与果冻晃动",
        ),
    };

    let second_row = row()
        .w_full()
        .h(26.0)
        .justify_between()
        .center_y()
        .gap(8.0)
        .child(
            text(hint_text)
                .font(MacTypography::single_line(MacTextRole::Caption1, false))
                .color(pal.label_secondary)
                .grow(1.0)
                .min_w(0.0),
        )
        .child(
            row()
                .gap(6.0)
                .center_y()
                .child(backdrop_popup)
                .child(flick_btn),
        );

    let bar_inner = col()
        .w_full()
        .h(64.0)
        .px(8.0)
        .py(5.0)
        .gap(4.0)
        .child(pills)
        .child(second_row);

    lab_panel_card("lab-center-topbar", theme, bar_inner)
        .w_full()
        .h(64.0)
}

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

fn build_upper_stage_split(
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

fn build_lower_analyzer_split(state: &StudioState) -> El {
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

// ---------------------------------------------------------------------------
// 4. Right Fixed 320 DIP Independently Scrollable Tuning Rack
// ---------------------------------------------------------------------------

fn build_right_tuning_rack(state: &StudioState) -> El {
    let theme = &state.theme;
    let ui_theme = theme
        .with_size(ControlSize::Small)
        .with_context(SurfaceContext::ContentArea);
    let pal = ui_theme.palette();
    let hairline = ui_theme.hairline_dip();
    let zh = theme.language == MacLanguage::Zh;

    // --- Sticky Header (Crisp equal-flex neutral pill strips — zero live_rect indicator drift) ---
    let strip_bg = if theme.reduce_transparency {
        if theme.dark {
            srgb_rgba(34, 38, 48, 0.98)
        } else {
            srgb_rgba(232, 235, 242, 0.98)
        }
    } else if theme.dark {
        Color::WHITE.alpha(0.07)
    } else {
        Color::BLACK.alpha(0.06)
    };
    let active_lock_idx = match state.lab_spec.physics.active_lock {
        None => 0,
        Some(v) if v < 0.75 => 1,
        Some(_) => 2,
    };
    let lock_labels: [&str; 3] = if zh {
        ["随手势 Auto", "锁 0.5", "锁 1.0"]
    } else {
        ["Auto", "Lock 0.5", "Lock 1.0"]
    };
    let mut lock_seg = row()
        .key("lab-active-lock-seg")
        .w_full()
        .gap(2.0)
        .padding(2.0)
        .radius(7.0)
        .continuous_corners()
        .fill(strip_bg);
    for (idx, lbl) in lock_labels.iter().enumerate() {
        let sel = active_lock_idx == idx;
        let (bg, bdr, fg) = neutral_pill_colors(sel, theme);
        let target_lock = match idx {
            0 => None,
            1 => Some(0.5),
            _ => Some(1.0),
        };
        lock_seg = lock_seg.child(
            row()
                .key(format!("lab-lock-opt-{idx}"))
                .role("button")
                .label(*lbl)
                .grow(1.0)
                .min_w(0.0)
                .h(22.0)
                .center()
                .radius(5.0)
                .continuous_corners()
                .fill(bg)
                .border(hairline, bdr)
                .hit()
                .on_press_tx(move |s: &mut StudioState, tx: &mut Tx| {
                    s.set_lab_active_lock(target_lock);
                    tx.wake_after(Duration::ZERO);
                })
                .child(
                    text(*lbl)
                        .font(MacTypography::single_line(MacTextRole::Caption2, sel))
                        .color(fg),
                ),
        );
    }

    let ts_idx = LAB_TIME_SCALES
        .iter()
        .position(|&t| (t - state.lab_spec.physics.time_scale).abs() < 0.02);
    let ts_labels = ["0.1x", "0.25x", "0.5x", "1.0x"];
    let mut ts_seg = row()
        .key("lab-time-scale-seg")
        .w_full()
        .gap(2.0)
        .padding(2.0)
        .radius(7.0)
        .continuous_corners()
        .fill(strip_bg);
    for (idx, lbl) in ts_labels.iter().enumerate() {
        let sel = ts_idx == Some(idx);
        let (bg, bdr, fg) = neutral_pill_colors(sel, theme);
        let scale_val = LAB_TIME_SCALES[idx];
        ts_seg = ts_seg.child(
            row()
                .key(format!("lab-ts-opt-{idx}"))
                .role("button")
                .label(*lbl)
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
                    s.lab_spec.physics.time_scale = scale_val;
                    s.sync_lab_spec_to_kit();
                })
                .child(
                    text(*lbl)
                        .font(MacTypography::single_line(MacTextRole::Caption2, sel))
                        .color(fg),
                ),
        );
    }

    let reset_btn = row()
        .key("lab-reset-all-btn")
        .role("button")
        .label(ui_theme.tr("Reset to official preset", "重置全部参数"))
        .size(24.0, 24.0)
        .center()
        .radius(6.0)
        .fill(if theme.dark {
            Color::WHITE.alpha(0.08)
        } else {
            Color::BLACK.alpha(0.06)
        })
        .border(
            hairline,
            if theme.dark {
                Color::WHITE.alpha(0.14)
            } else {
                Color::BLACK.alpha(0.10)
            },
        )
        .hit()
        .on_press_tx(|s: &mut StudioState, tx: &mut Tx| {
            s.reset_lab_to_preset();
            tx.wake_after(Duration::ZERO);
        })
        .child(
            icon(&MacIcon::REFRESH, 12.0)
                .color(pal.label_primary)
                .a11y_hidden(),
        );

    let live_sync_badge = row()
        .key("lab-live-sync-badge")
        .h(18.0)
        .px(6.0)
        .gap(4.0)
        .center_y()
        .radius(9.0)
        .fill(srgb_rgba(48, 209, 88, if theme.dark { 0.16 } else { 0.13 }))
        .border(hairline, srgb_rgba(48, 209, 88, 0.45))
        .child(
            el().size(5.0, 5.0)
                .radius(2.5)
                .fill(srgb_rgba(48, 218, 110, 1.0)),
        )
        .child(
            text(ui_theme.tr("Live -> Kit", "实时同步"))
                .font(MacTypography::single_line(MacTextRole::Caption2, true))
                .color(if theme.dark {
                    srgb_rgba(138, 244, 176, 1.0)
                } else {
                    srgb_rgba(16, 118, 58, 1.0)
                }),
        );

    let sticky_header = col()
        .key("lab-rack-sticky-header")
        .w_full()
        .px(12.0)
        .pt(10.0)
        .pb(10.0)
        .gap(7.0)
        .border_sides(
            [0.0, 0.0, hairline, 0.0],
            if theme.dark {
                Color::WHITE.alpha(0.12)
            } else {
                Color::BLACK.alpha(0.10)
            },
        )
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(
                    text(ui_theme.tr("Optical & Physics Rack", "光学与物理调参机架"))
                        .font(MacTypography::single_line(MacTextRole::Subheadline, true))
                        .color(pal.label_primary),
                )
                .child(
                    row()
                        .gap(6.0)
                        .center_y()
                        .child(live_sync_badge)
                        .child(reset_btn),
                ),
        )
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    text(ui_theme.tr("Lens", "透镜"))
                        .font(MacTypography::single_line(MacTextRole::Caption1, false))
                        .color(pal.label_secondary)
                        .w(36.0),
                )
                .child(el().grow(1.0).min_w(0.0).child(lock_seg)),
        )
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    text(ui_theme.tr("Time", "倍速"))
                        .font(MacTypography::single_line(MacTextRole::Caption1, false))
                        .color(pal.label_secondary)
                        .w(36.0),
                )
                .child(el().grow(1.0).min_w(0.0).child(ts_seg)),
        );

    // --- Scrollable 3 Collapsible Drawers ---
    let opt = state.lab_spec.optical;
    let phys = state.lab_spec.physics;

    // 5-profile selector strip inside Drawer 0
    let mut prof_strip = row()
        .key("lab-profile-strip")
        .w_full()
        .gap(2.0)
        .padding(2.0)
        .radius(7.0)
        .fill(if theme.dark {
            Color::WHITE.alpha(0.07)
        } else {
            Color::BLACK.alpha(0.05)
        });
    for prof in SurfaceProfile::ALL {
        let sel = opt.profile == prof;
        let (bg, bdr, fg) = neutral_pill_colors(sel, theme);
        prof_strip = prof_strip.child(
            row()
                .key(format!("lab-prof-{}", prof.index()))
                .role("button")
                .label(prof.short_label())
                .grow(1.0)
                .min_w(0.0)
                .h(22.0)
                .center()
                .radius(5.0)
                .fill(bg)
                .border(hairline, bdr)
                .hit()
                .on_press(move |s: &mut StudioState| {
                    s.lab_spec.optical.profile = prof;
                    s.sync_lab_spec_to_kit();
                })
                .child(
                    text(prof.short_label())
                        .font(MacTypography::single_line(MacTextRole::Caption2, sel))
                        .color(fg),
                ),
        );
    }

    let drawer0_body = col()
        .w_full()
        .gap(3.0)
        .child(prof_strip)
        .child(build_param_row(
            &ui_theme,
            "bezel-width",
            LabParamId::BezelWidthPx,
            ui_theme.tr("Bezel", "倒角宽"),
            opt.bezel_width_px,
            2.0,
            36.0,
            format!("{:.1}px", opt.bezel_width_px),
            |s, v| s.lab_spec.optical.bezel_width_px = v,
        ))
        .child(build_param_row(
            &ui_theme,
            "thickness",
            LabParamId::GlassThicknessPx,
            ui_theme.tr("Thick", "厚度"),
            opt.glass_thickness_px,
            0.0,
            48.0,
            format!("{:.1}px", opt.glass_thickness_px),
            |s, v| s.lab_spec.optical.glass_thickness_px = v,
        ))
        .child(build_param_row(
            &ui_theme,
            "ior",
            LabParamId::Ior,
            "IOR",
            opt.ior,
            1.0,
            2.2,
            format!("{:.2}", opt.ior),
            |s, v| s.lab_spec.optical.ior = v,
        ))
        .child(build_param_row(
            &ui_theme,
            "lip-mix",
            LabParamId::LipMix,
            "Lip Mix",
            opt.lip_mix,
            0.0,
            1.2,
            format!("{:.2}", opt.lip_mix),
            |s, v| s.lab_spec.optical.lip_mix = v,
        ))
        .child(build_param_row(
            &ui_theme,
            "frost-blur",
            LabParamId::FrostBlurDip,
            ui_theme.tr("Blur", "模糊"),
            opt.frost_blur_dip,
            0.0,
            48.0,
            format!("{:.1}pt", opt.frost_blur_dip),
            |s, v| s.lab_spec.optical.frost_blur_dip = v,
        ))
        .child(build_param_row(
            &ui_theme,
            "frost-mix",
            LabParamId::FrostMix,
            ui_theme.tr("Frost", "雾度"),
            opt.frost_mix,
            0.0,
            1.0,
            format!("{:.2}", opt.frost_mix),
            |s, v| s.lab_spec.optical.frost_mix = v,
        ))
        .child(build_param_row(
            &ui_theme,
            "tint-alpha",
            LabParamId::TintAlpha,
            ui_theme.tr("Tint", "底色"),
            opt.tint_alpha,
            0.0,
            0.96,
            format!("{:.2}", opt.tint_alpha),
            |s, v| s.lab_spec.optical.tint_alpha = v,
        ))
        .child(build_param_row(
            &ui_theme,
            "squircle-n",
            LabParamId::SquircleN,
            "Squircle n",
            opt.squircle_n,
            2.0,
            5.0,
            format!("{:.1}", opt.squircle_n),
            |s, v| s.lab_spec.optical.squircle_n = v,
        ));

    let drawer1_body = col()
        .w_full()
        .gap(3.0)
        .child(build_param_row(
            &ui_theme,
            "dispersion",
            LabParamId::Dispersion,
            ui_theme.tr("Disperse", "色散"),
            opt.dispersion,
            0.0,
            0.25,
            format!("{:.3}", opt.dispersion),
            |s, v| s.lab_spec.optical.dispersion = v,
        ))
        .child(build_param_row(
            &ui_theme,
            "light-angle",
            LabParamId::LightAngleDeg,
            ui_theme.tr("Angle", "光角"),
            opt.light_angle_deg,
            -180.0,
            180.0,
            format!("{:+.0}°", opt.light_angle_deg),
            |s, v| s.lab_spec.optical.light_angle_deg = v,
        ))
        .child(build_param_row(
            &ui_theme,
            "spec-opacity",
            LabParamId::SpecularOpacity,
            ui_theme.tr("Specular", "清漆"),
            opt.specular_opacity,
            0.0,
            1.0,
            format!("{:.2}", opt.specular_opacity),
            |s, v| s.lab_spec.optical.specular_opacity = v,
        ))
        .child(build_param_row(
            &ui_theme,
            "spec-falloff",
            LabParamId::SpecularFalloff,
            ui_theme.tr("Falloff", "锐度"),
            opt.specular_falloff,
            1.5,
            12.0,
            format!("{:.1}", opt.specular_falloff),
            |s, v| s.lab_spec.optical.specular_falloff = v,
        ))
        .child(build_param_row(
            &ui_theme,
            "spec-sat",
            LabParamId::SpecularSaturation,
            ui_theme.tr("Chroma", "色度"),
            opt.specular_saturation,
            1.0,
            8.0,
            format!("{:.1}x", opt.specular_saturation),
            |s, v| s.lab_spec.optical.specular_saturation = v,
        ))
        .child(build_param_row(
            &ui_theme,
            "opp-rim",
            LabParamId::OppositeRimGain,
            ui_theme.tr("BackRim", "背光"),
            opt.opposite_rim_gain,
            0.0,
            1.0,
            format!("{:.2}", opt.opposite_rim_gain),
            |s, v| s.lab_spec.optical.opposite_rim_gain = v,
        ));

    let drawer2_body = col()
        .w_full()
        .gap(3.0)
        .child(build_param_row(
            &ui_theme,
            "press-resp",
            LabParamId::PressResponseS,
            ui_theme.tr("Press T", "按压周期"),
            phys.press_response_s,
            0.05,
            0.60,
            format!("{:.2}s", phys.press_response_s),
            |s, v| s.lab_spec.physics.press_response_s = v,
        ))
        .child(build_param_row(
            &ui_theme,
            "press-damp",
            LabParamId::PressDamping,
            ui_theme.tr("Press ζ", "按压阻尼"),
            phys.press_damping,
            0.25,
            1.20,
            format!("{:.2}", phys.press_damping),
            |s, v| s.lab_spec.physics.press_damping = v,
        ))
        .child(build_param_row(
            &ui_theme,
            "settle-resp",
            LabParamId::SettleResponseS,
            ui_theme.tr("Settle T", "收敛周期"),
            phys.settle_response_s,
            0.08,
            0.80,
            format!("{:.2}s", phys.settle_response_s),
            |s, v| s.lab_spec.physics.settle_response_s = v,
        ))
        .child(build_param_row(
            &ui_theme,
            "settle-damp",
            LabParamId::SettleDamping,
            ui_theme.tr("Settle ζ", "收敛阻尼"),
            phys.settle_damping,
            0.25,
            1.20,
            format!("{:.2}", phys.settle_damping),
            |s, v| s.lab_spec.physics.settle_damping = v,
        ))
        .child(build_param_row(
            &ui_theme,
            "lens-expand",
            LabParamId::LensExpandScale,
            ui_theme.tr("Expand", "透镜膨胀"),
            phys.lens_expand_scale,
            1.10,
            2.00,
            format!("{:.2}x", phys.lens_expand_scale),
            |s, v| s.lab_spec.physics.lens_expand_scale = v,
        ))
        .child(build_param_row(
            &ui_theme,
            "vel-stretch",
            LabParamId::VelocityStretch,
            ui_theme.tr("Stretch", "速度拉伸"),
            phys.velocity_stretch,
            0.0,
            0.35,
            format!("{:.2}", phys.velocity_stretch),
            |s, v| s.lab_spec.physics.velocity_stretch = v,
        ))
        .child(build_param_row(
            &ui_theme,
            "rubber-lim",
            LabParamId::RubberLimit,
            ui_theme.tr("BandLim", "拉筋上限"),
            phys.rubber_limit,
            0.02,
            0.25,
            format!("{:.2}", phys.rubber_limit),
            |s, v| s.lab_spec.physics.rubber_limit = v,
        ))
        .child(build_param_row(
            &ui_theme,
            "rubber-coeff",
            LabParamId::RubberCoeff,
            ui_theme.tr("BandK", "拉筋系数"),
            phys.rubber_coeff,
            0.05,
            0.65,
            format!("{:.2}", phys.rubber_coeff),
            |s, v| s.lab_spec.physics.rubber_coeff = v,
        ))
        .child(build_param_row(
            &ui_theme,
            "jelly-damp",
            LabParamId::JellyDamping,
            ui_theme.tr("Jelly ζ", "果冻阻尼"),
            phys.jelly_damping,
            0.22,
            1.00,
            format!("{:.2}", phys.jelly_damping),
            |s, v| s.lab_spec.physics.jelly_damping = v,
        ))
        .child(build_param_row(
            &ui_theme,
            "liquid-merge",
            LabParamId::LiquidMergePx,
            ui_theme.tr("Merge", "液桥融合"),
            phys.liquid_merge_px,
            0.0,
            48.0,
            format!("{:.0}px", phys.liquid_merge_px),
            |s, v| s.lab_spec.physics.liquid_merge_px = v,
        ));

    let scroll_body = col()
        .w_full()
        .px(12.0)
        .py(8.0)
        .gap(10.0)
        .child(build_drawer(
            &ui_theme,
            0,
            state.lab_drawer_open[0],
            ui_theme.tr("Surface & Refraction", "曲面与折射光学"),
            drawer0_body,
        ))
        .child(build_drawer(
            &ui_theme,
            1,
            state.lab_drawer_open[1],
            ui_theme.tr("Clear-Coat & Dispersion", "清漆高光与色散"),
            drawer1_body,
        ))
        .child(build_drawer(
            &ui_theme,
            2,
            state.lab_drawer_open[2],
            ui_theme.tr("Spring & Rubber-Band", "弹簧刚度与橡皮筋"),
            drawer2_body,
        ))
        .child(
            text(ui_theme.tr(
                "Tip: Double-click any row to reset · Hold ⌥ for 0.25x fine scrub",
                "提示：双击参数行单项复位默认值 · 按住 ⌥ 0.25x 精调",
            ))
            .font(MacTypography::style(MacTextRole::Caption2, false))
            .color(pal.label_tertiary)
            .wrap(),
        )
        .child(spacer().h(10.0));

    let scroller = MacScrollArea::new("lab-rack-scroll", scroll_body)
        .state(&state.lab_rack_scroll)
        .edge_style(ScrollEdgeStyle::Soft)
        .grow(1.0)
        .build(&ui_theme);

    // --- Sticky Footer ---
    let copy_btn = MacButton::new(ui_theme.tr("Copy Rust", "复制 Rust 常量"))
        .key("lab-copy-rust-btn")
        .size(ControlSize::Small)
        .on_press_tx(|s: &mut StudioState, tx: &mut Tx| {
            let code = s.lab_spec.to_rust_constants_snippet();
            tx.copy(code);
            let msg = s
                .theme
                .tr("Copied Rust constant", "已复制 Rust 常量")
                .to_owned();
            s.set_lab_toast(msg);
        })
        .build(&ui_theme);

    let save_btn = MacButton::new(ui_theme.tr("Save Config", "保存至 motion_config"))
        .key("lab-save-config-btn")
        .size(ControlSize::Small)
        .on_press(|s: &mut StudioState| {
            if let Err(err) = s.save_lab_preset_to_motion_config() {
                s.set_lab_toast(format!("Save failed: {err}"));
            }
        })
        .build(&ui_theme);

    let sticky_footer = row()
        .key("lab-rack-sticky-footer")
        .w_full()
        .h(46.0)
        .px(12.0)
        .gap(8.0)
        .center_y()
        .border_sides(
            [hairline, 0.0, 0.0, 0.0],
            if theme.dark {
                Color::WHITE.alpha(0.12)
            } else {
                Color::BLACK.alpha(0.10)
            },
        )
        .child(el().grow(1.0).min_w(0.0).child(copy_btn))
        .child(el().grow(1.0).min_w(0.0).child(save_btn));

    let (top_bg, bot_bg, div_c) = if theme.reduce_transparency {
        if theme.dark {
            (
                srgb_rgba(24, 26, 33, 0.98),
                srgb_rgba(20, 22, 28, 0.98),
                Color::WHITE.alpha(0.20),
            )
        } else {
            (
                srgb_rgba(248, 249, 252, 0.98),
                srgb_rgba(242, 244, 249, 0.98),
                Color::BLACK.alpha(0.16),
            )
        }
    } else if theme.dark {
        (
            srgb_rgba(22, 25, 36, 0.72),
            srgb_rgba(14, 17, 26, 0.78),
            Color::WHITE.alpha(0.12),
        )
    } else {
        (
            srgb_rgba(255, 255, 255, 0.80),
            srgb_rgba(246, 248, 253, 0.74),
            Color::BLACK.alpha(0.10),
        )
    };

    let mut rack = col()
        .key("lab-tuning-rack")
        .motion(Spring::NONE)
        .w(LAB_RACK_WIDTH_DIP)
        .h_full()
        .min_h(0.0)
        .gradient(top_bg, bot_bg)
        .border_sides([0.0, 0.0, 0.0, hairline], div_c)
        .child(sticky_header)
        .child(scroller)
        .child(sticky_footer);

    if !theme.reduce_transparency && theme.backdrop_mode == GlassBackdropMode::InWindowBlur {
        rack = rack.backdrop_blur(20.0);
    }
    rack
}

fn build_drawer(theme: &MacTheme, idx: usize, open: bool, title: &str, body: El) -> El {
    let pal = theme.palette();
    let chevron = if open {
        &MacIcon::CHEVRON_DOWN
    } else {
        &MacIcon::CHEVRON_RIGHT
    };
    let header = row()
        .key(format!("lab-drawer-{idx}"))
        .role("button")
        .label(title)
        .w_full()
        .h(24.0)
        .gap(5.0)
        .center_y()
        .hit()
        .on_press(move |s: &mut StudioState| {
            s.lab_drawer_open[idx] = !s.lab_drawer_open[idx];
        })
        .child(icon(chevron, 10.0).color(pal.label_secondary).a11y_hidden())
        .child(
            text(title)
                .font(MacTypography::single_line(MacTextRole::Caption1, true))
                .color(pal.label_primary),
        );

    let mut group = col().w_full().gap(4.0).child(header);
    if open {
        group = group.child(body);
    }
    group
}

#[allow(clippy::too_many_arguments)]
fn build_param_row(
    theme: &MacTheme,
    slug: &str,
    param_id: LabParamId,
    label_txt: &str,
    value: f32,
    min: f32,
    max: f32,
    formatted: String,
    apply: fn(&mut StudioState, f32),
) -> El {
    let pal = theme.palette();
    let slider = MacSlider::new(format!("lab-sl-{slug}"), value)
        .range(min..=max)
        .width(136.0)
        .size(ControlSize::Mini)
        .label(label_txt)
        .hide_label()
        .on_change(move |s: &mut StudioState, next, _| {
            apply(s, next.clamp(min, max));
            s.sync_lab_spec_to_kit();
        })
        .build(theme);

    let label_btn = row()
        .key(format!("lab-param-row-{slug}"))
        .role("button")
        .label(label_txt)
        .w(66.0)
        .h(28.0)
        .center_y()
        .hit()
        .on_press(move |s: &mut StudioState| {
            s.handle_lab_param_row_click(param_id);
        })
        .child(
            text(label_txt)
                .font(MacTypography::single_line(MacTextRole::Caption1, false))
                .color(pal.label_secondary),
        );

    let value_btn = row()
        .key(format!("lab-param-val-{slug}"))
        .w(54.0)
        .h(28.0)
        .justify_end()
        .center_y()
        .hit()
        .on_press(move |s: &mut StudioState| {
            s.handle_lab_param_row_click(param_id);
        })
        .child(
            text(formatted)
                .font(MacTypography::single_line(MacTextRole::Caption1, false).tabular_nums())
                .color(pal.label_primary),
        );

    row()
        .w_full()
        .h(28.0)
        .gap(6.0)
        .center_y()
        .child(label_btn)
        .child(el().grow(1.0).min_w(0.0).center_y().child(slider))
        .child(value_btn)
}

// ---------------------------------------------------------------------------
// High-Precision Anti-Aliased CPU Instrument Plotters (2D Raytracer & 120Hz Oscilloscope)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn blend_px(buf: &mut [u8], w: u32, h: u32, x: i32, y: i32, r: f32, g: f32, b: f32, a: f32) {
    if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 || a <= 0.002 {
        return;
    }
    let idx = ((y as u32 * w + x as u32) * 4) as usize;
    let ac = a.clamp(0.0, 1.0);
    let inv = 1.0 - ac;
    buf[idx] = (f32::from(buf[idx]) * inv + r * ac).round().clamp(0.0, 255.0) as u8;
    buf[idx + 1] = (f32::from(buf[idx + 1]) * inv + g * ac)
        .round()
        .clamp(0.0, 255.0) as u8;
    buf[idx + 2] = (f32::from(buf[idx + 2]) * inv + b * ac)
        .round()
        .clamp(0.0, 255.0) as u8;
    buf[idx + 3] = 255;
}

#[allow(clippy::too_many_arguments)]
fn draw_aa_segment(
    buf: &mut [u8],
    w: u32,
    h: u32,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    thickness: f32,
    rgba: [f32; 4],
) {
    let half_t = thickness * 0.5;
    let pad = half_t + 1.5;
    let min_x = (x0.min(x1) - pad).floor().max(0.0) as i32;
    let max_x = (x0.max(x1) + pad).ceil().min((w - 1) as f32) as i32;
    let min_y = (y0.min(y1) - pad).floor().max(0.0) as i32;
    let max_y = (y0.max(y1) + pad).ceil().min((h - 1) as f32) as i32;
    let vx = x1 - x0;
    let vy = y1 - y0;
    let len_sq = (vx * vx + vy * vy).max(1e-6);

    for py in min_y..=max_y {
        let fy = py as f32 + 0.5;
        for px in min_x..=max_x {
            let fx = px as f32 + 0.5;
            let t = (((fx - x0) * vx + (fy - y0) * vy) / len_sq).clamp(0.0, 1.0);
            let cx = x0 + vx * t;
            let cy = y0 + vy * t;
            let dist = (fx - cx).hypot(fy - cy);
            let cov = (half_t + 0.75 - dist).clamp(0.0, 1.0);
            if cov > 0.0 {
                blend_px(buf, w, h, px, py, rgba[0], rgba[1], rgba[2], rgba[3] * cov);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_aa_dashed_segment(
    buf: &mut [u8],
    w: u32,
    h: u32,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    thickness: f32,
    dash_px: f32,
    rgba: [f32; 4],
) {
    let dist = (x1 - x0).hypot(y1 - y0);
    if dist < 1.0 {
        return;
    }
    let steps = (dist / (dash_px * 2.0)).ceil().max(1.0) as usize;
    for i in 0..steps {
        let t0 = (i as f32 * 2.0 * dash_px / dist).min(1.0);
        let t1 = ((i as f32 * 2.0 + 1.0) * dash_px / dist).min(1.0);
        if t1 > t0 {
            draw_aa_segment(
                buf,
                w,
                h,
                x0 + (x1 - x0) * t0,
                y0 + (y1 - y0) * t0,
                x0 + (x1 - x0) * t1,
                y0 + (y1 - y0) * t1,
                thickness,
                rgba,
            );
        }
    }
}

fn draw_aa_disc(
    buf: &mut [u8],
    w: u32,
    h: u32,
    cx: f32,
    cy: f32,
    radius: f32,
    rgba: [f32; 4],
) {
    let pad = radius + 1.5;
    let min_x = (cx - pad).floor().max(0.0) as i32;
    let max_x = (cx + pad).ceil().min((w - 1) as f32) as i32;
    let min_y = (cy - pad).floor().max(0.0) as i32;
    let max_y = (cy + pad).ceil().min((h - 1) as f32) as i32;
    for py in min_y..=max_y {
        let fy = py as f32 + 0.5;
        for px in min_x..=max_x {
            let fx = px as f32 + 0.5;
            let dist = (fx - cx).hypot(fy - cy);
            let cov = (radius + 0.7 - dist).clamp(0.0, 1.0);
            if cov > 0.0 {
                blend_px(buf, w, h, px, py, rgba[0], rgba[1], rgba[2], rgba[3] * cov);
            }
        }
    }
}

struct PlotCache<K> {
    key: K,
    pixels: Pixels,
    scratch: Vec<u8>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct CrossSectionCacheKey {
    w: u32,
    h: u32,
    dark: bool,
    reduce_transparency: bool,
    profile: SurfaceProfile,
    bezel_bits: u32,
    thick_bits: u32,
    ior_bits: u32,
    lip_mix_bits: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct OscilloscopeCacheKey {
    w: u32,
    h: u32,
    dark: bool,
    reduce_transparency: bool,
    specimen: LabSpecimenKind,
    sample_len: usize,
    front_time_bits: u32,
    back_time_bits: u32,
    back_pos_bits: u32,
    back_active_bits: u32,
    back_target_bits: u32,
}

static CROSS_SECTION_CACHE: Mutex<Option<PlotCache<CrossSectionCacheKey>>> = Mutex::new(None);
static OSCILLOSCOPE_CACHE: Mutex<Option<PlotCache<OscilloscopeCacheKey>>> = Mutex::new(None);

fn cached_plot<K: Eq>(
    slot: &Mutex<Option<PlotCache<K>>>,
    key: K,
    w: u32,
    h: u32,
    draw: impl FnOnce(&mut [u8]),
) -> Pixels {
    let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(entry) = guard.as_ref()
        && entry.key == key
    {
        return entry.pixels.clone();
    }
    let byte_len = (w as usize) * (h as usize) * 4;
    let (pixels, mut buf) = match guard.take() {
        Some(entry) => (entry.pixels, entry.scratch),
        None => (Pixels::new(), Vec::new()),
    };
    buf.resize(byte_len, 0);
    draw(&mut buf);
    let recycled = pixels.replace(w, h, buf);
    *guard = Some(PlotCache {
        key,
        pixels: pixels.clone(),
        scratch: recycled,
    });
    pixels
}

fn clear_plot_cache_slot<K>(slot: &Mutex<Option<PlotCache<K>>>) {
    if let Ok(mut guard) = slot.lock()
        && let Some(entry) = guard.take()
    {
        entry.pixels.set(0, 0, Vec::new());
    }
}

/// Releases cached 2D raytracer and oscilloscope pixel buffers when leaving Optical Lab.
pub fn clear_plot_caches() {
    clear_plot_cache_slot(&CROSS_SECTION_CACHE);
    clear_plot_cache_slot(&OSCILLOSCOPE_CACHE);
}

/// Renders the exact 2D Lens Cross-Section `Z(x)` + 17-Ray Snell Raytracer diagram (`Pixels`).
fn render_cross_section_pixels(state: &StudioState, w: u32, h: u32) -> Pixels {
    let opt = &state.lab_spec.optical;
    let key = CrossSectionCacheKey {
        w,
        h,
        dark: state.theme.dark,
        reduce_transparency: state.theme.reduce_transparency,
        profile: opt.profile,
        bezel_bits: opt.bezel_width_px.to_bits(),
        thick_bits: opt.glass_thickness_px.to_bits(),
        ior_bits: opt.ior.to_bits(),
        lip_mix_bits: opt.lip_mix.to_bits(),
    };
    cached_plot(&CROSS_SECTION_CACHE, key, w, h, |buf| {
        draw_cross_section_rgba(state, w, h, buf);
    })
}

fn draw_cross_section_rgba(state: &StudioState, w: u32, h: u32, buf: &mut [u8]) {
    let dark = state.theme.dark;
    let bg = if state.theme.reduce_transparency {
        if dark { [16u8, 18, 24] } else { [244u8, 246, 250] }
    } else if dark {
        [14u8, 17, 26]
    } else {
        [242u8, 245, 251]
    };

    for px in buf.as_chunks_mut::<4>().0 {
        px[0] = bg[0];
        px[1] = bg[1];
        px[2] = bg[2];
        px[3] = 255;
    }

    let grid_c = if dark {
        [255.0, 255.0, 255.0, 0.06]
    } else {
        [18.0, 24.0, 36.0, 0.07]
    };
    let wf = w as f32;
    let hf = h as f32;
    for i in 1..8 {
        let gx = wf * (i as f32 / 8.0);
        draw_aa_segment(buf, w, h, gx, 0.0, gx, hf, 1.0, grid_c);
    }
    for j in 1..6 {
        let gy = hf * (j as f32 / 6.0);
        draw_aa_segment(buf, w, h, 0.0, gy, wf, gy, 1.0, grid_c);
    }

    // Half-width chosen proportional to bezel so both Lip outer-cyan & inner-amber zones read clearly
    let opt = &state.lab_spec.optical;
    let hw_model = (opt.bezel_width_px * 1.45).clamp(24.0, 72.0);
    let trace = trace_cross_section_17_rays(opt, hw_model);

    let pad_x = wf * 0.09;
    let base_y = hf * 0.84;
    let top_y = hf * 0.24;
    let sky_y = hf * 0.05;
    let span_x = wf - pad_x * 2.0;
    let span_z = (base_y - top_y).max(40.0);
    let max_z = trace.max_height.max(12.0);

    let map_x = |x: f32| -> f32 { pad_x + ((x + trace.half_width) / (2.0 * trace.half_width)) * span_x };
    let map_z = |z: f32| -> f32 { base_y - (z / max_z) * span_z };

    // Soft glass body interior fill under Z(x)
    let fill_col = if dark {
        [72.0, 178.0, 255.0, 0.14]
    } else {
        [0.0, 122.0, 255.0, 0.12]
    };
    for col_x in (pad_x as i32)..=((wf - pad_x) as i32) {
        let u_x = ((col_x as f32 - pad_x) / span_x).clamp(0.0, 1.0);
        let idx_f = u_x * (trace.curve.len() - 1) as f32;
        let i0 = (idx_f.floor() as usize).min(trace.curve.len() - 1);
        let i1 = (i0 + 1).min(trace.curve.len() - 1);
        let frac = idx_f - i0 as f32;
        let z_val = trace.curve[i0][1] * (1.0 - frac) + trace.curve[i1][1] * frac;
        let y_top = map_z(z_val).round() as i32;
        let y_bot = base_y.round() as i32;
        for py in y_top.max(0)..=y_bot.min(h as i32 - 1) {
            blend_px(
                buf,
                w,
                h,
                col_x,
                py,
                fill_col[0],
                fill_col[1],
                fill_col[2],
                fill_col[3],
            );
        }
    }

    // Backdrop plane baseline z = 0
    let base_line_c = if dark {
        [235.0, 240.0, 250.0, 0.52]
    } else {
        [30.0, 36.0, 48.0, 0.50]
    };
    draw_aa_segment(buf, w, h, 14.0, base_y, wf - 14.0, base_y, 2.2, base_line_c);

    // 17 vertical parallel incident rays + exact Snell refracted interior paths
    let inc_c = if dark {
        [220.0, 232.0, 255.0, 0.28]
    } else {
        [52.0, 64.0, 88.0, 0.26]
    };
    for ray in trace.rays {
        let ex = map_x(ray.entry_x);
        let ey = map_z(ray.entry_z);
        let ox = map_x(ray.exit_x).clamp(10.0, wf - 10.0);

        // Incident vertical ray from top to upper surface
        draw_aa_segment(buf, w, h, ex, sky_y, ex, ey, 1.5, inc_c);

        // Refracted ray inside glass (color-coded: cyan converging / amber diverging / silver flat)
        let ray_c = match ray.kind {
            RayConvergence::Converging => {
                if dark {
                    [56.0, 224.0, 255.0, 0.94]
                } else {
                    [0.0, 148.0, 218.0, 0.92]
                }
            }
            RayConvergence::Diverging => {
                if dark {
                    [255.0, 168.0, 48.0, 0.95]
                } else {
                    [218.0, 114.0, 10.0, 0.94]
                }
            }
            RayConvergence::Neutral => {
                if dark {
                    [172.0, 186.0, 206.0, 0.72]
                } else {
                    [96.0, 108.0, 128.0, 0.72]
                }
            }
        };
        draw_aa_segment(buf, w, h, ex, ey, ox, base_y, 2.2, ray_c);
        draw_aa_disc(buf, w, h, ex, ey, 2.6, ray_c);
        draw_aa_disc(buf, w, h, ox, base_y, 3.4, ray_c);
    }

    // Crisp upper glass surface profile Z(x) curve on top
    let curve_c = if dark {
        [228.0, 244.0, 255.0, 0.96]
    } else {
        [18.0, 48.0, 96.0, 0.94]
    };
    for seg in trace.curve.windows(2) {
        draw_aa_segment(
            buf,
            w,
            h,
            map_x(seg[0][0]),
            map_z(seg[0][1]),
            map_x(seg[1][0]),
            map_z(seg[1][1]),
            3.0,
            curve_c,
        );
    }
}

/// Renders the `120Hz` rolling `2.5s` Dual-Spring Oscilloscope (`pos` cyan, `active` emerald,
/// `target` dashed grey) as crisp anti-aliased `Pixels`.
fn render_oscilloscope_pixels(state: &StudioState, w: u32, h: u32) -> Pixels {
    let samples = &state.lab_osc.samples;
    let front_time_bits = samples.front().map_or(0, |s| s.time_s.to_bits());
    let (back_time_bits, back_pos_bits, back_active_bits, back_target_bits) =
        samples.back().map_or((0, 0, 0, 0), |s| {
            (
                s.time_s.to_bits(),
                s.pos.to_bits(),
                s.active.to_bits(),
                s.target.to_bits(),
            )
        });
    let key = OscilloscopeCacheKey {
        w,
        h,
        dark: state.theme.dark,
        reduce_transparency: state.theme.reduce_transparency,
        specimen: state.lab_specimen,
        sample_len: samples.len(),
        front_time_bits,
        back_time_bits,
        back_pos_bits,
        back_active_bits,
        back_target_bits,
    };
    cached_plot(&OSCILLOSCOPE_CACHE, key, w, h, |buf| {
        draw_oscilloscope_rgba(state, w, h, buf);
    })
}

fn draw_oscilloscope_rgba(state: &StudioState, w: u32, h: u32, buf: &mut [u8]) {
    let dark = state.theme.dark;
    let bg = if state.theme.reduce_transparency {
        if dark { [16u8, 18, 24] } else { [244u8, 246, 250] }
    } else if dark {
        [14u8, 17, 26]
    } else {
        [242u8, 245, 251]
    };

    for px in buf.as_chunks_mut::<4>().0 {
        px[0] = bg[0];
        px[1] = bg[1];
        px[2] = bg[2];
        px[3] = 255;
    }

    let wf = w as f32;
    let hf = h as f32;
    let pad_l = 18.0_f32;
    let pad_r = 16.0_f32;
    let pad_t = 22.0_f32;
    let pad_b = 22.0_f32;
    let plot_w = (wf - pad_l - pad_r).max(20.0);
    let plot_h = (hf - pad_t - pad_b).max(20.0);

    // Value range adapts cleanly for CenterSlider (`[-1.2..1.2]`), Segmented (`[-0.25..2.25]`),
    // and FreeLens jelly strain (`[0.70..1.32]`) vs Switch/Slider (`[-0.18..1.22]`).
    let (v_min, v_max) = match state.lab_specimen {
        LabSpecimenKind::CenterSlider => (-1.25_f32, 1.25_f32),
        LabSpecimenKind::Segmented => (-0.25_f32, 2.25_f32),
        LabSpecimenKind::FreeLens => (0.70_f32, 1.32_f32),
        _ => (-0.18_f32, 1.22_f32),
    };
    let map_y = |v: f32| -> f32 {
        let u = ((v - v_min) / (v_max - v_min)).clamp(0.0, 1.0);
        pad_t + (1.0 - u) * plot_h
    };

    let grid_c = if dark {
        [255.0, 255.0, 255.0, 0.07]
    } else {
        [18.0, 24.0, 36.0, 0.08]
    };
    // 5 vertical time divisions (0.5s each across 2.5s window)
    for i in 0..=5 {
        let gx = pad_l + (i as f32 / 5.0) * plot_w;
        draw_aa_segment(buf, w, h, gx, pad_t, gx, pad_t + plot_h, 1.0, grid_c);
    }
    // Reference horizontal lines
    let ref_vals: &[f32] = if state.lab_specimen == LabSpecimenKind::FreeLens {
        &[0.85, 1.0, 1.15]
    } else {
        &[0.0, 0.5, 1.0]
    };
    let strong_ref = if state.lab_specimen == LabSpecimenKind::FreeLens {
        1.0
    } else {
        0.0
    };
    for &ref_v in ref_vals {
        let gy = map_y(ref_v);
        let c = if (ref_v - strong_ref).abs() < 0.01 || (ref_v - 1.0).abs() < 0.01 {
            if dark {
                [255.0, 255.0, 255.0, 0.16]
            } else {
                [18.0, 24.0, 36.0, 0.18]
            }
        } else {
            grid_c
        };
        draw_aa_segment(buf, w, h, pad_l, gy, pad_l + plot_w, gy, 1.2, c);
    }

    let samples = &state.lab_osc.samples;
    if samples.len() >= 2 {
        let t_first = samples.front().map_or(0.0, |s| s.time_s);
        let t_last = samples.back().map_or(0.0, |s| s.time_s);
        // Auto-fit window during early transient capture (0.45s..2.5s) then roll at fixed 2.5s
        // so short Auto Flick captures (`t=350ms`) spread cleanly across the oscilloscope grid.
        let t_span = (t_last - t_first).clamp(0.42, 2.5);
        let t_start = if t_last - t_first >= 2.5 {
            t_last - 2.5
        } else {
            t_first
        };
        let map_x = |t: f32| -> f32 { pad_l + ((t - t_start) / t_span).clamp(0.0, 1.0) * plot_w };

        let target_c = if dark {
            [188.0, 198.0, 214.0, 0.65]
        } else {
            [88.0, 96.0, 114.0, 0.62]
        };
        let active_c = if dark {
            [48.0, 218.0, 130.0, 0.88]
        } else {
            [20.0, 158.0, 84.0, 0.88]
        };
        let pos_c = if dark {
            [52.0, 208.0, 255.0, 0.98]
        } else {
            [0.0, 132.0, 224.0, 0.96]
        };

        for idx in 1..samples.len() {
            let a = samples[idx - 1];
            let b = samples[idx];
            let x0 = map_x(a.time_s);
            let x1 = map_x(b.time_s);

            draw_aa_dashed_segment(
                buf,
                w,
                h,
                x0,
                map_y(a.target),
                x1,
                map_y(b.target),
                1.6,
                5.0,
                target_c,
            );
            draw_aa_segment(
                buf,
                w,
                h,
                x0,
                map_y(a.active),
                x1,
                map_y(b.active),
                2.2,
                active_c,
            );
            draw_aa_segment(
                buf,
                w,
                h,
                x0,
                map_y(a.pos),
                x1,
                map_y(b.pos),
                3.0,
                pos_c,
            );
        }

        if let Some(last) = samples.back() {
            let lx = map_x(last.time_s);
            draw_aa_disc(buf, w, h, lx, map_y(last.active), 3.8, active_c);
            draw_aa_disc(buf, w, h, lx, map_y(last.pos), 4.6, pos_c);
        }
    }
}

use std::time::Duration;

use macos_kit::controls::{ButtonRole, MacButton, MacPopUpButton};
use macos_kit::icons::MacIcon;
use macos_kit::tokens::colors::srgb_rgba;
use macos_kit::tokens::typography::{MacTextRole, MacTypography};
use macos_kit::{ControlSize, GlassBackdropMode, MacLanguage, MacTheme, SurfaceContext};
use rune::{Color, El, Spring, Tx, col, el, row, text};
use shell_ui::optical_lab::{LabBackdropKind, LabSpecimenKind, render_lab_stage_and_loupe};

use crate::state::StudioState;

use super::rack::build_right_tuning_rack;
use super::stage::{build_lower_analyzer_split, build_upper_stage_split};

/// Fixed width of the right-hand Optical & Physics Tuning Rack (`1280 - 210 - 320 - 24 = 726`).
pub const LAB_RACK_WIDTH_DIP: f32 = 320.0;
pub(super) const LAB_STAGE_DISPLAY_DIP: f32 = 296.0;
pub(super) const LAB_LOUPE_DISPLAY_DIP: f32 = 278.0;
pub(super) const LAB_TIME_SCALES: [f32; 4] = [0.10, 0.25, 0.50, 1.00];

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

pub(super) fn lab_panel_card(key: &str, theme: &MacTheme, content: El) -> El {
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

pub(super) fn neutral_pill_colors(selected: bool, theme: &MacTheme) -> (Color, Color, Color) {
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

fn build_specimen_pills(state: &StudioState) -> El {
    let theme = &state.theme;
    let hairline = theme.hairline_dip();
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
    pills
}

fn build_backdrop_popup(
    state: &StudioState,
    ui_theme: &MacTheme,
    overlay_layer: &mut Vec<El>,
) -> El {
    let zh = ui_theme.language == MacLanguage::Zh;
    let bd_options: [&str; 5] = [
        LabBackdropKind::DiagonalStripesRuler.label(zh),
        LabBackdropKind::BilingualTypography.label(zh),
        LabBackdropKind::TahoeWallpaper.label(zh),
        LabBackdropKind::FineCheckerboard.label(zh),
        LabBackdropKind::SplitLightDark.label(zh),
    ];
    MacPopUpButton::new(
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
    .build_with_layer(ui_theme, overlay_layer)
}

fn specimen_hint_text(specimen: LabSpecimenKind, ui_theme: &MacTheme) -> &'static str {
    match specimen {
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
    }
}

fn build_center_topbar(state: &StudioState, overlay_layer: &mut Vec<El>) -> El {
    let theme = &state.theme;
    let ui_theme = theme
        .with_size(ControlSize::Small)
        .with_context(SurfaceContext::ContentArea);
    let pal = theme.palette();

    let pills = build_specimen_pills(state);
    let backdrop_popup = build_backdrop_popup(state, &ui_theme, overlay_layer);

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

    let hint_text = specimen_hint_text(state.lab_specimen, &ui_theme);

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


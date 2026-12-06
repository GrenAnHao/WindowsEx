//! Right-hand live Inspector drawer controlling Theme polarity, High Contrast (`IC`),
//! 13 Apple System Accents (incl. `Gray`), 5 ControlSizes, SurfaceContext, 4 Backdrops, A11y
//! flags, Language (`EN / 中文`), and `El::time_scale` presets.

use macos_kit::containers::{MacFormRow, MacGroupedForm, MacScrollArea};
use macos_kit::controls::{MacSegmentedControl, MacSlider, MacSwitch};
use macos_kit::tokens::colors::srgb_rgba;
use macos_kit::tokens::typography::{MacTextRole, MacTextStyleExt, MacTypography};
use macos_kit::{
    ControlSize, GlassBackdropMode, MacAccent, MacLanguage, MacTheme, ScrollEdgeStyle,
    SurfaceContext,
};
use rune::{Color, El, col, el, row, text};

use crate::state::{CompareMode, STUDIO_TOPBAR_HEIGHT_DIP, StudioBackdrop, StudioState};

/// Fixed DIP width of the right Inspector drawer when open.
pub const INSPECTOR_WIDTH_DIP: f32 = 286.0;

fn build_alignment_form(state: &StudioState, ui_theme: &MacTheme) -> El {
    let palette = ui_theme.palette();
    let cmp_labels = [
        CompareMode::SideBySide.compact_label(ui_theme.language),
        CompareMode::OnionSkin.compact_label(ui_theme.language),
        CompareMode::PixelDiff.compact_label(ui_theme.language),
    ];
    MacGroupedForm::new()
        .key("inspector-alignment")
        .header(ui_theme.tr("1:1 Alignment Mode", "1:1 视觉对账模式"))
        .custom_row(
            col()
                .w_full()
                .padding(10.0)
                .gap(8.0)
                .child(
                    MacSegmentedControl::new(&cmp_labels, Some(state.compare_mode.index()))
                        .key("insp-compare-seg")
                        .fill_width(true)
                        .on_select(|s: &mut StudioState, idx| {
                            s.compare_mode = CompareMode::from_index(idx);
                        })
                        .build(ui_theme),
                )
                .child(
                    row()
                        .w_full()
                        .justify_between()
                        .center_y()
                        .gap(8.0)
                        .child(
                            text(format!(
                                "{} {}%",
                                ui_theme.tr("Onion", "叠图"),
                                (state.onion_opacity * 100.0).round() as i32
                            ))
                            .font(MacTypography::single_line(MacTextRole::Caption1, false).tabular_nums())
                            .color(palette.label_secondary),
                        )
                        .child(
                            MacSlider::new("insp-onion-sl", state.onion_opacity)
                                .label(ui_theme.tr("Onion Opacity", "叠图透明度"))
                                .hide_label()
                                .width(142.0)
                                .on_change(|s: &mut StudioState, v, _| {
                                    s.onion_opacity = v.clamp(0.0, 1.0);
                                })
                                .build(ui_theme),
                        ),
                ),
        )
        .build(ui_theme)
}

fn build_appearance_form(state: &StudioState, ui_theme: &MacTheme) -> El {
    MacGroupedForm::new()
        .key("inspector-appearance")
        .header(ui_theme.tr("Appearance & Contrast", "外观与对比度"))
        .row(
            MacFormRow::new(ui_theme.tr("Dark Mode", "深色模式"))
                .key("insp-dark")
                .trailing(
                    MacSwitch::new(state.theme.dark)
                        .key("insp-dark-sw")
                        .label(ui_theme.tr("Dark Mode", "深色模式"))
                        .hide_label()
                        .on_toggle(|s: &mut StudioState| s.set_dark(!s.theme.dark))
                        .build(ui_theme),
                ),
        )
        .row(
            MacFormRow::new(ui_theme.tr("High Contrast (IC)", "提高对比度 (IC)"))
                .key("insp-hc")
                .subtitle(ui_theme.tr("Official IC-Light / IC-Dark", "官方 IC 高对比映射"))
                .trailing(
                    MacSwitch::new(state.theme.high_contrast)
                        .key("insp-hc-sw")
                        .label(ui_theme.tr("High Contrast", "提高对比度"))
                        .hide_label()
                        .on_toggle(|s: &mut StudioState| {
                            s.theme.high_contrast = !s.theme.high_contrast;
                        })
                        .build(ui_theme),
                ),
        )
        .row(
            MacFormRow::new(ui_theme.tr("Window Active", "窗口活跃态"))
                .key("insp-win-active")
                .trailing(
                    MacSwitch::new(state.window_active)
                        .key("insp-win-active-sw")
                        .label(ui_theme.tr("Window Active", "窗口活跃态"))
                        .hide_label()
                        .on_toggle(|s: &mut StudioState| s.window_active = !s.window_active)
                        .build(ui_theme),
                ),
        )
        .build(ui_theme)
}

fn build_accent_swatch(state: &StudioState, acc: MacAccent, hairline: f32) -> El {
    let swatch_color = acc.color(state.theme.dark, state.theme.high_contrast);
    let selected = state.theme.accent == acc;
    let name = match state.theme.language {
        MacLanguage::En => acc.label_en(),
        MacLanguage::Zh => acc.label_zh(),
    };
    let inner_dot_color = if acc == MacAccent::Yellow && !state.theme.high_contrast {
        srgb_rgba(32, 32, 32, 0.85)
    } else {
        Color::WHITE
    };
    row()
        .key(format!("insp-accent-{}", acc.label_en()))
        .role("button")
        .label(name)
        .size(16.0, 16.0)
        .center()
        .radius(8.0)
        .fill(swatch_color)
        .border(
            hairline,
            if state.theme.dark {
                Color::WHITE.alpha(0.18)
            } else {
                Color::BLACK.alpha(0.16)
            },
        )
        .outline(
            if selected { 1.5 } else { 0.0 },
            1.5,
            if selected {
                swatch_color.alpha(0.65)
            } else {
                Color::TRANSPARENT
            },
        )
        .hit()
        .on_press(move |s: &mut StudioState| {
            s.theme.accent = acc;
            s.well_color = acc.color(s.theme.dark, s.theme.high_contrast);
        })
        .children(selected.then(|| {
            el().size(5.5, 5.5)
                .radius(2.75)
                .fill(inner_dot_color)
                .a11y_hidden()
        }))
}

fn build_accent_form(state: &StudioState, ui_theme: &MacTheme, hairline: f32) -> El {
    let palette = ui_theme.palette();
    let accent_grid = row()
        .w_full()
        .gaps(8.0, 8.0)
        .flex_wrap()
        .center_y()
        .children(
            MacAccent::ALL
                .iter()
                .copied()
                .map(|acc| build_accent_swatch(state, acc, hairline)),
        );

    let accent_name = match state.theme.language {
        MacLanguage::En => state.theme.accent.label_en(),
        MacLanguage::Zh => state.theme.accent.label_zh(),
    };
    MacGroupedForm::new()
        .key("inspector-accent")
        .header(ui_theme.tr("System Accent (13)", "系统强调色 (13)"))
        .custom_row(
            col()
                .w_full()
                .padding(10.0)
                .gap(8.0)
                .child(accent_grid)
                .child(
                    row()
                        .w_full()
                        .justify_between()
                        .child(
                            text(ui_theme.tr("Selected", "当前选择"))
                                .font(MacTypography::style(MacTextRole::Caption1, false))
                                .color(palette.label_secondary),
                        )
                        .child(
                            text(accent_name)
                                .font(MacTypography::style(MacTextRole::Caption1, true))
                                .color(state.theme.accent_color()),
                        ),
                ),
        )
        .build(ui_theme)
}

fn build_geometry_form(state: &StudioState, ui_theme: &MacTheme) -> El {
    let size_labels: [&str; 5] = match state.theme.language {
        MacLanguage::En => ["Mini", "Sm", "Med", "Lg", "XL"],
        MacLanguage::Zh => ["迷你", "小", "中", "大", "超大"],
    };
    let ctx_labels: [&str; 2] = match state.theme.language {
        MacLanguage::En => ["Content Area", "Over-Glass"],
        MacLanguage::Zh => ["内容区", "玻璃之上"],
    };
    let ctx_idx = if state.theme.context == SurfaceContext::ContentArea {
        0
    } else {
        1
    };

    MacGroupedForm::new()
        .key("inspector-geometry")
        .header(ui_theme.tr("Control Size & Surface", "控件尺寸与语境"))
        .custom_row(
            col()
                .w_full()
                .padding(10.0)
                .gap(8.0)
                .child(
                    MacSegmentedControl::new(&size_labels, Some(state.theme.control_size.index()))
                        .key("insp-size-seg")
                        .fill_width(true)
                        .on_select(|s: &mut StudioState, idx| {
                            if idx < ControlSize::ALL.len() {
                                s.theme.control_size = ControlSize::ALL[idx];
                            }
                        })
                        .build(ui_theme),
                )
                .child(
                    MacSegmentedControl::new(&ctx_labels, Some(ctx_idx))
                        .key("insp-ctx-seg")
                        .fill_width(true)
                        .on_select(|s: &mut StudioState, idx| {
                            s.theme.context = if idx == 0 {
                                SurfaceContext::ContentArea
                            } else {
                                SurfaceContext::OverGlass
                            };
                        })
                        .build(ui_theme),
                ),
        )
        .build(ui_theme)
}

fn build_a11y_form(state: &StudioState, ui_theme: &MacTheme) -> El {
    let palette = ui_theme.palette();
    let bd_labels = [
        StudioBackdrop::VividTahoeWallpaper.short_label(state.theme.language),
        StudioBackdrop::PureWhite.short_label(state.theme.language),
        StudioBackdrop::DarkMatte.short_label(state.theme.language),
        StudioBackdrop::SplitLightDark.short_label(state.theme.language),
    ];

    MacGroupedForm::new()
        .key("inspector-a11y")
        .header(ui_theme.tr("Backdrop & Accessibility", "背景与辅助功能"))
        .custom_row(
            col()
                .w_full()
                .padding(10.0)
                .gap(6.0)
                .child(
                    text(state.backdrop.label(state.theme.language))
                        .font(MacTypography::style(MacTextRole::Caption1, false))
                        .color(palette.label_secondary),
                )
                .child(
                    MacSegmentedControl::new(&bd_labels, Some(state.backdrop.index()))
                        .key("insp-backdrop-seg")
                        .fill_width(true)
                        .on_select(|s: &mut StudioState, idx| {
                            s.set_backdrop(StudioBackdrop::from_index(idx));
                        })
                        .build(ui_theme),
                ),
        )
        .row(
            MacFormRow::new(ui_theme.tr("Reduce Transparency", "降低透明度"))
                .key("insp-rt")
                .trailing(
                    MacSwitch::new(state.theme.reduce_transparency)
                        .key("insp-rt-sw")
                        .label(ui_theme.tr("Reduce Transparency", "降低透明度"))
                        .hide_label()
                        .on_toggle(|s: &mut StudioState| {
                            s.theme.reduce_transparency = !s.theme.reduce_transparency;
                        })
                        .build(ui_theme),
                ),
        )
        .row(
            MacFormRow::new(ui_theme.tr("Reduce Motion", "减弱动态效果"))
                .key("insp-rm")
                .trailing(
                    MacSwitch::new(state.theme.reduce_motion)
                        .key("insp-rm-sw")
                        .label(ui_theme.tr("Reduce Motion", "减弱动态效果"))
                        .hide_label()
                        .on_toggle(|s: &mut StudioState| {
                            s.theme.reduce_motion = !s.theme.reduce_motion;
                        })
                        .build(ui_theme),
                ),
        )
        .build(ui_theme)
}

fn build_motion_lang_form(state: &StudioState, ui_theme: &MacTheme) -> El {
    let palette = ui_theme.palette();
    let lang_idx = if state.theme.language == MacLanguage::En {
        0
    } else {
        1
    };
    let ts_labels: [&str; 4] = match state.theme.language {
        MacLanguage::En => ["0.25x", "0.5x", "1.0x", "Freeze"],
        MacLanguage::Zh => ["0.25x", "0.5x", "1.0x", "冻结"],
    };

    MacGroupedForm::new()
        .key("inspector-motion-lang")
        .header(ui_theme.tr("Language & Time Scale", "语言与时间倍率"))
        .custom_row(
            col()
                .w_full()
                .padding(10.0)
                .gap(8.0)
                .child(
                    MacSegmentedControl::new(&["English", "简体中文"], Some(lang_idx))
                        .key("insp-lang-seg")
                        .fill_width(true)
                        .on_select(|s: &mut StudioState, idx| {
                            s.theme.language = if idx == 0 {
                                MacLanguage::En
                            } else {
                                MacLanguage::Zh
                            };
                        })
                        .build(ui_theme),
                )
                .child(
                    MacSegmentedControl::new(&ts_labels, state.time_scale_preset_index())
                        .key("insp-timescale-seg")
                        .fill_width(true)
                        .on_select(|s: &mut StudioState, idx| {
                            s.select_time_scale_preset(idx);
                        })
                        .build(ui_theme),
                )
                .child(
                    row()
                        .w_full()
                        .justify_between()
                        .child(
                            text(ui_theme.tr("Effective El::time_scale", "当前时间倍率"))
                                .font(MacTypography::style(MacTextRole::Caption1, false))
                                .color(palette.label_secondary),
                        )
                        .child(
                            text(format!("{:.2}x", state.effective_time_scale()))
                                .font(MacTypography::style(MacTextRole::Caption1, true).tabular_nums())
                                .color(palette.label_primary),
                        ),
                ),
        )
        .build(ui_theme)
}

fn inspector_panel_colors(theme: &MacTheme) -> (Color, Color, Color) {
    if theme.reduce_transparency {
        if theme.dark {
            (
                srgb_rgba(24, 25, 32, 0.98),
                srgb_rgba(18, 19, 25, 0.98),
                Color::WHITE.alpha(0.16),
            )
        } else {
            (
                srgb_rgba(246, 247, 251, 0.98),
                srgb_rgba(240, 242, 247, 0.98),
                Color::BLACK.alpha(0.14),
            )
        }
    } else if theme.dark {
        (
            srgb_rgba(22, 25, 38, 0.62),
            srgb_rgba(14, 16, 26, 0.68),
            Color::WHITE.alpha(0.12),
        )
    } else {
        (
            srgb_rgba(255, 255, 255, 0.72),
            srgb_rgba(246, 248, 254, 0.64),
            Color::BLACK.alpha(0.10),
        )
    }
}

/// Renders the live Inspector panel bound to [`StudioState`].
pub fn build_inspector(state: &StudioState) -> El {
    // Keep inspector widgets legibly framed at `Small` inside `ContentArea` so 5-size or
    // OverGlass experiments on the stage never clip inspector controls.
    let ui_theme = state
        .theme
        .with_size(ControlSize::Small)
        .with_context(SurfaceContext::ContentArea);
    let palette = ui_theme.palette();
    let hairline = ui_theme.hairline_dip();

    let size_name = match state.theme.language {
        MacLanguage::En => state.theme.control_size.mode_name(),
        MacLanguage::Zh => state.theme.control_size.label_zh(),
    };
    let scroll_content = col()
        .w_full()
        .pt(STUDIO_TOPBAR_HEIGHT_DIP + 12.0)
        .pr(12.0)
        .pb(12.0)
        .pl(12.0)
        .gap(12.0)
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(
                    text(ui_theme.tr("Inspector", "检查器"))
                        .font(MacTypography::single_line(MacTextRole::Headline, false))
                        .color(palette.label_primary),
                )
                .child(
                    text(format!("{size_name} · {:.1}x", state.theme.dpi_scale))
                        .font(MacTypography::single_line(MacTextRole::Caption1, false).tabular_nums())
                        .color(palette.label_secondary),
                ),
        )
        .child(build_alignment_form(state, &ui_theme))
        .child(build_appearance_form(state, &ui_theme))
        .child(build_accent_form(state, &ui_theme, hairline))
        .child(build_geometry_form(state, &ui_theme))
        .child(build_a11y_form(state, &ui_theme))
        .child(build_motion_lang_form(state, &ui_theme));

    let (top_bg, bot_bg, divider) = inspector_panel_colors(&state.theme);

    let mut panel = col()
        .key("studio-inspector")
        .w(INSPECTOR_WIDTH_DIP)
        .h_full()
        .min_h(0.0)
        .gradient(top_bg, bot_bg)
        .border_sides([0.0, 0.0, 0.0, hairline], divider)
        .child(
            MacScrollArea::new("inspector-scroll", scroll_content)
                .edge_style(ScrollEdgeStyle::Soft)
                .scrollbar_top_inset(STUDIO_TOPBAR_HEIGHT_DIP)
                .grow(1.0)
                .build(&ui_theme),
        );
    if !state.theme.reduce_transparency
        && state.theme.backdrop_mode == GlassBackdropMode::InWindowBlur
    {
        panel = panel.backdrop_blur(22.0);
    }
    panel
}

#[allow(dead_code)]
fn _inspector_theme_guard(theme: &MacTheme) -> MacTheme {
    *theme
}

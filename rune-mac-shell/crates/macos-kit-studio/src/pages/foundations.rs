//! Foundations Page: 63 Colors (+ IC Diff), 13 Accents (incl. `Gray`), 22 Text Styles,
//! 8 `GlassTier`s (incl. `SmallTinted` & `SmallInactive`), 10 Materials, ScrollEdge Soft vs Hard,
//! 7 `_Control BG` roles, 48 `MacIcon`s & 21 `PointerKind` vectors.

use macos_kit::controls::MacSwitch;
use macos_kit::icons::{MacIcon, PointerKind};
use macos_kit::materials::{
    apply_bento_card, apply_control_bg, apply_elevation_shadow, apply_liquid_glass, apply_material,
    apply_scroll_edge_hard, apply_scroll_edge_soft,
};
use macos_kit::tokens::colors::{ControlBgRole, MAC_COLOR_ENTRIES, MacAccent, srgb_rgba};
use macos_kit::tokens::glass::{FloatingElevation, GlassTier, MaterialThickness};
use macos_kit::tokens::sizes::{
    ControlSize, MENU_CORNER_RADIUS_DIP, NOTIFICATION_CORNER_RADIUS_DIP, POPOVER_CORNER_RADIUS_DIP,
};
use macos_kit::tokens::typography::{MacTextRole, MacTextStyleExt, MacTypography, TextEmphasis};
use macos_kit::{ControlState, MacLanguage, MacTheme};
use rune::{Color, El, col, el, icon, row, text};

use crate::stage::{page_header, stage_card};
use crate::state::{StudioPageId, StudioState};

/// Renders the Foundations reference page.
pub fn build(state: &StudioState) -> El {
    let theme = &state.theme;

    let ic_diff_toggle = MacSwitch::new(state.foundations_ic_diff)
        .key("found-ic-diff")
        .label(theme.tr("Show Std vs IC Diff", "对比标准与 IC 高对比"))
        .on_toggle(|s: &mut StudioState| s.foundations_ic_diff = !s.foundations_ic_diff)
        .build(theme);

    let header = page_header(
        StudioPageId::Foundations,
        theme,
        state.backdrop,
        Some(ic_diff_toggle),
    );

    col()
        .w_full()
        .gap(16.0)
        .child(header)
        .child(materials_card(state))
        .child(colors_card(state))
        .child(typography_card(state))
        .child(vectors_card(state))
}

fn glass_tier_card(theme: &MacTheme, tier: GlassTier) -> El {
    let palette = theme.palette();
    let spec = tier.spec();
    let radius = match tier {
        GlassTier::Menu => MENU_CORNER_RADIUS_DIP,
        GlassTier::Popover => POPOVER_CORNER_RADIUS_DIP,
        GlassTier::Notification => NOTIFICATION_CORNER_RADIUS_DIP,
        GlassTier::Small
        | GlassTier::SmallTinted
        | GlassTier::SmallInactive
        | GlassTier::MediumLarge
        | GlassTier::MagnifyLens => 18.0,
    };
    let pill_badge = match tier {
        GlassTier::Small => Some(
            apply_liquid_glass(
                el().size(48.0, 19.0).radius(1000.0).center().child(
                    text(theme.tr("Pill", "胶囊"))
                        .font(MacTypography::single_line(MacTextRole::Caption2, true))
                        .color(palette.label_primary),
                ),
                GlassTier::Small,
                theme,
            )
            .radius(1000.0),
        ),
        GlassTier::MagnifyLens => Some(
            // Stack the crystal lens droplet directly on top of a miniature Tahoe aurora bar
            // using explicit absolute coordinates so optical refraction shines cleanly inside
            // the 56×24 slot with zero horizontal overflow.
            el().size(56.0, 24.0)
                .child(
                    el().absolute(2.0, 6.0)
                        .size(52.0, 12.0)
                        .radius(6.0)
                        .linear_gradient(
                            1.57,
                            [
                                (0.0, srgb_rgba(0, 136, 255, 0.92)),
                                (1.0, srgb_rgba(191, 90, 242, 0.92)),
                            ],
                        ),
                )
                .child(
                    apply_liquid_glass(
                        el().absolute(7.0, 1.0)
                            .size(42.0, 22.0)
                            .radius(1000.0)
                            .child(
                                el().pin(Some(2.0), Some(1.5), Some(2.0), None)
                                    .h(9.0)
                                    .radius(1000.0)
                                    .gradient(
                                        Color::WHITE.alpha(if theme.dark { 0.62 } else { 0.86 }),
                                        Color::TRANSPARENT,
                                    ),
                            ),
                        GlassTier::MagnifyLens,
                        theme,
                    )
                    .radius(1000.0),
                ),
        ),
        _ => None,
    };
    let (title_fg, sub_fg) = if tier == GlassTier::SmallTinted {
        (Color::WHITE, Color::WHITE.alpha(0.84))
    } else {
        (palette.label_primary, palette.label_secondary)
    };
    let mut top_row = row().w_full().justify_between().center_y().child(
        text(tier.name())
            .font(MacTypography::single_line(MacTextRole::Headline, false))
            .color(title_fg),
    );
    if let Some(sample) = pill_badge {
        top_row = top_row.child(sample);
    }
    apply_elevation_shadow(
        apply_liquid_glass(
            col()
                .grow(1.0)
                .min_w(140.0)
                .h(82.0)
                .px(12.0)
                .py(11.0)
                .radius(radius)
                .justify_between()
                .child(top_row)
                .child(
                    text(format!(
                        "frost {:.0} · ref {:.0}/{:.2}",
                        spec.frost_sigma,
                        spec.refraction_radius,
                        spec.refraction_intensity,
                    ))
                    .font(MacTypography::single_line(MacTextRole::Caption1, false).tabular_nums())
                    .color(sub_fg)
                    .truncate(),
                ),
            tier,
            theme,
        )
        .radius(radius),
        FloatingElevation::Popover,
        theme.dark,
    )
}

fn material_thickness_rows(theme: &MacTheme) -> El {
    let palette = theme.palette();
    let mut mat_rows = col().w_full().gap(12.0);
    for (label_mode, dark_mode) in [
        (theme.tr("Materials — Light (blur 60pt)", "材质阶梯 — 浅色 (60pt)"), false),
        (theme.tr("Materials — Dark (blur 60pt)", "材质阶梯 — 深色 (60pt)"), true),
    ] {
        let mat_theme = theme.with_dark(dark_mode);
        let mat_pal = mat_theme.palette();
        let mut r = row().w_full().gap(10.0);
        for thickness in MaterialThickness::ALL {
            let tile = apply_material(
                col()
                    .grow(1.0)
                    .min_w(90.0)
                    .h(58.0)
                    .padding(10.0)
                    .radius(12.0)
                    .justify_between()
                    .child(
                        text(thickness.name())
                            .font(MacTypography::single_line(MacTextRole::Callout, true))
                            .color(mat_pal.label_primary)
                            .truncate(),
                    )
                    .child(
                        text(if dark_mode {
                            theme.tr("Dark", "深色")
                        } else {
                            theme.tr("Light", "浅色")
                        })
                        .font(MacTypography::single_line(MacTextRole::Caption1, false))
                        .color(mat_pal.label_secondary),
                    ),
                thickness,
                &mat_theme,
            );
            r = r.child(tile);
        }
        // Host Dark Materials over a contrasting nocturnal Tahoe backdrop strip (and Light over a
        // soft pastel sky strip) so Thin / Ultra Thin labels maintain crisp WCAG AA legibility
        // regardless of the outer Studio theme or PureWhite backdrop.
        let swatch_strip = el()
            .w_full()
            .padding(10.0)
            .radius(14.0)
            .continuous_corners()
            .linear_gradient(
                1.57,
                if dark_mode {
                    [
                        (0.0, srgb_rgba(20, 40, 88, 1.0)),
                        (0.5, srgb_rgba(56, 36, 98, 1.0)),
                        (1.0, srgb_rgba(26, 62, 88, 1.0)),
                    ]
                } else {
                    [
                        (0.0, srgb_rgba(194, 224, 252, 1.0)),
                        (0.5, srgb_rgba(244, 216, 236, 1.0)),
                        (1.0, srgb_rgba(204, 242, 240, 1.0)),
                    ]
                },
            )
            .child(r);
        mat_rows = mat_rows.child(
            col()
                .w_full()
                .gap(6.0)
                .child(
                    text(label_mode)
                        .font(MacTypography::single_line(MacTextRole::Subheadline, true))
                        .color(palette.label_secondary),
                )
                .child(swatch_strip),
        );
    }
    mat_rows
}

fn scroll_edge_and_bento_row(theme: &MacTheme) -> El {
    let palette = theme.palette();
    row()
        .w_full()
        .gap(12.0)
        .child(
            el().grow(1.0)
                .radius(12.0)
                .continuous_corners()
                .clip_rounded(12.0)
                .border(theme.hairline_dip(), palette.table_column_separator)
                .child(apply_scroll_edge_soft(
                    col()
                        .w_full()
                        .h(58.0)
                        .padding(10.0)
                        .justify_between()
                        .child(
                            text(theme.tr("Scroll Edge — Soft", "渐进柔边 (Soft)"))
                                .font(MacTypography::single_line(MacTextRole::Callout, true))
                                .color(palette.label_primary),
                        )
                        .child(
                            text(theme.tr("r = 0→10 progressive + SCREEN", "r = 0→10 渐进模糊 + SCREEN"))
                                .font(MacTypography::single_line(MacTextRole::Caption1, false))
                                .color(palette.label_secondary),
                        ),
                    theme,
                    true,
                )),
        )
        .child(
            el().grow(1.0)
                .radius(12.0)
                .continuous_corners()
                .clip_rounded(12.0)
                .border(theme.hairline_dip(), palette.table_column_separator)
                .child(apply_scroll_edge_hard(
                    col()
                        .w_full()
                        .h(58.0)
                        .padding(10.0)
                        .justify_between()
                        .child(
                            text(theme.tr("Scroll Edge — Hard", "硬滚动边界 (Hard)"))
                                .font(MacTypography::single_line(MacTextRole::Callout, true))
                                .color(palette.label_primary),
                        )
                        .child(
                            text(theme.tr("blur 6pt + 1px divider", "6pt 模糊 + 1px 分割线"))
                                .font(MacTypography::single_line(MacTextRole::Caption1, false))
                                .color(palette.label_secondary),
                        ),
                    true,
                    theme,
                )),
        )
        .child(apply_bento_card(
            col()
                .grow(1.0)
                .h(58.0)
                .padding(10.0)
                .radius(12.0)
                .justify_between()
                .child(
                    text(theme.tr("Bento Card (Rest)", "Bento 内嵌卡（静息）"))
                        .font(MacTypography::single_line(MacTextRole::Callout, true))
                        .color(palette.label_primary),
                )
                .child(
                    text(theme.tr("No double backdrop_blur", "避免双层模糊发灰"))
                        .font(MacTypography::single_line(MacTextRole::Caption1, false))
                        .color(palette.label_secondary),
                ),
            false,
            theme,
        ))
        .child(apply_bento_card(
            col()
                .grow(1.0)
                .h(58.0)
                .padding(10.0)
                .radius(12.0)
                .justify_between()
                .child(
                    text(theme.tr("Bento Card (Active)", "Bento 内嵌卡（激活）"))
                        .font(MacTypography::single_line(MacTextRole::Callout, true))
                        .color(palette.label_primary),
                )
                .child(
                    text(theme.tr("Top-lit gradient bezel", "顶光渐变细线描边"))
                        .font(MacTypography::single_line(MacTextRole::Caption1, false))
                        .color(palette.label_secondary),
                ),
            true,
            theme,
        ))
}

/// Section 1: 8 `GlassTier`s + 10 official Materials + ScrollEdge / Bento surfaces.
fn materials_card(state: &StudioState) -> El {
    let theme = &state.theme;
    // Balanced 4×2 grid for all 8 official `GlassTier::ALL` (incl. `SmallTinted` & `SmallInactive`).
    let glass_grid = col()
        .w_full()
        .gap(12.0)
        .child(
            row()
                .w_full()
                .gap(12.0)
                .children(GlassTier::ALL[..4].iter().copied().map(|t| glass_tier_card(theme, t))),
        )
        .child(
            row()
                .w_full()
                .gap(12.0)
                .children(GlassTier::ALL[4..].iter().copied().map(|t| glass_tier_card(theme, t))),
        );

    stage_card(
        theme.tr(
            "8 Liquid Glass Tiers (incl. SmallTinted & SmallInactive) & 10 Materials",
            "8 档 Liquid Glass（含 SmallTinted / SmallInactive）与 10 档官方 Materials",
        ),
        Some(theme.tr(
            "Placed over the active backdrop to evaluate InWindowBlur refraction, specular rims & Reduce Transparency.",
            "直接铺设在当前画布背景上，便于检验模糊透射、顶光镜面边与降透明降级。",
        )),
        theme,
        col()
            .w_full()
            .gap(14.0)
            .child(glass_grid)
            .child(material_thickness_rows(theme))
            .child(scroll_edge_and_bento_row(theme)),
    )
}

fn accent_tile(theme: &MacTheme, acc: MacAccent) -> El {
    let palette = theme.palette();
    let std_c = acc.color(theme.dark, false);
    let vib_c = acc.vibrant(theme.dark, false);
    let ic_c = acc.color(theme.dark, true);
    let label = match theme.language {
        MacLanguage::En => acc.label_en(),
        MacLanguage::Zh => acc.label_zh(),
    };
    col()
        .grow(1.0)
        .min_w(68.0)
        .padding(7.0)
        .radius(9.0)
        .fill(palette.fill_quaternary)
        .gap(5.0)
        .child(
            row()
                .gap(3.0)
                .child(el().size(16.0, 16.0).radius(4.0).fill(std_c))
                .child(el().size(16.0, 16.0).radius(4.0).fill(vib_c))
                .child(
                    el().size(16.0, 16.0)
                        .radius(4.0)
                        .fill(ic_c)
                        .border(theme.hairline_dip(), palette.label_tertiary),
                ),
        )
        .child(
            text(label)
                .font(MacTypography::single_line(MacTextRole::Caption1, false))
                .color(palette.label_primary)
                .truncate(),
        )
}

fn control_bg_roles_row(state: &StudioState) -> El {
    let theme = &state.theme;
    let roles = [
        ("Bordered", ControlBgRole::Bordered, false),
        ("Prominent", ControlBgRole::Prominent, true),
        ("Destructive", ControlBgRole::Destructive, false),
        ("Prom. Dest.", ControlBgRole::ProminentDestructive, true),
        ("Tinted", ControlBgRole::Tinted, false),
        ("Toggle On", ControlBgRole::Toggle, true),
        ("Controls On", ControlBgRole::Controls, true),
    ];
    let mut ctrl_bg_row = row().w_full().gaps(8.0, 8.0).flex_wrap();
    for (name, role, on) in roles {
        let spec = theme.control_bg(role, ControlState::Rest, on, state.window_active);
        ctrl_bg_row = ctrl_bg_row.child(
            apply_control_bg(
                el().h(26.0)
                    .px(12.0)
                    .radius(6.0)
                    .center()
                    .child(
                        text(name)
                            .font(MacTypography::control_label(ControlSize::Medium, true))
                            .color(spec.fg),
                    ),
                role,
                ControlState::Rest,
                on,
                state.window_active,
                theme,
            ),
        );
    }
    ctrl_bg_row
}

fn semantic_colors_grid(state: &StudioState) -> El {
    let theme = &state.theme;
    let palette = theme.palette();
    let mut colors_grid = row().w_full().gaps(8.0, 8.0).flex_wrap();
    for entry in MAC_COLOR_ENTRIES {
        let std_c = entry.resolve(theme.dark, false);
        let ic_c = entry.resolve(theme.dark, true);
        let active_c = entry.resolve(theme.dark, theme.high_contrast);
        let mut swatches = row().gap(3.0).child(
            el().size(20.0, 20.0)
                .radius(5.0)
                .fill(active_c)
                .border(theme.hairline_dip(), palette.label_tertiary),
        );
        if state.foundations_ic_diff {
            swatches = swatches
                .child(
                    el().size(14.0, 20.0)
                        .radius(4.0)
                        .fill(std_c)
                        .border(theme.hairline_dip(), palette.label_quaternary),
                )
                .child(
                    el().size(14.0, 20.0)
                        .radius(4.0)
                        .fill(ic_c)
                        .border(theme.hairline_dip(), palette.label_secondary),
                );
        }
        colors_grid = colors_grid.child(
            row()
                .w(212.0)
                .px(8.0)
                .py(5.0)
                .gap(8.0)
                .center_y()
                .radius(7.0)
                .fill(palette.fill_quinary)
                .child(swatches)
                .child(
                    text(entry.name)
                        .font(MacTypography::style(MacTextRole::Caption1, false))
                        .color(palette.label_primary)
                        .truncate()
                        .grow(1.0)
                        .shrink(),
                ),
        );
    }
    colors_grid
}

/// Section 2: 13 Accents + 7 `_Control BG` roles + 63 semantic colors.
fn colors_card(state: &StudioState) -> El {
    let theme = &state.theme;
    let accent_row = col()
        .w_full()
        .gap(8.0)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .children(MacAccent::ALL[..7].iter().copied().map(|a| accent_tile(theme, a))),
        )
        .child(
            row()
                .w_full()
                .gap(8.0)
                .children(MacAccent::ALL[7..].iter().copied().map(|a| accent_tile(theme, a))),
        );

    stage_card(
        theme.tr(
            "63 Colors (+ IC Diff), 13 Accents (incl. Gray) & 7 _Control BG Roles",
            "63 语义色（含 IC 对比）、13 强调色（含灰色）与 7 组 _Control BG",
        ),
        Some(theme.tr(
            "Each accent renders Standard / Vibrant / IC swatches; full color table shows Active + Std/IC diff.",
            "每个强调色展示 Standard / Vibrant / IC 三态色块；全量色板展示当前值与 Std/IC 对照。",
        )),
        theme,
        col()
            .w_full()
            .gap(12.0)
            .child(accent_row)
            .child(control_bg_roles_row(state))
            .child(semantic_colors_grid(state)),
    )
}

/// Section 3: 22 Official Text Styles.
fn typography_card(state: &StudioState) -> El {
    let theme = &state.theme;
    let palette = theme.palette();
    let mut type_rows = col().w_full().gap(6.0);
    for role in MacTextRole::ALL {
        let reg = MacTypography::style_for(role, TextEmphasis::Regular);
        let emp = MacTypography::style_for(role, TextEmphasis::Emphasized);
        type_rows = type_rows.child(
            row()
                .w_full()
                .px(10.0)
                .py(5.0)
                .gap(12.0)
                .center_y()
                .radius(7.0)
                .fill(palette.fill_quinary)
                .child(
                    text(role.name())
                        .font(reg)
                        .color(palette.label_primary)
                        .w(180.0),
                )
                .child(
                    text(format!("{} Emphasized", role.name()))
                        .font(emp)
                        .color(palette.label_primary)
                        .grow(1.0)
                        .shrink()
                        .truncate(),
                )
                .child(
                    text(format!(
                        "{:.0}/{:.0}pt · w{:.0}/{:.0} · 0123456789",
                        reg.size, reg.line_height, reg.weight, emp.weight
                    ))
                    .font(MacTypography::style(MacTextRole::Caption1, false).tabular_nums())
                    .color(palette.label_secondary),
                ),
        );
    }

    stage_card(
        theme.tr("22 Official Text Styles (11 Roles × Regular / Emphasized)", "22 项官方排版阶梯（11 层级 × 常规 / 强调）"),
        Some(theme.tr(
            "Includes OpenType tabular lining figures ('tnum' 1) for stable numeric alignment.",
            "集成 OpenType 等宽数字（.tabular_nums()），确保数值与计时读数零抖动。",
        )),
        theme,
        type_rows,
    )
}

/// Section 4: 48 `MacIcon` + 21 `PointerKind` Vector Grids.
fn vectors_card(state: &StudioState) -> El {
    let theme = &state.theme;
    let palette = theme.palette();
    let mut icon_grid = row().w_full().gaps(8.0, 8.0).flex_wrap();
    for (idx, (name, ic)) in MacIcon::ALL.iter().enumerate() {
        let sel = state.selected_icon_idx == idx;
        icon_grid = icon_grid.child(
            col()
                .key(format!("found-icon-{idx}"))
                .role("button")
                .label(*name)
                .w(88.0)
                .py(8.0)
                .px(4.0)
                .gap(4.0)
                .items_center()
                .radius(8.0)
                .fill(if sel {
                    theme.accent_color().alpha(0.18)
                } else {
                    palette.fill_quinary
                })
                .border(
                    theme.hairline_dip(),
                    if sel {
                        theme.accent_color()
                    } else {
                        Color::TRANSPARENT
                    },
                )
                .hit()
                .on_press(move |s: &mut StudioState| s.selected_icon_idx = idx)
                .child(icon(ic, 18.0).color(palette.label_primary))
                .child(
                    text(*name)
                        .font(MacTypography::style(MacTextRole::Caption2, false))
                        .color(palette.label_secondary)
                        .truncate(),
                ),
        );
    }

    let mut ptr_grid = row().w_full().gaps(8.0, 8.0).flex_wrap();
    for (idx, ptr) in PointerKind::ALL.iter().enumerate() {
        let sel = state.selected_pointer_idx == idx;
        ptr_grid = ptr_grid.child(
            col()
                .key(format!("found-ptr-{idx}"))
                .role("button")
                .label(ptr.name())
                .w(118.0)
                .py(8.0)
                .px(6.0)
                .gap(4.0)
                .items_center()
                .radius(8.0)
                .fill(if sel {
                    theme.accent_color().alpha(0.18)
                } else {
                    palette.fill_quinary
                })
                .border(
                    theme.hairline_dip(),
                    if sel {
                        theme.accent_color()
                    } else {
                        Color::TRANSPARENT
                    },
                )
                .hit()
                .on_press(move |s: &mut StudioState| s.selected_pointer_idx = idx)
                .child(icon(ptr.icon(), 26.0))
                .child(
                    text(ptr.name())
                        .font(MacTypography::style(MacTextRole::Caption2, false))
                        .color(palette.label_secondary)
                        .truncate(),
                ),
        );
    }

    let sel_icon_name = if state.selected_icon_idx < MacIcon::ALL.len() {
        MacIcon::ALL[state.selected_icon_idx].0
    } else {
        "Apple"
    };
    let sel_ptr_name = if state.selected_pointer_idx < PointerKind::ALL.len() {
        PointerKind::ALL[state.selected_pointer_idx].name()
    } else {
        "Default"
    };

    stage_card(
        theme.tr("48 Pure Vector MacIcons & 21 Official PointerKinds", "48 枚纯矢量 SF 风格图标与 21 种官方 macOS 光标"),
        Some(&format!(
            "{}: {}  |  {}: {}",
            theme.tr("Selected Icon", "当前图标"),
            sel_icon_name,
            theme.tr("Selected Pointer", "当前光标"),
            sel_ptr_name
        )),
        theme,
        col()
            .w_full()
            .gap(12.0)
            .child(icon_grid)
            .child(ptr_grid),
    )
}

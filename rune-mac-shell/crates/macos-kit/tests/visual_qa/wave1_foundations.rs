use macos_kit::icons::{MacIcon, PointerKind};
use macos_kit::materials::{
    apply_bento_card, apply_control_bg, apply_elevation_shadow, apply_liquid_glass, apply_material,
    apply_scroll_edge_hard, shadow_wrapper_default,
};
use macos_kit::theme::{ControlState, MacTheme, SurfaceContext};
use macos_kit::tokens::colors::{ControlBgRole, MacAccent, srgb_rgba};
use macos_kit::tokens::glass::{
    FloatingElevation, GlassTier, MaterialThickness, POPOVER_SHADOW_MARGIN_DIP,
};
use macos_kit::tokens::sizes::{
    FORM_CORNER_RADIUS_DIP, MENU_CORNER_RADIUS_DIP, NOTIFICATION_CORNER_RADIUS_DIP,
    POPOVER_CORNER_RADIUS_DIP,
};
use macos_kit::tokens::typography::{MacTextRole, MacTextStyleExt, MacTypography};
use rune::render::{Gpu, OFFSCREEN_FORMAT, Renderer};
use rune::{Color, Cx, El, col, el, icon, row, spacer, text};

use super::harness::*;

fn vivid_tahoe_backdrop(dark: bool) -> El {
    let (bg_a, bg_b, blob1, blob2, blob3) = if dark {
        (
            srgb_rgba(16, 30, 62, 1.0),
            srgb_rgba(38, 22, 68, 1.0),
            srgb_rgba(24, 152, 255, 0.80),
            srgb_rgba(255, 64, 118, 0.64),
            srgb_rgba(52, 216, 168, 0.56),
        )
    } else {
        (
            srgb_rgba(176, 214, 255, 1.0),
            srgb_rgba(248, 204, 222, 1.0),
            srgb_rgba(0, 136, 255, 0.60),
            srgb_rgba(255, 141, 40, 0.55),
            srgb_rgba(52, 199, 89, 0.45),
        )
    };

    // Vivid diagonal Tahoe gradient covering the main left/upper canvas plus a clean neutral strip
    // along the bottom-right so both translucent glass blur and pure white/dark legibility are clear.
    el().absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .linear_gradient(2.2, [(0.0, bg_a), (1.0, bg_b)])
        .child(
            el().absolute(40.0, 60.0)
                .size(460.0, 460.0)
                .radial_gradient([0.5, 0.5], 0.5, [(0.0, blob1), (1.0, Color::TRANSPARENT)]),
        )
        .child(
            el().absolute(420.0, 120.0)
                .size(480.0, 480.0)
                .radial_gradient([0.5, 0.5], 0.5, [(0.0, blob2), (1.0, Color::TRANSPARENT)]),
        )
        .child(
            el().absolute(780.0, 40.0)
                .size(440.0, 440.0)
                .radial_gradient([0.5, 0.5], 0.5, [(0.0, blob3), (1.0, Color::TRANSPARENT)]),
        )
        .child(
            el().absolute(0.0, 620.0)
                .w_full()
                .h(280.0)
                .fill(if dark {
                    srgb_rgba(22, 24, 30, 1.0)
                } else {
                    srgb_rgba(248, 247, 244, 1.0)
                }),
        )
}

fn foundations_sheet_view(theme: &MacTheme, _: &mut Cx<MacTheme>) -> El {
    let pal = theme.palette();

    let header = row()
        .w_full()
        .items_center()
        .justify_between()
        .child(
            col()
                .gap(2.0)
                .child(
                    text(format!(
                        "macOS 27 (27.0.2) Foundations — {} Mode · 1.5x DPI",
                        if theme.dark { "Dark" } else { "Light" }
                    ))
                    .font(MacTypography::style(MacTextRole::Title1, true))
                    .color(pal.label_primary),
                )
                .child(
                    text("8 GlassTiers · 10 Materials · Bento · _Control BG · 13 Accents · 22 Text Styles · 48 Icons + 21 Pointers")
                        .font(MacTypography::style(MacTextRole::Callout, false))
                        .color(pal.label_secondary),
                ),
        )
        .child(
            apply_liquid_glass(
                row()
                    .h(28.0)
                    .px(12.0)
                    .radius(1000.0)
                    .center()
                    .child(
                        text("InWindowBlur · #![forbid(unsafe_code)]")
                            .font(MacTypography::style(MacTextRole::Subheadline, true))
                            .color(pal.label_primary),
                    ),
                GlassTier::Small,
                theme,
            ),
        );

    // Row 1: All 8 GlassTier presets + Reduce Transparency card (sized to fit cleanly in 1280pt)
    let mut glass_row = row().w_full().gap(8.0).items_start();
    for tier in GlassTier::ALL {
        let spec = tier.spec();
        let (radius, pad_x) = match tier {
            GlassTier::Small
            | GlassTier::SmallTinted
            | GlassTier::SmallInactive
            | GlassTier::MagnifyLens => (18.0, 10.0),
            GlassTier::Menu => (MENU_CORNER_RADIUS_DIP, 10.0),
            GlassTier::Popover => (POPOVER_CORNER_RADIUS_DIP, 10.0),
            GlassTier::Notification => (NOTIFICATION_CORNER_RADIUS_DIP, 10.0),
            GlassTier::MediumLarge => (18.0, 10.0),
        };
        let (title_fg, sub_fg) = if tier == GlassTier::SmallTinted {
            (Color::WHITE, Color::WHITE.alpha(0.84))
        } else {
            (pal.label_primary, pal.label_secondary)
        };
        let card = apply_elevation_shadow(
            apply_liquid_glass(
                col()
                    .w(124.0)
                    .h(84.0)
                    .px(pad_x)
                    .py(12.0)
                    .radius(radius)
                    .justify_between()
                    .child(
                        text(tier.name())
                            .font(MacTypography::style(MacTextRole::Headline, false))
                            .color(title_fg)
                            .truncate(),
                    )
                    .child(
                        text(format!(
                            "frost {:.0} · ref {:.0}/{:.1}",
                            spec.frost_sigma, spec.refraction_radius, spec.refraction_intensity
                        ))
                        .font(MacTypography::style(MacTextRole::Caption1, false))
                        .color(sub_fg)
                        .truncate(),
                    ),
                tier,
                theme,
            ),
            FloatingElevation::Popover,
            theme.dark,
        );
        glass_row = glass_row.child(card);
    }
    let rt_theme = theme.with_reduce_transparency(true);
    let rt_card = apply_elevation_shadow(
        apply_liquid_glass(
            col()
                .w(136.0)
                .h(84.0)
                .px(10.0)
                .py(12.0)
                .radius(POPOVER_CORNER_RADIUS_DIP)
                .justify_between()
                .child(
                    text("Reduce Trans.")
                        .font(MacTypography::style(MacTextRole::Headline, false))
                        .color(rt_theme.palette().label_primary)
                        .truncate(),
                )
                .child(
                    text("alpha >= 0.95 · 0 blur")
                        .font(MacTypography::style(MacTextRole::Caption1, false))
                        .color(rt_theme.palette().label_secondary)
                        .truncate(),
                ),
            GlassTier::Popover,
            &rt_theme,
        ),
        FloatingElevation::Popover,
        theme.dark,
    );
    glass_row = glass_row.child(rt_card);

    // Row 2: 5 Materials + Scroll Edge Hard + Bento Cards
    let mut materials_row = row().w_full().gap(10.0).items_center();
    for thickness in MaterialThickness::ALL {
        let card = apply_material(
            col()
                .w(122.0)
                .h(58.0)
                .padding(10.0)
                .radius(FORM_CORNER_RADIUS_DIP)
                .justify_between()
                .child(
                    text(thickness.name())
                        .font(MacTypography::style(MacTextRole::Callout, true))
                        .color(pal.label_primary),
                )
                .child(
                    text("blur 60pt")
                        .font(MacTypography::single_line(MacTextRole::Caption1, false))
                        .color(if theme.dark {
                            Color::WHITE.alpha(0.74)
                        } else {
                            pal.label_secondary
                        }),
                ),
            thickness,
            theme,
        );
        materials_row = materials_row.child(card);
    }
    let scroll_hard = apply_scroll_edge_hard(
        col()
            .w(148.0)
            .h(58.0)
            .padding(10.0)
            .justify_between()
            .child(
                text("Scroll Edge Hard")
                    .font(MacTypography::style(MacTextRole::Callout, true))
                    .color(pal.label_primary),
            )
            .child(
                text("blur 6pt + 1px edge")
                    .font(MacTypography::style(MacTextRole::Caption1, false))
                    .color(pal.label_secondary),
            ),
        true,
        theme,
    );
    let bento_container = apply_liquid_glass(
        row()
            .gap(8.0)
            .padding(10.0)
            .radius(POPOVER_CORNER_RADIUS_DIP)
            .child(
                apply_bento_card(
                    col()
                        .w(148.0)
                        .h(46.0)
                        .px(10.0)
                        .py(6.0)
                        .radius(11.0)
                        .justify_between()
                        .child(
                            text("Bento Rest")
                                .font(MacTypography::style(MacTextRole::Callout, true))
                                .color(pal.label_primary),
                        )
                        .child(
                            text("No double blur")
                                .font(MacTypography::style(MacTextRole::Caption1, false))
                                .color(pal.label_secondary),
                        ),
                    false,
                    theme,
                ),
            )
            .child(
                apply_bento_card(
                    col()
                        .w(148.0)
                        .h(46.0)
                        .px(10.0)
                        .py(6.0)
                        .radius(11.0)
                        .justify_between()
                        .child(
                            text("Bento Active")
                                .font(MacTypography::style(MacTextRole::Callout, true))
                                .color(pal.label_primary),
                        )
                        .child(
                            text("Top-lit rim")
                                .font(MacTypography::style(MacTextRole::Caption1, false))
                                .color(pal.label_secondary),
                        ),
                    true,
                    theme,
                ),
            ),
        GlassTier::Popover,
        theme,
    );
    materials_row = materials_row.child(scroll_hard).child(bento_container);

    // Row 3: _Control BG 7 Roles + 12 Accents (Standard / Vibrant / IC)
    let roles = [
        ("Bordered", ControlBgRole::Bordered, false),
        ("Prominent", ControlBgRole::Prominent, true),
        ("Destructive", ControlBgRole::Destructive, false),
        ("Prom. Dest.", ControlBgRole::ProminentDestructive, true),
        ("Tinted", ControlBgRole::Tinted, false),
        ("Toggle On", ControlBgRole::Toggle, true),
        ("Controls On", ControlBgRole::Controls, true),
    ];
    let mut ctrl_row = row().gap(8.0).items_center();
    for (name, role, on) in roles {
        let spec = theme.control_bg(role, ControlState::Rest, on, true);
        let btn = apply_control_bg(
            el().h(26.0)
                .px(12.0)
                .radius(6.0)
                .center()
                .child(
                    text(name)
                        .font(MacTypography::control_label(
                            macos_kit::tokens::sizes::ControlSize::Medium,
                            true,
                        ))
                        .color(spec.fg),
                ),
            role,
            ControlState::Rest,
            on,
            true,
            theme,
        );
        ctrl_row = ctrl_row.child(btn);
    }

    let mut accent_row = row().gap(8.0).items_center();
    for accent in MacAccent::ALL {
        let swatch = col()
            .items_center()
            .gap(3.0)
            .child(
                row()
                    .gap(2.0)
                    .child(
                        el().size(14.0, 14.0)
                            .radius(4.0)
                            .fill(accent.color(theme.dark, false)),
                    )
                    .child(
                        el().size(14.0, 14.0)
                            .radius(4.0)
                            .fill(accent.color(theme.dark, true))
                            .border(theme.hairline_dip(), pal.label_tertiary),
                    ),
            )
            .child(
                text(accent.label_en())
                    .font(MacTypography::style(MacTextRole::Caption2, false))
                    .color(pal.label_secondary),
            );
        accent_row = accent_row.child(swatch);
    }

    let controls_and_accents = col()
        .gap(10.0)
        .child(section_label("_Control BG Roles & 13 System Accents (Std + IC)", theme))
        .child(ctrl_row)
        .child(accent_row);

    // Row 4 (over pure off-white / dark ground at bottom): Typography Ladder + Icons + 21 Pointers
    let mut type_col = col().w(390.0).gap(4.0);
    for role in [
        MacTextRole::LargeTitle,
        MacTextRole::Title1,
        MacTextRole::Title2,
        MacTextRole::Title3,
        MacTextRole::Headline,
        MacTextRole::Body,
        MacTextRole::Callout,
        MacTextRole::Subheadline,
        MacTextRole::Footnote,
    ] {
        type_col = type_col.child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(
                    text(role.name())
                        .font(MacTypography::style(role, false))
                        .color(pal.label_primary),
                )
                .child(
                    text("12:34 · 98%")
                        .font(MacTypography::style(role, true).tabular_nums())
                        .color(pal.label_secondary),
                ),
        );
    }

    let mut icon_grid = row().w(380.0).gaps(8.0, 8.0).flex_wrap();
    for (_, ic) in MacIcon::ALL {
        icon_grid = icon_grid.child(
            el().size(24.0, 24.0)
                .radius(6.0)
                .fill(pal.fill_tertiary)
                .center()
                .child(icon(ic, 15.0).color(pal.label_primary)),
        );
    }

    let mut ptr_grid = row().w(380.0).gaps(8.0, 8.0).flex_wrap();
    for ptr in PointerKind::ALL {
        ptr_grid = ptr_grid.child(
            el().size(32.0, 32.0)
                .radius(7.0)
                .fill(pal.fill_secondary)
                .center()
                .child(icon(ptr.icon(), 24.0)),
        );
    }

    let bottom_band = row()
        .w_full()
        .gap(20.0)
        .items_start()
        .child(
            col()
                .gap(6.0)
                .child(section_label("Typography Ladder (Regular + Emphasized .tabular_nums())", theme))
                .child(type_col),
        )
        .child(
            col()
                .gap(8.0)
                .child(section_label("48 Pure Vector SF-Style MacIcons", theme))
                .child(icon_grid),
        )
        .child(
            col()
                .gap(8.0)
                .child(section_label("21 Pure Vector macOS 27 Pointers", theme))
                .child(ptr_grid),
        );

    el().w_full()
        .h_full()
        .child(vivid_tahoe_backdrop(theme.dark))
        .child(
            col()
                .w_full()
                .h_full()
                .padding(24.0)
                .gap(16.0)
                .child(header)
                .child(
                    col()
                        .gap(8.0)
                        .child(section_label("8 Lossless Liquid Glass Tiers + Reduce Transparency", theme))
                        .child(glass_row),
                )
                .child(
                    col()
                        .gap(8.0)
                        .child(section_label("10 Materials + Scroll Edge Hard + Bento No-Double-Blur", theme))
                        .child(materials_row),
                )
                .child(controls_and_accents)
                .child(spacer())
                .child(bottom_band),
        )
}

fn split_shadow_showcase_view(dark_only: &bool, _: &mut Cx<bool>) -> El {
    let _ = dark_only;
    let margin = POPOVER_SHADOW_MARGIN_DIP;
    let make_card = |title: &str, subtitle: &str, dark: bool, reduce_trans: bool, elev: FloatingElevation| {
        let th = MacTheme::light()
            .with_dark(dark)
            .with_reduce_transparency(reduce_trans)
            .with_dpi_scale(1.5)
            .with_context(SurfaceContext::OverGlass);
        let pal = th.palette();
        let inner = col()
            .size(210.0, 120.0)
            .padding(18.0)
            .radius(POPOVER_CORNER_RADIUS_DIP)
            .justify_between()
            .child(
                text(title)
                    .font(MacTypography::style(MacTextRole::Headline, false))
                    .color(pal.label_primary),
            )
            .child(
                text(subtitle)
                    .font(MacTypography::style(MacTextRole::Subheadline, false))
                    .color(pal.label_secondary),
            );
        let glass = apply_liquid_glass(inner, GlassTier::Popover, &th);
        let shadowed = apply_elevation_shadow(glass, elev, dark);
        shadow_wrapper_default(shadowed)
    };

    let _ = margin;
    el().w_full()
        .h_full()
        .child(
            col()
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .child(el().w_full().h(200.0).fill(srgb_rgba(248, 247, 244, 1.0)))
                .child(el().w_full().grow(1.0).fill(srgb_rgba(20, 24, 34, 1.0))),
        )
        .child(
            row()
                .w_full()
                .h_full()
                .center()
                .gap(8.0)
                .child(make_card(
                    "Popover Dark",
                    "Dual-hairline + soft shadow",
                    true,
                    false,
                    FloatingElevation::Popover,
                ))
                .child(make_card(
                    "Popover Light",
                    "0.72x light shadow scale",
                    false,
                    false,
                    FloatingElevation::Popover,
                ))
                .child(make_card(
                    "Panel ReduceTrans",
                    "Opaque matte + crisp ring",
                    false,
                    true,
                    FloatingElevation::Panel,
                )),
        )
}

#[test]
fn headless_gpu_wave1_foundations_visual_qa() {
    let Some(gpu) = Gpu::test_headless() else {
        eprintln!("macos-kit visual_qa: skipping Headless GPU check (no adapter)");
        return;
    };
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let scale = 1.5_f32;
    let margin = POPOVER_SHADOW_MARGIN_DIP;
    let card_w = 220.0_f32;
    let card_h = 140.0_f32;
    let win_w = card_w + margin * 2.0;
    let win_h = card_h + margin * 2.0;

    fn offscreen_shadow_card(theme: &MacTheme, _: &mut Cx<MacTheme>) -> El {
        let pal = theme.palette();
        let card = apply_liquid_glass(
            col()
                .size(220.0, 140.0)
                .padding(20.0)
                .radius(POPOVER_CORNER_RADIUS_DIP)
                .justify_between()
                .child(
                    text("Shadow Probe")
                        .font(MacTypography::style(MacTextRole::Headline, false))
                        .color(pal.label_primary),
                )
                .child(
                    text("36 DIP margin · Alpha == 0")
                        .font(MacTypography::style(MacTextRole::Footnote, false))
                        .color(pal.label_secondary),
                ),
            GlassTier::Popover,
            theme,
        );
        let shadowed = apply_elevation_shadow(card, FloatingElevation::Popover, theme.dark);
        el().w_full().h_full().child(shadow_wrapper_default(shadowed))
    }

    // 1. Quantitative perimeter Alpha==0 & shadow decay probes for Dark, Light, and Reduce Transparency.
    for (tag, theme) in [
        ("DarkPopover", MacTheme::dark().with_dpi_scale(scale)),
        ("LightPopover", MacTheme::light().with_dpi_scale(scale)),
        (
            "ReduceTransPopover",
            MacTheme::dark()
                .with_reduce_transparency(true)
                .with_dpi_scale(scale),
        ),
    ] {
        let frame = render_offscreen(
            &gpu,
            &mut renderer,
            theme,
            offscreen_shadow_card,
            (win_w, win_h),
            (scale, theme.dark, true),
        );
        assert_soft_shadow_decay(&frame, scale, margin, (card_w, card_h), tag);
    }

    // 2. Render Split Backdrop Shadow & Bezel Showcase at 1.5x DPI.
    let split = render_offscreen(
        &gpu,
        &mut renderer,
        false,
        split_shadow_showcase_view,
        (960.0, 400.0),
        (scale, false, false),
    );
    save_png("kit_foundations_shadow_split_150.png", split.pw, split.ph, &split.px);

    // 3. Render Dark & Light Foundations Showcase Sheets at 1.5x DPI.
    for (dark, filename) in [
        (true, "kit_foundations_materials_dark_150.png"),
        (false, "kit_foundations_materials_light_150.png"),
    ] {
        let theme = MacTheme::light().with_dark(dark).with_dpi_scale(scale);
        let frame = render_offscreen(
            &gpu,
            &mut renderer,
            theme,
            foundations_sheet_view,
            (1280.0, 900.0),
            (scale, dark, false),
        );
        save_png(filename, frame.pw, frame.ph, &frame.px);
    }
}

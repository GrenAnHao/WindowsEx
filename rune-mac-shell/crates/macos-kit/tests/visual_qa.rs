//! Layer 2 Headless GPU Visual & Quantitative Pixel-Probe Verification for `macos-kit`.
//!
//! Wave 1 (Foundations):
//! - Quantitative shadow-margin decay & `Alpha == 0` outer 1px perimeter assertions at `1.5x` DPI.
//! - Renders inspectable `1.5x` DPI PNG sheets across dark, light, off-white (`#F8F7F4`), and
//!   split backdrops covering all 6 `GlassTier` presets, 10 `MaterialThickness` tiers, Bento cards,
//!   `_Control BG` 7 roles, 12 `MacAccent`s (standard + IC), 22 typography styles, 45 `MacIcon`s,
//!   and 21 `PointerKind` vectors.

use std::fs::File;
use std::io::BufWriter;
use std::path::PathBuf;

use macos_kit::chrome::{
    MacSidebar, MacSidebarItem, MacSidebarSection, MacToolbar, MacToolbarGroup, MacTrafficLights,
    MacUtilityPanel, MacUtilityPanelTab, MacUtilityPanelTabBar, MacWindowChrome,
    SidebarPresentationMode, SidebarRowDensity, TrafficLightSize, WindowChromeConfig,
    mac_toolbar_glass_button,
};
use macos_kit::containers::{
    MacFormRow, MacGroupBox, MacGroupedForm, MacList, MacListItem, MacOutlineNode,
    MacOutlineView, MacScrollArea, MacScrollState, MacScrollbar, MacTable, MacTableCell,
    MacTableColumn, MacTableRow, SortDirection,
};
use macos_kit::controls::{
    ArrowDirection, BadgeStyle, ButtonRole, CheckState, ColorWellStyle, DividerStyle, KeycapStyle,
    MacArrowButton, MacBadge, MacButton, MacCheckbox, MacColorWell, MacComboBox, MacDial,
    MacDisclosureButton, MacDisclosureGroup, MacDivider, MacIconButton, MacImageWell, MacKeycap,
    MacPopUpButton, MacProgressBar, MacProgressRing, MacPullDownButton, MacRadioGroup,
    MacSearchField, MacSecureField, MacSegmentedControl, MacSlider, MacSpinner, MacStepper,
    MacSwitch, MacTag, MacTextField, MacToggleButton, ProgressBarSize, ProgressRingSize,
    SearchFieldStyle, SegmentedMode, SliderMode, StepperLayout, TagStyle,
};
use macos_kit::icons::{MacIcon, PointerKind};
use macos_kit::materials::{
    apply_bento_card, apply_control_bg, apply_elevation_shadow, apply_liquid_glass, apply_material,
    apply_scroll_edge_hard, shadow_wrapper_default,
};
use macos_kit::overlays::{
    AlertAction, AlertLayout, DockPreviewState, MacAlert, MacDockPreview, MacMenu,
    MacMenuBarPreview, MacMenuItem, MacMiniHud, MacNotificationAction, MacNotificationBanner,
    MacPopover, MacSaveDialog, MacSheet, MacTooltip, MenuBarHeightMode, MenuBarPolarity,
    NotificationPresentation, PopoverEdge, SaveDialogSize,
};
use macos_kit::theme::{ControlState, MacTheme, SurfaceContext};
use macos_kit::tokens::colors::{ControlBgRole, MacAccent, srgb_rgba};
use macos_kit::tokens::glass::{
    FloatingElevation, GlassTier, MaterialThickness, POPOVER_SHADOW_MARGIN_DIP, ScrollEdgeStyle,
};
use macos_kit::tokens::sizes::{
    ControlSize, FORM_CORNER_RADIUS_DIP, MENU_CORNER_RADIUS_DIP, NOTIFICATION_CORNER_RADIUS_DIP,
    POPOVER_CORNER_RADIUS_DIP,
};
use macos_kit::tokens::typography::{
    MACOS_KIT_FONT_MONO, MACOS_KIT_FONT_SANS, MacTextRole, MacTextStyleExt, MacTypography,
};
use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};
use rune::{Align, Color, Cx, El, Env, Orientation, Runtime, TextEdit, col, el, icon, row, spacer, text};

const DEFAULT_QA_DIR: &str =
    r"C:\Users\41688\.gemini\antigravity\brain\52fe8371-432e-489b-907b-26e483d3bc57";

fn qa_output_dir() -> PathBuf {
    std::env::var("MACOS_KIT_QA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(DEFAULT_QA_DIR))
}

fn save_png(name: &str, width: u32, height: u32, rgba: &[u8]) -> PathBuf {
    let dir = qa_output_dir();
    std::fs::create_dir_all(&dir).expect("create visual_qa output dir");
    let path = dir.join(name);
    let file = File::create(&path).expect("create visual_qa png");
    let writer = BufWriter::new(file);
    let mut encoder = png::Encoder::new(writer, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut png_writer = encoder.write_header().expect("write png header");
    png_writer.write_image_data(rgba).expect("write png data");
    path
}

fn assert_perimeter_transparent(px: &[u8], w: u32, h: u32, label: &str) {
    let w = w as usize;
    let h = h as usize;
    for x in 0..w {
        let top_a = px[x * 4 + 3];
        let bot_a = px[((h - 1) * w + x) * 4 + 3];
        assert_eq!(top_a, 0, "{label}: top border x={x} has alpha={top_a}");
        assert_eq!(bot_a, 0, "{label}: bottom border x={x} has alpha={bot_a}");
    }
    for y in 0..h {
        let left_a = px[(y * w) * 4 + 3];
        let right_a = px[(y * w + (w - 1)) * 4 + 3];
        assert_eq!(left_a, 0, "{label}: left border y={y} has alpha={left_a}");
        assert_eq!(
            right_a, 0,
            "{label}: right border y={y} has alpha={right_a}"
        );
    }
}

struct RenderedFrame {
    pw: u32,
    ph: u32,
    px: Vec<u8>,
}

fn assert_soft_shadow_decay(
    frame: &RenderedFrame,
    scale: f32,
    margin: f32,
    card_size: (f32, f32),
    label: &str,
) {
    let RenderedFrame { pw, ph, px } = frame;
    let (pw, ph) = (*pw, *ph);
    let (card_w, card_h) = card_size;
    assert_perimeter_transparent(px, pw, ph, label);

    let sample_a = |x_dip: f32, y_dip: f32| -> u8 {
        let x = (x_dip * scale).round().clamp(0.0, (pw - 1) as f32) as usize;
        let y = (y_dip * scale).round().clamp(0.0, (ph - 1) as f32) as usize;
        px[(y * pw as usize + x) * 4 + 3]
    };

    let mid_x = margin + card_w * 0.5;
    let mid_y = margin + card_h * 0.5;

    let l2 = sample_a(margin - 2.0, mid_y);
    let l10 = sample_a(margin - 10.0, mid_y);
    let l22 = sample_a(margin - 22.0, mid_y);
    assert!(
        l2 > l10 && l10 > l22 && l22 <= 10,
        "{label}: left shadow decay failed: d2={l2}, d10={l10}, d22={l22}"
    );

    let rx = margin + card_w;
    let r2 = sample_a(rx + 2.0, mid_y);
    let r10 = sample_a(rx + 10.0, mid_y);
    let r22 = sample_a(rx + 22.0, mid_y);
    assert!(
        r2 > r10 && r10 > r22 && r22 <= 10,
        "{label}: right shadow decay failed: d2={r2}, d10={r10}, d22={r22}"
    );

    let t6 = sample_a(mid_x, margin - 6.0);
    let t8 = sample_a(mid_x, margin - 8.0);
    let t18 = sample_a(mid_x, margin - 18.0);
    assert!(
        t8 <= 16 && t18 <= 4,
        "{label}: top shadow smear too heavy: d8={t8}, d18={t18}"
    );

    let by = margin + card_h;
    let b2 = sample_a(mid_x, by + 2.0);
    let b6 = sample_a(mid_x, by + 6.0);
    let b12 = sample_a(mid_x, by + 12.0);
    let b24 = sample_a(mid_x, by + 24.0);
    assert!(
        b2 > b12 && b12 > b24 && b6 > t6,
        "{label}: bottom shadow weight/decay failed: b2={b2}, b6={b6}, b12={b12}, b24={b24}, t6={t6}"
    );
}

fn render_offscreen<S: 'static>(
    gpu: &Gpu,
    renderer: &mut Renderer,
    state: S,
    view: fn(&S, &mut Cx<S>) -> El,
    size_dip: (f32, f32),
    opts: (f32, bool, bool),
) -> RenderedFrame {
    let (w_dip, h_dip) = size_dip;
    let (scale, dark, transparent) = opts;
    let mut rt = Runtime::new(state, view, (w_dip, h_dip), Env::new(dark, scale));
    rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
    rt.set_transparent(transparent);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    let pw = (w_dip * scale).round() as u32;
    let ph = (h_dip * scale).round() as u32;
    let target = Offscreen::new(&gpu.device, pw, ph);
    macos_optical::render_runtime_to_offscreen(
        renderer,
        &gpu.device,
        &gpu.queue,
        &target,
        &mut rt,
    );
    let px = target.read(&gpu.device);
    RenderedFrame { pw, ph, px }
}

fn section_label(label: &str, theme: &MacTheme) -> El {
    let pal = theme.palette();
    text(label)
        .font(MacTypography::style(MacTextRole::Headline, false))
        .color(pal.label_primary)
}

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

fn qa_card(title: &str, theme: &MacTheme, body: El) -> El {
    let pal = theme.palette();
    let card_bg = if theme.dark {
        srgb_rgba(32, 35, 43, 0.96)
    } else {
        srgb_rgba(255, 255, 255, 0.98)
    };
    let card_border = if theme.dark {
        Color::WHITE.alpha(0.11)
    } else {
        Color::BLACK.alpha(0.08)
    };
    col()
        .w_full()
        .padding(14.0)
        .gap(10.0)
        .radius(14.0)
        .continuous_corners()
        .fill(card_bg)
        .border(theme.hairline_dip(), card_border)
        .child(
            text(title)
                .font(MacTypography::style(MacTextRole::Headline, false))
                .color(pal.label_primary),
        )
        .child(body)
}

#[derive(Clone)]
struct ControlsShowcaseState {
    theme: MacTheme,
    text_filled: TextEdit,
    text_invalid: TextEdit,
    secret: TextEdit,
    search_dialog: TextEdit,
    search_toolbar: TextEdit,
    combo_closed: TextEdit,
    combo_open: TextEdit,
}

impl ControlsShowcaseState {
    fn new(theme: MacTheme) -> Self {
        Self {
            theme,
            text_filled: TextEdit::new("Alice Appleseed"),
            text_invalid: TextEdit::new("Invalid path /?"),
            secret: TextEdit::new("hunter2-macos"),
            search_dialog: TextEdit::new("Liquid Glass"),
            search_toolbar: TextEdit::new("Spotlight"),
            combo_closed: TextEdit::new("Swift 6.2"),
            combo_open: TextEdit::new("Apple"),
        }
    }
}

fn controls_matrix_view(state: &ControlsShowcaseState, _: &mut Cx<ControlsShowcaseState>) -> El {
    let theme = &state.theme;
    let over_glass = theme.over_glass();
    let pal = theme.palette();
    let mut overlay_layer = Vec::new();

    let bg_fill = if theme.dark {
        srgb_rgba(24, 26, 32, 1.0)
    } else {
        // Explicit warm-white `#F8F7F4` surface check per AGENTS.md visual gate.
        srgb_rgba(248, 247, 244, 1.0)
    };

    // Column 1: Buttons & Toggles.
    let buttons_card = qa_card(
        "Buttons (7 Roles · 5 Sizes · Toggle · Icon · Arrow)",
        theme,
        col()
            .w_full()
            .gap(8.0)
            .child(
                row()
                    .w_full()
                    .gap(6.0)
                    .center_y()
                    .child(MacButton::new("Default").role(ButtonRole::Default).build(theme))
                    .child(MacButton::new("Prominent").role(ButtonRole::Prominent).build(theme))
                    .child(MacButton::new("Tinted").role(ButtonRole::Tinted).build(theme))
                    .child(MacButton::new("Destructive").role(ButtonRole::Destructive).build(theme)),
            )
            .child(
                row()
                    .w_full()
                    .gap(6.0)
                    .center_y()
                    .child(
                        MacButton::new("Danger CTA")
                            .role(ButtonRole::ProminentDestructive)
                            .build(theme),
                    )
                    .child(MacButton::new("Borderless").role(ButtonRole::Borderless).build(theme))
                    .child(MacButton::new("Disabled").disabled(true).build(theme)),
            )
            .child(
                row()
                    .w_full()
                    .gap(6.0)
                    .center_y()
                    .child(
                        MacButton::new("Mini")
                            .role(ButtonRole::Prominent)
                            .size(ControlSize::Mini)
                            .build(theme),
                    )
                    .child(
                        MacButton::new("Small")
                            .role(ButtonRole::Prominent)
                            .size(ControlSize::Small)
                            .build(theme),
                    )
                    .child(
                        MacButton::new("Medium")
                            .role(ButtonRole::Prominent)
                            .size(ControlSize::Medium)
                            .build(theme),
                    )
                    .child(
                        MacButton::new("Large")
                            .role(ButtonRole::Prominent)
                            .size(ControlSize::Large)
                            .build(theme),
                    )
                    .child(
                        MacButton::new("XL Pill")
                            .role(ButtonRole::Prominent)
                            .size(ControlSize::ExtraLarge)
                            .icon(&MacIcon::SPARKLES)
                            .build(theme),
                    ),
            )
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(MacToggleButton::new("Pin Off", false).build(theme))
                    .child(MacToggleButton::new("Pinned", true).icon(&MacIcon::STAR).build(theme))
                    .child(MacIconButton::new(&MacIcon::PLUS).label("Add").build(theme))
                    .child(
                        MacIconButton::new(&MacIcon::HEART)
                            .circular(true)
                            .on(true)
                            .label("Fav")
                            .build(theme),
                    )
                    .child(MacArrowButton::new(ArrowDirection::Left).build(theme))
                    .child(MacArrowButton::new(ArrowDirection::Up).build(theme))
                    .child(MacArrowButton::new(ArrowDirection::Down).build(theme))
                    .child(MacArrowButton::new(ArrowDirection::Right).build(theme)),
            ),
    );

    let toggles_card = qa_card(
        "Switch (Off/On/MagnifyLens) · Checkbox · RadioGroup",
        theme,
        col()
            .w_full()
            .gap(10.0)
            .child(
                row()
                    .w_full()
                    .gap(12.0)
                    .center_y()
                    .child(MacSwitch::new(false).size(ControlSize::Mini).label("Mini").build(theme))
                    .child(MacSwitch::new(true).size(ControlSize::Small).label("Small").build(theme))
                    .child(MacSwitch::new(true).label("On").build(theme))
                    .child(MacSwitch::new(false).label("Off").build(theme)),
            )
            .child(
                row()
                    .w_full()
                    .gap(14.0)
                    .center_y()
                    .child(
                        MacSwitch::new(true)
                            .size(ControlSize::Large)
                            .lens_active(true)
                            .state(ControlState::Pressed)
                            .label("Lens (Active)")
                            .build(theme),
                    )
                    .child(
                        MacSwitch::new(false)
                            .label("Disabled")
                            .disabled(true)
                            .build(theme),
                    ),
            )
            .child(
                row()
                    .w_full()
                    .wrap()
                    .gap(12.0)
                    .center_y()
                    .child(MacCheckbox::new(CheckState::Unchecked).label("Unchecked").build(theme))
                    .child(MacCheckbox::new(CheckState::Checked).label("Checked").build(theme))
                    .child(MacCheckbox::new(CheckState::Mixed).label("Mixed").build(theme))
                    .child(
                        MacCheckbox::new(CheckState::Checked)
                            .label("Disabled")
                            .disabled(true)
                            .build(theme),
                    ),
            )
            .child(
                MacRadioGroup::new(&["Automatic", "Light", "Dark"], Some(2))
                    .label("Appearance")
                    .orientation(Orientation::Horizontal)
                    .build(theme),
            ),
    );

    // Column 2: Sliders, Dials, Segmented, Popups, Steppers.
    let sliders_card = qa_card(
        "Sliders (Continuous · Ticked · CenterBiased · MagnifyLens) & Dial",
        theme,
        row()
            .gap(16.0)
            .center_y()
            .child(
                col()
                    .grow(1.0)
                    .gap(8.0)
                    .child(
                        MacSlider::new("sl-cont", 64.0)
                            .range(0.0..=100.0)
                            .width(240.0)
                            .label("Brightness")
                            .build(theme),
                    )
                    .child(
                        MacSlider::new("sl-tick", 50.0)
                            .range(0.0..=100.0)
                            .mode(SliderMode::Ticked { count: 7 })
                            .width(240.0)
                            .label("Speed (7 ticks)")
                            .build(theme),
                    )
                    .child(
                        MacSlider::new("sl-center", -0.35)
                            .range(-1.0..=1.0)
                            .mode(SliderMode::CenterBiased)
                            .width(240.0)
                            .label("Balance")
                            .build(theme),
                    )
                    .child(
                        MacSlider::new("sl-drag", 72.0)
                            .range(0.0..=100.0)
                            .width(240.0)
                            .dragging(true)
                            .label("Active Drag MagnifyLens")
                            .build(theme),
                    ),
            )
            .child(
                col()
                    .gap(10.0)
                    .items_center()
                    .child(
                        MacDial::new("dial-c", 225.0)
                            .range(0.0..=360.0)
                            .tick_count(12)
                            .show_value(true)
                            .label("Rotation")
                            .build(theme),
                    ),
            ),
    );

    let seg_popup_card = qa_card(
        "Segmented · PopUp · PullDown · Stepper",
        theme,
        col()
            .gap(10.0)
            .child(
                row()
                    .gap(10.0)
                    .center_y()
                    .child(
                        MacSegmentedControl::new(&["List", "Grid", "Column"], Some(1))
                            .icon(0, &MacIcon::SLIDERS_HORIZONTAL)
                            .icon(1, &MacIcon::SPARKLES)
                            .width(240.0)
                            .build(theme),
                    )
                    .child(
                        MacSegmentedControl::new(&["Back", "Next"], None)
                            .mode(SegmentedMode::Action)
                            .size(ControlSize::Small)
                            .build(theme),
                    ),
            )
            .child(
                row()
                    .gap(10.0)
                    .center_y()
                    .child(MacPopUpButton::new("pu-fmt", &["PNG", "HEIC", "TIFF"], Some(0)).build(theme))
                    .child(MacPopUpButton::chevron_only("pu-chev", &["1x", "1.5x", "2x"], Some(1)).build(theme))
                    .child(
                        MacPullDownButton::new("pd-act", "Actions", &["Duplicate", "Share", "Delete"])
                            .icon(&MacIcon::GEAR)
                            .build(theme),
                    ),
            )
            .child(
                row()
                    .gap(12.0)
                    .center_y()
                    .child(MacStepper::new(4.0).layout(StepperLayout::NoField).build(theme))
                    .child(MacStepper::new(42.0).layout(StepperLayout::InsideField).build(theme))
                    .child(MacStepper::new(12.5).decimals(1).layout(StepperLayout::OutsideField).build(theme)),
            ),
    );

    // Column 3: Fields, Progress, Disclosure, Wells, Badges, and vivid OverGlass card.
    let combo_open = MacComboBox::new("cb-open", &state.combo_open, &["Apple", "Apricot", "Avocado"])
        .open(true)
        .width(Some(188.0))
        .build_with_layer(theme, &mut overlay_layer);

    let fields_card = qa_card(
        "Fields (Strict ContentArea · Text · Secure · Search · Combo)",
        theme,
        col()
            .gap(8.0)
            .child(
                row()
                    .gap(8.0)
                    .child(
                        MacTextField::new(&state.text_filled)
                            .width(Some(205.0))
                            .leading_icon(&MacIcon::DOC)
                            .clear_button(true)
                            .build(theme),
                    )
                    .child(
                        MacTextField::new(&state.text_invalid)
                            .width(Some(195.0))
                            .invalid(true)
                            .build(theme),
                    ),
            )
            .child(
                row()
                    .gap(8.0)
                    .child(
                        MacSecureField::new(&state.secret)
                            .width(Some(195.0))
                            .revealed(false)
                            .build(theme),
                    )
                    .child(
                        MacSearchField::new(&state.search_dialog)
                            .field_style(SearchFieldStyle::DialogRoundedRect)
                            .width(Some(205.0))
                            .always_show_clear(true)
                            .build(theme),
                    ),
            )
            .child(
                row()
                    .gap(8.0)
                    .child(
                        MacComboBox::new("cb-closed", &state.combo_closed, &["Swift 6.2", "Rust 1.85"])
                            .width(Some(205.0))
                            .build(theme),
                    )
                    .child(combo_open),
            )
            .child(spacer().h(94.0)),
    );

    let progress_well_card = qa_card(
        "Progress · Disclosure · Wells · Badges · Keycaps",
        theme,
        col()
            .gap(10.0)
            .child(
                row()
                    .gap(12.0)
                    .center_y()
                    .child(
                        MacProgressBar::new(Some(0.68))
                            .bar_size(ProgressBarSize::Medium)
                            .width(Some(140.0))
                            .show_percentage(true)
                            .build(theme),
                    )
                    .child(
                        MacProgressBar::new(None)
                            .bar_size(ProgressBarSize::Small)
                            .width(Some(96.0))
                            .build(theme),
                    )
                    .child(
                        MacProgressRing::new(Some(0.75))
                            .ring_size(ProgressRingSize::Small)
                            .build(theme),
                    )
                    .child(
                        MacProgressRing::new(Some(0.75))
                            .ring_size(ProgressRingSize::Large)
                            .build(theme),
                    )
                    .child(MacSpinner::new().build(theme)),
            )
            .child(MacDivider::horizontal().divider_style(DividerStyle::Hairline).build(theme))
            .child(
                row()
                    .w_full()
                    .gap(12.0)
                    .items_start()
                    .child(MacDisclosureButton::new(false).label("Closed").build(theme))
                    .child(
                        col().w(170.0).child(
                            MacDisclosureGroup::new("Details", true)
                                .child(MacBadge::new("3 items").badge_style(BadgeStyle::Subtle).build(theme))
                                .build(theme),
                        ),
                    ),
            )
            .child(
                row()
                    .w_full()
                    .gap(12.0)
                    .center_y()
                    .child(
                        MacColorWell::new("cw-min", MacAccent::Blue.color(theme.dark, theme.high_contrast))
                            .well_style(ColorWellStyle::Minimal)
                            .build(theme),
                    )
                    .child(
                        MacColorWell::new("cw-exp", MacAccent::Pink.color(theme.dark, theme.high_contrast))
                            .well_style(ColorWellStyle::Expanded)
                            .build(theme),
                    )
                    .child(MacImageWell::new().icon(&MacIcon::SPARKLES).build(theme))
                    .child(MacImageWell::new().icon(&MacIcon::FOLDER).drop_targeted(true).build(theme)),
            )
            .child(
                row()
                    .wrap()
                    .gap(6.0)
                    .center_y()
                    .child(MacBadge::new("Neutral").badge_style(BadgeStyle::Neutral).build(theme))
                    .child(MacBadge::new("Accent").badge_style(BadgeStyle::Accent).build(theme))
                    .child(MacBadge::new("Success").badge_style(BadgeStyle::Success).build(theme))
                    .child(MacBadge::new("Warning").badge_style(BadgeStyle::Warning).build(theme))
                    .child(MacBadge::new("Destructive").badge_style(BadgeStyle::Destructive).build(theme))
                    .child(
                        MacTag::new("Glass")
                            .tag_style(TagStyle::Tinted(MacAccent::Cyan))
                            .dot(MacAccent::Cyan.color(theme.dark, theme.high_contrast))
                            .removable(true)
                            .build(theme),
                    )
                    .child(MacKeycap::new(&["⌘", "⇧", "K"]).keycap_style(KeycapStyle::Surface).build(theme)),
            ),
    );

    let overglass_panel = el()
        .w_full()
        .padding(14.0)
        .radius(14.0)
        .continuous_corners()
        .clip_rounded(14.0)
        .linear_gradient(
            1.6,
            if theme.dark {
                [
                    (0.0, srgb_rgba(14, 48, 92, 1.0)),
                    (0.55, srgb_rgba(78, 28, 96, 1.0)),
                    (1.0, srgb_rgba(16, 68, 74, 1.0)),
                ]
            } else {
                [
                    (0.0, srgb_rgba(102, 184, 255, 1.0)),
                    (0.55, srgb_rgba(248, 152, 206, 1.0)),
                    (1.0, srgb_rgba(128, 228, 192, 1.0)),
                ]
            },
        )
        .child(
            col()
                .gap(8.0)
                .child(
                    text("Over-Glass Surface Context & Glass Controls")
                        .font(MacTypography::style(MacTextRole::Headline, false))
                        .color(Color::WHITE),
                )
                .child(
                    row()
                        .wrap()
                        .gap(8.0)
                        .center_y()
                        .child(MacButton::new("Glass Action").role(ButtonRole::Glass).build(&over_glass))
                        .child(
                            MacIconButton::new(&MacIcon::BELL)
                                .role(ButtonRole::Glass)
                                .circular(true)
                                .label("Notify")
                                .build(&over_glass),
                        )
                        .child(
                            MacSearchField::new(&state.search_toolbar)
                                .field_style(SearchFieldStyle::ToolbarPill)
                                .width(Some(150.0))
                                .build(&over_glass),
                        )
                        .child(MacSwitch::new(true).build(&over_glass))
                        .child(MacBadge::new("OverGlass").badge_style(BadgeStyle::OverGlass).build(&over_glass)),
                )
                .child(
                    row()
                        .gap(12.0)
                        .center_y()
                        .child(MacSlider::new("sl-og", 58.0).width(165.0).build(&over_glass))
                        .child(
                            MacSegmentedControl::new(&["All", "Unread"], Some(0))
                                .width(136.0)
                                .build(&over_glass),
                        )
                        .child(MacDial::new("dial-og", 135.0).diameter(36.0).build(&over_glass)),
                ),
        );

    col()
        .w_full()
        .h_full()
        .fill(bg_fill)
        .padding(18.0)
        .gap(12.0)
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(
                    text(if theme.dark {
                        "macOS 27 Rune UI Kit — Controls Matrix (Dark · 1.5x DPI)"
                    } else {
                        "macOS 27 Rune UI Kit — Controls Matrix (#F8F7F4 White · 1.5x DPI)"
                    })
                    .font(MacTypography::style(MacTextRole::Title2, false))
                    .color(pal.label_primary),
                )
                .child(
                    MacBadge::new("M2 · ContentArea + OverGlass")
                        .badge_style(BadgeStyle::Accent)
                        .build(theme),
                ),
        )
        .child(
            row()
                .w_full()
                .grow(1.0)
                .gap(12.0)
                .items_start()
                .child(col().w(445.0).gap(12.0).child(buttons_card).child(toggles_card))
                .child(col().w(475.0).gap(12.0).child(sliders_card).child(seg_popup_card).child(overglass_panel))
                .child(col().grow(1.0).gap(12.0).child(fields_card).child(progress_well_card)),
        )
        .children(overlay_layer)
}

struct ContainersShowcaseState {
    scroll_soft: MacScrollState,
    scroll_hard: MacScrollState,
}

impl ContainersShowcaseState {
    fn new() -> Self {
        Self {
            scroll_soft: MacScrollState::new(),
            scroll_hard: MacScrollState::new(),
        }
    }
}

fn build_demo_scroll_area(
    key: &str,
    edge_style: ScrollEdgeStyle,
    scroll_state: &MacScrollState,
    theme: &MacTheme,
) -> El {
    let pal = theme.palette();
    let rows = (1..=14).map(|i| {
        row()
            .w_full()
            .h(24.0)
            .px(8.0)
            .justify_between()
            .center_y()
            .radius(5.0)
            .fill(if i % 2 == 0 {
                pal.fill_quaternary
            } else {
                Color::TRANSPARENT
            })
            .child(
                text(format!("Layer Token #{i:02}"))
                    .font(MacTypography::control_label(ControlSize::Small, false))
                    .color(pal.label_primary),
            )
            .child(
                text(format!("{}.0 px", i * 4))
                    .font(MacTypography::control_label(ControlSize::Small, false).tabular_nums())
                    .color(pal.label_secondary),
            )
    });
    let viewport = MacScrollArea::new(key, col().w_full().gap(2.0).children(rows))
        .state(scroll_state)
        .edge_style(edge_style)
        .show_scrollbar(false)
        .size(214.0, 146.0)
        .build(theme);
    row()
        .gap(4.0)
        .center_y()
        .child(viewport)
        .child(MacScrollbar::new(key, scroll_state).build(theme))
}

fn containers_chrome_showcase_view(
    state: &ContainersShowcaseState,
    _: &mut Cx<ContainersShowcaseState>,
) -> El {
    let light = MacTheme::light().with_dpi_scale(1.5);
    let dark = MacTheme::dark().with_dpi_scale(1.5);
    let scroll_soft = &state.scroll_soft;
    let scroll_hard = &state.scroll_hard;
    let mut toolbar_search = TextEdit::new("Search files");
    toolbar_search.focused = false;

    // 4 Window Chrome configurations + Utility Panel across the top strip.
    let win_default = MacWindowChrome::new(WindowChromeConfig::Default { show_title: true })
        .key("win-default")
        .title("Default 31pt")
        .size(240.0, 128.0)
        .shadow_headroom(None)
        .content(
            col()
                .padding(12.0)
                .gap(4.0)
                .child(text("Standard Titlebar").font(MacTypography::style(MacTextRole::Headline, false)).color(light.palette().label_primary))
                .child(text("14pt traffic lights").font(MacTypography::style(MacTextRole::Caption1, false)).color(light.palette().label_secondary)),
        )
        .build(&light);

    let win_compact = MacWindowChrome::new(WindowChromeConfig::UnifiedCompactToolbar)
        .key("win-compact")
        .title("Compact 40pt")
        .size(310.0, 128.0)
        .shadow_headroom(None)
        .toolbar_trailing(
            MacToolbarGroup::new()
                .compact(true)
                .glass(true)
                .item(mac_toolbar_glass_button(
                    "tb-share",
                    &MacIcon::SHARE,
                    "Share",
                    false,
                    |_: &mut ContainersShowcaseState, _| {},
                    &light,
                ))
                .separator()
                .item(mac_toolbar_glass_button(
                    "tb-plus",
                    &MacIcon::PLUS,
                    "Add",
                    true,
                    |_: &mut ContainersShowcaseState, _| {},
                    &light,
                ))
                .build(&light),
        )
        .content(
            row()
                .padding(12.0)
                .center_y()
                .child(MacSearchField::new(&toolbar_search).field_style(SearchFieldStyle::ToolbarPill).width(Some(180.0)).build(&light)),
        )
        .build(&light);

    let win_unified_dark = MacWindowChrome::new(WindowChromeConfig::UnifiedToolbar)
        .key("win-unified")
        .title("Unified 52pt")
        .size(380.0, 184.0)
        .shadow_headroom(None)
        .sidebar(
            MacSidebar::new()
                .width(152.0)
                .mode(SidebarPresentationMode::EdgeToEdge)
                .density(SidebarRowDensity::Small)
                .top_inset(52.0)
                .section(
                    MacSidebarSection::new("Library")
                        .reveal_chevron(true)
                        .item(MacSidebarItem::new("all", "All Photos").icon(&MacIcon::SPARKLES).selected(true).count(48))
                        .item(MacSidebarItem::new("fav", "Favorites").icon(&MacIcon::HEART)),
                )
                .build(&dark),
        )
        .toolbar_trailing(
            MacSegmentedControl::new(&["Day", "Month"], Some(0))
                .size(ControlSize::Small)
                .build(&dark.over_glass()),
        )
        .content(
            col()
                .padding(12.0)
                .gap(6.0)
                .child(text("Unified + EdgeToEdge Sidebar").font(MacTypography::style(MacTextRole::Headline, false)).color(dark.palette().label_primary))
                .child(MacBadge::new("blur 80 / 120").badge_style(BadgeStyle::Accent).build(&dark)),
        )
        .build(&dark);

    let win_expanded_dark = MacWindowChrome::new(WindowChromeConfig::ExpandedToolbar)
        .key("win-expanded")
        .title("Expanded 75pt")
        .subtitle("31pt Title + 44pt Toolbar")
        .size(310.0, 152.0)
        .shadow_headroom(None)
        .toolbar(
            MacToolbar::new()
                .leading_group(
                    MacToolbarGroup::new()
                        .item(mac_toolbar_glass_button("exp-prev", &MacIcon::CHEVRON_LEFT, "Back", false, |_: &mut ContainersShowcaseState, _| {}, &dark))
                        .item(mac_toolbar_glass_button("exp-next", &MacIcon::CHEVRON_RIGHT, "Forward", false, |_: &mut ContainersShowcaseState, _| {}, &dark)),
                    &dark,
                )
                .trailing_group(
                    MacToolbarGroup::new()
                        .item(mac_toolbar_glass_button("exp-ref", &MacIcon::REFRESH, "Reload", false, |_: &mut ContainersShowcaseState, _| {}, &dark)),
                    &dark,
                ),
        )
        .content(
            col()
                .padding(12.0)
                .child(text("Two-tier navigation header").font(MacTypography::style(MacTextRole::Subheadline, false)).color(dark.palette().label_secondary)),
        )
        .build(&dark);

    let utility_panel = MacUtilityPanel::new("Inspector")
        .key("util-panel")
        .title_icon(&MacIcon::SLIDERS_HORIZONTAL)
        .size(210.0, 184.0)
        .shadow_headroom(None)
        .tab_bar(
            MacUtilityPanelTabBar::new()
                .tab(MacUtilityPanelTab::new("u-style", &MacIcon::SLIDERS_HORIZONTAL, "Style").selected(true))
                .tab(MacUtilityPanelTab::new("u-gear", &MacIcon::GEAR, "Setup"))
                .tab(MacUtilityPanelTab::new("u-info", &MacIcon::INFO_CIRCLE, "Info")),
            &dark,
        )
        .content(
            col()
                .padding(10.0)
                .gap(6.0)
                .child(text("10pt Utility Dots").font(MacTypography::style(MacTextRole::Caption1, false)).color(dark.palette().label_secondary))
                .child(MacTrafficLights::new().size(TrafficLightSize::Utility).build(&dark)),
        )
        .build(&dark);

    // Bottom containers: FloatingGlass Sidebar + GroupedForm + GroupBox (Light), Table + OutlineView + List + ScrollArea (Dark).
    let floating_sidebar = MacSidebar::new()
        .width(210.0)
        .mode(SidebarPresentationMode::FloatingGlass)
        .density(SidebarRowDensity::Medium)
        .scroll_edge(ScrollEdgeStyle::Soft)
        .section(
            MacSidebarSection::new("Workspace")
                .count(3)
                .item(MacSidebarItem::new("sb-1", "Components").icon(&MacIcon::FOLDER).selected(true).badge("34"))
                .item(MacSidebarItem::new("sb-2", "Glass Tokens").icon(&MacIcon::SPARKLES))
                .item(MacSidebarItem::new("sb-3", "Motion Curves").icon(&MacIcon::PLAY).depth(1)),
        )
        .section(
            MacSidebarSection::new("Density · Large")
                .density(SidebarRowDensity::Large)
                .item(MacSidebarItem::new("sb-4", "Trash").icon(&MacIcon::TRASH)),
        )
        .build(&light);

    let grouped_form = MacGroupedForm::new()
        .header("System Preferences")
        .footer("Concentric 12pt grouped rows with 8pt separators")
        .row(
            MacFormRow::new("Wi-Fi")
                .icon_badge(&MacIcon::WIFI, MacAccent::Blue.color(false, false))
                .subtitle("Studio 6E · Connected")
                .trailing(MacSwitch::new(true).size(ControlSize::Small).build(&light)),
        )
        .row(
            MacFormRow::new("Notifications")
                .icon_badge(&MacIcon::BELL, MacAccent::Red.color(false, false))
                .detail("Deliver Quietly")
                .chevron(true),
        )
        .row(
            MacFormRow::new("Display")
                .icon_badge(&MacIcon::SUN, MacAccent::Orange.color(false, false))
                .detail("150% HiDPI")
                .chevron(true),
        )
        .build(&light);

    let group_box = MacGroupBox::new()
        .title("GroupBox Container")
        .header_accessory(MacBadge::new("Inset Group").badge_style(BadgeStyle::Subtle).build(&light))
        .child(
            row()
                .justify_between()
                .center_y()
                .child(text("Reduce Transparency").font(MacTypography::style(MacTextRole::Body, false)).color(light.palette().label_primary))
                .child(MacSwitch::new(false).size(ControlSize::Small).build(&light)),
        )
        .build(&light);

    let table = MacTable::new()
        .sort("size", SortDirection::Descending)
        .alternating_rows(true)
        .column_separators(true)
        .column(MacTableColumn::new("name", "Name").flex(1.6).sortable(true))
        .column(MacTableColumn::new("kind", "Kind").width(72.0))
        .column(MacTableColumn::new("size", "Size").width(88.0).align(Align::End).sortable(true))
        .row(MacTableRow::new("r1", vec![MacTableCell::text("materials.rs"), MacTableCell::text("Rust"), MacTableCell::tabular("18.4 KB")]).selected(true))
        .row(MacTableRow::new("r2", vec![MacTableCell::text("window.rs"), MacTableCell::text("Rust"), MacTableCell::tabular("46.2 KB")]))
        .row(MacTableRow::new("r3", vec![MacTableCell::text("tokens.rs"), MacTableCell::text("Rust"), MacTableCell::tabular("31.9 KB")]))
        .build(&dark);

    let outline = MacOutlineView::new()
        .column(MacTableColumn::new("node", "Hierarchy").flex(1.4))
        .column(MacTableColumn::new("items", "Count").width(60.0).align(Align::End))
        .root(
            MacOutlineNode::new("root-kit", "macos-kit")
                .icon(&MacIcon::FOLDER)
                .expanded(true)
                .cells(vec![MacTableCell::tabular("5")])
                .child(MacOutlineNode::new("n1", "tokens").icon(&MacIcon::FOLDER).selected(true).cells(vec![MacTableCell::tabular("4")]))
                .child(MacOutlineNode::new("n2", "overlays").icon(&MacIcon::FOLDER).cells(vec![MacTableCell::tabular("6")])),
        )
        .build(&dark);

    let list_view = MacList::new()
        .title("Recent Targets")
        .item(MacListItem::new("l1", "Control Center").icon(&MacIcon::SLIDERS_HORIZONTAL).detail("Popover").selected(true))
        .item(MacListItem::new("l2", "Spotlight HUD").icon(&MacIcon::SEARCH).detail("Panel"))
        .build(&dark);

    el()
        .w_full()
        .h_full()
        .child(
            row()
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .child(el().w(780.0).h_full().fill(srgb_rgba(248, 247, 244, 1.0)))
                .child(el().grow(1.0).h_full().fill(srgb_rgba(22, 24, 31, 1.0))),
        )
        .child(
            col()
                .w_full()
                .h_full()
                .padding(18.0)
                .gap(14.0)
                .child(
                    row()
                        .w_full()
                        .justify_between()
                        .center_y()
                        .child(
                            text("macOS 27 Chrome & Containers (Light #F8F7F4 | Dark · 1.5x DPI)")
                                .font(MacTypography::style(MacTextRole::Title2, false))
                                .color(light.palette().label_primary),
                        )
                        .child(
                            text("M3: 4 Chrome Tiers · Utility Panel · Sidebars · Forms · Table · Outline · ScrollArea")
                                .font(MacTypography::style(MacTextRole::Headline, false))
                                .color(dark.palette().label_secondary),
                        ),
                )
                .child(
                    row()
                        .w_full()
                        .gap(12.0)
                        .items_start()
                        .child(win_default)
                        .child(win_compact)
                        .child(win_unified_dark)
                        .child(win_expanded_dark)
                        .child(utility_panel),
                )
                .child(
                    row()
                        .w_full()
                        .grow(1.0)
                        .gap(18.0)
                        .items_start()
                        .child(
                            row()
                                .w(744.0)
                                .gap(12.0)
                                .items_start()
                                .child(floating_sidebar)
                                .child(col().grow(1.0).gap(12.0).child(grouped_form).child(group_box)),
                        )
                        .child(
                            col()
                                .grow(1.0)
                                .gap(12.0)
                                .child(row().w_full().gap(12.0).items_start().child(col().w(380.0).child(table)).child(col().grow(1.0).child(outline)))
                                .child(
                                    row()
                                        .w_full()
                                        .gap(12.0)
                                        .items_start()
                                        .child(col().w(225.0).child(list_view))
                                        .child(
                                            col()
                                                .gap(4.0)
                                                .child(text("ScrollEdgeStyle::Soft").font(MacTypography::style(MacTextRole::Caption1, false)).color(dark.palette().label_secondary))
                                                .child(build_demo_scroll_area("sc-soft", ScrollEdgeStyle::Soft, scroll_soft, &dark)),
                                        )
                                        .child(
                                            col()
                                                .gap(4.0)
                                                .child(text("ScrollEdgeStyle::Hard").font(MacTypography::style(MacTextRole::Caption1, false)).color(dark.palette().label_secondary))
                                                .child(build_demo_scroll_area("sc-hard", ScrollEdgeStyle::Hard, scroll_hard, &dark)),
                                        ),
                                ),
                        ),
                ),
        )
}

fn overlays_split_showcase_view(_: &bool, _: &mut Cx<bool>) -> El {
    let light = MacTheme::light().with_dpi_scale(1.5);
    let dark = MacTheme::dark().with_dpi_scale(1.5);

    let mut dock_state = DockPreviewState::default();
    dock_state.set_hover_x(Some(DockPreviewState::slot_center_x(2)), false);
    dock_state.snap_envelope(1.0);

    let menu_normal = MacMenu::new()
        .key("ov-menu-light")
        .width(214.0)
        .shadow_margin(16.0)
        .header("Window Actions")
        .item(MacMenuItem::new("tile-l", "Move to Left").checked(true).shortcut("⌃⌥←"))
        .item(MacMenuItem::new("tile-r", "Move to Right").shortcut("⌃⌥→"))
        .item(MacMenuItem::new("locked", "Disabled Item (Fixed)").disabled(true))
        .separator()
        .item(MacMenuItem::new("sub", "Move to Display").submenu(true).state(ControlState::Hover))
        .item(MacMenuItem::new("quit", "Quit App").alt("force-quit", "Force Quit").alt_destructive(true).shortcut("⌘Q"))
        .build(&light);

    let menu_alt = MacMenu::new()
        .key("ov-menu-alt")
        .width(214.0)
        .shadow_margin(16.0)
        .option_alt_held(true)
        .header("Option (Alt) Held")
        .item(MacMenuItem::new("info", "About This Mac").alt("sys-info", "System Information…"))
        .item(MacMenuItem::new("hide", "Hide Window").alt("hide-others", "Hide Others").shortcut("⌥⌘H"))
        .separator()
        .item(MacMenuItem::new("quit", "Quit App").alt("force-quit", "Force Quit").alt_destructive(true).shortcut("⌥⌘Q"))
        .build(&dark);

    let popover_light = MacPopover::new()
        .key("ov-popover-light")
        .title("Display Brightness")
        .edge(PopoverEdge::Bottom)
        .show_arrow(true)
        .width(226.0)
        .shadow_margin(16.0)
        .child(MacSlider::new("pop-sl", 74.0).width(196.0).build(&light))
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(text("True Tone").font(MacTypography::style(MacTextRole::Body, false)).color(light.palette().label_primary))
                .child(MacSwitch::new(true).size(ControlSize::Small).build(&light)),
        )
        .build(&light);

    let alert_side = MacAlert::new("Archive Workspace?", "All build caches remain untouched on disk.")
        .key("ov-alert-light")
        .layout(AlertLayout::SideBySide)
        .overlay(false)
        .shadow_margin(16.0)
        .action(AlertAction::cancel("Cancel"))
        .action(AlertAction::primary("Archive"))
        .build(&light);

    let alert_stacked = MacAlert::new("Force Quit Finder?", "Unsaved transfers may be interrupted.")
        .key("ov-alert-dark")
        .layout(AlertLayout::Stacked)
        .overlay(false)
        .shadow_margin(16.0)
        .action(AlertAction::destructive("Force Quit"))
        .action(AlertAction::primary("Keep Open"))
        .action(AlertAction::cancel("Cancel"))
        .build(&dark);

    let sheet_dark = MacSheet::new()
        .key("ov-sheet-dark")
        .title("Export Snapshot")
        .subtitle("PNG · 1.5x HiDPI · Alpha Preserved")
        .width(290.0)
        .overlay(false)
        .shadow_margin(16.0)
        .child(MacCheckbox::new(CheckState::Checked).label("Include drop shadow headroom").build(&dark))
        .footer(
            row()
                .w_full()
                .justify_end()
                .gap(8.0)
                .child(MacButton::new("Cancel").size(ControlSize::Large).build(&dark))
                .child(MacButton::new("Export").size(ControlSize::Large).role(ButtonRole::Prominent).build(&dark)),
        )
        .build(&dark);

    let save_small = MacSaveDialog::new(SaveDialogSize::Small)
        .key("ov-save-light")
        .title("Save Design Spec")
        .filename("macos27_tokens.rs")
        .location("crates/macos-kit")
        .delete_label("Revert")
        .overlay(false)
        .shadow_margin(16.0)
        .build(&light);

    let notif_single = MacNotificationBanner::new("Build Succeeded", "cargo clippy --workspace passed with 0 warnings.")
        .key("ov-notif-single")
        .timestamp("now")
        .app_icon(&MacIcon::CHECKMARK_CIRCLE, MacAccent::Green)
        .action(MacNotificationAction::new("Inspect"))
        .presentation(NotificationPresentation::Single)
        .close_visible(true)
        .shadow_margin(16.0)
        .build(&light);

    let notif_stack = MacNotificationBanner::new("3 Visual Reports", "Dark, Light, and Split backdrop probes ready.")
        .key("ov-notif-stack")
        .timestamp("2m ago")
        .app_icon(&MacIcon::SPARKLES, MacAccent::Blue)
        .presentation(NotificationPresentation::Stack { count: 3 })
        .close_visible(true)
        .shadow_margin(16.0)
        .build(&dark);

    let hud_vol = MacMiniHud::volume(68, false)
        .key("ov-hud-vol")
        .shadow_margin(14.0)
        .build(&light);
    let hud_bri = MacMiniHud::brightness(84)
        .key("ov-hud-bri")
        .shadow_margin(14.0)
        .build(&dark);

    let tooltip = MacTooltip::new("Toggle Inspector Sidebar")
        .key("ov-tooltip")
        .shortcut("⌘⌥I")
        .shadow_margin(14.0)
        .build(&dark);

    let mb_light = MacMenuBarPreview::new()
        .key("ov-mb-light")
        .height_mode(MenuBarHeightMode::Desktop28)
        .polarity(MenuBarPolarity::OverLight)
        .width(690.0)
        .app_name("Studio")
        .clock_text("Sat 6:24 AM")
        .build(&light);

    let mb_dark = MacMenuBarPreview::new()
        .key("ov-mb-dark")
        .height_mode(MenuBarHeightMode::Notch45)
        .polarity(MenuBarPolarity::OverDark)
        .show_notch(true)
        .width(710.0)
        .app_name("Finder")
        .active_item(Some(1))
        .clock_text("Sat 6:24 AM")
        .build(&dark);

    let dock_preview = MacDockPreview::new(dock_state)
        .key("ov-dock-fisheye")
        .hovered_slot(Some(2))
        .show_tooltip(true)
        .build(&dark);

    el()
        .w_full()
        .h_full()
        // 50/50 vertical split: Left = `#F8F7F4` pure light, Right = `#141820` rich dark.
        .child(
            row()
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .child(el().w(740.0).h_full().fill(srgb_rgba(248, 247, 244, 1.0)))
                .child(el().grow(1.0).h_full().fill(srgb_rgba(20, 24, 32, 1.0))),
        )
        // Top Tahoe wallpaper band behind MenuBars + Bottom Tahoe wallpaper band behind Dock.
        .child(
            row()
                .absolute(0.0, 0.0)
                .w_full()
                .h(84.0)
                .child(
                    el().w(740.0)
                        .h_full()
                        .linear_gradient(1.5, [(0.0, srgb_rgba(182, 224, 255, 1.0)), (1.0, srgb_rgba(246, 214, 232, 1.0))]),
                )
                .child(
                    el().grow(1.0)
                        .h_full()
                        .linear_gradient(1.5, [(0.0, srgb_rgba(20, 44, 88, 1.0)), (1.0, srgb_rgba(68, 24, 84, 1.0))]),
                ),
        )
        .child(
            el().absolute(0.0, 916.0)
                .w_full()
                .h(124.0)
                .linear_gradient(
                    1.2,
                    [
                        (0.0, srgb_rgba(28, 74, 128, 1.0)),
                        (0.5, srgb_rgba(88, 42, 118, 1.0)),
                        (1.0, srgb_rgba(22, 84, 92, 1.0)),
                    ],
                ),
        )
        .child(
            col()
                .w_full()
                .h_full()
                .justify_between()
                .child(
                    col()
                        .w_full()
                        .gap(6.0)
                        .pt(8.0)
                        .px(16.0)
                        .child(
                            row()
                                .w_full()
                                .justify_between()
                                .center_y()
                                .child(mb_light)
                                .child(mb_dark),
                        ),
                )
                .child(
                    row()
                        .w_full()
                        .px(18.0)
                        .gap(10.0)
                        .items_start()
                        .child(
                            col()
                                .w(706.0)
                                .gap(6.0)
                                .child(
                                    row()
                                        .gap(4.0)
                                        .items_start()
                                        .child(menu_normal)
                                        .child(col().gap(6.0).child(popover_light).child(hud_vol)),
                                )
                                .child(
                                    row()
                                        .gap(4.0)
                                        .items_start()
                                        .child(alert_side)
                                        .child(save_small),
                                )
                                .child(notif_single),
                        )
                        .child(
                            col()
                                .grow(1.0)
                                .gap(6.0)
                                .child(
                                    row()
                                        .gap(6.0)
                                        .items_start()
                                        .child(menu_alt)
                                        .child(col().gap(6.0).child(alert_stacked).child(row().gap(6.0).center_y().child(hud_bri).child(tooltip))),
                                )
                                .child(
                                    row()
                                        .gap(6.0)
                                        .items_start()
                                        .child(sheet_dark)
                                        .child(notif_stack),
                                ),
                        ),
                )
                .child(
                    row()
                        .w_full()
                        .pb(18.0)
                        .justify_center()
                        .child(dock_preview),
                ),
        )
}

fn measure_probe_box<S: 'static>(
    state: S,
    view: fn(&S, &mut Cx<S>) -> El,
    dark: bool,
    scale: f32,
) -> (f32, f32) {
    let mut rt = Runtime::new(state, view, (1280.0, 960.0), Env::new(dark, scale));
    rt.set_transparent(true);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    let r = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("probe-box"))
        .expect("probe-box element")
        .rect;
    (r[2].ceil().max(80.0), r[3].ceil().max(80.0))
}

fn assert_overlay_shadow_envelope(
    frame: &RenderedFrame,
    scale: f32,
    margin: f32,
    box_size: (f32, f32),
    elevation: FloatingElevation,
    label: &str,
) {
    let card_w = box_size.0 - margin * 2.0;
    let card_h = box_size.1 - margin * 2.0;
    assert!(
        card_w > 20.0 && card_h > 20.0,
        "{label}: expected shadow-expanded box, got {box_size:?} for margin={margin}"
    );
    match elevation {
        FloatingElevation::Popover => {
            assert_soft_shadow_decay(frame, scale, margin, (card_w, card_h), label);
        }
        FloatingElevation::Panel
        | FloatingElevation::WindowActive
        | FloatingElevation::WindowInactive
        | FloatingElevation::UtilityPanel
        | FloatingElevation::MenuPopover => {
            assert_perimeter_transparent(&frame.px, frame.pw, frame.ph, label);
            let sample_a = |x_dip: f32, y_dip: f32| -> u8 {
                let x = (x_dip * scale).round().clamp(0.0, (frame.pw - 1) as f32) as usize;
                let y = (y_dip * scale).round().clamp(0.0, (frame.ph - 1) as f32) as usize;
                frame.px[(y * frame.pw as usize + x) * 4 + 3]
            };
            let mid_x = margin + card_w * 0.5;
            let mid_y = margin + card_h * 0.5;
            let l2 = sample_a(margin - 2.0, mid_y);
            let l12 = sample_a(margin - 12.0, mid_y);
            let l28 = sample_a(margin - 28.0, mid_y);
            assert!(
                l2 >= l12 && l12 > l28 && l28 <= 8,
                "{label}: panel left decay failed: d2={l2}, d12={l12}, d28={l28}"
            );
            let by = margin + card_h;
            let b2 = sample_a(mid_x, by + 2.0);
            let b14 = sample_a(mid_x, by + 14.0);
            let b30 = sample_a(mid_x, by + 30.0);
            let t6 = sample_a(mid_x, margin - 6.0);
            assert!(
                b2 > b14 && b14 > b30 && b30 <= 8 && b14 >= t6,
                "{label}: panel bottom decay failed: b2={b2}, b14={b14}, b30={b30}, t6={t6}"
            );
        }
    }
}

#[test]
fn headless_gpu_wave2_controls_containers_overlays_qa() {
    let scale = 1.5_f32;
    let margin = POPOVER_SHADOW_MARGIN_DIP;

    // 1. Quantitative TrafficLight Standard vs Utility geometry & Dock flat running-dot baseline check.
    let dark_th = MacTheme::dark().with_dpi_scale(scale);
    let mut chrome_rt = Runtime::new(
        (),
        |_, _| {
            let th = MacTheme::dark().with_dpi_scale(1.5);
            col()
                .gap(8.0)
                .child(MacTrafficLights::new().key("tl-std").size(TrafficLightSize::Standard).build(&th))
                .child(MacTrafficLights::new().key("tl-util").size(TrafficLightSize::Utility).build(&th))
        },
        (240.0, 120.0),
        Env::new(true, scale),
    );
    chrome_rt.frame(0.0);
    let elems = chrome_rt.elements();
    let tl_std = elems.iter().find(|e| e.key.as_deref() == Some("tl-std")).expect("tl-std").rect;
    let tl_util = elems.iter().find(|e| e.key.as_deref() == Some("tl-util")).expect("tl-util").rect;
    assert!((tl_std[2] - 68.0).abs() < 0.2 && (tl_std[3] - 14.0).abs() < 0.2, "std={tl_std:?}");
    assert!((tl_util[2] - 44.0).abs() < 0.2 && (tl_util[3] - 10.0).abs() < 0.2, "util={tl_util:?}");

    let mut dock_rt = Runtime::new(
        (),
        |_, _| {
            let th = MacTheme::dark().with_dpi_scale(1.5);
            let mut st = DockPreviewState::default();
            st.set_hover_x(Some(DockPreviewState::slot_center_x(2)), false);
            st.snap_envelope(1.0);
            col()
                .padding(24.0)
                .child(
                    MacDockPreview::new(st)
                        .hovered_slot(Some(2))
                        .show_tooltip(false)
                        .build(&th),
                )
        },
        (720.0, 180.0),
        Env::new(true, scale),
    );
    dock_rt.frame(0.0);
    dock_rt.frame(1.0 / 60.0);
    let dock_elems = dock_rt.elements();
    let dot_rects: Vec<[f32; 4]> = dock_elems
        .iter()
        .filter(|e| e.key.as_deref().is_some_and(|k| k.starts_with("mac-dock-preview-dot-")))
        .map(|e| e.rect)
        .collect();
    assert!(dot_rects.len() >= 2, "expected multiple running dots on default dock");
    let min_dot_y = dot_rects.iter().map(|r| r[1] + r[3] * 0.5).fold(f32::INFINITY, f32::min);
    let max_dot_y = dot_rects.iter().map(|r| r[1] + r[3] * 0.5).fold(f32::NEG_INFINITY, f32::max);
    assert!(
        (max_dot_y - min_dot_y) <= 0.1,
        "Dock running dots shifted vertically under fisheye: min={min_dot_y}, max={max_dot_y}, rects={dot_rects:?}"
    );
    let icon_ys: Vec<f32> = dock_elems
        .iter()
        .filter(|e| e.key.as_deref().is_some_and(|k| k.starts_with("mac-dock-preview-icon-")))
        .map(|e| e.rect[1])
        .collect();
    let min_icon_y = icon_ys.iter().copied().fold(f32::INFINITY, f32::min);
    let max_icon_y = icon_ys.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    assert!(
        (max_icon_y - min_icon_y) >= 2.0,
        "Expected fisheye icon lift while dots stayed flat, icon ys={icon_ys:?}"
    );

    let Some(gpu) = Gpu::test_headless() else {
        eprintln!("macos-kit visual_qa: skipping Wave 2 Headless GPU checks (no adapter)");
        return;
    };
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);

    // 2. Controls Matrix PNGs (Dark & Pure `#F8F7F4` White at 1.5x DPI).
    for (dark, filename) in [
        (true, "kit_controls_matrix_dark_150.png"),
        (false, "kit_controls_matrix_white_150.png"),
    ] {
        let th = MacTheme::light().with_dark(dark).with_dpi_scale(scale);
        let st = ControlsShowcaseState::new(th);
        let frame = render_offscreen(
            &gpu,
            &mut renderer,
            st,
            controls_matrix_view,
            (1480.0, 980.0),
            (scale, dark, false),
        );
        save_png(filename, frame.pw, frame.ph, &frame.px);
    }

    // 3. Chrome & Containers Showcase PNG at 1.5x DPI.
    let containers_frame = render_offscreen(
        &gpu,
        &mut renderer,
        ContainersShowcaseState::new(),
        containers_chrome_showcase_view,
        (1560.0, 1020.0),
        (scale, false, false),
    );
    save_png(
        "kit_containers_window_chrome_150.png",
        containers_frame.pw,
        containers_frame.ph,
        &containers_frame.px,
    );

    // 4. Overlays on Split Backdrop Showcase PNG at 1.5x DPI.
    let overlays_frame = render_offscreen(
        &gpu,
        &mut renderer,
        false,
        overlays_split_showcase_view,
        (1480.0, 1040.0),
        (scale, false, false),
    );
    save_png(
        "kit_overlays_on_split_150.png",
        overlays_frame.pw,
        overlays_frame.ph,
        &overlays_frame.px,
    );

    // 5. Individual transparent Offscreen Alpha==0 perimeter & shadow decay probes across all M4 overlays.
    fn wrap_probe(inner: El) -> El {
        col()
            .w_full()
            .h_full()
            .items_start()
            .child(col().key("probe-box").child(inner))
    }
    fn probe_popover(th: &MacTheme, _: &mut Cx<MacTheme>) -> El {
        wrap_probe(
            MacPopover::new()
                .size(220.0, 140.0)
                .shadow_margin(POPOVER_SHADOW_MARGIN_DIP)
                .title("Probe Popover")
                .build(th),
        )
    }
    fn probe_menu(th: &MacTheme, _: &mut Cx<MacTheme>) -> El {
        wrap_probe(
            MacMenu::new()
                .width(210.0)
                .shadow_margin(POPOVER_SHADOW_MARGIN_DIP)
                .item(MacMenuItem::new("a", "Open").shortcut("⌘O"))
                .item(MacMenuItem::new("b", "Save").shortcut("⌘S"))
                .separator()
                .item(MacMenuItem::new("c", "Delete").destructive(true))
                .build(th),
        )
    }
    fn probe_alert(th: &MacTheme, _: &mut Cx<MacTheme>) -> El {
        wrap_probe(
            MacAlert::new("Probe Alert", "Verify 1px transparent perimeter and soft shadow.")
                .overlay(false)
                .shadow_margin(POPOVER_SHADOW_MARGIN_DIP)
                .action(AlertAction::cancel("Cancel"))
                .action(AlertAction::primary("OK"))
                .build(th),
        )
    }
    fn probe_save(th: &MacTheme, _: &mut Cx<MacTheme>) -> El {
        wrap_probe(
            MacSaveDialog::new(SaveDialogSize::Small)
                .overlay(false)
                .shadow_margin(POPOVER_SHADOW_MARGIN_DIP)
                .build(th),
        )
    }
    fn probe_notif_single(th: &MacTheme, _: &mut Cx<MacTheme>) -> El {
        wrap_probe(
            MacNotificationBanner::new("Probe Notice", "Checking soft shadow perimeter decay.")
                .presentation(NotificationPresentation::Single)
                .close_visible(true)
                .shadow_margin(POPOVER_SHADOW_MARGIN_DIP)
                .build(th),
        )
    }
    fn probe_notif_stack(th: &MacTheme, _: &mut Cx<MacTheme>) -> El {
        wrap_probe(
            MacNotificationBanner::new("Stacked Notice", "3 items in stack.")
                .presentation(NotificationPresentation::Stack { count: 3 })
                .close_visible(true)
                .shadow_margin(POPOVER_SHADOW_MARGIN_DIP)
                .build(th),
        )
    }
    fn probe_hud(th: &MacTheme, _: &mut Cx<MacTheme>) -> El {
        wrap_probe(
            MacMiniHud::volume(68, false)
                .shadow_margin(POPOVER_SHADOW_MARGIN_DIP)
                .build(th),
        )
    }

    for (label, view, elev) in [
        ("MacPopover", probe_popover as fn(&MacTheme, &mut Cx<MacTheme>) -> El, FloatingElevation::Popover),
        ("MacMenu", probe_menu, FloatingElevation::Popover),
        ("MacAlert", probe_alert, FloatingElevation::Panel),
        ("MacSaveDialog", probe_save, FloatingElevation::Panel),
        ("MacNotificationSingle", probe_notif_single, FloatingElevation::Panel),
        ("MacMiniHud", probe_hud, FloatingElevation::Popover),
    ] {
        let box_sz = measure_probe_box(dark_th, view, true, scale);
        let frame = render_offscreen(
            &gpu,
            &mut renderer,
            dark_th,
            view,
            box_sz,
            (scale, true, true),
        );
        assert_overlay_shadow_envelope(&frame, scale, margin, box_sz, elev, label);
    }

    let stack_sz = measure_probe_box(dark_th, probe_notif_stack, true, scale);
    let stack_frame = render_offscreen(
        &gpu,
        &mut renderer,
        dark_th,
        probe_notif_stack,
        stack_sz,
        (scale, true, true),
    );
    assert_perimeter_transparent(&stack_frame.px, stack_frame.pw, stack_frame.ph, "MacNotificationStack");
}

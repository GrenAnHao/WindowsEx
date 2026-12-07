use macos_kit::chrome::{MacUtilityPanel, MacUtilityPanelTabBar};
use macos_kit::icons::MacIcon;
use macos_kit::overlays::{
    AlertAction, AlertLayout, MacAlert, MacMenu, MacMenuItem, MacNotificationBanner, MacPopover,
    MacSaveDialog, MacSheet, NotificationPresentation, PopoverArrowAlignment, PopoverEdge,
    SaveDialogSize, alert_layout_metrics,
};
use macos_kit::theme::MacTheme;
use macos_kit::tokens::colors::{MacAccent, srgb_rgba};
use macos_kit::tokens::glass::{POPOVER_SHADOW_MARGIN_DIP, WINDOW_SHADOW_MARGIN_DIP};
use macos_kit::tokens::sizes::ALERT_CORNER_RADIUS_DIP;
use macos_kit::tokens::typography::{MacTextRole, MacTypography};
use rune::render::{Gpu, OFFSCREEN_FORMAT, Renderer};
use rune::{col, el, row, text};

use super::harness::*;

#[test]
fn floating_overlays_perimeter_alpha_zero() {
    let Some(gpu) = Gpu::test_headless() else {
        eprintln!("macos27_pixel_regression: skipping GPU test 3 (no adapter)");
        return;
    };
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let scale = 2.0_f32;

    // Confirm Alert corner radius constant matches r = 34.0 DIP spec.
    assert_eq!(ALERT_CORNER_RADIUS_DIP, 34.0);
    assert_eq!(
        alert_layout_metrics(AlertLayout::SideBySide).corner_radius,
        34.0
    );

    let win_m = WINDOW_SHADOW_MARGIN_DIP;
    let pop_m = POPOVER_SHADOW_MARGIN_DIP;

    // 1. MacPopover with Cartouche UNION (Centered Bottom + Corner-Anchored Top/Start)
    for (label, edge, align) in [
        ("MacPopover_Cartouche_BottomCenter", PopoverEdge::Bottom, PopoverArrowAlignment::Center),
        ("MacPopover_Cartouche_TopStart", PopoverEdge::Top, PopoverArrowAlignment::Start),
    ] {
        let frame = render_offscreen(
            &gpu,
            &mut renderer,
            (edge, align),
            |&(edge, align), _| {
                let theme = MacTheme::dark().with_dpi_scale(2.0);
                el().w_full().h_full().center().child(
                    MacPopover::new()
                        .key("qa-pop-perimeter")
                        .title("Popover UNION")
                        .edge(edge)
                        .arrow_alignment(align)
                        .show_arrow(true)
                        .size(220.0, 120.0)
                        .shadow_margin(WINDOW_SHADOW_MARGIN_DIP)
                        .child(
                            text("Cartouche SDF + soft shadow")
                                .font(MacTypography::style(MacTextRole::Body, false))
                                .color(theme.palette().label_secondary),
                        )
                        .build(&theme),
                )
            },
            (220.0 + win_m * 2.0, 120.0 + win_m * 2.0),
            RenderOpts {
                scale,
                dark: true,
                transparent: true,
            },
        );
        assert_perimeter_alpha_zero(&frame, label);
        assert!(
            count_outer_shadow_pixels(&frame, (win_m * scale) as u32, (win_m * scale) as u32) > 200,
            "{label}: expected rendered outer elevation shadow inside wrapper margin"
        );
    }

    // 2. MacMenu
    {
        let frame = render_offscreen(
            &gpu,
            &mut renderer,
            (),
            |_, _| {
                let theme = MacTheme::dark().with_dpi_scale(2.0);
                el().w_full().h_full().center().child(
                    MacMenu::new()
                        .key("qa-menu-perimeter")
                        .width(220.0)
                        .header("Actions")
                        .item(
                            MacMenuItem::new("open", "Open File")
                                .icon(&MacIcon::DOC)
                                .checked(true)
                                .shortcut("⌘O")
                                .key_selected(true),
                        )
                        .separator()
                        .item(MacMenuItem::new("del", "Delete").destructive(true))
                        .shadow_margin(WINDOW_SHADOW_MARGIN_DIP)
                        .build(&theme),
                )
            },
            (220.0 + win_m * 2.0, 140.0 + win_m * 2.0),
            RenderOpts {
                scale,
                dark: true,
                transparent: true,
            },
        );
        assert_perimeter_alpha_zero(&frame, "MacMenu");
        assert!(
            count_outer_shadow_pixels(&frame, (win_m * scale) as u32, (win_m * scale) as u32) > 200,
            "MacMenu: expected rendered outer elevation shadow"
        );
    }

    // 3. MacAlert (`r = 34.0`, SideBySide)
    {
        let frame = render_offscreen(
            &gpu,
            &mut renderer,
            (),
            |_, _| {
                let theme = MacTheme::dark().with_dpi_scale(2.0);
                el().w_full().h_full().center().child(
                    MacAlert::new("Save Changes?", "Your document has unsaved edits.")
                        .key("qa-alert-perimeter")
                        .layout(AlertLayout::SideBySide)
                        .action(AlertAction::cancel("Cancel"))
                        .action(AlertAction::primary("Save"))
                        .shadow_margin(WINDOW_SHADOW_MARGIN_DIP)
                        .build(&theme),
                )
            },
            (260.0 + win_m * 2.0, 180.0 + win_m * 2.0),
            RenderOpts {
                scale,
                dark: true,
                transparent: true,
            },
        );
        assert_perimeter_alpha_zero(&frame, "MacAlert_r34");
        assert!(
            count_outer_shadow_pixels(&frame, (win_m * scale) as u32, (win_m * scale) as u32) > 200,
            "MacAlert_r34: expected rendered outer elevation shadow"
        );
    }

    // 4. MacSheet
    {
        let frame = render_offscreen(
            &gpu,
            &mut renderer,
            (),
            |_, _| {
                let theme = MacTheme::dark().with_dpi_scale(2.0);
                el().w_full().h_full().center().child(
                    MacSheet::new()
                        .key("qa-sheet-perimeter")
                        .title("Export Settings")
                        .subtitle("macOS 27 Full-Bleed Sheet")
                        .width(420.0)
                        .height(220.0)
                        .content_padding(16.0)
                        .shadow_margin(WINDOW_SHADOW_MARGIN_DIP)
                        .child(
                            text("WindowActive r=54 elevation shadow probe")
                                .font(MacTypography::style(MacTextRole::Body, false))
                                .color(theme.palette().label_secondary),
                        )
                        .build(&theme),
                )
            },
            (420.0 + win_m * 2.0, 220.0 + win_m * 2.0),
            RenderOpts {
                scale,
                dark: true,
                transparent: true,
            },
        );
        assert_perimeter_alpha_zero(&frame, "MacSheet");
        assert!(
            count_outer_shadow_pixels(&frame, (win_m * scale) as u32, (win_m * scale) as u32) > 200,
            "MacSheet: expected rendered outer elevation shadow"
        );
    }

    // 5. MacSaveDialog (Small 390x318 + Large 1000x448)
    for (label, dlg_sz, (cw, ch)) in [
        ("MacSaveDialog_Small", SaveDialogSize::Small, SaveDialogSize::Small.dimensions()),
        ("MacSaveDialog_Large", SaveDialogSize::Large, SaveDialogSize::Large.dimensions()),
    ] {
        let frame = render_offscreen(
            &gpu,
            &mut renderer,
            dlg_sz,
            |&dlg_sz, _| {
                let theme = MacTheme::dark().with_dpi_scale(2.0);
                el().w_full().h_full().center().child(
                    MacSaveDialog::new(dlg_sz)
                        .key("qa-save-perimeter")
                        .filename("LiquidGlassSpec.md")
                        .tags("Design")
                        .shadow_margin(WINDOW_SHADOW_MARGIN_DIP)
                        .build(&theme),
                )
            },
            (cw + win_m * 2.0, ch + win_m * 2.0),
            RenderOpts {
                scale,
                dark: true,
                transparent: true,
            },
        );
        assert_perimeter_alpha_zero(&frame, label);
        assert!(
            count_outer_shadow_pixels(&frame, (win_m * scale) as u32, (win_m * scale) as u32) > 200,
            "{label}: expected rendered outer elevation shadow"
        );
    }

    // 6. MacNotificationBanner stacked (`344×8` rear stack strip)
    {
        let frame = render_offscreen(
            &gpu,
            &mut renderer,
            (),
            |_, _| {
                let theme = MacTheme::dark().with_dpi_scale(2.0);
                el().w_full().h_full().center().child(
                    MacNotificationBanner::new("Messages", "Liquid Glass regression stack check.")
                        .key("qa-notif-stack-perimeter")
                        .timestamp("now")
                        .attachment_thumbnail(&MacIcon::STAR, MacAccent::Blue)
                        .presentation(NotificationPresentation::Stack { count: 3 })
                        .shadow_margin(WINDOW_SHADOW_MARGIN_DIP)
                        .build(&theme),
                )
            },
            (344.0 + win_m * 2.0, 96.0 + win_m * 2.0),
            RenderOpts {
                scale,
                dark: true,
                transparent: true,
            },
        );
        assert_perimeter_alpha_zero(&frame, "MacNotificationBanner_Stacked_344x8");
        assert!(
            count_outer_shadow_pixels(&frame, (win_m * scale) as u32, (win_m * scale) as u32) > 200,
            "MacNotificationBanner_Stacked_344x8: expected rendered outer elevation shadow"
        );
    }

    // 7. MacUtilityPanel (`18pt` header + 5 tabs + opaque Window Background + `UtilityPanel` shadow)
    {
        let frame = render_offscreen(
            &gpu,
            &mut renderer,
            (),
            |_, _| {
                let theme = MacTheme::dark().with_dpi_scale(2.0);
                el().w_full().h_full().center().child(
                    MacUtilityPanel::new("Inspector")
                        .key("qa-utility-perimeter")
                        .title_icon(&MacIcon::SLIDERS_HORIZONTAL)
                        .size(280.0, 180.0)
                        .tab_bar(MacUtilityPanelTabBar::five_default_tabs(2), &theme)
                        .shadow_headroom(Some(POPOVER_SHADOW_MARGIN_DIP))
                        .content(
                            text("Opaque Window Background + 5 tabs")
                                .font(MacTypography::style(MacTextRole::Subheadline, false))
                                .color(theme.palette().label_secondary),
                        )
                        .build(&theme),
                )
            },
            (280.0 + pop_m * 2.0, 180.0 + pop_m * 2.0),
            RenderOpts {
                scale,
                dark: true,
                transparent: true,
            },
        );
        assert_perimeter_alpha_zero(&frame, "MacUtilityPanel");
        assert!(
            count_outer_shadow_pixels(&frame, (pop_m * scale) as u32, (pop_m * scale) as u32) > 100,
            "MacUtilityPanel: expected rendered outer elevation shadow"
        );
    }

    // Diagnostic composite over split `#F8F7F4` / dark `#16181F` backdrop for multimodal visual QA.
    let sheet = render_offscreen(
        &gpu,
        &mut renderer,
        (),
        |_, _| {
            let light = MacTheme::light().with_dpi_scale(2.0);
            let dark = MacTheme::dark().with_dpi_scale(2.0);
            el().w_full()
                .h_full()
                .child(el().absolute(0.0, 0.0).size(640.0, 560.0).fill(paper_white()))
                .child(
                    el().absolute(640.0, 0.0)
                        .size(640.0, 560.0)
                        .fill(srgb_rgba(22, 24, 31, 1.0)),
                )
                .child(
                    row()
                        .w_full()
                        .h_full()
                        .padding(24.0)
                        .gap(24.0)
                        .items_start()
                        .child(
                            col()
                                .w(592.0)
                                .gap(16.0)
                                .child(
                                    row()
                                        .gap(16.0)
                                        .items_start()
                                        .child(
                                            MacPopover::new()
                                                .key("sheet-pop-light")
                                                .title("Popover UNION")
                                                .edge(PopoverEdge::Bottom)
                                                .show_arrow(true)
                                                .size(210.0, 108.0)
                                                .no_shadow_margin()
                                                .child(
                                                    text("Seamless Cartouche SDF")
                                                        .font(MacTypography::style(MacTextRole::Subheadline, false))
                                                        .color(light.palette().label_secondary),
                                                )
                                                .build(&light),
                                        )
                                        .child(
                                            MacAlert::new("Delete Item?", "Move selection to Trash.")
                                                .key("sheet-alert-light")
                                                .action(AlertAction::cancel("Cancel"))
                                                .action(AlertAction::destructive("Delete"))
                                                .shadow_margin(0.0)
                                                .build(&light),
                                        ),
                                )
                                .child(
                                    row()
                                        .gap(16.0)
                                        .items_start()
                                        .child(
                                            MacNotificationBanner::new(
                                                "Calendar",
                                                "Design review starts in 5 minutes.",
                                            )
                                            .key("sheet-notif-light")
                                            .timestamp("now")
                                            .attachment_thumbnail(&MacIcon::BELL, MacAccent::Orange)
                                            .presentation(NotificationPresentation::Stack { count: 3 })
                                            .build(&light),
                                        )
                                        .child(
                                            MacMenu::new()
                                                .key("sheet-menu-light")
                                                .width(200.0)
                                                .header("Edit")
                                                .item(
                                                    MacMenuItem::new("copy", "Copy")
                                                        .icon(&MacIcon::DOC)
                                                        .checked(true)
                                                        .shortcut("⌘C")
                                                        .key_selected(true),
                                                )
                                                .separator()
                                                .item(MacMenuItem::new("paste", "Paste").shortcut("⌘V"))
                                                .shadow_margin(0.0)
                                                .build(&light),
                                        ),
                                )
                                .child(
                                    MacUtilityPanel::new("Inspector")
                                        .key("sheet-util-light")
                                        .title_icon(&MacIcon::SLIDERS_HORIZONTAL)
                                        .size(280.0, 130.0)
                                        .tab_bar(MacUtilityPanelTabBar::five_default_tabs(1), &light)
                                        .content(
                                            text("Opaque 18pt header · 5 tabs")
                                                .font(MacTypography::style(MacTextRole::Subheadline, false))
                                                .color(light.palette().label_secondary),
                                        )
                                        .build(&light),
                                ),
                        )
                        .child(
                            col()
                                .w(592.0)
                                .gap(16.0)
                                .child(
                                    row()
                                        .gap(16.0)
                                        .items_start()
                                        .child(
                                            MacPopover::new()
                                                .key("sheet-pop-dark")
                                                .title("Popover Corner")
                                                .edge(PopoverEdge::Top)
                                                .arrow_alignment(PopoverArrowAlignment::Start)
                                                .show_arrow(true)
                                                .size(210.0, 108.0)
                                                .no_shadow_margin()
                                                .child(
                                                    text("Top-Start 39.01×30.5")
                                                        .font(MacTypography::style(MacTextRole::Subheadline, false))
                                                        .color(dark.palette().label_secondary),
                                                )
                                                .build(&dark),
                                        )
                                        .child(
                                            MacAlert::new("Restart Now?", "Software update ready.")
                                                .key("sheet-alert-dark")
                                                .action(AlertAction::cancel("Later"))
                                                .action(AlertAction::primary("Restart"))
                                                .shadow_margin(0.0)
                                                .build(&dark),
                                        ),
                                )
                                .child(
                                    row()
                                        .gap(16.0)
                                        .items_start()
                                        .child(
                                            MacNotificationBanner::new(
                                                "Mail",
                                                "macOS 27 Liquid Glass audit passed.",
                                            )
                                            .key("sheet-notif-dark")
                                            .timestamp("2m ago")
                                            .attachment_thumbnail(&MacIcon::STAR, MacAccent::Blue)
                                            .presentation(NotificationPresentation::Stack { count: 4 })
                                            .build(&dark),
                                        )
                                        .child(
                                            MacMenu::new()
                                                .key("sheet-menu-dark")
                                                .width(200.0)
                                                .header("View")
                                                .item(
                                                    MacMenuItem::new("grid", "Show Grid")
                                                        .icon(&MacIcon::SIDEBAR_LEFT)
                                                        .checked(true)
                                                        .shortcut("⌘G")
                                                        .key_selected(true),
                                                )
                                                .separator()
                                                .item(MacMenuItem::new("reset", "Reset").shortcut("⌘0"))
                                                .shadow_margin(0.0)
                                                .build(&dark),
                                        ),
                                )
                                .child(
                                    MacUtilityPanel::new("Inspector")
                                        .key("sheet-util-dark")
                                        .title_icon(&MacIcon::SLIDERS_HORIZONTAL)
                                        .size(280.0, 130.0)
                                        .tab_bar(MacUtilityPanelTabBar::five_default_tabs(2), &dark)
                                        .content(
                                            text("Opaque 18pt header · 5 tabs")
                                                .font(MacTypography::style(MacTextRole::Subheadline, false))
                                                .color(dark.palette().label_secondary),
                                        )
                                        .build(&dark),
                                ),
                        ),
                )
        },
        (1280.0, 560.0),
        RenderOpts {
            scale: 1.5,
            dark: false,
            transparent: false,
        },
    );
    maybe_save_png(
        "regression_03_floating_overlays_split_150.png",
        sheet.pw,
        sheet.ph,
        &sheet.px,
    );
}

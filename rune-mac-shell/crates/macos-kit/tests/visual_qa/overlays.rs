use macos_kit::controls::{ButtonRole, CheckState, MacButton, MacCheckbox, MacSlider, MacSwitch};
use macos_kit::icons::MacIcon;
use macos_kit::overlays::{
    AlertAction, AlertLayout, DockPreviewState, MacAlert, MacDockPreview, MacMenu,
    MacMenuBarPreview, MacMenuItem, MacMiniHud, MacNotificationAction, MacNotificationBanner,
    MacPopover, MacSaveDialog, MacSheet, MacTooltip, MenuBarHeightMode, MenuBarPolarity,
    NotificationPresentation, PopoverEdge, SaveDialogSize,
};
use macos_kit::theme::{ControlState, MacTheme};
use macos_kit::tokens::colors::{MacAccent, srgb_rgba};
use macos_kit::tokens::sizes::ControlSize;
use macos_kit::tokens::typography::{MacTextRole, MacTypography};
use rune::{Cx, El, col, el, row, text};

pub(super) fn overlays_split_showcase_view(_: &bool, _: &mut Cx<bool>) -> El {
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

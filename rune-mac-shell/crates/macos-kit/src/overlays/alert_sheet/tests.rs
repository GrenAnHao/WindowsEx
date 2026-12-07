use super::*;
use crate::containers::list_table::SortDirection;
use crate::icons::MacIcon;
use crate::theme::MacTheme;
use crate::tokens::MacAccent;
use crate::tokens::sizes::{
    ALERT_BUTTON_SIDE_BY_SIDE_H_DIP, ALERT_BUTTON_STACKED_H_DIP, ALERT_CORNER_RADIUS_DIP,
    SHEET_PADDING_DIP,
};
use crate::tokens::typography::{MacTextRole, MacTypography};
use rune::{Align, Cx, El, Env, Runtime, Spring, Transition, col, el, row, text};

#[test]
fn alert_layouts_and_dimensions_match_macos27_spec() {
    let sbs = alert_layout_metrics(AlertLayout::SideBySide);
    assert_eq!(
        (sbs.width, sbs.min_height, sbs.corner_radius),
        (260.0, 152.0, ALERT_CORNER_RADIUS_DIP)
    );
    assert!((sbs.corner_radius - 34.0).abs() < 1e-3);
    assert!(!sbs.stacked_buttons);
    assert_eq!((sbs.button_height, sbs.button_radius), (32.0, 100.0));

    let stk = alert_layout_metrics(AlertLayout::Stacked);
    assert_eq!(
        (stk.width, stk.min_height, stk.corner_radius),
        (260.0, 216.0, ALERT_CORNER_RADIUS_DIP)
    );
    assert!(stk.stacked_buttons);
    assert_eq!((stk.button_height, stk.button_radius), (28.0, 100.0));

    // Verify damped modal shake (`4px`, `180ms`) & `reduce_motion` suppression.
    let mut shake = AlertModalShakeState::new();
    shake.trigger(false);
    assert!(shake.is_active());
    assert!(shake.step(0.015, false));
    assert!(shake.offset_x_dip(false).abs() > 0.1);
    assert_eq!(shake.offset_x_dip(true), 0.0);
    assert!(!shake.step(0.20, false));
    assert!(!shake.is_active());
    assert_eq!(shake.offset_x_dip(false), 0.0);

    fn view(stacked: &bool, _: &mut Cx<bool>) -> El {
        let theme = MacTheme::dark();
        col().w_full().h_full().center().child(
            MacAlert::new("Delete item?", "This action cannot be undone.")
                .key("alert-card")
                .no_shadow_margin()
                .layout(if *stacked {
                    AlertLayout::Stacked
                } else {
                    AlertLayout::SideBySide
                })
                .action(AlertAction::cancel("Cancel"))
                .action(AlertAction::destructive("Delete"))
                .build(&theme),
        )
    }

    let mut rt = Runtime::new(false, view, (400.0, 400.0), Env::new(true, 1.0));
    rt.frame(0.0);
    let (card_sbs, _) = rt.presented("alert-card").expect("sbs alert");
    let (b0, _) = rt.presented("mac-alert-btn-0").expect("btn0");
    let (b1, _) = rt.presented("mac-alert-btn-1").expect("btn1");
    assert!((card_sbs[2] - 260.0).abs() < 1.0);
    assert!(card_sbs[3] >= 152.0 - 1.0);
    assert!(
        (b0[1] - b1[1]).abs() < 1.0,
        "SideBySide buttons must align on same row"
    );
    assert!(
        (b0[3] - ALERT_BUTTON_SIDE_BY_SIDE_H_DIP).abs() < 1.0,
        "SideBySide buttons must be 32pt tall"
    );

    rt.update(|s, tx| {
        *s = true;
        tx.instant();
    });
    rt.frame(0.0);
    let (card_stk, _) = rt.presented("alert-card").expect("stk alert");
    let (sb0, _) = rt.presented("mac-alert-btn-0").expect("sbtn0");
    let (sb1, _) = rt.presented("mac-alert-btn-1").expect("sbtn1");
    assert!(card_stk[3] >= 216.0 - 1.0);
    assert!(
        (sb0[3] - ALERT_BUTTON_STACKED_H_DIP).abs() < 1.0,
        "Stacked buttons must be 28pt tall"
    );
    assert!(sb1[1] > sb0[1] + 20.0, "Stacked buttons must stack vertically");
}

#[test]
fn sheet_spring_and_save_dialog_button_width_invariants_hold() {
    let mut sheet = SheetMotionState::new(false, 12.0);
    assert_eq!(sheet.offset_y_dip(), -12.0);
    assert_eq!(sheet.opacity(), 0.0);
    assert!((sheet.scale(false) - SHEET_REVEAL_INITIAL_SCALE).abs() < 1e-4);
    assert_eq!(sheet.scale(true), 1.0);
    sheet.set_open(true, false);
    for _ in 0..120 {
        if !sheet.step(1.0 / 120.0, false) {
            break;
        }
    }
    assert!(sheet.is_settled());
    assert!((sheet.offset_y_dip() - 0.0).abs() < 1e-3);
    assert!((sheet.opacity() - 1.0).abs() < 1e-3);
    assert!((sheet.scale(false) - 1.0).abs() < 1e-3);

    // Nested secondary sheet depth step scales recessed parent to `0.96`.
    sheet.set_nested_depth(1);
    assert!((sheet.scale(false) - SHEET_NESTED_DEPTH_SCALE).abs() < 1e-4);
    assert_eq!(sheet.scale(true), 1.0);

    // Reduce motion snaps immediately.
    sheet.set_open(false, true);
    assert!(sheet.is_settled());
    assert_eq!(sheet.offset_y_dip(), -12.0);

    let metrics = save_dialog_button_metrics("Cancel", "Save Document As…", Some("Delete"));
    assert_eq!(metrics.cancel_width, metrics.save_width);
    assert!(metrics.delete_width.unwrap_or(0.0) < metrics.cancel_width);
    assert!((metrics.button_height - 24.0).abs() < 1e-3);
    assert!((metrics.button_radius - 6.0).abs() < 1e-3);
    assert!((metrics.button_padding_x - 16.0).abs() < 1e-3);

    fn dialog_view(large: &bool, _: &mut Cx<bool>) -> El {
        let theme = MacTheme::light();
        col().w_full().h_full().center().child(
            MacSaveDialog::new(if *large {
                SaveDialogSize::Large
            } else {
                SaveDialogSize::Small
            })
            .key("save-dlg")
            .no_shadow_margin()
            .save_label("Save Document")
            .cancel_label("Cancel")
            .delete_label("Delete")
            .build(&theme),
        )
    }

    let mut rt = Runtime::new(false, dialog_view, (1100.0, 600.0), Env::new(false, 1.0));
    rt.frame(0.0);
    let (dlg_sm, _) = rt.presented("save-dlg").expect("small dlg");
    assert_eq!((dlg_sm[2].round(), dlg_sm[3].round()), (390.0, 318.0));
    assert!(rt.presented("mac-save-dialog-tags-row").is_some());
    assert!(rt.presented("mac-save-dialog-format-row").is_some());

    let (del_r, _) = rt.presented("mac-save-dialog-delete").expect("del btn");
    let (can_r, _) = rt.presented("mac-save-dialog-cancel").expect("cancel btn");
    let (sav_r, _) = rt.presented("mac-save-dialog-save").expect("save btn");
    assert!(
        (can_r[2] - sav_r[2]).abs() < 1.0,
        "Cancel and Save must have equal width"
    );
    assert!(
        (can_r[3] - 24.0).abs() < 0.5,
        "Save Dialog action buttons must be 24pt tall"
    );
    assert!(del_r[2] < can_r[2], "Delete must hug its short label");

    rt.update(|l, tx| {
        *l = true;
        tx.instant();
    });
    rt.frame(0.0);
    let (dlg_lg, _) = rt.presented("save-dlg").expect("large dlg");
    assert_eq!((dlg_lg[2].round(), dlg_lg[3].round()), (1000.0, 448.0));
    assert!(rt.presented("mac-save-dialog-new-folder").is_some());
    let (sb_lg, _) = rt
        .presented("mac-save-dialog-split-sidebar")
        .expect("210pt split sidebar");
    assert!((sb_lg[2] - 210.0).abs() <= 0.5);

    // Verify MacSheet full-bleed `0pt` default padding (`SHEET_PADDING_DIP`) and overlay backdrop.
    fn sheet_view(_: &(), _: &mut Cx<()>) -> El {
        let theme = MacTheme::dark();
        let ms = SheetMotionState::new(true, 12.0);
        MacSheet::new()
            .key("mac-sheet")
            .title("Export Archive")
            .subtitle("Choose destination and compression format.")
            .width(420.0)
            .overlay(true)
            .no_shadow_margin()
            .motion_state(ms)
            .child(el().key("sheet-body-slot").w_full().h(60.0))
            .build(&theme)
    }

    let mut rt_sheet = Runtime::new((), sheet_view, (600.0, 400.0), Env::new(true, 1.5));
    rt_sheet.frame(0.0);
    let (sheet_rect, _) = rt_sheet.presented("mac-sheet").expect("sheet");
    let (slot_rect, _) = rt_sheet.presented("sheet-body-slot").expect("sheet slot");
    assert!((slot_rect[0] - (sheet_rect[0] + SHEET_PADDING_DIP)).abs() < 1.0);
    assert!((slot_rect[2] - (sheet_rect[2] - SHEET_PADDING_DIP * 2.0)).abs() < 1.0);
    assert!(rt_sheet.presented("mac-sheet-overlay").is_some());
}

#[test]
fn batch5_visual_qa_sheets_render_cleanly() {
    use crate::containers::{
        FormLeadingAccessory, FormTrailingAccessory, MacFormBadge, MacFormBadgeSize,
        MacFormRow, MacGroupBox, MacGroupedForm, MacSplitView, MacTable, MacTableCell,
        MacTableColumn, MacTableRow, mac_table_thumbnail_icon,
    };
    use crate::overlays::notification::{MacNotificationBanner, NotificationPresentation};
    use crate::overlays::shell_preview::{
        DockPreviewState, MacDockPreview, MacMenuBarPreview, MenuBarHeightMode,
        MenuBarPolarity,
    };
    use crate::tokens::colors::srgb_rgba;
    use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};

    let Ok(out_dir_raw) = std::env::var("MACOS_KIT_B5_QA_DIR") else {
        return;
    };
    let out_dir = std::path::PathBuf::from(out_dir_raw);
    let _ = std::fs::create_dir_all(&out_dir);

    let gpu = Gpu::test_headless().expect("headless GPU");
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let scale = 1.5_f32;

    let mut render_sheet =
        |filename: &str, w: f32, h: f32, dark: bool, view: fn(&(), &mut Cx<()>) -> El| {
            let mut rt = Runtime::new((), view, (w, h), Env::new(dark, scale));
            rt.frame(0.0);
            rt.frame(1.0 / 60.0);
            let pw = (w * scale).round() as u32;
            let ph = (h * scale).round() as u32;
            let target = Offscreen::new(&gpu.device, pw, ph);
            macos_optical::render_runtime_to_offscreen(
                &mut renderer,
                &gpu.device,
                &gpu.queue,
                &target,
                &mut rt,
            );
            let rgba = target.read(&gpu.device);
            assert!(
                rgba.as_chunks::<4>().0.iter().any(|px| px[3] > 200),
                "{filename} must render visible pixels"
            );
            let path = out_dir.join(filename);
            let file = std::fs::File::create(&path).expect("create QA png");
            let mut enc = png::Encoder::new(std::io::BufWriter::new(file), pw, ph);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut writer = enc.write_header().expect("png header");
            writer.write_image_data(&rgba).expect("png data");
        };

    // Sheet 1: Light `#F8F7F4` — SaveDialog Small + Large + Alert (SideBySide + 64x64 Icon)
    // + Notification (56pt / 72pt + 32x32 thumb + clipped 312x68 stack) + MenuBar PROLED + Dock 55pt
    fn sheet1_light(_: &(), _: &mut Cx<()>) -> El {
        let theme = MacTheme::light();
        let top_row = row()
            .w_full()
            .gap(20.0)
            .items_start()
            .child(
                MacAlert::new("Archive Workspace?", "All build artifacts remain safely cached on disk.")
                    .layout(AlertLayout::SideBySide)
                    .no_shadow_margin()
                    .action(AlertAction::cancel("Cancel"))
                    .action(AlertAction::primary("Archive"))
                    .build(&theme),
            )
            .child(
                MacAlert::new("Force Quit App?", "Unsaved document changes may be lost.")
                    .icon(&MacIcon::EXCLAMATION_TRIANGLE)
                    .layout(AlertLayout::Stacked)
                    .no_shadow_margin()
                    .action(AlertAction::destructive("Force Quit"))
                    .action(AlertAction::cancel("Cancel"))
                    .build(&theme),
            )
            .child(
                MacSaveDialog::new(SaveDialogSize::Small)
                    .title("Save Report")
                    .filename("Quarterly.rtf")
                    .tags("Finance")
                    .delete_label("Delete")
                    .no_shadow_margin()
                    .build(&theme),
            )
            .child(
                col()
                    .gap(14.0)
                    .child(
                        MacNotificationBanner::new("Build OK", "0 warnings.")
                            .timestamp("now")
                            .build(&theme),
                    )
                    .child(
                        MacNotificationBanner::new(
                            "Snapshots Ready",
                            "Light, Dark and Split captures finished cleanly at 1.5x DPI.",
                        )
                        .timestamp("2m ago")
                        .attachment_thumbnail(&MacIcon::SPARKLES, MacAccent::Purple)
                        .presentation(NotificationPresentation::Stack { count: 3 })
                        .build(&theme),
                    ),
            );

        let shell_row = col()
            .w_full()
            .gap(12.0)
            .child(
                el().w_full()
                    .h(45.0)
                    .radius(10.0)
                    .continuous_corners()
                    .clip_rounded(10.0)
                    .linear_gradient(
                        1.57,
                        [
                            (0.0, srgb_rgba(24, 52, 118, 1.0)),
                            (1.0, srgb_rgba(88, 36, 128, 1.0)),
                        ],
                    )
                    .child(
                        MacMenuBarPreview::new()
                            .height_mode(MenuBarHeightMode::Notch45)
                            .polarity(MenuBarPolarity::OverDark)
                            .active_item(Some(1))
                            .build(&theme),
                    ),
            )
            .child(
                row()
                    .w_full()
                    .justify_center()
                    .child(
                        MacDockPreview::new(DockPreviewState::default())
                            .hovered_slot(Some(2))
                            .build(&theme),
                    ),
            );

        col()
            .w_full()
            .h_full()
            .padding(24.0)
            .gap(20.0)
            .fill(srgb_rgba(248, 247, 244, 1.0))
            .child(top_row)
            .child(
                MacSaveDialog::new(SaveDialogSize::Large)
                    .filename("DesignSystem.fig")
                    .tags("Tahoe")
                    .delete_label("Delete")
                    .no_shadow_margin()
                    .build(&theme),
            )
            .child(shell_row)
    }

    // Sheet 2: Dark + Split — MacSplitView, MacTable (28pt + Sticky Hard + GroupTitle + Blank),
    // MacGroupedForm + MacGroupBox, and Dark SaveDialog Large
    fn sheet2_dark(_: &(), _: &mut Cx<()>) -> El {
        let theme = MacTheme::dark();
        let rt_theme = MacTheme::dark().with_reduce_transparency(true);

        let table = MacTable::new()
            .sticky_header_edge(true)
            .column(MacTableColumn::new("name", "Name").flex(1.6).sortable(true))
            .column(MacTableColumn::new("kind", "Kind").width(110.0))
            .column(MacTableColumn::new("size", "Size").width(82.0).align(Align::End))
            .sort("name", SortDirection::Ascending)
            .group_title("Today")
            .row(
                MacTableRow::new(
                    "qa-r0",
                    vec![
                        MacTableCell::text("split_view.rs"),
                        MacTableCell::text("Rust Source"),
                        MacTableCell::tabular("14.2 KB"),
                    ],
                )
                .thumbnail(mac_table_thumbnail_icon(&MacIcon::DOC, theme.accent_color(), &theme))
                .selected(true),
            )
            .row(
                MacTableRow::new(
                    "qa-r1",
                    vec![
                        MacTableCell::text("list_table.rs"),
                        MacTableCell::text("Rust Source"),
                        MacTableCell::tabular("32.8 KB"),
                    ],
                )
                .thumbnail(mac_table_thumbnail_icon(&MacIcon::DOC, theme.palette().label_secondary, &theme)),
            )
            .min_visible_rows(5)
            .build(&theme);

        let form = MacGroupedForm::new()
            .header("General Settings")
            .row(
                MacFormRow::new("Wi-Fi")
                    .subtitle("Tahoe-5G")
                    .badge(MacFormBadge::new(&MacIcon::WIFI, MacAccent::Blue.color(true, false)))
                    .trailing_accessory(FormTrailingAccessory::DetailWithChevron("Connected".into())),
            )
            .row(
                MacFormRow::new("Security")
                    .leading_accessory(FormLeadingAccessory::DisclosureWithSmallIcon {
                        expanded: true,
                        badge: MacFormBadge::new(&MacIcon::LOCK, MacAccent::Green.color(true, false))
                            .size(MacFormBadgeSize::Small),
                    })
                    .trailing_accessory(FormTrailingAccessory::DetailWithInfo("Active".into())),
            )
            .build(&theme);

        let gbox = MacGroupBox::new()
            .title("Storage (0.015 Fill · Zero Border)")
            .child(
                text("Official Group Box recess without harsh wireframe outlines.")
                    .font(MacTypography::style(MacTextRole::Footnote, false))
                    .color(theme.palette().label_secondary),
            )
            .build(&theme);

        let split = MacSplitView::new()
            .size(640.0, 240.0)
            .corner_radius(14.0)
            .sidebar(
                col()
                    .w_full()
                    .h_full()
                    .padding(14.0)
                    .gap(6.0)
                    .child(
                        text("240pt Dual-Blur Sidebar")
                            .font(MacTypography::style(MacTextRole::Headline, false))
                            .color(theme.palette().label_primary),
                    ),
            )
            .content(
                col()
                    .w_full()
                    .h_full()
                    .padding(16.0)
                    .child(table),
            )
            .build(&theme);

        let split_rt = MacSplitView::new()
            .size(460.0, 150.0)
            .corner_radius(14.0)
            .sidebar(
                col()
                    .padding(12.0)
                    .child(
                        text("Reduce Transparency (>=0.96 Matte)")
                            .font(MacTypography::style(MacTextRole::Subheadline, true))
                            .color(rt_theme.palette().label_primary),
                    ),
            )
            .content(
                col()
                    .padding(12.0)
                    .child(
                        MacNotificationBanner::new("Opaque Fallback", "Zero GPU blur passes.")
                            .build(&rt_theme),
                    ),
            )
            .build(&rt_theme);

        col()
            .w_full()
            .h_full()
            .padding(24.0)
            .gap(20.0)
            .linear_gradient(
                1.57,
                [
                    (0.0, srgb_rgba(16, 22, 42, 1.0)),
                    (1.0, srgb_rgba(24, 18, 44, 1.0)),
                ],
            )
            .child(
                row()
                    .w_full()
                    .gap(20.0)
                    .items_start()
                    .child(split)
                    .child(col().w(360.0).gap(12.0).child(form).child(gbox)),
            )
            .child(
                row()
                    .w_full()
                    .gap(20.0)
                    .items_start()
                    .child(
                        MacSaveDialog::new(SaveDialogSize::Large)
                            .filename("Release.dmg")
                            .delete_label("Delete")
                            .no_shadow_margin()
                            .build(&theme),
                    ),
            )
            .child(split_rt)
    }

    render_sheet("batch5_sheet1_light.png", 1360.0, 1020.0, false, sheet1_light);
    render_sheet("batch5_sheet2_dark.png", 1080.0, 960.0, true, sheet2_dark);
}

#[test]
fn alert_56px_icon_sheet_flush_titlebar_and_frame0_materialization_hold() {
    use crate::overlay_host::{DualPlaneOverlayHost, OVERLAY_PANEL_ENTER_ALPHA};

    assert!((ALERT_ICON_SIZE_DIP - 56.0).abs() < 1e-4);
    assert!((SHEET_MODAL_OVERLAY_ALPHA - 0.28).abs() < 1e-4);

    const TITLEBAR_H: f32 = 46.0;

    fn view(mode: &u8, _: &mut Cx<u8>) -> El {
        let theme = MacTheme::dark();
        let mut host = DualPlaneOverlayHost::new(TITLEBAR_H);
        match *mode {
            1 => {
                let alert = MacAlert::new("Save Changes?", "Unsaved edits will be lost.")
                    .key("f0-alert")
                    .key_prefix("f0-alert")
                    .icon(&MacIcon::SPARKLES)
                    .action(AlertAction::primary("Save"))
                    .action(AlertAction::cancel("Cancel"))
                    .build(&theme);
                host.push_dialog_modal(
                    el().w_full()
                        .h_full()
                        .center()
                        .transition(Transition::none())
                        .motion(Spring::NONE)
                        .child(alert),
                );
            }
            2 => {
                let sheet = MacSheet::new()
                    .key("f0-sheet")
                    .title("Export Settings")
                    .width(420.0)
                    .content_padding(20.0)
                    .overlay(true)
                    .build(&theme);
                host.push_content_modal(sheet);
            }
            3 => {
                let dlg = MacSaveDialog::new(SaveDialogSize::Small)
                    .key("f0-save")
                    .overlay(true)
                    .build(&theme);
                host.push_dialog_modal(dlg);
            }
            _ => {}
        }
        el().w_full()
            .h_full()
            .child(
                el().key("next-btn")
                    .size(80.0, 28.0)
                    .on_press(|m: &mut u8| *m = (*m + 1) % 4),
            )
            .children(host.build_layers())
    }

    let mut rt = Runtime::new(0u8, view, (900.0, 640.0), Env::new(true, 1.5));
    rt.frame(0.0);

    // Mode 1: MacAlert on Frame 0 after animated click
    rt.pointer_down(20.0, 14.0);
    rt.pointer_up(20.0, 14.0);
    rt.frame(1.0 / 60.0);
    let (alert_r0, alert_op) = rt.presented("f0-alert").expect("alert mounted on Frame 0");
    assert!(
        alert_op >= OVERLAY_PANEL_ENTER_ALPHA - 0.001,
        "MacAlert must open at locked 1.0 opacity on Frame 0, got {alert_op}"
    );
    assert!(
        alert_r0[2] >= 260.0 * crate::overlay_host::OVERLAY_PANEL_ENTER_SCALE - 1.0
            && alert_r0[2] <= 260.0 + 1.0,
        "MacAlert Frame 0 micro-scale width must stay in [249, 261], got {}",
        alert_r0[2]
    );
    // Settle the 110ms entrance and verify exact 260 DIP width, 56x56 icon, and Cancel-left/Primary-right order.
    rt.frame(0.25);
    let (alert_r, alert_settled_op) = rt.presented("f0-alert").expect("alert settled");
    let (icon_r, _) = rt
        .presented("f0-alert-icon-badge")
        .expect("56x56 icon badge");
    let (b0, _) = rt.presented("f0-alert-btn-0").expect("left cancel btn");
    let (b1, _) = rt.presented("f0-alert-btn-1").expect("right primary btn");
    assert!(alert_settled_op >= 0.999);
    assert!(
        (alert_r[2] - 260.0).abs() < 1.0,
        "Settled MacAlert width must be 260 DIP, got {}",
        alert_r[2]
    );
    assert!(
        (icon_r[2] - 56.0).abs() < 0.5 && (icon_r[3] - 56.0).abs() < 0.5,
        "MacAlert icon badge must be 56x56 DIP, got {icon_r:?}"
    );
    assert!(
        b0[0] < b1[0],
        "MacAlert must place Cancel on left and Primary on right"
    );

    // Mode 2: MacSheet on Frame 0 — flush with y == titlebar_height (46.0), opacity == 1.0
    rt.pointer_down(20.0, 14.0);
    rt.pointer_up(20.0, 14.0);
    rt.frame(0.25 + 1.0 / 60.0);
    let (plane_a, plane_op) = rt
        .presented("macos-overlay-content-modal")
        .expect("Plane A ContentModalLayer");
    let (sheet_r, sheet_op) = rt.presented("f0-sheet").expect("sheet mounted on Frame 0");
    assert!(plane_op >= 0.999);
    assert!(
        (plane_a[1] - TITLEBAR_H).abs() < 0.5,
        "Plane A scrim must start strictly at titlebar_height={TITLEBAR_H}, got {plane_a:?}"
    );
    assert!(
        sheet_op >= OVERLAY_PANEL_ENTER_ALPHA - 0.001,
        "MacSheet must open at locked 1.0 opacity on Frame 0, got {sheet_op}"
    );
    assert!(
        sheet_r[1] <= TITLEBAR_H + 1.0,
        "MacSheet must slide down flush from titlebar_height={TITLEBAR_H}, got y={}",
        sheet_r[1]
    );
    rt.frame(0.55);
    let (sheet_settled_r, sheet_settled_op) = rt.presented("f0-sheet").expect("sheet settled");
    assert!(sheet_settled_op >= 0.999);
    assert!(
        (sheet_settled_r[1] - TITLEBAR_H).abs() < 0.5,
        "Settled MacSheet top must sit flush at titlebar_height={TITLEBAR_H}, got y={}",
        sheet_settled_r[1]
    );

    // Mode 3: MacSaveDialog on Frame 0 — opacity == 1.0
    rt.pointer_down(20.0, 14.0);
    rt.pointer_up(20.0, 14.0);
    rt.frame(0.55 + 1.0 / 60.0);
    let (_, save_op) = rt
        .presented("f0-save")
        .expect("SaveDialog mounted on Frame 0");
    assert!(
        save_op >= OVERLAY_PANEL_ENTER_ALPHA - 0.001,
        "MacSaveDialog must open at locked 1.0 opacity on Frame 0, got {save_op}"
    );
    rt.frame(0.85);
    let (_, save_settled_op) = rt.presented("f0-save").expect("SaveDialog settled");
    assert!(save_settled_op >= 0.999);
}

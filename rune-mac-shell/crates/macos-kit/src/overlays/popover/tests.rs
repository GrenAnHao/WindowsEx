use super::*;
use crate::motion::REDUCE_MOTION_MAX_FADE_MS;
use rune::{Cx, Env, Runtime};

#[test]
fn popover_all_12_cartouche_directions_and_reduce_motion_match_spec() {
    assert_eq!(PopoverEdge::ALL_12_PLACEMENTS.len(), 12);
    assert_eq!(PopoverEdge::Top.origin_unit(), [0.5, 0.0]);
    assert_eq!(PopoverEdge::Bottom.origin_unit(), [0.5, 1.0]);
    assert_eq!(PopoverEdge::Leading.origin_unit(), [0.0, 0.5]);
    assert_eq!(PopoverEdge::Trailing.origin_unit(), [1.0, 0.5]);

    // Centered 46×10.5 variants (`corner_anchored = false`, `offset = 0.0`).
    for edge in PopoverEdge::ALL {
        let c = edge.cartouche_spec(PopoverArrowAlignment::Center, 200.0, 200.0, None);
        assert_eq!(c.edge, edge.cartouche_edge_index());
        assert_eq!(c.offset, 0.0);
        assert!(!c.corner_anchored);
    }

    // Safe-inset Start/End variants (`min_edge_inset = 25 + 11 + 5 + 2 = 43.0pt`;
    // `200×200` -> `offset = ±(100 - 43) = ±57.0`, `corner_anchored = true`).
    let bt = PopoverEdge::Bottom.cartouche_spec(PopoverArrowAlignment::End, 200.0, 200.0, None);
    assert_eq!(bt.edge, 1);
    assert!(bt.corner_anchored);
    assert!((bt.offset - 57.0).abs() < 1e-4);

    let tl = PopoverEdge::Top.cartouche_spec(PopoverArrowAlignment::Start, 200.0, 200.0, None);
    assert_eq!(tl.edge, 0);
    assert!(tl.corner_anchored);
    assert!((tl.offset + 57.0).abs() < 1e-4);

    // Short edge (`80pt <= 2 * 43pt`) gracefully clamps `safe_inset = edge_len * 0.5` -> `offset = 0.0`.
    let compact = PopoverEdge::Leading.cartouche_spec(PopoverArrowAlignment::Start, 200.0, 80.0, None);
    assert_eq!(compact.offset, 0.0);

    // Arrow-tip anchored reveal uses `0.88` scale (`interactions.md` §2.4).
    let aligned = PopoverMotionMetrics::resolve_with_alignment(
        PopoverEdge::Top,
        PopoverArrowAlignment::Start,
        true,
        false,
    );
    assert_eq!(aligned.origin, [0.15, 0.0]);
    assert_eq!(aligned.initial_scale, POPOVER_REVEAL_INITIAL_SCALE);

    // Backward-compatible `resolve` keeps WWDC25 constants.
    let normal = PopoverMotionMetrics::resolve(PopoverEdge::Bottom, false);
    assert_eq!(normal.initial_scale, PANEL_POP_INITIAL_SCALE);
    assert_eq!(normal.container_spring, SPRING_PANEL_POP);
    assert!((normal.content_anim.delay - POPOVER_CONTENT_OPEN_DELAY_SECS).abs() < 1e-6);

    let reduced = PopoverMotionMetrics::resolve(PopoverEdge::Bottom, true);
    assert_eq!(reduced.initial_scale, 1.0);
    assert_eq!(reduced.container_spring, Spring::NONE);
    assert!(
        reduced.container_opacity_spring.duration * 1000.0
            <= REDUCE_MOTION_MAX_FADE_MS as f32 + 1e-3
    );
    assert_eq!(reduced.content_anim, Anim::INSTANT);
}

#[test]
fn popover_builds_with_20pt_radius_union_cartouche_and_shadow_wrapper() {
    fn view(_: &(), _: &mut Cx<()>) -> El {
        let theme = MacTheme::light();
        MacPopover::new()
            .key("inspector-popover")
            .title("Inspector")
            .width(260.0)
            .edge(PopoverEdge::Leading)
            .arrow_alignment(PopoverArrowAlignment::Start)
            .show_arrow(true)
            .shadow_margin(POPOVER_SHADOW_MARGIN_DIP)
            .child(text("Popover details"))
            .build(&theme)
    }

    let mut rt = Runtime::new((), view, (420.0, 320.0), Env::new(false, 1.5));
    rt.frame(0.0);
    let (card_rect, _) = rt.presented("inspector-popover").expect("popover card");
    let (content_rect, _) = rt.presented("mac-popover-content").expect("popover content");
    assert!((card_rect[2] - 260.0).abs() < 1.0);
    assert!((card_rect[0] - POPOVER_SHADOW_MARGIN_DIP).abs() < 1.0);
    assert!((card_rect[1] - POPOVER_SHADOW_MARGIN_DIP).abs() < 1.0);
    assert_eq!(content_rect[0], card_rect[0]);
    // Confirm detached legacy flat SVG caret element is completely gone.
    assert!(rt.presented("mac-popover-caret").is_none());
}

#[test]
fn popover_opens_at_precomposited_frame0_opacity_without_wireframe_ghost() {
    use crate::overlay_host::OVERLAY_PANEL_ENTER_ALPHA;

    fn view(open: &bool, _: &mut Cx<bool>) -> El {
        let theme = MacTheme::dark();
        let mut root = rune::el().w_full().h_full().child(
            rune::el()
                .key("open-pop-btn")
                .size(80.0, 28.0)
                .on_press(|o: &mut bool| *o = true),
        );
        if *open {
            root = root.child(
                MacPopover::new()
                    .key("live-pop-card")
                    .title("Display & Appearance")
                    .edge(PopoverEdge::Top)
                    .arrow_alignment(PopoverArrowAlignment::Center)
                    .show_arrow(true)
                    .no_shadow_margin()
                    .width(260.0)
                    .child(text("Popover body"))
                    .build(&theme),
            );
        }
        root
    }

    let mut rt = Runtime::new(false, view, (420.0, 320.0), Env::new(true, 1.5));
    rt.frame(0.0);
    rt.pointer_down(24.0, 14.0);
    rt.pointer_up(24.0, 14.0);
    rt.frame(1.0 / 60.0);
    let (_, card_op) = rt
        .presented("live-pop-card")
        .expect("popover mounted on Frame 0");
    let (_, content_op) = rt
        .presented("mac-popover-content")
        .expect("popover content mounted on Frame 0");
    assert!(
        card_op >= OVERLAY_PANEL_ENTER_ALPHA - 0.001,
        "MacPopover must open at locked 1.0 opacity on Frame 0, got {card_op}"
    );
    assert!(
        (content_op - card_op).abs() < 1e-3,
        "MacPopover inner content must track whole-layer opacity without child fade lag on Frame 0 (card={card_op}, content={content_op})"
    );
    // Settle the 110ms entrance and verify full 1.0 opacity.
    rt.frame(0.25);
    let (_, settled_card_op) = rt.presented("live-pop-card").expect("popover settled");
    let (_, settled_content_op) = rt
        .presented("mac-popover-content")
        .expect("popover content settled");
    assert!(settled_card_op >= 0.999 && settled_content_op >= 0.999);
}

#[test]
fn floating_overlays_emit_unclipped_soft_shadows_in_offscreen_render() {
    use crate::icons::MacIcon;
    use crate::overlays::{
        AlertAction, MacAlert, MacMenu, MacMenuItem, MacMiniHud, MacNotificationBanner,
        MacSaveDialog, MacSheet, NotificationPresentation, SaveDialogSize,
    };
    use rune::el;
    use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};

    let Some(gpu) = Gpu::test_headless() else {
        eprintln!("macos-kit popover GPU test: skipping (no headless adapter)");
        return;
    };
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let scale = 1.5_f32;
    let margin = POPOVER_SHADOW_MARGIN_DIP;

    fn measure(
        theme: &MacTheme,
        scale: f32,
        build: fn(&MacTheme, &mut Cx<MacTheme>) -> El,
    ) -> (f32, f32) {
        let mut rt = Runtime::new(*theme, build, (1280.0, 960.0), Env::new(theme.dark, scale));
        rt.set_transparent(true);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        let r = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("ov-probe-box"))
            .expect("ov-probe-box")
            .rect;
        (r[2].ceil(), r[3].ceil())
    }

    fn render_probe(
        gpu: &Gpu,
        renderer: &mut Renderer,
        theme: &MacTheme,
        scale: f32,
        sz: (f32, f32),
        build: fn(&MacTheme, &mut Cx<MacTheme>) -> El,
    ) -> (u32, u32, Vec<u8>) {
        let mut rt = Runtime::new(*theme, build, sz, Env::new(theme.dark, scale));
        rt.set_transparent(true);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        let pw = (sz.0 * scale).round() as u32;
        let ph = (sz.1 * scale).round() as u32;
        let target = Offscreen::new(&gpu.device, pw, ph);
        macos_optical::render_runtime_to_offscreen(
            renderer,
            &gpu.device,
            &gpu.queue,
            &target,
            &mut rt,
        );
        (pw, ph, target.read(&gpu.device))
    }

    fn v_popover(th: &MacTheme, _: &mut Cx<MacTheme>) -> El {
        col().w_full().h_full().items_start().child(
            el().key("ov-probe-box").child(
                MacPopover::new()
                    .size(220.0, 140.0)
                    .shadow_margin(POPOVER_SHADOW_MARGIN_DIP)
                    .title("Probe Popover")
                    .build(th),
            ),
        )
    }
    fn v_menu(th: &MacTheme, _: &mut Cx<MacTheme>) -> El {
        col().w_full().h_full().items_start().child(
            el().key("ov-probe-box").child(
                MacMenu::new()
                    .width(210.0)
                    .shadow_margin(POPOVER_SHADOW_MARGIN_DIP)
                    .item(MacMenuItem::new("a", "Open").shortcut("⌘O"))
                    .item(MacMenuItem::new("b", "Save").shortcut("⌘S"))
                    .build(th),
            ),
        )
    }
    fn v_alert(th: &MacTheme, _: &mut Cx<MacTheme>) -> El {
        col().w_full().h_full().items_start().child(
            el().key("ov-probe-box").child(
                MacAlert::new("Probe Alert", "Shadow check.")
                    .overlay(false)
                    .shadow_margin(POPOVER_SHADOW_MARGIN_DIP)
                    .action(AlertAction::cancel("Cancel"))
                    .action(AlertAction::primary("OK"))
                    .build(th),
            ),
        )
    }
    fn v_sheet(th: &MacTheme, _: &mut Cx<MacTheme>) -> El {
        col().w_full().h_full().items_start().child(
            el().key("ov-probe-box").child(
                MacSheet::new()
                    .title("Probe Sheet")
                    .width(260.0)
                    .height(140.0)
                    .overlay(false)
                    .shadow_margin(POPOVER_SHADOW_MARGIN_DIP)
                    .build(th),
            ),
        )
    }
    fn v_save(th: &MacTheme, _: &mut Cx<MacTheme>) -> El {
        col().w_full().h_full().items_start().child(
            el().key("ov-probe-box").child(
                MacSaveDialog::new(SaveDialogSize::Small)
                    .overlay(false)
                    .shadow_margin(POPOVER_SHADOW_MARGIN_DIP)
                    .build(th),
            ),
        )
    }
    fn v_notif(th: &MacTheme, _: &mut Cx<MacTheme>) -> El {
        col().w_full().h_full().items_start().child(
            el().key("ov-probe-box").child(
                MacNotificationBanner::new("Notice", "Shadow check.")
                    .app_icon(&MacIcon::BELL, crate::tokens::MacAccent::Blue)
                    .presentation(NotificationPresentation::Single)
                    .shadow_margin(POPOVER_SHADOW_MARGIN_DIP)
                    .build(th),
            ),
        )
    }
    fn v_hud(th: &MacTheme, _: &mut Cx<MacTheme>) -> El {
        col().w_full().h_full().items_start().child(
            el().key("ov-probe-box").child(
                MacMiniHud::volume(68, false)
                    .shadow_margin(POPOVER_SHADOW_MARGIN_DIP)
                    .build(th),
            ),
        )
    }

    let mut failures = Vec::new();
    for theme in [
        MacTheme::dark().with_dpi_scale(scale),
        MacTheme::light().with_dpi_scale(scale),
    ] {
        for (name, view, is_panel) in [
            ("MacPopover", v_popover as fn(&MacTheme, &mut Cx<MacTheme>) -> El, false),
            ("MacMenu", v_menu, false),
            ("MacAlert", v_alert, true),
            ("MacSheet", v_sheet, true),
            ("MacSaveDialog", v_save, true),
            ("MacNotification", v_notif, false),
            ("MacMiniHud", v_hud, false),
        ] {
            let sz = measure(&theme, scale, view);
            let card_w = sz.0 - margin * 2.0;
            let card_h = sz.1 - margin * 2.0;
            let (pw, ph, px) = render_probe(&gpu, &mut renderer, &theme, scale, sz, view);
            let sample = |x_dip: f32, y_dip: f32| -> u8 {
                let x = (x_dip * scale).round().clamp(0.0, (pw - 1) as f32) as usize;
                let y = (y_dip * scale).round().clamp(0.0, (ph - 1) as f32) as usize;
                px[(y * pw as usize + x) * 4 + 3]
            };
            let mid_x = margin + card_w * 0.5;
            let mid_y = margin + card_h * 0.5;
            let l2 = sample(margin - 2.0, mid_y);
            let l10 = sample(margin - 10.0, mid_y);
            let l22 = sample(margin - 22.0, mid_y);
            let r2 = sample(margin + card_w + 2.0, mid_y);
            let r10 = sample(margin + card_w + 10.0, mid_y);
            let r22 = sample(margin + card_w + 22.0, mid_y);
            let t6 = sample(mid_x, margin - 6.0);
            let t8 = sample(mid_x, margin - 8.0);
            let t18 = sample(mid_x, margin - 18.0);
            let b2 = sample(mid_x, margin + card_h + 2.0);
            let b6 = sample(mid_x, margin + card_h + 6.0);
            let b12 = sample(mid_x, margin + card_h + 12.0);
            let b24 = sample(mid_x, margin + card_h + 24.0);
            let mut border_bad = false;
            for x in 0..pw as usize {
                if px[x * 4 + 3] != 0 || px[((ph as usize - 1) * pw as usize + x) * 4 + 3] != 0 {
                    border_bad = true;
                    break;
                }
            }
            for y in 0..ph as usize {
                if px[(y * pw as usize) * 4 + 3] != 0 || px[(y * pw as usize + pw as usize - 1) * 4 + 3] != 0 {
                    border_bad = true;
                    break;
                }
            }
            if border_bad {
                failures.push(format!("{name} dark={}: perimeter alpha != 0", theme.dark));
            }
            if is_panel {
                let l12 = sample(margin - 12.0, mid_y);
                let l28 = sample(margin - 28.0, mid_y);
                let b14 = sample(mid_x, margin + card_h + 14.0);
                let b30 = sample(mid_x, margin + card_h + 30.0);
                if !(l2 >= l12 && l12 > l28 && l28 <= 8) {
                    failures.push(format!(
                        "{name} dark={}: panel left decay d2={l2} d12={l12} d28={l28}",
                        theme.dark
                    ));
                }
                if !(b2 > b14 && b14 > b30 && b30 <= 8 && b14 >= t6) {
                    failures.push(format!(
                        "{name} dark={}: panel bottom decay b2={b2} b14={b14} b30={b30} t6={t6}",
                        theme.dark
                    ));
                }
            } else {
                if !(l2 > l10 && l10 > l22 && l22 <= 10) {
                    failures.push(format!(
                        "{name} dark={}: left decay d2={l2} d10={l10} d22={l22}",
                        theme.dark
                    ));
                }
                if !(r2 > r10 && r10 > r22 && r22 <= 10) {
                    failures.push(format!(
                        "{name} dark={}: right decay d2={r2} d10={r10} d22={r22}",
                        theme.dark
                    ));
                }
                if !(t8 <= 16 && t18 <= 4) {
                    failures.push(format!(
                        "{name} dark={}: top smear t8={t8} t18={t18}",
                        theme.dark
                    ));
                }
                if !(b2 > b12 && b12 > b24 && b6 > t6) {
                    failures.push(format!(
                        "{name} dark={}: bottom b2={b2} b6={b6} b12={b12} b24={b24} t6={t6}",
                        theme.dark
                    ));
                }
            }
        }
    }
    assert!(failures.is_empty(), "Shadow probe failures:\n{}", failures.join("\n"));
}

#[test]
fn batch4_visual_qa_sheets_render_cleanly() {
    use std::fs::File;
    use std::io::BufWriter;
    use std::path::PathBuf;

    use crate::chrome::sidebar::{
        MacSidebar, MacSidebarItem, MacSidebarSection, SidebarRowDensity,
    };
    use crate::chrome::window::{
        MacToolbar, MacToolbarGroup, MacToolbarPopUp, MacToolbarPullDown, MacToolbarSearch,
        MacTrafficLights, MacUtilityPanel, MacUtilityPanelTabBar, MacWindowChrome,
        TrafficLightSize, WindowChromeConfig, mac_toolbar_glass_button, mac_toolbar_separator,
    };
    use crate::controls::button::{ButtonRole, MacArrowButton, MacButton, MacToggleButton};
    use crate::controls::popup::{MacPopUpButton, MacPullDownButton};
    use crate::controls::segmented::MacSegmentedControl;
    use crate::icons::MacIcon;
    use crate::overlays::menu::{MacMenu, MacMenuItem};
    use crate::overlays::tooltip::MacTooltip;
    use crate::theme::{ControlState, SurfaceContext};
    use crate::tokens::sizes::ControlSize;
    use crate::tokens::srgb_hex;
    use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};
    use rune::el;

    let Ok(out_dir_raw) = std::env::var("MACOS_KIT_B4_QA_DIR") else {
        return;
    };
    let out_dir = PathBuf::from(out_dir_raw);
    std::fs::create_dir_all(&out_dir).expect("create MACOS_KIT_B4_QA_DIR");

    let Some(gpu) = Gpu::test_headless() else {
        eprintln!("macos-kit popover GPU test: skipping (no headless adapter)");
        return;
    };
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let scale = 1.5_f32;

    let mut render_sheet =
        |name: &str, w: f32, h: f32, dark: bool, build: fn(&(), &mut Cx<()>) -> El| {
            let mut rt = Runtime::new((), build, (w, h), Env::new(dark, scale));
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
            assert!(rgba.iter().any(|&b| b != 0), "{name}: empty render");

            let path = out_dir.join(name);
            let file = File::create(&path).expect("create sheet png");
            let mut enc = png::Encoder::new(BufWriter::new(file), pw, ph);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut writer = enc.write_header().expect("png header");
            writer.write_image_data(&rgba).expect("png data");
        };

    fn build_controls_overlays_column(theme: &MacTheme) -> El {
        let over_glass_theme = MacTheme {
            context: SurfaceContext::OverGlass,
            ..*theme
        };
        let bg = if theme.dark {
            srgb_hex(0x16171C, 1.0)
        } else {
            srgb_hex(0xF8F7F4, 1.0)
        };
        let stripe_hexes: [u32; 5] = if theme.dark {
            [0x1D3557, 0x3B2F63, 0x1E4D4B, 0x4A2545, 0x263859]
        } else {
            [0x93C5FD, 0xC4B5FD, 0x99F6E4, 0xFBCFE8, 0xFDE68A]
        };
        let mut stripes = row().w_full().h_full();
        for hex in stripe_hexes {
            stripes = stripes.child(el().grow(1.0).h_full().fill(srgb_hex(hex, 1.0)));
        }

        let btn_row = row()
            .gap(10.0)
            .center_y()
            .child(MacButton::new("Default").build(theme))
            .child(
                MacButton::new("Prominent")
                    .role(ButtonRole::Prominent)
                    .build(theme),
            )
            .child(
                MacButton::new("Destructive")
                    .role(ButtonRole::Destructive)
                    .build(theme),
            )
            .child(
                MacButton::new("Borderless")
                    .role(ButtonRole::Borderless)
                    .state(ControlState::Hover)
                    .build(theme),
            )
            .child(
                MacButton::new("Disabled")
                    .role(ButtonRole::Borderless)
                    .state(ControlState::Disabled)
                    .build(theme),
            )
            .child(
                MacButton::new("Glass")
                    .role(ButtonRole::Glass)
                    .build(theme),
            )
            .child(MacToggleButton::new("Toggle", true).build(theme))
            .child(MacArrowButton::up_down().build(theme));

        let seg_row = row()
            .gap(12.0)
            .center_y()
            .child(MacSegmentedControl::new(&["Day", "Week", "Month"], Some(1)).build(theme))
            .child(
                MacSegmentedControl::new(&["One", "Two", "Three"], Some(0))
                    .window_active(false)
                    .build(theme),
            )
            .child(
                MacSegmentedControl::new(&["Glass A", "Glass B", "Glass C"], Some(1))
                    .build(&over_glass_theme),
            );

        let popup_row = row()
            .gap(12.0)
            .center_y()
            .child(
                MacPopUpButton::new("qa-pop-1", &["Item One", "Item Two", "Item Three"], Some(0))
                    .size(ControlSize::Medium)
                    .build(theme),
            )
            .child(
                MacPopUpButton::chevron_only("qa-pop-2", &["Compact A", "Compact B"], Some(0))
                    .size(ControlSize::Medium)
                    .build(theme),
            )
            .child(
                MacPullDownButton::new(
                    "qa-pd-1",
                    "Actions",
                    &["New", "Duplicate", "Delete"],
                )
                .size(ControlSize::Medium)
                .build(theme),
            )
            .child(MacTooltip::new("Sharp 0px Ultrathick Tooltip").build(theme));

        let menu_el = MacMenu::new()
            .width(210.0)
            .shadow_margin(24.0)
            .header("SECTION HEADER")
            .item(
                MacMenuItem::new("m-check", "Checked + Icon")
                    .checked(true)
                    .icon(&MacIcon::STAR)
                    .shortcut("⌘⇧S"),
            )
            .item(
                MacMenuItem::new("m-key", "Hover + Key Active")
                    .icon(&MacIcon::SPARKLES)
                    .shortcut("⌘K")
                    .key_selected(true),
            )
            .separator()
            .item(
                MacMenuItem::new("m-sub", "Submenu Item")
                    .icon(&MacIcon::FOLDER)
                    .submenu(true),
            )
            .build(theme);

        let pop_center = MacPopover::new()
            .title("Bottom Center")
            .width(190.0)
            .edge(PopoverEdge::Bottom)
            .arrow_alignment(PopoverArrowAlignment::Center)
            .show_arrow(true)
            .shadow_margin(24.0)
            .child(text("Unified 46×10.5 UNION").color(theme.palette().label_secondary))
            .build(theme);

        let pop_corner = MacPopover::new()
            .title("Corner Trailing")
            .width(190.0)
            .edge(PopoverEdge::Bottom)
            .arrow_alignment(PopoverArrowAlignment::End)
            .show_arrow(true)
            .shadow_margin(24.0)
            .child(text("39.02×30.5 corner arc").color(theme.palette().label_secondary))
            .build(theme);

        let overlays_stage = el()
            .w_full()
            .h(340.0)
            .radius(18.0)
            .clip_rounded(18.0)
            .child(stripes.absolute(0.0, 0.0))
            .child(
                row()
                    .w_full()
                    .h_full()
                    .padding(12.0)
                    .gap(4.0)
                    .center_y()
                    .child(menu_el)
                    .child(pop_center)
                    .child(pop_corner),
            );

        col()
            .w(820.0)
            .h_full()
            .padding(20.0)
            .gap(16.0)
            .fill(bg)
            .child(btn_row)
            .child(seg_row)
            .child(popup_row)
            .child(overlays_stage)
    }

    fn build_controls_overlays_sheet(_: &(), _: &mut Cx<()>) -> El {
        row()
            .w(1640.0)
            .h(560.0)
            .child(build_controls_overlays_column(&MacTheme::light()))
            .child(build_controls_overlays_column(&MacTheme::dark()))
    }

    fn build_chrome_sidebar_band(theme: &MacTheme) -> El {
        let bg = if theme.dark {
            srgb_hex(0x16171C, 1.0)
        } else {
            srgb_hex(0xF8F7F4, 1.0)
        };

        let tl_row = row()
            .gap(14.0)
            .center_y()
            .child(MacTrafficLights::new().build(theme))
            .child(
                MacTrafficLights::new()
                    .state(ControlState::Hover)
                    .build(theme),
            )
            .child(
                MacTrafficLights::new()
                    .state(ControlState::Hover)
                    .option_alt_held(true)
                    .build(theme),
            )
            .child(
                MacTrafficLights::new()
                    .window_active(false)
                    .build(theme),
            )
            .child(
                MacTrafficLights::new()
                    .size(TrafficLightSize::Utility)
                    .state(ControlState::Hover)
                    .build(theme),
            )
            .child(
                MacToolbarGroup::new()
                    .compact(true)
                    .item(mac_toolbar_glass_button(
                        "tb-a",
                        &MacIcon::CHEVRON_LEFT,
                        "Back",
                        false,
                        |_: &mut (), _| {},
                        theme,
                    ))
                    .item(mac_toolbar_separator(true, false, theme))
                    .item(mac_toolbar_glass_button(
                        "tb-b",
                        &MacIcon::CHEVRON_RIGHT,
                        "Fwd",
                        false,
                        |_: &mut (), _| {},
                        theme,
                    ))
                    .build(theme),
            )
            .child(MacToolbarPopUp::new("tb-pop", "View").build(theme))
            .child(MacToolbarPullDown::new("tb-pd", &MacIcon::GEAR, "Actions").build(theme))
            .child(MacToolbarSearch::new("tb-search", "").build(theme));

        let sidebar = MacSidebar::new()
            .width(210.0)
            .top_inset(52.0)
            .density(SidebarRowDensity::Medium)
            .section(
                MacSidebarSection::new("Favorites")
                    .item(
                        MacSidebarItem::new("sb-0", "Recents")
                            .icon(&MacIcon::STAR)
                            .selected(true),
                    )
                    .item(
                        MacSidebarItem::new("sb-1", "Projects")
                            .icon(&MacIcon::FOLDER)
                            .expanded(true),
                    )
                    .item(
                        MacSidebarItem::new("sb-2", "Liquid Glass")
                            .icon(&MacIcon::SPARKLES)
                            .depth(1),
                    ),
            )
            .section(
                MacSidebarSection::new("Locations")
                    .reveal_chevron(true)
                    .item(MacSidebarItem::new("sb-3", "Shared Drive").icon(&MacIcon::SHARE)),
            )
            .build(theme);

        let main_win = MacWindowChrome::new(WindowChromeConfig::Default { show_title: true })
            .title("Notes")
            .subtitle("Edited Today")
            .edited(true)
            .document_icon(&MacIcon::DOC)
            .size(720.0, 310.0)
            .sidebar(sidebar)
            .sidebar_toggle(mac_toolbar_glass_button(
                "sb-toggle",
                &MacIcon::SIDEBAR_LEFT,
                "Toggle Sidebar",
                false,
                |_: &mut (), _| {},
                theme,
            ))
            .toolbar(
                MacToolbar::new()
                    .leading(
                        MacToolbarGroup::new()
                            .item(mac_toolbar_glass_button(
                                "w-back",
                                &MacIcon::CHEVRON_LEFT,
                                "Back",
                                false,
                                |_: &mut (), _| {},
                                theme,
                            ))
                            .build(theme),
                    )
                    .trailing(
                        MacToolbarSearch::new("w-filter", "")
                            .placeholder("Filter")
                            .build(theme),
                    ),
            )
            .content(
                col()
                    .w_full()
                    .h_full()
                    .padding(18.0)
                    .gap(8.0)
                    .child(
                        text("Active Window + Dual-Blur Sidebar + Hard Top Edge")
                            .font(MacTypography::style(MacTextRole::Headline, false))
                            .color(theme.palette().label_primary),
                    )
                    .child(
                        text("Left-aligned 15pt Bold title, 52pt header & WindowActive r=54 shadow.")
                            .font(MacTypography::style(MacTextRole::Body, false))
                            .color(theme.palette().label_secondary),
                    ),
            )
            .build(theme);

        let util_panel = MacUtilityPanel::new("Inspector")
            .title_icon(&MacIcon::SLIDERS_HORIZONTAL)
            .size(280.0, 260.0)
            .tab_bar(MacUtilityPanelTabBar::five_default_tabs(1), theme)
            .content(
                col()
                    .w_full()
                    .gap(6.0)
                    .child(
                        text("Opaque Window Background")
                            .font(MacTypography::style(MacTextRole::Headline, false))
                            .color(theme.palette().label_primary),
                    )
                    .child(
                        text("18pt header, 13pt Bold title, r=9 Glass pill.")
                            .font(MacTypography::style(MacTextRole::Subheadline, false))
                            .color(theme.palette().label_secondary),
                    ),
            )
            .build(theme);

        let inactive_win =
            MacWindowChrome::new(WindowChromeConfig::Default { show_title: true })
                .title("Background Doc")
                .window_active(false)
                .size(290.0, 220.0)
                .content(
                    col()
                        .w_full()
                        .h_full()
                        .padding(16.0)
                        .child(
                            text("Inactive Window (r=21)")
                                .font(MacTypography::style(MacTextRole::Body, false))
                                .color(theme.palette().label_secondary),
                        ),
                )
                .build(theme);

        col()
            .w(1520.0)
            .h(410.0)
            .padding(16.0)
            .gap(12.0)
            .fill(bg)
            .child(tl_row)
            .child(
                row()
                    .gap(16.0)
                    .center_y()
                    .child(main_win)
                    .child(util_panel)
                    .child(inactive_win),
            )
    }

    fn build_chrome_sidebar_sheet(_: &(), _: &mut Cx<()>) -> El {
        col()
            .w(1520.0)
            .h(820.0)
            .child(build_chrome_sidebar_band(&MacTheme::light()))
            .child(build_chrome_sidebar_band(&MacTheme::dark()))
    }

    render_sheet(
        "batch4_controls_overlays_light_dark.png",
        1640.0,
        560.0,
        false,
        build_controls_overlays_sheet,
    );
    render_sheet(
        "batch4_chrome_sidebar_light_dark.png",
        1520.0,
        820.0,
        false,
        build_chrome_sidebar_sheet,
    );
}

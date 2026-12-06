use std::fs::File;
use std::io::BufWriter;
use std::path::PathBuf;

use macos_kit::MacLanguage;
use macos_kit::overlay_host::{
    NOTIFICATION_LANE_HOST_KEY, SYSTEM_HUD_SLOT_HOST_KEY, SaveDialogPopupKind,
};
use macos_kit::overlays::{
    AlertLayout, POPOVER_SIDE_ARROW_MIN_HEIGHT_DIP, PopoverArrowAlignment, PopoverEdge,
};
use macos_kit::tokens::typography::{MACOS_KIT_FONT_MONO, MACOS_KIT_FONT_SANS};
use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};
use rune::{Env, Key, KeyEvent, Mods, Runtime};

use crate::STUDIO_WINDOW_SIZE;
use crate::app_host::{on_poll_state, studio_view};
use crate::snapshot_runner::{click_runtime_key, scroll_stage_runtime};
use crate::state::{OverlayKind, STUDIO_TOPBAR_HEIGHT_DIP, StudioPageId, StudioState};

#[test]
fn module5_eight_point_overlays_focus_dual_plane_and_layout_verification() {
    let find_el = |rt: &Runtime<StudioState>, key: &str| -> Option<[f32; 4]> {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .map(|e| e.rect)
    };
    let click_key = |rt: &mut Runtime<StudioState>, key: &str| {
        let r = find_el(rt, key).unwrap_or_else(|| panic!("expected keyed element '{key}'"));
        let (cx, cy) = (r[0] + r[2] * 0.5, r[1] + r[3] * 0.5);
        rt.pointer_move(cx, cy);
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
    };

    let mut st = StudioState::new();
    st.select_page(StudioPageId::Overlays);
    st.theme.language = MacLanguage::Zh;
    let mut rt = Runtime::new(st, studio_view, STUDIO_WINDOW_SIZE, Env::new(true, 1.5));
    rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);

    // Check 8: Clean topbar (zero duplicate EN button), scroll-under topbar blur penetration,
    // and native overlay scrollbar starting cleanly below the 46pt topbar.
    assert!(
        find_el(&rt, "tb-lang-toggle").is_none(),
        "duplicate EN/中文 button must be removed from topbar"
    );
    let topbar_r = find_el(&rt, "studio-topbar-glass").expect("floating topbar");
    let stage_r = find_el(&rt, "studio-stage").expect("stage viewport");
    let sb_r = find_el(&rt, "studio-stage-scroll-scrollbar").expect("overlay scrollbar");
    assert!((topbar_r[1]).abs() < 0.5 && (topbar_r[3] - STUDIO_TOPBAR_HEIGHT_DIP).abs() < 0.5);
    assert!(
        stage_r[1].abs() < 0.5 && stage_r[3] > 850.0,
        "stage must extend under topbar for blur penetration: {stage_r:?}"
    );
    let expected_sb_top =
        STUDIO_TOPBAR_HEIGHT_DIP + macos_kit::containers::scroll::OVERLAY_SCROLLBAR_END_MARGIN_DIP;
    assert!(
        (sb_r[1] - expected_sb_top).abs() < 1.0,
        "overlay scrollbar must start below 44pt topbar + 4pt end safety margin ({expected_sb_top}): {sb_r:?}"
    );

    // Check 1: 12-way Popover controls, side min-height guard (>= 88pt), and live anchored Popover.
    rt.update(|s, _| {
        s.overlay_popover_edge = PopoverEdge::Leading;
        s.overlay_popover_align = PopoverArrowAlignment::Start;
    });
    rt.frame(2.0 / 60.0);
    let inline_pop_r = find_el(&rt, "ov-inline-popover").expect("inline popover");
    assert!(
        inline_pop_r[3] >= POPOVER_SIDE_ARROW_MIN_HEIGHT_DIP - 0.5,
        "Left/Right popover must enforce >= 88pt min-height, got {inline_pop_r:?}"
    );
    click_key(&mut rt, "ov-trig-popover");
    rt.frame(3.0 / 60.0);
    assert_eq!(rt.state.active_overlay, OverlayKind::Popover);
    let trig_pop_r = find_el(&rt, "ov-trig-popover").expect("popover trigger");
    let live_pop_r = find_el(&rt, "ov-live-popover").expect("live popover");
    assert!(
        live_pop_r[1] >= trig_pop_r[1] + trig_pop_r[3],
        "live Popover must anchor cleanly below trigger: trig={trig_pop_r:?}, pop={live_pop_r:?}"
    );
    assert!(
        find_el(&rt, "ov-pop-dismiss").is_none(),
        "live Popover must not have old full-width blue close button"
    );
    // Press Escape -> dismisses live Popover via root `on_key_preview`.
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    rt.frame(4.0 / 60.0);
    assert_eq!(rt.state.active_overlay, OverlayKind::None);

    // Check 2: MacMenu cascading submenu, disabled item non-close, and popup/inline isolation.
    click_key(&mut rt, "ov-trig-menu");
    rt.frame(5.0 / 60.0);
    assert_eq!(rt.state.active_overlay, OverlayKind::Menu);
    assert!(find_el(&rt, "ov-popup-menu").is_some());
    // Clicking disabled Paste and Match Style MUST NOT close popup menu.
    click_key(&mut rt, "ov-popup-menu-item-paste-match-style");
    rt.frame(6.0 / 60.0);
    assert_eq!(
        rt.state.active_overlay,
        OverlayKind::Menu,
        "clicking disabled menu item must never close menu"
    );
    // Clicking Export Snapshot… parent opens cascading submenu WITHOUT closing parent menu.
    click_key(&mut rt, "ov-popup-menu-item-export-snapshot");
    rt.frame(7.0 / 60.0);
    assert_eq!(rt.state.active_overlay, OverlayKind::Menu);
    assert_eq!(
        rt.state.popup_menu.open_submenu_id.as_deref(),
        Some("export-snapshot")
    );
    assert!(
        find_el(&rt, "ov-popup-menu-submenu").is_some(),
        "cascading level-2 submenu must mount when parent is opened"
    );
    assert!(find_el(&rt, "ov-popup-menu-submenu-item-export-png-4x").is_some());
    assert!(find_el(&rt, "ov-popup-menu-submenu-item-export-svg").is_some());
    assert!(find_el(&rt, "ov-popup-menu-submenu-item-export-json").is_some());
    // Verify Escape closes layer-by-layer (submenu first, then popup menu).
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    rt.frame(8.0 / 60.0);
    assert!(rt.state.popup_menu.open_submenu_id.is_none());
    assert_eq!(rt.state.active_overlay, OverlayKind::Menu);
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    rt.frame(9.0 / 60.0);
    assert_eq!(rt.state.active_overlay, OverlayKind::None);
    // Inline menu stays permanently visible and toggles its own checked item independently.
    let popup_before = rt.state.popup_menu.is_checked("liquid-refraction");
    click_key(&mut rt, "ov-inline-menu-item-liquid-refraction");
    rt.frame(10.0 / 60.0);
    assert_ne!(
        rt.state.inline_menu.is_checked("liquid-refraction"),
        popup_before,
        "inline menu item must toggle its own isolated check state"
    );
    assert_eq!(
        rt.state.popup_menu.is_checked("liquid-refraction"),
        popup_before,
        "popup menu check state must stay isolated from inline menu"
    );
    assert!(
        find_el(&rt, "ov-inline-menu").is_some(),
        "inline menu must never disappear after clicking an item"
    );

    // Check 3 & 4: Modal SaveDialog real PopUpButtons floating in Plane B TopmostFloatingLayer
    // + real editable Save As / Tags MacTextFields + FocusManager Tab transfer + zero truncation.
    click_key(&mut rt, "ov-trig-save");
    rt.frame(11.0 / 60.0);
    assert_eq!(rt.state.active_overlay, OverlayKind::SaveDialog);
    assert!(rt.state.focus.is_focused("modal-save-dialog::filename"));
    let fn_rect = find_el(&rt, "modal-save-dialog::filename").expect("modal Save As field");
    assert!(
        fn_rect[2] >= 220.0,
        "Save As field must have ample width for Tahoe-27.tokens.json, got {fn_rect:?}"
    );
    // Cycle focus via real Tab -> moves exclusively to Tags field.
    rt.key(KeyEvent {
        key: Key::Tab,
        mods: Mods::default(),
    });
    rt.frame(12.0 / 60.0);
    assert!(!rt.state.modal_save_dialog.filename.focused);
    assert!(rt.state.modal_save_dialog.tags.focused);
    assert!(!rt.state.inline_save_dialog.tags.focused);
    // Open File Format PopUpButton inside modal SaveDialog -> mounts in TopmostFloatingLayer!
    click_key(&mut rt, "modal-save-dialog::format-popup");
    rt.frame(13.0 / 60.0);
    assert_eq!(
        rt.state.modal_save_dialog.open_popup,
        Some(SaveDialogPopupKind::FileFormat)
    );
    assert!(
        find_el(&rt, "macos-overlay-topmost-floating").is_some(),
        "modal SaveDialog PopUpButton menu must mount in Plane B TopmostFloatingLayer"
    );
    assert!(find_el(&rt, "modal-save-dialog::format-popup-menu").is_some());
    click_key(&mut rt, "popup-opt-1");
    rt.frame(14.0 / 60.0);
    assert_eq!(rt.state.modal_save_dialog.format_idx, 1);
    assert_eq!(rt.state.inline_save_dialog.format_idx, 0);
    assert!(rt.state.modal_save_dialog.open_popup.is_none());
    // Open Where PopUpButton inside modal SaveDialog -> selects Downloads independently.
    click_key(&mut rt, "modal-save-dialog::location-popup");
    rt.frame(15.0 / 60.0);
    assert!(find_el(&rt, "modal-save-dialog::location-popup-menu").is_some());
    click_key(&mut rt, "popup-opt-2");
    rt.frame(16.0 / 60.0);
    assert_eq!(rt.state.modal_save_dialog.location_idx, 2);
    assert_eq!(rt.state.inline_save_dialog.location_idx, 0);
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    rt.frame(17.0 / 60.0);
    assert_eq!(rt.state.active_overlay, OverlayKind::None);

    // Check 5: Tooltip (hover 650ms + click demo), physically isolated NotificationLane (top-right)
    // + SystemHudSlot (bottom-center) concurrency, and live MiniHud 2-line unclipped height.
    rt.update(|s, _| {
        s.tooltip_hovered = true;
        let _ = s.tooltip_pool.enter_target("ov-trig-tooltip", 1000);
        assert!(s.tooltip_pool.tick(1700).is_some());
    });
    rt.frame(16.0 / 60.0);
    assert!(rt.state.is_tooltip_visible());
    assert!(rt.state.active_overlay_count() >= 1);
    assert!(find_el(&rt, "ov-live-tooltip").is_some());
    rt.update(|s, _| {
        s.tooltip_hovered = false;
        s.tooltip_pool.leave_target(2000);
    });
    click_key(&mut rt, "ov-trig-notif");
    rt.frame(1.0 / 60.0);
    let notif_id = rt
        .state
        .notification_lane
        .instances()
        .last()
        .expect("live notification instance")
        .id;
    click_key(&mut rt, "ov-trig-hud");
    rt.frame(1.0 / 60.0);
    let hud_id = rt
        .state
        .system_hud_slot
        .active()
        .expect("live hud instance")
        .id;
    assert!(hud_id.raw() > notif_id.raw());
    // Advance both enter springs cleanly.
    for _ in 0..30 {
        rt.update(|s, tx| {
            s.poll(s.wall_clock_secs + 1.0 / 60.0, tx);
        });
        rt.frame(1.0 / 60.0);
    }
    let notif_key = notif_id.scoped_key("ov-live-notification");
    let hud_key = hud_id.scoped_key("ov-live-minihud");
    let hud_sub_key = format!("{hud_key}-subtitle");
    let notif_r = find_el(&rt, &notif_key).expect("live notification remains active alongside HUD");
    assert!(
        (notif_r[0] - (STUDIO_WINDOW_SIZE.0 - 344.0 - 16.0)).abs() < 1.5
            && (notif_r[1] - (STUDIO_TOPBAR_HEIGHT_DIP + 12.0)).abs() < 1.5
            && (notif_r[2] - 344.0).abs() < 1.0,
        "Notification must stay pinned to top-right when HUD triggers: {notif_r:?}"
    );
    let hud_r = find_el(&rt, &hud_key).expect("live minihud");
    let hud_sub = find_el(&rt, &hud_sub_key).expect("minihud line 2 subtitle");
    assert!(
        ((hud_r[0] + hud_r[2] * 0.5) - STUDIO_WINDOW_SIZE.0 * 0.5).abs() < 2.0
            && (STUDIO_WINDOW_SIZE.1 - (hud_r[1] + hud_r[3]) - 56.0).abs() < 2.0,
        "MiniHud must anchor bottom-center with 56pt bottom margin: {hud_r:?}"
    );
    assert!(
        hud_r[3] >= 64.0 && hud_sub[1] + hud_sub[3] <= hud_r[1] + hud_r[3] + 0.5,
        "MiniHud line 2 must sit unclipped inside HUD bounds: hud={hud_r:?}, sub={hud_sub:?}"
    );
    rt.update(|s, _| {
        s.notification_lane.clear_immediate();
        s.system_hud_slot.clear_immediate();
    });

    // Check 6: MacSheet strictly confined to Plane A (`y >= 46.0`) — traffic lights untouched!
    rt.update(|s, _| {
        s.overlay_sheet_motion.set_open(true, true);
        s.active_overlay = OverlayKind::Sheet;
    });
    rt.frame(19.0 / 60.0);
    let plane_a = find_el(&rt, "macos-overlay-content-modal").expect("Plane A ContentModalLayer");
    let tl_r = find_el(&rt, "studio-window-traffic-lights").expect("traffic lights");
    assert!(
        (plane_a[1] - STUDIO_TOPBAR_HEIGHT_DIP).abs() < 0.5
            && tl_r[1] + tl_r[3] < plane_a[1],
        "Plane A sheet scrim must stay strictly below traffic lights: plane_a={plane_a:?}, lights={tl_r:?}"
    );

    // Check 7: MacAlert HIG button order (`[ Cancel ]` LEFT, `[ Save ]` RIGHT), 64x64 icon, no black scrim.
    rt.update(|s, _| {
        s.overlay_alert_layout = AlertLayout::SideBySide;
        s.active_overlay = OverlayKind::Alert;
    });
    rt.frame(20.0 / 60.0);
    assert!(find_el(&rt, "studio-modal-alert-icon-badge").is_some());
    assert!(
        find_el(&rt, "mac-alert-overlay").is_none(),
        "Modal MacAlert must not cover screen in dark dim scrim"
    );
    let b_cancel = find_el(&rt, "studio-modal-alert-btn-0").expect("left cancel btn");
    let b_save = find_el(&rt, "studio-modal-alert-btn-1").expect("right save btn");
    assert!(
        b_cancel[0] < b_save[0],
        "Alert dual buttons must place Cancel left ({b_cancel:?}) and Save right ({b_save:?})"
    );
}

#[test]
fn module5_render_visual_qa_suite_when_env_set() {
    let Ok(out_raw) = std::env::var("MACOS_KIT_STUDIO_QA_DIR") else {
        return;
    };
    let Some(gpu) = Gpu::test_headless() else {
        return;
    };

    let out_dir = PathBuf::from(out_raw);
    let _ = std::fs::create_dir_all(&out_dir);
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let scale = 1.5_f32;
    let (w_dip, h_dip) = STUDIO_WINDOW_SIZE;
    let pw = (w_dip * scale).round() as u32;
    let ph = (h_dip * scale).round() as u32;

    type QaSetup = Box<dyn FnOnce(&mut Runtime<StudioState>)>;
    let mut capture = |name: &str, dark: bool, setup: QaSetup| {
        let mut st = StudioState::new();
        st.select_page(StudioPageId::Overlays);
        st.set_dark(dark);
        st.theme.language = MacLanguage::Zh;
        let mut rt = Runtime::new(st, studio_view, (w_dip, h_dip), Env::new(dark, scale));
        rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
        rt.frame(0.0);
        setup(&mut rt);
        rt.frame(0.5);
        rt.frame(1.0);
        let target = Offscreen::new(&gpu.device, pw, ph);
        macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
        let rgba = target.read(&gpu.device);
        let file = File::create(out_dir.join(name)).expect("create qa png");
        let mut enc = png::Encoder::new(BufWriter::new(file), pw, ph);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().expect("png header");
        writer.write_image_data(&rgba).expect("png pixels");
    };

    capture("01_overlays_dark_clean.png", true, Box::new(|_| {}));
    capture("02_overlays_light_clean.png", false, Box::new(|_| {}));
    capture(
        "03_overlays_sheet_plane_a.png",
        true,
        Box::new(|rt| {
            rt.update(|s, _| {
                s.overlay_sheet_motion.set_open(true, true);
                s.active_overlay = OverlayKind::Sheet;
            });
        }),
    );
    capture(
        "04_overlays_menu_submenu.png",
        true,
        Box::new(|rt| {
            rt.update(|s, _| {
                s.active_overlay = OverlayKind::Menu;
                s.popup_menu.on_click_submenu_parent("export-snapshot");
            });
        }),
    );
    capture(
        "05_overlays_savedialog_popup.png",
        true,
        Box::new(|rt| {
            rt.update(|s, _| {
                s.active_overlay = OverlayKind::SaveDialog;
                let fn_id = s.modal_save_dialog.filename_id().as_str().to_owned();
                s.set_widget_focus(Some(&fn_id));
                s.modal_save_dialog.open_popup = Some(SaveDialogPopupKind::FileFormat);
            });
        }),
    );
    capture(
        "06_overlays_popover_anchored.png",
        true,
        Box::new(|rt| {
            rt.update(|s, _| {
                s.active_overlay = OverlayKind::Popover;
            });
        }),
    );
    capture(
        "07_overlays_alert_icon_noscrim.png",
        true,
        Box::new(|rt| {
            rt.update(|s, _| {
                s.overlay_alert_layout = AlertLayout::SideBySide;
                s.active_overlay = OverlayKind::Alert;
            });
        }),
    );
    capture(
        "08_overlays_tooltip_notif_hud.png",
        true,
        Box::new(|rt| {
            rt.update(|s, _| {
                s.tooltip_demo_open = true;
                s.trigger_notification();
                s.notification_lane.snap_all_active();
                s.trigger_system_hud();
                s.system_hud_slot.snap_active();
            });
        }),
    );
    capture(
        "09_overlays_minihud_and_scrolled.png",
        true,
        Box::new(|rt| {
            rt.update(|s, _| {
                s.trigger_system_hud();
                s.system_hud_slot.snap_active();
                let fn_id = s.inline_save_dialog.filename_id().as_str().to_owned();
                s.set_widget_focus(Some(&fn_id));
            });
            rt.frame(0.1);
            rt.pointer_move(720.0, 450.0);
            rt.wheel(720.0, 450.0, -760.0);
        }),
    );
    capture(
        "10_motion_lab_inspector_open.png",
        true,
        Box::new(|rt| {
            rt.update(|s, _| {
                s.select_page(StudioPageId::MotionLab);
                s.inspector_open = true;
                s.inspector_user_override = Some(true);
            });
        }),
    );
}

#[test]
fn module3_4_alert_trigger_frame0_visible_and_global_focus_manager_exclusivity() {
    let find_el = |rt: &Runtime<StudioState>, key: &str| -> Option<[f32; 4]> {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .map(|e| e.rect)
    };
    let click_key = |rt: &mut Runtime<StudioState>, key: &str| {
        let r = find_el(rt, key).unwrap_or_else(|| panic!("expected keyed element '{key}'"));
        let (cx, cy) = (r[0] + r[2] * 0.5, r[1] + r[3] * 0.5);
        rt.pointer_move(cx, cy);
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
    };

    // 1. Top trigger bar MacAlert click -> immediately mounted & centered on Frame 0 (`dt = 0.0`),
    //    56x56 app icon, 260 DIP width, body click does NOT dismiss, Cancel button DOES dismiss.
    let mut st = StudioState::new();
    st.active_page = StudioPageId::Overlays;
    let mut rt = Runtime::new(st, studio_view, STUDIO_WINDOW_SIZE, Env::new(true, 1.5));
    rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
    rt.poll = Some(on_poll_state);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);

    click_key(&mut rt, "ov-trig-alert");
    rt.frame(0.0);
    assert_eq!(rt.state.active_overlay, OverlayKind::Alert);
    // On exact Frame 0 (`dt = 0.0`), MacAlert mounts immediately at pre-composited `0.96x`
    // micro-scale (`260 * 0.96 = 249.6 DIP`) centered in the window (zero invisible fade!).
    let alert_f0 = find_el(&rt, "studio-modal-alert").expect("MacAlert mounted on Frame 0");
    assert!(
        (alert_f0[2] - 260.0 * 0.96).abs() < 2.0,
        "MacAlert Frame-0 width must reflect 0.96x reveal scale (~249.6 DIP), got {alert_f0:?}"
    );
    // Settle `110 ms` reveal spring -> exact `260 DIP` card width and `56×56 DIP` app icon!
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    let alert_r = find_el(&rt, "studio-modal-alert").expect("MacAlert settled");
    let icon_r = find_el(&rt, "studio-modal-alert-icon-badge").expect("MacAlert 56x56 icon");
    assert!(
        (alert_r[2] - 260.0).abs() < 0.6,
        "MacAlert settled width must be 260 DIP, got {alert_r:?}"
    );
    assert!(
        ((alert_r[0] + alert_r[2] * 0.5) - STUDIO_WINDOW_SIZE.0 * 0.5).abs() < 2.0
            && ((alert_r[1] + alert_r[3] * 0.5) - STUDIO_WINDOW_SIZE.1 * 0.5).abs() < 2.0,
        "MacAlert must be centered in window: {alert_r:?}"
    );
    assert!(
        (icon_r[2] - 56.0).abs() < 0.6 && (icon_r[3] - 56.0).abs() < 0.6,
        "MacAlert app icon must be 56x56 DIP, got {icon_r:?}"
    );
    // Clicking the alert card body (near icon/title) must NOT dismiss the modal alert.
    rt.pointer_move(alert_r[0] + alert_r[2] * 0.5, alert_r[1] + 40.0);
    rt.pointer_down(alert_r[0] + alert_r[2] * 0.5, alert_r[1] + 40.0);
    rt.pointer_up(alert_r[0] + alert_r[2] * 0.5, alert_r[1] + 40.0);
    rt.frame(1.0 / 60.0);
    assert_eq!(
        rt.state.active_overlay,
        OverlayKind::Alert,
        "clicking inside MacAlert body must not bubble to background dismiss"
    );
    click_key(&mut rt, "studio-modal-alert-btn-0");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.active_overlay, OverlayKind::None);

    // 2. Global FocusManager exclusivity across Chrome & Containers lists + arrow navigation.
    click_key(&mut rt, "sb-page-containers");
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
    scroll_stage_runtime(&mut rt, 620.0);

    click_key(&mut rt, "macos-kit");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.focus.is_focused("cont-outline"));
    assert!(!rt.state.focus.is_focused("cont-table"));
    assert!(!rt.state.focus.is_focused("cont-list"));
    assert!(!rt.state.is_any_text_field_focused());
    assert!(
        rt.wake_deadline().is_none(),
        "focused MacOutlineView must not trigger idle caret GPU redraws"
    );

    // Left collapses `macos-kit`, Right expands it again (main.rs never intercepts arrow keys).
    assert!(rt.state.container_outline_src_open);
    rt.key(KeyEvent {
        key: Key::Left,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.container_outline_src_open);
    rt.key(KeyEvent {
        key: Key::Right,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
    assert!(rt.state.container_outline_src_open);

    // Clicking sidebar SearchField transfers focus exclusively out of `cont-outline`.
    click_key(&mut rt, "studio-sidebar-search");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.focus.is_focused("studio-sidebar-search"));
    assert!(!rt.state.focus.is_focused("cont-outline"));
    assert!(rt.state.search_edit.focused);
}

#[test]
fn module1_notification_and_minihud_lanes_never_teleport_or_evict() {
    let mut st = StudioState::new();
    st.active_page = StudioPageId::Overlays;
    st.theme.language = MacLanguage::Zh;
    let mut rt = Runtime::new(st, studio_view, STUDIO_WINDOW_SIZE, Env::new(true, 1.5));
    rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
    rt.poll = Some(on_poll_state);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);

    // Reproduce exact historical bug sequence: click Notification, then immediately click MiniHud.
    click_runtime_key(&mut rt, "ov-trig-notif").expect("click Notification");
    rt.frame(1.0 / 60.0);
    let n1_id = rt
        .state
        .notification_lane
        .instances()
        .first()
        .expect("notification spawned")
        .id;

    click_runtime_key(&mut rt, "ov-trig-hud").expect("click MiniHud");
    rt.frame(1.0 / 60.0);
    let h1_id = rt
        .state
        .system_hud_slot
        .active()
        .expect("hud spawned")
        .id;
    assert!(h1_id.raw() > n1_id.raw());

    let n1_key = n1_id.scoped_key("ov-live-notification");
    let h1_key = h1_id.scoped_key("ov-live-minihud");

    // Verify across t = 0..0.45s (including t = 0.05s) that both stay in separate physical lanes
    // with zero eviction and zero coordinate cross-talk.
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
        assert!(rt.presented(NOTIFICATION_LANE_HOST_KEY).is_some());
        assert!(rt.presented(SYSTEM_HUD_SLOT_HOST_KEY).is_some());
        let (nr, nop) = rt.presented(&n1_key).expect("notification stays mounted");
        let (hr, hop) = rt.presented(&h1_key).expect("hud stays mounted");
        assert!(nop >= 0.99 && hop >= 0.99);
        assert!(
            nr[0] >= STUDIO_WINDOW_SIZE.0 - 344.0 - 16.0 - 1.5
                && (nr[1] - (STUDIO_TOPBAR_HEIGHT_DIP + 12.0)).abs() < 1.5,
            "Notification must stay locked at top-right: {nr:?}"
        );
        assert!(
            ((hr[0] + hr[2] * 0.5) - STUDIO_WINDOW_SIZE.0 * 0.5).abs() < 2.0
                && hr[1] > STUDIO_WINDOW_SIZE.1 * 0.75,
            "MiniHud must stay locked at bottom-center: {hr:?}"
        );
    }

    // Now dismiss Notification while triggering a replacement HUD: dismissing Notification
    // MUST stay strictly at its frozen top-right rect until destroyed!
    rt.update(|s, _| {
        assert!(s.dismiss_notification(n1_id));
        let h2_id = s.trigger_system_hud();
        assert!(h2_id.raw() > h1_id.raw());
    });
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
        if let Some((nr, _)) = rt.presented(&n1_key) {
            assert!(
                nr[0] >= STUDIO_WINDOW_SIZE.0 - 344.0 - 16.0 - 1.5
                    && (nr[1] - (STUDIO_TOPBAR_HEIGHT_DIP + 12.0)).abs() < 1.5,
                "Dismissing Notification teleported away from top-right! rect={nr:?}"
            );
        }
    }
    assert!(rt.presented(&n1_key).is_none());
    assert!(rt.state.notification_lane.is_empty());
    assert!(rt.state.system_hud_slot.has_active());
}

#[test]
fn module3_global_exclusive_focus_no_fake_showcase_and_handoff_to_popup_segmented_blank() {
    let mut st = StudioState::new();
    st.active_page = StudioPageId::Inputs;
    st.theme.language = MacLanguage::Zh;
    let mut rt = Runtime::new(st, studio_view, STUDIO_WINDOW_SIZE, Env::new(true, 1.5));
    rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
    rt.poll = Some(on_poll_state);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);

    let find_el = |rt: &Runtime<StudioState>, key: &str| -> Option<[f32; 4]> {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .map(|e| e.rect)
    };

    // 1. At rest on Inputs page: ZERO fake hardcoded focus on showcase cards
    //    (`Tahoe 2026 液态` / `Liquid Glass`) and ZERO active TextEdit carets.
    assert_eq!(rt.state.focus.focused(), None);
    assert_eq!(rt.state.focused_text_edit_count(), 0);
    assert!(!rt.state.demo_solid_edit.focused);
    assert!(!rt.state.demo_breath_edit.focused);
    assert!(!rt.state.combo_edit.focused);
    assert!(!rt.state.search_edit.focused);

    // 2. Click ComboBox text area (`inp-combo` left side) -> STRICTLY ONE focused control.
    let combo_r = find_el(&rt, "inp-combo").expect("inp-combo present");
    let (cx, cy) = (combo_r[0] + 40.0, combo_r[1] + combo_r[3] * 0.5);
    rt.pointer_move(cx, cy);
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.focus.is_focused("inp-combo"));
    assert!(rt.state.combo_edit.focused);
    assert_eq!(
        rt.state.focused_text_edit_count(),
        1,
        "strictly 1 TextEdit may be focused window-wide"
    );
    assert!(!rt.state.demo_solid_edit.focused);
    assert!(!rt.state.demo_breath_edit.focused);

    // 3. Click Sidebar SearchField -> focus transfers exclusively out of `inp-combo`.
    click_runtime_key(&mut rt, "studio-sidebar-search").expect("click sidebar search");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.focus.is_focused("studio-sidebar-search"));
    assert!(rt.state.search_edit.focused);
    assert!(!rt.state.combo_edit.focused);
    assert_eq!(rt.state.focused_text_edit_count(), 1);

    // 4. Click `Tahoe 2026 液态` showcase card -> focus transfers exclusively to it.
    click_runtime_key(&mut rt, "inp-demo-focus-solid").expect("click demo solid");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.focus.is_focused("inp-demo-focus-solid"));
    assert!(rt.state.demo_solid_edit.focused);
    assert!(!rt.state.search_edit.focused);
    assert!(!rt.state.demo_breath_edit.focused);
    assert_eq!(rt.state.focused_text_edit_count(), 1);

    // 5. Focus `inp-combo`, then click PopUpButton (`Matte Opaque`, `inp-popup`):
    //    `inp-combo` MUST lose focus immediately (zero simultaneous Input + Select highlight).
    rt.pointer_move(cx, cy);
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.focus.is_focused("inp-combo"));

    click_runtime_key(&mut rt, "inp-popup").expect("click Matte Opaque PopUpButton");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.popup_open, "PopUpButton menu must open on click");
    assert_eq!(
        rt.state.focus.focused(),
        None,
        "clicking PopUpButton must immediately clear prior Input focus"
    );
    assert!(!rt.state.combo_edit.focused);
    assert_eq!(rt.state.focused_text_edit_count(), 0);
    // Dismiss popup menu cleanly via Escape before next step.
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.popup_open);

    // 6. Focus `inp-text`, then click PullDownButton (`操作菜单`, `inp-pulldown`) -> blurs input.
    click_runtime_key(&mut rt, "inp-text").expect("focus inp-text");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.focus.is_focused("inp-text"));
    assert_eq!(rt.state.focused_text_edit_count(), 1);

    click_runtime_key(&mut rt, "inp-pulldown").expect("click PullDownButton");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.pulldown_open);
    assert_eq!(rt.state.focus.focused(), None);
    assert!(!rt.state.text_edit.focused);
    assert_eq!(rt.state.focused_text_edit_count(), 0);
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);

    // 7. Focus `inp-text`, then click SegmentedControl (`inp-seg-select-segment-2`) -> blurs input.
    click_runtime_key(&mut rt, "inp-text").expect("focus inp-text");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.focus.is_focused("inp-text"));

    click_runtime_key(&mut rt, "inp-seg-select-segment-2").expect("click SegmentedControl item");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.seg_selected, 2);
    assert_eq!(rt.state.focus.focused(), None);
    assert!(!rt.state.text_edit.focused);
    assert_eq!(rt.state.focused_text_edit_count(), 0);

    // 8. Focus `inp-text`, then click blank canvas space -> blurs input immediately.
    click_runtime_key(&mut rt, "inp-text").expect("focus inp-text");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.focus.is_focused("inp-text"));
    assert_eq!(rt.state.focused_text_edit_count(), 1);

    let header_r = find_el(&rt, "page-header-inputs").expect("inputs page header");
    let (bx, by) = (header_r[0] + header_r[2] * 0.65, header_r[1] + header_r[3] * 0.5);
    rt.pointer_move(bx, by);
    rt.pointer_down(bx, by);
    rt.pointer_up(bx, by);
    rt.frame(1.0 / 60.0);
    assert_eq!(
        rt.state.focus.focused(),
        None,
        "clicking blank stage canvas must blur focused input immediately"
    );
    assert!(!rt.state.text_edit.focused);
    assert_eq!(rt.state.focused_text_edit_count(), 0);
}

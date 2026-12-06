use macos_kit::chrome::{MacTrafficLights, TrafficLightSize};
use macos_kit::overlays::{
    AlertAction, DockPreviewState, MacAlert, MacDockPreview, MacMenu, MacMenuItem, MacMiniHud,
    MacNotificationBanner, MacPopover, MacSaveDialog, NotificationPresentation, SaveDialogSize,
};
use macos_kit::theme::MacTheme;
use macos_kit::tokens::glass::{FloatingElevation, POPOVER_SHADOW_MARGIN_DIP};
use rune::render::{Gpu, OFFSCREEN_FORMAT, Renderer};
use rune::{Cx, El, Env, Runtime, col};

use super::containers_chrome::{ContainersShowcaseState, containers_chrome_showcase_view};
use super::controls::{ControlsShowcaseState, controls_matrix_view};
use super::harness::*;
use super::overlays::overlays_split_showcase_view;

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

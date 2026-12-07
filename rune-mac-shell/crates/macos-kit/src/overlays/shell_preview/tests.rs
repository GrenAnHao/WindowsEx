use super::*;
use crate::theme::MacTheme;
use crate::tokens::DOCK_CORNER_RADIUS_DIP;
use rune::{Cx, El, Env, Runtime, col};

#[test]
fn menubar_polarity_hysteresis_and_proled_pill_geometry_work() {
    assert_eq!(MenuBarHeightMode::Desktop28.height_dip(), 28.0);
    assert_eq!(MenuBarHeightMode::Notch45.height_dip(), 45.0);
    assert_eq!(DOCK_PREVIEW_ICON_GAP_DIP, 9.0);
    assert_eq!(DOCK_PREVIEW_PAD_X_DIP, 8.0);
    assert_eq!(DOCK_PREVIEW_PAD_BOTTOM_DIP, 4.0);
    assert_eq!(DOCK_CORNER_RADIUS_DIP, 15.0);

    let mut pol = MenuBarPolarityState::new(MenuBarPolarity::OverDark);
    assert_eq!(pol.light_blend(), 0.0);
    // Inside hysteresis deadband (0.50 <= 0.56) -> stays OverDark.
    assert_eq!(pol.update_from_luma(0.52, false), MenuBarPolarity::OverDark);
    // Above 0.56 -> transitions to OverLight smoothly across SPRING_MENUBAR_POLARITY.
    assert_eq!(pol.update_from_luma(0.64, false), MenuBarPolarity::OverLight);
    assert!(!pol.is_settled());
    for _ in 0..8 {
        pol.step(1.0 / 60.0, false);
    }
    assert!(pol.light_blend() > 0.15 && pol.light_blend() < 0.95);
    for _ in 0..80 {
        if !pol.step(1.0 / 60.0, false) {
            break;
        }
    }
    assert!(pol.is_settled());
    assert_eq!(pol.light_blend(), 1.0);

    fn bar_view(notch: &bool, _: &mut Cx<bool>) -> El {
        let theme = MacTheme::dark();
        col().w_full().h_full().child(
            MacMenuBarPreview::new()
                .key("mb-preview")
                .height_mode(if *notch {
                    MenuBarHeightMode::Notch45
                } else {
                    MenuBarHeightMode::Desktop28
                })
                .polarity(MenuBarPolarity::OverLight)
                .build(&theme),
        )
    }

    let mut rt = Runtime::new(false, bar_view, (800.0, 80.0), Env::new(true, 1.0));
    rt.frame(0.0);
    assert!((rt.presented("mb-preview").expect("28pt").0[3] - 28.0).abs() < 0.5);
    rt.update(|n, tx| {
        *n = true;
        tx.instant();
    });
    rt.frame(0.0);
    let (bar_rect, _) = rt.presented("mb-preview").expect("45pt");
    assert!((bar_rect[3] - 45.0).abs() < 0.5);
    let (pill_rect, _) = rt.presented("mac-menubar-notch").expect("PROLED camera pill");
    let bar_cx = bar_rect[0] + bar_rect[2] * 0.5;
    let pill_cx = pill_rect[0] + pill_rect[2] * 0.5;
    assert!(
        (bar_cx - pill_cx).abs() < 1.0,
        "PROLED XDR camera pill must be horizontally centered: bar_cx={bar_cx}, pill_cx={pill_cx}"
    );
    assert!(
        (pill_rect[2] - MENUBAR_PROLED_PILL_W_DIP).abs() < 0.5
            && (pill_rect[3] - MENUBAR_PROLED_PILL_H_DIP).abs() < 0.5
            && (pill_rect[1] - (bar_rect[1] + MENUBAR_PROLED_PILL_Y_DIP)).abs() < 0.5,
        "PROLED XDR pill must be 59x32 at y=8: got {:?}",
        pill_rect
    );
}

#[test]
fn dock_fisheye_decays_smoothly_on_pointer_leave() {
    let mut st = DockPreviewState::default();
    let center2 = DockPreviewState::slot_center_x(2);
    st.set_hover_x(Some(center2), false);
    st.snap_envelope(1.0);
    // Leave pointer: envelope must decay smoothly while preserving fisheye peak > 1.0 mid-decay.
    st.set_hover_x(None, false);
    assert!(st.step(1.0 / 60.0, false));
    let mid = st.transforms(false);
    assert!(
        mid[2].scale > 1.05 && mid[2].scale < DOCK_PREVIEW_MAX_SCALE,
        "leaving Dock must decay smoothly instead of snapping: scale={}",
        mid[2].scale
    );
    for _ in 0..80 {
        if !st.step(1.0 / 60.0, false) {
            break;
        }
    }
    let settled = st.transforms(false);
    assert!((settled[2].scale - 1.0).abs() < 1e-3);
}

#[test]
fn dock_cosine_bell_fisheye_keeps_4x4_running_dots_on_flat_baseline() {
    let mut st = DockPreviewState::default();
    let center2 = DockPreviewState::slot_center_x(2);
    st.set_hover_x(Some(center2), false);
    st.snap_envelope(1.0);

    let transforms = st.transforms(false);
    assert_eq!(transforms.len(), st.items.len());
    // Peak magnification occurs strictly at hovered center slot 2.
    assert!((transforms[2].scale - DOCK_PREVIEW_MAX_SCALE).abs() < 1e-4);
    assert!(transforms[1].scale > 1.0 && transforms[1].scale < transforms[2].scale);
    assert!(transforms[3].scale > 1.0 && transforms[3].scale < transforms[2].scale);
    for t in &transforms {
        assert_eq!(t.icon_offset_y, 0.0);
        assert_eq!(t.dot_offset_y, 0.0);
    }

    // Reduce motion disables magnification cleanly.
    let rm_transforms = st.transforms(true);
    for t in rm_transforms {
        assert_eq!(t.scale, 1.0);
        assert_eq!(t.offset_x, 0.0);
    }

    // Verify in Rune Runtime that 4x4 running dots share exact baseline Y with and without fisheye.
    fn dock_view(hovered: &Option<usize>, _: &mut Cx<Option<usize>>) -> El {
        let theme = MacTheme::dark();
        col().w_full().h_full().center().child(
            MacDockPreview::new(DockPreviewState::default())
                .key("dock-preview")
                .hovered_slot(*hovered)
                .build(&theme),
        )
    }

    let mut rt = Runtime::new(None, dock_view, (500.0, 120.0), Env::new(true, 1.5));
    rt.frame(0.0);
    let (pill_rest, _) = rt.presented("mac-dock-preview-pill").expect("pill");
    assert!((pill_rest[3] - 55.0).abs() < 0.5);
    let (slot0, _) = rt.presented("mac-dock-preview-slot-finder").expect("slot0");
    assert_eq!((slot0[2].round(), slot0[3].round()), (36.0, 47.0));
    let dot0_rest_y = rt.presented("mac-dock-preview-dot-finder").expect("dot0").0[1];
    let dot2_rest_y = rt.presented("mac-dock-preview-dot-docs").expect("dot2").0[1];
    let dot3_rest_y = rt.presented("mac-dock-preview-dot-music").expect("dot3").0[1];
    assert!((dot0_rest_y - dot2_rest_y).abs() < 1e-3);
    assert!((dot0_rest_y - dot3_rest_y).abs() < 1e-3);

    rt.update(|h, _| *h = Some(2));
    rt.frame(0.0);
    let (pill_hover, _) = rt.presented("mac-dock-preview-pill").expect("pill hover");
    assert!(
        pill_hover[2] > pill_rest[2] + 10.0,
        "pill must expand horizontally on fisheye"
    );
    let dot0_hover_y = rt.presented("mac-dock-preview-dot-finder").expect("dot0h").0[1];
    let dot2_hover_y = rt.presented("mac-dock-preview-dot-docs").expect("dot2h").0[1];
    let dot3_hover_y = rt.presented("mac-dock-preview-dot-music").expect("dot3h").0[1];
    assert!((dot0_hover_y - dot0_rest_y).abs() < 1e-3);
    assert!((dot2_hover_y - dot0_rest_y).abs() < 1e-3);
    assert!((dot3_hover_y - dot0_rest_y).abs() < 1e-3);

    // Verify interactive pointer sweep triggers fisheye magnification in Runtime.
    struct InteractiveDock {
        dock: DockPreviewState,
    }
    fn interactive_view(s: &InteractiveDock, _: &mut Cx<InteractiveDock>) -> El {
        let theme = MacTheme::dark();
        MacDockPreview::new(s.dock.clone())
            .key("interactive-dock")
            .build_interactive(&theme, |st: &mut InteractiveDock| &mut st.dock)
    }
    let mut rt_int = Runtime::new(
        InteractiveDock {
            dock: DockPreviewState::default(),
        },
        interactive_view,
        (500.0, 120.0),
        Env::new(true, 1.0),
    );
    rt_int.frame(0.0);
    let (x, y) = rt_int.find("mac-dock-preview-slot-docs").expect("docs slot");
    rt_int.pointer_move(x, y);
    rt_int.frame(0.0);
    assert!(rt_int.state.dock.hovered_index.is_some());
    for _ in 0..10 {
        rt_int.state.dock.step(1.0 / 60.0, false);
    }
    assert!(rt_int.state.dock.envelope_alpha() > 0.5);
}

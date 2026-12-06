use super::*;
use std::time::Duration;
use rune::{Cx, Env, Mods, Runtime};
use rune::{El, Key, KeyEvent, col};
use crate::interaction::RUBBER_BAND_CONTROL_LIMIT;
use crate::theme::MacTheme;
use crate::tokens::sizes::{ControlSize, SwitchSizeMetrics};
use std::time::Instant;

#[derive(Default)]
struct App {
    sw: bool,
    chk: CheckState,
    radio_idx: usize,
}

fn rect_of(rt: &Runtime<App>, key: &str) -> [f32; 4] {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key))
        .expect("keyed element")
        .rect
}

#[test]
fn switch_magnify_lens_geometry_matches_exact_macos27_five_size_overhang() {
    let expected = [
        (ControlSize::Mini, (21.0, 13.0), (33.0, 20.0), -5.0, 8.0, -2.0),
        (ControlSize::Small, (26.0, 16.0), (40.0, 26.0), -5.0, 9.0, -3.0),
        (ControlSize::Medium, (32.0, 20.0), (50.0, 31.0), -6.0, 10.0, -3.5),
        (ControlSize::Large, (38.0, 24.0), (59.0, 37.0), -6.5, 11.5, -4.5),
        (ControlSize::ExtraLarge, (47.0, 30.0), (73.0, 46.0), -9.0, 16.0, -5.0),
    ];

    for (sz, (rw, rh), (cw, ch), off_x, on_x, cy) in expected {
        let m = SwitchSizeMetrics::for_size(sz);
        let (rest_off, clicked_off) = MacSwitch::knob_geometries(m, false);
        let (rest_on, clicked_on) = MacSwitch::knob_geometries(m, true);

        assert_eq!((rest_off[2], rest_off[3]), (rw, rh), "rest size {sz:?}");
        assert_eq!((clicked_off[2], clicked_off[3]), (cw, ch), "clicked size {sz:?}");
        assert!((clicked_off[0] - off_x).abs() < 1e-4, "off_x {sz:?}: {}", clicked_off[0]);
        assert!((clicked_on[0] - on_x).abs() < 1e-4, "on_x {sz:?}: {}", clicked_on[0]);
        assert!((clicked_off[1] - cy).abs() < 1e-4, "cy {sz:?}: {}", clicked_off[1]);
        assert!(clicked_on[0] < rest_on[0], "clicked on overhangs inward too {sz:?}");
    }
}

#[test]
fn switch_interaction_physics_supports_prepress_rubberband_stretch_and_flick() {
    let t0 = Instant::now();
    let mut inter = MacSwitchInteraction::new(false);

    // Press engages MagnifyLens and pre-press micro-retraction to 0.06.
    inter.pointer_down_at(t0, [10.0, 10.0], 18.0, false, false);
    assert!((inter.position.target() - 0.06).abs() < 1e-5);
    assert!((inter.glass.active_spring.target() - 1.0).abs() < 1e-5);

    // Drag far right past 1.0 -> rubber-band caps below 1.09, velocity stretches scale_x > 1.0.
    inter.pointer_move_at(t0 + Duration::from_millis(20), [28.0, 10.0], true, false);
    inter.pointer_move_at(t0 + Duration::from_millis(40), [46.0, 10.0], true, false);
    let sample = inter.step(1.0 / 60.0, false);
    assert!(sample.position > 1.0 && sample.position < 1.0 + RUBBER_BAND_CONTROL_LIMIT);
    assert!(sample.scale_x > 1.0 && sample.scale_x <= 1.14);
    assert!((sample.scale_x * sample.scale_y * sample.scale_y - 1.0).abs() < 1e-4);

    // Release commits On and collapses MagnifyLens.
    let committed = inter.pointer_up_at(t0 + Duration::from_millis(50), [46.0, 10.0], true, false);
    assert_eq!(committed, Some(true));
    assert_eq!(inter.glass.active_spring.target(), 0.0);

    // Flick test from Off: move only 40% of travel quickly -> inertial projection crosses 0.5!
    let mut flick = MacSwitchInteraction::new(false);
    flick.pointer_down_at(t0, [0.0, 10.0], 20.0, false, false);
    flick.pointer_move_at(t0 + Duration::from_millis(20), [8.0, 10.0], true, false);
    let flick_res = flick.pointer_up_at(t0 + Duration::from_millis(30), [8.0, 10.0], true, false);
    assert_eq!(flick_res, Some(true), "fast 40% flick must project past 0.5");

    // Reduce Motion suppresses pre-press & velocity stretch and snaps immediately.
    let mut rm = MacSwitchInteraction::new(false);
    rm.pointer_down_at(t0, [0.0, 10.0], 20.0, false, true);
    let s_rm = rm.step(1.0 / 60.0, true);
    assert_eq!(s_rm.scale_x, 1.0);
    assert_eq!(s_rm.scale_y, 1.0);
    assert_eq!(s_rm.lens_presence, 1.0);
}

#[test]
fn checkbox_and_radio_armed_press_escape_cancel_and_mixed_state_work() {
    let mut arm = MacPressArmInteraction::new(false);
    arm.pointer_down([8.0, 8.0], false);
    assert!((arm.scale.target() - 0.94).abs() < 1e-5);
    arm.pointer_move([80.0, 8.0], false, false);
    assert!((arm.scale.target() - 1.0).abs() < 1e-5);
    assert!(!arm.pointer_up([80.0, 8.0], false, false));

    arm.pointer_down([8.0, 8.0], false);
    arm.cancel(false);
    assert!((arm.scale.target() - 1.0).abs() < 1e-5);

    // Tri-state MacRadio Mixed renders centered dash with official RADIO_SPACING.
    fn radio_view(_: &(), _: &mut Cx<()>) -> El {
        let th = MacTheme::light();
        MacRadio::with_state("Mixed Option", CheckState::Mixed)
            .key("rad-mix")
            .build(&th)
    }
    let mut r_rt = Runtime::new((), radio_view, (200.0, 60.0), Env::new(false, 1.0));
    r_rt.frame(0.0);
    let dash = r_rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("dash"))
        .expect("mixed radio renders dash");
    assert!((dash.rect[2] - 6.5).abs() < 0.1 && (dash.rect[3] - 2.0).abs() < 0.1);
    let ctrl = r_rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("control"))
        .expect("radio control");
    let content = r_rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("content"))
        .expect("radio label content");
    assert!(
        ((content.rect[0] - (ctrl.rect[0] + ctrl.rect[2])) - 3.0).abs() < 0.25,
        "Medium radio label gap must equal RADIO_SPACING = 3.0 DIP"
    );
}

#[test]
fn switch_checkbox_and_radio_group_interact_cleanly() {
    fn view(s: &App, _: &mut Cx<App>) -> El {
        let th = MacTheme::dark();
        col()
            .gap(10.0)
            .child(
                MacSwitch::new(s.sw)
                    .key("sw")
                    .label("Wi-Fi")
                    .on_toggle(|s: &mut App| s.sw = !s.sw)
                    .build(&th),
            )
            .child(
                MacCheckbox::new(s.chk)
                    .key("chk")
                    .label("Enable")
                    .on_toggle(|s: &mut App| s.chk = s.chk.toggled())
                    .build(&th),
            )
            .child(
                MacRadioGroup::new(&["One", "Two", "Three"], Some(s.radio_idx))
                    .key("rg")
                    .on_select(|s: &mut App, i| s.radio_idx = i)
                    .build(&th),
            )
    }

    let mut rt = Runtime::new(
        App {
            sw: false,
            chk: CheckState::Mixed,
            radio_idx: 0,
        },
        view,
        (320.0, 280.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let swr = rect_of(&rt, "sw");
    rt.pointer_down(swr[0] + 10.0, swr[1] + swr[3] * 0.5);
    rt.pointer_up(swr[0] + 10.0, swr[1] + swr[3] * 0.5);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.sw);

    let ckr = rect_of(&rt, "chk");
    rt.pointer_down(ckr[0] + 8.0, ckr[1] + ckr[3] * 0.5);
    rt.pointer_up(ckr[0] + 8.0, ckr[1] + ckr[3] * 0.5);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.chk, CheckState::Checked);

    let r2 = rect_of(&rt, "radio-2");
    rt.pointer_down(r2[0] + 8.0, r2[1] + r2[3] * 0.5);
    rt.pointer_up(r2[0] + 8.0, r2[1] + r2[3] * 0.5);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.radio_idx, 2);

    // Arrow key inside focused RadioGroup wraps around from 2 -> 0.
    rt.update(|_, tx| tx.focus("radio-2", true));
    rt.frame(0.0);
    rt.key(KeyEvent {
        key: Key::Down,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.radio_idx, 0);
}

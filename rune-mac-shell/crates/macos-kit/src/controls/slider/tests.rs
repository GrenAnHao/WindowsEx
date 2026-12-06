use super::*;
use crate::interaction::RUBBER_BAND_CONTROL_LIMIT;
use crate::theme::{MacTheme, SurfaceContext};
use crate::tokens::sizes::{ControlSize, SliderSizeMetrics};
use rune::{Cx, El, Env, Key, KeyEvent, Mods, Runtime, col};

#[derive(Default)]
struct App {
    val: f32,
    done: bool,
    dial: f32,
}

fn rect_of(rt: &Runtime<App>, key: &str) -> [f32; 4] {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key))
        .expect("keyed element")
        .rect
}

#[test]
fn slider_track_heights_orthogonal_center_ticked_and_detents_work() {
    assert_eq!(MacSlider::track_height(ControlSize::Mini), 4.0);
    assert_eq!(MacSlider::track_height(ControlSize::Small), 4.0);
    assert_eq!(MacSlider::track_height(ControlSize::Medium), 4.0);
    assert_eq!(MacSlider::track_height(ControlSize::Large), 6.0);
    assert_eq!(MacSlider::track_height(ControlSize::ExtraLarge), 6.0);

    // Mini & Small ticked knobs (including CenterBiasedTicked column 4!) are vertical pills.
    let mini = SliderSizeMetrics::for_size(ControlSize::Mini);
    assert_eq!(
        MacSlider::knob_dimensions(mini, SliderMode::CenterBiasedTicked { count: 5 }),
        (8.0, 16.0, 10.0, 20.0)
    );
    let small = SliderSizeMetrics::for_size(ControlSize::Small);
    assert_eq!(
        MacSlider::knob_dimensions(small, SliderMode::CenterBiasedTicked { count: 5 }),
        (10.0, 18.0, 13.0, 23.0)
    );

    // Magnetic detent captures within ±3.5px of 0.5, and Option/Alt fine_scrub disables it.
    let travel = 160.0;
    let near_center = 0.5 + 1.5 / travel;
    let snapped = apply_slider_magnetic_detent(near_center, travel, true, None, false);
    assert!((snapped - 0.5).abs() < 1e-5, "expected center detent snap, got {snapped}");
    let unsnapped = apply_slider_magnetic_detent(near_center, travel, true, None, true);
    assert!((unsnapped - near_center).abs() < 1e-6, "fine_scrub must bypass detents");

    // MacSliderInteraction: grab-offset zero-jump vs track fly-in, Alt 0.25x fine-scrub, rubber-band.
    let mut inter = MacSliderInteraction::new(0.5, true, Some(5));
    let (jump_on_knob, hit_knob) = inter.pointer_down(104.0, 12.0, 200.0, 20.0, 0.5, false, false);
    assert!(hit_knob);
    assert!(jump_on_knob.is_none(), "grabbing knob must not jump");
    assert!((inter.grab_offset_x() - 4.0).abs() < 1e-4);

    let (fine_frac, _) = inter.pointer_move(124.0, 12.0, true, false);
    // +20px * 0.25 / 180px travel = +0.02777...
    assert!((fine_frac - (0.5 + 5.0 / 180.0)).abs() < 1e-3, "Alt 0.25x fine-scrub: {fine_frac}");

    let (clamped_hi, vis_hi) = inter.pointer_move(400.0, 12.0, false, false);
    assert_eq!(clamped_hi, 1.0);
    assert!(vis_hi > 1.0 && vis_hi < 1.0 + RUBBER_BAND_CONTROL_LIMIT);
}

#[test]
fn dial_official_diameters_zero_ticks_and_vertical_linear_drag_hard_stops() {
    assert_eq!(MacDial::official_diameter(ControlSize::Mini), 16.0);
    assert_eq!(MacDial::official_diameter(ControlSize::Small), 20.0);
    assert_eq!(MacDial::official_diameter(ControlSize::Medium), 24.0);
    assert_eq!(MacDial::official_diameter(ControlSize::Large), 28.0);
    assert_eq!(MacDial::official_diameter(ControlSize::ExtraLarge), 36.0);

    // Vertical linear drag: 150px up = full range; Shift = 0.2x; hard stops -135..+135 + ±6° rubber-band.
    let mut dial = MacDialInteraction::new(0.5, false);
    assert!((dial.visual_angle_deg() - 0.0).abs() < 1e-4);
    dial.pointer_down([12.0, 12.0], 0.5, false);
    let (f1, deg1) = dial.pointer_move([12.0, 12.0 - 75.0], false, false);
    assert!((f1 - 1.0).abs() < 1e-4);
    assert!((deg1 - 135.0).abs() < 1e-3);
    // Dragging further up past max applies +6° rubber-band without jumping to -135°!
    let (f_over, deg_over) = dial.pointer_move([12.0, 12.0 - 300.0], false, false);
    assert_eq!(f_over, 1.0);
    assert!(deg_over > 135.0 && deg_over < 135.0 + DIAL_RUBBER_BAND_MAX_DEG);

    // Shift 0.2x fine-scrub from midpoint: 75px up moves only 0.10 instead of 0.50.
    let mut fine = MacDialInteraction::new(0.5, false);
    fine.pointer_down([12.0, 12.0], 0.5, true);
    let (f_shift, _) = fine.pointer_move([12.0, 12.0 - 75.0], true, false);
    assert!((f_shift - 0.60).abs() < 1e-3, "Shift 0.2x fine dial: {f_shift}");
}

#[test]
fn slider_magnify_lens_metrics_and_modes_work() {
    let med = SliderSizeMetrics::for_size(ControlSize::Medium);
    assert_eq!(
        MacSlider::knob_dimensions(med, SliderMode::Continuous),
        (20.0, 16.0, 25.0, 20.0)
    );
    let mini = SliderSizeMetrics::for_size(ControlSize::Mini);
    assert_eq!(
        MacSlider::knob_dimensions(mini, SliderMode::Ticked { count: 5 }),
        (8.0, 16.0, 10.0, 20.0)
    );

    fn view(s: &App, _: &mut Cx<App>) -> El {
        let th = MacTheme::dark();
        col()
            .padding(16.0)
            .gap(12.0)
            .child(
                MacSlider::new("sl", s.val)
                    .range(0.0..=100.0)
                    .center_biased(true)
                    .ticks(Some(5))
                    .width(200.0)
                    .dragging(!s.done)
                    .on_change(|s: &mut App, v, done| {
                        s.val = v;
                        s.done = done;
                    })
                    .build(&th),
            )
            .child(
                MacDial::new("dial", s.dial)
                    .range(0.0..=100.0)
                    .context(SurfaceContext::OverGlass)
                    .on_change(|s: &mut App, v, _| s.dial = v)
                    .build(&th),
            )
    }

    let mut rt = Runtime::new(
        App {
            val: 50.0,
            done: true,
            dial: 50.0,
        },
        view,
        (320.0, 240.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    // Verify CenterBiased + Ticked has BOTH on-track midline and sub-track Tick - Center,
    // and MacDial has official 24 DIP Medium diameter with ZERO internal tick dots.
    assert!(rt.elements().iter().any(|e| e.key.as_deref() == Some("center-midline-track")));
    assert!(rt.elements().iter().any(|e| e.key.as_deref() == Some("center-midline")));
    assert!(
        !rt.elements()
            .iter()
            .any(|e| e.key.as_deref().is_some_and(|k| k.starts_with("dial-tick-"))),
        "MacDial must have zero fabricated internal tick dots"
    );
    let dr = rect_of(&rt, "dial");
    assert!((dr[2] - 24.0).abs() < 0.1 && (dr[3] - 24.0).abs() < 0.1);
    let pip = rect_of(&rt, "dial-pip");
    assert!((pip[2] - DIAL_PIP_WIDTH_DIP).abs() < 0.1);

    let r = rect_of(&rt, "sl");
    let y = r[1] + r[3] * 0.5;
    // Drag right and cancel via Escape -> value reverts to 50.0.
    rt.pointer_down(r[0] + r[2] - 12.0, y);
    rt.pointer_move(r[0] + r[2] - 6.0, y);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.val > 80.0);
    assert!(!rt.state.done);
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
    assert!((rt.state.val - 50.0).abs() < 1e-4);
    assert!(rt.state.done);
    rt.pointer_up(r[0] + r[2] - 6.0, y);
    rt.frame(1.0 / 60.0);

    // Dial vertical upward drag of 75px moves from 50.0 -> 100.0 (150px full range).
    let dcx = dr[0] + dr[2] * 0.5;
    let dcy = dr[1] + dr[3] * 0.5;
    rt.pointer_down(dcx, dcy);
    rt.pointer_move(dcx, dcy - 75.0);
    rt.pointer_up(dcx, dcy - 75.0);
    rt.frame(1.0 / 60.0);
    assert!(
        (rt.state.dial - 100.0).abs() < 1.5,
        "vertical 75px upward drag should reach 100, got {}",
        rt.state.dial
    );
}

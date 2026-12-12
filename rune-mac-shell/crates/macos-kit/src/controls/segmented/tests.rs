use super::*;
use crate::interaction::{PointerEndOutcome, RUBBER_BAND_CONTROL_LIMIT};
use crate::theme::MacTheme;
use rune::{Cx, El, Env, Runtime, col};

#[derive(Default)]
struct App {
    selected: usize,
    actions: Vec<usize>,
}

fn rect_of(rt: &Runtime<App>, key: &str) -> [f32; 4] {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key))
        .expect("keyed element")
        .rect
}

#[test]
fn adjacent_separators_auto_hide_around_selected_hovered_and_scrubbed_segments() {
    assert!(!MacSegmentedControl::is_separator_visible(Some(0), 0));
    assert!(MacSegmentedControl::is_separator_visible(Some(0), 1));
    assert!(MacSegmentedControl::is_separator_visible(Some(0), 2));

    assert!(!MacSegmentedControl::is_separator_visible(Some(1), 0));
    assert!(!MacSegmentedControl::is_separator_visible(Some(1), 1));
    assert!(MacSegmentedControl::is_separator_visible(Some(1), 2));

    assert!(MacSegmentedControl::is_separator_visible(None, 0));
    assert!(MacSegmentedControl::is_separator_visible(None, 1));

    // Hovering or scrubbing segment 2 hides separators 1 and 2 (`interactions.md` §1.4).
    assert!(!MacSegmentedControl::is_separator_visible_with_hover(
        Some(0),
        Some(2),
        None,
        1
    ));
    assert!(!MacSegmentedControl::is_separator_visible_with_hover(
        Some(0),
        Some(2),
        None,
        2
    ));
    assert!(!MacSegmentedControl::is_separator_visible_with_hover(
        Some(0),
        None,
        Some(3),
        2
    ));
}

#[test]
fn light_track_is_translucent_and_overglass_selected_is_full_height() {
    let light = MacTheme::light();
    let track = MacSegmentedControl::resolved_track_fill(&light);
    // `#000@0.02 + #000@0.08` -> alpha = 0.0984 (NOT opaque #E5E5EA@0.92).
    assert!((track.a - 0.0984).abs() < 1e-3, "expected ~0.0984, got {}", track.a);

    // Reduce Transparency switches track to >= 0.95 opaque matte.
    let rt_light = MacTheme::light().with_reduce_transparency(true);
    assert!(MacSegmentedControl::resolved_track_fill(&rt_light).a >= 0.95);

    fn view(_: &App, _: &mut Cx<App>) -> El {
        let og = MacTheme::dark().over_glass();
        let inactive = MacTheme::light();
        col()
            .gap(8.0)
            .child(
                MacSegmentedControl::new(&["One", "Two", "Three"], Some(1))
                    .key("seg-og")
                    .style(SegmentedStyle::Accent)
                    .width(210.0)
                    .build(&og),
            )
            .child(
                MacSegmentedControl::new(&["A", "B", "C"], Some(0))
                    .key("seg-inact")
                    .style(SegmentedStyle::Accent)
                    .window_active(false)
                    .width(180.0)
                    .build(&inactive),
            )
            .child(
                MacSegmentedControl::new(&["Side", "Onion", "Diff"], Some(1))
                    .key("seg-elev")
                    .width(210.0)
                    .build(&inactive),
            )
    }

    let mut rt = Runtime::new(App::default(), view, (260.0, 140.0), Env::new(true, 1.5));
    rt.frame(0.0);
    let seg_og = rect_of(&rt, "seg-og");
    let seg_inact = rect_of(&rt, "seg-inact");
    let seg_elev = rect_of(&rt, "seg-elev");
    // Accent Over-Glass & Inactive indicators are flush full-height (`24.0pt`), while
    // default `Elevated` indicator is cleanly inset (`24.0 - 3.0 = 21.0pt`).
    let indicators: Vec<[f32; 4]> = rt
        .elements()
        .into_iter()
        .filter(|e| e.key.as_deref() == Some("indicator"))
        .map(|e| e.rect)
        .collect();
    assert_eq!(indicators.len(), 3);
    assert!((indicators[0][3] - seg_og[3]).abs() < 0.1);
    assert!((indicators[1][3] - seg_inact[3]).abs() < 0.1);
    assert!((indicators[2][3] - (seg_elev[3] - 3.0)).abs() < 0.25);
}

#[test]
fn press_and_scrub_roaming_lens_rubber_bands_and_snaps_to_max_overlap() {
    let segs = [(0.0, 60.0), (60.0, 60.0), (120.0, 60.0)];
    let mut scrub = MacSegmentedScrubState::new(0.0, 60.0);
    scrub.begin_press([30.0, 12.0], Some(0), &segs, false);
    assert!(scrub.is_scrubbing());

    // Step lens liquefaction (`active_spring -> 1.0`).
    for _ in 0..20 {
        scrub.step(1.0 / 60.0, false);
    }
    assert!(scrub.lens_presence() > 0.8);

    // Scrub past right edge -> rubber-band damped past 120.0 but bounded.
    scrub.update_pointer([260.0, 12.0], false, &segs, false);
    for _ in 0..20 {
        scrub.step(1.0 / 60.0, false);
    }
    let (rx, _) = scrub.indicator_rect();
    assert!(rx > 120.0 && rx < 120.0 + 180.0 * RUBBER_BAND_CONTROL_LIMIT + 1.0);
    assert_eq!(scrub.active_segment(), Some(2));

    // Release snaps to segment 2 and collapses MagnifyLens.
    let (outcome, chosen) = scrub.end_press([150.0, 12.0], true, &segs, false);
    assert_eq!(outcome, PointerEndOutcome::DragEnded);
    assert_eq!(chosen, Some(2));
    assert!(!scrub.is_scrubbing());
    for _ in 0..60 {
        scrub.step(1.0 / 60.0, false);
    }
    assert!((scrub.indicator_rect().0 - 120.0).abs() < 0.5);
    assert!(scrub.lens_presence() < 0.01);
    assert!(!scrub.is_animating());
}

#[test]
fn selectable_and_action_modes_handle_clicks() {
    fn view(s: &App, _: &mut Cx<App>) -> El {
        let th = MacTheme::light();
        col()
            .gap(8.0)
            .child(
                MacSegmentedControl::new(&["List", "Grid", "Column", "Gallery"], Some(s.selected))
                    .key("seg-sel")
                    .width(240.0)
                    .on_select(|s: &mut App, idx| s.selected = idx)
                    .build(&th),
            )
            .child(
                MacSegmentedControl::new(&["Back", "Forward"], None)
                    .key("seg-act")
                    .mode(SegmentedMode::Action)
                    .width(120.0)
                    .on_select(|s: &mut App, idx| s.actions.push(idx))
                    .build(&th),
            )
    }

    let mut rt = Runtime::new(App::default(), view, (320.0, 120.0), Env::new(false, 1.0));
    rt.frame(0.0);

    let sr = rect_of(&rt, "seg-sel");
    // Click 3rd segment (index 2).
    rt.pointer_down(sr[0] + sr[2] * 0.65, sr[1] + sr[3] * 0.5);
    rt.pointer_up(sr[0] + sr[2] * 0.65, sr[1] + sr[3] * 0.5);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.selected, 2);

    let ar = rect_of(&rt, "seg-act");
    rt.pointer_down(ar[0] + ar[2] * 0.75, ar[1] + ar[3] * 0.5);
    rt.pointer_up(ar[0] + ar[2] * 0.75, ar[1] + ar[3] * 0.5);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.actions, vec![1]);

    // Verify keyed segmented controls emit disambiguated `{key}-segment-{i}` child keys.
    let elems = rt.elements();
    assert!(elems.iter().any(|e| e.key.as_deref() == Some("seg-sel-segment-0")));
    assert!(elems.iter().any(|e| e.key.as_deref() == Some("seg-sel-segment-3")));
    assert!(elems.iter().any(|e| e.key.as_deref() == Some("seg-act-segment-1")));
}

#[test]
fn fill_width_proportional_segments_align_indicator_on_frame0_and_frame1() {
    fn view(_: &App, _: &mut Cx<App>) -> El {
        let th = MacTheme::light();
        col().w(284.0).child(
            MacSegmentedControl::new(&["Mini", "Sm", "Med", "Lg", "XL"], Some(2))
                .key("seg-fill")
                .fill_width(true)
                .build(&th),
        )
    }

    let mut rt = Runtime::new(App::default(), view, (320.0, 80.0), Env::new(false, 1.5));
    // Frame 0 (`t = 0.0`): indicator must ALREADY sit centered inside segment 2 (`Med`), never on `Sm`.
    rt.frame(0.0);
    let seg2_f0 = rect_of(&rt, "seg-fill-segment-2");
    let ind_f0 = rect_of(&rt, "indicator-slot");
    assert!(
        (ind_f0[0] - seg2_f0[0]).abs() < 0.5 && (ind_f0[2] - seg2_f0[2]).abs() < 0.5,
        "Frame-0 fill_width indicator drifted off segment 2: ind={ind_f0:?} vs seg2={seg2_f0:?}"
    );

    // Frame 1 (`t = 1/60s`): transition to measured absolute rect must snap instantaneously (zero fly-in).
    rt.frame(1.0 / 60.0);
    let seg2_f1 = rect_of(&rt, "seg-fill-segment-2");
    let ind_f1 = rect_of(&rt, "indicator-slot");
    assert!(
        (ind_f1[0] - seg2_f1[0]).abs() < 0.5 && (ind_f1[2] - seg2_f1[2]).abs() < 0.5,
        "Frame-1 fill_width indicator flew instead of snapping: ind={ind_f1:?} vs seg2={seg2_f1:?}"
    );
}

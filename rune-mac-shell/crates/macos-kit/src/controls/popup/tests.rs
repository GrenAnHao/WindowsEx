use super::*;
use crate::theme::MacTheme;
use rune::{Cx, El, Env, Runtime, col};

#[derive(Default)]
struct App {
    selected: usize,
    open_pop: bool,
    open_pull: bool,
    pulled: Option<String>,
}

fn rect_of(rt: &Runtime<App>, key: &str) -> [f32; 4] {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key))
        .expect("keyed element")
        .rect
}

#[test]
fn popup_chevron_only_is_square_circle_and_pulldown_menus_work() {
    fn view(s: &App, _: &mut Cx<App>) -> El {
        let th = MacTheme::light();
        let mut layer = Vec::new();
        let pop = MacPopUpButton::chevron_only("pop", &["Low", "Medium", "High"], Some(s.selected))
            .open(s.open_pop)
            .on_toggle(|s: &mut App| s.open_pop = !s.open_pop)
            .on_select(|s: &mut App, idx, _| {
                s.selected = idx;
                s.open_pop = false;
            })
            .build_with_layer(&th, &mut layer);
        let pull = MacPullDownButton::new("pull", "Actions", &["Duplicate", "Export"])
            .open(s.open_pull)
            .on_toggle(|s: &mut App| s.open_pull = !s.open_pull)
            .on_select(|s: &mut App, _, lbl| {
                s.pulled = Some(lbl.to_owned());
                s.open_pull = false;
            })
            .build_with_layer(&th, &mut layer);

        col().padding(12.0).gap(12.0).child(pop).child(pull).children(layer)
    }

    let mut rt = Runtime::new(App::default(), view, (320.0, 260.0), Env::new(false, 1.0));
    rt.frame(0.0);

    // Label-less Pop-Up is strictly circular `h × h` (`24 × 24` at Medium).
    let pr = rect_of(&rt, "pop");
    assert!((pr[2] - 24.0).abs() < 0.2 && (pr[3] - 24.0).abs() < 0.2, "got {pr:?}");
    rt.pointer_down(pr[0] + pr[2] * 0.5, pr[1] + pr[3] * 0.5);
    rt.pointer_up(pr[0] + pr[2] * 0.5, pr[1] + pr[3] * 0.5);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.open_pop);

    // Open menu sits 6.0pt below trigger bottom edge (`T3-P1-10`) and materializes at full 1.0
    // Frame-0 opacity with zero slow fade-in.
    let mr = rect_of(&rt, "pop-menu");
    let (_, menu_op) = rt.presented("pop-menu").expect("pop-menu presented");
    assert!(
        menu_op >= 0.999,
        "PopUpButton dropdown must open at 1.0 opacity on Frame 0, got {menu_op}"
    );
    assert!(
        (mr[1] - (pr[1] + pr[3] + POPUP_MENU_ANCHOR_GAP_DIP)).abs() < 1.0,
        "expected 6.0pt gap, trigger={pr:?}, menu={mr:?}"
    );

    let o2 = rect_of(&rt, "popup-opt-2");
    rt.pointer_down(o2[0] + o2[2] * 0.5, o2[1] + o2[3] * 0.5);
    rt.pointer_up(o2[0] + o2[2] * 0.5, o2[1] + o2[3] * 0.5);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.selected, 2);
    assert!(!rt.state.open_pop);
}

#[test]
fn dual_mode_trigger_and_popup_checked_row_baseline_alignment_match_spec() {
    // 1. Short click (< 200ms) opens on MouseDown and stays open on MouseUp; 2nd click commits.
    let mut trig = PopupMenuTriggerSession::new();
    assert!(trig.on_trigger_mouse_down(1000));
    assert!(trig.is_open());
    assert_eq!(trig.on_mouse_up(1120, None), PopupTriggerRelease::StayOpen);
    assert_eq!(trig.phase(), PopupTriggerPhase::OpenStay);
    assert_eq!(trig.on_mouse_up(1400, Some(2)), PopupTriggerRelease::CommitItem(2));
    assert!(!trig.is_open());

    // 2. Press-Drag-Release (>= 200ms) commits hovered item in one stroke or dismisses outside.
    assert!(trig.on_trigger_mouse_down(2000));
    assert_eq!(trig.on_mouse_up(2260, Some(1)), PopupTriggerRelease::CommitItem(1));
    assert!(!trig.is_open());

    assert!(trig.on_trigger_mouse_down(3000));
    assert_eq!(trig.on_mouse_up(3300, None), PopupTriggerRelease::Dismiss);
    assert!(!trig.is_open());

    // 3. Pop-Up checked row aligns 1:1 with button baseline (`button_y = 200, h = 24, sel = 2`).
    let aligned = compute_popup_checked_row_alignment(200.0, 24.0, 2, 24.0, 5.0, 5, 0.0, 600.0);
    assert!(aligned.baseline_aligned);
    assert!((aligned.checked_row_y - 200.0).abs() < 1e-4);
    assert!((aligned.menu_top_y - (200.0 - 5.0 - 48.0)).abs() < 1e-4);
    assert!(!aligned.show_top_overflow_arrow && !aligned.show_bottom_overflow_arrow);

    // Near top screen edge -> clamps and flags top overflow arrow.
    let clamped = compute_popup_checked_row_alignment(16.0, 24.0, 4, 24.0, 5.0, 6, 0.0, 400.0);
    assert!(!clamped.baseline_aligned);
    assert_eq!(clamped.menu_top_y, 0.0);
    assert!(clamped.show_top_overflow_arrow);
}

#[test]
fn clicking_popup_or_pulldown_releases_previous_text_field_focus() {
    use crate::controls::MacTextField;
    use rune::TextEdit;

    #[derive(Default)]
    struct FocusApp {
        edit: TextEdit,
        open_pop: bool,
        open_pull: bool,
        focus_events: Vec<bool>,
    }

    fn view(s: &FocusApp, _: &mut Cx<FocusApp>) -> El {
        let th = MacTheme::dark();
        let mut layer = Vec::new();
        let tf = MacTextField::new(&s.edit)
            .key("tf")
            .label("Name")
            .width(Some(180.0))
            .on_edit(|s: &mut FocusApp| &mut s.edit)
            .on_focus(|s: &mut FocusApp, f, _| s.focus_events.push(f))
            .build(&th);
        let pop = MacPopUpButton::new("pop", &["Automatic", "Matte Opaque"], Some(0))
            .open(s.open_pop)
            .on_toggle(|s: &mut FocusApp| s.open_pop = !s.open_pop)
            .build_with_layer(&th, &mut layer);
        let pull = MacPullDownButton::new("pull", "Actions", &["Export"])
            .open(s.open_pull)
            .on_toggle_tx(|s: &mut FocusApp, _tx| s.open_pull = !s.open_pull)
            .build_with_layer(&th, &mut layer);
        col().padding(12.0).gap(12.0).child(tf).child(pop).child(pull).children(layer)
    }

    let mut rt = Runtime::new(FocusApp::default(), view, (320.0, 240.0), Env::new(true, 1.0));
    rt.frame(0.0);

    let rect = |rt: &Runtime<FocusApp>, k: &str| {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(k))
            .unwrap()
            .rect
    };

    // Focus text field first.
    let tfr = rect(&rt, "tf");
    rt.pointer_down(tfr[0] + 20.0, tfr[1] + tfr[3] * 0.5);
    rt.pointer_up(tfr[0] + 20.0, tfr[1] + tfr[3] * 0.5);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.edit.focused, "text field should gain focus");

    // Click PopUpButton -> opens popup AND cleanly blurs text field.
    let pr = rect(&rt, "pop");
    rt.pointer_down(pr[0] + pr[2] * 0.5, pr[1] + pr[3] * 0.5);
    rt.pointer_up(pr[0] + pr[2] * 0.5, pr[1] + pr[3] * 0.5);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.open_pop, "popup should open");
    assert!(
        !rt.state.edit.focused,
        "clicking MacPopUpButton must release focus from previously focused TextField"
    );
    assert_eq!(rt.state.focus_events.last(), Some(&false));

    // Re-focus text field, then click PullDownButton -> also cleanly blurs text field.
    rt.pointer_down(tfr[0] + 20.0, tfr[1] + tfr[3] * 0.5);
    rt.pointer_up(tfr[0] + 20.0, tfr[1] + tfr[3] * 0.5);
    rt.frame(2.0 / 60.0);
    assert!(rt.state.edit.focused);

    let plr = rect(&rt, "pull");
    rt.pointer_down(plr[0] + plr[2] * 0.5, plr[1] + plr[3] * 0.5);
    rt.pointer_up(plr[0] + plr[2] * 0.5, plr[1] + plr[3] * 0.5);
    rt.frame(3.0 / 60.0);
    assert!(rt.state.open_pull);
    assert!(
        !rt.state.edit.focused,
        "clicking MacPullDownButton must release focus from previously focused TextField"
    );
}

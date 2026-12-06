use std::sync::{Arc, Mutex};

use super::*;

#[test]
fn spotlight_calculator_focus_priority_and_keyboard_navigation() {
    let copied = Arc::new(Mutex::new(Vec::<String>::new()));
    let activated = Arc::new(Mutex::new(Vec::<String>::new()));
    let copied_cb = Arc::clone(&copied);
    let activated_cb = Arc::clone(&activated);

    let mut st = SpotlightState::new(SpotlightCallbacks {
        on_copy_calculator: Some(Arc::new(move |val| {
            copied_cb.lock().unwrap().push(val.to_string());
        })),
        on_activate_result: Some(Arc::new(move |id| {
            activated_cb.lock().unwrap().push(id.to_string());
        })),
        ..Default::default()
    });

    st.set_results(
        vec![SpotlightResultItem::new("calc", "Calculator", "Application")],
        Some("576".to_string()),
    );
    assert_eq!(st.focus, SpotlightFocus::Calculator);

    // Enter when calculator matches copies directly.
    st.activate_selected();
    assert_eq!(copied.lock().unwrap().as_slice(), &["576"]);
    assert!(activated.lock().unwrap().is_empty());

    // Down switches into application result list; Enter activates result.
    st.select_next();
    assert_eq!(st.focus, SpotlightFocus::Result(0));
    st.activate_selected();
    assert_eq!(activated.lock().unwrap().as_slice(), &["calc"]);

    // Up from Result(0) returns to Calculator banner.
    st.select_prev();
    assert_eq!(st.focus, SpotlightFocus::Calculator);
}

#[test]
fn spotlight_reopen_after_close_remounts_card_and_restores_full_opacity() {
    use rune::{Env, MotionElement, Runtime};

    fn card_opacity_and_scale(rt: &Runtime<SpotlightState>, generation: u64) -> (f32, f32) {
        let expected_key = format!("spotlight-card-{generation}");
        let mut elems = Vec::<MotionElement>::new();
        rt.motion_elements(&mut elems);
        let card = elems
            .iter()
            .find(|e| {
                rt.element_path(e.id)
                    .and_then(|(_, key)| key)
                    .is_some_and(|k| k == expected_key)
            })
            .unwrap_or_else(|| panic!("expected mounted element '{expected_key}'"));
        (card.opacity, card.scale)
    }

    // 1. Cold-start first open (`reset_for_open()` queued before Frame 1, `dt = 0.0`).
    let mut st = SpotlightState::new(SpotlightCallbacks::default());
    st.reset_for_open();
    let gen1 = st.open_generation;
    assert!(gen1 > 0);
    let mut rt = Runtime::new(
        st,
        spotlight_view,
        (SPOTLIGHT_WIDTH_DIP, 320.0),
        Env::new(true, 1.0),
    );
    let _ = rt.frame(0.0);
    for _ in 0..45 {
        rt.frame(1.0 / 60.0);
    }
    let (op1, sc1) = card_opacity_and_scale(&rt, gen1);
    assert!(
        op1 >= 0.99 && sc1 >= 0.99,
        "Open #1 rendered card must reach full opacity & scale, got opacity={op1} scale={sc1}"
    );

    // 2. Close -> Reopen under `release_gpu_when_closed` (`rt.settle_all()` before Frame 1,
    //    no intermediate frame drawn while closed).
    rt.update(|s, _| s.close());
    rt.update(|s, _| s.reset_for_open());
    let gen2 = rt.state.open_generation;
    assert_eq!(gen2, gen1.wrapping_add(1));
    rt.settle_all();
    rt.frame(0.0);
    for _ in 0..45 {
        rt.frame(1.0 / 60.0);
    }
    let (op2, sc2) = card_opacity_and_scale(&rt, gen2);
    assert!(
        op2 >= 0.99 && sc2 >= 0.99,
        "Open #2 (settled reopen) rendered card must reach full opacity & scale, got opacity={op2} scale={sc2}"
    );

    // 3. Close -> Reopen under Reduce Motion (no spatial scale pop, full opacity reached).
    rt.update(|s, _| s.close());
    rt.update(|s, _| {
        s.set_reduce_motion(true);
        s.reset_for_open();
    });
    let gen3 = rt.state.open_generation;
    assert_eq!(gen3, gen2.wrapping_add(1));
    rt.frame(0.0);
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    let (op3, sc3) = card_opacity_and_scale(&rt, gen3);
    assert!(
        op3 >= 0.99 && (sc3 - 1.0).abs() < 0.001,
        "Open #3 (reduce_motion) must reach opacity=1.0 with scale=1.0, got opacity={op3} scale={sc3}"
    );
}

#[test]
fn spotlight_trailing_clear_button_visibility_and_click_resets_query() {
    use rune::{Env, Runtime};

    let queries = Arc::new(Mutex::new(Vec::<String>::new()));
    let q_cb = Arc::clone(&queries);
    let mut st = SpotlightState::new(SpotlightCallbacks {
        on_query_change: Some(Arc::new(move |q| {
            q_cb.lock().unwrap().push(q.to_string());
        })),
        ..Default::default()
    });
    st.snap_open_settled();

    let mut rt = Runtime::new(
        st,
        spotlight_view,
        (SPOTLIGHT_WIDTH_DIP, 240.0),
        Env::new(true, 1.5),
    );
    rt.frame(0.0);
    assert!(
        rt.find("spotlight-clear-btn").is_none(),
        "clear button must stay hidden while query is empty"
    );

    rt.update(|s, _| {
        s.set_query("24 * 24");
        s.set_results(
            vec![SpotlightResultItem::new("calc", "Calculator", "App")],
            Some("576".to_string()),
        );
    });
    rt.frame(1.0 / 60.0);
    let (cx, cy) = rt
        .find("spotlight-clear-btn")
        .expect("clear button visible when query non-empty");
    rt.pointer_move(cx, cy);
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(1.0 / 60.0);

    assert!(rt.state.query_text().is_empty());
    assert!(rt.state.query.focused);
    assert!(rt.state.results.is_empty());
    assert!(rt.state.calculator_result.is_none());
    assert_eq!(queries.lock().unwrap().as_slice(), &[""]);
    assert!(rt.find("spotlight-clear-btn").is_none());
}

#[test]
fn spotlight_sync_query_change_updates_results_before_immediate_enter() {
    let activated = Arc::new(Mutex::new(Vec::<String>::new()));
    let act_cb = Arc::clone(&activated);

    let mut st = SpotlightState::new(SpotlightCallbacks {
        on_query_change_sync: Some(Arc::new(|q| {
            let items = match q {
                "term" => vec![SpotlightResultItem::new("app:terminal", "Terminal", "App")],
                _ => vec![SpotlightResultItem::new("win:old", "Old Window", "Open Window")],
            };
            (items, None)
        })),
        on_activate_result: Some(Arc::new(move |id| {
            act_cb.lock().unwrap().push(id.to_string());
        })),
        ..Default::default()
    });
    st.set_results(
        vec![SpotlightResultItem::new("win:old", "Old Window", "Open Window")],
        None,
    );
    st.query.replace_text("term");
    st.selected_index = 0;
    st.dispatch_query_change();
    st.activate_selected();

    assert_eq!(activated.lock().unwrap().as_slice(), &["app:terminal"]);
}

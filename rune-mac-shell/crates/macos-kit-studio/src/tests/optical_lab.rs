use macos_kit::tokens::typography::{MACOS_KIT_FONT_MONO, MACOS_KIT_FONT_SANS};
use macos_kit::{ControlSize, MacLanguage, OpticalComponentKind};
use rune::{Env, Runtime};
use shell_ui::optical_lab::{
    ComponentTuningSpec, LabSpecimenKind, PopoverArrowAlign, PopoverArrowSide,
};

use crate::STUDIO_WINDOW_SIZE;
use crate::app_host::{on_poll_state, studio_view};
use crate::state::{StudioPageId, StudioState};

#[test]
fn motion_lab_optical_1280x820_zero_overflow_hittest_and_switch_toggles_once() {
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

    // Dimension D1: Exact 1280x820 DIP box-model zero overflow & 100% hit-test accuracy
    let win = (1280.0_f32, 820.0_f32);
    let mut st = StudioState::new();
    st.select_page(StudioPageId::MotionLab);
    st.theme.language = MacLanguage::Zh;
    st.window_width = win.0;
    let mut rt = Runtime::new(st, studio_view, win, Env::new(true, 1.5));
    rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);

    // Verify key panel geometry fits strictly inside 1280x820 with zero overflow
    for panel_key in [
        "lab-center-topbar",
        "lab-stage-1x-card",
        "lab-loupe-4x-card",
        "lab-cross-section-card",
        "lab-oscilloscope-card",
        "lab-tuning-rack",
        "lab-rack-sticky-footer",
    ] {
        let r = find_el(&rt, panel_key)
            .unwrap_or_else(|| panic!("D1 missing lab panel '{panel_key}'"));
        assert!(
            r[0] >= -0.5
                && r[1] >= -0.5
                && r[0] + r[2] <= win.0 + 0.5
                && r[1] + r[3] <= win.1 + 0.5
                && r[2] > 20.0
                && r[3] > 20.0,
            "D1 panel '{panel_key}' overflowed 1280x820 bounds: {r:?}"
        );
    }

    // Verify all 10 specimen capsules hit-test cleanly at 1280x820 with zero overlap
    assert_eq!(LabSpecimenKind::ALL.len(), 10);
    let mut t = 0.05;
    for kind in LabSpecimenKind::ALL {
        let key = format!("lab-spec-{}", kind.slug());
        click_key(&mut rt, &key);
        rt.frame(t);
        t += 1.0 / 60.0;
        assert_eq!(
            rt.state.lab_specimen, kind,
            "D1 specimen capsule '{key}' failed hit-test"
        );
    }

    // Verify Popover 12-Way inline 4x3 arrow buttons (all 12 combinations) hit-test 100%
    click_key(&mut rt, "lab-spec-popover-12way");
    rt.frame(t);
    t += 1.0 / 60.0;
    for (si, side) in PopoverArrowSide::SIDES_4.iter().copied().enumerate() {
        click_key(&mut rt, &format!("lab-pop-side-{si}"));
        rt.frame(t);
        t += 1.0 / 60.0;
        assert_eq!(rt.state.lab_popover_side, side);
        for (ai, align) in PopoverArrowAlign::ALL.iter().copied().enumerate() {
            click_key(&mut rt, &format!("lab-pop-align-{ai}"));
            rt.frame(t);
            t += 1.0 / 60.0;
            assert_eq!(rt.state.lab_popover_align, align);
        }
    }

    // Dimension D2: Double-click single parameter row resets ONLY that parameter to preset
    click_key(&mut rt, "lab-spec-switch");
    rt.frame(t);
    t += 1.0 / 60.0;
    let preset_ior = rt.state.lab_spec.optical.ior;
    rt.update(|s, _| {
        s.lab_spec.optical.ior = 1.92;
        s.lab_spec.optical.dispersion = 0.18;
        s.wall_clock_secs = 10.0;
    });
    rt.frame(t);
    t += 1.0 / 60.0;
    click_key(&mut rt, "lab-param-row-ior");
    rt.update(|s, _| s.wall_clock_secs = 10.18);
    rt.frame(t);
    t += 1.0 / 60.0;
    click_key(&mut rt, "lab-param-row-ior");
    rt.frame(t);
    assert!(
        (rt.state.lab_spec.optical.ior - preset_ior).abs() < 1e-5,
        "D2 double-clicking IOR row must reset IOR to {preset_ior}, got {}",
        rt.state.lab_spec.optical.ior
    );
    assert!(
        (rt.state.lab_spec.optical.dispersion - 0.18).abs() < 1e-5,
        "D2 double-clicking IOR must not alter unrelated dispersion"
    );

    // Dimension A3: Settled Optical Lab emits ZERO idle redraws across 2 seconds (120 polls)
    let mut idle_redraws = 0usize;
    for frame_idx in 0..120 {
        let now = 20.0 + frame_idx as f64 / 60.0;
        rt.update(|s, tx| {
            if s.poll(now, tx) {
                idle_redraws += 1;
            }
        });
    }
    assert_eq!(
        idle_redraws, 0,
        "A3 settled Optical Lab must emit 0 idle GPU redraws over 2s, got {idle_redraws}"
    );

    // Verify clicking MacSwitch knob and track each toggle exactly once (no double-fire)
    // in standard 1440x900 workspace viewport where `live-sw-wifi` sits above the fold.
    let mut sw_st = StudioState::new();
    sw_st.select_page(StudioPageId::Toggles);
    sw_st.theme.control_size = ControlSize::Medium;
    sw_st.switch_wifi = false;
    let mut sw_rt = Runtime::new(sw_st, studio_view, STUDIO_WINDOW_SIZE, Env::new(true, 1.5));
    sw_rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
    sw_rt.frame(0.0);
    let sw = sw_rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("live-sw-wifi"))
        .expect("live-sw-wifi present");
    let (kx, ky) = (sw.rect[0] + 14.0, sw.rect[1] + sw.rect[3] * 0.5);
    sw_rt.pointer_move(kx, ky);
    sw_rt.pointer_down(kx, ky);
    sw_rt.pointer_up(kx, ky);
    sw_rt.frame(1.0 / 60.0);
    assert!(
        sw_rt.state.switch_wifi,
        "clicking MacSwitch knob must toggle Off -> On exactly once"
    );
    let (tx_x, tx_y) = (sw.rect[0] + 8.0, sw.rect[1] + sw.rect[3] * 0.5);
    sw_rt.pointer_move(tx_x, tx_y);
    sw_rt.pointer_down(tx_x, tx_y);
    sw_rt.pointer_up(tx_x, tx_y);
    sw_rt.frame(2.0 / 60.0);
    assert!(
        !sw_rt.state.switch_wifi,
        "clicking MacSwitch track must toggle On -> Off exactly once"
    );
}

#[test]
fn optical_lab_live_edits_sync_into_theme_and_free_lens_jelly_settles_to_zero_idle() {
    let mut st = StudioState::new();
    let default_sl = ComponentTuningSpec::official_preset(
        OpticalComponentKind::Slider,
        st.theme.control_size,
    );
    assert!(
        (st.theme
            .resolve_component_tuning(OpticalComponentKind::Slider)
            .optical
            .ior
            - default_sl.optical.ior)
            .abs()
            < 1e-6
    );

    st.select_lab_specimen(LabSpecimenKind::Slider);
    st.lab_spec.optical.ior = 1.94;
    st.sync_lab_spec_to_kit();
    assert!(
        (st.theme
            .resolve_component_tuning(OpticalComponentKind::Slider)
            .optical
            .ior
            - 1.94)
            .abs()
            < 1e-6
    );

    // Switching specimen preserves Slider edit in both per-specimen map & live theme registry.
    st.select_lab_specimen(LabSpecimenKind::FreeLens);
    assert!(
        (st.theme
            .resolve_component_tuning(OpticalComponentKind::Slider)
            .optical
            .ior
            - 1.94)
            .abs()
            < 1e-6
    );
    st.select_lab_specimen(LabSpecimenKind::Slider);
    assert!((st.lab_spec.optical.ior - 1.94).abs() < 1e-6);

    // Reset restores official default back into live theme.
    st.reset_lab_to_preset();
    assert!(
        (st.theme
            .resolve_component_tuning(OpticalComponentKind::Slider)
            .optical
            .ior
            - default_sl.optical.ior)
            .abs()
            < 1e-6
    );

    // FreeLens Auto Toss enters merge bridge, streams jelly waves, and settles to 0 idle redraws.
    st.select_lab_specimen(LabSpecimenKind::FreeLens);
    st.trigger_lab_auto_flick();
    let mut rt = Runtime::new(st, studio_view, (1280.0, 820.0), Env::new(true, 1.5));
    let mut peak_stretch = 1.0_f32;
    for step_idx in 1..=320 {
        let now = step_idx as f64 / 120.0;
        rt.update(|s, tx| {
            s.poll(now, tx);
            let [sx, sy, _, _] = s.lab_jelly.deform_uniform(false);
            peak_stretch = peak_stretch.max(sx.max(sy));
        });
    }
    assert!(
        peak_stretch > 1.05,
        "FreeLens toss should produce visible elastic jelly stretch (> 1.05), got {peak_stretch:.3}"
    );
    assert!(rt.state.lab_jelly.is_idle_settled());

    // Dimension A3: 120 subsequent idle polls produce ZERO active redraws.
    let mut idle_redraws = 0usize;
    for i in 1..=120 {
        let now = 3.0 + i as f64 / 60.0;
        rt.update(|s, tx| {
            if s.poll(now, tx) {
                idle_redraws += 1;
            }
        });
    }
    assert_eq!(idle_redraws, 0);
}

#[test]
fn optical_lab_autonomous_animation_without_mouse_movement_and_real_controls() {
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
    st.select_page(StudioPageId::MotionLab);
    st.window_width = 1280.0;
    let mut rt = Runtime::new(st, studio_view, (1280.0, 820.0), Env::new(true, 1.5));
    rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
    rt.poll = Some(on_poll_state);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    assert!(
        rt.wake_deadline().is_none(),
        "idle MotionLab must not keep a wakeup armed"
    );

    // 1. Real MacSwitch click triggers immediate toggle + autonomous spring & lens animation
    //    with ZERO subsequent mouse movement, then returns cleanly to 0 idle wakeups.
    assert!(rt.state.lab_switch_on);
    click_key(&mut rt, "lab-live-switch");
    rt.frame(1.0 / 60.0);
    assert!(
        !rt.state.lab_switch_on,
        "clicking real lab-live-switch must toggle On -> Off immediately"
    );
    assert!(
        rt.wake_deadline().is_some(),
        "Switch click animation must arm Rune wake_deadline automatically without mouse movement"
    );
    let pos_after_click = rt.state.lab_osc.pos_spring.value;
    // Advance frames with NO pointer events at all!
    let mut mid_pos = pos_after_click;
    for step in 0..90 {
        rt.frame(1.0 / 60.0);
        if step == 4 {
            mid_pos = rt.state.lab_osc.pos_spring.value;
        }
    }
    assert!(
        mid_pos < pos_after_click && mid_pos > 0.05,
        "Switch spring must advance autonomously mid-flight without mouse movement (start={pos_after_click:.3}, mid={mid_pos:.3})"
    );
    assert!(
        rt.state.lab_osc.is_idle_settled() && rt.wake_deadline().is_none(),
        "Switch click animation must settle cleanly back to 0 idle wakeups"
    );

    // 2. FreeLens Auto Toss + click-to-leap BOTH run autonomously without moving the mouse.
    click_key(&mut rt, "lab-spec-free-lens");
    rt.frame(1.0 / 60.0);
    assert!(
        (rt.state.lab_render_request().active_presence - 1.0).abs() < 1e-6,
        "FreeLens must keep active_presence == 1.0 even in Auto mode so glass lens stays visible"
    );
    click_key(&mut rt, "lab-auto-flick-btn");
    rt.frame(1.0 / 60.0);
    assert!(
        rt.wake_deadline().is_some(),
        "FreeLens Auto Toss must keep wake_deadline armed without mouse movement"
    );
    let mut peak_stretch = 1.0_f32;
    for _ in 0..220 {
        rt.frame(1.0 / 60.0);
        let [sx, sy, _, _] = rt.state.lab_jelly.deform_uniform(false);
        peak_stretch = peak_stretch.max(sx.max(sy));
    }
    assert!(
        peak_stretch > 1.04,
        "FreeLens Auto Toss must deform autonomously with zero mouse movement (peak={peak_stretch:.3})"
    );
    assert!(
        rt.state.lab_jelly.is_idle_settled() && rt.wake_deadline().is_none(),
        "FreeLens must settle back to 0 idle wakeups"
    );

    // Click-to-leap on non-center point of lab-1x-stage-canvas without dragging:
    let stage_r = find_el(&rt, "lab-1x-stage-canvas").expect("stage canvas");
    let click_x = stage_r[0] + stage_r[2] * 0.78;
    let click_y = stage_r[1] + stage_r[3] * 0.25;
    rt.pointer_move(click_x, click_y);
    rt.pointer_down(click_x, click_y);
    rt.pointer_up(click_x, click_y);
    rt.frame(1.0 / 60.0);
    assert!(
        rt.wake_deadline().is_some(),
        "FreeLens click-to-leap must arm autonomous animation wakeup without keeping mouse moving"
    );
    for _ in 0..200 {
        rt.frame(1.0 / 60.0);
    }
    let off = rt.state.lab_jelly.offset_dip();
    assert!(
        off[0] > 40.0 && off[1] < -40.0,
        "FreeLens must leap toward clicked quadrant autonomously, got offset={off:?}"
    );
    assert!(rt.state.lab_jelly.is_idle_settled() && rt.wake_deadline().is_none());

    // 3. New interactive SearchField, TextField, and FloatingBar Player specimens mount, hit-test,
    //    and animate playback autonomously without pointer input.
    click_key(&mut rt, "lab-spec-search-field");
    rt.frame(1.0 / 60.0);
    assert!(find_el(&rt, "lab-live-search").is_some());

    click_key(&mut rt, "lab-spec-text-field");
    rt.frame(1.0 / 60.0);
    assert!(find_el(&rt, "lab-live-textfield").is_some());

    click_key(&mut rt, "lab-spec-floating-bar");
    rt.frame(1.0 / 60.0);
    assert!(find_el(&rt, "lab-live-floating-bar").is_some());
    let p0 = rt.state.lab_player_progress;
    click_key(&mut rt, "lab-player-play");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.lab_player_playing);
    assert!(rt.wake_deadline().is_some());
    for _ in 0..15 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.state.lab_player_progress > p0 + 0.01,
        "Player scrubber must advance autonomously while playing (p0={p0:.3}, now={:.3})",
        rt.state.lab_player_progress
    );
}

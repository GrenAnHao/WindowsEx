use super::*;
use crate::tokens::sizes::{BUTTON_RADIUS, CAPSULE_RADIUS_DIP};
use rune::{Cx, Env, Runtime, col};

#[derive(Default)]
struct App {
    clicks: u32,
    toggled: bool,
    arrows: u32,
}

fn rect_of(rt: &Runtime<App>, key: &str) -> [f32; 4] {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key))
        .expect("keyed element")
        .rect
}

#[test]
fn button_sizes_and_pill_radii_match_macos27_spec() {
    assert_eq!(BUTTON_RADIUS.for_size(ControlSize::Mini), 4.0);
    assert_eq!(BUTTON_RADIUS.for_size(ControlSize::Small), 5.0);
    assert_eq!(BUTTON_RADIUS.for_size(ControlSize::Medium), 6.0);
    assert_eq!(BUTTON_RADIUS.for_size(ControlSize::Large), CAPSULE_RADIUS_DIP);
    assert_eq!(BUTTON_RADIUS.for_size(ControlSize::ExtraLarge), CAPSULE_RADIUS_DIP);

    fn view(_: &App, _: &mut Cx<App>) -> El {
        let th = MacTheme::dark();
        let mut c = col().gap(6.0);
        for sz in ControlSize::ALL {
            c = c.child(
                MacButton::new("Save")
                    .key(format!("btn-{}", sz.short_label()))
                    .role(ButtonRole::Prominent)
                    .size(sz)
                    .build(&th),
            );
            c = c.child(
                MacArrowButton::new(ArrowDirection::Right)
                    .key(format!("arr-{}", sz.short_label()))
                    .size(sz)
                    .build(&th),
            );
        }
        c
    }

    let mut rt = Runtime::new(App::default(), view, (320.0, 520.0), Env::new(true, 1.5));
    rt.frame(0.0);

    for (sz, expected_h) in [
        (ControlSize::Mini, 16.0),
        (ControlSize::Small, 20.0),
        (ControlSize::Medium, 24.0),
        (ControlSize::Large, 28.0),
        (ControlSize::ExtraLarge, 36.0),
    ] {
        let br = rect_of(&rt, &format!("btn-{}", sz.short_label()));
        assert!((br[3] - expected_h).abs() < 0.1, "button height at {sz:?}: {br:?}");
        let ar = rect_of(&rt, &format!("arr-{}", sz.short_label()));
        assert!((ar[2] - expected_h).abs() < 0.1 && (ar[3] - expected_h).abs() < 0.1);
    }
}

#[test]
fn button_roles_toggle_and_disabled_gate_interactions() {
    fn view(s: &App, _: &mut Cx<App>) -> El {
        let th = MacTheme::light();
        col()
            .gap(8.0)
            .child(
                MacButton::new("Primary")
                    .key("primary")
                    .role(ButtonRole::Prominent)
                    .on_press(|s: &mut App| s.clicks += 1)
                    .build(&th),
            )
            .child(
                MacButton::new("Disabled")
                    .key("disabled")
                    .role(ButtonRole::Destructive)
                    .disabled(true)
                    .on_press(|s: &mut App| s.clicks += 100)
                    .build(&th),
            )
            .child(
                MacToggleButton::new("Pin", s.toggled)
                    .key("toggle")
                    .on_toggle(|s: &mut App| s.toggled = !s.toggled)
                    .build(&th),
            )
            .child(
                MacIconButton::new(&MacIcon::PLUS)
                    .key("plus")
                    .role(ButtonRole::Glass)
                    .label("Add")
                    .on_press(|s: &mut App| s.clicks += 10)
                    .build(&th),
            )
            .child(
                MacArrowButton::new(ArrowDirection::Left)
                    .key("back")
                    .on_press(|s: &mut App| s.arrows += 1)
                    .build(&th),
            )
    }

    let mut rt = Runtime::new(App::default(), view, (300.0, 300.0), Env::new(false, 1.0));
    rt.frame(0.0);

    for (key, expected) in [("primary", (1, false, 0)), ("toggle", (1, true, 0)), ("plus", (11, true, 0)), ("back", (11, true, 1))] {
        let r = rect_of(&rt, key);
        rt.pointer_down(r[0] + r[2] * 0.5, r[1] + r[3] * 0.5);
        rt.pointer_up(r[0] + r[2] * 0.5, r[1] + r[3] * 0.5);
        rt.frame(1.0 / 60.0);
        assert_eq!((rt.state.clicks, rt.state.toggled, rt.state.arrows), expected);
    }

    // Disabled button ignores clicks.
    let dr = rect_of(&rt, "disabled");
    rt.pointer_down(dr[0] + dr[2] * 0.5, dr[1] + dr[3] * 0.5);
    rt.pointer_up(dr[0] + dr[2] * 0.5, dr[1] + dr[3] * 0.5);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.clicks, 11);
}

#[test]
fn borderless_arrow_and_button_interaction_match_macos27_spec() {
    // Prominent & Bordered buttons share weight 510.0 (never Semibold 600).
    let med_style = MacTypography::control_label(ControlSize::Medium, false);
    assert_eq!(med_style.weight, 510.0);

    // Borderless disabled has single 0.50 alpha (no layer_opacity double-dimming) and transparent fill.
    let light = MacTheme::light();
    let (_, bl_dis_fg) = apply_button_surface(
        el().size(60.0, 24.0),
        ButtonSurfaceArgs {
            role: ButtonRole::Borderless,
            state: ControlState::Disabled,
            on: false,
            window_active: true,
            radius: 6.0,
            override_scale: None,
        },
        &light,
    );
    assert!((bl_dis_fg.a - 0.50).abs() < 1e-4);

    // Arrow buttons use exact Arrow Button/Font Size (11/13/13/13/13) and circular radius 1000.
    assert_eq!(ButtonSizeMetrics::for_size(ControlSize::Mini).arrow_font_size, 11.0);
    assert_eq!(ButtonSizeMetrics::for_size(ControlSize::Medium).arrow_font_size, 13.0);

    // ArmedInside (0.97) -> ArmedOutside (1.0) -> Return/Escape 90ms pulse + Reduce Motion.
    let mut inter = MacButtonInteractionState::new();
    assert_eq!(inter.pointer_phase(), PointerPhase::Idle);
    assert!((inter.press_scale(false) - 1.0).abs() < 1e-4);

    inter.on_pointer_down([10.0, 10.0], false);
    assert_eq!(inter.pointer_phase(), PointerPhase::ArmedInside);
    assert!(inter.is_visually_pressed());
    for _ in 0..30 {
        inter.step(1.0 / 60.0, false);
    }
    assert!((inter.press_scale(false) - BUTTON_ARMED_PRESS_SCALE).abs() < 0.005);

    // Dragging outside disarms and restores scale toward 1.0; releasing outside cancels.
    assert_eq!(
        inter.on_pointer_move([80.0, 10.0], false, false),
        PointerPhase::ArmedOutside
    );
    assert!(!inter.is_visually_pressed());
    for _ in 0..30 {
        inter.step(1.0 / 60.0, false);
    }
    assert!((inter.press_scale(false) - 1.0).abs() < 0.005);
    assert_eq!(
        inter.on_pointer_up([80.0, 10.0], false, false),
        PointerEndOutcome::Cancelled
    );

    // Return / Escape triggers 90ms visual press pulse and settles cleanly.
    inter.trigger_return_pulse(false);
    assert!(inter.is_visually_pressed());
    inter.step(0.045, false);
    assert!(inter.is_visually_pressed());
    assert!(inter.press_scale(false) < 1.0);
    inter.step(0.050, false);
    assert!(!inter.is_visually_pressed());
    for _ in 0..40 {
        inter.step(1.0 / 60.0, false);
    }
    assert!((inter.press_scale(false) - 1.0).abs() < 1e-3);
    assert!(!inter.is_animating());

    // Reduce Motion suppresses shrink scale completely.
    inter.trigger_escape_pulse(true);
    assert_eq!(inter.press_scale(true), 1.0);
    assert!(!inter.is_animating());
}

#[test]
fn button_interaction_state_critically_damped_monotonic_release_and_snap_freeze() {
    let dt = 0.0166_f32;
    for hold_frames in [1usize, 3, 6, 15] {
        let mut inter = MacButtonInteractionState::new();
        inter.on_pointer_down([14.0, 14.0], false);
        for _ in 0..hold_frames {
            inter.step(dt, false);
            assert!(
                (0.0..=1.0).contains(&inter.press_progress()),
                "press_progress out of [0,1] during hold={hold_frames}: {}",
                inter.press_progress()
            );
        }
        let peak_press = inter.press_progress();
        assert!(peak_press > 0.0, "hold={hold_frames} must move press_progress > 0");

        let outcome = inter.on_pointer_up([14.0, 14.0], true, false);
        assert_eq!(outcome, PointerEndOutcome::Clicked);

        let mut prev = peak_press;
        let mut settled_ms: Option<f32> = None;
        for step in 1..=31 {
            inter.step(dt, false);
            let p = inter.press_progress();
            assert!(
                p >= 0.0 && p <= prev + 1e-6,
                "hold={hold_frames} step={step}: press_progress not monotonically non-increasing ({prev} -> {p})"
            );
            let sc = inter.press_scale(false);
            assert!(
                (BUTTON_ARMED_PRESS_SCALE - 1e-6..=1.0 + 1e-6).contains(&sc),
                "hold={hold_frames} step={step}: press_scale overshot bounds: {sc}"
            );
            if !inter.is_animating() && p == 0.0 && settled_ms.is_none() {
                settled_ms = Some(step as f32 * dt * 1000.0);
            }
            prev = p;
        }
        let ms = settled_ms.expect("MacButtonInteractionState must settle within 500ms");
        assert!(
            ms <= 200.0,
            "hold={hold_frames}: press_progress must Snap-and-Freeze to 0.0 within <= 200ms, got {ms:.1}ms"
        );
        assert_eq!(inter.press_progress(), 0.0);
        assert_eq!(inter.press_scale(false), 1.0);
        assert!(!inter.is_animating());
    }

    // Hover progress also engages/releases monotonically and freezes <= 200ms.
    let mut inter = MacButtonInteractionState::new();
    inter.set_hovered(true, false);
    for _ in 0..8 {
        inter.step(dt, false);
    }
    assert!(inter.hover_progress() > 0.9);
    inter.set_hovered(false, false);
    let mut prev_h = inter.hover_progress();
    for step in 1..=13 {
        inter.step(dt, false);
        let h = inter.hover_progress();
        assert!(h >= 0.0 && h <= prev_h + 1e-6, "hover step={step} bounced: {prev_h} -> {h}");
        prev_h = h;
    }
    assert_eq!(inter.hover_progress(), 0.0);
    assert!(!inter.is_animating());
}

#[test]
fn glass_icon_button_live_runtime_monotonic_release_and_isolated_icon() {
    fn view(_: &App, _: &mut Cx<App>) -> El {
        let th = MacTheme::dark();
        el().size(120.0, 120.0).center().child(
            MacIconButton::new(&MacIcon::SUN)
                .key("glass-circle-btn")
                .role(ButtonRole::Glass)
                .size(ControlSize::Large)
                .circular(true)
                .label("Theme")
                .on_press(|s: &mut App| s.clicks += 1)
                .build(&th),
        )
    }

    let mut rt = Runtime::new(App::default(), view, (120.0, 120.0), Env::new(true, 2.0));
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);

    let info = |rt: &Runtime<App>, key: &str| {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing element '{key}'"))
    };

    let rest_btn = info(&rt, "glass-circle-btn");
    assert!(
        (rest_btn.rect[2] - 28.0).abs() < 0.1 && (rest_btn.rect[3] - 28.0).abs() < 0.1,
        "Large circular MacIconButton must stay locked at 28x28: {:?}",
        rest_btn.rect
    );
    let (cx, cy) = (
        rest_btn.rect[0] + rest_btn.rect[2] * 0.5,
        rest_btn.rect[1] + rest_btn.rect[3] * 0.5,
    );

    // Hold for 6 frames (~100ms) so P_PRESS & P_PRESS_SCALE fully engage before release.
    let dt = 0.0166_f64;
    rt.pointer_move(cx, cy);
    rt.pointer_down(cx, cy);
    for _ in 0..6 {
        rt.frame(dt);
        let ic = info(&rt, "icon");
        assert!(
            (ic.scale - 1.0).abs() < 1e-6 && !ic.moving,
            "isolated icon sibling must stay unscaled (resting) during hold: scale={} moving={}",
            ic.scale,
            ic.moving
        );
    }
    let armed = info(&rt, "glass-circle-btn");
    assert!(armed.press > 0.3, "expected engaged press > 0.3, got {}", armed.press);
    assert!(armed.scale < 0.995, "expected inward shrink < 0.995, got {}", armed.scale);

    // Release and step 0..500ms @ 16.6ms.
    rt.pointer_up(cx, cy);
    rt.frame(0.0);
    assert_eq!(rt.state.clicks, 1, "icon overlay sibling must not swallow pointer click");

    let mut prev_press = info(&rt, "glass-circle-btn").press;
    let mut prev_scale = info(&rt, "glass-circle-btn").scale;
    let mut settled_ms: Option<f64> = None;

    for step in 1..=31 {
        rt.frame(dt);
        let e = info(&rt, "glass-circle-btn");
        let ic = info(&rt, "icon");
        assert!(
            (ic.scale - 1.0).abs() < 1e-6 && !ic.moving,
            "step={step}: icon sibling must stay unscaled (1:1 textureLoad) during release: scale={} moving={}",
            ic.scale,
            ic.moving
        );
        assert!(
            e.press >= 0.0 && e.press <= prev_press + 1e-6,
            "step={step}: Glass MacIconButton e.press bounced ({prev_press} -> {})",
            e.press
        );
        assert!(
            e.scale <= 1.0 + 1e-6 && e.scale >= prev_scale - 1e-6,
            "step={step}: Glass MacIconButton e.scale overshot or regressed ({prev_scale} -> {})",
            e.scale
        );
        if e.press == 0.0
            && (e.scale - 1.0).abs() < 1e-6
            && !e.moving
            && rt.wake_deadline().is_none()
            && settled_ms.is_none()
        {
            settled_ms = Some(step as f64 * dt * 1000.0);
        }
        prev_press = e.press;
        prev_scale = e.scale;
    }

    let ms = settled_ms.expect("Glass MacIconButton must reach exact rest within 500ms");
    assert!(
        ms <= 200.0,
        "Glass MacIconButton must settle to exact rest within <= 200ms, got {ms:.1}ms"
    );
}

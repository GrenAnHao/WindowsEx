use super::*;
use rune::{Cx, Env, Runtime, WheelEvent, row, text};

#[test]
fn thumb_metrics_enforce_3pt_inset_and_min_thumb() {
    let mut pos = ScrollPos::default();
    pos.viewport = [200.0, 120.0];
    pos.drawn = [200.0, 120.0];
    pos.max = [0.0, 0.0];
    assert!(compute_mac_scrollbar_thumb_metrics(
        pos,
        SCROLLBAR_INSET_DIP,
        SCROLLBAR_MIN_THUMB_DIP
    )
    .is_none());

    pos.max = [0.0, 1200.0];
    let (top0, h0, travel) = compute_mac_scrollbar_thumb_metrics(
        pos,
        SCROLLBAR_INSET_DIP,
        SCROLLBAR_MIN_THUMB_DIP,
    )
    .expect("overflowing metrics");
    assert!((top0 - SCROLLBAR_INSET_DIP).abs() < 1e-4);
    assert!(h0 >= SCROLLBAR_MIN_THUMB_DIP - 1e-4);
    assert!((top0 + h0 + travel + SCROLLBAR_INSET_DIP - 120.0).abs() < 1e-3);

    pos.offset = [0.0, 1200.0];
    let (top_end, h_end, _) = compute_mac_scrollbar_thumb_metrics(
        pos,
        SCROLLBAR_INSET_DIP,
        SCROLLBAR_MIN_THUMB_DIP,
    )
    .expect("bottom metrics");
    assert!((top_end + h_end + SCROLLBAR_INSET_DIP - 120.0).abs() < 1e-3);

    let rest_rect = scrollbar_thumb_rect_for_axis(MacScrollbarAxis::Vertical, top0, h0, false);
    assert_eq!(rest_rect[2], SCROLLBAR_THUMB_REST_WIDTH_DIP);
    assert_eq!(
        rest_rect[0] + rest_rect[2] + SCROLLBAR_INSET_DIP,
        SCROLLBAR_TRACK_WIDTH_DIP
    );
    let exp_rect = scrollbar_thumb_rect_for_axis(MacScrollbarAxis::Vertical, top0, h0, true);
    assert_eq!(exp_rect[2], SCROLLBAR_THUMB_EXPANDED_WIDTH_DIP);
}

#[test]
fn short_64pt_viewport_matches_official_200_400_800_vertical_and_horizontal() {
    for axis in [MacScrollbarAxis::Vertical, MacScrollbarAxis::Horizontal] {
        let mut pos = ScrollPos::default();
        pos.viewport = [64.0, 64.0];
        pos.drawn = [64.0, 64.0];

        // 200% (x2): max = 64 -> thumb = (64/128)*58 = 29.0 DIP.
        pos.max = [64.0, 64.0];
        let (s2, len2, travel2) = compute_mac_scrollbar_thumb_metrics_axis(
            pos,
            axis,
            SCROLLBAR_INSET_DIP,
            SCROLLBAR_MIN_THUMB_DIP,
        )
        .expect("200%");
        assert!((s2 - 3.0).abs() < 1e-3);
        assert!((len2 - 29.0).abs() < 1e-3 && (travel2 - 29.0).abs() < 1e-3);

        // 800% (x8): max = 448 -> raw 7.25 clamped to official min 8.0 DIP (`497:6519`).
        pos.max = [448.0, 448.0];
        let (_, len8, travel8) = compute_mac_scrollbar_thumb_metrics_axis(
            pos,
            axis,
            SCROLLBAR_INSET_DIP,
            SCROLLBAR_MIN_THUMB_DIP,
        )
        .expect("800%");
        assert!((len8 - 8.0).abs() < 1e-3 && (travel8 - 50.0).abs() < 1e-3);

        // Trailing endpoint at max offset lands cleanly at 3 + 50 = 53 (leaving 3pt trailing inset).
        pos.offset = [448.0, 448.0];
        let (end8, _, _) = compute_mac_scrollbar_thumb_metrics_axis(
            pos,
            axis,
            SCROLLBAR_INSET_DIP,
            SCROLLBAR_MIN_THUMB_DIP,
        )
        .expect("800% trailing");
        assert!((end8 + len8 + 3.0 - 64.0).abs() < 1e-3);
    }
}

#[test]
fn scrollbar_preserves_native_token_opacities_and_reduce_transparency() {
    let light = MacTheme::light();
    let dark = MacTheme::dark();
    let rt_light = MacTheme::light().with_reduce_transparency(true);
    let rt_dark = MacTheme::dark().with_reduce_transparency(true);

    assert!((scrollbar_thumb_color(&light, false, false).a - 0.50).abs() < 1e-4);
    assert!((scrollbar_thumb_color(&dark, false, false).a - 0.55).abs() < 1e-4);
    assert!(scrollbar_thumb_color(&rt_light, false, false).a >= 0.95);
    assert!(scrollbar_thumb_color(&rt_dark, false, false).a >= 0.95);
    assert!(scrollbar_track_color(&rt_light, true).a >= 0.95);
    assert!(scrollbar_track_color(&rt_dark, true).a >= 0.95);
}

#[test]
fn overscroll_thumb_squish_and_three_state_controller_match_spec() {
    // Formula: (base_len - overscroll_px * 0.6).max(thumb_width * 2.0)
    assert!((compute_overscroll_thumb_length(60.0, 20.0, 6.0) - 48.0).abs() < 1e-4);
    assert!((compute_overscroll_thumb_length(60.0, 120.0, 6.0) - 12.0).abs() < 1e-4);
    assert!((compute_overscroll_thumb_length(60.0, 120.0, 10.0) - 20.0).abs() < 1e-4);

    let mut pos = ScrollPos::default();
    pos.viewport = [200.0, 200.0];
    pos.drawn = [200.0, 200.0];
    pos.max = [0.0, 200.0];
    pos.offset = [0.0, -30.0];
    let (top_neg, h_neg, _) = compute_mac_scrollbar_thumb_metrics(
        pos,
        SCROLLBAR_INSET_DIP,
        SCROLLBAR_MIN_THUMB_DIP,
    )
    .expect("top overscroll");
    assert!((top_neg - SCROLLBAR_INSET_DIP).abs() < 1e-4);
    assert!((h_neg - (97.0 - 18.0)).abs() < 0.1);

    let mut ctrl = MacScrollbarController::new(true);
    assert_eq!(ctrl.state(), MacScrollbarState::Hidden);
    assert_eq!(ctrl.target_opacity(true), 0.0);

    ctrl.on_scroll(1.0);
    assert_eq!(ctrl.state(), MacScrollbarState::OverlayThin);
    assert_eq!(ctrl.target_thumb_width(), 6.0);
    assert!(!ctrl.target_track_visible());

    ctrl.on_pointer_distance_from_edge(12.0, 1.2);
    assert_eq!(ctrl.state(), MacScrollbarState::HoverExpanded);
    assert_eq!(ctrl.target_thumb_width(), 10.0);
    assert!(ctrl.target_track_visible());

    ctrl.on_pointer_distance_from_edge(20.0, 1.5);
    assert_eq!(ctrl.state(), MacScrollbarState::OverlayThin);
    assert_eq!(ctrl.tick(2.1), MacScrollbarState::OverlayThin);
    assert_eq!(ctrl.tick(2.3), MacScrollbarState::Hidden);
}

#[test]
fn horizontal_scroll_area_renders_horizontal_scrollbar_and_drags() {
    struct HApp {
        scroll: MacScrollState,
    }
    fn view(s: &HApp, _: &mut Cx<HApp>) -> El {
        let mut strip = row().h_full().gap(8.0);
        for i in 0..20 {
            strip = strip.child(el().w(60.0).h(40.0).child(text(format!("Col {i}"))));
        }
        MacScrollArea::new("h-scroll", strip)
            .axes(MacScrollAxes::Horizontal)
            .state(&s.scroll)
            .size(200.0, 72.0)
            .build(&MacTheme::dark())
    }

    let mut rt = Runtime::new(
        HApp {
            scroll: MacScrollState::new(),
        },
        view,
        (200.0, 72.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    assert!(rt.state.scroll.is_overflowing_x());
    assert!(rt.state.scroll.max_scroll_x() > 500.0);

    let (track_rect, op) = rt
        .presented("h-scroll-scrollbar-x")
        .expect("horizontal scrollbar track");
    assert!(op > 0.5);
    assert!((track_rect[3] - SCROLLBAR_TRACK_WIDTH_DIP).abs() < 0.5);

    let thumb = rt.state.scroll.thumb_rect_x();
    assert!((thumb[3] - SCROLLBAR_THUMB_REST_WIDTH_DIP).abs() < 0.25);

    let grab_x = track_rect[0] + thumb[0] + thumb[2] * 0.5;
    let grab_y = track_rect[1] + track_rect[3] * 0.5;
    let right_x = track_rect[0] + track_rect[2] - 4.0;
    rt.pointer_down(grab_x, grab_y);
    rt.frame(1.0 / 60.0);
    rt.pointer_move(right_x, grab_y);
    rt.frame(2.0 / 60.0);
    rt.pointer_up(right_x, grab_y);
    rt.frame(3.0 / 60.0);
    assert!(
        (rt.state.scroll.current_offset_x() - rt.state.scroll.max_scroll_x()).abs() <= 6.0,
        "horizontal drag must reach max_scroll_x ({} vs {})",
        rt.state.scroll.current_offset_x(),
        rt.state.scroll.max_scroll_x()
    );
}

#[test]
fn scroll_area_supports_wheel_and_draggable_scrollbar_via_live_tx() {
    struct App {
        scroll: MacScrollState,
    }

    fn view(s: &App, _: &mut Cx<App>) -> El {
        let mut list = col().w_full().gap(4.0);
        for i in 0..40 {
            list = list.child(el().h(24.0).child(text(format!("Row {i}"))));
        }
        MacScrollArea::new("test-scroll", list)
            .state(&s.scroll)
            .size(240.0, 160.0)
            .build(&MacTheme::dark())
    }

    let app = App {
        scroll: MacScrollState::new(),
    };
    let mut rt = Runtime::new(app, view, (240.0, 160.0), Env::new(true, 1.0));
    rt.frame(0.0);

    assert!(rt.state.scroll.is_overflowing());
    assert!(rt.state.scroll.max_scroll_y() > 500.0);

    let (vx, vy) = rt.find("test-scroll").expect("viewport");
    rt.wheel_event(WheelEvent::new(0.0, -100.0).at(vx, vy));
    for step in 1..=20 {
        rt.frame(step as f64 / 60.0);
    }
    let after_wheel = rt.state.scroll.current_offset_y();
    assert!(after_wheel > 30.0 && after_wheel < rt.state.scroll.max_scroll_y());

    let (track_rect, _) = rt
        .presented("test-scroll-scrollbar")
        .expect("scrollbar track");
    assert!((track_rect[2] - SCROLLBAR_TRACK_WIDTH_DIP).abs() < 1e-3);

    let thumb = rt.state.scroll.thumb_rect();
    let grab_x = track_rect[0] + track_rect[2] * 0.5;
    let grab_y = track_rect[1] + thumb[1] + thumb[3] * 0.5;
    let bottom_y = track_rect[1] + track_rect[3] - 4.0;

    rt.pointer_down(grab_x, grab_y);
    rt.frame(21.0 / 60.0);
    rt.pointer_move(grab_x, bottom_y);
    rt.frame(22.0 / 60.0);
    rt.pointer_up(grab_x, bottom_y);
    rt.frame(23.0 / 60.0);

    let after_drag = rt.state.scroll.current_offset_y();
    assert!(
        (after_drag - rt.state.scroll.max_scroll_y()).abs() <= 4.0,
        "dragging scrollbar to bottom must scroll to max ({after_drag} vs {})",
        rt.state.scroll.max_scroll_y()
    );
}

#[test]
fn hard_scroll_edge_mode_disables_fade_and_blur_overlays_without_displacing_first_row() {
    use rune::render::{KIND_BACKDROP_BLUR, unpack_clip_radii, unpack_fade};

    fn make_rows(prefix: &str) -> El {
        let mut list = col().w_full().padding(9.0).gap(4.0);
        for i in 1..=20 {
            list = list.child(
                el().key(format!("{prefix}-row-{i}"))
                    .w_full()
                    .h(26.0)
                    .fill(Color::WHITE.alpha(0.12))
                    .child(text(format!("{prefix} #{i:02}"))),
            );
        }
        list
    }

    fn view(_: &(), _: &mut Cx<()>) -> El {
        let theme = MacTheme::dark();
        let soft = MacScrollArea::new("soft-scroll", make_rows("soft"))
            .edge_style(ScrollEdgeStyle::Soft)
            .corner_radius(12.0)
            .size(220.0, 176.0)
            .build(&theme);
        let hard = MacScrollArea::new("hard-scroll", make_rows("hard"))
            .edge_style(ScrollEdgeStyle::Hard)
            .corner_radius(12.0)
            .size(220.0, 176.0)
            .build(&theme);
        row().size(440.0, 176.0).child(soft).child(hard)
    }

    let mut rt = Runtime::new((), view, (440.0, 176.0), Env::new(true, 1.0));
    rt.frame(0.0);
    let (soft_r0, _) = rt.presented("soft-row-1").expect("soft row 1");
    let (hard_r0, _) = rt.presented("hard-row-1").expect("hard row 1");
    assert!(
        (hard_r0[1] - soft_r0[1]).abs() < 0.5,
        "ScrollEdgeStyle::Hard displaced row 1: hard={:?} vs soft={:?}",
        hard_r0,
        soft_r0
    );
    assert!(rt.presented("hard-scroll-hard-top").is_none());
    assert!(rt.presented("hard-scroll-hard-bottom").is_none());

    // Scroll both viewports all the way to the bottom (`440 / 440 pt`).
    rt.update(|_, tx| {
        tx.scroll_to_bottom_instant("soft-scroll");
        tx.scroll_to_bottom_instant("hard-scroll");
    });
    rt.frame(1.0 / 60.0);
    rt.frame(2.0 / 60.0);

    // Hard edge mode must NEVER emit blur bar overlays or any `ScrollFade` mask.
    assert!(rt.presented("hard-scroll-hard-top").is_none());
    assert!(rt.presented("hard-scroll-hard-bottom").is_none());
    assert!(
        rt.instances
            .iter()
            .all(|inst| (inst.params[1] - KIND_BACKDROP_BLUR).abs() > 0.5),
        "ScrollEdgeStyle::Hard must not emit any backdrop_blur overlay instances"
    );

    let (hard_clip, _) = rt.presented("hard-scroll-clip").expect("hard inner clip");
    let (soft_clip, _) = rt.presented("soft-scroll-clip").expect("soft inner clip");
    let mut saw_hard_clipped_row = false;
    let mut saw_soft_top_fade = false;
    for inst in &rt.instances {
        let (widths, _) = unpack_fade(inst.fade);
        let radii = unpack_clip_radii(inst.fade[3]);
        // Instances clipped inside `hard-scroll-clip` (x >= 220): must have 0 fade and `-11.0` continuous radii.
        if inst.clip[0] >= hard_clip[0] - 0.5 && inst.clip[2] <= hard_clip[0] + hard_clip[2] + 0.5
        {
            assert_eq!(
                widths, [0.0; 4],
                "Hard mode must 100% disable ScrollFade, got widths={widths:?} clip={:?}",
                inst.clip
            );
            if inst.rect[1] < hard_clip[1] + 40.0 && inst.rect[2] > 20.0 {
                saw_hard_clipped_row = true;
                assert!(
                    radii.iter().all(|&r| (r - (-11.0)).abs() < 0.25),
                    "expected concentric continuous clip radius -11.0, got {radii:?}"
                );
            }
        }
        // Instances clipped inside `soft-scroll-clip` (x < 220) at bottom scroll:
        // top feather active (`-18.0` linear), bottom feather inactive (`0.0`).
        if inst.clip[0] >= soft_clip[0] - 0.5
            && inst.clip[2] <= soft_clip[0] + soft_clip[2] + 0.5
            && widths[1].abs() > 1.0
        {
            saw_soft_top_fade = true;
            assert!(
                (widths[1] - (-SCROLL_EDGE_SOFT_FEATHER_DIP)).abs() < 0.5,
                "Soft mode top feather expected -18.0, got {:?}",
                widths
            );
            assert!(
                widths[3].abs() < 0.1,
                "Soft mode bottom feather must be 0 at max_scroll, got {:?}",
                widths
            );
            assert!(
                radii.iter().all(|&r| (r - (-11.0)).abs() < 0.25),
                "Soft mode feather must share the exact same -11.0 concentric clip, got {radii:?}"
            );
        }
    }
    assert!(saw_hard_clipped_row, "expected clipped row primitives in hard scroll area");
    assert!(saw_soft_top_fade, "expected top feather fade in soft scroll area at max_scroll");
}

#[test]
fn soft_edge_fade_thresholds_and_hard_edge_disable_contract() {
    // Hard edge ("清晰边缘") 100% disables top & bottom fade at every offset.
    for offset in [0.0, 0.4, 0.51, 18.0, 220.0, 439.4, 439.6, 440.0] {
        let st = compute_scroll_edge_fade_state(ScrollEdgeStyle::Hard, offset, 440.0);
        assert!(
            !st.top_active
                && !st.bottom_active
                && st.top_feather_dip == 0.0
                && st.bottom_feather_dip == 0.0,
            "Hard mode must disable fade at offset {offset}, got {st:?}"
        );
    }

    // Soft edge ("柔和羽化"): non-overflowing disables both edges.
    let flat = compute_scroll_edge_fade_state(ScrollEdgeStyle::Soft, 0.0, 0.5);
    assert!(!flat.top_active && !flat.bottom_active);

    // At top (`scroll_y <= 0.5`): top inactive, bottom active at `18.0 DIP`.
    for y in [0.0, 0.25, 0.5] {
        let st = compute_scroll_edge_fade_state(ScrollEdgeStyle::Soft, y, 440.0);
        assert!(!st.top_active && st.top_feather_dip == 0.0, "y={y}: {st:?}");
        assert!(
            st.bottom_active && (st.bottom_feather_dip - 18.0).abs() < 1e-4,
            "y={y}: {st:?}"
        );
    }

    // Just past top threshold (`scroll_y > 0.5`): top activates cleanly at hidden extent.
    let near_top = compute_scroll_edge_fade_state(ScrollEdgeStyle::Soft, 0.6, 440.0);
    assert!(near_top.top_active && (near_top.top_feather_dip - 0.6).abs() < 1e-4);
    assert!(near_top.bottom_active && (near_top.bottom_feather_dip - 18.0).abs() < 1e-4);

    // Mid-scroll: both edges feather full `18.0 DIP`.
    let mid = compute_scroll_edge_fade_state(ScrollEdgeStyle::Soft, 220.0, 440.0);
    assert!(mid.top_active && (mid.top_feather_dip - 18.0).abs() < 1e-4);
    assert!(mid.bottom_active && (mid.bottom_feather_dip - 18.0).abs() < 1e-4);

    // Just before bottom threshold (`scroll_y < max - 0.5`): bottom still active.
    let near_bot = compute_scroll_edge_fade_state(ScrollEdgeStyle::Soft, 439.4, 440.0);
    assert!(near_bot.top_active && (near_bot.top_feather_dip - 18.0).abs() < 1e-4);
    assert!(near_bot.bottom_active && (near_bot.bottom_feather_dip - 0.6).abs() < 1e-3);

    // At bottom (`scroll_y >= max - 0.5`): top active at `18.0`, bottom disabled.
    for y in [439.5, 439.8, 440.0] {
        let st = compute_scroll_edge_fade_state(ScrollEdgeStyle::Soft, y, 440.0);
        assert!(st.top_active && (st.top_feather_dip - 18.0).abs() < 1e-4, "y={y}: {st:?}");
        assert!(!st.bottom_active && st.bottom_feather_dip == 0.0, "y={y}: {st:?}");
    }
}

#[test]
fn inner_concentric_rounded_clip_geometry_matches_box_minus_one_inset() {
    let geom = compute_inner_clip_rect([20.0, 40.0, 320.0, 176.0], 12.0);
    assert_eq!(geom.rect(), [21.0, 41.0, 318.0, 174.0]);
    assert!((geom.radius - 11.0).abs() < 1e-5);

    // Clamps radius & dimensions safely at zero for tiny boxes.
    let tiny = compute_inner_clip_rect([0.0, 0.0, 1.0, 1.0], 0.5);
    assert_eq!(tiny.width, 0.0);
    assert_eq!(tiny.height, 0.0);
    assert_eq!(tiny.radius, 0.0);

    // Live runtime check: `MacScrollArea::corner_radius(12.0)` lays out its inner clip box at
    // exact `(box.x + 1, box.y + 1, box.w - 2, box.h - 2)`.
    fn view(_: &(), _: &mut Cx<()>) -> El {
        let rows = col().w_full().child(el().w_full().h(400.0));
        el().size(360.0, 240.0).child(
            el().key("outer-box")
                .absolute(20.0, 40.0)
                .size(320.0, 176.0)
                .radius(12.0)
                .continuous_corners()
                .child(
                    MacScrollArea::new("clipped-scroll", rows)
                        .corner_radius(12.0)
                        .h(176.0)
                        .build(&MacTheme::dark()),
                ),
        )
    }
    let mut rt = Runtime::new((), view, (360.0, 240.0), Env::new(true, 1.0));
    rt.frame(0.0);
    let (outer_rect, _) = rt.presented("outer-box").expect("outer box");
    let (clip_rect, _) = rt.presented("clipped-scroll-clip").expect("inner clip box");
    let expected = compute_inner_clip_rect(outer_rect, 12.0);
    for k in 0..4 {
        assert!(
            (clip_rect[k] - expected.rect()[k]).abs() < 1e-3,
            "inner clip[{k}] mismatch: got {clip_rect:?}, expected {:?}",
            expected.rect()
        );
    }
}

#[test]
fn overlay_scrollbar_enforces_3dip_edge_and_4dip_end_safe_margins() {
    // Pure layout math check for both axes.
    let v_lay = compute_overlay_scrollbar_layout(MacScrollbarAxis::Vertical, [318.0, 174.0], 0.0, 0.0);
    assert_eq!(v_lay.edge_margin_dip, 3.0);
    assert_eq!(v_lay.start_margin_dip, 4.0);
    assert_eq!(v_lay.end_margin_dip, 4.0);
    assert_eq!(v_lay.track_rect, [318.0 - 3.0 - 12.0, 4.0, 12.0, 166.0]);

    let h_lay = compute_overlay_scrollbar_layout(MacScrollbarAxis::Horizontal, [318.0, 174.0], 0.0, 0.0);
    assert_eq!(h_lay.edge_margin_dip, 3.0);
    assert_eq!(h_lay.start_margin_dip, 4.0);
    assert_eq!(h_lay.end_margin_dip, 4.0);
    assert_eq!(h_lay.track_rect, [4.0, 174.0 - 3.0 - 12.0, 310.0, 12.0]);

    // Live runtime check matching `pages/containers.rs` (`176 DIP` outer box, `r = 12`, `440/440 pt`).
    struct App {
        scroll: MacScrollState,
    }
    fn view(s: &App, _: &mut Cx<App>) -> El {
        let mut rows = col().w_full().padding(9.0).gap(4.0);
        for i in 1..=20 {
            rows = rows.child(el().w_full().h(26.0).child(text(format!("Item #{i:02}"))));
        }
        el().key("frame-box")
            .size(320.0, 176.0)
            .radius(12.0)
            .continuous_corners()
            .child(
                MacScrollArea::new("margin-scroll", rows)
                    .state(&s.scroll)
                    .edge_style(ScrollEdgeStyle::Hard)
                    .corner_radius(12.0)
                    .h(176.0)
                    .build(&MacTheme::dark()),
            )
    }

    let mut rt = Runtime::new(
        App {
            scroll: MacScrollState::new(),
        },
        view,
        (320.0, 176.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    assert!(
        (rt.state.scroll.max_scroll_y() - 440.0).abs() < 0.5,
        "expected exact 440 pt max scroll, got {}",
        rt.state.scroll.max_scroll_y()
    );

    let (inner, _) = rt.presented("margin-scroll-clip").expect("inner clip");
    let (track, _) = rt.presented("margin-scroll-scrollbar").expect("overlay track");
    let inner_right = inner[0] + inner[2];
    let inner_top = inner[1];
    let inner_bottom = inner[1] + inner[3];

    // Track margins relative to inner wall: 3.0 DIP right, 4.0 DIP top, 4.0 DIP bottom.
    assert!(
        ((inner_right - (track[0] + track[2])) - 3.0).abs() < 0.1,
        "track right margin must be 3.0 DIP (inner={inner:?}, track={track:?})"
    );
    assert!(
        ((track[1] - inner_top) - 4.0).abs() < 0.1,
        "track top margin must be 4.0 DIP (inner={inner:?}, track={track:?})"
    );
    assert!(
        ((inner_bottom - (track[1] + track[3])) - 4.0).abs() < 0.1,
        "track bottom margin must be 4.0 DIP (inner={inner:?}, track={track:?})"
    );

    // At scroll_y = 0: resting thumb right edge is 3.0 DIP from inner right wall, top is 4.0 DIP from inner top wall.
    let thumb_top = rt.state.scroll.thumb_rect();
    let thumb_right_abs = track[0] + thumb_top[0] + thumb_top[2];
    let thumb_top_abs = track[1] + thumb_top[1];
    assert!(
        ((inner_right - thumb_right_abs) - 3.0).abs() < 0.1,
        "thumb right margin at top must be 3.0 DIP (got {})",
        inner_right - thumb_right_abs
    );
    assert!(
        ((thumb_top_abs - inner_top) - 4.0).abs() < 0.1,
        "thumb top margin at scroll=0 must be 4.0 DIP (got {})",
        thumb_top_abs - inner_top
    );

    // Scroll to bottom (440 / 440 pt): resting thumb bottom edge is 4.0 DIP from inner bottom wall,
    // and right edge stays 3.0 DIP from inner right wall (clear of bottom-right rounded corner).
    rt.update(|_, tx| {
        tx.scroll_to_bottom_instant("margin-scroll");
    });
    rt.frame(1.0 / 60.0);
    rt.frame(2.0 / 60.0);
    assert!((rt.state.scroll.current_offset_y() - 440.0).abs() < 0.5);
    let thumb_bot = rt.state.scroll.thumb_rect();
    let thumb_bot_right_abs = track[0] + thumb_bot[0] + thumb_bot[2];
    let thumb_bot_bottom_abs = track[1] + thumb_bot[1] + thumb_bot[3];
    assert!(
        ((inner_right - thumb_bot_right_abs) - 3.0).abs() < 0.1,
        "thumb right margin at bottom must be 3.0 DIP (got {})",
        inner_right - thumb_bot_right_abs
    );
    assert!(
        ((inner_bottom - thumb_bot_bottom_abs) - 4.0).abs() < 0.1,
        "thumb bottom margin at scroll=max must be 4.0 DIP (got {})",
        inner_bottom - thumb_bot_bottom_abs
    );
}

#[test]
fn gpu_hard_and_soft_scroll_have_zero_pixels_above_top_edge_and_clean_corners() {
    use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};

    let Some(gpu) = Gpu::test_headless() else {
        return;
    };
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);

    struct PixelApp {
        edge_style: ScrollEdgeStyle,
        scroll: MacScrollState,
    }

    const CANVAS_W: f32 = 360.0;
    const CANVAS_H: f32 = 240.0;
    const BOX_X: f32 = 20.0;
    const BOX_Y: f32 = 32.0;
    const BOX_W: f32 = 320.0;
    const BOX_H: f32 = 176.0;
    const BG_R: u8 = 16;
    const BG_G: u8 = 32;
    const BG_B: u8 = 64;

    fn view(s: &PixelApp, _: &mut Cx<PixelApp>) -> El {
        let mut rows = col().w_full().padding(9.0).gap(4.0);
        for i in 1..=20 {
            // Bright high-contrast magenta rows so even a 1px top/corner leak is unmistakable.
            rows = rows.child(
                el().w_full()
                    .h(26.0)
                    .radius(4.0)
                    .fill(srgb_rgba(255, 32, 96, 1.0))
                    .child(text(format!("Activity Item #{i:02}")).color(Color::WHITE)),
            );
        }
        el().size(CANVAS_W, CANVAS_H)
            .fill(srgb_rgba(BG_R, BG_G, BG_B, 1.0))
            .child(
                el().key("pixel-scroll-frame")
                    .absolute(BOX_X, BOX_Y)
                    .size(BOX_W, BOX_H)
                    .radius(12.0)
                    .continuous_corners()
                    .fill(srgb_rgba(24, 26, 32, 1.0))
                    .border(1.0, srgb_rgba(120, 128, 145, 0.55))
                    .child(
                        MacScrollArea::new("pixel-scroll-vp", rows)
                            .state(&s.scroll)
                            .edge_style(s.edge_style)
                            .corner_radius(12.0)
                            .h(BOX_H)
                            .build(&MacTheme::dark()),
                    ),
            )
    }

    let target = Offscreen::new(&gpu.device, CANVAS_W as u32, CANVAS_H as u32);
    let mut hard_top_row_red_avg = 0.0_f32;
    let mut soft_top_row_red_avg = 0.0_f32;

    for edge_style in [ScrollEdgeStyle::Hard, ScrollEdgeStyle::Soft] {
        let mut rt = Runtime::new(
            PixelApp {
                edge_style,
                scroll: MacScrollState::new(),
            },
            view,
            (CANVAS_W, CANVAS_H),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt.update(|_, tx| tx.scroll_to_bottom_instant("pixel-scroll-vp"));
        rt.frame(1.0 / 60.0);
        rt.frame(2.0 / 60.0);
        assert!((rt.state.scroll.current_offset_y() - 440.0).abs() < 0.5);

        macos_optical::render_runtime_to_offscreen(
            &mut renderer,
            &gpu.device,
            &gpu.queue,
            &target,
            &mut rt,
        );
        let rgba = target.read(&gpu.device);
        let stride = CANVAS_W as usize * 4;

        // 1. Strictly ZERO leaked pixels anywhere above `BOX_Y` (`y = 0 .. BOX_Y`).
        for y in 0..(BOX_Y as usize) {
            for x in 0..(CANVAS_W as usize) {
                let idx = y * stride + x * 4;
                let (r, g, b) = (rgba[idx], rgba[idx + 1], rgba[idx + 2]);
                assert!(
                    r.abs_diff(BG_R) <= 1 && g.abs_diff(BG_G) <= 1 && b.abs_diff(BG_B) <= 1,
                    "{edge_style:?}: pixel leak above top edge at ({x}, {y}): rgb=({r},{g},{b}), expected ({BG_R},{BG_G},{BG_B})"
                );
            }
        }

        // 2. Outer corner pixels of the rounded box must remain pure backdrop (no square poke-out).
        for (cx, cy) in [
            (BOX_X as usize, BOX_Y as usize),
            ((BOX_X + BOX_W) as usize - 1, BOX_Y as usize),
            (BOX_X as usize, (BOX_Y + BOX_H) as usize - 1),
            ((BOX_X + BOX_W) as usize - 1, (BOX_Y + BOX_H) as usize - 1),
        ] {
            let idx = cy * stride + cx * 4;
            let (r, g, b) = (rgba[idx], rgba[idx + 1], rgba[idx + 2]);
            assert!(
                r.abs_diff(BG_R) <= 2 && g.abs_diff(BG_G) <= 2 && b.abs_diff(BG_B) <= 2,
                "{edge_style:?}: square corner protrusion at ({cx}, {cy}): rgb=({r},{g},{b})"
            );
        }

        // 3. Measure red intensity of row #15 (`y = BOX_Y + 2..5`, strictly inside inner clip)
        //    to prove Hard mode renders crisp un-faded color while Soft mode attenuates it via feather.
        let mut sum_r = 0u32;
        let mut count = 0u32;
        for y in (BOX_Y as usize + 2)..=(BOX_Y as usize + 4) {
            for x in (BOX_X as usize + 18)..(BOX_X as usize + 120) {
                let idx = y * stride + x * 4;
                sum_r += u32::from(rgba[idx]);
                count += 1;
            }
        }
        let avg_r = sum_r as f32 / count.max(1) as f32;
        match edge_style {
            ScrollEdgeStyle::Hard => hard_top_row_red_avg = avg_r,
            ScrollEdgeStyle::Soft => soft_top_row_red_avg = avg_r,
        }
    }

    // In Hard mode row #15 right under the inner top edge must stay vibrant (~255 red);
    // in Soft mode `ScrollFade::feather(18.0)` must visibly attenuate alpha at `y = 2..4` inside the box.
    assert!(
        hard_top_row_red_avg > 210.0,
        "Hard mode must keep top clipped row crisp & un-faded (got avg_r={hard_top_row_red_avg:.1})"
    );
    assert!(
        soft_top_row_red_avg < hard_top_row_red_avg - 80.0,
        "Soft mode must feather top 0..18 DIP inside the box (soft={soft_top_row_red_avg:.1}, hard={hard_top_row_red_avg:.1})"
    );

    // 4. Live Soft -> Hard switch at 1.5x HiDPI after scrolling to 440 / 440 pt on the SAME
    //    Runtime must immediately clear ScrollFade and keep 0 leaked pixels above `BOX_Y`.
    let scale = 1.5_f32;
    let pw = (CANVAS_W * scale).round() as u32;
    let ph = (CANVAS_H * scale).round() as u32;
    let hidpi_target = Offscreen::new(&gpu.device, pw, ph);
    let mut live_rt = Runtime::new(
        PixelApp {
            edge_style: ScrollEdgeStyle::Soft,
            scroll: MacScrollState::new(),
        },
        view,
        (CANVAS_W, CANVAS_H),
        Env::new(true, scale),
    );
    live_rt.frame(0.0);
    live_rt.update(|_, tx| tx.scroll_to_bottom_instant("pixel-scroll-vp"));
    live_rt.frame(1.0 / 60.0);
    live_rt.frame(2.0 / 60.0);
    macos_optical::render_runtime_to_offscreen(
        &mut renderer,
        &gpu.device,
        &gpu.queue,
        &hidpi_target,
        &mut live_rt,
    );

    // Switch live to Hard ("清晰边缘") while staying scrolled at 440 / 440 pt.
    live_rt.update(|s, _| s.edge_style = ScrollEdgeStyle::Hard);
    live_rt.frame(3.0 / 60.0);
    macos_optical::render_runtime_to_offscreen(
        &mut renderer,
        &gpu.device,
        &gpu.queue,
        &hidpi_target,
        &mut live_rt,
    );
    let rgba_hi = hidpi_target.read(&gpu.device);
    let stride_hi = pw as usize * 4;
    let top_px = (BOX_Y * scale).floor() as usize;
    for y in 0..top_px {
        for x in 0..(pw as usize) {
            let idx = y * stride_hi + x * 4;
            let (r, g, b) = (rgba_hi[idx], rgba_hi[idx + 1], rgba_hi[idx + 2]);
            if y + 1 < top_px {
                assert!(
                    r.abs_diff(BG_R) <= 1 && g.abs_diff(BG_G) <= 1 && b.abs_diff(BG_B) <= 1,
                    "1.5x live Soft->Hard leak above BOX_Y at ({x}, {y}): rgb=({r},{g},{b})"
                );
            } else {
                // Row `top_px - 1` sits 0.5 px above the outer frame's own gray border AA;
                // verify zero bright-red `#FF2060` row leak (`r <= BG_R + 4`).
                assert!(
                    r <= BG_R + 4 && g.abs_diff(BG_G) <= 4 && b.abs_diff(BG_B) <= 4,
                    "1.5x live Soft->Hard row leak at border AA row ({x}, {y}): rgb=({r},{g},{b})"
                );
            }
        }
    }
    // Check crisp un-faded red intensity right inside `inner_top` after live Soft->Hard switch.
    let mut hi_sum_r = 0u32;
    let mut hi_cnt = 0u32;
    for y in (top_px + 3)..=(top_px + 7) {
        for x in ((BOX_X + 18.0) * scale) as usize..((BOX_X + 120.0) * scale) as usize {
            let idx = y * stride_hi + x * 4;
            hi_sum_r += u32::from(rgba_hi[idx]);
            hi_cnt += 1;
        }
    }
    let hi_avg_r = hi_sum_r as f32 / hi_cnt.max(1) as f32;
    assert!(
        hi_avg_r > 210.0,
        "1.5x live Soft->Hard must immediately disable ScrollFade (got avg_r={hi_avg_r:.1})"
    );
}

#[test]
fn standalone_scrollbar_sits_in_flow_without_overlapping_viewport() {
    fn view(_: &(), _: &mut Cx<()>) -> El {
        let theme = MacTheme::light();
        let state = MacScrollState::new();
        let mut list = col().w_full().gap(4.0);
        for i in 0..24 {
            list = list.child(el().h(24.0).child(text(format!("Standalone {i}"))));
        }
        let vp = MacScrollArea::new("ext-vp", list)
            .state(&state)
            .show_scrollbar(false)
            .grow(1.0)
            .h(120.0)
            .build(&theme);
        let bar = MacScrollbar::new("ext-vp", &state)
            .key("ext-bar")
            .build(&theme);
        row().size(220.0, 120.0).gap(4.0).child(vp).child(bar)
    }

    let mut rt = Runtime::new((), view, (220.0, 120.0), Env::new(false, 1.0));
    rt.frame(0.0);
    let (vx, vy) = rt.find("ext-vp").expect("ext-vp");
    rt.wheel_event(WheelEvent::new(0.0, -60.0).at(vx, vy));
    for step in 1..=6 {
        rt.frame(step as f64 / 60.0);
    }

    let (vp_rect, _) = rt.presented("ext-vp").expect("viewport");
    let (bar_rect, bar_op) = rt.presented("ext-bar").expect("standalone scrollbar");
    assert!(
        bar_op > 0.5,
        "expected overflowing scrollbar visible, got {bar_op}"
    );
    assert!(
        bar_rect[0] >= vp_rect[0] + vp_rect[2] - 0.5,
        "standalone scrollbar {:?} overlapped viewport {:?}",
        bar_rect,
        vp_rect
    );
    assert!((bar_rect[2] - SCROLLBAR_TRACK_WIDTH_DIP).abs() < 0.5);
}

#[test]
fn stateless_auto_cached_scroll_area_scrolls_and_updates_scrollbar() {
    fn view(_: &(), _: &mut Cx<()>) -> El {
        let mut list = col().w_full().gap(4.0);
        for i in 0..30 {
            list = list.child(el().h(24.0).child(text(format!("Auto {i}"))));
        }
        MacScrollArea::new("auto-scroll", list)
            .size(200.0, 120.0)
            .build(&MacTheme::light())
    }
    let mut rt = Runtime::new((), view, (200.0, 120.0), Env::new(false, 1.0));
    rt.frame(0.0);
    let (vx, vy) = rt.find("auto-scroll").expect("auto-scroll");
    rt.wheel_event(WheelEvent::new(0.0, -100.0).at(vx, vy));
    for step in 1..=15 {
        rt.frame(step as f64 / 60.0);
    }
    assert!(rt.presented("auto-scroll-scrollbar").is_some());
}

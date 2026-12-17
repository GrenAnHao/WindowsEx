use rune::{Cx, El, Env, Runtime};
use shell_widget_ir::{
    CallbackToken, CrossAlign, FontRole, KeyedWidgetNode, SemanticRole, SfSymbol, UiAuditKind,
    WidgetBackground, WidgetHealthState, WidgetNode, WidgetRenderMode, WidgetSize, WidgetTree,
};
use shell_ui::widget_renderer::{
    CardRectDip, DesktopWidgetCardView, DesktopWidgetItemView, DesktopWidgetsState,
    STACK_DOT_HIDE_TIMEOUT_S, STACK_MERGE_MIN_OVERLAP, WIDGET_COLLISION_GAP_DIP,
    WIDGET_GRID_ORIGIN_X_DIP, audit_widget_elements, compute_stack_dot_center_x,
    desktop_widgets_view, find_merge_target_card, reconcile_cards_to_work_area,
    resolve_non_overlapping_position, resolve_role_color, resolve_widget_palette,
    snap_card_to_grid, wcag_contrast_ratio,
};

fn build_bad_audit_tree() -> WidgetTree {
    WidgetTree {
        manifest_id: "audit.test".to_string(),
        size: WidgetSize::Small,
        background: WidgetBackground::SystemGlass,
        root: KeyedWidgetNode::new(
            "root",
            WidgetNode::Column {
                gap_dip: 4.0,
                padding_dip: 0.0,
                align: CrossAlign::Start,
                children: vec![
                    KeyedWidgetNode::new(
                        "tiny-font",
                        WidgetNode::Text {
                            value: "Sub-11 text".to_string(),
                            font: FontRole::Micro,
                            size_dip: 9.0,
                            bold: false,
                            tabular_nums: false,
                            max_lines: 1,
                            role: SemanticRole::Primary,
                        },
                    ),
                    KeyedWidgetNode::new(
                        "clipped",
                        WidgetNode::Text {
                            value: "Extremely long unbroken string that overflows a 160 DIP widget card easily"
                                .to_string(),
                            font: FontRole::Body,
                            size_dip: 13.0,
                            bold: false,
                            tabular_nums: false,
                            max_lines: 1,
                            role: SemanticRole::Primary,
                        },
                    ),
                    KeyedWidgetNode::new(
                        "emoji-bad",
                        WidgetNode::Text {
                            value: "Sunny ☀".to_string(),
                            font: FontRole::Body,
                            size_dip: 12.0,
                            bold: false,
                            tabular_nums: false,
                            max_lines: 1,
                            role: SemanticRole::Primary,
                        },
                    ),
                    KeyedWidgetNode::new(
                        "small-btn",
                        WidgetNode::Button {
                            label: "X".to_string(),
                            icon: Some(SfSymbol::Plus),
                            token: CallbackToken::new(1, 1, "tap"),
                            min_width_dip: 16.0,
                            min_height_dip: 16.0,
                            role: SemanticRole::Primary,
                            pill: false,
                        },
                    ),
                ],
            },
        ),
        next_refresh_secs: 60,
        smart_relevance_score: 0.5,
        skeleton_loading: false,
    }
}

#[test]
fn widget_sizes_concentric_radii_and_vibrant_wcag() {
    for sz in WidgetSize::ALL_STANDARD {
        assert_eq!(sz.outer_radius_dip(), 22.0);
        assert_eq!(sz.inner_padding_dip(), 14.0);
        assert_eq!(sz.inner_radius_dip(), 8.0);
        assert_eq!(
            sz.outer_radius_dip() - sz.inner_padding_dip(),
            sz.inner_radius_dip()
        );
    }

    for dark in [false, true] {
        let palette = resolve_widget_palette(
            &WidgetBackground::SolidRgb([24, 96, 180]),
            WidgetRenderMode::Vibrant,
            dark,
            false,
            false,
            false,
        );
        let fg = resolve_role_color(&palette, SemanticRole::Primary, dark);
        assert!((fg.a - 1.0).abs() < 1e-4, "Vibrant foreground must be alpha=1.0");
        let fg_rgb = shell_ui::widget_renderer::approx_linear_to_srgb_rgb(fg);
        let ratio = wcag_contrast_ratio(fg_rgb, palette.effective_bg_rgb);
        assert!(ratio >= 4.5, "Vibrant WCAG contrast {ratio:.2} < 4.5");
    }
}

#[test]
fn smart_grid_collision_dot_center_and_merge_target() {
    let work = [0.0, 0.0, 1280.0, 800.0];
    let first = CardRectDip {
        x: 24.0,
        y: 44.0,
        w: 160.0,
        h: 160.0,
    };
    let (nx, ny) = resolve_non_overlapping_position(24.0, 44.0, WidgetSize::Small, &[first], work);
    let second = CardRectDip {
        x: nx,
        y: ny,
        w: 160.0,
        h: 160.0,
    };
    assert!(!second.collides_with_gap(first, WIDGET_COLLISION_GAP_DIP));

    let dot_cx = compute_stack_dot_center_x(first, &[second], work[2]);
    assert!(
        dot_cx > first.x + first.w && dot_cx < second.x.max(first.x + first.w + 22.0),
        "dot_cx={dot_cx}"
    );

    let overlapping = CardRectDip {
        x: 40.0,
        y: 52.0,
        w: 160.0,
        h: 160.0,
    };
    assert!(overlapping.overlap_ratio(first) >= STACK_MERGE_MIN_OVERLAP);
    let merge = find_merge_target_card(
        99,
        overlapping,
        WidgetSize::Small,
        &[
            (1, WidgetSize::Small, first),
            (2, WidgetSize::Medium, first),
        ],
    );
    assert_eq!(merge, Some(1));
    assert_eq!(
        find_merge_target_card(99, overlapping, WidgetSize::Medium, &[(1, WidgetSize::Small, first)]),
        None
    );
}

#[test]
fn smart_stack_dots_hidden_at_rest_and_auto_hide_after_timeout() {
    let mut state = DesktopWidgetsState::new([0.0, 0.0, 800.0, 600.0], true, false);
    state.cards.push(DesktopWidgetCardView {
        card_id: 7,
        x_dip: 24.0,
        y_dip: 44.0,
        size: WidgetSize::Small,
        mode_override: None,
        smart_rotate_enabled: true,
        active_index: 0,
        entries: vec![
            DesktopWidgetItemView {
                instance_id: 11,
                widget_id: "a".to_string(),
                display_name: "A".to_string(),
                enabled: true,
                tree: None,
                health: WidgetHealthState::Ok { render_us: 100 },
                ui_issues: Vec::new(),
            },
            DesktopWidgetItemView {
                instance_id: 12,
                widget_id: "b".to_string(),
                display_name: "B".to_string(),
                enabled: true,
                tree: None,
                health: WidgetHealthState::Ok { render_us: 100 },
                ui_issues: Vec::new(),
            },
        ],
    });

    let mut rt = Runtime::new(
        state,
        |s: &DesktopWidgetsState, cx: &mut Cx<DesktopWidgetsState>| desktop_widgets_view(s, cx),
        (800.0, 600.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    assert!(
        rt.find("w7-chrome-dots").is_none(),
        "resting Smart Stack must look identical to a single card with 0 dots"
    );

    rt.update(|s, _| {
        s.now_s = 1.2;
        s.dots_visible_until.insert(7, 1.0 + STACK_DOT_HIDE_TIMEOUT_S);
    });
    rt.frame(1.2);
    assert!(rt.find("w7-chrome-dots").is_some());

    rt.update(|s, _| {
        s.now_s = 1.0 + STACK_DOT_HIDE_TIMEOUT_S + 0.1;
    });
    rt.frame(3.0);
    assert!(
        !rt.state.dots_visible_for(&rt.state.cards[0]),
        "dots must expire after STACK_DOT_HIDE_TIMEOUT_S"
    );
    assert!(rt.find("w7-chrome-dots").is_none());
}

#[test]
fn ui_audit_detects_font_cut_hit_emoji_and_contrast_issues() {
    let mut state = DesktopWidgetsState::new([0.0, 0.0, 400.0, 400.0], true, false);
    let tree = build_bad_audit_tree();
    state.cards.push(DesktopWidgetCardView {
        card_id: 1,
        x_dip: 24.0,
        y_dip: 44.0,
        size: WidgetSize::Small,
        mode_override: Some(WidgetRenderMode::FullColor),
        smart_rotate_enabled: false,
        active_index: 0,
        entries: vec![DesktopWidgetItemView {
            instance_id: 1,
            widget_id: "audit.test".to_string(),
            display_name: "Audit".to_string(),
            enabled: true,
            tree: Some(std::sync::Arc::new(tree.clone())),
            health: WidgetHealthState::Ok { render_us: 100 },
            ui_issues: Vec::new(),
        }],
    });

    let mut rt = Runtime::new(
        state,
        |s: &DesktopWidgetsState, cx: &mut Cx<DesktopWidgetsState>| -> El {
            desktop_widgets_view(s, cx)
        },
        (400.0, 400.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let els = rt.elements();
    let issues = audit_widget_elements([24.0, 44.0, 160.0, 160.0], WidgetSize::Small, [28, 30, 38], &tree, &els);
    let kinds: Vec<UiAuditKind> = issues.iter().map(|i| i.kind).collect();
    assert!(kinds.contains(&UiAuditKind::SubMinFont), "kinds={kinds:?}");
    assert!(kinds.contains(&UiAuditKind::TextCut), "kinds={kinds:?}");
    assert!(kinds.contains(&UiAuditKind::ForbiddenEmoji), "kinds={kinds:?}");
    assert!(kinds.contains(&UiAuditKind::SmallHitTarget), "kinds={kinds:?}");
}

#[test]
fn bilateral_grid_eliminates_2k_150_dpi_right_gap_and_keeps_16dip_gutters() {
    // 16:10 2K (2560x1600) @ 150% DPI -> 1706.6666 x 1066.6666 DIP.
    let ww = 2560.0_f32 / 1.5;
    let wh = 1600.0_f32 / 1.5;
    let work = [0.0, 0.0, ww, wh];

    // Left-half drop snaps to exact 24 DIP left margin.
    let (lx, ly) = snap_card_to_grid(30.0, 48.0, WidgetSize::Small, work);
    assert_eq!((lx, ly), (WIDGET_GRID_ORIGIN_X_DIP, 44.0));

    // Right-edge drop snaps to exact 24 DIP right margin (1518.67 instead of legacy 1464.0).
    let (rx_small, ry_small) = snap_card_to_grid(1530.0, 48.0, WidgetSize::Small, work);
    assert_eq!(ry_small, 44.0);
    assert!(
        ((ww - (rx_small + 164.0)) - WIDGET_GRID_ORIGIN_X_DIP).abs() < 0.05,
        "Small right margin must be 24 DIP, got {}",
        ww - (rx_small + 164.0)
    );

    let (rx_med, _) = snap_card_to_grid(1350.0, 48.0, WidgetSize::Medium, work);
    assert!(
        ((ww - (rx_med + 344.0)) - WIDGET_GRID_ORIGIN_X_DIP).abs() < 0.05,
        "Medium right margin must be 24 DIP, got {}",
        ww - (rx_med + 344.0)
    );

    // Building a right-aligned cluster across the 50% midline preserves exact 16 DIP gutters.
    let mut occupied = vec![
        CardRectDip {
            x: rx_small,
            y: 44.0,
            w: 164.0,
            h: 164.0,
        },
        CardRectDip {
            x: rx_small - 360.0,
            y: 44.0,
            w: 344.0,
            h: 344.0,
        },
        CardRectDip {
            x: rx_small - 720.0,
            y: 44.0,
            w: 344.0,
            h: 164.0,
        },
    ];
    // Drop a 4th column immediately left of Weather (center < ww * 0.5, adjacent to right cluster).
    let (fourth_x, fourth_y) =
        resolve_non_overlapping_position(615.0, 44.0, WidgetSize::Small, &occupied, work);
    assert_eq!(fourth_y, 44.0);
    assert!(
        ((occupied[2].x - (fourth_x + 164.0)) - 16.0).abs() < 0.05,
        "adjacent right-cluster neighbor across midline must keep 16 DIP gutter, got {}",
        occupied[2].x - (fourth_x + 164.0)
    );
    occupied.push(CardRectDip {
        x: fourth_x,
        y: fourth_y,
        w: 164.0,
        h: 164.0,
    });

    // Legacy v3 right-clamped 5-card layout [744, 1104, 1464] migrates cleanly to 24 DIP right margin,
    // and preserves right-edge anchoring across live 150% <-> 125% DPI switches without overlap.
    let mut cards = vec![
        (1, 744.0, 44.0, WidgetSize::Medium),
        (2, 744.0, 224.0, WidgetSize::Medium),
        (3, 1104.0, 44.0, WidgetSize::Large),
        (4, 1464.0, 44.0, WidgetSize::Small),
        (5, 1464.0, 224.0, WidgetSize::Small),
    ];
    assert!(reconcile_cards_to_work_area(&mut cards, None, work, true));
    assert!(((ww - (cards[3].1 + 164.0)) - 24.0).abs() < 0.05);
    assert!(((cards[3].1 - (cards[2].1 + 344.0)) - 16.0).abs() < 0.05);
    assert!(((cards[2].1 - (cards[0].1 + 344.0)) - 16.0).abs() < 0.05);

    let work_125 = [0.0, 0.0, 2560.0 / 1.25, 1600.0 / 1.25];
    assert!(reconcile_cards_to_work_area(
        &mut cards,
        Some(work),
        work_125,
        false
    ));
    assert!(((work_125[2] - (cards[3].1 + 164.0)) - 24.0).abs() < 0.05);
    assert!(((cards[3].1 - (cards[2].1 + 344.0)) - 16.0).abs() < 0.05);

    assert!(reconcile_cards_to_work_area(
        &mut cards,
        Some(work_125),
        work,
        false
    ));
    assert!(((ww - (cards[3].1 + 164.0)) - 24.0).abs() < 0.05);
    assert!(((cards[3].1 - (cards[2].1 + 344.0)) - 16.0).abs() < 0.05);
}

#[test]
fn cross_monitor_drag_hides_source_face_and_backdrop_while_preserving_target_preview_backdrop() {
    use shell_ui::widget_renderer::{ExternalWidgetDragPreview, WidgetDragSession};

    let card = DesktopWidgetCardView {
        card_id: 42,
        x_dip: 24.0,
        y_dip: 44.0,
        size: WidgetSize::Small,
        mode_override: None,
        smart_rotate_enabled: false,
        active_index: 0,
        entries: vec![DesktopWidgetItemView {
            instance_id: 420,
            widget_id: "clock_calendar".to_string(),
            display_name: "时钟".to_string(),
            enabled: true,
            tree: None,
            health: WidgetHealthState::Ok { render_us: 10 },
            ui_issues: Vec::new(),
        }],
    };

    let mut src_state = DesktopWidgetsState::new([0.0, 0.0, 1706.6666, 1066.6666], true, false);
    src_state.sync_cards_preserving_motion(vec![card]);
    assert_eq!(src_state.compute_backdrop_regions().len(), 1);

    src_state.drag_session = Some(WidgetDragSession {
        card_id: 42,
        start_card_x: 24.0,
        start_card_y: 44.0,
        live_x: -200.0,
        live_y: 44.0,
        merge_target_card_id: None,
        cross_monitor_hidden: true,
    });
    assert!(
        src_state.compute_backdrop_regions().is_empty(),
        "source monitor must suppress glass backdrop while card is handed off to another monitor"
    );

    let mut src_rt = Runtime::new(
        src_state,
        desktop_widgets_view,
        (1706.6666, 1066.6666),
        Env::new(true, 1.5),
    );
    src_rt.frame(0.016);
    assert!(
        src_rt.find("widget-card-42").is_some(),
        "keyed drag element must remain mounted so active pointer capture continues"
    );
    assert!(
        src_rt.find("w42-chrome-body").is_none(),
        "source card chrome body must be hidden while previewed on destination monitor"
    );

    let mut dst_state = DesktopWidgetsState::new([0.0, 0.0, 1920.0, 1080.0], true, false);
    dst_state.external_drag_preview = Some(ExternalWidgetDragPreview {
        widget_id: "clock_calendar".to_string(),
        display_name: "时钟".to_string(),
        size: WidgetSize::Small,
        tree: None,
        live_x: 320.0,
        live_y: 140.0,
        snapped_x: 204.0,
        snapped_y: 44.0,
        merge_target_card_id: None,
    });
    assert_eq!(
        dst_state.compute_backdrop_regions().len(),
        1,
        "empty secondary monitor must emit glass backdrop region for incoming external drag preview"
    );
}

fn build_desk_hub_medium_tree(title: &str, artist: &str, app_name: &str) -> WidgetTree {
    use shell_widget_ir::TEXT_MAX_LINES_MARQUEE;
    WidgetTree {
        manifest_id: "desk_hub".to_string(),
        size: WidgetSize::Medium,
        background: WidgetBackground::Gradient {
            from_rgb: [46, 38, 48],
            to_rgb: [24, 22, 28],
            angle_deg: 155.0,
        },
        root: KeyedWidgetNode::new(
            "med",
            WidgetNode::Column {
                gap_dip: 6.0,
                padding_dip: 14.0,
                align: CrossAlign::Stretch,
                children: vec![
                    KeyedWidgetNode::new(
                        "top",
                        WidgetNode::Row {
                            gap_dip: 10.0,
                            padding_dip: 0.0,
                            align: CrossAlign::Center,
                            children: vec![
                                KeyedWidgetNode::new(
                                    "art_pl",
                                    WidgetNode::Image {
                                        source: String::new(),
                                        width_dip: 56.0,
                                        height_dip: 56.0,
                                        radius_dip: 12.0,
                                        fallback_icon: Some(SfSymbol::MusicNote),
                                    },
                                ),
                                KeyedWidgetNode::new(
                                    "meta",
                                    WidgetNode::Column {
                                        gap_dip: 2.0,
                                        padding_dip: 0.0,
                                        align: CrossAlign::Stretch,
                                        children: vec![
                                            KeyedWidgetNode::new(
                                                "src",
                                                WidgetNode::Text {
                                                    value: app_name.to_string(),
                                                    font: FontRole::Micro,
                                                    size_dip: 11.0,
                                                    bold: true,
                                                    tabular_nums: false,
                                                    max_lines: 1,
                                                    role: SemanticRole::OnColor,
                                                },
                                            ),
                                            KeyedWidgetNode::new(
                                                "ttl",
                                                WidgetNode::Text {
                                                    value: title.to_string(),
                                                    font: FontRole::Headline,
                                                    size_dip: 15.0,
                                                    bold: true,
                                                    tabular_nums: false,
                                                    max_lines: TEXT_MAX_LINES_MARQUEE,
                                                    role: SemanticRole::OnColor,
                                                },
                                            ),
                                            KeyedWidgetNode::new(
                                                "art",
                                                WidgetNode::Text {
                                                    value: artist.to_string(),
                                                    font: FontRole::Caption,
                                                    size_dip: 12.0,
                                                    bold: false,
                                                    tabular_nums: false,
                                                    max_lines: 1,
                                                    role: SemanticRole::OnColor,
                                                },
                                            ),
                                        ],
                                    },
                                ),
                                KeyedWidgetNode::new(
                                    "b_mute",
                                    WidgetNode::Button {
                                        label: String::new(),
                                        icon: Some(SfSymbol::SpeakerWave),
                                        token: CallbackToken::new(1, 1, "mute"),
                                        min_width_dip: 28.0,
                                        min_height_dip: 28.0,
                                        role: SemanticRole::OnColor,
                                        pill: true,
                                    },
                                ),
                            ],
                        },
                    ),
                    KeyedWidgetNode::new(
                        "prog",
                        WidgetNode::LinearGauge {
                            value_01: 0.16,
                            height_dip: 4.5,
                            role: SemanticRole::OnColor,
                        },
                    ),
                ],
            },
        ),
        next_refresh_secs: 2,
        smart_relevance_score: 0.94,
        skeleton_loading: false,
    }
}

#[test]
fn desk_hub_long_song_title_scrolls_marquee_without_pushing_volume_button() {
    let card_x = 24.0_f32;
    let card_y = 44.0_f32;
    let card_w = 344.0_f32;
    let card_h = 164.0_f32;

    // 1. Long song title from user report: volume button stays pinned at 14 DIP right inset & marquee scrolls.
    let long_tree = build_desk_hub_medium_tree(
        "十指相扣的时候 生命线就会交错",
        "Morninag",
        "汽水音乐 · 正在播放",
    );
    let mut state = DesktopWidgetsState::new([0.0, 0.0, 800.0, 400.0], true, false);
    state.cards.push(DesktopWidgetCardView {
        card_id: 1,
        x_dip: card_x,
        y_dip: card_y,
        size: WidgetSize::Medium,
        mode_override: Some(WidgetRenderMode::FullColor),
        smart_rotate_enabled: false,
        active_index: 0,
        entries: vec![DesktopWidgetItemView {
            instance_id: 1,
            widget_id: "desk_hub".to_string(),
            display_name: "桌面媒体与中枢".to_string(),
            enabled: true,
            tree: Some(std::sync::Arc::new(long_tree.clone())),
            health: WidgetHealthState::Ok { render_us: 12 },
            ui_issues: Vec::new(),
        }],
    });

    let mut rt = Runtime::new(state, desktop_widgets_view, (800.0, 400.0), Env::new(true, 1.5));
    assert!(!rt.frame(0.0), "leading marquee dwell shelf must sleep at 0 Hz instead of spinning VSync");
    let dwell_wake = rt.wake_deadline().expect("marquee dwell timer armed");
    assert!(dwell_wake > 1.0, "expected ~2s leading readability dwell, got {dwell_wake:.3}s");

    let mute_rect = rt.presented("w1-b_mute").expect("mute button mounted").0;
    assert!((mute_rect[2] - 28.0).abs() < 0.5 && (mute_rect[3] - 28.0).abs() < 0.5, "mute_rect={mute_rect:?}");
    let right_inset = (card_x + card_w) - (mute_rect[0] + mute_rect[2]);
    assert!(
        (right_inset - 14.0).abs() < 1.0,
        "volume button must stay pinned at 14 DIP concentric right inset, got {right_inset:.2} ({mute_rect:?})"
    );

    let ttl_vp = rt.presented("w1-ttl").expect("marquee viewport mounted").0;
    assert!((ttl_vp[2] - 212.0).abs() < 1.5, "expected 212 DIP metadata slot, got {}", ttl_vp[2]);
    let strip_rect = rt.presented("w1-ttl-chrome-strip").expect("marquee strip mounted").0;
    let m0_rect0 = rt.presented("w1-ttl-chrome-m0").expect("marquee copy 0 mounted").0;
    assert!(
        (strip_rect[2] - 2.0 * (m0_rect0[2] + 36.0)).abs() < 1.0,
        "strip width {} must equal 2 * (copy {} + 36) for seamless -0.5 loop wrap",
        strip_rect[2],
        m0_rect0[2]
    );

    let issues = audit_widget_elements([card_x, card_y, card_w, card_h], WidgetSize::Medium, [32, 28, 36], &long_tree, &rt.elements());
    assert!(issues.is_empty(), "expected 0 HIG issues on long marquee title, got {issues:?}");

    // Advance past leading dwell: marquee copy 0 translates smoothly leftward with 0 view rebuilds.
    rt.frame(dwell_wake + 0.05);
    let rebuilds_before = rt.stats.rebuilds;
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    let m0_rect1 = rt.presented("w1-ttl-chrome-m0").expect("marquee copy 0 after scroll").0;
    assert!(
        m0_rect1[0] < m0_rect0[0] - 8.0,
        "expected marquee to translate leftward: x0={} -> x1={}",
        m0_rect0[0],
        m0_rect1[0]
    );
    assert_eq!(rt.stats.rebuilds, rebuilds_before, "marquee scroll must produce 0 view rebuilds");

    // 2. Occluding surface pauses marquee immediately to 0 Hz.
    rt.update(|s, _| {
        s.set_surface_occluded(true);
    });
    rt.frame(1.0 / 60.0);
    assert!(rt.presented("w1-ttl-chrome-strip").is_none(), "occluded card must disable marquee strip");
    assert_eq!(rt.wake_deadline(), None, "occluded card must rest at 0 Hz");

    // 3. Short song title stays stationary at 0 Hz with no marquee strip.
    let short_tree = build_desk_hub_medium_tree("晴天", "周杰伦", "汽水音乐 · 正在播放");
    rt.update(|s, _| {
        s.set_surface_occluded(false);
        s.cards[0].entries[0].tree = Some(std::sync::Arc::new(short_tree));
    });
    rt.frame(1.0 / 60.0);
    assert!(rt.presented("w1-ttl-chrome-strip").is_none(), "short title must stay stationary");
    assert_eq!(rt.wake_deadline(), None, "short title must rest at 0 Hz");
    let mute_short = rt.presented("w1-b_mute").expect("mute button on short title").0;
    assert!(
        (mute_short[0] - mute_rect[0]).abs() < 0.5,
        "volume button X must be identical for short ({}) and long ({}) titles",
        mute_short[0],
        mute_rect[0]
    );
}

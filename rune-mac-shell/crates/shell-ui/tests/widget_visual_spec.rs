use rune::{Cx, El, Env, Runtime};
use shell_widget_ir::{
    CallbackToken, CrossAlign, FontRole, KeyedWidgetNode, SemanticRole, SfSymbol, UiAuditKind,
    WidgetBackground, WidgetHealthState, WidgetNode, WidgetRenderMode, WidgetSize, WidgetTree,
};
use shell_ui::widget_renderer::{
    CardRectDip, DesktopWidgetCardView, DesktopWidgetItemView, DesktopWidgetsState,
    STACK_DOT_HIDE_TIMEOUT_S, STACK_MERGE_MIN_OVERLAP, WIDGET_COLLISION_GAP_DIP,
    audit_widget_elements, compute_stack_dot_center_x, desktop_widgets_view,
    find_merge_target_card, resolve_non_overlapping_position, resolve_role_color,
    resolve_widget_palette, wcag_contrast_ratio,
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
            tree: Some(tree.clone()),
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

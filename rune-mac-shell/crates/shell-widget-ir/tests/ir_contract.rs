use shell_widget_ir::{
    CallbackToken, CrossAlign, FontRole, KeyedWidgetNode, SemanticRole, SfSymbol,
    WidgetAppearancePolicy, WidgetBackground, WidgetManifest, WidgetNode, WidgetRenderMode,
    WidgetSize, WidgetTree, contains_forbidden_emoji,
};

#[test]
fn widget_sizes_and_concentric_geometry_match_apple_hig() {
    assert_eq!(WidgetSize::Small.dimensions_dip(), (164.0, 164.0));
    assert_eq!(WidgetSize::Medium.dimensions_dip(), (344.0, 164.0));
    assert_eq!(WidgetSize::Large.dimensions_dip(), (344.0, 344.0));
    assert_eq!(WidgetSize::XLarge.dimensions_dip(), (704.0, 344.0));
    assert_eq!(WidgetSize::AccCircular.dimensions_dip(), (76.0, 76.0));
    assert_eq!(WidgetSize::AccCorner.dimensions_dip(), (76.0, 76.0));
    assert_eq!(WidgetSize::AccRect.dimensions_dip(), (168.0, 76.0));
    assert_eq!(WidgetSize::AccInline.dimensions_dip(), (344.0, 32.0));

    for size in WidgetSize::ALL_STANDARD {
        assert!(!size.is_accessory());
        assert_eq!(size.outer_radius_dip(), 22.0);
        assert_eq!(size.inner_padding_dip(), 14.0);
        assert_eq!(size.inner_radius_dip(), 8.0);
    }
    for size in WidgetSize::ALL_ACCESSORY {
        assert!(size.is_accessory());
    }
}

#[test]
fn emoji_detector_blocks_pictographs_and_allows_typography() {
    assert!(contains_forbidden_emoji("Sunny ☀️"));
    assert!(contains_forbidden_emoji("Alert 🔥"));
    assert!(contains_forbidden_emoji("Done ✓"));
    assert!(contains_forbidden_emoji("\u{E001}"));
    assert!(!contains_forbidden_emoji("22°C · ↑12% · 09:41 — Mon • Shanghai"));
}

#[test]
fn appearance_policy_and_ir_tree_basics() {
    assert_eq!(
        WidgetAppearancePolicy::default(),
        WidgetAppearancePolicy::AlwaysFullColor
    );
    assert_eq!(
        WidgetAppearancePolicy::AlwaysFullColor.resolve(false),
        WidgetRenderMode::FullColor
    );
    assert_eq!(
        WidgetAppearancePolicy::Auto.resolve(true),
        WidgetRenderMode::FullColor
    );
    assert_eq!(
        WidgetAppearancePolicy::Auto.resolve(false),
        WidgetRenderMode::Vibrant
    );
    let tree = WidgetTree {
        manifest_id: "weather_air".to_string(),
        size: WidgetSize::Medium,
        background: WidgetBackground::SystemGlass,
        root: KeyedWidgetNode::new(
            "root",
            WidgetNode::Column {
                gap_dip: 8.0,
                padding_dip: 14.0,
                align: CrossAlign::Start,
                children: vec![KeyedWidgetNode::new(
                    "btn",
                    WidgetNode::Button {
                        label: "Refresh".to_string(),
                        icon: Some(SfSymbol::Refresh),
                        token: CallbackToken::new(1, 2, "refresh"),
                        min_width_dip: 28.0,
                        min_height_dip: 28.0,
                        role: SemanticRole::Primary,
                        pill: true,
                    },
                )],
            },
        ),
        next_refresh_secs: 300,
        smart_relevance_score: 0.8,
        skeleton_loading: false,
    };
    assert_eq!(tree.size, WidgetSize::Medium);
    assert_eq!(WidgetManifest::default().accent_rgb, [0, 122, 255]);
    assert_eq!(FontRole::Micro.default_size_dip(), 11.0);
}

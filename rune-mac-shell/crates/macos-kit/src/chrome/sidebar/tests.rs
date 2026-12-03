use super::*;
use rune::{Cx, Env, Runtime};

#[test]
fn sidebar_densities_dual_headers_negative_bleed_and_hover_chevron_match_spec() {
    // Row heights & unified `r = 8.0` selection radius (`T1-P1-06`).
    assert_eq!(SidebarRowDensity::Small.row_height_dip(), 24.0);
    assert_eq!(SidebarRowDensity::Medium.row_height_dip(), 32.0);
    assert_eq!(SidebarRowDensity::Large.row_height_dip(), 36.0);
    assert_eq!(SidebarRowDensity::Small.selection_radius_dip(), 8.0);
    assert_eq!(SidebarRowDensity::Medium.selection_radius_dip(), 8.0);
    assert_eq!(SidebarRowDensity::Large.selection_radius_dip(), 8.0);
    assert_eq!(SidebarRowDensity::Small.row_container_radius_dip(), 5.0);
    assert_eq!(SidebarRowDensity::Medium.row_container_radius_dip(), 5.0);
    assert_eq!(SidebarRowDensity::Large.row_container_radius_dip(), 8.0);

    // Dual-state Section Header heights (`19/34`, `22/39`, `25/43`, `T1-P1-07`).
    assert_eq!(SidebarRowDensity::Small.section_header_height_for(true), 19.0);
    assert_eq!(SidebarRowDensity::Small.section_header_height_for(false), 34.0);
    assert_eq!(SidebarRowDensity::Medium.section_header_height_for(true), 22.0);
    assert_eq!(SidebarRowDensity::Medium.section_header_height_for(false), 39.0);
    assert_eq!(SidebarRowDensity::Large.section_header_height_for(true), 25.0);
    assert_eq!(SidebarRowDensity::Large.section_header_height_for(false), 43.0);

    // Typography: items `11/13/15 w=500`, Large header `13pt Bold`.
    assert_eq!(
        (
            SidebarRowDensity::Small.item_text_style().size,
            SidebarRowDensity::Small.item_text_style().weight
        ),
        (11.0, 500.0)
    );
    assert_eq!(
        (
            SidebarRowDensity::Medium.item_text_style().size,
            SidebarRowDensity::Medium.item_text_style().weight
        ),
        (13.0, 500.0)
    );
    assert_eq!(
        (
            SidebarRowDensity::Large.item_text_style().size,
            SidebarRowDensity::Large.item_text_style().weight
        ),
        (15.0, 500.0)
    );
    assert_eq!(
        (
            SidebarRowDensity::Large.section_header_text_style().size,
            SidebarRowDensity::Large.section_header_text_style().weight
        ),
        (13.0, 700.0)
    );

    struct State {
        collapsed: bool,
        selected: usize,
        folder_open: bool,
    }

    fn view(s: &State, _: &mut Cx<State>) -> El {
        let theme = MacTheme::dark();
        let sec1 = MacSidebarSection::new("Favorites")
            .key("fav-sec")
            .collapsed(s.collapsed)
            .count(2)
            .on_toggle(|st: &mut State, _| st.collapsed = !st.collapsed)
            .item(
                MacSidebarItem::new("recents", "Recents")
                    .icon(&MacIcon::SPARKLES)
                    .selected(s.selected == 0)
                    .on_select(|st: &mut State| st.selected = 0),
            )
            .item(
                MacSidebarItem::new("projects", "Projects")
                    .icon(&MacIcon::FOLDER)
                    .expanded(s.folder_open)
                    .depth(1)
                    .selected(s.selected == 1)
                    .on_toggle_expand(|st: &mut State, _| st.folder_open = !st.folder_open)
                    .on_select(|st: &mut State| st.selected = 1),
            );
        let sec2 = MacSidebarSection::new("Locations")
            .key("loc-sec")
            .item(MacSidebarItem::new("icloud", "iCloud Drive").icon(&MacIcon::DOC));

        let edge = MacSidebar::new()
            .key("edge-sidebar")
            .mode(SidebarPresentationMode::EdgeToEdge)
            .density(SidebarRowDensity::Medium)
            .section(sec1)
            .section(sec2)
            .build(&theme);

        let floating = MacSidebar::new()
            .key("float-sidebar")
            .mode(SidebarPresentationMode::FloatingGlass)
            .density(SidebarRowDensity::Large)
            .scroll_edge(ScrollEdgeStyle::Hard)
            .item(MacSidebarItem::new("docs", "Documents").icon(&MacIcon::DOC).count(14))
            .build(&theme);

        row().w(500.0).h(320.0).child(edge).child(floating)
    }

    let mut rt = Runtime::new(
        State {
            collapsed: false,
            selected: 0,
            folder_open: false,
        },
        view,
        (500.0, 320.0),
        Env::new(true, 1.5),
    );
    rt.frame(0.0);

    let (edge_rect, _) = rt.presented("edge-sidebar-panel").expect("edge sidebar");
    assert!((edge_rect[2] - SIDEBAR_WIDTH_DIP).abs() < 2.0);
    let (recents_rect, _) = rt.presented("recents").expect("recents");
    let (sel_rect, _) = rt.presented("recents-selection").expect("selection pill");
    // Selection pill bleeds `-4.0pt` left and right (`+8.0pt` wider than item slot).
    assert!(
        ((sel_rect[0] - (recents_rect[0] - 4.0)).abs() < 0.5)
            && ((sel_rect[2] - (recents_rect[2] + 8.0)).abs() < 0.5),
        "expected -4pt bleed: item={recents_rect:?}, sel={sel_rect:?}"
    );

    // First section header height = 22.0pt, second section header height = 39.0pt.
    let (hdr1, _) = rt.presented("Favorites").expect("first header");
    let (hdr2, _) = rt.presented("Locations").expect("second header");
    assert!((hdr1[3] - 22.0).abs() < 0.5, "hdr1={hdr1:?}");
    assert!((hdr2[3] - 39.0).abs() < 0.5, "hdr2={hdr2:?}");

    // Disclosure chevron is right-aligned near the trailing edge of the header (`T1-P1-07`).
    let (chev_rect, chev_rest_opacity) = rt
        .presented("Favorites-chevron")
        .expect("header chevron at rest");
    assert!(
        chev_rect[0] > hdr1[0] + hdr1[2] * 0.75,
        "chevron should be right-aligned: chev={chev_rect:?}, hdr={hdr1:?}"
    );
    assert!(
        chev_rest_opacity <= 0.01,
        "disclosure chevron must be hidden at rest, got {chev_rest_opacity}"
    );

    // Hovering the section header reveals its disclosure chevron (`group_opacity(0.0, 1.0)`).
    let (hx, hy) = rt.find("Favorites").expect("section header");
    rt.pointer_move(hx, hy);
    rt.frame(0.5);
    let (_, chev_opacity) = rt
        .presented("Favorites-chevron")
        .expect("header chevron hovered");
    assert!(chev_opacity >= 0.99);

    // Clicking folder disclosure toggles nested outline expansion.
    let (fx, fy) = rt.find("projects-folder-disc").expect("folder disclosure");
    rt.pointer_down(fx, fy);
    rt.pointer_up(fx, fy);
    rt.frame(0.6);
    assert!(rt.state.folder_open);

    // Clicking header toggles collapsed state and hides items.
    let (hx2, hy2) = rt.find("Favorites").expect("section header");
    rt.pointer_down(hx2, hy2);
    rt.pointer_up(hx2, hy2);
    rt.frame(0.7);
    assert!(rt.state.collapsed);
    assert!(rt.presented("recents").is_none());
}

#[test]
fn sidebar_split_snap_to_collapse_and_reduce_motion_work() {
    let mut split = SidebarSplitCollapseState::new(240.0, 180.0, 320.0);
    assert!(!split.is_collapsed());
    // Dragging below 180 * 0.55 = 99 -> collapses to 0.
    split.drag_to(90.0, false);
    assert!(split.is_collapsed());
    for _ in 0..90 {
        split.step(1.0 / 60.0, false);
    }
    assert!(split.current_width() < 0.5);

    // Toolbar toggle restores expanded width with DEFAULT_SYSTEM spring (or instant under RM).
    split.toggle(true);
    assert!(!split.is_collapsed());
    assert_eq!(split.current_width(), 240.0);
    assert!(!split.is_animating());
}

#[test]
fn full_height_sidebar_search_field_geometry_matches_macos27_spec() {
    use crate::chrome::{MacTrafficLights, TrafficLightSize};

    fn view(_: &(), _: &mut Cx<()>) -> El {
        let theme = MacTheme::dark();
        let lights = MacTrafficLights::new()
            .key("sb-lights")
            .size(TrafficLightSize::Classic12)
            .build(&theme);
        let search = el()
            .key("sb-search-inner")
            .w_full()
            .h(SIDEBAR_SEARCH_HEIGHT_DIP);
        row().w_full().h_full().child(
            MacSidebar::new()
                .key("fh-sb")
                .width(220.0)
                .mode(SidebarPresentationMode::EdgeToEdge)
                .traffic_lights(lights)
                .search_field(search)
                .section(
                    MacSidebarSection::new("Workspace")
                        .key("fh-first-sec")
                        .item(MacSidebarItem::new("fh-home", "Home").icon(&MacIcon::STAR)),
                )
                .build(&theme),
        )
    }

    let mut rt = Runtime::new((), view, (300.0, 400.0), Env::new(true, 1.5));
    rt.frame(0.0);

    let (zone, _) = rt.presented("fh-sb-traffic-zone").expect("traffic safe zone");
    assert!((zone[1] - 0.0).abs() < 0.2 && (zone[3] - 44.0).abs() < 0.2, "zone={zone:?}");

    let (lights, _) = rt.presented("sb-lights").expect("traffic lights");
    assert!((lights[0] - 16.0).abs() < 0.2, "lights x must be 16 DIP: {lights:?}");
    let lights_center_y = lights[1] + lights[3] * 0.5;
    assert!(
        (lights_center_y - 22.0).abs() < 0.5,
        "lights must be vertically centered in 0..44 DIP: {lights:?}"
    );

    let (search_box, _) = rt.presented("fh-sb-search-box").expect("search box");
    assert!(
        (search_box[0] - 12.0).abs() < 0.2,
        "search x must be 12 DIP: {search_box:?}"
    );
    assert!(
        (search_box[1] - 48.0).abs() < 0.2,
        "search y must be 48 DIP: {search_box:?}"
    );
    assert!(
        (search_box[2] - (220.0 - 24.0)).abs() < 1.0,
        "search width must be sidebar_w - 24 DIP: {search_box:?}"
    );
    assert!(
        (search_box[3] - 28.0).abs() < 0.2,
        "search height must be 28 DIP: {search_box:?}"
    );

    // First section header starts cleanly 12 DIP below search bottom (48 + 28 + 12 = 88 DIP).
    let (hdr, _) = rt.presented("Workspace").expect("first section header");
    let gap = hdr[1] - (search_box[1] + search_box[3]);
    assert!(
        (gap - 12.0).abs() < 0.5,
        "expected 12 DIP pure gap between SearchField bottom and first section header, got {gap} (search={search_box:?}, hdr={hdr:?})"
    );
}

#[test]
fn sidebar_selection_switch_keeps_icons_and_labels_stable_without_frame1_crossfade() {
    struct State {
        selected: usize,
    }
    fn view(s: &State, _cx: &mut Cx<State>) -> El {
        let theme = MacTheme::dark();
        row().w_full().h_full().child(
            MacSidebar::new()
                .key("nav-sb")
                .width(210.0)
                .mode(SidebarPresentationMode::EdgeToEdge)
                .item(
                    MacSidebarItem::new("nav-overview", "Overview")
                        .icon(&MacIcon::SPARKLES)
                        .selected(s.selected == 0)
                        .on_select(|st: &mut State| st.selected = 0),
                )
                .item(
                    MacSidebarItem::new("nav-foundations", "Foundations")
                        .icon(&MacIcon::SLIDERS_HORIZONTAL)
                        .selected(s.selected == 1)
                        .on_select(|st: &mut State| st.selected = 1),
                )
                .build(&theme),
        )
    }

    let mut rt = Runtime::new(State { selected: 1 }, view, (300.0, 260.0), Env::new(true, 1.5));
    rt.frame(0.0);
    let (ov_lbl_before, ov_op_before) = rt.presented("nav-overview-label").expect("overview label");
    let (fd_lbl_before, fd_op_before) = rt.presented("nav-foundations-label").expect("foundations label");
    assert!(ov_op_before >= 0.99 && fd_op_before >= 0.99);

    // Switch selection from Foundations (1) -> Overview (0) and inspect Frame 1.
    let (ox, oy) = rt.find("nav-overview").expect("overview hit");
    rt.pointer_down(ox, oy);
    rt.pointer_up(ox, oy);
    rt.frame(1.0 / 60.0);

    assert_eq!(rt.state.selected, 0);
    let (ov_lbl_after, ov_op_after) = rt.presented("nav-overview-label").expect("overview label f1");
    let (fd_lbl_after, fd_op_after) = rt.presented("nav-foundations-label").expect("foundations label f1");
    assert!(
        ov_op_after >= 0.99 && fd_op_after >= 0.99,
        "sidebar labels must never cross-fade on selection switch: overview={ov_op_after}, foundations={fd_op_after}"
    );
    assert!(
        (ov_lbl_after[0] - ov_lbl_before[0]).abs() < 0.2
            && (fd_lbl_after[0] - fd_lbl_before[0]).abs() < 0.2,
        "sidebar labels must not shift horizontally when selection pill mounts/unmounts"
    );
}

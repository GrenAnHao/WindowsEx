use macos_kit::chrome::{
    MacSidebar, MacSidebarItem, MacSidebarSection, MacToolbar, MacToolbarGroup, MacTrafficLights,
    MacUtilityPanel, MacUtilityPanelTab, MacUtilityPanelTabBar, MacWindowChrome,
    SidebarPresentationMode, SidebarRowDensity, TrafficLightSize, WindowChromeConfig,
    mac_toolbar_glass_button,
};
use macos_kit::containers::{
    MacFormRow, MacGroupBox, MacGroupedForm, MacList, MacListItem, MacOutlineNode,
    MacOutlineView, MacScrollArea, MacScrollState, MacScrollbar, MacTable, MacTableCell,
    MacTableColumn, MacTableRow, SortDirection,
};
use macos_kit::controls::{
    BadgeStyle, MacBadge, MacSearchField, MacSegmentedControl, MacSwitch, SearchFieldStyle,
};
use macos_kit::icons::MacIcon;
use macos_kit::theme::MacTheme;
use macos_kit::tokens::colors::{MacAccent, srgb_rgba};
use macos_kit::tokens::glass::ScrollEdgeStyle;
use macos_kit::tokens::sizes::ControlSize;
use macos_kit::tokens::typography::{MacTextRole, MacTextStyleExt, MacTypography};
use rune::{Align, Color, Cx, El, TextEdit, col, el, row, text};

pub(super) struct ContainersShowcaseState {
    scroll_soft: MacScrollState,
    scroll_hard: MacScrollState,
}

impl ContainersShowcaseState {
    pub(super) fn new() -> Self {
        Self {
            scroll_soft: MacScrollState::new(),
            scroll_hard: MacScrollState::new(),
        }
    }
}

fn build_demo_scroll_area(
    key: &str,
    edge_style: ScrollEdgeStyle,
    scroll_state: &MacScrollState,
    theme: &MacTheme,
) -> El {
    let pal = theme.palette();
    let rows = (1..=14).map(|i| {
        row()
            .w_full()
            .h(24.0)
            .px(8.0)
            .justify_between()
            .center_y()
            .radius(5.0)
            .fill(if i % 2 == 0 {
                pal.fill_quaternary
            } else {
                Color::TRANSPARENT
            })
            .child(
                text(format!("Layer Token #{i:02}"))
                    .font(MacTypography::control_label(ControlSize::Small, false))
                    .color(pal.label_primary),
            )
            .child(
                text(format!("{}.0 px", i * 4))
                    .font(MacTypography::control_label(ControlSize::Small, false).tabular_nums())
                    .color(pal.label_secondary),
            )
    });
    let viewport = MacScrollArea::new(key, col().w_full().gap(2.0).children(rows))
        .state(scroll_state)
        .edge_style(edge_style)
        .show_scrollbar(false)
        .size(214.0, 146.0)
        .build(theme);
    row()
        .gap(4.0)
        .center_y()
        .child(viewport)
        .child(MacScrollbar::new(key, scroll_state).build(theme))
}

pub(super) fn containers_chrome_showcase_view(
    state: &ContainersShowcaseState,
    _: &mut Cx<ContainersShowcaseState>,
) -> El {
    let light = MacTheme::light().with_dpi_scale(1.5);
    let dark = MacTheme::dark().with_dpi_scale(1.5);
    let scroll_soft = &state.scroll_soft;
    let scroll_hard = &state.scroll_hard;
    let mut toolbar_search = TextEdit::new("Search files");
    toolbar_search.focused = false;

    // 4 Window Chrome configurations + Utility Panel across the top strip.
    let win_default = MacWindowChrome::new(WindowChromeConfig::Default { show_title: true })
        .key("win-default")
        .title("Default 31pt")
        .size(240.0, 128.0)
        .shadow_headroom(None)
        .content(
            col()
                .padding(12.0)
                .gap(4.0)
                .child(text("Standard Titlebar").font(MacTypography::style(MacTextRole::Headline, false)).color(light.palette().label_primary))
                .child(text("14pt traffic lights").font(MacTypography::style(MacTextRole::Caption1, false)).color(light.palette().label_secondary)),
        )
        .build(&light);

    let win_compact = MacWindowChrome::new(WindowChromeConfig::UnifiedCompactToolbar)
        .key("win-compact")
        .title("Compact 40pt")
        .size(310.0, 128.0)
        .shadow_headroom(None)
        .toolbar_trailing(
            MacToolbarGroup::new()
                .compact(true)
                .glass(true)
                .item(mac_toolbar_glass_button(
                    "tb-share",
                    &MacIcon::SHARE,
                    "Share",
                    false,
                    |_: &mut ContainersShowcaseState, _| {},
                    &light,
                ))
                .separator()
                .item(mac_toolbar_glass_button(
                    "tb-plus",
                    &MacIcon::PLUS,
                    "Add",
                    true,
                    |_: &mut ContainersShowcaseState, _| {},
                    &light,
                ))
                .build(&light),
        )
        .content(
            row()
                .padding(12.0)
                .center_y()
                .child(MacSearchField::new(&toolbar_search).field_style(SearchFieldStyle::ToolbarPill).width(Some(180.0)).build(&light)),
        )
        .build(&light);

    let win_unified_dark = MacWindowChrome::new(WindowChromeConfig::UnifiedToolbar)
        .key("win-unified")
        .title("Unified 52pt")
        .size(380.0, 184.0)
        .shadow_headroom(None)
        .sidebar(
            MacSidebar::new()
                .width(152.0)
                .mode(SidebarPresentationMode::EdgeToEdge)
                .density(SidebarRowDensity::Small)
                .top_inset(52.0)
                .section(
                    MacSidebarSection::new("Library")
                        .reveal_chevron(true)
                        .item(MacSidebarItem::new("all", "All Photos").icon(&MacIcon::SPARKLES).selected(true).count(48))
                        .item(MacSidebarItem::new("fav", "Favorites").icon(&MacIcon::HEART)),
                )
                .build(&dark),
        )
        .toolbar_trailing(
            MacSegmentedControl::new(&["Day", "Month"], Some(0))
                .size(ControlSize::Small)
                .build(&dark.over_glass()),
        )
        .content(
            col()
                .padding(12.0)
                .gap(6.0)
                .child(text("Unified + EdgeToEdge Sidebar").font(MacTypography::style(MacTextRole::Headline, false)).color(dark.palette().label_primary))
                .child(MacBadge::new("blur 80 / 120").badge_style(BadgeStyle::Accent).build(&dark)),
        )
        .build(&dark);

    let win_expanded_dark = MacWindowChrome::new(WindowChromeConfig::ExpandedToolbar)
        .key("win-expanded")
        .title("Expanded 75pt")
        .subtitle("31pt Title + 44pt Toolbar")
        .size(310.0, 152.0)
        .shadow_headroom(None)
        .toolbar(
            MacToolbar::new()
                .leading_group(
                    MacToolbarGroup::new()
                        .item(mac_toolbar_glass_button("exp-prev", &MacIcon::CHEVRON_LEFT, "Back", false, |_: &mut ContainersShowcaseState, _| {}, &dark))
                        .item(mac_toolbar_glass_button("exp-next", &MacIcon::CHEVRON_RIGHT, "Forward", false, |_: &mut ContainersShowcaseState, _| {}, &dark)),
                    &dark,
                )
                .trailing_group(
                    MacToolbarGroup::new()
                        .item(mac_toolbar_glass_button("exp-ref", &MacIcon::REFRESH, "Reload", false, |_: &mut ContainersShowcaseState, _| {}, &dark)),
                    &dark,
                ),
        )
        .content(
            col()
                .padding(12.0)
                .child(text("Two-tier navigation header").font(MacTypography::style(MacTextRole::Subheadline, false)).color(dark.palette().label_secondary)),
        )
        .build(&dark);

    let utility_panel = MacUtilityPanel::new("Inspector")
        .key("util-panel")
        .title_icon(&MacIcon::SLIDERS_HORIZONTAL)
        .size(210.0, 184.0)
        .shadow_headroom(None)
        .tab_bar(
            MacUtilityPanelTabBar::new()
                .tab(MacUtilityPanelTab::new("u-style", &MacIcon::SLIDERS_HORIZONTAL, "Style").selected(true))
                .tab(MacUtilityPanelTab::new("u-gear", &MacIcon::GEAR, "Setup"))
                .tab(MacUtilityPanelTab::new("u-info", &MacIcon::INFO_CIRCLE, "Info")),
            &dark,
        )
        .content(
            col()
                .padding(10.0)
                .gap(6.0)
                .child(text("10pt Utility Dots").font(MacTypography::style(MacTextRole::Caption1, false)).color(dark.palette().label_secondary))
                .child(MacTrafficLights::new().size(TrafficLightSize::Utility).build(&dark)),
        )
        .build(&dark);

    // Bottom containers: FloatingGlass Sidebar + GroupedForm + GroupBox (Light), Table + OutlineView + List + ScrollArea (Dark).
    let floating_sidebar = MacSidebar::new()
        .width(210.0)
        .mode(SidebarPresentationMode::FloatingGlass)
        .density(SidebarRowDensity::Medium)
        .scroll_edge(ScrollEdgeStyle::Soft)
        .section(
            MacSidebarSection::new("Workspace")
                .count(3)
                .item(MacSidebarItem::new("sb-1", "Components").icon(&MacIcon::FOLDER).selected(true).badge("34"))
                .item(MacSidebarItem::new("sb-2", "Glass Tokens").icon(&MacIcon::SPARKLES))
                .item(MacSidebarItem::new("sb-3", "Motion Curves").icon(&MacIcon::PLAY).depth(1)),
        )
        .section(
            MacSidebarSection::new("Density · Large")
                .density(SidebarRowDensity::Large)
                .item(MacSidebarItem::new("sb-4", "Trash").icon(&MacIcon::TRASH)),
        )
        .build(&light);

    let grouped_form = MacGroupedForm::new()
        .header("System Preferences")
        .footer("Concentric 12pt grouped rows with 8pt separators")
        .row(
            MacFormRow::new("Wi-Fi")
                .icon_badge(&MacIcon::WIFI, MacAccent::Blue.color(false, false))
                .subtitle("Studio 6E · Connected")
                .trailing(MacSwitch::new(true).size(ControlSize::Small).build(&light)),
        )
        .row(
            MacFormRow::new("Notifications")
                .icon_badge(&MacIcon::BELL, MacAccent::Red.color(false, false))
                .detail("Deliver Quietly")
                .chevron(true),
        )
        .row(
            MacFormRow::new("Display")
                .icon_badge(&MacIcon::SUN, MacAccent::Orange.color(false, false))
                .detail("150% HiDPI")
                .chevron(true),
        )
        .build(&light);

    let group_box = MacGroupBox::new()
        .title("GroupBox Container")
        .header_accessory(MacBadge::new("Inset Group").badge_style(BadgeStyle::Subtle).build(&light))
        .child(
            row()
                .justify_between()
                .center_y()
                .child(text("Reduce Transparency").font(MacTypography::style(MacTextRole::Body, false)).color(light.palette().label_primary))
                .child(MacSwitch::new(false).size(ControlSize::Small).build(&light)),
        )
        .build(&light);

    let table = MacTable::new()
        .sort("size", SortDirection::Descending)
        .alternating_rows(true)
        .column_separators(true)
        .column(MacTableColumn::new("name", "Name").flex(1.6).sortable(true))
        .column(MacTableColumn::new("kind", "Kind").width(72.0))
        .column(MacTableColumn::new("size", "Size").width(88.0).align(Align::End).sortable(true))
        .row(MacTableRow::new("r1", vec![MacTableCell::text("materials.rs"), MacTableCell::text("Rust"), MacTableCell::tabular("18.4 KB")]).selected(true))
        .row(MacTableRow::new("r2", vec![MacTableCell::text("window.rs"), MacTableCell::text("Rust"), MacTableCell::tabular("46.2 KB")]))
        .row(MacTableRow::new("r3", vec![MacTableCell::text("tokens.rs"), MacTableCell::text("Rust"), MacTableCell::tabular("31.9 KB")]))
        .build(&dark);

    let outline = MacOutlineView::new()
        .column(MacTableColumn::new("node", "Hierarchy").flex(1.4))
        .column(MacTableColumn::new("items", "Count").width(60.0).align(Align::End))
        .root(
            MacOutlineNode::new("root-kit", "macos-kit")
                .icon(&MacIcon::FOLDER)
                .expanded(true)
                .cells(vec![MacTableCell::tabular("5")])
                .child(MacOutlineNode::new("n1", "tokens").icon(&MacIcon::FOLDER).selected(true).cells(vec![MacTableCell::tabular("4")]))
                .child(MacOutlineNode::new("n2", "overlays").icon(&MacIcon::FOLDER).cells(vec![MacTableCell::tabular("6")])),
        )
        .build(&dark);

    let list_view = MacList::new()
        .title("Recent Targets")
        .item(MacListItem::new("l1", "Control Center").icon(&MacIcon::SLIDERS_HORIZONTAL).detail("Popover").selected(true))
        .item(MacListItem::new("l2", "Spotlight HUD").icon(&MacIcon::SEARCH).detail("Panel"))
        .build(&dark);

    el()
        .w_full()
        .h_full()
        .child(
            row()
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .child(el().w(780.0).h_full().fill(srgb_rgba(248, 247, 244, 1.0)))
                .child(el().grow(1.0).h_full().fill(srgb_rgba(22, 24, 31, 1.0))),
        )
        .child(
            col()
                .w_full()
                .h_full()
                .padding(18.0)
                .gap(14.0)
                .child(
                    row()
                        .w_full()
                        .justify_between()
                        .center_y()
                        .child(
                            text("macOS 27 Chrome & Containers (Light #F8F7F4 | Dark · 1.5x DPI)")
                                .font(MacTypography::style(MacTextRole::Title2, false))
                                .color(light.palette().label_primary),
                        )
                        .child(
                            text("M3: 4 Chrome Tiers · Utility Panel · Sidebars · Forms · Table · Outline · ScrollArea")
                                .font(MacTypography::style(MacTextRole::Headline, false))
                                .color(dark.palette().label_secondary),
                        ),
                )
                .child(
                    row()
                        .w_full()
                        .gap(12.0)
                        .items_start()
                        .child(win_default)
                        .child(win_compact)
                        .child(win_unified_dark)
                        .child(win_expanded_dark)
                        .child(utility_panel),
                )
                .child(
                    row()
                        .w_full()
                        .grow(1.0)
                        .gap(18.0)
                        .items_start()
                        .child(
                            row()
                                .w(744.0)
                                .gap(12.0)
                                .items_start()
                                .child(floating_sidebar)
                                .child(col().grow(1.0).gap(12.0).child(grouped_form).child(group_box)),
                        )
                        .child(
                            col()
                                .grow(1.0)
                                .gap(12.0)
                                .child(row().w_full().gap(12.0).items_start().child(col().w(380.0).child(table)).child(col().grow(1.0).child(outline)))
                                .child(
                                    row()
                                        .w_full()
                                        .gap(12.0)
                                        .items_start()
                                        .child(col().w(225.0).child(list_view))
                                        .child(
                                            col()
                                                .gap(4.0)
                                                .child(text("ScrollEdgeStyle::Soft").font(MacTypography::style(MacTextRole::Caption1, false)).color(dark.palette().label_secondary))
                                                .child(build_demo_scroll_area("sc-soft", ScrollEdgeStyle::Soft, scroll_soft, &dark)),
                                        )
                                        .child(
                                            col()
                                                .gap(4.0)
                                                .child(text("ScrollEdgeStyle::Hard").font(MacTypography::style(MacTextRole::Caption1, false)).color(dark.palette().label_secondary))
                                                .child(build_demo_scroll_area("sc-hard", ScrollEdgeStyle::Hard, scroll_hard, &dark)),
                                        ),
                                ),
                        ),
                ),
        )
}

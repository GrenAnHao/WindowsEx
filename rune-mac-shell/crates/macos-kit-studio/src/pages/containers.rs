//! Chrome & Containers Page: Live interactive showcase for macOS 27 Window Chrome with semantic
//! Liquid Glass toolbar islands, Traffic Lights, flat 5-tab Inspector Utility Panel, Full-Height
//! Sidebar, focus-exclusive `MacTable` / `MacList` / `MacOutlineView`, `MacSplitView`,
//! `MacGroupedForm` & `MacGroupBox`, and `MacScrollArea` + draggable `MacScrollbar`.

use macos_kit::chrome::window::{mac_toolbar_group_button, mac_toolbar_island_button};
use macos_kit::chrome::{
    MacSidebar, MacSidebarItem, MacSidebarSection, MacToolbarGroup, MacTrafficLights,
    MacUtilityPanel, MacUtilityPanelTab, MacUtilityPanelTabBar, MacWindowChrome,
    SidebarPresentationMode, SidebarRowDensity, TrafficLightSize, WindowChromeConfig,
};
use macos_kit::containers::list_table::{ListRowDensity, OutlineKeyAction};
use macos_kit::containers::{
    FormLeadingAccessory, FormTrailingAccessory, MacFormBadge, MacFormBadgeSize, MacFormRow,
    MacGroupBox, MacGroupedForm, MacList, MacListItem, MacOutlineNode, MacOutlineView,
    MacScrollArea, MacSplitView, MacTable, MacTableCell, MacTableColumn, MacTableRow,
    SortDirection, mac_table_thumbnail_icon,
};
use macos_kit::controls::{
    BadgeStyle, ButtonRole, MacBadge, MacButton, MacSegmentedControl, MacSwitch,
};
use macos_kit::icons::MacIcon;
use macos_kit::tokens::colors::MacAccent;
use macos_kit::tokens::glass::ScrollEdgeStyle;
use macos_kit::tokens::typography::{MacTextRole, MacTextStyleExt, MacTypography};
use macos_kit::{ControlSize, MacLanguage};
use rune::{Align, El, Key, KeyEvent, Tx, col, el, row, text};

use crate::stage::{inner_bento_panel, page_header, stage_card};
use crate::state::{StudioPageId, StudioState};

/// Renders the Chrome & Containers workbench page.
#[allow(clippy::too_many_lines)]
pub fn build(state: &StudioState) -> El {
    let theme = &state.theme;
    let palette = theme.palette();

    let header = page_header(StudioPageId::Containers, theme, state.backdrop, None);

    // 1. Window Chrome & WWDC25 Semantic Toolbar Islands (28×28 circular islands + coupled `< | >`)
    let chrome_labels: [&str; 4] = match theme.language {
        MacLanguage::En => ["Standard", "Compact", "Unified", "Expanded"],
        MacLanguage::Zh => ["标准顶栏", "紧凑统一", "统一工具栏", "双层展开"],
    };
    let chrome_tabs = MacSegmentedControl::new(&chrome_labels, Some(state.container_chrome_tab))
        .key("cont-chrome-tabs")
        .on_select(|s: &mut StudioState, idx| s.container_chrome_tab = idx)
        .build(theme);

    let active_cfg = match state.container_chrome_tab {
        0 => WindowChromeConfig::Default { show_title: true },
        1 => WindowChromeConfig::UnifiedCompactToolbar,
        2 => WindowChromeConfig::UnifiedToolbar,
        _ => WindowChromeConfig::ExpandedToolbar,
    };

    let active_mode_title = match state.container_chrome_tab {
        0 => theme.tr("Standard Titlebar", "标准标题栏"),
        1 => theme.tr("Compact Unified Toolbar", "紧凑统一工具栏"),
        2 => theme.tr("Unified Liquid Glass Toolbar", "统一液态玻璃工具栏"),
        _ => theme.tr("Expanded Dual-Row Toolbar", "双层展开工具栏"),
    };

    let mini_sidebar = MacSidebar::new()
        .key("cont-chrome-mini-sidebar")
        .width(156.0)
        .top_inset(44.0)
        .density(SidebarRowDensity::Small)
        .window_active(state.window_active)
        .item(
            MacSidebarItem::new("mini-all", theme.tr("Recents", "最近使用"))
                .icon(&MacIcon::SPARKLES)
                .selected(true)
                .window_active(state.window_active),
        )
        .item(
            MacSidebarItem::new("mini-glass", theme.tr("Documents", "文稿"))
                .icon(&MacIcon::FOLDER)
                .window_active(state.window_active),
        )
        .build(theme);

    // Independent Sidebar Toggle circular island (`28×28 DIP`)
    let sidebar_island = mac_toolbar_island_button(
        "cont-tb-sidebar",
        &MacIcon::SIDEBAR_LEFT,
        theme.tr("Toggle Sidebar", "切换边栏"),
        false,
        state.window_active,
        |_: &mut StudioState, _| {},
        theme,
    );

    // Tightly coupled Back / Forward navigation pair inside a single `28 DIP` glass capsule
    // (borderless inner buttons + subtle hover highlight — zero glass-in-glass Matryoshka).
    let nav_pair_group = MacToolbarGroup::new()
        .key("cont-tb-leading")
        .island_height()
        .window_active(state.window_active)
        .item(mac_toolbar_group_button(
            "cont-tb-back",
            &MacIcon::CHEVRON_LEFT,
            theme.tr("Back", "返回"),
            false,
            |_: &mut StudioState, _| {},
            theme,
        ))
        .separator()
        .item(mac_toolbar_group_button(
            "cont-tb-fwd",
            &MacIcon::CHEVRON_RIGHT,
            theme.tr("Forward", "前进"),
            false,
            |_: &mut StudioState, _| {},
            theme,
        ))
        .build(theme);

    // Independent trailing actions split into individual `28×28 DIP` circular glass islands
    // separated by `8 DIP` transparent gaps (never wrapped into one elongated glass pill).
    let search_island = mac_toolbar_island_button(
        "cont-tb-search",
        &MacIcon::SEARCH,
        theme.tr("Search", "搜索"),
        false,
        state.window_active,
        |_: &mut StudioState, _| {},
        theme,
    );
    let share_island = mac_toolbar_island_button(
        "cont-tb-share",
        &MacIcon::SHARE,
        theme.tr("Share", "共享"),
        false,
        state.window_active,
        |_: &mut StudioState, _| {},
        theme,
    );
    let new_island = mac_toolbar_island_button(
        "cont-tb-new",
        &MacIcon::PLUS,
        theme.tr("New Item", "新建项目"),
        false,
        state.window_active,
        |_: &mut StudioState, _| {},
        theme,
    );
    let insp_island = mac_toolbar_island_button(
        "cont-tb-insp",
        &MacIcon::SLIDERS_HORIZONTAL,
        theme.tr("Inspector", "检查器"),
        true,
        state.window_active,
        |_: &mut StudioState, _| {},
        theme,
    );

    let mut chrome_builder = MacWindowChrome::new(active_cfg)
        .key(format!("cont-chrome-{}", state.container_chrome_tab))
        .title("Tahoe Preview")
        .subtitle(theme.tr("Workspace", "工作空间"))
        .window_active(state.window_active)
        .toolbar_leading(sidebar_island)
        .toolbar_leading(nav_pair_group)
        .toolbar_trailing(search_island)
        .toolbar_trailing(share_island)
        .toolbar_trailing(new_island)
        .toolbar_trailing(insp_island)
        .size(720.0, 224.0)
        .shadow_headroom(Some(14.0))
        .content(
            col()
                .w_full()
                .h_full()
                .padding(16.0)
                .gap(6.0)
                .child(
                    text(active_mode_title)
                        .font(MacTypography::style(MacTextRole::Headline, false))
                        .color(palette.label_primary),
                )
                .child(
                    text(theme.tr(
                        "Independent toolbar actions float as circular glass islands while paired navigation controls share a single capsule.",
                        "独立工具栏操作以独立圆形玻璃岛呈现，关联导航按钮共享单枚胶囊组。",
                    ))
                    .font(MacTypography::style(MacTextRole::Footnote, false))
                    .color(palette.label_secondary)
                    .wrap(),
                ),
        );

    if matches!(
        active_cfg,
        WindowChromeConfig::UnifiedCompactToolbar | WindowChromeConfig::UnifiedToolbar
    ) {
        chrome_builder = chrome_builder.sidebar(mini_sidebar);
    }

    let lights_compare = row()
        .gaps(18.0, 8.0)
        .flex_wrap()
        .items_center()
        .child(
            row()
                .gap(8.0)
                .items_center()
                .child(
                    text(theme.tr("Standard Window", "标准窗口"))
                        .font(MacTypography::style(MacTextRole::Caption1, false))
                        .color(palette.label_secondary),
                )
                .child(
                    MacTrafficLights::new()
                        .key("cont-lights-std")
                        .size(TrafficLightSize::Standard)
                        .window_active(state.window_active)
                        .build(theme),
                ),
        )
        .child(
            row()
                .gap(8.0)
                .items_center()
                .child(
                    text(theme.tr("Utility Panel", "工具面板"))
                        .font(MacTypography::style(MacTextRole::Caption1, false))
                        .color(palette.label_secondary),
                )
                .child(
                    MacTrafficLights::new()
                        .key("cont-lights-util")
                        .size(TrafficLightSize::Utility)
                        .window_active(state.window_active)
                        .build(theme),
                ),
        );

    let chrome_card = stage_card(
        theme.tr(
            "Window Chrome, Traffic Lights & Semantic Toolbar Islands",
            "窗口顶栏、红绿灯与语义化工具栏玻璃岛",
        ),
        None,
        theme,
        col()
            .w_full()
            .gap(12.0)
            .child(chrome_tabs)
            .child(chrome_builder.build(theme))
            .child(lights_compare),
    );

    // 2. Flat 5-Tab Inspector Utility Panel + Sidebar Sandbox
    let util_tab_labels: [&str; 5] = match theme.language {
        MacLanguage::En => ["Inspector", "Layers", "Appearance", "Links", "History"],
        MacLanguage::Zh => ["检查器", "图层", "外观", "链接", "历史记录"],
    };
    let util_tabs = MacUtilityPanelTabBar::new()
        .key("cont-util-tabbar")
        .tabs([
            MacUtilityPanelTab::new("inspect", &MacIcon::SLIDERS_HORIZONTAL, util_tab_labels[0])
                .selected(state.container_util_tab == 0)
                .on_press(|s: &mut StudioState| s.container_util_tab = 0),
            MacUtilityPanelTab::new("layers", &MacIcon::SIDEBAR_LEFT, util_tab_labels[1])
                .selected(state.container_util_tab == 1)
                .on_press(|s: &mut StudioState| s.container_util_tab = 1),
            MacUtilityPanelTab::new("style", &MacIcon::SPARKLES, util_tab_labels[2])
                .selected(state.container_util_tab == 2)
                .on_press(|s: &mut StudioState| s.container_util_tab = 2),
            MacUtilityPanelTab::new("links", &MacIcon::SHARE, util_tab_labels[3])
                .selected(state.container_util_tab == 3)
                .on_press(|s: &mut StudioState| s.container_util_tab = 3),
            MacUtilityPanelTab::new("history", &MacIcon::REFRESH, util_tab_labels[4])
                .selected(state.container_util_tab == 4)
                .on_press(|s: &mut StudioState| s.container_util_tab = 4),
        ]);

    let active_util_name = util_tab_labels
        .get(state.container_util_tab)
        .copied()
        .unwrap_or(util_tab_labels[0]);
    let util_panel = MacUtilityPanel::new(theme.tr("Inspector", "检查器"))
        .key("cont-util-panel")
        .title_icon(&MacIcon::SLIDERS_HORIZONTAL)
        .window_active(state.window_active)
        .tab_bar(util_tabs, theme)
        .size(286.0, 210.0)
        .shadow_headroom(Some(14.0))
        .content(
            col()
                .padding(14.0)
                .gap(6.0)
                .child(
                    text(active_util_name)
                        .font(MacTypography::style(MacTextRole::Headline, false))
                        .color(palette.label_primary),
                )
                .child(
                    text(theme.tr(
                        "Switch inspector tabs across the flat top bar; only the active tab shows a subtle rounded highlight chip.",
                        "在平铺顶栏中切换 5 枚检查器标签，仅当前激活项呈现柔和圆角高亮底块。",
                    ))
                    .font(MacTypography::style(MacTextRole::Footnote, false))
                    .color(palette.label_secondary)
                    .wrap(),
                ),
        )
        .build(theme);

    let sb_mode_labels: [&str; 2] = match theme.language {
        MacLanguage::En => ["Full Height", "Floating Glass"],
        MacLanguage::Zh => ["通顶贴边", "悬浮玻璃"],
    };
    let sb_density_labels: [&str; 3] = match theme.language {
        MacLanguage::En => ["Compact", "Standard", "Large"],
        MacLanguage::Zh => ["紧凑", "标准", "宽松"],
    };
    let sb_edge_labels: [&str; 2] = match theme.language {
        MacLanguage::En => ["Soft Feather", "Hard Edge"],
        MacLanguage::Zh => ["柔和羽化", "清晰边缘"],
    };

    let sidebar_controls = col()
        .gap(8.0)
        .child(
            MacSegmentedControl::new(
                &sb_mode_labels,
                Some(usize::from(
                    state.container_sidebar_mode == SidebarPresentationMode::FloatingGlass,
                )),
            )
            .key("cont-sb-mode-seg")
            .size(ControlSize::Small)
            .on_select(|s: &mut StudioState, idx| {
                s.container_sidebar_mode = if idx == 0 {
                    SidebarPresentationMode::EdgeToEdge
                } else {
                    SidebarPresentationMode::FloatingGlass
                };
            })
            .build(theme),
        )
        .child(
            MacSegmentedControl::new(
                &sb_density_labels,
                Some(match state.container_sidebar_density {
                    SidebarRowDensity::Small => 0,
                    SidebarRowDensity::Medium => 1,
                    SidebarRowDensity::Large => 2,
                }),
            )
            .key("cont-sb-density-seg")
            .size(ControlSize::Small)
            .on_select(|s: &mut StudioState, idx| {
                s.container_sidebar_density = match idx {
                    0 => SidebarRowDensity::Small,
                    1 => SidebarRowDensity::Medium,
                    _ => SidebarRowDensity::Large,
                };
            })
            .build(theme),
        )
        .child(
            MacSegmentedControl::new(
                &sb_edge_labels,
                Some(usize::from(
                    state.container_sidebar_edge == ScrollEdgeStyle::Hard,
                )),
            )
            .key("cont-sb-edge-seg")
            .size(ControlSize::Small)
            .on_select(|s: &mut StudioState, idx| {
                s.container_sidebar_edge = if idx == 0 {
                    ScrollEdgeStyle::Soft
                } else {
                    ScrollEdgeStyle::Hard
                };
            })
            .build(theme),
        );

    let mut sb_section = MacSidebarSection::new(theme.tr("Workspace", "工作空间"))
        .key("cont-sb-sec")
        .collapsed(state.container_sidebar_collapsed)
        .density(state.container_sidebar_density)
        .window_active(state.window_active)
        .count(4)
        .on_toggle(|s: &mut StudioState, _| {
            s.container_sidebar_collapsed = !s.container_sidebar_collapsed;
        })
        .item(
            MacSidebarItem::new("sb-item-0", theme.tr("Documents", "文稿"))
                .icon(&MacIcon::FOLDER)
                .depth(0)
                .expanded(state.container_sidebar_folder_open)
                .selected(state.container_sidebar_selected == 0)
                .on_toggle_expand(|s: &mut StudioState, _| {
                    s.container_sidebar_folder_open = !s.container_sidebar_folder_open;
                })
                .on_select(|s: &mut StudioState| s.container_sidebar_selected = 0),
        );

    if state.container_sidebar_folder_open {
        sb_section = sb_section
            .item(
                MacSidebarItem::new("sb-item-1", "Liquid Glass.fig")
                    .icon(&MacIcon::DOC)
                    .depth(1)
                    .badge("27")
                    .selected(state.container_sidebar_selected == 1)
                    .on_select(|s: &mut StudioState| s.container_sidebar_selected = 1),
            )
            .item(
                MacSidebarItem::new("sb-item-2", theme.tr("Motion Curves", "动效曲线"))
                    .icon(&MacIcon::SPARKLES)
                    .depth(1)
                    .count(12)
                    .selected(state.container_sidebar_selected == 2)
                    .on_select(|s: &mut StudioState| s.container_sidebar_selected = 2),
            );
    }

    let sidebar_preview = el()
        .size(240.0, 224.0)
        .radius(14.0)
        .continuous_corners()
        .clip_rounded(14.0)
        .padding(if state.container_sidebar_mode == SidebarPresentationMode::FloatingGlass {
            8.0
        } else {
            0.0
        })
        .fill(theme.window_bg())
        .border(theme.hairline_dip(), palette.table_column_separator)
        .child(
            MacSidebar::new()
                .key("cont-sb-live")
                .width(if state.container_sidebar_mode == SidebarPresentationMode::FloatingGlass {
                    224.0
                } else {
                    240.0
                })
                .top_inset(10.0)
                .mode(state.container_sidebar_mode)
                .density(state.container_sidebar_density)
                .scroll_edge(state.container_sidebar_edge)
                .window_active(state.window_active)
                .section(sb_section)
                .item(
                    MacSidebarItem::new("sb-item-3", theme.tr("Settings", "设置"))
                        .icon(&MacIcon::GEAR)
                        .selected(state.container_sidebar_selected == 3)
                        .on_select(|s: &mut StudioState| s.container_sidebar_selected = 3),
                )
                .build(theme),
        );

    let panel_and_sidebar = stage_card(
        theme.tr("Inspector Utility Panel & Sidebar", "检查器工具面板与侧边栏"),
        None,
        theme,
        row()
            .w_full()
            .gaps(18.0, 14.0)
            .flex_wrap()
            .items_start()
            .child(inner_bento_panel(
                theme.tr("Utility Panel (5-Tab)", "工具面板（5 标签）"),
                true,
                theme,
                util_panel,
            ))
            .child(inner_bento_panel(
                theme.tr("Sidebar Sandbox", "侧边栏交互沙盒"),
                true,
                theme,
                col().gap(10.0).child(sidebar_controls).child(sidebar_preview),
            )),
    );

    // 3. MacTable, MacList & MacOutlineView (Responder Focus Exclusivity, Inset Squircle Pills,
    //    24 DIP Table Header + 1px×14 DIP Column Dividers, Zebra Rows & Rotating Outline Chevrons)
    let mut table_data = vec![
        (0usize, "Toolbar Island", "Frost 4 pt", 14u32),
        (1usize, "Floating Sidebar", "Frost 4 pt · Soft Blur", 16u32),
        (2usize, "Context Menu", "Frost 8 pt · Crisp Rim", 13u32),
        (3usize, "Utility Popover", "Frost 8 pt · Crisp Rim", 20u32),
        (4usize, "Notification Banner", "Frost 24 pt · Deep Blur", 20u32),
    ];
    let asc = state.container_table_sort_dir == SortDirection::Ascending;
    table_data.sort_by(|a, b| {
        let ord = match state.container_table_sort_col.as_str() {
            "tier" => a.2.cmp(b.2),
            "radius" => a.3.cmp(&b.3),
            _ => a.1.cmp(b.1),
        };
        if asc { ord } else { ord.reverse() }
    });
    let sorted_table_ids: Vec<usize> = table_data.iter().map(|(orig_idx, _, _, _)| *orig_idx).collect();

    let table_rows = table_data.into_iter().map(|(orig_idx, name, optics, radius)| {
        MacTableRow::new(
            format!("tbl-row-{orig_idx}"),
            vec![
                MacTableCell::text(name),
                MacTableCell::text(optics),
                MacTableCell::tabular(format!("{radius} pt")),
            ],
        )
        .thumbnail(mac_table_thumbnail_icon(
            &MacIcon::SPARKLES,
            theme.accent_color(),
            theme,
        ))
        .selected(state.container_table_selected == orig_idx)
        .on_press_tx(move |s: &mut StudioState, tx: &mut Tx| {
            s.set_widget_focus(Some("cont-table"));
            tx.focus("cont-table", false);
            s.container_table_selected = orig_idx;
        })
    });

    let table_el = MacTable::new()
        .key("cont-table")
        .focus_manager(&state.focus)
        .row_density(ListRowDensity::Standard)
        .column(
            MacTableColumn::new("name", theme.tr("Material Preset", "材质预设"))
                .flex(1.6)
                .sortable(true),
        )
        .column(
            MacTableColumn::new("tier", theme.tr("Optics", "光学参数"))
                .width(196.0)
                .sortable(true),
        )
        .column(
            MacTableColumn::new("radius", theme.tr("Radius", "圆角"))
                .width(88.0)
                .align(Align::End)
                .sortable(true),
        )
        .sort(
            state.container_table_sort_col.clone(),
            state.container_table_sort_dir,
        )
        .on_sort(|s: &mut StudioState, col_id, dir, tx| {
            s.set_widget_focus(Some("cont-table"));
            tx.focus("cont-table", false);
            s.container_table_sort_col = col_id.to_owned();
            s.container_table_sort_dir = dir;
        })
        .on_key(move |s: &mut StudioState, ev: &KeyEvent, tx: &mut Tx| {
            let pos = sorted_table_ids
                .iter()
                .position(|&id| id == s.container_table_selected)
                .unwrap_or(0);
            match ev.key {
                Key::Down => {
                    if let Some(&next_id) = sorted_table_ids.get((pos + 1).min(sorted_table_ids.len().saturating_sub(1))) {
                        s.container_table_selected = next_id;
                    }
                    s.set_widget_focus(Some("cont-table"));
                    tx.focus("cont-table", false);
                    true
                }
                Key::Up => {
                    if let Some(&prev_id) = sorted_table_ids.get(pos.saturating_sub(1)) {
                        s.container_table_selected = prev_id;
                    }
                    s.set_widget_focus(Some("cont-table"));
                    tx.focus("cont-table", false);
                    true
                }
                _ => false,
            }
        })
        .alternating_rows(true)
        .column_separators(true)
        .window_active(state.window_active)
        .rows(table_rows)
        .min_visible_rows(6)
        .build(theme);

    let list_el = MacList::new()
        .key("cont-list")
        .focus_manager(&state.focus)
        .row_density(ListRowDensity::Compact)
        .title(theme.tr("Quick List", "紧凑列表"))
        .window_active(state.window_active)
        .on_key(|s: &mut StudioState, ev: &KeyEvent, tx: &mut Tx| match ev.key {
            Key::Down => {
                s.container_list_selected = (s.container_list_selected + 1).min(3);
                s.set_widget_focus(Some("cont-list"));
                tx.focus("cont-list", false);
                true
            }
            Key::Up => {
                s.container_list_selected = s.container_list_selected.saturating_sub(1);
                s.set_widget_focus(Some("cont-list"));
                tx.focus("cont-list", false);
                true
            }
            _ => false,
        })
        .item(
            MacListItem::new("lst-1", theme.tr("Color Palette", "色彩体系"))
                .icon(&MacIcon::DOC)
                .detail(theme.tr("63 Tokens", "63 项"))
                .selected(state.container_list_selected == 0)
                .on_press_tx(|s: &mut StudioState, tx: &mut Tx| {
                    s.set_widget_focus(Some("cont-list"));
                    tx.focus("cont-list", false);
                    s.container_list_selected = 0;
                }),
        )
        .item(
            MacListItem::new("lst-2", theme.tr("Glass Materials", "玻璃材质"))
                .icon(&MacIcon::SPARKLES)
                .detail(theme.tr("8 Tiers", "8 档"))
                .selected(state.container_list_selected == 1)
                .on_press_tx(|s: &mut StudioState, tx: &mut Tx| {
                    s.set_widget_focus(Some("cont-list"));
                    tx.focus("cont-list", false);
                    s.container_list_selected = 1;
                }),
        )
        .item(
            MacListItem::new("lst-3", theme.tr("Motion Springs", "弹簧动效"))
                .icon(&MacIcon::PLAY)
                .detail(theme.tr("7 Presets", "7 组"))
                .selected(state.container_list_selected == 2)
                .on_press_tx(|s: &mut StudioState, tx: &mut Tx| {
                    s.set_widget_focus(Some("cont-list"));
                    tx.focus("cont-list", false);
                    s.container_list_selected = 2;
                }),
        )
        .item(
            MacListItem::new("lst-4", theme.tr("Typography", "字阶排版"))
                .icon(&MacIcon::TEXT_CURSOR_FIELD)
                .detail(theme.tr("22 Styles", "22 级"))
                .selected(state.container_list_selected == 3)
                .on_press_tx(|s: &mut StudioState, tx: &mut Tx| {
                    s.set_widget_focus(Some("cont-list"));
                    tx.focus("cont-list", false);
                    s.container_list_selected = 3;
                }),
        )
        .build(theme);

    let outline_el = MacOutlineView::new()
        .key("cont-outline")
        .focus_manager(&state.focus)
        .row_density(ListRowDensity::Standard)
        .column(MacTableColumn::new("node", theme.tr("Hierarchy", "层级结构")).flex(1.6))
        .column(MacTableColumn::new("kind", theme.tr("Kind", "类型")).width(112.0))
        .column(
            MacTableColumn::new("count", theme.tr("Items", "项目数"))
                .width(76.0)
                .align(Align::End),
        )
        .alternating_rows(true)
        .column_separators(true)
        .window_active(state.window_active)
        .on_navigate(|s: &mut StudioState, action: OutlineKeyAction, tx: &mut Tx| {
            s.set_widget_focus(Some("cont-outline"));
            tx.focus("cont-outline", false);
            match action {
                OutlineKeyAction::Select(id) => {
                    s.container_outline_selected = id;
                }
                OutlineKeyAction::SetExpanded { id, expanded } => match id.as_str() {
                    "crates" => s.container_outline_crates_open = expanded,
                    "macos-kit" => s.container_outline_src_open = expanded,
                    _ => {}
                },
            }
        })
        .root(
            MacOutlineNode::new("crates", theme.tr("Workspace", "工作区"))
                .icon(&MacIcon::FOLDER)
                .cells(vec![
                    MacTableCell::text(theme.tr("Folder", "文件夹")),
                    MacTableCell::tabular("2"),
                ])
                .expanded(state.container_outline_crates_open)
                .selected(state.container_outline_selected == "crates")
                .on_toggle_tx(|s: &mut StudioState, tx: &mut Tx| {
                    s.set_widget_focus(Some("cont-outline"));
                    tx.focus("cont-outline", false);
                    s.container_outline_crates_open = !s.container_outline_crates_open;
                })
                .on_select_tx(|s: &mut StudioState, tx: &mut Tx| {
                    s.set_widget_focus(Some("cont-outline"));
                    tx.focus("cont-outline", false);
                    s.container_outline_selected = "crates".to_owned();
                })
                .child(
                    MacOutlineNode::new("macos-kit", theme.tr("Design System", "设计系统"))
                        .icon(&MacIcon::FOLDER)
                        .cells(vec![
                            MacTableCell::text(theme.tr("Library", "组件库")),
                            MacTableCell::tabular("6"),
                        ])
                        .expanded(state.container_outline_src_open)
                        .selected(state.container_outline_selected == "macos-kit")
                        .on_toggle_tx(|s: &mut StudioState, tx: &mut Tx| {
                            s.set_widget_focus(Some("cont-outline"));
                            tx.focus("cont-outline", false);
                            s.container_outline_src_open = !s.container_outline_src_open;
                        })
                        .on_select_tx(|s: &mut StudioState, tx: &mut Tx| {
                            s.set_widget_focus(Some("cont-outline"));
                            tx.focus("cont-outline", false);
                            s.container_outline_selected = "macos-kit".to_owned();
                        })
                        .child(
                            MacOutlineNode::new("controls", theme.tr("Controls", "基础控件"))
                                .icon(&MacIcon::SLIDERS_HORIZONTAL)
                                .cells(vec![
                                    MacTableCell::text(theme.tr("Module", "模块")),
                                    MacTableCell::tabular("11"),
                                ])
                                .selected(state.container_outline_selected == "controls")
                                .on_select_tx(|s: &mut StudioState, tx: &mut Tx| {
                                    s.set_widget_focus(Some("cont-outline"));
                                    tx.focus("cont-outline", false);
                                    s.container_outline_selected = "controls".to_owned();
                                }),
                        )
                        .child(
                            MacOutlineNode::new("overlays", theme.tr("Overlays", "浮层视图"))
                                .icon(&MacIcon::BELL)
                                .cells(vec![
                                    MacTableCell::text(theme.tr("Module", "模块")),
                                    MacTableCell::tabular("6"),
                                ])
                                .selected(state.container_outline_selected == "overlays")
                                .on_select_tx(|s: &mut StudioState, tx: &mut Tx| {
                                    s.set_widget_focus(Some("cont-outline"));
                                    tx.focus("cont-outline", false);
                                    s.container_outline_selected = "overlays".to_owned();
                                }),
                        ),
                )
                .child(
                    MacOutlineNode::new("studio", theme.tr("Workbench App", "工作台应用"))
                        .icon(&MacIcon::PLAY)
                        .cells(vec![
                            MacTableCell::text(theme.tr("Application", "应用")),
                            MacTableCell::tabular("10"),
                        ])
                        .selected(state.container_outline_selected == "studio")
                        .on_select_tx(|s: &mut StudioState, tx: &mut Tx| {
                            s.set_widget_focus(Some("cont-outline"));
                            tx.focus("cont-outline", false);
                            s.container_outline_selected = "studio".to_owned();
                        }),
                ),
        )
        .min_visible_rows(6)
        .build(theme);

    let data_views_card = stage_card(
        theme.tr("Tables, Lists & Outline Views", "表格、列表与大纲树形视图"),
        Some(theme.tr(
            "Click any list to transfer active focus; unfocused selections downgrade to neutral gray. Click chevrons, double-click branch rows, or navigate with arrow keys.",
            "点击任一列表转移激活焦点，失焦列表立即退化为中性灰选中态；点击左箭头、双击整行或使用方向键均可展开导航。",
        )),
        theme,
        col()
            .w_full()
            .gap(14.0)
            .child(
                row()
                    .w_full()
                    .gaps(16.0, 12.0)
                    .flex_wrap()
                    .items_start()
                    .child(el().grow(1.0).min_w(500.0).child(table_el))
                    .child(el().w(280.0).child(list_el)),
            )
            .child(outline_el),
    );

    // 4. Split View
    let split_toggle_btn = MacButton::new(if state.container_split_state.is_collapsed() {
        theme.tr("Show Sidebar", "展开分栏侧边栏")
    } else {
        theme.tr("Hide Sidebar", "折叠侧边栏")
    })
    .key("cont-split-toggle")
    .size(ControlSize::Small)
    .icon(&MacIcon::SIDEBAR_LEFT)
    .on_press(|s: &mut StudioState| {
        s.container_split_state.toggle(s.theme.reduce_motion);
    })
    .build(theme);

    let split_demo = el()
        .w_full()
        .h(184.0)
        .radius(14.0)
        .continuous_corners()
        .border(theme.hairline_dip(), palette.table_column_separator)
        .child(
            MacSplitView::new()
                .key("cont-split-view")
                .collapse_state(&state.container_split_state)
                .window_active(state.window_active)
                .corner_radius(14.0)
                .on_resize_state(|s: &mut StudioState, proposed_w, _, _| {
                    s.container_split_state
                        .drag_to(proposed_w, s.theme.reduce_motion);
                })
                .sidebar(
                    col()
                        .w_full()
                        .h_full()
                        .padding(12.0)
                        .gap(6.0)
                        .child(
                            text(theme.tr("Translucent Sidebar", "毛玻璃侧栏"))
                                .font(MacTypography::style(MacTextRole::Subheadline, true))
                                .color(palette.label_secondary),
                        )
                        .child(
                            text(if state.container_split_state.is_collapsed() {
                                theme.tr("Collapsed", "已折叠").to_owned()
                            } else {
                                format!("{:.0} pt", state.container_split_state.current_width())
                            })
                            .font(MacTypography::style(MacTextRole::Caption1, false).tabular_nums())
                            .color(palette.label_primary),
                        ),
                )
                .content(
                    col()
                        .w_full()
                        .h_full()
                        .padding(16.0)
                        .gap(6.0)
                        .child(
                            text(theme.tr("Primary Content Pane", "主内容区域"))
                                .font(MacTypography::style(MacTextRole::Headline, false))
                                .color(palette.label_primary),
                        )
                        .child(
                            text(theme.tr(
                                "Drag the vertical divider left past the snap threshold to collapse, or use the button above to restore smoothly.",
                                "向左拖拽分割线超过吸附阈值即可折叠，或点击上方按钮以弹簧动效展开。",
                            ))
                            .font(MacTypography::style(MacTextRole::Footnote, false))
                            .color(palette.label_secondary)
                            .wrap(),
                        ),
                )
                .build(theme),
        );

    let split_view_card = stage_card(
        theme.tr("Split View", "分栏视图"),
        None,
        theme,
        col()
            .w_full()
            .gap(10.0)
            .child(
                row()
                    .gaps(10.0, 6.0)
                    .center_y()
                    .child(split_toggle_btn)
                    .child(
                        MacBadge::new(format!(
                            "{}: {:.0} pt",
                            theme.tr("Width", "宽度"),
                            state.container_split_state.current_width()
                        ))
                        .badge_style(BadgeStyle::Subtle)
                        .build(theme),
                    ),
            )
            .child(split_demo),
    );

    // 5. Grouped Form & Group Box
    let grouped_form = MacGroupedForm::new()
        .key("cont-grouped-form")
        .header(theme.tr("System Settings", "系统设置"))
        .footer(theme.tr(
            "Grouped form rows combine icon badges, status summaries, switches, and navigation disclosures.",
            "分组表单整合图标徽章、状态摘要、开关与层级跳转指示。",
        ))
        .row(
            MacFormRow::new("Wi-Fi")
                .key("cont-form-wifi")
                .subtitle(if state.container_form_wifi {
                    theme.tr("Tahoe-5G (Connected)", "Tahoe-5G（已连接）")
                } else {
                    theme.tr("Off", "已关闭")
                })
                .badge(MacFormBadge::new(
                    &MacIcon::WIFI,
                    MacAccent::Blue.color(theme.dark, theme.high_contrast),
                ))
                .trailing(
                    MacSwitch::new(state.container_form_wifi)
                        .key("cont-form-wifi-sw")
                        .label("Wi-Fi")
                        .hide_label()
                        .on_toggle(|s: &mut StudioState| {
                            s.container_form_wifi = !s.container_form_wifi;
                        })
                        .build(theme),
                ),
        )
        .row(
            MacFormRow::new(theme.tr("Notifications", "通知"))
                .key("cont-form-notif")
                .detail(if state.container_form_notifications {
                    theme.tr("Banners & Stacks", "横幅与叠放")
                } else {
                    theme.tr("Muted", "已静音")
                })
                .badge(
                    MacFormBadge::new(
                        &MacIcon::BELL,
                        MacAccent::Red.color(theme.dark, theme.high_contrast),
                    )
                    .size(MacFormBadgeSize::Small),
                )
                .chevron(true)
                .on_press(|s: &mut StudioState| {
                    s.container_form_notifications = !s.container_form_notifications;
                }),
        )
        .row(
            MacFormRow::new(theme.tr("Privacy & Security", "隐私与安全性"))
                .key("cont-form-privacy")
                .leading_accessory(FormLeadingAccessory::DisclosureWithSmallIcon {
                    expanded: true,
                    badge: MacFormBadge::new(
                        &MacIcon::LOCK,
                        MacAccent::Green.color(theme.dark, theme.high_contrast),
                    ),
                })
                .trailing_accessory(FormTrailingAccessory::DetailWithInfo(
                    theme.tr("Protected", "已保护").to_owned(),
                )),
        )
        .build(theme);

    let group_box = MacGroupBox::new()
        .key("cont-group-box")
        .title(theme.tr("Preferences Group", "偏好设置分组"))
        .header_accessory(
            MacButton::new(theme.tr("Reset", "重置"))
                .key("cont-gb-reset")
                .size(ControlSize::Small)
                .role(ButtonRole::Default)
                .on_press(|s: &mut StudioState| {
                    s.container_form_wifi = true;
                    s.container_form_notifications = true;
                })
                .build(theme),
        )
        .child(
            text(theme.tr(
                "Use a subtle inset group box to cluster related settings and actions inside a window.",
                "使用轻盈内嵌分组容器承载一组关联的设置与操作。",
            ))
            .font(MacTypography::style(MacTextRole::Footnote, false))
            .color(palette.label_secondary)
            .wrap(),
        )
        .build(theme);

    let forms_card = stage_card(
        theme.tr("Grouped Form & Group Box", "分组表单与分组容器"),
        None,
        theme,
        row()
            .w_full()
            .gaps(16.0, 12.0)
            .flex_wrap()
            .items_start()
            .child(el().w(380.0).child(grouped_form))
            .child(el().w(280.0).child(group_box)),
    );

    // 6. Scroll Area & Draggable Scrollbar
    let scroll_edge_labels: [&str; 2] = match theme.language {
        MacLanguage::En => ["Soft Feather", "Hard Edge"],
        MacLanguage::Zh => ["柔和羽化", "清晰边缘"],
    };
    let edge_seg = MacSegmentedControl::new(
        &scroll_edge_labels,
        Some(usize::from(
            state.container_scroll_edge == ScrollEdgeStyle::Hard,
        )),
    )
    .key("cont-scroll-edge-seg")
    .size(ControlSize::Small)
    .on_select(|s: &mut StudioState, idx| {
        s.container_scroll_edge = if idx == 0 {
            ScrollEdgeStyle::Soft
        } else {
            ScrollEdgeStyle::Hard
        };
    })
    .build(theme);

    let scroll_jump_top_btn = MacButton::new(theme.tr("Top", "滚至顶部"))
        .key("cont-scroll-jump-top")
        .size(ControlSize::Small)
        .role(ButtonRole::Default)
        .on_press_tx(|s: &mut StudioState, tx: &mut Tx| {
            tx.stop_scroll("cont-scroll-viewport");
            tx.scroll_to_y("cont-scroll-viewport", 0.0);
            s.container_scroll_state.sync_offset_y_hint(0.0);
        })
        .build(theme);

    let scroll_jump_bottom_btn = MacButton::new(theme.tr("Bottom", "滚至底部"))
        .key("cont-scroll-jump-bottom")
        .size(ControlSize::Small)
        .role(ButtonRole::Default)
        .on_press_tx(|s: &mut StudioState, tx: &mut Tx| {
            let max_y = s.container_scroll_state.max_scroll_y();
            tx.stop_scroll("cont-scroll-viewport");
            if max_y > 0.0 {
                tx.scroll_to_y("cont-scroll-viewport", max_y);
            } else {
                tx.scroll_to_bottom_instant("cont-scroll-viewport");
            }
            s.container_scroll_state.sync_offset_y_hint(max_y);
        })
        .build(theme);

    // `9.0 DIP` inner padding + `1.0 DIP` concentric inner-wall clip inset yields exact `10.0 DIP`
    // visual margin from the outer frame border and exact `440.0 DIP` max scroll (`614 - 174`).
    let mut scroll_rows = col().w_full().padding(9.0).gap(4.0);
    for i in 1..=20 {
        scroll_rows = scroll_rows.child(
            row()
                .key(format!("cont-scroll-row-{i:02}"))
                .w_full()
                .h(26.0)
                .px(10.0)
                .center_y()
                .justify_between()
                .radius(6.0)
                .fill(if i % 2 == 0 {
                    palette.table_alt_row
                } else {
                    rune::Color::TRANSPARENT
                })
                .child(
                    text(format!("{} #{i:02}", theme.tr("Activity Item", "活动条目")))
                        .font(MacTypography::style(MacTextRole::Body, false))
                        .color(palette.label_primary),
                )
                .child(
                    text(format!("{} pt", i * 26))
                        .font(MacTypography::style(MacTextRole::Caption1, false).tabular_nums())
                        .color(palette.label_tertiary),
                ),
        );
    }

    let scroll_demo = el()
        .key("cont-scroll-frame")
        .w_full()
        .h(176.0)
        .radius(12.0)
        .continuous_corners()
        .fill(theme.surface_fill())
        .border(theme.hairline_dip(), palette.table_column_separator)
        .child(
            MacScrollArea::new("cont-scroll-viewport", scroll_rows)
                .state(&state.container_scroll_state)
                .edge_style(state.container_scroll_edge)
                .corner_radius(12.0)
                .reserve_gutter(true)
                .show_scrollbar(true)
                .h(176.0)
                .build(theme),
        );

    let scroll_card = stage_card(
        theme.tr("Scroll Area & Scrollbar", "滚动区域与滚动条"),
        Some(theme.tr(
            "Drag the right scrollbar thumb directly or scroll with the wheel.",
            "可直接拖动右侧滚动条滑块或使用滚轮流畅滚动。",
        )),
        theme,
        col()
            .w_full()
            .gap(10.0)
            .child(
                row()
                    .gaps(10.0, 8.0)
                    .flex_wrap()
                    .items_center()
                    .child(edge_seg)
                    .child(scroll_jump_top_btn)
                    .child(scroll_jump_bottom_btn)
                    .child(
                        MacBadge::new(format!(
                            "{:.0} / {:.0} pt",
                            state.container_scroll_state.current_offset_y(),
                            state.container_scroll_state.max_scroll_y()
                        ))
                        .key("cont-scroll-offset-badge")
                        .badge_style(BadgeStyle::Subtle)
                        .build(theme),
                    ),
            )
            .child(scroll_demo),
    );

    col()
        .key("page-containers-root")
        .w_full()
        .gap(16.0)
        .child(header)
        .child(chrome_card)
        .child(panel_and_sidebar)
        .child(data_views_card)
        .child(split_view_card)
        .child(forms_card)
        .child(scroll_card)
}

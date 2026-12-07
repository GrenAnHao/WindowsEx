//! Section 1: Window Chrome, Traffic Lights & semantic toolbar islands.

use macos_kit::chrome::window::{mac_toolbar_group_button, mac_toolbar_island_button};
use macos_kit::chrome::{
    MacSidebar, MacSidebarItem, MacToolbarGroup, MacTrafficLights, MacWindowChrome,
    TrafficLightSize, WindowChromeConfig,
};
use macos_kit::controls::MacSegmentedControl;
use macos_kit::icons::MacIcon;
use macos_kit::tokens::typography::{MacTextRole, MacTypography};
use macos_kit::MacLanguage;
use rune::{El, col, row, text};

use crate::stage::stage_card;
use crate::state::StudioState;

/// Window Chrome & WWDC25 Semantic Toolbar Islands (28×28 circular islands + coupled `< | >`).
pub(super) fn chrome_card(state: &StudioState) -> El {
    let theme = &state.theme;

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

    stage_card(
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
            .child(chrome_window(state, active_cfg))
            .child(lights_compare(state)),
    )
}

/// The live `MacWindowChrome` preview with its toolbar islands and mini sidebar.
fn chrome_window(state: &StudioState, active_cfg: WindowChromeConfig) -> El {
    let theme = &state.theme;
    let palette = theme.palette();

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
        .density(macos_kit::chrome::SidebarRowDensity::Small)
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

    chrome_builder.build(theme)
}

/// Standard vs utility Traffic Lights side by side.
fn lights_compare(state: &StudioState) -> El {
    let theme = &state.theme;
    let palette = theme.palette();

    row()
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
        )
}

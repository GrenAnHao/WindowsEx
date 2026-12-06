//! Section 2: Inspector utility panel & sidebar sandbox.

use macos_kit::chrome::{
    MacSidebar, MacSidebarItem, MacSidebarSection, MacUtilityPanel, MacUtilityPanelTab,
    MacUtilityPanelTabBar, SidebarPresentationMode, SidebarRowDensity,
};
use macos_kit::controls::MacSegmentedControl;
use macos_kit::icons::MacIcon;
use macos_kit::tokens::glass::ScrollEdgeStyle;
use macos_kit::tokens::typography::{MacTextRole, MacTypography};
use macos_kit::{ControlSize, MacLanguage};
use rune::{El, col, el, row, text};

use crate::stage::{inner_bento_panel, stage_card};
use crate::state::StudioState;

/// Flat 5-Tab Inspector Utility Panel + Sidebar Sandbox.
pub(super) fn panel_and_sidebar(state: &StudioState) -> El {
    let theme = &state.theme;

    stage_card(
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
                util_panel(state),
            ))
            .child(inner_bento_panel(
                theme.tr("Sidebar Sandbox", "侧边栏交互沙盒"),
                true,
                theme,
                sidebar_sandbox(state),
            )),
    )
}

/// The flat 5-tab inspector utility panel.
fn util_panel(state: &StudioState) -> El {
    let theme = &state.theme;
    let palette = theme.palette();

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
    MacUtilityPanel::new(theme.tr("Inspector", "检查器"))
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
        .build(theme)
}

/// Sidebar presentation controls plus the live sidebar preview, stacked vertically.
fn sidebar_sandbox(state: &StudioState) -> El {
    let theme = &state.theme;
    let palette = theme.palette();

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

    col().gap(10.0).child(sidebar_controls).child(sidebar_preview)
}

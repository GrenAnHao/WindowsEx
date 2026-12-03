//! macOS 27.0.2 Window Chrome, Traffic Lights, Utility Panels, Toolbars, and Sidebars.

pub mod sidebar;
pub mod window;

pub use sidebar::{
    MacSidebar, MacSidebarItem, MacSidebarSection, MacSidebarSectionHeader,
    SIDEBAR_COLLAPSE_THRESHOLD_RATIO, SIDEBAR_INDENT_PER_LEVEL_DIP,
    SIDEBAR_SELECTION_BLEED_X_DIP, SIDEBAR_SELECTION_RADIUS_DIP, SidebarPresentationMode,
    SidebarRowDensity, SidebarSplitCollapseState,
};
pub use window::{
    MacToolbar, MacToolbarGroup, MacToolbarPopUp, MacToolbarPullDown, MacToolbarSearch,
    MacTrafficLights, MacUtilityPanel, MacUtilityPanelTab, MacUtilityPanelTabBar, MacWindowChrome,
    TOOLBAR_ISLAND_ICON_SIZE_DIP, TOOLBAR_ISLAND_SIZE_DIP, ToolbarIslandIconOverlay,
    TrafficLightButtonKind, TrafficLightSize, TrafficLightsInteractionState,
    UTILITY_PANEL_TITLEBAR_H_DIP, UTILITY_TAB_ICON_SIZE_DIP, WindowChromeConfig,
    mac_toolbar_glass_button, mac_toolbar_island_button, mac_toolbar_island_button_overlay,
    mac_toolbar_separator,
};

//! macOS 27.0.2 Window Chrome, 3D Liquid-Gem Traffic Lights, Utility Panels, Utility Tab Bar,
//! and Liquid Glass Toolbars (`Search` / `Pop-Up` / `Pull-Down` / `_Separator`).
//!
//! Aligned with Figma Track 1 (`Windows 207:14504`, `Toolbars 207:14501`, `T1-P0-06`..`T1-P0-08`,
//! `T1-P1-03`..`T1-P1-05`, `T1-P1-07`, `T1-P2-03`, `T1-P2-04`) and `interactions.md` §5.1–§5.2:
//! - 3D liquid-gem `MacTrafficLights` with separate Light/Dark tones, multi-layer `INNER_SHADOW`,
//!   exact `pad = [0, 8, 0, 0]` (`Standard`) / `[0, 0, 0, 0]` (`Utility`), simultaneous group hover
//!   symbol reveal, `Option/Alt` green `+` swap, and inactive gray demotion.
//! - `MacToolbarGroup` exact `24.0pt` (Compact/Medium) / `36.0pt` (Unified/XL) heights + toolbar-native
//!   [`MacToolbarSearch`], [`MacToolbarPopUp`], [`MacToolbarPullDown`], and [`mac_toolbar_separator`].
//! - Left-aligned Window titles (`13pt Bold` without sidebar, `15pt Bold` with sidebar), `11pt Medium`
//!   subtitle / `— Edited` / document icon, `Default + Sidebar` `52pt` header, `Scroll Edge Effect - Hard`
//!   top-bar bottom blur, `ShadowElevation::WindowActive` (`r=54+1`) / `WindowInactive` (`r=21+1`),
//!   and zero Light white inner border.
//! - Opaque `Window Background` `MacUtilityPanel` (`ShadowElevation::UtilityPanel` `(0,5) r=20 @ 0.30`,
//!   `18pt` header, `13pt Bold` title, `24×24` tab icons, `r=9` `Liquid Glass - Small` selected pill).

mod toolbar;
mod toolbar_controls;
mod traffic_lights;
mod utility_panel;
mod window_chrome;

#[cfg(test)]
use rune::{El, col, el, row, text};
#[cfg(test)]
use crate::icons::MacIcon;
#[cfg(test)]
use crate::interaction::PointerPhase;
#[cfg(test)]
use crate::theme::MacTheme;

#[cfg(test)]
mod tests;

pub use toolbar::{MacToolbar, MacToolbarGroup};
pub use toolbar_controls::{
    MacToolbarPopUp, MacToolbarPullDown, MacToolbarSearch, TOOLBAR_ISLAND_GAP_DIP,
    TOOLBAR_ISLAND_ICON_SIZE_DIP, TOOLBAR_ISLAND_SIZE_DIP, ToolbarIslandIconOverlay,
    mac_toolbar_glass_button, mac_toolbar_group_button, mac_toolbar_island_button,
    mac_toolbar_island_button_overlay, mac_toolbar_separator,
};
pub use traffic_lights::{
    MacTrafficLights, TrafficLightButtonKind, TrafficLightSize, TrafficLightsInteractionState,
};
pub use utility_panel::{
    MacUtilityPanel, MacUtilityPanelTab, MacUtilityPanelTabBar, UTILITY_PANEL_TITLEBAR_H_DIP,
    UTILITY_TAB_CHIP_H_DIP, UTILITY_TAB_CHIP_RADIUS_DIP, UTILITY_TAB_CHIP_W_DIP,
    UTILITY_TAB_ICON_SIZE_DIP,
};
pub use window_chrome::{MacWindowChrome, WindowChromeConfig};

//! macOS 27.0.2 Sidebar (`MacSidebar`, `MacSidebarSection`, `MacSidebarSectionHeader`,
//! `MacSidebarItem`, and [`SidebarSplitCollapseState`]).
//!
//! Aligned with Figma Track 1 `Sidebars` (`207:14495`, `4362:1751`, `655:2306`, `4356:15307`,
//! `195:8503`, `T1-P0-04`, `T1-P0-09`, `T1-P1-06`, `T1-P1-07`) and `interactions.md` §5.2:
//! - Official `EdgeToEdge` mode wired to `apply_sidebar_material_state` (`r=80+120` dual blur +
//!   `LUMINOSITY` + `#808080 SATURATION` with Active `#DAE6F2/#141517` vs Inactive `#EDF4FA/#131414`)
//!   and `apply_scroll_edge_soft` (`Scroll Edge Effect - Soft`, `r=0->10` progressive blur + `SCREEN`).
//! - Extended Tahoe `FloatingGlass` preset clearly marked as an engineering extension outside the
//!   Figma `Sidebars` component set.
//! - Exact row typography (`11 / 13 / 15pt w=500`, `lh = 16 / 16 / 20`), icon containers
//!   (`24×16 / 24×16 / 28×20`), `12pt/level` outline indentation, outer `px = 14pt`, `gap = 0`,
//!   and unified `r = 8pt` `-4pt` negative-bleed Vibrant selection pills.
//! - Dual-state `Section Header` heights (`19/34`, `22/39`, `25/43`), `13pt Bold` Large header,
//!   and right-aligned `24pt` hover-revealed disclosure chevrons.

mod container;
mod item;
mod metrics;
mod section;
mod section_header;

#[cfg(test)]
use rune::{El, el, row};
#[cfg(test)]
use crate::icons::MacIcon;
#[cfg(test)]
use crate::theme::MacTheme;
#[cfg(test)]
use crate::tokens::glass::ScrollEdgeStyle;
#[cfg(test)]
use crate::tokens::sizes::SIDEBAR_WIDTH_DIP;

#[cfg(test)]
mod tests;

pub use container::MacSidebar;
pub use item::MacSidebarItem;
pub use metrics::{
    SIDEBAR_COLLAPSE_THRESHOLD_RATIO, SIDEBAR_INDENT_PER_LEVEL_DIP,
    SIDEBAR_SEARCH_BOTTOM_GAP_DIP, SIDEBAR_SEARCH_HEIGHT_DIP, SIDEBAR_SEARCH_MARGIN_X_DIP,
    SIDEBAR_SEARCH_RADIUS_DIP, SIDEBAR_SEARCH_TOP_Y_DIP, SIDEBAR_SELECTION_BLEED_X_DIP,
    SIDEBAR_SELECTION_RADIUS_DIP, SIDEBAR_TRAFFIC_LIGHTS_SAFE_ZONE_H_DIP,
    SIDEBAR_TRAFFIC_LIGHTS_X_DIP, SidebarPresentationMode, SidebarRowDensity,
    SidebarSplitCollapseState,
};
pub use section::MacSidebarSection;
pub use section_header::MacSidebarSectionHeader;

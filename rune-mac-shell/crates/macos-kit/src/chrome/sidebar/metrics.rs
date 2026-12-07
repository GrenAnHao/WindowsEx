use rune::TextStyle;

use crate::interaction::Spring1D;
use crate::tokens::sizes::{
    SIDEBAR_GROUP_HEADER_LARGE_H_DIP, SIDEBAR_GROUP_HEADER_LARGE_SUBSEQUENT_H_DIP,
    SIDEBAR_GROUP_HEADER_MEDIUM_H_DIP, SIDEBAR_GROUP_HEADER_MEDIUM_SUBSEQUENT_H_DIP,
    SIDEBAR_GROUP_HEADER_SMALL_H_DIP, SIDEBAR_GROUP_HEADER_SMALL_SUBSEQUENT_H_DIP,
    SIDEBAR_ROW_LARGE_H_DIP, SIDEBAR_ROW_LARGE_RADIUS_DIP, SIDEBAR_ROW_MEDIUM_H_DIP,
    SIDEBAR_ROW_MEDIUM_RADIUS_DIP, SIDEBAR_ROW_SMALL_H_DIP, SIDEBAR_ROW_SMALL_RADIUS_DIP,
};
use crate::tokens::typography::FONT_WEIGHT_BOLD;

/// Unified selection highlight corner radius (`r = 8.0pt`) across all 3 sidebar row densities
/// (`_Selection 4356:15307`, `T1-P1-06`).
pub const SIDEBAR_SELECTION_RADIUS_DIP: f32 = 8.0;

/// Horizontal negative bleed (`-4.0pt` each side) of the `_Selection` pill (`4356:15307`, `T1-P1-06`).
pub const SIDEBAR_SELECTION_BLEED_X_DIP: f32 = 4.0;

/// Per-level outline nesting indentation (`12.0pt / level`, `Level 0..4 => 0, 12, 24, 36, 48`; `T1-P1-06`).
pub const SIDEBAR_INDENT_PER_LEVEL_DIP: f32 = 12.0;

/// Split-view snap-to-collapse drag threshold (`min_width * 0.55`, `interactions.md` §5.2).
pub const SIDEBAR_COLLAPSE_THRESHOLD_RATIO: f32 = 0.55;

/// Dedicated top safe-zone height (`0..44 DIP`) for macOS 27 Full-Height Sidebar traffic lights.
pub const SIDEBAR_TRAFFIC_LIGHTS_SAFE_ZONE_H_DIP: f32 = 44.0;

/// Horizontal origin (`x = 16.0 DIP`) of window traffic lights inside a full-height sidebar.
pub const SIDEBAR_TRAFFIC_LIGHTS_X_DIP: f32 = 16.0;

/// Exact vertical origin (`y = 48.0 DIP`) of the Full-Height Sidebar SearchField (`4 DIP` below
/// the `0..44 DIP` traffic-light safe zone).
pub const SIDEBAR_SEARCH_TOP_Y_DIP: f32 = 48.0;

/// Fixed left/right outer margin (`12.0 DIP`) of the sidebar SearchField (`w = sidebar_w - 24`).
pub const SIDEBAR_SEARCH_MARGIN_X_DIP: f32 = 12.0;

/// Fixed height (`28.0 DIP`) of the macOS 27 Full-Height Sidebar SearchField.
pub const SIDEBAR_SEARCH_HEIGHT_DIP: f32 = 28.0;

/// Continuous superellipse (`n = 4.0`) corner radius (`8.0 DIP`) of the sidebar SearchField.
pub const SIDEBAR_SEARCH_RADIUS_DIP: f32 = 8.0;

/// Pure whitespace vertical gap (`12.0 DIP`, zero horizontal divider) between SearchField bottom
/// (`y = 76 DIP`) and the first sidebar section header (`y = 88 DIP`).
pub const SIDEBAR_SEARCH_BOTTOM_GAP_DIP: f32 = 12.0;

/// Split-view snap-to-collapse & toolbar toggle controller (`interactions.md` §5.2).
///
/// Dragging the split divider below `min_width * 0.55` collapses the sidebar smoothly via
/// `SpringPreset::DEFAULT_SYSTEM`, and clicking the toolbar Sidebar toggle restores it cleanly
/// (snapping immediately under `reduce_motion`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SidebarSplitCollapseState {
    width_spring: Spring1D,
    expanded_width: f32,
    min_width: f32,
    max_width: f32,
    collapsed: bool,
}

impl SidebarSplitCollapseState {
    /// Creates an expanded sidebar width controller initialized at `initial_width`.
    #[inline]
    pub fn new(initial_width: f32, min_width: f32, max_width: f32) -> Self {
        let min_w = min_width.max(120.0);
        let max_w = max_width.max(min_w);
        let w = initial_width.clamp(min_w, max_w);
        Self {
            width_spring: Spring1D::default_system(w),
            expanded_width: w,
            min_width: min_w,
            max_width: max_w,
            collapsed: false,
        }
    }

    #[inline]
    pub const fn is_collapsed(&self) -> bool {
        self.collapsed
    }

    #[inline]
    pub const fn current_width(&self) -> f32 {
        self.width_spring.value()
    }

    #[inline]
    pub fn is_animating(&self) -> bool {
        self.width_spring.is_animating()
    }

    /// Updates divider drag width: collapses when dragged past `min_width * 0.55`, otherwise clamps
    /// within `[min_width, max_width]`.
    pub fn drag_to(&mut self, proposed_width: f32, reduce_motion: bool) {
        if proposed_width < self.min_width * SIDEBAR_COLLAPSE_THRESHOLD_RATIO {
            self.collapsed = true;
            self.width_spring.set_target_with_motion(0.0, reduce_motion);
        } else {
            self.collapsed = false;
            let clamped = proposed_width.clamp(self.min_width, self.max_width);
            self.expanded_width = clamped;
            self.width_spring
                .set_target_with_motion(clamped, reduce_motion);
        }
    }

    /// Toggles sidebar collapsed / expanded via `DEFAULT_SYSTEM` spring (`reduce_motion` snaps).
    pub fn toggle(&mut self, reduce_motion: bool) {
        self.collapsed = !self.collapsed;
        let target = if self.collapsed {
            0.0
        } else {
            self.expanded_width
        };
        self.width_spring
            .set_target_with_motion(target, reduce_motion);
    }

    /// Advances the spring by `dt` seconds and returns the current visible width in DIPs.
    #[inline]
    pub fn step(&mut self, dt: f32, reduce_motion: bool) -> f32 {
        self.width_spring
            .step_with_motion(dt, reduce_motion)
            .max(0.0)
    }
}

/// Sidebar presentation mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum SidebarPresentationMode {
    /// Official macOS 27 Figma `Sidebars/BG` (`4362:1751`) full-height edge-to-edge sidebar
    /// (`r=80+120` dual blur + `LUMINOSITY` + `#808080 SATURATION`).
    #[default]
    EdgeToEdge,
    /// **Extended Tahoe Preset** (not present in the official macOS 27 Figma `Sidebars` component
    /// set; provided as an optional floating Liquid Glass island inset `r = 14pt`, `pad = 8pt`
    /// over full-bleed canvas content per `interactions.md` §5.2).
    FloatingGlass,
}

/// Official macOS 27.0.2 sidebar row density tiers (`655:2306`, `195:8503`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum SidebarRowDensity {
    /// Compact `24.0 DIP` row (`11pt w=500`, `24×16` icon, `19/34pt` section header, `r=8` selection).
    Small,
    /// Standard `32.0 DIP` row (`13pt w=500`, `24×16` icon, `22/39pt` section header, `r=8` selection).
    #[default]
    Medium,
    /// Spacious `36.0 DIP` row (`15pt w=500`, `28×20` icon, `25/43pt` section header, `r=8` selection).
    Large,
}

impl SidebarRowDensity {
    /// Row height in DIPs (`24.0`, `32.0`, or `36.0`).
    #[inline]
    pub const fn row_height_dip(self) -> f32 {
        match self {
            Self::Small => SIDEBAR_ROW_SMALL_H_DIP,
            Self::Medium => SIDEBAR_ROW_MEDIUM_H_DIP,
            Self::Large => SIDEBAR_ROW_LARGE_H_DIP,
        }
    }

    /// Row container corner radius in DIPs (`5.0`, `5.0`, or `8.0`).
    #[inline]
    pub const fn row_container_radius_dip(self) -> f32 {
        match self {
            Self::Small => SIDEBAR_ROW_SMALL_RADIUS_DIP,
            Self::Medium => SIDEBAR_ROW_MEDIUM_RADIUS_DIP,
            Self::Large => SIDEBAR_ROW_LARGE_RADIUS_DIP,
        }
    }

    /// Unified selection highlight `_Selection` corner radius (`8.0 DIP` across all 3 densities,
    /// `4356:15307`, `T1-P1-06`).
    #[inline]
    pub const fn selection_radius_dip(self) -> f32 {
        let _ = self;
        SIDEBAR_SELECTION_RADIUS_DIP
    }

    /// First-section header height in DIPs (`19.0`, `22.0`, or `25.0`; `195:8503`, `T1-P1-07`).
    #[inline]
    pub const fn section_header_height_dip(self) -> f32 {
        self.section_header_height_for(true)
    }

    /// Dual-state `Section Header` height in DIPs (`19/34`, `22/39`, `25/43`; `195:8503`, `T1-P1-07`).
    #[inline]
    pub const fn section_header_height_for(self, first_section: bool) -> f32 {
        match (self, first_section) {
            (Self::Small, true) => SIDEBAR_GROUP_HEADER_SMALL_H_DIP,
            (Self::Small, false) => SIDEBAR_GROUP_HEADER_SMALL_SUBSEQUENT_H_DIP,
            (Self::Medium, true) => SIDEBAR_GROUP_HEADER_MEDIUM_H_DIP,
            (Self::Medium, false) => SIDEBAR_GROUP_HEADER_MEDIUM_SUBSEQUENT_H_DIP,
            (Self::Large, true) => SIDEBAR_GROUP_HEADER_LARGE_H_DIP,
            (Self::Large, false) => SIDEBAR_GROUP_HEADER_LARGE_SUBSEQUENT_H_DIP,
        }
    }

    /// Section header top/bottom padding `(pt, pb)` matching `195:8503` (`T1-P1-07`).
    #[inline]
    pub const fn section_header_pad_tb(self, first_section: bool) -> (f32, f32) {
        match (self, first_section) {
            (Self::Small, true) => (0.0, 5.0),
            (Self::Small, false) => (15.0, 5.0),
            (Self::Medium, true) => (0.0, 8.0),
            (Self::Medium, false) => (17.0, 8.0),
            (Self::Large, true) => (0.0, 9.0),
            (Self::Large, false) => (18.0, 9.0),
        }
    }

    /// Leading icon glyph size in DIPs (`11.0`, `13.0`, or `15.0`; `655:2306`, `T1-P1-06`).
    #[inline]
    pub const fn icon_size_dip(self) -> f32 {
        match self {
            Self::Small => 11.0,
            Self::Medium => 13.0,
            Self::Large => 15.0,
        }
    }

    /// Leading icon slot dimensions `(width, height)` (`24×16`, `24×16`, `28×20`; `T1-P1-06`).
    #[inline]
    pub const fn icon_box_dip(self) -> (f32, f32) {
        match self {
            Self::Small | Self::Medium => (24.0, 16.0),
            Self::Large => (28.0, 20.0),
        }
    }

    /// Row label typography (`11/13/15pt w=500`, `lh = 16/16/20`; `655:2306`, `T1-P1-06`).
    #[inline]
    pub const fn item_text_style(self) -> TextStyle {
        match self {
            Self::Small => TextStyle::new(11.0, 500.0).lh(16.0),
            Self::Medium => TextStyle::new(13.0, 500.0).lh(16.0),
            Self::Large => TextStyle::new(15.0, 500.0).lh(20.0),
        }
    }

    /// Section header typography (`11pt Bold lh=14` for Small/Medium, `13pt Bold lh=16` for Large;
    /// `195:8503`, `T1-P1-07`).
    #[inline]
    pub const fn section_header_text_style(self) -> TextStyle {
        match self {
            Self::Small | Self::Medium => TextStyle::new(11.0, FONT_WEIGHT_BOLD).lh(14.0),
            Self::Large => TextStyle::new(13.0, FONT_WEIGHT_BOLD).lh(16.0),
        }
    }
}

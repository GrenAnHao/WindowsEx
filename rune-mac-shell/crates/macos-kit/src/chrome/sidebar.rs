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

use std::f32::consts::FRAC_PI_2;

use rune::{
    Anim, Color, Curve, Easing, El, Icon, Live, ScrollFade, ScrollPos, ScrollSpec, Spring,
    TextStyle, Transition, Tx, col, el, icon, row, text,
};

use crate::icons::MacIcon;
use crate::interaction::Spring1D;
use crate::materials::{
    apply_elevation_shadow, apply_focus_ring_state, apply_liquid_glass_with_spec,
    apply_scroll_edge_hard, apply_scroll_edge_soft, apply_sidebar_material_state,
    apply_vibrant_blend,
};
use crate::motion::{
    GLASS_PRESS_ROW_SCALE, MacMotion, SPRING_DISCLOSURE, apply_glass_press_energize,
};
use crate::theme::{ControlState, MacTheme};
use crate::tokens::colors::FigmaBlendMode;
use crate::tokens::glass::{
    FloatingElevation, GlassTier, SCROLL_EDGE_SOFT_FEATHER_DIP, ScrollEdgeStyle,
};
use crate::tokens::sizes::{
    SIDEBAR_GROUP_HEADER_LARGE_H_DIP, SIDEBAR_GROUP_HEADER_LARGE_SUBSEQUENT_H_DIP,
    SIDEBAR_GROUP_HEADER_MEDIUM_H_DIP, SIDEBAR_GROUP_HEADER_MEDIUM_SUBSEQUENT_H_DIP,
    SIDEBAR_GROUP_HEADER_SMALL_H_DIP, SIDEBAR_GROUP_HEADER_SMALL_SUBSEQUENT_H_DIP,
    SIDEBAR_ROW_LARGE_H_DIP, SIDEBAR_ROW_LARGE_RADIUS_DIP, SIDEBAR_ROW_MEDIUM_H_DIP,
    SIDEBAR_ROW_MEDIUM_RADIUS_DIP, SIDEBAR_ROW_SMALL_H_DIP, SIDEBAR_ROW_SMALL_RADIUS_DIP,
    SIDEBAR_WIDTH_DIP,
};
use crate::tokens::typography::{
    FONT_WEIGHT_BOLD, FONT_WEIGHT_MEDIUM, MacTextRole, MacTextStyleExt, MacTypography,
};

type Apply = Box<dyn FnOnce(El) -> El>;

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

/// Collapsible section header inside [`MacSidebar`] (`195:8503`, `T1-P1-07`).
///
/// - Dual-state heights: `Small 19/34`, `Medium 22/39`, `Large 25/43` (controlled via
///   [`Self::first_section`], set automatically by [`MacSidebar::build`]).
/// - Typography: `11pt Bold` (Small/Medium) / `13pt Bold` (Large).
/// - Disclosure chevron right-aligned inside a `24pt` trailing slot, hidden by default and
///   revealed on hover via `.hover_group()` + `.group_opacity(0.0, 1.0)`.
pub struct MacSidebarSectionHeader {
    key: Option<String>,
    title: String,
    collapsed: bool,
    first_section: bool,
    density: SidebarRowDensity,
    count: Option<String>,
    trailing: Option<El>,
    reveal_chevron: bool,
    toggle: Option<Apply>,
}

impl MacSidebarSectionHeader {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            key: None,
            title: title.into(),
            collapsed: false,
            first_section: true,
            density: SidebarRowDensity::Medium,
            count: None,
            trailing: None,
            reveal_chevron: false,
            toggle: None,
        }
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn collapsed(mut self, collapsed: bool) -> Self {
        self.collapsed = collapsed;
        self
    }

    /// Marks whether this is the first section (`19/22/25pt`) or a subsequent section (`34/39/43pt`
    /// with `15/17/18pt` top breathing space).
    pub fn first_section(mut self, first: bool) -> Self {
        self.first_section = first;
        self
    }

    pub fn density(mut self, density: SidebarRowDensity) -> Self {
        self.density = density;
        self
    }

    pub fn count(mut self, count: usize) -> Self {
        self.count = Some(count.to_string());
        self
    }

    pub fn trailing(mut self, el: El) -> Self {
        self.trailing = Some(el);
        self
    }

    /// Forces the disclosure chevron visible at rest (useful for static visual galleries).
    pub fn reveal_chevron(mut self, reveal: bool) -> Self {
        self.reveal_chevron = reveal;
        self
    }

    pub fn on_toggle<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.toggle = Some(Box::new(move |e: El| e.on_press_tx(f)));
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let palette = theme.palette();
        let h = self.density.section_header_height_for(self.first_section);
        let (pt, pb) = self.density.section_header_pad_tb(self.first_section);
        let hdr_key = self.key.unwrap_or_else(|| self.title.clone());
        let chevron_key = format!("{hdr_key}-chevron");
        let disc_spring = MacMotion::resolve(SPRING_DISCLOSURE, theme.reduce_motion);
        let reveal_anim = if theme.reduce_motion {
            Anim::INSTANT
        } else {
            Curve::tween(0.12, Easing::EASE_OUT).into()
        };

        // Right-aligned `24pt` disclosure slot (`195:8503`, `T1-P1-07`: `11pt` chevron, hover-revealed).
        let chevron_slot = el()
            .size(24.0, (h - pt - pb).max(14.0))
            .center()
            .a11y_hidden()
            .child(
                icon(&MacIcon::CHEVRON_RIGHT, 11.0)
                    .key(chevron_key)
                    .color(palette.label_tertiary)
                    .icon_rotation(if self.collapsed { 0.0 } else { FRAC_PI_2 })
                    .motion(disc_spring)
                    .group_opacity(if self.reveal_chevron { 1.0 } else { 0.0 }, 1.0)
                    .group_motion(reveal_anim, reveal_anim)
                    .a11y_hidden(),
            );

        let mut hdr = row()
            .key(hdr_key)
            .w_full()
            .h(h)
            .pt(pt)
            .pb(pb)
            .pl(4.0)
            .pr(0.0)
            .gap(4.0)
            .center_y()
            .radius(5.0)
            .hover_group()
            .hover_motion(Anim::INSTANT, Anim::INSTANT)
            .label(self.title.clone())
            .child(
                text(self.title)
                    .font(self.density.section_header_text_style())
                    .color(palette.label_secondary)
                    .truncate()
                    .shrink(),
            )
            .child(el().grow(1.0).a11y_hidden());

        if let Some(cnt) = self.count {
            hdr = hdr.child(
                text(cnt)
                    .font(TextStyle::new(11.0, FONT_WEIGHT_MEDIUM).tabular_nums())
                    .color(palette.label_tertiary),
            );
        }
        if let Some(t) = self.trailing {
            hdr = hdr.child(t);
        }
        hdr = hdr.child(chevron_slot);

        if let Some(toggle) = self.toggle {
            toggle(hdr.hover(palette.fill_quaternary).hit())
                .role("button")
                .expanded(!self.collapsed)
                .focusable(false)
        } else {
            hdr.role("heading")
        }
    }
}

/// Selectable navigation item inside [`MacSidebar`] (`655:2306`, `4356:15307`, `T1-P1-06`).
pub struct MacSidebarItem {
    key: String,
    label: String,
    icon: Option<&'static Icon>,
    leading: Option<El>,
    badge: Option<String>,
    trailing: Option<El>,
    selected: bool,
    window_active: bool,
    depth: u8,
    expanded: Option<bool>,
    density: SidebarRowDensity,
    state: ControlState,
    actions: Vec<Apply>,
    expand_actions: Vec<Apply>,
}

impl MacSidebarItem {
    pub fn new(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            icon: None,
            leading: None,
            badge: None,
            trailing: None,
            selected: false,
            window_active: true,
            depth: 0,
            expanded: None,
            density: SidebarRowDensity::Medium,
            state: ControlState::Rest,
            actions: Vec::new(),
            expand_actions: Vec::new(),
        }
    }

    pub fn icon(mut self, icon: &'static Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn leading(mut self, el: El) -> Self {
        self.leading = Some(el);
        self
    }

    pub fn badge(mut self, badge: impl Into<String>) -> Self {
        self.badge = Some(badge.into());
        self
    }

    pub fn count(mut self, count: usize) -> Self {
        self.badge = Some(count.to_string());
        self
    }

    pub fn trailing(mut self, el: El) -> Self {
        self.trailing = Some(el);
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn window_active(mut self, active: bool) -> Self {
        self.window_active = active;
        self
    }

    /// Outline nesting depth (`depth * 12.0 DIP` indentation: `0 / 12 / 24 / 36 / 48`).
    pub fn depth(mut self, depth: u8) -> Self {
        self.depth = depth;
        self
    }

    /// Adds a folder disclosure arrow (`true` = expanded, `false` = collapsed).
    pub fn expanded(mut self, expanded: bool) -> Self {
        self.expanded = Some(expanded);
        self
    }

    pub fn density(mut self, density: SidebarRowDensity) -> Self {
        self.density = density;
        self
    }

    pub fn state(mut self, state: ControlState) -> Self {
        self.state = state;
        self
    }

    pub fn on_select<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.actions.push(Box::new(move |e: El| e.on_press(f)));
        self
    }

    pub fn on_select_tx<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.actions.push(Box::new(move |e: El| e.on_press_tx(f)));
        self
    }

    pub fn on_toggle_expand<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.expand_actions
            .push(Box::new(move |e: El| e.on_press_tx(f)));
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let palette = theme.palette();
        let h = self.density.row_height_dip();
        let sel_r = self.density.selection_radius_dip();
        let row_r = self.density.row_container_radius_dip();
        let icon_sz = self.density.icon_size_dip();
        let (icon_box_w, icon_box_h) = self.density.icon_box_dip();
        let disabled = self.state == ControlState::Disabled;

        let accent = theme.accent_color();
        let accent_vib = theme.accent_vibrant();

        let label_color = if disabled {
            palette.label_tertiary
        } else if !self.window_active {
            palette.sidebar_label_inactive
        } else {
            palette.label_primary
        };

        // Official `655:2306` (`T1-P1-06`): crisp `Accents - Vibrant/Blue` (no `0.20` gray mix).
        let icon_color = if disabled {
            palette.label_tertiary
        } else if !self.window_active {
            palette.sidebar_label_inactive
        } else {
            accent_vib
        };

        // Exact `12pt/level` indentation (`Level 0..4 => 0, 12, 24, 36, 48`), `pr = 2.0`, `gap = 4.0`.
        let indent = (self.depth as f32) * SIDEBAR_INDENT_PER_LEVEL_DIP;
        let non_selected_fill = if !self.selected && self.state == ControlState::Pressed {
            palette.fill_tertiary
        } else if !self.selected && self.state == ControlState::Hover {
            palette.fill_quaternary
        } else {
            Color::TRANSPARENT
        };

        let mut item_row = row()
            .key(self.key.clone())
            .role("listitem")
            .label(self.label.clone())
            .w_full()
            .h(h)
            .pl(indent)
            .pr(2.0)
            .gap(4.0)
            .center_y()
            .radius(row_r)
            .continuous_corners()
            .fill(non_selected_fill);

        // Official `_Selection` (`4356:15307`, `T1-P1-06`): unified `r = 8.0pt`, `-4.0pt` horizontal
        // negative bleed, Vibrant `Fills - Vibrant/Tertiary` (Active) / `Quinary` (Inactive) via
        // `LinearBurn` (Light) / `LinearDodge` (Dark), with high-contrast / RT accessible fallback.
        if self.selected {
            let mut sel_pill = el()
                .key(format!("{}-selection", self.key))
                .pin(
                    Some(-SIDEBAR_SELECTION_BLEED_X_DIP),
                    Some(0.0),
                    Some(-SIDEBAR_SELECTION_BLEED_X_DIP),
                    Some(0.0),
                )
                .radius(sel_r)
                .continuous_corners()
                .a11y_hidden();

            if theme.high_contrast {
                sel_pill = sel_pill
                    .fill(accent.alpha(if self.window_active { 0.30 } else { 0.16 }))
                    .border(theme.hairline_dip(), accent);
            } else {
                let vib_fill = if self.window_active {
                    palette.fill_vibrant_tertiary
                } else {
                    palette.fill_vibrant_quinary
                };
                let blend = if theme.dark {
                    FigmaBlendMode::LinearDodge
                } else {
                    FigmaBlendMode::LinearBurn
                };
                sel_pill = apply_vibrant_blend(sel_pill, theme, vib_fill, blend);
            }
            item_row = item_row.child(sel_pill);
        }

        if let Some(exp) = self.expanded {
            let disc_spring = MacMotion::resolve(SPRING_DISCLOSURE, theme.reduce_motion);
            let chev = icon(&MacIcon::CHEVRON_RIGHT, 10.0)
                .color(palette.label_secondary)
                .icon_rotation(if exp { FRAC_PI_2 } else { 0.0 })
                .motion(disc_spring);
            let mut disc = row()
                .key(format!("{}-folder-disc", self.key))
                .size(16.0, 16.0)
                .center()
                .radius(4.0);
            if !self.expand_actions.is_empty() && !disabled {
                disc = disc.hover(palette.fill_quaternary).hit().child(chev);
                for act in self.expand_actions {
                    disc = act(disc);
                }
            } else {
                disc = disc.child(chev.a11y_hidden());
            }
            item_row = item_row.child(disc);
        }

        if let Some(lead) = self.leading {
            item_row = item_row.child(
                el().key(format!("{}-leading", self.key))
                    .transition(Transition::none())
                    .motion(Spring::NONE)
                    .child(lead),
            );
        } else if let Some(ic) = self.icon {
            item_row = item_row.child(
                el().key(format!("{}-icon", self.key))
                    .size(icon_box_w, icon_box_h)
                    .center()
                    .transition(Transition::none())
                    .motion(Spring::NONE)
                    .a11y_hidden()
                    .child(icon(ic, icon_sz).color(icon_color)),
            );
        }

        item_row = item_row.child(
            text(self.label)
                .key(format!("{}-label", self.key))
                .font(self.density.item_text_style())
                .color(label_color)
                .transition(Transition::none())
                .motion(Spring::NONE)
                .truncate()
                .grow(1.0)
                .shrink(),
        );

        if let Some(b) = self.badge {
            item_row = item_row.child(
                text(b)
                    .key(format!("{}-badge", self.key))
                    .font(MacTypography::style(MacTextRole::Subheadline, false).tabular_nums())
                    .color(if self.selected {
                        palette.label_primary
                    } else {
                        palette.label_secondary
                    })
                    .transition(Transition::none())
                    .motion(Spring::NONE),
            );
        }
        if let Some(t) = self.trailing {
            item_row = item_row.child(
                el().key(format!("{}-trailing", self.key))
                    .transition(Transition::none())
                    .motion(Spring::NONE)
                    .child(t),
            );
        }

        if !disabled && !self.actions.is_empty() {
            if !self.selected {
                item_row = item_row.hover(palette.fill_quaternary);
            }
            item_row = apply_focus_ring_state(
                apply_glass_press_energize(
                    item_row.hit().focusable(true).focus_selected(self.selected),
                    GLASS_PRESS_ROW_SCALE,
                    theme,
                ),
                self.state == ControlState::Focus,
                Some(sel_r),
                theme,
            );
            for act in self.actions {
                item_row = act(item_row);
            }
        } else if disabled {
            item_row = item_row.dim(0.60);
        }

        item_row
    }
}

enum SectionEntry {
    Item(Box<MacSidebarItem>),
    Child(El),
}

/// Group of [`MacSidebarItem`]s beneath a hover-revealed [`MacSidebarSectionHeader`].
pub struct MacSidebarSection {
    key: String,
    header: MacSidebarSectionHeader,
    collapsed: bool,
    first_section: bool,
    density: SidebarRowDensity,
    window_active: bool,
    entries: Vec<SectionEntry>,
}

impl MacSidebarSection {
    pub fn new(title: impl Into<String>) -> Self {
        let title_s = title.into();
        Self {
            key: title_s.clone(),
            header: MacSidebarSectionHeader::new(title_s),
            collapsed: false,
            first_section: true,
            density: SidebarRowDensity::Medium,
            window_active: true,
            entries: Vec::new(),
        }
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = key.into();
        self
    }

    pub fn collapsed(mut self, collapsed: bool) -> Self {
        self.collapsed = collapsed;
        self.header = self.header.collapsed(collapsed);
        self
    }

    /// Configures `First Section = True / False` dual-state header height (`19/34`, `22/39`, `25/43`).
    pub fn first_section(mut self, first: bool) -> Self {
        self.first_section = first;
        self.header = self.header.first_section(first);
        self
    }

    pub fn density(mut self, density: SidebarRowDensity) -> Self {
        self.density = density;
        self.header = self.header.density(density);
        self
    }

    pub fn window_active(mut self, active: bool) -> Self {
        self.window_active = active;
        self
    }

    pub fn count(mut self, count: usize) -> Self {
        self.header = self.header.count(count);
        self
    }

    pub fn trailing(mut self, el: El) -> Self {
        self.header = self.header.trailing(el);
        self
    }

    pub fn reveal_chevron(mut self, reveal: bool) -> Self {
        self.header = self.header.reveal_chevron(reveal);
        self
    }

    pub fn on_toggle<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.header = self.header.on_toggle(f);
        self
    }

    pub fn item(mut self, item: MacSidebarItem) -> Self {
        self.entries.push(SectionEntry::Item(Box::new(item)));
        self
    }

    pub fn items(mut self, items: impl IntoIterator<Item = MacSidebarItem>) -> Self {
        for it in items {
            self.entries.push(SectionEntry::Item(Box::new(it)));
        }
        self
    }

    pub fn child(mut self, el: El) -> Self {
        self.entries.push(SectionEntry::Child(el));
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let disc_spring = MacMotion::resolve(SPRING_DISCLOSURE, theme.reduce_motion);
        let density = self.density;
        let window_active = self.window_active;
        let mut s = col()
            .key(self.key)
            .role("group")
            .w_full()
            .gap(0.0)
            .motion(disc_spring)
            .child(self.header.first_section(self.first_section).build(theme));
        if !self.collapsed {
            let built_rows = self.entries.into_iter().map(|e| match e {
                SectionEntry::Item(it) => it
                    .density(density)
                    .window_active(window_active)
                    .build(theme),
                SectionEntry::Child(el) => el,
            });
            s = s.children(built_rows);
        }
        s
    }
}

enum SidebarEntry {
    Section(MacSidebarSection),
    Item(MacSidebarItem),
    Child(El),
}

/// macOS 27.0.2 Sidebar container (`240pt` default width, official `EdgeToEdge` dual-blur
/// `apply_sidebar_material_state` or extended Tahoe `FloatingGlass` preset, 3 row densities,
/// dual-state section headers with right-aligned hover-revealed chevrons, and `apply_scroll_edge_soft`
/// / `apply_scroll_edge_hard` scroll edge treatment).
pub struct MacSidebar {
    key: String,
    width: f32,
    mode: SidebarPresentationMode,
    density: SidebarRowDensity,
    scroll_edge: ScrollEdgeStyle,
    window_active: bool,
    top_inset: f32,
    traffic_lights: Option<El>,
    search_field: Option<El>,
    headers: Vec<El>,
    footers: Vec<El>,
    entries: Vec<SidebarEntry>,
}

impl Default for MacSidebar {
    fn default() -> Self {
        Self::new()
    }
}

impl MacSidebar {
    pub fn new() -> Self {
        Self {
            key: "mac-sidebar".into(),
            width: SIDEBAR_WIDTH_DIP,
            mode: SidebarPresentationMode::EdgeToEdge,
            density: SidebarRowDensity::Medium,
            scroll_edge: ScrollEdgeStyle::Soft,
            window_active: true,
            top_inset: 0.0,
            traffic_lights: None,
            search_field: None,
            headers: Vec::new(),
            footers: Vec::new(),
            entries: Vec::new(),
        }
    }

    /// Computes exact `[x, y, width, height]` of the Full-Height Sidebar SearchField slot for a
    /// sidebar of `sidebar_width_dip`: `[12.0, 48.0, sidebar_width - 24.0, 28.0]`.
    #[inline]
    pub fn search_slot_metrics(sidebar_width_dip: f32) -> [f32; 4] {
        [
            SIDEBAR_SEARCH_MARGIN_X_DIP,
            SIDEBAR_SEARCH_TOP_Y_DIP,
            (sidebar_width_dip - SIDEBAR_SEARCH_MARGIN_X_DIP * 2.0).max(80.0),
            SIDEBAR_SEARCH_HEIGHT_DIP,
        ]
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = key.into();
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = width.max(120.0);
        self
    }

    pub fn mode(mut self, mode: SidebarPresentationMode) -> Self {
        self.mode = mode;
        self
    }

    pub fn density(mut self, density: SidebarRowDensity) -> Self {
        self.density = density;
        self
    }

    pub fn scroll_edge(mut self, style: ScrollEdgeStyle) -> Self {
        self.scroll_edge = style;
        self
    }

    pub fn window_active(mut self, active: bool) -> Self {
        self.window_active = active;
        self
    }

    /// Top inset reserved for window traffic lights / sidebar toggle when hosted inside
    /// [`MacWindowChrome`](crate::chrome::MacWindowChrome) in `EdgeToEdge` mode.
    pub fn top_inset(mut self, inset: f32) -> Self {
        self.top_inset = inset.max(0.0);
        self
    }

    /// Mounts window traffic lights inside the dedicated `0..44 DIP` full-height sidebar safe zone,
    /// anchored at `x = 16.0 DIP` and vertically centered.
    pub fn traffic_lights(mut self, lights: El) -> Self {
        self.traffic_lights = Some(lights);
        self
    }

    /// Mounts a sidebar SearchField at exact macOS 27 Full-Height Sidebar coordinates:
    /// `y = 48.0 DIP`, `12.0 DIP` left/right outer margins (`width = sidebar_width - 24.0 DIP`),
    /// `28.0 DIP` height, `8.0 DIP` continuous superellipse corners (`n = 4.0`), ZERO horizontal
    /// divider underneath, and exact `12.0 DIP` pure whitespace before the first section header.
    pub fn search_field(mut self, field: El) -> Self {
        self.search_field = Some(field);
        self
    }

    pub fn header(mut self, el: El) -> Self {
        self.headers.push(el);
        self
    }

    pub fn footer(mut self, el: El) -> Self {
        self.footers.push(el);
        self
    }

    pub fn section(mut self, section: MacSidebarSection) -> Self {
        self.entries.push(SidebarEntry::Section(section));
        self
    }

    pub fn item(mut self, item: MacSidebarItem) -> Self {
        self.entries.push(SidebarEntry::Item(item));
        self
    }

    pub fn child(mut self, el: El) -> Self {
        self.entries.push(SidebarEntry::Child(el));
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let hairline = theme.hairline_dip();

        // Official `Items` slot (`4358:5933/6600/6865`, `T1-P1-06`): `pad = [0, 14, 0, 14]`, `gap = 0`.
        let horiz_pad = if self.width >= 180.0 { 14.0 } else { 10.0 };
        let mut list = col()
            .key(format!("{}-list", self.key))
            .role("list")
            .focus_group()
            .w_full()
            .px(horiz_pad)
            .pt(0.0)
            .pb(10.0)
            .gap(0.0);

        let mut seen_section = false;
        for entry in self.entries {
            let built = match entry {
                SidebarEntry::Section(sec) => {
                    let is_first = !seen_section;
                    seen_section = true;
                    sec.density(self.density)
                        .first_section(is_first)
                        .window_active(self.window_active)
                        .build(theme)
                }
                SidebarEntry::Item(it) => it
                    .density(self.density)
                    .window_active(self.window_active)
                    .build(theme),
                SidebarEntry::Child(e) => e,
            };
            list = list.child(built);
        }

        let mut scroll_vp = col()
            .key(format!("{}-scroll", self.key))
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .child(list);

        let scroll_section = match self.scroll_edge {
            ScrollEdgeStyle::Soft => {
                // Official `Scroll Edge Effect - Soft` (`4363:18554`, `T1-P0-04`):
                // progressive backdrop blur (`r=0->10` + `r=100 SCREEN`) paired with content feather.
                // Fades in smoothly via `Live` opacity once content scrolls under the top edge so
                // the resting first section header (`offset_y == 0`) stays razor-sharp.
                let soft_top_opacity = Live::new(0.0);
                let op_watch = soft_top_opacity.clone();
                let feathered_vp = scroll_vp
                    .scroll_fade(ScrollFade::feather(SCROLL_EDGE_SOFT_FEATHER_DIP))
                    .on_scroll_offset(move |pos: ScrollPos| {
                        let alpha = if pos.max[1] <= 0.5 {
                            0.0
                        } else {
                            (pos.offset[1].max(0.0) / 12.0).clamp(0.0, 1.0)
                        };
                        op_watch.snap(alpha);
                    });
                let soft_top = apply_scroll_edge_soft(
                    el().key(format!("{}-soft-top", self.key))
                        .pin(Some(0.0), Some(0.0), Some(0.0), None)
                        .h(SCROLL_EDGE_SOFT_FEATHER_DIP)
                        .live_opacity(&soft_top_opacity)
                        .a11y_hidden(),
                    theme,
                    true,
                );
                col()
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .child(feathered_vp)
                    .child(soft_top)
            }
            ScrollEdgeStyle::Hard => {
                let hard_top_opacity = Live::new(0.0);
                let op_watch = hard_top_opacity.clone();
                scroll_vp = scroll_vp.on_scroll_offset(move |pos: ScrollPos| {
                    let alpha = if pos.max[1] <= 0.5 {
                        0.0
                    } else {
                        (pos.offset[1].max(0.0) / 8.0).clamp(0.0, 1.0)
                    };
                    op_watch.snap(alpha);
                });
                let top_bar = apply_scroll_edge_hard(
                    el().key(format!("{}-hard-top", self.key))
                        .pin(Some(0.0), Some(0.0), Some(0.0), None)
                        .h(12.0)
                        .live_opacity(&hard_top_opacity),
                    true,
                    theme,
                );
                col()
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .child(scroll_vp)
                    .child(top_bar)
            }
        };

        let mut panel = col()
            .key(format!("{}-panel", self.key))
            .w_full()
            .h_full()
            .min_h(0.0);
        let uses_full_height_header =
            self.traffic_lights.is_some() || self.search_field.is_some();
        if uses_full_height_header {
            // macOS 27 Full-Height Sidebar safe zone (`0..44 DIP`, Traffic Lights origin `x = 16 DIP`,
            // vertically centered).
            let mut safe_zone = row()
                .key(format!("{}-traffic-zone", self.key))
                .w_full()
                .h(SIDEBAR_TRAFFIC_LIGHTS_SAFE_ZONE_H_DIP)
                .pl(SIDEBAR_TRAFFIC_LIGHTS_X_DIP)
                .pr(SIDEBAR_SEARCH_MARGIN_X_DIP)
                .center_y()
                .window_drag();
            if let Some(lights) = self.traffic_lights {
                safe_zone = safe_zone.child(lights);
            }
            panel = panel.child(safe_zone);

            // SearchField placed at exact `y = 48 DIP` (`4 DIP` below safe zone), `px = 12 DIP`
            // (`w = sidebar_w - 24 DIP`), `h = 28 DIP`, `r = 8 DIP` continuous squircle (`n = 4.0`),
            // ZERO horizontal divider below, and exact `12 DIP` pure whitespace before first section.
            if let Some(search_el) = self.search_field {
                let top_gap = (SIDEBAR_SEARCH_TOP_Y_DIP - SIDEBAR_TRAFFIC_LIGHTS_SAFE_ZONE_H_DIP)
                    .max(0.0);
                panel = panel.child(
                    col()
                        .key(format!("{}-search-slot", self.key))
                        .w_full()
                        .pt(top_gap)
                        .px(SIDEBAR_SEARCH_MARGIN_X_DIP)
                        .pb(SIDEBAR_SEARCH_BOTTOM_GAP_DIP)
                        .child(
                            el().key(format!("{}-search-box", self.key))
                                .w_full()
                                .h(SIDEBAR_SEARCH_HEIGHT_DIP)
                                .radius(SIDEBAR_SEARCH_RADIUS_DIP)
                                .continuous_corners()
                                .child(search_el),
                        ),
                );
            }
        } else if self.top_inset > 0.0 {
            panel = panel.pt(self.top_inset);
        }
        if !self.headers.is_empty() {
            panel = panel.child(
                col()
                    .key(format!("{}-header", self.key))
                    .w_full()
                    .px(SIDEBAR_SEARCH_MARGIN_X_DIP)
                    .pb(SIDEBAR_SEARCH_BOTTOM_GAP_DIP)
                    .gap(4.0)
                    .children(self.headers),
            );
        }
        panel = panel.child(scroll_section);
        if !self.footers.is_empty() {
            panel = panel.child(
                col()
                    .key(format!("{}-footer", self.key))
                    .w_full()
                    .px(10.0)
                    .py(8.0)
                    .gap(4.0)
                    .children(self.footers),
            );
        }

        match self.mode {
            SidebarPresentationMode::EdgeToEdge => {
                // Official `Sidebars/BG` (`4362:1751`, `T1-P0-09`): `SidebarDualBlur`
                // (`r=80+120` + `LUMINOSITY` + `#808080 SATURATION`), Active vs Inactive tint,
                // plus full `Reduce Transparency` opaque matte fallback.
                let styled = apply_sidebar_material_state(
                    panel.w(self.width).h_full(),
                    theme,
                    0.0,
                    self.window_active,
                );
                let divider = if theme.dark {
                    Color::WHITE.alpha(0.09)
                } else {
                    Color::BLACK.alpha(0.08)
                };
                styled.border_sides([0.0, hairline, 0.0, 0.0], divider)
            }
            SidebarPresentationMode::FloatingGlass => {
                // Extended Tahoe floating island preset (not part of the Figma `Sidebars` set).
                // Keep `.clip_rounded` strictly on inner `panel` so outer shadow stays unclipped.
                let clipped_inner = panel.w_full().h_full().clip_rounded(14.0);
                let island = apply_elevation_shadow(
                    apply_liquid_glass_with_spec(
                        el().w_full().h_full().child(clipped_inner),
                        theme,
                        GlassTier::Popover,
                        14.0,
                        None,
                        1.0,
                    ),
                    FloatingElevation::Popover,
                    theme.dark,
                );
                el().key(format!("{}-floating-wrap", self.key))
                    .w(self.width)
                    .h_full()
                    .min_h(0.0)
                    .padding(8.0)
                    .child(island)
            }
        }
    }
}

#[cfg(test)]
mod tests {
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
}

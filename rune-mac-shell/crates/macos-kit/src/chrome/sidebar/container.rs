use rune::{Color, El, Live, ScrollFade, ScrollPos, ScrollSpec, col, el, row};

use crate::materials::{
    apply_elevation_shadow, apply_liquid_glass_with_spec, apply_scroll_edge_hard,
    apply_scroll_edge_soft, apply_sidebar_material_state,
};
use crate::theme::MacTheme;
use crate::tokens::glass::{
    FloatingElevation, GlassTier, SCROLL_EDGE_SOFT_FEATHER_DIP, ScrollEdgeStyle,
};
use crate::tokens::sizes::SIDEBAR_WIDTH_DIP;

use super::item::MacSidebarItem;
use super::metrics::{
    SIDEBAR_SEARCH_BOTTOM_GAP_DIP, SIDEBAR_SEARCH_HEIGHT_DIP, SIDEBAR_SEARCH_MARGIN_X_DIP,
    SIDEBAR_SEARCH_RADIUS_DIP, SIDEBAR_SEARCH_TOP_Y_DIP, SIDEBAR_TRAFFIC_LIGHTS_SAFE_ZONE_H_DIP,
    SIDEBAR_TRAFFIC_LIGHTS_X_DIP, SidebarPresentationMode, SidebarRowDensity,
};
use super::section::MacSidebarSection;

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
        let list = build_sidebar_entries_list(
            &self.key,
            self.width,
            self.density,
            self.window_active,
            self.entries,
            theme,
        );
        let scroll_section = wrap_sidebar_scroll_section(&self.key, self.scroll_edge, list, theme);

        let mut panel = col()
            .key(format!("{}-panel", self.key))
            .w_full()
            .h_full()
            .min_h(0.0);
        if self.traffic_lights.is_some() || self.search_field.is_some() {
            panel = attach_full_height_header(&self.key, self.traffic_lights, self.search_field, panel);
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

        wrap_sidebar_presentation(
            &self.key,
            self.width,
            self.mode,
            self.window_active,
            panel,
            theme,
        )
    }
}

fn build_sidebar_entries_list(
    key: &str,
    width: f32,
    density: SidebarRowDensity,
    window_active: bool,
    entries: Vec<SidebarEntry>,
    theme: &MacTheme,
) -> El {
    // Official `Items` slot (`4358:5933/6600/6865`, `T1-P1-06`): `pad = [0, 14, 0, 14]`, `gap = 0`.
    let horiz_pad = if width >= 180.0 { 14.0 } else { 10.0 };
    let mut list = col()
        .key(format!("{key}-list"))
        .role("list")
        .focus_group()
        .w_full()
        .px(horiz_pad)
        .pt(0.0)
        .pb(10.0)
        .gap(0.0);

    let mut seen_section = false;
    for entry in entries {
        let built = match entry {
            SidebarEntry::Section(sec) => {
                let is_first = !seen_section;
                seen_section = true;
                sec.density(density)
                    .first_section(is_first)
                    .window_active(window_active)
                    .build(theme)
            }
            SidebarEntry::Item(it) => it
                .density(density)
                .window_active(window_active)
                .build(theme),
            SidebarEntry::Child(e) => e,
        };
        list = list.child(built);
    }
    list
}

fn wrap_sidebar_scroll_section(
    key: &str,
    scroll_edge: ScrollEdgeStyle,
    list: El,
    theme: &MacTheme,
) -> El {
    let mut scroll_vp = col()
        .key(format!("{key}-scroll"))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .child(list);

    match scroll_edge {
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
                el().key(format!("{key}-soft-top"))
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
                el().key(format!("{key}-hard-top"))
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
    }
}

fn attach_full_height_header(
    key: &str,
    traffic_lights: Option<El>,
    search_field: Option<El>,
    mut panel: El,
) -> El {
    // macOS 27 Full-Height Sidebar safe zone (`0..44 DIP`, Traffic Lights origin `x = 16 DIP`,
    // vertically centered).
    let mut safe_zone = row()
        .key(format!("{key}-traffic-zone"))
        .w_full()
        .h(SIDEBAR_TRAFFIC_LIGHTS_SAFE_ZONE_H_DIP)
        .pl(SIDEBAR_TRAFFIC_LIGHTS_X_DIP)
        .pr(SIDEBAR_SEARCH_MARGIN_X_DIP)
        .center_y()
        .window_drag();
    if let Some(lights) = traffic_lights {
        safe_zone = safe_zone.child(lights);
    }
    panel = panel.child(safe_zone);

    // SearchField placed at exact `y = 48 DIP` (`4 DIP` below safe zone), `px = 12 DIP`
    // (`w = sidebar_w - 24 DIP`), `h = 28 DIP`, `r = 8 DIP` continuous squircle (`n = 4.0`),
    // ZERO horizontal divider below, and exact `12 DIP` pure whitespace before first section.
    if let Some(search_el) = search_field {
        let top_gap = (SIDEBAR_SEARCH_TOP_Y_DIP - SIDEBAR_TRAFFIC_LIGHTS_SAFE_ZONE_H_DIP).max(0.0);
        panel = panel.child(
            col()
                .key(format!("{key}-search-slot"))
                .w_full()
                .pt(top_gap)
                .px(SIDEBAR_SEARCH_MARGIN_X_DIP)
                .pb(SIDEBAR_SEARCH_BOTTOM_GAP_DIP)
                .child(
                    el().key(format!("{key}-search-box"))
                        .w_full()
                        .h(SIDEBAR_SEARCH_HEIGHT_DIP)
                        .radius(SIDEBAR_SEARCH_RADIUS_DIP)
                        .continuous_corners()
                        .child(search_el),
                ),
        );
    }
    panel
}

fn wrap_sidebar_presentation(
    key: &str,
    width: f32,
    mode: SidebarPresentationMode,
    window_active: bool,
    panel: El,
    theme: &MacTheme,
) -> El {
    let hairline = theme.hairline_dip();
    match mode {
        SidebarPresentationMode::EdgeToEdge => {
            // Official `Sidebars/BG` (`4362:1751`, `T1-P0-09`): `SidebarDualBlur`
            // (`r=80+120` + `LUMINOSITY` + `#808080 SATURATION`), Active vs Inactive tint,
            // plus full `Reduce Transparency` opaque matte fallback.
            let styled =
                apply_sidebar_material_state(panel.w(width).h_full(), theme, 0.0, window_active);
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
            el().key(format!("{key}-floating-wrap"))
                .w(width)
                .h_full()
                .min_h(0.0)
                .padding(8.0)
                .child(island)
        }
    }
}

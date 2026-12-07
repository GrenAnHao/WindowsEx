use rune::{Color, El, Icon, col, el, row};

use crate::materials::{
    ShadowElevation, apply_elevation_shadow_level, apply_scroll_edge_hard, shadow_wrapper,
};
use crate::theme::MacTheme;
use crate::tokens::sizes::{
    TRAFFIC_LIGHTS_STANDARD_H_DIP, TRAFFIC_LIGHTS_STANDARD_W_DIP, WINDOW_CORNER_RADIUS_DIP,
    WINDOW_TITLEBAR_DEFAULT_H_DIP, WINDOW_TITLEBAR_NO_TITLE_H_DIP,
    WINDOW_TOOLBAR_EXPANDED_BAR_H_DIP, WINDOW_TOOLBAR_EXPANDED_TITLE_H_DIP,
    WINDOW_TOOLBAR_UNIFIED_COMPACT_H_DIP, WINDOW_TOOLBAR_UNIFIED_COMPACT_SIDEBAR_H_DIP,
    WINDOW_TOOLBAR_UNIFIED_H_DIP,
};

use super::toolbar::MacToolbar;
use super::traffic_lights::MacTrafficLights;

/// Official macOS 27.0.2 Window Chrome header/toolbar geometry configurations.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WindowChromeConfig {
    /// Standard title bar (`31.0 DIP` with title, `30.0 DIP` untitled, or `52.0 DIP` when paired
    /// with a sidebar per `4363:18448`).
    Default { show_title: bool },
    /// Unified compact toolbar (`40.0 DIP`, or `46.0 DIP` when paired with a sidebar).
    UnifiedCompactToolbar,
    /// Unified spacious Liquid Glass toolbar (`52.0 DIP`).
    UnifiedToolbar,
    /// Two-tier expanded header: `31.0 DIP` title bar above a `44.0 DIP` toolbar (`75.0 DIP` total).
    ExpandedToolbar,
}

impl Default for WindowChromeConfig {
    fn default() -> Self {
        Self::Default { show_title: true }
    }
}

impl WindowChromeConfig {
    /// Returns `(top_bar_height_dip, optional_secondary_toolbar_height_dip)`.
    #[inline]
    pub const fn bar_heights_dip(self, has_sidebar: bool) -> (f32, Option<f32>) {
        match self {
            Self::Default { show_title } => (
                if show_title && has_sidebar {
                    // Official `Default + Title + Sidebar` (`4363:18448`, `T1-P1-03`): `52pt` right bar
                    // aligned cleanly with the `52pt` sidebar traffic-light header.
                    WINDOW_TOOLBAR_UNIFIED_H_DIP
                } else if show_title {
                    WINDOW_TITLEBAR_DEFAULT_H_DIP
                } else {
                    WINDOW_TITLEBAR_NO_TITLE_H_DIP
                },
                None,
            ),
            Self::UnifiedCompactToolbar => (
                if has_sidebar {
                    WINDOW_TOOLBAR_UNIFIED_COMPACT_SIDEBAR_H_DIP
                } else {
                    WINDOW_TOOLBAR_UNIFIED_COMPACT_H_DIP
                },
                None,
            ),
            Self::UnifiedToolbar => (WINDOW_TOOLBAR_UNIFIED_H_DIP, None),
            Self::ExpandedToolbar => (
                WINDOW_TOOLBAR_EXPANDED_TITLE_H_DIP,
                Some(WINDOW_TOOLBAR_EXPANDED_BAR_H_DIP),
            ),
        }
    }

    /// Total vertical header height in DIPs (`30`, `31`, `40`, `46`, `52`, or `75`).
    #[inline]
    pub const fn total_header_height_dip(self, has_sidebar: bool) -> f32 {
        let (top, sub) = self.bar_heights_dip(has_sidebar);
        match sub {
            Some(extra) => top + extra,
            None => top,
        }
    }
}

/// macOS 27.0.2 Window Chrome (`r = 16pt` continuous squircle, official `WindowActive` /
/// `WindowInactive` `r=54+1` / `r=21+1` shadow, Dark `1pt #FFF@0.20` / Light zero white inner
/// stroke, `Scroll Edge Effect - Hard` header blur, left-aligned `13/15pt Bold` title + subtitle /
/// `— Edited` / document icon, and optional sidebar + collapse toggle slot).
pub struct MacWindowChrome {
    key: String,
    config: WindowChromeConfig,
    title: Option<String>,
    subtitle: Option<String>,
    document_icon: Option<&'static Icon>,
    edited: bool,
    show_title_override: Option<bool>,
    scroll_edge_hard: Option<bool>,
    window_active: bool,
    traffic_lights: Option<MacTrafficLights>,
    hide_traffic_lights: bool,
    sidebar: Option<El>,
    sidebar_toggle: Option<El>,
    toolbar: Option<MacToolbar>,
    toolbar_leading: Vec<El>,
    toolbar_center: Option<El>,
    toolbar_trailing: Vec<El>,
    content: Option<El>,
    width: Option<f32>,
    height: Option<f32>,
    shadow_margin: Option<f32>,
}

impl MacWindowChrome {
    pub fn new(config: WindowChromeConfig) -> Self {
        Self {
            key: "mac-window".into(),
            config,
            title: None,
            subtitle: None,
            document_icon: None,
            edited: false,
            show_title_override: None,
            scroll_edge_hard: None,
            window_active: true,
            traffic_lights: None,
            hide_traffic_lights: false,
            sidebar: None,
            sidebar_toggle: None,
            toolbar: None,
            toolbar_leading: Vec::new(),
            toolbar_center: None,
            toolbar_trailing: Vec::new(),
            content: None,
            width: None,
            height: None,
            shadow_margin: None,
        }
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = key.into();
        self
    }

    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    /// Optional leading `15pt` document symbol before the window title (`4358:16748`).
    pub fn document_icon(mut self, glyph: &'static Icon) -> Self {
        self.document_icon = Some(glyph);
        self
    }

    /// Shows `— Edited` (`11pt Medium`, `#999999`) inline beside the window title.
    pub fn edited(mut self, edited: bool) -> Self {
        self.edited = edited;
        self
    }

    /// Controls whether the title is shown (also allows `ExpandedToolbar` without title `30+44=74pt`).
    pub fn show_title(mut self, show: bool) -> Self {
        self.show_title_override = Some(show);
        self
    }

    /// Explicitly enables or disables `Scroll Edge Effect - Hard` on the top window header band.
    pub fn scroll_edge_hard(mut self, enabled: bool) -> Self {
        self.scroll_edge_hard = Some(enabled);
        self
    }

    pub fn window_active(mut self, active: bool) -> Self {
        self.window_active = active;
        self
    }

    pub fn traffic_lights(mut self, lights: MacTrafficLights) -> Self {
        self.traffic_lights = Some(lights);
        self
    }

    pub fn hide_traffic_lights(mut self, hide: bool) -> Self {
        self.hide_traffic_lights = hide;
        self
    }

    /// Attaches a leading sidebar slot (e.g. built from `MacSidebar`).
    pub fn sidebar(mut self, sidebar: El) -> Self {
        self.sidebar = Some(sidebar);
        self
    }

    /// Optional sidebar collapse toggle button placed in the trailing slot of the sidebar's
    /// `Sidebars/Window Controls` bar (`4358:9901`, `T1-P1-07`).
    pub fn sidebar_toggle(mut self, toggle_el: El) -> Self {
        self.sidebar_toggle = Some(toggle_el);
        self
    }

    pub fn toolbar(mut self, toolbar: MacToolbar) -> Self {
        self.toolbar = Some(toolbar);
        self
    }

    pub fn toolbar_leading(mut self, el: El) -> Self {
        self.toolbar_leading.push(el);
        self
    }

    pub fn toolbar_center(mut self, el: El) -> Self {
        self.toolbar_center = Some(el);
        self
    }

    pub fn toolbar_trailing(mut self, el: El) -> Self {
        self.toolbar_trailing.push(el);
        self
    }

    pub fn content(mut self, content: El) -> Self {
        self.content = Some(content);
        self
    }

    pub fn size(mut self, width: f32, height: f32) -> Self {
        self.width = Some(width.max(120.0));
        self.height = Some(height.max(80.0));
        self
    }

    /// Wraps the window frame inside `shadow_wrapper(margin, ...)` so isolated floating captures
    /// retain clean `Alpha == 0` outer edges.
    pub fn shadow_headroom(mut self, margin_dip: Option<f32>) -> Self {
        self.shadow_margin = margin_dip;
        self
    }


    pub fn build(self, theme: &MacTheme) -> El {
        let has_sidebar = self.sidebar.is_some();
        let show_title = self.show_title_override.unwrap_or(
            !matches!(self.config, WindowChromeConfig::Default { show_title: false }),
        );
        let (mut top_h, secondary_h) = self.config.bar_heights_dip(has_sidebar);
        if matches!(self.config, WindowChromeConfig::ExpandedToolbar) && !show_title {
            top_h = WINDOW_TITLEBAR_NO_TITLE_H_DIP;
        }
        let compact = matches!(self.config, WindowChromeConfig::UnifiedCompactToolbar);

        let lights_el = if self.hide_traffic_lights {
            None
        } else {
            Some(
                self.traffic_lights
                    .unwrap_or_else(|| MacTrafficLights::new().window_active(self.window_active))
                    .build(theme),
            )
        };

        let lights_inset = if has_sidebar || self.hide_traffic_lights {
            0.0
        } else {
            TRAFFIC_LIGHTS_STANDARD_W_DIP + 16.0
        };

        let header_band = build_chrome_header_band(
            ChromeToolbarCfg {
                config: self.config,
                key: &self.key,
                title: self.title.as_deref(),
                subtitle: self.subtitle.as_deref(),
                document_icon: self.document_icon,
                edited: self.edited,
                has_sidebar,
                window_active: self.window_active,
                show_title,
                compact,
                top_h,
                secondary_h,
                lights_inset,
                scroll_edge_hard: self.scroll_edge_hard,
                top_toolbar: self.toolbar,
                toolbar_leading: self.toolbar_leading,
                toolbar_center: self.toolbar_center,
                toolbar_trailing: self.toolbar_trailing,
            },
            theme,
        );

        let mut main_col = col()
            .key(format!("{}-main", self.key))
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .h_full()
            .min_h(0.0)
            .child(header_band);
        if let Some(content) = self.content {
            main_col = main_col.child(
                col()
                    .key(format!("{}-content", self.key))
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .child(content),
            );
        } else {
            main_col = main_col.child(el().w_full().grow(1.0));
        }

        let inner_body = if let Some(sidebar) = self.sidebar {
            row()
                .w_full()
                .h_full()
                .min_h(0.0)
                .child(sidebar)
                .child(main_col)
        } else {
            main_col
        };

        let shell = mount_traffic_lights_anchor(
            &self.key,
            lights_el,
            self.sidebar_toggle,
            has_sidebar,
            compact,
            top_h,
            el().key(format!("{}-clip", self.key))
                .w_full()
                .h_full()
                .radius(WINDOW_CORNER_RADIUS_DIP)
                .continuous_corners()
                .clip_rounded(WINDOW_CORNER_RADIUS_DIP)
                .child(inner_body),
        );

        wrap_chrome_frame(
            self.key,
            self.width,
            self.height,
            self.window_active,
            self.shadow_margin,
            shell,
            theme,
        )
    }
}

struct ChromeToolbarCfg<'a> {
    config: WindowChromeConfig,
    key: &'a str,
    title: Option<&'a str>,
    subtitle: Option<&'a str>,
    document_icon: Option<&'static Icon>,
    edited: bool,
    has_sidebar: bool,
    window_active: bool,
    show_title: bool,
    compact: bool,
    top_h: f32,
    secondary_h: Option<f32>,
    lights_inset: f32,
    scroll_edge_hard: Option<bool>,
    top_toolbar: Option<MacToolbar>,
    toolbar_leading: Vec<El>,
    toolbar_center: Option<El>,
    toolbar_trailing: Vec<El>,
}

fn populate_toolbar_items(
    mut bar: MacToolbar,
    title: Option<&str>,
    subtitle: Option<&str>,
    allow_title: bool,
    leading: &mut Vec<El>,
    center: &mut Option<El>,
    trailing: &mut Vec<El>,
) -> MacToolbar {
    if allow_title && bar.title.is_none() && bar.center.is_none() {
        if let Some(t) = title {
            bar = bar.title(t.to_owned());
        }
        if let Some(sub) = subtitle {
            bar = bar.subtitle(sub.to_owned());
        }
    }
    for item in std::mem::take(leading) {
        bar = bar.leading(item);
    }
    if let Some(c) = center.take() {
        bar = bar.center(c);
    }
    for item in std::mem::take(trailing) {
        bar = bar.trailing(item);
    }
    bar
}

fn build_chrome_header_band(mut cfg: ChromeToolbarCfg<'_>, theme: &MacTheme) -> El {
    let apply_title_meta = |mut bar: MacToolbar| {
        bar = bar
            .with_sidebar(cfg.has_sidebar)
            .window_active(cfg.window_active)
            .edited(cfg.edited);
        if let Some(doc_ic) = cfg.document_icon {
            bar = bar.document_icon(doc_ic);
        }
        bar
    };

    let top_bar = match cfg.config {
        WindowChromeConfig::Default { show_title: def_title } => {
            let bar = apply_title_meta(
                cfg.top_toolbar
                    .take()
                    .unwrap_or_default()
                    .key(format!("{}-titlebar", cfg.key))
                    .height(cfg.top_h)
                    .leading_inset(cfg.lights_inset)
                    .compact(!cfg.has_sidebar),
            );
            populate_toolbar_items(
                bar,
                cfg.title,
                cfg.subtitle,
                def_title && cfg.show_title,
                &mut cfg.toolbar_leading,
                &mut cfg.toolbar_center,
                &mut cfg.toolbar_trailing,
            )
            .build(theme)
        }
        WindowChromeConfig::UnifiedCompactToolbar | WindowChromeConfig::UnifiedToolbar => {
            let bar = apply_title_meta(
                cfg.top_toolbar
                    .take()
                    .unwrap_or_default()
                    .key(format!("{}-unified-toolbar", cfg.key))
                    .height(cfg.top_h)
                    .leading_inset(cfg.lights_inset)
                    .compact(cfg.compact),
            );
            populate_toolbar_items(
                bar,
                cfg.title,
                cfg.subtitle,
                cfg.show_title,
                &mut cfg.toolbar_leading,
                &mut cfg.toolbar_center,
                &mut cfg.toolbar_trailing,
            )
            .build(theme)
        }
        WindowChromeConfig::ExpandedToolbar => {
            let mut bar = apply_title_meta(
                MacToolbar::new()
                    .key(format!("{}-expanded-titlebar", cfg.key))
                    .height(cfg.top_h)
                    .leading_inset(cfg.lights_inset)
                    .compact(true),
            );
            if cfg.show_title {
                if let Some(t) = cfg.title {
                    bar = bar.title(t.to_owned());
                }
                if let Some(sub) = cfg.subtitle {
                    bar = bar.subtitle(sub.to_owned());
                }
            }
            bar.build(theme)
        }
    };

    // Official `Windows - Composed` (`T1-P2-04`): top-bar bottom `Scroll Edge Effect - Hard`
    // spanning `32pt` (Default), `40/46/52pt` (Unified), or the combined `75pt` Expanded bar.
    let mut header_band = col()
        .key(format!("{}-header-band", cfg.key))
        .w_full()
        .child(top_bar);

    if let Some(sub_h) = cfg.secondary_h {
        let mut second_bar = cfg
            .top_toolbar
            .unwrap_or_default()
            .key(format!("{}-expanded-toolbar", cfg.key))
            .height(sub_h)
            .window_active(cfg.window_active)
            .compact(false);
        for item in cfg.toolbar_leading {
            second_bar = second_bar.leading(item);
        }
        if let Some(c) = cfg.toolbar_center {
            second_bar = second_bar.center(c);
        }
        for item in cfg.toolbar_trailing {
            second_bar = second_bar.trailing(item);
        }
        header_band = header_band.child(second_bar.build(theme));
    }

    let use_hard_edge = cfg.scroll_edge_hard.unwrap_or(cfg.show_title);
    if use_hard_edge {
        apply_scroll_edge_hard(header_band, true, theme)
    } else {
        let hairline = theme.hairline_dip();
        let header_divider = if theme.dark {
            Color::WHITE.alpha(0.08)
        } else {
            Color::BLACK.alpha(0.05)
        };
        header_band.border_sides([0.0, 0.0, hairline, 0.0], header_divider)
    }
}

fn mount_traffic_lights_anchor(
    key: &str,
    lights_el: Option<El>,
    sidebar_toggle: Option<El>,
    has_sidebar: bool,
    compact: bool,
    top_h: f32,
    shell: El,
) -> El {
    let Some(lights) = lights_el else {
        return shell;
    };
    // Official `Sidebars/Window Controls` (`4358:9901`, `T1-P1-07`):
    // Compact sidebar = `12pt` left inset; Default/Unified sidebar = `19pt` left inset;
    // no-sidebar = `16pt` left inset.
    let lights_x = if has_sidebar {
        if compact { 12.0 } else { 19.0 }
    } else {
        16.0
    };
    let lights_y = ((top_h - TRAFFIC_LIGHTS_STANDARD_H_DIP) * 0.5).max(6.0);
    let mut lights_bar = row()
        .key(format!("{key}-lights-anchor"))
        .absolute(lights_x, lights_y)
        .gap(8.0)
        .center_y()
        .child(lights);
    if let Some(toggle) = sidebar_toggle {
        lights_bar = lights_bar.child(toggle);
    }
    shell.child(lights_bar)
}

fn wrap_chrome_frame(
    key: String,
    width: Option<f32>,
    height: Option<f32>,
    window_active: bool,
    shadow_margin: Option<f32>,
    shell: El,
    theme: &MacTheme,
) -> El {
    // Official `Window BG` (`683:16442`, `T1-P0-07`):
    // - Dark (`683:16443` / `4376:59033`): uniform `1.0pt` INSIDE `#FFFFFF@0.20`.
    // - Light (`585:3372` / `4376:59034`): ZERO white inner border! (Accessible border only
    //   under `high_contrast || reduce_transparency`).
    let mut frame = el()
        .key(key)
        .radius(WINDOW_CORNER_RADIUS_DIP)
        .continuous_corners()
        .fill(theme.window_bg())
        .child(shell);

    if theme.dark {
        let stroke_a = if theme.high_contrast { 0.36 } else { 0.20 };
        frame = frame.border(1.0, Color::WHITE.alpha(stroke_a));
    } else if theme.high_contrast || theme.reduce_transparency {
        frame = frame.border(
            theme.hairline_dip(),
            Color::BLACK.alpha(if theme.high_contrast { 0.30 } else { 0.16 }),
        );
    }

    frame = match width {
        Some(w) => frame.w(w),
        None => frame.w_full(),
    };
    frame = match height {
        Some(h) => frame.h(h),
        None => frame.h_full(),
    };

    // Official `Window BG` elevation (`T1-P0-07`):
    // Active = `WindowActive` (`(0,18) r=54 #000@0.57/0.30` + `(0,0) r=1 #000@0.80`),
    // Inactive = `WindowInactive` (`(0,7) r=21 #000@0.35/0.20` + `(0,0) r=1 #000@0.80`).
    let elevation = if window_active {
        ShadowElevation::WindowActive
    } else {
        ShadowElevation::WindowInactive
    };
    let shadowed = apply_elevation_shadow_level(frame, theme, elevation);
    match shadow_margin {
        Some(margin) => shadow_wrapper(margin, shadowed),
        None => shadowed,
    }
}

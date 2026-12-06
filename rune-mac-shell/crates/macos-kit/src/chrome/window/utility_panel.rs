use rune::{Color, El, Icon, Tx, col, el, icon, row, text};

use crate::icons::MacIcon;
use crate::materials::{ShadowElevation, apply_elevation_shadow_level, shadow_wrapper};
use crate::theme::MacTheme;
use crate::tokens::sizes::{
    UTILITY_PANEL_CORNER_RADIUS_DIP, UTILITY_TAB_BAR_H_DIP, UTILITY_TAB_BAR_W_DIP,
};
use crate::tokens::typography::{MacTextRole, MacTypography};

use super::traffic_lights::{MacTrafficLights, TrafficLightSize};

type Apply = Box<dyn FnOnce(El) -> El>;

/// Official macOS 27 `Utility Panel` Title Bar height (`4374:54814` / `4363:18663`: `18.0pt`).
pub const UTILITY_PANEL_TITLEBAR_H_DIP: f32 = 18.0;


/// Independent icon toggle item width (`28.0 DIP`) inside the flat Utility Panel 5-Tab header.
pub const UTILITY_TAB_CHIP_W_DIP: f32 = 28.0;

/// Independent icon toggle item height (`24.0 DIP`) inside the flat Utility Panel 5-Tab header.
pub const UTILITY_TAB_CHIP_H_DIP: f32 = 24.0;

/// Active tab highlight chip corner radius (`6.0 DIP`) inside the flat Utility Panel header.
pub const UTILITY_TAB_CHIP_RADIUS_DIP: f32 = 6.0;

/// Crisp vector glyph size (`14.0 DIP`) inside each `28×24 DIP` Utility Panel tab item.
pub const UTILITY_TAB_ICON_SIZE_DIP: f32 = 14.0;


/// One icon tab inside [`MacUtilityPanelTabBar`].
pub struct MacUtilityPanelTab {
    pub key: String,
    pub glyph: &'static Icon,
    pub label: String,
    pub selected: bool,
    pub disabled: bool,
    actions: Vec<Apply>,
}

impl MacUtilityPanelTab {
    pub fn new(
        key: impl Into<String>,
        glyph: &'static Icon,
        label: impl Into<String>,
    ) -> Self {
        Self {
            key: key.into(),
            glyph,
            label: label.into(),
            selected: false,
            disabled: false,
            actions: Vec::new(),
        }
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_press<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.actions.push(Box::new(move |e: El| e.on_press(f)));
        self
    }

    pub fn on_press_tx<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.actions.push(Box::new(move |e: El| e.on_press_tx(f)));
        self
    }
}

/// macOS 27.0.2 Utility Panel Tab Bar (`204:9979`: `220×30`, 5 × `44×30` icon tabs with `24×24`
/// icons and `r = 9.0pt` `Liquid Glass - Small` selected pill `4358:16980`).
pub struct MacUtilityPanelTabBar {
    key: String,
    width: f32,
    window_active: bool,
    tabs: Vec<MacUtilityPanelTab>,
}

impl Default for MacUtilityPanelTabBar {
    fn default() -> Self {
        Self::new()
    }
}

impl MacUtilityPanelTabBar {
    pub fn new() -> Self {
        Self {
            key: "utility-tab-bar".into(),
            width: UTILITY_TAB_BAR_W_DIP,
            window_active: true,
            tabs: Vec::new(),
        }
    }

    /// Creates the official 5-tab `Utility Panel Tab Bar` (`204:9979`, `5 × 44 = 220pt`) with
    /// `selected_index` active.
    pub fn five_default_tabs(selected_index: usize) -> Self {
        let presets: [(&str, &'static Icon, &str); 5] = [
            ("util-tab-0", &MacIcon::DOC, "File"),
            ("util-tab-1", &MacIcon::INFO_CIRCLE, "Quick Help"),
            ("util-tab-2", &MacIcon::SLIDERS_HORIZONTAL, "Attributes"),
            ("util-tab-3", &MacIcon::SIDEBAR_LEFT, "Size"),
            ("util-tab-4", &MacIcon::GEAR, "Connections"),
        ];
        let mut bar = Self::new();
        for (i, (k, ic, lbl)) in presets.into_iter().enumerate() {
            bar = bar.tab(MacUtilityPanelTab::new(k, ic, lbl).selected(i == selected_index));
        }
        bar
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = key.into();
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = width.max(UTILITY_TAB_CHIP_W_DIP);
        self
    }

    pub fn window_active(mut self, active: bool) -> Self {
        self.window_active = active;
        self
    }

    pub fn tab(mut self, tab: MacUtilityPanelTab) -> Self {
        self.tabs.push(tab);
        self
    }

    pub fn tabs(mut self, tabs: impl IntoIterator<Item = MacUtilityPanelTab>) -> Self {
        self.tabs.extend(tabs);
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let palette = theme.palette();
        let accent = theme.accent_color();
        // Native macOS flat inspector tab bar (Module 1.2):
        // Zero outer glass container wrapping all 5 tabs — 5 independent `28×24 DIP` icon toggle
        // items where ONLY the active tab renders a `6 DIP` rounded light-gray / accent chip.
        let chip_radius = UTILITY_TAB_CHIP_RADIUS_DIP;
        let active_chip_fill = if !self.window_active {
            if theme.dark {
                Color::WHITE.alpha(0.08)
            } else {
                Color::BLACK.alpha(0.05)
            }
        } else if theme.high_contrast {
            accent.alpha(if theme.dark { 0.28 } else { 0.20 })
        } else if theme.dark {
            Color::WHITE.alpha(0.14)
        } else {
            Color::BLACK.alpha(0.08)
        };

        let mut bar = row()
            .key(self.key)
            .role("tablist")
            .w(self.width)
            .h(UTILITY_TAB_BAR_H_DIP)
            .gap(10.0)
            .center_y()
            .justify_center()
            .no_window_drag();

        for tab in self.tabs {
            let fg = if tab.disabled {
                palette.label_tertiary
            } else if tab.selected && self.window_active {
                accent
            } else {
                palette.label_secondary
            };
            let mut item = row()
                .key(tab.key)
                .role("tab")
                .label(tab.label)
                .size(UTILITY_TAB_CHIP_W_DIP, UTILITY_TAB_CHIP_H_DIP)
                .center()
                .radius(chip_radius)
                .continuous_corners()
                .focus_selected(tab.selected)
                .child(icon(tab.glyph, UTILITY_TAB_ICON_SIZE_DIP).color(fg).a11y_hidden());

            if tab.selected {
                item = item.fill(active_chip_fill);
            }
            if !tab.disabled && !tab.actions.is_empty() {
                if !tab.selected {
                    item = item.hover(palette.fill_quaternary);
                }
                item = item.hit();
                for act in tab.actions {
                    item = act(item);
                }
            } else if tab.disabled {
                item = item.dim(0.6);
            }
            bar = bar.child(item);
        }

        bar
    }
}

/// macOS 27.0.2 Utility Panel (`4374:54811`, `T1-P0-08`, `T1-P2-03`):
/// - Opaque `Window Background` (`#1E1E1E` Dark / `#FFFFFF` Light — NOT translucent `Thick`!),
/// - `r = 15.0pt`, `ShadowElevation::UtilityPanel` (`(0, 5) r=20 #000@0.30`),
/// - `18.0pt` title bar with `13pt Bold` centered title + Dark-aware `44×10` Utility traffic lights,
/// - Optional [`MacUtilityPanelTabBar`] (`220×30`, 5 × `24×24` tabs, `r=9` `Liquid Glass - Small`).
pub struct MacUtilityPanel {
    key: String,
    title: String,
    title_icon: Option<&'static Icon>,
    window_active: bool,
    traffic_lights: Option<MacTrafficLights>,
    tab_bar: Option<El>,
    content: Option<El>,
    width: f32,
    height: Option<f32>,
    shadow_margin: Option<f32>,
}

impl MacUtilityPanel {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            key: "mac-utility-panel".into(),
            title: title.into(),
            title_icon: None,
            window_active: true,
            traffic_lights: None,
            tab_bar: None,
            content: None,
            width: 300.0,
            height: None,
            shadow_margin: None,
        }
    }

    /// Optional leading vector icon next to the centered Utility Panel title (`13pt`, `label_primary`).
    pub fn title_icon(mut self, icon: &'static Icon) -> Self {
        self.title_icon = Some(icon);
        self
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = key.into();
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

    pub fn tab_bar(mut self, bar: MacUtilityPanelTabBar, theme: &MacTheme) -> Self {
        self.tab_bar = Some(bar.window_active(self.window_active).build(theme));
        self
    }

    pub fn tab_bar_el(mut self, el: El) -> Self {
        self.tab_bar = Some(el);
        self
    }

    pub fn content(mut self, el: El) -> Self {
        self.content = Some(el);
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = width.max(160.0);
        self
    }

    pub fn size(mut self, width: f32, height: f32) -> Self {
        self.width = width.max(160.0);
        self.height = Some(height.max(80.0));
        self
    }

    pub fn shadow_headroom(mut self, margin_dip: Option<f32>) -> Self {
        self.shadow_margin = margin_dip;
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let palette = theme.palette();
        let hairline = theme.hairline_dip();
        // Anchors Dark mode to Dark Active `Window Controls/Utility` (`4365:36405`, fixing `T1-P2-03`).
        let lights = self
            .traffic_lights
            .unwrap_or_else(|| {
                MacTrafficLights::new()
                    .size(TrafficLightSize::Utility)
                    .window_active(self.window_active)
            })
            .build(theme);

        // Official `Window Titles/Utility Panel` (`650:5930`, `T1-P0-08`):
        // `gap = 3.0`, `13pt Bold` icon (`label_primary`) + `13pt Bold` title (`label_primary`).
        let title_ink = if self.window_active {
            palette.label_primary
        } else {
            palette.label_secondary
        };
        let mut title_cluster = row().center_y().gap(3.0);
        if let Some(ti) = self.title_icon {
            title_cluster = title_cluster.child(icon(ti, 13.0).color(title_ink).a11y_hidden());
        }
        title_cluster = title_cluster.child(
            text(self.title)
                .font(MacTypography::single_line(MacTextRole::Headline, false))
                .color(title_ink)
                .truncate(),
        );

        // Official `Title Bar` (`4374:54814` / `4363:18663`, `T1-P0-08`): exact `18.0pt` height,
        // `pad = [0, 5, 0, 5]`, left `44×10` utility lights, centered `13pt Bold` title.
        let title_bar = row()
            .key(format!("{}-titlebar", self.key))
            .w_full()
            .h(UTILITY_PANEL_TITLEBAR_H_DIP)
            .px(5.0)
            .center_y()
            .window_drag()
            .child(
                row()
                    .key(format!("{}-title-center", self.key))
                    .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                    .center()
                    .px(52.0)
                    .child(title_cluster),
            )
            .child(lights);

        // Native flat inspector header (`Module 1.2`): zero outer glass pill around the 5 tabs,
        // terminated by a crisp `1px, alpha 0.08` bottom divider hairline.
        let divider = if theme.high_contrast {
            if theme.dark {
                Color::WHITE.alpha(0.24)
            } else {
                Color::BLACK.alpha(0.20)
            }
        } else if theme.dark {
            Color::WHITE.alpha(0.08)
        } else {
            Color::BLACK.alpha(0.08)
        };
        let mut header_frame = col()
            .key(format!("{}-header", self.key))
            .w_full()
            .pt(7.0)
            .px(7.0)
            .pb(4.0)
            .gap(4.0)
            .border_sides([0.0, 0.0, hairline, 0.0], divider)
            .child(title_bar);

        if let Some(tab_bar) = self.tab_bar {
            header_frame = header_frame.child(row().w_full().center().child(tab_bar));
        }

        let mut inner = col()
            .w_full()
            .h_full()
            .radius(UTILITY_PANEL_CORNER_RADIUS_DIP)
            .continuous_corners()
            .clip_rounded(UTILITY_PANEL_CORNER_RADIUS_DIP)
            .child(header_frame);

        if let Some(content) = self.content {
            inner = inner.child(
                col()
                    .key(format!("{}-content", self.key))
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .padding(12.0)
                    .child(content),
            );
        }

        // Official `Utility Panel` (`4374:54812` / `585:3375`, `T1-P0-08`):
        // OPAQUE `Window Background` (NOT translucent `MaterialThickness::Thick`), zero blur,
        // zero stroke in normal mode, `ShadowElevation::UtilityPanel` (`(0, 5) r=20 #000@0.30`).
        // Keep `.clip_rounded` strictly on `inner` so outer elevation shadow stays unclipped.
        let mut panel = el()
            .key(self.key)
            .w(self.width)
            .radius(UTILITY_PANEL_CORNER_RADIUS_DIP)
            .continuous_corners()
            .fill(theme.window_bg())
            .child(inner);
        if let Some(h) = self.height {
            panel = panel.h(h);
        }
        if theme.high_contrast {
            let hc_border = if theme.dark {
                Color::WHITE.alpha(0.32)
            } else {
                Color::BLACK.alpha(0.28)
            };
            panel = panel.border(hairline, hc_border);
        }

        let shadowed = apply_elevation_shadow_level(panel, theme, ShadowElevation::UtilityPanel);
        match self.shadow_margin {
            Some(margin) => shadow_wrapper(margin, shadowed),
            None => shadowed,
        }
    }
}

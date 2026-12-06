use rune::{Color, El, Icon, Shadow, TextStyle, col, el, icon, row, text};

use crate::materials::apply_liquid_glass_with_spec;
use crate::theme::MacTheme;
use crate::tokens::colors::srgb_hex;
use crate::tokens::glass::GlassTier;
use crate::tokens::sizes::{
    CAPSULE_RADIUS_DIP, TOOLBAR_BUTTON_SIZE_DIP, TOOLBAR_BUTTON_SIZE_XL_DIP,
    WINDOW_TOOLBAR_EXPANDED_BAR_H_DIP, WINDOW_TOOLBAR_UNIFIED_COMPACT_H_DIP,
};
use crate::tokens::typography::{FONT_WEIGHT_BOLD, FONT_WEIGHT_MEDIUM};

use super::toolbar_controls::{TOOLBAR_ISLAND_GAP_DIP, TOOLBAR_ISLAND_SIZE_DIP};

enum ToolbarGroupEntry {
    Item(El),
    Separator,
}

/// Floating Liquid Glass pill group (`GlassTier::Small`, `r = 1000`) inside [`MacToolbar`]
/// strictly for tightly logically coupled pairs/groups (such as `< | >` Back/Forward or compact
/// View Mode switchers).
///
/// Heights: `24.0pt` (`compact(true)`), `28.0pt` (`island_height()`, matching standalone `28×28`
/// circular islands), or `36.0pt` (`compact(false)` XL).
pub struct MacToolbarGroup {
    key: Option<String>,
    items: Vec<ToolbarGroupEntry>,
    compact: bool,
    height_override: Option<f32>,
    glass: bool,
    window_active: bool,
}

impl Default for MacToolbarGroup {
    fn default() -> Self {
        Self::new()
    }
}

impl MacToolbarGroup {
    pub fn new() -> Self {
        Self {
            key: None,
            items: Vec::new(),
            compact: false,
            height_override: None,
            glass: true,
            window_active: true,
        }
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn item(mut self, el: El) -> Self {
        self.items.push(ToolbarGroupEntry::Item(el));
        self
    }

    pub fn items(mut self, items: impl IntoIterator<Item = El>) -> Self {
        self.items
            .extend(items.into_iter().map(ToolbarGroupEntry::Item));
        self
    }

    /// Inserts a subtle vertical separator hairline between coupled buttons inside the capsule.
    pub fn separator(mut self) -> Self {
        self.items.push(ToolbarGroupEntry::Separator);
        self
    }

    pub fn compact(mut self, compact: bool) -> Self {
        self.compact = compact;
        self
    }

    /// Sets an explicit capsule height in DIPs (e.g. `28.0 DIP` to match circular toolbar islands).
    pub fn height(mut self, height_dip: f32) -> Self {
        if height_dip.is_finite() && height_dip >= 20.0 {
            self.height_override = Some(height_dip);
        }
        self
    }

    /// Matches the `28.0 DIP` WWDC25 circular toolbar island height (`TOOLBAR_ISLAND_SIZE_DIP`).
    pub fn island_height(mut self) -> Self {
        self.height_override = Some(TOOLBAR_ISLAND_SIZE_DIP);
        self
    }

    /// Enables or disables the floating Liquid Glass capsule backdrop around the group.
    pub fn glass(mut self, glass: bool) -> Self {
        self.glass = glass;
        self
    }

    /// Reflects parent window active state (`SmallInactive` zero-refraction matte when inactive).
    pub fn window_active(mut self, active: bool) -> Self {
        self.window_active = active;
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        // Official `647:1886` (`T1-P1-04`): Medium/Compact = `24.0pt` (`pad = 2.0`),
        // Island = `28.0pt` (`pad = 2.0`), Unified/XL = `36.0pt` (`pad = 4.0`).
        let h = self.height_override.unwrap_or(if self.compact {
            TOOLBAR_BUTTON_SIZE_DIP
        } else {
            TOOLBAR_BUTTON_SIZE_XL_DIP
        });
        let px = if h <= TOOLBAR_ISLAND_SIZE_DIP + 0.5 {
            2.0
        } else {
            4.0
        };
        let sep_h = if h <= 30.0 { 14.0 } else { 18.0 };
        let sep_color = if theme.dark {
            Color::WHITE.alpha(0.16)
        } else {
            Color::BLACK.alpha(0.12)
        };
        let hairline = theme.hairline_dip();
        let built_items = self.items.into_iter().map(|entry| match entry {
            ToolbarGroupEntry::Item(el_item) => el_item,
            ToolbarGroupEntry::Separator => row()
                .size(3.0, sep_h)
                .px(1.0)
                .center()
                .a11y_hidden()
                .child(el().size(hairline, sep_h).fill(sep_color)),
        });
        let gap = 2.0;
        let mut r = row()
            .h(h)
            .px(px)
            .gap(gap)
            .center_y()
            .no_window_drag()
            .children(built_items);
        if let Some(k) = self.key {
            r = r.key(k);
        }
        if !self.glass {
            return r;
        }
        if !self.window_active {
            // Official `Liquid Glass - Small Active=False` (`4363:8237..8250`).
            return apply_liquid_glass_with_spec(
                r,
                theme,
                GlassTier::SmallInactive,
                100.0,
                None,
                1.0,
            );
        }
        let glass = apply_liquid_glass_with_spec(
            r,
            theme,
            GlassTier::Small,
            CAPSULE_RADIUS_DIP,
            None,
            1.0,
        );
        if theme.reduce_transparency {
            glass
        } else {
            glass.box_shadow(Shadow::core_animation(
                0.0,
                8.0,
                7.5,
                Color::BLACK.alpha(if theme.dark { 0.08 } else { 0.04 }),
            ))
        }
    }
}

/// Composable macOS 27.0.2 Toolbar band supporting left-aligned `Window Titles/Window`
/// (`13pt Bold` without sidebar, `15pt Bold` with sidebar, `11pt Medium` subtitle & `— Edited`,
/// leading document icon) and Liquid Glass pill groups.
pub struct MacToolbar {
    key: String,
    leading: Vec<El>,
    pub(super) center: Option<El>,
    pub(super) title: Option<String>,
    subtitle: Option<String>,
    document_icon: Option<&'static Icon>,
    edited: bool,
    with_sidebar: bool,
    window_active: bool,
    trailing: Vec<El>,
    height: f32,
    leading_inset: f32,
    trailing_inset: f32,
    drag_window: bool,
    compact: bool,
}

impl Default for MacToolbar {
    fn default() -> Self {
        Self::new()
    }
}

impl MacToolbar {
    pub fn new() -> Self {
        Self {
            key: "mac-toolbar".into(),
            leading: Vec::new(),
            center: None,
            title: None,
            subtitle: None,
            document_icon: None,
            edited: false,
            with_sidebar: false,
            window_active: true,
            trailing: Vec::new(),
            height: WINDOW_TOOLBAR_EXPANDED_BAR_H_DIP,
            leading_inset: 0.0,
            trailing_inset: 0.0,
            drag_window: true,
            compact: false,
        }
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = key.into();
        self
    }

    pub fn leading(mut self, el: El) -> Self {
        self.leading.push(el);
        self
    }

    pub fn leading_group(mut self, group: MacToolbarGroup, theme: &MacTheme) -> Self {
        self.leading.push(group.compact(self.compact).build(theme));
        self
    }

    pub fn center(mut self, el: El) -> Self {
        self.center = Some(el);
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

    /// Optional leading `15pt` document symbol before the window title (`4358:16748`, `T1-P1-03`).
    pub fn document_icon(mut self, glyph: &'static Icon) -> Self {
        self.document_icon = Some(glyph);
        self
    }

    /// Displays macOS `— Edited` (`11pt Medium`, `#999999`) inline after the window title (`T1-P1-03`).
    pub fn edited(mut self, edited: bool) -> Self {
        self.edited = edited;
        self
    }

    /// Enables `With Sidebar = True` title sizing (`15pt Bold` vs `13pt Bold`, `4358:16749`).
    pub fn with_sidebar(mut self, with_sidebar: bool) -> Self {
        self.with_sidebar = with_sidebar;
        self
    }

    pub fn window_active(mut self, active: bool) -> Self {
        self.window_active = active;
        self
    }

    pub fn trailing(mut self, el: El) -> Self {
        self.trailing.push(el);
        self
    }

    pub fn trailing_group(mut self, group: MacToolbarGroup, theme: &MacTheme) -> Self {
        self.trailing.push(group.compact(self.compact).build(theme));
        self
    }

    pub fn height(mut self, height: f32) -> Self {
        self.height = height.max(24.0);
        self
    }

    pub fn leading_inset(mut self, inset: f32) -> Self {
        self.leading_inset = inset.max(0.0);
        self
    }

    pub fn trailing_inset(mut self, inset: f32) -> Self {
        self.trailing_inset = inset.max(0.0);
        self
    }

    pub fn drag_window(mut self, drag: bool) -> Self {
        self.drag_window = drag;
        self
    }

    pub fn compact(mut self, compact: bool) -> Self {
        self.compact = compact;
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let palette = theme.palette();
        let base_pad = if self.height >= WINDOW_TOOLBAR_UNIFIED_COMPACT_H_DIP {
            18.0
        } else {
            8.0
        };
        let pl = base_pad + self.leading_inset;
        let pr = 8.0 + self.trailing_inset;
        let mut band = row()
            .key(self.key.clone())
            .role("toolbar")
            .w_full()
            .h(self.height)
            .pl(pl)
            .pr(pr)
            .gap(10.0)
            .center_y();
        if self.drag_window {
            band = band.window_drag();
        }

        // Official `Window Titles/Window` (`4358:16748`, `T1-P1-03`):
        // - Left-aligned (`items_start()`), NOT centered!
        // - `With Sidebar=True`: `15pt Bold (700) lh=15`; `With Sidebar=False`: `13pt Bold (700) lh=15`.
        // - `Subtitle` & `— Edited`: `11pt Medium (510) lh=13`, `#999999` (or `label_secondary` IC).
        let title_ink = if self.window_active {
            palette.label_primary
        } else {
            palette.label_secondary
        };
        let sub_ink = if theme.high_contrast {
            palette.label_secondary
        } else {
            srgb_hex(0x999999, if self.window_active { 1.0 } else { 0.70 })
        };

        if let Some(custom_center) = self.center {
            return band
                .child(
                    row()
                        .key(format!("{}-leading", self.key))
                        .grow(1.0)
                        .justify_start()
                        .gap(TOOLBAR_ISLAND_GAP_DIP)
                        .center_y()
                        .children(self.leading),
                )
                .child(
                    row()
                        .key(format!("{}-center", self.key))
                        .shrink()
                        .min_w(0.0)
                        .px(8.0)
                        .center()
                        .child(custom_center),
                )
                .child(
                    row()
                        .key(format!("{}-trailing", self.key))
                        .grow(1.0)
                        .justify_end()
                        .gap(TOOLBAR_ISLAND_GAP_DIP)
                        .center_y()
                        .children(self.trailing),
                );
        }

        let title_block = self.title.map(|title| {
            let title_pt = if self.with_sidebar { 15.0 } else { 13.0 };
            let title_style = TextStyle::new(title_pt, FONT_WEIGHT_BOLD).lh(15.0);
            let sub_style = TextStyle::new(11.0, FONT_WEIGHT_MEDIUM).lh(13.0);

            let mut title_line = row().center_y().gap(3.0).shrink().min_w(0.0).child(
                text(title)
                    .font(title_style)
                    .color(title_ink)
                    .truncate()
                    .shrink(),
            );
            if self.edited {
                title_line = title_line.child(
                    text(theme.tr("— Edited", "— 已编辑"))
                        .font(sub_style)
                        .color(sub_ink),
                );
            }

            let mut stack = col().items_start().shrink().min_w(0.0).gap(2.0).child(title_line);
            if let Some(sub) = self.subtitle {
                stack = stack.child(
                    text(sub)
                        .font(sub_style)
                        .color(sub_ink)
                        .truncate()
                        .shrink(),
                );
            }

            let mut cluster = row()
                .key(format!("{}-center", self.key))
                .items_center()
                .gap(3.0)
                .shrink()
                .min_w(0.0);
            if let Some(doc_ic) = self.document_icon {
                cluster = cluster.child(icon(doc_ic, 15.0).color(title_ink).a11y_hidden());
            }
            cluster.child(stack)
        });

        let mut leading_cluster = row()
            .key(format!("{}-leading", self.key))
            .gap(TOOLBAR_ISLAND_GAP_DIP)
            .center_y()
            .shrink()
            .min_w(0.0)
            .children(self.leading);
        if let Some(tb) = title_block {
            leading_cluster = leading_cluster.child(tb);
        }

        band.child(leading_cluster)
            .child(el().grow(1.0).a11y_hidden())
            .child(
                row()
                    .key(format!("{}-trailing", self.key))
                    .gap(TOOLBAR_ISLAND_GAP_DIP)
                    .center_y()
                    .children(self.trailing),
            )
    }
}

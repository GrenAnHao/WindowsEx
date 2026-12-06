//! [`MacMenu`], [`MacMenuEntry`], [`MacMenuHeader`], and [`MacMenuSeparator`] builders.

use rune::{Align, Color, El, Side, TextStyle, Transition, col, el, row, text};

use crate::materials::{apply_density_glass, apply_elevation_shadow, shadow_wrapper};
use crate::overlay_host::menu_overlay_transition;
use crate::theme::MacTheme;
use crate::tokens::typography::FONT_WEIGHT_BOLD;
use crate::tokens::{
    FloatingElevation, MENU_CORNER_RADIUS_DIP, MENU_FONT_SIZE, MENU_HEADER_INSET_BOTTOM,
    MENU_HEADER_INSET_LEFT, MENU_HEADER_INSET_TOP, MENU_PAD_X_DIP, MENU_PAD_Y_DIP,
    MENU_SEPARATOR_SLOT_H_DIP, OpticalDensityTier, WINDOW_SHADOW_MARGIN_DIP,
};

use super::interaction::MenuConfirmFlashState;
use super::item::{MENU_CHECK_COLUMN_W_DIP, MENU_ROW_PAD_X_DIP, MacMenuItem};

pub(super) const MENU_MIN_WIDTH_DIP: f32 = 196.0;
pub(super) const MENU_MAX_WIDTH_DIP: f32 = 320.0;
/// Concentric horizontal outer padding (`r_outer 12 = r_item 8 + pad 5`, error `1.0pt <= 1.0`).
const MENU_OUTER_PAD_X_DIP: f32 = 5.0;
/// Official macOS 27 separator horizontal outward bleed (`4353:3151`: `-1.333pt` each side).
const MENU_SEPARATOR_BLEED_DIP: f32 = 1.333;

/// Official macOS 27 submenu horizontal overlap (`-5.0pt` onto parent menu trailing edge).
pub const MENU_SUBMENU_OVERLAP_X_DIP: f32 = -5.0;

/// Section header label inside [`MacMenu`] (`4353:3147`, `T3-P1-13`: `Menu/Font Size` Bold `700`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MacMenuHeader {
    label: String,
}

impl MacMenuHeader {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
        }
    }

    pub fn build(self, theme: &MacTheme) -> El {
        self.build_with_gutter(theme, false)
    }

    fn build_with_gutter(self, theme: &MacTheme, has_check_column: bool) -> El {
        let sz = theme.control_size;
        let palette = theme.palette();
        let top = MENU_HEADER_INSET_TOP.for_size(sz);
        let bottom = MENU_HEADER_INSET_BOTTOM.for_size(sz);
        // Official `Headers` (`4353:3147`, `T3-P1-13`): `Menu/Font Size` (`10/11/13`) `SF Pro Bold (700)`,
        // color `Labels - Vibrant/Secondary` (or `label_secondary` under accessibility modes).
        let font_pt = MENU_FONT_SIZE.for_size(sz);
        let style = TextStyle::new(font_pt, FONT_WEIGHT_BOLD);
        let left = if has_check_column {
            (MENU_HEADER_INSET_LEFT.for_size(sz) - MENU_OUTER_PAD_X_DIP)
                .max(MENU_ROW_PAD_X_DIP + MENU_CHECK_COLUMN_W_DIP + 6.0)
        } else {
            MENU_ROW_PAD_X_DIP
        };
        let header_color = if theme.reduce_transparency || theme.high_contrast {
            palette.label_secondary
        } else {
            palette.label_vibrant_secondary
        };

        row()
            .w_full()
            .pt(top)
            .pb(bottom)
            .pl(left)
            .pr(MENU_ROW_PAD_X_DIP)
            .center_y()
            .child(text(self.label).font(style).color(header_color).truncate())
    }
}

/// Horizontal hairline divider slot inside [`MacMenu`] (`4353:3151`, `T3-P1-15`: `11.0pt` slot,
/// centered `1.0pt` bar, `-1.333pt` horizontal outward bleed).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MacMenuSeparator;

impl MacMenuSeparator {
    pub const fn new() -> Self {
        Self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let palette = theme.palette();
        let line_color = if theme.high_contrast {
            palette.label_tertiary
        } else if theme.dark {
            Color::WHITE.alpha(0.12)
        } else {
            Color::BLACK.alpha(0.10)
        };
        let px = (MENU_ROW_PAD_X_DIP - MENU_SEPARATOR_BLEED_DIP).max(0.0);
        row()
            .role("separator")
            .w_full()
            .h(MENU_SEPARATOR_SLOT_H_DIP)
            .px(px)
            .center_y()
            .child(el().w_full().h(1.0).fill(line_color))
    }
}

/// Entry inside a [`MacMenu`].
pub enum MacMenuEntry {
    Item(MacMenuItem),
    Header(MacMenuHeader),
    Separator(MacMenuSeparator),
}

impl MacMenuEntry {
    pub fn item(item: MacMenuItem) -> Self {
        Self::Item(item)
    }

    pub fn header(label: impl Into<String>) -> Self {
        Self::Header(MacMenuHeader::new(label))
    }

    pub fn separator() -> Self {
        Self::Separator(MacMenuSeparator::new())
    }
}

/// macOS 27.0.2 Liquid Glass dropdown / context menu (`GlassTier::Menu`, concentric `12/8` radii,
/// `r=48` `FloatingElevation::MenuPopover` shadow with `72 DIP` default wrapper headroom, and
/// compact-margin auto-adaptation for `36 DIP` floating windows).
pub struct MacMenu {
    key: Option<String>,
    item_key_prefix: Option<String>,
    entries: Vec<MacMenuEntry>,
    min_width: f32,
    max_width: f32,
    width: Option<f32>,
    option_alt_held: bool,
    reserve_check_gutter: bool,
    open_submenu_id: Option<String>,
    elevation: Option<FloatingElevation>,
    shadow_margin: f32,
    confirm_flash: Option<MenuConfirmFlashState>,
    animated: bool,
}

impl Default for MacMenu {
    fn default() -> Self {
        Self::new()
    }
}

impl MacMenu {
    pub fn new() -> Self {
        Self {
            key: None,
            item_key_prefix: None,
            entries: Vec::new(),
            min_width: MENU_MIN_WIDTH_DIP,
            max_width: MENU_MAX_WIDTH_DIP,
            width: None,
            option_alt_held: false,
            reserve_check_gutter: false,
            open_submenu_id: None,
            elevation: None,
            shadow_margin: WINDOW_SHADOW_MARGIN_DIP,
            confirm_flash: None,
            animated: false,
        }
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// Namespaces per-item element keys (`"{prefix}-item-{id}"`) so multiple concurrent menus
    /// (e.g. a floating popup menu and an inline preview menu) never collide on identical item ids.
    pub fn item_key_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.item_key_prefix = Some(prefix.into());
        self
    }

    pub fn entry(mut self, entry: MacMenuEntry) -> Self {
        self.entries.push(entry);
        self
    }

    pub fn entries(mut self, entries: impl IntoIterator<Item = MacMenuEntry>) -> Self {
        self.entries.extend(entries);
        self
    }

    pub fn item(self, item: MacMenuItem) -> Self {
        self.entry(MacMenuEntry::Item(item))
    }

    pub fn header(self, label: impl Into<String>) -> Self {
        self.entry(MacMenuEntry::header(label))
    }

    pub fn separator(self) -> Self {
        self.entry(MacMenuEntry::separator())
    }

    pub fn min_width(mut self, min_w: f32) -> Self {
        if min_w.is_finite() && min_w > 0.0 {
            self.min_width = min_w;
        }
        self
    }

    pub fn max_width(mut self, max_w: f32) -> Self {
        if max_w.is_finite() && max_w > 0.0 {
            self.max_width = max_w;
        }
        self
    }

    pub fn width(mut self, w: f32) -> Self {
        if w.is_finite() && w > 0.0 {
            self.width = Some(w);
        }
        self
    }

    /// Toggles `Option/Alt` alternate labels, shortcuts, and destructive states across all items.
    pub fn option_alt_held(mut self, held: bool) -> Self {
        self.option_alt_held = held;
        self
    }

    /// Overrides the elevation shadow tier (`FloatingElevation::MenuPopover` by default).
    pub fn elevation(mut self, elevation: FloatingElevation) -> Self {
        self.elevation = Some(elevation);
        self
    }

    /// Sets transparent shadow wrapper headroom (`72.0 DIP` default for `r=48` `MenuPopover`;
    /// compact margins `< 60 DIP` auto-calibrate to `FloatingElevation::Popover` unless `.elevation`
    /// is explicitly set; `0.0` disables wrapper).
    pub fn shadow_margin(mut self, margin_dip: f32) -> Self {
        self.shadow_margin = if margin_dip.is_finite() {
            margin_dip.max(0.0)
        } else {
            0.0
        };
        self
    }

    pub fn no_shadow_margin(mut self) -> Self {
        self.shadow_margin = 0.0;
        self
    }

    pub fn confirm_flash(mut self, flash: Option<MenuConfirmFlashState>) -> Self {
        self.confirm_flash = flash;
        self
    }

    /// Always reserves the leading checkmark gutter (`18pt`) so toggled/checkable
    /// rows stay flush with sibling menu items even when currently unchecked.
    pub fn reserve_check_gutter(mut self, reserve: bool) -> Self {
        self.reserve_check_gutter = reserve;
        self
    }

    /// Marks the item with `id` as having its cascading submenu currently expanded.
    pub fn open_submenu(mut self, id: Option<&str>) -> Self {
        self.open_submenu_id = id.map(str::to_owned);
        self
    }

    /// Enables WWDC25 menu open transition (`SPRING_MENU_OPEN` + 18ms container-leads-content).
    pub fn animated(mut self, animated: bool) -> Self {
        self.animated = animated;
        self
    }

    /// Builds the declarative Rune `El` tree for this menu.
    pub fn build(self, theme: &MacTheme) -> El {
        // Reserve the leading checkmark gutter whenever requested or any item is
        // checked, mixed, or explicitly checkable (unchecked renders BLANK, never an empty circle).
        let has_check_column = self.reserve_check_gutter
            || self.entries.iter().any(|entry| {
                matches!(
                    entry,
                    MacMenuEntry::Item(it) if it.checked || it.mixed || it.checkable
                )
            });
        let item_prefix = self.item_key_prefix.as_deref();
        let effective_item_prefix = item_prefix.unwrap_or("mac-menu");
        let list_prefix = self.key.as_deref().unwrap_or(effective_item_prefix);
        let pad_x = MENU_OUTER_PAD_X_DIP.min(MENU_PAD_X_DIP);
        let mut list = col()
            .key(format!("{list_prefix}-list"))
            .w_full()
            .pl(pad_x)
            .pt(MENU_PAD_Y_DIP)
            .pr(pad_x)
            .pb(MENU_PAD_Y_DIP)
            .gap(0.0)
            .radius(MENU_CORNER_RADIUS_DIP)
            .continuous_corners()
            .clip_rounded(MENU_CORNER_RADIUS_DIP);

        let flash_ref = self.confirm_flash.as_ref();
        let mut active_submenu: Option<(String, Vec<MacMenuEntry>)> = None;

        for entry in self.entries {
            let row_el = match entry {
                MacMenuEntry::Item(mut item) => {
                    let is_open_sub = self.open_submenu_id.as_deref() == Some(item.id.as_str())
                        && !item.submenu_entries.is_empty();
                    let sub_anchor_key = format!("{effective_item_prefix}-item-{}", item.id);
                    if is_open_sub {
                        let sub_entries = std::mem::take(&mut item.submenu_entries);
                        active_submenu = Some((sub_anchor_key, sub_entries));
                    }
                    item.build_with_gutter(
                        theme,
                        self.option_alt_held,
                        flash_ref,
                        has_check_column,
                        item_prefix,
                        is_open_sub,
                    )
                }
                MacMenuEntry::Header(header) => header.build_with_gutter(theme, has_check_column),
                MacMenuEntry::Separator(sep) => sep.build(theme),
            };
            list = list.child(row_el);
        }

        if let Some(flash) = flash_ref {
            list = list.opacity(flash.content_opacity());
        }

        // Keep `.clip_rounded` strictly on inner `list` so outer `box_shadow` and
        // cascading level-2 submenus stay unclipped and within the same modal scope.
        // `.hit()` ensures clicks on disabled items, headers, or separators inside the menu
        // card are absorbed rather than leaking to `.modal(...)` outside-click dismissal.
        // `.instant_changes()` guarantees all inner rows/icons/text mount at 100% opacity on Frame 0.
        let mut card = col()
            .role("menu")
            .min_w(self.min_width)
            .max_w(self.max_width)
            .radius(MENU_CORNER_RADIUS_DIP)
            .instant_changes()
            .hit();
        if let Some(key) = self.key.as_deref() {
            card = card.key(key);
        }
        if let Some(w) = self.width {
            card = card.w(w);
        }

        let effective_elevation = match self.elevation {
            Some(e) => e,
            None if self.shadow_margin > 0.0 && self.shadow_margin < 60.0 => {
                FloatingElevation::Popover
            }
            None => FloatingElevation::MenuPopover,
        };

        // Tier 2 `FloatingMenuAndPopover`: 28px blur sigma, Dark rgba(30,30,36,0.78) / Light
        // rgba(246,246,249,0.84), 3 DIP micro bevel, 0.5 DIP outer dark ring & top inner highlight.
        // Internal blur sigma & tint stay fixed at 100% from Frame 0.
        card = apply_density_glass(
            card,
            OpticalDensityTier::FloatingMenuAndPopover,
            MENU_CORNER_RADIUS_DIP,
            None,
            theme,
        );
        card = apply_elevation_shadow(card, effective_elevation, theme.dark);

        if let Some(flash) = flash_ref {
            card = card.transition(Transition::none()).opacity(flash.shell_opacity());
        } else if self.animated {
            // Native AppKit menu choreography: instantaneous 100% material opacity on open,
            // crisp 90 ms linear fade-out on dismiss (<= 75 ms under Reduce Motion).
            let (tr, enter, exit) = menu_overlay_transition(theme.reduce_motion);
            card = card.transition(tr).transition_motion(enter, exit);
        } else {
            card = card.transition(Transition::none());
        }

        card = card.child(list);

        if let Some((anchor_key, sub_entries)) = active_submenu {
            let sub_key = format!("{list_prefix}-submenu");
            let mut sub_builder = MacMenu::new()
                .entries(sub_entries)
                .key(sub_key.clone());
            if item_prefix.is_some() {
                sub_builder = sub_builder.item_key_prefix(sub_key);
            }
            let sub_card = sub_builder
                .min_width(188.0)
                .max_width(248.0)
                .no_shadow_margin()
                .elevation(FloatingElevation::MenuPopover)
                .option_alt_held(self.option_alt_held)
                .confirm_flash(self.confirm_flash)
                .animated(self.animated)
                .build(theme)
                .anchored_fit(
                    anchor_key,
                    Side::Right,
                    Align::Start,
                    MENU_SUBMENU_OVERLAP_X_DIP,
                );
            card = card.child(sub_card);
        }

        if self.shadow_margin > 0.0 {
            shadow_wrapper(self.shadow_margin, card)
        } else {
            card
        }
    }
}

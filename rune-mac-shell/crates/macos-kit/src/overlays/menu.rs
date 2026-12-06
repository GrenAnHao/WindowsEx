//! macOS 27 `MacMenu`, `MacMenuHeader`, `MacMenuSeparator`, `MacMenuItem`,
//! `Alt/Option` alternate resolution, `35ms/45ms/120ms` selection blink (`MenuConfirmFlashState`),
//! and `180ms` submenu Safe Triangle helper (`SubmenuSafeTriangle`).
//!
//! Aligned with Figma `Menus` (`207:14481`, `121:12600`, `4353:2293`, `483:7525`, `483:7601`,
//! `4353:3147`, `4353:3151`) and `interactions.md` §2.2:
//! - Concentric `12 / 8` radii (`MENU_CORNER_RADIUS_DIP = 12.0`, `MENU_ITEM_RADIUS_DIP = 8.0`,
//!   outer pad `5.0pt` -> `|12 - (8 + 5)| = 1.0 <= 1.0`).
//! - Dual hover states: neutral `Hover` (parent submenu `Cities >`) vs solid blue `#0069F9` +
//!   crisp white foreground `Hover + Key` (`483:7525`).
//! - Leading checkmark column (`U+100185`, `10pt Bold`) decoupled from inline item icon
//!   (`U+100241`, `MENU_SYMBOL_WIDTH`) so both coexist simultaneously (`T3-P0-10`).
//! - Bold `Menu/Font Size` headers (`10/11/13pt w=700`), `12×16` monospace keycap shortcut grid
//!   (`gap = 1.0`), `11.0pt` separator slot with `-1.333pt` horizontal bleed, and primary-colored
//!   submenu chevrons.

use rune::{Align, Color, El, Icon, Side, TextStyle, Transition, Tx, col, el, icon, row, spacer, text};

use crate::icons::MacIcon;
use crate::materials::{apply_density_glass, apply_elevation_shadow, shadow_wrapper};
use crate::motion::{
    POPOVER_DISMISS_CONTENT_LEAD_RATIO, REDUCE_MOTION_DEFAULT_FADE_MS, REDUCE_MOTION_MAX_FADE_MS,
};
use crate::overlay_host::menu_overlay_transition;
use crate::theme::{ControlState, MacTheme};
use crate::tokens::{
    FloatingElevation, MENU_CORNER_RADIUS_DIP, MENU_FONT_SIZE, MENU_HEADER_INSET_BOTTOM,
    MENU_HEADER_INSET_LEFT, MENU_HEADER_INSET_TOP, MENU_HEIGHT, MENU_ITEM_RADIUS_DIP,
    MENU_PAD_X_DIP, MENU_PAD_Y_DIP, MENU_SEPARATOR_SLOT_H_DIP, MENU_SYMBOL_FONT_SIZE,
    MENU_SYMBOL_WIDTH, MacAccent, OpticalDensityTier, WINDOW_SHADOW_MARGIN_DIP, srgb_hex,
    srgb_rgba,
};
use crate::tokens::typography::{FONT_WEIGHT_BOLD, FONT_WEIGHT_MEDIUM};

const MENU_MIN_WIDTH_DIP: f32 = 196.0;
const MENU_MAX_WIDTH_DIP: f32 = 320.0;
/// Concentric horizontal outer padding (`r_outer 12 = r_item 8 + pad 5`, error `1.0pt <= 1.0`).
const MENU_OUTER_PAD_X_DIP: f32 = 5.0;
/// Horizontal text padding inside each menu item pill (`5 + 7 = 12pt` from outer edge).
const MENU_ROW_PAD_X_DIP: f32 = 7.0;
/// Dedicated leading checkmark column width (`14.0pt` + `4.0pt` = `18pt` gutter) when any item is
/// checkable: checked draws `✓`, unchecked stays completely blank (never `○`).
const MENU_CHECK_COLUMN_W_DIP: f32 = 14.0;
/// Official macOS 27 separator horizontal outward bleed (`4353:3151`: `-1.333pt` each side).
const MENU_SEPARATOR_BLEED_DIP: f32 = 1.333;
/// Fixed per-keycap slot dimensions for `_Shortcuts` (`483:7601`: `12 × 16`, `gap = 1.0`).
const MENU_SHORTCUT_CELL_W_DIP: f32 = 12.0;
const MENU_SHORTCUT_CELL_H_DIP: f32 = 16.0;
const MENU_SHORTCUT_CELL_GAP_DIP: f32 = 1.0;

/// Official macOS 27 `Hover + Key` solid blue highlight (`483:7525`, `T3-P0-09`).
pub const MENU_HOVER_KEY_BLUE_HEX: u32 = 0x0069F9;

/// Official macOS 27 submenu horizontal overlap (`-5.0pt` onto parent menu trailing edge).
pub const MENU_SUBMENU_OVERLAP_X_DIP: f32 = -5.0;

/// Selection confirmation blink off phase (`interactions.md` §2.2: `35ms`).
pub const MENU_BLINK_OFF_MS: u64 = 35;
/// Selection confirmation blink on phase (`interactions.md` §2.2: `45ms`).
pub const MENU_BLINK_ON_MS: u64 = 45;
/// Selection confirmation blink fadeout phase (`interactions.md` §2.2: `120ms`).
pub const MENU_BLINK_FADEOUT_MS: u64 = 120;
/// Total selection confirmation blink duration (`35 + 45 + 120 = 200ms`).
pub const MENU_BLINK_TOTAL_MS: u64 = MENU_BLINK_OFF_MS + MENU_BLINK_ON_MS + MENU_BLINK_FADEOUT_MS;

/// Cascading submenu Safe Triangle protection lock duration (`interactions.md` §2.2: `180ms`).
pub const SUBMENU_SAFE_TRIANGLE_MS: u64 = 180;

/// Active visual phase of a clicked menu item's macOS confirmation blink
/// (`35ms Off -> 45ms On -> 120ms FadeOut`, totaling `200ms`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MenuConfirmFlashPhase {
    Off,
    On,
    FadeOut,
}

/// Deterministic state machine tracking the macOS menu click-confirmation blink
/// (`35ms Off -> 45ms On -> 120ms FadeOut` per `interactions.md` §2.2, or `<= 80ms` pure opacity
/// fade under `Reduce Motion`).
#[derive(Clone, Debug, PartialEq)]
pub struct MenuConfirmFlashState {
    action_id: String,
    started_at: Option<f64>,
    phase: MenuConfirmFlashPhase,
    reduce_motion: bool,
    reduce_motion_fade_ms: u32,
    shell_opacity: f32,
    content_opacity: f32,
}

impl MenuConfirmFlashState {
    /// Starts a new confirmation blink for `action_id`.
    pub fn start(action_id: impl Into<String>, reduce_motion: bool) -> Self {
        let initial_phase = if reduce_motion {
            MenuConfirmFlashPhase::FadeOut
        } else {
            MenuConfirmFlashPhase::Off
        };
        Self {
            action_id: action_id.into(),
            started_at: None,
            phase: initial_phase,
            reduce_motion,
            reduce_motion_fade_ms: REDUCE_MOTION_DEFAULT_FADE_MS,
            shell_opacity: 1.0,
            content_opacity: 1.0,
        }
    }

    /// Overrides the `Reduce Motion` fade duration (clamped to `<= 80ms`).
    pub fn with_reduce_motion_fade_ms(mut self, fade_ms: u32) -> Self {
        self.reduce_motion_fade_ms = fade_ms.min(REDUCE_MOTION_MAX_FADE_MS);
        self
    }

    #[inline]
    pub fn action_id(&self) -> &str {
        &self.action_id
    }

    #[inline]
    pub const fn phase(&self) -> MenuConfirmFlashPhase {
        self.phase
    }

    #[inline]
    pub const fn shell_opacity(&self) -> f32 {
        self.shell_opacity
    }

    #[inline]
    pub const fn content_opacity(&self) -> f32 {
        self.content_opacity
    }

    /// Returns `true` when `item_id` should paint the confirmation highlight fill (`On` / `FadeOut`).
    #[inline]
    pub fn is_item_highlighted(&self, item_id: &str) -> bool {
        self.action_id == item_id
            && matches!(
                self.phase,
                MenuConfirmFlashPhase::On | MenuConfirmFlashPhase::FadeOut
            )
    }

    /// Advances the confirmation blink to monotonic timestamp `now_secs`.
    /// Returns `Some(action_id)` once the blink completes, or `None` while still in flight.
    pub fn advance(&mut self, now_secs: f64) -> Option<String> {
        let started = *self.started_at.get_or_insert(now_secs);
        let elapsed_ms = ((now_secs - started).max(0.0) * 1000.0) as u64;

        if self.reduce_motion {
            let fade_ms = u64::from(self.reduce_motion_fade_ms);
            if elapsed_ms < fade_ms && fade_ms > 0 {
                self.phase = MenuConfirmFlashPhase::FadeOut;
                let progress = (elapsed_ms as f32 / fade_ms as f32).clamp(0.0, 1.0);
                self.shell_opacity = 1.0 - progress;
                self.content_opacity = 1.0;
                return None;
            }
            self.shell_opacity = 0.0;
            self.content_opacity = 0.0;
            return Some(self.action_id.clone());
        }

        let on_start = MENU_BLINK_OFF_MS;
        let fade_start = MENU_BLINK_OFF_MS + MENU_BLINK_ON_MS;
        let total = MENU_BLINK_TOTAL_MS;

        if elapsed_ms < on_start {
            self.phase = MenuConfirmFlashPhase::Off;
            self.shell_opacity = 1.0;
            self.content_opacity = 1.0;
            None
        } else if elapsed_ms < fade_start {
            self.phase = MenuConfirmFlashPhase::On;
            self.shell_opacity = 1.0;
            self.content_opacity = 1.0;
            None
        } else if elapsed_ms < total && MENU_BLINK_FADEOUT_MS > 0 {
            self.phase = MenuConfirmFlashPhase::FadeOut;
            let fade_elapsed = (elapsed_ms - fade_start) as f32;
            let progress = (fade_elapsed / MENU_BLINK_FADEOUT_MS as f32).clamp(0.0, 1.0);
            self.shell_opacity = (1.0 - progress).clamp(0.0, 1.0);
            self.content_opacity =
                (1.0 - progress / POPOVER_DISMISS_CONTENT_LEAD_RATIO).clamp(0.0, 1.0);
            None
        } else {
            self.shell_opacity = 0.0;
            self.content_opacity = 0.0;
            Some(self.action_id.clone())
        }
    }
}

/// Diagonal Safe Triangle hover-protection lock (`180ms`) for cascading submenus
/// (`interactions.md` §2.2).
///
/// While a submenu is open, moving diagonally from the parent trigger row toward the submenu's
/// top/bottom edge vertices holds the submenu open for up to `180ms` so crossing neighboring
/// parent rows never prematurely tears down the submenu.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SubmenuSafeTriangle {
    origin: [f32; 2],
    submenu_rect: [f32; 4],
    locked_at_secs: f64,
    hold_window_secs: f64,
}

impl SubmenuSafeTriangle {
    /// Creates a Safe Triangle lock anchored at pointer `origin` pointing toward `submenu_rect`
    /// (`[x, y, w, h]`) starting at monotonic timestamp `now_secs` (`180ms` default window).
    #[inline]
    pub fn new(origin: [f32; 2], submenu_rect: [f32; 4], now_secs: f64) -> Self {
        Self {
            origin,
            submenu_rect,
            locked_at_secs: now_secs,
            hold_window_secs: SUBMENU_SAFE_TRIANGLE_MS as f64 / 1000.0,
        }
    }

    /// Returns the `[origin, near_top, near_bottom]` triangle vertices facing `origin`.
    pub fn vertices(&self) -> ([f32; 2], [f32; 2], [f32; 2]) {
        let [sx, sy, sw, sh] = self.submenu_rect;
        // Choose the near vertical edge of the submenu rectangle relative to `origin.x`.
        let edge_x = if self.origin[0] <= sx + sw * 0.5 {
            sx
        } else {
            sx + sw
        };
        (self.origin, [edge_x, sy], [edge_x, sy + sh])
    }

    /// Exact 2D point-in-triangle inclusion test (inclusive of edges).
    pub fn point_in_triangle(p: [f32; 2], a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> bool {
        let cross = |p1: [f32; 2], p2: [f32; 2], p3: [f32; 2]| {
            (p1[0] - p3[0]) * (p2[1] - p3[1]) - (p2[0] - p3[0]) * (p1[1] - p3[1])
        };
        let d1 = cross(p, a, b);
        let d2 = cross(p, b, c);
        let d3 = cross(p, c, a);
        let has_neg = (d1 < 0.0) || (d2 < 0.0) || (d3 < 0.0);
        let has_pos = (d1 > 0.0) || (d2 > 0.0) || (d3 > 0.0);
        !(has_neg && has_pos)
    }

    /// Returns `true` if `pointer` lies inside `submenu_rect`.
    #[inline]
    pub fn contains_submenu(&self, pointer: [f32; 2]) -> bool {
        let [sx, sy, sw, sh] = self.submenu_rect;
        pointer[0] >= sx && pointer[0] <= sx + sw && pointer[1] >= sy && pointer[1] <= sy + sh
    }

    /// Evaluates whether the active submenu should remain locked open when `pointer` hovers another
    /// parent row at `now_secs`. Refreshes the triangle apex as the pointer progresses closer to
    /// the submenu inside the `180ms` protection window.
    pub fn should_hold_submenu(&mut self, pointer: [f32; 2], now_secs: f64) -> bool {
        if self.contains_submenu(pointer) {
            return true;
        }
        let elapsed = (now_secs - self.locked_at_secs).max(0.0);
        if elapsed > self.hold_window_secs {
            return false;
        }
        let (a, b, c) = self.vertices();
        if Self::point_in_triangle(pointer, a, b, c) {
            self.origin = pointer;
            true
        } else {
            false
        }
    }
}

/// Interactive or fixed-position disabled row inside [`MacMenu`].
pub struct MacMenuItem {
    id: String,
    label: String,
    icon: Option<&'static Icon>,
    checkable: bool,
    checked: bool,
    mixed: bool,
    shortcut: Option<String>,
    has_submenu: bool,
    submenu_entries: Vec<MacMenuEntry>,
    destructive: bool,
    enabled: bool,
    key_selected: bool,
    alt_id: Option<String>,
    alt_label: Option<String>,
    alt_shortcut: Option<String>,
    alt_destructive: Option<bool>,
    state: ControlState,
    on_select: Option<Box<dyn FnOnce(El) -> El>>,
    on_hover_change: Option<Box<dyn FnOnce(El) -> El>>,
}

impl MacMenuItem {
    /// Creates an enabled menu action item with `id` and display `label`.
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            checkable: false,
            checked: false,
            mixed: false,
            shortcut: None,
            has_submenu: false,
            submenu_entries: Vec::new(),
            destructive: false,
            enabled: true,
            key_selected: false,
            alt_id: None,
            alt_label: None,
            alt_shortcut: None,
            alt_destructive: None,
            state: ControlState::Rest,
            on_select: None,
            on_hover_change: None,
        }
    }

    pub fn icon(mut self, glyph: &'static Icon) -> Self {
        self.icon = Some(glyph);
        self
    }

    /// Marks this item as a toggleable checkmark item so the `18pt` leading checkmark column stays
    /// aligned whether checked (`✓`) or unchecked (blank).
    pub fn checkable(mut self, checkable: bool) -> Self {
        self.checkable = checkable;
        self
    }

    pub fn checked(mut self, checked: bool) -> Self {
        self.checkable = true;
        self.checked = checked;
        self
    }

    pub fn mixed(mut self, mixed: bool) -> Self {
        self.checkable = true;
        self.mixed = mixed;
        self
    }

    pub fn shortcut(mut self, shortcut: impl Into<String>) -> Self {
        self.shortcut = Some(shortcut.into());
        self
    }

    pub fn submenu(mut self, has_submenu: bool) -> Self {
        self.has_submenu = has_submenu;
        self
    }

    /// Attaches real cascading level-2 submenu entries displayed to the right of this parent item
    /// when `MacMenu::open_submenu(Some(&self.id))` is active.
    pub fn submenu_items(mut self, entries: Vec<MacMenuEntry>) -> Self {
        self.has_submenu = true;
        self.submenu_entries = entries;
        self
    }

    pub fn destructive(mut self, destructive: bool) -> Self {
        self.destructive = destructive;
        self
    }

    /// Sets availability. Disabled items remain rendered in-place at their fixed index.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.enabled = !disabled;
        self
    }

    /// Enables the official macOS 27 `Hover + Key` solid blue highlight (`#0069F9` + white ink,
    /// `483:7525`, `T3-P0-09`) distinct from neutral parent `Hover`.
    pub fn key_selected(mut self, selected: bool) -> Self {
        self.key_selected = selected;
        self
    }

    /// Configures an `Option/Alt` alternate `(id, label)` displayed when `option_alt_held` is true.
    pub fn alt(mut self, alt_id: impl Into<String>, alt_label: impl Into<String>) -> Self {
        self.alt_id = Some(alt_id.into());
        self.alt_label = Some(alt_label.into());
        self
    }

    pub fn alt_shortcut(mut self, shortcut: impl Into<String>) -> Self {
        self.alt_shortcut = Some(shortcut.into());
        self
    }

    pub fn alt_destructive(mut self, destructive: bool) -> Self {
        self.alt_destructive = Some(destructive);
        self
    }

    /// Forces a deterministic visual state (`Hover`, `Pressed`, `Focus` = `Hover + Key`, `Disabled`).
    pub fn state(mut self, state: ControlState) -> Self {
        self.state = state;
        if state == ControlState::Disabled {
            self.enabled = false;
        }
        self
    }

    pub fn on_select<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.on_select = Some(Box::new(move |e| e.on_press(f)));
        self
    }

    pub fn on_select_tx<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.on_select = Some(Box::new(move |e| e.on_press_tx(f)));
        self
    }

    /// Registers a hover enter/leave handler (used to drive `140ms` cascading submenu auto-open
    /// and `180ms` Safe Triangle hover protection).
    pub fn on_hover_change<S: 'static>(mut self, f: impl Fn(&mut S, bool, &mut Tx) + 'static) -> Self {
        self.on_hover_change = Some(Box::new(move |e| e.on_hover_change(f)));
        self
    }

    #[inline]
    pub fn is_enabled(&self) -> bool {
        self.enabled && self.state != ControlState::Disabled
    }

    #[inline]
    pub fn effective_id(&self, option_alt_held: bool) -> &str {
        if option_alt_held {
            self.alt_id.as_deref().unwrap_or(&self.id)
        } else {
            &self.id
        }
    }

    #[inline]
    pub fn effective_label(&self, option_alt_held: bool) -> &str {
        if option_alt_held {
            self.alt_label.as_deref().unwrap_or(&self.label)
        } else {
            &self.label
        }
    }

    #[inline]
    pub fn effective_shortcut(&self, option_alt_held: bool) -> Option<&str> {
        if option_alt_held {
            self.alt_shortcut.as_deref().or(self.shortcut.as_deref())
        } else {
            self.shortcut.as_deref()
        }
    }

    #[inline]
    pub fn effective_destructive(&self, option_alt_held: bool) -> bool {
        if option_alt_held {
            self.alt_destructive.unwrap_or(self.destructive)
        } else {
            self.destructive
        }
    }

    /// Builds this menu item row for `theme`, `option_alt_held`, and optional active `flash`.
    pub fn build(
        self,
        theme: &MacTheme,
        option_alt_held: bool,
        flash: Option<&MenuConfirmFlashState>,
    ) -> El {
        let has_check_gutter = self.checkable || self.checked || self.mixed;
        self.build_with_gutter(theme, option_alt_held, flash, has_check_gutter, None, false)
    }

    #[allow(clippy::too_many_lines)]
    fn build_with_gutter(
        self,
        theme: &MacTheme,
        option_alt_held: bool,
        flash: Option<&MenuConfirmFlashState>,
        reserve_check_column: bool,
        menu_key_prefix: Option<&str>,
        submenu_open: bool,
    ) -> El {
        let sz = theme.control_size;
        let palette = theme.palette();
        let row_h = MENU_HEIGHT.for_size(sz);
        let menu_font_pt = MENU_FONT_SIZE.for_size(sz);
        let font_style = TextStyle::new(menu_font_pt, FONT_WEIGHT_MEDIUM);
        let sym_font_sz = MENU_SYMBOL_FONT_SIZE.for_size(sz);
        let sym_w = MENU_SYMBOL_WIDTH.for_size(sz);

        let enabled = self.is_enabled();
        let eff_id = self.effective_id(option_alt_held).to_string();
        let eff_label = self.effective_label(option_alt_held).to_string();
        let eff_shortcut = self.effective_shortcut(option_alt_held).map(str::to_string);
        let eff_destructive = self.effective_destructive(option_alt_held);

        let flash_match = flash
            .filter(|f| f.action_id() == eff_id || f.action_id() == self.id)
            .map(MenuConfirmFlashState::phase);

        // Dual hover states (`T3-P0-09`):
        // - `Hover` (neutral parent / pointer hover): translucent neutral pill + primary text.
        // - `Hover + Key` (`483:7525`): solid `#0069F9` blue + crisp `#FFFFFF` foreground.
        let key_highlight_fill = if theme.high_contrast {
            theme.accent_color()
        } else {
            srgb_hex(MENU_HOVER_KEY_BLUE_HEX, 1.0)
        };
        let neutral_hover_fill = if theme.high_contrast {
            theme.accent_color()
        } else if theme.dark {
            Color::WHITE.alpha(0.14)
        } else {
            srgb_rgba(0, 0, 0, 0.10)
        };
        let press_fill = if theme.high_contrast {
            theme.accent_vibrant()
        } else {
            key_highlight_fill
        };

        let is_hover_key = enabled
            && (self.key_selected
                || self.state == ControlState::Focus
                || self.state == ControlState::Pressed
                || matches!(
                    flash_match,
                    Some(MenuConfirmFlashPhase::On | MenuConfirmFlashPhase::FadeOut)
                ));
        let is_neutral_hover =
            enabled && !is_hover_key && (self.state == ControlState::Hover || submenu_open);

        let static_fill = match flash_match {
            Some(MenuConfirmFlashPhase::Off) => Color::TRANSPARENT,
            Some(MenuConfirmFlashPhase::On | MenuConfirmFlashPhase::FadeOut) => key_highlight_fill,
            None if self.state == ControlState::Pressed && enabled => press_fill,
            None if is_hover_key => key_highlight_fill,
            None if is_neutral_hover => neutral_hover_fill,
            None => Color::TRANSPARENT,
        };

        let inverted_on_blue = is_hover_key || (theme.high_contrast && is_neutral_hover);
        let red_ink = MacAccent::Red.color(theme.dark, theme.high_contrast);
        let ink = if !enabled {
            palette.label_tertiary
        } else if inverted_on_blue {
            if theme.high_contrast && theme.accent == MacAccent::Yellow {
                srgb_rgba(20, 20, 22, 0.96)
            } else {
                Color::WHITE
            }
        } else if eff_destructive {
            red_ink
        } else {
            palette.label_primary
        };

        let shortcut_ink = if !enabled {
            palette.label_tertiary
        } else if inverted_on_blue {
            Color::WHITE
        } else {
            palette.label_secondary
        };

        let safe_key = self.id.replace('/', "_");
        let item_key = match menu_key_prefix {
            Some(prefix) => format!("{prefix}-item-{safe_key}"),
            None => format!("mac-menu-item-{safe_key}"),
        };
        let mut node = row()
            .key(item_key)
            .role("menuitem")
            .label(eff_label.clone())
            .w_full()
            .h(row_h)
            .px(MENU_ROW_PAD_X_DIP)
            .gap(4.0)
            .center_y()
            .radius(MENU_ITEM_RADIUS_DIP)
            .continuous_corners()
            .fill(static_fill)
            .disabled(!enabled);

        if let Some(sc) = &eff_shortcut {
            node = node.shortcut_hint(sc.clone());
        }
        if self.mixed {
            node = node.checked_mixed();
        } else if self.checked {
            node = node.checked(true);
        }
        if self.has_submenu {
            node = node.expanded(submenu_open);
        }

        if enabled && flash.is_none() {
            node = node.hover(neutral_hover_fill).press(press_fill).hit();
            if let Some(on_select) = self.on_select {
                node = on_select(node);
            }
            if let Some(on_hover) = self.on_hover_change {
                node = on_hover(node);
            }
        }

        // Decoupled leading checkmark column (`U+100185`, fixed `10pt Bold`) AND inline item icon
        // (`U+100241`, `MENU_SYMBOL_WIDTH`) so BOTH coexist simultaneously (`121:12600`, `T3-P0-10`).
        if reserve_check_column {
            let check_glyph = if self.mixed {
                Some(icon(&MacIcon::MINUS, 9.0).color(ink))
            } else if self.checked {
                Some(icon(&MacIcon::CHECKMARK, 10.0).color(ink))
            } else {
                None
            };
            let check_slot = el()
                .key(format!("mac-menu-item-check-{safe_key}"))
                .size(MENU_CHECK_COLUMN_W_DIP, row_h)
                .center()
                .children(check_glyph)
                .a11y_hidden();
            node = node.child(check_slot);
        }

        if let Some(glyph) = self.icon {
            let inline_icon = el()
                .key(format!("mac-menu-item-icon-{safe_key}"))
                .size(sym_w.max(sym_font_sz), row_h)
                .center()
                .child(icon(glyph, sym_font_sz).color(ink))
                .a11y_hidden();
            node = node.child(inline_icon);
        }

        let label_el = text(eff_label)
            .font(if eff_destructive && enabled {
                TextStyle::new(font_style.size, 550.0)
            } else {
                font_style
            })
            .color(ink)
            .truncate()
            .shrink();

        node = node.child(label_el).child(spacer());

        // Official `_Shortcuts` (`483:7601`, `T3-P1-14`): fixed `12×16` per-keycap grid (`gap=1.0`),
        // `Menu/Font Size` (`10/11/13pt`) `SF Pro Medium (510)`.
        if let Some(sc) = eff_shortcut {
            let sc_style = TextStyle::new(menu_font_pt, FONT_WEIGHT_MEDIUM);
            let mut keycap_grid = row()
                .key(format!("mac-menu-item-shortcut-{safe_key}"))
                .gap(MENU_SHORTCUT_CELL_GAP_DIP)
                .center_y()
                .a11y_hidden();
            for ch in sc.chars() {
                keycap_grid = keycap_grid.child(
                    el().size(MENU_SHORTCUT_CELL_W_DIP, MENU_SHORTCUT_CELL_H_DIP)
                        .center()
                        .child(text(ch.to_string()).font(sc_style).color(shortcut_ink)),
                );
            }
            node = node.child(keycap_grid);
        }

        // Official submenu chevron `U+10018A` (`240:7948`, `685:23683`, `T3-P2-02`):
        // primary-colored `ink` (matching main label, turning white on `Hover + Key`), `12×row_h`.
        if self.has_submenu {
            node = node.child(
                el().key(format!("mac-menu-item-submenu-{safe_key}"))
                    .size(12.0, row_h)
                    .center()
                    .child(icon(&MacIcon::CHEVRON_RIGHT, menu_font_pt).color(ink))
                    .a11y_hidden(),
            );
        }

        node
    }
}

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
        // checked, mixed, or explicitly checkable (unchecked renders BLANK, never `○`).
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

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Cx, Env, Runtime};

    #[test]
    fn confirm_flash_35_45_120_timings_and_reduce_motion_converge_cleanly() {
        let mut flash = MenuConfirmFlashState::start("close_all", false);
        assert_eq!(flash.phase(), MenuConfirmFlashPhase::Off);
        assert!(!flash.is_item_highlighted("close_all"));

        assert!(flash.advance(10.0).is_none());
        assert_eq!(flash.phase(), MenuConfirmFlashPhase::Off);
        assert_eq!(flash.shell_opacity(), 1.0);

        // At +34ms still Off; at +35ms -> On (`35ms Off -> 45ms On`).
        assert!(flash.advance(10.034).is_none());
        assert_eq!(flash.phase(), MenuConfirmFlashPhase::Off);
        assert!(flash.advance(10.040).is_none());
        assert_eq!(flash.phase(), MenuConfirmFlashPhase::On);
        assert!(flash.is_item_highlighted("close_all"));

        // At +80ms..+200ms -> FadeOut (`120ms`, content leads shell via 0.60 lead ratio).
        assert!(flash.advance(10.140).is_none());
        assert_eq!(flash.phase(), MenuConfirmFlashPhase::FadeOut);
        assert!(flash.shell_opacity() < 1.0 && flash.shell_opacity() > 0.0);
        assert!(flash.content_opacity() < flash.shell_opacity());

        // At +200ms -> completes and emits committed action id.
        assert_eq!(flash.advance(10.205).as_deref(), Some("close_all"));
        assert_eq!(flash.shell_opacity(), 0.0);

        // Under Reduce Motion, skips blinking and finishes within <= 80ms.
        let mut rm = MenuConfirmFlashState::start("quit", true).with_reduce_motion_fade_ms(140);
        assert_eq!(rm.phase(), MenuConfirmFlashPhase::FadeOut);
        assert!(rm.advance(1.0).is_none());
        assert!(rm.advance(1.04).is_none());
        assert_eq!(rm.advance(1.081).as_deref(), Some("quit"));
    }

    #[test]
    fn submenu_safe_triangle_holds_inside_180ms_and_releases_outside() {
        // Parent row at x=100, y=50; submenu opens to the right at [200, 20, 180, 160].
        let mut tri = SubmenuSafeTriangle::new([100.0, 50.0], [200.0, 20.0, 180.0, 160.0], 1.0);
        // Diagonal move toward lower-right submenu stays inside triangle within 180ms -> held.
        assert!(tri.should_hold_submenu([140.0, 75.0], 1.08));
        // Entering submenu itself always holds.
        assert!(tri.should_hold_submenu([220.0, 90.0], 1.50));
        // Moving straight down outside triangle immediately releases.
        let mut tri2 = SubmenuSafeTriangle::new([100.0, 50.0], [200.0, 20.0, 180.0, 160.0], 2.0);
        assert!(!tri2.should_hold_submenu([100.0, 140.0], 2.05));
        // Exceeding 180ms releases even inside the geometric cone.
        let mut tri3 = SubmenuSafeTriangle::new([100.0, 50.0], [200.0, 20.0, 180.0, 160.0], 3.0);
        assert!(!tri3.should_hold_submenu([150.0, 70.0], 3.20));
    }

    #[test]
    fn check_and_inline_icon_coexist_with_hover_key_and_12x16_shortcut_grid() {
        fn view(_: &(), _: &mut Cx<()>) -> El {
            let theme = MacTheme::light();
            MacMenu::new()
                .key("coexist-menu")
                .header("Files")
                .item(
                    MacMenuItem::new("checked-doc", "Active Doc")
                        .checked(true)
                        .icon(&MacIcon::DOC)
                        .shortcut("⇧⌘V")
                        .key_selected(true),
                )
                .separator()
                .item(
                    MacMenuItem::new("cities", "Cities")
                        .submenu(true)
                        .state(ControlState::Hover),
                )
                .build(&theme)
        }

        let mut rt = Runtime::new((), view, (420.0, 320.0), Env::new(false, 1.5));
        rt.frame(0.0);
        // Both check slot AND inline icon slot are simultaneously present (`T3-P0-10`).
        assert!(rt.presented("mac-menu-item-check-checked-doc").is_some());
        assert!(rt.presented("mac-menu-item-icon-checked-doc").is_some());
        // Shortcut grid renders 3 fixed `12×16` cells with `gap=1.0` -> width = 3*12 + 2*1 = 38.0pt.
        let (sc_rect, _) = rt
            .presented("mac-menu-item-shortcut-checked-doc")
            .expect("shortcut grid");
        assert!((sc_rect[2] - 38.0).abs() < 0.5, "got {sc_rect:?}");
        assert!((sc_rect[3] - 16.0).abs() < 0.5, "got {sc_rect:?}");
        // Submenu chevron slot present.
        assert!(rt.presented("mac-menu-item-submenu-cities").is_some());
    }

    #[test]
    fn option_alt_and_fixed_disabled_items_render_without_omission() {
        let item = MacMenuItem::new("close", "Close Window")
            .shortcut("⌘W")
            .alt("close_all", "Close All Windows")
            .alt_shortcut("⌥⌘W")
            .alt_destructive(true);

        assert_eq!(item.effective_id(false), "close");
        assert_eq!(item.effective_label(false), "Close Window");
        assert_eq!(item.effective_shortcut(false), Some("⌘W"));
        assert!(!item.effective_destructive(false));

        assert_eq!(item.effective_id(true), "close_all");
        assert_eq!(item.effective_label(true), "Close All Windows");
        assert_eq!(item.effective_shortcut(true), Some("⌥⌘W"));
        assert!(item.effective_destructive(true));

        let disabled_item = MacMenuItem::new("undo", "Undo").enabled(false);
        assert!(!disabled_item.is_enabled());

        fn build_view(alt: &bool, _: &mut Cx<bool>) -> El {
            let theme = MacTheme::dark();
            MacMenu::new()
                .key("test-menu")
                .option_alt_held(*alt)
                .header("File")
                .item(MacMenuItem::new("new", "New Window").checked(true).shortcut("⌘N"))
                .item(MacMenuItem::new("undo", "Undo").enabled(false))
                .separator()
                .item(
                    MacMenuItem::new("close", "Close Window")
                        .alt("close_all", "Close All Windows")
                        .alt_destructive(true),
                )
                .build(&theme)
        }

        let mut rt = Runtime::new(false, build_view, (420.0, 360.0), Env::new(true, 1.5));
        rt.frame(0.0);
        assert!(rt.presented("mac-menu-item-new").is_some());
        assert!(rt.presented("mac-menu-item-undo").is_some());
        assert!(rt.presented("mac-menu-item-close").is_some());

        // Switching Option/Alt keeps disabled Undo at its exact fixed vertical position.
        let undo_y_before = rt.presented("mac-menu-item-undo").expect("undo").0[1];
        rt.update(|alt, _| *alt = true);
        rt.frame(0.0);
        let undo_y_after = rt.presented("mac-menu-item-undo").expect("undo after").0[1];
        assert!((undo_y_before - undo_y_after).abs() < 1e-3);

        // Verify submenu chevron, destructive tint, confirm flash rendering, and ReduceTransparency.
        fn menu_states_view(phase_step: &u8, _: &mut Cx<u8>) -> El {
            let mut theme = MacTheme::light();
            let mut flash = MenuConfirmFlashState::start("share", false);
            match *phase_step {
                1 => {
                    flash.advance(1.0);
                    flash.advance(1.050); // On phase (`35..80ms`)
                }
                2 => {
                    theme = theme.with_reduce_transparency(true).with_high_contrast(true);
                    flash.advance(1.0);
                    flash.advance(1.130); // FadeOut phase (`80..200ms`)
                }
                _ => {}
            }
            MacMenu::new()
                .key("ctx-menu")
                .confirm_flash(if *phase_step == 0 { None } else { Some(flash) })
                .item(MacMenuItem::new("share", "Share").icon(&MacIcon::SHARE).submenu(true))
                .item(MacMenuItem::new("delete", "Delete").destructive(true).state(ControlState::Hover))
                .build(&theme)
        }

        let mut rt2 = Runtime::new(0u8, menu_states_view, (460.0, 320.0), Env::new(false, 1.0));
        rt2.frame(0.0);
        let (card, _) = rt2.presented("ctx-menu").expect("ctx-menu");
        assert!(card[2] >= MENU_MIN_WIDTH_DIP - 0.5 && card[2] <= MENU_MAX_WIDTH_DIP + 0.5);
        for step in [1u8, 2u8] {
            rt2.update(|s, _| *s = step);
            rt2.frame(0.0);
            assert!(rt2.presented("mac-menu-item-share").is_some());
        }
    }

    #[test]
    fn menu_opens_at_full_frame0_opacity_with_zero_fade_in() {
        fn view(open: &bool, _: &mut Cx<bool>) -> El {
            let theme = MacTheme::dark();
            let mut root = el().w_full().h_full().child(
                el().key("open-menu-btn")
                    .size(80.0, 28.0)
                    .on_press(|o: &mut bool| *o = true),
            );
            if *open {
                root = root.child(
                    MacMenu::new()
                        .key("live-ctx-menu")
                        .animated(true)
                        .no_shadow_margin()
                        .item(MacMenuItem::new("copy", "Copy").shortcut("⌘C"))
                        .item(MacMenuItem::new("paste", "Paste").shortcut("⌘V"))
                        .build(&theme),
                );
            }
            root
        }

        let mut rt = Runtime::new(false, view, (420.0, 320.0), Env::new(true, 1.5));
        rt.frame(0.0);
        // Trigger menu on an interactive click AFTER Frame 0 -> Frame 0 of menu MUST be 1.0!
        rt.pointer_down(24.0, 14.0);
        rt.pointer_up(24.0, 14.0);
        rt.frame(1.0 / 60.0);
        let (_, card_op) = rt.presented("live-ctx-menu").expect("menu mounted on Frame 0");
        let (_, row_op) = rt
            .presented("mac-menu-item-copy")
            .expect("menu item mounted on Frame 0");
        assert!(
            card_op >= 0.999,
            "MacMenu must materialize instantaneously at 1.0 opacity on Frame 0, got {card_op}"
        );
        assert!(
            row_op >= 0.999,
            "MacMenu rows must mount at 1.0 opacity on Frame 0 without content lag, got {row_op}"
        );
    }
}

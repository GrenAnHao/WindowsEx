//! macOS 26-style frosted-glass floating Apps Launcher (`apps_launcher_view`) built purely with
//! declarative Rune primitives: immediate search bar, 8 category filter chips (`All` + 7
//! categories), Recently Launched row (`<= 6`), virtualized scrollable 6-column application grid,
//! keyboard arrow/`Enter`/`Escape` navigation, mouse-wheel scrolling, right-click "Pin to Dock" /
//! "Unpin from Dock" in-window menu, and mandatory `Reduce Motion` compliance (`<= 80 ms` pure
//! opacity fade or instant snap).

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use macos_kit::containers::scroll::{
    SCROLLBAR_MIN_THUMB_DIP, SCROLLBAR_THUMB_EXPANDED_WIDTH_DIP,
};
use macos_kit::icons::MacIcon;
use macos_kit::tokens::sizes::{
    CAPSULE_RADIUS_DIP, SCROLLBAR_INSET_DIP, SCROLLBAR_THUMB_REST_WIDTH_DIP,
};
use rune::{
    Align, Anim, Color, Cx, Drag, El, Icon, Key, KeyEvent, Live, Phase, Pixels, ScrollFade,
    ScrollPos, ScrollSpec, Shadow, Spring, SurfaceFit, TextEdit, TextStyle, Tx, col, el, icon, row,
    spacer, text, text_input,
};

use crate::colors::{
    FloatingElevation, GlassMaterialVariant, accent_blue, accent_blue_for,
    apply_floating_elevation_shadow, apply_glass_surface,
    apply_popover_dual_hairline_bezel_with_accessibility, fallback_monogram,
    fallback_tile_gradient, fg_muted, fg_primary, fg_secondary, popover_card_border,
    popover_card_fill, popover_hover_fill, popover_separator, srgb_rgba,
};
use crate::i18n::UiLocale;
use crate::motion::{PANEL_POP_INITIAL_SCALE, SPRING_PANEL_POP, ShellMotionProfile};
use crate::motion_config::MotionConfig;
use crate::state::load_straight_rgba;
pub use crate::tokens::{
    APPS_LAUNCHER_CHIPS_HEIGHT_DIP, APPS_LAUNCHER_CORNER_RADIUS_DIP, APPS_LAUNCHER_GRID_COLUMNS,
    APPS_LAUNCHER_HEIGHT_DIP, APPS_LAUNCHER_INNER_RADIUS_DIP, APPS_LAUNCHER_MAX_RECENT,
    APPS_LAUNCHER_PADDING_DIP, APPS_LAUNCHER_RECENT_SECTION_HEIGHT_DIP,
    APPS_LAUNCHER_SCROLLBAR_GUTTER_DIP, APPS_LAUNCHER_SEARCH_HEIGHT_DIP,
    APPS_LAUNCHER_SECTION_HEADER_HEIGHT_DIP, APPS_LAUNCHER_TILE_GAP_DIP,
    APPS_LAUNCHER_TILE_HEIGHT_DIP, APPS_LAUNCHER_TILE_ICON_SIZE_DIP, APPS_LAUNCHER_TILE_WIDTH_DIP,
    APPS_LAUNCHER_WIDTH_DIP, POPOVER_SHADOW_MARGIN_DIP, POPOVER_SOFT_CLIP_BOTTOM_DIP,
    POPOVER_SOFT_CLIP_EDGE_DIP,
};

const APPS_LAUNCHER_SCROLL_KEY: &str = "apps-launcher-grid-scroll";

static LAUNCHER_PIN_ICON: Icon = Icon {
    name: "apps-launcher-pin",
    view: 16.0,
    body: r#"<path d="M5.5 2.5h5l-.8 4.2 2.1 2.1v1.2H8.6v3.5L8 14.5l-.6-1V10H4.2V8.8l2.1-2.1-.8-4.2z" fill="currentColor"/>"#,
};

/// Application category filter chip inside [`AppsLauncherState`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum AppsLauncherCategory {
    #[default]
    All,
    Productivity,
    Utilities,
    Developer,
    Media,
    Social,
    Games,
    System,
}

impl AppsLauncherCategory {
    /// Complete ordered list of category filter chips (`All` + 7 categories).
    pub const ALL: [Self; 8] = [
        Self::All,
        Self::Productivity,
        Self::Utilities,
        Self::Developer,
        Self::Media,
        Self::Social,
        Self::Games,
        Self::System,
    ];

    /// Canonical stable identifier (`"all"`, `"productivity"`, ...).
    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Productivity => "productivity",
            Self::Utilities => "utilities",
            Self::Developer => "developer",
            Self::Media => "media",
            Self::Social => "social",
            Self::Games => "games",
            Self::System => "system",
        }
    }

    /// Parses a category identifier case-insensitively, defaulting to [`Self::All`].
    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "productivity" => Self::Productivity,
            "utilities" => Self::Utilities,
            "developer" => Self::Developer,
            "media" => Self::Media,
            "social" => Self::Social,
            "games" => Self::Games,
            "system" => Self::System,
            _ => Self::All,
        }
    }

    /// Returns the localized chip label for `locale`.
    #[inline]
    pub const fn label(self, locale: UiLocale) -> &'static str {
        let s = locale.strings();
        match self {
            Self::All => s.apps_cat_all,
            Self::Productivity => s.apps_cat_productivity,
            Self::Utilities => s.apps_cat_utilities,
            Self::Developer => s.apps_cat_developer,
            Self::Media => s.apps_cat_media,
            Self::Social => s.apps_cat_social,
            Self::Games => s.apps_cat_games,
            Self::System => s.apps_cat_system,
        }
    }
}

/// One application entry displayed inside the Apps Launcher grid or Recently Launched row.
#[derive(Clone)]
pub struct AppsLauncherItem {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    /// Optional space-separated search keywords / Pinyin initials used by local filtering.
    pub search_keywords: String,
    pub category: AppsLauncherCategory,
    pub is_pinned: bool,
    pub icon: Pixels,
    pub has_icon: bool,
}

impl AppsLauncherItem {
    /// Creates a new application item with a stylized fallback monogram tile.
    pub fn new(
        id: impl Into<String>,
        title: impl Into<String>,
        category: AppsLauncherCategory,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            subtitle: String::new(),
            search_keywords: String::new(),
            category,
            is_pinned: false,
            icon: Pixels::new(),
            has_icon: false,
        }
    }

    /// Attaches an optional subtitle label.
    pub fn with_subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = subtitle.into();
        self
    }

    /// Attaches optional search keywords / Pinyin initials for local filtering.
    pub fn with_keywords(mut self, keywords: impl Into<String>) -> Self {
        self.search_keywords = keywords.into();
        self
    }

    /// Sets whether this application is currently pinned to the Dock.
    pub fn with_pinned(mut self, pinned: bool) -> Self {
        self.is_pinned = pinned;
        self
    }

    /// Loads straight-alpha sRGB RGBA8 icon pixels into this item's [`Pixels`] handle.
    pub fn set_straight_rgba(&mut self, width: u32, height: u32, rgba: Vec<u8>) {
        if load_straight_rgba(&self.icon, width, height, rgba) {
            self.has_icon = true;
        }
    }

    /// Creates an application item pre-populated with straight-alpha RGBA8 icon pixels.
    pub fn with_straight_rgba(
        id: impl Into<String>,
        title: impl Into<String>,
        category: AppsLauncherCategory,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    ) -> Self {
        let mut item = Self::new(id, title, category);
        item.set_straight_rgba(width, height, rgba);
        item
    }
}

/// Callback receiving a string identifier (e.g. launched app ID).
pub type AppsLauncherStringCallback = Arc<dyn Fn(&str) + Send + Sync>;
/// Callback invoked when the search query or selected category changes.
pub type AppsLauncherQueryCallback = Arc<dyn Fn(&str, AppsLauncherCategory) + Send + Sync>;
/// Callback invoked with `(app_id, should_pin)` when toggling Pin/Unpin from a tile context menu.
pub type AppsLauncherPinCallback = Arc<dyn Fn(&str, bool) + Send + Sync>;
/// Zero-argument Apps Launcher callback (e.g. dismiss).
pub type AppsLauncherSimpleCallback = Arc<dyn Fn() + Send + Sync>;
/// Callback invoked with the first visible grid item index when scrolling changes the viewport.
pub type AppsLauncherVisibleStartCallback = Arc<dyn Fn(usize) + Send + Sync>;

/// Action callbacks emitted by [`apps_launcher_view`].
#[derive(Clone, Default)]
pub struct AppsLauncherCallbacks {
    /// Fired whenever search text or active category changes (for `SpotlightIndexer` integration).
    pub on_query_or_category_change: Option<AppsLauncherQueryCallback>,
    /// Fired with the activated application's `id` on click or `Enter`.
    pub on_launch_app: Option<AppsLauncherStringCallback>,
    /// Fired with `(app_id, should_pin)` when choosing "Pin to Dock" (`true`) or "Unpin from Dock"
    /// (`false`) from a tile's right-click menu.
    pub on_toggle_pin_app: Option<AppsLauncherPinCallback>,
    /// Fired when `Escape` dismisses the Apps Launcher window.
    pub on_dismiss: Option<AppsLauncherSimpleCallback>,
    /// Fired with the first visible grid item index when wheel/keyboard scrolling moves the grid.
    pub on_visible_range_change: Option<AppsLauncherVisibleStartCallback>,
}

/// Complete state owned by the floating frosted-glass Apps Launcher Rune window.
pub struct AppsLauncherState {
    pub query: TextEdit,
    pub selected_category: AppsLauncherCategory,
    pub all_apps: Vec<AppsLauncherItem>,
    pub filtered_apps: Option<Vec<AppsLauncherItem>>,
    pub recent_apps: Vec<AppsLauncherItem>,
    pub selected_index: usize,
    /// Only draws the keyboard-selection ring after Arrow-key navigation so scrolling never
    /// flashes or bolds tiles under a stationary pointer.
    pub keyboard_nav_active: bool,
    pub scroll_offset_y: f32,
    pub dark: bool,
    pub is_open: bool,
    pub reduce_motion: bool,
    pub reduce_transparency: bool,
    pub motion_config: MotionConfig,
    pub locale: UiLocale,
    pub shadow_margin_dip: f32,
    /// When `true`, [`Self::visible_apps`] renders `filtered_apps` directly (populated externally
    /// by `SpotlightIndexer::search_launcher_apps_localized`); when `false`, filters `all_apps` locally.
    pub external_filtering: bool,
    pub context_menu_app_id: Option<String>,
    pub context_menu_anchor_dip: [f32; 2],
    pub callbacks: AppsLauncherCallbacks,
    pub(crate) open_generation: u64,
    pub(crate) enter_scale: Live<f32>,
    pub(crate) enter_opacity: Live<f32>,
    pub(crate) live_scroll_pos: Arc<Mutex<ScrollPos>>,
    pub(crate) last_reported_vis_idx: Arc<AtomicUsize>,
    pub(crate) scrollbar_hovered: Arc<AtomicBool>,
    pub(crate) scrollbar_dragging: Arc<AtomicBool>,
    pub(crate) scrollbar_grab_y_dip: f32,
    pub(crate) scrollbar_thumb_rect: Live<[f32; 4]>,
    pub(crate) scrollbar_thumb_fill: Live<Color>,
    pub(crate) scrollbar_track_fill: Live<Color>,
    pub(crate) scrollbar_opacity: Live<f32>,
}

impl Default for AppsLauncherState {
    fn default() -> Self {
        Self::new(AppsLauncherCallbacks::default())
    }
}

impl AppsLauncherState {
    /// Creates a new `AppsLauncherState` with an immediately focused search field and `20 DIP`
    /// outer shadow margin.
    pub fn new(callbacks: AppsLauncherCallbacks) -> Self {
        let mut query = TextEdit::new("");
        query.focused = true;
        Self {
            query,
            selected_category: AppsLauncherCategory::All,
            all_apps: Vec::new(),
            filtered_apps: None,
            recent_apps: Vec::new(),
            selected_index: 0,
            keyboard_nav_active: false,
            scroll_offset_y: 0.0,
            dark: true,
            is_open: true,
            reduce_motion: false,
            reduce_transparency: false,
            motion_config: MotionConfig::default(),
            locale: UiLocale::default(),
            shadow_margin_dip: POPOVER_SHADOW_MARGIN_DIP,
            external_filtering: false,
            context_menu_app_id: None,
            context_menu_anchor_dip: [0.0, 0.0],
            callbacks,
            open_generation: 0,
            enter_scale: Live::new(1.0),
            enter_opacity: Live::new(1.0),
            live_scroll_pos: Arc::new(Mutex::new(ScrollPos::default())),
            last_reported_vis_idx: Arc::new(AtomicUsize::new(0)),
            scrollbar_hovered: Arc::new(AtomicBool::new(false)),
            scrollbar_dragging: Arc::new(AtomicBool::new(false)),
            scrollbar_grab_y_dip: 0.0,
            scrollbar_thumb_rect: Live::new([0.0; 4]),
            scrollbar_thumb_fill: Live::new(scrollbar_thumb_color(true, false, false)),
            scrollbar_track_fill: Live::new(Color::TRANSPARENT),
            scrollbar_opacity: Live::new(0.0),
        }
    }

    /// Returns the logical `(width_dip, height_dip)` of the frosted-glass Apps card itself.
    #[inline]
    pub const fn card_size_dip(&self) -> (f32, f32) {
        (APPS_LAUNCHER_WIDTH_DIP, APPS_LAUNCHER_HEIGHT_DIP)
    }

    /// Returns the full host-window logical `(width_dip, height_dip)` including symmetric
    /// [`Self::shadow_margin_dip`] headroom on every side.
    #[inline]
    pub fn window_size_dip(&self) -> (f32, f32) {
        let m = self.shadow_margin_dip.max(0.0);
        (
            APPS_LAUNCHER_WIDTH_DIP + 2.0 * m,
            APPS_LAUNCHER_HEIGHT_DIP + 2.0 * m,
        )
    }

    /// Configures the transparent outer shadow margin (in DIPs, `>= 20.0 DIP` recommended).
    pub fn set_shadow_margin_dip(&mut self, margin_dip: f32) {
        self.shadow_margin_dip = if margin_dip.is_finite() {
            margin_dip.max(0.0)
        } else {
            0.0
        };
    }

    /// Updates the active display locale.
    pub fn set_locale(&mut self, locale: UiLocale) {
        self.locale = locale;
    }

    /// Updates `reduce_motion` and immediately snaps any spatial scale to `1.0` when enabled.
    pub fn set_reduce_motion(&mut self, reduce_motion: bool) {
        self.reduce_motion = reduce_motion;
        if reduce_motion {
            self.enter_scale.snap(1.0);
        }
    }

    /// Updates `reduce_transparency` (Windows Transparency Effects Off / High Contrast).
    pub fn set_reduce_transparency(&mut self, reduce_transparency: bool) {
        self.reduce_transparency = reduce_transparency;
    }

    /// Updates the 3-tier [`MotionConfig`] controlling Reduce Motion opacity fade timing.
    pub fn set_motion_config(&mut self, cfg: MotionConfig) {
        self.motion_config = cfg;
    }

    /// Returns the current search query text.
    #[inline]
    pub fn query_text(&self) -> &str {
        &self.query.text
    }

    /// Replaces the full application catalog snapshot (from `SpotlightIndexer::list_apps_snapshot`).
    pub fn set_all_apps(&mut self, apps: Vec<AppsLauncherItem>) {
        self.all_apps = apps;
        self.clamp_selection_and_scroll();
    }

    /// Replaces the externally ranked filtered application list (from `SpotlightIndexer::search_apps_localized`)
    /// and switches [`Self::external_filtering`] to `true`.
    pub fn set_filtered_apps(&mut self, apps: Vec<AppsLauncherItem>) {
        self.external_filtering = true;
        self.filtered_apps = Some(apps);
        self.clamp_selection_and_scroll();
    }

    /// Replaces the Recently Launched row (capped at `APPS_LAUNCHER_MAX_RECENT = 6`).
    pub fn set_recent_apps(&mut self, mut recent: Vec<AppsLauncherItem>) {
        recent.truncate(APPS_LAUNCHER_MAX_RECENT);
        self.recent_apps = recent;
        self.clamp_selection_and_scroll();
    }

    /// Synchronizes `is_pinned` flags across `all_apps`, `filtered_apps`, and `recent_apps`
    /// without resetting search text, scroll offset, or selection.
    pub fn set_pinned_app_ids(&mut self, pinned_ids: &HashSet<String>) {
        let sync_slice = |items: &mut [AppsLauncherItem]| {
            for item in items {
                item.is_pinned = pinned_ids.contains(&item.id);
            }
        };
        sync_slice(&mut self.all_apps);
        if let Some(ref mut filtered) = self.filtered_apps {
            sync_slice(filtered);
        }
        sync_slice(&mut self.recent_apps);
    }

    /// Hydrates a lazily decoded straight-alpha RGBA8 icon into every matching entry across
    /// `all_apps`, `filtered_apps`, and `recent_apps`. Returns `true` if any item matched.
    pub fn update_app_icon_rgba(
        &mut self,
        app_id: &str,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    ) -> bool {
        let mut matched = false;
        for item in &mut self.all_apps {
            if item.id == app_id {
                item.set_straight_rgba(width, height, rgba.clone());
                matched = true;
            }
        }
        if let Some(ref mut filtered) = self.filtered_apps {
            for item in filtered {
                if item.id == app_id {
                    item.set_straight_rgba(width, height, rgba.clone());
                    matched = true;
                }
            }
        }
        for item in &mut self.recent_apps {
            if item.id == app_id {
                item.set_straight_rgba(width, height, rgba.clone());
                matched = true;
            }
        }
        matched
    }

    /// Hydrates a batch of lazily decoded straight-alpha RGBA8 icons in a single UI update pass.
    /// Returns the number of updates that matched at least one tile.
    pub fn update_app_icons_batch(
        &mut self,
        updates: Vec<(String, u32, u32, Vec<u8>)>,
    ) -> usize {
        let mut applied = 0usize;
        for (app_id, width, height, rgba) in updates {
            if self.update_app_icon_rgba(&app_id, width, height, rgba) {
                applied += 1;
            }
        }
        applied
    }

    /// Returns the 0-based index of the first grid item currently visible in the scrolled viewport.
    #[inline]
    pub fn first_visible_item_index(&self) -> usize {
        first_visible_item_index_for_offset(self.current_scroll_offset_y())
    }

    /// Returns the live native scroll offset reported by Rune (or the tracked `scroll_offset_y`
    /// before the first native layout pass).
    #[inline]
    pub fn current_scroll_offset_y(&self) -> f32 {
        let live_y = self
            .live_scroll_pos
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .offset[1];
        if live_y > 0.0 {
            live_y
        } else {
            self.scroll_offset_y.max(0.0)
        }
    }

    fn notify_visible_range_changed(&self) {
        let idx = self.first_visible_item_index();
        self.last_reported_vis_idx.store(idx, Ordering::Relaxed);
        if let Some(cb) = &self.callbacks.on_visible_range_change {
            cb(idx);
        }
    }

    fn reset_scroll_tracking(&mut self) {
        self.scroll_offset_y = 0.0;
        self.keyboard_nav_active = false;
        self.scrollbar_hovered.store(false, Ordering::Relaxed);
        self.scrollbar_dragging.store(false, Ordering::Relaxed);
        self.scrollbar_grab_y_dip = 0.0;
        self.last_reported_vis_idx.store(0, Ordering::Relaxed);
        if let Ok(mut pos) = self.live_scroll_pos.lock() {
            pos.offset = [0.0, 0.0];
        }
        self.sync_scrollbar_visuals(true);
    }

    fn sync_scrollbar_visuals(&self, instant: bool) {
        let hovered = self.scrollbar_hovered.load(Ordering::Relaxed);
        let dragging = self.scrollbar_dragging.load(Ordering::Relaxed);
        let active = hovered || dragging;
        let thumb_color = scrollbar_thumb_color(self.dark, hovered, dragging);
        let track_color = scrollbar_track_color(self.dark, active);
        if instant {
            self.scrollbar_thumb_fill.snap(thumb_color);
            self.scrollbar_track_fill.snap(track_color);
        } else {
            self.scrollbar_thumb_fill.set(thumb_color);
            self.scrollbar_track_fill.set(track_color);
        }
        let pos = self.effective_scroll_pos();
        if let Some((top, h, _)) =
            compute_scrollbar_thumb_metrics(pos, SCROLLBAR_INSET_DIP, SCROLLBAR_MIN_THUMB_DIP)
        {
            let rect = scrollbar_thumb_rect_for(top, h, active);
            if instant {
                self.scrollbar_thumb_rect.snap(rect);
                self.scrollbar_opacity.snap(1.0);
            } else {
                self.scrollbar_thumb_rect.set(rect);
                self.scrollbar_opacity.set(1.0);
            }
        } else {
            self.scrollbar_opacity.snap(0.0);
            self.scrollbar_thumb_rect.snap([0.0; 4]);
        }
    }

    fn effective_scroll_pos(&self) -> ScrollPos {
        let live = *self
            .live_scroll_pos
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if live.drawn[1] > 1.0 || live.viewport[1] > 1.0 {
            live
        } else {
            let vp_h = self.grid_viewport_height_dip();
            let max_y = self.max_scroll_offset_y();
            let mut fallback = ScrollPos::default();
            fallback.offset = [0.0, self.scroll_offset_y.clamp(0.0, max_y)];
            fallback.max = [0.0, max_y];
            fallback.viewport = [APPS_LAUNCHER_WIDTH_DIP - APPS_LAUNCHER_PADDING_DIP * 2.0, vp_h];
            fallback.drawn = fallback.viewport;
            fallback
        }
    }

    /// Resets transient search/category/scroll/menu state, bumps `open_generation` for clean
    /// remount across `release_gpu_when_closed()`, and arms entrance transition (`Reduce Motion`
    /// collapses scale to `1.0` with `<= 80 ms` pure opacity fade).
    pub fn reset_for_open(&mut self) {
        self.query.clear();
        self.query.focused = true;
        self.selected_category = AppsLauncherCategory::All;
        self.filtered_apps = None;
        self.selected_index = 0;
        self.context_menu_app_id = None;
        self.reset_scroll_tracking();
        self.is_open = true;
        self.open_generation = self.open_generation.wrapping_add(1);
        let init_scale = if self.reduce_motion {
            1.0
        } else {
            PANEL_POP_INITIAL_SCALE
        };
        self.enter_scale.snap(init_scale);
        self.enter_opacity.snap(0.0);
    }

    /// Marks the Apps Launcher closed and clears transient menu/search state.
    pub fn close(&mut self) {
        self.query.clear();
        self.context_menu_app_id = None;
        self.selected_index = 0;
        self.reset_scroll_tracking();
        self.is_open = false;
        self.enter_scale.snap(if self.reduce_motion {
            1.0
        } else {
            PANEL_POP_INITIAL_SCALE
        });
        self.enter_opacity.snap(0.0);
    }

    /// Immediately settles entrance scale and opacity to `1.0` for deterministic headless snapshots.
    pub fn snap_open_settled(&mut self) {
        self.is_open = true;
        self.enter_scale.snap(1.0);
        self.enter_opacity.snap(1.0);
        self.sync_scrollbar_visuals(true);
    }

    /// Updates the search query, resets scroll & selection, dismisses any tile context menu, and
    /// notifies `on_query_or_category_change`.
    pub fn set_query(&mut self, value: impl Into<String>) {
        self.query.replace_text(value);
        self.query.focused = true;
        self.selected_index = 0;
        self.context_menu_app_id = None;
        self.reset_scroll_tracking();
        if let Some(cb) = &self.callbacks.on_query_or_category_change {
            cb(&self.query.text, self.selected_category);
        }
    }

    /// Switches the active category filter chip, resets scroll & selection, dismisses any tile
    /// context menu, keeps search focus active for immediate typing/Escape, and notifies
    /// `on_query_or_category_change`.
    pub fn set_category(&mut self, category: AppsLauncherCategory) {
        self.selected_category = category;
        self.query.focused = true;
        self.selected_index = 0;
        self.context_menu_app_id = None;
        self.reset_scroll_tracking();
        if let Some(cb) = &self.callbacks.on_query_or_category_change {
            cb(&self.query.text, self.selected_category);
        }
    }

    /// Returns `true` when the dedicated Recently Launched row is visible (empty query, `All`
    /// category selected, and at least one recent launch recorded).
    #[inline]
    pub fn should_show_recent_row(&self) -> bool {
        self.query.text.trim().is_empty()
            && self.selected_category == AppsLauncherCategory::All
            && !self.recent_apps.is_empty()
    }

    /// Returns the currently visible application tiles in display order.
    ///
    /// When [`Self::external_filtering`] is `true` and [`Self::filtered_apps`] is `Some`, returns
    /// those pre-ranked items directly; otherwise filters [`Self::all_apps`] locally (non-empty
    /// search queries override category filtering across all installed apps per spec).
    pub fn visible_apps(&self) -> Vec<&AppsLauncherItem> {
        if self.external_filtering
            && let Some(ref filtered) = self.filtered_apps
        {
            return filtered.iter().collect();
        }
        let q = self.query.text.trim().to_ascii_lowercase();
        self.all_apps
            .iter()
            .filter(|item| {
                if !q.is_empty() {
                    item.title.to_ascii_lowercase().contains(&q)
                        || item.subtitle.to_ascii_lowercase().contains(&q)
                        || item.id.to_ascii_lowercase().contains(&q)
                        || item.search_keywords.to_ascii_lowercase().contains(&q)
                } else {
                    self.selected_category == AppsLauncherCategory::All
                        || item.category == self.selected_category
                }
            })
            .collect()
    }

    /// Available logical viewport height (DIPs) for the scrollable application grid inside the card.
    pub fn grid_viewport_height_dip(&self) -> f32 {
        let mut used = APPS_LAUNCHER_PADDING_DIP * 2.0
            + APPS_LAUNCHER_SEARCH_HEIGHT_DIP
            + 8.0
            + APPS_LAUNCHER_CHIPS_HEIGHT_DIP
            + 8.0
            + APPS_LAUNCHER_SECTION_HEADER_HEIGHT_DIP
            + 6.0;
        if self.should_show_recent_row() {
            used += APPS_LAUNCHER_RECENT_SECTION_HEIGHT_DIP + 10.0;
        }
        (APPS_LAUNCHER_HEIGHT_DIP - used).max(APPS_LAUNCHER_TILE_HEIGHT_DIP)
    }

    /// Total logical content height (DIPs) of the visible multi-column application grid.
    pub fn grid_content_height_dip(&self) -> f32 {
        let count = self.visible_apps().len();
        if count == 0 {
            return 0.0;
        }
        let rows = count.div_ceil(APPS_LAUNCHER_GRID_COLUMNS);
        (rows as f32) * APPS_LAUNCHER_TILE_HEIGHT_DIP
            + (rows.saturating_sub(1) as f32) * APPS_LAUNCHER_TILE_GAP_DIP
    }

    /// Maximum valid vertical scroll offset (DIPs) for the application grid (`>= 0.0`).
    #[inline]
    pub fn max_scroll_offset_y(&self) -> f32 {
        (self.grid_content_height_dip() - self.grid_viewport_height_dip()).max(0.0)
    }

    /// Scrolls the application grid vertically by `wheel_dy` logical points (DIPs, matching Rune's
    /// `WheelEvent::dy`: positive scrolls up toward `0.0`, negative scrolls down toward
    /// `max_scroll_offset_y()`).
    pub fn scroll_by_wheel(&mut self, wheel_dy: f32) {
        if !wheel_dy.is_finite() || wheel_dy.abs() < 1e-4 {
            return;
        }
        let prev_idx = self.first_visible_item_index();
        let max_scroll = self.max_scroll_offset_y();
        self.scroll_offset_y = (self.scroll_offset_y - wheel_dy).clamp(0.0, max_scroll);
        if let Ok(mut pos) = self.live_scroll_pos.lock() {
            pos.offset[1] = self.scroll_offset_y;
        }
        self.context_menu_app_id = None;
        self.sync_scrollbar_visuals(true);
        if self.first_visible_item_index() != prev_idx {
            self.notify_visible_range_changed();
        }
    }

    /// Moves keyboard selection one tile left in the application grid.
    pub fn move_left(&mut self) {
        let count = self.visible_apps().len();
        if count == 0 {
            return;
        }
        self.keyboard_nav_active = true;
        self.context_menu_app_id = None;
        self.selected_index = self.selected_index.saturating_sub(1).min(count - 1);
        self.ensure_selected_visible();
    }

    /// Moves keyboard selection one tile right in the application grid.
    pub fn move_right(&mut self) {
        let count = self.visible_apps().len();
        if count == 0 {
            return;
        }
        self.keyboard_nav_active = true;
        self.context_menu_app_id = None;
        self.selected_index = (self.selected_index + 1).min(count - 1);
        self.ensure_selected_visible();
    }

    /// Moves keyboard selection one grid row up (`-APPS_LAUNCHER_GRID_COLUMNS`).
    pub fn move_up(&mut self) {
        let count = self.visible_apps().len();
        if count == 0 {
            return;
        }
        self.keyboard_nav_active = true;
        self.context_menu_app_id = None;
        self.selected_index = self
            .selected_index
            .saturating_sub(APPS_LAUNCHER_GRID_COLUMNS)
            .min(count - 1);
        self.ensure_selected_visible();
    }

    /// Moves keyboard selection one grid row down (`+APPS_LAUNCHER_GRID_COLUMNS`).
    pub fn move_down(&mut self) {
        let count = self.visible_apps().len();
        if count == 0 {
            return;
        }
        self.keyboard_nav_active = true;
        self.context_menu_app_id = None;
        self.selected_index = (self.selected_index + APPS_LAUNCHER_GRID_COLUMNS).min(count - 1);
        self.ensure_selected_visible();
    }

    /// Launches the currently selected visible application tile via `callbacks.on_launch_app`.
    pub fn activate_selected(&self) {
        let visible = self.visible_apps();
        if let Some(item) = visible.get(self.selected_index)
            && let Some(cb) = &self.callbacks.on_launch_app
        {
            cb(&item.id);
        }
    }

    /// Opens the in-card right-click "Pin to Dock" / "Unpin from Dock" action menu for `app_id`
    /// clamped safely inside the Apps Launcher card bounds.
    pub fn open_tile_context_menu(
        &mut self,
        app_id: impl Into<String>,
        anchor_x_dip: f32,
        anchor_y_dip: f32,
    ) {
        let menu_w = 176.0_f32;
        let menu_h = 38.0_f32;
        let x = anchor_x_dip.clamp(12.0, (APPS_LAUNCHER_WIDTH_DIP - menu_w - 12.0).max(12.0));
        let y = anchor_y_dip.clamp(12.0, (APPS_LAUNCHER_HEIGHT_DIP - menu_h - 12.0).max(12.0));
        self.context_menu_app_id = Some(app_id.into());
        self.context_menu_anchor_dip = [x, y];
    }

    /// Dismisses any open in-card tile context menu without closing the Apps Launcher window.
    pub fn dismiss_tile_context_menu(&mut self) {
        self.context_menu_app_id = None;
        self.query.focused = true;
    }

    /// Returns whether `app_id` is currently marked pinned in this state.
    pub fn is_app_pinned(&self, app_id: &str) -> bool {
        self.all_apps
            .iter()
            .chain(self.filtered_apps.iter().flatten())
            .chain(self.recent_apps.iter())
            .find(|it| it.id == app_id)
            .is_some_and(|it| it.is_pinned)
    }

    /// Toggles pin state for the active right-click menu target, updating local badges
    /// optimistically and emitting `callbacks.on_toggle_pin_app(app_id, should_pin)` without
    /// closing the Apps Launcher window.
    pub fn trigger_context_menu_pin_toggle(&mut self) -> Option<(String, bool)> {
        let app_id = self.context_menu_app_id.take()?;
        self.query.focused = true;
        let next_pinned = !self.is_app_pinned(&app_id);
        for item in &mut self.all_apps {
            if item.id == app_id {
                item.is_pinned = next_pinned;
            }
        }
        if let Some(ref mut filtered) = self.filtered_apps {
            for item in filtered {
                if item.id == app_id {
                    item.is_pinned = next_pinned;
                }
            }
        }
        for item in &mut self.recent_apps {
            if item.id == app_id {
                item.is_pinned = next_pinned;
            }
        }
        if let Some(cb) = &self.callbacks.on_toggle_pin_app {
            cb(&app_id, next_pinned);
        }
        Some((app_id, next_pinned))
    }

    fn ensure_selected_visible(&mut self) {
        let prev_idx = self.first_visible_item_index();
        let row_idx = self.selected_index / APPS_LAUNCHER_GRID_COLUMNS;
        let row_pitch = APPS_LAUNCHER_TILE_HEIGHT_DIP + APPS_LAUNCHER_TILE_GAP_DIP;
        let row_top = (row_idx as f32) * row_pitch;
        let row_bottom = row_top + APPS_LAUNCHER_TILE_HEIGHT_DIP;
        let viewport_h = self.grid_viewport_height_dip();
        if row_top < self.scroll_offset_y {
            self.scroll_offset_y = row_top;
        } else if row_bottom > self.scroll_offset_y + viewport_h {
            self.scroll_offset_y = (row_bottom - viewport_h).max(0.0);
        }
        self.scroll_offset_y = self.scroll_offset_y.clamp(0.0, self.max_scroll_offset_y());
        if self.first_visible_item_index() != prev_idx {
            self.notify_visible_range_changed();
        }
    }

    fn clamp_selection_and_scroll(&mut self) {
        let count = self.visible_apps().len();
        if count == 0 {
            self.selected_index = 0;
        } else if self.selected_index >= count {
            self.selected_index = count - 1;
        }
        self.scroll_offset_y = self.scroll_offset_y.clamp(0.0, self.max_scroll_offset_y());
        self.sync_scrollbar_visuals(true);
    }
}

#[inline]
fn first_visible_item_index_for_offset(scroll_y: f32) -> usize {
    let row_pitch = APPS_LAUNCHER_TILE_HEIGHT_DIP + APPS_LAUNCHER_TILE_GAP_DIP;
    if row_pitch <= 0.0 || !scroll_y.is_finite() {
        return 0;
    }
    let first_row = (scroll_y / row_pitch).floor().max(0.0) as usize;
    first_row.saturating_mul(APPS_LAUNCHER_GRID_COLUMNS)
}

#[inline]
fn scrollbar_thumb_color(dark: bool, hovered: bool, dragging: bool) -> Color {
    if dark {
        let a = if dragging {
            0.72
        } else if hovered {
            0.54
        } else {
            0.32
        };
        Color::WHITE.alpha(a)
    } else {
        let a = if dragging {
            0.62
        } else if hovered {
            0.46
        } else {
            0.28
        };
        Color::BLACK.alpha(a)
    }
}

#[inline]
fn scrollbar_track_color(dark: bool, active: bool) -> Color {
    if !active {
        Color::TRANSPARENT
    } else if dark {
        Color::WHITE.alpha(0.07)
    } else {
        Color::BLACK.alpha(0.06)
    }
}

/// Computes `(thumb_top_dip, thumb_height_dip, travel_span_dip)` inside the vertical scrollbar
/// track for `pos`, returning `None` when the content fits without overflowing.
fn compute_scrollbar_thumb_metrics(
    pos: ScrollPos,
    pad_y: f32,
    min_thumb_h: f32,
) -> Option<(f32, f32, f32)> {
    let max_scroll = pos.max[1];
    let viewport_h = if pos.drawn[1] > 1.0 {
        pos.drawn[1]
    } else {
        pos.viewport[1]
    };
    if !max_scroll.is_finite() || !viewport_h.is_finite() || max_scroll <= 0.5 || viewport_h <= pad_y * 2.0 + 4.0 {
        return None;
    }
    let track_len = (viewport_h - pad_y * 2.0).max(1.0);
    let content_h = (viewport_h + max_scroll).max(viewport_h);
    let thumb_h = ((viewport_h / content_h) * track_len).clamp(min_thumb_h.min(track_len), track_len);
    let travel = (track_len - thumb_h).max(0.0);
    let progress = (pos.offset[1] / max_scroll).clamp(0.0, 1.0);
    let thumb_top = pad_y + progress * travel;
    Some((thumb_top, thumb_h, travel))
}

#[inline]
fn scrollbar_thumb_rect_for(top: f32, height: f32, active: bool) -> [f32; 4] {
    let w = if active {
        SCROLLBAR_THUMB_EXPANDED_WIDTH_DIP
    } else {
        SCROLLBAR_THUMB_REST_WIDTH_DIP
    };
    let x = (APPS_LAUNCHER_SCROLLBAR_GUTTER_DIP - SCROLLBAR_INSET_DIP - w).max(0.0);
    [x, top, w, height]
}

fn reveal_selected_row(state: &AppsLauncherState, tx: &mut Tx) {
    let row_idx = state.selected_index / APPS_LAUNCHER_GRID_COLUMNS;
    tx.scroll_into_view_in(APPS_LAUNCHER_SCROLL_KEY, format!("apps-grid-row-{row_idx}"));
}

fn launcher_tile_icon(item: &AppsLauncherItem, size_dip: f32, key_prefix: &str) -> El {
    // `apply_squircle_tile` renders the macOS continuous squircle at 88% of its canvas (`r = 0.44`)
    // leaving symmetric shadow headroom around the perimeter. Match fallback monogram tiles to the
    // exact same 88% visual footprint centered inside `size_dip x size_dip` so every tile aligns.
    let visual_sq = (size_dip * 0.88).round();
    let radius = (visual_sq * 10.0 / 44.0).clamp(6.0, 12.0);
    let base = if item.has_icon {
        el().key(format!("{key_prefix}-img-{}", item.id))
            .size(size_dip, size_dip)
            .pixels_fit(&item.icon, SurfaceFit::Fit)
            .surface_anchor(Align::Center, Align::Center)
    } else {
        let (top, bottom) = fallback_tile_gradient(&item.id);
        let letter = fallback_monogram(&item.title, &item.id);
        let font_sz = (visual_sq * 0.44).clamp(12.0, 22.0);
        el().key(format!("{key_prefix}-fallback-{}", item.id))
            .size(size_dip, size_dip)
            .center()
            .child(
                el().size(visual_sq, visual_sq)
                    .center()
                    .radius(radius)
                    .continuous_corners()
                    .gradient(top, bottom)
                    .border_gradient(1.0, Color::WHITE.alpha(0.22), Color::WHITE.alpha(0.06))
                    .box_shadow(Shadow::core_animation(
                        0.0,
                        2.0,
                        5.0,
                        Color::BLACK.alpha(0.26),
                    ))
                    .child(
                        text(letter)
                            .font(TextStyle::new(font_sz, 680.0))
                            .color(Color::WHITE.alpha(0.95)),
                    ),
            )
    };
    if item.is_pinned {
        let inset = (size_dip - visual_sq) * 0.5;
        base.child(
            el().key(format!("{key_prefix}-pinned-dot-{}", item.id))
                .absolute(size_dip - inset - 11.0, (inset - 2.0).max(-1.0))
                .size(13.0, 13.0)
                .center()
                .radius(6.5)
                .fill(accent_blue().alpha(0.95))
                .border(1.0, Color::WHITE.alpha(0.45))
                .child(icon(&LAUNCHER_PIN_ICON, 8.0).color(Color::WHITE)),
        )
    } else {
        base
    }
}

/// Declarative Rune view for the macOS 26-style frosted-glass floating Apps Launcher window.
pub fn apps_launcher_view(s: &AppsLauncherState, cx: &mut Cx<AppsLauncherState>) -> El {
    let dark = s.dark;
    let scale = cx.env().scale.max(0.5);
    let strings = s.locale.strings();
    let primary = fg_primary(dark);
    let secondary = fg_secondary(dark);
    let muted = fg_muted(dark);
    let hover_bg = popover_hover_fill(dark);
    let sep = popover_separator(dark);
    let card_well = popover_card_fill(dark);
    let card_border = popover_card_border(dark);

    // 1. Top search input capsule (focused immediately on open).
    let caret_blue = accent_blue_for(dark);
    let search_input = text_input(
        &s.query,
        TextStyle::new(15.0, 460.0).lh(20.0),
    )
    .key("apps-launcher-search-input")
    .label(strings.apps_launcher_title)
    .single_line()
    .grow(1.0)
    .color(primary)
    .caret(caret_blue, caret_blue.alpha(0.32))
    .placeholder(strings.apps_search_placeholder, muted)
    .on_edit(|state: &mut AppsLauncherState| &mut state.query)
    .on_input_key(
        |state: &mut AppsLauncherState, ev: &KeyEvent, tx: &mut Tx| match ev.key {
            Key::Down => {
                state.move_down();
                reveal_selected_row(state, tx);
                true
            }
            Key::Up => {
                state.move_up();
                reveal_selected_row(state, tx);
                true
            }
            Key::Left if state.query.text.is_empty() => {
                state.move_left();
                reveal_selected_row(state, tx);
                true
            }
            Key::Right if state.query.text.is_empty() => {
                state.move_right();
                reveal_selected_row(state, tx);
                true
            }
            Key::Escape => {
                if state.context_menu_app_id.is_some() {
                    state.dismiss_tile_context_menu();
                } else if let Some(cb) = &state.callbacks.on_dismiss {
                    cb();
                }
                true
            }
            _ => false,
        },
    )
    .on_input_change(|state: &mut AppsLauncherState, tx: &mut Tx| {
        state.selected_index = 0;
        state.context_menu_app_id = None;
        state.reset_scroll_tracking();
        tx.scroll_to_instant(APPS_LAUNCHER_SCROLL_KEY, 0.0, 0.0);
        if let Some(cb) = &state.callbacks.on_query_or_category_change {
            cb(&state.query.text, state.selected_category);
        }
    })
    .on_submit(|state: &mut AppsLauncherState, _tx: &mut Tx| {
        state.activate_selected();
    });

    let search_bar = row()
        .key("apps-launcher-search-bar")
        .w_full()
        .h(APPS_LAUNCHER_SEARCH_HEIGHT_DIP)
        .px(12.0)
        .gap(9.0)
        .center_y()
        .radius(APPS_LAUNCHER_INNER_RADIUS_DIP)
        .continuous_corners()
        .fill(card_well)
        .border(1.0, card_border)
        .child(icon(&MacIcon::SEARCH, 16.0).color(secondary))
        .child(search_input);

    // 2. Category filter chips (`All` + 7 categories).
    let mut chips_row = row()
        .key("apps-launcher-chips")
        .w_full()
        .h(APPS_LAUNCHER_CHIPS_HEIGHT_DIP)
        .gap(6.0)
        .center_y()
        .hover_motion_within(Anim::INSTANT, Anim::INSTANT);

    for category in AppsLauncherCategory::ALL {
        let active = s.selected_category == category;
        let label = category.label(s.locale);
        let chip = row()
            .key(format!("apps-cat-{}", category.as_str()))
            .role("tab")
            .label(label)
            .h(26.0)
            .px(10.0)
            .center()
            .radius(13.0)
            .fill(if active {
                accent_blue().alpha(0.92)
            } else if dark {
                Color::WHITE.alpha(0.08)
            } else {
                srgb_rgba(0, 0, 0, 0.06)
            })
            .border(
                1.0,
                if active {
                    Color::WHITE.alpha(0.22)
                } else {
                    card_border
                },
            )
            .hover(if active {
                Color::TRANSPARENT
            } else {
                hover_bg
            })
            .hit()
            .on_press_tx(move |state: &mut AppsLauncherState, tx: &mut Tx| {
                state.set_category(category);
                tx.scroll_to_instant(APPS_LAUNCHER_SCROLL_KEY, 0.0, 0.0);
            })
            .child(
                text(label)
                    .font(TextStyle::new(11.5, if active { 640.0 } else { 520.0 }))
                    .color(if active { Color::WHITE } else { secondary }),
            );
        chips_row = chips_row.child(chip);
    }

    // Assemble card interior vertically (`min_h(0.0)` allows the scroll viewport below to bound).
    let mut inner = col()
        .key("apps-launcher-inner")
        .w_full()
        .h_full()
        .min_h(0.0)
        .padding(APPS_LAUNCHER_PADDING_DIP)
        .gap(8.0)
        .child(search_bar)
        .child(chips_row);

    // 3. Optional Recently Launched row (up to 6 recent launches when query is empty & `All` selected).
    let show_recent = s.should_show_recent_row();
    let recent_y_base =
        APPS_LAUNCHER_PADDING_DIP + APPS_LAUNCHER_SEARCH_HEIGHT_DIP + 8.0 + APPS_LAUNCHER_CHIPS_HEIGHT_DIP + 8.0;
    if show_recent {
        let mut recent_tiles = row()
            .key("apps-launcher-recent-row")
            .w_full()
            .h(70.0)
            .gap(APPS_LAUNCHER_TILE_GAP_DIP)
            .hover_motion_within(Anim::INSTANT, Anim::INSTANT);

        for (ridx, item) in s.recent_apps.iter().take(APPS_LAUNCHER_MAX_RECENT).enumerate() {
            let app_id_click = item.id.clone();
            let app_id_sec = item.id.clone();
            let anchor_x = APPS_LAUNCHER_PADDING_DIP
                + (ridx as f32) * (APPS_LAUNCHER_TILE_WIDTH_DIP + APPS_LAUNCHER_TILE_GAP_DIP)
                + 10.0;
            let anchor_y = recent_y_base + 48.0;
            let tile = col()
                .key(format!("apps-recent-tile-{}", item.id))
                .role("button")
                .label(item.title.clone())
                .size(APPS_LAUNCHER_TILE_WIDTH_DIP, 70.0)
                .px(6.0)
                .py(6.0)
                .gap(5.0)
                .center()
                .radius(APPS_LAUNCHER_INNER_RADIUS_DIP)
                .continuous_corners()
                .fill(card_well)
                .border(1.0, card_border)
                .hover(hover_bg)
                .hit()
                .on_press(move |state: &mut AppsLauncherState| {
                    state.dismiss_tile_context_menu();
                    if let Some(cb) = &state.callbacks.on_launch_app {
                        cb(&app_id_click);
                    }
                })
                .on_secondary_press(move |state: &mut AppsLauncherState, _pt, _| {
                    state.open_tile_context_menu(app_id_sec.clone(), anchor_x, anchor_y);
                })
                .child(launcher_tile_icon(item, 38.0, "apps-recent"))
                .child(
                    text(item.title.as_str())
                        .truncate()
                        .max_w(APPS_LAUNCHER_TILE_WIDTH_DIP - 10.0)
                        .font(TextStyle::new(11.0, 520.0))
                        .color(primary),
                );
            recent_tiles = recent_tiles.child(tile);
        }

        let recent_section = col()
            .key("apps-launcher-recent-section")
            .w_full()
            .h(APPS_LAUNCHER_RECENT_SECTION_HEIGHT_DIP)
            .gap(4.0)
            .child(
                row()
                    .w_full()
                    .h(18.0)
                    .px(2.0)
                    .center_y()
                    .child(
                        text(strings.apps_recent_header)
                            .key("apps-launcher-recent-header")
                            .font(TextStyle::new(11.0, 620.0))
                            .color(muted),
                    ),
            )
            .child(recent_tiles)
            .child(el().w_full().h(1.0).fill(sep));
        inner = inner.child(recent_section);
    }

    // 4. Main application grid section header + virtualized scrollable 6-column viewport.
    let visible = s.visible_apps();
    let grid_title = if !s.query.text.trim().is_empty() || s.selected_category == AppsLauncherCategory::All {
        strings.apps_all_header
    } else {
        s.selected_category.label(s.locale)
    };
    let section_header = row()
        .key("apps-launcher-grid-header")
        .w_full()
        .h(APPS_LAUNCHER_SECTION_HEADER_HEIGHT_DIP)
        .px(2.0)
        .center_y()
        .child(
            text(grid_title)
                .font(TextStyle::new(11.0, 620.0))
                .color(muted),
        )
        .child(spacer())
        .child(
            text(visible.len().to_string())
                .key("apps-launcher-grid-count")
                .font(TextStyle::new(11.0, 560.0).features("'tnum' 1"))
                .color(muted),
        );

    let viewport_h = s.grid_viewport_height_dip();
    let grid_top_in_card = APPS_LAUNCHER_HEIGHT_DIP - APPS_LAUNCHER_PADDING_DIP - viewport_h;
    let row_pitch = APPS_LAUNCHER_TILE_HEIGHT_DIP + APPS_LAUNCHER_TILE_GAP_DIP;

    // 4a. Native GPU-accelerated Rune vertical scroll viewport (`ScrollSpec::default()`):
    // handles Chromium-grade notched wheel easing & touchpad momentum without rebuilding the view,
    // while `on_scroll_offset` keeps the draggable scrollbar thumb and icon hydrator synced in-frame.
    let watch_pos = Arc::clone(&s.live_scroll_pos);
    let watch_vis_idx = Arc::clone(&s.last_reported_vis_idx);
    let watch_vis_cb = s.callbacks.on_visible_range_change.clone();
    let watch_hovered = Arc::clone(&s.scrollbar_hovered);
    let watch_dragging = Arc::clone(&s.scrollbar_dragging);
    let watch_thumb_rect = s.scrollbar_thumb_rect.clone();
    let watch_opacity = s.scrollbar_opacity.clone();

    let mut scroll_viewport = col()
        .key(APPS_LAUNCHER_SCROLL_KEY)
        .w_full()
        .h_full()
        .min_h(0.0)
        .pr(APPS_LAUNCHER_SCROLLBAR_GUTTER_DIP)
        .scroll(ScrollSpec::default())
        .scroll_fade(ScrollFade::feather(18.0))
        .on_scroll_offset(move |pos: ScrollPos| {
            if let Ok(mut slot) = watch_pos.lock() {
                *slot = pos;
            }
            if let Some((top, h, _)) =
                compute_scrollbar_thumb_metrics(pos, SCROLLBAR_INSET_DIP, SCROLLBAR_MIN_THUMB_DIP)
            {
                let active = watch_hovered.load(Ordering::Relaxed)
                    || watch_dragging.load(Ordering::Relaxed);
                watch_thumb_rect.snap(scrollbar_thumb_rect_for(top, h, active));
                watch_opacity.snap(1.0);
            } else {
                watch_opacity.snap(0.0);
                watch_thumb_rect.snap([0.0; 4]);
            }
            let first_idx = first_visible_item_index_for_offset(pos.offset[1]);
            let prev = watch_vis_idx.swap(first_idx, Ordering::Relaxed);
            if first_idx != prev
                && let Some(ref cb) = watch_vis_cb
            {
                cb(first_idx);
            }
        });

    if visible.is_empty() {
        let empty_msg = if s.query.text.trim().is_empty() {
            strings.apps_empty_category
        } else {
            strings.apps_empty_search
        };
        scroll_viewport = scroll_viewport.child(
            row()
                .key("apps-launcher-empty")
                .w_full()
                .h(viewport_h)
                .center()
                .child(
                    text(empty_msg)
                        .font(TextStyle::new(13.0, 500.0))
                        .color(muted),
                ),
        );
    } else {
        let total_rows = visible.len().div_ceil(APPS_LAUNCHER_GRID_COLUMNS);
        let mut rows_col = col()
            .key("apps-launcher-grid-rows")
            .w_full()
            .gap(APPS_LAUNCHER_TILE_GAP_DIP)
            .hover_motion_within(Anim::INSTANT, Anim::INSTANT);

        for row_idx in 0..total_rows {
            let start = row_idx * APPS_LAUNCHER_GRID_COLUMNS;
            let end = (start + APPS_LAUNCHER_GRID_COLUMNS).min(visible.len());
            let mut grid_row = row()
                .key(format!("apps-grid-row-{row_idx}"))
                .w_full()
                .h(APPS_LAUNCHER_TILE_HEIGHT_DIP)
                .gap(APPS_LAUNCHER_TILE_GAP_DIP);

            for (col_idx, item) in visible[start..end].iter().enumerate() {
                let global_idx = start + col_idx;
                let selected = s.keyboard_nav_active && global_idx == s.selected_index;
                let app_id_click = item.id.clone();
                let app_id_sec = item.id.clone();
                let anchor_x = APPS_LAUNCHER_PADDING_DIP
                    + (col_idx as f32)
                        * (APPS_LAUNCHER_TILE_WIDTH_DIP + APPS_LAUNCHER_TILE_GAP_DIP)
                    + 12.0;

                let tile = col()
                    .key(format!("apps-tile-{}", item.id))
                    .role("option")
                    .label(item.title.clone())
                    .size(APPS_LAUNCHER_TILE_WIDTH_DIP, APPS_LAUNCHER_TILE_HEIGHT_DIP)
                    .px(6.0)
                    .py(7.0)
                    .gap(5.0)
                    .center()
                    .radius(APPS_LAUNCHER_INNER_RADIUS_DIP)
                    .continuous_corners()
                    .fill(if selected { hover_bg } else { Color::TRANSPARENT })
                    .border(
                        1.0,
                        if selected {
                            accent_blue().alpha(0.65)
                        } else {
                            Color::TRANSPARENT
                        },
                    )
                    .hover(if selected { Color::TRANSPARENT } else { hover_bg })
                    .hit()
                    .on_press(move |state: &mut AppsLauncherState| {
                        state.selected_index = global_idx;
                        state.dismiss_tile_context_menu();
                        if let Some(cb) = &state.callbacks.on_launch_app {
                            cb(&app_id_click);
                        }
                    })
                    .on_secondary_press(move |state: &mut AppsLauncherState, _pt, _| {
                        state.selected_index = global_idx;
                        let scroll_y = state.current_scroll_offset_y();
                        let row_y = (row_idx as f32) * row_pitch - scroll_y;
                        let anchor_y =
                            grid_top_in_card + row_y + APPS_LAUNCHER_TILE_HEIGHT_DIP - 18.0;
                        state.open_tile_context_menu(app_id_sec.clone(), anchor_x, anchor_y);
                    })
                    .child(launcher_tile_icon(
                        item,
                        APPS_LAUNCHER_TILE_ICON_SIZE_DIP,
                        "apps-grid",
                    ))
                    .child(
                        text(item.title.as_str())
                            .truncate()
                            .max_w(APPS_LAUNCHER_TILE_WIDTH_DIP - 10.0)
                            .font(TextStyle::new(11.5, 520.0))
                            .color(primary),
                    );
                grid_row = grid_row.child(tile);
            }
            rows_col = rows_col.child(grid_row);
        }
        scroll_viewport = scroll_viewport.child(rows_col);
    }

    // 4b. Interactive macOS-style right-edge draggable scrollbar track (`14 DIP` hitbox):
    // dragging the thumb grabs without jump, clicking outside jumps & drags immediately,
    // and mouse wheel over the scrollbar forwards seamlessly to `apps-launcher-grid-scroll`.
    let thumb_tint_spring = if s.reduce_motion {
        Spring::new(0.01, 0.0)
    } else {
        Spring::new(0.14, 0.0)
    };
    let track_x =
        APPS_LAUNCHER_WIDTH_DIP - APPS_LAUNCHER_PADDING_DIP * 2.0 - APPS_LAUNCHER_SCROLLBAR_GUTTER_DIP;
    let scrollbar_track = el()
        .key("apps-launcher-scrollbar-track")
        .absolute(track_x, 0.0)
        .w(APPS_LAUNCHER_SCROLLBAR_GUTTER_DIP)
        .h_full()
        .radius(APPS_LAUNCHER_SCROLLBAR_GUTTER_DIP * 0.5)
        .live_fill(s.scrollbar_track_fill.smooth(thumb_tint_spring))
        .live_opacity(&s.scrollbar_opacity)
        .wheel_scrolls(APPS_LAUNCHER_SCROLL_KEY)
        .hit()
        .on_hover_change(|state: &mut AppsLauncherState, inside: bool, tx: &mut Tx| {
            tx.live_only();
            state.scrollbar_hovered.store(inside, Ordering::Relaxed);
            state.sync_scrollbar_visuals(false);
        })
        .on_drag(|state: &mut AppsLauncherState, d: &mut Drag, tx: &mut Tx| {
            tx.live_only();
            let pos = state.effective_scroll_pos();
            let Some((thumb_top, thumb_h, travel)) =
                compute_scrollbar_thumb_metrics(pos, SCROLLBAR_INSET_DIP, SCROLLBAR_MIN_THUMB_DIP)
            else {
                state.scrollbar_dragging.store(false, Ordering::Relaxed);
                return;
            };
            match d.phase {
                Phase::Down => {
                    state.scrollbar_dragging.store(true, Ordering::Relaxed);
                    state.context_menu_app_id = None;
                    let on_thumb =
                        d.y >= thumb_top - 6.0 && d.y <= thumb_top + thumb_h + 6.0;
                    if on_thumb {
                        state.scrollbar_grab_y_dip = (d.y - thumb_top).clamp(0.0, thumb_h);
                        state.sync_scrollbar_visuals(false);
                        return;
                    }
                    state.scrollbar_grab_y_dip = thumb_h * 0.5;
                    let target_top = (d.y - state.scrollbar_grab_y_dip)
                        .clamp(SCROLLBAR_INSET_DIP, SCROLLBAR_INSET_DIP + travel);
                    let frac = if travel > 0.0 {
                        ((target_top - SCROLLBAR_INSET_DIP) / travel).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let target_y = frac * pos.max[1];
                    state.scroll_offset_y = target_y;
                    tx.scroll_bar_to(APPS_LAUNCHER_SCROLL_KEY, 0.0, target_y);
                    state.sync_scrollbar_visuals(false);
                }
                Phase::Move => {
                    if !state.scrollbar_dragging.load(Ordering::Relaxed) {
                        return;
                    }
                    let target_top = (d.y - state.scrollbar_grab_y_dip)
                        .clamp(SCROLLBAR_INSET_DIP, SCROLLBAR_INSET_DIP + travel);
                    let frac = if travel > 0.0 {
                        ((target_top - SCROLLBAR_INSET_DIP) / travel).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let target_y = frac * pos.max[1];
                    state.scroll_offset_y = target_y;
                    tx.scroll_bar_to(APPS_LAUNCHER_SCROLL_KEY, 0.0, target_y);
                }
                Phase::Up => {
                    state.scrollbar_dragging.store(false, Ordering::Relaxed);
                    state.sync_scrollbar_visuals(false);
                }
            }
        })
        .child(
            el().key("apps-launcher-scroll-thumb")
                .absolute(0.0, 0.0)
                .live_rect(&s.scrollbar_thumb_rect)
                .radius(CAPSULE_RADIUS_DIP)
                .live_fill(s.scrollbar_thumb_fill.smooth(thumb_tint_spring)),
        );

    let grid_container = el()
        .key("apps-launcher-grid-viewport")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(scroll_viewport)
        .child(scrollbar_track);

    inner = inner.child(section_header).child(grid_container);

    // 5. Wrap card content + optional in-card right-click "Pin to Dock" / "Unpin from Dock" menu.
    let mut clipped_content = el()
        .key("apps-launcher-card-clip")
        .w_full()
        .h_full()
        .radius(APPS_LAUNCHER_CORNER_RADIUS_DIP)
        .clip_rounded(APPS_LAUNCHER_CORNER_RADIUS_DIP)
        .child(inner);

    if let Some(ref target_id) = s.context_menu_app_id {
        let pinned = s.is_app_pinned(target_id);
        let menu_label = if pinned {
            strings.apps_unpin_from_dock
        } else {
            strings.apps_pin_to_dock
        };
        let [mx, my] = s.context_menu_anchor_dip;
        let menu_card = apply_popover_dual_hairline_bezel_with_accessibility(
            apply_floating_elevation_shadow(
                apply_glass_surface(
                    row()
                        .key("apps-launcher-tile-context-menu")
                        .absolute(mx, my)
                        .w(176.0)
                        .h(36.0)
                        .padding(5.0)
                        .radius(10.0),
                    GlassMaterialVariant::Regular,
                    dark,
                    s.reduce_transparency,
                ),
                FloatingElevation::Popover,
                dark,
            ),
            scale,
            dark,
            s.reduce_transparency,
        )
        .child(
            row()
                .key("apps-launcher-ctx-pin-toggle")
                .role("menuitem")
                .label(menu_label)
                .w_full()
                .h_full()
                .px(8.0)
                .gap(7.0)
                .center_y()
                .radius(6.0)
                .hover(hover_bg)
                .hit()
                .on_press(|state: &mut AppsLauncherState| {
                    let _ = state.trigger_context_menu_pin_toggle();
                })
                .child(
                    icon(&LAUNCHER_PIN_ICON, 13.0)
                        .color(if pinned { secondary } else { accent_blue() }),
                )
                .child(
                    text(menu_label)
                        .font(TextStyle::new(12.5, 560.0))
                        .color(primary),
                ),
        );
        clipped_content = clipped_content.child(menu_card);
    }

    let motion_profile = ShellMotionProfile::from_config(&s.motion_config, s.reduce_motion);
    let scale_spring = motion_profile.spring_or_instant(SPRING_PANEL_POP);
    let opacity_spring = motion_profile.opacity_spring(SPRING_PANEL_POP);

    let margin = s.shadow_margin_dip.max(0.0);
    let mut card_shell = apply_glass_surface(
        col()
            .key(format!("apps-launcher-card-{}", s.open_generation))
            .radius(APPS_LAUNCHER_CORNER_RADIUS_DIP),
        GlassMaterialVariant::Regular,
        dark,
        s.reduce_transparency,
    );
    card_shell = if margin > 0.0 {
        apply_floating_elevation_shadow(
            card_shell.size(APPS_LAUNCHER_WIDTH_DIP, APPS_LAUNCHER_HEIGHT_DIP),
            FloatingElevation::Panel,
            dark,
        )
    } else {
        card_shell.w_full().h_full()
    };

    let card = apply_popover_dual_hairline_bezel_with_accessibility(
        card_shell,
        scale,
        dark,
        s.reduce_transparency,
    )
        .origin(0.5, 0.0)
        .live_scale(s.enter_scale.smooth(scale_spring))
        .live_opacity(s.enter_opacity.smooth(opacity_spring))
        .on_mount(|state: &mut AppsLauncherState, _tx: &mut Tx| {
            if state.is_open {
                state.enter_scale.set(1.0);
                state.enter_opacity.set(1.0);
            }
        })
        .child(clipped_content);

    let root = el()
        .key("apps-launcher-root")
        .w_full()
        .h_full()
        .focusable(true)
        .no_focus_ring()
        .on_key_preview(
            |state: &mut AppsLauncherState, ev: &KeyEvent, tx: &mut Tx| match ev.key {
                Key::Escape => {
                    if state.context_menu_app_id.is_some() {
                        state.dismiss_tile_context_menu();
                    } else if let Some(cb) = &state.callbacks.on_dismiss {
                        cb();
                    }
                    true
                }
                Key::Left if !state.query.focused => {
                    state.move_left();
                    reveal_selected_row(state, tx);
                    true
                }
                Key::Right if !state.query.focused => {
                    state.move_right();
                    reveal_selected_row(state, tx);
                    true
                }
                Key::Up if !state.query.focused => {
                    state.move_up();
                    reveal_selected_row(state, tx);
                    true
                }
                Key::Down if !state.query.focused => {
                    state.move_down();
                    reveal_selected_row(state, tx);
                    true
                }
                Key::Enter if !state.query.focused => {
                    state.activate_selected();
                    true
                }
                _ => false,
            },
        );

    if margin > 0.0 {
        let outer_pad = 1.0_f32.min(margin);
        let inner_pad = (margin - outer_pad).max(0.0);
        let shadow_clip = el()
            .key("apps-launcher-shadow-clip")
            .w_full()
            .h_full()
            .clip_fade(
                POPOVER_SOFT_CLIP_EDGE_DIP,
                POPOVER_SOFT_CLIP_EDGE_DIP,
                POPOVER_SOFT_CLIP_EDGE_DIP,
                POPOVER_SOFT_CLIP_BOTTOM_DIP,
            )
            .padding(inner_pad)
            .child(card);
        root.padding(outer_pad).child(shadow_clip)
    } else {
        root.child(card)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    fn sample_catalog() -> Vec<AppsLauncherItem> {
        let cats = [
            AppsLauncherCategory::Productivity,
            AppsLauncherCategory::Utilities,
            AppsLauncherCategory::Developer,
            AppsLauncherCategory::Media,
            AppsLauncherCategory::Social,
            AppsLauncherCategory::Games,
            AppsLauncherCategory::System,
        ];
        (0..30)
            .map(|i| {
                let cat = cats[i % cats.len()];
                let kw = if i == 4 { "wx weixin" } else { "" };
                AppsLauncherItem::new(format!("app-{i:02}"), format!("App {i:02}"), cat)
                    .with_keywords(kw)
                    .with_pinned(i < 3)
            })
            .collect()
    }

    #[test]
    fn apps_launcher_filtering_grid_navigation_wheel_scroll_and_pin_toggle() {
        let launched = Arc::new(Mutex::new(Vec::<String>::new()));
        let launched_cb = Arc::clone(&launched);
        let pinned_events = Arc::new(Mutex::new(Vec::<(String, bool)>::new()));
        let pinned_cb = Arc::clone(&pinned_events);
        let dismissed = Arc::new(AtomicUsize::new(0));
        let dismissed_cb = Arc::clone(&dismissed);

        let mut st = AppsLauncherState::new(AppsLauncherCallbacks {
            on_launch_app: Some(Arc::new(move |id| {
                launched_cb.lock().unwrap().push(id.to_string());
            })),
            on_toggle_pin_app: Some(Arc::new(move |id, pin| {
                pinned_cb.lock().unwrap().push((id.to_string(), pin));
            })),
            on_dismiss: Some(Arc::new(move || {
                dismissed_cb.fetch_add(1, Ordering::SeqCst);
            })),
            ..Default::default()
        });
        st.set_all_apps(sample_catalog());
        st.set_recent_apps(sample_catalog().into_iter().take(8).collect());
        assert_eq!(st.recent_apps.len(), APPS_LAUNCHER_MAX_RECENT);
        assert!(st.should_show_recent_row());
        assert_eq!(st.visible_apps().len(), 30);

        // Arrow-key 6-column navigation + auto-scroll when crossing below viewport.
        assert_eq!(st.selected_index, 0);
        st.move_right();
        assert_eq!(st.selected_index, 1);
        st.move_down();
        assert_eq!(st.selected_index, 1 + APPS_LAUNCHER_GRID_COLUMNS);
        st.move_down();
        st.move_down();
        st.move_down();
        assert!(st.scroll_offset_y > 0.0, "down-arrow navigation must auto-scroll grid");
        st.move_up();
        st.move_left();
        st.activate_selected();
        assert_eq!(launched.lock().unwrap().len(), 1);

        // Mouse-wheel scroll operates in DIPs (never 44x teleport) and clamps strictly to [0, max].
        let max_scroll = st.max_scroll_offset_y();
        st.scroll_by_wheel(-100.0);
        assert!(
            st.scroll_offset_y > 0.0 && st.scroll_offset_y <= max_scroll,
            "single 100 DIP wheel notch should move smoothly without exploding"
        );
        st.scroll_by_wheel(-5000.0);
        assert!((st.scroll_offset_y - max_scroll).abs() < 1e-3);
        st.scroll_by_wheel(5000.0);
        assert!(st.scroll_offset_y.abs() < 1e-3);

        // Category filtering narrows displayed apps & hides recent row.
        st.set_category(AppsLauncherCategory::Developer);
        assert!(!st.should_show_recent_row());
        assert!(
            st.visible_apps()
                .iter()
                .all(|it| it.category == AppsLauncherCategory::Developer)
        );
        assert!(!st.visible_apps().is_empty());

        // Instant query overrides category filter & matches keywords / Pinyin initials.
        st.set_query("wx");
        let vis = st.visible_apps();
        assert_eq!(vis.len(), 1);
        assert_eq!(vis[0].id, "app-04");

        // Reset to All + empty query -> render in Rune runtime and right-click pin toggle.
        st.set_category(AppsLauncherCategory::All);
        st.set_query("");
        st.snap_open_settled();
        let win_sz = st.window_size_dip();
        let mut rt = rune::Runtime::new(st, apps_launcher_view, win_sz, rune::Env::new(true, 1.0));
        rt.frame(0.0);
        assert!(rt.presented("apps-launcher-recent-row").is_some());
        assert!(rt.presented("apps-tile-app-04").is_some());

        // Right-click unpinned app-04 -> opens context menu -> click "Pin to Dock" without closing launcher.
        let (tx, ty) = rt.find("apps-tile-app-04").expect("tile app-04");
        rt.secondary_down(tx, ty);
        rt.secondary_up(tx, ty);
        rt.frame(1.0 / 60.0);
        assert!(rt.presented("apps-launcher-ctx-pin-toggle").is_some());
        let (mx, my) = rt.find("apps-launcher-ctx-pin-toggle").expect("pin toggle");
        rt.pointer_down(mx, my);
        rt.pointer_up(mx, my);
        rt.frame(1.0 / 60.0);

        assert_eq!(*pinned_events.lock().unwrap(), vec![("app-04".to_string(), true)]);
        assert!(rt.state.is_app_pinned("app-04"));
        assert_eq!(dismissed.load(Ordering::SeqCst), 0, "Pin to Dock must not close launcher");

        // Escape dismisses the Apps Launcher cleanly.
        rt.key(KeyEvent::from(Key::Escape));
        rt.frame(1.0 / 60.0);
        assert_eq!(dismissed.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn apps_launcher_reduce_motion_disables_scale_travel() {
        let mut st = AppsLauncherState::default();
        st.set_reduce_motion(true);
        st.reset_for_open();
        assert_eq!(st.enter_scale.get(), 1.0);
        assert_eq!(st.enter_opacity.get(), 0.0);
        assert!(st.motion_config.effective_reduce_motion_fade_ms() <= 80);
    }

    #[test]
    fn apps_launcher_scroll_reports_visible_start_and_batch_updates_icons() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let last_vis = Arc::new(AtomicUsize::new(0));
        let vis_cb = Arc::clone(&last_vis);
        let mut st = AppsLauncherState::new(AppsLauncherCallbacks {
            on_visible_range_change: Some(Arc::new(move |idx| {
                vis_cb.store(idx, Ordering::SeqCst);
            })),
            ..AppsLauncherCallbacks::default()
        });
        let items: Vec<AppsLauncherItem> = (0..176)
            .map(|i| {
                AppsLauncherItem::new(
                    format!("app-{i:03}"),
                    format!("App {i}"),
                    AppsLauncherCategory::Utilities,
                )
            })
            .collect();
        st.set_all_apps(items);
        assert_eq!(st.first_visible_item_index(), 0);

        // Scroll deeply toward the bottom (in DIPs) -> callback reports non-zero first visible grid index.
        st.scroll_by_wheel(-1200.0);
        let reported = last_vis.load(Ordering::SeqCst);
        assert!(
            reported >= APPS_LAUNCHER_GRID_COLUMNS * 10,
            "expected deep scroll visible index, got {reported}"
        );

        let applied = st.update_app_icons_batch(vec![
            ("app-170".into(), 2, 2, vec![255; 16]),
            ("app-175".into(), 2, 2, vec![255; 16]),
        ]);
        assert_eq!(applied, 2);
        assert!(st.all_apps[170].has_icon);
        assert!(st.all_apps[175].has_icon);
    }

    #[test]
    fn apps_launcher_native_wheel_and_draggable_scrollbar_scroll_smoothly() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let last_vis = Arc::new(AtomicUsize::new(0));
        let vis_cb = Arc::clone(&last_vis);
        let mut st = AppsLauncherState::new(AppsLauncherCallbacks {
            on_visible_range_change: Some(Arc::new(move |idx| {
                vis_cb.store(idx, Ordering::SeqCst);
            })),
            ..AppsLauncherCallbacks::default()
        });
        let items: Vec<AppsLauncherItem> = (0..72)
            .map(|i| {
                AppsLauncherItem::new(
                    format!("item-{i:03}"),
                    format!("Item {i:03}"),
                    AppsLauncherCategory::Utilities,
                )
            })
            .collect();
        st.set_all_apps(items);
        st.snap_open_settled();

        let win_sz = st.window_size_dip();
        let mut rt = rune::Runtime::new(st, apps_launcher_view, win_sz, rune::Env::new(true, 1.0));
        rt.frame(0.0);

        let initial_pos = *rt.state.live_scroll_pos.lock().unwrap();
        assert!(
            initial_pos.max[1] > 400.0,
            "72 items must overflow scroll viewport, got max_y={}",
            initial_pos.max[1]
        );
        assert!(
            rt.state.scrollbar_opacity.get() > 0.5,
            "overflowing grid must show interactive scrollbar"
        );

        // 1. Single Windows wheel notch (-100 DIP) scrolls smoothly to an intermediate offset,
        //    NEVER teleporting straight to `max_scroll` (which caused top/bottom strobing).
        let (gx, gy) = rt.find(APPS_LAUNCHER_SCROLL_KEY).expect("scroll viewport");
        rt.wheel_event(rune::WheelEvent::new(0.0, -100.0).at(gx, gy));
        for step in 1..=30 {
            rt.frame(step as f64 / 60.0);
        }
        let after_wheel = *rt.state.live_scroll_pos.lock().unwrap();
        assert!(
            after_wheel.offset[1] > 40.0 && after_wheel.offset[1] < initial_pos.max[1] * 0.5,
            "single wheel notch must move smoothly to an intermediate offset (got {}, max={})",
            after_wheel.offset[1],
            initial_pos.max[1]
        );

        // 2. Manual scrollbar drag from thumb down toward track bottom moves the viewport smoothly
        //    to the bottom and notifies `on_visible_range_change`.
        let (track_rect, _) = rt
            .presented("apps-launcher-scrollbar-track")
            .expect("draggable scrollbar track");
        let track_cx = track_rect[0] + track_rect[2] * 0.5;
        let thumb_rect = rt.state.scrollbar_thumb_rect.get();
        let thumb_grab_y = track_rect[1] + thumb_rect[1] + thumb_rect[3] * 0.5;
        let mid_y = track_rect[1] + track_rect[3] * 0.55;
        let bottom_y = track_rect[1] + track_rect[3] - 4.0;

        rt.pointer_down(track_cx, thumb_grab_y);
        rt.frame(31.0 / 60.0);
        rt.pointer_move(track_cx, mid_y);
        rt.frame(32.0 / 60.0);
        let after_mid_drag = *rt.state.live_scroll_pos.lock().unwrap();
        assert!(
            after_mid_drag.offset[1] > after_wheel.offset[1] + 80.0,
            "dragging scrollbar thumb down must scroll viewport further (was {}, now {})",
            after_wheel.offset[1],
            after_mid_drag.offset[1]
        );

        rt.pointer_move(track_cx, bottom_y);
        rt.frame(33.0 / 60.0);
        rt.pointer_up(track_cx, bottom_y);
        rt.frame(34.0 / 60.0);
        let after_bottom_drag = *rt.state.live_scroll_pos.lock().unwrap();
        assert!(
            (after_bottom_drag.offset[1] - initial_pos.max[1]).abs() <= 4.0,
            "dragging scrollbar thumb to bottom must reach max scroll (got {}, max={})",
            after_bottom_drag.offset[1],
            initial_pos.max[1]
        );
        assert!(
            last_vis.load(Ordering::SeqCst) > 0,
            "dragging scrollbar must update visible range for background icon hydration"
        );

        // 3. Clicking near the top of the scrollbar track jumps straight back toward the top.
        let top_click_y = track_rect[1] + 8.0;
        rt.pointer_down(track_cx, top_click_y);
        rt.frame(35.0 / 60.0);
        rt.pointer_up(track_cx, top_click_y);
        rt.frame(36.0 / 60.0);
        let after_top_click = *rt.state.live_scroll_pos.lock().unwrap();
        assert!(
            after_top_click.offset[1] < 40.0,
            "clicking top of scrollbar track must jump near 0.0 (got {})",
            after_top_click.offset[1]
        );
    }

    #[test]
    fn apps_launcher_shares_canonical_macos27_scrollbar_width_and_inset() {
        assert_eq!(SCROLLBAR_THUMB_REST_WIDTH_DIP, 6.0);
        assert_eq!(SCROLLBAR_INSET_DIP, 3.0);
        assert_eq!(SCROLLBAR_THUMB_EXPANDED_WIDTH_DIP, 10.0);

        let rest = scrollbar_thumb_rect_for(SCROLLBAR_INSET_DIP, 48.0, false);
        assert!((rest[2] - 6.0).abs() < 1e-5);
        assert!((rest[0] - (APPS_LAUNCHER_SCROLLBAR_GUTTER_DIP - 3.0 - 6.0)).abs() < 1e-5);

        let active = scrollbar_thumb_rect_for(SCROLLBAR_INSET_DIP, 48.0, true);
        assert!((active[2] - 10.0).abs() < 1e-5);
        assert!((active[0] - (APPS_LAUNCHER_SCROLLBAR_GUTTER_DIP - 3.0 - 10.0)).abs() < 1e-5);
    }
}

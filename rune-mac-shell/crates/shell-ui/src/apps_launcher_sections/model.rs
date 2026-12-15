use std::sync::Arc;

use macos_optical::MipmapIconHandle;
use rune::Pixels;

use crate::i18n::UiLocale;
use crate::state::load_straight_rgba_synced;

/// Application category filter chip inside [`super::AppsLauncherState`].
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
    pub gpu_icon: MipmapIconHandle,
    pub has_icon: bool,
    pub(super) search_blob_lower: String,
}

impl AppsLauncherItem {
    /// Creates a new application item with a stylized fallback monogram tile.
    pub fn new(
        id: impl Into<String>,
        title: impl Into<String>,
        category: AppsLauncherCategory,
    ) -> Self {
        let mut item = Self {
            id: id.into(),
            title: title.into(),
            subtitle: String::new(),
            search_keywords: String::new(),
            category,
            is_pinned: false,
            icon: Pixels::new(),
            gpu_icon: MipmapIconHandle::new(),
            has_icon: false,
            search_blob_lower: String::new(),
        };
        item.rebuild_search_blob();
        item
    }

    /// Attaches an optional subtitle label.
    pub fn with_subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = subtitle.into();
        self.rebuild_search_blob();
        self
    }

    /// Attaches optional search keywords / Pinyin initials for local filtering.
    pub fn with_keywords(mut self, keywords: impl Into<String>) -> Self {
        self.search_keywords = keywords.into();
        self.rebuild_search_blob();
        self
    }

    /// Recomputes the pre-lowercased search key (`title`, `subtitle`, `id`, `search_keywords`).
    pub(super) fn rebuild_search_blob(&mut self) {
        let cap = self.title.len()
            + self.subtitle.len()
            + self.id.len()
            + self.search_keywords.len()
            + 3;
        let mut blob = String::with_capacity(cap);
        blob.push_str(&self.title.to_ascii_lowercase());
        blob.push('\n');
        if !self.subtitle.is_empty() {
            blob.push_str(&self.subtitle.to_ascii_lowercase());
            blob.push('\n');
        }
        blob.push_str(&self.id.to_ascii_lowercase());
        if !self.search_keywords.is_empty() {
            blob.push('\n');
            blob.push_str(&self.search_keywords.to_ascii_lowercase());
        }
        self.search_blob_lower = blob;
    }

    #[inline]
    pub(super) fn matches_lowercase_query(&self, q_lower: &str) -> bool {
        if !self.search_blob_lower.is_empty() {
            self.search_blob_lower.contains(q_lower)
        } else {
            self.title.to_ascii_lowercase().contains(q_lower)
                || self.subtitle.to_ascii_lowercase().contains(q_lower)
                || self.id.to_ascii_lowercase().contains(q_lower)
                || self.search_keywords.to_ascii_lowercase().contains(q_lower)
        }
    }

    /// Sets whether this application is currently pinned to the Dock.
    pub fn with_pinned(mut self, pinned: bool) -> Self {
        self.is_pinned = pinned;
        self
    }

    /// Loads straight-alpha sRGB RGBA8 icon pixels into this item's [`Pixels`] handle.
    pub fn set_straight_rgba(&mut self, width: u32, height: u32, rgba: Vec<u8>) {
        if load_straight_rgba_synced(&self.icon, &self.gpu_icon, width, height, rgba) {
            self.has_icon = true;
        }
    }

    /// Adopts an already-mipmapped GPU icon handle in O(1) (no CPU mip generation on the UI
    /// thread). Empty handles (`generation() == 0`) are ignored so the monogram tile stays.
    pub fn set_gpu_icon(&mut self, gpu_icon: MipmapIconHandle) {
        if gpu_icon.generation() > 0 {
            self.gpu_icon = gpu_icon;
            self.has_icon = true;
        }
    }

    /// Builder form of [`Self::set_gpu_icon`].
    pub fn with_gpu_icon(mut self, gpu_icon: MipmapIconHandle) -> Self {
        self.set_gpu_icon(gpu_icon);
        self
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
/// Synchronous query/category callback returning updated launcher items inline on the UI thread.
pub type AppsLauncherSyncQueryCallback =
    Arc<dyn Fn(&str, AppsLauncherCategory) -> Vec<AppsLauncherItem> + Send + Sync>;
/// Callback invoked with `(app_id, should_pin)` when toggling Pin/Unpin from a tile context menu.
pub type AppsLauncherPinCallback = Arc<dyn Fn(&str, bool) + Send + Sync>;
/// Zero-argument Apps Launcher callback (e.g. dismiss).
pub type AppsLauncherSimpleCallback = Arc<dyn Fn() + Send + Sync>;
/// Callback invoked with the first visible grid item index when scrolling changes the viewport.
pub type AppsLauncherVisibleStartCallback = Arc<dyn Fn(usize) + Send + Sync>;

/// Action callbacks emitted by [`super::apps_launcher_view`].
#[derive(Clone, Default)]
pub struct AppsLauncherCallbacks {
    /// Fired whenever search text or active category changes (for `SpotlightIndexer` integration).
    pub on_query_or_category_change: Option<AppsLauncherQueryCallback>,
    /// Optional synchronous filter callback updating `filtered_apps` inline on the UI thread before
    /// an immediate `Enter` submit can read stale results.
    pub on_query_or_category_change_sync: Option<AppsLauncherSyncQueryCallback>,
    /// Fired with the activated application's `id` on click or `Enter`.
    pub on_launch_app: Option<AppsLauncherStringCallback>,
    /// Fired with `(app_id, should_pin)` when choosing "Pin to Dock" (`true`) or "Unpin from Dock"
    /// (`false`) from a tile's right-click menu.
    pub on_toggle_pin_app: Option<AppsLauncherPinCallback>,
    /// Fired when `Escape` dismisses the Apps Launcher window.
    pub on_dismiss: Option<AppsLauncherSimpleCallback>,
    /// Fired when a closing transition reaches `0.0` opacity and the native HWND can hide.
    pub on_close_complete: Option<AppsLauncherSimpleCallback>,
    /// Fired with the first visible grid item index when wheel/keyboard scrolling moves the grid.
    pub on_visible_range_change: Option<AppsLauncherVisibleStartCallback>,
}

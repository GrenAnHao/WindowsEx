use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use macos_kit::containers::scroll::SCROLLBAR_MIN_THUMB_DIP;
use macos_kit::tokens::sizes::SCROLLBAR_INSET_DIP;
use macos_optical::MipmapIconHandle;
use rune::{Color, Live, ScrollPos, TextEdit};

use crate::appearance::GlassEffectStyle;
use crate::i18n::UiLocale;
use crate::motion::PANEL_POP_INITIAL_SCALE;
use crate::motion_config::MotionConfig;
use crate::tokens::{
    APPS_LAUNCHER_CHIPS_HEIGHT_DIP, APPS_LAUNCHER_GRID_COLUMNS, APPS_LAUNCHER_HEIGHT_DIP,
    APPS_LAUNCHER_MAX_RECENT, APPS_LAUNCHER_PADDING_DIP, APPS_LAUNCHER_RECENT_SECTION_HEIGHT_DIP,
    APPS_LAUNCHER_SEARCH_HEIGHT_DIP, APPS_LAUNCHER_SECTION_HEADER_HEIGHT_DIP,
    APPS_LAUNCHER_TILE_GAP_DIP, APPS_LAUNCHER_TILE_HEIGHT_DIP, APPS_LAUNCHER_WIDTH_DIP,
    POPOVER_SHADOW_MARGIN_DIP,
};

use super::model::{AppsLauncherCallbacks, AppsLauncherCategory, AppsLauncherItem};
use super::scrollbar::{
    compute_scrollbar_thumb_metrics, first_visible_item_index_for_offset, scrollbar_thumb_color,
    scrollbar_thumb_rect_for, scrollbar_track_color,
};
use super::transition::{LaunchpadAnimPhase, eval_launchpad_transition};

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
    pub glass_effect_style: GlassEffectStyle,
    pub glass_refraction_strength: u32,
    pub motion_config: MotionConfig,
    pub locale: UiLocale,
    pub shadow_margin_dip: f32,
    /// When `true`, [`Self::visible_apps`] renders `filtered_apps` directly (populated externally
    /// by `SpotlightIndexer::search_launcher_apps_localized`); when `false`, filters `all_apps` locally.
    pub external_filtering: bool,
    pub context_menu_app_id: Option<String>,
    pub context_menu_anchor_dip: [f32; 2],
    /// When `true`, renders the classic macOS fullscreen paged Launchpad instead of the compact card.
    pub fullscreen_launchpad: bool,
    /// Fullscreen viewport logical dimensions `(width_dip, height_dip)`.
    pub viewport_size_dip: (f32, f32),
    /// Paged Launchpad grid columns (`5..=9`, default `7`).
    pub grid_cols: u8,
    /// Paged Launchpad grid rows (`3..=6`, default `5`).
    pub grid_rows: u8,
    /// Active zero-based Launchpad page index.
    pub current_page: usize,
    /// Accumulated mouse/trackpad scroll delta (DIPs) before flipping Launchpad pages.
    pub wheel_page_accum: f32,
    pub callbacks: AppsLauncherCallbacks,
    pub anim_phase: LaunchpadAnimPhase,
    pub(super) anim_progress: f32,
    pub(super) anim_last_now: Option<f64>,
    pub(super) backdrop_opacity: f32,
    pub(super) open_generation: u64,
    pub(super) enter_scale: Live<f32>,
    pub(super) enter_opacity: Live<f32>,
    pub(super) live_scroll_pos: Arc<Mutex<ScrollPos>>,
    pub(super) last_reported_vis_idx: Arc<AtomicUsize>,
    pub(super) scrollbar_hovered: Arc<AtomicBool>,
    pub(super) scrollbar_dragging: Arc<AtomicBool>,
    pub(super) scrollbar_grab_y_dip: f32,
    pub(super) scrollbar_thumb_rect: Live<[f32; 4]>,
    pub(super) scrollbar_thumb_fill: Live<Color>,
    pub(super) scrollbar_track_fill: Live<Color>,
    pub(super) scrollbar_opacity: Live<f32>,
    pub(super) visible_row_range: (usize, usize),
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
            glass_effect_style: GlassEffectStyle::LiquidGlass,
            glass_refraction_strength: 100,
            motion_config: MotionConfig::default(),
            locale: UiLocale::default(),
            shadow_margin_dip: POPOVER_SHADOW_MARGIN_DIP,
            external_filtering: false,
            context_menu_app_id: None,
            context_menu_anchor_dip: [0.0, 0.0],
            fullscreen_launchpad: false,
            viewport_size_dip: (1440.0, 900.0),
            grid_cols: 7,
            grid_rows: 5,
            current_page: 0,
            wheel_page_accum: 0.0,
            callbacks,
            anim_phase: LaunchpadAnimPhase::Idle,
            anim_progress: 1.0,
            anim_last_now: None,
            backdrop_opacity: 1.0,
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
            visible_row_range: (0, 6),
        }
    }

    /// Returns the logical `(width_dip, height_dip)` of the frosted-glass Apps card itself.
    #[inline]
    pub const fn card_size_dip(&self) -> (f32, f32) {
        (APPS_LAUNCHER_WIDTH_DIP, APPS_LAUNCHER_HEIGHT_DIP)
    }

    /// Returns the full host-window logical `(width_dip, height_dip)` including symmetric
    /// [`Self::shadow_margin_dip`] headroom on every side (or full monitor viewport when fullscreen).
    #[inline]
    pub fn window_size_dip(&self) -> (f32, f32) {
        if self.fullscreen_launchpad {
            return (
                self.viewport_size_dip.0.max(640.0),
                self.viewport_size_dip.1.max(480.0),
            );
        }
        let m = self.shadow_margin_dip.max(0.0);
        (
            APPS_LAUNCHER_WIDTH_DIP + 2.0 * m,
            APPS_LAUNCHER_HEIGHT_DIP + 2.0 * m,
        )
    }

    /// Switches between classic fullscreen Launchpad (`true`) and compact floating card (`false`).
    pub fn set_fullscreen_launchpad(&mut self, fullscreen: bool) {
        let prev_idx = self.first_visible_item_index();
        self.fullscreen_launchpad = fullscreen;
        self.clamp_launchpad_page();
        self.notify_visible_range_if_changed(prev_idx);
    }

    /// Sets the logical viewport `(width_dip, height_dip)` used in fullscreen Launchpad mode.
    pub fn set_viewport_size_dip(&mut self, width_dip: f32, height_dip: f32) {
        if width_dip.is_finite() && height_dip.is_finite() && width_dip >= 640.0 && height_dip >= 480.0
        {
            self.viewport_size_dip = (width_dip, height_dip);
        }
    }

    /// Updates fullscreen Launchpad `(columns, rows)` clamped cleanly to `(5..=9, 3..=6)`.
    pub fn set_launchpad_grid(&mut self, columns: u8, rows: u8) {
        let prev_idx = self.first_visible_item_index();
        self.grid_cols = columns.clamp(5, 9);
        self.grid_rows = rows.clamp(3, 6);
        self.clamp_launchpad_page();
        self.notify_visible_range_if_changed(prev_idx);
    }

    /// Returns items per page (`grid_cols * grid_rows`) in fullscreen Launchpad mode.
    #[inline]
    pub fn launchpad_page_size(&self) -> usize {
        usize::from(self.grid_cols.clamp(5, 9)) * usize::from(self.grid_rows.clamp(3, 6))
    }

    /// Returns total page count (`>= 1`) for the current visible app list.
    #[inline]
    pub fn launchpad_page_count(&self) -> usize {
        let per_page = self.launchpad_page_size().max(1);
        self.visible_apps_count().max(1).div_ceil(per_page)
    }

    /// Returns the slice of visible apps for [`Self::current_page`].
    pub fn launchpad_page_items(&self) -> Vec<&AppsLauncherItem> {
        let per_page = self.launchpad_page_size().max(1);
        let page = self.current_page.min(self.launchpad_page_count().saturating_sub(1));
        let start = page * per_page;
        let visible = self.visible_apps();
        if start >= visible.len() {
            return Vec::new();
        }
        let end = (start + per_page).min(visible.len());
        visible[start..end].to_vec()
    }

    /// Navigates directly to a specific Launchpad page index.
    pub fn set_launchpad_page(&mut self, page: usize) {
        let prev_idx = self.first_visible_item_index();
        let max_page = self.launchpad_page_count().saturating_sub(1);
        self.current_page = page.min(max_page);
        self.wheel_page_accum = 0.0;
        self.context_menu_app_id = None;
        self.notify_visible_range_if_changed(prev_idx);
    }

    /// Advances to the next Launchpad page if available; returns `true` if page changed.
    pub fn next_launchpad_page(&mut self) -> bool {
        if self.current_page < self.launchpad_page_count().saturating_sub(1) {
            self.set_launchpad_page(self.current_page + 1);
            true
        } else {
            false
        }
    }

    /// Returns to the previous Launchpad page if available; returns `true` if page changed.
    pub fn prev_launchpad_page(&mut self) -> bool {
        if self.current_page > 0 {
            self.set_launchpad_page(self.current_page - 1);
            true
        } else {
            false
        }
    }

    /// Accumulates vertical/horizontal mouse-wheel delta and flips Launchpad pages once
    /// `|accum| >= 60.0 DIP`. Returns `true` if the active page changed.
    pub fn accumulate_launchpad_wheel(&mut self, delta_x: f32, delta_y: f32) -> bool {
        let delta = if delta_x.is_finite() && (!delta_y.is_finite() || delta_x.abs() > delta_y.abs())
        {
            delta_x
        } else if delta_y.is_finite() {
            delta_y
        } else {
            0.0
        };
        if delta.abs() < 1e-4 {
            return false;
        }
        self.wheel_page_accum += delta;
        if self.wheel_page_accum <= -60.0 {
            self.wheel_page_accum = 0.0;
            self.next_launchpad_page()
        } else if self.wheel_page_accum >= 60.0 {
            self.wheel_page_accum = 0.0;
            self.prev_launchpad_page()
        } else {
            false
        }
    }

    fn clamp_launchpad_page(&mut self) {
        let prev_idx = self.first_visible_item_index();
        let max_page = self.launchpad_page_count().saturating_sub(1);
        if self.current_page > max_page {
            self.current_page = max_page;
            self.notify_visible_range_if_changed(prev_idx);
        }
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

    /// Updates the active [`GlassEffectStyle`] preset for Apps Launcher.
    pub fn set_glass_effect_style(&mut self, style: GlassEffectStyle) {
        self.glass_effect_style = style;
    }

    /// Updates Liquid Glass edge refraction intensity (`0..=150%`) for Apps Launcher.
    pub fn set_glass_refraction_strength(&mut self, strength: u32) {
        self.glass_refraction_strength = strength.min(150);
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
    pub fn set_all_apps(&mut self, mut apps: Vec<AppsLauncherItem>) {
        for item in &mut apps {
            item.rebuild_search_blob();
        }
        self.all_apps = apps;
        self.clamp_selection_and_scroll();
    }

    /// Replaces the externally ranked filtered application list (from `SpotlightIndexer::search_apps_localized`)
    /// and switches [`Self::external_filtering`] to `true`.
    pub fn set_filtered_apps(&mut self, mut apps: Vec<AppsLauncherItem>) {
        for item in &mut apps {
            item.rebuild_search_blob();
        }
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

    /// Hydrates prebuilt GPU icon handles (mipmaps generated off the UI thread) into every
    /// matching tile across `all_apps`, `filtered_apps`, and `recent_apps` in O(tiles).
    /// Returns the number of updates that matched at least one tile.
    pub fn update_app_icon_handles_batch(&mut self, updates: Vec<(String, MipmapIconHandle)>) -> usize {
        let mut applied = 0usize;
        for (app_id, handle) in updates {
            let mut matched = false;
            let mut adopt = |items: &mut [AppsLauncherItem]| {
                for item in items.iter_mut().filter(|item| item.id == app_id) {
                    item.set_gpu_icon(handle.clone());
                    matched = true;
                }
            };
            adopt(&mut self.all_apps);
            if let Some(ref mut filtered) = self.filtered_apps {
                adopt(filtered);
            }
            adopt(&mut self.recent_apps);
            if matched {
                applied += 1;
            }
        }
        applied
    }

    /// Returns the 0-based index of the first grid item currently visible (the active Launchpad
    /// page offset in fullscreen paged mode, or the top scrolled grid item in compact card mode).
    #[inline]
    pub fn first_visible_item_index(&self) -> usize {
        if self.fullscreen_launchpad {
            let per_page = self.launchpad_page_size().max(1);
            let page = self
                .current_page
                .min(self.launchpad_page_count().saturating_sub(1));
            page.saturating_mul(per_page)
        } else {
            first_visible_item_index_for_offset(self.current_scroll_offset_y())
        }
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

    fn notify_visible_range_if_changed(&self, prev_idx: usize) {
        if self.first_visible_item_index() != prev_idx {
            self.notify_visible_range_changed();
        }
    }

    fn notify_visible_range_changed(&self) {
        let idx = self.first_visible_item_index();
        self.last_reported_vis_idx.store(idx, Ordering::Relaxed);
        if let Some(cb) = &self.callbacks.on_visible_range_change {
            cb(idx);
        }
    }

    pub(super) fn reset_scroll_tracking(&mut self) {
        self.scroll_offset_y = 0.0;
        self.visible_row_range = (0, 6);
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

    pub(super) fn sync_scrollbar_visuals(&self, instant: bool) {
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

    pub(super) fn effective_scroll_pos(&self) -> ScrollPos {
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
        let prev_idx = self.first_visible_item_index();
        self.query.clear();
        self.query.focused = true;
        self.selected_category = AppsLauncherCategory::All;
        self.filtered_apps = None;
        self.selected_index = 0;
        self.current_page = 0;
        self.wheel_page_accum = 0.0;
        self.context_menu_app_id = None;
        self.reset_scroll_tracking();
        self.notify_visible_range_if_changed(prev_idx);
        self.is_open = true;
        self.open_generation = self.open_generation.wrapping_add(1);
        self.anim_phase = LaunchpadAnimPhase::Opening;
        self.anim_progress = 0.0;
        self.anim_last_now = None;
        let (init_scale, init_opacity, init_bd) =
            eval_launchpad_transition(0.0, self.fullscreen_launchpad, self.reduce_motion, false);
        self.enter_scale.snap(init_scale);
        self.enter_opacity.snap(init_opacity);
        self.backdrop_opacity = init_bd;
    }

    /// Arms smooth fade-out / zoom-out closing while keeping the current app grid visible until
    /// `apps_launcher_poll` settles and invokes `callbacks.on_close_complete`.
    pub fn begin_close(&mut self) {
        if self.anim_phase == LaunchpadAnimPhase::Closing {
            return;
        }
        self.context_menu_app_id = None;
        self.is_open = false;
        self.anim_phase = LaunchpadAnimPhase::Closing;
        self.anim_last_now = None;
        if self.anim_progress <= 1e-4 {
            self.anim_progress = 1.0;
        }
    }

    /// Reverses an in-flight closing transition back into opening from the current progress.
    pub fn resume_open_from_closing(&mut self) {
        self.query.focused = true;
        self.context_menu_app_id = None;
        self.is_open = true;
        self.anim_phase = LaunchpadAnimPhase::Opening;
        self.anim_last_now = None;
        self.notify_visible_range_changed();
    }

    /// Returns the current DirectComposition `HostBackdrop` opacity (`0.0..=1.0`).
    #[inline]
    pub fn current_backdrop_opacity(&self) -> f32 {
        self.backdrop_opacity
    }

    /// Returns `true` while an animated close transition is playing out.
    #[inline]
    pub fn is_closing(&self) -> bool {
        self.anim_phase == LaunchpadAnimPhase::Closing
    }

    /// Marks the Apps Launcher closed and clears transient menu/search state.
    pub fn close(&mut self) {
        self.query.clear();
        self.context_menu_app_id = None;
        self.selected_index = 0;
        self.reset_scroll_tracking();
        self.is_open = false;
        self.anim_phase = LaunchpadAnimPhase::Idle;
        self.anim_progress = 0.0;
        self.anim_last_now = None;
        self.backdrop_opacity = 0.0;
        self.enter_scale.snap(if self.reduce_motion {
            1.0
        } else {
            PANEL_POP_INITIAL_SCALE
        });
        self.enter_opacity.snap(0.0);
    }

    /// Completes closing and drops heavy item lists cleanly once the closing fade reaches zero.
    pub fn finish_close_state(&mut self) {
        self.close();
        self.all_apps.clear();
        self.all_apps.shrink_to_fit();
        self.recent_apps.clear();
        self.recent_apps.shrink_to_fit();
        self.filtered_apps = None;
        self.external_filtering = false;
    }

    /// Immediately settles entrance scale and opacity to `1.0` for deterministic headless snapshots.
    pub fn snap_open_settled(&mut self) {
        self.is_open = true;
        self.anim_phase = LaunchpadAnimPhase::Idle;
        self.anim_progress = 1.0;
        self.anim_last_now = None;
        self.backdrop_opacity = 1.0;
        self.enter_scale.snap(1.0);
        self.enter_opacity.snap(1.0);
        self.sync_scrollbar_visuals(true);
    }

    pub(super) fn dispatch_query_or_category_change(&mut self) {
        if let Some(cb) = self.callbacks.on_query_or_category_change_sync.clone() {
            let items = cb(&self.query.text, self.selected_category);
            self.set_filtered_apps(items);
        } else if let Some(cb) = &self.callbacks.on_query_or_category_change {
            cb(&self.query.text, self.selected_category);
        }
    }

    /// Updates the search query, resets scroll & selection, dismisses any tile context menu, and
    /// notifies `on_query_or_category_change_sync` / `on_query_or_category_change`.
    pub fn set_query(&mut self, value: impl Into<String>) {
        self.query.replace_text(value);
        self.query.focused = true;
        self.selected_index = 0;
        self.current_page = 0;
        self.wheel_page_accum = 0.0;
        self.context_menu_app_id = None;
        self.reset_scroll_tracking();
        self.dispatch_query_or_category_change();
    }

    /// Switches the active category filter chip, resets scroll & selection, dismisses any tile
    /// context menu, keeps search focus active for immediate typing/Escape, and notifies
    /// `on_query_or_category_change_sync` / `on_query_or_category_change`.
    pub fn set_category(&mut self, category: AppsLauncherCategory) {
        self.selected_category = category;
        self.query.focused = true;
        self.selected_index = 0;
        self.context_menu_app_id = None;
        self.reset_scroll_tracking();
        self.dispatch_query_or_category_change();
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
                    item.matches_lowercase_query(&q)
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
        let count = self.visible_apps_count();
        if count == 0 {
            return 0.0;
        }
        let rows = count.div_ceil(APPS_LAUNCHER_GRID_COLUMNS);
        (rows as f32) * APPS_LAUNCHER_TILE_HEIGHT_DIP
            + (rows.saturating_sub(1) as f32) * APPS_LAUNCHER_TILE_GAP_DIP
    }

    #[inline]
    pub(super) fn visible_apps_count(&self) -> usize {
        if self.external_filtering
            && let Some(ref filtered) = self.filtered_apps
        {
            return filtered.len();
        }
        let q = self.query.text.trim().to_ascii_lowercase();
        if q.is_empty() && self.selected_category == AppsLauncherCategory::All {
            return self.all_apps.len();
        }
        self.all_apps
            .iter()
            .filter(|item| {
                if !q.is_empty() {
                    item.matches_lowercase_query(&q)
                } else {
                    item.category == self.selected_category
                }
            })
            .count()
    }

    pub(super) fn compute_virtual_row_window(&self, total_rows: usize) -> (usize, usize) {
        if total_rows == 0 {
            return (0, 0);
        }
        let stride = (APPS_LAUNCHER_TILE_HEIGHT_DIP + APPS_LAUNCHER_TILE_GAP_DIP).max(1.0);
        let scroll_y = self.current_scroll_offset_y();
        let vp_h = self.grid_viewport_height_dip();
        let mut first = (scroll_y / stride).floor().max(0.0) as usize;
        first = first.saturating_sub(2).min(total_rows - 1);
        let mut last = ((scroll_y + vp_h) / stride).ceil().max(0.0) as usize;
        last = (last + 2).min(total_rows - 1).max(first);
        if self.keyboard_nav_active {
            let sel_row = (self.selected_index / APPS_LAUNCHER_GRID_COLUMNS).min(total_rows - 1);
            first = first.min(sel_row);
            last = last.max(sel_row);
        }
        (first, last)
    }

    pub(super) fn sync_virtual_row_window(&mut self) -> bool {
        let total_rows = self.visible_apps_count().div_ceil(APPS_LAUNCHER_GRID_COLUMNS);
        let next = self.compute_virtual_row_window(total_rows);
        if next != self.visible_row_range {
            self.visible_row_range = next;
            true
        } else {
            false
        }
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
        self.notify_visible_range_if_changed(prev_idx);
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
        let (max_w, max_h) = if self.fullscreen_launchpad {
            self.window_size_dip()
        } else {
            (APPS_LAUNCHER_WIDTH_DIP, APPS_LAUNCHER_HEIGHT_DIP)
        };
        let x = anchor_x_dip.clamp(12.0, (max_w - menu_w - 12.0).max(12.0));
        let y = anchor_y_dip.clamp(12.0, (max_h - menu_h - 12.0).max(12.0));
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
        self.notify_visible_range_if_changed(prev_idx);
    }

    fn clamp_selection_and_scroll(&mut self) {
        let count = self.visible_apps_count();
        if count == 0 {
            self.selected_index = 0;
        } else if self.selected_index >= count {
            self.selected_index = count - 1;
        }
        self.clamp_launchpad_page();
        self.scroll_offset_y = self.scroll_offset_y.clamp(0.0, self.max_scroll_offset_y());
        let _ = self.sync_virtual_row_window();
        self.sync_scrollbar_visuals(true);
    }
}

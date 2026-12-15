//! Reactive UI state, hit/backdrop region derivation, and zero-idle-wakeup poll loop for
//! desktop widgets (`DesktopWidgetsState`).

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rune::{Cx, El, ElementInfo, Pixels, TextEdit, Tx, WakeKey, el};
use shell_widget_ir::{
    KeyedWidgetNode, UiAuditIssue, WidgetAppearancePolicy, WidgetCategory, WidgetHealthState,
    WidgetNode, WidgetRenderMode, WidgetSize, WidgetTree,
};

use crate::i18n::UiLocale;
use crate::motion::{
    AnalyticSpring1D, SPRING_WIDGET_DOTS_REVEAL, SPRING_WIDGET_GRID_SNAP,
    SPRING_WIDGET_STACK_RELAY, SPRING_WIDGET_VALUE_SMOOTH,
};
use crate::state::{load_straight_rgba, load_straight_rgba_unpadded};

use super::card::render_desktop_widget_card;
use super::grid::{CardRectDip, compute_stack_dot_center_x};
use super::notepad::{
    WidgetNoteTextChangeCallback, active_live_clock_sweep, flush_and_blur_focused_notepad,
    sync_note_edits_from_cards,
};
use super::primitives::WidgetNodeActionCallback;
use super::stack_motion::render_external_drag_preview;

/// Renderable state for one mounted widget script inside a card or Smart Stack slot.
#[derive(Clone, Debug, PartialEq)]
pub struct DesktopWidgetItemView {
    pub instance_id: u64,
    pub widget_id: String,
    pub display_name: String,
    pub enabled: bool,
    pub tree: Option<WidgetTree>,
    pub health: WidgetHealthState,
    pub ui_issues: Vec<UiAuditIssue>,
}

/// Top-level desktop card (`entries.len() == 1`) or Smart Stack (`entries.len() > 1`).
#[derive(Clone, Debug, PartialEq)]
pub struct DesktopWidgetCardView {
    pub card_id: u64,
    pub x_dip: f32,
    pub y_dip: f32,
    pub size: WidgetSize,
    pub mode_override: Option<WidgetRenderMode>,
    pub smart_rotate_enabled: bool,
    pub active_index: usize,
    pub entries: Vec<DesktopWidgetItemView>,
}

impl DesktopWidgetCardView {
    /// Returns indices of enabled entries in this card/stack (falling back to `[0]` if all were disabled).
    pub fn enabled_entry_indices(&self) -> Vec<usize> {
        if self.entries.is_empty() {
            return Vec::new();
        }
        let enabled: Vec<usize> = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(i, e)| e.enabled.then_some(i))
            .collect();
        if enabled.is_empty() {
            vec![0]
        } else {
            enabled
        }
    }

    /// Resolves the effective visible entry index, skipping disabled entries whenever another entry is enabled.
    pub fn effective_active_index(&self) -> Option<usize> {
        if self.entries.is_empty() {
            return None;
        }
        let enabled = self.enabled_entry_indices();
        let raw = self.active_index % self.entries.len();
        if enabled.contains(&raw) {
            Some(raw)
        } else {
            enabled
                .iter()
                .copied()
                .find(|&idx| idx > raw)
                .or_else(|| enabled.first().copied())
        }
    }

    /// Returns the currently visible widget entry in this card or Smart Stack.
    pub fn active_entry(&self) -> Option<&DesktopWidgetItemView> {
        self.effective_active_index()
            .and_then(|idx| self.entries.get(idx))
    }

    /// True when two or more widgets share this card slot as a Smart Stack.
    pub fn is_stack(&self) -> bool {
        self.entries.len() > 1
    }

    /// True when two or more enabled pages can be flipped through on the desktop.
    pub fn has_multiple_enabled_pages(&self) -> bool {
        self.enabled_entry_indices().len() > 1
    }
}

/// Metadata descriptor rendered inside the macOS-style Widget Gallery & Edit Stack picker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WidgetGalleryTemplate {
    pub widget_id: String,
    pub display_name: String,
    pub description: String,
    pub category: WidgetCategory,
    pub supported_sizes: Vec<WidgetSize>,
    pub default_size: WidgetSize,
    pub builtin: bool,
}

/// Live pointer drag session tracking desktop grid preview and same-size merge highlight.
#[derive(Clone, Debug, PartialEq)]
pub struct WidgetDragSession {
    pub card_id: u64,
    pub start_card_x: f32,
    pub start_card_y: f32,
    pub live_x: f32,
    pub live_y: f32,
    pub merge_target_card_id: Option<u64>,
    pub cross_monitor_hidden: bool,
}

/// Callback emitted when a pointer drag commits a snapped move or same-size merge.
pub type WidgetMoveCommitCallback = Arc<dyn Fn(u64, f32, f32, Option<u64>) + Send + Sync>;
/// Callback emitted during pointer drag move (`(card_id, screen_px) -> crossed_to_other_monitor`).
pub type WidgetCardDragMoveCallback =
    Arc<dyn Fn(u64, Option<(i32, i32)>) -> bool + Send + Sync>;
/// Callback emitted when pointer drag ends (`(card_id, screen_px, cancelled) -> handled_cross_monitor`).
pub type WidgetCardDragEndCallback =
    Arc<dyn Fn(u64, Option<(i32, i32)>, bool) -> bool + Send + Sync>;
/// Callback emitted when a user secondary-clicks (right-clicks) a desktop widget card.
pub type WidgetContextMenuCallback = Arc<dyn Fn(u64, f32, f32) + Send + Sync>;

/// Callbacks bridging user pointer interactions on desktop widget cards back to `shell-app`.
#[derive(Clone, Default)]
pub struct DesktopWidgetsCallbacks {
    pub on_node_action: Option<WidgetNodeActionCallback>,
    pub on_select_stack_page: Option<Arc<dyn Fn(u64, usize) + Send + Sync>>,
    pub on_commit_card_move: Option<WidgetMoveCommitCallback>,
    pub on_card_drag_move: Option<WidgetCardDragMoveCallback>,
    pub on_card_drag_end: Option<WidgetCardDragEndCallback>,
    pub on_open_context_menu: Option<WidgetContextMenuCallback>,
    pub on_open_inspector: Option<Arc<dyn Fn(u64) + Send + Sync>>,
    pub on_retry_instance: Option<Arc<dyn Fn(u64) + Send + Sync>>,
    pub on_note_text_change: Option<WidgetNoteTextChangeCallback>,
    pub on_release_keyboard_focus: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl fmt::Debug for DesktopWidgetsCallbacks {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DesktopWidgetsCallbacks").finish_non_exhaustive()
    }
}

/// In-flight Smart Stack vertical relay transition keeping both outgoing & incoming pages live.
#[derive(Clone, Debug)]
pub struct StackRelayTransition {
    pub from_entry: DesktopWidgetItemView,
    pub to_instance_id: u64,
    pub spring: AnalyticSpring1D,
    pub direction: f32,
}

/// Live desktop preview while dragging a widget card out of Widget Gallery or Stack Editor.
#[derive(Clone, Debug, PartialEq)]
pub struct ExternalWidgetDragPreview {
    pub widget_id: String,
    pub display_name: String,
    pub size: WidgetSize,
    pub tree: Option<WidgetTree>,
    pub live_x: f32,
    pub live_y: f32,
    pub snapped_x: f32,
    pub snapped_y: f32,
    pub merge_target_card_id: Option<u64>,
}

/// Root reactive state owned by the transparent `desktop_widgets` GPU window.
#[derive(Clone, Debug)]
pub struct DesktopWidgetsState {
    pub cards: Vec<DesktopWidgetCardView>,
    pub appearance_policy: WidgetAppearancePolicy,
    pub desktop_focused: bool,
    pub dark: bool,
    pub reduce_transparency: bool,
    pub reduce_motion: bool,
    pub aod_mode: bool,
    pub dev_mode: bool,
    pub wireframe_on: bool,
    pub surface_occluded: bool,
    pub locale: UiLocale,
    pub work_area: [f32; 4],
    pub now_s: f64,
    pub local_utc_offset_secs: i32,
    pub clock_live_enabled: bool,
    pub live_clock_secs_of_day: Option<f64>,
    pub hovered_card_id: Option<u64>,
    pub dots_hovered_card_id: Option<u64>,
    pub dots_visible_until: BTreeMap<u64, f64>,
    pub stack_dots_opacity: BTreeMap<u64, AnalyticSpring1D>,
    pub wheel_cooldown_until: BTreeMap<u64, f64>,
    pub card_pos_springs: BTreeMap<u64, (AnalyticSpring1D, AnalyticSpring1D)>,
    pub stack_relay_transitions: BTreeMap<u64, StackRelayTransition>,
    pub value_springs: BTreeMap<String, AnalyticSpring1D>,
    pub drag_session: Option<WidgetDragSession>,
    pub external_drag_preview: Option<ExternalWidgetDragPreview>,
    pub photo_cache: HashMap<String, Pixels>,
    pub photo_cache_order: VecDeque<String>,
    pub flash_rect: Option<(u64, [f32; 4], f64)>,
    pub last_elements: Vec<ElementInfo>,
    pub note_edits: HashMap<u64, TextEdit>,
    pub note_edit_synced_text: HashMap<u64, String>,
    pub note_edit_pending_text: HashMap<u64, (String, Instant)>,
    pub focused_notepad_instance: Option<u64>,
    pub callbacks: DesktopWidgetsCallbacks,
}

impl DesktopWidgetsState {
    /// Initializes an empty desktop widget canvas spanning `work_area`.
    pub fn new(work_area: [f32; 4], dark: bool, reduce_transparency: bool) -> Self {
        Self {
            cards: Vec::new(),
            appearance_policy: WidgetAppearancePolicy::AlwaysFullColor,
            desktop_focused: false,
            dark,
            reduce_transparency,
            reduce_motion: false,
            aod_mode: false,
            dev_mode: false,
            wireframe_on: false,
            surface_occluded: false,
            locale: UiLocale::ZhCn,
            work_area,
            now_s: 0.0,
            local_utc_offset_secs: 0,
            clock_live_enabled: false,
            live_clock_secs_of_day: None,
            hovered_card_id: None,
            dots_hovered_card_id: None,
            dots_visible_until: BTreeMap::new(),
            stack_dots_opacity: BTreeMap::new(),
            wheel_cooldown_until: BTreeMap::new(),
            card_pos_springs: BTreeMap::new(),
            stack_relay_transitions: BTreeMap::new(),
            value_springs: BTreeMap::new(),
            drag_session: None,
            external_drag_preview: None,
            photo_cache: HashMap::new(),
            photo_cache_order: VecDeque::new(),
            flash_rect: None,
            last_elements: Vec::new(),
            note_edits: HashMap::new(),
            note_edit_synced_text: HashMap::new(),
            note_edit_pending_text: HashMap::new(),
            focused_notepad_instance: None,
            callbacks: DesktopWidgetsCallbacks::default(),
        }
    }

    /// Stores a decoded local photo or album-cover texture in a bounded 24-entry LRU cache.
    pub fn set_photo_rgba(&mut self, path: String, width: u32, height: u32, rgba: Vec<u8>) {
        if path.is_empty() || width == 0 || height == 0 {
            return;
        }
        let is_media_art = path == shell_widget_ir::MEDIA_ARTWORK_PHOTO_KEY;
        let px = self.photo_cache.entry(path.clone()).or_default();
        let loaded = if is_media_art {
            load_straight_rgba_unpadded(px, width, height, rgba)
        } else {
            load_straight_rgba(px, width, height, rgba)
        };
        if loaded {
            self.photo_cache_order.retain(|p| p != &path);
            self.photo_cache_order.push_back(path);
            while self.photo_cache_order.len() > 24 {
                if let Some(evicted) = self.photo_cache_order.pop_front() {
                    self.photo_cache.remove(&evicted);
                }
            }
        }
    }

    /// Removes a previously cached photo entry by key (e.g. when playback stops).
    pub fn remove_photo_rgba(&mut self, path: &str) {
        self.photo_cache.remove(path);
        self.photo_cache_order.retain(|p| p != path);
    }

    /// Synchronizes `cards` from the controller while preserving real-time spring physics for
    /// card grid-snap moves, Smart Stack relay slides, and smooth gauge/ring value transitions.
    pub fn sync_cards_preserving_motion(&mut self, next_cards: Vec<DesktopWidgetCardView>) {
        let prev_map: HashMap<u64, DesktopWidgetCardView> = self
            .cards
            .iter()
            .map(|c| (c.card_id, c.clone()))
            .collect();
        let reduce = self.reduce_motion;
        let snap_values = reduce || self.surface_occluded || !self.desktop_focused;
        let mut live_card_ids = HashSet::with_capacity(next_cards.len());
        let mut live_val_keys = HashSet::new();

        for card in &next_cards {
            live_card_ids.insert(card.card_id);
            let is_dragging = self
                .drag_session
                .as_ref()
                .is_some_and(|d| d.card_id == card.card_id);
            if !is_dragging {
                if let Some((sx, sy)) = self.card_pos_springs.get_mut(&card.card_id) {
                    sx.set_target_with_motion(card.x_dip, reduce);
                    sy.set_target_with_motion(card.y_dip, reduce);
                } else {
                    self.card_pos_springs.insert(
                        card.card_id,
                        (AnalyticSpring1D::new(card.x_dip), AnalyticSpring1D::new(card.y_dip)),
                    );
                }
            }

            if card.is_stack() {
                self.stack_dots_opacity
                    .entry(card.card_id)
                    .or_insert_with(|| AnalyticSpring1D::normalized(0.0));
            } else {
                self.stack_dots_opacity.remove(&card.card_id);
                self.stack_relay_transitions.remove(&card.card_id);
            }

            if let Some(prev_card) = prev_map.get(&card.card_id)
                && prev_card.is_stack()
                && card.is_stack()
                && prev_card.active_index != card.active_index
                && !reduce
                && let Some(from_entry) = prev_card.active_entry().cloned()
                && let Some(next_entry) = card.active_entry()
                && from_entry.instance_id != next_entry.instance_id
            {
                let already_targeting = self
                    .stack_relay_transitions
                    .get(&card.card_id)
                    .is_some_and(|t| t.to_instance_id == next_entry.instance_id);
                if !already_targeting {
                    let prev_len = prev_card.entries.len().max(1);
                    let forward = (prev_card.active_index + 1) % prev_len == card.active_index;
                    let mut sp = AnalyticSpring1D::normalized(0.0);
                    sp.retarget_unit_progress(1.0);
                    self.stack_relay_transitions.insert(
                        card.card_id,
                        StackRelayTransition {
                            from_entry,
                            to_instance_id: next_entry.instance_id,
                            spring: sp,
                            direction: if forward { 1.0 } else { -1.0 },
                        },
                    );
                }
            }

            if let Some(entry) = card.active_entry()
                && let Some(tree) = &entry.tree
            {
                collect_tree_value_springs(
                    entry.instance_id,
                    &tree.root,
                    snap_values,
                    &mut self.value_springs,
                    &mut live_val_keys,
                );
            }
        }

        self.card_pos_springs
            .retain(|id, _| live_card_ids.contains(id));
        self.stack_relay_transitions
            .retain(|id, _| live_card_ids.contains(id));
        self.stack_dots_opacity
            .retain(|id, _| live_card_ids.contains(id));
        self.value_springs.retain(|k, _| live_val_keys.contains(k));
        self.cards = next_cards;
        sync_note_edits_from_cards(self);
    }

    /// Returns the live DIP rectangle for `card`, reflecting in-flight drags or snap springs.
    pub fn card_rect_dip(&self, card: &DesktopWidgetCardView) -> CardRectDip {
        let (w, h) = card.size.dimensions_dip();
        if let Some(sess) = &self.drag_session
            && sess.card_id == card.card_id
        {
            return CardRectDip {
                x: sess.live_x,
                y: sess.live_y,
                w,
                h,
            };
        }
        let (x, y) = self
            .card_pos_springs
            .get(&card.card_id)
            .map_or((card.x_dip, card.y_dip), |(sx, sy)| (sx.pos, sy.pos));
        CardRectDip { x, y, w, h }
    }

    /// Returns whether Smart Stack `card_id` should currently reveal its floating dots.
    pub fn should_show_stack_dots(&self, card: &DesktopWidgetCardView) -> bool {
        if !card.has_multiple_enabled_pages() {
            return false;
        }
        self.hovered_card_id == Some(card.card_id)
            || self.dots_hovered_card_id == Some(card.card_id)
            || self
                .dots_visible_until
                .get(&card.card_id)
                .is_some_and(|&until| self.now_s <= until)
            || self.stack_relay_transitions.contains_key(&card.card_id)
    }

    /// Current interpolated opacity `[0.0..=1.0]` for Smart Stack floating dots beside `card`.
    pub fn stack_dots_alpha(&self, card: &DesktopWidgetCardView) -> f32 {
        if !card.has_multiple_enabled_pages() {
            return 0.0;
        }
        if let Some(sp) = self.stack_dots_opacity.get(&card.card_id) {
            sp.pos.clamp(0.0, 1.0)
        } else if self.should_show_stack_dots(card) {
            1.0
        } else {
            0.0
        }
    }

    /// Returns whether Smart Stack floating page dots should currently appear beside `card`.
    pub fn dots_visible_for(&self, card: &DesktopWidgetCardView) -> bool {
        card.has_multiple_enabled_pages() && self.stack_dots_alpha(card) > 0.02
    }

    /// Triggers a 2Hz diagnostic flash box on `instance_id` for `2.5s`.
    pub fn trigger_flash(&mut self, instance_id: u64, rect_dip: [f32; 4]) {
        self.flash_rect = Some((instance_id, rect_dip, self.now_s + 2.5));
    }

    /// Clears active card/stack-dot hover state when the pointer exits the widget surface
    /// (including when `WS_EX_TRANSPARENT` re-engages before Win32 posts `WM_MOUSELEAVE`).
    pub fn clear_pointer_hover(&mut self) -> bool {
        let prev_card = self.hovered_card_id.take();
        let prev_dots = self.dots_hovered_card_id.take();
        if prev_card.is_none() && prev_dots.is_none() {
            return false;
        }
        for id in [prev_card, prev_dots].into_iter().flatten() {
            self.dots_visible_until.remove(&id);
            if let Some(sp) = self.stack_dots_opacity.get_mut(&id) {
                sp.retarget_unit_progress(0.0);
            }
        }
        true
    }

    /// Returns clickable DIP rectangles (`card_rect` + visible stack dots) so regions outside
    /// return `HTTRANSPARENT` and fall straight through to desktop / apps.
    pub fn compute_hit_rects_dip(&self) -> Vec<[f32; 4]> {
        let mut out = Vec::with_capacity(self.cards.len() * 2);
        let work_right = self.work_area[0] + self.work_area[2];
        for card in &self.cards {
            let r = self.card_rect_dip(card);
            out.push([r.x, r.y, r.w, r.h]);
            if self.dots_visible_for(card) {
                let others: Vec<CardRectDip> = self
                    .cards
                    .iter()
                    .filter(|c| c.card_id != card.card_id)
                    .map(|c| self.card_rect_dip(c))
                    .collect();
                let dot_cx = compute_stack_dot_center_x(r, &others, work_right);
                let enabled_len = card.enabled_entry_indices().len();
                let total_h = (enabled_len as f32) * 10.0;
                let dot_y = r.y + (r.h - total_h) * 0.5;
                let dot_left = (dot_cx - 7.0).min(r.x + r.w);
                let dot_right = dot_cx + 7.0;
                out.push([
                    dot_left,
                    dot_y - 2.0,
                    (dot_right - dot_left).max(14.0),
                    total_h + 4.0,
                ]);
            }
        }
        out
    }

    /// Returns DComp glass backdrop geometry `(rect_dip, corner_radius_dip, skip_glass)` for each
    /// visible card slot (plus any active cross-window external drag preview).
    pub fn compute_backdrop_regions(&self) -> Vec<([f32; 4], f32, bool)> {
        let mut out: Vec<([f32; 4], f32, bool)> = self
            .cards
            .iter()
            .filter(|card| {
                !self
                    .drag_session
                    .as_ref()
                    .is_some_and(|d| d.card_id == card.card_id && d.cross_monitor_hidden)
            })
            .map(|card| {
                let r = self.card_rect_dip(card);
                let mode = card
                    .mode_override
                    .unwrap_or_else(|| self.appearance_policy.resolve(self.desktop_focused));
                let has_custom_solid = mode == WidgetRenderMode::FullColor
                    && card
                        .active_entry()
                        .and_then(|e| e.tree.as_ref())
                        .is_some_and(|t| {
                            !matches!(t.background, shell_widget_ir::WidgetBackground::SystemGlass)
                        });
                (
                    [r.x, r.y, r.w, r.h],
                    card.size.outer_radius_dip(),
                    self.reduce_transparency || has_custom_solid,
                )
            })
            .collect();
        if let Some(preview) = &self.external_drag_preview {
            let (pw, ph) = preview.size.dimensions_dip();
            let mode = self.appearance_policy.resolve(self.desktop_focused);
            let has_custom_solid = mode == WidgetRenderMode::FullColor
                && preview.tree.as_ref().is_some_and(|t| {
                    !matches!(t.background, shell_widget_ir::WidgetBackground::SystemGlass)
                });
            out.push((
                [preview.live_x, preview.live_y, pw, ph],
                preview.size.outer_radius_dip(),
                self.reduce_transparency || has_custom_solid,
            ));
        }
        out
    }

    /// Updates whether the host desktop surface is completely occluded by a fullscreen or
    /// maximized window. When occluded, snaps active value springs and halts poll wakeups.
    pub fn set_surface_occluded(&mut self, occluded: bool) -> bool {
        if self.surface_occluded == occluded {
            return false;
        }
        self.surface_occluded = occluded;
        if occluded {
            for sp in self.value_springs.values_mut() {
                sp.snap_to(sp.target);
            }
        }
        true
    }

    /// Commits any active IME composition, flushes edited scratchpad text, and blurs focus.
    pub fn blur_and_flush_focused_notepad(&mut self, tx: &mut Tx) -> bool {
        flush_and_blur_focused_notepad(self, tx, false)
    }
}

const SWEEP_CLOCK_HZ: f64 = 15.0;
const AMBIENT_WIDGET_STEP_SECS: f64 = 1.0 / 20.0;
const VALUE_SPRING_DEADBAND: f32 = 0.015;
const VALUE_SPRING_POS_EPS: f32 = 0.005;
const VALUE_SPRING_VEL_EPS: f32 = 0.04;
const WIDGET_POLL_WAKE_KEY: WakeKey = WakeKey::new(0x5749_4447_4554);

/// Exact-deadline poll driving tiered ambient clock sweep (`15 Hz` focused / `1 Hz` unfocused /
/// `0 Hz` occluded), 20 Hz telemetry/shimmer transitions, interactive VSync springs, Smart Stack
/// dot auto-hide (`1.8s`), and Dev Mode 2Hz flash blink.
pub fn desktop_widgets_poll(s: &mut DesktopWidgetsState, now: f64, tx: &mut Tx) -> bool {
    let prev_now = s.now_s;
    s.now_s = now;
    let dt_interactive = if prev_now > 0.0 && now > prev_now {
        (now - prev_now).clamp(1.0 / 360.0, 0.05) as f32
    } else {
        1.0 / 120.0
    };
    let dt_ambient = if prev_now > 0.0 && now > prev_now {
        (now - prev_now).clamp(1.0 / 360.0, 0.12) as f32
    } else {
        AMBIENT_WIDGET_STEP_SECS as f32
    };
    let mut dirty = step_motion_springs(s, dt_interactive, dt_ambient);
    let interactive_vsync = !s.surface_occluded && interactive_springs_active(s);

    let expired_dots: Vec<u64> = s
        .dots_visible_until
        .iter()
        .filter_map(|(id, &until)| (now > until).then_some(*id))
        .collect();
    for id in expired_dots {
        s.dots_visible_until.remove(&id);
        dirty = true;
    }

    let mut next_wake: Option<f64> = s.dots_visible_until.values().copied().fold(None, |acc, t| {
        Some(acc.map_or(t, |cur: f64| cur.min(t)))
    });

    if !s.surface_occluded && value_springs_active(s) {
        let val_wake = now + AMBIENT_WIDGET_STEP_SECS;
        next_wake = Some(next_wake.map_or(val_wake, |cur| cur.min(val_wake)));
    }
    if !s.surface_occluded && !s.reduce_motion && !s.aod_mode && any_card_skeleton_loading(s) {
        if prev_now <= 0.0 || (prev_now * 20.0).floor() != (now * 20.0).floor() {
            dirty = true;
        }
        let skel_wake = now + AMBIENT_WIDGET_STEP_SECS;
        next_wake = Some(next_wake.map_or(skel_wake, |cur| cur.min(skel_wake)));
    }

    if let Some((_id, _rect, deadline)) = s.flash_rect {
        if now > deadline {
            s.flash_rect = None;
            dirty = true;
        } else {
            let prev_half = (prev_now * 2.0).floor() as i64;
            let cur_half = (now * 2.0).floor() as i64;
            if prev_half != cur_half {
                dirty = true;
            }
            let next_toggle = ((cur_half + 1) as f64) * 0.5;
            let flash_wake = next_toggle.min(deadline);
            next_wake = Some(next_wake.map_or(flash_wake, |cur| cur.min(flash_wake)));
        }
    }

    if !s.surface_occluded {
        if let Some(any_sweep) = active_live_clock_sweep(s) {
            let unix_secs_f = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0.0, |d| d.as_secs_f64());
            let sod = (unix_secs_f + f64::from(s.local_utc_offset_secs)).rem_euclid(86_400.0);
            let use_sweep =
                any_sweep && !s.reduce_motion && (s.desktop_focused || s.hovered_card_id.is_some());
            if use_sweep {
                let slot = (sod * SWEEP_CLOCK_HZ).floor();
                let quantized_sod = slot / SWEEP_CLOCK_HZ;
                if s.live_clock_secs_of_day != Some(quantized_sod) {
                    s.live_clock_secs_of_day = Some(quantized_sod);
                    dirty = true;
                }
                let rem = ((1.0 - (sod * SWEEP_CLOCK_HZ).fract()) / SWEEP_CLOCK_HZ)
                    .clamp(0.018, 1.0 / SWEEP_CLOCK_HZ);
                let sweep_wake = now + rem;
                next_wake = Some(next_wake.map_or(sweep_wake, |cur| cur.min(sweep_wake)));
            } else {
                let floored = sod.floor();
                if s.live_clock_secs_of_day != Some(floored) {
                    s.live_clock_secs_of_day = Some(floored);
                    dirty = true;
                }
                let rem = (1.0 - sod.fract()).clamp(0.02, 1.0);
                let tick_wake = now + rem;
                next_wake = Some(next_wake.map_or(tick_wake, |cur| cur.min(tick_wake)));
            }
        } else if s.live_clock_secs_of_day.is_some() {
            s.live_clock_secs_of_day = None;
        }
    }

    if interactive_vsync {
        tx.cancel_wake(WIDGET_POLL_WAKE_KEY);
        tx.instant();
        tx.wake_after(Duration::ZERO);
    } else if let Some(t) = next_wake {
        tx.wake_at_key(WIDGET_POLL_WAKE_KEY, t);
    } else {
        tx.cancel_wake(WIDGET_POLL_WAKE_KEY);
    }
    dirty
}

fn collect_tree_value_springs(
    inst_id: u64,
    node: &KeyedWidgetNode,
    instant_snap: bool,
    springs: &mut BTreeMap<String, AnalyticSpring1D>,
    keep_keys: &mut HashSet<String>,
) {
    let key = format!("w{inst_id}-{}", node.key);
    match &node.node {
        WidgetNode::ProgressRing { value_01, .. } | WidgetNode::LinearGauge { value_01, .. } => {
            let v = if value_01.is_finite() {
                value_01.clamp(0.0, 1.0)
            } else {
                0.0
            };
            keep_keys.insert(key.clone());
            if let Some(sp) = springs.get_mut(&key) {
                if instant_snap || (sp.pos - v).abs() < VALUE_SPRING_DEADBAND {
                    sp.snap_to(v);
                } else {
                    sp.retarget_unit_progress(v);
                }
            } else {
                springs.insert(
                    key,
                    AnalyticSpring1D::with_tolerance(v, VALUE_SPRING_POS_EPS, VALUE_SPRING_VEL_EPS),
                );
            }
        }
        WidgetNode::Column { children, .. }
        | WidgetNode::Row { children, .. }
        | WidgetNode::ZStack { children } => {
            for c in children {
                collect_tree_value_springs(inst_id, c, instant_snap, springs, keep_keys);
            }
        }
        WidgetNode::CardSection { child, .. } => {
            collect_tree_value_springs(inst_id, child, instant_snap, springs, keep_keys);
        }
        _ => {}
    }
}

fn step_motion_springs(s: &mut DesktopWidgetsState, dt_interactive: f32, dt_ambient: f32) -> bool {
    let mut changed = false;
    let dragging_id = s.drag_session.as_ref().map(|d| d.card_id);
    let snap_interactive = s.reduce_motion || s.surface_occluded;
    let snap_values = snap_interactive || !s.desktop_focused;

    for (&id, (sx, sy)) in &mut s.card_pos_springs {
        if dragging_id == Some(id) {
            if let Some(sess) = &s.drag_session {
                sx.snap_to(sess.live_x);
                sy.snap_to(sess.live_y);
            }
            continue;
        }
        if snap_interactive {
            if !sx.settled || !sy.settled {
                sx.snap_to(sx.target);
                sy.snap_to(sy.target);
                changed = true;
            }
        } else {
            changed |= sx.step(SPRING_WIDGET_GRID_SNAP, dt_interactive);
            changed |= sy.step(SPRING_WIDGET_GRID_SNAP, dt_interactive);
        }
    }

    for tr in s.stack_relay_transitions.values_mut() {
        if snap_interactive {
            if !tr.spring.settled {
                tr.spring.snap_to(tr.spring.target);
                changed = true;
            }
        } else {
            changed |= tr
                .spring
                .step_unit_progress(SPRING_WIDGET_STACK_RELAY, dt_interactive);
        }
    }
    s.stack_relay_transitions
        .retain(|_, tr| !tr.spring.settled);

    let dot_targets: Vec<(u64, f32)> = s
        .cards
        .iter()
        .filter(|c| c.is_stack())
        .map(|c| (c.card_id, if s.should_show_stack_dots(c) { 1.0 } else { 0.0 }))
        .collect();
    for (id, target) in dot_targets {
        let sp = s
            .stack_dots_opacity
            .entry(id)
            .or_insert_with(|| AnalyticSpring1D::normalized(0.0));
        if snap_interactive {
            if (sp.pos - target).abs() > 0.0 || !sp.settled {
                sp.snap_to(target);
                changed = true;
            }
        } else {
            sp.retarget_unit_progress(target);
            changed |= sp.step_unit_progress(SPRING_WIDGET_DOTS_REVEAL, dt_interactive);
        }
    }

    for sp in s.value_springs.values_mut() {
        if snap_values {
            if !sp.settled {
                sp.snap_to(sp.target);
                changed = true;
            }
        } else {
            changed |= sp.step_unit_progress(SPRING_WIDGET_VALUE_SMOOTH, dt_ambient);
        }
    }
    changed
}

fn interactive_springs_active(s: &DesktopWidgetsState) -> bool {
    s.card_pos_springs
        .values()
        .any(|(sx, sy)| !sx.settled || !sy.settled)
        || s.stack_relay_transitions.values().any(|tr| !tr.spring.settled)
        || s.stack_dots_opacity.values().any(|sp| !sp.settled)
}

fn value_springs_active(s: &DesktopWidgetsState) -> bool {
    s.value_springs.values().any(|sp| !sp.settled)
}

fn any_card_skeleton_loading(s: &DesktopWidgetsState) -> bool {
    s.cards.iter().any(|card| {
        card.active_entry().is_some_and(|entry| {
            matches!(
                entry.health,
                WidgetHealthState::Ok { .. } | WidgetHealthState::UiWarn { .. }
            ) && entry
                .tree
                .as_ref()
                .is_none_or(|t| t.skeleton_loading || t.size != card.size)
        })
    })
}

/// Root declarative Rune view function for the transparent `desktop_widgets` surface.
pub fn desktop_widgets_view(
    state: &DesktopWidgetsState,
    _cx: &mut Cx<DesktopWidgetsState>,
) -> El {
    let mut root = el()
        .key("desktop-widgets-root")
        .w(state.work_area[2].max(1.0))
        .h(state.work_area[3].max(1.0))
        .on_window_focus(|st: &mut DesktopWidgetsState, focused, tx| {
            if !focused {
                flush_and_blur_focused_notepad(st, tx, true);
            }
        });
    for card in &state.cards {
        root = root.child(render_desktop_widget_card(state, card));
    }
    if let Some(preview) = &state.external_drag_preview {
        root = root.child(render_external_drag_preview(state, preview));
    }
    root
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};
    use shell_widget_ir::{
        KeyedWidgetNode, WidgetBackground, WidgetHealthState, WidgetNode, WidgetSize, WidgetTree,
    };

    fn make_clock_card(sweep_seconds: bool, x_dip: f32) -> DesktopWidgetCardView {
        let tree = WidgetTree {
            manifest_id: "clock_calendar".to_string(),
            size: WidgetSize::Small,
            background: WidgetBackground::SystemGlass,
            next_refresh_secs: 60,
            smart_relevance_score: 0.85,
            skeleton_loading: false,
            root: KeyedWidgetNode::new(
                "clk",
                WidgetNode::AnalogClock {
                    hour: 10,
                    minute: 30,
                    second: 15,
                    diameter_dip: 120.0,
                    show_seconds: true,
                    dial_style: "auto".to_string(),
                    sweep_seconds,
                    live: true,
                },
            ),
        };
        let entry = DesktopWidgetItemView {
            instance_id: 1,
            widget_id: "clock_calendar".to_string(),
            display_name: "时钟".to_string(),
            enabled: true,
            tree: Some(tree),
            health: WidgetHealthState::Ok { render_us: 100 },
            ui_issues: Vec::new(),
        };
        DesktopWidgetCardView {
            card_id: 1,
            x_dip,
            y_dip: 48.0,
            size: WidgetSize::Small,
            mode_override: None,
            smart_rotate_enabled: false,
            active_index: 0,
            entries: vec![entry],
        }
    }

    #[test]
    fn poll_paces_sweep_clock_unfocused_tick_and_occluded_idle() {
        let mut st = DesktopWidgetsState::new([0.0, 0.0, 1280.0, 800.0], true, false);
        st.clock_live_enabled = true;
        st.desktop_focused = true;
        let mut rt = Runtime::new(st, desktop_widgets_view, (1280.0, 800.0), Env::new(true, 1.0));
        rt.poll = Some(desktop_widgets_poll);
        rt.frame(0.0);
        assert_eq!(rt.wake_deadline(), None);

        rt.update(|s, _| {
            s.sync_cards_preserving_motion(vec![make_clock_card(true, 40.0)]);
        });
        rt.frame(1.0 / 60.0);
        let sweep_due = rt.wake_deadline().expect("focused sweep schedules ~15Hz wake");
        let delta = sweep_due - rt.clock;
        assert!((0.016..=0.08).contains(&delta), "unexpected sweep delta {delta}");
        assert!(rt.state.live_clock_secs_of_day.is_some());

        rt.update(|s, _| s.desktop_focused = false);
        rt.frame(0.1);
        let bg_due = rt.wake_deadline().expect("unfocused sweep drops to 1Hz");
        assert!(bg_due >= rt.clock && bg_due <= rt.clock + 1.05);

        rt.update(|s, _| { s.set_surface_occluded(true); });
        rt.frame(0.2);
        assert_eq!(rt.wake_deadline(), None);

        rt.update(|s, _| {
            s.set_surface_occluded(false);
            s.aod_mode = true;
        });
        rt.frame(1.1);
        assert_eq!(rt.wake_deadline(), None);
        assert_eq!(rt.state.live_clock_secs_of_day, None);
    }

    #[test]
    fn card_position_spring_converges_cleanly_to_new_target() {
        let mut st = DesktopWidgetsState::new([0.0, 0.0, 1280.0, 800.0], true, false);
        st.sync_cards_preserving_motion(vec![make_clock_card(false, 40.0)]);
        st.sync_cards_preserving_motion(vec![make_clock_card(false, 220.0)]);
        let mut rt = Runtime::new(st, desktop_widgets_view, (1280.0, 800.0), Env::new(true, 1.0));
        rt.poll = Some(desktop_widgets_poll);

        for _ in 0..90 {
            rt.frame(1.0 / 60.0);
        }
        let sp = rt.state.card_pos_springs.get(&1).expect("card pos spring exists");
        assert!((sp.0.pos - 220.0).abs() < 1.0);
    }

    #[test]
    fn skeleton_screen_covers_loading_and_mismatch_without_hover_gear() {
        let make_card = |tree: Option<WidgetTree>, size: WidgetSize| DesktopWidgetCardView {
            card_id: 7,
            x_dip: 24.0,
            y_dip: 44.0,
            size,
            mode_override: None,
            smart_rotate_enabled: false,
            active_index: 0,
            entries: vec![DesktopWidgetItemView {
                instance_id: 70,
                widget_id: "weather_air".to_string(),
                display_name: "天气".to_string(),
                enabled: true,
                tree,
                health: WidgetHealthState::Ok { render_us: 10 },
                ui_issues: Vec::new(),
            }],
        };

        let mut st = DesktopWidgetsState::new([0.0, 0.0, 1280.0, 800.0], true, false);
        st.hovered_card_id = Some(7);
        st.sync_cards_preserving_motion(vec![make_card(None, WidgetSize::Medium)]);
        let mut rt = Runtime::new(st, desktop_widgets_view, (1280.0, 800.0), Env::new(true, 1.0));
        rt.poll = Some(desktop_widgets_poll);
        rt.frame(0.016);
        assert!(rt.find("w70-skeleton-root").is_some(), "unhydrated card must render skeleton");
        assert!(rt.find("w7-chrome-settings").is_none(), "floating hover gear button must be removed");
        assert!(rt.wake_deadline().is_some_and(|d| d <= rt.clock + 0.075), "shimmer wakes at 20Hz");

        let mismatched = make_clock_card(false, 24.0).entries[0].tree.clone();
        rt.update(|s, _| s.sync_cards_preserving_motion(vec![make_card(mismatched, WidgetSize::Medium)]));
        rt.frame(0.016);
        assert!(rt.find("w70-skeleton-root").is_some(), "mismatched resize tree shows skeleton");

        let mut explicit_skel = make_clock_card(false, 24.0).entries[0].tree.clone().unwrap();
        explicit_skel.size = WidgetSize::Medium;
        explicit_skel.skeleton_loading = true;
        rt.update(|s, _| s.sync_cards_preserving_motion(vec![make_card(Some(explicit_skel.clone()), WidgetSize::Medium)]));
        rt.frame(0.016);
        assert!(rt.find("w70-skeleton-root").is_some(), "skeleton_loading tree renders skeleton");

        explicit_skel.skeleton_loading = false;
        rt.update(|s, _| s.sync_cards_preserving_motion(vec![make_card(Some(explicit_skel), WidgetSize::Medium)]));
        for _ in 0..4 {
            rt.frame(0.05);
        }
        assert!(rt.find("w70-skeleton-root").is_none(), "hydrated card replaces skeleton");
        assert!(rt.find("w70-clk").is_some(), "hydrated clock widget becomes live");
        assert_eq!(rt.wake_deadline(), None, "idle hydrated static card causes zero wakeups");
    }

    #[test]
    fn clear_pointer_hover_resets_dots_and_bridges_dot_gap() {
        let mut stack = make_clock_card(false, 24.0);
        let mut second = stack.entries[0].clone();
        second.instance_id = 2;
        stack.entries.push(second);

        let mut st = DesktopWidgetsState::new([0.0, 0.0, 1280.0, 800.0], true, false);
        st.sync_cards_preserving_motion(vec![stack]);
        st.hovered_card_id = Some(1);
        st.dots_visible_until.insert(1, 5.0);
        st.stack_dots_opacity.get_mut(&1).unwrap().snap_to(1.0);

        let rects = st.compute_hit_rects_dip();
        assert_eq!(rects.len(), 2);
        assert!(rects[1][0] <= rects[0][0] + rects[0][2], "dot hit rect must bridge gap from card right edge");

        assert!(st.clear_pointer_hover());
        assert!(!st.clear_pointer_hover());
        assert_eq!(st.hovered_card_id, None);
        assert_eq!(st.dots_hovered_card_id, None);
        assert!(!st.dots_visible_until.contains_key(&1));
        assert_eq!(st.stack_dots_opacity.get(&1).unwrap().target, 0.0);
    }
}

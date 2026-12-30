//! Reactive UI state, hit/backdrop region derivation, and native-VSync `Live<T>` motion poll
//! loop for desktop widgets (`DesktopWidgetsState`).

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque, hash_map::DefaultHasher};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, atomic::{AtomicU64, Ordering}};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rune::{Cx, El, ElementInfo, Live, LiveRev, Pixels, TextEdit, Tx, WakeKey, el};
use shell_widget_ir::{
    KeyedWidgetNode, UiAuditIssue, WidgetAppearancePolicy, WidgetBackground, WidgetCategory,
    WidgetHealthState, WidgetNode, WidgetRenderMode, WidgetSize, WidgetTree,
};

use crate::i18n::UiLocale;
use crate::motion::{AnalyticSpring1D, SPRING_WIDGET_DOTS_REVEAL, SPRING_WIDGET_GRID_SNAP, SPRING_WIDGET_STACK_RELAY, SPRING_WIDGET_VALUE_SMOOTH};
use crate::state::{load_straight_rgba, load_straight_rgba_unpadded};

use super::card::render_desktop_widget_card;
use super::grid::{CardRectDip, compute_stack_dot_center_x};
use super::notepad::{WidgetNoteTextChangeCallback, active_live_clock_sweep, flush_and_blur_focused_notepad, sync_note_edits_from_cards};
use super::primitives::WidgetNodeActionCallback;
use super::stack_motion::render_external_drag_preview;

#[derive(Clone, Debug, PartialEq)]
pub struct DesktopWidgetItemView {
    pub instance_id: u64, pub widget_id: String, pub display_name: String, pub enabled: bool,
    pub tree: Option<Arc<WidgetTree>>, pub health: WidgetHealthState, pub ui_issues: Vec<UiAuditIssue>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DesktopWidgetCardView {
    pub card_id: u64, pub x_dip: f32, pub y_dip: f32, pub size: WidgetSize,
    pub mode_override: Option<WidgetRenderMode>, pub smart_rotate_enabled: bool,
    pub active_index: usize, pub entries: Vec<DesktopWidgetItemView>,
}

impl DesktopWidgetCardView {
    pub fn enabled_entry_indices(&self) -> Vec<usize> {
        if self.entries.is_empty() { return Vec::new(); }
        let enabled: Vec<usize> = self.entries.iter().enumerate().filter_map(|(i, e)| e.enabled.then_some(i)).collect();
        if enabled.is_empty() { vec![0] } else { enabled }
    }

    pub fn effective_active_index(&self) -> Option<usize> {
        let n = self.entries.len();
        if n == 0 { return None; }
        let raw = self.active_index % n;
        if self.entries[raw].enabled { return Some(raw); }
        ((raw + 1)..n).chain(0..raw).find(|&i| self.entries[i].enabled).or(Some(0))
    }

    pub fn active_entry(&self) -> Option<&DesktopWidgetItemView> { self.effective_active_index().and_then(|i| self.entries.get(i)) }
    pub fn is_stack(&self) -> bool { self.entries.len() > 1 }
    pub fn has_multiple_enabled_pages(&self) -> bool { self.entries.iter().filter(|e| e.enabled).take(2).count() > 1 }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WidgetGalleryTemplate {
    pub widget_id: String, pub display_name: String, pub description: String, pub category: WidgetCategory,
    pub supported_sizes: Vec<WidgetSize>, pub default_size: WidgetSize, pub builtin: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WidgetDragSession {
    pub card_id: u64, pub start_card_x: f32, pub start_card_y: f32, pub live_x: f32, pub live_y: f32,
    pub merge_target_card_id: Option<u64>, pub cross_monitor_hidden: bool,
}

pub type WidgetMoveCommitCallback = Arc<dyn Fn(u64, f32, f32, Option<u64>) + Send + Sync>;
pub type WidgetCardDragMoveCallback = Arc<dyn Fn(u64, Option<(i32, i32)>) -> bool + Send + Sync>;
pub type WidgetCardDragEndCallback = Arc<dyn Fn(u64, Option<(i32, i32)>, bool) -> bool + Send + Sync>;
pub type WidgetContextMenuCallback = Arc<dyn Fn(u64, f32, f32) + Send + Sync>;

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
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.debug_struct("DesktopWidgetsCallbacks").finish_non_exhaustive() }
}

#[derive(Clone, Debug)]
pub struct StackRelayTransition {
    pub from_entry: DesktopWidgetItemView, pub to_instance_id: u64, pub spring: AnalyticSpring1D, pub direction: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExternalWidgetDragPreview {
    pub widget_id: String, pub display_name: String, pub size: WidgetSize, pub tree: Option<Arc<WidgetTree>>,
    pub live_x: f32, pub live_y: f32, pub snapped_x: f32, pub snapped_y: f32, pub merge_target_card_id: Option<u64>,
}

/// Lock-free `Live<T>` motion handles updated in place without rebuilding `El` trees; reads use mirror state.
#[derive(Clone, Debug)]
pub(super) struct CardLiveHandles {
    pub pos_offset: Live<[f32; 2]>, pub dots_alpha: Live<f32>, pub dots_offset: Live<[f32; 2]>,
    pub relay_out_offset: Live<[f32; 2]>, pub relay_out_scale: Live<f32>, pub relay_out_opacity: Live<f32>,
    pub relay_in_offset: Live<[f32; 2]>, pub relay_in_scale: Live<f32>, pub relay_in_opacity: Live<f32>,
}

impl CardLiveHandles {
    pub fn new(dots_alpha: f32) -> Self {
        Self {
            pos_offset: Live::new([0.0, 0.0]), dots_alpha: Live::new(dots_alpha), dots_offset: Live::new([(1.0 - dots_alpha) * -3.0, 0.0]),
            relay_out_offset: Live::new([0.0, 0.0]), relay_out_scale: Live::new(1.0), relay_out_opacity: Live::new(1.0),
            relay_in_offset: Live::new([0.0, 0.0]), relay_in_scale: Live::new(0.92), relay_in_opacity: Live::new(0.28),
        }
    }

    pub fn sync_relay(&self, tr: &StackRelayTransition, h: f32) -> bool {
        let (t, dir) = (tr.spring.pos.clamp(0.0, 1.0), if tr.direction >= 0.0 { 1.0 } else { -1.0 });
        self.relay_out_offset.set([0.0, -dir * t * (h * 0.94)])
            | self.relay_out_scale.set((1.0 - 0.08 * t).clamp(0.88, 1.0))
            | self.relay_out_opacity.set((1.0 - t * 1.12).clamp(0.0, 1.0))
            | self.relay_in_offset.set([0.0, dir * (1.0 - t) * (h * 0.96)])
            | self.relay_in_scale.set((0.92 + 0.08 * t).clamp(0.88, 1.0))
            | self.relay_in_opacity.set((0.28 + 0.72 * t).clamp(0.0, 1.0))
    }
}

#[derive(Clone, Debug)]
pub(super) struct ClockLiveHandles {
    pub sweep_rev: LiveRev,
    pub tick_rev: LiveRev,
    pub sod_bits: Arc<AtomicU64>,
    last_sweep_q: i64,
    last_tick_q: i64,
}

impl ClockLiveHandles {
    fn new() -> Self {
        Self {
            sweep_rev: LiveRev::new(),
            tick_rev: LiveRev::new(),
            sod_bits: Arc::new(AtomicU64::new(0.0_f64.to_bits())),
            last_sweep_q: i64::MIN,
            last_tick_q: i64::MIN,
        }
    }

    pub fn update_from_sod(&mut self, sod: f64, sweep_active: bool) -> bool {
        let eff_sod = if sweep_active { sod } else { sod.floor() };
        self.sod_bits.store(eff_sod.to_bits(), Ordering::Relaxed);
        let (sweep_q, tick_q) = ((eff_sod * 240.0).floor() as i64, sod.floor() as i64);
        let mut dirty = false;
        if sweep_q != self.last_sweep_q {
            self.sweep_rev.bump();
            self.last_sweep_q = sweep_q;
            dirty = true;
        }
        if tick_q != self.last_tick_q {
            self.tick_rev.bump();
            self.last_tick_q = tick_q;
            dirty = true;
        }
        dirty
    }
}

#[derive(Clone, Debug)]
pub struct DesktopWidgetsState {
    pub cards: Vec<DesktopWidgetCardView>,
    pub appearance_policy: WidgetAppearancePolicy,
    pub desktop_focused: bool, pub dark: bool, pub reduce_transparency: bool, pub reduce_motion: bool,
    pub aod_mode: bool, pub dev_mode: bool, pub wireframe_on: bool, pub surface_occluded: bool,
    pub locale: UiLocale, pub work_area: [f32; 4], pub now_s: f64, pub local_utc_offset_secs: i32,
    pub clock_live_enabled: bool, pub live_clock_secs_of_day: Option<f64>,
    pub hovered_card_id: Option<u64>, pub dots_hovered_card_id: Option<u64>,
    pub dots_visible_until: BTreeMap<u64, f64>, pub stack_dots_opacity: BTreeMap<u64, AnalyticSpring1D>,
    pub wheel_cooldown_until: BTreeMap<u64, f64>, pub card_pos_springs: BTreeMap<u64, (AnalyticSpring1D, AnalyticSpring1D)>,
    pub stack_relay_transitions: BTreeMap<u64, StackRelayTransition>, pub value_springs: BTreeMap<String, AnalyticSpring1D>,
    pub drag_session: Option<WidgetDragSession>, pub external_drag_preview: Option<ExternalWidgetDragPreview>,
    pub photo_cache: HashMap<String, Pixels>, pub photo_luma: HashMap<String, f32>, pub photo_cache_order: VecDeque<String>,
    pub flash_rect: Option<(u64, [f32; 4], f64)>, pub last_elements: Vec<ElementInfo>,
    pub note_edits: HashMap<u64, TextEdit>, pub note_edit_synced_text: HashMap<u64, String>,
    pub note_edit_pending_text: HashMap<u64, (String, Instant)>, pub note_edit_revs: HashMap<u64, u64>,
    pub(super) note_slot_ids: HashMap<u64, String>, pub focused_notepad_instance: Option<u64>,
    pub callbacks: DesktopWidgetsCallbacks, pub(super) drag_exceeded_deadzone: bool,
    pub(super) card_live: HashMap<u64, CardLiveHandles>, pub(super) live_values: HashMap<String, Live<f32>>,
    pub(super) live_trims: HashMap<String, Live<[f32; 2]>>, pub(super) live_bound_instances: HashSet<u64>,
    pub(super) live_clock_hands: ClockLiveHandles, pub(super) clock_anchor: (Instant, f64),
    pub(super) clock_drift_checked_at: f64, pub(super) clock_sweep_cache: (u64, Option<bool>),
    pub(super) keyed_wake_armed: bool,
}

fn unix_secs_now() -> f64 { SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64()) }

fn sample_rgba_avg_luminance(rgba: &[u8]) -> Option<f32> {
    let total = rgba.len() / 4;
    if total == 0 { return None; }
    let (step, mut sum, mut count, mut i) = ((total / 256).max(1), 0.0_f64, 0usize, 0usize);
    while i < total {
        let off = i * 4;
        if f64::from(rgba[off + 3]) / 255.0 > 0.05 {
            let lin = |u: u8| { let s = f64::from(u) / 255.0; if s <= 0.03928 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) } };
            sum += 0.2126 * lin(rgba[off]) + 0.7152 * lin(rgba[off + 1]) + 0.0722 * lin(rgba[off + 2]);
            count += 1;
        }
        i += step;
    }
    (count > 0).then_some((sum / count as f64) as f32)
}

impl DesktopWidgetsState {
    pub fn new(work_area: [f32; 4], dark: bool, reduce_transparency: bool) -> Self {
        Self {
            cards: Vec::new(), appearance_policy: WidgetAppearancePolicy::AlwaysFullColor,
            desktop_focused: false, dark, reduce_transparency, reduce_motion: false, aod_mode: false,
            dev_mode: false, wireframe_on: false, surface_occluded: false, locale: UiLocale::ZhCn,
            work_area, now_s: 0.0, local_utc_offset_secs: 0, clock_live_enabled: false, live_clock_secs_of_day: None,
            hovered_card_id: None, dots_hovered_card_id: None, dots_visible_until: BTreeMap::new(),
            stack_dots_opacity: BTreeMap::new(), wheel_cooldown_until: BTreeMap::new(),
            card_pos_springs: BTreeMap::new(), stack_relay_transitions: BTreeMap::new(), value_springs: BTreeMap::new(),
            drag_session: None, external_drag_preview: None, photo_cache: HashMap::new(), photo_luma: HashMap::new(),
            photo_cache_order: VecDeque::new(), flash_rect: None, last_elements: Vec::new(),
            note_edits: HashMap::new(), note_edit_synced_text: HashMap::new(), note_edit_pending_text: HashMap::new(),
            note_edit_revs: HashMap::new(), note_slot_ids: HashMap::new(), focused_notepad_instance: None,
            callbacks: DesktopWidgetsCallbacks::default(), drag_exceeded_deadzone: false, card_live: HashMap::new(),
            live_values: HashMap::new(), live_trims: HashMap::new(), live_bound_instances: HashSet::new(),
            live_clock_hands: ClockLiveHandles::new(), clock_anchor: (Instant::now(), unix_secs_now()),
            clock_drift_checked_at: 0.0, clock_sweep_cache: (u64::MAX, None), keyed_wake_armed: false,
        }
    }

    pub(super) fn bump_note_edit_rev(&mut self, inst_id: u64) {
        let rev = self.note_edit_revs.entry(inst_id).or_insert(0);
        *rev = rev.wrapping_add(1);
    }

    pub fn set_photo_rgba(&mut self, path: String, width: u32, height: u32, rgba: Vec<u8>) {
        if path.is_empty() || width == 0 || height == 0 { return; }
        let avg_luma = sample_rgba_avg_luminance(&rgba);
        let px = self.photo_cache.entry(path.clone()).or_default();
        let loaded = if path == shell_widget_ir::MEDIA_ARTWORK_PHOTO_KEY { load_straight_rgba_unpadded(px, width, height, rgba) } else { load_straight_rgba(px, width, height, rgba) };
        if loaded {
            if let Some(luma) = avg_luma { self.photo_luma.insert(path.clone(), luma); }
            self.photo_cache_order.retain(|p| p != &path);
            self.photo_cache_order.push_back(path);
            while self.photo_cache_order.len() > 24 {
                if let Some(ev) = self.photo_cache_order.pop_front() { self.photo_cache.remove(&ev); self.photo_luma.remove(&ev); }
            }
        }
    }

    pub fn remove_photo_rgba(&mut self, path: &str) {
        self.photo_cache.remove(path); self.photo_luma.remove(path); self.photo_cache_order.retain(|p| p != path);
    }

    pub fn sync_cards_preserving_motion(&mut self, next_cards: Vec<DesktopWidgetCardView>) {
        let prev_map: HashMap<u64, DesktopWidgetCardView> = self.cards.iter().map(|c| (c.card_id, c.clone())).collect();
        let (reduce, snap_values) = (self.reduce_motion, self.reduce_motion || self.surface_occluded || !self.desktop_focused);
        let (mut live_ids, mut keep_springs, mut live_vals, mut live_trims) = (HashSet::with_capacity(next_cards.len()), HashSet::new(), HashSet::new(), HashSet::new());
        self.live_bound_instances.clear();
        self.clock_sweep_cache.0 = u64::MAX;

        for card in &next_cards {
            live_ids.insert(card.card_id);
            if !self.drag_session.as_ref().is_some_and(|d| d.card_id == card.card_id) {
                if let Some((sx, sy)) = self.card_pos_springs.get_mut(&card.card_id) {
                    sx.set_target_with_motion(card.x_dip, reduce); sy.set_target_with_motion(card.y_dip, reduce);
                } else {
                    self.card_pos_springs.insert(card.card_id, (AnalyticSpring1D::new(card.x_dip), AnalyticSpring1D::new(card.y_dip)));
                }
            }
            if card.is_stack() { self.stack_dots_opacity.entry(card.card_id).or_insert_with(|| AnalyticSpring1D::normalized(0.0)); }
            else { self.stack_dots_opacity.remove(&card.card_id); self.stack_relay_transitions.remove(&card.card_id); }

            if let Some(prev) = prev_map.get(&card.card_id)
                && prev.is_stack() && card.is_stack() && prev.active_index != card.active_index && !reduce
                && let Some(from_entry) = prev.active_entry().cloned() && let Some(next_entry) = card.active_entry()
                && from_entry.instance_id != next_entry.instance_id
                && !self.stack_relay_transitions.get(&card.card_id).is_some_and(|t| t.to_instance_id == next_entry.instance_id)
            {
                let en = prev.enabled_entry_indices();
                let cur_pos = en.iter().position(|&i| i == prev.active_index).unwrap_or(0);
                let forward = en.iter().position(|&i| i == card.active_index).is_some_and(|np| (cur_pos + 1) % en.len().max(1) == np);
                let mut sp = AnalyticSpring1D::normalized(0.0);
                if let Some(old) = self.stack_relay_transitions.get(&card.card_id) { sp.vel = old.spring.vel * 0.4; }
                sp.retarget_unit_progress(1.0);
                self.stack_relay_transitions.insert(card.card_id, StackRelayTransition { from_entry, to_instance_id: next_entry.instance_id, spring: sp, direction: if forward { 1.0 } else { -1.0 } });
            }
            if let Some(entry) = card.active_entry() && let Some(tree) = &entry.tree {
                let mut bound = false;
                collect_tree_value_springs(entry.instance_id, &tree.root, snap_values, &mut self.value_springs, &mut self.live_values, &mut self.live_trims, &mut keep_springs, &mut live_vals, &mut live_trims, &mut bound);
                if bound { self.live_bound_instances.insert(entry.instance_id); }
            }
        }
        self.card_pos_springs.retain(|id, _| live_ids.contains(id));
        self.stack_relay_transitions.retain(|id, _| live_ids.contains(id));
        self.stack_dots_opacity.retain(|id, _| live_ids.contains(id));
        self.card_live.retain(|id, _| live_ids.contains(id));
        self.value_springs.retain(|k, _| keep_springs.contains(k));
        self.live_values.retain(|k, _| live_vals.contains(k));
        self.live_trims.retain(|k, _| live_trims.contains(k));
        self.cards = next_cards;
        for i in 0..self.cards.len() {
            let card = &self.cards[i];
            let (alpha, rect) = (self.stack_dots_alpha(card), self.card_rect_dip(card));
            let live = self.card_live.entry(card.card_id).or_insert_with(|| CardLiveHandles::new(alpha));
            live.pos_offset.set([rect.x - card.x_dip, rect.y - card.y_dip]);
            live.dots_alpha.set(alpha);
            live.dots_offset.set([(1.0 - alpha) * -3.0, 0.0]);
            if let Some(tr) = self.stack_relay_transitions.get(&card.card_id) { live.sync_relay(tr, rect.h); }
        }
        sync_note_edits_from_cards(self);
    }

    pub(super) fn prune_settled_live_values(&mut self) {
        let vs = &self.value_springs;
        self.live_values.retain(|k, _| vs.get(k).is_some_and(|s| !s.settled));
        self.live_trims.retain(|k, _| vs.get(k).is_some_and(|s| !s.settled));
        self.live_bound_instances.clear();
        for k in self.live_values.keys().chain(self.live_trims.keys()) {
            if let Some(rest) = k.strip_prefix('w') && let Some((id_s, _)) = rest.split_once('-') && let Ok(id) = id_s.parse::<u64>() {
                self.live_bound_instances.insert(id);
            }
        }
    }

    pub fn card_rect_dip(&self, card: &DesktopWidgetCardView) -> CardRectDip {
        let (w, h) = card.size.dimensions_dip();
        if let Some(sess) = &self.drag_session && sess.card_id == card.card_id { return CardRectDip { x: sess.live_x, y: sess.live_y, w, h }; }
        let (x, y) = self.card_pos_springs.get(&card.card_id).map_or((card.x_dip, card.y_dip), |(sx, sy)| (sx.pos, sy.pos));
        CardRectDip { x, y, w, h }
    }

    pub fn should_show_stack_dots(&self, card: &DesktopWidgetCardView) -> bool {
        card.has_multiple_enabled_pages() && (self.hovered_card_id == Some(card.card_id) || self.dots_hovered_card_id == Some(card.card_id)
            || self.dots_visible_until.get(&card.card_id).is_some_and(|&u| self.now_s <= u) || self.stack_relay_transitions.contains_key(&card.card_id))
    }

    pub fn stack_dots_alpha(&self, card: &DesktopWidgetCardView) -> f32 {
        if !card.has_multiple_enabled_pages() { return 0.0; }
        self.stack_dots_opacity.get(&card.card_id).map_or_else(|| if self.should_show_stack_dots(card) { 1.0 } else { 0.0 }, |sp| sp.pos.clamp(0.0, 1.0))
    }

    pub fn dots_visible_for(&self, card: &DesktopWidgetCardView) -> bool { card.has_multiple_enabled_pages() && self.stack_dots_alpha(card) > 0.02 }
    pub fn trigger_flash(&mut self, instance_id: u64, rect_dip: [f32; 4]) { self.flash_rect = Some((instance_id, rect_dip, self.now_s + 2.5)); }

    pub fn clear_pointer_hover(&mut self) -> bool {
        let (prev_card, prev_dots) = (self.hovered_card_id.take(), self.dots_hovered_card_id.take());
        if prev_card.is_none() && prev_dots.is_none() { return false; }
        for id in [prev_card, prev_dots].into_iter().flatten() {
            self.dots_visible_until.remove(&id);
            if let Some(sp) = self.stack_dots_opacity.get_mut(&id) { sp.retarget_unit_progress(0.0); }
        }
        true
    }

    pub fn compute_hit_rects_dip(&self) -> Vec<[f32; 4]> {
        let (mut out, work_right) = (Vec::with_capacity(self.cards.len() * 2), self.work_area[0] + self.work_area[2]);
        for card in &self.cards {
            let r = self.card_rect_dip(card);
            out.push([r.x, r.y, r.w, r.h]);
            if self.dots_visible_for(card) {
                let others: Vec<CardRectDip> = self.cards.iter().filter(|c| c.card_id != card.card_id).map(|c| self.card_rect_dip(c)).collect();
                let dot_cx = compute_stack_dot_center_x(r, &others, work_right);
                let total_h = (card.enabled_entry_indices().len() as f32) * 10.0;
                let (dot_y, dot_left) = (r.y + (r.h - total_h) * 0.5, (dot_cx - 7.0).min(r.x + r.w));
                out.push([dot_left, dot_y - 2.0, (dot_cx + 7.0 - dot_left).max(14.0), total_h + 4.0]);
            }
        }
        out
    }

    pub fn compute_backdrop_regions(&self) -> Vec<([f32; 4], f32, bool)> {
        let is_solid = |t: Option<&Arc<WidgetTree>>| t.is_some_and(|t| !matches!(t.background, WidgetBackground::SystemGlass));
        let mut out: Vec<_> = self.cards.iter()
            .filter(|c| !self.drag_session.as_ref().is_some_and(|d| d.card_id == c.card_id && d.cross_monitor_hidden))
            .map(|c| {
                let (r, mode) = (self.card_rect_dip(c), c.mode_override.unwrap_or_else(|| self.appearance_policy.resolve(self.desktop_focused)));
                ([r.x, r.y, r.w, r.h], c.size.outer_radius_dip(), self.reduce_transparency || (mode == WidgetRenderMode::FullColor && is_solid(c.active_entry().and_then(|e| e.tree.as_ref()))))
            }).collect();
        if let Some(p) = &self.external_drag_preview {
            let ((pw, ph), mode) = (p.size.dimensions_dip(), self.appearance_policy.resolve(self.desktop_focused));
            out.push(([p.live_x, p.live_y, pw, ph], p.size.outer_radius_dip(), self.reduce_transparency || (mode == WidgetRenderMode::FullColor && is_solid(p.tree.as_ref()))));
        }
        out
    }

    pub fn set_surface_occluded(&mut self, occluded: bool) -> bool {
        if self.surface_occluded == occluded { return false; }
        self.surface_occluded = occluded;
        if occluded { for sp in self.value_springs.values_mut() { sp.snap_to(sp.target); } }
        true
    }

    pub fn blur_and_flush_focused_notepad(&mut self, tx: &mut Tx) -> bool { flush_and_blur_focused_notepad(self, tx, false) }
}

pub(super) fn card_memo_signature(state: &DesktopWidgetsState, card: &DesktopWidgetCardView, hovered: bool) -> u64 {
    let mut h = DefaultHasher::new();
    let mode = card.mode_override.unwrap_or_else(|| state.appearance_policy.resolve(state.desktop_focused));
    (card.card_id, card.size, mode, state.dark, state.reduce_transparency, state.aod_mode, state.reduce_motion, state.surface_occluded, state.locale, hovered).hash(&mut h);
    if let Some(e) = card.active_entry() {
        (e.instance_id, &e.widget_id, &e.display_name, e.enabled, std::mem::discriminant(&e.health)).hash(&mut h);
        if let WidgetHealthState::CompileError(v) = &e.health { v.len().hash(&mut h); }
        if let Some(t) = &e.tree {
            (Arc::as_ptr(t) as usize).hash(&mut h);
            if let WidgetBackground::LocalPhoto { path, .. } = &t.background {
                (state.photo_cache.contains_key(path), state.photo_luma.get(path).map(|v| v.to_bits())).hash(&mut h);
            }
        }
        (state.focused_notepad_instance == Some(e.instance_id), state.note_edit_revs.get(&e.instance_id).copied(), state.live_bound_instances.contains(&e.instance_id), state.live_clock_secs_of_day.is_some()).hash(&mut h);
        if let Some(ed) = state.note_edits.get(&e.instance_id) {
            (ed.focused, ed.anchor, ed.focus, ed.text.as_str(), ed.preedit()).hash(&mut h);
        }
    }
    h.finish()
}

const VALUE_SPRING_DEADBAND: f32 = 0.015;
const WIDGET_POLL_WAKE_KEY: WakeKey = WakeKey::new(0x5749_4447_4554);

/// Exact-deadline poll driving native-VSync `Live<T>` clock hands, gauges, card snap, and Smart Stack relay.
pub fn desktop_widgets_poll(s: &mut DesktopWidgetsState, now: f64, tx: &mut Tx) -> bool {
    let prev_now = s.now_s;
    s.now_s = now;
    let dt = if prev_now > 0.0 && now > prev_now { (now - prev_now).clamp(1.0 / 360.0, 0.05) as f32 } else { 0.0 };

    let mut structural_dirty = false;
    let prev_relays = s.stack_relay_transitions.len();
    if !s.dots_visible_until.is_empty() { s.dots_visible_until.retain(|_, u| now <= *u); }

    let (card_changed, val_changed, dots_vis_changed, pos_just_settled) = step_motion_springs(s, dt);
    if dots_vis_changed || pos_just_settled || s.stack_relay_transitions.len() != prev_relays {
        structural_dirty = true;
    }

    let mut live_dirty = card_changed || val_changed;
    if card_changed || s.drag_session.is_some() || !s.stack_relay_transitions.is_empty() {
        for i in 0..s.cards.len() {
            let (card_id, card_x, card_y, card_h) = { let c = &s.cards[i]; (c.card_id, c.x_dip, c.y_dip, c.size.dimensions_dip().1) };
            let (rect, alpha) = (s.card_rect_dip(&s.cards[i]), s.stack_dots_alpha(&s.cards[i]));
            let live = s.card_live.entry(card_id).or_insert_with(|| CardLiveHandles::new(alpha));
            live_dirty |= live.pos_offset.set([rect.x - card_x, rect.y - card_y]) | live.dots_alpha.set(alpha) | live.dots_offset.set([(1.0 - alpha) * -3.0, 0.0]);
            if let Some(tr) = s.stack_relay_transitions.get(&card_id) { live_dirty |= live.sync_relay(tr, card_h); }
        }
    }
    if val_changed {
        for (key, sp) in &s.value_springs {
            if let Some(lv) = s.live_values.get(key) {
                let v = if sp.pos <= 0.005 { 0.0 } else { sp.pos.clamp(0.04, 1.0) };
                live_dirty |= lv.set(v);
            }
            if let Some(lt) = s.live_trims.get(key) { live_dirty |= lt.set([0.0, sp.pos]); }
        }
    }

    let mut next_wake: Option<f64> = s.dots_visible_until.values().copied().fold(None, |a, t| Some(a.map_or(t, |c: f64| c.min(t))));
    if let Some((_, _, deadline)) = s.flash_rect {
        if now > deadline { s.flash_rect = None; structural_dirty = true; }
        else {
            let (ph, ch) = ((prev_now * 2.0).floor() as i64, (now * 2.0).floor() as i64);
            if ph != ch { structural_dirty = true; }
            let fw = (((ch + 1) as f64) * 0.5).min(deadline);
            next_wake = Some(next_wake.map_or(fw, |c| c.min(fw)));
        }
    }

    let mut use_sweep_active = false;
    if !s.surface_occluded {
        let any_sweep_opt = if !s.clock_live_enabled || s.aod_mode {
            None
        } else {
            let mut stamp = (s.cards.len() as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
            for c in &s.cards {
                stamp = stamp.rotate_left(7) ^ c.card_id;
                if let Some(e) = c.active_entry() {
                    stamp = stamp.rotate_left(5) ^ e.instance_id;
                    if let Some(t) = &e.tree { stamp = stamp.rotate_left(11) ^ (Arc::as_ptr(t) as usize as u64); }
                }
            }
            if s.clock_sweep_cache.0 == stamp { s.clock_sweep_cache.1 } else {
                let computed = active_live_clock_sweep(s);
                s.clock_sweep_cache = (stamp, computed);
                computed
            }
        };
        if let Some(any_sweep) = any_sweep_opt {
            let elapsed = s.clock_anchor.0.elapsed().as_secs_f64();
            let unix_f = if elapsed > 60.0 {
                let sys = unix_secs_now(); s.clock_anchor = (Instant::now(), sys); s.clock_drift_checked_at = 0.0; sys
            } else if elapsed - s.clock_drift_checked_at >= 10.0 {
                let sys = unix_secs_now();
                if (sys - (s.clock_anchor.1 + elapsed)).abs() > 2.0 {
                    s.clock_anchor = (Instant::now(), sys); s.clock_drift_checked_at = 0.0; sys
                } else { s.clock_drift_checked_at = elapsed; s.clock_anchor.1 + elapsed }
            } else { s.clock_anchor.1 + elapsed };
            let sod = (unix_f + f64::from(s.local_utc_offset_secs)).rem_euclid(86_400.0);
            use_sweep_active = any_sweep && !s.reduce_motion && (s.desktop_focused || s.hovered_card_id.is_some());
            if s.live_clock_secs_of_day.is_none() { structural_dirty = true; }
            s.live_clock_secs_of_day = Some(if use_sweep_active { sod } else { sod.floor() });
            live_dirty |= s.live_clock_hands.update_from_sod(sod, use_sweep_active);
            if !use_sweep_active {
                let tw = now + (1.0 - sod.fract()).clamp(0.02, 1.0);
                next_wake = Some(next_wake.map_or(tw, |c| c.min(tw)));
            }
        } else if s.live_clock_secs_of_day.take().is_some() {
            structural_dirty = true;
        }
    }

    let vsync_needed = !s.surface_occluded && (use_sweep_active || interactive_springs_active(s) || value_springs_active(s));
    if vsync_needed {
        if s.keyed_wake_armed { tx.cancel_wake(WIDGET_POLL_WAKE_KEY); s.keyed_wake_armed = false; }
        tx.instant();
        tx.wake_after(Duration::ZERO);
    } else if let Some(t) = next_wake {
        tx.wake_at_key(WIDGET_POLL_WAKE_KEY, t);
        s.keyed_wake_armed = true;
    } else if s.keyed_wake_armed {
        tx.cancel_wake(WIDGET_POLL_WAKE_KEY);
        s.keyed_wake_armed = false;
    }

    if structural_dirty { true } else if live_dirty { tx.live_only(); false } else { false }
}

#[allow(clippy::too_many_arguments)]
fn collect_tree_value_springs(
    inst_id: u64, node: &KeyedWidgetNode, instant_snap: bool, springs: &mut BTreeMap<String, AnalyticSpring1D>,
    live_vals: &mut HashMap<String, Live<f32>>, live_trims: &mut HashMap<String, Live<[f32; 2]>>,
    keep_springs: &mut HashSet<String>, keep_vals: &mut HashSet<String>, keep_trims: &mut HashSet<String>, has_live: &mut bool,
) {
    let key = format!("w{inst_id}-{}", node.key);
    match &node.node {
        WidgetNode::ProgressRing { value_01, .. } | WidgetNode::LinearGauge { value_01, .. } => {
            let v = if value_01.is_finite() { value_01.clamp(0.0, 1.0) } else { 0.0 };
            if let Some(sp) = springs.get_mut(&key) {
                if instant_snap || (sp.pos - v).abs() < VALUE_SPRING_DEADBAND { sp.snap_to(v); } else { sp.retarget_unit_progress(v); }
            } else {
                springs.insert(key.clone(), AnalyticSpring1D::with_tolerance(v, 0.005, 0.04));
            }
            keep_springs.insert(key.clone());
            let (pos, active) = springs.get(&key).map_or((v, false), |s| (s.pos, !s.settled));
            if active {
                *has_live = true;
                if matches!(node.node, WidgetNode::ProgressRing { .. }) {
                    keep_trims.insert(key.clone()); live_trims.entry(key).or_insert_with(|| Live::new([0.0, pos])).set([0.0, pos]);
                } else {
                    let lv_pos = if pos <= 0.005 { 0.0 } else { pos.clamp(0.04, 1.0) };
                    keep_vals.insert(key.clone()); live_vals.entry(key).or_insert_with(|| Live::new(lv_pos)).set(lv_pos);
                }
            }
        }
        WidgetNode::Column { children, .. } | WidgetNode::Row { children, .. } | WidgetNode::ZStack { children } => {
            for c in children { collect_tree_value_springs(inst_id, c, instant_snap, springs, live_vals, live_trims, keep_springs, keep_vals, keep_trims, has_live); }
        }
        WidgetNode::CardSection { child, .. } => collect_tree_value_springs(inst_id, child, instant_snap, springs, live_vals, live_trims, keep_springs, keep_vals, keep_trims, has_live),
        _ => {}
    }
}

fn step_motion_springs(s: &mut DesktopWidgetsState, dt: f32) -> (bool, bool, bool, bool) {
    let (mut card_changed, mut val_changed, mut dots_vis_changed) = (false, false, false);
    let (drag_id, snap_i, now) = (s.drag_session.as_ref().map(|d| d.card_id), s.reduce_motion || s.surface_occluded, s.now_s);
    let snap_v = snap_i || !s.desktop_focused;
    let pos_was_active = s.card_pos_springs.values().any(|(sx, sy)| !sx.settled || !sy.settled);
    for (&id, (sx, sy)) in &mut s.card_pos_springs {
        if drag_id == Some(id) {
            if let Some(d) = &s.drag_session { sx.snap_to(d.live_x); sy.snap_to(d.live_y); }
        } else if !sx.settled || !sy.settled {
            if snap_i { sx.snap_to(sx.target); sy.snap_to(sy.target); card_changed = true; }
            else if dt > 0.0 { card_changed |= sx.step(SPRING_WIDGET_GRID_SNAP, dt) | sy.step(SPRING_WIDGET_GRID_SNAP, dt); }
        }
    }
    let pos_just_settled = pos_was_active && s.drag_session.is_none() && s.card_pos_springs.values().all(|(sx, sy)| sx.settled && sy.settled);

    for tr in s.stack_relay_transitions.values_mut() {
        if !tr.spring.settled {
            if snap_i { tr.spring.snap_to(tr.spring.target); card_changed = true; }
            else if dt > 0.0 { card_changed |= tr.spring.step_unit_progress(SPRING_WIDGET_STACK_RELAY, dt); }
        }
    }
    s.stack_relay_transitions.retain(|_, tr| !tr.spring.settled);

    let (hovered_id, dots_hovered_id) = (s.hovered_card_id, s.dots_hovered_card_id);
    for card in &s.cards {
        if !card.has_multiple_enabled_pages() { continue; }
        let cid = card.card_id;
        let show = hovered_id == Some(cid) || dots_hovered_id == Some(cid)
            || s.dots_visible_until.get(&cid).is_some_and(|&u| now <= u)
            || s.stack_relay_transitions.contains_key(&cid);
        let tgt = if show { 1.0 } else { 0.0 };
        let sp = s.stack_dots_opacity.entry(cid).or_insert_with(|| AnalyticSpring1D::normalized(0.0));
        if sp.settled && (sp.target - tgt).abs() == 0.0 { continue; }
        let was_vis = sp.pos > 0.02;
        if snap_i { if (sp.pos - tgt).abs() > 0.0 || !sp.settled { sp.snap_to(tgt); card_changed = true; } }
        else if dt > 0.0 { sp.retarget_unit_progress(tgt); card_changed |= sp.step_unit_progress(SPRING_WIDGET_DOTS_REVEAL, dt); }
        if was_vis != (sp.pos > 0.02) { dots_vis_changed = true; }
    }
    for sp in s.value_springs.values_mut() {
        if sp.settled { continue; }
        if snap_v { sp.snap_to(sp.target); val_changed = true; }
        else if dt > 0.0 { val_changed |= sp.step_unit_progress(SPRING_WIDGET_VALUE_SMOOTH, dt); }
    }
    (card_changed, val_changed, dots_vis_changed, pos_just_settled)
}

fn interactive_springs_active(s: &DesktopWidgetsState) -> bool {
    s.card_pos_springs.values().any(|(sx, sy)| !sx.settled || !sy.settled)
        || s.stack_relay_transitions.values().any(|tr| !tr.spring.settled)
        || s.stack_dots_opacity.values().any(|sp| !sp.settled)
}
fn value_springs_active(s: &DesktopWidgetsState) -> bool { s.value_springs.values().any(|sp| !sp.settled) }

/// Root declarative Rune view function for the transparent `desktop_widgets` surface.
pub fn desktop_widgets_view(state: &DesktopWidgetsState, _cx: &mut Cx<DesktopWidgetsState>) -> El {
    let mut root = el().key("desktop-widgets-root").w(state.work_area[2].max(1.0)).h(state.work_area[3].max(1.0))
        .on_window_focus(|st: &mut DesktopWidgetsState, focused, tx| { if !focused { flush_and_blur_focused_notepad(st, tx, true); } });
    for card in &state.cards { root = root.child(render_desktop_widget_card(state, card)); }
    if let Some(preview) = &state.external_drag_preview { root = root.child(render_external_drag_preview(state, preview)); }
    root
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};
    use shell_widget_ir::{KeyedWidgetNode, WidgetBackground, WidgetHealthState, WidgetNode, WidgetSize, WidgetTree};

    fn make_clock_card(sweep_seconds: bool, x_dip: f32) -> DesktopWidgetCardView {
        let tree = Arc::new(WidgetTree {
            manifest_id: "clock_calendar".into(), size: WidgetSize::Small, background: WidgetBackground::SystemGlass,
            next_refresh_secs: 60, smart_relevance_score: 0.85, skeleton_loading: false,
            root: KeyedWidgetNode::new("clk", WidgetNode::AnalogClock { hour: 10, minute: 30, second: 15, diameter_dip: 120.0, show_seconds: true, dial_style: "auto".into(), sweep_seconds, live: true }),
        });
        DesktopWidgetCardView {
            card_id: 1, x_dip, y_dip: 48.0, size: WidgetSize::Small, mode_override: None, smart_rotate_enabled: false, active_index: 0,
            entries: vec![DesktopWidgetItemView { instance_id: 1, widget_id: "clock_calendar".into(), display_name: "时钟".into(), enabled: true, tree: Some(tree), health: WidgetHealthState::Ok { render_us: 100 }, ui_issues: Vec::new() }],
        }
    }

    #[test]
    fn poll_paces_sweep_clock_unfocused_tick_and_occluded_idle() {
        let mut st = DesktopWidgetsState::new([0.0, 0.0, 1280.0, 800.0], true, false);
        st.clock_live_enabled = true; st.desktop_focused = true;
        let mut rt = Runtime::new(st, desktop_widgets_view, (1280.0, 800.0), Env::new(true, 1.0));
        rt.poll = Some(desktop_widgets_poll);
        rt.frame(0.0);
        assert_eq!(rt.wake_deadline(), None);
        rt.update(|s, _| s.sync_cards_preserving_motion(vec![make_clock_card(true, 40.0)]));
        rt.frame(1.0 / 60.0);
        let sweep_due = rt.wake_deadline().expect("focused sweep schedules native VSync");
        assert!(sweep_due - rt.clock <= 0.025);
        assert!(rt.state.live_clock_secs_of_day.is_some());
        rt.update(|s, _| s.desktop_focused = false);
        rt.frame(0.1);
        let bg_due = rt.wake_deadline().expect("unfocused sweep drops to 1Hz");
        assert!(bg_due >= rt.clock && bg_due <= rt.clock + 1.05);
        let q_before = rt.state.live_clock_hands.last_sweep_q;
        let sod_before = f64::from_bits(rt.state.live_clock_hands.sod_bits.load(Ordering::Relaxed));
        rt.state.clock_anchor.1 += 1.2;
        rt.frame(1.2);
        let q_after = rt.state.live_clock_hands.last_sweep_q;
        let sod_after = f64::from_bits(rt.state.live_clock_hands.sod_bits.load(Ordering::Relaxed));
        assert!(q_after > q_before && sod_after > sod_before, "unfocused sweep clock must advance hands at 1Hz instead of freezing");
        rt.update(|s, _| { s.set_surface_occluded(true); });
        rt.frame(0.2);
        assert_eq!(rt.wake_deadline(), None);
        rt.update(|s, _| { s.set_surface_occluded(false); s.aod_mode = true; });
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
        for _ in 0..90 { rt.frame(1.0 / 60.0); }
        assert!((rt.state.card_pos_springs.get(&1).unwrap().0.pos - 220.0).abs() < 1.0);
    }

    #[test]
    fn skeleton_screen_covers_loading_and_mismatch_without_hover_gear() {
        let make_card = |tree: Option<Arc<WidgetTree>>, size: WidgetSize| DesktopWidgetCardView {
            card_id: 7, x_dip: 24.0, y_dip: 44.0, size, mode_override: None, smart_rotate_enabled: false, active_index: 0,
            entries: vec![DesktopWidgetItemView { instance_id: 70, widget_id: "weather_air".into(), display_name: "天气".into(), enabled: true, tree, health: WidgetHealthState::Ok { render_us: 10 }, ui_issues: Vec::new() }],
        };
        let mut st = DesktopWidgetsState::new([0.0, 0.0, 1280.0, 800.0], true, false);
        st.hovered_card_id = Some(7);
        st.sync_cards_preserving_motion(vec![make_card(None, WidgetSize::Medium)]);
        let mut rt = Runtime::new(st, desktop_widgets_view, (1280.0, 800.0), Env::new(true, 1.0));
        rt.poll = Some(desktop_widgets_poll);
        rt.frame(0.016);
        assert!(rt.find("w70-skeleton-root").is_some() && rt.find("w7-chrome-settings").is_none());
        let mismatched = make_clock_card(false, 24.0).entries[0].tree.clone();
        rt.update(|s, _| s.sync_cards_preserving_motion(vec![make_card(mismatched, WidgetSize::Medium)]));
        rt.frame(0.016);
        assert!(rt.find("w70-skeleton-root").is_some());
        let base: WidgetTree = (**make_clock_card(false, 24.0).entries[0].tree.as_ref().unwrap()).clone();
        let mut explicit_skel = base.clone(); explicit_skel.size = WidgetSize::Medium; explicit_skel.skeleton_loading = true;
        rt.update(|s, _| s.sync_cards_preserving_motion(vec![make_card(Some(Arc::new(explicit_skel)), WidgetSize::Medium)]));
        rt.frame(0.016);
        assert!(rt.find("w70-skeleton-root").is_some());
        let mut hydrated = base; hydrated.size = WidgetSize::Medium; hydrated.skeleton_loading = false;
        rt.update(|s, _| s.sync_cards_preserving_motion(vec![make_card(Some(Arc::new(hydrated)), WidgetSize::Medium)]));
        for _ in 0..4 { rt.frame(0.05); }
        assert!(rt.find("w70-skeleton-root").is_none(), "skeleton must disappear");
        assert!(rt.find("w70-clk").is_some(), "clock widget must render");
        assert_eq!(rt.wake_deadline(), None, "hydrated idle clock should have no pending wake");
    }

    #[test]
    fn clear_pointer_hover_resets_dots_and_bridges_dot_gap() {
        let mut stack = make_clock_card(false, 24.0);
        let mut second = stack.entries[0].clone(); second.instance_id = 2; stack.entries.push(second);
        let mut st = DesktopWidgetsState::new([0.0, 0.0, 1280.0, 800.0], true, false);
        st.sync_cards_preserving_motion(vec![stack]);
        st.hovered_card_id = Some(1); st.dots_visible_until.insert(1, 5.0); st.stack_dots_opacity.get_mut(&1).unwrap().snap_to(1.0);
        let rects = st.compute_hit_rects_dip();
        assert_eq!(rects.len(), 2);
        assert!(rects[1][0] <= rects[0][0] + rects[0][2]);
        assert!(st.clear_pointer_hover() && !st.clear_pointer_hover());
        assert_eq!(st.hovered_card_id, None);
        assert!(!st.dots_visible_until.contains_key(&1) && st.stack_dots_opacity.get(&1).unwrap().target == 0.0);
    }
}

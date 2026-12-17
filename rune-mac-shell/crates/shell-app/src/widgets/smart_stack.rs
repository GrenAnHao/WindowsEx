//! Precompiled built-in bytecode cache, headless preview evaluator, and Smart Stack auto-rotation.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use shell_ui::UiLocale;
use shell_ui::widget_renderer::WidgetGalleryTemplate;
use shell_widget_ir::{WidgetCategory, WidgetHealthState, WidgetManifest, WidgetSize, WidgetTree};
use shell_widgets::{
    BuiltinWidgetSpec, CompiledWidget, HostLogBuffer, HostTelemetrySnapshot, SandboxEvalRequest,
    SandboxEvalResult, SwrNetService, WidgetKvStore, builtin_widgets, compile_widget_source,
    eval_widget_sandboxed, find_builtin_source,
};

use super::controller::DesktopWidgetsController;

pub const SMART_ROTATE_MIN_SCORE_GAIN: f32 = 0.08;
const MANUAL_STACK_HOLD_DURATION: Duration = Duration::from_secs(45);
const AUTO_ROTATE_COOLDOWN_DURATION: Duration = Duration::from_secs(15);

struct CachedBuiltinPreview { spec: BuiltinWidgetSpec, compiled: Option<(Arc<WidgetManifest>, Mutex<CompiledWidget>)> }

fn builtin_preview_cache() -> &'static [CachedBuiltinPreview] {
    static CACHE: OnceLock<Vec<CachedBuiltinPreview>> = OnceLock::new();
    CACHE.get_or_init(|| {
        builtin_widgets().iter().copied().map(|spec| CachedBuiltinPreview {
            spec,
            compiled: compile_widget_source(spec.filename, spec.id, spec.source, false, None).ok().map(|c| (Arc::clone(&c.manifest), Mutex::new(c))),
        }).collect()
    })
}

pub(super) fn collect_cached_builtin_templates(locale: UiLocale) -> Vec<WidgetGalleryTemplate> {
    let loc_tag = locale.code();
    builtin_preview_cache().iter().map(|entry| {
        let spec = entry.spec;
        if let Some((manifest, _)) = &entry.compiled {
            let supported = if manifest.supported_sizes.is_empty() { vec![spec.default_size] } else { manifest.supported_sizes.clone() };
            let default_size = supported.first().copied().unwrap_or(spec.default_size);
            let (display_name, description) = shell_widgets::localize_builtin_widget_meta(spec.id, loc_tag)
                .map_or_else(|| (manifest.name.clone(), manifest.description.clone()), |(n, d)| (n.into(), d.into()));
            WidgetGalleryTemplate { widget_id: spec.id.into(), display_name, description, category: manifest.category, supported_sizes: supported, default_size, builtin: true }
        } else {
            WidgetGalleryTemplate { widget_id: spec.id.into(), display_name: spec.id.into(), description: String::new(), category: WidgetCategory::Utilities, supported_sizes: vec![spec.default_size], default_size: spec.default_size, builtin: true }
        }
    }).collect()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn eval_builtin_headless_tree(
    widget_id: &str, instance_id: u64, size: WidgetSize, dev_mode: bool, telemetry: Arc<HostTelemetrySnapshot>,
    settings: Arc<BTreeMap<String, String>>, kv_store: Arc<WidgetKvStore>, net_service: Arc<SwrNetService>, logs: HostLogBuffer,
) -> Option<SandboxEvalResult> {
    let key = widget_id.trim().trim_end_matches(".rn");
    let run = |compiled: &CompiledWidget| eval_widget_sandboxed(SandboxEvalRequest {
        compiled, instance_id, generation: 1, size, dev_mode, stress_once: None,
        telemetry: Arc::clone(&telemetry), settings: Arc::clone(&settings), kv_store: Arc::clone(&kv_store),
        net_service: Arc::clone(&net_service), logs: logs.clone(), action_slot: None,
    });
    if !dev_mode && let Some((_, mtx)) = builtin_preview_cache().iter().find(|e| e.spec.id == key).and_then(|e| e.compiled.as_ref()) && let Ok(compiled) = mtx.lock() {
        return Some(run(&compiled));
    }
    let compiled = compile_widget_source(&format!("{key}.rn"), key, find_builtin_source(key)?, dev_mode, Some(&logs)).ok()?;
    Some(run(&compiled))
}

pub(super) fn evaluate_cached_preview_tree(widget_id: &str, size: WidgetSize, locale: UiLocale) -> Option<Arc<WidgetTree>> {
    eval_builtin_headless_tree(
        widget_id, 99_999, size, false, Arc::new(super::window_wire::sample_scene_telemetry_for_locale(locale)),
        Arc::new(BTreeMap::new()), Arc::new(WidgetKvStore::in_memory()), Arc::new(SwrNetService::new_headless()), HostLogBuffer::new(false),
    ).and_then(|res| res.tree.map(Arc::new))
}

pub(super) fn widget_health_visually_changed(old: &WidgetHealthState, new: &WidgetHealthState, dev_mode: bool) -> bool {
    if dev_mode { old != new } else { !matches!((old, new), (WidgetHealthState::Ok { .. }, WidgetHealthState::Ok { .. })) && old != new }
}

impl DesktopWidgetsController {
    /// Applies a `WidgetInstanceUpdate` diff onto cards/accessories and evaluates Smart Stack auto-rotation.
    pub(super) fn diff_worker_update_into_views(
        &mut self, instance_id: u64, disp_name: Option<&String>, tree: Option<&Arc<WidgetTree>>, health: &WidgetHealthState,
    ) -> (Vec<u64>, bool) {
        let (dev_mode, mut candidate_cards, mut visual_dirty_cards) = (self.dev_mode, Vec::new(), Vec::new());
        for card in &mut self.cards {
            let active_idx = card.effective_active_index();
            for (idx, entry) in card.entries.iter_mut().enumerate() {
                if entry.instance_id != instance_id { continue; }
                let mut changed = widget_health_visually_changed(&entry.health, health, dev_mode);
                if let Some(name) = disp_name && &entry.display_name != name { entry.display_name = name.clone(); changed = true; }
                if entry.tree.as_ref() != tree { entry.tree = tree.cloned(); changed = true; }
                entry.health = health.clone();
                if changed {
                    if !candidate_cards.contains(&card.card_id) { candidate_cards.push(card.card_id); }
                    if active_idx == Some(idx) && !visual_dirty_cards.contains(&card.card_id) { visual_dirty_cards.push(card.card_id); }
                }
            }
        }
        let mut touched_accessory = false;
        for acc in &mut self.accessory_items {
            if acc.instance_id != instance_id { continue; }
            if let Some(name) = disp_name && &acc.display_name != name { acc.display_name = name.clone(); touched_accessory = true; }
            if acc.tree.as_ref() != tree { acc.tree = tree.cloned(); touched_accessory = true; }
            if widget_health_visually_changed(&acc.health, health, dev_mode) { touched_accessory = true; }
            acc.health = health.clone();
        }
        for rotated_id in self.evaluate_smart_stack_auto_rotations(&candidate_cards) {
            if !visual_dirty_cards.contains(&rotated_id) { visual_dirty_cards.push(rotated_id); }
        }
        (visual_dirty_cards, touched_accessory)
    }

    pub(crate) fn record_manual_stack_selection(&mut self, card_id: u64) {
        self.stack_manual_hold_until.insert(card_id, Instant::now() + MANUAL_STACK_HOLD_DURATION);
    }

    /// Rotates any `smart_rotate_enabled` stack in `candidate_cards` leading by `>= SMART_ROTATE_MIN_SCORE_GAIN`.
    pub fn evaluate_smart_stack_auto_rotations(&mut self, candidate_cards: &[u64]) -> Vec<u64> {
        if candidate_cards.is_empty() { return Vec::new(); }
        let (now, mut rotated) = (Instant::now(), Vec::new());
        for &card_id in candidate_cards {
            if self.stack_manual_hold_until.get(&card_id).is_some_and(|&u| now < u)
                || self.stack_last_auto_rotate_at.get(&card_id).is_some_and(|&l| now.duration_since(l) < AUTO_ROTATE_COOLDOWN_DURATION)
            { continue; }
            let Some(cv) = self.cards.iter().find(|c| c.card_id == card_id) else { continue; };
            if !cv.smart_rotate_enabled || !cv.has_multiple_enabled_pages() { continue; }
            let Some(cur_idx) = cv.effective_active_index() else { continue; };
            let cur_score = cv.entries.get(cur_idx).and_then(|e| e.tree.as_ref()).map_or(0.0, |t| t.smart_relevance_score);
            let best = cv.enabled_entry_indices().into_iter().filter_map(|idx| {
                cv.entries.get(idx).and_then(|e| e.tree.as_ref()).filter(|t| !t.skeleton_loading).map(|t| (idx, t.smart_relevance_score))
            }).max_by(|a, b| a.1.total_cmp(&b.1));
            if let Some((best_idx, best_score)) = best && best_idx != cur_idx && best_score >= cur_score + SMART_ROTATE_MIN_SCORE_GAIN {
                if let Some(pc) = self.layout.cards.iter_mut().find(|c| c.card_id == card_id) { pc.active_index = best_idx; }
                if let Some(cv_mut) = self.cards.iter_mut().find(|c| c.card_id == card_id) { cv_mut.active_index = best_idx; }
                self.stack_last_auto_rotate_at.insert(card_id, now);
                rotated.push(card_id);
            }
        }
        if !rotated.is_empty() { self.persist_layout(); }
        rotated
    }
}

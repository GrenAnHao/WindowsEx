//! Precompiled built-in widget template bytecode cache and Smart Stack relevance-driven
//! auto-rotation engine (`smart_rotate_enabled` + `smart_relevance_score`).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use shell_ui::UiLocale;
use shell_ui::widget_renderer::WidgetGalleryTemplate;
use shell_widget_ir::{WidgetManifest, WidgetSize, WidgetTree};
use shell_widgets::{
    BuiltinWidgetSpec, CompiledWidget, SandboxEvalRequest, builtin_widgets, compile_widget_source,
    eval_widget_sandboxed, find_builtin_source,
};

use super::controller::DesktopWidgetsController;

/// Minimum relevance score gain required before a Smart Stack auto-rotates to another page.
pub const SMART_ROTATE_MIN_SCORE_GAIN: f32 = 0.08;
/// Hold duration after manual user wheel/dot selection during which auto-rotation yields.
const MANUAL_STACK_HOLD_DURATION: Duration = Duration::from_secs(45);
/// Minimum cooldown between automatic rotations on the same Smart Stack card.
const AUTO_ROTATE_COOLDOWN_DURATION: Duration = Duration::from_secs(15);

struct CachedBuiltinPreview {
    spec: BuiltinWidgetSpec,
    compiled: Option<(Arc<WidgetManifest>, Mutex<CompiledWidget>)>,
}

fn builtin_preview_cache() -> &'static [CachedBuiltinPreview] {
    static CACHE: OnceLock<Vec<CachedBuiltinPreview>> = OnceLock::new();
    CACHE.get_or_init(|| {
        builtin_widgets()
            .iter()
            .copied()
            .map(|spec| {
                let compiled =
                    compile_widget_source(spec.filename, spec.id, spec.source, false, None)
                        .ok()
                        .map(|c| {
                            let manifest = Arc::clone(&c.manifest);
                            (manifest, Mutex::new(c))
                        });
                CachedBuiltinPreview { spec, compiled }
            })
            .collect()
    })
}

pub(super) fn collect_cached_builtin_templates(locale: UiLocale) -> Vec<WidgetGalleryTemplate> {
    let loc_tag = locale.code();
    builtin_preview_cache()
        .iter()
        .map(|entry| {
            let spec = entry.spec;
            if let Some((manifest, _)) = &entry.compiled {
                let supported = if manifest.supported_sizes.is_empty() {
                    vec![spec.default_size]
                } else {
                    manifest.supported_sizes.clone()
                };
                let default_sz = supported.first().copied().unwrap_or(spec.default_size);
                let (display_name, description) =
                    match shell_widgets::localize_builtin_widget_meta(spec.id, loc_tag) {
                        Some((n, d)) => (n.to_string(), d.to_string()),
                        None => (manifest.name.clone(), manifest.description.clone()),
                    };
                WidgetGalleryTemplate {
                    widget_id: spec.id.to_string(),
                    display_name,
                    description,
                    category: manifest.category,
                    supported_sizes: supported,
                    default_size: default_sz,
                    builtin: true,
                }
            } else {
                WidgetGalleryTemplate {
                    widget_id: spec.id.to_string(),
                    display_name: spec.id.to_string(),
                    description: String::new(),
                    category: shell_widget_ir::WidgetCategory::Utilities,
                    supported_sizes: vec![spec.default_size],
                    default_size: spec.default_size,
                    builtin: true,
                }
            }
        })
        .collect()
}

pub(super) fn evaluate_cached_preview_tree(
    widget_id: &str,
    size: WidgetSize,
    locale: UiLocale,
) -> Option<WidgetTree> {
    let key = widget_id.trim().trim_end_matches(".rn");
    let log_buf = shell_widgets::HostLogBuffer::new(false);
    let kv = Arc::new(shell_widgets::WidgetKvStore::in_memory());
    let net = Arc::new(shell_widgets::SwrNetService::new_headless());
    let tel = Arc::new(super::window_wire::sample_scene_telemetry_for_locale(locale));
    if let Some((_, compiled_mtx)) = builtin_preview_cache()
        .iter()
        .find(|e| e.spec.id == key)
        .and_then(|e| e.compiled.as_ref())
        && let Ok(compiled) = compiled_mtx.lock()
    {
        return eval_widget_sandboxed(SandboxEvalRequest {
            compiled: &compiled,
            instance_id: 99_999,
            generation: 1,
            size,
            dev_mode: false,
            stress_once: None,
            telemetry: tel,
            settings: Arc::new(BTreeMap::new()),
            kv_store: kv,
            net_service: net,
            logs: log_buf,
            action_slot: None,
        })
        .tree;
    }
    let src = find_builtin_source(widget_id)?;
    let compiled = compile_widget_source(widget_id, widget_id, src, false, Some(&log_buf)).ok()?;
    eval_widget_sandboxed(SandboxEvalRequest {
        compiled: &compiled,
        instance_id: 99_999,
        generation: 1,
        size,
        dev_mode: false,
        stress_once: None,
        telemetry: tel,
        settings: Arc::new(BTreeMap::new()),
        kv_store: kv,
        net_service: net,
        logs: log_buf,
        action_slot: None,
    })
    .tree
}

pub(super) fn widget_health_visually_changed(
    old: &shell_widget_ir::WidgetHealthState,
    new: &shell_widget_ir::WidgetHealthState,
    dev_mode: bool,
) -> bool {
    use shell_widget_ir::WidgetHealthState;
    if dev_mode {
        return old != new;
    }
    match (old, new) {
        (WidgetHealthState::Ok { .. }, WidgetHealthState::Ok { .. }) => false,
        _ => old != new,
    }
}

impl DesktopWidgetsController {
    /// Applies a single `WidgetInstanceUpdate` diff onto `self.cards` and `self.accessory_items`,
    /// returning `(visual_dirty_cards, touched_accessory)` while also evaluating Smart Stack
    /// auto-rotation on any card whose background or foreground entry changed.
    pub(super) fn diff_worker_update_into_views(
        &mut self,
        instance_id: u64,
        disp_name: Option<&String>,
        tree: &Option<WidgetTree>,
        health: &shell_widget_ir::WidgetHealthState,
    ) -> (Vec<u64>, bool) {
        let dev_mode = self.dev_mode;
        let mut candidate_cards: Vec<u64> = Vec::new();
        let mut visual_dirty_cards: Vec<u64> = Vec::new();

        for card in &mut self.cards {
            let active_idx = card.effective_active_index();
            for (idx, entry) in card.entries.iter_mut().enumerate() {
                if entry.instance_id != instance_id {
                    continue;
                }
                let mut changed = false;
                if let Some(name) = disp_name
                    && &entry.display_name != name
                {
                    entry.display_name = name.clone();
                    changed = true;
                }
                if &entry.tree != tree {
                    entry.tree = tree.clone();
                    changed = true;
                }
                if widget_health_visually_changed(&entry.health, health, dev_mode) {
                    changed = true;
                }
                entry.health = health.clone();

                if changed {
                    if !candidate_cards.contains(&card.card_id) {
                        candidate_cards.push(card.card_id);
                    }
                    if active_idx == Some(idx) && !visual_dirty_cards.contains(&card.card_id) {
                        visual_dirty_cards.push(card.card_id);
                    }
                }
            }
        }

        let mut touched_accessory = false;
        for acc in &mut self.accessory_items {
            if acc.instance_id != instance_id {
                continue;
            }
            if let Some(name) = disp_name
                && &acc.display_name != name
            {
                acc.display_name = name.clone();
                touched_accessory = true;
            }
            if &acc.tree != tree {
                acc.tree = tree.clone();
                touched_accessory = true;
            }
            if widget_health_visually_changed(&acc.health, health, dev_mode) {
                touched_accessory = true;
            }
            acc.health = health.clone();
        }

        for rotated_card_id in self.evaluate_smart_stack_auto_rotations(&candidate_cards) {
            if !visual_dirty_cards.contains(&rotated_card_id) {
                visual_dirty_cards.push(rotated_card_id);
            }
        }

        (visual_dirty_cards, touched_accessory)
    }

    /// Records a manual Smart Stack page switch so automatic relevance rotation yields for 45s.
    pub(crate) fn record_manual_stack_selection(&mut self, card_id: u64) {
        self.stack_manual_hold_until
            .insert(card_id, Instant::now() + MANUAL_STACK_HOLD_DURATION);
    }

    /// Evaluates Smart Stacks touched by `candidate_cards` and rotates any `smart_rotate_enabled`
    /// stack whose highest-scoring enabled widget beats the active page by `>= SMART_ROTATE_MIN_SCORE_GAIN`.
    pub fn evaluate_smart_stack_auto_rotations(&mut self, candidate_cards: &[u64]) -> Vec<u64> {
        if candidate_cards.is_empty() {
            return Vec::new();
        }
        let now = Instant::now();
        let mut rotated = Vec::new();

        for &card_id in candidate_cards {
            if self
                .stack_manual_hold_until
                .get(&card_id)
                .is_some_and(|&until| now < until)
            {
                continue;
            }
            if self
                .stack_last_auto_rotate_at
                .get(&card_id)
                .is_some_and(|&last| now.duration_since(last) < AUTO_ROTATE_COOLDOWN_DURATION)
            {
                continue;
            }
            let Some(card_view) = self.cards.iter().find(|c| c.card_id == card_id) else {
                continue;
            };
            if !card_view.smart_rotate_enabled || !card_view.has_multiple_enabled_pages() {
                continue;
            }
            let enabled = card_view.enabled_entry_indices();
            let Some(cur_idx) = card_view.effective_active_index() else {
                continue;
            };
            let cur_score = card_view
                .entries
                .get(cur_idx)
                .and_then(|e| e.tree.as_ref())
                .map_or(0.0, |t| t.smart_relevance_score);

            let mut best_idx = cur_idx;
            let mut best_score = cur_score;
            for &idx in &enabled {
                if let Some(tree) = card_view.entries.get(idx).and_then(|e| e.tree.as_ref())
                    && !tree.skeleton_loading
                    && tree.smart_relevance_score > best_score
                {
                    best_score = tree.smart_relevance_score;
                    best_idx = idx;
                }
            }

            if best_idx != cur_idx && best_score >= cur_score + SMART_ROTATE_MIN_SCORE_GAIN {
                if let Some(pcard) = self.layout.cards.iter_mut().find(|c| c.card_id == card_id) {
                    pcard.active_index = best_idx;
                }
                if let Some(c_mut) = self.cards.iter_mut().find(|c| c.card_id == card_id) {
                    c_mut.active_index = best_idx;
                }
                self.stack_last_auto_rotate_at.insert(card_id, now);
                rotated.push(card_id);
            }
        }

        if !rotated.is_empty() {
            self.persist_layout();
        }
        rotated
    }
}

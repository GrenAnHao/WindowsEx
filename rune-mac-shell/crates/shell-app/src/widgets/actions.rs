//! Interactive desktop widget actions: card drag-to-snap & drag-to-merge, Smart Stack page
//! flipping, Apple `insetGrouped` Stack Editor mutations, Widget Gallery mounting, MenuBar/Context
//! menu dispatch, and Dev Mode actions.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use shell_compositor::PopoverAnchor;
use shell_ui::widget_renderer::{
    CardRectDip, WidgetGalleryTemplate, resolve_non_overlapping_position,
};
use shell_ui::i18n::build_widget_card_context_menu;
use shell_ui::{
    MENUBAR_HEIGHT_DIP, PopoverContent, StackEditorAction, StackEditorEntryView, StackEditorState,
    UiLocale, WIDGET_GALLERY_WIDTH_DIP, WidgetGalleryMode, WidgetGallerySizeFilter,
    WidgetGalleryState, stack_editor_size_dip,
};
use shell_widget_ir::{
    WidgetAppearancePolicy, WidgetDevAction, WidgetDevSnapshot, WidgetRenderMode, WidgetSize,
    WidgetTree,
};
use shell_widgets::{
    SandboxEvalRequest, WidgetCommand, WidgetMountSpec, builtin_widgets, compile_widget_source,
    eval_widget_sandboxed, find_builtin_source,
};
use shell_win32::{open_path_safely, open_settings_uri, open_task_manager};

use crate::popovers::{ActivePopoverSource, PopoverController};
use crate::state::ShellRuntime;

use super::controller::DesktopWidgetsController;
use super::dev_mode::build_widget_inspector_content;
use super::layout_store::{
    PersistedWidgetCard, PersistedWidgetItem, ensure_builtin_scripts_seeded, script_path_for,
};

impl DesktopWidgetsController {
    /// Updates active visible page of Smart Stack `card_id`.
    pub fn select_stack_page(&mut self, card_id: u64, page_idx: usize) {
        if let Some(pcard) = self.layout.cards.iter_mut().find(|c| c.card_id == card_id)
            && !pcard.entries.is_empty()
        {
            pcard.active_index = page_idx % pcard.entries.len();
        }
        if let Some(card) = self.cards.iter_mut().find(|c| c.card_id == card_id)
            && !card.entries.is_empty()
        {
            card.active_index = page_idx % card.entries.len();
        }
        self.persist_layout();
        self.sync_ui_and_surface();
    }

    /// Commits a snapped drag move OR merges same-size card `card_id` into `merge_target`.
    pub fn commit_card_move(
        &mut self,
        card_id: u64,
        snapped_x: f32,
        snapped_y: f32,
        merge_target: Option<u64>,
    ) {
        if let Some(target_id) = merge_target
            && target_id != card_id
        {
            let src_idx = self.layout.cards.iter().position(|c| c.card_id == card_id);
            let dst_idx = self.layout.cards.iter().position(|c| c.card_id == target_id);
            if let (Some(si), Some(di)) = (src_idx, dst_idx)
                && self.layout.cards[si].size == self.layout.cards[di].size
            {
                let moved_card = self.layout.cards.remove(si);
                let new_di = if si < di { di - 1 } else { di };
                self.layout.cards[new_di].smart_rotate_enabled = true;
                self.layout.cards[new_di].entries.extend(moved_card.entries);
                self.rebuild_views_from_layout();
                self.persist_layout();
                self.sync_ui_and_surface();
                return;
            }
        }
        if let Some(pcard) = self.layout.cards.iter_mut().find(|c| c.card_id == card_id) {
            pcard.x_dip = snapped_x;
            pcard.y_dip = snapped_y;
        }
        if let Some(card) = self.cards.iter_mut().find(|c| c.card_id == card_id) {
            card.x_dip = snapped_x;
            card.y_dip = snapped_y;
        }
        self.persist_layout();
        self.sync_ui_and_surface();
    }

    /// Mounts a brand new desktop card (`Small..XLarge`) or updates an Accessory slot.
    pub fn mount_new_widget(&mut self, widget_id: &str, size: WidgetSize, runtime: &ShellRuntime) {
        self.mount_new_widget_at(widget_id, size, None, runtime);
    }

    /// Mounts a brand new desktop card at `drop_screen_px` (merging onto a same-size overlap
    /// target or snapping into the nearest free grid slot), or updates an Accessory slot.
    pub fn mount_new_widget_at(
        &mut self,
        widget_id: &str,
        size: WidgetSize,
        drop_screen_px: Option<(i32, i32)>,
        runtime: &ShellRuntime,
    ) {
        let inst_id = self.alloc_id();
        if size.is_accessory() {
            if let Some(old) = self
                .layout
                .accessory_slots
                .iter_mut()
                .find(|a| a.size == size)
            {
                if let Some(h) = &self.runtime_handle {
                    h.send(WidgetCommand::Unmount(old.instance_id));
                }
                old.instance_id = inst_id;
                old.widget_id = widget_id.to_string();
            } else {
                self.layout
                    .accessory_slots
                    .push(super::layout_store::PersistedAccessorySlot {
                        instance_id: inst_id,
                        widget_id: widget_id.to_string(),
                        size,
                        settings: BTreeMap::new(),
                    });
            }
        } else if let Some((sx, sy)) = drop_screen_px {
            let placement = self.compute_external_drop_target(sx, sy, size, None);
            if let Some(target_id) = placement.merge_target_card_id
                && let Some(dst) = self.layout.cards.iter_mut().find(|c| c.card_id == target_id)
            {
                dst.smart_rotate_enabled = true;
                dst.entries.push(PersistedWidgetItem {
                    instance_id: inst_id,
                    widget_id: widget_id.to_string(),
                    enabled: true,
                    settings: BTreeMap::new(),
                });
                dst.active_index = dst.entries.len().saturating_sub(1);
            } else {
                let card_id = self.alloc_id();
                self.layout.cards.push(PersistedWidgetCard {
                    card_id,
                    x_dip: placement.snapped_x,
                    y_dip: placement.snapped_y,
                    size,
                    mode_override: None,
                    smart_rotate_enabled: false,
                    active_index: 0,
                    entries: vec![PersistedWidgetItem {
                        instance_id: inst_id,
                        widget_id: widget_id.to_string(),
                        enabled: true,
                        settings: BTreeMap::new(),
                    }],
                });
            }
            self.layout.show_desktop_widgets = true;
        } else {
            let occupied: Vec<CardRectDip> = self
                .cards
                .iter()
                .map(|c| {
                    let (w, h) = c.size.dimensions_dip();
                    CardRectDip {
                        x: c.x_dip,
                        y: c.y_dip,
                        w,
                        h,
                    }
                })
                .collect();
            let (nx, ny) =
                resolve_non_overlapping_position(24.0, 44.0, size, &occupied, self.work_area_dip);
            let card_id = self.alloc_id();
            self.layout.cards.push(PersistedWidgetCard {
                card_id,
                x_dip: nx,
                y_dip: ny,
                size,
                mode_override: None,
                smart_rotate_enabled: false,
                active_index: 0,
                entries: vec![PersistedWidgetItem {
                    instance_id: inst_id,
                    widget_id: widget_id.to_string(),
                    enabled: true,
                    settings: BTreeMap::new(),
                }],
            });
            self.layout.show_desktop_widgets = true;
        }

        if let Some(h) = &self.runtime_handle {
            h.send(WidgetCommand::Mount(WidgetMountSpec {
                instance_id: inst_id,
                widget_id: widget_id.to_string(),
                script_path: script_path_for(&self.scripts_dir, widget_id),
                size,
                settings: BTreeMap::new(),
            }));
        }
        self.rebuild_views_from_layout();
        self.hydrate_headless_instance(inst_id, widget_id, size);
        self.persist_layout();
        self.sync_runtime_summary(runtime);
        self.sync_ui_and_surface();
    }

    fn hydrate_headless_instance(&mut self, inst_id: u64, widget_id: &str, size: WidgetSize) {
        if !self.is_headless {
            return;
        }
        let Some(tree) = Self::evaluate_preview_tree_standalone(widget_id, size, self.locale)
        else {
            return;
        };
        for card in &mut self.cards {
            for entry in &mut card.entries {
                if entry.instance_id == inst_id {
                    entry.tree = Some(tree.clone());
                }
            }
        }
        for acc in &mut self.accessory_items {
            if acc.instance_id == inst_id {
                acc.tree = Some(tree.clone());
            }
        }
    }

    /// Detaches `instance_id` from Smart Stack `card_id` into its own standalone card (or merges it
    /// onto another same-size card at `drop_screen_px`), preserving its hydrated state without
    /// unmounting. Returns `true` when `card_id` still remains a multi-entry stack (`len > 1`).
    pub fn detach_stack_entry(
        &mut self,
        card_id: u64,
        instance_id: u64,
        drop_screen_px: Option<(i32, i32)>,
        runtime: &ShellRuntime,
    ) -> bool {
        let Some(src_pos) = self
            .layout
            .cards
            .iter()
            .position(|c| c.card_id == card_id && c.entries.len() > 1)
        else {
            return false;
        };
        let (item, src_size, src_x, src_y, remaining) = {
            let src = &mut self.layout.cards[src_pos];
            let Some(item_pos) = src.entries.iter().position(|e| e.instance_id == instance_id) else {
                return src.entries.len() > 1;
            };
            let removed = src.entries.remove(item_pos);
            src.active_index = src.active_index.min(src.entries.len().saturating_sub(1));
            (removed, src.size, src.x_dip, src.y_dip, src.entries.len())
        };

        if let Some((sx, sy)) = drop_screen_px {
            let place = self.compute_external_drop_target(sx, sy, src_size, Some(card_id));
            if let Some(target_id) = place.merge_target_card_id
                && let Some(dst) = self.layout.cards.iter_mut().find(|c| c.card_id == target_id)
            {
                dst.smart_rotate_enabled = true;
                dst.entries.push(item);
                dst.active_index = dst.entries.len().saturating_sub(1);
            } else {
                let new_card_id = self.alloc_id();
                self.layout.cards.push(PersistedWidgetCard {
                    card_id: new_card_id,
                    x_dip: place.snapped_x,
                    y_dip: place.snapped_y,
                    size: src_size,
                    mode_override: None,
                    smart_rotate_enabled: false,
                    active_index: 0,
                    entries: vec![item],
                });
            }
        } else {
            let occupied: Vec<CardRectDip> = self
                .layout
                .cards
                .iter()
                .map(|c| {
                    let (w, h) = c.size.dimensions_dip();
                    CardRectDip {
                        x: c.x_dip,
                        y: c.y_dip,
                        w,
                        h,
                    }
                })
                .collect();
            let desired_x = src_x + src_size.dimensions_dip().0 + 18.0;
            let (nx, ny) = resolve_non_overlapping_position(
                desired_x,
                src_y,
                src_size,
                &occupied,
                self.work_area_dip,
            );
            let new_card_id = self.alloc_id();
            self.layout.cards.push(PersistedWidgetCard {
                card_id: new_card_id,
                x_dip: nx,
                y_dip: ny,
                size: src_size,
                mode_override: None,
                smart_rotate_enabled: false,
                active_index: 0,
                entries: vec![item],
            });
        }

        self.rebuild_views_from_layout();
        self.persist_layout();
        self.sync_runtime_summary(runtime);
        self.sync_ui_and_surface();
        remaining > 1
    }

    /// Applies a Smart Stack Editor action (`ToggleSmartRotate`, select, detach, reorder, remove, add).
    pub fn apply_stack_editor_action(
        &mut self,
        action: StackEditorAction,
        runtime: &ShellRuntime,
    ) {
        let mut added_headless: Option<(u64, String, WidgetSize)> = None;
        match action {
            StackEditorAction::ToggleSmartRotate(card_id, on) => {
                if let Some(c) = self.layout.cards.iter_mut().find(|c| c.card_id == card_id) {
                    c.smart_rotate_enabled = on;
                }
            }
            StackEditorAction::SelectActive { card_id, index } => {
                if let Some(c) = self.layout.cards.iter_mut().find(|c| c.card_id == card_id)
                    && !c.entries.is_empty()
                {
                    c.active_index = index % c.entries.len();
                }
            }
            StackEditorAction::ToggleEntryEnabled {
                card_id,
                instance_id,
                enabled,
            } => {
                if let Some(c) = self.layout.cards.iter_mut().find(|c| c.card_id == card_id)
                    && let Some(e) = c.entries.iter_mut().find(|e| e.instance_id == instance_id)
                {
                    e.enabled = enabled;
                }
            }
            StackEditorAction::RemoveEntry {
                card_id,
                instance_id,
            } => {
                if let Some(c) = self.layout.cards.iter_mut().find(|c| c.card_id == card_id)
                    && c.entries.len() > 1
                {
                    c.entries.retain(|e| e.instance_id != instance_id);
                    c.active_index = c.active_index.min(c.entries.len().saturating_sub(1));
                    if let Some(h) = &self.runtime_handle {
                        h.send(WidgetCommand::Unmount(instance_id));
                    }
                }
            }
            StackEditorAction::DetachEntry {
                card_id,
                instance_id,
                screen_px,
            } => {
                let _ = self.detach_stack_entry(card_id, instance_id, screen_px, runtime);
                return;
            }
            StackEditorAction::MoveEntry {
                card_id,
                instance_id,
                delta,
            } => {
                if let Some(c) = self.layout.cards.iter_mut().find(|c| c.card_id == card_id)
                    && let Some(idx) = c.entries.iter().position(|e| e.instance_id == instance_id)
                {
                    let next = (idx as isize + delta as isize)
                        .clamp(0, c.entries.len().saturating_sub(1) as isize)
                        as usize;
                    c.entries.swap(idx, next);
                    c.active_index = next;
                }
            }
            StackEditorAction::AddWidget { card_id, widget_id } => {
                let new_inst = self.alloc_id();
                let mut mounted_size = None;
                if let Some(c) = self.layout.cards.iter_mut().find(|c| c.card_id == card_id) {
                    c.entries.push(PersistedWidgetItem {
                        instance_id: new_inst,
                        widget_id: widget_id.clone(),
                        enabled: true,
                        settings: BTreeMap::new(),
                    });
                    c.active_index = c.entries.len().saturating_sub(1);
                    mounted_size = Some(c.size);
                }
                if let Some(sz) = mounted_size {
                    if let Some(h) = &self.runtime_handle {
                        h.send(WidgetCommand::Mount(WidgetMountSpec {
                            instance_id: new_inst,
                            widget_id: widget_id.clone(),
                            script_path: script_path_for(&self.scripts_dir, &widget_id),
                            size: sz,
                            settings: BTreeMap::new(),
                        }));
                    } else {
                        added_headless = Some((new_inst, widget_id, sz));
                    }
                }
            }
        }
        self.rebuild_views_from_layout();
        if let Some((inst_id, widget_id, size)) = added_headless {
            self.hydrate_headless_instance(inst_id, &widget_id, size);
        }
        self.persist_layout();
        self.sync_runtime_summary(runtime);
        self.sync_ui_and_surface();
    }

    /// Dispatches a Dev Mode inspector / caliper / reload / stress action.
    pub fn apply_dev_action(&mut self, action: WidgetDevAction, runtime: &ShellRuntime) {
        match action {
            WidgetDevAction::ReloadScript(id) => {
                if let Some(h) = &self.runtime_handle {
                    h.send(WidgetCommand::ForceReloadInstance(id));
                }
            }
            WidgetDevAction::SingleStepTick(id) => {
                if let Some(h) = &self.runtime_handle {
                    h.send(WidgetCommand::SingleStepTick(id));
                }
            }
            WidgetDevAction::ClearKv(widget_id) => {
                if let Some(h) = &self.runtime_handle {
                    h.send(WidgetCommand::ClearKv(widget_id));
                }
            }
            WidgetDevAction::ToggleWireframe => {
                self.wireframe_on = !self.wireframe_on;
                self.sync_ui_and_surface();
            }
            WidgetDevAction::SetOverride {
                instance_id,
                override_cfg,
            } => {
                if let Some(h) = &self.runtime_handle {
                    h.send(WidgetCommand::ApplyOverride {
                        instance_id,
                        override_cfg,
                    });
                }
            }
            WidgetDevAction::InjectStress { instance_id, kind } => {
                if let Some(h) = &self.runtime_handle {
                    h.send(WidgetCommand::InjectStress { instance_id, kind });
                }
            }
            WidgetDevAction::FlashAuditRect {
                instance_id,
                rect_dip,
            } => {
                if let Some(h) = &self.app_handle {
                    h.update(move |st, _| {
                        st.trigger_flash(instance_id, rect_dip);
                    });
                }
            }
        }
        self.sync_runtime_summary(runtime);
    }

    /// Collects available built-in widget templates localized for `locale`.
    pub fn collect_templates(&self, locale: UiLocale) -> Vec<WidgetGalleryTemplate> {
        let loc_tag = locale.code();
        builtin_widgets()
            .iter()
            .map(|spec| {
                if let Ok(compiled) =
                    compile_widget_source(spec.filename, spec.id, spec.source, false, None)
                {
                    let supported = if compiled.manifest.supported_sizes.is_empty() {
                        vec![spec.default_size]
                    } else {
                        compiled.manifest.supported_sizes.clone()
                    };
                    let default_sz = supported.first().copied().unwrap_or(spec.default_size);
                    let (display_name, description) =
                        match shell_widgets::localize_builtin_widget_meta(spec.id, loc_tag) {
                            Some((n, d)) => (n.to_string(), d.to_string()),
                            None => (
                                compiled.manifest.name.clone(),
                                compiled.manifest.description.clone(),
                            ),
                        };
                    WidgetGalleryTemplate {
                        widget_id: spec.id.to_string(),
                        display_name,
                        description,
                        category: compiled.manifest.category,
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

    /// Evaluates a live preview tree synchronously for Widget Gallery / drag preview.
    pub fn evaluate_preview_tree(
        &self,
        widget_id: &str,
        size: WidgetSize,
        locale: UiLocale,
    ) -> Option<WidgetTree> {
        Self::evaluate_preview_tree_standalone(widget_id, size, locale)
    }

    /// Evaluates a built-in widget script synchronously without holding controller locks.
    pub fn evaluate_preview_tree_standalone(
        widget_id: &str,
        size: WidgetSize,
        locale: UiLocale,
    ) -> Option<WidgetTree> {
        let src = find_builtin_source(widget_id)?;
        let log_buf = shell_widgets::HostLogBuffer::new(false);
        let compiled =
            compile_widget_source(widget_id, widget_id, src, false, Some(&log_buf)).ok()?;
        let kv = Arc::new(shell_widgets::WidgetKvStore::in_memory());
        let net = Arc::new(shell_widgets::SwrNetService::new_headless());
        let tel = Arc::new(super::window_wire::sample_scene_telemetry_for_locale(locale));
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

    /// Builds [`WidgetGalleryState`] for [`PopoverContent::WidgetGallery`].
    pub fn build_gallery_state(&self, locale: UiLocale) -> WidgetGalleryState {
        let templates = self.collect_templates(locale);
        let (first_id, first_sz) = templates
            .first()
            .map(|t| (t.widget_id.clone(), t.default_size))
            .unwrap_or_else(|| ("clock_calendar".to_string(), WidgetSize::Small));
        let mut preview_cache = BTreeMap::new();
        for t in templates.iter().take(4) {
            let sz = t
                .supported_sizes
                .iter()
                .copied()
                .find(|s| !s.is_accessory())
                .unwrap_or(t.default_size);
            if let Some(tree) = Self::evaluate_preview_tree_standalone(&t.widget_id, sz, locale) {
                preview_cache.insert((t.widget_id.clone(), sz), tree);
            }
        }
        let preview_tree = preview_cache
            .get(&(first_id.clone(), first_sz))
            .cloned()
            .or_else(|| Self::evaluate_preview_tree_standalone(&first_id, first_sz, locale));
        WidgetGalleryState {
            templates,
            selected_category: None,
            selected_widget_id: first_id,
            selected_size: first_sz,
            preview_tree,
            mode: WidgetGalleryMode::BrowseGrid,
            size_filter: WidgetGallerySizeFilter::AllDesktop,
            search_query: String::new(),
            visible_row_range: (0, 2),
            preview_cache,
            active_drag: None,
            locale,
        }
    }

    /// Builds [`StackEditorState`] for one card/stack (`card_id`).
    pub fn build_stack_editor_state(&self, card_id: u64, locale: UiLocale) -> Option<StackEditorState> {
        let card = self.cards.iter().find(|c| c.card_id == card_id)?;
        let entries = card
            .entries
            .iter()
            .map(|e| StackEditorEntryView {
                instance_id: e.instance_id,
                widget_id: e.widget_id.clone(),
                display_name: super::controller::localized_widget_display_name(
                    &e.widget_id,
                    Some(&e.display_name),
                    locale,
                ),
                enabled: e.enabled,
                tree: e.tree.clone(),
            })
            .collect();
        Some(StackEditorState {
            card_id,
            size: card.size,
            smart_rotate: card.smart_rotate_enabled,
            active_index: card.active_index,
            entries,
            available_templates: self.collect_templates(locale),
            show_add_grid: false,
            drag_active_instance: None,
            drag_offset_dip: [0.0, 0.0],
            drag_outside: false,
            locale,
        })
    }

    /// Returns context menu items for desktop widget card `card_id`.
    pub fn build_context_menu_for_card(&self, card_id: u64, locale: UiLocale) -> Option<PopoverContent> {
        let card = self.cards.iter().find(|c| c.card_id == card_id)?;
        let supported = self
            .supported_desktop_sizes_for_card(card_id)
            .unwrap_or_else(|| vec![card.size]);
        let items = build_widget_card_context_menu(
            locale,
            card_id,
            card.size,
            &supported,
            card.is_stack(),
            card.mode_override,
            self.dev_mode,
        );
        Some(PopoverContent::Menu { title: None, items })
    }

    /// Returns (or synthesizes) the [`WidgetDevSnapshot`] for `instance_id`.
    pub fn dev_snapshot_for(&self, instance_id: u64) -> Option<WidgetDevSnapshot> {
        if let Some(snap) = self.dev_snapshots.get(&instance_id) {
            return Some(snap.clone());
        }
        for c in &self.cards {
            if let Some(e) = c.entries.iter().find(|x| x.instance_id == instance_id) {
                return Some(WidgetDevSnapshot {
                    instance_id,
                    widget_id: e.widget_id.clone(),
                    script_path: script_path_for(&self.scripts_dir, &e.widget_id)
                        .to_string_lossy()
                        .to_string(),
                    generation: 1,
                    health: e.health.clone(),
                    ui_issues: e.ui_issues.clone(),
                    logs: Vec::new(),
                    kv_bytes: 0,
                    active_override: Default::default(),
                });
            }
        }
        None
    }

    /// Handles `"widgets:*"` MenuBar & gallery commands, returning `true` if handled.
    pub fn handle_widgets_menu_action(
        &mut self,
        action_id: &str,
        runtime: &Arc<ShellRuntime>,
        popovers: &Arc<Mutex<PopoverController>>,
    ) -> bool {
        match action_id {
            "widgets:gallery" => {
                let content = PopoverContent::WidgetGallery(self.build_gallery_state(runtime.locale()));
                let anchor = self.centered_anchor_for(WIDGET_GALLERY_WIDTH_DIP);
                show_popover_content_safe(
                    ActivePopoverSource::WidgetGallery,
                    anchor,
                    content,
                    runtime,
                    popovers,
                );
                if let Ok(pop) = popovers.try_lock() {
                    pop.set_keyboard_focusable(true);
                }
                true
            }
            "widgets:toggle_desktop" => {
                self.layout.show_desktop_widgets = !self.layout.show_desktop_widgets;
                self.persist_layout();
                self.sync_runtime_summary(runtime);
                self.sync_ui_and_surface();
                true
            }
            "widgets:mode:auto"
            | "widgets:mode:full"
            | "widgets:mode:vibrant"
            | "widgets:mode:clear"
            | "widgets:mode:tinted" => {
                self.layout.appearance_policy = match action_id {
                    "widgets:mode:full" => WidgetAppearancePolicy::AlwaysFullColor,
                    "widgets:mode:vibrant" => WidgetAppearancePolicy::AlwaysVibrant,
                    "widgets:mode:clear" => WidgetAppearancePolicy::AlwaysClear,
                    "widgets:mode:tinted" => WidgetAppearancePolicy::AlwaysTinted,
                    _ => WidgetAppearancePolicy::Auto,
                };
                self.persist_layout();
                self.sync_runtime_summary(runtime);
                self.sync_ui_and_surface();
                true
            }
            "widgets:dev_mode" => {
                self.set_dev_mode(!self.dev_mode, runtime);
                true
            }
            "widgets:reload_all" => {
                if let Some(h) = &self.runtime_handle {
                    h.send(WidgetCommand::ForceReloadAll);
                }
                true
            }
            "widgets:open_folder" => {
                let dir = self.scripts_dir.clone();
                ensure_builtin_scripts_seeded(&dir);
                std::thread::spawn(move || {
                    let _ = open_path_safely(&dir);
                });
                true
            }
            _ if action_id.starts_with("widgets:nc_tap:") => {
                let widget_id = action_id.strip_prefix("widgets:nc_tap:").unwrap_or("");
                match widget_id {
                    "weather_air" => {
                        self.open_accessory_settings("weather_air", runtime, popovers);
                    }
                    "batteries_devices" => {
                        if let Ok(mut p) = popovers.lock() {
                            p.close(runtime);
                        }
                        std::thread::spawn(|| {
                            let _ = open_settings_uri("ms-settings:batterysaver");
                        });
                    }
                    "system_pulse" => {
                        if let Ok(mut p) = popovers.lock() {
                            p.close(runtime);
                        }
                        std::thread::spawn(|| {
                            let _ = open_task_manager();
                        });
                    }
                    "clock_calendar" => {
                        if let Ok(mut p) = popovers.lock() {
                            p.close(runtime);
                        }
                        std::thread::spawn(|| {
                            let _ = open_settings_uri("ms-settings:dateandtime");
                        });
                    }
                    _ => {
                        return self.handle_widgets_menu_action(
                            "widgets:gallery",
                            runtime,
                            popovers,
                        );
                    }
                }
                true
            }
            _ => false,
        }
    }

    /// Handles `"wcard:<card_id>:<cmd>"` desktop card context menu actions.
    pub fn handle_card_menu_action(
        &mut self,
        action_id: &str,
        runtime: &Arc<ShellRuntime>,
        popovers: &Arc<Mutex<PopoverController>>,
    ) -> bool {
        let Some(rest) = action_id.strip_prefix("wcard:") else {
            return false;
        };
        let mut parts = rest.split(':');
        let Some(card_id) = parts.next().and_then(|s| s.parse::<u64>().ok()) else {
            return false;
        };
        let cmd = parts.next().unwrap_or("");
        match cmd {
            "edit_settings" => {
                self.open_widget_settings_for_card(card_id, runtime, popovers);
                true
            }
            "edit_stack" => {
                if let Some(ed) = self.build_stack_editor_state(card_id, runtime.locale()) {
                    let anchor = self.centered_anchor_for(stack_editor_size_dip(&ed).0);
                    show_popover_content_safe(
                        ActivePopoverSource::WidgetStackEditor(card_id),
                        anchor,
                        PopoverContent::StackEditor(ed),
                        runtime,
                        popovers,
                    );
                }
                true
            }
            "size" => {
                if let Some(sz) = parts.next().and_then(WidgetSize::from_str_id) {
                    self.resize_card_in_place(card_id, sz);
                }
                true
            }
            "mode" => {
                let mode_ov = parts.next().and_then(|m| match m {
                    "auto" => None,
                    other => WidgetRenderMode::from_str_id(other),
                });
                if let Some(pcard) = self.layout.cards.iter_mut().find(|c| c.card_id == card_id) {
                    pcard.mode_override = mode_ov;
                }
                if let Some(card) = self.cards.iter_mut().find(|c| c.card_id == card_id) {
                    card.mode_override = mode_ov;
                }
                self.persist_layout();
                self.sync_ui_and_surface();
                true
            }
            "inspect" => {
                let inst_id = self
                    .cards
                    .iter()
                    .find(|c| c.card_id == card_id)
                    .and_then(|c| c.active_entry())
                    .map(|e| e.instance_id);
                if let Some(id) = inst_id
                    && let Some(snap) = self.dev_snapshot_for(id)
                {
                    let anchor = self.centered_anchor_for(440.0);
                    show_popover_content_safe(
                        ActivePopoverSource::WidgetInspector(id),
                        anchor,
                        build_widget_inspector_content(snap, self.wireframe_on, runtime.locale()),
                        runtime,
                        popovers,
                    );
                }
                true
            }
            "reload" => {
                if let Some(inst_id) = self
                    .cards
                    .iter()
                    .find(|c| c.card_id == card_id)
                    .and_then(|c| c.active_entry())
                    .map(|e| e.instance_id)
                    && let Some(h) = &self.runtime_handle
                {
                    h.send(WidgetCommand::ForceReloadInstance(inst_id));
                }
                true
            }
            "remove" => {
                if let Some(pos) = self.layout.cards.iter().position(|c| c.card_id == card_id) {
                    let removed = self.layout.cards.remove(pos);
                    if let Some(h) = &self.runtime_handle {
                        for item in removed.entries {
                            h.send(WidgetCommand::Unmount(item.instance_id));
                        }
                    }
                    self.rebuild_views_from_layout();
                    self.persist_layout();
                    self.sync_runtime_summary(runtime);
                    self.sync_ui_and_surface();
                }
                true
            }
            _ => false,
        }
    }

    pub fn centered_anchor_for(&self, panel_w: f32) -> PopoverAnchor {
        let cx = ((self.work_area_dip[2] - panel_w) * 0.5).max(16.0);
        PopoverAnchor::BelowMenuBar {
            anchor_x_dip: cx,
            menubar_height_dip: MENUBAR_HEIGHT_DIP + 24.0,
        }
    }
}

pub(crate) fn show_popover_content_safe(
    source: ActivePopoverSource,
    anchor: PopoverAnchor,
    content: PopoverContent,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    if let Ok(mut pop) = popovers.try_lock() {
        pop.open_or_toggle_on_monitor(source, anchor, None, content, runtime, popovers);
    }
}

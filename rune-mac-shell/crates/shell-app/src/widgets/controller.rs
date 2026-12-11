//! Live coordinator owning mounted desktop widgets, Smart Stacks, Accessory Notification Center
//! slots, background `widget-worker`, Dev Mode diagnostics, and frame-locked compositor sync.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use rune::AppHandle;
use shell_compositor::{
    DesktopWidgetsSurfaceController, DesktopWidgetsSurfaceTarget, DesktopWidgetsSurfaceWakeHandle,
    RectPx,
};
use shell_widget_ir::{CallbackToken, WidgetDevSnapshot, WidgetHealthState};
use shell_widgets::{
    WidgetCommand, WidgetInstanceUpdate, WidgetMountSpec, WidgetRuntimeHandle,
};
use shell_ui::widget_renderer::{
    DesktopWidgetCardView, DesktopWidgetItemView, DesktopWidgetsState, audit_widget_elements,
    resolve_widget_palette, snap_card_to_grid,
};

use crate::state::{ShellRuntime, WidgetRuntimeSummary};

use super::layout_store::{
    WidgetsLayoutFile, default_first_boot_layout, ensure_builtin_scripts_seeded,
    load_or_init_layout, resolve_widget_data_dirs, save_layout_atomic, script_path_for,
};
use super::telemetry_bridge::{
    OsTelemetrySample, assemble_telemetry_snapshot, build_telemetry_snapshot, dispatch_host_action,
    sample_os_telemetry_background,
};

/// Registers `ctrl` into `runtime` without requiring `ShellRuntime` to depend on `crate::widgets`.
pub fn register_widgets_controller(
    runtime: &ShellRuntime,
    ctrl: &Arc<Mutex<DesktopWidgetsController>>,
) {
    let typed: Arc<Mutex<DesktopWidgetsController>> = Arc::clone(ctrl);
    let any_arc: Arc<dyn std::any::Any + Send + Sync> = typed;
    runtime.set_desktop_widgets_controller_any(Arc::downgrade(&any_arc));
    if let Ok(c) = ctrl.lock() {
        runtime.set_desktop_widgets_surface_wake(c.surface_wake());
        if let Some(h) = c.app_handle.clone() {
            runtime.set_desktop_widgets_handle(h);
        }
    }
}

/// Resolves the live [`DesktopWidgetsController`] registered inside `runtime`.
pub fn resolve_widgets_controller(
    runtime: &ShellRuntime,
) -> Option<Arc<Mutex<DesktopWidgetsController>>> {
    runtime
        .desktop_widgets_controller_any()
        .and_then(|arc| arc.downcast::<Mutex<DesktopWidgetsController>>().ok())
}

/// Top-level controller managing desktop widget lifecycle & synchronization across `shell-widgets`,
/// `shell-ui`, `shell-compositor`, and `ShellRuntime`.
pub struct DesktopWidgetsController {
    pub(crate) is_headless: bool,
    pub(crate) layout_path: PathBuf,
    pub(crate) scripts_dir: PathBuf,
    pub(crate) kv_dir: PathBuf,
    pub(crate) layout: WidgetsLayoutFile,
    pub(crate) work_area_dip: [f32; 4],
    pub(crate) work_area_origin_px: (i32, i32),
    pub(crate) dpi_scale: f32,
    pub(crate) dark: bool,
    pub(crate) reduce_transparency: bool,
    pub(crate) reduce_motion: bool,
    pub(crate) desktop_focused: bool,
    pub(crate) dev_mode: bool,
    pub(crate) wireframe_on: bool,
    pub(crate) locale: shell_ui::UiLocale,
    pub(crate) cards: Vec<DesktopWidgetCardView>,
    pub(crate) accessory_items: Vec<DesktopWidgetItemView>,
    pub(crate) dev_snapshots: HashMap<u64, WidgetDevSnapshot>,
    pub(crate) drag_preview_cache: HashMap<(String, shell_widget_ir::WidgetSize), shell_widget_ir::WidgetTree>,
    pub(crate) photo_decode_inflight: std::collections::HashSet<String>,
    pub(crate) decoded_photo_paths: std::collections::HashSet<String>,
    pub(crate) runtime_handle: Option<WidgetRuntimeHandle>,
    pub(crate) app_handle: Option<AppHandle<DesktopWidgetsState>>,
    pub(crate) surface_wake: DesktopWidgetsSurfaceWakeHandle,
    pub(crate) next_id: u64,
    pub(crate) clipboard_seq: u64,
    pub(crate) last_hw_clip_seq: u32,
    pub(crate) last_clip: String,
    pub(crate) cpu_history: Vec<u8>,
}

impl DesktopWidgetsController {
    /// Constructs the initial widget state (in-memory in headless mode; disk-persisted in live mode).
    pub fn new(
        is_headless: bool,
        dev_mode: bool,
        work_area_dip: [f32; 4],
        work_area_origin_px: (i32, i32),
        dpi_scale: f32,
        dark: bool,
        reduce_transparency: bool,
    ) -> Self {
        let (layout_path, scripts_dir, kv_dir) = resolve_widget_data_dirs();
        let mut layout = if is_headless {
            default_first_boot_layout()
        } else {
            ensure_builtin_scripts_seeded(&scripts_dir);
            load_or_init_layout(&layout_path)
        };
        if !is_headless && let Some(first_id) = layout.cards.first().map(|c| c.card_id) {
            let mut rects: Vec<(u64, f32, f32, shell_widget_ir::WidgetSize)> = layout
                .cards
                .iter()
                .map(|c| (c.card_id, c.x_dip, c.y_dip, c.size))
                .collect();
            shell_ui::widget_renderer::reflow_cards_after_resize(
                &mut rects,
                first_id,
                work_area_dip,
            );
            for (cid, nx, ny, _) in rects {
                if let Some(p) = layout.cards.iter_mut().find(|c| c.card_id == cid) {
                    p.x_dip = nx;
                    p.y_dip = ny;
                }
            }
        }
        let mut ctrl = Self {
            is_headless,
            layout_path,
            scripts_dir,
            kv_dir,
            layout,
            work_area_dip,
            work_area_origin_px,
            dpi_scale: dpi_scale.max(0.5),
            dark,
            reduce_transparency,
            reduce_motion: false,
            desktop_focused: false,
            dev_mode,
            wireframe_on: false,
            locale: shell_ui::UiLocale::ZhCn,
            cards: Vec::new(),
            accessory_items: Vec::new(),
            dev_snapshots: HashMap::new(),
            drag_preview_cache: HashMap::new(),
            photo_decode_inflight: std::collections::HashSet::new(),
            decoded_photo_paths: std::collections::HashSet::new(),
            runtime_handle: None,
            app_handle: None,
            surface_wake: DesktopWidgetsSurfaceWakeHandle::new(dpi_scale),
            next_id: 500,
            clipboard_seq: 1,
            last_hw_clip_seq: 0,
            last_clip: String::new(),
            cpu_history: Vec::new(),
        };
        ctrl.rebuild_views_from_layout();
        ctrl
    }

    /// Rebuilds in-memory card/accessory views from `self.layout` while preserving any already
    /// hydrated trees or Dev snapshots for existing instance IDs.
    pub(crate) fn rebuild_views_from_layout(&mut self) {
        let mut existing: HashMap<u64, DesktopWidgetItemView> = HashMap::new();
        for card in self.cards.drain(..) {
            for e in card.entries {
                existing.insert(e.instance_id, e);
            }
        }
        for acc in self.accessory_items.drain(..) {
            existing.insert(acc.instance_id, acc);
        }

        let mut max_id = self.next_id;
        for card in &self.layout.cards {
            max_id = max_id.max(card.card_id + 1);
            let mut entries = Vec::with_capacity(card.entries.len());
            for item in &card.entries {
                max_id = max_id.max(item.instance_id + 1);
                let mut view = existing
                    .remove(&item.instance_id)
                    .unwrap_or_else(|| {
                        default_item_view_with_locale(item.instance_id, &item.widget_id, self.locale)
                    });
                view.display_name = localized_widget_display_name(
                    &item.widget_id,
                    Some(&view.display_name),
                    self.locale,
                );
                view.enabled = item.enabled;
                if view.tree.as_ref().is_some_and(|t| t.size != card.size) {
                    view.tree = None;
                }
                entries.push(view);
            }
            self.cards.push(DesktopWidgetCardView {
                card_id: card.card_id,
                x_dip: card.x_dip,
                y_dip: card.y_dip,
                size: card.size,
                mode_override: card.mode_override,
                smart_rotate_enabled: card.smart_rotate_enabled,
                active_index: card.active_index,
                entries,
            });
        }
        for acc in &self.layout.accessory_slots {
            max_id = max_id.max(acc.instance_id + 1);
            let mut view = existing
                .remove(&acc.instance_id)
                .unwrap_or_else(|| {
                    default_item_view_with_locale(acc.instance_id, &acc.widget_id, self.locale)
                });
            view.display_name = localized_widget_display_name(
                &acc.widget_id,
                Some(&view.display_name),
                self.locale,
            );
            self.accessory_items.push(view);
        }
        self.next_id = max_id;
    }

    pub(crate) fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub(crate) fn persist_layout(&self) {
        if !self.is_headless
            && let Err(err) = save_layout_atomic(&self.layout_path, &self.layout)
        {
            eprintln!("[shell-app] save widgets_layout.json failed: {err}");
        }
    }

    pub(crate) fn build_runtime_summary(&self) -> WidgetRuntimeSummary {
        WidgetRuntimeSummary {
            appearance_policy: self.layout.appearance_policy,
            show_desktop_widgets: self.layout.show_desktop_widgets,
            has_visible_desktop_widgets: !self.cards.is_empty(),
            dev_mode: self.dev_mode,
            aod_mode: self.layout.aod_mode,
            accessory_items: self.accessory_items.clone(),
        }
    }

    /// Returns a lock-free clone of the Win32 UI-thread wakeup handle for this controller.
    pub fn surface_wake(&self) -> DesktopWidgetsSurfaceWakeHandle {
        self.surface_wake.clone()
    }

    pub(crate) fn sync_runtime_summary(&self, runtime: &ShellRuntime) {
        runtime.set_widget_summary(self.build_runtime_summary());
    }

    /// Starts the isolated `widget-worker` OS thread and mounts all configured cards & Accessory slots.
    pub fn start_worker(
        &mut self,
        runtime: Arc<ShellRuntime>,
        controller_arc: Arc<Mutex<Self>>,
    ) {
        if self.is_headless || self.runtime_handle.is_some() {
            return;
        }
        let rt_upd = Arc::clone(&runtime);
        let ctrl_weak = Arc::downgrade(&controller_arc);
        let handle = WidgetRuntimeHandle::start(
            self.scripts_dir.clone(),
            self.kv_dir.clone(),
            self.dev_mode,
            Arc::new(move |updates| {
                let Some(ctrl_arc) = ctrl_weak.upgrade() else {
                    return;
                };
                if let Ok(mut ctrl) = ctrl_arc.lock() {
                    for upd in updates {
                        ctrl.apply_worker_update(upd, &rt_upd);
                    }
                }
            }),
        );

        // Push initial host telemetry BEFORE mounting instances so workers never perform a
        // cold evaluation pass with zeroed `HostTelemetrySnapshot::default()` values.
        let snap = build_telemetry_snapshot(
            &runtime,
            &mut self.clipboard_seq,
            &mut self.last_clip,
            &mut self.cpu_history,
        );
        handle.send(WidgetCommand::UpdateTelemetry(Arc::new(snap)));

        for card in &self.layout.cards {
            for item in &card.entries {
                handle.send(WidgetCommand::Mount(WidgetMountSpec {
                    instance_id: item.instance_id,
                    widget_id: item.widget_id.clone(),
                    script_path: script_path_for(&self.scripts_dir, &item.widget_id),
                    size: card.size,
                    settings: item.settings.clone(),
                }));
            }
        }
        for acc in &self.layout.accessory_slots {
            handle.send(WidgetCommand::Mount(WidgetMountSpec {
                instance_id: acc.instance_id,
                widget_id: acc.widget_id.clone(),
                script_path: script_path_for(&self.scripts_dir, &acc.widget_id),
                size: acc.size,
                settings: acc.settings.clone(),
            }));
        }

        self.runtime_handle = Some(handle);
        self.sync_runtime_summary(&runtime);
        self.sync_ui_and_surface();
    }

    /// Binds the desktop widget Rune `AppHandle` for UI updates.
    pub fn set_app_handle(&mut self, handle: AppHandle<DesktopWidgetsState>) {
        self.app_handle = Some(handle);
        self.sync_ui_and_surface();
    }

    /// Reconciles desktop widget canvas bounds and card clamping cleanly after display/monitor changes.
    pub fn on_display_layout_changed(
        &mut self,
        work_area_dip: [f32; 4],
        work_area_origin_px: (i32, i32),
        dpi_scale: f32,
    ) {
        self.work_area_dip = work_area_dip;
        self.work_area_origin_px = work_area_origin_px;
        self.dpi_scale = dpi_scale.max(0.5);
        let min_x = work_area_dip[0] + 8.0;
        let min_y = work_area_dip[1] + 8.0;
        let max_r = work_area_dip[0] + work_area_dip[2] - 8.0;
        let max_b = work_area_dip[1] + work_area_dip[3] - 8.0;
        let mut adjusted = false;
        for card in &mut self.layout.cards {
            let (w, h) = card.size.dimensions_dip();
            if card.x_dip < min_x || card.y_dip < min_y || card.x_dip + w > max_r || card.y_dip + h > max_b {
                let (nx, ny) = snap_card_to_grid(card.x_dip, card.y_dip, card.size, work_area_dip);
                if (nx - card.x_dip).abs() > 0.5 || (ny - card.y_dip).abs() > 0.5 {
                    card.x_dip = nx;
                    card.y_dip = ny;
                    adjusted = true;
                }
            }
        }
        if adjusted {
            self.rebuild_views_from_layout();
        }
        self.sync_ui_and_surface_with_zorder();
    }

    /// Applies an evaluation update arriving from `widget-worker`.
    pub fn apply_worker_update(&mut self, upd: WidgetInstanceUpdate, runtime: &Arc<ShellRuntime>) {
        for act in upd.actions {
            dispatch_host_action(act, runtime);
        }
        if let Some(ref tree) = upd.tree {
            self.maybe_enqueue_local_photo_decode(tree, runtime);
        }
        if let Some(mut snap) = upd.dev_snapshot {
            if let Some(prev) = self.dev_snapshots.get(&upd.instance_id) {
                snap.ui_issues = prev.ui_issues.clone();
            }
            self.dev_snapshots.insert(upd.instance_id, snap);
        }
        let disp_name = upd.manifest.as_ref().map(|m| {
            localized_widget_display_name(&m.id, Some(&m.name), self.locale)
        });
        let mut touched_desktop = false;
        for card in &mut self.cards {
            for entry in &mut card.entries {
                if entry.instance_id == upd.instance_id {
                    if let Some(name) = &disp_name {
                        entry.display_name = name.clone();
                    }
                    entry.tree = upd.tree.clone();
                    entry.health = upd.health.clone();
                    touched_desktop = true;
                }
            }
        }
        let mut touched_accessory = false;
        for acc in &mut self.accessory_items {
            if acc.instance_id == upd.instance_id {
                if let Some(name) = &disp_name {
                    acc.display_name = name.clone();
                }
                acc.tree = upd.tree.clone();
                acc.health = upd.health.clone();
                touched_accessory = true;
            }
        }
        self.sync_runtime_summary(runtime);
        if touched_desktop {
            self.sync_ui_and_surface();
        }
        if touched_accessory && runtime.is_notification_center_open() {
            let next_nc = crate::popovers::build_notification_center_state(runtime);
            runtime.popover_handle.update(move |st, _| {
                st.update_notification_center(next_nc);
            });
        }
    }

    fn refresh_display_names(&mut self, locale: shell_ui::UiLocale) {
        for card in &mut self.cards {
            for entry in &mut card.entries {
                entry.display_name = localized_widget_display_name(
                    &entry.widget_id,
                    Some(&entry.display_name),
                    locale,
                );
            }
        }
        for acc in &mut self.accessory_items {
            acc.display_name =
                localized_widget_display_name(&acc.widget_id, Some(&acc.display_name), locale);
        }
    }

    /// Updates active UI locale, rewrites widget metadata display names, clears cached drag previews,
    /// and pushes an updated telemetry snapshot so `widget-worker` re-evaluates all instances.
    pub fn refresh_locale(&mut self, locale: shell_ui::UiLocale, runtime: &ShellRuntime) {
        self.locale = locale;
        self.drag_preview_cache.clear();
        self.refresh_display_names(locale);
        let sample = sample_os_telemetry_background(runtime, None);
        self.apply_telemetry_sample(sample, true);
    }

    /// Samples OS telemetry OUTSIDE any controller lock and applies updates non-blockingly (`try_lock`).
    pub fn push_telemetry_from_background(ctrl_arc: &Arc<Mutex<Self>>, runtime: &ShellRuntime) {
        let clip_hint = {
            let Ok(ctrl) = ctrl_arc.try_lock() else {
                return;
            };
            (ctrl.last_hw_clip_seq != 0)
                .then(|| (ctrl.last_hw_clip_seq, ctrl.last_clip.clone()))
        };
        let sample = sample_os_telemetry_background(
            runtime,
            clip_hint.as_ref().map(|(seq, text)| (*seq, text.as_str())),
        );
        if let Ok(mut ctrl) = ctrl_arc.try_lock() {
            ctrl.apply_telemetry_sample(sample, false);
        }
    }

    /// Applies an [`OsTelemetrySample`] into `widget-worker` and schedules Rune UI sync when needed.
    pub(crate) fn apply_telemetry_sample(
        &mut self,
        sample: OsTelemetrySample,
        force_sync_ui: bool,
    ) {
        let dark_now = sample.dark;
        let rt_now = sample.reduce_transparency;
        let rm_now = sample.reduce_motion;
        let loc_now = sample.locale;
        let focused_now = sample.desktop_focused;
        self.last_hw_clip_seq = sample.hw_clip_seq;
        let loc_changed = self.locale != loc_now;
        let ui_changed = self.dark != dark_now
            || self.reduce_transparency != rt_now
            || self.reduce_motion != rm_now
            || loc_changed
            || self.desktop_focused != focused_now;

        self.dark = dark_now;
        self.reduce_transparency = rt_now;
        self.reduce_motion = rm_now;
        self.desktop_focused = focused_now;
        if loc_changed {
            self.locale = loc_now;
            self.drag_preview_cache.clear();
            self.refresh_display_names(loc_now);
        }

        if let Some(handle) = &self.runtime_handle {
            let snap = assemble_telemetry_snapshot(
                sample,
                &mut self.clipboard_seq,
                &mut self.last_clip,
                &mut self.cpu_history,
            );
            handle.send(WidgetCommand::UpdateTelemetry(Arc::new(snap)));
        }
        if ui_changed || force_sync_ui {
            self.sync_ui_and_surface();
        }
    }

    pub(crate) fn maybe_enqueue_local_photo_decode(
        &mut self,
        tree: &shell_widget_ir::WidgetTree,
        runtime: &Arc<ShellRuntime>,
    ) {
        let shell_widget_ir::WidgetBackground::LocalPhoto { path, .. } = &tree.background else {
            return;
        };
        if path.is_empty() || self.decoded_photo_paths.contains(path) {
            return;
        }
        if !self.photo_decode_inflight.insert(path.clone()) {
            return;
        }
        if self.decoded_photo_paths.len() >= 20 {
            self.decoded_photo_paths.clear();
        }
        let path_owned = path.clone();
        let app_handle = self.app_handle.clone();
        let rt_bg = Arc::clone(runtime);
        let _ = std::thread::Builder::new()
            .name("photo-wic-decode".into())
            .spawn(move || {
                let res = shell_win32::decode_photo_file_rgba(std::path::Path::new(&path_owned), 720);
                let ok = res.is_ok();
                if let Some(ctrl_arc) = resolve_widgets_controller(&rt_bg)
                    && let Ok(mut ctrl) = ctrl_arc.lock()
                {
                    ctrl.photo_decode_inflight.remove(&path_owned);
                    if ok {
                        ctrl.decoded_photo_paths.insert(path_owned.clone());
                    }
                }
                if let Ok(dec) = res {
                    let rgba_pop = dec.rgba.clone();
                    let p_pop = path_owned.clone();
                    if let Some(app) = app_handle {
                        app.update(move |st, tx| {
                            st.set_photo_rgba(path_owned, dec.width, dec.height, dec.rgba);
                            tx.wake_after(std::time::Duration::ZERO);
                        });
                    }
                    rt_bg.popover_handle.update(move |st, tx| {
                        st.set_photo_rgba(p_pop, dec.width, dec.height, rgba_pop);
                        if st.is_open {
                            tx.wake_after(std::time::Duration::ZERO);
                        }
                    });
                }
            });
    }

    /// Dispatches an in-card interactive control token back into the sandboxed VM.
    pub fn invoke_callback(&self, token: CallbackToken) {
        if let Some(handle) = &self.runtime_handle {
            handle.send(WidgetCommand::InvokeCallback(token));
        }
    }

    /// Audits rendered widget elements strictly when Dev Mode is active.
    pub fn audit_dev_mode_frame(&mut self, rt: &rune::Runtime<DesktopWidgetsState>) {
        if !self.dev_mode {
            return;
        }
        let state_snap = &rt.state;
        let els = rt.elements();
        let mut changed_issues = false;
        for card in &mut self.cards {
            let rect = state_snap.card_rect_dip(card);
            let mode = card
                .mode_override
                .unwrap_or_else(|| state_snap.appearance_policy.resolve(state_snap.desktop_focused));
            let bg = card
                .active_entry()
                .and_then(|e| e.tree.as_ref())
                .map(|t| &t.background)
                .unwrap_or(&shell_widget_ir::WidgetBackground::SystemGlass);
            let palette = resolve_widget_palette(
                bg,
                mode,
                state_snap.dark,
                state_snap.reduce_transparency,
                false,
                state_snap.aod_mode,
            );
            let entry_count = card.entries.len().max(1);
            let active_idx = card.active_index % entry_count;
            if let Some(entry) = card.entries.get_mut(active_idx)
                && let Some(tree) = &entry.tree
            {
                let issues = audit_widget_elements(
                    [rect.x, rect.y, rect.w, rect.h],
                    card.size,
                    palette.effective_bg_rgb,
                    tree,
                    &els,
                );
                if entry.ui_issues != issues {
                    entry.ui_issues = issues.clone();
                    if let Some(snap) = self.dev_snapshots.get_mut(&entry.instance_id) {
                        snap.ui_issues = issues;
                    }
                    changed_issues = true;
                }
            }
        }
        if changed_issues && let Some(handle) = &self.app_handle {
            let cards_copy = self.cards.clone();
            handle.update(move |st, _| {
                st.cards = cards_copy;
            });
        }
    }

    /// UI-thread `on_frame_drawn` handler: never blocks on controller lock and never calls `SetWindowPos`.
    pub fn handle_desktop_widgets_frame_drawn(
        rt: &rune::Runtime<DesktopWidgetsState>,
        controller: &Arc<Mutex<Self>>,
        surface_slot: &Arc<Mutex<Option<DesktopWidgetsSurfaceController>>>,
        wake: &DesktopWidgetsSurfaceWakeHandle,
    ) {
        let _stage = crate::watchdog::enter_ui_stage(crate::watchdog::UiStage::BoundsSync);
        if rt.state.dev_mode
            && let Ok(mut ctrl) = controller.try_lock()
        {
            ctrl.audit_dev_mode_frame(rt);
        }
        let show_cards = !rt.state.cards.is_empty();
        let hit_rects = if show_cards {
            rt.state.compute_hit_rects_dip()
        } else {
            Vec::new()
        };
        let backdrop_specs = if show_cards {
            rt.state.compute_backdrop_regions()
        } else {
            Vec::new()
        };
        let dpi_scale = wake.cached_dpi_scale();
        if let Ok(mut guard) = surface_slot.try_lock()
            && let Some(surf) = guard.as_mut()
            && let Ok(needs_sync) = surf.sync_frame_drawn_ui(
                &hit_rects,
                &backdrop_specs,
                dpi_scale,
                rt.state.reduce_transparency,
            )
            && needs_sync
        {
            let _ = wake.post_sync();
        }
    }

    /// Attaches the Win32 `DesktopWidgetsSurfaceController` on the owning UI thread and wires
    /// non-blocking `WM_APP_DESKTOP_WIDGETS_SYNC` + `WM_DPICHANGED` handlers.
    pub fn attach_desktop_widgets_surface_on_ui_thread(
        hwnd: isize,
        runtime: &Arc<ShellRuntime>,
        controller: &Arc<Mutex<Self>>,
        surface_slot: &Arc<Mutex<Option<DesktopWidgetsSurfaceController>>>,
        wake: &DesktopWidgetsSurfaceWakeHandle,
    ) {
        runtime.set_desktop_widgets_hwnd(hwnd);

        let slot_sync = Arc::clone(surface_slot);
        let wake_sync = wake.clone();
        let on_sync: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            let _stage =
                crate::watchdog::enter_ui_stage(crate::watchdog::UiStage::WindowLifecycle);
            let (target, zorder_dirty) = wake_sync.take_pending();
            if target.is_none() && !zorder_dirty {
                return;
            }
            match slot_sync.try_lock() {
                Ok(mut guard) => {
                    if let Some(surf) = guard.as_mut() {
                        let _ = surf.apply_pending_on_ui_thread(target, zorder_dirty);
                    }
                }
                Err(_) => {
                    wake_sync.requeue_pending(target, zorder_dirty);
                }
            }
        });

        let rt_dpi = Arc::clone(runtime);
        let wake_dpi = wake.clone();
        let on_display_change: Arc<dyn Fn(f32) + Send + Sync> = Arc::new(move |_scale| {
            rt_dpi.mark_display_dirty();
            wake_dpi.request_zorder_reanchor();
        });

        match DesktopWidgetsSurfaceController::attach(
            hwnd,
            wake.clone(),
            on_sync,
            Some(on_display_change),
        ) {
            Ok(surf) => {
                if let Ok(mut guard) = surface_slot.lock() {
                    *guard = Some(surf);
                }
                if let Ok(mut ctrl) = controller.lock() {
                    ctrl.dpi_scale = wake.cached_dpi_scale();
                    ctrl.sync_ui_and_surface_with_zorder();
                }
            }
            Err(err) => {
                eprintln!("[shell-app] DesktopWidgetsSurfaceController::attach failed: {err}");
            }
        }
    }

    pub(crate) fn work_area_window_rect_px(&self) -> RectPx {
        let w = (self.work_area_dip[2] * self.dpi_scale).round().max(1.0) as i32;
        let h = (self.work_area_dip[3] * self.dpi_scale).round().max(1.0) as i32;
        RectPx::new(
            self.work_area_origin_px.0,
            self.work_area_origin_px.1,
            self.work_area_origin_px.0 + w,
            self.work_area_origin_px.1 + h,
        )
    }

    pub(crate) fn sync_ui_and_surface(&mut self) {
        self.sync_ui_and_surface_impl(false);
    }

    pub(crate) fn sync_ui_and_surface_with_zorder(&mut self) {
        self.sync_ui_and_surface_impl(true);
    }

    fn sync_ui_and_surface_impl(&mut self, force_zorder_check: bool) {
        let visible_cards = if self.layout.show_desktop_widgets {
            self.cards.clone()
        } else {
            Vec::new()
        };
        let policy = self.layout.appearance_policy;
        let dark = self.dark;
        let rt_trans = self.reduce_transparency;
        let r_motion = self.reduce_motion;
        let focused = self.desktop_focused;
        let dev = self.dev_mode;
        let wire = self.wireframe_on;
        let locale = self.locale;
        let work_area = self.work_area_dip;
        let aod = self.layout.aod_mode;
        let utc_off = shell_win32::local_utc_offset_secs();

        if let Some(handle) = &self.app_handle {
            handle.update(move |st, tx| {
                st.reduce_motion = r_motion;
                st.local_utc_offset_secs = utc_off;
                st.clock_live_enabled = true;
                st.locale = locale;
                st.sync_cards_preserving_motion(visible_cards);
                st.appearance_policy = policy;
                st.dark = dark;
                st.reduce_transparency = rt_trans;
                st.desktop_focused = focused;
                st.dev_mode = dev;
                st.wireframe_on = wire;
                st.work_area = work_area;
                st.aod_mode = aod;
                tx.wake_after(std::time::Duration::ZERO);
            });
        }

        let hit_rects = if self.layout.show_desktop_widgets {
            self.compute_current_hit_rects()
        } else {
            Vec::new()
        };
        let win_rect = self.work_area_window_rect_px();
        self.surface_wake.publish_target(DesktopWidgetsSurfaceTarget {
            visible: self.layout.show_desktop_widgets && !hit_rects.is_empty(),
            rect_px: win_rect,
            hit_rects_dip: hit_rects,
            reduce_transparency: self.reduce_transparency,
            force_zorder_check,
        });
    }

    fn compute_current_hit_rects(&self) -> Vec<[f32; 4]> {
        self.cards
            .iter()
            .map(|c| {
                let (w, h) = c.size.dimensions_dip();
                [c.x_dip, c.y_dip, w, h]
            })
            .collect()
    }

    pub fn is_dev_mode(&self) -> bool {
        self.dev_mode
    }

    pub fn set_dev_mode(&mut self, dev: bool, runtime: &ShellRuntime) {
        self.dev_mode = dev;
        if let Some(handle) = &self.runtime_handle {
            handle.send(WidgetCommand::SetDevMode(dev));
        }
        self.sync_runtime_summary(runtime);
        self.sync_ui_and_surface();
    }

    pub fn set_aod_mode(&mut self, aod: bool, runtime: &ShellRuntime) {
        self.layout.aod_mode = aod;
        self.persist_layout();
        self.sync_runtime_summary(runtime);
        self.sync_ui_and_surface();
    }

    pub fn shutdown(&mut self) {
        if let Some(handle) = self.runtime_handle.take() {
            handle.shutdown();
        }
        self.surface_wake.publish_target(DesktopWidgetsSurfaceTarget {
            visible: false,
            rect_px: self.work_area_window_rect_px(),
            hit_rects_dip: Vec::new(),
            reduce_transparency: self.reduce_transparency,
            force_zorder_check: false,
        });
    }

    /// Evaluates initial built-in cards & Accessory items on an 8 MiB stack for `--desktop`.
    pub(crate) fn seed_virtual_desktop(
        &mut self,
        dev_mode: bool,
        handle: AppHandle<DesktopWidgetsState>,
        runtime: &ShellRuntime,
    ) {
        let locale = runtime.locale();
        let (cards, accessories) = std::thread::Builder::new()
            .name("widget-virtual-desktop-seed".to_string())
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                (
                    super::window_wire::build_scene_cards_on_worker(dev_mode, locale),
                    super::window_wire::build_scene_accessory_items_on_worker(locale),
                )
            })
            .ok()
            .and_then(|jh| jh.join().ok())
            .unwrap_or_default();
        self.locale = locale;
        self.desktop_focused = true;
        self.cards = cards;
        self.accessory_items = accessories;
        self.set_app_handle(handle);
        self.sync_runtime_summary(runtime);

        let now_unix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(1_796_902_060);
        let demo_notifications = crate::os_services::SystemNotificationsSnapshot {
            source: crate::os_services::NotificationDataSource::WinRtListener,
            items: vec![
                crate::os_services::SystemNotificationItem {
                    id: 101,
                    group_key: "electron.app.antigravity".to_string(),
                    app_id: "electron.app.Antigravity".to_string(),
                    parent_id: None,
                    app_name: "Antigravity".to_string(),
                    attribution: String::new(),
                    title: "Desktop Widgets 引擎就绪".to_string(),
                    body: "11 款内置 `.rn` 沙盒小组件与智能叠放已激活。".to_string(),
                    launch_arg: String::new(),
                    activation_type: "foreground".to_string(),
                    logo_override_path: None,
                    icon_key: "app:electron.app.antigravity".to_string(),
                    icon_rgba: None,
                    creation_filetime: 0,
                    timestamp_unix_secs: now_unix.saturating_sub(300),
                },
                crate::os_services::SystemNotificationItem {
                    id: 102,
                    group_key: "app.windowsex.release".to_string(),
                    app_id: "app.WindowsEx.Release".to_string(),
                    parent_id: None,
                    app_name: "WindowsEx".to_string(),
                    attribution: String::new(),
                    title: "单文件内嵌部署 v0.1.5".to_string(),
                    body: "已启用 tray_tap.dll 编译期内嵌与 Stage Manager 3D 过渡。".to_string(),
                    launch_arg: String::new(),
                    activation_type: "foreground".to_string(),
                    logo_override_path: None,
                    icon_key: "app:app.windowsex.release".to_string(),
                    icon_rgba: None,
                    creation_filetime: 0,
                    timestamp_unix_secs: now_unix.saturating_sub(1500),
                },
            ],
        };
        *runtime
            .last_notifications
            .write()
            .unwrap_or_else(|e| e.into_inner()) = demo_notifications;
    }
}

pub(crate) fn localized_widget_display_name(
    widget_id: &str,
    manifest_name: Option<&str>,
    locale: shell_ui::UiLocale,
) -> String {
    if let Some((name, _)) = shell_widgets::localize_builtin_widget_meta(widget_id, locale.code()) {
        return name.to_string();
    }
    manifest_name
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| widget_id.to_string())
}

pub(crate) fn default_item_view_with_locale(
    instance_id: u64,
    widget_id: &str,
    locale: shell_ui::UiLocale,
) -> DesktopWidgetItemView {
    let fallback_title = widget_id
        .split(['_', '-'])
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(c) => format!("{}{}", c.to_ascii_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    let display_name = localized_widget_display_name(
        widget_id,
        (!fallback_title.is_empty()).then_some(fallback_title.as_str()),
        locale,
    );
    DesktopWidgetItemView {
        instance_id,
        widget_id: widget_id.to_string(),
        display_name,
        enabled: true,
        tree: None,
        health: WidgetHealthState::Ok { render_us: 0 },
        ui_issues: Vec::new(),
    }
}

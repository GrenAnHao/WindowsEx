//! Live coordinator owning mounted desktop widgets, Smart Stacks, Accessory slots, and sync.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rune::AppHandle;
use shell_compositor::{DesktopWidgetsSurfaceController, DesktopWidgetsSurfaceWakeHandle, RectPx};
use shell_widget_ir::{CallbackToken, WidgetDevSnapshot, WidgetHealthState, WidgetSize, WidgetTree};
use shell_widgets::{WidgetCommand, WidgetInstanceUpdate, WidgetMountSpec, WidgetRuntimeHandle};
use shell_ui::widget_renderer::{DesktopWidgetCardView, DesktopWidgetItemView, DesktopWidgetsState, audit_widget_elements, resolve_widget_palette};

use crate::state::{ShellRuntime, WidgetRuntimeSummary};

use super::layout_store::{WidgetsLayoutFile, default_first_boot_layout, ensure_builtin_scripts_seeded, load_or_init_layout_for_work_area, reconcile_layout_cards_for_work_area, resolve_widget_data_dirs, save_layout_atomic, script_path_for};
use super::monitor_surfaces::SecondaryWidgetSurfaceEntry;
use super::telemetry_bridge::{OsTelemetrySample, actions_mutate_host_telemetry, assemble_telemetry_snapshot, build_telemetry_snapshot, dispatch_host_action, sample_os_telemetry_background};

const NOTE_SAVE_DEBOUNCE: Duration = Duration::from_millis(350);

pub fn register_widgets_controller(runtime: &ShellRuntime, ctrl: &Arc<Mutex<DesktopWidgetsController>>) {
    let any_arc: Arc<dyn std::any::Any + Send + Sync> = ctrl.clone();
    runtime.set_desktop_widgets_controller_any(Arc::downgrade(&any_arc));
    if let Ok(c) = ctrl.lock() {
        runtime.set_desktop_widgets_surface_wake(c.surface_wake());
        if let Some(h) = c.app_handle.clone() { runtime.set_desktop_widgets_handle(h); }
    }
}

pub fn resolve_widgets_controller(runtime: &ShellRuntime) -> Option<Arc<Mutex<DesktopWidgetsController>>> {
    runtime.desktop_widgets_controller_any().and_then(|arc| arc.downcast::<Mutex<DesktopWidgetsController>>().ok())
}

pub struct DesktopWidgetsController {
    pub(crate) is_headless: bool, pub(crate) layout_path: PathBuf, pub(crate) scripts_dir: PathBuf, pub(crate) kv_dir: PathBuf,
    pub(crate) layout: WidgetsLayoutFile, pub(crate) work_area_dip: [f32; 4], pub(crate) work_area_origin_px: (i32, i32), pub(crate) dpi_scale: f32,
    pub(crate) dark: bool, pub(crate) reduce_transparency: bool, pub(crate) backdrop_disabled: bool, pub(crate) backdrop_style: Option<shell_compositor::BackdropStyle>,
    pub(crate) reduce_motion: bool, pub(crate) desktop_focused: bool, pub(crate) dev_mode: bool, pub(crate) wireframe_on: bool,
    pub(crate) locale: shell_ui::UiLocale, pub(crate) cards: Vec<DesktopWidgetCardView>, pub(crate) accessory_items: Vec<DesktopWidgetItemView>,
    pub(crate) dev_snapshots: HashMap<u64, WidgetDevSnapshot>, pub(crate) drag_preview_cache: HashMap<(String, WidgetSize), Arc<WidgetTree>>,
    pub(crate) photo_decode_inflight: HashSet<String>, pub(crate) decoded_photo_paths: HashSet<String>,
    pub(crate) runtime_handle: Option<WidgetRuntimeHandle>, pub(crate) app_handle: Option<AppHandle<DesktopWidgetsState>>,
    pub(crate) surface_wake: DesktopWidgetsSurfaceWakeHandle, pub(crate) primary_monitor_id: isize,
    pub(crate) last_active_widget_monitor_id: isize, pub(crate) active_preview_monitor_id: Option<isize>,
    pub(crate) secondary_surfaces: BTreeMap<isize, SecondaryWidgetSurfaceEntry>, pub(crate) last_active_worker_instances: HashSet<u64>,
    pub(crate) last_nc_open_for_worker: bool, pub(crate) occluded_monitors: HashSet<isize>, pub(crate) screenshot_yield_active: bool,
    pub(crate) stack_manual_hold_until: HashMap<u64, Instant>, pub(crate) stack_last_auto_rotate_at: HashMap<u64, Instant>,
    pub(crate) pending_note_save_at: Option<Instant>, pub(crate) next_id: u64, pub(crate) clipboard_seq: u64, pub(crate) last_hw_clip_seq: u32,
    pub(crate) last_clip: String, pub(crate) cpu_history: Vec<u8>, pub(crate) weather_loc_gens: HashMap<u64, Arc<AtomicU64>>, pub(crate) weather_search_gen: Arc<AtomicU64>,
}

impl DesktopWidgetsController {
    pub fn new(is_headless: bool, dev_mode: bool, work_area_dip: [f32; 4], work_area_origin_px: (i32, i32), dpi_scale: f32, dark: bool, reduce_transparency: bool) -> Self {
        let (layout_path, scripts_dir, kv_dir) = resolve_widget_data_dirs();
        let layout = if is_headless { default_first_boot_layout() } else { ensure_builtin_scripts_seeded(&scripts_dir); load_or_init_layout_for_work_area(&layout_path, work_area_dip) };
        let mut ctrl = Self {
            is_headless, layout_path, scripts_dir, kv_dir, layout, work_area_dip, work_area_origin_px, dpi_scale: dpi_scale.max(0.5),
            dark, reduce_transparency, backdrop_disabled: reduce_transparency, backdrop_style: None, reduce_motion: false, desktop_focused: false,
            dev_mode, wireframe_on: false, locale: shell_ui::UiLocale::ZhCn, cards: Vec::new(), accessory_items: Vec::new(),
            dev_snapshots: HashMap::new(), drag_preview_cache: HashMap::new(), photo_decode_inflight: HashSet::new(), decoded_photo_paths: HashSet::new(),
            runtime_handle: None, app_handle: None, surface_wake: DesktopWidgetsSurfaceWakeHandle::new(dpi_scale),
            primary_monitor_id: 0, last_active_widget_monitor_id: 0, active_preview_monitor_id: None, secondary_surfaces: BTreeMap::new(),
            last_active_worker_instances: HashSet::new(), last_nc_open_for_worker: false, occluded_monitors: HashSet::new(), screenshot_yield_active: false,
            stack_manual_hold_until: HashMap::new(), stack_last_auto_rotate_at: HashMap::new(), pending_note_save_at: None,
            next_id: 500, clipboard_seq: 1, last_hw_clip_seq: 0, last_clip: String::new(), cpu_history: Vec::new(),
            weather_loc_gens: HashMap::new(), weather_search_gen: Arc::new(AtomicU64::new(0)),
        };
        ctrl.rebuild_views_from_layout();
        ctrl
    }

    pub(crate) fn rebuild_views_from_layout(&mut self) {
        let mut existing: HashMap<u64, DesktopWidgetItemView> = HashMap::new();
        for card in self.cards.drain(..) { for e in card.entries { existing.insert(e.instance_id, e); } }
        for acc in self.accessory_items.drain(..) { existing.insert(acc.instance_id, acc); }
        let (mut max_id, locale) = (self.next_id, self.locale);
        let build_view = |id: u64, wid: &str, enabled: bool, card_sz: Option<WidgetSize>, existing: &mut HashMap<u64, DesktopWidgetItemView>, max_id: &mut u64| {
            *max_id = (*max_id).max(id + 1);
            let mut v = existing.remove(&id).unwrap_or_else(|| default_item_view_with_locale(id, wid, locale));
            v.display_name = localized_widget_display_name(wid, Some(&v.display_name), locale);
            v.enabled = enabled;
            if let Some(sz) = card_sz && v.tree.as_ref().is_some_and(|t| t.size != sz) { v.tree = None; }
            v
        };
        for card in &self.layout.cards {
            max_id = max_id.max(card.card_id + 1);
            let entries = card.entries.iter().map(|i| build_view(i.instance_id, &i.widget_id, i.enabled, Some(card.size), &mut existing, &mut max_id)).collect();
            self.cards.push(DesktopWidgetCardView { card_id: card.card_id, x_dip: card.x_dip, y_dip: card.y_dip, size: card.size, mode_override: card.mode_override, smart_rotate_enabled: card.smart_rotate_enabled, active_index: card.active_index, entries });
        }
        for acc in &self.layout.accessory_slots { self.accessory_items.push(build_view(acc.instance_id, &acc.widget_id, true, None, &mut existing, &mut max_id)); }
        self.next_id = max_id;
    }

    pub(crate) fn alloc_id(&mut self) -> u64 { let id = self.next_id; self.next_id += 1; id }
    pub(crate) fn persist_layout(&mut self) { self.pending_note_save_at = None; if !self.is_headless && let Err(e) = save_layout_atomic(&self.layout_path, &self.layout) { eprintln!("[shell-app] save widgets_layout.json failed: {e}"); } }
    pub(crate) fn schedule_debounced_note_save(&mut self) { self.pending_note_save_at = Some(Instant::now() + NOTE_SAVE_DEBOUNCE); }
    pub(crate) fn flush_pending_note_save(&mut self) { if self.pending_note_save_at.take().is_some() { self.persist_layout(); } }
    pub fn surface_wake(&self) -> DesktopWidgetsSurfaceWakeHandle { self.surface_wake.clone() }
    pub(crate) fn sync_runtime_summary(&self, runtime: &ShellRuntime) { runtime.set_widget_summary(self.build_runtime_summary()); }

    pub(crate) fn build_runtime_summary(&self) -> WidgetRuntimeSummary {
        WidgetRuntimeSummary {
            appearance_policy: self.layout.appearance_policy, show_desktop_widgets: self.layout.show_desktop_widgets,
            has_visible_desktop_widgets: self.has_any_active_visible_cards(), dev_mode: self.dev_mode, aod_mode: self.layout.aod_mode,
            accessory_items: self.accessory_items.clone(),
        }
    }

    pub fn start_worker(&mut self, runtime: Arc<ShellRuntime>, controller_arc: Arc<Mutex<Self>>) {
        if self.is_headless || self.runtime_handle.is_some() { return; }
        let (rt_upd, ctrl_weak) = (Arc::clone(&runtime), Arc::downgrade(&controller_arc));
        let handle = WidgetRuntimeHandle::start(self.scripts_dir.clone(), self.kv_dir.clone(), self.dev_mode, Arc::new(move |updates| {
            if let Some(ctrl_arc) = ctrl_weak.upgrade() && let Ok(mut ctrl) = ctrl_arc.lock() { for upd in updates { ctrl.apply_worker_update(upd, &rt_upd); } }
        }));
        let snap = build_telemetry_snapshot(&runtime, &mut self.clipboard_seq, &mut self.last_clip, &mut self.cpu_history);
        handle.send(WidgetCommand::UpdateTelemetry(Arc::new(snap)));
        let mount = |id, wid: &String, size, settings: &BTreeMap<String, String>| handle.send(WidgetCommand::Mount(WidgetMountSpec {
            instance_id: id, widget_id: wid.clone(), script_path: script_path_for(&self.scripts_dir, wid), size, settings: settings.clone(),
        }));
        for card in &self.layout.cards { for item in &card.entries { mount(item.instance_id, &item.widget_id, card.size, &item.settings); } }
        for acc in &self.layout.accessory_slots { mount(acc.instance_id, &acc.widget_id, acc.size, &acc.settings); }
        self.runtime_handle = Some(handle);
        self.sync_active_worker_instances(runtime.is_notification_center_open());
        let media = runtime.last_media_playback.read().unwrap_or_else(|e| e.into_inner());
        if media.active && media.thumbnail_rgba.is_some() { self.broadcast_media_artwork(media.thumbnail_rgba.clone()); }
        drop(media);
        self.sync_runtime_summary(&runtime);
        self.sync_ui_and_surface();
    }

    pub fn set_app_handle(&mut self, handle: AppHandle<DesktopWidgetsState>) { self.app_handle = Some(handle); self.sync_ui_and_surface(); }

    pub fn on_display_layout_changed(&mut self, work_area_dip: [f32; 4], origin_px: (i32, i32), dpi_scale: f32) {
        let prev = self.work_area_dip;
        (self.work_area_dip, self.work_area_origin_px, self.dpi_scale) = (work_area_dip, origin_px, dpi_scale.max(0.5));
        if reconcile_layout_cards_for_work_area(&mut self.layout, Some(prev), work_area_dip, false) { self.rebuild_views_from_layout(); self.persist_layout(); }
        self.sync_ui_and_surface_with_zorder();
    }

    pub fn apply_worker_update(&mut self, upd: WidgetInstanceUpdate, runtime: &Arc<ShellRuntime>) {
        let mutates_tel = actions_mutate_host_telemetry(&upd.actions);
        for act in upd.actions { dispatch_host_action(act, runtime); }
        if mutates_tel {
            let hint = (self.last_hw_clip_seq != 0).then_some((self.last_hw_clip_seq, self.last_clip.as_str()));
            let sample = sample_os_telemetry_background(runtime, hint);
            self.apply_telemetry_sample(sample, false);
        }
        if let Some(ref tree) = upd.tree { self.maybe_enqueue_local_photo_decode(tree, runtime); }
        if let Some(mut snap) = upd.dev_snapshot {
            if let Some(prev) = self.dev_snapshots.get(&upd.instance_id) { snap.ui_issues = prev.ui_issues.clone(); }
            self.dev_snapshots.insert(upd.instance_id, snap.clone());
            let (inst_id, wire) = (upd.instance_id, self.wireframe_on);
            runtime.popover_handle.update_if(move |st, tx| {
                if let shell_ui::PopoverContent::WidgetInspector(insp) = &mut st.content && insp.snapshot.instance_id == inst_id {
                    (insp.snapshot, insp.wireframe_on) = (snap, wire);
                    if st.is_open { tx.wake_after(Duration::ZERO); }
                    return st.is_open;
                }
                false
            });
        }
        let disp_name = upd.manifest.as_ref().map(|m| localized_widget_display_name(&m.id, Some(&m.name), self.locale));
        let (dirty_cards, touched_acc) = self.diff_worker_update_into_views(upd.instance_id, disp_name.as_ref(), upd.tree.as_ref(), &upd.health);
        if touched_acc { self.sync_runtime_summary(runtime); }
        let mut dirty_mons = Vec::new();
        for cid in dirty_cards { if let Some(mon_id) = self.card_monitor_id(cid) && !dirty_mons.contains(&mon_id) { dirty_mons.push(mon_id); } }
        for mon_id in dirty_mons { self.sync_single_monitor_surface(mon_id); }
        if touched_acc && runtime.is_notification_center_open() {
            let next_nc = crate::popovers::build_notification_center_state(runtime);
            runtime.popover_handle.update(move |st, _| st.update_notification_center(next_nc));
        }
    }

    fn refresh_display_names(&mut self, locale: shell_ui::UiLocale) {
        for card in &mut self.cards { for e in &mut card.entries { e.display_name = localized_widget_display_name(&e.widget_id, Some(&e.display_name), locale); } }
        for acc in &mut self.accessory_items { acc.display_name = localized_widget_display_name(&acc.widget_id, Some(&acc.display_name), locale); }
    }

    pub fn refresh_locale(&mut self, locale: shell_ui::UiLocale, runtime: &ShellRuntime) {
        self.locale = locale; self.drag_preview_cache.clear(); self.refresh_display_names(locale);
        self.apply_telemetry_sample(sample_os_telemetry_background(runtime, None), true);
    }

    pub fn push_telemetry_from_background(ctrl_arc: &Arc<Mutex<Self>>, runtime: &ShellRuntime) {
        let nc_open = runtime.is_notification_center_open();
        let clip_hint = {
            let Ok(mut ctrl) = ctrl_arc.try_lock() else { return; };
            if ctrl.pending_note_save_at.is_some_and(|due| Instant::now() >= due) { ctrl.flush_pending_note_save(); }
            ctrl.sync_active_worker_instances(nc_open);
            if !((ctrl.layout.show_desktop_widgets && ctrl.has_any_unoccluded_visible_cards()) || nc_open) {
                ctrl.sync_appearance_flags_when_idle(runtime);
                return;
            }
            (ctrl.last_hw_clip_seq != 0).then(|| (ctrl.last_hw_clip_seq, ctrl.last_clip.clone()))
        };
        let sample = sample_os_telemetry_background(runtime, clip_hint.as_ref().map(|(s, t)| (*s, t.as_str())));
        if let Ok(mut ctrl) = ctrl_arc.try_lock() { ctrl.apply_telemetry_sample(sample, false); }
    }

    pub(crate) fn sync_backdrop_and_appearance(&mut self, runtime: &ShellRuntime) { self.sync_appearance_flags_when_idle(runtime); }

    fn sync_appearance_flags_when_idle(&mut self, runtime: &ShellRuntime) {
        let (dark_now, rt_now) = (runtime.effective_dark_theme(), runtime.effective_reduce_transparency());
        let (bd_disabled, bd_style) = (runtime.effective_backdrop_disabled(), runtime.resolved_backdrop_style(shell_compositor::BackdropStyle::clear_glass()));
        let (rm_now, loc_now, focused_now) = (runtime.effective_reduce_motion(), runtime.locale(), runtime.active_foreground_hwnd.load(std::sync::atomic::Ordering::Acquire) == 0);
        let loc_changed = self.locale != loc_now;
        let ui_changed = self.dark != dark_now || self.reduce_transparency != rt_now || self.backdrop_disabled != bd_disabled
            || self.backdrop_style != bd_style || self.reduce_motion != rm_now || loc_changed || self.desktop_focused != focused_now;
        (self.dark, self.reduce_transparency, self.backdrop_disabled, self.backdrop_style, self.reduce_motion, self.desktop_focused) =
            (dark_now, rt_now, bd_disabled, bd_style, rm_now, focused_now);
        if loc_changed { self.locale = loc_now; self.drag_preview_cache.clear(); self.refresh_display_names(loc_now); }
        if ui_changed { self.sync_ui_and_surface(); }
    }

    pub(crate) fn apply_telemetry_sample(&mut self, sample: OsTelemetrySample, force_sync_ui: bool) {
        if self.pending_note_save_at.is_some_and(|due| Instant::now() >= due) { self.flush_pending_note_save(); }
        self.last_hw_clip_seq = sample.hw_clip_seq;
        let loc_changed = self.locale != sample.locale;
        let ui_changed = self.dark != sample.dark || self.reduce_transparency != sample.reduce_transparency
            || self.reduce_motion != sample.reduce_motion || loc_changed || self.desktop_focused != sample.desktop_focused;
        (self.dark, self.reduce_transparency, self.reduce_motion, self.desktop_focused) = (sample.dark, sample.reduce_transparency, sample.reduce_motion, sample.desktop_focused);
        if loc_changed { self.locale = sample.locale; self.drag_preview_cache.clear(); self.refresh_display_names(sample.locale); }
        if let Some(handle) = &self.runtime_handle {
            let snap = assemble_telemetry_snapshot(sample, &mut self.clipboard_seq, &mut self.last_clip, &mut self.cpu_history);
            handle.send(WidgetCommand::UpdateTelemetry(Arc::new(snap)));
        }
        if ui_changed || force_sync_ui { self.sync_ui_and_surface(); }
    }

    pub(crate) fn maybe_enqueue_local_photo_decode(&mut self, tree: &WidgetTree, runtime: &Arc<ShellRuntime>) {
        let shell_widget_ir::WidgetBackground::LocalPhoto { path, .. } = &tree.background else { return; };
        if path.is_empty() || self.decoded_photo_paths.contains(path) || !self.photo_decode_inflight.insert(path.clone()) { return; }
        if self.decoded_photo_paths.len() >= 20 { self.decoded_photo_paths.clear(); }
        let (path_owned, rt_bg) = (path.clone(), Arc::clone(runtime));
        let _ = std::thread::Builder::new().name("photo-wic-decode".into()).spawn(move || {
            let res = shell_win32::decode_photo_file_rgba(std::path::Path::new(&path_owned), 720);
            if let Some(ctrl_arc) = resolve_widgets_controller(&rt_bg) && let Ok(mut ctrl) = ctrl_arc.lock() {
                ctrl.photo_decode_inflight.remove(&path_owned);
                if let Ok(ref dec) = res { ctrl.decoded_photo_paths.insert(path_owned.clone()); ctrl.broadcast_decoded_photo(path_owned.clone(), dec.width, dec.height, dec.rgba.clone()); }
            }
            if let Ok(dec) = res {
                rt_bg.popover_handle.update(move |st, tx| { st.set_photo_rgba(path_owned, dec.width, dec.height, dec.rgba); if st.is_open { tx.wake_after(Duration::ZERO); } });
            }
        });
    }

    pub fn invoke_callback(&self, token: CallbackToken) { if let Some(handle) = &self.runtime_handle { handle.send(WidgetCommand::InvokeCallback(token)); } }

    pub fn audit_dev_mode_frame(&mut self, rt: &rune::Runtime<DesktopWidgetsState>) {
        if !self.dev_mode { return; }
        let (state_snap, els, mut changed) = (&rt.state, rt.elements(), false);
        for card in &mut self.cards {
            if !state_snap.cards.iter().any(|sc| sc.card_id == card.card_id) { continue; }
            let rect = state_snap.card_rect_dip(card);
            let mode = card.mode_override.unwrap_or_else(|| state_snap.appearance_policy.resolve(state_snap.desktop_focused));
            let Some(active_idx) = card.effective_active_index() else { continue; };
            let Some(entry) = card.entries.get_mut(active_idx) else { continue; };
            let Some(tree) = &entry.tree else { continue; };
            let palette = resolve_widget_palette(&tree.background, mode, state_snap.dark, state_snap.reduce_transparency, false, state_snap.aod_mode);
            let issues = audit_widget_elements([rect.x, rect.y, rect.w, rect.h], card.size, palette.effective_bg_rgb, tree, &els);
            if entry.ui_issues != issues {
                entry.ui_issues = issues.clone();
                if let Some(snap) = self.dev_snapshots.get_mut(&entry.instance_id) { snap.ui_issues = issues; }
                changed = true;
            }
        }
        let target_app = state_snap.cards.first().and_then(|c| self.card_monitor_id(c.card_id))
            .and_then(|mid| if mid == self.primary_monitor_id { self.app_handle.as_ref() } else { self.secondary_surfaces.get(&mid).map(|s| &s.app_handle) })
            .or_else(|| self.secondary_surfaces.values().find(|s| s.work_area_dip == state_snap.work_area).map(|s| &s.app_handle))
            .or(self.app_handle.as_ref());
        if let Some(app) = target_app {
            if self.wireframe_on {
                let wire_els: Vec<rune::ElementInfo> = els.into_iter().filter(|e| e.rect[2] > 0.5 && e.rect[3] > 0.5 && !e.key.as_deref().is_some_and(|k| k.contains("-dev-") || k.contains("-chrome-"))).collect();
                if state_snap.last_elements.len() != wire_els.len() || state_snap.last_elements.iter().zip(&wire_els).any(|(a, b)| a.rect != b.rect || a.key != b.key) {
                    app.update(move |st, tx| { st.last_elements = wire_els; tx.wake_after(Duration::ZERO); });
                }
            } else if !state_snap.last_elements.is_empty() {
                app.update(|st, tx| { st.last_elements.clear(); tx.wake_after(Duration::ZERO); });
            }
        }
        if changed { self.sync_all_monitor_surfaces(false); }
    }

    pub fn attach_desktop_widgets_surface_on_ui_thread(
        hwnd: isize, runtime: &Arc<ShellRuntime>, controller: &Arc<Mutex<Self>>,
        surface_slot: &Arc<Mutex<Option<DesktopWidgetsSurfaceController>>>, wake: &DesktopWidgetsSurfaceWakeHandle,
    ) {
        runtime.set_desktop_widgets_hwnd(hwnd);
        if let Err(err) = Self::install_surface_into_slot(hwnd, runtime, surface_slot, wake) {
            eprintln!("[shell-app] DesktopWidgetsSurfaceController::attach failed: {err}");
            return;
        }
        if let Ok(mut ctrl) = controller.lock() {
            ctrl.dpi_scale = wake.cached_dpi_scale();
            ctrl.backdrop_disabled = runtime.effective_backdrop_disabled();
            ctrl.backdrop_style = runtime.resolved_backdrop_style(shell_compositor::BackdropStyle::clear_glass());
            ctrl.sync_ui_and_surface_with_zorder();
        }
    }

    pub(crate) fn work_area_window_rect_px(&self) -> RectPx {
        let (w, h) = ((self.work_area_dip[2] * self.dpi_scale).round().max(1.0) as i32, (self.work_area_dip[3] * self.dpi_scale).round().max(1.0) as i32);
        RectPx::new(self.work_area_origin_px.0, self.work_area_origin_px.1, self.work_area_origin_px.0 + w, self.work_area_origin_px.1 + h)
    }

    pub(crate) fn sync_ui_and_surface(&mut self) { self.sync_all_monitor_surfaces(false); }
    pub(crate) fn sync_ui_and_surface_with_zorder(&mut self) { self.sync_all_monitor_surfaces(true); }
    pub fn is_dev_mode(&self) -> bool { self.dev_mode }
    pub fn set_dev_mode(&mut self, dev: bool, runtime: &ShellRuntime) {
        self.dev_mode = dev;
        if let Some(h) = &self.runtime_handle { h.send(WidgetCommand::SetDevMode(dev)); }
        self.sync_runtime_summary(runtime); self.sync_ui_and_surface();
    }
    pub fn set_aod_mode(&mut self, aod: bool, runtime: &ShellRuntime) {
        self.layout.aod_mode = aod; self.persist_layout(); self.sync_runtime_summary(runtime); self.sync_ui_and_surface();
    }
    pub fn shutdown(&mut self) { self.flush_pending_note_save(); if let Some(h) = self.runtime_handle.take() { h.shutdown(); } self.hide_all_surface_targets(); }

    pub(crate) fn seed_virtual_desktop(&mut self, dev_mode: bool, handle: AppHandle<DesktopWidgetsState>, runtime: &ShellRuntime) {
        let locale = runtime.locale();
        let (cards, accessories) = std::thread::Builder::new().name("widget-virtual-desktop-seed".into()).stack_size(8 * 1024 * 1024)
            .spawn(move || (super::window_wire::build_scene_cards_on_worker(dev_mode, locale), super::window_wire::build_scene_accessory_items_on_worker(locale)))
            .ok().and_then(|jh| jh.join().ok()).unwrap_or_default();
        (self.locale, self.desktop_focused, self.cards, self.accessory_items) = (locale, true, cards, accessories);
        self.set_app_handle(handle); self.sync_runtime_summary(runtime);
        let now_unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1_796_902_060, |d| d.as_secs() as i64);
        let notif = |id, group: &str, app_id: &str, app_name: &str, title: &str, body: &str, icon: &str, dt| crate::os_services::SystemNotificationItem {
            id, group_key: group.into(), app_id: app_id.into(), parent_id: None, app_name: app_name.into(), attribution: String::new(),
            title: title.into(), body: body.into(), launch_arg: String::new(), activation_type: "foreground".into(), logo_override_path: None,
            icon_key: icon.into(), icon_rgba: None, creation_filetime: 0, timestamp_unix_secs: now_unix.saturating_sub(dt),
        };
        *runtime.last_notifications.write().unwrap_or_else(|e| e.into_inner()) = crate::os_services::SystemNotificationsSnapshot {
            source: crate::os_services::NotificationDataSource::WinRtListener,
            items: vec![
                notif(101, "electron.app.antigravity", "electron.app.Antigravity", "Antigravity", "Desktop Widgets 引擎就绪", "11 款内置 `.rn` 沙盒小组件与智能叠放已激活。", "app:electron.app.antigravity", 300),
                notif(102, "app.windowsex.release", "app.WindowsEx.Release", "WindowsEx", "单文件内嵌部署 v0.1.5", "已启用 tray_tap.dll 编译期内嵌与 Stage Manager 3D 过渡。", "app:app.windowsex.release", 1500),
            ],
        };
    }
}

pub(crate) fn localized_widget_display_name(widget_id: &str, manifest_name: Option<&str>, locale: shell_ui::UiLocale) -> String {
    if let Some((name, _)) = shell_widgets::localize_builtin_widget_meta(widget_id, locale.code()) { return name.into(); }
    manifest_name.filter(|s| !s.trim().is_empty()).map_or_else(|| widget_id.into(), str::to_string)
}

pub(crate) fn default_item_view_with_locale(instance_id: u64, widget_id: &str, locale: shell_ui::UiLocale) -> DesktopWidgetItemView {
    let fallback: String = widget_id.split(['_', '-']).filter(|p| !p.is_empty()).map(|p| {
        let mut ch = p.chars(); ch.next().map_or_else(String::new, |c| format!("{}{}", c.to_ascii_uppercase(), ch.as_str()))
    }).collect::<Vec<_>>().join(" ");
    DesktopWidgetItemView {
        instance_id, widget_id: widget_id.into(),
        display_name: localized_widget_display_name(widget_id, (!fallback.is_empty()).then_some(fallback.as_str()), locale),
        enabled: true, tree: None, health: WidgetHealthState::Ok { render_us: 0 }, ui_issues: Vec::new(),
    }
}

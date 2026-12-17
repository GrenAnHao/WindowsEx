//! Per-monitor desktop widget surface registry and unified `DesktopWidgetsState` sync.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rune::AppHandle;
use shell_compositor::{DesktopWidgetsSurfaceController, DesktopWidgetsSurfaceTarget, DesktopWidgetsSurfaceWakeHandle, RectPx};
use shell_ui::widget_renderer::{DesktopWidgetCardView, DesktopWidgetsState, ExternalWidgetDragPreview};
use shell_widgets::WidgetCommand;
use shell_win32::{DisplayDescriptor, MonitorMetrics};

use crate::state::ShellRuntime;

use super::controller::DesktopWidgetsController;
use super::layout_store::{PersistedWidgetCard, monitor_key_for_descriptor, reconcile_layout_cards_where, resolve_monitor_id_for_card_key};

#[derive(Clone)]
pub struct SecondaryWidgetSurfaceEntry {
    pub monitor_id: isize, pub descriptor: DisplayDescriptor, pub monitor_key: String,
    pub work_area_dip: [f32; 4], pub work_area_origin_px: (i32, i32), pub dpi_scale: f32,
    pub app_handle: AppHandle<DesktopWidgetsState>, pub surface_wake: DesktopWidgetsSurfaceWakeHandle,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WidgetMonitorTarget {
    pub monitor_id: isize, pub is_primary: bool, pub monitor_key: Option<String>,
    pub work_area_dip: [f32; 4], pub work_area_origin_px: (i32, i32), pub dpi_scale: f32,
}

pub(crate) fn secondary_monitor_work_area(desc: &DisplayDescriptor) -> ([f32; 4], (i32, i32), (u32, u32), f32) {
    let scale = desc.metrics.scale.max(0.5);
    let origin_px = desc.metrics.origin_phys;
    let size_px = (
        desc.metrics.size_phys.0.max(1) as u32,
        desc.metrics.size_phys.1.max(1) as u32,
    );
    (
        [
            0.0,
            0.0,
            (size_px.0 as f32 / scale).max(180.0),
            (size_px.1 as f32 / scale).max(180.0),
        ],
        origin_px,
        size_px,
        scale,
    )
}

fn squared_distance_to_rect(px: i32, py: i32, ox: i32, oy: i32, w: i32, h: i32) -> i64 {
    let axis = |p: i32, a: i32, len: i32| if p < a { (a - p) as i64 } else if p >= a + len.max(1) { (p - (a + len.max(1)) + 1) as i64 } else { 0 };
    let (dx, dy) = (axis(px, ox, w), axis(py, oy, h));
    dx * dx + dy * dy
}

fn hit_rects_for(cards: &[DesktopWidgetCardView]) -> Vec<[f32; 4]> {
    cards.iter().map(|c| { let (w, h) = c.size.dimensions_dip(); [c.x_dip, c.y_dip, w, h] }).collect()
}

struct MonitorSurfaceRef<'a> {
    monitor_id: isize, work_area_dip: [f32; 4], rect_px: RectPx,
    app_handle: Option<&'a AppHandle<DesktopWidgetsState>>, surface_wake: &'a DesktopWidgetsSurfaceWakeHandle,
}

impl DesktopWidgetsController {
    pub(crate) fn install_surface_into_slot(
        hwnd: isize, runtime: &Arc<ShellRuntime>, surface_slot: &Arc<Mutex<Option<DesktopWidgetsSurfaceController>>>, wake: &DesktopWidgetsSurfaceWakeHandle,
    ) -> shell_compositor::Result<()> {
        let (slot_sync, wake_sync) = (Arc::clone(surface_slot), wake.clone());
        let on_sync: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            let _stage = crate::watchdog::enter_ui_stage(crate::watchdog::UiStage::WindowLifecycle);
            let (target, zorder_dirty) = wake_sync.take_pending();
            if target.is_none() && !zorder_dirty { return; }
            match slot_sync.try_lock() {
                Ok(mut guard) => if let Some(s) = guard.as_mut() { let _ = s.apply_pending_on_ui_thread(target, zorder_dirty); },
                Err(_) => wake_sync.requeue_pending(target, zorder_dirty),
            }
        });
        let (rt_dpi, wake_dpi) = (Arc::clone(runtime), wake.clone());
        let on_display: Arc<dyn Fn(f32) + Send + Sync> = Arc::new(move |_| { rt_dpi.mark_display_dirty(); wake_dpi.request_zorder_reanchor(); });
        let mut surf = DesktopWidgetsSurfaceController::attach(hwnd, wake.clone(), on_sync, Some(on_display))?;
        if let Some(style) = runtime.resolved_backdrop_style(shell_compositor::BackdropStyle::clear_glass()) { surf.set_backdrop_style(style); }
        if let Ok(mut guard) = surface_slot.lock() { *guard = Some(surf); }
        Ok(())
    }

    pub(crate) fn attach_surface_controller_common(
        hwnd: isize, runtime: &Arc<ShellRuntime>, surface_slot: &Arc<Mutex<Option<DesktopWidgetsSurfaceController>>>, wake: &DesktopWidgetsSurfaceWakeHandle,
    ) -> shell_compositor::Result<()> {
        Self::install_surface_into_slot(hwnd, runtime, surface_slot, wake)
    }

    pub(crate) fn hide_all_surface_targets(&self) {
        for s in self.all_surface_refs() {
            s.surface_wake.publish_target(DesktopWidgetsSurfaceTarget {
                visible: false, rect_px: s.rect_px, hit_rects_dip: Vec::new(), reduce_transparency: self.reduce_transparency, force_zorder_check: false,
            });
        }
    }

    fn all_surface_refs(&self) -> Vec<MonitorSurfaceRef<'_>> {
        let mut out = Vec::with_capacity(1 + self.secondary_surfaces.len());
        out.push(MonitorSurfaceRef {
            monitor_id: self.primary_monitor_id, work_area_dip: self.work_area_dip,
            rect_px: self.work_area_window_rect_px(), app_handle: self.app_handle.as_ref(), surface_wake: &self.surface_wake,
        });
        for (&id, sec) in &self.secondary_surfaces {
            let (w, h) = ((sec.work_area_dip[2] * sec.dpi_scale).round().max(1.0) as i32, (sec.work_area_dip[3] * sec.dpi_scale).round().max(1.0) as i32);
            out.push(MonitorSurfaceRef {
                monitor_id: id, work_area_dip: sec.work_area_dip,
                rect_px: RectPx::new(sec.work_area_origin_px.0, sec.work_area_origin_px.1, sec.work_area_origin_px.0 + w, sec.work_area_origin_px.1 + h),
                app_handle: Some(&sec.app_handle), surface_wake: &sec.surface_wake,
            });
        }
        out
    }

    pub fn primary_display_descriptor(&self) -> DisplayDescriptor {
        let scale = self.dpi_scale.max(0.5);
        let ((w_px, h_px), (ox, oy)) = (((self.work_area_dip[2] * scale).round().max(1.0) as i32, (self.work_area_dip[3] * scale).round().max(1.0) as i32), self.work_area_origin_px);
        DisplayDescriptor {
            hmonitor: self.primary_monitor_id, is_primary: true,
            metrics: MonitorMetrics { origin_phys: (ox, oy), size_phys: (w_px, h_px), work_rect_px: (ox, oy, ox + w_px, oy + h_px), dpi: (scale * 96.0).round() as u32, scale, size_dip: (self.work_area_dip[2], self.work_area_dip[3]) },
        }
    }

    pub fn active_displays(&self) -> Vec<DisplayDescriptor> {
        std::iter::once(self.primary_display_descriptor()).chain(self.secondary_surfaces.values().map(|s| s.descriptor)).collect()
    }

    pub fn primary_monitor_target(&self) -> WidgetMonitorTarget {
        WidgetMonitorTarget { monitor_id: self.primary_monitor_id, is_primary: true, monitor_key: None, work_area_dip: self.work_area_dip, work_area_origin_px: self.work_area_origin_px, dpi_scale: self.dpi_scale.max(0.5) }
    }

    pub fn monitor_target_for_id(&self, monitor_id: Option<isize>) -> WidgetMonitorTarget {
        if let Some(id) = monitor_id.filter(|&id| id != 0 && id != self.primary_monitor_id) && let Some(sec) = self.secondary_surfaces.get(&id) {
            return WidgetMonitorTarget { monitor_id: sec.monitor_id, is_primary: false, monitor_key: Some(sec.monitor_key.clone()), work_area_dip: sec.work_area_dip, work_area_origin_px: sec.work_area_origin_px, dpi_scale: sec.dpi_scale.max(0.5) };
        }
        self.primary_monitor_target()
    }

    pub fn monitor_target_from_descriptor(&self, desc: &DisplayDescriptor) -> WidgetMonitorTarget {
        if desc.is_primary || desc.hmonitor == self.primary_monitor_id {
            return self.primary_monitor_target();
        }
        if let Some(sec) = self.secondary_surfaces.get(&desc.hmonitor) {
            return WidgetMonitorTarget {
                monitor_id: sec.monitor_id,
                is_primary: false,
                monitor_key: Some(sec.monitor_key.clone()),
                work_area_dip: sec.work_area_dip,
                work_area_origin_px: sec.work_area_origin_px,
                dpi_scale: sec.dpi_scale.max(0.5),
            };
        }
        let (work_area_dip, origin_px, _, scale) = secondary_monitor_work_area(desc);
        WidgetMonitorTarget {
            monitor_id: desc.hmonitor,
            is_primary: false,
            monitor_key: monitor_key_for_descriptor(desc),
            work_area_dip,
            work_area_origin_px: origin_px,
            dpi_scale: scale,
        }
    }

    /// Returns `true` when `monitor_id` is a non-primary display that requires its own live
    /// desktop-widgets SwapChain/DComp surface (either it owns persisted widget cards while widgets
    /// are shown, or it is currently hosting an external drag preview).
    pub fn secondary_monitor_needs_widget_surface(
        &self,
        monitor_id: isize,
        displays: &[DisplayDescriptor],
    ) -> bool {
        if monitor_id == 0 || monitor_id == self.primary_monitor_id {
            return false;
        }
        if self.active_preview_monitor_id == Some(monitor_id) {
            return true;
        }
        self.layout.show_desktop_widgets
            && self.layout.cards.iter().any(|p| {
                resolve_monitor_id_for_card_key(
                    p.monitor_key.as_deref(),
                    displays,
                    self.primary_monitor_id,
                ) == Some(monitor_id)
            })
    }

    /// Returns the subset of non-primary monitors in `displays` that require an active secondary
    /// desktop-widgets surface.
    pub fn secondary_monitors_needing_surfaces(&self, displays: &[DisplayDescriptor]) -> HashSet<isize> {
        displays
            .iter()
            .filter(|d| !d.is_primary && self.secondary_monitor_needs_widget_surface(d.hmonitor, displays))
            .map(|d| d.hmonitor)
            .collect()
    }

    /// Schedules an immediate multi-monitor reconcile if the set of secondary monitors needing a
    /// live desktop-widgets SwapChain differs from currently spawned `secondary_surfaces`.
    pub(crate) fn reconcile_secondary_surfaces_if_needed(&self, runtime: &ShellRuntime) {
        let topo = runtime.current_monitor_topology();
        let displays = topo.monitors();
        if displays.len() <= 1 && self.secondary_surfaces.is_empty() {
            return;
        }
        let needed = self.secondary_monitors_needing_surfaces(displays);
        let changed = needed.len() != self.secondary_surfaces.len()
            || needed.iter().any(|id| !self.secondary_surfaces.contains_key(id));
        if changed {
            runtime.schedule_multi_monitor_reconcile_immediate();
        }
    }

    pub fn monitor_target_at_screen_px(&self, sx: i32, sy: i32, runtime: &ShellRuntime) -> WidgetMonitorTarget {
        let topo = runtime.current_monitor_topology();
        if let Some(desc) = topo.monitor_at_point(sx, sy) {
            return self.monitor_target_from_descriptor(desc);
        }
        if let Some(best) = topo.monitors().iter().min_by_key(|d| {
            squared_distance_to_rect(
                sx,
                sy,
                d.metrics.origin_phys.0,
                d.metrics.origin_phys.1,
                d.metrics.size_phys.0,
                d.metrics.size_phys.1,
            )
        }) {
            return self.monitor_target_from_descriptor(best);
        }
        if let Some(best) = self.active_displays().into_iter().min_by_key(|d| {
            squared_distance_to_rect(
                sx,
                sy,
                d.metrics.origin_phys.0,
                d.metrics.origin_phys.1,
                d.metrics.size_phys.0,
                d.metrics.size_phys.1,
            )
        }) {
            return self.monitor_target_from_descriptor(&best);
        }
        self.primary_monitor_target()
    }

    pub fn card_monitor_id(&self, card_id: u64) -> Option<isize> {
        let p = self.layout.cards.iter().find(|c| c.card_id == card_id)?;
        resolve_monitor_id_for_card_key(p.monitor_key.as_deref(), &self.active_displays(), self.primary_monitor_id)
    }

    pub fn cards_for_monitor(&self, monitor_id: isize, displays: &[DisplayDescriptor]) -> Vec<DesktopWidgetCardView> {
        let map: HashMap<u64, &PersistedWidgetCard> = self.layout.cards.iter().map(|c| (c.card_id, c)).collect();
        self.cards.iter().filter(|v| map.get(&v.card_id).is_some_and(|p| resolve_monitor_id_for_card_key(p.monitor_key.as_deref(), displays, self.primary_monitor_id) == Some(monitor_id))).cloned().collect()
    }

    #[inline] pub(crate) fn is_monitor_occluded(&self, monitor_id: isize) -> bool { self.screenshot_yield_active || self.occluded_monitors.contains(&monitor_id) }

    pub fn has_any_active_visible_cards(&self) -> bool {
        let d = self.active_displays();
        self.layout.cards.iter().any(|p| resolve_monitor_id_for_card_key(p.monitor_key.as_deref(), &d, self.primary_monitor_id).is_some())
    }

    pub fn has_any_unoccluded_visible_cards(&self) -> bool {
        if self.screenshot_yield_active { return false; }
        let d = self.active_displays();
        self.layout.cards.iter().any(|p| resolve_monitor_id_for_card_key(p.monitor_key.as_deref(), &d, self.primary_monitor_id).is_some_and(|m| !self.is_monitor_occluded(m)))
    }

    pub(crate) fn apply_ecology_visibility_state(&mut self, occluded_monitors: HashSet<isize>, screenshot_yield: bool, desktop_focused: bool) {
        let (prev_yield, prev_occ, prev_foc) = (self.screenshot_yield_active, std::mem::replace(&mut self.occluded_monitors, occluded_monitors), self.desktop_focused);
        (self.screenshot_yield_active, self.desktop_focused) = (screenshot_yield, desktop_focused);
        let (focus_changed, ecology_changed) = (prev_foc != desktop_focused, prev_yield != screenshot_yield || prev_occ != self.occluded_monitors);
        if !focus_changed && !ecology_changed { return; }
        let policy = self.layout.appearance_policy;
        for s in self.all_surface_refs() {
            let (was_occ, now_occ) = (prev_yield || prev_occ.contains(&s.monitor_id), self.is_monitor_occluded(s.monitor_id));
            if (was_occ != now_occ || focus_changed) && let Some(app) = s.app_handle {
                app.update_if(move |st, tx| {
                    let occ_changed = st.set_surface_occluded(now_occ);
                    let focus_dirty = st.desktop_focused != desktop_focused || st.appearance_policy != policy;
                    (st.desktop_focused, st.appearance_policy) = (desktop_focused, policy);
                    if !now_occ && (occ_changed || focus_dirty) { tx.wake_after(Duration::ZERO); true } else { false }
                });
            }
        }
        self.sync_active_worker_instances(self.last_nc_open_for_worker);
    }

    pub fn set_primary_monitor_id(&mut self, monitor_id: isize) {
        if monitor_id == 0 || self.primary_monitor_id == monitor_id { return; }
        let old = std::mem::replace(&mut self.primary_monitor_id, monitor_id);
        if self.last_active_widget_monitor_id == old || self.last_active_widget_monitor_id == 0 { self.last_active_widget_monitor_id = monitor_id; }
        if self.active_preview_monitor_id == Some(old) { self.active_preview_monitor_id = Some(monitor_id); }
    }

    pub fn register_secondary_surface(&mut self, entry: SecondaryWidgetSurfaceEntry) {
        let (mon_id, work_area) = (entry.monitor_id, entry.work_area_dip);
        self.secondary_surfaces.insert(mon_id, entry);
        let (displays, primary_id) = (self.active_displays(), self.primary_monitor_id);
        if reconcile_layout_cards_where(&mut self.layout, |c| resolve_monitor_id_for_card_key(c.monitor_key.as_deref(), &displays, primary_id) == Some(mon_id), None, work_area, false) {
            self.rebuild_views_from_layout(); self.persist_layout();
        }
        self.sync_ui_and_surface_with_zorder();
    }

    pub fn update_secondary_surface_geometry(&mut self, monitor_id: isize, desc: DisplayDescriptor, work_area_dip: [f32; 4], origin_px: (i32, i32), dpi_scale: f32) {
        let (prev_work, old_key) = self.secondary_surfaces.get(&monitor_id).map(|s| (s.work_area_dip, s.monitor_key.clone())).unzip();
        let new_key = monitor_key_for_descriptor(&desc).unwrap_or_default();
        if let Some(sec) = self.secondary_surfaces.get_mut(&monitor_id) {
            (sec.descriptor, sec.monitor_key, sec.work_area_dip, sec.work_area_origin_px, sec.dpi_scale) = (desc, new_key.clone(), work_area_dip, origin_px, dpi_scale.max(0.5));
        }
        let mut key_updated = false;
        if let Some(prev_k) = old_key && prev_k != new_key && !new_key.is_empty() {
            for card in &mut self.layout.cards { if card.monitor_key.as_deref() == Some(prev_k.as_str()) { card.monitor_key = Some(new_key.clone()); key_updated = true; } }
        }
        let (displays, primary_id) = (self.active_displays(), self.primary_monitor_id);
        let pos_updated = reconcile_layout_cards_where(&mut self.layout, |c| resolve_monitor_id_for_card_key(c.monitor_key.as_deref(), &displays, primary_id) == Some(monitor_id), prev_work, work_area_dip, false);
        if pos_updated { self.rebuild_views_from_layout(); }
        if key_updated || pos_updated { self.persist_layout(); }
        self.sync_ui_and_surface_with_zorder();
    }

    pub fn unregister_secondary_surface(&mut self, monitor_id: isize) {
        self.secondary_surfaces.remove(&monitor_id);
        if self.active_preview_monitor_id == Some(monitor_id) { self.active_preview_monitor_id = None; }
        if self.last_active_widget_monitor_id == monitor_id { self.last_active_widget_monitor_id = self.primary_monitor_id; }
        self.sync_ui_and_surface();
    }

    pub fn set_active_external_preview(&mut self, target_monitor_id: Option<isize>, preview: Option<ExternalWidgetDragPreview>) {
        let next_mon = preview.as_ref().and(target_monitor_id.filter(|&id| id != 0));
        let prev_mon = std::mem::replace(&mut self.active_preview_monitor_id, next_mon);
        for s in self.all_surface_refs() {
            if let Some(app) = s.app_handle {
                let p_for = if next_mon == Some(s.monitor_id) { preview.clone() } else { None };
                app.update_if(move |st, tx| if st.external_drag_preview != p_for { st.external_drag_preview = p_for; tx.wake_after(Duration::ZERO); true } else { false });
            }
        }
        if prev_mon != next_mon { self.publish_all_surface_targets(false); }
    }

    pub(crate) fn broadcast_decoded_photo(&self, path: String, width: u32, height: u32, rgba: Vec<u8>) {
        for s in self.all_surface_refs() {
            if let Some(app) = s.app_handle {
                let (p, buf) = (path.clone(), rgba.clone());
                app.update(move |st, tx| { st.set_photo_rgba(p, width, height, buf); tx.wake_after(Duration::ZERO); });
            }
        }
    }

    pub(crate) fn broadcast_media_artwork(&self, artwork: Option<(u32, u32, Vec<u8>)>) {
        if let Some((w, h, rgba)) = artwork { self.broadcast_decoded_photo(shell_widget_ir::MEDIA_ARTWORK_PHOTO_KEY.into(), w, h, rgba); return; }
        for s in self.all_surface_refs() {
            if let Some(app) = s.app_handle { app.update(|st, tx| { st.remove_photo_rgba(shell_widget_ir::MEDIA_ARTWORK_PHOTO_KEY); tx.wake_after(Duration::ZERO); }); }
        }
    }

    fn sync_surface_ref(&self, s: &MonitorSurfaceRef<'_>, displays: &[DisplayDescriptor], publish_target: bool, force_zorder: bool) {
        let show = self.layout.show_desktop_widgets;
        let cards = if show { self.cards_for_monitor(s.monitor_id, displays) } else { Vec::new() };
        let hits = if publish_target { hit_rects_for(&cards) } else { Vec::new() };
        let occluded = self.is_monitor_occluded(s.monitor_id);
        let (policy, dark, rt_trans, r_motion, focused, dev, wire, locale, aod, utc_off, work_area) = (
            self.layout.appearance_policy, self.dark, self.reduce_transparency, self.reduce_motion, self.desktop_focused,
            self.dev_mode, self.wireframe_on, self.locale, self.layout.aod_mode, shell_win32::local_utc_offset_secs(), s.work_area_dip,
        );
        if let Some(app) = s.app_handle {
            app.update(move |st, tx| {
                (st.reduce_motion, st.local_utc_offset_secs, st.clock_live_enabled, st.locale) = (r_motion, utc_off, true, locale);
                st.set_surface_occluded(occluded); st.sync_cards_preserving_motion(cards);
                (st.appearance_policy, st.dark, st.reduce_transparency, st.desktop_focused, st.dev_mode, st.wireframe_on, st.work_area, st.aod_mode) =
                    (policy, dark, rt_trans, focused, dev, wire, work_area, aod);
                if !occluded { tx.wake_after(Duration::ZERO); }
            });
        }
        if publish_target {
            s.surface_wake.publish_target(DesktopWidgetsSurfaceTarget {
                visible: (show && !hits.is_empty()) || self.active_preview_monitor_id == Some(s.monitor_id),
                rect_px: s.rect_px, hit_rects_dip: hits, reduce_transparency: rt_trans, force_zorder_check: force_zorder,
            });
        }
    }

    pub(crate) fn sync_all_monitor_surfaces(&mut self, force_zorder_check: bool) {
        let displays = self.active_displays();
        for s in self.all_surface_refs() { self.sync_surface_ref(&s, &displays, true, force_zorder_check); }
        self.sync_active_worker_instances(self.last_nc_open_for_worker);
    }

    pub(crate) fn sync_single_monitor_surface(&mut self, monitor_id: isize) {
        let displays = self.active_displays();
        let target_id = if self.secondary_surfaces.contains_key(&monitor_id) { monitor_id } else { self.primary_monitor_id };
        if let Some(s) = self.all_surface_refs().into_iter().find(|s| s.monitor_id == target_id) { self.sync_surface_ref(&s, &displays, true, false); }
    }

    pub(crate) fn sync_active_worker_instances(&mut self, nc_open: bool) {
        self.last_nc_open_for_worker = nc_open;
        let Some(handle) = &self.runtime_handle else { return; };
        let mut active = HashSet::new();
        if self.layout.show_desktop_widgets {
            let displays = self.active_displays();
            for pcard in &self.layout.cards {
                let Some(mon_id) = resolve_monitor_id_for_card_key(pcard.monitor_key.as_deref(), &displays, self.primary_monitor_id) else { continue; };
                if self.is_monitor_occluded(mon_id) || pcard.entries.is_empty() { continue; }
                if pcard.smart_rotate_enabled && pcard.entries.len() > 1 {
                    let prev_len = active.len();
                    active.extend(pcard.entries.iter().filter(|e| e.enabled).map(|e| e.instance_id));
                    if active.len() == prev_len && let Some(first) = pcard.entries.first() { active.insert(first.instance_id); }
                } else if let Some(entry) = pcard.effective_active_entry() {
                    active.insert(entry.instance_id);
                }
            }
        }
        if nc_open { active.extend(self.layout.accessory_slots.iter().map(|acc| acc.instance_id)); }
        if active != self.last_active_worker_instances {
            self.last_active_worker_instances = active.clone();
            handle.send(WidgetCommand::SetActiveInstances(active));
        }
    }

    pub(crate) fn publish_all_surface_targets(&self, force_zorder_check: bool) {
        let (displays, show, rt_trans) = (self.active_displays(), self.layout.show_desktop_widgets, self.reduce_transparency);
        for s in self.all_surface_refs() {
            let hits = if show { hit_rects_for(&self.cards_for_monitor(s.monitor_id, &displays)) } else { Vec::new() };
            s.surface_wake.publish_target(DesktopWidgetsSurfaceTarget {
                visible: (show && !hits.is_empty()) || self.active_preview_monitor_id == Some(s.monitor_id),
                rect_px: s.rect_px, hit_rects_dip: hits, reduce_transparency: rt_trans, force_zorder_check,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widgets::layout_store::{PersistedWidgetCard, PersistedWidgetItem};
    use shell_widget_ir::WidgetSize;

    #[test]
    fn secondary_widget_surfaces_stay_idle_until_card_or_preview_targets_display() {
        let (rt, _w1, _w2, _w3, cleanup) =
            crate::state::tests::make_test_headless_runtime("widgets_lazy_surfaces");
        let displays = vec![
            DisplayDescriptor {
                hmonitor: 10,
                is_primary: true,
                metrics: MonitorMetrics::from_raw(0, 0, 1920, 1080, 96),
            },
            DisplayDescriptor {
                hmonitor: 20,
                is_primary: false,
                metrics: MonitorMetrics::from_raw(1920, 0, 4480, 1440, 144),
            },
        ];
        rt.refresh_monitor_topology(displays.clone());

        let mut ctrl = DesktopWidgetsController::new(
            true,
            false,
            [0.0, 0.0, 1920.0, 1080.0],
            (0, 0),
            1.0,
            true,
            false,
        );
        ctrl.set_primary_monitor_id(10);
        assert!(ctrl.secondary_monitors_needing_surfaces(&displays).is_empty());

        // Even before a secondary widget SwapChain exists, screen points on monitor 20 resolve cleanly.
        let target = ctrl.monitor_target_at_screen_px(2100, 300, &rt);
        assert_eq!(target.monitor_id, 20);
        assert!(!target.is_primary);
        assert!((target.dpi_scale - 1.5).abs() < 1e-4);
        assert!(target.monitor_key.is_some());

        // Drag preview hovering onto monitor 20 activates demand for that monitor's surface.
        ctrl.set_active_external_preview(
            Some(20),
            Some(ExternalWidgetDragPreview {
                widget_id: "clock_calendar".into(),
                display_name: "Clock".into(),
                size: WidgetSize::Small,
                tree: None,
                live_x: 100.0,
                live_y: 100.0,
                snapped_x: 96.0,
                snapped_y: 96.0,
                merge_target_card_id: None,
            }),
        );
        assert!(ctrl.secondary_monitors_needing_surfaces(&displays).contains(&20));

        // Clearing preview returns secondary surface demand to empty.
        ctrl.set_active_external_preview(None, None);
        assert!(ctrl.secondary_monitors_needing_surfaces(&displays).is_empty());

        // Placing a persisted card on monitor 20 activates surface demand while desktop widgets are visible.
        ctrl.layout.show_desktop_widgets = true;
        ctrl.layout.cards.push(PersistedWidgetCard {
            card_id: 901,
            x_dip: 40.0,
            y_dip: 48.0,
            size: WidgetSize::Small,
            monitor_key: target.monitor_key.clone(),
            mode_override: None,
            smart_rotate_enabled: false,
            active_index: 0,
            entries: vec![PersistedWidgetItem {
                instance_id: 901,
                widget_id: "clock_calendar".into(),
                enabled: true,
                settings: std::collections::BTreeMap::new(),
            }],
        });
        assert_eq!(
            ctrl.secondary_monitors_needing_surfaces(&displays),
            HashSet::from([20])
        );

        ctrl.layout.show_desktop_widgets = false;
        assert!(ctrl.secondary_monitors_needing_surfaces(&displays).is_empty());

        for p in cleanup {
            let _ = std::fs::remove_file(p);
        }
    }
}

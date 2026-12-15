//! Per-monitor desktop widget surface registry, monitor-scoped card filtering, external preview
//! target visibility, and multi-monitor `DesktopWidgetsState` / `DesktopWidgetsSurfaceTarget` sync.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use rune::AppHandle;
use shell_compositor::{DesktopWidgetsSurfaceTarget, DesktopWidgetsSurfaceWakeHandle, RectPx};
use shell_ui::widget_renderer::{
    DesktopWidgetCardView, DesktopWidgetsState, ExternalWidgetDragPreview,
};
use shell_widgets::WidgetCommand;
use shell_win32::{DisplayDescriptor, MonitorMetrics};

use crate::state::ShellRuntime;

use super::controller::DesktopWidgetsController;
use super::layout_store::{
    PersistedWidgetCard, monitor_key_for_descriptor, reconcile_layout_cards_where,
    resolve_monitor_id_for_card_key,
};

/// Live per-display surface handles for one non-primary monitor's `desktop_widgets` GPU overlay.
#[derive(Clone)]
pub struct SecondaryWidgetSurfaceEntry {
    pub monitor_id: isize,
    pub descriptor: DisplayDescriptor,
    pub monitor_key: String,
    pub work_area_dip: [f32; 4],
    pub work_area_origin_px: (i32, i32),
    pub dpi_scale: f32,
    pub app_handle: AppHandle<DesktopWidgetsState>,
    pub surface_wake: DesktopWidgetsSurfaceWakeHandle,
}

/// Geometry and persistence affinity descriptor for whichever monitor (primary or secondary)
/// is targeted by a menu action, gallery mount, card resize, or cross-monitor drag.
#[derive(Clone, Debug, PartialEq)]
pub struct WidgetMonitorTarget {
    pub monitor_id: isize,
    pub is_primary: bool,
    pub monitor_key: Option<String>,
    pub work_area_dip: [f32; 4],
    pub work_area_origin_px: (i32, i32),
    pub dpi_scale: f32,
}

impl WidgetMonitorTarget {
    pub fn window_rect_px(&self) -> RectPx {
        let w = (self.work_area_dip[2] * self.dpi_scale).round().max(1.0) as i32;
        let h = (self.work_area_dip[3] * self.dpi_scale).round().max(1.0) as i32;
        RectPx::new(
            self.work_area_origin_px.0,
            self.work_area_origin_px.1,
            self.work_area_origin_px.0 + w,
            self.work_area_origin_px.1 + h,
        )
    }
}

fn squared_distance_to_rect(px: i32, py: i32, ox: i32, oy: i32, w: i32, h: i32) -> i64 {
    let rx1 = ox;
    let ry1 = oy;
    let rx2 = ox + w.max(1);
    let ry2 = oy + h.max(1);
    let dx = if px < rx1 {
        (rx1 - px) as i64
    } else if px >= rx2 {
        (px - rx2 + 1) as i64
    } else {
        0
    };
    let dy = if py < ry1 {
        (ry1 - py) as i64
    } else if py >= ry2 {
        (py - ry2 + 1) as i64
    } else {
        0
    };
    dx * dx + dy * dy
}

fn compute_hit_rects_for_cards(cards: &[DesktopWidgetCardView]) -> Vec<[f32; 4]> {
    cards
        .iter()
        .map(|c| {
            let (w, h) = c.size.dimensions_dip();
            [c.x_dip, c.y_dip, w, h]
        })
        .collect()
}

impl DesktopWidgetsController {
    /// Synthesizes the [`DisplayDescriptor`] for the primary display from live controller geometry.
    pub fn primary_display_descriptor(&self) -> DisplayDescriptor {
        let scale = self.dpi_scale.max(0.5);
        let w_px = (self.work_area_dip[2] * scale).round().max(1.0) as i32;
        let h_px = (self.work_area_dip[3] * scale).round().max(1.0) as i32;
        let ox = self.work_area_origin_px.0;
        let oy = self.work_area_origin_px.1;
        DisplayDescriptor {
            hmonitor: self.primary_monitor_id,
            is_primary: true,
            metrics: MonitorMetrics {
                origin_phys: (ox, oy),
                size_phys: (w_px, h_px),
                work_rect_px: (ox, oy, ox + w_px, oy + h_px),
                dpi: (scale * 96.0).round() as u32,
                scale,
                size_dip: (self.work_area_dip[2], self.work_area_dip[3]),
            },
        }
    }

    /// Returns all currently mounted widget displays (primary + active secondary surfaces).
    pub fn active_displays(&self) -> Vec<DisplayDescriptor> {
        let mut out = Vec::with_capacity(1 + self.secondary_surfaces.len());
        out.push(self.primary_display_descriptor());
        let mut sec_ids: Vec<isize> = self.secondary_surfaces.keys().copied().collect();
        sec_ids.sort_unstable();
        for id in sec_ids {
            if let Some(sec) = self.secondary_surfaces.get(&id) {
                out.push(sec.descriptor);
            }
        }
        out
    }

    /// Returns the primary monitor target snapshot.
    pub fn primary_monitor_target(&self) -> WidgetMonitorTarget {
        WidgetMonitorTarget {
            monitor_id: self.primary_monitor_id,
            is_primary: true,
            monitor_key: None,
            work_area_dip: self.work_area_dip,
            work_area_origin_px: self.work_area_origin_px,
            dpi_scale: self.dpi_scale.max(0.5),
        }
    }

    /// Resolves `monitor_id` to a mounted [`WidgetMonitorTarget`], falling back to primary.
    pub fn monitor_target_for_id(&self, monitor_id: Option<isize>) -> WidgetMonitorTarget {
        if let Some(id) = monitor_id
            && id != 0
            && id != self.primary_monitor_id
            && let Some(sec) = self.secondary_surfaces.get(&id)
        {
            return WidgetMonitorTarget {
                monitor_id: sec.monitor_id,
                is_primary: false,
                monitor_key: Some(sec.monitor_key.clone()),
                work_area_dip: sec.work_area_dip,
                work_area_origin_px: sec.work_area_origin_px,
                dpi_scale: sec.dpi_scale.max(0.5),
            };
        }
        self.primary_monitor_target()
    }

    /// Resolves whichever mounted widget display contains (or is closest to) virtual-screen `(sx, sy)`.
    pub fn monitor_target_at_screen_px(
        &self,
        sx: i32,
        sy: i32,
        runtime: &ShellRuntime,
    ) -> WidgetMonitorTarget {
        if !self.secondary_surfaces.is_empty() {
            let displays = self.active_displays();
            if let Some(best) = displays.iter().min_by_key(|d| {
                squared_distance_to_rect(
                    sx,
                    sy,
                    d.metrics.origin_phys.0,
                    d.metrics.origin_phys.1,
                    d.metrics.size_phys.0,
                    d.metrics.size_phys.1,
                )
            }) {
                return self.monitor_target_for_id(Some(best.hmonitor));
            }
        }
        let topo = runtime.current_monitor_topology();
        if let Some(desc) = topo.monitor_at_point(sx, sy) {
            return self.monitor_target_for_id(Some(desc.hmonitor));
        }
        self.primary_monitor_target()
    }

    /// Resolves which currently connected monitor (`Some(hmonitor)`) owns `card_id`, or `None`
    /// if `card_id` belongs to an unplugged secondary monitor.
    pub fn card_monitor_id(&self, card_id: u64) -> Option<isize> {
        let pcard = self.layout.cards.iter().find(|c| c.card_id == card_id)?;
        let displays = self.active_displays();
        resolve_monitor_id_for_card_key(
            pcard.monitor_key.as_deref(),
            &displays,
            self.primary_monitor_id,
        )
    }

    /// Filters hydrated `DesktopWidgetCardView`s belonging to `monitor_id`.
    pub fn cards_for_monitor(
        &self,
        monitor_id: isize,
        displays: &[DisplayDescriptor],
    ) -> Vec<DesktopWidgetCardView> {
        let card_map: HashMap<u64, &PersistedWidgetCard> =
            self.layout.cards.iter().map(|c| (c.card_id, c)).collect();
        self.cards
            .iter()
            .filter(|view| {
                card_map.get(&view.card_id).is_some_and(|pcard| {
                    resolve_monitor_id_for_card_key(
                        pcard.monitor_key.as_deref(),
                        displays,
                        self.primary_monitor_id,
                    ) == Some(monitor_id)
                })
            })
            .cloned()
            .collect()
    }

    /// Returns whether `monitor_id` is currently occluded by a fullscreen/maximized window or screenshot yield.
    #[inline]
    pub(crate) fn is_monitor_occluded(&self, monitor_id: isize) -> bool {
        self.screenshot_yield_active || self.occluded_monitors.contains(&monitor_id)
    }

    /// Returns `true` when at least one card is mounted on any currently connected display.
    pub fn has_any_active_visible_cards(&self) -> bool {
        let displays = self.active_displays();
        self.layout.cards.iter().any(|pcard| {
            resolve_monitor_id_for_card_key(
                pcard.monitor_key.as_deref(),
                &displays,
                self.primary_monitor_id,
            )
            .is_some()
        })
    }

    /// Returns `true` when at least one card sits on a connected AND unoccluded display.
    pub fn has_any_unoccluded_visible_cards(&self) -> bool {
        if self.screenshot_yield_active {
            return false;
        }
        let displays = self.active_displays();
        self.layout.cards.iter().any(|pcard| {
            resolve_monitor_id_for_card_key(
                pcard.monitor_key.as_deref(),
                &displays,
                self.primary_monitor_id,
            )
            .is_some_and(|mon_id| !self.is_monitor_occluded(mon_id))
        })
    }

    /// Applies updated per-monitor occlusion, screenshot yield, and desktop focus flags, waking only
    /// monitors that unocclude or change focus while keeping occluded monitors sleeping at 0 Hz.
    pub(crate) fn apply_ecology_visibility_state(
        &mut self,
        occluded_monitors: HashSet<isize>,
        screenshot_yield: bool,
        desktop_focused: bool,
    ) {
        let prev_yield = self.screenshot_yield_active;
        let prev_occluded = std::mem::replace(&mut self.occluded_monitors, occluded_monitors);
        let prev_focused = self.desktop_focused;
        self.screenshot_yield_active = screenshot_yield;
        self.desktop_focused = desktop_focused;
        let focus_changed = prev_focused != desktop_focused;
        let ecology_changed = prev_yield != screenshot_yield || prev_occluded != self.occluded_monitors;
        if !focus_changed && !ecology_changed {
            return;
        }

        let policy = self.layout.appearance_policy;
        let primary_was_occ = prev_yield || prev_occluded.contains(&self.primary_monitor_id);
        let primary_now_occ = self.is_monitor_occluded(self.primary_monitor_id);
        if (primary_was_occ != primary_now_occ || focus_changed)
            && let Some(handle) = &self.app_handle
        {
            handle.update_if(move |st, tx| {
                let occ_changed = st.set_surface_occluded(primary_now_occ);
                let focus_dirty = st.desktop_focused != desktop_focused || st.appearance_policy != policy;
                st.desktop_focused = desktop_focused;
                st.appearance_policy = policy;
                if !primary_now_occ && (occ_changed || focus_dirty) {
                    tx.wake_after(Duration::ZERO);
                    return true;
                }
                false
            });
        }

        for (&sec_id, sec) in &self.secondary_surfaces {
            let sec_was_occ = prev_yield || prev_occluded.contains(&sec_id);
            let sec_now_occ = self.is_monitor_occluded(sec_id);
            if sec_was_occ != sec_now_occ || focus_changed {
                sec.app_handle.update_if(move |st, tx| {
                    let occ_changed = st.set_surface_occluded(sec_now_occ);
                    let focus_dirty = st.desktop_focused != desktop_focused || st.appearance_policy != policy;
                    st.desktop_focused = desktop_focused;
                    st.appearance_policy = policy;
                    if !sec_now_occ && (occ_changed || focus_dirty) {
                        tx.wake_after(Duration::ZERO);
                        return true;
                    }
                    false
                });
            }
        }

        self.sync_active_worker_instances(self.last_nc_open_for_worker);
    }

    /// Updates the known primary `HMONITOR` handle when display topology refreshes.
    pub fn set_primary_monitor_id(&mut self, monitor_id: isize) {
        if monitor_id != 0 && self.primary_monitor_id != monitor_id {
            let old_primary = self.primary_monitor_id;
            self.primary_monitor_id = monitor_id;
            if self.last_active_widget_monitor_id == old_primary
                || self.last_active_widget_monitor_id == 0
            {
                self.last_active_widget_monitor_id = monitor_id;
            }
            if self.active_preview_monitor_id == Some(old_primary) {
                self.active_preview_monitor_id = Some(monitor_id);
            }
        }
    }

    /// Registers a newly spawned secondary monitor widget surface and reconciles any persisted
    /// cards assigned to that secondary monitor against its `work_area_dip`.
    pub fn register_secondary_surface(&mut self, entry: SecondaryWidgetSurfaceEntry) {
        let mon_id = entry.monitor_id;
        let work_area = entry.work_area_dip;
        self.secondary_surfaces.insert(mon_id, entry);
        let displays = self.active_displays();
        let primary_id = self.primary_monitor_id;
        if reconcile_layout_cards_where(
            &mut self.layout,
            |c| {
                resolve_monitor_id_for_card_key(c.monitor_key.as_deref(), &displays, primary_id)
                    == Some(mon_id)
            },
            None,
            work_area,
            false,
        ) {
            self.rebuild_views_from_layout();
            self.persist_layout();
        }
        self.sync_ui_and_surface_with_zorder();
    }

    /// Updates an existing secondary monitor surface after a resolution, origin, or DPI change.
    pub fn update_secondary_surface_geometry(
        &mut self,
        monitor_id: isize,
        desc: DisplayDescriptor,
        work_area_dip: [f32; 4],
        origin_px: (i32, i32),
        dpi_scale: f32,
    ) {
        let prev_work_area = self
            .secondary_surfaces
            .get(&monitor_id)
            .map(|s| s.work_area_dip);
        let new_key = monitor_key_for_descriptor(&desc).unwrap_or_default();
        let old_key = self
            .secondary_surfaces
            .get(&monitor_id)
            .map(|s| s.monitor_key.clone());
        if let Some(sec) = self.secondary_surfaces.get_mut(&monitor_id) {
            sec.descriptor = desc;
            sec.monitor_key = new_key.clone();
            sec.work_area_dip = work_area_dip;
            sec.work_area_origin_px = origin_px;
            sec.dpi_scale = dpi_scale.max(0.5);
        }
        let mut key_updated = false;
        if let Some(prev_k) = old_key
            && prev_k != new_key
            && !new_key.is_empty()
        {
            for card in &mut self.layout.cards {
                if card.monitor_key.as_deref() == Some(prev_k.as_str()) {
                    card.monitor_key = Some(new_key.clone());
                    key_updated = true;
                }
            }
        }
        let displays = self.active_displays();
        let primary_id = self.primary_monitor_id;
        let pos_updated = reconcile_layout_cards_where(
            &mut self.layout,
            |c| {
                resolve_monitor_id_for_card_key(c.monitor_key.as_deref(), &displays, primary_id)
                    == Some(monitor_id)
            },
            prev_work_area,
            work_area_dip,
            false,
        );
        if pos_updated {
            self.rebuild_views_from_layout();
        }
        if key_updated || pos_updated {
            self.persist_layout();
        }
        self.sync_ui_and_surface_with_zorder();
    }

    /// Unregisters an unplugged secondary monitor surface while keeping its persisted cards
    /// intact in `self.layout.cards` so re-plugging restores them automatically.
    pub fn unregister_secondary_surface(&mut self, monitor_id: isize) {
        self.secondary_surfaces.remove(&monitor_id);
        if self.active_preview_monitor_id == Some(monitor_id) {
            self.active_preview_monitor_id = None;
        }
        if self.last_active_widget_monitor_id == monitor_id {
            self.last_active_widget_monitor_id = self.primary_monitor_id;
        }
        self.sync_ui_and_surface();
    }

    /// Sets `external_drag_preview` on `target_monitor_id` (making even an empty target monitor
    /// visible immediately) while clearing `external_drag_preview` on all other monitors.
    pub fn set_active_external_preview(
        &mut self,
        target_monitor_id: Option<isize>,
        preview: Option<ExternalWidgetDragPreview>,
    ) {
        let resolved_target = target_monitor_id.map(|id| self.monitor_target_for_id(Some(id)).monitor_id);
        let next_preview_mon = if preview.is_some() {
            resolved_target
        } else {
            None
        };
        let prev_preview_mon = self.active_preview_monitor_id;
        self.active_preview_monitor_id = next_preview_mon;

        let primary_id = self.primary_monitor_id;
        if let Some(app) = &self.app_handle {
            let p_for_primary = if next_preview_mon == Some(primary_id) {
                preview.clone()
            } else {
                None
            };
            app.update_if(move |st, tx| {
                if st.external_drag_preview != p_for_primary {
                    st.external_drag_preview = p_for_primary;
                    tx.wake_after(Duration::ZERO);
                    true
                } else {
                    false
                }
            });
        }
        for (&sec_id, sec) in &self.secondary_surfaces {
            let p_for_sec = if next_preview_mon == Some(sec_id) {
                preview.clone()
            } else {
                None
            };
            sec.app_handle.update_if(move |st, tx| {
                if st.external_drag_preview != p_for_sec {
                    st.external_drag_preview = p_for_sec;
                    tx.wake_after(Duration::ZERO);
                    true
                } else {
                    false
                }
            });
        }

        if prev_preview_mon != next_preview_mon {
            self.publish_all_surface_targets(false);
        }
    }

    /// Broadcasts a decoded local photo RGBA texture to primary and all secondary widget surfaces.
    pub(crate) fn broadcast_decoded_photo(
        &self,
        path: String,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    ) {
        if let Some(app) = &self.app_handle {
            let p = path.clone();
            let buf = rgba.clone();
            app.update(move |st, tx| {
                st.set_photo_rgba(p, width, height, buf);
                tx.wake_after(Duration::ZERO);
            });
        }
        for sec in self.secondary_surfaces.values() {
            let p = path.clone();
            let buf = rgba.clone();
            sec.app_handle.update(move |st, tx| {
                st.set_photo_rgba(p, width, height, buf);
                tx.wake_after(Duration::ZERO);
            });
        }
    }

    /// Broadcasts or clears the live GSMTC album artwork texture across all widget surfaces.
    pub(crate) fn broadcast_media_artwork(&self, artwork: Option<(u32, u32, Vec<u8>)>) {
        if let Some((width, height, rgba)) = artwork {
            self.broadcast_decoded_photo(
                shell_widget_ir::MEDIA_ARTWORK_PHOTO_KEY.to_string(),
                width,
                height,
                rgba,
            );
            return;
        }
        if let Some(app) = &self.app_handle {
            app.update(|st, tx| {
                st.remove_photo_rgba(shell_widget_ir::MEDIA_ARTWORK_PHOTO_KEY);
                tx.wake_after(Duration::ZERO);
            });
        }
        for sec in self.secondary_surfaces.values() {
            sec.app_handle.update(|st, tx| {
                st.remove_photo_rgba(shell_widget_ir::MEDIA_ARTWORK_PHOTO_KEY);
                tx.wake_after(Duration::ZERO);
            });
        }
    }

    /// Publishes updated `DesktopWidgetsState` and Win32 `DesktopWidgetsSurfaceTarget` across
    /// primary and all connected secondary monitors.
    pub(crate) fn sync_all_monitor_surfaces(&mut self, force_zorder_check: bool) {
        let displays = self.active_displays();
        let show = self.layout.show_desktop_widgets;
        let policy = self.layout.appearance_policy;
        let dark = self.dark;
        let rt_trans = self.reduce_transparency;
        let r_motion = self.reduce_motion;
        let focused = self.desktop_focused;
        let dev = self.dev_mode;
        let wire = self.wireframe_on;
        let locale = self.locale;
        let aod = self.layout.aod_mode;
        let utc_off = shell_win32::local_utc_offset_secs();

        let primary_cards = if show {
            self.cards_for_monitor(self.primary_monitor_id, &displays)
        } else {
            Vec::new()
        };
        let primary_work_area = self.work_area_dip;
        let primary_occluded = self.is_monitor_occluded(self.primary_monitor_id);
        if let Some(handle) = &self.app_handle {
            handle.update(move |st, tx| {
                st.reduce_motion = r_motion;
                st.local_utc_offset_secs = utc_off;
                st.clock_live_enabled = true;
                st.locale = locale;
                st.set_surface_occluded(primary_occluded);
                st.sync_cards_preserving_motion(primary_cards);
                st.appearance_policy = policy;
                st.dark = dark;
                st.reduce_transparency = rt_trans;
                st.desktop_focused = focused;
                st.dev_mode = dev;
                st.wireframe_on = wire;
                st.work_area = primary_work_area;
                st.aod_mode = aod;
                if !primary_occluded {
                    tx.wake_after(Duration::ZERO);
                }
            });
        }

        let sec_ids: Vec<isize> = self.secondary_surfaces.keys().copied().collect();
        for sec_id in sec_ids {
            let sec_cards = if show {
                self.cards_for_monitor(sec_id, &displays)
            } else {
                Vec::new()
            };
            let sec_occluded = self.is_monitor_occluded(sec_id);
            if let Some(sec) = self.secondary_surfaces.get(&sec_id) {
                let sec_work_area = sec.work_area_dip;
                sec.app_handle.update(move |st, tx| {
                    st.reduce_motion = r_motion;
                    st.local_utc_offset_secs = utc_off;
                    st.clock_live_enabled = true;
                    st.locale = locale;
                    st.set_surface_occluded(sec_occluded);
                    st.sync_cards_preserving_motion(sec_cards);
                    st.appearance_policy = policy;
                    st.dark = dark;
                    st.reduce_transparency = rt_trans;
                    st.desktop_focused = focused;
                    st.dev_mode = dev;
                    st.wireframe_on = wire;
                    st.work_area = sec_work_area;
                    st.aod_mode = aod;
                    if !sec_occluded {
                        tx.wake_after(Duration::ZERO);
                    }
                });
            }
        }

        self.publish_all_surface_targets(force_zorder_check);
        self.sync_active_worker_instances(self.last_nc_open_for_worker);
    }

    /// Incrementally updates ONLY `monitor_id`'s `AppHandle` + `DesktopWidgetsSurfaceTarget`
    /// when a background `widget-worker` tick modifies a card on that specific display,
    /// leaving all other monitors completely idle (`0 FPS`).
    pub(crate) fn sync_single_monitor_surface(&mut self, monitor_id: isize) {
        let displays = self.active_displays();
        let show = self.layout.show_desktop_widgets;
        let policy = self.layout.appearance_policy;
        let dark = self.dark;
        let rt_trans = self.reduce_transparency;
        let r_motion = self.reduce_motion;
        let focused = self.desktop_focused;
        let dev = self.dev_mode;
        let wire = self.wireframe_on;
        let locale = self.locale;
        let aod = self.layout.aod_mode;
        let utc_off = shell_win32::local_utc_offset_secs();

        if monitor_id == self.primary_monitor_id || !self.secondary_surfaces.contains_key(&monitor_id)
        {
            let primary_cards = if show {
                self.cards_for_monitor(self.primary_monitor_id, &displays)
            } else {
                Vec::new()
            };
            let primary_hits = compute_hit_rects_for_cards(&primary_cards);
            let primary_work_area = self.work_area_dip;
            let primary_occluded = self.is_monitor_occluded(self.primary_monitor_id);
            if let Some(handle) = &self.app_handle {
                handle.update(move |st, tx| {
                    st.reduce_motion = r_motion;
                    st.local_utc_offset_secs = utc_off;
                    st.clock_live_enabled = true;
                    st.locale = locale;
                    st.set_surface_occluded(primary_occluded);
                    st.sync_cards_preserving_motion(primary_cards);
                    st.appearance_policy = policy;
                    st.dark = dark;
                    st.reduce_transparency = rt_trans;
                    st.desktop_focused = focused;
                    st.dev_mode = dev;
                    st.wireframe_on = wire;
                    st.work_area = primary_work_area;
                    st.aod_mode = aod;
                    if !primary_occluded {
                        tx.wake_after(Duration::ZERO);
                    }
                });
            }
            let primary_has_preview =
                self.active_preview_monitor_id == Some(self.primary_monitor_id);
            self.surface_wake.publish_target(DesktopWidgetsSurfaceTarget {
                visible: (show && !primary_hits.is_empty()) || primary_has_preview,
                rect_px: self.work_area_window_rect_px(),
                hit_rects_dip: primary_hits,
                reduce_transparency: rt_trans,
                force_zorder_check: false,
            });
            return;
        }

        let sec_cards = if show {
            self.cards_for_monitor(monitor_id, &displays)
        } else {
            Vec::new()
        };
        let sec_hits = compute_hit_rects_for_cards(&sec_cards);
        let sec_has_preview = self.active_preview_monitor_id == Some(monitor_id);
        let sec_occluded = self.is_monitor_occluded(monitor_id);
        if let Some(sec) = self.secondary_surfaces.get(&monitor_id) {
            let sec_work_area = sec.work_area_dip;
            let sec_target = WidgetMonitorTarget {
                monitor_id: sec.monitor_id,
                is_primary: false,
                monitor_key: Some(sec.monitor_key.clone()),
                work_area_dip: sec_work_area,
                work_area_origin_px: sec.work_area_origin_px,
                dpi_scale: sec.dpi_scale,
            };
            sec.app_handle.update(move |st, tx| {
                st.reduce_motion = r_motion;
                st.local_utc_offset_secs = utc_off;
                st.clock_live_enabled = true;
                st.locale = locale;
                st.set_surface_occluded(sec_occluded);
                st.sync_cards_preserving_motion(sec_cards);
                st.appearance_policy = policy;
                st.dark = dark;
                st.reduce_transparency = rt_trans;
                st.desktop_focused = focused;
                st.dev_mode = dev;
                st.wireframe_on = wire;
                st.work_area = sec_work_area;
                st.aod_mode = aod;
                if !sec_occluded {
                    tx.wake_after(Duration::ZERO);
                }
            });
            sec.surface_wake.publish_target(DesktopWidgetsSurfaceTarget {
                visible: (show && !sec_hits.is_empty()) || sec_has_preview,
                rect_px: sec_target.window_rect_px(),
                hit_rects_dip: sec_hits,
                reduce_transparency: rt_trans,
                force_zorder_check: false,
            });
        }
    }

    /// Computes and pushes the live set of visible/active widget instances to `widget-worker`
    /// so hidden stack pages, unplugged monitor cards, and closed Notification Center slots sleep at 0 Hz.
    pub(crate) fn sync_active_worker_instances(&mut self, nc_open: bool) {
        self.last_nc_open_for_worker = nc_open;
        let Some(handle) = &self.runtime_handle else {
            return;
        };
        let mut active = HashSet::new();
        if self.layout.show_desktop_widgets {
            let displays = self.active_displays();
            for pcard in &self.layout.cards {
                let Some(mon_id) = resolve_monitor_id_for_card_key(
                    pcard.monitor_key.as_deref(),
                    &displays,
                    self.primary_monitor_id,
                ) else {
                    continue;
                };
                if self.is_monitor_occluded(mon_id) {
                    continue;
                }
                if pcard.entries.is_empty() {
                    continue;
                }
                if pcard.smart_rotate_enabled && pcard.entries.len() > 1 {
                    for entry in &pcard.entries {
                        if entry.enabled {
                            active.insert(entry.instance_id);
                        }
                    }
                    if active.is_empty()
                        && let Some(first) = pcard.entries.first()
                    {
                        active.insert(first.instance_id);
                    }
                } else {
                    let eff_idx = pcard.active_index % pcard.entries.len();
                    if let Some(cur) = pcard.entries.get(eff_idx).filter(|e| e.enabled) {
                        active.insert(cur.instance_id);
                    } else if let Some(first_en) = pcard.entries.iter().find(|e| e.enabled) {
                        active.insert(first_en.instance_id);
                    } else if let Some(first) = pcard.entries.first() {
                        active.insert(first.instance_id);
                    }
                }
            }
        }
        if nc_open {
            for acc in &self.layout.accessory_slots {
                active.insert(acc.instance_id);
            }
        }
        if active != self.last_active_worker_instances {
            self.last_active_worker_instances = active.clone();
            handle.send(WidgetCommand::SetActiveInstances(active));
        }
    }

    pub(crate) fn publish_all_surface_targets(&self, force_zorder_check: bool) {
        let displays = self.active_displays();
        let show = self.layout.show_desktop_widgets;

        let primary_cards = if show {
            self.cards_for_monitor(self.primary_monitor_id, &displays)
        } else {
            Vec::new()
        };
        let primary_hits = compute_hit_rects_for_cards(&primary_cards);
        let primary_has_preview = self.active_preview_monitor_id == Some(self.primary_monitor_id);
        self.surface_wake.publish_target(DesktopWidgetsSurfaceTarget {
            visible: (show && !primary_hits.is_empty()) || primary_has_preview,
            rect_px: self.work_area_window_rect_px(),
            hit_rects_dip: primary_hits,
            reduce_transparency: self.reduce_transparency,
            force_zorder_check,
        });

        for (&sec_id, sec) in &self.secondary_surfaces {
            let sec_cards = if show {
                self.cards_for_monitor(sec_id, &displays)
            } else {
                Vec::new()
            };
            let sec_hits = compute_hit_rects_for_cards(&sec_cards);
            let sec_has_preview = self.active_preview_monitor_id == Some(sec_id);
            let sec_target = WidgetMonitorTarget {
                monitor_id: sec.monitor_id,
                is_primary: false,
                monitor_key: Some(sec.monitor_key.clone()),
                work_area_dip: sec.work_area_dip,
                work_area_origin_px: sec.work_area_origin_px,
                dpi_scale: sec.dpi_scale,
            };
            sec.surface_wake.publish_target(DesktopWidgetsSurfaceTarget {
                visible: (show && !sec_hits.is_empty()) || sec_has_preview,
                rect_px: sec_target.window_rect_px(),
                hit_rects_dip: sec_hits,
                reduce_transparency: self.reduce_transparency,
                force_zorder_check,
            });
        }
    }
}

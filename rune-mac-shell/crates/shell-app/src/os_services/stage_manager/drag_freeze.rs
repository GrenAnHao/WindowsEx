//! Zero-overhead Drag-Freeze Mode (`MOVESIZESTART..=MOVESIZEEND`) and blue-box-free
//! magnetic slot lift (`magSpring`).
//!
//! During external window drags (`in_move_size == true`), Stage Manager enforces the 5 Iron Laws:
//! 1. **0 polling of `GetWindowRect` / `DwmGetWindowAttribute` during drag frames**: cursor samples
//!    call only user-mode `GetCursorPos` and compare against precomputed integer drop-zone bounds.
//! 2. **0 Auto-Dodge occlusion recomputation**: occlusion state is frozen at `MOVESIZESTART` and
//!    recomputed exactly once after `MOVESIZEEND`.
//! 3. **0 fullscreen `StageFlightCanvasWindow` wakeups**: external drag snap highlights and
//!    confirmation pills render strictly inside the compact `192 DIP` `StageSidebarWindow`.
//! 4. **0 `HWND_TOPMOST` assertions & 0 `SetWindowRgn` calls** during drag frames.
//! 5. **0 WGC captures** during drag (resumed 250 ms after `MOVESIZEEND`).

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use shell_ui::{
    STAGE_DOCK_SNAP_BAND_DIP, STAGE_SPRING_TARGET_DEADZONE_PX, SidebarEdge,
    hit_test_sidebar_slot_px,
};
use shell_win32::MinAnimateSuppressor;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetWindowPlacement, IsZoomed, SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_NOZORDER,
    SetWindowPos, ShowWindow, WINDOWPLACEMENT,
};

use super::bus::rect_phys_to_dip;
use super::drag_overlay::{DragIntent, classify_drag_intent_at_start};
use super::filter::{SingleProbe, probe_single_window, query_extended_or_window_rect};
use super::service::{OrchestratorState, snapshot_own_hwnds};
use super::service_events::{
    apply_effects, handle_win_show, monitor_for_phys_point,
};
use super::service_render::{
    active_stage_rects, hit_test_sidebar_screen_px, sidebar_screen_hit_boxes_px,
};
use super::topology::{is_minimized_or_sentinel_rect, is_sidebar_occluded};
use super::winevent_pump::left_pointer_cancel_epoch;

pub(super) const STAGE_RESIZE_WGC_DEBOUNCE_MS: u64 = 1200;

static ARMED_RESIZE_WGC_ACTIVE: AtomicBool = AtomicBool::new(false);
static ARMED_RESIZE_WGC_EPOCH: AtomicU64 = AtomicU64::new(0);

#[inline]
pub(super) fn arm_resize_wgc_debounce_epoch() {
    ARMED_RESIZE_WGC_EPOCH.store(left_pointer_cancel_epoch(), Ordering::Release);
    ARMED_RESIZE_WGC_ACTIVE.store(true, Ordering::Release);
}

#[inline]
pub(super) fn disarm_resize_wgc_debounce() {
    ARMED_RESIZE_WGC_ACTIVE.store(false, Ordering::Release);
}

#[inline]
pub(super) fn was_resize_wgc_cancelled_by_pointer() -> bool {
    ARMED_RESIZE_WGC_ACTIVE.load(Ordering::Acquire)
        && left_pointer_cancel_epoch() != ARMED_RESIZE_WGC_EPOCH.load(Ordering::Acquire)
}

/// Decides post-drag WGC recapture delay: `None` on pure translation (`0` WGC captures,
/// reusing cached texture), or `>= 1200 ms` idle debounce when width/height changed.
#[inline]
pub(super) fn classify_post_drag_wgc_plan(
    orig_size_px: (i32, i32),
    end_size_px: (i32, i32),
) -> Option<Duration> {
    if orig_size_px.0 > 0
        && orig_size_px.1 > 0
        && end_size_px.0 > 0
        && end_size_px.1 > 0
        && orig_size_px != end_size_px
    {
        Some(Duration::from_millis(STAGE_RESIZE_WGC_DEBOUNCE_MS))
    } else {
        None
    }
}

/// Precomputed physical-pixel drop-zone and sidebar slot rects captured ONCE on `MOVESIZESTART`.
#[derive(Clone, Debug)]
pub struct MonitorDropZonePrecomputed {
    pub device: String,
    pub mon_rect_phys: (i32, i32, i32, i32),
    pub edge: SidebarEdge,
    pub scale: f32,
    pub drop_zone_x_min_px: i32,
    pub drop_zone_x_max_px: i32,
    pub drop_zone_y_min_px: i32,
    pub drop_zone_y_max_px: i32,
    pub slots_screen_px: Vec<(i32, i32, i32, i32)>,
}

/// Precomputes integer pixel thresholds for a monitor's sidebar drop zone (`198 DIP * scale`).
pub fn precompute_monitor_drop_zone(
    device: String,
    mon_rect_phys: (i32, i32, i32, i32),
    work_rect_phys: (i32, i32, i32, i32),
    edge: SidebarEdge,
    scale: f32,
    slots_screen_px: Vec<(i32, i32, i32, i32)>,
) -> MonitorDropZonePrecomputed {
    let s = scale.max(0.5);
    let band_w_px = (STAGE_DOCK_SNAP_BAND_DIP * s).round() as i32;
    let (x_min, x_max) = match edge {
        SidebarEdge::Left => (mon_rect_phys.0, mon_rect_phys.0 + band_w_px),
        SidebarEdge::Right => (mon_rect_phys.2 - band_w_px, mon_rect_phys.2),
    };
    MonitorDropZonePrecomputed {
        device,
        mon_rect_phys,
        edge,
        scale: s,
        drop_zone_x_min_px: x_min,
        drop_zone_x_max_px: x_max,
        drop_zone_y_min_px: work_rect_phys.1,
        drop_zone_y_max_px: work_rect_phys.3,
        slots_screen_px,
    }
}

/// Result of evaluating a single user-mode cursor position during `MOVESIZESTART..MOVESIZEEND`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DragFreezeSampleOutcome {
    NoOp,
    SidebarHighlightChanged {
        prev_monitor: String,
        next_monitor: String,
        in_snap_band: bool,
        target_slot: Option<usize>,
    },
}

/// Active external window drag session with frozen occlusion and precomputed drop-zone thresholds.
#[derive(Clone, Debug)]
pub struct DragFreezeSession {
    pub hwnd: isize,
    pub monitor: String,
    pub orig_normal_rect_px: (i32, i32, i32, i32),
    pub orig_bounds_size_px: (i32, i32),
    pub intent: DragIntent,
    pub in_snap_band: bool,
    pub target_slot: Option<usize>,
    pub drop_zones: Vec<MonitorDropZonePrecomputed>,
    pub frozen_occluded: HashMap<String, bool>,
    pub redraw_requests: usize,
    pub occlusion_recomputes: usize,
    pub wgc_triggers: usize,
    pub flight_canvas_shown: bool,
}

impl DragFreezeSession {
    pub fn new(
        hwnd: isize,
        monitor: String,
        orig_normal_rect_px: (i32, i32, i32, i32),
        intent: DragIntent,
        drop_zones: Vec<MonitorDropZonePrecomputed>,
        frozen_occluded: HashMap<String, bool>,
    ) -> Self {
        Self {
            hwnd,
            monitor,
            orig_normal_rect_px,
            orig_bounds_size_px: (
                (orig_normal_rect_px.2 - orig_normal_rect_px.0).max(0),
                (orig_normal_rect_px.3 - orig_normal_rect_px.1).max(0),
            ),
            intent,
            in_snap_band: false,
            target_slot: None,
            drop_zones,
            frozen_occluded,
            redraw_requests: 0,
            occlusion_recomputes: 0,
            wgc_triggers: 0,
            flight_canvas_shown: false,
        }
    }

    /// Pure zero-Win32 fast-path cursor evaluation: returns `NoOp` immediately outside the `198 DIP`
    /// drop band so center-screen window drags trigger `0` redraws and `0` occlusion recomputes.
    pub fn on_cursor_sample(&mut self, cursor_phys: (i32, i32)) -> DragFreezeSampleOutcome {
        if self.intent != DragIntent::TitlebarMove {
            return DragFreezeSampleOutcome::NoOp;
        }
        let matched_dz = self.drop_zones.iter().find(|dz| {
            cursor_phys.0 >= dz.drop_zone_x_min_px
                && cursor_phys.0 <= dz.drop_zone_x_max_px
                && cursor_phys.1 >= dz.drop_zone_y_min_px
                && cursor_phys.1 <= dz.drop_zone_y_max_px
        });

        let Some(dz) = matched_dz else {
            if !self.in_snap_band {
                return DragFreezeSampleOutcome::NoOp;
            }
            let prev_monitor = self.monitor.clone();
            let next_monitor = self
                .drop_zones
                .iter()
                .find(|dz| {
                    cursor_phys.0 >= dz.mon_rect_phys.0
                        && cursor_phys.0 < dz.mon_rect_phys.2
                        && cursor_phys.1 >= dz.mon_rect_phys.1
                        && cursor_phys.1 < dz.mon_rect_phys.3
                })
                .map_or_else(|| prev_monitor.clone(), |dz| dz.device.clone());
            self.monitor = next_monitor.clone();
            self.in_snap_band = false;
            self.target_slot = None;
            self.redraw_requests += 1;
            return DragFreezeSampleOutcome::SidebarHighlightChanged {
                prev_monitor,
                next_monitor,
                in_snap_band: false,
                target_slot: None,
            };
        };

        let next_slot = if dz.slots_screen_px.is_empty() {
            None
        } else {
            hit_test_sidebar_slot_px(
                &dz.slots_screen_px,
                None,
                cursor_phys.0,
                cursor_phys.1,
                dz.edge,
                dz.scale,
            )
        };
        if dz.device == self.monitor && self.in_snap_band && self.target_slot == next_slot {
            return DragFreezeSampleOutcome::NoOp;
        }

        let prev_monitor = self.monitor.clone();
        self.monitor = dz.device.clone();
        self.in_snap_band = true;
        self.target_slot = next_slot;
        self.redraw_requests += 1;
        DragFreezeSampleOutcome::SidebarHighlightChanged {
            prev_monitor,
            next_monitor: dz.device.clone(),
            in_snap_band: true,
            target_slot: next_slot,
        }
    }

    /// Records the single post-drop occlusion auto-dodge evaluation performed after `MOVESIZEEND`.
    #[inline]
    pub fn finish_drag_and_recompute_occlusion(&mut self) -> usize {
        self.occlusion_recomputes += 1;
        self.occlusion_recomputes
    }
}

/// Enters Drag-Freeze Mode on `EVENT_SYSTEM_MOVESIZESTART`: pauses `HWND_TOPMOST` assertions,
/// freezes WGC captures, hides/detaches fullscreen `StageFlightCanvasWindow`, classifies `DragIntent`
/// once, precomputes drop-zone thresholds, and snapshots per-monitor sidebar occlusion once.
pub(super) fn handle_move_size_start(st: &mut OrchestratorState, hwnd: isize) {
    if !st.engine.windows.contains_key(&hwnd) && st.engine.config.enabled {
        handle_win_show(st, hwnd);
    }
    let Some(rec) = st.engine.windows.get(&hwnd).cloned() else {
        return;
    };
    st.engine.on_move_size_started(hwnd, rec.desktop_rect_dip);
    if !st.engine.config.enabled {
        return;
    }

    shell_compositor::set_shell_overlay_topmost_drag_paused(true);
    st.wgc.pause_for_drag();
    disarm_resize_wgc_debounce();
    st.wgc_resume_after = None;
    st.pending_post_drag_wgc_hwnd = None;
    let mut hid_flight = false;
    for fw in st.overlays.flights.values_mut() {
        hid_flight |= fw.hide();
    }
    if hid_flight {
        st.gpu.commit_dcomp();
    }

    let raw_hwnd = HWND(hwnd as *mut c_void);
    let rc = query_extended_or_window_rect(raw_hwnd);
    let mut pt = POINT::default();
    let intent = if unsafe { GetCursorPos(&mut pt) }.is_ok() {
        classify_drag_intent_at_start((pt.x, pt.y), (rc.left, rc.top, rc.right, rc.bottom), rec.dpi_scale)
    } else {
        DragIntent::TitlebarMove
    };
    let mut wp = WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    let orig_normal_rect_px = if unsafe { IsZoomed(raw_hwnd).as_bool() }
        && unsafe { GetWindowPlacement(raw_hwnd, &mut wp) }.is_ok()
        && !is_minimized_or_sentinel_rect(
            false,
            (
                wp.rcNormalPosition.left,
                wp.rcNormalPosition.top,
                wp.rcNormalPosition.right,
                wp.rcNormalPosition.bottom,
            ),
        ) {
        (
            wp.rcNormalPosition.left,
            wp.rcNormalPosition.top,
            wp.rcNormalPosition.right,
            wp.rcNormalPosition.bottom,
        )
    } else {
        (rc.left, rc.top, rc.right, rc.bottom)
    };

    let drop_zones: Vec<MonitorDropZonePrecomputed> = st
        .topo
        .iter()
        .map(|m| {
            let (_, slots_px) = sidebar_screen_hit_boxes_px(st, m);
            precompute_monitor_drop_zone(
                m.device.clone(),
                m.monitor_rect_phys,
                m.work_rect_phys,
                m.edge,
                m.scale,
                slots_px,
            )
        })
        .collect();
    let frozen_occluded: HashMap<String, bool> = st
        .topo
        .iter()
        .map(|m| {
            let occ = is_sidebar_occluded(&active_stage_rects(st, &m.device), m.work_rect_dip, m.edge);
            (m.device.clone(), occ)
        })
        .collect();

    let mut sess = DragFreezeSession::new(
        hwnd,
        rec.monitor_device,
        orig_normal_rect_px,
        intent,
        drop_zones,
        frozen_occluded,
    );
    sess.orig_bounds_size_px = ((rc.right - rc.left).max(0), (rc.bottom - rc.top).max(0));
    st.drag_visuals.external = Some(sess);
    st.last_drag_sample_at = Some(Instant::now());
}

/// `32 ms` zero-overhead drag sampler: reads ONLY user-mode `GetCursorPos` and returns
/// immediately with 0 Win32 queries and 0 GPU redraws when cursor stays outside `198 DIP`.
pub(super) fn poll_external_drag_sample(st: &mut OrchestratorState) {
    let Some(ext) = st.drag_visuals.external.as_mut() else {
        return;
    };
    if ext.intent != DragIntent::TitlebarMove {
        return;
    }
    let mut pt = POINT::default();
    if unsafe { GetCursorPos(&mut pt) }.is_err() {
        return;
    }
    match ext.on_cursor_sample((pt.x, pt.y)) {
        DragFreezeSampleOutcome::NoOp => {}
        DragFreezeSampleOutcome::SidebarHighlightChanged {
            prev_monitor,
            next_monitor,
            in_snap_band,
            target_slot,
        } => {
            if prev_monitor != next_monitor
                && let Some(anim) = st.anim_states.get_mut(&prev_monitor)
            {
                for sp in &mut anim.mag_springs {
                    sp.set_target_with_deadzone(0.0, STAGE_SPRING_TARGET_DEADZONE_PX);
                }
            }
            if let Some(anim) = st.anim_states.get_mut(&next_monitor) {
                for (i, sp) in anim.mag_springs.iter_mut().enumerate() {
                    let t = if in_snap_band && target_slot == Some(i) { 1.0 } else { 0.0 };
                    sp.set_target_with_deadzone(t, STAGE_SPRING_TARGET_DEADZONE_PX);
                }
            }
            st.mark_monitor_dirty(&prev_monitor);
            st.mark_monitor_dirty(&next_monitor);
        }
    }
}

/// Exits Drag-Freeze Mode on `EVENT_SYSTEM_MOVESIZEEND`: restores topmost checks, reuses existing
/// WGC cache with `0` recapture on pure translation (or schedules `>= 1200 ms` idle-debounced WGC
/// resume on resize), and performs 1x post-drop Aero-Snap undo/merge + 1x occlusion check.
pub(super) fn handle_move_size_end(st: &mut OrchestratorState, hwnd: isize) {
    let mut ext_opt = st.drag_visuals.external.take();
    st.last_drag_sample_at = None;
    shell_compositor::set_shell_overlay_topmost_drag_paused(false);
    let orig_size_px = ext_opt.as_ref().map_or((0, 0), |e| e.orig_bounds_size_px);
    let end_rc = query_extended_or_window_rect(HWND(hwnd as *mut c_void));
    let end_size_px = ((end_rc.right - end_rc.left).max(0), (end_rc.bottom - end_rc.top).max(0));
    if let Some(delay) = classify_post_drag_wgc_plan(orig_size_px, end_size_px) {
        st.wgc_resume_after = Some(Instant::now() + delay);
        st.pending_post_drag_wgc_hwnd = Some(hwnd);
        arm_resize_wgc_debounce_epoch();
    } else {
        disarm_resize_wgc_debounce();
        st.wgc_resume_after = None;
        st.pending_post_drag_wgc_hwnd = None;
        st.wgc.resume_after_drag(None);
    }
    if !st.engine.config.enabled {
        return;
    }
    if let Some(ref mut ext) = ext_opt {
        let _ = ext.finish_drag_and_recompute_occlusion();
        if ext.in_snap_band {
            let mon = ext.monitor.clone();
            if let Some(anim) = st.anim_states.get_mut(&mon) {
                for sp in &mut anim.mag_springs {
                    sp.set_target_with_deadzone(0.0, STAGE_SPRING_TARGET_DEADZONE_PX);
                }
            }
            st.mark_monitor_dirty(&mon);
        }
    }

    let own = snapshot_own_hwnds(st);
    let cloaked_set: HashSet<isize> = st.cloaks.cloaked_hwnds().into_iter().collect();
    let SingleProbe::Record(rec) = probe_single_window(HWND(hwnd as *mut c_void), &own, &cloaked_set)
    else {
        return;
    };
    let mut pt = POINT::default();
    let has_pt = unsafe { GetCursorPos(&mut pt) }.is_ok();
    let dst_mon = if has_pt {
        monitor_for_phys_point(st, (pt.x, pt.y)).unwrap_or_else(|| rec.monitor_device.clone())
    } else {
        rec.monitor_device.clone()
    };
    let topo_opt = st.topo.iter().find(|m| m.device == dst_mon).cloned();
    let scale = topo_opt.as_ref().map_or(rec.dpi_scale, |m| m.scale).max(0.5);
    let is_resizing = ext_opt.as_ref().is_some_and(|e| e.intent == DragIntent::BorderResize);
    let (in_snap_band, target_slot) = match (has_pt, is_resizing, topo_opt.as_ref()) {
        (true, false, Some(topo)) => {
            let (band_px, slots_screen_px) = sidebar_screen_hit_boxes_px(st, topo);
            let in_band =
                pt.x >= band_px.0 && pt.x <= band_px.2 && pt.y >= band_px.1 && pt.y <= band_px.3;
            let slot = if in_band {
                hit_test_sidebar_screen_px(&slots_screen_px, (pt.x, pt.y), topo.edge, topo.scale)
            } else {
                None
            };
            (in_band, slot)
        }
        _ => (false, None),
    };
    let mut final_rect_dip = rec.desktop_rect_dip;
    if in_snap_band
        && !is_resizing
        && let Some(ref ext) = ext_opt
    {
        let orig = ext.orig_normal_rect_px;
        let _min_sup = MinAnimateSuppressor::acquire();
        unsafe {
            let raw_h = HWND(hwnd as *mut c_void);
            let _ = ShowWindow(raw_h, SW_SHOWNORMAL);
            let _ = SetWindowPos(
                raw_h,
                None,
                orig.0,
                orig.1,
                (orig.2 - orig.0).max(120),
                (orig.3 - orig.1).max(80),
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        let normal_dip = rect_phys_to_dip(orig.0, orig.1, orig.2, orig.3, scale);
        final_rect_dip = normal_dip;
        if let Some(ctx) = st.engine.move_contexts.get_mut(&hwnd) {
            ctx.pre_drag_rect_dip = normal_dip;
        }
        st.saved_desk_rect_px.insert(hwnd, orig);
    }
    if in_snap_band
        && !is_resizing
        && let Some(slot) = target_slot
        && let Some(arr) = st.hover_springs.get_mut(&dst_mon)
        && slot < arr.len()
    {
        arr[slot].impulse(4.2);
    }
    let eff = st.engine.on_move_size_ended_with_explicit_drop(
        hwnd,
        &dst_mon,
        scale,
        final_rect_dip,
        in_snap_band,
        target_slot,
        is_resizing,
    );
    apply_effects(st, eff);
    st.mark_monitor_dirty(&dst_mon);
}

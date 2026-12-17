//! Multi-monitor topology, active Dock placement, window-mode tracking, raw mouse delta
//! handles, Dock anchor preferences, and debounced multi-monitor reconciliation.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

use shell_ui::{DOCK_BOTTOM_MARGIN_DIP, DOCK_PILL_HEIGHT_DIP};
use shell_win32::{
    DisplayDescriptor, DockEdge, GameModeLockState, MonitorMetrics, MonitorTopology,
    MonitorWindowMode,
};

use crate::layout::ShellWindowLayout;
use crate::state::runtime::ShellRuntime;
use crate::watchdog::monotonic_now_ms;

impl ShellRuntime {
    /// Returns the primary display's live display/compositor layout snapshot.
    pub fn current_layout(&self) -> ShellWindowLayout {
        *self.layout.read().unwrap_or_else(|e| e.into_inner())
    }

    /// Returns the live layout snapshot for the monitor currently hosting the singleton Dock.
    pub fn current_dock_layout(&self) -> ShellWindowLayout {
        *self
            .active_dock_layout
            .read()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// Returns monitor metrics for the display currently hosting the singleton Dock.
    pub fn current_dock_monitor_metrics(&self) -> MonitorMetrics {
        let lay = self.current_dock_layout();
        MonitorMetrics {
            origin_phys: lay.monitor_origin,
            size_phys: (lay.monitor_size_px.0 as i32, lay.monitor_size_px.1 as i32),
            work_rect_px: (
                lay.monitor_origin.0,
                lay.monitor_origin.1,
                lay.monitor_origin.0 + lay.monitor_size_px.0 as i32,
                lay.monitor_origin.1 + lay.monitor_size_px.1 as i32,
            ),
            dpi: (lay.scale * 96.0).round() as u32,
            scale: lay.scale as f32,
            size_dip: (lay.monitor_width_dip(), lay.monitor_height_dip()),
        }
    }

    /// Returns the primary monitor's Win32 `HMONITOR` handle (`0` when running headless/uninitialized).
    #[inline]
    pub fn primary_monitor_id(&self) -> isize {
        self.primary_monitor_id.load(Ordering::Acquire)
    }

    /// Returns the Win32 `HMONITOR` handle currently hosting the singleton Dock (`0` before topology sync).
    #[inline]
    pub fn active_dock_monitor(&self) -> isize {
        self.active_dock_monitor.load(Ordering::Acquire)
    }

    /// Returns the Win32 `HMONITOR` handle currently owning active foreground focus (`0` if unknown).
    #[allow(dead_code)]
    #[inline]
    pub fn active_focus_monitor(&self) -> isize {
        self.active_focus_monitor.load(Ordering::Acquire)
    }

    /// Refreshes cached multi-monitor topology, keeps primary trigger rects & `MenuBarState::monitor_id`
    /// synchronized across Windows `HMONITOR` reassignments, and heals stale focus handles.
    pub fn refresh_monitor_topology(&self, displays: Vec<DisplayDescriptor>) -> MonitorTopology {
        let topo = MonitorTopology::from_descriptors(displays);
        let primary_hmon = topo.primary().map(|m| m.hmonitor).unwrap_or(0);
        let prev_primary = self.primary_monitor_id.swap(primary_hmon, Ordering::AcqRel);
        if primary_hmon != 0 {
            let _ = self.active_dock_monitor.compare_exchange(
                0,
                primary_hmon,
                Ordering::AcqRel,
                Ordering::Acquire,
            );
        }
        *self
            .monitor_tracking
            .monitor_topology
            .write()
            .unwrap_or_else(|e| e.into_inner()) = topo.clone();
        if primary_hmon != 0 {
            shell_ui::set_primary_menubar_monitor_id(primary_hmon);
            if !self.is_headless
                && prev_primary != 0
                && prev_primary != primary_hmon
                && topo.find_by_hmonitor(prev_primary).is_none()
            {
                shell_ui::clear_menubar_trigger_rects_for_monitor(prev_primary);
            }
            let cur_focus = self.active_focus_monitor.load(Ordering::Acquire);
            if cur_focus == 0 || topo.find_by_hmonitor(cur_focus).is_none() {
                self.set_active_focus_monitor(primary_hmon);
            } else if prev_primary != primary_hmon {
                self.menubar_handle.update_if(move |state, _| {
                    if state.monitor_id != primary_hmon {
                        state.monitor_id = primary_hmon;
                        true
                    } else {
                        false
                    }
                });
                self.wake_menubar_surface();
            }
        }
        topo
    }

    /// Returns a cloned snapshot of the current [`MonitorTopology`].
    pub fn current_monitor_topology(&self) -> MonitorTopology {
        self.monitor_tracking
            .monitor_topology
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Mirrors the latest set of `HMONITOR` handles currently hosting TrueFullscreen windows so
    /// asynchronous WorkArea reset guards skip fullscreen displays cleanly.
    #[allow(dead_code)]
    pub fn set_fullscreen_monitors(&self, monitors: Vec<isize>) {
        if !self.is_headless {
            shell_win32::set_appbar_fullscreen_monitors(&monitors);
        }
        *self
            .monitor_tracking
            .fullscreen_monitors
            .write()
            .unwrap_or_else(|e| e.into_inner()) = monitors;
    }

    /// Returns the latest known fullscreen `HMONITOR` list.
    #[allow(dead_code)]
    pub fn current_fullscreen_monitors(&self) -> Vec<isize> {
        self.monitor_tracking
            .fullscreen_monitors
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Returns `true` if `hmonitor` is currently recorded as hosting a TrueFullscreen window.
    #[allow(dead_code)]
    pub fn is_monitor_fullscreen(&self, hmonitor: isize) -> bool {
        if hmonitor == 0 {
            return false;
        }
        self.monitor_tracking
            .fullscreen_monitors
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&hmonitor)
    }

    /// Returns the `HMONITOR` currently hosting a focused true-fullscreen window (`None` if none).
    #[inline]
    pub fn focused_fullscreen_monitor(&self) -> Option<isize> {
        let raw = self
            .monitor_tracking
            .focused_fullscreen_monitor
            .load(Ordering::Acquire);
        (raw != 0).then_some(raw)
    }

    /// Publishes the `HMONITOR` currently hosting a focused true-fullscreen window (`None` when
    /// desktop, normal window, or unfocused).
    #[inline]
    pub fn set_focused_fullscreen_monitor(&self, hmonitor: Option<isize>) {
        self.monitor_tracking
            .focused_fullscreen_monitor
            .store(hmonitor.unwrap_or(0), Ordering::Release);
    }

    /// Returns the current [`GameModeLockState`] combining user preference and focused fullscreen display.
    #[inline]
    pub fn game_mode_lock_state(&self) -> GameModeLockState {
        GameModeLockState::new(self.game_mode_enabled(), self.focused_fullscreen_monitor())
    }

    /// Returns `true` when Game Mode is actively locking `monitor_id` (or the focused single display).
    #[inline]
    pub fn is_game_mode_locked_on_monitor(&self, monitor_id: isize) -> bool {
        self.game_mode_lock_state().locks_monitor(monitor_id)
    }

    /// Publishes the latest per-`HMONITOR` Gate 6 window ecology snapshot so newly created
    /// secondary MenuBars and background keep-alive paths observe consistent modes with zero
    /// synchronous Win32 window scans on the UI thread.
    #[allow(dead_code)]
    pub fn set_monitor_window_modes(&self, modes: &BTreeMap<isize, MonitorWindowMode>) {
        let mut guard = self
            .monitor_tracking
            .monitor_window_modes
            .write()
            .unwrap_or_else(|e| e.into_inner());
        guard.clear();
        for (&hmon, &mode) in modes {
            guard.insert(hmon, mode);
        }
    }

    /// Returns the latest known [`MonitorWindowMode`] for `hmonitor` (defaults to `NormalFloating`).
    #[allow(dead_code)]
    pub fn monitor_window_mode(&self, hmonitor: isize) -> MonitorWindowMode {
        self.monitor_tracking
            .monitor_window_modes
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(&hmonitor)
            .copied()
            .unwrap_or(MonitorWindowMode::NormalFloating)
    }

    /// Updates a single monitor's [`MonitorWindowMode`] and syncs `fullscreen_monitors` (used by
    /// the `>= 120 ms` coalesced single-window foreground `F11` probe without `EnumWindows`).
    #[allow(dead_code)]
    pub fn update_single_monitor_window_mode(&self, hmonitor: isize, mode: MonitorWindowMode) {
        if hmonitor == 0 {
            return;
        }
        {
            let mut guard = self
                .monitor_tracking
                .monitor_window_modes
                .write()
                .unwrap_or_else(|e| e.into_inner());
            guard.insert(hmonitor, mode);
        }
        let mut fs = self
            .monitor_tracking
            .fullscreen_monitors
            .write()
            .unwrap_or_else(|e| e.into_inner());
        if mode.is_fullscreen() {
            if !fs.contains(&hmonitor) {
                fs.push(hmonitor);
            }
        } else {
            fs.retain(|&m| m != hmonitor);
        }
        if !self.is_headless {
            shell_win32::set_appbar_fullscreen_monitors(&fs);
        }
    }

    /// Replaces the tracked set of completely occluded monitors; returns `true` when it changed.
    pub fn set_occluded_monitors(&self, occluded: &BTreeSet<isize>) -> bool {
        let mut guard = self
            .monitor_tracking
            .occluded_monitors
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let same = guard.len() == occluded.len() && occluded.iter().all(|id| guard.contains(id));
        if same {
            return false;
        }
        guard.clear();
        guard.extend(occluded.iter().copied());
        true
    }

    /// Updates occlusion state for a single monitor; returns `true` when it changed.
    pub fn update_single_monitor_occlusion(&self, hmonitor: isize, occluded: bool) -> bool {
        if hmonitor == 0 {
            return false;
        }
        let mut guard = self
            .monitor_tracking
            .occluded_monitors
            .write()
            .unwrap_or_else(|e| e.into_inner());
        if occluded {
            guard.insert(hmonitor)
        } else {
            guard.remove(&hmonitor)
        }
    }

    /// Returns whether `hmonitor` is currently completely occluded by a fullscreen or maximized window.
    #[allow(dead_code)]
    pub fn is_monitor_occluded(&self, hmonitor: isize) -> bool {
        self.monitor_tracking
            .occluded_monitors
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&hmonitor)
    }

    /// Returns a cloned snapshot of all currently occluded `HMONITOR` handles.
    pub fn occluded_monitors_snapshot(&self) -> HashSet<isize> {
        self.monitor_tracking
            .occluded_monitors
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Records the primary MenuBar's raw mouse `ΣΔy` atomic accumulator handle.
    #[allow(dead_code)]
    pub fn set_raw_mouse_dy_handle(&self, handle: Option<Arc<AtomicI32>>) {
        *self
            .monitor_tracking
            .raw_mouse_dy_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = handle;
    }

    /// Atomically drains accumulated downward/upward raw mouse delta (pixels) since the previous tick.
    pub fn take_raw_mouse_dy_px(&self) -> i32 {
        let guard = self
            .monitor_tracking
            .raw_mouse_dy_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard
            .as_ref()
            .map_or(0, |counter| counter.swap(0, Ordering::AcqRel))
    }

    /// Records the primary MenuBar's `MOUSE_MOVE_ABSOLUTE` flag handle from `WM_INPUT`.
    #[allow(dead_code)]
    pub fn set_raw_mouse_abs_handle(&self, handle: Option<Arc<AtomicBool>>) {
        *self
            .monitor_tracking
            .raw_mouse_abs_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = handle;
    }

    /// Returns `true` when the latest `WM_INPUT` pointer packet reported `MOUSE_MOVE_ABSOLUTE`.
    pub fn raw_mouse_is_absolute(&self) -> bool {
        let guard = self
            .monitor_tracking
            .raw_mouse_abs_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Acquire))
    }

    /// Atomically replaces the primary display's live layout on `WM_DPICHANGED` / `WM_DISPLAYCHANGE`.
    /// When the singleton Dock is currently hosted on the primary monitor, also updates `active_dock_layout`.
    pub fn update_layout(&self, layout: ShellWindowLayout) {
        let active_dock = self.active_dock_monitor.load(Ordering::Acquire);
        let primary_id = self.primary_monitor_id.load(Ordering::Acquire);
        if active_dock == 0 || active_dock == primary_id {
            self.publish_dock_pill_height_dip(layout.current_dock_pill_height_dip());
            *self
                .active_dock_layout
                .write()
                .unwrap_or_else(|e| e.into_inner()) = layout;
        }
        *self.layout.write().unwrap_or_else(|e| e.into_inner()) = layout;
    }

    /// Updates `active_dock_monitor` and its layout after cross-monitor migration or DPI resize.
    /// Keeps primary `layout` synchronized when `target_hmonitor` is the primary display so
    /// single-monitor callers stay consistent.
    pub fn update_active_dock_layout(
        &self,
        target_hmonitor: isize,
        next_layout: ShellWindowLayout,
    ) {
        let prev_hmon = self
            .active_dock_monitor
            .swap(target_hmonitor, Ordering::AcqRel);
        self.publish_dock_pill_height_dip(next_layout.current_dock_pill_height_dip());
        self.publish_dock_window_pos(next_layout.dock_pos_px);
        *self
            .active_dock_layout
            .write()
            .unwrap_or_else(|e| e.into_inner()) = next_layout;
        let primary_id = self.primary_monitor_id.load(Ordering::Acquire);
        if target_hmonitor == 0 || target_hmonitor == primary_id {
            *self.layout.write().unwrap_or_else(|e| e.into_inner()) = next_layout;
        }
        if prev_hmon != 0
            && target_hmonitor != 0
            && prev_hmon != target_hmonitor
            && self.reserve_dock_workarea()
            && !self.dock_auto_hide_enabled.load(Ordering::Acquire)
        {
            shell_win32::log_event(
                "dock_migrate",
                format!(
                    "dock_monitor_layout prev=0x{prev_hmon:x} next=0x{target_hmonitor:x} reserve_dock=true"
                ),
            );
            self.request_workarea_setup_if_active();
        }
    }

    /// Publishes the active resting Dock pill height in DIPs (`64.0` when `effective_icon_dip == 44.0`).
    #[inline]
    pub fn publish_dock_pill_height_dip(&self, pill_height_dip: f32) {
        if pill_height_dip.is_finite() && pill_height_dip > 0.0 {
            self.dock_pill_height_dip_bits
                .store(pill_height_dip.to_bits(), Ordering::Release);
        }
    }

    /// Returns the active resting Dock pill height in DIPs (`64.0` when unshrunk at `44.0 DIP`,
    /// shrinking dynamically under auto-shrink).
    #[inline]
    pub fn current_dock_pill_height_dip(&self) -> f32 {
        let published = f32::from_bits(self.dock_pill_height_dip_bits.load(Ordering::Acquire));
        if published.is_finite() && published > 0.0 {
            published
        } else {
            let layout_h = self.current_dock_layout().current_dock_pill_height_dip();
            if layout_h.is_finite() && layout_h > 0.0 {
                layout_h
            } else {
                DOCK_PILL_HEIGHT_DIP
            }
        }
    }

    /// Returns the top Y coordinate (monitor-relative DIPs) of the active resting Dock pill,
    /// used as `dock_top_y_dip` for `PopoverAnchor::AboveDock`.
    #[inline]
    pub fn current_dock_top_y_dip(&self) -> f32 {
        let layout = self.current_dock_layout();
        (layout.monitor_height_dip() - self.current_dock_pill_height_dip() - DOCK_BOTTOM_MARGIN_DIP)
            .max(0.0)
    }

    #[inline]
    pub fn separate_spaces_enabled(&self) -> bool {
        self.separate_spaces.load(Ordering::Acquire)
    }

    /// Toggles macOS "Displays have separate Spaces" cross-monitor bottom-edge Dock migration,
    /// persists to `settings.json`, and schedules multi-monitor reconciliation.
    pub fn set_separate_spaces_enabled(&self, enabled: bool) {
        let prev = self.separate_spaces.swap(enabled, Ordering::AcqRel);
        let _ = self.persist_settings_mutation("separate_spaces", |store| {
            store.set_separate_spaces(enabled)
        });
        if prev != enabled {
            shell_win32::log_event("settings", format!("separate_spaces={enabled}"));
        }
        self.mark_display_dirty();
        self.schedule_multi_monitor_reconcile_immediate();
    }

    /// Returns the configured [`DockEdge`] screen anchor (`Bottom`, `Left`, or `Right`).
    pub fn dock_position(&self) -> DockEdge {
        *self
            .dock_position
            .read()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// Updates [`DockEdge`], persists to `settings.json`, and triggers display reconciliation.
    #[allow(dead_code)]
    pub fn set_dock_position(&self, edge: DockEdge) {
        *self
            .dock_position
            .write()
            .unwrap_or_else(|e| e.into_inner()) = edge;
        let _ = self.persist_settings_mutation("dock_position", |store| {
            store.set_dock_position(edge)
        });
        self.mark_display_dirty();
        self.schedule_multi_monitor_reconcile_immediate();
    }

    /// Schedules a `400 ms` debounced multi-monitor MenuBar / topology reconciliation on the STA UI thread.
    #[allow(dead_code)]
    pub fn schedule_multi_monitor_reconcile(&self) {
        self.schedule_multi_monitor_reconcile_at(monotonic_now_ms());
    }

    /// Deterministic timestamped variant of [`Self::schedule_multi_monitor_reconcile`].
    pub fn schedule_multi_monitor_reconcile_at(&self, now_ms: u64) {
        let due = now_ms
            .saturating_add(crate::multi_monitor::MULTI_MONITOR_RECONCILE_DEBOUNCE_MS)
            .max(1);
        self.monitor_tracking
            .multi_monitor_reconcile_gen
            .fetch_add(1, Ordering::AcqRel);
        self.monitor_tracking
            .multi_monitor_reconcile_due_ms
            .store(due, Ordering::Release);
        self.notify_autohide_poller();
        if !self.dock_currently_hidden.load(Ordering::Acquire) {
            self.dock_handle.wake();
            self.wake_dock_surface();
        }
    }

    /// Schedules an immediate multi-monitor reconciliation on the STA UI thread.
    pub fn schedule_multi_monitor_reconcile_immediate(&self) {
        self.monitor_tracking
            .multi_monitor_reconcile_gen
            .fetch_add(1, Ordering::AcqRel);
        self.monitor_tracking
            .multi_monitor_reconcile_due_ms
            .store(1, Ordering::Release);
        self.notify_autohide_poller();
        if !self.dock_currently_hidden.load(Ordering::Acquire) {
            self.dock_handle.wake();
            self.wake_dock_surface();
        }
    }

    /// Returns a strictly monotonically increasing non-zero generation stamp (`>= 1`) once a
    /// scheduled multi-monitor reconcile is due at `now_ms`.
    pub fn due_multi_monitor_reconcile_stamp(&self, now_ms: u64) -> Option<u64> {
        let due = self
            .monitor_tracking
            .multi_monitor_reconcile_due_ms
            .load(Ordering::Acquire);
        (due != 0 && (due == 1 || now_ms >= due)).then(|| {
            self.monitor_tracking
                .multi_monitor_reconcile_gen
                .load(Ordering::Acquire)
                .max(1)
        })
    }

    /// Returns `true` when multi-monitor reconciliation is pending or due.
    #[allow(dead_code)]
    #[inline]
    pub fn has_pending_multi_monitor_reconcile(&self) -> bool {
        self.monitor_tracking
            .multi_monitor_reconcile_due_ms
            .load(Ordering::Acquire)
            != 0
    }

    /// Non-consuming check returning `true` once a scheduled multi-monitor reconciliation deadline
    /// has elapsed at `now_ms`.
    #[allow(dead_code)]
    #[inline]
    pub fn has_due_multi_monitor_reconcile(&self, now_ms: u64) -> bool {
        let due = self
            .monitor_tracking
            .multi_monitor_reconcile_due_ms
            .load(Ordering::Acquire);
        due != 0 && now_ms >= due
    }

    /// Atomically consumes a due multi-monitor reconciliation deadline at `now_ms`.
    #[allow(dead_code)]
    pub fn take_due_multi_monitor_reconcile(&self, now_ms: u64) -> bool {
        let due = self
            .monitor_tracking
            .multi_monitor_reconcile_due_ms
            .load(Ordering::Acquire);
        if due == 0 || (due != 1 && now_ms < due) {
            return false;
        }
        self.monitor_tracking
            .multi_monitor_reconcile_due_ms
            .compare_exchange(due, 0, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
}

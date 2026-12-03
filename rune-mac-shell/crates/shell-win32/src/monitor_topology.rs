//! Multi-monitor display topology (`MonitorTopology`), edge-locking rules (`DockEdge`),
//! physical exposed-bottom-edge detection, and pure singleton cross-monitor Dock migration FSM
//! (`DockMigrationController`).

use crate::dpi::{DisplayDescriptor, ThreadDpiAwarenessGuard, enumerate_all_monitor_metrics};
use crate::interaction::{
    CoveredSeamMotion, CoveredSeamRecallConfig, classify_covered_seam_motion_with_config,
    compute_cursor_velocity_dip_per_sec, is_cursor_in_covered_seam_band_with_dip,
};

/// Classification of physical X column `cursor_x` along a monitor's bottom edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BottomEdgeKind {
    /// `cursor_x` lies outside `[mon.left, mon.right)` or `mon_hmonitor` is unknown.
    OutsideMonitor,
    /// Outer hard bottom edge of the virtual desktop (no monitor stacked directly below).
    ExposedHardEdge,
    /// Interior vertical seam shared with another display (`lower_hmonitor`) stacked directly below.
    CoveredVerticalSeam { lower_hmonitor: isize },
}

/// Physical screen edge where the global singleton Dock is anchored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DockEdge {
    #[default]
    Bottom,
    Left,
    Right,
}

impl DockEdge {
    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bottom => "bottom",
            Self::Left => "left",
            Self::Right => "right",
        }
    }

    /// Parses persisted edge names (`"bottom"`, `"left"`, `"right"`), defaulting to [`Self::Bottom`].
    #[inline]
    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "left" => Self::Left,
            "right" => Self::Right,
            _ => Self::Bottom,
        }
    }
}

/// Snapshot of all attached physical monitors enumerated from Win32 or constructed in tests.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MonitorTopology {
    monitors: Vec<DisplayDescriptor>,
}

impl MonitorTopology {
    /// Builds a sorted, deduplicated topology snapshot from `descriptors` (primary display first).
    pub fn from_descriptors(descriptors: Vec<DisplayDescriptor>) -> Self {
        let mut sorted = descriptors;
        DisplayDescriptor::sort_descriptors(&mut sorted);
        let mut deduped: Vec<DisplayDescriptor> = Vec::with_capacity(sorted.len());
        for desc in sorted {
            if !deduped.iter().any(|d| d.hmonitor == desc.hmonitor) {
                deduped.push(desc);
            }
        }
        Self { monitors: deduped }
    }

    /// Enumerates all live physical monitors via Win32 `EnumDisplayMonitors` + `GetDpiForMonitor`
    /// under a thread-scoped `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2` guard so coordinates on
    /// mixed-DPI secondary displays are never virtualized on helper threads.
    pub fn enumerate_live() -> Self {
        let _dpi_guard = ThreadDpiAwarenessGuard::enter_per_monitor_v2();
        Self::from_descriptors(enumerate_all_monitor_metrics())
    }

    /// Convenience alias for [`Self::enumerate_live`].
    #[inline]
    pub fn enumerate() -> Self {
        Self::enumerate_live()
    }

    #[inline]
    pub fn monitors(&self) -> &[DisplayDescriptor] {
        &self.monitors
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.monitors.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.monitors.is_empty()
    }

    #[inline]
    pub fn primary(&self) -> Option<&DisplayDescriptor> {
        self.monitors
            .iter()
            .find(|m| m.is_primary)
            .or_else(|| self.monitors.first())
    }

    #[inline]
    pub fn find_by_hmonitor(&self, hmonitor: isize) -> Option<&DisplayDescriptor> {
        if hmonitor == 0 {
            return None;
        }
        self.monitors.iter().find(|m| m.hmonitor == hmonitor)
    }

    /// Returns the monitor containing physical virtual-desktop coordinate `(x, y)`.
    #[inline]
    pub fn monitor_at_point(&self, x: i32, y: i32) -> Option<&DisplayDescriptor> {
        self.monitors
            .iter()
            .find(|m| m.metrics.contains_point_phys(x, y))
    }

    /// Returns the monitor with the smallest `rcMonitor.left` edge (outermost left display).
    #[inline]
    pub fn leftmost(&self) -> Option<&DisplayDescriptor> {
        self.monitors.iter().min_by(|a, b| {
            a.metrics
                .origin_phys
                .0
                .cmp(&b.metrics.origin_phys.0)
                .then_with(|| b.is_primary.cmp(&a.is_primary))
                .then_with(|| a.metrics.origin_phys.1.cmp(&b.metrics.origin_phys.1))
                .then_with(|| a.hmonitor.cmp(&b.hmonitor))
        })
    }

    /// Returns the monitor with the largest `rcMonitor.right` edge (outermost right display).
    #[inline]
    pub fn rightmost(&self) -> Option<&DisplayDescriptor> {
        self.monitors.iter().max_by(|a, b| {
            let a_right = a.metrics.origin_phys.0.saturating_add(a.metrics.size_phys.0);
            let b_right = b.metrics.origin_phys.0.saturating_add(b.metrics.size_phys.0);
            a_right
                .cmp(&b_right)
                .then_with(|| a.is_primary.cmp(&b.is_primary))
                .then_with(|| b.metrics.origin_phys.1.cmp(&a.metrics.origin_phys.1))
                .then_with(|| b.hmonitor.cmp(&a.hmonitor))
        })
    }

    /// Returns `Some(hmonitor)` when the Dock is permanently pinned to a single display by configuration:
    /// - `Left` -> monitor with minimum `rcMonitor.left`
    /// - `Right` -> monitor with maximum `rcMonitor.right`
    /// - `Bottom` + `!separate_spaces` -> primary display (`MONITORINFOF_PRIMARY`)
    /// - `Bottom` + `separate_spaces` -> `None` (dynamic exposed-bottom-edge migration active)
    pub fn locked_dock_monitor(&self, edge: DockEdge, separate_spaces: bool) -> Option<isize> {
        match edge {
            DockEdge::Left => self.leftmost().map(|m| m.hmonitor),
            DockEdge::Right => self.rightmost().map(|m| m.hmonitor),
            DockEdge::Bottom if !separate_spaces => self.primary().map(|m| m.hmonitor),
            DockEdge::Bottom => None,
        }
    }

    /// Classifies physical X column `cursor_x` along `mon_hmonitor`'s bottom edge as either
    /// [`BottomEdgeKind::ExposedHardEdge`] (outer boundary of the virtual desktop),
    /// [`BottomEdgeKind::CoveredVerticalSeam`] (shared interior seam above a lower stacked monitor),
    /// or [`BottomEdgeKind::OutsideMonitor`].
    ///
    /// Probes `(cursor_x, mon.rc_monitor.bottom + 2)`: if any other monitor's `rc_monitor`
    /// contains that point, returns [`BottomEdgeKind::CoveredVerticalSeam`].
    pub fn classify_bottom_edge(&self, mon_hmonitor: isize, cursor_x: i32) -> BottomEdgeKind {
        let Some(mon) = self.find_by_hmonitor(mon_hmonitor) else {
            return BottomEdgeKind::OutsideMonitor;
        };
        let (mon_left, _, mon_right, mon_bottom) = mon.metrics.monitor_rect_px();
        if cursor_x < mon_left || cursor_x >= mon_right {
            return BottomEdgeKind::OutsideMonitor;
        }
        let probe_y = mon_bottom.saturating_add(2);
        if let Some(lower) = self
            .monitors
            .iter()
            .find(|other| other.hmonitor != mon.hmonitor && other.metrics.contains_point_phys(cursor_x, probe_y))
        {
            BottomEdgeKind::CoveredVerticalSeam {
                lower_hmonitor: lower.hmonitor,
            }
        } else {
            BottomEdgeKind::ExposedHardEdge
        }
    }

    /// Returns `true` when physical X column `cursor_x` along `mon_hmonitor`'s bottom edge is an
    /// **exposed outer bottom edge** of the virtual desktop rather than an interior bridge into
    /// another monitor stacked directly below.
    pub fn is_exposed_bottom_edge(&self, mon_hmonitor: isize, cursor_x: i32) -> bool {
        matches!(
            self.classify_bottom_edge(mon_hmonitor, cursor_x),
            BottomEdgeKind::ExposedHardEdge
        )
    }

    /// Returns `true` when physical X column `cursor_x` along `mon_hmonitor`'s bottom edge sits
    /// directly above a lower stacked monitor (covered vertical seam).
    pub fn is_covered_bottom_seam(&self, mon_hmonitor: isize, cursor_x: i32) -> bool {
        matches!(
            self.classify_bottom_edge(mon_hmonitor, cursor_x),
            BottomEdgeKind::CoveredVerticalSeam { .. }
        )
    }

    /// Returns `true` when physical point `cursor_px` lies inside the `[mon.bottom - 5 DIP, mon.bottom)`
    /// covered vertical seam band of `mon_hmonitor` above a lower stacked display.
    pub fn is_cursor_in_monitor_covered_seam(
        &self,
        mon_hmonitor: isize,
        cursor_px: (i32, i32),
    ) -> bool {
        self.is_cursor_in_monitor_covered_seam_with_dip(
            mon_hmonitor,
            cursor_px,
            crate::interaction::COVERED_SEAM_STRIP_DIP,
        )
    }

    /// Configurable version of [`Self::is_cursor_in_monitor_covered_seam`] accepting `strip_dip`.
    pub fn is_cursor_in_monitor_covered_seam_with_dip(
        &self,
        mon_hmonitor: isize,
        cursor_px: (i32, i32),
        strip_dip: f32,
    ) -> bool {
        if !self.is_covered_bottom_seam(mon_hmonitor, cursor_px.0) {
            return false;
        }
        let Some(mon) = self.find_by_hmonitor(mon_hmonitor) else {
            return false;
        };
        let (left, _, right, bottom) = mon.metrics.monitor_rect_px();
        is_cursor_in_covered_seam_band_with_dip(
            cursor_px,
            left,
            right,
            bottom,
            mon.metrics.scale,
            strip_dip,
        )
    }

    /// Resolves the startup initial Dock monitor anchor.
    ///
    /// For [`DockEdge::Bottom`], **sacred primary anchoring** guarantees the Dock ALWAYS initializes
    /// on `MONITORINFOF_PRIMARY` (even if another display is stacked directly below it).
    #[inline]
    pub fn resolve_initial_dock_monitor(
        &self,
        edge: DockEdge,
        separate_spaces: bool,
    ) -> Option<DisplayDescriptor> {
        self.resolve_active_dock_monitor(0, edge, separate_spaces)
    }

    /// Resolves the valid active Dock monitor after topology changes or edge-rule updates,
    /// falling back immediately to `MONITORINFOF_PRIMARY` if `current_hmon` is unset (`0`) or was
    /// unplugged.
    ///
    /// **Sacred primary anchoring invariant:** never evicts or sinks `current_hmon` (especially
    /// `MONITORINFOF_PRIMARY`) onto a lower display merely because `!is_exposed_bottom_edge`.
    pub fn resolve_active_dock_monitor(
        &self,
        current_hmon: isize,
        edge: DockEdge,
        separate_spaces: bool,
    ) -> Option<DisplayDescriptor> {
        if let Some(locked) = self.locked_dock_monitor(edge, separate_spaces)
            && let Some(desc) = self.find_by_hmonitor(locked)
        {
            return Some(*desc);
        }
        if let Some(desc) = self.find_by_hmonitor(current_hmon) {
            return Some(*desc);
        }
        self.primary().copied()
    }
}

/// Configuration parameters controlling [`DockMigrationController`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DockMigrationConfig {
    pub edge: DockEdge,
    pub separate_spaces: bool,
    pub summon_dwell_ms: u64,
    pub fullscreen_summon_dwell_ms: u64,
    pub push_threshold_px: i32,
    pub push_dwell_ms: u64,
    pub overpush_threshold_dip: f32,
    pub overpush_window_ms: u64,
    pub fullscreen_overpush_threshold_dip: f32,
    pub max_horizontal_sweep_dip_per_sec: f32,
    pub retract_ms: u64,
    pub present_ms: u64,
    pub reduce_motion: bool,
    pub reduce_motion_fade_ms: u64,
}

impl Default for DockMigrationConfig {
    fn default() -> Self {
        Self {
            edge: DockEdge::Bottom,
            separate_spaces: true,
            summon_dwell_ms: 200,
            fullscreen_summon_dwell_ms: 450,
            push_threshold_px: 20,
            push_dwell_ms: 80,
            overpush_threshold_dip: 20.0,
            overpush_window_ms: 80,
            fullscreen_overpush_threshold_dip: 26.0,
            max_horizontal_sweep_dip_per_sec: 500.0,
            retract_ms: 95,
            present_ms: 210,
            reduce_motion: false,
            reduce_motion_fade_ms: 75,
        }
    }
}

/// Per-tick input snapshot evaluated by [`DockMigrationController`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DockMigrationInput<'a> {
    pub now_ms: u64,
    pub cursor_px: Option<(i32, i32)>,
    /// Positive relative downward mouse motion delta (`lLastY > 0` from `WM_INPUT`) since last tick.
    pub raw_mouse_dy_px: i32,
    /// `true` when `WM_INPUT` carries `MOUSE_MOVE_ABSOLUTE` (touch/tablet/RDP), disabling Channel A
    /// relative overpush and falling back cleanly to Channel B static dwell.
    pub raw_mouse_is_absolute: bool,
    pub mouse_button_down: bool,
    /// `true` when an external window is inside `EVENT_SYSTEM_MOVESIZE` drag/resize.
    pub window_movesize_active: bool,
    pub dock_currently_visible: bool,
    pub fullscreen_monitors: &'a [isize],
}

/// Current phase of the single-HWND cross-monitor Dock transition sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockMigrationPhase {
    Idle,
    RetractOld {
        from_hmonitor: isize,
        to_hmonitor: isize,
        started_ms: u64,
        duration_ms: u64,
    },
    PresentNew {
        hmonitor: isize,
        started_ms: u64,
        duration_ms: u64,
    },
}

/// Action commands emitted by [`DockMigrationController`] for the UI/compositor host.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DockMigrationAction {
    /// Immediately close open `AppsLauncher`, Dock context menus, Window Fan, or hover tooltips.
    CloseTransientOverlays,
    /// Slide Dock down off the previous monitor over `duration_ms` (`0` skips directly to reposition).
    BeginRetractOld {
        from_hmonitor: isize,
        to_hmonitor: isize,
        duration_ms: u64,
    },
    /// Update `active_dock_monitor = target.hmonitor`, rescale geometry & interactive rects for
    /// `target.metrics.scale`, call `SetWindowPos(..., SWP_NOACTIVATE | SWP_NOZORDER)`, and either
    /// reveal via spring/fade (`animate_present`) or snap settled.
    RepositionToMonitor {
        target: DisplayDescriptor,
        animate_present: bool,
        present_duration_ms: u64,
        reduce_motion: bool,
    },
    /// Marks the new-monitor slide-up/fade-in presentation settled.
    FinishPresent { hmonitor: isize },
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct DwellCandidate {
    hmonitor: isize,
    started_ms: u64,
    overpush_started_ms: Option<u64>,
    accumulated_overpush_dip: f32,
    covered_seam_mode: bool,
}

/// Stateful pure FSM orchestrating anti-misfire bottom-edge dwell detection, push acceleration,
/// hot-unplug primary fallback, and ordered single-HWND `RetractOld -> Reposition -> PresentNew`
/// transitions across monitors.
#[derive(Debug, Clone)]
pub struct DockMigrationController {
    active_dock_monitor: isize,
    phase: DockMigrationPhase,
    dwell: Option<DwellCandidate>,
    last_cursor: Option<(i32, i32, u64)>,
}

impl DockMigrationController {
    #[inline]
    pub fn new(initial_active_monitor: isize) -> Self {
        Self {
            active_dock_monitor: initial_active_monitor,
            phase: DockMigrationPhase::Idle,
            dwell: None,
            last_cursor: None,
        }
    }

    #[inline]
    pub const fn active_dock_monitor(&self) -> isize {
        self.active_dock_monitor
    }

    #[inline]
    pub const fn phase(&self) -> DockMigrationPhase {
        self.phase
    }

    #[inline]
    pub const fn is_migrating(&self) -> bool {
        !matches!(self.phase, DockMigrationPhase::Idle)
    }

    /// Reconciles active monitor & edge locking immediately when `MonitorTopology` or config changes
    /// (`WM_DISPLAYCHANGE`, `Left`/`Right` edge, or `separate_spaces == false`).
    ///
    /// Hot-unplugging the active monitor snaps immediately without animation back to `primary`.
    pub fn on_topology_changed(
        &mut self,
        topology: &MonitorTopology,
        cfg: &DockMigrationConfig,
    ) -> Vec<DockMigrationAction> {
        let mut actions = Vec::new();
        let Some(resolved) =
            topology.resolve_active_dock_monitor(self.active_dock_monitor, cfg.edge, cfg.separate_spaces)
        else {
            self.phase = DockMigrationPhase::Idle;
            self.dwell = None;
            return actions;
        };

        let locked = topology.locked_dock_monitor(cfg.edge, cfg.separate_spaces);
        let target_in_flight_invalid = match self.phase {
            DockMigrationPhase::RetractOld { to_hmonitor, .. } => {
                topology.find_by_hmonitor(to_hmonitor).is_none()
                    || locked.is_some_and(|l| l != to_hmonitor)
            }
            DockMigrationPhase::PresentNew { hmonitor, .. } => {
                topology.find_by_hmonitor(hmonitor).is_none()
                    || locked.is_some_and(|l| l != hmonitor)
            }
            DockMigrationPhase::Idle => false,
        };

        if resolved.hmonitor != self.active_dock_monitor || target_in_flight_invalid {
            self.active_dock_monitor = resolved.hmonitor;
            self.phase = DockMigrationPhase::Idle;
            self.dwell = None;
            actions.push(DockMigrationAction::CloseTransientOverlays);
            actions.push(DockMigrationAction::RepositionToMonitor {
                target: resolved,
                animate_present: false,
                present_duration_ms: 0,
                reduce_motion: true,
            });
        }
        actions
    }

    /// Advances the migration state machine at `input.now_ms` using default covered vertical seam
    /// recall thresholds ([`CoveredSeamRecallConfig::default`]).
    pub fn tick(
        &mut self,
        topology: &MonitorTopology,
        cfg: &DockMigrationConfig,
        input: DockMigrationInput<'_>,
    ) -> Vec<DockMigrationAction> {
        self.tick_with_seam_config(topology, cfg, &CoveredSeamRecallConfig::default(), input)
    }

    /// Advances the migration state machine at `input.now_ms` with explicit covered vertical seam
    /// recall thresholds (`seam_cfg`).
    pub fn tick_with_seam_config(
        &mut self,
        topology: &MonitorTopology,
        cfg: &DockMigrationConfig,
        seam_cfg: &CoveredSeamRecallConfig,
        input: DockMigrationInput<'_>,
    ) -> Vec<DockMigrationAction> {
        let mut actions = self.on_topology_changed(topology, cfg);

        match self.phase {
            DockMigrationPhase::RetractOld {
                from_hmonitor: _,
                to_hmonitor,
                started_ms,
                duration_ms,
            } => {
                if let Some((cx, cy)) = input.cursor_px {
                    self.last_cursor = Some((cx, cy, input.now_ms));
                }
                if input.now_ms.saturating_sub(started_ms) >= duration_ms {
                    if let Some(&target) = topology.find_by_hmonitor(to_hmonitor) {
                        let present_ms = if cfg.reduce_motion {
                            cfg.reduce_motion_fade_ms.min(80)
                        } else {
                            cfg.present_ms
                        };
                        self.active_dock_monitor = target.hmonitor;
                        self.phase = DockMigrationPhase::PresentNew {
                            hmonitor: target.hmonitor,
                            started_ms: input.now_ms,
                            duration_ms: present_ms,
                        };
                        actions.push(DockMigrationAction::RepositionToMonitor {
                            target,
                            animate_present: true,
                            present_duration_ms: present_ms,
                            reduce_motion: cfg.reduce_motion,
                        });
                    } else {
                        self.phase = DockMigrationPhase::Idle;
                    }
                }
                return actions;
            }
            DockMigrationPhase::PresentNew {
                hmonitor,
                started_ms,
                duration_ms,
            } => {
                if input.now_ms.saturating_sub(started_ms) >= duration_ms {
                    self.phase = DockMigrationPhase::Idle;
                    actions.push(DockMigrationAction::FinishPresent { hmonitor });
                } else {
                    if let Some((cx, cy)) = input.cursor_px {
                        self.last_cursor = Some((cx, cy, input.now_ms));
                    }
                    return actions;
                }
            }
            DockMigrationPhase::Idle => {}
        }

        // Cross-monitor bottom summon is only active for `Bottom` edge + `separate_spaces == true`.
        if topology
            .locked_dock_monitor(cfg.edge, cfg.separate_spaces)
            .is_some()
            || topology.len() <= 1
        {
            self.dwell = None;
            if let Some((cx, cy)) = input.cursor_px {
                self.last_cursor = Some((cx, cy, input.now_ms));
            }
            return actions;
        }

        // Guard 2: never steal Dock while any mouse button is pressed or an external window is moving/resizing.
        if input.mouse_button_down || input.window_movesize_active {
            self.dwell = None;
            if let Some((cx, cy)) = input.cursor_px {
                self.last_cursor = Some((cx, cy, input.now_ms));
            }
            return actions;
        }

        let Some((cx, cy)) = input.cursor_px else {
            self.dwell = None;
            return actions;
        };

        let Some(&target) = topology.monitor_at_point(cx, cy) else {
            self.dwell = None;
            self.last_cursor = Some((cx, cy, input.now_ms));
            return actions;
        };

        // Measure signed horizontal & vertical cursor velocity in target monitor DIP/s using
        // overflow-safe `i64` coordinate deltas (safe for negative left/upper display coordinates).
        let scale = target.metrics.scale.max(0.5);
        let (vx_dip_per_sec, vy_dip_per_sec) = if let Some((px, py, pms)) = self.last_cursor {
            compute_cursor_velocity_dip_per_sec((px, py), pms, (cx, cy), input.now_ms, scale)
        } else {
            (0.0, 0.0)
        };
        let horizontal_speed_dip_per_sec = vx_dip_per_sec.abs();
        self.last_cursor = Some((cx, cy, input.now_ms));

        if target.hmonitor == self.active_dock_monitor {
            self.dwell = None;
            return actions;
        }

        let (target_left, _, target_right, target_bottom) = target.metrics.monitor_rect_px();
        let target_is_fullscreen = input.fullscreen_monitors.contains(&target.hmonitor);
        let triggered = match topology.classify_bottom_edge(target.hmonitor, cx) {
            BottomEdgeKind::OutsideMonitor => {
                self.dwell = None;
                return actions;
            }
            BottomEdgeKind::ExposedHardEdge => {
                // Exposed outer bottom edge: require 2px hard edge strip & horizontal sweep guard.
                let in_bottom_2px = cy >= target_bottom.saturating_sub(2) && cy < target_bottom;
                if !in_bottom_2px || horizontal_speed_dip_per_sec >= cfg.max_horizontal_sweep_dip_per_sec {
                    self.dwell = None;
                    return actions;
                }

                let push_dip = if !input.raw_mouse_is_absolute && input.raw_mouse_dy_px > 0 {
                    (input.raw_mouse_dy_px as f32) / scale
                } else {
                    0.0
                };

                let cand = match self.dwell {
                    Some(mut prev) if prev.hmonitor == target.hmonitor && !prev.covered_seam_mode => {
                        if push_dip > 0.0 {
                            if let Some(s) = prev.overpush_started_ms
                                && !target_is_fullscreen
                                && input.now_ms.saturating_sub(s) >= cfg.overpush_window_ms
                            {
                                prev.overpush_started_ms = Some(input.now_ms);
                                prev.accumulated_overpush_dip = 0.0;
                            }
                            if prev.overpush_started_ms.is_none() {
                                prev.overpush_started_ms = Some(input.now_ms);
                            }
                            prev.accumulated_overpush_dip += push_dip;
                        }
                        prev
                    }
                    _ => DwellCandidate {
                        hmonitor: target.hmonitor,
                        started_ms: input.now_ms,
                        overpush_started_ms: (push_dip > 0.0).then_some(input.now_ms),
                        accumulated_overpush_dip: push_dip,
                        covered_seam_mode: false,
                    },
                };
                self.dwell = Some(cand);

                let dwell_ms = input.now_ms.saturating_sub(cand.started_ms);
                if target_is_fullscreen {
                    let rel_ok = !input.raw_mouse_is_absolute
                        && cand.accumulated_overpush_dip >= cfg.fullscreen_overpush_threshold_dip;
                    rel_ok || dwell_ms >= cfg.fullscreen_summon_dwell_ms
                } else {
                    let burst_ms = cand
                        .overpush_started_ms
                        .map_or(u64::MAX, |s| input.now_ms.saturating_sub(s));
                    let rel_ok = !input.raw_mouse_is_absolute
                        && cand.accumulated_overpush_dip >= cfg.overpush_threshold_dip
                        && burst_ms < cfg.overpush_window_ms;
                    rel_ok || dwell_ms >= cfg.summon_dwell_ms
                }
            }
            BottomEdgeKind::CoveredVerticalSeam { .. } => {
                // Covered vertical seam above a lower stacked monitor:
                // 1. Must lie strictly within `[mon.bottom - 5 DIP, mon.bottom)`.
                // 2. Fast downward pass-through (`vy > 100 DIP/s`) and speeds outside
                //    `(|vy| <= 75 DIP/s && |vx| <= 320 DIP/s)` stay 100% silent & reset dwell.
                // 3. Relative downward overpush is disabled on covered seams; only deliberate slow
                //    continuous hover dwell (`>= 220 ms`, or fullscreen dwell if fullscreen) recalls.
                let in_covered_seam = is_cursor_in_covered_seam_band_with_dip(
                    (cx, cy),
                    target_left,
                    target_right,
                    target_bottom,
                    scale,
                    seam_cfg.seam_strip_dip,
                );
                if !in_covered_seam
                    || classify_covered_seam_motion_with_config(
                        vx_dip_per_sec,
                        vy_dip_per_sec,
                        seam_cfg,
                    ) != CoveredSeamMotion::DeliberateSlowHover
                {
                    self.dwell = None;
                    return actions;
                }

                let cand = match self.dwell {
                    Some(prev) if prev.hmonitor == target.hmonitor && prev.covered_seam_mode => prev,
                    _ => DwellCandidate {
                        hmonitor: target.hmonitor,
                        started_ms: input.now_ms,
                        overpush_started_ms: None,
                        accumulated_overpush_dip: 0.0,
                        covered_seam_mode: true,
                    },
                };
                self.dwell = Some(cand);

                let required_dwell_ms = if target_is_fullscreen {
                    cfg.fullscreen_summon_dwell_ms.max(seam_cfg.dwell_ms)
                } else {
                    seam_cfg.dwell_ms
                };
                input.now_ms.saturating_sub(cand.started_ms) >= required_dwell_ms
            }
        };

        if !triggered {
            return actions;
        }

        // Trigger single-HWND migration sequence: CloseTransientOverlays -> RetractOld -> Reposition -> PresentNew.
        self.dwell = None;
        actions.push(DockMigrationAction::CloseTransientOverlays);
        let retract_ms = if input.dock_currently_visible && !cfg.reduce_motion {
            cfg.retract_ms
        } else {
            0
        };
        if retract_ms == 0 {
            let present_ms = if cfg.reduce_motion {
                cfg.reduce_motion_fade_ms.min(80)
            } else {
                cfg.present_ms
            };
            self.active_dock_monitor = target.hmonitor;
            self.phase = DockMigrationPhase::PresentNew {
                hmonitor: target.hmonitor,
                started_ms: input.now_ms,
                duration_ms: present_ms,
            };
            actions.push(DockMigrationAction::RepositionToMonitor {
                target,
                animate_present: true,
                present_duration_ms: present_ms,
                reduce_motion: cfg.reduce_motion,
            });
        } else {
            let from_hmon = self.active_dock_monitor;
            self.phase = DockMigrationPhase::RetractOld {
                from_hmonitor: from_hmon,
                to_hmonitor: target.hmonitor,
                started_ms: input.now_ms,
                duration_ms: retract_ms,
            };
            actions.push(DockMigrationAction::BeginRetractOld {
                from_hmonitor: from_hmon,
                to_hmonitor: target.hmonitor,
                duration_ms: retract_ms,
            });
        }

        actions
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dual_horizontal_mixed_dpi() -> (MonitorTopology, DisplayDescriptor, DisplayDescriptor) {
        let primary = DisplayDescriptor::from_raw(0x1001, 0, 0, 2560, 1440, 144, true);
        let right = DisplayDescriptor::from_raw(0x2002, 2560, 0, 4480, 1080, 96, false);
        (MonitorTopology::from_descriptors(vec![right, primary]), primary, right)
    }

    #[test]
    fn horizontal_mixed_dpi_exposed_edges_and_edge_locking() {
        let (topo, primary, right) = dual_horizontal_mixed_dpi();
        assert_eq!(topo.len(), 2);
        assert!(topo.is_exposed_bottom_edge(primary.hmonitor, 0));
        assert!(topo.is_exposed_bottom_edge(primary.hmonitor, 1280));
        assert!(topo.is_exposed_bottom_edge(primary.hmonitor, 2559));
        assert!(!topo.is_exposed_bottom_edge(primary.hmonitor, 2560));

        assert!(topo.is_exposed_bottom_edge(right.hmonitor, 2560));
        assert!(topo.is_exposed_bottom_edge(right.hmonitor, 3600));
        assert!(topo.is_exposed_bottom_edge(right.hmonitor, 4479));
        assert!(!topo.is_exposed_bottom_edge(right.hmonitor, 2559));

        assert_eq!(
            topo.locked_dock_monitor(DockEdge::Left, true),
            Some(primary.hmonitor)
        );
        assert_eq!(
            topo.locked_dock_monitor(DockEdge::Right, true),
            Some(right.hmonitor)
        );
        assert_eq!(
            topo.locked_dock_monitor(DockEdge::Bottom, false),
            Some(primary.hmonitor)
        );
        assert_eq!(topo.locked_dock_monitor(DockEdge::Bottom, true), None);
    }

    #[test]
    fn vertical_stacked_and_overhanging_exposed_bottom_edge_rules() {
        // Case A: Upper `[0, -1080, 1920, 0]` completely above lower `[0, 0, 2560, 1440]`
        let upper = DisplayDescriptor::from_raw(0xA001, 0, -1080, 1920, 0, 96, false);
        let lower = DisplayDescriptor::from_raw(0xB002, 0, 0, 2560, 1440, 144, true);
        let topo_a = MonitorTopology::from_descriptors(vec![upper, lower]);
        for x in [0, 500, 1919] {
            assert!(
                !topo_a.is_exposed_bottom_edge(upper.hmonitor, x),
                "aligned upper bottom edge at x={x} must NOT be exposed"
            );
        }
        for x in [0, 1280, 2559] {
            assert!(
                topo_a.is_exposed_bottom_edge(lower.hmonitor, x),
                "lower monitor bottom edge at x={x} must be exposed"
            );
        }

        // Case B: Wider ultrawide upper `[0, -1080, 3440, 0]` over `[0, 0, 1920, 1440]`
        let ultrawide_upper = DisplayDescriptor::from_raw(0xA003, 0, -1080, 3440, 0, 120, false);
        let narrow_lower = DisplayDescriptor::from_raw(0xB004, 0, 0, 1920, 1440, 96, true);
        let topo_b = MonitorTopology::from_descriptors(vec![ultrawide_upper, narrow_lower]);
        for x in [0, 960, 1919] {
            assert!(
                !topo_b.is_exposed_bottom_edge(ultrawide_upper.hmonitor, x),
                "overlapped region x={x} must be false"
            );
        }
        for x in [1920, 2600, 3439] {
            assert!(
                topo_b.is_exposed_bottom_edge(ultrawide_upper.hmonitor, x),
                "overhanging region x={x} must be true"
            );
        }
    }

    #[test]
    fn migration_controller_guards_dwell_push_fullscreen_reduce_motion_and_hot_unplug() {
        let (topo, primary, right) = dual_horizontal_mixed_dpi();
        let mut ctrl = DockMigrationController::new(primary.hmonitor);
        let cfg = DockMigrationConfig::default();

        // 1a. Mouse button held down for 500 ms at right monitor bottom edge -> ZERO migration.
        for t in [100_u64, 300, 600] {
            let acts = ctrl.tick(
                &topo,
                &cfg,
                DockMigrationInput {
                    now_ms: t,
                    cursor_px: Some((3400, 1079)),
                    raw_mouse_dy_px: 40,
                    raw_mouse_is_absolute: false,
                    mouse_button_down: true,
                    window_movesize_active: false,
                    dock_currently_visible: true,
                    fullscreen_monitors: &[],
                },
            );
            assert!(acts.is_empty(), "drag guard failed at t={t}: {acts:?}");
            assert_eq!(ctrl.active_dock_monitor(), primary.hmonitor);
        }

        // 1b. External window inside EVENT_SYSTEM_MOVESIZE -> ZERO migration even without mouse down.
        let acts_movesize = ctrl.tick(
            &topo,
            &cfg,
            DockMigrationInput {
                now_ms: 650,
                cursor_px: Some((3400, 1079)),
                raw_mouse_dy_px: 40,
                raw_mouse_is_absolute: false,
                mouse_button_down: false,
                window_movesize_active: true,
                dock_currently_visible: true,
                fullscreen_monitors: &[],
            },
        );
        assert!(acts_movesize.is_empty());

        // 2. Fast horizontal sweep (> 500 DIP/s) -> ZERO migration.
        let _ = ctrl.tick(
            &topo,
            &cfg,
            DockMigrationInput {
                now_ms: 700,
                cursor_px: Some((2600, 1079)),
                raw_mouse_dy_px: 0,
                raw_mouse_is_absolute: false,
                mouse_button_down: false,
                window_movesize_active: false,
                dock_currently_visible: true,
                fullscreen_monitors: &[],
            },
        );
        let acts_sweep = ctrl.tick(
            &topo,
            &cfg,
            DockMigrationInput {
                now_ms: 720,
                cursor_px: Some((3200, 1079)), // 600 px in 20 ms = 30,000 DIP/s
                raw_mouse_dy_px: 0,
                raw_mouse_is_absolute: false,
                mouse_button_down: false,
                window_movesize_active: false,
                dock_currently_visible: true,
                fullscreen_monitors: &[],
            },
        );
        assert!(acts_sweep.is_empty());

        // 3. Standard 200 ms static dwell -> RetractOld(95ms) -> RepositionToMonitor -> PresentNew(210ms).
        assert!(
            ctrl.tick(
                &topo,
                &cfg,
                DockMigrationInput {
                    now_ms: 1000,
                    cursor_px: Some((3205, 1079)),
                    raw_mouse_dy_px: 0,
                    raw_mouse_is_absolute: false,
                    mouse_button_down: false,
                    window_movesize_active: false,
                    dock_currently_visible: true,
                    fullscreen_monitors: &[],
                }
            )
            .is_empty()
        );
        assert!(
            ctrl.tick(
                &topo,
                &cfg,
                DockMigrationInput {
                    now_ms: 1199,
                    cursor_px: Some((3205, 1079)),
                    raw_mouse_dy_px: 0,
                    raw_mouse_is_absolute: false,
                    mouse_button_down: false,
                    window_movesize_active: false,
                    dock_currently_visible: true,
                    fullscreen_monitors: &[],
                }
            )
            .is_empty()
        );
        let start_acts = ctrl.tick(
            &topo,
            &cfg,
            DockMigrationInput {
                now_ms: 1200,
                cursor_px: Some((3205, 1079)),
                raw_mouse_dy_px: 0,
                raw_mouse_is_absolute: false,
                mouse_button_down: false,
                window_movesize_active: false,
                dock_currently_visible: true,
                fullscreen_monitors: &[],
            },
        );
        assert_eq!(
            start_acts,
            vec![
                DockMigrationAction::CloseTransientOverlays,
                DockMigrationAction::BeginRetractOld {
                    from_hmonitor: primary.hmonitor,
                    to_hmonitor: right.hmonitor,
                    duration_ms: 95,
                }
            ]
        );
        let repo_acts = ctrl.tick(
            &topo,
            &cfg,
            DockMigrationInput {
                now_ms: 1200 + 95,
                cursor_px: Some((3205, 1079)),
                raw_mouse_dy_px: 0,
                raw_mouse_is_absolute: false,
                mouse_button_down: false,
                window_movesize_active: false,
                dock_currently_visible: true,
                fullscreen_monitors: &[],
            },
        );
        assert_eq!(
            repo_acts,
            vec![DockMigrationAction::RepositionToMonitor {
                target: right,
                animate_present: true,
                present_duration_ms: 210,
                reduce_motion: false,
            }]
        );
        assert_eq!(ctrl.active_dock_monitor(), right.hmonitor);
        let finish_acts = ctrl.tick(
            &topo,
            &cfg,
            DockMigrationInput {
                now_ms: 1200 + 95 + 210,
                cursor_px: Some((3205, 1079)),
                raw_mouse_dy_px: 0,
                raw_mouse_is_absolute: false,
                mouse_button_down: false,
                window_movesize_active: false,
                dock_currently_visible: true,
                fullscreen_monitors: &[],
            },
        );
        assert_eq!(
            finish_acts,
            vec![DockMigrationAction::FinishPresent {
                hmonitor: right.hmonitor
            }]
        );
        assert!(!ctrl.is_migrating());

        // 4. Downward relative overpush (ΣΔy >= 20 DIP on 150% primary = 30px within < 80ms) accelerates back;
        // Reduce Motion skips retract (0 ms). Note: at 1.5x, 21px = 14 DIP (<20), +15px = 24 DIP (>=20)!
        let rm_cfg = DockMigrationConfig {
            reduce_motion: true,
            reduce_motion_fade_ms: 70,
            ..cfg
        };
        assert!(
            ctrl.tick(
                &topo,
                &rm_cfg,
                DockMigrationInput {
                    now_ms: 2000,
                    cursor_px: Some((1280, 1439)),
                    raw_mouse_dy_px: 21,
                    raw_mouse_is_absolute: false,
                    mouse_button_down: false,
                    window_movesize_active: false,
                    dock_currently_visible: true,
                    fullscreen_monitors: &[],
                }
            )
            .is_empty()
        );
        let fast_acts = ctrl.tick(
            &topo,
            &rm_cfg,
            DockMigrationInput {
                now_ms: 2050,
                cursor_px: Some((1280, 1439)),
                raw_mouse_dy_px: 15,
                raw_mouse_is_absolute: false,
                mouse_button_down: false,
                window_movesize_active: false,
                dock_currently_visible: true,
                fullscreen_monitors: &[],
            },
        );
        assert_eq!(
            fast_acts,
            vec![
                DockMigrationAction::CloseTransientOverlays,
                DockMigrationAction::RepositionToMonitor {
                    target: primary,
                    animate_present: true,
                    present_duration_ms: 70,
                    reduce_motion: true,
                }
            ]
        );
        let _ = ctrl.tick(
            &topo,
            &rm_cfg,
            DockMigrationInput {
                now_ms: 2200,
                cursor_px: Some((1280, 1439)),
                raw_mouse_dy_px: 0,
                raw_mouse_is_absolute: false,
                mouse_button_down: false,
                window_movesize_active: false,
                dock_currently_visible: true,
                fullscreen_monitors: &[],
            },
        );

        // 5. Fullscreen target monitor: Channel B / absolute mode locks strictly until 450 ms dwell,
        // while intentional relative overpush (>= 26 DIP) can intentionally summon immediately.
        assert!(
            ctrl.tick(
                &topo,
                &cfg,
                DockMigrationInput {
                    now_ms: 3000,
                    cursor_px: Some((3400, 1079)),
                    raw_mouse_dy_px: 50,
                    raw_mouse_is_absolute: true,
                    mouse_button_down: false,
                    window_movesize_active: false,
                    dock_currently_visible: false,
                    fullscreen_monitors: &[right.hmonitor],
                }
            )
            .is_empty()
        );
        assert!(
            ctrl.tick(
                &topo,
                &cfg,
                DockMigrationInput {
                    now_ms: 3449,
                    cursor_px: Some((3400, 1079)),
                    raw_mouse_dy_px: 0,
                    raw_mouse_is_absolute: true,
                    mouse_button_down: false,
                    window_movesize_active: false,
                    dock_currently_visible: false,
                    fullscreen_monitors: &[right.hmonitor],
                }
            )
            .is_empty()
        );
        let fs_acts = ctrl.tick(
            &topo,
            &cfg,
            DockMigrationInput {
                now_ms: 3450,
                cursor_px: Some((3400, 1079)),
                raw_mouse_dy_px: 0,
                raw_mouse_is_absolute: true,
                mouse_button_down: false,
                window_movesize_active: false,
                dock_currently_visible: false,
                fullscreen_monitors: &[right.hmonitor],
            },
        );
        assert_eq!(ctrl.active_dock_monitor(), right.hmonitor);
        assert!(matches!(
            fs_acts.as_slice(),
            [
                DockMigrationAction::CloseTransientOverlays,
                DockMigrationAction::RepositionToMonitor {
                    animate_present: true,
                    ..
                }
            ]
        ));

        // 6. Hot-unplug active secondary monitor (`right`) -> immediate no-animation snap back to primary!
        let primary_only = MonitorTopology::from_descriptors(vec![primary]);
        let unplug_acts = ctrl.on_topology_changed(&primary_only, &cfg);
        assert_eq!(ctrl.active_dock_monitor(), primary.hmonitor);
        assert_eq!(
            unplug_acts,
            vec![
                DockMigrationAction::CloseTransientOverlays,
                DockMigrationAction::RepositionToMonitor {
                    target: primary,
                    animate_present: false,
                    present_duration_ms: 0,
                    reduce_motion: true,
                }
            ]
        );
    }

    #[test]
    fn win11_dock_suite1_topology_mixed_dpi_overhang_locks_and_unplug() {
        use crate::window_tracker::usable_desktop_rect_for_monitor;
        use windows::Win32::Foundation::RECT;

        // 1. Mixed-DPI 150% primary (2560x1440) + 100% secondary (1920x1080):
        //    Dock reserve deducted ONLY on `active_dock_monitor` when `!auto_hide`.
        let (topo, primary, right) = dual_horizontal_mixed_dpi();
        let rc_p = RECT {
            left: 0,
            top: 0,
            right: 2560,
            bottom: 1440,
        };
        let rc_r = RECT {
            left: 2560,
            top: 0,
            right: 4480,
            bottom: 1080,
        };

        let p_active = usable_desktop_rect_for_monitor(
            primary.hmonitor,
            rc_p,
            primary.hmonitor,
            42,
            105,
            false,
        );
        let r_inactive = usable_desktop_rect_for_monitor(
            right.hmonitor,
            rc_r,
            primary.hmonitor,
            28,
            70,
            false,
        );
        assert_eq!(p_active.top, 42);
        assert_eq!(p_active.bottom, 1440 - 105);
        assert_eq!(r_inactive.top, 28);
        assert_eq!(r_inactive.bottom, 1080);

        let p_after = usable_desktop_rect_for_monitor(
            primary.hmonitor,
            rc_p,
            right.hmonitor,
            42,
            105,
            false,
        );
        let r_after = usable_desktop_rect_for_monitor(
            right.hmonitor,
            rc_r,
            right.hmonitor,
            28,
            70,
            false,
        );
        assert_eq!(p_after.bottom, 1440);
        assert_eq!(r_after.bottom, 1080 - 70);

        let r_autohide = usable_desktop_rect_for_monitor(
            right.hmonitor,
            rc_r,
            right.hmonitor,
            28,
            70,
            true,
        );
        assert_eq!(r_autohide.bottom, 1080);

        // 2. Vertical aligned stack: upper bottom edge is completely unexposed.
        let top_mon = DisplayDescriptor::from_raw(0xA1, 0, 0, 1920, 1080, 96, true);
        let bot_mon = DisplayDescriptor::from_raw(0xA2, 0, 1080, 1920, 2160, 96, false);
        let v_topo = MonitorTopology::from_descriptors(vec![top_mon, bot_mon]);
        assert!(!v_topo.is_exposed_bottom_edge(top_mon.hmonitor, 0));
        assert!(!v_topo.is_exposed_bottom_edge(top_mon.hmonitor, 960));
        assert!(!v_topo.is_exposed_bottom_edge(top_mon.hmonitor, 1919));
        assert!(v_topo.is_exposed_bottom_edge(bot_mon.hmonitor, 960));

        // 3. Ultrawide-above-narrow staggered overhang: overlapped [0, 1920) is false, overhang >= 1920 is true.
        let wide = DisplayDescriptor::from_raw(0xB1, 0, 0, 3440, 1440, 96, true);
        let narrow = DisplayDescriptor::from_raw(0xB2, 0, 1440, 1920, 2520, 96, false);
        let o_topo = MonitorTopology::from_descriptors(vec![wide, narrow]);
        assert!(!o_topo.is_exposed_bottom_edge(wide.hmonitor, 500));
        assert!(!o_topo.is_exposed_bottom_edge(wide.hmonitor, 1919));
        assert!(o_topo.is_exposed_bottom_edge(wide.hmonitor, 1920));
        assert!(o_topo.is_exposed_bottom_edge(wide.hmonitor, 3000));

        // 4. Left / Right / !separate_spaces edge locks & secondary unplug fallback.
        let leftmost = DisplayDescriptor::from_raw(0xC1, -1920, 0, 0, 1080, 96, false);
        let tri = MonitorTopology::from_descriptors(vec![leftmost, primary, right]);
        assert_eq!(
            tri.resolve_active_dock_monitor(primary.hmonitor, DockEdge::Left, true)
                .map(|d| d.hmonitor),
            Some(leftmost.hmonitor)
        );
        assert_eq!(
            tri.resolve_active_dock_monitor(primary.hmonitor, DockEdge::Right, true)
                .map(|d| d.hmonitor),
            Some(right.hmonitor)
        );
        assert_eq!(
            tri.resolve_active_dock_monitor(right.hmonitor, DockEdge::Bottom, false)
                .map(|d| d.hmonitor),
            Some(primary.hmonitor)
        );

        let mut ctrl = DockMigrationController::new(right.hmonitor);
        let unplug = ctrl.on_topology_changed(&topo, &DockMigrationConfig::default());
        assert!(unplug.is_empty());
        let unplug_removed = ctrl.on_topology_changed(
            &MonitorTopology::from_descriptors(vec![leftmost, primary]),
            &DockMigrationConfig::default(),
        );
        assert_eq!(ctrl.active_dock_monitor(), primary.hmonitor);
        assert!(matches!(
            unplug_removed.as_slice(),
            [
                DockMigrationAction::CloseTransientOverlays,
                DockMigrationAction::RepositionToMonitor {
                    animate_present: false,
                    present_duration_ms: 0,
                    ..
                }
            ]
        ));
    }
}

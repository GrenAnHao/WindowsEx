//! Multi-monitor lifecycle helpers enforcing macOS multi-display cardinality:
//! - `N` per-monitor `MenuBar`s (one primary + [`SecondaryMenuBarPlan`] for every non-primary display),
//! - `1` global singleton migrating `Dock` (no cloned secondary Dock windows).

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64};
use std::sync::{Mutex, RwLock};

use rune::{AppHandle, WindowHandle};
use shell_ui::{DockLayoutConfig, MenuBarBackdropMode, MenuBarState};
use shell_win32::{
    DisplayDescriptor, FullscreenOverlayPeek, FullscreenTransitionMachine, MonitorMetrics,
    MonitorTopology, MonitorWindowMode,
};

use crate::layout::{ShellWindowLayout, compute_shell_layout_from_metrics};

/// Debounce interval (ms) applied to `WM_DISPLAYCHANGE`, `WM_DPICHANGED`, and topology sync.
pub const MULTI_MONITOR_RECONCILE_DEBOUNCE_MS: u64 = 400;

/// Diff plan for reconciling independent non-primary `MenuBar` instances against live monitors.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SecondaryMenuBarPlan {
    pub add: Vec<DisplayDescriptor>,
    pub update: Vec<DisplayDescriptor>,
    pub remove: Vec<isize>,
}

/// Returns `true` when physical origin, physical pixel size, DPI, or scale factor changed across
/// displays or DPI hot-updates.
#[inline]
pub fn metrics_changed(prev: &MonitorMetrics, next: &MonitorMetrics) -> bool {
    prev.origin_phys != next.origin_phys
        || prev.size_phys != next.size_phys
        || prev.dpi != next.dpi
        || (prev.scale - next.scale).abs() > 1e-3
}

/// Plans independent non-primary `MenuBar` instances for every attached `!is_primary` monitor.
///
/// Unlike legacy secondary Docks, every active display always receives its own independent top
/// MenuBar regardless of `separate_spaces`.
pub fn plan_secondary_menubar_reconciliation(
    displays: &[DisplayDescriptor],
    existing: &HashMap<isize, MonitorMetrics>,
) -> SecondaryMenuBarPlan {
    let mut active_secondaries: HashMap<isize, DisplayDescriptor> = HashMap::new();
    let mut ordered_secondaries = Vec::new();
    for &desc in displays {
        if !desc.is_primary && desc.hmonitor != 0 && !active_secondaries.contains_key(&desc.hmonitor)
        {
            active_secondaries.insert(desc.hmonitor, desc);
            ordered_secondaries.push(desc);
        }
    }

    let mut remove: Vec<isize> = existing
        .keys()
        .copied()
        .filter(|hmon| !active_secondaries.contains_key(hmon))
        .collect();
    remove.sort_unstable();

    let mut add = Vec::new();
    let mut update = Vec::new();
    for desc in ordered_secondaries {
        match existing.get(&desc.hmonitor) {
            None => add.push(desc),
            Some(prev_metrics) if metrics_changed(prev_metrics, &desc.metrics) => {
                update.push(desc);
            }
            Some(_) => {}
        }
    }

    SecondaryMenuBarPlan {
        add,
        update,
        remove,
    }
}

/// Counts distinct non-zero non-primary displays that should host an independent secondary `MenuBar`.
pub fn expected_secondary_menubar_count(topology: &MonitorTopology) -> usize {
    let mut seen = HashSet::new();
    for desc in topology.monitors() {
        if !desc.is_primary && desc.hmonitor != 0 {
            seen.insert(desc.hmonitor);
        }
    }
    seen.len()
}

/// Returns `true` when the number of mounted secondary `MenuBar` windows disagrees with `topology`.
#[inline]
pub fn secondary_menubar_count_mismatch(
    topology: &MonitorTopology,
    mounted_secondary_menubars: usize,
) -> bool {
    expected_secondary_menubar_count(topology) != mounted_secondary_menubars
}

/// Returns `true` when either the cached monitor topology drifted from `live` (monitor added,
/// removed, re-ordered, handle rotated, geometry/DPI changed) OR the mounted secondary `MenuBar`
/// count disagrees with `live`.
#[inline]
pub fn topology_needs_reconcile(
    cached: &MonitorTopology,
    live: &MonitorTopology,
    mounted_secondary_menubars: usize,
) -> bool {
    cached.monitors() != live.monitors()
        || secondary_menubar_count_mismatch(live, mounted_secondary_menubars)
}

/// Generates a collision-free Rune window key `menubar_secondary_<hmonitor_hex>_<generation>`.
#[inline]
pub fn format_secondary_menubar_window_key(hmonitor: isize, generation: u64) -> String {
    format!("menubar_secondary_{:x}_{}", hmonitor as usize, generation)
}

/// Computes the shell layout for `metrics` and applies Dock icon count and sizing parameters.
#[inline]
pub fn compute_monitor_shell_layout(
    metrics: MonitorMetrics,
    app_count: usize,
    dock_cfg: DockLayoutConfig,
) -> ShellWindowLayout {
    compute_shell_layout_from_metrics(metrics).with_dock_layout_config(app_count, dock_cfg)
}

/// Resolves the unified [`MenuBarBackdropMode`] for a primary or secondary monitor, honoring
/// `reduce_transparency` and explicit `force_frosted_bar` in addition to maximized/non-floating
/// window presence.
#[inline]
pub fn resolve_menubar_backdrop_mode_with_frosted(
    primary_mode: MonitorWindowMode,
    monitor_mode: MonitorWindowMode,
    reduce_transparency: bool,
    force_frosted_bar: bool,
) -> MenuBarBackdropMode {
    if reduce_transparency
        || force_frosted_bar
        || primary_mode != MonitorWindowMode::NormalFloating
        || monitor_mode != MonitorWindowMode::NormalFloating
    {
        MenuBarBackdropMode::FrostedBar
    } else {
        MenuBarBackdropMode::TahoeTransparent
    }
}

/// Resolves the unified [`MenuBarBackdropMode`] for a primary or secondary monitor so that
/// whenever `reduce_transparency` is active, the primary monitor is frosted (e.g. hosts a
/// maximized/bottom-snapped window), or the target monitor itself hosts a non-floating window,
/// every visible MenuBar mounts the exact same `FrostedBar` (`HostBackdrop` + dark/light glass
/// tint) instead of dropping a secondary display into an unblurred transparent wash.
#[inline]
#[allow(dead_code)]
pub fn resolve_menubar_backdrop_mode(
    primary_mode: MonitorWindowMode,
    monitor_mode: MonitorWindowMode,
    reduce_transparency: bool,
) -> MenuBarBackdropMode {
    resolve_menubar_backdrop_mode_with_frosted(
        primary_mode,
        monitor_mode,
        reduce_transparency,
        false,
    )
}

/// Filters raw Win32 fullscreen monitor handles strictly to currently active display handles so
/// fullscreen isolation stays per-monitor.
#[allow(dead_code)]
pub fn filter_fullscreen_monitors(
    displays: &[DisplayDescriptor],
    fullscreen_hmonitors: &[isize],
) -> HashSet<isize> {
    let active: HashSet<isize> = displays.iter().map(|d| d.hmonitor).collect();
    fullscreen_hmonitors
        .iter()
        .copied()
        .filter(|h| active.contains(h))
        .collect()
}

/// Classification of a `>= 120 ms` coalesced single-window foreground location probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum ForegroundLocationUpdate {
    /// Foreground window stayed on `hmonitor`: update only `hmonitor` (`0` `EnumWindows`).
    SingleMonitor {
        hmonitor: isize,
        mode: MonitorWindowMode,
    },
    /// Foreground window jumped from `vacated_hmonitor` onto `new_hmonitor` (e.g. `Win+Shift+Left/Right`
    /// without `EVENT_SYSTEM_FOREGROUND` or `EVENT_SYSTEM_MOVESIZEEND`): both monitors must refresh
    /// so `vacated_hmonitor` never remains stuck in `BorderlessFullscreen` or `Win11MaximizedOrBottomSnap`.
    RelocatedAcrossMonitors {
        vacated_hmonitor: isize,
        new_hmonitor: isize,
        new_mode: MonitorWindowMode,
    },
}

/// Tracks `(fg_hwnd, fg_hmon)` across `FOREGROUND_LOCATION_DIRTY` probes to detect cross-monitor
/// keyboard window jumps (`Win+Shift+Left/Right`) without polling background windows.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub struct ForegroundLocationTracker {
    last_fg: Option<(isize, isize)>,
}

#[allow(dead_code)]
impl ForegroundLocationTracker {
    pub const fn new() -> Self {
        Self { last_fg: None }
    }

    #[inline]
    pub fn seed_focus_monitor(&mut self, focus_hmonitor: isize) {
        if focus_hmonitor != 0 {
            self.last_fg = Some((0, focus_hmonitor));
        } else {
            self.last_fg = None;
        }
    }

    #[inline]
    pub fn on_probe(
        &mut self,
        fg_hwnd: isize,
        fg_hmonitor: isize,
        mode: MonitorWindowMode,
    ) -> ForegroundLocationUpdate {
        let prev = self.last_fg;
        self.last_fg = Some((fg_hwnd, fg_hmonitor));
        if let Some((prev_hwnd, prev_hmon)) = prev
            && prev_hmon != 0
            && fg_hmonitor != 0
            && prev_hmon != fg_hmonitor
            && (prev_hwnd == 0 || prev_hwnd == fg_hwnd)
        {
            return ForegroundLocationUpdate::RelocatedAcrossMonitors {
                vacated_hmonitor: prev_hmon,
                new_hmonitor: fg_hmonitor,
                new_mode: mode,
            };
        }
        ForegroundLocationUpdate::SingleMonitor {
            hmonitor: fg_hmonitor,
            mode,
        }
    }
}

/// Coalescing `400 ms` debounce scheduler for topology changes (`WM_DISPLAYCHANGE` / `WM_DPICHANGED`).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub struct MultiMonitorReconcileScheduler {
    due_ms: Option<u64>,
}

#[allow(dead_code)]
impl MultiMonitorReconcileScheduler {
    pub const fn new() -> Self {
        Self { due_ms: None }
    }

    /// Schedules reconciliation at `now_ms + MULTI_MONITOR_RECONCILE_DEBOUNCE_MS`, resetting any
    /// prior pending deadline so bursts coalesce into a single rebuild.
    pub fn schedule_at(&mut self, now_ms: u64) {
        self.due_ms = Some(
            now_ms
                .saturating_add(MULTI_MONITOR_RECONCILE_DEBOUNCE_MS)
                .max(1),
        );
    }

    /// Marks reconciliation due immediately (e.g., startup or explicit hotkey trigger).
    pub fn schedule_immediate(&mut self) {
        self.due_ms = Some(1);
    }

    #[inline]
    pub fn has_pending(&self) -> bool {
        self.due_ms.is_some()
    }

    #[inline]
    pub fn is_due_at(&self, now_ms: u64) -> bool {
        self.due_ms.is_some_and(|due| now_ms >= due)
    }

    /// Consumes the due deadline and returns `true` when `now_ms >= due_ms`.
    pub fn take_due_at(&mut self, now_ms: u64) -> bool {
        if self.is_due_at(now_ms) {
            self.due_ms = None;
            true
        } else {
            false
        }
    }

    pub fn clear(&mut self) {
        self.due_ms = None;
    }
}

/// Runtime surface cardinality snapshot enforcing macOS rules (`1` global Dock + `N` MenuBars).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MultiMonitorSurfaceCounts {
    pub dock_surfaces: usize,
    pub menubar_surfaces: usize,
}

impl MultiMonitorSurfaceCounts {
    /// Asserts that exactly `1` singleton Dock surface and `N` per-monitor MenuBar surfaces are
    /// active for `active_monitor_count`.
    #[allow(dead_code)]
    pub fn assert_macos_cardinality(&self, active_monitor_count: usize) {
        assert_eq!(
            self.dock_surfaces, 1,
            "expected strictly 1 global singleton Dock surface, got {}",
            self.dock_surfaces
        );
        let expected_menubars = active_monitor_count.max(1);
        assert_eq!(
            self.menubar_surfaces, expected_menubars,
            "expected {expected_menubars} per-monitor MenuBar surfaces (1 per active display), got {}",
            self.menubar_surfaces
        );
    }
}

/// Runtime state and independent fullscreen peek machinery for one non-primary `MenuBar` window.
#[allow(dead_code)]
pub struct SecondaryMenuBarRuntime {
    pub hmonitor: isize,
    pub window_key: String,
    pub descriptor: RwLock<DisplayDescriptor>,
    pub layout: RwLock<ShellWindowLayout>,
    pub window_handle: WindowHandle,
    pub app_handle: AppHandle<MenuBarState>,
    pub menubar_hwnd: AtomicIsize,
    pub fullscreen_active: AtomicBool,
    pub fullscreen_peeking: AtomicBool,
    pub fs_machine: Mutex<FullscreenTransitionMachine>,
    pub fs_peek: Mutex<FullscreenOverlayPeek>,
    pub backdrop_mode: RwLock<MenuBarBackdropMode>,
    pub last_hide_self_heal_ms: AtomicU64,
}

#[allow(dead_code)]
impl SecondaryMenuBarRuntime {
    pub fn new(
        descriptor: DisplayDescriptor,
        window_key: String,
        layout: ShellWindowLayout,
        window_handle: WindowHandle,
        app_handle: AppHandle<MenuBarState>,
    ) -> Self {
        Self {
            hmonitor: descriptor.hmonitor,
            window_key,
            descriptor: RwLock::new(descriptor),
            layout: RwLock::new(layout),
            window_handle,
            app_handle,
            menubar_hwnd: AtomicIsize::new(0),
            fullscreen_active: AtomicBool::new(false),
            fullscreen_peeking: AtomicBool::new(false),
            fs_machine: Mutex::new(FullscreenTransitionMachine::new()),
            fs_peek: Mutex::new(FullscreenOverlayPeek::new()),
            backdrop_mode: RwLock::new(MenuBarBackdropMode::TahoeTransparent),
            last_hide_self_heal_ms: AtomicU64::new(0),
        }
    }

    pub fn current_descriptor(&self) -> DisplayDescriptor {
        *self.descriptor.read().unwrap_or_else(|e| e.into_inner())
    }

    pub fn current_layout(&self) -> ShellWindowLayout {
        *self.layout.read().unwrap_or_else(|e| e.into_inner())
    }

    pub fn update_layout(&self, layout: ShellWindowLayout) {
        *self.layout.write().unwrap_or_else(|e| e.into_inner()) = layout;
    }

    pub fn current_backdrop_mode(&self) -> MenuBarBackdropMode {
        *self.backdrop_mode.read().unwrap_or_else(|e| e.into_inner())
    }

    pub fn set_backdrop_mode(&self, mode: MenuBarBackdropMode) {
        *self.backdrop_mode.write().unwrap_or_else(|e| e.into_inner()) = mode;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desc(
        hmonitor: isize,
        is_primary: bool,
        origin: (i32, i32),
        size: (i32, i32),
        dpi: u32,
    ) -> DisplayDescriptor {
        DisplayDescriptor {
            hmonitor,
            is_primary,
            metrics: MonitorMetrics::from_raw(
                origin.0,
                origin.1,
                origin.0 + size.0,
                origin.1 + size.1,
                dpi,
            ),
        }
    }

    #[test]
    fn secondary_menubar_plan_adds_updates_removes_and_keys_are_unique() {
        let primary = desc(10, true, (0, 0), (2560, 1440), 144);
        let sec_b = desc(20, false, (2560, 0), (1920, 1080), 96);
        let sec_b_scaled = desc(20, false, (2560, 0), (1920, 1080), 120);
        let sec_c = desc(30, false, (-1920, 0), (1920, 1080), 96);

        let existing = HashMap::new();
        let p_add = plan_secondary_menubar_reconciliation(&[primary, sec_b], &existing);
        assert_eq!(p_add.add, vec![sec_b]);
        assert!(p_add.update.is_empty());
        assert!(p_add.remove.is_empty());

        let mut existing = HashMap::from([(20, sec_b.metrics)]);
        let p_noop = plan_secondary_menubar_reconciliation(&[primary, sec_b], &existing);
        assert!(p_noop.add.is_empty());
        assert!(p_noop.update.is_empty());
        assert!(p_noop.remove.is_empty());

        let p_upd = plan_secondary_menubar_reconciliation(&[primary, sec_b_scaled], &existing);
        assert!(p_upd.add.is_empty());
        assert_eq!(p_upd.update, vec![sec_b_scaled]);
        assert!(p_upd.remove.is_empty());

        existing.insert(99, sec_c.metrics);
        let p_swap = plan_secondary_menubar_reconciliation(&[primary, sec_b, sec_c], &existing);
        assert_eq!(p_swap.add, vec![sec_c]);
        assert_eq!(p_swap.remove, vec![99]);

        let k1 = format_secondary_menubar_window_key(20, 1);
        let k2 = format_secondary_menubar_window_key(20, 2);
        assert!(k1.starts_with("menubar_secondary_"));
        assert_ne!(k1, k2);
    }

    #[test]
    fn scheduler_debounce_fullscreen_filter_and_cardinality_contracts() {
        let mut sched = MultiMonitorReconcileScheduler::new();
        assert!(!sched.has_pending());
        sched.schedule_at(1000);
        assert!(sched.has_pending());
        sched.schedule_at(1250);
        assert!(!sched.is_due_at(1250 + MULTI_MONITOR_RECONCILE_DEBOUNCE_MS - 1));
        assert!(sched.take_due_at(1250 + MULTI_MONITOR_RECONCILE_DEBOUNCE_MS));
        assert!(!sched.has_pending());

        sched.schedule_immediate();
        assert!(sched.take_due_at(10));
        sched.schedule_at(500);
        sched.clear();
        assert!(!sched.has_pending());

        let m1 = desc(10, true, (0, 0), (2560, 1440), 144);
        let m2 = desc(20, false, (2560, 0), (1920, 1080), 96);
        let fs = filter_fullscreen_monitors(&[m1, m2], &[20, 999]);
        assert_eq!(fs, HashSet::from([20]));

        let counts = MultiMonitorSurfaceCounts {
            dock_surfaces: 1,
            menubar_surfaces: 2,
        };
        counts.assert_macos_cardinality(2);
    }

    #[test]
    fn three_monitor_real_topology_menubar_reconciliation_and_dock_hard_wall() {
        use shell_compositor::RectPx;

        let right_primary = desc(0x101, true, (0, 0), (2560, 1440), 144);
        let left_secondary = desc(0x202, false, (-1920, 0), (1920, 1080), 96);
        let bottom_secondary = desc(0x303, false, (0, 1440), (1920, 1080), 96);
        let displays = [right_primary, left_secondary, bottom_secondary];

        let plan = plan_secondary_menubar_reconciliation(&displays, &HashMap::new());
        assert_eq!(plan.add.len(), 2, "must spawn independent MenuBars on both secondary displays");
        assert!(plan.update.is_empty());
        assert!(plan.remove.is_empty());

        let counts = MultiMonitorSurfaceCounts {
            dock_surfaces: 1,
            menubar_surfaces: 1 + plan.add.len(),
        };
        counts.assert_macos_cardinality(3);

        let primary_layout =
            compute_monitor_shell_layout(right_primary.metrics, 8, DockLayoutConfig::default());
        let left_layout =
            compute_monitor_shell_layout(left_secondary.metrics, 8, DockLayoutConfig::default());
        let bottom_layout =
            compute_monitor_shell_layout(bottom_secondary.metrics, 8, DockLayoutConfig::default());

        // Primary Dock hard bottom wall: y + h == 1440 (0 px intrusion into bottom secondary [1440..2520]).
        let (_, py, _, ph) = primary_layout
            .dock_hwnd_target_rect_px()
            .expect("primary dock rect");
        assert_eq!(py + ph, 1440);

        // Left secondary Dock negative-X bounds & bottom wall: [-1920..0], y + h == 1080.
        let (lx, ly, lw, lh) = left_layout
            .dock_hwnd_target_rect_px()
            .expect("left dock rect");
        assert!(lx >= -1920 && lx + lw <= 0);
        assert_eq!(ly + lh, 1080);

        // Both secondary MenuBars must position at their display origins while keeping local
        // client interactive hit rects strictly at (0, 0, w, h).
        assert_eq!(left_layout.menubar_pos_px, (-1920, 0));
        assert_eq!(left_layout.menubar_size_px, (1920, 28));
        assert_eq!(
            left_layout.menubar_interactive_client_rect_px(),
            RectPx::new(0, 0, 1920, 28)
        );

        assert_eq!(bottom_layout.menubar_pos_px, (0, 1440));
        assert_eq!(bottom_layout.menubar_size_px, (1920, 28));
        assert_eq!(
            bottom_layout.menubar_interactive_client_rect_px(),
            RectPx::new(0, 0, 1920, 28)
        );
    }

    #[test]
    fn topology_needs_reconcile_detects_hotplug_unplug_handle_rotation_and_mount_mismatch() {
        let p1 = desc(0x1005c, true, (0, 0), (2560, 1440), 96);
        let p1_rotated = desc(0x1cc10b13, true, (0, 0), (2560, 1440), 96);
        let s1 = desc(0x20001, false, (2560, 0), (2442, 1290), 144);

        let single = MonitorTopology::from_descriptors(vec![p1]);
        let dual = MonitorTopology::from_descriptors(vec![p1, s1]);
        let single_rotated = MonitorTopology::from_descriptors(vec![p1_rotated]);

        assert!(!topology_needs_reconcile(&single, &single, 0));
        assert!(topology_needs_reconcile(&single, &dual, 0));
        assert!(topology_needs_reconcile(&dual, &single, 1));
        assert!(topology_needs_reconcile(&single, &single_rotated, 0));
        assert!(topology_needs_reconcile(&dual, &dual, 0));
        assert!(!topology_needs_reconcile(&dual, &dual, 1));
    }
}

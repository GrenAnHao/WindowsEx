//! Dock window MRU sequence tracking, press-time foreground snapshots, cold-launch/tray
//! guards, and `DockClickInput` construction.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use shell_ui::is_virtual_apps_launcher_id;
use shell_win32::{
    DockAppEntry, DockClickInput, DockModifiers, DockSnapshot, DockWindowInfo, OtherAppWindows,
    get_foreground_info, is_hwnd_app_hidden,
};

use super::hit_test::DockSlotHit;
use crate::state::runtime::ShellRuntime;

/// Tracks monotonic activation & minimization sequence numbers across `WindowTracker` snapshots
/// so Dock click branches B1 / C / `Alt+Click` pick the exact MRU windows deterministically.
#[derive(Debug, Default)]
pub struct DockWindowSeqTracker {
    seq: u64,
    active_seq: HashMap<isize, u64>,
    minimized_seq: HashMap<isize, u64>,
    last_minimized_state: HashMap<isize, bool>,
    last_fg_hwnd: isize,
    current_fg_app_id: Option<String>,
    prev_fg_app_id: Option<String>,
}

impl DockWindowSeqTracker {
    pub fn observe_snapshot(&mut self, snap: &DockSnapshot) {
        let mut live_hwnds = HashSet::new();
        let fg_hwnd = snap.foreground.hwnd;
        let mut fg_app_id: Option<String> = None;

        for app in &snap.apps {
            let app_owns_fg = fg_hwnd != 0
                && (app.hwnds.contains(&fg_hwnd) || app.windows.iter().any(|w| w.hwnd == fg_hwnd));
            if app_owns_fg {
                fg_app_id = Some(app.app_id.clone());
            }
            for w in &app.windows {
                live_hwnds.insert(w.hwnd);
                let prev_min = self
                    .last_minimized_state
                    .get_key_value(&w.hwnd)
                    .map(|(_, &v)| v)
                    .unwrap_or(false);
                if w.is_minimized && !prev_min {
                    self.seq = self.seq.saturating_add(1);
                    self.minimized_seq.insert(w.hwnd, self.seq);
                } else if !w.is_minimized && !self.active_seq.contains_key(&w.hwnd) {
                    self.seq = self.seq.saturating_add(1);
                    self.active_seq.insert(w.hwnd, self.seq);
                }
                self.last_minimized_state.insert(w.hwnd, w.is_minimized);
            }
        }

        if fg_hwnd != 0 && fg_hwnd != self.last_fg_hwnd {
            self.seq = self.seq.saturating_add(1);
            self.active_seq.insert(fg_hwnd, self.seq);
            self.last_fg_hwnd = fg_hwnd;
            if fg_app_id.is_some() && fg_app_id != self.current_fg_app_id {
                self.prev_fg_app_id = self.current_fg_app_id.take();
                self.current_fg_app_id = fg_app_id;
            }
        } else if fg_app_id.is_some() && self.current_fg_app_id.is_none() {
            self.current_fg_app_id = fg_app_id;
        }

        self.active_seq.retain(|h, _| live_hwnds.contains(h));
        self.minimized_seq.retain(|h, _| live_hwnds.contains(h));
        self.last_minimized_state
            .retain(|h, _| live_hwnds.contains(h));
    }

    pub fn active_seq_for(&self, hwnd: isize) -> u64 {
        self.active_seq
            .get_key_value(&hwnd)
            .map(|(_, &v)| v)
            .unwrap_or(0)
    }

    pub fn minimized_seq_for(&self, hwnd: isize) -> u64 {
        self.minimized_seq
            .get_key_value(&hwnd)
            .map(|(_, &v)| v)
            .unwrap_or(0)
    }
}

/// Maximum lifetime of a captured [`DockPressSnapshot`] before expiry.
pub const DOCK_PRESS_SNAPSHOT_MAX_AGE: Duration = Duration::from_secs(15);

/// Grace interval after `WM_LBUTTONUP` (`PointerUp`) during which Rune's synchronous click
/// dispatch consumes the [`DockPressSnapshot`] captured at `WM_LBUTTONDOWN` (`PointerDown`).
pub const DOCK_PRESS_RELEASE_GRACE: Duration = Duration::from_millis(250);

/// Foreground window/app ownership captured synchronously at `WM_LBUTTONDOWN` (`PointerDown`)
/// on the Dock surface so `WM_LBUTTONUP` click execution decides minimize vs. activate strictly
/// from press-time ownership (immune to mid-click focus drift).
#[derive(Clone, Debug)]
pub struct DockPressSnapshot {
    pub fg_hwnd: isize,
    pub fg_app_id: Option<String>,
    #[allow(dead_code)]
    pub pressed_app_id: Option<String>,
    pub active_app_ids: HashSet<String>,
    pub remembered_dock_fg: Option<String>,
    pub captured_at: Instant,
    pub released_at: Option<Instant>,
}

impl DockPressSnapshot {
    /// Returns `true` if this press-time snapshot is still valid at `now`.
    #[inline]
    pub fn is_valid_at(&self, now: Instant) -> bool {
        if now.saturating_duration_since(self.captured_at) > DOCK_PRESS_SNAPSHOT_MAX_AGE {
            return false;
        }
        self.released_at
            .is_none_or(|rel| now.saturating_duration_since(rel) <= DOCK_PRESS_RELEASE_GRACE)
    }
}

impl ShellRuntime {
    /// Returns a cloned snapshot of all current live tray entries without holding the `RwLock`.
    pub fn tray_entries_snapshot(&self) -> Vec<shell_win32::TrayIconEntry> {
        self.tray_entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Looks up the most recently verified visible main window `(hwnd, pid)` matching `keys`.
    pub fn lookup_last_known_main_window(
        &self,
        keys: &[String],
    ) -> Option<crate::os_services::app_activator::MainWindowRecord> {
        self.click_guards
            .last_known_main_windows
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .lookup(keys)
    }

    /// Evicts any cached `last_known_main_windows` entries referring to destroyed `hwnd`.
    pub fn invalidate_last_known_main_window(&self, hwnd: isize) {
        self.click_guards
            .last_known_main_windows
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .invalidate_hwnd(hwnd);
    }

    /// Attempts to acquire the `2.5 s` cold-start single-flight lock for `keys`.
    pub fn try_acquire_pending_launch(&self, keys: &[String], now: Instant) -> bool {
        self.click_guards
            .pending_launch_guard
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .try_acquire_any(keys, now)
    }

    /// Snapshots active cold-start debounce keys matching `keys` without holding the lock across Win32 calls.
    pub fn snapshot_pending_launch_for_keys(
        &self,
        keys: &[String],
        now: Instant,
    ) -> crate::os_services::app_activator::PendingLaunchGuard {
        self.click_guards
            .pending_launch_guard
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .snapshot_for_keys(keys, now)
    }

    /// Releases any cold-start debounce entries matching `keys` early once the window appears.
    pub fn clear_pending_launch_keys(&self, keys: &[String]) {
        self.click_guards
            .pending_launch_guard
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear_keys(keys);
    }

    /// Snapshots all canonical identity keys known to pop a native tray menu on left-click.
    pub fn snapshot_tray_single_click_hijacked(&self) -> HashSet<String> {
        self.click_guards
            .tray_single_click_hijacked
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Marks `keys` as having triggered a native popup menu on single left-click so later
    /// wake attempts escalate straight to double-click without re-triggering the menu.
    pub fn mark_tray_single_click_hijacked(&self, keys: &[String]) {
        let mut guard = self
            .click_guards
            .tray_single_click_hijacked
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        for k in keys {
            if !k.is_empty() {
                guard.insert(k.clone());
            }
        }
    }

    /// Enforces `300 ms` scroll-wheel middle-click debounce before spawning a new instance.
    pub fn accept_middle_click_for_app(&self, keys: &[String], now: Instant) -> bool {
        self.click_guards
            .middle_click_debounce
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .try_accept(keys, now)
    }

    /// Registers a first-class launch transaction capturing current desktop HWNDs and the
    /// pre-launch external foreground window so newly spawned windows are promoted to the
    /// foreground unless the user deliberately switches to another window while waiting.
    pub fn begin_launch_transaction(
        &self,
        target: &crate::os_services::app_activator::AppTargetSpec,
    ) -> u64 {
        let keys = crate::os_services::launch_tx::build_launch_tx_keys(target);
        let existing_hwnds = self.snapshot_tracked_desktop_hwnds();
        let origin_fg_hwnd = self.active_foreground_hwnd.load(Ordering::Acquire);
        self.click_guards.launch_tx.begin(
            keys,
            existing_hwnds,
            origin_fg_hwnd,
            crate::os_services::launch_tx::DEFAULT_LAUNCH_TX_TTL,
        )
    }

    /// Enriches an active launch transaction with resolved shortcut metadata keys.
    pub fn merge_launch_tx_target_keys(
        &self,
        tx_id: u64,
        target: &crate::os_services::app_activator::AppTargetSpec,
    ) {
        if tx_id == 0 {
            return;
        }
        let keys = crate::os_services::launch_tx::build_launch_tx_keys(target);
        self.click_guards.launch_tx.merge_target_keys(tx_id, keys);
    }

    /// Attaches a spawned child PID (`ShellExecuteExW` or UWP `ActivateApplication`) to an active
    /// launch transaction and grants that PID foreground permission when running live.
    pub fn attach_launch_tx_pid(&self, tx_id: u64, pid: u32) {
        if pid != 0 && !self.is_headless {
            let _ = shell_win32::allow_set_foreground_window_pid(pid);
        }
        let _ = self.click_guards.launch_tx.attach_pid(tx_id, pid);
    }

    /// Explicitly cancels an active launch transaction (e.g. debounced or failed launch).
    pub fn cancel_launch_tx(&self, tx_id: u64) {
        let _ = self.click_guards.launch_tx.cancel(tx_id);
    }

    /// Routes a low-latency [`shell_win32::WindowLifecycleEvent`] from `WindowTracker` into the
    /// launch transaction state machine and promotes matched newly shown windows outside locks.
    pub fn handle_window_lifecycle_event(&self, ev: &shell_win32::WindowLifecycleEvent) {
        match ev {
            shell_win32::WindowLifecycleEvent::Shown {
                hwnd,
                pid,
                exe_key,
                aumid_key,
            } => {
                if *hwnd == 0 || self.is_own_hwnd(*hwnd) {
                    return;
                }
                let current_fg_hwnd = if self.is_headless {
                    0
                } else {
                    unsafe {
                        windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow().0 as isize
                    }
                };
                if let Some(decision) = self.click_guards.launch_tx.on_window_shown(
                    *hwnd,
                    *pid,
                    exe_key.as_deref(),
                    aumid_key.as_deref(),
                    current_fg_hwnd,
                ) && decision.needs_foreground_promotion
                    && !self.is_headless
                {
                    let promoted = shell_win32::promote_launched_window_to_foreground(
                        decision.hwnd,
                        decision.pid,
                    );
                    shell_win32::log_info(format!(
                        "launch_tx[{}] promoted hwnd=0x{:x} pid={:?} splash_followup={} ok={promoted}",
                        decision.tx_id,
                        decision.hwnd,
                        decision.pid,
                        decision.is_splash_followup,
                    ));
                }
            }
            shell_win32::WindowLifecycleEvent::Destroyed { hwnd, .. } => {
                if *hwnd != 0 {
                    self.click_guards.launch_tx.on_window_destroyed(*hwnd);
                    self.invalidate_last_known_main_window(*hwnd);
                }
            }
            shell_win32::WindowLifecycleEvent::ForegroundChanged { hwnd, pid } => {
                if *hwnd == 0 || self.is_own_hwnd(*hwnd) {
                    return;
                }
                let _ = self
                    .click_guards
                    .launch_tx
                    .on_user_foreground_change(*hwnd, *pid);
            }
        }
    }

    fn snapshot_tracked_desktop_hwnds(&self) -> HashSet<isize> {
        let entries = self
            .dock_entries
            .read()
            .unwrap_or_else(|e| e.into_inner());
        let mut hwnds = HashSet::new();
        for entry in entries.iter() {
            for &h in &entry.hwnds {
                if h != 0 {
                    hwnds.insert(h);
                }
            }
            for w in &entry.windows {
                if w.hwnd != 0 {
                    hwnds.insert(w.hwnd);
                }
            }
        }
        hwnds
    }

    /// Pure check for whether `entry` is a pinned app with 0 open desktop windows whose process
    /// currently exposes a visible live tray icon inside `tray_entries`.
    pub fn is_entry_background_tray_resident_with_trays(
        entry: &DockAppEntry,
        tray_entries: &[shell_win32::TrayIconEntry],
    ) -> bool {
        if !entry.is_pinned
            || entry.is_running
            || !entry.windows.is_empty()
            || is_virtual_apps_launcher_id(&entry.app_id)
            || tray_entries.is_empty()
        {
            return false;
        }
        let spec = crate::os_services::app_activator::AppTargetSpec::from_dock_fields(
            entry.app_id.clone(),
            entry.title.clone(),
            entry.exe_path.clone(),
            entry.launch_path.clone(),
            None,
        );
        crate::os_services::app_activator::entry_matches_live_tray_icon(&spec, tray_entries)
    }

    /// Returns `true` when `entry` is currently running solely in the system tray / background.
    pub fn is_entry_background_tray_resident(&self, entry: &DockAppEntry) -> bool {
        if !entry.is_pinned
            || entry.is_running
            || !entry.windows.is_empty()
            || is_virtual_apps_launcher_id(&entry.app_id)
        {
            return false;
        }
        let trays = self.tray_entries_snapshot();
        Self::is_entry_background_tray_resident_with_trays(entry, &trays)
    }

    /// Snapshots canonical lowercase `app_id`s of all pinned non-running Dock slots currently
    /// backed by a live tray icon (locks `dock_entries` and `tray_entries` sequentially, never nested).
    pub fn pinned_background_resident_app_ids(&self) -> Vec<String> {
        let entries = self
            .dock_entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let trays = self.tray_entries_snapshot();
        if trays.is_empty() {
            return Vec::new();
        }
        entries
            .iter()
            .filter(|e| Self::is_entry_background_tray_resident_with_trays(e, &trays))
            .map(|e| e.app_id.trim().to_ascii_lowercase())
            .collect()
    }

    /// Updates `last_known_main_windows` with verified visible main windows and clears cold-start
    /// debounce locks once an application's window renders on screen.
    pub fn record_visible_main_windows_from_snapshot(&self, snap: &DockSnapshot) {
        use crate::os_services::app_activator::{
            AppTargetSpec, is_verified_main_window_hwnd, target_lookup_keys,
        };

        let mut verified_records: Vec<(Vec<String>, isize, u32)> = Vec::new();
        let mut keys_to_clear: Vec<String> = Vec::new();

        for app in &snap.apps {
            let spec = AppTargetSpec {
                app_id: app.app_id.clone(),
                title: app.title.clone(),
                exe_path: app.exe_path.clone(),
                launch_path: app
                    .launch_path
                    .as_deref()
                    .filter(|p| {
                        p.extension()
                            .and_then(|e| e.to_str())
                            .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
                    })
                    .map(Path::to_path_buf),
                ..Default::default()
            };
            let keys = target_lookup_keys(&spec);
            if keys.is_empty() {
                continue;
            }
            let has_visible = app.is_running
                && (!app.windows.is_empty() || !app.hwnds.is_empty())
                && (app.windows.is_empty() || app.windows.iter().any(|w| !w.is_minimized));
            if !has_visible {
                continue;
            }
            keys_to_clear.extend(keys.iter().cloned());

            let candidate_hwnds: Vec<isize> = if !app.windows.is_empty() {
                app.windows
                    .iter()
                    .filter(|w| !w.is_minimized && w.hwnd != 0)
                    .map(|w| w.hwnd)
                    .collect()
            } else {
                app.hwnds.iter().copied().filter(|&h| h != 0).collect()
            };

            let mut recorded = None;
            for hwnd in candidate_hwnds {
                if self.is_headless {
                    recorded = Some((hwnd, 1));
                    break;
                } else if let Some(pid) = is_verified_main_window_hwnd(hwnd) {
                    recorded = Some((hwnd, pid));
                    break;
                }
            }
            if let Some((hwnd, pid)) = recorded {
                verified_records.push((keys, hwnd, pid));
            }
        }

        if !keys_to_clear.is_empty() {
            self.clear_pending_launch_keys(&keys_to_clear);
        }
        if !verified_records.is_empty() {
            let mut memory = self
                .click_guards
                .last_known_main_windows
                .write()
                .unwrap_or_else(|e| e.into_inner());
            for (keys, hwnd, pid) in verified_records {
                memory.record_visible_main_window(&keys, hwnd, pid);
            }
        }
    }

    /// Captures foreground window/app ownership synchronously at `WM_LBUTTONDOWN` (`PointerDown`)
    /// on the Dock surface so `WM_LBUTTONUP` click execution never re-queries a drifted
    /// `GetForegroundWindow()`.
    pub fn capture_dock_press_snapshot(&self, client_x_dip: f32, client_y_dip: f32) {
        let fg_hwnd = get_foreground_info().hwnd;
        let pressed_app_id = match self.hit_test_dock_slot_dip(client_x_dip, client_y_dip) {
            Some(DockSlotHit::App { entry, .. }) => Some(entry.app_id),
            _ => None,
        };
        let _ = self.capture_dock_press_snapshot_with_fg(fg_hwnd, pressed_app_id, Instant::now());
    }

    /// Deterministic testable variant of [`Self::capture_dock_press_snapshot`] accepting an explicit
    /// foreground `HWND`, optional pressed `app_id`, and timestamp.
    pub fn capture_dock_press_snapshot_with_fg(
        &self,
        fg_hwnd: isize,
        pressed_app_id: Option<String>,
        now: Instant,
    ) -> DockPressSnapshot {
        let entries = self
            .dock_entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let fg_app_id = if fg_hwnd != 0 {
            entries
                .iter()
                .find(|e| e.hwnds.contains(&fg_hwnd) || e.windows.iter().any(|w| w.hwnd == fg_hwnd))
                .map(|e| e.app_id.clone())
        } else {
            None
        };
        let active_app_ids: HashSet<String> = entries
            .iter()
            .filter(|e| e.is_active)
            .map(|e| e.app_id.clone())
            .collect();
        let remembered_dock_fg = self
            .click_guards
            .last_dock_activated_app
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let snap = DockPressSnapshot {
            fg_hwnd,
            fg_app_id,
            pressed_app_id,
            active_app_ids,
            remembered_dock_fg,
            captured_at: now,
            released_at: None,
        };
        *self
            .click_guards
            .pending_dock_press
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(snap.clone());
        snap
    }

    /// Stamps `WM_LBUTTONUP` (`PointerUp`) release time on any pending [`DockPressSnapshot`] so
    /// Rune's synchronous `on_press_tx` can consume it within [`DOCK_PRESS_RELEASE_GRACE`] while
    /// orphaned releases (pointer released off-icon) expire automatically.
    pub fn mark_dock_press_released(&self) {
        self.mark_dock_press_released_at(Instant::now());
    }

    /// Deterministic testable variant of [`Self::mark_dock_press_released`].
    pub fn mark_dock_press_released_at(&self, now: Instant) {
        if let Some(ref mut snap) = *self
            .click_guards
            .pending_dock_press
            .lock()
            .unwrap_or_else(|e| e.into_inner())
        {
            snap.released_at = Some(now);
        }
    }

    /// Discards any pending [`DockPressSnapshot`] (called on drag-reorder, drag-cancel,
    /// long-press context menu, or right-click).
    pub fn clear_dock_press_snapshot(&self) {
        *self
            .click_guards
            .pending_dock_press
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// Atomically consumes any non-expired [`DockPressSnapshot`] captured at `PointerDown`.
    pub fn take_dock_press_snapshot(&self) -> Option<DockPressSnapshot> {
        self.take_dock_press_snapshot_at(Instant::now())
    }

    /// Deterministic testable variant of [`Self::take_dock_press_snapshot`].
    pub fn take_dock_press_snapshot_at(&self, now: Instant) -> Option<DockPressSnapshot> {
        self.click_guards
            .pending_dock_press
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .filter(|snap| snap.is_valid_at(now))
    }

    /// Builds a complete [`DockClickInput`] for `app_id` with live MRU sequences, hidden HWNDs,
    /// `previous_app_windows`, `other_apps_windows`, and `modifiers`.
    pub fn build_dock_click_input(
        &self,
        app_id: &str,
        modifiers: DockModifiers,
    ) -> Option<(usize, DockClickInput)> {
        self.build_dock_click_input_with_press_snapshot(app_id, modifiers, None)
    }

    /// Builds a complete [`DockClickInput`] for `app_id`, honoring `press_snapshot` captured at
    /// `PointerDown` (`WM_LBUTTONDOWN`) so mid-click focus drift before `WM_LBUTTONUP` never
    /// flips foreground minimize vs. background activate decisions.
    pub fn build_dock_click_input_with_press_snapshot(
        &self,
        app_id: &str,
        modifiers: DockModifiers,
        press_snapshot: Option<&DockPressSnapshot>,
    ) -> Option<(usize, DockClickInput)> {
        let entries = self
            .dock_entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let (slot_idx, entry) = entries
            .iter()
            .enumerate()
            .find(|(_, e)| e.app_id == app_id)?;

        let tracker = self
            .window_seq_tracker
            .lock()
            .unwrap_or_else(|e| e.into_inner());

        let build_infos = |app: &DockAppEntry| -> Vec<DockWindowInfo> {
            let mut out = Vec::new();
            let mut seen = HashSet::new();
            for w in &app.windows {
                seen.insert(w.hwnd);
                let live_min = if self.is_headless {
                    w.is_minimized
                } else {
                    shell_win32::is_window_minimized(w.hwnd)
                };
                out.push(DockWindowInfo {
                    hwnd: w.hwnd,
                    is_minimized: live_min,
                    is_hidden: is_hwnd_app_hidden(w.hwnd),
                    last_active_seq: tracker.active_seq_for(w.hwnd),
                    last_minimized_seq: tracker.minimized_seq_for(w.hwnd),
                });
            }
            for raw in shell_win32::hidden_app_hwnds(&app.app_id) {
                if seen.insert(raw) {
                    out.push(DockWindowInfo {
                        hwnd: raw,
                        is_minimized: false,
                        is_hidden: true,
                        last_active_seq: tracker.active_seq_for(raw),
                        last_minimized_seq: tracker.minimized_seq_for(raw),
                    });
                }
            }
            out
        };

        let windows = build_infos(entry);
        let (fg_owned_by_entry, fg_owned_by_other, entry_was_active, remembered_dock_fg) =
            if let Some(snap) = press_snapshot {
                let fg_hwnd = snap.fg_hwnd;
                let owned_by_entry = snap.fg_app_id.as_deref() == Some(entry.app_id.as_str())
                    || (fg_hwnd != 0
                        && (entry.hwnds.contains(&fg_hwnd)
                            || entry.windows.iter().any(|w| w.hwnd == fg_hwnd)));
                let owned_by_other = snap
                    .fg_app_id
                    .as_deref()
                    .is_some_and(|id| id != entry.app_id)
                    || (fg_hwnd != 0
                        && !owned_by_entry
                        && entries.iter().any(|e| {
                            e.app_id != entry.app_id
                                && (e.hwnds.contains(&fg_hwnd)
                                    || e.windows.iter().any(|w| w.hwnd == fg_hwnd))
                        }));
                let was_active = snap.active_app_ids.contains(&entry.app_id);
                let remembered = snap.remembered_dock_fg.as_deref() == Some(entry.app_id.as_str());
                (owned_by_entry, owned_by_other, was_active, remembered)
            } else {
                let fg_hwnd = get_foreground_info().hwnd;
                let owned_by_entry = fg_hwnd != 0
                    && (entry.hwnds.contains(&fg_hwnd)
                        || entry.windows.iter().any(|w| w.hwnd == fg_hwnd));
                let owned_by_other = fg_hwnd != 0
                    && !owned_by_entry
                    && entries.iter().any(|e| {
                        e.app_id != entry.app_id
                            && (e.hwnds.contains(&fg_hwnd)
                                || e.windows.iter().any(|w| w.hwnd == fg_hwnd))
                    });
                let remembered = self
                    .click_guards
                    .last_dock_activated_app
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .as_deref()
                    .is_some_and(|id| id == entry.app_id);
                (owned_by_entry, owned_by_other, entry.is_active, remembered)
            };
        let is_foreground_app =
            fg_owned_by_entry || (!fg_owned_by_other && (entry_was_active || remembered_dock_fg));

        let prev_app_id = tracker
            .prev_fg_app_id
            .as_ref()
            .filter(|id| id.as_str() != entry.app_id)
            .cloned();
        let previous_app_windows = prev_app_id
            .as_deref()
            .and_then(|pid| entries.iter().find(|e| e.app_id == pid))
            .map(build_infos)
            .unwrap_or_default();

        let other_apps_windows = entries
            .iter()
            .filter(|e| e.app_id != entry.app_id && e.is_running)
            .map(|e| OtherAppWindows {
                app_id: e.app_id.clone(),
                windows: build_infos(e),
            })
            .filter(|o| !o.windows.is_empty())
            .collect();

        Some((
            slot_idx,
            DockClickInput {
                app_id: entry.app_id.clone(),
                exe_path: entry.exe_path.clone(),
                launch_path: entry.launch_path.clone(),
                is_running: entry.is_running,
                is_foreground_app,
                windows,
                previous_app_windows,
                other_apps_windows,
                modifiers,
                launch_anim_enabled: !self.effective_reduce_motion(),
            },
        ))
    }

    /// Records or clears the most recently Dock-activated app so rapid toggle clicks collapse
    /// reliably even before `WindowTracker`'s next asynchronous foreground scan.
    pub fn set_last_dock_activated_app(&self, app_id: Option<&str>) {
        let mut guard = self
            .click_guards
            .last_dock_activated_app
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *guard = app_id.map(str::to_owned);
    }

    /// Clears `is_active` on `app_id` immediately in `dock_entries` when minimized via Dock click.
    pub fn mark_dock_app_inactive(&self, app_id: &str) {
        let mut entries = self
            .dock_entries
            .write()
            .unwrap_or_else(|e| e.into_inner());
        for entry in entries.iter_mut() {
            if entry.app_id == app_id {
                entry.is_active = false;
            }
        }
    }
}

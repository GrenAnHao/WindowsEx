//! Dock drag capture, pinned-app reorder/pin/unpin mutations, and Apps Launcher pin sync.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use shell_compositor::DockDragCaptureHandle;
use shell_ui::{UiLocale, is_virtual_apps_launcher_id};
use shell_win32::{APPS_LAUNCHER_APP_ID, DockAppEntry, PinStore, PinnedShortcut};

use super::hit_test::write_dock_live_hit_snapshot;
use crate::state::runtime::ShellRuntime;

/// Constructs the virtual pinned [`PinnedShortcut`] representing the Dock Apps Launcher (`rune:apps`).
pub fn make_apps_launcher_pin(locale: UiLocale) -> PinnedShortcut {
    PinnedShortcut {
        app_id: APPS_LAUNCHER_APP_ID.to_string(),
        title: locale.strings().dock_apps_label.to_string(),
        exe_path: None,
        launch_path: PathBuf::from(APPS_LAUNCHER_APP_ID),
        profile_directory: None,
    }
}

/// Synchronizes the virtual `rune:apps` pinned slot in `pin_store` with `show_apps_launcher`:
/// - When `true` and absent, inserts `rune:apps` at index `0` (preserving user-chosen index if
///   already present).
/// - When `false` and present, removes `rune:apps` from `pin_store`.
pub fn sync_apps_launcher_pin(
    pin_store: &mut PinStore,
    show_apps_launcher: bool,
    locale: UiLocale,
) -> bool {
    let existing_idx = pin_store
        .pins()
        .iter()
        .position(|p| is_virtual_apps_launcher_id(&p.app_id));
    if show_apps_launcher {
        if existing_idx.is_none() {
            let added = pin_store
                .pin_app(make_apps_launcher_pin(locale))
                .unwrap_or(false);
            if added {
                let last_idx = pin_store.pins().len().saturating_sub(1);
                if last_idx > 0 {
                    let _ = pin_store.move_pin(last_idx, 0);
                }
                return true;
            }
        }
        false
    } else if existing_idx.is_some() {
        pin_store.unpin_app(APPS_LAUNCHER_APP_ID).unwrap_or(false)
    } else {
        false
    }
}

impl ShellRuntime {
    #[inline]
    pub fn set_dock_long_press_consumed(&self, consumed: bool) {
        self.dock_drag
            .dock_long_press_consumed
            .store(consumed, Ordering::Release);
    }

    #[inline]
    pub fn take_dock_long_press_consumed(&self) -> bool {
        self.dock_drag
            .dock_long_press_consumed
            .swap(false, Ordering::AcqRel)
    }

    /// Registers or clears the lock-free [`DockDragCaptureHandle`] obtained from the Dock window's
    /// [`shell_compositor::ClickThroughSubclass`].
    pub fn set_dock_drag_capture_handle(&self, handle: Option<DockDragCaptureHandle>) {
        *self
            .dock_drag
            .dock_drag_capture_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = handle;
    }

    /// Returns a cloned [`DockDragCaptureHandle`] for controlling Win32 `SetCapture` /
    /// `ReleaseCapture` and cancelling pending `450ms` long-press timers during Dock drags.
    pub fn dock_drag_capture_handle(&self) -> Option<DockDragCaptureHandle> {
        self.dock_drag
            .dock_drag_capture_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    #[inline]
    pub fn set_dock_drag_active(&self, active: bool) {
        self.dock_drag
            .dock_drag_active
            .store(active, Ordering::Release);
    }

    #[inline]
    pub fn is_dock_drag_active(&self) -> bool {
        self.dock_drag.dock_drag_active.load(Ordering::Acquire)
    }

    #[inline]
    pub fn set_dock_drag_click_suppressed(&self, suppressed: bool) {
        self.dock_drag
            .dock_drag_click_suppressed
            .store(suppressed, Ordering::Release);
    }

    #[inline]
    pub fn take_dock_drag_click_suppressed(&self) -> bool {
        self.dock_drag
            .dock_drag_click_suppressed
            .swap(false, Ordering::AcqRel)
    }

    /// Commits a pinned Dock drag-reorder (`from_idx -> to_idx`) atomically via [`PinStore::move_pin`],
    /// updates in-memory `dock_entries` immediately, and triggers a `WindowTracker` reload.
    ///
    /// Returns `true` when the pin order changed and persisted to disk.
    pub fn reorder_pinned_dock_app(&self, from_idx: usize, to_idx: usize, _app_id: &str) -> bool {
        let result = {
            let mut store = self
                .pin_store
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            store.move_pin(from_idx, to_idx)
        };
        match result {
            Ok(true) => {
                let mut entries = self
                    .dock_entries
                    .write()
                    .unwrap_or_else(|e| e.into_inner());
                let pinned_len = entries.iter().take_while(|e| e.is_pinned).count();
                if from_idx < pinned_len && to_idx < pinned_len && from_idx != to_idx {
                    let moved = entries.remove(from_idx);
                    entries.insert(to_idx, moved);
                }
                drop(entries);
                self.sync_raw_apps_from_pins();
                self.request_tracker_refresh(true);
                true
            }
            Ok(false) => false,
            Err(err) => {
                eprintln!(
                    "[shell-app] PinStore::move_pin({from_idx}, {to_idx}) failed: {err}"
                );
                self.request_tracker_refresh(true);
                false
            }
        }
    }

    /// Commits a drag-out-above-Dock unpin atomically via [`PinStore::unpin_app`], updates
    /// in-memory `dock_entries` (removing non-running entries or transitioning running entries into
    /// the unpinned zone), pushes the updated live list to `DockState` for smooth `presence -> 0`
    /// collapse, and triggers a `WindowTracker` reload.
    ///
    /// Returns `true` when an entry was removed from persistent pinned storage.
    pub fn unpin_dock_app_from_drag(&self, app_id: &str) -> bool {
        let result = {
            let mut store = self
                .pin_store
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            store.unpin_app(app_id)
        };
        match result {
            Ok(true) => {
                if is_virtual_apps_launcher_id(app_id) {
                    self.show_apps_launcher.store(false, Ordering::Release);
                    if !self.is_headless
                        && let Ok(mut store) = self.settings_store.lock()
                        && let Err(err) = store.set_show_apps_launcher(false)
                    {
                        eprintln!(
                            "[shell-app] ShellSettingsStore::set_show_apps_launcher(false) failed: {err}"
                        );
                    }
                    self.record_self_settings_write();
                }
                let updated_entries = {
                    let mut entries = self
                        .dock_entries
                        .write()
                        .unwrap_or_else(|e| e.into_inner());
                    if let Some(pos) = entries
                        .iter()
                        .position(|e| e.app_id == app_id)
                        .or_else(|| {
                            entries
                                .iter()
                                .position(|e| e.app_id.eq_ignore_ascii_case(app_id))
                        })
                    {
                        let mut entry = entries.remove(pos);
                        if entry.is_running {
                            entry.is_pinned = false;
                            entries.push(entry);
                        }
                    }
                    entries.clone()
                };
                self.sync_raw_apps_from_pins();
                let cur_layout = self.current_dock_layout();
                let cfg = self.current_dock_layout_config(&updated_entries);
                let next_metrics_layout =
                    cur_layout.with_dock_scale_metrics_for_layout(updated_entries.len(), cfg);
                if next_metrics_layout.dock_scale_metrics != cur_layout.dock_scale_metrics
                    || next_metrics_layout.dock_layout_config != cur_layout.dock_layout_config
                {
                    self.update_active_dock_layout(
                        self.active_dock_monitor(),
                        next_metrics_layout,
                    );
                }
                let ui_items = self.build_dock_items_for_entries(&updated_entries);
                let live_hit = Arc::clone(&self.dock_live_hit);
                let pill_h_bits = Arc::clone(&self.dock_pill_height_dip_bits);
                self.dock_handle.update(move |state, _| {
                    state.set_items(ui_items);
                    write_dock_live_hit_snapshot(&live_hit, &pill_h_bits, state);
                });
                self.wake_dock_surface();
                self.request_tracker_refresh(true);
                true
            }
            Ok(false) => false,
            Err(err) => {
                eprintln!("[shell-app] PinStore::unpin_app({app_id}) failed: {err}");
                self.request_tracker_refresh(true);
                false
            }
        }
    }

    /// Commits a running/recent Dock icon dropped into the pinned zone: inserts it into
    /// [`PinStore`] at live pinned slot `to_idx` (the same rank space as
    /// [`Self::reorder_pinned_dock_app`]), prunes it from Recents, and pushes the refreshed Dock.
    /// On any failure the Dock is re-pushed from persistent state so the drag preview never sticks.
    ///
    /// Returns `true` when a new pin was persisted.
    pub fn pin_dock_app_from_drag(&self, app_id: &str, to_idx: usize) -> bool {
        let shortcut = self.find_dock_entry_by_app_id(app_id).and_then(|entry| {
            let launch_path = entry.launch_path.clone().or(entry.exe_path.clone())?;
            Some(PinnedShortcut {
                app_id: entry.app_id,
                title: entry.title,
                exe_path: entry.exe_path,
                launch_path,
                profile_directory: None,
            })
        });
        let Some(shortcut) = shortcut else {
            shell_win32::log_warn(format!(
                "dock drag-to-pin skipped: no launch path for app_id='{app_id}'"
            ));
            self.rebuild_and_push_dock_items();
            return false;
        };
        let result = self
            .pin_store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pin_app_at(shortcut, to_idx);
        let pinned = match result {
            Ok(changed) => changed,
            Err(err) => {
                eprintln!("[shell-app] PinStore::pin_app_at({app_id}, {to_idx}) failed: {err}");
                false
            }
        };
        if pinned {
            self.prune_recents_matching_pins();
            self.sync_raw_apps_from_pins();
        }
        self.rebuild_and_push_dock_items();
        self.request_tracker_refresh(true);
        pinned
    }

    /// Cancels any active/pending Dock drag cleanly (e.g. on `Escape` or fullscreen hide),
    /// releasing pointer capture and restoring pre-drag order with zero `dock_pins.json` writes.
    pub fn cancel_active_dock_drag(&self) {
        self.clear_dock_press_snapshot();
        self.set_dock_drag_active(false);
        self.set_dock_drag_click_suppressed(false);
        if let Some(handle) = self.dock_drag_capture_handle() {
            let _ = handle.set_pointer_drag_capture(false);
        }
        let live_hit = Arc::clone(&self.dock_live_hit);
        let pill_h_bits = Arc::clone(&self.dock_pill_height_dip_bits);
        self.dock_handle.update(move |state, _| {
            state.cancel_drag();
            write_dock_live_hit_snapshot(&live_hit, &pill_h_bits, state);
        });
        self.wake_dock_surface();
    }

    /// Returns the normalized lowercase set of currently pinned app IDs and launch paths so Apps
    /// Launcher tile badges stay synchronized with `PinStore`.
    #[allow(dead_code)]
    pub fn pinned_app_id_set(&self) -> HashSet<String> {
        let store = self.pin_store.lock().unwrap_or_else(|e| e.into_inner());
        let mut set = HashSet::new();
        for p in store.pins() {
            let id_key = p.app_id.trim().to_ascii_lowercase();
            if !id_key.is_empty() {
                set.insert(id_key);
            }
            let lp_key = p.launch_path.to_string_lossy().trim().to_ascii_lowercase();
            if !lp_key.is_empty() {
                set.insert(lp_key);
            }
        }
        set
    }

    /// Rebuilds the pinned prefix of `raw_tracker_apps` from `PinStore` so immediate pin/unpin
    /// edits reflect in `rebuild_and_push_dock_items` even before `WindowTracker` rescans.
    pub fn sync_raw_apps_from_pins(&self) {
        let pins = self
            .pin_store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pins()
            .to_vec();
        let mut raw = self
            .raw_tracker_apps
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let old_by_id: HashMap<String, DockAppEntry> = raw
            .iter()
            .map(|e| (e.app_id.trim().to_ascii_lowercase(), e.clone()))
            .collect();
        let mut pinned_keys = HashSet::new();
        let mut next: Vec<DockAppEntry> = Vec::with_capacity(pins.len() + raw.len());
        for p in &pins {
            let key = p.app_id.trim().to_ascii_lowercase();
            pinned_keys.insert(key.clone());
            if let Some(mut existing) = old_by_id.get(&key).cloned() {
                existing.is_pinned = true;
                next.push(existing);
            } else {
                next.push(DockAppEntry {
                    app_id: p.app_id.clone(),
                    title: p.title.clone(),
                    exe_path: p.exe_path.clone(),
                    launch_path: Some(p.launch_path.clone()),
                    hwnds: Vec::new(),
                    windows: Vec::new(),
                    is_pinned: true,
                    is_running: false,
                    is_active: false,
                    is_flashing: false,
                    unread_count: 0,
                    first_seen_seq: 0,
                });
            }
        }
        for e in raw.iter() {
            let key = e.app_id.trim().to_ascii_lowercase();
            if !pinned_keys.contains(&key) && e.is_running {
                let mut unpinned = e.clone();
                unpinned.is_pinned = false;
                next.push(unpinned);
            }
        }
        *raw = next;
    }

    /// Pins an application from the Apps Launcher context menu atomically into `PinStore`,
    /// prunes matching Recents, refreshes primary + secondary Docks, and leaves Apps Launcher open.
    #[allow(dead_code)]
    pub fn pin_app_from_apps_launcher(&self, pin: PinnedShortcut) -> bool {
        let changed = {
            let mut store = self.pin_store.lock().unwrap_or_else(|e| e.into_inner());
            store.pin_app(pin).unwrap_or(false)
        };
        if changed {
            self.prune_recents_matching_pins();
            self.sync_raw_apps_from_pins();
            self.rebuild_and_push_dock_items();
            self.request_tracker_refresh(true);
        }
        changed
    }

    /// Unpins an application from the Apps Launcher context menu atomically from `PinStore` and
    /// refreshes primary + secondary Docks live without closing Apps Launcher.
    #[allow(dead_code)]
    pub fn unpin_app_from_apps_launcher(
        &self,
        app_id: &str,
        launch_path: Option<&Path>,
    ) -> bool {
        let removed = {
            let mut store = self.pin_store.lock().unwrap_or_else(|e| e.into_inner());
            let mut did = store.unpin_app(app_id).unwrap_or(false);
            if !did
                && let Some(lp) = launch_path
                && let Some(matched_id) = store
                    .pins()
                    .iter()
                    .find(|p| p.launch_path.to_string_lossy().eq_ignore_ascii_case(&lp.to_string_lossy()))
                    .map(|p| p.app_id.clone())
            {
                did = store.unpin_app(&matched_id).unwrap_or(false);
            }
            did
        };
        if removed {
            self.sync_raw_apps_from_pins();
            self.rebuild_and_push_dock_items();
            self.request_tracker_refresh(true);
        }
        removed
    }

    #[inline]
    pub fn show_apps_launcher_enabled(&self) -> bool {
        self.show_apps_launcher.load(Ordering::Acquire)
    }

    /// Toggles the virtual `rune:apps` pinned Dock icon, updates `PinStore` & `settings.json`,
    /// and refreshes primary + secondary Docks immediately.
    pub fn set_show_apps_launcher(&self, enabled: bool) {
        self.show_apps_launcher.store(enabled, Ordering::Release);
        if !self.is_headless
            && let Ok(mut store) = self.settings_store.lock()
            && let Err(err) = store.set_show_apps_launcher(enabled)
        {
            eprintln!("[shell-app] ShellSettingsStore::set_show_apps_launcher failed: {err}");
        }
        self.record_self_settings_write();
        let locale = self.locale();
        let pin_changed = {
            let mut pins = self.pin_store.lock().unwrap_or_else(|e| e.into_inner());
            sync_apps_launcher_pin(&mut pins, enabled, locale)
        };
        if pin_changed {
            self.sync_raw_apps_from_pins();
            self.rebuild_and_push_dock_items();
            self.request_tracker_refresh(true);
        }
    }
}

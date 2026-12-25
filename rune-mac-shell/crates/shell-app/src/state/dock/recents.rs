//! Recent apps tracking/composition, custom icon overrides, and store test overrides.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use shell_win32::{
    AppsRecentStore, DockAppEntry, IconOverrideStore, MAX_RECENT_APPS, RecentAppRecord,
    RecentAppStore,
};

use crate::state::runtime::ShellRuntime;

impl ShellRuntime {
    /// Replaces the backing [`RecentAppStore`] (useful for temp-dir isolation in unit/integration tests).
    #[allow(dead_code)]
    pub fn set_recent_store(&self, store: RecentAppStore) {
        *self
            .recent_store
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = store;
    }

    /// Replaces the backing [`IconOverrideStore`] (useful for temp-dir isolation in unit/integration tests).
    #[allow(dead_code)]
    pub fn set_icon_override_store(&self, store: IconOverrideStore) {
        *self
            .icon_override_store
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = store;
    }

    /// Replaces the backing [`AppsRecentStore`] (useful for temp-dir isolation in unit/integration tests).
    #[allow(dead_code)]
    pub fn set_apps_recent_store(&self, store: AppsRecentStore) {
        *self
            .apps_recent_store
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = store;
    }

    /// Processes a raw `WindowTracker` app list (`[Pinned..., UnpinnedRunning...]`), records any
    /// newly quit unpinned apps into [`RecentAppStore`] when `show_recents` is enabled, and
    /// composes the three-zone Dock list (`Pinned` | `Recent (in-place promoted) + Running`) plus
    /// the list of non-running recent `app_id`s for `DockState::set_recent_app_ids`.
    pub fn process_tracker_apps_with_recents(
        &self,
        raw_apps: &[DockAppEntry],
    ) -> (Vec<DockAppEntry>, Vec<String>) {
        let current_unpinned_running: HashMap<String, DockAppEntry> = raw_apps
            .iter()
            .filter(|e| !e.is_pinned && e.is_running)
            .map(|e| (e.app_id.trim().to_ascii_lowercase(), e.clone()))
            .collect();

        let newly_quit: Vec<DockAppEntry> = {
            let mut prev = self
                .prev_unpinned_running
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let quit: Vec<DockAppEntry> = prev
                .iter()
                .filter(|(key, _)| !current_unpinned_running.contains_key(*key))
                .map(|(_, entry)| entry.clone())
                .collect();
            *prev = current_unpinned_running;
            quit
        };

        if !newly_quit.is_empty() && self.show_recents_enabled() {
            let pins_snapshot = self
                .pin_store
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .pins()
                .to_vec();
            let mut rstore = self
                .recent_store
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            for entry in newly_quit {
                if entry.launch_path.is_none() && entry.exe_path.is_none() {
                    continue;
                }
                let record = RecentAppRecord {
                    app_id: entry.app_id,
                    title: entry.title,
                    exe_path: entry.exe_path,
                    launch_path: entry.launch_path,
                };
                if let Err(err) = rstore.record_quit(record, &pins_snapshot) {
                    eprintln!("[shell-app] RecentAppStore::record_quit failed: {err}");
                }
            }
        }

        {
            let mut raw_guard = self
                .raw_tracker_apps
                .write()
                .unwrap_or_else(|e| e.into_inner());
            *raw_guard = raw_apps.to_vec();
        }

        self.compose_dock_entries_with_recents(raw_apps)
    }

    /// Composes effective Dock app entries from raw `WindowTracker` entries and persisted
    /// [`RecentAppStore`] entries:
    /// - Pinned slots stay invariant at `0..pinned_count`.
    /// - When `show_recents` is enabled, up to 3 non-pinned recent apps sit immediately after
    ///   pinned slots; if a recent app is currently running, its live [`DockAppEntry`] occupies
    ///   that exact recent slot in place (zero slot jump, zero duplicate).
    /// - Remaining unpinned running apps follow in their exact monotonic `first_seen_seq` order.
    pub fn compose_dock_entries_with_recents(
        &self,
        raw_apps: &[DockAppEntry],
    ) -> (Vec<DockAppEntry>, Vec<String>) {
        if !self.show_recents_enabled() {
            return (raw_apps.to_vec(), Vec::new());
        }
        let recents: Vec<RecentAppRecord> = self
            .recent_store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .recents()
            .iter()
            .take(MAX_RECENT_APPS)
            .cloned()
            .collect();
        if recents.is_empty() {
            return (raw_apps.to_vec(), Vec::new());
        }

        let norm_id = |s: &str| s.trim().to_ascii_lowercase();
        let norm_exe = |p: Option<&Path>| {
            p.map(|path| path.to_string_lossy().trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
        };

        let mut pinned_entries: Vec<DockAppEntry> = Vec::new();
        let mut unpinned_running: Vec<DockAppEntry> = Vec::new();
        for app in raw_apps {
            if app.is_pinned {
                pinned_entries.push(app.clone());
            } else {
                unpinned_running.push(app.clone());
            }
        }

        let mut consumed = vec![false; unpinned_running.len()];
        let mut zone2: Vec<DockAppEntry> = Vec::with_capacity(recents.len() + unpinned_running.len());
        let mut non_running_recent_ids: Vec<String> = Vec::new();

        for rec in recents {
            let rec_id = norm_id(&rec.app_id);
            if rec_id.is_empty() {
                continue;
            }
            let rec_exe = norm_exe(rec.exe_path.as_deref());
            let already_pinned = pinned_entries.iter().any(|pe| {
                norm_id(&pe.app_id) == rec_id
                    || (!rec_id.contains("::profile=")
                        && rec_exe.is_some()
                        && norm_exe(pe.exe_path.as_deref()) == rec_exe)
            });
            if already_pinned {
                continue;
            }

            if let Some(pos) = unpinned_running.iter().enumerate().find_map(|(i, running)| {
                if consumed[i] {
                    return None;
                }
                let id_hit = norm_id(&running.app_id) == rec_id;
                let exe_hit = !rec_id.contains("::profile=")
                    && rec_exe.is_some()
                    && norm_exe(running.exe_path.as_deref()) == rec_exe;
                (id_hit || exe_hit).then_some(i)
            }) {
                consumed[pos] = true;
                zone2.push(unpinned_running[pos].clone());
            } else {
                non_running_recent_ids.push(rec.app_id.clone());
                zone2.push(DockAppEntry {
                    app_id: rec.app_id.clone(),
                    title: shell_win32::normalize_explorer_display_title(
                        &rec.title,
                        &rec.app_id,
                        rec.exe_path.as_deref(),
                        rec.launch_path.as_deref(),
                    ),
                    exe_path: rec.exe_path,
                    launch_path: rec.launch_path,
                    hwnds: Vec::new(),
                    windows: Vec::new(),
                    is_pinned: false,
                    is_running: false,
                    is_active: false,
                    is_flashing: false,
                    unread_count: 0,
                    first_seen_seq: 0,
                });
            }
        }

        for (i, app) in unpinned_running.into_iter().enumerate() {
            if !consumed[i] {
                zone2.push(app);
            }
        }

        pinned_entries.extend(zone2);
        (pinned_entries, non_running_recent_ids)
    }

    /// Returns `true` if `app_id` is currently displayed as a non-running Recent App slot.
    pub fn is_recent_non_running_app(&self, app_id: &str) -> bool {
        if !self.show_recents_enabled() {
            return false;
        }
        let target = app_id.trim().to_ascii_lowercase();
        if target.is_empty() {
            return false;
        }
        let in_recents = self
            .recent_store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .recents()
            .iter()
            .any(|r| r.app_id.trim().to_ascii_lowercase() == target);
        if !in_recents {
            return false;
        }
        self.find_dock_entry_by_app_id(app_id)
            .is_some_and(|e| !e.is_pinned && !e.is_running)
    }

    /// Removes `app_id` from [`RecentAppStore`] atomically and refreshes the Dock immediately.
    pub fn remove_recent_app(&self, app_id: &str) -> bool {
        let removed = {
            let mut store = self
                .recent_store
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            match store.remove(app_id) {
                Ok(v) => v,
                Err(err) => {
                    eprintln!("[shell-app] RecentAppStore::remove({app_id}) failed: {err}");
                    false
                }
            }
        };
        if removed {
            self.rebuild_and_push_dock_items();
        }
        removed
    }

    /// Removes any recent entries matching currently pinned apps (called after `PinStore::pin_app`).
    pub fn prune_recents_matching_pins(&self) {
        let pins = self
            .pin_store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pins()
            .to_vec();
        let mut store = self
            .recent_store
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Err(err) = store.prune_pinned(&pins) {
            eprintln!("[shell-app] RecentAppStore::prune_pinned failed: {err}");
        }
    }

    /// Returns `true` if `app_id` has an active custom icon override in [`IconOverrideStore`].
    pub fn has_custom_icon_override(&self, app_id: &str) -> bool {
        self.icon_override_store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(app_id)
    }

    /// Persists a user-selected custom icon override for `app_id`, invalidates the cached Dock
    /// texture, and hot-reloads the Dock icon immediately.
    pub fn apply_custom_icon_override(&self, app_id: &str, icon_path: PathBuf) -> bool {
        let changed = {
            let mut store = self
                .icon_override_store
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            match store.set_override(app_id, icon_path) {
                Ok(v) => v,
                Err(err) => {
                    eprintln!("[shell-app] IconOverrideStore::set_override({app_id}) failed: {err}");
                    return false;
                }
            }
        };
        self.icon_store.invalidate_dock_icon(app_id);
        self.rebuild_and_push_dock_items();
        changed || self.has_custom_icon_override(app_id)
    }

    /// Removes any persisted custom icon override for `app_id`, invalidates the cached texture,
    /// and restores the default extracted Dock icon immediately.
    pub fn reset_custom_icon_override(&self, app_id: &str) -> bool {
        let removed = {
            let mut store = self
                .icon_override_store
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            match store.remove_override(app_id) {
                Ok(v) => v,
                Err(err) => {
                    eprintln!(
                        "[shell-app] IconOverrideStore::remove_override({app_id}) failed: {err}"
                    );
                    false
                }
            }
        };
        if removed {
            self.icon_store.invalidate_dock_icon(app_id);
            self.rebuild_and_push_dock_items();
        }
        removed
    }
}

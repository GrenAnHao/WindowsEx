//! Dock item construction, entry lookup, pending UI item coalescing, and Dock state pushing.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use shell_ui::{DockItemState, DockLayoutConfig, DownloadsStackViewState};
use shell_win32::{
    DOCK_ICON_SIZE, DockAppEntry, extract_icon_for_app, extract_icon_from_hwnd,
    resolve_downloads_folder,
};

use super::hit_test::write_dock_live_hit_snapshot;
use crate::layout::ShellWindowLayout;
use crate::state::runtime::{PendingDockUiItems, ShellRuntime};

impl ShellRuntime {
    /// Computes the screen-pixel resting rectangle `(x, y, w, h)` of the Dock slot matching
    /// `app_id` or `hwnd_fallback`, defaulting to the centered Dock slot when unmatched.
    /// HWNDs of `app_id`'s tracked windows (visible windows first, then app-hidden HWNDs),
    /// used to consult the Genie FSM before any Win32 probe on a Dock icon click.
    pub fn dock_app_hwnds(&self, app_id: &str) -> Vec<isize> {
        let entries = self
            .dock_entries
            .read()
            .unwrap_or_else(|e| e.into_inner());
        let Some(entry) = entries.iter().find(|e| e.app_id == app_id) else {
            return Vec::new();
        };
        let mut out: Vec<isize> = entry
            .windows
            .iter()
            .map(|w| w.hwnd)
            .filter(|&h| h != 0)
            .collect();
        for raw in shell_win32::hidden_app_hwnds(&entry.app_id) {
            if raw != 0 && !out.contains(&raw) {
                out.push(raw);
            }
        }
        out
    }

    /// Resolves the best existing launch target (`launch_path` or `exe_path`) for `app_id` or `hwnd_fallback`.
    pub fn relaunch_path_for_app(
        &self,
        app_id: Option<&str>,
        hwnd_fallback: isize,
    ) -> Option<PathBuf> {
        let entries = self
            .dock_entries
            .read()
            .unwrap_or_else(|e| e.into_inner());
        let entry = entries.iter().find(|e| {
            let id_match = app_id.is_some_and(|id| e.app_id.eq_ignore_ascii_case(id));
            let hwnd_match = hwnd_fallback != 0
                && (e.hwnds.contains(&hwnd_fallback)
                    || e.windows.iter().any(|w| w.hwnd == hwnd_fallback));
            id_match || hwnd_match
        })?;
        let has_protected_uwp_path = entry
            .launch_path
            .as_deref()
            .is_some_and(shell_win32::is_protected_windows_apps_package_path)
            || entry
                .exe_path
                .as_deref()
                .is_some_and(shell_win32::is_protected_windows_apps_package_path);
        if has_protected_uwp_path {
            return shell_win32::safe_dock_launch_path(
                &entry.app_id,
                entry.exe_path.as_deref(),
                entry.launch_path.as_deref(),
            );
        }
        if let Some(ref lp) = entry.launch_path {
            let s = lp.to_string_lossy();
            if (s.contains(':') && !lp.is_absolute()) || lp.exists() {
                return Some(lp.clone());
            }
        }
        if let Some(ref ep) = entry.exe_path {
            let s = ep.to_string_lossy();
            if (s.contains(':') && !ep.is_absolute()) || ep.exists() {
                return Some(ep.clone());
            }
        }
        entry.launch_path.clone().or_else(|| entry.exe_path.clone())
    }

    /// Extracts a straight-alpha RGBA app icon (`w`, `h`, bytes) matching `app_id` or `hwnd_fallback`.
    #[allow(dead_code)]
    pub fn icon_straight_rgba_for_app(
        &self,
        app_id: Option<&str>,
        hwnd_fallback: isize,
    ) -> Option<(u32, u32, Vec<u8>)> {
        let entry_opt = {
            let entries = self
                .dock_entries
                .read()
                .unwrap_or_else(|e| e.into_inner());
            entries
                .iter()
                .find(|e| {
                    let id_match = app_id.is_some_and(|id| e.app_id.eq_ignore_ascii_case(id));
                    let hwnd_match = hwnd_fallback != 0
                        && (e.hwnds.contains(&hwnd_fallback)
                            || e.windows.iter().any(|w| w.hwnd == hwnd_fallback));
                    id_match || hwnd_match
                })
                .cloned()
        };
        if let Some(ref entry) = entry_opt
            && let Ok(icon) = extract_icon_for_app(entry, DOCK_ICON_SIZE)
        {
            return Some((icon.width, icon.height, icon.to_straight_rgba()));
        }
        if hwnd_fallback != 0
            && let Ok(icon) = extract_icon_from_hwnd(hwnd_fallback)
        {
            return Some((icon.width, icon.height, icon.to_straight_rgba()));
        }
        None
    }

    /// Stores the latest Dock UI items, non-running recent app IDs, optional resize layout, and
    /// coalesced bounce-stop / active-app signals for UI-thread drain.
    pub fn store_pending_dock_items(
        &self,
        resized_layout: Option<ShellWindowLayout>,
        items: Vec<DockItemState>,
        recent_ids: Vec<String>,
        stop_bounce_app_ids: Vec<String>,
        active_app_id: Option<String>,
    ) {
        let mut guard = self
            .pending_ui_dock_items
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let (merged_layout, mut merged_stops, prev_active) = match guard.take() {
            Some((prev_layout, _, _, prev_stops, prev_active)) => {
                (resized_layout.or(prev_layout), prev_stops, prev_active)
            }
            None => (resized_layout, Vec::new(), None),
        };
        for id in stop_bounce_app_ids {
            if !merged_stops.contains(&id) {
                merged_stops.push(id);
            }
        }
        *guard = Some((
            merged_layout,
            items,
            recent_ids,
            merged_stops,
            active_app_id.or(prev_active),
        ));
    }

    pub fn take_pending_dock_items(&self) -> Option<PendingDockUiItems> {
        self.pending_ui_dock_items
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    /// Looks up a live [`DockAppEntry`] by stable `app_id` (exact match first, then case-insensitive)
    /// so click, context menu, and OLE drop targeting never rely on raw visual slot indices that
    /// shift while `leaving` tombstone slots animate out.
    pub fn find_dock_entry_by_app_id(&self, app_id: &str) -> Option<DockAppEntry> {
        let entries = self
            .dock_entries
            .read()
            .unwrap_or_else(|e| e.into_inner());
        entries
            .iter()
            .find(|e| e.app_id == app_id)
            .or_else(|| {
                entries
                    .iter()
                    .find(|e| e.app_id.eq_ignore_ascii_case(app_id))
            })
            .cloned()
    }

    /// Builds the active three-zone [`DockLayoutConfig`] for `entries` and current Dock preferences.
    pub fn current_dock_layout_config(&self, entries: &[DockAppEntry]) -> DockLayoutConfig {
        let pinned_count = entries.iter().filter(|e| e.is_pinned).count();
        let trailing_utility_count = if self.downloads_stack_enabled() { 2 } else { 1 };
        DockLayoutConfig {
            base_icon_dip: self.dock_icon_size_dip() as f32,
            max_scale: (self.dock_magnify_percent() as f32) / 100.0,
            pinned_count,
            trailing_utility_count,
        }
        .normalized()
    }

    /// Builds [`DockItemState`] items honoring the live `icon_tiles`, [`IconOverrideStore`],
    /// and in-memory AppsLauncher `.lnk` / UWP catalog matching for running windows.
    pub fn build_dock_items_for_entries(&self, entries: &[DockAppEntry]) -> Vec<DockItemState> {
        let icon_tiles = self.icon_tiles_enabled();
        let catalog = self
            .spotlight_indexer
            .as_ref()
            .filter(|idx| idx.is_ready())
            .map(|idx| self.merged_launcher_catalog(idx.list_launcher_apps_snapshot()))
            .unwrap_or_default();
        let overrides = self
            .icon_override_store
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut items = self.icon_store.build_dock_items_with_options_and_catalog(
            entries,
            icon_tiles,
            Some(&overrides),
            &catalog,
        );
        let trays = self.tray_entries_snapshot();
        if !trays.is_empty() {
            for (entry, item) in entries.iter().zip(items.iter_mut()) {
                item.is_background_tray_resident =
                    Self::is_entry_background_tray_resident_with_trays(entry, &trays);
            }
        }
        items
    }

    /// Builds the live [`DownloadsStackViewState`] matching `downloads_stack` / `downloads_folder`
    /// and the current UI locale.
    pub fn build_current_downloads_stack_view(&self) -> DownloadsStackViewState {
        let enabled = self.downloads_stack_enabled();
        let folder = if enabled {
            let override_path = self.downloads_folder_override();
            resolve_downloads_folder(override_path.as_deref())
        } else {
            None
        };
        self.icon_store
            .build_downloads_stack_view(enabled, folder.as_deref(), self.locale())
    }

    /// Recomposes Dock entries from cached `raw_tracker_apps` + `RecentAppStore`, rebuilds icons
    /// honoring `icon_tiles` and `IconOverrideStore`, updates layout metrics, and pushes to `DockState`
    /// (executing any HWND / `HostBackdrop` resize on the UI thread in live mode to avoid cross-thread
    /// `SetWindowPos` AB-BA deadlocks and MTA DirectComposition calls).
    pub fn rebuild_and_push_dock_items(&self) {
        let raw_apps = self
            .raw_tracker_apps
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let (composed, recent_ids) = self.compose_dock_entries_with_recents(&raw_apps);
        let fg = self.active_foreground_hwnd.load(Ordering::Acquire);
        let mut annotated = composed;
        self.annotate_dock_unread_counts(&mut annotated, fg);
        {
            let mut guard = self
                .dock_entries
                .write()
                .unwrap_or_else(|e| e.into_inner());
            *guard = annotated.clone();
        }

        let cfg = self.current_dock_layout_config(&annotated);
        let cur_layout = self.current_dock_layout();
        let resized = cur_layout.resize_dock_for_layout_if_needed(annotated.len(), cfg);
        let (active_layout, ui_reconfigure_cb) = if let Some(next_layout) = resized {
            self.update_active_dock_layout(self.active_dock_monitor(), next_layout);
            let cb = self
                .dock_layout_reconfigure_cb
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .cloned();
            if self.is_headless
                && let Some(ref cb) = cb
            {
                cb(next_layout);
            }
            (next_layout, if self.is_headless { None } else { cb })
        } else {
            let next_metrics = cur_layout.with_dock_scale_metrics_for_layout(annotated.len(), cfg);
            if next_metrics.dock_scale_metrics != cur_layout.dock_scale_metrics
                || next_metrics.dock_layout_config != cur_layout.dock_layout_config
            {
                self.update_active_dock_layout(self.active_dock_monitor(), next_metrics);
            }
            (next_metrics, None)
        };

        let ui_items = self.build_dock_items_for_entries(&annotated);
        let mw = active_layout.monitor_width_dip();
        let (dw, dh) = active_layout.dock_size_dip;
        let live_hit = Arc::clone(&self.dock_live_hit);
        let pill_h_bits = Arc::clone(&self.dock_pill_height_dip_bits);
        self.dock_handle.update(move |state, _| {
            state.set_monitor_width_dip(mw);
            state.set_window_size(dw, dh);
            state.set_recent_app_ids(recent_ids);
            state.set_items(ui_items);
            write_dock_live_hit_snapshot(&live_hit, &pill_h_bits, state);
        });
        if let Some(cb) = ui_reconfigure_cb {
            cb(active_layout);
        }
        self.wake_dock_surface();
    }
}

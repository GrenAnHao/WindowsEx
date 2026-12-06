//! System tray slot signatures, screen-rect mirroring, live snapshot dispatch, dual-zone
//! reorder persistence, and click handoff hooks.

use std::collections::HashSet;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use shell_ui::{TrayIconViewItem, TrayReorderCommit, TrayRuntimeKey, TrayZone};
use shell_win32::tray::sync_notify_icon_layout_async;
use shell_win32::{ScreenRectPx, TrayIconEntry, TrayScreenRectMap};

use super::runtime::ShellRuntime;

pub type TrayLocalLayoutSyncFn = Arc<dyn Fn(&[TrayIconEntry]) + Send + Sync>;
/// Lock-free callback notifying `TrayTracker` that the user clicked (left/double/right) a tray
/// icon so its `is_blinking` state clears immediately without holding locks across Win32 calls.
pub type TrayClickNotifyFn = Arc<dyn Fn(TrayRuntimeKey, &str) + Send + Sync>;

/// Visual & interaction fingerprint of one MenuBar tray slot used to gate multi-monitor redraws
/// (`0 fps` idle when unchanged; immediate all-`N` MenuBar wake on any revision/blink/blank/slot change).
///
/// For pixel-bearing or blank tray slots, background tooltip changes do not alter MenuBar visuals
/// (`rt_tray.tray_entries` stores live tooltips read on hover), so `monogram_tooltip` is
/// populated ONLY when falling back to a text monogram (`!item.has_icon && !item.is_effectively_blank()`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayUiSlotSig {
    pub id: String,
    pub runtime_id: TrayRuntimeKey,
    pub is_promoted: bool,
    pub frame_revision: u64,
    pub frame_hash: u64,
    pub is_blank_frame: bool,
    pub is_blinking: bool,
    pub monogram_tooltip: Option<String>,
}

/// Computes the visual/interaction diff fingerprint for a MenuBar tray item slice.
pub fn build_tray_ui_sigs(items: &[TrayIconViewItem]) -> Vec<TrayUiSlotSig> {
    items
        .iter()
        .map(|item| TrayUiSlotSig {
            id: item.id.clone(),
            runtime_id: item.runtime_id,
            is_promoted: item.is_promoted,
            frame_revision: item.frame_revision,
            frame_hash: item.frame_hash,
            is_blank_frame: item.is_blank_frame,
            is_blinking: item.is_blinking,
            monogram_tooltip: (!item.has_icon && !item.is_effectively_blank())
                .then(|| item.tooltip.clone()),
        })
        .collect()
}


impl ShellRuntime {
    /// Attaches `TrayTracker`'s live screen-rect handle and syncs any already-measured rects.
    pub fn attach_tray_tracker_rects(&self, handle: Arc<RwLock<TrayScreenRectMap>>) {
        let snapshot = self
            .tray_screen_rects
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Ok(mut tracker_guard) = handle.write() {
            *tracker_guard = snapshot;
        }
        if let Ok(mut slot) = self.tray_tracker_rects.lock() {
            *slot = Some(handle);
        }
    }

    /// Updates a MenuBar tray item or overflow chevron screen-space rect and mirrors it to `TrayTracker`.
    pub fn update_tray_screen_rect(&self, id: Option<&str>, rect_px: ScreenRectPx) {
        let clear_item = rect_px.is_empty();
        {
            let mut guard = self
                .tray_screen_rects
                .write()
                .unwrap_or_else(|e| e.into_inner());
            match id {
                Some(tray_id) if clear_item => {
                    guard.items.remove(tray_id);
                }
                Some(tray_id) => {
                    guard.items.insert(tray_id.to_string(), rect_px);
                }
                None if clear_item => {
                    guard.chevron = None;
                }
                None => {
                    guard.chevron = Some(rect_px);
                }
            }
        }
        let handle_opt = self
            .tray_tracker_rects
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(handle) = handle_opt
            && let Ok(mut tracker_guard) = handle.write()
        {
            match id {
                Some(tray_id) if clear_item => {
                    tracker_guard.items.remove(tray_id);
                }
                Some(tray_id) => {
                    tracker_guard.items.insert(tray_id.to_string(), rect_px);
                }
                None if clear_item => {
                    tracker_guard.chevron = None;
                }
                None => {
                    tracker_guard.chevron = Some(rect_px);
                }
            }
        }
    }

    /// Retains only live tray IDs in both runtime and `TrayTracker` screen-rect maps.
    pub fn prune_tray_screen_rects(&self, live_ids: &HashSet<String>) {
        {
            let mut guard = self
                .tray_screen_rects
                .write()
                .unwrap_or_else(|e| e.into_inner());
            guard.items.retain(|k, _| live_ids.contains(k));
        }
        let handle_opt = self
            .tray_tracker_rects
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(handle) = handle_opt
            && let Ok(mut tracker_guard) = handle.write()
        {
            tracker_guard.items.retain(|k, _| live_ids.contains(k));
        }
    }

    /// Returns the persisted dual-zone tray strip expand state from `tray_layout.json`.
    pub fn tray_is_expanded(&self) -> bool {
        self.tray_layout_store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .config()
            .is_expanded
    }

    /// Filters visible live tray entries, synchronizes persisted `TrayLayoutStore` partitioning &
    /// ordering against Windows' authoritative `is_promoted` & `UIOrderList` order (`collapsible`
    /// first with `is_promoted = false`, `pinned` last with `is_promoted = true`), updates
    /// `tray_entries`, prunes dead screen rects, and returns `(ordered_entries, ui_items,
    /// persisted_is_expanded)`.
    pub fn apply_live_tray_entries(
        &self,
        raw_items: Vec<TrayIconEntry>,
    ) -> (Vec<TrayIconEntry>, Vec<TrayIconViewItem>, bool) {
        let visible: Vec<TrayIconEntry> = raw_items.into_iter().filter(|i| i.is_visible).collect();
        let partition = self
            .tray_layout_store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .sync_with_windows_and_partition(&visible, !self.is_headless);
        let is_expanded = partition.is_expanded;
        let ordered = partition.into_ordered_entries();

        let live_ids: HashSet<String> = ordered.iter().map(|i| i.id.clone()).collect();
        self.prune_tray_screen_rects(&live_ids);
        {
            let mut guard = self
                .tray_entries
                .write()
                .unwrap_or_else(|e| e.into_inner());
            *guard = ordered.clone();
        }
        let ui_items = self.icon_store.build_tray_items(&ordered);
        (ordered, ui_items, is_expanded)
    }

    /// Applies a live tray snapshot from the `120 ms` `TrayTracker`/`TrayScanner` loop, checks
    /// whether any slot's `(id, runtime_id, is_promoted, frame_revision, frame_hash,
    /// is_blank_frame, is_blinking, tooltip)` actually changed, and:
    /// - When unchanged: performs **zero** MenuBar state updates and **zero** wakeups (`0 fps` idle).
    /// - When changed: updates the primary `MenuBar` AND every secondary monitor's `MenuBar` and
    ///   wakes each monitor's surface **once** (`tx.wake_after(Duration::ZERO)` only when tray
    ///   expand/Auto-Peek springs are active).
    ///
    /// Returns `true` when MenuBars were updated & woken, `false` on an idle no-op snapshot.
    #[allow(dead_code)]
    pub fn dispatch_live_tray_snapshot(&self, raw_items: Vec<TrayIconEntry>) -> bool {
        self.dispatch_live_tray_snapshot_with_hook(raw_items, || ())
    }

    /// Like [`Self::dispatch_live_tray_snapshot`], running `on_ui_apply` inside each MenuBar UI
    /// update closure (e.g. startup/stage telemetry probes in `main.rs`).
    pub fn dispatch_live_tray_snapshot_with_hook<F, G>(
        &self,
        raw_items: Vec<TrayIconEntry>,
        on_ui_apply: F,
    ) -> bool
    where
        F: Fn() -> G + Send + Sync + Clone + 'static,
    {
        let prev_resident = self.pinned_background_resident_app_ids();
        let (_ordered, ui_items, persisted_expanded) = self.apply_live_tray_entries(raw_items);
        let next_resident = self.pinned_background_resident_app_ids();
        if prev_resident != next_resident {
            self.rebuild_and_push_dock_items();
        }
        let next_sig = build_tray_ui_sigs(&ui_items);
        {
            let mut sig_guard = self
                .last_tray_ui_sig
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if sig_guard.as_ref() == Some(&next_sig) {
                return false;
            }
            *sig_guard = Some(next_sig);
        }

        let primary_items = ui_items.clone();
        let hook_primary = on_ui_apply.clone();
        self.menubar_handle.update_if(move |state, tx| {
            let _guard = hook_primary();
            if state.tray_items.is_empty()
                && !state.is_tray_dragging()
                && !state.tray_animating()
            {
                state.tray_expanded = persisted_expanded;
            }
            state.set_tray_items_explicit(primary_items);
            if state.tray_animating() || state.tray_peek_animating() {
                tx.wake_after(Duration::ZERO);
            }
            true
        });
        self.wake_menubar_surface();

        for (_, handle, wake, _) in self.snapshot_secondary_menubar_handles() {
            let sec_items = ui_items.clone();
            let hook_sec = on_ui_apply.clone();
            handle.update_if(move |state, tx| {
                let _guard = hook_sec();
                if state.tray_items.is_empty()
                    && !state.is_tray_dragging()
                    && !state.tray_animating()
                {
                    state.tray_expanded = persisted_expanded;
                }
                state.set_tray_items_explicit(sec_items);
                if state.tray_animating() || state.tray_peek_animating() {
                    tx.wake_after(Duration::ZERO);
                }
                true
            });
            wake();
        }
        true
    }

    /// Lock-free notification that the user clicked (left/double/right) a tray icon:
    /// 1. Invokes the installed `TrayTracker` click-clear hook outside any lock so `TrayScanner`
    ///    immediately clears `is_blinking = false` without holding locks across Win32 calls.
    /// 2. Immediately clears `is_blinking = false` in `tray_entries`, updates `last_tray_ui_sig`,
    ///    and wakes all `N` monitors' `MenuBar` instances so any collapsed auto-peeking icon
    ///    retracts smoothly across every display without waiting for the next `120 ms` poll tick.
    pub fn notify_tray_slot_clicked(&self, runtime_id: TrayRuntimeKey, tray_id: &str) -> bool {
        let cb_opt = self
            .tray_click_notify_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(cb) = cb_opt {
            cb(runtime_id, tray_id);
        }

        let mut cleared_ids: Vec<String> = Vec::new();
        {
            let mut entries = self
                .tray_entries
                .write()
                .unwrap_or_else(|e| e.into_inner());
            for entry in entries.iter_mut() {
                let matched = (runtime_id.0 != 0 && entry.runtime_key() == runtime_id)
                    || (!tray_id.is_empty() && entry.id == tray_id);
                if matched && entry.is_blinking {
                    entry.is_blinking = false;
                    cleared_ids.push(entry.id.clone());
                }
            }
        }
        if cleared_ids.is_empty() {
            return false;
        }

        {
            let mut sig_guard = self
                .last_tray_ui_sig
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(ref mut sigs) = *sig_guard {
                for sig in sigs.iter_mut() {
                    if cleared_ids.iter().any(|id| id == &sig.id) {
                        sig.is_blinking = false;
                    }
                }
            }
        }

        let ids_primary = cleared_ids.clone();
        self.menubar_handle.update_if(move |state, tx| {
            let mut any = false;
            for id in &ids_primary {
                any |= state.clear_tray_item_blinking(id);
            }
            if any && (state.tray_animating() || state.tray_peek_animating()) {
                tx.wake_after(Duration::ZERO);
            }
            any
        });
        self.wake_menubar_surface();

        for (_, handle, wake, _) in self.snapshot_secondary_menubar_handles() {
            let ids_sec = cleared_ids.clone();
            handle.update_if(move |state, tx| {
                let mut any = false;
                for id in &ids_sec {
                    any |= state.clear_tray_item_blinking(id);
                }
                if any && (state.tray_animating() || state.tray_peek_animating()) {
                    tx.wake_after(Duration::ZERO);
                }
                any
            });
            wake();
        }
        true
    }

    /// Commits a completed MenuBar tray drag reorder or cross-divider transfer (`Pinned <->
    /// Collapsible`): atomically persists `%APPDATA%\rune-mac-shell\tray_layout.json` via
    /// `TrayLayoutStore`, updates `TrayTracker`'s in-memory state immediately, asynchronously
    /// syncs Windows registry `IsPromoted` & `UIOrderList`, and mirrors all monitors' MenuBars.
    pub fn commit_tray_reorder(&self, commit: &TrayReorderCommit, source_monitor_id: isize) {
        let live_entries = self
            .tray_entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let (collapsible_entries, pinned_entries, ordered) = {
            let mut store = self
                .tray_layout_store
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let _ = store.apply_zone_lists(
                &live_entries,
                &commit.collapsible_ids,
                &commit.pinned_ids,
            );
            let partition = store.partition(&live_entries);
            let collapsible = partition.collapsible.clone();
            let pinned = partition.pinned.clone();
            let ordered = partition.into_ordered_entries();
            (collapsible, pinned, ordered)
        };

        if let Some(cb) = self
            .tray_local_layout_sync_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .cloned()
        {
            cb(&ordered);
        }

        if !self.is_headless {
            let moved_opt = commit
                .crossed_divider
                .then(|| ordered.iter().find(|e| e.id == commit.moved_id))
                .flatten()
                .map(|entry| (entry, commit.to_zone == TrayZone::Pinned));
            sync_notify_icon_layout_async(moved_opt, collapsible_entries, pinned_entries);
        }

        {
            let mut guard = self
                .tray_entries
                .write()
                .unwrap_or_else(|e| e.into_inner());
            *guard = ordered.clone();
        }
        let ui_items = self.icon_store.build_tray_items(&ordered);
        {
            let mut sig_guard = self
                .last_tray_ui_sig
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            *sig_guard = Some(build_tray_ui_sigs(&ui_items));
        }
        let primary_id = self.primary_monitor_id();
        self.broadcast_to_all_menubars_if(move |state| {
            let state_eff_mon = if state.monitor_id == 0 {
                primary_id
            } else {
                state.monitor_id
            };
            if source_monitor_id != 0 && state_eff_mon == source_monitor_id {
                return false;
            }
            if state.is_tray_dragging() {
                return false;
            }
            state.set_tray_items_explicit(ui_items.clone());
            true
        });
        self.wake_all_menubar_surfaces();
    }

    /// Persists an explicit `[ ‹ ] / [ › ]` expand/collapse toggle into `tray_layout.json` and
    /// mirrors the expanded state smoothly to all other monitors' MenuBars.
    pub fn set_tray_expanded_from_ui(&self, expanded: bool, source_monitor_id: isize) {
        {
            let mut store = self
                .tray_layout_store
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let _ = store.set_expanded(expanded);
        }
        let primary_id = self.primary_monitor_id();
        self.broadcast_to_all_menubars_if_tx(move |state, tx| {
            let state_eff_mon = if state.monitor_id == 0 {
                primary_id
            } else {
                state.monitor_id
            };
            if source_monitor_id != 0 && state_eff_mon == source_monitor_id {
                return false;
            }
            if state.tray_expanded == expanded || state.is_tray_dragging() {
                return false;
            }
            let _ = state.set_tray_expanded_animated(expanded, tx.clock(), false);
            tx.wake_after(Duration::ZERO);
            true
        });
        self.wake_all_menubar_surfaces();
    }

}

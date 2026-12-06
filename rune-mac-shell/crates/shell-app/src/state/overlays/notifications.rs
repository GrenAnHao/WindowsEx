//! Notification Center group state, WPN ingestion, dismissal, icon fallback warming,
//! and click activation dispatch.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use shell_ui::RgbaImage;
use shell_win32::{
    TrayClickKind, current_windows_filetime, focus_specific_hwnd, forward_tray_click,
    open_settings_uri, restore_or_reopen_hwnd,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{IsIconic, IsWindow};

use super::notification_match::{
    NotificationActivatePlan, match_catalog_entry_for_notification,
    match_dock_entry_for_notification, plan_notification_activation,
};
use crate::state::runtime::ShellRuntime;

impl ShellRuntime {
    /// Returns a snapshot of currently expanded Notification Center application group keys.
    pub fn nc_expanded_groups_snapshot(&self) -> Vec<String> {
        self.nc_expanded_groups
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Toggles inline expansion of one Notification Center application group (`+N 个通知` <-> `收起`).
    pub fn toggle_notification_group_expanded(&self, group_key: &str) {
        let trimmed = group_key.trim();
        if trimmed.is_empty() {
            return;
        }
        let mut guard = self
            .nc_expanded_groups
            .write()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(pos) = guard.iter().position(|k| k == trimmed) {
            guard.remove(pos);
        } else {
            guard.push(trimmed.to_string());
        }
    }

    /// Collapses all expanded Notification Center groups (called when opening fresh or clearing all).
    pub fn clear_notification_expanded_groups(&self) {
        self.nc_expanded_groups
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    fn mark_notification_apps_seen(&self, app_keys: &[String], max_filetime: i64) {
        if self.is_headless || app_keys.is_empty() {
            return;
        }
        let now_ft = current_windows_filetime().max(max_filetime);
        let mut seen = self.badge_seen.lock().unwrap_or_else(|e| e.into_inner());
        for key in app_keys {
            if !key.trim().is_empty() {
                seen.mark_seen(key, now_ft);
            }
        }
    }

    /// Zero-I/O memory fallback resolving an app icon for `item` from already-cached Dock icons
    /// (`dock_fallback_rgba`) or Apps Launcher shortcut icons (`launcher_icons`).
    pub fn resolve_notification_fallback_icon(
        &self,
        item: &crate::os_services::SystemNotificationItem,
    ) -> Option<RgbaImage> {
        if !item.app_id.is_empty()
            && let Some(img) = self.icon_store.dock_fallback_rgba(&item.app_id)
        {
            return Some(img);
        }
        if let Some(ref parent) = item.parent_id
            && !parent.is_empty()
            && let Some(img) = self.icon_store.dock_fallback_rgba(parent)
        {
            return Some(img);
        }

        let dock_entries = self
            .dock_entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(matched) = match_dock_entry_for_notification(item, &dock_entries)
            && let Some(img) = self.icon_store.dock_fallback_rgba(&matched.app_id)
        {
            return Some(img);
        }

        if let Some(ref idx) = self.spotlight_indexer {
            let catalog = idx.list_launcher_apps_snapshot();
            if let Some(entry) = match_catalog_entry_for_notification(item, &catalog)
                && let Some((w, h, px)) = self.icon_store.get_cached_launcher_icon(&entry.id)
                && let Some(img) = RgbaImage::new(w, h, px)
            {
                return Some(img);
            }
        }
        None
    }

    /// Single-flight background icon warm-up for notifications whose source app exists in the
    /// Start Menu / Desktop catalog (`spotlight_indexer`) but was not yet decoded into RAM.
    /// Runs strictly off the UI thread and invokes `on_ready()` only when at least one new icon
    /// became available.
    pub fn warm_missing_notification_icons_async(
        self: &Arc<Self>,
        on_ready: impl FnOnce() + Send + 'static,
    ) {
        if self.is_headless {
            return;
        }
        if self
            .nc_icon_warm_busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let Some(ref idx) = self.spotlight_indexer else {
            self.nc_icon_warm_busy.store(false, Ordering::Release);
            return;
        };
        let items = self
            .last_notifications
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .items
            .clone();
        if items.is_empty() {
            self.nc_icon_warm_busy.store(false, Ordering::Release);
            return;
        }
        let catalog = idx.list_launcher_apps_snapshot();
        if catalog.is_empty() {
            self.nc_icon_warm_busy.store(false, Ordering::Release);
            return;
        }

        let mut seen_ids = HashSet::new();
        let mut jobs: Vec<(String, Option<PathBuf>, Option<PathBuf>)> = Vec::new();
        for item in &items {
            if item.icon_rgba.is_some() || self.resolve_notification_fallback_icon(item).is_some() {
                continue;
            }
            if let Some(entry) = match_catalog_entry_for_notification(item, &catalog)
                && seen_ids.insert(entry.id.clone())
            {
                jobs.push((
                    entry.id.clone(),
                    entry.icon_path.clone(),
                    entry.launch_path.clone(),
                ));
                if jobs.len() >= 16 {
                    break;
                }
            }
        }
        if jobs.is_empty() {
            self.nc_icon_warm_busy.store(false, Ordering::Release);
            return;
        }

        let rt = Arc::clone(self);
        let _ = std::thread::Builder::new()
            .name("nc-icon-warm".to_string())
            .spawn(move || {
                struct BusyReset<'a>(&'a AtomicBool);
                impl Drop for BusyReset<'_> {
                    fn drop(&mut self) {
                        self.0.store(false, Ordering::Release);
                    }
                }
                let _reset = BusyReset(&rt.nc_icon_warm_busy);

                let mut decoded_any = false;
                for (entry_id, icon_path, launch_path) in jobs {
                    if rt
                        .icon_store
                        .extract_and_cache_launcher_icon_for_paths(
                            &entry_id,
                            icon_path.as_deref(),
                            launch_path.as_deref(),
                        )
                        .is_some()
                    {
                        decoded_any = true;
                    }
                }
                if decoded_any {
                    on_ready();
                }
            });
    }

    /// Event-driven ingestion of a live [`crate::os_services::wpn::WpnEvent`] (`Added`, `Updated`,
    /// `Deleted`) updating:
    /// 1. `self.wpn_notifications` click-activation metadata map,
    /// 2. the shell-owned Notification Center history (`self.last_notifications` + global WPN
    ///    history store so `RemoveNotification` DB deletion never erases Notification Center items),
    /// 3. Dock unread red badges directly from in-memory notification items (0 SQLite reads).
    pub fn apply_wpn_event(
        &self,
        event: &crate::os_services::wpn::WpnEvent,
        hydrated_item: Option<crate::os_services::SystemNotificationItem>,
        removed_from_native: bool,
    ) -> crate::os_services::SystemNotificationsSnapshot {
        match event {
            crate::os_services::wpn::WpnEvent::Added(notif)
            | crate::os_services::wpn::WpnEvent::Updated(notif) => {
                let mut map = self
                    .wpn_notifications
                    .write()
                    .unwrap_or_else(|e| e.into_inner());
                if map.len() >= crate::os_services::MAX_NOTIFICATION_ITEMS * 2
                    && !map.contains_key(&notif.id)
                {
                    map.clear();
                }
                map.insert(notif.id, notif.clone());
            }
            crate::os_services::wpn::WpnEvent::Deleted(Some(id)) => {
                self.wpn_notifications
                    .write()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(id);
            }
            crate::os_services::wpn::WpnEvent::Deleted(None) => {}
        }

        let snap = crate::os_services::record_wpn_event_in_history(
            event,
            hydrated_item,
            removed_from_native,
        );
        {
            let mut guard = self
                .last_notifications
                .write()
                .unwrap_or_else(|e| e.into_inner());
            *guard = snap.clone();
        }
        self.sync_dock_badges_from_notifications(&snap.items);
        snap
    }

    /// Optimistically (`0ms`) removes one notification from `last_notifications` and dispatches
    /// asynchronous MTA removal (`UserNotificationListener::RemoveNotification` + persistent
    /// `NotificationDismissStore`).
    pub fn dismiss_notification(&self, id: u32) {
        let mut seen_keys = Vec::new();
        let mut removed_ft = 0_i64;
        let remaining_items = {
            let mut guard = self
                .last_notifications
                .write()
                .unwrap_or_else(|e| e.into_inner());
            for n in &guard.items {
                if n.id == id {
                    removed_ft = removed_ft.max(n.creation_filetime);
                    if !n.app_id.is_empty() {
                        seen_keys.push(n.app_id.clone());
                    }
                    if let Some(ref p) = n.parent_id {
                        seen_keys.push(p.clone());
                    }
                }
            }
            guard.items.retain(|n| n.id != id);
            guard.items.clone()
        };
        self.wpn_notifications
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&id);
        self.mark_notification_apps_seen(&seen_keys, removed_ft);
        self.sync_dock_badges_from_notifications(&remaining_items);
        self.update_toast_banner(move |state| {
            let _ = state.dismiss_by_id(id);
        });
        if self.is_headless {
            return;
        }
        if let Some(hub) = self.os_services_hub() {
            hub.dismiss_notification_async(id);
        } else {
            crate::os_services::dismiss_system_notification_async(id, |_| {});
        }
    }

    /// Optimistically (`0ms`) clears all notifications belonging to one application `group_key`
    /// and persists group dismissal to `NotificationDismissStore` + WinRT `RemoveNotification`.
    pub fn dismiss_notification_group(&self, group_key: &str) {
        let norm_key = group_key.trim().to_ascii_lowercase();
        if norm_key.is_empty() {
            return;
        }
        let mut ids = Vec::new();
        let mut max_filetime = 0_i64;
        let mut seen_keys = Vec::new();
        let remaining_items = {
            let mut guard = self
                .last_notifications
                .write()
                .unwrap_or_else(|e| e.into_inner());
            guard.items.retain(|n| {
                let item_key = if !n.group_key.trim().is_empty() {
                    n.group_key.trim().to_ascii_lowercase()
                } else {
                    n.app_name.trim().to_ascii_lowercase()
                };
                if item_key == norm_key {
                    ids.push(n.id);
                    max_filetime = max_filetime.max(n.creation_filetime);
                    if !n.app_id.is_empty() {
                        seen_keys.push(n.app_id.clone());
                    }
                    if let Some(ref p) = n.parent_id {
                        seen_keys.push(p.clone());
                    }
                    false
                } else {
                    true
                }
            });
            guard.items.clone()
        };
        {
            let mut map = self
                .wpn_notifications
                .write()
                .unwrap_or_else(|e| e.into_inner());
            for &id in &ids {
                map.remove(&id);
            }
        }
        {
            let mut expanded = self
                .nc_expanded_groups
                .write()
                .unwrap_or_else(|e| e.into_inner());
            expanded.retain(|k| !k.eq_ignore_ascii_case(&norm_key));
        }
        self.mark_notification_apps_seen(&seen_keys, max_filetime);
        self.sync_dock_badges_from_notifications(&remaining_items);
        let dismiss_ids = ids.clone();
        self.update_toast_banner(move |state| {
            for id in dismiss_ids {
                let _ = state.dismiss_by_id(id);
            }
        });
        if self.is_headless {
            return;
        }
        if let Some(hub) = self.os_services_hub() {
            hub.dismiss_notification_group_async(norm_key, ids, max_filetime);
        } else {
            crate::os_services::dismiss_system_notification_group_async(
                norm_key,
                ids,
                max_filetime,
                |_| {},
            );
        }
    }

    /// Optimistically (`0ms`) clears all notifications in `last_notifications` and dispatches
    /// asynchronous MTA clear-all (`RemoveNotification` + `ClearNotifications` + persistent
    /// `NotificationDismissStore` watermark).
    pub fn clear_all_notifications(&self) {
        let (current_ids, max_filetime, seen_keys) = {
            let mut guard = self
                .last_notifications
                .write()
                .unwrap_or_else(|e| e.into_inner());
            let ids: Vec<u32> = guard.items.iter().map(|n| n.id).collect();
            let max_ft = guard
                .items
                .iter()
                .map(|n| n.creation_filetime)
                .max()
                .unwrap_or(0);
            let mut keys = Vec::new();
            for n in &guard.items {
                if !n.app_id.is_empty() {
                    keys.push(n.app_id.clone());
                }
                if let Some(ref p) = n.parent_id {
                    keys.push(p.clone());
                }
            }
            guard.items.clear();
            (ids, max_ft, keys)
        };
        self.wpn_notifications
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.clear_notification_expanded_groups();
        self.mark_notification_apps_seen(&seen_keys, max_filetime);
        self.sync_dock_badges_from_notifications(&[]);
        self.update_toast_banner(|state| {
            let _ = state.dismiss_all();
        });
        if self.is_headless {
            return;
        }
        if let Some(hub) = self.os_services_hub() {
            hub.clear_all_notifications_async(current_ids, max_filetime);
        } else {
            crate::os_services::clear_all_system_notifications_async(
                current_ids,
                max_filetime,
                |_| {},
            );
        }
    }

    /// Activates the **already-running** source application of notification `id` off the UI thread
    /// and dismisses the clicked notification cleanly — strictly NEVER cold-spawning a new process
    /// when the source program is not currently running (matching native Windows 11 Action Center
    /// behavior for retained historical toasts):
    /// 1. Running app with an open/minimized window (`dock_entries` with live `hwnds`) ->
    ///    for packaged browser/UWP apps with a Toast `launch_arg` / protocol URI, routes the
    ///    payload to the running instance and falls back to focusing `hwnd`; for desktop apps,
    ///    directly restores/focuses `hwnd` (`relaunch_path = None`).
    /// 2. Running app minimized to the System Tray (`tray_entries` with live `hwnd`) ->
    ///    forwards a native tray left-click (`forward_tray_click`) to wake its existing window
    ///    without spawning a duplicate process.
    /// 3. Explicit Windows OS `ms-settings:...` system URI -> opens Settings.
    /// 4. Non-running program (`DismissOnlyNotRunning`) -> dismisses the retained notification
    ///    without launching any new process.
    pub fn activate_notification(&self, id: u32) {
        let item = {
            let guard = self
                .last_notifications
                .read()
                .unwrap_or_else(|e| e.into_inner());
            guard.items.iter().find(|n| n.id == id).cloned()
        };
        let Some(item) = item else {
            return;
        };

        let dock_entries = self
            .dock_entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let tray_entries = self
            .tray_entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();

        if let Some(matched_dock) = match_dock_entry_for_notification(&item, &dock_entries) {
            self.mark_notification_apps_seen(
                std::slice::from_ref(&matched_dock.app_id),
                item.creation_filetime,
            );
        }
        let plan = plan_notification_activation(&item, &dock_entries, &tray_entries);
        self.dismiss_notification(id);

        if self.is_headless {
            return;
        }

        match plan {
            NotificationActivatePlan::DismissOnlyNotRunning => {}
            NotificationActivatePlan::OpenSystemSettingsUri(uri) => {
                crate::os_services::thread_pool::submit_mta(move || {
                    let _ = open_settings_uri(&uri);
                });
            }
            NotificationActivatePlan::FocusRunningWindow {
                hwnd,
                deep_link_packaged,
            } => {
                crate::os_services::thread_pool::submit_mta(move || {
                    let raw_hwnd = HWND(hwnd as *mut _);
                    // Guard against the app closing between snapshot and click: never relaunch!
                    if !unsafe { IsWindow(Some(raw_hwnd)) }.as_bool() {
                        return;
                    }
                    if deep_link_packaged
                        && crate::os_services::activate_system_notification_on_mta(&item)
                    {
                        return;
                    }
                    let is_min = unsafe { IsIconic(raw_hwnd) }.as_bool();
                    if is_min {
                        // Pass `None` as relaunch path so a just-exited HWND can never cold-spawn.
                        let _ = restore_or_reopen_hwnd(hwnd, None);
                    } else {
                        let _ = focus_specific_hwnd(hwnd);
                    }
                });
            }
            NotificationActivatePlan::WakeRunningTray(tray) => {
                crate::os_services::thread_pool::submit_mta(move || {
                    let raw_hwnd = HWND(tray.hwnd as *mut _);
                    if !unsafe { IsWindow(Some(raw_hwnd)) }.as_bool() {
                        return;
                    }
                    let _ = forward_tray_click(&tray, TrayClickKind::LeftClick);
                });
            }
        }
    }
}

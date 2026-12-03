//! Popover/Control Center/Notification Center/Apps Launcher/Window Fan overlay state,
//! hover machines, tooltip release scheduling, and notification-to-app activation matching.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rune::AppHandle;
use shell_ui::{AppsLauncherState, RgbaImage, is_virtual_apps_launcher_id};
use shell_win32::{
    AppsRecentRecord, DockAppEntry, MonitorMetrics, SpotlightEntry, TrayClickKind, TrayIconEntry,
    current_windows_filetime, focus_specific_hwnd, forward_tray_click, open_settings_uri,
    restore_or_reopen_hwnd,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{IsIconic, IsWindow};

use crate::watchdog::monotonic_now_ms;

use super::dock::DOCK_POPOVER_OPEN_GLOBAL;
use super::runtime::{AppsLauncherToggleFn, ShellRuntime};

/// Seam-crossing grace duration (ms) keeping an open Window Fan alive while the pointer travels
/// vertically across the gap between the Dock icon and the Window Fan card.
pub const WINDOW_FAN_SEAM_GRACE_MS: u64 = 150;

/// Snapshot of a Dock slot currently under the pointer for Window Fan hover-dwell tracking.
#[derive(Debug, Clone, PartialEq)]
pub struct WindowFanHoveredSlot {
    pub monitor_hmonitor: isize,
    pub app_id: String,
    pub window_count: usize,
    pub anchor_x_dip: f32,
}

/// Pure tick input for [`WindowFanHoverMachine`].
#[derive(Debug, Clone, PartialEq)]
pub struct WindowFanTickInput {
    pub now_ms: u64,
    pub dwell_ms: u64,
    pub hovered_slot: Option<WindowFanHoveredSlot>,
    pub cursor_in_fan_card: bool,
    pub suppressed_by_ui: bool,
}

/// Output action produced by [`WindowFanHoverMachine::tick`].
#[derive(Debug, Clone, PartialEq)]
pub enum WindowFanAction {
    None,
    Open {
        monitor_hmonitor: isize,
        app_id: String,
        anchor_x_dip: f32,
    },
    Close,
}

/// Deterministic hover-dwell & seam-crossing state machine for the multi-window Dock Window Fan:
/// - Triggers at most once per hover visit after `dwell_ms` (default `400 ms`) when `window_count >= 2`.
/// - Never triggers for single-window (`<= 1`) or non-running icons.
/// - Enforces `150 ms` seam-crossing grace between the Dock slot and the open Window Fan card.
/// - Immediately suppresses & closes on drag start, context menu open, Dock click, or `Escape`,
///   and never reopens until the pointer leaves that icon slot and re-enters.
#[derive(Debug, Default)]
pub struct WindowFanHoverMachine {
    hovered_key: Option<(isize, String)>,
    dwell_started_ms: Option<u64>,
    shown_for_visit: bool,
    suppressed_for_visit: bool,
    active_fan: Option<(isize, String)>,
    seam_left_ms: Option<u64>,
}

impl WindowFanHoverMachine {
    pub fn new() -> Self {
        Self::default()
    }

    /// Marks the Window Fan as currently open for `(monitor_hmonitor, app_id)`.
    pub fn mark_opened(&mut self, monitor_hmonitor: isize, app_id: String) {
        self.active_fan = Some((monitor_hmonitor, app_id.clone()));
        self.hovered_key = Some((monitor_hmonitor, app_id));
        self.shown_for_visit = true;
        self.seam_left_ms = None;
    }

    /// Dismisses any active Window Fan and suppresses reopening for the remainder of the current
    /// hover visit until the pointer leaves the hovered slot and re-enters.
    pub fn dismiss_and_suppress_visit(&mut self) {
        self.active_fan = None;
        self.seam_left_ms = None;
        self.dwell_started_ms = None;
        self.suppressed_for_visit = true;
    }

    /// Returns `(monitor_hmonitor, app_id)` while a Window Fan is currently open.
    pub fn active_fan(&self) -> Option<(isize, &str)> {
        self.active_fan
            .as_ref()
            .map(|(hmon, id)| (*hmon, id.as_str()))
    }

    /// Advances the hover-dwell & seam-crossing state machine for `input`.
    pub fn tick(&mut self, input: WindowFanTickInput) -> WindowFanAction {
        let multi_hover = input
            .hovered_slot
            .as_ref()
            .filter(|slot| slot.window_count >= 2);
        let hovered_pair = multi_hover.map(|slot| (slot.monitor_hmonitor, slot.app_id.clone()));

        if input.suppressed_by_ui {
            let was_open = self.active_fan.is_some();
            self.active_fan = None;
            self.seam_left_ms = None;
            self.dwell_started_ms = None;
            if hovered_pair.is_some() {
                self.hovered_key = hovered_pair;
                self.suppressed_for_visit = true;
            } else {
                self.hovered_key = None;
                self.shown_for_visit = false;
                self.suppressed_for_visit = false;
            }
            return if was_open {
                WindowFanAction::Close
            } else {
                WindowFanAction::None
            };
        }

        if let Some(ref active) = self.active_fan {
            let on_active_slot = hovered_pair.as_ref() == Some(active);
            if input.cursor_in_fan_card || on_active_slot {
                self.seam_left_ms = None;
                return WindowFanAction::None;
            }

            // Switching directly onto a *different* multi-window Dock slot closes the old fan
            // immediately and starts dwelling on the newly hovered app.
            if let Some(slot) = multi_hover {
                let next_key = (slot.monitor_hmonitor, slot.app_id.clone());
                if next_key != *active {
                    self.active_fan = None;
                    self.seam_left_ms = None;
                    self.hovered_key = Some(next_key);
                    self.dwell_started_ms = Some(input.now_ms);
                    self.shown_for_visit = false;
                    self.suppressed_for_visit = false;
                    return WindowFanAction::Close;
                }
            }

            let left_at = *self.seam_left_ms.get_or_insert(input.now_ms);
            if input.now_ms.saturating_sub(left_at) >= WINDOW_FAN_SEAM_GRACE_MS {
                self.active_fan = None;
                self.seam_left_ms = None;
                if hovered_pair.is_none() {
                    self.hovered_key = None;
                    self.dwell_started_ms = None;
                    self.shown_for_visit = false;
                    self.suppressed_for_visit = false;
                }
                return WindowFanAction::Close;
            }
            return WindowFanAction::None;
        }

        // No active Window Fan: evaluate hover dwell on multi-window Dock icons.
        let Some(slot) = multi_hover else {
            self.hovered_key = None;
            self.dwell_started_ms = None;
            self.shown_for_visit = false;
            self.suppressed_for_visit = false;
            return WindowFanAction::None;
        };

        let key = (slot.monitor_hmonitor, slot.app_id.clone());
        if self.hovered_key.as_ref() != Some(&key) {
            self.hovered_key = Some(key);
            self.dwell_started_ms = Some(input.now_ms);
            self.shown_for_visit = false;
            self.suppressed_for_visit = false;
            return WindowFanAction::None;
        }

        if self.shown_for_visit || self.suppressed_for_visit {
            return WindowFanAction::None;
        }

        let started = *self.dwell_started_ms.get_or_insert(input.now_ms);
        if input.now_ms.saturating_sub(started) >= input.dwell_ms {
            self.shown_for_visit = true;
            self.active_fan = Some((slot.monitor_hmonitor, slot.app_id.clone()));
            self.seam_left_ms = None;
            return WindowFanAction::Open {
                monitor_hmonitor: slot.monitor_hmonitor,
                app_id: slot.app_id.clone(),
                anchor_x_dip: slot.anchor_x_dip,
            };
        }

        WindowFanAction::None
    }
}


impl ShellRuntime {
    /// Atomically publishes whether any `PopoverWindow` (and specifically a Dock-anchored popover)
    /// is currently open so the Dock Peek hysteresis loop never hides an active Dock context menu.
    #[allow(dead_code)]
    #[inline]
    pub fn set_popover_open(&self, open: bool, is_dock_popover: bool) {
        let dock_open = open && is_dock_popover;
        self.popover_open.store(open, Ordering::Release);
        self.dock_popover_open.store(dock_open, Ordering::Release);
        if !self.is_headless {
            DOCK_POPOVER_OPEN_GLOBAL.store(dock_open, Ordering::Release);
        }
    }

    /// Publishes whether the Control Center popover is currently open (read lock-free by the
    /// background MTA media & Volume HUD workers).
    #[inline]
    pub fn set_control_center_open(&self, open: bool) {
        self.is_control_center_open.store(open, Ordering::Release);
    }

    #[inline]
    pub fn is_control_center_open(&self) -> bool {
        self.is_control_center_open.load(Ordering::Acquire)
    }

    /// Publishes whether the standalone MenuBar Network Switcher popover is currently open.
    #[inline]
    pub fn set_network_menu_open(&self, open: bool) {
        self.is_network_menu_open.store(open, Ordering::Release);
    }

    #[inline]
    pub fn is_network_menu_open(&self) -> bool {
        self.is_network_menu_open.load(Ordering::Acquire)
    }

    /// Publishes whether the MenuBar Clock Notification Center popover is currently open.
    #[inline]
    pub fn set_notification_center_open(&self, open: bool) {
        self.is_notification_center_open
            .store(open, Ordering::Release);
    }

    #[inline]
    pub fn is_notification_center_open(&self) -> bool {
        self.is_notification_center_open.load(Ordering::Acquire)
    }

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

    /// Requests the background MTA status worker to refresh WinRT GSMTC media state immediately
    /// without ever blocking the STA UI thread.
    pub fn request_media_refresh(&self) {
        self.media_refresh_requested.store(true, Ordering::Release);
        let (lock, cv) = &*self.status_wake;
        if let Ok(mut woken) = lock.lock() {
            *woken = true;
            cv.notify_all();
        }
    }

    #[inline]
    pub fn take_media_refresh_requested(&self) -> bool {
        self.media_refresh_requested.swap(false, Ordering::AcqRel)
    }


    /// Schedules or clears the deferred tray-tooltip GPU SwapChain release deadline.
    #[inline]
    pub fn set_tooltip_release_delay(&self, delay_ms: Option<u64>) {
        let deadline = delay_ms
            .map(|d| monotonic_now_ms().saturating_add(d).max(1))
            .unwrap_or(0);
        self.tooltip_release_deadline_ms
            .store(deadline, Ordering::Release);
    }

    /// Returns `true` once when a scheduled deferred tooltip GPU release deadline has elapsed.
    #[inline]
    pub fn take_due_tooltip_release(&self) -> bool {
        let deadline = self.tooltip_release_deadline_ms.load(Ordering::Acquire);
        if deadline == 0 || monotonic_now_ms() < deadline {
            return false;
        }
        self.tooltip_release_deadline_ms
            .compare_exchange(deadline, 0, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }


    /// Returns `true` if any `PopoverWindow` is currently open.
    #[allow(dead_code)]
    #[inline]
    pub fn is_popover_open(&self) -> bool {
        self.popover_open.load(Ordering::Acquire)
    }

    /// Returns `true` if a Dock-anchored `PopoverWindow` (app or Recycle Bin context menu) is open.
    #[inline]
    pub fn is_dock_popover_open(&self) -> bool {
        self.dock_popover_open.load(Ordering::Acquire)
    }


    /// Binds the dedicated `"apps_launcher"` Rune `AppHandle<AppsLauncherState>` once constructed.
    #[allow(dead_code)]
    pub fn set_apps_launcher_handle(&self, handle: AppHandle<AppsLauncherState>) {
        *self
            .apps_launcher_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(handle);
    }

    /// Installs the UI-thread callback invoked when the `rune:apps` Dock icon is clicked or
    /// right-click `"apps:open"` is dispatched.
    #[allow(dead_code)]
    pub fn set_apps_launcher_toggle(&self, cb: AppsLauncherToggleFn) {
        *self
            .apps_launcher_toggle_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(cb);
    }

    /// Toggles the floating frosted-glass Apps Launcher centered above the triggering display.
    pub fn toggle_apps_launcher(&self, monitor: Option<MonitorMetrics>) {
        let cb = self
            .apps_launcher_toggle_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .cloned();
        if let Some(cb) = cb {
            cb(monitor);
        }
    }

    /// Queues a state update onto the `"apps_launcher"` Rune window handle if bound.
    #[allow(dead_code)]
    pub fn update_apps_launcher<F>(&self, f: F)
    where
        F: FnOnce(&mut AppsLauncherState) + Send + 'static,
    {
        let handle = self
            .apps_launcher_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(h) = handle {
            h.update(move |state, _| f(state));
        }
    }

    #[allow(dead_code)]
    pub fn open_apps_launcher_window(&self) {
        if let Some(h) = self
            .apps_launcher_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            h.open();
        }
    }

    #[allow(dead_code)]
    pub fn open_apps_launcher_window_at(&self, pos_px: (i32, i32)) {
        if let Some(h) = self
            .apps_launcher_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            h.set_position(pos_px);
            h.open();
        }
    }

    #[allow(dead_code)]
    pub fn hide_apps_launcher_window(&self) {
        if let Some(h) = self
            .apps_launcher_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            h.hide();
        }
    }

    /// Returns a cloned snapshot of recently launched Apps Launcher records (MRU, max 6).
    #[allow(dead_code)]
    pub fn apps_recent_records(&self) -> Vec<AppsRecentRecord> {
        self.apps_recent_store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .items()
            .to_vec()
    }

    /// Records a newly launched application in `apps_recent.json` (atomic write strictly on launch).
    #[allow(dead_code)]
    pub fn record_apps_launcher_launch(&self, record: AppsRecentRecord) {
        let mut store = self
            .apps_recent_store
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Err(err) = store.record_launch(record) {
            eprintln!("[shell-app] AppsRecentStore::record_launch failed: {err}");
        }
    }


    /// Allocates a new monotonically increasing Window Fan thumbnail request ID.
    pub fn next_fan_request_id(&self) -> u64 {
        self.fan_request_id
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1)
    }

    /// Invalidates all in-flight Window Fan thumbnail requests by advancing the monotonic ID.
    pub fn invalidate_fan_requests(&self) -> u64 {
        self.next_fan_request_id()
    }

    /// Returns the latest active Window Fan thumbnail request ID.
    #[inline]
    pub fn current_fan_request_id(&self) -> u64 {
        self.fan_request_id.load(Ordering::Acquire)
    }

    /// Advances the Window Fan hover-dwell & seam-crossing state machine.
    #[allow(dead_code)]
    pub fn tick_window_fan(&self, input: WindowFanTickInput) -> WindowFanAction {
        self.window_fan_machine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .tick(input)
    }

    /// Records that a Window Fan has opened for `(monitor_hmonitor, app_id)`.
    pub fn mark_window_fan_opened(&self, monitor_hmonitor: isize, app_id: String) {
        self.window_fan_machine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .mark_opened(monitor_hmonitor, app_id);
    }

    /// Dismisses any active Window Fan visit, advances `fan_request_id` to cancel stale background
    /// thumbnail jobs, and suppresses reopening while the pointer stays stationary on that icon.
    pub fn dismiss_window_fan_visit(&self) {
        let _ = self.invalidate_fan_requests();
        self.window_fan_machine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .dismiss_and_suppress_visit();
    }

    /// Returns `(monitor_hmonitor, app_id)` if a Window Fan is currently active.
    #[allow(dead_code)]
    pub fn active_window_fan_target(&self) -> Option<(isize, String)> {
        self.window_fan_machine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .active_fan()
            .map(|(h, id)| (h, id.to_string()))
    }

}

fn strip_attribution_prefix(attribution: &str) -> &str {
    let trimmed = attribution.trim();
    for prefix in ["通过 ", "通过", "来自 ", "来自", "via ", "from ", "by "] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            return rest.trim();
        }
        if trimmed.len() >= prefix.len()
            && trimmed
                .get(..prefix.len())
                .is_some_and(|p| p.eq_ignore_ascii_case(prefix))
        {
            return trimmed[prefix.len()..].trim();
        }
    }
    trimmed
}

fn extract_aumid_tail_token(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Strip path prefix if `raw` is a file path (`C:\...\Antigravity.exe`)
    if let Some(stem) = Path::new(trimmed)
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|_| trimmed.contains('\\') || trimmed.contains('/'))
    {
        return Some(stem.to_ascii_lowercase());
    }
    // For `PackageFamilyName!App` or `com.squirrel.App.App`, extract the most descriptive token.
    let before_bang = trimmed.split('!').next().unwrap_or(trimmed);
    let before_pkg = before_bang.split('_').next().unwrap_or(before_bang);
    let last_seg = before_pkg
        .rsplit('.')
        .find(|seg| {
            let l = seg.to_ascii_lowercase();
            !l.is_empty() && l != "app" && l != "stable" && l != "exe"
        })
        .unwrap_or(before_pkg);
    let clean = last_seg.trim().to_ascii_lowercase();
    (clean.len() >= 2).then_some(clean)
}

fn score_notification_app_match(
    item: &crate::os_services::SystemNotificationItem,
    candidate_id: &str,
    candidate_aumid: Option<&str>,
    candidate_title: &str,
    candidate_exe_stem: Option<&str>,
) -> u8 {
    let app_id = item.app_id.trim();
    let parent_id = item.parent_id.as_deref().map(str::trim).unwrap_or("");
    let app_name = item.app_name.trim();
    let attr_app = strip_attribution_prefix(&item.attribution);

    if !app_id.is_empty()
        && (candidate_id.eq_ignore_ascii_case(app_id)
            || candidate_aumid.is_some_and(|a| a.eq_ignore_ascii_case(app_id)))
    {
        return 100;
    }
    if !parent_id.is_empty()
        && (candidate_id.eq_ignore_ascii_case(parent_id)
            || candidate_aumid.is_some_and(|a| a.eq_ignore_ascii_case(parent_id)))
    {
        return 95;
    }

    let cand_title_low = candidate_title.trim().to_ascii_lowercase();
    let cand_stem_low = candidate_exe_stem
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let compact = |s: &str| -> String {
        s.chars()
            .filter(|c| !c.is_whitespace() && *c != '-' && *c != '_')
            .collect()
    };
    let cand_stem_compact = compact(&cand_stem_low);

    if !app_name.is_empty() {
        let name_low = app_name.to_ascii_lowercase();
        let name_compact = compact(&name_low);
        if cand_title_low == name_low
            || (!cand_stem_low.is_empty()
                && (cand_stem_low == name_low || cand_stem_compact == name_compact))
        {
            return 90;
        }
    }

    if let Some(tail) = extract_aumid_tail_token(app_id) {
        let tail_compact = compact(&tail);
        if cand_title_low == tail
            || (!cand_stem_low.is_empty()
                && (cand_stem_low == tail || cand_stem_compact == tail_compact))
        {
            return 85;
        }
    }

    if !attr_app.is_empty() {
        let attr_low = attr_app.to_ascii_lowercase();
        if cand_title_low == attr_low
            || (attr_low.contains("edge") && cand_stem_low == "msedge")
            || (attr_low.contains("chrome") && cand_stem_low == "chrome")
            || (attr_low.contains("firefox") && cand_stem_low == "firefox")
        {
            return 80;
        }
    }

    if let Some(tail) = extract_aumid_tail_token(parent_id)
        && ((tail.contains("edge") && cand_stem_low == "msedge")
            || (!cand_stem_low.is_empty() && cand_stem_low == tail)
            || cand_title_low == tail)
    {
        return 75;
    }

    // Soft containment for names like `Qoder CN` vs `Qoder` (only when >= 4 chars).
    if !app_name.is_empty() && !cand_title_low.is_empty() {
        let name_low = app_name.to_ascii_lowercase();
        if (name_low.len() >= 4 && cand_title_low.contains(&name_low))
            || (cand_title_low.len() >= 4 && name_low.contains(&cand_title_low))
        {
            return 60;
        }
    }
    0
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum NotificationActivatePlan {
    FocusRunningWindow {
        hwnd: isize,
        deep_link_packaged: bool,
    },
    WakeRunningTray(TrayIconEntry),
    OpenSystemSettingsUri(String),
    DismissOnlyNotRunning,
}

fn match_running_dock_entry_for_notification<'a>(
    item: &crate::os_services::SystemNotificationItem,
    dock_entries: &'a [DockAppEntry],
) -> Option<&'a DockAppEntry> {
    let mut best: Option<(u8, &'a DockAppEntry)> = None;
    for entry in dock_entries {
        if is_virtual_apps_launcher_id(&entry.app_id)
            || !entry.is_running
            || !entry.hwnds.iter().any(|&h| h != 0)
        {
            continue;
        }
        let stem = entry
            .exe_path
            .as_deref()
            .and_then(|p| p.file_stem())
            .and_then(|s| s.to_str());
        let score = score_notification_app_match(item, &entry.app_id, None, &entry.title, stem);
        if score > 0 && best.is_none_or(|(s, _)| score > s) {
            best = Some((score, entry));
        }
    }
    best.map(|(_, e)| e)
}

fn match_running_tray_entry_for_notification<'a>(
    item: &crate::os_services::SystemNotificationItem,
    tray_entries: &'a [TrayIconEntry],
) -> Option<&'a TrayIconEntry> {
    let mut best: Option<(u8, &'a TrayIconEntry)> = None;
    for entry in tray_entries {
        if entry.hwnd == 0 {
            continue;
        }
        let stem = Path::new(&entry.exe_name)
            .file_stem()
            .and_then(|s| s.to_str());
        let score = score_notification_app_match(item, &entry.id, None, &entry.tooltip, stem);
        if score > 0 && best.is_none_or(|(s, _)| score > s) {
            best = Some((score, entry));
        }
    }
    best.map(|(_, e)| e)
}

/// Computes the exact activation plan for clicking a notification card without ever cold-spawning
/// a brand-new process for an application that is not currently running.
pub(super) fn plan_notification_activation(
    item: &crate::os_services::SystemNotificationItem,
    dock_entries: &[DockAppEntry],
    tray_entries: &[TrayIconEntry],
) -> NotificationActivatePlan {
    let launch = item.launch_arg.trim();
    let is_ms_settings = launch.len() > "ms-settings:".len()
        && launch
            .get(.."ms-settings:".len())
            .is_some_and(|p| p.eq_ignore_ascii_case("ms-settings:"));

    if let Some(running_dock) = match_running_dock_entry_for_notification(item, dock_entries)
        && let Some(hwnd) = running_dock
            .hwnds
            .iter()
            .copied()
            .find(|&h| h != 0 && !unsafe { IsIconic(HWND(h as *mut _)) }.as_bool())
            .or_else(|| running_dock.hwnds.iter().copied().find(|&h| h != 0))
    {
        let is_packaged_immersive = item.app_id.contains('!')
            || item.parent_id.as_deref().is_some_and(|p| p.contains('!'));
        let has_protocol_or_payload = !launch.is_empty()
            && (item.activation_type.eq_ignore_ascii_case("protocol")
                || crate::os_services::looks_like_activation_uri(launch)
                || is_packaged_immersive);
        return NotificationActivatePlan::FocusRunningWindow {
            hwnd,
            deep_link_packaged: is_packaged_immersive && has_protocol_or_payload,
        };
    }

    if let Some(running_tray) = match_running_tray_entry_for_notification(item, tray_entries) {
        return NotificationActivatePlan::WakeRunningTray(running_tray.clone());
    }

    if is_ms_settings {
        return NotificationActivatePlan::OpenSystemSettingsUri(launch.to_string());
    }

    NotificationActivatePlan::DismissOnlyNotRunning
}

pub(super) fn match_dock_entry_for_notification<'a>(
    item: &crate::os_services::SystemNotificationItem,
    dock_entries: &'a [DockAppEntry],
) -> Option<&'a DockAppEntry> {
    let mut best: Option<(u8, &'a DockAppEntry)> = None;
    for entry in dock_entries {
        if is_virtual_apps_launcher_id(&entry.app_id) {
            continue;
        }
        let stem = entry
            .exe_path
            .as_deref()
            .and_then(|p| p.file_stem())
            .and_then(|s| s.to_str());
        let mut score = score_notification_app_match(item, &entry.app_id, None, &entry.title, stem);
        if score == 0 {
            continue;
        }
        // Prefer running entries with live windows on ties.
        if !entry.hwnds.is_empty() {
            score = score.saturating_add(2);
        }
        if best.is_none_or(|(s, _)| score > s) {
            best = Some((score, entry));
        }
    }
    best.map(|(_, e)| e)
}

fn match_catalog_entry_for_notification<'a>(
    item: &crate::os_services::SystemNotificationItem,
    catalog: &'a [SpotlightEntry],
) -> Option<&'a SpotlightEntry> {
    let mut best: Option<(u8, &'a SpotlightEntry)> = None;
    for entry in catalog {
        let stem = entry
            .launch_path
            .as_deref()
            .and_then(|p| p.file_stem())
            .and_then(|s| s.to_str());
        let score = score_notification_app_match(
            item,
            &entry.id,
            entry.aumid.as_deref(),
            &entry.title,
            stem,
        );
        if score > 0 && best.is_none_or(|(s, _)| score > s) {
            best = Some((score, entry));
        }
    }
    best.map(|(_, e)| e)
}


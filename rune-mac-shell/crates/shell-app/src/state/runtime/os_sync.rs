//! Toast banner, WPN metadata, OsServicesHub, theme/personalization, and UWP catalog sync.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use rune::AppHandle;
use shell_ui::{PopoverState, ToastBannerState};
use shell_win32::{SpotlightEntry, query_system_reduce_transparency};

use super::types::ShellRuntime;
use crate::state::icons::merge_shortcut_and_uwp_entries;

impl ShellRuntime {
    /// Registers or clears the Volume HUD Rune [`AppHandle`].
    pub fn set_volume_hud_handle(&self, handle: Option<AppHandle<PopoverState>>) {
        *self
            .core_flags
            .volume_hud_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = handle;
    }

    /// Dispatches a state mutation closure onto the Volume HUD surface if registered.
    pub fn update_volume_hud(&self, f: impl FnOnce(&mut PopoverState) + Send + 'static) {
        let handle = self
            .core_flags
            .volume_hud_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(h) = handle {
            h.update(move |state, _| f(state));
        }
    }

    /// Registers or clears the desktop Toast Notification Banner Rune [`AppHandle`].
    pub fn set_toast_banner_handle(&self, handle: Option<AppHandle<ToastBannerState>>) {
        *self
            .core_flags
            .toast_banner_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = handle;
    }

    /// Dispatches a state mutation closure onto the desktop Toast Notification Banner surface if
    /// registered (no-op in headless mode).
    pub fn update_toast_banner(&self, f: impl FnOnce(&mut ToastBannerState) + Send + 'static) {
        let handle = self
            .core_flags
            .toast_banner_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(h) = handle {
            h.update(move |state, _| f(state));
        }
    }

    /// Records whether the user's pre-takeover `NOC_GLOBAL_SETTING_TOASTS_ENABLED` value was `0`.
    pub fn set_wpn_user_originally_disabled(&self, disabled: bool) {
        self.core_flags
            .wpn_user_originally_disabled
            .store(disabled, Ordering::Release);
    }

    /// Returns whether the user originally had Windows native toast banners disabled (`0`).
    #[inline]
    pub fn wpn_user_originally_disabled(&self) -> bool {
        self.core_flags
            .wpn_user_originally_disabled
            .load(Ordering::Acquire)
    }

    /// Returns `true` when the shell's active visual theme is Dark Mode (derived from Windows
    /// Personalization `SystemUsesLightTheme`, defaulting to dark).
    #[inline]
    pub fn effective_dark_theme(&self) -> bool {
        !self
            .last_personalize
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .system_uses_light_theme
    }

    /// Looks up the captured [`crate::os_services::wpn::WpnNotification`] metadata for `id`.
    pub fn lookup_wpn_notification(
        &self,
        id: u32,
    ) -> Option<crate::os_services::wpn::WpnNotification> {
        self.wpn_notifications
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(&id)
            .cloned()
    }

    /// Finds all tracked notification IDs matching `(aumid, tag)` (used for tray balloon withdrawal).
    pub fn find_wpn_notification_ids_by_tag(&self, aumid: &str, tag: &str) -> Vec<u32> {
        if aumid.is_empty() || tag.is_empty() {
            return Vec::new();
        }
        self.wpn_notifications
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .filter(|n| n.aumid.eq_ignore_ascii_case(aumid) && n.tag == tag)
            .map(|n| n.id)
            .collect()
    }

    /// Registers or clears the live event-driven [`crate::os_services::OsServicesHub`] handle.
    pub fn set_os_services_hub(&self, hub: Option<Arc<crate::os_services::OsServicesHub>>) {
        *self
            .os_services_hub
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = hub;
    }

    /// Clones the live [`crate::os_services::OsServicesHub`] handle if started.
    pub fn os_services_hub(&self) -> Option<Arc<crate::os_services::OsServicesHub>> {
        self.os_services_hub
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Stores the latest Windows Personalization snapshot and synchronizes `Reduce Transparency`
    /// while preserving the shell's default dark visual baseline.
    pub fn apply_personalize_snapshot(&self, snap: crate::os_services::PersonalizeSnapshot) {
        let changed = {
            let mut guard = self
                .last_personalize
                .write()
                .unwrap_or_else(|e| e.into_inner());
            let prev = *guard;
            *guard = snap;
            prev != snap
        };
        let reduce_tp = if self.is_headless {
            !snap.enable_transparency
        } else {
            !snap.enable_transparency || query_system_reduce_transparency()
        };
        let dark = !snap.system_uses_light_theme;
        self.update_toast_banner(move |state| {
            state.set_dark(dark);
        });
        if !self.is_headless {
            self.dock_handle.update(move |state, _| {
                state.dark = dark;
            });
            self.broadcast_to_all_menubars(move |state| {
                state.dark = dark;
            });
            self.popover_handle.update(move |state, _| {
                state.dark = dark;
            });
            self.spotlight_handle.update(move |state, _| {
                state.dark = dark;
            });
            self.update_apps_launcher(move |state| {
                state.dark = dark;
            });
            self.update_volume_hud(move |state| {
                state.dark = dark;
            });
            self.wake_dock_surface();
            self.wake_all_menubar_surfaces();
        }
        self.sync_os_reduce_transparency(reduce_tp);
        if changed && let Some(sm) = self.stage_manager_handle() {
            sm.notify_theme_changed();
        }
    }

    /// Re-reads `HKCU\...\Themes\Personalize` (e.g., on `WM_SETTINGCHANGE`) and applies updates.
    pub fn refresh_personalize_from_os(&self) -> crate::os_services::PersonalizeSnapshot {
        if self.is_headless {
            return *self
                .last_personalize
                .read()
                .unwrap_or_else(|e| e.into_inner());
        }
        if let Some(hub) = self.os_services_hub() {
            hub.refresh_personalize()
        } else {
            let fresh = crate::os_services::registry::read_personalize_snapshot();
            self.apply_personalize_snapshot(fresh);
            fresh
        }
    }

    /// Returns the latest cached [`crate::os_services::PersonalizeSnapshot`].
    #[allow(dead_code)]
    pub fn personalize_snapshot(&self) -> crate::os_services::PersonalizeSnapshot {
        *self
            .last_personalize
            .read()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// Stores the latest WinRT `PackageManager` UWP/MSIX app catalog discovered on MTA.
    pub fn set_discovered_uwp_apps(&self, apps: Vec<crate::os_services::AppLaunchEntry>) {
        self.core_flags
            .uwp_discovery_started
            .store(true, Ordering::Release);
        *self
            .discovered_uwp_apps
            .write()
            .unwrap_or_else(|e| e.into_inner()) = apps;
    }

    /// Ensures asynchronous MTA UWP/MSIX discovery has been kicked off at least once without
    /// blocking the UI thread or cold startup.
    pub fn ensure_uwp_discovery_started(self: &Arc<Self>) {
        if self.is_headless {
            return;
        }
        if self
            .core_flags
            .uwp_discovery_started
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        if let Some(hub) = self.os_services_hub() {
            hub.refresh_uwp_apps_async();
        } else {
            let rt = Arc::clone(self);
            crate::os_services::discover_uwp_apps_async(move |apps| {
                rt.set_discovered_uwp_apps(apps);
            });
        }
    }

    /// Returns a cloned snapshot of discovered UWP/MSIX applications.
    pub fn discovered_uwp_apps_snapshot(&self) -> Vec<crate::os_services::AppLaunchEntry> {
        self.discovered_uwp_apps
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Merges the 4-source shortcut catalog with discovered UWP/MSIX packages via 3-tier
    /// deduplication (zero disk/WinRT I/O on the UI thread).
    pub fn merged_launcher_catalog(&self, shortcuts: Vec<SpotlightEntry>) -> Vec<SpotlightEntry> {
        let uwp = self.discovered_uwp_apps_snapshot();
        merge_shortcut_and_uwp_entries(shortcuts, uwp, self.locale())
    }
}

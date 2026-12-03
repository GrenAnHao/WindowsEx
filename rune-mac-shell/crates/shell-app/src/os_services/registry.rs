#![forbid(unsafe_code)]
//! Safe, zero-`unsafe` Windows Registry accessors backed by `windows-registry`.
//!
//! Covers:
//! - Windows Personalization (`HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize`):
//!   `EnableTransparency`, `AppsUseLightTheme`, `SystemUsesLightTheme`.
//! - System Tray promotion settings (`HKCU\Control Panel\NotifyIconSettings`):
//!   enumeration (`ExecutablePath`, `UID`, `InitialTooltip`, `IsPromoted`) and atomic DWORD updates.
//! - Generic safe `HKCU` / `HKLM` typed reads.

use windows_registry::{CURRENT_USER, Key, LOCAL_MACHINE};

use super::PersonalizeSnapshot;

/// Registry subkey path under `HKCU` for Windows Personalization theme/transparency flags.
pub const PERSONALIZE_REG_PATH: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";

/// Registry subkey path under `HKCU` for Windows 11 System Tray icon settings.
pub const NOTIFY_ICON_SETTINGS_REG_PATH: &str = r"Control Panel\NotifyIconSettings";

/// One persisted entry under `HKCU\Control Panel\NotifyIconSettings\<subkey>`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NotifyIconSettingRecord {
    pub subkey_name: String,
    pub executable_path: Option<String>,
    pub uid: Option<u32>,
    pub initial_tooltip: Option<String>,
    pub is_promoted: Option<bool>,
}

/// Reads `EnableTransparency`, `AppsUseLightTheme`, and `SystemUsesLightTheme` from an open
/// Personalize registry key, falling back to macOS-safe defaults when individual values are absent.
pub fn read_personalize_snapshot_from(key: &Key) -> PersonalizeSnapshot {
    let enable_transparency = key
        .get_u32("EnableTransparency")
        .map(|v| v != 0)
        .unwrap_or(true);
    let apps_use_light_theme = key
        .get_u32("AppsUseLightTheme")
        .map(|v| v != 0)
        .unwrap_or(false);
    let system_uses_light_theme = key
        .get_u32("SystemUsesLightTheme")
        .map(|v| v != 0)
        .unwrap_or(false);
    PersonalizeSnapshot {
        enable_transparency,
        apps_use_light_theme,
        system_uses_light_theme,
    }
}

/// Reads the live OS Personalization snapshot from
/// `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize`.
pub fn read_personalize_snapshot() -> PersonalizeSnapshot {
    match CURRENT_USER.open(PERSONALIZE_REG_PATH) {
        Ok(key) => read_personalize_snapshot_from(&key),
        Err(_) => PersonalizeSnapshot::default(),
    }
}

/// Enumerates `NotifyIconSettingRecord` entries from an arbitrary `(root, subkey)` registry tree
/// (shared by production `HKCU\Control Panel\NotifyIconSettings` and isolated unit tests).
pub fn enumerate_notify_icon_settings_under(
    root: &Key,
    base_subkey: &str,
) -> Vec<NotifyIconSettingRecord> {
    let Ok(parent) = root.open(base_subkey) else {
        return Vec::new();
    };
    let Ok(key_iter) = parent.keys() else {
        return Vec::new();
    };

    let mut records = Vec::new();
    for subkey_name in key_iter {
        let Ok(child) = parent.open(&subkey_name) else {
            continue;
        };
        let executable_path = child
            .get_string("ExecutablePath")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let uid = child.get_u32("UID").ok();
        let initial_tooltip = child
            .get_string("InitialTooltip")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let is_promoted = child.get_u32("IsPromoted").ok().map(|v| v != 0);

        records.push(NotifyIconSettingRecord {
            subkey_name,
            executable_path,
            uid,
            initial_tooltip,
            is_promoted,
        });
    }
    records.sort_by(|a, b| a.subkey_name.cmp(&b.subkey_name));
    records
}

/// Enumerates all system tray icon records under `HKCU\Control Panel\NotifyIconSettings`.
pub fn enumerate_notify_icon_settings() -> Vec<NotifyIconSettingRecord> {
    enumerate_notify_icon_settings_under(CURRENT_USER, NOTIFY_ICON_SETTINGS_REG_PATH)
}

/// Updates `IsPromoted` (`REG_DWORD`, `0` or `1`) under `root\<base_subkey>\<subkey_name>`.
pub fn set_notify_icon_promoted_under(
    root: &Key,
    base_subkey: &str,
    subkey_name: &str,
    promoted: bool,
) -> Result<(), String> {
    let clean_name = subkey_name.trim();
    if clean_name.is_empty() || clean_name.contains('\\') || clean_name.contains('/') {
        return Err(format!("invalid NotifyIconSettings subkey name: {subkey_name:?}"));
    }
    let full_path = format!(r"{base_subkey}\{clean_name}");
    let key = root
        .options()
        .read()
        .write()
        .open(&full_path)
        .map_err(|e| format!("failed to open registry key {full_path}: {e}"))?;
    key.set_u32("IsPromoted", u32::from(promoted))
        .map_err(|e| format!("failed to write IsPromoted under {full_path}: {e}"))
}

/// Updates `IsPromoted` (`REG_DWORD`) for an existing tray icon under
/// `HKCU\Control Panel\NotifyIconSettings\<subkey_name>`.
pub fn set_notify_icon_promoted(subkey_name: &str, promoted: bool) -> Result<(), String> {
    set_notify_icon_promoted_under(
        CURRENT_USER,
        NOTIFY_ICON_SETTINGS_REG_PATH,
        subkey_name,
        promoted,
    )
}

/// Safe `REG_DWORD` read from `HKEY_CURRENT_USER`.
pub fn read_hkcu_u32(subkey: &str, value_name: &str) -> Option<u32> {
    CURRENT_USER.open(subkey).ok()?.get_u32(value_name).ok()
}

/// Safe string read from `HKEY_LOCAL_MACHINE` (e.g., Windows NT `CurrentVersion` metadata).
pub fn read_hklm_string(subkey: &str, value_name: &str) -> Option<String> {
    LOCAL_MACHINE
        .open(subkey)
        .ok()?
        .get_string(value_name)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RAII guard that automatically removes the isolated test registry subtree on drop (including
    /// on panic unwind) so unit tests never leave behind registry artifacts.
    struct TempHkcuTreeGuard {
        path: String,
    }

    impl TempHkcuTreeGuard {
        fn create(suffix: &str) -> Self {
            let pid = std::process::id();
            let path = format!(r"Software\RuneMacShellTest\os_services_unit_{pid}_{suffix}");
            let _ = CURRENT_USER.remove_tree(&path);
            let _ = CURRENT_USER
                .create(&path)
                .expect("create isolated HKCU test key");
            Self { path }
        }
    }

    impl Drop for TempHkcuTreeGuard {
        fn drop(&mut self) {
            let _ = CURRENT_USER.remove_tree(&self.path);
        }
    }

    #[test]
    fn personalize_snapshot_round_trip_in_isolated_hkcu_key() {
        let guard = TempHkcuTreeGuard::create("personalize");
        let key = CURRENT_USER
            .create(&guard.path)
            .expect("open isolated personalize key");

        // Missing values yield safe defaults.
        assert_eq!(
            read_personalize_snapshot_from(&key),
            PersonalizeSnapshot {
                enable_transparency: true,
                apps_use_light_theme: false,
                system_uses_light_theme: false,
            }
        );

        key.set_u32("EnableTransparency", 0).unwrap();
        key.set_u32("AppsUseLightTheme", 1).unwrap();
        key.set_u32("SystemUsesLightTheme", 1).unwrap();
        assert_eq!(
            read_personalize_snapshot_from(&key),
            PersonalizeSnapshot {
                enable_transparency: false,
                apps_use_light_theme: true,
                system_uses_light_theme: true,
            }
        );

        key.set_u32("EnableTransparency", 1).unwrap();
        key.set_u32("AppsUseLightTheme", 0).unwrap();
        key.set_u32("SystemUsesLightTheme", 0).unwrap();
        assert_eq!(
            read_personalize_snapshot_from(&key),
            PersonalizeSnapshot {
                enable_transparency: true,
                apps_use_light_theme: false,
                system_uses_light_theme: false,
            }
        );

        // Live OS read must also succeed without panicking.
        let _live = read_personalize_snapshot();
    }

    #[test]
    fn notify_icon_settings_enumerate_and_toggle_promoted_round_trip() {
        let guard = TempHkcuTreeGuard::create("notify_icons");
        let base = format!(r"{}\NotifyIconSettings", guard.path);
        let child_a = CURRENT_USER
            .create(format!(r"{base}\10001"))
            .expect("create child 10001");
        child_a
            .set_string("ExecutablePath", r"C:\Program Files\Demo\demo.exe")
            .unwrap();
        child_a.set_u32("UID", 42).unwrap();
        child_a.set_string("InitialTooltip", "Demo Tray").unwrap();
        child_a.set_u32("IsPromoted", 0).unwrap();

        let child_b = CURRENT_USER
            .create(format!(r"{base}\10002"))
            .expect("create child 10002");
        child_b
            .set_string("ExecutablePath", r"C:\Program Files\Other\other.exe")
            .unwrap();
        child_b.set_u32("IsPromoted", 1).unwrap();

        let records = enumerate_notify_icon_settings_under(CURRENT_USER, &base);
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].subkey_name, "10001");
        assert_eq!(
            records[0].executable_path.as_deref(),
            Some(r"C:\Program Files\Demo\demo.exe")
        );
        assert_eq!(records[0].uid, Some(42));
        assert_eq!(records[0].initial_tooltip.as_deref(), Some("Demo Tray"));
        assert_eq!(records[0].is_promoted, Some(false));
        assert_eq!(records[1].subkey_name, "10002");
        assert_eq!(records[1].is_promoted, Some(true));

        set_notify_icon_promoted_under(CURRENT_USER, &base, "10001", true)
            .expect("promote 10001");
        set_notify_icon_promoted_under(CURRENT_USER, &base, "10002", false)
            .expect("demote 10002");

        let updated = enumerate_notify_icon_settings_under(CURRENT_USER, &base);
        assert_eq!(updated[0].is_promoted, Some(true));
        assert_eq!(updated[1].is_promoted, Some(false));

        // Reject invalid path-traversal names.
        assert!(set_notify_icon_promoted_under(CURRENT_USER, &base, r"..\evil", true).is_err());
        assert!(set_notify_icon_promoted_under(CURRENT_USER, &base, "", true).is_err());

        // Drop removes temp tree cleanly.
        let path_copy = guard.path.clone();
        drop(guard);
        assert!(
            CURRENT_USER.open(&path_copy).is_err(),
            "TempHkcuTreeGuard must remove isolated test registry tree on drop"
        );
    }

    #[test]
    fn hklm_current_version_product_name_is_readable() {
        let product = read_hklm_string(
            r"SOFTWARE\Microsoft\Windows NT\CurrentVersion",
            "ProductName",
        );
        assert!(
            product.is_some_and(|s| !s.is_empty()),
            "expected HKLM Windows NT CurrentVersion\\ProductName to be readable"
        );
    }
}

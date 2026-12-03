//! Safe Windows native toast banner suppression & guaranteed restoration (Design D4).
//!
//! Operates exclusively on:
//! `HKCU\Software\Microsoft\Windows\CurrentVersion\Notifications\Settings`
//! value `NOC_GLOBAL_SETTING_TOASTS_ENABLED` (`REG_DWORD`) via `windows-registry`.
//!
//! Setting `NOC_GLOBAL_SETTING_TOASTS_ENABLED = 0` suppresses Windows' native toast popup banner
//! while preserving full `WpnUserService` ingestion, `wpndatabase.db` persistence, and
//! `INotificationControllerDataSink` real-time push callbacks.
//!
//! # Crash-Safety Invariants
//! 1. **Backup before write**: `%APPDATA%\rune-mac-shell\wpn_suppress.json` is written atomically
//!    (`sync_all` + `MoveFileExW(MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)`) BEFORE any
//!    registry mutation. If backup fails, the registry is never touched.
//! 2. **Crash-restart preservation**: If a valid marker already exists from a previously killed
//!    run, its recorded `original_value` is preserved instead of overwritten with the already-`0`
//!    suppressed value.
//! 3. **Idempotent restoration**: [`restore_from_backup`] restores `Some(0)`/`Some(1)` or deletes
//!    the value when originally absent (`None`), deletes the marker, and broadcasts
//!    `WM_SETTINGCHANGE` asynchronously. Registered with
//!    `shell_win32::explorer_guard::register_extra_emergency_restore_hook` so all 4 fail-safe
//!    restoration paths (panic hook, console control handler, RAII drop, `Ctrl+Alt+Shift+Q`) plus
//!    startup self-check (`check_and_restore_stale_marker`) guarantee recovery.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Storage::FileSystem::{
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
};
use windows::core::HSTRING;
use windows_registry::{CURRENT_USER, Key};

/// Registry subkey under `HKCU` holding global Windows notification banner presentation settings.
pub const NOTIFICATIONS_SETTINGS_SUBKEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Notifications\Settings";

/// `REG_DWORD` value toggling native Windows toast popup presentation (`0` = suppress banners,
/// `1` or absent = show banners).
pub const TOASTS_ENABLED_VALUE_NAME: &str = "NOC_GLOBAL_SETTING_TOASTS_ENABLED";

const BACKUP_SCHEMA_VERSION: u32 = 1;

static SUPPRESS_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static USER_ORIGINALLY_DISABLED: AtomicBool = AtomicBool::new(false);

fn suppress_lock() -> &'static Mutex<()> {
    SUPPRESS_LOCK.get_or_init(|| Mutex::new(()))
}

/// Persisted snapshot of the user's pre-takeover `NOC_GLOBAL_SETTING_TOASTS_ENABLED` state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SuppressBackup {
    /// Original `REG_DWORD` value prior to takeover:
    /// - `None` if the value did not exist,
    /// - `Some(0)` if the user had already disabled native toast banners,
    /// - `Some(1)` (or another non-zero value) if native toast banners were enabled.
    pub original_value: Option<u32>,
    /// PID of the process that recorded the backup.
    pub pid: u32,
}

/// Outcome of enabling native toast suppression.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SuppressStatus {
    /// Original registry value backed up before writing `0`.
    pub original_value: Option<u32>,
    /// `true` when the user originally had `NOC_GLOBAL_SETTING_TOASTS_ENABLED == 0`.
    /// Callers must respect this by routing notifications into Notification Center without popping
    /// self-drawn desktop banners.
    pub user_originally_disabled: bool,
}

/// Outcome of startup stale-marker self-check ([`check_and_restore_stale_marker`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StaleMarkerAction {
    /// No leftover marker file was present.
    Clean,
    /// Found a stale marker while takeover is disabled; restored original value and removed marker.
    RestoredFromCrash { original_value: Option<u32> },
    /// Found a stale marker while takeover is enabled; preserved its recorded `original_value` for
    /// the new session rather than overwriting it with the suppressed `0`.
    PreservedForTakeover { original_value: Option<u32> },
}

/// Default backup marker path: `%APPDATA%\rune-mac-shell\wpn_suppress.json`.
pub fn default_backup_path() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    Some(
        PathBuf::from(appdata)
            .join("rune-mac-shell")
            .join("wpn_suppress.json"),
    )
}

/// Returns whether the user's pre-takeover registry value was already `Some(0)`.
#[inline]
pub fn is_user_originally_disabled() -> bool {
    USER_ORIGINALLY_DISABLED.load(Ordering::Acquire)
}

fn encode_backup_json(backup: &SuppressBackup) -> String {
    let orig = match backup.original_value {
        Some(v) => v.to_string(),
        None => "null".to_string(),
    };
    format!(
        "{{\n  \"schema_version\": {BACKUP_SCHEMA_VERSION},\n  \"original_value\": {orig},\n  \"pid\": {}\n}}\n",
        backup.pid
    )
}

fn decode_backup_json(raw: &str) -> Option<SuppressBackup> {
    let s = raw.trim().trim_start_matches('\u{feff}');
    if !s.starts_with('{') || !s.ends_with('}') {
        return None;
    }

    let orig_pos = s.find("\"original_value\"")?;
    let colon = s[orig_pos..].find(':')?;
    let rest = s[orig_pos + colon + 1..].trim_start();
    let original_value = if rest.starts_with("null") {
        None
    } else {
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() {
            return None;
        }
        Some(digits.parse::<u32>().ok()?)
    };

    let pid = s
        .find("\"pid\"")
        .and_then(|pos| s[pos..].find(':').map(|c| &s[pos + c + 1..]))
        .map(|rest| {
            rest.trim_start()
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>()
        })
        .and_then(|d| d.parse::<u32>().ok())
        .unwrap_or(0);

    Some(SuppressBackup {
        original_value,
        pid,
    })
}

fn atomic_write_file(path: &Path, content: &str) -> Result<(), String> {
    if path.is_dir() {
        return Err(format!(
            "backup marker path is a directory: {}",
            path.display()
        ));
    }
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("create backup dir {}: {e}", parent.display()))?;
    }

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("wpn_suppress.json");
    let tmp_name = format!("{file_name}.tmp.{}", std::process::id());
    let tmp_path = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(tmp_name),
        _ => PathBuf::from(tmp_name),
    };

    let write_res = (|| -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp_path)?;
        f.write_all(content.as_bytes())?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(format!("write temp backup {}: {e}", tmp_path.display()));
    }

    let wide_src = HSTRING::from(tmp_path.as_os_str());
    let wide_dst = HSTRING::from(path.as_os_str());
    if let Err(e) = unsafe {
        MoveFileExW(
            &wide_src,
            &wide_dst,
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    } {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(format!(
            "atomic replace backup {} -> {}: {e}",
            tmp_path.display(),
            path.display()
        ));
    }

    Ok(())
}

/// Reads `NOC_GLOBAL_SETTING_TOASTS_ENABLED` under `(root, subkey)` via `windows-registry`.
/// Returns `Ok(None)` when either the subkey or the value does not exist.
pub fn read_toasts_enabled_under(root: &Key, subkey: &str) -> Option<u32> {
    root.open(subkey)
        .ok()?
        .get_u32(TOASTS_ENABLED_VALUE_NAME)
        .ok()
}

fn write_toasts_enabled_under(root: &Key, subkey: &str, value: u32) -> Result<(), String> {
    let key = root
        .create(subkey)
        .map_err(|e| format!("open/create registry key {subkey}: {e}"))?;
    key.set_u32(TOASTS_ENABLED_VALUE_NAME, value)
        .map_err(|e| format!("set {TOASTS_ENABLED_VALUE_NAME}={value} under {subkey}: {e}"))
}

fn remove_toasts_enabled_under(root: &Key, subkey: &str) -> Result<(), String> {
    let key = match root.options().read().write().open(subkey) {
        Ok(k) => k,
        Err(_) => return Ok(()),
    };
    // Ignore ERROR_FILE_NOT_FOUND so repeated restoration stays strictly idempotent.
    let _ = key.remove_value(TOASTS_ENABLED_VALUE_NAME);
    Ok(())
}

fn broadcast_settings_changed() {
    shell_win32::explorer_guard::broadcast_setting_change_async(0);
}

/// Core backup-then-suppress implementation parameterized by `(root, subkey, marker_path, notify)`
/// so unit tests exercise real `windows-registry` I/O on an isolated HKCU test subtree without ever
/// touching the user's real notification settings.
pub(crate) fn enable_suppression_with(
    root: &Key,
    subkey: &str,
    marker_path: &Path,
    notify: impl FnOnce(),
) -> Result<SuppressStatus, String> {
    let _guard = suppress_lock().lock().unwrap_or_else(|e| e.into_inner());

    // Preserve any valid backup marker left behind by a crashed previous session so we never
    // overwrite the true pre-crash value with our own suppressed `0`.
    let existing_backup = std::fs::read_to_string(marker_path)
        .ok()
        .and_then(|raw| decode_backup_json(&raw));

    let (backup, created_fresh_backup) = if let Some(prev) = existing_backup {
        (
            SuppressBackup {
                original_value: prev.original_value,
                pid: std::process::id(),
            },
            false,
        )
    } else {
        let orig = read_toasts_enabled_under(root, subkey);
        (
            SuppressBackup {
                original_value: orig,
                pid: std::process::id(),
            },
            true,
        )
    };

    // Step 1 (mandatory): Atomically persist backup marker BEFORE mutating registry.
    let encoded = encode_backup_json(&backup);
    atomic_write_file(marker_path, &encoded)?;

    // Step 2: Set `NOC_GLOBAL_SETTING_TOASTS_ENABLED = 0`.
    if let Err(err) = write_toasts_enabled_under(root, subkey, 0) {
        if created_fresh_backup {
            let _ = std::fs::remove_file(marker_path);
        }
        return Err(err);
    }

    // Step 3: Notify OS listeners asynchronously.
    notify();

    let user_originally_disabled = backup.original_value == Some(0);
    Ok(SuppressStatus {
        original_value: backup.original_value,
        user_originally_disabled,
    })
}

/// Core idempotent restoration implementation parameterized by `(root, subkey, marker_path, notify)`.
///
/// Returns `Ok(true)` if a backup marker was found and restored, or `Ok(false)` if no marker
/// existed (idempotent no-op).
pub(crate) fn restore_from_backup_with(
    root: &Key,
    subkey: &str,
    marker_path: &Path,
    notify: impl FnOnce(),
) -> Result<bool, String> {
    let _guard = suppress_lock().lock().unwrap_or_else(|e| e.into_inner());

    let raw = match std::fs::read_to_string(marker_path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(format!("read backup marker {}: {e}", marker_path.display())),
    };

    let backup = decode_backup_json(&raw).ok_or_else(|| {
        format!(
            "corrupt wpn suppress backup marker at {}",
            marker_path.display()
        )
    })?;

    match backup.original_value {
        Some(orig) => write_toasts_enabled_under(root, subkey, orig)?,
        None => remove_toasts_enabled_under(root, subkey)?,
    }

    if let Err(e) = std::fs::remove_file(marker_path)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        return Err(format!(
            "remove backup marker {}: {e}",
            marker_path.display()
        ));
    }

    notify();
    Ok(true)
}

/// Core startup self-check parameterized for isolated testing.
pub(crate) fn check_and_restore_stale_marker_with(
    root: &Key,
    subkey: &str,
    marker_path: &Path,
    takeover_enabled: bool,
    notify: impl FnOnce(),
) -> Result<StaleMarkerAction, String> {
    let existing = match std::fs::read_to_string(marker_path) {
        Ok(raw) => decode_backup_json(&raw),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(StaleMarkerAction::Clean),
        Err(e) => return Err(format!("read stale marker {}: {e}", marker_path.display())),
    };

    let Some(backup) = existing else {
        // Unparseable stale marker: remove it to avoid blocking future runs.
        let _ = std::fs::remove_file(marker_path);
        return Ok(StaleMarkerAction::Clean);
    };

    if takeover_enabled {
        return Ok(StaleMarkerAction::PreservedForTakeover {
            original_value: backup.original_value,
        });
    }

    let _ = restore_from_backup_with(root, subkey, marker_path, notify)?;
    Ok(StaleMarkerAction::RestoredFromCrash {
        original_value: backup.original_value,
    })
}

/// Backs up the current `NOC_GLOBAL_SETTING_TOASTS_ENABLED` value to
/// `%APPDATA%\rune-mac-shell\wpn_suppress.json`, writes `0` to suppress native Windows toast
/// banners, and broadcasts `WM_SETTINGCHANGE` asynchronously.
pub fn enable_suppression() -> Result<SuppressStatus, String> {
    let marker_path = default_backup_path()
        .ok_or_else(|| "APPDATA environment variable is unavailable".to_string())?;
    let status = enable_suppression_with(
        CURRENT_USER,
        NOTIFICATIONS_SETTINGS_SUBKEY,
        &marker_path,
        broadcast_settings_changed,
    )?;
    USER_ORIGINALLY_DISABLED.store(status.user_originally_disabled, Ordering::Release);
    Ok(status)
}

/// Idempotently restores `NOC_GLOBAL_SETTING_TOASTS_ENABLED` from
/// `%APPDATA%\rune-mac-shell\wpn_suppress.json` and deletes the backup marker.
///
/// Safe to invoke multiple times from `Drop`, panic hooks, console control handlers, and the
/// global escape hotkey (`Ctrl+Alt+Shift+Q`).
pub fn restore_from_backup() -> Result<bool, String> {
    let Some(marker_path) = default_backup_path() else {
        return Ok(false);
    };
    let restored = restore_from_backup_with(
        CURRENT_USER,
        NOTIFICATIONS_SETTINGS_SUBKEY,
        &marker_path,
        broadcast_settings_changed,
    )?;
    if restored {
        USER_ORIGINALLY_DISABLED.store(false, Ordering::Release);
    }
    Ok(restored)
}

/// Startup self-check for a leftover `%APPDATA%\rune-mac-shell\wpn_suppress.json` marker after an
/// ungraceful kill (e.g., Task Manager termination).
///
/// - When `takeover_enabled == false`, restores the user's backed-up registry value and removes
///   the stale marker immediately.
/// - When `takeover_enabled == true`, preserves the backed-up `original_value` for the new session.
pub fn check_and_restore_stale_marker(
    takeover_enabled: bool,
) -> Result<StaleMarkerAction, String> {
    let Some(marker_path) = default_backup_path() else {
        return Ok(StaleMarkerAction::Clean);
    };
    check_and_restore_stale_marker_with(
        CURRENT_USER,
        NOTIFICATIONS_SETTINGS_SUBKEY,
        &marker_path,
        takeover_enabled,
        broadcast_settings_changed,
    )
}

/// Plain function-pointer emergency restoration hook registered with
/// `shell_win32::explorer_guard::register_extra_emergency_restore_hook`.
pub fn emergency_restore_wpn_suppression() {
    if let Err(err) = restore_from_backup() {
        shell_win32::log_error(format!(
            "wpn::suppress emergency restore failed: {err}"
        ));
    }
}

/// RAII guard holding native Windows toast banner suppression active for its lifetime.
///
/// Automatically registers [`emergency_restore_wpn_suppression`] with `ExplorerGuard` so panics,
/// console termination signals, and `Ctrl+Alt+Shift+Q` also guarantee restoration, and restores
/// cleanly on [`SuppressGuard::release`] or [`Drop`].
pub struct SuppressGuard {
    status: SuppressStatus,
    active: bool,
    custom_target: Option<(String, PathBuf)>,
}

impl SuppressGuard {
    /// Registers the emergency restore hook and engages native Windows toast suppression.
    pub fn engage() -> Result<Self, String> {
        let _ = shell_win32::explorer_guard::register_extra_emergency_restore_hook(
            emergency_restore_wpn_suppression,
        );
        let status = enable_suppression()?;
        Ok(Self {
            status,
            active: true,
            custom_target: None,
        })
    }

    #[cfg(test)]
    fn engage_isolated(subkey: String, marker_path: PathBuf) -> Result<Self, String> {
        let status = enable_suppression_with(CURRENT_USER, &subkey, &marker_path, || {})?;
        Ok(Self {
            status,
            active: true,
            custom_target: Some((subkey, marker_path)),
        })
    }

    /// Original `NOC_GLOBAL_SETTING_TOASTS_ENABLED` value recorded before suppression.
    #[inline]
    pub fn original_value(&self) -> Option<u32> {
        self.status.original_value
    }

    /// `true` when the user originally had native toast banners disabled (`Some(0)`).
    #[inline]
    pub fn user_originally_disabled(&self) -> bool {
        self.status.user_originally_disabled
    }

    /// Explicitly restores native toast banners and consumes this guard.
    pub fn release(mut self) -> Result<bool, String> {
        self.restore_inner()
    }

    fn restore_inner(&mut self) -> Result<bool, String> {
        if !self.active {
            return Ok(false);
        }
        self.active = false;
        match &self.custom_target {
            Some((subkey, marker_path)) => {
                restore_from_backup_with(CURRENT_USER, subkey, marker_path, || {})
            }
            None => restore_from_backup(),
        }
    }
}

impl Drop for SuppressGuard {
    fn drop(&mut self) {
        let _ = self.restore_inner();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use super::*;

    struct TempHkcuTreeGuard {
        subkey: String,
        marker_dir: PathBuf,
    }

    impl TempHkcuTreeGuard {
        fn new(tag: &str) -> Self {
            static SEQ: AtomicUsize = AtomicUsize::new(1);
            let n = SEQ.fetch_add(1, Ordering::Relaxed);
            let pid = std::process::id();
            let subkey = format!(r"Software\RuneMacShellTest\wpn_suppress_{pid}_{n}_{tag}");
            let _ = CURRENT_USER.remove_tree(&subkey);
            let _ = CURRENT_USER
                .create(&subkey)
                .expect("create isolated HKCU test key");
            let marker_dir =
                std::env::temp_dir().join(format!("rune-wpn-suppress-test-{pid}-{n}-{tag}"));
            let _ = std::fs::remove_dir_all(&marker_dir);
            std::fs::create_dir_all(&marker_dir).expect("create temp marker dir");
            Self { subkey, marker_dir }
        }

        fn marker_path(&self) -> PathBuf {
            self.marker_dir.join("wpn_suppress.json")
        }
    }

    impl Drop for TempHkcuTreeGuard {
        fn drop(&mut self) {
            let _ = CURRENT_USER.remove_tree(&self.subkey);
            let _ = std::fs::remove_dir_all(&self.marker_dir);
        }
    }

    #[test]
    fn suppress_and_restore_when_original_value_is_absent() {
        let env = TempHkcuTreeGuard::new("none");
        let marker = env.marker_path();
        assert_eq!(read_toasts_enabled_under(CURRENT_USER, &env.subkey), None);

        let notify_count = AtomicUsize::new(0);
        let status = enable_suppression_with(CURRENT_USER, &env.subkey, &marker, || {
            notify_count.fetch_add(1, Ordering::Relaxed);
        })
        .expect("enable suppression when original is None");

        assert_eq!(status.original_value, None);
        assert!(!status.user_originally_disabled);
        assert_eq!(
            read_toasts_enabled_under(CURRENT_USER, &env.subkey),
            Some(0)
        );
        assert!(marker.is_file(), "backup marker must exist after enable");
        assert_eq!(notify_count.load(Ordering::Relaxed), 1);

        let restored = restore_from_backup_with(CURRENT_USER, &env.subkey, &marker, || {
            notify_count.fetch_add(1, Ordering::Relaxed);
        })
        .expect("restore when original was None");
        assert!(restored);
        assert_eq!(
            read_toasts_enabled_under(CURRENT_USER, &env.subkey),
            None,
            "originally absent value must be deleted on restore"
        );
        assert!(!marker.exists(), "backup marker must be deleted on restore");
        assert_eq!(notify_count.load(Ordering::Relaxed), 2);

        // Second restore is strictly idempotent.
        let second = restore_from_backup_with(CURRENT_USER, &env.subkey, &marker, || {
            notify_count.fetch_add(1, Ordering::Relaxed);
        })
        .expect("idempotent second restore");
        assert!(!second);
        assert_eq!(notify_count.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn suppress_and_restore_when_original_value_is_zero() {
        let env = TempHkcuTreeGuard::new("zero");
        let marker = env.marker_path();
        write_toasts_enabled_under(CURRENT_USER, &env.subkey, 0).unwrap();

        let status = enable_suppression_with(CURRENT_USER, &env.subkey, &marker, || {})
            .expect("enable suppression when original is Some(0)");
        assert_eq!(status.original_value, Some(0));
        assert!(
            status.user_originally_disabled,
            "original 0 must set user_originally_disabled=true"
        );
        assert_eq!(
            read_toasts_enabled_under(CURRENT_USER, &env.subkey),
            Some(0)
        );

        let restored =
            restore_from_backup_with(CURRENT_USER, &env.subkey, &marker, || {}).unwrap();
        assert!(restored);
        assert_eq!(
            read_toasts_enabled_under(CURRENT_USER, &env.subkey),
            Some(0),
            "originally 0 value must be restored back to 0"
        );
        assert!(!marker.exists());
    }

    #[test]
    fn suppress_and_restore_when_original_value_is_one() {
        let env = TempHkcuTreeGuard::new("one");
        let marker = env.marker_path();
        write_toasts_enabled_under(CURRENT_USER, &env.subkey, 1).unwrap();

        let status = enable_suppression_with(CURRENT_USER, &env.subkey, &marker, || {})
            .expect("enable suppression when original is Some(1)");
        assert_eq!(status.original_value, Some(1));
        assert!(!status.user_originally_disabled);
        assert_eq!(
            read_toasts_enabled_under(CURRENT_USER, &env.subkey),
            Some(0)
        );

        let restored =
            restore_from_backup_with(CURRENT_USER, &env.subkey, &marker, || {}).unwrap();
        assert!(restored);
        assert_eq!(
            read_toasts_enabled_under(CURRENT_USER, &env.subkey),
            Some(1),
            "originally 1 value must be restored back to 1"
        );
        assert!(!marker.exists());
    }

    #[test]
    fn stale_marker_startup_check_restores_when_disabled_and_preserves_when_enabled() {
        let env = TempHkcuTreeGuard::new("stale");
        let marker = env.marker_path();
        write_toasts_enabled_under(CURRENT_USER, &env.subkey, 1).unwrap();

        // Simulate a crashed previous run: backup recorded original=1 and registry left at 0.
        let _ = enable_suppression_with(CURRENT_USER, &env.subkey, &marker, || {}).unwrap();
        assert_eq!(
            read_toasts_enabled_under(CURRENT_USER, &env.subkey),
            Some(0)
        );

        // Case A: Restart with takeover enabled -> preserve original=1, do NOT think user disabled.
        let action_keep = check_and_restore_stale_marker_with(
            CURRENT_USER,
            &env.subkey,
            &marker,
            true,
            || {},
        )
        .unwrap();
        assert_eq!(
            action_keep,
            StaleMarkerAction::PreservedForTakeover {
                original_value: Some(1),
            }
        );
        let reengaged = enable_suppression_with(CURRENT_USER, &env.subkey, &marker, || {}).unwrap();
        assert_eq!(reengaged.original_value, Some(1));
        assert!(!reengaged.user_originally_disabled);

        // Case B: Restart with takeover disabled -> restore original=1 and remove marker.
        let action_restore = check_and_restore_stale_marker_with(
            CURRENT_USER,
            &env.subkey,
            &marker,
            false,
            || {},
        )
        .unwrap();
        assert_eq!(
            action_restore,
            StaleMarkerAction::RestoredFromCrash {
                original_value: Some(1),
            }
        );
        assert_eq!(
            read_toasts_enabled_under(CURRENT_USER, &env.subkey),
            Some(1)
        );
        assert!(!marker.exists());

        // Case C: Clean startup when no marker exists.
        let action_clean = check_and_restore_stale_marker_with(
            CURRENT_USER,
            &env.subkey,
            &marker,
            false,
            || {},
        )
        .unwrap();
        assert_eq!(action_clean, StaleMarkerAction::Clean);
    }

    #[test]
    fn backup_failure_never_mutates_registry() {
        let env = TempHkcuTreeGuard::new("backup_fail");
        write_toasts_enabled_under(CURRENT_USER, &env.subkey, 1).unwrap();

        // Point marker_path at an existing directory so atomic backup write MUST fail.
        let bad_marker = env.marker_dir.clone();
        let err = enable_suppression_with(CURRENT_USER, &env.subkey, &bad_marker, || {});
        assert!(err.is_err(), "writing backup onto a directory must fail");
        assert_eq!(
            read_toasts_enabled_under(CURRENT_USER, &env.subkey),
            Some(1),
            "registry must remain untouched when backup fails"
        );
    }

    #[test]
    fn suppress_guard_restores_automatically_on_drop() {
        let env = TempHkcuTreeGuard::new("guard_drop");
        let marker = env.marker_path();
        write_toasts_enabled_under(CURRENT_USER, &env.subkey, 1).unwrap();

        {
            let guard = SuppressGuard::engage_isolated(env.subkey.clone(), marker.clone())
                .expect("engage isolated SuppressGuard");
            assert_eq!(guard.original_value(), Some(1));
            assert!(!guard.user_originally_disabled());
            assert_eq!(
                read_toasts_enabled_under(CURRENT_USER, &env.subkey),
                Some(0)
            );
            assert!(marker.is_file());
        }

        assert_eq!(
            read_toasts_enabled_under(CURRENT_USER, &env.subkey),
            Some(1),
            "SuppressGuard::drop must restore original registry value"
        );
        assert!(!marker.exists());
    }
}

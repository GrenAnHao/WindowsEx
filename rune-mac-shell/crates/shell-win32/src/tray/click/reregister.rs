//! On-demand `TaskbarCreated` re-registration broadcast and persisted AppData helpers
//! remembering executables that ignore re-registration broadcasts.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{OnceLock, RwLock};
use std::thread;
use std::time::Duration;

#[cfg(test)]
use std::sync::Mutex;

use super::super::proxy::{ACTIVE_PROXY_TRAY_HWND, broadcast_taskbar_created};
use super::super::types::TrayIconEntry;
use super::super::uia::normalized_exe_label_key;
#[cfg(test)]
use super::super::uia::{TRAY_LABELS_LOADED, learned_overflow_tray_labels, learned_tray_labels_by_exe};
use super::callbacks::lookup_verified_tray_callback;

/// Minimum spacing between two on-demand `TaskbarCreated` re-registration broadcasts.
pub const TRAY_ONDEMAND_REREGISTER_MIN_INTERVAL_MS: u64 = 3_000;
/// How long a click waits for the application to re-register through the proxy after the broadcast.
pub const TRAY_ONDEMAND_REREGISTER_WAIT_MS: u64 = 800;

static LAST_ONDEMAND_REREGISTER_MS: AtomicU64 = AtomicU64::new(0);

/// On-demand version of WinRust's `announce()`: an application may have registered its icon with
/// Explorer's REAL `Shell_TrayWnd` (started while Explorer's tray was momentarily above our proxy,
/// or it never re-registered after the shell launched), so we never saw its `NIM_ADD` and know
/// neither its `uCallbackMessage` nor its `uVersion`. Re-broadcasting `TaskbarCreated` (which
/// pins the proxy to the top first, exactly like startup) makes every cooperating application
/// re-register through us, so the next lookup learns the exact protocol. Rate-limited, and only
/// while our proxy is live. Returns `true` when a broadcast was actually sent.
pub fn request_tray_apps_reregister_via_proxy(now_ms: u64) -> bool {
    if ACTIVE_PROXY_TRAY_HWND.load(Ordering::Acquire) == 0 {
        return false;
    }
    let last = LAST_ONDEMAND_REREGISTER_MS.load(Ordering::Acquire);
    if last != 0 && now_ms.saturating_sub(last) < TRAY_ONDEMAND_REREGISTER_MIN_INTERVAL_MS {
        return false;
    }
    if LAST_ONDEMAND_REREGISTER_MS
        .compare_exchange(last, now_ms, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return false;
    }
    crate::logger::log_info(
        "tray click: callback unknown, re-broadcasting TaskbarCreated so apps re-register via the proxy",
    );
    broadcast_taskbar_created();
    true
}

/// Executables that ignored an on-demand `TaskbarCreated` broadcast (the application does not
/// re-register its icon when the taskbar restarts, e.g. Delphi / VCL tray agents such as
/// `xgTrayIcon.exe`). Persisted PER EXECUTABLE so the broadcast — and the tray reshuffle that
/// every re-registration causes — happens at most once in the history of an application; ever
/// after, such icons go straight to the Explorer-delivered path (~50 ms). A later proxy
/// registration that carries a callback removes the executable again (self-healing).
fn tray_reregister_useless_exes() -> &'static RwLock<HashSet<String>> {
    static TABLE: OnceLock<RwLock<HashSet<String>>> = OnceLock::new();
    TABLE.get_or_init(|| RwLock::new(HashSet::new()))
}

static TRAY_REREGISTER_USELESS_LOADED: AtomicBool = AtomicBool::new(false);

fn tray_reregister_useless_file() -> Option<PathBuf> {
    tray_app_data_dir().map(|dir| dir.join("tray_reregister_useless.txt"))
}

fn load_persisted_tray_reregister_useless_once() {
    if TRAY_REREGISTER_USELESS_LOADED.swap(true, Ordering::AcqRel) {
        return;
    }
    let Some(path) = tray_reregister_useless_file() else {
        return;
    };
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    if let Ok(mut set) = tray_reregister_useless_exes().write() {
        for line in text.lines().map(str::trim) {
            if !line.is_empty() {
                set.insert(line.to_string());
            }
        }
    }
}

/// `true` when `exe` is known to ignore the on-demand `TaskbarCreated` broadcast.
pub(in crate::tray) fn tray_reregister_known_useless(exe: &str) -> bool {
    load_persisted_tray_reregister_useless_once();
    let key = normalized_exe_label_key(exe);
    !key.is_empty()
        && tray_reregister_useless_exes()
            .read()
            .ok()
            .is_some_and(|set| set.contains(&key))
}

/// Remembers that `exe` ignored the last on-demand broadcast, and persists it.
pub(in crate::tray) fn mark_tray_reregister_useless(exe: &str) {
    load_persisted_tray_reregister_useless_once();
    let key = normalized_exe_label_key(exe);
    if key.is_empty() {
        return;
    }
    let snapshot: Vec<String> = {
        let Ok(mut set) = tray_reregister_useless_exes().write() else {
            return;
        };
        if !set.insert(key.clone()) {
            return; // already remembered
        }
        if set.len() > 256 {
            set.clear();
            set.insert(key);
        }
        set.iter().cloned().collect()
    };
    crate::logger::log_info(format!(
        "tray re-registration useless for exe='{exe}' (ignores TaskbarCreated): persisted"
    ));
    write_tray_app_data_file_atomic(
        "tray_reregister_useless.txt",
        format_one_key_per_line(&snapshot),
    );
}

/// `exe` registered through our proxy with a real callback: it does cooperate — forget the memory.
pub(in crate::tray) fn forget_tray_reregister_useless(exe: &str) {
    load_persisted_tray_reregister_useless_once();
    let key = normalized_exe_label_key(exe);
    if key.is_empty() {
        return;
    }
    let snapshot: Vec<String> = {
        let Ok(mut set) = tray_reregister_useless_exes().write() else {
            return;
        };
        if !set.remove(&key) {
            return;
        }
        set.iter().cloned().collect()
    };
    crate::logger::log_info(format!(
        "tray re-registration useful again for exe='{exe}': persisted memory dropped"
    ));
    write_tray_app_data_file_atomic(
        "tray_reregister_useless.txt",
        format_one_key_per_line(&snapshot),
    );
}

fn format_one_key_per_line(keys: &[String]) -> String {
    let mut out = String::new();
    for key in keys {
        out.push_str(key);
        out.push('\n');
    }
    out
}

/// `%APPDATA%\rune-mac-shell` — the shell's per-user data directory (overridable in tests).
pub(in crate::tray) fn tray_app_data_dir() -> Option<PathBuf> {
    #[cfg(test)]
    if let Some(dir) = TEST_APP_DATA_DIR.lock().ok().and_then(|guard| guard.clone()) {
        return Some(dir);
    }
    std::env::var_os("APPDATA").map(|appdata| PathBuf::from(appdata).join("rune-mac-shell"))
}

/// Replaces `%APPDATA%\rune-mac-shell\<name>` atomically (temp file + rename) off the caller's
/// thread, so a crash mid-write can never leave a half-written file behind.
pub(in crate::tray) fn write_tray_app_data_file_atomic(name: &str, contents: String) {
    static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let Some(path) = tray_app_data_dir().map(|dir| dir.join(name)) else {
        return;
    };
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("tray_data");
    let tmp_name = format!("{file_name}.tmp.{}.{seq}", std::process::id());
    let _ = thread::Builder::new()
        .name("shell-win32-tray-appdata".into())
        .spawn(move || {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let tmp = path
                .parent()
                .map(|p| p.join(&tmp_name))
                .unwrap_or_else(|| PathBuf::from(&tmp_name));
            if std::fs::write(&tmp, contents).is_ok() && std::fs::rename(&tmp, &path).is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
        });
}

#[cfg(test)]
pub(in crate::tray) static TEST_APP_DATA_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Test-only: forget every persisted tray cache so the next access re-reads the files.
#[cfg(test)]
pub(in crate::tray) fn reset_persisted_tray_caches_for_test() {
    TRAY_REREGISTER_USELESS_LOADED.store(false, Ordering::Release);
    TRAY_LABELS_LOADED.store(false, Ordering::Release);
    let _ = tray_reregister_useless_exes().write().map(|mut set| set.clear());
    let _ = learned_tray_labels_by_exe().write().map(|mut map| map.clear());
    let _ = learned_overflow_tray_labels().write().map(|mut map| map.clear());
}

/// Waits (bounded) for the proxy to learn `(callback, version)` for `item` after an on-demand
/// re-registration broadcast. Returns the authoritative triple once recorded.
pub(super) fn wait_for_tray_callback_via_proxy(
    item: &TrayIconEntry,
    now_ms: u64,
    deadline_ms: u64,
) -> Option<(u32, u32, bool)> {
    let mut waited = 0u64;
    loop {
        if let Some(triple) = lookup_verified_tray_callback(item) {
            return Some(triple);
        }
        if waited >= deadline_ms {
            return None;
        }
        thread::sleep(Duration::from_millis(20));
        waited += 20;
        let _ = now_ms;
    }
}

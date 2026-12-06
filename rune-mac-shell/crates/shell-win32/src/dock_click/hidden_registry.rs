use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{IsWindow, IsWindowVisible, SW_SHOW, ShowWindow};

use crate::explorer_guard::{ExplorerGuard, register_hidden_hwnd, unregister_hidden_hwnd};

type HiddenAppWindowsMap = HashMap<String, Vec<(isize, Instant)>>;

static HIDDEN_APPS_REGISTRY: OnceLock<Mutex<HiddenAppWindowsMap>> = OnceLock::new();

fn hidden_apps_map() -> &'static Mutex<HiddenAppWindowsMap> {
    HIDDEN_APPS_REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(super) fn normalize_app_key(app_id: &str) -> String {
    app_id.trim().to_ascii_lowercase()
}

/// Records `hwnds` as hidden for `app_id` and registers them with `explorer_guard` so
/// panic, Ctrl+C, escape hotkey, or normal exit always restores them.
pub fn record_app_hidden_hwnds(app_id: &str, hwnds: &[isize]) {
    let key = normalize_app_key(app_id);
    if key.is_empty() || hwnds.is_empty() {
        return;
    }
    ExplorerGuard::install_panic_and_ctrlc_hooks();
    let now = Instant::now();
    let mut map = hidden_apps_map().lock().unwrap_or_else(|e| e.into_inner());
    let entry = map.entry(key).or_default();
    for &raw in hwnds {
        if raw != 0 {
            register_hidden_hwnd(raw);
            if let Some(existing) = entry.iter_mut().find(|(h, _)| *h == raw) {
                existing.1 = now;
            } else {
                entry.push((raw, now));
            }
        }
    }
}

/// Removes `hwnds` from the per-app hidden tracker and `explorer_guard` restoration list.
pub fn clear_app_hidden_hwnds(hwnds: &[isize]) {
    if hwnds.is_empty() {
        return;
    }
    let mut map = hidden_apps_map().lock().unwrap_or_else(|e| e.into_inner());
    for &raw in hwnds {
        unregister_hidden_hwnd(raw);
    }
    map.retain(|_, list| {
        list.retain(|(h, _)| !hwnds.contains(h));
        !list.is_empty()
    });
}

/// Evicts any `!IsWindow` HWNDs (and HWNDs re-shown externally once `ShowWindowAsync(SW_HIDE)`
/// has settled `>= 350ms`) from `HIDDEN_APPS_REGISTRY` and `RestoreRegistry::hidden_hwnds`.
pub fn prune_dead_app_hidden_hwnds() -> usize {
    let mut map = hidden_apps_map().lock().unwrap_or_else(|e| e.into_inner());
    if map.is_empty() {
        return 0;
    }
    let mut evicted = Vec::new();
    map.retain(|_, list| {
        list.retain(|&(raw, recorded_at)| {
            let h = HWND(raw as *mut _);
            let alive = raw != 0 && unsafe { IsWindow(Some(h)) }.as_bool();
            let externally_reshown = alive
                && recorded_at.elapsed() >= Duration::from_millis(350)
                && unsafe { IsWindowVisible(h) }.as_bool();
            let keep = alive && !externally_reshown;
            if !keep {
                evicted.push(raw);
            }
            keep
        });
        !list.is_empty()
    });
    for raw in &evicted {
        unregister_hidden_hwnd(*raw);
    }
    evicted.len()
}

/// Returns all currently tracked app-hidden HWNDs for `app_id`.
pub fn hidden_app_hwnds(app_id: &str) -> Vec<isize> {
    let key = normalize_app_key(app_id);
    if key.is_empty() {
        return Vec::new();
    }
    let map = hidden_apps_map().lock().unwrap_or_else(|e| e.into_inner());
    map.get(&key)
        .map(|list| list.iter().map(|&(h, _)| h).collect())
        .unwrap_or_default()
}

/// Returns `true` if `hwnd` is currently hidden via `Alt+Click` or `Hide Others`.
pub fn is_hwnd_app_hidden(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    let map = hidden_apps_map().lock().unwrap_or_else(|e| e.into_inner());
    map.values()
        .any(|list| list.iter().any(|&(h, _)| h == hwnd))
}

/// Returns all HWNDs currently hidden across all apps.
pub fn all_hidden_app_hwnds() -> Vec<isize> {
    let map = hidden_apps_map().lock().unwrap_or_else(|e| e.into_inner());
    let mut out = Vec::new();
    for list in map.values() {
        for &(raw, _) in list {
            if !out.contains(&raw) {
                out.push(raw);
            }
        }
    }
    out
}

/// Restores (`SW_SHOW`) all windows currently hidden by `Alt+Click` / `Hide Others` and clears
/// the tracker. Invoked by [`crate::explorer_guard::emergency_restore_all`] and guard teardown.
pub fn restore_all_app_hidden_windows() -> usize {
    let drained: Vec<isize> = {
        let mut map = hidden_apps_map().lock().unwrap_or_else(|e| e.into_inner());
        let mut all = Vec::new();
        for (_, list) in map.drain() {
            for (raw, _) in list {
                if raw != 0 && !all.contains(&raw) {
                    all.push(raw);
                }
            }
        }
        all
    };

    let mut restored = 0usize;
    for raw in drained {
        unregister_hidden_hwnd(raw);
        let hwnd = HWND(raw as *mut c_void);
        if unsafe { IsWindow(Some(hwnd)) }.as_bool() {
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOW);
            }
            restored += 1;
        }
    }
    restored
}

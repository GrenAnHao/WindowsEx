use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{OnceLock, RwLock};

use super::super::click::{tray_app_data_dir, write_tray_app_data_file_atomic};

/// Explorer's CURRENT tooltip per `(hwnd, uid)`, learned from the flyout element that matched an
/// icon by Explorer's rect or by order. Registry rows only know `InitialTooltip` / the executable
/// name, so later clicks can match by this label directly.
pub(in crate::tray) fn learned_overflow_tray_labels()
-> &'static RwLock<HashMap<(isize, u32), String>> {
    static TABLE: OnceLock<RwLock<HashMap<(isize, u32), String>>> = OnceLock::new();
    TABLE.get_or_init(|| RwLock::new(HashMap::new()))
}

pub(in crate::tray) static LAST_MODIFY_LABEL_LEARN_MS: AtomicU64 = AtomicU64::new(0);

/// Persisted `executable -> Explorer tooltip` pairs so a registry-only icon (whose tooltip we
/// never saw) is matched by its learned label from the very first click after a shell restart.
/// File: `%APPDATA%\rune-mac-shell\tray_labels.txt`, one `<exe>\t<label>` per line.
pub(in crate::tray) fn learned_tray_labels_by_exe() -> &'static RwLock<HashMap<String, String>> {
    static TABLE: OnceLock<RwLock<HashMap<String, String>>> = OnceLock::new();
    TABLE.get_or_init(|| RwLock::new(HashMap::new()))
}

fn tray_labels_file_path() -> Option<PathBuf> {
    tray_app_data_dir().map(|dir| dir.join("tray_labels.txt"))
}

#[inline]
pub(in crate::tray) fn normalized_exe_label_key(exe: &str) -> String {
    exe.trim().to_ascii_lowercase()
}

pub(in crate::tray) fn unescape_tray_label(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    let mut chars = label.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('\\') => out.push('\\'),
            Some('r') => out.push('\r'),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

pub(in crate::tray) fn escape_tray_label(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    for ch in label.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\r' => out.push_str("\\r"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            _ => out.push(ch),
        }
    }
    out
}

pub(in crate::tray) static TRAY_LABELS_LOADED: AtomicBool = AtomicBool::new(false);

pub(super) fn load_persisted_tray_labels_once() {
    if TRAY_LABELS_LOADED.swap(true, Ordering::AcqRel) {
        return;
    }
    let Some(path) = tray_labels_file_path() else {
        return;
    };
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    if let Ok(mut map) = learned_tray_labels_by_exe().write() {
        for line in text.lines() {
            let Some((exe, label)) = line.split_once('\t') else {
                continue;
            };
            let label = unescape_tray_label(label);
            if !exe.is_empty() && !label.trim().is_empty() {
                map.insert(exe.to_string(), label);
            }
        }
    }
}

/// Remembers `label` as the tooltip Explorer shows for `exe`'s tray icon and (when it changed)
/// rewrites the whole file off the click path.
pub(in crate::tray) fn persist_tray_label(exe: &str, label: &str) {
    let key = normalized_exe_label_key(exe);
    if key.is_empty() || label.trim().is_empty() {
        return;
    }
    load_persisted_tray_labels_once();
    let snapshot: Vec<(String, String)> = {
        let Ok(mut map) = learned_tray_labels_by_exe().write() else {
            return;
        };
        if map.get(&key).is_some_and(|known| known == label) {
            return;
        }
        if map.len() >= 256 {
            map.clear();
        }
        map.insert(key, label.to_string());
        map.iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    };
    let mut text = String::new();
    for (exe, label) in snapshot {
        text.push_str(&exe);
        text.push('\t');
        text.push_str(&escape_tray_label(&label));
        text.push('\n');
    }
    write_tray_app_data_file_atomic("tray_labels.txt", text);
}

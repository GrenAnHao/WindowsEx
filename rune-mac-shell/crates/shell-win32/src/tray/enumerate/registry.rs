use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use windows::core::GUID;
use windows_registry::{CURRENT_USER, Key, Type};

use crate::icons::IconRgba;
use crate::window_tracker::normalize_path_key;

use super::super::core::downscale_icon_rgba;
use super::super::state::format_guid;
use super::super::types::{
    PNG_MAGIC, classify_explorer_allowlisted_guid, decode_png_bytes_wic, normalized_guid_string,
    parse_guid_str, resolve_notify_icon_exe_path,
};

#[derive(Debug)]
pub(in crate::tray) struct RawNotifyIconRegEntry {
    pub(in crate::tray) reg_key: String,
    pub(in crate::tray) reg_order: u64,
    pub(in crate::tray) ui_order: Option<usize>,
    pub(in crate::tray) resolved_exe: PathBuf,
    pub(in crate::tray) uid: Option<u32>,
    pub(in crate::tray) icon_guid: Option<String>,
    pub(in crate::tray) parsed_guid: Option<GUID>,
    pub(in crate::tray) initial_tooltip: String,
    pub(in crate::tray) explicit_is_promoted: Option<bool>,
    pub(in crate::tray) icon_snapshot: Vec<u8>,
}

impl RawNotifyIconRegEntry {
    #[inline]
    pub(super) fn reg_is_promoted(&self) -> bool {
        self.explicit_is_promoted == Some(true)
    }
}

pub(in crate::tray) fn reg_read_sz(key: &Key, value_name: &str) -> Option<String> {
    let s = key.get_string(value_name).ok()?;
    let trimmed = s.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

pub(in crate::tray) fn reg_read_dword(key: &Key, value_name: &str) -> Option<u32> {
    key.get_u32(value_name).ok()
}

pub(in crate::tray) fn reg_read_binary(key: &Key, value_name: &str) -> Vec<u8> {
    let Ok(value) = key.get_value(value_name) else {
        return Vec::new();
    };
    if value.ty() != Type::Bytes || value.is_empty() || value.len() > 512 * 1024 {
        return Vec::new();
    }
    value.to_vec()
}

/// Pure evaluator for Windows global "always show all system tray icons outside overflow" flags:
/// - Windows 11: `HKCU\Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\TrayNotify\SystemTrayChevronVisibility == 0`
/// - Legacy/Win10: `HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\EnableAutoTray == 0`
#[inline]
pub(in crate::tray) fn resolve_windows_show_all_tray_icons(
    chevron_visibility: Option<u32>,
    enable_auto_tray: Option<u32>,
) -> bool {
    chevron_visibility == Some(0) || enable_auto_tray == Some(0)
}

pub(in crate::tray) fn is_windows_show_all_tray_icons_enabled() -> bool {
    let read_hkcu_dword = |subkey: &str, value_name: &str| -> Option<u32> {
        let key = CURRENT_USER.open(subkey).ok()?;
        reg_read_dword(&key, value_name)
    };
    let chevron_visibility = read_hkcu_dword(
        r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\TrayNotify",
        "SystemTrayChevronVisibility",
    );
    let enable_auto_tray = read_hkcu_dword(
        r"Software\Microsoft\Windows\CurrentVersion\Explorer",
        "EnableAutoTray",
    );
    resolve_windows_show_all_tray_icons(chevron_visibility, enable_auto_tray)
}

/// Reads the `IconSnapshot` Explorer last wrote for one tray registration straight from
/// `HKCU\Control Panel\NotifyIconSettings` (matched by GUID, else by `UID`), decoded and
/// downscaled to `target_px`. Used when Explorer's COM notification arrives without a live
/// `hIcon`, so the icon shown is the registration's real last tray glyph rather than the
/// executable's generic icon.
pub(in crate::tray) fn find_notify_icon_snapshot_icon(
    _hwnd: isize,
    uid: u32,
    guid: Option<&str>,
    target_px: u32,
) -> Option<IconRgba> {
    let want_guid = normalized_guid_string(guid);
    let rows = read_all_notify_icon_reg_entries();
    let by_guid = want_guid.as_ref().and_then(|want| {
        rows.iter()
            .find(|r| normalized_guid_string(r.icon_guid.as_deref()).as_ref() == Some(want))
    });
    let row = by_guid.or_else(|| {
        if uid == 0 {
            return None;
        }
        rows.iter().find(|r| r.uid == Some(uid) && r.icon_guid.is_none())
    })?;
    if row.icon_snapshot.len() < PNG_MAGIC.len()
        || &row.icon_snapshot[..PNG_MAGIC.len()] != PNG_MAGIC
    {
        return None;
    }
    let decoded = decode_png_bytes_wic(&row.icon_snapshot).ok()?;
    Some(downscale_icon_rgba(decoded, target_px))
}

/// Parses Windows 11 `HKCU\Control Panel\NotifyIconSettings\UIOrderList` (`REG_BINARY` stream of
/// 8-byte little-endian `u64` subkey IDs) into a `subkey_decimal_id -> 0-based order` lookup map.
pub(in crate::tray) fn parse_notify_icon_ui_order_list(bytes: &[u8]) -> HashMap<String, usize> {
    let mut map = HashMap::with_capacity(bytes.len() / 8);
    for (idx, chunk) in bytes.as_chunks::<8>().0.iter().enumerate() {
        let raw_id = u64::from_le_bytes(*chunk);
        map.entry(raw_id.to_string()).or_insert(idx);
    }
    map
}

/// Pure resolver combining all Windows 11 tray promotion signals for a `NotifyIconSettings` row:
/// 1. Global Windows "show all tray icons" toggle (`SystemTrayChevronVisibility == 0` / `EnableAutoTray == 0`);
/// 2. Explicit per-subkey `IsPromoted` DWORD (`Some(true)` -> Pinned, `Some(false)` -> Collapsible),
///    so explicit `IsPromoted == 0` demotions are never reverted by stale hidden-`Shell_TrayWnd` rects;
/// 3. When `IsPromoted` is absent (`None`), falls back to sibling subkey `IsPromoted == 1` inheritance
///    or live Explorer primary-taskbar proof (`Shell_TrayWnd` UIA or deduplicated `Shell_NotifyIconGetRect`).
#[inline]
pub(in crate::tray) fn resolve_effective_nis_promoted(
    explicit_reg: Option<bool>,
    sibling_promoted: bool,
    uia_primary: bool,
    rect_primary: bool,
    show_all_enabled: bool,
) -> bool {
    if show_all_enabled {
        return true;
    }
    match explicit_reg {
        Some(v) => v,
        None => sibling_promoted || uia_primary || rect_primary,
    }
}

pub(in crate::tray) fn read_all_notify_icon_reg_entries() -> Vec<RawNotifyIconRegEntry> {
    let Ok(root_key) = CURRENT_USER.open(r"Control Panel\NotifyIconSettings") else {
        return Vec::new();
    };
    let ui_order_bytes = reg_read_binary(&root_key, "UIOrderList");
    let ui_order_map = parse_notify_icon_ui_order_list(&ui_order_bytes);
    let Ok(subkeys) = root_key.keys() else {
        return Vec::new();
    };

    let mut entries = Vec::new();
    for (idx, subkey_name) in subkeys.take(512).enumerate() {
        let Ok(sub_key) = root_key.open(&subkey_name) else {
            continue;
        };

        let Some(raw_exe) = reg_read_sz(&sub_key, "ExecutablePath") else {
            continue;
        };
        let resolved_exe = resolve_notify_icon_exe_path(&raw_exe);
        if resolved_exe.as_os_str().is_empty() {
            continue;
        }

        let uid = reg_read_dword(&sub_key, "UID");
        let raw_guid = reg_read_sz(&sub_key, "IconGuid");
        let parsed_guid = raw_guid.as_deref().and_then(parse_guid_str);
        let icon_guid = parsed_guid.as_ref().and_then(format_guid);
        let initial_tooltip = reg_read_sz(&sub_key, "InitialTooltip").unwrap_or_default();
        let explicit_is_promoted = reg_read_dword(&sub_key, "IsPromoted").map(|v| v == 1);
        let icon_snapshot = reg_read_binary(&sub_key, "IconSnapshot");
        let reg_order = subkey_name.parse::<u64>().unwrap_or((idx + 1) as u64);
        let ui_order = ui_order_map.get(&subkey_name).copied();

        entries.push(RawNotifyIconRegEntry {
            reg_key: subkey_name,
            reg_order,
            ui_order,
            resolved_exe,
            uid,
            icon_guid,
            parsed_guid,
            initial_tooltip,
            explicit_is_promoted,
            icon_snapshot,
        });
    }

    entries
}

pub(in crate::tray) fn sanitize_tray_tooltip(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|&c| {
            !matches!(
                c,
                '\u{200E}'
                    | '\u{200F}'
                    | '\u{202A}'..='\u{202E}'
                    | '\u{2066}'..='\u{2069}'
                    | '\u{FEFF}'
            ) && (c == '\n' || c == '\r' || !c.is_control())
        })
        .collect();
    let lines: Vec<&str> = cleaned
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    lines.join(" · ")
}

pub(in crate::tray) fn is_excluded_tray_exe(
    file_name_lower: &str,
    icon_guid: Option<&str>,
    is_promoted: bool,
    rect_verified: bool,
) -> bool {
    if file_name_lower.is_empty() || crate::tray::is_self_shell_exe(file_name_lower) {
        return true;
    }
    match file_name_lower {
        "explorer.exe" => classify_explorer_allowlisted_guid(icon_guid).is_none(),
        "taskmgr.exe" => !is_promoted && !rect_verified,
        "svchost.exe" | "rundll32.exe" | "dllhost.exe" | "conhost.exe" | "regsvr32.exe"
        | "msiexec.exe" => !is_promoted && !rect_verified,
        _ => false,
    }
}

/// Deduplication key for `HKCU\Control Panel\NotifyIconSettings` live candidates:
/// - `guid:<normalized_guid>` whenever `IconGuid` is present (so `explorer.exe` Bluetooth
///   `{6da68f06-...}` and Safely Remove Hardware `{7820ae78-...}` never collide);
/// - `<norm_exe>#<uid>` whenever `UID` is present (so multi-UID apps never overwrite siblings);
/// - `<norm_exe>` (or `<file_name_lower>`) when neither GUID nor UID is present.
pub(in crate::tray) fn nis_candidate_dedup_key(
    icon_guid: Option<&str>,
    norm_exe: &str,
    file_name_lower: &str,
    uid: Option<u32>,
) -> String {
    if let Some(g) = normalized_guid_string(icon_guid) {
        return format!("guid:{g}");
    }
    let base = if norm_exe.is_empty() {
        file_name_lower
    } else {
        norm_exe
    };
    if let Some(u) = uid {
        format!("{base}#{u}")
    } else {
        base.to_string()
    }
}

type NisSubkeyIdentity = (Option<u32>, Option<String>);

pub(in crate::tray) fn build_nis_identity_order_and_promoted_maps(
    raw_entries: &[RawNotifyIconRegEntry],
) -> (HashMap<String, usize>, HashMap<String, bool>) {
    let mut distinct_per_exe: HashMap<String, HashSet<NisSubkeyIdentity>> = HashMap::new();
    for raw in raw_entries {
        let norm_exe = normalize_path_key(&raw.resolved_exe);
        if !norm_exe.is_empty() {
            distinct_per_exe
                .entry(norm_exe)
                .or_default()
                .insert((raw.uid, normalized_guid_string(raw.icon_guid.as_deref())));
        }
    }

    let mut ui_order_by_identity: HashMap<String, usize> = HashMap::new();
    let mut promoted_by_identity: HashMap<String, bool> = HashMap::new();

    for raw in raw_entries {
        let norm_exe = normalize_path_key(&raw.resolved_exe);
        let is_explorer = raw
            .resolved_exe
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("explorer.exe"));
        let single_exe_identity = !is_explorer
            && !norm_exe.is_empty()
            && distinct_per_exe
                .get(&norm_exe)
                .is_some_and(|set| set.len() <= 1);
        let norm_guid = normalized_guid_string(raw.icon_guid.as_deref());

        if let Some(ord) = raw.ui_order {
            if let Some(ref g) = norm_guid {
                ui_order_by_identity
                    .entry(format!("guid:{g}"))
                    .and_modify(|prev| *prev = (*prev).min(ord))
                    .or_insert(ord);
            }
            if !norm_exe.is_empty() {
                if let Some(u) = raw.uid {
                    ui_order_by_identity
                        .entry(format!("exe_uid:{norm_exe}#{u}"))
                        .and_modify(|prev| *prev = (*prev).min(ord))
                        .or_insert(ord);
                }
                if single_exe_identity {
                    ui_order_by_identity
                        .entry(format!("exe:{norm_exe}"))
                        .and_modify(|prev| *prev = (*prev).min(ord))
                        .or_insert(ord);
                }
            }
        }

        if let Some(promo) = raw.explicit_is_promoted {
            if let Some(ref g) = norm_guid {
                promoted_by_identity
                    .entry(format!("guid:{g}"))
                    .and_modify(|prev| *prev |= promo)
                    .or_insert(promo);
            }
            if !norm_exe.is_empty() {
                if let Some(u) = raw.uid {
                    promoted_by_identity
                        .entry(format!("exe_uid:{norm_exe}#{u}"))
                        .and_modify(|prev| *prev |= promo)
                        .or_insert(promo);
                }
                if single_exe_identity {
                    promoted_by_identity
                        .entry(format!("exe:{norm_exe}"))
                        .and_modify(|prev| *prev |= promo)
                        .or_insert(promo);
                }
            }
        }
    }

    (ui_order_by_identity, promoted_by_identity)
}

pub(in crate::tray) fn lookup_cached_identity_value<T: Copy>(
    map: &HashMap<String, T>,
    guid: Option<&str>,
    exe_name: &str,
    uid: u32,
) -> Option<T> {
    if let Some(g) = normalized_guid_string(guid)
        && let Some(&val) = map.get(&format!("guid:{g}"))
    {
        return Some(val);
    }
    if !exe_name.is_empty() {
        let norm_exe = normalize_path_key(&resolve_notify_icon_exe_path(exe_name));
        if !norm_exe.is_empty() {
            if let Some(&val) = map.get(&format!("exe_uid:{norm_exe}#{uid}")) {
                return Some(val);
            }
            if let Some(&val) = map.get(&format!("exe:{norm_exe}")) {
                return Some(val);
            }
        }
    }
    None
}

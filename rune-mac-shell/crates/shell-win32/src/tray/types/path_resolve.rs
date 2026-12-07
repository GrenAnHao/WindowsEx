//! KnownFolder GUID parsing and `NotifyIconSettings` `ExecutablePath` resolution: turns a
//! `{GUID}\...` prefixed registry path into a concrete filesystem [`PathBuf`], with a deterministic
//! environment-variable fallback when `SHGetKnownFolderPath` is unavailable.

use std::path::PathBuf;
use windows::Win32::UI::Shell::{KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows::core::GUID;

use crate::raii::OwnedCoTaskMemPwstr;

/// Parses a hyphenated GUID string (with or without surrounding `{...}`) into a Win32 [`GUID`].
pub fn parse_guid_str(raw: &str) -> Option<GUID> {
    let s = raw
        .trim()
        .strip_prefix('{')
        .and_then(|v| v.strip_suffix('}'))
        .unwrap_or_else(|| raw.trim());
    let parts: Vec<&str> = s.split('-').collect();
    if parts.len() != 5
        || parts[0].len() != 8
        || parts[1].len() != 4
        || parts[2].len() != 4
        || parts[3].len() != 4
        || parts[4].len() != 12
    {
        return None;
    }

    let d1 = u32::from_str_radix(parts[0], 16).ok()?;
    let d2 = u16::from_str_radix(parts[1], 16).ok()?;
    let d3 = u16::from_str_radix(parts[2], 16).ok()?;
    let p3 = u16::from_str_radix(parts[3], 16).ok()?;
    let p4 = u64::from_str_radix(parts[4], 16).ok()?;

    let d4 = [
        (p3 >> 8) as u8,
        (p3 & 0xFF) as u8,
        ((p4 >> 40) & 0xFF) as u8,
        ((p4 >> 32) & 0xFF) as u8,
        ((p4 >> 24) & 0xFF) as u8,
        ((p4 >> 16) & 0xFF) as u8,
        ((p4 >> 8) & 0xFF) as u8,
        (p4 & 0xFF) as u8,
    ];

    Some(GUID {
        data1: d1,
        data2: d2,
        data3: d3,
        data4: d4,
    })
}

fn known_folder_fallback_dir(guid_str: &str) -> Option<PathBuf> {
    let lower = guid_str.trim().to_ascii_lowercase();
    match lower.as_str() {
        "6d809377-6af0-444b-8957-a3773f02200e" => Some(
            std::env::var_os("ProgramW6432")
                .or_else(|| std::env::var_os("ProgramFiles"))
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(r"C:\Program Files")),
        ),
        "905e63b6-c1bf-494e-b29c-65b732d3d21a" => Some(
            std::env::var_os("ProgramFiles")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(r"C:\Program Files")),
        ),
        "7c5a40ef-a0fb-4bfc-874a-c0f2e0b9fa8e" => Some(
            std::env::var_os("ProgramFiles(x86)")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(r"C:\Program Files (x86)")),
        ),
        "1ac14e77-02e7-4e5d-b744-2eb1ae5198b7" => Some(
            std::env::var_os("SystemRoot")
                .map(|r| PathBuf::from(r).join("System32"))
                .unwrap_or_else(|| PathBuf::from(r"C:\Windows\System32")),
        ),
        "d65231b0-b2f1-4857-a4ce-a8e7c6ea7d27" => Some(
            std::env::var_os("SystemRoot")
                .map(|r| PathBuf::from(r).join("SysWOW64"))
                .unwrap_or_else(|| PathBuf::from(r"C:\Windows\SysWOW64")),
        ),
        "f38bf404-1d43-42f2-9305-67de0b28fc23" => Some(
            std::env::var_os("SystemRoot")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(r"C:\Windows")),
        ),
        "f1b32785-6fba-4fcf-9d55-7b8e7f157091" => {
            std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
        }
        "3eb685db-65f9-4cf6-a03a-e3ef65729f3d" => std::env::var_os("APPDATA").map(PathBuf::from),
        "5e6c858f-0e22-4760-9afe-ea3317b67173" => {
            std::env::var_os("USERPROFILE").map(PathBuf::from)
        }
        "62ab5d82-fdc1-4dc3-a9dd-070d1d495d97" => Some(
            std::env::var_os("ProgramData")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData")),
        ),
        _ => None,
    }
}

/// Resolves a `NotifyIconSettings` `ExecutablePath` string (which may begin with a KnownFolder
/// `{GUID}\...` prefix such as `{6D809377-6AF0-444B-8957-A3773F02200E}\Clash Verge\clash-verge.exe`)
/// into a concrete filesystem [`PathBuf`].
pub fn resolve_notify_icon_exe_path(raw_path: &str) -> PathBuf {
    let trimmed = raw_path.trim().trim_matches('"');
    if trimmed.is_empty() {
        return PathBuf::new();
    }

    if let Some(after_open) = trimmed.strip_prefix('{')
        && let Some(close_idx) = after_open.find('}')
    {
        let guid_part = &after_open[..close_idx];
        let rest = after_open[close_idx + 1..]
            .trim_start_matches(['\\', '/'])
            .replace('/', "\\");

        let mut base_dir: Option<PathBuf> = None;
        if let Some(guid) = parse_guid_str(guid_part)
            && let Ok(pwstr) = unsafe { SHGetKnownFolderPath(&guid, KF_FLAG_DEFAULT, None) }
            && let Some(guard) = OwnedCoTaskMemPwstr::from_raw(pwstr)
        {
            let resolved_str = guard.to_string_lossy();
            if !resolved_str.trim().is_empty() {
                base_dir = Some(PathBuf::from(resolved_str));
            }
        }

        if base_dir.is_none() {
            base_dir = known_folder_fallback_dir(guid_part);
        }

        if let Some(base) = base_dir {
            return if rest.is_empty() {
                base
            } else {
                base.join(rest)
            };
        }
    }

    PathBuf::from(trimmed.replace('/', "\\"))
}

/// Returns `true` when `file_name_lower` belongs to the WindowsEx shell executable itself,
/// covering both source/dev builds (`shell-app.exe`) and branded release executables
/// (`WindowsEx.exe` / `WindowsEx-*.exe`).
#[inline]
pub(in crate::tray) fn is_self_shell_exe(file_name_lower: &str) -> bool {
    file_name_lower == "shell-app.exe"
        || file_name_lower == "windowsex.exe"
        || (file_name_lower.starts_with("windowsex-") && file_name_lower.ends_with(".exe"))
}

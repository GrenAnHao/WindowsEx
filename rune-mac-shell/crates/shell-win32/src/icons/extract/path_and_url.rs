use std::path::{Path, PathBuf};

use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows::core::HSTRING;

use crate::utf16_slice_to_string;

/// Normalizes a filesystem path for Win32 Shell parsing APIs (`SHCreateItemFromParsingName`,
/// `SHGetFileInfoW`), collapsing redundant interior path separators (e.g. `C:\Dir\\icon.ico` ->
/// `C:\Dir\icon.ico`, which installers frequently write into `.lnk` `IconLocation` and which
/// `SHCreateItemFromParsingName` otherwise rejects with `E_INVALIDARG / 0x80070057`) while
/// preserving `shell:` URIs, extended `\\?\` prefixes, and UNC `\\server\share` prefixes.
pub fn normalize_shell_parsing_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.to_ascii_lowercase().starts_with("shell:") {
        return trimmed.to_string();
    }
    let bs = trimmed.replace('/', "\\");
    let (prefix, rest) = if let Some(r) = bs.strip_prefix(r"\\?\") {
        (r"\\?\", r)
    } else if let Some(r) = bs.strip_prefix(r"\\") {
        (r"\\", r)
    } else {
        ("", bs.as_str())
    };
    let mut out = String::with_capacity(bs.len());
    out.push_str(prefix);
    let mut prev_sep = false;
    for ch in rest.chars() {
        if ch == '\\' {
            if !prev_sep {
                out.push('\\');
                prev_sep = true;
            }
        } else {
            out.push(ch);
            prev_sep = false;
        }
    }
    out
}

/// Expands Windows `%ENV_VAR%` placeholders (e.g. `%SystemRoot%`, `%LOCALAPPDATA%`,
/// `%ProgramFiles%`) using Win32 `ExpandEnvironmentStringsW`.
pub fn expand_env_strings(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || !trimmed.contains('%') {
        return trimmed.to_string();
    }
    let wide = HSTRING::from(trimmed);
    let needed = unsafe { ExpandEnvironmentStringsW(&wide, None) };
    if needed == 0 || needed > 32_768 {
        return trimmed.to_string();
    }
    let mut buf = vec![0u16; needed as usize];
    let written = unsafe { ExpandEnvironmentStringsW(&wide, Some(&mut buf)) };
    if written == 0 || written > needed {
        return trimmed.to_string();
    }
    utf16_slice_to_string(&buf[..(written as usize).min(buf.len())])
        .trim()
        .to_string()
}

/// Decodes a text file (`.url`) tolerating UTF-8 (with or without BOM), UTF-16 LE BOM,
/// and UTF-16 BE BOM.
fn read_text_file_lossy(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let u16s: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[lo, hi]| u16::from_le_bytes([lo, hi]))
            .collect();
        return Some(String::from_utf16_lossy(&u16s));
    }
    if bytes.len() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF {
        let u16s: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[hi, lo]| u16::from_be_bytes([hi, lo]))
            .collect();
        return Some(String::from_utf16_lossy(&u16s));
    }
    let slice = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
    Some(String::from_utf8_lossy(slice).into_owned())
}

/// Parsed metadata from a Windows `.url` `[InternetShortcut]` file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UrlShortcutFields {
    pub url: Option<String>,
    pub icon_file: Option<PathBuf>,
    pub icon_index: i32,
}

/// Parses `URL=`, `IconFile=`, and `IconIndex=` from a Windows `.url` file, expanding any
/// `%ENV%` references via `ExpandEnvironmentStringsW` and normalizing interior separators.
pub fn parse_url_shortcut_fields(url_path: &Path) -> UrlShortcutFields {
    let Some(content) = read_text_file_lossy(url_path) else {
        return UrlShortcutFields::default();
    };
    let mut fields = UrlShortcutFields::default();
    for line in content.lines() {
        let trimmed = line.trim();
        let Some((key, val)) = trimmed.split_once('=') else {
            continue;
        };
        let key_trim = key.trim();
        let val_trim = val.trim().trim_matches('"').trim();
        if key_trim.eq_ignore_ascii_case("URL") {
            if !val_trim.is_empty() && fields.url.is_none() {
                fields.url = Some(val_trim.to_string());
            }
        } else if key_trim.eq_ignore_ascii_case("IconFile") {
            if !val_trim.is_empty() && fields.icon_file.is_none() {
                let expanded = expand_env_strings(val_trim);
                let norm = normalize_shell_parsing_path(Path::new(&expanded));
                if !norm.is_empty() {
                    fields.icon_file = Some(PathBuf::from(norm));
                }
            }
        } else if key_trim.eq_ignore_ascii_case("IconIndex")
            && let Ok(idx) = val_trim.parse::<i32>()
        {
            fields.icon_index = idx;
        }
    }
    fields
}

/// Parses `(icon_file_path, icon_index)` from a `.url` shortcut after environment expansion.
pub fn parse_url_icon_location(url_path: &Path) -> Option<(PathBuf, i32)> {
    let fields = parse_url_shortcut_fields(url_path);
    fields.icon_file.map(|p| (p, fields.icon_index))
}

pub(in crate::icons) fn paths_match_ascii_ci(a: &Path, b: &Path) -> bool {
    normalize_shell_parsing_path(a).eq_ignore_ascii_case(&normalize_shell_parsing_path(b))
}

#[inline]
pub(super) fn strip_ascii_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    debug_assert!(prefix.is_ascii());
    s.get(..prefix.len())
        .filter(|head| head.eq_ignore_ascii_case(prefix))
        .map(|_| &s[prefix.len()..])
}

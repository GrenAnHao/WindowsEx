use std::ffi::c_void;
use std::path::{Path, PathBuf};

use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, GetFileAttributesW, INVALID_FILE_ATTRIBUTES,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::UI::Shell::PropertiesSystem::{GPS_DEFAULT, IPropertyStore};
use windows::Win32::UI::Shell::{IShellItem2, SHCreateItemFromParsingName};
use windows::core::HSTRING;

use crate::raii::open_reparse_point_handle;
use crate::{
    ComGuard, PKEY_APP_USER_MODEL_PACKAGE_INSTALL_PATH, PKEY_TILE_SMALL_LOGO_PATH,
};

use super::super::normalize::IconRgba;
use super::wic_and_pe::{
    decode_largest_ico_or_image_bytes, finalize_app_icon, icon_has_visible_pixels,
};

const IO_REPARSE_TAG_APPEXECLINK: u32 = 0x8000_001B;
const FSCTL_GET_REPARSE_POINT_CODE: u32 = 0x0009_00A8;

/// Resolved metadata extracted from a Windows `AppExecLink` (`0x8000001B`) execution alias
/// (e.g. `%LOCALAPPDATA%\Microsoft\WindowsApps\wt.exe` -> AUMID + target `WindowsTerminal.exe`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppExecLinkTarget {
    pub package_family: String,
    pub aumid: String,
    pub exe_path: PathBuf,
}

/// Pure parser for a raw Win32 `REPARSE_DATA_BUFFER` containing `IO_REPARSE_TAG_APPEXECLINK`
/// (`0x8000001B`): `[ReparseTag:4][ReparseDataLength:2][Reserved:2][Version:4][UTF16 Strings...]`.
pub fn parse_app_exec_link_buffer(buf: &[u8]) -> Option<AppExecLinkTarget> {
    if buf.len() < 12 {
        return None;
    }
    let tag = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
    if tag != IO_REPARSE_TAG_APPEXECLINK {
        return None;
    }
    let data_len = u16::from_le_bytes([buf[4], buf[5]]) as usize;
    let payload_end = buf.len().min(8 + data_len);
    if payload_end <= 12 {
        return None;
    }

    let mut pos = 12usize;
    let mut parts = Vec::with_capacity(3);
    while pos + 1 < payload_end && parts.len() < 3 {
        let mut units = Vec::new();
        while pos + 1 < payload_end {
            let w = u16::from_le_bytes([buf[pos], buf[pos + 1]]);
            pos += 2;
            if w == 0 {
                break;
            }
            units.push(w);
        }
        parts.push(String::from_utf16_lossy(&units));
    }

    let package_family = parts.first().cloned().unwrap_or_default();
    let aumid = parts.get(1).cloned().unwrap_or_default();
    let exe_str = parts.get(2).cloned().unwrap_or_default();
    if aumid.is_empty() && exe_str.is_empty() {
        return None;
    }
    Some(AppExecLinkTarget {
        package_family,
        aumid,
        exe_path: PathBuf::from(exe_str),
    })
}

/// Resolves a `WindowsApps` execution alias reparse point (`AppExecLink`, `0x8000001B`) into
/// its backing AUMID and target executable path using `FSCTL_GET_REPARSE_POINT`.
pub fn resolve_app_exec_alias(path: &Path) -> Option<AppExecLinkTarget> {
    let wide = HSTRING::from(path.as_os_str());
    let attrs = unsafe { GetFileAttributesW(&wide) };
    if attrs == INVALID_FILE_ATTRIBUTES || (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) == 0 {
        return None;
    }
    let handle = open_reparse_point_handle(path)?;
    let mut buf = [0u8; 4096];
    let mut bytes_returned: u32 = 0;
    let ok = unsafe {
        DeviceIoControl(
            handle.0,
            FSCTL_GET_REPARSE_POINT_CODE,
            None,
            0,
            Some(buf.as_mut_ptr() as *mut c_void),
            buf.len() as u32,
            Some(&mut bytes_returned),
            None,
        )
    };
    if ok.is_err() || bytes_returned < 12 {
        return None;
    }
    parse_app_exec_link_buffer(&buf[..bytes_returned as usize])
}

pub(in crate::icons) fn parse_u32_after_marker(haystack: &str, marker: &str) -> Option<u32> {
    let pos = haystack.find(marker)?;
    let digits: String = haystack[pos + marker.len()..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse::<u32>().ok()
    }
}

/// Selects the sharpest UWP/MSIX MRT logo asset matching `base_logo_path`, strongly preferring
/// `altform-unplated` transparent dark-mode variants at highest `targetsize` (`<= 256px` sweet spot)
/// or `scale`, while rejecting high-contrast `contrast-black` / `contrast-white` tiles.
pub fn select_best_mrt_logo_candidate(base_logo_path: &Path) -> Option<PathBuf> {
    let parent = base_logo_path.parent()?;
    let stem_lower = base_logo_path.file_stem()?.to_str()?.to_ascii_lowercase();
    let ext_lower = base_logo_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("png")
        .to_ascii_lowercase();
    if stem_lower.is_empty() || !parent.exists() {
        return None;
    }

    let entries = std::fs::read_dir(parent).ok()?;
    let mut best: Option<(i32, PathBuf)> = None;
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let Some(fname) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let fname_lower = fname.to_ascii_lowercase();
        let entry_ext_ok = p
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case(&ext_lower));
        if !entry_ext_ok || !fname_lower.starts_with(&stem_lower) {
            continue;
        }
        if fname_lower.contains("contrast-black") || fname_lower.contains("contrast-white") {
            continue;
        }

        let mut score: i32 = 0;
        if fname_lower.contains("altform-unplated") {
            score += 10_000;
        } else if fname_lower.contains("altform-lightunplated") {
            score += 6_000;
        }
        if let Some(ts) = parse_u32_after_marker(&fname_lower, "targetsize-") {
            let pts = if ts <= 256 {
                (ts * 20) as i32
            } else {
                (256 * 20 - ts.saturating_sub(256)) as i32
            };
            score += pts.max(0);
        } else if let Some(sc) = parse_u32_after_marker(&fname_lower, "scale-") {
            score += (sc * 5) as i32;
        } else {
            score += 100;
        }

        if best.as_ref().is_none_or(|(best_score, _)| score > *best_score) {
            best = Some((score, p));
        }
    }

    best.map(|(_, p)| p)
        .or_else(|| base_logo_path.is_file().then(|| base_logo_path.to_path_buf()))
}

pub(in crate::icons) fn parse_manifest_square44_logo(manifest_xml: &str) -> Option<String> {
    let key = "Square44x44Logo=\"";
    let idx = manifest_xml.find(key)?;
    let rest = &manifest_xml[idx + key.len()..];
    let end = rest.find('"')?;
    let val = rest[..end].trim();
    (!val.is_empty()).then(|| val.to_string())
}

pub(super) fn extract_uwp_unplated_icon_raw(aumid: &str) -> Option<IconRgba> {
    let trimmed = aumid.trim();
    if trimmed.is_empty() || !trimmed.contains('!') {
        return None;
    }
    let _com = ComGuard::init_sta();
    let apps_uri = format!(r"shell:AppsFolder\{trimmed}");
    let wide = HSTRING::from(apps_uri.as_str());
    let item: IShellItem2 = unsafe { SHCreateItemFromParsingName(&wide, None) }.ok()?;
    let store: IPropertyStore = unsafe { item.GetPropertyStore(GPS_DEFAULT) }.ok()?;

    let pkg_dir_str = unsafe { store.GetValue(&PKEY_APP_USER_MODEL_PACKAGE_INSTALL_PATH) }
        .ok()
        .map(|p| p.to_string())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())?;
    let pkg_dir = PathBuf::from(&pkg_dir_str);

    let logo_rel = unsafe { store.GetValue(&PKEY_TILE_SMALL_LOGO_PATH) }
        .ok()
        .map(|p| p.to_string())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let manifest = std::fs::read_to_string(pkg_dir.join("AppxManifest.xml")).ok()?;
            parse_manifest_square44_logo(&manifest)
        })?;

    let base_logo = pkg_dir.join(logo_rel.replace('/', "\\"));
    let chosen = select_best_mrt_logo_candidate(&base_logo)?;
    let bytes = std::fs::read(&chosen).ok()?;
    let decoded = decode_largest_ico_or_image_bytes(&bytes).ok()?;
    icon_has_visible_pixels(&decoded).then_some(decoded)
}

/// Extracts an unplated high-DPI icon directly from a UWP/MSIX package's MRT PNG assets
/// via `shell:AppsFolder\<aumid>` (`PKEY_AppUserModel_PackageInstallPath` + `PKEY_Tile_SmallLogoPath`
/// or `AppxManifest.xml` fallback), avoiding Xbox/System plated tile backgrounds.
pub fn extract_uwp_unplated_icon(aumid: &str, target_px: u32) -> Option<IconRgba> {
    let raw = extract_uwp_unplated_icon_raw(aumid)?;
    Some(finalize_app_icon(raw, target_px))
}

/// Returns `true` when `app_id` looks like an AppUserModelID (`Company.App`, `Pkg_hash!App`) rather
/// than a normalized executable path, a synthetic `hwnd:` key, or a `rune:` virtual id.
pub(crate) fn looks_like_aumid(app_id: &str) -> bool {
    let id = app_id.trim();
    !id.is_empty()
        && id.len() <= 256
        && !id.contains(['\\', '/', ':'])
        && !id.chars().any(char::is_whitespace)
}

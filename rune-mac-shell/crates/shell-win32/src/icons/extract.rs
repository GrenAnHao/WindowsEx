use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::time::Duration;

use windows::Win32::Foundation::{HWND, LPARAM, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::HBITMAP;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppBGRA, IWICImagingFactory, IWICPalette,
    IWICStream, WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAGS_AND_ATTRIBUTES, GetFileAttributesW,
    INVALID_FILE_ATTRIBUTES,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ};
use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::UI::Controls::{IImageList, ILD_TRANSPARENT};
use windows::Win32::UI::Shell::PropertiesSystem::{GPS_DEFAULT, IPropertyStore};
use windows::Win32::UI::Shell::{
    IShellItem2, IShellItemImageFactory, IShellLinkW, SHCreateItemFromParsingName, SHFILEINFOW,
    SHGFI_SYSICONINDEX, SHGetFileInfoW, SHGetImageList, SHIL_JUMBO, SIIGBF_BIGGERSIZEOK,
    SIIGBF_ICONONLY, ShellLink,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GCLP_HICON, GCLP_HICONSM, GetClassLongPtrW, HICON, ICON_BIG, ICON_SMALL, ICON_SMALL2,
    PrivateExtractIconsW, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_GETICON,
};
use windows::core::{HSTRING, Interface};

use crate::raii::{
    OwnedHBitmap, OwnedHIcon, OwnedIconInfo, OwnedScreenDc, open_reparse_point_handle,
};
use crate::{
    ComGuard, DockAppEntry, PKEY_APP_USER_MODEL_ID, PKEY_APP_USER_MODEL_PACKAGE_INSTALL_PATH,
    PKEY_TILE_SMALL_LOGO_PATH, Result, ShellWin32Error, utf16_slice_to_string,
};

use super::normalize::{
    DEFAULT_ICON_SIZE, IconRgba, NORMALIZE_OPAQUE_ALPHA_THRESHOLD, WM_GETICON_TIMEOUT_MS,
    bgra_to_premultiplied_rgba, downscale_icon_rgba_fast, find_opaque_bbox, hicon_to_rgba_dual_bg,
    normalize_icon_to_square, pad_rgba_to_square, read_hbitmap_bgra,
};

/// `user32!InternalGetWindowIcon`: reads the icon a window set via `WM_SETICON` (falling back to
/// its class icon) straight from win32k without sending a message, so it works for hung and
/// elevated (UIPI-protected) windows. The returned `HICON` is a copy owned by the caller.
/// Not present in `user32.lib`, so it is resolved at runtime.
type InternalGetWindowIconFn = unsafe extern "system" fn(HWND, u32) -> HICON;

fn internal_get_window_icon_fn() -> Option<InternalGetWindowIconFn> {
    static FN: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
    let addr = *FN.get_or_init(|| unsafe {
        let module = GetModuleHandleW(windows::core::w!("user32.dll")).ok()?;
        GetProcAddress(module, windows::core::s!("InternalGetWindowIcon")).map(|f| f as usize)
    });
    // SAFETY: the address was produced by `GetProcAddress` for an export with this exact
    // `HICON WINAPI InternalGetWindowIcon(HWND, UINT)` signature.
    addr.map(|a| unsafe { std::mem::transmute::<usize, InternalGetWindowIconFn>(a) })
}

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
pub(crate) fn read_text_file_lossy(path: &Path) -> Option<String> {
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

const ICO_PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

/// Decodes a single WIC stream picking the highest-resolution frame across all frames
/// (`0..decoder.GetFrameCount()`), preventing multi-frame `.ico` files from falling back to a
/// tiny `16x16` frame 0.
pub(super) fn decode_best_frame_wic(bytes: &[u8]) -> Result<IconRgba> {
    if bytes.is_empty() {
        return Err(ShellWin32Error::InvalidState("empty image buffer".into()));
    }
    let _com = ComGuard::init_sta();
    let factory: IWICImagingFactory =
        unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
            .map_err(|e| ShellWin32Error::win32("CoCreateInstance(CLSID_WICImagingFactory)", e))?;

    let stream: IWICStream = unsafe { factory.CreateStream() }
        .map_err(|e| ShellWin32Error::win32("IWICImagingFactory::CreateStream", e))?;
    unsafe { stream.InitializeFromMemory(bytes) }
        .map_err(|e| ShellWin32Error::win32("IWICStream::InitializeFromMemory", e))?;

    let decoder = unsafe {
        factory.CreateDecoderFromStream(
            &stream,
            std::ptr::null(),
            WICDecodeMetadataCacheOnDemand,
        )
    }
    .map_err(|e| ShellWin32Error::win32("IWICImagingFactory::CreateDecoderFromStream", e))?;

    let frame_count = unsafe { decoder.GetFrameCount() }.unwrap_or(1).max(1);
    let mut best_frame = None;
    let mut best_score: (u32, u64) = (0, 0);
    let mut best_dims: (u32, u32) = (0, 0);

    for idx in 0..frame_count {
        let Ok(frame) = (unsafe { decoder.GetFrame(idx) }) else {
            continue;
        };
        let mut w: u32 = 0;
        let mut h: u32 = 0;
        if unsafe { frame.GetSize(&mut w, &mut h) }.is_err() {
            continue;
        }
        if w == 0 || h == 0 || w > 2048 || h > 2048 {
            continue;
        }
        let max_dim = w.max(h);
        let area = u64::from(w) * u64::from(h);
        let score = (max_dim, area);
        if score > best_score {
            best_score = score;
            best_dims = (w, h);
            best_frame = Some(frame);
        }
    }

    let frame = best_frame.ok_or_else(|| {
        ShellWin32Error::InvalidState("WIC decoder contained no valid image frames".into())
    })?;
    let (width, height) = best_dims;

    let converter = unsafe { factory.CreateFormatConverter() }
        .map_err(|e| ShellWin32Error::win32("IWICImagingFactory::CreateFormatConverter", e))?;
    unsafe {
        converter.Initialize(
            &frame,
            &GUID_WICPixelFormat32bppBGRA,
            WICBitmapDitherTypeNone,
            None::<&IWICPalette>,
            0.0,
            WICBitmapPaletteTypeCustom,
        )
    }
    .map_err(|e| ShellWin32Error::win32("IWICFormatConverter::Initialize(32bppBGRA)", e))?;

    let stride = width * 4;
    let mut bgra = vec![0u8; (stride * height) as usize];
    unsafe { converter.CopyPixels(std::ptr::null(), stride, &mut bgra) }
        .map_err(|e| ShellWin32Error::win32("IWICFormatConverter::CopyPixels", e))?;

    let pixels = bgra_to_premultiplied_rgba(&bgra, None);
    Ok(IconRgba {
        width,
        height,
        pixels,
    })
}

/// Decodes `.ico` or image bytes, prioritizing the highest-resolution frame (explicitly preferring
/// `256x256` PNG-compressed frames inside multi-resolution `.ico` containers).
pub fn decode_largest_ico_or_image_bytes(bytes: &[u8]) -> Result<IconRgba> {
    // Fast-path ICO directory header inspection: extract largest embedded PNG frame directly
    // (guaranteed 256x256 PNG frame priority with exact native dimensions).
    if bytes.len() >= 22 {
        let reserved = u16::from_le_bytes([bytes[0], bytes[1]]);
        let icon_type = u16::from_le_bytes([bytes[2], bytes[3]]);
        let count = u16::from_le_bytes([bytes[4], bytes[5]]) as usize;
        if reserved == 0
            && (icon_type == 1 || icon_type == 2)
            && count > 0
            && count <= 256
            && bytes.len() >= 6 + count * 16
        {
            type PngIcoCandidate<'a> = ((u32, u16, u32), &'a [u8]);
            let mut best_png: Option<PngIcoCandidate<'_>> = None;
            let mut max_any_dim = 0u32;

            for i in 0..count {
                let off = 6 + i * 16;
                let raw_w = if bytes[off] == 0 { 256u32 } else { u32::from(bytes[off]) };
                let raw_h = if bytes[off + 1] == 0 { 256u32 } else { u32::from(bytes[off + 1]) };
                let bpp = u16::from_le_bytes([bytes[off + 6], bytes[off + 7]]);
                let res_len = u32::from_le_bytes([
                    bytes[off + 8],
                    bytes[off + 9],
                    bytes[off + 10],
                    bytes[off + 11],
                ]) as usize;
                let res_off = u32::from_le_bytes([
                    bytes[off + 12],
                    bytes[off + 13],
                    bytes[off + 14],
                    bytes[off + 15],
                ]) as usize;
                let Some(end) = res_off.checked_add(res_len) else {
                    continue;
                };
                if end > bytes.len() || res_len < 8 {
                    continue;
                }
                let payload = &bytes[res_off..end];
                let (w, h) = if payload.starts_with(ICO_PNG_SIGNATURE) && payload.len() >= 24 {
                    let png_w = u32::from_be_bytes([payload[16], payload[17], payload[18], payload[19]]);
                    let png_h = u32::from_be_bytes([payload[20], payload[21], payload[22], payload[23]]);
                    if png_w > 0 && png_h > 0 && png_w <= 2048 && png_h <= 2048 {
                        (png_w.max(raw_w), png_h.max(raw_h))
                    } else {
                        (raw_w, raw_h)
                    }
                } else {
                    (raw_w, raw_h)
                };
                let dim = w.max(h);
                max_any_dim = max_any_dim.max(dim);
                if payload.starts_with(ICO_PNG_SIGNATURE) {
                    let key = (dim, bpp, res_len as u32);
                    if best_png.as_ref().is_none_or(|(best_k, _)| key > *best_k) {
                        best_png = Some((key, payload));
                    }
                }
            }

            if let Some(((png_dim, _, _), png_slice)) = best_png
                && png_dim >= max_any_dim
                && let Ok(decoded) = decode_best_frame_wic(png_slice)
            {
                return Ok(decoded);
            }
        }
    }

    decode_best_frame_wic(bytes)
}

#[inline]
pub(crate) fn raw_icon_opaque_max_dim(icon: &IconRgba) -> u32 {
    find_opaque_bbox(
        icon.width,
        icon.height,
        &icon.pixels,
        NORMALIZE_OPAQUE_ALPHA_THRESHOLD,
    )
    .or_else(|| find_opaque_bbox(icon.width, icon.height, &icon.pixels, 0))
    .map_or(0, |b| (b.max_x - b.min_x + 1).max(b.max_y - b.min_y + 1))
}

#[inline]
pub(crate) fn icon_has_visible_pixels(icon: &IconRgba) -> bool {
    raw_icon_opaque_max_dim(icon) > 0
}

pub(super) fn decode_direct_image_raw(path: &Path) -> Option<IconRgba> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if !matches!(ext.as_str(), "ico" | "png" | "jpg" | "jpeg" | "bmp" | "webp") {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let decoded = decode_largest_ico_or_image_bytes(&bytes).ok()?;
    icon_has_visible_pixels(&decoded).then_some(decoded)
}

pub(super) fn try_decode_direct_image_icon(path: &Path, target_px: u32) -> Option<IconRgba> {
    let decoded = decode_direct_image_raw(path)?;
    let squared = normalize_icon_to_square(decoded.width, decoded.height, decoded.pixels);
    Some(downscale_icon_rgba_fast(squared, target_px.max(16)))
}

/// Extracts a raw `HICON` from a PE binary (`.exe`/`.dll`/`.cpl`/`.icl`/`.ico`) at native
/// `256x256` via `PrivateExtractIconsW`, supporting both positive 0-based indices and negative
/// Win32 resource IDs without `SHIL_JUMBO` transparent-margin pollution.
pub(super) fn extract_pe_icon_raw(path: &Path, icon_index: i32, extract_px: u32) -> Option<IconRgba> {
    let norm = normalize_shell_parsing_path(path);
    if norm.is_empty() || norm.to_ascii_lowercase().starts_with("shell:") {
        return None;
    }
    let wide = HSTRING::from(norm.as_str());
    let wide_slice: &[u16] = &wide;
    if wide_slice.len() >= 260 {
        return None;
    }
    let mut fixed = [0u16; 260];
    fixed[..wide_slice.len()].copy_from_slice(wide_slice);

    let side = extract_px.clamp(16, 256) as i32;
    let mut icons = [HICON::default(); 1];
    let mut icon_id: u32 = 0;
    let extracted = unsafe {
        PrivateExtractIconsW(
            &fixed,
            icon_index,
            side,
            side,
            Some(&mut icons),
            Some(&mut icon_id),
            0,
        )
    };
    if extracted == 0 || extracted == u32::MAX || icons[0].0.is_null() {
        return None;
    }
    let _guard = OwnedHIcon(icons[0]);
    let raw = hicon_to_rgba(icons[0]).ok()?;
    icon_has_visible_pixels(&raw).then_some(raw)
}

/// Extracts a raw icon from an icon source `(path, icon_index)`:
/// - `.ico` / image files -> largest frame (preferring `256x256` PNG frame)
/// - `.exe` / `.dll` / PE resource files -> `PrivateExtractIconsW(..., 256, 256, ...)`
pub(super) fn extract_icon_source_raw(path: &Path, icon_index: i32, extract_px: u32) -> Option<IconRgba> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    if matches!(ext.as_str(), "ico" | "png" | "jpg" | "jpeg" | "bmp" | "webp") {
        if icon_index == 0
            && let Some(img) = decode_direct_image_raw(path)
        {
            return Some(img);
        }
        if ext == "ico"
            && let Some(pe) = extract_pe_icon_raw(path, icon_index, extract_px)
        {
            return Some(pe);
        }
        return None;
    }

    if matches!(
        ext.as_str(),
        "exe" | "dll" | "icl" | "ocx" | "cpl" | "mun" | "scr"
    ) {
        return extract_pe_icon_raw(path, icon_index, extract_px);
    }

    None
}

pub(super) fn parse_squirrel_app_version_key(dir_name: &str) -> Option<(Vec<u64>, String)> {
    let lower = dir_name.to_ascii_lowercase();
    let suffix = lower.strip_prefix("app-")?;
    if suffix.is_empty() {
        return None;
    }
    let nums: Vec<u64> = suffix
        .split(['.', '-', '_'])
        .filter_map(|seg| seg.parse::<u64>().ok())
        .collect();
    Some((nums, lower))
}

/// Resolves real icon source candidates behind a Squirrel / Electron `Update.exe` launcher stub
/// (e.g. `Update.exe --processStart Discord.exe`):
/// 1. Newest versioned sibling `app-*\<App.exe>` sorted by semantic version descending
///    (`app-1.10.0` before `app-1.2.9`),
/// 2. Sibling root `app.ico`,
/// 3. Fallback `<newest app-*>\app.ico`.
pub fn resolve_squirrel_wrapper_targets(update_exe: &Path, args: &str) -> Vec<PathBuf> {
    let is_update_exe = update_exe
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("update.exe"));
    if !is_update_exe {
        return Vec::new();
    }
    let Some(app_exe_lower) = crate::window_tracker::extract_squirrel_process_start_arg(args)
    else {
        return Vec::new();
    };
    let Some(base_dir) = update_exe.parent() else {
        return Vec::new();
    };

    let app_exe_with_ext = if app_exe_lower.ends_with(".exe") {
        app_exe_lower.clone()
    } else {
        format!("{app_exe_lower}.exe")
    };

    let mut versioned_dirs: Vec<((Vec<u64>, String), PathBuf)> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(base_dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if !p.is_dir() {
                continue;
            }
            let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if let Some(vkey) = parse_squirrel_app_version_key(name) {
                versioned_dirs.push((vkey, p));
            }
        }
    }
    // Descending semantic version order (newest `app-*` first).
    versioned_dirs.sort_by(|(a, _), (b, _)| b.cmp(a));

    let mut candidates = Vec::new();
    for (_, dir) in &versioned_dirs {
        let mut matched_exact_case = false;
        if let Ok(sub_rd) = std::fs::read_dir(dir) {
            for sub in sub_rd.flatten() {
                let sp = sub.path();
                if sp.is_file()
                    && sp
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| {
                            n.eq_ignore_ascii_case(&app_exe_lower)
                                || n.eq_ignore_ascii_case(&app_exe_with_ext)
                        })
                {
                    candidates.push(sp);
                    matched_exact_case = true;
                    break;
                }
            }
        }
        if !matched_exact_case {
            let direct = dir.join(&app_exe_with_ext);
            if direct.is_file() {
                candidates.push(direct);
            }
        }
    }

    let root_ico = base_dir.join("app.ico");
    if root_ico.is_file() {
        candidates.push(root_ico);
    }

    for (_, dir) in &versioned_dirs {
        let sub_ico = dir.join("app.ico");
        if sub_ico.is_file() {
            candidates.push(sub_ico);
        }
    }

    candidates
}

struct LnkIconMeta {
    target_path: Option<PathBuf>,
    arguments: String,
    icon_location: Option<(PathBuf, i32)>,
    aumid: Option<String>,
}

fn read_lnk_icon_meta(lnk_path: &Path) -> Option<LnkIconMeta> {
    let link: IShellLinkW =
        unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }.ok()?;
    let persist: IPersistFile = link.cast().ok()?;
    let wide = HSTRING::from(normalize_shell_parsing_path(lnk_path));
    unsafe { persist.Load(&wide, STGM_READ) }.ok()?;

    let mut target_buf = [0u16; 1024];
    let target_path = if unsafe { link.GetPath(&mut target_buf, std::ptr::null_mut(), 0) }.is_ok() {
        let raw = utf16_slice_to_string(&target_buf);
        let expanded = expand_env_strings(&raw);
        let norm = normalize_shell_parsing_path(Path::new(&expanded));
        (!norm.is_empty()).then(|| PathBuf::from(norm))
    } else {
        None
    };

    let mut args_buf = [0u16; 1024];
    let arguments = if unsafe { link.GetArguments(&mut args_buf) }.is_ok() {
        utf16_slice_to_string(&args_buf).trim().to_string()
    } else {
        String::new()
    };

    let mut icon_buf = [0u16; 1024];
    let mut icon_index: i32 = 0;
    let icon_location = if unsafe { link.GetIconLocation(&mut icon_buf, &mut icon_index) }.is_ok() {
        let raw = utf16_slice_to_string(&icon_buf);
        let expanded = expand_env_strings(&raw);
        let norm = normalize_shell_parsing_path(Path::new(&expanded));
        (!norm.is_empty()).then(|| (PathBuf::from(norm), icon_index))
    } else {
        None
    };

    let aumid = link.cast::<IPropertyStore>().ok().and_then(|store| {
        let prop = unsafe { store.GetValue(&PKEY_APP_USER_MODEL_ID) }.ok()?;
        let s = prop.to_string();
        let trimmed = s.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    });

    Some(LnkIconMeta {
        target_path,
        arguments,
        icon_location,
        aumid,
    })
}

pub(super) fn paths_match_ascii_ci(a: &Path, b: &Path) -> bool {
    normalize_shell_parsing_path(a).eq_ignore_ascii_case(&normalize_shell_parsing_path(b))
}

/// Tier 1: Dedicated `.url` icon extractor (`IconFile=` + `IconIndex=` with
/// `ExpandEnvironmentStringsW`, largest-frame `.ico` / 256px PNG priority, or
/// `PrivateExtractIconsW(..., 256, 256, ...)` for `.exe`/`.dll`).
pub(super) fn extract_url_icon_raw(url_path: &Path) -> Option<IconRgba> {
    let (icon_file, icon_index) = parse_url_icon_location(url_path)?;
    if !icon_file.exists() {
        return None;
    }
    extract_icon_source_raw(&icon_file, icon_index, DEFAULT_ICON_SIZE)
}

/// Tier 2 + Tier 3 for `.lnk` shortcuts:
/// 1. Explicit `IShellLinkW::GetIconLocation` (expanded via `ExpandEnvironmentStringsW`,
///    supporting positive indices and negative resource IDs) via largest-frame `.ico` or
///    `PrivateExtractIconsW(..., 256, 256, ...)`.
/// 2. Squirrel/Electron `Update.exe --processStart <App.exe>` wrapper penetration when the `.lnk`
///    did not yield a `>= 64px` icon (or pointed to `Update.exe` itself / a stale version path),
///    resolving newest `app-*\<App.exe>` or sibling `app.ico`.
/// 3. Native target `.exe` `PrivateExtractIconsW(exe, 0, 256, 256, ...)` (plus UWP/AppExecLink
///    unplated asset extraction).
pub(super) fn extract_lnk_icon_raw(lnk_path: &Path, target_px: u32) -> Option<IconRgba> {
    let meta = read_lnk_icon_meta(lnk_path)?;
    let squirrel_targets = meta
        .target_path
        .as_deref()
        .map(|tp| resolve_squirrel_wrapper_targets(tp, &meta.arguments))
        .unwrap_or_default();
    let is_squirrel_wrapper = !squirrel_targets.is_empty();

    let mut small_fallback: Option<IconRgba> = None;

    // 2a. Explicit custom IconLocation (skipping direct pointer to Squirrel Update.exe itself).
    if let Some((ref icon_path, icon_index)) = meta.icon_location {
        let points_to_update_stub = is_squirrel_wrapper
            && meta
                .target_path
                .as_deref()
                .is_some_and(|tp| paths_match_ascii_ci(icon_path, tp));
        if !points_to_update_stub
            && icon_path.exists()
            && let Some(raw) = extract_icon_source_raw(icon_path, icon_index, DEFAULT_ICON_SIZE)
        {
            if !is_squirrel_wrapper || raw_icon_opaque_max_dim(&raw) >= 64 {
                return Some(raw);
            }
            small_fallback = Some(raw);
        }
    }

    // 2b. Squirrel/Electron `Update.exe` wrapper penetration (`app-*\<App.exe>` / `app.ico`).
    if is_squirrel_wrapper {
        for cand in &squirrel_targets {
            if let Some(raw) = extract_icon_source_raw(cand, 0, DEFAULT_ICON_SIZE) {
                if raw_icon_opaque_max_dim(&raw) >= 64 {
                    return Some(raw);
                }
                if small_fallback.is_none() {
                    small_fallback = Some(raw);
                }
            }
        }
    }

    // 2c. UWP / AppExecLink unplated asset check.
    if let Some(ref tp) = meta.target_path
        && let Some(alias) = resolve_app_exec_alias(tp)
    {
        if !alias.aumid.is_empty()
            && let Some(uwp_raw) = extract_uwp_unplated_icon_raw(&alias.aumid)
        {
            return Some(uwp_raw);
        }
        if alias.exe_path.exists()
            && let Some(raw) = extract_pe_icon_raw(&alias.exe_path, 0, DEFAULT_ICON_SIZE)
        {
            return Some(raw);
        }
    }
    if meta.target_path.is_none()
        && let Some(ref aumid) = meta.aumid
        && aumid.contains('!')
        && let Some(uwp_raw) = extract_uwp_unplated_icon_raw(aumid)
    {
        return Some(uwp_raw);
    }

    let _ = target_px;

    // 3. Tier 3: Native PE extraction directly from target `.exe` (`PrivateExtractIconsW 256x256`).
    if let Some(ref tp) = meta.target_path
        && tp.exists()
        && let Some(raw) = extract_icon_source_raw(tp, 0, DEFAULT_ICON_SIZE)
    {
        return Some(raw);
    }

    small_fallback
}

/// Extracts the true native `256x256` Jumbo icon (`SHIL_JUMBO = 0x04`) for `normalized` via
/// `SHGetFileInfoW(SHGFI_SYSICONINDEX)` + `SHGetImageList(SHIL_JUMBO)` -> `IImageList::GetIcon`.
/// Never falls back to `SHGFI_LARGEICON` (`32/48px`).
pub(super) fn extract_path_via_shil_jumbo_raw(normalized: &str) -> Option<IconRgba> {
    if normalized.is_empty() || normalized.to_ascii_lowercase().starts_with("shell:") {
        return None;
    }
    let wide = HSTRING::from(normalized);
    let mut sfi = SHFILEINFOW::default();
    let ok = unsafe {
        SHGetFileInfoW(
            &wide,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut sfi),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_SYSICONINDEX,
        )
    };
    if ok == 0 {
        return None;
    }
    let image_list: IImageList = unsafe { SHGetImageList::<IImageList>(SHIL_JUMBO as i32) }.ok()?;
    let hicon = unsafe { image_list.GetIcon(sfi.iIcon, ILD_TRANSPARENT.0) }.ok()?;
    if hicon.0.is_null() {
        return None;
    }
    let _guard = OwnedHIcon(hicon);
    let raw = hicon_to_rgba(hicon).ok()?;
    icon_has_visible_pixels(&raw).then_some(raw)
}

#[inline]
fn pick_higher_res_raw(a: Option<IconRgba>, b: Option<IconRgba>) -> Option<IconRgba> {
    match (a, b) {
        (Some(ia), Some(ib)) => {
            if raw_icon_opaque_max_dim(&ib) > raw_icon_opaque_max_dim(&ia) {
                Some(ib)
            } else {
                Some(ia)
            }
        }
        (Some(ia), None) => Some(ia),
        (None, Some(ib)) => Some(ib),
        (None, None) => None,
    }
}

fn extract_pe_or_jumbo_raw(path: &Path, normalized_hint: Option<&str>) -> Option<IconRgba> {
    let pe_raw = path
        .exists()
        .then(|| extract_pe_icon_raw(path, 0, DEFAULT_ICON_SIZE))
        .flatten();
    if pe_raw
        .as_ref()
        .is_some_and(|ic| raw_icon_opaque_max_dim(ic) >= 128)
    {
        return pe_raw;
    }
    let owned_norm;
    let norm = match normalized_hint {
        Some(n) => n,
        None => {
            owned_norm = normalize_shell_parsing_path(path);
            &owned_norm
        }
    };
    let jumbo_raw = extract_path_via_shil_jumbo_raw(norm);
    let mut best = pick_higher_res_raw(pe_raw, jumbo_raw);
    if best
        .as_ref()
        .is_none_or(|ic| raw_icon_opaque_max_dim(ic) < 128)
        && let Ok(si_raw) = extract_icon_from_shell_item_raw(norm, DEFAULT_ICON_SIZE as i32)
        && icon_has_visible_pixels(&si_raw)
    {
        best = pick_higher_res_raw(best, Some(si_raw));
    }
    best
}

pub(super) fn extract_icon_from_shell_item_raw(normalized: &str, request_size: i32) -> Result<IconRgba> {
    let wide = HSTRING::from(normalized);

    let factory: IShellItemImageFactory =
        unsafe { SHCreateItemFromParsingName(&wide, None) }
            .map_err(|e| ShellWin32Error::win32("SHCreateItemFromParsingName", e))?;

    const E_PENDING_CODE: i32 = 0x8000_000Au32 as i32;
    let mut hbitmap = HBITMAP::default();
    for attempt in 0..4 {
        match unsafe {
            factory.GetImage(
                SIZE {
                    cx: request_size,
                    cy: request_size,
                },
                SIIGBF_BIGGERSIZEOK | SIIGBF_ICONONLY,
            )
        } {
            Ok(bmp) => {
                hbitmap = bmp;
                break;
            }
            Err(e) if e.code().0 == E_PENDING_CODE && attempt < 3 => {
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(e) => {
                return Err(ShellWin32Error::win32("IShellItemImageFactory::GetImage", e));
            }
        }
    }

    if hbitmap.0.is_null() {
        return Err(ShellWin32Error::NotFound(format!(
            "IShellItemImageFactory returned null HBITMAP for {normalized}"
        )));
    }
    let _bmp_guard = OwnedHBitmap(hbitmap);
    let dc = OwnedScreenDc::acquire()?;
    let (width, height, bgra) = read_hbitmap_bgra(dc.0, hbitmap)?;
    let pixels = bgra_to_premultiplied_rgba(&bgra, None);
    Ok(IconRgba {
        width,
        height,
        pixels,
    })
}

pub(super) fn finalize_app_icon(raw: IconRgba, target_px: u32) -> IconRgba {
    let normalized_sq = normalize_icon_to_square(raw.width, raw.height, raw.pixels);
    downscale_icon_rgba_fast(normalized_sq, target_px.max(16))
}

/// Primary 4-tier High-DPI icon extractor for `.url`, `.lnk`, `.exe`, `.ico`, `.appref-ms`,
/// folders, or `shell:` URIs:
///
/// 1. **Tier 1 (`.url`)**: Parses `IconFile=` / `IconIndex=` (with `ExpandEnvironmentStringsW`),
///    decoding the largest `.ico` frame (`256x256` PNG preferred) or `PrivateExtractIconsW(256)`.
/// 2. **Tier 2 (`.lnk`)**: Reads `IShellLinkW::GetIconLocation` (expanded env vars, positive &
///    negative resource IDs) via `PrivateExtractIconsW(256)` / largest `.ico`, and penetrates
///    Squirrel/Electron `Update.exe --processStart <App.exe>` wrappers to newest `app-*\<App.exe>`
///    or sibling `app.ico`.
/// 3. **Tier 3 (Native PE)**: Extracts directly from `.exe`/`.dll` via
///    `PrivateExtractIconsW(..., 0, 256, 256, ...)` without `SHIL_JUMBO` stamp margins.
/// 4. **Tier 4 (ShellItem Fallback)**: Falls back to
///    `IShellItemImageFactory::GetImage(256, 256, SIIGBF_BIGGERSIZEOK | SIIGBF_ICONONLY)` (always
///    preserving `SIIGBF_ICONONLY`) and `SHGetFileInfoW`, normalizing once via
///    [`normalize_icon_to_square`].
pub fn extract_icon_from_path(path: &Path, size: u32) -> Result<IconRgba> {
    let _com = ComGuard::init_sta();
    let target_px = size.max(16);
    let raw_str = path.to_string_lossy();
    let expanded = if raw_str.contains('%') {
        expand_env_strings(&raw_str)
    } else {
        raw_str.into_owned()
    };
    let normalized = normalize_shell_parsing_path(Path::new(&expanded));
    let norm_path = Path::new(&normalized);
    let ext = norm_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    // Tier 1: `.url` shortcut dedicated extraction.
    if ext == "url"
        && let Some(raw) = extract_url_icon_raw(norm_path)
    {
        return Ok(finalize_app_icon(raw, target_px));
    }

    // Tier 2 + Tier 3: `.lnk` explicit IconLocation + Squirrel penetration + target PE extraction.
    if ext == "lnk"
        && let Some(raw) = extract_lnk_icon_raw(norm_path, target_px)
    {
        return Ok(finalize_app_icon(raw, target_px));
    }

    // Direct `.ico` / raster image file (largest frame / 256px PNG priority).
    if matches!(ext.as_str(), "ico" | "png" | "jpg" | "jpeg" | "bmp" | "webp")
        && let Some(icon) = try_decode_direct_image_icon(norm_path, target_px)
    {
        return Ok(icon);
    }

    // Tier 3: Native PE executable/library `PrivateExtractIconsW(..., 0, 256, 256, ...)` with
    // `SHGFI_SYSICONINDEX + SHIL_JUMBO` upgrade whenever PE embedded frames are `< 128x128`.
    if matches!(ext.as_str(), "exe" | "dll" | "cpl" | "scr" | "icl") {
        if let Some(alias) = resolve_app_exec_alias(norm_path) {
            if !alias.aumid.is_empty()
                && let Some(uwp) = extract_uwp_unplated_icon(&alias.aumid, target_px)
            {
                return Ok(uwp);
            }
            if let Some(raw) = extract_pe_or_jumbo_raw(&alias.exe_path, None) {
                return Ok(finalize_app_icon(raw, target_px));
            }
        }
        if let Some(raw) = extract_pe_or_jumbo_raw(norm_path, Some(&normalized)) {
            return Ok(finalize_app_icon(raw, target_px));
        }
    }

    // Tier 4: Fallback ShellItem (`IShellItemImageFactory::GetImage(256, 256)`) and native
    // `SHGetFileInfoW(SHGFI_SYSICONINDEX) + SHGetImageList(SHIL_JUMBO)` (0x04) for folders/files.
    let request_size = DEFAULT_ICON_SIZE.max(target_px) as i32;
    let shell_item_raw = extract_icon_from_shell_item_raw(&normalized, request_size)
        .ok()
        .filter(icon_has_visible_pixels);
    let need_jumbo = shell_item_raw
        .as_ref()
        .is_none_or(|raw| raw_icon_opaque_max_dim(raw) < 128);
    let jumbo_raw = if need_jumbo {
        extract_path_via_shil_jumbo_raw(&normalized)
    } else {
        None
    };
    if let Some(best_raw) = pick_higher_res_raw(shell_item_raw, jumbo_raw) {
        return Ok(finalize_app_icon(best_raw, target_px));
    }

    if let Some(wic_icon) = try_decode_direct_image_icon(norm_path, target_px) {
        return Ok(wic_icon);
    }
    Err(ShellWin32Error::NotFound(format!(
        "could not extract 256px icon via ShellItem or SHIL_JUMBO for {normalized}"
    )))
}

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

pub(super) fn parse_u32_after_marker(haystack: &str, marker: &str) -> Option<u32> {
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

pub(super) fn parse_manifest_square44_logo(manifest_xml: &str) -> Option<String> {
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

/// Fallback path: extracts a window's icon via `SendMessageTimeoutW(WM_GETICON)` (strictly
/// `SMTO_ABORTIFHUNG` with `<= 40 ms` timeout) and `InternalGetWindowIcon` /
/// `GetClassLongPtrW(GCLP_HICON / GCLP_HICONSM)`, converting it cleanly into premultiplied RGBA8.
///
/// Note: `HICON` handles returned by `WM_GETICON` / `GetClassLongPtrW` are owned by the target
/// window/class and are NOT destroyed, while `GetIconInfo`'s `hbmColor` and `hbmMask` bitmaps
/// ARE owned by the caller and freed via RAII `DeleteObject` guards.
pub fn extract_icon_from_hwnd(hwnd: isize) -> Result<IconRgba> {
    if hwnd == 0 {
        return Err(ShellWin32Error::NotFound("null HWND".into()));
    }
    let h = HWND(hwnd as *mut c_void);

    let mut raw_icon: usize = 0;
    for icon_kind in [ICON_BIG, ICON_SMALL2, ICON_SMALL] {
        let mut res: usize = 0;
        let ok = unsafe {
            SendMessageTimeoutW(
                h,
                WM_GETICON,
                WPARAM(icon_kind as usize),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                WM_GETICON_TIMEOUT_MS,
                Some(&mut res),
            )
        };
        if ok.0 == 0 {
            // Timed out, hung, or cross-IL blocked: stop sending further WM_GETICON messages
            // (capping worst-case wait at WM_GETICON_TIMEOUT_MS <= 40 ms) and fall through to
            // message-free InternalGetWindowIcon / GetClassLongPtrW.
            break;
        }
        if res != 0 {
            raw_icon = res;
            break;
        }
    }

    if raw_icon == 0
        && let Some(internal_get_window_icon) = internal_get_window_icon_fn()
    {
        // UIPI silently blocks `WM_GETICON` to elevated windows (e.g. `Argus-admin`, installers);
        // read the window icon directly from win32k the way the shell does.
        for icon_kind in [ICON_BIG, ICON_SMALL2] {
            let owned = unsafe { internal_get_window_icon(h, icon_kind) };
            if !owned.0.is_null() {
                let _guard = OwnedHIcon(owned);
                if let Ok(icon) = hicon_to_rgba(owned) {
                    return Ok(icon);
                }
            }
        }
    }
    if raw_icon == 0 {
        raw_icon = unsafe { GetClassLongPtrW(h, GCLP_HICON) };
    }
    if raw_icon == 0 {
        raw_icon = unsafe { GetClassLongPtrW(h, GCLP_HICONSM) };
    }
    if raw_icon == 0 {
        return Err(ShellWin32Error::NotFound(format!(
            "no HICON available for HWND {hwnd:#x}"
        )));
    }

    hicon_to_rgba(HICON(raw_icon as *mut c_void))
}

/// Converts a valid Win32 `HICON` handle into premultiplied RGBA8 pixels without
/// taking ownership of `hicon` (caller remains responsible for `DestroyIcon` if owned).
pub(crate) fn hicon_to_rgba(hicon: HICON) -> Result<IconRgba> {
    let icon_info = OwnedIconInfo::from_hicon(hicon)?;
    let dc = OwnedScreenDc::acquire()?;

    if !icon_info.color.0.0.is_null() {
        let (width, height, color_bgra) = read_hbitmap_bgra(dc.0, icon_info.color.0)?;
        let has_native_alpha = color_bgra.as_chunks::<4>().0.iter().any(|px| px[3] != 0);
        if !has_native_alpha {
            let dual_side = width.max(height).clamp(16, 256);
            if let Ok(dual_rgba) = hicon_to_rgba_dual_bg(hicon, dual_side) {
                return Ok(dual_rgba);
            }
        }
        let mask_bgra = if !icon_info.mask.0.0.is_null() {
            read_hbitmap_bgra(dc.0, icon_info.mask.0)
                .ok()
                .filter(|(mw, mh, _)| *mw == width && *mh == height)
                .map(|(_, _, data)| data)
        } else {
            None
        };
        let pixels = bgra_to_premultiplied_rgba(&color_bgra, mask_bgra.as_deref());
        return Ok(pad_rgba_to_square(width, height, pixels));
    }

    // Monochrome icon: hbmMask contains AND mask (top half) and XOR mask (bottom half).
    if !icon_info.mask.0.0.is_null() {
        let (width, full_height, mask_all) = read_hbitmap_bgra(dc.0, icon_info.mask.0)?;
        let height = (full_height / 2).max(1);
        let half_bytes = (width as usize) * (height as usize) * 4;
        if mask_all.len() >= half_bytes * 2 {
            let and_mask = &mask_all[..half_bytes];
            let xor_mask = &mask_all[half_bytes..half_bytes * 2];
            let mut pixels = Vec::with_capacity(half_bytes);
            for (&a_px, &x_px) in and_mask
                .as_chunks::<4>()
                .0
                .iter()
                .zip(xor_mask.as_chunks::<4>().0.iter())
            {
                let opaque = a_px[0] == 0;
                if opaque {
                    let v = x_px[0];
                    pixels.extend_from_slice(&[v, v, v, 255]);
                } else {
                    pixels.extend_from_slice(&[0, 0, 0, 0]);
                }
            }
            return Ok(pad_rgba_to_square(width, height, pixels));
        }
    }

    Err(ShellWin32Error::InvalidState(
        "HICON contained neither color nor mask bitmap".into(),
    ))
}

/// Returns `true` iff `icon` has valid dimensions/buffer length and at least one pixel whose
/// premultiplied alpha strictly exceeds `min_alpha`.
#[inline]
pub(crate) fn icon_has_visible_alpha_above(icon: &IconRgba, min_alpha: u8) -> bool {
    let expected = (icon.width as usize)
        .checked_mul(icon.height as usize)
        .and_then(|n| n.checked_mul(4));
    if icon.width == 0 || icon.height == 0 || expected != Some(icon.pixels.len()) {
        return false;
    }
    icon.pixels
        .as_chunks::<4>()
        .0
        .iter()
        .any(|px| px[3] > min_alpha)
}

/// 3-state real-time `HICON` decoder for Windows System Tray icons (`TRAYDATA.hIcon` /
/// `NOTIFYICONDATA.hIcon`):
///
/// 1. [`TrayIconFrame::InvalidOrMissing`]: `hicon == NULL`, or `GetIconInfo` / `DrawIconEx`
///    returns `FALSE` (invalid or destroyed handle).
/// 2. [`TrayIconFrame::Visible`]: `GetIconInfo` succeeds AND either 32bpp `hbmColor` carries
///    native pixels with `alpha > 4` or dual-backdrop `DrawIconEx(DI_NORMAL)` onto pure black
///    `(0,0,0)` + pure white `(255,255,255)` succeeds (`TRUE`) with at least one pixel `alpha > 4`.
/// 3. [`TrayIconFrame::IntentionalBlank`]: `hicon != NULL` AND `GetIconInfo` + dual-backdrop
///    `DrawIconEx(DI_NORMAL)` both succeed (`TRUE`), yet all decoded pixels have `alpha <= 4`
///    (e.g. WeChat / QQ / Feishu unread blink-off frame).
///
/// All GDI objects (`hbmColor`, `hbmMask`, `HDC`, `HBITMAP`) are immediately freed via RAII guards
/// before returning. Never applies AppsLauncher white squircle plates.
pub(crate) fn decode_hicon_3state(hicon: HICON, target_px: u32) -> crate::tray::TrayIconFrame {
    use crate::tray::{TRAY_ICON_VISIBLE_ALPHA_THRESHOLD, TrayIconFrame};

    if hicon.0.is_null() {
        return TrayIconFrame::InvalidOrMissing;
    }

    // Validate handle via `GetIconInfo`; RAII `OwnedIconInfo` frees `hbmColor` & `hbmMask` on drop.
    let Ok(icon_info) = OwnedIconInfo::from_hicon(hicon) else {
        return TrayIconFrame::InvalidOrMissing;
    };
    let clamped_px = target_px.clamp(16, 256);

    // Fast path: 32bpp ARGB `hbmColor` carrying native visible alpha (`> 4`).
    if !icon_info.color.0.0.is_null()
        && let Ok(dc) = OwnedScreenDc::acquire()
        && let Ok((width, height, color_bgra)) = read_hbitmap_bgra(dc.0, icon_info.color.0)
    {
        let has_native_visible_alpha = color_bgra
            .as_chunks::<4>()
            .0
            .iter()
            .any(|px| px[3] > TRAY_ICON_VISIBLE_ALPHA_THRESHOLD);
        if has_native_visible_alpha {
            let mask_bgra = if !icon_info.mask.0.0.is_null() {
                read_hbitmap_bgra(dc.0, icon_info.mask.0)
                    .ok()
                    .filter(|(mw, mh, _)| *mw == width && *mh == height)
                    .map(|(_, _, data)| data)
            } else {
                None
            };
            let pixels = bgra_to_premultiplied_rgba(&color_bgra, mask_bgra.as_deref());
            let icon = pad_rgba_to_square(width, height, pixels);
            if icon_has_visible_alpha_above(&icon, TRAY_ICON_VISIBLE_ALPHA_THRESHOLD) {
                let scaled = crate::tray::downscale_icon_rgba(icon, clamped_px);
                if icon_has_visible_alpha_above(&scaled, TRAY_ICON_VISIBLE_ALPHA_THRESHOLD) {
                    return TrayIconFrame::Visible(scaled);
                }
            }
        }
    }

    // Dual-backdrop `DrawIconEx(DI_NORMAL)` onto pure black `(0,0,0)` & pure white `(255,255,255)`:
    // recovers legacy XOR/AND masked icons AND authoritatively proves `IntentionalBlank` when both
    // GDI draws return `TRUE` yet every pixel stays transparent (`alpha <= 4`).
    match hicon_to_rgba_dual_bg(hicon, clamped_px) {
        Ok(dual_rgba) => {
            if icon_has_visible_alpha_above(&dual_rgba, TRAY_ICON_VISIBLE_ALPHA_THRESHOLD) {
                TrayIconFrame::Visible(dual_rgba)
            } else {
                TrayIconFrame::IntentionalBlank
            }
        }
        Err(_) => TrayIconFrame::InvalidOrMissing,
    }
}

/// Extracts a raw, **unplated** (zero AppsLauncher white squircle plate) static fallback icon for
/// Stage C tray recovery (`TrayIconFrame::InvalidOrMissing` when `!slot.has_ever_had_visible_icon`):
///
/// 1. `extract_icon_from_hwnd(owner_hwnd)` (`WM_GETICON` -> `InternalGetWindowIcon` ->
///    `GetClassLongPtrW(GCLP_HICON / GCLP_HICONSM)`),
/// 2. Raw PE / `SHGetFileInfoW` / `IShellItemImageFactory` extraction from `exe_path`.
pub(crate) fn extract_tray_stage_c_fallback_icon(
    owner_hwnd: isize,
    exe_path: Option<&Path>,
    target_px: u32,
) -> Option<IconRgba> {
    use crate::tray::TRAY_ICON_VISIBLE_ALPHA_THRESHOLD;

    let clamped_px = target_px.clamp(16, 256);
    if owner_hwnd != 0
        && let Ok(icon) = extract_icon_from_hwnd(owner_hwnd)
        && icon_has_visible_alpha_above(&icon, TRAY_ICON_VISIBLE_ALPHA_THRESHOLD)
    {
        let scaled = crate::tray::downscale_icon_rgba(icon.pad_to_square(), clamped_px);
        if icon_has_visible_alpha_above(&scaled, TRAY_ICON_VISIBLE_ALPHA_THRESHOLD) {
            return Some(scaled);
        }
    }

    let path = exe_path.filter(|p| !p.as_os_str().is_empty())?;
    let raw_str = path.to_string_lossy();
    let expanded = if raw_str.contains('%') {
        expand_env_strings(&raw_str)
    } else {
        raw_str.into_owned()
    };
    let normalized = normalize_shell_parsing_path(Path::new(&expanded));
    if normalized.is_empty() {
        return None;
    }
    let norm_path = Path::new(&normalized);
    let ext = norm_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    let extract_px = clamped_px.max(32);
    let raw_opt = if matches!(ext.as_str(), "exe" | "dll" | "cpl" | "scr" | "icl") {
        resolve_app_exec_alias(norm_path)
            .filter(|alias| alias.exe_path.exists())
            .and_then(|alias| extract_pe_icon_raw(&alias.exe_path, 0, extract_px))
            .or_else(|| {
                norm_path
                    .exists()
                    .then(|| extract_pe_icon_raw(norm_path, 0, extract_px))
                    .flatten()
            })
            .or_else(|| extract_path_via_shil_jumbo_raw(&normalized))
    } else {
        extract_path_via_shil_jumbo_raw(&normalized)
    }
    .or_else(|| {
        let _com = ComGuard::init_sta();
        extract_icon_from_shell_item_raw(&normalized, extract_px as i32).ok()
    });

    raw_opt.and_then(|raw| {
        if !icon_has_visible_alpha_above(&raw, TRAY_ICON_VISIBLE_ALPHA_THRESHOLD) {
            return None;
        }
        let scaled = crate::tray::downscale_icon_rgba(raw.pad_to_square(), clamped_px);
        icon_has_visible_alpha_above(&scaled, TRAY_ICON_VISIBLE_ALPHA_THRESHOLD).then_some(scaled)
    })
}

/// Lossless 3-state decode chain for one-shot diagnostic tray enumeration (`--list-tray`):
///
/// 1. **Phases A & B** — [`decode_hicon_3state`]: `Visible(icon)` returns `Some(icon)`;
///    `IntentionalBlank` returns `None` immediately (**never** falling back to Stage C `.exe`).
/// 2. **Phase C** — `InvalidOrMissing` ONLY: calls [`extract_tray_stage_c_fallback_icon`]
///    (unplated, zero AppsLauncher white squircle plates).
pub(crate) fn decode_hicon_with_fallback(
    hicon: HICON,
    owner_hwnd: isize,
    exe_path: Option<&Path>,
    target_px: u32,
) -> Option<IconRgba> {
    match decode_hicon_3state(hicon, target_px) {
        crate::tray::TrayIconFrame::Visible(icon) => Some(icon),
        crate::tray::TrayIconFrame::IntentionalBlank => None,
        crate::tray::TrayIconFrame::InvalidOrMissing => {
            extract_tray_stage_c_fallback_icon(owner_hwnd, exe_path, target_px)
        }
    }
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

/// Extracts the icon Explorer itself shows for an AppUserModelID by binding
/// `shell:AppsFolder\<aumid>` (Start menu / taskbar identity) through `IShellItemImageFactory`.
/// Works for packaged apps and for desktop apps whose Start-menu shortcut carries an explicit
/// `System.AppUserModel.ID` (Tauri / Electron / WinUI apps), even when the process is elevated.
pub fn extract_icon_from_apps_folder(aumid: &str, size: u32) -> Result<IconRgba> {
    if !looks_like_aumid(aumid) {
        return Err(ShellWin32Error::NotFound(format!("'{aumid}' is not an AUMID")));
    }
    let uri = format!(r"shell:AppsFolder\{}", aumid.trim());
    extract_icon_from_path(Path::new(&uri), size)
}

/// Extracts the best Explorer-faithful icon for an indexed application shortcut (`.lnk`, `.url`,
/// `.exe`, or `shell:AppsFolder\...`) used by Apps Launcher and Spotlight.
///
/// - For `.lnk` shortcuts, tries `launch_path` (the `.lnk` itself) FIRST via
///   `IShellItemImageFactory` so Explorer honors custom `IconLocation` + `icon_index`, `%ENV%`
///   expansion, MSI advertised shortcuts, and UWP targets, then falls back to `icon_path`.
/// - For `.url` / other entries, tries `icon_path` FIRST (preserving Steam `.url` `IconFile=*.ico`)
///   then falls back to `launch_path`.
/// - Automatically resolves `WindowsApps` `AppExecLink` execution aliases to UWP unplated assets.
pub fn extract_icon_for_shortcut(
    icon_path: Option<&Path>,
    launch_path: Option<&Path>,
    size: u32,
) -> Result<IconRgba> {
    let try_one = |p: &Path| -> Option<IconRgba> {
        if let Some(alias) = resolve_app_exec_alias(p) {
            if !alias.aumid.is_empty()
                && let Some(uwp) = extract_uwp_unplated_icon(&alias.aumid, size)
            {
                return Some(uwp);
            }
            if let Ok(ic) = extract_icon_from_path(&alias.exe_path, size) {
                return Some(ic);
            }
        }
        extract_icon_from_path(p, size).ok()
    };

    let icon_is_distinct_override = icon_path.is_some_and(|ip| {
        launch_path.is_none_or(|lp| !paths_match_ascii_ci(ip, lp))
            && ip.exists()
            && ip
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| {
                    e.eq_ignore_ascii_case("ico")
                        || e.eq_ignore_ascii_case("png")
                        || e.eq_ignore_ascii_case("lnk")
                        || e.eq_ignore_ascii_case("url")
                })
    });

    let launch_is_shortcut = launch_path
        .and_then(|p| p.extension())
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("lnk") || e.eq_ignore_ascii_case("url"));

    // Prefer an explicit distinct custom icon override (`.ico`/`.lnk`/`.url`) when provided,
    // otherwise try `.lnk`/`.url` `launch_path` first so the 4-tier extractor honors `IconLocation`
    // + `IconIndex` (positive/negative resource IDs), `ExpandEnvironmentStringsW`, `.ico` 256px PNG
    // frame decoding, and Squirrel `Update.exe` penetration.
    let ordered: [Option<&Path>; 2] = if icon_is_distinct_override {
        [icon_path, launch_path]
    } else if launch_is_shortcut {
        [launch_path, icon_path]
    } else {
        [icon_path, launch_path]
    };

    let mut tried_first: Option<&Path> = None;
    for cand in ordered.into_iter().flatten() {
        if tried_first == Some(cand) {
            continue;
        }
        tried_first = Some(cand);
        if let Some(icon) = try_one(cand) {
            return Ok(icon);
        }
    }

    Err(ShellWin32Error::NotFound(
        "could not extract shortcut icon from icon_path or launch_path".into(),
    ))
}

#[inline]
fn strip_ascii_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    debug_assert!(prefix.is_ascii());
    s.get(..prefix.len())
        .filter(|head| head.eq_ignore_ascii_case(prefix))
        .map(|_| &s[prefix.len()..])
}

/// Extracts the best available High-DPI (`256x256`) icon for a [`DockAppEntry`], enforcing:
/// 1. Explicit `app_id` / window `PKEY_AppUserModel_ID` (`SHGetPropertyStoreForWindow`) UWP/MSIX
///    `altform-unplated` MRT assets & `shell:AppsFolder\<AUMID>`
/// 2. `launch_path` (AppsLauncher-matched `.lnk` / `.url` / `.ico` or pinned shortcut)
/// 3. `exe_path` via `PrivateExtractIconsW(256)` -> `SHGFI_SYSICONINDEX + SHIL_JUMBO` (`0x04`)
/// 4. Live window `HICON` fallback (`WM_GETICON` / `InternalGetWindowIcon` / `GetClassLongPtrW`)
///    strictly as a last resort when no disk/AUMID/EXE icon resource exists.
pub fn extract_icon_for_app(entry: &DockAppEntry, size: u32) -> Result<IconRgba> {
    if entry.app_id.contains('!')
        && let Some(uwp_icon) = extract_uwp_unplated_icon(&entry.app_id, size)
    {
        return Ok(uwp_icon);
    }
    let window_aumid = entry.hwnds.iter().find_map(|&raw_hwnd| {
        if raw_hwnd == 0 {
            None
        } else {
            crate::window_tracker::query_window_aumid(HWND(raw_hwnd as *mut c_void))
        }
    });
    if let Some(ref aumid) = window_aumid
        && aumid.contains('!')
        && let Some(uwp_icon) = extract_uwp_unplated_icon(aumid, size)
    {
        return Ok(uwp_icon);
    }
    if let Some(exe) = &entry.exe_path
        && let Some(alias) = resolve_app_exec_alias(exe)
    {
        if !alias.aumid.is_empty()
            && let Some(uwp_icon) = extract_uwp_unplated_icon(&alias.aumid, size)
        {
            return Ok(uwp_icon);
        }
        if let Ok(icon) = extract_icon_from_path(&alias.exe_path, size) {
            return Ok(icon);
        }
    }
    if let Some(launch) = &entry.launch_path {
        let lp_str = launch.to_string_lossy();
        let trimmed = lp_str.trim();
        if let Some(aumid) = strip_ascii_prefix_ci(trimmed, r"shell:appsfolder\")
            && !aumid.is_empty()
            && let Some(uwp_icon) = extract_uwp_unplated_icon(aumid, size)
        {
            return Ok(uwp_icon);
        }
        if let Ok(icon) = extract_icon_from_path(launch, size) {
            return Ok(icon);
        }
    }
    if let Some(exe) = &entry.exe_path
        && entry.launch_path.as_deref() != Some(exe.as_path())
        && let Ok(icon) = extract_icon_from_path(exe, size)
    {
        return Ok(icon);
    }
    if let Some(ref aumid) = window_aumid
        && let Ok(icon) = extract_icon_from_apps_folder(aumid, size)
    {
        return Ok(icon);
    }
    if let Ok(icon) = extract_icon_from_apps_folder(&entry.app_id, size) {
        return Ok(icon);
    }
    for &hwnd in &entry.hwnds {
        if let Ok(icon) = extract_icon_from_hwnd(hwnd) {
            return Ok(finalize_app_icon(icon, size));
        }
    }
    Err(ShellWin32Error::NotFound(format!(
        "could not extract icon for '{}'",
        entry.title
    )))
}


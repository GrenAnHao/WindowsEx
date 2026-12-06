use std::ffi::c_void;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::core::{HSTRING, Interface};

use crate::{
    ComGuard, DockAppEntry, PKEY_APP_USER_MODEL_ID, Result, ShellWin32Error, utf16_slice_to_string,
};

use super::super::normalize::{DEFAULT_ICON_SIZE, IconRgba};
use super::hwnd_and_tray::extract_icon_from_hwnd;
use super::path_and_url::{
    expand_env_strings, normalize_shell_parsing_path, parse_url_icon_location,
    paths_match_ascii_ci, strip_ascii_prefix_ci,
};
use super::uwp_and_alias::{
    extract_uwp_unplated_icon, extract_uwp_unplated_icon_raw, looks_like_aumid,
    resolve_app_exec_alias,
};
use super::wic_and_pe::{
    extract_icon_from_shell_item_raw, extract_icon_source_raw, extract_path_via_shil_jumbo_raw,
    extract_pe_icon_raw, extract_pe_or_jumbo_raw, finalize_app_icon, icon_has_visible_pixels,
    pick_higher_res_raw, raw_icon_opaque_max_dim, try_decode_direct_image_icon,
};

pub(in crate::icons) fn parse_squirrel_app_version_key(dir_name: &str) -> Option<(Vec<u64>, String)> {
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

/// Tier 1: Dedicated `.url` icon extractor (`IconFile=` + `IconIndex=` with
/// `ExpandEnvironmentStringsW`, largest-frame `.ico` / 256px PNG priority, or
/// `PrivateExtractIconsW(..., 256, 256, ...)` for `.exe`/`.dll`).
fn extract_url_icon_raw(url_path: &Path) -> Option<IconRgba> {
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
fn extract_lnk_icon_raw(lnk_path: &Path, target_px: u32) -> Option<IconRgba> {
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
///    [`super::super::normalize::normalize_icon_to_square`].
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

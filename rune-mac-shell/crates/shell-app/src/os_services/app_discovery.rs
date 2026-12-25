//! Stage 5 UWP/MSIX application discovery, high-DPI logo decoding, 3-tier catalog deduplication,
//! and native `IApplicationActivationManager::ActivateApplication` launching.
//!
//! # Threading Contract
//! - All WinRT calls (`PackageManager`, `GetAppListEntriesAsync`, `GetLogo`, `OpenReadAsync`,
//!   `BitmapDecoder`) execute strictly inside the OS MTA thread pool (`thread_pool::submit_mta` /
//!   `for_each_mta` / `run_mta_blocking`) — never on the UI/STA thread.
//! - Cold-start discovery returns pure metadata (`logo_rgba: None`) so startup never stalls on
//!   decoding 100+ PNG logos; callers hydrate logos on-demand or in parallel via
//!   [`extract_uwp_logo_rgba`] / [`hydrate_uwp_logos_parallel`].

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use shell_win32::icons::{
    DOCK_ICON_SIZE, IconRgba, apply_squircle_tile_bleed, normalize_icon_to_square,
};
use windows::ApplicationModel::Core::AppListEntry;
use windows::ApplicationModel::Package;
use windows::Foundation::Size;
use windows::Graphics::Imaging::{
    BitmapAlphaMode, BitmapDecoder, BitmapInterpolationMode, BitmapPixelFormat, BitmapTransform,
    ColorManagementMode, ExifOrientationMode,
};
use windows::Management::Deployment::PackageManager;
use windows::Storage::Streams::{IRandomAccessStream, IRandomAccessStreamWithContentType};
use windows::Win32::System::Com::{CLSCTX_LOCAL_SERVER, CoCreateInstance};
use windows::Win32::UI::Shell::{
    AO_NONE, ApplicationActivationManager, IApplicationActivationManager,
};
use windows::core::{HSTRING, Interface, PCWSTR};

use super::AppLaunchEntry;
use super::thread_pool::{MtaComGuard, for_each_mut_mta, run_mta_blocking, submit_mta};

/// Target logical size requested from `AppDisplayInfo::GetLogo`.
const UWP_LOGO_REQUEST_SIZE: f32 = 256.0;

/// Decoded premultiplied RGBA8 logo tuple `(width, height, pixels)`.
pub type DecodedRgbaLogo = (u32, u32, Vec<u8>);

/// Optional completion callback for [`activate_application_async`].
pub type ActivationCallback = Box<dyn FnOnce(Result<u32, String>) + Send>;

/// Win32 shortcut / executable candidate fed into [`deduplicate_app_catalog`] alongside UWP/MSIX
/// apps discovered by [`discover_uwp_apps_async`] / [`discover_uwp_apps_blocking`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CatalogCandidate {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub launch_path: Option<PathBuf>,
    /// Resolved executable path (e.g., `.lnk` target or Desktop `.exe`), if available.
    pub target_exe: Option<PathBuf>,
    /// Optional launch arguments (e.g., `--app-id=...` for Chromium/Edge web apps).
    pub arguments: Option<String>,
    /// Explicit or resolved Application User Model ID (`PKEY_AppUserModel_ID` / `AppExecLink`).
    pub aumid: Option<String>,
    /// Optional custom icon path (e.g., Desktop `.lnk` custom icon override).
    pub icon_path: Option<PathBuf>,
    /// `true` when sourced from User/Public Desktop (takes title & custom-icon precedence).
    pub is_desktop_source: bool,
}

/// Unified application catalog item emitted by [`deduplicate_app_catalog`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MergedAppEntry {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub launch_path: Option<PathBuf>,
    pub target_exe: Option<PathBuf>,
    pub arguments: Option<String>,
    pub aumid: Option<String>,
    pub install_dir: Option<PathBuf>,
    pub icon_path: Option<PathBuf>,
    pub is_desktop_source: bool,
    pub is_packaged_uwp: bool,
    pub logo_rgba: Option<(u32, u32, Vec<u8>)>,
}

/// Decodes an open WinRT [`IRandomAccessStreamWithContentType`] into premultiplied RGBA8 via
/// `Windows::Graphics::Imaging::BitmapDecoder` (100% MTA-safe, supports PNG/JPEG/BMP/WebP/ICO).
///
/// When `max_dim` is `Some(limit)`, scales down images whose larger dimension exceeds `limit`
/// while preserving exact aspect ratio.
pub(crate) fn decode_winrt_stream_to_rgba(
    stream: &IRandomAccessStreamWithContentType,
    max_dim: Option<u32>,
) -> Option<IconRgba> {
    let ras: IRandomAccessStream = stream.cast().ok()?;
    let decoder = BitmapDecoder::CreateAsync(&ras).ok()?.join().ok()?;
    let src_w = decoder.PixelWidth().ok()?;
    let src_h = decoder.PixelHeight().ok()?;
    if src_w == 0 || src_h == 0 || src_w > 4096 || src_h > 4096 {
        return None;
    }

    let transform = BitmapTransform::new().ok()?;
    let (out_w, out_h) = if let Some(limit) = max_dim
        && limit > 0
        && src_w.max(src_h) > limit
    {
        let scale = limit as f32 / src_w.max(src_h) as f32;
        let w = ((src_w as f32 * scale).round() as u32).clamp(1, limit);
        let h = ((src_h as f32 * scale).round() as u32).clamp(1, limit);
        let _ = transform.SetScaledWidth(w);
        let _ = transform.SetScaledHeight(h);
        let _ = transform.SetInterpolationMode(BitmapInterpolationMode::Fant);
        (w, h)
    } else {
        (src_w, src_h)
    };

    let provider = decoder
        .GetPixelDataTransformedAsync(
            BitmapPixelFormat::Rgba8,
            BitmapAlphaMode::Premultiplied,
            &transform,
            ExifOrientationMode::IgnoreExifOrientation,
            ColorManagementMode::ColorManageToSRgb,
        )
        .ok()?
        .join()
        .ok()?;

    let raw = provider.DetachPixelData().ok()?;
    let pixels = raw.as_slice().to_vec();
    let expected = (out_w as usize)
        .checked_mul(out_h as usize)
        .and_then(|n| n.checked_mul(4))?;
    if pixels.len() != expected {
        return None;
    }
    Some(IconRgba {
        width: out_w,
        height: out_h,
        pixels,
    })
}

/// Checks whether a WinRT `Package` is a non-launchable framework, resource, optional, or stub
/// package that should be skipped during user app discovery.
fn should_skip_package(package: &Package) -> bool {
    package.IsFramework().unwrap_or(false)
        || package.IsResourcePackage().unwrap_or(false)
        || package.IsOptional().unwrap_or(false)
        || package.IsStub().unwrap_or(false)
}

/// Enumerates all launchable UWP/MSIX app entries for the current user.
///
/// **Must be called on an MTA thread** (use [`discover_uwp_apps_async`] or
/// [`discover_uwp_apps_blocking`] from external callers).
fn discover_uwp_apps_on_mta() -> Vec<AppLaunchEntry> {
    let Ok(pm) = PackageManager::new() else {
        return Vec::new();
    };
    let Ok(packages) = pm.FindPackagesByUserSecurityId(&HSTRING::new()) else {
        return Vec::new();
    };

    let mut seen_aumids: HashSet<String> = HashSet::new();
    let mut out: Vec<AppLaunchEntry> = Vec::new();

    for package in packages {
        if should_skip_package(&package) {
            continue;
        }
        let Ok(entries_op) = package.GetAppListEntriesAsync() else {
            continue;
        };
        let Ok(entries) = entries_op.join() else {
            continue;
        };
        let count = entries.Size().unwrap_or(0);
        if count == 0 {
            continue;
        }

        let package_family_name = package
            .Id()
            .and_then(|id| id.FamilyName())
            .map(|s| s.to_string())
            .unwrap_or_default();
        let install_dir = package
            .InstalledPath()
            .ok()
            .map(|s| s.to_string())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);

        for idx in 0..count {
            let Ok(entry) = entries.GetAt(idx) else {
                continue;
            };
            let Ok(aumid_h) = entry.AppUserModelId() else {
                continue;
            };
            let aumid = aumid_h.to_string().trim().to_string();
            if aumid.is_empty() {
                continue;
            }
            let aumid_key = aumid.to_ascii_lowercase();
            if !seen_aumids.insert(aumid_key) {
                continue;
            }

            let display_info = entry.DisplayInfo().ok();
            let display_name = display_info
                .as_ref()
                .and_then(|d| d.DisplayName().ok())
                .map(|s| s.to_string())
                .unwrap_or_default()
                .trim()
                .to_string();
            if display_name.is_empty() {
                continue;
            }
            let description = display_info
                .as_ref()
                .and_then(|d| d.Description().ok())
                .map(|s| s.to_string())
                .unwrap_or_default()
                .trim()
                .to_string();

            out.push(AppLaunchEntry {
                shell_launch_path: PathBuf::from(format!(r"shell:AppsFolder\{aumid}")),
                aumid,
                display_name,
                description,
                package_family_name: package_family_name.clone(),
                install_dir: install_dir.clone(),
                logo_rgba: None,
            });
        }
    }

    out.sort_by(|a, b| {
        a.display_name
            .to_ascii_lowercase()
            .cmp(&b.display_name.to_ascii_lowercase())
            .then_with(|| a.aumid.to_ascii_lowercase().cmp(&b.aumid.to_ascii_lowercase()))
    });
    out
}

/// Discovers installed UWP/MSIX applications asynchronously on the OS MTA thread pool without
/// blocking cold startup.
pub fn discover_uwp_apps_async(on_ready: impl FnOnce(Vec<AppLaunchEntry>) + Send + 'static) {
    submit_mta(move || {
        let apps = discover_uwp_apps_on_mta();
        on_ready(apps);
    });
}

/// Discovers installed UWP/MSIX applications via a clean MTA worker thread and returns the metadata
/// snapshot. Do not invoke directly on the interactive UI thread.
pub fn discover_uwp_apps_blocking() -> Vec<AppLaunchEntry> {
    run_mta_blocking(discover_uwp_apps_on_mta).unwrap_or_default()
}

/// Extracts and normalizes a straight-alpha RGBA icon directly from a WinRT [`AppDisplayInfo`]
/// on the caller's current MTA thread (reusing `BitmapDecoder` + `normalize_icon_to_square`
/// without forcing a squircle plate so Notification Center icons stay crisp and true-to-app).
pub(crate) fn extract_app_display_logo_straight_rgba_on_mta(
    display_info: &windows::ApplicationModel::AppDisplayInfo,
    out_px: u32,
) -> Option<(u32, u32, Vec<u8>)> {
    let target = out_px.clamp(16, 128);
    let stream_ref = display_info
        .GetLogo(Size {
            Width: target as f32,
            Height: target as f32,
        })
        .ok()?;
    let stream = stream_ref.OpenReadAsync().ok()?.join().ok()?;
    let decoded = decode_winrt_stream_to_rgba(&stream, Some(target));
    let _ = stream.Close();
    let raw_icon = decoded?;
    let normalized = normalize_icon_to_square(raw_icon.width, raw_icon.height, raw_icon.pixels);
    let straight = normalized.to_straight_rgba();
    Some((normalized.width, normalized.height, straight))
}

/// Extracts and normalizes a `256x256` squircle logo from a live WinRT [`AppListEntry`] on MTA.
pub fn extract_uwp_logo_from_entry(entry: &AppListEntry, out_px: u32) -> Option<(u32, u32, Vec<u8>)> {
    let display_info = entry.DisplayInfo().ok()?;
    let stream_ref = display_info
        .GetLogo(Size {
            Width: UWP_LOGO_REQUEST_SIZE,
            Height: UWP_LOGO_REQUEST_SIZE,
        })
        .ok()?;
    let stream = stream_ref.OpenReadAsync().ok()?.join().ok()?;
    let decoded = decode_winrt_stream_to_rgba(&stream, None);
    let _ = stream.Close();
    let raw_icon = decoded?;
    let normalized = normalize_icon_to_square(raw_icon.width, raw_icon.height, raw_icon.pixels);
    let tiled = apply_squircle_tile_bleed(&normalized, out_px.max(16));
    Some((tiled.width, tiled.height, tiled.pixels))
}

fn extract_uwp_logo_by_aumid_on_mta(aumid: &str, out_px: u32) -> Option<(u32, u32, Vec<u8>)> {
    let clean = strip_aumid_prefix(aumid)?;
    let pm = PackageManager::new().ok()?;

    // Fast path: narrow directly to the owning package family before `'!'`.
    if let Some((family, _)) = clean.split_once('!')
        && !family.is_empty()
        && let Ok(pkgs) = pm
            .FindPackagesByUserSecurityIdPackageFamilyName(&HSTRING::new(), &HSTRING::from(family))
    {
        for pkg in pkgs {
            if should_skip_package(&pkg) {
                continue;
            }
            if let Ok(entries_op) = pkg.GetAppListEntriesAsync()
                && let Ok(entries) = entries_op.join()
            {
                let count = entries.Size().unwrap_or(0);
                for idx in 0..count {
                    if let Ok(entry) = entries.GetAt(idx)
                        && let Ok(id) = entry.AppUserModelId()
                        && id.to_string().eq_ignore_ascii_case(clean)
                    {
                        return extract_uwp_logo_from_entry(&entry, out_px);
                    }
                }
            }
        }
    }

    // Fallback scan across current-user packages when AUMID does not match family prefix.
    let packages = pm.FindPackagesByUserSecurityId(&HSTRING::new()).ok()?;
    for pkg in packages {
        if should_skip_package(&pkg) {
            continue;
        }
        let Ok(entries_op) = pkg.GetAppListEntriesAsync() else {
            continue;
        };
        let Ok(entries) = entries_op.join() else {
            continue;
        };
        let count = entries.Size().unwrap_or(0);
        for idx in 0..count {
            if let Ok(entry) = entries.GetAt(idx)
                && let Ok(id) = entry.AppUserModelId()
                && id.to_string().eq_ignore_ascii_case(clean)
            {
                return extract_uwp_logo_from_entry(&entry, out_px);
            }
        }
    }
    None
}

/// Extracts a normalized squircle premultiplied RGBA icon for `aumid` directly on the caller's
/// **current MTA thread** (entering `MtaComGuard` defensively, without spawning a nested pool
/// task). Intended for workers already executing inside `thread_pool::submit_mta`.
pub fn extract_uwp_logo_on_mta(aumid: &str, out_px: u32) -> Option<(u32, u32, Vec<u8>)> {
    let _com = super::thread_pool::MtaComGuard::enter();
    extract_uwp_logo_by_aumid_on_mta(aumid, out_px)
}

/// Extracts a high-DPI (`256x256`) normalized macOS-squircle RGBA icon for `aumid` via WinRT
/// `AppDisplayInfo::GetLogo` + `BitmapDecoder` + `normalize_icon_to_square` +
/// `apply_squircle_tile`, executed strictly on the MTA thread pool.
pub fn extract_uwp_logo_rgba(aumid: &str) -> Option<(u32, u32, Vec<u8>)> {
    extract_uwp_logo_rgba_sized(aumid, DOCK_ICON_SIZE)
}

/// Extracts a normalized squircle RGBA icon for `aumid` at custom output pixel size `out_px`.
pub fn extract_uwp_logo_rgba_sized(aumid: &str, out_px: u32) -> Option<(u32, u32, Vec<u8>)> {
    let owned = aumid.trim().to_string();
    if owned.is_empty() {
        return None;
    }
    run_mta_blocking(move || extract_uwp_logo_by_aumid_on_mta(&owned, out_px)).flatten()
}

/// Decodes UWP logos in parallel across the Windows MTA thread pool (`for_each_mut_mta`), keeping
/// cold-start catalog discovery decoupled from on-demand icon hydration.
pub fn hydrate_uwp_logos_parallel(
    aumids: &[String],
    out_px: u32,
) -> Vec<(String, Option<DecodedRgbaLogo>)> {
    let mut results: Vec<(String, Option<DecodedRgbaLogo>)> = aumids
        .iter()
        .map(|id| (id.clone(), None))
        .collect();
    for_each_mut_mta(&mut results, |slot| {
        slot.1 = extract_uwp_logo_by_aumid_on_mta(&slot.0, out_px);
    });
    results
}

// ---------------------------------------------------------------------------
// Native UWP / Packaged App Activation
// ---------------------------------------------------------------------------

/// Launches a packaged or registered application by `aumid` via
/// `IApplicationActivationManager::ActivateApplication` (`CLSCTX_LOCAL_SERVER`, `AO_NONE`),
/// optionally passing Toast/protocol activation `arguments`, returning the activated process ID.
///
/// Accepts raw AUMIDs (`Microsoft.WindowsTerminal_8wekyb3d8bbwe!App`), `aumid:<id>`, or
/// `shell:AppsFolder\<id>` strings.
static PACKAGE_FAMILY_AUMID_CACHE: OnceLock<Mutex<HashMap<String, Vec<String>>>> = OnceLock::new();

fn lookup_package_family_aumids_on_mta(family: &str) -> Vec<String> {
    let _com = MtaComGuard::enter();
    let Ok(pm) = PackageManager::new() else { return Vec::new() };
    let Ok(pkgs) = pm.FindPackagesByUserSecurityIdPackageFamilyName(&HSTRING::new(), &HSTRING::from(family)) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for pkg in pkgs {
        if should_skip_package(&pkg) { continue; }
        let Ok(op) = pkg.GetAppListEntriesAsync() else { continue };
        let Ok(entries) = op.join() else { continue };
        for idx in 0..entries.Size().unwrap_or(0) {
            if let Ok(entry) = entries.GetAt(idx)
                && let Ok(id) = entry.AppUserModelId()
            {
                let s = id.to_string().trim().to_string();
                if !s.is_empty() && !out.iter().any(|e: &String| e.eq_ignore_ascii_case(&s)) {
                    out.push(s);
                }
            }
        }
    }
    out
}

/// Resolves the canonical manifest-case AUMID for a packaged MSIX/UWP `package_family`
/// via WinRT `PackageManager` (cached in memory across calls).
pub fn resolve_uwp_aumid_for_package_family(
    package_family: &str,
    hint: Option<&str>,
) -> Option<String> {
    let family = package_family.trim();
    if family.is_empty() { return None; }
    let key = family.to_ascii_lowercase();
    let cached = PACKAGE_FAMILY_AUMID_CACHE
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_key_value(&key)
        .map(|(_, v)| v.clone());
    let candidates = match cached {
        Some(v) => v,
        None => {
            let owned = family.to_string();
            let found = run_mta_blocking(move || lookup_package_family_aumids_on_mta(&owned)).unwrap_or_default();
            if !found.is_empty() {
                PACKAGE_FAMILY_AUMID_CACHE
                    .get_or_init(|| Mutex::new(HashMap::new()))
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(key, found.clone());
            }
            found
        }
    };
    if let Some(clean_hint) = hint.and_then(strip_aumid_prefix) {
        if clean_hint.contains('!') {
            if let Some(exact) = candidates.iter().find(|c| c.eq_ignore_ascii_case(clean_hint)) {
                return Some(exact.clone());
            }
        } else if let Some(stem_hit) = candidates.iter().find(|c| {
            c.split_once('!').is_some_and(|(_, app)| app.eq_ignore_ascii_case(clean_hint))
        }) {
            return Some(stem_hit.clone());
        }
    }
    candidates.into_iter().next()
}

pub fn activate_application_with_args(aumid: &str, arguments: Option<&str>) -> Result<u32, String> {
    let clean = strip_aumid_prefix(aumid)
        .ok_or_else(|| "activate_application requires a non-empty AUMID".to_string())?;
    let canonical = if shell_win32::is_packaged_msix_aumid(clean)
        && let Some(family) = shell_win32::extract_msix_package_family_name(clean)
    {
        resolve_uwp_aumid_for_package_family(&family, Some(clean)).unwrap_or_else(|| clean.to_string())
    } else {
        clean.to_string()
    };
    let _com = MtaComGuard::enter();
    let manager: IApplicationActivationManager =
        unsafe { CoCreateInstance(&ApplicationActivationManager, None, CLSCTX_LOCAL_SERVER) }
            .map_err(|e| format!("CoCreateInstance(ApplicationActivationManager) failed: {e}"))?;
    let aumid_h = HSTRING::from(canonical.as_str());
    let args_h = arguments
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(HSTRING::from);
    let args_pw = args_h
        .as_ref()
        .map_or(PCWSTR::null(), |h| PCWSTR(h.as_ptr()));
    let pid = unsafe { manager.ActivateApplication(&aumid_h, args_pw, AO_NONE) }
        .map_err(|e| format!("ActivateApplication({canonical}) failed: {e}"))?;
    if pid != 0 {
        let _ = shell_win32::allow_set_foreground_window_pid(pid);
    }
    Ok(pid)
}

/// Launches a packaged or registered application by `aumid` with no arguments.
pub fn activate_application(aumid: &str) -> Result<u32, String> {
    activate_application_with_args(aumid, None)
}

/// Fire-and-forget asynchronous wrapper around [`activate_application`] running on the MTA thread
/// pool so UI click callbacks never stall on out-of-process COM activation.
pub fn activate_application_async(aumid: String, on_done: Option<ActivationCallback>) {
    submit_mta(move || {
        let res = activate_application(&aumid);
        if let Some(cb) = on_done {
            cb(res);
        }
    });
}

// ---------------------------------------------------------------------------
// Pure 3-Tier Application Catalog Deduplicator
// ---------------------------------------------------------------------------

/// Strips optional `aumid:` or `shell:AppsFolder\` prefixes from an AUMID string.
pub fn strip_aumid_prefix(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    let stripped = if trimmed
        .get(..6)
        .is_some_and(|p| p.eq_ignore_ascii_case("aumid:"))
    {
        &trimmed[6..]
    } else if trimmed
        .get(..17)
        .is_some_and(|p| p.eq_ignore_ascii_case("shell:appsfolder\\"))
    {
        &trimmed[17..]
    } else {
        trimmed
    };
    let clean = stripped.trim();
    (!clean.is_empty()).then_some(clean)
}

fn normalize_aumid_key(raw: &str) -> Option<String> {
    strip_aumid_prefix(raw).map(|s| s.to_ascii_lowercase())
}

fn normalize_path_key(path: &Path) -> Option<String> {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.is_empty() {
        return None;
    }
    let without_verbatim = trimmed
        .strip_prefix(r"\\?\")
        .unwrap_or(trimmed);
    let mut norm = without_verbatim.replace('/', "\\").to_ascii_lowercase();
    while norm.ends_with('\\') && norm.len() > 3 {
        norm.pop();
    }
    (!norm.is_empty()).then_some(norm)
}

fn normalize_args_key(args: Option<&str>) -> String {
    let Some(raw) = args else {
        return String::new();
    };
    raw.split_whitespace()
        .map(str::to_ascii_lowercase)
        .collect::<Vec<_>>()
        .join(" ")
}

fn has_distinct_app_args(args: Option<&str>) -> bool {
    !normalize_args_key(args).is_empty()
}

fn normalize_display_name(name: &str) -> String {
    let cleaned = name
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    cleaned
        .strip_suffix(".lnk")
        .or_else(|| cleaned.strip_suffix(".exe"))
        .unwrap_or(&cleaned)
        .trim()
        .to_string()
}

fn is_virtual_shell_apps_path(path: &Path) -> bool {
    let s = path.to_string_lossy();
    let t = s.trim();
    t.get(..17)
        .is_some_and(|p| p.eq_ignore_ascii_case("shell:appsfolder\\"))
}

fn effective_shortcut_aumid(cand: &CatalogCandidate) -> Option<String> {
    if let Some(ref explicit) = cand.aumid
        && let Some(clean) = strip_aumid_prefix(explicit)
    {
        return Some(clean.to_string());
    }
    if let Some(ref lp) = cand.launch_path
        && is_virtual_shell_apps_path(lp)
        && let Some(clean) = strip_aumid_prefix(&lp.to_string_lossy())
    {
        return Some(clean.to_string());
    }
    None
}

fn effective_shortcut_path_key(cand: &CatalogCandidate) -> Option<String> {
    if let Some(ref exe) = cand.target_exe
        && let Some(k) = normalize_path_key(exe)
    {
        return Some(k);
    }
    if let Some(ref lp) = cand.launch_path
        && !is_virtual_shell_apps_path(lp)
    {
        return normalize_path_key(lp);
    }
    None
}

fn path_is_inside_dir(path_key: &str, dir_key: &str) -> bool {
    if path_key == dir_key {
        return true;
    }
    path_key
        .strip_prefix(dir_key)
        .is_some_and(|rest| rest.starts_with('\\'))
}

fn args_conflict(a: Option<&str>, b: Option<&str>) -> bool {
    let ka = normalize_args_key(a);
    let kb = normalize_args_key(b);
    !ka.is_empty() && !kb.is_empty() && ka != kb
}

struct ShortcutKeys {
    aumid: Option<String>,
    aumid_key: Option<String>,
    path_key: Option<String>,
    args_key: String,
    name_key: String,
}

impl ShortcutKeys {
    fn from_candidate(cand: &CatalogCandidate) -> Self {
        let aumid = effective_shortcut_aumid(cand);
        let aumid_key = aumid.as_deref().and_then(normalize_aumid_key);
        let path_key = effective_shortcut_path_key(cand);
        let args_key = normalize_args_key(cand.arguments.as_deref());
        let name_key = normalize_display_name(&cand.title);
        Self {
            aumid,
            aumid_key,
            path_key,
            args_key,
            name_key,
        }
    }
}

struct CatalogDedupIndex {
    entries: Vec<MergedAppEntry>,
    aumid_index: HashMap<String, usize>,
    path_args_index: HashMap<(String, String), usize>,
    name_index: HashMap<String, usize>,
}

impl CatalogDedupIndex {
    fn with_capacity(capacity: usize) -> Self {
        Self {
            entries: Vec::with_capacity(capacity),
            aumid_index: HashMap::new(),
            path_args_index: HashMap::new(),
            name_index: HashMap::new(),
        }
    }

    fn find_shortcut_match(&self, cand: &CatalogCandidate, keys: &ShortcutKeys) -> Option<usize> {
        // Tier 1: AUMID match (skip if conflicting distinct arguments like PWA `--app-id`).
        let mut matched_idx = keys.aumid_key.as_ref().and_then(|k| {
            let &idx = self.aumid_index.get(k)?;
            if args_conflict(self.entries[idx].arguments.as_deref(), cand.arguments.as_deref()) {
                None
            } else {
                Some(idx)
            }
        });

        // Tier 2: (normalized exe/launch path, normalized args) match.
        if matched_idx.is_none()
            && let Some(ref pk) = keys.path_key
        {
            matched_idx = self
                .path_args_index
                .get(&(pk.clone(), keys.args_key.clone()))
                .copied();
        }

        // Tier 3: Normalized display name fallback (only when neither has distinct app args or
        // conflicting explicit AUMIDs).
        if matched_idx.is_none()
            && keys.args_key.is_empty()
            && !keys.name_key.is_empty()
            && let Some(&idx) = self.name_index.get(&keys.name_key)
        {
            let existing = &self.entries[idx];
            let existing_has_args = has_distinct_app_args(existing.arguments.as_deref());
            let conflicting_aumid = match (
                existing.aumid.as_deref().and_then(normalize_aumid_key),
                keys.aumid_key.as_ref(),
            ) {
                (Some(a), Some(b)) => a != *b,
                _ => false,
            };
            if !existing_has_args && !conflicting_aumid {
                matched_idx = Some(idx);
            }
        }

        matched_idx
    }

    fn merge_shortcut_into_slot(
        &mut self,
        idx: usize,
        cand: CatalogCandidate,
        keys: ShortcutKeys,
    ) {
        let slot = &mut self.entries[idx];
        if cand.is_desktop_source && !slot.is_desktop_source {
            slot.is_desktop_source = true;
            if !cand.title.trim().is_empty() {
                slot.title = cand.title;
            }
            if cand.icon_path.is_some() {
                slot.icon_path = cand.icon_path;
            }
        } else {
            if slot.title.trim().is_empty() && !cand.title.trim().is_empty() {
                slot.title = cand.title;
            }
            if slot.icon_path.is_none() {
                slot.icon_path = cand.icon_path;
            }
        }
        if slot.subtitle.is_empty() && !cand.subtitle.is_empty() {
            slot.subtitle = cand.subtitle;
        }
        if slot.launch_path.is_none() {
            slot.launch_path = cand.launch_path;
        }
        if slot.target_exe.is_none() {
            slot.target_exe = cand.target_exe;
        }
        if slot.arguments.is_none() && cand.arguments.is_some() {
            slot.arguments = cand.arguments;
        }
        if slot.aumid.is_none() && keys.aumid.is_some() {
            slot.aumid = keys.aumid;
        }
        if let Some(k) = keys.aumid_key
            && keys.args_key.is_empty()
        {
            self.aumid_index.entry(k).or_insert(idx);
        }
        if let Some(pk) = keys.path_key {
            self.path_args_index
                .entry((pk, keys.args_key))
                .or_insert(idx);
        }
    }

    fn insert_shortcut(&mut self, cand: CatalogCandidate, keys: ShortcutKeys) {
        let idx = self.entries.len();
        if let Some(k) = keys.aumid_key
            && keys.args_key.is_empty()
        {
            self.aumid_index.entry(k).or_insert(idx);
        }
        if let Some(pk) = keys.path_key {
            self.path_args_index
                .entry((pk, keys.args_key.clone()))
                .or_insert(idx);
        }
        if keys.args_key.is_empty() && !keys.name_key.is_empty() {
            self.name_index.entry(keys.name_key).or_insert(idx);
        }
        self.entries.push(MergedAppEntry {
            id: cand.id,
            title: cand.title,
            subtitle: cand.subtitle,
            launch_path: cand.launch_path,
            target_exe: cand.target_exe,
            arguments: cand.arguments,
            aumid: keys.aumid,
            install_dir: None,
            icon_path: cand.icon_path,
            is_desktop_source: cand.is_desktop_source,
            is_packaged_uwp: false,
            logo_rgba: None,
        });
    }

    fn merge_shortcut(&mut self, cand: CatalogCandidate) {
        let keys = ShortcutKeys::from_candidate(&cand);
        if let Some(idx) = self.find_shortcut_match(&cand, &keys) {
            self.merge_shortcut_into_slot(idx, cand, keys);
        } else {
            self.insert_shortcut(cand, keys);
        }
    }

    fn find_uwp_match(
        &self,
        uwp_aumid_key: Option<&String>,
        uwp_dir_key: Option<&String>,
        uwp_name_key: &str,
    ) -> Option<usize> {
        // Tier 1: Exact case-insensitive AUMID match.
        let mut matched_idx = uwp_aumid_key
            .as_ref()
            .and_then(|k| self.aumid_index.get(*k).copied());

        // Tier 2: Shortcut target_exe (or non-virtual launch_path) resides inside `uwp.install_dir`.
        if matched_idx.is_none()
            && let Some(dir_key) = uwp_dir_key
        {
            matched_idx = self.entries.iter().position(|existing| {
                if has_distinct_app_args(existing.arguments.as_deref()) {
                    return false;
                }
                if let (Some(ea), Some(ua)) = (
                    existing.aumid.as_deref().and_then(normalize_aumid_key),
                    uwp_aumid_key,
                ) && ea != *ua
                {
                    return false;
                }
                let exe_matches = existing
                    .target_exe
                    .as_deref()
                    .and_then(normalize_path_key)
                    .is_some_and(|pk| path_is_inside_dir(&pk, dir_key));
                let launch_matches = existing
                    .launch_path
                    .as_deref()
                    .filter(|p| !is_virtual_shell_apps_path(p))
                    .and_then(normalize_path_key)
                    .is_some_and(|pk| path_is_inside_dir(&pk, dir_key));
                exe_matches || launch_matches
            });
        }

        // Tier 3: Normalized display name fallback (without collapsing distinct-arg PWAs or
        // entries with a different explicit AUMID).
        if matched_idx.is_none()
            && !uwp_name_key.is_empty()
            && let Some(&idx) = self.name_index.get(uwp_name_key)
        {
            let existing = &self.entries[idx];
            let existing_has_args = has_distinct_app_args(existing.arguments.as_deref());
            let conflicting_aumid = match (
                existing.aumid.as_deref().and_then(normalize_aumid_key),
                uwp_aumid_key,
            ) {
                (Some(ea), Some(ua)) => ea != *ua,
                _ => false,
            };
            if !existing_has_args && !conflicting_aumid {
                matched_idx = Some(idx);
            }
        }

        matched_idx
    }

    fn merge_uwp_app(&mut self, uwp: AppLaunchEntry) {
        let uwp_aumid_key = normalize_aumid_key(&uwp.aumid);
        let uwp_dir_key = uwp.install_dir.as_deref().and_then(normalize_path_key);
        let uwp_name_key = normalize_display_name(&uwp.display_name);

        if let Some(idx) = self.find_uwp_match(
            uwp_aumid_key.as_ref(),
            uwp_dir_key.as_ref(),
            &uwp_name_key,
        ) {
            let slot = &mut self.entries[idx];
            // Desktop title and custom icon_path take strict precedence; enrich AUMID + Logo.
            if !slot.is_desktop_source && slot.title.trim().is_empty() {
                slot.title = uwp.display_name;
            }
            if slot.subtitle.is_empty() && !uwp.description.is_empty() {
                slot.subtitle = uwp.description;
            }
            slot.aumid = Some(uwp.aumid);
            if slot.install_dir.is_none() {
                slot.install_dir = uwp.install_dir;
            }
            if slot.launch_path.is_none() {
                slot.launch_path = Some(uwp.shell_launch_path);
            }
            if slot.logo_rgba.is_none() && uwp.logo_rgba.is_some() {
                slot.logo_rgba = uwp.logo_rgba;
            }
            slot.is_packaged_uwp = true;
            if let Some(k) = uwp_aumid_key {
                self.aumid_index.entry(k).or_insert(idx);
            }
        } else {
            let idx = self.entries.len();
            let id = format!(
                "uwp:{}",
                uwp_aumid_key
                    .as_deref()
                    .unwrap_or(uwp.aumid.as_str())
            );
            if let Some(k) = uwp_aumid_key {
                self.aumid_index.entry(k).or_insert(idx);
            }
            if !uwp_name_key.is_empty() {
                self.name_index.entry(uwp_name_key).or_insert(idx);
            }
            self.entries.push(MergedAppEntry {
                id,
                title: uwp.display_name,
                subtitle: uwp.description,
                launch_path: Some(uwp.shell_launch_path),
                target_exe: None,
                arguments: None,
                aumid: Some(uwp.aumid),
                install_dir: uwp.install_dir,
                icon_path: None,
                is_desktop_source: false,
                is_packaged_uwp: true,
                logo_rgba: uwp.logo_rgba,
            });
        }
    }
}

/// Pure 3-tier smart deduplicator merging Win32/Desktop/Start-Menu shortcuts with WinRT UWP/MSIX
/// [`AppLaunchEntry`] items:
///
/// 1. **Tier 1 (Exact AUMID, case-insensitive):** Merges entries sharing the same AUMID (while
///    keeping shortcuts with distinct non-empty launch arguments such as `--app-id=...` separate).
/// 2. **Tier 2 (Normalized path / install directory + args):** Merges shortcuts sharing the same
///    normalized executable path & arguments, and merges UWP packages whose `install_dir` contains
///    an existing shortcut's target executable (never collapsing distinct `--app-id` PWAs).
/// 3. **Tier 3 (Normalized display name fallback):** Merges entries sharing the same normalized
///    title when neither carries conflicting distinct arguments or conflicting explicit AUMIDs.
///
/// **Precedence:** Desktop shortcuts (`is_desktop_source == true`) always preserve their custom
/// title and custom `icon_path`, while still receiving the canonical `aumid`, `install_dir`, and
/// high-resolution UWP `logo_rgba`.
pub fn deduplicate_app_catalog(
    shortcuts: Vec<CatalogCandidate>,
    uwp_apps: Vec<AppLaunchEntry>,
) -> Vec<MergedAppEntry> {
    // Process Desktop shortcuts first so they establish title & custom-icon precedence while
    // keeping stable ordering within Desktop and non-Desktop groups.
    let mut ordered_shortcuts = shortcuts;
    ordered_shortcuts.sort_by_key(|c| !c.is_desktop_source);

    let mut index = CatalogDedupIndex::with_capacity(ordered_shortcuts.len() + uwp_apps.len());
    for cand in ordered_shortcuts {
        index.merge_shortcut(cand);
    }
    for uwp in uwp_apps {
        index.merge_uwp_app(uwp);
    }

    index.entries
}

#[cfg(test)]
mod tests;

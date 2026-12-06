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
pub fn activate_application_with_args(aumid: &str, arguments: Option<&str>) -> Result<u32, String> {
    let clean = strip_aumid_prefix(aumid)
        .ok_or_else(|| "activate_application requires a non-empty AUMID".to_string())?;
    let _com = MtaComGuard::enter();
    let manager: IApplicationActivationManager =
        unsafe { CoCreateInstance(&ApplicationActivationManager, None, CLSCTX_LOCAL_SERVER) }
            .map_err(|e| format!("CoCreateInstance(ApplicationActivationManager) failed: {e}"))?;
    let aumid_h = HSTRING::from(clean);
    let args_h = arguments
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(HSTRING::from);
    let args_pw = args_h
        .as_ref()
        .map_or(PCWSTR::null(), |h| PCWSTR(h.as_ptr()));
    unsafe { manager.ActivateApplication(&aumid_h, args_pw, AO_NONE) }
        .map_err(|e| format!("ActivateApplication({clean}) failed: {e}"))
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
#[allow(clippy::too_many_lines)]
pub fn deduplicate_app_catalog(
    shortcuts: Vec<CatalogCandidate>,
    uwp_apps: Vec<AppLaunchEntry>,
) -> Vec<MergedAppEntry> {
    // Process Desktop shortcuts first so they establish title & custom-icon precedence while
    // keeping stable ordering within Desktop and non-Desktop groups.
    let mut ordered_shortcuts = shortcuts;
    ordered_shortcuts.sort_by_key(|c| !c.is_desktop_source);

    let mut entries: Vec<MergedAppEntry> = Vec::with_capacity(ordered_shortcuts.len() + uwp_apps.len());
    let mut aumid_index: HashMap<String, usize> = HashMap::new();
    let mut path_args_index: HashMap<(String, String), usize> = HashMap::new();
    let mut name_index: HashMap<String, usize> = HashMap::new();

    for cand in ordered_shortcuts {
        let cand_aumid = effective_shortcut_aumid(&cand);
        let cand_aumid_key = cand_aumid.as_deref().and_then(normalize_aumid_key);
        let cand_path_key = effective_shortcut_path_key(&cand);
        let cand_args_key = normalize_args_key(cand.arguments.as_deref());
        let cand_name_key = normalize_display_name(&cand.title);

        // Tier 1: AUMID match (skip if conflicting distinct arguments like PWA `--app-id`).
        let mut matched_idx = cand_aumid_key.as_ref().and_then(|k| {
            let &idx = aumid_index.get(k)?;
            if args_conflict(entries[idx].arguments.as_deref(), cand.arguments.as_deref()) {
                None
            } else {
                Some(idx)
            }
        });

        // Tier 2: (normalized exe/launch path, normalized args) match.
        if matched_idx.is_none()
            && let Some(ref pk) = cand_path_key
        {
            matched_idx = path_args_index
                .get(&(pk.clone(), cand_args_key.clone()))
                .copied();
        }

        // Tier 3: Normalized display name fallback (only when neither has distinct app args or
        // conflicting explicit AUMIDs).
        if matched_idx.is_none()
            && cand_args_key.is_empty()
            && !cand_name_key.is_empty()
            && let Some(&idx) = name_index.get(&cand_name_key)
        {
            let existing = &entries[idx];
            let existing_has_args = has_distinct_app_args(existing.arguments.as_deref());
            let conflicting_aumid = match (
                existing.aumid.as_deref().and_then(normalize_aumid_key),
                cand_aumid_key.as_ref(),
            ) {
                (Some(a), Some(b)) => a != *b,
                _ => false,
            };
            if !existing_has_args && !conflicting_aumid {
                matched_idx = Some(idx);
            }
        }

        if let Some(idx) = matched_idx {
            let slot = &mut entries[idx];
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
            if slot.aumid.is_none() && cand_aumid.is_some() {
                slot.aumid = cand_aumid;
            }
            if let Some(k) = cand_aumid_key
                && cand_args_key.is_empty()
            {
                aumid_index.entry(k).or_insert(idx);
            }
            if let Some(pk) = cand_path_key {
                path_args_index.entry((pk, cand_args_key)).or_insert(idx);
            }
        } else {
            let idx = entries.len();
            if let Some(k) = cand_aumid_key
                && cand_args_key.is_empty()
            {
                aumid_index.entry(k).or_insert(idx);
            }
            if let Some(pk) = cand_path_key {
                path_args_index
                    .entry((pk, cand_args_key.clone()))
                    .or_insert(idx);
            }
            if cand_args_key.is_empty() && !cand_name_key.is_empty() {
                name_index.entry(cand_name_key).or_insert(idx);
            }
            entries.push(MergedAppEntry {
                id: cand.id,
                title: cand.title,
                subtitle: cand.subtitle,
                launch_path: cand.launch_path,
                target_exe: cand.target_exe,
                arguments: cand.arguments,
                aumid: cand_aumid,
                install_dir: None,
                icon_path: cand.icon_path,
                is_desktop_source: cand.is_desktop_source,
                is_packaged_uwp: false,
                logo_rgba: None,
            });
        }
    }

    // Merge UWP/MSIX apps using the same 3-tier hierarchy.
    for uwp in uwp_apps {
        let uwp_aumid_key = normalize_aumid_key(&uwp.aumid);
        let uwp_dir_key = uwp.install_dir.as_deref().and_then(normalize_path_key);
        let uwp_name_key = normalize_display_name(&uwp.display_name);

        // Tier 1: Exact case-insensitive AUMID match.
        let mut matched_idx = uwp_aumid_key
            .as_ref()
            .and_then(|k| aumid_index.get(k).copied());

        // Tier 2: Shortcut target_exe (or non-virtual launch_path) resides inside `uwp.install_dir`.
        if matched_idx.is_none()
            && let Some(ref dir_key) = uwp_dir_key
        {
            matched_idx = entries.iter().position(|existing| {
                if has_distinct_app_args(existing.arguments.as_deref()) {
                    return false;
                }
                if let (Some(ea), Some(ua)) = (
                    existing.aumid.as_deref().and_then(normalize_aumid_key),
                    uwp_aumid_key.as_ref(),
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
            && let Some(&idx) = name_index.get(&uwp_name_key)
        {
            let existing = &entries[idx];
            let existing_has_args = has_distinct_app_args(existing.arguments.as_deref());
            let conflicting_aumid = match (
                existing.aumid.as_deref().and_then(normalize_aumid_key),
                uwp_aumid_key.as_ref(),
            ) {
                (Some(ea), Some(ua)) => ea != *ua,
                _ => false,
            };
            if !existing_has_args && !conflicting_aumid {
                matched_idx = Some(idx);
            }
        }

        if let Some(idx) = matched_idx {
            let slot = &mut entries[idx];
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
                aumid_index.entry(k).or_insert(idx);
            }
        } else {
            let idx = entries.len();
            let id = format!(
                "uwp:{}",
                uwp_aumid_key
                    .as_deref()
                    .unwrap_or(uwp.aumid.as_str())
            );
            if let Some(k) = uwp_aumid_key {
                aumid_index.entry(k).or_insert(idx);
            }
            if !uwp_name_key.is_empty() {
                name_index.entry(uwp_name_key).or_insert(idx);
            }
            entries.push(MergedAppEntry {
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

    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_logo() -> (u32, u32, Vec<u8>) {
        (2, 2, vec![255; 16])
    }

    #[test]
    fn dedup_tier1_merges_by_aumid_case_insensitive_with_desktop_priority() {
        let shortcuts = vec![
            CatalogCandidate {
                id: "start:terminal".into(),
                title: "Windows Terminal".into(),
                subtitle: "Start Menu".into(),
                launch_path: Some(PathBuf::from(r"C:\StartMenu\Terminal.lnk")),
                target_exe: Some(PathBuf::from(r"C:\Users\me\AppData\Local\Microsoft\WindowsApps\wt.exe")),
                arguments: None,
                aumid: Some("microsoft.windowsterminal_8wekyb3d8bbwe!app".into()),
                icon_path: Some(PathBuf::from(r"C:\StartMenu\default.ico")),
                is_desktop_source: false,
            },
            CatalogCandidate {
                id: "desktop:terminal".into(),
                title: "My Custom Terminal".into(),
                subtitle: "Desktop".into(),
                launch_path: Some(PathBuf::from(r"C:\Users\me\Desktop\My Custom Terminal.lnk")),
                target_exe: Some(PathBuf::from(r"C:\Users\me\AppData\Local\Microsoft\WindowsApps\wt.exe")),
                arguments: None,
                aumid: Some("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App".into()),
                icon_path: Some(PathBuf::from(r"C:\Icons\custom_term.ico")),
                is_desktop_source: true,
            },
        ];
        let uwp_apps = vec![AppLaunchEntry {
            aumid: "Microsoft.WindowsTerminal_8wekyb3d8bbwe!App".into(),
            display_name: "Terminal".into(),
            description: "Modern Terminal".into(),
            package_family_name: "Microsoft.WindowsTerminal_8wekyb3d8bbwe".into(),
            install_dir: Some(PathBuf::from(
                r"C:\Program Files\WindowsApps\Microsoft.WindowsTerminal_1.22",
            )),
            shell_launch_path: PathBuf::from(
                r"shell:AppsFolder\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App",
            ),
            logo_rgba: Some(sample_logo()),
        }];

        let merged = deduplicate_app_catalog(shortcuts, uwp_apps);
        assert_eq!(merged.len(), 1, "all 3 terminal entries must collapse to 1");
        let item = &merged[0];
        assert!(item.is_desktop_source);
        assert!(item.is_packaged_uwp);
        assert_eq!(item.title, "My Custom Terminal", "Desktop title must win");
        assert_eq!(
            item.icon_path.as_deref(),
            Some(Path::new(r"C:\Icons\custom_term.ico")),
            "Desktop custom icon must be preserved"
        );
        assert_eq!(
            item.aumid.as_deref(),
            Some("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App")
        );
        assert_eq!(item.logo_rgba, Some(sample_logo()));
    }

    #[test]
    fn dedup_tier2_merges_by_install_dir_and_preserves_distinct_app_id_args() {
        let shortcuts = vec![
            // Shortcut pointing straight into WindowsApps package install dir (without explicit AUMID).
            CatalogCandidate {
                id: "start:photos".into(),
                title: "Photos".into(),
                launch_path: Some(PathBuf::from(r"C:\StartMenu\Photos.lnk")),
                target_exe: Some(PathBuf::from(
                    r"C:\Program Files\WindowsApps\Microsoft.Windows.Photos_2025\Photos.exe",
                )),
                arguments: None,
                aumid: None,
                icon_path: None,
                is_desktop_source: false,
                subtitle: String::new(),
            },
            // Two Chromium/Edge PWAs sharing the exact same proxy exe with distinct `--app-id`.
            CatalogCandidate {
                id: "pwa:youtube".into(),
                title: "YouTube".into(),
                launch_path: Some(PathBuf::from(r"C:\StartMenu\YouTube.lnk")),
                target_exe: Some(PathBuf::from(r"C:\Program Files\Chrome\chrome_proxy.exe")),
                arguments: Some("--profile-directory=Default --app-id=agimnkijcaahngcdmfeangaknmldooml".into()),
                aumid: Some("Chrome._crx_agimnkijcaahngcdmfeangaknmldooml".into()),
                icon_path: None,
                is_desktop_source: false,
                subtitle: String::new(),
            },
            CatalogCandidate {
                id: "pwa:gmail".into(),
                title: "Gmail".into(),
                launch_path: Some(PathBuf::from(r"C:\StartMenu\Gmail.lnk")),
                target_exe: Some(PathBuf::from(r"C:\Program Files\Chrome\chrome_proxy.exe")),
                arguments: Some("--profile-directory=Default --app-id=fmgjjmmmlfnkbppncabfkddbjimcfncm".into()),
                aumid: Some("Chrome._crx_fmgjjmmmlfnkbppncabfkddbjimcfncm".into()),
                icon_path: None,
                is_desktop_source: false,
                subtitle: String::new(),
            },
        ];

        let uwp_apps = vec![AppLaunchEntry {
            aumid: "Microsoft.Windows.Photos_8wekyb3d8bbwe!App".into(),
            display_name: "Microsoft Photos".into(),
            description: "Photo viewer".into(),
            package_family_name: "Microsoft.Windows.Photos_8wekyb3d8bbwe".into(),
            install_dir: Some(PathBuf::from(
                r"C:\Program Files\WindowsApps\Microsoft.Windows.Photos_2025\",
            )),
            shell_launch_path: PathBuf::from(
                r"shell:AppsFolder\Microsoft.Windows.Photos_8wekyb3d8bbwe!App",
            ),
            logo_rgba: Some(sample_logo()),
        }];

        let merged = deduplicate_app_catalog(shortcuts, uwp_apps);
        assert_eq!(merged.len(), 3, "Photos merges via install_dir; both PWAs stay distinct");

        let photos = merged
            .iter()
            .find(|e| e.aumid.as_deref() == Some("Microsoft.Windows.Photos_8wekyb3d8bbwe!App"))
            .expect("Photos entry merged");
        assert!(photos.is_packaged_uwp);
        assert_eq!(photos.logo_rgba, Some(sample_logo()));

        assert!(merged.iter().any(|e| e.title == "YouTube"));
        assert!(merged.iter().any(|e| e.title == "Gmail"));
    }

    #[test]
    fn dedup_tier3_merges_by_normalized_display_name_and_appends_unique_uwp() {
        let shortcuts = vec![CatalogCandidate {
            id: "desktop:calc".into(),
            title: "  Calculator  ".into(),
            subtitle: "Desktop".into(),
            launch_path: Some(PathBuf::from(r"C:\Users\me\Desktop\Calculator.lnk")),
            target_exe: Some(PathBuf::from(r"C:\Windows\System32\calc.exe")),
            arguments: None,
            aumid: None,
            icon_path: Some(PathBuf::from(r"C:\Icons\calc_custom.ico")),
            is_desktop_source: true,
        }];
        let uwp_apps = vec![
            AppLaunchEntry {
                aumid: "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App".into(),
                display_name: "Calculator".into(),
                description: "Calculator app".into(),
                package_family_name: "Microsoft.WindowsCalculator_8wekyb3d8bbwe".into(),
                install_dir: Some(PathBuf::from(r"C:\Program Files\WindowsApps\Calc")),
                shell_launch_path: PathBuf::from(
                    r"shell:AppsFolder\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App",
                ),
                logo_rgba: Some(sample_logo()),
            },
            AppLaunchEntry {
                aumid: "Microsoft.WindowsStore_8wekyb3d8bbwe!App".into(),
                display_name: "Microsoft Store".into(),
                description: "App Store".into(),
                package_family_name: "Microsoft.WindowsStore_8wekyb3d8bbwe".into(),
                install_dir: Some(PathBuf::from(r"C:\Program Files\WindowsApps\Store")),
                shell_launch_path: PathBuf::from(
                    r"shell:AppsFolder\Microsoft.WindowsStore_8wekyb3d8bbwe!App",
                ),
                logo_rgba: None,
            },
        ];

        let merged = deduplicate_app_catalog(shortcuts, uwp_apps);
        assert_eq!(merged.len(), 2);

        let calc = &merged[0];
        assert!(calc.is_desktop_source);
        assert!(calc.is_packaged_uwp);
        assert_eq!(
            calc.aumid.as_deref(),
            Some("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App")
        );
        assert_eq!(
            calc.icon_path.as_deref(),
            Some(Path::new(r"C:\Icons\calc_custom.ico"))
        );
        assert_eq!(calc.logo_rgba, Some(sample_logo()));

        let store = &merged[1];
        assert!(!store.is_desktop_source);
        assert!(store.is_packaged_uwp);
        assert_eq!(store.title, "Microsoft Store");
        assert_eq!(
            store.launch_path.as_deref(),
            Some(Path::new(
                r"shell:AppsFolder\Microsoft.WindowsStore_8wekyb3d8bbwe!App"
            ))
        );
    }

    #[test]
    fn activate_application_rejects_empty_aumid() {
        assert!(activate_application("").is_err());
        assert!(activate_application("   ").is_err());
        assert!(activate_application("shell:AppsFolder\\").is_err());
        // Multi-byte UTF-8 inputs must never panic during prefix stripping.
        assert_eq!(strip_aumid_prefix("a微信应用!App"), Some("a微信应用!App"));
        assert_eq!(
            strip_aumid_prefix(r"shell:AppsFolder\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"),
            Some("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App")
        );
    }
}

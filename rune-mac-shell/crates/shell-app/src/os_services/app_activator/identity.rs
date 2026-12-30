//! Three-tier app identity resolution, shortcut penetration, and OS exemptions.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

use shell_win32::{
    ShortcutTargetMeta, extract_msix_package_family_name, normalize_helper_exe_path,
    normalize_path_key, resolve_shortcut_target_meta,
};

/// Multi-instance IM clients that lack a native single-instance `CreateMutex` guard and must
/// NEVER be cold-relaunched in Step 1E while an existing process in this session is still alive.
pub const MULTI_INSTANCE_IM_BLOCKLIST: &[&str] = &[
    "weixin.exe",
    "wechat.exe",
    "qq.exe",
    "qqsclauncher.exe",
    "tim.exe",
];

pub type AppIdentityKey = String;

/// Target descriptor for unified Dock, Apps Launcher, Spotlight, and Context Menu activation.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AppTargetSpec {
    pub app_id: String,
    pub title: String,
    pub exe_path: Option<PathBuf>,
    pub launch_path: Option<PathBuf>,
    pub aumid: Option<String>,
    pub profile_directory: Option<String>,
    pub squirrel_process_start: Option<String>,
}

/// Maximum entries retained in the `.lnk` shortcut target metadata cache.
const MAX_SHORTCUT_META_CACHE_ENTRIES: usize = 512;

#[derive(Debug, Clone)]
struct CachedShortcutMeta {
    mtime: Option<SystemTime>,
    file_len: u64,
    meta: ShortcutTargetMeta,
}

static SHORTCUT_META_CACHE: OnceLock<Mutex<HashMap<String, CachedShortcutMeta>>> = OnceLock::new();

/// Resolves `.lnk` shortcut target metadata (`exe_path`, `aumid`, `--profile-directory`,
/// Squirrel `--processStart`) using an in-memory `(normalized_path, mtime, file_len)` cache so
/// repeated Dock/Launcher/Spotlight clicks avoid synchronous STA COM (`IShellLinkW`) latency.
pub fn resolve_shortcut_target_meta_cached(path: &Path) -> ShortcutTargetMeta {
    resolve_shortcut_target_meta_cached_with(path, resolve_shortcut_target_meta)
}

pub(super) fn resolve_shortcut_target_meta_cached_with<F>(
    path: &Path,
    resolver: F,
) -> ShortcutTargetMeta
where
    F: FnOnce(&Path) -> ShortcutTargetMeta,
{
    let is_lnk = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("lnk"));
    if !is_lnk {
        return ShortcutTargetMeta::default();
    }

    let key = normalize_path_key(path);
    if key.is_empty() {
        return ShortcutTargetMeta::default();
    }
    let Ok(fs_meta) = std::fs::metadata(path) else {
        let mut cache = SHORTCUT_META_CACHE
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        cache.remove(&key);
        return ShortcutTargetMeta::default();
    };
    let mtime = fs_meta.modified().ok();
    let file_len = fs_meta.len();

    {
        let cache = SHORTCUT_META_CACHE
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = cache.get_key_value(&key).map(|(_, v)| v)
            && entry.mtime == mtime
            && entry.file_len == file_len
        {
            return entry.meta.clone();
        }
    }

    let resolved = resolver(path);
    {
        let mut cache = SHORTCUT_META_CACHE
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if cache.len() >= MAX_SHORTCUT_META_CACHE_ENTRIES && !cache.contains_key(&key) {
            cache.clear();
        }
        cache.insert(
            key,
            CachedShortcutMeta {
                mtime,
                file_len,
                meta: resolved.clone(),
            },
        );
    }
    resolved
}

impl AppTargetSpec {
    /// Builds an [`AppTargetSpec`] and enriches `.lnk` shortcut target metadata (`exe_path`,
    /// `aumid`, Chromium `--profile-directory`, Squirrel `--processStart`) via
    /// [`resolve_shortcut_target_meta_cached`].
    ///
    /// Note: on a cache miss, calls STA Shell COM (`IShellLinkW`) when `launch_path` is an
    /// existing `.lnk`; run on a UI/STA or dedicated `shell-app-activate` worker thread (never
    /// inside `submit_mta`).
    pub fn from_dock_fields(
        app_id: String,
        title: String,
        exe_path: Option<PathBuf>,
        launch_path: Option<PathBuf>,
        aumid: Option<String>,
    ) -> Self {
        let meta = launch_path
            .as_deref()
            .map(resolve_shortcut_target_meta_cached)
            .unwrap_or_default();
        let resolved_exe = exe_path.or(meta.exe_path);
        let alias_aumid = launch_path
            .as_deref()
            .and_then(shell_win32::icons::resolve_app_exec_alias)
            .map(|a| a.aumid)
            .filter(|s| !s.is_empty());
        let packaged_app_id = shell_win32::is_packaged_msix_aumid(&app_id).then_some(app_id.as_str());
        let resolved_aumid = crate::state::resolve_uwp_aumid(
            aumid
                .as_deref()
                .or(meta.aumid.as_deref())
                .or(alias_aumid.as_deref())
                .or(packaged_app_id),
            launch_path.as_deref(),
        );
        Self {
            app_id,
            title,
            exe_path: resolved_exe,
            launch_path,
            aumid: resolved_aumid,
            profile_directory: meta.profile_directory,
            squirrel_process_start: meta.squirrel_process_start,
        }
    }
}

fn normalize_explicit_aumid(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.is_empty() {
        return None;
    }
    let stripped = crate::os_services::strip_aumid_prefix(trimmed)
        .unwrap_or(trimmed)
        .trim()
        .to_ascii_lowercase();
    if stripped.is_empty() {
        return None;
    }
    // Reject paths, HWND tokens, virtual Dock ids, and profile suffixes.
    if stripped.contains('\\')
        || stripped.contains('/')
        || stripped.starts_with("hwnd:")
        || stripped.starts_with("rune:")
        || stripped.ends_with(".exe")
        || stripped.ends_with(".lnk")
    {
        return None;
    }
    if stripped.contains('!') || stripped.starts_with("com.squirrel.") || stripped.contains('.') {
        Some(stripped)
    } else {
        None
    }
}

/// Returns `true` when `target` identifies a multi-instance IM executable (`weixin.exe`,
/// `wechat.exe`, `qq.exe`, `tim.exe`) that must never be respawned while an instance lives.
pub fn is_multi_instance_im_blocklisted(target: &AppTargetSpec) -> bool {
    let mut leaves: Vec<String> = Vec::new();
    if let Some(ref exe) = target.exe_path
        && let Some(l) = leaf_file_name_lower(exe)
    {
        leaves.push(l);
    }
    if let Some(ref lp) = target.launch_path
        && let Some(l) = leaf_file_name_lower(lp)
    {
        leaves.push(l);
    }
    if let Some(ref sq) = target.squirrel_process_start
        && let Some(l) = sq.trim().rsplit(['\\', '/']).next()
    {
        leaves.push(l.trim().to_ascii_lowercase());
    }
    if let Some(l) = target.app_id.trim().rsplit(['\\', '/']).next() {
        leaves.push(l.trim().to_ascii_lowercase());
    }
    leaves
        .iter()
        .any(|l| MULTI_INSTANCE_IM_BLOCKLIST.contains(&l.as_str()))
}

/// Returns the canonical [`AppIdentityKey`] identifying `target` using 3-tier anchor priority:
/// 1. Explicit `AppUserModelID` (case-insensitive),
/// 2. MSIX `PackageFamilyName` (`pfn:<family>`),
/// 3. Normalized executable path (with normalized `app_id` fallback).
pub fn canonical_app_identity_key(target: &AppTargetSpec) -> AppIdentityKey {
    let app_id_clean = target.app_id.trim().to_ascii_lowercase();
    if target.profile_directory.is_some() || app_id_clean.contains("::profile=") {
        if !app_id_clean.is_empty() {
            return app_id_clean;
        }
        if let Some(ref exe) = target.exe_path
            && let Some(ref prof) = target.profile_directory
        {
            return format!("{}::profile={}", normalize_path_key(exe), prof.trim().to_ascii_lowercase());
        }
    }

    // Tier 1: Explicit AppUserModelID (case-insensitive).
    if let Some(explicit) = target
        .aumid
        .as_deref()
        .and_then(normalize_explicit_aumid)
        .or_else(|| normalize_explicit_aumid(&target.app_id))
    {
        return explicit;
    }

    // Tier 2: MSIX PackageFamilyName.
    for raw in [
        target.aumid.as_deref(),
        Some(target.app_id.as_str()),
        target.exe_path.as_deref().and_then(|p| p.to_str()),
        target.launch_path.as_deref().and_then(|p| p.to_str()),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(pfn) = extract_msix_package_family_name(raw) {
            return format!("pfn:{pfn}");
        }
    }

    // Tier 3: Normalized executable path.
    if let Some(ref exe) = target.exe_path {
        let key = normalize_path_key(exe);
        if !key.is_empty() {
            return key;
        }
    }
    if let Some(ref lp) = target.launch_path {
        let key = normalize_path_key(lp);
        if !key.is_empty() {
            return key;
        }
    }
    app_id_clean
}

/// Computes all [`AppIdentityKey`] aliases shared across Dock, Apps Launcher, and Spotlight so
/// window lifecycle memory, hijacked tray-click state, and launch debouncing work seamlessly across
/// entry surfaces while keeping Chromium `--profile-directory=...` shortcuts isolated.
pub fn target_lookup_keys(target: &AppTargetSpec) -> Vec<AppIdentityKey> {
    fn push_unique(keys: &mut Vec<AppIdentityKey>, k: String) {
        if !k.is_empty() && !keys.contains(&k) {
            keys.push(k);
        }
    }

    let mut keys = Vec::new();
    let primary = canonical_app_identity_key(target);
    let is_profile_scoped = target.profile_directory.is_some()
        || primary.contains("::profile=")
        || target.app_id.contains("::profile=");
    push_unique(&mut keys, primary);

    if is_profile_scoped {
        push_unique(&mut keys, target.app_id.trim().to_ascii_lowercase());
        return keys;
    }

    if let Some(ref aumid) = target.aumid {
        let a = aumid.trim().to_ascii_lowercase();
        push_unique(&mut keys, a.clone());
        if let Some(pfn) = extract_msix_package_family_name(&a) {
            push_unique(&mut keys, format!("pfn:{pfn}"));
        }
    }
    if let Some(explicit_id) = normalize_explicit_aumid(&target.app_id) {
        if let Some(pfn) = extract_msix_package_family_name(&explicit_id) {
            push_unique(&mut keys, format!("pfn:{pfn}"));
        }
        push_unique(&mut keys, explicit_id);
    }
    if let Some(ref exe) = target.exe_path {
        if let Some(pfn) = extract_msix_package_family_name(&exe.to_string_lossy()) {
            push_unique(&mut keys, format!("pfn:{pfn}"));
        }
        let norm = normalize_path_key(exe);
        push_unique(&mut keys, norm);
        if let Some(parent_exe) = normalize_helper_exe_path(exe) {
            push_unique(&mut keys, normalize_path_key(&parent_exe));
        }
    }
    if let Some(ref lp) = target.launch_path {
        let s = lp.to_string_lossy();
        if let Some(pfn) = extract_msix_package_family_name(&s) {
            push_unique(&mut keys, format!("pfn:{pfn}"));
        }
        let trimmed = s.trim();
        let is_virtual = crate::state::is_virtual_uwp_launch_path(lp)
            || (trimmed.contains(':') && !lp.is_absolute());
        if !is_virtual {
            let norm = normalize_path_key(lp);
            let is_exe = lp
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("exe"));
            if is_exe || keys.is_empty() {
                push_unique(&mut keys, norm);
            }
        }
    }
    push_unique(&mut keys, target.app_id.trim().to_ascii_lowercase());
    keys
}

/// Special OS host / terminal exemptions preventing false positive single-instance wakes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppExemption {
    None,
    /// `explorer.exe` is always resident as the desktop shell; never wake background `explorer.exe`
    /// or its tray icons when no File Explorer folder window is open.
    Explorer,
    /// Packaged UWP/MSIX app: match by AUMID/WindowTracker and delegate activation natively to
    /// `IApplicationActivationManager::ActivateApplication` (never match `ApplicationFrameHost.exe`).
    UwpPackaged { aumid: String },
    /// Pure terminal interpreter (`cmd.exe`, `powershell.exe`, `pwsh.exe`, `wsl.exe`): only
    /// Stage 0 visible/minimized windows may be activated; never unhide background script consoles.
    TerminalShell,
    /// Multi-window browsers (`chrome.exe`, `msedge.exe`, etc.) that remain resident for background
    /// extensions or side panels (e.g. Gemini) after the last browser window closes: when Stage 0
    /// has zero live desktop windows, spawn the executable directly so native single-instance IPC
    /// opens a fresh browser window rather than unhiding an internal plugin HWND.
    MultiWindowBrowser,
}

const MULTI_WINDOW_BROWSER_EXES: &[&str] = &[
    "chrome.exe",
    "msedge.exe",
    "brave.exe",
    "vivaldi.exe",
    "opera.exe",
    "firefox.exe",
    "waterfox.exe",
    "arc.exe",
    "zen.exe",
    "floorp.exe",
    "librewolf.exe",
    "360chrome.exe",
    "360se.exe",
    "qqbrowser.exe",
    "centbrowser.exe",
    "thorium.exe",
];

pub(super) fn leaf_file_name_lower(path: &Path) -> Option<String> {
    let norm = normalize_path_key(path);
    Path::new(&norm)
        .file_name()
        .and_then(|s| s.to_str())
        .map(ToString::to_string)
        .filter(|s| !s.is_empty())
}

fn is_windows_apps_binary(path: &Path) -> bool {
    let norm = normalize_path_key(path);
    norm.contains("\\windowsapps\\")
}

/// Classifies whether `target` falls under a mandatory OS host / UWP / terminal exemption.
pub fn classify_app_exemption(target: &AppTargetSpec) -> AppExemption {
    let exe_leaf = target.exe_path.as_deref().and_then(leaf_file_name_lower);
    let launch_leaf = target.launch_path.as_deref().and_then(leaf_file_name_lower);

    if matches!(exe_leaf.as_deref(), Some("explorer.exe"))
        || matches!(launch_leaf.as_deref(), Some("explorer.exe"))
        || target
            .launch_path
            .as_deref()
            .is_some_and(|p| {
                let s = p.to_string_lossy().to_ascii_lowercase();
                s.contains("::{20d04fe0-3aea-1069-a2d8-08002b30309d}")
                    || s.contains("shell:mycomputerfolder")
            })
    {
        return AppExemption::Explorer;
    }

    if matches!(
        exe_leaf.as_deref(),
        Some("cmd.exe" | "powershell.exe" | "pwsh.exe" | "wsl.exe")
    ) || matches!(
        launch_leaf.as_deref(),
        Some("cmd.exe" | "powershell.exe" | "pwsh.exe" | "wsl.exe")
    ) {
        return AppExemption::TerminalShell;
    }

    if matches!(exe_leaf.as_deref(), Some("applicationframehost.exe"))
        || matches!(launch_leaf.as_deref(), Some("applicationframehost.exe"))
    {
        return AppExemption::UwpPackaged {
            aumid: target.aumid.clone().unwrap_or_default(),
        };
    }

    let resolved_aumid =
        crate::state::resolve_uwp_aumid(target.aumid.as_deref(), target.launch_path.as_deref());
    if let Some(aumid) = resolved_aumid {
        let virtual_uwp = target
            .launch_path
            .as_deref()
            .is_some_and(crate::state::is_virtual_uwp_launch_path);
        let launch_is_protected_uwp = target
            .launch_path
            .as_deref()
            .is_some_and(shell_win32::is_protected_windows_apps_package_path);
        let on_disk_launch_missing = target
            .launch_path
            .as_deref()
            .is_none_or(|p| !crate::state::is_virtual_uwp_launch_path(p) && !p.exists());
        let exe_is_packaged = target
            .exe_path
            .as_deref()
            .is_none_or(is_windows_apps_binary);
        if virtual_uwp || launch_is_protected_uwp || (exe_is_packaged && on_disk_launch_missing) {
            return AppExemption::UwpPackaged { aumid };
        }
    }

    if exe_leaf
        .as_deref()
        .is_some_and(|leaf| MULTI_WINDOW_BROWSER_EXES.contains(&leaf))
        || launch_leaf
            .as_deref()
            .is_some_and(|leaf| MULTI_WINDOW_BROWSER_EXES.contains(&leaf))
    {
        return AppExemption::MultiWindowBrowser;
    }

    AppExemption::None
}

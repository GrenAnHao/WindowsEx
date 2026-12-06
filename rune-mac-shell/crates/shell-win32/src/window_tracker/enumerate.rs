use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::{FILETIME, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, GetProcessTimes, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GA_ROOT, GW_OWNER, GWL_EXSTYLE, GetAncestor, GetClassNameW,
    GetClientRect, GetForegroundWindow, GetPropW, GetWindow, GetWindowLongPtrW, GetWindowRect,
    GetWindowThreadProcessId, InternalGetWindowText, IsIconic, IsWindow, IsWindowVisible,
    WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_EX_WINDOWEDGE,
};
use windows::core::{BOOL, HSTRING, Interface, PWSTR, w};

use crate::raii::OwnedHandle;
use crate::{
    ComGuard, PKEY_APP_USER_MODEL_ID, PKEY_APP_USER_MODEL_RELAUNCH_COMMAND, utf16_slice_to_string,
};

use super::system_status::filetime_to_u64;

/// Individual window belonging to a [`DockAppEntry`], exposed for Dock context menus
/// and multi-window switching.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockWindowItem {
    pub hwnd: isize,
    pub title: String,
    pub is_active: bool,
    pub is_minimized: bool,
}

/// Unified Dock application item representing either a pinned app, a running app, or both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockAppEntry {
    pub app_id: String,
    pub title: String,
    pub exe_path: Option<PathBuf>,
    pub launch_path: Option<PathBuf>,
    pub hwnds: Vec<isize>,
    pub windows: Vec<DockWindowItem>,
    pub is_pinned: bool,
    pub is_running: bool,
    pub is_active: bool,
    pub is_flashing: bool,
    /// Active unread badge count inferred from window titles + Action Center toasts (`0` = hidden).
    pub unread_count: u32,
    /// Monotonic discovery sequence for unpinned running apps (`0` for pinned slots).
    pub first_seen_seq: u64,
}

/// Active foreground application metadata for the macOS-style Top MenuBar.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ForegroundInfo {
    pub app_name: String,
    pub window_title: String,
    pub process_name: String,
    pub hwnd: isize,
}

/// Consistent snapshot of the live Dock model and foreground app.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DockSnapshot {
    pub apps: Vec<DockAppEntry>,
    pub foreground: ForegroundInfo,
    pub revision: u64,
}


/// Inputs to [`is_taskbar_eligible_window`] for pure, testable taskbar window filtering.
#[derive(Debug, Clone, Copy)]
pub struct WindowFilterInput<'a> {
    pub is_visible: bool,
    pub has_owner: bool,
    pub ex_style: u32,
    pub cloaked: u32,
    pub is_own_process: bool,
    pub class_name: &'a str,
}

/// Returns `true` when `hwnd` is an empty UWP/immersive shell host frame
/// (`ApplicationFrameWindow` or `Windows.UI.Core.CoreWindow`) lacking `WS_EX_WINDOWEDGE`.
#[inline]
pub fn is_empty_immersive_shell_host(class_name: &str, ex_style: u32) -> bool {
    matches!(
        class_name,
        "ApplicationFrameWindow" | "Windows.UI.Core.CoreWindow"
    ) && (ex_style & WS_EX_WINDOWEDGE.0) == 0
}

/// Returns `true` when Win32 marked `hwnd` with the `ITaskList_Deleted` window property (closing
/// or transitioning to background), matching ManagedShell's ghost-window exclusion rule.
#[inline]
pub fn has_tasklist_deleted_prop(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    let h = HWND(hwnd as *mut c_void);
    !unsafe { GetPropW(h, w!("ITaskList_Deleted")) }.is_invalid()
}

/// Extracts a normalized lowercase MSIX/UWP `PackageFamilyName` (`<Name>_<PublisherId>`) from
/// either an AUMID (e.g. `Microsoft.WindowsTerminal_8wekyb3d8bbwe!App` or
/// `shell:AppsFolder\...`) or a `\WindowsApps\<PackageFullName>\...` filesystem path.
pub fn extract_msix_package_family_name(aumid_or_path: &str) -> Option<String> {
    let trimmed = aumid_or_path.trim().trim_matches('"');
    if trimmed.is_empty() {
        return None;
    }
    let stripped = if let Some(rest) = trimmed
        .get(..17)
        .filter(|p| p.eq_ignore_ascii_case("shell:appsfolder\\"))
        .map(|_| &trimmed[17..])
    {
        rest.trim()
    } else {
        trimmed
    };
    let lower = stripped.to_ascii_lowercase().replace('/', "\\");

    if let Some((pkg, _)) = lower.split_once('!')
        && !pkg.contains('\\')
        && let Some((_, pub_hash)) = pkg.rsplit_once('_')
        && pub_hash.len() >= 11
        && pub_hash.chars().all(|c| c.is_ascii_alphanumeric())
    {
        return Some(pkg.to_string());
    }

    if let Some(after) = lower
        .split_once("\\windowsapps\\")
        .map(|(_, rest)| rest)
    {
        let folder = after.split('\\').next().unwrap_or("");
        let parts: Vec<&str> = folder.split('_').collect();
        if parts.len() >= 3
            && let (Some(name), Some(pub_hash)) = (parts.first(), parts.last())
            && !name.is_empty()
            && pub_hash.len() >= 11
            && pub_hash.chars().all(|c| c.is_ascii_alphanumeric())
        {
            return Some(format!("{name}_{pub_hash}"));
        }
    }

    None
}

/// Evaluates the exact Windows Taskbar visibility rules for a top-level window:
/// - Must be visible (`IsWindowVisible`)
/// - Must not belong to our own process
/// - Must not be DWM-cloaked (`DWMWA_CLOAKED != 0`, filters background UWP frames)
/// - Must not be `Shell_TrayWnd`, `Shell_SecondaryTrayWnd`, `Progman`, or `WorkerW`
/// - Must not be an empty UWP shell host (`ApplicationFrameWindow` / `CoreWindow` without `WS_EX_WINDOWEDGE`)
/// - Must not have `WS_EX_TOOLWINDOW`
/// - Must not have `WS_EX_NOACTIVATE` unless `WS_EX_APPWINDOW` is also set
/// - Must not have an owner (`GetWindow(GW_OWNER) != 0`) unless `WS_EX_APPWINDOW` is set
pub fn is_taskbar_eligible_window(input: &WindowFilterInput<'_>) -> bool {
    if !input.is_visible || input.is_own_process || input.cloaked != 0 {
        return false;
    }

    if matches!(
        input.class_name,
        "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "Progman" | "WorkerW"
    ) {
        return false;
    }

    if is_empty_immersive_shell_host(input.class_name, input.ex_style) {
        return false;
    }

    let is_app_window = (input.ex_style & WS_EX_APPWINDOW.0) != 0;
    let is_tool_window = (input.ex_style & WS_EX_TOOLWINDOW.0) != 0;
    let is_no_activate = (input.ex_style & WS_EX_NOACTIVATE.0) != 0;

    if is_tool_window {
        return false;
    }
    if is_no_activate && !is_app_window {
        return false;
    }
    if input.has_owner && !is_app_window {
        return false;
    }

    true
}

/// Evaluates [`is_taskbar_eligible_window`] together with ManagedShell's `ITaskList_Deleted`
/// window-property exclusion so closing/detaching ghost windows are rejected deterministically.
#[inline]
pub fn is_taskbar_eligible_window_with_props(
    input: &WindowFilterInput<'_>,
    has_tasklist_deleted: bool,
) -> bool {
    !has_tasklist_deleted && is_taskbar_eligible_window(input)
}

/// Parsed pinned taskbar `.lnk` shortcut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinnedShortcut {
    pub app_id: String,
    pub title: String,
    pub exe_path: Option<PathBuf>,
    pub launch_path: PathBuf,
    pub profile_directory: Option<String>,
}

/// Metadata collected for a single running taskbar-eligible window.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RunningWindowInfo {
    pub hwnd: isize,
    pub app_id: String,
    /// Window-level AppUserModelID (`SHGetPropertyStoreForWindow` -> `PKEY_AppUserModel_ID`).
    pub window_aumid: Option<String>,
    /// Process-level AppUserModelID (`GetApplicationUserModelId`).
    pub process_aumid: Option<String>,
    pub title: String,
    pub app_name: String,
    pub exe_path: Option<PathBuf>,
    pub profile_directory: Option<String>,
    pub is_minimized: bool,
}

/// Normalizes a path string for case-insensitive comparison across pinned `.lnk` and running EXEs.
pub fn normalize_path_key(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim();
    let without_ns = if let Some(unc) = trimmed
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| trimmed.strip_prefix(r"\??\UNC\"))
    {
        format!(r"\\{unc}")
    } else {
        trimmed
            .strip_prefix(r"\\?\")
            .or_else(|| trimmed.strip_prefix(r"\??\"))
            .unwrap_or(trimmed)
            .to_string()
    };
    let slash_norm = without_ns.replace('/', "\\");
    let has_unc_prefix = slash_norm.starts_with(r"\\");
    let mut collapsed = String::with_capacity(slash_norm.len());
    let mut prev_backslash = false;
    for (idx, ch) in slash_norm.chars().enumerate() {
        if ch == '\\' {
            if (idx < 2 && has_unc_prefix) || !prev_backslash {
                collapsed.push(ch);
            }
            prev_backslash = true;
        } else {
            collapsed.push(ch);
            prev_backslash = false;
        }
    }
    collapsed.to_lowercase()
}

pub(crate) fn normalize_app_id(id: &str) -> String {
    id.trim().to_lowercase()
}

/// Extracts `--profile-directory=<name>` from Chromium/Edge shortcut arguments or window
/// `PKEY_AppUserModel_RelaunchCommand`, returning a normalized lowercase key for multi-profile
/// pin isolation.
pub fn extract_profile_directory_arg(cmd_or_args: &str) -> Option<String> {
    let lower = cmd_or_args.to_ascii_lowercase();
    let needle = "--profile-directory";
    let idx = lower.find(needle)?;
    let mut rest = &cmd_or_args[idx + needle.len()..];
    rest = rest.trim_start();
    if let Some(after_eq) = rest.strip_prefix('=') {
        rest = after_eq.trim_start();
    } else if rest.is_empty() {
        return None;
    }
    let val = if let Some(after_q) = rest.strip_prefix('"') {
        let end = after_q.find('"').unwrap_or(after_q.len());
        &after_q[..end]
    } else if let Some(after_sq) = rest.strip_prefix('\'') {
        let end = after_sq.find('\'').unwrap_or(after_sq.len());
        &after_sq[..end]
    } else {
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        &rest[..end]
    };
    let normalized = val.trim().to_ascii_lowercase();
    (!normalized.is_empty()).then_some(normalized)
}

/// Extracts the target executable filename from Squirrel `Update.exe` shortcut arguments
/// (e.g. `--processStart Discord.exe`, `--processStart="GitHub Desktop.exe"`), returning a
/// lowercase normalized executable filename.
pub fn extract_squirrel_process_start_arg(cmd_or_args: &str) -> Option<String> {
    let bytes = cmd_or_args.as_bytes();
    let lower = cmd_or_args.to_ascii_lowercase();
    let needle = "--processstart";
    let mut search_from = 0usize;

    while let Some(rel_idx) = lower[search_from..].find(needle) {
        let idx = search_from + rel_idx;
        let after_idx = idx + needle.len();
        search_from = after_idx;

        let boundary_before = idx == 0 || bytes[idx - 1].is_ascii_whitespace();
        if !boundary_before {
            continue;
        }
        let &next_b = bytes.get(after_idx)?;
        if next_b != b'=' && !next_b.is_ascii_whitespace() {
            continue;
        }

        let mut rest = cmd_or_args[after_idx..].trim_start();
        if let Some(after_eq) = rest.strip_prefix('=') {
            rest = after_eq.trim_start();
        }
        if rest.is_empty() {
            return None;
        }

        let raw_val = if let Some(after_q) = rest.strip_prefix('"') {
            let end = after_q.find('"').unwrap_or(after_q.len());
            &after_q[..end]
        } else if let Some(after_sq) = rest.strip_prefix('\'') {
            let end = after_sq.find('\'').unwrap_or(after_sq.len());
            &after_sq[..end]
        } else {
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            let token = &rest[..end];
            if token.starts_with('-') {
                return None;
            }
            token
        };

        let trimmed = raw_val.trim();
        if trimmed.is_empty() {
            return None;
        }
        let leaf = trimmed
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or(trimmed)
            .trim()
            .to_ascii_lowercase();
        if !leaf.is_empty() {
            return Some(leaf);
        }
    }
    None
}

/// Returns `true` when `pin_exe` is a Squirrel `Update.exe` launcher stub inside directory `D`
/// and `win_exe` resides inside an immediate versioned subdirectory `D\app-*\*.exe`, matching
/// `process_start` (`--processStart <exe>`) when provided.
pub fn squirrel_stub_matches(
    pin_exe: &Path,
    process_start: Option<&str>,
    win_exe: &Path,
) -> bool {
    let norm_pin = normalize_path_key(pin_exe);
    let norm_win = normalize_path_key(win_exe);
    if norm_pin.is_empty() || norm_win.is_empty() {
        return false;
    }

    let pin_path = Path::new(&norm_pin);
    let Some(pin_file) = pin_path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if pin_file != "update.exe" {
        return false;
    }
    let Some(pin_dir) = pin_path.parent() else {
        return false;
    };
    // Require at least `<drive>\<dir>\update.exe` (reject bare drive roots like `c:\update.exe`).
    if pin_dir.parent().is_none() || pin_dir.file_name().is_none() {
        return false;
    }

    let win_path = Path::new(&norm_win);
    let Some(win_file) = win_path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if !win_file.ends_with(".exe") || win_file == "update.exe" {
        return false;
    }

    let Some(win_app_dir) = win_path.parent() else {
        return false;
    };
    let Some(app_dir_name) = win_app_dir.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if !app_dir_name.starts_with("app-") || app_dir_name.len() <= 4 {
        return false;
    }

    let Some(win_parent_dir) = win_app_dir.parent() else {
        return false;
    };
    if win_parent_dir != pin_dir {
        return false;
    }

    if let Some(expected_raw) = process_start {
        let expected = expected_raw
            .trim()
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if !expected.is_empty() {
            let expected_stem = expected.strip_suffix(".exe").unwrap_or(&expected);
            let win_stem = win_file.strip_suffix(".exe").unwrap_or(win_file);
            return win_file == expected || win_stem == expected_stem;
        }
    }

    true
}

fn known_alias_family_stem(raw_stem: &str) -> Option<&'static str> {
    let lower = raw_stem.trim().to_ascii_lowercase();
    let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
    match stem {
        "wt" | "windowsterminal" | "windowsterminalpreview" => Some("windowsterminal"),
        "weixin" | "wechat" | "wechatappex" | "weixinappex" | "wechatplayer" | "wechatbrowser" => {
            Some("weixin")
        }
        _ => None,
    }
}

/// Maps Windows launcher/host/alias executable stems to a canonical application family key so
/// launcher pins (`wt.exe`, `WeChat.exe`, etc.) unify seamlessly with real runtime host windows
/// (`WindowsTerminal.exe`, `Weixin.exe`).
pub fn canonical_app_family_stem(raw_stem: &str) -> String {
    let lower = raw_stem.trim().to_ascii_lowercase();
    let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
    match stem {
        "wt" | "windowsterminal" | "windowsterminalpreview" => "windowsterminal".to_string(),
        "weixin" | "wechat" | "wechatappex" | "weixinappex" | "wechatplayer"
        | "wechatbrowser" => "weixin".to_string(),
        _ => stem.to_string(),
    }
}

fn aumid_package_family(norm_id: &str) -> Option<&str> {
    let (pkg, _) = norm_id.split_once('!')?;
    (!pkg.is_empty()).then_some(pkg)
}

fn aumid_family_stem(norm_id: &str) -> Option<String> {
    if norm_id.contains("microsoft.windowsterminal") {
        return Some("windowsterminal".to_string());
    }
    if norm_id.contains("tencent.weixin") || norm_id.contains("tencent.wechat") {
        return Some("weixin".to_string());
    }
    None
}

fn is_generic_container_dir(dir_name: &str) -> bool {
    matches!(
        dir_name,
        "" | "windows"
            | "system32"
            | "syswow64"
            | "winsxs"
            | "program files"
            | "program files (x86)"
            | "programdata"
            | "common files"
            | "users"
            | "appdata"
            | "local"
            | "roaming"
            | "programs"
            | "windowsapps"
            | "microsoft"
            | "tencent"
            | "google"
            | "adobe"
            | "jetbrains"
            | "bin"
            | "app"
            | "resources"
            | "desktop"
            | "downloads"
            | "temp"
            | "tmp"
            | "public"
            | "apps"
            | "tools"
            | "games"
            | "software"
    )
}

fn is_generic_wrapper_stem(stem: &str) -> bool {
    matches!(
        stem,
        "update" | "updater" | "setup" | "uninstall" | "installer" | "bootstrapper" | "launcher"
    )
}

pub fn extract_app_install_dirs(norm_path: &str) -> Vec<String> {
    let p = Path::new(norm_path);
    let mut dirs = Vec::new();
    for anc in p.ancestors().skip(1).take(3) {
        let Some(leaf) = anc.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if is_generic_container_dir(leaf) {
            continue;
        }
        // Require at least `<drive>\<dir>` depth so bare drive roots never match.
        if anc.parent().is_none() {
            continue;
        }
        let key = normalize_path_key(anc);
        if !key.is_empty() && !dirs.contains(&key) {
            dirs.push(key);
        }
    }
    dirs
}

/// Normalizes known helper/CEF executables (such as `steamwebhelper.exe` -> `steam.exe`,
/// or `*webhelper.exe` / `*helper.exe` alongside a sibling/ancestor main executable) into
/// their parent application's canonical executable path so helper windows NEVER create
/// duplicate Dock icons.
pub fn normalize_helper_exe_path(exe_path: &Path) -> Option<PathBuf> {
    let file_name = exe_path.file_name()?.to_str()?;
    let lower_name = file_name.to_ascii_lowercase();
    let stem = lower_name.strip_suffix(".exe")?;

    // 1. Well-known CEF/webhelper mapping: Steam (`.../Steam/bin/cef/.../steamwebhelper.exe` -> `.../Steam/steam.exe`)
    if stem == "steamwebhelper" {
        for anc in exe_path.ancestors().skip(1) {
            if anc
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("steam"))
            {
                return Some(anc.join("steam.exe"));
            }
        }
        if let Some(parent) = exe_path.parent() {
            return Some(parent.join("steam.exe"));
        }
    }

    // 2. Generic helper executable suffix stripping (`*webhelper.exe`, `*helper.exe`, etc.)
    let base_stem = [
        "_webhelper",
        "-webhelper",
        "webhelper",
        "_helper",
        "-helper",
        "helper",
    ]
    .iter()
    .find_map(|suffix| stem.strip_suffix(suffix))
    .filter(|base| base.len() >= 2)?;

    let parent_exe_name = format!("{base_stem}.exe");

    // Probe parent & up to 3 ancestor directories on disk for the real parent executable.
    for anc in exe_path.ancestors().skip(1).take(4) {
        let candidate = anc.join(&parent_exe_name);
        if candidate.exists() {
            return Some(candidate);
        }
    }

    // Also handle virtual/test paths where an ancestor folder name matches `base_stem`
    // (e.g. `C:\Apps\Foo\bin\foohelper.exe` -> `C:\Apps\Foo\foo.exe`).
    for anc in exe_path.ancestors().skip(1).take(4) {
        if anc
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case(base_stem))
        {
            return Some(anc.join(&parent_exe_name));
        }
    }

    None
}

fn helper_base_stem(exe_path: &Path) -> Option<String> {
    let stem = exe_path
        .file_stem()
        .and_then(|s| s.to_str())?
        .to_ascii_lowercase();
    if stem == "steamwebhelper" {
        return Some("steam".to_string());
    }
    [
        "_webhelper",
        "-webhelper",
        "webhelper",
        "_helper",
        "-helper",
        "helper",
    ]
    .iter()
    .find_map(|suffix| stem.strip_suffix(suffix))
    .filter(|base| base.len() >= 2)
    .map(ToString::to_string)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct LnkResolvedMeta {
    exe_path: Option<PathBuf>,
    aumid: Option<String>,
    profile_directory: Option<String>,
    squirrel_process_start: Option<String>,
}

fn normalize_optional_profile(profile: Option<&str>) -> Option<String> {
    profile
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
}

fn normalize_optional_aumid(aumid: Option<&str>) -> Option<String> {
    aumid.map(normalize_app_id).filter(|s| !s.is_empty())
}

fn exe_stem_lowercase(path: &Path) -> Option<String> {
    let norm = normalize_path_key(path);
    Path::new(&norm)
        .file_stem()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .filter(|s| !s.is_empty())
}

fn is_squirrel_update_exe_path(path: &Path) -> bool {
    let norm = normalize_path_key(path);
    Path::new(&norm)
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n == "update.exe")
}

fn collect_pin_exe_paths<'a>(
    pin: &'a PinnedShortcut,
    resolved: &'a LnkResolvedMeta,
) -> Vec<&'a Path> {
    let mut paths: Vec<&'a Path> = Vec::with_capacity(3);
    if let Some(p) = pin.exe_path.as_deref() {
        paths.push(p);
    }
    if let Some(p) = resolved.exe_path.as_deref() {
        paths.push(p);
    }
    if pin
        .launch_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
    {
        paths.push(pin.launch_path.as_path());
    }
    paths
}

/// Resolved shortcut metadata extracted from an on-disk `.lnk` file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShortcutTargetMeta {
    pub exe_path: Option<PathBuf>,
    pub aumid: Option<String>,
    pub profile_directory: Option<String>,
    pub squirrel_process_start: Option<String>,
}

/// Resolves executable target, AUMID, Chromium `--profile-directory`, and Squirrel
/// `--processStart` metadata from `launch_path` when it points to an on-disk `.lnk`.
pub fn resolve_shortcut_target_meta(launch_path: &Path) -> ShortcutTargetMeta {
    let meta = resolve_lnk_if_existing(launch_path);
    ShortcutTargetMeta {
        exe_path: meta.exe_path,
        aumid: meta.aumid,
        profile_directory: meta.profile_directory,
        squirrel_process_start: meta.squirrel_process_start,
    }
}

fn resolve_lnk_if_existing(launch_path: &Path) -> LnkResolvedMeta {
    let is_lnk = launch_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("lnk"));
    if is_lnk && launch_path.exists() {
        let _com = ComGuard::init_sta();
        resolve_lnk_target(launch_path)
    } else {
        LnkResolvedMeta::default()
    }
}

fn pinned_match_score_with_resolved(
    pin: &PinnedShortcut,
    resolved: &LnkResolvedMeta,
    win: &RunningWindowInfo,
) -> u8 {
    let pin_profile = normalize_optional_profile(
        pin.profile_directory
            .as_deref()
            .or(resolved.profile_directory.as_deref()),
    );
    let win_profile = normalize_optional_profile(win.profile_directory.as_deref());

    let pin_raw_exes = collect_pin_exe_paths(pin, resolved);
    let pin_norm_exes: Vec<String> = pin_raw_exes
        .iter()
        .map(|p| normalize_path_key(p))
        .filter(|s| !s.is_empty())
        .collect();

    let helper_parent_exe = win.exe_path.as_deref().and_then(normalize_helper_exe_path);
    let mut win_raw_exes: Vec<&Path> = Vec::with_capacity(2);
    if let Some(p) = helper_parent_exe.as_deref() {
        win_raw_exes.push(p);
    }
    if let Some(p) = win.exe_path.as_deref() {
        win_raw_exes.push(p);
    }
    let win_norm_exes: Vec<String> = win_raw_exes
        .iter()
        .map(|p| normalize_path_key(p))
        .filter(|s| !s.is_empty())
        .collect();

    let exact_exe_match = pin_norm_exes
        .iter()
        .any(|pe| win_norm_exes.iter().any(|we| we == pe));

    // Tier 4: Same normalized executable path/stem AND both expose matching non-empty `profile_directory`.
    // Profile-pinned shortcuts strictly reject windows from other profiles or without matching profile.
    if let Some(ref p_prof) = pin_profile {
        let profiles_equal = win_profile.as_deref() == Some(p_prof.as_str());
        if !profiles_equal {
            return 0;
        }
        let stem_match = exact_exe_match
            || pin_raw_exes.iter().any(|pe| {
                exe_stem_lowercase(pe)
                    .filter(|st| !is_generic_wrapper_stem(st))
                    .is_some_and(|pst| {
                        win_raw_exes
                            .iter()
                            .any(|we| exe_stem_lowercase(we).as_deref() == Some(pst.as_str()))
                    })
            });
        return if stem_match { 4 } else { 0 };
    }

    let pin_norm_id = normalize_optional_aumid(Some(&pin.app_id));
    let lnk_norm_aumid = normalize_optional_aumid(resolved.aumid.as_deref());
    let pin_matches_aumid = |candidate: &str| -> bool {
        pin_norm_id.as_deref() == Some(candidate) || lnk_norm_aumid.as_deref() == Some(candidate)
    };

    // Tier 3: Window-level AUMID matches pin's AUMID.
    let win_aumid = normalize_optional_aumid(win.window_aumid.as_deref());
    if let Some(ref wa) = win_aumid {
        if pin_matches_aumid(wa) {
            return 3;
        }
    } else {
        // Tier 2: Process-level AUMID matches pin's AUMID strictly when `window_aumid` is `None`.
        let proc_aumid = normalize_optional_aumid(win.process_aumid.as_deref());
        if let Some(ref pa) = proc_aumid
            && pin_matches_aumid(pa)
        {
            return 2;
        }
    }

    // Tier 1: Exact normalized executable path OR Squirrel `Update.exe` launcher stub (`D\app-*\*.exe`).
    if exact_exe_match {
        return 1;
    }
    let squirrel_match = pin_raw_exes.iter().any(|pe| {
        win_raw_exes.iter().any(|we| {
            squirrel_stub_matches(pe, resolved.squirrel_process_start.as_deref(), we)
        })
    });
    if squirrel_match {
        return 1;
    }

    0
}

/// Secondary compatibility matcher invoked ONLY when no pin achieved a primary 4-tier score (`> 0`).
/// Handles Windows launcher/host aliases (`wt.exe` <-> `WindowsTerminal.exe`, `Weixin` <-> `WeChat`),
/// UWP package family matching, helper base stems, and shared dedicated install directories,
/// while excluding profile-scoped pins and Squirrel `Update.exe` stubs.
fn fallback_pinned_match_score_with_resolved(
    pin: &PinnedShortcut,
    resolved: &LnkResolvedMeta,
    win: &RunningWindowInfo,
) -> u8 {
    let pin_profile = normalize_optional_profile(
        pin.profile_directory
            .as_deref()
            .or(resolved.profile_directory.as_deref()),
    );
    if pin_profile.is_some() {
        return 0;
    }

    let pin_raw_exes = collect_pin_exe_paths(pin, resolved);
    if pin_raw_exes.iter().any(|p| is_squirrel_update_exe_path(p)) {
        return 0;
    }

    let win_effective_aumid = normalize_optional_aumid(win.window_aumid.as_deref())
        .or_else(|| normalize_optional_aumid(win.process_aumid.as_deref()))
        .or_else(|| normalize_optional_aumid(Some(&win.app_id)));

    // Fallback tier 3: MSIX / UWP package family (`pkg!...` or `\WindowsApps\<Pkg>_...`).
    let mut win_pfns: Vec<String> = Vec::new();
    if let Some(ref w_id) = win_effective_aumid {
        if let Some(w_pkg) = aumid_package_family(w_id) {
            win_pfns.push(w_pkg.to_string());
        }
        if let Some(pfn) = extract_msix_package_family_name(w_id)
            && !win_pfns.contains(&pfn)
        {
            win_pfns.push(pfn);
        }
    }
    if let Some(pfn) = win
        .exe_path
        .as_deref()
        .and_then(|p| extract_msix_package_family_name(&p.to_string_lossy()))
        && !win_pfns.contains(&pfn)
    {
        win_pfns.push(pfn);
    }
    if !win_pfns.is_empty() {
        let mut pin_pfns: Vec<String> = Vec::new();
        for cand in [
            normalize_optional_aumid(Some(&pin.app_id)),
            normalize_optional_aumid(resolved.aumid.as_deref()),
        ]
        .into_iter()
        .flatten()
        {
            if let Some(pkg) = aumid_package_family(&cand) {
                pin_pfns.push(pkg.to_string());
            }
            if let Some(pfn) = extract_msix_package_family_name(&cand)
                && !pin_pfns.contains(&pfn)
            {
                pin_pfns.push(pfn);
            }
        }
        for p in &pin_raw_exes {
            if let Some(pfn) = extract_msix_package_family_name(&p.to_string_lossy())
                && !pin_pfns.contains(&pfn)
            {
                pin_pfns.push(pfn);
            }
        }
        if pin_pfns.iter().any(|p| win_pfns.contains(p)) {
            return 3;
        }
    }

    // Fallback tier 2: Explicit known Windows launcher/host alias families (`wt`/`windowsterminal`, `weixin`/`wechat`).
    let helper_parent_exe = win.exe_path.as_deref().and_then(normalize_helper_exe_path);
    let win_effective_exe = helper_parent_exe.as_deref().or(win.exe_path.as_deref());
    let win_alias_fam = win_effective_exe
        .and_then(exe_stem_lowercase)
        .and_then(|st| known_alias_family_stem(&st))
        .or_else(|| {
            win_effective_aumid
                .as_deref()
                .and_then(aumid_family_stem)
                .and_then(|s| known_alias_family_stem(&s))
        });

    if let Some(w_fam) = win_alias_fam {
        let pin_alias_matches = pin_raw_exes.iter().any(|p| {
            exe_stem_lowercase(p).and_then(|st| known_alias_family_stem(&st)) == Some(w_fam)
        }) || normalize_optional_aumid(Some(&pin.app_id))
            .as_deref()
            .and_then(aumid_family_stem)
            .and_then(|s| known_alias_family_stem(&s))
            == Some(w_fam)
            || normalize_optional_aumid(resolved.aumid.as_deref())
                .as_deref()
                .and_then(aumid_family_stem)
                .and_then(|s| known_alias_family_stem(&s))
                == Some(w_fam);
        if pin_alias_matches {
            return 2;
        }
    }

    // Fallback tier 1: Helper base stem or shared dedicated app install directory.
    let helper_stem = win.exe_path.as_deref().and_then(helper_base_stem);
    if let Some(ref hs) = helper_stem
        && !is_generic_wrapper_stem(hs)
        && pin_raw_exes
            .iter()
            .any(|p| exe_stem_lowercase(p).as_deref() == Some(hs.as_str()))
    {
        return 1;
    }

    let win_norm_exe = win
        .exe_path
        .as_deref()
        .or(win_effective_exe)
        .map(normalize_path_key);
    if let Some(ref w_norm) = win_norm_exe
        && !w_norm.is_empty()
    {
        let win_dirs = extract_app_install_dirs(w_norm);
        if !win_dirs.is_empty() {
            let shares_dir = pin_raw_exes.iter().any(|pe| {
                let p_norm = normalize_path_key(pe);
                extract_app_install_dirs(&p_norm)
                    .iter()
                    .any(|pd| win_dirs.contains(pd))
            });
            if shares_dir {
                return 1;
            }
        }
    }

    0
}

fn select_unique_max_index(scores: impl Iterator<Item = (usize, u8)>) -> (u8, Option<usize>) {
    let mut best_score = 0u8;
    let mut best_idx = None;
    let mut tied = false;

    for (idx, score) in scores {
        if score == 0 {
            continue;
        }
        if score > best_score {
            best_score = score;
            best_idx = Some(idx);
            tied = false;
        } else if score == best_score {
            tied = true;
        }
    }

    if best_score == 0 || tied {
        (best_score, None)
    } else {
        (best_score, best_idx)
    }
}

fn best_pinned_match_with_resolved(
    pinned: &[PinnedShortcut],
    resolved_meta: &[LnkResolvedMeta],
    win: &RunningWindowInfo,
) -> Option<usize> {
    let (primary_max, primary_winner) = select_unique_max_index(
        pinned
            .iter()
            .zip(resolved_meta.iter())
            .enumerate()
            .map(|(idx, (pin, meta))| (idx, pinned_match_score_with_resolved(pin, meta, win))),
    );
    if primary_max > 0 {
        // Strict anti-ambiguity: if 2+ pins tied for `primary_max`, `primary_winner` is `None`.
        return primary_winner;
    }

    let (_, fallback_winner) = select_unique_max_index(
        pinned
            .iter()
            .zip(resolved_meta.iter())
            .enumerate()
            .map(|(idx, (pin, meta))| {
                (idx, fallback_pinned_match_score_with_resolved(pin, meta, win))
            }),
    );
    fallback_winner
}

/// Evaluates the deterministic 4-tier anti-ambiguity match score (`0..=4`) between a pinned Dock
/// shortcut and a running window:
///
/// - `4`: Same normalized executable path/stem AND both expose matching non-empty `profile_directory`.
/// - `3`: `win.window_aumid` equals `pin`'s normalized AUMID.
/// - `2`: `win.window_aumid` is `None` AND `win.process_aumid` equals `pin`'s normalized AUMID.
/// - `1`: Normalized executable path matches OR Squirrel `Update.exe` launcher stub (`D\app-*\*.exe`,
///   honoring `--processStart <exe>` when present in the `.lnk`) matches.
/// - `0`: No direct 4-tier match (or conflicting `profile_directory` on a profile-pinned shortcut).
pub fn pinned_match_score(pin: &PinnedShortcut, win: &RunningWindowInfo) -> u8 {
    let resolved = resolve_lnk_if_existing(&pin.launch_path);
    pinned_match_score_with_resolved(pin, &resolved, win)
}

/// Selects the unique maximum-scoring pinned slot index for `win` across `0..pinned.len()`.
///
/// Returns `None` if no pin matches OR if two or more pins tie for the highest specificity score,
/// ensuring ambiguous windows land cleanly in the unpinned zone rather than attaching arbitrarily.
pub fn best_pinned_match(pinned: &[PinnedShortcut], win: &RunningWindowInfo) -> Option<usize> {
    let resolved_meta: Vec<LnkResolvedMeta> = pinned
        .iter()
        .map(|pin| resolve_lnk_if_existing(&pin.launch_path))
        .collect();
    best_pinned_match_with_resolved(pinned, &resolved_meta, win)
}

/// Persistent order & slot tracker enforcing strict macOS Dock slot invariants:
///
/// 1. Pinned apps (`0..pinned.len()`) keep the exact array index from `dock_pins.json` at all times,
///    never reordering on launch, focus, Z-order changes, or window close.
/// 2. Running HWNDs bind back to their owning pinned slot via 4-tier anti-ambiguity specificity
///    scoring (`pinned_match_score` + unique-max tie rejection in `best_pinned_match`), covering
///    Chromium multi-profile isolation, window/process AUMID priority, normalized paths, Squirrel
///    `Update.exe` stubs, and Windows launcher/host aliases.
/// 3. Unpinned running apps always trail behind all pinned slots (before the Trash divider) sorted
///    strictly ascending by their monotonic first-discovery sequence `first_seen_seq`, never by
///    real-time `EnumWindows` focus Z-order.
#[derive(Debug, Default)]
pub struct DockOrderTracker {
    next_seq: u64,
    unpinned_first_seen: HashMap<String, u64>,
    lnk_target_cache: HashMap<PathBuf, LnkResolvedMeta>,
}

impl DockOrderTracker {
    /// Creates a new [`DockOrderTracker`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the number of cached pinned `.lnk` target entries currently retained.
    #[doc(hidden)]
    pub fn cached_lnk_count(&self) -> usize {
        self.lnk_target_cache.len()
    }

    fn resolve_pin_lnk_cached(&mut self, launch_path: &Path) -> LnkResolvedMeta {
        if let Some(cached) = self.lnk_target_cache.get(launch_path) {
            return cached.clone();
        }
        let resolved = resolve_lnk_if_existing(launch_path);
        self.lnk_target_cache
            .insert(launch_path.to_path_buf(), resolved.clone());
        resolved
    }

    /// Merges pinned shortcuts and currently running windows while holding pinned slot order and
    /// unpinned discovery order 100% invariant.
    pub fn merge(
        &mut self,
        pinned: &[PinnedShortcut],
        running: &[RunningWindowInfo],
        foreground_hwnd: isize,
        flashing_hwnds: &HashSet<isize>,
    ) -> Vec<DockAppEntry> {
        self.merge_with_recents(pinned, &[], running, foreground_hwnd, flashing_hwnds)
    }

    /// Merges pinned shortcuts, persisted Recent Apps (`recents`, placed before newly opened
    /// unpinned windows so launching a recent app reuses its exact slot in place), and live running
    /// windows while holding pinned slot order `0..pinned.len()` 100% invariant.
    #[allow(clippy::too_many_lines)]
    pub fn merge_with_recents(
        &mut self,
        pinned: &[PinnedShortcut],
        recents: &[crate::dock_store::RecentAppRecord],
        running: &[RunningWindowInfo],
        foreground_hwnd: isize,
        flashing_hwnds: &HashSet<isize>,
    ) -> Vec<DockAppEntry> {
        let mut pinned_entries: Vec<DockAppEntry> = Vec::with_capacity(pinned.len());
        let mut resolved_meta: Vec<LnkResolvedMeta> = Vec::with_capacity(pinned.len());

        for p in pinned {
            let meta = self.resolve_pin_lnk_cached(&p.launch_path);
            let effective_pin_exe = p.exe_path.clone().or_else(|| meta.exe_path.clone());
            let norm_id = normalize_app_id(&p.app_id);

            pinned_entries.push(DockAppEntry {
                app_id: if norm_id.is_empty() {
                    effective_pin_exe
                        .as_deref()
                        .map(normalize_path_key)
                        .unwrap_or_else(|| normalize_path_key(&p.launch_path))
                } else {
                    norm_id
                },
                title: p.title.clone(),
                exe_path: effective_pin_exe,
                launch_path: Some(p.launch_path.clone()),
                hwnds: Vec::new(),
                windows: Vec::new(),
                is_pinned: true,
                is_running: false,
                is_active: false,
                is_flashing: false,
                unread_count: 0,
                first_seen_seq: 0,
            });
            resolved_meta.push(meta);
        }

        if !self.lnk_target_cache.is_empty() {
            self.lnk_target_cache
                .retain(|path, _| pinned.iter().any(|p| p.launch_path == *path));
        }

        let mut unpinned_entries: Vec<DockAppEntry> = Vec::new();
        let mut unpinned_id_to_idx: HashMap<String, usize> = HashMap::new();
        let mut unpinned_pfn_to_idx: HashMap<String, usize> = HashMap::new();
        let mut unpinned_exe_to_idx: HashMap<String, usize> = HashMap::new();
        let mut unpinned_stem_to_idx: HashMap<String, usize> = HashMap::new();
        let mut active_unpinned_keys: HashSet<String> = HashSet::new();

        // Seed non-pinned recent apps first so launching a recent app attaches to its exact slot
        // in place without jumping or creating a duplicate icon.
        let mut seeded_recent_count = 0usize;
        for rec in recents.iter().take(crate::dock_store::MAX_RECENT_APPS) {
            let rec_id = normalize_app_id(&rec.app_id);
            if rec_id.is_empty() {
                continue;
            }
            let rec_norm_exe = rec.exe_path.as_deref().map(normalize_path_key);
            let is_already_pinned = pinned_entries.iter().any(|pe| {
                normalize_app_id(&pe.app_id) == rec_id
                    || (!rec_id.contains("::profile=")
                        && rec_norm_exe.as_ref().is_some_and(|re| {
                            !re.is_empty()
                                && pe
                                    .exe_path
                                    .as_deref()
                                    .is_some_and(|p| normalize_path_key(p) == *re)
                        }))
            });
            if is_already_pinned || unpinned_id_to_idx.contains_key(&rec_id) {
                continue;
            }

            let idx = unpinned_entries.len();
            unpinned_id_to_idx.insert(rec_id.clone(), idx);
            if !rec_id.contains("::profile=") {
                if let Some(ref exe) = rec_norm_exe
                    && !exe.is_empty()
                {
                    unpinned_exe_to_idx.entry(exe.clone()).or_insert(idx);
                }
                if let Some(stem) = rec
                    .exe_path
                    .as_deref()
                    .and_then(|p| p.file_stem())
                    .and_then(|s| s.to_str())
                {
                    let fstem = canonical_app_family_stem(&stem.to_ascii_lowercase());
                    if !fstem.is_empty() && !is_generic_wrapper_stem(&fstem) {
                        unpinned_stem_to_idx.entry(fstem).or_insert(idx);
                    }
                }
            }
            active_unpinned_keys.insert(rec_id.clone());
            unpinned_entries.push(DockAppEntry {
                app_id: rec_id,
                title: rec.title.clone(),
                exe_path: rec.exe_path.clone(),
                launch_path: rec.launch_path.clone().or_else(|| rec.exe_path.clone()),
                hwnds: Vec::new(),
                windows: Vec::new(),
                is_pinned: false,
                is_running: false,
                is_active: false,
                is_flashing: false,
                unread_count: 0,
                first_seen_seq: 0,
            });
            seeded_recent_count += 1;
        }

        for w in running {
            let helper_parent_exe = w.exe_path.as_deref().and_then(normalize_helper_exe_path);
            let is_helper = helper_parent_exe.is_some();
            let effective_exe = helper_parent_exe.or_else(|| w.exe_path.clone());

            let win_aumid = normalize_optional_aumid(w.window_aumid.as_deref());
            let proc_aumid = normalize_optional_aumid(w.process_aumid.as_deref());
            let norm_id = win_aumid
                .clone()
                .or_else(|| proc_aumid.clone())
                .unwrap_or_else(|| normalize_app_id(&w.app_id));
            let win_aumid_fam = aumid_family_stem(&norm_id);
            let norm_exe = effective_exe.as_deref().map(normalize_path_key);
            let raw_norm_exe = w.exe_path.as_deref().map(normalize_path_key);
            let win_pfn = win_aumid
                .as_deref()
                .and_then(extract_msix_package_family_name)
                .or_else(|| proc_aumid.as_deref().and_then(extract_msix_package_family_name))
                .or_else(|| extract_msix_package_family_name(&norm_id))
                .or_else(|| norm_exe.as_deref().and_then(extract_msix_package_family_name))
                .or_else(|| raw_norm_exe.as_deref().and_then(extract_msix_package_family_name));
            let helper_stem = w.exe_path.as_deref().and_then(helper_base_stem);
            let raw_stem = effective_exe
                .as_deref()
                .and_then(|p| p.file_stem())
                .and_then(|s| s.to_str())
                .map(|s| s.to_ascii_lowercase());
            let fam_stem = raw_stem
                .as_deref()
                .map(canonical_app_family_stem)
                .or(win_aumid_fam);
            let win_profile = normalize_optional_profile(w.profile_directory.as_deref());

            let matched_pin_idx = best_pinned_match_with_resolved(pinned, &resolved_meta, w);

            let target_entry = if let Some(pin_idx) = matched_pin_idx {
                &mut pinned_entries[pin_idx]
            } else {
                let profile_key = win_profile.as_ref().and_then(|prof| {
                    norm_exe
                        .as_deref()
                        .or(raw_norm_exe.as_deref())
                        .map(|exe| format!("{exe}::profile={prof}"))
                });
                let matched_unpinned_idx = if let Some(ref pk) = profile_key {
                    unpinned_id_to_idx.get(pk).copied()
                } else {
                    (!norm_id.is_empty())
                        .then(|| unpinned_id_to_idx.get(&norm_id).copied())
                        .flatten()
                        .or_else(|| {
                            win_pfn
                                .as_ref()
                                .and_then(|pfn| unpinned_pfn_to_idx.get(pfn).copied())
                        })
                        .or_else(|| {
                            norm_exe
                                .as_ref()
                                .and_then(|exe| unpinned_exe_to_idx.get(exe).copied())
                        })
                        .or_else(|| {
                            raw_norm_exe
                                .as_ref()
                                .and_then(|exe| unpinned_exe_to_idx.get(exe).copied())
                        })
                        .or_else(|| {
                            helper_stem
                                .as_ref()
                                .and_then(|st| unpinned_stem_to_idx.get(st).copied())
                        })
                        .or_else(|| {
                            fam_stem
                                .as_ref()
                                .and_then(|st| unpinned_stem_to_idx.get(st).copied())
                        })
                };

                let uidx = match matched_unpinned_idx {
                    Some(existing) => existing,
                    None => {
                        let canonical_id = if let Some(pk) = profile_key.clone() {
                            pk
                        } else if !norm_id.is_empty() && (win_aumid.is_some() || proc_aumid.is_some()) {
                            norm_id.clone()
                        } else if is_helper {
                            norm_exe
                                .clone()
                                .filter(|s| !s.is_empty())
                                .or_else(|| (!norm_id.is_empty()).then_some(norm_id.clone()))
                                .unwrap_or_else(|| format!("hwnd:{}", w.hwnd))
                        } else if !norm_id.is_empty() {
                            norm_id.clone()
                        } else if let Some(ref exe) = norm_exe {
                            exe.clone()
                        } else {
                            format!("hwnd:{}", w.hwnd)
                        };

                        let seq = if let Some(&existing_seq) =
                            self.unpinned_first_seen.get(&canonical_id)
                        {
                            existing_seq
                        } else {
                            self.next_seq = self.next_seq.saturating_add(1);
                            self.unpinned_first_seen
                                .insert(canonical_id.clone(), self.next_seq);
                            self.next_seq
                        };
                        active_unpinned_keys.insert(canonical_id.clone());

                        let new_idx = unpinned_entries.len();
                        if profile_key.is_some() {
                            unpinned_id_to_idx
                                .entry(canonical_id.clone())
                                .or_insert(new_idx);
                        } else {
                            if !norm_id.is_empty() {
                                unpinned_id_to_idx.entry(norm_id.clone()).or_insert(new_idx);
                            }
                            if let Some(ref pfn) = win_pfn
                                && !pfn.is_empty()
                            {
                                unpinned_pfn_to_idx.entry(pfn.clone()).or_insert(new_idx);
                            }
                            if let Some(ref exe) = norm_exe
                                && !exe.is_empty()
                            {
                                unpinned_exe_to_idx.entry(exe.clone()).or_insert(new_idx);
                            }
                            if let Some(ref raw_exe) = raw_norm_exe
                                && !raw_exe.is_empty()
                            {
                                unpinned_exe_to_idx
                                    .entry(raw_exe.clone())
                                    .or_insert(new_idx);
                            }
                            if let Some(ref fstem) = fam_stem {
                                unpinned_stem_to_idx.entry(fstem.clone()).or_insert(new_idx);
                            }
                        }

                        let entry_title = if is_helper {
                            friendly_app_name(effective_exe.as_deref(), &w.title)
                        } else if !w.app_name.is_empty() {
                            w.app_name.clone()
                        } else if !w.title.is_empty() {
                            w.title.clone()
                        } else {
                            "Application".to_string()
                        };

                        unpinned_entries.push(DockAppEntry {
                            app_id: canonical_id,
                            title: entry_title,
                            exe_path: effective_exe.clone(),
                            launch_path: effective_exe.clone(),
                            hwnds: Vec::new(),
                            windows: Vec::new(),
                            is_pinned: false,
                            is_running: true,
                            is_active: false,
                            is_flashing: false,
                            unread_count: 0,
                            first_seen_seq: seq,
                        });
                        new_idx
                    }
                };
                if let Some(key) = unpinned_entries.get(uidx).map(|e| e.app_id.clone()) {
                    active_unpinned_keys.insert(key);
                }
                &mut unpinned_entries[uidx]
            };

            let is_win_active = w.hwnd == foreground_hwnd;
            if !target_entry.hwnds.contains(&w.hwnd) {
                target_entry.hwnds.push(w.hwnd);
                target_entry.windows.push(DockWindowItem {
                    hwnd: w.hwnd,
                    title: if w.title.is_empty() {
                        target_entry.title.clone()
                    } else {
                        w.title.clone()
                    },
                    is_active: is_win_active,
                    is_minimized: w.is_minimized,
                });
            }
            target_entry.is_running = true;
            if is_win_active {
                target_entry.is_active = true;
            }
            if flashing_hwnds.contains(&w.hwnd) {
                target_entry.is_flashing = true;
            }
            if target_entry.exe_path.is_none() && effective_exe.is_some() {
                target_entry.exe_path = effective_exe.clone();
            }
            if target_entry.title.is_empty() && !w.title.is_empty() {
                target_entry.title = w.title.clone();
            }
        }

        self.unpinned_first_seen
            .retain(|k, _| active_unpinned_keys.contains(k));

        // Preserve seeded recent app order (`0..seeded_recent_count`), and sort newly discovered
        // unpinned running apps (`seeded_recent_count..`) strictly ascending by monotonic
        // `first_seen_seq` (NEVER by real-time `EnumWindows` focus Z-order).
        unpinned_entries[seeded_recent_count..].sort_by(|a, b| {
            a.first_seen_seq
                .cmp(&b.first_seen_seq)
                .then_with(|| a.app_id.cmp(&b.app_id))
        });

        pinned_entries.extend(unpinned_entries);
        pinned_entries
    }
}

/// Merges pinned taskbar shortcuts with live running windows into a deduplicated,
/// stably ordered list of [`DockAppEntry`] items preserving 100% of `pinned` slot order.
pub fn merge_pinned_and_running(
    pinned: &[PinnedShortcut],
    running: &[RunningWindowInfo],
    foreground_hwnd: isize,
    flashing_hwnds: &HashSet<isize>,
) -> Vec<DockAppEntry> {
    DockOrderTracker::new().merge(pinned, running, foreground_hwnd, flashing_hwnds)
}

pub(super) fn read_window_class(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) } as usize;
    utf16_slice_to_string(&buf[..len])
}

/// Reads a window's caption directly from the Win32 kernel (`InternalGetWindowText`) without
/// sending a synchronous cross-process `WM_GETTEXT` message (eliminating 5,000 ms hang bombs on
/// unresponsive apps).
pub(crate) fn read_window_title_nonblocking(hwnd: HWND) -> String {
    if hwnd.0.is_null() {
        return String::new();
    }
    let mut buf = [0u16; 512];
    let copied = unsafe { InternalGetWindowText(hwnd, &mut buf) };
    if copied <= 0 {
        return String::new();
    }
    let len = (copied as usize).min(buf.len());
    utf16_slice_to_string(&buf[..len])
}

/// Returns `true` when `hwnd` has a non-empty kernel caption without sending `WM_GETTEXT`.
pub(crate) fn has_window_title_nonblocking(hwnd: HWND) -> bool {
    if hwnd.0.is_null() {
        return false;
    }
    let mut buf = [0u16; 2];
    unsafe { InternalGetWindowText(hwnd, &mut buf) > 0 }
}

fn read_window_title(hwnd: HWND) -> String {
    read_window_title_nonblocking(hwnd)
}

pub(super) fn read_dwm_cloaked(hwnd: HWND) -> u32 {
    let mut cloaked: u32 = 0;
    let hr = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut c_void,
            size_of::<u32>() as u32,
        )
    };
    if hr.is_ok() { cloaked } else { 0 }
}

#[derive(Clone)]
struct CachedProcessIdentity {
    creation_time: u64,
    exe_path: Option<PathBuf>,
    aumid: Option<String>,
}

fn process_identity_cache() -> &'static Mutex<HashMap<u32, CachedProcessIdentity>> {
    static CACHE: OnceLock<Mutex<HashMap<u32, CachedProcessIdentity>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::with_capacity(64)))
}

fn query_process_creation_time(handle: windows::Win32::Foundation::HANDLE) -> u64 {
    let (mut creation, mut exit, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    if unsafe { GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) }.is_ok()
    {
        filetime_to_u64(creation)
    } else {
        0
    }
}

/// Resolves `(exe_path, aumid)` for `pid` with a `(pid, creation_time)` cache so repeated lookups
/// avoid calling `QueryFullProcessImageNameW(..., PROCESS_NAME_WIN32, ...)` — which on Windows 11
/// issues 6 `MountPointManager` IOCTLs (`I/O Other`) per call to translate `\Device\HarddiskVolume*`.
pub(crate) fn query_process_exe_and_aumid(pid: u32) -> (Option<PathBuf>, Option<String>) {
    if pid == 0 {
        return (None, None);
    }
    let Ok(handle) = OwnedHandle::open_process(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
        return (None, None);
    };

    let creation_time = query_process_creation_time(handle.0);
    if creation_time != 0
        && let Ok(guard) = process_identity_cache().lock()
        && let Some((_, cached)) = guard.get_key_value(&pid)
        && cached.creation_time == creation_time
    {
        return (cached.exe_path.clone(), cached.aumid.clone());
    }

    let mut path_buf = vec![0u16; 1024];
    let mut path_len = path_buf.len() as u32;
    let exe_path = if unsafe {
        QueryFullProcessImageNameW(
            handle.0,
            PROCESS_NAME_WIN32,
            PWSTR(path_buf.as_mut_ptr()),
            &mut path_len,
        )
    }
    .is_ok()
        && path_len > 0
    {
        Some(PathBuf::from(utf16_slice_to_string(
            &path_buf[..path_len as usize],
        )))
    } else {
        None
    };

    let mut aumid_len: u32 = 0;
    let _ = unsafe { GetApplicationUserModelId(handle.0, &mut aumid_len, None) };
    let aumid = if aumid_len > 1 {
        let mut buf = vec![0u16; aumid_len as usize];
        let err = unsafe {
            GetApplicationUserModelId(handle.0, &mut aumid_len, Some(PWSTR(buf.as_mut_ptr())))
        };
        if err.0 == 0 {
            let s = utf16_slice_to_string(&buf);
            if s.is_empty() { None } else { Some(s) }
        } else {
            None
        }
    } else {
        None
    };

    if creation_time != 0
        && let Ok(mut guard) = process_identity_cache().lock()
    {
        if guard.len() >= 512 {
            guard.retain(|&p, entry| {
                OwnedHandle::open_process(PROCESS_QUERY_LIMITED_INFORMATION, false, p)
                    .map(|h| query_process_creation_time(h.0) == entry.creation_time)
                    .unwrap_or(false)
            });
        }
        guard.insert(
            pid,
            CachedProcessIdentity {
                creation_time,
                exe_path: exe_path.clone(),
                aumid: aumid.clone(),
            },
        );
    }

    (exe_path, aumid)
}

fn query_window_app_identity(hwnd: HWND) -> (Option<String>, Option<String>) {
    let store: IPropertyStore = match unsafe { SHGetPropertyStoreForWindow(hwnd) } {
        Ok(s) => s,
        Err(_) => return (None, None),
    };
    let aumid = unsafe { store.GetValue(&PKEY_APP_USER_MODEL_ID) }
        .ok()
        .map(|prop| prop.to_string().trim().to_string())
        .filter(|s| !s.is_empty());
    let profile_dir = unsafe { store.GetValue(&PKEY_APP_USER_MODEL_RELAUNCH_COMMAND) }
        .ok()
        .and_then(|prop| extract_profile_directory_arg(&prop.to_string()));
    (aumid, profile_dir)
}

pub(crate) fn query_window_aumid(hwnd: HWND) -> Option<String> {
    query_window_app_identity(hwnd).0
}

/// For UWP `ApplicationFrameWindow` hosts, inspect child `Windows.UI.Core.CoreWindow`
/// to locate the real hosted UWP process PID when available.
pub(super) fn resolve_effective_pid(hwnd: HWND, class_name: &str, host_pid: u32) -> u32 {
    if class_name != "ApplicationFrameWindow" {
        return host_pid;
    }
    struct ChildSearch {
        host_pid: u32,
        found_pid: u32,
    }
    unsafe extern "system" fn enum_child(child: HWND, lparam: LPARAM) -> BOOL {
        let search = unsafe { &mut *(lparam.0 as *mut ChildSearch) };
        let mut pid: u32 = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(child, Some(&mut pid));
        }
        if pid != 0 && pid != search.host_pid {
            search.found_pid = pid;
            return BOOL(0);
        }
        BOOL(1)
    }

    let mut search = ChildSearch {
        host_pid,
        found_pid: 0,
    };
    unsafe {
        let _ = EnumChildWindows(
            Some(hwnd),
            Some(enum_child),
            LPARAM(&mut search as *mut ChildSearch as isize),
        );
    }
    if search.found_pid != 0 {
        search.found_pid
    } else {
        host_pid
    }
}

fn friendly_app_name(exe_path: Option<&Path>, fallback_title: &str) -> String {
    if let Some(stem) = exe_path
        .and_then(|p| p.file_stem())
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
    {
        return prettify_process_stem(stem);
    }
    if !fallback_title.is_empty() {
        return fallback_title.to_string();
    }
    "Finder".to_string()
}

fn prettify_process_stem(stem: &str) -> String {
    match stem.to_lowercase().as_str() {
        "explorer" => "Finder".into(),
        "msedge" => "Microsoft Edge".into(),
        "chrome" => "Google Chrome".into(),
        "firefox" => "Firefox".into(),
        "code" => "Visual Studio Code".into(),
        "windowsterminal" => "Terminal".into(),
        "wt" => "Terminal".into(),
        "powershell" | "pwsh" => "PowerShell".into(),
        "cmd" => "Command Prompt".into(),
        "notepad" => "Notepad".into(),
        "wechat" => "WeChat".into(),
        "discord" => "Discord".into(),
        "spotify" => "Spotify".into(),
        "steam" | "steamwebhelper" => "Steam".into(),
        "telegram" => "Telegram".into(),
        "obs64" => "OBS Studio".into(),
        _ => {
            let mut chars = stem.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => stem.to_string(),
            }
        }
    }
}

/// Enumerates all current top-level taskbar-eligible windows using exact Windows Taskbar rules.
pub fn enumerate_taskbar_windows() -> Vec<RunningWindowInfo> {
    let _com = ComGuard::init_sta();
    let current_pid = unsafe { GetCurrentProcessId() };

    struct EnumState {
        current_pid: u32,
        results: Vec<RunningWindowInfo>,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let state = unsafe { &mut *(lparam.0 as *mut EnumState) };
        let raw = hwnd.0 as isize;

        let is_visible = unsafe { IsWindowVisible(hwnd) }.as_bool();
        let app_hidden = crate::dock_click::is_hwnd_app_hidden(raw);
        if !is_visible && !app_hidden {
            return BOOL(1);
        }
        if has_tasklist_deleted_prop(raw) {
            return BOOL(1);
        }

        let mut host_pid: u32 = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut host_pid));
        }
        let is_own_process = host_pid == state.current_pid;
        let has_owner = unsafe { GetWindow(hwnd, GW_OWNER) }
            .map(|h| !h.0.is_null())
            .unwrap_or(false);
        let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
        let cloaked = read_dwm_cloaked(hwnd);
        let class_name = read_window_class(hwnd);

        let filter = WindowFilterInput {
            is_visible: is_visible || app_hidden,
            has_owner,
            ex_style,
            cloaked,
            is_own_process,
            class_name: &class_name,
        };
        if !is_taskbar_eligible_window(&filter) {
            return BOOL(1);
        }

        let title = read_window_title(hwnd);
        let effective_pid = resolve_effective_pid(hwnd, &class_name, host_pid);
        let (exe_path, proc_aumid) = query_process_exe_and_aumid(effective_pid);
        let (win_aumid, profile_directory) = query_window_app_identity(hwnd);

        let window_aumid = win_aumid
            .map(|s| normalize_app_id(&s))
            .filter(|s| !s.is_empty());
        let process_aumid = proc_aumid
            .map(|s| normalize_app_id(&s))
            .filter(|s| !s.is_empty());

        let app_id = window_aumid
            .clone()
            .or_else(|| process_aumid.clone())
            .or_else(|| exe_path.as_deref().map(normalize_path_key))
            .unwrap_or_else(|| format!("hwnd:{}", hwnd.0 as isize));

        let app_name = friendly_app_name(exe_path.as_deref(), &title);
        let is_minimized = unsafe { IsIconic(hwnd) }.as_bool();

        state.results.push(RunningWindowInfo {
            hwnd: hwnd.0 as isize,
            app_id,
            window_aumid,
            process_aumid,
            title,
            app_name,
            exe_path,
            profile_directory,
            is_minimized,
        });

        BOOL(1)
    }

    let mut state = EnumState {
        current_pid,
        results: Vec::new(),
    };
    unsafe {
        let _ = EnumWindows(
            Some(enum_proc),
            LPARAM(&mut state as *mut EnumState as isize),
        );
    }
    state.results
}

/// Loads pinned `.lnk` shortcuts from `%AppData%\Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar`.
pub fn load_pinned_taskbar_shortcuts() -> Vec<PinnedShortcut> {
    let Some(appdata) = std::env::var_os("APPDATA") else {
        return Vec::new();
    };
    let dir = PathBuf::from(appdata)
        .join("Microsoft")
        .join("Internet Explorer")
        .join("Quick Launch")
        .join("User Pinned")
        .join("TaskBar");
    load_pinned_shortcuts_from_dir(&dir)
}

/// Loads and resolves `.lnk` files from a specific directory using `IShellLinkW` / `IPersistFile`.
pub fn load_pinned_shortcuts_from_dir(dir: &Path) -> Vec<PinnedShortcut> {
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return Vec::new();
    };

    let _com = ComGuard::init_sta();
    let mut lnk_paths: Vec<PathBuf> = read_dir
        .filter_map(|e| e.ok().map(|entry| entry.path()))
        .filter(|p| {
            p.extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
        })
        .collect();
    lnk_paths.sort();

    let mut out = Vec::new();
    for lnk_path in lnk_paths {
        let title = lnk_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("App")
            .to_string();

        let resolved = resolve_lnk_target(&lnk_path);
        let exe_path = resolved.exe_path;
        let aumid = resolved.aumid;
        let profile_directory = resolved.profile_directory;
        let base_id = aumid
            .map(|s| normalize_app_id(&s))
            .filter(|s| !s.is_empty())
            .or_else(|| exe_path.as_deref().map(normalize_path_key))
            .unwrap_or_else(|| normalize_path_key(&lnk_path));
        let app_id = match &profile_directory {
            Some(prof) => format!("{base_id}::profile={prof}"),
            None => base_id,
        };

        out.push(PinnedShortcut {
            app_id,
            title,
            exe_path,
            launch_path: lnk_path,
            profile_directory,
        });
    }
    out
}

fn resolve_lnk_target(lnk_path: &Path) -> LnkResolvedMeta {
    let link: IShellLinkW = match unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }
    {
        Ok(l) => l,
        Err(_) => return LnkResolvedMeta::default(),
    };

    let persist: IPersistFile = match link.cast() {
        Ok(p) => p,
        Err(_) => return LnkResolvedMeta::default(),
    };

    let wide_lnk = HSTRING::from(lnk_path.as_os_str());
    if unsafe { persist.Load(&wide_lnk, STGM_READ) }.is_err() {
        return LnkResolvedMeta::default();
    }

    let mut target_buf = [0u16; 1024];
    let mut exe_path = if unsafe { link.GetPath(&mut target_buf, std::ptr::null_mut(), 0) }.is_ok() {
        let s = utf16_slice_to_string(&target_buf);
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(PathBuf::from(trimmed))
        }
    } else {
        None
    };

    let mut aumid = link.cast::<IPropertyStore>().ok().and_then(|store| {
        let prop = unsafe { store.GetValue(&PKEY_APP_USER_MODEL_ID) }.ok()?;
        let s = prop.to_string();
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    });

    if let Some(ref p) = exe_path
        && let Some(alias) = crate::icons::resolve_app_exec_alias(p)
    {
        if !alias.aumid.is_empty() && aumid.is_none() {
            aumid = Some(alias.aumid);
        }
        if !alias.exe_path.as_os_str().is_empty() {
            exe_path = Some(alias.exe_path);
        }
    }

    let mut args_buf = [0u16; 1024];
    let (profile_directory, squirrel_process_start) =
        if unsafe { link.GetArguments(&mut args_buf) }.is_ok() {
            let args_str = utf16_slice_to_string(&args_buf);
            (
                extract_profile_directory_arg(&args_str),
                extract_squirrel_process_start_arg(&args_str),
            )
        } else {
            (None, None)
        };

    LnkResolvedMeta {
        exe_path,
        aumid,
        profile_directory,
        squirrel_process_start,
    }
}

/// Returns `true` when `class_name` is a native Windows desktop wallpaper, taskbar, or XAML
/// tray island surface that must never be treated as a manageable user foreground application.
pub fn is_shell_desktop_or_taskbar_class(class_name: &str) -> bool {
    matches!(
        class_name,
        "Progman"
            | "WorkerW"
            | "SHELLDLL_DefView"
            | "SysListView32"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "NotifyIconOverflowWindow"
            | "TopLevelWindowForOverflowXamlIsland"
            | "XamlExplorerHostIslandWindow"
    )
}

/// Pure Win32 window attributes evaluated by [`is_eligible_foreground_menubar_window`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ForegroundWindowProps<'a> {
    pub is_valid_window: bool,
    pub is_visible: bool,
    pub is_iconic: bool,
    pub cloaked: u32,
    pub ex_style: u32,
    pub client_width: i32,
    pub client_height: i32,
    pub window_width: i32,
    pub window_height: i32,
    pub is_own_process: bool,
    pub class_name: &'a str,
}

/// Pure, unit-testable eligibility rule determining whether a foreground window represents a real,
/// visible user application for the Top MenuBar and `Window` menu actions.
///
/// Rejects:
/// - null / invalid windows, invisible windows (`!IsWindowVisible`), minimized windows (`IsIconic`)
/// - DWM-cloaked windows (`DWMWA_CLOAKED != 0`, e.g. suspended UWP or other-virtual-desktop frames)
/// - our own shell process windows and Windows shell/desktop/taskbar classes
///   (`Progman`, `WorkerW`, `SHELLDLL_DefView`, `SysListView32`, `Shell_TrayWnd`, etc.)
/// - tool windows (`WS_EX_TOOLWINDOW`), non-activating helper/hotkey windows (`WS_EX_NOACTIVATE`),
///   and click-through transparent overlays (`WS_EX_TRANSPARENT`)
/// - zero-area client or window rectangles (`client_width <= 0 || client_height <= 0 ||
///   window_width <= 0 || window_height <= 0`, e.g. `Snow_shot` background hotkey/tray host)
pub fn is_eligible_foreground_menubar_window(props: &ForegroundWindowProps<'_>) -> bool {
    if !props.is_valid_window
        || !props.is_visible
        || props.is_iconic
        || props.cloaked != 0
        || props.is_own_process
    {
        return false;
    }

    if is_shell_desktop_or_taskbar_class(props.class_name) {
        return false;
    }

    let is_tool_window = (props.ex_style & WS_EX_TOOLWINDOW.0) != 0;
    let is_no_activate = (props.ex_style & WS_EX_NOACTIVATE.0) != 0;
    let is_transparent = (props.ex_style & WS_EX_TRANSPARENT.0) != 0;
    if is_tool_window || is_no_activate || is_transparent {
        return false;
    }

    if props.client_width <= 0
        || props.client_height <= 0
        || props.window_width <= 0
        || props.window_height <= 0
    {
        return false;
    }

    true
}

/// Returns `true` when `hwnd` is a live, visible, non-minimized, non-cloaked, non-zero-area
/// user application window outside our own process and NOT a shell desktop/taskbar surface,
/// tool window, or background helper host (such as `Snow_shot`).
pub fn is_manageable_foreground_window(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    let h = HWND(hwnd as *mut c_void);
    let is_valid_window = unsafe { IsWindow(Some(h)) }.as_bool();
    if !is_valid_window {
        return false;
    }
    let is_visible = unsafe { IsWindowVisible(h) }.as_bool();
    let is_iconic = unsafe { IsIconic(h) }.as_bool();
    let cloaked = read_dwm_cloaked(h);
    let ex_style = unsafe { GetWindowLongPtrW(h, GWL_EXSTYLE) } as u32;

    let mut client_rc = RECT::default();
    let (client_width, client_height) = if unsafe { GetClientRect(h, &mut client_rc) }.is_ok() {
        (
            client_rc.right.saturating_sub(client_rc.left),
            client_rc.bottom.saturating_sub(client_rc.top),
        )
    } else {
        (0, 0)
    };

    let mut win_rc = RECT::default();
    let (window_width, window_height) = if unsafe { GetWindowRect(h, &mut win_rc) }.is_ok() {
        (
            win_rc.right.saturating_sub(win_rc.left),
            win_rc.bottom.saturating_sub(win_rc.top),
        )
    } else {
        (0, 0)
    };

    let mut pid: u32 = 0;
    unsafe {
        let _ = GetWindowThreadProcessId(h, Some(&mut pid));
    }
    if pid == 0 {
        return false;
    }
    let self_pid = unsafe { GetCurrentProcessId() };
    let is_own_process = pid == self_pid;
    let class_name = read_window_class(h);

    let props = ForegroundWindowProps {
        is_valid_window,
        is_visible,
        is_iconic,
        cloaked,
        ex_style,
        client_width,
        client_height,
        window_width,
        window_height,
        is_own_process,
        class_name: class_name.as_str(),
    };
    if !is_eligible_foreground_menubar_window(&props) {
        return false;
    }

    // Defensive check: if `h` is nested under a shell/desktop root or our own process, reject it.
    let root = unsafe { GetAncestor(h, GA_ROOT) };
    if !root.0.is_null() && root != h {
        let mut root_pid: u32 = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(root, Some(&mut root_pid));
        }
        if root_pid == self_pid {
            return false;
        }
        let root_class = read_window_class(root);
        if is_shell_desktop_or_taskbar_class(root_class.as_str()) {
            return false;
        }
        let root_ex = unsafe { GetWindowLongPtrW(root, GWL_EXSTYLE) } as u32;
        if (root_ex & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0 | WS_EX_TRANSPARENT.0)) != 0 {
            return false;
        }
    }

    true
}

/// Queries the current foreground window metadata for the Top MenuBar.
///
/// When the desktop wallpaper (`Progman` / `WorkerW` / `SHELLDLL_DefView`), native taskbar/overflow
/// island, minimized window (`IsIconic`), hidden/cloaked/tool/no-activate/zero-client-area helper
/// (e.g. `Snow_shot`), our own shell window, or no window is focused, returns an empty `app_name`
/// and `hwnd = 0` so `MenuBarView` displays the localized desktop fallback ("桌面" / "Desktop") cleanly and
/// `Window` menu actions never target background helpers or `Progman`.
pub fn get_foreground_info() -> ForegroundInfo {
    let _com = ComGuard::init_sta();
    let fg = unsafe { GetForegroundWindow() };
    if fg.0.is_null() || !is_manageable_foreground_window(fg.0 as isize) {
        return ForegroundInfo::default();
    }

    let class_name = read_window_class(fg);
    let mut host_pid: u32 = 0;
    unsafe {
        let _ = GetWindowThreadProcessId(fg, Some(&mut host_pid));
    }
    let effective_pid = resolve_effective_pid(fg, &class_name, host_pid);
    let (exe_path, _aumid) = query_process_exe_and_aumid(effective_pid);
    let window_title = read_window_title_nonblocking(fg);

    let process_name = exe_path
        .as_deref()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string();

    let app_name = if exe_path.is_none() && window_title.is_empty() {
        String::new()
    } else {
        friendly_app_name(exe_path.as_deref(), &window_title)
    };

    ForegroundInfo {
        app_name,
        window_title,
        process_name,
        hwnd: fg.0 as isize,
    }
}

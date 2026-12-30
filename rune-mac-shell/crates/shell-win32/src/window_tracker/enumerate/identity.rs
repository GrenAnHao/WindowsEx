//! Application identity normalization, CLI arg parsing, helper collapsing, and alias stems.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use windows::Win32::UI::Shell::{IShellItem, SHCreateItemFromParsingName, SIGDN_NORMALDISPLAY};
use windows::core::HSTRING;

use super::super::system_status::{SystemLocale, detect_system_locale};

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

pub(super) fn known_alias_family_stem(raw_stem: &str) -> Option<&'static str> {
    let lower = raw_stem.trim().to_ascii_lowercase();
    let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
    match stem {
        "wt" | "windowsterminal" | "windowsterminalpreview" => Some("windowsterminal"),
        "weixin" | "wechat" | "wechatappex" | "weixinappex" | "wechatplayer" | "wechatbrowser" => {
            Some("weixin")
        }
        "qq" | "qqsclauncher" => Some("qq"),
        _ => None,
    }
}

/// Maps Windows launcher/host/alias executable stems to a canonical application family key so
/// launcher pins (`wt.exe`, `WeChat.exe`, `QQScLauncher.exe`, etc.) unify seamlessly with real
/// runtime host windows (`WindowsTerminal.exe`, `Weixin.exe`, `QQ.exe`).
pub fn canonical_app_family_stem(raw_stem: &str) -> String {
    let lower = raw_stem.trim().to_ascii_lowercase();
    let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
    match stem {
        "wt" | "windowsterminal" | "windowsterminalpreview" => "windowsterminal".to_string(),
        "weixin" | "wechat" | "wechatappex" | "weixinappex" | "wechatplayer"
        | "wechatbrowser" => "weixin".to_string(),
        "qq" | "qqsclauncher" => "qq".to_string(),
        _ => stem.to_string(),
    }
}

pub(super) fn aumid_package_family(norm_id: &str) -> Option<&str> {
    let (pkg, _) = norm_id.split_once('!')?;
    (!pkg.is_empty()).then_some(pkg)
}

pub(super) fn aumid_family_stem(norm_id: &str) -> Option<String> {
    if norm_id.contains("microsoft.windowsterminal") {
        return Some("windowsterminal".to_string());
    }
    if norm_id.contains("tencent.weixin") || norm_id.contains("tencent.wechat") {
        return Some("weixin".to_string());
    }
    if norm_id.contains("tencent.qq") {
        return Some("qq".to_string());
    }
    None
}

fn canonical_non_generic_exe_stem(path: &Path) -> Option<String> {
    let norm = normalize_path_key(path);
    if !norm.ends_with(".exe") {
        return None;
    }
    let stem = Path::new(&norm).file_stem().and_then(|s| s.to_str())?;
    let canonical = canonical_app_family_stem(stem);
    if canonical.is_empty()
        || matches!(
            canonical.as_str(),
            "update"
                | "launcher"
                | "applicationframehost"
                | "explorer"
                | "cmd"
                | "powershell"
                | "pwsh"
                | "setup"
                | "installer"
        )
    {
        return None;
    }
    Some(canonical)
}

/// Resolves a canonical application family stem from an optional executable/launch path and/or
/// AUMID/`app_id`, unifying aliases (such as `QQScLauncher.exe` / `QQ.exe` / `Tencent.QQ_*!App`)
/// while skipping empty stems and generic wrappers (`update`, `launcher`, `applicationframehost`).
pub fn resolve_app_family_stem(
    exe_path: Option<&Path>,
    app_id_or_aumid: Option<&str>,
) -> Option<String> {
    if let Some(path) = exe_path {
        if let Some(fam) = canonical_non_generic_exe_stem(path) {
            return Some(fam);
        }
        let path_norm = normalize_app_id(&path.to_string_lossy());
        if let Some(fam) = aumid_family_stem(&path_norm) {
            return Some(fam);
        }
    }
    if let Some(raw_id) = app_id_or_aumid {
        let norm_id = normalize_app_id(raw_id);
        if let Some(fam) = aumid_family_stem(&norm_id) {
            return Some(fam);
        }
        if norm_id.ends_with(".exe")
            && let Some(fam) = canonical_non_generic_exe_stem(Path::new(&norm_id))
        {
            return Some(fam);
        }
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

pub(super) fn is_generic_wrapper_stem(stem: &str) -> bool {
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

pub(super) fn helper_base_stem(exe_path: &Path) -> Option<String> {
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

pub(super) fn normalize_optional_profile(profile: Option<&str>) -> Option<String> {
    profile
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
}

pub(super) fn normalize_optional_aumid(aumid: Option<&str>) -> Option<String> {
    aumid.map(normalize_app_id).filter(|s| !s.is_empty())
}

pub(super) fn exe_stem_lowercase(path: &Path) -> Option<String> {
    let norm = normalize_path_key(path);
    Path::new(&norm)
        .file_stem()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .filter(|s| !s.is_empty())
}

pub(super) fn is_squirrel_update_exe_path(path: &Path) -> bool {
    let norm = normalize_path_key(path);
    Path::new(&norm)
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n == "update.exe")
}

fn strip_aumid_prefix_ci(raw: &str) -> Option<&str> {
    let trimmed = raw.trim().trim_matches('"').trim();
    let stripped = if trimmed
        .get(..6)
        .is_some_and(|p| p.eq_ignore_ascii_case("aumid:"))
    {
        &trimmed[6..]
    } else if trimmed
        .get(..17)
        .is_some_and(|p| p.eq_ignore_ascii_case(r"shell:appsfolder\"))
    {
        &trimmed[17..]
    } else {
        trimmed
    };
    let clean = stripped.trim().trim_matches('"').trim();
    (!clean.is_empty()).then_some(clean)
}

/// Returns `true` when `path` points inside an ACL-protected MSIX/UWP package installation
/// directory (`\Program Files\WindowsApps\...` or `\WindowsApps\<PackageFullName>\...`),
/// where direct `ShellExecuteExW` always fails with `ERROR_ACCESS_DENIED (0x80070005)`.
/// Returns `false` for user-invocable App Execution Aliases under `%LOCALAPPDATA%\Microsoft\WindowsApps`.
pub fn is_protected_windows_apps_package_path(path: &Path) -> bool {
    let norm = normalize_path_key(path);
    if norm.is_empty() || norm.starts_with("shell:") {
        return false;
    }
    norm.contains(r"\program files\windowsapps\")
        || norm.contains(r"\program files (x86)\windowsapps\")
        || (norm.contains(r"\windowsapps\") && extract_msix_package_family_name(&norm).is_some())
}

/// Returns `true` when `raw` is a packaged MSIX/UWP Application User Model ID
/// (`<PackageFamilyName>!<AppId>`), optionally prefixed with `aumid:` or `shell:AppsFolder\`.
pub fn is_packaged_msix_aumid(raw: &str) -> bool {
    let Some(clean) = strip_aumid_prefix_ci(raw) else {
        return false;
    };
    clean.contains('!') && extract_msix_package_family_name(clean).is_some()
}

/// Returns a safe Dock launch target, redirecting ACL-protected `WindowsApps` package binaries
/// and `ApplicationFrameHost.exe` hosts to `shell:AppsFolder\<AUMID>` when `app_id` is a packaged
/// MSIX AUMID.
pub fn safe_dock_launch_path(
    app_id: &str,
    exe_path: Option<&Path>,
    launch_path: Option<&Path>,
) -> Option<PathBuf> {
    let is_unlaunchable_uwp_exe = |p: &Path| {
        is_protected_windows_apps_package_path(p)
            || exe_stem_lowercase(p).as_deref() == Some("applicationframehost")
    };
    if let Some(lp) = launch_path
        && !is_unlaunchable_uwp_exe(lp)
    {
        return Some(lp.to_path_buf());
    }
    if is_packaged_msix_aumid(app_id)
        && let Some(clean) = strip_aumid_prefix_ci(app_id)
    {
        return Some(PathBuf::from(format!(r"shell:AppsFolder\{clean}")));
    }
    launch_path.or(exe_path).map(Path::to_path_buf)
}

fn fallback_file_explorer_name_for_locale(locale: SystemLocale) -> &'static str {
    match locale {
        SystemLocale::ZhCn => "文件资源管理器",
        SystemLocale::ZhTw | SystemLocale::ZhHk => "檔案總管",
        SystemLocale::EnUs => "File Explorer",
    }
}

fn query_shell_apps_folder_display_name(aumid: &str) -> Option<String> {
    let _com = crate::ComGuard::init_sta();
    let uri = HSTRING::from(format!(r"shell:AppsFolder\{aumid}"));
    let item: IShellItem = unsafe { SHCreateItemFromParsingName(&uri, None) }.ok()?;
    let pwstr = unsafe { item.GetDisplayName(SIGDN_NORMALDISPLAY) }.ok()?;
    let guard = crate::raii::OwnedCoTaskMemPwstr::from_raw(pwstr)?;
    let text = guard.to_string_lossy();
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Returns Windows File Explorer's own localized display name from
/// `shell:AppsFolder\Microsoft.Windows.Explorer`, falling back to the active OS locale label.
pub fn native_file_explorer_name() -> &'static str {
    static NAME: OnceLock<String> = OnceLock::new();
    NAME.get_or_init(|| {
        query_shell_apps_folder_display_name("Microsoft.Windows.Explorer")
            .unwrap_or_else(|| fallback_file_explorer_name_for_locale(detect_system_locale()).to_string())
    })
    .as_str()
}

/// Returns `true` when `(app_id, exe_path, launch_path)` identifies Windows File Explorer.
pub fn is_file_explorer_identity(
    app_id: &str,
    exe_path: Option<&Path>,
    launch_path: Option<&Path>,
) -> bool {
    let is_explorer_file = |p: &Path| {
        let norm = normalize_path_key(p);
        Path::new(&norm)
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n == "explorer.exe")
    };
    if exe_path.is_some_and(is_explorer_file) || launch_path.is_some_and(is_explorer_file) {
        return true;
    }
    let norm_id = normalize_app_id(app_id);
    if norm_id == "microsoft.windows.explorer"
        || norm_id == "explorer.exe"
        || norm_id.ends_with(r"\explorer.exe")
    {
        return true;
    }
    launch_path.is_some_and(|p| {
        let s = p.to_string_lossy().to_ascii_lowercase();
        s.contains("::{52205fd8-5dfb-447d-801a-d0b52f2e83e1}")
            || s.contains("::{20d04fe0-3aea-1069-a2d8-08002b30309d}")
            || s.contains("shell:mycomputerfolder")
    })
}

/// Rewrites empty or legacy `"Finder"` titles on File Explorer entries to [`native_file_explorer_name`].
pub fn normalize_explorer_display_title(
    title: &str,
    app_id: &str,
    exe_path: Option<&Path>,
    launch_path: Option<&Path>,
) -> String {
    let trimmed = title.trim();
    if is_file_explorer_identity(app_id, exe_path, launch_path)
        && (trimmed.is_empty() || trimmed.eq_ignore_ascii_case("finder"))
    {
        return native_file_explorer_name().to_string();
    }
    title.to_string()
}

pub(in crate::window_tracker) fn friendly_app_name(exe_path: Option<&Path>, fallback_title: &str) -> String {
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
    String::new()
}

fn prettify_process_stem(stem: &str) -> String {
    match stem.to_lowercase().as_str() {
        "explorer" => native_file_explorer_name().to_string(),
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

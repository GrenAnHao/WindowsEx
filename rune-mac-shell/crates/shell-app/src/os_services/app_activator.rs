//! Single-Instance Reuse & Multi-Stage Window Wake Engine (`app_activator`).
//!
//! Eliminates duplicate-process launches when pinned/launched apps minimize or close to the
//! system tray (`SW_HIDE`) by:
//! 1. Remembering each app's verified real main HWND (`MainWindowMemory`).
//! 2. Matching live processes strictly inside the current desktop session (`ProcessIdToSessionId`),
//!    with Squirrel `Update.exe --processStart` / install-dir penetration and multi-process root
//!    & tray-owner prioritization, while exempting `explorer.exe`, UWP `ApplicationFrameHost.exe`,
//!    and background terminal script interpreters (`cmd.exe`, `powershell.exe`, `pwsh.exe`, `wsl.exe`).
//! 3. Executing a non-spawning 3-stage wake pipeline (blinking tray -> cached HWND -> tray
//!    left/double click -> strict-whitelist hidden root window -> pure daemon fallback).
//! 4. Preventing accidental cold-start double-spawns with a `2.5 s` single-flight
//!    [`PendingLaunchGuard`] while preserving `Shift + Click` and context-menu multi-instance.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::{
    GetCurrentProcessId, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GA_ROOT, GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetAncestor, GetClassNameW,
    GetWindow, GetWindowLongPtrW, GetWindowPlacement, GetWindowRect, GetWindowTextLengthW,
    GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, PostMessageW, SC_RESTORE,
    SW_SHOWMAXIMIZED, SW_SHOWNORMAL, SetForegroundWindow, ShowWindowAsync, WINDOWPLACEMENT,
    WM_CANCELMODE, WM_SYSCOMMAND, WPF_RESTORETOMAXIMIZED, WS_CAPTION, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
};
use windows::core::{BOOL, PWSTR};

use crate::os_services::raii_handles::OwnedKernelHandle;
use crate::state::ShellRuntime;
use shell_win32::raii::{OwnedHandle, enumerate_wts_processes};
use shell_win32::{
    DockAppEntry, TrayClickKind, TrayIconEntry, TrayRuntimeKey, cancel_previous_tray_menu_owner,
    extract_app_install_dirs, extract_msix_package_family_name, force_grant_window_foreground,
    has_tasklist_deleted_prop, is_empty_immersive_shell_host, is_native_popup_menu_open,
    launch_path_deelevated, normalize_helper_exe_path, normalize_path_key, open_settings_uri,
    quit_pids_safely, resolve_shortcut_target_meta,
};

/// Cold-start single-flight debounce window (`2.5 s`) blocking accidental double-clicks before the
/// new process's first window appears on screen.
pub const PENDING_LAUNCH_DEBOUNCE: Duration = Duration::from_millis(2500);
/// Hardware middle-click scroll-wheel micro-switch debounce (`300 ms`).
pub const MIDDLE_CLICK_DEBOUNCE: Duration = Duration::from_millis(300);

const BLINKING_TRAY_WAIT: Duration = Duration::from_millis(90);
const CACHED_HWND_UIPI_WAIT: Duration = Duration::from_millis(65);
const TRAY_LEFT_CLICK_HIJACK_WAIT: Duration = Duration::from_millis(110);
const TRAY_DOUBLE_CLICK_WAIT: Duration = Duration::from_millis(140);
const HIDDEN_HEURISTIC_WAIT: Duration = Duration::from_millis(80);

const MIN_MAIN_WINDOW_WIDTH_PX: i32 = 260;
const MIN_MAIN_WINDOW_HEIGHT_PX: i32 = 180;
const MAX_HIJACK_POPUP_WIDTH_PX: i32 = 560;
const MAX_HIJACK_POPUP_HEIGHT_PX: i32 = 680;

/// Multi-instance IM clients that lack a native single-instance `CreateMutex` guard and must
/// NEVER be cold-relaunched in Step 1E while an existing process in this session is still alive.
pub const MULTI_INSTANCE_IM_BLOCKLIST: &[&str] =
    &["weixin.exe", "wechat.exe", "qq.exe", "tim.exe"];

const HIDDEN_WINDOW_CLASS_BLACKLIST: &[&str] = &[
    "ime",
    "msctfime ui",
    "cicerouiwndframe",
    "gdi+ hook window class",
    "dummywindow",
    "chrome_messagewindow",
    "qt5qwindowtoolsavebits",
    "qt6qwindowtoolsavebits",
    "tooltips_class32",
    "#32768",
    "ms_webcheckmonitor",
    "olemainthreadwndclass",
    "tray_icon_window",
    "shell_traywnd",
    "shell_secondarytraywnd",
    "progman",
    "workerw",
];

const KNOWN_MAIN_WINDOW_CLASSES: &[&str] = &[
    "wechatmainwndforpc",
    "weixinmainwndforpc",
    "txguifoundation",
];

const NON_WINDOW_TRAY_UTILITIES: &[&str] = &[
    "snipaste.exe",
    "pixpin.exe",
    "sharex.exe",
    "greenshot.exe",
    "flameshot.exe",
    "lightshot.exe",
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

impl AppTargetSpec {
    /// Builds an [`AppTargetSpec`] and enriches `.lnk` shortcut target metadata (`exe_path`,
    /// `aumid`, Chromium `--profile-directory`, Squirrel `--processStart`).
    ///
    /// Note: calls STA Shell COM (`IShellLinkW`) when `launch_path` is an existing `.lnk`; run on
    /// a UI/STA or dedicated `shell-app-activate` worker thread (never inside `submit_mta`).
    pub fn from_dock_fields(
        app_id: String,
        title: String,
        exe_path: Option<PathBuf>,
        launch_path: Option<PathBuf>,
        aumid: Option<String>,
    ) -> Self {
        let meta = launch_path
            .as_deref()
            .map(resolve_shortcut_target_meta)
            .unwrap_or_default();
        let resolved_exe = exe_path.or(meta.exe_path);
        let resolved_aumid = crate::state::resolve_uwp_aumid(
            aumid.as_deref().or(meta.aumid.as_deref()),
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

/// Cached verified main top-level window `(hwnd, pid)` recorded while the window was visible.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MainWindowRecord {
    pub hwnd: isize,
    pub pid: u32,
}

/// Per-application memory of the most recent verified visible main window.
///
/// Intentionally retained across close-to-tray (`SW_HIDE`) transitions so the next Dock/Launcher
/// activation restores the exact main window without guessing among hidden helper windows.
#[derive(Debug, Default)]
pub struct MainWindowMemory {
    by_key: HashMap<AppIdentityKey, MainWindowRecord>,
}

impl MainWindowMemory {
    /// Records `(hwnd, pid)` for each key in `keys`.
    pub fn record_visible_main_window(&mut self, keys: &[AppIdentityKey], hwnd: isize, pid: u32) {
        if hwnd == 0 || pid == 0 {
            return;
        }
        let rec = MainWindowRecord { hwnd, pid };
        for key in keys {
            if !key.is_empty() {
                self.by_key.insert(key.clone(), rec);
            }
        }
    }

    /// Returns the most recently cached main window record matching any alias in `keys`.
    pub fn lookup(&self, keys: &[AppIdentityKey]) -> Option<MainWindowRecord> {
        for key in keys {
            if let Some(&rec) = self.by_key.get(key) {
                return Some(rec);
            }
        }
        None
    }

    /// Evicts any cached entries pointing to destroyed `hwnd`.
    pub fn invalidate_hwnd(&mut self, hwnd: isize) {
        if hwnd == 0 {
            return;
        }
        self.by_key.retain(|_, rec| rec.hwnd != hwnd);
    }
}

/// Cold-start single-flight debounce guard suppressing repeated spawns for [`PENDING_LAUNCH_DEBOUNCE`]
/// (`2.5 s`) until either the window appears or the timer expires.
#[derive(Debug, Default)]
pub struct PendingLaunchGuard {
    in_flight: HashMap<AppIdentityKey, Instant>,
}

impl PendingLaunchGuard {
    /// Attempts to acquire the cold-launch lock across `keys` at `now`.
    ///
    /// Returns `false` if any key in `keys` is already within the `2.5 s` debounce window.
    pub fn try_acquire_any(&mut self, keys: &[AppIdentityKey], now: Instant) -> bool {
        self.prune_expired(now);
        for k in keys {
            if let Some(&started_at) = self.in_flight.get(k)
                && now.saturating_duration_since(started_at) < PENDING_LAUNCH_DEBOUNCE
            {
                return false;
            }
        }
        for k in keys {
            if !k.is_empty() {
                self.in_flight.insert(k.clone(), now);
            }
        }
        true
    }

    /// Clears debounce locks early once a visible window for the application appears on screen.
    pub fn clear_keys(&mut self, keys: &[AppIdentityKey]) {
        for k in keys {
            self.in_flight.remove(k);
        }
    }

    /// Evicts expired debounce entries older than [`PENDING_LAUNCH_DEBOUNCE`].
    pub fn prune_expired(&mut self, now: Instant) {
        self.in_flight
            .retain(|_, &mut started_at| now.saturating_duration_since(started_at) < PENDING_LAUNCH_DEBOUNCE);
    }

    /// Clones active debounce entries matching `keys` into an isolated `PendingLaunchGuard`
    /// snapshot so background wake steps never hold the runtime mutex while executing Win32 calls.
    pub fn snapshot_for_keys(&mut self, keys: &[AppIdentityKey], now: Instant) -> Self {
        self.prune_expired(now);
        let mut out = Self::default();
        for k in keys {
            if let Some(&started_at) = self.in_flight.get(k) {
                out.in_flight.insert(k.clone(), started_at);
            }
        }
        out
    }
}

/// Hardware scroll-wheel middle-click debounce guard (`300 ms`) preventing accidental double spawns.
#[derive(Debug, Default)]
pub struct MiddleClickDebounceGuard {
    last_clicks: HashMap<AppIdentityKey, Instant>,
}

impl MiddleClickDebounceGuard {
    /// Returns `true` and records `now` if none of `keys` was middle-clicked within
    /// [`MIDDLE_CLICK_DEBOUNCE`] (`300 ms`).
    pub fn try_accept(&mut self, keys: &[AppIdentityKey], now: Instant) -> bool {
        self.last_clicks
            .retain(|_, &mut ts| now.saturating_duration_since(ts) < MIDDLE_CLICK_DEBOUNCE);
        for k in keys {
            if let Some(&prev) = self.last_clicks.get(k)
                && now.saturating_duration_since(prev) < MIDDLE_CLICK_DEBOUNCE
            {
                return false;
            }
        }
        for k in keys {
            if !k.is_empty() {
                self.last_clicks.insert(k.clone(), now);
            }
        }
        true
    }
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
}

fn leaf_file_name_lower(path: &Path) -> Option<String> {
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
        let on_disk_launch_missing = target
            .launch_path
            .as_deref()
            .is_none_or(|p| !crate::state::is_virtual_uwp_launch_path(p) && !p.exists());
        let exe_is_packaged = target
            .exe_path
            .as_deref()
            .is_none_or(is_windows_apps_binary);
        if virtual_uwp || (exe_is_packaged && on_disk_launch_missing) {
            return AppExemption::UwpPackaged { aumid };
        }
    }

    AppExemption::None
}

/// Snapshot row for one live process inside the OS process table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessRecord {
    pub pid: u32,
    pub ppid: u32,
    pub session_id: u32,
    pub exe_name: String,
    pub exe_path: Option<PathBuf>,
}

/// Captures `(current_session_id, processes_in_current_session)` via `CreateToolhelp32Snapshot`,
/// `ProcessIdToSessionId`, and RAII [`OwnedHandle::open_process`] + `QueryFullProcessImageNameW`.
pub fn snapshot_current_session_processes() -> (u32, Vec<ProcessRecord>) {
    let cur_pid = unsafe { GetCurrentProcessId() };
    let mut cur_session = 0u32;
    if unsafe { ProcessIdToSessionId(cur_pid, &mut cur_session) }.is_err() {
        if let Some(wts) = enumerate_wts_processes()
            && let Some(me) = wts.iter().find(|e| e.pid == cur_pid)
        {
            cur_session = me.session_id;
        } else {
            return (0, Vec::new());
        }
    }

    let raw_snap = match unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) } {
        Ok(h) => h,
        Err(_) => return (cur_session, Vec::new()),
    };
    let Some(snap) = OwnedKernelHandle::from_valid(raw_snap) else {
        return (cur_session, Vec::new());
    };

    let mut wts_sessions: Option<HashMap<u32, u32>> = None;
    let mut resolve_session = |pid: u32| -> Option<u32> {
        let mut sid = 0u32;
        if unsafe { ProcessIdToSessionId(pid, &mut sid) }.is_ok() {
            return Some(sid);
        }
        let map = wts_sessions.get_or_insert_with(|| {
            enumerate_wts_processes()
                .unwrap_or_default()
                .into_iter()
                .map(|e| (e.pid, e.session_id))
                .collect()
        });
        map.get(&pid).copied()
    };

    let mut records = Vec::new();
    let mut pe = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    if unsafe { Process32FirstW(snap.raw(), &mut pe) }.is_ok() {
        loop {
            let pid = pe.th32ProcessID;
            if pid != 0 && pid != cur_pid && resolve_session(pid) == Some(cur_session) {
                let exe_name = utf16_array_to_string(&pe.szExeFile);
                let exe_path = query_limited_process_image_path(pid);
                records.push(ProcessRecord {
                    pid,
                    ppid: pe.th32ParentProcessID,
                    session_id: cur_session,
                    exe_name,
                    exe_path,
                });
            }
            pe.dwSize = size_of::<PROCESSENTRY32W>() as u32;
            if unsafe { Process32NextW(snap.raw(), &mut pe) }.is_err() {
                break;
            }
        }
    }

    (cur_session, records)
}

fn utf16_array_to_string(buf: &[u16]) -> String {
    let nul = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..nul])
}

fn query_limited_process_image_path(pid: u32) -> Option<PathBuf> {
    let guard = OwnedHandle::open_process(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
    let mut buf = vec![0u16; 1024];
    let mut len = buf.len() as u32;
    unsafe {
        QueryFullProcessImageNameW(
            guard.0,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
    }
    .ok()?;
    (len > 0).then(|| PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])))
}

/// Returns `true` if `exe_file_name_lower` is an uninstaller, crashpad, updater, or helper daemon
/// that must never be mistaken for the user's primary application executable.
pub fn is_excluded_auxiliary_exe(exe_file_name_lower: &str, expected_target_leaf: Option<&str>) -> bool {
    let leaf = exe_file_name_lower.trim().to_ascii_lowercase();
    if leaf.is_empty() {
        return true;
    }
    if expected_target_leaf.is_some_and(|exp| exp == leaf) {
        return false;
    }
    leaf.starts_with("uninstall")
        || leaf.starts_with("unins")
        || leaf.starts_with("setup")
        || leaf.starts_with("installer")
        || leaf.starts_with("crashreporter")
        || leaf.starts_with("elevate")
        || matches!(
            leaf.as_str(),
            "crashpad_handler.exe"
                | "updater.exe"
                | "update.exe"
                | "squirrel.exe"
                | "elevation_service.exe"
                | "notification_helper.exe"
                | "chrmstp.exe"
        )
}

fn collect_target_exe_candidates(target: &AppTargetSpec) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let mut push_unique = |p: PathBuf| {
        let norm = normalize_path_key(&p);
        if !norm.is_empty() && !paths.iter().any(|existing: &PathBuf| normalize_path_key(existing) == norm) {
            paths.push(p);
        }
    };
    if let Some(ref exe) = target.exe_path {
        push_unique(exe.clone());
    }
    if let Some(ref lp) = target.launch_path
        && lp
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
    {
        push_unique(lp.clone());
    }
    paths
}

/// Pure, deterministic process matcher implementing Module 1:
/// - Session isolation (`proc.session_id == current_session_id`),
/// - Exact normalized `target_exe_path` matching (ignoring case & `\\?\`),
/// - Squirrel `Update.exe --processStart <App.exe>` and dedicated install-root penetration
///   (excluding uninstaller / crashpad / updater helpers),
/// - Root parent PID & active tray-owner PID priority sorting.
pub fn match_running_app_pids(
    target: &AppTargetSpec,
    processes: &[ProcessRecord],
    current_session_id: u32,
    tray_pids: &HashSet<u32>,
) -> Vec<u32> {
    if !matches!(classify_app_exemption(target), AppExemption::None) {
        return Vec::new();
    }
    // Chromium/Edge multi-profile shortcuts must stay isolated per profile rather than stealing an
    // unrelated profile's background browser process.
    if target.profile_directory.is_some() || target.app_id.contains("::profile=") {
        return Vec::new();
    }

    let target_paths = collect_target_exe_candidates(target);
    if target_paths.is_empty() {
        return Vec::new();
    }

    let expected_squirrel_leaf = target
        .squirrel_process_start
        .as_deref()
        .map(|s| {
            s.trim()
                .rsplit(['\\', '/'])
                .next()
                .unwrap_or(s)
                .trim()
                .to_ascii_lowercase()
        })
        .filter(|s| !s.is_empty());

    let norm_targets: Vec<(String, Option<String>)> = target_paths
        .iter()
        .map(|p| {
            let norm = normalize_path_key(p);
            let leaf = Path::new(&norm)
                .file_name()
                .and_then(|n| n.to_str())
                .map(ToString::to_string);
            (norm, leaf)
        })
        .collect();

    let is_squirrel_wrapper = norm_targets
        .iter()
        .any(|(_, leaf)| leaf.as_deref() == Some("update.exe"));

    let install_dirs: Vec<String> = if is_squirrel_wrapper {
        Vec::new()
    } else {
        target_paths
            .iter()
            .flat_map(|p| extract_app_install_dirs(&normalize_path_key(p)))
            .collect()
    };

    let primary_leaf = expected_squirrel_leaf
        .clone()
        .or_else(|| norm_targets.iter().find_map(|(_, l)| l.clone()));

    let mut matched: Vec<&ProcessRecord> = Vec::new();
    for proc in processes {
        if proc.pid == 0 || proc.session_id != current_session_id {
            continue;
        }
        let proc_leaf = proc
            .exe_path
            .as_deref()
            .and_then(leaf_file_name_lower)
            .unwrap_or_else(|| proc.exe_name.trim().to_ascii_lowercase());
        if proc_leaf.is_empty() || is_excluded_auxiliary_exe(&proc_leaf, primary_leaf.as_deref()) {
            continue;
        }

        let is_match = if let Some(ref proc_exe) = proc.exe_path {
            let proc_norm = normalize_path_key(proc_exe);
            let exact_hit = norm_targets.iter().any(|(t_norm, _)| *t_norm == proc_norm);
            let squirrel_hit = !exact_hit
                && target_paths.iter().any(|pin_exe| {
                    shell_win32::squirrel_stub_matches(
                        pin_exe,
                        target.squirrel_process_start.as_deref(),
                        proc_exe,
                    )
                });
            let install_dir_hit = !exact_hit
                && !squirrel_hit
                && !install_dirs.is_empty()
                && install_dirs.iter().any(|dir| {
                    proc_norm.len() > dir.len()
                        && proc_norm.starts_with(dir.as_str())
                        && matches!(proc_norm.as_bytes().get(dir.len()).copied(), Some(b'\\' | b'/'))
                });
            exact_hit || squirrel_hit || install_dir_hit
        } else {
            // Elevated target process within the same desktop session where QueryFullProcessImageNameW
            // was inaccessible: fall back strictly to exact leaf executable name match.
            primary_leaf
                .as_deref()
                .is_some_and(|exp| exp == proc_leaf && exp != "update.exe")
        };

        if is_match {
            matched.push(proc);
        }
    }

    if matched.is_empty() {
        return Vec::new();
    }

    let matched_pids: HashSet<u32> = matched.iter().map(|p| p.pid).collect();
    matched.sort_by_key(|p| {
        let is_root = !matched_pids.contains(&p.ppid);
        let has_tray = tray_pids.contains(&p.pid);
        (
            !(is_root && has_tray),
            !is_root,
            !has_tray,
            p.pid,
        )
    });

    let mut out = Vec::with_capacity(matched.len());
    for p in matched {
        if !out.contains(&p.pid) {
            out.push(p.pid);
        }
    }
    out
}

/// Checks whether a live `HWND` qualifies as a verified visible main taskbar window, returning
/// its owning PID if valid.
pub fn is_verified_main_window_hwnd(hwnd: isize) -> Option<u32> {
    if hwnd == 0 {
        return None;
    }
    let h = HWND(hwnd as *mut c_void);
    if !unsafe { IsWindow(Some(h)) }.as_bool()
        || !unsafe { IsWindowVisible(h) }.as_bool()
        || unsafe { IsIconic(h) }.as_bool()
        || has_tasklist_deleted_prop(hwnd)
    {
        return None;
    }
    let root = unsafe { GetAncestor(h, GA_ROOT) };
    if !root.0.is_null() && root != h {
        return None;
    }
    if let Ok(owner) = unsafe { GetWindow(h, GW_OWNER) }
        && !owner.0.is_null()
    {
        return None;
    }
    let ex_style = unsafe { GetWindowLongPtrW(h, GWL_EXSTYLE) } as u32;
    if (ex_style & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0 | WS_EX_TRANSPARENT.0)) != 0 {
        return None;
    }
    let class_raw = read_hwnd_class_raw(h);
    if is_empty_immersive_shell_host(&class_raw, ex_style) {
        return None;
    }
    let class_lower = class_raw.to_ascii_lowercase();
    if HIDDEN_WINDOW_CLASS_BLACKLIST
        .iter()
        .any(|blk| *blk == class_lower)
    {
        return None;
    }
    let mut pid = 0u32;
    unsafe {
        let _ = GetWindowThreadProcessId(h, Some(&mut pid));
    }
    (pid != 0).then_some(pid)
}

fn read_hwnd_class_raw(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    if len <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..len as usize])
}

/// Tray icon candidate paired with its runtime blink & identity fields for Stage 1A / Stage 1C.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayWakeTarget {
    pub id: String,
    pub runtime_key: TrayRuntimeKey,
    pub exe_name: String,
    pub is_blinking: bool,
    pub raw_entry: TrayIconEntry,
}

/// Window placement summary returned by `GetWindowPlacement`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WindowPlacementInfo {
    pub show_cmd_maximized: bool,
    pub restore_to_maximized: bool,
    pub normal_width: i32,
    pub normal_height: i32,
}

/// `ShowWindowAsync` command subset used when restoring `SW_HIDE` windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShowWindowCmd {
    ShowNormal,
    ShowMaximized,
}

/// Hidden top-level root window candidate evaluated against Module 2 Step 1D's strict whitelist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HiddenWindowCandidate {
    pub hwnd: isize,
    pub pid: u32,
    pub class_name: String,
    pub is_root: bool,
    pub has_owner: bool,
    pub is_tasklist_deleted: bool,
    pub ex_style: u32,
    pub style: u32,
    pub title_len: usize,
    pub normal_width: i32,
    pub normal_height: i32,
}

fn is_known_main_window_class(class_name: &str) -> bool {
    let lower = class_name.trim().to_ascii_lowercase();
    KNOWN_MAIN_WINDOW_CLASSES.iter().any(|c| *c == lower)
}

/// Pure Module 2 Step 1D whitelist filter rejecting `ITaskList_Deleted`, empty immersive shell
/// hosts (`ApplicationFrameWindow` / `CoreWindow` without `WS_EX_WINDOWEDGE`), IME, GDI+ hook,
/// `DummyWindow`, message-only, and zero-size auxiliary windows before calling `ShowWindowAsync`.
pub fn is_safe_hidden_main_window_candidate(c: &HiddenWindowCandidate) -> bool {
    if c.hwnd == 0 || !c.is_root || c.has_owner || c.is_tasklist_deleted {
        return false;
    }
    let class_trimmed = c.class_name.trim();
    let class_lower = class_trimmed.to_ascii_lowercase();
    if class_lower.is_empty()
        || HIDDEN_WINDOW_CLASS_BLACKLIST
            .iter()
            .any(|blk| *blk == class_lower)
    {
        return false;
    }
    if (class_lower == "applicationframewindow" || class_lower == "windows.ui.core.corewindow")
        && is_empty_immersive_shell_host(
            if class_lower == "applicationframewindow" {
                "ApplicationFrameWindow"
            } else {
                "Windows.UI.Core.CoreWindow"
            },
            c.ex_style,
        )
    {
        return false;
    }
    if (c.ex_style & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0 | WS_EX_TRANSPARENT.0)) != 0 {
        return false;
    }
    if c.title_len == 0 {
        return false;
    }
    let has_std_chrome = (c.style & (WS_SYSMENU.0 | WS_CAPTION.0 | WS_THICKFRAME.0)) != 0;
    if !has_std_chrome && !is_known_main_window_class(&class_lower) {
        return false;
    }
    c.normal_width >= MIN_MAIN_WINDOW_WIDTH_PX && c.normal_height >= MIN_MAIN_WINDOW_HEIGHT_PX
}

/// Returns `true` for tray utilities (such as screenshot tools like `Snipaste`) whose left-click
/// tray action captures the screen rather than opening a main application window.
pub fn is_tray_left_click_non_window_utility(exe_name_or_path: &str) -> bool {
    let trimmed = exe_name_or_path.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return false;
    }
    let leaf = trimmed.rsplit(['\\', '/']).next().unwrap_or(&trimmed);
    NON_WINDOW_TRAY_UTILITIES.contains(&leaf)
}

/// Deterministic outcome produced by [`execute_activate_or_launch`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActivationOutcome {
    LaunchedNewInstanceForced,
    ActivatedUwpApplication,
    SuppressedByPendingLaunchGuard,
    ColdLaunchedNewProcess,
    WokenViaBlinkingTray { hwnd: isize },
    WokenViaCachedHwnd { hwnd: isize },
    WokenViaTrayClick { hwnd: isize },
    WokenViaTrayDoubleClick { hwnd: isize },
    WokenViaTrayMenu,
    WokenViaHiddenHeuristic { hwnd: isize },
    FallbackLaunchedIpcSingleInstance,
    BlockedMultiInstanceImRespawn,
    WakeDispatchedNoSpawn,
}

/// Trait abstracting Win32 window, tray, sleep, and launch calls for deterministic unit tests.
pub trait AppActivationBackend {
    fn is_window(&self, hwnd: isize) -> bool;
    fn is_window_visible(&self, hwnd: isize) -> bool;
    fn is_window_iconic(&self, hwnd: isize) -> bool;
    /// `true` when the shell itself hid `hwnd` (`Alt+Click` / `Hide Others`), not its own app.
    fn is_hidden_by_shell(&self, hwnd: isize) -> bool;
    fn get_window_placement(&self, hwnd: isize) -> WindowPlacementInfo;
    fn force_grant_foreground(&mut self, hwnd: isize, pid: u32) -> bool;
    fn post_syscommand_restore(&mut self, hwnd: isize) -> bool;
    fn show_window_async(&mut self, hwnd: isize, cmd: ShowWindowCmd) -> bool;
    fn set_foreground_window(&mut self, hwnd: isize) -> bool;
    fn find_visible_top_level_window_for_pids(&self, pids: &[u32]) -> Option<isize>;
    fn is_native_popup_menu_open(&self) -> bool;
    fn snapshot_process_visible_popups(&self, pids: &[u32]) -> HashSet<isize>;
    fn detect_hijacked_tray_menu(
        &self,
        pids: &[u32],
        tray: &TrayWakeTarget,
        baseline_popups: &HashSet<isize>,
    ) -> bool;
    fn cancel_tray_popup_menu(&mut self, tray: &TrayWakeTarget);
    fn enumerate_hidden_root_windows(&self, pids: &[u32]) -> Vec<HiddenWindowCandidate>;
    fn send_tray_left_click(&mut self, tray: &TrayWakeTarget) -> bool;
    fn send_tray_double_click(&mut self, tray: &TrayWakeTarget) -> bool;
    fn sleep(&mut self, dur: Duration);
    fn spawn_new_process(&mut self, target: &AppTargetSpec) -> Result<(), String>;
    fn activate_uwp_aumid(&mut self, aumid: &str) -> Result<(), String>;
}

/// Executes the Module 2 & 3 activation/wake/launch decision flow against `backend`.
#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_lines)]
pub fn execute_activate_or_launch<B: AppActivationBackend + ?Sized>(
    target: &AppTargetSpec,
    force_new_instance: bool,
    now: Instant,
    cached_main: Option<MainWindowRecord>,
    matching_pids: &[u32],
    matching_tray: Option<&TrayWakeTarget>,
    pending_guard: &mut PendingLaunchGuard,
    tray_single_click_hijacked: &mut HashSet<AppIdentityKey>,
    backend: &mut B,
) -> ActivationOutcome {
    let keys = target_lookup_keys(target);
    let exemption = classify_app_exemption(target);

    if force_new_instance {
        if let AppExemption::UwpPackaged { ref aumid } = exemption
            && !aumid.is_empty()
        {
            let _ = backend.activate_uwp_aumid(aumid);
            return ActivationOutcome::LaunchedNewInstanceForced;
        }
        let _ = backend.spawn_new_process(target);
        return ActivationOutcome::LaunchedNewInstanceForced;
    }

    match &exemption {
        AppExemption::UwpPackaged { aumid } => {
            if !aumid.is_empty() {
                let _ = backend.activate_uwp_aumid(aumid);
            } else {
                let _ = backend.spawn_new_process(target);
            }
            return ActivationOutcome::ActivatedUwpApplication;
        }
        AppExemption::Explorer | AppExemption::TerminalShell => {
            if !pending_guard.try_acquire_any(&keys, now) {
                return ActivationOutcome::SuppressedByPendingLaunchGuard;
            }
            let _ = backend.spawn_new_process(target);
            return ActivationOutcome::ColdLaunchedNewProcess;
        }
        AppExemption::None => {}
    }

    if matching_pids.is_empty() {
        if !pending_guard.try_acquire_any(&keys, now) {
            return ActivationOutcome::SuppressedByPendingLaunchGuard;
        }
        let _ = backend.spawn_new_process(target);
        return ActivationOutcome::ColdLaunchedNewProcess;
    }

    // Stage 1 — Zero duplicate process spawns while an instance is already alive!
    let mut tray_left_clicked = false;
    let non_window_tray_utility = matching_tray.is_some_and(|t| {
        is_tray_left_click_non_window_utility(&t.exe_name)
            || target
                .exe_path
                .as_deref()
                .and_then(|p| p.to_str())
                .is_some_and(is_tray_left_click_non_window_utility)
    });

    // Step 1A: Blinking tray icon (unread WeChat / QQ notification) takes top priority.
    if let Some(tray) = matching_tray
        && tray.is_blinking
        && !non_window_tray_utility
    {
        let baseline_popups = backend.snapshot_process_visible_popups(matching_pids);
        if backend.send_tray_left_click(tray) {
            tray_left_clicked = true;
            backend.sleep(BLINKING_TRAY_WAIT);
            if let Some(hwnd) = backend.find_visible_top_level_window_for_pids(matching_pids) {
                return ActivationOutcome::WokenViaBlinkingTray { hwnd };
            }
            if backend.detect_hijacked_tray_menu(matching_pids, tray, &baseline_popups) {
                backend.cancel_tray_popup_menu(tray);
                for k in &keys {
                    tray_single_click_hijacked.insert(k.clone());
                }
            }
        }
    }

    // Step 1B: Precisely restore cached `last_known_main_hwnd`. Wait 65 ms and strictly require
    // `IsWindowVisible && !IsIconic` (if UIPI silently dropped the call, penetrate cleanly into
    // Step 1C's Explorer ToolbarWindow32 relay instead of returning early or spawning).
    //
    // A cached window the app hid itself (close-to-tray `SW_HIDE`) is deferred until after Step 1C
    // while its tray icon can wake it: an external `ShowWindowAsync` maps the HWND without the
    // app's own show path, so Qt (WeChat 4.x) keeps it logically hidden, never repaints it, and the
    // window freezes on its last frame while still taking clicks.
    let tray_can_wake = matching_tray.is_some() && !non_window_tray_utility;
    let mut has_valid_cached_hwnd = false;
    let mut deferred_cached_main = None;
    if let Some(rec) = cached_main
        && backend.is_window(rec.hwnd)
    {
        has_valid_cached_hwnd = true;
        let hidden_by_app =
            !backend.is_window_visible(rec.hwnd) && !backend.is_hidden_by_shell(rec.hwnd);
        if tray_can_wake && hidden_by_app {
            deferred_cached_main = Some(rec);
        } else if wake_cached_main_window(backend, rec) {
            return ActivationOutcome::WokenViaCachedHwnd { hwnd: rec.hwnd };
        }
    }

    // Step 1C: Anti-hijack tray left click (`110 ms` -> cancel accidental menu + blacklist ->
    // `WM_LBUTTONDBLCLK` `140 ms`). Also serves as UIPI penetration relay when Step 1B failed.
    let already_hijacked = keys
        .iter()
        .any(|k| tray_single_click_hijacked.contains(k));
    if let Some(tray) = matching_tray
        && !non_window_tray_utility
    {
        if !tray_left_clicked && !already_hijacked {
            let baseline_popups = backend.snapshot_process_visible_popups(matching_pids);
            if backend.send_tray_left_click(tray) {
                backend.sleep(TRAY_LEFT_CLICK_HIJACK_WAIT);
                if let Some(hwnd) = backend.find_visible_top_level_window_for_pids(matching_pids) {
                    return ActivationOutcome::WokenViaTrayClick { hwnd };
                }
                if backend.detect_hijacked_tray_menu(matching_pids, tray, &baseline_popups) {
                    backend.cancel_tray_popup_menu(tray);
                    for k in &keys {
                        tray_single_click_hijacked.insert(k.clone());
                    }
                } else if backend.is_native_popup_menu_open() {
                    return ActivationOutcome::WokenViaTrayMenu;
                }
            }
        }
        if backend.send_tray_double_click(tray) {
            backend.sleep(TRAY_DOUBLE_CLICK_WAIT);
            if let Some(hwnd) = backend.find_visible_top_level_window_for_pids(matching_pids) {
                return ActivationOutcome::WokenViaTrayDoubleClick { hwnd };
            }
        }
    }

    // Step 1B (deferred): the tray icon did not bring the self-hidden cached window back, so show
    // it directly as the last resort before the Step 1D heuristic.
    if let Some(rec) = deferred_cached_main
        && wake_cached_main_window(backend, rec)
    {
        return ActivationOutcome::WokenViaCachedHwnd { hwnd: rec.hwnd };
    }

    // Step 1D: Strict whitelist heuristic over hidden root top-level windows.
    let mut safe_hidden: Vec<HiddenWindowCandidate> = backend
        .enumerate_hidden_root_windows(matching_pids)
        .into_iter()
        .filter(is_safe_hidden_main_window_candidate)
        .collect();
    safe_hidden.sort_by_key(|c| {
        let area = i64::from(c.normal_width).saturating_mul(i64::from(c.normal_height));
        (
            std::cmp::Reverse(is_known_main_window_class(&c.class_name)),
            std::cmp::Reverse(area),
        )
    });

    if let Some(best) = safe_hidden.first() {
        let wp = backend.get_window_placement(best.hwnd);
        let _ = backend.force_grant_foreground(best.hwnd, best.pid);
        let cmd = if wp.show_cmd_maximized || wp.restore_to_maximized {
            ShowWindowCmd::ShowMaximized
        } else {
            ShowWindowCmd::ShowNormal
        };
        let _ = backend.show_window_async(best.hwnd, cmd);
        let _ = backend.set_foreground_window(best.hwnd);
        backend.sleep(HIDDEN_HEURISTIC_WAIT);
        if backend.is_window_visible(best.hwnd) {
            return ActivationOutcome::WokenViaHiddenHeuristic { hwnd: best.hwnd };
        }
        if let Some(hwnd) = backend.find_visible_top_level_window_for_pids(matching_pids) {
            return ActivationOutcome::WokenViaHiddenHeuristic { hwnd };
        }
    }

    // Step 1E: Terminal fallback distinguishing multi-instance IM clients from CreateMutex IPC apps:
    // - If a live main window still exists (`has_valid_cached_hwnd`) or hidden main candidates were
    //   found (`!safe_hidden.is_empty()`), NEVER spawn a second process.
    // - When zero main/hidden windows exist (e.g. Steam destroyed its window & ignored tray clicks),
    //   block `MULTI_INSTANCE_IM_BLOCKLIST` (WeChat/QQ/TIM -> zero spawns) while allowing
    //   single-instance IPC apps (`steam.exe`, `code.exe`, etc.) one relaunch via their Mutex.
    if !has_valid_cached_hwnd && safe_hidden.is_empty() {
        if is_multi_instance_im_blocklisted(target) {
            return ActivationOutcome::BlockedMultiInstanceImRespawn;
        }
        if !pending_guard.try_acquire_any(&keys, now) {
            return ActivationOutcome::SuppressedByPendingLaunchGuard;
        }
        let _ = backend.spawn_new_process(target);
        return ActivationOutcome::FallbackLaunchedIpcSingleInstance;
    }

    ActivationOutcome::WakeDispatchedNoSpawn
}

/// Step 1B body: restores (iconic), shows (hidden), or focuses cached `rec`, then reports whether
/// it is visible and non-minimized after [`CACHED_HWND_UIPI_WAIT`].
fn wake_cached_main_window<B: AppActivationBackend + ?Sized>(
    backend: &mut B,
    rec: MainWindowRecord,
) -> bool {
    let wp = backend.get_window_placement(rec.hwnd);
    let _ = backend.force_grant_foreground(rec.hwnd, rec.pid);

    if backend.is_window_iconic(rec.hwnd) {
        let _ = backend.post_syscommand_restore(rec.hwnd);
        let _ = backend.set_foreground_window(rec.hwnd);
    } else if !backend.is_window_visible(rec.hwnd) {
        let cmd = if wp.show_cmd_maximized || wp.restore_to_maximized {
            ShowWindowCmd::ShowMaximized
        } else {
            ShowWindowCmd::ShowNormal
        };
        let _ = backend.show_window_async(rec.hwnd, cmd);
        let _ = backend.set_foreground_window(rec.hwnd);
    } else {
        let _ = backend.set_foreground_window(rec.hwnd);
    }

    backend.sleep(CACHED_HWND_UIPI_WAIT);
    backend.is_window_visible(rec.hwnd) && !backend.is_window_iconic(rec.hwnd)
}

// ---------------------------------------------------------------------------
// Production Win32 Backend
// ---------------------------------------------------------------------------

struct Win32AppActivationBackend<'a> {
    runtime: Option<&'a Arc<ShellRuntime>>,
    source: &'static str,
}

impl AppActivationBackend for Win32AppActivationBackend<'_> {
    fn is_window(&self, hwnd: isize) -> bool {
        hwnd != 0 && unsafe { IsWindow(Some(HWND(hwnd as *mut c_void))) }.as_bool()
    }

    fn is_window_visible(&self, hwnd: isize) -> bool {
        hwnd != 0 && unsafe { IsWindowVisible(HWND(hwnd as *mut c_void)) }.as_bool()
    }

    fn is_window_iconic(&self, hwnd: isize) -> bool {
        hwnd != 0 && unsafe { IsIconic(HWND(hwnd as *mut c_void)) }.as_bool()
    }

    fn is_hidden_by_shell(&self, hwnd: isize) -> bool {
        shell_win32::is_hwnd_app_hidden(hwnd)
    }

    fn get_window_placement(&self, hwnd: isize) -> WindowPlacementInfo {
        if hwnd == 0 {
            return WindowPlacementInfo::default();
        }
        let mut wp = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        if unsafe { GetWindowPlacement(HWND(hwnd as *mut c_void), &mut wp) }.is_err() {
            return WindowPlacementInfo::default();
        }
        WindowPlacementInfo {
            show_cmd_maximized: wp.showCmd == SW_SHOWMAXIMIZED.0 as u32,
            restore_to_maximized: (wp.flags.0 & WPF_RESTORETOMAXIMIZED.0) != 0,
            normal_width: wp.rcNormalPosition.right - wp.rcNormalPosition.left,
            normal_height: wp.rcNormalPosition.bottom - wp.rcNormalPosition.top,
        }
    }

    fn force_grant_foreground(&mut self, hwnd: isize, pid: u32) -> bool {
        force_grant_window_foreground(hwnd, pid)
    }

    fn post_syscommand_restore(&mut self, hwnd: isize) -> bool {
        if hwnd == 0 {
            return false;
        }
        unsafe {
            PostMessageW(
                Some(HWND(hwnd as *mut c_void)),
                WM_SYSCOMMAND,
                WPARAM(SC_RESTORE as usize),
                LPARAM(0),
            )
        }
        .is_ok()
    }

    fn show_window_async(&mut self, hwnd: isize, cmd: ShowWindowCmd) -> bool {
        if hwnd == 0 {
            return false;
        }
        let sw = match cmd {
            ShowWindowCmd::ShowNormal => SW_SHOWNORMAL,
            ShowWindowCmd::ShowMaximized => SW_SHOWMAXIMIZED,
        };
        unsafe { ShowWindowAsync(HWND(hwnd as *mut c_void), sw) }.as_bool()
    }

    fn set_foreground_window(&mut self, hwnd: isize) -> bool {
        if hwnd == 0 {
            return false;
        }
        unsafe { SetForegroundWindow(HWND(hwnd as *mut c_void)) }.as_bool()
    }

    fn find_visible_top_level_window_for_pids(&self, pids: &[u32]) -> Option<isize> {
        find_visible_main_window_in_pids(pids)
    }

    fn is_native_popup_menu_open(&self) -> bool {
        is_native_popup_menu_open()
    }

    fn snapshot_process_visible_popups(&self, pids: &[u32]) -> HashSet<isize> {
        snapshot_visible_popup_windows_for_pids(pids)
    }

    fn detect_hijacked_tray_menu(
        &self,
        pids: &[u32],
        tray: &TrayWakeTarget,
        baseline_popups: &HashSet<isize>,
    ) -> bool {
        if is_native_popup_menu_open() {
            return true;
        }
        let mut expanded_pids: Vec<u32> = pids.to_vec();
        if tray.raw_entry.hwnd != 0 {
            let mut owner_pid = 0u32;
            unsafe {
                let _ = GetWindowThreadProcessId(
                    HWND(tray.raw_entry.hwnd as *mut c_void),
                    Some(&mut owner_pid),
                );
            }
            if owner_pid != 0 && !expanded_pids.contains(&owner_pid) {
                expanded_pids.push(owner_pid);
            }
        }
        let after = snapshot_visible_popup_windows_for_pids(&expanded_pids);
        after.difference(baseline_popups).next().is_some()
    }

    fn cancel_tray_popup_menu(&mut self, tray: &TrayWakeTarget) {
        if tray.raw_entry.hwnd != 0 {
            let owner = HWND(tray.raw_entry.hwnd as *mut c_void);
            if unsafe { IsWindow(Some(owner)) }.as_bool() {
                unsafe {
                    let _ = PostMessageW(Some(owner), WM_CANCELMODE, WPARAM(0), LPARAM(0));
                }
            }
        }
        cancel_previous_tray_menu_owner();
    }

    fn enumerate_hidden_root_windows(&self, pids: &[u32]) -> Vec<HiddenWindowCandidate> {
        enumerate_hidden_root_windows_for_pids(pids)
    }

    fn send_tray_left_click(&mut self, tray: &TrayWakeTarget) -> bool {
        let ok = shell_win32::send_tray_wake_click(&tray.raw_entry, TrayClickKind::LeftClick)
            .unwrap_or(false);
        if ok
            && tray.is_blinking
            && let Some(rt) = self.runtime
        {
            rt.notify_tray_slot_clicked(tray.runtime_key, &tray.id);
        }
        ok
    }

    fn send_tray_double_click(&mut self, tray: &TrayWakeTarget) -> bool {
        let ok = shell_win32::send_tray_wake_click(&tray.raw_entry, TrayClickKind::DoubleClick)
            .unwrap_or(false);
        if ok
            && tray.is_blinking
            && let Some(rt) = self.runtime
        {
            rt.notify_tray_slot_clicked(tray.runtime_key, &tray.id);
        }
        ok
    }

    fn sleep(&mut self, dur: Duration) {
        thread::sleep(dur);
    }

    fn spawn_new_process(&mut self, target: &AppTargetSpec) -> Result<(), String> {
        launch_target_deelevated_sync(self.source, target)
    }

    fn activate_uwp_aumid(&mut self, aumid: &str) -> Result<(), String> {
        crate::os_services::activate_application(aumid).map(|_| ())
    }
}

fn snapshot_visible_popup_windows_for_pids(pids: &[u32]) -> HashSet<isize> {
    struct ScanCtx {
        pid_set: HashSet<u32>,
        out: HashSet<isize>,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut ScanCtx) };
        if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
            return BOOL(1);
        }
        let mut pid = 0u32;
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        let cls = read_hwnd_class_raw(hwnd);
        if cls == "#32768" {
            ctx.out.insert(hwnd.0 as isize);
            return BOOL(1);
        }
        if pid == 0 || !ctx.pid_set.contains(&pid) {
            return BOOL(1);
        }
        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
        let is_popup = (style & WS_POPUP.0) != 0;
        let mut rc = RECT::default();
        let small_popup = if is_popup && unsafe { GetWindowRect(hwnd, &mut rc) }.is_ok() {
            let w = rc.right - rc.left;
            let h = rc.bottom - rc.top;
            w > 0 && h > 0 && w <= MAX_HIJACK_POPUP_WIDTH_PX && h <= MAX_HIJACK_POPUP_HEIGHT_PX
        } else {
            false
        };
        if small_popup && is_verified_main_window_hwnd(hwnd.0 as isize).is_none() {
            ctx.out.insert(hwnd.0 as isize);
        }
        BOOL(1)
    }

    let mut ctx = ScanCtx {
        pid_set: pids.iter().copied().filter(|&p| p != 0).collect(),
        out: HashSet::new(),
    };
    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut ctx as *mut ScanCtx as isize));
    }
    ctx.out
}

fn find_visible_main_window_in_pids(pids: &[u32]) -> Option<isize> {
    if pids.is_empty() {
        return None;
    }
    struct ScanCtx<'a> {
        pid_set: HashSet<u32>,
        ordered_pids: &'a [u32],
        found: Option<(usize, isize)>,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut ScanCtx<'_>) };
        let raw = hwnd.0 as isize;
        let Some(pid) = is_verified_main_window_hwnd(raw) else {
            return BOOL(1);
        };
        if !ctx.pid_set.contains(&pid) {
            return BOOL(1);
        }
        let rank = ctx
            .ordered_pids
            .iter()
            .position(|&p| p == pid)
            .unwrap_or(usize::MAX);
        if ctx.found.is_none_or(|(best_rank, _)| rank < best_rank) {
            ctx.found = Some((rank, raw));
        }
        BOOL(1)
    }

    let mut ctx = ScanCtx {
        pid_set: pids.iter().copied().filter(|&p| p != 0).collect(),
        ordered_pids: pids,
        found: None,
    };
    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut ctx as *mut ScanCtx<'_> as isize));
    }
    ctx.found.map(|(_, h)| h)
}

fn enumerate_hidden_root_windows_for_pids(pids: &[u32]) -> Vec<HiddenWindowCandidate> {
    if pids.is_empty() {
        return Vec::new();
    }
    struct ScanCtx {
        pid_set: HashSet<u32>,
        results: Vec<HiddenWindowCandidate>,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut ScanCtx) };
        let mut pid = 0u32;
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        if pid == 0 || !ctx.pid_set.contains(&pid) {
            return BOOL(1);
        }
        if unsafe { IsWindowVisible(hwnd) }.as_bool() {
            return BOOL(1);
        }
        let root = unsafe { GetAncestor(hwnd, GA_ROOT) };
        let is_root = root.0.is_null() || root == hwnd;
        let has_owner = unsafe { GetWindow(hwnd, GW_OWNER) }
            .ok()
            .is_some_and(|o| !o.0.is_null());
        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
        let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
        let title_len = unsafe { GetWindowTextLengthW(hwnd) }.max(0) as usize;

        let mut cls_buf = [0u16; 128];
        let cls_len = unsafe { GetClassNameW(hwnd, &mut cls_buf) }.max(0) as usize;
        let class_name = String::from_utf16_lossy(&cls_buf[..cls_len]);

        let mut wp = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        let (normal_width, normal_height) =
            if unsafe { GetWindowPlacement(hwnd, &mut wp) }.is_ok() {
                (
                    wp.rcNormalPosition.right - wp.rcNormalPosition.left,
                    wp.rcNormalPosition.bottom - wp.rcNormalPosition.top,
                )
            } else {
                (0, 0)
            };

        ctx.results.push(HiddenWindowCandidate {
            hwnd: hwnd.0 as isize,
            pid,
            class_name,
            is_root,
            has_owner,
            is_tasklist_deleted: has_tasklist_deleted_prop(hwnd.0 as isize),
            ex_style,
            style,
            title_len,
            normal_width,
            normal_height,
        });
        BOOL(1)
    }

    let mut ctx = ScanCtx {
        pid_set: pids.iter().copied().filter(|&p| p != 0).collect(),
        results: Vec::new(),
    };
    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut ctx as *mut ScanCtx as isize));
    }
    ctx.results
}

fn resolve_matching_tray_and_pids(
    target: &AppTargetSpec,
    processes: &[ProcessRecord],
    tray_entries: &[TrayIconEntry],
) -> (Option<TrayWakeTarget>, HashSet<u32>) {
    let target_paths = collect_target_exe_candidates(target);
    let target_norm_paths: Vec<String> = target_paths.iter().map(|p| normalize_path_key(p)).collect();
    let target_leaves: Vec<String> = target_paths
        .iter()
        .filter_map(|p| leaf_file_name_lower(p))
        .collect();
    let squirrel_leaf = target
        .squirrel_process_start
        .as_deref()
        .and_then(|s| s.trim().rsplit(['\\', '/']).next())
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());

    let proc_by_pid: HashMap<u32, &ProcessRecord> = processes.iter().map(|p| (p.pid, p)).collect();
    let mut tray_pids = HashSet::new();
    let mut best_tray: Option<(bool, TrayWakeTarget)> = None;

    for entry in tray_entries {
        if !entry.is_visible {
            continue;
        }
        let mut owner_pid = 0u32;
        if entry.hwnd != 0 {
            let h = HWND(entry.hwnd as *mut c_void);
            if unsafe { IsWindow(Some(h)) }.as_bool() {
                unsafe {
                    let _ = GetWindowThreadProcessId(h, Some(&mut owner_pid));
                }
            }
        }

        let resolved_tray_exe = shell_win32::resolve_notify_icon_exe_path(&entry.exe_name);
        let tray_norm = if !resolved_tray_exe.as_os_str().is_empty() {
            normalize_path_key(&resolved_tray_exe)
        } else {
            normalize_path_key(Path::new(&entry.exe_name))
        };
        let tray_leaf = Path::new(&tray_norm)
            .file_name()
            .and_then(|n| n.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();

        // Check owner PID's process path (when alive in our session) or tray exe_name match.
        let pid_matches_target = owner_pid != 0
            && proc_by_pid.get(&owner_pid).is_some_and(|p| {
                let p_leaf = p
                    .exe_path
                    .as_deref()
                    .and_then(leaf_file_name_lower)
                    .unwrap_or_else(|| p.exe_name.to_ascii_lowercase());
                let exact_or_sq = p.exe_path.as_deref().is_some_and(|ep| {
                    let ep_norm = normalize_path_key(ep);
                    target_norm_paths.contains(&ep_norm)
                        || target_paths.iter().any(|pin_exe| {
                            shell_win32::squirrel_stub_matches(
                                pin_exe,
                                target.squirrel_process_start.as_deref(),
                                ep,
                            )
                        })
                });
                exact_or_sq
                    || squirrel_leaf.as_deref() == Some(p_leaf.as_str())
                    || target_leaves.contains(&p_leaf)
            });

        let exe_matches_target = !tray_norm.is_empty()
            && (target_norm_paths.contains(&tray_norm)
                || target_paths.iter().any(|pin_exe| {
                    shell_win32::squirrel_stub_matches(
                        pin_exe,
                        target.squirrel_process_start.as_deref(),
                        Path::new(&tray_norm),
                    )
                })
                || (!tray_leaf.is_empty()
                    && (squirrel_leaf.as_deref() == Some(tray_leaf.as_str())
                        || (target_leaves.contains(&tray_leaf) && tray_leaf != "update.exe"))));

        if pid_matches_target || exe_matches_target {
            if owner_pid != 0 {
                tray_pids.insert(owner_pid);
            } else if !tray_leaf.is_empty() {
                for p in processes {
                    let p_leaf = p
                        .exe_path
                        .as_deref()
                        .and_then(leaf_file_name_lower)
                        .unwrap_or_else(|| p.exe_name.to_ascii_lowercase());
                    if p_leaf == tray_leaf {
                        tray_pids.insert(p.pid);
                    }
                }
            }
            let cand = TrayWakeTarget {
                id: entry.id.clone(),
                runtime_key: entry.runtime_key(),
                exe_name: entry.exe_name.clone(),
                is_blinking: entry.is_blinking,
                raw_entry: entry.clone(),
            };
            if best_tray
                .as_ref()
                .is_none_or(|(was_blinking, _)| !*was_blinking && cand.is_blinking)
            {
                best_tray = Some((cand.is_blinking, cand));
            }
        }
    }

    (best_tray.map(|(_, t)| t), tray_pids)
}

/// Returns `true` when `target` corresponds to any visible live system tray icon in `tray_entries`
/// (excluding Explorer, UWP hosts, terminals, and multi-profile Chrome entries) so Dock can keep
/// its soft background-resident indicator lit when 0 desktop windows are open.
pub fn entry_matches_live_tray_icon(
    target: &AppTargetSpec,
    tray_entries: &[TrayIconEntry],
) -> bool {
    if !matches!(classify_app_exemption(target), AppExemption::None)
        || target.profile_directory.is_some()
        || target.app_id.contains("::profile=")
        || tray_entries.is_empty()
    {
        return false;
    }

    let target_paths = collect_target_exe_candidates(target);
    let target_norm_paths: Vec<String> = target_paths.iter().map(|p| normalize_path_key(p)).collect();
    let target_leaves: Vec<String> = target_paths
        .iter()
        .filter_map(|p| leaf_file_name_lower(p))
        .collect();
    let squirrel_leaf = target
        .squirrel_process_start
        .as_deref()
        .and_then(|s| s.trim().rsplit(['\\', '/']).next())
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    let is_squirrel_wrapper = target_leaves.iter().any(|l| l == "update.exe");
    let install_dirs: Vec<String> = if is_squirrel_wrapper {
        Vec::new()
    } else {
        target_paths
            .iter()
            .flat_map(|p| extract_app_install_dirs(&normalize_path_key(p)))
            .collect()
    };

    for entry in tray_entries {
        if !entry.is_visible {
            continue;
        }
        let resolved_tray_exe = shell_win32::resolve_notify_icon_exe_path(&entry.exe_name);
        let tray_path = if !resolved_tray_exe.as_os_str().is_empty() {
            resolved_tray_exe
        } else {
            PathBuf::from(&entry.exe_name)
        };
        let tray_norm = normalize_path_key(&tray_path);
        let tray_leaf = Path::new(&tray_norm)
            .file_name()
            .and_then(|n| n.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        if tray_leaf.is_empty() || is_excluded_auxiliary_exe(&tray_leaf, squirrel_leaf.as_deref()) {
            continue;
        }

        let exact_hit = target_norm_paths.contains(&tray_norm);
        let squirrel_hit = target_paths.iter().any(|pin_exe| {
            shell_win32::squirrel_stub_matches(
                pin_exe,
                target.squirrel_process_start.as_deref(),
                &tray_path,
            )
        });
        let dir_hit = !install_dirs.is_empty()
            && install_dirs.iter().any(|dir| {
                tray_norm.len() > dir.len()
                    && tray_norm.starts_with(dir.as_str())
                    && matches!(tray_norm.as_bytes().get(dir.len()).copied(), Some(b'\\' | b'/'))
            });
        let leaf_hit = squirrel_leaf.as_deref() == Some(tray_leaf.as_str())
            || (target_leaves.contains(&tray_leaf) && tray_leaf != "update.exe");

        if exact_hit || squirrel_hit || dir_hit || leaf_hit {
            return true;
        }
    }

    false
}

/// Gracefully quits or force-terminates a tray-resident background application matching `entry`
/// even when it has 0 open desktop windows (`entry.hwnds` / `entry.windows` empty).
pub fn quit_background_resident_app_async(
    runtime: Arc<ShellRuntime>,
    entry: DockAppEntry,
    force: bool,
) {
    let _ = thread::Builder::new()
        .name("shell-app-quit-resident".into())
        .spawn(move || {
            let target = AppTargetSpec::from_dock_fields(
                entry.app_id.clone(),
                entry.title.clone(),
                entry.exe_path.clone(),
                entry.launch_path.clone(),
                None,
            );
            let (session_id, procs) = snapshot_current_session_processes();
            let tray_entries = runtime.tray_entries_snapshot();
            let (_tray_opt, tray_pids) =
                resolve_matching_tray_and_pids(&target, &procs, &tray_entries);
            let pids = match_running_app_pids(&target, &procs, session_id, &tray_pids);
            if !pids.is_empty()
                && let Err(err) = quit_pids_safely(&pids, force)
            {
                shell_win32::log_warn(format!(
                    "quit_background_resident_app('{}') failed: {err}",
                    entry.title
                ));
            }
            runtime.request_tracker_refresh(false);
            runtime.request_tray_refresh();
            thread::sleep(Duration::from_millis(250));
            runtime.request_tracker_refresh(false);
            runtime.request_tray_refresh();
        });
}

fn launch_target_deelevated_sync(source: &'static str, target: &AppTargetSpec) -> Result<(), String> {
    let path_exists = target.launch_path.as_deref().is_some_and(|p| {
        !crate::state::is_virtual_uwp_launch_path(p) && p.exists()
    });
    match crate::state::decide_app_launch_plan(
        target.launch_path.as_deref(),
        target.aumid.as_deref(),
        path_exists,
    ) {
        crate::state::AppLaunchPlan::ShellPathThenAumid {
            path,
            fallback_aumid,
        } => match launch_shell_path_deelevated_with_url_fallback(&path) {
            Ok(()) => Ok(()),
            Err(err) => {
                let msg = format!("{source} shell launch '{}' failed: {err}", path.display());
                shell_win32::log_warn(&msg);
                eprintln!("[shell-app] {msg}");
                if let Some(aumid) = fallback_aumid {
                    crate::os_services::activate_application(&aumid).map(|_| ())
                } else {
                    Err(err)
                }
            }
        },
        crate::state::AppLaunchPlan::AumidThenShellFolder {
            aumid,
            fallback_path,
        } => match crate::os_services::activate_application(&aumid) {
            Ok(_) => Ok(()),
            Err(err) => {
                let fb = fallback_path
                    .unwrap_or_else(|| PathBuf::from(format!(r"shell:AppsFolder\{aumid}")));
                let fb_res = launch_shell_path_deelevated_with_url_fallback(&fb);
                if let Err(ref fb_err) = fb_res {
                    let msg = format!(
                        "{source} activate_application('{aumid}') & fallback '{}' failed: {err}; {fb_err}",
                        fb.display()
                    );
                    shell_win32::log_warn(&msg);
                    eprintln!("[shell-app] {msg}");
                }
                fb_res
            }
        },
        crate::state::AppLaunchPlan::Unlaunchable => {
            if let Some(ref exe) = target.exe_path {
                launch_shell_path_deelevated_with_url_fallback(exe)
            } else {
                Err(format!("{source} cannot launch '{}': missing target", target.title))
            }
        }
    }
}

fn launch_shell_path_deelevated_with_url_fallback(path: &Path) -> Result<(), String> {
    match launch_path_deelevated(path) {
        Ok(()) => Ok(()),
        Err(err) => {
            let is_url = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("url"));
            if is_url
                && let Some(uri) = shell_win32::icons::parse_url_shortcut_fields(path).url
            {
                return open_settings_uri(&uri)
                    .map_err(|uri_err| format!("{err}; .url fallback '{uri}' failed: {uri_err}"));
            }
            Err(err.to_string())
        }
    }
}

fn try_activate_stage0_window_from_runtime(
    runtime: &ShellRuntime,
    target: &AppTargetSpec,
) -> bool {
    let entries = runtime
        .dock_entries
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let target_keys = target_lookup_keys(target);
    let Some(entry) = entries.iter().find(|e| {
        let e_id = e.app_id.trim().to_ascii_lowercase();
        let e_exe = e.exe_path.as_deref().map(normalize_path_key);
        target_keys
            .iter()
            .any(|k| k == &e_id || e_exe.as_ref().is_some_and(|ex| ex == k))
    }) else {
        return false;
    };

    if !entry.is_running || entry.windows.is_empty() {
        return false;
    }

    let hwnd_to_focus = entry
        .windows
        .iter()
        .find(|w| !w.is_minimized)
        .or_else(|| entry.windows.first())
        .map(|w| w.hwnd)
        .filter(|&h| h != 0);
    let Some(hwnd) = hwnd_to_focus else {
        return false;
    };

    let fallback_path = entry.launch_path.clone().or_else(|| entry.exe_path.clone());
    let _ = thread::Builder::new()
        .name("shell-app-stage0-activate".into())
        .spawn(move || {
            let _ = shell_win32::restore_or_reopen_hwnd(hwnd, fallback_path.as_deref());
        });
    true
}

/// Unified asynchronous activation & single-instance reuse entrypoint for Dock, Apps Launcher,
/// and Spotlight.
///
/// - Checks Stage 0 (`dock_entries` already holds visible/minimized windows) when
///   `!force_new_instance`.
/// - Dispatches Stage 1 (existing process wake) or cold launch off the UI thread on an STA worker.
/// - Invokes `on_cold_launch` **only** when a cold process launch actually proceeds (never when
///   waking a background process or when debounced by [`PendingLaunchGuard`]).
pub fn activate_or_launch_from_runtime(
    source: &'static str,
    runtime: Arc<ShellRuntime>,
    target: AppTargetSpec,
    force_new_instance: bool,
    on_cold_launch: Option<Box<dyn FnOnce() + Send + 'static>>,
) {
    if force_new_instance {
        if let Some(cb) = on_cold_launch {
            cb();
        }
        launch_new_instance_async(source, target);
        return;
    }

    if try_activate_stage0_window_from_runtime(&runtime, &target) {
        return;
    }

    let spawn_res = thread::Builder::new()
        .name("shell-app-activate".into())
        .spawn(move || {
            let now = Instant::now();
            let enriched = AppTargetSpec::from_dock_fields(
                target.app_id.clone(),
                target.title.clone(),
                target.exe_path.clone(),
                target.launch_path.clone(),
                target.aumid.clone(),
            );
            let keys = target_lookup_keys(&enriched);
            let exemption = classify_app_exemption(&enriched);

            let (matching_pids, matching_tray) = match exemption {
                AppExemption::None => {
                    let (session_id, procs) = snapshot_current_session_processes();
                    let tray_entries = runtime.tray_entries_snapshot();
                    let (tray_opt, tray_pids) =
                        resolve_matching_tray_and_pids(&enriched, &procs, &tray_entries);
                    let pids = match_running_app_pids(&enriched, &procs, session_id, &tray_pids);
                    (pids, tray_opt)
                }
                _ => (Vec::new(), None),
            };

            let cached_main = runtime.lookup_last_known_main_window(&keys);
            if let Some(rec) = cached_main
                && !unsafe { IsWindow(Some(HWND(rec.hwnd as *mut c_void))) }.as_bool()
            {
                runtime.invalidate_last_known_main_window(rec.hwnd);
            }

            let is_cold_or_fallback = match &exemption {
                AppExemption::Explorer | AppExemption::TerminalShell => true,
                AppExemption::UwpPackaged { .. } => false,
                AppExemption::None => matching_pids.is_empty(),
            };
            if is_cold_or_fallback
                && !runtime.try_acquire_pending_launch(&keys, now)
            {
                return;
            }
            if is_cold_or_fallback && let Some(cb) = on_cold_launch {
                cb();
            }

            let mut backend = Win32AppActivationBackend {
                runtime: Some(&runtime),
                source,
            };
            let outcome = match (&exemption, matching_pids.is_empty()) {
                (AppExemption::Explorer | AppExemption::TerminalShell, _)
                | (AppExemption::None, true) => {
                    // Direct cold launch using runtime-acquired debounce slot.
                    let _ = backend.spawn_new_process(&enriched);
                    ActivationOutcome::ColdLaunchedNewProcess
                }
                _ => {
                    // Snapshot active debounce & hijacked-tray keys without holding locks across Win32 calls.
                    let mut local_guard = runtime.snapshot_pending_launch_for_keys(&keys, now);
                    let mut hijacked = runtime.snapshot_tray_single_click_hijacked();
                    let hijacked_before_len = hijacked.len();
                    let out = execute_activate_or_launch(
                        &enriched,
                        false,
                        now,
                        cached_main,
                        &matching_pids,
                        matching_tray.as_ref(),
                        &mut local_guard,
                        &mut hijacked,
                        &mut backend,
                    );
                    if hijacked.len() > hijacked_before_len {
                        let new_keys: Vec<String> = hijacked.into_iter().collect();
                        runtime.mark_tray_single_click_hijacked(&new_keys);
                    }
                    if matches!(out, ActivationOutcome::FallbackLaunchedIpcSingleInstance) {
                        let _ = runtime.try_acquire_pending_launch(&keys, now);
                    }
                    out
                }
            };
            shell_win32::log_info(format!(
                "app_activator[{source}] app='{}' pids={matching_pids:?} outcome={outcome:?}",
                enriched.app_id
            ));
        });

    if let Err(err) = spawn_res {
        let msg = format!("{source} spawn shell-app-activate failed: {err}");
        shell_win32::log_warn(&msg);
        eprintln!("[shell-app] {msg}");
    }
}

/// Launches a fresh instance / new window directly (used by `Shift + Click` and `"打开新窗口"`).
///
/// Bypasses single-instance reuse and [`PendingLaunchGuard`], while respecting UWP AUMID
/// activation and Explorer COM de-elevation when elevated.
pub fn launch_new_instance_async(source: &'static str, target: AppTargetSpec) {
    let path_exists = target.launch_path.as_deref().is_some_and(|p| {
        !crate::state::is_virtual_uwp_launch_path(p) && p.exists()
    });
    let resolved_aumid =
        crate::state::resolve_uwp_aumid(target.aumid.as_deref(), target.launch_path.as_deref());
    match crate::state::decide_app_launch_plan(
        target.launch_path.as_deref(),
        resolved_aumid.as_deref(),
        path_exists,
    ) {
        crate::state::AppLaunchPlan::AumidThenShellFolder {
            aumid,
            fallback_path,
        } => {
            let aumid_log = aumid.clone();
            crate::os_services::activate_application_async(
                aumid.clone(),
                Some(Box::new(move |res| {
                    if let Err(err) = res {
                        let msg = format!(
                            "{source} activate_application('{aumid_log}') failed: {err}"
                        );
                        shell_win32::log_warn(&msg);
                        eprintln!("[shell-app] {msg}");
                        let fb = fallback_path
                            .unwrap_or_else(|| PathBuf::from(format!(r"shell:AppsFolder\{aumid}")));
                        let _ = thread::Builder::new()
                            .name("shell-app-new-instance".into())
                            .spawn(move || {
                                let _ = launch_shell_path_deelevated_with_url_fallback(&fb);
                            });
                    }
                })),
            );
        }
        _ => {
            let spawn_res = thread::Builder::new()
                .name("shell-app-new-instance".into())
                .spawn(move || {
                    if let Err(err) = launch_target_deelevated_sync(source, &target) {
                        let msg = format!("{source} new instance failed: {err}");
                        shell_win32::log_warn(&msg);
                        eprintln!("[shell-app] {msg}");
                    }
                });
            if let Err(err) = spawn_res {
                let msg = format!("{source} spawn shell-app-new-instance failed: {err}");
                shell_win32::log_warn(&msg);
                eprintln!("[shell-app] {msg}");
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Module 4 Unit Tests (6 Core Scenarios + Wrapper/Priority Tests)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::WS_EX_WINDOWEDGE;

    #[derive(Clone)]
    struct MockWindow {
        hwnd: isize,
        pid: u32,
        visible: bool,
        iconic: bool,
        placement: WindowPlacementInfo,
        class_name: String,
        is_root: bool,
        has_owner: bool,
        is_tasklist_deleted: bool,
        ex_style: u32,
        style: u32,
        title_len: usize,
    }

    #[derive(Default)]
    struct MockActivationBackend {
        windows: HashMap<isize, MockWindow>,
        popup_menu_open: bool,
        baseline_popups_snapshot: HashSet<isize>,
        hijack_menu_on_left_click: bool,
        popup_windows_after_left_click: HashSet<isize>,
        left_click_triggered_popup: bool,
        tray_popup_canceled_count: usize,
        ignore_show_window_due_to_uipi: bool,
        tray_left_clicks: usize,
        tray_double_clicks: usize,
        grant_foreground_calls: Vec<(isize, u32)>,
        syscommand_restore_calls: Vec<isize>,
        show_window_async_calls: Vec<(isize, ShowWindowCmd)>,
        set_foreground_calls: Vec<isize>,
        spawn_new_process_calls: usize,
        activate_uwp_calls: Vec<String>,
        slept_ms: Vec<u64>,
        show_window_on_tray_left_hwnd: Option<isize>,
        show_window_on_tray_double_hwnd: Option<isize>,
        shell_hidden_hwnds: HashSet<isize>,
    }

    impl MockActivationBackend {
        fn insert_window(&mut self, win: MockWindow) {
            self.windows.insert(win.hwnd, win);
        }
    }

    impl AppActivationBackend for MockActivationBackend {
        fn is_window(&self, hwnd: isize) -> bool {
            self.windows.contains_key(&hwnd)
        }

        fn is_window_visible(&self, hwnd: isize) -> bool {
            self.windows.get(&hwnd).is_some_and(|w| w.visible)
        }

        fn is_window_iconic(&self, hwnd: isize) -> bool {
            self.windows.get(&hwnd).is_some_and(|w| w.iconic)
        }

        fn is_hidden_by_shell(&self, hwnd: isize) -> bool {
            self.shell_hidden_hwnds.contains(&hwnd)
        }

        fn get_window_placement(&self, hwnd: isize) -> WindowPlacementInfo {
            self.windows
                .get(&hwnd)
                .map(|w| w.placement)
                .unwrap_or_default()
        }

        fn force_grant_foreground(&mut self, hwnd: isize, pid: u32) -> bool {
            self.grant_foreground_calls.push((hwnd, pid));
            true
        }

        fn post_syscommand_restore(&mut self, hwnd: isize) -> bool {
            self.syscommand_restore_calls.push(hwnd);
            if !self.ignore_show_window_due_to_uipi
                && let Some(w) = self.windows.get_mut(&hwnd)
            {
                w.iconic = false;
                w.visible = true;
            }
            true
        }

        fn show_window_async(&mut self, hwnd: isize, cmd: ShowWindowCmd) -> bool {
            self.show_window_async_calls.push((hwnd, cmd));
            if !self.ignore_show_window_due_to_uipi
                && let Some(w) = self.windows.get_mut(&hwnd)
            {
                w.visible = true;
            }
            true
        }

        fn set_foreground_window(&mut self, hwnd: isize) -> bool {
            self.set_foreground_calls.push(hwnd);
            true
        }

        fn find_visible_top_level_window_for_pids(&self, pids: &[u32]) -> Option<isize> {
            self.windows
                .values()
                .find(|w| w.visible && pids.contains(&w.pid))
                .map(|w| w.hwnd)
        }

        fn is_native_popup_menu_open(&self) -> bool {
            self.popup_menu_open
        }

        fn snapshot_process_visible_popups(&self, _pids: &[u32]) -> HashSet<isize> {
            self.baseline_popups_snapshot.clone()
        }

        fn detect_hijacked_tray_menu(
            &self,
            _pids: &[u32],
            _tray: &TrayWakeTarget,
            baseline_popups: &HashSet<isize>,
        ) -> bool {
            self.left_click_triggered_popup
                && self
                    .popup_windows_after_left_click
                    .iter()
                    .any(|hwnd| !baseline_popups.contains(hwnd))
        }

        fn cancel_tray_popup_menu(&mut self, _tray: &TrayWakeTarget) {
            self.tray_popup_canceled_count += 1;
            self.left_click_triggered_popup = false;
            self.popup_windows_after_left_click.clear();
        }

        fn enumerate_hidden_root_windows(&self, pids: &[u32]) -> Vec<HiddenWindowCandidate> {
            self.windows
                .values()
                .filter(|w| !w.visible && pids.contains(&w.pid))
                .map(|w| HiddenWindowCandidate {
                    hwnd: w.hwnd,
                    pid: w.pid,
                    class_name: w.class_name.clone(),
                    is_root: w.is_root,
                    has_owner: w.has_owner,
                    is_tasklist_deleted: w.is_tasklist_deleted,
                    ex_style: w.ex_style,
                    style: w.style,
                    title_len: w.title_len,
                    normal_width: w.placement.normal_width,
                    normal_height: w.placement.normal_height,
                })
                .collect()
        }

        fn send_tray_left_click(&mut self, _tray: &TrayWakeTarget) -> bool {
            self.tray_left_clicks += 1;
            if self.hijack_menu_on_left_click {
                self.left_click_triggered_popup = true;
            }
            if let Some(hwnd) = self.show_window_on_tray_left_hwnd
                && let Some(w) = self.windows.get_mut(&hwnd)
            {
                w.visible = true;
            }
            true
        }

        fn send_tray_double_click(&mut self, _tray: &TrayWakeTarget) -> bool {
            self.tray_double_clicks += 1;
            if let Some(hwnd) = self.show_window_on_tray_double_hwnd
                && let Some(w) = self.windows.get_mut(&hwnd)
            {
                w.visible = true;
            }
            true
        }

        fn sleep(&mut self, dur: Duration) {
            self.slept_ms.push(dur.as_millis() as u64);
        }

        fn spawn_new_process(&mut self, _target: &AppTargetSpec) -> Result<(), String> {
            self.spawn_new_process_calls += 1;
            Ok(())
        }

        fn activate_uwp_aumid(&mut self, aumid: &str) -> Result<(), String> {
            self.activate_uwp_calls.push(aumid.to_string());
            Ok(())
        }
    }

    fn wechat_target() -> AppTargetSpec {
        AppTargetSpec {
            app_id: r"d:\program files\tencent\weixin\weixin.exe".to_string(),
            title: "微信".to_string(),
            exe_path: Some(PathBuf::from(r"D:\Program Files\Tencent\Weixin\Weixin.exe")),
            launch_path: Some(PathBuf::from(r"D:\Program Files\Tencent\Weixin\Weixin.exe")),
            ..Default::default()
        }
    }

    #[test]
    fn test_1_wechat_hidden_to_tray_wakes_cached_main_hwnd_without_spawning() {
        let mut memory = MainWindowMemory::default();
        let target = wechat_target();
        let keys = target_lookup_keys(&target);
        memory.record_visible_main_window(&keys, 0x1234, 4242);

        let cached = memory.lookup(&keys);
        assert_eq!(cached, Some(MainWindowRecord { hwnd: 0x1234, pid: 4242 }));

        let mut backend = MockActivationBackend::default();
        backend.insert_window(MockWindow {
            hwnd: 0x1234,
            pid: 4242,
            visible: false, // Closed to tray via SW_HIDE
            iconic: false,
            placement: WindowPlacementInfo {
                show_cmd_maximized: true,
                restore_to_maximized: true,
                normal_width: 1000,
                normal_height: 700,
            },
            class_name: "WeChatMainWndForPC".to_string(),
            is_root: true,
            has_owner: false,
            is_tasklist_deleted: false,
            ex_style: 0,
            style: WS_SYSMENU.0 | WS_CAPTION.0,
            title_len: 2,
        });

        let mut guard = PendingLaunchGuard::default();
        let mut hijacked = HashSet::new();
        let outcome = execute_activate_or_launch(
            &target,
            false,
            Instant::now(),
            cached,
            &[4242],
            None,
            &mut guard,
            &mut hijacked,
            &mut backend,
        );

        assert_eq!(outcome, ActivationOutcome::WokenViaCachedHwnd { hwnd: 0x1234 });
        assert_eq!(backend.spawn_new_process_calls, 0);
        assert_eq!(backend.grant_foreground_calls, vec![(0x1234, 4242)]);
        assert_eq!(
            backend.show_window_async_calls,
            vec![(0x1234, ShowWindowCmd::ShowMaximized)]
        );
        assert_eq!(backend.set_foreground_calls, vec![0x1234]);
        assert!(backend.slept_ms.contains(&65));
    }

    #[test]
    fn test_2_blinking_tray_icon_takes_priority_over_cached_hwnd_without_spawning() {
        let target = wechat_target();
        let mut backend = MockActivationBackend::default();
        backend.insert_window(MockWindow {
            hwnd: 0x2222,
            pid: 5500,
            visible: false,
            iconic: false,
            placement: WindowPlacementInfo {
                normal_width: 960,
                normal_height: 680,
                ..Default::default()
            },
            class_name: "WeChatMainWndForPC".to_string(),
            is_root: true,
            has_owner: false,
            is_tasklist_deleted: false,
            ex_style: 0,
            style: WS_SYSMENU.0 | WS_CAPTION.0,
            title_len: 2,
        });
        backend.show_window_on_tray_left_hwnd = Some(0x2222);

        let tray = TrayWakeTarget {
            id: "wechat-tray".to_string(),
            runtime_key: (77, 0),
            exe_name: "Weixin.exe".to_string(),
            is_blinking: true,
            raw_entry: TrayIconEntry::default(),
        };

        let mut guard = PendingLaunchGuard::default();
        let mut hijacked = HashSet::new();
        let outcome = execute_activate_or_launch(
            &target,
            false,
            Instant::now(),
            Some(MainWindowRecord {
                hwnd: 0x2222,
                pid: 5500,
            }),
            &[5500],
            Some(&tray),
            &mut guard,
            &mut hijacked,
            &mut backend,
        );

        assert_eq!(outcome, ActivationOutcome::WokenViaBlinkingTray { hwnd: 0x2222 });
        assert_eq!(backend.tray_left_clicks, 1);
        assert!(backend.show_window_async_calls.is_empty());
        assert_eq!(backend.spawn_new_process_calls, 0);
        assert_eq!(backend.slept_ms, vec![90]);
    }

    #[test]
    fn test_3_clash_verge_lightweight_mode_destroyed_hwnd_escalates_to_tray_double_click() {
        let target = AppTargetSpec {
            app_id: r"c:\program files\clash verge\clash-verge.exe".to_string(),
            title: "Clash Verge".to_string(),
            exe_path: Some(PathBuf::from(r"C:\Program Files\Clash Verge\clash-verge.exe")),
            launch_path: Some(PathBuf::from(r"C:\Program Files\Clash Verge\clash-verge.exe")),
            ..Default::default()
        };

        let mut backend = MockActivationBackend::default();
        // Old cached HWND 0x9999 was destroyed (`!IsWindow`), so only a newly created window
        // appears upon tray double-click.
        backend.insert_window(MockWindow {
            hwnd: 0xAAAA,
            pid: 8800,
            visible: false,
            iconic: false,
            placement: WindowPlacementInfo {
                normal_width: 900,
                normal_height: 640,
                ..Default::default()
            },
            class_name: "TauriWindow".to_string(),
            is_root: true,
            has_owner: false,
            is_tasklist_deleted: false,
            ex_style: 0,
            style: WS_SYSMENU.0 | WS_CAPTION.0,
            title_len: 11,
        });
        backend.show_window_on_tray_double_hwnd = Some(0xAAAA);

        let tray = TrayWakeTarget {
            id: "clash-tray".to_string(),
            runtime_key: (88, 0),
            exe_name: "clash-verge.exe".to_string(),
            is_blinking: false,
            raw_entry: TrayIconEntry::default(),
        };

        let mut guard = PendingLaunchGuard::default();
        let mut hijacked = HashSet::new();
        let outcome = execute_activate_or_launch(
            &target,
            false,
            Instant::now(),
            Some(MainWindowRecord {
                hwnd: 0x9999, // Destroyed in lightweight mode
                pid: 8800,
            }),
            &[8800],
            Some(&tray),
            &mut guard,
            &mut hijacked,
            &mut backend,
        );

        assert_eq!(outcome, ActivationOutcome::WokenViaTrayDoubleClick { hwnd: 0xAAAA });
        assert_eq!(backend.tray_left_clicks, 1);
        assert_eq!(backend.tray_double_clicks, 1);
        assert_eq!(backend.spawn_new_process_calls, 0);
        assert!(backend.slept_ms.contains(&110));
        assert!(backend.slept_ms.contains(&140));
    }

    #[test]
    fn test_4_hidden_heuristic_rejects_auxiliary_windows_and_shows_only_real_main_window() {
        let target = AppTargetSpec {
            app_id: r"d:\apps\demo\demo.exe".to_string(),
            title: "Demo".to_string(),
            exe_path: Some(PathBuf::from(r"D:\Apps\Demo\demo.exe")),
            launch_path: Some(PathBuf::from(r"D:\Apps\Demo\demo.exe")),
            ..Default::default()
        };

        let mut backend = MockActivationBackend::default();
        // 1. MSCTFIME UI
        backend.insert_window(MockWindow {
            hwnd: 0x101,
            pid: 9001,
            visible: false,
            iconic: false,
            placement: WindowPlacementInfo {
                normal_width: 400,
                normal_height: 300,
                ..Default::default()
            },
            class_name: "MSCTFIME UI".to_string(),
            is_root: true,
            has_owner: false,
            is_tasklist_deleted: false,
            ex_style: 0,
            style: WS_SYSMENU.0,
            title_len: 5,
        });
        // 2. GDI+ Hook Window Class
        backend.insert_window(MockWindow {
            hwnd: 0x102,
            pid: 9001,
            visible: false,
            iconic: false,
            placement: WindowPlacementInfo {
                normal_width: 400,
                normal_height: 300,
                ..Default::default()
            },
            class_name: "GDI+ Hook Window Class".to_string(),
            is_root: true,
            has_owner: false,
            is_tasklist_deleted: false,
            ex_style: 0,
            style: WS_SYSMENU.0,
            title_len: 5,
        });
        // 3. 0x0 untitled auxiliary hidden window
        backend.insert_window(MockWindow {
            hwnd: 0x103,
            pid: 9001,
            visible: false,
            iconic: false,
            placement: WindowPlacementInfo {
                normal_width: 0,
                normal_height: 0,
                ..Default::default()
            },
            class_name: "HelperHiddenWnd".to_string(),
            is_root: true,
            has_owner: false,
            is_tasklist_deleted: false,
            ex_style: 0,
            style: WS_SYSMENU.0,
            title_len: 0,
        });
        // 4. Genuine 900x640 titled main window
        backend.insert_window(MockWindow {
            hwnd: 0x104,
            pid: 9001,
            visible: false,
            iconic: false,
            placement: WindowPlacementInfo {
                normal_width: 900,
                normal_height: 640,
                ..Default::default()
            },
            class_name: "DemoMainFrame".to_string(),
            is_root: true,
            has_owner: false,
            is_tasklist_deleted: false,
            ex_style: 0,
            style: WS_SYSMENU.0 | WS_CAPTION.0 | WS_THICKFRAME.0,
            title_len: 10,
        });

        let mut guard = PendingLaunchGuard::default();
        let mut hijacked = HashSet::new();
        let outcome = execute_activate_or_launch(
            &target,
            false,
            Instant::now(),
            None,
            &[9001],
            None,
            &mut guard,
            &mut hijacked,
            &mut backend,
        );

        assert_eq!(outcome, ActivationOutcome::WokenViaHiddenHeuristic { hwnd: 0x104 });
        assert_eq!(
            backend.show_window_async_calls,
            vec![(0x104, ShowWindowCmd::ShowNormal)]
        );
        assert_eq!(backend.spawn_new_process_calls, 0);
    }

    #[test]
    fn test_5_explorer_session0_and_terminal_exemptions_behave_safely() {
        // (a) explorer.exe exemption: background desktop explorer.exe must NEVER be matched or tray-clicked.
        let explorer_target = AppTargetSpec {
            app_id: r"c:\windows\explorer.exe".to_string(),
            title: "File Explorer".to_string(),
            exe_path: Some(PathBuf::from(r"C:\Windows\explorer.exe")),
            launch_path: Some(PathBuf::from(r"C:\Windows\explorer.exe")),
            ..Default::default()
        };
        let procs = vec![ProcessRecord {
            pid: 1000,
            ppid: 4,
            session_id: 1,
            exe_name: "explorer.exe".to_string(),
            exe_path: Some(PathBuf::from(r"C:\Windows\explorer.exe")),
        }];
        assert!(
            match_running_app_pids(&explorer_target, &procs, 1, &HashSet::new()).is_empty(),
            "explorer.exe background shell must never match as an open folder window"
        );
        let mut backend_exp = MockActivationBackend::default();
        let mut guard = PendingLaunchGuard::default();
        let mut hijacked = HashSet::new();
        let out_exp = execute_activate_or_launch(
            &explorer_target,
            false,
            Instant::now(),
            None,
            &[],
            None,
            &mut guard,
            &mut hijacked,
            &mut backend_exp,
        );
        assert_eq!(out_exp, ActivationOutcome::ColdLaunchedNewProcess);
        assert_eq!(backend_exp.spawn_new_process_calls, 1);

        // (b) Session 0 isolation: target exe running in Session 0 must NOT match Session 1 desktop.
        let app_target = wechat_target();
        let session0_procs = vec![ProcessRecord {
            pid: 2000,
            ppid: 500,
            session_id: 0,
            exe_name: "Weixin.exe".to_string(),
            exe_path: Some(PathBuf::from(r"D:\Program Files\Tencent\Weixin\Weixin.exe")),
        }];
        let matched = match_running_app_pids(&app_target, &session0_procs, 1, &HashSet::new());
        assert!(matched.is_empty(), "Session 0 service/process must never match Session 1");
        let mut backend_s0 = MockActivationBackend::default();
        let out_s0 = execute_activate_or_launch(
            &app_target,
            false,
            Instant::now(),
            None,
            &matched,
            None,
            &mut guard,
            &mut hijacked,
            &mut backend_s0,
        );
        assert_eq!(out_s0, ActivationOutcome::ColdLaunchedNewProcess);
        assert_eq!(backend_s0.spawn_new_process_calls, 1);

        // (c) Terminal interpreter exemption: background hidden powershell.exe must not be SW_SHOW'n.
        let ps_target = AppTargetSpec {
            app_id: r"c:\windows\system32\windowspowershell\v1.0\powershell.exe".to_string(),
            title: "Windows PowerShell".to_string(),
            exe_path: Some(PathBuf::from(
                r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
            )),
            launch_path: Some(PathBuf::from(
                r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
            )),
            ..Default::default()
        };
        let ps_procs = vec![ProcessRecord {
            pid: 3000,
            ppid: 1200,
            session_id: 1,
            exe_name: "powershell.exe".to_string(),
            exe_path: ps_target.exe_path.clone(),
        }];
        assert!(match_running_app_pids(&ps_target, &ps_procs, 1, &HashSet::new()).is_empty());
        let mut backend_ps = MockActivationBackend::default();
        let out_ps = execute_activate_or_launch(
            &ps_target,
            false,
            Instant::now(),
            None,
            &[],
            None,
            &mut guard,
            &mut hijacked,
            &mut backend_ps,
        );
        assert_eq!(out_ps, ActivationOutcome::ColdLaunchedNewProcess);
        assert_eq!(backend_ps.spawn_new_process_calls, 1);
        assert!(backend_ps.show_window_async_calls.is_empty());
    }

    #[test]
    fn test_6_cold_launch_debounce_blocks_200ms_double_click_and_shift_bypasses() {
        let target = AppTargetSpec {
            app_id: r"c:\program files\steam\steam.exe".to_string(),
            title: "Steam".to_string(),
            exe_path: Some(PathBuf::from(r"C:\Program Files\Steam\steam.exe")),
            launch_path: Some(PathBuf::from(r"C:\Program Files\Steam\steam.exe")),
            ..Default::default()
        };
        let keys = target_lookup_keys(&target);
        let mut guard = PendingLaunchGuard::default();
        let mut hijacked = HashSet::new();
        let mut backend = MockActivationBackend::default();
        let t0 = Instant::now();

        let first = execute_activate_or_launch(
            &target,
            false,
            t0,
            None,
            &[],
            None,
            &mut guard,
            &mut hijacked,
            &mut backend,
        );
        assert_eq!(first, ActivationOutcome::ColdLaunchedNewProcess);
        assert_eq!(backend.spawn_new_process_calls, 1);

        // Habitual double-click 200ms later is debounced -> still only 1 spawn.
        let second = execute_activate_or_launch(
            &target,
            false,
            t0 + Duration::from_millis(200),
            None,
            &[],
            None,
            &mut guard,
            &mut hijacked,
            &mut backend,
        );
        assert_eq!(second, ActivationOutcome::SuppressedByPendingLaunchGuard);
        assert_eq!(backend.spawn_new_process_calls, 1);

        // Shift + Left Click explicitly bypasses both debounce and running-process reuse.
        let forced = execute_activate_or_launch(
            &target,
            true,
            t0 + Duration::from_millis(250),
            None,
            &[7777],
            None,
            &mut guard,
            &mut hijacked,
            &mut backend,
        );
        assert_eq!(forced, ActivationOutcome::LaunchedNewInstanceForced);
        assert_eq!(backend.spawn_new_process_calls, 2);

        // Once the first window renders on screen, `clear_keys` releases the lock immediately.
        guard.clear_keys(&keys);
        let after_clear = execute_activate_or_launch(
            &target,
            false,
            t0 + Duration::from_millis(300),
            None,
            &[],
            None,
            &mut guard,
            &mut hijacked,
            &mut backend,
        );
        assert_eq!(after_clear, ActivationOutcome::ColdLaunchedNewProcess);
        assert_eq!(backend.spawn_new_process_calls, 3);
    }

    #[test]
    fn squirrel_penetration_auxiliary_exclusions_and_root_tray_sorting() {
        let discord = AppTargetSpec {
            app_id: r"c:\users\dev\appdata\local\discord\update.exe".to_string(),
            title: "Discord".to_string(),
            exe_path: Some(PathBuf::from(
                r"C:\Users\dev\AppData\Local\Discord\Update.exe",
            )),
            launch_path: Some(PathBuf::from(
                r"C:\Users\dev\AppData\Roaming\Microsoft\Windows\Start Menu\Discord.lnk",
            )),
            squirrel_process_start: Some("discord.exe".to_string()),
            ..Default::default()
        };

        let procs = vec![
            // Auxiliary helpers in same dir must be excluded:
            ProcessRecord {
                pid: 101,
                ppid: 1,
                session_id: 1,
                exe_name: "crashpad_handler.exe".to_string(),
                exe_path: Some(PathBuf::from(
                    r"C:\Users\dev\AppData\Local\Discord\app-1.0.91\crashpad_handler.exe",
                )),
            },
            ProcessRecord {
                pid: 102,
                ppid: 1,
                session_id: 1,
                exe_name: "Update.exe".to_string(),
                exe_path: Some(PathBuf::from(
                    r"C:\Users\dev\AppData\Local\Discord\Update.exe",
                )),
            },
            // Child renderer/helper process (ppid == 200):
            ProcessRecord {
                pid: 205,
                ppid: 200,
                session_id: 1,
                exe_name: "Discord.exe".to_string(),
                exe_path: Some(PathBuf::from(
                    r"C:\Users\dev\AppData\Local\Discord\app-1.0.91\Discord.exe",
                )),
            },
            // Root browser process holding tray icon:
            ProcessRecord {
                pid: 200,
                ppid: 50, // parent outside matched set -> root!
                session_id: 1,
                exe_name: "Discord.exe".to_string(),
                exe_path: Some(PathBuf::from(
                    r"C:\Users\dev\AppData\Local\Discord\app-1.0.91\Discord.exe",
                )),
            },
        ];

        let mut tray_pids = HashSet::new();
        tray_pids.insert(200);
        let result = match_running_app_pids(&discord, &procs, 1, &tray_pids);
        assert_eq!(result, vec![200, 205]);
    }

    #[test]
    fn patch_1_three_tier_aumid_identity_and_ghost_window_filters() {
        let pinned_stub = AppTargetSpec {
            app_id: r"c:\users\dev\appdata\local\discord\update.exe".to_string(),
            title: "Discord".to_string(),
            exe_path: Some(PathBuf::from(r"C:\Users\dev\AppData\Local\Discord\Update.exe")),
            aumid: Some("Com.Squirrel.Discord.Discord".to_string()),
            ..Default::default()
        };
        let running_window = AppTargetSpec {
            app_id: r"c:\users\dev\appdata\local\discord\app-1.0.91\discord.exe".to_string(),
            title: "Discord".to_string(),
            exe_path: Some(PathBuf::from(
                r"C:\Users\dev\AppData\Local\Discord\app-1.0.91\Discord.exe",
            )),
            aumid: Some("com.squirrel.Discord.Discord".to_string()),
            ..Default::default()
        };
        assert_eq!(
            canonical_app_identity_key(&pinned_stub),
            canonical_app_identity_key(&running_window)
        );
        assert_eq!(
            canonical_app_identity_key(&pinned_stub),
            "com.squirrel.discord.discord"
        );

        let base = HiddenWindowCandidate {
            hwnd: 0x3001,
            pid: 9100,
            class_name: "DemoMainFrame".to_string(),
            is_root: true,
            has_owner: false,
            is_tasklist_deleted: false,
            ex_style: 0,
            style: WS_SYSMENU.0 | WS_CAPTION.0 | WS_THICKFRAME.0,
            title_len: 8,
            normal_width: 960,
            normal_height: 680,
        };
        assert!(is_safe_hidden_main_window_candidate(&base));

        // ITaskList_Deleted ghost window must be rejected immediately.
        let mut deleted = base.clone();
        deleted.is_tasklist_deleted = true;
        assert!(!is_safe_hidden_main_window_candidate(&deleted));

        // Empty immersive shell hosts without WS_EX_WINDOWEDGE must be rejected.
        let mut bare_uwp = base.clone();
        bare_uwp.class_name = "ApplicationFrameWindow".to_string();
        bare_uwp.ex_style = 0;
        assert!(!is_safe_hidden_main_window_candidate(&bare_uwp));

        let mut bare_core = base.clone();
        bare_core.class_name = "Windows.UI.Core.CoreWindow".to_string();
        bare_core.ex_style = 0;
        assert!(!is_safe_hidden_main_window_candidate(&bare_core));

        // Genuine UWP frame with WS_EX_WINDOWEDGE remains eligible.
        let mut real_uwp = base;
        real_uwp.class_name = "ApplicationFrameWindow".to_string();
        real_uwp.ex_style = WS_EX_WINDOWEDGE.0;
        assert!(is_safe_hidden_main_window_candidate(&real_uwp));
    }

    #[test]
    fn patch_2_steam_tray_menu_hijack_cancels_blacklists_and_ipc_relaunches_while_wechat_blocked() {
        // (a) Steam closes window completely (DestroyWindow), left-click pops context menu ->
        // cancel menu (WM_CANCELMODE), blacklist single-click, try double-click -> IPC relaunch.
        let steam = AppTargetSpec {
            app_id: r"c:\program files (x86)\steam\steam.exe".to_string(),
            title: "Steam".to_string(),
            exe_path: Some(PathBuf::from(r"C:\Program Files (x86)\Steam\steam.exe")),
            launch_path: Some(PathBuf::from(r"C:\Program Files (x86)\Steam\steam.exe")),
            ..Default::default()
        };
        let steam_tray = TrayWakeTarget {
            id: "steam-tray".to_string(),
            runtime_key: (101, 0),
            exe_name: "steam.exe".to_string(),
            is_blinking: false,
            raw_entry: TrayIconEntry::default(),
        };

        let mut backend = MockActivationBackend {
            hijack_menu_on_left_click: true,
            ..Default::default()
        };
        backend.popup_windows_after_left_click.insert(0x9001);

        let mut guard = PendingLaunchGuard::default();
        let mut hijacked = HashSet::new();
        let t0 = Instant::now();

        let out1 = execute_activate_or_launch(
            &steam,
            false,
            t0,
            None,
            &[4400],
            Some(&steam_tray),
            &mut guard,
            &mut hijacked,
            &mut backend,
        );
        assert_eq!(out1, ActivationOutcome::FallbackLaunchedIpcSingleInstance);
        assert_eq!(backend.tray_left_clicks, 1);
        assert_eq!(backend.tray_popup_canceled_count, 1);
        assert_eq!(backend.tray_double_clicks, 1);
        assert_eq!(backend.spawn_new_process_calls, 1);
        assert!(backend.slept_ms.contains(&110));
        assert!(backend.slept_ms.contains(&140));
        let steam_keys = target_lookup_keys(&steam);
        assert!(steam_keys.iter().any(|k| hijacked.contains(k)));

        // Subsequent activation skips single-click altogether and goes straight to double-click.
        guard.clear_keys(&steam_keys);
        let out2 = execute_activate_or_launch(
            &steam,
            false,
            t0 + Duration::from_secs(5),
            None,
            &[4400],
            Some(&steam_tray),
            &mut guard,
            &mut hijacked,
            &mut backend,
        );
        assert_eq!(out2, ActivationOutcome::FallbackLaunchedIpcSingleInstance);
        assert_eq!(backend.tray_left_clicks, 1);
        assert_eq!(backend.tray_double_clicks, 2);
        assert_eq!(backend.spawn_new_process_calls, 2);

        // (b) Multi-instance IM client (`Weixin.exe`) with 0 recoverable windows must NEVER spawn
        // a second login process.
        let weixin = wechat_target();
        let weixin_tray = TrayWakeTarget {
            id: "wechat-tray".to_string(),
            runtime_key: (102, 0),
            exe_name: "Weixin.exe".to_string(),
            is_blinking: false,
            raw_entry: TrayIconEntry::default(),
        };
        let mut wx_backend = MockActivationBackend::default();
        let out_wx = execute_activate_or_launch(
            &weixin,
            false,
            t0,
            None,
            &[5501],
            Some(&weixin_tray),
            &mut guard,
            &mut hijacked,
            &mut wx_backend,
        );
        assert_eq!(out_wx, ActivationOutcome::BlockedMultiInstanceImRespawn);
        assert_eq!(wx_backend.spawn_new_process_calls, 0);
    }

    #[test]
    fn patch_3_uipi_step1b_failure_relays_to_step1c_without_spawning() {
        let clash = AppTargetSpec {
            app_id: r"c:\program files\clash verge\clash-verge.exe".to_string(),
            title: "Clash Verge".to_string(),
            exe_path: Some(PathBuf::from(r"C:\Program Files\Clash Verge\clash-verge.exe")),
            launch_path: Some(PathBuf::from(r"C:\Program Files\Clash Verge\clash-verge.exe")),
            ..Default::default()
        };
        let mut backend = MockActivationBackend {
            ignore_show_window_due_to_uipi: true,
            show_window_on_tray_double_hwnd: Some(0x5555),
            ..Default::default()
        };
        backend.insert_window(MockWindow {
            hwnd: 0x5555,
            pid: 7070,
            visible: false,
            iconic: false,
            placement: WindowPlacementInfo {
                normal_width: 960,
                normal_height: 680,
                ..Default::default()
            },
            class_name: "TauriWindow".to_string(),
            is_root: true,
            has_owner: false,
            is_tasklist_deleted: false,
            ex_style: 0,
            style: WS_SYSMENU.0 | WS_CAPTION.0,
            title_len: 11,
        });
        let clash_tray = TrayWakeTarget {
            id: "clash-tray".to_string(),
            runtime_key: (707, 0),
            exe_name: "clash-verge.exe".to_string(),
            is_blinking: false,
            raw_entry: TrayIconEntry::default(),
        };

        let mut guard = PendingLaunchGuard::default();
        let mut hijacked = HashSet::new();
        let outcome = execute_activate_or_launch(
            &clash,
            false,
            Instant::now(),
            Some(MainWindowRecord {
                hwnd: 0x5555,
                pid: 7070,
            }),
            &[7070],
            Some(&clash_tray),
            &mut guard,
            &mut hijacked,
            &mut backend,
        );

        assert_eq!(outcome, ActivationOutcome::WokenViaTrayDoubleClick { hwnd: 0x5555 });
        // The self-hidden cached HWND is never shown externally while the tray icon can wake it.
        assert!(backend.show_window_async_calls.is_empty());
        assert_eq!(backend.slept_ms, vec![110, 140]);
        assert_eq!(backend.tray_double_clicks, 1);
        assert_eq!(backend.spawn_new_process_calls, 0);

        // Even when tray wake does not immediately expose a visible HWND while cached HWND exists,
        // Step 1E never falls back to spawning a new process.
        let mut backend_no_tray = MockActivationBackend {
            ignore_show_window_due_to_uipi: true,
            ..Default::default()
        };
        backend_no_tray.insert_window(MockWindow {
            hwnd: 0x6666,
            pid: 7071,
            visible: false,
            iconic: false,
            placement: WindowPlacementInfo {
                normal_width: 960,
                normal_height: 680,
                ..Default::default()
            },
            class_name: "TauriWindow".to_string(),
            is_root: true,
            has_owner: false,
            is_tasklist_deleted: false,
            ex_style: 0,
            style: WS_SYSMENU.0 | WS_CAPTION.0,
            title_len: 11,
        });
        let out_no_spawn = execute_activate_or_launch(
            &clash,
            false,
            Instant::now(),
            Some(MainWindowRecord {
                hwnd: 0x6666,
                pid: 7071,
            }),
            &[7071],
            None,
            &mut guard,
            &mut hijacked,
            &mut backend_no_tray,
        );
        assert_eq!(out_no_spawn, ActivationOutcome::WakeDispatchedNoSpawn);
        assert_eq!(backend_no_tray.spawn_new_process_calls, 0);
    }

    #[test]
    fn patch_4_middle_click_300ms_debounce_and_tray_resident_matching() {
        let mut debounce = MiddleClickDebounceGuard::default();
        let keys = vec![r"d:\program files\tencent\weixin\weixin.exe".to_string()];
        let t0 = Instant::now();
        assert!(debounce.try_accept(&keys, t0));
        assert!(!debounce.try_accept(&keys, t0 + Duration::from_millis(80)));
        assert!(!debounce.try_accept(&keys, t0 + Duration::from_millis(299)));
        assert!(debounce.try_accept(&keys, t0 + Duration::from_millis(300)));

        let clash = AppTargetSpec {
            app_id: r"c:\program files\clash verge\clash-verge.exe".to_string(),
            title: "Clash Verge".to_string(),
            exe_path: Some(PathBuf::from(r"C:\Program Files\Clash Verge\clash-verge.exe")),
            launch_path: Some(PathBuf::from(r"C:\Program Files\Clash Verge\clash-verge.exe")),
            ..Default::default()
        };
        let hidden_tray = TrayIconEntry {
            id: "clash-hidden".to_string(),
            exe_name: "clash-verge.exe".to_string(),
            is_visible: false,
            ..Default::default()
        };
        assert!(!entry_matches_live_tray_icon(&clash, &[hidden_tray]));

        let visible_tray = TrayIconEntry {
            id: "clash-live".to_string(),
            exe_name: "clash-verge.exe".to_string(),
            is_visible: true,
            ..Default::default()
        };
        assert!(entry_matches_live_tray_icon(&clash, std::slice::from_ref(&visible_tray)));

        // Explorer & profile-scoped Chrome apps must not gain background-resident indicators from tray matches.
        let explorer = AppTargetSpec {
            app_id: r"c:\windows\explorer.exe".to_string(),
            title: "Explorer".to_string(),
            exe_path: Some(PathBuf::from(r"C:\Windows\explorer.exe")),
            launch_path: Some(PathBuf::from(r"C:\Windows\explorer.exe")),
            ..Default::default()
        };
        assert!(!entry_matches_live_tray_icon(
            &explorer,
            &[TrayIconEntry {
                id: "exp".to_string(),
                exe_name: "explorer.exe".to_string(),
                is_visible: true,
                ..Default::default()
            }]
        ));
        let chrome_profile = AppTargetSpec {
            app_id: r"c:\program files\google\chrome\application\chrome.exe::profile=Profile 1".to_string(),
            title: "Chrome".to_string(),
            exe_path: Some(PathBuf::from(r"C:\Program Files\Google\Chrome\Application\chrome.exe")),
            profile_directory: Some("Profile 1".to_string()),
            ..Default::default()
        };
        assert!(!entry_matches_live_tray_icon(&chrome_profile, &[visible_tray]));
    }

    /// WeChat 4.x (`Qt51514QWindowIcon`) main window that the app hid itself (close-to-tray).
    fn self_hidden_qt_main_window(hwnd: isize, pid: u32) -> MockWindow {
        MockWindow {
            hwnd,
            pid,
            visible: false,
            iconic: false,
            placement: WindowPlacementInfo {
                normal_width: 996,
                normal_height: 714,
                ..Default::default()
            },
            class_name: "Qt51514QWindowIcon".to_string(),
            is_root: true,
            has_owner: false,
            is_tasklist_deleted: false,
            ex_style: 0,
            style: WS_CAPTION.0 | WS_THICKFRAME.0,
            title_len: 2,
        }
    }

    #[test]
    fn patch_5_self_hidden_cached_main_wakes_via_tray_before_any_external_show() {
        // An external `ShowWindowAsync` on a window the app hid itself maps the HWND without the
        // app's own show path: Qt keeps `QWidget::isVisible() == false`, never repaints, and the
        // window freezes on its last frame while still taking clicks (WeChat 4.x close-to-tray).
        let target = wechat_target();
        let tray = TrayWakeTarget {
            id: "wechat-tray".to_string(),
            runtime_key: (103, 0),
            exe_name: "Weixin.exe".to_string(),
            is_blinking: false,
            raw_entry: TrayIconEntry::default(),
        };
        let mut guard = PendingLaunchGuard::default();
        let mut hijacked = HashSet::new();

        // (a) Tray left click lets WeChat show its own window: zero external show/restore calls.
        let mut backend = MockActivationBackend {
            show_window_on_tray_left_hwnd: Some(0x7001),
            ..Default::default()
        };
        backend.insert_window(self_hidden_qt_main_window(0x7001, 6100));
        let outcome = execute_activate_or_launch(
            &target,
            false,
            Instant::now(),
            Some(MainWindowRecord {
                hwnd: 0x7001,
                pid: 6100,
            }),
            &[6100],
            Some(&tray),
            &mut guard,
            &mut hijacked,
            &mut backend,
        );
        assert_eq!(outcome, ActivationOutcome::WokenViaTrayClick { hwnd: 0x7001 });
        assert_eq!(backend.tray_left_clicks, 1);
        assert!(backend.show_window_async_calls.is_empty());
        assert!(backend.syscommand_restore_calls.is_empty());
        assert_eq!(backend.spawn_new_process_calls, 0);

        // (b) App ignores both tray clicks: the cached window is shown directly only afterwards.
        let mut backend_ignored = MockActivationBackend::default();
        backend_ignored.insert_window(self_hidden_qt_main_window(0x7002, 6101));
        let outcome_ignored = execute_activate_or_launch(
            &target,
            false,
            Instant::now(),
            Some(MainWindowRecord {
                hwnd: 0x7002,
                pid: 6101,
            }),
            &[6101],
            Some(&tray),
            &mut guard,
            &mut hijacked,
            &mut backend_ignored,
        );
        assert_eq!(
            outcome_ignored,
            ActivationOutcome::WokenViaCachedHwnd { hwnd: 0x7002 }
        );
        assert_eq!(backend_ignored.tray_left_clicks, 1);
        assert_eq!(backend_ignored.tray_double_clicks, 1);
        assert_eq!(
            backend_ignored.show_window_async_calls,
            vec![(0x7002, ShowWindowCmd::ShowNormal)]
        );
        assert_eq!(backend_ignored.slept_ms, vec![110, 140, 65]);
        assert_eq!(backend_ignored.spawn_new_process_calls, 0);

        // (c) Window hidden by the shell itself (`Alt+Click` / `Hide Others`): the app still thinks
        // it is visible, so showing it directly is the exact inverse and no tray click is sent.
        let mut backend_shell_hidden = MockActivationBackend::default();
        backend_shell_hidden.insert_window(self_hidden_qt_main_window(0x7003, 6102));
        backend_shell_hidden.shell_hidden_hwnds.insert(0x7003);
        let outcome_shell_hidden = execute_activate_or_launch(
            &target,
            false,
            Instant::now(),
            Some(MainWindowRecord {
                hwnd: 0x7003,
                pid: 6102,
            }),
            &[6102],
            Some(&tray),
            &mut guard,
            &mut hijacked,
            &mut backend_shell_hidden,
        );
        assert_eq!(
            outcome_shell_hidden,
            ActivationOutcome::WokenViaCachedHwnd { hwnd: 0x7003 }
        );
        assert_eq!(backend_shell_hidden.tray_left_clicks, 0);
        assert_eq!(backend_shell_hidden.tray_double_clicks, 0);
        assert_eq!(
            backend_shell_hidden.show_window_async_calls,
            vec![(0x7003, ShowWindowCmd::ShowNormal)]
        );
    }
}

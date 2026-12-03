//! Live Windows Taskbar Window Model, Shell Hook / WinEvent Tracking, Pinned `.lnk`
//! Shortcut Merging, Window Activation/Minimize Toggle, and System Status APIs.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::c_void;
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    FILETIME, HANDLE, HWND, LPARAM, LRESULT, POINT, PROPERTYKEY, RECT, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::Globalization::GetUserDefaultUILanguage;
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromPoint, MonitorFromWindow, ValidateRect,
};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    DEVICE_STATE, EDataFlow, ERole, IMMDeviceEnumerator, IMMNotificationClient,
    IMMNotificationClient_Impl, MMDeviceEnumerator, eConsole, eRender,
};
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Com::{
    CLSCTX_ALL, CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::SystemInformation::{
    GetLocalTime, GlobalMemoryStatusEx, MEMORYSTATUSEX,
};
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentProcessId, GetCurrentThreadId, GetProcessTimes, GetSystemTimes,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    QueryFullProcessImageNameW, WaitForSingleObject,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::Shell::{
    CSIDL_BITBUCKET, IShellLinkW, QUNS_RUNNING_D3D_FULL_SCREEN,
    SEE_MASK_DEFAULT, SHCNE_ATTRIBUTES, SHCNE_CREATE, SHCNE_DELETE, SHCNE_FREESPACE, SHCNE_MKDIR,
    SHCNE_RENAMEFOLDER, SHCNE_RENAMEITEM, SHCNE_RMDIR, SHCNE_UPDATEDIR, SHCNE_UPDATEIMAGE,
    SHCNE_UPDATEITEM, SHCNRF_NewDelivery, SHCNRF_ShellLevel, SHChangeNotification_Lock,
    SHChangeNotification_Unlock, SHChangeNotifyDeregister, SHChangeNotifyEntry,
    SHChangeNotifyRegister, SHELLEXECUTEINFOW, SHGetSpecialFolderLocation,
    SHQueryUserNotificationState, ShellExecuteExW, ShellLink,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, BringWindowToTop, CHILDID_SELF, CreateWindowExW,
    DefWindowProcW, DeregisterShellHookWindow, DestroyWindow, DispatchMessageW,
    EVENT_OBJECT_CLOAKED, EVENT_OBJECT_CREATE, EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE,
    EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_SHOW,
    EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MENUPOPUPSTART,
    EVENT_SYSTEM_MINIMIZEEND,
    EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZESTART,
    EnumChildWindows, EnumWindows, FindWindowExW, FindWindowW, GA_ROOT, GW_OWNER, GWL_EXSTYLE,
    GWL_STYLE, GWLP_USERDATA, GetAncestor, GetClassNameW, GetClientRect, GetCursorPos,
    GetForegroundWindow, GetLastActivePopup, GetMessageW, GetWindow, GetWindowLongPtrW,
    GetWindowRect, GetWindowThreadProcessId, HSHELL_HIGHBIT, HSHELL_REDRAW,
    HSHELL_WINDOWACTIVATED, HSHELL_WINDOWCREATED, HSHELL_WINDOWDESTROYED, InternalGetWindowText,
    IsIconic, IsWindow, IsWindowVisible, IsZoomed, KillTimer, MSG, OBJID_WINDOW, PostMessageW,
    PostQuitMessage, RegisterClassExW, RegisterShellHookWindow, RegisterWindowMessageW, SC_CLOSE,
    SW_RESTORE, SW_SHOW, SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_NOZORDER,
    SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, ShowWindowAsync,
    SwitchToThisWindow, TranslateMessage,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_CLOSE, WM_DESTROY, WM_NCDESTROY, WM_PAINT,
    WM_SYSCOMMAND, WM_TIMER, WM_USER, WNDCLASSEXW, WS_CAPTION, WS_DISABLED, WS_EX_APPWINDOW,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
};
use windows::core::{BOOL, HSTRING, Interface, PCWSTR, PWSTR, w};

use crate::raii::{OwnedCoTaskMemPtr, OwnedHandle};
use crate::{
    ComGuard, PKEY_APP_USER_MODEL_ID, PKEY_APP_USER_MODEL_RELAUNCH_COMMAND, Result,
    ShellWin32Error, utf16_slice_to_string,
};

const WM_TRACKER_REFRESH: u32 = WM_USER + 0x201;
const WM_TRACKER_WINEVENT: u32 = WM_USER + 0x202;
const WM_TRACKER_GEOMETRY: u32 = WM_USER + 0x203;
const WM_TRACKER_SHELL_CHANGE: u32 = WM_USER + 0x204;
const REFRESH_TIMER_ID: usize = 1;
const LIFECYCLE_TIMER_ID: usize = 2;
const GEOMETRY_TIMER_ID: usize = 3;
const SHELL_CHANGE_TIMER_ID: usize = 4;
const SHELL_CHANGE_FOLLOWUP_TIMER_ID: usize = 6;
const LIFECYCLE_SETTLE_TIMER_ID: usize = 7;
const FRAME_COALESCE_TIMER_ID: usize = 8;
const REFRESH_DEBOUNCE_MS: u32 = 45;
const LIFECYCLE_COALESCE_MS: u32 = 8;
const LIFECYCLE_SETTLE_MS: u32 = 65;
const GEOMETRY_COALESCE_MS: u32 = 40;
const SHELL_CHANGE_COALESCE_MS: u32 = 25;
const SHELL_CHANGE_FOLLOWUP_MS: u32 = 180;
/// Single-frame coalescing window (`16 ms`, ~60 Hz) merging rapid bursts of
/// `EVENT_SYSTEM_MINIMIZESTART`, `EVENT_SYSTEM_MINIMIZEEND`, and `EVENT_SYSTEM_FOREGROUND`
/// into a single state evaluation with trailing-edge delivery so the final state is never lost.
pub const WINEVENT_FRAME_COALESCE_MS: u32 = 16;
const FRAME_BIT_FOREGROUND: u32 = 1 << 0;
const FRAME_BIT_MINIMIZE_START: u32 = 1 << 1;
const FRAME_BIT_MINIMIZE_END: u32 = 1 << 2;
const HSHELL_RUDEAPPACTIVATED: u32 = HSHELL_WINDOWACTIVATED | HSHELL_HIGHBIT;
const HSHELL_FLASH: u32 = HSHELL_REDRAW | HSHELL_HIGHBIT;

/// Exact Win32 `SHELLHOOK` code for window attention flash (`HSHELL_REDRAW | HSHELL_HIGHBIT == 0x8006`).
pub const HSHELL_FLASH_CODE: u32 = HSHELL_FLASH;

/// Returns `true` strictly when a `SHELLHOOK` code is exact `HSHELL_FLASH` (`0x8006`),
/// rejecting plain `HSHELL_REDRAW` (`0x0006`) and all other shell hook codes.
#[inline]
pub const fn is_shell_flash_code(code: u32) -> bool {
    code == HSHELL_FLASH
}

/// Attention flash event emitted when a non-foreground window triggers exact `HSHELL_FLASH` (`0x8006`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowFlashEvent {
    pub hwnd: isize,
    /// Resolved Dock `app_id` owning `hwnd` if currently present in the live [`DockSnapshot`].
    pub app_id: Option<String>,
}

/// Resolves an incoming `HSHELL_FLASH` (`0x8006`) target `hwnd` against `snapshot`.
///
/// Returns `None` when `hwnd == 0`, when `hwnd` is the current foreground window, or when the
/// owning Dock app is already active/foreground (suppressing foreground flash noise).
pub fn resolve_flash_event_for_snapshot(
    snapshot: &DockSnapshot,
    hwnd: isize,
) -> Option<WindowFlashEvent> {
    if hwnd == 0 || snapshot.foreground.hwnd == hwnd {
        return None;
    }
    if let Some(app) = snapshot.apps.iter().find(|a| a.hwnds.contains(&hwnd)) {
        if app.is_active {
            return None;
        }
        return Some(WindowFlashEvent {
            hwnd,
            app_id: Some(app.app_id.clone()),
        });
    }
    Some(WindowFlashEvent { hwnd, app_id: None })
}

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

/// System status summary for the Top MenuBar right status area.
#[derive(Debug, Clone, PartialEq)]
pub struct SystemStatus {
    pub battery_percent: Option<u8>,
    pub is_charging: bool,
    pub has_battery: bool,
    pub volume_percent: Option<u8>,
    pub is_muted: bool,
    pub memory_load_percent: u32,
    pub memory_used_mb: u64,
    pub memory_total_mb: u64,
    pub cpu_usage_percent: Option<f32>,
    pub formatted_datetime: String,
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

/// Evaluates the exact Windows Taskbar visibility rules for a top-level window:
/// - Must be visible (`IsWindowVisible`)
/// - Must not belong to our own process
/// - Must not be DWM-cloaked (`DWMWA_CLOAKED != 0`, filters background UWP frames)
/// - Must not be `Shell_TrayWnd`, `Shell_SecondaryTrayWnd`, `Progman`, or `WorkerW`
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
pub(crate) fn normalize_path_key(path: &Path) -> String {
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

pub(crate) fn extract_app_install_dirs(norm_path: &str) -> Vec<String> {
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

    // Fallback tier 3: UWP package family (`pkg!...`).
    if let Some(ref w_id) = win_effective_aumid
        && let Some(w_pkg) = aumid_package_family(w_id)
    {
        let pin_pkg_matches = normalize_optional_aumid(Some(&pin.app_id))
            .as_deref()
            .and_then(aumid_package_family)
            == Some(w_pkg)
            || normalize_optional_aumid(resolved.aumid.as_deref())
                .as_deref()
                .and_then(aumid_package_family)
                == Some(w_pkg);
        if pin_pkg_matches {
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
                .or(proc_aumid)
                .unwrap_or_else(|| normalize_app_id(&w.app_id));
            let win_aumid_fam = aumid_family_stem(&norm_id);
            let norm_exe = effective_exe.as_deref().map(normalize_path_key);
            let raw_norm_exe = w.exe_path.as_deref().map(normalize_path_key);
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

fn read_window_class(hwnd: HWND) -> String {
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

fn read_dwm_cloaked(hwnd: HWND) -> u32 {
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

fn query_window_aumid(hwnd: HWND) -> Option<String> {
    query_window_app_identity(hwnd).0
}

/// For UWP `ApplicationFrameWindow` hosts, inspect child `Windows.UI.Core.CoreWindow`
/// to locate the real hosted UWP process PID when available.
fn resolve_effective_pid(hwnd: HWND, class_name: &str, host_pid: u32) -> u32 {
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

/// Activates, cycles, restores, minimizes, or launches a Dock app entry:
/// - Not running -> launches `launch_path` / `exe_path` via `ShellExecuteExW`
/// - Running & currently foreground with multiple windows -> cycles to the next window
///   in `entry.hwnds` (restoring if iconic and bringing to foreground)
/// - Running & currently foreground with 1 window -> minimizes via `minimize_window` (`SC_MINIMIZE`)
/// - Running & not foreground -> restores if minimized (`IsIconic` -> single atomic
///   `PostMessageW(WM_SYSCOMMAND, SC_RESTORE)`, falling back to `ShowWindowAsync(SW_RESTORE)`
///   strictly on error/hung) and brings to foreground cleanly.
pub fn activate_or_toggle_app(entry: &DockAppEntry) -> Result<()> {
    let live_hwnds: Vec<isize> = entry
        .hwnds
        .iter()
        .copied()
        .filter(|&raw| raw != 0 && unsafe { IsWindow(Some(HWND(raw as *mut c_void))) }.as_bool())
        .collect();

    if !entry.is_running || live_hwnds.is_empty() {
        return launch_new_window(entry);
    }

    let fg_raw = unsafe { GetForegroundWindow() }.0 as isize;
    if let Some(pos) = live_hwnds.iter().position(|&h| h == fg_raw) {
        if live_hwnds.len() > 1 {
            let next_raw = live_hwnds[(pos + 1) % live_hwnds.len()];
            focus_window_hwnd(HWND(next_raw as *mut c_void));
            return Ok(());
        }
        let _ = crate::controls::minimize_window(fg_raw);
        return Ok(());
    }

    if entry.is_active && live_hwnds.len() > 1 {
        let next_raw = live_hwnds[1];
        focus_window_hwnd(HWND(next_raw as *mut c_void));
        return Ok(());
    }

    let target_hwnd = HWND(live_hwnds[0] as *mut c_void);
    focus_window_hwnd(target_hwnd);
    Ok(())
}

/// Launches a fresh instance / new window of `entry` via `ShellExecuteExW`.
pub fn launch_new_window(entry: &DockAppEntry) -> Result<()> {
    let target = entry
        .launch_path
        .as_deref()
        .or(entry.exe_path.as_deref())
        .ok_or_else(|| {
            ShellWin32Error::NotFound(format!("no launch_path or exe_path for {}", entry.title))
        })?;
    launch_path(target)
}

fn collect_live_entry_hwnds(entry: &DockAppEntry) -> Vec<isize> {
    let mut out = Vec::with_capacity(entry.hwnds.len() + entry.windows.len());
    let mut push_if_live = |raw: isize| {
        if raw == 0 || out.contains(&raw) {
            return;
        }
        let h = HWND(raw as *mut c_void);
        if unsafe { IsWindow(Some(h)) }.as_bool() {
            out.push(raw);
        }
    };
    for &raw in &entry.hwnds {
        push_if_live(raw);
    }
    for w in &entry.windows {
        push_if_live(w.hwnd);
    }
    for raw in crate::dock_click::hidden_app_hwnds(&entry.app_id) {
        push_if_live(raw);
    }
    out
}

fn is_uwp_frame_host_process(exe_path: Option<&Path>) -> bool {
    exe_path
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("applicationframehost.exe"))
}

fn is_window_cloaked_hwnd(hwnd: HWND) -> bool {
    let mut cloaked: u32 = 0;
    let hr = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast::<c_void>(),
            size_of::<u32>() as u32,
        )
    };
    hr.is_ok() && cloaked != 0
}

fn is_pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    if let Ok(handle) = OwnedHandle::open_process(PROCESS_SYNCHRONIZE, false, pid) {
        return unsafe { WaitForSingleObject(handle.0, 0) } != WAIT_OBJECT_0;
    }
    OwnedHandle::open_process(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).is_ok()
}

fn pid_visible_and_hidden_top_level_windows(pid: u32) -> (bool, Vec<HWND>) {
    struct Scan {
        pid: u32,
        has_visible: bool,
        hidden: Vec<HWND>,
    }
    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let scan = unsafe { &mut *(lparam.0 as *mut Scan) };
        let mut win_pid: u32 = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut win_pid));
        }
        if win_pid != scan.pid {
            return BOOL(1);
        }
        if unsafe { IsWindowVisible(hwnd) }.as_bool() && !is_window_cloaked_hwnd(hwnd) {
            let mut rect = RECT::default();
            if unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok()
                && rect.right > rect.left
                && rect.bottom > rect.top
            {
                scan.has_visible = true;
            }
        } else {
            scan.hidden.push(hwnd);
        }
        BOOL(1)
    }

    let mut scan = Scan {
        pid,
        has_visible: false,
        hidden: Vec::new(),
    };
    unsafe {
        let _ = EnumWindows(
            Some(enum_proc),
            LPARAM(&mut scan as *mut Scan as isize),
        );
    }
    (scan.has_visible, scan.hidden)
}

/// Sends a polite taskbar-equivalent close request to `raw`:
/// - Unhides app-hidden windows first so unsaved-changes prompts are never invisible.
/// - Prefers `WM_SYSCOMMAND(SC_CLOSE)` for windows with `WS_SYSMENU` (required by UWP, WinUI 3,
///   and modern Chromium/Electron frames), falling back to `WM_CLOSE`.
/// - Propagates real Win32 errors (e.g. `ERROR_ACCESS_DENIED` under UIPI).
pub(crate) fn post_polite_close_to_hwnd(raw: isize) -> Result<(HWND, bool)> {
    if raw == 0 {
        return Err(ShellWin32Error::InvalidState("null HWND".into()));
    }
    let hwnd = HWND(raw as *mut c_void);
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return Err(ShellWin32Error::NotFound(format!(
            "HWND {raw:#x} is not a valid window"
        )));
    }
    if crate::dock_click::is_hwnd_app_hidden(raw) {
        unsafe {
            let _ = ShowWindowAsync(hwnd, SW_SHOW);
        }
        crate::dock_click::clear_app_hidden_hwnds(&[raw]);
    }
    let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
    if (style & WS_SYSMENU.0) != 0 {
        match unsafe {
            PostMessageW(
                Some(hwnd),
                WM_SYSCOMMAND,
                WPARAM(SC_CLOSE as usize),
                LPARAM(0),
            )
        } {
            Ok(()) => Ok((hwnd, true)),
            Err(sys_err) => unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) }
                .map(|()| (hwnd, false))
                .map_err(|_| ShellWin32Error::win32("PostMessageW(SC_CLOSE/WM_CLOSE)", sys_err)),
        }
    } else {
        unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) }
            .map(|()| (hwnd, false))
            .map_err(|e| ShellWin32Error::win32("PostMessageW(WM_CLOSE)", e))
    }
}

/// Politely requests every open (and app-hidden) window of `entry` to close via
/// `WM_SYSCOMMAND(SC_CLOSE)` / `WM_CLOSE`, following up with `WM_CLOSE` if a `WS_SYSMENU`
/// custom frame stayed open without spawning a modal confirmation dialog.
pub fn close_all_windows(entry: &DockAppEntry) -> Result<()> {
    let live_hwnds = collect_live_entry_hwnds(entry);
    if live_hwnds.is_empty() {
        return Err(ShellWin32Error::NotFound(format!(
            "no live windows to close for '{}'",
            entry.title
        )));
    }

    let mut delivered_any = false;
    let mut syscommand_hwnds = Vec::new();
    let mut last_err: Option<ShellWin32Error> = None;

    for raw in live_hwnds {
        match post_polite_close_to_hwnd(raw) {
            Ok((hwnd, used_syscommand)) => {
                delivered_any = true;
                if used_syscommand {
                    syscommand_hwnds.push(hwnd);
                }
            }
            Err(err) => last_err = Some(err),
        }
    }

    if !delivered_any {
        return Err(last_err.unwrap_or_else(|| {
            ShellWin32Error::NotFound(format!("no live windows to close for '{}'", entry.title))
        }));
    }

    if !syscommand_hwnds.is_empty() {
        for _ in 0..6 {
            let any_still_open = syscommand_hwnds.iter().any(|&h| {
                unsafe { IsWindow(Some(h)) }.as_bool() && unsafe { IsWindowVisible(h) }.as_bool()
            });
            if !any_still_open {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }

        for h in syscommand_hwnds {
            if unsafe { IsWindow(Some(h)) }.as_bool() && unsafe { IsWindowVisible(h) }.as_bool() {
                let style = unsafe { GetWindowLongPtrW(h, GWL_STYLE) } as u32;
                let is_enabled = (style & WS_DISABLED.0) == 0;
                let last_popup = unsafe { GetLastActivePopup(h) };
                if is_enabled && last_popup == h {
                    unsafe {
                        let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                }
            }
        }
    }

    Ok(())
}

/// Politely quits `entry`: first closes all open/app-hidden windows via [`close_all_windows`];
/// if a non-protected, non-shared process hides all visible windows to the system tray instead of
/// exiting (e.g., WeChat, Clash Verge, Steam, Discord), follows up with `WM_CLOSE` on remaining
/// hidden windows and gracefully terminates the tray-resident process only once 0 visible windows
/// remain. Never terminates `explorer.exe`, critical system processes, `ApplicationFrameHost.exe`,
/// shared multi-profile browser processes, or processes showing an unsaved-changes dialog.
pub fn quit_app(entry: &DockAppEntry) -> Result<()> {
    let live_hwnds = collect_live_entry_hwnds(entry);
    let self_pid = unsafe { GetCurrentProcessId() };
    let is_profile_scoped = entry.app_id.contains("::profile=");

    let mut candidate_pids = HashSet::new();
    if !is_profile_scoped {
        for &raw in &live_hwnds {
            let hwnd = HWND(raw as *mut c_void);
            let mut host_pid: u32 = 0;
            unsafe {
                let _ = GetWindowThreadProcessId(hwnd, Some(&mut host_pid));
            }
            let effective_pid = resolve_effective_pid(hwnd, &read_window_class(hwnd), host_pid);
            if effective_pid == 0 || effective_pid == self_pid {
                continue;
            }
            let (exe_path, _) = query_process_exe_and_aumid(effective_pid);
            if crate::controls::is_protected_system_process(exe_path.as_deref())
                || is_uwp_frame_host_process(exe_path.as_deref())
            {
                continue;
            }
            candidate_pids.insert(effective_pid);
        }

        if !candidate_pids.is_empty() {
            for win in enumerate_taskbar_windows() {
                if live_hwnds.contains(&win.hwnd) {
                    continue;
                }
                let wh = HWND(win.hwnd as *mut c_void);
                let mut host_pid: u32 = 0;
                unsafe {
                    let _ = GetWindowThreadProcessId(wh, Some(&mut host_pid));
                }
                let eff = resolve_effective_pid(wh, &read_window_class(wh), host_pid);
                if candidate_pids.contains(&eff) {
                    candidate_pids.remove(&eff);
                }
            }
        }
    }

    // Always try polite close first (and propagate UIPI / NotFound errors immediately).
    close_all_windows(entry)?;

    if candidate_pids.is_empty() {
        return Ok(());
    }

    // Give polite window closes up to 600ms to exit the process naturally.
    for _ in 0..15 {
        candidate_pids.retain(|&pid| is_pid_alive(pid));
        if candidate_pids.is_empty() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(40));
    }

    for pid in candidate_pids {
        if !is_pid_alive(pid) {
            continue;
        }
        let (has_visible, hidden_hwnds) = pid_visible_and_hidden_top_level_windows(pid);
        if has_visible {
            // Respect visible windows or unsaved-changes confirmation dialogs.
            continue;
        }
        for h in hidden_hwnds {
            if unsafe { IsWindow(Some(h)) }.as_bool() {
                unsafe {
                    let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
        }
        for _ in 0..5 {
            if !is_pid_alive(pid) {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        if is_pid_alive(pid) && !pid_visible_and_hidden_top_level_windows(pid).0 {
            let _ = crate::controls::terminate_pid_safely(pid);
        }
    }

    Ok(())
}

/// Force-terminates all non-protected effective processes associated with `entry`'s live or
/// app-hidden windows (resolving hosted UWP processes instead of `ApplicationFrameHost.exe`).
///
/// Strictly refuses to terminate `explorer.exe`, critical system processes, or our own PID.
pub fn force_quit_app(entry: &DockAppEntry) -> Result<()> {
    let live_hwnds = collect_live_entry_hwnds(entry);
    let mut pids = HashSet::new();
    for &raw in &live_hwnds {
        let hwnd = HWND(raw as *mut c_void);
        if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
            continue;
        }
        let mut host_pid: u32 = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut host_pid));
        }
        let effective_pid = resolve_effective_pid(hwnd, &read_window_class(hwnd), host_pid);
        if effective_pid == 0 {
            continue;
        }
        let (exe_path, _) = query_process_exe_and_aumid(effective_pid);
        if is_uwp_frame_host_process(exe_path.as_deref()) {
            continue;
        }
        pids.insert(effective_pid);
    }

    if pids.is_empty() {
        return Err(ShellWin32Error::NotFound(format!(
            "no live process found for '{}'",
            entry.title
        )));
    }

    let mut last_err = None;
    let mut terminated_any = false;
    for pid in pids {
        match crate::controls::terminate_pid_safely(pid) {
            Ok(()) => terminated_any = true,
            Err(err) => last_err = Some(err),
        }
    }
    if terminated_any {
        crate::dock_click::clear_app_hidden_hwnds(&live_hwnds);
        Ok(())
    } else {
        Err(last_err.unwrap_or_else(|| {
            ShellWin32Error::InvalidState(format!("could not force-quit '{}'", entry.title))
        }))
    }
}

/// Minimizes every live, non-minimized window of `entry` via `WM_SYSCOMMAND(SC_MINIMIZE)`
/// (permitted across UIPI integrity levels for elevated apps).
pub fn minimize_all_windows(entry: &DockAppEntry) -> Result<()> {
    let live_hwnds = collect_live_entry_hwnds(entry);
    let fg_raw = unsafe { GetForegroundWindow() }.0 as isize;
    let primary_hwnd = if live_hwnds.contains(&fg_raw) {
        fg_raw
    } else {
        live_hwnds.first().copied().unwrap_or(0)
    };
    let ordered = crate::dock_click::order_minimize_hwnds_secondary_first(primary_hwnd, &live_hwnds);
    let mut minimized_any = false;
    for raw in ordered {
        if crate::controls::minimize_window(raw).is_ok() {
            minimized_any = true;
        }
    }
    if minimized_any {
        Ok(())
    } else {
        Err(ShellWin32Error::NotFound(format!(
            "no live windows to minimize for '{}'",
            entry.title
        )))
    }
}

fn collect_same_app_live_hwnds(target_hwnd: isize) -> Result<(u32, Vec<isize>)> {
    if target_hwnd == 0 {
        return Err(ShellWin32Error::InvalidState("null HWND".into()));
    }
    let target = HWND(target_hwnd as *mut c_void);
    if !unsafe { IsWindow(Some(target)) }.as_bool() {
        return Err(ShellWin32Error::NotFound(format!(
            "HWND {target_hwnd:#x} is not a valid window"
        )));
    }
    let mut host_pid: u32 = 0;
    unsafe {
        let _ = GetWindowThreadProcessId(target, Some(&mut host_pid));
    }
    let class_name = read_window_class(target);
    let effective_pid = resolve_effective_pid(target, &class_name, host_pid);
    let (_, proc_aumid) = query_process_exe_and_aumid(effective_pid);
    let win_aumid = query_window_aumid(target);
    let target_aumid = win_aumid
        .or(proc_aumid)
        .map(|s| normalize_app_id(&s))
        .unwrap_or_default();

    let running = enumerate_taskbar_windows();
    let mut hwnds = Vec::new();
    for w in running {
        let mut w_host_pid: u32 = 0;
        let wh = HWND(w.hwnd as *mut c_void);
        unsafe {
            let _ = GetWindowThreadProcessId(wh, Some(&mut w_host_pid));
        }
        let w_cls = read_window_class(wh);
        let w_eff_pid = resolve_effective_pid(wh, &w_cls, w_host_pid);
        let same_pid = effective_pid != 0 && w_eff_pid == effective_pid;
        let same_aumid = !target_aumid.is_empty() && w.app_id == target_aumid;
        if (same_pid || same_aumid) && !hwnds.contains(&w.hwnd) {
            hwnds.push(w.hwnd);
        }
    }
    if !hwnds.contains(&target_hwnd) {
        hwnds.push(target_hwnd);
    }
    Ok((effective_pid, hwnds))
}

/// Closes all top-level taskbar-eligible windows belonging to the same app as `hwnd`
/// (for `Option/Alt + Close All Windows` in the MenuBar `Window` menu).
pub fn close_all_windows_for_app_hwnd(hwnd: isize) -> Result<usize> {
    let (_, hwnds) = collect_same_app_live_hwnds(hwnd)?;
    let mut count = 0usize;
    let mut last_err = None;
    for raw in hwnds {
        match post_polite_close_to_hwnd(raw) {
            Ok(_) => count += 1,
            Err(err) => last_err = Some(err),
        }
    }
    if count > 0 {
        Ok(count)
    } else {
        Err(last_err.unwrap_or_else(|| {
            ShellWin32Error::NotFound(format!("no closable windows for HWND {hwnd:#x}"))
        }))
    }
}

/// Minimizes all top-level taskbar-eligible windows belonging to the same app as `hwnd`
/// (for `Option/Alt + Minimize All Windows` in the MenuBar `Window` menu).
pub fn minimize_all_windows_for_app_hwnd(hwnd: isize) -> Result<usize> {
    let (_, hwnds) = collect_same_app_live_hwnds(hwnd)?;
    let fg_raw = unsafe { GetForegroundWindow() }.0 as isize;
    let primary_hwnd = if hwnds.contains(&fg_raw) { fg_raw } else { hwnd };
    let ordered = crate::dock_click::order_minimize_hwnds_secondary_first(primary_hwnd, &hwnds);
    let mut count = 0usize;
    for raw in ordered {
        if crate::controls::minimize_window(raw).is_ok() {
            count += 1;
        }
    }
    Ok(count)
}

/// Force-terminates all non-protected processes associated with the app owning `hwnd`
/// (strictly refusing `explorer.exe`, critical Windows processes, `ApplicationFrameHost.exe`,
/// and our own PID).
pub fn force_quit_app_by_hwnd(hwnd: isize) -> Result<usize> {
    let (eff_pid, hwnds) = collect_same_app_live_hwnds(hwnd)?;
    let mut pids = HashSet::new();
    let mut push_effective_pid = |pid: u32| {
        if pid == 0 {
            return;
        }
        let (exe_path, _) = query_process_exe_and_aumid(pid);
        if !is_uwp_frame_host_process(exe_path.as_deref()) {
            pids.insert(pid);
        }
    };
    push_effective_pid(eff_pid);
    for raw in &hwnds {
        let h = HWND(*raw as *mut c_void);
        if unsafe { IsWindow(Some(h)) }.as_bool() {
            let mut host_pid: u32 = 0;
            unsafe {
                let _ = GetWindowThreadProcessId(h, Some(&mut host_pid));
            }
            let pid = resolve_effective_pid(h, &read_window_class(h), host_pid);
            push_effective_pid(pid);
        }
    }
    let mut terminated = 0usize;
    let mut last_err = None;
    for pid in pids {
        match crate::controls::terminate_pid_safely(pid) {
            Ok(()) => terminated += 1,
            Err(e) => last_err = Some(e),
        }
    }
    if terminated > 0 {
        crate::dock_click::clear_app_hidden_hwnds(&hwnds);
        Ok(terminated)
    } else {
        Err(last_err.unwrap_or_else(|| {
            ShellWin32Error::NotFound(format!("no terminable process for HWND {hwnd:#x}"))
        }))
    }
}

/// Restores (if iconic) and focuses a single external `hwnd` WITHOUT raising or touching any
/// sibling windows of the same application (single-window external click isolation).
pub fn restore_window_preserve_others(hwnd: isize) -> Result<()> {
    if hwnd == 0 {
        return Err(ShellWin32Error::InvalidState("null HWND".into()));
    }
    let h = HWND(hwnd as *mut c_void);
    if !unsafe { IsWindow(Some(h)) }.as_bool() {
        return Err(ShellWin32Error::NotFound(format!(
            "HWND {hwnd:#x} is not a valid window"
        )));
    }
    focus_window_hwnd(h);
    Ok(())
}

/// Returns the current cursor position in physical screen pixels `(x, y)` for Dock Auto-Hide edge wake.
pub fn get_cursor_pos_px() -> Option<(i32, i32)> {
    let mut pt = POINT::default();
    if unsafe { GetCursorPos(&mut pt) }.is_ok() {
        Some((pt.x, pt.y))
    } else {
        None
    }
}

/// Returns `true` if any non-minimized, non-cloaked, taskbar-eligible window on the primary
/// monitor is maximized or overlaps the bottom `dock_zone_px` strip of the primary monitor.
pub fn is_bottom_dock_obstructed(dock_zone_px: i32) -> bool {
    let hmon_primary = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(hmon_primary, &mut mi) }.as_bool() {
        return false;
    }

    let mon = mi.rcMonitor;
    let zone_top = mon.bottom - dock_zone_px.max(1);
    let current_pid = unsafe { GetCurrentProcessId() };

    struct ObstructCheck {
        current_pid: u32,
        hmon_primary: isize,
        mon: RECT,
        zone_top: i32,
        obstructed: bool,
    }

    unsafe extern "system" fn check_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut ObstructCheck) };
        if !unsafe { IsWindowVisible(hwnd) }.as_bool() || unsafe { IsIconic(hwnd) }.as_bool() {
            return BOOL(1);
        }

        let mut host_pid: u32 = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut host_pid));
        }
        let is_own_process = host_pid == ctx.current_pid;
        let has_owner = unsafe { GetWindow(hwnd, GW_OWNER) }
            .map(|h| !h.0.is_null())
            .unwrap_or(false);
        let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
        let cloaked = read_dwm_cloaked(hwnd);
        let class_name = read_window_class(hwnd);

        let filter = WindowFilterInput {
            is_visible: true,
            has_owner,
            ex_style,
            cloaked,
            is_own_process,
            class_name: &class_name,
        };
        if !is_taskbar_eligible_window(&filter) {
            return BOOL(1);
        }

        let win_mon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY) };
        if win_mon.0 as isize == ctx.hmon_primary && unsafe { IsZoomed(hwnd) }.as_bool() {
            ctx.obstructed = true;
            return BOOL(0);
        }

        let mut rc = RECT::default();
        let got_ext = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                &mut rc as *mut RECT as *mut c_void,
                size_of::<RECT>() as u32,
            )
        }
        .is_ok();
        if !got_ext && unsafe { GetWindowRect(hwnd, &mut rc) }.is_err() {
            return BOOL(1);
        }

        let horiz_overlap = rc.right > ctx.mon.left && rc.left < ctx.mon.right;
        let vert_overlap = rc.bottom > ctx.zone_top && rc.top < ctx.mon.bottom;
        if horiz_overlap && vert_overlap {
            ctx.obstructed = true;
            return BOOL(0);
        }

        BOOL(1)
    }

    let mut ctx = ObstructCheck {
        current_pid,
        hmon_primary: hmon_primary.0 as isize,
        mon,
        zone_top,
        obstructed: false,
    };
    unsafe {
        let _ = EnumWindows(
            Some(check_proc),
            LPARAM(&mut ctx as *mut ObstructCheck as isize),
        );
    }
    ctx.obstructed
}

/// Physical screen-space rectangle `(left, top, right, bottom)` for pure read-only window geometry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScreenRectPx {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl ScreenRectPx {
    #[inline]
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.right <= self.left || self.bottom <= self.top
    }

    #[inline]
    pub const fn width(&self) -> i32 {
        if self.right > self.left {
            self.right - self.left
        } else {
            0
        }
    }

    #[inline]
    pub const fn height(&self) -> i32 {
        if self.bottom > self.top {
            self.bottom - self.top
        } else {
            0
        }
    }

    #[inline]
    pub const fn contains_point(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }

    #[inline]
    pub const fn contains(&self, pt: (i32, i32)) -> bool {
        self.contains_point(pt.0, pt.1)
    }
}

/// Primary-monitor geometry inputs for side-effect-free Smart Dodge detection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DockDodgeContext {
    /// Physical primary monitor bounds (`MONITORINFO::rcMonitor`).
    pub monitor_rc: ScreenRectPx,
    /// Physical top MenuBar height in pixels (`(MENUBAR_HEIGHT_DIP * scale).round()`).
    pub menubar_height_phys: i32,
    /// Physical screen horizontal span `(left_px, right_px)` of the Dock's resting pill.
    pub dock_resting_x_range: (i32, i32),
    /// Physical safe-zone height above `monitor_rc.bottom` occupied by the resting Dock
    /// (`((DOCK_PILL_HEIGHT_DIP + DOCK_BOTTOM_MARGIN_DIP) * scale).round()`).
    pub dock_resting_bar_height_phys: i32,
}

/// Read-only snapshot of a visible, non-minimized, non-cloaked top-level external app window
/// ordered in Z-order from topmost to bottommost (as yielded by `EnumWindows`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DodgeWindowCandidate {
    pub hwnd: isize,
    pub is_foreground: bool,
    pub is_zoomed: bool,
    pub is_on_primary_monitor: bool,
    /// `DWMWA_EXTENDED_FRAME_BOUNDS` (falling back to `GetWindowRect` only if DWM fails).
    pub frame_rect: ScreenRectPx,
}

/// Returns `true` when `rect` spans the primary monitor's work-area height below the top MenuBar
/// (`rect.bottom >= monitor_rc.bottom - 2` AND `rect.top <= monitor_rc.top + menubar_height_phys + 2`)
/// and horizontally overlaps `monitor_rc`.
#[inline]
pub const fn rect_spans_workarea_height(
    rect: ScreenRectPx,
    monitor_rc: ScreenRectPx,
    menubar_height_phys: i32,
) -> bool {
    if rect.is_empty() || monitor_rc.is_empty() {
        return false;
    }
    let horiz_on_monitor = rect.right > monitor_rc.left && rect.left < monitor_rc.right;
    let spans_vertical = rect.bottom >= monitor_rc.bottom - 2
        && rect.top <= monitor_rc.top + menubar_height_phys + 2;
    horiz_on_monitor && spans_vertical
}

/// Returns `true` when `fg_rect` intersects the Dock's resting pill horizontally AND vertically
/// encroaches into the Dock's resting safe zone
/// (`fg_rect.bottom > monitor_rc.bottom - dock_resting_bar_height_phys`).
#[inline]
pub const fn rect_overlaps_dock_resting_zone(
    fg_rect: ScreenRectPx,
    ctx: &DockDodgeContext,
) -> bool {
    if fg_rect.is_empty() || ctx.monitor_rc.is_empty() {
        return false;
    }
    let (dock_left, dock_right) = ctx.dock_resting_x_range;
    if dock_right <= dock_left {
        return false;
    }
    let safe_height = if ctx.dock_resting_bar_height_phys > 0 {
        ctx.dock_resting_bar_height_phys
    } else {
        0
    };
    let dock_safe_top = ctx.monitor_rc.bottom - safe_height;
    let horiz_intersects = fg_rect.right > dock_left && fg_rect.left < dock_right;
    let vert_encroaches = fg_rect.bottom > dock_safe_top && fg_rect.top < ctx.monitor_rc.bottom;
    horiz_intersects && vert_encroaches
}

/// Pure, side-effect-free Smart Dodge decision evaluated over filtered Z-ordered external windows:
///
/// Returns `true` (`should_dodge_windows`) when EITHER:
/// - **(a) Fullscreen or Maximized:** the foreground window on the primary monitor, or the topmost
///   visible app window on the primary monitor, has `is_zoomed == true` OR its extended frame
///   bounds span the work-area height (`rect.bottom >= monitor.bottom - 2 && rect.top <= monitor.top + menubar_h + 2`).
/// - **(b) Bottom-edge overlap (Overlap Dodge):** the active foreground window's extended frame
///   bounds intersect the Dock's resting pill horizontally AND vertically encroach into the Dock's
///   resting safe zone (`fg_rect.bottom > monitor.bottom - dock_resting_bar_height_phys`).
pub fn evaluate_should_dodge_windows(
    ctx: &DockDodgeContext,
    candidates: &[DodgeWindowCandidate],
) -> bool {
    if ctx.monitor_rc.is_empty() || candidates.is_empty() {
        return false;
    }

    let fg_primary = candidates
        .iter()
        .find(|c| c.is_foreground && c.is_on_primary_monitor && !c.frame_rect.is_empty());
    let topmost_primary = candidates
        .iter()
        .find(|c| c.is_on_primary_monitor && !c.frame_rect.is_empty());

    // (a) Fullscreen or Maximized on primary monitor.
    for cand in [fg_primary, topmost_primary].into_iter().flatten() {
        if cand.is_zoomed
            || rect_spans_workarea_height(
                cand.frame_rect,
                ctx.monitor_rc,
                ctx.menubar_height_phys,
            )
        {
            return true;
        }
    }

    // (b) Active foreground window bottom-edge overlap with Dock resting pill safe zone.
    if let Some(fg) = candidates
        .iter()
        .find(|c| c.is_foreground && !c.frame_rect.is_empty())
        && rect_overlaps_dock_resting_zone(fg.frame_rect, ctx)
    {
        return true;
    }

    false
}

/// Side-effect-free, read-only Win32 query determining whether the bottom Dock should enter
/// Smart Dodge mode (`should_dodge_windows`).
///
/// Strictly read-only: NEVER writes to system WorkArea or repositions external windows.
/// Enumerates visible, non-minimized (`!IsIconic`), non-cloaked (`DWMWA_CLOAKED == 0`) top-level
/// external application windows, excluding our own shell HWNDs (`ignore_hwnds` and current PID)
/// and desktop/taskbar classes (`Progman`, `WorkerW`, `Shell_TrayWnd`, etc.).
pub fn query_should_dodge_windows(ctx: &DockDodgeContext, ignore_hwnds: &[isize]) -> bool {
    if ctx.monitor_rc.is_empty() {
        return false;
    }

    let hmon_primary = unsafe {
        MonitorFromPoint(
            POINT {
                x: ctx.monitor_rc.left.saturating_add(1),
                y: ctx.monitor_rc.top.saturating_add(1),
            },
            MONITOR_DEFAULTTOPRIMARY,
        )
    };
    let fg_raw = unsafe { GetForegroundWindow() }.0 as isize;
    let current_pid = unsafe { GetCurrentProcessId() };

    struct DodgeScan<'a> {
        current_pid: u32,
        fg_raw: isize,
        hmon_primary: isize,
        ignore_hwnds: &'a [isize],
        candidates: Vec<DodgeWindowCandidate>,
    }

    unsafe extern "system" fn scan_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let scan = unsafe { &mut *(lparam.0 as *mut DodgeScan<'_>) };
        let raw = hwnd.0 as isize;
        if raw == 0 || scan.ignore_hwnds.contains(&raw) {
            return BOOL(1);
        }
        if !unsafe { IsWindowVisible(hwnd) }.as_bool() || unsafe { IsIconic(hwnd) }.as_bool() {
            return BOOL(1);
        }

        let mut host_pid: u32 = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut host_pid));
        }
        if host_pid == 0 || host_pid == scan.current_pid {
            return BOOL(1);
        }

        let cloaked = read_dwm_cloaked(hwnd);
        if cloaked != 0 {
            return BOOL(1);
        }

        let class_name = read_window_class(hwnd);
        if is_shell_desktop_or_taskbar_class(class_name.as_str()) {
            return BOOL(1);
        }

        let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
        let has_owner = unsafe { GetWindow(hwnd, GW_OWNER) }
            .map(|h| !h.0.is_null())
            .unwrap_or(false);
        let filter = WindowFilterInput {
            is_visible: true,
            has_owner,
            ex_style,
            cloaked,
            is_own_process: false,
            class_name: &class_name,
        };
        if !is_taskbar_eligible_window(&filter) {
            return BOOL(1);
        }

        let mut rc = RECT::default();
        let got_ext = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                &mut rc as *mut RECT as *mut c_void,
                size_of::<RECT>() as u32,
            )
        }
        .is_ok();
        if !got_ext && unsafe { GetWindowRect(hwnd, &mut rc) }.is_err() {
            return BOOL(1);
        }
        let frame_rect = ScreenRectPx::new(rc.left, rc.top, rc.right, rc.bottom);
        if frame_rect.is_empty() {
            return BOOL(1);
        }

        let win_mon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        let is_on_primary_monitor =
            !win_mon.is_invalid() && (win_mon.0 as isize) == scan.hmon_primary;
        let is_zoomed = unsafe { IsZoomed(hwnd) }.as_bool();

        scan.candidates.push(DodgeWindowCandidate {
            hwnd: raw,
            is_foreground: raw == scan.fg_raw,
            is_zoomed,
            is_on_primary_monitor,
            frame_rect,
        });
        BOOL(1)
    }

    let mut scan = DodgeScan {
        current_pid,
        fg_raw,
        hmon_primary: hmon_primary.0 as isize,
        ignore_hwnds,
        candidates: Vec::with_capacity(16),
    };
    unsafe {
        let _ = EnumWindows(
            Some(scan_proc),
            LPARAM(&mut scan as *mut DodgeScan<'_> as isize),
        );
    }

    evaluate_should_dodge_windows(ctx, &scan.candidates)
}

// ---------------------------------------------------------------------------
// Usable Desktop Geometry (Fill / Tile / Center) & Resize Animator
// ---------------------------------------------------------------------------

/// Computes the dynamic, non-cached usable desktop rectangle for menu window placement actions
/// (`Fill`, `LeftHalf`, `RightHalf`, `Center75Percent`).
///
/// - `top = monitor_rect.top + menubar_h_phys`
/// - `bottom = if dock_auto_hide { monitor_rect.bottom } else { monitor_rect.bottom - dock_resting_reserve_phys }`
/// - `left = monitor_rect.left`, `right = monitor_rect.right`
///
/// Note: System `SPI_SETWORKAREA` deliberately keeps `bottom == monitor_rect.bottom` so manual
/// window drags into the bottom Dock zone are never pushed up; only menu-driven placement uses
/// [`usable_desktop_rect`].
#[inline]
pub fn usable_desktop_rect(
    monitor_rect: RECT,
    menubar_h_phys: i32,
    dock_resting_reserve_phys: i32,
    dock_auto_hide: bool,
) -> RECT {
    let top = (monitor_rect.top + menubar_h_phys.max(0)).min(monitor_rect.bottom.saturating_sub(1));
    let reserve = if dock_auto_hide {
        0
    } else {
        dock_resting_reserve_phys.max(0)
    };
    let bottom = (monitor_rect.bottom - reserve).max(top + 1);
    RECT {
        left: monitor_rect.left,
        top,
        right: monitor_rect.right.max(monitor_rect.left + 1),
        bottom,
    }
}

/// Computes menu-driven usable desktop bounds on `target_monitor` (`monitor_rect`):
/// - Top MenuBar height (`menubar_h_phys`) is deducted on ALL monitors.
/// - Bottom resting Dock reserve (`dock_resting_reserve_phys`) is deducted ONLY when
///   `target_monitor == active_dock_monitor && !dock_auto_hide`; all other monitors extend flush
///   to `monitor_rect.bottom`.
#[inline]
pub fn usable_desktop_rect_for_monitor(
    target_monitor: isize,
    monitor_rect: RECT,
    active_dock_monitor: isize,
    menubar_h_phys: i32,
    dock_resting_reserve_phys: i32,
    dock_auto_hide: bool,
) -> RECT {
    let suppress_dock_reserve = dock_auto_hide || target_monitor != active_dock_monitor;
    usable_desktop_rect(
        monitor_rect,
        menubar_h_phys,
        dock_resting_reserve_phys,
        suppress_dock_reserve,
    )
}

/// Queries live monitor bounds for `hwnd` (never cached) and computes
/// [`usable_desktop_rect_for_monitor`] respecting which monitor currently hosts the singleton Dock.
pub fn query_usable_desktop_rect_for_hwnd_on_active_dock(
    hwnd: isize,
    active_dock_monitor: isize,
    menubar_h_phys: i32,
    dock_resting_reserve_phys: i32,
    dock_auto_hide: bool,
) -> RECT {
    let hmon = if hwnd != 0 {
        unsafe { MonitorFromWindow(HWND(hwnd as *mut c_void), MONITOR_DEFAULTTONEAREST) }
    } else {
        unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) }
    };
    let target_hmon = hmon.0 as isize;
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let mon_rc = if unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
        mi.rcMonitor
    } else {
        RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        }
    };
    usable_desktop_rect_for_monitor(
        target_hmon,
        mon_rc,
        active_dock_monitor,
        menubar_h_phys,
        dock_resting_reserve_phys,
        dock_auto_hide,
    )
}

/// Queries live monitor bounds for `hwnd` (never cached) and computes [`usable_desktop_rect`].
pub fn query_usable_desktop_rect_for_hwnd(
    hwnd: isize,
    menubar_h_phys: i32,
    dock_resting_reserve_phys: i32,
    dock_auto_hide: bool,
) -> RECT {
    let hmon = if hwnd != 0 {
        unsafe { MonitorFromWindow(HWND(hwnd as *mut c_void), MONITOR_DEFAULTTONEAREST) }
    } else {
        unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) }
    };
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let mon_rc = if unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
        mi.rcMonitor
    } else {
        RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        }
    };
    usable_desktop_rect(
        mon_rc,
        menubar_h_phys,
        dock_resting_reserve_phys,
        dock_auto_hide,
    )
}

/// Queries live primary monitor bounds (never cached) and computes [`usable_desktop_rect`].
pub fn query_primary_usable_desktop_rect(
    menubar_h_phys: i32,
    dock_resting_reserve_phys: i32,
    dock_auto_hide: bool,
) -> RECT {
    query_usable_desktop_rect_for_hwnd(0, menubar_h_phys, dock_resting_reserve_phys, dock_auto_hide)
}

/// Window placement presets evaluated against [`usable_desktop_rect`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopWindowPlacement {
    Fill,
    LeftHalf,
    RightHalf,
    Center75Percent,
}

/// Computes target Win32 `SetWindowPos` outer bounds inside `usable_rect`, compensating for
/// DWM invisible frame border `frame_insets` `(left, top, right, bottom)`.
pub fn compute_usable_desktop_window_rect(
    usable_rect: RECT,
    placement: DesktopWindowPlacement,
    frame_insets: (i32, i32, i32, i32),
) -> RECT {
    let wl = usable_rect.left;
    let wt = usable_rect.top;
    let wr = usable_rect.right.max(wl + 1);
    let wb = usable_rect.bottom.max(wt + 1);
    let w = wr - wl;
    let h = wb - wt;

    let (vis_l, vis_t, vis_r, vis_b) = match placement {
        DesktopWindowPlacement::Fill => (wl, wt, wr, wb),
        DesktopWindowPlacement::LeftHalf => (wl, wt, wl + w / 2, wb),
        DesktopWindowPlacement::RightHalf => (wl + w / 2, wt, wr, wb),
        DesktopWindowPlacement::Center75Percent => {
            let target_w = ((w as f32) * 0.75).round() as i32;
            let target_h = ((h as f32) * 0.75).round() as i32;
            let l = wl + (w - target_w) / 2;
            let t = wt + (h - target_h) / 2;
            (l, t, l + target_w, t + target_h)
        }
    };

    let (il, it, ir, ib) = frame_insets;
    RECT {
        left: vis_l - il,
        top: vis_t - it,
        right: vis_r + ir,
        bottom: vis_b + ib,
    }
}

/// Default minimum window resize animation duration in ms.
pub const DEFAULT_WINDOW_RESIZE_MIN_MS: u32 = 120;
/// Default maximum window resize animation duration in ms.
pub const DEFAULT_WINDOW_RESIZE_MAX_MS: u32 = 450;
/// Official macOS window resize pacing constant (`0.20s` per `150 DIP` of max edge/dimension delta).
pub const OFFICIAL_WINDOW_RESIZE_SEC_PER_150PX: f32 = 0.20;

/// Computes dynamic window resize duration (`(max_delta_dip / 150.0) * (sec_per_150px * 1000.0)`
/// clamped to `[min_ms, max_ms]`, or `0` when `reduce_motion == true`).
pub fn compute_window_resize_duration_ms_from_rects(
    from: RECT,
    to: RECT,
    dpi: u32,
    sec_per_150px: f32,
    min_ms: u32,
    max_ms: u32,
    reduce_motion: bool,
) -> u32 {
    if reduce_motion {
        return 0;
    }
    let from_w = from.right - from.left;
    let from_h = from.bottom - from.top;
    let to_w = to.right - to.left;
    let to_h = to.bottom - to.top;
    let max_delta_px = (to.left - from.left)
        .abs()
        .max((to.top - from.top).abs())
        .max((to.right - from.right).abs())
        .max((to.bottom - from.bottom).abs())
        .max((to_w - from_w).abs())
        .max((to_h - from_h).abs());
    let scale = if dpi == 0 { 1.0 } else { (dpi as f32) / 96.0 };
    let max_delta_dip = (max_delta_px as f32) / scale;
    let raw_ms = (max_delta_dip / 150.0) * (sec_per_150px.max(0.0) * 1000.0);
    let lo = min_ms.min(max_ms) as f32;
    let hi = min_ms.max(max_ms) as f32;
    raw_ms.round().clamp(lo, hi) as u32
}

/// Convenience wrapper using official `0.20s / 150 DIP` and `[120ms, 450ms]` bounds.
pub fn compute_window_resize_duration_ms(
    from: RECT,
    to: RECT,
    dpi: u32,
    reduce_motion: bool,
) -> u32 {
    compute_window_resize_duration_ms_from_rects(
        from,
        to,
        dpi,
        OFFICIAL_WINDOW_RESIZE_SEC_PER_150PX,
        DEFAULT_WINDOW_RESIZE_MIN_MS,
        DEFAULT_WINDOW_RESIZE_MAX_MS,
        reduce_motion,
    )
}

/// Linearly / ease-out interpolates between `from` and `to` at normalized progress `t in [0.0, 1.0]`.
#[inline]
pub fn interpolate_window_rect(from: RECT, to: RECT, t: f32) -> RECT {
    let clamped = t.clamp(0.0, 1.0);
    let lerp = |a: i32, b: i32| -> i32 { (a as f32 + ((b - a) as f32) * clamped).round() as i32 };
    RECT {
        left: lerp(from.left, to.left),
        top: lerp(from.top, to.top),
        right: lerp(from.right, to.right),
        bottom: lerp(from.bottom, to.bottom),
    }
}

/// Deterministic window resize/tile interpolator driven by dynamic duration.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowResizeAnimator {
    from: RECT,
    to: RECT,
    duration_ms: u32,
    start_ms: u64,
}

impl WindowResizeAnimator {
    pub fn new(from: RECT, to: RECT, duration_ms: u32, start_ms: u64) -> Self {
        Self {
            from,
            to,
            duration_ms,
            start_ms,
        }
    }

    pub fn from_rects(
        from: RECT,
        to: RECT,
        dpi: u32,
        start_ms: u64,
        reduce_motion: bool,
    ) -> Self {
        let duration_ms = compute_window_resize_duration_ms(from, to, dpi, reduce_motion);
        Self::new(from, to, duration_ms, start_ms)
    }

    pub const fn duration_ms(&self) -> u32 {
        self.duration_ms
    }

    pub const fn target_rect(&self) -> RECT {
        self.to
    }

    /// Samples `(interpolated_rect, is_finished)` at monotonic timestamp `now_ms`.
    pub fn sample(&self, now_ms: u64) -> (RECT, bool) {
        if self.duration_ms == 0 {
            return (self.to, true);
        }
        let elapsed = now_ms.saturating_sub(self.start_ms);
        if elapsed >= self.duration_ms as u64 {
            return (self.to, true);
        }
        let linear = (elapsed as f32) / (self.duration_ms as f32);
        // Smooth cubic ease-out: 1 - (1 - t)^3
        let inv = 1.0 - linear;
        let eased = 1.0 - inv * inv * inv;
        (interpolate_window_rect(self.from, self.to, eased), false)
    }
}

fn query_dwm_frame_insets_for_hwnd(hwnd: HWND) -> (i32, i32, i32, i32) {
    let mut win_rc = RECT::default();
    let mut ext_rc = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut win_rc) }.is_err() {
        return (0, 0, 0, 0);
    }
    let hr = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut ext_rc as *mut RECT as *mut c_void,
            size_of::<RECT>() as u32,
        )
    };
    if hr.is_err() {
        return (0, 0, 0, 0);
    }
    (
        (ext_rc.left - win_rc.left).max(0),
        (ext_rc.top - win_rc.top).max(0),
        (win_rc.right - ext_rc.right).max(0),
        (win_rc.bottom - ext_rc.bottom).max(0),
    )
}

/// Applies `placement` (`Fill`, `LeftHalf`, `RightHalf`, `Center75Percent`) to `hwnd` using
/// live [`query_usable_desktop_rect_for_hwnd`] bounds (respecting Dock resting height when
/// `dock_auto_hide == false`, and full bottom when `dock_auto_hide == true`).
pub fn apply_window_placement_on_usable_desktop(
    hwnd_raw: isize,
    placement: DesktopWindowPlacement,
    menubar_h_phys: i32,
    dock_resting_reserve_phys: i32,
    dock_auto_hide: bool,
) -> Result<RECT> {
    if hwnd_raw == 0 {
        return Err(ShellWin32Error::InvalidState("null HWND".into()));
    }
    let hwnd = HWND(hwnd_raw as *mut c_void);
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return Err(ShellWin32Error::NotFound(format!(
            "HWND {hwnd_raw:#x} is not a valid window"
        )));
    }
    if unsafe { IsIconic(hwnd) }.as_bool() {
        // Minimized window: use single-command atomic restore (never fires SW_RESTORE + SC_RESTORE).
        let _ = crate::dock_click::restore_minimized_window_atomic(hwnd_raw);
    } else if unsafe { IsZoomed(hwnd) }.as_bool() {
        // Non-iconic maximized window: unmaximize once before positioning (no SC_RESTORE).
        unsafe {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
    }
    let usable = query_usable_desktop_rect_for_hwnd(
        hwnd_raw,
        menubar_h_phys,
        dock_resting_reserve_phys,
        dock_auto_hide,
    );
    let insets = query_dwm_frame_insets_for_hwnd(hwnd);
    let target = compute_usable_desktop_window_rect(usable, placement, insets);
    unsafe {
        SetWindowPos(
            hwnd,
            None,
            target.left,
            target.top,
            (target.right - target.left).max(1),
            (target.bottom - target.top).max(1),
            SWP_NOZORDER | SWP_NOACTIVATE,
        )
    }
    .map_err(|e| ShellWin32Error::win32("SetWindowPos(usable_desktop)", e))?;
    Ok(target)
}

// ---------------------------------------------------------------------------
// Maximized/Fullscreen-Only Dock Dodge (Separating Manual Drag from Auto-Hide)
// ---------------------------------------------------------------------------

/// Pure Dock dodge predicate that ONLY dodges true fullscreen windows (`rect_covers_monitor`)
/// or maximized windows (`is_zoomed` / `rect_spans_workarea_height` when `dodge_maximized == true`).
///
/// Unlike [`evaluate_should_dodge_windows`], manually positioned floating windows dragged into
/// the bottom Dock strip NEVER cause the Dock to auto-hide or push away (`HWND_TOPMOST` Dock
/// overlays them cleanly).
pub fn evaluate_should_dodge_maximized_windows(
    ctx: &DockDodgeContext,
    candidates: &[DodgeWindowCandidate],
    dodge_maximized: bool,
) -> bool {
    if ctx.monitor_rc.is_empty() || candidates.is_empty() {
        return false;
    }
    let mon = (
        ctx.monitor_rc.left,
        ctx.monitor_rc.top,
        ctx.monitor_rc.right,
        ctx.monitor_rc.bottom,
    );
    let fg_primary = candidates
        .iter()
        .find(|c| c.is_foreground && c.is_on_primary_monitor && !c.frame_rect.is_empty());
    let topmost_primary = candidates
        .iter()
        .find(|c| c.is_on_primary_monitor && !c.frame_rect.is_empty());

    for cand in [fg_primary, topmost_primary].into_iter().flatten() {
        let win = (
            cand.frame_rect.left,
            cand.frame_rect.top,
            cand.frame_rect.right,
            cand.frame_rect.bottom,
        );
        if rect_covers_monitor(win, mon) {
            return true;
        }
        if dodge_maximized
            && (cand.is_zoomed
                || rect_spans_workarea_height(
                    cand.frame_rect,
                    ctx.monitor_rc,
                    ctx.menubar_height_phys,
                ))
        {
            return true;
        }
    }
    false
}

fn scan_dodge_candidates(ctx: &DockDodgeContext, ignore_hwnds: &[isize]) -> Vec<DodgeWindowCandidate> {
    if ctx.monitor_rc.is_empty() {
        return Vec::new();
    }
    let hmon_primary = unsafe {
        MonitorFromPoint(
            POINT {
                x: ctx.monitor_rc.left.saturating_add(1),
                y: ctx.monitor_rc.top.saturating_add(1),
            },
            MONITOR_DEFAULTTOPRIMARY,
        )
    };
    let fg_raw = unsafe { GetForegroundWindow() }.0 as isize;
    let current_pid = unsafe { GetCurrentProcessId() };

    struct DodgeScan<'a> {
        current_pid: u32,
        fg_raw: isize,
        hmon_primary: isize,
        ignore_hwnds: &'a [isize],
        candidates: Vec<DodgeWindowCandidate>,
    }

    unsafe extern "system" fn scan_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let scan = unsafe { &mut *(lparam.0 as *mut DodgeScan<'_>) };
        let raw = hwnd.0 as isize;
        if raw == 0 || scan.ignore_hwnds.contains(&raw) {
            return BOOL(1);
        }
        if !unsafe { IsWindowVisible(hwnd) }.as_bool() || unsafe { IsIconic(hwnd) }.as_bool() {
            return BOOL(1);
        }

        let mut host_pid: u32 = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut host_pid));
        }
        if host_pid == 0 || host_pid == scan.current_pid {
            return BOOL(1);
        }

        let cloaked = read_dwm_cloaked(hwnd);
        if cloaked != 0 {
            return BOOL(1);
        }

        let class_name = read_window_class(hwnd);
        if is_shell_desktop_or_taskbar_class(class_name.as_str()) {
            return BOOL(1);
        }

        let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
        let has_owner = unsafe { GetWindow(hwnd, GW_OWNER) }
            .map(|h| !h.0.is_null())
            .unwrap_or(false);
        let filter = WindowFilterInput {
            is_visible: true,
            has_owner,
            ex_style,
            cloaked,
            is_own_process: false,
            class_name: &class_name,
        };
        if !is_taskbar_eligible_window(&filter) {
            return BOOL(1);
        }

        let mut rc = RECT::default();
        let got_ext = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                &mut rc as *mut RECT as *mut c_void,
                size_of::<RECT>() as u32,
            )
        }
        .is_ok();
        if !got_ext && unsafe { GetWindowRect(hwnd, &mut rc) }.is_err() {
            return BOOL(1);
        }
        let frame_rect = ScreenRectPx::new(rc.left, rc.top, rc.right, rc.bottom);
        if frame_rect.is_empty() {
            return BOOL(1);
        }

        let win_mon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        let is_on_primary_monitor =
            !win_mon.is_invalid() && (win_mon.0 as isize) == scan.hmon_primary;
        let is_zoomed = unsafe { IsZoomed(hwnd) }.as_bool();

        scan.candidates.push(DodgeWindowCandidate {
            hwnd: raw,
            is_foreground: raw == scan.fg_raw,
            is_zoomed,
            is_on_primary_monitor,
            frame_rect,
        });
        BOOL(1)
    }

    let mut scan = DodgeScan {
        current_pid,
        fg_raw,
        hmon_primary: hmon_primary.0 as isize,
        ignore_hwnds,
        candidates: Vec::with_capacity(16),
    };
    unsafe {
        let _ = EnumWindows(
            Some(scan_proc),
            LPARAM(&mut scan as *mut DodgeScan<'_> as isize),
        );
    }
    scan.candidates
}

/// Live Win32 query checking ONLY true fullscreen / maximized windows (never floating manual drags).
pub fn query_should_dodge_maximized_windows(
    ctx: &DockDodgeContext,
    ignore_hwnds: &[isize],
    dodge_maximized: bool,
) -> bool {
    let candidates = scan_dodge_candidates(ctx, ignore_hwnds);
    evaluate_should_dodge_maximized_windows(ctx, &candidates, dodge_maximized)
}

// ---------------------------------------------------------------------------
// Foreground Same-App Window Cycling (`Alt + ~` / `Alt + Shift + ~`)
// ---------------------------------------------------------------------------

/// Pure candidate metadata for `Alt + ~` / `Alt + Shift + ~` same-app window cycling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CycleWindowCandidate {
    pub hwnd: isize,
    pub pid: u32,
    pub app_id: String,
    pub monitor_id: isize,
    pub is_visible: bool,
    pub is_minimized: bool,
    pub is_hidden: bool,
    pub is_fullscreen: bool,
}

/// Pure selector for `Alt + ~` / `Alt + Shift + ~` cycling.
///
/// Filters candidates strictly to windows matching `current_hwnd`'s `(pid or app_id)` and
/// `monitor_id` that are `is_visible && !is_minimized && !is_hidden && !is_fullscreen`,
/// ordered deterministically by ascending `hwnd` so repeated cycling visits every window in a
/// stable ring instead of oscillating between the top two Z-order windows.
pub fn select_next_cycle_window(
    candidates: &[CycleWindowCandidate],
    current_hwnd: isize,
    reverse: bool,
) -> Option<isize> {
    let current = candidates.iter().find(|c| c.hwnd == current_hwnd)?;
    let target_app_id = normalize_app_id(&current.app_id);

    let mut eligible: Vec<isize> = candidates
        .iter()
        .filter(|c| {
            if c.hwnd == 0
                || !c.is_visible
                || c.is_minimized
                || c.is_hidden
                || c.is_fullscreen
                || c.monitor_id != current.monitor_id
            {
                return false;
            }
            let same_pid = current.pid != 0 && c.pid == current.pid;
            let same_app = !target_app_id.is_empty() && normalize_app_id(&c.app_id) == target_app_id;
            same_pid || same_app
        })
        .map(|c| c.hwnd)
        .collect();

    if eligible.is_empty() {
        return None;
    }
    eligible.sort_unstable();
    eligible.dedup();

    if eligible.len() == 1 && eligible[0] == current_hwnd {
        return None;
    }

    match eligible.iter().position(|&h| h == current_hwnd) {
        Some(idx) => {
            let next_idx = if reverse {
                (idx + eligible.len() - 1) % eligible.len()
            } else {
                (idx + 1) % eligible.len()
            };
            Some(eligible[next_idx])
        }
        None => Some(if reverse {
            eligible[eligible.len() - 1]
        } else {
            eligible[0]
        }),
    }
}

/// Cycles focus (`Alt + ~` forward, `Alt + Shift + ~` reverse) strictly among visible,
/// non-minimized, non-hidden, non-fullscreen windows of the currently foreground application
/// on the same monitor. Returns the newly focused `HWND` if a switch occurred.
pub fn cycle_foreground_app_windows(reverse: bool) -> Result<Option<isize>> {
    let _com = ComGuard::init_sta();
    let fg = unsafe { GetForegroundWindow() };
    let fg_raw = fg.0 as isize;
    if !is_manageable_foreground_window(fg_raw) {
        return Ok(None);
    }

    let current_pid = unsafe { GetCurrentProcessId() };
    let fg_mon = unsafe { MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) }.0 as isize;

    struct CycleScan {
        current_pid: u32,
        candidates: Vec<CycleWindowCandidate>,
    }

    unsafe extern "system" fn enum_cycle_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let scan = unsafe { &mut *(lparam.0 as *mut CycleScan) };
        let raw = hwnd.0 as isize;
        if raw == 0 {
            return BOOL(1);
        }
        let is_visible = unsafe { IsWindowVisible(hwnd) }.as_bool();
        if !is_visible {
            return BOOL(1);
        }

        let mut host_pid: u32 = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut host_pid));
        }
        let is_own_process = host_pid == scan.current_pid;
        let has_owner = unsafe { GetWindow(hwnd, GW_OWNER) }
            .map(|h| !h.0.is_null())
            .unwrap_or(false);
        let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
        let cloaked = read_dwm_cloaked(hwnd);
        let class_name = read_window_class(hwnd);
        let filter = WindowFilterInput {
            is_visible,
            has_owner,
            ex_style,
            cloaked,
            is_own_process,
            class_name: &class_name,
        };
        if !is_taskbar_eligible_window(&filter) {
            return BOOL(1);
        }

        let effective_pid = resolve_effective_pid(hwnd, &class_name, host_pid);
        let (exe_path, proc_aumid) = query_process_exe_and_aumid(effective_pid);
        let win_aumid = query_window_aumid(hwnd);
        let app_id = win_aumid
            .or(proc_aumid)
            .map(|s| normalize_app_id(&s))
            .filter(|s| !s.is_empty())
            .or_else(|| exe_path.as_deref().map(normalize_path_key))
            .unwrap_or_else(|| format!("pid:{effective_pid}"));

        let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let mut is_fullscreen = false;
        if unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
            let mut rc = RECT::default();
            if unsafe { GetWindowRect(hwnd, &mut rc) }.is_ok() {
                is_fullscreen = rect_covers_monitor(
                    (rc.left, rc.top, rc.right, rc.bottom),
                    (
                        mi.rcMonitor.left,
                        mi.rcMonitor.top,
                        mi.rcMonitor.right,
                        mi.rcMonitor.bottom,
                    ),
                );
            }
        }

        scan.candidates.push(CycleWindowCandidate {
            hwnd: raw,
            pid: effective_pid,
            app_id,
            monitor_id: hmon.0 as isize,
            is_visible,
            is_minimized: unsafe { IsIconic(hwnd) }.as_bool(),
            is_hidden: crate::dock_click::is_hwnd_app_hidden(raw),
            is_fullscreen,
        });
        BOOL(1)
    }

    let mut scan = CycleScan {
        current_pid,
        candidates: Vec::new(),
    };
    unsafe {
        let _ = EnumWindows(
            Some(enum_cycle_proc),
            LPARAM(&mut scan as *mut CycleScan as isize),
        );
    }

    // Ensure foreground window has monitor_id matching fg_mon even if fallback needed.
    let _ = fg_mon;
    let next = select_next_cycle_window(&scan.candidates, fg_raw, reverse);
    if let Some(target_hwnd) = next {
        focus_window_hwnd(HWND(target_hwnd as *mut c_void));
    }
    Ok(next)
}

/// Pure rectangle helper returning `true` when `win_rc` `(left, top, right, bottom)` covers
/// the entire monitor rectangle `mon_rc` `(left, top, right, bottom)`.
pub fn rect_covers_monitor(
    win_rc: (i32, i32, i32, i32),
    mon_rc: (i32, i32, i32, i32),
) -> bool {
    rect_covers_monitor_with_tolerance(win_rc, mon_rc, 0)
}

/// Pure rectangle helper returning `true` when `win_rc` covers `mon_rc` within `±tol_px` DPI
/// rounding tolerance along each edge (`win.left <= mon.left + tol`, etc.).
#[inline]
pub fn rect_covers_monitor_with_tolerance(
    win_rc: (i32, i32, i32, i32),
    mon_rc: (i32, i32, i32, i32),
    tol_px: i32,
) -> bool {
    let tol = tol_px.max(0);
    mon_rc.2 > mon_rc.0
        && mon_rc.3 > mon_rc.1
        && win_rc.0 <= mon_rc.0.saturating_add(tol)
        && win_rc.1 <= mon_rc.1.saturating_add(tol)
        && win_rc.2 >= mon_rc.2.saturating_sub(tol)
        && win_rc.3 >= mon_rc.3.saturating_sub(tol)
}

/// Pure helper detecting Win11 Aero Snap / half-screen windows flush against `work_rc.bottom`
/// (`|win.bottom - work.bottom| <= 2 px` and `win_width >= work_width * 0.45`).
#[inline]
pub fn is_bottom_aero_snap_rect(
    win_rc: (i32, i32, i32, i32),
    work_rc: (i32, i32, i32, i32),
) -> bool {
    let work_w = work_rc.2 - work_rc.0;
    let work_h = work_rc.3 - work_rc.1;
    let win_w = win_rc.2 - win_rc.0;
    let win_h = win_rc.3 - win_rc.1;
    if work_w <= 0 || work_h <= 0 || win_w <= 0 || win_h < 64 {
        return false;
    }
    (win_rc.3 - work_rc.3).abs() <= 2 && f64::from(win_w) >= f64::from(work_w) * 0.45
}

pub(crate) fn is_wallpaper_engine_or_lively_exe(exe_name: &str) -> bool {
    let file_lower = Path::new(exe_name)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(exe_name)
        .trim()
        .to_ascii_lowercase();
    matches!(
        file_lower.as_str(),
        "wallpaper32.exe"
            | "wallpaper64.exe"
            | "webwallpaper32.exe"
            | "lively.exe"
            | "livelywpf.exe"
            | "lively.cefsharp.exe"
    )
}

pub(crate) fn is_screenshot_or_overlay_exe(exe_name: &str) -> bool {
    let file_lower = Path::new(exe_name)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(exe_name)
        .trim()
        .to_ascii_lowercase();
    matches!(
        file_lower.as_str(),
        "screenclippinghost.exe"
            | "snippingtool.exe"
            | "sharex.exe"
            | "pixpin.exe"
            | "snipaste.exe"
            | "lightshot.exe"
            | "greenshot.exe"
            | "snow_shot.exe"
            | "snowshot.exe"
            | "everythingtoolbar.exe"
    ) || file_lower.starts_with("powertoys.")
}

/// Transient startup-frame-0 guard: returns `true` ONLY when a monitor's `rcWork` has NOT
/// yet deducted the top MenuBar (`work_top <= mon_top + 1`) AND the window is a standard
/// Win11 maximized window (`is_zoomed && (style & WS_CAPTION) != 0` with either classic DWM
/// top border overhang `raw.top <= mon_top - 4` or resizable `WS_THICKFRAME` frame such as
/// WinUI 3 / UWP / custom-titlebar apps).
///
/// Once the monitor's work area has deducted the top MenuBar (`work_top >= mon_top + menubar_px - 2`
/// or `work_top > mon_top + 1`), regular maximized windows stop at `work_top` and NEVER cover
/// `mon_top`; this function returns `false` unconditionally so ANY window covering `rcMonitor`
/// (`±1 px`)—regardless of whether it retains `WS_CAPTION` or `IsZoomed == true` (such as a
/// maximized browser, File Explorer, Electron app, or media player pressing `F11`)—is 100%
/// classified as `TrueFullscreen`.
#[inline]
pub const fn is_transient_unreserved_maximized_window(
    mon_top: i32,
    work_top: i32,
    menubar_px: i32,
    is_zoomed: bool,
    raw_window_rect: Option<(i32, i32, i32, i32)>,
    style: u32,
) -> bool {
    let eff_menubar = if menubar_px > 2 { menubar_px } else { 28 };
    if work_top >= mon_top.saturating_add(eff_menubar).saturating_sub(2)
        || work_top > mon_top.saturating_add(1)
    {
        return false;
    }
    let raw_overhangs_top = match raw_window_rect {
        Some(raw) => raw.1 <= mon_top.saturating_sub(4),
        None => false,
    };
    let has_resizable_caption = (style & WS_CAPTION.0) != 0 && (style & WS_THICKFRAME.0) != 0;
    is_zoomed && (style & WS_CAPTION.0) != 0 && (raw_overhangs_top || has_resizable_caption)
}

/// Evaluates the exact `TrueFullscreen` geometry predicate on a monitor for an already
/// Gate 1–4 eligible top-level window (`is_visible && !is_iconic && cloaked == 0`, non-desktop,
/// non-transparent/tool):
/// 1) `d3d_fullscreen_on_monitor` (`QUNS_RUNNING_D3D_FULL_SCREEN` on foreground monitor), OR
/// 2) `ext_rect` (`DWMWA_EXTENDED_FRAME_BOUNDS`) covers `monitor_rect` within `±1 px` AND is not
///    excluded by [`is_transient_unreserved_maximized_window`].
#[allow(clippy::too_many_arguments)]
#[inline]
pub fn is_true_fullscreen_window_on_monitor(
    d3d_fullscreen_on_monitor: bool,
    ext_rect: (i32, i32, i32, i32),
    raw_window_rect: Option<(i32, i32, i32, i32)>,
    monitor_rect: (i32, i32, i32, i32),
    work_top: i32,
    menubar_px: i32,
    is_zoomed: bool,
    style: u32,
) -> bool {
    if d3d_fullscreen_on_monitor {
        return true;
    }
    if is_transient_unreserved_maximized_window(
        monitor_rect.1,
        work_top,
        menubar_px,
        is_zoomed,
        raw_window_rect,
        style,
    ) {
        return false;
    }
    rect_covers_monitor_with_tolerance(ext_rect, monitor_rect, 1)
}

/// Evaluates whether a window qualifies as a genuine fullscreen experience across all exclusion
/// gates (`is_shell_desktop_or_taskbar_class`, wallpaper/screenshot overlays, `WS_EX_TRANSPARENT`,
/// `WS_EX_TOOLWINDOW`, `(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW)`, non-fullscreen `WS_CAPTION` bits,
/// and `rect_covers_monitor_with_tolerance(_, _, 1)`).
pub fn is_fullscreen_window_candidate(
    class_name: &str,
    exe_name: &str,
    style: u32,
    ex_style: u32,
    window_rect: (i32, i32, i32, i32),
    monitor_rect: (i32, i32, i32, i32),
) -> bool {
    if is_shell_desktop_or_taskbar_class(class_name) {
        return false;
    }
    if (ex_style & WS_EX_TOOLWINDOW.0) != 0 || (ex_style & WS_EX_TRANSPARENT.0) != 0 {
        return false;
    }
    if (style & WS_CAPTION.0) != 0 {
        return false;
    }
    if is_screenshot_or_overlay_exe(exe_name) || is_wallpaper_engine_or_lively_exe(exe_name) {
        return false;
    }
    rect_covers_monitor_with_tolerance(window_rect, monitor_rect, 1)
}

/// Four-state Win11 per-`HMONITOR` window ecology classification.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum MonitorWindowMode {
    /// Floating windows, desktop focused, or MenuBar `Fill` windows: keep resting Dock visible and
    /// `MenuBar` in adaptive `TahoeTransparent` mode.
    #[default]
    NormalFloating,
    /// `Win+↑` maximized (`IsZoomed`) or Aero-Snapped flush with `rcWork.bottom` (`>= 45%` width):
    /// Dock auto-dodges under `MaximizedDockPolicy::SmartDodge` while top `MenuBar` stays visible
    /// in `FrostedBar` mode (`hides_menubar() == false`).
    Win11MaximizedOrBottomSnap,
    /// True borderless / `F11` / presentation fullscreen covering `rcMonitor` (±1 px): hide both
    /// Dock & MenuBar with sustained bottom-edge peek.
    BorderlessFullscreen,
    /// Exclusive DXGI / D3D fullscreen game (`QUNS_RUNNING_D3D_FULL_SCREEN`): hide both shells and
    /// suppress periodic `SetWindowPos(HWND_TOPMOST)` steals when not peeking.
    ExclusiveD3DFullscreen,
}

impl MonitorWindowMode {
    #[inline]
    pub const fn is_fullscreen(self) -> bool {
        matches!(
            self,
            Self::BorderlessFullscreen | Self::ExclusiveD3DFullscreen
        )
    }

    #[inline]
    pub const fn is_exclusive_d3d(self) -> bool {
        matches!(self, Self::ExclusiveD3DFullscreen)
    }

    #[inline]
    pub const fn triggers_smart_dodge(self) -> bool {
        !matches!(self, Self::NormalFloating)
    }

    #[inline]
    pub const fn hides_menubar(self) -> bool {
        self.is_fullscreen()
    }
}

/// Top-to-bottom Z-order top-level window attributes evaluated by [`classify_monitor_window_modes`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorWindowProbe<'a> {
    pub hwnd: isize,
    pub monitor_id: isize,
    pub is_visible: bool,
    pub is_iconic: bool,
    pub is_zoomed: bool,
    pub is_foreground: bool,
    pub is_own_process: bool,
    pub cloaked: u32,
    pub class_name: &'a str,
    pub exe_name: &'a str,
    pub style: u32,
    pub ex_style: u32,
    /// Optional raw `GetWindowRect` bounds used alongside `frame_rect`
    /// (`DWMWA_EXTENDED_FRAME_BOUNDS`) to detect `>= 4 px` DWM invisible resize borders on
    /// maximized/framed windows so they are NEVER misclassified as fullscreen.
    pub raw_window_rect: Option<(i32, i32, i32, i32)>,
    pub frame_rect: (i32, i32, i32, i32),
    pub monitor_rect: (i32, i32, i32, i32),
    pub work_rect: (i32, i32, i32, i32),
    pub is_behind_desktop_or_wallpaper: bool,
}

/// Pure 6-gate Win11 per-`HMONITOR` window ecology classifier (expects `windows` in top-to-bottom Z-order):
/// 1. Visible & not minimized (`is_visible && !is_iconic`)
/// 2. Not DWM-cloaked (`cloaked == 0`, rejecting suspended background UWP ghost frames)
/// 3. Not own-process, ignored HWND, shell desktop/taskbar class, or dynamic wallpaper (`WorkerW` / behind `SHELLDLL_DefView`)
/// 4. Not `WS_EX_TRANSPARENT`, `WS_EX_TOOLWINDOW`, `(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW)`, or overlay EXE
/// 5. Borderless/`F11` `frame_rect` covering `monitor_rect` (±1 px) -> `BorderlessFullscreen` (or Gate 6 `ExclusiveD3DFullscreen`)
/// 6. Otherwise evaluates active monitor interaction (`Win11MaximizedOrBottomSnap` vs `NormalFloating`).
pub fn classify_monitor_window_modes(
    windows: &[MonitorWindowProbe<'_>],
    exclusive_d3d_active: bool,
    foreground_is_desktop_monitor: Option<isize>,
    ignore_hwnds: &[isize],
) -> BTreeMap<isize, MonitorWindowMode> {
    let mut modes: BTreeMap<isize, MonitorWindowMode> = BTreeMap::new();
    let mut fg_mode_on_mon: BTreeMap<isize, MonitorWindowMode> = BTreeMap::new();
    let mut topmost_mode_on_mon: BTreeMap<isize, MonitorWindowMode> = BTreeMap::new();

    for w in windows {
        if w.monitor_id == 0 {
            continue;
        }
        modes
            .entry(w.monitor_id)
            .or_insert(MonitorWindowMode::NormalFloating);

        // Gate 1: Visible & non-minimized
        if !w.is_visible || w.is_iconic {
            continue;
        }
        // Gate 2: Non-cloaked (blocks suspended UWP ghost windows covering entire monitor)
        if w.cloaked != 0 {
            continue;
        }
        // Gate 3: Exclude own process, ignored HWNDs, shell classes, and dynamic wallpapers
        if w.is_own_process
            || ignore_hwnds.contains(&w.hwnd)
            || w.is_behind_desktop_or_wallpaper
            || is_shell_desktop_or_taskbar_class(w.class_name)
            || is_wallpaper_engine_or_lively_exe(w.exe_name)
        {
            continue;
        }
        // Gate 4: Exclude click-through / OSD / screenshot / tool overlays
        let is_tool = (w.ex_style & WS_EX_TOOLWINDOW.0) != 0;
        let is_transparent = (w.ex_style & WS_EX_TRANSPARENT.0) != 0;
        let is_noactivate_tool = (w.ex_style & WS_EX_NOACTIVATE.0) != 0 && is_tool;
        if is_transparent
            || is_tool
            || is_noactivate_tool
            || is_screenshot_or_overlay_exe(w.exe_name)
        {
            continue;
        }
        // Gate 5 & Gate 6: Exact `TrueFullscreen` classification (Law 2).
        // When `work_rect.top` has deducted the MenuBar, regular `Win+↑` maximized windows stop at
        // `work_rect.top` (`> monitor_rect.top + 1`), so ANY frontmost window whose visible frame
        // (`DWMWA_EXTENDED_FRAME_BOUNDS`) covers `monitor_rect` (±1 px)—even if it retains
        // `WS_CAPTION` or `IsZoomed == true` (e.g. maximized browser/Explorer pressing `F11`)—is
        // classified as `BorderlessFullscreen`. Only in the startup transient before `rcWork` is
        // deducted (`work_top <= mon_top + 1`) is a standard DWM-overhanging captioned maximized
        // window (`is_zoomed && raw.top <= mon_top - 4 && (style & WS_CAPTION) != 0`) excluded.
        let is_d3d_fg = exclusive_d3d_active && w.is_foreground;
        let inferred_menubar_px = (w.work_rect.1 - w.monitor_rect.1).max(28);
        let is_frontmost_on_mon =
            w.is_foreground || !topmost_mode_on_mon.contains_key(&w.monitor_id);
        if is_frontmost_on_mon
            && is_true_fullscreen_window_on_monitor(
                is_d3d_fg,
                w.frame_rect,
                w.raw_window_rect,
                w.monitor_rect,
                w.work_rect.1,
                inferred_menubar_px,
                w.is_zoomed,
                w.style,
            )
        {
            if is_d3d_fg {
                modes.insert(w.monitor_id, MonitorWindowMode::ExclusiveD3DFullscreen);
            } else {
                let cur = modes
                    .get(&w.monitor_id)
                    .copied()
                    .unwrap_or(MonitorWindowMode::NormalFloating);
                if !cur.is_exclusive_d3d() {
                    modes.insert(w.monitor_id, MonitorWindowMode::BorderlessFullscreen);
                }
            }
            continue;
        }

        let is_noactivate = (w.ex_style & WS_EX_NOACTIVATE.0) != 0;
        let is_appwindow = (w.ex_style & WS_EX_APPWINDOW.0) != 0;
        if is_noactivate && !is_appwindow {
            continue;
        }

        let win_mode = if w.is_zoomed || is_bottom_aero_snap_rect(w.frame_rect, w.work_rect) {
            MonitorWindowMode::Win11MaximizedOrBottomSnap
        } else {
            MonitorWindowMode::NormalFloating
        };

        topmost_mode_on_mon.entry(w.monitor_id).or_insert(win_mode);
        if w.is_foreground {
            fg_mode_on_mon.insert(w.monitor_id, win_mode);
        }
    }

    for (mon_id, mode) in &mut modes {
        if mode.is_fullscreen() {
            continue;
        }
        if foreground_is_desktop_monitor == Some(*mon_id) {
            *mode = MonitorWindowMode::NormalFloating;
            continue;
        }
        if let Some(&fg_mode) = fg_mode_on_mon.get(mon_id) {
            *mode = fg_mode;
        } else if let Some(&top_mode) = topmost_mode_on_mon.get(mon_id) {
            *mode = top_mode;
        }
    }

    modes
}

fn find_desktop_defview_host_hwnd() -> isize {
    unsafe {
        if let Ok(progman) = FindWindowW(w!("Progman"), PCWSTR::null())
            && !progman.0.is_null()
            && let Ok(defview) =
                FindWindowExW(Some(progman), None, w!("SHELLDLL_DefView"), PCWSTR::null())
            && !defview.0.is_null()
        {
            return progman.0 as isize;
        }

        unsafe extern "system" fn enum_worker_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
            if let Ok(defview) =
                unsafe { FindWindowExW(Some(hwnd), None, w!("SHELLDLL_DefView"), PCWSTR::null()) }
                && !defview.0.is_null()
            {
                let out = unsafe { &mut *(lparam.0 as *mut isize) };
                *out = hwnd.0 as isize;
                return BOOL(0);
            }
            BOOL(1)
        }

        let mut found: isize = 0;
        let _ = EnumWindows(
            Some(enum_worker_proc),
            LPARAM(&mut found as *mut isize as isize),
        );
        found
    }
}

/// Returns `true` if a Win32 native `#32768` popup context menu is currently visible on screen.
pub fn is_native_popup_menu_open() -> bool {
    unsafe {
        let Ok(hwnd) = FindWindowW(w!("#32768"), PCWSTR::null()) else {
            return false;
        };
        !hwnd.0.is_null() && IsWindow(Some(hwnd)).as_bool() && IsWindowVisible(hwnd).as_bool()
    }
}

/// Live Win32 per-`HMONITOR` window ecology classifier combining all 6 Win32 gates
/// (`IsWindowVisible && !IsIconic`, `DWMWA_CLOAKED == 0`, desktop/wallpaper Z-order exclusion,
/// transparent/overlay exclusion, `DWMWA_EXTENDED_FRAME_BOUNDS ±1px`, `SHQueryUserNotificationState`).
pub fn query_monitor_window_modes(ignore_hwnds: &[isize]) -> BTreeMap<isize, MonitorWindowMode> {
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    struct OwnedProbe {
        hwnd: isize,
        monitor_id: isize,
        is_visible: bool,
        is_iconic: bool,
        is_zoomed: bool,
        is_foreground: bool,
        is_own_process: bool,
        cloaked: u32,
        class_name: String,
        exe_name: String,
        style: u32,
        ex_style: u32,
        raw_window_rect: Option<(i32, i32, i32, i32)>,
        frame_rect: (i32, i32, i32, i32),
        monitor_rect: (i32, i32, i32, i32),
        work_rect: (i32, i32, i32, i32),
        is_behind_desktop_or_wallpaper: bool,
    }

    struct ModeScan<'a> {
        current_pid: u32,
        fg_raw: isize,
        defview_host_hwnd: isize,
        seen_desktop_defview: bool,
        ignore_hwnds: &'a [isize],
        probes: Vec<OwnedProbe>,
    }

    unsafe extern "system" fn enum_mode_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let scan = unsafe { &mut *(lparam.0 as *mut ModeScan<'_>) };
        let raw = hwnd.0 as isize;
        if raw == 0 {
            return BOOL(1);
        }
        if raw == scan.defview_host_hwnd {
            scan.seen_desktop_defview = true;
            return BOOL(1);
        }
        if scan.ignore_hwnds.contains(&raw) {
            return BOOL(1);
        }
        let is_visible = unsafe { IsWindowVisible(hwnd) }.as_bool();
        let is_iconic = unsafe { IsIconic(hwnd) }.as_bool();
        if !is_visible || is_iconic {
            return BOOL(1);
        }
        let cloaked = read_dwm_cloaked(hwnd);
        if cloaked != 0 {
            return BOOL(1);
        }

        let mut pid = 0u32;
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        let is_own_process = pid == 0 || pid == scan.current_pid;
        if is_own_process {
            return BOOL(1);
        }

        let class_name = read_window_class(hwnd);
        if class_name == "Progman" && scan.defview_host_hwnd == 0 {
            scan.seen_desktop_defview = true;
        }
        if is_shell_desktop_or_taskbar_class(&class_name) {
            return BOOL(1);
        }

        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
        let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
        if (ex_style & (WS_EX_TOOLWINDOW.0 | WS_EX_TRANSPARENT.0)) != 0 {
            return BOOL(1);
        }

        let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        if hmon.is_invalid() {
            return BOOL(1);
        }
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
            return BOOL(1);
        }

        let mut raw_rc = RECT::default();
        let got_raw = unsafe { GetWindowRect(hwnd, &mut raw_rc) }.is_ok();
        let mut ext_rc = RECT::default();
        let got_ext = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                &mut ext_rc as *mut RECT as *mut c_void,
                size_of::<RECT>() as u32,
            )
        }
        .is_ok();
        let (rc, raw_window_rect) = match (got_ext, got_raw) {
            (true, true) => (
                ext_rc,
                Some((raw_rc.left, raw_rc.top, raw_rc.right, raw_rc.bottom)),
            ),
            (true, false) => (ext_rc, None),
            (false, true) => (
                raw_rc,
                Some((raw_rc.left, raw_rc.top, raw_rc.right, raw_rc.bottom)),
            ),
            (false, false) => return BOOL(1),
        };

        let mut behind_desktop = scan.seen_desktop_defview;
        if !behind_desktop
            && let Ok(owner) = unsafe { GetWindow(hwnd, GW_OWNER) }
            && !owner.0.is_null()
        {
            let owner_cls = read_window_class(owner);
            if matches!(
                owner_cls.as_str(),
                "Progman" | "WorkerW" | "SHELLDLL_DefView"
            ) {
                behind_desktop = true;
            }
        }

        let (exe_path, _) = query_process_exe_and_aumid(pid);
        let exe_name = exe_path
            .as_deref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();

        scan.probes.push(OwnedProbe {
            hwnd: raw,
            monitor_id: hmon.0 as isize,
            is_visible,
            is_iconic,
            is_zoomed: unsafe { IsZoomed(hwnd) }.as_bool(),
            is_foreground: raw == scan.fg_raw,
            is_own_process: false,
            cloaked,
            class_name,
            exe_name,
            style,
            ex_style,
            raw_window_rect,
            frame_rect: (rc.left, rc.top, rc.right, rc.bottom),
            monitor_rect: (
                mi.rcMonitor.left,
                mi.rcMonitor.top,
                mi.rcMonitor.right,
                mi.rcMonitor.bottom,
            ),
            work_rect: (mi.rcWork.left, mi.rcWork.top, mi.rcWork.right, mi.rcWork.bottom),
            is_behind_desktop_or_wallpaper: behind_desktop,
        });
        BOOL(1)
    }

    let current_pid = unsafe { GetCurrentProcessId() };
    let fg = unsafe { GetForegroundWindow() };
    let fg_raw = fg.0 as isize;
    let defview_host_hwnd = find_desktop_defview_host_hwnd();

    let foreground_is_desktop_monitor = if fg_raw == 0 || !unsafe { IsWindow(Some(fg)) }.as_bool()
    {
        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt) }.is_ok() {
            let hm = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
            (!hm.is_invalid()).then_some(hm.0 as isize)
        } else {
            None
        }
    } else {
        let fg_cls = read_window_class(fg);
        if fg_raw == defview_host_hwnd || is_shell_desktop_or_taskbar_class(&fg_cls) {
            let mut pt = POINT::default();
            if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                let hm = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
                (!hm.is_invalid()).then_some(hm.0 as isize)
            } else {
                let hm = unsafe { MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) };
                (!hm.is_invalid()).then_some(hm.0 as isize)
            }
        } else {
            None
        }
    };

    let exclusive_d3d_active = unsafe { SHQueryUserNotificationState() }
        .is_ok_and(|quns| quns == QUNS_RUNNING_D3D_FULL_SCREEN);

    let mut scan = ModeScan {
        current_pid,
        fg_raw,
        defview_host_hwnd,
        seen_desktop_defview: false,
        ignore_hwnds,
        probes: Vec::with_capacity(24),
    };
    unsafe {
        let _ = EnumWindows(
            Some(enum_mode_proc),
            LPARAM(&mut scan as *mut ModeScan<'_> as isize),
        );
    }

    let borrowed: Vec<MonitorWindowProbe<'_>> = scan
        .probes
        .iter()
        .map(|p| MonitorWindowProbe {
            hwnd: p.hwnd,
            monitor_id: p.monitor_id,
            is_visible: p.is_visible,
            is_iconic: p.is_iconic,
            is_zoomed: p.is_zoomed,
            is_foreground: p.is_foreground,
            is_own_process: p.is_own_process,
            cloaked: p.cloaked,
            class_name: &p.class_name,
            exe_name: &p.exe_name,
            style: p.style,
            ex_style: p.ex_style,
            raw_window_rect: p.raw_window_rect,
            frame_rect: p.frame_rect,
            monitor_rect: p.monitor_rect,
            work_rect: p.work_rect,
            is_behind_desktop_or_wallpaper: p.is_behind_desktop_or_wallpaper,
        })
        .collect();

    let mut result = classify_monitor_window_modes(
        &borrowed,
        exclusive_d3d_active,
        foreground_is_desktop_monitor,
        ignore_hwnds,
    );
    for desc in crate::dpi::enumerate_all_monitor_metrics() {
        result
            .entry(desc.hmonitor)
            .or_insert(MonitorWindowMode::NormalFloating);
    }
    result
}

/// Single-window read-only foreground mode probe (`0` `EnumWindows` calls!) invoked by the main
/// loop on coalesced (`>= 120 ms` cooldown) `FOREGROUND_LOCATION_DIRTY` notifications so `F11`
/// fullscreen toggles and titlebar Maximize/Restore clicks on the active foreground window update
/// `MonitorWindowMode` without scanning any background windows.
pub fn probe_foreground_window_mode(
    ignore_hwnds: &[isize],
) -> Option<(isize, isize, MonitorWindowMode)> {
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    let fg = unsafe { GetForegroundWindow() };
    if fg.is_invalid() || !unsafe { IsWindow(Some(fg)) }.as_bool() {
        return None;
    }
    let fg_raw = fg.0 as isize;
    if fg_raw == 0 || ignore_hwnds.contains(&fg_raw) {
        return None;
    }
    let mut pid: u32 = 0;
    unsafe {
        let _ = GetWindowThreadProcessId(fg, Some(&mut pid));
    }
    if pid == 0 || pid == current_process_id_cached() {
        return None;
    }
    if !unsafe { IsWindowVisible(fg) }.as_bool()
        || unsafe { IsIconic(fg) }.as_bool()
        || read_dwm_cloaked(fg) != 0
    {
        return None;
    }
    let class_name = read_window_class(fg);
    if is_shell_desktop_or_taskbar_class(&class_name)
        || class_name == "SHELLDLL_DefView"
        || class_name == "SysListView32"
    {
        return None;
    }
    let style = unsafe { GetWindowLongPtrW(fg, GWL_STYLE) } as u32;
    let ex_style = unsafe { GetWindowLongPtrW(fg, GWL_EXSTYLE) } as u32;
    if (ex_style & (WS_EX_TOOLWINDOW.0 | WS_EX_TRANSPARENT.0)) != 0 {
        return None;
    }
    let (exe_path, _) = query_process_exe_and_aumid(pid);
    let exe_name = exe_path
        .as_deref()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .unwrap_or("");
    if is_screenshot_or_overlay_exe(exe_name) || is_wallpaper_engine_or_lively_exe(exe_name) {
        return None;
    }

    let hmon = unsafe { MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) };
    if hmon.is_invalid() {
        return None;
    }
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
        return None;
    }

    let mut raw_rc = RECT::default();
    let got_raw = unsafe { GetWindowRect(fg, &mut raw_rc) }.is_ok();
    let mut ext_rc = RECT::default();
    let got_ext = unsafe {
        DwmGetWindowAttribute(
            fg,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut ext_rc as *mut RECT as *mut c_void,
            size_of::<RECT>() as u32,
        )
    }
    .is_ok();
    let (vis_rc, raw_opt) = match (got_ext, got_raw) {
        (true, true) => (
            ext_rc,
            Some((raw_rc.left, raw_rc.top, raw_rc.right, raw_rc.bottom)),
        ),
        (true, false) => (ext_rc, None),
        (false, true) => (
            raw_rc,
            Some((raw_rc.left, raw_rc.top, raw_rc.right, raw_rc.bottom)),
        ),
        (false, false) => return None,
    };

    let is_zoomed = unsafe { IsZoomed(fg) }.as_bool();
    let exclusive_d3d = unsafe { SHQueryUserNotificationState() }
        .is_ok_and(|quns| quns == QUNS_RUNNING_D3D_FULL_SCREEN);
    let ext_tuple = (vis_rc.left, vis_rc.top, vis_rc.right, vis_rc.bottom);
    let mon_tuple = (
        mi.rcMonitor.left,
        mi.rcMonitor.top,
        mi.rcMonitor.right,
        mi.rcMonitor.bottom,
    );
    let work_tuple = (mi.rcWork.left, mi.rcWork.top, mi.rcWork.right, mi.rcWork.bottom);
    let menubar_px = (mi.rcWork.top - mi.rcMonitor.top).max(28);

    let mode = if is_true_fullscreen_window_on_monitor(
        exclusive_d3d,
        ext_tuple,
        raw_opt,
        mon_tuple,
        mi.rcWork.top,
        menubar_px,
        is_zoomed,
        style,
    ) {
        if exclusive_d3d {
            MonitorWindowMode::ExclusiveD3DFullscreen
        } else {
            MonitorWindowMode::BorderlessFullscreen
        }
    } else {
        let is_noactivate = (ex_style & WS_EX_NOACTIVATE.0) != 0;
        let is_appwindow = (ex_style & WS_EX_APPWINDOW.0) != 0;
        if is_noactivate && !is_appwindow {
            return None;
        }
        if is_zoomed || is_bottom_aero_snap_rect(ext_tuple, work_tuple) {
            MonitorWindowMode::Win11MaximizedOrBottomSnap
        } else {
            MonitorWindowMode::NormalFloating
        }
    };
    Some((fg_raw, hmon.0 as isize, mode))
}

/// Returns `true` when a true fullscreen app, borderless/D3D game, presentation, or F11 browser
/// / fullscreen video occupies the primary monitor.
pub fn is_primary_monitor_fullscreen(ignore_hwnds: &[isize]) -> bool {
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    let hmon_primary = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    if hmon_primary.is_invalid() {
        return false;
    }
    let Some((_, hmon_fg, mode)) = probe_foreground_window_mode(ignore_hwnds) else {
        return false;
    };
    hmon_fg == (hmon_primary.0 as isize) && mode.is_fullscreen()
}

/// Snapshot of a visible, non-minimized, non-cloaked top-level window evaluated for independent
/// per-monitor fullscreen coverage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FullscreenMonitorWindow<'a> {
    pub hwnd: isize,
    pub monitor_id: isize,
    pub class_name: &'a str,
    pub exe_name: &'a str,
    pub style: u32,
    pub ex_style: u32,
    pub window_rect: (i32, i32, i32, i32),
    pub monitor_rect: (i32, i32, i32, i32),
    pub is_own_process: bool,
}

/// Pure evaluator returning deduplicated, sorted `HMONITOR` IDs occupied by at least one genuine
/// fullscreen window (excluding `ignore_hwnds`, own-process windows, shell surfaces, tool windows,
/// screenshot overlays, and normal captioned/maximized windows).
pub fn evaluate_fullscreen_monitor_ids(
    windows: &[FullscreenMonitorWindow<'_>],
    ignore_hwnds: &[isize],
) -> Vec<isize> {
    let mut covered: Vec<isize> = Vec::new();
    for w in windows {
        if w.monitor_id == 0
            || w.is_own_process
            || ignore_hwnds.contains(&w.hwnd)
            || !is_fullscreen_window_candidate(
                w.class_name,
                w.exe_name,
                w.style,
                w.ex_style,
                w.window_rect,
                w.monitor_rect,
            )
        {
            continue;
        }
        if !covered.contains(&w.monitor_id) {
            covered.push(w.monitor_id);
        }
    }
    covered.sort_unstable();
    covered
}

/// Detects all monitors (`HMONITOR` IDs) currently covered by a true fullscreen window
/// (borderless game, F11 browser, presentation, or exclusive D3D fullscreen), independently per
/// monitor while excluding all own-process shell windows and ordinary maximized windows.
pub fn fullscreen_monitor_ids() -> Vec<isize> {
    fullscreen_monitor_ids_ignoring(&[])
}

/// Variant of [`fullscreen_monitor_ids`] that also ignores explicit caller-provided `ignore_hwnds`.
pub fn fullscreen_monitor_ids_ignoring(ignore_hwnds: &[isize]) -> Vec<isize> {
    query_monitor_window_modes(ignore_hwnds)
        .into_iter()
        .filter_map(|(hmon, mode)| mode.is_fullscreen().then_some(hmon))
        .collect()
}

/// Pure per-monitor fullscreen predicate (`true` iff `hmonitor` appears in `fullscreen_monitors`).
#[inline]
pub fn is_monitor_fullscreen(hmonitor: isize, fullscreen_monitors: &[isize]) -> bool {
    hmonitor != 0 && fullscreen_monitors.contains(&hmonitor)
}

/// Determines which monitor currently owns active focus for multi-monitor MenuBar legibility:
/// - If `GetForegroundWindow()` belongs to an external application window, returns its `HMONITOR`.
/// - If `GetForegroundWindow()` is our own shell surface (`own_hwnds`), returns `0` so the caller
///   preserves the current active focus monitor (or updates explicitly on MenuBar click).
/// - If `GetForegroundWindow()` is the desktop (`Progman`/`WorkerW`/`SHELLDLL_DefView`) or empty
///   and `cursor_px` is supplied, resolves `MonitorFromPoint(cursor_px)` so clicking the desktop
///   activates that monitor's MenuBar.
pub fn query_active_focus_monitor(own_hwnds: &[isize], cursor_px: Option<(i32, i32)>) -> isize {
    let fg = unsafe { GetForegroundWindow() };
    let fg_raw = fg.0 as isize;
    if fg_raw == 0 || !unsafe { IsWindow(Some(fg)) }.as_bool() {
        if let Some((cx, cy)) = cursor_px {
            let hm = unsafe { MonitorFromPoint(POINT { x: cx, y: cy }, MONITOR_DEFAULTTONEAREST) };
            return if hm.is_invalid() { 0 } else { hm.0 as isize };
        }
        return 0;
    }
    if own_hwnds.contains(&fg_raw) {
        return 0;
    }
    let mut pid = 0u32;
    unsafe {
        let _ = GetWindowThreadProcessId(fg, Some(&mut pid));
    }
    if pid != 0 && pid == unsafe { GetCurrentProcessId() } {
        return 0;
    }
    let class_name = read_window_class(fg);
    if is_shell_desktop_or_taskbar_class(&class_name)
        || class_name == "SHELLDLL_DefView"
        || class_name == "SysListView32"
    {
        if let Some((cx, cy)) = cursor_px {
            let hm = unsafe { MonitorFromPoint(POINT { x: cx, y: cy }, MONITOR_DEFAULTTONEAREST) };
            return if hm.is_invalid() { 0 } else { hm.0 as isize };
        }
        let hm = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
        return if hm.is_invalid() { 0 } else { hm.0 as isize };
    }
    let hm = unsafe { MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) };
    if hm.is_invalid() { 0 } else { hm.0 as isize }
}

/// Returns `true` when the active foreground window is a maximized (`IsZoomed`) window belonging
/// to another process on the primary monitor.
pub fn is_foreground_maximized_on_primary(ignore_hwnds: &[isize]) -> bool {
    let fg = unsafe { GetForegroundWindow() };
    if fg.0.is_null() || !unsafe { IsWindow(Some(fg)) }.as_bool() {
        return false;
    }
    let fg_raw = fg.0 as isize;
    if ignore_hwnds.contains(&fg_raw) {
        return false;
    }

    let mut fg_pid: u32 = 0;
    unsafe {
        let _ = GetWindowThreadProcessId(fg, Some(&mut fg_pid));
    }
    if fg_pid != 0 && fg_pid == unsafe { GetCurrentProcessId() } {
        return false;
    }

    if !unsafe { IsWindowVisible(fg) }.as_bool()
        || unsafe { IsIconic(fg) }.as_bool()
        || !unsafe { IsZoomed(fg) }.as_bool()
    {
        return false;
    }
    if read_dwm_cloaked(fg) != 0 {
        return false;
    }

    let class_name = read_window_class(fg);
    if is_shell_desktop_or_taskbar_class(class_name.as_str()) {
        return false;
    }

    let hmon_primary = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    let hmon_fg = unsafe { MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) };
    !hmon_primary.is_invalid() && hmon_fg == hmon_primary
}

fn launch_path(path: &Path) -> Result<()> {
    let _com = ComGuard::init_sta();
    let wide_file = HSTRING::from(path.as_os_str());
    let mut sei = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_DEFAULT,
        lpVerb: w!("open"),
        lpFile: PCWSTR(wide_file.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut sei) }
        .map_err(|e| ShellWin32Error::win32("ShellExecuteExW", e))
}

/// Brings an already non-minimized window (`!IsIconic`) to the foreground without ever issuing
/// `SW_RESTORE` or `SC_RESTORE` (and never invoking `SwitchToThisWindow` on an iconic window).
pub(crate) fn activate_non_minimized_hwnd(target: HWND) {
    unsafe {
        if target.0.is_null() || !IsWindow(Some(target)).as_bool() || IsIconic(target).as_bool() {
            return;
        }

        let mut owner_pid: u32 = 0;
        let target_tid = GetWindowThreadProcessId(target, Some(&mut owner_pid));
        let _ = AllowSetForegroundWindow(if owner_pid != 0 { owner_pid } else { ASFW_ANY });
        if SetForegroundWindow(target).as_bool() {
            let _ = BringWindowToTop(target);
            return;
        }

        let fg = GetForegroundWindow();
        let cur_tid = GetCurrentThreadId();
        let fg_tid = if !fg.0.is_null() {
            GetWindowThreadProcessId(fg, None)
        } else {
            0
        };

        let attached_fg =
            fg_tid != 0 && fg_tid != cur_tid && AttachThreadInput(cur_tid, fg_tid, true).as_bool();
        let attached_target = target_tid != 0
            && target_tid != cur_tid
            && target_tid != fg_tid
            && AttachThreadInput(cur_tid, target_tid, true).as_bool();

        // NEVER call `BringWindowToTop` on the borrowed-rights path: while the calling thread is
        // attached to the window's thread, `SetForegroundWindow` already raises and activates the
        // window, and the extra `BringWindowToTop` (a `SetWindowPos(HWND_TOP)` on a window that was
        // restored milliseconds earlier) is applied by Windows as a re-minimize — a Dock click on a
        // minimized window would restore it and immediately minimize it again whenever the shell
        // had to borrow foreground rights (hover / keyboard triggered restore).
        let _ = SetForegroundWindow(target);
        if GetForegroundWindow() != target && !IsIconic(target).as_bool() {
            SwitchToThisWindow(target, true);
        }

        if attached_target {
            let _ = AttachThreadInput(cur_tid, target_tid, false);
        }
        if attached_fg {
            let _ = AttachThreadInput(cur_tid, fg_tid, false);
        }

        // Self-healing safety net: this function exists to activate a RESTORED window, so if any
        // of the activation steps above left it minimized after the input queues were detached,
        // issue exactly one more atomic `SC_RESTORE` rather than stranding a minimized window.
        if IsIconic(target).as_bool() {
            let _ = crate::dock_click::restore_minimized_window_atomic(target.0 as isize);
        }
    }
}

/// Restores `target` if minimized via the single-command atomic restore path (never firing
/// `SW_RESTORE + SC_RESTORE` together), or activates it directly if already non-minimized.
pub(crate) fn focus_window_hwnd(target: HWND) {
    if target.0.is_null() || !unsafe { IsWindow(Some(target)) }.as_bool() {
        return;
    }
    if unsafe { IsIconic(target) }.as_bool() {
        let _ = crate::dock_click::restore_minimized_window_atomic(target.0 as isize);
        return;
    }
    activate_non_minimized_hwnd(target);
}


// ---------------------------------------------------------------------------
// Live Event Thread (`WindowTracker`)
// ---------------------------------------------------------------------------

type ChangeCallback = Arc<dyn Fn(&DockSnapshot) + Send + Sync>;
type GeometryCallback = Arc<dyn Fn() + Send + Sync>;
type ShellChangeCallback = Arc<dyn Fn() + Send + Sync>;
type FlashCallback = Arc<dyn Fn(&WindowFlashEvent) + Send + Sync>;

/// Real-time WinEvent preemption callback invoked by `WindowTracker`'s persistent `win_event_proc`
/// when a hovered tray icon's owning process (or a native `#32768` popup menu) emits
/// `EVENT_OBJECT_SHOW` (`0x8002`), `EVENT_OBJECT_LOCATIONCHANGE` (`0x800B`), or
/// `EVENT_SYSTEM_MENUPOPUPSTART` (`0x0006`): `(event, pid, hwnd)`.
pub type TrayHoverWinEventCallback = Arc<dyn Fn(u32, u32, isize) + Send + Sync>;

static ACTIVE_TRACKER_HWND: OnceLock<Mutex<isize>> = OnceLock::new();
static TRAY_HOVER_WATCH_PID: AtomicU32 = AtomicU32::new(0);
static TRAY_HOVER_WATCH_OWNER_HWND: AtomicIsize = AtomicIsize::new(0);
static TRAY_HOVER_WATCH_CB: OnceLock<Mutex<Option<TrayHoverWinEventCallback>>> = OnceLock::new();
static WINEVENT_DEBOUNCE_PENDING: AtomicBool = AtomicBool::new(false);
static WINEVENT_LIFECYCLE_PENDING: AtomicBool = AtomicBool::new(false);
static WINEVENT_GEOMETRY_PENDING: AtomicBool = AtomicBool::new(false);
static WINEVENT_FRAME_PENDING: AtomicBool = AtomicBool::new(false);
static WINEVENT_FRAME_EVENT_BITS: AtomicU32 = AtomicU32::new(0);
static WINEVENT_FRAME_FOREGROUND_HWND: AtomicIsize = AtomicIsize::new(0);

fn tracker_hwnd_slot() -> &'static Mutex<isize> {
    ACTIVE_TRACKER_HWND.get_or_init(|| Mutex::new(0))
}

#[inline]
fn tray_hover_watch_cb_slot() -> &'static Mutex<Option<TrayHoverWinEventCallback>> {
    TRAY_HOVER_WATCH_CB.get_or_init(|| Mutex::new(None))
}

/// Arms or clears the real-time tray hover WinEvent preemption fast path inside `win_event_proc`.
///
/// Passing `owner_pid == 0` or `cb.is_none()` disarms the watch so `win_event_proc` short-circuits
/// with a single relaxed/acquire atomic load (zero overhead while not hovering a tray icon).
pub fn set_tray_hover_winevent_watch(
    owner_pid: u32,
    owner_hwnd: isize,
    cb: Option<TrayHoverWinEventCallback>,
) {
    if owner_pid == 0 || cb.is_none() {
        TRAY_HOVER_WATCH_PID.store(0, Ordering::Release);
        TRAY_HOVER_WATCH_OWNER_HWND.store(0, Ordering::Release);
        let mut slot = tray_hover_watch_cb_slot()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *slot = None;
        return;
    }
    {
        let mut slot = tray_hover_watch_cb_slot()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *slot = cb;
    }
    TRAY_HOVER_WATCH_OWNER_HWND.store(owner_hwnd, Ordering::Release);
    TRAY_HOVER_WATCH_PID.store(owner_pid, Ordering::Release);
}

/// Pure predicate deciding whether a root-window WinEvent should wake the tray hover preemption
/// callback.
#[inline]
pub const fn should_dispatch_tray_hover_winevent(
    event: u32,
    watched_pid: u32,
    watched_owner_hwnd: isize,
    pid: u32,
    win_owner_hwnd: isize,
    is_menu_class: bool,
) -> bool {
    if watched_pid == 0 {
        return false;
    }
    match event {
        EVENT_OBJECT_LOCATIONCHANGE => pid == watched_pid,
        EVENT_SYSTEM_MENUPOPUPSTART => true,
        EVENT_OBJECT_SHOW => {
            pid == watched_pid
                || (watched_owner_hwnd != 0 && win_owner_hwnd == watched_owner_hwnd)
                || is_menu_class
        }
        _ => false,
    }
}

fn maybe_dispatch_tray_hover_win_event(event: u32, pid: u32, hwnd: HWND, raw: isize) {
    let watched_pid = TRAY_HOVER_WATCH_PID.load(Ordering::Acquire);
    if watched_pid == 0 {
        return;
    }
    let should_fire = match event {
        EVENT_OBJECT_LOCATIONCHANGE => should_dispatch_tray_hover_winevent(
            event,
            watched_pid,
            0,
            pid,
            0,
            false,
        ),
        EVENT_SYSTEM_MENUPOPUPSTART => true,
        EVENT_OBJECT_SHOW => {
            if pid == watched_pid {
                true
            } else {
                let watched_owner = TRAY_HOVER_WATCH_OWNER_HWND.load(Ordering::Acquire);
                let win_owner = if watched_owner != 0 {
                    unsafe { GetWindow(hwnd, GW_OWNER) }
                        .map(|h| h.0 as isize)
                        .unwrap_or(0)
                } else {
                    0
                };
                let is_menu = if watched_owner != 0 && win_owner == watched_owner {
                    false
                } else {
                    read_window_class(hwnd) == "#32768"
                };
                should_dispatch_tray_hover_winevent(
                    event,
                    watched_pid,
                    watched_owner,
                    pid,
                    win_owner,
                    is_menu,
                )
            }
        }
        _ => false,
    };
    if !should_fire {
        return;
    }
    // Clone the `Arc` under a minimal lock and release immediately before invoking the callback.
    let cb_opt = {
        let slot = tray_hover_watch_cb_slot()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        slot.clone()
    };
    if let Some(cb) = cb_opt {
        cb(event, pid, raw);
    }
}

/// Returns `true` for the focus / minimize-transition WinEvents (`EVENT_SYSTEM_MINIMIZESTART`,
/// `EVENT_SYSTEM_MINIMIZEEND`, `EVENT_SYSTEM_FOREGROUND`) that arrive in rapid same-frame bursts
/// (`< 16 ms`) and must be coalesced into a single evaluation.
#[inline]
pub const fn is_focus_or_minimize_win_event(event: u32) -> bool {
    matches!(
        event,
        EVENT_SYSTEM_MINIMIZESTART | EVENT_SYSTEM_MINIMIZEEND | EVENT_SYSTEM_FOREGROUND
    )
}

#[inline]
const fn frame_event_bit(event: u32) -> u32 {
    match event {
        EVENT_SYSTEM_FOREGROUND => FRAME_BIT_FOREGROUND,
        EVENT_SYSTEM_MINIMIZESTART => FRAME_BIT_MINIMIZE_START,
        EVENT_SYSTEM_MINIMIZEEND => FRAME_BIT_MINIMIZE_END,
        _ => 0,
    }
}

/// Aggregated flags merged inside a single `< 16 ms` WinEvent frame coalescing window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CoalescedWinEventBatch {
    pub foreground: bool,
    pub minimize_start: bool,
    pub minimize_end: bool,
    pub last_foreground_hwnd: isize,
    pub merged_event_count: usize,
}

impl CoalescedWinEventBatch {
    #[inline]
    pub const fn is_empty(&self) -> bool {
        !self.foreground && !self.minimize_start && !self.minimize_end
    }

    #[inline]
    pub const fn has_minimize_transition(&self) -> bool {
        self.minimize_start || self.minimize_end
    }
}

/// Pure single-frame (`< 16 ms`) trailing-edge coalescer merging rapid bursts of
/// `EVENT_SYSTEM_MINIMIZESTART`, `EVENT_SYSTEM_MINIMIZEEND`, and `EVENT_SYSTEM_FOREGROUND` into
/// one state evaluation and callback pass without dropping the final state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WinEventFrameCoalescer {
    window_ms: u64,
    window_start_ms: Option<u64>,
    pending: CoalescedWinEventBatch,
}

impl Default for WinEventFrameCoalescer {
    fn default() -> Self {
        Self::new(u64::from(WINEVENT_FRAME_COALESCE_MS))
    }
}

impl WinEventFrameCoalescer {
    #[inline]
    pub const fn new(window_ms: u64) -> Self {
        Self {
            window_ms,
            window_start_ms: None,
            pending: CoalescedWinEventBatch {
                foreground: false,
                minimize_start: false,
                minimize_end: false,
                last_foreground_hwnd: 0,
                merged_event_count: 0,
            },
        }
    }

    #[inline]
    pub const fn window_ms(&self) -> u64 {
        self.window_ms
    }

    #[inline]
    pub const fn is_timer_armed(&self) -> bool {
        self.window_start_ms.is_some()
    }

    #[inline]
    pub const fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Records a focus/minimize WinEvent arriving at `now_ms`.
    /// Returns `true` on the first event of a new `< window_ms` frame (caller should arm its
    /// `window_ms` trailing timer), and `false` when merged into an already-armed frame window.
    pub fn record_event(&mut self, event: u32, hwnd: isize, now_ms: u64) -> bool {
        let bits = frame_event_bit(event);
        if bits == 0 {
            return false;
        }
        let fg_hwnd = if event == EVENT_SYSTEM_FOREGROUND {
            hwnd
        } else {
            0
        };
        self.record_bits(bits, fg_hwnd, now_ms)
    }

    pub(crate) fn record_bits(&mut self, bits: u32, fg_hwnd: isize, now_ms: u64) -> bool {
        if bits == 0 {
            return false;
        }
        if (bits & FRAME_BIT_FOREGROUND) != 0 {
            self.pending.foreground = true;
            if fg_hwnd != 0 {
                self.pending.last_foreground_hwnd = fg_hwnd;
            }
        }
        if (bits & FRAME_BIT_MINIMIZE_START) != 0 {
            self.pending.minimize_start = true;
        }
        if (bits & FRAME_BIT_MINIMIZE_END) != 0 {
            self.pending.minimize_end = true;
        }
        self.pending.merged_event_count = self.pending.merged_event_count.saturating_add(1);

        if self.window_start_ms.is_none() {
            self.window_start_ms = Some(now_ms);
            true
        } else {
            false
        }
    }

    /// Clock-driven flush: returns `Some(batch)` once `now_ms` has elapsed `>= window_ms` since the
    /// first event of the current batch, resetting the coalescer cleanly for subsequent frames.
    pub fn poll_flush(&mut self, now_ms: u64) -> Option<CoalescedWinEventBatch> {
        let start = self.window_start_ms?;
        if now_ms.saturating_sub(start) < self.window_ms {
            return None;
        }
        self.flush_now()
    }

    /// Immediately flushes the accumulated batch when the OS frame timer (`FRAME_COALESCE_TIMER_ID`)
    /// expires.
    pub fn flush_now(&mut self) -> Option<CoalescedWinEventBatch> {
        self.window_start_ms = None;
        if self.pending.is_empty() {
            None
        } else {
            Some(std::mem::take(&mut self.pending))
        }
    }
}

/// Pure leading + trailing coalescing state machine for high-frequency window geometry
/// notifications (`EVENT_OBJECT_LOCATIONCHANGE`, `EVENT_SYSTEM_MOVESIZEEND`, minimize).
#[derive(Debug, Default)]
struct GeometryCoalescer {
    timer_armed: bool,
    trailing_dirty: bool,
}

impl GeometryCoalescer {
    /// Records an incoming geometry event. Returns `true` on the leading edge when the caller
    /// should invoke `on_geometry_change` immediately and arm `GEOMETRY_TIMER_ID`.
    fn on_event(&mut self) -> bool {
        if !self.timer_armed {
            self.timer_armed = true;
            self.trailing_dirty = false;
            true
        } else {
            self.trailing_dirty = true;
            false
        }
    }

    /// Handles `GEOMETRY_TIMER_ID` expiry after `KillTimer`. Returns `true` when at least one
    /// event arrived while the timer was armed and a trailing callback is required.
    fn on_timer_elapsed(&mut self) -> bool {
        self.timer_armed = false;
        if self.trailing_dirty {
            self.trailing_dirty = false;
            true
        } else {
            false
        }
    }
}

struct TrackerMutableState {
    pinned: Vec<PinnedShortcut>,
    order_tracker: DockOrderTracker,
    flashing_hwnds: HashSet<isize>,
    timer_armed: bool,
    shell_change_timer_armed: bool,
    lifecycle_timer_armed: bool,
    lifecycle_trailing_dirty: bool,
    frame_coalescer: WinEventFrameCoalescer,
    geometry_coalescer: GeometryCoalescer,
    last_geometry_rects: HashMap<isize, (i32, i32, i32, i32)>,
}

static PENDING_GENIE_RECAPTURE_HWND: AtomicIsize = AtomicIsize::new(0);
static WINDOW_MOVESIZE_ACTIVE: AtomicBool = AtomicBool::new(false);
static WINDOW_MOVESIZE_HWND: AtomicIsize = AtomicIsize::new(0);
static CACHED_CURRENT_PID: AtomicU32 = AtomicU32::new(0);
static FOREGROUND_LOCATION_DIRTY: AtomicBool = AtomicBool::new(false);
static EXTERNAL_FOREGROUND_ZORDER_DIRTY: AtomicBool = AtomicBool::new(false);

#[inline]
pub(crate) fn current_process_id_cached() -> u32 {
    let cached = CACHED_CURRENT_PID.load(Ordering::Relaxed);
    if cached != 0 {
        return cached;
    }
    let pid = unsafe { GetCurrentProcessId() };
    CACHED_CURRENT_PID.store(pid, Ordering::Relaxed);
    pid
}

/// Returns `true` when the active foreground window posted an `EVENT_OBJECT_LOCATIONCHANGE`
/// (e.g. `F11` fullscreen toggle) that has not yet been sampled by the main loop's `>= 120 ms`
/// coalesced single-window reader.
#[inline]
pub fn is_foreground_location_dirty() -> bool {
    FOREGROUND_LOCATION_DIRTY.load(Ordering::Acquire)
}

/// Atomically consumes and clears the foreground window location dirty flag.
#[inline]
pub fn take_foreground_location_dirty() -> bool {
    FOREGROUND_LOCATION_DIRTY.swap(false, Ordering::AcqRel)
}

/// Returns and clears whether an external root window triggered `EVENT_SYSTEM_FOREGROUND`,
/// requiring a single lightweight `SWP_NOACTIVATE` Z-order keep-alive on non-fullscreen MenuBars.
#[inline]
pub fn take_external_foreground_zorder_dirty() -> bool {
    EXTERNAL_FOREGROUND_ZORDER_DIRTY.swap(false, Ordering::AcqRel)
}

/// Pure line-1 `WinEventProc` entry predicate rejecting `OBJID_CURSOR`, `OBJID_CARET`, child
/// control rearrangements (`id_child != CHILDID_SELF`), and null/invalid `HWND`s.
#[inline]
pub fn should_accept_winevent_entry(id_object: i32, id_child: i32, hwnd: HWND) -> bool {
    !(id_object != OBJID_WINDOW.0 || id_child != CHILDID_SELF as i32 || hwnd.is_invalid())
}

/// Invokes the live `win_event_proc` callback directly for deterministic unit-test verification
/// of line-1 `OBJID_CURSOR` / `OBJID_CARET` / child-control / invalid-`HWND` short-circuiting.
pub fn dispatch_win_event_for_test(event: u32, hwnd: isize, id_object: i32, id_child: i32) {
    unsafe {
        win_event_proc(
            HWINEVENTHOOK::default(),
            event,
            HWND(hwnd as *mut c_void),
            id_object,
            id_child,
            0,
            0,
        );
    }
}

/// Returns `true` while an external top-level window is in an active `EVENT_SYSTEM_MOVESIZE`
/// drag/resize modal loop (auto-self-heals if the tracked HWND vanished before `MOVESIZEEND`).
pub fn is_window_movesize_active() -> bool {
    if !WINDOW_MOVESIZE_ACTIVE.load(Ordering::Acquire) {
        return false;
    }
    let raw = WINDOW_MOVESIZE_HWND.load(Ordering::Acquire);
    if raw == 0 || !unsafe { IsWindow(Some(HWND(raw as *mut c_void))) }.as_bool() {
        WINDOW_MOVESIZE_ACTIVE.store(false, Ordering::Release);
        WINDOW_MOVESIZE_HWND.store(0, Ordering::Release);
        return false;
    }
    true
}

fn tracked_window_hwnds() -> &'static RwLock<HashSet<isize>> {
    static SET: OnceLock<RwLock<HashSet<isize>>> = OnceLock::new();
    SET.get_or_init(|| RwLock::new(HashSet::new()))
}

#[inline]
fn is_tracked_window_hwnd(raw: isize) -> bool {
    raw != 0
        && tracked_window_hwnds()
            .read()
            .map(|g| g.contains(&raw))
            .unwrap_or(false)
}

/// Takes the most recent top-level `HWND` whose size changed (e.g. maximize/restore/snap) or that
/// completed a user move/resize (`EVENT_SYSTEM_MOVESIZEEND`), returning `0` when none is pending.
pub fn take_pending_genie_recapture_hwnd() -> isize {
    PENDING_GENIE_RECAPTURE_HWND.swap(0, Ordering::AcqRel)
}

#[inline]
fn should_ignore_win_event_window(
    is_visible: bool,
    is_iconic: bool,
    ex_style: u32,
    has_owner: bool,
    require_non_iconic: bool,
) -> bool {
    if !is_visible {
        return true;
    }
    if require_non_iconic && is_iconic {
        return true;
    }
    if (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
        return true;
    }
    if has_owner && (ex_style & WS_EX_APPWINDOW.0) == 0 {
        return true;
    }
    false
}

/// Evaluates an incoming geometry rectangle for `target_raw` against `last_geometry_rects`.
/// Returns `(rect_changed, size_changed)`.
fn record_geometry_rect_change(
    last_rects: &mut HashMap<isize, (i32, i32, i32, i32)>,
    target_raw: isize,
    rect: (i32, i32, i32, i32),
) -> (bool, bool) {
    if let Some((_, &prev)) = last_rects.get_key_value(&target_raw) {
        if prev == rect {
            return (false, false);
        }
        let prev_w = prev.2 - prev.0;
        let prev_h = prev.3 - prev.1;
        let next_w = rect.2 - rect.0;
        let next_h = rect.3 - rect.1;
        last_rects.insert(target_raw, rect);
        (true, prev_w != next_w || prev_h != next_h)
    } else {
        if last_rects.len() >= 256 {
            last_rects.retain(|&h, _| unsafe { IsWindow(Some(HWND(h as *mut c_void))) }.as_bool());
        }
        last_rects.insert(target_raw, rect);
        (true, true)
    }
}

struct TrackerWindowState {
    wm_shellhook: u32,
    snapshot: Arc<RwLock<DockSnapshot>>,
    on_change: Option<ChangeCallback>,
    on_geometry_change: Option<GeometryCallback>,
    on_shell_change: Option<ShellChangeCallback>,
    on_flash: Option<FlashCallback>,
    refresh_pending: Arc<AtomicBool>,
    inner: RefCell<TrackerMutableState>,
}

unsafe fn store_tracker_state(hwnd: HWND, state: Rc<TrackerWindowState>) {
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Rc::into_raw(state) as isize);
    }
}

unsafe fn borrow_tracker_state(hwnd: HWND) -> Option<Rc<TrackerWindowState>> {
    if hwnd.0.is_null() {
        return None;
    }
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const TrackerWindowState };
    if ptr.is_null() {
        return None;
    }
    unsafe {
        Rc::increment_strong_count(ptr);
        Some(Rc::from_raw(ptr))
    }
}

unsafe fn take_tracker_state(hwnd: HWND) -> Option<Rc<TrackerWindowState>> {
    if hwnd.0.is_null() {
        return None;
    }
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const TrackerWindowState };
    if ptr.is_null() {
        return None;
    }
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        Some(Rc::from_raw(ptr))
    }
}

fn invoke_tracker_callback<F: FnOnce()>(f: F) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
}

/// Live background tracker that listens to Win32 `SHELLHOOK` (`RegisterShellHookWindow`),
/// `SHChangeNotifyRegister` (live Recycle Bin / shell namespace updates), and `SetWinEventHook`
/// (`EVENT_SYSTEM_FOREGROUND`, `EVENT_OBJECT_CREATE`/`DESTROY`/`SHOW`/`HIDE`,
/// `EVENT_OBJECT_NAMECHANGE`, `EVENT_OBJECT_CLOAKED`/`UNCLOAKED`, `EVENT_SYSTEM_MOVESIZEEND`,
/// `EVENT_SYSTEM_MINIMIZESTART`/`END`, `EVENT_OBJECT_LOCATIONCHANGE`) and maintains an up-to-date
/// [`DockSnapshot`].
pub struct WindowTracker {
    hwnd: isize,
    snapshot: Arc<RwLock<DockSnapshot>>,
    refresh_pending: Arc<AtomicBool>,
    join_handle: Option<JoinHandle<()>>,
}

impl WindowTracker {
    /// Starts the background Shell Hook + WinEvent tracker thread.
    pub fn start() -> Result<Self> {
        Self::start_internal(None, None, None, None)
    }

    /// Starts the background tracker thread and invokes `on_change` whenever the
    /// live window list or foreground app changes.
    pub fn start_with_callback<F>(on_change: F) -> Result<Self>
    where
        F: Fn(&DockSnapshot) + Send + Sync + 'static,
    {
        Self::start_internal(Some(Arc::new(on_change)), None, None, None)
    }

    /// Starts the background tracker thread with both a snapshot change callback (`on_change`)
    /// and a lightweight leading+trailing coalesced geometry callback (`on_geometry_change`)
    /// invoked when external top-level windows move, resize, maximize, restore, or minimize.
    pub fn start_with_callbacks<F, G>(on_change: F, on_geometry_change: G) -> Result<Self>
    where
        F: Fn(&DockSnapshot) + Send + Sync + 'static,
        G: Fn() + Send + Sync + 'static,
    {
        Self::start_internal(
            Some(Arc::new(on_change)),
            Some(Arc::new(on_geometry_change)),
            None,
            None,
        )
    }

    /// Starts the background tracker thread with snapshot (`on_change`), geometry
    /// (`on_geometry_change`), and real-time shell namespace / Recycle Bin (`on_shell_change`)
    /// callbacks.
    pub fn start_with_all_callbacks<F, G, H>(
        on_change: F,
        on_geometry_change: G,
        on_shell_change: H,
    ) -> Result<Self>
    where
        F: Fn(&DockSnapshot) + Send + Sync + 'static,
        G: Fn() + Send + Sync + 'static,
        H: Fn() + Send + Sync + 'static,
    {
        Self::start_internal(
            Some(Arc::new(on_change)),
            Some(Arc::new(on_geometry_change)),
            Some(Arc::new(on_shell_change)),
            None,
        )
    }

    /// Starts the background tracker thread with snapshot (`on_change`), geometry
    /// (`on_geometry_change`), shell namespace (`on_shell_change`), and exact `HSHELL_FLASH`
    /// (`0x8006`) attention alert (`on_flash`) callbacks.
    pub fn start_with_all_callbacks_and_flash<F, G, H, K>(
        on_change: F,
        on_geometry_change: G,
        on_shell_change: H,
        on_flash: K,
    ) -> Result<Self>
    where
        F: Fn(&DockSnapshot) + Send + Sync + 'static,
        G: Fn() + Send + Sync + 'static,
        H: Fn() + Send + Sync + 'static,
        K: Fn(&WindowFlashEvent) + Send + Sync + 'static,
    {
        Self::start_internal(
            Some(Arc::new(on_change)),
            Some(Arc::new(on_geometry_change)),
            Some(Arc::new(on_shell_change)),
            Some(Arc::new(on_flash)),
        )
    }

    fn start_internal(
        on_change: Option<ChangeCallback>,
        on_geometry_change: Option<GeometryCallback>,
        on_shell_change: Option<ShellChangeCallback>,
        on_flash: Option<FlashCallback>,
    ) -> Result<Self> {
        let snapshot = Arc::new(RwLock::new(DockSnapshot::default()));
        let snap_clone = Arc::clone(&snapshot);
        let refresh_pending = Arc::new(AtomicBool::new(false));
        let refresh_clone = Arc::clone(&refresh_pending);
        let (tx, rx) = mpsc::sync_channel::<Result<isize>>(1);

        let join_handle = thread::Builder::new()
            .name("shell-win32-window-tracker".into())
            .spawn(move || {
                run_tracker_thread(
                    snap_clone,
                    on_change,
                    on_geometry_change,
                    on_shell_change,
                    on_flash,
                    refresh_clone,
                    tx,
                );
            })
            .map_err(|e| ShellWin32Error::InvalidState(format!("spawn tracker thread: {e}")))?;

        match rx.recv() {
            Ok(Ok(hwnd)) => Ok(Self {
                hwnd,
                snapshot,
                refresh_pending,
                join_handle: Some(join_handle),
            }),
            Ok(Err(err)) => {
                let _ = join_handle.join();
                Err(err)
            }
            Err(_) => {
                let _ = join_handle.join();
                Err(ShellWin32Error::InvalidState(
                    "window tracker thread terminated during startup".into(),
                ))
            }
        }
    }

    /// Returns a cloned snapshot of the current Dock entries and foreground app.
    pub fn snapshot(&self) -> DockSnapshot {
        self.snapshot
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Returns the current foreground app info.
    pub fn foreground(&self) -> ForegroundInfo {
        self.snapshot
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .foreground
            .clone()
    }

    /// Triggers an immediate asynchronous rescan on the tracker thread (including
    /// reloading pinned shortcuts if `reload_pinned` is true, coalesced when already pending).
    pub fn refresh_now(&self, reload_pinned: bool) {
        if self.hwnd != 0
            && (reload_pinned
                || self
                    .refresh_pending
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok())
        {
            let posted = unsafe {
                PostMessageW(
                    Some(HWND(self.hwnd as *mut c_void)),
                    WM_TRACKER_REFRESH,
                    WPARAM(usize::from(reload_pinned)),
                    LPARAM(0),
                )
            };
            if posted.is_err() {
                self.refresh_pending.store(false, Ordering::Release);
            }
        }
    }
}

impl Drop for WindowTracker {
    fn drop(&mut self) {
        if self.hwnd != 0 {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(self.hwnd as *mut c_void)),
                    WM_CLOSE,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
        if let Some(handle) = self.join_handle.take() {
            let _ = handle.join();
        }
    }
}

fn register_recycle_bin_shell_notify(hwnd: HWND) -> u32 {
    let bitbucket_pidl_raw: *mut ITEMIDLIST =
        unsafe { SHGetSpecialFolderLocation(Some(hwnd), CSIDL_BITBUCKET as i32) }
            .unwrap_or(std::ptr::null_mut());
    let Some(bitbucket_pidl) = OwnedCoTaskMemPtr::from_raw(bitbucket_pidl_raw) else {
        return 0;
    };

    // Scope strictly to `CSIDL_BITBUCKET` (`fRecursive = FALSE`) with `SHCNRF_ShellLevel` and
    // Recycle Bin item/image events only — never `pidl = NULL`, `SHCNRF_InterruptLevel`, or
    // `SHCNE_ALLEVENTS`, which spawn ~120 directory-watcher threadpool handles and self-trigger on
    // every `%TEMP%` / `%APPDATA%` write.
    let entry = SHChangeNotifyEntry {
        pidl: bitbucket_pidl.0,
        fRecursive: BOOL(0),
    };
    let events = (SHCNE_UPDATEIMAGE
        | SHCNE_UPDATEITEM
        | SHCNE_UPDATEDIR
        | SHCNE_ATTRIBUTES
        | SHCNE_FREESPACE
        | SHCNE_CREATE
        | SHCNE_DELETE
        | SHCNE_MKDIR
        | SHCNE_RMDIR
        | SHCNE_RENAMEITEM
        | SHCNE_RENAMEFOLDER)
        .0 as i32;
    unsafe {
        SHChangeNotifyRegister(
            hwnd,
            SHCNRF_ShellLevel | SHCNRF_NewDelivery,
            events,
            WM_TRACKER_SHELL_CHANGE,
            1,
            &entry,
        )
    }
}

/// Zero-`OpenProcess` fast scan collecting the live set of taskbar-eligible top-level `HWND`s
/// so `needs_liveness_rescan` catches both newly opened and closed elevated (`High IL`) or
/// DWM-cloaked windows within `<= 250ms` even when UIPI blocks `SetWinEventHook`.
fn collect_live_taskbar_hwnd_set() -> HashSet<isize> {
    struct Ctx {
        self_pid: u32,
        out: HashSet<isize>,
    }

    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut Ctx) };
        if hwnd.0.is_null() {
            return BOOL(1);
        }
        let raw = hwnd.0 as isize;
        let is_visible = unsafe { IsWindowVisible(hwnd) }.as_bool();
        let app_hidden = crate::dock_click::is_hwnd_app_hidden(raw);
        if !is_visible && !app_hidden {
            return BOOL(1);
        }
        let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
        let has_owner = unsafe { GetWindow(hwnd, GW_OWNER) }
            .map(|h| !h.0.is_null())
            .unwrap_or(false);
        let cloaked = read_dwm_cloaked(hwnd);
        if cloaked != 0 {
            return BOOL(1);
        }
        let mut pid: u32 = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        if pid == 0 || pid == ctx.self_pid {
            return BOOL(1);
        }
        let class_name = read_window_class(hwnd);
        let filter = WindowFilterInput {
            is_visible: true,
            has_owner,
            ex_style,
            cloaked,
            is_own_process: false,
            class_name: &class_name,
        };
        if is_taskbar_eligible_window(&filter) {
            ctx.out.insert(raw);
        }
        BOOL(1)
    }

    let mut ctx = Ctx {
        self_pid: unsafe { GetCurrentProcessId() },
        out: HashSet::with_capacity(32),
    };
    unsafe {
        let _ = EnumWindows(Some(enum_cb), LPARAM(&mut ctx as *mut Ctx as isize));
    }
    ctx.out
}

fn needs_liveness_rescan(snapshot: &RwLock<DockSnapshot>) -> bool {
    if crate::dock_click::prune_dead_app_hidden_hwnds() > 0 {
        return true;
    }
    let Ok(guard) = snapshot.read() else {
        return false;
    };
    let mut tracked_count = 0usize;
    for app in &guard.apps {
        for win in &app.windows {
            if win.hwnd == 0 {
                continue;
            }
            tracked_count += 1;
            let h = HWND(win.hwnd as *mut c_void);
            let is_vis = unsafe { IsWindowVisible(h) }.as_bool();
            let app_hidden = crate::dock_click::is_hwnd_app_hidden(win.hwnd);
            if !unsafe { IsWindow(Some(h)) }.as_bool()
                || (!is_vis && !app_hidden)
                || unsafe { IsIconic(h) }.as_bool() != win.is_minimized
                || read_dwm_cloaked(h) != 0
            {
                return true;
            }
        }
    }

    let live_set = collect_live_taskbar_hwnd_set();
    if live_set.len() != tracked_count {
        return true;
    }
    for app in &guard.apps {
        for win in &app.windows {
            if win.hwnd != 0 && !live_set.contains(&win.hwnd) {
                return true;
            }
        }
    }

    let fg_raw = unsafe { GetForegroundWindow() };
    if !fg_raw.0.is_null() && crate::explorer_guard::is_own_process_hwnd(fg_raw) {
        // While our own shell overlay (Popover / MenuBar / Spotlight / Dock) momentarily holds
        // Win32 focus, keep the tracked external foreground app unless it became ineligible.
        return guard.foreground.hwnd != 0
            && !is_manageable_foreground_window(guard.foreground.hwnd);
    }
    let live_fg = if fg_raw.0.is_null() {
        0
    } else {
        let root = unsafe { GetAncestor(fg_raw, GA_ROOT) };
        let target = if root.0.is_null() { fg_raw } else { root };
        let target_raw = target.0 as isize;
        if is_manageable_foreground_window(target_raw) {
            target_raw
        } else {
            0
        }
    };
    live_fg != guard.foreground.hwnd
}

fn run_tracker_thread(
    snapshot: Arc<RwLock<DockSnapshot>>,
    on_change: Option<ChangeCallback>,
    on_geometry_change: Option<GeometryCallback>,
    on_shell_change: Option<ShellChangeCallback>,
    on_flash: Option<FlashCallback>,
    refresh_pending: Arc<AtomicBool>,
    tx: mpsc::SyncSender<Result<isize>>,
) {
    let _com = ComGuard::init_sta();
    let class_name = w!("RuneMacShellWindowTracker");
    let hinstance = unsafe { GetModuleHandleW(None).unwrap_or_default() };

    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(tracker_wnd_proc),
        hInstance: hinstance.into(),
        lpszClassName: class_name,
        ..Default::default()
    };
    unsafe {
        let _ = RegisterClassExW(&wc);
    }

    // Must be a real top-level hidden window (not HWND_MESSAGE) for RegisterShellHookWindow.
    let hwnd = match unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name,
            w!("RuneMacShellWindowTrackerHost"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
    } {
        Ok(h) if !h.0.is_null() => h,
        Ok(_) => {
            let _ = tx.send(Err(ShellWin32Error::InvalidState(
                "CreateWindowExW returned null HWND".into(),
            )));
            return;
        }
        Err(e) => {
            let _ = tx.send(Err(ShellWin32Error::win32("CreateWindowExW(Tracker)", e)));
            return;
        }
    };

    let wm_shellhook = unsafe { RegisterWindowMessageW(w!("SHELLHOOK")) };
    let shell_hook_registered = unsafe { RegisterShellHookWindow(hwnd) }.as_bool();
    let want_shell_notify = on_shell_change.is_some();

    let pinned = crate::dock_store::PinStore::load_or_seed().pins().to_vec();
    WINEVENT_DEBOUNCE_PENDING.store(false, Ordering::Release);
    WINEVENT_LIFECYCLE_PENDING.store(false, Ordering::Release);
    WINEVENT_GEOMETRY_PENDING.store(false, Ordering::Release);
    WINEVENT_FRAME_PENDING.store(false, Ordering::Release);
    WINEVENT_FRAME_EVENT_BITS.store(0, Ordering::Release);
    WINEVENT_FRAME_FOREGROUND_HWND.store(0, Ordering::Release);
    FOREGROUND_LOCATION_DIRTY.store(false, Ordering::Release);
    EXTERNAL_FOREGROUND_ZORDER_DIRTY.store(false, Ordering::Release);
    let state = Rc::new(TrackerWindowState {
        wm_shellhook,
        snapshot,
        on_change,
        on_geometry_change,
        on_shell_change,
        on_flash,
        refresh_pending,
        inner: RefCell::new(TrackerMutableState {
            pinned,
            order_tracker: DockOrderTracker::new(),
            flashing_hwnds: HashSet::new(),
            timer_armed: false,
            shell_change_timer_armed: false,
            lifecycle_timer_armed: false,
            lifecycle_trailing_dirty: false,
            frame_coalescer: WinEventFrameCoalescer::default(),
            geometry_coalescer: GeometryCoalescer::default(),
            last_geometry_rects: HashMap::new(),
        }),
    });
    unsafe {
        store_tracker_state(hwnd, Rc::clone(&state));
    }

    let shell_notify_id = if want_shell_notify {
        register_recycle_bin_shell_notify(hwnd)
    } else {
        0
    };

    let raw_hwnd = hwnd.0 as isize;
    {
        WINDOW_MOVESIZE_ACTIVE.store(false, Ordering::Release);
        WINDOW_MOVESIZE_HWND.store(0, Ordering::Release);
        let mut slot = tracker_hwnd_slot().lock().unwrap_or_else(|e| e.into_inner());
        *slot = raw_hwnd;
    }

    let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
    let hook_fg = unsafe {
        SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(win_event_proc),
            0,
            0,
            flags,
        )
    };
    let hook_show_hide = unsafe {
        SetWinEventHook(
            EVENT_OBJECT_CREATE,
            EVENT_OBJECT_HIDE,
            None,
            Some(win_event_proc),
            0,
            0,
            flags,
        )
    };
    let hook_name = unsafe {
        SetWinEventHook(
            EVENT_OBJECT_NAMECHANGE,
            EVENT_OBJECT_NAMECHANGE,
            None,
            Some(win_event_proc),
            0,
            0,
            flags,
        )
    };
    let hook_cloak = unsafe {
        SetWinEventHook(
            EVENT_OBJECT_CLOAKED,
            EVENT_OBJECT_UNCLOAKED,
            None,
            Some(win_event_proc),
            0,
            0,
            flags,
        )
    };
    let hook_movesize = unsafe {
        SetWinEventHook(
            EVENT_SYSTEM_MOVESIZESTART,
            EVENT_SYSTEM_MOVESIZEEND,
            None,
            Some(win_event_proc),
            0,
            0,
            flags,
        )
    };
    let hook_minimize = unsafe {
        SetWinEventHook(
            EVENT_SYSTEM_MINIMIZESTART,
            EVENT_SYSTEM_MINIMIZEEND,
            None,
            Some(win_event_proc),
            0,
            0,
            flags,
        )
    };
    let hook_location = unsafe {
        SetWinEventHook(
            EVENT_OBJECT_LOCATIONCHANGE,
            EVENT_OBJECT_LOCATIONCHANGE,
            None,
            Some(win_event_proc),
            0,
            0,
            flags,
        )
    };
    let hook_menu_popup = unsafe {
        SetWinEventHook(
            EVENT_SYSTEM_MENUPOPUPSTART,
            EVENT_SYSTEM_MENUPOPUPSTART,
            None,
            Some(win_event_proc),
            0,
            0,
            flags,
        )
    };

    // Perform initial synchronous scan before signalling readiness, then drop the local strong
    // count so `GWLP_USERDATA` holds the sole steady-state `Rc<TrackerWindowState>`.
    recompute_snapshot(&state, false);
    drop(state);
    let _ = tx.send(Ok(raw_hwnd));

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    // Cleanup hooks, timers, and shell registrations BEFORE destroying `hwnd` so
    // `DeregisterShellHookWindow(hwnd)` and `GetWindowLongPtrW(hwnd, GWLP_USERDATA)` operate on a
    // live window handle and `Rc<TrackerWindowState>` is deterministically freed.
    unsafe {
        if !hook_fg.0.is_null() {
            let _ = UnhookWinEvent(hook_fg);
        }
        if !hook_show_hide.0.is_null() {
            let _ = UnhookWinEvent(hook_show_hide);
        }
        if !hook_name.0.is_null() {
            let _ = UnhookWinEvent(hook_name);
        }
        if !hook_cloak.0.is_null() {
            let _ = UnhookWinEvent(hook_cloak);
        }
        if !hook_movesize.0.is_null() {
            let _ = UnhookWinEvent(hook_movesize);
        }
        if !hook_minimize.0.is_null() {
            let _ = UnhookWinEvent(hook_minimize);
        }
        if !hook_location.0.is_null() {
            let _ = UnhookWinEvent(hook_location);
        }
        if !hook_menu_popup.0.is_null() {
            let _ = UnhookWinEvent(hook_menu_popup);
        }
        let _ = KillTimer(Some(hwnd), LIFECYCLE_SETTLE_TIMER_ID);
        let _ = KillTimer(Some(hwnd), FRAME_COALESCE_TIMER_ID);
        let _ = KillTimer(Some(hwnd), SHELL_CHANGE_FOLLOWUP_TIMER_ID);
        let _ = KillTimer(Some(hwnd), REFRESH_TIMER_ID);
        let _ = KillTimer(Some(hwnd), LIFECYCLE_TIMER_ID);
        let _ = KillTimer(Some(hwnd), GEOMETRY_TIMER_ID);
        let _ = KillTimer(Some(hwnd), SHELL_CHANGE_TIMER_ID);
        if shell_notify_id != 0 {
            let _ = SHChangeNotifyDeregister(shell_notify_id);
        }
        if shell_hook_registered {
            let _ = DeregisterShellHookWindow(hwnd);
        }
    }
    {
        WINDOW_MOVESIZE_ACTIVE.store(false, Ordering::Release);
        WINDOW_MOVESIZE_HWND.store(0, Ordering::Release);
        let mut slot = tracker_hwnd_slot().lock().unwrap_or_else(|e| e.into_inner());
        if *slot == raw_hwnd {
            *slot = 0;
        }
    }
    unsafe {
        if IsWindow(Some(hwnd)).as_bool() {
            let reclaimed = take_tracker_state(hwnd);
            let _ = DestroyWindow(hwnd);
            drop(reclaimed);
        }
    }
    release_thread_audio_endpoint();
    crate::tray::release_thread_tray_uia();
}

#[inline]
fn is_lifecycle_win_event(event: u32) -> bool {
    matches!(
        event,
        EVENT_SYSTEM_FOREGROUND
            | EVENT_OBJECT_DESTROY
            | EVENT_OBJECT_SHOW
            | EVENT_OBJECT_HIDE
            | EVENT_OBJECT_CLOAKED
            | EVENT_OBJECT_UNCLOAKED
    )
}

#[inline]
fn is_geometry_win_event(event: u32) -> bool {
    matches!(
        event,
        EVENT_OBJECT_LOCATIONCHANGE
            | EVENT_SYSTEM_MOVESIZEEND
            | EVENT_SYSTEM_MINIMIZESTART
            | EVENT_SYSTEM_MINIMIZEEND
    )
}

fn post_geometry_event(event: u32, hwnd: HWND) {
    if WINEVENT_GEOMETRY_PENDING
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    let target_raw = *tracker_hwnd_slot().lock().unwrap_or_else(|e| e.into_inner());
    if target_raw != 0 {
        let posted = unsafe {
            PostMessageW(
                Some(HWND(target_raw as *mut c_void)),
                WM_TRACKER_GEOMETRY,
                WPARAM(event as usize),
                LPARAM(hwnd.0 as isize),
            )
        };
        if posted.is_err() {
            WINEVENT_GEOMETRY_PENDING.store(false, Ordering::Release);
        }
    } else {
        WINEVENT_GEOMETRY_PENDING.store(false, Ordering::Release);
    }
}

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    if id_object != OBJID_WINDOW.0 || id_child != CHILDID_SELF as i32 || hwnd.is_invalid() {
        return;
    }
    let raw = hwnd.0 as isize;
    let mut pid: u32 = 0;
    unsafe {
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid == current_process_id_cached() {
        return;
    }
    let tracked_teardown =
        (event == EVENT_OBJECT_DESTROY || event == EVENT_OBJECT_HIDE) && is_tracked_window_hwnd(raw);
    if !tracked_teardown && (pid == 0 || unsafe { GetAncestor(hwnd, GA_ROOT) } != hwnd) {
        return;
    }

    // Zero-lock atomic fast check for real-time tray hover custom flyout / popup menu preemption.
    maybe_dispatch_tray_hover_win_event(event, pid, hwnd, raw);
    // Click-triggered MenuBar alignment (armed for 350 ms after a tray click): a single atomic
    // load while inactive; moves the owner's freshly shown `#32768` menu / popup below the
    // MenuBar strictly once per HWND (zero-loop).
    if event == EVENT_SYSTEM_MENUPOPUPSTART || event == EVENT_OBJECT_SHOW {
        crate::tray::on_tray_menu_align_win_event(event, pid, hwnd);
    }
    if event == EVENT_SYSTEM_MENUPOPUPSTART {
        return;
    }

    if event == EVENT_SYSTEM_MOVESIZESTART {
        WINDOW_MOVESIZE_HWND.store(raw, Ordering::Release);
        WINDOW_MOVESIZE_ACTIVE.store(true, Ordering::Release);
        return;
    }
    if event == EVENT_SYSTEM_MOVESIZEEND
        || ((event == EVENT_OBJECT_DESTROY || event == EVENT_OBJECT_HIDE)
            && raw == WINDOW_MOVESIZE_HWND.load(Ordering::Acquire))
    {
        WINDOW_MOVESIZE_ACTIVE.store(false, Ordering::Release);
        WINDOW_MOVESIZE_HWND.store(0, Ordering::Release);
    }

    // Strict zero-`EnumWindows` / zero-`DwmGetWindowAttribute` rule on `EVENT_OBJECT_LOCATIONCHANGE`:
    // only mark an `AtomicBool` dirty flag when the active foreground window itself changes rect
    // (e.g. `F11` fullscreen toggle), sampled on the main loop with `>= 120 ms` cooldown.
    if event == EVENT_OBJECT_LOCATIONCHANGE {
        if hwnd == unsafe { GetForegroundWindow() } {
            FOREGROUND_LOCATION_DIRTY.store(true, Ordering::Release);
        }
        return;
    }

    if event == EVENT_SYSTEM_FOREGROUND {
        EXTERNAL_FOREGROUND_ZORDER_DIRTY.store(true, Ordering::Release);
    }

    if is_focus_or_minimize_win_event(event) {
        if event == EVENT_SYSTEM_FOREGROUND && raw != 0 {
            WINEVENT_FRAME_FOREGROUND_HWND.store(raw, Ordering::Release);
        }
        WINEVENT_FRAME_EVENT_BITS.fetch_or(frame_event_bit(event), Ordering::AcqRel);
        if WINEVENT_FRAME_PENDING
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            let target_raw = *tracker_hwnd_slot().lock().unwrap_or_else(|e| e.into_inner());
            if target_raw != 0 {
                let posted = unsafe {
                    PostMessageW(
                        Some(HWND(target_raw as *mut c_void)),
                        WM_TRACKER_WINEVENT,
                        WPARAM(event as usize),
                        LPARAM(raw),
                    )
                };
                if posted.is_err() {
                    WINEVENT_FRAME_PENDING.store(false, Ordering::Release);
                }
            } else {
                WINEVENT_FRAME_PENDING.store(false, Ordering::Release);
            }
        }
        return;
    }

    match event {
        EVENT_OBJECT_CREATE | EVENT_OBJECT_SHOW | EVENT_OBJECT_CLOAKED | EVENT_OBJECT_UNCLOAKED => {
            if event == EVENT_OBJECT_CREATE && !unsafe { IsWindowVisible(hwnd) }.as_bool() {
                return;
            }
            let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
            let has_owner = unsafe { GetWindow(hwnd, GW_OWNER) }
                .map(|h| !h.0.is_null())
                .unwrap_or(false);
            if should_ignore_win_event_window(true, false, ex_style, has_owner, false) {
                return;
            }
            let class_name = read_window_class(hwnd);
            if is_shell_desktop_or_taskbar_class(&class_name) {
                return;
            }
        }
        EVENT_OBJECT_HIDE | EVENT_OBJECT_DESTROY => {
            if !is_tracked_window_hwnd(raw) {
                return;
            }
        }
        EVENT_OBJECT_NAMECHANGE if !is_tracked_window_hwnd(raw) => {
            let is_visible = unsafe { IsWindowVisible(hwnd) }.as_bool();
            let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
            let has_owner = unsafe { GetWindow(hwnd, GW_OWNER) }
                .map(|h| !h.0.is_null())
                .unwrap_or(false);
            if should_ignore_win_event_window(is_visible, false, ex_style, has_owner, false)
                || unsafe { GetForegroundWindow() } != hwnd
            {
                return;
            }
        }
        _ => {}
    }
    let latch = if is_lifecycle_win_event(event) {
        &WINEVENT_LIFECYCLE_PENDING
    } else {
        &WINEVENT_DEBOUNCE_PENDING
    };
    if latch
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        if is_geometry_win_event(event) {
            post_geometry_event(event, hwnd);
        }
        return;
    }
    let target_raw = *tracker_hwnd_slot().lock().unwrap_or_else(|e| e.into_inner());
    if target_raw != 0 {
        let posted = unsafe {
            PostMessageW(
                Some(HWND(target_raw as *mut c_void)),
                WM_TRACKER_WINEVENT,
                WPARAM(event as usize),
                LPARAM(raw),
            )
        };
        if posted.is_err() {
            latch.store(false, Ordering::Release);
            if is_geometry_win_event(event) {
                post_geometry_event(event, hwnd);
            }
        }
    } else {
        latch.store(false, Ordering::Release);
    }
}

unsafe fn trigger_fast_lifecycle_sync(hwnd: HWND, state: &TrackerWindowState) {
    let run_leading = {
        let mut inner = state.inner.borrow_mut();
        if !inner.lifecycle_timer_armed {
            inner.lifecycle_timer_armed = true;
            inner.lifecycle_trailing_dirty = false;
            true
        } else {
            inner.lifecycle_trailing_dirty = true;
            false
        }
    };
    if run_leading {
        recompute_snapshot(state, true);
        if !unsafe { IsWindow(Some(hwnd)) }.as_bool()
            || unsafe { SetTimer(Some(hwnd), LIFECYCLE_TIMER_ID, LIFECYCLE_COALESCE_MS, None) } == 0
        {
            state.inner.borrow_mut().lifecycle_timer_armed = false;
        }
    }
    // Schedule a one-shot 65ms post-lifecycle settle check so apps that finish `SW_HIDE` /
    // teardown tens of milliseconds after an initial close/minimize click sync immediately.
    if unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        unsafe {
            let _ = SetTimer(
                Some(hwnd),
                LIFECYCLE_SETTLE_TIMER_ID,
                LIFECYCLE_SETTLE_MS,
                None,
            );
        }
    }
}

unsafe fn trigger_geometry_change(hwnd: HWND, state: &TrackerWindowState) {
    let Some(ref cb) = state.on_geometry_change else {
        return;
    };
    let fire_leading = state.inner.borrow_mut().geometry_coalescer.on_event();
    if fire_leading {
        invoke_tracker_callback(|| cb());
        if !unsafe { IsWindow(Some(hwnd)) }.as_bool()
            || unsafe { SetTimer(Some(hwnd), GEOMETRY_TIMER_ID, GEOMETRY_COALESCE_MS, None) } == 0
        {
            state.inner.borrow_mut().geometry_coalescer.timer_armed = false;
        }
    }
}

unsafe fn schedule_debounced_refresh(hwnd: HWND, state: &TrackerWindowState) {
    let should_arm = {
        let mut inner = state.inner.borrow_mut();
        if !inner.timer_armed {
            inner.timer_armed = true;
            true
        } else {
            false
        }
    };
    if should_arm
        && (!unsafe { IsWindow(Some(hwnd)) }.as_bool()
            || unsafe { SetTimer(Some(hwnd), REFRESH_TIMER_ID, REFRESH_DEBOUNCE_MS, None) } == 0)
    {
        state.inner.borrow_mut().timer_armed = false;
    }
}

fn recompute_snapshot(state: &TrackerWindowState, notify: bool) {
    let running = enumerate_taskbar_windows();
    let raw_fg = unsafe { GetForegroundWindow() };
    let mut foreground = get_foreground_info();
    if foreground.hwnd == 0
        && !raw_fg.0.is_null()
        && crate::explorer_guard::is_own_process_hwnd(raw_fg)
        && let Ok(prev) = state.snapshot.read()
        && prev.foreground.hwnd != 0
        && is_manageable_foreground_window(prev.foreground.hwnd)
    {
        // Preserve the previously focused external app while our own MenuBar / Popover /
        // Spotlight window momentarily holds focus, so `Window` menu items stay bound to it.
        foreground = prev.foreground.clone();
    }

    let apps = {
        let mut inner = state.inner.borrow_mut();
        // Prune closed HWNDs from flashing set.
        inner
            .flashing_hwnds
            .retain(|&raw| running.iter().any(|w| w.hwnd == raw));
        if foreground.hwnd != 0 {
            inner.flashing_hwnds.remove(&foreground.hwnd);
        }

        let TrackerMutableState {
            ref pinned,
            ref mut order_tracker,
            ref flashing_hwnds,
            ..
        } = *inner;
        order_tracker.merge(pinned, &running, foreground.hwnd, flashing_hwnds)
    };

    let updated = {
        if let Ok(mut tracked) = tracked_window_hwnds().write() {
            tracked.clear();
            for app in &apps {
                for w in &app.windows {
                    if w.hwnd != 0 {
                        tracked.insert(w.hwnd);
                    }
                }
            }
            if foreground.hwnd != 0 {
                tracked.insert(foreground.hwnd);
            }
        }
        let mut guard = state.snapshot.write().unwrap_or_else(|e| e.into_inner());
        let changed = guard.apps != apps || guard.foreground != foreground;
        if changed || guard.revision == 0 {
            guard.apps = apps;
            guard.foreground = foreground;
            guard.revision = guard.revision.saturating_add(1);
            Some(guard.clone())
        } else {
            None
        }
    };

    if notify
        && let (Some(snap), Some(cb)) = (updated, state.on_change.as_ref())
    {
        invoke_tracker_callback(|| cb(&snap));
    }
}

unsafe extern "system" fn tracker_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCDESTROY {
        let _ = unsafe { take_tracker_state(hwnd) };
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    if let Some(state) = unsafe { borrow_tracker_state(hwnd) }
        && msg == state.wm_shellhook
        && state.wm_shellhook != 0
    {
        let code = wparam.0 as u32;
        let target_hwnd = lparam.0;
        match code {
            HSHELL_FLASH => {
                if target_hwnd != 0 {
                    let live_fg = unsafe { GetForegroundWindow() }.0 as isize;
                    if live_fg != target_hwnd {
                        state.inner.borrow_mut().flashing_hwnds.insert(target_hwnd);
                        let mut flash_event = {
                            let guard = state.snapshot.read().unwrap_or_else(|e| e.into_inner());
                            resolve_flash_event_for_snapshot(&guard, target_hwnd)
                        };
                        if let Some(ref ev) = flash_event
                            && ev.app_id.is_none()
                        {
                            recompute_snapshot(&state, true);
                            let guard = state.snapshot.read().unwrap_or_else(|e| e.into_inner());
                            flash_event = resolve_flash_event_for_snapshot(&guard, target_hwnd);
                        }
                        if let (Some(ev), Some(cb)) = (flash_event, state.on_flash.as_ref()) {
                            invoke_tracker_callback(|| cb(&ev));
                        }
                    }
                }
                unsafe { schedule_debounced_refresh(hwnd, &state) };
            }
            HSHELL_WINDOWACTIVATED | HSHELL_RUDEAPPACTIVATED => {
                if target_hwnd != 0 {
                    state.inner.borrow_mut().flashing_hwnds.remove(&target_hwnd);
                }
                unsafe { trigger_fast_lifecycle_sync(hwnd, &state) };
            }
            HSHELL_WINDOWCREATED | HSHELL_WINDOWDESTROYED => {
                if code == HSHELL_WINDOWDESTROYED && target_hwnd != 0 {
                    state.inner.borrow_mut().flashing_hwnds.remove(&target_hwnd);
                }
                unsafe { trigger_fast_lifecycle_sync(hwnd, &state) };
            }
            HSHELL_REDRAW => {
                unsafe { schedule_debounced_refresh(hwnd, &state) };
            }
            _ => {}
        }
        return LRESULT(0);
    }

    match msg {
        WM_TRACKER_GEOMETRY => {
            WINEVENT_GEOMETRY_PENDING.store(false, Ordering::Release);
            let event = wparam.0 as u32;
            let target_raw = lparam.0;
            if let Some(state) = unsafe { borrow_tracker_state(hwnd) } {
                if target_raw != 0 && event == EVENT_OBJECT_LOCATIONCHANGE {
                    let target = HWND(target_raw as *mut c_void);
                    let mut rc = RECT::default();
                    if unsafe { GetWindowRect(target, &mut rc) }.is_err() {
                        return LRESULT(0);
                    }
                    let rect = (rc.left, rc.top, rc.right, rc.bottom);
                    let (rect_changed, size_changed) = {
                        let mut inner = state.inner.borrow_mut();
                        record_geometry_rect_change(&mut inner.last_geometry_rects, target_raw, rect)
                    };
                    if !rect_changed {
                        return LRESULT(0);
                    }
                    if size_changed {
                        PENDING_GENIE_RECAPTURE_HWND.store(target_raw, Ordering::Release);
                    }
                } else if target_raw != 0 && event == EVENT_SYSTEM_MOVESIZEEND {
                    PENDING_GENIE_RECAPTURE_HWND.store(target_raw, Ordering::Release);
                }
                unsafe { trigger_geometry_change(hwnd, &state) };
            }
            LRESULT(0)
        }
        WM_TRACKER_WINEVENT => {
            let event = wparam.0 as u32;
            let target_raw = lparam.0;
            if is_focus_or_minimize_win_event(event) {
                WINEVENT_FRAME_PENDING.store(false, Ordering::Release);
                let mut bits = WINEVENT_FRAME_EVENT_BITS.swap(0, Ordering::AcqRel);
                bits |= frame_event_bit(event);
                let mut fg_hwnd = WINEVENT_FRAME_FOREGROUND_HWND.swap(0, Ordering::AcqRel);
                if event == EVENT_SYSTEM_FOREGROUND && target_raw != 0 {
                    fg_hwnd = target_raw;
                }
                if let Some(state) = unsafe { borrow_tracker_state(hwnd) } {
                    let should_arm = {
                        let mut inner = state.inner.borrow_mut();
                        if fg_hwnd != 0 {
                            inner.flashing_hwnds.remove(&fg_hwnd);
                        }
                        inner.frame_coalescer.record_bits(bits, fg_hwnd, 0)
                    };
                    if should_arm {
                        let armed = unsafe { IsWindow(Some(hwnd)) }.as_bool()
                            && unsafe {
                                SetTimer(
                                    Some(hwnd),
                                    FRAME_COALESCE_TIMER_ID,
                                    WINEVENT_FRAME_COALESCE_MS,
                                    None,
                                )
                            } != 0;
                        if !armed {
                            let batch = state.inner.borrow_mut().frame_coalescer.flush_now();
                            if let Some(batch) = batch {
                                recompute_snapshot(&state, true);
                                if batch.has_minimize_transition()
                                    && let Some(ref cb) = state.on_geometry_change
                                {
                                    invoke_tracker_callback(|| cb());
                                }
                            }
                        }
                    }
                }
                return LRESULT(0);
            }
            if is_lifecycle_win_event(event) {
                WINEVENT_LIFECYCLE_PENDING.store(false, Ordering::Release);
            } else {
                WINEVENT_DEBOUNCE_PENDING.store(false, Ordering::Release);
            }
            if let Some(state) = unsafe { borrow_tracker_state(hwnd) } {
                if is_lifecycle_win_event(event) {
                    unsafe { trigger_fast_lifecycle_sync(hwnd, &state) };
                } else {
                    unsafe { schedule_debounced_refresh(hwnd, &state) };
                    if is_geometry_win_event(event) {
                        if event == EVENT_SYSTEM_MOVESIZEEND && target_raw != 0 {
                            let mut rc = RECT::default();
                            if unsafe { GetWindowRect(HWND(target_raw as *mut c_void), &mut rc) }
                                .is_ok()
                            {
                                let mut inner = state.inner.borrow_mut();
                                let _ = record_geometry_rect_change(
                                    &mut inner.last_geometry_rects,
                                    target_raw,
                                    (rc.left, rc.top, rc.right, rc.bottom),
                                );
                            }
                            PENDING_GENIE_RECAPTURE_HWND.store(target_raw, Ordering::Release);
                        }
                        unsafe { trigger_geometry_change(hwnd, &state) };
                    }
                }
            }
            LRESULT(0)
        }
        WM_TRACKER_REFRESH => {
            if let Some(state) = unsafe { borrow_tracker_state(hwnd) } {
                state.refresh_pending.store(false, Ordering::Release);
                if wparam.0 != 0 {
                    let fresh_pins = crate::dock_store::PinStore::load_or_seed().pins().to_vec();
                    state.inner.borrow_mut().pinned = fresh_pins;
                }
                recompute_snapshot(&state, true);
            }
            LRESULT(0)
        }
        WM_PAINT => {
            unsafe {
                let _ = ValidateRect(Some(hwnd), None);
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == FRAME_COALESCE_TIMER_ID => {
            unsafe {
                let _ = KillTimer(Some(hwnd), FRAME_COALESCE_TIMER_ID);
            }
            if let Some(state) = unsafe { borrow_tracker_state(hwnd) } {
                let batch = state.inner.borrow_mut().frame_coalescer.flush_now();
                if let Some(batch) = batch {
                    recompute_snapshot(&state, true);
                    if batch.has_minimize_transition()
                        && let Some(ref cb) = state.on_geometry_change
                    {
                        invoke_tracker_callback(|| cb());
                    }
                    if unsafe { IsWindow(Some(hwnd)) }.as_bool() {
                        unsafe {
                            let _ = SetTimer(
                                Some(hwnd),
                                LIFECYCLE_SETTLE_TIMER_ID,
                                LIFECYCLE_SETTLE_MS,
                                None,
                            );
                        }
                    }
                }
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == LIFECYCLE_TIMER_ID => {
            unsafe {
                let _ = KillTimer(Some(hwnd), LIFECYCLE_TIMER_ID);
            }
            if let Some(state) = unsafe { borrow_tracker_state(hwnd) } {
                let run_trailing = {
                    let mut inner = state.inner.borrow_mut();
                    inner.lifecycle_timer_armed = false;
                    std::mem::replace(&mut inner.lifecycle_trailing_dirty, false)
                };
                if run_trailing {
                    recompute_snapshot(&state, true);
                }
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == GEOMETRY_TIMER_ID => {
            unsafe {
                let _ = KillTimer(Some(hwnd), GEOMETRY_TIMER_ID);
            }
            if let Some(state) = unsafe { borrow_tracker_state(hwnd) } {
                let fire_trailing = state.inner.borrow_mut().geometry_coalescer.on_timer_elapsed();
                if fire_trailing
                    && let Some(ref cb) = state.on_geometry_change
                {
                    invoke_tracker_callback(|| cb());
                }
            }
            LRESULT(0)
        }
        WM_TRACKER_SHELL_CHANGE => {
            if wparam.0 != 0 {
                unsafe {
                    let mut ppidl: *mut *mut ITEMIDLIST = std::ptr::null_mut();
                    let mut event_id: i32 = 0;
                    let lock = SHChangeNotification_Lock(
                        HANDLE(wparam.0 as *mut c_void),
                        lparam.0 as u32,
                        Some(&mut ppidl),
                        Some(&mut event_id),
                    );
                    if !lock.is_invalid() {
                        let _ = SHChangeNotification_Unlock(lock);
                    }
                }
            }
            if let Some(state) = unsafe { borrow_tracker_state(hwnd) } {
                let fire_leading = {
                    let mut inner = state.inner.borrow_mut();
                    if !inner.shell_change_timer_armed {
                        inner.shell_change_timer_armed = true;
                        true
                    } else {
                        false
                    }
                };
                if fire_leading {
                    if let Some(ref cb) = state.on_shell_change {
                        invoke_tracker_callback(|| cb());
                    }
                    if !unsafe { IsWindow(Some(hwnd)) }.as_bool()
                        || unsafe {
                            SetTimer(
                                Some(hwnd),
                                SHELL_CHANGE_TIMER_ID,
                                SHELL_CHANGE_COALESCE_MS,
                                None,
                            )
                        } == 0
                    {
                        state.inner.borrow_mut().shell_change_timer_armed = false;
                    }
                }
                if unsafe { IsWindow(Some(hwnd)) }.as_bool() {
                    unsafe {
                        let _ = SetTimer(
                            Some(hwnd),
                            SHELL_CHANGE_FOLLOWUP_TIMER_ID,
                            SHELL_CHANGE_FOLLOWUP_MS,
                            None,
                        );
                    }
                }
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == LIFECYCLE_SETTLE_TIMER_ID => {
            unsafe {
                let _ = KillTimer(Some(hwnd), LIFECYCLE_SETTLE_TIMER_ID);
            }
            if let Some(state) = unsafe { borrow_tracker_state(hwnd) }
                && needs_liveness_rescan(&state.snapshot)
            {
                recompute_snapshot(&state, true);
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == SHELL_CHANGE_TIMER_ID => {
            unsafe {
                let _ = KillTimer(Some(hwnd), SHELL_CHANGE_TIMER_ID);
            }
            if let Some(state) = unsafe { borrow_tracker_state(hwnd) } {
                state.inner.borrow_mut().shell_change_timer_armed = false;
                if let Some(ref cb) = state.on_shell_change {
                    invoke_tracker_callback(|| cb());
                }
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == SHELL_CHANGE_FOLLOWUP_TIMER_ID => {
            unsafe {
                let _ = KillTimer(Some(hwnd), SHELL_CHANGE_FOLLOWUP_TIMER_ID);
            }
            if let Some(state) = unsafe { borrow_tracker_state(hwnd) }
                && let Some(ref cb) = state.on_shell_change
            {
                invoke_tracker_callback(|| cb());
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == REFRESH_TIMER_ID => {
            unsafe {
                let _ = KillTimer(Some(hwnd), REFRESH_TIMER_ID);
            }
            if let Some(state) = unsafe { borrow_tracker_state(hwnd) } {
                state.inner.borrow_mut().timer_armed = false;
                recompute_snapshot(&state, true);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            unsafe {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

// ---------------------------------------------------------------------------
// System Status (`get_system_status`)
// ---------------------------------------------------------------------------

static PREV_CPU_TIMES: OnceLock<Mutex<Option<(u64, u64, u64)>>> = OnceLock::new();

fn filetime_to_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}

fn sample_cpu_usage() -> Option<f32> {
    let mut idle = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    if unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.is_err() {
        return None;
    }
    let cur = (
        filetime_to_u64(idle),
        filetime_to_u64(kernel),
        filetime_to_u64(user),
    );
    let slot = PREV_CPU_TIMES.get_or_init(|| Mutex::new(None));
    let mut prev_guard = slot.lock().unwrap_or_else(|e| e.into_inner());
    let result = prev_guard.and_then(|(p_idle, p_kernel, p_user)| {
        let d_idle = cur.0.saturating_sub(p_idle);
        let d_kernel = cur.1.saturating_sub(p_kernel);
        let d_user = cur.2.saturating_sub(p_user);
        let total = d_kernel.saturating_add(d_user);
        if total == 0 {
            None
        } else {
            let busy = total.saturating_sub(d_idle);
            Some(((busy as f64 / total as f64) * 100.0).clamp(0.0, 100.0) as f32)
        }
    });
    *prev_guard = Some(cur);
    result
}

#[windows_core::implement(IMMNotificationClient)]
struct AudioNotifyClient {
    dirty: Arc<AtomicBool>,
}

impl IMMNotificationClient_Impl for AudioNotifyClient_Impl {
    fn OnDeviceStateChanged(
        &self,
        _pwstrdeviceid: &PCWSTR,
        _dwnewstate: DEVICE_STATE,
    ) -> windows::core::Result<()> {
        self.dirty.store(true, Ordering::Release);
        Ok(())
    }

    fn OnDeviceAdded(&self, _pwstrdeviceid: &PCWSTR) -> windows::core::Result<()> {
        self.dirty.store(true, Ordering::Release);
        Ok(())
    }

    fn OnDeviceRemoved(&self, _pwstrdeviceid: &PCWSTR) -> windows::core::Result<()> {
        self.dirty.store(true, Ordering::Release);
        Ok(())
    }

    fn OnDefaultDeviceChanged(
        &self,
        flow: EDataFlow,
        _role: ERole,
        _pwstrdefaultdeviceid: &PCWSTR,
    ) -> windows::core::Result<()> {
        if flow == eRender {
            self.dirty.store(true, Ordering::Release);
        }
        Ok(())
    }

    fn OnPropertyValueChanged(
        &self,
        _pwstrdeviceid: &PCWSTR,
        _key: &PROPERTYKEY,
    ) -> windows::core::Result<()> {
        Ok(())
    }
}

/// Persistent per-thread COM handle to the default audio render endpoint volume, refreshed via
/// `IMMNotificationClient` rather than periodic re-activation.
/// Drop order inside [`Drop`] is load-bearing: `notify_client`, `endpoint`, & `enumerator` MUST
/// drop strictly BEFORE `_com` (`CoUninitialize`).
struct CachedAudioEndpoint {
    endpoint: Option<IAudioEndpointVolume>,
    enumerator: Option<IMMDeviceEnumerator>,
    notify_client: Option<IMMNotificationClient>,
    device_dirty: Arc<AtomicBool>,
    notify_registered: bool,
    last_fallback_probe: Instant,
    _com: Option<ComGuard>,
}

impl CachedAudioEndpoint {
    fn new() -> Self {
        let com = ComGuard::init_mta_or_retain();
        let enumerator: Option<IMMDeviceEnumerator> =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.ok();
        let device_dirty = Arc::new(AtomicBool::new(false));
        let mut this = Self {
            endpoint: None,
            enumerator,
            notify_client: None,
            device_dirty,
            notify_registered: false,
            last_fallback_probe: Instant::now(),
            _com: Some(com),
        };
        this.register_notify_if_needed();
        this.endpoint = this.enumerator.as_ref().and_then(bind_default_audio_endpoint);
        this
    }

    fn register_notify_if_needed(&mut self) {
        if self.notify_registered {
            return;
        }
        let Some(ref enum_ref) = self.enumerator else {
            return;
        };
        let client = self.notify_client.get_or_insert_with(|| {
            AudioNotifyClient {
                dirty: Arc::clone(&self.device_dirty),
            }
            .into()
        });
        if unsafe { enum_ref.RegisterEndpointNotificationCallback(&*client) }.is_ok() {
            self.notify_registered = true;
        }
    }

    fn unregister_notify(&mut self) {
        if self.notify_registered
            && let (Some(enum_ref), Some(client)) = (&self.enumerator, &self.notify_client)
        {
            unsafe {
                let _ = enum_ref.UnregisterEndpointNotificationCallback(client);
            }
        }
        self.notify_registered = false;
    }

    fn rebind(&mut self, force_new_enumerator: bool) {
        if force_new_enumerator {
            self.unregister_notify();
            self.endpoint = None;
            self.enumerator = None;
        }
        if self.enumerator.is_none() {
            self.enumerator =
                unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.ok();
        }
        self.register_notify_if_needed();
        self.endpoint = self.enumerator.as_ref().and_then(bind_default_audio_endpoint);
        if self.endpoint.is_none() && !force_new_enumerator && self.enumerator.is_some() {
            // Enumerator RPC proxy may be stale (e.g. `Audiosrv` restarted): recreate once.
            self.unregister_notify();
            self.enumerator =
                unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.ok();
            self.register_notify_if_needed();
            self.endpoint = self.enumerator.as_ref().and_then(bind_default_audio_endpoint);
        }
        self.last_fallback_probe = Instant::now();
    }

    fn query(&mut self) -> (Option<u8>, bool) {
        let dirty = self.device_dirty.swap(false, Ordering::AcqRel);
        let fallback_due = !self.notify_registered
            && self.last_fallback_probe.elapsed() >= Duration::from_secs(30);
        if dirty || fallback_due {
            self.rebind(false);
        }

        if let Some(ref ep) = self.endpoint {
            if let (Ok(scalar), Ok(muted)) = unsafe {
                (ep.GetMasterVolumeLevelScalar(), ep.GetMute())
            } {
                let percent = (scalar.clamp(0.0, 1.0) * 100.0).round() as u8;
                return (Some(percent), muted.as_bool());
            }
            // Endpoint invalidated — rebind once immediately (refreshing enumerator if dead).
            self.rebind(true);
            if let Some(ref fresh_ep) = self.endpoint
                && let (Ok(scalar), Ok(muted)) = unsafe {
                    (fresh_ep.GetMasterVolumeLevelScalar(), fresh_ep.GetMute())
                }
            {
                let percent = (scalar.clamp(0.0, 1.0) * 100.0).round() as u8;
                return (Some(percent), muted.as_bool());
            }
        }
        (None, false)
    }
}

impl Drop for CachedAudioEndpoint {
    fn drop(&mut self) {
        if crate::is_process_shutting_down() {
            std::mem::forget(self.notify_client.take());
            std::mem::forget(self.endpoint.take());
            std::mem::forget(self.enumerator.take());
            std::mem::forget(self._com.take());
            return;
        }
        self.unregister_notify();
        self.notify_client = None;
        self.endpoint = None;
        self.enumerator = None;
        let _ = self._com.take();
    }
}

fn bind_default_audio_endpoint(enumerator: &IMMDeviceEnumerator) -> Option<IAudioEndpointVolume> {
    let device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }.ok()?;
    unsafe { device.Activate(CLSCTX_ALL, None) }.ok()
}

thread_local! {
    static THREAD_AUDIO_ENDPOINT: RefCell<Option<CachedAudioEndpoint>> = const { RefCell::new(None) };
}

/// Explicitly drops the calling thread's cached `IAudioEndpointVolume` + `IMMNotificationClient`
/// before its enclosing `ComGuard` tears down the thread's COM apartment.
pub fn release_thread_audio_endpoint() {
    let _ = THREAD_AUDIO_ENDPOINT.try_with(|cell| {
        let _ = cell.borrow_mut().take();
    });
}

fn query_audio_volume() -> (Option<u8>, bool) {
    THREAD_AUDIO_ENDPOINT.with(|cell| {
        let mut guard = cell.borrow_mut();
        let cached = guard.get_or_insert_with(CachedAudioEndpoint::new);
        cached.query()
    })
}

/// Queries live Windows endpoint audio volume `(percent, is_muted)` directly via
/// `IAudioEndpointVolume`.
pub fn query_audio_volume_live() -> (Option<u8>, bool) {
    query_audio_volume()
}

/// Returns `true` when the active Windows user default UI language is Chinese (`LANG_CHINESE == 0x04`).
pub fn detect_system_locale_is_zh() -> bool {
    let lang_id = unsafe { GetUserDefaultUILanguage() };
    (lang_id & 0x03FF) == 0x04
}

/// Pure macOS-style date/time formatter supporting both Chinese (`"11月26日 周四 10:31"`) and
/// English (`"Thu Nov 26  10:31"`).
///
/// `day_of_week`: `0` = Sunday .. `6` = Saturday (matching Win32 `SYSTEMTIME::wDayOfWeek`).
pub fn format_macos_datetime_parts(
    month: u16,
    day: u16,
    day_of_week: u16,
    hour: u16,
    minute: u16,
    is_zh: bool,
) -> String {
    if is_zh {
        let weekday = match day_of_week {
            0 => "周日",
            1 => "周一",
            2 => "周二",
            3 => "周三",
            4 => "周四",
            5 => "周五",
            6 => "周六",
            _ => "",
        };
        if weekday.is_empty() {
            format!("{month}月{day}日 {hour:02}:{minute:02}")
        } else {
            format!("{month}月{day}日 {weekday} {hour:02}:{minute:02}")
        }
    } else {
        let weekday = match day_of_week {
            0 => "Sun",
            1 => "Mon",
            2 => "Tue",
            3 => "Wed",
            4 => "Thu",
            5 => "Fri",
            6 => "Sat",
            _ => "",
        };
        let month_name = match month {
            1 => "Jan",
            2 => "Feb",
            3 => "Mar",
            4 => "Apr",
            5 => "May",
            6 => "Jun",
            7 => "Jul",
            8 => "Aug",
            9 => "Sep",
            10 => "Oct",
            11 => "Nov",
            12 => "Dec",
            _ => "",
        };
        match (weekday.is_empty(), month_name.is_empty()) {
            (false, false) => format!("{weekday} {month_name} {day}  {hour:02}:{minute:02}"),
            (true, false) => format!("{month_name} {day}  {hour:02}:{minute:02}"),
            _ => format!("{month}/{day}  {hour:02}:{minute:02}"),
        }
    }
}

/// Formats the live local system clock in macOS MenuBar style (`"11月26日 周四 10:31"` when
/// `is_zh` is `true`, `"Thu Nov 26  10:31"` when `is_zh` is `false`).
pub fn format_macos_datetime_localized(is_zh: bool) -> String {
    let st = unsafe { GetLocalTime() };
    format_macos_datetime_parts(
        st.wMonth,
        st.wDay,
        st.wDayOfWeek,
        st.wHour,
        st.wMinute,
        is_zh,
    )
}

/// Formats a macOS-style Chinese localized date/time string, e.g. `11月25日 周三 09:10`.
///
/// Kept delegating to `is_zh = true` for backwards compatibility.
pub fn format_macos_datetime(
    month: u16,
    day: u16,
    day_of_week: u16,
    hour: u16,
    minute: u16,
) -> String {
    format_macos_datetime_parts(month, day, day_of_week, hour, minute, true)
}

/// Queries live system status with localized date/time formatting (`is_zh`).
pub fn get_system_status_localized(is_zh: bool) -> SystemStatus {
    let mut sps = SYSTEM_POWER_STATUS::default();
    let (has_battery, battery_percent, is_charging) =
        if unsafe { GetSystemPowerStatus(&mut sps) }.is_ok() {
            let no_battery = (sps.BatteryFlag & 128) != 0 || sps.BatteryFlag == 255;
            let pct = if !no_battery && sps.BatteryLifePercent <= 100 {
                Some(sps.BatteryLifePercent)
            } else {
                None
            };
            let charging = sps.ACLineStatus == 1 || (sps.BatteryFlag & 8) != 0;
            (!no_battery, pct, charging)
        } else {
            (false, None, false)
        };

    let (volume_percent, is_muted) = query_audio_volume();

    let mut mem = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    let (memory_load_percent, memory_used_mb, memory_total_mb) =
        if unsafe { GlobalMemoryStatusEx(&mut mem) }.is_ok() {
            let total_mb = mem.ullTotalPhys / (1024 * 1024);
            let avail_mb = mem.ullAvailPhys / (1024 * 1024);
            (mem.dwMemoryLoad, total_mb.saturating_sub(avail_mb), total_mb)
        } else {
            (0, 0, 0)
        };

    let cpu_usage_percent = sample_cpu_usage();
    let formatted_datetime = format_macos_datetime_localized(is_zh);

    SystemStatus {
        battery_percent,
        is_charging,
        has_battery,
        volume_percent,
        is_muted,
        memory_load_percent,
        memory_used_mb,
        memory_total_mb,
        cpu_usage_percent,
        formatted_datetime,
    }
}

/// Queries live system status: battery, volume/mute, memory, CPU usage, and formatted local time.
pub fn get_system_status() -> SystemStatus {
    get_system_status_localized(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taskbar_window_filter_rules() {
        let base = WindowFilterInput {
            is_visible: true,
            has_owner: false,
            ex_style: 0,
            cloaked: 0,
            is_own_process: false,
            class_name: "Chrome_WidgetWin_1",
        };
        assert!(is_taskbar_eligible_window(&base));

        // Invisible window excluded
        assert!(!is_taskbar_eligible_window(&WindowFilterInput {
            is_visible: false,
            ..base
        }));

        // Cloaked UWP frame excluded
        assert!(!is_taskbar_eligible_window(&WindowFilterInput {
            cloaked: 2,
            ..base
        }));

        // Own process excluded
        assert!(!is_taskbar_eligible_window(&WindowFilterInput {
            is_own_process: true,
            ..base
        }));

        // Shell system classes excluded
        for cls in ["Shell_TrayWnd", "Shell_SecondaryTrayWnd", "Progman", "WorkerW"] {
            assert!(!is_taskbar_eligible_window(&WindowFilterInput {
                class_name: cls,
                ..base
            }));
        }

        // Tool window excluded
        assert!(!is_taskbar_eligible_window(&WindowFilterInput {
            ex_style: WS_EX_TOOLWINDOW.0,
            ..base
        }));

        // Owned window excluded unless WS_EX_APPWINDOW
        assert!(!is_taskbar_eligible_window(&WindowFilterInput {
            has_owner: true,
            ..base
        }));
        assert!(is_taskbar_eligible_window(&WindowFilterInput {
            has_owner: true,
            ex_style: WS_EX_APPWINDOW.0,
            ..base
        }));

        // WS_EX_NOACTIVATE excluded unless WS_EX_APPWINDOW
        assert!(!is_taskbar_eligible_window(&WindowFilterInput {
            ex_style: WS_EX_NOACTIVATE.0,
            ..base
        }));
        assert!(is_taskbar_eligible_window(&WindowFilterInput {
            ex_style: WS_EX_NOACTIVATE.0 | WS_EX_APPWINDOW.0,
            ..base
        }));
    }

    #[test]
    fn merge_pinned_and_running_deduplicates_and_groups() {
        let pinned = vec![
            PinnedShortcut {
                app_id: "chrome".into(),
                title: "Google Chrome".into(),
                exe_path: Some(PathBuf::from(r"C:\Program Files\Google\Chrome\chrome.exe")),
                launch_path: PathBuf::from(r"C:\Users\me\TaskBar\Google Chrome.lnk"),
                profile_directory: None,
            },
            PinnedShortcut {
                app_id: r"c:\windows\notepad.exe".into(),
                title: "Notepad".into(),
                exe_path: Some(PathBuf::from(r"C:\Windows\notepad.exe")),
                launch_path: PathBuf::from(r"C:\Users\me\TaskBar\Notepad.lnk"),
                profile_directory: None,
            },
        ];

        let running = vec![
            // Matches pinned Chrome by exe_path even with different case and \\?\ prefix!
            RunningWindowInfo {
                hwnd: 101,
                app_id: "Chrome.CustomAumid".into(),
                window_aumid: None,
                process_aumid: None,
                title: "Docs - Google Chrome".into(),
                app_name: "Google Chrome".into(),
                exe_path: Some(PathBuf::from(
                    r"\\?\C:\Program Files\Google\Chrome\CHROME.EXE",
                )),
                profile_directory: None,
                is_minimized: false,
            },
            // Second Chrome window groups into the same pinned entry
            RunningWindowInfo {
                hwnd: 102,
                app_id: "chrome".into(),
                window_aumid: None,
                process_aumid: None,
                title: "GitHub - Google Chrome".into(),
                app_name: "Google Chrome".into(),
                exe_path: Some(PathBuf::from(r"C:\Program Files\Google\Chrome\chrome.exe")),
                profile_directory: None,
                is_minimized: false,
            },
            // Unpinned running app (two windows grouped together)
            RunningWindowInfo {
                hwnd: 201,
                app_id: "microsoft.windowsterminal_8wekyb3d8bbwe!app".into(),
                window_aumid: None,
                process_aumid: None,
                title: "PowerShell".into(),
                app_name: "Terminal".into(),
                exe_path: Some(PathBuf::from(r"C:\Windows\wt.exe")),
                profile_directory: None,
                is_minimized: true,
            },
            RunningWindowInfo {
                hwnd: 202,
                app_id: "Microsoft.WindowsTerminal_8wekyb3d8bbwe!App".into(),
                window_aumid: None,
                process_aumid: None,
                title: "WSL".into(),
                app_name: "Terminal".into(),
                exe_path: Some(PathBuf::from(r"C:\Windows\wt.exe")),
                profile_directory: None,
                is_minimized: false,
            },
        ];

        let mut flashing = HashSet::new();
        flashing.insert(202);

        let merged = merge_pinned_and_running(&pinned, &running, 102, &flashing);
        assert_eq!(merged.len(), 3);

        // Pinned Chrome merged with both windows, active
        assert_eq!(merged[0].title, "Google Chrome");
        assert!(merged[0].is_pinned);
        assert!(merged[0].is_running);
        assert!(merged[0].is_active);
        assert!(!merged[0].is_flashing);
        assert_eq!(merged[0].hwnds, vec![101, 102]);
        assert_eq!(merged[0].windows.len(), 2);
        assert!(!merged[0].windows[0].is_active);
        assert!(merged[0].windows[1].is_active);

        // Pinned Notepad not running
        assert_eq!(merged[1].title, "Notepad");
        assert!(merged[1].is_pinned);
        assert!(!merged[1].is_running);
        assert!(!merged[1].is_active);
        assert!(merged[1].hwnds.is_empty());
        assert!(merged[1].windows.is_empty());

        // Unpinned Terminal grouped and flashing
        assert_eq!(merged[2].title, "Terminal");
        assert!(!merged[2].is_pinned);
        assert!(merged[2].is_running);
        assert!(!merged[2].is_active);
        assert!(merged[2].is_flashing);
        assert_eq!(merged[2].hwnds, vec![201, 202]);
        assert!(merged[2].windows[0].is_minimized);
        assert!(!merged[2].windows[1].is_minimized);
    }

    #[test]
    fn helper_process_steamwebhelper_groups_into_steam_without_duplicate_icon() {
        let helper_path = Path::new(
            r"C:\Program Files (x86)\Steam\bin\cef\cef.win7x64\steamwebhelper.exe",
        );
        assert_eq!(
            normalize_helper_exe_path(helper_path),
            Some(PathBuf::from(r"C:\Program Files (x86)\Steam\steam.exe"))
        );

        let pinned = vec![PinnedShortcut {
            app_id: "valve.steam".into(),
            title: "Steam".into(),
            exe_path: Some(PathBuf::from(r"C:\Program Files (x86)\Steam\steam.exe")),
            launch_path: PathBuf::from(r"C:\Users\me\TaskBar\Steam.lnk"),
            profile_directory: None,
        }];
        let running = vec![
            RunningWindowInfo {
                hwnd: 501,
                app_id: r"c:\program files (x86)\steam\bin\cef\cef.win7x64\steamwebhelper.exe"
                    .into(),
                window_aumid: None,
                process_aumid: None,
                title: "Steam".into(),
                app_name: "Steamwebhelper".into(),
                exe_path: Some(helper_path.to_path_buf()),
                profile_directory: None,
                is_minimized: false,
            },
            RunningWindowInfo {
                hwnd: 502,
                app_id: "valve.steam".into(),
                window_aumid: None,
                process_aumid: None,
                title: "Friends List".into(),
                app_name: "Steam".into(),
                exe_path: Some(PathBuf::from(r"C:\Program Files (x86)\Steam\steam.exe")),
                profile_directory: None,
                is_minimized: false,
            },
        ];

        let merged = merge_pinned_and_running(&pinned, &running, 501, &HashSet::new());
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].title, "Steam");
        assert!(merged[0].is_pinned);
        assert!(merged[0].is_running);
        assert!(merged[0].is_active);
        assert_eq!(merged[0].hwnds, vec![501, 502]);
        assert_eq!(merged[0].windows.len(), 2);

        // Unpinned case: steamwebhelper arrives BEFORE steam.exe -> still single "Steam" icon!
        let merged_unpinned = merge_pinned_and_running(&[], &running, 501, &HashSet::new());
        assert_eq!(merged_unpinned.len(), 1);
        assert_eq!(merged_unpinned[0].title, "Steam");
        assert_eq!(
            merged_unpinned[0].exe_path,
            Some(PathBuf::from(r"C:\Program Files (x86)\Steam\steam.exe"))
        );
        assert_eq!(merged_unpinned[0].hwnds, vec![501, 502]);
    }

    #[test]
    fn format_macos_datetime_produces_expected_string() {
        assert_eq!(
            format_macos_datetime(11, 25, 3, 9, 10),
            "11月25日 周三 09:10"
        );
        assert_eq!(
            format_macos_datetime(1, 5, 0, 23, 5),
            "1月5日 周日 23:05"
        );
        assert_eq!(
            format_macos_datetime_parts(11, 26, 4, 10, 31, true),
            "11月26日 周四 10:31"
        );
        assert_eq!(
            format_macos_datetime_parts(11, 26, 4, 10, 31, false),
            "Thu Nov 26  10:31"
        );

        let live_zh = format_macos_datetime_localized(true);
        let live_en = format_macos_datetime_localized(false);
        assert!(live_zh.contains('月') && live_zh.contains('日') && live_zh.contains(':'));
        assert!(live_en.contains("  ") && live_en.contains(':'));
        let _ = detect_system_locale_is_zh();
    }

    #[test]
    fn rect_covers_monitor_distinguishes_fullscreen_from_menubar_maximized() {
        let mon = (0, 0, 2560, 1440);
        // True F11 / borderless fullscreen
        assert!(rect_covers_monitor((0, 0, 2560, 1440), mon));
        assert!(rect_covers_monitor((-8, -8, 2568, 1448), mon));
        // Maximized window below 28 DIP (42px @ 150% DPI) MenuBar work area (even with -8px DWM frame)
        assert!(!rect_covers_monitor((-8, 34, 2568, 1448), mon));
        // Maximized window above native taskbar
        assert!(!rect_covers_monitor((-8, -8, 2568, 1392), mon));

        let fg = get_foreground_info().hwnd;
        if fg != 0 {
            assert!(!is_primary_monitor_fullscreen(&[fg]));
        }
    }

    #[test]
    fn fullscreen_candidate_rejects_tool_captioned_and_screenshot_overlays() {
        let mon = (0, 0, 2560, 1440);
        // True borderless game/video -> accepted
        assert!(is_fullscreen_window_candidate(
            "UnrealWindow",
            "game.exe",
            0x9600_0000, // WS_POPUP | WS_VISIBLE (no WS_CAPTION)
            0,
            mon,
            mon,
        ));
        // Window with WS_EX_TOOLWINDOW -> rejected
        assert!(!is_fullscreen_window_candidate(
            "Overlay",
            "app.exe",
            0x9600_0000,
            WS_EX_TOOLWINDOW.0,
            mon,
            mon,
        ));
        // Window retaining WS_CAPTION -> rejected
        assert!(!is_fullscreen_window_candidate(
            "Chrome_WidgetWin_1",
            "chrome.exe",
            0x16CF_0000 | WS_CAPTION.0,
            0,
            mon,
            mon,
        ));
        // Snipping Tool / PixPin / ScreenClippingHost -> rejected
        assert!(!is_fullscreen_window_candidate(
            "Windows.UI.Core.CoreWindow",
            "ScreenClippingHost.exe",
            0x9600_0000,
            0,
            mon,
            mon,
        ));
        assert!(!is_fullscreen_window_candidate(
            "Qt6Widget",
            "PixPin.exe",
            0x9600_0000,
            0,
            mon,
            mon,
        ));
    }

    #[test]
    fn multi_profile_chrome_pins_do_not_collapse_across_profiles() {
        assert_eq!(
            extract_profile_directory_arg(r#""C:\Chrome\chrome.exe" --profile-directory="Profile 1" --new-window"#),
            Some("profile 1".to_string())
        );
        assert_eq!(
            extract_profile_directory_arg(r"--profile-directory=Default"),
            Some("default".to_string())
        );

        let chrome_exe = r"C:\Program Files\Google\Chrome\chrome.exe";
        let pinned = vec![
            PinnedShortcut {
                app_id: format!(r"{}::profile=default", chrome_exe.to_ascii_lowercase()),
                title: "Chrome Personal".into(),
                exe_path: Some(PathBuf::from(chrome_exe)),
                launch_path: PathBuf::from(r"C:\Pins\ChromePersonal.lnk"),
                profile_directory: Some("default".into()),
            },
            PinnedShortcut {
                app_id: format!(r"{}::profile=profile 1", chrome_exe.to_ascii_lowercase()),
                title: "Chrome Work".into(),
                exe_path: Some(PathBuf::from(chrome_exe)),
                launch_path: PathBuf::from(r"C:\Pins\ChromeWork.lnk"),
                profile_directory: Some("profile 1".into()),
            },
        ];
        let running = vec![
            RunningWindowInfo {
                hwnd: 1001,
                app_id: "Chrome".into(),
                window_aumid: None,
                process_aumid: None,
                title: "Work Docs".into(),
                app_name: "Chrome".into(),
                exe_path: Some(PathBuf::from(chrome_exe)),
                profile_directory: Some("Profile 1".into()),
                is_minimized: false,
            },
            RunningWindowInfo {
                hwnd: 1002,
                app_id: "Chrome".into(),
                window_aumid: None,
                process_aumid: None,
                title: "Personal".into(),
                app_name: "Chrome".into(),
                exe_path: Some(PathBuf::from(chrome_exe)),
                profile_directory: Some("Default".into()),
                is_minimized: false,
            },
        ];
        let merged = merge_pinned_and_running(&pinned, &running, 1001, &HashSet::new());
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].hwnds, vec![1002]);
        assert!(!merged[0].is_active);
        assert_eq!(merged[1].hwnds, vec![1001]);
        assert!(merged[1].is_active);
    }

    #[test]
    fn smart_dodge_geometry_rules_maximized_fullheight_and_overlap() {
        let ctx = DockDodgeContext {
            monitor_rc: ScreenRectPx::new(0, 0, 1920, 1080),
            menubar_height_phys: 28,
            dock_resting_x_range: (660, 1260),
            dock_resting_bar_height_phys: 70, // safe zone top = 1080 - 70 = 1010
        };

        // Empty (desktop / all minimized) -> do not dodge.
        assert!(!evaluate_should_dodge_windows(&ctx, &[]));

        // Normal floating window cleanly above Dock -> do not dodge.
        let floating_clear = DodgeWindowCandidate {
            hwnd: 1,
            is_foreground: true,
            is_zoomed: false,
            is_on_primary_monitor: true,
            frame_rect: ScreenRectPx::new(400, 120, 1500, 960),
        };
        assert!(!evaluate_should_dodge_windows(&ctx, &[floating_clear]));

        // Exact boundary (`bottom == 1010`, not strictly greater) -> do not dodge.
        let exact_edge = DodgeWindowCandidate {
            frame_rect: ScreenRectPx::new(700, 200, 1200, 1010),
            ..floating_clear
        };
        assert!(!evaluate_should_dodge_windows(&ctx, &[exact_edge]));

        // 1px encroachment (`bottom == 1011 > 1010`) intersecting Dock horizontally -> dodge!
        let overlap_1px = DodgeWindowCandidate {
            frame_rect: ScreenRectPx::new(700, 200, 1200, 1011),
            ..floating_clear
        };
        assert!(evaluate_should_dodge_windows(&ctx, &[overlap_1px]));

        // Bottom-left window below safe zone Y, but completely LEFT of Dock resting pill -> do not dodge.
        let bottom_left_clear = DodgeWindowCandidate {
            frame_rect: ScreenRectPx::new(20, 400, 660, 1075),
            ..floating_clear
        };
        assert!(!evaluate_should_dodge_windows(&ctx, &[bottom_left_clear]));

        // Bottom-right window completely RIGHT of Dock resting pill -> do not dodge.
        let bottom_right_clear = DodgeWindowCandidate {
            frame_rect: ScreenRectPx::new(1260, 400, 1900, 1075),
            ..floating_clear
        };
        assert!(!evaluate_should_dodge_windows(&ctx, &[bottom_right_clear]));

        // Maximized (`IsZoomed`) foreground window -> dodge!
        let zoomed_fg = DodgeWindowCandidate {
            hwnd: 2,
            is_foreground: true,
            is_zoomed: true,
            is_on_primary_monitor: true,
            frame_rect: ScreenRectPx::new(0, 28, 1920, 1080),
        };
        assert!(evaluate_should_dodge_windows(&ctx, &[zoomed_fg]));

        // Non-zoomed borderless window spanning work-area height (`top <= 28 + 2`, `bottom >= 1080 - 2`) -> dodge!
        let full_work_height = DodgeWindowCandidate {
            hwnd: 3,
            is_foreground: true,
            is_zoomed: false,
            is_on_primary_monitor: true,
            frame_rect: ScreenRectPx::new(0, 30, 960, 1078),
        };
        assert!(evaluate_should_dodge_windows(&ctx, &[full_work_height]));

        // Topmost visible maximized window on primary while foreground is on secondary monitor -> dodge!
        let secondary_fg = DodgeWindowCandidate {
            hwnd: 4,
            is_foreground: true,
            is_zoomed: false,
            is_on_primary_monitor: false,
            frame_rect: ScreenRectPx::new(1920, 100, 3200, 900),
        };
        let primary_topmost_zoomed = DodgeWindowCandidate {
            hwnd: 5,
            is_foreground: false,
            is_zoomed: true,
            is_on_primary_monitor: true,
            frame_rect: ScreenRectPx::new(0, 28, 1920, 1080),
        };
        assert!(evaluate_should_dodge_windows(
            &ctx,
            &[secondary_fg, primary_topmost_zoomed]
        ));

        // Maximized window ONLY on secondary monitor (nothing on primary) -> do not dodge primary Dock.
        let secondary_zoomed = DodgeWindowCandidate {
            hwnd: 6,
            is_foreground: true,
            is_zoomed: true,
            is_on_primary_monitor: false,
            frame_rect: ScreenRectPx::new(1920, 0, 3840, 1080),
        };
        assert!(!evaluate_should_dodge_windows(&ctx, &[secondary_zoomed]));
    }

    #[test]
    fn system_status_query_succeeds() {
        let status = get_system_status();
        assert!(status.memory_total_mb > 0);
        assert!(status.memory_load_percent <= 100);
        assert!(!status.formatted_datetime.is_empty());
        if let Some(pct) = status.battery_percent {
            assert!(pct <= 100);
        }
        if let Some(vol) = status.volume_percent {
            assert!(vol <= 100);
        }
    }

    use crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK as LIVE_TRACKER_TEST_LOCK;

    #[test]
    fn window_tracker_starts_scans_and_drops_cleanly() {
        let _serial = LIVE_TRACKER_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        assert!(!is_manageable_foreground_window(0));
        assert!(is_shell_desktop_or_taskbar_class("Progman"));
        assert!(is_shell_desktop_or_taskbar_class("WorkerW"));
        assert!(is_shell_desktop_or_taskbar_class(
            "TopLevelWindowForOverflowXamlIsland"
        ));
        assert!(!is_shell_desktop_or_taskbar_class("Chrome_WidgetWin_1"));

        let tracker = WindowTracker::start().expect("WindowTracker should start");
        let snap = tracker.snapshot();
        assert!(snap.revision >= 1);
        if snap.foreground.hwnd != 0 {
            assert!(!snap.foreground.app_name.is_empty());
        } else {
            assert!(snap.foreground.app_name.is_empty());
        }
        drop(tracker);
    }

    #[test]
    fn geometry_win_event_classification_matches_spec() {
        let geometry_events = [
            EVENT_OBJECT_LOCATIONCHANGE,
            EVENT_SYSTEM_MOVESIZEEND,
            EVENT_SYSTEM_MINIMIZESTART,
            EVENT_SYSTEM_MINIMIZEEND,
        ];
        for ev in geometry_events {
            assert!(
                is_geometry_win_event(ev),
                "expected event {ev:#x} to be classified as geometry event"
            );
            assert!(
                !is_lifecycle_win_event(ev),
                "geometry event {ev:#x} must not overlap lifecycle events"
            );
        }

        let non_geometry_events = [
            EVENT_SYSTEM_FOREGROUND,
            EVENT_OBJECT_SHOW,
            EVENT_OBJECT_HIDE,
            EVENT_OBJECT_NAMECHANGE,
            EVENT_OBJECT_CLOAKED,
            EVENT_OBJECT_UNCLOAKED,
            0,
        ];
        for ev in non_geometry_events {
            assert!(
                !is_geometry_win_event(ev),
                "expected event {ev:#x} NOT to be classified as geometry event"
            );
        }
    }

    #[test]
    fn geometry_coalescer_leading_and_trailing_edges() {
        let mut coalescer = GeometryCoalescer::default();

        // Single event: leading edge fires immediately; expiry with no trailing event is a no-op.
        assert!(coalescer.on_event());
        assert!(!coalescer.on_timer_elapsed());

        // Next isolated event: leading edge fires immediately again.
        assert!(coalescer.on_event());
        // Burst during active 40ms coalesce window: all suppressed into a single trailing flag.
        for _ in 0..5 {
            assert!(!coalescer.on_event());
        }
        // Timer expiry emits exactly one trailing invocation, then resets cleanly.
        assert!(coalescer.on_timer_elapsed());
        assert!(!coalescer.on_timer_elapsed());

        // Subsequent event after quiet period triggers leading edge again.
        assert!(coalescer.on_event());
    }

    #[test]
    fn window_tracker_start_with_callbacks_invokes_geometry_callback_and_drops_cleanly() {
        use std::sync::atomic::AtomicUsize;

        let _serial = LIVE_TRACKER_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let change_hits = Arc::new(AtomicUsize::new(0));
        let geo_hits = Arc::new(AtomicUsize::new(0));
        let (geo_tx, geo_rx) = mpsc::channel::<usize>();

        let change_hits_cb = Arc::clone(&change_hits);
        let geo_hits_cb = Arc::clone(&geo_hits);
        let tracker = WindowTracker::start_with_callbacks(
            move |_snap| {
                change_hits_cb.fetch_add(1, Ordering::AcqRel);
            },
            move || {
                let n = geo_hits_cb.fetch_add(1, Ordering::AcqRel) + 1;
                let _ = geo_tx.send(n);
            },
        )
        .expect("WindowTracker::start_with_callbacks should start");

        assert!(tracker.hwnd != 0);
        let snap = tracker.snapshot();
        assert!(snap.revision >= 1);

        // 1) Pure EVENT_OBJECT_LOCATIONCHANGE route (WM_TRACKER_GEOMETRY) invokes leading edge.
        let before_loc = geo_hits.load(Ordering::Acquire);
        unsafe {
            let _ = PostMessageW(
                Some(HWND(tracker.hwnd as *mut c_void)),
                WM_TRACKER_GEOMETRY,
                WPARAM(EVENT_OBJECT_LOCATIONCHANGE as usize),
                LPARAM(0),
            );
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut after_loc = geo_hits.load(Ordering::Acquire);
        while after_loc <= before_loc {
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(
                !remaining.is_zero(),
                "timed out waiting for leading geometry callback on WM_TRACKER_GEOMETRY"
            );
            let _ = geo_rx.recv_timeout(remaining);
            after_loc = geo_hits.load(Ordering::Acquire);
        }

        // 2) Rapid burst within coalesce window produces a trailing-edge callback.
        let before_burst = geo_hits.load(Ordering::Acquire);
        for _ in 0..3 {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(tracker.hwnd as *mut c_void)),
                    WM_TRACKER_GEOMETRY,
                    WPARAM(EVENT_OBJECT_LOCATIONCHANGE as usize),
                    LPARAM(0),
                );
            }
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut after_burst = geo_hits.load(Ordering::Acquire);
        while after_burst <= before_burst {
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(
                !remaining.is_zero(),
                "timed out waiting for trailing coalesced geometry callback"
            );
            let _ = geo_rx.recv_timeout(remaining);
            after_burst = geo_hits.load(Ordering::Acquire);
        }

        // 3) EVENT_SYSTEM_MOVESIZEEND on WM_TRACKER_WINEVENT ALSO triggers geometry callback
        //    even when the dock snapshot has not changed.
        thread::sleep(Duration::from_millis(GEOMETRY_COALESCE_MS as u64 + 25));
        let before_movesize = geo_hits.load(Ordering::Acquire);
        unsafe {
            let _ = PostMessageW(
                Some(HWND(tracker.hwnd as *mut c_void)),
                WM_TRACKER_WINEVENT,
                WPARAM(EVENT_SYSTEM_MOVESIZEEND as usize),
                LPARAM(0),
            );
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut after_movesize = geo_hits.load(Ordering::Acquire);
        while after_movesize <= before_movesize {
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(
                !remaining.is_zero(),
                "timed out waiting for geometry callback on EVENT_SYSTEM_MOVESIZEEND"
            );
            let _ = geo_rx.recv_timeout(remaining);
            after_movesize = geo_hits.load(Ordering::Acquire);
        }

        drop(tracker);
        assert_eq!(
            *tracker_hwnd_slot().lock().unwrap_or_else(|e| e.into_inner()),
            0,
            "tracker HWND slot must clear cleanly on drop"
        );
    }

    #[test]
    fn usable_desktop_rect_respects_autohide_and_resize_duration() {
        let mon = RECT {
            left: 0,
            top: 0,
            right: 2560,
            bottom: 1440,
        };
        // Dock visible: deducts top MenuBar (42px) and bottom Dock reserve (105px).
        let u_vis = usable_desktop_rect(mon, 42, 105, false);
        assert_eq!(
            (u_vis.left, u_vis.top, u_vis.right, u_vis.bottom),
            (0, 42, 2560, 1335)
        );
        // Dock auto-hide: bottom expands to full monitor bottom (1440px).
        let u_hide = usable_desktop_rect(mon, 42, 105, true);
        assert_eq!(
            (u_hide.left, u_hide.top, u_hide.right, u_hide.bottom),
            (0, 42, 2560, 1440)
        );

        let fill = compute_usable_desktop_window_rect(u_vis, DesktopWindowPlacement::Fill, (0, 0, 0, 0));
        assert_eq!((fill.left, fill.top, fill.right, fill.bottom), (0, 42, 2560, 1335));

        let from = RECT {
            left: 100,
            top: 100,
            right: 700,
            bottom: 500,
        };
        let dur_normal = compute_window_resize_duration_ms(from, fill, 96, false);
        assert!((DEFAULT_WINDOW_RESIZE_MIN_MS..=DEFAULT_WINDOW_RESIZE_MAX_MS).contains(&dur_normal));
        assert_eq!(compute_window_resize_duration_ms(from, fill, 96, true), 0);

        let anim = WindowResizeAnimator::new(from, fill, 200, 1000);
        assert_eq!(anim.sample(1000).0, from);
        assert!(!anim.sample(1100).1);
        assert_eq!(anim.sample(1200), (fill, true));
    }

    #[test]
    fn usable_desktop_rect_for_monitor_deducts_dock_only_on_active_dock_monitor() {
        let primary_hmon: isize = 0x1001;
        let right_hmon: isize = 0x2002;
        let mon_primary = RECT {
            left: 0,
            top: 0,
            right: 2560,
            bottom: 1440,
        };
        let mon_right = RECT {
            left: 2560,
            top: 0,
            right: 4480,
            bottom: 1080,
        };
        // Primary @ 150% (menubar=42, dock=105), Right @ 100% (menubar=28, dock=70).
        // 1. Dock on primary: primary deducts 105px, right reaches full 1080px!
        let p_when_dock_primary =
            usable_desktop_rect_for_monitor(primary_hmon, mon_primary, primary_hmon, 42, 105, false);
        let r_when_dock_primary =
            usable_desktop_rect_for_monitor(right_hmon, mon_right, primary_hmon, 28, 70, false);
        assert_eq!(
            (
                p_when_dock_primary.left,
                p_when_dock_primary.top,
                p_when_dock_primary.right,
                p_when_dock_primary.bottom
            ),
            (0, 42, 2560, 1335)
        );
        assert_eq!(
            (
                r_when_dock_primary.left,
                r_when_dock_primary.top,
                r_when_dock_primary.right,
                r_when_dock_primary.bottom
            ),
            (2560, 28, 4480, 1080)
        );

        // 2. Dock migrated to right: primary expands flush to 1440px, right deducts 70px -> 1010px!
        let p_when_dock_right =
            usable_desktop_rect_for_monitor(primary_hmon, mon_primary, right_hmon, 42, 105, false);
        let r_when_dock_right =
            usable_desktop_rect_for_monitor(right_hmon, mon_right, right_hmon, 28, 70, false);
        assert_eq!(
            (
                p_when_dock_right.left,
                p_when_dock_right.top,
                p_when_dock_right.right,
                p_when_dock_right.bottom
            ),
            (0, 42, 2560, 1440)
        );
        assert_eq!(
            (
                r_when_dock_right.left,
                r_when_dock_right.top,
                r_when_dock_right.right,
                r_when_dock_right.bottom
            ),
            (2560, 28, 4480, 1010)
        );

        // 3. Auto-hide enabled on active Dock monitor -> bottom is full monitor height too.
        let r_autohide =
            usable_desktop_rect_for_monitor(right_hmon, mon_right, right_hmon, 28, 70, true);
        assert_eq!(r_autohide.bottom, 1080);

        // 4. Per-monitor fullscreen isolation helper.
        assert!(is_monitor_fullscreen(right_hmon, &[right_hmon]));
        assert!(!is_monitor_fullscreen(primary_hmon, &[right_hmon]));
        assert!(!is_monitor_fullscreen(0, &[right_hmon]));
    }

    #[test]
    fn maximized_only_dodge_ignores_floating_manual_drag_into_dock_strip() {
        let ctx = DockDodgeContext {
            monitor_rc: ScreenRectPx::new(0, 0, 1920, 1080),
            menubar_height_phys: 28,
            dock_resting_x_range: (660, 1260),
            dock_resting_bar_height_phys: 70,
        };
        let manually_dragged_floating = DodgeWindowCandidate {
            hwnd: 1,
            is_foreground: true,
            is_zoomed: false,
            is_on_primary_monitor: true,
            frame_rect: ScreenRectPx::new(500, 300, 1400, 1075),
        };
        // Floating window dragged into bottom Dock zone must NOT trigger Dock auto-hide!
        assert!(!evaluate_should_dodge_maximized_windows(
            &ctx,
            &[manually_dragged_floating],
            true
        ));

        let maximized = DodgeWindowCandidate {
            is_zoomed: true,
            frame_rect: ScreenRectPx::new(0, 28, 1920, 1080),
            ..manually_dragged_floating
        };
        assert!(evaluate_should_dodge_maximized_windows(&ctx, &[maximized], true));
        assert!(!evaluate_should_dodge_maximized_windows(&ctx, &[maximized], false));
    }

    #[test]
    fn select_next_cycle_window_filters_same_app_non_minimized_non_hidden_non_fullscreen() {
        let candidates = vec![
            CycleWindowCandidate {
                hwnd: 10,
                pid: 100,
                app_id: "code".into(),
                monitor_id: 1,
                is_visible: true,
                is_minimized: false,
                is_hidden: false,
                is_fullscreen: false,
            },
            CycleWindowCandidate {
                hwnd: 20,
                pid: 100,
                app_id: "code".into(),
                monitor_id: 1,
                is_visible: true,
                is_minimized: true, // excluded
                is_hidden: false,
                is_fullscreen: false,
            },
            CycleWindowCandidate {
                hwnd: 30,
                pid: 100,
                app_id: "code".into(),
                monitor_id: 1,
                is_visible: true,
                is_minimized: false,
                is_hidden: true, // excluded
                is_fullscreen: false,
            },
            CycleWindowCandidate {
                hwnd: 40,
                pid: 100,
                app_id: "code".into(),
                monitor_id: 1,
                is_visible: true,
                is_minimized: false,
                is_hidden: false,
                is_fullscreen: true, // excluded
            },
            CycleWindowCandidate {
                hwnd: 50,
                pid: 200,
                app_id: "chrome".into(), // other app excluded
                monitor_id: 1,
                is_visible: true,
                is_minimized: false,
                is_hidden: false,
                is_fullscreen: false,
            },
            CycleWindowCandidate {
                hwnd: 60,
                pid: 100,
                app_id: "code".into(),
                monitor_id: 1,
                is_visible: true,
                is_minimized: false,
                is_hidden: false,
                is_fullscreen: false,
            },
            CycleWindowCandidate {
                hwnd: 70,
                pid: 100,
                app_id: "code".into(),
                monitor_id: 1,
                is_visible: true,
                is_minimized: false,
                is_hidden: false,
                is_fullscreen: false,
            },
        ];

        assert_eq!(select_next_cycle_window(&candidates, 10, false), Some(60));
        assert_eq!(select_next_cycle_window(&candidates, 60, false), Some(70));
        assert_eq!(select_next_cycle_window(&candidates, 70, false), Some(10));
        assert_eq!(select_next_cycle_window(&candidates, 10, true), Some(70));
    }

    #[test]
    fn window_tracker_shell_change_callback_fires_and_followups_cleanly() {
        use std::sync::atomic::AtomicUsize;

        let _serial = LIVE_TRACKER_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_cb = Arc::clone(&hits);
        let tracker = WindowTracker::start_with_all_callbacks(
            |_| {},
            || {},
            move || {
                hits_cb.fetch_add(1, Ordering::AcqRel);
            },
        )
        .expect("WindowTracker::start_with_all_callbacks should succeed");
        assert_ne!(tracker.hwnd, 0);

        unsafe {
            PostMessageW(
                Some(HWND(tracker.hwnd as *mut c_void)),
                WM_TRACKER_SHELL_CHANGE,
                WPARAM(0),
                LPARAM(0),
            )
            .expect("post synthetic WM_TRACKER_SHELL_CHANGE");
        }

        // Expect both the initial ~80ms coalesced notification AND the ~300ms follow-up pass.
        let mut count = 0;
        for _ in 0..30 {
            thread::sleep(Duration::from_millis(25));
            count = hits.load(Ordering::Acquire);
            if count >= 2 {
                break;
            }
        }
        assert!(
            count >= 2,
            "expected coalesced + 300ms follow-up Recycle Bin shell change callbacks, got {count}"
        );
        drop(tracker);
        assert_eq!(
            Arc::strong_count(&hits),
            1,
            "TrackerWindowState and its callback Arcs must be freed when WindowTracker drops"
        );
    }

    #[test]
    fn cached_audio_endpoint_retains_sta_when_outer_sta_guard_drops_early() {
        use windows::Win32::System::Com::{
            APTTYPE, APTTYPE_MAINSTA, APTTYPE_STA, APTTYPEQUALIFIER, APTTYPEQUALIFIER_IMPLICIT_MTA,
            CoGetApartmentType,
        };

        let explicit_apt = || -> Option<APTTYPE> {
            let mut apt = APTTYPE::default();
            let mut qual = APTTYPEQUALIFIER::default();
            unsafe { CoGetApartmentType(&mut apt, &mut qual) }.ok()?;
            (qual != APTTYPEQUALIFIER_IMPLICIT_MTA).then_some(apt)
        };

        thread::spawn(move || {
            assert_eq!(explicit_apt(), None);
            {
                let _outer_sta = ComGuard::init_sta();
                let _ = query_audio_volume_live();
            }
            let retained = explicit_apt()
                .expect("STA refcount must be retained after scoped outer ComGuard::init_sta drops");
            assert!(retained == APTTYPE_STA || retained == APTTYPE_MAINSTA);

            let _ = query_audio_volume_live();
            release_thread_audio_endpoint();
            assert_eq!(
                explicit_apt(),
                None,
                "STA refcount must drop to zero once release_thread_audio_endpoint() runs"
            );
        })
        .join()
        .expect("scoped STA audio endpoint test panicked");
    }

    #[test]
    fn needs_liveness_rescan_detects_closed_window_immediately() {
        let dead_snap = RwLock::new(DockSnapshot {
            apps: vec![DockAppEntry {
                app_id: "ghost.exe".into(),
                title: "Ghost".into(),
                exe_path: None,
                launch_path: None,
                hwnds: vec![0x7FFF_DEAD],
                windows: vec![DockWindowItem {
                    hwnd: 0x7FFF_DEAD,
                    title: "Closed Window".into(),
                    is_active: false,
                    is_minimized: false,
                }],
                is_pinned: false,
                is_running: true,
                is_active: false,
                is_flashing: false,
                unread_count: 0,
                first_seen_seq: 1,
            }],
            foreground: ForegroundInfo::default(),
            revision: 1,
        });
        assert!(
            needs_liveness_rescan(&dead_snap),
            "needs_liveness_rescan must flag dead tracked HWND immediately"
        );
    }

    #[test]
    fn tracker_wnd_proc_survives_reentrant_destroy_and_callback_panic_without_uaf() {
        use std::sync::atomic::{AtomicIsize, AtomicUsize};

        struct DropCanary(Arc<AtomicUsize>);
        impl Drop for DropCanary {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::AcqRel);
            }
        }

        let _serial = LIVE_TRACKER_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());

        let class_name = w!("RuneMacShellWindowTracker");
        let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(tracker_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        unsafe {
            let _ = RegisterClassExW(&wc);
        }

        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class_name,
                w!("TrackerReentrantDestroyTest"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(hinst.into()),
                None,
            )
            .expect("CreateWindowExW(TrackerReentrantDestroyTest)")
        };

        let drops = Arc::new(AtomicUsize::new(0));
        let geom_canary = DropCanary(Arc::clone(&drops));
        let shell_canary = DropCanary(Arc::clone(&drops));
        let geom_panics = Arc::new(AtomicUsize::new(0));
        let geom_panics_cb = Arc::clone(&geom_panics);
        let target_hwnd = Arc::new(AtomicIsize::new(hwnd.0 as isize));
        let target_hwnd_cb = Arc::clone(&target_hwnd);

        let state = Rc::new(TrackerWindowState {
            wm_shellhook: 0,
            snapshot: Arc::new(RwLock::new(DockSnapshot::default())),
            on_change: None,
            on_geometry_change: Some(Arc::new(move || {
                let _ = &geom_canary;
                geom_panics_cb.fetch_add(1, Ordering::AcqRel);
                panic!("synthetic geometry callback panic across tracker_wnd_proc FFI");
            })),
            on_shell_change: Some(Arc::new(move || {
                let _ = &shell_canary;
                let raw = target_hwnd_cb.load(Ordering::Acquire);
                // Re-entrantly send another message AND destroy `hwnd` inside callback while
                // `WM_TRACKER_SHELL_CHANGE` is still on the stack!
                unsafe {
                    let h = HWND(raw as *mut c_void);
                    let _ = tracker_wnd_proc(h, WM_PAINT, WPARAM(0), LPARAM(0));
                    let _ = DestroyWindow(h);
                }
            })),
            on_flash: None,
            refresh_pending: Arc::new(AtomicBool::new(false)),
            inner: RefCell::new(TrackerMutableState {
                pinned: Vec::new(),
                order_tracker: DockOrderTracker::new(),
                flashing_hwnds: HashSet::new(),
                timer_armed: false,
                shell_change_timer_armed: false,
                lifecycle_timer_armed: false,
                lifecycle_trailing_dirty: false,
                frame_coalescer: WinEventFrameCoalescer::default(),
                geometry_coalescer: GeometryCoalescer::default(),
                last_geometry_rects: HashMap::new(),
            }),
        });
        unsafe {
            store_tracker_state(hwnd, state);
        }

        // 1. Panicking `on_geometry_change` inside `extern "system" fn tracker_wnd_proc` must be
        //    caught cleanly without aborting or leaking borrows.
        unsafe {
            let _ = tracker_wnd_proc(hwnd, WM_TRACKER_GEOMETRY, WPARAM(0), LPARAM(0));
            let _ = KillTimer(Some(hwnd), GEOMETRY_TIMER_ID);
        }
        assert_eq!(geom_panics.load(Ordering::Acquire), 1);
        assert_eq!(drops.load(Ordering::Acquire), 0);

        // 2. Re-entrant `DestroyWindow(hwnd)` inside `on_shell_change` must NOT UAF or double-free
        //    when `WM_TRACKER_SHELL_CHANGE` resumes after the callback!
        unsafe {
            let _ = tracker_wnd_proc(hwnd, WM_TRACKER_SHELL_CHANGE, WPARAM(0), LPARAM(0));
            let mut msg = MSG::default();
            while windows::Win32::UI::WindowsAndMessaging::PeekMessageW(
                &mut msg,
                None,
                0,
                0,
                windows::Win32::UI::WindowsAndMessaging::PM_REMOVE,
            )
            .as_bool()
            {}
        }
        assert!(!unsafe { IsWindow(Some(hwnd)) }.as_bool());
        assert_eq!(
            drops.load(Ordering::Acquire),
            2,
            "both callback DropCanaries in TrackerWindowState must drop once after reentrant DestroyWindow"
        );
    }

    #[test]
    fn win_event_window_filter_and_geometry_rect_dedup() {
        // Hidden, minimized (when required), tool windows, and non-APPWINDOW owned windows are ignored.
        assert!(should_ignore_win_event_window(false, false, 0, false, true));
        assert!(should_ignore_win_event_window(true, true, 0, false, true));
        assert!(!should_ignore_win_event_window(true, true, 0, false, false));
        assert!(should_ignore_win_event_window(
            true,
            false,
            WS_EX_TOOLWINDOW.0,
            false,
            true
        ));
        assert!(should_ignore_win_event_window(true, false, 0, true, true));
        assert!(!should_ignore_win_event_window(
            true,
            false,
            WS_EX_APPWINDOW.0,
            true,
            true
        ));
        assert!(!should_ignore_win_event_window(true, false, 0, false, true));

        let mut rects = HashMap::new();
        // First observation records rect and signals change.
        assert_eq!(
            record_geometry_rect_change(&mut rects, 0x100, (10, 20, 810, 620)),
            (true, true)
        );
        // Identical rect (no-op LOCATIONCHANGE noise) is completely suppressed.
        assert_eq!(
            record_geometry_rect_change(&mut rects, 0x100, (10, 20, 810, 620)),
            (false, false)
        );
        // Pure drag translation changes rect without changing size (skips mid-drag PrintWindow).
        assert_eq!(
            record_geometry_rect_change(&mut rects, 0x100, (50, 60, 850, 660)),
            (true, false)
        );
        // Resize / maximize changes both rect and size (triggers Genie pre-capture refresh).
        assert_eq!(
            record_geometry_rect_change(&mut rects, 0x100, (0, 0, 1920, 1080)),
            (true, true)
        );
    }

    #[test]
    fn query_process_exe_and_aumid_cache_returns_consistent_identity_for_self() {
        let self_pid = unsafe { GetCurrentProcessId() };
        let first = query_process_exe_and_aumid(self_pid);
        assert!(first.0.is_some(), "current test process must resolve exe path");
        for _ in 0..10 {
            let next = query_process_exe_and_aumid(self_pid);
            assert_eq!(next, first);
        }
    }

    #[test]
    fn hshell_flash_distinguishes_0x8006_from_plain_redraw_and_emits_on_flash_callback() {
        let _serial = LIVE_TRACKER_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        assert_eq!(HSHELL_FLASH_CODE, 0x8006);
        assert!(is_shell_flash_code(0x8006));
        assert!(!is_shell_flash_code(HSHELL_REDRAW));
        assert!(!is_shell_flash_code(HSHELL_WINDOWACTIVATED));
        assert!(!is_shell_flash_code(HSHELL_RUDEAPPACTIVATED));

        let snap = DockSnapshot {
            apps: vec![
                DockAppEntry {
                    app_id: "chat.app".into(),
                    title: "Chat".into(),
                    exe_path: Some(PathBuf::from(r"C:\Apps\Chat\chat.exe")),
                    launch_path: None,
                    hwnds: vec![0x1111],
                    windows: vec![DockWindowItem {
                        hwnd: 0x1111,
                        title: "Chat".into(),
                        is_active: false,
                        is_minimized: false,
                    }],
                    is_pinned: true,
                    is_running: true,
                    is_active: false,
                    is_flashing: false,
                    unread_count: 0,
                    first_seen_seq: 0,
                },
                DockAppEntry {
                    app_id: "active.app".into(),
                    title: "Active".into(),
                    exe_path: Some(PathBuf::from(r"C:\Apps\Active\active.exe")),
                    launch_path: None,
                    hwnds: vec![0x2222, 0x2223],
                    windows: vec![],
                    is_pinned: false,
                    is_running: true,
                    is_active: true,
                    is_flashing: false,
                    unread_count: 0,
                    first_seen_seq: 1,
                },
            ],
            foreground: ForegroundInfo {
                app_name: "Active".into(),
                window_title: "Active".into(),
                process_name: "active.exe".into(),
                hwnd: 0x2222,
            },
            revision: 1,
        };

        // Background app resolves cleanly with app_id.
        assert_eq!(
            resolve_flash_event_for_snapshot(&snap, 0x1111),
            Some(WindowFlashEvent {
                hwnd: 0x1111,
                app_id: Some("chat.app".into()),
            })
        );
        // Foreground window and sibling window of active app are suppressed.
        assert_eq!(resolve_flash_event_for_snapshot(&snap, 0x2222), None);
        assert_eq!(resolve_flash_event_for_snapshot(&snap, 0x2223), None);
        assert_eq!(resolve_flash_event_for_snapshot(&snap, 0), None);

        // Exercise live `tracker_wnd_proc` dispatch with synthetic `WM_SHELLHOOK`:
        // `HSHELL_REDRAW` (0x0006) must NOT fire `on_flash`, while `HSHELL_FLASH` (0x8006) MUST
        // fire `on_flash` repeatedly even on subsequent pulses while already in `flashing_hwnds`.
        let class_name = w!("RuneMacShellFlashHookTest");
        let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(tracker_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        unsafe {
            let _ = RegisterClassExW(&wc);
        }
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class_name,
                w!("FlashHookTest"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(hinst.into()),
                None,
            )
            .expect("CreateWindowExW(FlashHookTest)")
        };

        let received = Arc::new(Mutex::new(Vec::<WindowFlashEvent>::new()));
        let received_cb = Arc::clone(&received);
        let synthetic_shellhook = WM_USER + 0x555;

        let state = Rc::new(TrackerWindowState {
            wm_shellhook: synthetic_shellhook,
            snapshot: Arc::new(RwLock::new(snap)),
            on_change: None,
            on_geometry_change: None,
            on_shell_change: None,
            on_flash: Some(Arc::new(move |ev: &WindowFlashEvent| {
                received_cb.lock().unwrap().push(ev.clone());
            })),
            refresh_pending: Arc::new(AtomicBool::new(false)),
            inner: RefCell::new(TrackerMutableState {
                pinned: Vec::new(),
                order_tracker: DockOrderTracker::new(),
                flashing_hwnds: HashSet::new(),
                timer_armed: false,
                shell_change_timer_armed: false,
                lifecycle_timer_armed: false,
                lifecycle_trailing_dirty: false,
                frame_coalescer: WinEventFrameCoalescer::default(),
                geometry_coalescer: GeometryCoalescer::default(),
                last_geometry_rects: HashMap::new(),
            }),
        });
        unsafe {
            store_tracker_state(hwnd, Rc::clone(&state));
            // 1. Plain `HSHELL_REDRAW` (0x0006): must NOT fire `on_flash` or mark flashing.
            let _ = tracker_wnd_proc(
                hwnd,
                synthetic_shellhook,
                WPARAM(HSHELL_REDRAW as usize),
                LPARAM(0x1111),
            );
            assert!(received.lock().unwrap().is_empty());
            assert!(!state.inner.borrow().flashing_hwnds.contains(&0x1111));

            // 2. Exact `HSHELL_FLASH` (0x8006) on background window: fires `on_flash` with app_id!
            let _ = tracker_wnd_proc(
                hwnd,
                synthetic_shellhook,
                WPARAM(HSHELL_FLASH_CODE as usize),
                LPARAM(0x1111),
            );
            assert_eq!(received.lock().unwrap().len(), 1);
            assert_eq!(
                received.lock().unwrap()[0],
                WindowFlashEvent {
                    hwnd: 0x1111,
                    app_id: Some("chat.app".into()),
                }
            );
            assert!(state.inner.borrow().flashing_hwnds.contains(&0x1111));

            // 3. Second `HSHELL_FLASH` pulse for the same already-flashing window still notifies
            //    `on_flash` so `shell-app` can evaluate its 5.0s debounce window!
            let _ = tracker_wnd_proc(
                hwnd,
                synthetic_shellhook,
                WPARAM(HSHELL_FLASH_CODE as usize),
                LPARAM(0x1111),
            );
            assert_eq!(received.lock().unwrap().len(), 2);

            // 4. `HSHELL_FLASH` on foreground/active app is suppressed.
            let _ = tracker_wnd_proc(
                hwnd,
                synthetic_shellhook,
                WPARAM(HSHELL_FLASH_CODE as usize),
                LPARAM(0x2222),
            );
            assert_eq!(received.lock().unwrap().len(), 2);

            let _ = KillTimer(Some(hwnd), REFRESH_TIMER_ID);
            let _ = DestroyWindow(hwnd);
        }
    }

    #[test]
    fn dock_order_tracker_merge_with_recents_promotes_in_place_without_shifting_pins() {
        let pinned = vec![PinnedShortcut {
            app_id: "pinned.a".into(),
            title: "Pinned A".into(),
            exe_path: Some(PathBuf::from(r"C:\Apps\A\a.exe")),
            launch_path: PathBuf::from(r"C:\Pins\A.lnk"),
            profile_directory: None,
        }];
        let recents = vec![
            crate::dock_store::RecentAppRecord {
                app_id: "recent.one".into(),
                title: "Recent One".into(),
                exe_path: Some(PathBuf::from(r"C:\Apps\R1\r1.exe")),
                launch_path: Some(PathBuf::from(r"C:\Apps\R1\r1.exe")),
            },
            crate::dock_store::RecentAppRecord {
                app_id: "recent.two".into(),
                title: "Recent Two".into(),
                exe_path: Some(PathBuf::from(r"C:\Apps\R2\r2.exe")),
                launch_path: Some(PathBuf::from(r"C:\Apps\R2\r2.exe")),
            },
        ];

        let mut tracker = DockOrderTracker::new();
        let idle = tracker.merge_with_recents(&pinned, &recents, &[], 0, &HashSet::new());
        assert_eq!(idle.len(), 3);
        assert!(idle[0].is_pinned && !idle[0].is_running);
        assert!(!idle[1].is_pinned && !idle[1].is_running && idle[1].app_id == "recent.one");
        assert!(!idle[2].is_pinned && !idle[2].is_running && idle[2].app_id == "recent.two");

        // Launch `recent.two` -> promotes in-place at index 2 without jumping or duplicating!
        let win_r2 = RunningWindowInfo {
            hwnd: 9002,
            app_id: "recent.two".into(),
            window_aumid: None,
            process_aumid: None,
            title: "Recent Two Window".into(),
            app_name: "Recent Two".into(),
            exe_path: Some(PathBuf::from(r"C:\Apps\R2\r2.exe")),
            profile_directory: None,
            is_minimized: false,
        };
        let win_extra = RunningWindowInfo {
            hwnd: 9003,
            app_id: "unpinned.extra".into(),
            window_aumid: None,
            process_aumid: None,
            title: "Extra".into(),
            app_name: "Extra".into(),
            exe_path: Some(PathBuf::from(r"C:\Apps\Extra\extra.exe")),
            profile_directory: None,
            is_minimized: false,
        };
        let active = tracker.merge_with_recents(
            &pinned,
            &recents,
            &[win_extra, win_r2],
            9002,
            &HashSet::new(),
        );
        assert_eq!(active.len(), 4);
        assert_eq!(active[0].app_id, "pinned.a");
        assert_eq!(active[1].app_id, "recent.one");
        assert!(!active[1].is_running);
        assert_eq!(active[2].app_id, "recent.two");
        assert!(active[2].is_running && active[2].is_active);
        assert_eq!(active[2].hwnds, vec![9002]);
        assert_eq!(active[3].app_id, "unpinned.extra");
        assert!(active[3].is_running && active[3].first_seen_seq > 0);
    }

    #[test]
    fn evaluate_fullscreen_monitor_ids_isolates_monitors_and_rejects_shell_and_maximized() {
        let mon1 = (0, 0, 2560, 1440);
        let mon2 = (2560, 0, 4480, 1080);

        let windows = vec![
            // Primary monitor: ordinary maximized browser (has WS_CAPTION) -> NOT fullscreen.
            FullscreenMonitorWindow {
                hwnd: 1,
                monitor_id: 0x100,
                class_name: "Chrome_WidgetWin_1",
                exe_name: "chrome.exe",
                style: 0x16CF_0000 | WS_CAPTION.0,
                ex_style: 0,
                window_rect: mon1,
                monitor_rect: mon1,
                is_own_process: false,
            },
            // Primary monitor: shell desktop wallpaper covering full monitor -> excluded.
            FullscreenMonitorWindow {
                hwnd: 2,
                monitor_id: 0x100,
                class_name: "WorkerW",
                exe_name: "explorer.exe",
                style: 0x9600_0000,
                ex_style: 0,
                window_rect: mon1,
                monitor_rect: mon1,
                is_own_process: false,
            },
            // Primary monitor: own-process fullscreen overlay -> excluded.
            FullscreenMonitorWindow {
                hwnd: 3,
                monitor_id: 0x100,
                class_name: "RuneShellOverlay",
                exe_name: "shell-app.exe",
                style: 0x9600_0000,
                ex_style: 0,
                window_rect: mon1,
                monitor_rect: mon1,
                is_own_process: true,
            },
            // Secondary monitor: true borderless fullscreen video player -> INCLUDED!
            FullscreenMonitorWindow {
                hwnd: 4,
                monitor_id: 0x200,
                class_name: "mpv",
                exe_name: "mpv.exe",
                style: 0x9600_0000,
                ex_style: 0,
                window_rect: mon2,
                monitor_rect: mon2,
                is_own_process: false,
            },
            // Secondary monitor: duplicate fullscreen window -> deduplicated.
            FullscreenMonitorWindow {
                hwnd: 5,
                monitor_id: 0x200,
                class_name: "UnrealWindow",
                exe_name: "game.exe",
                style: 0x9600_0000,
                ex_style: 0,
                window_rect: mon2,
                monitor_rect: mon2,
                is_own_process: false,
            },
        ];

        assert_eq!(evaluate_fullscreen_monitor_ids(&windows, &[]), vec![0x200]);
        // Ignoring both fullscreen HWNDs on monitor 2 yields empty set cleanly.
        assert!(evaluate_fullscreen_monitor_ids(&windows, &[4, 5]).is_empty());

        // Live call must not panic and must never misclassify own process.
        let _ = fullscreen_monitor_ids();
    }

    #[test]
    fn close_all_windows_closes_visible_and_hidden_live_windows_and_force_quit_protects_self() {
        let _gui_serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        use windows::Win32::UI::WindowsAndMessaging::{SW_SHOWNOACTIVATE, WS_OVERLAPPEDWINDOW};

        unsafe extern "system" fn close_test_wndproc(
            hwnd: HWND,
            msg: u32,
            wparam: WPARAM,
            lparam: LPARAM,
        ) -> LRESULT {
            match msg {
                WM_CLOSE => {
                    unsafe {
                        let _ = DestroyWindow(hwnd);
                    }
                    LRESULT(0)
                }
                _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
            }
        }

        let (tx, rx) = mpsc::channel::<(isize, isize)>();
        let join = thread::spawn(move || {
            let hinst = unsafe { GetModuleHandleW(None) }.unwrap_or_default();
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(close_test_wndproc),
                hInstance: hinst.into(),
                lpszClassName: w!("RuneDockCloseAllTestWnd"),
                ..Default::default()
            };
            unsafe {
                let _ = RegisterClassExW(&wc);
            }
            let h1 = unsafe {
                CreateWindowExW(
                    WS_EX_NOACTIVATE,
                    w!("RuneDockCloseAllTestWnd"),
                    w!("RuneCloseAllTest"),
                    WS_OVERLAPPEDWINDOW,
                    -16_000,
                    -16_000,
                    240,
                    140,
                    None,
                    None,
                    Some(hinst.into()),
                    None,
                )
            }
            .expect("create close test window 1");
            let h2 = unsafe {
                CreateWindowExW(
                    WS_EX_NOACTIVATE,
                    w!("RuneDockCloseAllTestWnd"),
                    w!("RuneCloseAllTest"),
                    WS_OVERLAPPEDWINDOW,
                    -16_000,
                    -15_800,
                    240,
                    140,
                    None,
                    None,
                    Some(hinst.into()),
                    None,
                )
            }
            .expect("create close test window 2");
            unsafe {
                let _ = ShowWindow(h1, SW_SHOWNOACTIVATE);
                let _ = ShowWindow(h2, SW_SHOWNOACTIVATE);
            }
            let _ = tx.send((h1.0 as isize, h2.0 as isize));

            let mut msg = MSG::default();
            while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
                unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                if !unsafe { IsWindow(Some(h1)) }.as_bool()
                    && !unsafe { IsWindow(Some(h2)) }.as_bool()
                {
                    unsafe { PostQuitMessage(0) };
                }
            }
        });

        let (raw1, raw2) = rx.recv_timeout(Duration::from_secs(3)).expect("hwnds");
        let app_id = "test.dock.close_all.live";
        let mut ops = crate::dock_click::Win32WindowActionOps;
        use crate::dock_click::WindowActionOps;
        ops.hide_app_windows(app_id, &[raw2]).expect("hide window 2");
        assert!(!unsafe { IsWindowVisible(HWND(raw2 as *mut c_void)) }.as_bool());

        let entry = DockAppEntry {
            app_id: app_id.to_string(),
            title: "CloseAllTest".to_string(),
            exe_path: None,
            launch_path: None,
            hwnds: vec![raw1],
            windows: vec![DockWindowItem {
                hwnd: raw1,
                title: "CloseAllTest".to_string(),
                is_active: false,
                is_minimized: false,
            }],
            is_pinned: false,
            is_running: true,
            is_active: false,
            is_flashing: false,
            unread_count: 0,
            first_seen_seq: 1,
        };

        // `force_quit_app` MUST refuse to terminate our own shell/test process!
        assert!(force_quit_app(&entry).is_err());
        assert!(crate::controls::is_protected_system_process(Some(Path::new(
            r"C:\Windows\explorer.exe"
        ))));
        assert!(is_uwp_frame_host_process(Some(Path::new(
            r"C:\Windows\System32\ApplicationFrameHost.exe"
        ))));

        // `close_all_windows` must close BOTH the visible window and the app-hidden window!
        close_all_windows(&entry).expect("close_all_windows");
        for _ in 0..40 {
            if !unsafe { IsWindow(Some(HWND(raw1 as *mut c_void))) }.as_bool()
                && !unsafe { IsWindow(Some(HWND(raw2 as *mut c_void))) }.as_bool()
            {
                break;
            }
            thread::sleep(Duration::from_millis(15));
        }
        assert!(!unsafe { IsWindow(Some(HWND(raw1 as *mut c_void))) }.as_bool());
        assert!(!unsafe { IsWindow(Some(HWND(raw2 as *mut c_void))) }.as_bool());
        assert!(crate::dock_click::hidden_app_hwnds(app_id).is_empty());

        let _ = join.join();
        crate::dock_click::clear_app_hidden_hwnds(&[raw1, raw2]);
    }

    #[test]
    fn win11_dock_suite2_four_state_classifier_and_six_gate_exclusions() {
        let mon_a = 0x1001_isize;
        let mon_b = 0x2002_isize;
        let mon_rc_a = (0, 0, 2560, 1440);
        let work_rc_a = (0, 42, 2560, 1440);
        let mon_rc_b = (2560, 0, 4480, 1080);
        let work_rc_b = (2560, 28, 4480, 1080);

        let base = |hwnd: isize, mon: isize, mrc, wrc| MonitorWindowProbe {
            hwnd,
            monitor_id: mon,
            is_visible: true,
            is_iconic: false,
            is_zoomed: false,
            is_foreground: false,
            is_own_process: false,
            cloaked: 0,
            class_name: "Chrome_WidgetWin_1",
            exe_name: "code.exe",
            style: WS_CAPTION.0,
            ex_style: 0,
            raw_window_rect: None,
            frame_rect: wrc,
            monitor_rect: mrc,
            work_rect: wrc,
            is_behind_desktop_or_wallpaper: false,
        };

        // 1. Win+Up maximized window (`top == rc_work.top`) -> Win11MaximizedOrBottomSnap (Dock dodges, MenuBar NOT hidden).
        let mut w_max = base(1, mon_a, mon_rc_a, work_rc_a);
        w_max.is_zoomed = true;
        w_max.is_foreground = true;
        let modes_max = classify_monitor_window_modes(&[w_max.clone()], false, None, &[]);
        assert_eq!(modes_max.get(&mon_a), Some(&MonitorWindowMode::Win11MaximizedOrBottomSnap));
        assert!(!MonitorWindowMode::Win11MaximizedOrBottomSnap.is_fullscreen());

        // 2. Win+Left Aero Snap touching bottom workarea (>= 45% width) -> Win11MaximizedOrBottomSnap.
        let mut w_snap = base(2, mon_a, mon_rc_a, work_rc_a);
        w_snap.frame_rect = (0, 42, 1280, 1440);
        w_snap.is_foreground = true;
        let modes_snap = classify_monitor_window_modes(&[w_snap], false, None, &[]);
        assert_eq!(modes_snap.get(&mon_a), Some(&MonitorWindowMode::Win11MaximizedOrBottomSnap));

        // 2b. Narrow window touching bottom (< 45% width) stays NormalFloating.
        let mut w_narrow = base(3, mon_a, mon_rc_a, work_rc_a);
        w_narrow.frame_rect = (0, 500, 900, 1440);
        w_narrow.is_foreground = true;
        let modes_narrow = classify_monitor_window_modes(&[w_narrow], false, None, &[]);
        assert_eq!(modes_narrow.get(&mon_a), Some(&MonitorWindowMode::NormalFloating));

        // 3. F11 borderless window within +-1px DPI tolerance -> BorderlessFullscreen.
        let mut w_f11 = base(4, mon_a, mon_rc_a, work_rc_a);
        w_f11.style = 0;
        w_f11.frame_rect = (-1, -1, 2560, 1439);
        w_f11.is_foreground = true;
        let modes_f11 = classify_monitor_window_modes(&[w_f11.clone()], false, None, &[]);
        assert_eq!(modes_f11.get(&mon_a), Some(&MonitorWindowMode::BorderlessFullscreen));
        assert!(MonitorWindowMode::BorderlessFullscreen.is_fullscreen());

        // 4. QUNS_RUNNING_D3D_FULL_SCREEN foreground -> ExclusiveD3DFullscreen on that monitor only.
        let w_b_float = {
            let mut b = base(5, mon_b, mon_rc_b, work_rc_b);
            b.frame_rect = (2660, 100, 3800, 900);
            b
        };
        let modes_d3d = classify_monitor_window_modes(&[w_f11, w_b_float], true, None, &[]);
        assert_eq!(modes_d3d.get(&mon_a), Some(&MonitorWindowMode::ExclusiveD3DFullscreen));
        assert_eq!(modes_d3d.get(&mon_b), Some(&MonitorWindowMode::NormalFloating));

        // 5. Six-gate noise exclusions: cloaked UWP ghost, WorkerW / behind wallpaper, WS_EX_TRANSPARENT,
        //    WS_EX_NOACTIVATE|WS_EX_TOOLWINDOW -> 100% ignored (NormalFloating).
        let mut uwp_ghost = base(10, mon_a, mon_rc_a, work_rc_a);
        uwp_ghost.cloaked = 1;
        uwp_ghost.style = 0;
        uwp_ghost.frame_rect = mon_rc_a;
        uwp_ghost.class_name = "ApplicationFrameWindow";

        let mut worker_wp = base(11, mon_a, mon_rc_a, work_rc_a);
        worker_wp.style = 0;
        worker_wp.frame_rect = mon_rc_a;
        worker_wp.class_name = "WorkerW";

        let mut wp_child = base(12, mon_a, mon_rc_a, work_rc_a);
        wp_child.style = 0;
        wp_child.frame_rect = mon_rc_a;
        wp_child.is_behind_desktop_or_wallpaper = true;

        let mut osd_trans = base(13, mon_a, mon_rc_a, work_rc_a);
        osd_trans.style = 0;
        osd_trans.ex_style = WS_EX_TRANSPARENT.0;
        osd_trans.frame_rect = mon_rc_a;

        let mut noact_tool = base(14, mon_a, mon_rc_a, work_rc_a);
        noact_tool.style = 0;
        noact_tool.ex_style = WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0;
        noact_tool.frame_rect = mon_rc_a;

        let modes_noise = classify_monitor_window_modes(
            &[uwp_ghost, worker_wp, wp_child, osd_trans, noact_tool],
            false,
            None,
            &[],
        );
        assert_eq!(modes_noise.get(&mon_a), Some(&MonitorWindowMode::NormalFloating));

        // 6. Secondary fullscreen never hides primary NormalFloating Dock.
        let mut w_b_fs = base(20, mon_b, mon_rc_b, work_rc_b);
        w_b_fs.style = 0;
        w_b_fs.frame_rect = mon_rc_b;
        let w_a_float = {
            let mut a = base(21, mon_a, mon_rc_a, work_rc_a);
            a.frame_rect = (100, 100, 1100, 800);
            a
        };
        let modes_sec = classify_monitor_window_modes(&[w_b_fs, w_a_float], false, None, &[]);
        assert_eq!(modes_sec.get(&mon_b), Some(&MonitorWindowMode::BorderlessFullscreen));
        assert_eq!(modes_sec.get(&mon_a), Some(&MonitorWindowMode::NormalFloating));

        // 7. Clicking empty desktop restores NormalFloating even if background maximized window exists.
        let mut bg_max = w_max;
        bg_max.is_foreground = false;
        let modes_desktop = classify_monitor_window_modes(&[bg_max], false, Some(mon_a), &[]);
        assert_eq!(modes_desktop.get(&mon_a), Some(&MonitorWindowMode::NormalFloating));
    }

    #[test]
    fn foreground_menubar_filter_rejects_snow_shot_zero_rect_tool_noactivate_cloaked_iconic_and_desktop() {
        let valid_app = ForegroundWindowProps {
            is_valid_window: true,
            is_visible: true,
            is_iconic: false,
            cloaked: 0,
            ex_style: 0,
            client_width: 1280,
            client_height: 720,
            window_width: 1296,
            window_height: 759,
            is_own_process: false,
            class_name: "Chrome_WidgetWin_1",
        };
        assert!(is_eligible_foreground_menubar_window(&valid_app));

        // UWP / WinUI valid app window -> eligible
        let valid_uwp = ForegroundWindowProps {
            class_name: "ApplicationFrameWindow",
            ex_style: WS_EX_APPWINDOW.0,
            ..valid_app
        };
        assert!(is_eligible_foreground_menubar_window(&valid_uwp));

        // Snow_shot background hotkey / tray host with 0x0 client rect (even if window rect > 0) -> rejected
        let snow_shot_zero_client = ForegroundWindowProps {
            client_width: 0,
            client_height: 0,
            window_width: 16,
            window_height: 16,
            class_name: "SnowShotHostWindow",
            ..valid_app
        };
        assert!(!is_eligible_foreground_menubar_window(&snow_shot_zero_client));

        // Zero width OR zero height client/window rect -> rejected
        assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
            client_width: 0,
            ..valid_app
        }));
        assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
            client_height: 0,
            ..valid_app
        }));
        assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
            window_width: 0,
            ..valid_app
        }));
        assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
            window_height: 0,
            ..valid_app
        }));

        // WS_EX_TOOLWINDOW (alone or combined with WS_EX_APPWINDOW) -> rejected
        assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
            ex_style: WS_EX_TOOLWINDOW.0,
            ..valid_app
        }));
        assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
            ex_style: WS_EX_TOOLWINDOW.0 | WS_EX_APPWINDOW.0,
            ..valid_app
        }));

        // WS_EX_NOACTIVATE background helper / hotkey host -> rejected
        assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
            ex_style: WS_EX_NOACTIVATE.0,
            ..valid_app
        }));

        // WS_EX_TRANSPARENT click-through overlay -> rejected
        assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
            ex_style: WS_EX_TRANSPARENT.0,
            ..valid_app
        }));

        // DWMWA_CLOAKED != 0 -> rejected
        assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
            cloaked: 1,
            ..valid_app
        }));
        assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
            cloaked: 2,
            ..valid_app
        }));

        // Minimized (`IsIconic`, e.g. minimized Terminal still lingering as foreground) -> rejected
        assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
            is_iconic: true,
            ..valid_app
        }));

        // Invisible (`!IsWindowVisible`) and invalid HWND -> rejected
        assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
            is_visible: false,
            ..valid_app
        }));
        assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
            is_valid_window: false,
            ..valid_app
        }));

        // Own shell process -> rejected
        assert!(!is_eligible_foreground_menubar_window(&ForegroundWindowProps {
            is_own_process: true,
            ..valid_app
        }));

        // Desktop & shell surfaces (`Progman`, `WorkerW`, `SHELLDLL_DefView`, trays) -> rejected
        for shell_cls in [
            "Progman",
            "WorkerW",
            "SHELLDLL_DefView",
            "SysListView32",
            "Shell_TrayWnd",
            "Shell_SecondaryTrayWnd",
            "NotifyIconOverflowWindow",
            "TopLevelWindowForOverflowXamlIsland",
            "XamlExplorerHostIslandWindow",
        ] {
            assert!(
                !is_eligible_foreground_menubar_window(&ForegroundWindowProps {
                    class_name: shell_cls,
                    ..valid_app
                }),
                "shell class `{shell_cls}` must be rejected"
            );
        }

        // Screenshot overlay heuristic also recognizes Snow_shot for fullscreen exclusion.
        assert!(is_screenshot_or_overlay_exe("Snow_shot.exe"));
        assert!(is_screenshot_or_overlay_exe(r"C:\Tools\Snow_shot\snow_shot.exe"));
    }

    #[test]
    fn internal_get_window_text_reads_live_caption_without_sendmessage_hang() {
        let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
        let titled = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!("RuneNonBlockingCaptionTest"),
                WS_POPUP,
                -32000,
                -32000,
                16,
                16,
                None,
                None,
                Some(hinst.into()),
                None,
            )
            .expect("CreateWindowExW titled dummy")
        };
        let empty = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!(""),
                WS_POPUP,
                -32000,
                -32000,
                16,
                16,
                None,
                None,
                Some(hinst.into()),
                None,
            )
            .expect("CreateWindowExW empty dummy")
        };

        assert_eq!(
            read_window_title_nonblocking(titled),
            "RuneNonBlockingCaptionTest"
        );
        assert!(has_window_title_nonblocking(titled));
        assert_eq!(read_window_title_nonblocking(empty), "");
        assert!(!has_window_title_nonblocking(empty));
        assert!(!is_manageable_foreground_window(titled.0 as isize));

        unsafe {
            let _ = DestroyWindow(titled);
            let _ = DestroyWindow(empty);
        }
    }

    #[test]
    fn win_event_frame_coalescer_merges_same_frame_focus_and_minimize_bursts() {
        assert_eq!(WINEVENT_FRAME_COALESCE_MS, 16);
        assert!(is_focus_or_minimize_win_event(EVENT_SYSTEM_MINIMIZESTART));
        assert!(is_focus_or_minimize_win_event(EVENT_SYSTEM_MINIMIZEEND));
        assert!(is_focus_or_minimize_win_event(EVENT_SYSTEM_FOREGROUND));
        assert!(!is_focus_or_minimize_win_event(EVENT_OBJECT_LOCATIONCHANGE));
        assert!(!is_focus_or_minimize_win_event(EVENT_SYSTEM_MOVESIZEEND));

        let mut coalescer = WinEventFrameCoalescer::default();
        assert!(!coalescer.is_timer_armed());
        assert!(!coalescer.has_pending());
        assert_eq!(coalescer.poll_flush(100), None);

        // Same-frame (< 16 ms) burst: MINIMIZESTART @ 100ms, FOREGROUND @ 104ms, MINIMIZEEND @ 111ms,
        // FOREGROUND @ 114ms -> must coalesce into ONE trailing-edge evaluation at >= 116ms without
        // losing final foreground HWND.
        assert!(coalescer.record_event(EVENT_SYSTEM_MINIMIZESTART, 0xA001, 100));
        assert!(coalescer.is_timer_armed());
        assert!(!coalescer.record_event(EVENT_SYSTEM_FOREGROUND, 0xB001, 104));
        assert!(!coalescer.record_event(EVENT_SYSTEM_MINIMIZEEND, 0xA001, 111));
        assert!(!coalescer.record_event(EVENT_SYSTEM_FOREGROUND, 0xB002, 114));

        // Still < 16 ms since frame start (100ms): no premature evaluation yet.
        assert_eq!(coalescer.poll_flush(115), None);

        // Frame boundary reached (116ms): flushes exactly once with all merged flags & final HWND.
        let batch = coalescer
            .poll_flush(116)
            .expect("single trailing-edge batch at 16ms boundary");
        assert_eq!(
            batch,
            CoalescedWinEventBatch {
                foreground: true,
                minimize_start: true,
                minimize_end: true,
                last_foreground_hwnd: 0xB002,
                merged_event_count: 4,
            }
        );
        assert!(batch.has_minimize_transition());
        assert!(!coalescer.is_timer_armed());
        assert_eq!(coalescer.poll_flush(120), None);

        // Next frame event starts cleanly and flushes its final state without loss.
        assert!(coalescer.record_event(EVENT_SYSTEM_FOREGROUND, 0xC003, 120));
        assert_eq!(coalescer.poll_flush(135), None);
        let next = coalescer.poll_flush(136).expect("second frame flush");
        assert!(next.foreground);
        assert!(!next.has_minimize_transition());
        assert_eq!(next.last_foreground_hwnd, 0xC003);
        assert_eq!(next.merged_event_count, 1);
    }

    #[test]
    fn tracker_merges_rapid_minimize_and_foreground_winevents_into_single_callback() {
        use std::sync::atomic::AtomicUsize;

        let _serial = LIVE_TRACKER_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let geo_hits = Arc::new(AtomicUsize::new(0));
        let (geo_tx, geo_rx) = mpsc::channel::<usize>();
        let geo_hits_cb = Arc::clone(&geo_hits);

        let tracker = WindowTracker::start_with_callbacks(
            move |_snap| {},
            move || {
                let n = geo_hits_cb.fetch_add(1, Ordering::AcqRel) + 1;
                let _ = geo_tx.send(n);
            },
        )
        .expect("start tracker");

        let before = geo_hits.load(Ordering::Acquire);
        // Post a rapid < 16ms burst of MINIMIZESTART + FOREGROUND + MINIMIZEEND directly to the
        // tracker host window.
        unsafe {
            let h = Some(HWND(tracker.hwnd as *mut c_void));
            let _ = PostMessageW(
                h,
                WM_TRACKER_WINEVENT,
                WPARAM(EVENT_SYSTEM_MINIMIZESTART as usize),
                LPARAM(0x101),
            );
            let _ = PostMessageW(
                h,
                WM_TRACKER_WINEVENT,
                WPARAM(EVENT_SYSTEM_FOREGROUND as usize),
                LPARAM(0x102),
            );
            let _ = PostMessageW(
                h,
                WM_TRACKER_WINEVENT,
                WPARAM(EVENT_SYSTEM_MINIMIZEEND as usize),
                LPARAM(0x101),
            );
        }

        // Wait for the coalesced trailing-edge evaluation.
        let first = geo_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("expected one coalesced geometry callback");
        assert_eq!(first, before + 1);

        // Confirm no redundant second evaluation fires for the same burst.
        assert!(
            geo_rx.recv_timeout(Duration::from_millis(80)).is_err(),
            "same-frame MINIMIZESTART + FOREGROUND + MINIMIZEEND burst must merge into 1 callback"
        );
        assert_eq!(geo_hits.load(Ordering::Acquire), before + 1);
        drop(tracker);
    }
}

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::time::Instant;
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Shell::NOTIFYICON_VERSION_4;
use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, FindWindowExW, FindWindowW, GWL_EXSTYLE, GW_OWNER, GetClassNameW, GetWindow, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, HWND_MESSAGE, IsIconic, IsWindow, IsWindowVisible, RegisterWindowMessageW};
use windows::core::{BOOL, GUID, PCWSTR, w};
use windows_registry::{CURRENT_USER, Key, Type};
use crate::explorer_guard::find_explorer_primary_tray_hwnd;
use crate::icons::{IconRgba, extract_tray_stage_c_fallback_icon};
use crate::raii::OwnedHandle;
use crate::utf16_slice_to_string;
use crate::window_tracker::normalize_path_key;

use super::core::{compute_tray_frame_hash, downscale_icon_rgba, icon_opaque_ratio, query_default_tray_icon_size_px};
use super::proxy::is_excluded_proxy_exe;
use super::state::format_guid;
use super::types::{AWT_TRAY_CALLBACK_MSG, BLANK_FRAME_HASH, CHROMIUM_TRAY_CALLBACK_MSG, DEFAULT_TRAY_CALLBACK_MSG, ELECTRON_TRAY_CALLBACK_MSG, ExplorerAllowlistedTrayGuid, PNG_MAGIC, QT_TRAY_CALLBACK_MSG, SCITER_TRAY_CALLBACK_MSG, SHELL_TRAY_DATA_SIGNATURE, TAO_TRAY_CALLBACK_MSG, TrayIconEntry, WINFORMS_TRAY_CALLBACK_MSG, classify_explorer_allowlisted_guid, decode_png_bytes_wic, default_tooltip_for_explorer_guid, explorer_tray_is_rendering, find_bluetooth_notification_area_hwnd, fnv1a_hash_bytes, is_bluetooth_notification_area_enabled, is_chinese_ui_language, normalized_guid_string, parse_guid_str, resolve_notify_icon_exe_path};
use super::uia::{ExplorerUiaTrayHint, match_explorer_uia_hint_status, query_explorer_live_uia_tray_hints, send_explorer_rect_probe};

// ---------------------------------------------------------------------------
// Tier 1: Win11 22H2–25H2 `HKCU\Control Panel\NotifyIconSettings` Engine
// ---------------------------------------------------------------------------

pub(super) struct RunningProcessMap {
    pub(super) by_full_path: HashMap<String, Vec<u32>>,
    pub(super) by_file_name: HashMap<String, Vec<u32>>,
}

impl RunningProcessMap {
    pub(super) fn find_pids(&self, resolved_exe: &Path) -> Vec<u32> {
        let norm = normalize_path_key(resolved_exe);
        if !norm.is_empty()
            && let Some(pids) = self.by_full_path.get(&norm)
            && !pids.is_empty()
        {
            return pids.clone();
        }
        if let Some(fname) = resolved_exe.file_name().and_then(|s| s.to_str()) {
            let lower = fname.to_ascii_lowercase();
            if let Some(pids) = self.by_file_name.get(&lower) {
                return pids.clone();
            }
        }
        Vec::new()
    }
}

#[inline]
pub(super) fn process_matches_desktop_session(
    expected_session: Option<u32>,
    queried_session: Option<u32>,
) -> bool {
    let Some(expected) = expected_session else {
        return true;
    };
    if expected == 0 {
        return true;
    }
    matches!(queried_session, Some(actual) if actual == expected)
}

pub(super) fn is_pid_in_current_desktop_session(pid: u32, self_session: Option<u32>) -> bool {
    let mut sess: u32 = 0;
    let queried = unsafe { ProcessIdToSessionId(pid, &mut sess) }.is_ok().then_some(sess);
    process_matches_desktop_session(self_session, queried)
}

pub(super) fn current_desktop_session_id() -> Option<u32> {
    let self_pid = unsafe { GetCurrentProcessId() };
    let mut sess: u32 = 0;
    (unsafe { ProcessIdToSessionId(self_pid, &mut sess) }.is_ok() && sess != 0).then_some(sess)
}

pub(super) fn snapshot_running_processes() -> RunningProcessMap {
    let mut by_full_path: HashMap<String, Vec<u32>> = HashMap::new();
    let mut by_file_name: HashMap<String, Vec<u32>> = HashMap::new();
    let self_pid = unsafe { GetCurrentProcessId() };
    let self_session = current_desktop_session_id();

    if let Some(wts_entries) = crate::raii::enumerate_wts_processes() {
        for entry in wts_entries {
            let pid = entry.pid;
            if pid == 0
                || pid == self_pid
                || !process_matches_desktop_session(self_session, Some(entry.session_id))
            {
                continue;
            }
            if !entry.exe_name_lower.is_empty() {
                by_file_name
                    .entry(entry.exe_name_lower)
                    .or_default()
                    .push(pid);
            }
            if let Some(full) = crate::window_tracker::query_process_exe_and_aumid(pid).0 {
                let norm = normalize_path_key(&full);
                if !norm.is_empty() {
                    by_full_path.entry(norm).or_default().push(pid);
                }
            }
        }
        return RunningProcessMap {
            by_full_path,
            by_file_name,
        };
    }

    let snap = match unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) } {
        Ok(h) => match OwnedHandle::from_raw(h) {
            Some(g) => g,
            None => {
                return RunningProcessMap {
                    by_full_path,
                    by_file_name,
                };
            }
        },
        _ => {
            return RunningProcessMap {
                by_full_path,
                by_file_name,
            };
        }
    };

    let mut pe = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };

    if unsafe { Process32FirstW(snap.0, &mut pe) }.is_ok() {
        loop {
            let pid = pe.th32ProcessID;
            if pid != 0 && pid != self_pid && is_pid_in_current_desktop_session(pid, self_session)
            {
                let exe_name = utf16_slice_to_string(&pe.szExeFile)
                    .trim()
                    .to_ascii_lowercase();
                if !exe_name.is_empty() {
                    by_file_name.entry(exe_name).or_default().push(pid);
                }

                if let Some(full) = crate::window_tracker::query_process_exe_and_aumid(pid).0 {
                    let norm = normalize_path_key(&full);
                    if !norm.is_empty() {
                        by_full_path.entry(norm).or_default().push(pid);
                    }
                }
            }

            pe.dwSize = size_of::<PROCESSENTRY32W>() as u32;
            if unsafe { Process32NextW(snap.0, &mut pe) }.is_err() {
                break;
            }
        }
    }

    RunningProcessMap {
        by_full_path,
        by_file_name,
    }
}

/// Lightweight `(exe_filename_lower -> Vec<pid>)` snapshot using `WTSEnumerateProcessesW`
/// (with `CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS)` + `ProcessIdToSessionId` fallback; zero
/// `OpenProcess`, zero registry or disk I/O) used on idle liveness ticks so elevated / PPL and
/// multi-process / service-backed apps detect individual UI process exits immediately even when
/// a Session-0 Windows Service PID remains running.
pub(super) fn snapshot_running_exe_pids() -> HashMap<String, Vec<u32>> {
    let mut map: HashMap<String, Vec<u32>> = HashMap::new();
    let self_pid = unsafe { GetCurrentProcessId() };
    let self_session = current_desktop_session_id();

    if let Some(wts_entries) = crate::raii::enumerate_wts_processes() {
        for entry in wts_entries {
            let pid = entry.pid;
            if pid != 0
                && pid != self_pid
                && !entry.exe_name_lower.is_empty()
                && process_matches_desktop_session(self_session, Some(entry.session_id))
            {
                map.entry(entry.exe_name_lower).or_default().push(pid);
            }
        }
        return map;
    }

    let snap = match unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) } {
        Ok(h) => match OwnedHandle::from_raw(h) {
            Some(g) => g,
            None => return map,
        },
        _ => return map,
    };
    let mut pe = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    if unsafe { Process32FirstW(snap.0, &mut pe) }.is_ok() {
        loop {
            let pid = pe.th32ProcessID;
            if pid != 0 && pid != self_pid && is_pid_in_current_desktop_session(pid, self_session)
            {
                let exe_name = utf16_slice_to_string(&pe.szExeFile)
                    .trim()
                    .to_ascii_lowercase();
                if !exe_name.is_empty() {
                    map.entry(exe_name).or_default().push(pid);
                }
            }
            pe.dwSize = size_of::<PROCESSENTRY32W>() as u32;
            if unsafe { Process32NextW(snap.0, &mut pe) }.is_err() {
                break;
            }
        }
    }
    map
}

/// Fast zero-`OpenProcess` `PID -> lowercase exe filename` lookup map used when targeting
/// `TaskbarCreated` notifications cleanly without waking `explorer.exe` or `lively*.exe`.
pub(super) fn snapshot_pid_to_exe_name_lower() -> HashMap<u32, String> {
    let mut map = HashMap::new();
    if let Some(wts_entries) = crate::raii::enumerate_wts_processes() {
        for entry in wts_entries {
            if entry.pid != 0 && !entry.exe_name_lower.is_empty() {
                map.insert(entry.pid, entry.exe_name_lower);
            }
        }
        return map;
    }
    let snap = match unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) } {
        Ok(h) => match OwnedHandle::from_raw(h) {
            Some(g) => g,
            None => return map,
        },
        _ => return map,
    };
    let mut pe = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    if unsafe { Process32FirstW(snap.0, &mut pe) }.is_ok() {
        loop {
            let pid = pe.th32ProcessID;
            if pid != 0 {
                let exe_name = utf16_slice_to_string(&pe.szExeFile)
                    .trim()
                    .to_ascii_lowercase();
                if !exe_name.is_empty() {
                    map.insert(pid, exe_name);
                }
            }
            pe.dwSize = size_of::<PROCESSENTRY32W>() as u32;
            if unsafe { Process32NextW(snap.0, &mut pe) }.is_err() {
                break;
            }
        }
    }
    map
}

#[derive(Debug, Clone)]
pub(super) struct CandidateWindow {
    pub(super) hwnd: isize,
    pub(super) class_name: String,
    pub(super) is_message_only: bool,
    pub(super) is_visible: bool,
    pub(super) is_iconic: bool,
    pub(super) has_owner: bool,
    pub(super) has_title: bool,
    pub(super) ex_style: u32,
    pub(super) width: i32,
    pub(super) height: i32,
}

pub(super) fn read_hwnd_class(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) } as usize;
    utf16_slice_to_string(&buf[..len.min(buf.len())])
}

fn record_candidate_hwnd(
    hwnd: HWND,
    is_message_only: bool,
    target_pids: &HashSet<u32>,
    out: &mut HashMap<u32, Vec<CandidateWindow>>,
) {
    if hwnd.0.is_null() {
        return;
    }
    let mut pid: u32 = 0;
    unsafe {
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid == 0 || !target_pids.contains(&pid) {
        return;
    }

    let class_name = read_hwnd_class(hwnd);
    let is_visible = !is_message_only && unsafe { IsWindowVisible(hwnd) }.as_bool();
    let is_iconic = !is_message_only && unsafe { IsIconic(hwnd) }.as_bool();
    let has_owner = !is_message_only
        && unsafe { GetWindow(hwnd, GW_OWNER) }
            .map(|h| !h.0.is_null())
            .unwrap_or(false);
    let has_title = !is_message_only && crate::window_tracker::has_window_title_nonblocking(hwnd);
    let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    let mut rc = RECT::default();
    let (width, height) = if !is_message_only && unsafe { GetWindowRect(hwnd, &mut rc) }.is_ok() {
        ((rc.right - rc.left).max(0), (rc.bottom - rc.top).max(0))
    } else {
        (0, 0)
    };

    let list = out.entry(pid).or_default();
    let raw = hwnd.0 as isize;
    if !list.iter().any(|c| c.hwnd == raw) {
        list.push(CandidateWindow {
            hwnd: raw,
            class_name,
            is_message_only,
            is_visible,
            is_iconic,
            has_owner,
            has_title,
            ex_style,
            width,
            height,
        });
    }
}

/// Enumerates BOTH top-level windows (`EnumWindows`) AND `HWND_MESSAGE` message-only windows
/// (`FindWindowExW(Some(HWND_MESSAGE), ...)`) for all `target_pids` in a single pass.
pub(super) fn collect_process_windows(target_pids: &HashSet<u32>) -> HashMap<u32, Vec<CandidateWindow>> {
    let mut out: HashMap<u32, Vec<CandidateWindow>> = HashMap::new();
    if target_pids.is_empty() {
        return out;
    }

    struct EnumCtx<'a> {
        pids: &'a HashSet<u32>,
        out: &'a mut HashMap<u32, Vec<CandidateWindow>>,
    }

    unsafe extern "system" fn enum_top_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut EnumCtx<'_>) };
        record_candidate_hwnd(hwnd, false, ctx.pids, ctx.out);
        BOOL(1)
    }

    {
        let mut ctx = EnumCtx {
            pids: target_pids,
            out: &mut out,
        };
        unsafe {
            let _ = EnumWindows(
                Some(enum_top_proc),
                LPARAM(&mut ctx as *mut EnumCtx<'_> as isize),
            );
        }
    }

    // Enumerate `HWND_MESSAGE` message-only windows (essential for `tray-icon` / `tao` / Tauri!).
    let mut prev: Option<HWND> = None;
    let mut guard_iters = 0usize;
    while guard_iters < 4096 {
        guard_iters += 1;
        let Ok(child) =
            (unsafe { FindWindowExW(Some(HWND_MESSAGE), prev, PCWSTR::null(), PCWSTR::null()) })
        else {
            break;
        };
        if child.0.is_null() {
            break;
        }
        record_candidate_hwnd(child, true, target_pids, &mut out);
        prev = Some(child);
    }

    out
}

pub(super) fn is_plumbing_window_class(lower: &str) -> bool {
    let t = lower.trim();
    matches!(
        t,
        "ime"
            | "default ime"
            | "msctfime ui"
            | "msime"
            | "uac_inputindicatoroverlaywnd"
            | "uac input indicator"
            | "pseudoconsolewindow"
            | "cicloaderwndclass"
            | "olemainthreadwndclass"
            | "oledeventthreadwndclass"
            | "gdi+ hook window class"
            | "ddeserverwindow"
            | "workerw"
            | "static"
            | "winsock2 async window"
            // Drop shadow of a `#32768` menu / tooltip: pure decoration that trails its
            // owner's rect. Treating it as an activatable popup and calling
            // `SetForegroundWindow` on it takes the foreground away from the `TrackPopupMenu`
            // loop and closes the application's context menu the instant it appears.
            | "sysshadow"
    ) || t.starts_with(".net-broadcasteventwindow")
        || t.contains("inputindicator")
        || t.contains("input indicator")
}

fn huorong_tray_callback_msg(is_usb: bool) -> u32 {
    let msg = unsafe {
        if is_usb {
            RegisterWindowMessageW(w!("WM_HRUSBTRAY"))
        } else {
            RegisterWindowMessageW(w!("WM_HRMAINTRAY"))
        }
    };
    if msg != 0 {
        msg
    } else {
        DEFAULT_TRAY_CALLBACK_MSG
    }
}

pub(super) fn huorong_popblock_tray_callback_msg() -> u32 {
    let msg = unsafe { RegisterWindowMessageW(w!("WM_HRPOPBLOCKTRAY")) };
    if msg != 0 {
        msg
    } else {
        DEFAULT_TRAY_CALLBACK_MSG
    }
}

/// Identifies executables whose primary role is hosting a dedicated system tray icon
/// (e.g. `lghub_system_tray.exe`, `vmware-tray.exe`, `HipsTray.exe`, `RAVCpl64.exe`).
/// Explicitly does NOT match generic background services (`OfficeClickToRun.exe`) or
/// optional-tray security helpers (`ARPProtection.exe`, which may run with `HideTray`).
#[inline]
pub(super) fn is_dedicated_tray_exe(file_name_lower: &str) -> bool {
    matches!(
        file_name_lower,
        "ravcpl64.exe"
            | "ravcpl.exe"
            | "rthdcpl.exe"
            | "rtkauduservice64.exe"
            | "igfxtray.exe"
            | "hkcmd.exe"
            | "nvtray.exe"
    ) || file_name_lower.ends_with("_system_tray.exe")
        || file_name_lower.ends_with("-system-tray.exe")
        || file_name_lower.ends_with("_tray.exe")
        || file_name_lower.ends_with("-tray.exe")
        || file_name_lower.ends_with("tray.exe")
        || file_name_lower.ends_with("trayicon.exe")
}

/// Background service / optional-tray helpers that must NEVER be admitted solely via
/// `explicit_reg_promoted` without live Explorer rect/UIA proof.
#[inline]
fn is_background_non_tray_helper_exe(file_name_lower: &str) -> bool {
    matches!(
        file_name_lower,
        "officeclicktorun.exe"
            | "arpprotection.exe"
            | "svchost.exe"
            | "rundll32.exe"
            | "dllhost.exe"
            | "conhost.exe"
            | "regsvr32.exe"
            | "msiexec.exe"
            | "taskmgr.exe"
    )
}

/// Extended helper-window classifier returning `(priority, callback_message, default_version, authoritative)`.
///
/// `authoritative` is `true` when the window class uniquely identifies a known tray icon message
/// protocol (as opposed to generic `HWND_MESSAGE` or `0x0` hidden helper windows whose actual
/// `uCallbackMessage` may differ from `WM_USER + 1`).
pub(super) fn classify_tray_helper_window_meta(
    class_name: &str,
    is_message_only: bool,
    is_visible: bool,
    width: i32,
    height: i32,
) -> Option<(u8, u32, u32, bool)> {
    let trimmed = class_name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if is_plumbing_window_class(&lower) {
        return None;
    }

    // 1. Rust `tray-icon` crate / Tauri / `tao` (`Clash Verge`, etc.): `WM_USER + 1001` (`0x07E9`)
    if lower == "tray_icon_window" {
        return Some((100, TAO_TRAY_CALLBACK_MSG, 0, true));
    }
    if lower.starts_with("tao_") {
        return Some((88, TAO_TRAY_CALLBACK_MSG, 0, false));
    }

    // 2. Framework-specific tray helper classes with distinct callback messages & protocol versions:
    // - Chromium & modern Electron (`Chrome_StatusTrayWindow`, `Electron_NotifyIconHostWindow` in
    //   `SodaMusic`, Discord, Obsidian, etc.): `WM_APP + 1` (`0x8001`). MUST precede generic
    //   `lower.contains("notifyicon")`!
    if lower == "chrome_statustraywindow"
        || lower == "electron_notifyiconhostwindow"
        || lower.contains("statustray")
    {
        return Some((99, CHROMIUM_TRAY_CALLBACK_MSG, 0, true));
    }
    // - Legacy Electron (`Electron_SystemTrayWindow`): `WM_USER + 2` (`0x0402`)
    if lower == "electron_systemtraywindow" {
        return Some((98, ELECTRON_TRAY_CALLBACK_MSG, 0, true));
    }
    // - Sciter (`SciterTrayCallback`, e.g. `ToDesk`): `0x0FC6`
    if lower == "scitertraycallback" {
        return Some((97, SCITER_TRAY_CALLBACK_MSG, 0, true));
    }
    // - Huorong Security (`HipsTray.exe` -> `HRMAINTRAY` / `HRUSBTRAY`, `PopBlock.exe` ->
    //   `HRPOPBLOCK` / `HRPOPBLOCKWND`): dynamic session-wide `RegisterWindowMessageW(...)`
    if lower == "hrmaintray" {
        return Some((97, huorong_tray_callback_msg(false), 0, true));
    }
    if lower == "hrusbtray" {
        return Some((97, huorong_tray_callback_msg(true), 0, true));
    }
    if lower == "hrpopblock" || lower == "hrpopblockwnd" {
        return Some((97, huorong_popblock_tray_callback_msg(), 0, true));
    }
    // - Windows Bluetooth (`bthprops.cpl` hosted inside `explorer.exe`): non-authoritative so
    //   click forwarding tries UIA first and falls back cleanly to `ms-settings:bluetooth`.
    if lower == "bluetoothnotificationareaiconwindowclass" {
        return Some((96, DEFAULT_TRAY_CALLBACK_MSG, 0, false));
    }
    // - Qt 5/6 `QWindowsSystemTrayIcon` (`QTrayIconMessageWindowClass` / `Qt653QTrayIconMessageWindowClass`
    //   / `QSystemTrayIconSys`): `MYWM_NOTIFYICON = WM_APP + 101` (`0x8065`), `NOTIFYICON_VERSION_4` (`4`)
    if lower.contains("qsystemtrayicon") || lower.contains("qtrayicon") {
        return Some((96, QT_TRAY_CALLBACK_MSG, NOTIFYICON_VERSION_4, true));
    }
    if lower.starts_with("qt") && lower.contains("qwindowtool") && !is_visible && width == 0 && height == 0 {
        return Some((96, QT_TRAY_CALLBACK_MSG, NOTIFYICON_VERSION_4, false));
    }
    // - OpenJDK / JetBrains AWT (`SunAwtTrayIcon` / `SunAwtToolkit`): `WM_AWT_TRAY_NOTIFY` (`0x0B33`)
    if lower == "sunawttrayicon" || lower == "sunawttoolkit" {
        return Some((94, AWT_TRAY_CALLBACK_MSG, 0, true));
    }
    // - .NET Windows Forms hidden `NotifyIcon` helper: `WM_USER + 1024` (`0x0800`).
    //   Marked `authoritative = false` because every WinForms process also creates a `0x0`
    //   `ParkingWindow` with the same `WindowsForms10.Window.*` class prefix even with 0 tray icons.
    if lower.starts_with("windowsforms10.window")
        && (is_message_only || (!is_visible && width == 0 && height == 0))
    {
        return Some((92, WINFORMS_TRAY_CALLBACK_MSG, 0, false));
    }
    // - WPF `Hardcodet.NotifyIcon` / WinUI `H.NotifyIcon` message sinks: `NOTIFYICON_VERSION_4`
    if lower.starts_with("wpftaskbaricon_") || lower.contains("windowmessagesink") {
        return Some((95, DEFAULT_TRAY_CALLBACK_MSG, NOTIFYICON_VERSION_4, true));
    }

    // 3. Explicit Win32 tray helper classes: `WM_USER + 1` (`0x0401`)
    if lower == "tray"
        || lower == "sdl_tray"
        || lower == "wpetraywindow"
        || lower == "tagenttray"
        || lower.contains("trayicon")
        || lower.contains("notifyicon")
        || lower.contains("systray")
        || lower.contains("traywindow")
        || lower.contains("_tray")
        || lower.contains("taskbar_notification")
        || lower.starts_with("hipstray")
        || lower.starts_with("hrtray")
        || lower == "wxwindownr"
        || lower.starts_with("valvesoftware")
        || lower == "vguipopupwindow"
        || lower.starts_with("wechat")
        || lower.starts_with("weixin")
        || lower.contains("traywnd")
    {
        return Some((95, DEFAULT_TRAY_CALLBACK_MSG, 0, true));
    }

    // 4. Generic message-only helper windows (`HWND_MESSAGE`)
    if is_message_only {
        return Some((70, DEFAULT_TRAY_CALLBACK_MSG, 0, false));
    }

    // 5. Hidden `0x0` popup helper windows
    if !is_visible && width == 0 && height == 0 {
        return Some((60, DEFAULT_TRAY_CALLBACK_MSG, 0, false));
    }

    None
}

/// Pure classifier mapping a candidate window's class & geometry to `(priority, callback_message)`
/// when identifying dedicated system tray helper HWNDs.
pub fn classify_tray_helper_window(
    class_name: &str,
    is_message_only: bool,
    is_visible: bool,
    width: i32,
    height: i32,
) -> Option<(u8, u32)> {
    classify_tray_helper_window_meta(class_name, is_message_only, is_visible, width, height)
        .map(|(prio, cb, _, _)| (prio, cb))
}

#[derive(Debug, Clone, Copy)]
pub(super) struct ResolvedTrayOwner {
    pub(super) hwnd: isize,
    pub(super) uid: u32,
    pub(super) callback_message: u32,
    pub(super) version: u32,
    pub(super) rect_probe: ExplorerRectProbeResult,
    pub(super) authoritative_class: bool,
    pub(super) priority: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ExplorerRectSizeProbe {
    NotRegistered,
    CollapsedInOverflow,
    VisibleSize { width: i16, height: i16 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ExplorerRectProbeResult {
    NotRegistered,
    RegisteredInOverflow,
    VisibleOnPrimaryTaskbar {
        x: i32,
        y: i32,
        width: i16,
        height: i16,
    },
}

impl ExplorerRectProbeResult {
    #[inline]
    pub(super) fn is_registered(self) -> bool {
        !matches!(self, Self::NotRegistered)
    }

    #[inline]
    pub(super) fn is_visible_on_primary_taskbar(self) -> bool {
        matches!(self, Self::VisibleOnPrimaryTaskbar { .. })
    }
}

pub(super) fn classify_explorer_rect_size_lresult(sent_ok: bool, res: usize) -> ExplorerRectSizeProbe {
    if !sent_ok || res == 0 || (res as isize) == -1 {
        return ExplorerRectSizeProbe::NotRegistered;
    }
    if res == (u32::MAX as usize) {
        return ExplorerRectSizeProbe::CollapsedInOverflow;
    }
    let width = (res & 0xFFFF) as u16 as i16;
    let height = ((res >> 16) & 0xFFFF) as u16 as i16;
    if width > 0 && height > 0 {
        ExplorerRectSizeProbe::VisibleSize { width, height }
    } else {
        ExplorerRectSizeProbe::NotRegistered
    }
}

pub(super) fn classify_explorer_rect_probe(
    size_probe: ExplorerRectSizeProbe,
    pos_ok: bool,
    pos_res: usize,
    primary_tray_rect: Option<RECT>,
    visible_overflow_rect: Option<RECT>,
) -> ExplorerRectProbeResult {
    match size_probe {
        ExplorerRectSizeProbe::NotRegistered => ExplorerRectProbeResult::NotRegistered,
        ExplorerRectSizeProbe::CollapsedInOverflow => ExplorerRectProbeResult::RegisteredInOverflow,
        ExplorerRectSizeProbe::VisibleSize { width, height } => {
            if !pos_ok || pos_res == 0 || (pos_res as isize) == -1 {
                return ExplorerRectProbeResult::NotRegistered;
            }
            if !(8..=96).contains(&width) || !(8..=96).contains(&height) {
                return ExplorerRectProbeResult::RegisteredInOverflow;
            }
            let x = (pos_res & 0xFFFF) as u16 as i16 as i32;
            let y = ((pos_res >> 16) & 0xFFFF) as u16 as i16 as i32;
            if let Some(ov) = visible_overflow_rect
                && ov.right > ov.left
                && ov.bottom > ov.top
                && x >= ov.left - 2
                && x < ov.right + 2
                && y >= ov.top - 2
                && y < ov.bottom + 2
            {
                return ExplorerRectProbeResult::RegisteredInOverflow;
            }
            if let Some(tr) = primary_tray_rect
                && tr.right > tr.left
                && tr.bottom > tr.top
                && x >= tr.left - 4
                && x < tr.right + 4
                && y >= tr.top - 4
                && y < tr.bottom + 4
            {
                ExplorerRectProbeResult::VisibleOnPrimaryTaskbar {
                    x,
                    y,
                    width,
                    height,
                }
            } else {
                ExplorerRectProbeResult::RegisteredInOverflow
            }
        }
    }
}

/// Guards against Windows builds where `Shell_NotifyIconGetRect` returns the overflow chevron's
/// screen coordinates for every collapsed icon: whenever two or more distinct icons report the
/// exact same `(x, y)` coordinate, downgrade all of them to `RegisteredInOverflow`.
pub(super) fn deduplicate_shared_chevron_rect_coords(probes: &mut [ExplorerRectProbeResult]) {
    let mut coord_counts: HashMap<(i32, i32), usize> = HashMap::new();
    for probe in probes.iter() {
        if let ExplorerRectProbeResult::VisibleOnPrimaryTaskbar { x, y, .. } = *probe {
            *coord_counts.entry((x, y)).or_insert(0) += 1;
        }
    }
    for probe in probes.iter_mut() {
        if let ExplorerRectProbeResult::VisibleOnPrimaryTaskbar { x, y, .. } = *probe
            && coord_counts.get(&(x, y)).copied().unwrap_or(0) >= 2
        {
            *probe = ExplorerRectProbeResult::RegisteredInOverflow;
        }
    }
}

pub(super) fn query_explorer_rect_probe_context(explorer_hwnd: HWND) -> (Option<RECT>, Option<RECT>) {
    let mut tray_rc = RECT::default();
    let primary_tray_rect = if unsafe { GetWindowRect(explorer_hwnd, &mut tray_rc) }.is_ok()
        && tray_rc.right > tray_rc.left
        && tray_rc.bottom > tray_rc.top
    {
        Some(tray_rc)
    } else {
        None
    };

    let visible_overflow_rect = unsafe {
        FindWindowW(w!("TopLevelWindowForOverflowXamlIsland"), PCWSTR::null())
            .ok()
            .filter(|h| !h.0.is_null() && IsWindowVisible(*h).as_bool())
            .and_then(|h| {
                let mut rc = RECT::default();
                (GetWindowRect(h, &mut rc).is_ok() && rc.right > rc.left && rc.bottom > rc.top)
                    .then_some(rc)
            })
    };

    (primary_tray_rect, visible_overflow_rect)
}

/// Builds the exact Win11 x64 `shell32!Shell_NotifyIconGetRect` `WM_COPYDATA(dwData = 3)`
/// `(WPARAM, 40-byte payload)`: `WPARAM` MUST carry `hwnd` (matching `shell32.dll` on Win11 25H2,
/// which passes `WPARAM(0)` only for GUID-only queries where `hwnd == 0`).
#[inline]
pub(super) fn build_explorer_rect_probe_payload(
    hwnd: isize,
    uid: u32,
    guid: GUID,
    msg: u32,
) -> (WPARAM, [u8; 40]) {
    let mut buf = [0u8; 40];
    buf[0..4].copy_from_slice(&SHELL_TRAY_DATA_SIGNATURE.to_le_bytes());
    buf[4..8].copy_from_slice(&msg.to_le_bytes());
    buf[8..12].copy_from_slice(&32u32.to_le_bytes());
    buf[16..20].copy_from_slice(&(hwnd as usize as u32).to_le_bytes());
    buf[20..24].copy_from_slice(&uid.to_le_bytes());
    buf[24..28].copy_from_slice(&guid.data1.to_le_bytes());
    buf[28..30].copy_from_slice(&guid.data2.to_le_bytes());
    buf[30..32].copy_from_slice(&guid.data3.to_le_bytes());
    buf[32..40].copy_from_slice(&guid.data4);
    (WPARAM(hwnd as usize), buf)
}

pub(super) fn probe_explorer_notify_icon_rect_status(
    hwnd: isize,
    uid: u32,
    guid: GUID,
) -> ExplorerRectProbeResult {
    // While we borrow the native tray Explorer's taskbar / flyout are in an artificial state:
    // answer the neutral "registered, not on the taskbar" so no caller ever promotes, drops or
    // evicts an icon because of a layout Explorer only reports while WE present its windows.
    if crate::explorer_guard::is_native_tray_borrowed() {
        return ExplorerRectProbeResult::RegisteredInOverflow;
    }
    let Some(explorer_hwnd) = find_explorer_primary_tray_hwnd() else {
        return ExplorerRectProbeResult::NotRegistered;
    };
    let (primary_tray_rect, visible_overflow_rect) =
        query_explorer_rect_probe_context(explorer_hwnd);

    let probe_raw = |msg: u32| send_explorer_rect_probe(explorer_hwnd, hwnd, uid, guid, msg);

    let (sent_ok, size_res) = probe_raw(2);
    let size_probe = classify_explorer_rect_size_lresult(sent_ok, size_res);
    match size_probe {
        ExplorerRectSizeProbe::NotRegistered => ExplorerRectProbeResult::NotRegistered,
        ExplorerRectSizeProbe::CollapsedInOverflow => ExplorerRectProbeResult::RegisteredInOverflow,
        ExplorerRectSizeProbe::VisibleSize { .. } => {
            let (pos_ok, pos_res) = probe_raw(1);
            classify_explorer_rect_probe(
                size_probe,
                pos_ok,
                pos_res,
                primary_tray_rect,
                visible_overflow_rect,
            )
        }
    }
}

/// Checks whether Explorer currently hosts an icon identified by `guid`, returning whether it is
/// visible directly on `Shell_TrayWnd` or tucked in the overflow menu.
///
/// Important: On Windows, `Shell_NotifyIconGetRect` **ignores** `hWnd` and `uID` whenever
/// `guidItem` is non-zero! Therefore GUID probing must be done once per icon with `hWnd = 0`
/// and NEVER used to distinguish among candidate HWNDs of a process.
fn probe_notify_icon_guid_rect_status(guid: GUID) -> ExplorerRectProbeResult {
    if guid.to_u128() == 0 {
        return ExplorerRectProbeResult::NotRegistered;
    }
    probe_explorer_notify_icon_rect_status(0, 0, guid)
}

pub(super) fn probe_notify_icon_guid_rect(guid: GUID) -> bool {
    probe_notify_icon_guid_rect_status(guid).is_registered()
}

/// Returns the ordered `(candidates, len)` probe sequence for `probe_notify_icon_hwnd_rect_status`:
/// tries `[u]` first when `uid_opt` is `Some(u)` with `u != 0`, then falls back to `[0, 1, 2, 3]`
/// without duplicates so apps whose runtime `uID` drifted from `NotifyIconSettings` still probe.
pub(super) fn rect_probe_uid_candidates(uid_opt: Option<u32>) -> ([u32; 6], usize) {
    match uid_opt {
        Some(u) if u != 0 => {
            let mut out = [0u32; 6];
            out[0] = u;
            let mut len = 1usize;
            for fallback in [0u32, 1, 2, 3] {
                if fallback != u {
                    out[len] = fallback;
                    len += 1;
                }
            }
            (out, len)
        }
        _ => ([0, 1, 2, 3, 100, 101], 6),
    }
}

/// Probes whether `hwnd` directly owns a `(hWnd, uID)` tray icon (with `guidItem = GUID_NULL`),
/// returning the matched `uID` together with its live `Shell_NotifyIconGetRect` status.
pub(super) fn probe_notify_icon_hwnd_rect_status(
    hwnd: HWND,
    uid_opt: Option<u32>,
) -> Option<(u32, ExplorerRectProbeResult)> {
    if crate::explorer_guard::is_native_tray_borrowed() {
        return None; // neutral "unknown" — see `probe_explorer_notify_icon_rect_status`
    }
    let (candidates, len) = rect_probe_uid_candidates(uid_opt);
    for &u in &candidates[..len] {
        let status = probe_explorer_notify_icon_rect_status(hwnd.0 as isize, u, GUID::zeroed());
        if status.is_registered() {
            return Some((u, status));
        }
    }
    None
}

/// Probes whether `hwnd` directly owns a `(hWnd, uID)` tray icon (with `guidItem = GUID_NULL`).
pub(super) fn probe_notify_icon_hwnd_rect(hwnd: HWND, uid_opt: Option<u32>) -> Option<u32> {
    probe_notify_icon_hwnd_rect_status(hwnd, uid_opt).map(|(u, _)| u)
}

pub(super) fn probe_entry_explorer_rect_status(entry: &TrayIconEntry) -> ExplorerRectProbeResult {
    if let Some(guid) = entry.guid.as_deref().and_then(parse_guid_str) {
        return probe_notify_icon_guid_rect_status(guid);
    }
    if entry.hwnd != 0 {
        if entry.uid != 0 {
            return probe_explorer_notify_icon_rect_status(entry.hwnd, entry.uid, GUID::zeroed());
        }
        return probe_notify_icon_hwnd_rect_status(HWND(entry.hwnd as *mut c_void), None)
            .map(|(_, status)| status)
            .unwrap_or(ExplorerRectProbeResult::NotRegistered);
    }
    ExplorerRectProbeResult::NotRegistered
}

pub(super) fn is_entry_registered_in_explorer(entry: &TrayIconEntry) -> bool {
    probe_entry_explorer_rect_status(entry).is_registered()
}

pub(super) fn select_best_tray_helper_candidate(
    pids: &[u32],
    default_uid: u32,
    rect_probe: ExplorerRectProbeResult,
    win_map: &HashMap<u32, Vec<CandidateWindow>>,
) -> Option<ResolvedTrayOwner> {
    let mut best: Option<((u8, bool), ResolvedTrayOwner)> = None;
    for &pid in pids {
        if let Some(cands) = win_map.get(&pid) {
            for c in cands {
                if let Some((prio, cb_msg, ver, auth)) = classify_tray_helper_window_meta(
                    &c.class_name,
                    c.is_message_only,
                    c.is_visible,
                    c.width,
                    c.height,
                ) && best.is_none_or(|(best_key, _)| (prio, auth) > best_key)
                {
                    best = Some((
                        (prio, auth),
                        ResolvedTrayOwner {
                            hwnd: c.hwnd,
                            uid: default_uid,
                            callback_message: cb_msg,
                            version: ver,
                            rect_probe,
                            authoritative_class: auth,
                            priority: prio,
                        },
                    ));
                }
            }
        }
    }
    best.map(|(_, owner)| owner)
}

/// Fallback owner selector strictly for dedicated tray executables (`*_system_tray.exe`,
/// `*-tray.exe`, `ravcpl64.exe`, etc.) whose hidden MFC / WinUI host window may have a non-zero
/// bounding rect (so generic `0x0` classification skipped it). Never selects plumbing classes.
pub(super) fn select_dedicated_tray_fallback_owner(
    pids: &[u32],
    default_uid: u32,
    rect_probe: ExplorerRectProbeResult,
    win_map: &HashMap<u32, Vec<CandidateWindow>>,
) -> Option<ResolvedTrayOwner> {
    let mut best: Option<(u8, ResolvedTrayOwner)> = None;
    for &pid in pids {
        let Some(cands) = win_map.get(&pid) else {
            continue;
        };
        for c in cands {
            let lower = c.class_name.trim().to_ascii_lowercase();
            if lower.is_empty() || is_plumbing_window_class(&lower) {
                continue;
            }
            let prio = if c.is_message_only {
                58
            } else if !c.is_visible {
                54
            } else {
                45
            };
            if best.is_none_or(|(best_prio, _)| prio > best_prio) {
                best = Some((
                    prio,
                    ResolvedTrayOwner {
                        hwnd: c.hwnd,
                        uid: default_uid,
                        callback_message: DEFAULT_TRAY_CALLBACK_MSG,
                        version: 0,
                        rect_probe,
                        authoritative_class: false,
                        priority: prio,
                    },
                ));
            }
        }
    }
    best.map(|(_, owner)| owner)
}

pub(super) fn resolve_owner_from_candidates(
    pids: &[u32],
    uid_opt: Option<u32>,
    guid_opt: Option<GUID>,
    win_map: &HashMap<u32, Vec<CandidateWindow>>,
) -> Option<ResolvedTrayOwner> {
    let guid_rect_probe = guid_opt
        .map(probe_notify_icon_guid_rect_status)
        .unwrap_or(ExplorerRectProbeResult::NotRegistered);
    resolve_owner_from_candidates_with_guid_proof(pids, uid_opt, guid_rect_probe, win_map)
}

fn resolve_owner_from_candidates_with_guid_proof(
    pids: &[u32],
    uid_opt: Option<u32>,
    guid_rect_probe: ExplorerRectProbeResult,
    win_map: &HashMap<u32, Vec<CandidateWindow>>,
) -> Option<ResolvedTrayOwner> {
    let default_uid = uid_opt.unwrap_or(0);

    // 1. Probe non-plumbing candidate windows with `(hWnd, uID)` ONLY (`guidItem = 0`), because
    //    `Shell_NotifyIconGetRect` ignores `hWnd` when `guidItem != 0` and would otherwise falsely
    //    match the first `EnumWindows` window (e.g. `Default IME` or `Chrome_WidgetWin_1`) instead
    //    of the dedicated `HWND_MESSAGE` tray helper (`tray_icon_window`).
    let mut best_verified: Option<((u8, bool), ResolvedTrayOwner)> = None;
    for &pid in pids {
        if let Some(cands) = win_map.get(&pid) {
            for c in cands {
                if is_plumbing_window_class(&c.class_name.to_ascii_lowercase()) {
                    continue;
                }
                let hwnd = HWND(c.hwnd as *mut c_void);
                if let Some((verified_uid, hwnd_rect_probe)) =
                    probe_notify_icon_hwnd_rect_status(hwnd, uid_opt)
                {
                    let (prio, cb_msg, ver, auth) = classify_tray_helper_window_meta(
                        &c.class_name,
                        c.is_message_only,
                        c.is_visible,
                        c.width,
                        c.height,
                    )
                    .unwrap_or((50, DEFAULT_TRAY_CALLBACK_MSG, 0, false));
                    if best_verified.is_none_or(|(best_k, _)| (prio, auth) > best_k) {
                        let effective_probe = if hwnd_rect_probe.is_visible_on_primary_taskbar() {
                            hwnd_rect_probe
                        } else if guid_rect_probe.is_visible_on_primary_taskbar() {
                            guid_rect_probe
                        } else {
                            hwnd_rect_probe
                        };
                        best_verified = Some((
                            (prio, auth),
                            ResolvedTrayOwner {
                                hwnd: c.hwnd,
                                uid: verified_uid,
                                callback_message: cb_msg,
                                version: ver,
                                rect_probe: effective_probe,
                                authoritative_class: auth,
                                priority: prio,
                            },
                        ));
                    }
                }
            }
        }
    }

    if let Some((_, owner)) = best_verified {
        return Some(owner);
    }

    // 2. For GUID-identified icons (or when Shell_TrayWnd is hidden), select the highest-priority
    //    dedicated tray helper window across EnumWindows & HWND_MESSAGE, preserving GUID rect proof.
    select_best_tray_helper_candidate(pids, default_uid, guid_rect_probe, win_map)
}

#[derive(Debug)]
pub(super) struct RawNotifyIconRegEntry {
    pub(super) reg_key: String,
    pub(super) reg_order: u64,
    pub(super) ui_order: Option<usize>,
    pub(super) resolved_exe: PathBuf,
    pub(super) uid: Option<u32>,
    pub(super) icon_guid: Option<String>,
    pub(super) parsed_guid: Option<GUID>,
    pub(super) initial_tooltip: String,
    pub(super) explicit_is_promoted: Option<bool>,
    pub(super) icon_snapshot: Vec<u8>,
}

impl RawNotifyIconRegEntry {
    #[inline]
    pub(super) fn reg_is_promoted(&self) -> bool {
        self.explicit_is_promoted == Some(true)
    }
}

pub(super) fn reg_read_sz(key: &Key, value_name: &str) -> Option<String> {
    let s = key.get_string(value_name).ok()?;
    let trimmed = s.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

pub(super) fn reg_read_dword(key: &Key, value_name: &str) -> Option<u32> {
    key.get_u32(value_name).ok()
}

pub(super) fn reg_read_binary(key: &Key, value_name: &str) -> Vec<u8> {
    let Ok(value) = key.get_value(value_name) else {
        return Vec::new();
    };
    if value.ty() != Type::Bytes || value.is_empty() || value.len() > 512 * 1024 {
        return Vec::new();
    }
    value.to_vec()
}

/// Pure evaluator for Windows global "always show all system tray icons outside overflow" flags:
/// - Windows 11: `HKCU\Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\TrayNotify\SystemTrayChevronVisibility == 0`
/// - Legacy/Win10: `HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\EnableAutoTray == 0`
#[inline]
pub(super) fn resolve_windows_show_all_tray_icons(
    chevron_visibility: Option<u32>,
    enable_auto_tray: Option<u32>,
) -> bool {
    chevron_visibility == Some(0) || enable_auto_tray == Some(0)
}

pub(super) fn is_windows_show_all_tray_icons_enabled() -> bool {
    let read_hkcu_dword = |subkey: &str, value_name: &str| -> Option<u32> {
        let key = CURRENT_USER.open(subkey).ok()?;
        reg_read_dword(&key, value_name)
    };
    let chevron_visibility = read_hkcu_dword(
        r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\TrayNotify",
        "SystemTrayChevronVisibility",
    );
    let enable_auto_tray = read_hkcu_dword(
        r"Software\Microsoft\Windows\CurrentVersion\Explorer",
        "EnableAutoTray",
    );
    resolve_windows_show_all_tray_icons(chevron_visibility, enable_auto_tray)
}

/// Reads the `IconSnapshot` Explorer last wrote for one tray registration straight from
/// `HKCU\Control Panel\NotifyIconSettings` (matched by GUID, else by `UID`), decoded and
/// downscaled to `target_px`. Used when Explorer's COM notification arrives without a live
/// `hIcon`, so the icon shown is the registration's real last tray glyph rather than the
/// executable's generic icon.
pub(super) fn find_notify_icon_snapshot_icon(
    _hwnd: isize,
    uid: u32,
    guid: Option<&str>,
    target_px: u32,
) -> Option<IconRgba> {
    let want_guid = normalized_guid_string(guid);
    let rows = read_all_notify_icon_reg_entries();
    let by_guid = want_guid.as_ref().and_then(|want| {
        rows.iter()
            .find(|r| normalized_guid_string(r.icon_guid.as_deref()).as_ref() == Some(want))
    });
    let row = by_guid.or_else(|| {
        if uid == 0 {
            return None;
        }
        rows.iter().find(|r| r.uid == Some(uid) && r.icon_guid.is_none())
    })?;
    if row.icon_snapshot.len() < PNG_MAGIC.len()
        || &row.icon_snapshot[..PNG_MAGIC.len()] != PNG_MAGIC
    {
        return None;
    }
    let decoded = decode_png_bytes_wic(&row.icon_snapshot).ok()?;
    Some(downscale_icon_rgba(decoded, target_px))
}

/// Parses Windows 11 `HKCU\Control Panel\NotifyIconSettings\UIOrderList` (`REG_BINARY` stream of
/// 8-byte little-endian `u64` subkey IDs) into a `subkey_decimal_id -> 0-based order` lookup map.
pub(super) fn parse_notify_icon_ui_order_list(bytes: &[u8]) -> HashMap<String, usize> {
    let mut map = HashMap::with_capacity(bytes.len() / 8);
    for (idx, chunk) in bytes.as_chunks::<8>().0.iter().enumerate() {
        let raw_id = u64::from_le_bytes(*chunk);
        map.entry(raw_id.to_string()).or_insert(idx);
    }
    map
}

/// Pure resolver combining all Windows 11 tray promotion signals for a `NotifyIconSettings` row:
/// 1. Global Windows "show all tray icons" toggle (`SystemTrayChevronVisibility == 0` / `EnableAutoTray == 0`);
/// 2. Explicit per-subkey `IsPromoted` DWORD (`Some(true)` -> Pinned, `Some(false)` -> Collapsible),
///    so explicit `IsPromoted == 0` demotions are never reverted by stale hidden-`Shell_TrayWnd` rects;
/// 3. When `IsPromoted` is absent (`None`), falls back to sibling subkey `IsPromoted == 1` inheritance
///    or live Explorer primary-taskbar proof (`Shell_TrayWnd` UIA or deduplicated `Shell_NotifyIconGetRect`).
#[inline]
pub(super) fn resolve_effective_nis_promoted(
    explicit_reg: Option<bool>,
    sibling_promoted: bool,
    uia_primary: bool,
    rect_primary: bool,
    show_all_enabled: bool,
) -> bool {
    if show_all_enabled {
        return true;
    }
    match explicit_reg {
        Some(v) => v,
        None => sibling_promoted || uia_primary || rect_primary,
    }
}

pub(super) fn read_all_notify_icon_reg_entries() -> Vec<RawNotifyIconRegEntry> {
    let Ok(root_key) = CURRENT_USER.open(r"Control Panel\NotifyIconSettings") else {
        return Vec::new();
    };
    let ui_order_bytes = reg_read_binary(&root_key, "UIOrderList");
    let ui_order_map = parse_notify_icon_ui_order_list(&ui_order_bytes);
    let Ok(subkeys) = root_key.keys() else {
        return Vec::new();
    };

    let mut entries = Vec::new();
    for (idx, subkey_name) in subkeys.take(512).enumerate() {
        let Ok(sub_key) = root_key.open(&subkey_name) else {
            continue;
        };

        let Some(raw_exe) = reg_read_sz(&sub_key, "ExecutablePath") else {
            continue;
        };
        let resolved_exe = resolve_notify_icon_exe_path(&raw_exe);
        if resolved_exe.as_os_str().is_empty() {
            continue;
        }

        let uid = reg_read_dword(&sub_key, "UID");
        let raw_guid = reg_read_sz(&sub_key, "IconGuid");
        let parsed_guid = raw_guid.as_deref().and_then(parse_guid_str);
        let icon_guid = parsed_guid.as_ref().and_then(format_guid);
        let initial_tooltip = reg_read_sz(&sub_key, "InitialTooltip").unwrap_or_default();
        let explicit_is_promoted = reg_read_dword(&sub_key, "IsPromoted").map(|v| v == 1);
        let icon_snapshot = reg_read_binary(&sub_key, "IconSnapshot");
        let reg_order = subkey_name.parse::<u64>().unwrap_or((idx + 1) as u64);
        let ui_order = ui_order_map.get(&subkey_name).copied();

        entries.push(RawNotifyIconRegEntry {
            reg_key: subkey_name,
            reg_order,
            ui_order,
            resolved_exe,
            uid,
            icon_guid,
            parsed_guid,
            initial_tooltip,
            explicit_is_promoted,
            icon_snapshot,
        });
    }

    entries
}

pub(super) fn sanitize_tray_tooltip(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|&c| {
            !matches!(
                c,
                '\u{200E}'
                    | '\u{200F}'
                    | '\u{202A}'..='\u{202E}'
                    | '\u{2066}'..='\u{2069}'
                    | '\u{FEFF}'
            ) && (c == '\n' || c == '\r' || !c.is_control())
        })
        .collect();
    let lines: Vec<&str> = cleaned
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    lines.join(" · ")
}

pub(super) fn is_excluded_tray_exe(
    file_name_lower: &str,
    icon_guid: Option<&str>,
    is_promoted: bool,
    rect_verified: bool,
) -> bool {
    if file_name_lower.is_empty() || super::is_self_shell_exe(file_name_lower) {
        return true;
    }
    match file_name_lower {
        "explorer.exe" => classify_explorer_allowlisted_guid(icon_guid).is_none(),
        "taskmgr.exe" => !is_promoted && !rect_verified,
        "svchost.exe" | "rundll32.exe" | "dllhost.exe" | "conhost.exe" | "regsvr32.exe"
        | "msiexec.exe" => !is_promoted && !rect_verified,
        _ => false,
    }
}

/// Deduplication key for `HKCU\Control Panel\NotifyIconSettings` live candidates:
/// - `guid:<normalized_guid>` whenever `IconGuid` is present (so `explorer.exe` Bluetooth
///   `{6da68f06-...}` and Safely Remove Hardware `{7820ae78-...}` never collide);
/// - `<norm_exe>#<uid>` whenever `UID` is present (so multi-UID apps never overwrite siblings);
/// - `<norm_exe>` (or `<file_name_lower>`) when neither GUID nor UID is present.
pub(super) fn nis_candidate_dedup_key(
    icon_guid: Option<&str>,
    norm_exe: &str,
    file_name_lower: &str,
    uid: Option<u32>,
) -> String {
    if let Some(g) = normalized_guid_string(icon_guid) {
        return format!("guid:{g}");
    }
    let base = if norm_exe.is_empty() {
        file_name_lower
    } else {
        norm_exe
    };
    if let Some(u) = uid {
        format!("{base}#{u}")
    } else {
        base.to_string()
    }
}

type NisSubkeyIdentity = (Option<u32>, Option<String>);

pub(super) fn build_nis_identity_order_and_promoted_maps(
    raw_entries: &[RawNotifyIconRegEntry],
) -> (HashMap<String, usize>, HashMap<String, bool>) {
    let mut distinct_per_exe: HashMap<String, HashSet<NisSubkeyIdentity>> = HashMap::new();
    for raw in raw_entries {
        let norm_exe = normalize_path_key(&raw.resolved_exe);
        if !norm_exe.is_empty() {
            distinct_per_exe
                .entry(norm_exe)
                .or_default()
                .insert((raw.uid, normalized_guid_string(raw.icon_guid.as_deref())));
        }
    }

    let mut ui_order_by_identity: HashMap<String, usize> = HashMap::new();
    let mut promoted_by_identity: HashMap<String, bool> = HashMap::new();

    for raw in raw_entries {
        let norm_exe = normalize_path_key(&raw.resolved_exe);
        let is_explorer = raw
            .resolved_exe
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("explorer.exe"));
        let single_exe_identity = !is_explorer
            && !norm_exe.is_empty()
            && distinct_per_exe
                .get(&norm_exe)
                .is_some_and(|set| set.len() <= 1);
        let norm_guid = normalized_guid_string(raw.icon_guid.as_deref());

        if let Some(ord) = raw.ui_order {
            if let Some(ref g) = norm_guid {
                ui_order_by_identity
                    .entry(format!("guid:{g}"))
                    .and_modify(|prev| *prev = (*prev).min(ord))
                    .or_insert(ord);
            }
            if !norm_exe.is_empty() {
                if let Some(u) = raw.uid {
                    ui_order_by_identity
                        .entry(format!("exe_uid:{norm_exe}#{u}"))
                        .and_modify(|prev| *prev = (*prev).min(ord))
                        .or_insert(ord);
                }
                if single_exe_identity {
                    ui_order_by_identity
                        .entry(format!("exe:{norm_exe}"))
                        .and_modify(|prev| *prev = (*prev).min(ord))
                        .or_insert(ord);
                }
            }
        }

        if let Some(promo) = raw.explicit_is_promoted {
            if let Some(ref g) = norm_guid {
                promoted_by_identity
                    .entry(format!("guid:{g}"))
                    .and_modify(|prev| *prev |= promo)
                    .or_insert(promo);
            }
            if !norm_exe.is_empty() {
                if let Some(u) = raw.uid {
                    promoted_by_identity
                        .entry(format!("exe_uid:{norm_exe}#{u}"))
                        .and_modify(|prev| *prev |= promo)
                        .or_insert(promo);
                }
                if single_exe_identity {
                    promoted_by_identity
                        .entry(format!("exe:{norm_exe}"))
                        .and_modify(|prev| *prev |= promo)
                        .or_insert(promo);
                }
            }
        }
    }

    (ui_order_by_identity, promoted_by_identity)
}

pub(super) fn lookup_cached_identity_value<T: Copy>(
    map: &HashMap<String, T>,
    guid: Option<&str>,
    exe_name: &str,
    uid: u32,
) -> Option<T> {
    if let Some(g) = normalized_guid_string(guid)
        && let Some(&val) = map.get(&format!("guid:{g}"))
    {
        return Some(val);
    }
    if !exe_name.is_empty() {
        let norm_exe = normalize_path_key(&resolve_notify_icon_exe_path(exe_name));
        if !norm_exe.is_empty() {
            if let Some(&val) = map.get(&format!("exe_uid:{norm_exe}#{uid}")) {
                return Some(val);
            }
            if let Some(&val) = map.get(&format!("exe:{norm_exe}")) {
                return Some(val);
            }
        }
    }
    None
}

#[derive(Clone)]
pub(super) struct NisItemMeta {
    pub(super) is_promoted: bool,
    pub(super) explicit_reg_promoted: Option<bool>,
    pub(super) ui_order: Option<usize>,
    pub(super) rect_verified: bool,
    pub(super) uia_verified: bool,
    pub(super) helper_verified: bool,
    pub(super) dedicated_tray_verified: bool,
    pub(super) has_icon_snapshot: bool,
    pub(super) explorer_allowlisted_guid: Option<ExplorerAllowlistedTrayGuid>,
    pub(super) bluetooth_live_verified: bool,
    /// The exact `ExecutablePath` is running in this session with at least one window and the row
    /// carries an Explorer-written `IconSnapshot`. This is the last-resort liveness proof on XAML-only
    /// trays (Win11 26100+ without `ToolbarWindow32`) whenever Explorer's own rect / UIA answers are
    /// unavailable because our shell keeps `Shell_TrayWnd` hidden.
    pub(super) process_live_verified: bool,
    pub(super) entry: TrayIconEntry,
}

#[inline]
pub(super) fn should_include_unmatched_nis_item(
    strict_live_only: bool,
    _explorer_reachable: bool,
    meta: &NisItemMeta,
) -> bool {
    // Allowlisted `explorer.exe` user-system GUIDs enforce dedicated ghost-free liveness gates:
    // - Safely Remove Hardware (`{7820ae78-...}`): strictly requires `rect_verified || uia_verified`
    //   so no ghost appears when no removable USB device is attached.
    // - Bluetooth (`{6da68f06-...}`): requires `rect_verified || uia_verified || bluetooth_live_verified`
    //   (`HKCU\Control Panel\Bluetooth\"Notification Area Icon" != 0` AND live
    //   `BluetoothNotificationAreaIconWindowClass` HWND).
    if let Some(kind) = meta.explorer_allowlisted_guid {
        return match kind {
            ExplorerAllowlistedTrayGuid::SafelyRemoveHardware => {
                meta.rect_verified || meta.uia_verified
            }
            ExplorerAllowlistedTrayGuid::Bluetooth => {
                meta.rect_verified || meta.uia_verified || meta.bluetooth_live_verified
            }
        };
    }
    if !strict_live_only {
        return true;
    }
    if meta.rect_verified || meta.uia_verified {
        return true;
    }
    let file_name_lower = Path::new(&meta.entry.exe_name)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    // Background / optional-tray helpers (`ARPProtection.exe` with `HideTray`, `OfficeClickToRun.exe`,
    // etc.) MUST require direct Explorer rect/UIA proof and never sneak in via helper-window or
    // promoted fallbacks.
    if is_background_non_tray_helper_exe(&file_name_lower) {
        return false;
    }
    // Do NOT discard `helper_verified` when `explorer_reachable == true`: hiding `Shell_TrayWnd`
    // (`SW_HIDE`) or keeping Win11's overflow island closed causes `GetScreenRectFromXamlElement`
    // and UIA to return empty even for active tray icons (`clash-verge`, `SodaMusic`, `HipsTray`,
    // `Antigravity`, `PopBlock`).
    if meta.helper_verified || meta.dedicated_tray_verified {
        return true;
    }
    // Last resort: the owning process is alive with windows and Explorer recorded an icon snapshot for
    // this row. Never let an active icon vanish merely because no helper-window heuristic knows its
    // framework class (e.g. Antigravity) or because the hidden native tray cannot be rect-probed.
    if meta.process_live_verified {
        return true;
    }
    meta.explicit_reg_promoted == Some(true)
        && (meta.entry.hwnd != 0 || meta.has_icon_snapshot)
}

/// Identity key of one registry row: `guid:<IconGuid>` when Explorer registered the icon by
/// GUID (explorer's own volume / network / power / Bluetooth icons all share `uid == 0`, so
/// the executable + uid pair would wrongly collapse them into one), else
/// `exe_uid:<normalized exe>#<uid>`.
fn nis_row_keys(entry: &TrayIconEntry) -> Vec<String> {
    if let Some(g) = normalized_guid_string(entry.guid.as_deref()).filter(|g| !g.is_empty()) {
        return vec![format!("guid:{g}")];
    }
    let norm_exe = normalize_path_key(Path::new(&entry.exe_name));
    if norm_exe.is_empty() {
        Vec::new()
    } else {
        vec![format!("exe_uid:{norm_exe}#{}", entry.uid)]
    }
}

/// How "alive" a registry row is. Higher wins a duplicate group: Explorer-verified
/// (rect / UIA) > live owner window > process running > Bluetooth notification icon live. Pure
/// in-memory / `IsWindow` work only: it runs on every commit on the tracker thread.
fn nis_row_liveness(meta: &NisItemMeta) -> u8 {
    let owner_alive = meta.entry.hwnd != 0
        && unsafe { IsWindow(Some(HWND(meta.entry.hwnd as *mut c_void))) }.as_bool();
    (u8::from(meta.rect_verified || meta.uia_verified) << 1)
        | (u8::from(owner_alive) << 2)
        | (u8::from(meta.process_live_verified) << 3)
        | (u8::from(meta.bluetooth_live_verified) << 4)
}

/// Live registrations that [`classify_nis_rows`] compares registry rows against.
#[derive(Default)]
pub(super) struct NisDedupeContext {
    /// `(hwnd, uid)` of visible proxy records that were registered WITHOUT a GUID.
    pub(super) proxy_slots: HashSet<(isize, u32)>,
    /// Normalized GUIDs of visible proxy records.
    pub(super) proxy_guids: HashSet<String>,
    /// `(lowercased executable file name, uid)` of visible proxy records registered WITHOUT a
    /// GUID. Registry paths are not always full paths (WeChat's row is literally `Weixin.exe`),
    /// so the executable is bridged by file name rather than by normalized path.
    pub(super) proxy_exe_uids: HashSet<(String, u32)>,
    /// Lowercased executable file names of visible proxy records.
    pub(super) proxy_file_names: HashSet<String>,
    /// Normalized executable paths of visible proxy records.
    pub(super) proxy_exes: HashSet<String>,
    /// Registry rows Explorer verified (rect / UIA) during the latest scan that ran while its
    /// native tray was rendering. Kept across the blind rescans that follow (hidden
    /// `Shell_TrayWnd` => every probe answers "not registered") so a verdict is never undone.
    pub(super) explorer_verified_ids: HashSet<String>,
}

/// Decides, for every `NotifyIconSettings` row, whether it describes a tray icon of its own.
/// Returns one verdict per row: `None` keeps it, `Some(reason)` drops it.
///
/// Explorer never deletes a registry row. Every re-registration under a new identity (a fresh
/// GUID after an application update, the executable's path after a driver upgrade, a second
/// copy in another directory) appends a row while the previous one survives, and as long as the
/// executable keeps running the stale row passes every per-executable liveness gate. Each stale
/// row then rendered as a second copy of the application's live icon. A row therefore has to
/// prove that it is a registration of its OWN:
///
/// * **Rule 1 — identity**: rows sharing `IconGuid` (or normalized executable + `UID`) are one
///   icon; the most alive row wins.
/// * **Rule 2 — slot**: Explorer identifies a GUID-less icon by `(hwnd, uid)` alone, so two
///   GUID-less rows resolving to the same slot are one icon (`douyin_tray` 8.8.0 / 8.0.0).
/// * **Rule 3 — GUID ghosts**: a GUID row is live only while Explorer answers for that GUID or
///   the application re-registered exactly this GUID through our proxy. Otherwise it is a stale
///   registration that merely shares the window (and `uid`) of a live icon — WeChat keeps one
///   such row per historical GUID beside its live `(hwnd, 0)` icon. The mirror image (a stale
///   GUID-less row beside a GUID icon Explorer verified in the same slot) is dropped as well.
/// * **Rule 4 — fingerprint**: rows of DIFFERENT executables with the same `UID`, tooltip and
///   icon pixels are one icon whose executable moved (DriverStore `NVDisplay.Container.exe` to
///   `NVIDIA Corporation\NvContainer\nvcontainer.exe`); both processes keep running.
/// * **Rule 5 — windowless ghosts**: a row with no proof and no owner window at all is dropped
///   once its executable has a verified row or a live proxy record.
///
/// `explorer.exe` rows are reduced elsewhere to the allowlisted user-facing GUIDs.
pub(super) fn classify_nis_rows(
    items: &[NisItemMeta],
    ctx: &NisDedupeContext,
) -> Vec<Option<&'static str>> {
    let n = items.len();
    let mut verdict = vec![None; n];
    let owner_alive = |m: &NisItemMeta| {
        m.entry.hwnd != 0
            && unsafe { IsWindow(Some(HWND(m.entry.hwnd as *mut c_void))) }.as_bool()
    };
    let file_name = |m: &NisItemMeta| -> String {
        Path::new(&m.entry.exe_name)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
    };
    let guid = |m: &NisItemMeta| {
        normalized_guid_string(m.entry.guid.as_deref()).filter(|g| !g.is_empty())
    };
    let slot = |m: &NisItemMeta| (m.entry.hwnd, m.entry.uid);
    // Represented by a proxy record of the SAME identity: a GUID row only by a record carrying
    // that GUID (a GUID-less record in the same slot is a different, live icon), a GUID-less row
    // by a GUID-less record in the same slot.
    let proxied = |m: &NisItemMeta| match guid(m) {
        Some(g) => ctx.proxy_guids.contains(&g),
        None => m.entry.hwnd != 0 && ctx.proxy_slots.contains(&slot(m)),
    };
    let proven = |m: &NisItemMeta| proxied(m) || ctx.explorer_verified_ids.contains(&m.entry.id);
    let scores: Vec<u8> = items.iter().map(nis_row_liveness).collect();
    let loses_to = |i: usize, j: usize| scores[j] > scores[i] || (scores[j] == scores[i] && j < i);

    // Rule 1 — one row per identity.
    let keys: Vec<Vec<String>> = items.iter().map(|m| nis_row_keys(&m.entry)).collect();
    for i in 0..n {
        if keys[i].is_empty() {
            continue;
        }
        for j in 0..n {
            if i == j || keys[j].is_empty() {
                continue;
            }
            if keys[i].iter().any(|k| keys[j].contains(k)) && loses_to(i, j) {
                verdict[i] = Some("DuplicateIdentity");
                break;
            }
        }
    }

    // Rule 2 — one GUID-less row per `(hwnd, uid)` slot.
    for i in 0..n {
        if verdict[i].is_some() || guid(&items[i]).is_some() || items[i].entry.hwnd == 0 {
            continue;
        }
        for j in 0..n {
            if i == j || verdict[j].is_some() || guid(&items[j]).is_some() {
                continue;
            }
            if slot(&items[j]) == slot(&items[i]) && loses_to(i, j) {
                verdict[i] = Some("DuplicateSlot");
                break;
            }
        }
    }

    // Rule 3 — GUID ghosts beside a live icon of the same slot / executable.
    let non_guid_slots: HashSet<(isize, u32)> = items
        .iter()
        .enumerate()
        .filter(|(i, m)| verdict[*i].is_none() && guid(m).is_none() && m.entry.hwnd != 0)
        .map(|(_, m)| slot(m))
        .collect();
    let verified_guid_slots: HashSet<(isize, u32)> = items
        .iter()
        .enumerate()
        .filter(|(i, m)| verdict[*i].is_none() && guid(m).is_some() && proven(m) && m.entry.hwnd != 0)
        .map(|(_, m)| slot(m))
        .collect();
    for i in 0..n {
        let m = &items[i];
        if !verdict[i].is_none() || m.entry.hwnd == 0 {
            continue;
        }
        match guid(m) {
            Some(_) if proven(m) => {}
            Some(_) => {
                let occupied =
                    ctx.proxy_slots.contains(&slot(m)) || non_guid_slots.contains(&slot(m));
                let same_proxy_exe = ctx.proxy_exe_uids.contains(&(file_name(m), m.entry.uid));
                if occupied || same_proxy_exe {
                    verdict[i] = Some("GuidGhostOfOccupiedSlot");
                }
            }
            None if !proven(m) && verified_guid_slots.contains(&slot(m)) => {
                verdict[i] = Some("GhostOfVerifiedGuidSlot");
            }
            None => {}
        }
    }

    // Rule 4 — one icon per fingerprint across executables.
    let mut groups: HashMap<(u32, String, u64), Vec<usize>> = HashMap::new();
    for (i, m) in items.iter().enumerate() {
        if !verdict[i].is_none()
            || m.entry.tooltip.trim().is_empty()
            || m.entry.icon.is_none()
            || m.entry.frame_hash == BLANK_FRAME_HASH
        {
            continue;
        }
        groups
            .entry((m.entry.uid, m.entry.tooltip.trim().to_string(), m.entry.frame_hash))
            .or_default()
            .push(i);
    }
    for (_, members) in groups {
        if members.len() < 2 {
            continue;
        }
        let paths: HashSet<String> = members
            .iter()
            .map(|&i| normalize_path_key(Path::new(&items[i].entry.exe_name)))
            .collect();
        // Same executable: already one identity (rule 1). Every member verified live: mirror
        // Explorer and keep them all.
        if paths.len() < 2 || members.iter().all(|&i| proven(&items[i])) {
            continue;
        }
        let winner = members
            .iter()
            .copied()
            .max_by_key(|&i| (scores[i], usize::MAX - i))
            .unwrap_or(members[0]);
        for &i in &members {
            if i != winner {
                verdict[i] = Some("DuplicateFingerprint");
            }
        }
    }

    // Rule 5 — windowless ghosts of an executable that has a verified row or a proxy record.
    let file_names_with_proof: HashSet<String> = items
        .iter()
        .enumerate()
        .filter(|(i, m)| verdict[*i].is_none() && proven(m))
        .map(|(_, m)| file_name(m))
        .chain(ctx.proxy_file_names.iter().cloned())
        .filter(|f| !f.is_empty())
        .collect();
    let exes_with_proof: HashSet<String> = items
        .iter()
        .enumerate()
        .filter(|(i, m)| verdict[*i].is_none() && proven(m))
        .map(|(_, m)| normalize_path_key(Path::new(&m.entry.exe_name)))
        .chain(ctx.proxy_exes.iter().cloned())
        .filter(|e| !e.is_empty())
        .collect();
    for i in 0..n {
        let m = &items[i];
        if !verdict[i].is_none() || proven(m) || owner_alive(m) {
            continue;
        }
        let f = file_name(m);
        let e = normalize_path_key(Path::new(&m.entry.exe_name));
        if (!f.is_empty() && file_names_with_proof.contains(&f))
            || (!e.is_empty() && exes_with_proof.contains(&e))
        {
            verdict[i] = Some("WindowlessGhost");
        }
    }
    verdict
}

thread_local! {
    static LOGGED_NIS_MERGE_DROPS: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Diagnostics only: registry rows the commit-time re-judgement drops because of the proxy
/// records that exist right now (e.g. stale GUID rows ghosted by a live `NIM_ADD`). Logged once
/// per changed set so the 120 ms tracker cadence never spams.
pub(super) fn log_nis_merge_drops(items: &[NisItemMeta], verdicts: &[Option<&'static str>]) {
    let dropped: Vec<String> = items
        .iter()
        .zip(verdicts)
        .filter_map(|(m, v)| v.map(|r| format!("{}:{r}", m.entry.id)))
        .collect();
    LOGGED_NIS_MERGE_DROPS.with(|cell| {
        let mut logged = cell.borrow_mut();
        if *logged != dropped {
            if !dropped.is_empty() {
                crate::logger::log_info(format!("tray nis commit-time drops: {dropped:?}"));
            }
            *logged = dropped;
        }
    });
}

/// Keeps ONE registry row per tray icon — see [`classify_nis_rows`] — and drops Explorer's own
/// non-user-facing icons (volume `{7820AE73-…}`, network `{7820AE74-…}`, power `{7820AE75-…}`,
/// already rendered by the MenuBar's own status area).
pub(super) fn dedupe_nis_rows(items: Vec<NisItemMeta>, ctx: &NisDedupeContext) -> Vec<NisItemMeta> {
    let verdicts = classify_nis_rows(&items, ctx);
    items
        .into_iter()
        .zip(verdicts)
        .filter(|(meta, v)| {
            v.is_none() && !is_excluded_proxy_exe(&meta.entry.exe_name, meta.entry.guid.as_deref())
        })
        .map(|(meta, _)| meta)
        .collect()
}
pub(super) struct NisScanOutput {
    pub(super) items: Vec<NisItemMeta>,
    pub(super) ui_order_by_identity: HashMap<String, usize>,
    pub(super) promoted_by_identity: HashMap<String, bool>,
    pub(super) known_exe_names: HashSet<String>,
    pub(super) live_exe_names: HashSet<String>,
    pub(super) live_pids: HashSet<u32>,
    pub(super) live_guids: HashSet<String>,
    pub(super) active_path_keys: HashSet<String>,
    pub(super) explorer_reachable: bool,
    /// `true` when Explorer's own XAML tray was rendering for the whole scan, i.e. its
    /// `Shell_NotifyIconGetRect` / UIA answers are real. While our shell keeps `Shell_TrayWnd`
    /// hidden every probe answers "not registered" and no verdict may be drawn from them.
    pub(super) probes_honest: bool,
    pub(super) uia_hints: Vec<ExplorerUiaTrayHint>,
    pub(super) show_all_tray_icons: bool,
}

pub(super) fn enumerate_notify_icon_settings_cached(
    png_cache: &mut HashMap<u64, IconRgba>,
    path_icon_cache: &mut HashMap<String, Option<IconRgba>>,
    icon_target_px: u32,
) -> NisScanOutput {
    let explorer_reachable = find_explorer_primary_tray_hwnd().is_some();
    let probes_honest = explorer_tray_is_rendering();
    let show_all_tray_icons = is_windows_show_all_tray_icons_enabled();
    let raw_entries = read_all_notify_icon_reg_entries();
    let (ui_order_by_identity, promoted_by_identity) =
        build_nis_identity_order_and_promoted_maps(&raw_entries);
    if raw_entries.is_empty() {
        png_cache.clear();
        let uia_hints = if explorer_reachable && !crate::explorer_guard::is_native_tray_borrowed() {
            query_explorer_live_uia_tray_hints()
        } else {
            Vec::new()
        };
        return NisScanOutput {
            items: Vec::new(),
            ui_order_by_identity,
            promoted_by_identity,
            known_exe_names: HashSet::new(),
            live_exe_names: HashSet::new(),
            live_pids: HashSet::new(),
            live_guids: HashSet::new(),
            active_path_keys: HashSet::new(),
            explorer_reachable,
            probes_honest,
            uia_hints,
            show_all_tray_icons,
        };
    }

    let proc_map = snapshot_running_processes();

    // Match each registry record to live running PIDs first. Only admit non-running entries into
    // `known_exe_names` when they are not excluded background system helpers, and defer admitting
    // running entries into `known_exe_names` until after `is_excluded_tray_exe` succeeds.
    let mut live_candidates: Vec<(
        RawNotifyIconRegEntry,
        String,
        Option<ExplorerAllowlistedTrayGuid>,
        Vec<u32>,
    )> = Vec::new();
    let mut all_pids = HashSet::new();
    let mut known_exe_names = HashSet::new();
    let mut live_guids = HashSet::new();

    for entry in raw_entries {
        let file_name_lower = entry
            .resolved_exe
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if file_name_lower.is_empty() || super::is_self_shell_exe(&file_name_lower) {
            continue;
        }
        let explorer_allowlisted = if file_name_lower == "explorer.exe" {
            let Some(kind) = classify_explorer_allowlisted_guid(entry.icon_guid.as_deref()) else {
                continue;
            };
            Some(kind)
        } else {
            None
        };
        let pids = proc_map.find_pids(&entry.resolved_exe);
        if pids.is_empty() {
            if explorer_allowlisted.is_none()
                && !is_excluded_tray_exe(
                    &file_name_lower,
                    entry.icon_guid.as_deref(),
                    entry.reg_is_promoted(),
                    false,
                )
            {
                known_exe_names.insert(file_name_lower);
            }
            continue;
        }
        // Skip adding `explorer.exe` PIDs to generic `collect_process_windows` scans: allowlisted
        // Explorer GUIDs use targeted O(1) class lookup (`BluetoothNotificationAreaIconWindowClass`)
        // and GUID rect/UIA probes so we never iterate hundreds of Explorer shell/folder HWNDs.
        if explorer_allowlisted.is_none() {
            for &p in &pids {
                all_pids.insert(p);
            }
        }
        live_candidates.push((entry, file_name_lower, explorer_allowlisted, pids));
    }

    let compute_filename_liveness = |known: &HashSet<String>| -> (HashSet<String>, HashSet<u32>) {
        let mut live_exes = HashSet::new();
        let mut live_pids_by_name = HashSet::new();
        for exe in known {
            if let Some(pids) = proc_map.by_file_name.get(exe) {
                live_exes.insert(exe.clone());
                for &p in pids {
                    live_pids_by_name.insert(p);
                }
            }
        }
        (live_exes, live_pids_by_name)
    };

    if live_candidates.is_empty() {
        png_cache.clear();
        let (live_exe_names, live_pids) = compute_filename_liveness(&known_exe_names);
        let uia_hints = if explorer_reachable && !crate::explorer_guard::is_native_tray_borrowed() {
            query_explorer_live_uia_tray_hints()
        } else {
            Vec::new()
        };
        return NisScanOutput {
            items: Vec::new(),
            ui_order_by_identity,
            promoted_by_identity,
            known_exe_names,
            live_exe_names,
            live_pids,
            live_guids,
            active_path_keys: HashSet::new(),
            explorer_reachable,
            probes_honest,
            uia_hints,
            show_all_tray_icons,
        };
    }

    let win_map = collect_process_windows(&all_pids);
    let uia_hints = query_explorer_live_uia_tray_hints();
    let is_zh = is_chinese_ui_language();

    // Score & deduplicate multiple historical NotifyIconSettings keys per distinct `(guid | exe#uid)`.
    struct ScoredCandidate {
        score: (bool, bool, bool, bool, bool, bool, bool, bool, u64),
        rect_probe: ExplorerRectProbeResult,
        uia_verified: bool,
        uia_primary: bool,
        helper_verified: bool,
        dedicated_tray_verified: bool,
        has_icon_snapshot: bool,
        explorer_allowlisted_guid: Option<ExplorerAllowlistedTrayGuid>,
        bluetooth_live_verified: bool,
        process_live_verified: bool,
        raw: RawNotifyIconRegEntry,
        owner: Option<ResolvedTrayOwner>,
        dedup_key: String,
    }

    let mut best_by_exe: HashMap<String, ScoredCandidate> = HashMap::new();
    let mut sibling_promoted_by_dedup: HashMap<String, bool> = HashMap::new();

    for (raw, file_name_lower, explorer_allowlisted, pids) in live_candidates {
        let guid_rect_probe = raw
            .parsed_guid
            .map(probe_notify_icon_guid_rect_status)
            .unwrap_or(ExplorerRectProbeResult::NotRegistered);

        let (owner, helper_ok, dedicated_tray_verified, bluetooth_live_verified) =
            if let Some(kind) = explorer_allowlisted {
                match kind {
                    ExplorerAllowlistedTrayGuid::Bluetooth => {
                        let bt_hwnd = find_bluetooth_notification_area_hwnd(&pids);
                        let bt_live =
                            is_bluetooth_notification_area_enabled() && bt_hwnd.is_some();
                        let bt_owner = bt_hwnd.map(|h| ResolvedTrayOwner {
                            hwnd: h.0 as isize,
                            uid: raw.uid.unwrap_or(0),
                            callback_message: DEFAULT_TRAY_CALLBACK_MSG,
                            version: 0,
                            rect_probe: guid_rect_probe,
                            authoritative_class: false,
                            priority: 96,
                        });
                        (bt_owner, false, false, bt_live)
                    }
                    ExplorerAllowlistedTrayGuid::SafelyRemoveHardware => (None, false, false, false),
                }
            } else {
                let dedicated_tray = is_dedicated_tray_exe(&file_name_lower);
                let resolved_owner = resolve_owner_from_candidates_with_guid_proof(
                    &pids,
                    raw.uid,
                    guid_rect_probe,
                    &win_map,
                )
                .or_else(|| {
                    dedicated_tray
                        .then(|| {
                            select_dedicated_tray_fallback_owner(
                                &pids,
                                raw.uid.unwrap_or(0),
                                guid_rect_probe,
                                &win_map,
                            )
                        })
                        .flatten()
                });
                let h_ok = resolved_owner.is_some_and(|o| o.authoritative_class || o.priority == 88);
                let d_ok = dedicated_tray && resolved_owner.is_some();
                (resolved_owner, h_ok, d_ok, false)
            };

        let owner_probe = owner
            .map(|o| o.rect_probe)
            .unwrap_or(ExplorerRectProbeResult::NotRegistered);
        // A row that carries `IconGuid` is identified by Explorer through that GUID ALONE. The
        // owner resolution above probed `(hwnd, uid)` only to locate the window for click
        // forwarding, and that probe matches whichever icon the process registered in that slot —
        // a stale GUID row of an earlier version happily "verified" itself on the live GUID-less
        // icon of the same window (WeChat: three registry rows, one native icon, three rows
        // rect-verified and pinned). Only the GUID probe may verify a GUID row.
        let rect_probe = if raw.parsed_guid.is_some() {
            guid_rect_probe
        } else if owner_probe.is_visible_on_primary_taskbar() {
            owner_probe
        } else if guid_rect_probe.is_visible_on_primary_taskbar() {
            guid_rect_probe
        } else if owner_probe.is_registered() {
            owner_probe
        } else {
            guid_rect_probe
        };
        let rect_ok = rect_probe.is_registered();
        let rect_primary = rect_probe.is_visible_on_primary_taskbar();
        let sanitized_tip = sanitize_tray_tooltip(&raw.initial_tooltip);
        let (uia_tip, uia_exe_stem): (&str, &str) = if let Some(kind) = explorer_allowlisted {
            let fallback_tip = default_tooltip_for_explorer_guid(kind, is_zh);
            let tip = if sanitized_tip.is_empty() {
                fallback_tip
            } else {
                sanitized_tip.as_str()
            };
            (tip, "")
        } else {
            let stem = raw
                .resolved_exe
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("");
            (sanitized_tip.as_str(), stem)
        };
        let uia_match = match_explorer_uia_hint_status(
            raw.icon_guid.as_deref(),
            uia_tip,
            uia_exe_stem,
            &uia_hints,
        );
        let uia_ok = uia_match.is_matched();
        let uia_primary = uia_match.is_primary_taskbar();
        if is_excluded_tray_exe(
            &file_name_lower,
            raw.icon_guid.as_deref(),
            raw.reg_is_promoted(),
            rect_ok || uia_ok,
        ) {
            continue;
        }
        if let Some(ref g) = raw.icon_guid {
            live_guids.insert(g.trim().trim_matches(['{', '}']).to_ascii_lowercase());
        }
        if explorer_allowlisted.is_none() {
            known_exe_names.insert(file_name_lower.clone());
        }

        let norm_exe = normalize_path_key(&raw.resolved_exe);
        let dedup_key = nis_candidate_dedup_key(
            raw.icon_guid.as_deref(),
            &norm_exe,
            &file_name_lower,
            raw.uid,
        );

        if raw.reg_is_promoted() {
            sibling_promoted_by_dedup.insert(dedup_key.clone(), true);
        }

        let has_icon_snapshot = raw.icon_snapshot.len() >= PNG_MAGIC.len()
            && &raw.icon_snapshot[..PNG_MAGIC.len()] == PNG_MAGIC;
        // Process-liveness: exact image path running + at least one top-level / message-only window.
        // Known background non-tray helpers and Explorer-hosted GUID icons never qualify.
        let process_live_verified = explorer_allowlisted.is_none()
            && has_icon_snapshot
            && !is_background_non_tray_helper_exe(&file_name_lower)
            && pids.iter().any(|p| win_map.get(p).is_some_and(|w| !w.is_empty()));

        let score = (
            rect_primary,
            rect_ok,
            uia_primary,
            uia_ok,
            raw.reg_is_promoted(),
            !raw.icon_snapshot.is_empty(),
            owner.is_some(),
            !raw.initial_tooltip.is_empty(),
            raw.reg_order,
        );

        let replace = match best_by_exe.get(&dedup_key) {
            Some(prev) => score > prev.score,
            None => true,
        };
        if replace {
            best_by_exe.insert(
                dedup_key.clone(),
                ScoredCandidate {
                    score,
                    rect_probe,
                    uia_verified: uia_ok,
                    uia_primary,
                    helper_verified: helper_ok,
                    dedicated_tray_verified,
                    has_icon_snapshot,
                    explorer_allowlisted_guid: explorer_allowlisted,
                    bluetooth_live_verified,
                    process_live_verified,
                    raw,
                    owner,
                    dedup_key,
                },
            );
        }
    }

    let winners: Vec<ScoredCandidate> = best_by_exe.into_values().collect();
    let mut deduped_probes: Vec<ExplorerRectProbeResult> =
        winners.iter().map(|c| c.rect_probe).collect();
    deduplicate_shared_chevron_rect_coords(&mut deduped_probes);

    struct NisBuiltRow {
        is_promoted: bool,
        explicit_reg_promoted: Option<bool>,
        ui_order: Option<usize>,
        rect_verified: bool,
        uia_verified: bool,
        helper_verified: bool,
        dedicated_tray_verified: bool,
        has_icon_snapshot: bool,
        explorer_allowlisted_guid: Option<ExplorerAllowlistedTrayGuid>,
        bluetooth_live_verified: bool,
        process_live_verified: bool,
        sort_label: String,
        entry: TrayIconEntry,
    }

    let mut results: Vec<NisBuiltRow> = Vec::with_capacity(winners.len());
    let mut active_png_hashes: HashSet<u64> = HashSet::new();
    let mut active_path_keys: HashSet<String> = HashSet::new();

    for (cand, rect_probe) in winners.into_iter().zip(deduped_probes) {
        let rect_verified = rect_probe.is_registered();
        let rect_primary = rect_probe.is_visible_on_primary_taskbar();
        let sibling_promoted = sibling_promoted_by_dedup
            .get(&cand.dedup_key)
            .copied()
            .unwrap_or(false);
        let effective_promoted = resolve_effective_nis_promoted(
            cand.raw.explicit_is_promoted,
            sibling_promoted,
            cand.uia_primary,
            rect_primary,
            show_all_tray_icons,
        );

        let icon = if cand.has_icon_snapshot {
            let hash = fnv1a_hash_bytes(&cand.raw.icon_snapshot);
            active_png_hashes.insert(hash);
            if let Some(cached) = png_cache.get(&hash) {
                Some(cached.clone())
            } else if let Ok(decoded) = decode_png_bytes_wic(&cand.raw.icon_snapshot) {
                let sized = downscale_icon_rgba(decoded, icon_target_px);
                png_cache.insert(hash, sized.clone());
                Some(sized)
            } else {
                None
            }
        } else {
            None
        }
        .or_else(|| {
            if cand.explorer_allowlisted_guid.is_some() {
                return None;
            }
            let path_key = normalize_path_key(&cand.raw.resolved_exe);
            let cache_key = if path_key.is_empty() {
                cand.dedup_key.clone()
            } else {
                path_key
            };
            active_path_keys.insert(cache_key.clone());
            active_path_keys.insert(cand.raw.resolved_exe.to_string_lossy().into_owned());
            if let Some(cached_opt) = path_icon_cache.get(&cache_key) {
                cached_opt.clone()
            } else {
                let extracted =
                    extract_tray_stage_c_fallback_icon(0, Some(&cand.raw.resolved_exe), icon_target_px);
                path_icon_cache.insert(cache_key, extracted.clone());
                extracted
            }
        });

        let sanitized_tip = sanitize_tray_tooltip(&cand.raw.initial_tooltip);
        let tooltip = if !sanitized_tip.is_empty() {
            sanitized_tip
        } else if let Some(kind) = cand.explorer_allowlisted_guid {
            default_tooltip_for_explorer_guid(kind, is_zh).to_string()
        } else {
            cand.raw
                .resolved_exe
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("Tray App")
                .to_string()
        };

        let (hwnd, uid, callback_message, version) = match cand.owner {
            Some(o) => (o.hwnd, o.uid, o.callback_message, o.version),
            None => (0, cand.raw.uid.unwrap_or(0), 0, 0),
        };

        let id = if let Some(ref g) = cand.raw.icon_guid {
            format!("guid:{g}")
        } else {
            format!("nis:{}", cand.raw.reg_key)
        };

        let sort_label = if cand.explorer_allowlisted_guid.is_some() {
            tooltip.to_ascii_lowercase()
        } else {
            cand.raw
                .resolved_exe
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(&id)
                .to_ascii_lowercase()
        };

        let frame_hash = compute_tray_frame_hash(icon.as_ref());
        let frame_revision = u64::from(frame_hash != BLANK_FRAME_HASH);
        results.push(NisBuiltRow {
            is_promoted: effective_promoted,
            explicit_reg_promoted: cand.raw.explicit_is_promoted,
            ui_order: cand.raw.ui_order,
            rect_verified,
            uia_verified: cand.uia_verified,
            helper_verified: cand.helper_verified,
            dedicated_tray_verified: cand.dedicated_tray_verified,
            has_icon_snapshot: cand.has_icon_snapshot,
            explorer_allowlisted_guid: cand.explorer_allowlisted_guid,
            bluetooth_live_verified: cand.bluetooth_live_verified,
            process_live_verified: cand.process_live_verified,
            sort_label,
            entry: TrayIconEntry {
                id,
                hwnd,
                uid,
                callback_message,
                version,
                exe_name: cand.raw.resolved_exe.to_string_lossy().to_string(),
                tooltip,
                icon,
                guid: cand.raw.icon_guid,
                is_visible: true,
                is_promoted: effective_promoted,
                frame_hash,
                frame_revision,
                is_blank_frame: false,
                is_blinking: false,
                source_toolbar_hwnd: 0,
                toolbar_command_id: 0,
            },
        });
    }

    png_cache.retain(|hash, _| active_png_hashes.contains(hash));

    // Promoted icons first, ordered by Windows 11 `UIOrderList`, then stable alphabetical.
    results.sort_by(|a, b| {
        b.is_promoted
            .cmp(&a.is_promoted)
            .then_with(|| {
                a.ui_order
                    .unwrap_or(usize::MAX)
                    .cmp(&b.ui_order.unwrap_or(usize::MAX))
            })
            .then_with(|| a.sort_label.cmp(&b.sort_label))
            .then_with(|| a.entry.id.cmp(&b.entry.id))
    });

    let (live_exe_names, live_pids) = compute_filename_liveness(&known_exe_names);

    NisScanOutput {
        items: results
            .into_iter()
            .map(|row| NisItemMeta {
                is_promoted: row.is_promoted,
                explicit_reg_promoted: row.explicit_reg_promoted,
                ui_order: row.ui_order,
                rect_verified: row.rect_verified,
                uia_verified: row.uia_verified,
                helper_verified: row.helper_verified,
                dedicated_tray_verified: row.dedicated_tray_verified,
                has_icon_snapshot: row.has_icon_snapshot,
                explorer_allowlisted_guid: row.explorer_allowlisted_guid,
                bluetooth_live_verified: row.bluetooth_live_verified,
                process_live_verified: row.process_live_verified,
                entry: row.entry,
            })
            .collect(),
        ui_order_by_identity,
        promoted_by_identity,
        known_exe_names,
        live_exe_names,
        live_pids,
        live_guids,
        active_path_keys,
        explorer_reachable,
        probes_honest,
        uia_hints,
        show_all_tray_icons,
    }
}

/// One-shot enumeration of active Windows 11 `HKCU\Control Panel\NotifyIconSettings` tray icons.
/// Read-only diagnostic row for one live `HKCU\Control Panel\NotifyIconSettings` entry
/// (Tier 1 — the only tray source on XAML-only builds without `ToolbarWindow32`), produced by
/// [`diagnose_notify_icon_settings`] for `shell-app --list-tray`.
#[derive(Debug, Clone, PartialEq)]
pub struct NisRowDiag {
    pub reg_key: String,
    pub exe_path: String,
    /// Effective ¤uID¤ (registry ¤UID¤ or ¤0¤ when absent).
    pub uid: u32,
    pub guid: Option<String>,
    pub reg_is_promoted: Option<bool>,
    pub ui_order: Option<usize>,
    pub initial_tooltip: String,
    pub has_icon_snapshot: bool,
    pub icon_size: Option<(u32, u32)>,
    pub icon_opaque_ratio: f32,
    pub owner_hwnd: isize,
    pub rect_verified: bool,
    pub uia_verified: bool,
    pub helper_verified: bool,
    pub dedicated_tray_verified: bool,
    pub process_live_verified: bool,
    pub bluetooth_live_verified: bool,
    pub explorer_allowlisted: bool,
    pub effective_promoted: bool,
    /// Live-tracker decision (`strict_live_only = true`): row survives into the MenuBar.
    pub included: bool,
    /// Why the row was excluded (`None` when included).
    pub filter_reason: Option<&'static str>,
}

/// Full Tier-1 diagnostic snapshot for `--list-tray`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NisScanDiag {
    pub explorer_reachable: bool,
    /// `false` while our shell (or anything else) keeps Explorer's `Shell_TrayWnd` hidden: rect / UIA
    /// proofs are then unavailable for every row and the process-liveness fallback carries the list.
    pub explorer_tray_rendering: bool,
    pub show_all_tray_icons: bool,
    pub uia_hint_count: usize,
    pub rows: Vec<NisRowDiag>,
    pub scan_micros: u64,
}

/// Reason slug when a row fails [`should_include_unmatched_nis_item`] in strict live mode.
fn nis_filter_reason(meta: &NisItemMeta, strict_live_only: bool) -> Option<&'static str> {
    if should_include_unmatched_nis_item(strict_live_only, true, meta) {
        return None;
    }
    if meta.explorer_allowlisted_guid.is_some() {
        return Some("ExplorerAllowlistedUnverified");
    }
    if !strict_live_only {
        return None;
    }
    let file_name_lower = Path::new(&meta.entry.exe_name)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if is_background_non_tray_helper_exe(&file_name_lower) {
        return Some("BackgroundNonTrayHelper");
    }
    Some("NoLivenessProof")
}

/// Read-only enumeration of every live `NotifyIconSettings` row with the exact flags the live tracker
/// uses to admit or drop it. Never writes the registry or touches Explorer state.
pub fn diagnose_notify_icon_settings() -> NisScanDiag {
    let started = Instant::now();
    let mut png_cache = HashMap::new();
    let mut path_icon_cache = HashMap::new();
    let scan = enumerate_notify_icon_settings_cached(
        &mut png_cache,
        &mut path_icon_cache,
        query_default_tray_icon_size_px(),
    );
    // Mirror the live commit path: one row per icon (see `classify_nis_rows`), explorer
    // chrome dropped. A scan that saw Explorer's own tray may vouch for rows exactly like the
    // tracker does.
    let ctx = NisDedupeContext {
        explorer_verified_ids: if scan.probes_honest {
            scan.items
                .iter()
                .filter(|m| m.rect_verified || m.uia_verified)
                .map(|m| m.entry.id.clone())
                .collect()
        } else {
            HashSet::new()
        },
        ..Default::default()
    };
    let verdicts = classify_nis_rows(&scan.items, &ctx);
    let rows = scan
        .items
        .iter()
        .zip(&verdicts)
        .map(|(m, dup_reason)| {
            let is_duplicate = dup_reason.is_some();
            let included = !is_duplicate
                && should_include_unmatched_nis_item(true, scan.explorer_reachable, m);
            NisRowDiag {
                reg_key: m.entry.id.strip_prefix("nis:").unwrap_or(&m.entry.id).to_string(),
                exe_path: m.entry.exe_name.clone(),
                uid: m.entry.uid,
                guid: m.entry.guid.clone(),
                reg_is_promoted: m.explicit_reg_promoted,
                ui_order: m.ui_order,
                initial_tooltip: m.entry.tooltip.clone(),
                has_icon_snapshot: m.has_icon_snapshot,
                icon_size: m.entry.icon.as_ref().map(|ic| (ic.width, ic.height)),
                icon_opaque_ratio: icon_opaque_ratio(m.entry.icon.as_ref()),
                owner_hwnd: m.entry.hwnd,
                rect_verified: m.rect_verified,
                uia_verified: m.uia_verified,
                helper_verified: m.helper_verified,
                dedicated_tray_verified: m.dedicated_tray_verified,
                process_live_verified: m.process_live_verified,
                bluetooth_live_verified: m.bluetooth_live_verified,
                explorer_allowlisted: m.explorer_allowlisted_guid.is_some(),
                effective_promoted: scan.show_all_tray_icons || m.is_promoted,
                included,
                filter_reason: dup_reason.or_else(|| nis_filter_reason(m, true)),
            }
        })
        .collect();
    NisScanDiag {
        explorer_reachable: scan.explorer_reachable,
        explorer_tray_rendering: explorer_tray_is_rendering(),
        show_all_tray_icons: scan.show_all_tray_icons,
        uia_hint_count: scan.uia_hints.len(),
        rows,
        scan_micros: started.elapsed().as_micros() as u64,
    }
}

pub fn enumerate_notify_icon_settings() -> Vec<TrayIconEntry> {
    let mut png_cache = HashMap::new();
    let mut path_cache = HashMap::new();
    let target_px = query_default_tray_icon_size_px();
    let scan = enumerate_notify_icon_settings_cached(&mut png_cache, &mut path_cache, target_px);
    let explorer_reachable = scan.explorer_reachable;
    scan.items
        .into_iter()
        .filter(|m| should_include_unmatched_nis_item(true, explorer_reachable, m))
        .map(|m| m.entry)
        .collect()
}


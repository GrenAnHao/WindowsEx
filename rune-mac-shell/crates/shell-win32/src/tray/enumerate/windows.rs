use std::collections::{HashMap, HashSet};
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::UI::Shell::NOTIFYICON_VERSION_4;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, GWL_EXSTYLE, GW_OWNER, GetClassNameW, GetWindow, GetWindowLongPtrW,
    GetWindowRect, GetWindowThreadProcessId, HWND_MESSAGE, IsIconic, IsWindowVisible,
    RegisterWindowMessageW,
};
use windows::core::{BOOL, PCWSTR, w};

use crate::utf16_slice_to_string;

use super::super::types::{
    AWT_TRAY_CALLBACK_MSG, CHROMIUM_TRAY_CALLBACK_MSG, DEFAULT_TRAY_CALLBACK_MSG,
    ELECTRON_TRAY_CALLBACK_MSG, QT_TRAY_CALLBACK_MSG, SCITER_TRAY_CALLBACK_MSG,
    TAO_TRAY_CALLBACK_MSG, WINFORMS_TRAY_CALLBACK_MSG, WU_TRAY_CALLBACK_MSG,
};

#[derive(Debug, Clone)]
pub(in crate::tray) struct CandidateWindow {
    pub(in crate::tray) hwnd: isize,
    pub(in crate::tray) class_name: String,
    pub(in crate::tray) is_message_only: bool,
    pub(in crate::tray) is_visible: bool,
    pub(in crate::tray) is_iconic: bool,
    pub(in crate::tray) has_owner: bool,
    pub(in crate::tray) has_title: bool,
    pub(in crate::tray) ex_style: u32,
    pub(in crate::tray) width: i32,
    pub(in crate::tray) height: i32,
}

pub(in crate::tray) fn read_hwnd_class(hwnd: HWND) -> String {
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
pub(in crate::tray) fn collect_process_windows(
    target_pids: &HashSet<u32>,
) -> HashMap<u32, Vec<CandidateWindow>> {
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

pub(in crate::tray) fn is_plumbing_window_class(lower: &str) -> bool {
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

pub(in crate::tray) fn huorong_popblock_tray_callback_msg() -> u32 {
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
pub(in crate::tray) fn is_dedicated_tray_exe(file_name_lower: &str) -> bool {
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
pub(super) fn is_background_non_tray_helper_exe(file_name_lower: &str) -> bool {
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
pub(in crate::tray) fn classify_tray_helper_window_meta(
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
    // - Windows Update (`MoNotificationUx.exe` / `MusNotifyIconHandler.dll`, `WUIconClass`):
    //   hardcoded `WM_USER + 3` (`0x0403`), `NOTIFYICON_VERSION_4`; ignores `TaskbarCreated`.
    if lower == "wuiconclass" {
        return Some((97, WU_TRAY_CALLBACK_MSG, NOTIFYICON_VERSION_4, true));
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
    if lower.starts_with("qt")
        && lower.contains("qwindowtool")
        && !is_visible
        && width == 0
        && height == 0
    {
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

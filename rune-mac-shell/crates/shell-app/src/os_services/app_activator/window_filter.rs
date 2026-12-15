//! HWND visibility, popup hijack detection, and safe hidden main-window filtering.

use std::collections::HashSet;
use std::ffi::c_void;
use std::mem::size_of;

use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GA_ROOT, GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetAncestor, GetClassNameW,
    GetWindow, GetWindowLongPtrW, GetWindowPlacement, GetWindowRect, GetWindowTextLengthW,
    GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, WINDOWPLACEMENT, WS_CAPTION,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_MAXIMIZEBOX, WS_MINIMIZEBOX,
    WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
};
use windows::core::BOOL;

use shell_win32::{
    TrayIconEntry, TrayRuntimeKey, has_tasklist_deleted_prop, is_empty_immersive_shell_host,
};

const MIN_MAIN_WINDOW_WIDTH_PX: i32 = 260;
const MIN_MAIN_WINDOW_HEIGHT_PX: i32 = 180;
const MAX_HIJACK_POPUP_WIDTH_PX: i32 = 560;
const MAX_HIJACK_POPUP_HEIGHT_PX: i32 = 680;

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

pub(super) fn is_known_main_window_class(class_name: &str) -> bool {
    let lower = class_name.trim().to_ascii_lowercase();
    KNOWN_MAIN_WINDOW_CLASSES.iter().any(|c| *c == lower)
}

fn is_rejected_dialog_or_popup_class(class_lower: &str) -> bool {
    class_lower == "#32770"
        || (class_lower.starts_with("qt")
            && (class_lower.contains("qwindowpopup") || class_lower.contains("qwindowtool")))
        || class_lower.contains("messagebox")
        || class_lower.contains("crash")
        || class_lower.contains("tooltip")
        || class_lower.contains("dropdown")
        || (class_lower.contains("dialog") && !is_known_main_window_class(class_lower))
}

/// Pure Module 2 Step 1D whitelist filter rejecting `ITaskList_Deleted`, empty immersive shell
/// hosts (`ApplicationFrameWindow` / `CoreWindow` without `WS_EX_WINDOWEDGE`), IME, GDI+ hook,
/// `DummyWindow`, dialog/popup/error classes, and message-only auxiliary windows before calling
/// `ShowWindowAsync`.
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
        || is_rejected_dialog_or_popup_class(&class_lower)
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
    let known_main = is_known_main_window_class(&class_lower);
    if !known_main
        && (c.style & WS_POPUP.0) != 0
        && (c.style & (WS_THICKFRAME.0 | WS_MAXIMIZEBOX.0 | WS_MINIMIZEBOX.0)) == 0
    {
        return false;
    }
    let has_std_chrome = (c.style & (WS_SYSMENU.0 | WS_CAPTION.0 | WS_THICKFRAME.0)) != 0;
    if !has_std_chrome && !known_main {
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

pub(super) fn snapshot_visible_popup_windows_for_pids(pids: &[u32]) -> HashSet<isize> {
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

pub(super) fn find_visible_main_window_in_pids(pids: &[u32]) -> Option<isize> {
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

pub(super) fn enumerate_hidden_root_windows_for_pids(pids: &[u32]) -> Vec<HiddenWindowCandidate> {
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

//! Wallpaper-aware Z-order computation for the desktop widgets canvas: strictly below normal
//! application windows and strictly above `Progman` / `WorkerW` (`SHELLDLL_DefView`) desktop hosts.

use std::mem::size_of;

use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, GW_HWNDPREV, GWL_EXSTYLE, GetClassNameW, GetWindow,
    GetWindowLongPtrW, GetWindowRect, HWND_BOTTOM, HWND_TOP, IsIconic, IsWindow, IsWindowVisible,
    WS_EX_LAYERED, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
};
use windows::core::{BOOL, PCWSTR, w};

/// Top-level window Z-order sample used to compute wallpaper-aware bottom placement for desktop widgets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TopLevelZEntry {
    pub hwnd: isize,
    pub is_visible: bool,
    pub is_topmost: bool,
    pub is_cloaked_or_minimized: bool,
    pub is_desktop_host: bool,
    pub is_self_widgets: bool,
}

/// Pure Z-order placement directive computed from top-to-bottom [`TopLevelZEntry`] order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DesktopWidgetsZOrderPlan {
    /// Already positioned strictly below all blocking normal apps and above every desktop host.
    AlreadyCorrect,
    /// Insert immediately after the lowest visible non-topmost normal application window.
    InsertAfter(isize),
    /// No blocking normal app lies above the desktop wallpaper; insert at top of non-topmost stack.
    TopOfNonTopmost,
    /// No desktop host layer (`Progman` / `WorkerW`) exists in the enumeration; fallback to `HWND_BOTTOM`.
    Bottom,
}

#[inline]
fn is_blocking_normal_app(entry: &TopLevelZEntry) -> bool {
    !entry.is_self_widgets
        && !entry.is_topmost
        && !entry.is_desktop_host
        && entry.is_visible
        && !entry.is_cloaked_or_minimized
}

/// Computes the exact Z-order target placing desktop widgets strictly **below** all visible normal
/// application windows and strictly **above** the highest desktop host layer (`Progman` / `WorkerW`).
pub fn compute_desktop_widgets_zorder_plan(entries: &[TopLevelZEntry]) -> DesktopWidgetsZOrderPlan {
    let Some(first_desktop_idx) = entries.iter().position(|e| e.is_desktop_host) else {
        return DesktopWidgetsZOrderPlan::Bottom;
    };
    let self_idx = entries.iter().position(|e| e.is_self_widgets);
    if let Some(si) = self_idx
        && si < first_desktop_idx
    {
        let any_blocking_below_self = entries[si + 1..first_desktop_idx]
            .iter()
            .any(is_blocking_normal_app);
        if !any_blocking_below_self {
            return DesktopWidgetsZOrderPlan::AlreadyCorrect;
        }
    }
    if let Some(anchor) = entries[..first_desktop_idx]
        .iter()
        .rev()
        .find(|e| is_blocking_normal_app(e))
    {
        DesktopWidgetsZOrderPlan::InsertAfter(anchor.hwnd)
    } else {
        DesktopWidgetsZOrderPlan::TopOfNonTopmost
    }
}

unsafe fn is_desktop_host_hwnd(hwnd: HWND) -> bool {
    if hwnd.0.is_null() || unsafe { !IsWindowVisible(hwnd).as_bool() } {
        return false;
    }
    let mut buf = [0u16; 64];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) } as usize;
    if len == 0 {
        return false;
    }
    let cls = String::from_utf16_lossy(&buf[..len]);
    if cls != "Progman" && cls != "WorkerW" {
        return false;
    }
    let has_defview = unsafe {
        FindWindowExW(Some(hwnd), None, w!("SHELLDLL_DefView"), PCWSTR::null())
            .is_ok_and(|h| !h.0.is_null())
    };
    if has_defview {
        return true;
    }
    let mut rc = RECT::default();
    unsafe {
        GetWindowRect(hwnd, &mut rc).is_ok()
            && (rc.right - rc.left) >= 320
            && (rc.bottom - rc.top) >= 240
    }
}

struct ZProbeCtx {
    self_hwnd: isize,
    entries: Vec<TopLevelZEntry>,
}

unsafe extern "system" fn enum_zorder_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: `lparam` points to caller's stack-allocated `ZProbeCtx` for the synchronous `EnumWindows` call.
    let ctx = unsafe { &mut *(lparam.0 as *mut ZProbeCtx) };
    let raw = hwnd.0 as isize;
    let is_self_widgets = raw == ctx.self_hwnd;
    let is_visible = unsafe { IsWindowVisible(hwnd).as_bool() };
    let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    let is_topmost = (ex_style & WS_EX_TOPMOST.0) != 0;
    let is_desktop_host = unsafe { is_desktop_host_hwnd(hwnd) };
    let is_cloaked_or_minimized = if is_self_widgets || is_desktop_host || !is_visible || is_topmost
    {
        false
    } else {
        let iconic = unsafe { IsIconic(hwnd).as_bool() };
        let mut cloaked: u32 = 0;
        let dwm_cloaked = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                (&raw mut cloaked).cast(),
                size_of::<u32>() as u32,
            )
            .is_ok()
        } && cloaked != 0;
        let mut rc = RECT::default();
        let empty_rect = unsafe { GetWindowRect(hwnd, &mut rc).is_err() }
            || (rc.right - rc.left) <= 1
            || (rc.bottom - rc.top) <= 1;
        let ghost_layered =
            (ex_style & WS_EX_TRANSPARENT.0) != 0 && (ex_style & WS_EX_LAYERED.0) != 0;
        iconic || dwm_cloaked || empty_rect || ghost_layered
    };
    ctx.entries.push(TopLevelZEntry {
        hwnd: raw,
        is_visible,
        is_topmost,
        is_cloaked_or_minimized,
        is_desktop_host,
        is_self_widgets,
    });
    BOOL(1)
}

fn probe_top_level_zorder_for_widgets(self_hwnd: isize) -> Vec<TopLevelZEntry> {
    let mut ctx = ZProbeCtx {
        self_hwnd,
        entries: Vec::with_capacity(64),
    };
    // SAFETY: `enum_zorder_proc` borrows `ctx` exclusively for the duration of `EnumWindows`.
    unsafe {
        let _ = EnumWindows(Some(enum_zorder_proc), LPARAM(&raw mut ctx as isize));
    }
    ctx.entries
}

pub(super) fn resolve_zorder_insert_after(hwnd: isize) -> Option<HWND> {
    let entries = probe_top_level_zorder_for_widgets(hwnd);
    match compute_desktop_widgets_zorder_plan(&entries) {
        DesktopWidgetsZOrderPlan::AlreadyCorrect => None,
        DesktopWidgetsZOrderPlan::InsertAfter(anchor) => Some(HWND(anchor as *mut _)),
        DesktopWidgetsZOrderPlan::TopOfNonTopmost => Some(HWND_TOP),
        DesktopWidgetsZOrderPlan::Bottom => Some(HWND_BOTTOM),
    }
}

/// Fast lock-free check returning `true` when `hwnd` is alive yet either hidden or sunk below a
/// visible desktop wallpaper / `SHELLDLL_DefView` host (`Progman` / `WorkerW`).
pub fn is_desktop_widgets_buried_or_hidden(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    let hwnd_win = HWND(hwnd as *mut _);
    // SAFETY: `IsWindow` validates `hwnd_win`; walking `GW_HWNDPREV` is read-only and bounded.
    unsafe {
        if !IsWindow(Some(hwnd_win)).as_bool() {
            return false;
        }
        if !IsWindowVisible(hwnd_win).as_bool() {
            return true;
        }
        let mut cur = hwnd_win;
        for _ in 0..512 {
            let Ok(prev) = GetWindow(cur, GW_HWNDPREV) else {
                break;
            };
            if prev.0.is_null() {
                break;
            }
            if is_desktop_host_hwnd(prev) {
                return true;
            }
            cur = prev;
        }
    }
    false
}

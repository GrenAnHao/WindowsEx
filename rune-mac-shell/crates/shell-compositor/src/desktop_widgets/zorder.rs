//! Wallpaper-aware Z-order computation for desktop widgets: below normal apps, above `Progman`/`WorkerW`.

use std::mem::size_of;
use std::sync::{OnceLock, RwLock};

use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, GW_HWNDPREV, GWL_EXSTYLE, GetClassNameW, GetWindow, GetWindowLongPtrW,
    GetWindowRect, HWND_BOTTOM, HWND_TOP, IsIconic, IsWindow, IsWindowVisible, WS_EX_LAYERED, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
};
use windows::core::{BOOL, PCWSTR, w};

static WIDGET_HWNDS: OnceLock<RwLock<Vec<isize>>> = OnceLock::new();
fn widget_hwnd_registry() -> &'static RwLock<Vec<isize>> { WIDGET_HWNDS.get_or_init(|| RwLock::new(Vec::new())) }

pub(super) fn register_widget_hwnd(hwnd: isize) {
    if hwnd == 0 { return; }
    let mut g = widget_hwnd_registry().write().unwrap_or_else(|e| e.into_inner());
    if !g.contains(&hwnd) { g.push(hwnd); }
}

pub(super) fn unregister_widget_hwnd(hwnd: isize) {
    if hwnd != 0 { widget_hwnd_registry().write().unwrap_or_else(|e| e.into_inner()).retain(|&h| h != hwnd); }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TopLevelZEntry {
    pub hwnd: isize, pub is_visible: bool, pub is_topmost: bool,
    pub is_cloaked_or_minimized: bool, pub is_desktop_host: bool, pub is_self_widgets: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DesktopWidgetsZOrderPlan { AlreadyCorrect, InsertAfter(isize), TopOfNonTopmost, Bottom }

#[inline]
fn is_blocking_normal_app(e: &TopLevelZEntry) -> bool {
    !e.is_self_widgets && !e.is_topmost && !e.is_desktop_host && e.is_visible && !e.is_cloaked_or_minimized
}

/// Computes Z-order placement below all visible normal windows and strictly above `Progman` / `WorkerW`.
pub fn compute_desktop_widgets_zorder_plan(entries: &[TopLevelZEntry]) -> DesktopWidgetsZOrderPlan {
    let Some(first_desktop_idx) = entries.iter().position(|e| e.is_desktop_host) else { return DesktopWidgetsZOrderPlan::Bottom; };
    if let Some(si) = entries.iter().position(|e| e.is_self_widgets)
        && si < first_desktop_idx && !entries[si + 1..first_desktop_idx].iter().any(is_blocking_normal_app)
    {
        return DesktopWidgetsZOrderPlan::AlreadyCorrect;
    }
    match entries[..first_desktop_idx].iter().rev().find(|e| is_blocking_normal_app(e)) {
        Some(anchor) => DesktopWidgetsZOrderPlan::InsertAfter(anchor.hwnd),
        None => DesktopWidgetsZOrderPlan::TopOfNonTopmost,
    }
}

unsafe fn is_desktop_host_hwnd(hwnd: HWND) -> bool {
    if hwnd.0.is_null() || unsafe { !IsWindowVisible(hwnd).as_bool() } { return false; }
    let mut buf = [0u16; 64];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) } as usize;
    if len == 0 { return false; }
    let cls = String::from_utf16_lossy(&buf[..len]);
    if cls != "Progman" && cls != "WorkerW" { return false; }
    if unsafe { FindWindowExW(Some(hwnd), None, w!("SHELLDLL_DefView"), PCWSTR::null()).is_ok_and(|h| !h.0.is_null()) } {
        return true;
    }
    let mut rc = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut rc).is_ok() && (rc.right - rc.left) >= 320 && (rc.bottom - rc.top) >= 240 }
}

struct ZProbeCtx { self_hwnd: isize, all_widgets: Vec<isize>, entries: Vec<TopLevelZEntry> }

unsafe extern "system" fn enum_zorder_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: `lparam` borrows caller's stack-allocated `ZProbeCtx` during synchronous `EnumWindows`.
    let ctx = unsafe { &mut *(lparam.0 as *mut ZProbeCtx) };
    let raw = hwnd.0 as isize;
    let is_self_widgets = raw == ctx.self_hwnd;
    let is_sibling = !is_self_widgets && ctx.all_widgets.contains(&raw);
    let is_visible = unsafe { IsWindowVisible(hwnd).as_bool() };
    let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    let is_topmost = (ex_style & WS_EX_TOPMOST.0) != 0;
    let is_desktop_host = unsafe { is_desktop_host_hwnd(hwnd) };
    let is_cloaked_or_minimized = if is_self_widgets || is_desktop_host || !is_visible || is_topmost { false }
    else if is_sibling { true }
    else {
        let iconic = unsafe { IsIconic(hwnd).as_bool() };
        let mut cloaked = 0u32;
        let dwm_cloaked = unsafe { DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&raw mut cloaked).cast(), size_of::<u32>() as u32).is_ok() } && cloaked != 0;
        let mut rc = RECT::default();
        let empty_rect = unsafe { GetWindowRect(hwnd, &mut rc).is_err() } || (rc.right - rc.left) <= 1 || (rc.bottom - rc.top) <= 1;
        let ghost_layered = (ex_style & WS_EX_TRANSPARENT.0) != 0 && (ex_style & WS_EX_LAYERED.0) != 0;
        iconic || dwm_cloaked || empty_rect || ghost_layered
    };
    ctx.entries.push(TopLevelZEntry { hwnd: raw, is_visible, is_topmost, is_cloaked_or_minimized, is_desktop_host, is_self_widgets });
    BOOL(1)
}

fn probe_top_level_zorder_for_widgets(self_hwnd: isize) -> Vec<TopLevelZEntry> {
    let all_widgets = widget_hwnd_registry().read().map_or_else(|e| e.into_inner().clone(), |g| g.clone());
    let mut ctx = ZProbeCtx { self_hwnd, all_widgets, entries: Vec::with_capacity(64) };
    // SAFETY: `enum_zorder_proc` exclusively accesses `ctx` for synchronous `EnumWindows`.
    unsafe { let _ = EnumWindows(Some(enum_zorder_proc), LPARAM(&raw mut ctx as isize)); }
    ctx.entries
}

pub(super) fn resolve_zorder_insert_after(hwnd: isize) -> Option<HWND> {
    match compute_desktop_widgets_zorder_plan(&probe_top_level_zorder_for_widgets(hwnd)) {
        DesktopWidgetsZOrderPlan::AlreadyCorrect => None,
        DesktopWidgetsZOrderPlan::InsertAfter(anchor) => Some(HWND(anchor as *mut _)),
        DesktopWidgetsZOrderPlan::TopOfNonTopmost => Some(HWND_TOP),
        DesktopWidgetsZOrderPlan::Bottom => Some(HWND_BOTTOM),
    }
}

/// Lock-free check returning `true` when `hwnd` is alive yet hidden or sunk below a visible desktop host.
pub fn is_desktop_widgets_buried_or_hidden(hwnd: isize) -> bool {
    if hwnd == 0 { return false; }
    let hwnd_win = HWND(hwnd as *mut _);
    // SAFETY: `IsWindow` validates `hwnd_win`; bounded `GW_HWNDPREV` walk is read-only.
    unsafe {
        if !IsWindow(Some(hwnd_win)).as_bool() { return false; }
        if !IsWindowVisible(hwnd_win).as_bool() { return true; }
        let mut cur = hwnd_win;
        for _ in 0..2_048 {
            let Ok(prev) = GetWindow(cur, GW_HWNDPREV) else { break; };
            if prev.0.is_null() { break; }
            if is_desktop_host_hwnd(prev) { return true; }
            cur = prev;
        }
    }
    false
}

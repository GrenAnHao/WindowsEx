//! Per-monitor 6-gate window ecology classification (`MonitorWindowMode`) and single-pass scan.

use std::collections::{BTreeMap, BTreeSet};
use std::{ffi::c_void, mem::size_of};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, MonitorFromWindow};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Shell::{QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetCursorPos, GetForegroundWindow,
    GetWindow, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindow,
    IsWindowVisible, IsZoomed, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOPMOST,
};
use windows::core::{BOOL, PCWSTR, w};

use super::super::enumerate::{is_shell_desktop_or_taskbar_class, query_process_exe_and_aumid, read_dwm_cloaked, read_window_class};
use super::predicates::{
    is_bottom_aero_snap_rect, is_excluded_tool_or_transparent, is_menubar_workarea_established,
    is_screenshot_or_overlay_exe, is_true_fullscreen_window_on_monitor_for_class,
    is_wallpaper_engine_or_lively_exe, rect_covers_monitor_with_tolerance,
};
use super::screenshot_overlay::is_fullscreen_capture_overlay_candidate;

type RectPx4 = (i32, i32, i32, i32);

/// Four-state Win11 per-`HMONITOR` window ecology classification.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum MonitorWindowMode { #[default] NormalFloating, Win11MaximizedOrBottomSnap, BorderlessFullscreen, ExclusiveD3DFullscreen }

impl MonitorWindowMode {
    #[inline] pub const fn is_fullscreen(self) -> bool { matches!(self, Self::BorderlessFullscreen | Self::ExclusiveD3DFullscreen) }
    #[inline] pub const fn is_exclusive_d3d(self) -> bool { matches!(self, Self::ExclusiveD3DFullscreen) }
    #[inline] pub const fn triggers_smart_dodge(self) -> bool { !matches!(self, Self::NormalFloating) }
    #[inline] pub const fn hides_menubar(self) -> bool { self.is_fullscreen() }
}

/// Combined per-monitor window ecology snapshot including focused fullscreen and occluded monitors.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MonitorEcologySnapshot {
    pub modes: BTreeMap<isize, MonitorWindowMode>,
    pub focused_fullscreen_monitor: Option<isize>,
    pub occluded_monitors: BTreeSet<isize>,
}

/// Top-to-bottom Z-order top-level window attributes evaluated by [`classify_window_ecology`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorWindowProbe<'a> {
    pub hwnd: isize, pub monitor_id: isize, pub owner_root_hwnd: isize,
    pub is_visible: bool, pub is_iconic: bool, pub is_zoomed: bool, pub is_foreground: bool, pub is_topmost: bool,
    pub is_own_process: bool, pub cloaked: u32, pub class_name: &'a str, pub exe_name: &'a str,
    pub style: u32, pub ex_style: u32, pub raw_window_rect: Option<RectPx4>,
    pub frame_rect: RectPx4, pub monitor_rect: RectPx4, pub work_rect: RectPx4,
    pub is_behind_desktop_or_wallpaper: bool,
}

#[inline]
fn rect_area_i64(rc: RectPx4) -> i64 {
    ((rc.2 as i64 - rc.0 as i64).max(0)).saturating_mul((rc.3 as i64 - rc.1 as i64).max(0))
}

#[inline]
fn window_covers_at_least_85_pct(frame: RectPx4, mon: RectPx4) -> bool {
    let mon_area = rect_area_i64(mon);
    let ix_w = (frame.2.min(mon.2) as i64 - frame.0.max(mon.0) as i64).max(0);
    let ix_h = (frame.3.min(mon.3) as i64 - frame.1.max(mon.1) as i64).max(0);
    mon_area > 0 && ix_w.saturating_mul(ix_h).saturating_mul(100) >= mon_area.saturating_mul(85)
}

#[inline]
pub(super) fn is_capture_overlay_excluded_from_ecology(
    class_name: &str,
    exe_name: &str,
    style: u32,
    ex_style: u32,
    rects: (RectPx4, Option<RectPx4>, RectPx4),
    is_exclusive_d3d: bool,
) -> bool {
    if is_exclusive_d3d {
        return false;
    }
    let (frame_rect, raw_window_rect, monitor_rect) = rects;
    let eff_rc = raw_window_rect.unwrap_or(frame_rect);
    let covers_mon = rect_covers_monitor_with_tolerance(eff_rc, monitor_rect, 2)
        || rect_covers_monitor_with_tolerance(frame_rect, monitor_rect, 2);
    let mon_w = monitor_rect.2 - monitor_rect.0;
    let mon_h = monitor_rect.3 - monitor_rect.1;
    let spans_multi = |rc: RectPx4| {
        rect_covers_monitor_with_tolerance(rc, monitor_rect, 2)
            && ((rc.2 - rc.0) > mon_w.saturating_add(64) || (rc.3 - rc.1) > mon_h.saturating_add(64))
    };
    let multi_mon = spans_multi(eff_rc) || spans_multi(frame_rect);
    is_fullscreen_capture_overlay_candidate(
        class_name,
        exe_name,
        style,
        ex_style,
        covers_mon,
        multi_mon,
    )
}

#[inline]
fn is_probe_eligible(
    w: &MonitorWindowProbe<'_>,
    ignore_hwnds: &[isize],
    exclusive_d3d_active: bool,
) -> bool {
    w.monitor_id != 0
        && w.is_visible
        && !w.is_iconic
        && w.cloaked == 0
        && !w.is_own_process
        && !ignore_hwnds.contains(&w.hwnd)
        && !w.is_behind_desktop_or_wallpaper
        && !is_shell_desktop_or_taskbar_class(w.class_name)
        && !is_wallpaper_engine_or_lively_exe(w.exe_name)
        && !is_excluded_tool_or_transparent(w.ex_style)
        && !is_screenshot_or_overlay_exe(w.exe_name)
        && !is_capture_overlay_excluded_from_ecology(
            w.class_name,
            w.exe_name,
            w.style,
            w.ex_style,
            (w.frame_rect, w.raw_window_rect, w.monitor_rect),
            exclusive_d3d_active && w.is_foreground,
        )
}

#[inline]
fn is_non_blocking_noactivate(w: &MonitorWindowProbe<'_>) -> bool {
    (w.ex_style & WS_EX_NOACTIVATE.0) != 0 && (w.ex_style & WS_EX_APPWINDOW.0) == 0
}

#[inline]
fn should_exempt_above_fullscreen(
    w: &MonitorWindowProbe<'_>,
    fs_hwnd: isize,
    fs_owner_root: isize,
) -> bool {
    (fs_hwnd != 0 && w.owner_root_hwnd == fs_hwnd)
        || (fs_owner_root != 0 && w.owner_root_hwnd == fs_owner_root)
        || (!w.is_foreground && w.is_topmost && rect_area_i64(w.frame_rect).saturating_mul(100) < rect_area_i64(w.monitor_rect).saturating_mul(30))
}

#[inline]
fn probe_is_fullscreen(w: &MonitorWindowProbe<'_>, exclusive_d3d_active: bool) -> (bool, bool) {
    let is_d3d_fg = exclusive_d3d_active && w.is_foreground;
    let is_fs = is_true_fullscreen_window_on_monitor_for_class(
        is_d3d_fg,
        w.class_name,
        w.frame_rect,
        w.raw_window_rect,
        w.monitor_rect,
        w.work_rect,
        (w.work_rect.1 - w.monitor_rect.1).max(28),
        w.is_zoomed,
        w.style,
        is_menubar_workarea_established(),
    );
    (is_fs, is_d3d_fg)
}

/// Pure 6-gate Win11 per-`HMONITOR` window ecology classifier (expects top-to-bottom Z-order).
pub fn classify_window_ecology(
    windows: &[MonitorWindowProbe<'_>], exclusive_d3d_active: bool,
    foreground_is_desktop_monitor: Option<isize>, ignore_hwnds: &[isize],
) -> MonitorEcologySnapshot {
    let mut modes = BTreeMap::new();
    let (mut fg_mode, mut top_mode) = (BTreeMap::new(), BTreeMap::new());
    let (mut zoomed_mons, mut seen_first_fs) = (BTreeSet::new(), BTreeSet::new());
    let mut focused_fullscreen_monitor = None;

    for (idx, w) in windows.iter().enumerate() {
        if w.monitor_id == 0 { continue; }
        modes.entry(w.monitor_id).or_insert(MonitorWindowMode::NormalFloating);
        if !is_probe_eligible(w, ignore_hwnds, exclusive_d3d_active) { continue; }
        let (is_fs, is_d3d_fg) = probe_is_fullscreen(w, exclusive_d3d_active);
        if is_fs && seen_first_fs.insert(w.monitor_id) {
            let interrupted = windows[..idx].iter().any(|prev| {
                prev.monitor_id == w.monitor_id && is_probe_eligible(prev, ignore_hwnds, exclusive_d3d_active)
                    && !is_non_blocking_noactivate(prev)
                    && !should_exempt_above_fullscreen(prev, w.hwnd, w.owner_root_hwnd)
            });
            if !interrupted {
                modes.insert(w.monitor_id, if is_d3d_fg { MonitorWindowMode::ExclusiveD3DFullscreen } else { MonitorWindowMode::BorderlessFullscreen });
                if w.is_foreground { focused_fullscreen_monitor = Some(w.monitor_id); }
                continue;
            }
        }
        if is_non_blocking_noactivate(w) { continue; }
        if w.is_zoomed { zoomed_mons.insert(w.monitor_id); }
        let mode = if w.is_zoomed || is_bottom_aero_snap_rect(w.frame_rect, w.work_rect) {
            MonitorWindowMode::Win11MaximizedOrBottomSnap
        } else {
            MonitorWindowMode::NormalFloating
        };
        top_mode.entry(w.monitor_id).or_insert(mode);
        if w.is_foreground { fg_mode.insert(w.monitor_id, mode); }
    }

    if foreground_is_desktop_monitor.is_some() { focused_fullscreen_monitor = None; }
    for (mon_id, mode) in &mut modes {
        if mode.is_fullscreen() { continue; }
        if foreground_is_desktop_monitor == Some(*mon_id) {
            *mode = MonitorWindowMode::NormalFloating;
        } else if let Some(&m) = fg_mode.get(mon_id).or_else(|| top_mode.get(mon_id)) {
            *mode = m;
        }
    }
    let occluded_monitors = modes.iter().filter_map(|(&m, &mode)| {
        (mode.is_fullscreen() || (zoomed_mons.contains(&m) && foreground_is_desktop_monitor != Some(m))).then_some(m)
    }).collect();
    MonitorEcologySnapshot { modes, focused_fullscreen_monitor, occluded_monitors }
}

/// Pure per-`HMONITOR` window mode map (`classify_window_ecology(...).modes`).
pub fn classify_monitor_window_modes(
    windows: &[MonitorWindowProbe<'_>], exclusive_d3d_active: bool,
    foreground_is_desktop_monitor: Option<isize>, ignore_hwnds: &[isize],
) -> BTreeMap<isize, MonitorWindowMode> {
    classify_window_ecology(windows, exclusive_d3d_active, foreground_is_desktop_monitor, ignore_hwnds).modes
}

pub(crate) fn query_visible_external_pid(hwnd: HWND, current_pid: u32) -> Option<u32> {
    if !unsafe { IsWindowVisible(hwnd) }.as_bool() || unsafe { IsIconic(hwnd) }.as_bool() || read_dwm_cloaked(hwnd) != 0 {
        return None;
    }
    let mut pid = 0u32;
    unsafe { let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid)); }
    (pid != 0 && pid != current_pid).then_some(pid)
}

pub(super) fn query_window_monitor_rects(hwnd: HWND) -> Option<(isize, RectPx4, RectPx4)> {
    let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    if hmon.is_invalid() { return None; }
    let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool().then_some((
        hmon.0 as isize,
        (mi.rcMonitor.left, mi.rcMonitor.top, mi.rcMonitor.right, mi.rcMonitor.bottom),
        (mi.rcWork.left, mi.rcWork.top, mi.rcWork.right, mi.rcWork.bottom),
    ))
}

#[inline]
pub(super) fn has_shelldll_defview_child(hwnd: HWND) -> bool {
    unsafe { FindWindowExW(Some(hwnd), None, w!("SHELLDLL_DefView"), PCWSTR::null()) }.is_ok_and(|h| !h.0.is_null())
}

pub(super) fn query_window_frame_and_raw_rects(hwnd: HWND) -> Option<(RECT, Option<RectPx4>)> {
    let (mut raw_rc, mut ext_rc) = (RECT::default(), RECT::default());
    let got_raw = unsafe { GetWindowRect(hwnd, &mut raw_rc) }.is_ok();
    let got_ext = unsafe { DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, &mut ext_rc as *mut RECT as *mut c_void, size_of::<RECT>() as u32) }.is_ok();
    let raw_tuple = got_raw.then_some((raw_rc.left, raw_rc.top, raw_rc.right, raw_rc.bottom));
    if got_ext { Some((ext_rc, raw_tuple)) } else { raw_tuple.map(|_| (raw_rc, raw_tuple)) }
}

pub(super) fn read_process_exe_name(pid: u32) -> String {
    query_process_exe_and_aumid(pid).0.as_deref().and_then(|p| p.file_name()).and_then(|n| n.to_str()).unwrap_or("").to_string()
}

pub(super) fn is_window_behind_desktop_or_wallpaper(hwnd: HWND, seen_desktop_host: bool) -> bool {
    seen_desktop_host || unsafe { GetWindow(hwnd, GW_OWNER) }.is_ok_and(|owner| {
        !owner.0.is_null() && matches!(read_window_class(owner).as_str(), "Progman" | "WorkerW" | "SHELLDLL_DefView")
    })
}

fn resolve_owner_root_hwnd(hwnd: HWND) -> isize {
    let (mut cur, mut root) = (hwnd, 0isize);
    for _ in 0..4 {
        let Ok(owner) = (unsafe { GetWindow(cur, GW_OWNER) }) else { break };
        let owner_raw = owner.0 as isize;
        if owner_raw == 0 || owner_raw == cur.0 as isize || owner_raw == hwnd.0 as isize { break; }
        root = owner_raw;
        cur = owner;
    }
    root
}

struct OwnedProbe {
    hwnd: isize, monitor_id: isize, owner_root_hwnd: isize, flags: (bool, bool, bool, bool), styles: (u32, u32),
    class_name: String, exe_name: String, raw_window_rect: Option<RectPx4>, rects: (RectPx4, RectPx4, RectPx4),
}

struct ModeScan<'a> {
    current_pid: u32, fg_raw: isize, seen_desktop_host: bool, ignore_hwnds: &'a [isize], probes: Vec<OwnedProbe>,
}

unsafe extern "system" fn enum_mode_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let scan = unsafe { &mut *(lparam.0 as *mut ModeScan<'_>) };
    let raw = hwnd.0 as isize;
    if raw == 0
        || raw == super::super::events::active_screenshot_overlay_hwnd_hint()
        || scan.ignore_hwnds.contains(&raw)
    {
        return BOOL(1);
    }
    let Some(pid) = query_visible_external_pid(hwnd, scan.current_pid) else { return BOOL(1); };
    let class_name = read_window_class(hwnd);
    if matches!(class_name.as_str(), "Progman" | "WorkerW") && !scan.seen_desktop_host && has_shelldll_defview_child(hwnd) {
        scan.seen_desktop_host = true;
    }
    if is_shell_desktop_or_taskbar_class(&class_name) { return BOOL(1); }
    let (style, ex_style) = (unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32, unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32);
    if is_excluded_tool_or_transparent(ex_style) { return BOOL(1); }
    let Some((monitor_id, monitor_rect, work_rect)) = query_window_monitor_rects(hwnd) else { return BOOL(1); };
    let Some((rc, raw_window_rect)) = query_window_frame_and_raw_rects(hwnd) else { return BOOL(1); };
    let frame_rect = (rc.left, rc.top, rc.right, rc.bottom);
    let exe_name = if window_covers_at_least_85_pct(frame_rect, monitor_rect) { read_process_exe_name(pid) } else { String::new() };
    scan.probes.push(OwnedProbe {
        hwnd: raw, monitor_id, owner_root_hwnd: resolve_owner_root_hwnd(hwnd),
        flags: (unsafe { IsZoomed(hwnd) }.as_bool(), raw == scan.fg_raw, (ex_style & WS_EX_TOPMOST.0) != 0,
                is_window_behind_desktop_or_wallpaper(hwnd, scan.seen_desktop_host)),
        styles: (style, ex_style), class_name, exe_name, raw_window_rect, rects: (frame_rect, monitor_rect, work_rect),
    });
    BOOL(1)
}

fn resolve_foreground_desktop_monitor(fg: HWND, fg_raw: isize) -> Option<isize> {
    let mut pt = POINT::default();
    let hm = if fg_raw == 0 || !unsafe { IsWindow(Some(fg)) }.as_bool() {
        unsafe { GetCursorPos(&mut pt) }.ok().map(|()| unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) })?
    } else if !is_shell_desktop_or_taskbar_class(&read_window_class(fg)) {
        return None;
    } else if unsafe { GetCursorPos(&mut pt) }.is_ok() {
        unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) }
    } else {
        unsafe { MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) }
    };
    (!hm.is_invalid()).then_some(hm.0 as isize)
}

/// Live single-pass Win32 per-`HMONITOR` window ecology classifier.
pub fn query_window_ecology(ignore_hwnds: &[isize]) -> MonitorEcologySnapshot {
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    let fg = unsafe { GetForegroundWindow() };
    let fg_raw = fg.0 as isize;
    let foreground_is_desktop_monitor = resolve_foreground_desktop_monitor(fg, fg_raw);
    let exclusive_d3d_active = unsafe { SHQueryUserNotificationState() }.is_ok_and(|q| q == QUNS_RUNNING_D3D_FULL_SCREEN);

    let mut scan = ModeScan {
        current_pid: unsafe { GetCurrentProcessId() }, fg_raw,
        seen_desktop_host: false, ignore_hwnds, probes: Vec::with_capacity(24),
    };
    unsafe { let _ = EnumWindows(Some(enum_mode_proc), LPARAM(&mut scan as *mut ModeScan<'_> as isize)); }
    let mut notified_monitors = BTreeSet::new();
    for p in &scan.probes {
        if notified_monitors.insert(p.monitor_id) {
            crate::appbar::notify_observed_monitor_workarea(p.monitor_id, p.rects.1.1, p.rects.2.1);
        }
    }
    let borrowed: Vec<MonitorWindowProbe<'_>> = scan.probes.iter().map(|p| MonitorWindowProbe {
        hwnd: p.hwnd, monitor_id: p.monitor_id, owner_root_hwnd: p.owner_root_hwnd, is_visible: true, is_iconic: false,
        is_zoomed: p.flags.0, is_foreground: p.flags.1, is_topmost: p.flags.2, is_own_process: false, cloaked: 0,
        class_name: &p.class_name, exe_name: &p.exe_name, style: p.styles.0, ex_style: p.styles.1,
        raw_window_rect: p.raw_window_rect, frame_rect: p.rects.0, monitor_rect: p.rects.1, work_rect: p.rects.2,
        is_behind_desktop_or_wallpaper: p.flags.3,
    }).collect();
    let mut snapshot = classify_window_ecology(&borrowed, exclusive_d3d_active, foreground_is_desktop_monitor, ignore_hwnds);
    for desc in crate::dpi::enumerate_all_monitor_metrics() {
        snapshot.modes.entry(desc.hmonitor).or_insert(MonitorWindowMode::NormalFloating);
    }
    snapshot
}

/// Live Win32 per-`HMONITOR` window mode map (`query_window_ecology(ignore_hwnds).modes`).
pub fn query_monitor_window_modes(ignore_hwnds: &[isize]) -> BTreeMap<isize, MonitorWindowMode> {
    query_window_ecology(ignore_hwnds).modes
}

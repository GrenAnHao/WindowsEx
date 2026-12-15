//! Per-monitor 6-gate window ecology classification (`MonitorWindowMode`) and live Win32 scan.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::c_void;
use std::mem::size_of;

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Shell::{QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, FindWindowW, GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetCursorPos,
    GetForegroundWindow, GetWindow, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId,
    IsIconic, IsWindow, IsWindowVisible, IsZoomed, WS_EX_APPWINDOW, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
};
use windows::core::{BOOL, PCWSTR, w};

use super::super::enumerate::{
    is_shell_desktop_or_taskbar_class, query_process_exe_and_aumid, read_dwm_cloaked,
    read_window_class,
};
use super::predicates::{
    is_bottom_aero_snap_rect, is_screenshot_or_overlay_exe, is_true_fullscreen_window_on_monitor,
    is_wallpaper_engine_or_lively_exe,
};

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

/// Combined per-monitor window ecology snapshot including which monitor (if any) currently
/// hosts a true fullscreen window holding foreground focus, plus monitors completely occluded by
/// a fullscreen or maximized non-desktop window.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MonitorEcologySnapshot {
    pub modes: BTreeMap<isize, MonitorWindowMode>,
    pub focused_fullscreen_monitor: Option<isize>,
    pub occluded_monitors: BTreeSet<isize>,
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

/// Pure 6-gate Win11 per-`HMONITOR` window ecology classifier returning per-monitor modes and
/// which monitor (if any) hosts a true fullscreen window holding foreground focus.
pub fn classify_window_ecology(
    windows: &[MonitorWindowProbe<'_>],
    exclusive_d3d_active: bool,
    foreground_is_desktop_monitor: Option<isize>,
    ignore_hwnds: &[isize],
) -> MonitorEcologySnapshot {
    let mut modes: BTreeMap<isize, MonitorWindowMode> = BTreeMap::new();
    let mut fg_mode_on_mon: BTreeMap<isize, MonitorWindowMode> = BTreeMap::new();
    let mut topmost_mode_on_mon: BTreeMap<isize, MonitorWindowMode> = BTreeMap::new();
    let mut zoomed_monitors: BTreeSet<isize> = BTreeSet::new();
    let mut focused_fullscreen_monitor: Option<isize> = None;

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
            if w.is_foreground {
                focused_fullscreen_monitor = Some(w.monitor_id);
            }
            continue;
        }

        let is_noactivate = (w.ex_style & WS_EX_NOACTIVATE.0) != 0;
        let is_appwindow = (w.ex_style & WS_EX_APPWINDOW.0) != 0;
        if is_noactivate && !is_appwindow {
            continue;
        }

        if w.is_zoomed {
            zoomed_monitors.insert(w.monitor_id);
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

    if foreground_is_desktop_monitor.is_some() {
        focused_fullscreen_monitor = None;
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

    let mut occluded_monitors: BTreeSet<isize> = BTreeSet::new();
    for (&mon_id, &mode) in &modes {
        if mode.is_fullscreen()
            || (zoomed_monitors.contains(&mon_id) && foreground_is_desktop_monitor != Some(mon_id))
        {
            occluded_monitors.insert(mon_id);
        }
    }

    MonitorEcologySnapshot {
        modes,
        focused_fullscreen_monitor,
        occluded_monitors,
    }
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
    classify_window_ecology(
        windows,
        exclusive_d3d_active,
        foreground_is_desktop_monitor,
        ignore_hwnds,
    )
    .modes
}

pub(super) fn find_desktop_defview_host_hwnd() -> isize {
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

pub(super) struct WindowFrameRects {
    pub(super) frame: RECT,
    pub(super) raw: Option<(i32, i32, i32, i32)>,
}

pub(super) fn query_window_frame_and_raw_rects(hwnd: HWND) -> Option<WindowFrameRects> {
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
    match (got_ext, got_raw) {
        (true, true) => Some(WindowFrameRects {
            frame: ext_rc,
            raw: Some((raw_rc.left, raw_rc.top, raw_rc.right, raw_rc.bottom)),
        }),
        (true, false) => Some(WindowFrameRects {
            frame: ext_rc,
            raw: None,
        }),
        (false, true) => Some(WindowFrameRects {
            frame: raw_rc,
            raw: Some((raw_rc.left, raw_rc.top, raw_rc.right, raw_rc.bottom)),
        }),
        (false, false) => None,
    }
}

pub(super) fn read_process_exe_name(pid: u32) -> String {
    let (exe_path, _) = query_process_exe_and_aumid(pid);
    exe_path
        .as_deref()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_string()
}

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

pub(super) fn is_window_behind_desktop_or_wallpaper(hwnd: HWND, seen_desktop_defview: bool) -> bool {
    if seen_desktop_defview {
        return true;
    }
    if let Ok(owner) = unsafe { GetWindow(hwnd, GW_OWNER) }
        && !owner.0.is_null()
    {
        let owner_cls = read_window_class(owner);
        if matches!(
            owner_cls.as_str(),
            "Progman" | "WorkerW" | "SHELLDLL_DefView"
        ) {
            return true;
        }
    }
    false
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

    let Some(rects) = query_window_frame_and_raw_rects(hwnd) else {
        return BOOL(1);
    };
    let rc = rects.frame;
    let raw_window_rect = rects.raw;

    let behind_desktop = is_window_behind_desktop_or_wallpaper(hwnd, scan.seen_desktop_defview);
    let exe_name = read_process_exe_name(pid);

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

fn resolve_foreground_desktop_monitor(fg: HWND, fg_raw: isize, defview_host_hwnd: isize) -> Option<isize> {
    if fg_raw == 0 || !unsafe { IsWindow(Some(fg)) }.as_bool() {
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
    }
}

fn to_borrowed_monitor_probes(owned: &[OwnedProbe]) -> Vec<MonitorWindowProbe<'_>> {
    owned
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
        .collect()
}

/// Live Win32 per-`HMONITOR` window ecology classifier combining all 6 Win32 gates
/// (`IsWindowVisible && !IsIconic`, `DWMWA_CLOAKED == 0`, desktop/wallpaper Z-order exclusion,
/// transparent/overlay exclusion, `DWMWA_EXTENDED_FRAME_BOUNDS ±1px`, `SHQueryUserNotificationState`).
pub fn query_window_ecology(ignore_hwnds: &[isize]) -> MonitorEcologySnapshot {
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    let current_pid = unsafe { GetCurrentProcessId() };
    let fg = unsafe { GetForegroundWindow() };
    let fg_raw = fg.0 as isize;
    let defview_host_hwnd = find_desktop_defview_host_hwnd();

    let foreground_is_desktop_monitor =
        resolve_foreground_desktop_monitor(fg, fg_raw, defview_host_hwnd);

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

    let borrowed = to_borrowed_monitor_probes(&scan.probes);
    let mut snapshot = classify_window_ecology(
        &borrowed,
        exclusive_d3d_active,
        foreground_is_desktop_monitor,
        ignore_hwnds,
    );
    for desc in crate::dpi::enumerate_all_monitor_metrics() {
        snapshot
            .modes
            .entry(desc.hmonitor)
            .or_insert(MonitorWindowMode::NormalFloating);
    }
    snapshot
}

/// Live Win32 per-`HMONITOR` window mode map (`query_window_ecology(ignore_hwnds).modes`).
pub fn query_monitor_window_modes(ignore_hwnds: &[isize]) -> BTreeMap<isize, MonitorWindowMode> {
    query_window_ecology(ignore_hwnds).modes
}

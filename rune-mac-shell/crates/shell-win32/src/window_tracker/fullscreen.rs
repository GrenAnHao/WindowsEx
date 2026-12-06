use std::collections::BTreeMap;
use std::ffi::c_void;
use std::mem::size_of;
use std::path::Path;

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Shell::{QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
use windows::Win32::UI::WindowsAndMessaging::{
    CURSOR_SHOWING, CURSORINFO, EnumWindows, FindWindowExW, FindWindowW, GW_OWNER, GWL_EXSTYLE,
    GWL_STYLE, GetClipCursor, GetCursorInfo, GetCursorPos, GetForegroundWindow, GetSystemMetrics,
    GetWindow, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindow,
    IsWindowVisible, IsZoomed, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN, WS_CAPTION, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TRANSPARENT, WS_THICKFRAME,
};
use windows::core::{BOOL, PCWSTR, w};

use super::enumerate::{
    is_shell_desktop_or_taskbar_class, query_process_exe_and_aumid, read_dwm_cloaked,
    read_window_class,
};
use super::events::current_process_id_cached;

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
#[allow(clippy::too_many_lines)]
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

/// Snapshot of OS signals determining whether exclusive gaming / cursor-hidden movie playback
/// requires the bottom Home Indicator to fade out completely (`opacity = 0.0`, no hit rect).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImmersiveHideInput {
    pub is_d3d_fullscreen: bool,
    pub cursor_showing: bool,
    pub cursor_clipped_to_game: bool,
}

impl Default for ImmersiveHideInput {
    fn default() -> Self {
        Self {
            is_d3d_fullscreen: false,
            cursor_showing: true,
            cursor_clipped_to_game: false,
        }
    }
}

/// Pure predicate returning `true` when any immersive condition holds:
/// 1. `QUNS_RUNNING_D3D_FULL_SCREEN`;
/// 2. hardware cursor hidden (`(ci.flags & CURSOR_SHOWING) == 0`);
/// 3. cursor confined to an active game window (`GetClipCursor` < virtual desktop).
#[inline]
pub const fn evaluate_immersive_hide(input: ImmersiveHideInput) -> bool {
    input.is_d3d_fullscreen || !input.cursor_showing || input.cursor_clipped_to_game
}

/// Pure helper deciding whether `clip_rect` confines cursor movement strictly within a subset of
/// `virtual_desktop` (and aligns with `foreground_rect` when available).
#[inline]
pub fn is_clip_rect_confined_to_window(
    clip_rect: super::geometry::ScreenRectPx,
    virtual_desktop: super::geometry::ScreenRectPx,
    foreground_rect: Option<super::geometry::ScreenRectPx>,
) -> bool {
    let vw = virtual_desktop.width();
    let vh = virtual_desktop.height();
    let cw = clip_rect.width();
    let ch = clip_rect.height();
    if vw <= 0 || vh <= 0 || cw <= 0 || ch <= 0 {
        return false;
    }
    let strictly_smaller = cw < vw.saturating_sub(2) || ch < vh.saturating_sub(2);
    if !strictly_smaller {
        return false;
    }
    match foreground_rect {
        Some(fg) if fg.width() > 0 && fg.height() > 0 => {
            const TOL: i32 = 4;
            clip_rect.left >= fg.left.saturating_sub(TOL)
                && clip_rect.top >= fg.top.saturating_sub(TOL)
                && clip_rect.right <= fg.right.saturating_add(TOL)
                && clip_rect.bottom <= fg.bottom.saturating_add(TOL)
        }
        _ => true,
    }
}

/// Samples OS immersive state (`SHQueryUserNotificationState`, `GetCursorInfo`, `GetClipCursor`).
pub fn query_immersive_hide_snapshot(own_hwnds: &[isize]) -> ImmersiveHideInput {
    let is_d3d_fullscreen = unsafe { SHQueryUserNotificationState() }
        .is_ok_and(|quns| quns == QUNS_RUNNING_D3D_FULL_SCREEN);

    let mut ci = CURSORINFO {
        cbSize: size_of::<CURSORINFO>() as u32,
        ..Default::default()
    };
    let cursor_showing = if unsafe { GetCursorInfo(&mut ci) }.is_ok() {
        (ci.flags.0 & CURSOR_SHOWING.0) != 0
    } else {
        true
    };

    let mut cursor_clipped_to_game = false;
    let mut clip = RECT::default();
    if unsafe { GetClipCursor(&mut clip) }.is_ok() {
        let vx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
        let vy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
        let vw = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
        let vh = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
        let virt = super::geometry::ScreenRectPx::new(
            vx,
            vy,
            vx.saturating_add(vw),
            vy.saturating_add(vh),
        );
        let clip_px = super::geometry::ScreenRectPx::new(
            clip.left,
            clip.top,
            clip.right,
            clip.bottom,
        );
        let fg = unsafe { GetForegroundWindow() };
        let fg_rect = if !fg.is_invalid()
            && !own_hwnds.contains(&(fg.0 as isize))
            && unsafe { IsWindowVisible(fg) }.as_bool()
        {
            let mut rc = RECT::default();
            if unsafe { GetWindowRect(fg, &mut rc) }.is_ok() {
                Some(super::geometry::ScreenRectPx::new(
                    rc.left, rc.top, rc.right, rc.bottom,
                ))
            } else {
                None
            }
        } else {
            None
        };
        cursor_clipped_to_game = is_clip_rect_confined_to_window(clip_px, virt, fg_rect);
    }

    ImmersiveHideInput {
        is_d3d_fullscreen,
        cursor_showing,
        cursor_clipped_to_game,
    }
}

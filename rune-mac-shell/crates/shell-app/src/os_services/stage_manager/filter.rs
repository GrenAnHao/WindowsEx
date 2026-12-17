//! 7-layer window eligibility filter & `owned_popups` tree classifier for Stage Manager.

use std::collections::{HashMap, HashSet};
use std::mem::size_of;
use std::path::Path;

use shell_ui::StageWindowRecord;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MONITORINFOEXW, MonitorFromPoint,
    MonitorFromWindow,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GA_ROOT, GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetAncestor, GetPropW,
    GetWindowLongW, GetWindow, GetWindowPlacement, GetWindowRect, GetWindowThreadProcessId,
    InternalGetWindowText, IsIconic, IsWindow, IsWindowVisible, WINDOWPLACEMENT, WS_CHILD,
    WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT,
};
use windows::core::{BOOL, w};

use super::bus::rect_phys_to_dip;
use super::icon_extractor::{query_hwnd_exe_path, query_window_aumid_with_uwp_child, window_class_name};

const MIN_MANAGED_WIDTH_PX: i32 = 96;
const MIN_MANAGED_HEIGHT_PX: i32 = 64;

const PROTECTED_SYSTEM_CLASSES: &[&str] = &[
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "Windows.UI.Core.CoreWindow",
    "IME",
    "MSCTFIME UI",
    "tooltips_class32",
    "Xaml_WindowedPopupClass",
    "MultitaskingViewFrame",
    "ForegroundStaging",
    "NotifyIconOverflowWindow",
];

const PROTECTED_TOOL_KEYWORDS: &[&str] = &[
    "snow_shot",
    "snowshot",
    "snow-shot",
    "snipaste",
    "pixpin",
    "screentogif",
    "screenclippinghost",
    "snippingtool",
    "sharex",
    "lightshot",
    "greenshot",
    "fscapture",
    "flameshot",
    "picpick",
    "qqscreenshot",
    "txscreenshot",
    "wechatscreenshot",
    "powertoys",
    "magnifier",
    "obs64",
    "obs32",
    "bandicam",
    "evcapture",
    "captura",
    "licecap",
    "camtasia",
    "ocam",
    "screenrec",
    "screencap",
    "screenshot",
    "screenclip",
    "apowerrec",
    "kkcapture",
    "luping",
    "gamebar",
    "psr",
];

/// Snapshot attributes fed into the pure 7-layer classifier [`classify_window_eligibility`].
#[derive(Clone, Debug)]
pub struct WindowFilterInput {
    pub hwnd: isize,
    pub is_valid_window: bool,
    pub is_visible: bool,
    pub is_iconic: bool,
    pub is_dwm_cloaked: bool,
    pub is_stage_cloaked: bool,
    pub style: u32,
    pub ex_style: u32,
    pub width_px: i32,
    pub height_px: i32,
    pub is_own_shell_hwnd: bool,
    pub class_name: String,
    pub process_name_lower: String,
    pub title: String,
    pub is_root_window: bool,
    pub has_tasklist_deleted_prop: bool,
    pub is_fullscreen_transparent_mask: bool,
    pub owner_hwnd: Option<isize>,
}

/// Alias highlighting borderless `WS_POPUP` main-window eligibility checks in tests and filter probes.
#[allow(dead_code)]
#[inline]
pub fn is_stage_manageable_window(input: &WindowFilterInput) -> WindowEligibility {
    classify_window_eligibility(input)
}

/// Result of the 7-layer window eligibility filter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowEligibility {
    ManagedTopLevel,
    OwnedPopup { owner_hwnd: isize },
    Excluded(&'static str),
}

/// Evaluates all 7 eligibility layers deterministically for unit tests and live enumeration:
/// 1) Root + valid + visible + not externally DWM-cloaked / `ITaskList_Deleted` / fullscreen transparent mask;
/// 2) Reject `WS_CHILD`, and reject `WS_EX_TOOLWINDOW` / `WS_EX_NOACTIVATE` unless `WS_EX_APPWINDOW`;
/// 3) Admit borderless `WS_POPUP` main apps (e.g. WeChat/Gemini `>= 320×240` or title/sysmenu), else reject `< 96×64`;
/// 4) Reject our own shell windows;
/// 5) Reject protected system classes (IME, tray, desktop wallpaper, XAML popup chrome);
/// 6) Reject screenshot/pin overlays (`Snipaste`, `PixPin`, `ScreenToGif`, `PowerToys`) & transient topmost tools;
/// 7) Bind `GW_OWNER` windows cleanly to their owner as [`WindowEligibility::OwnedPopup`].
pub fn classify_window_eligibility(input: &WindowFilterInput) -> WindowEligibility {
    const WS_POPUP_BIT: u32 = 0x8000_0000;
    const WS_SYSMENU_BIT: u32 = 0x0008_0000;
    const WS_MINIMIZEBOX_BIT: u32 = 0x0002_0000;

    if input.hwnd == 0 || !input.is_valid_window || !input.is_visible || !input.is_root_window {
        return WindowEligibility::Excluded("invisible_or_non_root");
    }
    if input.has_tasklist_deleted_prop {
        return WindowEligibility::Excluded("tasklist_deleted_prop");
    }
    if input.is_fullscreen_transparent_mask && !input.is_stage_cloaked {
        return WindowEligibility::Excluded("fullscreen_transparent_mask");
    }
    if (input.ex_style & WS_EX_TRANSPARENT.0) != 0 && !input.is_stage_cloaked {
        return WindowEligibility::Excluded("click_through_transparent");
    }
    if input.is_iconic && !input.is_stage_cloaked {
        return WindowEligibility::Excluded("minimized_in_dock");
    }
    if input.is_dwm_cloaked && !input.is_stage_cloaked {
        return WindowEligibility::Excluded("externally_dwm_cloaked");
    }

    if input.is_own_shell_hwnd {
        return WindowEligibility::Excluded("own_shell_hwnd");
    }

    if (input.style & WS_CHILD.0) != 0 {
        return WindowEligibility::Excluded("ws_child");
    }
    let has_appwindow = (input.ex_style & WS_EX_APPWINDOW.0) != 0;
    let is_tool = (input.ex_style & WS_EX_TOOLWINDOW.0) != 0;
    let is_noactivate = (input.ex_style & WS_EX_NOACTIVATE.0) != 0;
    if (is_tool || is_noactivate) && !has_appwindow {
        return WindowEligibility::Excluded("toolwindow_or_noactivate");
    }

    if PROTECTED_SYSTEM_CLASSES
        .iter()
        .any(|c| input.class_name.eq_ignore_ascii_case(c))
    {
        return WindowEligibility::Excluded("protected_system_class");
    }

    let class_lower = input.class_name.to_ascii_lowercase();
    let is_overlay_exe = !input.process_name_lower.is_empty() && {
        let exe_candidate = if input.process_name_lower.ends_with(".exe") {
            std::borrow::Cow::Borrowed(input.process_name_lower.as_str())
        } else {
            std::borrow::Cow::Owned(format!("{}.exe", input.process_name_lower))
        };
        shell_win32::is_screenshot_or_overlay_exe(exe_candidate.as_ref())
    };
    if is_overlay_exe
        || shell_win32::is_screenshot_overlay_class(&input.class_name)
        || PROTECTED_TOOL_KEYWORDS
            .iter()
            .any(|kw| input.process_name_lower.contains(kw) || class_lower.contains(kw))
    {
        return WindowEligibility::Excluded("protected_overlay_utility");
    }
    const WS_CAPTION_BIT: u32 = 0x00C0_0000;
    let is_topmost = (input.ex_style & WS_EX_TOPMOST.0) != 0;
    let is_borderless = (input.style & WS_CAPTION_BIT) == 0;
    let is_layered = (input.ex_style & WS_EX_LAYERED.0) != 0;
    if is_topmost
        && !input.is_stage_cloaked
        && ((is_borderless && is_layered)
            || (!has_appwindow && (input.owner_hwnd.is_some() || is_borderless)))
    {
        return WindowEligibility::Excluded("topmost_transient");
    }

    if let Some(owner) = input.owner_hwnd
        && owner != 0
        && owner != input.hwnd
    {
        return WindowEligibility::OwnedPopup { owner_hwnd: owner };
    }

    if (input.style & WS_POPUP_BIT) != 0 {
        let large_main_popup = input.width_px >= 320 && input.height_px >= 240;
        let has_chrome_bits = (input.style & (WS_SYSMENU_BIT | WS_MINIMIZEBOX_BIT)) != 0;
        let has_title = !input.title.trim().is_empty();
        if large_main_popup || has_chrome_bits || has_title {
            return WindowEligibility::ManagedTopLevel;
        }
        return WindowEligibility::Excluded("borderless_small_popup");
    }

    if input.width_px < MIN_MANAGED_WIDTH_PX || input.height_px < MIN_MANAGED_HEIGHT_PX {
        return WindowEligibility::Excluded("too_small");
    }

    WindowEligibility::ManagedTopLevel
}

/// Queries live Win32 window state, classifies eligibility, and attaches `owned_popups` to owners.
pub(super) fn enumerate_stage_windows(
    own_hwnds: &HashSet<isize>,
    stage_cloaked: &HashSet<isize>,
) -> Vec<StageWindowRecord> {
    let mut raw_list: Vec<HWND> = Vec::with_capacity(64);
    unsafe extern "system" fn collect_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let out = unsafe { &mut *(lparam.0 as *mut Vec<HWND>) };
        out.push(hwnd);
        BOOL(1)
    }
    unsafe {
        let _ = EnumWindows(Some(collect_cb), LPARAM(&mut raw_list as *mut Vec<HWND> as isize));
    }

    let mut roots: HashMap<isize, StageWindowRecord> = HashMap::new();
    let mut pending_popups: Vec<(isize, isize)> = Vec::new();

    for hwnd in raw_list {
        match probe_single_window(hwnd, own_hwnds, stage_cloaked) {
            SingleProbe::Record(rec) => {
                roots.insert(rec.hwnd, rec);
            }
            SingleProbe::OwnedPopup { owner, popup } => {
                pending_popups.push((owner, popup));
            }
            SingleProbe::Skip => {}
        }
    }

    for (owner, popup) in pending_popups {
        if let Some(root) = roots.get_mut(&owner)
            && !root.owned_popups.contains(&popup)
        {
            root.owned_popups.push(popup);
        }
    }
    roots.into_values().collect()
}

pub(super) enum SingleProbe {
    Record(StageWindowRecord),
    OwnedPopup { owner: isize, popup: isize },
    Skip,
}

pub(super) fn probe_single_window(
    hwnd: HWND,
    own_hwnds: &HashSet<isize>,
    stage_cloaked: &HashSet<isize>,
) -> SingleProbe {
    let raw = hwnd.0 as isize;
    if raw == 0
        || raw == shell_win32::active_screenshot_overlay_hwnd_hint()
        || !unsafe { IsWindow(Some(hwnd)).as_bool() }
    {
        return SingleProbe::Skip;
    }
    let is_visible = unsafe { IsWindowVisible(hwnd).as_bool() };
    if !is_visible {
        return SingleProbe::Skip;
    }
    let is_iconic = unsafe { IsIconic(hwnd).as_bool() };
    let style = unsafe { GetWindowLongW(hwnd, GWL_STYLE) } as u32;
    let ex_style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;

    let mut cloaked_val: u32 = 0;
    let dwm_cloaked = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&mut cloaked_val as *mut u32).cast(),
            size_of::<u32>() as u32,
        )
    }
    .is_ok()
        && cloaked_val != 0;

    let stage_cloaked_this = stage_cloaked.contains(&raw);
    let (l, t, r, b) = if is_iconic {
        query_reliable_desktop_rect_px(hwnd, None)
    } else {
        let rc = query_extended_or_window_rect(hwnd);
        (rc.left, rc.top, rc.right, rc.bottom)
    };
    let owner_opt = unsafe { GetWindow(hwnd, GW_OWNER) }
        .ok()
        .map(|o| o.0 as isize)
        .filter(|&o| o != 0);
    let cls = window_class_name(hwnd);
    let exe_path = query_hwnd_exe_path(hwnd);
    let proc_lower = exe_path
        .as_deref()
        .and_then(|p| Path::new(p).file_stem())
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();

    let is_root_window = unsafe { GetAncestor(hwnd, GA_ROOT) } == hwnd;
    let has_tasklist_deleted_prop =
        unsafe { !GetPropW(hwnd, w!("ITaskList_Deleted")).is_invalid() };
    let is_fullscreen_transparent_mask = ((ex_style & WS_EX_TRANSPARENT.0) != 0
        && (ex_style & WS_EX_LAYERED.0) != 0
        && (ex_style & WS_EX_APPWINDOW.0) == 0)
        || (!stage_cloaked_this && !is_iconic && {
            let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
            let mut mi = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            !hmon.is_invalid()
                && unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool()
                && {
                    let mon_rc = (
                        mi.rcMonitor.left,
                        mi.rcMonitor.top,
                        mi.rcMonitor.right,
                        mi.rcMonitor.bottom,
                    );
                    let covers_mon =
                        shell_win32::rect_covers_monitor_with_tolerance((l, t, r, b), mon_rc, 2);
                    let mon_w = mon_rc.2 - mon_rc.0;
                    let mon_h = mon_rc.3 - mon_rc.1;
                    let multi_mon = covers_mon
                        && ((r - l) > mon_w.saturating_add(64)
                            || (b - t) > mon_h.saturating_add(64));
                    let exe_file = exe_path
                        .as_deref()
                        .and_then(|p| Path::new(p).file_name())
                        .and_then(|s| s.to_str())
                        .unwrap_or("");
                    shell_win32::is_fullscreen_capture_overlay_candidate(
                        &cls,
                        exe_file,
                        style,
                        ex_style,
                        covers_mon,
                        multi_mon,
                    )
                }
        });
    let filter_in = WindowFilterInput {
        hwnd: raw,
        is_valid_window: true,
        is_visible,
        is_iconic,
        is_dwm_cloaked: dwm_cloaked,
        is_stage_cloaked: stage_cloaked_this,
        style,
        ex_style,
        width_px: if is_iconic && stage_cloaked_this { 800 } else { r - l },
        height_px: if is_iconic && stage_cloaked_this { 600 } else { b - t },
        is_own_shell_hwnd: own_hwnds.contains(&raw),
        class_name: cls,
        process_name_lower: proc_lower.clone(),
        title: read_window_title_fast(hwnd),
        is_root_window,
        has_tasklist_deleted_prop,
        is_fullscreen_transparent_mask,
        owner_hwnd: owner_opt,
    };

    match classify_window_eligibility(&filter_in) {
        WindowEligibility::Excluded(_) => SingleProbe::Skip,
        WindowEligibility::OwnedPopup { owner_hwnd } => {
            SingleProbe::OwnedPopup { owner: owner_hwnd, popup: raw }
        }
        WindowEligibility::ManagedTopLevel => {
            let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
            let dpi_scale = (dpi as f32 / 96.0).max(1.0);
            let monitor_device = query_monitor_device_name(hwnd);
            let app_key = resolve_app_key_from_parts(hwnd, &proc_lower);
            let mut owner_pid = 0u32;
            unsafe {
                let _ = GetWindowThreadProcessId(hwnd, Some(&mut owner_pid));
            }
            SingleProbe::Record(StageWindowRecord {
                hwnd: raw,
                owner_pid,
                monitor_device,
                app_key,
                desktop_rect_dip: rect_phys_to_dip(l, t, r, b, dpi_scale),
                dpi_scale,
                is_minimized: is_iconic,
                owned_popups: Vec::new(),
                pre_drag_rect_dip: None,
                origin_stage_id: None,
            })
        }
    }
}

/// Probes a single HWND cleanly for `desktop_rect_dip`, `monitor_device`, `dpi_scale`, and
/// `is_minimized` updates without blocking UI threads.
pub(super) fn query_extended_or_window_rect(hwnd: HWND) -> RECT {
    let mut rc = RECT::default();
    let ok = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut rc as *mut RECT).cast(),
            size_of::<RECT>() as u32,
        )
    }
    .is_ok();
    if !ok || rc.right <= rc.left || rc.bottom <= rc.top {
        unsafe {
            let _ = GetWindowRect(hwnd, &mut rc);
        }
    }
    rc
}

/// Non-blocking title lookup via `InternalGetWindowText` (never sends `WM_GETTEXT` across processes).
#[allow(dead_code)]
pub(crate) fn read_window_title_fast(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let len = unsafe { InternalGetWindowText(hwnd, &mut buf) };
    if len > 0 {
        String::from_utf16_lossy(&buf[..len as usize])
    } else {
        String::new()
    }
}

/// Queries a valid desktop rectangle in physical pixels, refusing OS minimized coordinates
/// `(-32000, -32000)` by falling back to `saved_fallback` or `GetWindowPlacement::rcNormalPosition`.
pub(super) fn query_reliable_desktop_rect_px(
    hwnd: HWND,
    saved_fallback: Option<(i32, i32, i32, i32)>,
) -> (i32, i32, i32, i32) {
    let is_valid_rect = |l: i32, t: i32, r: i32, b: i32| -> bool {
        l > -16_000 && t > -16_000 && (r - l) >= 32 && (b - t) >= 32
    };
    if !unsafe { IsIconic(hwnd).as_bool() } {
        let rc = query_extended_or_window_rect(hwnd);
        if is_valid_rect(rc.left, rc.top, rc.right, rc.bottom) {
            return (rc.left, rc.top, rc.right, rc.bottom);
        }
    }
    if let Some((l, t, r, b)) = saved_fallback
        && is_valid_rect(l, t, r, b)
    {
        return (l, t, r, b);
    }
    let mut wp = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    if unsafe { GetWindowPlacement(hwnd, &mut wp) }.is_ok() {
        let r = wp.rcNormalPosition;
        if is_valid_rect(r.left, r.top, r.right, r.bottom) {
            return (r.left, r.top, r.right, r.bottom);
        }
    }
    saved_fallback.unwrap_or((100, 100, 900, 680))
}

fn resolve_app_key_from_parts(hwnd: HWND, proc_lower: &str) -> String {
    query_window_aumid_with_uwp_child(hwnd)
        .map(|s| s.to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if !proc_lower.is_empty() {
                proc_lower.to_string()
            } else {
                format!("hwnd:{}", hwnd.0 as isize)
            }
        })
}

/// Resolves the canonical lowercase Stage Manager `app_key` for an external top-level HWND.
pub(crate) fn resolve_window_app_key(hwnd: HWND) -> String {
    let proc_lower = query_hwnd_exe_path(hwnd)
        .as_deref()
        .and_then(|p| Path::new(p).file_stem())
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    resolve_app_key_from_parts(hwnd, &proc_lower)
}

pub(crate) fn query_monitor_device_name(hwnd: HWND) -> String {
    let is_iconic = unsafe { IsIconic(hwnd).as_bool() };
    let mut rc = RECT::default();
    let has_rc = unsafe { GetWindowRect(hwnd, &mut rc) }.is_ok();
    let use_normal_center = is_iconic || !has_rc || rc.left <= -10_000 || rc.top <= -10_000;
    let hmon = if use_normal_center {
        let mut wp = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        if unsafe { GetWindowPlacement(hwnd, &mut wp) }.is_ok() {
            let nr = wp.rcNormalPosition;
            if nr.left > -10_000 && nr.top > -10_000 && nr.right > nr.left && nr.bottom > nr.top {
                let pt = POINT {
                    x: (nr.left + nr.right) / 2,
                    y: (nr.top + nr.bottom) / 2,
                };
                unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) }
            } else {
                unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) }
            }
        } else {
            unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) }
        }
    } else {
        unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) }
    };
    let mut mi = MONITORINFOEXW::default();
    mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    let ok = unsafe { GetMonitorInfoW(hmon, (&mut mi as *mut MONITORINFOEXW).cast::<MONITORINFO>()) }
        .as_bool();
    if !ok {
        return "\\\\.\\DISPLAY1".to_string();
    }
    let len = mi.szDevice.iter().position(|&c| c == 0).unwrap_or(mi.szDevice.len());
    let name = String::from_utf16_lossy(&mi.szDevice[..len]);
    if name.is_empty() { "\\\\.\\DISPLAY1".to_string() } else { name }
}

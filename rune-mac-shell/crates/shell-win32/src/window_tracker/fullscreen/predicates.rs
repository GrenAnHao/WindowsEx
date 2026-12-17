//! Pure fullscreen geometry, Aero Snap, workarea-policy truth, and exclusion predicates.

use std::path::Path;
use windows::Win32::UI::WindowsAndMessaging::{WS_CAPTION, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT};

pub use crate::appbar::{is_menubar_workarea_established, set_menubar_workarea_established};

const WALLPAPER_EXES: &[&str] = &[
    "wallpaper32.exe", "wallpaper64.exe", "webwallpaper32.exe", "lively.exe", "livelywpf.exe", "lively.cefsharp.exe",
];
const SCREENSHOT_TOOL_EXES: &[&str] = &[
    "screenclippinghost.exe", "snippingtool.exe", "sharex.exe", "pixpin.exe", "snipaste.exe", "lightshot.exe",
    "greenshot.exe", "snow_shot.exe", "snowshot.exe", "snow-shot.exe", "fscapture.exe", "flameshot.exe",
    "picpick.exe", "snip.exe", "screentogif.exe", "qqscreenshot.exe", "txscreenshot.exe", "wechatscreenshot.exe",
];
const RECORDING_TOOL_EXES: &[&str] = &[
    "obs64.exe", "obs32.exe", "bandicam.exe", "bdcam.exe", "evcapture.exe", "captura.exe",
    "captura.cli.exe", "licecap.exe", "ocam.exe", "camtasia.exe", "camrecorder.exe", "apowerrec.exe",
    "kkcapture.exe", "action.exe", "mirillis.exe", "fraps.exe", "dxtory.exe", "gamebar.exe",
    "gamebarftserver.exe", "psr.exe", "faststone.exe", "screenrecorder.exe", "luping.exe",
    "xunjieluping.exe", "higeshiluping.exe", "geekersoft.exe", "fonepaw.exe", "recforth.exe",
    "zdsoft.exe", "dingtalkscreenshot.exe", "feishucapture.exe", "larkcapture.exe",
];
const CAPTURE_TOOL_SUBSTRINGS: &[&str] = &[
    "screenshot", "screencap", "screenrec", "screenclip", "snipaste", "pixpin", "evcapture",
    "bandicam", "apowerrec", "luping",
];
const OVERLAY_EXES: &[&str] = &["everythingtoolbar.exe"];

#[inline]
pub(super) fn exe_filename_lower(exe_name: &str) -> String {
    Path::new(exe_name).file_name().and_then(|n| n.to_str()).unwrap_or(exe_name).trim().to_ascii_lowercase()
}

/// Pure rectangle helper returning `true` when `win_rc` covers `mon_rc` exactly.
pub fn rect_covers_monitor(win_rc: (i32, i32, i32, i32), mon_rc: (i32, i32, i32, i32)) -> bool {
    rect_covers_monitor_with_tolerance(win_rc, mon_rc, 0)
}

/// Pure rectangle helper returning `true` when `win_rc` covers `mon_rc` within `±tol_px`.
#[inline]
pub fn rect_covers_monitor_with_tolerance(
    win_rc: (i32, i32, i32, i32), mon_rc: (i32, i32, i32, i32), tol_px: i32,
) -> bool {
    let tol = tol_px.max(0);
    mon_rc.2 > mon_rc.0 && mon_rc.3 > mon_rc.1
        && win_rc.0 <= mon_rc.0.saturating_add(tol) && win_rc.1 <= mon_rc.1.saturating_add(tol)
        && win_rc.2 >= mon_rc.2.saturating_sub(tol) && win_rc.3 >= mon_rc.3.saturating_sub(tol)
}

/// Pure helper detecting Win11 Aero Snap / half-screen windows flush against `work_rc.bottom`.
#[inline]
pub fn is_bottom_aero_snap_rect(win_rc: (i32, i32, i32, i32), work_rc: (i32, i32, i32, i32)) -> bool {
    let (work_w, work_h) = (work_rc.2 - work_rc.0, work_rc.3 - work_rc.1);
    let (win_w, win_h) = (win_rc.2 - win_rc.0, win_rc.3 - win_rc.1);
    work_w > 0 && work_h > 0 && win_w > 0 && win_h >= 64
        && (win_rc.3 - work_rc.3).abs() <= 2 && f64::from(win_w) >= f64::from(work_w) * 0.45
}

pub(crate) fn is_wallpaper_engine_or_lively_exe(exe_name: &str) -> bool {
    WALLPAPER_EXES.contains(&exe_filename_lower(exe_name).as_str())
}

/// Returns `true` when `exe_name` matches a known interactive screenshot or screen-recording tool
/// (including unambiguous third-party capture stem patterns).
pub fn is_capture_tool_exe(exe_name: &str) -> bool {
    let lower = exe_filename_lower(exe_name);
    if lower.is_empty() || is_wallpaper_engine_or_lively_exe(&lower) {
        return false;
    }
    SCREENSHOT_TOOL_EXES.contains(&lower.as_str())
        || RECORDING_TOOL_EXES.contains(&lower.as_str())
        || CAPTURE_TOOL_SUBSTRINGS.iter().any(|kw| lower.contains(kw))
}

/// Returns `true` when `exe_name` matches a known interactive screenshot or screen-recording executable.
pub fn is_known_screenshot_tool_exe(exe_name: &str) -> bool {
    is_capture_tool_exe(exe_name)
}

/// Returns `true` when `exe_name` matches a screenshot, screen-recording, or overlay utility.
pub fn is_screenshot_or_overlay_exe(exe_name: &str) -> bool {
    let lower = exe_filename_lower(exe_name);
    is_capture_tool_exe(&lower)
        || OVERLAY_EXES.contains(&lower.as_str())
        || lower.starts_with("powertoys.")
}

/// Transient unreserved-workarea check: returns `true` only when `work_top` has not deducted the
/// MenuBar and the zoomed captioned window exhibits true top DWM border overhang (`<= mon_top - 4`).
#[inline]
pub const fn is_transient_unreserved_maximized_window(
    mon_top: i32, work_top: i32, menubar_px: i32, is_zoomed: bool,
    raw_window_rect: Option<(i32, i32, i32, i32)>, style: u32,
) -> bool {
    let eff_menubar = if menubar_px > 2 { menubar_px } else { 28 };
    if !is_zoomed || (style & WS_CAPTION.0) == 0
        || work_top >= mon_top.saturating_add(eff_menubar).saturating_sub(2)
        || work_top > mon_top.saturating_add(1)
    {
        return false;
    }
    matches!(raw_window_rect, Some(raw) if raw.1 <= mon_top.saturating_sub(4))
}

/// Returns `true` when `raw_window_rect` overhangs all 4 edges of `monitor_rect` by `>= 4 px`
/// (the standard Win10/11 `SM_CXFRAME + SM_CXPADDEDBORDER` invisible DWM resize border of an
/// `IsZoomed` captioned window maximized to a full-monitor work area).
#[inline]
pub const fn has_maximized_dwm_frame_overhang(
    raw_window_rect: Option<(i32, i32, i32, i32)>,
    monitor_rect: (i32, i32, i32, i32),
) -> bool {
    matches!(
        raw_window_rect,
        Some(raw)
            if raw.0 <= monitor_rect.0.saturating_sub(4)
                && raw.1 <= monitor_rect.1.saturating_sub(4)
                && raw.2 >= monitor_rect.2.saturating_add(4)
                && raw.3 >= monitor_rect.3.saturating_add(4)
    )
}

/// Pure `TrueFullscreen` predicate evaluating live kernel `work_rect` truth without relying
/// on the sticky `menubar_workarea_established` flag.
#[allow(clippy::too_many_arguments)]
#[inline]
pub fn is_true_fullscreen_window_on_monitor_with_policy(
    d3d_fullscreen_on_monitor: bool, ext_rect: (i32, i32, i32, i32),
    raw_window_rect: Option<(i32, i32, i32, i32)>, monitor_rect: (i32, i32, i32, i32),
    work_rect: (i32, i32, i32, i32), menubar_px: i32, is_zoomed: bool, style: u32,
    _menubar_workarea_established: bool,
) -> bool {
    if d3d_fullscreen_on_monitor { return true; }
    if !rect_covers_monitor_with_tolerance(ext_rect, monitor_rect, 1) { return false; }
    let eff_menubar = if menubar_px > 2 { menubar_px } else { 28 };
    let work_top_reserved = work_rect.1 >= monitor_rect.1.saturating_add(eff_menubar).saturating_sub(2)
        || work_rect.1 > monitor_rect.1.saturating_add(1);
    let work_bottom_reserved = work_rect.3 < monitor_rect.3.saturating_sub(1);
    !( !work_top_reserved
        && !work_bottom_reserved
        && is_zoomed
        && (style & WS_CAPTION.0) != 0
        && has_maximized_dwm_frame_overhang(raw_window_rect, monitor_rect) )
}

/// Class-aware `TrueFullscreen` predicate: non-UWP (`class_name != "ApplicationFrameWindow"`)
/// windows with `is_zoomed && (style & WS_CAPTION) != 0` and 4-edge DWM frame overhang are
/// ALWAYS Win32 maximized windows (even transiently after silent `SPI_SETWORKAREA` restored
/// `work_rect.top` before the window re-snapped), whereas Chromium/Win32 `F11` (`raw == mon`),
/// `WS_POPUP` borderless apps, D3D fullscreen, and UWP `ApplicationFrameWindow` covering a
/// reserved `work_rect` are recognized as `TrueFullscreen`.
#[allow(clippy::too_many_arguments)]
#[inline]
pub fn is_true_fullscreen_window_on_monitor_for_class(
    d3d_fullscreen_on_monitor: bool,
    class_name: &str,
    ext_rect: (i32, i32, i32, i32),
    raw_window_rect: Option<(i32, i32, i32, i32)>,
    monitor_rect: (i32, i32, i32, i32),
    work_rect: (i32, i32, i32, i32),
    menubar_px: i32,
    is_zoomed: bool,
    style: u32,
    menubar_workarea_established: bool,
) -> bool {
    if d3d_fullscreen_on_monitor {
        return true;
    }
    if !rect_covers_monitor_with_tolerance(ext_rect, monitor_rect, 1) {
        return false;
    }
    let captioned_zoomed_overhang = is_zoomed
        && (style & WS_CAPTION.0) != 0
        && has_maximized_dwm_frame_overhang(raw_window_rect, monitor_rect);
    if captioned_zoomed_overhang && !class_name.eq_ignore_ascii_case("ApplicationFrameWindow") {
        return false;
    }
    is_true_fullscreen_window_on_monitor_with_policy(
        false,
        ext_rect,
        raw_window_rect,
        monitor_rect,
        work_rect,
        menubar_px,
        is_zoomed,
        style,
        menubar_workarea_established,
    )
}

/// Evaluates `TrueFullscreen` using the global [`is_menubar_workarea_established`] atomic state.
#[allow(clippy::too_many_arguments)]
#[inline]
pub fn is_true_fullscreen_window_on_monitor(
    d3d_fullscreen_on_monitor: bool, ext_rect: (i32, i32, i32, i32),
    raw_window_rect: Option<(i32, i32, i32, i32)>, monitor_rect: (i32, i32, i32, i32),
    work_top: i32, menubar_px: i32, is_zoomed: bool, style: u32,
) -> bool {
    is_true_fullscreen_window_on_monitor_with_policy(
        d3d_fullscreen_on_monitor, ext_rect, raw_window_rect, monitor_rect,
        (monitor_rect.0, work_top, monitor_rect.2, monitor_rect.3),
        menubar_px, is_zoomed, style, is_menubar_workarea_established(),
    )
}

#[inline]
pub(super) fn is_excluded_tool_or_transparent(ex_style: u32) -> bool {
    (ex_style & (WS_EX_TOOLWINDOW.0 | WS_EX_TRANSPARENT.0)) != 0
}

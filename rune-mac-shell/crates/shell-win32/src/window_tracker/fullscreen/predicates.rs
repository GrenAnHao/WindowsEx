//! Pure fullscreen geometry, Aero Snap, workarea-policy truth, and exclusion predicates.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::UI::WindowsAndMessaging::{WS_CAPTION, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT};

static MENUBAR_WORKAREA_ESTABLISHED: AtomicBool = AtomicBool::new(false);

const WALLPAPER_EXES: &[&str] = &[
    "wallpaper32.exe", "wallpaper64.exe", "webwallpaper32.exe", "lively.exe", "livelywpf.exe", "lively.cefsharp.exe",
];
const SCREENSHOT_TOOL_EXES: &[&str] = &[
    "screenclippinghost.exe", "snippingtool.exe", "sharex.exe", "pixpin.exe", "snipaste.exe", "lightshot.exe",
    "greenshot.exe", "snow_shot.exe", "snowshot.exe", "snow-shot.exe", "fscapture.exe", "flameshot.exe",
    "picpick.exe", "snip.exe", "screentogif.exe", "qqscreenshot.exe", "txscreenshot.exe", "wechatscreenshot.exe",
];
const OVERLAY_EXES: &[&str] = &[
    "everythingtoolbar.exe", "obs64.exe", "obs32.exe", "bandicam.exe", "evcapture.exe", "captura.exe",
    "licecap.exe", "ocam.exe", "camtasia.exe",
];

/// Returns whether top-MenuBar work-area reservation is currently established by the shell.
#[inline]
pub fn is_menubar_workarea_established() -> bool {
    MENUBAR_WORKAREA_ESTABLISHED.load(Ordering::Acquire)
}

/// Updates whether top-MenuBar work-area reservation is currently established.
#[inline]
pub fn set_menubar_workarea_established(established: bool) {
    MENUBAR_WORKAREA_ESTABLISHED.store(established, Ordering::Release);
}

#[inline]
fn exe_filename_lower(exe_name: &str) -> String {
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

/// Returns `true` when `exe_name` matches a known interactive screenshot tool executable.
pub fn is_known_screenshot_tool_exe(exe_name: &str) -> bool {
    SCREENSHOT_TOOL_EXES.contains(&exe_filename_lower(exe_name).as_str())
}

/// Returns `true` when `exe_name` matches a screenshot, screen-recording, or overlay utility.
pub fn is_screenshot_or_overlay_exe(exe_name: &str) -> bool {
    let lower = exe_filename_lower(exe_name);
    SCREENSHOT_TOOL_EXES.contains(&lower.as_str()) || OVERLAY_EXES.contains(&lower.as_str()) || lower.starts_with("powertoys.")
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

/// Pure `TrueFullscreen` predicate with explicit `menubar_workarea_established` policy.
#[allow(clippy::too_many_arguments)]
#[inline]
pub fn is_true_fullscreen_window_on_monitor_with_policy(
    d3d_fullscreen_on_monitor: bool, ext_rect: (i32, i32, i32, i32),
    raw_window_rect: Option<(i32, i32, i32, i32)>, monitor_rect: (i32, i32, i32, i32),
    work_rect: (i32, i32, i32, i32), menubar_px: i32, is_zoomed: bool, style: u32,
    menubar_workarea_established: bool,
) -> bool {
    if d3d_fullscreen_on_monitor { return true; }
    if !rect_covers_monitor_with_tolerance(ext_rect, monitor_rect, 1) { return false; }
    if menubar_workarea_established { return true; }
    let eff_menubar = if menubar_px > 2 { menubar_px } else { 28 };
    let work_top_reserved = work_rect.1 >= monitor_rect.1.saturating_add(eff_menubar).saturating_sub(2)
        || work_rect.1 > monitor_rect.1.saturating_add(1);
    if !work_top_reserved && work_rect.3 >= monitor_rect.3.saturating_sub(1) && is_zoomed && (style & WS_CAPTION.0) != 0 {
        let raw_overhangs_dwm = raw_window_rect.is_some_and(|raw| {
            raw.1 <= monitor_rect.1.saturating_sub(4) && raw.0 <= monitor_rect.0.saturating_sub(4) && raw.2 >= monitor_rect.2.saturating_add(4)
        });
        if raw_overhangs_dwm { return false; }
    }
    true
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

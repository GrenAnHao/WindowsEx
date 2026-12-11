use std::ffi::c_void;
use std::path::Path;
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, GetClassNameW, SMTO_ABORTIFHUNG, SMTO_NORMAL, SendMessageTimeoutW, WM_COPYDATA,
};
use windows::core::{BOOL, GUID};

use crate::explorer_guard::find_explorer_primary_tray_hwnd;

use super::super::enumerate::{build_explorer_rect_probe_payload, sanitize_tray_tooltip};
use super::super::types::{
    COPYDATA_TRAY_GET_RECT, ExplorerAllowlistedTrayGuid, TrayClickKind,
    classify_explorer_allowlisted_guid,
};

pub(super) fn fold_alnum_lower(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn primary_tooltip_head(s: &str) -> &str {
    let s = s.split('·').next().unwrap_or(s).trim();
    s.split(" - ").next().unwrap_or(s).trim()
}

#[inline]
pub(in crate::tray) fn uia_match_exe_stem<'a>(guid_opt: Option<&str>, exe_path: &'a str) -> &'a str {
    if classify_explorer_allowlisted_guid(guid_opt).is_some() {
        return "";
    }
    Path::new(exe_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .trim()
}

#[inline]
pub(in crate::tray) fn should_fallback_explorer_bluetooth_after_post(
    explorer_allowlisted: Option<ExplorerAllowlistedTrayGuid>,
    kind: TrayClickKind,
    reacted: bool,
) -> bool {
    explorer_allowlisted == Some(ExplorerAllowlistedTrayGuid::Bluetooth)
        && matches!(kind, TrayClickKind::LeftClick | TrayClickKind::DoubleClick)
        && !reacted
}

pub(crate) fn tray_uia_label_matches(
    guid_opt: Option<&str>,
    item_tooltip: &str,
    exe_stem: &str,
    el_auto_id: &str,
    el_raw_name: &str,
) -> bool {
    let guid_needle = guid_opt
        .unwrap_or("")
        .trim()
        .trim_matches(['{', '}'])
        .to_ascii_lowercase();
    let auto_lower = el_auto_id.trim().to_ascii_lowercase();
    if !guid_needle.is_empty() && auto_lower.contains(&guid_needle) {
        return true;
    }

    let clean_name = sanitize_tray_tooltip(el_raw_name).to_lowercase();
    if clean_name.is_empty() {
        return false;
    }

    let clean_tip = sanitize_tray_tooltip(item_tooltip).to_lowercase();
    if !clean_tip.is_empty() {
        if clean_name == clean_tip
            || clean_name.contains(&clean_tip)
            || clean_tip.contains(&clean_name)
        {
            return true;
        }
        let tip_head = primary_tooltip_head(&clean_tip);
        let name_head = primary_tooltip_head(&clean_name);
        if tip_head.chars().count() >= 2
            && name_head.chars().count() >= 2
            && (name_head == tip_head
                || name_head.contains(tip_head)
                || tip_head.contains(name_head))
        {
            return true;
        }
    }

    if classify_explorer_allowlisted_guid(guid_opt).is_some() {
        return false;
    }
    let stem_folded = fold_alnum_lower(exe_stem);
    let name_folded = fold_alnum_lower(&clean_name);
    stem_folded.chars().count() >= 4
        && !name_folded.is_empty()
        && (name_folded.contains(&stem_folded) || stem_folded.contains(&name_folded))
}

/// Pure classifier identifying third-party system tray icon elements inside Windows 11's
/// `Shell_TrayWnd` / `TopLevelWindowForOverflowXamlIsland` XAML UIA trees while rejecting
/// built-in taskbar chrome (chevron, clock, quick settings, input indicator, widgets, etc.).
pub(in crate::tray) fn is_uia_tray_icon_element(
    class_lower: &str,
    auto_lower: &str,
    name_lower: &str,
) -> bool {
    let is_system_chrome = |s: &str| {
        s.contains("chevron")
            || s.contains("clock")
            || s.contains("showdesktop")
            || s.contains("inputindicator")
            || s.contains("actioncenter")
            || s.contains("notificationcenter")
            || s.contains("controlcenter")
            || s.contains("touchkeyboard")
            || s.contains("virtualtouchpad")
            || s.contains("penmenu")
            || s.contains("copilot")
            || s.contains("omnibox")
            || s.contains("taskview")
            || s.contains("startbutton")
            || s.contains("searchbutton")
            || s.contains("widget")
            || s.contains("systemtray.notification")
            || s.contains("systemtray.accentbutton")
    };
    if is_system_chrome(class_lower) || is_system_chrome(auto_lower) {
        return false;
    }
    if class_lower.contains("notifyicon") || auto_lower.contains("notifyitem") {
        return true;
    }
    class_lower == "systemtray.normalbutton"
        && !auto_lower.starts_with("systemtrayicon")
        && !name_lower.is_empty()
}

/// Explorer's XAML island host child of a `Shell_TrayWnd` / overflow flyout window
/// (`Windows.UI.Composition.DesktopWindowContentBridge`).
pub(in crate::tray) fn find_explorer_tray_content_bridge(host: HWND) -> Option<HWND> {
    unsafe extern "system" fn enum_child(hwnd: HWND, lparam: LPARAM) -> BOOL {
        unsafe {
            let out = &mut *(lparam.0 as *mut Option<HWND>);
            let mut class_buf = [0u16; 80];
            let len = GetClassNameW(hwnd, &mut class_buf);
            if utf16_eq(
                &class_buf[..len as usize],
                "Windows.UI.Composition.DesktopWindowContentBridge",
            ) {
                *out = Some(hwnd);
                return BOOL(0);
            }
            BOOL(1)
        }
    }
    let mut found: Option<HWND> = None;
    unsafe {
        let _ = EnumChildWindows(
            Some(host),
            Some(enum_child),
            LPARAM(&mut found as *mut Option<HWND> as isize),
        );
    }
    found
}

#[inline]
fn utf16_eq(units: &[u16], ascii: &str) -> bool {
    units.len() == ascii.len()
        && units
            .iter()
            .zip(ascii.bytes())
            .all(|(&u, b)| u == u16::from(b))
}

/// One `shell32!Shell_NotifyIconGetRect` `WM_COPYDATA(dwData = 3)` round trip sent DIRECTLY to
/// Explorer's real `Shell_TrayWnd` (`msg`: `2` = size, `1` = position). Returns
/// `(sent, LRESULT)`.
pub(in crate::tray) fn send_explorer_rect_probe(
    explorer_hwnd: HWND,
    hwnd: isize,
    uid: u32,
    guid: GUID,
    msg: u32,
) -> (bool, usize) {
    let (wparam, mut buf) = build_explorer_rect_probe_payload(hwnd, uid, guid, msg);
    let cds = COPYDATASTRUCT {
        dwData: COPYDATA_TRAY_GET_RECT,
        cbData: buf.len() as u32,
        lpData: buf.as_mut_ptr() as *mut c_void,
    };
    let mut res: usize = 0;
    let sent = super::super::tap_rects::with_tap_rect_answers_suspended(|| unsafe {
        SendMessageTimeoutW(
            explorer_hwnd,
            WM_COPYDATA,
            wparam,
            LPARAM(&cds as *const COPYDATASTRUCT as isize),
            SMTO_ABORTIFHUNG | SMTO_NORMAL,
            40,
            Some(&mut res),
        )
    });
    (sent.0 != 0, res)
}

/// Explorer's own answer for one icon's current screen rect, asked directly of Explorer's real
/// `Shell_TrayWnd` — never through `Shell_NotifyIconGetRect`, which in our process resolves to our
/// own top-most proxy and mirrors MenuBar rects instead. `Some` only while Explorer actually
/// renders the icon (for a collapsed icon: with the overflow flyout open by Explorer itself).
pub(super) fn explorer_tray_icon_rect_direct(hwnd: isize, uid: u32, guid: GUID) -> Option<RECT> {
    let explorer_hwnd = find_explorer_primary_tray_hwnd()?;
    let (size_ok, size_res) = send_explorer_rect_probe(explorer_hwnd, hwnd, uid, guid, 2);
    let (pos_ok, pos_res) = send_explorer_rect_probe(explorer_hwnd, hwnd, uid, guid, 1);
    decode_explorer_rect_lresults(size_ok, size_res, pos_ok, pos_res)
}

/// Decodes Explorer's two `Shell_NotifyIconGetRect` LRESULT answers (`2` = size, `1` = position,
/// each `LOWORD | HIWORD << 16`) into a screen rect. `None` for every "not registered / collapsed
/// in overflow" answer (`0`, `-1`, `0xFFFFFFFF`) or an empty size.
#[inline]
pub(in crate::tray) fn decode_explorer_rect_lresults(
    size_ok: bool,
    size_res: usize,
    pos_ok: bool,
    pos_res: usize,
) -> Option<RECT> {
    let not_registered =
        |ok: bool, res: usize| !ok || res == 0 || res == u32::MAX as usize || (res as isize) == -1;
    if not_registered(size_ok, size_res) {
        return None;
    }
    let width = (size_res & 0xFFFF) as u16 as i16;
    let height = ((size_res >> 16) & 0xFFFF) as u16 as i16;
    if width <= 0 || height <= 0 {
        return None;
    }
    if not_registered(pos_ok, pos_res) {
        return None;
    }
    let x = (pos_res & 0xFFFF) as u16 as i16 as i32;
    let y = ((pos_res >> 16) & 0xFFFF) as u16 as i16 as i32;
    Some(RECT {
        left: x,
        top: y,
        right: x + width as i32,
        bottom: y + height as i32,
    })
}

/// Center-distance tolerant rect match: Explorer reports the icon's glyph rect while the UIA
/// element bounds cover the whole `NotifyIconView` button, so exact equality never holds.
#[inline]
pub(in crate::tray) fn tray_uia_rect_matches(expected: RECT, actual: RECT) -> bool {
    let expected_cx = (expected.left + expected.right) / 2;
    let expected_cy = (expected.top + expected.bottom) / 2;
    let actual_cx = (actual.left + actual.right) / 2;
    let actual_cy = (actual.top + actual.bottom) / 2;
    let tolerance = ((expected.right - expected.left)
        .max(expected.bottom - expected.top)
        / 2)
        .max(8);
    (expected_cx - actual_cx).abs() <= tolerance && (expected_cy - actual_cy).abs() <= tolerance
}

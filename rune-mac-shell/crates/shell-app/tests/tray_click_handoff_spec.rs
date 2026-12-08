//! Deterministic spec for the MenuBar System Tray click handoff — pure packing / anchor /
//! foreground / menu-alignment / acrylic-cover decisions with zero live HWND side effects:
//!
//! 1. **Byte-level callback protocol**: every message posted to a tray owner has
//!    `Msg == u_callback_message` (`WM_CONTEXTMENU` / `NIN_SELECT` travel inside `lParam`, never
//!    as the window message id); `NOTIFYICON_VERSION_4` packing is selected by exact `== 4`
//!    equality (a `uTimeout`-polluted `uVersion` such as `10000` is legacy).
//! 2. **Physical-pixel anchor**: icon center x at the exact MenuBar bottom edge (never DIP, no
//!    inset); negative secondary-monitor coordinates survive the signed 16-bit packing.
//! 3. **Cursor pinning**: the physical cursor is pinned to the icon center only when off the icon.
//! 4. **Menu MenuBar alignment**: a menu shown by the clicked pid inside the 350 ms window whose
//!    top edge invades the MenuBar strip is moved to `menubar.bottom + 2` exactly once (zero loop).
//! 5. **Argus acrylic cover**: a fresh WGC frame at `t = 30 ms` never ends the Genie hold before
//!    `300 ms`; the dissolve is exactly 2 frames.
//! 6. **Static redline**: no shell-drawn substitute tray menu exists anywhere in the workspace.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use shell_compositor::{
    GENIE_OVERLAY_EX_STYLE_BITS, HANDOFF_HOLD_DWM_ACRYLIC_COVER_MS, HandoffHoldConfig,
    HandoffHoldFsm, HandoffPhase, HandoffReleaseReason,
};
use shell_win32::{
    TRAY_CLICK_MENU_ALIGN_GAP_PX, TRAY_CLICK_MENU_ALIGN_WINDOW_MS, TrayClickKind, TrayIconEntry,
    TrayMenuAlignEvent, TrayMenuAlignMove, TrayMenuMenubarAlignFsm, WINEVENT_OBJECT_SHOW,
    WINEVENT_OBJECT_LOCATIONCHANGE, WINEVENT_SYSTEM_MENUPOPUPSTART, compute_tray_click_anchor_pt_phys,
    normalize_tray_protocol_version, pack_tray_click_messages_with_anchor, pack_tray_params,
    pinned_cursor_pos_for_tray_click, tray_click_event_sequence, tray_icon_center_pt_phys,
    tray_uses_v4_protocol,
};
use shell_win32::NOTIFYICON_VERSION_3;
use windows::Win32::UI::Shell::{NIN_SELECT, NOTIFYICON_VERSION_4};
use windows::Win32::UI::WindowsAndMessaging::{
    WM_CONTEXTMENU, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_RBUTTONDOWN, WM_RBUTTONUP,
};

fn entry(callback_message: u32, uid: u32, version: u32) -> TrayIconEntry {
    TrayIconEntry {
        id: "spec:1".into(),
        hwnd: 0x0012_3456,
        uid,
        callback_message,
        version,
        exe_name: "demo.exe".into(),
        tooltip: "Demo".into(),
        is_visible: true,
        ..Default::default()
    }
}

#[inline]
fn low_word(v: usize) -> usize {
    v & 0xFFFF
}

#[inline]
fn high_word(v: usize) -> usize {
    (v >> 16) & 0xFFFF
}

#[test]
fn tray_click_packing_uses_physical_pixels_never_dip_at_150_percent_dpi() {
    // Primary display: 3840x2160 physical px at 150 % => 2560x1440 DIP. A logical 1500 DIP
    // anchor is 2250 physical px.
    let scale = 1.5_f32;
    let logical_x_dip = 1500.0_f32;
    let physical_x = (logical_x_dip * scale).round() as i32;
    assert_eq!(physical_x, 2250);
    let menubar = ScreenRectPx::new(0, 0, 3840, 42);
    let icon = ScreenRectPx::new(physical_x - 16, 0, physical_x + 16, 42);
    let anchor = compute_tray_click_anchor_pt_phys(icon, Some(menubar));
    assert_eq!(anchor, (2250, 42), "anchor = icon center x, exactly the MenuBar bottom edge");
    let cursor = tray_icon_center_pt_phys(Some(icon)).expect("non-empty icon rect");
    assert_eq!(cursor, (2250, 21));

    // NOTIFYICON_VERSION_4: wParam == MAKEWPARAM(x, y), lParam == MAKELPARAM(msg, uid).
    let v4 = entry(0x8001, 1, NOTIFYICON_VERSION_4);
    let (w, l) = pack_tray_params(&v4, WM_CONTEXTMENU, anchor);
    assert_eq!(low_word(w), 2250, "x must be the PHYSICAL 2250 px, never the DIP 1500");
    assert_ne!(low_word(w), 1500);
    assert_eq!(high_word(w), 42);
    assert_eq!(low_word(l as usize), WM_CONTEXTMENU as usize);
    assert_eq!(high_word(l as usize), 1);

    let right = pack_tray_click_messages_with_anchor(&v4, TrayClickKind::RightClick, cursor, anchor);
    assert_eq!(right.len(), 3, "v4 right-click = RBUTTONDOWN + RBUTTONUP + CONTEXTMENU");
    for m in &right {
        assert_eq!(low_word(m.wparam), 2250, "every v4 event carries the physical anchor x");
        assert_eq!(high_word(m.wparam), 42);
        assert_eq!(m.message, 0x8001, "v4 context menu travels through the callback message");
    }
    assert_eq!(right[2].lparam as u32 & 0xFFFF, WM_CONTEXTMENU);

    let left = pack_tray_click_messages_with_anchor(&v4, TrayClickKind::LeftClick, cursor, anchor);
    // WM_LBUTTONDOWN -> WM_LBUTTONUP -> NIN_SELECT (no WM_MOUSEMOVE inside a click).
    let left_seq: Vec<u32> = left.iter().map(|m| m.lparam as u32 & 0xFFFF).collect();
    assert_eq!(left_seq, vec![WM_LBUTTONDOWN, WM_LBUTTONUP, NIN_SELECT]);
    assert_eq!(low_word(left[2].wparam), 2250);
}

/// Rule 6 byte-level assertion #1: `u_callback_message = 0x8001, u_id = 1, u_version = 4,
/// anchor = (2350, 42)` -> the 3 right-click messages all have `Msg == 0x8001` (never
/// `0x007B`); the 3rd has `wParam == MAKEWPARAM(2350, 42)` and `lParam == MAKELPARAM(0x007B, 1)`.
#[test]
fn spec_v4_right_click_three_messages_all_through_callback_message() {
    let v4 = entry(0x8001, 1, NOTIFYICON_VERSION_4);
    let anchor = (2350i32, 42i32);
    let right = pack_tray_click_messages_with_anchor(&v4, TrayClickKind::RightClick, (2350, 21), anchor);
    assert_eq!(right.len(), 3);
    for m in &right {
        assert_eq!(m.message, 0x8001, "Msg must be u_callback_message");
        assert_ne!(m.message, 0x007B, "WM_CONTEXTMENU must NEVER be the Msg argument");
        assert_eq!(m.wparam, ((42usize) << 16) | 2350usize, "wParam == MAKEWPARAM(2350, 42)");
    }
    assert_eq!(right[0].lparam, ((1isize) << 16) | WM_RBUTTONDOWN as isize);
    assert_eq!(right[1].lparam, ((1isize) << 16) | WM_RBUTTONUP as isize);
    assert_eq!(right[2].lparam, ((1isize) << 16) | 0x007B, "lParam == MAKELPARAM(0x007B, 1)");
    assert_eq!(right[2].lparam, 0x0001_007Bisize);

    let left = pack_tray_click_messages_with_anchor(&v4, TrayClickKind::LeftClick, (2350, 21), anchor);
    assert_eq!(left.len(), 3);
    assert!(left.iter().all(|m| m.message == 0x8001));
    assert_eq!(left[2].lparam, ((1isize) << 16) | NIN_SELECT as isize);
}

/// Rule 6 byte-level assertion #2: `u_callback_message = 0x8002, u_id = 7, u_version = 10000`
/// (uTimeout pollution) or `u_version = 0` -> strict legacy layout: `Msg == 0x8002`,
/// `wParam == 7`, `lParam == WM_RBUTTONDOWN / WM_RBUTTONUP` (never coordinates in wParam).
#[test]
fn spec_polluted_or_zero_version_uses_legacy_protocol_exactly() {
    for version in [10_000u32, 5_000, 0] {
        let legacy = entry(0x8002, 7, version);
        assert!(!tray_uses_v4_protocol(version));
        assert_eq!(normalize_tray_protocol_version(version), 0);
        let right = pack_tray_click_messages_with_anchor(&legacy, TrayClickKind::RightClick, (2350, 21), (2350, 42));
        assert_eq!(right.len(), 2, "legacy right-click = RBUTTONDOWN + RBUTTONUP only");
        let seq: Vec<(u32, usize, isize)> = right.iter().map(|m| (m.message, m.wparam, m.lparam)).collect();
        assert_eq!(
            seq,
            vec![(0x8002, 7, WM_RBUTTONDOWN as isize), (0x8002, 7, WM_RBUTTONUP as isize)],
            "version {version}: Msg == 0x8002, wParam == 7, lParam == event"
        );
        let left = pack_tray_click_messages_with_anchor(&legacy, TrayClickKind::LeftClick, (2350, 21), (2350, 42));
        assert_eq!(left.len(), 2);
        assert_eq!(left[1].lparam, WM_LBUTTONUP as isize);
        assert!(left.iter().all(|m| m.message == 0x8002 && m.wparam == 7));
    }
    // v3 adds NIN_SELECT / WM_CONTEXTMENU as EVENTS through the same callback message.
    let v3 = entry(0x8002, 7, NOTIFYICON_VERSION_3);
    assert_eq!(
        tray_click_event_sequence(&v3, TrayClickKind::RightClick),
        vec![WM_RBUTTONDOWN, WM_RBUTTONUP, WM_CONTEXTMENU]
    );
    assert_eq!(
        tray_click_event_sequence(&v3, TrayClickKind::LeftClick),
        vec![WM_LBUTTONDOWN, WM_LBUTTONUP, NIN_SELECT]
    );
    assert_eq!(
        tray_click_event_sequence(&v3, TrayClickKind::DoubleClick),
        vec![WM_LBUTTONDBLCLK, WM_LBUTTONUP]
    );
    let v3_right = pack_tray_click_messages_with_anchor(&v3, TrayClickKind::RightClick, (1, 1), (2350, 42));
    assert_eq!(v3_right.len(), 3);
    assert!(v3_right.iter().all(|m| m.message == 0x8002 && m.wparam == 7));
    assert_eq!(v3_right[2].lparam, WM_CONTEXTMENU as isize);
}

#[test]
fn tray_click_packing_preserves_negative_secondary_monitor_physical_coordinates() {
    let v4 = entry(0x8001, 7, NOTIFYICON_VERSION_4);
    let anchor = (-400, 40);
    let (w, _) = pack_tray_params(&v4, WM_RBUTTONDOWN, anchor);
    // i16 round-trip: -400 -> 0xFE70 -> GET_X_LPARAM -> -400, no truncation.
    assert_eq!(low_word(w), (-400_i16) as u16 as usize);
    assert_eq!(low_word(w) as u16 as i16, -400);
    assert_eq!(high_word(w) as u16 as i16, 40);
    // Large positive 4K physical coordinates also survive.
    let (w4k, _) = pack_tray_params(&v4, WM_CONTEXTMENU, (3839, 2159));
    assert_eq!(low_word(w4k) as u16 as i16, 3839);
    assert_eq!(high_word(w4k) as u16 as i16, 2159);
}

#[test]
fn tray_click_cursor_is_pinned_to_icon_center_only_when_off_the_icon() {
    let icon = ScreenRectPx::new(3790, 0, 3830, 42);
    assert_eq!(tray_icon_center_pt_phys(Some(icon)), Some((3810, 21)));
    assert_eq!(tray_icon_center_pt_phys(None), None);
    assert_eq!(tray_icon_center_pt_phys(Some(ScreenRectPx::new(5, 5, 5, 9))), None);

    assert_eq!(
        pinned_cursor_pos_for_tray_click(Some(icon), (3800, 10), (3810, 21)),
        None,
        "cursor already on the icon must never be moved"
    );
    assert_eq!(
        pinned_cursor_pos_for_tray_click(Some(icon), (100, 600), (3810, 21)),
        Some((3810, 21)),
        "fast swipe-through / keyboard trigger pins the cursor to the icon center"
    );
    assert_eq!(
        pinned_cursor_pos_for_tray_click(None, (100, 600), (3810, 21)),
        None,
        "without an icon rect the cursor is never moved"
    );
}

/// Rule 6 menu-alignment assertion: the clicked pid shows a menu at `t = 120 ms` with
/// `rect = [2200, 8, 2420, 320]` -> ONE move to `y = menubar_bottom_px + 2`; a later position
/// event leaves the move count at exactly 1 (zero loop).
#[test]
fn tray_menu_shown_by_clicked_pid_is_aligned_below_menubar_once_without_loop() {
    let clicked_pid = 0x1F4_u32;
    let menubar_bottom_px = 42i32;
    let menubar = ScreenRectPx::new(1920, 0, 3840, menubar_bottom_px);
    let icon = ScreenRectPx::new(2298, 0, 2322, menubar_bottom_px);
    let work = ScreenRectPx::new(1920, menubar_bottom_px, 3840, 1080);
    let mut fsm = TrayMenuMenubarAlignFsm::arm(
        HashSet::from([clicked_pid]),
        menubar,
        icon,
        work,
        HashSet::new(),
        10_000,
    );
    assert_eq!(TRAY_CLICK_MENU_ALIGN_WINDOW_MS, 1_000);
    assert_eq!(TRAY_CLICK_MENU_ALIGN_GAP_PX, 2);

    let menu = 0x0030_0201isize;
    let ev = |event: u32, rect: ScreenRectPx, now_ms: u64| TrayMenuAlignEvent {
        event,
        pid: clicked_pid,
        hwnd: menu,
        rect,
        style: shell_win32::TRAY_POPUP_WS_POPUP,
        is_maximized: false,
        is_menu_class: false,
        max_width_px: 520,
        now_ms,
    };
    let rect = ScreenRectPx::new(2200, 8, 2420, 320);
    let first = fsm.on_event(&ev(WINEVENT_OBJECT_SHOW, rect, 10_120));
    assert_eq!(
        first,
        Some(TrayMenuAlignMove { hwnd: menu, x: 2200, y: menubar_bottom_px + 2 })
    );
    assert_eq!(fsm.moved_count(), 1);
    // The LOCATIONCHANGE our own SetWindowPos provokes (within 2 px tolerance) and a duplicate
    // MENUPOPUPSTART leave the move count at 1 (zero loop).
    assert!(fsm.on_event(&ev(WINEVENT_OBJECT_LOCATIONCHANGE, ScreenRectPx::new(2200, 44, 2420, 356), 10_136)).is_none());
    assert!(fsm.on_event(&ev(WINEVENT_SYSTEM_MENUPOPUPSTART, rect, 10_150)).is_none());
    assert_eq!(fsm.moved_count(), 1, "move count must stay 1 (zero loop)");
    // Outside the 1000 ms window a brand-new popup is not touched.
    assert!(
        fsm.on_event(&TrayMenuAlignEvent {
            hwnd: menu + 1,
            ..ev(WINEVENT_OBJECT_SHOW, rect, 10_000 + TRAY_CLICK_MENU_ALIGN_WINDOW_MS + 1)
        })
        .is_none()
    );
}

/// Rule 6 Argus acrylic-cover assertion: `SC_RESTORE` at `t = 0`, first brand-new WGC frame
/// at `t = 30 ms` -> the hold keeps `opacity == 1.0` for the full `300 ms`, then exactly
/// 2 dissolve frames. The overlay HWND is click-through / no-activate / layered throughout.
#[test]
fn genie_handoff_hold_keeps_full_cover_300ms_despite_fresh_wgc_frame_at_30ms() {
    assert_eq!(HANDOFF_HOLD_DWM_ACRYLIC_COVER_MS, 300);
    let mut fsm = HandoffHoldFsm::new(HandoffHoldConfig::default());
    fsm.begin_hold();
    assert_eq!(fsm.on_hold_tick(false, true, 16), HandoffPhase::Holding);
    assert_eq!(fsm.on_hold_tick(true, true, 30), HandoffPhase::Holding, "fresh frame at 30 ms must not end the cover");
    assert!(fsm.fresh_frame_latched());
    for elapsed in [50u32, 100, 150, 200, 250, 299] {
        assert_eq!(fsm.on_hold_tick(false, true, elapsed), HandoffPhase::Holding);
        assert_eq!(fsm.opacity(), 1.0, "opacity must stay 1.0 at {elapsed} ms");
    }
    assert_eq!(fsm.on_hold_tick(false, true, 300), HandoffPhase::Dissolving);
    assert_eq!(fsm.release_reason(), HandoffReleaseReason::FreshFrameComposed);
    assert_eq!(fsm.advance_dissolve_frame(), (0.5, HandoffPhase::Dissolving));
    assert_eq!(fsm.advance_dissolve_frame(), (0.0, HandoffPhase::Complete));
    // Never a bare flush-count release, and the no-frame fallback is >= the acrylic cover.
    let mut silent = HandoffHoldFsm::new(HandoffHoldConfig::default());
    silent.begin_hold();
    assert_eq!(silent.on_hold_tick(false, true, 299), HandoffPhase::Holding);
    assert_eq!(silent.on_hold_tick(false, true, 450), HandoffPhase::Dissolving);
    assert_eq!(silent.release_reason(), HandoffReleaseReason::MaxHoldElapsed);
    // Click-through cover contract.
    let bits = GENIE_OVERLAY_EX_STYLE_BITS;
    assert_eq!(bits & 0x0000_0020, 0x0000_0020, "WS_EX_TRANSPARENT");
    assert_eq!(bits & 0x0800_0000, 0x0800_0000, "WS_EX_NOACTIVATE");
    assert_eq!(bits & 0x0008_0000, 0x0008_0000, "WS_EX_LAYERED");
}

/// Rule 6 static redline: no shell-drawn substitute tray menu, no "open app / show in explorer"
/// tray actions, and no executable launch from a tray click anywhere in production sources.
#[test]
fn static_redline_no_fake_tray_menu_and_no_exe_launch_on_tray_click() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("crates/");
    let mut files = Vec::new();
    collect_rs_files(crates, &mut files);
    assert!(files.len() > 20, "workspace sources must be discovered");
    // The two Chinese copy needles are assembled at runtime so a global grep for the retired
    // fallback-menu strings finds literally zero occurrences in the whole workspace.
    let forbidden_zh: [String; 2] = [
        ["限制", "原生右键菜单"].concat(),
        ["在资源管理器", "中显示"].concat(),
    ];
    let mut needles: Vec<&str> = vec![
        "tray_menu_open_app",
        "tray_menu_open_location",
        "tray_menu_elevated_hint",
        "TrayElevatedFallback",
        "open_tray_fallback_menu",
        "open_elevated_tray_fallback_menu",
        "\"tray_open:\"",
        "\"tray_reveal:\"",
        "wake_tray_entry",
        "pack_legacy_tray_contextmenu",
    ];
    needles.extend(forbidden_zh.iter().map(String::as_str));
    let mut violations = Vec::new();
    for path in &files {
        let src = fs::read_to_string(path).unwrap_or_default();
        for needle in &needles {
            if src.contains(*needle) {
                violations.push(format!("{} contains forbidden `{needle}`", path.display()));
            }
        }
        if path.ends_with("shell-win32\\src\\tray.rs")
            && let Some(start) = src.find("fn wake_tray_application(")
            && let Some(end) = src[start..].find("\n}\n")
        {
            let body = &src[start..start + end];
            assert!(
                !body.contains("ShellExecute"),
                "wake_tray_application must never launch an executable: {:?}",
                body.lines().filter(|l| l.contains("ShellExecute")).collect::<Vec<_>>()
            );
        }
    }
    assert!(
        violations.is_empty(),
        "fake tray menu redline violated: {violations:?}"
    );
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n == "tests" || n == "target" || n == "vendor") {
                continue;
            }
            collect_rs_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

use shell_win32::ScreenRectPx;

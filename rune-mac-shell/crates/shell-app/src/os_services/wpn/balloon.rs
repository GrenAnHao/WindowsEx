//! System Tray `NIF_INFO` balloon notification convergence contract (Design D8 / Task 3.5).
//!
//! In Shell mode (`replace-explorer-shell`), legacy Win32 apps send tray balloon notifications via
//! `Shell_NotifyIcon(NIM_MODIFY, NIF_INFO)`. This module defines:
//! - [`TrayBalloon`]: pure-Rust input DTO from the tray host.
//! - [`convert_tray_balloon`]: converts `TrayBalloon` into either:
//!   - [`TrayBalloonAction::Show`] (`WpnNotification` with `aumid = "tray:<exe>"`) for the shared
//!     banner queue, or
//!   - [`TrayBalloonAction::Withdraw`] when `body` (`szInfo`) is empty (Windows' retraction contract).
//! - Callback posting helpers for `NIN_BALLOONSHOW` (`0x0402`), `NIN_BALLOONHIDE` (`0x0403`),
//!   `NIN_BALLOONTIMEOUT` (`0x0404`), and `NIN_BALLOONUSERCLICK` (`0x0405`) supporting both
//!   `NOTIFYICON_VERSION_4` and legacy v0/v3 `Shell_NotifyIcon` callback ABI.

use std::ffi::c_void;

use shell_win32::{current_windows_filetime, filetime_to_unix_secs};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, GetWindowThreadProcessId, IsWindow, PostMessageW,
};

use super::WpnNotification;

/// `NIN_BALLOONSHOW` (`WM_USER + 2`) — sent when the balloon banner becomes visible.
pub const NIN_BALLOONSHOW: u32 = 0x0402;
/// `NIN_BALLOONHIDE` (`WM_USER + 3`) — sent when the balloon is hidden programmatically.
pub const NIN_BALLOONHIDE: u32 = 0x0403;
/// `NIN_BALLOONTIMEOUT` (`WM_USER + 4`) — sent when the balloon expires or is dismissed by close.
pub const NIN_BALLOONTIMEOUT: u32 = 0x0404;
/// `NIN_BALLOONUSERCLICK` (`WM_USER + 5`) — sent when the user clicks the balloon banner.
pub const NIN_BALLOONUSERCLICK: u32 = 0x0405;
/// `NOTIFYICON_VERSION_4` (`4`) callback parameter packing version.
pub const NOTIFYICON_VERSION_4: u32 = 4;

/// Pure-Rust callback target retained on balloon-originated [`WpnNotification`] items so the UI
/// layer can post `NIN_BALLOONSHOW` / `NIN_BALLOONUSERCLICK` back to the tray owner without
/// touching Win32 handles directly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayBalloonCallbackTarget {
    pub owner_hwnd: isize,
    pub uid: u32,
    pub callback_message: u32,
    pub protocol_version: u32,
}

/// Pure-Rust DTO representing an incoming `Shell_NotifyIcon(NIF_INFO)` balloon event.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TrayBalloon {
    /// Synthetic notification ID allocated by the tray host.
    pub id: u32,
    /// Owning application `HWND` (stored as `isize`).
    pub owner_hwnd: isize,
    /// Tray icon identifier (`NOTIFYICONDATAW::uID`).
    pub uid: u32,
    /// Tray icon callback message (`NOTIFYICONDATAW::uCallbackMessage`).
    pub callback_message: u32,
    /// Negotiated `NOTIFYICON_VERSION*` (`0`, `3`, or `4`).
    pub protocol_version: u32,
    /// Executable file name or full path (normalized into `aumid = "tray:<exe>"`).
    pub exe_name: String,
    /// Optional friendly app name override (falls back to executable stem).
    pub app_name: Option<String>,
    /// Balloon heading (`NOTIFYICONDATAW::szInfoTitle`).
    pub title: String,
    /// Balloon body (`NOTIFYICONDATAW::szInfo`); empty string withdraws any active balloon.
    pub body: String,
    /// Raw `NOTIFYICONDATAW::dwInfoFlags` bitfield (`NIIF_*`).
    pub info_flags: u32,
    /// Arrival time in 100ns Windows `FILETIME` ticks (`0` fills current UTC FILETIME).
    pub arrival_time: i64,
}

/// Result of converting a [`TrayBalloon`] into a shared banner-queue action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayBalloonAction {
    /// Enqueue or refresh (in-place by `(aumid, tag)`) this notification banner.
    Show(Box<WpnNotification>),
    /// Empty `szInfo` body received: withdraw the matching balloon card from the banner queue.
    Withdraw {
        aumid: String,
        tag: String,
        owner_hwnd: isize,
        uid: u32,
    },
}

/// Computes the canonical `aumid = "tray:<exe>"` identifier for a tray balloon source.
pub fn tray_balloon_aumid(exe_name: &str) -> String {
    let leaf = exe_name
        .trim()
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if leaf.is_empty() {
        "tray:unknown".to_string()
    } else {
        format!("tray:{leaf}")
    }
}

/// Computes the deterministic per-icon replacement tag so repeated balloons from the same tray
/// icon refresh in-place and empty-body withdrawal matches accurately.
pub fn tray_balloon_tag(owner_hwnd: isize, uid: u32) -> String {
    format!("tray-balloon:{owner_hwnd:#x}:{uid}")
}

fn derive_tray_app_name(balloon: &TrayBalloon) -> String {
    if let Some(custom) = balloon
        .app_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return custom.to_string();
    }
    let leaf = balloon
        .exe_name
        .trim()
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or("")
        .trim();
    let stem = leaf
        .strip_suffix(".exe")
        .or_else(|| leaf.strip_suffix(".EXE"))
        .unwrap_or(leaf)
        .trim();
    if !stem.is_empty() {
        stem.to_string()
    } else {
        "Tray".to_string()
    }
}

/// Converts a [`TrayBalloon`] into either [`TrayBalloonAction::Show`] (`WpnNotification`) or
/// [`TrayBalloonAction::Withdraw`] when `body` is empty (Design D8).
pub fn convert_tray_balloon(balloon: &TrayBalloon) -> TrayBalloonAction {
    let aumid = tray_balloon_aumid(&balloon.exe_name);
    let tag = tray_balloon_tag(balloon.owner_hwnd, balloon.uid);
    let body = balloon.body.trim();
    if body.is_empty() {
        return TrayBalloonAction::Withdraw {
            aumid,
            tag,
            owner_hwnd: balloon.owner_hwnd,
            uid: balloon.uid,
        };
    }

    let app_name = derive_tray_app_name(balloon);
    let title_trimmed = balloon.title.trim();
    let title = if title_trimmed.is_empty() {
        app_name.clone()
    } else {
        title_trimmed.to_string()
    };
    let arrival_time = if balloon.arrival_time > 0 {
        balloon.arrival_time
    } else {
        current_windows_filetime()
    };

    TrayBalloonAction::Show(Box::new(WpnNotification {
        id: balloon.id,
        aumid,
        parent_id: None,
        app_name,
        title,
        body: body.to_string(),
        attribution: String::new(),
        launch: String::new(),
        activation_type: "tray_balloon".to_string(),
        scenario: String::new(),
        tag,
        group: "tray".to_string(),
        arrival_time,
        arrival_unix_secs: filetime_to_unix_secs(arrival_time),
        app_logo: None,
        icon_uri: None,
        tray_balloon: Some(TrayBalloonCallbackTarget {
            owner_hwnd: balloon.owner_hwnd,
            uid: balloon.uid,
            callback_message: balloon.callback_message,
            protocol_version: balloon.protocol_version,
        }),
    }))
}

/// Packs `(wParam, lParam)` for a Win32 `Shell_NotifyIcon` balloon callback message (`NIN_BALLOON*`)
/// according to `NOTIFYICON_VERSION_4` vs legacy v0/v3 protocol rules.
pub fn pack_balloon_callback_params(
    target: &TrayBalloonCallbackTarget,
    event_code: u32,
    anchor_pt: (i32, i32),
) -> (usize, isize) {
    if target.protocol_version >= NOTIFYICON_VERSION_4 {
        let x = (anchor_pt.0 as i16) as u16 as usize;
        let y = (anchor_pt.1 as i16) as u16 as usize;
        let wparam = x | (y << 16);
        let lparam = ((event_code & 0xFFFF) | ((target.uid & 0xFFFF) << 16)) as isize;
        (wparam, lparam)
    } else {
        (target.uid as usize, event_code as isize)
    }
}

/// Asynchronously posts a `NIN_BALLOON*` callback (`NIN_BALLOONSHOW`, `NIN_BALLOONUSERCLICK`,
/// `NIN_BALLOONTIMEOUT`, `NIN_BALLOONHIDE`) to the tray icon's owning window via `PostMessageW`.
///
/// Grants foreground permission via `AllowSetForegroundWindow(owner_pid)` prior to posting
/// `NIN_BALLOONUSERCLICK`.
pub fn post_balloon_event(
    target: &TrayBalloonCallbackTarget,
    event_code: u32,
    anchor_pt: (i32, i32),
) -> bool {
    if target.owner_hwnd == 0 || target.callback_message == 0 {
        return false;
    }
    let hwnd = HWND(target.owner_hwnd as *mut c_void);
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return false;
    }
    if event_code == NIN_BALLOONUSERCLICK {
        let mut pid: u32 = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid != 0 {
                let _ = AllowSetForegroundWindow(pid);
            }
        }
    }
    let (wparam, lparam) = pack_balloon_callback_params(target, event_code, anchor_pt);
    unsafe { PostMessageW(Some(hwnd), target.callback_message, WPARAM(wparam), LPARAM(lparam)) }
        .is_ok()
}

/// Posts `NIN_BALLOONSHOW` (`0x0402`) when a balloon banner is presented.
pub fn post_balloon_show(target: &TrayBalloonCallbackTarget, anchor_pt: (i32, i32)) -> bool {
    post_balloon_event(target, NIN_BALLOONSHOW, anchor_pt)
}

/// Posts `NIN_BALLOONUSERCLICK` (`0x0405`) when the user clicks a balloon banner.
pub fn post_balloon_user_click(target: &TrayBalloonCallbackTarget, anchor_pt: (i32, i32)) -> bool {
    post_balloon_event(target, NIN_BALLOONUSERCLICK, anchor_pt)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_balloon_converts_to_wpn_notification_with_tray_aumid_and_callback_target() {
        let balloon = TrayBalloon {
            id: 77,
            owner_hwnd: 0x0012_3456,
            uid: 9,
            callback_message: 0x8001,
            protocol_version: NOTIFYICON_VERSION_4,
            exe_name: r"C:\Program Files\Clash\clash-verge.exe".into(),
            app_name: Some("Clash Verge".into()),
            title: "Proxy Connected".into(),
            body: "Global tunnel active on Hong Kong node".into(),
            info_flags: 1,
            arrival_time: 133_500_000_000_000_000,
        };

        let action = convert_tray_balloon(&balloon);
        match action {
            TrayBalloonAction::Show(notif) => {
                assert_eq!(notif.id, 77);
                assert_eq!(notif.aumid, "tray:clash-verge.exe");
                assert_eq!(notif.app_name, "Clash Verge");
                assert_eq!(notif.title, "Proxy Connected");
                assert_eq!(notif.body, "Global tunnel active on Hong Kong node");
                assert_eq!(notif.activation_type, "tray_balloon");
                assert_eq!(notif.tag, "tray-balloon:0x123456:9");
                assert_eq!(notif.group, "tray");
                assert!(notif.arrival_unix_secs > 1_700_000_000);
                let cb = notif.tray_balloon.expect("callback target must be attached");
                assert_eq!(cb.owner_hwnd, 0x0012_3456);
                assert_eq!(cb.uid, 9);
                assert_eq!(cb.callback_message, 0x8001);
                assert_eq!(cb.protocol_version, NOTIFYICON_VERSION_4);
            }
            TrayBalloonAction::Withdraw { .. } => panic!("expected Show for non-empty body"),
        }
    }

    #[test]
    fn empty_body_balloon_emits_withdraw_signal_matching_show_tag() {
        let balloon = TrayBalloon {
            id: 78,
            owner_hwnd: 0x0012_3456,
            uid: 9,
            callback_message: 0x8001,
            protocol_version: 3,
            exe_name: "WeChat.exe".into(),
            app_name: None,
            title: "Ignored".into(),
            body: "   ".into(),
            info_flags: 0,
            arrival_time: 0,
        };

        assert_eq!(
            convert_tray_balloon(&balloon),
            TrayBalloonAction::Withdraw {
                aumid: "tray:wechat.exe".into(),
                tag: "tray-balloon:0x123456:9".into(),
                owner_hwnd: 0x0012_3456,
                uid: 9,
            }
        );
    }

    #[test]
    fn callback_param_packing_matches_v4_and_legacy_protocols_for_show_and_click() {
        let v4 = TrayBalloonCallbackTarget {
            owner_hwnd: 0x100,
            uid: 42,
            callback_message: 0x8001,
            protocol_version: NOTIFYICON_VERSION_4,
        };
        let (w_show, l_show) = pack_balloon_callback_params(&v4, NIN_BALLOONSHOW, (1920, 48));
        assert_eq!(w_show & 0xFFFF, 1920);
        assert_eq!((w_show >> 16) & 0xFFFF, 48);
        assert_eq!((l_show as u32) & 0xFFFF, NIN_BALLOONSHOW);
        assert_eq!(((l_show as u32) >> 16) & 0xFFFF, 42);

        let (w_click, l_click) =
            pack_balloon_callback_params(&v4, NIN_BALLOONUSERCLICK, (1600, 96));
        assert_eq!(w_click & 0xFFFF, 1600);
        assert_eq!((w_click >> 16) & 0xFFFF, 96);
        assert_eq!((l_click as u32) & 0xFFFF, NIN_BALLOONUSERCLICK);
        assert_eq!(((l_click as u32) >> 16) & 0xFFFF, 42);

        let legacy = TrayBalloonCallbackTarget {
            protocol_version: 0,
            ..v4
        };
        assert_eq!(
            pack_balloon_callback_params(&legacy, NIN_BALLOONSHOW, (100, 200)),
            (42, NIN_BALLOONSHOW as isize)
        );
        assert_eq!(
            pack_balloon_callback_params(&legacy, NIN_BALLOONUSERCLICK, (100, 200)),
            (42, NIN_BALLOONUSERCLICK as isize)
        );

        // Posting to null/invalid HWND must fail cleanly without panicking.
        let invalid = TrayBalloonCallbackTarget {
            owner_hwnd: 0,
            ..legacy
        };
        assert!(!post_balloon_show(&invalid, (0, 0)));
        assert!(!post_balloon_user_click(&invalid, (0, 0)));
    }
}

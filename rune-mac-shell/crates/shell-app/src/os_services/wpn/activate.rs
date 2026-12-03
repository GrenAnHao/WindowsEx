//! Toast notification click-replay activation with strict STA vs MTA apartment separation
//! (Design D7 / Task 3.1).
//!
//! | `activationType` / `launch` | Action | Thread |
//! |---|---|---|
//! | `protocol`, or `launch` starting with `http://`, `https://`, `ms-` | `ShellExecuteW("open", launch)` | Dedicated STA worker |
//! | `foreground` / `background` + `NotificationGUID` in registry | `CoCreateInstance(CLSCTX_LOCAL_SERVER)` → `INotificationActivationCallback::Activate` | MTA pool (`submit_mta`) |
//! | Fallback (no GUID or COM activation failure) | Focus existing window matching `aumid` | Dedicated STA worker |

use std::ptr;
use std::thread;

use shell_win32::{
    ComGuard, RunningWindowInfo, enumerate_taskbar_windows, focus_specific_hwnd,
    friendly_app_name_from_primary_id,
};
use windows::Win32::System::Com::{CLSCTX_LOCAL_SERVER, CoCreateInstance};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{GUID, HSTRING, PCWSTR, w};
use windows_registry::{CURRENT_USER, LOCAL_MACHINE};

use super::super::thread_pool::submit_mta;
use super::WpnNotification;

/// `INotificationActivationCallback` input payload element matching Windows `NOTIFICATION_USER_INPUT_DATA`.
#[repr(C)]
pub struct NotificationUserInputData {
    pub key: *const u16,
    pub value: *const u16,
}

#[allow(non_snake_case, dead_code)]
mod activation_com_iface {
    use windows::core::{HRESULT, PCWSTR};

    use super::NotificationUserInputData;

    /// Standard Windows `INotificationActivationCallback` (`{53E31837-6600-4A81-9395-75CFFE746F94}`).
    #[windows::core::interface("53e31837-6600-4a81-9395-75cffe746f94")]
    pub unsafe trait INotificationActivationCallback: windows::core::IUnknown {
        fn Activate(
            &self,
            app_user_model_id: PCWSTR,
            invoked_args: PCWSTR,
            data: *const NotificationUserInputData,
            count: u32,
        ) -> HRESULT;
    }

    #[inline]
    pub unsafe fn call_activate(
        callback: &INotificationActivationCallback,
        app_user_model_id: PCWSTR,
        invoked_args: PCWSTR,
        data: *const NotificationUserInputData,
        count: u32,
    ) -> HRESULT {
        unsafe { callback.Activate(app_user_model_id, invoked_args, data, count) }
    }
}

use activation_com_iface::{INotificationActivationCallback, call_activate};

/// Pure-Rust input describing a notification click activation request.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ActivationTarget {
    pub aumid: String,
    pub launch: String,
    pub activation_type: String,
    pub inputs: Vec<(String, String)>,
}

impl ActivationTarget {
    /// Builds an [`ActivationTarget`] from a [`WpnNotification`].
    pub fn from_notification(notification: &WpnNotification) -> Self {
        Self {
            aumid: notification.aumid.clone(),
            launch: notification.launch.clone(),
            activation_type: notification.activation_type.clone(),
            inputs: Vec::new(),
        }
    }
}

/// Pure-Rust activation branch selected by [`select_activation_plan`] (Design D7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActivationPlan {
    /// Launch protocol URI via `ShellExecuteW("open", uri)` on a dedicated STA thread.
    ProtocolUri { uri: String },
    /// Invoke `INotificationActivationCallback::Activate` on MTA with the app's `NotificationGUID`.
    ComCallback {
        clsid: String,
        aumid: String,
        args: String,
        inputs: Vec<(String, String)>,
    },
    /// Fallback: bring an existing window of `aumid` to the foreground on STA.
    FocusExistingWindow { aumid: String },
}

/// Returns `true` when `launch` begins with an explicit protocol prefix (`http://`, `https://`,
/// `ms-`) per Design D7.
pub fn is_protocol_launch_prefix(launch: &str) -> bool {
    let lower = launch.trim().to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("ms-")
}

/// Parses a standard Windows GUID string (`{xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx}` or bare
/// hyphenated form) into a [`GUID`].
pub(crate) fn parse_guid_str(s: &str) -> Option<GUID> {
    let trimmed = s.trim().trim_start_matches('{').trim_end_matches('}');
    let parts: Vec<&str> = trimmed.split('-').collect();
    if parts.len() != 5 {
        return None;
    }
    if parts[0].len() != 8
        || parts[1].len() != 4
        || parts[2].len() != 4
        || parts[3].len() != 4
        || parts[4].len() != 12
    {
        return None;
    }
    let a = u32::from_str_radix(parts[0], 16).ok()?;
    let b = u16::from_str_radix(parts[1], 16).ok()?;
    let c = u16::from_str_radix(parts[2], 16).ok()?;
    let d = u16::from_str_radix(parts[3], 16).ok()?;
    let e = u64::from_str_radix(parts[4], 16).ok()?;
    let bytes = [
        (d >> 8) as u8,
        d as u8,
        (e >> 40) as u8,
        (e >> 32) as u8,
        (e >> 24) as u8,
        (e >> 16) as u8,
        (e >> 8) as u8,
        e as u8,
    ];
    Some(GUID::from_values(a, b, c, bytes))
}

/// Pure-logic branch selector implementing Design D7 routing rules.
pub fn select_activation_plan(
    target: &ActivationTarget,
    notification_guid: Option<&str>,
) -> ActivationPlan {
    let aumid = target.aumid.trim();
    let launch = target.launch.trim();
    let act_ty = target.activation_type.trim();

    // Branch 1: Explicit `protocol` activationType or `http://` / `https://` / `ms-` launch URI.
    if !launch.is_empty()
        && (act_ty.eq_ignore_ascii_case("protocol") || is_protocol_launch_prefix(launch))
    {
        return ActivationPlan::ProtocolUri {
            uri: launch.to_string(),
        };
    }

    // Branch 2: `foreground` / `background` (or default omitted activationType) with valid COM
    // `NotificationGUID`.
    let is_com_activation_type = act_ty.is_empty()
        || act_ty.eq_ignore_ascii_case("foreground")
        || act_ty.eq_ignore_ascii_case("background");
    if is_com_activation_type
        && !aumid.is_empty()
        && let Some(raw_guid) = notification_guid.map(str::trim).filter(|g| !g.is_empty())
        && parse_guid_str(raw_guid).is_some()
    {
        return ActivationPlan::ComCallback {
            clsid: raw_guid.to_string(),
            aumid: aumid.to_string(),
            args: launch.to_string(),
            inputs: target.inputs.clone(),
        };
    }

    // Branch 3: Fallback to focusing an existing window belonging to `aumid`.
    ActivationPlan::FocusExistingWindow {
        aumid: aumid.to_string(),
    }
}

/// Reads `NotificationGUID` for `aumid` from `HKCU\Software\Classes\AppUserModelId\<AUMID>`
/// (falling back read-only to `HKLM\Software\Classes\AppUserModelId\<AUMID>`) via `windows-registry`.
pub fn lookup_notification_guid(aumid: &str) -> Option<String> {
    let clean = aumid.trim();
    if clean.is_empty() {
        return None;
    }
    let subkey = format!(r"Software\Classes\AppUserModelId\{clean}");
    for root in [CURRENT_USER, LOCAL_MACHINE] {
        if let Ok(key) = root.open(&subkey)
            && let Ok(val) = key.get_string("NotificationGUID")
        {
            let trimmed = val.trim();
            if !trimmed.is_empty() && parse_guid_str(trimmed).is_some() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn spawn_sta_worker(
    name: &'static str,
    task: impl FnOnce() -> Result<(), String> + Send + 'static,
    on_done: impl FnOnce(Result<(), String>) + Send + 'static,
) {
    let spawn_res = thread::Builder::new().name(name.into()).spawn(move || {
        let _sta = ComGuard::init_sta();
        let outcome = task();
        on_done(outcome);
    });
    if let Err(err) = spawn_res {
        shell_win32::log_warn(format!("wpn::activate failed to spawn {name}: {err}"));
    }
}

fn shell_execute_open_on_sta(uri: &str) -> Result<(), String> {
    let trimmed = uri.trim();
    if trimmed.is_empty() {
        return Err("empty protocol URI".to_string());
    }
    let wide_uri = HSTRING::from(trimmed);
    let hinst = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &wide_uri,
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if (hinst.0 as isize) <= 32 {
        return Err(format!(
            "ShellExecuteW(open, {trimmed}) failed with code {}",
            hinst.0 as isize
        ));
    }
    Ok(())
}

fn invoke_com_callback_on_mta(
    clsid_str: &str,
    aumid: &str,
    args: &str,
    inputs: &[(String, String)],
) -> Result<(), String> {
    let clsid = parse_guid_str(clsid_str)
        .ok_or_else(|| format!("invalid NotificationGUID: {clsid_str}"))?;
    let callback: INotificationActivationCallback =
        unsafe { CoCreateInstance(&clsid, None, CLSCTX_LOCAL_SERVER) }
            .map_err(|e| format!("CoCreateInstance({clsid_str}) failed: {e}"))?;

    let aumid_w: Vec<u16> = aumid.encode_utf16().chain(std::iter::once(0)).collect();
    let args_w: Vec<u16> = args.encode_utf16().chain(std::iter::once(0)).collect();
    let key_bufs: Vec<Vec<u16>> = inputs
        .iter()
        .map(|(k, _)| k.encode_utf16().chain(std::iter::once(0)).collect())
        .collect();
    let val_bufs: Vec<Vec<u16>> = inputs
        .iter()
        .map(|(_, v)| v.encode_utf16().chain(std::iter::once(0)).collect())
        .collect();
    let data: Vec<NotificationUserInputData> = key_bufs
        .iter()
        .zip(val_bufs.iter())
        .map(|(k, v)| NotificationUserInputData {
            key: k.as_ptr(),
            value: v.as_ptr(),
        })
        .collect();

    let hr = unsafe {
        call_activate(
            &callback,
            PCWSTR(aumid_w.as_ptr()),
            PCWSTR(args_w.as_ptr()),
            if data.is_empty() {
                ptr::null()
            } else {
                data.as_ptr()
            },
            data.len() as u32,
        )
    };
    if hr.is_err() {
        return Err(format!(
            "INotificationActivationCallback::Activate failed: 0x{:08x}",
            hr.0 as u32
        ));
    }
    Ok(())
}

/// Pure-logic window matcher selecting the best already-running window HWND for `aumid`.
pub(crate) fn find_matching_window_hwnd(
    aumid: &str,
    windows: &[RunningWindowInfo],
) -> Option<isize> {
    let norm_aumid = aumid.trim().to_ascii_lowercase();
    if norm_aumid.is_empty() {
        return None;
    }
    let pkg_prefix = norm_aumid
        .split_once('!')
        .map(|(p, _)| p)
        .filter(|p| !p.is_empty());
    let friendly = friendly_app_name_from_primary_id(&norm_aumid).to_ascii_lowercase();

    // Pass 1: exact `window_aumid` / `process_aumid` / `app_id` match.
    if let Some(w) = windows.iter().find(|w| {
        w.window_aumid
            .as_deref()
            .is_some_and(|a| a.trim().eq_ignore_ascii_case(&norm_aumid))
            || w.process_aumid
                .as_deref()
                .is_some_and(|a| a.trim().eq_ignore_ascii_case(&norm_aumid))
            || w.app_id.trim().eq_ignore_ascii_case(&norm_aumid)
    }) {
        return Some(w.hwnd);
    }
    // Pass 2: packaged family prefix match.
    if let Some(pkg) = pkg_prefix
        && let Some(w) = windows.iter().find(|w| {
            w.window_aumid
                .as_deref()
                .is_some_and(|a| a.trim().to_ascii_lowercase().starts_with(pkg))
                || w.process_aumid
                    .as_deref()
                    .is_some_and(|a| a.trim().to_ascii_lowercase().starts_with(pkg))
                || w.app_id.trim().to_ascii_lowercase().starts_with(pkg)
        })
    {
        return Some(w.hwnd);
    }
    // Pass 3: executable stem, `app_name`, or `app_id` substring match.
    if !friendly.is_empty() {
        if let Some(w) = windows.iter().find(|w| {
            w.app_name.trim().eq_ignore_ascii_case(&friendly)
                || w.exe_path
                    .as_deref()
                    .and_then(|p| p.file_stem())
                    .and_then(|s| s.to_str())
                    .is_some_and(|stem| stem.eq_ignore_ascii_case(&friendly))
        }) {
            return Some(w.hwnd);
        }
        if let Some(w) = windows
            .iter()
            .find(|w| w.app_id.trim().to_ascii_lowercase().contains(&friendly))
        {
            return Some(w.hwnd);
        }
    }
    None
}

fn focus_existing_window_on_sta(aumid: &str) -> Result<(), String> {
    let windows = enumerate_taskbar_windows();
    let Some(hwnd) = find_matching_window_hwnd(aumid, &windows) else {
        return Err(format!("no running window found for AUMID `{aumid}`"));
    };
    focus_specific_hwnd(hwnd).map_err(|e| format!("focus_specific_hwnd({hwnd:#x}) failed: {e}"))
}

/// Dispatches a notification activation asynchronously onto the thread apartment required by
/// Design D7 (`protocol` / window focus -> dedicated STA worker; COM callback -> MTA pool with
/// automatic STA window-focus fallback on COM error).
pub fn activate_notification_async_with_callback(
    target: ActivationTarget,
    on_done: impl FnOnce(Result<(), String>) + Send + 'static,
) {
    let guid = lookup_notification_guid(&target.aumid);
    let plan = select_activation_plan(&target, guid.as_deref());
    match plan {
        ActivationPlan::ProtocolUri { uri } => {
            spawn_sta_worker(
                "wpn-activate-protocol-sta",
                move || shell_execute_open_on_sta(&uri),
                on_done,
            );
        }
        ActivationPlan::ComCallback {
            clsid,
            aumid,
            args,
            inputs,
        } => {
            submit_mta(move || {
                match invoke_com_callback_on_mta(&clsid, &aumid, &args, &inputs) {
                    Ok(()) => on_done(Ok(())),
                    Err(err) => {
                        shell_win32::log_warn(format!(
                            "wpn::activate COM callback failed for `{aumid}` ({err}); falling back to existing window on STA"
                        ));
                        spawn_sta_worker(
                            "wpn-activate-fallback-sta",
                            move || focus_existing_window_on_sta(&aumid),
                            on_done,
                        );
                    }
                }
            });
        }
        ActivationPlan::FocusExistingWindow { aumid } => {
            spawn_sta_worker(
                "wpn-activate-focus-sta",
                move || focus_existing_window_on_sta(&aumid),
                on_done,
            );
        }
    }
}

/// Fire-and-forget convenience wrapper around [`activate_notification_async_with_callback`].
pub fn activate_notification_async(target: ActivationTarget) {
    activate_notification_async_with_callback(target, |res| {
        if let Err(err) = res {
            shell_win32::log_warn(format!("wpn::activate failed: {err}"));
        }
    });
}

#[cfg(test)]
mod tests {
    use std::mem::size_of;
    use std::path::PathBuf;

    use windows::core::Interface;

    use super::activation_com_iface::INotificationActivationCallback_Vtbl;
    use super::*;

    #[test]
    fn com_activation_interface_iid_and_vtable_match_windows_sdk() {
        assert_eq!(
            INotificationActivationCallback::IID,
            GUID::from_u128(0x53E3_1837_6600_4A81_9395_75CF_FE74_6F94)
        );
        // 3 IUnknown + 1 Activate = 4 slots.
        assert_eq!(
            size_of::<INotificationActivationCallback_Vtbl>(),
            4 * size_of::<usize>()
        );
    }

    #[test]
    fn select_activation_plan_covers_all_design_d7_branches() {
        let valid_guid = "{D056E66E-1234-4567-89AB-CDEF01234567}";

        // 1. Explicit protocol activationType -> ProtocolUri (STA ShellExecuteW).
        let plan = select_activation_plan(
            &ActivationTarget {
                aumid: "QQ".into(),
                launch: "ntqq-notification://open?id=1".into(),
                activation_type: "protocol".into(),
                inputs: vec![],
            },
            Some(valid_guid),
        );
        assert_eq!(
            plan,
            ActivationPlan::ProtocolUri {
                uri: "ntqq-notification://open?id=1".into(),
            }
        );

        // 2. http:// / https:// / ms- launch prefix routes to ProtocolUri even when activationType is foreground/empty.
        for uri in [
            "http://localhost:3000/inbox",
            "https://github.com/notifications",
            "ms-settings:notifications",
            "MS-STORE://pdp",
        ] {
            let p = select_activation_plan(
                &ActivationTarget {
                    aumid: "Edge".into(),
                    launch: uri.into(),
                    activation_type: "foreground".into(),
                    inputs: vec![],
                },
                Some(valid_guid),
            );
            assert_eq!(p, ActivationPlan::ProtocolUri { uri: uri.into() });
        }

        // 3. Protocol with empty launch falls back cleanly to FocusExistingWindow.
        let empty_proto = select_activation_plan(
            &ActivationTarget {
                aumid: "com.example.App".into(),
                launch: "   ".into(),
                activation_type: "protocol".into(),
                inputs: vec![],
            },
            Some(valid_guid),
        );
        assert_eq!(
            empty_proto,
            ActivationPlan::FocusExistingWindow {
                aumid: "com.example.App".into(),
            }
        );

        // 4. Foreground with valid NotificationGUID -> ComCallback (MTA).
        let fg = select_activation_plan(
            &ActivationTarget {
                aumid: "com.bytedance.douyin".into(),
                launch: "action=open_dm&uid=7".into(),
                activation_type: "foreground".into(),
                inputs: vec![("reply".into(), "ok".into())],
            },
            Some(valid_guid),
        );
        assert_eq!(
            fg,
            ActivationPlan::ComCallback {
                clsid: valid_guid.into(),
                aumid: "com.bytedance.douyin".into(),
                args: "action=open_dm&uid=7".into(),
                inputs: vec![("reply".into(), "ok".into())],
            }
        );

        // 5. Background with valid NotificationGUID -> ComCallback (MTA).
        let bg = select_activation_plan(
            &ActivationTarget {
                aumid: "com.example.Sync".into(),
                launch: "sync=now".into(),
                activation_type: "background".into(),
                inputs: vec![],
            },
            Some("D056E66E-1234-4567-89AB-CDEF01234567"),
        );
        assert_eq!(
            bg,
            ActivationPlan::ComCallback {
                clsid: "D056E66E-1234-4567-89AB-CDEF01234567".into(),
                aumid: "com.example.Sync".into(),
                args: "sync=now".into(),
                inputs: vec![],
            }
        );

        // 6. Foreground without NotificationGUID (or malformed GUID) -> FocusExistingWindow (STA).
        for bad_guid in [None, Some(""), Some("not-a-guid")] {
            let fallback = select_activation_plan(
                &ActivationTarget {
                    aumid: "com.tinyspeck.slackdesktop".into(),
                    launch: "channel=general".into(),
                    activation_type: "foreground".into(),
                    inputs: vec![],
                },
                bad_guid,
            );
            assert_eq!(
                fallback,
                ActivationPlan::FocusExistingWindow {
                    aumid: "com.tinyspeck.slackdesktop".into(),
                }
            );
        }
    }

    #[test]
    fn guid_parser_and_existing_window_matcher_behave_accurately() {
        assert!(parse_guid_str("{53E31837-6600-4A81-9395-75CFFE746F94}").is_some());
        assert!(parse_guid_str("53E31837-6600-4A81-9395-75CFFE746F94").is_some());
        assert!(parse_guid_str("53E31837-6600-4A81").is_none());
        assert!(parse_guid_str("{ZZZZZZZZ-6600-4A81-9395-75CFFE746F94}").is_none());

        let windows = vec![
            RunningWindowInfo {
                hwnd: 0x1001,
                app_id: r"c:\program files\tencent\wechat\wechat.exe".into(),
                window_aumid: None,
                process_aumid: None,
                title: "WeChat".into(),
                app_name: "WeChat".into(),
                exe_path: Some(PathBuf::from(r"C:\Program Files\Tencent\WeChat\WeChat.exe")),
                profile_directory: None,
                is_minimized: false,
            },
            RunningWindowInfo {
                hwnd: 0x2002,
                app_id: "Microsoft.WindowsTerminal_8wekyb3d8bbwe!App".into(),
                window_aumid: Some("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App".into()),
                process_aumid: Some("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App".into()),
                title: "Windows Terminal".into(),
                app_name: "Windows Terminal".into(),
                exe_path: Some(PathBuf::from(r"C:\Windows\System32\WindowsTerminal.exe")),
                profile_directory: None,
                is_minimized: false,
            },
        ];

        assert_eq!(
            find_matching_window_hwnd("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App", &windows),
            Some(0x2002)
        );
        assert_eq!(
            find_matching_window_hwnd(
                "Microsoft.WindowsTerminal_8wekyb3d8bbwe!SecondaryEntry",
                &windows
            ),
            Some(0x2002)
        );
        assert_eq!(
            find_matching_window_hwnd("WeChat", &windows),
            Some(0x1001)
        );
        assert_eq!(find_matching_window_hwnd("UnknownApp", &windows), None);
    }
}

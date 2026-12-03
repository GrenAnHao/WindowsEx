use std::collections::{HashMap, HashSet};
use std::fmt;
use std::mem::size_of;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;
use windows::Win32::Foundation::{HGLOBAL, HWND};
use windows::Win32::Globalization::GetUserDefaultUILanguage;
use windows::Win32::Graphics::Imaging::{CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_WICPixelFormat32bppBGRA, IWICBitmapFrameEncode, IWICImagingFactory, IWICPalette, IWICStream, WICBitmapDitherTypeNone, WICBitmapEncoderNoCache, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand};
use windows::Win32::System::Com::StructuredStorage::{CreateStreamOnHGlobal, GetHGlobalFromStream, IPropertyBag2};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::UI::Shell::{KF_FLAG_DEFAULT, SEE_MASK_DEFAULT, SHELLEXECUTEINFOW, SHGetKnownFolderPath, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, FindWindowW, GetWindowThreadProcessId, HWND_MESSAGE, IsWindow, IsWindowVisible, SW_SHOWNORMAL, WM_APP, WM_USER};
use windows::core::{GUID, HSTRING, PCWSTR, w};
use windows_registry::CURRENT_USER;
use crate::explorer_guard::find_explorer_primary_tray_hwnd;
use crate::icons::{IconRgba, bgra_to_premultiplied_rgba};
use crate::raii::OwnedCoTaskMemPwstr;
use crate::window_tracker::{ScreenRectPx, normalize_path_key};
use crate::{ComGuard, Result, ShellWin32Error};

use super::core::compute_tray_frame_hash;
use super::enumerate::reg_read_dword;
use super::layout_store::TrayStableKey;
use super::state::{format_guid, make_tray_id};

// ---------------------------------------------------------------------------
// COM GUIDs & Constants
// ---------------------------------------------------------------------------

/// `CLSID_TrayNotify` (`{25DEAD04-1EAC-4911-9E3A-AD0A4AB560FD}`).
pub const CLSID_TRAY_NOTIFY: GUID = GUID::from_u128(0x25DEAD04_1EAC_4911_9E3A_AD0A4AB560FD);

/// Windows 8/10/11 64-bit `ITrayNotify` (`{D133CE13-3537-48BA-93A7-AFCD5D2053B4}`).
pub const IID_ITRAY_NOTIFY_WIN8PLUS: GUID = GUID::from_u128(0xD133CE13_3537_48BA_93A7_AFCD5D2053B4);

/// `INotificationCb` (`{D782CCBA-AFB0-43F1-94DB-FDA3779EACCB}`).
pub const IID_INOTIFICATION_CB: GUID = GUID::from_u128(0xD782CCBA_AFB0_43F1_94DB_FDA3779EACCB);

/// Legacy `ITrayNotify` (`{FB852B2C-6BAD-4605-9551-F15F87830935}`).
pub const IID_ITRAY_NOTIFY_LEGACY: GUID = GUID::from_u128(0xFB852B2C_6BAD_4605_9551_F15F87830935);

pub(super) const IID_IUNKNOWN: GUID = GUID::from_u128(0x00000000_0000_0000_C000_000000000046);

pub(super) const TRAY_REFRESH_TIMER_ID: usize = 0x7001;
pub(super) const TRAY_LIVENESS_SETTLE_TIMER_ID: usize = 0x7002;
/// Fast incremental System Tray sampling cadence (`120 ms`, ~8.3 Hz): walks the three
/// `ToolbarWindow32` containers with a persistent `explorer.exe` handle and `0` GDI allocations
/// when `(raw_hicon, i_bitmap, dw_state)` are unchanged, capturing real-time unread message blinks
/// (WeChat / QQ / Feishu) while preserving `0 fps` idle when nothing changes.
pub const TRAY_POLL_INTERVAL_MS: u32 = 120;
/// Decoupled slow liveness sweep cadence (`1.5 s`) for heavier Tier-1 `NotifyIconSettings`,
/// `CreateToolhelp32Snapshot`, Explorer rect sync, and UIA checks so the `120 ms` fast loop stays
/// strictly lightweight (`< 0.3 ms` warm handle walk, `0` GDI allocs when idle).
pub(super) const TRAY_HEAVY_LIVENESS_INTERVAL_MS: u64 = 1500;
pub(super) const EXPLORER_SYNC_PROBE_STRIDE: u32 = 3;
pub(super) const EXPLORER_UIA_ONLY_PROBE_STRIDE: u32 = 5;
pub(super) const PROXY_EXPLORER_MISSING_PRUNE_THRESHOLD: u8 = 2;
pub(super) const TRAY_LIVENESS_SETTLE_MS: u32 = 160;
pub(super) const WM_TRAY_FORCE_REFRESH: u32 = WM_USER + 0x310;
pub(super) const WM_TRAY_CHECK_LIVENESS: u32 = WM_USER + 0x312;
pub(super) const WM_TRAY_SET_PROXY_ACTIVE: u32 = WM_USER + 0x311;
/// Posted by the `Shell_TrayWnd` proxy thread to the tracker thread when proxy `WM_COPYDATA`
/// events were queued because `TrayState` was busy (never blocking `Shell_NotifyIconW` callers).
pub(super) const WM_TRAY_DRAIN_PROXY: u32 = WM_USER + 0x313;
/// Posted when the user drags/reorders icons inside the MenuBar so `TrayState` absorbs the new
/// zone & order immediately before any in-flight `NIM_MODIFY` or registry write settles.
pub(super) const WM_TRAY_APPLY_LOCAL_LAYOUT: u32 = WM_USER + 0x314;
/// Posted lock-free when the user clicks (left/right/double) a tray icon so its automatic
/// `is_blinking` state clears immediately without blocking the UI thread.
pub(super) const WM_TRAY_CLEAR_BLINKING: u32 = WM_USER + 0x315;
/// Posted by [`TrayTapClient`](super::tap_client::TrayTapClient) when read-only tap events
/// arrived on the NamedPipe and are ready to merge into `TrayState` on the tracker STA thread.
pub(super) const WM_TRAY_DRAIN_TAP: u32 = WM_USER + 0x316;
/// Relaxed fast-tick interval (`1000 ms`) while `tray_tap.dll` is actively pushing real-time
/// `Shell_NotifyIconW` updates (still advances Ghost Hold & blink idle timers without 8.3 Hz scans).
pub(super) const TRAY_TAP_ACTIVE_FAST_POLL_MS: u32 = 1_000;
/// Relaxed heavy `NotifyIconSettings` liveness sweep cadence (`10 s`) while `tray_tap.dll` is
/// active (`RegNotifyChangeKeyValue` still triggers immediate event-driven refreshes).
pub(super) const TRAY_TAP_ACTIVE_HEAVY_LIVENESS_MS: u64 = 10_000;

/// Balloon notification event observed from `Shell_NotifyIconW` (`NIF_INFO`).
///
/// An empty `body` signals an explicit balloon withdrawal (`szInfo == ""`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellTrayBalloonEvent {
    pub owner_hwnd: isize,
    pub uid: u32,
    pub callback_message: u32,
    pub protocol_version: u32,
    pub exe_name: String,
    pub title: String,
    pub body: String,
    pub info_flags: u32,
    /// Optional straight-alpha RGBA8888 icon (`(width, height, pixels)`).
    pub icon_rgba: Option<(u32, u32, Vec<u8>)>,
}

/// Callback invoked when `TrayTracker` observes a `NIF_INFO` balloon notification or withdrawal.
pub type TrayBalloonCallback = Arc<dyn Fn(ShellTrayBalloonEvent) + Send + Sync>;

/// 64-bit pixel hash sentinel representing an intentional transparent blink-off or ghost-held
/// blank frame (`0` never collides with any visible frame hash).
pub const BLANK_FRAME_HASH: u64 = 0;

/// Minimum premultiplied pixel alpha (`> 4`) required for a decoded tray `HICON` to classify as
/// [`TrayIconFrame::Visible`]; `alpha <= 4` across all pixels classifies as
/// [`TrayIconFrame::IntentionalBlank`].
pub const TRAY_ICON_VISIBLE_ALPHA_THRESHOLD: u8 = 4;

/// In-place Ghost Hold duration (`1200 ms`) for a previously visible tray slot undergoing
/// `NIS_HIDDEN` / `hIcon == NULL` / transient absence during blinking or shutdown.
pub const TRAY_GHOST_HOLD_MS: u64 = 1_200;

/// Active-blink periodic re-decode interval (`360 ms`) while `slot.is_blinking == true` to catch
/// rare in-place shared-`HICON` bitmap mutations even if `(raw_hicon, i_bitmap, dw_state)` match.
pub const TRAY_BLINK_RECHECK_MS: u64 = 360;

/// Sliding window (`1600 ms`) requiring `>= 2` `frame_hash` transitions to set `is_blinking = true`.
pub const TRAY_BLINK_WINDOW_MS: u64 = 1_600;

/// Idle duration (`2200 ms`) without any `frame_hash` transition before clearing `is_blinking`.
pub const TRAY_BLINK_IDLE_CLEAR_MS: u64 = 2_200;
pub(super) const WM_TRAY_POPUP_OUTSIDE_CLICK: u32 = WM_APP + 0x341;
pub(super) const WM_TRAY_POPUP_ESCAPE: u32 = WM_APP + 0x342;
pub(super) const WM_TRAY_POPUP_WINEVENT: u32 = WM_APP + 0x343;
pub(super) const DEFAULT_TRAY_CALLBACK_MSG: u32 = WM_USER + 1; // 0x0401
/// `NOTIFYICON_VERSION` (Shell v5 / version 3) threshold for `NIN_SELECT`.
pub const NOTIFYICON_VERSION_3: u32 = 3;
/// Shell v6+ (`NOTIFYICON_VERSION_4`) tray hover flyout open notification (`NIN_POPUPOPEN`).
pub const NIN_POPUPOPEN: u32 = WM_USER + 6; // 0x0406
/// Shell v6+ (`NOTIFYICON_VERSION_4`) tray hover flyout close notification (`NIN_POPUPCLOSE`).
pub const NIN_POPUPCLOSE: u32 = WM_USER + 7; // 0x0407
/// `tray-icon` crate / Tauri / `tao` (`Clash Verge`, etc.) tray callback message (`0x07E9`).
pub const TAO_TRAY_CALLBACK_MSG: u32 = WM_USER + 1001;
/// Chromium & modern Electron (`Chrome_StatusTrayWindow` / `Electron_NotifyIconHostWindow`) tray callback (`WM_APP + 1 = 0x8001`).
pub const CHROMIUM_TRAY_CALLBACK_MSG: u32 = WM_APP + 1;
/// Legacy Electron (`Electron_SystemTrayWindow`) tray callback message (`0x0402`).
pub const ELECTRON_TRAY_CALLBACK_MSG: u32 = WM_USER + 2;
/// Qt 5 / Qt 6 `QWindowsSystemTrayIcon` (`MYWM_NOTIFYICON`) tray callback message (`WM_APP + 101 = 0x8065`).
pub const QT_TRAY_CALLBACK_MSG: u32 = WM_APP + 101;
/// Sciter (`SciterTrayCallback`, e.g. `ToDesk`) tray callback message (`0x0FC6`).
pub const SCITER_TRAY_CALLBACK_MSG: u32 = 0x0FC6;
/// OpenJDK / JetBrains AWT (`SunAwtToolkit` / `SunAwtTrayIcon`) tray callback message (`0x0B33`).
pub const AWT_TRAY_CALLBACK_MSG: u32 = WM_USER + 0x733;
/// .NET Windows Forms `NotifyIcon` (`WM_TRAYMOUSEMESSAGE`) callback message (`0x0800`).
pub const WINFORMS_TRAY_CALLBACK_MSG: u32 = WM_USER + 1024;
pub(super) const SHELL_TRAY_DATA_SIGNATURE: u32 = 0x3475_3423;
pub(super) const COPYDATA_APPBAR: usize = 0;
pub(super) const COPYDATA_TRAY_NOTIFY: usize = 1;
pub(super) const COPYDATA_TRAY_GET_RECT: usize = 3;
pub(super) const NIF_MESSAGE_FLAG: u32 = 0x0000_0001;
pub(super) const NIF_ICON_FLAG: u32 = 0x0000_0002;
pub(super) const NIF_TIP_FLAG: u32 = 0x0000_0004;
pub(super) const NIF_STATE_FLAG: u32 = 0x0000_0008;
pub(super) const NIF_GUID_FLAG: u32 = 0x0000_0020;
/// `TRAYDATA.dw_state` bit (`NIS_HIDDEN`, offset `16..20`) set only when the owning application
/// itself calls `Shell_NotifyIconW(NIM_MODIFY)` with `NIS_HIDDEN` — the single authoritative
/// "app hid its own icon" signal.
pub const NIS_HIDDEN_FLAG: u32 = 0x0000_0001;
pub(super) const MAX_TOOLBAR_BUTTONS: usize = 256;
pub(super) const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
pub(super) const TRAY_HOVER_THROTTLE_MS: u64 = 35;
pub(super) const SELF_REGISTRY_WRITE_DEBOUNCE_MS: u64 = 250;

/// Explorer-hosted Bluetooth system tray icon GUID (`bthprops.cpl`).
pub(super) const EXPLORER_BLUETOOTH_TRAY_GUID: &str = "6da68f06-00f1-4e6e-8158-7f1ffd4f9db9";
/// Explorer-hosted Safely Remove Hardware (`hotplug.dll`) system tray icon GUID.
pub(super) const EXPLORER_SAFELY_REMOVE_HARDWARE_GUID: &str = "7820ae78-23e3-4229-82c1-e41cb67d5b9c";

pub(super) static LAST_SELF_REGISTRY_WRITE_MS: AtomicU64 = AtomicU64::new(0);
static SELF_WRITE_EPOCH: OnceLock<Instant> = OnceLock::new();
/// Monotonic ms (see `monotonic_ms_now`) of our last synthetic `TaskbarCreated` broadcast, used to
/// classify proxy `NIM_DELETE` bursts as transient re-registration cycles instead of real deletions.
static LAST_TASKBAR_CREATED_BROADCAST_MS: AtomicU64 = AtomicU64::new(0);
/// Apps answering `TaskbarCreated` with `NIM_DELETE` + `NIM_ADD` (火绒 `HipsTray` / `PopBlock`,
/// Realtek `RAVCpl64`, 汽水音乐 `SodaMusic` ...) re-add within a few hundred ms; a `NIM_DELETE` that
/// lands inside this window right after our broadcast is treated as a re-registration cycle.
/// Generous on purpose: right after startup the machine is busy (wgpu init, registry / UIA scans)
/// and Electron / Qt applications (汽水音乐, Antigravity, Clash Verge, 火绒) easily need several
/// seconds to answer the broadcast. Every icon whose `NIM_DELETE` slipped past the former
/// `2.5 s` window was evicted + tombstoned as a real deletion and stayed lost until the
/// application restarted. An icon genuinely deleted within the window merely lingers as a
/// registry row while its process lives — the far lesser evil.
const TASKBAR_CREATED_REREG_GRACE_MS: u64 = 10_000;
/// Cadence of the proxy Z-order watchdog (`FindWindowW(L"Shell_TrayWnd")` must resolve to our proxy
/// so no `Shell_NotifyIcon` call bypasses it while Explorer re-stacks its own hidden tray).
pub(super) const TRAY_PROXY_TOPMOST_TIMER_ID: usize = 0x7003;
pub(super) const TRAY_PROXY_TOPMOST_INTERVAL_MS: u32 = 250;

#[inline]
pub(super) fn mark_taskbar_created_broadcast_now() {
    LAST_TASKBAR_CREATED_BROADCAST_MS.store(monotonic_ms_now(), Ordering::Release);
}

/// `true` while inside the `TaskbarCreated` re-registration grace window after our last broadcast.
#[inline]
pub(super) fn within_taskbar_created_grace(now_ms: u64) -> bool {
    let last = LAST_TASKBAR_CREATED_BROADCAST_MS.load(Ordering::Acquire);
    last != 0 && now_ms.saturating_sub(last) <= TASKBAR_CREATED_REREG_GRACE_MS
}

/// `true` when Explorer's own XAML tray is actually shown (`IsWindowVisible(Shell_TrayWnd)`). While
/// our shell keeps it `SW_HIDE`-den, `Shell_NotifyIconGetRect` / UIA answer "not registered" for every
/// icon, so neither can be used as proof that an application deleted its icon.
pub fn explorer_tray_is_rendering() -> bool {
    // A native-tray borrow means WE made Explorer's taskbar visible (transparently) to drive its
    // XAML tray through UIA. That is not Explorer rendering its tray: during the borrow every
    // layout answer from Explorer is an artefact of our own doing (e.g. it reports each collapsed
    // icon at a DISTINCT position on the taskbar's top edge, which once promoted every icon
    // without an explicit `IsPromoted = 0` to the pinned zone), so nothing may be concluded from it.
    if crate::explorer_guard::is_native_tray_borrowed() {
        return false;
    }
    find_explorer_primary_tray_hwnd()
        .is_some_and(|h| unsafe { IsWindowVisible(h) }.as_bool())
}

#[inline]
pub(super) fn monotonic_ms_now() -> u64 {
    let epoch = SELF_WRITE_EPOCH.get_or_init(Instant::now);
    (epoch.elapsed().as_millis() as u64).saturating_add(1)
}

#[inline]
fn mark_self_registry_write_at(now_ms: u64) {
    LAST_SELF_REGISTRY_WRITE_MS.store(now_ms, Ordering::Release);
}

#[inline]
pub(super) fn mark_self_registry_write_now() {
    mark_self_registry_write_at(monotonic_ms_now());
}

/// Returns remaining milliseconds inside the self-write debounce window (`0` once expired).
#[inline]
pub(super) fn remaining_self_write_debounce_ms(last_write_ms: u64, now_ms: u64, window_ms: u64) -> u64 {
    if last_write_ms == 0 || now_ms < last_write_ms {
        return 0;
    }
    let elapsed = now_ms.saturating_sub(last_write_ms);
    window_ms.saturating_sub(elapsed)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ExplorerAllowlistedTrayGuid {
    Bluetooth,
    SafelyRemoveHardware,
}

#[inline]
pub(super) fn classify_explorer_allowlisted_guid(guid_opt: Option<&str>) -> Option<ExplorerAllowlistedTrayGuid> {
    let norm = normalized_guid_string(guid_opt)?;
    if norm == EXPLORER_BLUETOOTH_TRAY_GUID {
        Some(ExplorerAllowlistedTrayGuid::Bluetooth)
    } else if norm == EXPLORER_SAFELY_REMOVE_HARDWARE_GUID {
        Some(ExplorerAllowlistedTrayGuid::SafelyRemoveHardware)
    } else {
        None
    }
}

#[inline]
pub(super) fn is_chinese_ui_language() -> bool {
    let lang = unsafe { GetUserDefaultUILanguage() };
    (lang & 0x03FF) == 0x04
}

#[inline]
pub(super) fn default_tooltip_for_explorer_guid(kind: ExplorerAllowlistedTrayGuid, is_zh: bool) -> &'static str {
    match (kind, is_zh) {
        (ExplorerAllowlistedTrayGuid::Bluetooth, true) => "蓝牙",
        (ExplorerAllowlistedTrayGuid::Bluetooth, false) => "Bluetooth",
        (ExplorerAllowlistedTrayGuid::SafelyRemoveHardware, true) => "安全删除硬件",
        (ExplorerAllowlistedTrayGuid::SafelyRemoveHardware, false) => "Safely Remove Hardware",
    }
}

#[inline]
pub(super) fn explorer_allowlisted_fallback_target(
    kind: ExplorerAllowlistedTrayGuid,
) -> (&'static str, Option<&'static str>) {
    match kind {
        ExplorerAllowlistedTrayGuid::Bluetooth => ("ms-settings:bluetooth", None),
        ExplorerAllowlistedTrayGuid::SafelyRemoveHardware => (
            "rundll32.exe",
            Some("shell32.dll,Control_RunDLL hotplug.dll"),
        ),
    }
}

/// Windows defaults `HKCU\Control Panel\Bluetooth\"Notification Area Icon"` to enabled (`1`) when
/// the value is absent; only an explicit `0` disables the Bluetooth notification icon.
#[inline]
pub(super) fn is_bluetooth_notification_area_enabled_value(reg_value: Option<u32>) -> bool {
    reg_value != Some(0)
}

pub(super) fn is_bluetooth_notification_area_enabled() -> bool {
    let val = CURRENT_USER
        .open(r"Control Panel\Bluetooth")
        .ok()
        .and_then(|key| reg_read_dword(&key, "Notification Area Icon"));
    is_bluetooth_notification_area_enabled_value(val)
}

pub(super) fn find_bluetooth_notification_area_hwnd(explorer_pids: &[u32]) -> Option<HWND> {
    let check_hwnd = |h: HWND| -> Option<HWND> {
        if h.0.is_null() || !unsafe { IsWindow(Some(h)) }.as_bool() {
            return None;
        }
        if !explorer_pids.is_empty() {
            let mut pid: u32 = 0;
            unsafe {
                let _ = GetWindowThreadProcessId(h, Some(&mut pid));
            }
            if pid != 0 && !explorer_pids.contains(&pid) {
                return None;
            }
        }
        Some(h)
    };
    if let Ok(h) = unsafe { FindWindowW(w!("BluetoothNotificationAreaIconWindowClass"), PCWSTR::null()) }
        && let Some(valid) = check_hwnd(h)
    {
        return Some(valid);
    }
    if let Ok(h) = unsafe {
        FindWindowExW(
            Some(HWND_MESSAGE),
            None,
            w!("BluetoothNotificationAreaIconWindowClass"),
            PCWSTR::null(),
        )
    } && let Some(valid) = check_hwnd(h)
    {
        return Some(valid);
    }
    None
}

pub(super) fn open_explorer_allowlisted_fallback(kind: ExplorerAllowlistedTrayGuid) -> Result<()> {
    let (file, params) = explorer_allowlisted_fallback_target(kind);
    let _com = ComGuard::init_sta();
    let wide_file = HSTRING::from(file);
    let wide_params = params.map(HSTRING::from);
    let mut sei = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_DEFAULT,
        lpVerb: w!("open"),
        lpFile: PCWSTR(wide_file.as_ptr()),
        lpParameters: wide_params
            .as_ref()
            .map(|p| PCWSTR(p.as_ptr()))
            .unwrap_or(PCWSTR::null()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut sei) }
        .map_err(|e| ShellWin32Error::win32("ShellExecuteExW(explorer allowlisted fallback)", e))?;
    Ok(())
}

/// Controls whether [`TrayTracker`] registers a persistent `Shell_TrayWnd` `WM_COPYDATA` proxy
/// on startup or defers proxy window creation until explicitly requested (preserving WinUI 3
/// native taskbar flyouts such as Quick Settings and Calendar when `OnDemand` is selected).
///
/// Note: in Overlay mode (while `explorer.exe` is alive), competing for `HWND_TOPMOST` Z-order
/// does **not** intercept `Shell_NotifyIconW` (measured 0 hits from new processes, because
/// `shell32` only delivers to the shell process's tray window); the proxy is only effective when
/// no `explorer.exe`-hosted tray is present (see `replace-explorer-shell` Spike findings).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TrayProxyMode {
    #[default]
    Persistent,
    OnDemand,
}

/// Runtime identity of a live tray slot: `(normalized_owner_hwnd, u_id)`.
pub type TrayRuntimeKey = (isize, u32);

/// Public representation of a live Windows system tray (`Shell_NotifyIcon`) icon.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TrayIconEntry {
    pub id: String,
    pub hwnd: isize,
    pub uid: u32,
    pub callback_message: u32,
    pub version: u32,
    pub exe_name: String,
    pub tooltip: String,
    pub icon: Option<IconRgba>,
    pub guid: Option<String>,
    pub is_visible: bool,
    pub is_promoted: bool,
    /// Fast 64-bit pixel hash of the current frame ([`BLANK_FRAME_HASH`] `== 0` when blank/absent;
    /// guaranteed non-zero for any visible frame).
    pub frame_hash: u64,
    /// Per-slot monotonic frame revision; increments only when `frame_hash` changes.
    pub frame_revision: u64,
    /// `true` during an [`TrayIconFrame::IntentionalBlank`] blink-off frame or an active
    /// `1200 ms` In-Place Ghost Hold. UI must skip both image pixels and monogram fallback while
    /// preserving the exact fixed `22x22 DIP` slot box (`0.0 px` layout jitter).
    pub is_blank_frame: bool,
    /// `true` while automatic blink detection is active (`>= 2` hash switches within `1.6 s`),
    /// clearing after `2.2 s` idle or immediately on user left/right click.
    pub is_blinking: bool,
    /// `ToolbarWindow32` HWND (owned by `explorer.exe`) hosting this icon's button, recorded at
    /// enumeration time so a UIPI-blocked (`ERROR_ACCESS_DENIED`) click can be relayed through
    /// explorer's own Medium-IL toolbar instead of being dropped.
    pub source_toolbar_hwnd: isize,
    /// `TBBUTTON.idCommand` of this icon's button inside `source_toolbar_hwnd`.
    pub toolbar_command_id: u32,
}

/// Mouse interaction kind forwarded to a system tray icon's owning window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayClickKind {
    LeftClick,
    DoubleClick,
    RightClick,
}

/// Outcome of forwarding a tray click to the owning application.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayClickOutcome {
    Delivered,
    UipiBlocked,
    NotFound,
}

/// Live physical-pixel MenuBar screen bounds for tray icons and the collapse/expand chevron,
/// returned to apps that invoke `Shell_NotifyIconGetRect` (`WM_COPYDATA`, `dwData == 3`).
#[derive(Debug, Clone, Default)]
pub struct TrayScreenRectMap {
    pub items: HashMap<String, ScreenRectPx>,
    pub chevron: Option<ScreenRectPx>,
}

/// A single Win32 notification message packed for `PostMessageW` to a tray icon owner HWND.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrayPackedMessage {
    pub message: u32,
    pub wparam: usize,
    pub lparam: isize,
}

/// Win32 `TBSTATE_HIDDEN` (`0x08`) toolbar button state flag. On Windows 11 22H2+ XAML tray hosts and
/// whenever `Shell_TrayWnd` is `SW_HIDE`-den, `explorer.exe` flags many perfectly live promoted /
/// overflow buttons with this bit, so it is **not** a drop criterion on its own; see
/// [`classify_toolbar_tray_button`].
pub const TBSTATE_HIDDEN_FLAG: u8 = 0x08;

/// Why a raw `ToolbarWindow32` button was excluded from the live System Tray list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrayFilterReason {
    /// `TRAYDATA.dw_state & NIS_HIDDEN != 0` — the application explicitly hid its own icon.
    NisHidden,
    /// `hIcon == 0 && (fsState & TBSTATE_HIDDEN)` — empty placeholder slot.
    EmptyPlaceholderSlot,
    /// `TRAYDATA.hwnd == 0`.
    NullOwnerHwnd,
    /// `!IsWindow(normalized_hwnd)` — owning window destroyed (zombie button).
    DeadOwnerHwnd,
    /// `explorer.exe`-owned internal placeholder (volume / network / battery / action center /
    /// IME) flagged `TBSTATE_HIDDEN`; already rendered by our native status area.
    ExplorerInternalHidden,
    /// `explorer.exe`-owned non-allowlisted chrome (no Bluetooth / Security Center identity).
    ExplorerChrome,
    /// Our own `shell-app.exe` proxy / helper windows.
    SelfShellApp,
    /// Third-party button flagged `TBSTATE_HIDDEN` in EVERY `ToolbarWindow32` container it
    /// appears in: a `NIS_HIDDEN` helper registration (WeChat / NVIDIA secondary icon) that
    /// Explorer never renders — keeping it produced duplicate tray icons.
    HiddenInAllContainers,
}

impl TrayFilterReason {
    /// Stable machine-readable slug used by `--list-tray` output and unit tests.
    #[inline]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::NisHidden => "NisHidden",
            Self::EmptyPlaceholderSlot => "EmptyPlaceholderSlot",
            Self::NullOwnerHwnd => "NullOwnerHwnd",
            Self::DeadOwnerHwnd => "DeadOwnerHwnd",
            Self::ExplorerInternalHidden => "ExplorerInternalHidden",
            Self::ExplorerChrome => "ExplorerChrome",
            Self::SelfShellApp => "SelfShellApp",
            Self::HiddenInAllContainers => "HiddenInAllContainers",
        }
    }
}

impl fmt::Display for TrayFilterReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.slug())
    }
}

/// Final disposition of one raw `ToolbarWindow32` button after visibility classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayButtonOutcome {
    /// Survived every filter; `is_promoted` is the initial `Pinned` / `Collapsible` zone.
    Kept { is_promoted: bool },
    /// Dropped for [`TrayFilterReason`].
    Filtered(TrayFilterReason),
}

/// Kind of stable identity resolved for a tray owner whose process image path is unavailable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrayIdentityKind {
    /// Full executable path via `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)` +
    /// `QueryFullProcessImageNameW`.
    ExePath,
    /// `GetClassNameW(owner_hwnd)` fallback (`"class:<WindowClass>"`) for PPL / driver-protected
    /// processes where even limited-information `OpenProcess` is denied.
    WindowClass,
    /// Neither path nor class could be resolved.
    None,
}

impl TrayIdentityKind {
    #[inline]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::ExePath => "exe",
            Self::WindowClass => "class",
            Self::None => "none",
        }
    }
}

/// Prefix used in `TrayIconEntry::exe_name` / `TrayStableKey` when only the owner window class is
/// known (e.g. `"class:HipsTrayWnd"`, stable key `"class:hipstraywnd#1"`).
pub const TRAY_CLASS_IDENTITY_PREFIX: &str = "class:";

/// Returns `true` when `identity` is a `"class:<WindowClass>"` stable identity rather than an
/// executable path.
#[inline]
pub fn is_class_identity(identity: &str) -> bool {
    identity.trim_start().starts_with(TRAY_CLASS_IDENTITY_PREFIX)
}

/// Read-only per-button diagnostic row emitted by `shell-app --list-tray`.
#[derive(Debug, Clone, PartialEq)]
pub struct TrayButtonDiag {
    pub container: TrayToolbarContainer,
    pub toolbar_hwnd: isize,
    pub button_index: usize,
    /// Raw 64-bit `TRAYDATA.hwnd` exactly as read from `explorer.exe`.
    pub raw_owner_hwnd: u64,
    /// Low-32-bit normalized owner `HWND`.
    pub owner_hwnd: isize,
    pub hwnd_valid: bool,
    pub owner_pid: u32,
    pub identity_kind: TrayIdentityKind,
    /// Executable path or `"class:<WindowClass>"` (empty when neither resolved).
    pub identity: String,
    /// Raw owner window class name (always probed; useful even when an exe path exists).
    pub class_name: String,
    pub uid: u32,
    pub callback_message: u32,
    pub version: u32,
    /// `TBBUTTON.fsState` (bit `0x08` = `TBSTATE_HIDDEN`).
    pub fs_state: u8,
    /// `TRAYDATA.dw_state` (offset `16..20`; bit `0x01` = `NIS_HIDDEN`).
    pub dw_state: u32,
    pub h_icon: isize,
    pub tooltip: String,
    pub reg_subkey: Option<String>,
    pub reg_initial_tooltip: Option<String>,
    pub reg_is_promoted: Option<bool>,
    /// Decoded icon dimensions, or `None` when every fallback stage failed.
    pub icon_size: Option<(u32, u32)>,
    /// Ratio of non-transparent pixels in the decoded icon (`0.0..=1.0`); `0.0` when undecodable.
    pub icon_opaque_ratio: f32,
    pub outcome: TrayButtonOutcome,
}

/// One `ToolbarWindow32` container discovered under `Shell_TrayWnd` / `NotifyIconOverflowWindow`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayToolbarContainerDiag {
    pub hwnd: isize,
    pub container: TrayToolbarContainer,
    /// Ancestor chain (root first) of class names leading to this toolbar.
    pub ancestry: String,
    pub button_count: usize,
    pub is_wow64_host: bool,
}

/// Cross-container `(normalized_hwnd, uID)` collision resolved by [`merge_toolbar_tray_items`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayMergeReport {
    pub owner_hwnd: isize,
    pub uid: u32,
    pub kept_container: TrayToolbarContainer,
    /// Containers whose duplicate records were folded into `kept_container`.
    pub absorbed_from: Vec<TrayToolbarContainer>,
    /// Container whose non-zero `hIcon` / decoded pixels / non-hidden state was preferred.
    pub preferred_source: Option<TrayToolbarContainer>,
}

/// Full read-only snapshot produced by [`diagnose_toolbar_tray_buttons`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrayToolbarScanDiag {
    pub explorer_pid: Option<u32>,
    pub explorer_toolbar_pid: Option<u32>,
    pub toolbars: Vec<TrayToolbarContainerDiag>,
    pub buttons: Vec<TrayButtonDiag>,
    pub merges: Vec<TrayMergeReport>,
    pub merged: Vec<MergedToolbarTrayItem>,
    pub scan_micros: u64,
}

impl TrayToolbarScanDiag {
    /// Counts buttons by final outcome: `(kept_pinned, kept_collapsible, filtered)`.
    pub fn counts(&self) -> (usize, usize, usize) {
        let mut pinned = 0;
        let mut collapsible = 0;
        let mut filtered = 0;
        for b in &self.buttons {
            match b.outcome {
                TrayButtonOutcome::Kept { is_promoted: true } => pinned += 1,
                TrayButtonOutcome::Kept { is_promoted: false } => collapsible += 1,
                TrayButtonOutcome::Filtered(_) => filtered += 1,
            }
        }
        (pinned, collapsible, filtered)
    }
}

/// Current persisted schema version for `%APPDATA%\rune-mac-shell\tray_layout.json`.
pub const TRAY_LAYOUT_SCHEMA_VERSION: u32 = 1;

/// Source container of a Windows `ToolbarWindow32` system tray button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrayToolbarContainer {
    /// Container 1: `Shell_TrayWnd` -> `TrayNotifyWnd` -> `SysPager` -> `ToolbarWindow32`
    /// (Promoted / Pinned visible tray area).
    SysPagerPromoted,
    /// Container 2: `Shell_TrayWnd` -> `TrayNotifyWnd` -> direct child `ToolbarWindow32`
    /// (System / temporary notification area sibling of `SysPager`).
    TrayNotifyDirect,
    /// Container 3: `NotifyIconOverflowWindow` -> `ToolbarWindow32` (Overflow / Hidden tray area).
    OverflowWindow,
}

impl TrayToolbarContainer {
    /// Merge priority when the same `(owner_hwnd, uID)` appears in more than one container.
    #[inline]
    pub const fn priority(self) -> u8 {
        match self {
            Self::SysPagerPromoted => 3,
            Self::TrayNotifyDirect => 2,
            Self::OverflowWindow => 1,
        }
    }

    /// Default initial pinned (`is_promoted`) assignment for newly discovered icons from this
    /// container when no registry override promotes them.
    #[inline]
    pub const fn default_is_promoted(self) -> bool {
        matches!(self, Self::SysPagerPromoted)
    }
}

/// Lightweight metadata entry read from `HKCU\Control Panel\NotifyIconSettings\*` without decoding
/// `IconSnapshot` blobs, used for initial `IsPromoted` classification, `IconGuid` enrichment, and
/// asynchronous registry writeback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotifyIconRegRecord {
    pub subkey_name: String,
    pub resolved_exe: PathBuf,
    pub uid: Option<u32>,
    pub icon_guid: Option<String>,
    pub is_promoted: bool,
    /// `InitialTooltip` REG_SZ recorded by Explorer when the icon was first registered.
    pub initial_tooltip: String,
}

/// Raw button metadata extracted from one of the three `ToolbarWindow32` containers before
/// filtering hidden/invalid entries and deduplicating by `(owner_hwnd, uid)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawToolbarTrayItem {
    pub container: TrayToolbarContainer,
    pub owner_hwnd: isize,
    pub uid: u32,
    pub callback_message: u32,
    pub version: u32,
    pub hicon: isize,
    pub tooltip: String,
    pub exe_path: String,
    pub guid: Option<String>,
    pub tb_state: u8,
    pub hwnd_valid: bool,
    pub icon: Option<IconRgba>,
    /// `ToolbarWindow32` HWND (owned by `explorer.exe`) hosting this icon's button, recorded at
    /// enumeration time so a UIPI-blocked (`ERROR_ACCESS_DENIED`) click can be relayed through
    /// explorer's own Medium-IL toolbar instead of being dropped.
    pub source_toolbar_hwnd: isize,
    /// `TBBUTTON.idCommand` of this icon's button inside `source_toolbar_hwnd`.
    pub toolbar_command_id: u32,
}

/// Deduplicated system tray item merged across all three `ToolbarWindow32` containers, preserving
/// complete callback metadata (`owner_hwnd`, `uid`, `callback_message`, `version`, `hicon`,
/// `tooltip`, `exe_path`, `guid`) and its highest-priority container source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergedToolbarTrayItem {
    pub container: TrayToolbarContainer,
    pub owner_hwnd: isize,
    pub uid: u32,
    pub callback_message: u32,
    pub version: u32,
    pub hicon: isize,
    pub tooltip: String,
    pub exe_path: String,
    pub guid: Option<String>,
    pub icon: Option<IconRgba>,
    pub is_promoted: bool,
    /// `TBBUTTON.fsState` of the preferred raw record (bit `0x08` = `TBSTATE_HIDDEN`, kept for
    /// diagnostics only — never a drop criterion).
    pub tb_state: u8,
    /// `ToolbarWindow32` HWND (owned by `explorer.exe`) hosting this icon's button, recorded at
    /// enumeration time so a UIPI-blocked (`ERROR_ACCESS_DENIED`) click can be relayed through
    /// explorer's own Medium-IL toolbar instead of being dropped.
    pub source_toolbar_hwnd: isize,
    /// `TBBUTTON.idCommand` of this icon's button inside `source_toolbar_hwnd`.
    pub toolbar_command_id: u32,
}

impl MergedToolbarTrayItem {
    /// Computes the cross-reboot [`TrayStableKey`] for this merged toolbar tray item.
    pub fn stable_key(&self) -> TrayStableKey {
        let fallback = make_tray_id(self.owner_hwnd, self.uid, self.guid.as_deref());
        TrayStableKey::from_parts(
            self.guid.as_deref(),
            &self.exe_path,
            self.uid,
            Some(&fallback),
        )
    }

    /// Converts a cloned view into a public [`TrayIconEntry`].
    pub fn to_tray_entry(&self) -> TrayIconEntry {
        self.clone().into_tray_entry()
    }

    /// Consumes this item into a public [`TrayIconEntry`] (`is_visible = true` for all surviving
    /// non-hidden buttons across all 3 containers).
    pub fn into_tray_entry(self) -> TrayIconEntry {
        let id = make_tray_id(self.owner_hwnd, self.uid, self.guid.as_deref());
        let frame_hash = compute_tray_frame_hash(self.icon.as_ref());
        let frame_revision = u64::from(frame_hash != BLANK_FRAME_HASH);
        TrayIconEntry {
            id,
            hwnd: self.owner_hwnd,
            uid: self.uid,
            callback_message: self.callback_message,
            version: self.version,
            exe_name: self.exe_path,
            tooltip: self.tooltip,
            icon: self.icon,
            guid: self.guid,
            is_visible: true,
            is_promoted: self.is_promoted,
            frame_hash,
            frame_revision,
            is_blank_frame: false,
            is_blinking: false,
            source_toolbar_hwnd: self.source_toolbar_hwnd,
            toolbar_command_id: self.toolbar_command_id,
        }
    }
}

/// Determines the initial `is_promoted` (Pinned vs Collapsible) zone for a newly discovered tray
/// icon:
/// - `true` (Pinned) if discovered in Container 1 (`SysPagerPromoted`) OR if its matching
///   `HKCU\Control Panel\NotifyIconSettings\*` entry has `IsPromoted == 1`;
/// - `false` (Collapsible) otherwise (including Container 3 `NotifyIconOverflowWindow`).
#[inline]
pub fn default_is_promoted_for_source(
    container: Option<TrayToolbarContainer>,
    registry_is_promoted: Option<bool>,
) -> bool {
    matches!(container, Some(TrayToolbarContainer::SysPagerPromoted))
        || registry_is_promoted == Some(true)
}

pub(super) fn normalized_guid_string(raw: Option<&str>) -> Option<String> {
    raw.and_then(parse_guid_str)
        .and_then(|g| format_guid(&g))
}

pub(super) fn normalized_exe_key_from_str(exe_path: &str) -> String {
    let trimmed = exe_path.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    normalize_path_key(&resolve_notify_icon_exe_path(trimmed))
}

pub(super) fn find_matching_reg_record<'a>(
    records: &'a [NotifyIconRegRecord],
    guid: Option<&str>,
    exe_path: &str,
    uid: u32,
) -> Option<&'a NotifyIconRegRecord> {
    if records.is_empty() {
        return None;
    }
    if let Some(target_guid) = normalized_guid_string(guid)
        && let Some(hit) = records
            .iter()
            .find(|r| normalized_guid_string(r.icon_guid.as_deref()).as_deref() == Some(target_guid.as_str()))
    {
        return Some(hit);
    }

    let norm_exe = normalized_exe_key_from_str(exe_path);
    if norm_exe.is_empty() {
        return None;
    }

    // 1. Exact `ExecutablePath` + `UID` match.
    if let Some(hit) = records.iter().find(|r| {
        normalize_path_key(&r.resolved_exe) == norm_exe && r.uid == Some(uid)
    }) {
        return Some(hit);
    }

    // 2. Single-icon process fallback on `ExecutablePath` (only when the registry does not record
    //    multiple distinct icon identities for this executable).
    let same_exe: Vec<&NotifyIconRegRecord> = records
        .iter()
        .filter(|r| normalize_path_key(&r.resolved_exe) == norm_exe)
        .collect();
    if same_exe.is_empty() {
        return None;
    }
    let distinct_identities: HashSet<(Option<u32>, Option<String>)> = same_exe
        .iter()
        .map(|r| (r.uid, normalized_guid_string(r.icon_guid.as_deref())))
        .collect();
    if same_exe.len() == 1 || distinct_identities.len() <= 1 {
        same_exe.into_iter().next()
    } else if uid == 0 {
        same_exe
            .iter()
            .copied()
            .find(|r| r.uid.is_none() || r.uid == Some(0))
    } else {
        None
    }
}

/// Pure 3-container merger (visibility is decided earlier by
/// `classify_toolbar_tray_button`, never here):
/// - Drops only structurally dead buttons (`owner_hwnd == 0` or `!hwnd_valid`); a `TBSTATE_HIDDEN`
///   flag on a third-party button is **not** a drop criterion (Win11 22H2+ XAML hosts flag live
///   promoted / overflow buttons hidden while `Shell_TrayWnd` is hidden);
/// - Deduplicates strictly by the **runtime** key `(normalized_owner_hwnd, uid)` — never by
///   `(exe_path, uid)`, which collides on empty paths / `"class:<Name>"` identities of elevated
///   siblings and would swallow all but one of them;
/// - When the same key appears in several containers, keeps the highest-priority container
///   (`SysPagerPromoted > TrayNotifyDirect > OverflowWindow`) and prefers the record that has
///   `h_icon != 0` and is not `TBSTATE_HIDDEN`, enriching every missing field;
/// - Enriches `guid` and initial `is_promoted` from `reg_records` (`SysPagerPromoted` or registry
///   `IsPromoted == 1` -> Pinned; `OverflowWindow` -> Collapsible).
pub fn merge_toolbar_tray_items(
    raw_items: Vec<RawToolbarTrayItem>,
    reg_records: &[NotifyIconRegRecord],
) -> Vec<MergedToolbarTrayItem> {
    merge_toolbar_tray_items_with_report(raw_items, reg_records).0
}

/// `raw` is a strictly better primary record than what has been stored so far: it carries a real
/// `hIcon` where the stored one has none, or it is not `TBSTATE_HIDDEN` where the stored one is.
#[inline]
fn raw_tray_record_is_preferred(raw: &RawToolbarTrayItem, dst: &MergedToolbarTrayItem) -> bool {
    (dst.hicon == 0 && raw.hicon != 0) || (dst.is_tb_hidden() && !raw_is_tb_hidden(raw))
}

#[inline]
fn raw_is_tb_hidden(raw: &RawToolbarTrayItem) -> bool {
    raw.tb_state & TBSTATE_HIDDEN_FLAG != 0
}

impl MergedToolbarTrayItem {
    /// `true` when the preferred raw record folded into this item carried `TBSTATE_HIDDEN`.
    #[inline]
    pub fn is_tb_hidden(&self) -> bool {
        self.tb_state & TBSTATE_HIDDEN_FLAG != 0
    }
}

/// Report-returning variant of [`merge_toolbar_tray_items`] used by `--list-tray` to prove zero
/// key collisions swallowed an icon.
pub fn merge_toolbar_tray_items_with_report(
    raw_items: Vec<RawToolbarTrayItem>,
    reg_records: &[NotifyIconRegRecord],
) -> (Vec<MergedToolbarTrayItem>, Vec<TrayMergeReport>) {
    let mut index_by_key: HashMap<(isize, u32), usize> = HashMap::new();
    let mut merged: Vec<MergedToolbarTrayItem> = Vec::new();
    let mut merges: Vec<TrayMergeReport> = Vec::new();

    for raw in raw_items {
        if raw.owner_hwnd == 0 || !raw.hwnd_valid {
            continue;
        }
        let norm_guid = normalized_guid_string(raw.guid.as_deref());
        let key = (raw.owner_hwnd, raw.uid);
        if let Some(&idx) = index_by_key.get(&key) {
            let dst = &mut merged[idx];
            let preferred = raw_tray_record_is_preferred(&raw, dst);
            if raw.container.priority() > dst.container.priority() {
                dst.container = raw.container;
            }
            if preferred || dst.callback_message == 0 {
                dst.callback_message = raw.callback_message;
            }
            if preferred || dst.version == 0 {
                dst.version = raw.version;
            }
            if preferred || dst.hicon == 0 {
                dst.hicon = raw.hicon;
            }
            if preferred || dst.tooltip.is_empty() {
                dst.tooltip = raw.tooltip.clone();
            }
            if preferred || dst.exe_path.is_empty() {
                dst.exe_path = raw.exe_path.clone();
            }
            if dst.icon.is_none() && raw.icon.is_some() {
                dst.icon = raw.icon.clone();
            }
            // Only a strictly better record (non-hidden where the stored one is hidden) may
            // decide the folded state: a later hidden twin must never clobber a visible one, or
            // the "hidden in every container" rule below would drop live icons.
            if preferred {
                dst.tb_state = raw.tb_state;
            }
            if dst.guid.is_none() && norm_guid.is_some() {
                dst.guid = norm_guid.clone();
            }
            if dst.source_toolbar_hwnd == 0 || preferred {
                dst.source_toolbar_hwnd = raw.source_toolbar_hwnd;
                dst.toolbar_command_id = raw.toolbar_command_id;
            }
            match merges
                .iter_mut()
                .find(|m| m.owner_hwnd == raw.owner_hwnd && m.uid == raw.uid)
            {
                Some(report) => {
                    report.absorbed_from.push(raw.container);
                    if preferred {
                        report.preferred_source = Some(raw.container);
                    }
                }
                None => merges.push(TrayMergeReport {
                    owner_hwnd: raw.owner_hwnd,
                    uid: raw.uid,
                    kept_container: dst.container,
                    absorbed_from: vec![raw.container],
                    preferred_source: preferred.then_some(raw.container),
                }),
            }
        } else {
            let idx = merged.len();
            index_by_key.insert(key, idx);
            merged.push(MergedToolbarTrayItem {
                container: raw.container,
                owner_hwnd: raw.owner_hwnd,
                uid: raw.uid,
                callback_message: raw.callback_message,
                version: raw.version,
                hicon: raw.hicon,
                tooltip: raw.tooltip,
                exe_path: raw.exe_path,
                guid: norm_guid,
                icon: raw.icon,
                is_promoted: raw.container.default_is_promoted(),
                tb_state: raw.tb_state,
                source_toolbar_hwnd: raw.source_toolbar_hwnd,
                toolbar_command_id: raw.toolbar_command_id,
            });
        }
    }

    for item in &mut merged {
        let reg_hit = find_matching_reg_record(
            reg_records,
            item.guid.as_deref(),
            &item.exe_path,
            item.uid,
        );
        if item.guid.is_none()
            && let Some(hit) = reg_hit
            && let Some(g) = normalized_guid_string(hit.icon_guid.as_deref())
        {
            item.guid = Some(g);
        }
        item.is_promoted =
            default_is_promoted_for_source(Some(item.container), reg_hit.map(|r| r.is_promoted));
    }

    // Visible in at least one container, or gone: a button hidden everywhere is an application
    // helper icon Explorer never shows (the second WeChat / NVIDIA icon). Explorer-owned hidden
    // buttons were already classified away upstream, so every survivor here is third-party.
    merged.retain(|item| !item.is_tb_hidden());

    (merged, merges)
}

// ---------------------------------------------------------------------------
// KnownFolder GUID Path Resolver & GUID Parsing
// ---------------------------------------------------------------------------

/// Parses a hyphenated GUID string (with or without surrounding `{...}`) into a Win32 [`GUID`].
pub fn parse_guid_str(raw: &str) -> Option<GUID> {
    let s = raw
        .trim()
        .strip_prefix('{')
        .and_then(|v| v.strip_suffix('}'))
        .unwrap_or_else(|| raw.trim());
    let parts: Vec<&str> = s.split('-').collect();
    if parts.len() != 5
        || parts[0].len() != 8
        || parts[1].len() != 4
        || parts[2].len() != 4
        || parts[3].len() != 4
        || parts[4].len() != 12
    {
        return None;
    }

    let d1 = u32::from_str_radix(parts[0], 16).ok()?;
    let d2 = u16::from_str_radix(parts[1], 16).ok()?;
    let d3 = u16::from_str_radix(parts[2], 16).ok()?;
    let p3 = u16::from_str_radix(parts[3], 16).ok()?;
    let p4 = u64::from_str_radix(parts[4], 16).ok()?;

    let d4 = [
        (p3 >> 8) as u8,
        (p3 & 0xFF) as u8,
        ((p4 >> 40) & 0xFF) as u8,
        ((p4 >> 32) & 0xFF) as u8,
        ((p4 >> 24) & 0xFF) as u8,
        ((p4 >> 16) & 0xFF) as u8,
        ((p4 >> 8) & 0xFF) as u8,
        (p4 & 0xFF) as u8,
    ];

    Some(GUID {
        data1: d1,
        data2: d2,
        data3: d3,
        data4: d4,
    })
}

fn known_folder_fallback_dir(guid_str: &str) -> Option<PathBuf> {
    let lower = guid_str.trim().to_ascii_lowercase();
    match lower.as_str() {
        "6d809377-6af0-444b-8957-a3773f02200e" => Some(
            std::env::var_os("ProgramW6432")
                .or_else(|| std::env::var_os("ProgramFiles"))
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(r"C:\Program Files")),
        ),
        "905e63b6-c1bf-494e-b29c-65b732d3d21a" => Some(
            std::env::var_os("ProgramFiles")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(r"C:\Program Files")),
        ),
        "7c5a40ef-a0fb-4bfc-874a-c0f2e0b9fa8e" => Some(
            std::env::var_os("ProgramFiles(x86)")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(r"C:\Program Files (x86)")),
        ),
        "1ac14e77-02e7-4e5d-b744-2eb1ae5198b7" => Some(
            std::env::var_os("SystemRoot")
                .map(|r| PathBuf::from(r).join("System32"))
                .unwrap_or_else(|| PathBuf::from(r"C:\Windows\System32")),
        ),
        "d65231b0-b2f1-4857-a4ce-a8e7c6ea7d27" => Some(
            std::env::var_os("SystemRoot")
                .map(|r| PathBuf::from(r).join("SysWOW64"))
                .unwrap_or_else(|| PathBuf::from(r"C:\Windows\SysWOW64")),
        ),
        "f38bf404-1d43-42f2-9305-67de0b28fc23" => Some(
            std::env::var_os("SystemRoot")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(r"C:\Windows")),
        ),
        "f1b32785-6fba-4fcf-9d55-7b8e7f157091" => {
            std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
        }
        "3eb685db-65f9-4cf6-a03a-e3ef65729f3d" => std::env::var_os("APPDATA").map(PathBuf::from),
        "5e6c858f-0e22-4760-9afe-ea3317b67173" => {
            std::env::var_os("USERPROFILE").map(PathBuf::from)
        }
        "62ab5d82-fdc1-4dc3-a9dd-070d1d495d97" => Some(
            std::env::var_os("ProgramData")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData")),
        ),
        _ => None,
    }
}

/// Resolves a `NotifyIconSettings` `ExecutablePath` string (which may begin with a KnownFolder
/// `{GUID}\...` prefix such as `{6D809377-6AF0-444B-8957-A3773F02200E}\Clash Verge\clash-verge.exe`)
/// into a concrete filesystem [`PathBuf`].
pub fn resolve_notify_icon_exe_path(raw_path: &str) -> PathBuf {
    let trimmed = raw_path.trim().trim_matches('"');
    if trimmed.is_empty() {
        return PathBuf::new();
    }

    if let Some(after_open) = trimmed.strip_prefix('{')
        && let Some(close_idx) = after_open.find('}')
    {
        let guid_part = &after_open[..close_idx];
        let rest = after_open[close_idx + 1..]
            .trim_start_matches(['\\', '/'])
            .replace('/', "\\");

        let mut base_dir: Option<PathBuf> = None;
        if let Some(guid) = parse_guid_str(guid_part)
            && let Ok(pwstr) = unsafe { SHGetKnownFolderPath(&guid, KF_FLAG_DEFAULT, None) }
            && let Some(guard) = OwnedCoTaskMemPwstr::from_raw(pwstr)
        {
            let resolved_str = guard.to_string_lossy();
            if !resolved_str.trim().is_empty() {
                base_dir = Some(PathBuf::from(resolved_str));
            }
        }

        if base_dir.is_none() {
            base_dir = known_folder_fallback_dir(guid_part);
        }

        if let Some(base) = base_dir {
            return if rest.is_empty() {
                base
            } else {
                base.join(rest)
            };
        }
    }

    PathBuf::from(trimmed.replace('/', "\\"))
}

// ---------------------------------------------------------------------------
// WIC PNG Decoder & Encoder (`IconSnapshot` REG_BINARY)
// ---------------------------------------------------------------------------

pub(super) fn fnv1a_hash_bytes(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// Decodes arbitrary WIC-supported image bytes (PNG/JPEG/ICO/BMP) into premultiplied [`IconRgba`].
pub(crate) fn decode_image_bytes_wic(bytes: &[u8]) -> Result<IconRgba> {
    if bytes.is_empty() {
        return Err(ShellWin32Error::InvalidState("empty image buffer".into()));
    }
    let _com = ComGuard::init_sta();
    let factory: IWICImagingFactory =
        unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
            .map_err(|e| ShellWin32Error::win32("CoCreateInstance(CLSID_WICImagingFactory)", e))?;

    let stream: IWICStream = unsafe { factory.CreateStream() }
        .map_err(|e| ShellWin32Error::win32("IWICImagingFactory::CreateStream", e))?;
    unsafe { stream.InitializeFromMemory(bytes) }
        .map_err(|e| ShellWin32Error::win32("IWICStream::InitializeFromMemory", e))?;

    let decoder = unsafe {
        factory.CreateDecoderFromStream(
            &stream,
            std::ptr::null(),
            WICDecodeMetadataCacheOnDemand,
        )
    }
    .map_err(|e| ShellWin32Error::win32("IWICImagingFactory::CreateDecoderFromStream", e))?;

    let frame = unsafe { decoder.GetFrame(0) }
        .map_err(|e| ShellWin32Error::win32("IWICBitmapDecoder::GetFrame(0)", e))?;

    let mut width: u32 = 0;
    let mut height: u32 = 0;
    unsafe { frame.GetSize(&mut width, &mut height) }
        .map_err(|e| ShellWin32Error::win32("IWICBitmapFrameDecode::GetSize", e))?;
    if width == 0 || height == 0 || width > 2048 || height > 2048 {
        return Err(ShellWin32Error::InvalidState(format!(
            "unsupported image dimensions {width}x{height}"
        )));
    }

    let converter = unsafe { factory.CreateFormatConverter() }
        .map_err(|e| ShellWin32Error::win32("IWICImagingFactory::CreateFormatConverter", e))?;
    unsafe {
        converter.Initialize(
            &frame,
            &GUID_WICPixelFormat32bppBGRA,
            WICBitmapDitherTypeNone,
            None::<&IWICPalette>,
            0.0,
            WICBitmapPaletteTypeCustom,
        )
    }
    .map_err(|e| ShellWin32Error::win32("IWICFormatConverter::Initialize(32bppBGRA)", e))?;

    let stride = width * 4;
    let mut bgra = vec![0u8; (stride * height) as usize];
    unsafe { converter.CopyPixels(std::ptr::null(), stride, &mut bgra) }
        .map_err(|e| ShellWin32Error::win32("IWICFormatConverter::CopyPixels", e))?;

    let pixels = bgra_to_premultiplied_rgba(&bgra, None);
    Ok(IconRgba {
        width,
        height,
        pixels,
    })
}

/// Decodes `IconSnapshot` PNG bytes (`REG_BINARY` starting with `\x89PNG\r\n\x1a\n`) directly
/// into premultiplied [`IconRgba`] via Win32 WIC (`IWICImagingFactory`).
pub fn decode_png_bytes_wic(bytes: &[u8]) -> Result<IconRgba> {
    if bytes.len() < PNG_MAGIC.len() || &bytes[..PNG_MAGIC.len()] != PNG_MAGIC {
        return Err(ShellWin32Error::InvalidState(
            "IconSnapshot buffer does not start with PNG signature".into(),
        ));
    }
    decode_image_bytes_wic(bytes)
}

/// Encodes straight-alpha RGBA8 pixels (`width * height * 4`) into an in-memory PNG via Win32 WIC.
pub fn encode_rgba_png_wic(width: u32, height: u32, straight_rgba: &[u8]) -> Result<Vec<u8>> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| ShellWin32Error::InvalidState("PNG dimensions overflow".into()))?;
    if width == 0 || height == 0 || straight_rgba.len() != expected {
        return Err(ShellWin32Error::InvalidState(
            "invalid RGBA buffer length for encode_rgba_png_wic".into(),
        ));
    }

    let mut bgra = Vec::with_capacity(expected);
    for &[r, g, b, a] in straight_rgba.as_chunks::<4>().0 {
        bgra.extend_from_slice(&[b, g, r, a]);
    }

    let _com = ComGuard::init_sta();
    let factory: IWICImagingFactory =
        unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
            .map_err(|e| ShellWin32Error::win32("CoCreateInstance(CLSID_WICImagingFactory)", e))?;

    let istream = unsafe { CreateStreamOnHGlobal(HGLOBAL::default(), true) }
        .map_err(|e| ShellWin32Error::win32("CreateStreamOnHGlobal", e))?;
    let encoder = unsafe { factory.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null()) }
        .map_err(|e| ShellWin32Error::win32("IWICImagingFactory::CreateEncoder(PNG)", e))?;
    unsafe { encoder.Initialize(&istream, WICBitmapEncoderNoCache) }
        .map_err(|e| ShellWin32Error::win32("IWICBitmapEncoder::Initialize", e))?;

    let mut frame_opt: Option<IWICBitmapFrameEncode> = None;
    unsafe { encoder.CreateNewFrame(&mut frame_opt, std::ptr::null_mut()) }
        .map_err(|e| ShellWin32Error::win32("IWICBitmapEncoder::CreateNewFrame", e))?;
    let frame = frame_opt
        .ok_or_else(|| ShellWin32Error::InvalidState("CreateNewFrame returned None".into()))?;

    unsafe { frame.Initialize(None::<&IPropertyBag2>) }
        .map_err(|e| ShellWin32Error::win32("IWICBitmapFrameEncode::Initialize", e))?;
    unsafe { frame.SetSize(width, height) }
        .map_err(|e| ShellWin32Error::win32("IWICBitmapFrameEncode::SetSize", e))?;
    let mut pixel_format = GUID_WICPixelFormat32bppBGRA;
    unsafe { frame.SetPixelFormat(&mut pixel_format) }
        .map_err(|e| ShellWin32Error::win32("IWICBitmapFrameEncode::SetPixelFormat", e))?;
    unsafe { frame.WritePixels(height, width * 4, &bgra) }
        .map_err(|e| ShellWin32Error::win32("IWICBitmapFrameEncode::WritePixels", e))?;
    unsafe { frame.Commit() }
        .map_err(|e| ShellWin32Error::win32("IWICBitmapFrameEncode::Commit", e))?;
    unsafe { encoder.Commit() }
        .map_err(|e| ShellWin32Error::win32("IWICBitmapEncoder::Commit", e))?;

    let hglobal = unsafe { GetHGlobalFromStream(&istream) }
        .map_err(|e| ShellWin32Error::win32("GetHGlobalFromStream", e))?;
    let raw_size = unsafe { GlobalSize(hglobal) };
    if raw_size == 0 {
        return Err(ShellWin32Error::InvalidState(
            "GlobalSize returned 0 for encoded PNG".into(),
        ));
    }
    let ptr = unsafe { GlobalLock(hglobal) } as *const u8;
    if ptr.is_null() {
        return Err(ShellWin32Error::InvalidState(
            "GlobalLock returned null for encoded PNG".into(),
        ));
    }
    let raw_slice = unsafe { std::slice::from_raw_parts(ptr, raw_size) };
    // Trim any HGlobal allocation slack right after the PNG IEND chunk (`IEND\xAE\x42\x60\x82`).
    let iend_sig = [b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82];
    let exact_len = raw_slice
        .windows(iend_sig.len())
        .rposition(|w| w == iend_sig)
        .map(|pos| pos + iend_sig.len())
        .unwrap_or(raw_size);
    let out = raw_slice[..exact_len].to_vec();
    unsafe {
        let _ = GlobalUnlock(hglobal);
    }
    Ok(out)
}


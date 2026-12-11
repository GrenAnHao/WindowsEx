//! Shared tray constants (COM GUIDs, timer IDs, `WM_` messages, poll cadences, protocol flags)
//! and the process-wide timing atomics that classify `TaskbarCreated` re-registration bursts and
//! debounce our own registry writes.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;
use windows::Win32::UI::WindowsAndMessaging::{IsWindowVisible, WM_APP, WM_USER};
use windows::core::GUID;

use crate::explorer_guard::find_explorer_primary_tray_hwnd;

/// `CLSID_TrayNotify` (`{25DEAD04-1EAC-4911-9E3A-AD0A4AB560FD}`).
pub const CLSID_TRAY_NOTIFY: GUID = GUID::from_u128(0x25DEAD04_1EAC_4911_9E3A_AD0A4AB560FD);

/// Windows 8/10/11 64-bit `ITrayNotify` (`{D133CE13-3537-48BA-93A7-AFCD5D2053B4}`).
pub const IID_ITRAY_NOTIFY_WIN8PLUS: GUID = GUID::from_u128(0xD133CE13_3537_48BA_93A7_AFCD5D2053B4);

/// `INotificationCb` (`{D782CCBA-AFB0-43F1-94DB-FDA3779EACCB}`).
pub const IID_INOTIFICATION_CB: GUID = GUID::from_u128(0xD782CCBA_AFB0_43F1_94DB_FDA3779EACCB);

/// Legacy `ITrayNotify` (`{FB852B2C-6BAD-4605-9551-F15F87830935}`).
pub const IID_ITRAY_NOTIFY_LEGACY: GUID = GUID::from_u128(0xFB852B2C_6BAD_4605_9551_F15F87830935);

pub(in crate::tray) const IID_IUNKNOWN: GUID = GUID::from_u128(0x00000000_0000_0000_C000_000000000046);

pub(in crate::tray) const TRAY_REFRESH_TIMER_ID: usize = 0x7001;
/// Fast incremental System Tray sampling cadence (`120 ms`, ~8.3 Hz): walks the three
/// `ToolbarWindow32` containers with a persistent `explorer.exe` handle and `0` GDI allocations
/// when `(raw_hicon, i_bitmap, dw_state)` are unchanged, capturing real-time unread message blinks
/// (WeChat / QQ / Feishu) while preserving `0 fps` idle when nothing changes.
pub const TRAY_POLL_INTERVAL_MS: u32 = 120;
/// Decoupled slow liveness sweep cadence (`1.5 s`) for heavier Tier-1 `NotifyIconSettings`,
/// `CreateToolhelp32Snapshot`, Explorer rect sync, and UIA checks so the `120 ms` fast loop stays
/// strictly lightweight (`< 0.3 ms` warm handle walk, `0` GDI allocs when idle).
pub(in crate::tray) const TRAY_HEAVY_LIVENESS_INTERVAL_MS: u64 = 1500;
pub(in crate::tray) const EXPLORER_SYNC_PROBE_STRIDE: u32 = 3;
pub(in crate::tray) const EXPLORER_UIA_ONLY_PROBE_STRIDE: u32 = 5;
pub(in crate::tray) const PROXY_EXPLORER_MISSING_PRUNE_THRESHOLD: u8 = 2;
pub(in crate::tray) const WM_TRAY_FORCE_REFRESH: u32 = WM_USER + 0x310;
pub(in crate::tray) const WM_TRAY_CHECK_LIVENESS: u32 = WM_USER + 0x312;
pub(in crate::tray) const WM_TRAY_SET_PROXY_ACTIVE: u32 = WM_USER + 0x311;
/// Posted by the `Shell_TrayWnd` proxy thread to the tracker thread when proxy `WM_COPYDATA`
/// events were queued (hard real-time enqueue, never blocking `Shell_NotifyIconW` callers).
pub(in crate::tray) const WM_TRAY_DRAIN_PROXY: u32 = WM_USER + 0x313;
/// Posted when the user drags/reorders icons inside the MenuBar so `TrayState` absorbs the new
/// zone & order immediately before any in-flight `NIM_MODIFY` or registry write settles.
pub(in crate::tray) const WM_TRAY_APPLY_LOCAL_LAYOUT: u32 = WM_USER + 0x314;
/// Posted lock-free when the user clicks (left/right/double) a tray icon so its automatic
/// `is_blinking` state clears immediately without blocking the UI thread.
pub(in crate::tray) const WM_TRAY_CLEAR_BLINKING: u32 = WM_USER + 0x315;
/// Posted by [`TrayTapClient`](super::super::tap_client::TrayTapClient) when read-only tap events
/// arrived on the NamedPipe and are ready to merge into `TrayState` on the tracker STA thread.
pub(in crate::tray) const WM_TRAY_DRAIN_TAP: u32 = WM_USER + 0x316;
/// Posted by [`ProcessExitMonitor`](crate::process_monitor::ProcessExitMonitor) when a tracked
/// tray owner process exits (kernel `PROCESS_SYNCHRONIZE` wait, zero polling).
pub(in crate::tray) const WM_TRAY_PROCESS_EXITED: u32 = WM_USER + 0x317;
/// Posted by the targeted `EVENT_OBJECT_DESTROY` WinEvent hook only when an exact known tray
/// owner `HWND` is destroyed (never on unrelated top-level windows).
pub(in crate::tray) const WM_TRAY_OWNER_DESTROYED: u32 = WM_USER + 0x318;
/// Relaxed fast-tick interval (`1000 ms`) while `tray_tap.dll` is actively pushing real-time
/// `Shell_NotifyIconW` updates (still advances Ghost Hold & blink idle timers without 8.3 Hz scans).
pub(in crate::tray) const TRAY_TAP_ACTIVE_FAST_POLL_MS: u32 = 1_000;
/// Relaxed heavy `NotifyIconSettings` liveness sweep cadence (`10 s`) while `tray_tap.dll` is
/// active (`RegNotifyChangeKeyValue` still triggers immediate event-driven refreshes).
pub(in crate::tray) const TRAY_TAP_ACTIVE_HEAVY_LIVENESS_MS: u64 = 10_000;

/// 64-bit pixel hash sentinel representing an intentional transparent blink-off or ghost-held
/// blank frame (`0` never collides with any visible frame hash).
pub const BLANK_FRAME_HASH: u64 = 0;

/// Minimum premultiplied pixel alpha (`> 4`) required for a decoded tray `HICON` to classify as
/// [`TrayIconFrame::Visible`](super::super::core::TrayIconFrame); `alpha <= 4` across all pixels
/// classifies as [`TrayIconFrame::IntentionalBlank`](super::super::core::TrayIconFrame).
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

/// Current persisted schema version for `%APPDATA%\rune-mac-shell\tray_layout.json`.
pub const TRAY_LAYOUT_SCHEMA_VERSION: u32 = 1;
pub(in crate::tray) const WM_TRAY_POPUP_OUTSIDE_CLICK: u32 = WM_APP + 0x341;
pub(in crate::tray) const WM_TRAY_POPUP_ESCAPE: u32 = WM_APP + 0x342;
pub(in crate::tray) const WM_TRAY_POPUP_WINEVENT: u32 = WM_APP + 0x343;
pub(in crate::tray) const DEFAULT_TRAY_CALLBACK_MSG: u32 = WM_USER + 1; // 0x0401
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
/// Windows Update (`MoNotificationUx.exe` / `MusNotifyIconHandler.dll`, `WUIconClass`) tray
/// callback message (`WM_USER + 3 = 0x0403`, `NOTIFYICON_VERSION_4`).
pub const WU_TRAY_CALLBACK_MSG: u32 = WM_USER + 3;
/// Qt 5 / Qt 6 `QWindowsSystemTrayIcon` (`MYWM_NOTIFYICON`) tray callback message (`WM_APP + 101 = 0x8065`).
pub const QT_TRAY_CALLBACK_MSG: u32 = WM_APP + 101;
/// Sciter (`SciterTrayCallback`, e.g. `ToDesk`) tray callback message (`0x0FC6`).
pub const SCITER_TRAY_CALLBACK_MSG: u32 = 0x0FC6;
/// OpenJDK / JetBrains AWT (`SunAwtToolkit` / `SunAwtTrayIcon`) tray callback message (`0x0B33`).
pub const AWT_TRAY_CALLBACK_MSG: u32 = WM_USER + 0x733;
/// .NET Windows Forms `NotifyIcon` (`WM_TRAYMOUSEMESSAGE`) callback message (`0x0800`).
pub const WINFORMS_TRAY_CALLBACK_MSG: u32 = WM_USER + 1024;
pub(in crate::tray) const SHELL_TRAY_DATA_SIGNATURE: u32 = 0x3475_3423;
pub(in crate::tray) const COPYDATA_APPBAR: usize = 0;
pub(in crate::tray) const COPYDATA_TRAY_NOTIFY: usize = 1;
pub(in crate::tray) const COPYDATA_TRAY_GET_RECT: usize = 3;
pub(in crate::tray) const NIF_MESSAGE_FLAG: u32 = 0x0000_0001;
pub(in crate::tray) const NIF_ICON_FLAG: u32 = 0x0000_0002;
pub(in crate::tray) const NIF_TIP_FLAG: u32 = 0x0000_0004;
pub(in crate::tray) const NIF_STATE_FLAG: u32 = 0x0000_0008;
pub(in crate::tray) const NIF_GUID_FLAG: u32 = 0x0000_0020;
/// `TRAYDATA.dw_state` bit (`NIS_HIDDEN`, offset `16..20`) set only when the owning application
/// itself calls `Shell_NotifyIconW(NIM_MODIFY)` with `NIS_HIDDEN` — the single authoritative
/// "app hid its own icon" signal.
pub const NIS_HIDDEN_FLAG: u32 = 0x0000_0001;
pub(in crate::tray) const MAX_TOOLBAR_BUTTONS: usize = 256;
pub(in crate::tray) const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
pub(in crate::tray) const TRAY_HOVER_THROTTLE_MS: u64 = 35;
pub(in crate::tray) const SELF_REGISTRY_WRITE_DEBOUNCE_MS: u64 = 250;

pub(in crate::tray) static LAST_SELF_REGISTRY_WRITE_MS: AtomicU64 = AtomicU64::new(0);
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
pub(in crate::tray) const TRAY_PROXY_TOPMOST_TIMER_ID: usize = 0x7003;
pub(in crate::tray) const TRAY_PROXY_TOPMOST_INTERVAL_MS: u32 = 250;

#[inline]
pub(in crate::tray) fn mark_taskbar_created_broadcast_now() {
    LAST_TASKBAR_CREATED_BROADCAST_MS.store(monotonic_ms_now(), Ordering::Release);
}

/// `true` while inside the `TaskbarCreated` re-registration grace window after our last broadcast.
#[inline]
pub(in crate::tray) fn within_taskbar_created_grace(now_ms: u64) -> bool {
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
pub(in crate::tray) fn monotonic_ms_now() -> u64 {
    let epoch = SELF_WRITE_EPOCH.get_or_init(Instant::now);
    (epoch.elapsed().as_millis() as u64).saturating_add(1)
}

#[inline]
fn mark_self_registry_write_at(now_ms: u64) {
    LAST_SELF_REGISTRY_WRITE_MS.store(now_ms, Ordering::Release);
}

#[inline]
pub(in crate::tray) fn mark_self_registry_write_now() {
    mark_self_registry_write_at(monotonic_ms_now());
}

/// Returns remaining milliseconds inside the self-write debounce window (`0` once expired).
#[inline]
pub(in crate::tray) fn remaining_self_write_debounce_ms(last_write_ms: u64, now_ms: u64, window_ms: u64) -> u64 {
    if last_write_ms == 0 || now_ms < last_write_ms {
        return 0;
    }
    let elapsed = now_ms.saturating_sub(last_write_ms);
    window_ms.saturating_sub(elapsed)
}

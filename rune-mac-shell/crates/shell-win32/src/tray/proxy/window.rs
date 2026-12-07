use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex, RwLock, mpsc};
use std::thread;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{ERROR_CLASS_ALREADY_EXISTS, HWND, LPARAM, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    ChangeWindowMessageFilterEx, CreateWindowExW, DestroyWindow, DispatchMessageW, FindWindowW,
    GWLP_USERDATA, GetMessageW, GetWindowLongPtrW, GetWindowThreadProcessId, HWND_TOPMOST,
    IsWindow, MSG, MSGFLT_ALLOW, PostMessageW, RegisterClassExW, SMTO_ABORTIFHUNG, SMTO_BLOCK,
    SMTO_NORMAL, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SendMessageTimeoutW,
    SetTimer, SetWindowLongPtrW, SetWindowPos, TranslateMessage, WM_CLOSE, WM_COPYDATA,
    WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use crate::ComGuard;

use super::super::state::ProxyRectIdentity;
use super::super::types::{
    TRAY_PROXY_TOPMOST_INTERVAL_MS, TRAY_PROXY_TOPMOST_TIMER_ID, TrayProxyMode, TrayScreenRectMap,
};
use super::events::{PendingProxyEvent, TrayProxyWindowData};
use super::wnd_proc::tray_proxy_wnd_proc;

/// Decides whether [`super::super::tracker::TrayTracker`] should create a `Shell_TrayWnd`
/// `WM_COPYDATA` proxy window.
///
/// Overlay mode (`explorer_tray_present == true`) and standalone shell mode
/// (`explorer_tray_present == false`) are strictly orthogonal:
/// - When `explorer.exe` hosts an active primary `Shell_TrayWnd` (Overlay mode) or when
///   `tray_tap.dll` is enabled, registering a competing `Shell_TrayWnd` proxy is forbidden —
///   `shell32` routes `Shell_NotifyIconW` to Explorer regardless of Z-order while a competing
///   `HWND_TOPMOST` `Shell_TrayWnd` disrupts system-wide `WM_COPYDATA` and `SHAppBarMessage`.
/// - Only standalone shell mode (no Explorer tray host) with `TrayProxyMode::Persistent` enables
///   the proxy automatically.
#[inline]
pub(crate) fn should_enable_tray_proxy(
    mode: TrayProxyMode,
    explorer_tray_present: bool,
    tap_enabled: bool,
) -> bool {
    !explorer_tray_present && !tap_enabled && mode == TrayProxyMode::Persistent
}

pub(in crate::tray) static ACTIVE_PROXY_TRAY_HWND: AtomicIsize = AtomicIsize::new(0);

thread_local! {
    /// Set on the dedicated [`TrayProxyThread`] so `WM_NCDESTROY` ends exactly that message loop.
    pub(super) static IS_TRAY_PROXY_THREAD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Re-raises the `Shell_TrayWnd` proxy to the top of the topmost band whenever
/// `FindWindowW(L"Shell_TrayWnd")` no longer resolves to it. Returns `true` when a re-raise was
/// performed.
///
/// Note: in Overlay mode (while `explorer.exe` is alive), winning Z-order / `HWND_TOPMOST` is
/// ineffective for intercepting `Shell_NotifyIconW` (measured 0 hits from new processes, because
/// `shell32` routes only to the shell process's tray window); this proxy only receives live
/// `Shell_NotifyIconW` traffic when no `explorer.exe`-hosted tray is running (see
/// `replace-explorer-shell` Spike findings).
pub(crate) fn reassert_tray_proxy_topmost(proxy_hwnd: HWND) -> bool {
    if proxy_hwnd.0.is_null() || !unsafe { IsWindow(Some(proxy_hwnd)) }.as_bool() {
        return false;
    }
    let resolves_to_proxy = unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) }
        .map(|h| h == proxy_hwnd)
        .unwrap_or(false);
    if resolves_to_proxy {
        return false;
    }
    let raised = unsafe {
        SetWindowPos(
            proxy_hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
    };
    crate::logger::log_info(format!(
        "tray proxy re-asserted TOPMOST (FindWindow(Shell_TrayWnd) had resolved to another window) ok={}",
        raised.is_ok()
    ));
    raised.is_ok()
}

/// `true` while our `Shell_TrayWnd` proxy window exists (i.e. applications register with us).
pub(crate) fn has_active_tray_proxy() -> bool {
    ACTIVE_PROXY_TRAY_HWND.load(Ordering::Acquire) != 0
}

/// Immediately tears down any active `Shell_TrayWnd` proxy window registered by this process
/// during emergency restoration or shutdown. Safe from any thread, panic hook, or Ctrl+C handler.
pub(crate) fn emergency_destroy_tray_proxy() {
    let raw = ACTIVE_PROXY_TRAY_HWND.swap(0, Ordering::AcqRel);
    if raw == 0 {
        return;
    }
    let hwnd = HWND(raw as *mut c_void);
    unsafe {
        if IsWindow(Some(hwnd)).as_bool() {
            let cur_tid = GetCurrentThreadId();
            let win_tid = GetWindowThreadProcessId(hwnd, None);
            if win_tid == cur_tid {
                let _ = DestroyWindow(hwnd);
            } else {
                // Close synchronously with a bounded timeout so `SHAppBarMessage(ABM_REMOVE)` /
                // `ABM_SETSTATE` immediately after this call always reaches Explorer's real
                // `Shell_TrayWnd` instead of our proxy, while still never deadlocking.
                let mut res: usize = 0;
                let sent = SendMessageTimeoutW(
                    hwnd,
                    WM_CLOSE,
                    WPARAM(0),
                    LPARAM(0),
                    SMTO_ABORTIFHUNG | SMTO_NORMAL,
                    40,
                    Some(&mut res),
                );
                if sent.0 == 0 {
                    let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
        }
    }
}

pub(in crate::tray) unsafe fn store_tray_proxy_data(hwnd: HWND, data: Arc<TrayProxyWindowData>) {
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Arc::into_raw(data) as isize);
    }
}

pub(in crate::tray) unsafe fn borrow_tray_proxy_data(hwnd: HWND) -> Option<Arc<TrayProxyWindowData>> {
    if hwnd.0.is_null() {
        return None;
    }
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const TrayProxyWindowData };
    if ptr.is_null() {
        return None;
    }
    unsafe {
        Arc::increment_strong_count(ptr);
        Some(Arc::from_raw(ptr))
    }
}

pub(super) unsafe fn take_tray_proxy_data(hwnd: HWND) -> Option<Arc<TrayProxyWindowData>> {
    if hwnd.0.is_null() {
        return None;
    }
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const TrayProxyWindowData };
    if ptr.is_null() {
        return None;
    }
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        Some(Arc::from_raw(ptr))
    }
}

#[cfg(test)]
pub(in crate::tray) unsafe fn destroy_tray_proxy_hwnd(hwnd: HWND) {
    let _ = ACTIVE_PROXY_TRAY_HWND.compare_exchange(
        hwnd.0 as isize,
        0,
        Ordering::AcqRel,
        Ordering::Acquire,
    );
    if unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        let reclaimed = unsafe { take_tray_proxy_data(hwnd) };
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        drop(reclaimed);
    }
}

fn create_tray_proxy_window(
    screen_rects: Arc<RwLock<TrayScreenRectMap>>,
    proxy_identities: Arc<RwLock<Vec<ProxyRectIdentity>>>,
    icon_target_px: u32,
    pending: Arc<Mutex<Vec<PendingProxyEvent>>>,
    tracker_tid: u32,
    tap_active: Arc<AtomicBool>,
) -> Option<HWND> {
    let hinstance = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(tray_proxy_wnd_proc),
        hInstance: hinstance.into(),
        lpszClassName: w!("Shell_TrayWnd"),
        ..Default::default()
    };
    let atom = unsafe { RegisterClassExW(&wc) };
    if atom == 0
        && std::io::Error::last_os_error().raw_os_error() != Some(ERROR_CLASS_ALREADY_EXISTS.0 as i32)
    {
        crate::logger::log_info(format!(
            "tray proxy RegisterClassExW(Shell_TrayWnd) failed: {}",
            std::io::Error::last_os_error()
        ));
        return None;
    }

    let created = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
            w!("Shell_TrayWnd"),
            w!(""),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
    };
    let Ok(hwnd) = created else {
        return None;
    };
    if hwnd.0.is_null() {
        return None;
    }

    let data = Arc::new(TrayProxyWindowData {
        screen_rects,
        proxy_identities,
        icon_target_px,
        pending,
        tracker_tid,
        tap_active,
    });
    unsafe {
        store_tray_proxy_data(hwnd, data);
    }

    unsafe {
        let _ = ChangeWindowMessageFilterEx(hwnd, WM_COPYDATA, MSGFLT_ALLOW, None);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
        let _ = SetTimer(Some(hwnd), TRAY_PROXY_TOPMOST_TIMER_ID, TRAY_PROXY_TOPMOST_INTERVAL_MS, None);
    }
    ACTIVE_PROXY_TRAY_HWND.store(hwnd.0 as isize, Ordering::Release);
    crate::logger::log_info(format!("created Shell_TrayWnd proxy hwnd=0x{:x}", hwnd.0 as isize));
    Some(hwnd)
}

/// The `Shell_TrayWnd` proxy window running on its own dedicated message-loop thread.
///
/// Every `Shell_NotifyIconW` / `Shell_NotifyIconGetRect` in the session is a synchronous
/// `WM_COPYDATA` into this window, so it must never share a thread with the tracker's registry /
/// UIAutomation / toolbar scans (which previously stalled tray apps' UI threads and could deadlock
/// on re-entrant `TrayState` locking while `SendMessageTimeoutW(SMTO_NORMAL)` pumped messages).
pub(in crate::tray) struct TrayProxyThread {
    pub(in crate::tray) hwnd: isize,
    pub(in crate::tray) join: Option<JoinHandle<()>>,
}

impl TrayProxyThread {
    pub(in crate::tray) fn spawn(
        screen_rects: Arc<RwLock<TrayScreenRectMap>>,
        proxy_identities: Arc<RwLock<Vec<ProxyRectIdentity>>>,
        icon_target_px: u32,
        pending: Arc<Mutex<Vec<PendingProxyEvent>>>,
        tap_active: Arc<AtomicBool>,
    ) -> Option<Self> {
        let tracker_tid = unsafe { GetCurrentThreadId() };
        let (tx, rx) = mpsc::sync_channel::<Option<isize>>(1);
        let join = thread::Builder::new()
            .name("shell-win32-tray-proxy".into())
            .spawn(move || {
                IS_TRAY_PROXY_THREAD.with(|f| f.set(true));
                let _com = ComGuard::init_sta();
                let created = create_tray_proxy_window(
                    screen_rects,
                    proxy_identities,
                    icon_target_px,
                    pending,
                    tracker_tid,
                    tap_active,
                );
                let _ = tx.send(created.map(|h| h.0 as isize));
                let Some(hwnd) = created else {
                    return;
                };
                let mut msg = MSG::default();
                unsafe {
                    while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    if IsWindow(Some(hwnd)).as_bool() {
                        let _ = DestroyWindow(hwnd);
                    }
                }
            })
            .ok()?;
        match rx.recv() {
            Ok(Some(hwnd)) => Some(Self {
                hwnd,
                join: Some(join),
            }),
            _ => {
                let _ = join.join();
                None
            }
        }
    }

    pub(in crate::tray) fn hwnd(&self) -> HWND {
        HWND(self.hwnd as *mut c_void)
    }

    /// Closes the proxy window on its own thread and waits (bounded) for the thread to exit.
    pub(in crate::tray) fn shutdown(mut self) {
        let hwnd = self.hwnd();
        let _ = ACTIVE_PROXY_TRAY_HWND.compare_exchange(
            self.hwnd,
            0,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
        unsafe {
            if IsWindow(Some(hwnd)).as_bool() {
                let mut res: usize = 0;
                let sent = SendMessageTimeoutW(
                    hwnd,
                    WM_CLOSE,
                    WPARAM(0),
                    LPARAM(0),
                    SMTO_ABORTIFHUNG | SMTO_BLOCK,
                    40,
                    Some(&mut res),
                );
                if sent.0 == 0 {
                    let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
        }
        if let Some(join) = self.join.take() {
            let deadline = Instant::now() + Duration::from_millis(1000);
            while !join.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(5));
            }
            if join.is_finished() {
                let _ = join.join();
            }
        }
    }
}

/// Re-asserts our active `Shell_TrayWnd` proxy at the front of `HWND_TOPMOST` Z-order whenever
/// `ExplorerGuard` hides or observes Explorer's native taskbar moving, ensuring `FindWindowW`
/// (`Shell_NotifyIconW` & `Shell_NotifyIconGetRect`) always hits our proxy first.
pub(crate) fn promote_active_tray_proxy_zorder() {
    let raw = ACTIVE_PROXY_TRAY_HWND.load(Ordering::Acquire);
    if raw == 0 {
        return;
    }
    let proxy_hwnd = HWND(raw as *mut c_void);
    unsafe {
        if IsWindow(Some(proxy_hwnd)).as_bool()
            && FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).ok() != Some(proxy_hwnd)
        {
            // Use `SWP_ASYNCWINDOWPOS` so calling this from `shell-win32-tray-guard` never blocks
            // on `shell-win32-tray-tracker` while it forwards `WM_COPYDATA` to Explorer.
            let _ = SetWindowPos(
                proxy_hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
            );
        }
    }
}

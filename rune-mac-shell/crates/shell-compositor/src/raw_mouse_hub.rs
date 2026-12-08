//! Process-wide non-blocking `WM_INPUT` (`RIDEV_INPUTSINK`) raw mouse hub.
//!
//! Windows restricts `(0x01, 0x02)` raw mouse registration to a single target `HWND` per process.
//! This module hosts a dedicated invisible background window so:
//! - MenuBar Dock overpush delta tracking (`lLastY` / `MOUSE_MOVE_ABSOLUTE`),
//! - `OutsideClickDismissGuard` popover outside-click dismissal,
//! - `GenieMinimizeHook` left-button minimize capture, and
//! - Stage Manager Desktop Reveal wallpaper clicks
//!
//! all share ONE async `WM_INPUT` feed with **0 `WH_MOUSE_LL` hooks** and **0 blocking calls**
//! on plain mouse movement (`!is_raw_mouse_button_packet(usButtonFlags)` returns on line 1).

use std::cell::RefCell;
use std::mem::{size_of, zeroed};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::{
    GetRawInputData, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RID_INPUT,
    RIDEV_INPUTSINK, RIM_TYPEMOUSE, RegisterRawInputDevices,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW,
    HMENU, MSG, RegisterClassExW, TranslateMessage, WINDOW_EX_STYLE, WM_INPUT, WNDCLASSEXW,
    WNDCLASS_STYLES, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::w;

/// Raw mouse button transition bitmasks from `RAWMOUSE::usButtonFlags`.
pub const RI_MOUSE_LEFT_BUTTON_DOWN_FLAG: u16 = 0x0001;
pub const RI_MOUSE_LEFT_BUTTON_UP_FLAG: u16 = 0x0002;
pub const RI_MOUSE_RIGHT_BUTTON_DOWN_FLAG: u16 = 0x0004;
pub const RI_MOUSE_RIGHT_BUTTON_UP_FLAG: u16 = 0x0008;
pub const RI_MOUSE_MIDDLE_BUTTON_DOWN_FLAG: u16 = 0x0010;
pub const RAW_MOUSE_BUTTON_EVENT_MASK: u16 = RI_MOUSE_LEFT_BUTTON_DOWN_FLAG
    | RI_MOUSE_LEFT_BUTTON_UP_FLAG
    | RI_MOUSE_RIGHT_BUTTON_DOWN_FLAG
    | RI_MOUSE_RIGHT_BUTTON_UP_FLAG
    | RI_MOUSE_MIDDLE_BUTTON_DOWN_FLAG;

const RAW_MOUSE_MOVE_ABSOLUTE_FLAG: u16 = 0x01;

/// Line-1 button filter: returns `true` only on discrete mouse button press/release packets so
/// high-rate `1000 Hz+` pointer motion performs zero cursor/window queries or callbacks.
#[inline]
pub const fn is_raw_mouse_button_packet(us_button_flags: u16) -> bool {
    (us_button_flags & RAW_MOUSE_BUTTON_EVENT_MASK) != 0
}

pub type RawMouseButtonCallback = Arc<dyn Fn(u16, (i32, i32)) + Send + Sync>;

struct RawMouseHubInner {
    started: AtomicBool,
    dy_px: Arc<AtomicI32>,
    is_absolute: Arc<AtomicBool>,
    sub_count: AtomicUsize,
    next_id: AtomicU64,
    subscribers: Mutex<Vec<(u64, RawMouseButtonCallback)>>,
}

static RAW_MOUSE_HUB: OnceLock<Arc<RawMouseHubInner>> = OnceLock::new();

thread_local! {
    static HUB_THREAD_INNER: RefCell<Option<Arc<RawMouseHubInner>>> = const { RefCell::new(None) };
}

fn hub_inner() -> &'static Arc<RawMouseHubInner> {
    RAW_MOUSE_HUB.get_or_init(|| {
        let inner = Arc::new(RawMouseHubInner {
            started: AtomicBool::new(false),
            dy_px: Arc::new(AtomicI32::new(0)),
            is_absolute: Arc::new(AtomicBool::new(false)),
            sub_count: AtomicUsize::new(0),
            next_id: AtomicU64::new(1),
            subscribers: Mutex::new(Vec::new()),
        });
        let thread_inner = Arc::clone(&inner);
        let (tx, rx) = mpsc::sync_channel::<bool>(1);
        let spawned = thread::Builder::new()
            .name("shell-raw-mouse-hub".into())
            .spawn(move || run_raw_mouse_hub_thread(thread_inner, tx));
        if spawned.is_ok() {
            let ok = rx.recv().unwrap_or(false);
            inner.started.store(ok, Ordering::Release);
        }
        inner
    })
}

/// Starts the singleton process-wide `WM_INPUT` raw mouse hub if not already active.
pub fn ensure_raw_mouse_hub_started() -> bool {
    hub_inner().started.load(Ordering::Acquire)
}

/// Returns the shared atomic downward relative motion counter (`lLastY > 0`) updated by `WM_INPUT`.
pub fn raw_mouse_dy_handle() -> Arc<AtomicI32> {
    Arc::clone(&hub_inner().dy_px)
}

/// Returns the shared atomic flag tracking `MOUSE_MOVE_ABSOLUTE` for touch/RDP/tablet sessions.
pub fn raw_mouse_is_absolute_handle() -> Arc<AtomicBool> {
    Arc::clone(&hub_inner().is_absolute)
}

/// RAII subscription handle for discrete mouse button transitions (`usButtonFlags`, `(x, y)` px).
pub struct RawMouseSubscription {
    id: u64,
    hub: Arc<RawMouseHubInner>,
}

impl Drop for RawMouseSubscription {
    fn drop(&mut self) {
        if let Ok(mut list) = self.hub.subscribers.lock() {
            let before = list.len();
            list.retain(|(id, _)| *id != self.id);
            if list.len() != before {
                self.hub.sub_count.store(list.len(), Ordering::Release);
            }
        }
    }
}

/// Subscribes to discrete mouse button press/release events delivered from the process-wide
/// async `WM_INPUT` hub without installing any `WH_MOUSE_LL` hook.
pub fn subscribe_raw_mouse_buttons(cb: RawMouseButtonCallback) -> RawMouseSubscription {
    let hub = Arc::clone(hub_inner());
    let id = hub.next_id.fetch_add(1, Ordering::Relaxed);
    if let Ok(mut list) = hub.subscribers.lock() {
        list.push((id, cb));
        hub.sub_count.store(list.len(), Ordering::Release);
    }
    RawMouseSubscription { id, hub }
}

fn run_raw_mouse_hub_thread(hub: Arc<RawMouseHubInner>, ready_tx: mpsc::SyncSender<bool>) {
    HUB_THREAD_INNER.with(|cell| *cell.borrow_mut() = Some(hub));
    let Ok(hmod) = (unsafe { GetModuleHandleW(None) }) else {
        HUB_THREAD_INNER.with(|cell| *cell.borrow_mut() = None);
        let _ = ready_tx.send(false);
        return;
    };
    let hinst = HINSTANCE(hmod.0);
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: WNDCLASS_STYLES(0),
        lpfnWndProc: Some(raw_hub_wnd_proc),
        hInstance: hinst,
        lpszClassName: w!("RuneShellRawMouseHub"),
        ..unsafe { zeroed() }
    };
    unsafe {
        let _ = RegisterClassExW(&wc);
    }

    let hwnd_res = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0),
            w!("RuneShellRawMouseHub"),
            w!(""),
            WS_POPUP,
            0,
            0,
            0,
            0,
            Some(HWND::default()),
            Some(HMENU::default()),
            Some(hinst),
            None,
        )
    };
    let Ok(hwnd) = hwnd_res else {
        HUB_THREAD_INNER.with(|cell| *cell.borrow_mut() = None);
        let _ = ready_tx.send(false);
        return;
    };

    let dev = RAWINPUTDEVICE {
        usUsagePage: 0x01,
        usUsage: 0x02,
        dwFlags: RIDEV_INPUTSINK,
        hwndTarget: hwnd,
    };
    if unsafe { RegisterRawInputDevices(&[dev], size_of::<RAWINPUTDEVICE>() as u32) }.is_err() {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        HUB_THREAD_INNER.with(|cell| *cell.borrow_mut() = None);
        let _ = ready_tx.send(false);
        return;
    }

    let _ = ready_tx.send(true);
    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
        unsafe {
            let _ = TranslateMessage(&msg);
            let _ = DispatchMessageW(&msg);
        }
    }
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
    HUB_THREAD_INNER.with(|cell| *cell.borrow_mut() = None);
}

unsafe extern "system" fn raw_hub_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_INPUT {
        handle_raw_input_packet(lparam);
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn handle_raw_input_packet(lparam: LPARAM) {
    let mut raw = RAWINPUT::default();
    let mut size = size_of::<RAWINPUT>() as u32;
    let copied = unsafe {
        GetRawInputData(
            HRAWINPUT(lparam.0 as *mut _),
            RID_INPUT,
            Some((&mut raw as *mut RAWINPUT).cast()),
            &mut size,
            size_of::<RAWINPUTHEADER>() as u32,
        )
    };
    if copied == u32::MAX || raw.header.dwType != RIM_TYPEMOUSE.0 {
        return;
    }

    let Some(hub) = HUB_THREAD_INNER.with(|cell| cell.borrow().clone()) else {
        return;
    };
    let mouse = unsafe { raw.data.mouse };
    let is_abs = (mouse.usFlags.0 & RAW_MOUSE_MOVE_ABSOLUTE_FLAG) != 0;
    if hub.is_absolute.load(Ordering::Relaxed) != is_abs {
        hub.is_absolute.store(is_abs, Ordering::Release);
    }
    if !is_abs && mouse.lLastY > 0 {
        hub.dy_px.fetch_add(mouse.lLastY, Ordering::Relaxed);
    }

    let btn_flags = unsafe { mouse.Anonymous.Anonymous.usButtonFlags };
    if !is_raw_mouse_button_packet(btn_flags) || hub.sub_count.load(Ordering::Acquire) == 0 {
        return;
    }

    let mut pt = POINT::default();
    if unsafe { GetCursorPos(&mut pt) }.is_err() {
        return;
    }
    let callbacks: Vec<RawMouseButtonCallback> = hub
        .subscribers
        .lock()
        .map(|list| list.iter().map(|(_, cb)| Arc::clone(cb)).collect())
        .unwrap_or_default();
    for cb in callbacks {
        cb(btn_flags, (pt.x, pt.y));
    }
}

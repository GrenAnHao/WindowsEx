//! `T2` asynchronous discrete WinEvent + ShellHook thread & raw-button subscriber feeding
//! [`LockFreeShellBus`] without blocking Win32/COM/IPC queries, `WH_MOUSE_LL`, or
//! `EVENT_OBJECT_LOCATIONCHANGE` (`0x800B`) storms.

use std::mem::{size_of, zeroed};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::thread::{self, JoinHandle};

use arc_swap::ArcSwapOption;
use shell_compositor::{
    RI_MOUSE_LEFT_BUTTON_DOWN_FLAG, RI_MOUSE_LEFT_BUTTON_UP_FLAG,
    RI_MOUSE_MIDDLE_BUTTON_DOWN_FLAG, RI_MOUSE_RIGHT_BUTTON_DOWN_FLAG, RawMouseSubscription,
    subscribe_raw_mouse_buttons,
};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, CreateWindowExW, DefWindowProcW, DeregisterShellHookWindow, DestroyWindow,
    DispatchMessageW, EVENT_OBJECT_CLOAKED, EVENT_OBJECT_CREATE, EVENT_OBJECT_DESTROY,
    EVENT_OBJECT_HIDE, EVENT_OBJECT_SHOW, EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND,
    EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MOVESIZEEND,
    EVENT_SYSTEM_MOVESIZESTART, GetClassNameW, GetMessageW, HMENU, HSHELL_WINDOWDESTROYED,
    IsWindowVisible, MSG, OBJID_WINDOW, PostThreadMessageW, RegisterClassExW,
    RegisterShellHookWindow, RegisterWindowMessageW, TranslateMessage, WINDOW_EX_STYLE,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_QUIT, WNDCLASSEXW, WNDCLASS_STYLES,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP, WindowFromPoint,
};
use windows_core::w;

use super::bus::{BusEvent, LockFreeShellBus};

static GLOBAL_PUMP_BUS: ArcSwapOption<LockFreeShellBus> = ArcSwapOption::const_empty();
static RAW_INPUT_DOWN_PT: Mutex<Option<(i32, i32)>> = Mutex::new(None);
static SHELLHOOK_CLASS_ONCE: Once = Once::new();
static SHELLHOOK_MSG_ID: AtomicU32 = AtomicU32::new(0);
static SHELL_POPOVER_OPEN: AtomicBool = AtomicBool::new(false);
static LEFT_POINTER_CANCEL_EPOCH: AtomicU64 = AtomicU64::new(0);

#[inline]
pub(super) fn set_popover_open_hint(open: bool) {
    SHELL_POPOVER_OPEN.store(open, Ordering::Release);
}

#[inline]
pub(super) fn left_pointer_cancel_epoch() -> u64 {
    LEFT_POINTER_CANCEL_EPOCH.load(Ordering::Acquire)
}

#[inline]
pub(super) const fn should_post_external_pointer_down(
    stage_enabled: bool,
    popover_open: bool,
    btn_flags: u16,
) -> bool {
    let down_mask = RI_MOUSE_LEFT_BUTTON_DOWN_FLAG
        | RI_MOUSE_RIGHT_BUTTON_DOWN_FLAG
        | RI_MOUSE_MIDDLE_BUTTON_DOWN_FLAG;
    stage_enabled && popover_open && (btn_flags & down_mask) != 0
}

#[inline]
pub const fn should_forward_stage_winevent(stage_enabled: bool) -> bool {
    stage_enabled
}

/// Exact 5 narrow `SetWinEventHook` intervals subscribed by Stage Manager:
/// excludes `0x8004..=0x8016` (`REORDER`, `FOCUS`, `LOCATIONCHANGE`, `NAMECHANGE`) completely.
pub const STAGE_WINEVENT_HOOK_RANGES: [(u32, u32); 5] = [
    (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
    (EVENT_SYSTEM_MOVESIZESTART, EVENT_SYSTEM_MOVESIZEEND),
    (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
    (EVENT_OBJECT_CREATE, EVENT_OBJECT_HIDE),
    (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
];

/// Line-1 nanosecond child-control & event filter for [`stage_win_event_proc`]:
/// returns `None` immediately for non-`OBJID_WINDOW`, `id_child != 0`, or non-lifecycle events.
#[inline]
pub fn filter_stage_winevent_for_bus(
    event: u32,
    raw_hwnd: isize,
    id_object: i32,
    id_child: i32,
) -> Option<BusEvent> {
    if id_object != OBJID_WINDOW.0 || id_child != CHILDID_SELF as i32 || raw_hwnd == 0 {
        return None;
    }
    match event {
        EVENT_OBJECT_CREATE
        | EVENT_OBJECT_SHOW
        | EVENT_OBJECT_UNCLOAKED
        | EVENT_SYSTEM_MINIMIZEEND => Some(BusEvent::WinShow(raw_hwnd)),
        EVENT_OBJECT_HIDE => Some(BusEvent::WinHide(raw_hwnd)),
        EVENT_OBJECT_DESTROY => Some(BusEvent::WinDestroy(raw_hwnd)),
        EVENT_OBJECT_CLOAKED => Some(BusEvent::WinCloaked(raw_hwnd)),
        EVENT_SYSTEM_FOREGROUND => Some(BusEvent::WinForeground(raw_hwnd)),
        EVENT_SYSTEM_MINIMIZESTART => Some(BusEvent::WinMinimizeStart(raw_hwnd)),
        EVENT_SYSTEM_MOVESIZESTART => Some(BusEvent::WinMoveSizeStart(raw_hwnd)),
        EVENT_SYSTEM_MOVESIZEEND => Some(BusEvent::WinMoveSizeEnd(raw_hwnd)),
        _ => None,
    }
}

/// RAII handle owning the dedicated `T2` discrete WinEvent + ShellHook thread and its async
/// process-wide `WM_INPUT` button subscription.
pub(super) struct WinEventPumpGuard {
    tid: Arc<AtomicU32>,
    join: Option<JoinHandle<()>>,
    _raw_mouse_sub: RawMouseSubscription,
}

impl WinEventPumpGuard {
    pub(super) fn start(bus: Arc<LockFreeShellBus>) -> Self {
        GLOBAL_PUMP_BUS.store(Some(Arc::clone(&bus)));
        let bus_for_raw = Arc::clone(&bus);
        let _raw_mouse_sub = subscribe_raw_mouse_buttons(Arc::new(move |btn_flags, pt| {
            handle_stage_raw_mouse_button(&bus_for_raw, btn_flags, pt);
        }));
        let tid = Arc::new(AtomicU32::new(0));
        let tid_thread = Arc::clone(&tid);

        let join = thread::Builder::new()
            .name("stage-winevent-t2".into())
            .spawn(move || run_t2_pump(tid_thread))
            .ok();

        Self {
            tid,
            join,
            _raw_mouse_sub,
        }
    }
}

fn handle_stage_raw_mouse_button(bus: &LockFreeShellBus, btn_flags: u16, pt: (i32, i32)) {
    if (btn_flags & RI_MOUSE_LEFT_BUTTON_DOWN_FLAG) != 0 {
        LEFT_POINTER_CANCEL_EPOCH.fetch_add(1, Ordering::AcqRel);
    }
    if !bus.is_stage_enabled() {
        return;
    }
    let down_mask = RI_MOUSE_LEFT_BUTTON_DOWN_FLAG
        | RI_MOUSE_RIGHT_BUTTON_DOWN_FLAG
        | RI_MOUSE_MIDDLE_BUTTON_DOWN_FLAG;
    if (btn_flags & down_mask) != 0 {
        if (btn_flags & RI_MOUSE_LEFT_BUTTON_DOWN_FLAG) != 0
            && let Ok(mut slot) = RAW_INPUT_DOWN_PT.lock()
        {
            *slot = Some(pt);
        }
        if should_post_external_pointer_down(
            true,
            SHELL_POPOVER_OPEN.load(Ordering::Acquire),
            btn_flags,
        ) {
            bus.post(BusEvent::ExternalPointerDown { pt_phys: pt });
        }
    }
    if (btn_flags & RI_MOUSE_LEFT_BUTTON_UP_FLAG) != 0 {
        let down_pt = RAW_INPUT_DOWN_PT.lock().ok().and_then(|mut s| s.take());
        let move_px = down_pt
            .map(|(dx, dy)| ((pt.0 - dx) as f32).hypot((pt.1 - dy) as f32))
            .unwrap_or(99.0);
        if move_px < 4.0 {
            let target = unsafe { WindowFromPoint(POINT { x: pt.0, y: pt.1 }) };
            if !target.0.is_null() && is_desktop_wallpaper_class(target) {
                bus.post(BusEvent::ExternalPointerClick {
                    pt_phys: pt,
                    target_hwnd: target.0 as isize,
                    move_px,
                });
            }
        }
    }
}

fn run_t2_pump(tid_thread: Arc<AtomicU32>) {
    tid_thread.store(unsafe { GetCurrentThreadId() }, Ordering::Release);
    let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
    let mut hooks = [HWINEVENTHOOK::default(); 5];
    for (slot, &(min_ev, max_ev)) in hooks.iter_mut().zip(STAGE_WINEVENT_HOOK_RANGES.iter()) {
        *slot = unsafe {
            SetWinEventHook(min_ev, max_ev, None, Some(stage_win_event_proc), 0, 0, flags)
        };
    }

    let shell_hwnd = create_shell_hook_sink_window();
    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
        unsafe {
            let _ = TranslateMessage(&msg);
            let _ = DispatchMessageW(&msg);
        }
    }

    if let Some(hwnd) = shell_hwnd {
        unsafe {
            let _ = DeregisterShellHookWindow(hwnd);
            let _ = DestroyWindow(hwnd);
        }
    }
    for h in hooks {
        if !h.is_invalid() && !h.0.is_null() {
            unsafe {
                let _ = UnhookWinEvent(h);
            }
        }
    }
}

fn create_shell_hook_sink_window() -> Option<HWND> {
    let hinst = unsafe { GetModuleHandleW(None).ok()?.into() };
    SHELLHOOK_CLASS_ONCE.call_once(|| unsafe {
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: WNDCLASS_STYLES(0),
            lpfnWndProc: Some(shell_hook_wnd_proc),
            hInstance: hinst,
            lpszClassName: w!("RuneStageShellHookSink"),
            ..zeroed()
        };
        let _ = RegisterClassExW(&wc);
    });
    let shellhook_msg = unsafe { RegisterWindowMessageW(w!("SHELLHOOK")) };
    SHELLHOOK_MSG_ID.store(shellhook_msg, Ordering::Release);

    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0),
            w!("RuneStageShellHookSink"),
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
    }
    .ok()?;
    let _ = unsafe { RegisterShellHookWindow(hwnd) };
    Some(hwnd)
}

unsafe extern "system" fn shell_hook_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let shell_msg = SHELLHOOK_MSG_ID.load(Ordering::Acquire);
    if shell_msg != 0 && msg == shell_msg && (wparam.0 as u32) == HSHELL_WINDOWDESTROYED {
        let target_hwnd = lparam.0;
        if target_hwnd != 0
            && let Some(bus) = GLOBAL_PUMP_BUS.load().as_ref()
            && should_forward_stage_winevent(bus.is_stage_enabled())
        {
            bus.post(BusEvent::ShellWindowDestroyed(target_hwnd));
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn is_desktop_wallpaper_class(hwnd: HWND) -> bool {
    let mut buf = [0u16; 64];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    if len <= 0 {
        return false;
    }
    let cls = String::from_utf16_lossy(&buf[..len as usize]);
    cls.eq_ignore_ascii_case("Progman")
        || cls.eq_ignore_ascii_case("WorkerW")
        || cls.eq_ignore_ascii_case("SHELLDLL_DefView")
        || cls.eq_ignore_ascii_case("SysListView32")
}

impl Drop for WinEventPumpGuard {
    fn drop(&mut self) {
        GLOBAL_PUMP_BUS.store(None);
        let t = self.tid.swap(0, Ordering::AcqRel);
        if t != 0 {
            unsafe {
                let _ = PostThreadMessageW(t, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

unsafe extern "system" fn stage_win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    if id_object != OBJID_WINDOW.0 || id_child != CHILDID_SELF as i32 || hwnd.is_invalid() {
        return;
    }
    if event == EVENT_OBJECT_CREATE && !unsafe { IsWindowVisible(hwnd).as_bool() } {
        return;
    }
    let Some(ev) = filter_stage_winevent_for_bus(event, hwnd.0 as isize, id_object, id_child)
    else {
        return;
    };
    let bus_guard = GLOBAL_PUMP_BUS.load();
    if let Some(bus) = bus_guard.as_ref()
        && should_forward_stage_winevent(bus.is_stage_enabled())
    {
        bus.post(ev);
    }
}

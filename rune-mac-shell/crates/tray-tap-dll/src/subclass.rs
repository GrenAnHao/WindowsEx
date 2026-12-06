//! Strictly read-only `SetWindowSubclass` tap, non-blocking 256-slot bounded queue, and background
//! named-pipe sender thread.
//!
//! **Invariants:**
//! - `tray_tap_subclass_proc` NEVER blocks, NEVER performs pipe/disk I/O, NEVER modifies or drops
//!   any message, and ALWAYS returns `DefSubclassProc(hwnd, msg, wparam, lparam)`.
//! - First line checks `SHUTTING_DOWN` / `WM_TRAY_TAP_DETACH` / `WM_DESTROY` / `WM_NCDESTROY` and
//!   immediately calls `RemoveWindowSubclass` on `Shell_TrayWnd`'s own thread.

use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    ERROR_PIPE_BUSY, GENERIC_WRITE, GetLastError, HANDLE, HWND, LPARAM, LRESULT, WPARAM,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_NONE, OPEN_EXISTING, WriteFile,
};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::Pipes::WaitNamedPipeW;
use windows::Win32::System::Threading::SetEvent;
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{WM_COPYDATA, WM_DESTROY, WM_NCDESTROY};
use windows::core::PCWSTR;

use crate::icon::extract_hicon_rgba;
use crate::protocol::{
    ABI_FLAG_DUAL_BG_RGBA, ABI_FLAG_WATCHDOG_ACTIVE, DetachReason, NIF_ICON, NIF_INFO,
    NIF_MESSAGE, NIF_STATE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETFOCUS,
    SHELL_TRAY_MIN_LEN, TapFrame, TapHello, TapNotifyIcon, encode_frame, parse_shell_tray_data,
};
use crate::raii::OwnedHandle;

/// Unique subclass ID registered via `comctl32::SetWindowSubclass` (`"RTAP"`).
pub const SUBCLASS_ID: usize = 0x5254_4150;
/// Bounded queue capacity for `NotifyIcon` frames between `tray_tid` and the pipe sender thread.
pub const QUEUE_CAPACITY: usize = 256;
/// Upper bound on `WM_COPYDATA` bytes inspected from `Shell_TrayWnd` (`SHELLTRAYDATA` is ~964 B).
const MAX_COPYDATA_INSPECT_LEN: usize = 4096;
/// Maximum time the sender thread retries initial `CreateFileW` connection before signaling error.
const PIPE_CONNECT_TIMEOUT: Duration = Duration::from_millis(2000);

static SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);
static SUBCLASS_REMOVED: AtomicBool = AtomicBool::new(true);
static DETACH_MSG: AtomicU32 = AtomicU32::new(0);
static DESTROY_EVENT_RAW: AtomicUsize = AtomicUsize::new(0);
static SUBCLASS_REMOVED_EVENT_RAW: AtomicUsize = AtomicUsize::new(0);
static IN_FLIGHT_CALLBACKS: AtomicU32 = AtomicU32::new(0);
static ACTIVE_QUEUE: Mutex<Option<Arc<EventQueue>>> = Mutex::new(None);

/// RAII counter tracking live executions inside DLL callbacks (`tray_tap_getmsg_proc` /
/// `tray_tap_subclass_proc`) so Watchdog waits until zero frames remain in DLL code pages.
pub struct InFlightGuard;

impl InFlightGuard {
    #[inline]
    pub fn enter() -> Self {
        IN_FLIGHT_CALLBACKS.fetch_add(1, Ordering::AcqRel);
        Self
    }
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        IN_FLIGHT_CALLBACKS.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Returns the number of threads currently inside our exported/subclass callbacks.
#[inline]
pub fn in_flight_callbacks() -> u32 {
    IN_FLIGHT_CALLBACKS.load(Ordering::Acquire)
}

/// Returns `true` once `RemoveWindowSubclass` has completed on `Shell_TrayWnd`'s thread.
#[inline]
pub fn is_subclass_removed() -> bool {
    SUBCLASS_REMOVED.load(Ordering::Acquire)
}

/// Marks shutdown in progress so `tray_tap_subclass_proc` self-detaches on its next message.
#[inline]
pub fn begin_shutdown() {
    SHUTTING_DOWN.store(true, Ordering::Release);
}

/// Installs global runtime state prior to calling `SetWindowSubclass`.
pub fn install_runtime_state(
    detach_msg: u32,
    destroy_event_raw: HANDLE,
    subclass_removed_event_raw: HANDLE,
    queue: Arc<EventQueue>,
) {
    SHUTTING_DOWN.store(false, Ordering::Release);
    SUBCLASS_REMOVED.store(false, Ordering::Release);
    DETACH_MSG.store(detach_msg, Ordering::Release);
    DESTROY_EVENT_RAW.store(destroy_event_raw.0 as usize, Ordering::Release);
    SUBCLASS_REMOVED_EVENT_RAW.store(subclass_removed_event_raw.0 as usize, Ordering::Release);
    if let Ok(mut guard) = ACTIVE_QUEUE.lock() {
        *guard = Some(queue);
    }
}

/// Clears global runtime pointers strictly AFTER `RemoveWindowSubclass` and callback quiescence.
pub fn clear_runtime_state() {
    DESTROY_EVENT_RAW.store(0, Ordering::Release);
    SUBCLASS_REMOVED_EVENT_RAW.store(0, Ordering::Release);
    DETACH_MSG.store(0, Ordering::Release);
    if let Ok(mut guard) = ACTIVE_QUEUE.lock() {
        *guard = None;
    }
}

/// Bounded non-blocking event queue (256 slots) bridging `Shell_TrayWnd` UI thread and sender.
pub struct EventQueue {
    inner: Mutex<QueueInner>,
    cv: Condvar,
}

struct QueueInner {
    items: VecDeque<TapNotifyIcon>,
    stopped: bool,
    detach_reason: Option<DetachReason>,
    dropped_count: u64,
}

/// Outcome of blocking pop on the sender thread.
pub enum QueuePop {
    Item(TapNotifyIcon),
    Stopped(Option<DetachReason>),
}

impl EventQueue {
    /// Creates an empty 256-slot bounded queue.
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(QueueInner {
                items: VecDeque::with_capacity(QUEUE_CAPACITY),
                stopped: false,
                detach_reason: None,
                dropped_count: 0,
            }),
            cv: Condvar::new(),
        }
    }

    /// Non-blocking enqueue safe to call from `Shell_TrayWnd`'s UI thread (`try_lock` only).
    ///
    /// When full (`len == 256`), evicts the oldest `NIM_MODIFY` entry first (preserving
    /// `NIM_ADD`/`NIM_DELETE`/`NIM_SETVERSION`), falling back to evicting the front entry.
    pub fn try_push(&self, item: TapNotifyIcon) -> bool {
        let Ok(mut guard) = self.inner.try_lock() else {
            return false;
        };
        if guard.stopped {
            return false;
        }
        if guard.items.len() >= QUEUE_CAPACITY {
            if let Some(mod_idx) = guard.items.iter().position(|e| e.dw_message == NIM_MODIFY) {
                let _ = guard.items.remove(mod_idx);
            } else {
                let _ = guard.items.pop_front();
            }
            guard.dropped_count = guard.dropped_count.saturating_add(1);
        }
        guard.items.push_back(item);
        drop(guard);
        self.cv.notify_one();
        true
    }

    /// Blocks the background sender thread until either an item arrives or shutdown is signaled.
    pub fn pop_blocking(&self) -> QueuePop {
        let mut guard = match self.inner.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        loop {
            if guard.stopped {
                return QueuePop::Stopped(guard.detach_reason);
            }
            if let Some(item) = guard.items.pop_front() {
                return QueuePop::Item(item);
            }
            guard = match self.cv.wait(guard) {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
        }
    }

    /// Signals the sender thread to exit with `reason`.
    pub fn stop(&self, reason: DetachReason) {
        let mut guard = match self.inner.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.stopped = true;
        guard.detach_reason = Some(reason);
        drop(guard);
        self.cv.notify_all();
    }

    /// Returns `true` once [`Self::stop`] has been called.
    pub fn is_stopped(&self) -> bool {
        match self.inner.lock() {
            Ok(g) => g.stopped,
            Err(poisoned) => poisoned.into_inner().stopped,
        }
    }

    /// Number of overflow-dropped items (for diagnostics / unit tests).
    #[cfg(test)]
    pub fn dropped_count(&self) -> u64 {
        match self.inner.lock() {
            Ok(g) => g.dropped_count,
            Err(poisoned) => poisoned.into_inner().dropped_count,
        }
    }
}

impl Default for EventQueue {
    fn default() -> Self {
        Self::new()
    }
}

/// Read-only `Shell_TrayWnd` subclass procedure installed on `tray_tid`.
///
/// # Safety
/// Must only be invoked by Windows `comctl32` window subclass dispatch on `Shell_TrayWnd`'s
/// owning UI thread with valid Win32 window message parameters (`hwnd`, `msg`, `wparam`, `lparam`).
pub unsafe extern "system" fn tray_tap_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    uid_subclass: usize,
    _dw_ref_data: usize,
) -> LRESULT {
    let _guard = InFlightGuard::enter();

    let _ = catch_unwind(AssertUnwindSafe(|| {
        let detach_msg = DETACH_MSG.load(Ordering::Acquire);
        let is_destroy = msg == WM_DESTROY || msg == WM_NCDESTROY;
        let should_detach = SHUTTING_DOWN.load(Ordering::Acquire)
            || is_destroy
            || (detach_msg != 0 && msg == detach_msg);

        if should_detach {
            if is_destroy {
                signal_raw_event(&DESTROY_EVENT_RAW);
            }
            remove_self_subclass(hwnd, uid_subclass);
            return;
        }

        if msg == WM_COPYDATA {
            observe_wm_copydata(lparam);
        }
    }));

    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

fn remove_self_subclass(hwnd: HWND, uid_subclass: usize) {
    if !SUBCLASS_REMOVED.swap(true, Ordering::AcqRel) {
        unsafe {
            let _ = RemoveWindowSubclass(hwnd, Some(tray_tap_subclass_proc), uid_subclass);
        }
    }
    signal_raw_event(&SUBCLASS_REMOVED_EVENT_RAW);
}

fn signal_raw_event(slot: &AtomicUsize) {
    let raw = slot.load(Ordering::Acquire);
    if raw != 0 {
        unsafe {
            let _ = SetEvent(HANDLE(raw as *mut c_void));
        }
    }
}

fn observe_wm_copydata(lparam: LPARAM) {
    let cds_ptr = lparam.0 as *const COPYDATASTRUCT;
    if cds_ptr.is_null() {
        return;
    }
    // SAFETY: Win32 guarantees `lparam` points to a valid `COPYDATASTRUCT` during `WM_COPYDATA`.
    let cds = unsafe { &*cds_ptr };
    if cds.dwData != 1 || cds.lpData.is_null() {
        return;
    }
    let cb = cds.cbData as usize;
    if cb < SHELL_TRAY_MIN_LEN {
        return;
    }
    let len = cb.min(MAX_COPYDATA_INSPECT_LEN);
    // SAFETY: `cds.lpData` is valid for `cds.cbData` bytes for the duration of `WM_COPYDATA`.
    let slice = unsafe { std::slice::from_raw_parts(cds.lpData as *const u8, len) };

    let Some(parsed) = parse_shell_tray_data(slice) else {
        return;
    };
    if parsed.dw_message == NIM_SETFOCUS {
        return;
    }

    // Extract RGBA pixels synchronously on `tray_tid` before `DefSubclassProc` while `hIcon` is
    // live, without ever destroying the caller's `HICON`.
    let icon = if (parsed.u_flags & NIF_ICON) != 0 && parsed.raw_hicon != 0 {
        extract_hicon_rgba(parsed.raw_hicon).map(|ic| (ic.width, ic.height, ic.rgba))
    } else {
        None
    };

    let event = TapNotifyIcon::from_parsed(parsed, icon);

    // Non-blocking lock acquisition: if contended, drop the sample rather than stalling explorer.
    let Ok(queue_guard) = ACTIVE_QUEUE.try_lock() else {
        return;
    };
    if let Some(queue) = queue_guard.as_ref() {
        let _ = queue.try_push(event);
    }
}

/// Configuration for the background named-pipe sender thread.
pub struct SenderConfig {
    pub pipe_name_wide_nul: Vec<u16>,
    pub explorer_pid: u32,
    pub tray_tid: u32,
    pub target_hwnd: i64,
    pub queue: Arc<EventQueue>,
    pub pipe_error_event_raw: usize,
}

/// Spawns the background named-pipe writer thread that connects to the host pipe, sends `Hello`,
/// and streams queued `NotifyIcon` frames without ever blocking `explorer.exe`'s UI thread.
pub fn spawn_sender_thread(cfg: SenderConfig) -> Option<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name("tray-tap-sender".into())
        .spawn(move || {
            let _ = catch_unwind(AssertUnwindSafe(move || {
                run_sender_loop(cfg);
            }));
        })
        .ok()
}

fn run_sender_loop(cfg: SenderConfig) {
    let Some(pipe) = connect_named_pipe(&cfg.pipe_name_wide_nul, &cfg.queue) else {
        if !cfg.queue.is_stopped() {
            signal_raw_handle(cfg.pipe_error_event_raw);
        }
        return;
    };

    let mut seq: u32 = 1;
    let mut deduper = SlotDeduper::new();
    let hello = TapFrame::Hello(TapHello {
        explorer_pid: cfg.explorer_pid,
        tray_tid: cfg.tray_tid,
        tray_hwnd: cfg.target_hwnd,
        dll_abi_flags: ABI_FLAG_DUAL_BG_RGBA | ABI_FLAG_WATCHDOG_ACTIVE,
    });
    if let Ok(bytes) = encode_frame(seq, &hello) {
        if !write_all_pipe(&pipe, &bytes) {
            if !cfg.queue.is_stopped() {
                signal_raw_handle(cfg.pipe_error_event_raw);
            }
            return;
        }
    } else {
        signal_raw_handle(cfg.pipe_error_event_raw);
        return;
    }

    loop {
        match cfg.queue.pop_blocking() {
            QueuePop::Item(ev) => {
                let Some(filtered) = deduper.filter_outbound(ev) else {
                    continue;
                };
                seq = next_seq(seq);
                if let Ok(bytes) = encode_frame(seq, &TapFrame::NotifyIcon(filtered))
                    && !write_all_pipe(&pipe, &bytes)
                {
                    if !cfg.queue.is_stopped() {
                        signal_raw_handle(cfg.pipe_error_event_raw);
                    }
                    return;
                }
            }
            QueuePop::Stopped(reason) => {
                if let Some(r @ (DetachReason::HostStopEvent | DetachReason::TrayWindowDestroyed)) =
                    reason
                {
                    seq = next_seq(seq);
                    if let Ok(bytes) = encode_frame(seq, &TapFrame::Detached(r)) {
                        let _ = write_all_pipe(&pipe, &bytes);
                    }
                }
                return;
            }
        }
    }
}

const MAX_TRACKED_SLOTS: usize = 256;
const MEANINGFUL_MODIFY_FLAGS: u32 = NIF_ICON | NIF_TIP | NIF_MESSAGE | NIF_STATE | NIF_INFO;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum SlotKey {
    Guid([u8; 16]),
    HwndUid(i64, u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum CachedIconState {
    Unknown,
    Blank,
    Visible {
        width: u16,
        height: u16,
        rgba: Vec<u8>,
    },
}

impl CachedIconState {
    fn from_event(ev: &TapNotifyIcon) -> Self {
        if (ev.u_flags & NIF_ICON) == 0 {
            return Self::Unknown;
        }
        match ev.icon_rgba.as_ref() {
            Some(rgba) => Self::Visible {
                width: ev.icon_width,
                height: ev.icon_height,
                rgba: rgba.clone(),
            },
            None => Self::Blank,
        }
    }

    fn matches_event(&self, ev: &TapNotifyIcon) -> bool {
        match (self, ev.icon_rgba.as_deref()) {
            (Self::Blank, None) => true,
            (
                Self::Visible {
                    width,
                    height,
                    rgba,
                },
                Some(ev_rgba),
            ) => *width == ev.icon_width && *height == ev.icon_height && rgba.as_slice() == ev_rgba,
            _ => false,
        }
    }
}

#[derive(Clone, Debug)]
struct CachedSlot {
    owner_hwnd: i64,
    uid: u32,
    guid: Option<[u8; 16]>,
    icon: CachedIconState,
    tip: Option<String>,
    callback_message: Option<u32>,
    dw_state: u32,
    has_dw_state: bool,
}

impl CachedSlot {
    fn from_event(ev: &TapNotifyIcon) -> Self {
        let (dw_state, has_dw_state) = if (ev.u_flags & NIF_STATE) != 0 {
            (ev.dw_state & ev.dw_state_mask, true)
        } else {
            (0, false)
        };
        Self {
            owner_hwnd: ev.owner_hwnd,
            uid: ev.uid,
            guid: ev.guid,
            icon: CachedIconState::from_event(ev),
            tip: ((ev.u_flags & NIF_TIP) != 0).then(|| ev.tip.clone()),
            callback_message: ((ev.u_flags & NIF_MESSAGE) != 0 && ev.u_callback_message != 0)
                .then_some(ev.u_callback_message),
            dw_state,
            has_dw_state,
        }
    }
}

/// Sender-thread-local per-slot cache that strips unchanged `NIF_ICON`/metadata fields from
/// repetitive `NIM_MODIFY` updates and drops completely redundant frames before NamedPipe I/O.
struct SlotDeduper {
    slots: HashMap<SlotKey, CachedSlot>,
}

impl SlotDeduper {
    fn new() -> Self {
        Self {
            slots: HashMap::new(),
        }
    }

    fn find_existing_key(&self, owner_hwnd: i64, uid: u32, guid: Option<[u8; 16]>) -> Option<SlotKey> {
        if let Some(g) = guid {
            let gk = SlotKey::Guid(g);
            if self.slots.contains_key(&gk) {
                return Some(gk);
            }
        }
        let hk = SlotKey::HwndUid(owner_hwnd, uid);
        if self.slots.contains_key(&hk) {
            return Some(hk);
        }
        if owner_hwnd != 0 {
            for (k, v) in &self.slots {
                if v.owner_hwnd == owner_hwnd && v.uid == uid {
                    return Some(*k);
                }
            }
        }
        None
    }

    fn insert_fresh(&mut self, ev: &TapNotifyIcon) {
        if let Some(g) = ev.guid {
            self.slots.remove(&SlotKey::HwndUid(ev.owner_hwnd, ev.uid));
            let key = SlotKey::Guid(g);
            if !self.slots.contains_key(&key) && self.slots.len() >= MAX_TRACKED_SLOTS {
                self.slots.clear();
            }
            self.slots.insert(key, CachedSlot::from_event(ev));
        } else {
            if let Some(existing_key) = self.find_existing_key(ev.owner_hwnd, ev.uid, None) {
                if let Some(slot) = self.slots.get_mut(&existing_key) {
                    *slot = CachedSlot::from_event(ev);
                }
                return;
            }
            let key = SlotKey::HwndUid(ev.owner_hwnd, ev.uid);
            if !self.slots.contains_key(&key) && self.slots.len() >= MAX_TRACKED_SLOTS {
                self.slots.clear();
            }
            self.slots.insert(key, CachedSlot::from_event(ev));
        }
    }

    fn remove_slot(&mut self, owner_hwnd: i64, uid: u32, guid: Option<[u8; 16]>) {
        if let Some(g) = guid {
            self.slots.remove(&SlotKey::Guid(g));
        }
        self.slots.remove(&SlotKey::HwndUid(owner_hwnd, uid));
        if owner_hwnd != 0 {
            self.slots
                .retain(|_, v| !(v.owner_hwnd == owner_hwnd && v.uid == uid));
        }
    }

    fn filter_outbound(&mut self, mut ev: TapNotifyIcon) -> Option<TapNotifyIcon> {
        if ev.dw_message == NIM_SETFOCUS {
            return None;
        }
        if ev.dw_message == NIM_DELETE {
            self.remove_slot(ev.owner_hwnd, ev.uid, ev.guid);
            return Some(ev);
        }
        if ev.dw_message == NIM_ADD {
            self.insert_fresh(&ev);
            return Some(ev);
        }
        if ev.dw_message != NIM_MODIFY {
            return Some(ev);
        }

        let Some(existing_key) = self.find_existing_key(ev.owner_hwnd, ev.uid, ev.guid) else {
            self.insert_fresh(&ev);
            return Some(ev);
        };

        // Promote `HwndUid` entry to `Guid` if the slot later supplies a GUID.
        let active_key = match (existing_key, ev.guid) {
            (SlotKey::HwndUid(..), Some(g)) => {
                let target = SlotKey::Guid(g);
                if let Some(slot) = self.slots.remove(&existing_key) {
                    self.slots.insert(target, slot);
                }
                target
            }
            _ => existing_key,
        };

        let Some(prev) = self.slots.get_mut(&active_key) else {
            self.insert_fresh(&ev);
            return Some(ev);
        };

        if ev.owner_hwnd != 0 {
            prev.owner_hwnd = ev.owner_hwnd;
        }
        if ev.uid != 0 || prev.uid == 0 {
            prev.uid = ev.uid;
        }

        if (ev.u_flags & NIF_ICON) != 0 {
            if prev.icon.matches_event(&ev) {
                // MUST strip `NIF_ICON` whenever `icon_rgba` is omitted: host `apply_tap_event`
                // interprets `NIF_ICON` with `icon_rgba == None` as an intentional blank blink frame.
                ev.u_flags &= !NIF_ICON;
                ev.icon_width = 0;
                ev.icon_height = 0;
                ev.icon_rgba = None;
            } else {
                prev.icon = CachedIconState::from_event(&ev);
            }
        }

        if (ev.u_flags & NIF_TIP) != 0 {
            if prev.tip.as_deref() == Some(ev.tip.as_str()) {
                ev.u_flags &= !NIF_TIP;
                ev.tip.clear();
            } else {
                prev.tip = Some(ev.tip.clone());
            }
        }

        if (ev.u_flags & NIF_MESSAGE) != 0 {
            if ev.u_callback_message == 0 || prev.callback_message == Some(ev.u_callback_message) {
                ev.u_flags &= !NIF_MESSAGE;
                ev.u_callback_message = 0;
            } else {
                prev.callback_message = Some(ev.u_callback_message);
            }
        }

        if (ev.u_flags & NIF_STATE) != 0 {
            let next_state =
                (prev.dw_state & !ev.dw_state_mask) | (ev.dw_state & ev.dw_state_mask);
            if prev.has_dw_state && next_state == prev.dw_state {
                ev.u_flags &= !NIF_STATE;
                ev.dw_state = 0;
                ev.dw_state_mask = 0;
            } else {
                prev.dw_state = next_state;
                prev.has_dw_state = true;
            }
        }

        let guid_newly_added = ev.guid.is_some() && prev.guid != ev.guid;
        if guid_newly_added {
            prev.guid = ev.guid;
        }

        if (ev.u_flags & MEANINGFUL_MODIFY_FLAGS) == 0 && !guid_newly_added {
            return None;
        }

        Some(ev)
    }
}

#[inline]
fn next_seq(prev: u32) -> u32 {
    let n = prev.wrapping_add(1);
    if n == 0 { 1 } else { n }
}

fn signal_raw_handle(raw: usize) {
    if raw != 0 {
        unsafe {
            let _ = SetEvent(HANDLE(raw as *mut c_void));
        }
    }
}

fn connect_named_pipe(pipe_name_wide_nul: &[u16], queue: &EventQueue) -> Option<OwnedHandle> {
    if !pipe_name_wide_nul.ends_with(&[0]) {
        return None;
    }
    let deadline = Instant::now() + PIPE_CONNECT_TIMEOUT;
    loop {
        if queue.is_stopped() {
            return None;
        }
        let open = unsafe {
            CreateFileW(
                PCWSTR(pipe_name_wide_nul.as_ptr()),
                GENERIC_WRITE.0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        };
        if let Ok(raw) = open
            && let Some(owned) = OwnedHandle::from_raw(raw)
        {
            return Some(owned);
        }
        if Instant::now() >= deadline {
            return None;
        }
        let err = unsafe { GetLastError() };
        if err == ERROR_PIPE_BUSY {
            let _ = unsafe { WaitNamedPipeW(PCWSTR(pipe_name_wide_nul.as_ptr()), 50) };
        } else {
            std::thread::sleep(Duration::from_millis(25));
        }
    }
}

fn write_all_pipe(pipe: &OwnedHandle, mut data: &[u8]) -> bool {
    while !data.is_empty() {
        let mut written: u32 = 0;
        let ok = unsafe { WriteFile(pipe.raw(), Some(data), Some(&mut written), None) };
        if ok.is_err() || written == 0 {
            return false;
        }
        data = &data[written as usize..];
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{NIM_ADD, NIM_DELETE, NIM_SETVERSION};

    fn make_event(dw_message: u32, uid: u32) -> TapNotifyIcon {
        TapNotifyIcon {
            dw_message,
            uid,
            owner_hwnd: 0x1000,
            u_flags: 0,
            u_callback_message: 0,
            dw_state: 0,
            dw_state_mask: 0,
            u_timeout_or_version: 0,
            dw_info_flags: 0,
            guid: None,
            icon_width: 0,
            icon_height: 0,
            tip: String::new(),
            info: String::new(),
            info_title: String::new(),
            icon_rgba: None,
        }
    }

    #[test]
    fn bounded_queue_256_evicts_oldest_modify_before_add_delete_and_never_blocks() {
        let q = EventQueue::new();
        assert!(q.try_push(make_event(NIM_ADD, 1)));
        assert!(q.try_push(make_event(NIM_MODIFY, 2)));
        assert!(q.try_push(make_event(NIM_SETVERSION, 3)));
        for uid in 4..=(QUEUE_CAPACITY as u32) {
            assert!(q.try_push(make_event(NIM_MODIFY, uid)));
        }
        assert_eq!(q.dropped_count(), 0);

        // 257th push must NOT block; it must evict the oldest NIM_MODIFY (uid=2), keeping
        // NIM_ADD (uid=1) and NIM_SETVERSION (uid=3).
        assert!(q.try_push(make_event(NIM_DELETE, 999)));
        assert_eq!(q.dropped_count(), 1);

        let mut popped = Vec::with_capacity(QUEUE_CAPACITY);
        for _ in 0..QUEUE_CAPACITY {
            match q.pop_blocking() {
                QueuePop::Item(ev) => popped.push((ev.dw_message, ev.uid)),
                QueuePop::Stopped(_) => panic!("unexpected stop"),
            }
        }
        assert_eq!(popped.len(), QUEUE_CAPACITY);
        assert_eq!(popped[0], (NIM_ADD, 1), "NIM_ADD must be preserved");
        assert_eq!(
            popped[1],
            (NIM_SETVERSION, 3),
            "oldest NIM_MODIFY (uid=2) should be evicted first"
        );
        assert_eq!(
            popped[QUEUE_CAPACITY - 1],
            (NIM_DELETE, 999),
            "newest event must be enqueued"
        );
    }

    #[test]
    fn bounded_queue_evicts_front_when_no_modify_present_and_stops_cleanly() {
        let q = EventQueue::new();
        for uid in 1..=(QUEUE_CAPACITY as u32) {
            assert!(q.try_push(make_event(NIM_ADD, uid)));
        }
        // Full of NIM_ADD: overflow evicts front (uid=1) without blocking.
        assert!(q.try_push(make_event(NIM_ADD, 999)));
        assert_eq!(q.dropped_count(), 1);

        match q.pop_blocking() {
            QueuePop::Item(first) => assert_eq!(first.uid, 2),
            QueuePop::Stopped(_) => panic!("unexpected stop"),
        }

        q.stop(DetachReason::HostStopEvent);
        assert!(!q.try_push(make_event(NIM_ADD, 1000)));
        match q.pop_blocking() {
            QueuePop::Stopped(Some(DetachReason::HostStopEvent)) => {}
            _ => panic!("expected Stopped(HostStopEvent)"),
        }
    }

    fn make_icon_modify(uid: u32, rgba: Option<Vec<u8>>, tip: &str) -> TapNotifyIcon {
        let (w, h) = match rgba.as_ref() {
            Some(buf) => {
                debug_assert_eq!(buf.len(), 16);
                (2, 2)
            }
            None => (0, 0),
        };
        TapNotifyIcon {
            dw_message: NIM_MODIFY,
            uid,
            owner_hwnd: 0x2000,
            u_flags: NIF_ICON | NIF_TIP | NIF_MESSAGE,
            u_callback_message: 0x0501,
            dw_state: 0,
            dw_state_mask: 0,
            u_timeout_or_version: 0,
            dw_info_flags: 0,
            guid: None,
            icon_width: w,
            icon_height: h,
            tip: tip.to_string(),
            info: String::new(),
            info_title: String::new(),
            icon_rgba: rgba,
        }
    }

    #[test]
    fn slot_deduper_suppresses_identical_ticks_and_strips_unchanged_icon_rgba() {
        let mut deduper = SlotDeduper::new();
        let red = vec![255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255];

        let mut add = make_icon_modify(1, Some(red.clone()), "CPU 10%");
        add.dw_message = NIM_ADD;
        assert!(deduper.filter_outbound(add).is_some());

        // Identical 1 Hz tick -> suppressed completely.
        let dup = make_icon_modify(1, Some(red.clone()), "CPU 10%");
        assert!(deduper.filter_outbound(dup).is_none());

        // Tooltip changed while icon is identical -> strips NIF_ICON + pixels, preserves tip.
        let tip_only = make_icon_modify(1, Some(red.clone()), "CPU 11%");
        let filtered = deduper
            .filter_outbound(tip_only)
            .expect("tip change must emit");
        assert_eq!(filtered.u_flags & NIF_ICON, 0);
        assert_eq!(filtered.u_flags & NIF_TIP, NIF_TIP);
        assert_eq!(filtered.u_flags & NIF_MESSAGE, 0);
        assert!(filtered.icon_rgba.is_none());
        assert_eq!(filtered.icon_width, 0);
        assert_eq!(filtered.icon_height, 0);
        assert_eq!(filtered.tip, "CPU 11%");
    }

    #[test]
    fn slot_deduper_preserves_blink_transitions_balloons_and_delete_resets() {
        let mut deduper = SlotDeduper::new();
        let red = vec![255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255];

        // First NIM_MODIFY for pre-existing tray icon hydrates full state.
        let first = make_icon_modify(7, Some(red.clone()), "WeChat");
        assert!(deduper.filter_outbound(first).is_some());

        // Visible -> Blank blink-off keeps NIF_ICON + None.
        let mut blank = make_icon_modify(7, None, "WeChat");
        blank.u_flags = NIF_ICON | NIF_TIP;
        let out_blank = deduper
            .filter_outbound(blank.clone())
            .expect("Visible->Blank must emit");
        assert_eq!(out_blank.u_flags & NIF_ICON, NIF_ICON);
        assert!(out_blank.icon_rgba.is_none());
        assert_eq!(out_blank.u_flags & NIF_TIP, 0);

        // Repeat Blank -> suppressed.
        assert!(deduper.filter_outbound(blank).is_none());

        // Blank -> Visible restores full pixels.
        let mut back = make_icon_modify(7, Some(red.clone()), "WeChat");
        back.u_flags = NIF_ICON | NIF_TIP;
        let out_back = deduper.filter_outbound(back).expect("Blank->Visible must emit");
        assert_eq!(out_back.u_flags & NIF_ICON, NIF_ICON);
        assert_eq!(out_back.icon_rgba.as_deref(), Some(red.as_slice()));

        // Balloon notifications (including empty withdraw) must never be dropped.
        let mut balloon = make_icon_modify(7, Some(red.clone()), "WeChat");
        balloon.u_flags = NIF_INFO;
        balloon.info = "New message".to_string();
        balloon.info_title = "WeChat".to_string();
        let out_balloon = deduper.filter_outbound(balloon).expect("NIF_INFO must pass");
        assert_eq!(out_balloon.u_flags & NIF_INFO, NIF_INFO);

        let mut withdraw = make_icon_modify(7, None, "WeChat");
        withdraw.u_flags = NIF_INFO;
        assert!(
            deduper.filter_outbound(withdraw).is_some(),
            "empty-body NIF_INFO withdraw must pass"
        );

        // NIM_SETFOCUS is always dropped.
        let mut focus = make_event(NIM_SETFOCUS, 7);
        focus.owner_hwnd = 0x2000;
        assert!(deduper.filter_outbound(focus).is_none());

        // NIM_DELETE clears cache so next NIM_MODIFY sends full state again.
        let mut del = make_event(NIM_DELETE, 7);
        del.owner_hwnd = 0x2000;
        assert!(deduper.filter_outbound(del).is_some());

        let rehydrate = make_icon_modify(7, Some(red.clone()), "WeChat");
        let out_rehydrate = deduper
            .filter_outbound(rehydrate)
            .expect("post-delete NIM_MODIFY must send full icon");
        assert_eq!(out_rehydrate.u_flags & NIF_ICON, NIF_ICON);
        assert_eq!(out_rehydrate.icon_rgba.as_deref(), Some(red.as_slice()));
    }
}

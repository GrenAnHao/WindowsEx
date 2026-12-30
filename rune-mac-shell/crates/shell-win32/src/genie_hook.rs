//! Win32 Genie minimize capture hook (`WH_MOUSE_LL` -> `SendMessageTimeoutW(WM_NCHITTEST)`),
//! `PrintWindow` BGRA snapshot capture with bounded WIC PNG disk cache, and reversible
//! `SPI_SETANIMATION` suppression backed by [`crate::explorer_guard::emergency_restore_all`].

#[path = "genie_hook_support/snapshot.rs"]
mod snapshot;
#[path = "genie_hook_support/snapshot_cache.rs"]
mod snapshot_cache;
#[path = "genie_hook_support/window_rect.rs"]
mod window_rect;

use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    ANIMATIONINFO, CHILDID_SELF, CallNextHookEx, DispatchMessageW, EVENT_SYSTEM_MINIMIZESTART,
    GA_ROOT, GWL_EXSTYLE, GWL_STYLE, GetAncestor, GetMessageW, GetWindowLongPtrW, GetWindowRect,
    GetWindowThreadProcessId, HHOOK, HOOKPROC, HTCLIENT, HTMINBUTTON, IsIconic, IsWindow, MSG,
    MSLLHOOKSTRUCT, OBJID_WINDOW, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, SMTO_ABORTIFHUNG,
    SPI_GETANIMATION, SPI_SETANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SendMessageTimeoutW,
    SetWindowsHookExW, SystemParametersInfoW, UnhookWindowsHookEx, WH_MOUSE_LL,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_NCHITTEST,
    WM_QUIT, WS_CAPTION, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    WS_MINIMIZEBOX, WindowFromPoint,
};

#[cfg(test)]
use windows::Win32::Graphics::Gdi::{BITMAPINFO, BITMAPINFOHEADER, CreateDIBSection, DIB_RGB_COLORS};

pub use crate::genie_guards::{
    MinAnimateGuard, MinAnimateOps, MinAnimateState, MinAnimateSuppressor, Win32MinAnimateOps,
};
#[cfg(test)]
use crate::raii::{OwnedCompatDc, OwnedHBitmap, OwnedScreenDc, SelectedGdiObject};
use crate::window_tracker::{is_screenshot_overlay_class, is_shell_desktop_or_taskbar_class};
use crate::{Result, ShellWin32Error, utf16_slice_to_string};

pub use snapshot::{
    WindowBgraSnapshot, bgra_to_rgba_bytes, capture_window_bgra, capture_window_rgba_thumbnail,
    downscale_bgra_to_rgba_thumbnail, rgba_to_bgra_opaque,
};
#[cfg(test)]
use snapshot::{
    capture_dc_rect_bgra, capture_screen_rect_bgra, compute_print_window_crop,
    print_window_buffer_has_visible_content,
};
pub use snapshot_cache::{GenieSnapshotCache, is_live_window};
pub use window_rect::{
    query_resting_normal_rect_px, query_window_normal_rect_px, query_window_restore_rect,
};

const NCHITTEST_TIMEOUT_MS: u32 = 35;

static SYSTEM_MIN_ANIM_SUPPRESSED: AtomicBool = AtomicBool::new(false);
static SYSTEM_MIN_ANIM_PREVIOUS: AtomicI32 = AtomicI32::new(0);

type GenieHookDispatchSlot = (SyncSender<HookMouseEvent>, Arc<AtomicBool>);

static GENIE_HOOK_TX: OnceLock<std::sync::Mutex<Option<GenieHookDispatchSlot>>> = OnceLock::new();

fn hook_tx_slot() -> &'static std::sync::Mutex<Option<GenieHookDispatchSlot>> {
    GENIE_HOOK_TX.get_or_init(|| std::sync::Mutex::new(None))
}

#[derive(Debug, Clone, Copy)]
enum HookMouseEvent {
    Down(i32, i32),
    Up(i32, i32),
    WinEventMinimizeStart(isize),
    Shutdown,
}

/// Returns `true` while [`suppress_system_minimize_animation`] holds an active suppression of a
/// previously non-zero `ANIMATIONINFO.iMinAnimate`.
#[inline]
pub(crate) fn is_legacy_min_animate_suppressed() -> bool {
    SYSTEM_MIN_ANIM_SUPPRESSED.load(Ordering::Acquire)
}

/// Suppresses Windows' built-in zoom-rect minimize animation (`SPI_SETANIMATION`) silently
/// (`SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)`, zero broadcast, zero registry write), storing the
/// prior non-zero state for restoration.
///
/// **Zero-side-effect invariant:** When OS `ANIMATIONINFO.iMinAnimate` is already `0` (or the
/// `SPI_GETANIMATION` query fails), this degrades to a 100% no-op — issuing zero `SPI_SETANIMATION`
/// calls and never mutating `iMinAnimate` back to `1` on [`restore_system_minimize_animation`].
pub fn suppress_system_minimize_animation() {
    if SYSTEM_MIN_ANIM_SUPPRESSED
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    let mut ai = ANIMATIONINFO {
        cbSize: size_of::<ANIMATIONINFO>() as u32,
        iMinAnimate: 0,
    };
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETANIMATION,
            ai.cbSize,
            Some((&mut ai as *mut ANIMATIONINFO).cast::<c_void>()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_ok();
    if !ok || ai.iMinAnimate == 0 {
        SYSTEM_MIN_ANIM_PREVIOUS.store(0, Ordering::Release);
        SYSTEM_MIN_ANIM_SUPPRESSED.store(false, Ordering::Release);
        return;
    }
    SYSTEM_MIN_ANIM_PREVIOUS.store(ai.iMinAnimate, Ordering::Release);
    ai.iMinAnimate = 0;
    let updated = unsafe {
        SystemParametersInfoW(
            SPI_SETANIMATION,
            ai.cbSize,
            Some((&mut ai as *mut ANIMATIONINFO).cast::<c_void>()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_ok();
    if !updated {
        SYSTEM_MIN_ANIM_PREVIOUS.store(0, Ordering::Release);
        SYSTEM_MIN_ANIM_SUPPRESSED.store(false, Ordering::Release);
    }
}

/// Idempotently restores Windows' `SPI_SETANIMATION` state saved before
/// [`suppress_system_minimize_animation`], strictly as a silent no-op if the original value was
/// `0` or never modified. Always invoked from [`crate::explorer_guard::emergency_restore_all`].
pub fn restore_system_minimize_animation() {
    if !SYSTEM_MIN_ANIM_SUPPRESSED.swap(false, Ordering::AcqRel) {
        return;
    }
    let prev = SYSTEM_MIN_ANIM_PREVIOUS.swap(0, Ordering::AcqRel);
    if prev == 0 {
        return;
    }
    let mut ai = ANIMATIONINFO {
        cbSize: size_of::<ANIMATIONINFO>() as u32,
        iMinAnimate: prev,
    };
    let _ = unsafe {
        SystemParametersInfoW(
            SPI_SETANIMATION,
            ai.cbSize,
            Some((&mut ai as *mut ANIMATIONINFO).cast::<c_void>()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
}

/// Trigger payload fired when an external window starts minimizing via `HTMINBUTTON` or
/// `EVENT_SYSTEM_MINIMIZESTART`.
#[derive(Debug, Clone)]
pub struct GenieMinimizeTrigger {
    pub hwnd: isize,
    pub snapshot: Option<WindowBgraSnapshot>,
}

unsafe extern "system" fn genie_mouse_ll_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if code >= 0 && lparam.0 != 0 {
            let msg = wparam.0 as u32;
            if msg == WM_LBUTTONDOWN || msg == WM_LBUTTONUP {
                let ms = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
                let ev = if msg == WM_LBUTTONDOWN {
                    HookMouseEvent::Down(ms.pt.x, ms.pt.y)
                } else {
                    HookMouseEvent::Up(ms.pt.x, ms.pt.y)
                };
                if let Ok(guard) = hook_tx_slot().try_lock()
                    && let Some((tx, animations_disabled)) = guard.as_ref()
                    && !animations_disabled.load(Ordering::Acquire)
                {
                    let _ = tx.try_send(ev);
                }
            }
        }
    }));
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

unsafe extern "system" fn genie_minimize_winevent_proc(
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
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if event != EVENT_SYSTEM_MINIMIZESTART {
            return;
        }
        let mut pid: u32 = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        if pid == 0 || pid == crate::window_tracker::current_process_id_cached() {
            return;
        }
        if unsafe { GetAncestor(hwnd, GA_ROOT) } != hwnd {
            return;
        }
        if let Ok(guard) = hook_tx_slot().try_lock()
            && let Some((tx, animations_disabled)) = guard.as_ref()
            && !animations_disabled.load(Ordering::Acquire)
        {
            let _ = tx.try_send(HookMouseEvent::WinEventMinimizeStart(hwnd.0 as isize));
        }
    }));
}

fn query_nchittest_at(hwnd: HWND, x: i32, y: i32) -> Option<isize> {
    let packed_lparam = (((y as i16 as u16 as u32) << 16) | (x as i16 as u16 as u32)) as isize;
    let mut hit_res: usize = 0;
    let res = unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_NCHITTEST,
            WPARAM(0),
            LPARAM(packed_lparam),
            SMTO_ABORTIFHUNG,
            NCHITTEST_TIMEOUT_MS,
            Some(&mut hit_res),
        )
    };
    if res.0 != 0 {
        Some(hit_res as isize)
    } else {
        None
    }
}

fn root_window_class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let len = unsafe { windows::Win32::UI::WindowsAndMessaging::GetClassNameW(hwnd, &mut buf) };
    if len <= 0 {
        String::new()
    } else {
        utf16_slice_to_string(&buf[..len as usize])
    }
}

fn is_eligible_root_window(root: HWND, self_pid: u32) -> bool {
    if crate::window_tracker::is_screenshot_overlay_active_hint()
        || root.0.is_null()
        || !unsafe { IsWindow(Some(root)) }.as_bool()
    {
        return false;
    }
    let style = unsafe { GetWindowLongPtrW(root, GWL_STYLE) } as u32;
    let ex_style = unsafe { GetWindowLongPtrW(root, GWL_EXSTYLE) } as u32;
    let borderless_non_minimizable_topmost =
        (style & (WS_CAPTION.0 | WS_MINIMIZEBOX.0)) == 0 && (ex_style & WS_EX_TOPMOST.0) != 0;
    if (ex_style & (WS_EX_TOOLWINDOW.0 | WS_EX_TRANSPARENT.0)) != 0
        || borderless_non_minimizable_topmost
    {
        return false;
    }
    let class = root_window_class_name(root);
    if is_shell_desktop_or_taskbar_class(&class) || is_screenshot_overlay_class(&class) {
        return false;
    }
    let mut pid = 0u32;
    unsafe {
        let _ = GetWindowThreadProcessId(root, Some(&mut pid));
    }
    pid != 0 && pid != self_pid
}

/// Fast-path geometric pre-filter restricting cross-process `WM_NCHITTEST` IPC strictly to
/// the top `56px * dpi` band inside the right `220px * dpi` or left `120px * dpi` caption-button
/// corners so grabs in the middle of a titlebar issue 0 `SendMessageTimeoutW` calls.
#[inline]
pub(crate) fn is_point_in_min_button_hotzone_for_dpi(
    x: i32,
    y: i32,
    rc_left: i32,
    rc_top: i32,
    rc_right: i32,
    rc_bottom: i32,
    dpi_scale: f32,
) -> bool {
    if rc_right <= rc_left || rc_bottom <= rc_top {
        return false;
    }
    let scale = dpi_scale.max(0.5);
    let top_band_px = (56.0 * scale).round() as i32;
    let right_edge_px = (220.0 * scale).round() as i32;
    let left_edge_px = (120.0 * scale).round() as i32;
    let caption_band_max_y = rc_top.saturating_add(top_band_px).min(rc_bottom);
    if x < rc_left || x >= rc_right || y < rc_top.saturating_sub(8) || y > caption_band_max_y {
        return false;
    }
    let in_right_cluster = x >= rc_right.saturating_sub(right_edge_px);
    let in_left_cluster = x < rc_left.saturating_add(left_edge_px);
    in_right_cluster || in_left_cluster
}

/// Narrower right-side geometric filter for custom-titlebar `HTCLIENT` minimize buttons
/// (e.g. QQNT / Electron / Chromium custom chrome). Excludes the left-side tab/menu cluster
/// and the rightmost close (`×`) button so normal tab/menu/close clicks never trigger
/// pre-minimize captures or OS animation suppression.
#[inline]
pub(crate) fn is_point_in_custom_min_button_hotzone_for_dpi(
    x: i32,
    y: i32,
    rc_left: i32,
    rc_top: i32,
    rc_right: i32,
    rc_bottom: i32,
    dpi_scale: f32,
) -> bool {
    if rc_right <= rc_left || rc_bottom <= rc_top {
        return false;
    }
    let scale = dpi_scale.max(0.5);
    let top_band_px = (48.0 * scale).round() as i32;
    let right_outer_px = (180.0 * scale).round() as i32;
    let close_margin_px = (28.0 * scale).round() as i32;
    let caption_band_max_y = rc_top.saturating_add(top_band_px).min(rc_bottom);
    if y < rc_top.saturating_sub(4) || y > caption_band_max_y {
        return false;
    }
    let min_x = rc_right.saturating_sub(right_outer_px).max(rc_left);
    let max_x = rc_right.saturating_sub(close_margin_px);
    x >= min_x && x < max_x
}

const CUSTOM_CAPTION_SNAPSHOT_TTL: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClickHotzoneTarget {
    None,
    MinButton(isize),
    CustomCaptionHotzone(isize),
}

fn classify_caption_hotzone_target(x: i32, y: i32, self_pid: u32) -> ClickHotzoneTarget {
    if crate::window_tracker::is_screenshot_overlay_active_hint() {
        return ClickHotzoneTarget::None;
    }
    let hit_hwnd = unsafe { WindowFromPoint(POINT { x, y }) };
    if hit_hwnd.0.is_null() {
        return ClickHotzoneTarget::None;
    }
    let root = unsafe { GetAncestor(hit_hwnd, GA_ROOT) };
    if !is_eligible_root_window(root, self_pid) {
        return ClickHotzoneTarget::None;
    }
    let mut rc = RECT::default();
    let mut has_rect = false;
    let mut scale = 1.0_f32;
    if unsafe { GetWindowRect(root, &mut rc) }.is_ok() {
        has_rect = true;
        let win_dpi = unsafe { GetDpiForWindow(root) };
        scale = if win_dpi == 0 {
            1.0
        } else {
            win_dpi as f32 / 96.0
        };
        if !is_point_in_min_button_hotzone_for_dpi(
            x, y, rc.left, rc.top, rc.right, rc.bottom, scale,
        ) {
            return ClickHotzoneTarget::None;
        }
    }
    match query_nchittest_at(root, x, y) {
        Some(ht) if ht == HTMINBUTTON as isize => ClickHotzoneTarget::MinButton(root.0 as isize),
        Some(ht) if ht == HTCLIENT as isize => {
            if !has_rect
                || !is_point_in_custom_min_button_hotzone_for_dpi(
                    x, y, rc.left, rc.top, rc.right, rc.bottom, scale,
                )
            {
                return ClickHotzoneTarget::None;
            }
            let style = unsafe { GetWindowLongPtrW(root, GWL_STYLE) } as u32;
            let ex_style = unsafe { GetWindowLongPtrW(root, GWL_EXSTYLE) } as u32;
            let large_enough = (rc.right - rc.left) >= 200 && (rc.bottom - rc.top) >= 120;
            if large_enough
                && (style & WS_MINIMIZEBOX.0) != 0
                && (ex_style & WS_EX_NOACTIVATE.0) == 0
                && !unsafe { IsIconic(root) }.as_bool()
            {
                ClickHotzoneTarget::CustomCaptionHotzone(root.0 as isize)
            } else {
                ClickHotzoneTarget::None
            }
        }
        _ => ClickHotzoneTarget::None,
    }
}

/// Internal Win32 hook operations abstraction so [`GenieHookWorkerCore`] can be unit-tested
/// deterministically (verifying 0 captures / 0 `WM_NCHITTEST` / 0 triggers when animations are disabled).
trait GenieHookWorkerOps {
    fn hit_test_min_button_root(&mut self, x: i32, y: i32) -> Option<isize>;
    fn hit_test_click_target(&mut self, x: i32, y: i32) -> ClickHotzoneTarget {
        match self.hit_test_min_button_root(x, y) {
            Some(hwnd) => ClickHotzoneTarget::MinButton(hwnd),
            None => ClickHotzoneTarget::None,
        }
    }
    fn capture_bgra(&mut self, hwnd: isize) -> Option<WindowBgraSnapshot>;
    fn is_min_button_or_iconic(&mut self, hwnd: isize, x: i32, y: i32) -> bool;
    fn is_eligible_root(&mut self, hwnd: isize) -> bool;
    /// Briefly suppresses native OS `iMinAnimate` zoom animation via a self-expiring timed pulse
    /// (acquires and immediately drops [`MinAnimateSuppressor::acquire_with_delay`]), guaranteeing
    /// OS `iMinAnimate` is always restored automatically even if no follow-up event arrives.
    fn pulse_min_animate_suppression(&mut self) {}
}

struct Win32GenieHookWorkerOps {
    self_pid: u32,
}

impl GenieHookWorkerOps for Win32GenieHookWorkerOps {
    fn hit_test_min_button_root(&mut self, x: i32, y: i32) -> Option<isize> {
        match classify_caption_hotzone_target(x, y, self.self_pid) {
            ClickHotzoneTarget::MinButton(hwnd) => Some(hwnd),
            _ => None,
        }
    }

    fn hit_test_click_target(&mut self, x: i32, y: i32) -> ClickHotzoneTarget {
        classify_caption_hotzone_target(x, y, self.self_pid)
    }

    fn capture_bgra(&mut self, hwnd: isize) -> Option<WindowBgraSnapshot> {
        capture_window_bgra(hwnd)
    }

    fn is_min_button_or_iconic(&mut self, hwnd: isize, x: i32, y: i32) -> bool {
        let root = HWND(hwnd as *mut c_void);
        let still_min_btn = query_nchittest_at(root, x, y) == Some(HTMINBUTTON as isize);
        let already_iconic = unsafe { IsIconic(root) }.as_bool();
        still_min_btn || already_iconic
    }

    fn is_eligible_root(&mut self, hwnd: isize) -> bool {
        is_eligible_root_window(HWND(hwnd as *mut c_void), self.self_pid)
    }

    fn pulse_min_animate_suppression(&mut self) {
        drop(MinAnimateSuppressor::acquire_with_delay(
            Duration::from_millis(180),
        ));
    }
}

struct GenieHookWorkerCore {
    animations_disabled: Arc<AtomicBool>,
    armed: Option<(isize, i32, i32, WindowBgraSnapshot)>,
    armed_custom: Option<(isize, i32, i32, WindowBgraSnapshot)>,
    pending_custom_snapshot: Option<(isize, WindowBgraSnapshot, Instant)>,
    recent_triggered: HashMap<isize, Instant>,
}

impl GenieHookWorkerCore {
    fn new(animations_disabled: Arc<AtomicBool>) -> Self {
        Self {
            animations_disabled,
            armed: None,
            armed_custom: None,
            pending_custom_snapshot: None,
            recent_triggered: HashMap::new(),
        }
    }

    fn clear_in_flight(&mut self) {
        self.armed = None;
        self.armed_custom = None;
        self.pending_custom_snapshot = None;
    }

    /// Processes one queued hook event. Returns `false` on [`HookMouseEvent::Shutdown`].
    ///
    /// **Zero-capture bypass invariant:** When `animations_disabled` is `true`, strictly skips
    /// `WindowFromPoint` / `WM_NCHITTEST` / `PrintWindow(PW_RENDERFULLCONTENT)` / `BitBlt`
    /// captures and Genie minimize callback invocations, clearing any in-flight `armed` state.
    fn handle_event<O, F>(&mut self, ev: HookMouseEvent, now: Instant, ops: &mut O, on_minimize: &F) -> bool
    where
        O: GenieHookWorkerOps,
        F: Fn(GenieMinimizeTrigger),
    {
        if matches!(ev, HookMouseEvent::Shutdown) {
            self.clear_in_flight();
            return false;
        }
        if self.animations_disabled.load(Ordering::Acquire) {
            self.clear_in_flight();
            return true;
        }

        self.recent_triggered
            .retain(|_, ts| now.saturating_duration_since(*ts) < Duration::from_secs(1));
        if self
            .pending_custom_snapshot
            .as_ref()
            .is_some_and(|(_, _, ts)| {
                now.saturating_duration_since(*ts) >= CUSTOM_CAPTION_SNAPSHOT_TTL
            })
        {
            self.pending_custom_snapshot = None;
        }

        match ev {
            HookMouseEvent::Down(x, y) => {
                self.armed = None;
                self.armed_custom = None;
                match ops.hit_test_click_target(x, y) {
                    ClickHotzoneTarget::MinButton(hwnd_raw) => {
                        self.armed = ops.capture_bgra(hwnd_raw).map(|s| (hwnd_raw, x, y, s));
                    }
                    ClickHotzoneTarget::CustomCaptionHotzone(hwnd_raw) => {
                        self.armed_custom = ops.capture_bgra(hwnd_raw).map(|s| (hwnd_raw, x, y, s));
                    }
                    ClickHotzoneTarget::None => {}
                }
            }
            HookMouseEvent::Up(x, y) => {
                if let Some((hwnd_raw, dx, dy, snap)) = self.armed_custom.take() {
                    let near = (x - dx).abs() <= 20 && (y - dy).abs() <= 20;
                    if near {
                        ops.pulse_min_animate_suppression();
                        self.pending_custom_snapshot = Some((hwnd_raw, snap, now));
                    }
                }
                if let Some((hwnd_raw, dx, dy, snap)) = self.armed.take() {
                    let near = (x - dx).abs() <= 20 && (y - dy).abs() <= 20;
                    if near && ops.is_min_button_or_iconic(hwnd_raw, x, y) {
                        ops.pulse_min_animate_suppression();
                        self.recent_triggered.insert(hwnd_raw, now);
                        on_minimize(GenieMinimizeTrigger {
                            hwnd: hwnd_raw,
                            snapshot: Some(snap),
                        });
                    }
                }
            }
            HookMouseEvent::WinEventMinimizeStart(hwnd_raw) => {
                let deduped = self
                    .recent_triggered
                    .get_key_value(&hwnd_raw)
                    .is_some_and(|(_, ts)| {
                        now.saturating_duration_since(*ts) < Duration::from_millis(500)
                    });
                if deduped || !ops.is_eligible_root(hwnd_raw) {
                    return true;
                }
                let custom_snapshot = if self
                    .armed_custom
                    .as_ref()
                    .is_some_and(|(h, _, _, _)| *h == hwnd_raw)
                {
                    self.armed_custom.take().map(|(_, _, _, snap)| snap)
                } else if self
                    .pending_custom_snapshot
                    .as_ref()
                    .is_some_and(|(h, _, _)| *h == hwnd_raw)
                {
                    self.pending_custom_snapshot.take().map(|(_, snap, _)| snap)
                } else {
                    None
                };
                self.recent_triggered.insert(hwnd_raw, now);
                on_minimize(GenieMinimizeTrigger {
                    hwnd: hwnd_raw,
                    snapshot: custom_snapshot,
                });
            }
            HookMouseEvent::Shutdown => return false,
        }
        true
    }
}

/// Async feeder pushing discrete raw mouse left-button transitions into a running
/// [`GenieMinimizeHook`] worker without installing any global `WH_MOUSE_LL` pointer hook.
#[derive(Clone)]
pub struct GenieRawMouseFeed {
    tx: SyncSender<HookMouseEvent>,
    animations_disabled: Arc<AtomicBool>,
}

impl GenieRawMouseFeed {
    /// Forwards a discrete left-button press (`down = true`) or release (`down = false`) at
    /// physical screen coordinates `(x, y)` to the Genie minimize worker thread.
    #[inline]
    pub fn notify_left_button(&self, down: bool, x: i32, y: i32) {
        if self.animations_disabled.load(Ordering::Acquire) {
            return;
        }
        let ev = if down {
            HookMouseEvent::Down(x, y)
        } else {
            HookMouseEvent::Up(x, y)
        };
        let _ = self.tx.try_send(ev);
    }
}

/// Dedicated minimize detector (`EVENT_SYSTEM_MINIMIZESTART` + either external raw-input feeder or
/// legacy `WH_MOUSE_LL`) capturing classic `HTMINBUTTON` and modern custom-chrome apps.
///
/// Supports live runtime animation-disable synchronization via [`Self::start_with_disabled_flag`]
/// or [`Self::set_animations_disabled`]: when disabled, 100% bypasses `PrintWindow`/`BitBlt`
/// captures, `WM_NCHITTEST`, and Genie overlay triggers without restarting the hook thread.
pub struct GenieMinimizeHook {
    pump_tid: Arc<AtomicU32>,
    animations_disabled: Arc<AtomicBool>,
    worker_tx: SyncSender<HookMouseEvent>,
    pump_thread: Option<JoinHandle<()>>,
    worker_thread: Option<JoinHandle<()>>,
}

static ACTIVE_HOOK_INSTANCES: AtomicUsize = AtomicUsize::new(0);

impl GenieMinimizeHook {
    /// Starts the non-blocking mouse + WinEvent minimize pump and detector worker with animations
    /// initially enabled (`animations_disabled == false`).
    pub fn start<F>(on_minimize: F) -> Result<Self>
    where
        F: Fn(GenieMinimizeTrigger) + Send + Sync + 'static,
    {
        Self::start_with_disabled_flag(Arc::new(AtomicBool::new(false)), on_minimize)
    }

    /// Starts the non-blocking mouse + WinEvent minimize pump and detector worker wired to a
    /// live-synchronized `animations_disabled` flag (`true` => 100% bypass of `PrintWindow`,
    /// `BitBlt`, `WM_NCHITTEST`, and `on_minimize`).
    pub fn start_with_disabled_flag<F>(
        animations_disabled: Arc<AtomicBool>,
        on_minimize: F,
    ) -> Result<Self>
    where
        F: Fn(GenieMinimizeTrigger) + Send + Sync + 'static,
    {
        let (hook, _feed) = Self::start_internal(true, animations_disabled, on_minimize)?;
        Ok(hook)
    }

    /// Starts the minimize detector WITHOUT installing `WH_MOUSE_LL`, returning an external
    /// [`GenieRawMouseFeed`] driven by the process-wide async `WM_INPUT` hub (`0` pointer lag).
    pub fn start_without_mouse_ll<F>(
        animations_disabled: Arc<AtomicBool>,
        on_minimize: F,
    ) -> Result<(Self, GenieRawMouseFeed)>
    where
        F: Fn(GenieMinimizeTrigger) + Send + Sync + 'static,
    {
        Self::start_internal(false, animations_disabled, on_minimize)
    }

    fn start_internal<F>(
        install_mouse_ll: bool,
        animations_disabled: Arc<AtomicBool>,
        on_minimize: F,
    ) -> Result<(Self, GenieRawMouseFeed)>
    where
        F: Fn(GenieMinimizeTrigger) + Send + Sync + 'static,
    {
        let (tx, rx) = mpsc::sync_channel::<HookMouseEvent>(64);
        {
            let mut slot = hook_tx_slot().lock().unwrap_or_else(|e| e.into_inner());
            *slot = Some((tx.clone(), Arc::clone(&animations_disabled)));
        }
        ACTIVE_HOOK_INSTANCES.fetch_add(1, Ordering::AcqRel);

        let self_pid = unsafe { GetCurrentProcessId() };
        let worker_disabled = Arc::clone(&animations_disabled);
        let worker_thread = std::thread::Builder::new()
            .name("rune-genie-hook-worker".into())
            .spawn(move || {
                let mut core = GenieHookWorkerCore::new(worker_disabled);
                let mut ops = Win32GenieHookWorkerOps { self_pid };
                for ev in rx {
                    if !core.handle_event(ev, Instant::now(), &mut ops, &on_minimize) {
                        break;
                    }
                }
            })
            .map_err(|e| ShellWin32Error::InvalidState(format!("spawn genie worker: {e}")))?;

        let pump_tid = Arc::new(AtomicU32::new(0));
        let pump_thread = match spawn_genie_pump_thread(install_mouse_ll, Arc::clone(&pump_tid)) {
            Ok(handle) => handle,
            Err(err) => {
                if ACTIVE_HOOK_INSTANCES.fetch_sub(1, Ordering::AcqRel) <= 1
                    && let Ok(mut slot) = hook_tx_slot().lock()
                {
                    *slot = None;
                }
                let _ = tx.try_send(HookMouseEvent::Shutdown);
                let h = worker_thread;
                let _ = h.join();
                return Err(err);
            }
        };

        let feed = GenieRawMouseFeed {
            tx: tx.clone(),
            animations_disabled: Arc::clone(&animations_disabled),
        };
        let hook_guard = Self {
            pump_tid,
            animations_disabled,
            worker_tx: tx,
            pump_thread: Some(pump_thread),
            worker_thread: Some(worker_thread),
        };
        Ok((hook_guard, feed))
    }

    /// Updates the live runtime bypass flag (`true` => immediately skip all captures & triggers).
    #[inline]
    pub fn set_animations_disabled(&self, disabled: bool) {
        self.animations_disabled.store(disabled, Ordering::Release);
    }

    /// Returns the current runtime bypass flag value.
    #[inline]
    pub fn is_animations_disabled(&self) -> bool {
        self.animations_disabled.load(Ordering::Acquire)
    }

    /// Clones the shared `Arc<AtomicBool>` bypass flag so external listeners (e.g. `WM_SETTINGCHANGE`)
    /// can synchronize animation-disabled state lock-free.
    #[inline]
    pub fn animations_disabled_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.animations_disabled)
    }
}

impl Drop for GenieMinimizeHook {
    fn drop(&mut self) {
        if ACTIVE_HOOK_INSTANCES.fetch_sub(1, Ordering::AcqRel) <= 1
            && let Ok(mut slot) = hook_tx_slot().try_lock()
        {
            *slot = None;
        }
        let _ = self.worker_tx.try_send(HookMouseEvent::Shutdown);
        let tid = self.pump_tid.swap(0, Ordering::AcqRel);
        if tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(h) = self.pump_thread.take() {
            let _ = h.join();
        }
        if let Some(h) = self.worker_thread.take() {
            let _ = h.join();
        }
    }
}

fn spawn_genie_pump_thread(
    install_mouse_ll: bool,
    pump_tid: Arc<AtomicU32>,
) -> Result<JoinHandle<()>> {
    let (ready_tx, ready_rx) = mpsc::sync_channel::<()>(1);
    let thread_name = if install_mouse_ll {
        "rune-genie-mouse-ll"
    } else {
        "rune-genie-winevent"
    };
    let handle = std::thread::Builder::new()
        .name(thread_name.to_string())
        .spawn(move || {
            struct PumpTidGuard(Arc<AtomicU32>);
            impl Drop for PumpTidGuard {
                fn drop(&mut self) {
                    self.0.store(0, Ordering::Release);
                }
            }
            let mut msg = MSG::default();
            unsafe {
                let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
            }
            let tid = unsafe { GetCurrentThreadId() };
            pump_tid.store(tid, Ordering::Release);
            let _tid_guard = PumpTidGuard(pump_tid);
            let _ = ready_tx.send(());

            let hmod = unsafe { GetModuleHandleW(None) }.unwrap_or_default();
            let hook: Option<windows::core::Result<HHOOK>> = install_mouse_ll.then(|| unsafe {
                SetWindowsHookExW(
                    WH_MOUSE_LL,
                    Some(genie_mouse_ll_proc),
                    Some(HINSTANCE(hmod.0)),
                    0,
                )
            });
            let win_hook = unsafe {
                SetWinEventHook(
                    EVENT_SYSTEM_MINIMIZESTART,
                    EVENT_SYSTEM_MINIMIZESTART,
                    None,
                    Some(genie_minimize_winevent_proc),
                    0,
                    0,
                    WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                )
            };
            while unsafe { GetMessageW(&mut msg, Some(HWND::default()), 0, 0) }.0 > 0 {
                unsafe {
                    let _ = DispatchMessageW(&msg);
                }
            }
            if !win_hook.is_invalid() {
                unsafe {
                    let _ = UnhookWinEvent(win_hook);
                }
            }
            if let Some(Ok(h)) = hook {
                unsafe {
                    let _ = UnhookWindowsHookEx(h);
                }
            }
        })
        .map_err(|e| ShellWin32Error::InvalidState(format!("spawn genie mouse hook: {e}")))?;

    if ready_rx.recv().is_err() {
        let _ = handle.join();
        return Err(ShellWin32Error::InvalidState(
            "genie pump thread terminated before initializing message queue".into(),
        ));
    }
    Ok(handle)
}

/// Minimal RAII wrapper for a Win32 `WH_MOUSE_LL` low-level mouse hook handle installed and
/// dropped on the owning message-pump thread.
pub struct LowLevelMouseHook(HHOOK);

impl LowLevelMouseHook {
    /// Installs a global `WH_MOUSE_LL` hook invoking `proc`.
    pub fn install(proc: HOOKPROC) -> crate::Result<Self> {
        let hmod = unsafe { GetModuleHandleW(None) }
            .map_err(|e| crate::ShellWin32Error::win32("GetModuleHandleW", e))?;
        let hook = unsafe { SetWindowsHookExW(WH_MOUSE_LL, proc, Some(HINSTANCE(hmod.0)), 0) }
            .map_err(|e| crate::ShellWin32Error::win32("SetWindowsHookExW(WH_MOUSE_LL)", e))?;
        Ok(Self(hook))
    }
}

impl Drop for LowLevelMouseHook {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            unsafe {
                let _ = UnhookWindowsHookEx(self.0);
            }
        }
    }
}

#[cfg(test)]
mod tests;

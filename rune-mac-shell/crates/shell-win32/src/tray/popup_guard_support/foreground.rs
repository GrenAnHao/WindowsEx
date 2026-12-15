use std::collections::HashSet;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentProcessId, GetCurrentThreadId};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, BringWindowToTop, EVENT_OBJECT_LOCATIONCHANGE, GWL_EXSTYLE,
    GWL_STYLE, GW_OWNER, GetForegroundWindow, GetParent, GetWindow, GetWindowLongPtrW,
    GetWindowRect, GetWindowThreadProcessId, HWND_MESSAGE, HWND_TOPMOST, IsWindow,
    IsWindowVisible, IsZoomed, PostMessageW, SET_WINDOW_POS_FLAGS, SWP_NOACTIVATE, SWP_NOSIZE,
    SWP_NOZORDER, SetForegroundWindow, SetWindowPos, WM_CANCELMODE, WS_EX_TOPMOST,
};
#[cfg(not(test))]
use std::mem::size_of;
#[cfg(not(test))]
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, SendInput,
    VK_MENU,
};

use crate::tray_popup_detector::{
    TRAY_CLICK_MENU_ALIGN_MAX_WIDTH_DIP, TrayMenuAlignEvent, TrayMenuMenubarAlignFsm,
};
use crate::window_tracker::{ScreenRectPx, WindowFilterInput, is_taskbar_eligible_window};

use super::super::click::synthesize_click_anchor_rect;
use super::super::enumerate::{is_plumbing_window_class, read_hwnd_class};
use super::super::types::monotonic_ms_now;
use super::discovery::query_monitor_work_area_for_rect;

/// Promotes `hwnd` into the `WS_EX_TOPMOST` band (optionally moving it to `(x, y)`
/// per `flags`). Returns `true` only when the window really carries `WS_EX_TOPMOST` afterwards.
///
/// Windows silently refuses to move a window of a **background** process above the foreground
/// window — i.e. into the topmost band — when the calling thread lacks foreground rights
/// (`SetWindowPos` still reports success; the move is applied, the Z-order is not). That is the
/// normal state of a hover-driven stabilisation pass or of a unit test, and it is also the state
/// right after [`force_grant_tray_foreground`] handed the foreground to the tray owner. When the
/// plain attempt does not take, borrow the foreground thread's input state with
/// `AttachThreadInput` for one retry and detach immediately afterwards (never held across the
/// caller's loop, so a cascade of submenus is promoted bottom-to-top exactly as before).
pub(crate) fn set_window_pos_topmost_with_foreground_rights(
    hwnd: HWND,
    x: i32,
    y: i32,
    flags: SET_WINDOW_POS_FLAGS,
) -> bool {
    let is_topmost = |h: HWND| unsafe { GetWindowLongPtrW(h, GWL_EXSTYLE) } as u32 & WS_EX_TOPMOST.0 != 0;
    let apply = |h: HWND| unsafe { SetWindowPos(h, Some(HWND_TOPMOST), x, y, 0, 0, flags).is_ok() };
    let ok = apply(hwnd);
    if is_topmost(hwnd) {
        return ok;
    }
    let fg = unsafe { GetForegroundWindow() };
    let cur_tid = unsafe { GetCurrentThreadId() };
    let fg_tid = if fg.0.is_null() {
        0
    } else {
        unsafe { GetWindowThreadProcessId(fg, None) }
    };
    // Never borrow from the foreground thread when it IS the popup's own thread / process (the
    // tray app just handed the foreground, or its menu is active): attaching and detaching input
    // queues resets that thread's activation state and ends a `TrackPopupMenu` / self-drawn menu
    // loop — the very menu this promotion is meant to keep above the MenuBar.
    let target_tid = unsafe { GetWindowThreadProcessId(hwnd, None) };
    let mut fg_pid: u32 = 0;
    let mut target_pid: u32 = 0;
    if fg_tid != 0 {
        unsafe {
            let _ = GetWindowThreadProcessId(fg, Some(&mut fg_pid));
        }
    }
    if target_tid != 0 {
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut target_pid));
        }
    }
    let same_owner = fg_tid == target_tid || (fg_pid != 0 && fg_pid == target_pid);
    let attached = !same_owner
        && fg_tid != 0
        && fg_tid != cur_tid
        && unsafe { AttachThreadInput(cur_tid, fg_tid, true) }.as_bool();
    let ok = apply(hwnd);
    let topmost = is_topmost(hwnd);
    if attached {
        unsafe {
            let _ = AttachThreadInput(cur_tid, fg_tid, false);
        }
    }
    ok && topmost
}

/// Real cross-thread foreground handoff executed strictly BEFORE any tray click message is
/// posted (mirrors `explorer.exe` on a taskbar tray click).
///
/// Our MenuBar is `WS_EX_NOACTIVATE`, so after the user's click our thread owns **no** foreground
/// window and a bare `SetForegroundWindow(owner)` is rejected by the foreground lock — the owner
/// then pops its `TrackPopupMenu` on a non-foreground thread (WeChat: menu flashes away; Steam:
/// menu never closes on outside clicks). Escalation ladder:
/// 1. `AllowSetForegroundWindow(pid)` for the owner and its whole process tree, then a direct
///    `SetForegroundWindow(owner)` (succeeds whenever our process owns the last input).
/// 2. `AttachThreadInput(cur_tid, fg_tid, true)` — share the foreground thread's input queue so
///    the call inherits its foreground right — then `BringWindowToTop` + `SetForegroundWindow`,
///    and detach immediately (never across the subsequent `PostMessageW` burst).
/// 3. If the foreground thread is elevated (`AttachThreadInput` fails with `ERROR_ACCESS_DENIED`)
///    a bare `VK_MENU` press/release pulse via `SendInput` releases the foreground lock, then
///    one final `SetForegroundWindow`.
///
/// The owner is activated with `SetForegroundWindow(hwnd)` **only** — never `ShowWindow(SW_SHOW)`,
/// so the hidden tray host window stays hidden.
///
/// Returns `true` when `GetForegroundWindow() == owner` afterwards, so a silent app can have the
/// previous foreground restored later ([`restore_foreground_after_silent_tray_handoff`]).
pub fn force_grant_tray_foreground(
    owner_hwnd: HWND,
    owner_pid: u32,
    extra_pids: &HashSet<u32>,
) -> bool {
    let mut pid = owner_pid;
    if pid == 0 && !owner_hwnd.0.is_null() {
        unsafe {
            let _ = GetWindowThreadProcessId(owner_hwnd, Some(&mut pid));
        }
    }
    unsafe {
        // Release the foreground lock globally first (`ASFW_ANY`) so helper UI processes
        // (Electron GPU/Renderer, Huorong/AV UI helpers, Steam `steamwebhelper`) spawned by the
        // tray owner can immediately claim foreground before popping `TrackPopupMenuEx`.
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        for p in std::iter::once(pid).chain(extra_pids.iter().copied()) {
            if p != 0 {
                let _ = AllowSetForegroundWindow(p);
            }
        }
        if owner_hwnd.0.is_null() || !IsWindow(Some(owner_hwnd)).as_bool() {
            return false;
        }
        // Message-only windows cannot own a foreground / input context at all: nothing to hand
        // off (and never inject an Alt pulse for them).
        if matches!(GetParent(owner_hwnd), Ok(parent) if parent == HWND_MESSAGE) {
            return false;
        }

        // 1. Direct attempt.
        if SetForegroundWindow(owner_hwnd).as_bool() && GetForegroundWindow() == owner_hwnd {
            return true;
        }

        // 2. Borrow the foreground thread's input state.
        let fg = GetForegroundWindow();
        let cur_tid = GetCurrentThreadId();
        let fg_tid = if fg.0.is_null() {
            0
        } else {
            GetWindowThreadProcessId(fg, None)
        };
        let attached = fg_tid != 0
            && fg_tid != cur_tid
            && AttachThreadInput(cur_tid, fg_tid, true).as_bool();
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        if pid != 0 {
            let _ = AllowSetForegroundWindow(pid);
        }
        let _ = BringWindowToTop(owner_hwnd);
        let _ = SetForegroundWindow(owner_hwnd);
        let granted = GetForegroundWindow() == owner_hwnd;
        if attached {
            let _ = AttachThreadInput(cur_tid, fg_tid, false);
        }
        if granted {
            return true;
        }

        // 3. Foreground lock still held (elevated foreground thread): modifier pulse.
        if fg_tid != 0 && fg_tid != cur_tid && !attached && pulse_alt_modifier_to_unlock_foreground()
        {
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            if pid != 0 {
                let _ = AllowSetForegroundWindow(pid);
            }
            let _ = SetForegroundWindow(owner_hwnd);
            if GetForegroundWindow() == owner_hwnd {
                return true;
            }
        }
    }
    false
}

/// Pure ladder step selector for [`force_grant_tray_foreground`]: which escalation step the
/// handoff must take next. `(direct_ok, attach_ok, pulse_ok)` are the per-step preconditions.
#[inline]
pub const fn tray_foreground_handoff_step(
    direct_ok: bool,
    fg_tid: u32,
    cur_tid: u32,
    attach_succeeded: bool,
) -> u8 {
    if direct_ok {
        0
    } else if attach_succeeded {
        2
    } else if fg_tid != 0 && fg_tid != cur_tid {
        3
    } else {
        1
    }
}

/// Sends a bare `VK_MENU` down + up pulse through `SendInput`. Windows releases the foreground
/// lock for the injecting process as soon as it synthesizes keyboard input, which lets a
/// `WS_EX_NOACTIVATE` shell legitimately hand the foreground to a tray owner. Returns `true`
/// when both events were injected.
///
/// Unit tests must never inject synthetic keystrokes into the developer's desktop (a lone Alt tap
/// puts the focused app into menu-bar mode), so under `cfg(test)` this is a strict no-op and the
/// foreground handoff simply reports `false` for an unattachable foreground thread.
#[cfg(not(test))]
fn pulse_alt_modifier_to_unlock_foreground() -> bool {
    let mk = |flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VK_MENU,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    let inputs = [mk(KEYBD_EVENT_FLAGS(0)), mk(KEYEVENTF_KEYUP)];
    unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) == 2 }
}

#[cfg(test)]
fn pulse_alt_modifier_to_unlock_foreground() -> bool {
    false
}

/// Win32 `MK_LBUTTON` (`0x0001`) `wParam` flag for `WM_LBUTTONDOWN`.
pub(in crate::tray) const MK_LBUTTON_FLAG: usize = 0x0001;
/// Win32 `MK_RBUTTON` (`0x0002`) `wParam` flag for `WM_RBUTTONDOWN`.
pub(in crate::tray) const MK_RBUTTON_FLAG: usize = 0x0002;

/// Undoes the [`force_grant_tray_foreground`] pre-activation when the tray app stayed
/// silent (no popup / menu / window reaction): if the still-invisible owner window is the
/// foreground window, hand activation back to the previous foreground window so keyboard focus
/// is never stranded on a hidden tray host ("frozen app" symptom).
pub(in crate::tray) fn restore_foreground_after_silent_tray_handoff(owner_hwnd: HWND, prev_fg: HWND) {
    unsafe {
        if owner_hwnd.0.is_null() || IsWindowVisible(owner_hwnd).as_bool() {
            return;
        }
        if GetForegroundWindow() != owner_hwnd {
            return;
        }
        if !prev_fg.0.is_null()
            && prev_fg != owner_hwnd
            && IsWindow(Some(prev_fg)).as_bool()
        {
            let _ = SetForegroundWindow(prev_fg);
        }
    }
}

/// Previous tray owner (`HWND`, `pid`) that received a click, so the NEXT tray click / MenuBar /
/// Dock click can post `WM_CANCELMODE` to it and close any lingering native or CEF menu.
static LAST_TRAY_MENU_OWNER: Mutex<Option<(isize, u32)>> = Mutex::new(None);

/// Posts `WM_CANCELMODE` to the tray owner activated by the previous click (exactly what the
/// system does when a modal `TrackPopupMenu` loop loses its foreground context) and clears the
/// slot. Called on every tray click, MenuBar trigger click and Dock click so Steam / CEF custom
/// menus that ignore `WM_ACTIVATE` never survive a jump to another icon.
pub fn cancel_previous_tray_menu_owner() {
    let prev = LAST_TRAY_MENU_OWNER
        .lock()
        .ok()
        .and_then(|mut guard| guard.take());
    if let Some((hwnd, _pid)) = prev
        && hwnd != 0
    {
        let h = HWND(hwnd as *mut c_void);
        unsafe {
            if IsWindow(Some(h)).as_bool() {
                let _ = PostMessageW(Some(h), WM_CANCELMODE, WPARAM(0), LPARAM(0));
            }
        }
    }
}

/// Remembers the owner that just received a tray click (see [`cancel_previous_tray_menu_owner`]).
pub(in crate::tray) fn record_tray_menu_owner(owner_hwnd: isize, owner_pid: u32) {
    if owner_hwnd != 0
        && let Ok(mut guard) = LAST_TRAY_MENU_OWNER.lock()
    {
        *guard = Some((owner_hwnd, owner_pid));
    }
}

/// Active click-triggered MenuBar-alignment FSM (see `TrayMenuMenubarAlignFsm`). Guarded by a
/// cheap atomic so `win_event_proc` pays a single load while no tray click is pending.
static TRAY_MENU_ALIGN_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Lock-free single-load hint checked by `win_event_proc_inner` Statement 2 (`< 1 ns`, zero syscalls).
#[inline]
pub(crate) fn is_tray_menu_align_active() -> bool {
    TRAY_MENU_ALIGN_ACTIVE.load(Ordering::Acquire)
}

#[cfg(test)]
pub(crate) fn reset_tray_menu_align_for_test() {
    TRAY_MENU_ALIGN_ACTIVE.store(false, Ordering::Release);
    if let Ok(mut guard) = tray_menu_align_fsm().lock() {
        *guard = None;
    }
}

fn tray_menu_align_fsm() -> &'static Mutex<Option<TrayMenuMenubarAlignFsm>> {
    static SLOT: OnceLock<Mutex<Option<TrayMenuMenubarAlignFsm>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

/// Arms the `TRAY_CLICK_MENU_ALIGN_WINDOW_MS` window during which popups / `#32768` menus
/// shown by any pid in `tree_pids` are aligned beneath `icon_rect_px` at `menubar.bottom + 2`
/// on the clicked monitor (`work_area` derived from `menubar_rect_px`).
pub fn arm_tray_menu_menubar_align(
    tree_pids: &HashSet<u32>,
    menubar_rect_px: Option<ScreenRectPx>,
    icon_rect_px: Option<ScreenRectPx>,
    anchor_pt_phys: (i32, i32),
    baseline: &HashSet<isize>,
) {
    let Some(bar) = menubar_rect_px.filter(|r| !r.is_empty()) else {
        return;
    };
    if tree_pids.is_empty() {
        return;
    }
    let effective_icon = synthesize_click_anchor_rect(anchor_pt_phys, Some(bar), icon_rect_px);
    let work = query_monitor_work_area_for_rect(bar);
    let work_rect = ScreenRectPx::new(work.left, work.top, work.right, work.bottom);
    let fsm = TrayMenuMenubarAlignFsm::arm(
        tree_pids.clone(),
        bar,
        effective_icon,
        work_rect,
        baseline.clone(),
        monotonic_ms_now(),
    );
    if let Ok(mut guard) = tray_menu_align_fsm().lock() {
        *guard = Some(fsm);
        TRAY_MENU_ALIGN_ACTIVE.store(true, Ordering::Release);
    }
}

/// Returns `true` when the active click-alignment FSM yielded `hwnd` to application management
/// after hitting its 2-move limit.
pub(in crate::tray) fn is_tray_menu_hwnd_app_managed(hwnd: isize) -> bool {
    if !TRAY_MENU_ALIGN_ACTIVE.load(Ordering::Acquire) || hwnd == 0 {
        return false;
    }
    tray_menu_align_fsm()
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|fsm| fsm.is_app_managed(hwnd)))
        .unwrap_or(false)
}

fn should_probe_align_win_event(event: u32, pid: u32, raw_hwnd: isize, now_ms: u64) -> bool {
    let Ok(mut guard) = tray_menu_align_fsm().lock() else {
        return false;
    };
    let is_loc = event == EVENT_OBJECT_LOCATIONCHANGE;
    let outcome = match guard.as_ref() {
        Some(fsm) if !fsm.is_active_at(now_ms) => None,
        Some(fsm) => Some(
            fsm.contains_pid(pid)
                && (!is_loc || (fsm.has_moved(raw_hwnd) && !fsm.is_app_managed(raw_hwnd))),
        ),
        None => None,
    };
    match outcome {
        Some(keep) => keep,
        None => {
            *guard = None;
            TRAY_MENU_ALIGN_ACTIVE.store(false, Ordering::Release);
            false
        }
    }
}

/// `win_event_proc` fast path: zero-lock atomic check first, then a quick pid/tracked check under
/// lock before touching any Win32 window queries. `SetWindowPos` runs strictly outside the lock.
pub(crate) fn on_tray_menu_align_win_event(event: u32, pid: u32, hwnd: HWND) {
    if !TRAY_MENU_ALIGN_ACTIVE.load(Ordering::Acquire) {
        return;
    }
    if pid == 0
        || pid == unsafe { GetCurrentProcessId() }
        || !unsafe { IsWindow(Some(hwnd)) }.as_bool()
    {
        return;
    }
    let now_ms = monotonic_ms_now();
    let raw = hwnd.0 as isize;
    if !should_probe_align_win_event(event, pid, raw, now_ms) {
        return;
    }
    let cls = read_hwnd_class(hwnd);
    let is_menu_class = cls == "#32768";
    if !is_menu_class
        && (is_plumbing_window_class(&cls.trim().to_ascii_lowercase())
            || !unsafe { IsWindowVisible(hwnd) }.as_bool())
    {
        return;
    }
    let mut rc = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut rc) }.is_err() {
        return;
    }
    let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
    let is_maximized = unsafe { IsZoomed(hwnd) }.as_bool();
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
    let max_width_px = (TRAY_CLICK_MENU_ALIGN_MAX_WIDTH_DIP * scale).round() as i32;
    let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    let has_owner = unsafe { GetWindow(hwnd, GW_OWNER) }
        .map(|o| !o.0.is_null())
        .unwrap_or(false);
    let is_app_window = !is_menu_class
        && is_taskbar_eligible_window(&WindowFilterInput {
            is_visible: true,
            has_owner,
            ex_style,
            cloaked: 0,
            is_own_process: false,
            class_name: "",
        });
    let ev = TrayMenuAlignEvent {
        event,
        pid,
        hwnd: raw,
        rect: ScreenRectPx::new(rc.left, rc.top, rc.right, rc.bottom),
        style,
        is_maximized: !is_menu_class && (is_maximized || is_app_window),
        is_menu_class,
        max_width_px,
        now_ms,
    };
    let mut move_req = None;
    let mut disarm = false;
    if let Ok(mut guard) = tray_menu_align_fsm().lock() {
        match guard.as_mut() {
            Some(fsm) if fsm.is_active_at(now_ms) => move_req = fsm.on_event(&ev),
            _ => {
                *guard = None;
                disarm = true;
            }
        }
    }
    if disarm {
        TRAY_MENU_ALIGN_ACTIVE.store(false, Ordering::Release);
        return;
    }
    let Some(mv) = move_req else {
        return;
    };
    crate::logger::log_info(format!(
        "tray menu aligned below MenuBar hwnd=0x{:x} pid={} -> ({}, {})",
        mv.hwnd, pid, mv.x, mv.y
    ));
    let h = HWND(mv.hwnd as *mut c_void);
    let needs_topmost = (ex_style & WS_EX_TOPMOST.0) == 0 && !is_app_window;
    if needs_topmost {
        let _ = set_window_pos_topmost_with_foreground_rights(
            h,
            mv.x,
            mv.y,
            SWP_NOSIZE | SWP_NOACTIVATE,
        );
    } else {
        unsafe {
            let _ = SetWindowPos(
                h,
                None,
                mv.x,
                mv.y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
}

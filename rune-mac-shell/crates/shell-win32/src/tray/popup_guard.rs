use std::collections::HashSet;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::Shell::NOTIFYICON_VERSION_4;
use windows::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, CallNextHookEx, EVENT_OBJECT_CREATE, EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE,
    EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_SHOW, GA_ROOT, GetAncestor, GetMessageW,
    GetWindowRect, GetWindowThreadProcessId, IsWindow, IsWindowVisible, KBDLLHOOKSTRUCT, KillTimer,
    MSG, MSLLHOOKSTRUCT, OBJID_WINDOW, PM_NOREMOVE, PM_REMOVE, PeekMessageW, PostMessageW,
    PostThreadMessageW, SetTimer, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL,
    WH_MOUSE_LL, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_MBUTTONDOWN, WM_NULL, WM_QUIT, WM_RBUTTONDOWN, WM_SYSKEYDOWN,
};

use crate::window_tracker::ScreenRectPx;

use super::click::{
    pack_tray_click_messages_with_anchor, record_verified_tray_callback,
    tray_owner_thread_in_menu_mode,
};
use super::types::{
    TrayClickKind, TrayIconEntry, WM_TRAY_POPUP_ESCAPE, WM_TRAY_POPUP_OUTSIDE_CLICK,
    WM_TRAY_POPUP_WINEVENT,
};

#[path = "popup_guard_support/discovery.rs"]
mod discovery;
#[path = "popup_guard_support/foreground.rs"]
mod foreground;
#[path = "popup_guard_support/stabilize.rs"]
mod stabilize;

pub use discovery::{
    is_cursor_over_tray_app_popup, is_cursor_over_tray_app_popup_excluding,
    snapshot_tray_app_visible_hwnds,
};
pub(crate) use discovery::is_tray_popup_or_flyout_candidate;
#[allow(unused_imports)]
pub(super) use discovery::{
    LiveTrayPopupWindow, collect_tray_entry_tree_pids, enumerate_live_tray_popups_filtered,
    is_cursor_over_tray_popups_with_pids, monitor_handle_for_point, monitor_handle_for_rect,
    query_monitor_bounds_near, query_monitor_work_area_for_rect, record_transient_tray_popups,
    snapshot_tray_visible_hwnds_with_pids,
};

pub use foreground::{
    arm_tray_menu_menubar_align, cancel_previous_tray_menu_owner, force_grant_tray_foreground,
    tray_foreground_handoff_step,
};
#[cfg(test)]
pub(crate) use foreground::reset_tray_menu_align_for_test;
pub(crate) use foreground::{
    is_tray_menu_align_active, on_tray_menu_align_win_event,
    set_window_pos_topmost_with_foreground_rights,
};
#[allow(unused_imports)]
pub(super) use foreground::{
    MK_LBUTTON_FLAG, MK_RBUTTON_FLAG, is_tray_menu_hwnd_app_managed, record_tray_menu_owner,
    restore_foreground_after_silent_tray_handoff,
};

pub use stabilize::{
    compute_clamped_tray_popup_origin, dismiss_lingering_hover_popups_excluding,
    stabilize_tray_app_popups, stabilize_tray_app_popups_excluding,
};
pub(super) use stabilize::{
    force_dismiss_lingering_tray_popups, stabilize_tray_popups_with_icon,
};
#[cfg(test)]
pub(super) use stabilize::stabilize_tray_popups_with_pids;

pub(super) static ACTIVE_TRAY_POPUP_GUARD_GEN: AtomicU64 = AtomicU64::new(0);
pub(super) static ACTIVE_TRAY_POPUP_GUARD_TID: AtomicU32 = AtomicU32::new(0);
static ACTIVE_TRAY_POPUP_GUARD_IS_HOVER: AtomicBool = AtomicBool::new(false);
static TRAY_POPUP_SESSION_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn cancel_active_tray_popup_guard_with_kind(is_hover: bool) -> u64 {
    let _lock = TRAY_POPUP_SESSION_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let next_gen = ACTIVE_TRAY_POPUP_GUARD_GEN.fetch_add(1, Ordering::AcqRel) + 1;
    ACTIVE_TRAY_POPUP_GUARD_IS_HOVER.store(is_hover, Ordering::Release);
    let prev_tid = ACTIVE_TRAY_POPUP_GUARD_TID.swap(0, Ordering::AcqRel);
    drop(_lock);
    if prev_tid != 0 {
        unsafe {
            let _ = PostThreadMessageW(prev_tid, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
    next_gen
}

pub(super) fn cancel_active_tray_popup_guard() -> u64 {
    cancel_active_tray_popup_guard_with_kind(false)
}

unsafe extern "system" fn tray_popup_mouse_ll_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code >= 0 && lparam.0 != 0 {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let msg = wparam.0 as u32;
            if matches!(msg, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN) {
                let tid = ACTIVE_TRAY_POPUP_GUARD_TID.load(Ordering::Acquire);
                if tid != 0 {
                    let info = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
                    unsafe {
                        let _ = PostThreadMessageW(
                            tid,
                            WM_TRAY_POPUP_OUTSIDE_CLICK,
                            WPARAM(info.pt.x as usize),
                            LPARAM(info.pt.y as isize),
                        );
                    }
                }
            }
        }));
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

unsafe extern "system" fn tray_popup_kbd_ll_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code >= 0 && lparam.0 != 0 {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let msg = wparam.0 as u32;
            if matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN) {
                let info = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
                if info.vkCode == u32::from(VK_ESCAPE.0) {
                    let tid = ACTIVE_TRAY_POPUP_GUARD_TID.load(Ordering::Acquire);
                    if tid != 0 {
                        unsafe {
                            let _ =
                                PostThreadMessageW(tid, WM_TRAY_POPUP_ESCAPE, WPARAM(0), LPARAM(0));
                        }
                    }
                }
            }
        }));
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

unsafe extern "system" fn tray_popup_win_event_proc(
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
        let mut pid: u32 = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        if pid != 0 && pid == crate::window_tracker::current_process_id_cached() {
            return;
        }
        if matches!(
            event,
            EVENT_OBJECT_SHOW
                | EVENT_OBJECT_HIDE
                | EVENT_OBJECT_DESTROY
                | EVENT_OBJECT_LOCATIONCHANGE
        ) {
            if event != EVENT_OBJECT_DESTROY && unsafe { GetAncestor(hwnd, GA_ROOT) } != hwnd {
                return;
            }
            let tid = ACTIVE_TRAY_POPUP_GUARD_TID.load(Ordering::Acquire);
            if tid != 0 {
                unsafe {
                    let _ = PostThreadMessageW(
                        tid,
                        WM_TRAY_POPUP_WINEVENT,
                        WPARAM(event as usize),
                        LPARAM(hwnd.0 as isize),
                    );
                }
            }
        }
    }));
}

/// Installs `WH_MOUSE_LL` + `WH_KEYBOARD_LL` on a tiny dedicated thread that does nothing but pump
/// messages. Low-level hook callbacks run on the installing thread's message loop, so hosting them
/// on the guard thread (which enumerates windows, sleeps and sends messages) stalled every mouse
/// and keyboard event system-wide while a tray popup session was armed. Returns the hook thread id
/// (stop it with `PostThreadMessageW(tid, WM_QUIT)`).
fn spawn_tray_popup_input_hooks() -> Option<u32> {
    let (tx, rx) = mpsc::sync_channel::<u32>(1);
    thread::Builder::new()
        .name("shell-win32-tray-popup-hooks".into())
        .spawn(move || {
            let tid = unsafe { GetCurrentThreadId() };
            let mut msg = MSG::default();
            unsafe {
                let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
            }
            let hinst = unsafe { GetModuleHandleW(None).ok().map(Into::into) };
            let mouse_hook = unsafe {
                SetWindowsHookExW(WH_MOUSE_LL, Some(tray_popup_mouse_ll_proc), hinst, 0)
            }
            .unwrap_or_default();
            let kbd_hook = unsafe {
                SetWindowsHookExW(WH_KEYBOARD_LL, Some(tray_popup_kbd_ll_proc), hinst, 0)
            }
            .unwrap_or_default();
            if tx.send(tid).is_ok() {
                unsafe {
                    while GetMessageW(&mut msg, None, 0, 0).0 > 0 {}
                }
            }
            unsafe {
                if !mouse_hook.is_invalid() {
                    let _ = UnhookWindowsHookEx(mouse_hook);
                }
                if !kbd_hook.is_invalid() {
                    let _ = UnhookWindowsHookEx(kbd_hook);
                }
            }
        })
        .ok()?;
    rx.recv_timeout(Duration::from_millis(500)).ok()
}

struct PopupGuardLoopState {
    session_gen: u64,
    owner_hwnd: isize,
    tree_pids: HashSet<u32>,
    baseline_visible: HashSet<isize>,
    known_popups: Vec<isize>,
    menubar_rect_px: Option<ScreenRectPx>,
    icon_grace_rect: Option<ScreenRectPx>,
    include_win32_menu: bool,
    activate_popup: bool,
    activated_once: bool,
    hook_tid: Option<u32>,
    input_hooks_armed: bool,
    started: Instant,
}

fn handle_popup_guard_dismissal_msg(state: &PopupGuardLoopState, msg: &MSG) -> bool {
    if msg.message == WM_TRAY_POPUP_OUTSIDE_CLICK {
        let sx = msg.wParam.0 as i32;
        let sy = msg.lParam.0 as i32;
        if state.started.elapsed() < Duration::from_millis(180)
            && state.icon_grace_rect.is_some_and(|r| r.contains_point(sx, sy))
        {
            return true;
        }
        let inside_popup = state.known_popups.iter().any(|&raw| {
            let h = HWND(raw as *mut c_void);
            let mut rc = RECT::default();
            unsafe { IsWindowVisible(h) }.as_bool()
                && unsafe { GetWindowRect(h, &mut rc) }.is_ok()
                && sx >= rc.left
                && sx < rc.right
                && sy >= rc.top
                && sy < rc.bottom
        });
        if !inside_popup {
            thread::sleep(Duration::from_millis(30));
            if ACTIVE_TRAY_POPUP_GUARD_GEN.load(Ordering::Acquire) == state.session_gen {
                force_dismiss_lingering_tray_popups(
                    state.owner_hwnd,
                    &state.tree_pids,
                    &state.known_popups,
                    &state.baseline_visible,
                    state.session_gen,
                );
            }
            return false;
        }
    } else if msg.message == WM_TRAY_POPUP_ESCAPE {
        thread::sleep(Duration::from_millis(25));
        if ACTIVE_TRAY_POPUP_GUARD_GEN.load(Ordering::Acquire) == state.session_gen {
            force_dismiss_lingering_tray_popups(
                state.owner_hwnd,
                &state.tree_pids,
                &state.known_popups,
                &state.baseline_visible,
                state.session_gen,
            );
        }
        return false;
    }
    true
}

fn step_popup_guard_message(state: &mut PopupGuardLoopState, msg: &MSG) -> bool {
    if ACTIVE_TRAY_POPUP_GUARD_GEN.load(Ordering::Acquire) != state.session_gen {
        return false;
    }

    // Drain queued `WM_TRAY_POPUP_WINEVENT` bursts so rapid `LOCATIONCHANGE` events coalesce into
    // one clamping pass.
    if msg.message == WM_TRAY_POPUP_WINEVENT {
        let mut extra = MSG::default();
        unsafe {
            while PeekMessageW(
                &mut extra,
                None,
                WM_TRAY_POPUP_WINEVENT,
                WM_TRAY_POPUP_WINEVENT,
                PM_REMOVE,
            )
            .as_bool()
            {}
        }
    }

    let live_popups = stabilize_tray_popups_with_icon(
        &state.tree_pids,
        state.menubar_rect_px,
        if state.include_win32_menu {
            state.icon_grace_rect
        } else {
            None
        },
        state.include_win32_menu,
        state.activate_popup && !state.activated_once,
        Some(&state.baseline_visible),
    );
    if !live_popups.is_empty() {
        state.activated_once = true;
        for &h in &live_popups {
            if !state.known_popups.contains(&h) {
                state.known_popups.push(h);
            }
        }
        if !state.input_hooks_armed {
            state.hook_tid = spawn_tray_popup_input_hooks();
            state.input_hooks_armed = true;
        }
    }

    if state.known_popups.is_empty() {
        // Wait up to 950ms for cold-starting CEF / Electron / WebView2 menus; if none appeared
        // (e.g. LeftClick opened a main window), exit cleanly with 0 hooks.
        return state.started.elapsed() < Duration::from_millis(950);
    }

    let any_known_still_visible = !live_popups.is_empty()
        || state.known_popups.iter().any(|&raw| {
            let h = HWND(raw as *mut c_void);
            unsafe { IsWindow(Some(h)) }.as_bool() && unsafe { IsWindowVisible(h) }.as_bool()
        });
    if !any_known_still_visible {
        return false;
    }

    handle_popup_guard_dismissal_msg(state, msg)
}

/// Arms an event-driven popup clamping + outside-click dismissal session (`SetWinEventHook` for
/// `EVENT_OBJECT_SHOW` / `EVENT_OBJECT_LOCATIONCHANGE`, installing `WH_MOUSE_LL` +
/// `WH_KEYBOARD_LL` strictly once a transient popup appears and unhooking immediately once it
/// closes).
#[allow(clippy::too_many_arguments)]
pub(super) fn arm_tray_popup_session_guard(
    session_gen: u64,
    owner_hwnd: isize,
    tree_pids: HashSet<u32>,
    baseline_visible: HashSet<isize>,
    initial_popups: Vec<isize>,
    menubar_rect_px: Option<ScreenRectPx>,
    icon_grace_rect: Option<ScreenRectPx>,
    include_win32_menu: bool,
    activate_popup: bool,
) {
    let _ = thread::Builder::new()
        .name("shell-win32-tray-popup-dismiss".into())
        .spawn(move || {
            let tid = unsafe { GetCurrentThreadId() };
            let mut init_msg = MSG::default();
            unsafe {
                let _ = PeekMessageW(&mut init_msg, None, 0, 0, PM_NOREMOVE);
            }
            {
                let _lock = TRAY_POPUP_SESSION_LOCK
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if ACTIVE_TRAY_POPUP_GUARD_GEN.load(Ordering::Acquire) != session_gen {
                    return;
                }
                ACTIVE_TRAY_POPUP_GUARD_TID.store(tid, Ordering::Release);
            }

            let self_pid = unsafe { GetCurrentProcessId() };
            let hook_flags = if tree_pids.contains(&self_pid) {
                WINEVENT_OUTOFCONTEXT
            } else {
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS
            };
            let win_event_hook = unsafe {
                SetWinEventHook(
                    EVENT_OBJECT_CREATE,
                    EVENT_OBJECT_LOCATIONCHANGE,
                    None,
                    Some(tray_popup_win_event_proc),
                    0,
                    0,
                    hook_flags,
                )
            };

            let mut loop_state = PopupGuardLoopState {
                session_gen,
                owner_hwnd,
                tree_pids,
                baseline_visible,
                activated_once: !initial_popups.is_empty(),
                hook_tid: (!initial_popups.is_empty()).then(spawn_tray_popup_input_hooks).flatten(),
                input_hooks_armed: !initial_popups.is_empty(),
                known_popups: initial_popups,
                menubar_rect_px,
                icon_grace_rect,
                include_win32_menu,
                activate_popup,
                started: Instant::now(),
            };

            let poll_timer = unsafe { SetTimer(None, 0, 75, None) };
            let mut msg = MSG::default();
            while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool()
                && step_popup_guard_message(&mut loop_state, &msg)
            {}

            if poll_timer != 0 {
                unsafe {
                    let _ = KillTimer(None, poll_timer);
                }
            }
            if !win_event_hook.is_invalid() {
                unsafe {
                    let _ = UnhookWinEvent(win_event_hook);
                }
            }
            if let Some(t) = loop_state.hook_tid {
                unsafe {
                    let _ = PostThreadMessageW(t, WM_QUIT, WPARAM(0), LPARAM(0));
                }
            }
            let _ = ACTIVE_TRAY_POPUP_GUARD_TID.compare_exchange(
                tid,
                0,
                Ordering::AcqRel,
                Ordering::Acquire,
            );
        });
}

/// Arms outside-click & `Esc` dismissal + continuous MenuBar clamping for a custom hover flyout
/// without stealing foreground focus from the user's active window.
pub fn arm_tray_hover_popup_guard(
    item: &TrayIconEntry,
    baseline_visible: HashSet<isize>,
    initial_popups: Vec<isize>,
    menubar_rect_px: Option<ScreenRectPx>,
    icon_rect_px: Option<ScreenRectPx>,
) {
    let session_gen = cancel_active_tray_popup_guard_with_kind(true);
    let tree_pids = collect_tray_entry_tree_pids(item);
    arm_tray_popup_session_guard(
        session_gen,
        item.hwnd,
        tree_pids,
        baseline_visible,
        initial_popups,
        menubar_rect_px,
        icon_rect_px,
        false,
        false,
    );
}

/// Version-discovery probe for a tray owner whose `uVersion` is genuinely UNKNOWN (never seen
/// via `NIM_SETVERSION`, absent from Explorer's `ToolbarWindow32`: elevated apps that cannot
/// receive the `TaskbarCreated` broadcast, XAML-only trays, apps that registered with the real
/// explorer tray). The legacy sequence is always sent first; only when it produced NO observable
/// reaction is the same click replayed ONCE in `NOTIFYICON_VERSION_4` packing — still strictly
/// through `u_callback_message`, never as a `WM_CONTEXTMENU` window message. If the app reacts,
/// v4 is remembered as its authoritative version so later clicks go straight to v4.
///
/// Owners whose version was authoritatively read as legacy (`version_verified && version == 0`,
/// e.g. Logitech G HUB in `ToolbarWindow32`) are never probed: `effective.version == 0` alone
/// is not enough, the caller must also have `!version_verified`.
#[allow(clippy::too_many_arguments)]
pub(super) fn probe_unknown_tray_version_with_v4_packing(
    effective: &TrayIconEntry,
    kind: TrayClickKind,
    cursor_pt_phys: (i32, i32),
    anchor_pt_phys: (i32, i32),
    tree_pids: &HashSet<u32>,
    menubar_rect_px: Option<ScreenRectPx>,
    icon_rect_px: Option<ScreenRectPx>,
    baseline_visible: &HashSet<isize>,
    session_gen: u64,
    extra_reacted: &dyn Fn() -> bool,
) -> bool {
    if effective.hwnd == 0 || effective.callback_message == 0 {
        return false;
    }
    let hwnd = HWND(effective.hwnd as *mut c_void);
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return false;
    }
    let mut v4_view = effective.clone();
    v4_view.version = NOTIFYICON_VERSION_4;
    for m in pack_tray_click_messages_with_anchor(&v4_view, kind, cursor_pt_phys, anchor_pt_phys) {
        unsafe {
            let _ = PostMessageW(Some(hwnd), m.message, WPARAM(m.wparam), LPARAM(m.lparam));
        }
    }
    unsafe {
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
    }
    for step_ms in [25u64, 45] {
        thread::sleep(Duration::from_millis(step_ms));
        let found = stabilize_tray_popups_with_icon(
            tree_pids,
            menubar_rect_px,
            icon_rect_px,
            true,
            true,
            Some(baseline_visible),
        );
        if !found.is_empty() || tray_owner_thread_in_menu_mode(effective.hwnd) || extra_reacted() {
            record_verified_tray_callback(
                &effective.id,
                effective.hwnd,
                effective.uid,
                effective.callback_message,
                NOTIFYICON_VERSION_4,
                true,
            );
            if !found.is_empty() {
                arm_tray_popup_session_guard(
                    session_gen,
                    effective.hwnd,
                    tree_pids.clone(),
                    baseline_visible.clone(),
                    found,
                    menubar_rect_px,
                    icon_rect_px,
                    true,
                    true,
                );
            }
            return true;
        }
    }
    false
}

pub(super) fn post_click_popup_stabilizer_burst(
    session_gen: u64,
    item: TrayIconEntry,
    kind: TrayClickKind,
    menubar_rect_px: Option<ScreenRectPx>,
    icon_rect_px: Option<ScreenRectPx>,
    baseline_visible: HashSet<isize>,
    wait_for_detection: bool,
) -> bool {
    let include_win32_menu = matches!(kind, TrayClickKind::LeftClick | TrayClickKind::RightClick);
    let activate_popup = matches!(kind, TrayClickKind::LeftClick | TrayClickKind::RightClick);
    let tree_pids = collect_tray_entry_tree_pids(&item);
    let mut initial_popups = Vec::new();
    let mut native_menu_open = false;

    // Quick initial detection pass: for unverified callbacks (`wait_for_detection == true`),
    // wait up to ~320ms so we know whether the app opened a native menu or needs shell fallback;
    // for verified callbacks, check quickly (`12ms + 32ms`) and immediately hand off sustained
    // clamping + outside-click dismissal to the WinEvent guard thread!
    let delays: &[u64] = if wait_for_detection {
        &[14, 36, 80, 160]
    } else {
        &[12, 32]
    };

    for &delay_ms in delays {
        if ACTIVE_TRAY_POPUP_GUARD_GEN.load(Ordering::Acquire) != session_gen {
            return !initial_popups.is_empty();
        }
        thread::sleep(Duration::from_millis(delay_ms));
        let popups = stabilize_tray_popups_with_icon(
            &tree_pids,
            menubar_rect_px,
            if include_win32_menu {
                icon_rect_px
            } else {
                None
            },
            include_win32_menu,
            activate_popup && initial_popups.is_empty(),
            Some(&baseline_visible),
        );
        if !popups.is_empty() {
            for h in popups {
                if !initial_popups.contains(&h) {
                    initial_popups.push(h);
                }
            }
            break;
        }
        if include_win32_menu && tray_owner_thread_in_menu_mode(item.hwnd) {
            native_menu_open = true;
            break;
        }
    }

    let seen_now = !initial_popups.is_empty() || native_menu_open;
    if ACTIVE_TRAY_POPUP_GUARD_GEN.load(Ordering::Acquire) == session_gen
        && (seen_now || kind == TrayClickKind::RightClick || menubar_rect_px.is_some())
    {
        arm_tray_popup_session_guard(
            session_gen,
            item.hwnd,
            tree_pids,
            baseline_visible,
            initial_popups,
            menubar_rect_px,
            icon_rect_px,
            include_win32_menu,
            activate_popup,
        );
    }
    seen_now
}

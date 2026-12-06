use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, mpsc};
use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITORINFO, MONITOR_DEFAULTTONEAREST, MonitorFromPoint};
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentProcessId, GetCurrentThreadId};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::Shell::NOTIFYICON_VERSION_4;
use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow, BringWindowToTop, CHILDID_SELF, CallNextHookEx, EVENT_OBJECT_CREATE, EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE, EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_SHOW, EnumWindows, GA_ROOT, GUITHREADINFO, GWL_EXSTYLE, GWL_STYLE, GW_OWNER, GetAncestor, GetForegroundWindow, GetGUIThreadInfo, GetMessageW, GetParent, GetWindow, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, HWND_MESSAGE, HWND_TOPMOST, IsIconic, IsWindow, IsWindowVisible, IsZoomed, KBDLLHOOKSTRUCT, KillTimer, MSG, MSLLHOOKSTRUCT, OBJID_WINDOW, PM_NOREMOVE, PM_REMOVE, PeekMessageW, PostMessageW, PostThreadMessageW, SET_WINDOW_POS_FLAGS, SMTO_ABORTIFHUNG, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SendMessageTimeoutW, SetForegroundWindow, SetTimer, SetWindowPos, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_CANCELMODE, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_NULL, WM_QUIT, WM_RBUTTONDOWN, WM_SYSKEYDOWN, WS_CAPTION, WS_EX_NOACTIVATE, WS_EX_TOPMOST, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_THICKFRAME, WindowFromPoint};
use windows::core::BOOL;
use crate::explorer_guard::shell_owner_pid;
use crate::raii::OwnedHandle;
use crate::tray_popup_detector::{TRAY_CLICK_MENU_ALIGN_MAX_WIDTH_DIP, TrayMenuAlignEvent, TrayMenuMenubarAlignFsm};
use crate::window_tracker::{ScreenRectPx, WindowFilterInput, extract_app_install_dirs, is_taskbar_eligible_window, normalize_path_key};
#[cfg(not(test))]
use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, SendInput, VK_MENU};

use super::click::{activate_custom_tray_popup, pack_tray_click_messages_with_anchor, record_verified_tray_callback, tray_owner_thread_in_menu_mode};
use super::enumerate::{is_plumbing_window_class, read_hwnd_class, snapshot_running_processes};
use super::types::{TrayClickKind, TrayIconEntry, WM_TRAY_POPUP_ESCAPE, WM_TRAY_POPUP_OUTSIDE_CLICK, WM_TRAY_POPUP_WINEVENT, monotonic_ms_now, resolve_notify_icon_exe_path};

/// Expands `seed_pids` downward across child processes (`th32ParentProcessID`) up to depth 4
/// via `CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS)` (never expanding `explorer.exe` or self),
/// capturing multi-process tray UI helpers such as Steam's `steamwebhelper.exe` or Electron/CEF
/// subprocesses without calling `OpenProcess`.
fn collect_process_tree_pids(seed_pids: &[u32]) -> HashSet<u32> {
    let self_pid = unsafe { GetCurrentProcessId() };
    let explorer_pid = shell_owner_pid().unwrap_or(0);
    let mut result: HashSet<u32> = seed_pids
        .iter()
        .copied()
        .filter(|&p| p != 0 && p != self_pid && p != explorer_pid)
        .collect();
    if result.is_empty() {
        return result;
    }

    let snap = match unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) } {
        Ok(h) => match OwnedHandle::from_raw(h) {
            Some(g) => g,
            None => return result,
        },
        _ => return result,
    };

    let mut children_by_parent: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut pe = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    if unsafe { Process32FirstW(snap.0, &mut pe) }.is_ok() {
        loop {
            let pid = pe.th32ProcessID;
            let ppid = pe.th32ParentProcessID;
            if pid != 0 && ppid != 0 && pid != self_pid && pid != explorer_pid {
                children_by_parent.entry(ppid).or_default().push(pid);
            }
            pe.dwSize = size_of::<PROCESSENTRY32W>() as u32;
            if unsafe { Process32NextW(snap.0, &mut pe) }.is_err() {
                break;
            }
        }
    }

    let mut frontier: Vec<u32> = result.iter().copied().collect();
    for _depth in 0..4 {
        let mut next = Vec::new();
        for parent in frontier {
            if let Some(kids) = children_by_parent.get(&parent) {
                for &kid in kids {
                    if result.insert(kid) {
                        next.push(kid);
                    }
                }
            }
        }
        if next.is_empty() {
            break;
        }
        frontier = next;
    }

    result
}

pub(super) fn collect_tray_entry_tree_pids(item: &TrayIconEntry) -> HashSet<u32> {
    let mut seeds = Vec::new();
    let resolved_exe = resolve_notify_icon_exe_path(&item.exe_name);
    if !resolved_exe.as_os_str().is_empty() {
        let proc_map = snapshot_running_processes();
        seeds.extend(proc_map.find_pids(&resolved_exe));
        // Also seed sibling/helper processes inside the same non-generic application install root
        // (e.g. `LGHUB\lghub.exe`, `Steam\bin\cef\...\steamwebhelper.exe`, `Google\Gemini\*`,
        // `Huorong\Sysdiag\bin\*`) so sibling UI/popup processes are captured even when spawned by
        // a service or updater parent rather than directly by the tray helper PID.
        let norm_exe = normalize_path_key(&resolved_exe);
        let install_dirs = extract_app_install_dirs(&norm_exe);
        if !install_dirs.is_empty() {
            for (full_path, pids) in &proc_map.by_full_path {
                if install_dirs.iter().any(|dir| {
                    full_path.len() > dir.len()
                        && full_path.starts_with(dir.as_str())
                        && matches!(
                            full_path.as_bytes().get(dir.len()).copied(),
                            Some(b'\\' | b'/')
                        )
                }) {
                    for &p in pids {
                        if p != 0 && !seeds.contains(&p) {
                            seeds.push(p);
                        }
                    }
                }
            }
        }
    }
    if item.hwnd != 0 {
        let h = HWND(item.hwnd as *mut c_void);
        if unsafe { IsWindow(Some(h)) }.as_bool() {
            let mut pid: u32 = 0;
            unsafe {
                let _ = GetWindowThreadProcessId(h, Some(&mut pid));
            }
            if pid != 0 && !seeds.contains(&pid) {
                seeds.push(pid);
            }
        }
    }
    collect_process_tree_pids(&seeds)
}

pub(super) fn query_monitor_bounds_near(pt: (i32, i32)) -> RECT {
    unsafe {
        let hmon = MonitorFromPoint(
            POINT { x: pt.0, y: pt.1 },
            MONITOR_DEFAULTTONEAREST,
        );
        if !hmon.is_invalid() {
            let mut mi = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(hmon, &mut mi).as_bool()
                && mi.rcMonitor.right > mi.rcMonitor.left
                && mi.rcMonitor.bottom > mi.rcMonitor.top
            {
                return mi.rcMonitor;
            }
        }
    }
    RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    }
}

/// Pure geometric & style check classifying whether a visible top-level window belonging to a tray
/// app's process tree is a transient context menu or custom hover flyout (rather than a normal
/// main application window).
#[allow(clippy::too_many_arguments)]
pub(crate) fn is_tray_popup_or_flyout_candidate(
    class_name: &str,
    style: u32,
    ex_style: u32,
    has_owner: bool,
    width: i32,
    height: i32,
    monitor_w: i32,
    monitor_h: i32,
) -> bool {
    if width < 20 || height < 16 {
        return false;
    }
    if class_name == "#32768" {
        return true;
    }
    let lower = class_name.trim().to_ascii_lowercase();
    if is_plumbing_window_class(&lower) {
        return false;
    }
    let max_popup_w = ((monitor_w * 3) / 5).max(560);
    let max_popup_h = (monitor_h - 24).max(900);
    if width > max_popup_w || height > max_popup_h {
        return false;
    }
    if (style & (WS_MINIMIZEBOX.0 | WS_MAXIMIZEBOX.0)) != 0 {
        return false;
    }

    let filter = WindowFilterInput {
        is_visible: true,
        has_owner,
        ex_style,
        cloaked: 0,
        is_own_process: false,
        class_name,
    };
    let taskbar_eligible = is_taskbar_eligible_window(&filter);
    if !taskbar_eligible {
        return true;
    }

    // For unowned non-toolwindow (`taskbar_eligible`) windows, avoid misclassifying frameless
    // main windows (`WeChat`, `Clash`, `QQ`, `Huorong`, etc.) opened on `LeftClick` as transient
    // tray popups: require either an explicit popup/menu/flyout/tooltip window class or a compact
    // fixed-size borderless popup (`!WS_THICKFRAME && !WS_CAPTION`).
    let class_is_explicit_popup = lower.contains("popup")
        || lower.contains("menu")
        || lower.contains("flyout")
        || lower.contains("tip")
        || lower.contains("context")
        || lower.contains("dropdown");
    let is_compact_fixed_popup = (style & WS_POPUP.0) != 0
        && (style & (WS_THICKFRAME.0 | WS_CAPTION.0)) == 0
        && width <= ((monitor_w * 30) / 100).max(460)
        && height <= ((monitor_h * 60) / 100).max(620);

    (class_is_explicit_popup && width <= (monitor_w / 2).max(520)) || is_compact_fixed_popup
}

#[derive(Clone, Copy, Debug)]
pub(super) struct LiveTrayPopupWindow {
    pub(super) hwnd: isize,
    pub(super) pid: u32,
    pub(super) rect: ScreenRectPx,
    pub(super) ex_style: u32,
    pub(super) is_win32_menu: bool,
    /// Unowned, non-tool, taskbar-eligible window (an app main window such as WeChat / Huorong
    /// opened by the click). Such windows may be nudged below the MenuBar but are never made
    /// `HWND_TOPMOST` nor activated by the shell.
    pub(super) is_app_window: bool,
}

static RECENT_TRANSIENT_TRAY_POPUPS: OnceLock<Mutex<HashSet<isize>>> = OnceLock::new();

fn recent_transient_tray_popups() -> &'static Mutex<HashSet<isize>> {
    RECENT_TRANSIENT_TRAY_POPUPS.get_or_init(|| Mutex::new(HashSet::new()))
}

pub(super) fn record_transient_tray_popups(hwnds: &[isize]) {
    if let Ok(mut set) = recent_transient_tray_popups().lock() {
        set.retain(|&raw| {
            let h = HWND(raw as *mut c_void);
            unsafe { IsWindow(Some(h)) }.as_bool() && unsafe { IsWindowVisible(h) }.as_bool()
        });
        for &raw in hwnds {
            if raw != 0 {
                set.insert(raw);
            }
        }
    }
}

/// Captures pre-existing visible top-level windows belonging to `item`'s process tree BEFORE a
/// tray click or hover message is dispatched (excluding any `#32768` menu or window already
/// recorded as an active transient tray popup). Passing this set to
/// [`stabilize_tray_app_popups_excluding`] guarantees persistent app windows (e.g. Steam Friends,
/// Snipaste pinned screenshots, Huorong floating ball) are never moved or closed as tray popups.
pub(super) fn snapshot_tray_visible_hwnds_with_pids(tree_pids: &HashSet<u32>) -> HashSet<isize> {
    if tree_pids.is_empty() {
        return HashSet::new();
    }
    let known_transient: HashSet<isize> = recent_transient_tray_popups()
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default();

    struct Ctx<'a> {
        pids: &'a HashSet<u32>,
        transient: &'a HashSet<isize>,
        self_pid: u32,
        out: HashSet<isize>,
    }

    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut Ctx<'_>) };
        let raw = hwnd.0 as isize;
        if hwnd.0.is_null()
            || ctx.transient.contains(&raw)
            || !unsafe { IsWindowVisible(hwnd) }.as_bool()
            || unsafe { IsIconic(hwnd) }.as_bool()
        {
            return BOOL(1);
        }
        let mut pid: u32 = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        if pid == 0 || (pid == ctx.self_pid && !ctx.pids.contains(&pid)) {
            return BOOL(1);
        }
        let cls = read_hwnd_class(hwnd);
        let lower = cls.trim().to_ascii_lowercase();
        if is_plumbing_window_class(&lower) {
            return BOOL(1);
        }
        if ctx.pids.contains(&pid) {
            if cls != "#32768" {
                ctx.out.insert(raw);
            }
        } else if cls == "#32768" {
            // Record pre-existing `#32768` menus owned by unrelated processes so
            // `include_any_win32_menu` never mistakes an already-open desktop menu for a popup
            // newly opened by this tray click.
            ctx.out.insert(raw);
        }
        BOOL(1)
    }

    let mut ctx = Ctx {
        pids: tree_pids,
        transient: &known_transient,
        self_pid: unsafe { GetCurrentProcessId() },
        out: HashSet::new(),
    };
    unsafe {
        let _ = EnumWindows(Some(enum_cb), LPARAM(&mut ctx as *mut Ctx<'_> as isize));
    }
    ctx.out
}

pub fn snapshot_tray_app_visible_hwnds(item: &TrayIconEntry) -> HashSet<isize> {
    let tree_pids = collect_tray_entry_tree_pids(item);
    snapshot_tray_visible_hwnds_with_pids(&tree_pids)
}

pub(super) fn enumerate_live_tray_popups_filtered(
    tree_pids: &HashSet<u32>,
    include_any_win32_menu: bool,
    excluded_hwnds: Option<&HashSet<isize>>,
) -> Vec<LiveTrayPopupWindow> {
    struct Ctx<'a> {
        pids: &'a HashSet<u32>,
        include_any_menu: bool,
        excluded: Option<&'a HashSet<isize>>,
        self_pid: u32,
        out: Vec<LiveTrayPopupWindow>,
    }

    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut Ctx<'_>) };
        let raw = hwnd.0 as isize;
        if hwnd.0.is_null()
            || ctx.excluded.is_some_and(|ex| ex.contains(&raw))
            || !unsafe { IsWindowVisible(hwnd) }.as_bool()
            || unsafe { IsIconic(hwnd) }.as_bool()
        {
            return BOOL(1);
        }
        let mut pid: u32 = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        if pid == 0 || (pid == ctx.self_pid && !ctx.pids.contains(&pid)) {
            return BOOL(1);
        }
        let cls = read_hwnd_class(hwnd);
        let is_win32_menu = cls == "#32768";
        let in_tree = ctx.pids.contains(&pid) || (ctx.include_any_menu && is_win32_menu);
        if !in_tree {
            return BOOL(1);
        }
        let mut rc = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut rc) }.is_err() {
            return BOOL(1);
        }
        let w = rc.right - rc.left;
        let h = rc.bottom - rc.top;
        let mon = query_monitor_bounds_near(((rc.left + rc.right) / 2, (rc.top + rc.bottom) / 2));
        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
        let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
        let has_owner = unsafe { GetWindow(hwnd, GW_OWNER) }
            .map(|o| !o.0.is_null())
            .unwrap_or(false);
        if is_tray_popup_or_flyout_candidate(
            &cls,
            style,
            ex_style,
            has_owner,
            w,
            h,
            mon.right - mon.left,
            mon.bottom - mon.top,
        ) {
            let is_app_window = !is_win32_menu
                && is_taskbar_eligible_window(&WindowFilterInput {
                    is_visible: true,
                    has_owner,
                    ex_style,
                    cloaked: 0,
                    is_own_process: false,
                    class_name: &cls,
                });
            ctx.out.push(LiveTrayPopupWindow {
                hwnd: raw,
                pid,
                rect: ScreenRectPx::new(rc.left, rc.top, rc.right, rc.bottom),
                ex_style,
                is_win32_menu,
                is_app_window,
            });
        }
        BOOL(1)
    }

    let mut ctx = Ctx {
        pids: tree_pids,
        include_any_menu: include_any_win32_menu,
        excluded: excluded_hwnds,
        self_pid: unsafe { GetCurrentProcessId() },
        out: Vec::new(),
    };
    unsafe {
        let _ = EnumWindows(Some(enum_cb), LPARAM(&mut ctx as *mut Ctx<'_> as isize));
    }
    ctx.out
}

/// Computes the clamped `(x, y)` top-left position for a third-party tray popup/menu window so it
/// never overlaps the top `MenuBar` strip (`[menubar_rect.top, menubar_rect.bottom)`), never spawns
/// offscreen above `monitor.top` (`y < 0` when apps assume a bottom taskbar and subtract popup
/// height from `rc.top == 0`), and stays inside `monitor` bounds.
pub fn compute_clamped_tray_popup_origin(
    popup_rect: ScreenRectPx,
    menubar_rect: ScreenRectPx,
    monitor: RECT,
) -> Option<(i32, i32)> {
    if popup_rect.is_empty() || menubar_rect.is_empty() {
        return None;
    }
    let w = (popup_rect.right - popup_rect.left).max(1);
    let h = (popup_rect.bottom - popup_rect.top).max(1);
    let min_x = monitor.left + 4;
    let max_x = (monitor.right - 4 - w).max(min_x);
    let mut next_x = popup_rect.left.clamp(min_x, max_x);
    let mut next_y = popup_rect.top;

    let horizontally_on_menubar_monitor =
        popup_rect.right > menubar_rect.left && popup_rect.left < menubar_rect.right;
    let min_y = if horizontally_on_menubar_monitor && menubar_rect.top <= monitor.top + 12 {
        menubar_rect.bottom
    } else {
        monitor.top + 4
    };

    // Push any popup whose top edge lands inside the MenuBar OR offscreen above `min_y`
    // (including `y < 0` bottom-taskbar flyout formulas) cleanly flush with `min_y`.
    if next_y < min_y {
        next_y = min_y;
    }

    let max_y = (monitor.bottom - 4 - h).max(min_y);
    if next_y > max_y {
        next_y = max_y;
    }
    next_x = next_x.clamp(min_x, max_x);

    if next_x != popup_rect.left || next_y != popup_rect.top {
        Some((next_x, next_y))
    } else {
        None
    }
}

pub(super) fn is_cursor_over_tray_popups_with_pids(
    tree_pids: &HashSet<u32>,
    screen_pt_phys: (i32, i32),
    excluded_hwnds: Option<&HashSet<isize>>,
) -> bool {
    if tree_pids.is_empty() {
        return false;
    }
    let known_transient: HashSet<isize> = recent_transient_tray_popups()
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default();
    let popups = enumerate_live_tray_popups_filtered(tree_pids, false, excluded_hwnds);
    if popups.is_empty() {
        return false;
    }
    let has_tracked_for_tree = popups.iter().any(|p| known_transient.contains(&p.hwnd));
    let (sx, sy) = screen_pt_phys;
    if popups.iter().any(|p| {
        let seam_top = p.rect.top - 8;
        sx >= p.rect.left - 4
            && sx < p.rect.right + 4
            && sy >= seam_top
            && sy < p.rect.bottom + 4
            && (excluded_hwnds.is_some()
                || !has_tracked_for_tree
                || known_transient.contains(&p.hwnd))
    }) {
        return true;
    }

    let hit = unsafe { WindowFromPoint(POINT { x: sx, y: sy }) };
    if hit.0.is_null() {
        return false;
    }
    let root = unsafe { GetAncestor(hit, GA_ROOT) };
    let target = if root.0.is_null() { hit } else { root };
    popups.iter().any(|p| p.hwnd == target.0 as isize)
}

/// Returns `true` when `screen_pt_phys` currently lies over (or across the `<= 8px` MenuBar seam
/// above) a visible popup/flyout window owned by `item`'s process tree, excluding `excluded_hwnds`.
pub fn is_cursor_over_tray_app_popup_excluding(
    item: &TrayIconEntry,
    screen_pt_phys: (i32, i32),
    excluded_hwnds: &HashSet<isize>,
) -> bool {
    let tree_pids = collect_tray_entry_tree_pids(item);
    is_cursor_over_tray_popups_with_pids(&tree_pids, screen_pt_phys, Some(excluded_hwnds))
}

/// Returns `true` when `screen_pt_phys` currently lies over (or across the `<= 8px` MenuBar seam
/// above) a visible popup/flyout window owned by `item`'s process tree, even if `WindowFromPoint`
/// hits a `HTTRANSPARENT` outer shadow border around the flyout.
pub fn is_cursor_over_tray_app_popup(item: &TrayIconEntry, screen_pt_phys: (i32, i32)) -> bool {
    let tree_pids = collect_tray_entry_tree_pids(item);
    is_cursor_over_tray_popups_with_pids(&tree_pids, screen_pt_phys, None)
}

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

pub(super) fn stabilize_tray_popups_with_pids(
    tree_pids: &HashSet<u32>,
    menubar_rect_px: Option<ScreenRectPx>,
    include_any_win32_menu: bool,
    activate_popup: bool,
    excluded_hwnds: Option<&HashSet<isize>>,
) -> Vec<isize> {
    if tree_pids.is_empty() && !include_any_win32_menu {
        return Vec::new();
    }
    let popups = enumerate_live_tray_popups_filtered(
        tree_pids,
        include_any_win32_menu,
        excluded_hwnds,
    );
    // Iterate bottom-to-top (`rev()`) because `EnumWindows` yields windows top-to-bottom: when
    // promoting multiple non-topmost popups (e.g. a parent menu and its cascading submenu) to
    // `HWND_TOPMOST` on first discovery, bottom-to-top promotion keeps child submenus strictly on
    // top of parent menus!
    let hwnds: Vec<isize> = popups.iter().map(|p| p.hwnd).collect();
    for p in popups.iter().rev() {
        let h = HWND(p.hwnd as *mut c_void);
        let needs_topmost = (p.ex_style & WS_EX_TOPMOST.0) == 0 && !p.is_app_window;
        if let Some(bar_rc) = menubar_rect_px {
            let mon = query_monitor_bounds_near((
                (p.rect.left + p.rect.right) / 2,
                (p.rect.top + p.rect.bottom) / 2,
            ));
            if let Some((nx, ny)) = compute_clamped_tray_popup_origin(p.rect, bar_rc, mon) {
                unsafe {
                    if needs_topmost {
                        let _ = set_window_pos_topmost_with_foreground_rights(
                            h,
                            nx,
                            ny,
                            SWP_NOSIZE | SWP_NOACTIVATE,
                        );
                    } else {
                        // Preserve relative Z-order among already-`WS_EX_TOPMOST` cascading
                        // `#32768` submenus while clamping coordinates below the MenuBar.
                        let _ = SetWindowPos(
                            h,
                            None,
                            nx,
                            ny,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                }
            } else if needs_topmost {
                // Only promote to `HWND_TOPMOST` once when `WS_EX_TOPMOST` is absent; calling
                // `SetWindowPos(HWND_TOPMOST)` unconditionally on already-topmost popups emits
                // `EVENT_OBJECT_LOCATIONCHANGE` in a tight loop and buries child submenus.
                let _ = set_window_pos_topmost_with_foreground_rights(
                    h,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
        }
        // Never activate a native `#32768` menu (foregrounding the menu window itself deactivates
        // its owner and ends `TrackPopupMenu` instantly) nor an app main window. Custom popups
        // (Qt / Electron / CEF menus & flyouts) are activated so they receive deactivation and
        // close themselves when the user clicks elsewhere.
        if activate_popup
            && !p.is_win32_menu
            && !p.is_app_window
            && (p.ex_style & WS_EX_NOACTIVATE.0) == 0
        {
            activate_custom_tray_popup(h, p.pid);
        }
    }
    if !hwnds.is_empty() {
        record_transient_tray_popups(&hwnds);
    }
    hwnds
}

/// Variant of [`stabilize_tray_app_popups`] that skips `excluded_hwnds` (pre-existing visible app
/// windows captured via [`snapshot_tray_app_visible_hwnds`] before hover/click).
pub fn stabilize_tray_app_popups_excluding(
    item: &TrayIconEntry,
    menubar_rect_px: Option<ScreenRectPx>,
    include_any_win32_menu: bool,
    activate_popup: bool,
    excluded_hwnds: &HashSet<isize>,
) -> Vec<isize> {
    let tree_pids = collect_tray_entry_tree_pids(item);
    stabilize_tray_popups_with_pids(
        &tree_pids,
        menubar_rect_px,
        include_any_win32_menu,
        activate_popup,
        Some(excluded_hwnds),
    )
}

/// Inspects live popup/menu/flyout windows belonging to `item`'s process tree, repositions any
/// popup overlapping `menubar_rect_px` cleanly flush below `menubar_rect_px.bottom`, optionally
/// promotes/activates context-menu popups, and returns the live popup `HWND`s discovered.
pub fn stabilize_tray_app_popups(
    item: &TrayIconEntry,
    menubar_rect_px: Option<ScreenRectPx>,
    include_any_win32_menu: bool,
    activate_popup: bool,
) -> Vec<isize> {
    let tree_pids = collect_tray_entry_tree_pids(item);
    stabilize_tray_popups_with_pids(
        &tree_pids,
        menubar_rect_px,
        include_any_win32_menu,
        activate_popup,
        None,
    )
}

pub(super) static ACTIVE_TRAY_POPUP_GUARD_GEN: AtomicU64 = AtomicU64::new(0);
pub(super) static ACTIVE_TRAY_POPUP_GUARD_TID: AtomicU32 = AtomicU32::new(0);
static ACTIVE_TRAY_POPUP_GUARD_IS_HOVER: AtomicBool = AtomicBool::new(false);

fn cancel_active_tray_popup_guard_with_kind(is_hover: bool) -> u64 {
    let next_gen = ACTIVE_TRAY_POPUP_GUARD_GEN.fetch_add(1, Ordering::AcqRel) + 1;
    ACTIVE_TRAY_POPUP_GUARD_IS_HOVER.store(is_hover, Ordering::Release);
    let prev_tid = ACTIVE_TRAY_POPUP_GUARD_TID.swap(0, Ordering::AcqRel);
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
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

unsafe extern "system" fn tray_popup_kbd_ll_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code >= 0 && lparam.0 != 0 {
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
    let mut pid: u32 = 0;
    unsafe {
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid != 0 && pid == crate::window_tracker::current_process_id_cached() {
        return;
    }
    if matches!(
        event,
        EVENT_OBJECT_SHOW | EVENT_OBJECT_HIDE | EVENT_OBJECT_DESTROY | EVENT_OBJECT_LOCATIONCHANGE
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
}

pub(super) fn force_dismiss_lingering_tray_popups(
    owner_hwnd: isize,
    tree_pids: &HashSet<u32>,
    tracked_popups: &[isize],
    baseline_visible: &HashSet<isize>,
    session_gen: u64,
) {
    if ACTIVE_TRAY_POPUP_GUARD_GEN.load(Ordering::Acquire) != session_gen {
        return;
    }
    let current = enumerate_live_tray_popups_filtered(tree_pids, true, Some(baseline_visible));
    let mut targets: Vec<(isize, bool)> = current
        .iter()
        .map(|p| (p.hwnd, p.is_win32_menu))
        .collect();
    for &raw in tracked_popups {
        if raw != 0
            && !baseline_visible.contains(&raw)
            && !targets.iter().any(|&(h, _)| h == raw)
        {
            let h = HWND(raw as *mut c_void);
            if unsafe { IsWindow(Some(h)) }.as_bool() && unsafe { IsWindowVisible(h) }.as_bool() {
                let is_menu = read_hwnd_class(h) == "#32768";
                targets.push((raw, is_menu));
            }
        }
    }
    if targets.is_empty() {
        return;
    }

    // Explorer-faithful, NON-destructive dismissal:
    // - Native `#32768` menus: ask the menu's owning GUI thread to leave its modal menu loop with
    //   `WM_CANCELMODE` (exactly what the system does when the owner loses activation).
    // - Custom popups / hover flyouts own their lifetime (`NIN_POPUPCLOSE`, deactivation, their own
    //   cursor timers). We never fake `WM_ACTIVATE(WA_INACTIVE)` / `WM_KILLFOCUS` / `Esc`, never
    //   `WM_CLOSE` and never `SW_HIDE` them: those fake messages desynchronised focus state in apps
    //   whose main window was mistaken for a popup (perceived as a frozen app) and permanently
    //   destroyed reusable singleton flyouts.
    let mut cancelled_owner_threads: HashSet<u32> = HashSet::new();
    for &(raw, is_menu) in &targets {
        if !is_menu {
            continue;
        }
        let h = HWND(raw as *mut c_void);
        let tid = unsafe { GetWindowThreadProcessId(h, None) };
        if tid != 0 && cancelled_owner_threads.insert(tid) {
            let mut gti = GUITHREADINFO {
                cbSize: size_of::<GUITHREADINFO>() as u32,
                ..Default::default()
            };
            if unsafe { GetGUIThreadInfo(tid, &mut gti) }.is_ok() {
                for menu_owner in [gti.hwndMenuOwner, gti.hwndActive] {
                    if !menu_owner.0.is_null() && unsafe { IsWindow(Some(menu_owner)) }.as_bool() {
                        unsafe {
                            let _ = SendMessageTimeoutW(
                                menu_owner,
                                WM_CANCELMODE,
                                WPARAM(0),
                                LPARAM(0),
                                SMTO_ABORTIFHUNG,
                                40,
                                None,
                            );
                            let _ = PostMessageW(Some(menu_owner), WM_NULL, WPARAM(0), LPARAM(0));
                        }
                    }
                }
            }
        }
        unsafe {
            let _ = SendMessageTimeoutW(
                h,
                WM_CANCELMODE,
                WPARAM(0),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                40,
                None,
            );
        }
    }

    if !cancelled_owner_threads.is_empty() && owner_hwnd != 0 {
        let oh = HWND(owner_hwnd as *mut c_void);
        let owner_tid = unsafe { GetWindowThreadProcessId(oh, None) };
        if owner_tid != 0
            && !cancelled_owner_threads.contains(&owner_tid)
            && unsafe { IsWindow(Some(oh)) }.as_bool()
        {
            unsafe {
                let _ = SendMessageTimeoutW(
                    oh,
                    WM_CANCELMODE,
                    WPARAM(0),
                    LPARAM(0),
                    SMTO_ABORTIFHUNG,
                    40,
                    None,
                );
                let _ = PostMessageW(Some(oh), WM_NULL, WPARAM(0), LPARAM(0));
            }
        }
    }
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
            let _ = tx.send(tid);
            unsafe {
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {}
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

/// Arms an event-driven popup clamping + outside-click dismissal session (`SetWinEventHook` for
/// `EVENT_OBJECT_SHOW` / `EVENT_OBJECT_LOCATIONCHANGE`, installing `WH_MOUSE_LL` +
/// `WH_KEYBOARD_LL` strictly once a transient popup appears and unhooking immediately once it
/// closes).
#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_lines)]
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
            if ACTIVE_TRAY_POPUP_GUARD_GEN.load(Ordering::Acquire) != session_gen {
                return;
            }
            ACTIVE_TRAY_POPUP_GUARD_TID.store(tid, Ordering::Release);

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

            let mut hook_tid: Option<u32> = None;
            let mut input_hooks_armed = false;
            let mut activated_once = !initial_popups.is_empty();
            let mut known_popups = initial_popups;

            if !known_popups.is_empty() {
                hook_tid = spawn_tray_popup_input_hooks();
                input_hooks_armed = true;
            }

            let poll_timer = unsafe { SetTimer(None, 0, 75, None) };
            let started = Instant::now();

            let mut msg = MSG::default();
            while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
                if ACTIVE_TRAY_POPUP_GUARD_GEN.load(Ordering::Acquire) != session_gen {
                    break;
                }

                // Drain queued `WM_TRAY_POPUP_WINEVENT` bursts so rapid `LOCATIONCHANGE` events
                // coalesce into one clamping pass.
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

                let live_popups = stabilize_tray_popups_with_pids(
                    &tree_pids,
                    menubar_rect_px,
                    include_win32_menu,
                    activate_popup && !activated_once,
                    Some(&baseline_visible),
                );
                if !live_popups.is_empty() {
                    activated_once = true;
                    for &h in &live_popups {
                        if !known_popups.contains(&h) {
                            known_popups.push(h);
                        }
                    }
                    if !input_hooks_armed {
                        hook_tid = spawn_tray_popup_input_hooks();
                        input_hooks_armed = true;
                    }
                }

                if known_popups.is_empty() {
                    // Wait up to 950ms for cold-starting CEF / Electron / WebView2 menus; if none
                    // appeared (e.g. LeftClick opened a main window), exit cleanly with 0 hooks.
                    if started.elapsed() >= Duration::from_millis(950) {
                        break;
                    }
                    continue;
                }

                let any_known_still_visible = !live_popups.is_empty()
                    || known_popups.iter().any(|&raw| {
                        let h = HWND(raw as *mut c_void);
                        unsafe { IsWindow(Some(h)) }.as_bool()
                            && unsafe { IsWindowVisible(h) }.as_bool()
                    });
                if !any_known_still_visible {
                    break;
                }

                if msg.message == WM_TRAY_POPUP_OUTSIDE_CLICK {
                    let sx = msg.wParam.0 as i32;
                    let sy = msg.lParam.0 as i32;
                    if started.elapsed() < Duration::from_millis(180)
                        && icon_grace_rect.is_some_and(|r| r.contains_point(sx, sy))
                    {
                        continue;
                    }
                    let inside_popup = known_popups.iter().any(|&raw| {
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
                        if ACTIVE_TRAY_POPUP_GUARD_GEN.load(Ordering::Acquire) == session_gen {
                            force_dismiss_lingering_tray_popups(
                                owner_hwnd,
                                &tree_pids,
                                &known_popups,
                                &baseline_visible,
                                session_gen,
                            );
                        }
                        break;
                    }
                } else if msg.message == WM_TRAY_POPUP_ESCAPE {
                    thread::sleep(Duration::from_millis(25));
                    if ACTIVE_TRAY_POPUP_GUARD_GEN.load(Ordering::Acquire) == session_gen {
                        force_dismiss_lingering_tray_popups(
                            owner_hwnd,
                            &tree_pids,
                            &known_popups,
                            &baseline_visible,
                            session_gen,
                        );
                    }
                    break;
                }
            }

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
            if let Some(t) = hook_tid {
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

/// Dismisses any lingering transient custom hover flyout belonging to `item` (excluding
/// `baseline_visible` windows) once the pointer has left both the tray icon and the flyout,
/// without ever cancelling an active click-triggered context-menu session guard.
pub fn dismiss_lingering_hover_popups_excluding(
    item: &TrayIconEntry,
    baseline_visible: &HashSet<isize>,
) {
    if ACTIVE_TRAY_POPUP_GUARD_TID.load(Ordering::Acquire) != 0
        && !ACTIVE_TRAY_POPUP_GUARD_IS_HOVER.load(Ordering::Acquire)
    {
        return;
    }
    let tree_pids = collect_tray_entry_tree_pids(item);
    if tree_pids.is_empty() {
        return;
    }
    let current = enumerate_live_tray_popups_filtered(&tree_pids, false, Some(baseline_visible));
    if current.is_empty() {
        return;
    }
    let session_gen = cancel_active_tray_popup_guard_with_kind(true);
    let tracked: Vec<isize> = current.iter().map(|p| p.hwnd).collect();
    force_dismiss_lingering_tray_popups(
        item.hwnd,
        &tree_pids,
        &tracked,
        baseline_visible,
        session_gen,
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
        let found = stabilize_tray_popups_with_pids(
            tree_pids,
            menubar_rect_px,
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
        let popups = stabilize_tray_popups_with_pids(
            &tree_pids,
            menubar_rect_px,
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
pub(super) const MK_LBUTTON_FLAG: usize = 0x0001;
/// Win32 `MK_RBUTTON` (`0x0002`) `wParam` flag for `WM_RBUTTONDOWN`.
pub(super) const MK_RBUTTON_FLAG: usize = 0x0002;

/// Undoes the [`force_grant_tray_foreground`] pre-activation when the tray app stayed
/// silent (no popup / menu / window reaction): if the still-invisible owner window is the
/// foreground window, hand activation back to the previous foreground window so keyboard focus
/// is never stranded on a hidden tray host ("frozen app" symptom).
pub(super) fn restore_foreground_after_silent_tray_handoff(owner_hwnd: HWND, prev_fg: HWND) {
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
pub(super) fn record_tray_menu_owner(owner_hwnd: isize, owner_pid: u32) {
    if owner_hwnd != 0
        && let Ok(mut guard) = LAST_TRAY_MENU_OWNER.lock()
    {
        *guard = Some((owner_hwnd, owner_pid));
    }
}

/// Active click-triggered MenuBar-alignment FSM (see `TrayMenuMenubarAlignFsm`). Guarded by a
/// cheap atomic so `win_event_proc` pays a single load while no tray click is pending.
static TRAY_MENU_ALIGN_ACTIVE: AtomicBool = AtomicBool::new(false);

fn tray_menu_align_fsm() -> &'static Mutex<Option<TrayMenuMenubarAlignFsm>> {
    static SLOT: OnceLock<Mutex<Option<TrayMenuMenubarAlignFsm>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

/// Arms the `TRAY_CLICK_MENU_ALIGN_WINDOW_MS` window during which popups / `#32768` menus
/// shown by any pid in `tree_pids` whose top edge invades the MenuBar strip are moved down to
/// `menubar.bottom + 2` exactly once per `HWND` (strictly single-shot, zero loops).
pub fn arm_tray_menu_menubar_align(
    tree_pids: &HashSet<u32>,
    menubar_rect_px: Option<ScreenRectPx>,
) {
    let Some(bar) = menubar_rect_px.filter(|r| !r.is_empty()) else {
        return;
    };
    if tree_pids.is_empty() {
        return;
    }
    let fsm = TrayMenuMenubarAlignFsm::arm(tree_pids.clone(), bar, monotonic_ms_now());
    if let Ok(mut guard) = tray_menu_align_fsm().lock() {
        *guard = Some(fsm);
        TRAY_MENU_ALIGN_ACTIVE.store(true, Ordering::Release);
    }
}

/// `win_event_proc` fast path: zero-lock atomic check first, then at most one short critical
/// section per event inside the armed window. `SetWindowPos` runs strictly outside the lock.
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
    let mut rc = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut rc) }.is_err() {
        return;
    }
    let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
    let is_maximized = unsafe { IsZoomed(hwnd) }.as_bool();
    let is_menu_class = read_hwnd_class(hwnd) == "#32768";
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
    let max_width_px = (TRAY_CLICK_MENU_ALIGN_MAX_WIDTH_DIP * scale).round() as i32;
    // A window that would earn its own taskbar button is an application main window (e.g. a
    // compact `WS_POPUP` tool window opened by a LEFT click), never a menu or flyout.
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
        hwnd: hwnd.0 as isize,
        rect: ScreenRectPx::new(rc.left, rc.top, rc.right, rc.bottom),
        style,
        is_maximized: is_menu_class || is_maximized || is_app_window,
        is_menu_class,
        max_width_px,
        now_ms,
    };
    let mut move_req = None;
    let mut disarm = false;
    if let Ok(mut guard) = tray_menu_align_fsm().lock() {
        match guard.as_mut() {
            Some(fsm) => {
                if fsm.is_within_window(now_ms) {
                    move_req = fsm.on_event(&ev);
                } else {
                    *guard = None;
                    disarm = true;
                }
            }
            None => disarm = true,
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
    let _ = set_window_pos_topmost_with_foreground_rights(
        HWND(mv.hwnd as *mut c_void),
        mv.x,
        mv.y,
        SWP_NOSIZE | SWP_NOACTIVATE,
    );
}


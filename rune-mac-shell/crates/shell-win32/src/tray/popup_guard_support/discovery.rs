use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::{Mutex, OnceLock};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITORINFO, MONITOR_DEFAULTTONEAREST, MonitorFromPoint, MonitorFromRect,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GA_ROOT, GWL_EXSTYLE, GWL_STYLE, GW_OWNER, GetAncestor, GetWindow,
    GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindow,
    IsWindowVisible, WS_CAPTION, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_THICKFRAME,
    WindowFromPoint,
};
use windows::core::BOOL;

use crate::explorer_guard::shell_owner_pid;
use crate::raii::OwnedHandle;
use crate::window_tracker::{
    ScreenRectPx, WindowFilterInput, extract_app_install_dirs, is_taskbar_eligible_window,
    normalize_path_key,
};

use super::super::enumerate::{is_plumbing_window_class, read_hwnd_class, snapshot_running_processes};
use super::super::types::{TrayIconEntry, resolve_notify_icon_exe_path};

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

pub(in crate::tray) fn collect_tray_entry_tree_pids(item: &TrayIconEntry) -> HashSet<u32> {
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

#[inline]
pub(in crate::tray) fn monitor_handle_for_point(pt: (i32, i32)) -> isize {
    unsafe { MonitorFromPoint(POINT { x: pt.0, y: pt.1 }, MONITOR_DEFAULTTONEAREST) }.0 as isize
}

#[inline]
pub(in crate::tray) fn monitor_handle_for_rect(rect: ScreenRectPx) -> isize {
    let rc = RECT {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    };
    unsafe { MonitorFromRect(&rc, MONITOR_DEFAULTTONEAREST) }.0 as isize
}

pub(in crate::tray) fn query_monitor_bounds_for_rect(rect: ScreenRectPx) -> RECT {
    let rc = RECT {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    };
    unsafe {
        let hmon = MonitorFromRect(&rc, MONITOR_DEFAULTTONEAREST);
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
    query_monitor_bounds_near(((rect.left + rect.right) / 2, (rect.top + rect.bottom) / 2))
}

pub(in crate::tray) fn query_monitor_work_area_for_rect(rect: ScreenRectPx) -> RECT {
    let rc = RECT {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    };
    unsafe {
        let hmon = MonitorFromRect(&rc, MONITOR_DEFAULTTONEAREST);
        if !hmon.is_invalid() {
            let mut mi = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(hmon, &mut mi).as_bool() {
                if mi.rcWork.right > mi.rcWork.left && mi.rcWork.bottom > mi.rcWork.top {
                    return mi.rcWork;
                }
                if mi.rcMonitor.right > mi.rcMonitor.left && mi.rcMonitor.bottom > mi.rcMonitor.top {
                    return mi.rcMonitor;
                }
            }
        }
    }
    query_monitor_bounds_near(((rect.left + rect.right) / 2, (rect.top + rect.bottom) / 2))
}

pub(in crate::tray) fn query_monitor_bounds_near(pt: (i32, i32)) -> RECT {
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
pub(in crate::tray) struct LiveTrayPopupWindow {
    pub(in crate::tray) hwnd: isize,
    pub(in crate::tray) pid: u32,
    pub(in crate::tray) rect: ScreenRectPx,
    pub(in crate::tray) ex_style: u32,
    pub(in crate::tray) is_win32_menu: bool,
    /// Unowned, non-tool, taskbar-eligible window (an app main window such as WeChat / Huorong
    /// opened by the click). Such windows may be nudged below the MenuBar but are never made
    /// `HWND_TOPMOST` nor activated by the shell.
    pub(in crate::tray) is_app_window: bool,
}

static RECENT_TRANSIENT_TRAY_POPUPS: OnceLock<Mutex<HashSet<isize>>> = OnceLock::new();

fn recent_transient_tray_popups() -> &'static Mutex<HashSet<isize>> {
    RECENT_TRANSIENT_TRAY_POPUPS.get_or_init(|| Mutex::new(HashSet::new()))
}

pub(in crate::tray) fn record_transient_tray_popups(hwnds: &[isize]) {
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
/// [`super::stabilize_tray_app_popups_excluding`] guarantees persistent app windows (e.g. Steam Friends,
/// Snipaste pinned screenshots, Huorong floating ball) are never moved or closed as tray popups.
pub(in crate::tray) fn snapshot_tray_visible_hwnds_with_pids(tree_pids: &HashSet<u32>) -> HashSet<isize> {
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

pub(in crate::tray) fn enumerate_live_tray_popups_filtered(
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

pub(in crate::tray) fn is_cursor_over_tray_popups_with_pids(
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

//! Zero-flicker dual-path window cloaking (`LWA_ALPHA` + `UpdateLayeredWindow`/UIPI fallback),
//! atomic `BeginDeferWindowPos` handoff, `force_activate_stage_leader`, and iconic pre-warming.

use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;

use shell_win32::{
    CLOAK_LAYERED_ALPHA, LWA_ALPHA_FLAG, LayeredWindowOps, MinAnimateSuppressor,
    SavedLayeredAttributes, WS_EX_LAYERED_BIT, Win32LayeredWindowOps,
    allow_set_foreground_window_any, is_window_uipi_elevated, restore_minimized_window_atomic,
};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAK, DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{RDW_ALLCHILDREN, RDW_FRAME, RDW_INVALIDATE, RedrawWindow};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::WindowsAndMessaging::{
    BeginDeferWindowPos, BringWindowToTop, DeferWindowPos, EndDeferWindowPos, FindWindowExW,
    GetForegroundWindow, GetWindowLongPtrW, GetWindowPlacement, GetWindowThreadProcessId,
    GWL_STYLE, HWND_BOTTOM, HWND_NOTOPMOST, HWND_TOP, HWND_TOPMOST, IsIconic, IsWindow, LWA_ALPHA,
    PostMessageW, SC_MINIMIZE, SW_RESTORE, SW_SHOWMAXIMIZED, SW_SHOWMINNOACTIVE, SW_SHOWNOACTIVATE,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW,
    SetForegroundWindow, SetLayeredWindowAttributes, SetWindowPos, ShowWindowAsync,
    WINDOWPLACEMENT, WM_SYSCOMMAND, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    WS_SYSMENU,
};
use windows::core::{PCWSTR, w};

pub(super) use super::flight_ctrl::{ActiveFlightController, FlightLaunchStyle};

use super::shm_watchdog::{
    CLOAK_FLAG_ADDED_LAYERED, CLOAK_FLAG_DWM_CLOAK, CLOAK_FLAG_HAD_LAYERED, CLOAK_FLAG_MINIMIZED,
    CLOAK_FLAG_TRANSITIONS_DISABLED, WatchdogShmGuard,
};

/// Explicit cloaking strategy decision testable in unit tests without live Win32 processes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloakStrategy {
    LayeredAlpha,
    MinimizedWithSavedRect,
}

/// Flight landing handoff mode: standard windows pre-warm invisibly at `t = 0`, whereas
/// `UpdateLayeredWindow` / elevated UIPI windows get up to `180 ms` hold until fresh WGC paint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlightHandoffPolicy {
    PreWarmedStandard,
    NonPrewarmableHold180ms,
}

/// Identifies Electron / Chromium / Gecko / DComp-child hosts whose GPU child visuals can remain
/// visible on desktop when cloaked solely via top-level `LWA_ALPHA` without minimization.
#[inline]
pub fn is_dcomp_layered_unreliable_window(class_name: &str, has_dcomp_child: bool) -> bool {
    has_dcomp_child
        || class_name.eq_ignore_ascii_case("Chrome_WidgetWin_1")
        || class_name.eq_ignore_ascii_case("Chrome_WidgetWin_0")
        || class_name.eq_ignore_ascii_case("MozillaWindowClass")
}

fn window_has_unreliable_layered_dcomp(hwnd: HWND) -> bool {
    let class_name = super::icon_extractor::window_class_name(hwnd);
    let has_dcomp_child = unsafe {
        FindWindowExW(
            Some(hwnd),
            None,
            w!("Intermediate D3D Window"),
            PCWSTR::null(),
        )
    }
    .is_ok_and(|h| !h.0.is_null())
        || unsafe { FindWindowExW(Some(hwnd), None, w!("D3DProxyWindow"), PCWSTR::null()) }
            .is_ok_and(|h| !h.0.is_null());
    is_dcomp_layered_unreliable_window(&class_name, has_dcomp_child)
}

/// Selects the safe cloak mechanism: windows using `UpdateLayeredWindow` (`WS_EX_LAYERED` without
/// readable `GetLayeredWindowAttributes`, e.g. WeChat/QQ), DirectComposition windows with
/// `WS_EX_NOREDIRECTIONBITMAP` (which ignore `LWA_ALPHA`), DComp child hosts (`Chrome_WidgetWin_1` /
/// `Intermediate D3D Window`), or elevated UIPI windows must NEVER rely on `SetLayeredWindowAttributes`.
#[inline]
pub fn select_cloak_strategy_for_surface(
    orig_ex_style: isize,
    lwa_readable: bool,
    is_elevated_uipi: bool,
    dcomp_layered_unreliable: bool,
) -> CloakStrategy {
    if dcomp_layered_unreliable {
        return CloakStrategy::MinimizedWithSavedRect;
    }
    select_cloak_strategy(orig_ex_style, lwa_readable, is_elevated_uipi)
}

#[inline]
pub fn select_cloak_strategy(
    orig_ex_style: isize,
    lwa_readable: bool,
    is_elevated_uipi: bool,
) -> CloakStrategy {
    let had_layered = (orig_ex_style & WS_EX_LAYERED_BIT) != 0;
    let has_no_redirection = (orig_ex_style & (WS_EX_NOREDIRECTIONBITMAP.0 as isize)) != 0;
    if (had_layered && !lwa_readable) || has_no_redirection || is_elevated_uipi {
        CloakStrategy::MinimizedWithSavedRect
    } else {
        CloakStrategy::LayeredAlpha
    }
}

/// Pure policy deciding between invisible pre-warming and `180 ms` flight canvas landing hold
/// while accounting for Chromium/Electron DComp child visuals.
#[inline]
pub fn choose_flight_handoff_policy_for_surface(
    orig_ex_style: isize,
    lwa_readable: bool,
    is_elevated_uipi: bool,
    dcomp_layered_unreliable: bool,
    _is_iconic: bool,
) -> FlightHandoffPolicy {
    match select_cloak_strategy_for_surface(
        orig_ex_style,
        lwa_readable,
        is_elevated_uipi,
        dcomp_layered_unreliable,
    ) {
        CloakStrategy::LayeredAlpha => FlightHandoffPolicy::PreWarmedStandard,
        CloakStrategy::MinimizedWithSavedRect => FlightHandoffPolicy::NonPrewarmableHold180ms,
    }
}

/// Strategy ordering for minimize-based cloaking (`ShowWindowAsync` vs UIPI-safe `SC_MINIMIZE`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MinimizeCloakPath {
    /// Post `WM_SYSCOMMAND(SC_MINIMIZE)` first (works across UIPI for elevated apps like Argus),
    /// only falling back to `ShowWindowAsync(SW_SHOWMINNOACTIVE)` if posting fails.
    PostSysCommandFirst,
    /// Call non-activating `ShowWindowAsync(SW_SHOWMINNOACTIVE)` first, falling back to
    /// `PostMessageW(WM_SYSCOMMAND, SC_MINIMIZE, 0)` if `ShowWindowAsync` returns `false`.
    ShowWindowAsyncFirst,
}

/// Pure decision helper selecting the minimize dispatch path for cloak fallback.
#[inline]
pub const fn choose_minimize_cloak_path(is_elevated_uipi: bool) -> MinimizeCloakPath {
    if is_elevated_uipi {
        MinimizeCloakPath::PostSysCommandFirst
    } else {
        MinimizeCloakPath::ShowWindowAsyncFirst
    }
}

/// Pure policy deciding between invisible pre-warming and `180 ms` flight canvas landing hold.
#[inline]
pub fn choose_flight_handoff_policy(
    orig_ex_style: isize,
    lwa_readable: bool,
    is_elevated_uipi: bool,
    _is_iconic: bool,
) -> FlightHandoffPolicy {
    match select_cloak_strategy(orig_ex_style, lwa_readable, is_elevated_uipi) {
        CloakStrategy::LayeredAlpha => FlightHandoffPolicy::PreWarmedStandard,
        CloakStrategy::MinimizedWithSavedRect => FlightHandoffPolicy::NonPrewarmableHold180ms,
    }
}

/// Cloak mechanism selected for a given HWND.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloakMethod {
    LayeredAlpha {
        orig_ex_style: isize,
        orig_layered: Option<SavedLayeredAttributes>,
    },
    DwmCloak,
    MinimizedFallback {
        saved_normal_rect_px: Option<(i32, i32, i32, i32)>,
        was_maximized: bool,
    },
}

#[derive(Clone, Debug)]
pub struct WindowCloakEntry {
    pub hwnd: isize,
    pub method: CloakMethod,
}

/// Strips transient `WS_EX_TRANSPARENT` click-through pollution from a captured `orig_ex_style`.
#[inline]
pub fn sanitize_captured_orig_ex_style(ex_style: isize) -> isize {
    ex_style & !(WS_EX_TRANSPARENT.0 as isize)
}

/// Unconditionally self-heals non-ULW windows returning to stage (`alpha = 255`, stripping transient
/// `WS_EX_TRANSPARENT` and added `WS_EX_LAYERED`) while respecting `UpdateLayeredWindow` apps.
pub fn reveal_self_heal_window_with_ops(
    ops: &dyn LayeredWindowOps,
    raw_hwnd: isize,
    saved_orig_ex: Option<isize>,
    saved_lwa: Option<SavedLayeredAttributes>,
) -> bool {
    if raw_hwnd == 0 || !ops.is_window(raw_hwnd) {
        return false;
    }
    let Some(cur_ex) = ops.get_ex_style(raw_hwnd) else {
        return false;
    };
    let cur_has_layered = (cur_ex & WS_EX_LAYERED_BIT) != 0;
    let cur_lwa = cur_has_layered
        .then(|| ops.get_layered_attributes(raw_hwnd))
        .flatten();
    let is_ulw = cur_has_layered
        && cur_lwa.is_none()
        && saved_orig_ex.is_none_or(|orig| (orig & WS_EX_LAYERED_BIT) != 0 && saved_lwa.is_none());
    if is_ulw {
        let target_ex = sanitize_captured_orig_ex_style(saved_orig_ex.unwrap_or(cur_ex));
        if target_ex != cur_ex {
            let _ = ops.set_ex_style(raw_hwnd, target_ex);
        }
        return true;
    }

    if cur_has_layered {
        match saved_lwa.filter(|s| s.alpha > 2) {
            Some(s) => {
                let _ = ops.set_layered_attributes(raw_hwnd, s.color_key, s.alpha, s.flags);
            }
            None => {
                let _ = ops.set_layered_attributes(raw_hwnd, 0, 255, LWA_ALPHA_FLAG);
            }
        }
    }
    let target_ex = match saved_orig_ex {
        Some(orig) => sanitize_captured_orig_ex_style(orig),
        None => sanitize_captured_orig_ex_style(cur_ex) & !WS_EX_LAYERED_BIT,
    };
    let _ = ops.set_ex_style(raw_hwnd, target_ex);
    true
}

/// Tracks every HWND currently hidden by Stage Manager (`is_cloaked` prevents filter re-culling!).
#[derive(Default, Debug)]
pub struct WindowCloakTable {
    entries: HashMap<isize, WindowCloakEntry>,
    clean_orig_ex_styles: HashMap<isize, (isize, Option<SavedLayeredAttributes>)>,
}

impl WindowCloakTable {
    #[inline]
    pub fn contains(&self, hwnd: isize) -> bool {
        self.entries.contains_key(&hwnd)
    }

    #[inline]
    pub fn cloaked_hwnds(&self) -> Vec<isize> {
        self.entries.keys().copied().collect()
    }

    #[inline]
    pub fn is_our_dwm_cloak(&self, hwnd: isize) -> bool {
        matches!(self.entries.get(&hwnd).map(|e| e.method), Some(CloakMethod::DwmCloak))
    }

    #[inline]
    pub fn is_minimized_fallback(&self, hwnd: isize) -> bool {
        matches!(
            self.entries.get(&hwnd).map(|e| e.method),
            Some(CloakMethod::MinimizedFallback { .. })
        )
    }

    /// Captures `orig_ex_style` strictly while `hwnd` is healthy, non-iconic, and free of our
    /// own click-through / `LWA_ALPHA = 1` cloak or Dock Genie contamination.
    pub fn record_healthy_orig_style(&mut self, raw_hwnd: isize) {
        if raw_hwnd == 0 || self.entries.contains_key(&raw_hwnd) {
            return;
        }
        let hwnd = HWND(raw_hwnd as *mut c_void);
        if !unsafe { IsWindow(Some(hwnd)).as_bool() } || unsafe { IsIconic(hwnd).as_bool() } {
            return;
        }
        let ops = Win32LayeredWindowOps;
        let Some(ex) = ops.get_ex_style(raw_hwnd) else {
            return;
        };
        if (ex & (WS_EX_TRANSPARENT.0 as isize)) != 0 {
            return;
        }
        let had_layered = (ex & WS_EX_LAYERED_BIT) != 0;
        let saved_lwa = had_layered
            .then(|| ops.get_layered_attributes(raw_hwnd))
            .flatten();
        if saved_lwa.is_some_and(|s| s.alpha <= 2) {
            return;
        }
        let clean_ex = sanitize_captured_orig_ex_style(ex);
        self.clean_orig_ex_styles
            .entry(raw_hwnd)
            .or_insert((clean_ex, saved_lwa));
    }

    pub fn remove(&mut self, hwnd: isize) {
        self.entries.remove(&hwnd);
        self.clean_orig_ex_styles.remove(&hwnd);
    }

    #[inline]
    pub fn saved_normal_rect_px(&self, hwnd: isize) -> Option<(i32, i32, i32, i32)> {
        match self.entries.get(&hwnd)?.method {
            CloakMethod::MinimizedFallback { saved_normal_rect_px, .. } => saved_normal_rect_px,
            _ => None,
        }
    }
}

/// Breaks Windows foreground lock reliably (`AllowSetForegroundWindow` + temporary
/// `AttachThreadInput` + non-topmost `TOPMOST -> NOTOPMOST` Z-bump + `BringWindowToTop`).
pub fn force_activate_stage_leader(raw_hwnd: isize) {
    if raw_hwnd == 0 {
        return;
    }
    let hwnd = HWND(raw_hwnd as *mut c_void);
    if !unsafe { IsWindow(Some(hwnd)).as_bool() } {
        return;
    }
    allow_set_foreground_window_any();
    let cur_tid = unsafe { GetCurrentThreadId() };
    let fg = unsafe { GetForegroundWindow() };
    let fg_tid = if !fg.0.is_null() {
        unsafe { GetWindowThreadProcessId(fg, None) }
    } else {
        0
    };
    let target_tid = unsafe { GetWindowThreadProcessId(hwnd, None) };
    let attached_fg = fg_tid != 0
        && fg_tid != cur_tid
        && unsafe { AttachThreadInput(cur_tid, fg_tid, true) }.as_bool();
    let attached_target = target_tid != 0
        && target_tid != cur_tid
        && target_tid != fg_tid
        && unsafe { AttachThreadInput(cur_tid, target_tid, true) }.as_bool();

    let was_topmost = Win32LayeredWindowOps
        .get_ex_style(raw_hwnd)
        .is_some_and(|ex| (ex & (WS_EX_TOPMOST.0 as isize)) != 0);
    if !was_topmost {
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_NOTOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }
    unsafe {
        let _ = BringWindowToTop(hwnd);
        let _ = SetForegroundWindow(hwnd);
        if attached_target {
            let _ = AttachThreadInput(cur_tid, target_tid, false);
        }
        if attached_fg {
            let _ = AttachThreadInput(cur_tid, fg_tid, false);
        }
    }
}

/// Pre-warms `IsIconic` standard windows invisibly at flight launch (`alpha = 1 | WS_EX_TRANSPARENT`)
/// so Chromium/Electron swapchains finish presenting before landing. Returns `NonPrewarmableHold180ms`
/// for `UpdateLayeredWindow`/UIPI windows.
pub fn pre_warm_incoming_iconic_window(
    raw_hwnd: isize,
    table: &mut WindowCloakTable,
    wal: Option<&WatchdogShmGuard>,
) -> FlightHandoffPolicy {
    if raw_hwnd == 0 {
        return FlightHandoffPolicy::PreWarmedStandard;
    }
    let is_elevated_uipi = is_window_uipi_elevated(raw_hwnd);
    if is_elevated_uipi {
        return FlightHandoffPolicy::NonPrewarmableHold180ms;
    }
    let hwnd = HWND(raw_hwnd as *mut c_void);
    let ops = Win32LayeredWindowOps;
    let Some(orig_ex_style) = ops.get_ex_style(raw_hwnd) else {
        return FlightHandoffPolicy::NonPrewarmableHold180ms;
    };
    let had_layered = (orig_ex_style & WS_EX_LAYERED_BIT) != 0;
    let saved_lwa = had_layered
        .then(|| ops.get_layered_attributes(raw_hwnd))
        .flatten();
    let is_iconic = unsafe { IsIconic(hwnd).as_bool() };
    let dcomp_unreliable = window_has_unreliable_layered_dcomp(hwnd);
    let policy = choose_flight_handoff_policy_for_surface(
        orig_ex_style,
        saved_lwa.is_some(),
        false,
        dcomp_unreliable,
        is_iconic,
    );
    if policy == FlightHandoffPolicy::PreWarmedStandard && is_iconic {
        if !cloak_prewarm_layered(raw_hwnd, hwnd, orig_ex_style, had_layered, saved_lwa, table, wal) {
            return FlightHandoffPolicy::NonPrewarmableHold180ms;
        }
        let _min_sup = MinAnimateSuppressor::acquire();
        unsafe {
            let _ = ShowWindowAsync(hwnd, SW_SHOWNOACTIVATE);
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindowAsync(hwnd, SW_RESTORE);
            }
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_BOTTOM),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }
    policy
}

fn cloak_prewarm_layered(
    raw_hwnd: isize,
    hwnd: HWND,
    orig_ex_style: isize,
    had_layered: bool,
    saved_lwa: Option<SavedLayeredAttributes>,
    table: &mut WindowCloakTable,
    wal: Option<&WatchdogShmGuard>,
) -> bool {
    let ops = Win32LayeredWindowOps;
    let base_ex = if let Some(existing) = table.entries.get(&raw_hwnd) {
        match existing.method {
            CloakMethod::LayeredAlpha { orig_ex_style, .. } => {
                sanitize_captured_orig_ex_style(orig_ex_style)
            }
            _ => table
                .clean_orig_ex_styles
                .get(&raw_hwnd)
                .map_or_else(|| sanitize_captured_orig_ex_style(orig_ex_style), |&(ex, _)| ex),
        }
    } else if let Some(&(clean_ex, _)) = table.clean_orig_ex_styles.get(&raw_hwnd) {
        clean_ex
    } else {
        sanitize_captured_orig_ex_style(orig_ex_style)
    };
    let clean_lwa = saved_lwa
        .filter(|s| s.alpha > 2)
        .or_else(|| table.clean_orig_ex_styles.get(&raw_hwnd).and_then(|&(_, lwa)| lwa));
    let base_had_layered = (base_ex & WS_EX_LAYERED_BIT) != 0 || had_layered;
    let wal_flags = if base_had_layered {
        CLOAK_FLAG_HAD_LAYERED
    } else {
        CLOAK_FLAG_ADDED_LAYERED
    };
    let packed_lwa = clean_lwa
        .map(|s| (s.alpha as u32) | ((s.flags & 0xFF) << 8))
        .unwrap_or(255);
    if let Some(shm) = wal {
        shm.table().wal_arm_slot(raw_hwnd, base_ex as i32, wal_flags, packed_lwa);
    }
    let transparent_ex = base_ex | WS_EX_LAYERED_BIT | (WS_EX_TRANSPARENT.0 as isize);
    if !ops.set_ex_style(raw_hwnd, transparent_ex) {
        return false;
    }
    let ok = unsafe { SetLayeredWindowAttributes(hwnd, COLORREF(0), CLOAK_LAYERED_ALPHA, LWA_ALPHA) }
        .is_ok();
    if ok && !table.entries.contains_key(&raw_hwnd) {
        table.entries.insert(
            raw_hwnd,
            WindowCloakEntry {
                hwnd: raw_hwnd,
                method: CloakMethod::LayeredAlpha {
                    orig_ex_style: base_ex,
                    orig_layered: clean_lwa,
                },
            },
        );
    }
    ok
}

pub fn cloak_window_zero_flicker(
    raw_hwnd: isize,
    table: &mut WindowCloakTable,
    wal: Option<&WatchdogShmGuard>,
) -> bool {
    if raw_hwnd == 0 || table.contains(raw_hwnd) {
        return table.contains(raw_hwnd);
    }
    let ops = Win32LayeredWindowOps;
    if !ops.is_window(raw_hwnd) {
        return false;
    }
    let hwnd = HWND(raw_hwnd as *mut c_void);
    let is_elevated_uipi = is_window_uipi_elevated(raw_hwnd);
    let trans_flag = if !is_elevated_uipi {
        let one: u32 = 1;
        let trans_ok = unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_TRANSITIONS_FORCEDISABLED,
                (&one as *const u32).cast(),
                size_of::<u32>() as u32,
            )
        }
        .is_ok();
        if trans_ok {
            CLOAK_FLAG_TRANSITIONS_DISABLED
        } else {
            0
        }
    } else {
        0
    };

    let dcomp_unreliable = window_has_unreliable_layered_dcomp(hwnd);
    if !is_elevated_uipi && !dcomp_unreliable {
        if try_cloak_layered_alpha(
            raw_hwnd,
            hwnd,
            trans_flag,
            is_elevated_uipi,
            dcomp_unreliable,
            table,
            wal,
        ) {
            return true;
        }
        if try_cloak_dwm_fallback(raw_hwnd, hwnd, trans_flag, table, wal) {
            return true;
        }
    }
    try_cloak_minimize_fallback(raw_hwnd, hwnd, trans_flag, is_elevated_uipi, table, wal)
}

fn try_cloak_layered_alpha(
    raw_hwnd: isize,
    hwnd: HWND,
    trans_flag: u32,
    is_elevated_uipi: bool,
    dcomp_unreliable: bool,
    table: &mut WindowCloakTable,
    wal: Option<&WatchdogShmGuard>,
) -> bool {
    let ops = Win32LayeredWindowOps;
    let Some(raw_ex_style) = ops.get_ex_style(raw_hwnd) else {
        return false;
    };
    let (orig_ex_style, saved_lwa) = if let Some(&(clean_ex, clean_lwa)) = table.clean_orig_ex_styles.get(&raw_hwnd) {
        (clean_ex, clean_lwa)
    } else {
        let had = (raw_ex_style & WS_EX_LAYERED_BIT) != 0;
        let lwa = had
            .then(|| ops.get_layered_attributes(raw_hwnd))
            .flatten()
            .filter(|s| s.alpha > 2);
        (sanitize_captured_orig_ex_style(raw_ex_style), lwa)
    };
    let had_layered = (orig_ex_style & WS_EX_LAYERED_BIT) != 0;
    if select_cloak_strategy_for_surface(
        orig_ex_style,
        saved_lwa.is_some(),
        is_elevated_uipi,
        dcomp_unreliable,
    ) != CloakStrategy::LayeredAlpha
    {
        return false;
    }
    let wal_flags = trans_flag
        | if had_layered {
            CLOAK_FLAG_HAD_LAYERED
        } else {
            CLOAK_FLAG_ADDED_LAYERED
        };
    let packed_lwa = saved_lwa
        .map(|s| (s.alpha as u32) | ((s.flags & 0xFF) << 8))
        .unwrap_or(255);
    if let Some(shm) = wal {
        shm.table().wal_arm_slot(raw_hwnd, orig_ex_style as i32, wal_flags, packed_lwa);
    }
    let cloaked_ex = orig_ex_style | WS_EX_LAYERED_BIT | (WS_EX_TRANSPARENT.0 as isize);
    if ops.set_ex_style(raw_hwnd, cloaked_ex) {
        let lwa_ok = unsafe {
            SetLayeredWindowAttributes(hwnd, COLORREF(0), 0, LWA_ALPHA).is_ok()
                || SetLayeredWindowAttributes(hwnd, COLORREF(0), CLOAK_LAYERED_ALPHA, LWA_ALPHA)
                    .is_ok()
        };
        if lwa_ok {
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_BOTTOM),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
                let _ = RedrawWindow(
                    Some(hwnd),
                    None,
                    None,
                    RDW_INVALIDATE | RDW_FRAME | RDW_ALLCHILDREN,
                );
            }
            table.entries.insert(
                raw_hwnd,
                WindowCloakEntry {
                    hwnd: raw_hwnd,
                    method: CloakMethod::LayeredAlpha {
                        orig_ex_style,
                        orig_layered: saved_lwa,
                    },
                },
            );
            return true;
        }
        let _ = ops.set_ex_style(raw_hwnd, orig_ex_style);
    }
    if let Some(shm) = wal {
        shm.table().wal_release_slot(raw_hwnd);
    }
    false
}

fn try_cloak_dwm_fallback(
    raw_hwnd: isize,
    hwnd: HWND,
    trans_flag: u32,
    table: &mut WindowCloakTable,
    wal: Option<&WatchdogShmGuard>,
) -> bool {
    let one: u32 = 1;
    if let Some(shm) = wal {
        shm.table().wal_arm_slot(raw_hwnd, 0, CLOAK_FLAG_DWM_CLOAK | trans_flag, 255);
    }
    let ok = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_CLOAK,
            (&one as *const u32).cast(),
            size_of::<u32>() as u32,
        )
    }
    .is_ok();
    if ok {
        table.entries.insert(
            raw_hwnd,
            WindowCloakEntry {
                hwnd: raw_hwnd,
                method: CloakMethod::DwmCloak,
            },
        );
        return true;
    }
    if let Some(shm) = wal {
        shm.table().wal_release_slot(raw_hwnd);
    }
    false
}

fn try_cloak_minimize_fallback(
    raw_hwnd: isize,
    hwnd: HWND,
    trans_flag: u32,
    is_elevated_uipi: bool,
    table: &mut WindowCloakTable,
    wal: Option<&WatchdogShmGuard>,
) -> bool {
    let mut wp = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    let (saved_normal_rect_px, was_maximized) = if unsafe { GetWindowPlacement(hwnd, &mut wp) }.is_ok()
    {
        let r = wp.rcNormalPosition;
        let rect_opt = (r.left > -16_000 && r.top > -16_000 && r.right > r.left && r.bottom > r.top)
            .then_some((r.left, r.top, r.right, r.bottom));
        (rect_opt, wp.showCmd == SW_SHOWMAXIMIZED.0 as u32)
    } else {
        (None, false)
    };

    if let Some(shm) = wal {
        shm.table().wal_arm_slot(raw_hwnd, 0, CLOAK_FLAG_MINIMIZED | trans_flag, 255);
    }

    let ok = if unsafe { IsIconic(hwnd).as_bool() } {
        true
    } else {
        let _min_sup = MinAnimateSuppressor::acquire();
        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
        let has_sysmenu = (style & WS_SYSMENU.0) != 0;
        match choose_minimize_cloak_path(is_elevated_uipi) {
            MinimizeCloakPath::PostSysCommandFirst => {
                // UIPI permits `PostMessageW(WM_SYSCOMMAND, SC_MINIMIZE)` across integrity levels
                // for elevated apps like `argus-admin.exe` where `ShowWindowAsync` fails.
                let posted = unsafe {
                    PostMessageW(
                        Some(hwnd),
                        WM_SYSCOMMAND,
                        WPARAM(SC_MINIMIZE as usize),
                        LPARAM(0),
                    )
                }
                .is_ok();
                if posted && !has_sysmenu {
                    // Frameless elevated tools without `WS_SYSMENU` may ignore `SC_MINIMIZE`;
                    // keep `ShowWindowAsync` as best-effort secondary nudge.
                    unsafe {
                        let _ = ShowWindowAsync(hwnd, SW_SHOWMINNOACTIVE);
                    }
                }
                posted || unsafe { ShowWindowAsync(hwnd, SW_SHOWMINNOACTIVE).as_bool() }
            }
            MinimizeCloakPath::ShowWindowAsyncFirst => {
                let sw_ok = unsafe { ShowWindowAsync(hwnd, SW_SHOWMINNOACTIVE).as_bool() };
                if sw_ok {
                    true
                } else {
                    unsafe {
                        PostMessageW(
                            Some(hwnd),
                            WM_SYSCOMMAND,
                            WPARAM(SC_MINIMIZE as usize),
                            LPARAM(0),
                        )
                    }
                    .is_ok()
                }
            }
        }
    };
    if ok {
        table.entries.insert(
            raw_hwnd,
            WindowCloakEntry {
                hwnd: raw_hwnd,
                method: CloakMethod::MinimizedFallback {
                    saved_normal_rect_px,
                    was_maximized,
                },
            },
        );
        return true;
    }
    if let Some(shm) = wal {
        shm.table().wal_release_slot(raw_hwnd);
    }
    false
}

/// Atomically restores minimized / DWM-cloaked / `LWA_ALPHA` windows, commits `BeginDeferWindowPos`
/// Z-order, restores original styles & WAL, and reliably focuses the stage leader.
pub fn reveal_incoming_group_atomically(
    hwnds: &[isize],
    focus_hwnd: Option<isize>,
    table: &mut WindowCloakTable,
    wal: Option<&WatchdogShmGuard>,
) {
    let mut live: Vec<isize> = hwnds
        .iter()
        .copied()
        .filter(|&h| h != 0 && unsafe { IsWindow(Some(HWND(h as *mut c_void))).as_bool() })
        .collect();
    if live.is_empty() {
        return;
    }

    // Restore companion windows before the focused stage leader so `SC_RESTORE` order
    // does not leave a background companion on top of `focus_hwnd`.
    if let Some(fh) = focus_hwnd
        && let Some(pos) = live.iter().position(|&h| h == fh)
    {
        live.remove(pos);
        live.push(fh);
    }

    restore_cloaked_or_iconic_states(&live, table);
    batch_commit_zorder(&live);
    restore_styles_and_wal(&live, table, wal);

    if let Some(fh) = focus_hwnd.filter(|h| live.contains(h)) {
        force_activate_stage_leader(fh);
    }
}

fn restore_cloaked_or_iconic_states(live: &[isize], table: &WindowCloakTable) {
    for &raw in live {
        let hwnd = HWND(raw as *mut c_void);
        match table.entries.get(&raw).map(|e| e.method) {
            Some(CloakMethod::DwmCloak) => {
                let zero: u32 = 0;
                unsafe {
                    let _ = DwmSetWindowAttribute(
                        hwnd,
                        DWMWA_CLOAK,
                        (&zero as *const u32).cast(),
                        size_of::<u32>() as u32,
                    );
                }
            }
            Some(CloakMethod::MinimizedFallback { was_maximized, .. }) => {
                if unsafe { IsIconic(hwnd).as_bool() } {
                    let _min_sup = MinAnimateSuppressor::acquire();
                    if !is_window_uipi_elevated(raw) && was_maximized {
                        let _ = unsafe { ShowWindowAsync(hwnd, SW_SHOWMAXIMIZED) };
                    } else {
                        let _ = restore_minimized_window_atomic(raw);
                    }
                }
            }
            Some(CloakMethod::LayeredAlpha { .. }) | None => {
                if unsafe { IsIconic(hwnd).as_bool() } {
                    let _min_sup = MinAnimateSuppressor::acquire();
                    if !is_window_uipi_elevated(raw) {
                        let _ = unsafe { ShowWindowAsync(hwnd, SW_RESTORE) };
                    } else {
                        let _ = restore_minimized_window_atomic(raw);
                    }
                }
            }
        }
    }
}

fn batch_commit_zorder(live: &[isize]) {
    if let Ok(mut hdwp) = unsafe { BeginDeferWindowPos(live.len() as i32) } {
        let mut insert_after = HWND_TOP;
        for &raw in live.iter().rev() {
            let hwnd = HWND(raw as *mut c_void);
            if let Ok(next_hdwp) = unsafe {
                DeferWindowPos(
                    hdwp,
                    hwnd,
                    Some(insert_after),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                )
            } {
                hdwp = next_hdwp;
                insert_after = hwnd;
            }
        }
        unsafe {
            let _ = EndDeferWindowPos(hdwp);
        }
    }
}

fn restore_styles_and_wal(
    live: &[isize],
    table: &mut WindowCloakTable,
    wal: Option<&WatchdogShmGuard>,
) {
    let ops = Win32LayeredWindowOps;
    for &raw in live {
        let hwnd = HWND(raw as *mut c_void);
        let entry_opt = table.entries.remove(&raw);
        let clean_backup = table.clean_orig_ex_styles.get(&raw).copied();
        let (saved_ex, saved_lwa) = match entry_opt.map(|e| e.method) {
            Some(CloakMethod::LayeredAlpha { orig_ex_style, orig_layered }) => {
                (Some(orig_ex_style), orig_layered)
            }
            _ => match clean_backup {
                Some((ex, lwa)) => (Some(ex), lwa),
                None => (None, None),
            },
        };
        if reveal_self_heal_window_with_ops(&ops, raw, saved_ex, saved_lwa) {
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE
                        | SWP_NOSIZE
                        | SWP_NOZORDER
                        | SWP_NOACTIVATE
                        | SWP_FRAMECHANGED
                        | SWP_SHOWWINDOW,
                );
            }
        }
        let zero: u32 = 0;
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_TRANSITIONS_FORCEDISABLED,
                (&zero as *const u32).cast(),
                size_of::<u32>() as u32,
            );
        }
        if let Some(shm) = wal {
            shm.table().unregister_after_reveal(raw);
        }
    }
}

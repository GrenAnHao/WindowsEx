//! DWM layered-alpha transparency cloak (`WS_EX_LAYERED | WS_EX_TRANSPARENT` + `LWA_ALPHA = 0`)
//! and lossless baseline restoration for Windows Explorer primary & secondary taskbars.
//!
//! **Lock discipline:** No `registry()` mutex is ever held across any Win32 window or DWM call.

use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicUsize, Ordering};

use windows::Win32::Foundation::{COLORREF, ERROR_SUCCESS, GetLastError, HWND, SetLastError};
use windows::Win32::Graphics::Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GWL_EXSTYLE, GetLayeredWindowAttributes, GetWindowLongPtrW, IsWindow,
    IsWindowVisible, LAYERED_WINDOW_ATTRIBUTES_FLAGS, LWA_ALPHA, SW_HIDE, SWP_ASYNCWINDOWPOS,
    SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos, ShowWindow, ShowWindowAsync,
    WS_EX_LAYERED, WS_EX_TRANSPARENT,
};
use windows::core::{BOOL, PCWSTR, w};

use super::guard::find_all_tray_hwnds;
use super::workarea::{HID_SHELL_WINDOWS, registry};

/// Depth of an active "native tray borrow": while `> 0` the keep-hidden guard must NOT re-hide
/// Explorer's taskbar, because the borrower deliberately shows it (transparently, alpha `0`) for
/// a few hundred milliseconds to drive its XAML tray through UIAutomation. See
/// [`with_native_tray_borrow`].
static NATIVE_TRAY_BORROWS: AtomicUsize = AtomicUsize::new(0);

/// `true` while a caller holds a native-tray borrow ([`with_native_tray_borrow`]).
#[inline]
pub(crate) fn is_native_tray_borrowed() -> bool {
    NATIVE_TRAY_BORROWS.load(Ordering::Acquire) != 0
}

/// Suspends the taskbar keep-hidden guard for the duration of `f`.
///
/// Inside the closure the caller may transiently show Explorer's `Shell_TrayWnd` (rendered fully
/// transparent) and its overflow flyout so their XAML `NotifyIconView` elements become reachable
/// through UIAutomation; every guard path (WinEvent hook, sweep, watchdog) skips re-hiding while
/// the borrow is held. When the last borrower releases, the native taskbars are hidden again
/// synchronously (if the guard is active), so a panic inside `f` can never leave them visible.
pub(crate) fn with_native_tray_borrow<R>(f: impl FnOnce() -> R) -> R {
    NATIVE_TRAY_BORROWS.fetch_add(1, Ordering::AcqRel);
    struct Release;
    impl Drop for Release {
        fn drop(&mut self) {
            if NATIVE_TRAY_BORROWS.fetch_sub(1, Ordering::AcqRel) == 1 {
                hide_native_trays_now();
            }
        }
    }
    let _release = Release;
    f()
}

/// Synchronously hides every native taskbar (`Shell_TrayWnd` / `Shell_SecondaryTrayWnd`) and the
/// NotifyIcon overflow flyout, regardless of any active borrow. No-op while the guard is inactive.
pub(crate) fn hide_native_trays_now() {
    if !HID_SHELL_WINDOWS.load(Ordering::Acquire) {
        return;
    }
    let mut hid_any = false;
    for raw in find_all_tray_hwnds() {
        if raw == 0 {
            continue;
        }
        let hwnd = HWND(raw as *mut c_void);
        let _ = cloak_tray_hwnd_transparent(hwnd);
        unsafe {
            if IsWindow(Some(hwnd)).as_bool() && IsWindowVisible(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_HIDE);
                hid_any = true;
            }
        }
        let _ = cloak_tray_hwnd_transparent(hwnd);
    }
    unsafe {
        if let Ok(overflow) = FindWindowW(w!("TopLevelWindowForOverflowXamlIsland"), PCWSTR::null())
            && !overflow.0.is_null()
            && IsWindowVisible(overflow).as_bool()
        {
            let _ = ShowWindow(overflow, SW_HIDE);
            hid_any = true;
        }
    }
    if hid_any {
        crate::tray::promote_active_tray_proxy_zorder();
        crate::appbar::schedule_debounced_workarea_drift_check();
    }
}

/// Saved `GetLayeredWindowAttributes` state for a taskbar window that already had `WS_EX_LAYERED`
/// prior to cloaking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::explorer_guard) struct SavedTrayLayeredAttrs {
    pub(in crate::explorer_guard) color_key: u32,
    pub(in crate::explorer_guard) alpha: u8,
    pub(in crate::explorer_guard) flags: u32,
}

/// Saved pre-cloak `GWL_EXSTYLE` and optional layered attributes for a hidden native taskbar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::explorer_guard) struct SavedTrayCloakBaseline {
    pub(in crate::explorer_guard) orig_ex_style: isize,
    pub(in crate::explorer_guard) orig_layered: Option<SavedTrayLayeredAttrs>,
}

/// Pure sanitizer computing the restoration baseline from a taskbar's live `GWL_EXSTYLE` and
/// optional `GetLayeredWindowAttributes` snapshot.
///
/// If a previous killed session left the taskbar stuck at `WS_EX_LAYERED` with `LWA_ALPHA` and
/// `alpha == 0`, sanitizes the baseline back to non-layered / non-transparent opaque defaults so
/// restoration never leaves an invisible click-through taskbar behind.
pub(in crate::explorer_guard) fn sanitize_tray_cloak_baseline(
    raw_ex_style: isize,
    queried_layered: Option<SavedTrayLayeredAttrs>,
) -> SavedTrayCloakBaseline {
    let layered_bit = WS_EX_LAYERED.0 as isize;
    let transparent_bit = WS_EX_TRANSPARENT.0 as isize;

    if (raw_ex_style & layered_bit) == 0 {
        return SavedTrayCloakBaseline {
            orig_ex_style: raw_ex_style & !transparent_bit,
            orig_layered: None,
        };
    }

    match queried_layered {
        Some(attrs) if (attrs.flags & LWA_ALPHA.0) != 0 && attrs.alpha == 0 => {
            SavedTrayCloakBaseline {
                orig_ex_style: raw_ex_style & !(layered_bit | transparent_bit),
                orig_layered: None,
            }
        }
        Some(attrs) => SavedTrayCloakBaseline {
            orig_ex_style: raw_ex_style & !transparent_bit,
            orig_layered: Some(attrs),
        },
        None => SavedTrayCloakBaseline {
            orig_ex_style: raw_ex_style,
            orig_layered: None,
        },
    }
}

fn read_ex_style_safe(hwnd: HWND) -> Option<isize> {
    unsafe {
        SetLastError(ERROR_SUCCESS);
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        if style == 0 && GetLastError() != ERROR_SUCCESS {
            return None;
        }
        Some(style)
    }
}

fn write_ex_style_safe(hwnd: HWND, ex_style: isize) -> bool {
    unsafe {
        SetLastError(ERROR_SUCCESS);
        let prev = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex_style);
        !(prev == 0 && GetLastError() != ERROR_SUCCESS)
    }
}

fn read_layered_attributes_safe(hwnd: HWND) -> Option<SavedTrayLayeredAttrs> {
    let mut cr = COLORREF(0);
    let mut alpha = 0u8;
    let mut flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS(0);
    let ok = unsafe {
        GetLayeredWindowAttributes(hwnd, Some(&mut cr), Some(&mut alpha), Some(&mut flags))
    }
    .is_ok();
    ok.then_some(SavedTrayLayeredAttrs {
        color_key: cr.0,
        alpha,
        flags: flags.0,
    })
}

fn set_dwm_transitions_disabled(hwnd: HWND, disabled: bool) {
    let val = BOOL(i32::from(disabled));
    let _ = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&val as *const BOOL).cast(),
            size_of::<BOOL>() as u32,
        )
    };
}

/// Returns `true` when an Explorer taskbar already holds its recorded baseline and currently
/// exhibits `WS_EX_LAYERED | WS_EX_TRANSPARENT` with `LWA_ALPHA` (`alpha == 0`).
#[inline]
pub(in crate::explorer_guard) const fn is_tray_cloak_already_active(
    already_recorded: bool,
    cur_ex_style: isize,
    queried_layered: Option<SavedTrayLayeredAttrs>,
) -> bool {
    let required_bits = (WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0) as isize;
    already_recorded
        && (cur_ex_style & required_bits) == required_bits
        && matches!(
            queried_layered,
            Some(attrs) if (attrs.flags & LWA_ALPHA.0) != 0 && attrs.alpha == 0
        )
}

/// Applies a persistent `WS_EX_LAYERED | WS_EX_TRANSPARENT` + `LWA_ALPHA = 0` DWM transparency
/// shield (plus `DWMWA_TRANSITIONS_FORCEDISABLED`) to a native taskbar `HWND` (`Shell_TrayWnd` or
/// `Shell_SecondaryTrayWnd`) after capturing its pre-cloak baseline.
///
/// Idempotent and zero-write when the cloak is already active so routine sweeps never wake Explorer.
pub(crate) fn cloak_tray_hwnd_transparent(hwnd: HWND) -> bool {
    if hwnd.0.is_null() || !unsafe { IsWindow(Some(hwnd)).as_bool() } {
        return false;
    }
    let raw = hwnd.0 as isize;
    let already_recorded = {
        let reg = registry().lock().unwrap_or_else(|e| e.into_inner());
        reg.cloaked_tray_baselines.contains_key(&raw)
    };

    let Some(cur_ex) = read_ex_style_safe(hwnd) else {
        return false;
    };
    let queried_layered = if (cur_ex & (WS_EX_LAYERED.0 as isize)) != 0 {
        let Some(attrs) = read_layered_attributes_safe(hwnd) else {
            // If `WS_EX_LAYERED` is already set and `GetLayeredWindowAttributes` fails, do not
            // risk corrupting an `UpdateLayeredWindow`-driven surface.
            return false;
        };
        Some(attrs)
    } else {
        None
    };

    if is_tray_cloak_already_active(already_recorded, cur_ex, queried_layered) {
        return true;
    }

    let mut newly_recorded_prev_ex: Option<isize> = None;
    if !already_recorded {
        let baseline = sanitize_tray_cloak_baseline(cur_ex, queried_layered);
        let mut reg = registry().lock().unwrap_or_else(|e| e.into_inner());
        reg.cloaked_tray_baselines.entry(raw).or_insert(baseline);
        newly_recorded_prev_ex = Some(cur_ex);
    }

    set_dwm_transitions_disabled(hwnd, true);
    let desired_ex = cur_ex | (WS_EX_LAYERED.0 as isize) | (WS_EX_TRANSPARENT.0 as isize);
    if cur_ex != desired_ex && !write_ex_style_safe(hwnd, desired_ex) {
        return false;
    }
    let alpha_ok = unsafe { SetLayeredWindowAttributes(hwnd, COLORREF(0), 0, LWA_ALPHA) }.is_ok();
    if !alpha_ok && let Some(prev_ex) = newly_recorded_prev_ex {
        if cur_ex != desired_ex {
            let _ = write_ex_style_safe(hwnd, prev_ex);
        }
        set_dwm_transitions_disabled(hwnd, false);
        let mut reg = registry().lock().unwrap_or_else(|e| e.into_inner());
        reg.cloaked_tray_baselines.remove(&raw);
    }
    alpha_ok
}

/// Non-blocking taskbar hide: cloaks the taskbar transparent (`alpha = 0`) first, then issues
/// `ShowWindowAsync(SW_HIDE)` + `SetWindowPos(SWP_HIDEWINDOW | SWP_ASYNCWINDOWPOS)` without
/// blocking the caller on cross-process synchronous `ShowWindow`.
pub(in crate::explorer_guard) fn hide_tray_window_nonblocking(hwnd: HWND) {
    if hwnd.0.is_null() {
        return;
    }
    let _ = cloak_tray_hwnd_transparent(hwnd);
    unsafe {
        let _ = ShowWindowAsync(hwnd, SW_HIDE);
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_HIDEWINDOW
                | SWP_NOMOVE
                | SWP_NOSIZE
                | SWP_NOZORDER
                | SWP_NOACTIVATE
                | SWP_ASYNCWINDOWPOS,
        );
    }
}

/// Hides an Explorer taskbar (`Shell_TrayWnd` or any `Shell_SecondaryTrayWnd`) while keeping its
/// transparent cloak active and preserving its shell Z-order band (`SWP_NOZORDER`).
///
/// Always stays strictly non-blocking (`hide_tray_window_nonblocking`) so WinEvent hooks and stacked
/// monitor seam wakeups never stall on cross-process synchronous `ShowWindow(SW_HIDE)`.
pub(in crate::explorer_guard) fn hide_tray_window_async(hwnd: HWND) {
    hide_tray_window_nonblocking(hwnd);
}

/// Restores a single taskbar's pre-cloak `GWL_EXSTYLE`, layered attributes (`alpha = 255` before
/// stripping `WS_EX_LAYERED`), and `DWMWA_TRANSITIONS_FORCEDISABLED` flag.
pub(in crate::explorer_guard) fn uncloak_tray_hwnd_with_baseline(
    raw: isize,
    baseline: SavedTrayCloakBaseline,
) {
    if raw == 0 {
        return;
    }
    let hwnd = HWND(raw as *mut c_void);
    if !unsafe { IsWindow(Some(hwnd)).as_bool() } {
        return;
    }
    match baseline.orig_layered {
        Some(saved) => {
            let _ = unsafe {
                SetLayeredWindowAttributes(
                    hwnd,
                    COLORREF(saved.color_key),
                    saved.alpha,
                    LAYERED_WINDOW_ATTRIBUTES_FLAGS(saved.flags),
                )
            };
            let _ = write_ex_style_safe(hwnd, baseline.orig_ex_style);
        }
        None => {
            // Reset alpha to opaque BEFORE removing `WS_EX_LAYERED` so DWM never retains alpha 0.
            let _ = unsafe { SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA) };
            let _ = write_ex_style_safe(hwnd, baseline.orig_ex_style);
        }
    }
    set_dwm_transitions_disabled(hwnd, false);
}

/// Drains every recorded taskbar cloak baseline from `RestoreRegistry` and restores all of them
/// outside the registry mutex.
pub(in crate::explorer_guard) fn drain_all_cloaked_tray_baselines_and_restore() {
    let baselines: Vec<(isize, SavedTrayCloakBaseline)> = {
        let mut reg = registry().lock().unwrap_or_else(|e| e.into_inner());
        reg.cloaked_tray_baselines.drain().collect()
    };
    for (raw, baseline) in baselines {
        uncloak_tray_hwnd_with_baseline(raw, baseline);
    }
}

/// Repairs an orphaned `alpha == 0` layered cloak or stray `WS_EX_TRANSPARENT` left on an Explorer
/// taskbar after an unclean termination (`shell-app --restore`). Returns `true` if a cloak style
/// was cleared.
pub(in crate::explorer_guard) fn repair_orphaned_tray_cloak(hwnd: HWND) -> bool {
    if hwnd.0.is_null() || !unsafe { IsWindow(Some(hwnd)).as_bool() } {
        return false;
    }
    let Some(cur_ex) = read_ex_style_safe(hwnd) else {
        return false;
    };
    let layered_bit = WS_EX_LAYERED.0 as isize;
    let transparent_bit = WS_EX_TRANSPARENT.0 as isize;
    let has_layered = (cur_ex & layered_bit) != 0;
    let has_transparent = (cur_ex & transparent_bit) != 0;

    let mut repaired = false;
    if has_layered {
        if let Some(attrs) = read_layered_attributes_safe(hwnd) {
            if (attrs.flags & LWA_ALPHA.0) != 0 && attrs.alpha == 0 {
                let _ = unsafe { SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA) };
                let _ = write_ex_style_safe(hwnd, cur_ex & !(layered_bit | transparent_bit));
                repaired = true;
            } else if has_transparent {
                let _ = write_ex_style_safe(hwnd, cur_ex & !transparent_bit);
                repaired = true;
            }
        }
    } else if has_transparent {
        let _ = write_ex_style_safe(hwnd, cur_ex & !transparent_bit);
        repaired = true;
    }

    set_dwm_transitions_disabled(hwnd, false);
    repaired
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_cloak_active_predicate_requires_recorded_layered_transparent_zero_alpha() {
        let recorded = true;
        let full_style = (WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0) as isize;
        let zero_alpha = Some(SavedTrayLayeredAttrs {
            color_key: 0,
            alpha: 0,
            flags: LWA_ALPHA.0,
        });
        assert!(is_tray_cloak_already_active(recorded, full_style, zero_alpha));
        assert!(!is_tray_cloak_already_active(false, full_style, zero_alpha));
        assert!(!is_tray_cloak_already_active(
            recorded,
            WS_EX_LAYERED.0 as isize,
            zero_alpha
        ));
        assert!(!is_tray_cloak_already_active(
            recorded,
            WS_EX_TRANSPARENT.0 as isize,
            None
        ));
        assert!(!is_tray_cloak_already_active(
            recorded,
            full_style,
            Some(SavedTrayLayeredAttrs {
                color_key: 0,
                alpha: 255,
                flags: LWA_ALPHA.0,
            })
        ));
    }
}

//! Per-window DPI query and cross-monitor geometry synchronization helpers.

use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, GetWindowThreadProcessId, IsWindow, SIZE_RESTORED, SMTO_ABORTIFHUNG,
    SMTO_NORMAL, SendMessageTimeoutW, WM_DPICHANGED, WM_SIZE,
};

use crate::hit_test::{DpiSyncGuard, is_repositioning_hwnd};
use crate::{CompositorError, Result};

use super::{MAX_SAFE_WINDOW_EXTENT_PX, reposition_window_px_atomic, validate_hwnd};

/// Returns the live monitor DPI scale factor (`dpi / 96.0`) for `hwnd`.
///
/// Prefers `GetDpiForMonitor(MonitorFromWindow(..., MONITOR_DEFAULTTONEAREST), MDT_EFFECTIVE_DPI)`
/// so windows that never processed their own `WM_DPICHANGED` still observe the live monitor scale;
/// falls back to `GetDpiForWindow`, then `1.0`. Returns `1.0` when `hwnd == 0` or `!IsWindow`.
pub fn get_hwnd_dpi_scale(hwnd: isize) -> f32 {
    if hwnd == 0 {
        return 1.0;
    }
    let hwnd_win = HWND(hwnd as *mut _);
    // SAFETY: `IsWindow` safely validates any HWND value.
    if unsafe { !IsWindow(Some(hwnd_win)).as_bool() } {
        return 1.0;
    }
    // SAFETY: `hwnd_win` passed `IsWindow`; `MonitorFromWindow` & `GetDpiForMonitor` read display DPI.
    let monitor = unsafe { MonitorFromWindow(hwnd_win, MONITOR_DEFAULTTONEAREST) };
    if !monitor.is_invalid() {
        let mut dpi_x = 96u32;
        let mut dpi_y = 96u32;
        if unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) }.is_ok()
            && dpi_x > 0
        {
            return dpi_x as f32 / 96.0;
        }
    }
    // SAFETY: `hwnd_win` passed `IsWindow`.
    let dpi = unsafe { GetDpiForWindow(hwnd_win) };
    if dpi == 0 {
        1.0
    } else {
        dpi as f32 / 96.0
    }
}

/// Synchronizes winit/Rune's cached per-window DPI scale factor by delivering a synchronous,
/// same-thread `WM_DPICHANGED` carrying the window's current `GetWindowRect` and `dpi`.
///
/// Must be called on the UI thread owning `hwnd`; rejects cross-thread calls so the stack `RECT`
/// pointer passed in `lParam` never outlives a timed-out send. Because winit returns early when its
/// cached scale already matches `dpi`, repeated calls are idempotent.
pub fn sync_window_dpi_scale(hwnd: isize, dpi: u32) -> Result<()> {
    let hwnd_win = validate_hwnd(hwnd)?;
    let owner_tid = unsafe { GetWindowThreadProcessId(hwnd_win, None) };
    let current_tid = unsafe { GetCurrentThreadId() };
    if owner_tid == 0 || owner_tid != current_tid {
        return Err(CompositorError::Win32 {
            context: "sync_window_dpi_scale(thread_check)",
            detail: format!(
                "must be called on UI thread owning hwnd=0x{hwnd:x} (owner_tid={owner_tid}, current_tid={current_tid})"
            ),
        });
    }

    let mut rect = RECT::default();
    // SAFETY: `hwnd_win` is a validated live window owned by the current thread.
    unsafe { GetWindowRect(hwnd_win, &mut rect) }
        .map_err(|e| CompositorError::win32("GetWindowRect(sync_window_dpi_scale)", e.to_string()))?;

    let clamped_dpi = dpi.clamp(48, 960);
    let packed_dpi = (((clamped_dpi & 0xFFFF) << 16) | (clamped_dpi & 0xFFFF)) as usize;
    let mut out: usize = 0;
    let _dpi_sync_guard = DpiSyncGuard::enter(hwnd);
    // SAFETY: Same-thread `SendMessageTimeoutW` invokes the window procedure synchronously while
    // `rect` remains valid on the stack frame. `DpiSyncGuard` lets subclasses forward cleanly to
    // winit without re-dirtying `PendingDpiSlot`.
    let sent = unsafe {
        SendMessageTimeoutW(
            hwnd_win,
            WM_DPICHANGED,
            WPARAM(packed_dpi),
            LPARAM(&rect as *const RECT as isize),
            SMTO_NORMAL | SMTO_ABORTIFHUNG,
            250,
            Some(&mut out),
        )
    };
    if sent.0 == 0 {
        return Err(CompositorError::win32(
            "SendMessageTimeoutW(WM_DPICHANGED)",
            windows::core::Error::from_thread().to_string(),
        ));
    }
    Ok(())
}

/// Returns `true` when the OS `HWND` rectangle drifted away from `expected` during a synthetic
/// `WM_DPICHANGED` rescale (e.g. winit multiplying an already-100%-sized Dock `HWND` by
/// `1.0 / 1.5 = 0.667` when migrating `150% -> 100%`, or `1.5 / 1.0 = 1.5` when migrating
/// `100% -> 150%`).
///
/// When `strict_expected` is `false`, reconciliation triggers only if `post != pre` (the base
/// `WndProc` actively mutated the window rect during `WM_DPICHANGED`), preserving callers that
/// deliver synthetic `WM_SIZE` to test/placeholder windows without repositioning them. When
/// `strict_expected` is `true`, any mismatch against `expected` is reconciled atomically.
#[inline]
pub const fn should_reconcile_post_dpi_rect(
    pre: (i32, i32, i32, i32),
    post: (i32, i32, i32, i32),
    expected: (i32, i32, i32, i32),
    strict_expected: bool,
) -> bool {
    let drifted_from_expected =
        post.0 != expected.0 || post.1 != expected.1 || post.2 != expected.2 || post.3 != expected.3;
    if strict_expected {
        drifted_from_expected
    } else {
        let mutated_by_wm_dpichanged =
            post.0 != pre.0 || post.1 != pre.1 || post.2 != pre.2 || post.3 != pre.3;
        mutated_by_wm_dpichanged && drifted_from_expected
    }
}

fn notify_window_geometry_sync_impl(
    hwnd: isize,
    explicit_origin: Option<(i32, i32)>,
    width: i32,
    height: i32,
    dpi: Option<u32>,
) -> Result<()> {
    let hwnd_win = validate_hwnd(hwnd)?;
    let owner_tid = unsafe { GetWindowThreadProcessId(hwnd_win, None) };
    let current_tid = unsafe { GetCurrentThreadId() };
    if owner_tid == 0 || owner_tid != current_tid {
        return Err(CompositorError::Win32 {
            context: "notify_window_geometry_sync(thread_check)",
            detail: format!(
                "must be called on UI thread owning hwnd=0x{hwnd:x} (owner_tid={owner_tid}, current_tid={current_tid})"
            ),
        });
    }
    if is_repositioning_hwnd(hwnd) {
        return Err(CompositorError::win32(
            "notify_window_geometry_sync(reentrant)",
            format!("cannot sync geometry while RepositionGuard is still active on hwnd=0x{hwnd:x}"),
        ));
    }
    if width <= 0
        || height <= 0
        || width > MAX_SAFE_WINDOW_EXTENT_PX
        || height > MAX_SAFE_WINDOW_EXTENT_PX
    {
        return Err(CompositorError::win32(
            "notify_window_geometry_sync(bounds)",
            format!(
                "invalid physical geometry ({width}x{height}); must be in 1..={MAX_SAFE_WINDOW_EXTENT_PX}"
            ),
        ));
    }

    let mut pre_rect = RECT::default();
    let have_pre_rect = unsafe { GetWindowRect(hwnd_win, &mut pre_rect) }.is_ok();
    let pre_tuple = (
        pre_rect.left,
        pre_rect.top,
        pre_rect.right,
        pre_rect.bottom,
    );
    let target_origin =
        explicit_origin.or_else(|| have_pre_rect.then_some((pre_rect.left, pre_rect.top)));

    if let Some(target_dpi) = dpi {
        sync_window_dpi_scale(hwnd, target_dpi)?;
    }

    // Winit's `WM_DPICHANGED` handler rescales the live HWND client area by `new_scale / old_scale`
    // relative to its ALREADY-resized physical rect (shrinking a 100% Dock HWND to 66.7% after
    // `150% -> 100%` migration, or expanding a 150% Dock HWND to 150% after `100% -> 150%`).
    // Immediately restore the exact `(x, y, width, height)` atomically under `DpiSyncGuard` +
    // `RepositionGuard` (now that winit's cached `scale_factor` matches `target_dpi`) BEFORE
    // sending `WM_SIZE(width, height)` so Win32 HWND, wgpu SwapChain, and DirectComposition clip
    // match 1:1 with zero horizontal/vertical clipping and zero `PendingDpiSlot` self-echo.
    if let Some((tx, ty)) = target_origin {
        let expected = (
            tx,
            ty,
            tx.saturating_add(width),
            ty.saturating_add(height),
        );
        let strict_expected = explicit_origin.is_some();
        if strict_expected || (dpi.is_some() && have_pre_rect) {
            let mut post_rect = RECT::default();
            let post_tuple = if unsafe { GetWindowRect(hwnd_win, &mut post_rect) }.is_ok() {
                (
                    post_rect.left,
                    post_rect.top,
                    post_rect.right,
                    post_rect.bottom,
                )
            } else {
                (
                    expected.0.wrapping_add(1),
                    expected.1,
                    expected.2,
                    expected.3,
                )
            };
            if should_reconcile_post_dpi_rect(pre_tuple, post_tuple, expected, strict_expected) {
                let _dpi_sync_guard = DpiSyncGuard::enter(hwnd);
                reposition_window_px_atomic(hwnd, tx, ty, width, height)?;
            }
        }
    }

    let packed_size = (((height as u32 & 0xFFFF) << 16) | (width as u32 & 0xFFFF)) as isize;
    let mut out: usize = 0;
    // SAFETY: Same-thread `SendMessageTimeoutW` notifies winit/Rune of the reconciled physical size.
    let sent = unsafe {
        SendMessageTimeoutW(
            hwnd_win,
            WM_SIZE,
            WPARAM(SIZE_RESTORED as usize),
            LPARAM(packed_size),
            SMTO_NORMAL | SMTO_ABORTIFHUNG,
            250,
            Some(&mut out),
        )
    };
    if sent.0 == 0 {
        return Err(CompositorError::win32(
            "SendMessageTimeoutW(WM_SIZE)",
            windows::core::Error::from_thread().to_string(),
        ));
    }
    Ok(())
}

/// Synchronizes winit/Rune's DPI scale and physical swapchain dimensions on the next clean UI
/// frame after a [`super::RepositionGuard`]-guarded cross-monitor move ([`reposition_window_px_atomic`]
/// or [`super::position_window_px_no_zorder`]).
///
/// Must be called on the UI thread owning `hwnd` with no active [`super::RepositionGuard`] and no
/// contended compositor mutexes held. Validates `width` and `height` in `1..=16384`, optionally
/// delivers a clean `WM_DPICHANGED` via [`sync_window_dpi_scale`], restores the exact physical
/// `HWND` bounds if winit's `WM_DPICHANGED` handler rescaled/nudged the window, and delivers a
/// same-thread `WM_SIZE(SIZE_RESTORED, MAKELPARAM(width, height))` via `SendMessageTimeoutW`.
pub fn notify_window_geometry_sync(
    hwnd: isize,
    width: i32,
    height: i32,
    dpi: Option<u32>,
) -> Result<()> {
    notify_window_geometry_sync_impl(hwnd, None, width, height, dpi)
}

/// Strict target-rect variant of [`notify_window_geometry_sync`] that guarantees the live OS
/// `HWND` sits at exact `(x, y, width, height)` physical pixels after optional `WM_DPICHANGED`
/// delivery (e.g. preserving Dock's `y + height == mon.bottom` hard wall across mixed-DPI
/// `150% <-> 100%` migrations) before sending `WM_SIZE(SIZE_RESTORED, width, height)`.
pub fn notify_window_geometry_sync_at(
    hwnd: isize,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    dpi: Option<u32>,
) -> Result<()> {
    notify_window_geometry_sync_impl(hwnd, Some((x, y)), width, height, dpi)
}

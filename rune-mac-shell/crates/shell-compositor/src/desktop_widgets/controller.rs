//! Desktop Widget overlay Win32 subclass, surface controller, cross-process click-through
//! styling (`WS_EX_LAYERED | WS_EX_TRANSPARENT`), and pooled DirectComposition `HostBackdrop`.

use std::mem::{ManuallyDrop, size_of};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWM_WINDOW_CORNER_PREFERENCE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{ScreenToClient, ValidateRect};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, GetFocus, SetFocus};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GWL_STYLE, GetCursorPos, GetWindowLongPtrW, HTCLIENT, HTTRANSPARENT, IsWindow,
    LWA_ALPHA, MA_ACTIVATE, MA_NOACTIVATE, PostMessageW, SW_HIDE, SWP_FRAMECHANGED,
    SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER,
    SWP_SHOWWINDOW, SetForegroundWindow, SetLayeredWindowAttributes, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, WA_INACTIVE, WINDOWPOS, WM_ACTIVATE, WM_CANCELMODE,
    WM_CAPTURECHANGED, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_KILLFOCUS, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_NCDESTROY, WM_NCHITTEST, WM_PAINT, WM_RBUTTONDOWN,
    WM_RBUTTONUP, WM_WINDOWPOSCHANGING, WS_BORDER, WS_CAPTION, WS_DLGFRAME, WS_EX_APPWINDOW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_THICKFRAME, WS_VISIBLE,
};

use crate::backdrop::{
    BackdropRegion, BackdropStyle, FIGMA_CORNER_SMOOTHING_DEFAULT, HostBackdropController,
};
use crate::hit_test::{
    InteractiveHitRegions, RectPx, RepositionGuard, decode_lparam_screen_xy, is_repositioning_hwnd,
    validate_and_complete_paint,
};
use crate::window_style::{
    get_hwnd_dpi_scale, is_win11_or_newer, subclass_detach_msg, sync_window_noactivate_ex_style,
    validate_hwnd,
};
use crate::{CompositorError, Result};

use super::wake::{DesktopWidgetsSurfaceTarget, DesktopWidgetsSurfaceWakeHandle, WM_APP_DESKTOP_WIDGETS_SYNC};
use super::zorder::{is_desktop_widgets_buried_or_hidden, resolve_zorder_insert_after};

static NEXT_WIDGET_SUBCLASS_ID: AtomicUsize = AtomicUsize::new(0x5348_5747);

/// Converts logical DIP card/dot hit rectangles into client-space physical [`RectPx`] regions.
pub fn widget_hit_rects_dip_to_px(hit_rects_dip: &[[f32; 4]], dpi_scale: f32) -> Vec<RectPx> {
    let scale = if dpi_scale.is_finite() && dpi_scale >= 0.5 {
        dpi_scale
    } else {
        1.0
    };
    hit_rects_dip
        .iter()
        .filter_map(|&[x, y, w, h]| {
            if !x.is_finite() || !y.is_finite() || !w.is_finite() || !h.is_finite() {
                return None;
            }
            if w <= 0.5 || h <= 0.5 {
                return None;
            }
            Some(RectPx::from_dip(x, y, w, h, scale))
        })
        .collect()
}

/// Converts `(rect_dip, corner_radius_dip, skip_glass)` specs into `0.5px`-inset [`BackdropRegion`]s
/// so pooled DComp `HostBackdrop` clips never fringe outside crisp `1px` Rune card rims.
pub fn widget_backdrop_specs_to_regions(
    specs: &[([f32; 4], f32, bool)],
    dpi_scale: f32,
) -> Vec<BackdropRegion> {
    let scale = if dpi_scale.is_finite() && dpi_scale >= 0.5 {
        dpi_scale
    } else {
        1.0
    };
    let inset_dip = 0.5 / scale;
    specs
        .iter()
        .filter_map(|&([x, y, w, h], r, skip)| {
            if skip || !x.is_finite() || !y.is_finite() || !w.is_finite() || !h.is_finite() {
                return None;
            }
            let iw = (w - 2.0 * inset_dip).max(0.0);
            let ih = (h - 2.0 * inset_dip).max(0.0);
            if iw <= 0.5 || ih <= 0.5 {
                return None;
            }
            let safe_r = if r.is_finite() {
                (r - inset_dip).max(0.0)
            } else {
                0.0
            };
            Some(BackdropRegion::new(
                x + inset_dip,
                y + inset_dip,
                iw,
                ih,
                safe_r,
            ))
        })
        .collect()
}

/// Configures the `desktop_widgets` Win32 window for bottom-level desktop embedding:
/// - Enforces `WS_POPUP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT`
///   (no taskbar button, no focus steal, cross-process click-through over empty desktop regions).
/// - Calls `SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA)` while preserving
///   `WS_EX_NOREDIRECTIONBITMAP` for Rune + `HostBackdrop` composition.
/// - Explicitly strips `WS_EX_TOPMOST` and `WS_EX_APPWINDOW`.
/// - Anchors strictly above `Progman` / `WorkerW` (below normal apps) and disables DWM corner rounding.
pub fn configure_desktop_widgets_window(hwnd: isize) -> Result<()> {
    let hwnd_win = validate_hwnd(hwnd)?;
    let _guard = RepositionGuard::enter(hwnd);
    // SAFETY: `hwnd_win` passed `IsWindow`; standard `SetWindowLongPtrW` + `SetWindowPos(..., SWP_FRAMECHANGED)`.
    unsafe {
        let style = GetWindowLongPtrW(hwnd_win, GWL_STYLE) as u32;
        let strip_style = (WS_CAPTION
            | WS_THICKFRAME
            | WS_MINIMIZEBOX
            | WS_MAXIMIZEBOX
            | WS_SYSMENU
            | WS_BORDER
            | WS_DLGFRAME
            | WS_VISIBLE)
            .0;
        let new_style = (style & !strip_style) | WS_POPUP.0;
        SetWindowLongPtrW(hwnd_win, GWL_STYLE, new_style as isize);

        let ex_style = GetWindowLongPtrW(hwnd_win, GWL_EXSTYLE) as u32;
        let strip_ex = (WS_EX_APPWINDOW | WS_EX_TOPMOST).0;
        let new_ex_style = (ex_style & !strip_ex)
            | WS_EX_TOOLWINDOW.0
            | WS_EX_NOACTIVATE.0
            | WS_EX_LAYERED.0
            | WS_EX_TRANSPARENT.0;
        SetWindowLongPtrW(hwnd_win, GWL_EXSTYLE, new_ex_style as isize);
        let _ = SetLayeredWindowAttributes(hwnd_win, COLORREF(0), 255, LWA_ALPHA);

        let insert_after = resolve_zorder_insert_after(hwnd).unwrap_or(windows::Win32::UI::WindowsAndMessaging::HWND_TOP);
        SetWindowPos(
            hwnd_win,
            Some(insert_after),
            0,
            0,
            0,
            0,
            SWP_NOMOVE
                | SWP_NOSIZE
                | SWP_NOACTIVATE
                | SWP_FRAMECHANGED
                | SWP_NOOWNERZORDER
                | SWP_HIDEWINDOW,
        )
        .map_err(|e| {
            CompositorError::win32("SetWindowPos(configure_desktop_widgets_window)", e.to_string())
        })?;

        if is_win11_or_newer() {
            let corner_pref: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_DONOTROUND;
            let _ = DwmSetWindowAttribute(
                hwnd_win,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&raw const corner_pref).cast(),
                size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
            );
        }
    }
    Ok(())
}

fn show_desktop_widgets_window(hwnd: isize, rect: RectPx, check_zorder: bool) -> Result<()> {
    let hwnd_win = validate_hwnd(hwnd)?;
    let w = rect.width();
    let h = rect.height();
    if w <= 0 || h <= 0 {
        return Ok(());
    }
    let _guard = RepositionGuard::enter(hwnd);
    let insert_after = if check_zorder {
        resolve_zorder_insert_after(hwnd)
    } else {
        None
    };
    let (target, flags) = match insert_after {
        Some(t) => (Some(t), SWP_SHOWWINDOW | SWP_NOACTIVATE | SWP_NOOWNERZORDER),
        None => (
            None,
            SWP_SHOWWINDOW | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_NOZORDER,
        ),
    };
    // SAFETY: `hwnd_win` passed `IsWindow`; `RepositionGuard` prevents re-entrant Z-order overrides.
    unsafe {
        SetWindowPos(hwnd_win, target, rect.left, rect.top, w, h, flags).map_err(|e| {
            CompositorError::win32("SetWindowPos(show_desktop_widgets_window)", e.to_string())
        })?;
    }
    Ok(())
}

fn hide_desktop_widgets_window(
    hwnd: isize,
    backdrop: Option<&mut HostBackdropController>,
) -> Result<()> {
    let hwnd_win = validate_hwnd(hwnd)?;
    let _guard = RepositionGuard::enter(hwnd);
    if let Some(bd) = backdrop {
        bd.atomic_clear_and_hide()?;
    }
    // SAFETY: `hwnd_win` passed `IsWindow`.
    unsafe {
        let _ = ShowWindow(hwnd_win, SW_HIDE);
        let _ = ValidateRect(Some(hwnd_win), None);
    }
    Ok(())
}

struct DesktopWidgetsSubclassState {
    hit_regions: InteractiveHitRegions,
    editable_regions: InteractiveHitRegions,
    wake: DesktopWidgetsSurfaceWakeHandle,
    on_sync: Arc<dyn Fn() + Send + Sync>,
    on_display_change: Option<Arc<dyn Fn(f32) + Send + Sync>>,
    detached: AtomicBool,
}

struct DesktopWidgetsSubclass {
    hwnd: HWND,
    owner_tid: u32,
    subclass_id: usize,
    state: Arc<DesktopWidgetsSubclassState>,
    raw_ref_ptr: *const DesktopWidgetsSubclassState,
}

// SAFETY: Owns opaque `HWND`, numeric ID, and `Arc<DesktopWidgetsSubclassState>`.
unsafe impl Send for DesktopWidgetsSubclass {}

impl DesktopWidgetsSubclass {
    fn install(
        hwnd: isize,
        hit_regions: InteractiveHitRegions,
        editable_regions: InteractiveHitRegions,
        wake: DesktopWidgetsSurfaceWakeHandle,
        on_sync: Arc<dyn Fn() + Send + Sync>,
        on_display_change: Option<Arc<dyn Fn(f32) + Send + Sync>>,
    ) -> Result<Self> {
        let hwnd_win = validate_hwnd(hwnd)?;
        let subclass_id = NEXT_WIDGET_SUBCLASS_ID.fetch_add(1, Ordering::Relaxed);
        let state = Arc::new(DesktopWidgetsSubclassState {
            hit_regions,
            editable_regions,
            wake,
            on_sync,
            on_display_change,
            detached: AtomicBool::new(false),
        });
        let raw_ref_ptr = Arc::into_raw(Arc::clone(&state));
        // SAFETY: `hwnd_win` is a live window; `raw_ref_ptr` is reclaimed once across `WM_NCDESTROY` and `Drop`.
        let ok = unsafe {
            SetWindowSubclass(
                hwnd_win,
                Some(desktop_widgets_subclass_proc),
                subclass_id,
                raw_ref_ptr as usize,
            )
            .as_bool()
        };
        if !ok {
            // SAFETY: Installation failed so `desktop_widgets_subclass_proc` never observes `raw_ref_ptr`.
            unsafe {
                drop(Arc::from_raw(raw_ref_ptr));
            }
            return Err(CompositorError::win32(
                "SetWindowSubclass(DesktopWidgetsSubclass)",
                format!("failed on HWND 0x{hwnd:x}"),
            ));
        }
        Ok(Self {
            hwnd: hwnd_win,
            owner_tid: unsafe { GetCurrentThreadId() },
            subclass_id,
            state,
            raw_ref_ptr,
        })
    }
}

impl Drop for DesktopWidgetsSubclass {
    fn drop(&mut self) {
        if self.state.detached.load(Ordering::Acquire) {
            return;
        }
        let cur_tid = unsafe { GetCurrentThreadId() };
        let alive = unsafe { IsWindow(Some(self.hwnd)).as_bool() };
        if alive && cur_tid != self.owner_tid {
            let detach_msg = subclass_detach_msg();
            if detach_msg != 0
                && unsafe {
                    PostMessageW(
                        Some(self.hwnd),
                        detach_msg,
                        WPARAM(self.subclass_id),
                        LPARAM(0),
                    )
                }
                .is_ok()
            {
                return;
            }
            if unsafe { IsWindow(Some(self.hwnd)).as_bool() } {
                return;
            }
        }
        let removed = if alive {
            unsafe {
                RemoveWindowSubclass(
                    self.hwnd,
                    Some(desktop_widgets_subclass_proc),
                    self.subclass_id,
                )
                .as_bool()
            }
        } else {
            true
        };
        if removed && !self.state.detached.swap(true, Ordering::AcqRel) {
            unsafe {
                drop(Arc::from_raw(self.raw_ref_ptr));
            }
        }
    }
}

fn handle_widget_nchittest(hwnd: HWND, lparam: LPARAM, dw_ref_data: usize) -> LRESULT {
    if dw_ref_data != 0 {
        // SAFETY: `dw_ref_data` holds a live `Arc::into_raw` pointer owned by this subclass.
        let st = unsafe { &*(dw_ref_data as *const DesktopWidgetsSubclassState) };
        let (sx, sy) = decode_lparam_screen_xy(lparam.0);
        let mut pt = POINT { x: sx, y: sy };
        // SAFETY: `ScreenToClient` converts desktop cursor pixel coords to client-local coords.
        if unsafe { ScreenToClient(hwnd, &raw mut pt).as_bool() }
            && st.hit_regions.contains_point(pt.x, pt.y)
        {
            return LRESULT(HTCLIENT as isize);
        }
        // SAFETY: `GetCapture` is read-only on the owning UI thread.
        let self_captured = unsafe { GetCapture() == hwnd };
        if !st.wake.is_pointer_pressed() && !self_captured {
            st.wake.try_enable_click_through_nonblocking();
        }
    }
    LRESULT(HTTRANSPARENT as isize)
}

fn cursor_in_editable_region(hwnd: HWND, editable: &InteractiveHitRegions) -> bool {
    let mut pt = POINT::default();
    // SAFETY: `GetCursorPos` + `ScreenToClient` are read-only coordinate transforms on `hwnd`.
    unsafe {
        GetCursorPos(&raw mut pt).is_ok()
            && ScreenToClient(hwnd, &raw mut pt).as_bool()
            && editable.contains_point(pt.x, pt.y)
    }
}

fn handle_widget_pointer_msg(hwnd: HWND, umsg: u32, lparam: LPARAM, dw_ref_data: usize) {
    if dw_ref_data == 0 {
        return;
    }
    // SAFETY: `dw_ref_data` holds a live `Arc::into_raw` pointer owned by this subclass.
    let st = unsafe { &*(dw_ref_data as *const DesktopWidgetsSubclassState) };
    match umsg {
        WM_LBUTTONDOWN => {
            st.wake.set_button_pressed(0x01, true);
            let (cx, cy) = decode_lparam_screen_xy(lparam.0);
            if st.editable_regions.contains_point(cx, cy) {
                let _ = sync_window_noactivate_ex_style(hwnd.0 as isize, false);
                st.wake.set_keyboard_focus_active(true);
                // SAFETY: `hwnd` is a valid top-level window on the calling UI thread.
                // `WM_WINDOWPOSCHANGING` preserves desktop Z-order behind normal app windows.
                unsafe {
                    if GetFocus() != hwnd {
                        let _ = SetForegroundWindow(hwnd);
                        let _ = SetFocus(Some(hwnd));
                    }
                }
            } else if st.wake.is_keyboard_focus_active() {
                st.wake.release_keyboard_focus();
            }
        }
        WM_LBUTTONUP => st.wake.set_button_pressed(0x01, false),
        WM_RBUTTONDOWN => st.wake.set_button_pressed(0x02, true),
        WM_RBUTTONUP => st.wake.set_button_pressed(0x02, false),
        WM_CANCELMODE => st.wake.clear_pressed_buttons(),
        WM_CAPTURECHANGED if lparam.0 != hwnd.0 as isize => st.wake.clear_pressed_buttons(),
        _ => {}
    }
}

unsafe extern "system" fn desktop_widgets_subclass_proc(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    uid_subclass: usize,
    dw_ref_data: usize,
) -> LRESULT {
    catch_unwind(AssertUnwindSafe(|| {
        let _keepalive = (dw_ref_data != 0).then(|| {
            let borrowed = ManuallyDrop::new(unsafe {
                Arc::from_raw(dw_ref_data as *const DesktopWidgetsSubclassState)
            });
            Arc::clone(&borrowed)
        });
        let detach_msg = subclass_detach_msg();
        if detach_msg != 0 && umsg == detach_msg && wparam.0 == uid_subclass {
            unsafe {
                let _ =
                    RemoveWindowSubclass(hwnd, Some(desktop_widgets_subclass_proc), uid_subclass);
            }
            if dw_ref_data != 0 {
                let ptr = dw_ref_data as *const DesktopWidgetsSubclassState;
                if !unsafe { (*ptr).detached.swap(true, Ordering::AcqRel) } {
                    unsafe {
                        drop(Arc::from_raw(ptr));
                    }
                }
            }
            return LRESULT(0);
        }
        unsafe {
            desktop_widgets_subclass_proc_inner(
                hwnd,
                umsg,
                wparam,
                lparam,
                uid_subclass,
                dw_ref_data,
            )
        }
    }))
    .unwrap_or(LRESULT(0))
}

unsafe fn desktop_widgets_subclass_proc_inner(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    uid_subclass: usize,
    dw_ref_data: usize,
) -> LRESULT {
    match umsg {
        WM_APP_DESKTOP_WIDGETS_SYNC => {
            if dw_ref_data != 0 {
                // SAFETY: `dw_ref_data` holds a live `Arc::into_raw` pointer owned by this subclass.
                let st = unsafe { &*(dw_ref_data as *const DesktopWidgetsSubclassState) };
                if wparam.0 != 0 {
                    st.wake.zorder_dirty.store(true, Ordering::Release);
                }
                st.wake.sync_pending.store(false, Ordering::Release);
                (st.on_sync)();
            }
            LRESULT(0)
        }
        WM_WINDOWPOSCHANGING => {
            let wp = lparam.0 as *mut WINDOWPOS;
            if !wp.is_null() && !is_repositioning_hwnd(hwnd.0 as isize) {
                // SAFETY: `lparam` points to Win32 `WINDOWPOS` for the duration of `WM_WINDOWPOSCHANGING`.
                unsafe {
                    if ((*wp).flags.0 & SWP_NOZORDER.0) == 0 {
                        (*wp).flags.0 |= SWP_NOZORDER.0;
                        if dw_ref_data != 0 {
                            let st = &*(dw_ref_data as *const DesktopWidgetsSubclassState);
                            st.wake.request_zorder_reanchor();
                        }
                    }
                }
            }
            // SAFETY: Forward to next subclass/default proc.
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        WM_MOUSEACTIVATE => {
            if dw_ref_data != 0 {
                // SAFETY: `dw_ref_data` holds a live `Arc::into_raw` pointer owned by this subclass.
                let st = unsafe { &*(dw_ref_data as *const DesktopWidgetsSubclassState) };
                if cursor_in_editable_region(hwnd, &st.editable_regions) {
                    let _ = sync_window_noactivate_ex_style(hwnd.0 as isize, false);
                    st.wake.set_keyboard_focus_active(true);
                    return LRESULT(MA_ACTIVATE as isize);
                }
                if st.wake.is_keyboard_focus_active() {
                    st.wake.release_keyboard_focus();
                }
            }
            LRESULT(MA_NOACTIVATE as isize)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) == (WA_INACTIVE as usize) && dw_ref_data != 0 {
                // SAFETY: `dw_ref_data` holds a live `Arc::into_raw` pointer owned by this subclass.
                let st = unsafe { &*(dw_ref_data as *const DesktopWidgetsSubclassState) };
                st.wake.release_keyboard_focus();
            }
            // SAFETY: Forward activation transition so Rune updates focus/blur cleanly.
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        WM_KILLFOCUS => {
            if dw_ref_data != 0 {
                // SAFETY: `dw_ref_data` holds a live `Arc::into_raw` pointer owned by this subclass.
                let st = unsafe { &*(dw_ref_data as *const DesktopWidgetsSubclassState) };
                st.wake.release_keyboard_focus();
            }
            // SAFETY: Forward focus loss to Rune/winit untouched.
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP | WM_CANCELMODE
        | WM_CAPTURECHANGED => {
            handle_widget_pointer_msg(hwnd, umsg, lparam, dw_ref_data);
            // SAFETY: Forward pointer/capture notifications to Rune/winit subclass chain untouched.
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        WM_NCHITTEST => handle_widget_nchittest(hwnd, lparam, dw_ref_data),
        WM_PAINT if is_repositioning_hwnd(hwnd.0 as isize) => {
            validate_and_complete_paint(hwnd);
            LRESULT(0)
        }
        WM_DPICHANGED | WM_DISPLAYCHANGE => {
            // SAFETY: Standard Win32 message forwarding first.
            let res = unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) };
            if dw_ref_data != 0 {
                // SAFETY: `dw_ref_data` holds a live `Arc::into_raw` pointer owned by this subclass.
                let st = unsafe { &*(dw_ref_data as *const DesktopWidgetsSubclassState) };
                let scale = if umsg == WM_DPICHANGED {
                    let dpi = (wparam.0 & 0xFFFF) as f32;
                    if dpi >= 48.0 {
                        dpi / 96.0
                    } else {
                        get_hwnd_dpi_scale(hwnd.0 as isize).max(0.5)
                    }
                } else {
                    get_hwnd_dpi_scale(hwnd.0 as isize).max(0.5)
                };
                st.wake.dpi_scale_bits.store(scale.to_bits(), Ordering::Release);
                if let Some(cb) = &st.on_display_change {
                    cb(scale);
                }
                st.wake.request_zorder_reanchor();
            }
            res
        }
        WM_NCDESTROY => {
            // SAFETY: Remove subclass cleanly on HWND destroy.
            unsafe {
                let _ = RemoveWindowSubclass(hwnd, Some(desktop_widgets_subclass_proc), uid_subclass);
            }
            if dw_ref_data != 0 {
                let ptr = dw_ref_data as *const DesktopWidgetsSubclassState;
                // SAFETY: `ptr` was produced by `Arc::into_raw` during install.
                unsafe {
                    (*ptr).wake.on_hwnd_destroyed();
                }
                let already = unsafe { (*ptr).detached.swap(true, Ordering::AcqRel) };
                if !already {
                    // SAFETY: Transitioned `false -> true` once.
                    unsafe {
                        drop(Arc::from_raw(ptr));
                    }
                }
            }
            // SAFETY: Forward `WM_NCDESTROY`.
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        // SAFETY: Forward unhandled messages untouched.
        _ => unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) },
    }
}

/// UI-thread-only Win32 + DirectComposition surface controller for the `desktop_widgets` window.
pub struct DesktopWidgetsSurfaceController {
    hwnd: isize,
    dpi_scale: f32,
    hit_regions: InteractiveHitRegions,
    last_hit_rects_px: Vec<RectPx>,
    editable_regions: InteractiveHitRegions,
    last_editable_rects_px: Vec<RectPx>,
    subclass: DesktopWidgetsSubclass,
    backdrop: Option<HostBackdropController>,
    visible: bool,
    reduce_transparency: bool,
    last_rect_px: Option<RectPx>,
}

impl DesktopWidgetsSurfaceController {
    /// Attaches wallpaper-aware Z-order subclassing, async sync dispatch, `WS_EX_LAYERED |
    /// WS_EX_TRANSPARENT` + `HTTRANSPARENT` hit-testing, and a pooled [`HostBackdropController`]
    /// to `hwnd`, starting hidden.
    pub fn attach(
        hwnd: isize,
        wake: DesktopWidgetsSurfaceWakeHandle,
        on_sync: Arc<dyn Fn() + Send + Sync>,
        on_display_change: Option<Arc<dyn Fn(f32) + Send + Sync>>,
    ) -> Result<Self> {
        configure_desktop_widgets_window(hwnd)?;
        let dpi_scale = get_hwnd_dpi_scale(hwnd).max(0.5);
        wake.bind_hwnd(hwnd, dpi_scale);
        let hit_regions = wake.hit_regions();
        hit_regions.set_click_through_all(true);
        let editable_regions = wake.editable_regions();
        editable_regions.set_click_through_all(true);
        wake.set_surface_bounds_visible(false, 0, 0);
        wake.set_click_through_forced(true);

        let subclass = DesktopWidgetsSubclass::install(
            hwnd,
            hit_regions.clone(),
            editable_regions.clone(),
            wake,
            on_sync,
            on_display_change,
        )?;

        let backdrop = match HostBackdropController::attach_with_style(
            hwnd,
            BackdropStyle::clear_glass(),
        ) {
            Ok(mut bd) => {
                let _ = bd.atomic_clear_and_hide();
                Some(bd)
            }
            Err(err) => {
                eprintln!(
                    "[shell-compositor] warning: DesktopWidgets HostBackdropController attach failed: {err}"
                );
                None
            }
        };

        let _ = hide_desktop_widgets_window(hwnd, None);
        Ok(Self {
            hwnd,
            dpi_scale,
            hit_regions,
            last_hit_rects_px: Vec::new(),
            editable_regions,
            last_editable_rects_px: Vec::new(),
            subclass,
            backdrop,
            visible: false,
            reduce_transparency: false,
            last_rect_px: None,
        })
    }

    fn sync_hit_rects(&mut self, hit_rects_dip: &[[f32; 4]], dpi_scale: f32) {
        if hit_rects_dip.is_empty() {
            if !self.last_hit_rects_px.is_empty() {
                self.hit_regions.clear();
                self.last_hit_rects_px.clear();
            }
            self.hit_regions.set_click_through_all(true);
            return;
        }
        let rects_px = widget_hit_rects_dip_to_px(hit_rects_dip, dpi_scale);
        if rects_px != self.last_hit_rects_px {
            self.hit_regions.set_regions(&rects_px);
            self.last_hit_rects_px = rects_px;
        }
        self.hit_regions.set_click_through_all(false);
    }

    fn sync_editable_rects(&mut self, editable_rects_dip: &[[f32; 4]], dpi_scale: f32) {
        if editable_rects_dip.is_empty() {
            if !self.last_editable_rects_px.is_empty() {
                self.editable_regions.clear();
                self.last_editable_rects_px.clear();
            }
            self.editable_regions.set_click_through_all(true);
            if self.subclass.state.wake.is_keyboard_focus_active() {
                self.subclass.state.wake.release_keyboard_focus();
            }
            return;
        }
        let rects_px = widget_hit_rects_dip_to_px(editable_rects_dip, dpi_scale);
        if rects_px != self.last_editable_rects_px {
            self.editable_regions.set_regions(&rects_px);
            self.last_editable_rects_px = rects_px;
        }
        self.editable_regions.set_click_through_all(false);
    }

    /// Reconciles pending visibility, Win32 geometry, and wallpaper-aware Z-order on the UI thread.
    pub fn apply_pending_on_ui_thread(
        &mut self,
        target: Option<DesktopWidgetsSurfaceTarget>,
        zorder_dirty: bool,
    ) -> Result<()> {
        let cached_scale = self.subclass.state.wake.cached_dpi_scale();
        if cached_scale.is_finite() && cached_scale >= 0.5 {
            self.dpi_scale = cached_scale;
        }
        if let Some(t) = target {
            self.reduce_transparency = t.reduce_transparency;
            if !t.visible || t.hit_rects_dip.is_empty() {
                return self.hide();
            }
            self.sync_hit_rects(&t.hit_rects_dip, self.dpi_scale);
            let check_z = t.force_zorder_check
                || zorder_dirty
                || !self.visible
                || is_desktop_widgets_buried_or_hidden(self.hwnd);
            if !self.visible || self.last_rect_px != Some(t.rect_px) || check_z {
                show_desktop_widgets_window(self.hwnd, t.rect_px, check_z)?;
                self.last_rect_px = Some(t.rect_px);
                self.visible = true;
            }
            self.subclass
                .state
                .wake
                .set_surface_bounds_visible(true, t.rect_px.left, t.rect_px.top);
            return Ok(());
        }
        if zorder_dirty
            && self.visible
            && let Some(rect) = self.last_rect_px
            && (is_desktop_widgets_buried_or_hidden(self.hwnd)
                || resolve_zorder_insert_after(self.hwnd).is_some())
        {
            show_desktop_widgets_window(self.hwnd, rect, true)?;
            self.subclass
                .state
                .wake
                .set_surface_bounds_visible(true, rect.left, rect.top);
        }
        Ok(())
    }

    /// Frame-locked hit-region and DirectComposition `HostBackdrop` clip sync strictly on UI thread
    /// (`on_frame_drawn`), with zero `SetWindowPos` / `ShowWindow` re-entrancy. Returns `true` when
    /// top-level window show/hide reconciliation should be posted asynchronously.
    pub fn sync_frame_drawn_ui(
        &mut self,
        hit_rects_dip: &[[f32; 4]],
        editable_rects_dip: &[[f32; 4]],
        backdrop_specs_dip: &[([f32; 4], f32, bool)],
        dpi_scale: f32,
        reduce_transparency: bool,
    ) -> Result<bool> {
        self.reduce_transparency = reduce_transparency;
        let scale = if dpi_scale.is_finite() && dpi_scale >= 0.5 {
            dpi_scale
        } else {
            1.0
        };
        self.dpi_scale = scale;
        self.sync_hit_rects(hit_rects_dip, scale);
        self.sync_editable_rects(editable_rects_dip, scale);

        let needs_window_sync = (hit_rects_dip.is_empty() && self.visible)
            || (!hit_rects_dip.is_empty() && !self.visible);

        if let Some(bd) = self.backdrop.as_mut() {
            if !self.visible || reduce_transparency || backdrop_specs_dip.is_empty() {
                bd.atomic_clear_and_hide()?;
            } else {
                let regions = widget_backdrop_specs_to_regions(backdrop_specs_dip, scale);
                if regions.is_empty() {
                    bd.atomic_clear_and_hide()?;
                } else {
                    bd.update_regions_with_smoothing(&regions, scale, FIGMA_CORNER_SMOOTHING_DEFAULT)?;
                }
            }
        }
        Ok(needs_window_sync)
    }

    /// Hides the desktop widgets canvas (`SW_HIDE`) and clears hit regions + `HostBackdrop`.
    pub fn hide(&mut self) -> Result<()> {
        self.hit_regions.set_click_through_all(true);
        if !self.last_hit_rects_px.is_empty() {
            self.hit_regions.clear();
            self.last_hit_rects_px.clear();
        }
        self.editable_regions.set_click_through_all(true);
        if !self.last_editable_rects_px.is_empty() {
            self.editable_regions.clear();
            self.last_editable_rects_px.clear();
        }
        self.visible = false;
        self.last_rect_px = None;
        self.subclass.state.wake.set_surface_bounds_visible(false, 0, 0);
        self.subclass.state.wake.clear_pressed_buttons();
        self.subclass.state.wake.release_keyboard_focus();
        self.subclass.state.wake.set_click_through_forced(true);
        hide_desktop_widgets_window(self.hwnd, self.backdrop.as_mut())
    }

    #[inline]
    pub fn hwnd(&self) -> isize {
        self.hwnd
    }

    #[inline]
    pub fn is_visible(&self) -> bool {
        self.visible
    }

    /// Updates the backing [`BackdropStyle`] if a `HostBackdropController` is attached.
    pub fn set_backdrop_style(&mut self, style: BackdropStyle) {
        if let Some(bd) = self.backdrop.as_mut() {
            let _ = bd.set_style(style);
        }
    }
}

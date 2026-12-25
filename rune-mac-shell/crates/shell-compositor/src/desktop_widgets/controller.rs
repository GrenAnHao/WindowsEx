//! Desktop Widget overlay Win32 subclass, surface controller, click-through sync, and DirectComposition `HostBackdrop`.

use std::mem::{ManuallyDrop, size_of};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWM_WINDOW_CORNER_PREFERENCE, DWMWA_EXCLUDED_FROM_PEEK, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_DONOTROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{ScreenToClient, ValidateRect};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, GetFocus, SetFocus};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GWL_STYLE, GetCursorPos, GetWindowLongPtrW, HTCLIENT, HTTRANSPARENT, HWND_TOP, IsWindow, LWA_ALPHA,
    MA_ACTIVATE, MA_NOACTIVATE, PostMessageW, SW_HIDE, SWP_FRAMECHANGED, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetForegroundWindow, SetLayeredWindowAttributes,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, WA_INACTIVE, WINDOWPOS, WM_ACTIVATE, WM_CANCELMODE, WM_CAPTURECHANGED,
    WM_DISPLAYCHANGE, WM_DPICHANGED, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_NCDESTROY,
    WM_NCHITTEST, WM_PAINT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_WINDOWPOSCHANGING, WS_BORDER, WS_CAPTION, WS_DLGFRAME,
    WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_THICKFRAME, WS_VISIBLE,
};

use crate::backdrop::{BackdropRegion, BackdropStyle, FIGMA_CORNER_SMOOTHING_DEFAULT, HostBackdropController};
use crate::hit_test::{
    InteractiveHitRegions, RectPx, RepositionGuard, decode_lparam_screen_xy, is_applying_dpi_sync,
    is_repositioning_hwnd, validate_and_complete_paint,
};
use crate::window_style::{
    get_hwnd_dpi_scale, is_shell_overlay_screenshot_yielded, is_win11_or_newer, subclass_detach_msg,
    sync_window_noactivate_ex_style, validate_hwnd, with_async_swp_if_cross_thread,
};
use crate::{CompositorError, Result};

use super::wake::{DesktopWidgetsSurfaceTarget, DesktopWidgetsSurfaceWakeHandle, WM_APP_DESKTOP_WIDGETS_SYNC};
use super::zorder::{is_desktop_widgets_buried_or_hidden, register_widget_hwnd, resolve_zorder_insert_after, unregister_widget_hwnd};

static NEXT_WIDGET_SUBCLASS_ID: AtomicUsize = AtomicUsize::new(0x5348_5747);

#[inline]
fn safe_scale(dpi_scale: f32) -> f32 { if dpi_scale.is_finite() && dpi_scale >= 0.5 { dpi_scale } else { 1.0 } }

/// Converts logical DIP card/dot hit rectangles into client-space physical [`RectPx`] regions.
pub fn widget_hit_rects_dip_to_px(hit_rects_dip: &[[f32; 4]], dpi_scale: f32) -> Vec<RectPx> {
    let scale = safe_scale(dpi_scale);
    hit_rects_dip.iter().copied()
        .filter(|[x, y, w, h]| x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite() && *w > 0.5 && *h > 0.5)
        .map(|[x, y, w, h]| RectPx::from_dip(x, y, w, h, scale)).collect()
}

/// Converts `(rect_dip, corner_radius_dip, skip_glass)` specs into `0.5px`-inset [`BackdropRegion`]s.
pub fn widget_backdrop_specs_to_regions(specs: &[([f32; 4], f32, bool)], dpi_scale: f32) -> Vec<BackdropRegion> {
    let inset_dip = 0.5 / safe_scale(dpi_scale);
    specs.iter().filter_map(|&([x, y, w, h], r, skip)| {
        if skip || !x.is_finite() || !y.is_finite() || !w.is_finite() || !h.is_finite() { return None; }
        let (iw, ih) = ((w - 2.0 * inset_dip).max(0.0), (h - 2.0 * inset_dip).max(0.0));
        (iw > 0.5 && ih > 0.5).then(|| BackdropRegion::new(x + inset_dip, y + inset_dip, iw, ih, if r.is_finite() { (r - inset_dip).max(0.0) } else { 0.0 }))
    }).collect()
}

/// Configures `hwnd` for bottom-level wallpaper-anchored desktop embedding.
pub fn configure_desktop_widgets_window(hwnd: isize) -> Result<()> {
    let hwnd_win = validate_hwnd(hwnd)?;
    let _guard = RepositionGuard::enter(hwnd);
    // SAFETY: `hwnd_win` passed `IsWindow`; style and Z-order updates execute within `RepositionGuard`.
    unsafe {
        let style = GetWindowLongPtrW(hwnd_win, GWL_STYLE) as u32;
        let strip_s = (WS_CAPTION | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_SYSMENU | WS_BORDER | WS_DLGFRAME | WS_VISIBLE).0;
        SetWindowLongPtrW(hwnd_win, GWL_STYLE, ((style & !strip_s) | WS_POPUP.0) as isize);
        let ex = GetWindowLongPtrW(hwnd_win, GWL_EXSTYLE) as u32;
        let new_ex = (ex & !(WS_EX_APPWINDOW | WS_EX_TOPMOST).0) | WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0 | WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0;
        SetWindowLongPtrW(hwnd_win, GWL_EXSTYLE, new_ex as isize);
        let _ = SetLayeredWindowAttributes(hwnd_win, COLORREF(0), 255, LWA_ALPHA);
        let insert_after = resolve_zorder_insert_after(hwnd).unwrap_or(HWND_TOP);
        let flags = with_async_swp_if_cross_thread(
            hwnd_win,
            Some(insert_after),
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_NOOWNERZORDER | SWP_HIDEWINDOW,
        );
        SetWindowPos(hwnd_win, Some(insert_after), 0, 0, 0, 0, flags)
            .map_err(|e| CompositorError::win32("SetWindowPos(configure_desktop_widgets_window)", e.to_string()))?;
        if is_win11_or_newer() {
            let corner_pref: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_DONOTROUND;
            let _ = DwmSetWindowAttribute(hwnd_win, DWMWA_WINDOW_CORNER_PREFERENCE, (&raw const corner_pref).cast(), size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32);
        }
        let peek_excluded: u32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd_win,
            DWMWA_EXCLUDED_FROM_PEEK,
            (&raw const peek_excluded).cast(),
            size_of::<u32>() as u32,
        );
    }
    Ok(())
}

fn show_desktop_widgets_window(hwnd: isize, rect: RectPx, check_zorder: bool) -> Result<()> {
    let hwnd_win = validate_hwnd(hwnd)?;
    let (w, h) = (rect.width(), rect.height());
    if w <= 0 || h <= 0 { return Ok(()); }
    let _guard = RepositionGuard::enter(hwnd);
    let insert_after = (check_zorder && !is_shell_overlay_screenshot_yielded())
        .then(|| resolve_zorder_insert_after(hwnd))
        .flatten();
    let base = SWP_SHOWWINDOW | SWP_NOACTIVATE | SWP_NOOWNERZORDER;
    let flags = with_async_swp_if_cross_thread(
        hwnd_win,
        insert_after,
        if insert_after.is_some() { base } else { base | SWP_NOZORDER },
    );
    // SAFETY: `hwnd_win` passed `IsWindow`; `RepositionGuard` prevents re-entrant Z-order overrides,
    // and `SWP_ASYNCWINDOWPOS` avoids synchronous stalls against external anchor threads.
    unsafe {
        SetWindowPos(hwnd_win, insert_after, rect.left, rect.top, w, h, flags)
            .map_err(|e| CompositorError::win32("SetWindowPos(show_desktop_widgets_window)", e.to_string()))
    }
}

fn hide_desktop_widgets_window(hwnd: isize, backdrop: Option<&mut HostBackdropController>) -> Result<()> {
    let hwnd_win = validate_hwnd(hwnd)?;
    let _guard = RepositionGuard::enter(hwnd);
    if let Some(bd) = backdrop { bd.atomic_clear_and_hide()?; }
    // SAFETY: `hwnd_win` passed `IsWindow`.
    unsafe { let _ = ShowWindow(hwnd_win, SW_HIDE); let _ = ValidateRect(Some(hwnd_win), None); }
    Ok(())
}

struct DesktopWidgetsSubclassState {
    hit_regions: InteractiveHitRegions, editable_regions: InteractiveHitRegions,
    wake: DesktopWidgetsSurfaceWakeHandle, on_sync: Arc<dyn Fn() + Send + Sync>,
    on_display_change: Option<Arc<dyn Fn(f32) + Send + Sync>>, detached: AtomicBool,
}

struct DesktopWidgetsSubclass {
    hwnd: HWND, owner_tid: u32, subclass_id: usize,
    state: Arc<DesktopWidgetsSubclassState>, raw_ref_ptr: *const DesktopWidgetsSubclassState,
}

// SAFETY: Owns opaque `HWND`, numeric ID, and `Arc<DesktopWidgetsSubclassState>`.
unsafe impl Send for DesktopWidgetsSubclass {}

impl DesktopWidgetsSubclass {
    fn install(
        hwnd: isize, hit_regions: InteractiveHitRegions, editable_regions: InteractiveHitRegions,
        wake: DesktopWidgetsSurfaceWakeHandle, on_sync: Arc<dyn Fn() + Send + Sync>, on_display_change: Option<Arc<dyn Fn(f32) + Send + Sync>>,
    ) -> Result<Self> {
        let hwnd_win = validate_hwnd(hwnd)?;
        let subclass_id = NEXT_WIDGET_SUBCLASS_ID.fetch_add(1, Ordering::Relaxed);
        let state = Arc::new(DesktopWidgetsSubclassState { hit_regions, editable_regions, wake, on_sync, on_display_change, detached: AtomicBool::new(false) });
        let raw_ref_ptr = Arc::into_raw(Arc::clone(&state));
        // SAFETY: `hwnd_win` is valid; `raw_ref_ptr` is reclaimed once across detach/NCDESTROY/Drop.
        let ok = unsafe { SetWindowSubclass(hwnd_win, Some(desktop_widgets_subclass_proc), subclass_id, raw_ref_ptr as usize).as_bool() };
        if !ok {
            unsafe { drop(Arc::from_raw(raw_ref_ptr)); }
            return Err(CompositorError::win32("SetWindowSubclass(DesktopWidgetsSubclass)", format!("failed on HWND 0x{hwnd:x}")));
        }
        Ok(Self { hwnd: hwnd_win, owner_tid: unsafe { GetCurrentThreadId() }, subclass_id, state, raw_ref_ptr })
    }
}

unsafe fn reclaim_subclass_ptr(ptr: *const DesktopWidgetsSubclassState) {
    if !ptr.is_null() && !unsafe { (*ptr).detached.swap(true, Ordering::AcqRel) } {
        unsafe { drop(Arc::from_raw(ptr)); }
    }
}

impl Drop for DesktopWidgetsSubclass {
    fn drop(&mut self) {
        if self.state.detached.load(Ordering::Acquire) { return; }
        let alive = unsafe { IsWindow(Some(self.hwnd)).as_bool() };
        if alive && unsafe { GetCurrentThreadId() } != self.owner_tid {
            let detach_msg = subclass_detach_msg();
            if (detach_msg != 0 && unsafe { PostMessageW(Some(self.hwnd), detach_msg, WPARAM(self.subclass_id), LPARAM(0)) }.is_ok())
                || unsafe { IsWindow(Some(self.hwnd)).as_bool() }
            {
                return;
            }
        }
        if !alive || unsafe { RemoveWindowSubclass(self.hwnd, Some(desktop_widgets_subclass_proc), self.subclass_id).as_bool() } {
            unsafe { reclaim_subclass_ptr(self.raw_ref_ptr); }
        }
    }
}

#[inline]
unsafe fn borrow_state<'a>(dw_ref_data: usize) -> Option<&'a DesktopWidgetsSubclassState> {
    (dw_ref_data != 0).then(|| unsafe { &*(dw_ref_data as *const DesktopWidgetsSubclassState) })
}

fn handle_widget_nchittest(hwnd: HWND, lparam: LPARAM, dw_ref_data: usize) -> LRESULT {
    if let Some(st) = unsafe { borrow_state(dw_ref_data) } {
        let (sx, sy) = decode_lparam_screen_xy(lparam.0);
        let mut pt = POINT { x: sx, y: sy };
        if unsafe { ScreenToClient(hwnd, &raw mut pt).as_bool() } && st.hit_regions.contains_point(pt.x, pt.y) {
            return LRESULT(HTCLIENT as isize);
        }
        if !st.wake.is_pointer_pressed() && unsafe { GetCapture() } != hwnd { st.wake.try_enable_click_through_nonblocking(); }
    }
    LRESULT(HTTRANSPARENT as isize)
}

fn handle_widget_pointer_msg(hwnd: HWND, umsg: u32, lparam: LPARAM, dw_ref_data: usize) {
    let Some(st) = (unsafe { borrow_state(dw_ref_data) }) else { return; };
    match umsg {
        WM_LBUTTONDOWN => {
            st.wake.set_button_pressed(0x01, true);
            let (cx, cy) = decode_lparam_screen_xy(lparam.0);
            if st.editable_regions.contains_point(cx, cy) {
                let _ = sync_window_noactivate_ex_style(hwnd.0 as isize, false);
                st.wake.set_keyboard_focus_active(true);
                unsafe { if GetFocus() != hwnd { let _ = SetForegroundWindow(hwnd); let _ = SetFocus(Some(hwnd)); } }
            } else if st.wake.is_keyboard_focus_active() { st.wake.release_keyboard_focus(); }
        }
        WM_LBUTTONUP => st.wake.set_button_pressed(0x01, false),
        WM_RBUTTONDOWN => st.wake.set_button_pressed(0x02, true),
        WM_RBUTTONUP => st.wake.set_button_pressed(0x02, false),
        WM_CANCELMODE => st.wake.clear_pressed_buttons(),
        WM_CAPTURECHANGED if lparam.0 != hwnd.0 as isize => st.wake.clear_pressed_buttons(),
        _ => {}
    }
}

unsafe extern "system" fn desktop_widgets_subclass_proc(hwnd: HWND, umsg: u32, wparam: WPARAM, lparam: LPARAM, uid: usize, dw_ref: usize) -> LRESULT {
    catch_unwind(AssertUnwindSafe(|| {
        let _keepalive = (dw_ref != 0).then(|| ManuallyDrop::new(unsafe { Arc::from_raw(dw_ref as *const DesktopWidgetsSubclassState) }).clone());
        let detach_msg = subclass_detach_msg();
        if detach_msg != 0 && umsg == detach_msg && wparam.0 == uid {
            unsafe { let _ = RemoveWindowSubclass(hwnd, Some(desktop_widgets_subclass_proc), uid); reclaim_subclass_ptr(dw_ref as *const _); }
            return LRESULT(0);
        }
        unsafe { desktop_widgets_subclass_proc_inner(hwnd, umsg, wparam, lparam, uid, dw_ref) }
    })).unwrap_or(LRESULT(0))
}

unsafe fn desktop_widgets_subclass_proc_inner(hwnd: HWND, umsg: u32, wparam: WPARAM, lparam: LPARAM, uid: usize, dw_ref: usize) -> LRESULT {
    match umsg {
        WM_APP_DESKTOP_WIDGETS_SYNC => {
            if let Some(st) = unsafe { borrow_state(dw_ref) } {
                if wparam.0 != 0 { st.wake.zorder_dirty.store(true, Ordering::Release); }
                st.wake.sync_pending.store(false, Ordering::Release);
                (st.on_sync)();
            }
            LRESULT(0)
        }
        WM_WINDOWPOSCHANGING => {
            let wp = lparam.0 as *mut WINDOWPOS;
            if !wp.is_null() && !is_repositioning_hwnd(hwnd.0 as isize) && unsafe { ((*wp).flags.0 & SWP_NOZORDER.0) == 0 } {
                unsafe { (*wp).flags.0 |= SWP_NOZORDER.0; }
                if let Some(st) = unsafe { borrow_state(dw_ref) } { st.wake.request_zorder_reanchor(); }
            }
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        WM_MOUSEACTIVATE => {
            if let Some(st) = unsafe { borrow_state(dw_ref) } {
                let mut pt = POINT::default();
                if unsafe { GetCursorPos(&raw mut pt).is_ok() && ScreenToClient(hwnd, &raw mut pt).as_bool() && st.editable_regions.contains_point(pt.x, pt.y) } {
                    let _ = sync_window_noactivate_ex_style(hwnd.0 as isize, false);
                    st.wake.set_keyboard_focus_active(true);
                    return LRESULT(MA_ACTIVATE as isize);
                }
                if st.wake.is_keyboard_focus_active() { st.wake.release_keyboard_focus(); }
            }
            LRESULT(MA_NOACTIVATE as isize)
        }
        WM_ACTIVATE if (wparam.0 & 0xFFFF) == (WA_INACTIVE as usize) => {
            if let Some(st) = unsafe { borrow_state(dw_ref) } { st.wake.release_keyboard_focus(); }
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        WM_KILLFOCUS => {
            if let Some(st) = unsafe { borrow_state(dw_ref) } { st.wake.release_keyboard_focus(); }
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP | WM_CANCELMODE | WM_CAPTURECHANGED => {
            handle_widget_pointer_msg(hwnd, umsg, lparam, dw_ref);
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        WM_NCHITTEST => handle_widget_nchittest(hwnd, lparam, dw_ref),
        WM_PAINT if is_repositioning_hwnd(hwnd.0 as isize) => { validate_and_complete_paint(hwnd); LRESULT(0) }
        WM_DPICHANGED | WM_DISPLAYCHANGE => {
            let res = unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) };
            let raw_hwnd = hwnd.0 as isize;
            if let Some(st) = unsafe { borrow_state(dw_ref) } {
                let scale = if umsg == WM_DPICHANGED && (wparam.0 & 0xFFFF) >= 48 { (wparam.0 & 0xFFFF) as f32 / 96.0 } else { get_hwnd_dpi_scale(raw_hwnd) }.max(0.5);
                st.wake.dpi_scale_bits.store(scale.to_bits(), Ordering::Release);
                if (umsg == WM_DISPLAYCHANGE
                    || (!is_repositioning_hwnd(raw_hwnd) && !is_applying_dpi_sync(raw_hwnd)))
                    && let Some(cb) = &st.on_display_change
                {
                    cb(scale);
                }
                st.wake.request_zorder_reanchor();
            }
            res
        }
        WM_NCDESTROY => {
            unregister_widget_hwnd(hwnd.0 as isize);
            unsafe { let _ = RemoveWindowSubclass(hwnd, Some(desktop_widgets_subclass_proc), uid); }
            if dw_ref != 0 {
                let ptr = dw_ref as *const DesktopWidgetsSubclassState;
                unsafe { (*ptr).wake.on_hwnd_destroyed(); reclaim_subclass_ptr(ptr); }
            }
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        _ => unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) },
    }
}

fn sync_region_group(regions: &InteractiveHitRegions, cache: &mut Vec<RectPx>, rects_dip: &[[f32; 4]], scale: f32) -> bool {
    if rects_dip.is_empty() {
        if !cache.is_empty() { regions.clear(); cache.clear(); }
        regions.set_click_through_all(true);
        return false;
    }
    let next = widget_hit_rects_dip_to_px(rects_dip, scale);
    if next != *cache { regions.set_regions(&next); *cache = next; }
    regions.set_click_through_all(false);
    true
}

/// UI-thread-only Win32 + DirectComposition surface controller for the `desktop_widgets` window.
pub struct DesktopWidgetsSurfaceController {
    hwnd: isize, dpi_scale: f32,
    hit_regions: InteractiveHitRegions, last_hit_rects_px: Vec<RectPx>,
    editable_regions: InteractiveHitRegions, last_editable_rects_px: Vec<RectPx>,
    subclass: DesktopWidgetsSubclass, backdrop: Option<HostBackdropController>,
    visible: bool, reduce_transparency: bool, last_rect_px: Option<RectPx>,
}

impl DesktopWidgetsSurfaceController {
    /// Attaches wallpaper-aware Z-order subclassing, hit-testing, and DirectComposition `HostBackdrop` to `hwnd`.
    pub fn attach(hwnd: isize, wake: DesktopWidgetsSurfaceWakeHandle, on_sync: Arc<dyn Fn() + Send + Sync>, on_display_change: Option<Arc<dyn Fn(f32) + Send + Sync>>) -> Result<Self> {
        configure_desktop_widgets_window(hwnd)?;
        let dpi_scale = get_hwnd_dpi_scale(hwnd).max(0.5);
        wake.bind_hwnd(hwnd, dpi_scale);
        let (hit_regions, editable_regions) = (wake.hit_regions(), wake.editable_regions());
        hit_regions.set_click_through_all(true);
        editable_regions.set_click_through_all(true);
        wake.set_surface_bounds_visible(false, 0, 0);
        wake.set_click_through_forced(true);

        let subclass = DesktopWidgetsSubclass::install(hwnd, hit_regions.clone(), editable_regions.clone(), wake, on_sync, on_display_change)?;
        register_widget_hwnd(hwnd);
        let backdrop = match HostBackdropController::attach_with_style(hwnd, BackdropStyle::clear_glass()) {
            Ok(mut bd) => { let _ = bd.atomic_clear_and_hide(); Some(bd) }
            Err(err) => { eprintln!("[shell-compositor] warning: DesktopWidgets HostBackdropController attach failed: {err}"); None }
        };
        let _ = hide_desktop_widgets_window(hwnd, None);
        Ok(Self {
            hwnd, dpi_scale, hit_regions, last_hit_rects_px: Vec::new(), editable_regions, last_editable_rects_px: Vec::new(),
            subclass, backdrop, visible: false, reduce_transparency: false, last_rect_px: None,
        })
    }

    pub fn apply_pending_on_ui_thread(&mut self, target: Option<DesktopWidgetsSurfaceTarget>, zorder_dirty: bool) -> Result<()> {
        let cached_scale = self.subclass.state.wake.cached_dpi_scale();
        if cached_scale.is_finite() && cached_scale >= 0.5 { self.dpi_scale = cached_scale; }
        if let Some(t) = target {
            self.reduce_transparency = t.reduce_transparency;
            if !t.visible { return self.hide(); }
            if !sync_region_group(&self.hit_regions, &mut self.last_hit_rects_px, &t.hit_rects_dip, self.dpi_scale) {
                self.subclass.state.wake.set_click_through_forced(true);
            }
            let yield_active = is_shell_overlay_screenshot_yielded();
            let check_z = !yield_active && (t.force_zorder_check || zorder_dirty || !self.visible || is_desktop_widgets_buried_or_hidden(self.hwnd));
            if !self.visible || self.last_rect_px != Some(t.rect_px) || check_z {
                show_desktop_widgets_window(self.hwnd, t.rect_px, check_z)?;
                self.last_rect_px = Some(t.rect_px);
                self.visible = true;
            }
            self.subclass.state.wake.set_surface_bounds_visible(true, t.rect_px.left, t.rect_px.top);
            return Ok(());
        }
        if zorder_dirty && self.visible && !is_shell_overlay_screenshot_yielded() && let Some(rect) = self.last_rect_px
            && (is_desktop_widgets_buried_or_hidden(self.hwnd) || resolve_zorder_insert_after(self.hwnd).is_some())
        {
            show_desktop_widgets_window(self.hwnd, rect, true)?;
            self.subclass.state.wake.set_surface_bounds_visible(true, rect.left, rect.top);
        }
        Ok(())
    }

    pub fn sync_frame_drawn_ui(
        &mut self, hit_rects_dip: &[[f32; 4]], editable_rects_dip: &[[f32; 4]], backdrop_specs_dip: &[([f32; 4], f32, bool)],
        dpi_scale: f32, reduce_transparency: bool,
    ) -> Result<bool> {
        self.reduce_transparency = reduce_transparency;
        let scale = safe_scale(dpi_scale);
        self.dpi_scale = scale;
        sync_region_group(&self.hit_regions, &mut self.last_hit_rects_px, hit_rects_dip, scale);
        if !sync_region_group(&self.editable_regions, &mut self.last_editable_rects_px, editable_rects_dip, scale)
            && self.subclass.state.wake.is_keyboard_focus_active()
        {
            self.subclass.state.wake.release_keyboard_focus();
        }
        let has_content = !hit_rects_dip.is_empty() || !backdrop_specs_dip.is_empty();
        if let Some(bd) = self.backdrop.as_mut() {
            if !self.visible || reduce_transparency || backdrop_specs_dip.is_empty() {
                bd.atomic_clear_and_hide()?;
            } else {
                let regions = widget_backdrop_specs_to_regions(backdrop_specs_dip, scale);
                if regions.is_empty() { bd.atomic_clear_and_hide()?; }
                else { bd.update_regions_with_smoothing(&regions, scale, FIGMA_CORNER_SMOOTHING_DEFAULT)?; }
            }
        }
        Ok(has_content != self.visible)
    }

    pub fn hide(&mut self) -> Result<()> {
        sync_region_group(&self.hit_regions, &mut self.last_hit_rects_px, &[], self.dpi_scale);
        sync_region_group(&self.editable_regions, &mut self.last_editable_rects_px, &[], self.dpi_scale);
        self.visible = false;
        self.last_rect_px = None;
        self.subclass.state.wake.set_surface_bounds_visible(false, 0, 0);
        self.subclass.state.wake.clear_pressed_buttons();
        self.subclass.state.wake.release_keyboard_focus();
        self.subclass.state.wake.set_click_through_forced(true);
        hide_desktop_widgets_window(self.hwnd, self.backdrop.as_mut())
    }

    #[inline] pub fn hwnd(&self) -> isize { self.hwnd }
    #[inline] pub fn is_visible(&self) -> bool { self.visible }
    pub fn set_backdrop_style(&mut self, style: BackdropStyle) { if let Some(bd) = self.backdrop.as_mut() { let _ = bd.set_style(style); } }
}

impl Drop for DesktopWidgetsSurfaceController { fn drop(&mut self) { unregister_widget_hwnd(self.hwnd); } }

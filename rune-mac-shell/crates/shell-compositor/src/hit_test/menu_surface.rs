use std::mem::ManuallyDrop;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, RwLock, TryLockError};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture,
};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DBLCLKS, GCL_STYLE, GetClassLongPtrW, IsWindow, PostMessageW, SetClassLongPtrW,
    WM_CANCELMODE, WM_CAPTURECHANGED, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_KEYDOWN, WM_KEYUP,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MOUSEACTIVATE, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_MOVE, WM_NCDESTROY, WM_NCHITTEST, WM_PAINT, WM_RBUTTONDOWN, WM_RBUTTONUP,
    WM_SETTINGCHANGE, WM_SIZE, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_WINDOWPOSCHANGED,
};

use crate::window_style::subclass_detach_msg;
use crate::{CompositorError, Result};

use super::dock_subclass::decode_utf16_ptr_bounded;
use super::setting_change::{DisplayChangeKind, SettingChangeEvent};
use super::geometry::{
    InteractiveHitRegions, PointerModifiers, RectPx,
    is_alt_key_down,
};
use super::guards::{
    AtomicOptionalRectPx, NEXT_SUBCLASS_ID, PendingDpiReposition, PendingDpiSlot,
    PendingGeometryChange, WM_APP_STATE_UPDATED, WM_INPUT_MSG,
    WM_MOUSELEAVE_MSG,
    is_repositioning_hwnd, normalize_client_rect_for_hwnd, post_wm_app_state_updated,
};

/// Pointer, mouse-wheel, drag-capture, live `VK_MENU` (`Alt`), and `WM_SETTINGCHANGE` events
/// emitted by [`MenuSurfaceSubclass`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuSurfaceEvent {
    MouseDown {
        msg: u32,
        client_x: i32,
        client_y: i32,
        screen_x: i32,
        screen_y: i32,
        modifiers: PointerModifiers,
    },
    MouseMove {
        client_x: i32,
        client_y: i32,
        screen_x: i32,
        screen_y: i32,
        modifiers: PointerModifiers,
        left_button_down: bool,
    },
    MouseUp {
        msg: u32,
        client_x: i32,
        client_y: i32,
        screen_x: i32,
        screen_y: i32,
        modifiers: PointerModifiers,
    },
    MouseLeave,
    CaptureChanged,
    MouseWheel {
        delta: i16,
        client_x: i32,
        client_y: i32,
        screen_x: i32,
        screen_y: i32,
        modifiers: PointerModifiers,
    },
    AltKeyChanged {
        alt_down: bool,
    },
    SettingChange(SettingChangeEvent),
    StateUpdated,
}

/// Callback invoked for [`MenuSurfaceEvent`]s on `MenuBar` / `PopoverWindow` / `SpotlightWindow`.
pub type MenuSurfaceEventHook = Arc<dyn Fn(MenuSurfaceEvent) + Send + Sync>;

type MouseDownHook = Arc<dyn Fn(u32, i32, i32) + Send + Sync>;

/// Callback invoked for `WM_DISPLAYCHANGE` / `WM_DPICHANGED` notifications on [`ClickThroughSubclass`]
/// and [`MenuSurfaceSubclass`].
pub type DisplayChangeHook = Arc<dyn Fn(DisplayChangeKind) + Send + Sync>;

pub(super) struct MenuSurfaceState {
    pub(super) allow_activate: bool,
    pub(super) on_mouse_down: RwLock<Option<MouseDownHook>>,
    pub(super) on_display_change: RwLock<Option<DisplayChangeHook>>,
    pub(super) on_event: RwLock<Option<MenuSurfaceEventHook>>,
    pub(super) capture_on_left_down: AtomicBool,
    pub(super) capture_regions: RwLock<Option<InteractiveHitRegions>>,
    pub(super) interactive_client_rect: AtomicOptionalRectPx,
    pub(super) extra_interactive_client_rects: RwLock<Vec<RectPx>>,
    pub(super) menubar_full_client_hit_test: AtomicBool,
    pub(super) drag_capturing: AtomicBool,
    pub(super) last_alt_down: AtomicBool,
    pub(super) tracking_mouse_leave: AtomicBool,
    pub(super) state_update_pending: AtomicBool,
    pub(super) is_repositioning_hwnd: Arc<AtomicBool>,
    pub(super) paint_suppressed: AtomicBool,
    pub(super) pending_dpi: Arc<PendingDpiSlot>,
    pub(super) raw_mouse_dy_px: Arc<AtomicI32>,
    pub(super) raw_mouse_is_absolute: Arc<AtomicBool>,
    pub(super) raw_input_registered: AtomicBool,
    pub(super) detached: AtomicBool,
}

impl MenuSurfaceState {
    pub(super) fn emit(&self, event: MenuSurfaceEvent) {
        let cb = self
            .on_event
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if let Some(cb) = cb {
            cb(event);
        }
    }

    pub(super) fn try_emit_display_change(&self, kind: DisplayChangeKind) {
        let cb = match self.on_display_change.try_read() {
            Ok(guard) => guard.clone(),
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner().clone(),
            Err(TryLockError::WouldBlock) => None,
        };
        if let Some(cb) = cb {
            cb(kind);
        }
    }

    pub(super) fn has_event_hook(&self) -> bool {
        self.on_event
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_some()
    }

    fn clear_hooks(&self) {
        *self
            .on_event
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        *self
            .on_display_change
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        *self
            .on_mouse_down
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    }
}

/// Non-activating interactive surface subclass (`MenuBar`, `PopoverWindow`, `SpotlightWindow`)
/// guaranteeing `WM_NCHITTEST -> HTCLIENT`, `WM_MOUSEACTIVATE -> MA_NOACTIVATE` (unless
/// `allow_activate` is true), pointer/wheel/capture hooks, live `VK_MENU` (`Alt`) tracking,
/// `WM_DPICHANGED`/`WM_DISPLAYCHANGE`, and `WM_SETTINGCHANGE` (`SPI_SETCLIENTAREAANIMATION`)
/// forwarding (without triggering WorkArea layout loops).
pub struct MenuSurfaceSubclass {
    hwnd: HWND,
    owner_tid: u32,
    subclass_id: usize,
    state: Arc<MenuSurfaceState>,
    raw_ref_ptr: *const MenuSurfaceState,
}

unsafe impl Send for MenuSurfaceSubclass {}

impl MenuSurfaceSubclass {
    /// Installs [`MenuSurfaceSubclass`] on `hwnd`.
    pub fn install(
        hwnd: isize,
        allow_activate: bool,
        on_mouse_down: Option<MouseDownHook>,
        on_display_change: Option<DisplayChangeHook>,
    ) -> Result<Self> {
        Self::install_with_events(hwnd, allow_activate, on_mouse_down, on_display_change, None)
    }

    /// Installs [`MenuSurfaceSubclass`] on `hwnd` with an optional [`MenuSurfaceEventHook`] for
    /// `WM_MOUSEWHEEL`, pointer modifiers, press-drag-release capture, live `VK_MENU` tracking, and
    /// `WM_SETTINGCHANGE`.
    pub fn install_with_events(
        hwnd: isize,
        allow_activate: bool,
        on_mouse_down: Option<MouseDownHook>,
        on_display_change: Option<DisplayChangeHook>,
        on_event: Option<MenuSurfaceEventHook>,
    ) -> Result<Self> {
        if hwnd == 0 {
            return Err(CompositorError::InvalidHwnd(hwnd));
        }
        let hwnd_win = HWND(hwnd as *mut _);
        if unsafe { !IsWindow(Some(hwnd_win)).as_bool() } {
            return Err(CompositorError::InvalidHwnd(hwnd));
        }

        // Ensure the window class carries CS_DBLCLKS so native double-click messages
        // (`WM_LBUTTONDBLCLK`) are always dispatched on MenuBar / tray icons.
        unsafe {
            let cur_style = GetClassLongPtrW(hwnd_win, GCL_STYLE);
            let desired = cur_style | (CS_DBLCLKS.0 as usize);
            if desired != cur_style {
                let _ = SetClassLongPtrW(hwnd_win, GCL_STYLE, desired as isize);
            }
        }

        let subclass_id = NEXT_SUBCLASS_ID.fetch_add(1, Ordering::Relaxed);
        let state = Arc::new(MenuSurfaceState {
            allow_activate,
            on_mouse_down: RwLock::new(on_mouse_down),
            on_display_change: RwLock::new(on_display_change),
            on_event: RwLock::new(on_event),
            capture_on_left_down: AtomicBool::new(false),
            capture_regions: RwLock::new(None),
            interactive_client_rect: AtomicOptionalRectPx::new(),
            extra_interactive_client_rects: RwLock::new(Vec::new()),
            menubar_full_client_hit_test: AtomicBool::new(false),
            drag_capturing: AtomicBool::new(false),
            last_alt_down: AtomicBool::new(is_alt_key_down()),
            tracking_mouse_leave: AtomicBool::new(false),
            state_update_pending: AtomicBool::new(false),
            is_repositioning_hwnd: Arc::new(AtomicBool::new(false)),
            paint_suppressed: AtomicBool::new(false),
            pending_dpi: Arc::new(PendingDpiSlot::new()),
            raw_mouse_dy_px: Arc::new(AtomicI32::new(0)),
            raw_mouse_is_absolute: Arc::new(AtomicBool::new(false)),
            raw_input_registered: AtomicBool::new(false),
            detached: AtomicBool::new(false),
        });
        let raw_ref_ptr = Arc::into_raw(Arc::clone(&state));

        let installed = unsafe {
            SetWindowSubclass(
                hwnd_win,
                Some(menu_surface_subclass_proc),
                subclass_id,
                raw_ref_ptr as usize,
            )
            .as_bool()
        };
        if !installed {
            unsafe {
                drop(Arc::from_raw(raw_ref_ptr));
            }
            return Err(CompositorError::win32(
                "SetWindowSubclass(MenuSurfaceSubclass)",
                format!("failed to install menu surface subclass on HWND 0x{hwnd:x}"),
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

    /// Replaces or clears the [`MenuSurfaceEventHook`] callback.
    pub fn set_event_hook(&self, on_event: Option<MenuSurfaceEventHook>) {
        let mut guard = self
            .state
            .on_event
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = on_event;
    }

    /// Enables or disables automatic `SetCapture` on `WM_LBUTTONDOWN` for press-drag-release menu
    /// tracking across separate `MenuBar` and `PopoverWindow` HWNDs.
    pub fn set_capture_on_left_down(&self, enabled: bool) {
        self.state
            .capture_on_left_down
            .store(enabled, Ordering::Release);
    }

    /// Optionally restricts automatic `WM_LBUTTONDOWN` `SetCapture` to clicks inside `regions`.
    /// When `None`, any `WM_LBUTTONDOWN` captures when [`Self::set_capture_on_left_down`] is true.
    pub fn set_capture_hit_regions(&self, regions: Option<InteractiveHitRegions>) {
        let mut guard = self
            .state
            .capture_regions
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = regions;
    }

    /// Restricts `WM_NCHITTEST` `HTCLIENT` hit-testing to `rect` in **local client physical
    /// pixels** `(0, 0, client_w, client_h)` (returning `HTTRANSPARENT` outside `rect`), or
    /// restores whole-window `HTCLIENT` when `None`.
    ///
    /// Defensively normalizes virtual-screen rectangles accidentally passed for secondary monitors
    /// (e.g. `[-1920, 0, 0, 28]` or `[0, 1440, 1920, 1468]`) back into local client coordinates so
    /// secondary MenuBars never click-through. Stored lock-free for wait-free `WM_NCHITTEST`.
    pub fn set_interactive_client_rect(&self, rect: Option<RectPx>) {
        let normalized = rect.map(|r| normalize_client_rect_for_hwnd(self.hwnd, r));
        self.state.interactive_client_rect.store(normalized);
        if let Ok(mut extra) = self.state.extra_interactive_client_rects.write() {
            extra.clear();
        }
    }

    /// Sets multiple interactive `WM_NCHITTEST` `HTCLIENT` rectangles in local client physical
    /// pixels (e.g., parent menu card + cascading submenu card + pointer bridge corridor),
    /// returning `HTTRANSPARENT` everywhere outside their union.
    pub fn set_interactive_client_rects(&self, rects: &[RectPx]) {
        if rects.is_empty() {
            self.set_interactive_client_rect(None);
            return;
        }
        let mut normalized: Vec<RectPx> = rects
            .iter()
            .map(|r| normalize_client_rect_for_hwnd(self.hwnd, *r))
            .collect();
        let primary = normalized.remove(0);
        self.state.interactive_client_rect.store(Some(primary));
        if let Ok(mut extra) = self.state.extra_interactive_client_rects.write() {
            *extra = normalized;
        }
    }

    /// Convenience helper setting the interactive `WM_NCHITTEST` hit-rect to local client bounds
    /// `(0, 0, width_px.max(0), height_px.max(0))` (strictly local coordinates, never screen
    /// coordinates).
    pub fn set_interactive_client_size(&self, width_px: i32, height_px: i32) {
        self.state
            .interactive_client_rect
            .store(Some(RectPx::new(0, 0, width_px.max(0), height_px.max(0))));
        if let Ok(mut extra) = self.state.extra_interactive_client_rects.write() {
            extra.clear();
        }
    }

    /// Returns the currently installed local client interactive hit-rect, if any.
    #[inline]
    pub fn interactive_client_rect(&self) -> Option<RectPx> {
        self.state.interactive_client_rect.load()
    }

    /// Locks `WM_NCHITTEST` to full live client bounds `(0 <= cx < client_w && 0 <= cy < client_h)`
    /// via `GetClientRect` whenever `!paint_suppressed`, guaranteeing visible primary/secondary
    /// `MenuBar` surfaces unconditionally return `HTCLIENT` (zero click-through even if
    /// `interactive_client_rect` was not yet synced after a DPI or monitor change).
    #[inline]
    pub fn set_menubar_full_client_hit_test(&self, enabled: bool) {
        self.state
            .menubar_full_client_hit_test
            .store(enabled, Ordering::Release);
    }

    /// Returns `true` when full-client `MenuBar` `WM_NCHITTEST` mode is enabled.
    #[inline]
    pub fn is_menubar_full_client_hit_test(&self) -> bool {
        self.state
            .menubar_full_client_hit_test
            .load(Ordering::Acquire)
    }

    /// Marks whether this surface HWND is actively executing a cross-monitor `SetWindowPos`.
    #[inline]
    pub fn set_repositioning_hwnd(&self, repositioning: bool) {
        self.state
            .is_repositioning_hwnd
            .store(repositioning, Ordering::Release);
    }

    /// Returns `true` if either [`RepositionGuard`] or [`Self::set_repositioning_hwnd`] is active
    /// for this surface HWND.
    #[inline]
    pub fn is_repositioning_hwnd(&self) -> bool {
        is_repositioning_hwnd(self.hwnd.0 as isize)
            || self.state.is_repositioning_hwnd.load(Ordering::Acquire)
    }

    /// Returns a cloneable lock-free handle to this subclass's `is_repositioning_hwnd` flag.
    #[inline]
    pub fn repositioning_handle(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.state.is_repositioning_hwnd)
    }

    /// Suppresses `WM_PAINT` forwarding while hidden (`opacity == 0`), calling
    /// `ValidateRect(Some(hwnd), None)` before returning `LRESULT(0)` to prevent 100% CPU loops.
    #[inline]
    pub fn set_paint_suppressed(&self, suppressed: bool) {
        self.state
            .paint_suppressed
            .store(suppressed, Ordering::Release);
    }

    /// Returns `true` when `WM_PAINT` is suppressed (auto-validated) for this surface HWND.
    #[inline]
    pub fn is_paint_suppressed(&self) -> bool {
        self.state.paint_suppressed.load(Ordering::Acquire)
    }

    /// Returns a cloneable lock-free handle to the deferred DPI/geometry dirty slot.
    #[inline]
    pub fn pending_dpi_slot(&self) -> Arc<PendingDpiSlot> {
        Arc::clone(&self.state.pending_dpi)
    }

    /// Atomically takes and clears any deferred `WM_DPICHANGED` payload captured lock-free.
    #[inline]
    pub fn take_pending_dpi_change(&self) -> Option<PendingDpiReposition> {
        self.state.pending_dpi.take_pending_dpi_change()
    }

    /// Atomically takes and clears any deferred `WM_WINDOWPOSCHANGED` / `WM_SIZE` / `WM_MOVE`
    /// geometry update captured while repositioning.
    #[inline]
    pub fn take_pending_geometry_change(&self) -> Option<PendingGeometryChange> {
        self.state.pending_dpi.take_pending_geometry_change()
    }

    /// Coalesces and posts [`WM_APP_STATE_UPDATED`] to this window's message loop.
    pub fn post_state_updated(&self) -> bool {
        post_wm_app_state_updated(self.hwnd.0 as isize, &self.state.state_update_pending)
    }

    /// Registers lightweight `WM_INPUT` (`RIDEV_INPUTSINK`) relative mouse motion tracking via
    /// the process-wide singleton [`crate::raw_mouse_hub`] so multiple subsystems never compete
    /// for `(0x01, 0x02)` registration. Safe no-op if OS registration declines.
    pub fn enable_raw_mouse_input(&self) -> bool {
        if self.state.raw_input_registered.load(Ordering::Acquire) {
            return true;
        }
        if unsafe { !IsWindow(Some(self.hwnd)).as_bool() } {
            return false;
        }
        let ok = crate::raw_mouse_hub::ensure_raw_mouse_hub_started();
        if ok {
            self.state
                .raw_input_registered
                .store(true, Ordering::Release);
        }
        ok
    }

    /// Returns a lock-free atomic handle accumulating positive downward relative mouse deltas
    /// (`lLastY > 0`) for cross-monitor Dock push acceleration.
    pub fn raw_mouse_dy_handle(&self) -> Arc<AtomicI32> {
        crate::raw_mouse_hub::raw_mouse_dy_handle()
    }

    /// Returns a lock-free atomic handle tracking whether the latest `WM_INPUT` pointer packet
    /// carried `MOUSE_MOVE_ABSOLUTE` (e.g. RDP, tablet, or touchscreen absolute pointing).
    pub fn raw_mouse_is_absolute_handle(&self) -> Arc<AtomicBool> {
        crate::raw_mouse_hub::raw_mouse_is_absolute_handle()
    }

    /// Explicitly acquires Win32 mouse capture (`SetCapture`) for the bound HWND during an active
    /// press-drag-release gesture.
    pub fn begin_drag_capture(&self) -> Result<()> {
        if unsafe { !IsWindow(Some(self.hwnd)).as_bool() } {
            return Err(CompositorError::InvalidHwnd(self.hwnd.0 as isize));
        }
        unsafe {
            let _ = SetCapture(self.hwnd);
        }
        self.state.drag_capturing.store(true, Ordering::Release);
        Ok(())
    }

    /// Releases Win32 mouse capture (`ReleaseCapture`) if currently held by this subclass.
    pub fn end_drag_capture(&self) {
        if self.state.drag_capturing.swap(false, Ordering::AcqRel) {
            unsafe {
                let _ = ReleaseCapture();
            }
        }
    }

    /// Returns `true` while press-drag-release mouse capture is active.
    pub fn is_drag_capturing(&self) -> bool {
        self.state.drag_capturing.load(Ordering::Acquire)
    }

    /// Returns `true` if this surface permits Win32 click activation (`Spotlight` / `AppsLauncher`),
    /// or `false` when `WM_MOUSEACTIVATE` unconditionally returns `MA_NOACTIVATE` (`MenuBar` /
    /// `PopoverWindow`).
    #[inline]
    pub fn allows_activate(&self) -> bool {
        self.state.allow_activate
    }

    /// Returns the raw `HWND` value as `isize`.
    pub fn hwnd(&self) -> isize {
        self.hwnd.0 as isize
    }
}

impl Drop for MenuSurfaceSubclass {
    fn drop(&mut self) {
        self.state.clear_hooks();
        if self.state.detached.load(Ordering::Acquire) {
            return;
        }
        let cur_tid = unsafe { GetCurrentThreadId() };
        let on_owner = cur_tid == self.owner_tid;
        if on_owner && self.state.drag_capturing.swap(false, Ordering::AcqRel) {
            unsafe {
                let _ = ReleaseCapture();
            }
        }
        let alive = unsafe { IsWindow(Some(self.hwnd)).as_bool() };
        if alive && !on_owner {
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
                    Some(menu_surface_subclass_proc),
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

pub(super) fn decode_setting_change_area(lparam: LPARAM) -> Option<String> {
    if lparam.0 == 0 {
        return None;
    }
    const MAX_AREA_CHARS: usize = 256;
    // SAFETY: Win32 `WM_SETTINGCHANGE` `lParam`, when non-null, points to a NUL-terminated
    // UTF-16 string in the current process address space.
    unsafe { decode_utf16_ptr_bounded(lparam.0 as *const u16, MAX_AREA_CHARS) }
}

unsafe extern "system" fn menu_surface_subclass_proc(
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
                Arc::from_raw(dw_ref_data as *const MenuSurfaceState)
            });
            Arc::clone(&borrowed)
        });
        let detach_msg = subclass_detach_msg();
        if detach_msg != 0 && umsg == detach_msg && wparam.0 == uid_subclass {
            if let Some(ref st) = _keepalive
                && st.drag_capturing.swap(false, Ordering::AcqRel)
            {
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
            unsafe {
                let _ = RemoveWindowSubclass(hwnd, Some(menu_surface_subclass_proc), uid_subclass);
            }
            if dw_ref_data != 0 {
                let state_ptr = dw_ref_data as *const MenuSurfaceState;
                if !unsafe { (*state_ptr).detached.swap(true, Ordering::AcqRel) } {
                    unsafe {
                        drop(Arc::from_raw(state_ptr));
                    }
                }
            }
            return LRESULT(0);
        }
        unsafe {
            menu_surface_subclass_proc_inner(hwnd, umsg, wparam, lparam, uid_subclass, dw_ref_data)
        }
    }))
    .unwrap_or(LRESULT(0))
}

unsafe fn menu_surface_subclass_proc_inner(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    uid_subclass: usize,
    dw_ref_data: usize,
) -> LRESULT {
    use super::menu_surface_handlers as h;
    match umsg {
        WM_MOUSEACTIVATE => h::handle_mouse_activate(hwnd, umsg, wparam, lparam, dw_ref_data),
        WM_NCHITTEST => h::handle_nchittest(hwnd, lparam, dw_ref_data),
        WM_MOUSEMOVE => h::handle_mousemove(hwnd, umsg, wparam, lparam, dw_ref_data),
        WM_MOUSELEAVE_MSG => h::handle_mouseleave(hwnd, umsg, wparam, lparam, dw_ref_data),
        WM_APP_STATE_UPDATED => h::handle_app_state_updated(dw_ref_data),
        WM_INPUT_MSG => h::handle_raw_input(hwnd, umsg, wparam, lparam, dw_ref_data),
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
            h::handle_button_down(hwnd, umsg, wparam, lparam, dw_ref_data)
        }
        WM_LBUTTONUP | WM_RBUTTONUP => h::handle_button_up(hwnd, umsg, wparam, lparam, dw_ref_data),
        WM_CAPTURECHANGED | WM_CANCELMODE => {
            if umsg == WM_CAPTURECHANGED && lparam.0 == hwnd.0 as isize {
                return unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) };
            }
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
                if state.drag_capturing.swap(false, Ordering::AcqRel) {
                    state.emit(MenuSurfaceEvent::CaptureChanged);
                }
            }
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        WM_MOUSEWHEEL => h::handle_mousewheel(hwnd, umsg, wparam, lparam, dw_ref_data),
        WM_SYSKEYDOWN | WM_SYSKEYUP | WM_KEYDOWN | WM_KEYUP => {
            h::handle_key(hwnd, umsg, wparam, lparam, dw_ref_data)
        }
        WM_SETTINGCHANGE => h::handle_setting_change(hwnd, umsg, wparam, lparam, dw_ref_data),
        WM_PAINT => h::handle_paint(hwnd, umsg, wparam, lparam, dw_ref_data),
        WM_WINDOWPOSCHANGED => h::handle_windowposchanged(hwnd, umsg, wparam, lparam, dw_ref_data),
        WM_SIZE => h::handle_size(hwnd, umsg, wparam, lparam, dw_ref_data),
        WM_MOVE => h::handle_move(hwnd, umsg, wparam, lparam, dw_ref_data),
        WM_DPICHANGED => h::handle_dpichanged(hwnd, umsg, wparam, lparam, dw_ref_data),
        WM_DISPLAYCHANGE => h::handle_displaychange(hwnd, umsg, wparam, lparam, dw_ref_data),
        WM_NCDESTROY => {
            unsafe {
                let _ = RemoveWindowSubclass(hwnd, Some(menu_surface_subclass_proc), uid_subclass);
            }
            if dw_ref_data != 0 {
                let state_ptr = dw_ref_data as *const MenuSurfaceState;
                unsafe {
                    (*state_ptr).clear_hooks();
                }
                let already_detached = unsafe { (*state_ptr).detached.swap(true, Ordering::AcqRel) };
                if !already_detached {
                    unsafe {
                        drop(Arc::from_raw(state_ptr));
                    }
                }
            }
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        _ => unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) },
    }
}

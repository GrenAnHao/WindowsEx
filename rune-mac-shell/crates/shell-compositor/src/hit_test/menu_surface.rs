use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, RwLock, TryLockError};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_LMENU, VK_MENU,
    VK_RMENU,
};
use windows::Win32::UI::Input::{
    GetRawInputData, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RID_INPUT,
    RIDEV_INPUTSINK, RIM_TYPEMOUSE, RegisterRawInputDevices,
};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DBLCLKS, GCL_STYLE, GetClassLongPtrW, GetClientRect, HTCLIENT, HTTRANSPARENT, IsWindow,
    MA_NOACTIVATE, MSG, PM_REMOVE, PeekMessageW, SPI_GETCLIENTAREAANIMATION, SPI_SETANIMATION,
    SPI_SETCLIENTAREAANIMATION, SPI_SETUIEFFECTS, SPI_SETWORKAREA,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetClassLongPtrW, SystemParametersInfoW, WM_CANCELMODE,
    WM_CAPTURECHANGED, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDBLCLK,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_MOVE, WM_NCDESTROY, WM_NCHITTEST, WM_PAINT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETTINGCHANGE,
    WM_SIZE, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_WINDOWPOSCHANGED,
};

use crate::{CompositorError, Result};

use super::dock_subclass::decode_utf16_ptr_bounded;
use super::geometry::{
    InteractiveHitRegions, PointerModifiers, RectPx, client_to_screen_px, decode_lparam_screen_xy,
    is_alt_key_down, is_vk_down_live, modifiers_from_mouse_wparam, screen_to_client_px,
    validate_and_complete_paint,
};
use super::guards::{
    AtomicOptionalRectPx, MK_LBUTTON_MASK, NEXT_SUBCLASS_ID, PendingDpiReposition, PendingDpiSlot,
    PendingGeometryChange, RAW_MOUSE_MOVE_ABSOLUTE_FLAG, WM_APP_STATE_UPDATED, WM_INPUT_MSG,
    WM_MOUSELEAVE_MSG, decode_wm_dpichanged, decode_wm_windowpos, is_applying_dpi_sync,
    is_repositioning_hwnd, normalize_client_rect_for_hwnd, post_wm_app_state_updated,
};

/// Display or DPI environment change observed by [`MenuSurfaceSubclass`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayChangeKind {
    DpiChanged,
    DisplayChange,
    SettingChangeWorkArea,
}

/// Classification of a `WM_SETTINGCHANGE` broadcast observed by [`MenuSurfaceSubclass`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingChangeKind {
    /// `SPI_SETCLIENTAREAANIMATION` (`0x1043`): Windows animation / Reduce Motion toggle.
    ClientAreaAnimation,
    /// `SPI_SETANIMATION` (`0x0049`): Windows window minimize/maximize animation
    /// (`ANIMATIONINFO.iMinAnimate`).
    WindowAnimation,
    /// `SPI_SETWORKAREA` (`0x002F`): monitor work-area change.
    WorkArea,
    /// Any other `SPI_*` action or `0` (string-keyed area broadcast).
    Other(u32),
}

/// System-wide setting change payload forwarded from `WM_SETTINGCHANGE`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingChangeEvent {
    pub action: u32,
    pub area: Option<String>,
    pub kind: SettingChangeKind,
}

impl SettingChangeEvent {
    /// Classifies a raw `(wParam, area)` `WM_SETTINGCHANGE` broadcast into a [`SettingChangeEvent`].
    pub fn from_raw(action: u32, area: Option<String>) -> Self {
        let kind = if action == SPI_SETCLIENTAREAANIMATION.0 {
            SettingChangeKind::ClientAreaAnimation
        } else if action == SPI_SETANIMATION.0 {
            SettingChangeKind::WindowAnimation
        } else if action == SPI_SETWORKAREA.0 {
            SettingChangeKind::WorkArea
        } else {
            SettingChangeKind::Other(action)
        };
        Self { action, area, kind }
    }

    /// Returns `true` if this `WM_SETTINGCHANGE` may alter Windows window/client-area animation
    /// preferences (`SPI_SETCLIENTAREAANIMATION` `0x1043`, `SPI_SETANIMATION` `0x0049`,
    /// `SPI_SETUIEFFECTS` `0x103F`, `"WindowMetrics"`, `"VisualEffects"`, `"Accessibility"`,
    /// `"Policy"`, or a generic `wParam == 0` broadcast with null/empty `lParam` area).
    ///
    /// Upper layers use this predicate to refresh `are_window_animations_disabled()` strictly on
    /// `WM_SETTINGCHANGE` events with zero polling.
    pub fn affects_window_animations(&self) -> bool {
        if matches!(
            self.kind,
            SettingChangeKind::ClientAreaAnimation | SettingChangeKind::WindowAnimation
        ) || self.action == SPI_SETCLIENTAREAANIMATION.0
            || self.action == SPI_SETANIMATION.0
            || self.action == SPI_SETUIEFFECTS.0
        {
            return true;
        }
        // Generic `WM_SETTINGCHANGE(wParam = 0, lParam = NULL / "")` broadcast signals a broad
        // system-settings refresh where callers should re-query animation parameters.
        if self.action == 0 && self.area.as_deref().is_none_or(str::is_empty) {
            return true;
        }
        matches!(
            self.area.as_deref().map(str::to_ascii_lowercase).as_deref(),
            Some("windowmetrics" | "visualeffects" | "accessibility" | "policy")
        )
    }

    /// Returns `true` if this `WM_SETTINGCHANGE` may alter Windows animation / Reduce Motion state.
    ///
    /// Backward-compatible predicate delegating to [`Self::affects_window_animations`], so
    /// existing listeners also receive `SPI_SETANIMATION` (`0x0049`), `"WindowMetrics"`, and
    /// generic `wParam == 0` broadcasts without polling.
    pub fn affects_reduce_motion(&self) -> bool {
        self.affects_window_animations()
    }

    /// Returns `true` if this `WM_SETTINGCHANGE` may alter Windows Transparency Effects or High
    /// Contrast (`Reduce Transparency`).
    pub fn affects_reduce_transparency(&self) -> bool {
        // `SPI_SETHIGHCONTRAST` (`0x0043`).
        if self.action == 0x0043 {
            return true;
        }
        matches!(
            self.area.as_deref().map(str::to_ascii_lowercase).as_deref(),
            Some(
                "immersivecolorset"
                    | "visualeffects"
                    | "accessibility"
                    | "policy"
                    | "personalize"
            )
        )
    }
}

/// Queries Windows `SPI_GETCLIENTAREAANIMATION` (`true` = animations enabled, `false` = Reduce Motion).
pub fn is_client_area_animation_enabled() -> bool {
    let mut enabled: i32 = 1;
    // SAFETY: `SystemParametersInfoW` writes a `BOOL` (`i32`) into `enabled`.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut enabled).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    if ok.is_ok() { enabled != 0 } else { true }
}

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
    allow_activate: bool,
    on_mouse_down: RwLock<Option<MouseDownHook>>,
    on_display_change: RwLock<Option<DisplayChangeHook>>,
    on_event: RwLock<Option<MenuSurfaceEventHook>>,
    capture_on_left_down: AtomicBool,
    capture_regions: RwLock<Option<InteractiveHitRegions>>,
    interactive_client_rect: AtomicOptionalRectPx,
    extra_interactive_client_rects: RwLock<Vec<RectPx>>,
    menubar_full_client_hit_test: AtomicBool,
    drag_capturing: AtomicBool,
    last_alt_down: AtomicBool,
    tracking_mouse_leave: AtomicBool,
    state_update_pending: AtomicBool,
    is_repositioning_hwnd: Arc<AtomicBool>,
    paint_suppressed: AtomicBool,
    pending_dpi: Arc<PendingDpiSlot>,
    raw_mouse_dy_px: Arc<AtomicI32>,
    raw_mouse_is_absolute: Arc<AtomicBool>,
    raw_input_registered: AtomicBool,
    detached: AtomicBool,
}

impl MenuSurfaceState {
    fn emit(&self, event: MenuSurfaceEvent) {
        let cb = self
            .on_event
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if let Some(cb) = cb {
            cb(event);
        }
    }

    fn try_emit_display_change(&self, kind: DisplayChangeKind) {
        let cb = match self.on_display_change.try_read() {
            Ok(guard) => guard.clone(),
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner().clone(),
            Err(TryLockError::WouldBlock) => None,
        };
        if let Some(cb) = cb {
            cb(kind);
        }
    }

    fn has_event_hook(&self) -> bool {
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

    /// Registers lightweight `WM_INPUT` (`RIDEV_INPUTSINK`) relative mouse motion tracking on
    /// this HWND so the background Dock migration controller can observe downward push effort at
    /// exposed bottom monitor edges. Safe no-op if OS registration declines.
    pub fn enable_raw_mouse_input(&self) -> bool {
        if self.state.raw_input_registered.load(Ordering::Acquire) {
            return true;
        }
        if unsafe { !IsWindow(Some(self.hwnd)).as_bool() } {
            return false;
        }
        let dev = RAWINPUTDEVICE {
            usUsagePage: 0x01,
            usUsage: 0x02,
            dwFlags: RIDEV_INPUTSINK,
            hwndTarget: self.hwnd,
        };
        let ok = unsafe {
            RegisterRawInputDevices(&[dev], size_of::<RAWINPUTDEVICE>() as u32).is_ok()
        };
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
        Arc::clone(&self.state.raw_mouse_dy_px)
    }

    /// Returns a lock-free atomic handle tracking whether the latest `WM_INPUT` pointer packet
    /// carried `MOUSE_MOVE_ABSOLUTE` (e.g. RDP, tablet, or touchscreen absolute pointing).
    pub fn raw_mouse_is_absolute_handle(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.state.raw_mouse_is_absolute)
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
        if self.state.drag_capturing.swap(false, Ordering::AcqRel) {
            unsafe {
                let _ = ReleaseCapture();
            }
        }
        let removed = unsafe {
            if IsWindow(Some(self.hwnd)).as_bool() {
                RemoveWindowSubclass(
                    self.hwnd,
                    Some(menu_surface_subclass_proc),
                    self.subclass_id,
                )
                .as_bool()
            } else {
                true
            }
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

#[allow(clippy::too_many_lines)]
unsafe extern "system" fn menu_surface_subclass_proc(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    uid_subclass: usize,
    dw_ref_data: usize,
) -> LRESULT {
    match umsg {
        WM_MOUSEACTIVATE => {
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
                if !state.allow_activate {
                    return LRESULT(MA_NOACTIVATE as isize);
                }
            }
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        WM_NCHITTEST => {
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
                if state.paint_suppressed.load(Ordering::Acquire) {
                    return LRESULT(HTTRANSPARENT as isize);
                }
                let (sx, sy) = decode_lparam_screen_xy(lparam.0);
                let mut pt = POINT { x: sx, y: sy };
                let mapped = unsafe { ScreenToClient(hwnd, &mut pt).as_bool() };
                let mut client_rc = RECT::default();
                let (client_w, client_h) = if unsafe { GetClientRect(hwnd, &mut client_rc).is_ok() }
                {
                    (
                        (client_rc.right - client_rc.left).max(0),
                        (client_rc.bottom - client_rc.top).max(0),
                    )
                } else {
                    (0, 0)
                };

                if state.menubar_full_client_hit_test.load(Ordering::Acquire) {
                    if mapped
                        && client_w > 0
                        && client_h > 0
                        && pt.x >= 0
                        && pt.x < client_w
                        && pt.y >= 0
                        && pt.y < client_h
                    {
                        return LRESULT(HTCLIENT as isize);
                    }
                    return LRESULT(HTTRANSPARENT as isize);
                }

                if let Some(rect) = state.interactive_client_rect.load() {
                    if !mapped {
                        return LRESULT(HTTRANSPARENT as isize);
                    }
                    let has_extra = state
                        .extra_interactive_client_rects
                        .try_read()
                        .is_ok_and(|extra| !extra.is_empty());
                    // Origin-anchored MenuBar bar rects (`left == 0 && top == 0`, unlike inset
                    // shadow-margin Popover/Spotlight cards where `left > 0 || top > 0`) union
                    // with live `GetClientRect` so a temporarily stale or un-synced width/height
                    // never causes click-through inside `(0 <= cx < client_w && 0 <= cy < client_h)`.
                    let effective = if !has_extra
                        && rect.left == 0
                        && rect.top == 0
                        && client_w > 0
                        && client_h > 0
                    {
                        RectPx::new(0, 0, rect.right.max(client_w), rect.bottom.max(client_h))
                    } else {
                        rect
                    };
                    if effective.contains(pt.x, pt.y) {
                        return LRESULT(HTCLIENT as isize);
                    }
                    if let Ok(extra) = state.extra_interactive_client_rects.try_read()
                        && extra.iter().any(|r| r.contains(pt.x, pt.y))
                    {
                        return LRESULT(HTCLIENT as isize);
                    }
                    return LRESULT(HTTRANSPARENT as isize);
                }
            }
            LRESULT(HTCLIENT as isize)
        }
        WM_MOUSEMOVE => {
            let mut latest_wparam = wparam;
            let mut latest_lparam = lparam;
            let mut peeked = MSG::default();
            while unsafe {
                PeekMessageW(&mut peeked, Some(hwnd), WM_MOUSEMOVE, WM_MOUSEMOVE, PM_REMOVE)
                    .as_bool()
            } {
                latest_wparam = peeked.wParam;
                latest_lparam = peeked.lParam;
            }
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
                if !state.tracking_mouse_leave.swap(true, Ordering::AcqRel) {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    if unsafe { TrackMouseEvent(&mut tme) }.is_err() {
                        state.tracking_mouse_leave.store(false, Ordering::Release);
                    }
                }
                if state.has_event_hook() {
                    let (cx, cy) = decode_lparam_screen_xy(latest_lparam.0);
                    let (sx, sy) = client_to_screen_px(hwnd, cx, cy);
                    let modifiers = modifiers_from_mouse_wparam(latest_wparam.0);
                    let left_button_down = (latest_wparam.0 & MK_LBUTTON_MASK) != 0;
                    if !left_button_down && state.drag_capturing.swap(false, Ordering::AcqRel) {
                        unsafe {
                            let _ = ReleaseCapture();
                        }
                    }
                    state.emit(MenuSurfaceEvent::MouseMove {
                        client_x: cx,
                        client_y: cy,
                        screen_x: sx,
                        screen_y: sy,
                        modifiers,
                        left_button_down,
                    });
                }
            }
            unsafe { DefSubclassProc(hwnd, umsg, latest_wparam, latest_lparam) }
        }
        WM_MOUSELEAVE_MSG => {
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
                state.tracking_mouse_leave.store(false, Ordering::Release);
                state.emit(MenuSurfaceEvent::MouseLeave);
            }
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        WM_APP_STATE_UPDATED => {
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
                state.state_update_pending.store(false, Ordering::Release);
                state.emit(MenuSurfaceEvent::StateUpdated);
            }
            LRESULT(0)
        }
        WM_INPUT_MSG => {
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
                if state.raw_input_registered.load(Ordering::Acquire) {
                    let mut raw = RAWINPUT::default();
                    let mut size = size_of::<RAWINPUT>() as u32;
                    let header_size = size_of::<RAWINPUTHEADER>() as u32;
                    let bytes = unsafe {
                        GetRawInputData(
                            HRAWINPUT(lparam.0 as *mut _),
                            RID_INPUT,
                            Some((&mut raw as *mut RAWINPUT).cast()),
                            &mut size,
                            header_size,
                        )
                    };
                    if bytes != u32::MAX && raw.header.dwType == RIM_TYPEMOUSE.0 {
                        // SAFETY: `header.dwType == RIM_TYPEMOUSE` guarantees the `mouse` union field is active.
                        let mouse = unsafe { raw.data.mouse };
                        let is_abs = (mouse.usFlags.0 & RAW_MOUSE_MOVE_ABSOLUTE_FLAG) != 0;
                        state
                            .raw_mouse_is_absolute
                            .store(is_abs, Ordering::Release);
                        if !is_abs && mouse.lLastY > 0 {
                            state
                                .raw_mouse_dy_px
                                .fetch_add(mouse.lLastY, Ordering::Relaxed);
                        }
                    }
                }
            }
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
                let (cx, cy) = decode_lparam_screen_xy(lparam.0);
                let mouse_cb = state
                    .on_mouse_down
                    .read()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .clone();
                if let Some(cb) = mouse_cb {
                    cb(umsg, cx, cy);
                }
                if (umsg == WM_LBUTTONDOWN || umsg == WM_LBUTTONDBLCLK)
                    && state.capture_on_left_down.load(Ordering::Acquire)
                {
                    let should_capture = {
                        let guard = state
                            .capture_regions
                            .read()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        match guard.as_ref() {
                            Some(regions) => regions.contains_point(cx, cy),
                            None => true,
                        }
                    };
                    if should_capture {
                        unsafe {
                            let _ = SetCapture(hwnd);
                        }
                        state.drag_capturing.store(true, Ordering::Release);
                    }
                }
                if state.has_event_hook() {
                    let (sx, sy) = client_to_screen_px(hwnd, cx, cy);
                    let modifiers = modifiers_from_mouse_wparam(wparam.0);
                    state.emit(MenuSurfaceEvent::MouseDown {
                        msg: umsg,
                        client_x: cx,
                        client_y: cy,
                        screen_x: sx,
                        screen_y: sy,
                        modifiers,
                    });
                }
            }
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        WM_LBUTTONUP | WM_RBUTTONUP => {
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
                if umsg == WM_LBUTTONUP && state.drag_capturing.swap(false, Ordering::AcqRel) {
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                }
                if state.has_event_hook() {
                    let (cx, cy) = decode_lparam_screen_xy(lparam.0);
                    let (sx, sy) = client_to_screen_px(hwnd, cx, cy);
                    let modifiers = modifiers_from_mouse_wparam(wparam.0);
                    state.emit(MenuSurfaceEvent::MouseUp {
                        msg: umsg,
                        client_x: cx,
                        client_y: cy,
                        screen_x: sx,
                        screen_y: sy,
                        modifiers,
                    });
                }
            }
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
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
        WM_MOUSEWHEEL => {
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
                if state.has_event_hook() {
                    let delta = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16;
                    let (sx, sy) = decode_lparam_screen_xy(lparam.0);
                    let (cx, cy) = screen_to_client_px(hwnd, sx, sy);
                    let modifiers = modifiers_from_mouse_wparam(wparam.0 & 0xFFFF);
                    state.emit(MenuSurfaceEvent::MouseWheel {
                        delta,
                        client_x: cx,
                        client_y: cy,
                        screen_x: sx,
                        screen_y: sy,
                        modifiers,
                    });
                }
            }
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        WM_SYSKEYDOWN | WM_SYSKEYUP | WM_KEYDOWN | WM_KEYUP => {
            if dw_ref_data != 0 {
                let vk = wparam.0 as u16;
                if vk == VK_MENU.0 || vk == VK_LMENU.0 || vk == VK_RMENU.0 {
                    let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
                    let alt_down = if umsg == WM_KEYDOWN || umsg == WM_SYSKEYDOWN {
                        true
                    } else if vk == VK_LMENU.0 {
                        is_vk_down_live(VK_RMENU)
                    } else if vk == VK_RMENU.0 {
                        is_vk_down_live(VK_LMENU)
                    } else {
                        false
                    };
                    let prev = state.last_alt_down.swap(alt_down, Ordering::AcqRel);
                    if prev != alt_down {
                        state.emit(MenuSurfaceEvent::AltKeyChanged { alt_down });
                    }
                }
            }
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        WM_SETTINGCHANGE => {
            let r = unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) };
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
                if state.has_event_hook() {
                    let action = wparam.0 as u32;
                    let area = decode_setting_change_area(lparam);
                    state.emit(MenuSurfaceEvent::SettingChange(
                        SettingChangeEvent::from_raw(action, area),
                    ));
                }
            }
            r
        }
        WM_PAINT => {
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
                let repositioning = is_repositioning_hwnd(hwnd.0 as isize)
                    || state.is_repositioning_hwnd.load(Ordering::Acquire);
                if repositioning || state.paint_suppressed.load(Ordering::Acquire) {
                    validate_and_complete_paint(hwnd);
                    return LRESULT(0);
                }
            }
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        WM_WINDOWPOSCHANGED => {
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
                let repositioning = is_repositioning_hwnd(hwnd.0 as isize)
                    || state.is_repositioning_hwnd.load(Ordering::Acquire);
                if repositioning {
                    if !is_applying_dpi_sync(hwnd.0 as isize) {
                        let geom = decode_wm_windowpos(lparam);
                        state.pending_dpi.record_geometry_change(geom.pos_px, geom.size_px);
                        let _ =
                            post_wm_app_state_updated(hwnd.0 as isize, &state.state_update_pending);
                    }
                    return LRESULT(0);
                }
            }
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        WM_SIZE => {
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
                let repositioning = is_repositioning_hwnd(hwnd.0 as isize)
                    || state.is_repositioning_hwnd.load(Ordering::Acquire);
                if repositioning {
                    if !is_applying_dpi_sync(hwnd.0 as isize) {
                        let w = (lparam.0 & 0xFFFF) as u16 as i32;
                        let h = ((lparam.0 >> 16) & 0xFFFF) as u16 as i32;
                        state.pending_dpi.record_geometry_change(None, Some((w, h)));
                        let _ =
                            post_wm_app_state_updated(hwnd.0 as isize, &state.state_update_pending);
                    }
                    return LRESULT(0);
                }
            }
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        WM_MOVE => {
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
                let repositioning = is_repositioning_hwnd(hwnd.0 as isize)
                    || state.is_repositioning_hwnd.load(Ordering::Acquire);
                if repositioning {
                    if !is_applying_dpi_sync(hwnd.0 as isize) {
                        let (x, y) = decode_lparam_screen_xy(lparam.0);
                        state.pending_dpi.record_geometry_change(Some((x, y)), None);
                        let _ =
                            post_wm_app_state_updated(hwnd.0 as isize, &state.state_update_pending);
                    }
                    return LRESULT(0);
                }
            }
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        WM_DPICHANGED => {
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
                let pending = decode_wm_dpichanged(wparam, lparam);
                let repositioning = is_repositioning_hwnd(hwnd.0 as isize)
                    || state.is_repositioning_hwnd.load(Ordering::Acquire);
                if repositioning {
                    state.pending_dpi.record_dpi_change(pending);
                    let _ = post_wm_app_state_updated(hwnd.0 as isize, &state.state_update_pending);
                    return LRESULT(0);
                }
                if is_applying_dpi_sync(hwnd.0 as isize) {
                    return unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) };
                }
                state.pending_dpi.record_dpi_change(pending);
                let r = unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) };
                state.try_emit_display_change(DisplayChangeKind::DpiChanged);
                return r;
            }
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        WM_DISPLAYCHANGE => {
            let r = unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) };
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
                state.try_emit_display_change(DisplayChangeKind::DisplayChange);
            }
            r
        }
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

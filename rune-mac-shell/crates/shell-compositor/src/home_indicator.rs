//! Lightweight Win32 compositor controller for per-monitor Home Indicator overlay windows.
//!
//! Enforces:
//! - `WS_POPUP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST` (zero focus stealing);
//! - Localized `WM_NCHITTEST` hit-testing via [`ClickThroughSubclass::set_interactive_client_rect`]
//!   so strictly the `168 x 16 DIP` bottom-center strip returns `HTCLIENT` (while margins &
//!   immersion/hidden states return `HTTRANSPARENT`);
//! - `WM_PAINT` validation suppression when hidden (`0 fps`);
//! - Lock-free action preparation so `SetWindowPos` / `ShowWindow` NEVER execute under any mutex.

use crate::Result;
use crate::hit_test::{
    ClickThroughSubclass, DockSurfaceEventHook, InteractiveHitRegions, RectPx,
};
use crate::window_style::{
    configure_home_indicator_window, get_hwnd_dpi_scale, hide_home_indicator_window,
    show_home_indicator_window,
};

/// Win32 surface controller for a single monitor's `180 x 20 DIP` Home Indicator window.
pub struct HomeIndicatorSurfaceController {
    hwnd: isize,
    dpi_scale: f32,
    hit_regions: InteractiveHitRegions,
    click_through: ClickThroughSubclass,
    visible: bool,
    last_rect_px: Option<RectPx>,
}

/// Win32 show/hide action prepared inside `HomeIndicatorSurfaceController` and executed **outside**
/// all locks via [`HomeIndicatorSurfaceAction::apply_unlocked`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HomeIndicatorSurfaceAction {
    None,
    Show { hwnd: isize, rect: RectPx },
    Hide { hwnd: isize },
}

impl HomeIndicatorSurfaceAction {
    /// Applies the Win32 `SetWindowPos` / `ShowWindow` operation cleanly with zero locks held.
    pub fn apply_unlocked(self) -> Result<()> {
        match self {
            Self::None => Ok(()),
            Self::Show { hwnd, rect } => show_home_indicator_window(hwnd, rect),
            Self::Hide { hwnd } => hide_home_indicator_window(hwnd),
        }
    }
}

impl HomeIndicatorSurfaceController {
    /// Configures styles, installs zero-polling `ClickThroughSubclass`, and starts hidden (`0 fps`).
    pub fn attach(hwnd: isize, on_event: Option<DockSurfaceEventHook>) -> Result<Self> {
        configure_home_indicator_window(hwnd)?;
        let dpi_scale = get_hwnd_dpi_scale(hwnd).max(0.5);
        let hit_regions = InteractiveHitRegions::new();
        hit_regions.set_click_through_all(true);

        let click_through =
            ClickThroughSubclass::install_with_events(hwnd, hit_regions.clone(), false, on_event)?;
        click_through.set_long_press_enabled(false);
        click_through.set_paint_suppressed(true);
        click_through.set_interactive_client_rect(None);
        let _ = hide_home_indicator_window(hwnd);

        Ok(Self {
            hwnd,
            dpi_scale,
            hit_regions,
            click_through,
            visible: false,
            last_rect_px: None,
        })
    }

    /// Updates local client `HTCLIENT` rect (`Some(...)`) or releases all hit-testing (`None`).
    #[inline]
    pub fn set_interactive_client_rect(&self, rect: Option<RectPx>) {
        self.click_through.set_interactive_client_rect(rect);
    }

    /// Returns the currently active interactive client hit rect, if any.
    #[inline]
    pub fn interactive_client_rect(&self) -> Option<RectPx> {
        self.click_through.interactive_client_rect()
    }

    /// Prepares visibility, hit-testing, and `WM_PAINT` state to show the Home Indicator at
    /// `window_rect_px` and returns a [`HomeIndicatorSurfaceAction`] to run **after dropping locks**.
    pub fn prepare_show_action(
        &mut self,
        window_rect_px: RectPx,
        interactive_client_rect: Option<RectPx>,
        dpi_scale: f32,
    ) -> HomeIndicatorSurfaceAction {
        if dpi_scale.is_finite() && dpi_scale >= 0.5 {
            self.dpi_scale = dpi_scale;
            self.click_through.set_cached_dpi_scale(dpi_scale);
        }
        self.click_through.set_paint_suppressed(false);
        self.click_through
            .set_interactive_client_rect(interactive_client_rect);

        let need_swp = !self.visible || self.last_rect_px != Some(window_rect_px);
        self.visible = true;
        self.last_rect_px = Some(window_rect_px);
        if need_swp {
            HomeIndicatorSurfaceAction::Show {
                hwnd: self.hwnd,
                rect: window_rect_px,
            }
        } else {
            HomeIndicatorSurfaceAction::None
        }
    }

    /// Prepares hit-test release (`HTTRANSPARENT`) while keeping the window briefly shown (e.g.
    /// during the `90 ms` wake morph or `140 ms` immersive fadeout).
    pub fn prepare_release_hit_keep_visible(&self) {
        self.click_through.set_interactive_client_rect(None);
    }

    /// Prepares full hidden state (`HTTRANSPARENT` + `WM_PAINT` suppressed) and returns
    /// [`HomeIndicatorSurfaceAction::Hide`] if currently visible, to execute **after dropping locks**.
    pub fn prepare_hide_action(&mut self) -> HomeIndicatorSurfaceAction {
        self.click_through.set_interactive_client_rect(None);
        self.click_through.set_paint_suppressed(true);
        if self.visible {
            self.visible = false;
            self.last_rect_px = None;
            HomeIndicatorSurfaceAction::Hide { hwnd: self.hwnd }
        } else {
            self.last_rect_px = None;
            HomeIndicatorSurfaceAction::None
        }
    }

    /// Coalesces and posts `WM_APP_STATE_UPDATED` to wake the indicator window's Rune loop.
    #[inline]
    pub fn post_state_updated(&self) -> bool {
        self.click_through.post_state_updated()
    }

    #[inline]
    pub fn hwnd(&self) -> isize {
        self.hwnd
    }

    #[inline]
    pub fn dpi_scale(&self) -> f32 {
        self.dpi_scale
    }

    #[inline]
    pub fn is_visible(&self) -> bool {
        self.visible
    }

    #[inline]
    pub fn is_paint_suppressed(&self) -> bool {
        self.click_through.is_paint_suppressed()
    }

    #[inline]
    pub fn hit_regions(&self) -> &InteractiveHitRegions {
        &self.hit_regions
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, GWL_EXSTYLE, GetWindowLongPtrW, HTCLIENT, HTTRANSPARENT,
        IsWindowVisible, MA_NOACTIVATE, SMTO_ABORTIFHUNG, SMTO_NORMAL, SendMessageTimeoutW,
        WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCHITTEST, WM_PAINT, WS_EX_LAYERED, WS_EX_NOACTIVATE,
        WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };
    use windows_core::w;

    fn pack_lparam_xy(x: i32, y: i32) -> LPARAM {
        let lx = (x as i16 as u16) as usize;
        let ly = (y as i16 as u16) as usize;
        LPARAM((lx | (ly << 16)) as isize)
    }

    #[test]
    fn live_home_indicator_hwnd_styles_hit_test_negative_x_noactivate_and_paint_suppress() {
        let hwnd = unsafe {
            let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!("shell-compositor-test-home-indicator"),
                WS_POPUP,
                -1050,
                1060,
                180,
                20,
                None,
                None,
                Some(hinstance.into()),
                None,
            )
            .expect("CreateWindowExW")
        };

        let moves = Arc::new(AtomicUsize::new(0));
        let moves_cb = Arc::clone(&moves);
        let hook = Arc::new(move |ev: crate::DockSurfaceEvent| {
            if matches!(ev, crate::DockSurfaceEvent::PointerMove { .. }) {
                moves_cb.fetch_add(1, Ordering::Relaxed);
            }
        });

        let mut ctrl =
            HomeIndicatorSurfaceController::attach(hwnd.0 as isize, Some(hook)).expect("attach");

        // Starts hidden, paint suppressed, HTTRANSPARENT everywhere.
        assert!(!ctrl.is_visible());
        assert!(ctrl.is_paint_suppressed());
        assert!(ctrl.interactive_client_rect().is_none());
        assert!(unsafe { !IsWindowVisible(hwnd).as_bool() });

        let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 };
        assert_ne!(ex_style & WS_EX_TOPMOST.0, 0, "must have WS_EX_TOPMOST");
        assert_ne!(ex_style & WS_EX_TOOLWINDOW.0, 0, "must have WS_EX_TOOLWINDOW");
        assert_ne!(ex_style & WS_EX_NOACTIVATE.0, 0, "must have WS_EX_NOACTIVATE");
        assert_eq!(ex_style & WS_EX_LAYERED.0, 0, "must NOT set WS_EX_LAYERED");
        assert_eq!(ex_style & WS_EX_TRANSPARENT.0, 0, "must NOT set WS_EX_TRANSPARENT");

        // WM_MOUSEACTIVATE unconditionally returns MA_NOACTIVATE.
        let mut ma_out: usize = 0;
        let sent_ma = unsafe {
            SendMessageTimeoutW(
                hwnd,
                WM_MOUSEACTIVATE,
                WPARAM(0),
                LPARAM(0),
                SMTO_NORMAL | SMTO_ABORTIFHUNG,
                250,
                Some(&mut ma_out),
            )
        };
        assert_ne!(sent_ma.0, 0);
        assert_eq!(ma_out as isize, MA_NOACTIVATE as isize);

        // Hidden WM_PAINT validates and short-circuits cleanly (`0` infinite paint loop).
        let mut paint_out: usize = 123;
        let sent_paint = unsafe {
            SendMessageTimeoutW(
                hwnd,
                WM_PAINT,
                WPARAM(0),
                LPARAM(0),
                SMTO_NORMAL | SMTO_ABORTIFHUNG,
                250,
                Some(&mut paint_out),
            )
        };
        assert_ne!(sent_paint.0, 0);
        assert_eq!(paint_out, 0);

        // Show on negative-X left monitor `[-1050, 1060, -870, 1080]` with `168x16` trigger `[6, 4, 174, 20]`.
        let win_rect = RectPx::new(-1050, 1060, -870, 1080);
        let hit_client = RectPx::new(6, 4, 174, 20);
        let action = ctrl.prepare_show_action(win_rect, Some(hit_client), 1.0);
        assert!(matches!(action, HomeIndicatorSurfaceAction::Show { .. }));
        action.apply_unlocked().expect("show unlocked");
        assert!(ctrl.is_visible());
        assert!(!ctrl.is_paint_suppressed());
        assert_eq!(ctrl.interactive_client_rect(), Some(hit_client));
        assert!(unsafe { IsWindowVisible(hwnd).as_bool() });

        let query_hit = |sx: i32, sy: i32| -> isize {
            let mut out: usize = 0;
            let sent = unsafe {
                SendMessageTimeoutW(
                    hwnd,
                    WM_NCHITTEST,
                    WPARAM(0),
                    pack_lparam_xy(sx, sy),
                    SMTO_NORMAL | SMTO_ABORTIFHUNG,
                    250,
                    Some(&mut out),
                )
            };
            assert_ne!(sent.0, 0);
            out as isize
        };

        // Inside `168x16` strip on negative-X monitor -> HTCLIENT!
        assert_eq!(query_hit(-960, 1072), HTCLIENT as isize);
        // Outside left/top margin inside 180x20 -> HTTRANSPARENT!
        assert_eq!(query_hit(-1048, 1072), HTTRANSPARENT as isize);
        assert_eq!(query_hit(-960, 1061), HTTRANSPARENT as isize);

        // Pure WM_MOUSEMOVE immediately invokes PointerMove hook with 0 polling!
        let sent_mm = unsafe {
            SendMessageTimeoutW(
                hwnd,
                WM_MOUSEMOVE,
                WPARAM(0),
                pack_lparam_xy(90, 12),
                SMTO_NORMAL | SMTO_ABORTIFHUNG,
                250,
                None,
            )
        };
        assert_ne!(sent_mm.0, 0);
        assert_eq!(moves.load(Ordering::Relaxed), 1);

        // Release hit rect (`set_interactive_client_rect(None)`) -> all HTTRANSPARENT.
        ctrl.set_interactive_client_rect(None);
        assert!(ctrl.interactive_client_rect().is_none());
        assert_eq!(query_hit(-960, 1072), HTTRANSPARENT as isize);

        // Hide unlocked -> SW_HIDE & paint suppressed again.
        let hide_action = ctrl.prepare_hide_action();
        assert!(matches!(hide_action, HomeIndicatorSurfaceAction::Hide { .. }));
        hide_action.apply_unlocked().expect("hide unlocked");
        assert!(!ctrl.is_visible());
        assert!(ctrl.is_paint_suppressed());
        assert!(unsafe { !IsWindowVisible(hwnd).as_bool() });

        drop(ctrl);
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}

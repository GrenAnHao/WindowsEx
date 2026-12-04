//! Top-level non-activating floating desktop Toast Notification Banner window controller.
//!
//! Pairs with `shell_ui::toast_banner` to host stacked macOS 27 Tier 3 Liquid Glass notification
//! banners on Windows 11:
//! - Window styles: `WS_POPUP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE` (no focus
//!   steal, omitted from Alt+Tab/taskbar, zero `WS_EX_LAYERED` alpha conflicts with DComp).
//! - Cursor-following monitor placement: anchors at the top-right of the monitor currently
//!   containing the mouse cursor via `GetCursorPos` + `MonitorFromPoint`, clearing the top MenuBar
//!   without double-deducting `rcWork` and reserving `POPOVER_SHADOW_MARGIN_DIP` (`36.0 DIP`) so
//!   elevation shadows fade to `Alpha == 0` on the outermost `1px` perimeter.
//! - Precision click-through: routes empty shadow margins and `10 DIP` inter-card gaps to
//!   `HTTRANSPARENT` (`-1`) while keeping live card bodies (and overhanging hover close pills)
//!   interactive (`HTCLIENT`), updating hit regions per frame via [`InteractiveHitRegions`].
//! - Zero-card 0 fps sleep & frame-locked `Reduce Transparency`: automatically hides the window
//!   and clears DirectComposition `HostBackdrop` when 0 cards remain, and synchronizes multi-card
//!   Tier 3 (`blur_sigma = 36.0`) `HostBackdrop` clips strictly inside [`ToastBannerSurfaceController::on_frame_drawn`].

use std::mem::size_of;

use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, ValidateRect,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, HWND_TOPMOST, SW_HIDE, SWP_NOACTIVATE, SWP_NOOWNERZORDER, SWP_SHOWWINDOW,
    SetWindowPos, ShowWindow,
};

use crate::backdrop::{
    BackdropRegion, BackdropStyle, FIGMA_CORNER_SMOOTHING_DEFAULT, HostBackdropController,
};
use crate::hit_test::{
    ClickThroughSubclass, DockSurfaceEventHook, InteractiveHitRegions, PendingDpiReposition,
    PendingGeometryChange, RectPx,
};
use crate::popover::{MonitorBoundsPx, expand_card_rect_with_shadow_margin_px};
use crate::window_style::{get_hwnd_dpi_scale, validate_hwnd};
use crate::{CompositorError, Result};

pub use crate::window_style::configure_toast_banner_window;

/// Default right inset (DIPs) locking toast banners to the cursor monitor's right work-area edge.
pub const TOAST_BANNER_DEFAULT_MARGIN_RIGHT_DIP: f32 = 16.0;
/// Default top clearance (DIPs) below the MenuBar for the topmost toast banner card.
pub const TOAST_BANNER_DEFAULT_TOP_GAP_DIP: f32 = 12.0;
/// Default transparent outer shadow margin (DIPs, matches `POPOVER_SHADOW_MARGIN_DIP = 36.0`).
pub const TOAST_BANNER_DEFAULT_SHADOW_MARGIN_DIP: f32 = 36.0;
/// Default continuous squircle corner radius (DIPs) of each toast banner card (`20.0`).
pub const TOAST_BANNER_DEFAULT_CORNER_RADIUS_DIP: f32 = 20.0;

#[inline]
fn sanitize_dpi_scale(dpi_scale: f32) -> f32 {
    if dpi_scale.is_finite() && dpi_scale >= 0.5 {
        dpi_scale
    } else {
        1.0
    }
}

#[inline]
fn sanitize_non_neg(v: f32) -> f32 {
    if v.is_finite() { v.max(0.0) } else { 0.0 }
}

/// Physical monitor geometry and effective DPI scale resolved via `MonitorFromPoint`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CursorMonitorInfo {
    /// Full physical monitor rectangle (`MONITORINFO::rcMonitor`).
    pub monitor_bounds_px: MonitorBoundsPx,
    /// Usable work-area rectangle (`MONITORINFO::rcWork`) in physical pixels.
    pub work_area_px: MonitorBoundsPx,
    /// Effective display DPI scale factor (`dpi / 96.0`, clamped `>= 0.5`).
    pub dpi_scale: f32,
}

impl Default for CursorMonitorInfo {
    fn default() -> Self {
        let bounds = MonitorBoundsPx::new(0, 0, 1920, 1080);
        Self {
            monitor_bounds_px: bounds,
            work_area_px: bounds,
            dpi_scale: 1.0,
        }
    }
}

/// Queries the monitor containing physical screen point `(x_px, y_px)` via `MonitorFromPoint`
/// (`MONITOR_DEFAULTTOPRIMARY`), returning its full bounds, work area, and effective DPI scale.
pub fn get_monitor_info_for_point_px(pt_px: (i32, i32)) -> CursorMonitorInfo {
    // SAFETY: `MonitorFromPoint` with `MONITOR_DEFAULTTOPRIMARY` returns a valid `HMONITOR` on any
    // desktop with an active display; `MONITORINFO::cbSize` is initialized prior to `GetMonitorInfoW`.
    unsafe {
        let hmonitor = MonitorFromPoint(
            POINT {
                x: pt_px.0,
                y: pt_px.1,
            },
            MONITOR_DEFAULTTOPRIMARY,
        );
        if !hmonitor.is_invalid() {
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(hmonitor, &mut info).as_bool() {
                let rm = info.rcMonitor;
                let rw = info.rcWork;
                if rm.right > rm.left && rm.bottom > rm.top {
                    let mut dpi_x = 96u32;
                    let mut dpi_y = 96u32;
                    let dpi_scale = if GetDpiForMonitor(
                        hmonitor,
                        MDT_EFFECTIVE_DPI,
                        &mut dpi_x,
                        &mut dpi_y,
                    )
                    .is_ok()
                        && dpi_x > 0
                    {
                        (dpi_x as f32 / 96.0).max(0.5)
                    } else {
                        1.0
                    };
                    let monitor_bounds_px = MonitorBoundsPx::new(rm.left, rm.top, rm.right, rm.bottom);
                    let work_area_px = if rw.right > rw.left && rw.bottom > rw.top {
                        MonitorBoundsPx::new(rw.left, rw.top, rw.right, rw.bottom)
                    } else {
                        monitor_bounds_px
                    };
                    return CursorMonitorInfo {
                        monitor_bounds_px,
                        work_area_px,
                        dpi_scale,
                    };
                }
            }
        }
    }
    CursorMonitorInfo::default()
}

/// Queries the monitor currently containing the OS mouse cursor (`GetCursorPos` ->
/// `MonitorFromPoint`), falling back to `(0, 0)` (primary monitor) if `GetCursorPos` fails.
pub fn get_cursor_monitor_info() -> CursorMonitorInfo {
    let mut pt = POINT { x: 0, y: 0 };
    // SAFETY: `GetCursorPos` writes into stack-owned `POINT`.
    let _ = unsafe { GetCursorPos(&mut pt) };
    get_monitor_info_for_point_px((pt.x, pt.y))
}

/// Computed physical-pixel and logical-DIP placement for the floating desktop Toast Banner HWND.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ToastBannerPlacement {
    /// Visible toast card column bounding rectangle in physical screen coordinates (excluding the
    /// surrounding `shadow_margin_dip`).
    pub content_rect_px: RectPx,
    /// Expanded transparent overlay HWND rectangle in physical screen coordinates (including
    /// `shadow_margin_dip` on all four sides).
    pub outer_window_rect_px: RectPx,
    /// Client-relative offset `(x_dip, y_dip)` where visible card `(0, 0)` starts inside the
    /// expanded HWND.
    pub content_offset_dip: (f32, f32),
    /// Expanded HWND logical size `(width_dip, height_dip)`.
    pub outer_window_size_dip: (f32, f32),
    /// Effective DPI scale of the resolved cursor monitor.
    pub dpi_scale: f32,
}

/// Pure placement calculator anchoring a toast banner column of logical size `content_size_dip`
/// to the top-right corner of `monitor`'s work area:
/// - Clears the top MenuBar (`menubar_height_dip`) without double-deducting when `work_area_px.top`
///   already includes MenuBar work-area reservation (`max(work.top, monitor.top + menubar_px)`).
/// - Insets from the right edge by `margin_right_dip` and from the top edge by `top_gap_dip`.
/// - Expands symmetrically by `shadow_margin_dip` (`POPOVER_SHADOW_MARGIN_DIP = 36.0`) on all four
///   sides so outer two-layer shadows stay strictly `Alpha == 0` on the outermost `1px` perimeter.
pub fn compute_toast_banner_placement(
    content_size_dip: (f32, f32),
    menubar_height_dip: f32,
    margin_right_dip: f32,
    top_gap_dip: f32,
    shadow_margin_dip: f32,
    monitor: CursorMonitorInfo,
) -> ToastBannerPlacement {
    let scale = sanitize_dpi_scale(monitor.dpi_scale);
    let content_w_px = (sanitize_non_neg(content_size_dip.0) * scale)
        .round()
        .max(1.0) as i32;
    let content_h_px = (sanitize_non_neg(content_size_dip.1) * scale)
        .round()
        .max(1.0) as i32;
    let menubar_h_px = (sanitize_non_neg(menubar_height_dip) * scale).round() as i32;
    let margin_right_px = (sanitize_non_neg(margin_right_dip) * scale).round() as i32;
    let top_gap_px = (sanitize_non_neg(top_gap_dip) * scale).round() as i32;

    let work = if monitor.work_area_px.is_empty() {
        monitor.monitor_bounds_px
    } else {
        monitor.work_area_px
    };
    let effective_top_px = work.top.max(monitor.monitor_bounds_px.top + menubar_h_px);

    let raw_left = work.right - margin_right_px - content_w_px;
    let max_left = (work.right - content_w_px).max(work.left);
    let content_left = raw_left.clamp(work.left, max_left);

    let raw_top = effective_top_px + top_gap_px;
    let max_top = (work.bottom - content_h_px).max(effective_top_px);
    let content_top = raw_top.clamp(effective_top_px, max_top);

    let content_rect_px = RectPx::new(
        content_left,
        content_top,
        content_left + content_w_px,
        content_top + content_h_px,
    );

    let (outer_window_rect_px, inner_client_px) =
        expand_card_rect_with_shadow_margin_px(content_rect_px, shadow_margin_dip, scale);

    ToastBannerPlacement {
        content_rect_px,
        outer_window_rect_px,
        content_offset_dip: (
            inner_client_px.left as f32 / scale,
            inner_client_px.top as f32 / scale,
        ),
        outer_window_size_dip: (
            outer_window_rect_px.width() as f32 / scale,
            outer_window_rect_px.height() as f32 / scale,
        ),
        dpi_scale: scale,
    }
}

/// Converts window-local client DIP rectangles (`[x, y, w, h]`) emitted by `shell_ui::ToastBannerState`
/// into physical-pixel [`RectPx`] rectangles for `WM_NCHITTEST` [`InteractiveHitRegions`].
pub fn card_dip_rects_to_hit_regions_px(card_rects_dip: &[[f32; 4]], dpi_scale: f32) -> Vec<RectPx> {
    let scale = sanitize_dpi_scale(dpi_scale);
    card_rects_dip
        .iter()
        .map(|&[x, y, w, h]| RectPx::from_dip(x, y, w, h, scale))
        .filter(|r| !r.is_empty())
        .collect()
}

/// Converts window-local visible card DIP rectangles (`[x, y, w, h]`) into `0.5px`-inset
/// [`BackdropRegion`] entries so DirectComposition `HostBackdrop` squircle clips never protrude
/// past Rune's `1px` dual-hairline outer bezel.
pub fn card_dip_rects_to_backdrop_regions(
    card_rects_dip: &[[f32; 4]],
    corner_radius_dip: f32,
    dpi_scale: f32,
) -> Vec<BackdropRegion> {
    let scale = sanitize_dpi_scale(dpi_scale);
    let inset_dip = 0.5 / scale;
    let base_r = sanitize_non_neg(corner_radius_dip);
    card_rects_dip
        .iter()
        .filter_map(|&[x, y, w, h]| {
            if !x.is_finite() || !y.is_finite() || !w.is_finite() || !h.is_finite() {
                return None;
            }
            let iw = (w - 2.0 * inset_dip).max(0.0);
            let ih = (h - 2.0 * inset_dip).max(0.0);
            if iw <= 0.0 || ih <= 0.0 {
                return None;
            }
            Some(BackdropRegion::new(
                x + inset_dip,
                y + inset_dip,
                iw,
                ih,
                (base_r - inset_dip).max(0.0),
            ))
        })
        .collect()
}

/// Shows and positions the non-activating topmost Toast Banner HWND at `outer_window_rect_px`
/// (`SWP_SHOWWINDOW | SWP_NOACTIVATE | SWP_NOOWNERZORDER`).
pub fn show_toast_banner_window(hwnd: isize, outer_window_rect_px: RectPx) -> Result<()> {
    let hwnd_win = validate_hwnd(hwnd)?;
    let w_px = outer_window_rect_px.width();
    let h_px = outer_window_rect_px.height();
    if w_px <= 0 || h_px <= 0 {
        return Ok(());
    }
    crate::window_style::record_set_window_pos(hwnd);
    // SAFETY: `hwnd_win` passed `IsWindow`; `SWP_NOACTIVATE` guarantees zero focus stealing.
    unsafe {
        SetWindowPos(
            hwnd_win,
            Some(HWND_TOPMOST),
            outer_window_rect_px.left,
            outer_window_rect_px.top,
            w_px,
            h_px,
            SWP_SHOWWINDOW | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
        )
        .map_err(|e| {
            CompositorError::win32("SetWindowPos(show_toast_banner_window)", e.to_string())
        })?;
    }
    Ok(())
}

/// Hides the Toast Banner overlay HWND, atomically clears its DirectComposition `HostBackdrop`,
/// and validates its update region so hidden banners cause `0` `WM_PAINT` wakeups.
pub fn hide_toast_banner_window(
    hwnd: isize,
    backdrop: Option<&mut HostBackdropController>,
) -> Result<()> {
    let hwnd_win = validate_hwnd(hwnd)?;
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

/// High-level Win32 compositor controller for the floating desktop Toast Notification Banner HWND.
///
/// Manages:
/// - `WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE` borderless overlay styling,
/// - [`ClickThroughSubclass`] + [`InteractiveHitRegions`] (`HTTRANSPARENT` outside live card rects),
/// - Multi-card Tier 3 DirectComposition [`HostBackdropController`] (`BackdropStyle::notification_banner()`),
/// - Automatic window hiding on zero cards (`0 fps` idle) and frame-locked `on_frame_drawn`
///   `Reduce Transparency` backdrop hiding.
pub struct ToastBannerSurfaceController {
    hwnd: isize,
    dpi_scale: f32,
    hit_regions: InteractiveHitRegions,
    click_through: ClickThroughSubclass,
    backdrop: Option<HostBackdropController>,
    visible: bool,
    last_outer_rect_px: Option<RectPx>,
    reduce_transparency: bool,
}

impl ToastBannerSurfaceController {
    /// Attaches styling, `WM_NCHITTEST` precision click-through, and Tier 3 (`blur_sigma = 36.0`)
    /// `HostBackdropController` to `hwnd`, starting hidden with 0 fps idle wakeups.
    pub fn attach(hwnd: isize) -> Result<Self> {
        Self::attach_with_event_hook(hwnd, None)
    }

    /// Same as [`Self::attach`], installing an optional [`DockSurfaceEventHook`] so `shell-app`
    /// can observe `PointerLeave` (e.g. to call `ToastBannerState::clear_all_hover`) or
    /// `StateUpdated`.
    pub fn attach_with_event_hook(
        hwnd: isize,
        on_event: Option<DockSurfaceEventHook>,
    ) -> Result<Self> {
        configure_toast_banner_window(hwnd)?;
        let dpi_scale = get_hwnd_dpi_scale(hwnd).max(0.5);
        let hit_regions = InteractiveHitRegions::new();
        hit_regions.set_click_through_all(true);

        let click_through =
            ClickThroughSubclass::install_with_events(hwnd, hit_regions.clone(), false, on_event)?;
        click_through.set_long_press_enabled(false);
        click_through.set_paint_suppressed(true);

        let backdrop = match HostBackdropController::attach_with_style(
            hwnd,
            BackdropStyle::notification_banner(),
        ) {
            Ok(mut bd) => {
                let _ = bd.atomic_clear_and_hide();
                Some(bd)
            }
            Err(err) => {
                eprintln!(
                    "[shell-compositor] warning: ToastBanner HostBackdropController attach failed: {err}"
                );
                None
            }
        };

        let _ = hide_toast_banner_window(hwnd, None);

        Ok(Self {
            hwnd,
            dpi_scale,
            hit_regions,
            click_through,
            backdrop,
            visible: false,
            last_outer_rect_px: None,
            reduce_transparency: false,
        })
    }

    /// Updates the interactive `WM_NCHITTEST` `HTCLIENT` card rectangles from window-local DIP
    /// rects. Empty slices switch the entire HWND to `HTTRANSPARENT`.
    pub fn set_interactive_card_rects_dip(&self, card_rects_dip: &[[f32; 4]], dpi_scale: f32) {
        let rects_px = card_dip_rects_to_hit_regions_px(card_rects_dip, dpi_scale);
        self.set_interactive_card_rects_px(&rects_px);
    }

    /// Updates the interactive `WM_NCHITTEST` `HTCLIENT` card rectangles directly in client-local
    /// physical pixels.
    pub fn set_interactive_card_rects_px(&self, rects_px: &[RectPx]) {
        if rects_px.is_empty() {
            self.hit_regions.set_click_through_all(true);
            self.hit_regions.clear();
        } else {
            self.hit_regions.set_regions(rects_px);
            self.hit_regions.set_click_through_all(false);
        }
    }

    /// Releases `WM_PAINT` suppression and shows the newly attached HWND at `placement` while
    /// keeping hit regions click-through (`HTTRANSPARENT`) and `HostBackdrop` hidden.
    ///
    /// Used when a windowless toast banner surface is woken by `submit_banner` before its first
    /// `update(push_with_policy)` drains and emits `on_rects_changed`, so Rune receives `WM_PAINT`
    /// to pump Frame 0 cleanly with zero opaque/blurred flash.
    pub fn prepare_pending_show(&mut self, placement: ToastBannerPlacement) -> Result<()> {
        self.dpi_scale = sanitize_dpi_scale(placement.dpi_scale);
        self.click_through.set_cached_dpi_scale(self.dpi_scale);
        self.hit_regions.set_click_through_all(true);
        self.hit_regions.clear();
        self.click_through.set_paint_suppressed(false);
        if let Some(bd) = self.backdrop.as_mut() {
            let _ = bd.atomic_clear_and_hide();
        }
        show_toast_banner_window(self.hwnd, placement.outer_window_rect_px)?;
        self.last_outer_rect_px = Some(placement.outer_window_rect_px);
        self.visible = true;
        Ok(())
    }

    /// Positions and reveals the Toast Banner window according to `placement` (anchored on the
    /// cursor monitor) and updates its interactive `WM_NCHITTEST` card rectangles.
    ///
    /// When `interactive_card_rects_dip` is empty, automatically hides the window and clears its
    /// backdrop for 0 fps idle behavior.
    ///
    /// Note: To avoid Frame-1/Frame-2 dual-slot desync under DX12, call [`Self::on_frame_drawn`]
    /// from Rune's `App::on_frame_drawn` callback to commit DirectComposition `HostBackdrop`
    /// visibility and per-card squircle clips strictly after `Present`.
    pub fn present_or_hide(
        &mut self,
        placement: ToastBannerPlacement,
        interactive_card_rects_dip: &[[f32; 4]],
        reduce_transparency: bool,
    ) -> Result<()> {
        self.reduce_transparency = reduce_transparency;
        self.dpi_scale = sanitize_dpi_scale(placement.dpi_scale);
        self.click_through.set_cached_dpi_scale(self.dpi_scale);

        if interactive_card_rects_dip.is_empty() {
            return self.hide();
        }

        self.set_interactive_card_rects_dip(interactive_card_rects_dip, self.dpi_scale);
        self.click_through.set_paint_suppressed(false);

        let need_swp = !self.visible || self.last_outer_rect_px != Some(placement.outer_window_rect_px);
        if need_swp {
            show_toast_banner_window(self.hwnd, placement.outer_window_rect_px)?;
            self.last_outer_rect_px = Some(placement.outer_window_rect_px);
            self.visible = true;
        }
        Ok(())
    }

    /// Frame-locked DirectComposition `HostBackdrop` synchronization intended to run inside Rune's
    /// `App::on_frame_drawn` callback (strictly after DX12 `Present`):
    /// - When hidden, empty, or `reduce_transparency == true`: atomically clears and hides every
    ///   `HostBackdrop` visual so solid matte frames and DComp blur removal stay 100% frame-locked.
    /// - Otherwise: updates one continuous Apple squircle (`sm = 0.6`, `0.5px` physical inset)
    ///   Tier 3 (`blur_sigma = 36.0`) `HostBackdrop` visual per visible toast card, keeping the
    ///   `10 DIP` inter-card gaps and `36 DIP` shadow margin completely clear.
    pub fn on_frame_drawn(
        &mut self,
        backdrop_card_rects_dip: &[[f32; 4]],
        corner_radius_dip: f32,
        dpi_scale: f32,
        reduce_transparency: bool,
    ) -> Result<()> {
        self.reduce_transparency = reduce_transparency;
        let scale = sanitize_dpi_scale(dpi_scale);
        self.dpi_scale = scale;

        let Some(bd) = self.backdrop.as_mut() else {
            return Ok(());
        };
        if !self.visible || reduce_transparency || backdrop_card_rects_dip.is_empty() {
            return bd.atomic_clear_and_hide();
        }
        let regions =
            card_dip_rects_to_backdrop_regions(backdrop_card_rects_dip, corner_radius_dip, scale);
        if regions.is_empty() {
            bd.atomic_clear_and_hide()
        } else {
            bd.update_regions_with_smoothing(&regions, scale, FIGMA_CORNER_SMOOTHING_DEFAULT)
        }
    }

    /// Immediately hides the window, clears all `WM_NCHITTEST` hit regions (`HTTRANSPARENT`),
    /// suppresses `WM_PAINT`, and atomically hides `HostBackdrop` (0 fps idle).
    pub fn hide(&mut self) -> Result<()> {
        self.hit_regions.set_click_through_all(true);
        self.hit_regions.clear();
        self.click_through.set_paint_suppressed(true);
        self.visible = false;
        self.last_outer_rect_px = None;
        hide_toast_banner_window(self.hwnd, self.backdrop.as_mut())
    }

    /// Coalesces and posts [`crate::WM_APP_STATE_UPDATED`] to wake the banner UI loop on demand.
    pub fn post_state_updated(&self) -> bool {
        self.click_through.post_state_updated()
    }

    #[inline]
    pub fn hwnd(&self) -> isize {
        self.hwnd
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
    pub fn dpi_scale(&self) -> f32 {
        self.dpi_scale
    }

    #[inline]
    pub fn reduce_transparency(&self) -> bool {
        self.reduce_transparency
    }

    #[inline]
    pub fn hit_regions(&self) -> &InteractiveHitRegions {
        &self.hit_regions
    }

    #[inline]
    pub fn backdrop(&self) -> Option<&HostBackdropController> {
        self.backdrop.as_ref()
    }

    #[inline]
    pub fn backdrop_mut(&mut self) -> Option<&mut HostBackdropController> {
        self.backdrop.as_mut()
    }

    #[inline]
    pub fn take_pending_dpi_change(&self) -> Option<PendingDpiReposition> {
        self.click_through.take_pending_dpi_change()
    }

    #[inline]
    pub fn take_pending_geometry_change(&self) -> Option<PendingGeometryChange> {
        self.click_through.take_pending_geometry_change()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, GWL_EXSTYLE, GetWindowLongPtrW, HTCLIENT, HTTRANSPARENT,
        IsWindowVisible, SMTO_ABORTIFHUNG, SMTO_NORMAL, SendMessageTimeoutW, WM_NCHITTEST,
        WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
        WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };
    use windows_core::w;

    fn pack_lparam_xy(x: i32, y: i32) -> LPARAM {
        let lx = (x as i16 as u16) as usize;
        let ly = (y as i16 as u16) as usize;
        LPARAM((lx | (ly << 16)) as isize)
    }

    #[test]
    fn placement_anchors_top_right_on_cursor_monitor_without_double_menubar_deduction() {
        // Case 1: Primary 150% DPI monitor whose rcWork already deducted MenuBar (28 * 1.5 = 42px).
        let primary_with_work = CursorMonitorInfo {
            monitor_bounds_px: MonitorBoundsPx::new(0, 0, 2560, 1440),
            work_area_px: MonitorBoundsPx::new(0, 42, 2560, 1440),
            dpi_scale: 1.5,
        };
        let p1 = compute_toast_banner_placement(
            (344.0, 164.0),
            28.0,
            TOAST_BANNER_DEFAULT_MARGIN_RIGHT_DIP,
            TOAST_BANNER_DEFAULT_TOP_GAP_DIP,
            TOAST_BANNER_DEFAULT_SHADOW_MARGIN_DIP,
            primary_with_work,
        );
        // Right edge: 2560 - round(16 * 1.5) = 2560 - 24 = 2536; width = round(344 * 1.5) = 516.
        assert_eq!(p1.content_rect_px.right, 2536);
        assert_eq!(p1.content_rect_px.width(), 516);
        // Top edge: max(42, 0 + 42) + round(12 * 1.5) = 42 + 18 = 60 (NO double deduction!).
        assert_eq!(p1.content_rect_px.top, 60);
        // Shadow margin = ceil(36 * 1.5) = 54 px on every side.
        assert_eq!(p1.outer_window_rect_px.left, p1.content_rect_px.left - 54);
        assert_eq!(p1.outer_window_rect_px.top, p1.content_rect_px.top - 54);
        assert_eq!(p1.outer_window_rect_px.right, p1.content_rect_px.right + 54);
        assert_eq!(p1.outer_window_rect_px.bottom, p1.content_rect_px.bottom + 54);
        assert!((p1.content_offset_dip.0 - 36.0).abs() < 1e-3);
        assert!((p1.content_offset_dip.1 - 36.0).abs() < 1e-3);

        // Case 2: Left secondary monitor at negative X `[-1920, 0)` @ 100% DPI where rcWork did NOT
        // deduct MenuBar yet (`work.top == monitor.top == 0`).
        let left_secondary = CursorMonitorInfo {
            monitor_bounds_px: MonitorBoundsPx::new(-1920, 0, 0, 1080),
            work_area_px: MonitorBoundsPx::new(-1920, 0, 0, 1080),
            dpi_scale: 1.0,
        };
        let p2 = compute_toast_banner_placement(
            (344.0, 77.0),
            28.0,
            16.0,
            12.0,
            36.0,
            left_secondary,
        );
        // Must sit at right edge of left monitor (`0 - 16 = -16`) and clear MenuBar (`28 + 12 = 40`).
        assert_eq!(p2.content_rect_px.right, -16);
        assert_eq!(p2.content_rect_px.left, -16 - 344);
        assert_eq!(p2.content_rect_px.top, 40);
        assert_eq!(p2.outer_window_rect_px.left, -16 - 344 - 36);
        assert_eq!(p2.outer_window_rect_px.top, 4);
    }

    #[test]
    fn hit_regions_and_backdrop_regions_preserve_shadow_margin_and_10dip_card_gap() {
        let card1 = [36.0, 36.0, 344.0, 77.0];
        let card2 = [36.0, 123.0, 344.0, 77.0]; // 36 + 77 + 10 = 123
        let scale = 1.5;

        let hits = card_dip_rects_to_hit_regions_px(&[card1, card2], scale);
        assert_eq!(hits.len(), 2);
        let regions = InteractiveHitRegions::with_regions(&hits);

        // Shadow margin outside cards -> HTTRANSPARENT (false).
        assert!(!regions.contains_point(10, 10));
        assert!(!regions.contains_point(50, 50)); // 36 * 1.5 = 54
        // Inside card 1 -> HTCLIENT (true).
        assert!(regions.contains_point(100, 100));
        // Inside 10 DIP gap between card 1 (bottom = 113*1.5 = 170) and card 2 (top = 123*1.5 = 184) -> false!
        assert!(!regions.contains_point(200, 177));
        // Inside card 2 -> HTCLIENT (true).
        assert!(regions.contains_point(200, 220));

        // Backdrop regions must be inset by 0.5px physical (0.5 / 1.5 DIP).
        let bd = card_dip_rects_to_backdrop_regions(&[card1, card2], 20.0, scale);
        assert_eq!(bd.len(), 2);
        let inset = 0.5 / scale;
        assert!((bd[0].x - (36.0 + inset)).abs() < 1e-4);
        assert!((bd[0].width - (344.0 - 2.0 * inset)).abs() < 1e-4);
        assert!((bd[0].corner_radius - (20.0 - inset)).abs() < 1e-4);
    }

    #[test]
    fn live_hwnd_toast_banner_styles_click_through_multi_backdrop_and_reduce_transparency() {
        let hwnd = unsafe {
            let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!("shell-compositor-test-toast-banner"),
                WS_POPUP,
                0,
                0,
                416,
                280,
                None,
                None,
                Some(hinstance.into()),
                None,
            )
            .expect("CreateWindowExW")
        };

        let mut controller = ToastBannerSurfaceController::attach(hwnd.0 as isize)
            .expect("ToastBannerSurfaceController::attach");

        // Starts hidden with 0 fps paint suppression and exact topmost no-activate flags.
        assert!(!controller.is_visible());
        assert!(unsafe { !IsWindowVisible(hwnd).as_bool() });
        let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 };
        assert_ne!(ex_style & WS_EX_TOPMOST.0, 0, "must have WS_EX_TOPMOST");
        assert_ne!(ex_style & WS_EX_TOOLWINDOW.0, 0, "must have WS_EX_TOOLWINDOW");
        assert_ne!(ex_style & WS_EX_NOACTIVATE.0, 0, "must have WS_EX_NOACTIVATE");
        assert_eq!(ex_style & WS_EX_LAYERED.0, 0, "must NOT set WS_EX_LAYERED");
        assert_eq!(ex_style & WS_EX_TRANSPARENT.0, 0, "must NOT set WS_EX_TRANSPARENT");

        // Backdrop must use Tier 3 notification_banner preset (`blur_sigma = 36.0`).
        let bd = controller.backdrop().expect("HostBackdropController attached");
        assert_eq!(bd.style(), BackdropStyle::notification_banner());
        assert_eq!(bd.style().blur_sigma, 36.0);
        assert!(!bd.is_visible());

        // Present 2 stacked cards at deterministic placement (scale = 1.0).
        let monitor = CursorMonitorInfo {
            monitor_bounds_px: MonitorBoundsPx::new(0, 0, 1920, 1080),
            work_area_px: MonitorBoundsPx::new(0, 28, 1920, 1080),
            dpi_scale: 1.0,
        };
        let placement = compute_toast_banner_placement((344.0, 164.0), 28.0, 16.0, 12.0, 36.0, monitor);
        let card1 = [36.0, 36.0, 344.0, 77.0];
        let card2 = [36.0, 123.0, 344.0, 77.0];

        controller
            .present_or_hide(placement, &[card1, card2], false)
            .expect("present 2 cards");
        assert!(controller.is_visible());
        assert!(unsafe { IsWindowVisible(hwnd).as_bool() });

        // Live WM_NCHITTEST verification: shadow margin -> HTTRANSPARENT, card 1 -> HTCLIENT,
        // 10 DIP gap -> HTTRANSPARENT, card 2 -> HTCLIENT!
        let query_hit = |cx: i32, cy: i32| -> isize {
            let sx = placement.outer_window_rect_px.left + cx;
            let sy = placement.outer_window_rect_px.top + cy;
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
            assert_ne!(sent.0, 0, "WM_NCHITTEST timed out");
            out as isize
        };

        assert_eq!(query_hit(10, 10), HTTRANSPARENT as isize, "shadow margin must be click-through");
        assert_eq!(query_hit(100, 60), HTCLIENT as isize, "card 1 must be interactive");
        assert_eq!(query_hit(100, 118), HTTRANSPARENT as isize, "10 DIP gap must be click-through");
        assert_eq!(query_hit(100, 150), HTCLIENT as isize, "card 2 must be interactive");

        // Frame-locked `on_frame_drawn` with normal glass -> 2 active HostBackdrop regions!
        controller
            .on_frame_drawn(&[card1, card2], 20.0, 1.0, false)
            .expect("on_frame_drawn normal");
        assert_eq!(controller.backdrop().unwrap().active_region_count(), 2);

        // Frame-locked `on_frame_drawn` with `reduce_transparency = true` -> immediately hides backdrop!
        controller
            .on_frame_drawn(&[card1, card2], 20.0, 1.0, true)
            .expect("on_frame_drawn reduce_transparency");
        assert_eq!(controller.backdrop().unwrap().active_region_count(), 0);
        assert!(!controller.backdrop().unwrap().is_visible());

        // Zero cards -> auto-hides HWND and suppresses paint (0 fps idle).
        controller
            .present_or_hide(placement, &[], false)
            .expect("present 0 cards auto-hide");
        assert!(!controller.is_visible());
        assert!(controller.is_paint_suppressed());
        assert!(unsafe { !IsWindowVisible(hwnd).as_bool() });
        assert!(controller.hit_regions().is_click_through_all());

        drop(controller);
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }

    #[test]
    fn prepare_pending_show_lifts_paint_suppression_shows_hwnd_and_keeps_backdrop_hidden() {
        let hwnd = unsafe {
            let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!("shell-compositor-test-toast-banner-pending-show"),
                WS_POPUP,
                0,
                0,
                416,
                149,
                None,
                None,
                Some(hinstance.into()),
                None,
            )
            .expect("CreateWindowExW")
        };

        let mut controller = ToastBannerSurfaceController::attach(hwnd.0 as isize)
            .expect("ToastBannerSurfaceController::attach");
        assert!(!controller.is_visible());
        assert!(controller.is_paint_suppressed());
        assert!(unsafe { !IsWindowVisible(hwnd).as_bool() });

        let monitor = CursorMonitorInfo {
            monitor_bounds_px: MonitorBoundsPx::new(0, 0, 1920, 1080),
            work_area_px: MonitorBoundsPx::new(0, 28, 1920, 1080),
            dpi_scale: 1.0,
        };
        let placement =
            compute_toast_banner_placement((344.0, 77.0), 28.0, 16.0, 12.0, 36.0, monitor);

        controller
            .prepare_pending_show(placement)
            .expect("prepare_pending_show");
        assert!(controller.is_visible());
        assert!(
            !controller.is_paint_suppressed(),
            "prepare_pending_show must lift WM_PAINT suppression so Rune pumps Frame 0"
        );
        assert!(unsafe { IsWindowVisible(hwnd).as_bool() });
        assert!(
            controller.hit_regions().is_click_through_all(),
            "pending-show HWND must stay click-through until card rects arrive"
        );
        assert!(
            !controller.backdrop().unwrap().is_visible(),
            "backdrop must remain hidden before card rects arrive"
        );

        // Even if `on_frame_drawn` fires with empty rects before `on_rects_changed`, backdrop stays hidden.
        controller
            .on_frame_drawn(&[], 20.0, 1.0, false)
            .expect("on_frame_drawn with empty rects");
        assert!(!controller.backdrop().unwrap().is_visible());
        assert_eq!(controller.backdrop().unwrap().active_region_count(), 0);

        drop(controller);
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}

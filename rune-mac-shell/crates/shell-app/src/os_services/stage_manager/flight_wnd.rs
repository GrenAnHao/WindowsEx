//! Fullscreen permanent click-through 3D flight transition canvas ([`StageFlightCanvasWindow`]).
//!
//! Architecture invariants:
//! - Hardcodes `WS_EX_TRANSPARENT` inside [`STAGE_FLIGHT_WINDOW_EX_STYLE`] at creation and
//!   NEVER removes it — zero risk of locking external windows or mouse input!
//! - Stays hidden (`SW_HIDE`) whenever no flight transition is active (zero DWM hit/compositing cost).
//! - Z-ordered strictly below shell overlays (`MenuBar`, `Dock`, `Popover`) via
//!   [`super::overlay_wnd::ensure_swap_geometry`].

use std::mem::{size_of, zeroed};
use std::sync::Once;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct3D11::{ID3D11RenderTargetView, ID3D11ShaderResourceView};
use windows::Win32::Graphics::DirectComposition::{IDCompositionTarget, IDCompositionVisual};
use windows::Win32::Graphics::Dxgi::IDXGISwapChain1;
use windows::Win32::Graphics::Gdi::HBRUSH;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, HMENU, HTTRANSPARENT, LoadCursorW,
    IDC_ARROW, MA_NOACTIVATE, RegisterClassExW, SW_HIDE, ShowWindow, WM_MOUSEACTIVATE,
    WM_NCHITTEST, WNDCLASSEXW, WNDCLASS_STYLES, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    WINDOW_EX_STYLE,
};
use windows_core::w;

use super::overlay_scene::{
    StageBadgeGroupDrawCmd, StageCardDrawCmd, StageGpuShared, clear_swap_transparent,
    create_dcomp_swap_chain, draw_stage_scene, ensure_swap_geometry,
    position_stage_window_below_shell_overlays, recreate_swap_rtv,
};
use shell_ui::Rect2D;

/// Immutable extended window style bits locked onto every [`StageFlightCanvasWindow`].
pub const STAGE_FLIGHT_WINDOW_EX_STYLE: u32 = WS_EX_NOREDIRECTIONBITMAP.0
    | WS_EX_LAYERED.0
    | WS_EX_TRANSPARENT.0
    | WS_EX_TOPMOST.0
    | WS_EX_TOOLWINDOW.0
    | WS_EX_NOACTIVATE.0;

static FLIGHT_CLASS_ONCE: Once = Once::new();

/// Per-monitor flight transition input payload rendered in true monitor physical pixels.
pub(super) struct StageFlightRenderInput {
    pub(super) origin_phys: (i32, i32),
    pub(super) size_phys: (u32, u32),
    pub(super) view_coords_px: (f32, f32),
    pub(super) solid_pills: Vec<(Rect2D, f32, [f32; 4])>,
    pub(super) cards: Vec<StageCardDrawCmd>,
    pub(super) badge_groups: Vec<StageBadgeGroupDrawCmd>,
    pub(super) shell_anchors: std::sync::Arc<Vec<isize>>,
}

/// Per-monitor permanent click-through flight overlay shown strictly during ~240ms flights,
/// with its DirectComposition root detached while hidden so DWM incurs zero compositing cost.
pub(super) struct StageFlightCanvasWindow {
    pub(super) hwnd: HWND,
    swap: IDXGISwapChain1,
    target: IDCompositionTarget,
    visual: IDCompositionVisual,
    visual_attached: bool,
    rtv: Option<ID3D11RenderTargetView>,
    origin_phys: (i32, i32),
    size_phys: (u32, u32),
    visible: bool,
}

impl StageFlightCanvasWindow {
    pub(super) fn new(
        gpu: &StageGpuShared,
        origin_phys: (i32, i32),
        size_phys: (u32, u32),
    ) -> Result<Self, String> {
        ensure_flight_window_class(gpu.hinst);
        let w = size_phys.0.max(8);
        let h = size_phys.1.max(8);
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(STAGE_FLIGHT_WINDOW_EX_STYLE),
                w!("RuneMacShellStageFlight"),
                w!("Rune Stage Manager Flight Canvas"),
                WS_POPUP,
                origin_phys.0,
                origin_phys.1,
                w as i32,
                h as i32,
                Some(HWND::default()),
                Some(HMENU::default()),
                Some(gpu.hinst),
                None,
            )
        }
        .map_err(|e| format!("CreateWindowExW(StageFlight): {e}"))?;

        let (swap, target, visual) = match create_dcomp_swap_chain(gpu, hwnd, w, h) {
            Ok(t) => t,
            Err(e) => {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                return Err(e);
            }
        };

        let mut win = Self {
            hwnd,
            swap,
            target,
            visual,
            visual_attached: true,
            rtv: None,
            origin_phys,
            size_phys: (w, h),
            visible: false,
        };
        win.rtv = Some(recreate_swap_rtv(&win.swap, &gpu.device)?);
        clear_swap_transparent(&win.swap, win.rtv.as_ref(), gpu);
        unsafe {
            let _ = win.target.SetRoot(None);
        }
        win.visual_attached = false;
        gpu.commit_dcomp();
        Ok(win)
    }

    /// Hides the flight HWND and detaches its DComp visual tree so DWM performs 0 compositing
    /// work at rest or during external window dragging. Returns `true` if DComp state changed.
    pub(super) fn hide(&mut self) -> bool {
        let mut changed = false;
        if self.visual_attached {
            unsafe {
                let _ = self.target.SetRoot(None);
            }
            self.visual_attached = false;
            changed = true;
        }
        if self.visible {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            self.visible = false;
            changed = true;
        }
        changed
    }

    #[inline]
    pub(super) fn is_visible(&self) -> bool {
        self.visible
    }

    pub(super) fn demote_below_screenshot(&self, non_topmost_target: Option<isize>) {
        if self.visible {
            let _ = shell_compositor::yield_shell_overlay_below_screenshot(
                self.hwnd.0 as isize,
                non_topmost_target,
            );
        }
    }

    pub(super) fn restore_zorder_below_shell(&self, anchors: &[isize]) {
        if self.visible {
            position_stage_window_below_shell_overlays(
                self.hwnd,
                anchors,
                self.origin_phys.0,
                self.origin_phys.1,
                self.size_phys.0 as i32,
                self.size_phys.1 as i32,
                false,
            );
        }
    }

    pub(super) fn render_frame(
        &mut self,
        gpu: &StageGpuShared,
        icon_array_srv: &ID3D11ShaderResourceView,
        input: &StageFlightRenderInput,
    ) -> Result<(), String> {
        if input.cards.is_empty() && input.badge_groups.is_empty() && input.solid_pills.is_empty() {
            let _ = self.hide();
            return Ok(());
        }
        if !self.visual_attached {
            unsafe {
                let _ = self.target.SetRoot(&self.visual);
            }
            self.visual_attached = true;
        }
        ensure_swap_geometry(
            self.hwnd,
            gpu,
            &self.swap,
            &mut self.rtv,
            &mut self.origin_phys,
            &mut self.size_phys,
            input.origin_phys,
            input.size_phys,
            &input.shell_anchors,
            !self.visible,
            true,
        )?;
        self.visible = true;

        let rtv = match &self.rtv {
            Some(r) => r,
            None => {
                self.rtv = Some(recreate_swap_rtv(&self.swap, &gpu.device)?);
                self.rtv.as_ref().ok_or_else(|| "missing flight RTV".to_string())?
            }
        };

        draw_stage_scene(
            gpu,
            rtv,
            &self.swap,
            self.hwnd,
            icon_array_srv,
            self.size_phys,
            input.view_coords_px,
            &input.solid_pills,
            &input.cards,
            &input.badge_groups,
        );
        Ok(())
    }
}

impl Drop for StageFlightCanvasWindow {
    fn drop(&mut self) {
        self.rtv = None;
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn ensure_flight_window_class(hinst: windows::Win32::Foundation::HINSTANCE) {
    FLIGHT_CLASS_ONCE.call_once(|| unsafe {
        let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: WNDCLASS_STYLES(0),
            lpfnWndProc: Some(stage_flight_wnd_proc),
            hInstance: hinst,
            hCursor: cursor,
            hbrBackground: HBRUSH::default(),
            lpszClassName: w!("RuneMacShellStageFlight"),
            ..zeroed()
        };
        let _ = RegisterClassExW(&wc);
    });
}

unsafe extern "system" fn stage_flight_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }))
    .unwrap_or(LRESULT(0))
}

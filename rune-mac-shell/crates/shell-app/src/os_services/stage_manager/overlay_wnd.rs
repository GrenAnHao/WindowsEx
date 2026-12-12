//! DirectComposition compact per-monitor Stage Manager sidebar host ([`StageSidebarWindow`])
//! and unified client-pixel pointer router (`hit_test_sidebar_slot_px` + `SetCapture` drag-out).

use std::collections::HashMap;
use std::mem::{size_of, zeroed};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Once};

use shell_ui::{
    Rect2D, SidebarEdge, SidebarWindowMode, StageFanHitSlotPx, hit_test_sidebar_fan_px,
    hit_test_sidebar_slot_px,
};
use shell_win32::apply_window_rect_region;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Direct3D11::{ID3D11RenderTargetView, ID3D11ShaderResourceView};
use windows::Win32::Graphics::DirectComposition::{IDCompositionTarget, IDCompositionVisual};
use windows::Win32::Graphics::Dxgi::IDXGISwapChain1;
use windows::Win32::Graphics::Gdi::{ClientToScreen, HBRUSH};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, CS_DBLCLKS, CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA,
    GetWindowLongPtrW, HMENU, HTCLIENT, HTTRANSPARENT, IDC_ARROW, LoadCursorW, MA_NOACTIVATE,
    RegisterClassExW, SW_HIDE, SetWindowLongPtrW, ShowWindow, WM_CAPTURECHANGED, WM_CONTEXTMENU,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_NCCREATE, WM_NCHITTEST, WM_RBUTTONDOWN, WM_RBUTTONUP, WNDCLASSEXW,
    WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows_core::w;

use super::bus::{BusEvent, LockFreeShellBus};
use super::flight_wnd::StageFlightCanvasWindow;
use super::overlay_scene::{
    StageGpuShared, StageSidebarRenderInput, clear_swap_transparent, create_dcomp_swap_chain,
    draw_stage_scene, ensure_swap_geometry, position_stage_window_below_shell_overlays,
    recreate_swap_rtv,
};

const WM_MOUSELEAVE: u32 = 0x02A3;
static SIDEBAR_CLASS_ONCE: Once = Once::new();

#[derive(Clone, Copy)]
struct DragPressState {
    slot_idx: usize,
    start_px: (i32, i32),
    detached: bool,
}

const STAGE_SIDEBAR_DRAG_START_DIP: f32 = 7.0;

struct SidebarWindowContext {
    monitor: String,
    bus: Arc<LockFreeShellBus>,
    tracking_leave: AtomicBool,
    is_wake_strip: AtomicBool,
    expand_on_hover: AtomicBool,
    dpi_scale: Mutex<f32>,
    edge: Mutex<SidebarEdge>,
    hovered_slot: Mutex<Option<usize>>,
    slot_rects_px: Mutex<Vec<(i32, i32, i32, i32)>>,
    hit_slots_px: Mutex<Vec<StageFanHitSlotPx>>,
    drag_press: Mutex<Option<DragPressState>>,
}

/// Compact per-monitor Stage Manager sidebar window (`184 DIP` expanded or `14×160 DIP` strip).
pub(super) struct StageSidebarWindow {
    pub(super) hwnd: HWND,
    swap: IDXGISwapChain1,
    _target: IDCompositionTarget,
    _visual: IDCompositionVisual,
    rtv: Option<ID3D11RenderTargetView>,
    origin_phys: (i32, i32),
    size_phys: (u32, u32),
    visible: bool,
    last_mode: SidebarWindowMode,
    last_region_sig: u64,
    ctx_ptr: *mut SidebarWindowContext,
}

impl StageSidebarWindow {
    pub(super) fn new(
        gpu: &StageGpuShared,
        monitor: impl Into<String>,
        origin_phys: (i32, i32),
        dpi_scale: f32,
        bus: Arc<LockFreeShellBus>,
    ) -> Result<Self, String> {
        let monitor_str = monitor.into();
        let (init_w, init_h) = (184u32, 160u32);
        let ctx_box = Box::new(SidebarWindowContext {
            monitor: monitor_str,
            bus,
            tracking_leave: AtomicBool::new(false),
            is_wake_strip: AtomicBool::new(false),
            expand_on_hover: AtomicBool::new(true),
            dpi_scale: Mutex::new(dpi_scale.max(0.5)),
            edge: Mutex::new(SidebarEdge::Left),
            hovered_slot: Mutex::new(None),
            slot_rects_px: Mutex::new(Vec::new()),
            hit_slots_px: Mutex::new(Vec::new()),
            drag_press: Mutex::new(None),
        });
        let ctx_ptr = Box::into_raw(ctx_box);

        let ex_style =
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST;
        let hwnd_res = unsafe {
            CreateWindowExW(
                ex_style,
                w!("RuneMacShellStageSidebar"),
                w!("Rune Stage Manager Sidebar"),
                WS_POPUP,
                origin_phys.0,
                origin_phys.1,
                init_w as i32,
                init_h as i32,
                Some(HWND::default()),
                Some(HMENU::default()),
                Some(gpu.hinst),
                Some(ctx_ptr.cast()),
            )
        };
        let hwnd = match hwnd_res {
            Ok(h) => h,
            Err(e) => {
                unsafe {
                    drop(Box::from_raw(ctx_ptr));
                }
                return Err(format!("CreateWindowExW(StageSidebar): {e}"));
            }
        };

        let (swap, target, visual) = match create_dcomp_swap_chain(gpu, hwnd, init_w, init_h) {
            Ok(t) => t,
            Err(e) => {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                    drop(Box::from_raw(ctx_ptr));
                }
                return Err(e);
            }
        };

        let mut win = Self {
            hwnd,
            swap,
            _target: target,
            _visual: visual,
            rtv: None,
            origin_phys,
            size_phys: (init_w, init_h),
            visible: false,
            last_mode: SidebarWindowMode::Hidden,
            last_region_sig: 0,
            ctx_ptr,
        };
        win.rtv = Some(recreate_swap_rtv(&win.swap, &gpu.device)?);
        clear_swap_transparent(&win.swap, win.rtv.as_ref(), gpu);
        Ok(win)
    }

    #[inline]
    pub(super) fn is_visible_expanded(&self) -> bool {
        self.visible && self.last_mode == SidebarWindowMode::Expanded
    }

    #[inline]
    pub(super) fn expanded_screen_rect_phys(&self) -> Option<(i32, i32, i32, i32)> {
        self.is_visible_expanded().then_some((
            self.origin_phys.0,
            self.origin_phys.1,
            self.origin_phys.0 + self.size_phys.0 as i32,
            self.origin_phys.1 + self.size_phys.1 as i32,
        ))
    }

    pub(super) fn hide(&mut self) {
        if !self.ctx_ptr.is_null() {
            let ctx = unsafe { &*self.ctx_ptr };
            ctx.tracking_leave.store(false, Ordering::Release);
            ctx.is_wake_strip.store(false, Ordering::Release);
            if let Ok(mut h) = ctx.hovered_slot.lock() {
                *h = None;
            }
            if let Ok(mut press) = ctx.drag_press.lock()
                && press.take().is_some()
            {
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
        }
        if self.visible {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            self.visible = false;
        }
        self.last_mode = SidebarWindowMode::Hidden;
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
        input: &StageSidebarRenderInput,
    ) -> Result<(), String> {
        if input.mode == SidebarWindowMode::Hidden {
            self.hide();
            return Ok(());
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
            !input.skip_zorder_and_rgn_mutation,
        )?;
        self.visible = true;
        self.last_mode = input.mode;

        self.sync_hit_state_and_rgn(input);
        let rtv = match &self.rtv {
            Some(r) => r,
            None => {
                self.rtv = Some(recreate_swap_rtv(&self.swap, &gpu.device)?);
                self.rtv.as_ref().ok_or_else(|| "missing sidebar RTV".to_string())?
            }
        };

        let mut pills = input.solid_pills.clone();
        if let Some(pill) = input.wake_pill_local_dip {
            pills.push((pill, pill.width().min(pill.height()) * 0.5, [0.92, 0.95, 1.0, 0.52]));
        }

        draw_stage_scene(
            gpu,
            rtv,
            &self.swap,
            self.hwnd,
            icon_array_srv,
            self.size_phys,
            input.view_dip,
            &pills,
            &input.cards,
            &input.badge_groups,
        );
        Ok(())
    }

    fn sync_hit_state_and_rgn(&mut self, input: &StageSidebarRenderInput) {
        let ctx = unsafe { &*self.ctx_ptr };
        let scale = input.dpi_scale.max(0.5);
        ctx.is_wake_strip
            .store(input.mode == SidebarWindowMode::WakeStrip, Ordering::Release);
        ctx.expand_on_hover
            .store(input.expand_on_hover, Ordering::Release);
        if let Ok(mut d) = ctx.dpi_scale.lock() {
            *d = scale;
        }
        if let Ok(mut e) = ctx.edge.lock() {
            *e = input.edge;
        }
        if let Ok(mut h) = ctx.hovered_slot.lock() {
            *h = input.hovered_slot;
        }
        if let Ok(mut hs) = ctx.hit_slots_px.lock() {
            *hs = input.hit_slots_px.clone();
        }

        let slots_px: Vec<(i32, i32, i32, i32)> = input
            .local_slot_rects_dip
            .iter()
            .map(|s| rect_dip_to_px(*s, scale))
            .collect();
        if let Ok(mut slots) = ctx.slot_rects_px.lock() {
            *slots = slots_px.clone();
        }
        if input.skip_zorder_and_rgn_mutation {
            return;
        }

        if input.mode == SidebarWindowMode::WakeStrip {
            if self.last_region_sig != u64::MAX {
                apply_window_rect_region(self.hwnd.0 as isize, None);
                self.last_region_sig = u64::MAX;
            }
            return;
        }

        let win_w_px = self.size_phys.0 as i32;
        let win_h_px = self.size_phys.1 as i32;
        let mut rgn_rects = Vec::new();
        let mut sig: u64 = ((win_w_px as u64) << 20) ^ (win_h_px as u64);
        if !input.rgn_rects_dip.is_empty() {
            let pad_px = (6.0 * scale).ceil() as i32;
            for &r in &input.rgn_rects_dip {
                let (sl, st, sr, sb) = rect_dip_to_px(r, scale);
                let rl = (sl - pad_px).max(0);
                let rt = (st - pad_px).max(0);
                let rr = (sr + pad_px).min(win_w_px);
                let rb = (sb + pad_px).min(win_h_px);
                if rr > rl && rb > rt {
                    sig = sig.rotate_left(7)
                        ^ (((rl as u64) << 48) | ((rt as u64) << 32) | ((rr as u64) << 16) | (rb as u64));
                    rgn_rects.push((rl, rt, rr, rb));
                }
            }
        } else {
            let h_pad = (22.0 * scale).ceil() as i32;
            let top_pad = (8.0 * scale).ceil() as i32;
            let bot_pad = (18.0 * scale).ceil() as i32;
            for (sl, st, sr, sb) in slots_px {
                let rl = (sl - h_pad).max(0);
                let rt = (st - top_pad).max(0);
                let rr = (sr + h_pad).min(win_w_px);
                let rb = (sb + bot_pad).min(win_h_px);
                sig = sig.rotate_left(7)
                    ^ (((rl as u64) << 48) | ((rt as u64) << 32) | ((rr as u64) << 16) | (rb as u64));
                rgn_rects.push((rl, rt, rr, rb));
            }
        }
        if !rgn_rects.is_empty() {
            let min_rt = rgn_rects.iter().map(|r| r.1).min().unwrap_or(0);
            let max_rb = if input.solid_pills.is_empty() && input.cards.len() <= input.rgn_rects_dip.len() {
                rgn_rects.iter().map(|r| r.3).max().unwrap_or(win_h_px)
            } else {
                win_h_px
            };
            let spine_w = ((188.0 * scale).ceil() as i32).min(win_w_px);
            let (col_l, col_r) = match input.edge {
                SidebarEdge::Left => (0, spine_w),
                SidebarEdge::Right => ((win_w_px - spine_w).max(0), win_w_px),
            };
            if col_r > col_l && max_rb > min_rt {
                sig = sig.rotate_left(11)
                    ^ (((col_l as u64) << 48)
                        | ((min_rt as u64) << 32)
                        | ((col_r as u64) << 16)
                        | (max_rb as u64));
                rgn_rects.push((col_l, min_rt, col_r, max_rb));
            }
        }
        if sig != self.last_region_sig {
            apply_window_rect_region(self.hwnd.0 as isize, Some(&rgn_rects));
            self.last_region_sig = sig;
        }
    }
}

impl Drop for StageSidebarWindow {
    fn drop(&mut self) {
        self.rtv = None;
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            let _ = DestroyWindow(self.hwnd);
            if !self.ctx_ptr.is_null() {
                drop(Box::from_raw(self.ctx_ptr));
                self.ctx_ptr = std::ptr::null_mut();
            }
        }
    }
}

pub(super) struct OverlayHostSet {
    pub(super) sidebars: HashMap<String, StageSidebarWindow>,
    pub(super) flights: HashMap<String, StageFlightCanvasWindow>,
}

impl OverlayHostSet {
    pub(super) fn new() -> Self {
        Self {
            sidebars: HashMap::new(),
            flights: HashMap::new(),
        }
    }

    pub(super) fn retain_monitors(&mut self, active: &[String]) {
        self.sidebars.retain(|k, _| active.iter().any(|a| a == k));
        self.flights.retain(|k, _| active.iter().any(|a| a == k));
    }

    pub(super) fn hide_all(&mut self) -> bool {
        let mut dcomp_changed = false;
        for s in self.sidebars.values_mut() {
            s.hide();
        }
        for f in self.flights.values_mut() {
            if f.hide() {
                dcomp_changed = true;
            }
        }
        dcomp_changed
    }

    pub(super) fn demote_all_below_screenshot(&self, non_topmost_target: Option<isize>) {
        for s in self.sidebars.values() {
            s.demote_below_screenshot(non_topmost_target);
        }
        for f in self.flights.values() {
            f.demote_below_screenshot(non_topmost_target);
        }
    }

    pub(super) fn restore_all_zorder_below_shell(&self, anchors: &[isize]) {
        for s in self.sidebars.values() {
            s.restore_zorder_below_shell(anchors);
        }
        for f in self.flights.values() {
            f.restore_zorder_below_shell(anchors);
        }
    }

    pub(super) fn collect_own_hwnds(&self, out: &mut std::collections::HashSet<isize>) {
        for s in self.sidebars.values() {
            out.insert(s.hwnd.0 as isize);
        }
        for f in self.flights.values() {
            out.insert(f.hwnd.0 as isize);
        }
    }
}

pub(super) fn ensure_sidebar_window_class(hinst: HINSTANCE) {
    SIDEBAR_CLASS_ONCE.call_once(|| unsafe {
        let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(stage_sidebar_wnd_proc),
            hInstance: hinst,
            hCursor: cursor,
            hbrBackground: HBRUSH::default(),
            lpszClassName: w!("RuneMacShellStageSidebar"),
            ..zeroed()
        };
        let _ = RegisterClassExW(&wc);
    });
}

unsafe extern "system" fn stage_sidebar_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        stage_sidebar_wnd_proc_inner(hwnd, msg, wparam, lparam)
    }))
    .unwrap_or(LRESULT(0))
}

fn stage_sidebar_wnd_proc_inner(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = lparam.0 as *const CREATESTRUCTW;
        if !cs.is_null() {
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, (*cs).lpCreateParams as isize);
            }
        }
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const SidebarWindowContext;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let ctx = unsafe { &*ptr };

    if ctx.bus.is_screenshot_yielded() {
        match msg {
            WM_NCHITTEST => return LRESULT(HTTRANSPARENT as isize),
            WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_LBUTTONUP | WM_RBUTTONDOWN
            | WM_RBUTTONUP | WM_MOUSEWHEEL => return LRESULT(0),
            _ => {}
        }
    }

    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_NCHITTEST => LRESULT(HTCLIENT as isize),
        WM_MOUSEMOVE => {
            on_sidebar_mouse_move(hwnd, ctx, lparam);
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            ctx.tracking_leave.store(false, Ordering::Release);
            let is_dragging = ctx.drag_press.lock().ok().and_then(|g| *g).is_some();
            if !is_dragging {
                ctx.bus.post(BusEvent::OverlayHoverLeave {
                    monitor: ctx.monitor.clone(),
                });
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            if let Ok(mut press) = ctx.drag_press.lock()
                && let Some(st) = press.take()
                && st.detached
            {
                let mut pt = POINT::default();
                let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut pt) };
                ctx.bus.post(BusEvent::SidebarDragEnd {
                    monitor: ctx.monitor.clone(),
                    screen_phys: (pt.x, pt.y),
                    cancelled: true,
                });
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            on_sidebar_mouse_down(hwnd, ctx, lparam);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            on_sidebar_mouse_up(hwnd, ctx, lparam);
            LRESULT(0)
        }
        WM_RBUTTONDOWN | WM_CONTEXTMENU => LRESULT(0),
        WM_RBUTTONUP => {
            if !ctx.is_wake_strip.load(Ordering::Acquire) {
                let (px, py) = unpack_client_px(lparam);
                let shift_held = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                ctx.bus.post(BusEvent::OverlayRightClickPx {
                    monitor: ctx.monitor.clone(),
                    client_px: (px, py),
                    shift_held,
                });
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as u16) as i16;
            if delta != 0 {
                let delta_steps = if delta > 0 { -1 } else { 1 };
                ctx.bus.post(BusEvent::SidebarScrollWheel {
                    monitor: ctx.monitor.clone(),
                    delta_steps,
                });
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn on_sidebar_mouse_move(hwnd: HWND, ctx: &SidebarWindowContext, lparam: LPARAM) {
    if !ctx.tracking_leave.swap(true, Ordering::AcqRel) {
        let mut tme = TRACKMOUSEEVENT {
            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: hwnd,
            dwHoverTime: 0,
        };
        unsafe {
            let _ = TrackMouseEvent(&mut tme);
        }
    }
    if ctx.is_wake_strip.load(Ordering::Acquire) {
        ctx.bus.post(BusEvent::SidebarWakeHoverEnter {
            monitor: ctx.monitor.clone(),
        });
        return;
    }
    let (px, py) = unpack_client_px(lparam);
    let scale = ctx.dpi_scale.lock().map(|g| *g).unwrap_or(1.0).max(0.5);
    if let Ok(mut press) = ctx.drag_press.lock()
        && let Some(ref mut st) = *press
    {
        let dx_dip = (px - st.start_px.0) as f32 / scale;
        let dy_dip = (py - st.start_px.1) as f32 / scale;
        let dist_dip = dx_dip.hypot(dy_dip);
        let screen_phys = client_to_screen_phys(hwnd, px, py);
        if !st.detached && dist_dip > STAGE_SIDEBAR_DRAG_START_DIP {
            st.detached = true;
            ctx.bus.post(BusEvent::SidebarDragStart {
                monitor: ctx.monitor.clone(),
                slot_idx: st.slot_idx,
                client_px: st.start_px,
                screen_phys,
            });
        } else if st.detached {
            ctx.bus.post(BusEvent::SidebarDragMove {
                monitor: ctx.monitor.clone(),
                screen_phys,
            });
        }
        return;
    }
    ctx.bus.post(BusEvent::OverlayHoverMovePx {
        monitor: ctx.monitor.clone(),
        client_px: (px, py),
    });
}

fn on_sidebar_mouse_down(hwnd: HWND, ctx: &SidebarWindowContext, lparam: LPARAM) {
    if ctx.is_wake_strip.load(Ordering::Acquire) {
        return;
    }
    let (px, py) = unpack_client_px(lparam);
    let scale = ctx.dpi_scale.lock().map(|g| *g).unwrap_or(1.0).max(0.5);
    let edge = ctx.edge.lock().map(|g| *g).unwrap_or(SidebarEdge::Left);
    let cur_hov = ctx.hovered_slot.lock().ok().and_then(|g| *g);
    let expand = ctx.expand_on_hover.load(Ordering::Acquire);
    let hit = ctx
        .hit_slots_px
        .lock()
        .ok()
        .filter(|slots| !slots.is_empty())
        .and_then(|slots| {
            hit_test_sidebar_fan_px(&slots, cur_hov, px, py, expand, scale).map(|(idx, _)| idx)
        })
        .or_else(|| {
            ctx.slot_rects_px
                .lock()
                .ok()
                .and_then(|slots| hit_test_sidebar_slot_px(&slots, cur_hov, px, py, edge, scale))
        });
    if let Some(slot_idx) = hit
        && let Ok(mut press) = ctx.drag_press.lock()
    {
        *press = Some(DragPressState {
            slot_idx,
            start_px: (px, py),
            detached: false,
        });
        unsafe {
            let _ = SetCapture(hwnd);
        }
    }
}

fn on_sidebar_mouse_up(hwnd: HWND, ctx: &SidebarWindowContext, lparam: LPARAM) {
    if ctx.is_wake_strip.load(Ordering::Acquire) {
        let _ = unsafe { ReleaseCapture() };
        ctx.bus.post(BusEvent::SidebarWakeHoverEnter {
            monitor: ctx.monitor.clone(),
        });
        return;
    }
    let (px, py) = unpack_client_px(lparam);
    let press_opt = ctx.drag_press.lock().ok().and_then(|mut g| g.take());
    let _ = unsafe { ReleaseCapture() };

    if let Some(st) = press_opt
        && st.detached
    {
        let screen_phys = client_to_screen_phys(hwnd, px, py);
        ctx.bus.post(BusEvent::SidebarDragEnd {
            monitor: ctx.monitor.clone(),
            screen_phys,
            cancelled: false,
        });
        return;
    }

    let shift_held = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
    ctx.bus.post(BusEvent::OverlayClickPx {
        monitor: ctx.monitor.clone(),
        client_px: (px, py),
        shift_held,
    });
}

#[inline]
fn rect_dip_to_px(r: Rect2D, scale: f32) -> (i32, i32, i32, i32) {
    (
        (r.left * scale).round() as i32,
        (r.top * scale).round() as i32,
        (r.right * scale).round() as i32,
        (r.bottom * scale).round() as i32,
    )
}

#[inline]
fn unpack_client_px(lparam: LPARAM) -> (i32, i32) {
    let px = ((lparam.0 & 0xFFFF) as u16) as i16 as i32;
    let py = (((lparam.0 >> 16) & 0xFFFF) as u16) as i16 as i32;
    (px, py)
}

fn client_to_screen_phys(hwnd: HWND, cx: i32, cy: i32) -> (i32, i32) {
    let mut pt = POINT { x: cx, y: cy };
    unsafe {
        let _ = ClientToScreen(hwnd, &mut pt);
    }
    (pt.x, pt.y)
}

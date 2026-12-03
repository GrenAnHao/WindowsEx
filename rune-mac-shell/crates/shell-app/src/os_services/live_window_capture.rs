//! Live `Windows.Graphics.Capture` (WGC) window texture stream for zero-copy GPU Genie transitions.
//!
//! # Architecture & Threading Guarantees
//! - Uses `Direct3D11CaptureFramePool::CreateFreeThreaded` bound directly to the caller's
//!   `ID3D11Device` (with `ID3D10Multithread::SetMultithreadProtected(true)`), enabling zero-copy
//!   GPU texture handoff (`ID3D11Texture2D`) into `GpuGenieOverlay` without CPU round-trips.
//! - On Windows 11 (`build >= 22000`), disables the yellow capture border via
//!   `GraphicsCaptureSession::SetIsBorderRequired(false)` and hides the mouse cursor via
//!   `SetIsCursorCaptureEnabled(false)`.
//! - `FrameArrived` runs on WinRT's free-threaded worker pool: it NEVER blocks, NEVER touches
//!   `ID3D11DeviceContext`, NEVER calls `SetWindowLongPtrW`/`ShowWindow`, and NEVER drops/closes a
//!   displaced frame while holding the mailbox mutex so the 2-buffer pool never stalls.
//! - Calling [`LiveWindowCapture::close`] (or dropping [`LiveWindowCapture`]) immediately
//!   unregisters `FrameArrived`, closes the capture session and frame pool, and closes any
//!   buffered frame so idle overhead is strictly 0 GPU/CPU resources.

use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use shell_win32::WindowBgraSnapshot;
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{
    Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0,
};
use windows::Win32::Graphics::Direct3D10::ID3D10Multithread;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindow, IsZoomed,
};
use windows_core::{AgileReference, IInspectable, Interface};

use super::raii_handles::is_process_shutting_down;
use super::thread_pool::MtaComGuard;
use super::version::OsBuildInfo;

const WGC_PIXEL_FORMAT: DirectXPixelFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;
const WGC_BUFFER_COUNT: i32 = 2;
const PROBE_TILE_SIZE: u32 = 16;
const PROBE_TILE_COUNT: u32 = 5;

#[inline]
fn pack_size(width: u32, height: u32) -> u64 {
    (u64::from(width) << 32) | u64::from(height)
}

#[inline]
fn unpack_size(packed: u64) -> (u32, u32) {
    ((packed >> 32) as u32, packed as u32)
}

/// RAII guard registering an active waiter in [`FrameWaitSignal`] with `SeqCst` ordering so the
/// waiter count is always decremented on normal return or panic unwind.
struct WaiterGuard<'a> {
    waiters: &'a AtomicUsize,
}

impl<'a> WaiterGuard<'a> {
    #[inline]
    fn arm(waiters: &'a AtomicUsize) -> Self {
        waiters.fetch_add(1, Ordering::SeqCst);
        Self { waiters }
    }
}

impl Drop for WaiterGuard<'_> {
    #[inline]
    fn drop(&mut self) {
        self.waiters.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Optional waiter signal used only by [`capture_single_bgra_frame_with_device`] so live Genie
/// streaming avoids touching any condvar mutex on `FrameArrived`.
///
/// Uses a `SeqCst` Dekker handshake between producer (`frame_seq`/`closed` store -> `waiters` load)
/// and consumer (`waiters` increment -> `signal.lock` -> `frame_seq`/`closed` load) so no wakeup
/// can ever be lost between checking the mailbox and arming the waiter.
struct FrameWaitSignal {
    waiters: AtomicUsize,
    lock: Mutex<u64>,
    cvar: Condvar,
}

impl FrameWaitSignal {
    fn new() -> Self {
        Self {
            waiters: AtomicUsize::new(0),
            lock: Mutex::new(0),
            cvar: Condvar::new(),
        }
    }

    #[inline]
    fn notify_if_waiting(&self, seq: u64) {
        if self.waiters.load(Ordering::SeqCst) == 0 {
            return;
        }
        if let Ok(mut guard) = self.lock.lock() {
            if seq > *guard {
                *guard = seq;
            }
            self.cvar.notify_all();
        }
    }

    fn wait_while_armed<F>(&self, seen_seq: u64, deadline: Instant, is_ready: F) -> bool
    where
        F: Fn() -> bool,
    {
        let _waiter = WaiterGuard::arm(&self.waiters);
        // Fast check immediately after arming `waiters` (`SeqCst` pairs with producer's `SeqCst`
        // publish/close followed by `waiters.load(SeqCst)`).
        if is_ready() {
            return true;
        }
        let mut guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if is_ready() || *guard > seen_seq {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let rem = deadline.saturating_duration_since(now);
            let (next_guard, wait_res) = self
                .cvar
                .wait_timeout(guard, rem)
                .unwrap_or_else(|e| e.into_inner());
            guard = next_guard;
            if is_ready() || *guard > seen_seq {
                return true;
            }
            if wait_res.timed_out() {
                return false;
            }
        }
    }
}

/// Single-slot latest-frame mailbox separating the WinRT `FrameArrived` producer from the Genie
/// VBlank render consumer.
///
/// The mutex protects ONLY an `Option::replace` / `Option::take` pointer swap; displaced frames
/// are returned to the caller so `Direct3D11CaptureFrame::Close()` + `Drop` ALWAYS execute
/// outside the lock.
pub(crate) struct LatestFrameMailbox<T> {
    slot: Mutex<Option<(u64, T)>>,
    frame_seq: AtomicU64,
    last_size: AtomicU64,
    closed: AtomicBool,
    signal: FrameWaitSignal,
}

impl<T> LatestFrameMailbox<T> {
    pub(crate) fn new() -> Self {
        Self {
            slot: Mutex::new(None),
            frame_seq: AtomicU64::new(0),
            last_size: AtomicU64::new(0),
            closed: AtomicBool::new(false),
            signal: FrameWaitSignal::new(),
        }
    }

    #[inline]
    pub(crate) fn frame_seq(&self) -> u64 {
        self.frame_seq.load(Ordering::SeqCst)
    }

    #[inline]
    pub(crate) fn last_size(&self) -> (u32, u32) {
        unpack_size(self.last_size.load(Ordering::Acquire))
    }

    #[inline]
    pub(crate) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    /// Publishes `frame` as the latest frame, atomically updating `last_size` and incrementing
    /// `frame_seq`. Returns `(assigned_seq, displaced_frame)` where `displaced_frame` MUST be
    /// dropped outside the lock (or contains `frame` back if the mailbox was already closed).
    pub(crate) fn publish(&self, frame: T, width: u32, height: u32) -> (Option<u64>, Option<T>) {
        if self.closed.load(Ordering::SeqCst) {
            return (None, Some(frame));
        }

        let (assigned_seq, displaced) = {
            let mut guard = self.slot.lock().unwrap_or_else(|e| e.into_inner());
            if self.closed.load(Ordering::SeqCst) {
                (None, Some(frame))
            } else {
                let new_seq = self.frame_seq.load(Ordering::Relaxed) + 1;
                let prev = guard.replace((new_seq, frame)).map(|(_, old)| old);
                self.last_size
                    .store(pack_size(width, height), Ordering::Release);
                // `SeqCst` store establishes the Dekker ordering before `notify_if_waiting` loads
                // `signal.waiters` (`SeqCst`).
                self.frame_seq.store(new_seq, Ordering::SeqCst);
                (Some(new_seq), prev)
            }
        };

        if let Some(seq) = assigned_seq {
            self.signal.notify_if_waiting(seq);
        }
        (assigned_seq, displaced)
    }

    /// Pops the latest unconsumed `(seq, frame)` from the mailbox without blocking on drops.
    pub(crate) fn take_latest_with_seq(&self) -> Option<(u64, T)> {
        let mut guard = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        guard.take()
    }

    /// Pops the latest unconsumed frame from the mailbox without blocking on drops.
    #[cfg(test)]
    pub(crate) fn take_latest(&self) -> Option<T> {
        self.take_latest_with_seq().map(|(_, frame)| frame)
    }

    /// Marks the mailbox closed and returns any buffered frame so the caller can close/drop it
    /// outside the lock.
    pub(crate) fn close_and_drain(&self) -> Option<T> {
        let drained = {
            let mut guard = self.slot.lock().unwrap_or_else(|e| e.into_inner());
            self.closed.store(true, Ordering::SeqCst);
            guard.take().map(|(_, old)| old)
        };
        self.signal.notify_if_waiting(u64::MAX);
        drained
    }

    fn wait_for_frame_until(&self, seen_seq: u64, deadline: Instant) -> bool {
        if self.frame_seq() > seen_seq || self.is_closed() {
            return true;
        }
        self.wait_for_frame_until_armed(seen_seq, deadline)
    }

    fn wait_for_frame_until_armed(&self, seen_seq: u64, deadline: Instant) -> bool {
        self.signal.wait_while_armed(seen_seq, deadline, || {
            self.frame_seq.load(Ordering::SeqCst) > seen_seq
                || self.closed.load(Ordering::SeqCst)
        })
    }
}

/// Owned WGC frame acquired by the consumer thread.
///
/// Holds the underlying [`Direct3D11CaptureFrame`] alive so its GPU texture remains valid until
/// this handle is dropped; `Drop` explicitly invokes `Direct3D11CaptureFrame::Close()` to return
/// the buffer to WGC's 2-slot frame pool immediately.
pub struct AcquiredWgcFrame {
    frame: Direct3D11CaptureFrame,
    width: u32,
    height: u32,
    seq: u64,
}

impl AcquiredWgcFrame {
    /// Extracts the underlying GPU [`ID3D11Texture2D`] via `IDirect3DDxgiInterfaceAccess`
    /// without copying pixels to CPU memory.
    pub fn texture(&self) -> Result<ID3D11Texture2D, String> {
        let surface = self
            .frame
            .Surface()
            .map_err(|e| format!("WGC Direct3D11CaptureFrame::Surface failed: {e}"))?;
        let access: IDirect3DDxgiInterfaceAccess = surface
            .cast()
            .map_err(|e| format!("WGC IDirect3DDxgiInterfaceAccess cast failed: {e}"))?;
        unsafe { access.GetInterface::<ID3D11Texture2D>() }
            .map_err(|e| format!("WGC GetInterface<ID3D11Texture2D> failed: {e}"))
    }

    /// Returns the valid top-left content dimensions `(width, height)` reported by WGC for this frame.
    #[inline]
    pub fn content_size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Monotonic arrival sequence number assigned when this frame entered the mailbox.
    #[inline]
    pub fn seq(&self) -> u64 {
        self.seq
    }

    /// Computes `(crop_x, crop_y, vis_w, vis_h)` stripping Windows 10/11's ~7 DIP invisible
    /// resize border (`DWMWA_EXTENDED_FRAME_BOUNDS` vs `GetWindowRect`), clamped to the actual
    /// captured frame/texture dimensions so the Genie sheet aligns 1:1 with `win_rect`.
    pub fn visible_crop_for_hwnd(&self, hwnd: isize) -> Option<(u32, u32, u32, u32)> {
        if hwnd == 0 {
            return None;
        }
        let h = HWND(hwnd as *mut c_void);
        if !unsafe { IsWindow(Some(h)) }.as_bool() {
            return None;
        }
        let (raw_rc, vis_rc) = query_window_raw_and_extended_rects(h)?;
        let (eff_w, eff_h) = self.effective_texture_bounds();
        compute_visible_crop(raw_rc, vis_rc, eff_w, eff_h)
    }

    fn effective_texture_bounds(&self) -> (u32, u32) {
        if let Ok(tex) = self.texture() {
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            unsafe {
                tex.GetDesc(&mut desc);
            }
            if desc.Width > 0 && desc.Height > 0 {
                return (self.width.min(desc.Width), self.height.min(desc.Height));
            }
        }
        (self.width, self.height)
    }
}

impl Drop for AcquiredWgcFrame {
    fn drop(&mut self) {
        if !is_process_shutting_down() {
            let _ = self.frame.Close();
        }
    }
}

/// Pure helper computing `(crop_x, crop_y, vis_w, vis_h)` inside a WGC texture of size
/// `(content_w, content_h)` from `GetWindowRect` (`raw_rc`) and `DWMWA_EXTENDED_FRAME_BOUNDS`
/// (`vis_rc`).
///
/// Handles:
/// - Standard Win10/11 windows with ~7 DIP invisible resize borders on left/right/bottom;
/// - Maximized windows whether WGC captured full `GetWindowRect` (with off-screen 8px border)
///   or an already extended-frame-trimmed surface (`content_size == vis_size`);
/// - Mid-resize clamping when `content_size` lags behind the latest `RECT`;
/// - Invalid / empty rectangles (returns `None`).
pub fn compute_visible_crop(
    raw_rc: RECT,
    vis_rc: RECT,
    content_w: u32,
    content_h: u32,
) -> Option<(u32, u32, u32, u32)> {
    if content_w == 0 || content_h == 0 {
        return None;
    }

    let raw_w = raw_rc.right.checked_sub(raw_rc.left)?;
    let raw_h = raw_rc.bottom.checked_sub(raw_rc.top)?;
    let vis_w = vis_rc.right.checked_sub(vis_rc.left)?;
    let vis_h = vis_rc.bottom.checked_sub(vis_rc.top)?;

    if raw_w <= 0 || raw_h <= 0 || vis_w <= 0 || vis_h <= 0 {
        return None;
    }

    // Some maximized / clipped DWM surfaces are delivered by WGC already trimmed to
    // `DWMWA_EXTENDED_FRAME_BOUNDS` (`content_size == vis_size`) even though `GetWindowRect`
    // includes off-screen resize borders (`raw_size > vis_size`). Avoid double-cropping those.
    let content_matches_vis = (i64::from(content_w) - i64::from(vis_w)).abs() <= 1
        && (i64::from(content_h) - i64::from(vis_h)).abs() <= 1;
    let raw_has_extra_border = (raw_w - vis_w) >= 4 || (raw_h - vis_h) >= 4;
    if content_matches_vis && raw_has_extra_border {
        return Some((0, 0, content_w, content_h));
    }

    let crop_x = vis_rc.left.saturating_sub(raw_rc.left).max(0) as u32;
    let crop_y = vis_rc.top.saturating_sub(raw_rc.top).max(0) as u32;

    if crop_x >= content_w || crop_y >= content_h {
        return None;
    }

    let max_w = content_w - crop_x;
    let max_h = content_h - crop_y;
    let out_w = (vis_w as u32).min(max_w);
    let out_h = (vis_h as u32).min(max_h);

    if out_w == 0 || out_h == 0 {
        return None;
    }

    Some((crop_x, crop_y, out_w, out_h))
}

fn query_window_raw_and_extended_rects(hwnd: HWND) -> Option<(RECT, RECT)> {
    let mut raw_rc = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut raw_rc) }.ok()?;
    let mut vis_rc = RECT::default();
    let dwm_ok = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut vis_rc as *mut RECT).cast::<c_void>(),
            size_of::<RECT>() as u32,
        )
    }
    .is_ok();
    if !dwm_ok {
        vis_rc = raw_rc;
    }
    Some((raw_rc, vis_rc))
}

fn enable_d3d11_multithread(device: &ID3D11Device) {
    if let Ok(mt10) = device.cast::<ID3D10Multithread>() {
        unsafe {
            let _ = mt10.SetMultithreadProtected(true);
        }
        return;
    }
    if let Ok(mt11) = device.cast::<ID3D11Multithread>() {
        unsafe {
            let _ = mt11.SetMultithreadProtected(true);
        }
        return;
    }
    if let Ok(ctx) = unsafe { device.GetImmediateContext() } {
        if let Ok(mt10) = ctx.cast::<ID3D10Multithread>() {
            unsafe {
                let _ = mt10.SetMultithreadProtected(true);
            }
        } else if let Ok(mt11) = ctx.cast::<ID3D11Multithread>() {
            unsafe {
                let _ = mt11.SetMultithreadProtected(true);
            }
        }
    }
}

fn create_bgra_d3d11_device() -> Result<(ID3D11Device, ID3D11DeviceContext), String> {
    let levels = [D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_1];
    let mut last_err = String::new();
    for driver_type in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
        let mut dev_opt: Option<ID3D11Device> = None;
        let mut ctx_opt: Option<ID3D11DeviceContext> = None;
        let res = unsafe {
            D3D11CreateDevice(
                None,
                driver_type,
                Default::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut dev_opt),
                None,
                Some(&mut ctx_opt),
            )
        };
        match res {
            Ok(()) => {
                if let (Some(dev), Some(ctx)) = (dev_opt, ctx_opt) {
                    enable_d3d11_multithread(&dev);
                    return Ok((dev, ctx));
                }
                last_err = "D3D11CreateDevice succeeded with null device/context".to_string();
            }
            Err(e) => {
                last_err = format!("D3D11CreateDevice({driver_type:?}) failed: {e}");
            }
        }
    }
    Err(last_err)
}

fn wrap_d3d11_as_winrt_device(device: &ID3D11Device) -> Result<IDirect3DDevice, String> {
    let dxgi_device: IDXGIDevice = device
        .cast()
        .map_err(|e| format!("ID3D11Device -> IDXGIDevice cast failed: {e}"))?;
    let inspectable = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi_device) }
        .map_err(|e| format!("CreateDirect3D11DeviceFromDXGIDevice failed: {e}"))?;
    inspectable
        .cast::<IDirect3DDevice>()
        .map_err(|e| format!("IInspectable -> IDirect3DDevice cast failed: {e}"))
}

fn resolve_initial_pool_size(item: &GraphicsCaptureItem, hwnd: HWND) -> Result<SizeInt32, String> {
    if let Ok(sz) = item.Size()
        && sz.Width > 0
        && sz.Height > 0
    {
        return Ok(sz);
    }
    let mut rc = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut rc) }.is_ok() {
        let w = rc.right.saturating_sub(rc.left);
        let h = rc.bottom.saturating_sub(rc.top);
        if w > 0 && h > 0 {
            return Ok(SizeInt32 {
                Width: w,
                Height: h,
            });
        }
    }
    Err("target window has empty WGC capture dimensions".to_string())
}

/// Active `Windows.Graphics.Capture` free-threaded live window capture stream.
pub struct LiveWindowCapture {
    hwnd: isize,
    device: Option<ID3D11Device>,
    direct3d_device: Option<IDirect3DDevice>,
    item: Option<GraphicsCaptureItem>,
    frame_pool: Option<Direct3D11CaptureFramePool>,
    session: Option<GraphicsCaptureSession>,
    frame_arrived_token: Option<i64>,
    mailbox: Arc<LatestFrameMailbox<AcquiredWgcFrame>>,
}

impl LiveWindowCapture {
    /// Starts a free-threaded WGC capture session for `hwnd`.
    ///
    /// Pass `d3d_device = Some(genie_overlay.d3d11_device())` for zero-copy GPU texture sharing
    /// with `GpuGenieOverlay`, or `None` to create a dedicated temporary BGRA D3D11 device.
    pub fn start(hwnd: isize, d3d_device: Option<&ID3D11Device>) -> Result<Self, String> {
        if hwnd == 0 {
            return Err("invalid target HWND (0)".to_string());
        }
        let target_hwnd = HWND(hwnd as *mut c_void);
        if !unsafe { IsWindow(Some(target_hwnd)) }.as_bool() {
            return Err(format!(
                "target HWND 0x{:X} is not a valid window",
                hwnd as usize
            ));
        }

        let _com = MtaComGuard::enter();

        if let Ok(false) = GraphicsCaptureSession::IsSupported() {
            return Err("Windows.Graphics.Capture is not supported on this OS".to_string());
        }

        let device = match d3d_device {
            Some(existing) => {
                enable_d3d11_multithread(existing);
                existing.clone()
            }
            None => {
                let (dev, _ctx) = create_bgra_d3d11_device()?;
                dev
            }
        };

        let direct3d_device = wrap_d3d11_as_winrt_device(&device)?;
        let agile_device = AgileReference::new(&direct3d_device)
            .map_err(|e| format!("AgileReference<IDirect3DDevice> failed: {e}"))?;

        let interop = windows_core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
            .map_err(|e| format!("IGraphicsCaptureItemInterop factory failed: {e}"))?;
        let item: GraphicsCaptureItem = unsafe { interop.CreateForWindow(target_hwnd) }
            .map_err(|e| format!("CreateForWindow(0x{:X}) failed: {e}", hwnd as usize))?;

        let initial_size = resolve_initial_pool_size(&item, target_hwnd)?;
        let frame_pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &direct3d_device,
            WGC_PIXEL_FORMAT,
            WGC_BUFFER_COUNT,
            initial_size,
        )
        .map_err(|e| format!("Direct3D11CaptureFramePool::CreateFreeThreaded failed: {e}"))?;

        let session = match frame_pool.CreateCaptureSession(&item) {
            Ok(s) => s,
            Err(e) => {
                let _ = frame_pool.Close();
                return Err(format!("CreateCaptureSession failed: {e}"));
            }
        };

        let _ = session.SetIsCursorCaptureEnabled(false);
        if OsBuildInfo::current().is_win11_21h2_or_newer() {
            let _ = session.SetIsBorderRequired(false);
        }

        let mailbox = Arc::new(LatestFrameMailbox::<AcquiredWgcFrame>::new());
        let pool_size = Arc::new(AtomicU64::new(pack_size(
            initial_size.Width as u32,
            initial_size.Height as u32,
        )));

        let mailbox_cb = Arc::clone(&mailbox);
        let pool_size_cb = Arc::clone(&pool_size);
        let handler = TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new(
            move |sender, _args| {
                if mailbox_cb.is_closed() || is_process_shutting_down() {
                    return Ok(());
                }
                let Some(pool) = sender.as_ref() else {
                    return Ok(());
                };
                let Ok(frame) = pool.TryGetNextFrame() else {
                    return Ok(());
                };
                let Ok(content_size) = frame.ContentSize() else {
                    let _ = frame.Close();
                    return Ok(());
                };
                if content_size.Width <= 0 || content_size.Height <= 0 {
                    let _ = frame.Close();
                    return Ok(());
                }

                let width = content_size.Width as u32;
                let height = content_size.Height as u32;
                let acquired = AcquiredWgcFrame {
                    frame,
                    width,
                    height,
                    seq: 0,
                };

                // Publish atomically; any displaced older frame (or rejected frame after close)
                // is dropped OUTSIDE the mutex lock so `Close()` never stalls the 2-buffer pool.
                let (_assigned, displaced) = mailbox_cb.publish(acquired, width, height);
                drop(displaced);

                let current_packed = pack_size(width, height);
                let prev_packed = pool_size_cb.load(Ordering::Acquire);
                if current_packed != prev_packed
                    && !mailbox_cb.is_closed()
                    && let Ok(dev) = agile_device.resolve()
                    && pool
                        .Recreate(&dev, WGC_PIXEL_FORMAT, WGC_BUFFER_COUNT, content_size)
                        .is_ok()
                {
                    pool_size_cb.store(current_packed, Ordering::Release);
                }

                Ok(())
            },
        );

        let token = match frame_pool.FrameArrived(&handler) {
            Ok(tok) => tok,
            Err(e) => {
                let _ = session.Close();
                let _ = frame_pool.Close();
                return Err(format!("FrameArrived registration failed: {e}"));
            }
        };

        if let Err(e) = session.StartCapture() {
            let _ = frame_pool.RemoveFrameArrived(token);
            let _ = session.Close();
            let _ = frame_pool.Close();
            return Err(format!("GraphicsCaptureSession::StartCapture failed: {e}"));
        }

        Ok(Self {
            hwnd,
            device: Some(device),
            direct3d_device: Some(direct3d_device),
            item: Some(item),
            frame_pool: Some(frame_pool),
            session: Some(session),
            frame_arrived_token: Some(token),
            mailbox,
        })
    }

    /// Target window `HWND` currently being captured.
    #[inline]
    pub fn hwnd(&self) -> isize {
        self.hwnd
    }

    /// Lock-free atomic sequence counter incremented on every valid WGC `FrameArrived`.
    #[inline]
    pub fn frame_seq(&self) -> u64 {
        self.mailbox.frame_seq()
    }

    /// Returns `true` once at least one valid non-zero-sized frame has arrived from WGC.
    #[inline]
    pub fn has_arrived_frame(&self) -> bool {
        self.frame_seq() > 0
    }

    /// Returns the last delivered `(width, height)` content dimensions via lock-free atomic read.
    #[inline]
    pub fn last_content_size(&self) -> (u32, u32) {
        self.mailbox.last_size()
    }

    /// Returns a reference to the bound [`ID3D11Device`] while the capture session is open.
    #[inline]
    pub fn d3d11_device(&self) -> Option<&ID3D11Device> {
        self.device.as_ref()
    }

    /// Pops the newest unconsumed [`AcquiredWgcFrame`] for GPU consumption on the render thread.
    #[inline]
    pub fn take_latest_frame(&self) -> Option<AcquiredWgcFrame> {
        self.mailbox.take_latest_with_seq().map(|(seq, mut frame)| {
            frame.seq = seq;
            frame
        })
    }

    /// Immediately stops capture, unregisters `FrameArrived`, closes session & frame pool, and
    /// releases any buffered frame. Idempotent and safe to call before `Drop`.
    pub fn close(&mut self) {
        let drained = self.mailbox.close_and_drain();
        drop(drained);

        if is_process_shutting_down() {
            self.frame_arrived_token = None;
            self.session = None;
            self.frame_pool = None;
            self.item = None;
            self.direct3d_device = None;
            self.device = None;
            return;
        }

        let _com = MtaComGuard::enter();

        if let (Some(pool), Some(tok)) = (self.frame_pool.as_ref(), self.frame_arrived_token.take())
        {
            let _ = pool.RemoveFrameArrived(tok);
        }
        if let Some(session) = self.session.take() {
            let _ = session.Close();
        }
        if let Some(pool) = self.frame_pool.take() {
            let _ = pool.Close();
        }
        self.item = None;
        self.direct3d_device = None;
        self.device = None;
    }
}

impl Drop for LiveWindowCapture {
    fn drop(&mut self) {
        self.close();
    }
}

/// Pure helper inspecting a mapped BGRA8 buffer (respecting `row_pitch`) for non-transparent,
/// non-zero visible RGB content (`a > 0 && (b | g | r) > 0`).
pub(crate) fn bgra_buffer_has_visible_content(
    bgra: &[u8],
    width: u32,
    height: u32,
    row_pitch: u32,
) -> bool {
    let Some(row_bytes) = (width as usize).checked_mul(4) else {
        return false;
    };
    let pitch = row_pitch as usize;
    if width == 0 || height == 0 || pitch < row_bytes {
        return false;
    }
    let Some(min_len) = (height as usize)
        .checked_sub(1)
        .and_then(|r| r.checked_mul(pitch))
        .and_then(|off| off.checked_add(row_bytes))
    else {
        return false;
    };
    if bgra.len() < min_len {
        return false;
    }

    for y in 0..(height as usize) {
        let row = &bgra[y * pitch..y * pitch + row_bytes];
        for px in row.as_chunks::<4>().0 {
            if px[3] > 0 && (px[0] > 0 || px[1] > 0 || px[2] > 0) {
                return true;
            }
        }
    }
    false
}

/// Pure helper returning `true` if any pixel in a tight BGRA8 buffer has non-zero alpha (`a > 0`).
fn bgra_buffer_has_any_alpha(bgra: &[u8]) -> bool {
    bgra.as_chunks::<4>().0.iter().any(|px| px[3] > 0)
}

fn create_staging_texture(
    device: &ID3D11Device,
    width: u32,
    height: u32,
    format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT,
) -> Option<ID3D11Texture2D> {
    let mut staging_opt = None;
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_STAGING,
        BindFlags: 0,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        MiscFlags: 0,
    };
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut staging_opt)) }.ok()?;
    staging_opt
}

/// Fast GPU-to-staging probe verifying whether `tex` contains visible non-transparent RGB pixels.
///
/// For windows larger than `128x128`, samples 5 interior `16x16` tiles (top-center titlebar,
/// center, upper-left, upper-right, lower-center) into a single `80x16` (`5 KB`) staging texture
/// so Path B `HandoffHold` can verify a non-empty WGC frame in sub-millisecond time even at 4K.
pub fn check_frame_has_visible_content(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    tex: &ID3D11Texture2D,
    width: u32,
    height: u32,
) -> bool {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    unsafe {
        tex.GetDesc(&mut desc);
    }
    let eff_w = width.min(desc.Width);
    let eff_h = height.min(desc.Height);
    if eff_w == 0 || eff_h == 0 {
        return false;
    }

    let format = if desc.Format.0 == 0 {
        DXGI_FORMAT_B8G8R8A8_UNORM
    } else {
        desc.Format
    };

    let (stage_w, stage_h, staging) = if eff_w <= 128 && eff_h <= 128 {
        let Some(st) = create_staging_texture(device, eff_w, eff_h, format) else {
            return false;
        };
        let src_box = D3D11_BOX {
            left: 0,
            top: 0,
            front: 0,
            right: eff_w,
            bottom: eff_h,
            back: 1,
        };
        unsafe {
            context.CopySubresourceRegion(&st, 0, 0, 0, 0, tex, 0, Some(&src_box));
        }
        (eff_w, eff_h, st)
    } else {
        let tile = PROBE_TILE_SIZE.min(eff_w).min(eff_h);
        let sw = tile * PROBE_TILE_COUNT;
        let sh = tile;
        let Some(st) = create_staging_texture(device, sw, sh, format) else {
            return false;
        };
        let max_x = eff_w - tile;
        let max_y = eff_h - tile;
        let origins = [
            // 1. Top-center titlebar / chrome strip (avoids 8px border)
            ((eff_w / 2).saturating_sub(tile / 2).min(max_x), (eff_h / 12).clamp(8, 24).min(max_y)),
            // 2. Center of window
            ((eff_w / 2).saturating_sub(tile / 2).min(max_x), (eff_h / 2).saturating_sub(tile / 2).min(max_y)),
            // 3. Upper-left quadrant
            ((eff_w / 4).min(max_x), (eff_h / 4).min(max_y)),
            // 4. Upper-right quadrant
            (((eff_w * 3) / 4).saturating_sub(tile).min(max_x), (eff_h / 4).min(max_y)),
            // 5. Lower-center quadrant
            ((eff_w / 2).saturating_sub(tile / 2).min(max_x), ((eff_h * 3) / 4).saturating_sub(tile).min(max_y)),
        ];
        for (idx, (ox, oy)) in origins.into_iter().enumerate() {
            let src_box = D3D11_BOX {
                left: ox,
                top: oy,
                front: 0,
                right: ox + tile,
                bottom: oy + tile,
                back: 1,
            };
            unsafe {
                context.CopySubresourceRegion(
                    &st,
                    0,
                    (idx as u32) * tile,
                    0,
                    0,
                    tex,
                    0,
                    Some(&src_box),
                );
            }
        }
        (sw, sh, st)
    };

    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    if unsafe { context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)) }.is_err() {
        return false;
    }

    let visible = if mapped.pData.is_null() {
        false
    } else {
        let pitch = mapped.RowPitch as usize;
        let total = (stage_h as usize).checked_mul(pitch);
        match total {
            Some(byte_len) if byte_len > 0 => {
                let slice =
                    unsafe { std::slice::from_raw_parts(mapped.pData.cast::<u8>(), byte_len) };
                bgra_buffer_has_visible_content(slice, stage_w, stage_h, mapped.RowPitch)
            }
            _ => false,
        }
    };

    unsafe {
        context.Unmap(&staging, 0);
    }
    visible
}

fn readback_cropped_bgra(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    tex: &ID3D11Texture2D,
    crop_x: u32,
    crop_y: u32,
    crop_w: u32,
    crop_h: u32,
) -> Option<Vec<u8>> {
    if crop_w == 0 || crop_h == 0 {
        return None;
    }
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    unsafe {
        tex.GetDesc(&mut desc);
    }
    if crop_x.checked_add(crop_w)? > desc.Width || crop_y.checked_add(crop_h)? > desc.Height {
        return None;
    }

    let format = if desc.Format.0 == 0 {
        DXGI_FORMAT_B8G8R8A8_UNORM
    } else {
        desc.Format
    };
    let staging = create_staging_texture(device, crop_w, crop_h, format)?;
    let src_box = D3D11_BOX {
        left: crop_x,
        top: crop_y,
        front: 0,
        right: crop_x + crop_w,
        bottom: crop_y + crop_h,
        back: 1,
    };
    unsafe {
        context.CopySubresourceRegion(&staging, 0, 0, 0, 0, tex, 0, Some(&src_box));
    }

    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    unsafe { context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)) }.ok()?;

    let row_bytes = (crop_w as usize).checked_mul(4);
    let out_len = row_bytes.and_then(|rb| rb.checked_mul(crop_h as usize));
    let pitch = mapped.RowPitch as usize;

    let result = match (row_bytes, out_len) {
        (Some(rb), Some(total)) if !mapped.pData.is_null() && pitch >= rb => {
            let mut out = vec![0u8; total];
            let src_base = mapped.pData.cast::<u8>();
            for y in 0..(crop_h as usize) {
                let src_row = unsafe { std::slice::from_raw_parts(src_base.add(y * pitch), rb) };
                out[y * rb..(y + 1) * rb].copy_from_slice(src_row);
            }
            Some(out)
        }
        _ => None,
    };

    unsafe {
        context.Unmap(&staging, 0);
    }
    result
}

/// Captures a single fresh WGC frame for `hwnd` within `timeout`, crops visible bounds via
/// `DWMWA_EXTENDED_FRAME_BOUNDS`, reads back tight opaque BGRA pixels via a D3D11 staging
/// texture, and immediately closes the WGC session & pool before returning.
pub fn capture_single_bgra_frame(hwnd: isize, timeout: Duration) -> Option<WindowBgraSnapshot> {
    capture_single_bgra_frame_with_device(hwnd, None, timeout)
}

/// Same as [`capture_single_bgra_frame`], optionally reusing an existing [`ID3D11Device`].
pub fn capture_single_bgra_frame_with_device(
    hwnd: isize,
    d3d_device: Option<&ID3D11Device>,
    timeout: Duration,
) -> Option<WindowBgraSnapshot> {
    if hwnd == 0 || timeout.is_zero() {
        return None;
    }
    let h = HWND(hwnd as *mut c_void);
    if !unsafe { IsWindow(Some(h)) }.as_bool() || unsafe { IsIconic(h) }.as_bool() {
        return None;
    }

    let _com = MtaComGuard::enter();
    let mut capture = LiveWindowCapture::start(hwnd, d3d_device).ok()?;
    let device = capture.d3d11_device()?.clone();
    let context = unsafe { device.GetImmediateContext() }.ok()?;

    let deadline = Instant::now() + timeout;
    let mut seen_seq = 0u64;
    let mut fallback_opaque_snap: Option<WindowBgraSnapshot> = None;
    let mut final_snap: Option<WindowBgraSnapshot> = None;

    loop {
        if let Some(frame) = capture.take_latest_frame() {
            seen_seq = frame.seq().max(seen_seq);
            if let Ok(tex) = frame.texture() {
                let (eff_w, eff_h) = frame.effective_texture_bounds();
                let (raw_rc, vis_rc) = query_window_raw_and_extended_rects(h).unwrap_or((
                    RECT {
                        left: 0,
                        top: 0,
                        right: eff_w as i32,
                        bottom: eff_h as i32,
                    },
                    RECT {
                        left: 0,
                        top: 0,
                        right: eff_w as i32,
                        bottom: eff_h as i32,
                    },
                ));
                let (crop_x, crop_y, crop_w, crop_h) =
                    compute_visible_crop(raw_rc, vis_rc, eff_w, eff_h)
                        .unwrap_or((0, 0, eff_w, eff_h));

                if let Some(mut bgra) =
                    readback_cropped_bgra(&device, &context, &tex, crop_x, crop_y, crop_w, crop_h)
                {
                    let row_pitch = crop_w.saturating_mul(4);
                    let has_visible =
                        bgra_buffer_has_visible_content(&bgra, crop_w, crop_h, row_pitch);
                    let has_alpha = has_visible || bgra_buffer_has_any_alpha(&bgra);

                    if has_alpha {
                        for px in bgra.as_chunks_mut::<4>().0 {
                            px[3] = 255;
                        }
                        let mut pid = 0u32;
                        unsafe {
                            let _ = GetWindowThreadProcessId(h, Some(&mut pid));
                        }
                        let is_maximized = unsafe { IsZoomed(h) }.as_bool();
                        let vis_w = vis_rc.right.saturating_sub(vis_rc.left);
                        let vis_h = vis_rc.bottom.saturating_sub(vis_rc.top);
                        let now_seq = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .map(|d| d.as_micros() as u64)
                            .unwrap_or(1);

                        let snap = WindowBgraSnapshot {
                            bgra,
                            width: crop_w,
                            height: crop_h,
                            x_px: vis_rc.left,
                            y_px: vis_rc.top,
                            w_px: if vis_w > 0 { vis_w } else { crop_w as i32 },
                            h_px: if vis_h > 0 { vis_h } else { crop_h as i32 },
                            pid,
                            is_maximized,
                            seq: now_seq,
                        };

                        if has_visible {
                            final_snap = Some(snap);
                            drop(tex);
                            drop(frame);
                            break;
                        }
                        fallback_opaque_snap = Some(snap);
                    }
                }
                drop(tex);
            }
            drop(frame);
        }

        if Instant::now() >= deadline {
            break;
        }
        if !capture.mailbox.wait_for_frame_until(seen_seq, deadline) {
            break;
        }
    }

    capture.close();
    final_snap.or(fallback_opaque_snap)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn compute_visible_crop_strips_win11_7px_invisible_border() {
        // Standard Win11 window: 7px invisible resize shadow on left, right, bottom; 0px on top.
        let raw = rect(100, 100, 914, 707); // 814x607
        let vis = rect(107, 100, 907, 700); // 800x600
        assert_eq!(compute_visible_crop(raw, vis, 814, 607), Some((7, 0, 800, 600)));
    }

    #[test]
    fn compute_visible_crop_handles_maximized_windows() {
        // Case 1: WGC delivers full GetWindowRect including 8px off-screen resize borders.
        let raw = rect(-8, 20, 1928, 1088); // 1936x1068
        let vis = rect(0, 28, 1920, 1080); // 1920x1052
        assert_eq!(
            compute_visible_crop(raw, vis, 1936, 1068),
            Some((8, 8, 1920, 1052))
        );

        // Case 2: WGC delivers an already extended-frame-trimmed surface matching vis_rc.
        assert_eq!(
            compute_visible_crop(raw, vis, 1920, 1052),
            Some((0, 0, 1920, 1052))
        );

        // Case 3: Borderless maximized window where raw == vis.
        let exact = rect(0, 28, 1920, 1080);
        assert_eq!(
            compute_visible_crop(exact, exact, 1920, 1052),
            Some((0, 0, 1920, 1052))
        );
    }

    #[test]
    fn compute_visible_crop_clamps_bounds_during_resize() {
        // Window grew faster than pool recreated: content is smaller than vis_rc.
        let raw = rect(100, 100, 1114, 907); // 1014x807
        let vis = rect(107, 100, 1107, 900); // 1000x800
        assert_eq!(
            compute_visible_crop(raw, vis, 500, 400),
            Some((7, 0, 493, 400))
        );

        // Custom chrome where vis.left < raw.left clamps crop origin cleanly to 0.
        let raw_small = rect(105, 105, 905, 705);
        let vis_wide = rect(100, 100, 910, 710);
        assert_eq!(
            compute_visible_crop(raw_small, vis_wide, 800, 600),
            Some((0, 0, 800, 600))
        );

        // Crop offset strictly beyond texture bounds yields None.
        let raw_off = rect(0, 0, 200, 200);
        let vis_off = rect(50, 50, 150, 150);
        assert_eq!(compute_visible_crop(raw_off, vis_off, 32, 32), None);
    }

    #[test]
    fn compute_visible_crop_rejects_invalid_rects() {
        assert_eq!(
            compute_visible_crop(rect(100, 100, 100, 500), rect(100, 100, 100, 500), 800, 600),
            None
        );
        assert_eq!(
            compute_visible_crop(rect(500, 100, 100, 500), rect(100, 100, 400, 400), 800, 600),
            None
        );
        assert_eq!(
            compute_visible_crop(rect(100, 100, 900, 700), rect(400, 400, 200, 200), 800, 600),
            None
        );
        assert_eq!(
            compute_visible_crop(rect(100, 100, 900, 700), rect(107, 100, 893, 693), 0, 600),
            None
        );
        assert_eq!(
            compute_visible_crop(rect(100, 100, 900, 700), rect(107, 100, 893, 693), 800, 0),
            None
        );
    }

    #[test]
    fn mailbox_overwrites_unconsumed_frames_and_advances_seq_monotonically() {
        let mb = LatestFrameMailbox::<u32>::new();
        assert_eq!(mb.frame_seq(), 0);
        assert_eq!(mb.last_size(), (0, 0));
        assert_eq!(mb.take_latest(), None);

        // Publish 1 -> empty slot, nothing displaced.
        let (seq1, disp1) = mb.publish(101, 800, 600);
        assert_eq!(seq1, Some(1));
        assert_eq!(disp1, None);
        assert_eq!(mb.frame_seq(), 1);
        assert_eq!(mb.last_size(), (800, 600));

        // Publish 2 before consuming 1 -> frame 101 returned outside lock for immediate Close/Drop.
        let (seq2, disp2) = mb.publish(202, 1024, 768);
        assert_eq!(seq2, Some(2));
        assert_eq!(disp2, Some(101));
        assert_eq!(mb.frame_seq(), 2);
        assert_eq!(mb.last_size(), (1024, 768));

        // Publish 3 -> frame 202 displaced.
        let (seq3, disp3) = mb.publish(303, 1280, 720);
        assert_eq!(seq3, Some(3));
        assert_eq!(disp3, Some(202));
        assert_eq!(mb.frame_seq(), 3);
        assert_eq!(mb.last_size(), (1280, 720));

        // Consumer gets only the freshest frame (303); second take returns None while seq stays 3.
        assert_eq!(mb.take_latest(), Some(303));
        assert_eq!(mb.take_latest(), None);
        assert_eq!(mb.frame_seq(), 3);

        // Publish 4 then close_and_drain returns 404 and rejects subsequent publishes.
        let (seq4, disp4) = mb.publish(404, 1920, 1080);
        assert_eq!(seq4, Some(4));
        assert_eq!(disp4, None);
        assert_eq!(mb.close_and_drain(), Some(404));
        assert!(mb.is_closed());
        assert_eq!(mb.close_and_drain(), None);

        let (seq5, rejected) = mb.publish(505, 640, 480);
        assert_eq!(seq5, None);
        assert_eq!(rejected, Some(505));
        assert_eq!(mb.frame_seq(), 4);
    }

    #[test]
    fn bgra_visibility_probe_distinguishes_empty_black_and_visible_pixels() {
        // Transparent all-zero frame -> false.
        let empty = vec![0u8; 4 * 4 * 4];
        assert!(!bgra_buffer_has_visible_content(&empty, 4, 4, 16));

        // Opaque pitch-black frame (R=G=B=0, A=255) -> false.
        let mut pitch_black = vec![0u8; 4 * 4 * 4];
        for px in pitch_black.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
        assert!(!bgra_buffer_has_visible_content(&pitch_black, 4, 4, 16));

        // Non-zero RGB with alpha == 0 (transparent uncomposited garbage) -> false.
        let mut ghost = vec![0u8; 4 * 4 * 4];
        ghost[0] = 200;
        ghost[1] = 180;
        ghost[2] = 160;
        ghost[3] = 0;
        assert!(!bgra_buffer_has_visible_content(&ghost, 4, 4, 16));

        // Padded row_pitch (32 bytes per row for 4px = 16 bytes) with 1 visible pixel on row 2.
        let mut padded = vec![0u8; 4 * 32];
        // Put bright bytes in padding region of row 0 (must be ignored!).
        padded[16] = 255;
        padded[17] = 255;
        padded[18] = 255;
        padded[19] = 255;
        assert!(!bgra_buffer_has_visible_content(&padded, 4, 4, 32));

        // Put a real visible dark-theme pixel (#1E1E22, A=255) inside valid pixel columns of row 2.
        let off = 2 * 32 + 2 * 4;
        padded[off] = 0x22;
        padded[off + 1] = 0x1E;
        padded[off + 2] = 0x1E;
        padded[off + 3] = 0xFF;
        assert!(bgra_buffer_has_visible_content(&padded, 4, 4, 32));
    }

    #[test]
    fn start_and_single_capture_reject_zero_or_invalid_hwnd() {
        let err = LiveWindowCapture::start(0, None)
            .err()
            .expect("zero HWND must return Err");
        assert!(
            err.contains("HWND"),
            "expected descriptive HWND error, got: {err}"
        );

        let invalid_err = LiveWindowCapture::start(0x7FFF_0000_1234_isize, None)
            .err()
            .expect("invalid HWND must return Err");
        assert!(
            invalid_err.contains("HWND"),
            "expected descriptive invalid HWND error, got: {invalid_err}"
        );

        assert!(capture_single_bgra_frame(0, Duration::from_millis(50)).is_none());
    }

    #[test]
    fn d3d11_gpu_staging_probe_detects_empty_and_visible_textures() {
        use windows::Win32::Graphics::Direct3D11::{
            D3D11_BIND_SHADER_RESOURCE, D3D11_SUBRESOURCE_DATA, D3D11_USAGE_DEFAULT,
        };

        let (device, context) =
            create_bgra_d3d11_device().expect("D3D11 hardware or WARP device");

        let make_tex = |w: u32, h: u32, pixels: &[u8]| -> ID3D11Texture2D {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                ..Default::default()
            };
            let init = D3D11_SUBRESOURCE_DATA {
                pSysMem: pixels.as_ptr().cast(),
                SysMemPitch: w * 4,
                SysMemSlicePitch: 0,
            };
            let mut tex_opt = None;
            unsafe { device.CreateTexture2D(&desc, Some(&init), Some(&mut tex_opt)) }
                .expect("CreateTexture2D");
            tex_opt.expect("non-null texture")
        };

        // 1. Small 64x64 path: all-transparent -> false; visible pixel -> true.
        let mut small = vec![0u8; 64 * 64 * 4];
        let small_empty_tex = make_tex(64, 64, &small);
        assert!(!check_frame_has_visible_content(
            &device,
            &context,
            &small_empty_tex,
            64,
            64
        ));

        let mid = (32 * 64 + 32) * 4;
        small[mid] = 48;
        small[mid + 1] = 42;
        small[mid + 2] = 40;
        small[mid + 3] = 255;
        let small_vis_tex = make_tex(64, 64, &small);
        assert!(check_frame_has_visible_content(
            &device,
            &context,
            &small_vis_tex,
            64,
            64
        ));

        // 2. Large 1280x720 5-tile probe path: pitch-black opaque -> false; center tile pixel -> true.
        let mut large = vec![0u8; 1280 * 720 * 4];
        for px in large.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
        let large_black_tex = make_tex(1280, 720, &large);
        assert!(!check_frame_has_visible_content(
            &device,
            &context,
            &large_black_tex,
            1280,
            720
        ));

        let center = (360 * 1280 + 640) * 4;
        large[center] = 90;
        large[center + 1] = 90;
        large[center + 2] = 95;
        large[center + 3] = 255;
        let large_vis_tex = make_tex(1280, 720, &large);
        assert!(check_frame_has_visible_content(
            &device,
            &context,
            &large_vis_tex,
            1280,
            720
        ));
    }

    #[test]
    fn mailbox_wait_does_not_lose_wakeup_when_publish_or_close_precedes_arm() {
        // Reproduce the exact lost-wakeup window where `publish()` runs while `waiters == 0`
        // (leaving `*signal.lock == 0`) right before the consumer arms the waiter.
        let mb = LatestFrameMailbox::<u32>::new();
        let (seq, _) = mb.publish(42, 640, 480);
        assert_eq!(seq, Some(1));
        assert_eq!(*mb.signal.lock.lock().unwrap(), 0);

        let started = Instant::now();
        let woke = mb.wait_for_frame_until_armed(0, started + Duration::from_secs(2));
        assert!(woke, "armed wait must detect already-published frame immediately");
        assert!(
            started.elapsed() < Duration::from_millis(200),
            "armed wait stalled instead of waking immediately: {:?}",
            started.elapsed()
        );
        assert_eq!(mb.signal.waiters.load(Ordering::SeqCst), 0);
        assert_eq!(mb.take_latest(), Some(42));

        // Same race window for `close_and_drain()` firing before arming.
        let mb_closed = LatestFrameMailbox::<u32>::new();
        let _ = mb_closed.close_and_drain();
        assert_eq!(*mb_closed.signal.lock.lock().unwrap(), 0);

        let started_close = Instant::now();
        let woke_close =
            mb_closed.wait_for_frame_until_armed(0, started_close + Duration::from_secs(2));
        assert!(woke_close, "armed wait must detect closed mailbox immediately");
        assert!(
            started_close.elapsed() < Duration::from_millis(200),
            "armed wait on closed mailbox stalled: {:?}",
            started_close.elapsed()
        );
        assert_eq!(mb_closed.signal.waiters.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn mailbox_concurrent_publish_and_wait_never_loses_wakeup() {
        const ROUNDS: u64 = 150;
        let mb = Arc::new(LatestFrameMailbox::<u64>::new());
        let step_gate = Arc::new((Mutex::new(0u64), Condvar::new()));

        let mb_prod = Arc::clone(&mb);
        let gate_prod = Arc::clone(&step_gate);
        let producer = std::thread::spawn(move || {
            for round in 1..=ROUNDS {
                let mut g = gate_prod.0.lock().unwrap_or_else(|e| e.into_inner());
                while *g < round {
                    g = gate_prod.1.wait(g).unwrap_or_else(|e| e.into_inner());
                }
                drop(g);
                if round % 3 == 0 {
                    std::thread::yield_now();
                }
                let (_seq, displaced) = mb_prod.publish(round, 800, 600);
                let _ = displaced;
            }
        });

        let mut seen_seq = 0u64;
        for round in 1..=ROUNDS {
            {
                let mut g = step_gate.0.lock().unwrap_or_else(|e| e.into_inner());
                *g = round;
                step_gate.1.notify_all();
            }
            if round % 2 == 0 {
                std::thread::yield_now();
            }
            let woke = mb.wait_for_frame_until(seen_seq, Instant::now() + Duration::from_millis(500));
            assert!(woke, "lost wakeup on round {round} (seen_seq={seen_seq})");
            let (seq, val) = mb
                .take_latest_with_seq()
                .expect("frame must be present after wake");
            assert_eq!(seq, round);
            assert_eq!(val, round);
            seen_seq = seq;
        }

        producer.join().expect("producer thread joined cleanly");
        assert_eq!(mb.signal.waiters.load(Ordering::SeqCst), 0);
    }
}

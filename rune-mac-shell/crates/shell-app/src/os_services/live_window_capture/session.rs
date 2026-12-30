//! Active `Windows.Graphics.Capture` free-threaded capture session and the one-shot
//! single-frame BGRA capture path.

use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use shell_win32::{WindowBgraSnapshot, query_resting_normal_rect_px};
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{
    Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowThreadProcessId, IsIconic, IsWindow, IsZoomed,
};
use windows_core::{AgileReference, IInspectable};

use super::super::raii_handles::is_process_shutting_down;
use super::super::thread_pool::MtaComGuard;
use super::super::version::OsBuildInfo;
use super::d3d11::{
    create_bgra_d3d11_device, enable_d3d11_multithread, resolve_initial_pool_size,
    wrap_d3d11_as_winrt_device,
};
use super::frame::{
    AcquiredWgcFrame, compute_visible_crop, query_window_raw_and_extended_rects,
};
use super::mailbox::{LatestFrameMailbox, pack_size};
use super::readback::{
    bgra_buffer_has_any_alpha, bgra_buffer_has_visible_content, readback_cropped_bgra,
};

const WGC_PIXEL_FORMAT: DirectXPixelFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;
const WGC_BUFFER_COUNT: i32 = 2;

/// Non-blocking handle for an in-flight background [`LiveWindowCapture::start`] call on the MTA
/// thread pool, preventing WinRT/DWM capture-item initialization from stalling the Genie VBlank
/// compositor thread mid-animation.
pub struct PendingLiveWindowCapture {
    rx: std::sync::mpsc::Receiver<Result<SendWgcCapture, String>>,
}

struct SendWgcCapture(LiveWindowCapture);

// SAFETY: `LiveWindowCapture` is initialized under `MtaComGuard` (`COINIT_MULTITHREADED`) over a
// multithread-protected `ID3D11Device` (`SetMultithreadProtected(true)`) and free-threaded WGC
// objects (`Direct3D11CaptureFramePool::CreateFreeThreaded`), identical to `close_async`.
unsafe impl Send for SendWgcCapture {}

impl PendingLiveWindowCapture {
    /// Non-blocking poll returning `Some(Ok(cap))` / `Some(Err(err))` once MTA startup finishes,
    /// or `None` while still starting.
    pub fn try_take(&self) -> Option<Result<LiveWindowCapture, String>> {
        match self.rx.try_recv() {
            Ok(Ok(cap)) => Some(Ok(cap.0)),
            Ok(Err(err)) => Some(Err(err)),
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Some(Err("async WGC start worker disconnected".to_string()))
            }
        }
    }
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
    closed_token: Option<i64>,
    pub(super) mailbox: Arc<LatestFrameMailbox<AcquiredWgcFrame>>,
}

struct SendD3D11Device(ID3D11Device);

// SAFETY: `enable_d3d11_multithread` enables `ID3D10Multithread::SetMultithreadProtected(true)`
// before sending the cloned COM device interface to an MTA worker thread (`submit_mta` enters
// `MtaComGuard`), matching `LiveWindowCapture::close_async`.
unsafe impl Send for SendD3D11Device {}

impl LiveWindowCapture {
    /// Starts a free-threaded WGC capture session for `hwnd`.
    ///
    /// Pass `d3d_device = Some(genie_overlay.d3d11_device())` for zero-copy GPU texture sharing
    /// with `GpuGenieOverlay`, or `None` to create a dedicated temporary BGRA D3D11 device.
    pub fn start(hwnd: isize, d3d_device: Option<&ID3D11Device>) -> Result<Self, String> {
        Self::start_with_callbacks(hwnd, d3d_device, None, None)
    }

    /// Starts a free-threaded WGC capture session asynchronously on the OS MTA thread pool so the
    /// Genie VBlank compositor thread never stalls mid-animation on WinRT/DWM capture-item setup.
    pub fn start_async(
        hwnd: isize,
        d3d_device: Option<&ID3D11Device>,
    ) -> PendingLiveWindowCapture {
        let (tx, rx) = std::sync::mpsc::channel();
        if is_process_shutting_down() {
            let _ = tx.send(Err("process shutting down".to_string()));
            return PendingLiveWindowCapture { rx };
        }
        let shared_dev = d3d_device.map(|existing| {
            enable_d3d11_multithread(existing);
            SendD3D11Device(existing.clone())
        });
        super::super::thread_pool::submit_mta(move || {
            let dev_wrap = shared_dev;
            let res = Self::start(hwnd, dev_wrap.as_ref().map(|d| &d.0)).map(SendWgcCapture);
            let _ = tx.send(res);
        });
        PendingLiveWindowCapture { rx }
    }

    /// Starts a free-threaded WGC capture session with an optional lock-free arrival hook
    /// invoked immediately after publishing a new frame into the internal mailbox.
    pub fn start_with_notify(
        hwnd: isize,
        d3d_device: Option<&ID3D11Device>,
        on_frame: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Result<Self, String> {
        Self::start_with_callbacks(hwnd, d3d_device, on_frame, None)
    }

    /// Starts a free-threaded WGC capture session with both frame-arrival and `GraphicsCaptureItem::Closed`
    /// notifications (supporting immediate ghost cleanup across UIPI boundaries).
    pub fn start_with_callbacks(
        hwnd: isize,
        d3d_device: Option<&ID3D11Device>,
        on_frame: Option<Arc<dyn Fn() + Send + Sync>>,
        on_closed: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Result<Self, String> {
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
            None => create_bgra_d3d11_device()?.0,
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
        let closed_token = register_item_closed_handler(&item, &mailbox, on_closed);
        let token = match register_frame_arrived_handler(
            &frame_pool,
            &mailbox,
            agile_device,
            initial_size,
            on_frame,
        ) {
            Ok(tok) => tok,
            Err(e) => {
                if let Some(ctok) = closed_token {
                    let _ = item.RemoveClosed(ctok);
                }
                let _ = session.Close();
                let _ = frame_pool.Close();
                return Err(e);
            }
        };

        if let Err(e) = session.StartCapture() {
            let _ = frame_pool.RemoveFrameArrived(token);
            if let Some(ctok) = closed_token {
                let _ = item.RemoveClosed(ctok);
            }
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
            closed_token,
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
            self.closed_token = None;
            self.session = None;
            self.frame_pool = None;
            self.item = None;
            self.direct3d_device = None;
            self.device = None;
            return;
        }

        let _com = MtaComGuard::enter();

        if let (Some(item), Some(tok)) = (self.item.as_ref(), self.closed_token.take()) {
            let _ = item.RemoveClosed(tok);
        }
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

    /// Stops frame delivery synchronously (`close_and_drain`) and offloads WinRT `Close()` +
    /// COM interface release onto an MTA worker thread so render loops never stall on teardown.
    pub fn close_async(mut self) {
        let drained = self.mailbox.close_and_drain();
        drop(drained);
        if is_process_shutting_down() {
            self.close();
            return;
        }
        // SAFETY: `LiveWindowCapture` was initialized under `MtaComGuard` (`COINIT_MULTITHREADED`)
        // using multithread-enabled D3D11 + free-threaded WGC objects, and `submit_mta` enters
        // `MtaComGuard` before running `close()` / dropping them on an MTA worker thread.
        struct SendWgcClose(LiveWindowCapture);
        unsafe impl Send for SendWgcClose {}
        let send_cap = SendWgcClose(self);
        super::super::thread_pool::submit_mta(move || {
            let mut wrap = send_cap;
            wrap.0.close();
        });
    }
}

impl Drop for LiveWindowCapture {
    fn drop(&mut self) {
        self.close();
    }
}

fn register_item_closed_handler(
    item: &GraphicsCaptureItem,
    mailbox: &Arc<LatestFrameMailbox<AcquiredWgcFrame>>,
    on_closed: Option<Arc<dyn Fn() + Send + Sync>>,
) -> Option<i64> {
    let cb = on_closed?;
    let mailbox_cb = Arc::clone(mailbox);
    let handler = TypedEventHandler::<GraphicsCaptureItem, IInspectable>::new(move |_sender, _| {
        if !mailbox_cb.is_closed() && !is_process_shutting_down() {
            cb();
        }
        Ok(())
    });
    item.Closed(&handler).ok()
}

fn register_frame_arrived_handler(
    frame_pool: &Direct3D11CaptureFramePool,
    mailbox: &Arc<LatestFrameMailbox<AcquiredWgcFrame>>,
    agile_device: AgileReference<IDirect3DDevice>,
    initial_size: windows::Graphics::SizeInt32,
    on_frame: Option<Arc<dyn Fn() + Send + Sync>>,
) -> Result<i64, String> {
    let pool_size = Arc::new(AtomicU64::new(pack_size(
        initial_size.Width as u32,
        initial_size.Height as u32,
    )));
    let mailbox_cb = Arc::clone(mailbox);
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
            let (_assigned, displaced) = mailbox_cb.publish(acquired, width, height);
            drop(displaced);
            if let Some(cb) = &on_frame {
                cb();
            }
            let current_packed = pack_size(width, height);
            let prev_packed = pool_size.load(Ordering::Acquire);
            if current_packed != prev_packed
                && !mailbox_cb.is_closed()
                && let Ok(dev) = agile_device.resolve()
                && pool
                    .Recreate(&dev, WGC_PIXEL_FORMAT, WGC_BUFFER_COUNT, content_size)
                    .is_ok()
            {
                pool_size.store(current_packed, Ordering::Release);
            }
            Ok(())
        },
    );
    frame_pool
        .FrameArrived(&handler)
        .map_err(|e| format!("FrameArrived registration failed: {e}"))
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
                            normal_rect_px: query_resting_normal_rect_px(hwnd),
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

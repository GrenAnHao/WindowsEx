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
//!
//! Responsibility split:
//! - [`mailbox`]: lock-free latest-frame mailbox + `SeqCst` Dekker frame-wait handshake.
//! - [`d3d11`]: BGRA device creation, WinRT device wrapping, pool sizing, staging textures.
//! - [`frame`]: acquired frame handle + visible-crop geometry.
//! - [`readback`]: BGRA visibility probing + tight GPU-to-CPU readback.
//! - [`downscaler`]: GPU 4x4-supersampled crop-blit downscaler into compact RGBA8 thumbnails.
//! - [`session`]: active capture session + one-shot single-frame capture.

mod d3d11;
mod downscaler;
mod frame;
mod mailbox;
mod readback;
mod session;

pub use d3d11::create_shared_wgc_d3d11_device;
pub use downscaler::{WgcThumbnailDownscaler, compute_thumbnail_target_size};
pub use frame::{AcquiredWgcFrame, compute_visible_crop};
pub use readback::check_frame_has_visible_content;
pub use session::{
    LiveWindowCapture, PendingLiveWindowCapture, capture_single_bgra_frame,
    capture_single_bgra_frame_with_device,
};

// Items shared with the test module (crate/super-visible, not part of the public API).
#[cfg(test)]
use d3d11::create_bgra_d3d11_device;
#[cfg(test)]
use mailbox::LatestFrameMailbox;
#[cfg(test)]
use readback::bgra_buffer_has_visible_content;
#[cfg(test)]
use std::sync::atomic::Ordering;
#[cfg(test)]
use std::sync::{Arc, Condvar, Mutex};
#[cfg(test)]
use std::time::{Duration, Instant};
#[cfg(test)]
use windows::Win32::Foundation::RECT;
#[cfg(test)]
use windows::Win32::Graphics::Direct3D11::{D3D11_TEXTURE2D_DESC, ID3D11Texture2D};
#[cfg(test)]
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};

#[cfg(test)]
mod tests;

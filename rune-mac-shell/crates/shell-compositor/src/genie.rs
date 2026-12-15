//! Hardware-accelerated GPU VSync Genie minimize & restore overlay.
//!
//! Uses D3D11 + 4x MSAA + `IDXGISwapChain1` (`CreateSwapChainForComposition`) +
//! `IDCompositionDevice` over an `HTTRANSPARENT | WS_EX_NOREDIRECTIONBITMAP` click-through HWND,
//! paced via `DwmGetCompositionTimingInfo` VBlank steps and immediately releasing GPU buffers
//! (`ResizeBuffers(0, 1, 1)`) when each transition ends.

mod compositor;
mod d3d11_pipeline;
mod geometry;
mod handoff;
mod overlay;
mod pacing;
mod placeholder;
mod playback;
mod pool;
mod slot_surface;
mod window;

pub use compositor::{GenieSlotOpenParams, GpuGenieCompositor};
pub use geometry::{
    GENIE_MESH_ROWS, GenieAnimationStyle, GenieLook, GenieRect, compute_animation_alpha,
    compute_animation_mesh_rows_into, compute_fade_mesh_rows_into, compute_genie_mesh_rows,
    compute_genie_mesh_rows_into, compute_scale_mesh_rows_into, eval_genie_asymmetric_bezier,
};
pub use handoff::{
    GenieAnimationCallbacks, GenieHandoffCallback, GenieHandoffReadyPoll, GenieHandoffStrategy,
    GenieLiveFramePoll, GenieSessionController, GenieSessionFrame, GenieSessionStep,
    HANDOFF_HOLD_DWM_ACRYLIC_COVER_MS, HandoffHoldConfig, HandoffHoldFsm, HandoffPhase,
    HandoffReleaseReason, LiveTextureUpdate,
};
pub use overlay::GpuGenieOverlay;
pub use pacing::{compute_genie_wall_progress, query_next_vblank_s, wait_next_vblank};
pub use placeholder::synthesize_genie_placeholder_bgra;
pub use pool::{MAX_CONCURRENT_GENIE_SLOTS, select_fastest_refresh_period_s};
pub use window::{GENIE_OVERLAY_EX_STYLE_BITS, genie_overlay_ex_style};

#[cfg(test)]
#[allow(unused_imports)]
use d3d11_pipeline::{SWAPCHAIN_FORMAT, resolve_texture_crop};
#[cfg(test)]
#[allow(unused_imports)]
use geometry::smoothstep;
#[cfg(test)]
#[allow(unused_imports)]
use windows::Win32::Graphics::Direct3D10::ID3D10Multithread;
#[cfg(test)]
#[allow(unused_imports)]
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_SHADER_RESOURCE, D3D11_MAPPED_SUBRESOURCE, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, ID3D11Texture2D,
};
#[cfg(test)]
#[allow(unused_imports)]
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
#[cfg(test)]
#[allow(unused_imports)]
use windows::Win32::UI::WindowsAndMessaging::{
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT,
};
#[cfg(test)]
#[allow(unused_imports)]
use windows_core::Interface;

#[cfg(test)]
mod tests;

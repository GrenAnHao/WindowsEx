//! [`GpuGenieOverlay`] single-session GPU Genie overlay built atop the shared
//! [`GenieGpuPipeline`] and lightweight [`GenieSlotSurface`].

use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D};

use crate::Result;

use super::d3d11_pipeline::GenieGpuPipeline;
use super::geometry::GenieLook;
use super::slot_surface::GenieSlotSurface;

/// Hardware-accelerated D3D11 + DirectComposition GPU overlay rendering Genie window minimization
/// and restoration, with 4x MSAA, Win11 rounded-corner SDF shadow, and explicit VRAM release.
///
/// Built atop the same shared [`GenieGpuPipeline`] and lightweight [`GenieSlotSurface`] used by
/// [`super::GpuGenieCompositor`], preserving the full single-session API and test invariants.
pub struct GpuGenieOverlay {
    pub(super) pipeline: GenieGpuPipeline,
    pub(super) surface: GenieSlotSurface,
}

impl GpuGenieOverlay {
    /// Creates a lazy, click-through D3D11 + DirectComposition Genie overlay window on the
    /// calling STA worker thread (starts `SW_HIDE` with `1x1` minimum buffers).
    pub fn new() -> Result<Self> {
        let pipeline = GenieGpuPipeline::new()?;
        let surface = GenieSlotSurface::new(&pipeline)?;
        Ok(Self { pipeline, surface })
    }

    /// Returns the underlying D3D11 hardware device (with `ID3D10Multithread` protection enabled)
    /// so `Windows.Graphics.Capture` frame pools can bind zero-copy to this exact GPU device.
    #[inline]
    pub fn d3d11_device(&self) -> &ID3D11Device {
        &self.pipeline.dev
    }

    /// Returns the immediate D3D11 device context backing this Genie overlay.
    #[inline]
    pub fn d3d11_context(&self) -> &ID3D11DeviceContext {
        &self.pipeline.ctx
    }

    /// Returns the `(width, height)` in pixels of the currently active Genie sheet texture, if any.
    #[inline]
    pub fn active_texture_size(&self) -> Option<(u32, u32)> {
        self.surface.active_texture_size()
    }

    pub(super) fn ensure_overlay_z_order(&self, insert_after_hwnd: isize) {
        self.surface.ensure_z_order(insert_after_hwnd);
    }

    pub(super) fn set_area(
        &mut self,
        x: i32,
        y: i32,
        w: u32,
        h: u32,
        insert_after_hwnd: isize,
    ) -> Result<()> {
        self.surface
            .set_area(&self.pipeline, x, y, w, h, insert_after_hwnd)
    }

    pub(super) fn pump_messages(&self) {
        self.pipeline.pump_hwnd_messages(self.surface.hwnd);
    }

    pub(super) fn reveal_overlay_frame0(&self, insert_after_hwnd: isize) {
        self.surface
            .reveal_frame0(&self.pipeline, insert_after_hwnd);
    }

    /// Zero-flicker GPU-to-GPU texture hot-swap from a live D3D11 surface (e.g., WGC frame) on
    /// this overlay's [`ID3D11Device`].
    pub fn update_texture_from_d3d11(
        &mut self,
        src: &ID3D11Texture2D,
        crop: Option<(u32, u32, u32, u32)>,
    ) -> Result<()> {
        self.surface
            .update_texture_from_d3d11(&self.pipeline, src, crop)
    }

    /// Uploads a CPU-side `B8G8R8A8` pixel buffer into the active Genie texture, reusing the
    /// underlying mipmapped D3D11 texture when `(w, h)` matches the previous upload.
    pub fn update_texture_bgra(&mut self, bgra: &[u8], w: u32, h: u32) -> Result<()> {
        self.surface
            .update_texture_bgra(&self.pipeline, bgra, w, h)
    }

    pub(super) fn draw_active_frame(
        &self,
        rows: &[(f64, f64, f64)],
        look: GenieLook,
        origin: (f64, f64),
        alpha: f32,
    ) -> Result<()> {
        self.surface
            .draw_active_frame(&self.pipeline, rows, look, origin, alpha)
    }

    /// Pins the current active texture (the pre-minimize snapshot at `t = 1.0`) as the opaque
    /// underlay for the Path B restore hold and vacates the live slot so the first live WGC poll
    /// hot-swaps `active_texture` cleanly. Returns `true` when an underlay is available.
    pub fn begin_live_underlay(&mut self) -> bool {
        self.surface.begin_live_underlay()
    }

    /// Ends the Path B hold: live frames are drawn plain again (underlay texture is retained
    /// until [`Self::release_buffers`]).
    pub fn end_live_underlay(&mut self) {
        self.surface.end_live_underlay();
    }

    /// `true` while live WGC frames are being composited over the opaque underlay.
    #[inline]
    pub fn live_underlay_active(&self) -> bool {
        self.surface.live_underlay_active()
    }

    /// `true` when a live WGC frame has already been hot-swapped into the sheet.
    #[inline]
    pub fn has_live_texture(&self) -> bool {
        self.surface.has_live_texture()
    }

    /// Draws one hold / dissolve frame: the live WGC frame (over the opaque underlay) when one
    /// has arrived, otherwise the underlay snapshot itself at full opacity.
    pub(super) fn draw_hold_frame(
        &self,
        rows: &[(f64, f64, f64)],
        look: GenieLook,
        origin: (f64, f64),
        alpha: f32,
    ) -> Result<()> {
        self.surface
            .draw_hold_frame(&self.pipeline, rows, look, origin, alpha)
    }

    /// Shrinks swapchain back buffers to `1x1` and releases the MSAA target and active sheet
    /// texture after every animation.
    pub fn release_buffers(&mut self) {
        self.surface.release_buffers(&self.pipeline);
    }
}

impl Drop for GpuGenieOverlay {
    fn drop(&mut self) {
        self.surface.hide_and_release(&self.pipeline);
    }
}

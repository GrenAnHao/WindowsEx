//! [`GpuGenieOverlay`] resource management, texture uploads, MSAA mesh draw, and VRAM release.

use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND};
use windows::Win32::Graphics::Direct3D::D3D11_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BOX, D3D11_MAP_WRITE_DISCARD,
    D3D11_MAPPED_SUBRESOURCE, D3D11_RESOURCE_MISC_GENERATE_MIPS, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, D3D11_VIEWPORT, ID3D11BlendState, ID3D11Buffer, ID3D11Device,
    ID3D11DeviceContext, ID3D11InputLayout, ID3D11PixelShader, ID3D11RasterizerState,
    ID3D11RenderTargetView, ID3D11SamplerState, ID3D11ShaderResourceView, ID3D11Texture2D,
    ID3D11VertexShader,
};
use windows::Win32::Graphics::DirectComposition::{
    IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_PRESENT, DXGI_SWAP_CHAIN_FLAG, IDXGISwapChain1,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, GW_HWNDPREV, GetWindow,
    GetWindowThreadProcessId, HMENU, IsWindowVisible, LWA_ALPHA, MSG, PM_REMOVE, PeekMessageW,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetLayeredWindowAttributes, SetWindowPos, WS_POPUP,
};
use windows_core::w;

use crate::{CompositorError, Result};

use super::d3d11_pipeline::{
    GenieTexture, MSAA_SAMPLES, SWAPCHAIN_FORMAT, create_composition_swapchain,
    create_d3d11_device_and_context, create_pipeline_states, resolve_texture_crop,
};
use super::geometry::GenieLook;
use super::window::{ensure_genie_window_class, genie_overlay_ex_style, resolve_overlay_z_after};

fn is_overlay_above_external_windows(hwnd: HWND) -> bool {
    let self_pid = unsafe { GetCurrentProcessId() };
    let mut cur = hwnd;
    for _ in 0..8 {
        let Ok(prev) = (unsafe { GetWindow(cur, GW_HWNDPREV) }) else {
            break;
        };
        if prev.0.is_null() || prev == cur || prev == hwnd {
            break;
        }
        cur = prev;
        if unsafe { !IsWindowVisible(prev).as_bool() } {
            continue;
        }
        let mut pid = 0u32;
        unsafe {
            let _ = GetWindowThreadProcessId(prev, Some(&mut pid));
        }
        if pid != 0 && pid == self_pid {
            continue;
        }
        return false;
    }
    true
}

/// Hardware-accelerated D3D11 + DirectComposition GPU overlay rendering Genie window minimization
/// and restoration, with 4x MSAA, Win11 rounded-corner SDF shadow, and explicit VRAM release.
pub struct GpuGenieOverlay {
    pub(super) hwnd: HWND,
    pub(super) dev: ID3D11Device,
    pub(super) ctx: ID3D11DeviceContext,
    pub(super) swap: IDXGISwapChain1,
    pub(super) _dcomp: IDCompositionDevice,
    pub(super) _target: IDCompositionTarget,
    pub(super) _visual: IDCompositionVisual,
    pub(super) vs: ID3D11VertexShader,
    pub(super) ps: ID3D11PixelShader,
    pub(super) layout: ID3D11InputLayout,
    pub(super) vbuf: ID3D11Buffer,
    pub(super) cbuf: ID3D11Buffer,
    pub(super) sampler: ID3D11SamplerState,
    pub(super) raster: ID3D11RasterizerState,
    pub(super) blend: ID3D11BlendState,
    pub(super) size: (u32, u32),
    pub(super) msaa: Option<(ID3D11Texture2D, ID3D11RenderTargetView)>,
    pub(super) active_texture: Option<GenieTexture>,
    /// Opaque underlay (the pre-minimize snapshot) used only during the Path B restore hold so
    /// live WGC frames with `alpha < 1.0` (Win11 HostBackdrop / Acrylic re-attach gap) are
    /// composited over solid pixels instead of bare wallpaper.
    pub(super) underlay_texture: Option<GenieTexture>,
    pub(super) live_underlay_enabled: bool,
}

impl GpuGenieOverlay {
    /// Creates a lazy, click-through D3D11 + DirectComposition Genie overlay window on the
    /// calling STA worker thread (starts `SW_HIDE` with `1x1` minimum buffers).
    pub fn new() -> Result<Self> {
        let hinst_mod = unsafe { GetModuleHandleW(None) }
            .map_err(|e| CompositorError::win32("GetModuleHandleW", e.to_string()))?;
        let hinst: HINSTANCE = hinst_mod.into();
        ensure_genie_window_class(hinst);

        let hwnd = unsafe {
            CreateWindowExW(
                genie_overlay_ex_style(),
                w!("RuneMacShellGenieGpu"),
                w!("Rune Genie Overlay"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                Some(HWND::default()),
                Some(HMENU::default()),
                Some(hinst),
                None,
            )
        }
        .map_err(|e| CompositorError::win32("CreateWindowExW(Genie)", e.to_string()))?;

        unsafe {
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
        }

        match unsafe { Self::build(hwnd) } {
            Ok(overlay) => Ok(overlay),
            Err(err) => {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                Err(err)
            }
        }
    }

    unsafe fn build(hwnd: HWND) -> Result<Self> {
        let (dev, ctx) = unsafe { create_d3d11_device_and_context() }?;
        let (swap, dcomp, target, visual) = unsafe { create_composition_swapchain(hwnd, &dev) }?;
        let pipeline = unsafe { create_pipeline_states(&dev) }?;

        Ok(Self {
            hwnd,
            dev,
            ctx,
            swap,
            _dcomp: dcomp,
            _target: target,
            _visual: visual,
            vs: pipeline.vs,
            ps: pipeline.ps,
            layout: pipeline.layout,
            vbuf: pipeline.vbuf,
            cbuf: pipeline.cbuf,
            sampler: pipeline.sampler,
            raster: pipeline.raster,
            blend: pipeline.blend,
            size: (8, 8),
            msaa: None,
            active_texture: None,
            underlay_texture: None,
            live_underlay_enabled: false,
        })
    }

    /// Returns the underlying D3D11 hardware device (with `ID3D10Multithread` protection enabled)
    /// so `Windows.Graphics.Capture` frame pools can bind zero-copy to this exact GPU device.
    #[inline]
    pub fn d3d11_device(&self) -> &ID3D11Device {
        &self.dev
    }

    /// Returns the immediate D3D11 device context backing this Genie overlay.
    #[inline]
    pub fn d3d11_context(&self) -> &ID3D11DeviceContext {
        &self.ctx
    }

    /// Returns the `(width, height)` in pixels of the currently active Genie sheet texture, if any.
    #[inline]
    pub fn active_texture_size(&self) -> Option<(u32, u32)> {
        self.active_texture
            .as_ref()
            .map(|tex| (tex.width, tex.height))
    }

    pub(super) fn ensure_overlay_z_order(&self, insert_after_hwnd: isize) {
        if insert_after_hwnd == 0 && is_overlay_above_external_windows(self.hwnd) {
            return;
        }
        let z_after = resolve_overlay_z_after(insert_after_hwnd);
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(z_after),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }

    pub(super) fn set_area(
        &mut self,
        x: i32,
        y: i32,
        w: u32,
        h: u32,
        insert_after_hwnd: isize,
    ) -> Result<()> {
        let width = w.max(8);
        let height = h.max(8);
        unsafe {
            let z_after = resolve_overlay_z_after(insert_after_hwnd);
            SetWindowPos(
                self.hwnd,
                Some(z_after),
                x,
                y,
                width as i32,
                height as i32,
                SWP_NOACTIVATE,
            )
            .map_err(|e| CompositorError::win32("SetWindowPos(Genie)", e.to_string()))?;

            if self.size != (width, height) || self.msaa.is_none() {
                self.ctx.OMSetRenderTargets(None, None);
                self.msaa = None;
                self.swap
                    .ResizeBuffers(0, width, height, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))
                    .map_err(|e| CompositorError::win32("ResizeBuffers(Genie)", e.to_string()))?;

                let mut tex_opt = None;
                self.dev
                    .CreateTexture2D(
                        &D3D11_TEXTURE2D_DESC {
                            Width: width,
                            Height: height,
                            MipLevels: 1,
                            ArraySize: 1,
                            Format: SWAPCHAIN_FORMAT,
                            SampleDesc: DXGI_SAMPLE_DESC {
                                Count: MSAA_SAMPLES,
                                Quality: 0,
                            },
                            Usage: D3D11_USAGE_DEFAULT,
                            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                            ..Default::default()
                        },
                        None,
                        Some(&mut tex_opt),
                    )
                    .map_err(|e| CompositorError::win32("CreateTexture2D(MSAA)", e.to_string()))?;
                let tex = tex_opt
                    .ok_or_else(|| CompositorError::win32("CreateTexture2D(MSAA)", "null"))?;
                let mut rtv_opt = None;
                self.dev
                    .CreateRenderTargetView(&tex, None, Some(&mut rtv_opt))
                    .map_err(|e| {
                        CompositorError::win32("CreateRenderTargetView(MSAA)", e.to_string())
                    })?;
                let rtv = rtv_opt
                    .ok_or_else(|| CompositorError::win32("CreateRenderTargetView", "null"))?;
                self.msaa = Some((tex, rtv));
                self.size = (width, height);
                let _ = self._dcomp.Commit();
            }
        }
        self.pump_messages();
        Ok(())
    }

    pub(super) fn pump_messages(&self) {
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&msg);
            }
        }
    }

    fn ensure_active_texture(&mut self, w: u32, h: u32) -> Result<()> {
        if w == 0 || h == 0 {
            return Err(CompositorError::win32(
                "GenieTexture",
                "texture width and height must be non-zero",
            ));
        }
        if let Some(existing) = self.active_texture.as_ref()
            && existing.width == w
            && existing.height == h
        {
            return Ok(());
        }

        let mut tex_opt = None;
        unsafe {
            self.dev.CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
                    Width: w,
                    Height: h,
                    MipLevels: 0,
                    ArraySize: 1,
                    Format: SWAPCHAIN_FORMAT,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
                    MiscFlags: D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut tex_opt),
            )
        }
        .map_err(|e| CompositorError::win32("CreateTexture2D(GenieActive)", e.to_string()))?;
        let tex = tex_opt
            .ok_or_else(|| CompositorError::win32("CreateTexture2D(GenieActive)", "null"))?;

        let mut srv_opt = None;
        unsafe { self.dev.CreateShaderResourceView(&tex, None, Some(&mut srv_opt)) }
            .map_err(|e| CompositorError::win32("CreateShaderResourceView", e.to_string()))?;
        let srv =
            srv_opt.ok_or_else(|| CompositorError::win32("CreateShaderResourceView", "null"))?;

        self.active_texture = Some(GenieTexture {
            tex,
            srv,
            width: w,
            height: h,
        });
        Ok(())
    }

    /// Zero-flicker GPU-to-GPU texture hot-swap from a live D3D11 surface (e.g., WGC frame) on
    /// this overlay's [`ID3D11Device`].
    ///
    /// Allocates or reuses an internal mipmapped `DXGI_FORMAT_B8G8R8A8_UNORM` texture sized to
    /// the cropped `(w, h)` (recreating ONLY when dimensions change), executes
    /// `CopySubresourceRegion` into mip level 0 at `(0, 0)`, and runs `GenerateMips` so the very
    /// next rendered frame samples the updated live surface seamlessly.
    pub fn update_texture_from_d3d11(
        &mut self,
        src: &ID3D11Texture2D,
        crop: Option<(u32, u32, u32, u32)>,
    ) -> Result<()> {
        let mut src_desc = D3D11_TEXTURE2D_DESC::default();
        unsafe {
            src.GetDesc(&mut src_desc);
        }
        if src_desc.SampleDesc.Count > 1 {
            return Err(CompositorError::win32(
                "update_texture_from_d3d11",
                "multisampled source texture is not supported",
            ));
        }
        let Some((cx, cy, cw, ch)) = resolve_texture_crop(src_desc.Width, src_desc.Height, crop)
        else {
            return Err(CompositorError::win32(
                "update_texture_from_d3d11",
                "crop rect is empty or outside source texture bounds",
            ));
        };

        self.ensure_active_texture(cw, ch)?;
        let active = self
            .active_texture
            .as_ref()
            .ok_or_else(|| CompositorError::win32("GenieTexture", "missing active texture"))?;
        let src_box = D3D11_BOX {
            left: cx,
            top: cy,
            front: 0,
            right: cx + cw,
            bottom: cy + ch,
            back: 1,
        };
        unsafe {
            self.ctx.PSSetShaderResources(0, Some(&[None]));
            self.ctx
                .CopySubresourceRegion(&active.tex, 0, 0, 0, 0, src, 0, Some(&src_box));
            self.ctx.GenerateMips(&active.srv);
        }
        Ok(())
    }

    /// Uploads a CPU-side `B8G8R8A8` pixel buffer into the active Genie texture, reusing the
    /// underlying mipmapped D3D11 texture when `(w, h)` matches the previous upload.
    pub fn update_texture_bgra(&mut self, bgra: &[u8], w: u32, h: u32) -> Result<()> {
        let required = (w as usize)
            .checked_mul(h as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or_else(|| CompositorError::win32("GenieTextureSize", "dimension overflow"))?;
        if w == 0 || h == 0 || bgra.len() < required {
            return Err(CompositorError::win32(
                "GenieTextureUpload",
                "invalid BGRA snapshot buffer",
            ));
        }

        self.ensure_active_texture(w, h)?;
        let active = self
            .active_texture
            .as_ref()
            .ok_or_else(|| CompositorError::win32("GenieTexture", "missing active texture"))?;
        unsafe {
            self.ctx.PSSetShaderResources(0, Some(&[None]));
            self.ctx
                .UpdateSubresource(&active.tex, 0, None, bgra.as_ptr().cast(), w * 4, 0);
            self.ctx.GenerateMips(&active.srv);
        }
        Ok(())
    }

    pub(super) fn draw_active_frame(
        &self,
        rows: &[(f64, f64, f64)],
        look: GenieLook,
        origin: (f64, f64),
        alpha: f32,
    ) -> Result<()> {
        let active = self.active_texture.as_ref().ok_or_else(|| {
            CompositorError::win32("GenieDraw", "no active Genie texture uploaded")
        })?;
        let underlay = self
            .live_underlay_enabled
            .then(|| self.underlay_texture.as_ref().map(|t| &t.srv))
            .flatten();
        let mix = if underlay.is_some() { 1.0 } else { 0.0 };
        self.draw_frame(&active.srv, underlay, mix, rows, look, origin, alpha)
    }

    /// Pins the current active texture (the pre-minimize snapshot at `t = 1.0`) as the opaque
    /// underlay for the Path B restore hold and vacates the live slot so the first live WGC poll
    /// hot-swaps `active_texture` cleanly. Returns `true` when an underlay is available.
    pub fn begin_live_underlay(&mut self) -> bool {
        if self.underlay_texture.is_none()
            && let Some(snapshot) = self.active_texture.take()
        {
            self.underlay_texture = Some(snapshot);
        }
        self.live_underlay_enabled = self.underlay_texture.is_some();
        self.live_underlay_enabled
    }

    /// Ends the Path B hold: live frames are drawn plain again (underlay texture is retained
    /// until [`Self::release_buffers`]).
    pub fn end_live_underlay(&mut self) {
        self.live_underlay_enabled = false;
    }

    /// `true` while live WGC frames are being composited over the opaque underlay.
    #[inline]
    pub fn live_underlay_active(&self) -> bool {
        self.live_underlay_enabled && self.underlay_texture.is_some()
    }

    /// `true` when a live WGC frame has already been hot-swapped into the sheet.
    #[inline]
    pub fn has_live_texture(&self) -> bool {
        self.active_texture.is_some()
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
        if self.active_texture.is_some() {
            return self.draw_active_frame(rows, look, origin, alpha);
        }
        if let Some(underlay) = self.underlay_texture.as_ref() {
            return self.draw_frame(&underlay.srv, None, 0.0, rows, look, origin, alpha);
        }
        Err(CompositorError::win32(
            "GenieDraw",
            "no active Genie texture uploaded",
        ))
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_frame(
        &self,
        srv: &ID3D11ShaderResourceView,
        underlay_srv: Option<&ID3D11ShaderResourceView>,
        underlay_mix: f32,
        rows: &[(f64, f64, f64)],
        look: GenieLook,
        origin: (f64, f64),
        alpha: f32,
    ) -> Result<()> {
        let Some((msaa_tex, rtv)) = self.msaa.as_ref() else {
            return Ok(());
        };
        if rows.len() < 2 {
            return Ok(());
        }
        let segs = (rows.len() - 1) as f32;
        unsafe {
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.ctx.OMSetBlendState(&self.blend, None, 0xffff_ffff);
            self.ctx.ClearRenderTargetView(rtv, &[0.0, 0.0, 0.0, 0.0]);
            self.ctx
                .OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
            self.ctx.RSSetViewports(Some(&[D3D11_VIEWPORT {
                Width: self.size.0 as f32,
                Height: self.size.1 as f32,
                MaxDepth: 1.0,
                ..Default::default()
            }]));
            self.ctx.RSSetState(&self.raster);
            self.ctx.IASetInputLayout(&self.layout);
            self.ctx
                .IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            let stride = 16u32;
            let offset = 0u32;
            self.ctx.IASetVertexBuffers(
                0,
                1,
                Some(&Some(self.vbuf.clone())),
                Some(&stride),
                Some(&offset),
            );
            self.ctx.VSSetShader(&self.vs, None);
            self.ctx
                .VSSetConstantBuffers(0, Some(&[Some(self.cbuf.clone())]));
            self.ctx.PSSetShader(&self.ps, None);
            self.ctx
                .PSSetConstantBuffers(0, Some(&[Some(self.cbuf.clone())]));
            self.ctx
                .PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));

            self.ctx
                .Map(&self.cbuf, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))
                .map_err(|e| CompositorError::win32("Map(cbuf)", e.to_string()))?;
            *(mapped.pData as *mut [f32; 12]) = [
                self.size.0 as f32,
                self.size.1 as f32,
                alpha.clamp(0.0, 1.0),
                look.radius,
                look.w,
                look.h,
                look.sigma.max(0.01),
                look.shadow,
                look.drop_y,
                0.0,
                0.0,
                underlay_mix.clamp(0.0, 1.0),
            ];
            self.ctx.Unmap(&self.cbuf, 0);

            let mu = look.margin / look.w.max(1.0);
            let mv = look.margin / look.h.max(1.0);
            self.ctx
                .Map(&self.vbuf, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))
                .map_err(|e| CompositorError::win32("Map(vbuf)", e.to_string()))?;
            let verts = std::slice::from_raw_parts_mut(mapped.pData as *mut [f32; 4], rows.len() * 2);
            for (i, &(left, right, y)) in rows.iter().enumerate() {
                let yy = (y - origin.1) as f32;
                let tv = -mv + (1.0 + 2.0 * mv) * (i as f32 / segs);
                verts[i * 2] = [(left - origin.0) as f32, yy, -mu, tv];
                verts[i * 2 + 1] = [(right - origin.0) as f32, yy, 1.0 + mu, tv];
            }
            self.ctx.Unmap(&self.vbuf, 0);

            self.ctx
                .PSSetShaderResources(0, Some(&[Some(srv.clone())]));
            // `t1` must always be bound (an unbound slot samples as 0 in release, but bind the
            // sheet itself when no underlay is active so `underlay_mix == 0` is a true no-op).
            let underlay_binding = underlay_srv.unwrap_or(srv).clone();
            self.ctx
                .PSSetShaderResources(1, Some(&[Some(underlay_binding)]));
            self.ctx.Draw((rows.len() * 2) as u32, 0);

            let back: ID3D11Texture2D = self
                .swap
                .GetBuffer(0)
                .map_err(|e| CompositorError::win32("SwapChain::GetBuffer", e.to_string()))?;
            self.ctx
                .ResolveSubresource(&back, 0, msaa_tex, 0, SWAPCHAIN_FORMAT);
            self.swap
                .Present(0, DXGI_PRESENT(0))
                .ok()
                .map_err(|e| CompositorError::win32("SwapChain::Present", e.to_string()))?;
        }
        Ok(())
    }

    /// Shrinks swapchain back buffers to `1x1` and releases the MSAA target and active sheet
    /// texture after every animation.
    pub fn release_buffers(&mut self) {
        unsafe {
            self.ctx.OMSetRenderTargets(None, None);
            self.msaa = None;
            self.active_texture = None;
            self.underlay_texture = None;
            self.live_underlay_enabled = false;
            self.ctx.ClearState();
            self.ctx.Flush();
            if self
                .swap
                .ResizeBuffers(0, 1, 1, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))
                .is_ok()
            {
                self.size = (1, 1);
            }
        }
    }
}

impl Drop for GpuGenieOverlay {
    fn drop(&mut self) {
        self.release_buffers();
        if !self.hwnd.0.is_null() {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
            self.hwnd = HWND::default();
        }
    }
}

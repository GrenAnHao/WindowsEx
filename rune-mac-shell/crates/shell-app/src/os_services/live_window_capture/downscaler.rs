//! GPU-accelerated D3D11 4x4-supersampled crop-blit downscaler converting full-resolution WGC
//! BGRA frames into compact straight-alpha RGBA8 thumbnails (`<= max_w x max_h`) before CPU
//! staging readback so live 4K previews never stall PCIe or burn CPU memory bandwidth.

use std::mem::size_of;
use std::ptr::copy_nonoverlapping;
use std::sync::OnceLock;

use shell_win32::{WindowBgraSnapshot, downscale_bgra_to_rgba_thumbnail};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::D3D11_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP;
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_CONSTANT_BUFFER, D3D11_BIND_RENDER_TARGET, D3D11_BOX, D3D11_BUFFER_DESC,
    D3D11_CPU_ACCESS_READ, D3D11_CPU_ACCESS_WRITE, D3D11_CULL_NONE, D3D11_FILL_SOLID,
    D3D11_FILTER_MIN_MAG_MIP_LINEAR, D3D11_MAP_READ, D3D11_MAP_WRITE_DISCARD,
    D3D11_MAPPED_SUBRESOURCE, D3D11_RASTERIZER_DESC, D3D11_SAMPLER_DESC,
    D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_DYNAMIC,
    D3D11_USAGE_STAGING, D3D11_VIEWPORT, ID3D11Buffer, ID3D11Device, ID3D11DeviceContext,
    ID3D11PixelShader, ID3D11RasterizerState, ID3D11RenderTargetView, ID3D11SamplerState,
    ID3D11Texture2D, ID3D11VertexShader,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
use windows_core::{PCSTR, s};

use super::frame::{AcquiredWgcFrame, compute_visible_crop, query_window_raw_and_extended_rects};
use super::readback::{bgra_buffer_has_any_alpha, readback_cropped_bgra};

const THUMB_BLIT_HLSL: &str = r#"
cbuffer CropUniforms : register(b0) {
    float4 uv_rect;      // (u0, v0, du, dv)
    float4 clamp_bounds; // (u_min, v_min, u_max, v_max) inset by 0.5 texel
};

Texture2D src_tex : register(t0);
SamplerState src_smp : register(s0);

struct VSOut {
    float4 pos : SV_POSITION;
    float2 uv : TEXCOORD0;
};

VSOut vs_main(uint vid : SV_VertexID) {
    float2 p = float2((vid == 1u || vid == 3u) ? 1.0 : 0.0, (vid >= 2u) ? 1.0 : 0.0);
    VSOut o;
    o.pos = float4(p.x * 2.0 - 1.0, 1.0 - p.y * 2.0, 0.0, 1.0);
    o.uv = p;
    return o;
}

float4 ps_main(VSOut i) : SV_TARGET {
    float2 base_uv = uv_rect.xy + i.uv * uv_rect.zw;
    float2 step_u = ddx(i.uv) * uv_rect.zw;
    float2 step_v = ddy(i.uv) * uv_rect.zw;
    float2 min_uv = clamp_bounds.xy;
    float2 max_uv = clamp_bounds.zw;

    float3 rgb_sum = float3(0.0, 0.0, 0.0);
    float max_a = 0.0;
    [unroll]
    for (int gy = 0; gy < 4; gy++) {
        float oy = (float(gy) - 1.5) * 0.25;
        [unroll]
        for (int gx = 0; gx < 4; gx++) {
            float ox = (float(gx) - 1.5) * 0.25;
            float2 suv = clamp(base_uv + step_u * ox + step_v * oy, min_uv, max_uv);
            float4 c = src_tex.Sample(src_smp, suv);
            rgb_sum += c.rgb;
            max_a = max(max_a, c.a);
        }
    }
    return float4(rgb_sum * (1.0 / 16.0), max_a > 0.002 ? 1.0 : 0.0);
}
"#;

#[repr(C)]
#[derive(Clone, Copy)]
struct CropUniforms {
    uv_rect: [f32; 4],
    clamp_bounds: [f32; 4],
}

/// Computes aspect-preserving thumbnail dimensions fitting within `max_w x max_h` without upscaling.
pub fn compute_thumbnail_target_size(
    src_w: u32,
    src_h: u32,
    max_w: u32,
    max_h: u32,
) -> Option<(u32, u32)> {
    if src_w == 0 || src_h == 0 || max_w == 0 || max_h == 0 {
        return None;
    }
    if src_w <= max_w && src_h <= max_h {
        return Some((src_w, src_h));
    }
    let scale = (max_w as f32 / src_w as f32).min(max_h as f32 / src_h as f32);
    let w = ((src_w as f32 * scale).round() as u32).clamp(1, max_w);
    let h = ((src_h as f32 * scale).round() as u32).clamp(1, max_h);
    Some((w, h))
}

fn compile_shader_bytecode(source: &str, entry: PCSTR, target: PCSTR) -> Result<Vec<u8>, String> {
    let mut blob = None;
    let mut err_blob = None;
    let hr = unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            None,
            None,
            None,
            entry,
            target,
            0,
            0,
            &mut blob,
            Some(&mut err_blob),
        )
    };
    if hr.is_err() {
        let msg = err_blob
            .map(|e| {
                let ptr = unsafe { e.GetBufferPointer() }.cast::<u8>();
                let len = unsafe { e.GetBufferSize() };
                if ptr.is_null() || len == 0 {
                    String::new()
                } else {
                    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
                    String::from_utf8_lossy(bytes).trim().to_string()
                }
            })
            .unwrap_or_default();
        return Err(format!("D3DCompile failed: {hr:?} {msg}"));
    }
    let b = blob.ok_or_else(|| "D3DCompile returned null blob".to_string())?;
    let ptr = unsafe { b.GetBufferPointer() }.cast::<u8>();
    let len = unsafe { b.GetBufferSize() };
    Ok(unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec())
}

struct CompiledThumbShaders {
    vs: Vec<u8>,
    ps: Vec<u8>,
}

fn cached_thumb_shader_bytecode() -> Result<&'static CompiledThumbShaders, String> {
    static THUMB_SHADER_BYTECODE: OnceLock<Result<CompiledThumbShaders, String>> = OnceLock::new();
    THUMB_SHADER_BYTECODE
        .get_or_init(|| {
            let vs = compile_shader_bytecode(THUMB_BLIT_HLSL, s!("vs_main"), s!("vs_4_0"))?;
            let ps = compile_shader_bytecode(THUMB_BLIT_HLSL, s!("ps_main"), s!("ps_4_0"))?;
            Ok(CompiledThumbShaders { vs, ps })
        })
        .as_ref()
        .map_err(Clone::clone)
}

fn create_pipeline_objects(
    device: &ID3D11Device,
) -> Result<
    (
        ID3D11VertexShader,
        ID3D11PixelShader,
        ID3D11SamplerState,
        ID3D11RasterizerState,
        ID3D11Buffer,
    ),
    String,
> {
    let shaders = cached_thumb_shader_bytecode()?;

    let mut vs_opt = None;
    unsafe { device.CreateVertexShader(&shaders.vs, None, Some(&mut vs_opt)) }
        .map_err(|e| format!("CreateVertexShader(thumb): {e}"))?;
    let vs = vs_opt.ok_or_else(|| "null thumb vertex shader".to_string())?;

    let mut ps_opt = None;
    unsafe { device.CreatePixelShader(&shaders.ps, None, Some(&mut ps_opt)) }
        .map_err(|e| format!("CreatePixelShader(thumb): {e}"))?;
    let ps = ps_opt.ok_or_else(|| "null thumb pixel shader".to_string())?;

    let smp_desc = D3D11_SAMPLER_DESC {
        Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
        AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
        AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
        AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
        MaxLOD: f32::MAX,
        ..Default::default()
    };
    let mut smp_opt = None;
    unsafe { device.CreateSamplerState(&smp_desc, Some(&mut smp_opt)) }
        .map_err(|e| format!("CreateSamplerState(thumb): {e}"))?;
    let sampler = smp_opt.ok_or_else(|| "null thumb sampler".to_string())?;

    let rast_desc = D3D11_RASTERIZER_DESC {
        FillMode: D3D11_FILL_SOLID,
        CullMode: D3D11_CULL_NONE,
        ScissorEnable: false.into(),
        DepthClipEnable: true.into(),
        ..Default::default()
    };
    let mut rast_opt = None;
    unsafe { device.CreateRasterizerState(&rast_desc, Some(&mut rast_opt)) }
        .map_err(|e| format!("CreateRasterizerState(thumb): {e}"))?;
    let raster = rast_opt.ok_or_else(|| "null thumb rasterizer".to_string())?;

    let cb_desc = D3D11_BUFFER_DESC {
        ByteWidth: size_of::<CropUniforms>() as u32,
        Usage: D3D11_USAGE_DYNAMIC,
        BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
        ..Default::default()
    };
    let mut cb_opt = None;
    unsafe { device.CreateBuffer(&cb_desc, None, Some(&mut cb_opt)) }
        .map_err(|e| format!("CreateBuffer(thumb cb): {e}"))?;
    let cb_crop = cb_opt.ok_or_else(|| "null thumb cb".to_string())?;

    Ok((vs, ps, sampler, raster, cb_crop))
}

fn build_crop_uniforms(
    tex_w: u32,
    tex_h: u32,
    crop_x: u32,
    crop_y: u32,
    crop_w: u32,
    crop_h: u32,
) -> CropUniforms {
    let inv_w = 1.0 / (tex_w.max(1) as f32);
    let inv_h = 1.0 / (tex_h.max(1) as f32);
    let u0 = crop_x as f32 * inv_w;
    let v0 = crop_y as f32 * inv_h;
    let du = (crop_w as f32 * inv_w).clamp(inv_w, 1.0 - u0);
    let dv = (crop_h as f32 * inv_h).clamp(inv_h, 1.0 - v0);
    let half_u = 0.5 * inv_w;
    let half_v = 0.5 * inv_h;
    let u_max = u0 + du;
    let v_max = v0 + dv;
    let clamp_u0 = if du > 2.0 * half_u { u0 + half_u } else { u0 };
    let clamp_u1 = if du > 2.0 * half_u {
        u_max - half_u
    } else {
        u_max
    };
    let clamp_v0 = if dv > 2.0 * half_v { v0 + half_v } else { v0 };
    let clamp_v1 = if dv > 2.0 * half_v {
        v_max - half_v
    } else {
        v_max
    };
    CropUniforms {
        uv_rect: [u0, v0, du, dv],
        clamp_bounds: [clamp_u0, clamp_v0, clamp_u1, clamp_v1],
    }
}

/// Persistent D3D11 thumbnail downscaler reusing one `max_w x max_h` `R8G8B8A8_UNORM` render
/// target and staging texture across every live WGC frame with zero per-frame GPU allocations.
pub struct WgcThumbnailDownscaler {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    max_w: u32,
    max_h: u32,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    sampler: ID3D11SamplerState,
    raster: ID3D11RasterizerState,
    cb_crop: ID3D11Buffer,
    rt_tex: ID3D11Texture2D,
    rtv: ID3D11RenderTargetView,
    staging_tex: ID3D11Texture2D,
}

impl WgcThumbnailDownscaler {
    /// Compiles the thumbnail crop-blit shader once and allocates persistent `max_w x max_h`
    /// RGBA8 render-target and CPU-readable staging textures on `device`.
    pub fn new(device: &ID3D11Device, max_w: u32, max_h: u32) -> Result<Self, String> {
        if max_w == 0 || max_h == 0 {
            return Err("thumbnail max dimensions must be non-zero".to_string());
        }
        let context = unsafe { device.GetImmediateContext() }
            .map_err(|e| format!("GetImmediateContext(thumb): {e}"))?;
        let (vs, ps, sampler, raster, cb_crop) = create_pipeline_objects(device)?;

        let rt_desc = D3D11_TEXTURE2D_DESC {
            Width: max_w,
            Height: max_h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            ..Default::default()
        };
        let mut rt_opt = None;
        unsafe { device.CreateTexture2D(&rt_desc, None, Some(&mut rt_opt)) }
            .map_err(|e| format!("CreateTexture2D(thumb rt): {e}"))?;
        let rt_tex = rt_opt.ok_or_else(|| "null thumb rt".to_string())?;

        let mut rtv_opt = None;
        unsafe { device.CreateRenderTargetView(&rt_tex, None, Some(&mut rtv_opt)) }
            .map_err(|e| format!("CreateRenderTargetView(thumb): {e}"))?;
        let rtv = rtv_opt.ok_or_else(|| "null thumb rtv".to_string())?;

        let st_desc = D3D11_TEXTURE2D_DESC {
            Width: max_w,
            Height: max_h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..Default::default()
        };
        let mut st_opt = None;
        unsafe { device.CreateTexture2D(&st_desc, None, Some(&mut st_opt)) }
            .map_err(|e| format!("CreateTexture2D(thumb staging): {e}"))?;
        let staging_tex = st_opt.ok_or_else(|| "null thumb staging".to_string())?;

        Ok(Self {
            device: device.clone(),
            context,
            max_w,
            max_h,
            vs,
            ps,
            sampler,
            raster,
            cb_crop,
            rt_tex,
            rtv,
            staging_tex,
        })
    }

    /// Crops `frame` to `hwnd`'s visible extended-frame bounds, GPU-downscales into `out_rgba`
    /// (`<= max_w x max_h` straight-alpha RGBA8), and returns `(dst_w, dst_h, vis_w_px)`.
    pub fn downscale_wgc_frame_into(
        &self,
        hwnd: isize,
        frame: &AcquiredWgcFrame,
        out_rgba: &mut Vec<u8>,
    ) -> Option<(u32, u32, i32)> {
        let src_tex = frame.texture().ok()?;
        let (eff_w, eff_h) = frame.effective_texture_bounds();
        let h = windows::Win32::Foundation::HWND(hwnd as *mut std::ffi::c_void);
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
            compute_visible_crop(raw_rc, vis_rc, eff_w, eff_h).unwrap_or((0, 0, eff_w, eff_h));
        let (dst_w, dst_h) =
            self.downscale_texture_crop_into(&src_tex, crop_x, crop_y, crop_w, crop_h, out_rgba)?;
        let vis_w = vis_rc.right.saturating_sub(vis_rc.left);
        Some((dst_w, dst_h, if vis_w > 0 { vis_w } else { crop_w as i32 }))
    }

    /// Crops `(crop_x, crop_y, crop_w, crop_h)` from `src_tex`, downscales on GPU into `rt_tex`,
    /// reads back only the active `dst_w x dst_h` RGBA8 region into `out_rgba`, and unbinds
    /// `src_tex` immediately so WGC buffers return to the pool without stalls.
    pub(super) fn downscale_texture_crop_into(
        &self,
        src_tex: &ID3D11Texture2D,
        crop_x: u32,
        crop_y: u32,
        crop_w: u32,
        crop_h: u32,
        out_rgba: &mut Vec<u8>,
    ) -> Option<(u32, u32)> {
        let mut src_desc = D3D11_TEXTURE2D_DESC::default();
        unsafe {
            src_tex.GetDesc(&mut src_desc);
        }
        if src_desc.Width == 0
            || src_desc.Height == 0
            || crop_x.checked_add(crop_w)? > src_desc.Width
            || crop_y.checked_add(crop_h)? > src_desc.Height
        {
            return None;
        }
        let (dst_w, dst_h) =
            compute_thumbnail_target_size(crop_w, crop_h, self.max_w, self.max_h)?;

        let mut src_srv_opt = None;
        if unsafe {
            self.device
                .CreateShaderResourceView(src_tex, None, Some(&mut src_srv_opt))
        }
        .is_err()
        {
            return self.fallback_cpu_downscale(
                src_tex,
                crop_x,
                crop_y,
                crop_w,
                crop_h,
                out_rgba,
            );
        }
        let Some(src_srv) = src_srv_opt else {
            return self.fallback_cpu_downscale(
                src_tex,
                crop_x,
                crop_y,
                crop_w,
                crop_h,
                out_rgba,
            );
        };

        let uniforms = build_crop_uniforms(
            src_desc.Width,
            src_desc.Height,
            crop_x,
            crop_y,
            crop_w,
            crop_h,
        );
        let ctx = &self.context;
        let vp = D3D11_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: dst_w as f32,
            Height: dst_h as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        unsafe {
            let mut mapped_cb = D3D11_MAPPED_SUBRESOURCE::default();
            if ctx
                .Map(&self.cb_crop, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped_cb))
                .is_err()
                || mapped_cb.pData.is_null()
            {
                return None;
            }
            copy_nonoverlapping(
                (&uniforms as *const CropUniforms).cast::<u8>(),
                mapped_cb.pData.cast::<u8>(),
                size_of::<CropUniforms>(),
            );
            ctx.Unmap(&self.cb_crop, 0);

            ctx.OMSetRenderTargets(Some(&[Some(self.rtv.clone())]), None);
            ctx.RSSetState(&self.raster);
            ctx.RSSetViewports(Some(&[vp]));
            ctx.OMSetBlendState(None, None, 0xFFFF_FFFF);
            ctx.IASetInputLayout(None);
            ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            ctx.VSSetShader(&self.vs, None);
            ctx.PSSetShader(&self.ps, None);
            ctx.PSSetConstantBuffers(0, Some(&[Some(self.cb_crop.clone())]));
            ctx.PSSetShaderResources(0, Some(&[Some(src_srv)]));
            ctx.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            ctx.Draw(4, 0);
            ctx.OMSetRenderTargets(None, None);
            ctx.PSSetShaderResources(0, Some(&[None]));
        }

        let src_box = D3D11_BOX {
            left: 0,
            top: 0,
            front: 0,
            right: dst_w,
            bottom: dst_h,
            back: 1,
        };
        unsafe {
            ctx.CopySubresourceRegion(&self.staging_tex, 0, 0, 0, 0, &self.rt_tex, 0, Some(&src_box));
        }

        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe { ctx.Map(&self.staging_tex, 0, D3D11_MAP_READ, 0, Some(&mut mapped)) }.ok()?;

        let row_bytes = (dst_w as usize).checked_mul(4);
        let total_bytes = row_bytes.and_then(|rb| rb.checked_mul(dst_h as usize));
        let pitch = mapped.RowPitch as usize;
        let copied = match (row_bytes, total_bytes) {
            (Some(rb), Some(total)) if !mapped.pData.is_null() && pitch >= rb => {
                out_rgba.resize(total, 0);
                let src_base = mapped.pData.cast::<u8>();
                for y in 0..(dst_h as usize) {
                    let src_row =
                        unsafe { std::slice::from_raw_parts(src_base.add(y * pitch), rb) };
                    out_rgba[y * rb..(y + 1) * rb].copy_from_slice(src_row);
                }
                Some((dst_w, dst_h))
            }
            _ => None,
        };
        unsafe {
            ctx.Unmap(&self.staging_tex, 0);
        }
        copied
    }

    fn fallback_cpu_downscale(
        &self,
        src_tex: &ID3D11Texture2D,
        crop_x: u32,
        crop_y: u32,
        crop_w: u32,
        crop_h: u32,
        out_rgba: &mut Vec<u8>,
    ) -> Option<(u32, u32)> {
        let bgra = readback_cropped_bgra(
            &self.device,
            &self.context,
            src_tex,
            crop_x,
            crop_y,
            crop_w,
            crop_h,
        )?;
        if !bgra_buffer_has_any_alpha(&bgra) {
            return None;
        }
        let snap = WindowBgraSnapshot {
            bgra,
            width: crop_w,
            height: crop_h,
            x_px: 0,
            y_px: 0,
            w_px: crop_w as i32,
            h_px: crop_h as i32,
            pid: 0,
            is_maximized: false,
            seq: 0,
            normal_rect_px: None,
        };
        let (dw, dh, rgba) = downscale_bgra_to_rgba_thumbnail(&snap, self.max_w, self.max_h)?;
        *out_rgba = rgba;
        Some((dw, dh))
    }
}

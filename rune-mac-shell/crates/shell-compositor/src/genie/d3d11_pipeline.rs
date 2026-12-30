//! D3D11 / DirectComposition device setup, HLSL shader compilation, pipeline states, and crop helpers.

use std::sync::OnceLock;

use windows::Win32::Foundation::{HINSTANCE, HWND};
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0,
};
use windows::Win32::Graphics::Direct3D10::ID3D10Multithread;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_CONSTANT_BUFFER, D3D11_BIND_VERTEX_BUFFER, D3D11_BLEND_DESC,
    D3D11_BLEND_INV_SRC_ALPHA, D3D11_BLEND_ONE, D3D11_BLEND_OP_ADD, D3D11_BUFFER_DESC,
    D3D11_COLOR_WRITE_ENABLE_ALL, D3D11_CPU_ACCESS_WRITE, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_CULL_NONE, D3D11_FILL_SOLID, D3D11_FILTER_MIN_MAG_MIP_LINEAR, D3D11_INPUT_ELEMENT_DESC,
    D3D11_INPUT_PER_VERTEX_DATA, D3D11_RASTERIZER_DESC, D3D11_RENDER_TARGET_BLEND_DESC,
    D3D11_SAMPLER_DESC, D3D11_SDK_VERSION, D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_USAGE_DYNAMIC,
    D3D11CreateDevice, ID3D11BlendState, ID3D11Buffer, ID3D11Device, ID3D11DeviceContext,
    ID3D11InputLayout, ID3D11PixelShader, ID3D11RasterizerState, ID3D11SamplerState,
    ID3D11ShaderResourceView, ID3D11Texture2D, ID3D11VertexShader,
};
use windows::Win32::Graphics::DirectComposition::{DCompositionCreateDevice, IDCompositionDevice};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R32G32_FLOAT,
};
use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGIFactory2};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, PostQuitMessage, WM_QUIT,
};
use windows_core::{Interface, PCSTR, s};

use crate::{CompositorError, Result};

use super::geometry::GENIE_MESH_ROWS;
use super::window::ensure_genie_window_class;

pub(super) const SWAPCHAIN_FORMAT: DXGI_FORMAT = DXGI_FORMAT_B8G8R8A8_UNORM;
pub(super) const MSAA_SAMPLES: u32 = 4;

const GENIE_HLSL: &str = r#"
cbuffer C : register(b0) {
    float2 size;
    float alpha;
    float radius;
    float2 win;
    float sigma;
    float shadow;
    float drop_y;
    float2 pad;
    // 1.0 during the Path B restore hold: live WGC pixels are composited OVER the opaque
    // pre-minimize snapshot (standard premultiplied "over": s.rgb + under * (1 - s.a)), so a
    // ~0.70-alpha HostBackdrop / Acrylic window never shows bare wallpaper through the cover.
    float underlay_mix;
};
struct VSIn {
    float2 pos : POSITION;
    float2 uv  : TEXCOORD;
};
struct PSIn {
    float4 pos : SV_POSITION;
    float2 uv  : TEXCOORD;
};
PSIn vs(VSIn v) {
    PSIn o;
    o.pos = float4(v.pos.x / size.x * 2.0 - 1.0, 1.0 - v.pos.y / size.y * 2.0, 0.0, 1.0);
    o.uv = v.uv;
    return o;
}
Texture2D tex : register(t0);
Texture2D underlay_tex : register(t1);
SamplerState smp : register(s0);
float sd_round_box(float2 p, float2 half_extents, float r) {
    float2 q = abs(p) - half_extents + r;
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
}
float4 ps(PSIn p) : SV_TARGET {
    float2 px = p.uv * win;
    float2 half_extents = win * 0.5;
    float d = sd_round_box(px - half_extents, half_extents, radius);
    float inside = saturate(0.5 - d / max(fwidth(d), 1e-4));
    float4 s = tex.Sample(smp, saturate(p.uv));
    float4 under = underlay_tex.Sample(smp, saturate(p.uv));
    float under_w = (1.0 - s.a) * underlay_mix;
    float3 color = s.rgb + under.rgb * under_w;
    float src_a = saturate(s.a + under.a * under_w);
    float sh = 0.0;
    if (shadow > 0.0) {
        float ds = sd_round_box(px - half_extents - float2(0.0, drop_y), half_extents, radius);
        sh = shadow * (0.5 - 0.5 * tanh(0.8 * ds / sigma));
    }
    return float4(color * inside, src_a * inside + (1.0 - inside) * sh) * alpha;
}
"#;

pub(super) struct GenieTexture {
    pub(super) tex: ID3D11Texture2D,
    pub(super) srv: ID3D11ShaderResourceView,
    pub(super) width: u32,
    pub(super) height: u32,
}

pub(super) struct GeniePipelineStates {
    pub(super) vs: ID3D11VertexShader,
    pub(super) ps: ID3D11PixelShader,
    pub(super) layout: ID3D11InputLayout,
    pub(super) vbuf: ID3D11Buffer,
    pub(super) cbuf: ID3D11Buffer,
    pub(super) sampler: ID3D11SamplerState,
    pub(super) raster: ID3D11RasterizerState,
    pub(super) blend: ID3D11BlendState,
}

/// Clamps an optional `(x, y, w, h)` crop rect safely inside `(src_w, src_h)` for
/// `CopySubresourceRegion`, returning `None` if the source or resulting box is empty/out-of-bounds.
pub(super) fn resolve_texture_crop(
    src_w: u32,
    src_h: u32,
    crop: Option<(u32, u32, u32, u32)>,
) -> Option<(u32, u32, u32, u32)> {
    if src_w == 0 || src_h == 0 {
        return None;
    }
    match crop {
        None => Some((0, 0, src_w, src_h)),
        Some((x, y, w, h)) => {
            if w == 0 || h == 0 || x >= src_w || y >= src_h {
                return None;
            }
            let cw = w.min(src_w - x);
            let ch = h.min(src_h - y);
            if cw == 0 || ch == 0 {
                None
            } else {
                Some((x, y, cw, ch))
            }
        }
    }
}

fn compile_hlsl(entry: PCSTR, target: PCSTR) -> Result<Vec<u8>> {
    let mut code = None;
    let mut err = None;
    unsafe {
        D3DCompile(
            GENIE_HLSL.as_ptr().cast(),
            GENIE_HLSL.len(),
            None,
            None,
            None,
            entry,
            target,
            0,
            0,
            &mut code,
            Some(&mut err),
        )
    }
    .map_err(|e| {
        let msg = err
            .and_then(|blob| unsafe {
                std::str::from_utf8(std::slice::from_raw_parts(
                    blob.GetBufferPointer().cast(),
                    blob.GetBufferSize(),
                ))
                .ok()
                .map(str::to_string)
            })
            .unwrap_or_else(|| e.to_string());
        CompositorError::win32("D3DCompile(genie)", msg)
    })?;
    let blob = code.ok_or_else(|| CompositorError::win32("D3DCompile(genie)", "null bytecode"))?;
    Ok(unsafe {
        std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize())
            .to_vec()
    })
}

pub(super) unsafe fn create_d3d11_device_and_context()
-> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let mut dev_opt: Option<ID3D11Device> = None;
    let mut ctx_opt: Option<ID3D11DeviceContext> = None;
    let levels = [D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_1];
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            Default::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&levels),
            D3D11_SDK_VERSION,
            Some(&mut dev_opt),
            None,
            Some(&mut ctx_opt),
        )
    }
    .map_err(|e| CompositorError::win32("D3D11CreateDevice(Genie)", e.to_string()))?;

    let dev =
        dev_opt.ok_or_else(|| CompositorError::win32("D3D11CreateDevice(Genie)", "null device"))?;
    let ctx = ctx_opt
        .ok_or_else(|| CompositorError::win32("D3D11CreateDevice(Genie)", "null context"))?;

    // Enable D3D11 multithread protection (best-effort) so Windows.Graphics.Capture
    // `Direct3D11CaptureFramePool::CreateFreeThreaded` can safely share this exact device.
    if let Ok(mt) = dev.cast::<ID3D10Multithread>() {
        unsafe {
            let _ = mt.SetMultithreadProtected(true);
        }
    } else if let Ok(mt) = ctx.cast::<ID3D10Multithread>() {
        unsafe {
            let _ = mt.SetMultithreadProtected(true);
        }
    }

    Ok((dev, ctx))
}

/// Shared D3D11 hardware device, DirectComposition device, and shader pipeline reused across all
/// concurrently animating [`super::slot_surface::GenieSlotSurface`] instances.
pub(super) struct GenieGpuPipeline {
    pub(super) hinst: HINSTANCE,
    pub(super) dev: ID3D11Device,
    pub(super) ctx: ID3D11DeviceContext,
    pub(super) factory: IDXGIFactory2,
    pub(super) dcomp: IDCompositionDevice,
    pub(super) vs: ID3D11VertexShader,
    pub(super) ps: ID3D11PixelShader,
    pub(super) layout: ID3D11InputLayout,
    pub(super) vbuf: ID3D11Buffer,
    pub(super) cbuf: ID3D11Buffer,
    pub(super) sampler: ID3D11SamplerState,
    pub(super) raster: ID3D11RasterizerState,
    pub(super) blend: ID3D11BlendState,
}

impl GenieGpuPipeline {
    pub(super) fn new() -> Result<Self> {
        let hinst_mod = unsafe { GetModuleHandleW(None) }
            .map_err(|e| CompositorError::win32("GetModuleHandleW", e.to_string()))?;
        let hinst: HINSTANCE = hinst_mod.into();
        ensure_genie_window_class(hinst);

        let (dev, ctx) = unsafe { create_d3d11_device_and_context() }?;
        let dxgi: IDXGIDevice = dev
            .cast()
            .map_err(|e| CompositorError::win32("IDXGIDevice cast", e.to_string()))?;
        let factory: IDXGIFactory2 = unsafe { dxgi.GetAdapter() }
            .and_then(|a| unsafe { a.GetParent() })
            .map_err(|e| CompositorError::win32("IDXGIFactory2", e.to_string()))?;
        let dcomp: IDCompositionDevice = unsafe { DCompositionCreateDevice(&dxgi) }
            .map_err(|e| CompositorError::win32("DCompositionCreateDevice", e.to_string()))?;
        let states = unsafe { create_pipeline_states(&dev) }?;

        Ok(Self {
            hinst,
            dev,
            ctx,
            factory,
            dcomp,
            vs: states.vs,
            ps: states.ps,
            layout: states.layout,
            vbuf: states.vbuf,
            cbuf: states.cbuf,
            sampler: states.sampler,
            raster: states.raster,
            blend: states.blend,
        })
    }

    #[inline]
    pub(super) fn commit(&self) {
        let _ = unsafe { self.dcomp.Commit() };
    }

    pub(super) fn pump_hwnd_messages(&self, hwnd: HWND) {
        if hwnd.0.is_null() {
            return;
        }
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, Some(hwnd), 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    PostQuitMessage(msg.wParam.0 as i32);
                    break;
                }
                DispatchMessageW(&msg);
            }
        }
    }
}

struct CompiledGenieShaders {
    vs: Vec<u8>,
    ps: Vec<u8>,
}

fn cached_genie_shader_bytecode() -> Result<&'static CompiledGenieShaders> {
    static GENIE_SHADER_BYTECODE: OnceLock<std::result::Result<CompiledGenieShaders, String>> =
        OnceLock::new();
    GENIE_SHADER_BYTECODE
        .get_or_init(|| {
            let vs = compile_hlsl(s!("vs"), s!("vs_4_0")).map_err(|e| e.to_string())?;
            let ps = compile_hlsl(s!("ps"), s!("ps_4_0")).map_err(|e| e.to_string())?;
            Ok(CompiledGenieShaders { vs, ps })
        })
        .as_ref()
        .map_err(|msg| CompositorError::win32("D3DCompile(genie)", msg.clone()))
}

unsafe fn create_shaders_and_layout(
    dev: &ID3D11Device,
) -> Result<(ID3D11VertexShader, ID3D11PixelShader, ID3D11InputLayout)> {
    let shaders = cached_genie_shader_bytecode()?;

    let mut vs_opt = None;
    let mut ps_opt = None;
    unsafe { dev.CreateVertexShader(&shaders.vs, None, Some(&mut vs_opt)) }
        .map_err(|e| CompositorError::win32("CreateVertexShader", e.to_string()))?;
    unsafe { dev.CreatePixelShader(&shaders.ps, None, Some(&mut ps_opt)) }
        .map_err(|e| CompositorError::win32("CreatePixelShader", e.to_string()))?;

    let elems = [
        D3D11_INPUT_ELEMENT_DESC {
            SemanticName: s!("POSITION"),
            Format: DXGI_FORMAT_R32G32_FLOAT,
            AlignedByteOffset: 0,
            InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
            ..Default::default()
        },
        D3D11_INPUT_ELEMENT_DESC {
            SemanticName: s!("TEXCOORD"),
            Format: DXGI_FORMAT_R32G32_FLOAT,
            AlignedByteOffset: 8,
            InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
            ..Default::default()
        },
    ];
    let mut layout_opt = None;
    unsafe { dev.CreateInputLayout(&elems, &shaders.vs, Some(&mut layout_opt)) }
        .map_err(|e| CompositorError::win32("CreateInputLayout", e.to_string()))?;

    Ok((
        vs_opt.ok_or_else(|| CompositorError::win32("VertexShader", "missing"))?,
        ps_opt.ok_or_else(|| CompositorError::win32("PixelShader", "missing"))?,
        layout_opt.ok_or_else(|| CompositorError::win32("InputLayout", "missing"))?,
    ))
}

unsafe fn create_render_states_and_buffers(
    dev: &ID3D11Device,
) -> Result<(
    ID3D11Buffer,
    ID3D11Buffer,
    ID3D11SamplerState,
    ID3D11RasterizerState,
    ID3D11BlendState,
)> {
    let mut vbuf_opt = None;
    unsafe {
        dev.CreateBuffer(
            &D3D11_BUFFER_DESC {
                ByteWidth: (GENIE_MESH_ROWS as u32 + 1) * 2 * 16,
                Usage: D3D11_USAGE_DYNAMIC,
                BindFlags: D3D11_BIND_VERTEX_BUFFER.0 as u32,
                CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                ..Default::default()
            },
            None,
            Some(&mut vbuf_opt),
        )
    }
    .map_err(|e| CompositorError::win32("CreateVertexBuffer", e.to_string()))?;

    let mut cbuf_opt = None;
    unsafe {
        dev.CreateBuffer(
            &D3D11_BUFFER_DESC {
                ByteWidth: 48,
                Usage: D3D11_USAGE_DYNAMIC,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                ..Default::default()
            },
            None,
            Some(&mut cbuf_opt),
        )
    }
    .map_err(|e| CompositorError::win32("CreateConstantBuffer", e.to_string()))?;

    let mut sampler_opt = None;
    unsafe {
        dev.CreateSamplerState(
            &D3D11_SAMPLER_DESC {
                Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                MaxLOD: f32::MAX,
                ..Default::default()
            },
            Some(&mut sampler_opt),
        )
    }
    .map_err(|e| CompositorError::win32("CreateSamplerState", e.to_string()))?;

    let mut raster_opt = None;
    unsafe {
        dev.CreateRasterizerState(
            &D3D11_RASTERIZER_DESC {
                FillMode: D3D11_FILL_SOLID,
                CullMode: D3D11_CULL_NONE,
                MultisampleEnable: true.into(),
                DepthClipEnable: true.into(),
                ..Default::default()
            },
            Some(&mut raster_opt),
        )
    }
    .map_err(|e| CompositorError::win32("CreateRasterizerState", e.to_string()))?;

    let mut blend_desc = D3D11_BLEND_DESC::default();
    blend_desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
        BlendEnable: true.into(),
        SrcBlend: D3D11_BLEND_ONE,
        DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
        BlendOp: D3D11_BLEND_OP_ADD,
        SrcBlendAlpha: D3D11_BLEND_ONE,
        DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
        BlendOpAlpha: D3D11_BLEND_OP_ADD,
        RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
    };
    let mut blend_opt = None;
    unsafe { dev.CreateBlendState(&blend_desc, Some(&mut blend_opt)) }
        .map_err(|e| CompositorError::win32("CreateBlendState", e.to_string()))?;

    Ok((
        vbuf_opt.ok_or_else(|| CompositorError::win32("VertexBuffer", "missing"))?,
        cbuf_opt.ok_or_else(|| CompositorError::win32("ConstantBuffer", "missing"))?,
        sampler_opt.ok_or_else(|| CompositorError::win32("SamplerState", "missing"))?,
        raster_opt.ok_or_else(|| CompositorError::win32("RasterizerState", "missing"))?,
        blend_opt.ok_or_else(|| CompositorError::win32("BlendState", "missing"))?,
    ))
}

pub(super) unsafe fn create_pipeline_states(dev: &ID3D11Device) -> Result<GeniePipelineStates> {
    let (vs, ps, layout) = unsafe { create_shaders_and_layout(dev) }?;
    let (vbuf, cbuf, sampler, raster, blend) = unsafe { create_render_states_and_buffers(dev) }?;
    Ok(GeniePipelineStates {
        vs,
        ps,
        layout,
        vbuf,
        cbuf,
        sampler,
        raster,
        blend,
    })
}

//! Compiled-once HLSL shaders (`vs_5_0`/`ps_5_0`) for the DirectComposition Stage Manager
//! overlay, mirroring `crates/shell-ui/src/stage_manager/shaders/` 1:1 plus `512x384` crop-blit
//! and anti-mouseleave catch-pad / RDP guide pill solid shaders.

use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_10_1,
    D3D_FEATURE_LEVEL_11_0, D3D11_SRV_DIMENSION_BUFFER,
};
use windows::Win32::Graphics::Direct3D10::ID3D10Multithread;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_CONSTANT_BUFFER, D3D11_BIND_SHADER_RESOURCE, D3D11_BLEND_DESC,
    D3D11_BLEND_INV_SRC_ALPHA, D3D11_BLEND_ONE, D3D11_BLEND_OP_ADD, D3D11_BUFFER_DESC,
    D3D11_BUFFER_SRV, D3D11_COLOR_WRITE_ENABLE_ALL, D3D11_CPU_ACCESS_WRITE,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CULL_NONE, D3D11_FILL_SOLID,
    D3D11_FILTER_MIN_MAG_MIP_LINEAR, D3D11_RASTERIZER_DESC, D3D11_RENDER_TARGET_BLEND_DESC,
    D3D11_RESOURCE_MISC_BUFFER_STRUCTURED, D3D11_SAMPLER_DESC, D3D11_SDK_VERSION,
    D3D11_SHADER_RESOURCE_VIEW_DESC, D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE_ADDRESS_CLAMP,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_DYNAMIC, D3D11CreateDevice,
    ID3D11BlendState, ID3D11Buffer, ID3D11Device, ID3D11DeviceContext, ID3D11PixelShader,
    ID3D11RasterizerState, ID3D11SamplerState, ID3D11ShaderResourceView, ID3D11VertexShader,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows_core::{Interface, PCSTR, s};

/// Explicit-uniform 3D single-axis perspective Stage Manager card shader (`1:1` with `card_3d.wgsl`),
/// plus direct-quad mode (`extra_flags.y >= 0.5`) for crisp pre-rendered drag pills.
const CARD_3D_HLSL: &str = r#"
cbuffer CardUniforms : register(b0) {
    float4 view_persp;       // (view_w, view_h, perspective_d, edge_sign)
    float4 pivot_trans;      // (pivot_x, pivot_y, group_tx, group_ty)
    float4 scale_rot_margin; // (group_scale, rot_y_rad, shadow_margin, corner_radius)
    float4 card_center_mode; // (cx_world, cy_world, cz, is_badge)
    float4 card_size_look;   // (card_w, card_h, dim_alpha, border_alpha)
    float4 alpha_flags;      // (shadow_alpha, opacity, has_thumb, dark_mode)
    float4 extra_flags;      // (reduce_transparency, direct_quad, unused, unused)
};
Texture2D win_tex : register(t0);
SamplerState win_smp : register(s0);

struct VSOut {
    float4 clip_pos : SV_POSITION;
    float2 local_pos : TEXCOORD0;
    float2 uv : TEXCOORD1;
};

VSOut vs_main(uint vid : SV_VertexID) {
    float cx = (vid & 1u) != 0u ? 1.0 : -1.0;
    float cy = (vid & 2u) != 0u ? 1.0 : -1.0;
    float2 card_size = card_size_look.xy;
    float2 half_card = card_size * 0.5;
    float margin = scale_rot_margin.z;
    float2 expanded_half = half_card + float2(margin, margin);
    float2 local_pos = float2(cx * expanded_half.x, cy * expanded_half.y);

    float g_scale = scale_rot_margin.x;
    float3 rel = float3(
        (card_center_mode.x + local_pos.x - pivot_trans.x) * g_scale,
        (card_center_mode.y + local_pos.y - pivot_trans.y) * g_scale,
        card_center_mode.z * g_scale
    );

    float c = cos(scale_rot_margin.y);
    float s = sin(scale_rot_margin.y);
    float x_rot = rel.x * c + rel.z * s;
    float y_rot = rel.y;
    float z_rot = -rel.x * s + rel.z * c;

    float persp = max(view_persp.z, 60.0);
    float w_p = max(0.18, 1.0 - z_rot / persp);
    float x_scr_w = (pivot_trans.x + pivot_trans.z) * w_p + x_rot;
    float y_scr_w = (pivot_trans.y + pivot_trans.w) * w_p + y_rot;

    float vw = max(view_persp.x, 1.0);
    float vh = max(view_persp.y, 1.0);

    VSOut o;
    o.clip_pos = float4(
        (x_scr_w / vw) * 2.0 - w_p,
        w_p - (y_scr_w / vh) * 2.0,
        0.5 * w_p,
        w_p
    );
    o.local_pos = local_pos;
    o.uv = (local_pos + half_card) / max(card_size, float2(1.0, 1.0));
    return o;
}

float sd_rounded_box(float2 p, float2 b, float r) {
    float rad = min(r, min(b.x, b.y));
    float2 q = abs(p) - b + float2(rad, rad);
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - rad;
}

float4 ps_main(VSOut i) : SV_TARGET {
    float is_badge = card_center_mode.w;
    float opacity = alpha_flags.y;
    if (is_badge >= 0.5) {
        float2 uv = i.uv;
        float in_b = step(0.0, uv.x) * step(uv.x, 1.0) * step(0.0, uv.y) * step(uv.y, 1.0);
        float4 icon_col = win_tex.Sample(win_smp, clamp(uv, 0.002, 0.998)) * in_b;
        if (extra_flags.y >= 0.5) {
            return icon_col * opacity;
        }
        float2 sh_uv = uv - float2(0.0, 0.08);
        float sh_in = step(0.0, sh_uv.x) * step(sh_uv.x, 1.0) * step(0.0, sh_uv.y) * step(sh_uv.y, 1.0);
        float sh_a = win_tex.SampleLevel(win_smp, clamp(sh_uv, 0.002, 0.998), 2.2).a * sh_in * 0.48;
        float4 fg = icon_col;
        float4 sh = float4(0.0, 0.0, 0.0, sh_a);
        return (fg + sh * (1.0 - fg.a)) * opacity;
    }

    float2 card_size = card_size_look.xy;
    float2 half_card = card_size * 0.5;
    float radius = scale_rot_margin.w;
    float dist = sd_rounded_box(i.local_pos, half_card, radius);
    float aa = max(fwidth(dist), 0.001);
    float hard_mask = 1.0 - smoothstep(-aa * 0.55, aa * 0.55, dist);

    float shadow_dist = sd_rounded_box(i.local_pos - float2(0.0, 5.0), half_card, radius + 2.0);
    float margin = max(scale_rot_margin.z, 8.0);
    float apron_fade = 1.0 - smoothstep(margin - 7.0, margin - 1.0, max(dist, 0.0));
    float shadow_alpha = alpha_flags.x;
    float shadow_raw = exp(-max(shadow_dist, 0.0) * 0.145) * shadow_alpha * apron_fade;
    float shadow_a = shadow_raw < 0.008 ? 0.0 : shadow_raw;

    float2 clamped_uv = clamp(i.uv, 0.0, 1.0);
    float4 tex_col = win_tex.Sample(win_smp, clamped_uv);

    float grad_y = saturate(i.local_pos.y / max(card_size.y, 1.0) + 0.5);
    float dark_mode = step(0.5, alpha_flags.w);
    float reduce_tp = saturate(extra_flags.x);
    float3 glass_top = lerp(
        lerp(float3(0.92, 0.94, 0.98), float3(0.95, 0.96, 0.98), reduce_tp),
        lerp(float3(0.24, 0.27, 0.34), float3(0.21, 0.23, 0.29), reduce_tp),
        dark_mode
    );
    float3 glass_bot = lerp(
        lerp(float3(0.82, 0.85, 0.91), float3(0.88, 0.90, 0.93), reduce_tp),
        lerp(float3(0.15, 0.17, 0.23), float3(0.16, 0.18, 0.23), reduce_tp),
        dark_mode
    );
    float3 glass_fallback = lerp(glass_top, glass_bot, grad_y);

    float has_thumb = step(0.5, alpha_flags.z);
    float3 thumb_rgb = tex_col.rgb + glass_fallback * (1.0 - tex_col.a);
    float3 rgb = lerp(glass_fallback, thumb_rgb, has_thumb);
    rgb = lerp(rgb, float3(0.02, 0.03, 0.06), saturate(card_size_look.z));

    float rt_alpha = lerp(lerp(0.88, 0.98, reduce_tp), 1.0, has_thumb);
    float card_mask = hard_mask * rt_alpha;
    float inner_band = smoothstep(-aa * 2.1, -aa * 0.75, dist)
        * (1.0 - smoothstep(-aa * 0.75, 0.0, dist))
        * card_mask;
    float outer_hairline = smoothstep(-aa * 1.15, -aa * 0.15, dist) * card_mask;
    float edge_sign = view_persp.w;
    float border_alpha = max(card_size_look.w, reduce_tp * 0.72);
    float light_dir = clamp(
        0.68 - 0.35 * (i.local_pos.y / max(half_card.y, 1.0))
            - 0.15 * edge_sign * (i.local_pos.x / max(half_card.x, 1.0)),
        0.18,
        1.0
    );
    float spec_weight = inner_band * border_alpha * light_dir * lerp(0.55, 1.0, dark_mode);
    rgb = lerp(rgb, float3(1.0, 1.0, 1.0), spec_weight);
    float dark_rim_weight = outer_hairline * lerp(0.28 + 0.14 * reduce_tp, 0.18 * reduce_tp, dark_mode);
    rgb = lerp(rgb, float3(0.11, 0.14, 0.20), saturate(dark_rim_weight));

    float4 card_premul = float4(rgb * card_mask, card_mask);
    float4 shadow_premul = float4(0.0, 0.0, 0.0, shadow_a) * (1.0 - hard_mask);
    return (card_premul + shadow_premul) * opacity;
}
"#;

/// Explicit-uniform positive-depth `Texture2DArray` badge icon shader (`1:1` with `badge_icon.wgsl`).
const BADGE_ICON_HLSL: &str = r#"
cbuffer BadgeGroupUniforms : register(b0) {
    float4 view_persp;  // (view_w, view_h, perspective_d, edge_sign)
    float4 pivot_trans; // (pivot_x, pivot_y, group_tx, group_ty)
    float4 scale_rot;   // (group_scale, rot_y_rad, 0.0, 0.0)
};
struct BadgeInstance {
    float4 center_and_size; // (cx_world, cy_world, cz, size_dip)
    float4 icon_params;     // (slice_idx, opacity, pad_ratio, unused)
};
StructuredBuffer<BadgeInstance> instances : register(t0);
Texture2DArray icon_array : register(t1);
SamplerState icon_smp : register(s0);

struct VSOut {
    float4 clip_pos : SV_POSITION;
    float2 uv : TEXCOORD0;
    nointerpolation uint slice_idx : TEXCOORD1;
    nointerpolation float opacity : TEXCOORD2;
};

VSOut vs_main(uint vid : SV_VertexID, uint iid : SV_InstanceID) {
    BadgeInstance inst = instances[iid];
    float cx_corner = (vid & 1u) != 0u ? 1.0 : -1.0;
    float cy_corner = (vid & 2u) != 0u ? 1.0 : -1.0;

    float size_dip = inst.center_and_size.w;
    float pad = inst.icon_params.z;
    float half_expanded = 0.5 * size_dip * (1.0 + 2.0 * pad);
    float2 local_xy = float2(cx_corner * half_expanded, cy_corner * half_expanded);

    float g_scale = scale_rot.x;
    float3 rel = float3(
        (inst.center_and_size.x + local_xy.x - pivot_trans.x) * g_scale,
        (inst.center_and_size.y + local_xy.y - pivot_trans.y) * g_scale,
        inst.center_and_size.z * g_scale
    );

    float c = cos(scale_rot.y);
    float s = sin(scale_rot.y);
    float x_rot = rel.x * c + rel.z * s;
    float y_rot = rel.y;
    float z_rot = -rel.x * s + rel.z * c;

    float persp = max(view_persp.z, 60.0);
    float w_p = max(0.18, 1.0 - z_rot / persp);
    float x_scr_w = (pivot_trans.x + pivot_trans.z) * w_p + x_rot;
    float y_scr_w = (pivot_trans.y + pivot_trans.w) * w_p + y_rot;

    float vw = max(view_persp.x, 1.0);
    float vh = max(view_persp.y, 1.0);

    VSOut o;
    o.clip_pos = float4(
        (x_scr_w / vw) * 2.0 - w_p,
        w_p - (y_scr_w / vh) * 2.0,
        0.5 * w_p,
        w_p
    );
    o.uv = float2(0.5 + cx_corner * (0.5 + pad), 0.5 + cy_corner * (0.5 + pad));
    o.slice_idx = (uint)max(inst.icon_params.x, 0.0);
    o.opacity = inst.icon_params.y;
    return o;
}

float4 ps_main(VSOut i) : SV_TARGET {
    float2 clamped_uv = clamp(i.uv, 0.0, 1.0);
    float4 main_sample = icon_array.Sample(icon_smp, float3(clamped_uv, (float)i.slice_idx));

    float2 sh_uv = i.uv - float2(0.0, 0.06);
    float2 clamped_sh_uv = clamp(sh_uv, 0.0, 1.0);
    float4 sh_sample = icon_array.SampleLevel(icon_smp, float3(clamped_sh_uv, (float)i.slice_idx), 2.2);

    float2 main_in = step(0.0, i.uv) * step(i.uv, 1.0);
    float main_mask = main_in.x * main_in.y;

    float2 sh_in = step(0.0, sh_uv) * step(sh_uv, 1.0);
    float sh_bounds_mask = sh_in.x * sh_in.y;

    float raw_sh_a = sh_sample.a * sh_bounds_mask * 0.45 * i.opacity;
    float clean_sh_a = raw_sh_a * smoothstep(0.012, 0.06, raw_sh_a);

    float4 main_pm = main_sample * (main_mask * i.opacity);
    float out_a = main_pm.a + clean_sh_a * (1.0 - main_pm.a);
    return float4(main_pm.rgb, out_a);
}
"#;

/// Fullscreen crop-blit shader downsampling WGC window captures into `512x384` mip0 targets.
const DOWNSAMPLE_BLIT_HLSL: &str = r#"
cbuffer CropUniforms : register(b0) {
    float4 uv_rect; // (u0, v0, du, dv)
};
Texture2D src_tex : register(t0);
SamplerState src_smp : register(s0);

struct VSOut {
    float4 clip_pos : SV_POSITION;
    float2 uv : TEXCOORD0;
};

VSOut vs_main(uint vid : SV_VertexID) {
    float cx = (vid & 1u) != 0u ? 1.0 : -1.0;
    float cy = (vid & 2u) != 0u ? 1.0 : -1.0;
    float2 t = float2(cx * 0.5 + 0.5, cy * 0.5 + 0.5);
    VSOut o;
    o.clip_pos = float4(cx, -cy, 0.0, 1.0);
    o.uv = uv_rect.xy + t * uv_rect.zw;
    return o;
}

float4 ps_main(VSOut i) : SV_TARGET {
    return src_tex.Sample(src_smp, saturate(i.uv));
}
"#;

/// Premultiplied solid/rounded-rect shader for the `1/255` catch pad & RDP edge guide pill.
const SOLID_RECT_HLSL: &str = r#"
cbuffer SolidUniforms : register(b0) {
    float4 rect_dip;     // (x, y, w, h)
    float4 view_radius;  // (view_w_dip, view_h_dip, radius_dip, unused)
    float4 color_rgba;   // straight (r, g, b, a)
};

struct VSOut {
    float4 clip_pos : SV_POSITION;
    float2 local_pos : TEXCOORD0;
};

VSOut vs_main(uint vid : SV_VertexID) {
    float cx = (vid & 1u) != 0u ? 1.0 : -1.0;
    float cy = (vid & 2u) != 0u ? 1.0 : -1.0;
    float2 half_sz = rect_dip.zw * 0.5;
    float2 center = rect_dip.xy + half_sz;
    float2 pos = center + float2(cx * half_sz.x, cy * half_sz.y);
    float vw = max(view_radius.x, 1.0);
    float vh = max(view_radius.y, 1.0);
    VSOut o;
    o.clip_pos = float4(2.0 * pos.x / vw - 1.0, 1.0 - 2.0 * pos.y / vh, 0.0, 1.0);
    o.local_pos = float2(cx * half_sz.x, cy * half_sz.y);
    return o;
}

float sd_rounded_box(float2 p, float2 b, float r) {
    float rad = min(r, min(b.x, b.y));
    float2 q = abs(p) - b + float2(rad, rad);
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - rad;
}

float4 ps_main(VSOut i) : SV_TARGET {
    float r = view_radius.z;
    float a = color_rgba.a;
    if (r > 0.05) {
        float d = sd_rounded_box(i.local_pos, rect_dip.zw * 0.5, r);
        float aa = max(fwidth(d), 0.001);
        a *= 1.0 - smoothstep(-aa * 0.5, aa * 0.5, d);
    }
    return float4(color_rgba.rgb * a, a);
}
"#;

/// Compiled Stage Manager shader pair set created once per shared D3D11 device.
pub(super) struct CompiledStageShaders {
    pub(super) card_vs: ID3D11VertexShader,
    pub(super) card_ps: ID3D11PixelShader,
    pub(super) badge_vs: ID3D11VertexShader,
    pub(super) badge_ps: ID3D11PixelShader,
    pub(super) blit_vs: ID3D11VertexShader,
    pub(super) blit_ps: ID3D11PixelShader,
    pub(super) solid_vs: ID3D11VertexShader,
    pub(super) solid_ps: ID3D11PixelShader,
}

impl CompiledStageShaders {
    pub(super) fn compile_all(device: &ID3D11Device) -> Result<Self, String> {
        let (card_vs, card_ps) = compile_pair(device, CARD_3D_HLSL, "card_3d")?;
        let (badge_vs, badge_ps) = compile_pair(device, BADGE_ICON_HLSL, "badge_icon")?;
        let (blit_vs, blit_ps) = compile_pair(device, DOWNSAMPLE_BLIT_HLSL, "downsample_blit")?;
        let (solid_vs, solid_ps) = compile_pair(device, SOLID_RECT_HLSL, "solid_rect")?;
        Ok(Self {
            card_vs,
            card_ps,
            badge_vs,
            badge_ps,
            blit_vs,
            blit_ps,
            solid_vs,
            solid_ps,
        })
    }
}

fn compile_pair(
    device: &ID3D11Device,
    src: &str,
    tag: &str,
) -> Result<(ID3D11VertexShader, ID3D11PixelShader), String> {
    let vs_bytes = compile_hlsl(src, s!("vs_main"), s!("vs_5_0"), tag)?;
    let ps_bytes = compile_hlsl(src, s!("ps_main"), s!("ps_5_0"), tag)?;
    let mut vs_opt = None;
    let mut ps_opt = None;
    // SAFETY: Valid compiled DXBC bytecode buffers and D3D11 device reference.
    unsafe {
        device
            .CreateVertexShader(&vs_bytes, None, Some(&mut vs_opt))
            .map_err(|e| format!("CreateVertexShader({tag}): {e}"))?;
        device
            .CreatePixelShader(&ps_bytes, None, Some(&mut ps_opt))
            .map_err(|e| format!("CreatePixelShader({tag}): {e}"))?;
    }
    let vs = vs_opt.ok_or_else(|| format!("CreateVertexShader({tag}) returned null"))?;
    let ps = ps_opt.ok_or_else(|| format!("CreatePixelShader({tag}) returned null"))?;
    Ok((vs, ps))
}

fn compile_hlsl(
    src: &str,
    entry: PCSTR,
    target: PCSTR,
    tag: &str,
) -> Result<Vec<u8>, String> {
    let mut code = None;
    let mut err = None;
    // SAFETY: Valid ASCII HLSL source, null-terminated entry/target strings, output blobs.
    unsafe {
        D3DCompile(
            src.as_ptr().cast(),
            src.len(),
            None,
            None,
            None,
            entry,
            target,
            1 << 15, // D3DCOMPILE_OPTIMIZATION_LEVEL3
            0,
            &mut code,
            Some(&mut err),
        )
    }
    .map_err(|e| {
        let msg = err
            .and_then(|blob| {
                // SAFETY: `ID3DBlob` returns valid pointer/byte length.
                unsafe {
                    std::str::from_utf8(std::slice::from_raw_parts(
                        blob.GetBufferPointer().cast(),
                        blob.GetBufferSize(),
                    ))
                    .ok()
                    .map(str::to_string)
                }
            })
            .unwrap_or_else(|| e.to_string());
        format!("D3DCompile({tag}): {msg}")
    })?;
    let blob = code.ok_or_else(|| format!("D3DCompile({tag}) produced null code blob"))?;
    // SAFETY: `ID3DBlob` returns valid non-null bytecode slice.
    Ok(unsafe {
        std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize())
            .to_vec()
    })
}

pub(super) fn create_multithreaded_d3d11_device()
-> Result<(ID3D11Device, ID3D11DeviceContext), String> {
    let levels = [D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_1];
    let mut last_err = String::new();
    for driver in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
        let mut dev_opt = None;
        let mut ctx_opt = None;
        let res = unsafe {
            D3D11CreateDevice(
                None,
                driver,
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
                    if let Ok(mt) = dev.cast::<ID3D10Multithread>() {
                        unsafe {
                            let _ = mt.SetMultithreadProtected(true);
                        }
                    }
                    return Ok((dev, ctx));
                }
            }
            Err(e) => last_err = format!("D3D11CreateDevice({driver:?}): {e}"),
        }
    }
    Err(last_err)
}

pub(super) fn create_sampler(
    device: &ID3D11Device,
    trilinear: bool,
) -> Result<ID3D11SamplerState, String> {
    let mut desc = D3D11_SAMPLER_DESC {
        Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
        AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
        AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
        AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
        MaxAnisotropy: 1,
        MaxLOD: if trilinear { f32::MAX } else { 0.0 },
        ..Default::default()
    };
    desc.MipLODBias = 0.0;
    let mut smp = None;
    unsafe { device.CreateSamplerState(&desc, Some(&mut smp)) }
        .map_err(|e| format!("CreateSamplerState: {e}"))?;
    smp.ok_or_else(|| "null sampler".to_string())
}

pub(super) fn create_premul_blend_state(device: &ID3D11Device) -> Result<ID3D11BlendState, String> {
    let mut desc = D3D11_BLEND_DESC::default();
    desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
        BlendEnable: true.into(),
        SrcBlend: D3D11_BLEND_ONE,
        DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
        BlendOp: D3D11_BLEND_OP_ADD,
        SrcBlendAlpha: D3D11_BLEND_ONE,
        DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
        BlendOpAlpha: D3D11_BLEND_OP_ADD,
        RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
    };
    let mut out = None;
    unsafe { device.CreateBlendState(&desc, Some(&mut out)) }
        .map_err(|e| format!("CreateBlendState: {e}"))?;
    out.ok_or_else(|| "null blend state".to_string())
}

pub(super) fn create_raster_state(device: &ID3D11Device) -> Result<ID3D11RasterizerState, String> {
    let desc = D3D11_RASTERIZER_DESC {
        FillMode: D3D11_FILL_SOLID,
        CullMode: D3D11_CULL_NONE,
        DepthClipEnable: true.into(),
        ..Default::default()
    };
    let mut out = None;
    unsafe { device.CreateRasterizerState(&desc, Some(&mut out)) }
        .map_err(|e| format!("CreateRasterizerState: {e}"))?;
    out.ok_or_else(|| "null raster state".to_string())
}

pub(super) fn create_dynamic_cbuf(
    device: &ID3D11Device,
    byte_width: usize,
) -> Result<ID3D11Buffer, String> {
    let aligned = byte_width.div_ceil(16) * 16;
    let desc = D3D11_BUFFER_DESC {
        ByteWidth: aligned as u32,
        Usage: D3D11_USAGE_DYNAMIC,
        BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
        ..Default::default()
    };
    let mut out = None;
    unsafe { device.CreateBuffer(&desc, None, Some(&mut out)) }
        .map_err(|e| format!("CreateBuffer(cbuf): {e}"))?;
    out.ok_or_else(|| "null cbuf".to_string())
}

pub(super) fn create_badge_instance_buffer(
    device: &ID3D11Device,
    stride: u32,
    capacity: u32,
) -> Result<(ID3D11Buffer, ID3D11ShaderResourceView), String> {
    let desc = D3D11_BUFFER_DESC {
        ByteWidth: stride * capacity,
        Usage: D3D11_USAGE_DYNAMIC,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
        MiscFlags: D3D11_RESOURCE_MISC_BUFFER_STRUCTURED.0 as u32,
        StructureByteStride: stride,
    };
    let mut buf_opt = None;
    unsafe { device.CreateBuffer(&desc, None, Some(&mut buf_opt)) }
        .map_err(|e| format!("CreateBuffer(badge_inst): {e}"))?;
    let buf = buf_opt.ok_or_else(|| "null badge_inst buffer".to_string())?;
    let mut srv_desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT_UNKNOWN,
        ViewDimension: D3D11_SRV_DIMENSION_BUFFER,
        ..Default::default()
    };
    srv_desc.Anonymous.Buffer = D3D11_BUFFER_SRV {
        Anonymous1: Default::default(),
        Anonymous2: windows::Win32::Graphics::Direct3D11::D3D11_BUFFER_SRV_1 {
            NumElements: capacity,
        },
    };
    let mut srv_opt = None;
    unsafe { device.CreateShaderResourceView(&buf, Some(&srv_desc), Some(&mut srv_opt)) }
        .map_err(|e| format!("CreateSRV(badge_inst): {e}"))?;
    let srv = srv_opt.ok_or_else(|| "null badge_inst srv".to_string())?;
    Ok((buf, srv))
}

pub(super) fn create_fallback_card_srv(
    device: &ID3D11Device,
) -> Result<ID3D11ShaderResourceView, String> {
    let px: [u8; 16] = [
        44, 36, 30, 235, 44, 36, 30, 235, 36, 30, 26, 235, 36, 30, 26, 235,
    ];
    let desc = D3D11_TEXTURE2D_DESC {
        Width: 2,
        Height: 2,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        ..Default::default()
    };
    let init = D3D11_SUBRESOURCE_DATA {
        pSysMem: px.as_ptr().cast(),
        SysMemPitch: 8,
        SysMemSlicePitch: 16,
    };
    let mut tex_opt = None;
    unsafe { device.CreateTexture2D(&desc, Some(&init), Some(&mut tex_opt)) }
        .map_err(|e| format!("CreateTexture2D(fallback): {e}"))?;
    let tex = tex_opt.ok_or_else(|| "null fallback tex".to_string())?;
    let mut srv_opt = None;
    unsafe { device.CreateShaderResourceView(&tex, None, Some(&mut srv_opt)) }
        .map_err(|e| format!("CreateSRV(fallback): {e}"))?;
    srv_opt.ok_or_else(|| "null fallback srv".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_stage_manager_hlsl_shaders_compile_cleanly() {
        for (src, tag) in [
            (CARD_3D_HLSL, "card_3d"),
            (BADGE_ICON_HLSL, "badge_icon"),
            (DOWNSAMPLE_BLIT_HLSL, "downsample_blit"),
            (SOLID_RECT_HLSL, "solid_rect"),
        ] {
            let vs = compile_hlsl(src, s!("vs_main"), s!("vs_5_0"), tag)
                .unwrap_or_else(|e| panic!("{tag} VS failed: {e}"));
            let ps = compile_hlsl(src, s!("ps_main"), s!("ps_5_0"), tag)
                .unwrap_or_else(|e| panic!("{tag} PS failed: {e}"));
            assert!(!vs.is_empty() && !ps.is_empty());
        }
    }
}

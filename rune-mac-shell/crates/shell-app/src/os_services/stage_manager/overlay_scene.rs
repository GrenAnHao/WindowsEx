//! Shared D3D11 + DirectComposition scene renderer and SwapChain/Z-Order helpers split from
//! [`super::overlay_wnd`] so each module stays compact and focused.

use std::mem::size_of;
use std::ptr::copy_nonoverlapping;

use shell_ui::{
    GroupPose3D, Rect2D, STAGE_BADGE_QUAD_PAD_RATIO, STAGE_CARD_SHADOW_MARGIN_DIP,
    STAGE_PERSPECTIVE_D_DIP, SidebarWindowMode, StageFanHitSlotPx,
};
use windows::Win32::Foundation::{HINSTANCE, HWND};
use windows::Win32::Graphics::Direct3D::D3D11_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_MAP_WRITE_DISCARD, D3D11_MAPPED_SUBRESOURCE, D3D11_VIEWPORT, ID3D11BlendState,
    ID3D11Buffer, ID3D11Device, ID3D11DeviceContext, ID3D11RasterizerState, ID3D11RenderTargetView,
    ID3D11SamplerState, ID3D11ShaderResourceView, ID3D11Texture2D,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_UNKNOWN,
    DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG,
    DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIDevice, IDXGIFactory2,
    IDXGISwapChain1,
};
use windows::Win32::Graphics::Gdi::ValidateRect;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    GW_HWNDNEXT, GWL_EXSTYLE, GetTopWindow, GetWindow, GetWindowLongW, GetWindowThreadProcessId,
    HWND_NOTOPMOST, HWND_TOPMOST, IsWindow, SW_SHOWNA, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE,
    SWP_NOOWNERZORDER, SWP_NOZORDER, SWP_SHOWWINDOW, SetWindowPos, ShowWindow, WS_EX_TOPMOST,
};
use windows_core::Interface;

use super::overlay_shaders::{
    CompiledStageShaders, create_badge_instance_buffer, create_dynamic_cbuf,
    create_fallback_card_srv, create_multithreaded_d3d11_device, create_premul_blend_state,
    create_raster_state, create_sampler,
};
use super::overlay_wnd::ensure_sidebar_window_class;

pub(super) const MAX_BADGE_INSTANCES_PER_DRAW: usize = 32;

#[repr(C)]
#[derive(Clone, Copy)]
struct CardUniforms {
    view_persp: [f32; 4],
    pivot_trans: [f32; 4],
    scale_rot_margin: [f32; 4],
    card_center_mode: [f32; 4],
    card_size_look: [f32; 4],
    alpha_flags: [f32; 4],
    extra_flags: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct BadgeGroupUniforms {
    view_persp: [f32; 4],
    pivot_trans: [f32; 4],
    scale_rot: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct BadgeInstanceGpu {
    center_and_size: [f32; 4],
    icon_params: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SolidUniforms {
    rect_dip: [f32; 4],
    view_radius: [f32; 4],
    color_rgba: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct CropUniforms {
    pub(super) uv_rect: [f32; 4],
}

/// GPU draw instruction for a single Stage Manager card (sidebar slot OR mid-flight window)
/// OR direct pre-rendered overlay pill quad (`direct_quad = true`).
#[derive(Clone)]
pub(super) struct StageCardDrawCmd {
    pub(super) pose: GroupPose3D,
    pub(super) center_rel_pivot: [f32; 3],
    pub(super) width_dip: f32,
    pub(super) height_dip: f32,
    pub(super) corner_radius_dip: f32,
    pub(super) edge_sign: f32,
    pub(super) dim_alpha: f32,
    pub(super) border_alpha: f32,
    pub(super) shadow_alpha: f32,
    pub(super) opacity: f32,
    pub(super) has_thumbnail: bool,
    pub(super) direct_quad: bool,
    pub(super) dark_mode: bool,
    pub(super) reduce_transparency: bool,
    pub(super) srv: ID3D11ShaderResourceView,
    pub(super) use_linear_lod0: bool,
    pub(super) perspective_d_override: Option<f32>,
    pub(super) shadow_margin_override: Option<f32>,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct StageBadgeDrawItem {
    pub(super) center_rel_pivot: [f32; 3],
    pub(super) size_dip: f32,
    pub(super) slice_idx: u32,
    pub(super) opacity: f32,
}

#[derive(Clone)]
pub(super) struct StageBadgeGroupDrawCmd {
    pub(super) pose: GroupPose3D,
    pub(super) edge_sign: f32,
    pub(super) perspective_d_override: Option<f32>,
    pub(super) items: Vec<StageBadgeDrawItem>,
}

pub(super) struct StageSidebarRenderInput {
    pub(super) mode: SidebarWindowMode,
    pub(super) origin_phys: (i32, i32),
    pub(super) size_phys: (u32, u32),
    pub(super) view_dip: (f32, f32),
    pub(super) edge: shell_ui::SidebarEdge,
    pub(super) hovered_slot: Option<usize>,
    pub(super) dpi_scale: f32,
    pub(super) local_slot_rects_dip: Vec<Rect2D>,
    pub(super) rgn_rects_dip: Vec<Rect2D>,
    pub(super) hit_slots_px: Vec<StageFanHitSlotPx>,
    pub(super) expand_on_hover: bool,
    pub(super) wake_pill_local_dip: Option<Rect2D>,
    pub(super) solid_pills: Vec<(Rect2D, f32, [f32; 4])>,
    pub(super) cards: Vec<StageCardDrawCmd>,
    pub(super) badge_groups: Vec<StageBadgeGroupDrawCmd>,
    pub(super) shell_anchors: std::sync::Arc<Vec<isize>>,
    pub(super) skip_zorder_and_rgn_mutation: bool,
}

/// Shared single-device D3D11 + DirectComposition graphics state across all monitors and WGC.
pub(super) struct StageGpuShared {
    pub(super) hinst: HINSTANCE,
    pub(super) device: ID3D11Device,
    pub(super) context: ID3D11DeviceContext,
    pub(super) factory: IDXGIFactory2,
    pub(super) dcomp: IDCompositionDevice,
    pub(super) shaders: CompiledStageShaders,
    pub(super) trilinear_sampler: ID3D11SamplerState,
    pub(super) linear_clamp_sampler: ID3D11SamplerState,
    pub(super) blend_premul: ID3D11BlendState,
    pub(super) raster_cull_none: ID3D11RasterizerState,
    cb_card: ID3D11Buffer,
    cb_badge_group: ID3D11Buffer,
    cb_solid: ID3D11Buffer,
    pub(super) cb_blit: ID3D11Buffer,
    badge_inst_buf: ID3D11Buffer,
    badge_inst_srv: ID3D11ShaderResourceView,
    pub(super) fallback_card_srv: ID3D11ShaderResourceView,
}

impl StageGpuShared {
    pub(super) fn new() -> Result<Self, String> {
        let hmod = unsafe { GetModuleHandleW(None) }
            .map_err(|e| format!("GetModuleHandleW(stage): {e}"))?;
        let hinst = HINSTANCE(hmod.0);
        ensure_sidebar_window_class(hinst);

        let (device, context) = create_multithreaded_d3d11_device()?;
        let dxgi: IDXGIDevice = device
            .cast()
            .map_err(|e| format!("ID3D11Device -> IDXGIDevice: {e}"))?;
        let factory: IDXGIFactory2 = unsafe { dxgi.GetAdapter() }
            .and_then(|a| unsafe { a.GetParent() })
            .map_err(|e| format!("IDXGIFactory2: {e}"))?;
        let dcomp: IDCompositionDevice = unsafe { DCompositionCreateDevice(&dxgi) }
            .map_err(|e| format!("DCompositionCreateDevice: {e}"))?;

        let shaders = CompiledStageShaders::compile_all(&device)?;
        let trilinear_sampler = create_sampler(&device, true)?;
        let linear_clamp_sampler = create_sampler(&device, false)?;
        let blend_premul = create_premul_blend_state(&device)?;
        let raster_cull_none = create_raster_state(&device)?;

        let cb_card = create_dynamic_cbuf(&device, size_of::<CardUniforms>())?;
        let cb_badge_group = create_dynamic_cbuf(&device, size_of::<BadgeGroupUniforms>())?;
        let cb_solid = create_dynamic_cbuf(&device, size_of::<SolidUniforms>())?;
        let cb_blit = create_dynamic_cbuf(&device, size_of::<CropUniforms>())?;
        let (badge_inst_buf, badge_inst_srv) = create_badge_instance_buffer(
            &device,
            size_of::<BadgeInstanceGpu>() as u32,
            MAX_BADGE_INSTANCES_PER_DRAW as u32,
        )?;
        let fallback_card_srv = create_fallback_card_srv(&device)?;

        Ok(Self {
            hinst,
            device,
            context,
            factory,
            dcomp,
            shaders,
            trilinear_sampler,
            linear_clamp_sampler,
            blend_premul,
            raster_cull_none,
            cb_card,
            cb_badge_group,
            cb_solid,
            cb_blit,
            badge_inst_buf,
            badge_inst_srv,
            fallback_card_srv,
        })
    }

    pub(super) fn commit_dcomp(&self) {
        unsafe {
            let _ = self.dcomp.Commit();
        }
    }
}

pub(super) fn create_dcomp_swap_chain(
    gpu: &StageGpuShared,
    hwnd: HWND,
    w: u32,
    h: u32,
) -> Result<(IDXGISwapChain1, IDCompositionTarget, IDCompositionVisual), String> {
    let sc_desc = DXGI_SWAP_CHAIN_DESC1 {
        Width: w.max(8),
        Height: h.max(8),
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: 2,
        Scaling: DXGI_SCALING_STRETCH,
        SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
        AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
        ..Default::default()
    };
    let swap = unsafe { gpu.factory.CreateSwapChainForComposition(&gpu.device, &sc_desc, None) }
        .map_err(|e| format!("CreateSwapChainForComposition(Stage): {e}"))?;
    let target = unsafe { gpu.dcomp.CreateTargetForHwnd(hwnd, true) }
        .map_err(|e| format!("CreateTargetForHwnd(Stage): {e}"))?;
    let visual = unsafe { gpu.dcomp.CreateVisual() }
        .map_err(|e| format!("CreateVisual(Stage): {e}"))?;
    unsafe {
        visual.SetContent(&swap).map_err(|e| format!("Visual::SetContent: {e}"))?;
        target.SetRoot(&visual).map_err(|e| format!("Target::SetRoot: {e}"))?;
    }
    Ok((swap, target, visual))
}

pub(super) fn recreate_swap_rtv(
    swap: &IDXGISwapChain1,
    device: &ID3D11Device,
) -> Result<ID3D11RenderTargetView, String> {
    let backbuf: ID3D11Texture2D =
        unsafe { swap.GetBuffer(0) }.map_err(|e| format!("SwapChain::GetBuffer(Stage): {e}"))?;
    let mut rtv_opt = None;
    unsafe { device.CreateRenderTargetView(&backbuf, None, Some(&mut rtv_opt)) }
        .map_err(|e| format!("CreateRenderTargetView(Stage): {e}"))?;
    rtv_opt.ok_or_else(|| "null stage RTV".to_string())
}

pub(super) fn clear_swap_transparent(
    swap: &IDXGISwapChain1,
    rtv: Option<&ID3D11RenderTargetView>,
    gpu: &StageGpuShared,
) {
    if let Some(rtv) = rtv {
        let clear = [0.0f32, 0.0, 0.0, 0.0];
        unsafe {
            gpu.context.ClearRenderTargetView(rtv, &clear);
            gpu.context.OMSetRenderTargets(None, None);
            let _ = swap.Present(0, DXGI_PRESENT(0));
        }
        gpu.commit_dcomp();
    }
}

pub(super) fn position_stage_window_below_shell_overlays(
    hwnd: HWND,
    anchors: &[isize],
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    needs_show: bool,
) {
    if shell_compositor::is_shell_overlay_screenshot_yielded() {
        let mut flags = SWP_NOACTIVATE | SWP_NOOWNERZORDER;
        if needs_show {
            flags |= SWP_SHOWWINDOW;
        }
        unsafe {
            let _ = SetWindowPos(hwnd, Some(HWND_NOTOPMOST), x, y, w.max(8), h.max(8), flags);
            if needs_show {
                let _ = ShowWindow(hwnd, SW_SHOWNA);
            }
        }
        return;
    }

    let mut insert_after: Option<HWND> = None;
    let mut cur_opt = unsafe { GetTopWindow(None) }.ok();
    for _ in 0..48 {
        let Some(cur) = cur_opt else {
            break;
        };
        if cur.0.is_null() {
            break;
        }
        let ex = unsafe { GetWindowLongW(cur, GWL_EXSTYLE) } as u32;
        if (ex & WS_EX_TOPMOST.0) == 0 {
            break;
        }
        let raw = cur.0 as isize;
        if raw != 0 && anchors.contains(&raw) {
            insert_after = Some(cur);
        }
        cur_opt = unsafe { GetWindow(cur, GW_HWNDNEXT) }.ok();
    }

    let z_target = insert_after
        .filter(|h_after| *h_after != hwnd && unsafe { IsWindow(Some(*h_after)).as_bool() })
        .unwrap_or(HWND_TOPMOST);

    let mut flags = SWP_NOACTIVATE;
    if needs_show {
        flags |= SWP_SHOWWINDOW;
    }
    if insert_after.is_some_and(|a| a == hwnd) {
        flags |= SWP_NOZORDER;
    } else if z_target != HWND_TOPMOST {
        // `anchors` belong to the main STA UI thread while this runs on `stage-dcomp-t4`;
        // use `SWP_ASYNCWINDOWPOS` so Z-order updates never block across threads.
        let target_tid = unsafe { GetWindowThreadProcessId(z_target, None) };
        if target_tid != 0 && target_tid != unsafe { GetCurrentThreadId() } {
            flags |= SWP_ASYNCWINDOWPOS;
        }
    }
    unsafe {
        let _ = SetWindowPos(hwnd, Some(z_target), x, y, w.max(8), h.max(8), flags);
        if needs_show {
            let _ = ShowWindow(hwnd, SW_SHOWNA);
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn ensure_swap_geometry(
    hwnd: HWND,
    gpu: &StageGpuShared,
    swap: &IDXGISwapChain1,
    rtv_slot: &mut Option<ID3D11RenderTargetView>,
    cur_origin: &mut (i32, i32),
    cur_size: &mut (u32, u32),
    origin_phys: (i32, i32),
    size_phys: (u32, u32),
    shell_anchors: &[isize],
    needs_show: bool,
    allow_zorder_check: bool,
) -> Result<(), String> {
    let w = size_phys.0.max(8);
    let h = size_phys.1.max(8);
    let size_changed = *cur_size != (w, h);
    if *cur_origin != origin_phys || size_changed || needs_show {
        if allow_zorder_check {
            position_stage_window_below_shell_overlays(
                hwnd,
                shell_anchors,
                origin_phys.0,
                origin_phys.1,
                w as i32,
                h as i32,
                needs_show,
            );
        } else {
            let mut flags = SWP_NOZORDER | SWP_NOACTIVATE;
            if needs_show {
                flags |= SWP_SHOWWINDOW;
            }
            unsafe {
                let _ = SetWindowPos(hwnd, None, origin_phys.0, origin_phys.1, w as i32, h as i32, flags);
                if needs_show {
                    let _ = ShowWindow(hwnd, SW_SHOWNA);
                }
            }
        }
        *cur_origin = origin_phys;
    }
    if size_changed {
        unsafe {
            gpu.context.OMSetRenderTargets(None, None);
            *rtv_slot = None;
            gpu.context.Flush();
            swap.ResizeBuffers(2, w, h, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))
                .map_err(|e| format!("ResizeBuffers(Stage): {e}"))?;
        }
        *cur_size = (w, h);
        *rtv_slot = Some(recreate_swap_rtv(swap, &gpu.device)?);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_stage_scene(
    gpu: &StageGpuShared,
    rtv: &ID3D11RenderTargetView,
    swap: &IDXGISwapChain1,
    hwnd: HWND,
    icon_array_srv: &ID3D11ShaderResourceView,
    size_phys: (u32, u32),
    view_dip: (f32, f32),
    solid_pills: &[(Rect2D, f32, [f32; 4])],
    cards: &[StageCardDrawCmd],
    badge_groups: &[StageBadgeGroupDrawCmd],
) {
    let vp = D3D11_VIEWPORT {
        TopLeftX: 0.0,
        TopLeftY: 0.0,
        Width: size_phys.0 as f32,
        Height: size_phys.1 as f32,
        MinDepth: 0.0,
        MaxDepth: 1.0,
    };
    let clear = [0.0f32, 0.0, 0.0, 0.0];
    unsafe {
        let ctx = &gpu.context;
        ctx.ClearRenderTargetView(rtv, &clear);
        ctx.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
        ctx.RSSetViewports(Some(&[vp]));
        ctx.RSSetState(&gpu.raster_cull_none);
        ctx.OMSetBlendState(&gpu.blend_premul, None, 0xFFFF_FFFF);
        ctx.IASetInputLayout(None);
        ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
    }

    draw_solid_pills(gpu, view_dip, solid_pills);
    draw_cards_pass(gpu, view_dip, cards);
    draw_badges_pass(gpu, icon_array_srv, view_dip, badge_groups);

    unsafe {
        gpu.context.OMSetRenderTargets(None, None);
        let _ = swap.Present(0, DXGI_PRESENT(0));
        let _ = ValidateRect(Some(hwnd), None);
    }
}

fn draw_solid_pills(
    gpu: &StageGpuShared,
    view_dip: (f32, f32),
    solid_pills: &[(Rect2D, f32, [f32; 4])],
) {
    if solid_pills.is_empty() {
        return;
    }
    let ctx = &gpu.context;
    unsafe {
        ctx.VSSetShader(&gpu.shaders.solid_vs, None);
        ctx.PSSetShader(&gpu.shaders.solid_ps, None);
        for &(rect, radius, color) in solid_pills {
            let su = SolidUniforms {
                rect_dip: [rect.left, rect.top, rect.width(), rect.height()],
                view_radius: [view_dip.0, view_dip.1, radius, 0.0],
                color_rgba: color,
            };
            upload_dynamic_bytes(ctx, &gpu.cb_solid, pod_as_bytes(&su));
            ctx.VSSetConstantBuffers(0, Some(&[Some(gpu.cb_solid.clone())]));
            ctx.PSSetConstantBuffers(0, Some(&[Some(gpu.cb_solid.clone())]));
            ctx.Draw(4, 0);
        }
    }
}

fn draw_cards_pass(gpu: &StageGpuShared, view_dip: (f32, f32), cards: &[StageCardDrawCmd]) {
    if cards.is_empty() {
        return;
    }
    let ctx = &gpu.context;
    unsafe {
        ctx.VSSetShader(&gpu.shaders.card_vs, None);
        ctx.PSSetShader(&gpu.shaders.card_ps, None);
        for card in cards {
            let smp = if card.use_linear_lod0 {
                gpu.linear_clamp_sampler.clone()
            } else {
                gpu.trilinear_sampler.clone()
            };
            ctx.PSSetSamplers(0, Some(&[Some(smp)]));
            let margin = if card.direct_quad {
                0.0
            } else {
                card.shadow_margin_override.unwrap_or(STAGE_CARD_SHADOW_MARGIN_DIP)
            };
            let persp_d = card.perspective_d_override.unwrap_or(STAGE_PERSPECTIVE_D_DIP);
            let u = CardUniforms {
                view_persp: [view_dip.0, view_dip.1, persp_d, card.edge_sign],
                pivot_trans: [card.pose.pivot[0], card.pose.pivot[1], card.pose.group_tx, 0.0],
                scale_rot_margin: [
                    card.pose.group_scale,
                    card.pose.theta_y_rad,
                    margin,
                    card.corner_radius_dip,
                ],
                card_center_mode: [
                    card.pose.pivot[0] + card.center_rel_pivot[0],
                    card.pose.pivot[1] + card.center_rel_pivot[1],
                    card.center_rel_pivot[2],
                    if card.direct_quad { 1.0 } else { 0.0 },
                ],
                card_size_look: [card.width_dip, card.height_dip, card.dim_alpha, card.border_alpha],
                alpha_flags: [
                    card.shadow_alpha,
                    card.opacity,
                    if card.has_thumbnail { 1.0 } else { 0.0 },
                    if card.dark_mode { 1.0 } else { 0.0 },
                ],
                extra_flags: [
                    if card.reduce_transparency { 1.0 } else { 0.0 },
                    if card.direct_quad { 1.0 } else { 0.0 },
                    0.0,
                    0.0,
                ],
            };
            upload_dynamic_bytes(ctx, &gpu.cb_card, pod_as_bytes(&u));
            ctx.VSSetConstantBuffers(0, Some(&[Some(gpu.cb_card.clone())]));
            ctx.PSSetConstantBuffers(0, Some(&[Some(gpu.cb_card.clone())]));
            ctx.PSSetShaderResources(0, Some(&[Some(card.srv.clone())]));
            ctx.Draw(4, 0);
        }
    }
}

fn draw_badges_pass(
    gpu: &StageGpuShared,
    icon_array_srv: &ID3D11ShaderResourceView,
    view_dip: (f32, f32),
    badge_groups: &[StageBadgeGroupDrawCmd],
) {
    if badge_groups.is_empty() {
        return;
    }
    let ctx = &gpu.context;
    unsafe {
        ctx.VSSetShader(&gpu.shaders.badge_vs, None);
        ctx.PSSetShader(&gpu.shaders.badge_ps, None);
        ctx.VSSetShaderResources(0, Some(&[Some(gpu.badge_inst_srv.clone())]));
        ctx.PSSetShaderResources(1, Some(&[Some(icon_array_srv.clone())]));
        ctx.PSSetSamplers(0, Some(&[Some(gpu.trilinear_sampler.clone())]));
        for group in badge_groups {
            if group.items.is_empty() {
                continue;
            }
            let count = group.items.len().min(MAX_BADGE_INSTANCES_PER_DRAW);
            let persp_d = group.perspective_d_override.unwrap_or(STAGE_PERSPECTIVE_D_DIP);
            let gu = BadgeGroupUniforms {
                view_persp: [view_dip.0, view_dip.1, persp_d, group.edge_sign],
                pivot_trans: [group.pose.pivot[0], group.pose.pivot[1], group.pose.group_tx, 0.0],
                scale_rot: [group.pose.group_scale, group.pose.theta_y_rad, 0.0, 0.0],
            };
            let inst_arr: Vec<BadgeInstanceGpu> = group.items[..count]
                .iter()
                .map(|item| BadgeInstanceGpu {
                    center_and_size: [
                        group.pose.pivot[0] + item.center_rel_pivot[0],
                        group.pose.pivot[1] + item.center_rel_pivot[1],
                        item.center_rel_pivot[2],
                        item.size_dip,
                    ],
                    icon_params: [
                        item.slice_idx as f32,
                        item.opacity,
                        STAGE_BADGE_QUAD_PAD_RATIO,
                        0.0,
                    ],
                })
                .collect();
            upload_dynamic_bytes(ctx, &gpu.cb_badge_group, pod_as_bytes(&gu));
            upload_dynamic_bytes(ctx, &gpu.badge_inst_buf, pod_slice_as_bytes(&inst_arr));
            ctx.VSSetConstantBuffers(0, Some(&[Some(gpu.cb_badge_group.clone())]));
            ctx.DrawInstanced(4, count as u32, 0, 0);
        }
    }
}

#[inline]
pub(super) fn pod_as_bytes<T: Copy>(v: &T) -> &[u8] {
    unsafe { std::slice::from_raw_parts((v as *const T).cast::<u8>(), size_of::<T>()) }
}

#[inline]
fn pod_slice_as_bytes<T: Copy>(s: &[T]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(s.as_ptr().cast::<u8>(), std::mem::size_of_val(s)) }
}

pub(super) unsafe fn upload_dynamic_bytes(
    ctx: &ID3D11DeviceContext,
    buf: &ID3D11Buffer,
    bytes: &[u8],
) {
    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    if unsafe { ctx.Map(buf, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped)) }.is_ok()
        && !mapped.pData.is_null()
    {
        unsafe {
            copy_nonoverlapping(bytes.as_ptr(), mapped.pData.cast::<u8>(), bytes.len());
            ctx.Unmap(buf, 0);
        }
    }
}

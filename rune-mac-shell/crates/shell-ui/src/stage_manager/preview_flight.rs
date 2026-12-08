//! High-resolution offscreen `wgpu` verification renderers for 5-group/5-stack sidebar layouts
//! and `1:1` native-resolution `tc = 0.85` near-fullscreen flight sharpness checks.

use bytemuck::{Pod, Zeroable};
use rune::render::Gpu;

use super::layout::{
    STAGE_BADGE_QUAD_PAD_RATIO, STAGE_CARD_CORNER_RADIUS_SIDE_DIP, STAGE_CARD_SHADOW_MARGIN_DIP,
    StageBadgeInput, StageCardInput, WindowFlightEndpoints, compute_group_badges_layout_with_card,
    compute_group_cards_layout, evaluate_flight_frame_physical,
};
use super::matrix3d::{
    Rect2D, STAGE_PERSPECTIVE_D_DIP, SidebarEdge, compute_group_pose,
    compute_physical_swapchain_size, compute_sidebar_slot_rects,
};
use super::{BADGE_ICON_WGSL, CARD_3D_WGSL};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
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
#[derive(Clone, Copy, Pod, Zeroable)]
struct BadgeGroupUniforms {
    view_persp: [f32; 4],
    pivot_trans: [f32; 4],
    scale_rot: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct BadgeInstance {
    center_and_size: [f32; 4],
    meta: [f32; 4],
}

/// Renders a high-DPI (`720x1520` px) 5-group Stage Manager sidebar where Slot 0 displays
/// 5 stacked 3D window cards and 4 overlapping app badges without clipping.
pub fn render_stage_manager_5groups_preview_rgba(
    dark_mode: bool,
    reduce_transparency: bool,
) -> Option<(u32, u32, Vec<u8>)> {
    let (w_dip, h_dip, scale) = (360u32, 760u32, 2.0f32);
    let (pw, ph) = compute_physical_swapchain_size(w_dip as f32, h_dip as f32, scale);
    let (device, queue) = init_gpu()?;
    let fmt = wgpu::TextureFormat::Rgba8Unorm;
    let target = create_rt_tex(&device, pw, ph, fmt);
    let target_view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let (card_pl, card_bgl) = build_card_pl(&device, fmt);
    let (badge_pl, badge_bgl) = build_badge_pl(&device, fmt);
    let smp = device.create_sampler(&wgpu::SamplerDescriptor {
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Linear,
        ..Default::default()
    });
    let code_tex = upload_crisp_code_editor_tex(&device, &queue, 1024, 680);
    let icon_arr = upload_four_icons_array(&device, &queue);

    let slots = compute_sidebar_slot_rects(w_dip as f32, 34.0, h_dip as f32 - 36.0, SidebarEdge::Left, 5);
    let r = Rect2D::from_xywh(300.0, 90.0, 960.0, 640.0);
    let mut keep = Vec::new();
    let mut draws = Vec::new();
    let dark_f = if dark_mode { 1.0 } else { 0.0 };
    let rt_f = if reduce_transparency { 1.0 } else { 0.0 };

    for (slot_idx, slot_rect) in slots.iter().enumerate() {
        let count = if slot_idx == 0 { 5 } else { 1 + (slot_idx % 3) };
        let cards_in: Vec<StageCardInput> = (0..count)
            .map(|i| StageCardInput { hwnd: (slot_idx * 10 + i) as isize, desktop_rect_dip: r })
            .collect();
        let badges_in = if slot_idx == 0 {
            vec![
                StageBadgeInput { app_key: "a".into(), slice_idx: 0 },
                StageBadgeInput { app_key: "b".into(), slice_idx: 1 },
                StageBadgeInput { app_key: "c".into(), slice_idx: 2 },
                StageBadgeInput { app_key: "d".into(), slice_idx: 3 },
            ]
        } else {
            vec![StageBadgeInput { app_key: "b".into(), slice_idx: (slot_idx % 4) as u32 }]
        };
        let hover_t = if slot_idx == 0 { 0.35 } else { 0.0 };
        let pose = compute_group_pose(*slot_rect, SidebarEdge::Left, hover_t);
        let (_, cards) = compute_group_cards_layout(&cards_in, *slot_rect, SidebarEdge::Left, hover_t);
        let view_persp = [w_dip as f32, h_dip as f32, STAGE_PERSPECTIVE_D_DIP, 1.0];
        let pivot_trans = [pose.pivot[0], pose.pivot[1], pose.group_tx, 0.0];
        for c in &cards {
            let u = CardUniforms {
                view_persp,
                pivot_trans,
                scale_rot_margin: [
                    pose.group_scale,
                    pose.theta_y_rad,
                    STAGE_CARD_SHADOW_MARGIN_DIP,
                    STAGE_CARD_CORNER_RADIUS_SIDE_DIP,
                ],
                card_center_mode: [
                    pose.pivot[0] + c.center_rel_pivot[0],
                    pose.pivot[1] + c.center_rel_pivot[1],
                    c.center_rel_pivot[2],
                    0.0,
                ],
                card_size_look: [c.width_dip, c.height_dip, c.dim_alpha, 0.34],
                alpha_flags: [1.0, 1.0, 1.0, dark_f],
                extra_flags: [rt_f, 0.0, 0.0, 0.0],
            };
            let ub = create_buf(&device, &queue, wgpu::BufferUsages::UNIFORM, bytemuck::bytes_of(&u));
            draws.push((keep.len(), false, 1));
            keep.push(device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &card_bgl,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: ub.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&code_tex) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&smp) },
                ],
            }));
        }
        let badges = compute_group_badges_layout_with_card(
            &badges_in,
            *slot_rect,
            SidebarEdge::Left,
            hover_t,
            cards.last(),
        );
        if !badges.is_empty() {
            let gu = BadgeGroupUniforms {
                view_persp,
                pivot_trans,
                scale_rot: [pose.group_scale, pose.theta_y_rad, 0.0, 0.0],
            };
            let inst: Vec<BadgeInstance> = badges
                .iter()
                .map(|b| BadgeInstance {
                    center_and_size: [
                        pose.pivot[0] + b.center_rel_pivot[0],
                        pose.pivot[1] + b.center_rel_pivot[1],
                        b.center_rel_pivot[2],
                        b.size_dip,
                    ],
                    meta: [b.slice_idx as f32, 1.0, STAGE_BADGE_QUAD_PAD_RATIO, 0.0],
                })
                .collect();
            let gb = create_buf(&device, &queue, wgpu::BufferUsages::UNIFORM, bytemuck::bytes_of(&gu));
            let ib = create_buf(&device, &queue, wgpu::BufferUsages::STORAGE, bytemuck::cast_slice(&inst));
            draws.push((keep.len(), true, inst.len() as u32));
            keep.push(device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &badge_bgl,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: gb.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: ib.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&icon_arr) },
                    wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::Sampler(&smp) },
                ],
            }));
        }
    }
    let bg = match (dark_mode, reduce_transparency) {
        (true, false) => wgpu::Color { r: 0.08, g: 0.10, b: 0.17, a: 1.0 },
        (true, true) => wgpu::Color { r: 0.11, g: 0.12, b: 0.15, a: 1.0 },
        (false, false) => wgpu::Color { r: 0.82, g: 0.86, b: 0.94, a: 1.0 },
        (false, true) => wgpu::Color { r: 0.90, g: 0.91, b: 0.94, a: 1.0 },
    };
    render_and_read(&device, &queue, &target, &target_view, pw, ph, bg, &card_pl, &badge_pl, &keep, &draws)
}

/// Renders a `1920x1080` physical-pixel flight snapshot at `tc` (`0.85` near-fullscreen expansion)
/// binding a `1:1` full-resolution synthetic IDE/code texture so fine code lines remain crisp.
pub fn render_stage_manager_flight_sharpness_rgba(tc: f32) -> Option<(u32, u32, Vec<u8>)> {
    let scale = 1.5f32;
    let (mon_w_dip, mon_h_dip) = (1280.0f32, 720.0f32);
    let (pw, ph) = compute_physical_swapchain_size(mon_w_dip, mon_h_dip, scale); // 1920x1080
    let (device, queue) = init_gpu()?;
    let fmt = wgpu::TextureFormat::Rgba8Unorm;
    let target = create_rt_tex(&device, pw, ph, fmt);
    let target_view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let (card_pl, card_bgl) = build_card_pl(&device, fmt);
    let (_badge_pl, _) = build_badge_pl(&device, fmt);
    let lod0_smp = device.create_sampler(&wgpu::SamplerDescriptor {
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Nearest,
        lod_min_clamp: 0.0,
        lod_max_clamp: 0.0,
        ..Default::default()
    });
    let full_res_view = upload_crisp_code_editor_tex(&device, &queue, 1560, 920);

    let slot = Rect2D::from_xywh(16.0, 220.0, 150.0, 110.0);
    let desk = Rect2D::from_xywh(140.0, 48.0, 1040.0, 613.3333);
    let cards_in = vec![StageCardInput { hwnd: 1, desktop_rect_dip: desk }];
    let (_, laid) = compute_group_cards_layout(&cards_in, slot, SidebarEdge::Left, 0.0);
    let ep = WindowFlightEndpoints {
        hwnd: 1,
        card_index: 0,
        edge: SidebarEdge::Left,
        side_pose: compute_group_pose(slot, SidebarEdge::Left, 0.0),
        side_card: laid[0],
        desk_rect_dip: desk,
    };
    let phys = evaluate_flight_frame_physical(&ep, tc, true, scale);
    let u = CardUniforms {
        view_persp: [pw as f32, ph as f32, phys.perspective_d_px, 1.0],
        pivot_trans: [phys.pose.pivot[0], phys.pose.pivot[1], phys.pose.group_tx, 0.0],
        scale_rot_margin: [
            phys.pose.group_scale,
            phys.pose.theta_y_rad,
            phys.shadow_margin_px,
            phys.corner_radius_px,
        ],
        card_center_mode: [
            phys.pose.pivot[0] + phys.center_rel_pivot_px[0],
            phys.pose.pivot[1] + phys.center_rel_pivot_px[1],
            phys.center_rel_pivot_px[2],
            0.0,
        ],
        card_size_look: [phys.width_px, phys.height_px, phys.dim_alpha, phys.border_alpha],
        alpha_flags: [phys.shadow_alpha, 1.0, 1.0, 1.0],
        extra_flags: [0.0; 4],
    };
    let ub = create_buf(&device, &queue, wgpu::BufferUsages::UNIFORM, bytemuck::bytes_of(&u));
    let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &card_bgl,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: ub.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&full_res_view) },
            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&lod0_smp) },
        ],
    });
    let keep = [bg];
    let draws = [(0usize, false, 1u32)];
    let dummy_badge_pl = build_badge_pl(&device, fmt).0;
    render_and_read(
        &device,
        &queue,
        &target,
        &target_view,
        pw,
        ph,
        wgpu::Color { r: 0.06, g: 0.08, b: 0.14, a: 1.0 },
        &card_pl,
        &dummy_badge_pl,
        &keep,
        &draws,
    )
}

fn init_gpu() -> Option<(wgpu::Device, wgpu::Queue)> {
    let inst = Gpu::instance();
    let adapter = pollster::block_on(inst.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        ..Default::default()
    }))
    .ok()?;
    let mut lim = wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits());
    lim.max_non_sampler_bindings = 1_024.min(adapter.limits().max_non_sampler_bindings);
    pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: lim,
        memory_hints: wgpu::MemoryHints::Manual {
            suballocated_device_memory_block_size: (4 * 1024 * 1024)..(4 * 1024 * 1024),
        },
        ..Default::default()
    }))
    .ok()
}

fn create_rt_tex(d: &wgpu::Device, w: u32, h: u32, format: wgpu::TextureFormat) -> wgpu::Texture {
    d.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

fn create_buf(d: &wgpu::Device, q: &wgpu::Queue, usage: wgpu::BufferUsages, data: &[u8]) -> wgpu::Buffer {
    let b = d.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: (data.len() as u64).max(16),
        usage: usage | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    q.write_buffer(&b, 0, data);
    b
}

fn build_card_pl(d: &wgpu::Device, fmt: wgpu::TextureFormat) -> (wgpu::RenderPipeline, wgpu::BindGroupLayout) {
    let sh = d.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(CARD_3D_WGSL.into()),
    });
    let bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    });
    let pl = make_pipeline(d, &bgl, &sh, "vs_card_3d", "fs_card_3d", fmt);
    (pl, bgl)
}

fn build_badge_pl(d: &wgpu::Device, fmt: wgpu::TextureFormat) -> (wgpu::RenderPipeline, wgpu::BindGroupLayout) {
    let sh = d.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(BADGE_ICON_WGSL.into()),
    });
    let bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2Array,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    });
    let pl = make_pipeline(d, &bgl, &sh, "vs_badge_icon", "fs_badge_icon", fmt);
    (pl, bgl)
}

fn make_pipeline(
    d: &wgpu::Device,
    bgl: &wgpu::BindGroupLayout,
    sh: &wgpu::ShaderModule,
    vs: &str,
    fs: &str,
    fmt: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[Some(bgl)],
        immediate_size: 0,
    });
    d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: None,
        layout: Some(&layout),
        vertex: wgpu::VertexState { module: sh, entry_point: Some(vs), compilation_options: Default::default(), buffers: &[] },
        primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: sh,
            entry_point: Some(fs),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: fmt,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn upload_crisp_code_editor_tex(d: &wgpu::Device, q: &wgpu::Queue, w: u32, h: u32) -> wgpu::TextureView {
    let mut px = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let off = ((y * w + x) * 4) as usize;
            let mut rgb: [u8; 3] = if y < 44 {
                [38, 42, 52]
            } else if x < 240 {
                [26, 29, 38]
            } else {
                [20, 23, 31]
            };
            if y < 44 && (18..=28).contains(&y) {
                if (20..=30).contains(&x) { rgb = [255, 95, 86]; }
                else if (40..=50).contains(&x) { rgb = [255, 189, 46]; }
                else if (60..=70).contains(&x) { rgb = [39, 201, 63]; }
            } else if y >= 64 && x >= 270 && x < w - 48 && (y % 26) < 10 {
                let row = y / 26;
                let line_len = 180 + ((row * 97) % 720);
                if x < 292 && (y % 26) < 8 {
                    rgb = [110, 122, 148]; // crisp line number glyphs
                } else if x >= 312 && x < 312 + line_len && (x % 9) < 7 {
                    rgb = match (x / 72 + row) % 4 {
                        0 => [130, 178, 255],
                        1 => [166, 226, 152],
                        2 => [248, 200, 128],
                        _ => [226, 232, 244],
                    };
                }
            }
            px[off..off + 4].copy_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
    }
    let tex = d.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    q.write_texture(
        wgpu::TexelCopyTextureInfo { texture: &tex, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
        &px,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: Some(h) },
        wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
    );
    tex.create_view(&wgpu::TextureViewDescriptor::default())
}

fn upload_four_icons_array(d: &wgpu::Device, q: &wgpu::Queue) -> wgpu::TextureView {
    let palette = [[64, 156, 255], [48, 209, 88], [255, 159, 10], [191, 90, 242]];
    let tex = d.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width: 128, height: 128, depth_or_array_layers: 4 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    for (layer, col) in palette.into_iter().enumerate() {
        let mut px = vec![0u8; 128 * 128 * 4];
        for y in 12..116usize {
            for x in 12..116usize {
                let off = (y * 128 + x) * 4;
                let inner = (38..90).contains(&x) && (38..90).contains(&y);
                let rgb = if inner { [248, 250, 255] } else { col };
                px[off..off + 4].copy_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
            }
        }
        q.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &tex, mip_level: 0, origin: wgpu::Origin3d { x: 0, y: 0, z: layer as u32 }, aspect: wgpu::TextureAspect::All },
            &px,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(128 * 4), rows_per_image: Some(128) },
            wgpu::Extent3d { width: 128, height: 128, depth_or_array_layers: 1 },
        );
    }
    tex.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() })
}

#[allow(clippy::too_many_arguments)]
fn render_and_read(
    d: &wgpu::Device,
    q: &wgpu::Queue,
    target: &wgpu::Texture,
    view: &wgpu::TextureView,
    w: u32,
    h: u32,
    bg: wgpu::Color,
    card_pl: &wgpu::RenderPipeline,
    badge_pl: &wgpu::RenderPipeline,
    bgs: &[wgpu::BindGroup],
    draws: &[(usize, bool, u32)],
) -> Option<(u32, u32, Vec<u8>)> {
    let mut enc = d.create_command_encoder(&Default::default());
    {
        let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(bg), store: wgpu::StoreOp::Store },
            })],
            ..Default::default()
        });
        for &(idx, is_badge, inst) in draws {
            rp.set_pipeline(if is_badge { badge_pl } else { card_pl });
            rp.set_bind_group(0, &bgs[idx], &[]);
            rp.draw(0..4, 0..inst);
        }
    }
    let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let bpr = (w * 4).div_ceil(align) * align;
    let rb = d.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(bpr * h),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    enc.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo { texture: target, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
        wgpu::TexelCopyBufferInfo { buffer: &rb, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(bpr), rows_per_image: Some(h) } },
        wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
    );
    q.submit(Some(enc.finish()));
    let slice = rb.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |r| { let _ = tx.send(r); });
    let _ = d.poll(wgpu::PollType::Wait { submission_index: None, timeout: None });
    rx.recv().ok()?.ok()?;
    let map = slice.get_mapped_range().ok()?;
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for row in 0..h as usize {
        let s = row * bpr as usize;
        out.extend_from_slice(&map[s..s + (w as usize * 4)]);
    }
    drop(map);
    rb.unmap();
    Some((w, h, out))
}

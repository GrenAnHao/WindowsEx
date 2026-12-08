//! Headless `wgpu` preview renderer for verifying Stage Manager 3D cards, anti-aliasing,
//! soft shadows, Left/Right edge mirroring, and `Texture2DArray` `LOD 2.5` badge shadows.

use bytemuck::{Pod, Zeroable};
use rune::render::Gpu;

use super::fan_layout::{
    StageFanCardInput, StageFanGroupParams, solve_stage_fan_group,
};
use super::fsm_types::StageAnimMode;
use super::layout::{
    STAGE_BADGE_QUAD_PAD_RATIO, STAGE_CARD_CORNER_RADIUS_SIDE_DIP, STAGE_CARD_SHADOW_MARGIN_DIP,
    StageBadgeInput, StageCardInput, compute_group_badges_layout_with_card,
    compute_group_cards_layout,
};
use super::matrix3d::{
    Rect2D, STAGE_PERSPECTIVE_D_DIP, SidebarEdge, GroupPose3D, compute_group_pose,
    compute_sidebar_slot_rects,
};
use super::{BADGE_ICON_WGSL, CARD_3D_WGSL};

/// Configuration for rendering an offscreen Stage Manager M1 verification snapshot.
#[derive(Clone, Copy, Debug)]
pub struct StagePreviewConfig {
    pub width_dip: u32,
    pub height_dip: u32,
    pub scale: f32,
    pub edge: SidebarEdge,
    pub hovered_slot: Option<usize>,
    pub drag_highlight_slot: Option<usize>,
    pub dark_mode: bool,
    pub reduce_transparency: bool,
}

impl Default for StagePreviewConfig {
    fn default() -> Self {
        Self {
            width_dip: 420,
            height_dip: 540,
            scale: 2.0,
            edge: SidebarEdge::Left,
            hovered_slot: Some(1),
            drag_highlight_slot: None,
            dark_mode: true,
            reduce_transparency: false,
        }
    }
}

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

/// Renders a multi-group Stage Manager sidebar preview (`Mode A` + `Mode B` + translucent window +
/// white card with white app icon `LOD 2.5` shadow) to straight/premultiplied RGBA8 pixels.
pub fn render_stage_manager_preview_rgba(cfg: StagePreviewConfig) -> Option<(u32, u32, Vec<u8>)> {
    render_preview_target(cfg, None)
}

/// Renders an offscreen 680x480 Stage Manager fan preview (`Native` / `Strip` / `Arc`, Left/Right
/// edge mirroring, 1:1 badge separation, zero blue box) for visual verification.
pub fn render_stage_manager_fan_preview_rgba(
    anim_mode: StageAnimMode,
    edge: SidebarEdge,
    hovered_slot: Option<usize>,
    mag_slot: Option<usize>,
    dark_mode: bool,
    reduce_transparency: bool,
) -> Option<(u32, u32, Vec<u8>)> {
    let cfg = StagePreviewConfig {
        width_dip: 680,
        height_dip: 480,
        scale: 2.0,
        edge,
        hovered_slot,
        drag_highlight_slot: mag_slot,
        dark_mode,
        reduce_transparency,
    };
    render_preview_target(cfg, Some(anim_mode))
}

fn render_preview_target(
    cfg: StagePreviewConfig,
    fan_mode: Option<StageAnimMode>,
) -> Option<(u32, u32, Vec<u8>)> {
    let (device, queue) = init_preview_gpu()?;
    let pw = ((cfg.width_dip as f32) * cfg.scale).round().max(1.0) as u32;
    let ph = ((cfg.height_dip as f32) * cfg.scale).round().max(1.0) as u32;
    let fmt = wgpu::TextureFormat::Rgba8Unorm;

    let target_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("stage-preview-rt"),
        size: wgpu::Extent3d { width: pw, height: ph, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: fmt,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let target_view = target_tex.create_view(&wgpu::TextureViewDescriptor::default());

    let (card_pipeline, card_bgl) = build_card_pipeline(&device, fmt);
    let (badge_pipeline, badge_bgl) = build_badge_pipeline(&device, fmt);
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("stage-trilinear-smp"),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Linear,
        ..Default::default()
    });
    let win_views = [
        upload_window_tex(&device, &queue, 0),
        upload_window_tex(&device, &queue, 1),
        upload_window_tex(&device, &queue, 2),
    ];
    let icon_array_view = upload_icon_array(&device, &queue);
    let top_pad = if fan_mode.is_some() { 24.0 } else { 36.0 };
    let slots = compute_sidebar_slot_rects(
        cfg.width_dip as f32,
        top_pad,
        cfg.height_dip as f32 - top_pad,
        cfg.edge,
        3,
    );
    let groups = sample_preview_groups();
    let ctx = PreviewSceneCtx {
        device: &device,
        queue: &queue,
        cfg,
        win_views: &win_views,
        icon_array_view: &icon_array_view,
        sampler: &sampler,
        card_bgl: &card_bgl,
        badge_bgl: &badge_bgl,
    };

    let mut keep_bgs = Vec::new();
    let mut draws = Vec::new();
    for (slot_idx, slot_rect) in slots.iter().enumerate() {
        match fan_mode {
            Some(anim_mode) => record_fan_slot_draws(
                &ctx,
                anim_mode,
                slot_idx,
                *slot_rect,
                &groups[slot_idx],
                &mut keep_bgs,
                &mut draws,
            ),
            None => record_slot_draws(&ctx, slot_idx, *slot_rect, &groups[slot_idx], &mut keep_bgs, &mut draws),
        }
    }

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("stage-preview-encoder"),
    });
    encode_preview_pass(
        &mut encoder,
        &target_view,
        preview_bg_color(cfg),
        &card_pipeline,
        &badge_pipeline,
        &keep_bgs,
        &draws,
    );
    let (_, _, rgba) = readback_preview_rgba(&device, &queue, encoder, &target_tex, pw, ph)?;
    Some((pw, ph, rgba))
}

fn init_preview_gpu() -> Option<(wgpu::Device, wgpu::Queue)> {
    let instance = Gpu::instance();
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: None,
        force_fallback_adapter: false,
        apply_limit_buckets: false,
    }))
    .ok()?;
    let adapter_limits = adapter.limits();
    let mut required_limits =
        wgpu::Limits::downlevel_defaults().using_resolution(adapter_limits.clone());
    required_limits.max_non_sampler_bindings = 1_024.min(adapter_limits.max_non_sampler_bindings);

    pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("stage-manager-preview"),
        required_features: wgpu::Features::empty(),
        required_limits,
        memory_hints: wgpu::MemoryHints::Manual {
            suballocated_device_memory_block_size: (4 * 1024 * 1024)..(4 * 1024 * 1024),
        },
        trace: wgpu::Trace::Off,
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
    }))
    .ok()
}

fn preview_bg_color(cfg: StagePreviewConfig) -> wgpu::Color {
    if cfg.reduce_transparency {
        if cfg.dark_mode {
            wgpu::Color { r: 0.10, g: 0.11, b: 0.14, a: 1.0 }
        } else {
            wgpu::Color { r: 0.90, g: 0.91, b: 0.94, a: 1.0 }
        }
    } else if cfg.dark_mode {
        wgpu::Color { r: 0.07, g: 0.09, b: 0.16, a: 1.0 }
    } else {
        wgpu::Color { r: 0.80, g: 0.85, b: 0.94, a: 1.0 }
    }
}

fn sample_preview_groups() -> [(Vec<StageCardInput>, Vec<StageBadgeInput>, usize); 3] {
    [
        // Slot 0: Mode A (3 overlapping white document windows + white-on-white icon!)
        (
            vec![
                StageCardInput { hwnd: 101, desktop_rect_dip: Rect2D::from_xywh(300.0, 100.0, 960.0, 680.0) },
                StageCardInput { hwnd: 102, desktop_rect_dip: Rect2D::from_xywh(320.0, 120.0, 960.0, 680.0) },
                StageCardInput { hwnd: 103, desktop_rect_dip: Rect2D::from_xywh(340.0, 130.0, 960.0, 680.0) },
            ],
            vec![StageBadgeInput { app_key: "notes".into(), slice_idx: 0 }],
            0,
        ),
        // Slot 1: Mode B (2 tiled cross-app windows: IDE + Terminal + 2 overlapping badges)
        (
            vec![
                StageCardInput { hwnd: 201, desktop_rect_dip: Rect2D::from_xywh(120.0, 80.0, 760.0, 760.0) },
                StageCardInput { hwnd: 202, desktop_rect_dip: Rect2D::from_xywh(920.0, 120.0, 680.0, 640.0) },
            ],
            vec![
                StageBadgeInput { app_key: "ide".into(), slice_idx: 1 },
                StageBadgeInput { app_key: "term".into(), slice_idx: 2 },
            ],
            1,
        ),
        // Slot 2: 3 different apps (3 overlapping badges + translucent acrylic terminal front)
        (
            vec![
                StageCardInput { hwnd: 301, desktop_rect_dip: Rect2D::from_xywh(200.0, 120.0, 800.0, 600.0) },
                StageCardInput { hwnd: 302, desktop_rect_dip: Rect2D::from_xywh(230.0, 140.0, 800.0, 600.0) },
                StageCardInput { hwnd: 303, desktop_rect_dip: Rect2D::from_xywh(250.0, 150.0, 800.0, 600.0) },
            ],
            vec![
                StageBadgeInput { app_key: "term".into(), slice_idx: 2 },
                StageBadgeInput { app_key: "notes".into(), slice_idx: 0 },
                StageBadgeInput { app_key: "ide".into(), slice_idx: 1 },
            ],
            2,
        ),
    ]
}

struct PreviewSceneCtx<'a> {
    device: &'a wgpu::Device,
    queue: &'a wgpu::Queue,
    cfg: StagePreviewConfig,
    win_views: &'a [wgpu::TextureView],
    icon_array_view: &'a wgpu::TextureView,
    sampler: &'a wgpu::Sampler,
    card_bgl: &'a wgpu::BindGroupLayout,
    badge_bgl: &'a wgpu::BindGroupLayout,
}

impl PreviewSceneCtx<'_> {
    fn view_persp(&self) -> [f32; 4] {
        [
            self.cfg.width_dip as f32,
            self.cfg.height_dip as f32,
            STAGE_PERSPECTIVE_D_DIP,
            self.cfg.edge.dir(),
        ]
    }

    fn push_card_draw(
        &self,
        pose: GroupPose3D,
        center_rel_pivot: [f32; 3],
        size_look: [f32; 4],
        tex_idx: usize,
        keep_bgs: &mut Vec<wgpu::BindGroup>,
        draws: &mut Vec<(usize, bool, u32)>,
    ) {
        let dark_f = if self.cfg.dark_mode { 1.0 } else { 0.0 };
        let rt_f = if self.cfg.reduce_transparency { 1.0 } else { 0.0 };
        let u = CardUniforms {
            view_persp: self.view_persp(),
            pivot_trans: [pose.pivot[0], pose.pivot[1], pose.group_tx, 0.0],
            scale_rot_margin: [
                pose.group_scale,
                pose.theta_y_rad,
                STAGE_CARD_SHADOW_MARGIN_DIP,
                STAGE_CARD_CORNER_RADIUS_SIDE_DIP,
            ],
            card_center_mode: [
                pose.pivot[0] + center_rel_pivot[0],
                pose.pivot[1] + center_rel_pivot[1],
                center_rel_pivot[2],
                0.0,
            ],
            card_size_look: size_look,
            alpha_flags: [1.0, 1.0, 1.0, dark_f],
            extra_flags: [rt_f, 0.0, 0.0, 0.0],
        };
        let ubuf = create_init_buffer(self.device, self.queue, wgpu::BufferUsages::UNIFORM, bytemuck::bytes_of(&u));
        let tex_view = &self.win_views[tex_idx % self.win_views.len()];
        let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("card-bg"),
            layout: self.card_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: ubuf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(tex_view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(self.sampler) },
            ],
        });
        draws.push((keep_bgs.len(), false, 1));
        keep_bgs.push(bg);
    }

    fn push_badge_draws(
        &self,
        pose: GroupPose3D,
        insts: &[BadgeInstance],
        keep_bgs: &mut Vec<wgpu::BindGroup>,
        draws: &mut Vec<(usize, bool, u32)>,
    ) {
        if insts.is_empty() {
            return;
        }
        let gu = BadgeGroupUniforms {
            view_persp: self.view_persp(),
            pivot_trans: [pose.pivot[0], pose.pivot[1], pose.group_tx, 0.0],
            scale_rot: [pose.group_scale, pose.theta_y_rad, 0.0, 0.0],
        };
        let gbuf = create_init_buffer(self.device, self.queue, wgpu::BufferUsages::UNIFORM, bytemuck::bytes_of(&gu));
        let ibuf = create_init_buffer(self.device, self.queue, wgpu::BufferUsages::STORAGE, bytemuck::cast_slice(insts));
        let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("badge-bg"),
            layout: self.badge_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: gbuf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: ibuf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(self.icon_array_view) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::Sampler(self.sampler) },
            ],
        });
        draws.push((keep_bgs.len(), true, insts.len() as u32));
        keep_bgs.push(bg);
    }
}

fn record_slot_draws(
    ctx: &PreviewSceneCtx<'_>,
    slot_idx: usize,
    slot_rect: Rect2D,
    group: &(Vec<StageCardInput>, Vec<StageBadgeInput>, usize),
    keep_bgs: &mut Vec<wgpu::BindGroup>,
    draws: &mut Vec<(usize, bool, u32)>,
) {
    let hover_t = if ctx.cfg.hovered_slot == Some(slot_idx) { 1.0 } else { 0.0 };
    let mag_t = if ctx.cfg.drag_highlight_slot == Some(slot_idx) { 1.0 } else { 0.0 };
    let mut pose = compute_group_pose(slot_rect, ctx.cfg.edge, hover_t);
    pose.group_scale += 0.075 * mag_t;
    pose.group_tx += ctx.cfg.edge.dir() * 5.0 * mag_t;
    let border_alpha = (0.34 + 0.14 * hover_t + 0.22 * mag_t).min(0.68);
    let (_mode, cards) = compute_group_cards_layout(&group.0, slot_rect, ctx.cfg.edge, hover_t);
    for card in &cards {
        ctx.push_card_draw(
            pose,
            card.center_rel_pivot,
            [card.width_dip, card.height_dip, card.dim_alpha, border_alpha],
            group.2 + card.card_index,
            keep_bgs,
            draws,
        );
    }
    let badges = compute_group_badges_layout_with_card(
        &group.1,
        slot_rect,
        ctx.cfg.edge,
        hover_t,
        cards.last(),
    );
    let inst_vec: Vec<BadgeInstance> = badges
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
    ctx.push_badge_draws(pose, &inst_vec, keep_bgs, draws);
}

fn record_fan_slot_draws(
    ctx: &PreviewSceneCtx<'_>,
    anim_mode: StageAnimMode,
    slot_idx: usize,
    slot_rect: Rect2D,
    group: &(Vec<StageCardInput>, Vec<StageBadgeInput>, usize),
    keep_bgs: &mut Vec<wgpu::BindGroup>,
    draws: &mut Vec<(usize, bool, u32)>,
) {
    let is_hovered = ctx.cfg.hovered_slot == Some(slot_idx);
    let hover_t = if is_hovered { 1.0 } else { 0.0 };
    let fan_t = if is_hovered && anim_mode.expand_on_hover() && group.0.len() > 1 {
        1.0
    } else {
        0.0
    };
    let mag_t = if ctx.cfg.drag_highlight_slot == Some(slot_idx) { 1.0 } else { 0.0 };
    let picked_hwnd = if fan_t > 0.5 { group.0.last().map(|c| c.hwnd) } else { None };
    let inputs: Vec<StageFanCardInput> = group
        .0
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let badge = (!group.1.is_empty()).then(|| &group.1[i % group.1.len()]);
            StageFanCardInput {
                hwnd: c.hwnd,
                app_key: badge.map_or_else(|| "notes".to_string(), |b| b.app_key.clone()),
                slice_idx: badge.map_or(0, |b| b.slice_idx),
                desktop_rect_dip: c.desktop_rect_dip,
                pick_t: if picked_hwnd == Some(c.hwnd) { 1.0 } else { 0.0 },
                drop_dx: 0.0,
                drop_dy: 0.0,
                drop_scale: 0.0,
            }
        })
        .collect();
    let solved = solve_stage_fan_group(
        &inputs,
        StageFanGroupParams {
            view_w_dip: ctx.cfg.width_dip as f32,
            slot_rect,
            edge: ctx.cfg.edge,
            anim_mode,
            hover_t,
            fan_t,
            mag_t,
            is_hovered,
            hovered_hwnd: picked_hwnd,
        },
    );
    for (idx, card) in solved.cards.iter().enumerate() {
        ctx.push_card_draw(
            card.pose,
            card.center_rel_pivot,
            [card.width_dip, card.height_dip, card.dim_alpha, card.border_alpha],
            group.2 + idx,
            keep_bgs,
            draws,
        );
    }
    let mut icons: Vec<_> = solved
        .cards
        .iter()
        .filter(|c| c.icon.opacity > 0.01)
        .map(|c| c.icon)
        .collect();
    icons.sort_by(|a, b| a.painter_key.total_cmp(&b.painter_key));
    for ic in icons {
        let inst = BadgeInstance {
            center_and_size: [
                ic.pose.pivot[0] + ic.center_rel_pivot[0],
                ic.pose.pivot[1] + ic.center_rel_pivot[1],
                ic.center_rel_pivot[2],
                ic.size_dip,
            ],
            meta: [ic.slice_idx as f32, ic.opacity, STAGE_BADGE_QUAD_PAD_RATIO, 0.0],
        };
        ctx.push_badge_draws(ic.pose, &[inst], keep_bgs, draws);
    }
}

fn encode_preview_pass(
    encoder: &mut wgpu::CommandEncoder,
    target_view: &wgpu::TextureView,
    bg_color: wgpu::Color,
    card_pipeline: &wgpu::RenderPipeline,
    badge_pipeline: &wgpu::RenderPipeline,
    keep_bgs: &[wgpu::BindGroup],
    draws: &[(usize, bool, u32)],
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("stage-preview-pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target_view,
            resolve_target: None,
            depth_slice: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(bg_color),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    for &(bg_idx, is_badge, inst_count) in draws {
        if is_badge {
            pass.set_pipeline(badge_pipeline);
            pass.set_bind_group(0, &keep_bgs[bg_idx], &[]);
            pass.draw(0..4, 0..inst_count);
        } else {
            pass.set_pipeline(card_pipeline);
            pass.set_bind_group(0, &keep_bgs[bg_idx], &[]);
            pass.draw(0..4, 0..1);
        }
    }
}

fn readback_preview_rgba(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    mut encoder: wgpu::CommandEncoder,
    target_tex: &wgpu::Texture,
    pw: u32,
    ph: u32,
) -> Option<(u32, u32, Vec<u8>)> {
    let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let padded_row = (pw * 4).div_ceil(align) * align;
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("stage-preview-rb"),
        size: u64::from(padded_row) * u64::from(ph),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        target_tex.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &staging,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded_row),
                rows_per_image: Some(ph),
            },
        },
        wgpu::Extent3d { width: pw, height: ph, depth_or_array_layers: 1 },
    );
    queue.submit([encoder.finish()]);

    let slice = staging.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r);
    });
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    rx.recv().ok()?.ok()?;
    let mapped = slice.get_mapped_range().ok()?;
    let row_bytes = (pw * 4) as usize;
    let mut out = vec![0u8; row_bytes * ph as usize];
    for y in 0..ph as usize {
        let src = &mapped[y * (padded_row as usize)..y * (padded_row as usize) + row_bytes];
        out[y * row_bytes..(y + 1) * row_bytes].copy_from_slice(src);
    }
    drop(mapped);
    staging.unmap();
    Some((pw, ph, out))
}

fn premultiply_blend() -> wgpu::BlendState {
    wgpu::BlendState {
        color: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        },
        alpha: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        },
    }
}

fn build_card_pipeline(
    device: &wgpu::Device,
    fmt: wgpu::TextureFormat,
) -> (wgpu::RenderPipeline, wgpu::BindGroupLayout) {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("card-3d-wgsl"),
        source: wgpu::ShaderSource::Wgsl(CARD_3D_WGSL.into()),
    });
    let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("card-3d-bgl"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: std::num::NonZeroU64::new(std::mem::size_of::<CardUniforms>() as u64),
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
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("card-3d-layout"),
        bind_group_layouts: &[Some(&bgl)],
        immediate_size: 0,
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("card-3d-pipeline"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_card_3d"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_card_3d"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: fmt,
                blend: Some(premultiply_blend()),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleStrip,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    });
    (pipeline, bgl)
}

fn build_badge_pipeline(
    device: &wgpu::Device,
    fmt: wgpu::TextureFormat,
) -> (wgpu::RenderPipeline, wgpu::BindGroupLayout) {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("badge-icon-wgsl"),
        source: wgpu::ShaderSource::Wgsl(BADGE_ICON_WGSL.into()),
    });
    let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("badge-icon-bgl"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: std::num::NonZeroU64::new(
                        std::mem::size_of::<BadgeGroupUniforms>() as u64,
                    ),
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: std::num::NonZeroU64::new(
                        std::mem::size_of::<BadgeInstance>() as u64,
                    ),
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
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("badge-icon-layout"),
        bind_group_layouts: &[Some(&bgl)],
        immediate_size: 0,
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("badge-icon-pipeline"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_badge_icon"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_badge_icon"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: fmt,
                blend: Some(premultiply_blend()),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleStrip,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    });
    (pipeline, bgl)
}

fn create_init_buffer(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    usage: wgpu::BufferUsages,
    bytes: &[u8],
) -> wgpu::Buffer {
    let buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("stage-preview-buf"),
        size: bytes.len().max(16) as u64,
        usage: usage | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&buf, 0, bytes);
    buf
}

fn upload_window_tex(device: &wgpu::Device, queue: &wgpu::Queue, kind: usize) -> wgpu::TextureView {
    let (w, h) = (512u32, 384u32);
    let mips = generate_mips_rgba(make_synthetic_window(w, h, kind), w, h);
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("stage-win-tex"),
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: mips.len() as u32,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    for (lvl, (mw, mh, data)) in mips.iter().enumerate() {
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: lvl as u32,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(mw * 4),
                rows_per_image: Some(*mh),
            },
            wgpu::Extent3d { width: *mw, height: *mh, depth_or_array_layers: 1 },
        );
    }
    tex.create_view(&wgpu::TextureViewDescriptor::default())
}

fn upload_icon_array(device: &wgpu::Device, queue: &wgpu::Queue) -> wgpu::TextureView {
    let size = 128u32;
    let layers = 3u32;
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("stage-icon-array"),
        size: wgpu::Extent3d { width: size, height: size, depth_or_array_layers: layers },
        mip_level_count: 8,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    for layer in 0..layers {
        let base = make_synthetic_icon(size, layer);
        let mips = generate_mips_rgba(base, size, size);
        for (lvl, (mw, mh, data)) in mips.iter().enumerate() {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &tex,
                    mip_level: lvl as u32,
                    origin: wgpu::Origin3d { x: 0, y: 0, z: layer },
                    aspect: wgpu::TextureAspect::All,
                },
                data,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(mw * 4),
                    rows_per_image: Some(*mh),
                },
                wgpu::Extent3d { width: *mw, height: *mh, depth_or_array_layers: 1 },
            );
        }
    }
    tex.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    })
}

fn make_synthetic_window(w: u32, h: u32, kind: usize) -> Vec<u8> {
    let mut buf = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let idx = ((y * w + x) * 4) as usize;
            let in_header = y < 34;
            let (r, g, b, a) = match kind {
                // 0: Crisp white document window (tests white icon LOD 2.5 shadow contrast!)
                0 => {
                    let stripe = !in_header && (y % 28 < 2) && x > 40 && x < w - 40;
                    if in_header {
                        (242, 244, 248, 255)
                    } else if stripe {
                        (212, 220, 232, 255)
                    } else {
                        (252, 253, 255, 255)
                    }
                }
                // 1: Dark IDE window with fine syntax lines (tests trilinear mip anti-aliasing!)
                1 => {
                    let code_bar = !in_header && (y % 14 >= 4 && y % 14 <= 7) && x > 64 && x < (w - 80);
                    if in_header {
                        (38, 42, 54, 255)
                    } else if x < 54 {
                        (28, 31, 40, 255)
                    } else if code_bar {
                        (124, 184, 255, 255)
                    } else {
                        (24, 27, 36, 255)
                    }
                }
                // 2: Semi-transparent terminal (alpha 0.65 tests translucent backing blend!)
                _ => {
                    let prompt = !in_header && (y % 18 >= 6 && y % 18 <= 9) && x > 24 && x < 240;
                    if prompt {
                        (82, 180, 118, 210)
                    } else {
                        (18, 28, 38, 165)
                    }
                }
            };
            buf[idx] = r;
            buf[idx + 1] = g;
            buf[idx + 2] = b;
            buf[idx + 3] = a;
        }
    }
    buf
}

fn make_synthetic_icon(size: u32, layer: u32) -> Vec<u8> {
    let mut buf = vec![0u8; (size * size * 4) as usize];
    let half = (size as f32) * 0.5;
    let r = 24.0_f32;
    let ext = half - 8.0 - r;
    for y in 0..size {
        for x in 0..size {
            let fx = x as f32 + 0.5 - half;
            let fy = y as f32 + 0.5 - half;
            let qx = (fx.abs() - ext).max(0.0);
            let qy = (fy.abs() - ext).max(0.0);
            let d = (qx.powi(4) + qy.powi(4)).powf(0.25) - r;
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if cov <= 0.0 {
                continue;
            }
            let ty = y as f32 / size as f32;
            let (mut cr, mut cg, mut cb) = match layer {
                // Layer 0: Bright white Notes tile to stress-test white-on-white LOD 2.5 contour shadow!
                0 => {
                    let top_band = fy < -half * 0.36;
                    if top_band { (252.0, 206.0, 54.0) } else { (255.0, 255.0, 255.0) }
                }
                // Layer 1: Cool cobalt IDE tile
                1 => (48.0 + 24.0 * (1.0 - ty), 132.0 + 40.0 * (1.0 - ty), 248.0),
                // Layer 2: Emerald / dark terminal tile
                _ => (34.0, 40.0 + 18.0 * (1.0 - ty), 52.0),
            };
            let emblem = fx.abs() < half * 0.34 && fy.abs() < half * 0.14 && layer != 0;
            if emblem {
                cr = 240.0;
                cg = 250.0;
                cb = 255.0;
            }
            let idx = ((y * size + x) * 4) as usize;
            buf[idx] = ((cr * cov).round()).clamp(0.0, 255.0) as u8;
            buf[idx + 1] = ((cg * cov).round()).clamp(0.0, 255.0) as u8;
            buf[idx + 2] = ((cb * cov).round()).clamp(0.0, 255.0) as u8;
            buf[idx + 3] = ((cov * 255.0).round()).clamp(0.0, 255.0) as u8;
        }
    }
    buf
}

fn generate_mips_rgba(base: Vec<u8>, mut w: u32, mut h: u32) -> Vec<(u32, u32, Vec<u8>)> {
    let mut levels = vec![(w, h, base)];
    while w > 1 || h > 1 {
        let nw = (w / 2).max(1);
        let nh = (h / 2).max(1);
        let prev = &levels.last().expect("prev level").2;
        let mut next = vec![0u8; (nw * nh * 4) as usize];
        for y in 0..nh {
            for x in 0..nw {
                let mut sum = [0u32; 4];
                for dy in 0..2 {
                    for dx in 0..2 {
                        let sx = (x * 2 + dx).min(w - 1);
                        let sy = (y * 2 + dy).min(h - 1);
                        let si = ((sy * w + sx) * 4) as usize;
                        for c in 0..4 {
                            sum[c] += u32::from(prev[si + c]);
                        }
                    }
                }
                let di = ((y * nw + x) * 4) as usize;
                for c in 0..4 {
                    next[di + c] = (sum[c] / 4) as u8;
                }
            }
        }
        levels.push((nw, nh, next));
        w = nw;
        h = nh;
    }
    levels
}

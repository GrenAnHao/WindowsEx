use rune::Pixels;
use rune::render::Gpu;

use super::super::spec::LiquidGlassUniforms;
use super::{LAB_LOUPE_PX, LAB_SHADER_WGSL};

/// Number of multi-level Dual-Kawase pyramid mip levels (`1x`, `1/2x`, `1/4x`, `1/8x`, `1/16x`)
/// supporting full-radius Gaussian blurs (`sigma = 0..160 px`) with zero kernel truncation.
pub(super) const PYRAMID_LEVELS: usize = 5;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct BlurUniforms {
    pub texel_step: [f32; 2],
    pub sigma_px: f32,
    pub _pad: f32,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct StageAuxUniforms {
    pub flags: [f32; 4],
    pub rest_knob: [f32; 4],
    pub jelly_deform: [f32; 4],
    pub merge_orb: [f32; 4],
    pub tint_rgba: [f32; 4],
    pub vibrancy_and_bezel: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<StageAuxUniforms>() == 96);

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct LoupeUniforms {
    pub crop_min_uv: [f32; 2],
    pub crop_span_uv: [f32; 2],
    pub out_size_px: [f32; 2],
    pub src_crop_px: [f32; 2],
}

#[inline]
pub(super) fn window_bg_clear_color(dark_mode: bool) -> wgpu::Color {
    if dark_mode {
        wgpu::Color {
            r: 30.0 / 255.0,
            g: 30.0 / 255.0,
            b: 30.0 / 255.0,
            a: 1.0,
        }
    } else {
        wgpu::Color {
            r: 245.0 / 255.0,
            g: 245.0 / 255.0,
            b: 247.0 / 255.0,
            a: 1.0,
        }
    }
}

pub(super) struct StageGpuTargets {
    pub sw: u32,
    pub sh: u32,
    pub mip_dims: [(u32, u32); PYRAMID_LEVELS],
    pub scene_upload_tex: wgpu::Texture,
    _scene_backdrop_tex: wgpu::Texture,
    pub scene_backdrop_view: wgpu::TextureView,
    _mip_tex: [wgpu::Texture; PYRAMID_LEVELS],
    pub mip_view: [wgpu::TextureView; PYRAMID_LEVELS],
    _mip_tmp_tex: [wgpu::Texture; PYRAMID_LEVELS],
    pub mip_tmp_view: [wgpu::TextureView; PYRAMID_LEVELS],
    pub final_tex: wgpu::Texture,
    pub final_view: wgpu::TextureView,
    pub loupe_tex: wgpu::Texture,
    pub loupe_view: wgpu::TextureView,
    pub glass_ubuf: wgpu::Buffer,
    pub aux_ubuf: wgpu::Buffer,
    pub blur_h_ubuf: wgpu::Buffer,
    pub blur_v_ubuf: wgpu::Buffer,
    _down_ubufs: [wgpu::Buffer; PYRAMID_LEVELS - 1],
    _up_ubufs: [wgpu::Buffer; PYRAMID_LEVELS - 1],
    pub loupe_ubuf: wgpu::Buffer,
    pub bg_blit: wgpu::BindGroup,
    pub bg_down: [wgpu::BindGroup; PYRAMID_LEVELS - 1],
    pub bg_up: [wgpu::BindGroup; PYRAMID_LEVELS - 1],
    pub bg_blur_h: [wgpu::BindGroup; PYRAMID_LEVELS],
    pub bg_blur_v: [wgpu::BindGroup; PYRAMID_LEVELS],
    pub bg_glass_sharp: wgpu::BindGroup,
    pub bg_glass_blur: wgpu::BindGroup,
    pub bg_loupe: wgpu::BindGroup,
    pub stage_rb: ReadbackStaging,
    pub loupe_rb: ReadbackStaging,
}

impl StageGpuTargets {
    pub(super) fn new(ctx: &OpticalGpuContext, sw: u32, sh: u32) -> Self {
        let scene_upload_tex = ctx.create_rgba_tex("stage_scene_upload_tex", sw, sh, true);
        let scene_upload_view =
            scene_upload_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let scene_backdrop_tex = ctx.create_rgba_tex("scene_backdrop_tex", sw, sh, false);
        let scene_backdrop_view =
            scene_backdrop_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let mip_dims: [(u32, u32); PYRAMID_LEVELS] = std::array::from_fn(|lvl| {
            let div = 1u32 << lvl;
            ((sw / div).max(1), (sh / div).max(1))
        });
        let (mip_tex, mip_view, mip_tmp_tex, mip_tmp_view) = create_pyramid_textures(ctx, mip_dims);

        let final_tex = ctx.create_rgba_tex("stage_final_tex", sw, sh, false);
        let final_view = final_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let loupe_tex =
            ctx.create_rgba_tex("stage_loupe_tex", LAB_LOUPE_PX, LAB_LOUPE_PX, false);
        let loupe_view = loupe_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let glass_ubuf = create_empty_uniform_buf(
            &ctx.device,
            "glass-u",
            std::mem::size_of::<LiquidGlassUniforms>() as u64,
        );
        let aux_ubuf = create_empty_uniform_buf(
            &ctx.device,
            "aux-u",
            std::mem::size_of::<StageAuxUniforms>() as u64,
        );
        let blur_h_ubuf = create_empty_uniform_buf(
            &ctx.device,
            "blur-h",
            std::mem::size_of::<BlurUniforms>() as u64,
        );
        let blur_v_ubuf = create_empty_uniform_buf(
            &ctx.device,
            "blur-v",
            std::mem::size_of::<BlurUniforms>() as u64,
        );
        let (down_ubufs, up_ubufs) = create_kawase_uniform_buffers(ctx, mip_dims);
        let loupe_ubuf = create_empty_uniform_buf(
            &ctx.device,
            "loupe-u",
            std::mem::size_of::<LoupeUniforms>() as u64,
        );

        let bg_blit = create_blur_bg(ctx, "pass1a-blit-bg", &scene_upload_view, &blur_h_ubuf);
        let bg_down: [wgpu::BindGroup; PYRAMID_LEVELS - 1] = std::array::from_fn(|k| {
            let src = if k == 0 {
                &scene_backdrop_view
            } else {
                &mip_view[k]
            };
            create_blur_bg(ctx, &format!("kawase-down-bg-{k}"), src, &down_ubufs[k])
        });
        let bg_up: [wgpu::BindGroup; PYRAMID_LEVELS - 1] = std::array::from_fn(|k| {
            create_blur_bg(ctx, &format!("kawase-up-bg-{k}"), &mip_view[k + 1], &up_ubufs[k])
        });
        let bg_blur_h: [wgpu::BindGroup; PYRAMID_LEVELS] = std::array::from_fn(|lvl| {
            let src = if lvl == 0 {
                &scene_backdrop_view
            } else {
                &mip_view[lvl]
            };
            create_blur_bg(ctx, &format!("blur-h-bg-{lvl}"), src, &blur_h_ubuf)
        });
        let bg_blur_v: [wgpu::BindGroup; PYRAMID_LEVELS] = std::array::from_fn(|lvl| {
            create_blur_bg(ctx, &format!("blur-v-bg-{lvl}"), &mip_tmp_view[lvl], &blur_v_ubuf)
        });

        let bg_glass_sharp = create_glass_bg(
            ctx,
            "glass-bg-sharp",
            &scene_backdrop_view,
            &scene_backdrop_view,
            &glass_ubuf,
            &aux_ubuf,
        );
        let bg_glass_blur = create_glass_bg(
            ctx,
            "glass-bg-blur",
            &scene_backdrop_view,
            &mip_view[0],
            &glass_ubuf,
            &aux_ubuf,
        );
        let bg_loupe = create_loupe_bg(ctx, &final_view, &loupe_ubuf);

        let stage_rb = ReadbackStaging::new(&ctx.device, "optical-readback-stage", sw, sh);
        let loupe_rb = ReadbackStaging::new(
            &ctx.device,
            "optical-readback-loupe",
            LAB_LOUPE_PX,
            LAB_LOUPE_PX,
        );

        Self {
            sw,
            sh,
            mip_dims,
            scene_upload_tex,
            _scene_backdrop_tex: scene_backdrop_tex,
            scene_backdrop_view,
            _mip_tex: mip_tex,
            mip_view,
            _mip_tmp_tex: mip_tmp_tex,
            mip_tmp_view,
            final_tex,
            final_view,
            loupe_tex,
            loupe_view,
            glass_ubuf,
            aux_ubuf,
            blur_h_ubuf,
            blur_v_ubuf,
            _down_ubufs: down_ubufs,
            _up_ubufs: up_ubufs,
            loupe_ubuf,
            bg_blit,
            bg_down,
            bg_up,
            bg_blur_h,
            bg_blur_v,
            bg_glass_sharp,
            bg_glass_blur,
            bg_loupe,
            stage_rb,
            loupe_rb,
        }
    }

    pub(super) fn clear_all_backdrops(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        clear: wgpu::Color,
    ) {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("optical-lab-clear-backdrops"),
        });
        clear_texture_pass(&mut encoder, &self.scene_backdrop_view, clear);
        for lvl in 0..PYRAMID_LEVELS {
            clear_texture_pass(&mut encoder, &self.mip_view[lvl], clear);
            clear_texture_pass(&mut encoder, &self.mip_tmp_view[lvl], clear);
        }
        clear_texture_pass(&mut encoder, &self.final_view, clear);
        queue.submit([encoder.finish()]);
    }
}

fn create_pyramid_textures(
    ctx: &OpticalGpuContext,
    mip_dims: [(u32, u32); PYRAMID_LEVELS],
) -> (
    [wgpu::Texture; PYRAMID_LEVELS],
    [wgpu::TextureView; PYRAMID_LEVELS],
    [wgpu::Texture; PYRAMID_LEVELS],
    [wgpu::TextureView; PYRAMID_LEVELS],
) {
    let mip_tex: [wgpu::Texture; PYRAMID_LEVELS] = std::array::from_fn(|lvl| {
        let (mw, mh) = mip_dims[lvl];
        let label = if lvl == 0 {
            "blurred_backdrop_tex".to_owned()
        } else {
            format!("blurred_backdrop_mip_{lvl}")
        };
        ctx.create_rgba_tex(&label, mw, mh, false)
    });
    let mip_view: [wgpu::TextureView; PYRAMID_LEVELS] = std::array::from_fn(|lvl| {
        mip_tex[lvl].create_view(&wgpu::TextureViewDescriptor::default())
    });
    let mip_tmp_tex: [wgpu::Texture; PYRAMID_LEVELS] = std::array::from_fn(|lvl| {
        let (mw, mh) = mip_dims[lvl];
        ctx.create_rgba_tex(&format!("blurred_backdrop_tmp_{lvl}"), mw, mh, false)
    });
    let mip_tmp_view: [wgpu::TextureView; PYRAMID_LEVELS] = std::array::from_fn(|lvl| {
        mip_tmp_tex[lvl].create_view(&wgpu::TextureViewDescriptor::default())
    });
    (mip_tex, mip_view, mip_tmp_tex, mip_tmp_view)
}

fn create_kawase_uniform_buffers(
    ctx: &OpticalGpuContext,
    mip_dims: [(u32, u32); PYRAMID_LEVELS],
) -> (
    [wgpu::Buffer; PYRAMID_LEVELS - 1],
    [wgpu::Buffer; PYRAMID_LEVELS - 1],
) {
    let ubuf_size = std::mem::size_of::<BlurUniforms>() as u64;
    let down_ubufs: [wgpu::Buffer; PYRAMID_LEVELS - 1] = std::array::from_fn(|k| {
        let buf = create_empty_uniform_buf(&ctx.device, &format!("kawase-down-u-{k}"), ubuf_size);
        let (src_w, src_h) = mip_dims[k];
        let u = BlurUniforms {
            texel_step: [1.0 / src_w as f32, 1.0 / src_h as f32],
            sigma_px: 1.0,
            _pad: 0.0,
        };
        ctx.queue.write_buffer(&buf, 0, bytemuck::bytes_of(&u));
        buf
    });
    let up_ubufs: [wgpu::Buffer; PYRAMID_LEVELS - 1] = std::array::from_fn(|k| {
        let buf = create_empty_uniform_buf(&ctx.device, &format!("kawase-up-u-{k}"), ubuf_size);
        let (src_w, src_h) = mip_dims[k + 1];
        let u = BlurUniforms {
            texel_step: [1.0 / src_w as f32, 1.0 / src_h as f32],
            sigma_px: 1.0,
            _pad: 0.0,
        };
        ctx.queue.write_buffer(&buf, 0, bytemuck::bytes_of(&u));
        buf
    });
    (down_ubufs, up_ubufs)
}

fn create_blur_bg(
    ctx: &OpticalGpuContext,
    label: &str,
    src: &wgpu::TextureView,
    ubuf: &wgpu::Buffer,
) -> wgpu::BindGroup {
    ctx.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout: &ctx.blur_bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(src),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(&ctx.linear_sampler),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: ubuf.as_entire_binding(),
            },
        ],
    })
}

fn create_glass_bg(
    ctx: &OpticalGpuContext,
    label: &str,
    scene_backdrop_view: &wgpu::TextureView,
    blur_src: &wgpu::TextureView,
    glass_ubuf: &wgpu::Buffer,
    aux_ubuf: &wgpu::Buffer,
) -> wgpu::BindGroup {
    ctx.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout: &ctx.glass_bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(scene_backdrop_view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(blur_src),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(&ctx.linear_sampler),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: glass_ubuf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: aux_ubuf.as_entire_binding(),
            },
        ],
    })
}

fn create_loupe_bg(
    ctx: &OpticalGpuContext,
    final_view: &wgpu::TextureView,
    loupe_ubuf: &wgpu::Buffer,
) -> wgpu::BindGroup {
    ctx.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("loupe-bg"),
        layout: &ctx.loupe_bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(final_view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(&ctx.nearest_sampler),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: loupe_ubuf.as_entire_binding(),
            },
        ],
    })
}

pub(super) struct OpticalGpuContext {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub blit_pipeline: wgpu::RenderPipeline,
    pub kawase_down_pipeline: wgpu::RenderPipeline,
    pub kawase_up_pipeline: wgpu::RenderPipeline,
    pub blur_pipeline: wgpu::RenderPipeline,
    pub blur_bgl: wgpu::BindGroupLayout,
    pub glass_pipeline: wgpu::RenderPipeline,
    pub glass_bgl: wgpu::BindGroupLayout,
    pub loupe_pipeline: wgpu::RenderPipeline,
    pub loupe_bgl: wgpu::BindGroupLayout,
    pub linear_sampler: wgpu::Sampler,
    pub nearest_sampler: wgpu::Sampler,
    pub targets: Option<StageGpuTargets>,
    pub stage_pixels: Pixels,
    pub loupe_pixels: Pixels,
}

impl OpticalGpuContext {
    pub(super) fn create() -> Result<Self, String> {
        let instance = Gpu::instance();
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: None,
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        }))
        .map_err(|e| format!("wgpu request_adapter failed: {e}"))?;

        let adapter_limits = adapter.limits();
        let mut required_limits =
            wgpu::Limits::downlevel_defaults().using_resolution(adapter_limits.clone());
        // Cap D3D12 shader-visible CBV/SRV/UAV descriptor heap (default 1,000,000 = 32-64 MB)
        // down to 1,024 entries (~32-64 KB). Optical Lab binds < 20 descriptors total.
        required_limits.max_non_sampler_bindings =
            1_024.min(adapter_limits.max_non_sampler_bindings);

        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("shell-ui-optical-lab"),
            required_features: wgpu::Features::empty(),
            required_limits,
            memory_hints: wgpu::MemoryHints::Manual {
                suballocated_device_memory_block_size: (4 * 1024 * 1024)..(4 * 1024 * 1024),
            },
            trace: wgpu::Trace::Off,
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
        }))
        .map_err(|e| format!("wgpu request_device failed: {e}"))?;

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("optical-lab-wgsl"),
            source: wgpu::ShaderSource::Wgsl(LAB_SHADER_WGSL.into()),
        });

        let fmt = wgpu::TextureFormat::Rgba8Unorm;

        // 1. Pass 1A Blit + Pass 1B Multi-Level Dual-Kawase & Separable Gaussian Blur pipelines
        let blur_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("optical-blur-bgl"),
            entries: &[
                tex_entry(0),
                sampler_entry(1),
                uniform_entry(2, std::mem::size_of::<BlurUniforms>() as u64),
            ],
        });
        let blur_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("optical-blur-layout"),
            bind_group_layouts: &[Some(&blur_bgl)],
            immediate_size: 0,
        });
        let blit_pipeline =
            create_fullscreen_pipeline(&device, &blur_layout, &shader, "fs_blit", fmt);
        let kawase_down_pipeline =
            create_fullscreen_pipeline(&device, &blur_layout, &shader, "fs_kawase_down", fmt);
        let kawase_up_pipeline =
            create_fullscreen_pipeline(&device, &blur_layout, &shader, "fs_kawase_up", fmt);
        let blur_pipeline =
            create_fullscreen_pipeline(&device, &blur_layout, &shader, "fs_blur", fmt);

        // 2. Pass 2 Liquid Glass pipeline
        let glass_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("optical-glass-bgl"),
            entries: &[
                tex_entry(0),
                tex_entry(1),
                sampler_entry(2),
                uniform_entry(3, std::mem::size_of::<LiquidGlassUniforms>() as u64),
                uniform_entry(4, std::mem::size_of::<StageAuxUniforms>() as u64),
            ],
        });
        let glass_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("optical-glass-layout"),
            bind_group_layouts: &[Some(&glass_bgl)],
            immediate_size: 0,
        });
        let glass_pipeline =
            create_fullscreen_pipeline(&device, &glass_layout, &shader, "fs_liquid_glass", fmt);

        // 3. Pass 3 4x Nearest Texel Loupe pipeline
        let loupe_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("optical-loupe-bgl"),
            entries: &[
                tex_entry(0),
                sampler_entry(1),
                uniform_entry(2, std::mem::size_of::<LoupeUniforms>() as u64),
            ],
        });
        let loupe_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("optical-loupe-layout"),
            bind_group_layouts: &[Some(&loupe_bgl)],
            immediate_size: 0,
        });
        let loupe_pipeline =
            create_fullscreen_pipeline(&device, &loupe_layout, &shader, "fs_loupe_nearest", fmt);

        let linear_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("optical-linear-smp"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        // True nearest-neighbor texel sampler for 4x Loupe (NO interpolation blur!).
        let nearest_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("optical-nearest-smp"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });

        Ok(Self {
            device,
            queue,
            blit_pipeline,
            kawase_down_pipeline,
            kawase_up_pipeline,
            blur_pipeline,
            blur_bgl,
            glass_pipeline,
            glass_bgl,
            loupe_pipeline,
            loupe_bgl,
            linear_sampler,
            nearest_sampler,
            targets: None,
            stage_pixels: Pixels::new(),
            loupe_pixels: Pixels::new(),
        })
    }

    pub(super) fn create_rgba_tex(
        &self,
        label: &str,
        w: u32,
        h: u32,
        copy_dst: bool,
    ) -> wgpu::Texture {
        let mut usage = wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC;
        if copy_dst {
            usage |= wgpu::TextureUsages::COPY_DST;
        }
        self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage,
            view_formats: &[],
        })
    }
}

fn create_empty_uniform_buf(device: &wgpu::Device, label: &str, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn tex_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn sampler_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }
}

fn uniform_entry(binding: u32, size: u64) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: std::num::NonZeroU64::new(size),
        },
        count: None,
    }
}

fn create_fullscreen_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    fs_entry: &str,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(fs_entry),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_fullscreen"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fs_entry),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

pub(super) fn clear_texture_pass(
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    clear_color: wgpu::Color,
) {
    let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("optical-clear-pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            resolve_target: None,
            depth_slice: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(clear_color),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
}

pub(super) fn run_fullscreen_pass(
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    pipeline: &wgpu::RenderPipeline,
    bg: &wgpu::BindGroup,
    clear_color: wgpu::Color,
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("optical-pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            resolve_target: None,
            depth_slice: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(clear_color),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, bg, &[]);
    pass.draw(0..3, 0..1);
}

pub(super) struct ReadbackStaging {
    buffer: wgpu::Buffer,
    padded_row: u32,
}

impl ReadbackStaging {
    pub(super) fn new(device: &wgpu::Device, label: &str, w: u32, h: u32) -> Self {
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let raw_row = w * 4;
        let padded_row = raw_row.div_ceil(align) * align;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: u64::from(padded_row) * u64::from(h),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        Self { buffer, padded_row }
    }

    pub(super) fn copy_from_texture(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        tex: &wgpu::Texture,
        w: u32,
        h: u32,
    ) {
        encoder.copy_texture_to_buffer(
            tex.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &self.buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.padded_row),
                    rows_per_image: Some(h),
                },
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
    }
}

pub(super) fn finish_readback(
    device: &wgpu::Device,
    staging: &ReadbackStaging,
    w: u32,
    h: u32,
) -> Result<Vec<u8>, String> {
    let slice = staging.buffer.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |res| {
        let _ = tx.send(res);
    });
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    rx.recv()
        .map_err(|e| format!("readback recv error: {e}"))?
        .map_err(|e| format!("readback map error: {e}"))?;

    let mapped = slice
        .get_mapped_range()
        .map_err(|e| format!("readback get_mapped_range error: {e}"))?;
    let row_bytes = (w * 4) as usize;
    let stride = staging.padded_row as usize;
    let mut out = vec![0u8; row_bytes * h as usize];
    for y in 0..h as usize {
        let src = &mapped[y * stride..y * stride + row_bytes];
        out[y * row_bytes..(y + 1) * row_bytes].copy_from_slice(src);
    }
    drop(mapped);
    staging.buffer.unmap();
    Ok(out)
}

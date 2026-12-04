//! Dual-filter Kawase backdrop blur pyramid shared across frosted `LiquidGlass` and
//! `ProgressiveBlur` slots.

use std::mem::{offset_of, size_of};

use bytemuck::{Pod, Zeroable};
use rune::wgpu;

use crate::dxbc;
use crate::spec::{
    BACKDROP_BLUR_WGSL, MARK_LIQUID_GLASS, MARK_PROGRESSIVE_BLUR, lookup_liquid_glass,
    lookup_progressive_blur,
};

pub(crate) const MAX_BACKDROP_BLURS: usize = 4;
pub(crate) const MIPS: u32 = 7;
pub(crate) const SLOT: u64 = 256;
pub(crate) const SLOTS: usize = MIPS as usize + 1;
pub(crate) const STEP: u32 = 1 << (MIPS - 1);
pub(crate) const SIGMAS: [f32; MIPS as usize] = [1.58, 4.53, 9.62, 19.51, 39.15, 78.36, 156.2];
pub(crate) const LAYER_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct Level {
    pub(crate) w: [f32; 4],
    pub(crate) region: [f32; 4],
    pub(crate) map: [f32; 4],
    pub(crate) place: [f32; 4],
}

const _: () = {
    assert!(size_of::<Level>() == 64);
    assert!(offset_of!(Level, w) == 0);
    assert!(offset_of!(Level, region) == 16);
    assert!(offset_of!(Level, map) == 32);
    assert!(offset_of!(Level, place) == 48);
};

#[derive(Clone, Copy, Debug)]
pub(crate) struct Plan {
    pub levels: usize,
    pub share: f32,
    pub region: [f32; 4],
    pub origin: [f32; 2],
    pub size: [u32; 2],
}

#[derive(Clone, Copy)]
pub(crate) struct PyramidRecordInfo {
    pub level_offset: u32,
    pub place: [f32; 4],
}

#[derive(Clone, Copy)]
struct Record {
    site_index: u32,
    slot: usize,
    levels: usize,
    region: [f32; 4],
    origin: [f32; 2],
    down_only: bool,
}

fn target_capacity(current: usize, count: usize, max_buffer_size: u64) -> usize {
    if count <= current {
        return current;
    }
    let stride = SLOTS as u64 * SLOT;
    let max_cap = (max_buffer_size.min(u32::MAX as u64) / stride) as usize;
    count
        .checked_next_power_of_two()
        .unwrap_or(usize::MAX)
        .max(MAX_BACKDROP_BLURS)
        .min(max_cap)
        .max(current)
}

pub(crate) fn levels(sigma: f32, top: usize) -> (usize, f32) {
    let top = top.clamp(1, SIGMAS.len() - 1);
    let sigma = sigma.clamp(SIGMAS[0], SIGMAS[top]);
    let n = (1..=top).find(|&n| sigma <= SIGMAS[n]).unwrap_or(top);
    let (a, b) = (SIGMAS[n - 1], SIGMAS[n]);
    (n, ((sigma * sigma - a * a) / (b * b - a * a)).clamp(0.0, 1.0))
}

pub(crate) fn plan_region_for_rect(
    rect: [f32; 4],
    sigma: f32,
    viewport: (u32, u32),
) -> Option<Plan> {
    let (n, share) = levels(sigma, MIPS as usize - 1);
    let reach = sigma.min(SIGMAS[n]) * 3.0 + 2.0;
    let v = [viewport.0 as f32, viewport.1 as f32];
    let region = [
        (rect[0] - reach).max(0.0),
        (rect[1] - reach).max(0.0),
        (rect[0] + rect[2] + reach).min(v[0]),
        (rect[1] + rect[3] + reach).min(v[1]),
    ];
    if region[2] <= region[0] || region[3] <= region[1] {
        return None;
    }
    let align = (2u32 << n) as f32;
    let origin = [
        (region[0] / align).floor() * align,
        (region[1] / align).floor() * align,
    ];
    let size = [0, 1].map(|k| {
        ((((region[k + 2] - origin[k]) / 2.0).ceil() as u32).next_multiple_of(STEP)).max(STEP)
    });
    Some(Plan {
        levels: n,
        share,
        region,
        origin,
        size,
    })
}

pub(crate) fn level_scissor(
    region: [f32; 4],
    origin: [f32; 2],
    pyramid: [u32; 2],
    m: usize,
) -> (u32, u32, u32, u32) {
    let k = (2u32 << m) as f32;
    let (w, h) = ((pyramid[0] >> m).max(1), (pyramid[1] >> m).max(1));
    let x = (((region[0] - origin[0]) / k).floor() as u32)
        .saturating_sub(2)
        .min(w - 1);
    let y = (((region[1] - origin[1]) / k).floor() as u32)
        .saturating_sub(2)
        .min(h - 1);
    let r = (((region[2] - origin[0]) / k).ceil() as u32 + 2).min(w);
    let b = (((region[3] - origin[1]) / k).ceil() as u32 + 2).min(h);
    (x, y, r.max(x + 1), b.max(y + 1))
}

/// Returns `(expanded_rect_px, sigma_px, down_only)` when a rendered `EffectSite` needs the shared
/// 7-level blur pyramid.
pub(crate) fn site_pyramid_request(
    mark: u32,
    handle: u32,
    rect: [f32; 4],
    scale: f32,
) -> Option<([f32; 4], f32, bool)> {
    let scale = scale.max(0.5);
    match mark {
        MARK_LIQUID_GLASS => {
            let spec = lookup_liquid_glass(handle)?;
            if !spec.needs_pyramid() {
                return None;
            }
            let bleed = spec.glass_bleed_pt() * scale;
            let expanded = [
                rect[0] - bleed,
                rect[1] - bleed,
                rect[2] + bleed * 2.0,
                rect[3] + bleed * 2.0,
            ];
            let sigma = (0.5 * spec.frost_radius * scale).max(0.5);
            Some((expanded, sigma, false))
        }
        MARK_PROGRESSIVE_BLUR => {
            let spec = lookup_progressive_blur(handle)?;
            if !spec.needs_pyramid() {
                return None;
            }
            let sigma = (spec.max_sigma_pt() * scale).max(1.58);
            Some((rect, sigma, true))
        }
        _ => None,
    }
}

/// Shared immutable pyramid pipelines, bind layout, and sampler cached per GPU device.
pub(crate) struct WarmedPyramid {
    pub(crate) level_layout: wgpu::BindGroupLayout,
    pub(crate) down: wgpu::RenderPipeline,
    pub(crate) up: wgpu::RenderPipeline,
    pub(crate) sampler: wgpu::Sampler,
}

impl WarmedPyramid {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let sampler_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        };
        let levels_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: true,
                min_binding_size: wgpu::BufferSize::new(size_of::<Level>() as u64),
            },
            count: None,
        };
        let level_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("optical backdrop blur level"),
            entries: &[texture(0), texture(1), sampler_entry(2), levels_entry(3)],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("optical backdrop blur"),
            bind_group_layouts: &[Some(&level_layout)],
            immediate_size: 0,
        });
        let pass = |vertex: &wgpu::ShaderModule, fragment: &wgpu::ShaderModule, entry| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("optical backdrop blur"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: vertex,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: fragment,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: LAYER_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let precompiled = dxbc::backdrop_blur(device, BACKDROP_BLUR_WGSL, |m| {
            (pass(&m[0], &m[1], "fs_down"), pass(&m[0], &m[2], "fs_up"))
        });
        let (down, up) = precompiled.unwrap_or_else(|| {
            let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("optical backdrop blur"),
                source: wgpu::ShaderSource::Wgsl(BACKDROP_BLUR_WGSL.into()),
            });
            (pass(&shader, &shader, "fs_down"), pass(&shader, &shader, "fs_up"))
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("optical backdrop blur"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Self {
            level_layout,
            down,
            up,
            sampler,
        }
    }
}

struct Pyramid {
    size: [u32; 2],
    down: Vec<wgpu::TextureView>,
    down_all: wgpu::TextureView,
    up: Vec<wgpu::TextureView>,
    down_binds: Vec<wgpu::BindGroup>,
    up_binds: Vec<(wgpu::BindGroup, Option<wgpu::BindGroup>)>,
}

type PlacedBlur = (u32, usize, f32, [f32; 4], [f32; 2], bool);

/// Per-renderer / per-compositor blur pyramid textures, level uniforms, and cached backdrop bindings.
pub(crate) struct PyramidPass {
    warmed: std::sync::Arc<WarmedPyramid>,
    dummy: wgpu::TextureView,
    uniforms: wgpu::Buffer,
    capacity: usize,
    pyramid: Option<Pyramid>,
    generation: u64,
    first: Vec<(wgpu::TextureView, wgpu::BindGroup)>,
    records: Vec<Record>,
    placed: Vec<PlacedBlur>,
    levels: Vec<u8>,
}

impl PyramidPass {
    pub(crate) fn new(device: &wgpu::Device, warmed: std::sync::Arc<WarmedPyramid>) -> Self {
        let dummy = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("optical pyramid stand-in"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: LAYER_FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&Default::default());
        let capacity = MAX_BACKDROP_BLURS;
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("optical pyramid levels"),
            size: (capacity * SLOTS) as u64 * SLOT,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            warmed,
            dummy,
            uniforms,
            capacity,
            pyramid: None,
            generation: 0,
            first: Vec::new(),
            records: Vec::new(),
            placed: Vec::new(),
            levels: Vec::new(),
        }
    }

    pub(crate) fn clear_backdrops(&mut self) {
        self.first.clear();
        self.records.clear();
    }

    pub(crate) fn retain_backdrops(&mut self, seen: &[wgpu::TextureView]) {
        self.first.retain(|(view, _)| seen.contains(view));
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn uniforms_buffer(&self) -> &wgpu::Buffer {
        &self.uniforms
    }

    pub(crate) fn pyramid_views(&self) -> Option<(&wgpu::TextureView, &wgpu::TextureView)> {
        self.pyramid.as_ref().map(|p| (&p.up[0], &p.down_all))
    }

    pub(crate) fn record_info(&self, site_index: u32) -> Option<PyramidRecordInfo> {
        let pyramid = self.pyramid.as_ref()?;
        let rec = self
            .records
            .iter()
            .find(|r| r.site_index == site_index)?;
        let extent = [pyramid.size[0] as f32 * 2.0, pyramid.size[1] as f32 * 2.0];
        Some(PyramidRecordInfo {
            level_offset: ((rec.slot * SLOTS) as u64 * SLOT) as u32,
            place: [rec.origin[0], rec.origin[1], extent[0], extent[1]],
        })
    }

    fn levels_binding(&self) -> wgpu::BindingResource<'_> {
        wgpu::BindingResource::Buffer(wgpu::BufferBinding {
            buffer: &self.uniforms,
            offset: 0,
            size: wgpu::BufferSize::new(size_of::<Level>() as u64),
        })
    }

    fn level_bind(
        &self,
        device: &wgpu::Device,
        src: &wgpu::TextureView,
        fine: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("optical backdrop blur level"),
            layout: &self.warmed.level_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(src),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(fine),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.warmed.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: self.levels_binding(),
                },
            ],
        })
    }

    fn ensure_capacity(&mut self, device: &wgpu::Device, count: usize) -> usize {
        let target = target_capacity(self.capacity, count, device.limits().max_buffer_size);
        if target <= self.capacity {
            return self.capacity;
        }
        let stride = SLOTS as u64 * SLOT;
        self.uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("optical pyramid levels"),
            size: target as u64 * stride,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.capacity = target;
        self.pyramid = None;
        self.first.clear();
        self.generation = self.generation.wrapping_add(1);
        self.capacity
    }

    fn ensure_pyramid(&mut self, device: &wgpu::Device, need: [u32; 2], cap: [u32; 2]) {
        let have = self.pyramid.as_ref().map_or([0; 2], |p| p.size);
        let size = [0, 1].map(|k| have[k].min(cap[k]).max(need[k]));
        if size == have {
            return;
        }
        let mips = MIPS;
        let chain = |label| {
            let t = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: size[0],
                    height: size[1],
                    depth_or_array_layers: 1,
                },
                mip_level_count: mips,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: LAYER_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let views = (0..mips)
                .map(|m| {
                    t.create_view(&wgpu::TextureViewDescriptor {
                        base_mip_level: m,
                        mip_level_count: Some(1),
                        ..Default::default()
                    })
                })
                .collect::<Vec<_>>();
            let all = t.create_view(&Default::default());
            (views, all)
        };
        let ((down, down_all), (up, _up_all)) =
            (chain("optical pyramid down"), chain("optical pyramid up"));
        let m = down.len();
        let down_binds = (1..m)
            .map(|k| self.level_bind(device, &down[k - 1], &self.dummy))
            .collect();
        let up_binds = (0..m.saturating_sub(1))
            .map(|k| {
                (
                    self.level_bind(device, &down[k + 1], &down[k]),
                    (k + 2 < m).then(|| self.level_bind(device, &up[k + 1], &down[k])),
                )
            })
            .collect();
        self.pyramid = Some(Pyramid {
            size,
            down,
            down_all,
            up,
            down_binds,
            up_binds,
        });
        self.generation = self.generation.wrapping_add(1);
    }

    pub(crate) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        viewport: (u32, u32),
        requests: &[(u32, [f32; 4], f32, bool)],
    ) {
        self.records.clear();
        self.placed.clear();
        let (vw, vh) = viewport;
        if requests.is_empty() || vw == 0 || vh == 0 {
            return;
        }

        let mut need = [STEP; 2];
        for &(site_index, rect, sigma, down_only) in requests {
            let Some(plan) = plan_region_for_rect(rect, sigma, viewport) else {
                continue;
            };
            for (n, s) in need.iter_mut().zip(plan.size) {
                *n = (*n).max(s);
            }
            self.placed.push((
                site_index,
                plan.levels,
                plan.share,
                plan.region,
                plan.origin,
                down_only,
            ));
        }
        if self.placed.is_empty() {
            return;
        }
        let slots = self.ensure_capacity(device, self.placed.len());
        self.placed.truncate(slots);
        if self.placed.is_empty() {
            return;
        }

        let cap = [vw, vh].map(|v| (v.div_ceil(2) + STEP).next_multiple_of(STEP));
        self.ensure_pyramid(device, need, cap);
        let Some(pyramid_size) = self.pyramid.as_ref().map(|p| p.size) else {
            return;
        };
        let extent = [
            pyramid_size[0] as f32 * 2.0,
            pyramid_size[1] as f32 * 2.0,
        ];
        // Rune's `Renderer::backdrop_frame` keeps backdrop copies full-frame ([0, 0], [vw, vh])
        // whenever `El::effect_backdrop(true)` is present in the frame.
        let corner = [0.0f32, 0.0];
        let held = [vw.max(1) as f32, vh.max(1) as f32];

        self.levels.clear();
        self.levels.resize(self.placed.len() * SLOTS * SLOT as usize, 0);
        for (slot, &(site_index, n, share, region, origin, down_only)) in
            self.placed.iter().enumerate()
        {
            let inside = [
                (region[0] - origin[0]) / extent[0],
                (region[1] - origin[1]) / extent[1],
                (region[2] - origin[0]) / extent[0],
                (region[3] - origin[1]) / extent[1],
            ];
            let place = [origin[0], origin[1], extent[0], extent[1]];
            for m in 0..SLOTS {
                let (lvl_region, map) = if m == MIPS as usize {
                    (
                        [
                            (region[0] - corner[0]) / held[0],
                            (region[1] - corner[1]) / held[1],
                            (region[2] - corner[0]) / held[0],
                            (region[3] - corner[1]) / held[1],
                        ],
                        [
                            extent[0] / held[0],
                            extent[1] / held[1],
                            (origin[0] - corner[0]) / held[0],
                            (origin[1] - corner[1]) / held[1],
                        ],
                    )
                } else {
                    (inside, [1.0, 1.0, 0.0, 0.0])
                };
                let level = Level {
                    w: [if m + 1 == n { share } else { 1.0 }, 0.0, 0.0, 0.0],
                    region: lvl_region,
                    map,
                    place,
                };
                let at = (slot * SLOTS + m) * SLOT as usize;
                self.levels[at..at + size_of::<Level>()]
                    .copy_from_slice(bytemuck::bytes_of(&level));
            }
            self.records.push(Record {
                site_index,
                slot,
                levels: n,
                region,
                origin,
                down_only,
            });
        }
        queue.write_buffer(&self.uniforms, 0, &self.levels);
    }

    pub(crate) fn encode_for(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        backdrop: &wgpu::TextureView,
        site_index: u32,
    ) {
        let Some(rec_idx) = self.records.iter().position(|r| r.site_index == site_index) else {
            return;
        };
        let record = self.records[rec_idx];
        if !self.first.iter().any(|(v, _)| v == backdrop) {
            let bind = self.level_bind(device, backdrop, &self.dummy);
            self.first.push((backdrop.clone(), bind));
        }
        let (Some(pyramid), Some((_, first))) = (
            &self.pyramid,
            self.first.iter().find(|(v, _)| v == backdrop),
        ) else {
            return;
        };
        let scissor = |m: usize| {
            let (x, y, r, b) = level_scissor(record.region, record.origin, pyramid.size, m);
            (x, y, r - x, b - y)
        };
        let mut run = |pipeline: &wgpu::RenderPipeline,
                       dst: &wgpu::TextureView,
                       bind: &wgpu::BindGroup,
                       m: usize,
                       uniform: usize| {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("optical backdrop blur"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: dst,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let (x, y, w, h) = scissor(m);
            pass.set_scissor_rect(x, y, w, h);
            pass.set_pipeline(pipeline);
            pass.set_bind_group(
                0,
                bind,
                &[((record.slot * SLOTS + uniform) as u64 * SLOT) as u32],
            );
            pass.draw(0..3, 0..1);
        };

        let n = record.levels;
        for m in 0..=n {
            if m == 0 {
                run(&self.warmed.down, &pyramid.down[0], first, 0, MIPS as usize);
            } else {
                run(
                    &self.warmed.down,
                    &pyramid.down[m],
                    &pyramid.down_binds[m - 1],
                    m,
                    m,
                );
            }
        }
        if !record.down_only {
            for m in (0..n).rev() {
                let (from_down, from_up) = &pyramid.up_binds[m];
                let bind = if m + 1 == n {
                    from_down
                } else {
                    from_up.as_ref().expect("pyramid up bind")
                };
                run(&self.warmed.up, &pyramid.up[m], bind, m, m);
            }
        }
    }
}

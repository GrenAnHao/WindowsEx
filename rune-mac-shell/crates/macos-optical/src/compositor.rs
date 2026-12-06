//! Per-device shared optical pipeline caches, `OpticalCompositor` implementing
//! [`rune::compose::Compositor`], and startup GPU prewarming.

use std::collections::{HashMap, HashSet};
use std::mem::size_of;
use std::sync::{Arc, Condvar, Mutex, OnceLock, Weak};

use rune::compose::{Compositor, DeviceKey, Frame};
use rune::render::{EffectPhase, EffectSite};
use rune::wgpu;

use crate::dxbc::{self, DeviceId, Shaders};
use crate::mip_icon::{MipmapIconHandle, MipmapIconState};
use crate::pyramid::{LAYER_FORMAT, PyramidPass, WarmedPyramid, site_pyramid_request};
use crate::spec::{
    AnalyticDotUniform, ConicWheelUniform, LiquidGlassUniform, MARK_ANALYTIC_DOT,
    MARK_CONIC_WHEEL, MARK_LIQUID_GLASS, MARK_PROGRESSIVE_BLUR, MARK_SQUIRCLE_ICON,
    MARK_VIBRANT_BLEND, ProgressiveBlurUniform, SlotFrameUniform, SquircleIconUniform,
    analytic_dot_wgsl, conic_wheel_wgsl, is_optical_effect_mark, liquid_glass_wgsl,
    lookup_analytic_dot, lookup_conic_wheel, lookup_liquid_glass, lookup_progressive_blur,
    lookup_squircle_icon, progressive_blur_wgsl, squircle_icon_wgsl,
};

const SLOT: u64 = 256;
const LG_SLOT: u64 = 512;
const INITIAL_CAPACITY: usize = 4;

// ============================================================================
// Shared Per-Device Program & Pipeline Cache (Zero-Leak)
// ============================================================================

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProgramKind {
    LiquidGlass,
    ProgressiveBlur,
    ConicWheel,
    SquircleIcon,
    AnalyticDot,
}

impl ProgramKind {
    fn label(self) -> &'static str {
        match self {
            Self::LiquidGlass => "liquid glass",
            Self::ProgressiveBlur => "progressive blur",
            Self::ConicWheel => "conic wheel",
            Self::SquircleIcon => "squircle icon",
            Self::AnalyticDot => "analytic dot",
        }
    }

    fn wgsl(self) -> String {
        match self {
            Self::LiquidGlass => liquid_glass_wgsl(),
            Self::ProgressiveBlur => progressive_blur_wgsl(),
            Self::ConicWheel => conic_wheel_wgsl(),
            Self::SquircleIcon => squircle_icon_wgsl(),
            Self::AnalyticDot => analytic_dot_wgsl(),
        }
    }

    #[cfg(target_os = "windows")]
    fn load_dxbc(self, device: &wgpu::Device) -> Option<Shaders> {
        let wgsl = self.wgsl();
        match self {
            Self::LiquidGlass => dxbc::liquid_glass(device, &wgsl),
            Self::ProgressiveBlur => dxbc::progressive_blur(device, &wgsl),
            Self::ConicWheel => dxbc::conic_wheel(device, &wgsl),
            Self::SquircleIcon => dxbc::squircle_icon(device, &wgsl),
            Self::AnalyticDot => dxbc::analytic_dot(device, &wgsl),
        }
    }

    fn create_bind_layout(self, device: &wgpu::Device) -> wgpu::BindGroupLayout {
        match self {
            Self::LiquidGlass => device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("liquid glass"),
                entries: &[
                    tex_entry(0),
                    tex_entry(1),
                    sampler_entry(2),
                    dyn_uniform_entry(
                        3,
                        wgpu::ShaderStages::VERTEX_FRAGMENT,
                        size_of::<LiquidGlassUniform>(),
                    ),
                    dyn_uniform_entry(
                        4,
                        wgpu::ShaderStages::VERTEX_FRAGMENT,
                        size_of::<SlotFrameUniform>(),
                    ),
                ],
            }),
            Self::ProgressiveBlur => {
                device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: Some("progressive blur"),
                    entries: &[
                        tex_entry(0),
                        tex_entry(1),
                        sampler_entry(2),
                        dyn_uniform_entry(
                            3,
                            wgpu::ShaderStages::FRAGMENT,
                            size_of::<ProgressiveBlurUniform>(),
                        ),
                        dyn_uniform_entry(
                            4,
                            wgpu::ShaderStages::FRAGMENT,
                            size_of::<crate::pyramid::Level>(),
                        ),
                        dyn_uniform_entry(
                            5,
                            wgpu::ShaderStages::VERTEX_FRAGMENT,
                            size_of::<SlotFrameUniform>(),
                        ),
                    ],
                })
            }
            Self::ConicWheel => device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("conic wheel"),
                entries: &[
                    dyn_uniform_entry(
                        0,
                        wgpu::ShaderStages::VERTEX_FRAGMENT,
                        size_of::<SlotFrameUniform>(),
                    ),
                    dyn_uniform_entry(
                        1,
                        wgpu::ShaderStages::FRAGMENT,
                        size_of::<ConicWheelUniform>(),
                    ),
                ],
            }),
            Self::SquircleIcon => device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("squircle icon"),
                entries: &[
                    tex_entry(0),
                    sampler_entry(1),
                    dyn_uniform_entry(
                        2,
                        wgpu::ShaderStages::VERTEX_FRAGMENT,
                        size_of::<SlotFrameUniform>(),
                    ),
                    dyn_uniform_entry(
                        3,
                        wgpu::ShaderStages::FRAGMENT,
                        size_of::<SquircleIconUniform>(),
                    ),
                ],
            }),
            Self::AnalyticDot => device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("analytic dot"),
                entries: &[
                    dyn_uniform_entry(
                        0,
                        wgpu::ShaderStages::VERTEX_FRAGMENT,
                        size_of::<SlotFrameUniform>(),
                    ),
                    dyn_uniform_entry(
                        1,
                        wgpu::ShaderStages::FRAGMENT,
                        size_of::<AnalyticDotUniform>(),
                    ),
                ],
            }),
        }
    }
}

#[derive(Default)]
struct ProgramState {
    #[cfg(target_os = "windows")]
    precompiled_shaders: Option<Shaders>,
    #[cfg(target_os = "windows")]
    precompiled_checked: bool,
    #[cfg(target_os = "windows")]
    precompiled_refused: bool,
    wgsl_shaders: Option<Shaders>,
    bind_layout: Option<wgpu::BindGroupLayout>,
    pipe_layout: Option<wgpu::PipelineLayout>,
    shader_building: bool,
    pipe_layout_building: bool,
    pipelines: HashMap<wgpu::TextureFormat, wgpu::RenderPipeline>,
    in_flight: Vec<wgpu::TextureFormat>,
}

pub(crate) struct SharedProgramCache {
    kind: ProgramKind,
    state: Mutex<ProgramState>,
    ready: Condvar,
}

impl SharedProgramCache {
    fn new(kind: ProgramKind) -> Self {
        Self {
            kind,
            state: Mutex::new(ProgramState::default()),
            ready: Condvar::new(),
        }
    }

    pub(crate) fn ensure_bind_layout(&self, device: &wgpu::Device) -> wgpu::BindGroupLayout {
        {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(layout) = &st.bind_layout {
                return layout.clone();
            }
        }
        let created = self.kind.create_bind_layout(device);
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = &st.bind_layout {
            return existing.clone();
        }
        st.bind_layout = Some(created.clone());
        created
    }

    fn ensure_pipe_layout(
        &self,
        device: &wgpu::Device,
        bind_layout: &wgpu::BindGroupLayout,
    ) -> wgpu::PipelineLayout {
        struct Guard<'a> {
            cache: &'a SharedProgramCache,
            active: bool,
        }
        impl Drop for Guard<'_> {
            fn drop(&mut self) {
                if self.active {
                    let mut st = self.cache.state.lock().unwrap_or_else(|e| e.into_inner());
                    st.pipe_layout_building = false;
                    self.cache.ready.notify_all();
                }
            }
        }

        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(pl) = &st.pipe_layout {
                return pl.clone();
            }
            if st.pipe_layout_building {
                st = self.ready.wait(st).unwrap_or_else(|e| e.into_inner());
                continue;
            }
            st.pipe_layout_building = true;
            break;
        }
        drop(st);

        let mut guard = Guard {
            cache: self,
            active: true,
        };
        let created = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some(self.kind.label()),
            bind_group_layouts: &[Some(bind_layout)],
            immediate_size: 0,
        });

        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.pipe_layout = Some(created.clone());
        st.pipe_layout_building = false;
        guard.active = false;
        self.ready.notify_all();
        created
    }

    #[cfg(target_os = "windows")]
    fn ensure_precompiled_shaders(&self, device: &wgpu::Device) -> Option<Shaders> {
        struct Guard<'a> {
            cache: &'a SharedProgramCache,
            active: bool,
        }
        impl Drop for Guard<'_> {
            fn drop(&mut self) {
                if self.active {
                    let mut st = self.cache.state.lock().unwrap_or_else(|e| e.into_inner());
                    st.shader_building = false;
                    self.cache.ready.notify_all();
                }
            }
        }

        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if st.precompiled_refused {
                return None;
            }
            if let Some(shaders) = &st.precompiled_shaders {
                return Some(shaders.clone());
            }
            if st.precompiled_checked {
                return None;
            }
            if st.shader_building {
                st = self.ready.wait(st).unwrap_or_else(|e| e.into_inner());
                continue;
            }
            st.shader_building = true;
            break;
        }
        drop(st);

        let mut guard = Guard {
            cache: self,
            active: true,
        };
        let loaded = self.kind.load_dxbc(device);

        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.precompiled_checked = true;
        if !st.precompiled_refused {
            st.precompiled_shaders = loaded.clone();
        }
        st.shader_building = false;
        guard.active = false;
        self.ready.notify_all();
        if st.precompiled_refused { None } else { loaded }
    }

    fn ensure_wgsl_shaders(&self, device: &wgpu::Device) -> Shaders {
        struct Guard<'a> {
            cache: &'a SharedProgramCache,
            active: bool,
        }
        impl Drop for Guard<'_> {
            fn drop(&mut self) {
                if self.active {
                    let mut st = self.cache.state.lock().unwrap_or_else(|e| e.into_inner());
                    st.shader_building = false;
                    self.cache.ready.notify_all();
                }
            }
        }

        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(shaders) = &st.wgsl_shaders {
                return shaders.clone();
            }
            if st.shader_building {
                st = self.ready.wait(st).unwrap_or_else(|e| e.into_inner());
                continue;
            }
            st.shader_building = true;
            break;
        }
        drop(st);

        let mut guard = Guard {
            cache: self,
            active: true,
        };
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(self.kind.label()),
            source: wgpu::ShaderSource::Wgsl(self.kind.wgsl().into()),
        });
        let shaders = Shaders::one(module);

        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.wgsl_shaders = Some(shaders.clone());
        st.shader_building = false;
        guard.active = false;
        self.ready.notify_all();
        shaders
    }

    pub(crate) fn pipeline(
        &self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
    ) -> (wgpu::BindGroupLayout, wgpu::RenderPipeline) {
        #[cfg(target_os = "windows")]
        if !dxbc::enabled() {
            let bind_layout = self.ensure_bind_layout(device);
            let pipe_layout = self.ensure_pipe_layout(device, &bind_layout);
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(self.kind.label()),
                source: wgpu::ShaderSource::Wgsl(self.kind.wgsl().into()),
            });
            let pipeline = make_pipeline(
                device,
                self.kind.label(),
                &pipe_layout,
                &Shaders::one(module),
                format,
            );
            return (bind_layout, pipeline);
        }

        struct Guard<'a> {
            cache: &'a SharedProgramCache,
            format: wgpu::TextureFormat,
            active: bool,
        }
        impl Drop for Guard<'_> {
            fn drop(&mut self) {
                if self.active {
                    let mut st = self.cache.state.lock().unwrap_or_else(|e| e.into_inner());
                    st.in_flight.retain(|&f| f != self.format);
                    self.cache.ready.notify_all();
                }
            }
        }

        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(pipeline) = st.pipelines.get(&format).cloned() {
                let layout = st.bind_layout.clone();
                drop(st);
                let layout = layout.unwrap_or_else(|| self.ensure_bind_layout(device));
                return (layout, pipeline);
            }
            if st.in_flight.contains(&format) {
                st = self.ready.wait(st).unwrap_or_else(|e| e.into_inner());
                continue;
            }
            st.in_flight.push(format);
            break;
        }
        drop(st);

        let mut guard = Guard {
            cache: self,
            format,
            active: true,
        };
        let bind_layout = self.ensure_bind_layout(device);
        let pipe_layout = self.ensure_pipe_layout(device, &bind_layout);

        let mut built: Option<wgpu::RenderPipeline> = None;
        #[cfg(target_os = "windows")]
        if let Some(precompiled) = self.ensure_precompiled_shaders(device) {
            if let Some(pipeline) =
                dxbc::checked(device, self.kind.label(), "compiling WGSL", || {
                    make_pipeline(device, self.kind.label(), &pipe_layout, &precompiled, format)
                })
            {
                built = Some(pipeline);
            } else {
                dxbc::note_miss(device);
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                st.precompiled_refused = true;
                st.precompiled_shaders = None;
            }
        }

        let pipeline = built.unwrap_or_else(|| {
            let shaders = self.ensure_wgsl_shaders(device);
            make_pipeline(device, self.kind.label(), &pipe_layout, &shaders, format)
        });

        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.pipelines.entry(format).or_insert_with(|| pipeline.clone());
        st.in_flight.retain(|&f| f != format);
        guard.active = false;
        self.ready.notify_all();
        (bind_layout, pipeline)
    }

    #[cfg(test)]
    pub(crate) fn is_compiled(&self) -> bool {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        #[cfg(target_os = "windows")]
        if st.precompiled_shaders.is_some() {
            return true;
        }
        st.wgsl_shaders.is_some()
    }
}

struct CachedMipIcon {
    weak: Weak<Mutex<MipmapIconState>>,
    generation: u64,
    view: wgpu::TextureView,
}

pub(crate) struct SharedOpticalCache {
    pub(crate) lg: SharedProgramCache,
    pub(crate) pb: SharedProgramCache,
    pub(crate) cw: SharedProgramCache,
    pub(crate) si: SharedProgramCache,
    pub(crate) ad: SharedProgramCache,
    pyramid: Mutex<Option<Arc<WarmedPyramid>>>,
    pub(crate) sampler: wgpu::Sampler,
    pub(crate) icon_sampler: wgpu::Sampler,
    pub(crate) dummy_srgb_tex: wgpu::TextureView,
    icons: Mutex<HashMap<u64, CachedMipIcon>>,
}

impl SharedOpticalCache {
    fn new(device: &wgpu::Device) -> Self {
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("optical sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let icon_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("optical icon trilinear sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: 4,
            ..Default::default()
        });
        let dummy_srgb_tex = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("optical icon dummy srgb"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            })
            .create_view(&Default::default());
        Self {
            lg: SharedProgramCache::new(ProgramKind::LiquidGlass),
            pb: SharedProgramCache::new(ProgramKind::ProgressiveBlur),
            cw: SharedProgramCache::new(ProgramKind::ConicWheel),
            si: SharedProgramCache::new(ProgramKind::SquircleIcon),
            ad: SharedProgramCache::new(ProgramKind::AnalyticDot),
            pyramid: Mutex::new(None),
            sampler,
            icon_sampler,
            dummy_srgb_tex,
            icons: Mutex::new(HashMap::new()),
        }
    }

    pub(crate) fn ensure_icon_view(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        handle: &MipmapIconHandle,
    ) -> (wgpu::TextureView, u64) {
        let cur_gen = handle.generation();
        let icon_id = handle.id();
        if cur_gen == 0 {
            return (self.dummy_srgb_tex.clone(), 0);
        }
        {
            let map = self.icons.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(cached) = map.get(&icon_id)
                && cached.generation == cur_gen
            {
                return (cached.view.clone(), cur_gen);
            }
        }
        let Some(payload) = handle.snapshot() else {
            return (self.dummy_srgb_tex.clone(), 0);
        };
        let mip_count = (payload.mips.len() as u32).max(1);
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("optical mipmap icon"),
            size: wgpu::Extent3d {
                width: payload.width.max(1),
                height: payload.height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: mip_count,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        for (level_idx, mip) in payload.mips.iter().enumerate() {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &tex,
                    mip_level: level_idx as u32,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &mip.pixels,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(mip.width * 4),
                    rows_per_image: Some(mip.height),
                },
                wgpu::Extent3d {
                    width: mip.width,
                    height: mip.height,
                    depth_or_array_layers: 1,
                },
            );
        }
        let view = tex.create_view(&Default::default());
        let mut map = self.icons.lock().unwrap_or_else(|e| e.into_inner());
        map.insert(
            icon_id,
            CachedMipIcon {
                weak: handle.downgrade(),
                generation: payload.generation,
                view: view.clone(),
            },
        );
        (view, payload.generation)
    }

    pub(crate) fn retain_live_icons(&self) {
        if let Ok(mut map) = self.icons.lock() {
            map.retain(|_, entry| entry.weak.strong_count() > 0);
        }
    }

    pub(crate) fn warmed_pyramid(&self, device: &wgpu::Device) -> Arc<WarmedPyramid> {
        let mut slot = self.pyramid.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(p) = slot.as_ref() {
            return Arc::clone(p);
        }
        let created = Arc::new(WarmedPyramid::new(device));
        *slot = Some(Arc::clone(&created));
        created
    }
}

fn registry() -> &'static Mutex<HashMap<DeviceId, Weak<SharedOpticalCache>>> {
    static REG: OnceLock<Mutex<HashMap<DeviceId, Weak<SharedOpticalCache>>>> = OnceLock::new();
    REG.get_or_init(|| Mutex::new(HashMap::new()))
}

type CachedDeviceSlot = Option<(DeviceId, Arc<SharedOpticalCache>)>;

fn handoff_cache() -> &'static Mutex<CachedDeviceSlot> {
    static HANDOFF: OnceLock<Mutex<CachedDeviceSlot>> = OnceLock::new();
    HANDOFF.get_or_init(|| Mutex::new(None))
}

fn offscreen_cache() -> &'static Mutex<CachedDeviceSlot> {
    static OFFSCREEN: OnceLock<Mutex<CachedDeviceSlot>> = OnceLock::new();
    OFFSCREEN.get_or_init(|| Mutex::new(None))
}

pub(crate) fn shared_cache_for_compositor(device: &wgpu::Device) -> Arc<SharedOpticalCache> {
    let Some(id) = DeviceId::of(device) else {
        return Arc::new(SharedOpticalCache::new(device));
    };
    if let Ok(mut handoff) = handoff_cache().lock()
        && let Some((hid, _)) = handoff.as_ref()
        && *hid == id
        && let Some((_, cached)) = handoff.take()
    {
        return cached;
    }
    shared_cache_for_device_id(device, id)
}

pub(crate) fn shared_cache_for_offscreen(device: &wgpu::Device) -> Arc<SharedOpticalCache> {
    let Some(id) = DeviceId::of(device) else {
        return Arc::new(SharedOpticalCache::new(device));
    };
    {
        let mut slot = offscreen_cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some((oid, cached)) = slot.as_ref()
            && *oid == id
        {
            return Arc::clone(cached);
        }
        let created = shared_cache_for_device_id(device, id);
        *slot = Some((id, Arc::clone(&created)));
        created
    }
}

fn shared_cache_for_device_id(device: &wgpu::Device, id: DeviceId) -> Arc<SharedOpticalCache> {
    let mut reg = registry().lock().unwrap_or_else(|e| e.into_inner());
    reg.retain(|_, weak| weak.strong_count() > 0);
    if let Some(existing) = reg.get(&id).and_then(Weak::upgrade) {
        return existing;
    }
    let created = Arc::new(SharedOpticalCache::new(device));
    reg.insert(id, Arc::downgrade(&created));
    created
}

/// Prewarms all optical shader pipelines (`LiquidGlass`, `ProgressiveBlur`, `ConicWheel`, and
/// `WarmedPyramid`) on `device` for `Bgra8Unorm` and `Rgba16Float`. Intended as the callback to
/// `rune::warm_gpu_with(...)`.
pub fn prewarm_optical_pipelines(device: &wgpu::Device) {
    let cache = {
        let Some(id) = DeviceId::of(device) else {
            return;
        };
        shared_cache_for_device_id(device, id)
    };
    let _ = cache.warmed_pyramid(device);
    for fmt in [wgpu::TextureFormat::Bgra8Unorm, LAYER_FORMAT] {
        let _ = cache.lg.pipeline(device, fmt);
        let _ = cache.pb.pipeline(device, fmt);
        let _ = cache.cw.pipeline(device, fmt);
        let _ = cache.si.pipeline(device, fmt);
        let _ = cache.ad.pipeline(device, fmt);
    }
    if let Some(id) = DeviceId::of(device) {
        let mut handoff = handoff_cache().lock().unwrap_or_else(|e| e.into_inner());
        *handoff = Some((id, cache));
    }
}

/// Evicts any cached optical pipelines owned by `device` so removed GPU devices are never pinned.
pub fn evict_device_cache(device: &wgpu::Device) {
    let Some(id) = DeviceId::of(device) else {
        return;
    };
    evict_device_cache_by_id(id);
}

fn evict_device_cache_by_id(id: DeviceId) {
    if let Ok(mut reg) = registry().lock() {
        reg.remove(&id);
    }
    if let Ok(mut handoff) = handoff_cache().lock()
        && handoff.as_ref().is_some_and(|(hid, _)| *hid == id)
    {
        *handoff = None;
    }
    if let Ok(mut offscreen) = offscreen_cache().lock()
        && offscreen.as_ref().is_some_and(|(oid, _)| *oid == id)
    {
        *offscreen = None;
    }
    #[cfg(target_os = "windows")]
    dxbc::clear_misses(id);
}

/// Shader stage family compiled directly from WGSL by `compile_wgsl_stage_now`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpticalShaderStage {
    BackdropBlur,
    LiquidGlass,
    ProgressiveBlur,
    ConicWheel,
    SquircleIcon,
    AnalyticDot,
}

/// Compiles one standalone optical WGSL stage directly from source without consulting DXBC or
/// pipeline caches so Naga emits HLSL debug logs for `regen_optical_dxbc`.
pub fn compile_wgsl_stage_now(device: &wgpu::Device, stage: OpticalShaderStage) {
    dxbc::with_dxbc_enabled(false, || match stage {
        OpticalShaderStage::BackdropBlur => {
            let _pyramid = WarmedPyramid::new(device);
        }
        OpticalShaderStage::LiquidGlass
        | OpticalShaderStage::ProgressiveBlur
        | OpticalShaderStage::ConicWheel
        | OpticalShaderStage::SquircleIcon
        | OpticalShaderStage::AnalyticDot => {
            let kind = match stage {
                OpticalShaderStage::LiquidGlass => ProgramKind::LiquidGlass,
                OpticalShaderStage::ProgressiveBlur => ProgramKind::ProgressiveBlur,
                OpticalShaderStage::ConicWheel => ProgramKind::ConicWheel,
                OpticalShaderStage::SquircleIcon => ProgramKind::SquircleIcon,
                OpticalShaderStage::AnalyticDot => ProgramKind::AnalyticDot,
                OpticalShaderStage::BackdropBlur => unreachable!(),
            };
            let bind_layout = kind.create_bind_layout(device);
            let pipe_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(kind.label()),
                bind_group_layouts: &[Some(&bind_layout)],
                immediate_size: 0,
            });
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(kind.label()),
                source: wgpu::ShaderSource::Wgsl(kind.wgsl().into()),
            });
            let _pipeline = make_pipeline(
                device,
                kind.label(),
                &pipe_layout,
                &Shaders::one(module),
                wgpu::TextureFormat::Bgra8Unorm,
            );
        }
    });
}

/// Compiles all four standalone optical WGSL passes directly from source without consulting DXBC or
/// pipeline caches so Naga emits HLSL debug logs for `regen_optical_dxbc`.
pub fn compile_wgsl_stages_now(device: &wgpu::Device) {
    for stage in [
        OpticalShaderStage::BackdropBlur,
        OpticalShaderStage::LiquidGlass,
        OpticalShaderStage::ProgressiveBlur,
        OpticalShaderStage::ConicWheel,
        OpticalShaderStage::SquircleIcon,
        OpticalShaderStage::AnalyticDot,
    ] {
        compile_wgsl_stage_now(device, stage);
    }
}

// ============================================================================
// Descriptor Helpers
// ============================================================================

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

fn dyn_uniform_entry(
    binding: u32,
    visibility: wgpu::ShaderStages,
    bytes: usize,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: true,
            min_binding_size: wgpu::BufferSize::new(bytes as u64),
        },
        count: None,
    }
}

fn make_uniform_buffer(device: &wgpu::Device, label: &str, slots: usize, stride: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: slots as u64 * stride,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn make_pipeline(
    device: &wgpu::Device,
    label: &str,
    layout: &wgpu::PipelineLayout,
    shaders: &Shaders,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: &shaders.vertex,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleStrip,
            strip_index_format: None,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode: None,
            unclipped_depth: false,
            polygon_mode: wgpu::PolygonMode::Fill,
            conservative: false,
        },
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shaders.fragment,
            entry_point: Some("fs"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

// ============================================================================
// Per-Pass Uniform Upload & Draw Encoding (`OpticalPass`)
// ============================================================================

#[derive(Clone, Copy)]
enum PreparedKind {
    LiquidGlass {
        slot: usize,
        frame_slot: usize,
        needs_backdrop: bool,
        needs_pyramid: bool,
        bleed_px: f32,
    },
    ProgressiveBlur {
        slot: usize,
        frame_slot: usize,
        needs_backdrop: bool,
        needs_pyramid: bool,
        lvl_offset: u32,
    },
    ConicWheel {
        slot: usize,
        frame_slot: usize,
    },
    SquircleIcon {
        slot: usize,
        frame_slot: usize,
        icon_id: u64,
        icon_gen: u64,
    },
    AnalyticDot {
        slot: usize,
        frame_slot: usize,
    },
}

pub(crate) struct OpticalPass {
    cache: Arc<SharedOpticalCache>,
    dummy_tex: wgpu::TextureView,
    dummy_level: wgpu::Buffer,
    pyramid: Option<PyramidPass>,

    slot_uniforms: Option<wgpu::Buffer>,
    slot_cap: usize,

    lg_pipelines: HashMap<wgpu::TextureFormat, wgpu::RenderPipeline>,
    lg_uniforms: Option<wgpu::Buffer>,
    lg_cap: usize,
    lg_binds: Vec<(Option<wgpu::TextureView>, u64, wgpu::BindGroup)>,

    pb_pipelines: HashMap<wgpu::TextureFormat, wgpu::RenderPipeline>,
    pb_uniforms: Option<wgpu::Buffer>,
    pb_cap: usize,
    pb_binds: Vec<(Option<wgpu::TextureView>, u64, wgpu::BindGroup)>,

    cw_pipelines: HashMap<wgpu::TextureFormat, wgpu::RenderPipeline>,
    cw_uniforms: Option<wgpu::Buffer>,
    cw_cap: usize,
    cw_bind: Option<wgpu::BindGroup>,

    si_pipelines: HashMap<wgpu::TextureFormat, wgpu::RenderPipeline>,
    si_uniforms: Option<wgpu::Buffer>,
    si_cap: usize,
    si_binds: HashMap<u64, (u64, u64, wgpu::BindGroup)>,

    ad_pipelines: HashMap<wgpu::TextureFormat, wgpu::RenderPipeline>,
    ad_uniforms: Option<wgpu::Buffer>,
    ad_cap: usize,
    ad_bind: Option<wgpu::BindGroup>,

    uniform_gen: u64,
    records: HashMap<u32, PreparedKind>,
    seen_backdrops: Vec<wgpu::TextureView>,
    icon_views: HashMap<u64, wgpu::TextureView>,
    seen_icons: HashSet<u64>,
}

impl OpticalPass {
    pub(crate) fn new(device: &wgpu::Device, cache: Arc<SharedOpticalCache>) -> Self {
        let dummy_tex = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("optical stand-in"),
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
        let dummy_level = make_uniform_buffer(device, "optical dummy level", 1, SLOT);

        Self {
            cache,
            dummy_tex,
            dummy_level,
            pyramid: None,
            slot_uniforms: None,
            slot_cap: 0,
            lg_pipelines: HashMap::new(),
            lg_uniforms: None,
            lg_cap: 0,
            lg_binds: Vec::new(),
            pb_pipelines: HashMap::new(),
            pb_uniforms: None,
            pb_cap: 0,
            pb_binds: Vec::new(),
            cw_pipelines: HashMap::new(),
            cw_uniforms: None,
            cw_cap: 0,
            cw_bind: None,
            si_pipelines: HashMap::new(),
            si_uniforms: None,
            si_cap: 0,
            si_binds: HashMap::new(),
            ad_pipelines: HashMap::new(),
            ad_uniforms: None,
            ad_cap: 0,
            ad_bind: None,
            uniform_gen: 0,
            records: HashMap::new(),
            seen_backdrops: Vec::new(),
            icon_views: HashMap::new(),
            seen_icons: HashSet::new(),
        }
    }

    pub(crate) fn clear_frame_refs(&mut self) {
        self.records.clear();
        self.lg_binds.clear();
        self.pb_binds.clear();
        self.si_binds.clear();
        self.seen_backdrops.clear();
        self.icon_views.clear();
        self.seen_icons.clear();
        if let Some(p) = &mut self.pyramid {
            p.clear_backdrops();
        }
    }

    fn ensure_buf(
        device: &wgpu::Device,
        buf: &mut Option<wgpu::Buffer>,
        cap: &mut usize,
        need: usize,
        stride: u64,
        label: &str,
        generation: &mut u64,
    ) -> bool {
        if need <= *cap {
            return false;
        }
        let max_slots = (device.limits().max_buffer_size.min(u32::MAX as u64) / stride) as usize;
        let target = need.next_power_of_two().max(INITIAL_CAPACITY).min(max_slots);
        if target <= *cap {
            return false;
        }
        *buf = Some(make_uniform_buffer(device, label, target, stride));
        *cap = target;
        *generation = generation.wrapping_add(1);
        true
    }

    fn upload_slots<T: bytemuck::Pod>(
        queue: &wgpu::Queue,
        buf: Option<&wgpu::Buffer>,
        cap: usize,
        stride: u64,
        items: &[T],
    ) {
        let Some(buf) = buf else { return };
        if items.is_empty() {
            return;
        }
        let count = items.len().min(cap);
        let mut bytes = vec![0u8; count * stride as usize];
        for (slot, item) in items.iter().take(count).enumerate() {
            let off = slot * stride as usize;
            bytes[off..off + size_of::<T>()].copy_from_slice(bytemuck::bytes_of(item));
        }
        queue.write_buffer(buf, 0, &bytes);
    }

    #[allow(clippy::too_many_lines)]
    pub(crate) fn prepare_sites(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        sites: &[EffectSite<'_>],
        frame_size: (u32, u32),
    ) -> bool {
        self.records.clear();
        self.seen_backdrops.clear();
        self.icon_views.clear();
        self.seen_icons.clear();
        let (vw, vh) = frame_size;
        if sites.is_empty() || vw == 0 || vh == 0 {
            self.clear_frame_refs();
            return false;
        }
        let mut icons_changed = false;

        let mut pyr_requests: Vec<(u32, [f32; 4], f32, bool)> = Vec::new();
        for site in sites {
            if !is_optical_effect_mark(site.mark) {
                continue;
            }
            let handle = site.data[0].to_bits();
            if let Some((rect, sigma, down_only)) =
                site_pyramid_request(site.mark, handle, site.instance.rect, site.scale)
            {
                pyr_requests.push((site.index, rect, sigma, down_only));
            }
        }
        if !pyr_requests.is_empty() {
            if self.pyramid.is_none() {
                let warmed = self.cache.warmed_pyramid(device);
                self.pyramid = Some(PyramidPass::new(device, warmed));
            }
            if let Some(p) = &mut self.pyramid {
                p.prepare(device, queue, frame_size, &pyr_requests);
            }
        } else if let Some(p) = &mut self.pyramid {
            p.prepare(device, queue, frame_size, &[]);
        }

        let mut frame_uniforms: Vec<SlotFrameUniform> = Vec::new();
        let mut lg_uniforms: Vec<LiquidGlassUniform> = Vec::new();
        let mut pb_uniforms: Vec<ProgressiveBlurUniform> = Vec::new();
        let mut cw_uniforms: Vec<ConicWheelUniform> = Vec::new();
        let mut si_uniforms: Vec<SquircleIconUniform> = Vec::new();
        let mut ad_uniforms: Vec<AnalyticDotUniform> = Vec::new();

        let mut lg_formats: HashSet<wgpu::TextureFormat> = HashSet::new();
        let mut pb_formats: HashSet<wgpu::TextureFormat> = HashSet::new();
        let mut cw_formats: HashSet<wgpu::TextureFormat> = HashSet::new();
        let mut si_formats: HashSet<wgpu::TextureFormat> = HashSet::new();
        let mut ad_formats: HashSet<wgpu::TextureFormat> = HashSet::new();

        let vw_f = vw.max(1) as f32;
        let vh_f = vh.max(1) as f32;

        for site in sites {
            if !is_optical_effect_mark(site.mark) {
                continue;
            }
            let handle = site.data[0].to_bits();
            let presence = site.opacity.clamp(0.0, 1.0);
            let scale = site.scale.max(0.5);
            let slot_u = SlotFrameUniform {
                projection: [
                    site.origin[0],
                    site.origin[1],
                    site.size[0].max(1) as f32,
                    site.size[1].max(1) as f32,
                ],
                rect: site.instance.rect,
                radii: site.instance.radii,
                clip: site.instance.clip,
                fade: site.instance.fade,
                param0: [presence, 0.0, site.fade_stops[0], site.fade_stops[1]],
                data: site.data,
            };

            match site.mark {
                MARK_LIQUID_GLASS => {
                    let Some(spec) = lookup_liquid_glass(handle) else {
                        continue;
                    };
                    lg_formats.insert(site.format);
                    let pyr = self.pyramid.as_ref().and_then(|p| p.record_info(site.index));
                    let has_pyramid = pyr.is_some() && spec.needs_pyramid();
                    let pyramid_place = pyr.map_or([0.0, 0.0, vw_f, vh_f], |p| p.place);
                    let u = spec.to_uniform(
                        site.instance.rect,
                        site.instance.radii.map(f32::abs),
                        scale,
                        presence,
                        pyramid_place,
                        frame_size,
                        site.srgb_blend,
                        has_pyramid,
                    );
                    let slot = lg_uniforms.len();
                    lg_uniforms.push(u);
                    let frame_slot = frame_uniforms.len();
                    frame_uniforms.push(slot_u);
                    self.records.insert(
                        site.index,
                        PreparedKind::LiquidGlass {
                            slot,
                            frame_slot,
                            needs_backdrop: spec.needs_backdrop(),
                            needs_pyramid: has_pyramid,
                            bleed_px: spec.bleed_pt() * scale + 2.0,
                        },
                    );
                }
                MARK_PROGRESSIVE_BLUR | MARK_VIBRANT_BLEND => {
                    let Some(spec) = lookup_progressive_blur(handle) else {
                        continue;
                    };
                    pb_formats.insert(site.format);
                    let pyr = self.pyramid.as_ref().and_then(|p| p.record_info(site.index));
                    let has_pyramid = pyr.is_some() && spec.needs_pyramid();
                    let pyramid_extent = pyr.map_or([vw_f, vh_f], |p| [p.place[2], p.place[3]]);
                    let lvl_offset = pyr.map_or(0, |p| p.level_offset);
                    let u = spec.to_uniform(
                        site.instance.rect,
                        scale,
                        presence,
                        frame_size,
                        pyramid_extent,
                        site.srgb_blend,
                        has_pyramid,
                    );
                    let slot = pb_uniforms.len();
                    pb_uniforms.push(u);
                    let frame_slot = frame_uniforms.len();
                    frame_uniforms.push(slot_u);
                    self.records.insert(
                        site.index,
                        PreparedKind::ProgressiveBlur {
                            slot,
                            frame_slot,
                            needs_backdrop: spec.needs_backdrop(),
                            needs_pyramid: has_pyramid,
                            lvl_offset,
                        },
                    );
                }
                MARK_CONIC_WHEEL => {
                    let Some(spec) = lookup_conic_wheel(handle) else {
                        continue;
                    };
                    cw_formats.insert(site.format);
                    let u = ConicWheelUniform {
                        params: [
                            spec.inner_border_alpha.clamp(0.0, 1.0),
                            spec.angle_offset_rad,
                            scale,
                            presence,
                        ],
                        style: [if site.srgb_blend { 1.0 } else { 0.0 }, 0.0, 0.0, 0.0],
                    };
                    let slot = cw_uniforms.len();
                    cw_uniforms.push(u);
                    let frame_slot = frame_uniforms.len();
                    frame_uniforms.push(slot_u);
                    self.records
                        .insert(site.index, PreparedKind::ConicWheel { slot, frame_slot });
                }
                MARK_SQUIRCLE_ICON => {
                    let Some(spec) = lookup_squircle_icon(handle) else {
                        continue;
                    };
                    si_formats.insert(site.format);
                    let icon_id = spec.icon.id();
                    let (view, icon_gen) = self.cache.ensure_icon_view(device, queue, &spec.icon);
                    if self
                        .si_binds
                        .get(&icon_id)
                        .is_some_and(|&(_, igen, _)| igen != icon_gen)
                    {
                        icons_changed = true;
                    }
                    self.seen_icons.insert(icon_id);
                    self.icon_views.entry(icon_id).or_insert(view);
                    let u = spec.to_uniform(scale, presence, site.srgb_blend);
                    let slot = si_uniforms.len();
                    si_uniforms.push(u);
                    let frame_slot = frame_uniforms.len();
                    frame_uniforms.push(slot_u);
                    self.records.insert(
                        site.index,
                        PreparedKind::SquircleIcon {
                            slot,
                            frame_slot,
                            icon_id,
                            icon_gen,
                        },
                    );
                }
                MARK_ANALYTIC_DOT => {
                    let Some(spec) = lookup_analytic_dot(handle) else {
                        continue;
                    };
                    ad_formats.insert(site.format);
                    let u = spec.to_uniform(scale, presence, site.srgb_blend);
                    let slot = ad_uniforms.len();
                    ad_uniforms.push(u);
                    let frame_slot = frame_uniforms.len();
                    frame_uniforms.push(slot_u);
                    self.records
                        .insert(site.index, PreparedKind::AnalyticDot { slot, frame_slot });
                }
                _ => {}
            }
        }

        if self.records.is_empty() {
            return false;
        }

        for fmt in lg_formats {
            self.lg_pipelines
                .entry(fmt)
                .or_insert_with(|| self.cache.lg.pipeline(device, fmt).1);
        }
        for fmt in pb_formats {
            self.pb_pipelines
                .entry(fmt)
                .or_insert_with(|| self.cache.pb.pipeline(device, fmt).1);
        }
        for fmt in cw_formats {
            self.cw_pipelines
                .entry(fmt)
                .or_insert_with(|| self.cache.cw.pipeline(device, fmt).1);
        }
        for fmt in si_formats {
            self.si_pipelines
                .entry(fmt)
                .or_insert_with(|| self.cache.si.pipeline(device, fmt).1);
        }
        for fmt in ad_formats {
            self.ad_pipelines
                .entry(fmt)
                .or_insert_with(|| self.cache.ad.pipeline(device, fmt).1);
        }

        let slot_rebuilt = Self::ensure_buf(
            device,
            &mut self.slot_uniforms,
            &mut self.slot_cap,
            frame_uniforms.len(),
            SLOT,
            "optical slot frame uniforms",
            &mut self.uniform_gen,
        );
        let lg_rebuilt = Self::ensure_buf(
            device,
            &mut self.lg_uniforms,
            &mut self.lg_cap,
            lg_uniforms.len(),
            LG_SLOT,
            "liquid glass uniforms",
            &mut self.uniform_gen,
        );
        let pb_rebuilt = Self::ensure_buf(
            device,
            &mut self.pb_uniforms,
            &mut self.pb_cap,
            pb_uniforms.len(),
            SLOT,
            "progressive blur uniforms",
            &mut self.uniform_gen,
        );
        let cw_rebuilt = Self::ensure_buf(
            device,
            &mut self.cw_uniforms,
            &mut self.cw_cap,
            cw_uniforms.len(),
            SLOT,
            "conic wheel uniforms",
            &mut self.uniform_gen,
        );
        let si_rebuilt = Self::ensure_buf(
            device,
            &mut self.si_uniforms,
            &mut self.si_cap,
            si_uniforms.len(),
            SLOT,
            "squircle icon uniforms",
            &mut self.uniform_gen,
        );
        let ad_rebuilt = Self::ensure_buf(
            device,
            &mut self.ad_uniforms,
            &mut self.ad_cap,
            ad_uniforms.len(),
            SLOT,
            "analytic dot uniforms",
            &mut self.uniform_gen,
        );
        if slot_rebuilt || lg_rebuilt {
            self.lg_binds.clear();
        }
        if slot_rebuilt || pb_rebuilt {
            self.pb_binds.clear();
        }
        if slot_rebuilt || si_rebuilt {
            self.si_binds.clear();
        }
        if (slot_rebuilt || cw_rebuilt)
            && let (Some(slot_buf), Some(cw_buf)) = (&self.slot_uniforms, &self.cw_uniforms)
        {
            let layout = self.cache.cw.ensure_bind_layout(device);
            self.cw_bind = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("conic wheel"),
                layout: &layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: slot_buf,
                            offset: 0,
                            size: wgpu::BufferSize::new(size_of::<SlotFrameUniform>() as u64),
                        }),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: cw_buf,
                            offset: 0,
                            size: wgpu::BufferSize::new(size_of::<ConicWheelUniform>() as u64),
                        }),
                    },
                ],
            }));
        }
        if (slot_rebuilt || ad_rebuilt)
            && let (Some(slot_buf), Some(ad_buf)) = (&self.slot_uniforms, &self.ad_uniforms)
        {
            let layout = self.cache.ad.ensure_bind_layout(device);
            self.ad_bind = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("analytic dot"),
                layout: &layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: slot_buf,
                            offset: 0,
                            size: wgpu::BufferSize::new(size_of::<SlotFrameUniform>() as u64),
                        }),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: ad_buf,
                            offset: 0,
                            size: wgpu::BufferSize::new(size_of::<AnalyticDotUniform>() as u64),
                        }),
                    },
                ],
            }));
        }

        Self::upload_slots(
            queue,
            self.slot_uniforms.as_ref(),
            self.slot_cap,
            SLOT,
            &frame_uniforms,
        );
        Self::upload_slots(
            queue,
            self.lg_uniforms.as_ref(),
            self.lg_cap,
            LG_SLOT,
            &lg_uniforms,
        );
        Self::upload_slots(
            queue,
            self.pb_uniforms.as_ref(),
            self.pb_cap,
            SLOT,
            &pb_uniforms,
        );
        Self::upload_slots(
            queue,
            self.cw_uniforms.as_ref(),
            self.cw_cap,
            SLOT,
            &cw_uniforms,
        );
        Self::upload_slots(
            queue,
            self.si_uniforms.as_ref(),
            self.si_cap,
            SLOT,
            &si_uniforms,
        );
        Self::upload_slots(
            queue,
            self.ad_uniforms.as_ref(),
            self.ad_cap,
            SLOT,
            &ad_uniforms,
        );
        icons_changed
    }

    pub(crate) fn handle_phase(
        &mut self,
        device: &wgpu::Device,
        phase: EffectPhase<'_, '_>,
        site: &EffectSite<'_>,
    ) {
        let Some(&rec) = self.records.get(&site.index) else {
            return;
        };
        match phase {
            EffectPhase::Backdrop(encoder) => {
                let (Some(bd), Some(pyr)) = (site.backdrop, &mut self.pyramid) else {
                    return;
                };
                if !self.seen_backdrops.contains(bd) {
                    self.seen_backdrops.push(bd.clone());
                }
                let needs_pyr = match rec {
                    PreparedKind::LiquidGlass {
                        needs_backdrop,
                        needs_pyramid,
                        ..
                    } => needs_backdrop && needs_pyramid,
                    PreparedKind::ProgressiveBlur {
                        needs_backdrop,
                        needs_pyramid,
                        ..
                    } => needs_backdrop && needs_pyramid,
                    PreparedKind::ConicWheel { .. }
                    | PreparedKind::SquircleIcon { .. }
                    | PreparedKind::AnalyticDot { .. } => false,
                };
                if needs_pyr {
                    pyr.encode_for(device, encoder, bd, site.index);
                }
            }
            EffectPhase::Draw(rpass) => {
                self.draw_site(device, rpass, site, rec);
            }
        }
    }

    pub(crate) fn end_frame(&mut self) {
        let seen = &self.seen_backdrops;
        self.lg_binds
            .retain(|(key, _, _)| key.as_ref().is_none_or(|v| seen.contains(v)));
        self.pb_binds
            .retain(|(key, _, _)| key.as_ref().is_none_or(|v| seen.contains(v)));
        if let Some(p) = &mut self.pyramid {
            p.retain_backdrops(seen);
        }
        let seen_icons = &self.seen_icons;
        self.si_binds.retain(|id, _| seen_icons.contains(id));
        self.icon_views.clear();
        self.cache.retain_live_icons();
    }

    #[allow(clippy::too_many_lines)]
    fn draw_site(
        &mut self,
        device: &wgpu::Device,
        rpass: &mut wgpu::RenderPass<'_>,
        site: &EffectSite<'_>,
        rec: PreparedKind,
    ) {
        let bleed = match rec {
            PreparedKind::LiquidGlass { bleed_px, .. } => bleed_px,
            PreparedKind::ProgressiveBlur { .. }
            | PreparedKind::ConicWheel { .. }
            | PreparedKind::SquircleIcon { .. }
            | PreparedKind::AnalyticDot { .. } => 2.0,
        };
        let [sx, sy, sw, sh] = site.scissor;
        let [ox, oy] = site.origin;
        let [mw, mh] = site.size;
        let r = site.instance.rect;
        let c = site.instance.clip;
        let edge = |v: f32, o: f32, max: u32| (v - o).clamp(0.0, max as f32) as u32;
        let (x0, y0) = (
            edge((r[0] - bleed).max(c[0]).floor(), ox, mw).max(sx),
            edge((r[1] - bleed).max(c[1]).floor(), oy, mh).max(sy),
        );
        let (x1, y1) = (
            edge((r[0] + r[2] + bleed).min(c[2]).ceil(), ox, mw).min(sx + sw),
            edge((r[1] + r[3] + bleed).min(c[3]).ceil(), oy, mh).min(sy + sh),
        );
        if x1 <= x0 || y1 <= y0 {
            return;
        }

        let pyr_gen = self.pyramid.as_ref().map_or(0, PyramidPass::generation);
        let bind_gen = self.uniform_gen ^ pyr_gen.rotate_left(17);

        match rec {
            PreparedKind::LiquidGlass {
                slot,
                frame_slot,
                needs_backdrop,
                ..
            } => {
                if slot >= self.lg_cap || frame_slot >= self.slot_cap {
                    return;
                }
                let Some(pipeline) = self.lg_pipelines.get(&site.format) else {
                    return;
                };
                let (Some(lg_buf), Some(slot_buf)) = (&self.lg_uniforms, &self.slot_uniforms)
                else {
                    return;
                };
                let bd_key = if needs_backdrop {
                    let Some(bd) = site.backdrop else {
                        return;
                    };
                    if !self.seen_backdrops.contains(bd) {
                        self.seen_backdrops.push(bd.clone());
                    }
                    Some(bd.clone())
                } else {
                    None
                };
                let existing_idx = self.lg_binds.iter().position(|(k, _, _)| *k == bd_key);
                if existing_idx.is_none_or(|i| self.lg_binds[i].1 != bind_gen) {
                    let layout = self.cache.lg.ensure_bind_layout(device);
                    let bd_view = bd_key.as_ref().unwrap_or(&self.dummy_tex);
                    let blur_view = if needs_backdrop {
                        self.pyramid
                            .as_ref()
                            .and_then(PyramidPass::pyramid_views)
                            .map_or(&self.dummy_tex, |(up0, _)| up0)
                    } else {
                        &self.dummy_tex
                    };
                    let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("liquid glass"),
                        layout: &layout,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: wgpu::BindingResource::TextureView(bd_view),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: wgpu::BindingResource::TextureView(blur_view),
                            },
                            wgpu::BindGroupEntry {
                                binding: 2,
                                resource: wgpu::BindingResource::Sampler(&self.cache.sampler),
                            },
                            wgpu::BindGroupEntry {
                                binding: 3,
                                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                    buffer: lg_buf,
                                    offset: 0,
                                    size: wgpu::BufferSize::new(size_of::<LiquidGlassUniform>() as u64),
                                }),
                            },
                            wgpu::BindGroupEntry {
                                binding: 4,
                                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                    buffer: slot_buf,
                                    offset: 0,
                                    size: wgpu::BufferSize::new(size_of::<SlotFrameUniform>() as u64),
                                }),
                            },
                        ],
                    });
                    if let Some(i) = existing_idx {
                        self.lg_binds[i] = (bd_key.clone(), bind_gen, bind);
                    } else {
                        self.lg_binds.push((bd_key.clone(), bind_gen, bind));
                    }
                }
                let Some((_, _, bind)) = self.lg_binds.iter().find(|(k, _, _)| *k == bd_key) else {
                    return;
                };
                rpass.set_scissor_rect(x0, y0, x1 - x0, y1 - y0);
                rpass.set_pipeline(pipeline);
                rpass.set_bind_group(
                    0,
                    bind,
                    &[
                        (slot as u64 * LG_SLOT) as u32,
                        (frame_slot as u64 * SLOT) as u32,
                    ],
                );
                rpass.draw(0..4, 0..1);
            }
            PreparedKind::ProgressiveBlur {
                slot,
                frame_slot,
                needs_backdrop,
                needs_pyramid,
                lvl_offset,
            } => {
                if slot >= self.pb_cap || frame_slot >= self.slot_cap {
                    return;
                }
                let Some(pipeline) = self.pb_pipelines.get(&site.format) else {
                    return;
                };
                let (Some(pb_buf), Some(slot_buf)) = (&self.pb_uniforms, &self.slot_uniforms)
                else {
                    return;
                };
                let bd_key = if needs_backdrop {
                    let Some(bd) = site.backdrop else {
                        return;
                    };
                    if !self.seen_backdrops.contains(bd) {
                        self.seen_backdrops.push(bd.clone());
                    }
                    Some(bd.clone())
                } else {
                    None
                };
                let existing_idx = self.pb_binds.iter().position(|(k, _, _)| *k == bd_key);
                if existing_idx.is_none_or(|i| self.pb_binds[i].1 != bind_gen) {
                    let layout = self.cache.pb.ensure_bind_layout(device);
                    let bd_view = bd_key.as_ref().unwrap_or(&self.dummy_tex);
                    let (pyr_view, lvl_buf) = if needs_backdrop {
                        self.pyramid
                            .as_ref()
                            .and_then(|p| {
                                p.pyramid_views()
                                    .map(|(_, down_all)| (down_all, p.uniforms_buffer()))
                            })
                            .unwrap_or((&self.dummy_tex, &self.dummy_level))
                    } else {
                        (&self.dummy_tex, &self.dummy_level)
                    };
                    let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("progressive blur"),
                        layout: &layout,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: wgpu::BindingResource::TextureView(bd_view),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: wgpu::BindingResource::TextureView(pyr_view),
                            },
                            wgpu::BindGroupEntry {
                                binding: 2,
                                resource: wgpu::BindingResource::Sampler(&self.cache.sampler),
                            },
                            wgpu::BindGroupEntry {
                                binding: 3,
                                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                    buffer: pb_buf,
                                    offset: 0,
                                    size: wgpu::BufferSize::new(
                                        size_of::<ProgressiveBlurUniform>() as u64,
                                    ),
                                }),
                            },
                            wgpu::BindGroupEntry {
                                binding: 4,
                                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                    buffer: lvl_buf,
                                    offset: 0,
                                    size: wgpu::BufferSize::new(
                                        size_of::<crate::pyramid::Level>() as u64,
                                    ),
                                }),
                            },
                            wgpu::BindGroupEntry {
                                binding: 5,
                                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                    buffer: slot_buf,
                                    offset: 0,
                                    size: wgpu::BufferSize::new(size_of::<SlotFrameUniform>() as u64),
                                }),
                            },
                        ],
                    });
                    if let Some(i) = existing_idx {
                        self.pb_binds[i] = (bd_key.clone(), bind_gen, bind);
                    } else {
                        self.pb_binds.push((bd_key.clone(), bind_gen, bind));
                    }
                }
                let Some((_, _, bind)) = self.pb_binds.iter().find(|(k, _, _)| *k == bd_key) else {
                    return;
                };
                let lvl_off = if needs_pyramid { lvl_offset } else { 0 };
                rpass.set_scissor_rect(x0, y0, x1 - x0, y1 - y0);
                rpass.set_pipeline(pipeline);
                rpass.set_bind_group(
                    0,
                    bind,
                    &[
                        (slot as u64 * SLOT) as u32,
                        lvl_off,
                        (frame_slot as u64 * SLOT) as u32,
                    ],
                );
                rpass.draw(0..4, 0..1);
            }
            PreparedKind::ConicWheel { slot, frame_slot } => {
                if slot >= self.cw_cap || frame_slot >= self.slot_cap {
                    return;
                }
                let Some(pipeline) = self.cw_pipelines.get(&site.format) else {
                    return;
                };
                let Some(cw_bind) = &self.cw_bind else {
                    return;
                };
                rpass.set_scissor_rect(x0, y0, x1 - x0, y1 - y0);
                rpass.set_pipeline(pipeline);
                rpass.set_bind_group(
                    0,
                    cw_bind,
                    &[
                        (frame_slot as u64 * SLOT) as u32,
                        (slot as u64 * SLOT) as u32,
                    ],
                );
                rpass.draw(0..4, 0..1);
            }
            PreparedKind::SquircleIcon {
                slot,
                frame_slot,
                icon_id,
                icon_gen,
            } => {
                if slot >= self.si_cap || frame_slot >= self.slot_cap {
                    return;
                }
                let Some(pipeline) = self.si_pipelines.get(&site.format) else {
                    return;
                };
                let (Some(si_buf), Some(slot_buf)) = (&self.si_uniforms, &self.slot_uniforms)
                else {
                    return;
                };
                let needs_rebuild = self
                    .si_binds
                    .get(&icon_id)
                    .is_none_or(|&(bgen, igen, _)| bgen != bind_gen || igen != icon_gen);
                if needs_rebuild {
                    let view = self
                        .icon_views
                        .get(&icon_id)
                        .unwrap_or(&self.cache.dummy_srgb_tex);
                    let layout = self.cache.si.ensure_bind_layout(device);
                    let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("squircle icon"),
                        layout: &layout,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: wgpu::BindingResource::TextureView(view),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: wgpu::BindingResource::Sampler(&self.cache.icon_sampler),
                            },
                            wgpu::BindGroupEntry {
                                binding: 2,
                                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                    buffer: slot_buf,
                                    offset: 0,
                                    size: wgpu::BufferSize::new(size_of::<SlotFrameUniform>() as u64),
                                }),
                            },
                            wgpu::BindGroupEntry {
                                binding: 3,
                                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                    buffer: si_buf,
                                    offset: 0,
                                    size: wgpu::BufferSize::new(
                                        size_of::<SquircleIconUniform>() as u64,
                                    ),
                                }),
                            },
                        ],
                    });
                    self.si_binds.insert(icon_id, (bind_gen, icon_gen, bind));
                }
                let Some((_, _, bind)) = self.si_binds.get(&icon_id) else {
                    return;
                };
                rpass.set_scissor_rect(x0, y0, x1 - x0, y1 - y0);
                rpass.set_pipeline(pipeline);
                rpass.set_bind_group(
                    0,
                    bind,
                    &[
                        (frame_slot as u64 * SLOT) as u32,
                        (slot as u64 * SLOT) as u32,
                    ],
                );
                rpass.draw(0..4, 0..1);
            }
            PreparedKind::AnalyticDot { slot, frame_slot } => {
                if slot >= self.ad_cap || frame_slot >= self.slot_cap {
                    return;
                }
                let Some(pipeline) = self.ad_pipelines.get(&site.format) else {
                    return;
                };
                let Some(ad_bind) = &self.ad_bind else {
                    return;
                };
                rpass.set_scissor_rect(x0, y0, x1 - x0, y1 - y0);
                rpass.set_pipeline(pipeline);
                rpass.set_bind_group(
                    0,
                    ad_bind,
                    &[
                        (frame_slot as u64 * SLOT) as u32,
                        (slot as u64 * SLOT) as u32,
                    ],
                );
                rpass.draw(0..4, 0..1);
            }
        }
    }
}

// ============================================================================
// Public `OpticalCompositor` Implementing `rune::compose::Compositor<S>`
// ============================================================================

/// Compositor rendering macOS 27 optical `El::effect` slots (`LiquidGlass`, `ProgressiveBlur`,
/// `VibrantBlend`, `ConicWheel`) atop any Rune window or overlay.
pub struct OpticalCompositor {
    device_key: Option<DeviceKey>,
    device_id: Option<DeviceId>,
    pass: Option<OpticalPass>,
}

impl Default for OpticalCompositor {
    fn default() -> Self {
        Self::new()
    }
}

impl OpticalCompositor {
    /// Creates a new `OpticalCompositor` ready to attach via `App::compositor`.
    pub fn new() -> Self {
        Self {
            device_key: None,
            device_id: None,
            pass: None,
        }
    }
}

impl<S: 'static> Compositor<S> for OpticalCompositor {
    fn draws_own(&self) -> bool {
        false
    }

    fn partial_frames(&self) -> bool {
        true
    }

    fn render(&mut self, f: &mut Frame<'_, S>) {
        let has_optical = f
            .rt
            .effect_slots()
            .any(|slot| is_optical_effect_mark(slot.mark));
        if !has_optical {
            if let Some(pass) = &mut self.pass {
                pass.clear_frame_refs();
            }
            f.effects_unchanged();
            f.draw_ui();
            return;
        }

        if self.device_key != Some(f.device_key()) || self.pass.is_none() {
            let cache = shared_cache_for_compositor(f.device);
            self.device_key = Some(f.device_key());
            self.device_id = DeviceId::of(f.device);
            self.pass = Some(OpticalPass::new(f.device, cache));
        }
        let Some(pass) = &mut self.pass else {
            f.draw_ui();
            return;
        };

        let clear = f.rt.clear_color();
        f.ui.set_fade_stops(f.rt.fade_stops());
        f.ui.prepare(
            f.device,
            f.queue,
            &mut f.rt.text.atlas,
            &f.rt.instances,
            f.size,
        );
        let sites = f.ui.effect_sites();
        let icons_changed = pass.prepare_sites(f.device, f.queue, &sites, f.size);
        if !icons_changed {
            f.effects_unchanged();
        }
        let device = f.device;
        f.ui.draw_with_backdrop(f.encoder, f.target, clear, &mut |phase, site| {
            pass.handle_phase(device, phase, site);
        });
        pass.end_frame();
    }

    fn release_gpu(&mut self) {
        self.pass = None;
        self.device_key = None;
        if let Some(id) = self.device_id.take() {
            evict_device_cache_by_id(id);
        }
    }
}

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, Weak};

use rune::wgpu;

use super::descriptors::make_pipeline;
use super::program_cache::{ProgramKind, SharedProgramCache};
use crate::dxbc::{self, DeviceId, Shaders};
use crate::mip_icon::{MipmapIconHandle, MipmapIconState};
use crate::pyramid::{LAYER_FORMAT, WarmedPyramid};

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

pub(super) fn evict_device_cache_by_id(id: DeviceId) {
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
    wgpu::wgsl::register_runtime_hooks();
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

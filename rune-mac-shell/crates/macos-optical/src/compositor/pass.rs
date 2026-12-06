use std::collections::{HashMap, HashSet};
use std::mem::size_of;
use std::sync::Arc;

use rune::render::{EffectPhase, EffectSite};
use rune::wgpu;

use super::descriptors::{INITIAL_CAPACITY, SLOT, make_uniform_buffer};
use super::device_cache::SharedOpticalCache;
use crate::pyramid::{LAYER_FORMAT, PyramidPass};

#[derive(Clone, Copy)]
pub(super) enum PreparedKind {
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
    pub(super) cache: Arc<SharedOpticalCache>,
    pub(super) dummy_tex: wgpu::TextureView,
    pub(super) dummy_level: wgpu::Buffer,
    pub(super) pyramid: Option<PyramidPass>,

    pub(super) slot_uniforms: Option<wgpu::Buffer>,
    pub(super) slot_cap: usize,

    pub(super) lg_pipelines: HashMap<wgpu::TextureFormat, wgpu::RenderPipeline>,
    pub(super) lg_uniforms: Option<wgpu::Buffer>,
    pub(super) lg_cap: usize,
    pub(super) lg_binds: Vec<(Option<wgpu::TextureView>, u64, wgpu::BindGroup)>,

    pub(super) pb_pipelines: HashMap<wgpu::TextureFormat, wgpu::RenderPipeline>,
    pub(super) pb_uniforms: Option<wgpu::Buffer>,
    pub(super) pb_cap: usize,
    pub(super) pb_binds: Vec<(Option<wgpu::TextureView>, u64, wgpu::BindGroup)>,

    pub(super) cw_pipelines: HashMap<wgpu::TextureFormat, wgpu::RenderPipeline>,
    pub(super) cw_uniforms: Option<wgpu::Buffer>,
    pub(super) cw_cap: usize,
    pub(super) cw_bind: Option<wgpu::BindGroup>,

    pub(super) si_pipelines: HashMap<wgpu::TextureFormat, wgpu::RenderPipeline>,
    pub(super) si_uniforms: Option<wgpu::Buffer>,
    pub(super) si_cap: usize,
    pub(super) si_binds: HashMap<u64, (u64, u64, wgpu::BindGroup)>,

    pub(super) ad_pipelines: HashMap<wgpu::TextureFormat, wgpu::RenderPipeline>,
    pub(super) ad_uniforms: Option<wgpu::Buffer>,
    pub(super) ad_cap: usize,
    pub(super) ad_bind: Option<wgpu::BindGroup>,

    pub(super) uniform_gen: u64,
    pub(super) records: HashMap<u32, PreparedKind>,
    pub(super) seen_backdrops: Vec<wgpu::TextureView>,
    pub(super) icon_views: HashMap<u64, wgpu::TextureView>,
    pub(super) seen_icons: HashSet<u64>,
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

    pub(super) fn ensure_buf(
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

    pub(super) fn upload_slots<T: bytemuck::Pod>(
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
}

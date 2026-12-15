use std::collections::HashSet;
use std::mem::size_of;

use rune::render::EffectSite;
use rune::wgpu;

use super::descriptors::{LG_SLOT, SLOT};
use super::pass::{OpticalPass, PreparedKind};
use crate::pyramid::{
    PyramidPass, pyramid_request_for_liquid_glass, pyramid_request_for_progressive_blur,
};
use crate::spec::{
    AnalyticDotUniform, ConicWheelUniform, LiquidGlassSpec, LiquidGlassUniform, MARK_ANALYTIC_DOT,
    MARK_CONIC_WHEEL, MARK_LIQUID_GLASS, MARK_PROGRESSIVE_BLUR, MARK_SQUIRCLE_ICON,
    MARK_VIBRANT_BLEND, ProgressiveBlurSpec, ProgressiveBlurUniform, SlotFrameUniform,
    SquircleIconUniform, is_optical_effect_mark, lookup_analytic_dot, lookup_conic_wheel,
    lookup_liquid_glass, lookup_progressive_blur, lookup_squircle_icon,
};

enum PreResolvedSpec {
    Unchecked,
    Missing,
    LiquidGlass(Box<LiquidGlassSpec>),
    ProgressiveBlur(Box<ProgressiveBlurSpec>),
}

#[derive(Default)]
struct PreparedBatch {
    frame_uniforms: Vec<SlotFrameUniform>,
    lg_uniforms: Vec<LiquidGlassUniform>,
    pb_uniforms: Vec<ProgressiveBlurUniform>,
    cw_uniforms: Vec<ConicWheelUniform>,
    si_uniforms: Vec<SquircleIconUniform>,
    ad_uniforms: Vec<AnalyticDotUniform>,
    lg_formats: HashSet<wgpu::TextureFormat>,
    pb_formats: HashSet<wgpu::TextureFormat>,
    cw_formats: HashSet<wgpu::TextureFormat>,
    si_formats: HashSet<wgpu::TextureFormat>,
    ad_formats: HashSet<wgpu::TextureFormat>,
    icons_changed: bool,
}

impl OpticalPass {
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

        let resolved_specs = self.prepare_pyramids(device, queue, sites, frame_size);

        let mut batch = PreparedBatch::default();
        for (site, pre_spec) in sites.iter().zip(resolved_specs) {
            self.prepare_site(device, queue, site, pre_spec, frame_size, &mut batch);
        }

        if self.records.is_empty() {
            return false;
        }

        self.ensure_pipelines(device, &batch);
        let (slot_rebuilt, cw_rebuilt, ad_rebuilt) = self.ensure_uniform_buffers(device, &batch);
        self.rebuild_simple_bind_groups(device, slot_rebuilt, cw_rebuilt, ad_rebuilt);
        self.upload_batch(queue, &batch);
        batch.icons_changed
    }

    fn prepare_pyramids(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        sites: &[EffectSite<'_>],
        frame_size: (u32, u32),
    ) -> Vec<PreResolvedSpec> {
        let mut pyr_requests: Vec<(u32, [f32; 4], f32, bool)> = Vec::new();
        let mut resolved = Vec::with_capacity(sites.len());
        for site in sites {
            if !is_optical_effect_mark(site.mark) {
                resolved.push(PreResolvedSpec::Unchecked);
                continue;
            }
            if site.opacity <= 1e-4
                || site.instance.rect[2] <= 0.5
                || site.instance.rect[3] <= 0.5
            {
                resolved.push(PreResolvedSpec::Missing);
                continue;
            }
            let handle = site.data[0].to_bits();
            match site.mark {
                MARK_LIQUID_GLASS => {
                    if let Some(spec) = lookup_liquid_glass(handle) {
                        if let Some((rect, sigma, down_only)) = pyramid_request_for_liquid_glass(
                            &spec,
                            site.instance.rect,
                            site.scale,
                        ) {
                            pyr_requests.push((site.index, rect, sigma, down_only));
                        }
                        resolved.push(PreResolvedSpec::LiquidGlass(Box::new(spec)));
                    } else {
                        resolved.push(PreResolvedSpec::Missing);
                    }
                }
                MARK_PROGRESSIVE_BLUR | MARK_VIBRANT_BLEND => {
                    if let Some(spec) = lookup_progressive_blur(handle) {
                        if site.mark == MARK_PROGRESSIVE_BLUR
                            && let Some((rect, sigma, down_only)) =
                                pyramid_request_for_progressive_blur(
                                    &spec,
                                    site.instance.rect,
                                    site.scale,
                                )
                        {
                            pyr_requests.push((site.index, rect, sigma, down_only));
                        }
                        resolved.push(PreResolvedSpec::ProgressiveBlur(Box::new(spec)));
                    } else {
                        resolved.push(PreResolvedSpec::Missing);
                    }
                }
                _ => resolved.push(PreResolvedSpec::Unchecked),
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
        resolved
    }

    fn prepare_site(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        site: &EffectSite<'_>,
        pre_spec: PreResolvedSpec,
        frame_size: (u32, u32),
        batch: &mut PreparedBatch,
    ) {
        if !is_optical_effect_mark(site.mark)
            || matches!(pre_spec, PreResolvedSpec::Missing)
            || site.opacity <= 1e-4
            || site.instance.rect[2] <= 0.5
            || site.instance.rect[3] <= 0.5
        {
            return;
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

        match (site.mark, pre_spec) {
            (MARK_LIQUID_GLASS, PreResolvedSpec::LiquidGlass(spec)) => {
                self.prepare_liquid_glass(site, *spec, slot_u, presence, scale, frame_size, batch);
            }
            (MARK_LIQUID_GLASS, _) => {
                if let Some(spec) = lookup_liquid_glass(handle) {
                    self.prepare_liquid_glass(
                        site, spec, slot_u, presence, scale, frame_size, batch,
                    );
                }
            }
            (
                MARK_PROGRESSIVE_BLUR | MARK_VIBRANT_BLEND,
                PreResolvedSpec::ProgressiveBlur(spec),
            ) => {
                self.prepare_progressive_blur(
                    site, *spec, slot_u, presence, scale, frame_size, batch,
                );
            }
            (MARK_PROGRESSIVE_BLUR | MARK_VIBRANT_BLEND, _) => {
                if let Some(spec) = lookup_progressive_blur(handle) {
                    self.prepare_progressive_blur(
                        site, spec, slot_u, presence, scale, frame_size, batch,
                    );
                }
            }
            (MARK_CONIC_WHEEL, _) => {
                self.prepare_conic_wheel(site, handle, slot_u, presence, scale, batch);
            }
            (MARK_SQUIRCLE_ICON, _) => {
                self.prepare_squircle_icon(
                    device, queue, site, handle, slot_u, presence, scale, batch,
                );
            }
            (MARK_ANALYTIC_DOT, _) => {
                self.prepare_analytic_dot(site, handle, slot_u, presence, scale, batch);
            }
            _ => {}
        }
    }

    fn prepare_liquid_glass(
        &mut self,
        site: &EffectSite<'_>,
        spec: LiquidGlassSpec,
        slot_u: SlotFrameUniform,
        presence: f32,
        scale: f32,
        frame_size: (u32, u32),
        batch: &mut PreparedBatch,
    ) {
        let (vw, vh) = frame_size;
        let vw_f = vw.max(1) as f32;
        let vh_f = vh.max(1) as f32;
        batch.lg_formats.insert(site.format);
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
        let slot = batch.lg_uniforms.len();
        batch.lg_uniforms.push(u);
        let frame_slot = batch.frame_uniforms.len();
        batch.frame_uniforms.push(slot_u);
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

    fn prepare_progressive_blur(
        &mut self,
        site: &EffectSite<'_>,
        spec: ProgressiveBlurSpec,
        slot_u: SlotFrameUniform,
        presence: f32,
        scale: f32,
        frame_size: (u32, u32),
        batch: &mut PreparedBatch,
    ) {
        let (vw, vh) = frame_size;
        let vw_f = vw.max(1) as f32;
        let vh_f = vh.max(1) as f32;
        batch.pb_formats.insert(site.format);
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
        let slot = batch.pb_uniforms.len();
        batch.pb_uniforms.push(u);
        let frame_slot = batch.frame_uniforms.len();
        batch.frame_uniforms.push(slot_u);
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

    fn prepare_conic_wheel(
        &mut self,
        site: &EffectSite<'_>,
        handle: u32,
        slot_u: SlotFrameUniform,
        presence: f32,
        scale: f32,
        batch: &mut PreparedBatch,
    ) {
        let Some(spec) = lookup_conic_wheel(handle) else {
            return;
        };
        batch.cw_formats.insert(site.format);
        let u = ConicWheelUniform {
            params: [
                spec.inner_border_alpha.clamp(0.0, 1.0),
                spec.angle_offset_rad,
                scale,
                presence,
            ],
            style: [if site.srgb_blend { 1.0 } else { 0.0 }, 0.0, 0.0, 0.0],
        };
        let slot = batch.cw_uniforms.len();
        batch.cw_uniforms.push(u);
        let frame_slot = batch.frame_uniforms.len();
        batch.frame_uniforms.push(slot_u);
        self.records
            .insert(site.index, PreparedKind::ConicWheel { slot, frame_slot });
    }

    fn prepare_squircle_icon(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        site: &EffectSite<'_>,
        handle: u32,
        slot_u: SlotFrameUniform,
        presence: f32,
        scale: f32,
        batch: &mut PreparedBatch,
    ) {
        let Some(spec) = lookup_squircle_icon(handle) else {
            return;
        };
        batch.si_formats.insert(site.format);
        let icon_id = spec.icon.id();
        let (view, icon_gen) = self.cache.ensure_icon_view(device, queue, &spec.icon);
        if self
            .si_binds
            .get(&icon_id)
            .is_some_and(|&(_, igen, _)| igen != icon_gen)
        {
            batch.icons_changed = true;
        }
        self.seen_icons.insert(icon_id);
        self.icon_views.entry(icon_id).or_insert(view);
        let u = spec.to_uniform(scale, presence, site.srgb_blend);
        let slot = batch.si_uniforms.len();
        batch.si_uniforms.push(u);
        let frame_slot = batch.frame_uniforms.len();
        batch.frame_uniforms.push(slot_u);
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

    fn prepare_analytic_dot(
        &mut self,
        site: &EffectSite<'_>,
        handle: u32,
        slot_u: SlotFrameUniform,
        presence: f32,
        scale: f32,
        batch: &mut PreparedBatch,
    ) {
        let Some(spec) = lookup_analytic_dot(handle) else {
            return;
        };
        batch.ad_formats.insert(site.format);
        let u = spec.to_uniform(scale, presence, site.srgb_blend);
        let slot = batch.ad_uniforms.len();
        batch.ad_uniforms.push(u);
        let frame_slot = batch.frame_uniforms.len();
        batch.frame_uniforms.push(slot_u);
        self.records
            .insert(site.index, PreparedKind::AnalyticDot { slot, frame_slot });
    }

    fn ensure_pipelines(&mut self, device: &wgpu::Device, batch: &PreparedBatch) {
        for &fmt in &batch.lg_formats {
            self.lg_pipelines
                .entry(fmt)
                .or_insert_with(|| self.cache.lg.pipeline(device, fmt).1);
        }
        for &fmt in &batch.pb_formats {
            self.pb_pipelines
                .entry(fmt)
                .or_insert_with(|| self.cache.pb.pipeline(device, fmt).1);
        }
        for &fmt in &batch.cw_formats {
            self.cw_pipelines
                .entry(fmt)
                .or_insert_with(|| self.cache.cw.pipeline(device, fmt).1);
        }
        for &fmt in &batch.si_formats {
            self.si_pipelines
                .entry(fmt)
                .or_insert_with(|| self.cache.si.pipeline(device, fmt).1);
        }
        for &fmt in &batch.ad_formats {
            self.ad_pipelines
                .entry(fmt)
                .or_insert_with(|| self.cache.ad.pipeline(device, fmt).1);
        }
    }

    fn ensure_uniform_buffers(
        &mut self,
        device: &wgpu::Device,
        batch: &PreparedBatch,
    ) -> (bool, bool, bool) {
        let slot_rebuilt = Self::ensure_buf(
            device,
            &mut self.slot_uniforms,
            &mut self.slot_cap,
            batch.frame_uniforms.len(),
            SLOT,
            "optical slot frame uniforms",
            &mut self.uniform_gen,
        );
        let lg_rebuilt = Self::ensure_buf(
            device,
            &mut self.lg_uniforms,
            &mut self.lg_cap,
            batch.lg_uniforms.len(),
            LG_SLOT,
            "liquid glass uniforms",
            &mut self.uniform_gen,
        );
        let pb_rebuilt = Self::ensure_buf(
            device,
            &mut self.pb_uniforms,
            &mut self.pb_cap,
            batch.pb_uniforms.len(),
            SLOT,
            "progressive blur uniforms",
            &mut self.uniform_gen,
        );
        let cw_rebuilt = Self::ensure_buf(
            device,
            &mut self.cw_uniforms,
            &mut self.cw_cap,
            batch.cw_uniforms.len(),
            SLOT,
            "conic wheel uniforms",
            &mut self.uniform_gen,
        );
        let si_rebuilt = Self::ensure_buf(
            device,
            &mut self.si_uniforms,
            &mut self.si_cap,
            batch.si_uniforms.len(),
            SLOT,
            "squircle icon uniforms",
            &mut self.uniform_gen,
        );
        let ad_rebuilt = Self::ensure_buf(
            device,
            &mut self.ad_uniforms,
            &mut self.ad_cap,
            batch.ad_uniforms.len(),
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
        (slot_rebuilt, cw_rebuilt, ad_rebuilt)
    }

    fn rebuild_simple_bind_groups(
        &mut self,
        device: &wgpu::Device,
        slot_rebuilt: bool,
        cw_rebuilt: bool,
        ad_rebuilt: bool,
    ) {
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
    }

    fn upload_batch(&self, queue: &wgpu::Queue, batch: &PreparedBatch) {
        Self::upload_slots(
            queue,
            self.slot_uniforms.as_ref(),
            self.slot_cap,
            SLOT,
            &batch.frame_uniforms,
        );
        Self::upload_slots(
            queue,
            self.lg_uniforms.as_ref(),
            self.lg_cap,
            LG_SLOT,
            &batch.lg_uniforms,
        );
        Self::upload_slots(
            queue,
            self.pb_uniforms.as_ref(),
            self.pb_cap,
            SLOT,
            &batch.pb_uniforms,
        );
        Self::upload_slots(
            queue,
            self.cw_uniforms.as_ref(),
            self.cw_cap,
            SLOT,
            &batch.cw_uniforms,
        );
        Self::upload_slots(
            queue,
            self.si_uniforms.as_ref(),
            self.si_cap,
            SLOT,
            &batch.si_uniforms,
        );
        Self::upload_slots(
            queue,
            self.ad_uniforms.as_ref(),
            self.ad_cap,
            SLOT,
            &batch.ad_uniforms,
        );
    }
}

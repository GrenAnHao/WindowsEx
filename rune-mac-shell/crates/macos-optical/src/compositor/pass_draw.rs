use std::mem::size_of;

use rune::render::EffectSite;
use rune::wgpu;

use super::descriptors::{LG_SLOT, SLOT};
use super::pass::{OpticalPass, PreparedKind};
use crate::pyramid::PyramidPass;
use crate::spec::{
    LiquidGlassUniform, ProgressiveBlurUniform, SlotFrameUniform, SquircleIconUniform,
};

fn compute_site_scissor(site: &EffectSite<'_>, rec: PreparedKind) -> Option<[u32; 4]> {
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
    (x1 > x0 && y1 > y0).then_some([x0, y0, x1 - x0, y1 - y0])
}

impl OpticalPass {
    pub(super) fn draw_site(
        &mut self,
        device: &wgpu::Device,
        rpass: &mut wgpu::RenderPass<'_>,
        site: &EffectSite<'_>,
        rec: PreparedKind,
    ) {
        let Some(scissor) = compute_site_scissor(site, rec) else {
            return;
        };
        let pyr_gen = self.pyramid.as_ref().map_or(0, PyramidPass::generation);
        let bind_gen = self.uniform_gen ^ pyr_gen.rotate_left(17);

        match rec {
            PreparedKind::LiquidGlass {
                slot,
                frame_slot,
                needs_backdrop,
                ..
            } => self.draw_liquid_glass(
                device,
                rpass,
                site,
                scissor,
                bind_gen,
                slot,
                frame_slot,
                needs_backdrop,
            ),
            PreparedKind::ProgressiveBlur {
                slot,
                frame_slot,
                needs_backdrop,
                needs_pyramid,
                lvl_offset,
            } => self.draw_progressive_blur(
                device,
                rpass,
                site,
                scissor,
                bind_gen,
                slot,
                frame_slot,
                needs_backdrop,
                needs_pyramid,
                lvl_offset,
            ),
            PreparedKind::ConicWheel { slot, frame_slot } => {
                self.draw_conic_wheel(rpass, site, scissor, slot, frame_slot);
            }
            PreparedKind::SquircleIcon {
                slot,
                frame_slot,
                icon_id,
                icon_gen,
            } => self.draw_squircle_icon(
                device, rpass, site, scissor, bind_gen, slot, frame_slot, icon_id, icon_gen,
            ),
            PreparedKind::AnalyticDot { slot, frame_slot } => {
                self.draw_analytic_dot(rpass, site, scissor, slot, frame_slot);
            }
        }
    }

    fn draw_liquid_glass(
        &mut self,
        device: &wgpu::Device,
        rpass: &mut wgpu::RenderPass<'_>,
        site: &EffectSite<'_>,
        scissor: [u32; 4],
        bind_gen: u64,
        slot: usize,
        frame_slot: usize,
        needs_backdrop: bool,
    ) {
        if slot >= self.lg_cap || frame_slot >= self.slot_cap {
            return;
        }
        let Some(pipeline) = self.lg_pipelines.get(&site.format) else {
            return;
        };
        let (Some(lg_buf), Some(slot_buf)) = (&self.lg_uniforms, &self.slot_uniforms) else {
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
        rpass.set_scissor_rect(scissor[0], scissor[1], scissor[2], scissor[3]);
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

    fn draw_progressive_blur(
        &mut self,
        device: &wgpu::Device,
        rpass: &mut wgpu::RenderPass<'_>,
        site: &EffectSite<'_>,
        scissor: [u32; 4],
        bind_gen: u64,
        slot: usize,
        frame_slot: usize,
        needs_backdrop: bool,
        needs_pyramid: bool,
        lvl_offset: u32,
    ) {
        if slot >= self.pb_cap || frame_slot >= self.slot_cap {
            return;
        }
        let Some(pipeline) = self.pb_pipelines.get(&site.format) else {
            return;
        };
        let (Some(pb_buf), Some(slot_buf)) = (&self.pb_uniforms, &self.slot_uniforms) else {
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
                            size: wgpu::BufferSize::new(size_of::<ProgressiveBlurUniform>() as u64),
                        }),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: lvl_buf,
                            offset: 0,
                            size: wgpu::BufferSize::new(size_of::<crate::pyramid::Level>() as u64),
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
        rpass.set_scissor_rect(scissor[0], scissor[1], scissor[2], scissor[3]);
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

    fn draw_conic_wheel(
        &self,
        rpass: &mut wgpu::RenderPass<'_>,
        site: &EffectSite<'_>,
        scissor: [u32; 4],
        slot: usize,
        frame_slot: usize,
    ) {
        if slot >= self.cw_cap || frame_slot >= self.slot_cap {
            return;
        }
        let Some(pipeline) = self.cw_pipelines.get(&site.format) else {
            return;
        };
        let Some(cw_bind) = &self.cw_bind else {
            return;
        };
        rpass.set_scissor_rect(scissor[0], scissor[1], scissor[2], scissor[3]);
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

    fn draw_squircle_icon(
        &mut self,
        device: &wgpu::Device,
        rpass: &mut wgpu::RenderPass<'_>,
        site: &EffectSite<'_>,
        scissor: [u32; 4],
        bind_gen: u64,
        slot: usize,
        frame_slot: usize,
        icon_id: u64,
        icon_gen: u64,
    ) {
        if slot >= self.si_cap || frame_slot >= self.slot_cap {
            return;
        }
        let Some(pipeline) = self.si_pipelines.get(&site.format) else {
            return;
        };
        let (Some(si_buf), Some(slot_buf)) = (&self.si_uniforms, &self.slot_uniforms) else {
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
                            size: wgpu::BufferSize::new(size_of::<SquircleIconUniform>() as u64),
                        }),
                    },
                ],
            });
            self.si_binds.insert(icon_id, (bind_gen, icon_gen, bind));
        }
        let Some((_, _, bind)) = self.si_binds.get(&icon_id) else {
            return;
        };
        rpass.set_scissor_rect(scissor[0], scissor[1], scissor[2], scissor[3]);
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

    fn draw_analytic_dot(
        &self,
        rpass: &mut wgpu::RenderPass<'_>,
        site: &EffectSite<'_>,
        scissor: [u32; 4],
        slot: usize,
        frame_slot: usize,
    ) {
        if slot >= self.ad_cap || frame_slot >= self.slot_cap {
            return;
        }
        let Some(pipeline) = self.ad_pipelines.get(&site.format) else {
            return;
        };
        let Some(ad_bind) = &self.ad_bind else {
            return;
        };
        rpass.set_scissor_rect(scissor[0], scissor[1], scissor[2], scissor[3]);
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

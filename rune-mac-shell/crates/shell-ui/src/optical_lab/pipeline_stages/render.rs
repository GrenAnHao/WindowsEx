use std::sync::Mutex;

use rune::Pixels;

use super::super::math::eval_snell_shift_px;
use super::super::spec::{
    LabBackdropKind, LabSpecimenKind, OpticalTuning, PopoverArrowAlign, PopoverArrowSide,
    ShaderDebugView, SurfaceProfile, optical_to_uniforms,
};
use super::backdrop::{build_pass1_backdrop_rgba, clear_cpu_backdrop_caches, sd_pill_cpu};
use super::geometry::resolve_specimen_geometry;
use super::gpu_targets::{
    BlurUniforms, LoupeUniforms, OpticalGpuContext, StageAuxUniforms, StageGpuTargets,
    clear_texture_pass, finish_readback, run_fullscreen_pass, window_bg_clear_color,
};
use super::{LAB_LOUPE_CROP_PX, LAB_LOUPE_PX, LAB_STAGE_DIP, LabRenderOutput, LabRenderRequest, SpecimenGeometryDip};

static OPTICAL_GPU: Mutex<Option<OpticalGpuContext>> = Mutex::new(None);
static LAST_RENDER_CACHE: Mutex<Option<(LabRenderRequest, LabRenderOutput)>> = Mutex::new(None);
static PURE_BACKDROP_CACHE: Mutex<Vec<((LabBackdropKind, bool), Pixels)>> = Mutex::new(Vec::new());

impl OpticalGpuContext {
    fn render_request(
        &mut self,
        req: &LabRenderRequest,
        backdrop_rgba: &[u8],
    ) -> Result<LabRenderOutput, String> {
        let s = req.scale.max(1);
        let sf = s as f32;
        let sw = LAB_STAGE_DIP * s;
        let sh = LAB_STAGE_DIP * s;

        if self
            .targets
            .as_ref()
            .is_none_or(|t| t.sw != sw || t.sh != sh)
        {
            self.targets = Some(StageGpuTargets::new(self, sw, sh));
        }
        let targets = self.targets.as_ref().expect("stage GPU targets initialized");

        self.queue.write_texture(
            targets.scene_upload_tex.as_image_copy(),
            backdrop_rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(sw * 4),
                rows_per_image: Some(sh),
            },
            wgpu::Extent3d {
                width: sw,
                height: sh,
                depth_or_array_layers: 1,
            },
        );

        let geom = resolve_specimen_geometry(req);
        let uniforms = optical_to_uniforms(
            req.optical,
            [geom.lens_center[0] * sf, geom.lens_center[1] * sf],
            [geom.lens_half[0] * sf, geom.lens_half[1] * sf],
            [sw as f32, sh as f32],
            geom.corner_radius * sf,
            req.debug_view,
            geom.arrow_side,
            geom.arrow_offset_dip * sf,
            sf,
        );
        let aux = build_stage_aux_uniforms(req, &geom, sf);

        self.queue
            .write_buffer(&targets.glass_ubuf, 0, bytemuck::bytes_of(&uniforms));
        self.queue
            .write_buffer(&targets.aux_ubuf, 0, bytemuck::bytes_of(&aux));

        let bg_clear = window_bg_clear_color(req.dark_mode);
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("optical-lab-encoder"),
            });

        // Pass 1A: Explicitly clear `scene_backdrop_tex` with `LoadOp::Clear(window_bg_color)`
        // and capture the fresh scene pixels cleanly on Frame 0 (zero stale previous-page pixels).
        run_fullscreen_pass(
            &mut encoder,
            &targets.scene_backdrop_view,
            &self.blit_pipeline,
            &targets.bg_blit,
            bg_clear,
        );

        // Pass 1B: Genuine Multi-Level Dual-Kawase Pyramid + Separable Gaussian Blur executed in
        // the exact same CommandEncoder BEFORE Pass 2 (Frame-0 full-radius blur, zero 4px/20-tap cap).
        let glass_bg = encode_blur_pyramid_pass(self, &mut encoder, targets, req, sf, bg_clear);

        // Pass 2: Liquid Glass Composite + Shader Debug Views
        run_fullscreen_pass(
            &mut encoder,
            &targets.final_view,
            &self.glass_pipeline,
            glass_bg,
            bg_clear,
        );

        // Pass 3: True `FilterMode::Nearest` 4x Texel Loupe (`90x90 px` -> `360x360 px`)
        let focus_dip = resolve_loupe_focus_dip(req, &geom);
        let crop_px = LAB_LOUPE_CROP_PX as f32;
        let focus_px = [
            (focus_dip[0] * sf).clamp(crop_px * 0.5, sw as f32 - crop_px * 0.5),
            (focus_dip[1] * sf).clamp(crop_px * 0.5, sh as f32 - crop_px * 0.5),
        ];
        let loupe_u = LoupeUniforms {
            crop_min_uv: [
                (focus_px[0] - crop_px * 0.5) / sw as f32,
                (focus_px[1] - crop_px * 0.5) / sh as f32,
            ],
            crop_span_uv: [crop_px / sw as f32, crop_px / sh as f32],
            out_size_px: [LAB_LOUPE_PX as f32, LAB_LOUPE_PX as f32],
            src_crop_px: [crop_px, crop_px],
        };
        self.queue
            .write_buffer(&targets.loupe_ubuf, 0, bytemuck::bytes_of(&loupe_u));
        run_fullscreen_pass(
            &mut encoder,
            &targets.loupe_view,
            &self.loupe_pipeline,
            &targets.bg_loupe,
            bg_clear,
        );

        targets
            .stage_rb
            .copy_from_texture(&mut encoder, &targets.final_tex, sw, sh);
        targets.loupe_rb.copy_from_texture(
            &mut encoder,
            &targets.loupe_tex,
            LAB_LOUPE_PX,
            LAB_LOUPE_PX,
        );

        self.queue.submit([encoder.finish()]);
        let stage_rgba = finish_readback(&self.device, &targets.stage_rb, sw, sh)?;
        let loupe_rgba =
            finish_readback(&self.device, &targets.loupe_rb, LAB_LOUPE_PX, LAB_LOUPE_PX)?;

        let fx = (focus_px[0].floor() as u32).min(sw.saturating_sub(1));
        let fy = (focus_px[1].floor() as u32).min(sh.saturating_sub(1));
        let cidx = ((fy * sw + fx) * 4) as usize;
        let crosshair_rgb = [stage_rgba[cidx], stage_rgba[cidx + 1], stage_rgba[cidx + 2]];
        let crosshair_uv_shift_px = compute_crosshair_uv_shift_px(req, &geom, focus_dip);

        self.stage_pixels.replace(sw, sh, stage_rgba.clone());
        self.loupe_pixels
            .replace(LAB_LOUPE_PX, LAB_LOUPE_PX, loupe_rgba.clone());

        Ok(LabRenderOutput {
            stage_w: sw,
            stage_h: sh,
            loupe_w: LAB_LOUPE_PX,
            loupe_h: LAB_LOUPE_PX,
            stage_rgba,
            loupe_rgba,
            stage_pixels: self.stage_pixels.clone(),
            loupe_pixels: self.loupe_pixels.clone(),
            crosshair_rgb,
            crosshair_uv_shift_px,
            lens_center_dip: geom.lens_center,
        })
    }
}

fn build_stage_aux_uniforms(
    req: &LabRenderRequest,
    geom: &SpecimenGeometryDip,
    sf: f32,
) -> StageAuxUniforms {
    let rest_knob = geom
        .rest_knob
        .map_or([0.0; 4], |rk| [rk[0] * sf, rk[1] * sf, rk[2] * sf, rk[3] * sf]);
    let merge_orb = req
        .merge_orb_dip
        .map_or([0.0; 4], |o| [o[0] * sf, o[1] * sf, o[2] * sf, o[3] * sf]);
    let (tint_rgba, vibrancy_and_bezel) = match req.specimen {
        LabSpecimenKind::TextField | LabSpecimenKind::SearchField => {
            if req.dark_mode {
                (
                    [20.0 / 255.0, 22.0 / 255.0, 28.0 / 255.0, 1.0],
                    [1.0, 0.14, 0.07, 1.0],
                )
            } else {
                ([1.0, 1.0, 1.0, 1.0], [1.0, 0.14, 0.04, 0.0])
            }
        }
        LabSpecimenKind::Popover12Way => {
            if req.dark_mode {
                (
                    [30.0 / 255.0, 30.0 / 255.0, 36.0 / 255.0, 1.0],
                    [1.5, 0.32, 0.0, 0.0],
                )
            } else {
                (
                    [246.0 / 255.0, 246.0 / 255.0, 249.0 / 255.0, 1.0],
                    [1.0, 0.14, 0.0, 0.0],
                )
            }
        }
        _ => ([0.0; 4], [1.0, 0.0, 0.0, 0.0]),
    };
    StageAuxUniforms {
        flags: [
            if req.dark_mode { 1.0 } else { 0.0 },
            if req.reduce_transparency { 1.0 } else { 0.0 },
            req.active_presence.clamp(0.0, 1.0),
            sf,
        ],
        rest_knob,
        jelly_deform: req.jelly_deform,
        merge_orb,
        tint_rgba,
        vibrancy_and_bezel,
    }
}

fn encode_blur_pyramid_pass<'t>(
    ctx: &OpticalGpuContext,
    encoder: &mut wgpu::CommandEncoder,
    targets: &'t StageGpuTargets,
    req: &LabRenderRequest,
    sf: f32,
    bg_clear: wgpu::Color,
) -> &'t wgpu::BindGroup {
    let use_blur = !req.reduce_transparency
        && req.optical.frost_blur_dip >= 0.2
        && req.optical.frost_mix > 1e-4;
    if !use_blur {
        // Explicitly clear `blurred_backdrop_tex` even when blur is skipped so it never retains
        // stale textures from an earlier route or specimen.
        clear_texture_pass(encoder, &targets.mip_view[0], bg_clear);
        return &targets.bg_glass_sharp;
    }

    let sigma_px = (req.optical.frost_blur_dip * sf).clamp(0.25, 160.0);
    let depth: usize = if sigma_px <= 7.5 {
        0
    } else if sigma_px <= 15.0 {
        1
    } else if sigma_px <= 30.0 {
        2
    } else if sigma_px <= 60.0 {
        3
    } else {
        4
    };
    let scale_div = (1u32 << depth) as f32;
    let intrinsic_var = 0.35 * ((4_f32.powi(depth as i32) - 1.0) / 3.0);
    let rem_sigma = (sigma_px * sigma_px - intrinsic_var).max(0.25).sqrt();
    let local_sigma = (rem_sigma / scale_div).clamp(0.25, 8.0);
    let (mw, mh) = targets.mip_dims[depth];

    let h_u = BlurUniforms {
        texel_step: [1.0 / mw as f32, 0.0],
        sigma_px: local_sigma,
        _pad: 0.0,
    };
    let v_u = BlurUniforms {
        texel_step: [0.0, 1.0 / mh as f32],
        sigma_px: local_sigma,
        _pad: 0.0,
    };
    ctx.queue
        .write_buffer(&targets.blur_h_ubuf, 0, bytemuck::bytes_of(&h_u));
    ctx.queue
        .write_buffer(&targets.blur_v_ubuf, 0, bytemuck::bytes_of(&v_u));

    // 1. Dual-Kawase downsample chain (`scene_backdrop_tex` -> `mip[1]` -> ... -> `mip[depth]`)
    for k in 0..depth {
        run_fullscreen_pass(
            encoder,
            &targets.mip_view[k + 1],
            &ctx.kawase_down_pipeline,
            &targets.bg_down[k],
            bg_clear,
        );
    }
    // 2. Full 3-sigma separable Gaussian H + V passes at working pyramid level `depth`
    run_fullscreen_pass(
        encoder,
        &targets.mip_tmp_view[depth],
        &ctx.blur_pipeline,
        &targets.bg_blur_h[depth],
        bg_clear,
    );
    run_fullscreen_pass(
        encoder,
        &targets.mip_view[depth],
        &ctx.blur_pipeline,
        &targets.bg_blur_v[depth],
        bg_clear,
    );
    // 3. Dual-Kawase tent upsample chain back into `mip[0]` (`blurred_backdrop_tex`)
    for k in (0..depth).rev() {
        run_fullscreen_pass(
            encoder,
            &targets.mip_view[k],
            &ctx.kawase_up_pipeline,
            &targets.bg_up[k],
            bg_clear,
        );
    }
    &targets.bg_glass_blur
}

/// Default focus aims right onto the active refractive bezel meniscus (`u ≈ 0.20`) so RGB
/// dispersion, Lip S-bending, and live ΔUV (px) readout sit dead-center under the crosshair.
fn resolve_loupe_focus_dip(req: &LabRenderRequest, geom: &SpecimenGeometryDip) -> [f32; 2] {
    req.loupe_focus_dip.unwrap_or_else(|| match req.specimen {
        LabSpecimenKind::Popover12Way => {
            // Focus right on the unified Popover arrow neck slope (`u ≈ 0.22`)!
            match req.popover_side {
                PopoverArrowSide::Top => [
                    geom.lens_center[0] + geom.arrow_offset_dip,
                    geom.lens_center[1] - geom.lens_half[1] + 2.0,
                ],
                PopoverArrowSide::Bottom => [
                    geom.lens_center[0] + geom.arrow_offset_dip,
                    geom.lens_center[1] + geom.lens_half[1] - 2.0,
                ],
                PopoverArrowSide::Left => [
                    geom.lens_center[0] - geom.lens_half[0] + 2.0,
                    geom.lens_center[1] + geom.arrow_offset_dip,
                ],
                PopoverArrowSide::Right => [
                    geom.lens_center[0] + geom.lens_half[0] - 2.0,
                    geom.lens_center[1] + geom.arrow_offset_dip,
                ],
                PopoverArrowSide::None => geom.lens_center,
            }
        }
        LabSpecimenKind::FreeLens => {
            if let Some(orb) = req.merge_orb_dip
                && orb[3] > 0.5
                && (geom.lens_center[0] - orb[0]).hypot(geom.lens_center[1] - orb[1])
                    < geom.lens_half[0] + orb[2] + orb[3] * 1.15
            {
                let cap_x = geom.lens_center[0] + (geom.lens_half[0] - geom.corner_radius).max(0.0);
                let cap_y = geom.lens_center[1];
                [(cap_x + orb[0]) * 0.5, (cap_y + orb[1]) * 0.5]
            } else {
                let inset = (req.optical.bezel_width_px * 0.28).clamp(2.5, 6.0);
                let r = geom.corner_radius.min(geom.lens_half[0].min(geom.lens_half[1]));
                let arc_cx = geom.lens_center[0] + (geom.lens_half[0] - r).max(0.0);
                let arc_cy = geom.lens_center[1] - (geom.lens_half[1] - r).max(0.0);
                let rad = (r - inset).max(2.0);
                let ang = -0.35_f32;
                [arc_cx + rad * ang.cos(), arc_cy + rad * ang.sin()]
            }
        }
        _ => {
            // Aim at the upper-right curved bezel band (`~3.5 DIP` inside the outer contour)
            // so the crosshair sits cleanly on the optical refraction slope (non-zero ΔUV!).
            let inset = (req.optical.bezel_width_px * 0.28).clamp(2.5, 6.0);
            let r = geom.corner_radius.min(geom.lens_half[0].min(geom.lens_half[1]));
            let arc_cx = geom.lens_center[0] + (geom.lens_half[0] - r).max(0.0);
            let arc_cy = geom.lens_center[1] - (geom.lens_half[1] - r).max(0.0);
            let rad = (r - inset).max(2.0);
            let ang = -0.35_f32; // slightly above horizontal midline on right cap
            [arc_cx + rad * ang.cos(), arc_cy + rad * ang.sin()]
        }
    })
}

fn compute_crosshair_uv_shift_px(
    req: &LabRenderRequest,
    geom: &SpecimenGeometryDip,
    focus_dip: [f32; 2],
) -> [f32; 2] {
    let smin_quad_cpu = |a: f32, b: f32, k: f32| -> f32 {
        let h = (k - (a - b).abs()).max(0.0) / k.max(1e-4);
        a.min(b) - h * h * k * 0.25
    };
    let eval_d = |px: f32, py: f32| -> f32 {
        let rx = px - geom.lens_center[0];
        let ry = py - geom.lens_center[1];
        let sx = req.jelly_deform[0].clamp(0.65, 1.45);
        let sy = req.jelly_deform[1].clamp(0.65, 1.45);
        let sh = req.jelly_deform[2].clamp(-0.35, 0.35);
        let qx = (rx - sh * ry) / sx;
        let qy = ry / sy;
        let d_main = sd_pill_cpu(
            qx,
            qy,
            0.0,
            0.0,
            geom.lens_half[0],
            geom.lens_half[1],
            geom.corner_radius,
        ) * sx.min(sy);
        if let Some(orb) = req.merge_orb_dip
            && orb[3] > 0.5
            && orb[2] > 0.5
        {
            let d_orb = (px - orb[0]).hypot(py - orb[1]) - orb[2];
            smin_quad_cpu(d_main, d_orb, orb[3])
        } else {
            d_main
        }
    };
    let d_approx = eval_d(focus_dip[0], focus_dip[1]);
    if d_approx < 0.0 && !req.reduce_transparency {
        let u_b = (-d_approx / req.optical.bezel_width_px.max(1.0)).clamp(0.0, 1.0);
        let gx = eval_d(focus_dip[0] + 0.5, focus_dip[1]) - eval_d(focus_dip[0] - 0.5, focus_dip[1]);
        let gy = eval_d(focus_dip[0], focus_dip[1] + 0.5) - eval_d(focus_dip[0], focus_dip[1] - 0.5);
        let len = gx.hypot(gy).max(1e-4);
        let n_out = [gx / len, gy / len];
        eval_snell_shift_px(
            n_out,
            u_b,
            req.optical.profile,
            req.optical.lip_mix,
            req.optical.bezel_width_px,
            req.optical.glass_thickness_px,
            req.optical.ior,
        )
    } else {
        [0.0, 0.0]
    }
}

/// Returns a cached pure backdrop [`Pixels`] buffer (`360×360`) for real interactive `macos-kit`
/// controls in the `1x Live Stage`, capped at 2 entries to avoid memory bloat.
pub fn render_pure_backdrop_pixels(backdrop: LabBackdropKind, dark_mode: bool) -> Pixels {
    let key = (backdrop, dark_mode);
    if let Ok(guard) = PURE_BACKDROP_CACHE.lock()
        && let Some((_, px)) = guard.iter().find(|(k, _)| *k == key)
    {
        return px.clone();
    }
    let req = LabRenderRequest {
        specimen: LabSpecimenKind::FreeLens,
        backdrop,
        dark_mode,
        scale: 1,
        ..LabRenderRequest::default()
    };
    let rgba = build_pass1_backdrop_rgba(&req);
    let px = Pixels::new();
    px.replace(LAB_STAGE_DIP, LAB_STAGE_DIP, rgba);
    if let Ok(mut guard) = PURE_BACKDROP_CACHE.lock() {
        while guard.len() >= 2 {
            let (_, old_px) = guard.remove(0);
            old_px.set(0, 0, Vec::new());
        }
        guard.push((key, px.clone()));
    }
    px
}

fn with_optical_gpu<R>(
    f: impl FnOnce(&mut OpticalGpuContext) -> Result<R, String>,
) -> Result<R, String> {
    let mut guard = OPTICAL_GPU
        .lock()
        .map_err(|_| "optical GPU mutex poisoned".to_owned())?;
    if guard.is_none() {
        *guard = Some(OpticalGpuContext::create()?);
    }
    let ctx = guard.as_mut().expect("optical GPU initialized");
    f(ctx)
}

/// Explicitly invalidates all Optical Lab CPU render/backdrop caches, clears GPU
/// `scene_backdrop_tex` and `blurred_backdrop_tex` (plus all pyramid mip targets) using
/// `wgpu::LoadOp::Clear(window_bg_color)`, and bumps `macos_kit::optical::invalidate_backdrop_caches()`.
///
/// Call on every Studio/Shell route change so glass surfaces never sample stale icons or pixels
/// left over from a previous page or composite frame.
pub fn invalidate_optical_backdrop_caches(dark_mode: bool) -> u64 {
    if let Ok(mut cguard) = LAST_RENDER_CACHE.lock() {
        *cguard = None;
    }
    if let Ok(mut guard) = OPTICAL_GPU.lock()
        && let Some(ctx) = guard.as_mut()
    {
        if let Some(targets) = ctx.targets.as_ref() {
            targets.clear_all_backdrops(&ctx.device, &ctx.queue, window_bg_clear_color(dark_mode));
        }
        ctx.stage_pixels.set(0, 0, Vec::new());
        ctx.loupe_pixels.set(0, 0, Vec::new());
    }
    clear_cpu_backdrop_caches(false);
    if let Ok(mut pure) = PURE_BACKDROP_CACHE.lock() {
        for (_, old_px) in pure.drain(..) {
            old_px.set(0, 0, Vec::new());
        }
    }
    macos_kit::optical::invalidate_backdrop_caches()
}

/// Releases the Optical Lab's offscreen GPU device, cached textures, and CPU backdrop caches
/// when navigating away from the lab view.
pub fn release_lab_gpu_resources() {
    if let Ok(mut cguard) = LAST_RENDER_CACHE.lock() {
        *cguard = None;
    }
    if let Ok(mut guard) = OPTICAL_GPU.lock()
        && let Some(ctx) = guard.take()
    {
        ctx.stage_pixels.set(0, 0, Vec::new());
        ctx.loupe_pixels.set(0, 0, Vec::new());
        drop(ctx);
    }
    clear_cpu_backdrop_caches(true);
    if let Ok(mut pure) = PURE_BACKDROP_CACHE.lock() {
        for (_, old_px) in pure.drain(..) {
            old_px.set(0, 0, Vec::new());
        }
        pure.shrink_to_fit();
    }
}

/// Executes (or returns cached) 2-Pass GPU refraction + 4x Nearest Texel Loupe render for `req`.
/// Zero GPU work is performed on repeated frames with identical request parameters (Dimension A3).
pub fn render_lab_stage_and_loupe(req: &LabRenderRequest) -> Result<LabRenderOutput, String> {
    if let Ok(guard) = LAST_RENDER_CACHE.lock()
        && let Some((prev_req, prev_out)) = guard.as_ref()
        && *prev_req == *req
    {
        return Ok(prev_out.clone());
    }

    let backdrop_rgba = build_pass1_backdrop_rgba(req);
    let out = with_optical_gpu(|ctx| ctx.render_request(req, &backdrop_rgba))?;

    if let Ok(mut cguard) = LAST_RENDER_CACHE.lock() {
        *cguard = Some((*req, out.clone()));
    }
    Ok(out)
}

/// Renders an exact `IOR = 1.0` air-identity test frame offscreen and returns the interior
/// Mean Absolute Error (`MAE` in `0..=255` LSB) between Pass 1 backdrop and Pass 2 composite
/// (Dimension B1 assertion: strictly `< 1.0`).
pub fn measure_air_identity_gpu_mae(profile: SurfaceProfile) -> Result<f32, String> {
    let req = LabRenderRequest {
        specimen: LabSpecimenKind::FreeLens,
        backdrop: LabBackdropKind::DiagonalStripesRuler,
        optical: OpticalTuning {
            profile,
            bezel_width_px: 14.0,
            glass_thickness_px: 18.0,
            ior: 1.0,
            dispersion: 0.0,
            lip_mix: 1.0,
            frost_blur_dip: 0.0,
            frost_mix: 0.0,
            tint_alpha: 0.0,
            squircle_n: 2.0,
            light_angle_deg: -45.0,
            specular_opacity: 0.0,
            specular_falloff: 5.0,
            specular_saturation: 1.0,
            opposite_rim_gain: 0.0,
        },
        debug_view: ShaderDebugView::FinalComposite,
        dark_mode: true,
        reduce_transparency: false,
        position: 0.5,
        active_presence: 1.0,
        lens_expand_scale: 1.55,
        velocity_stretch_x: 1.0,
        free_lens_offset_dip: [0.0, 0.0],
        jelly_deform: [1.0, 1.0, 0.0, 0.0],
        merge_orb_dip: None,
        loupe_focus_dip: None,
        popover_side: PopoverArrowSide::None,
        popover_align: PopoverArrowAlign::Center,
        scale: 1,
    };
    let backdrop = build_pass1_backdrop_rgba(&req);
    let out = with_optical_gpu(|ctx| ctx.render_request(&req, &backdrop))?;

    // Compute MAE strictly across interior pixels inside the lens shape.
    let geom = resolve_specimen_geometry(&req);
    let mut sum_err = 0.0_f64;
    let mut count = 0u64;
    for y in 0..out.stage_h {
        for x in 0..out.stage_w {
            let d = sd_pill_cpu(
                x as f32 + 0.5,
                y as f32 + 0.5,
                geom.lens_center[0],
                geom.lens_center[1],
                geom.lens_half[0],
                geom.lens_half[1],
                geom.corner_radius,
            );
            if d < -2.0 {
                let idx = ((y * out.stage_w + x) * 4) as usize;
                sum_err += f64::from(backdrop[idx].abs_diff(out.stage_rgba[idx]));
                sum_err += f64::from(backdrop[idx + 1].abs_diff(out.stage_rgba[idx + 1]));
                sum_err += f64::from(backdrop[idx + 2].abs_diff(out.stage_rgba[idx + 2]));
                count += 3;
            }
        }
    }
    Ok((sum_err / count.max(1) as f64) as f32)
}

//! Headless DX12 `Bgra8Unorm` live-path reproduction test for Popover (`Settings` menu),
//! fullscreen Launchpad (35 icons with `MipmapIconHandle`), and Spotlight (`聚焦搜索`).
//!
//! Compares Path 1 (`macos_optical::render_runtime_to_offscreen`) against Path 2 (live `Host`
//! `OpticalCompositor` + partial-damage + `attach_text` + `submit_tracked` + `clear_for_park`
//! reopen/resize sequence) on the shared hardware GPU device after warming/drawing `MenuBar`.

use std::sync::{Arc, Mutex};

use macos_optical::{
    MipmapIconHandle, OpticalCompositor, precompiled_misses, prewarm_optical_pipelines,
    render_runtime_to_offscreen,
};
use rune::compose::{Compositor, Frame};
use rune::render::{Gpu, Offscreen, Renderer};
use rune::wgpu;
use rune::{Env, GpuMemoryPolicy, Runtime, set_gpu_memory_policy, tap_diagnostics};
use shell_ui::{
    AppsLauncherCallbacks, AppsLauncherCategory, AppsLauncherItem, AppsLauncherState,
    MENUBAR_HEIGHT_DIP, MenuBarBackdropMode, MenuBarState, POPOVER_SHADOW_MARGIN_DIP,
    PopoverCallbacks, PopoverContent, PopoverState, QuickSettingsMenuState, SpotlightCallbacks,
    SpotlightResultItem, SpotlightState, UiLocale, apps_launcher_poll, apps_launcher_view,
    build_settings_menu_items, menubar_poll, menubar_view, popover_poll, popover_view,
    spotlight_view,
};

const SCALE: f32 = 1.5;
const CLEAR_TRANSPARENT: [f32; 4] = [0.0, 0.0, 0.0, 0.0];
const TARGET_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;

#[derive(Default, Debug, Clone, Copy)]
struct PixelMetrics {
    nonzero_alpha: usize,
    optical_px: usize,
    rune_interior_px: usize,
}

struct ReadbackTarget {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    staging: wgpu::Buffer,
    padded_row: u32,
    size: (u32, u32),
}

impl ReadbackTarget {
    fn new(device: &wgpu::Device, size: (u32, u32)) -> Self {
        let (w, h) = (size.0.max(1), size.1.max(1));
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("optical-live-repro-swapchain-sim"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: TARGET_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let padded_row = (w * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("optical-live-repro-readback"),
            size: u64::from(padded_row) * u64::from(h),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        Self {
            texture,
            view,
            staging,
            padded_row,
            size: (w, h),
        }
    }

    fn encode_copy(&self, encoder: &mut wgpu::CommandEncoder) {
        encoder.copy_texture_to_buffer(
            self.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &self.staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.padded_row),
                    rows_per_image: Some(self.size.1),
                },
            },
            wgpu::Extent3d {
                width: self.size.0,
                height: self.size.1,
                depth_or_array_layers: 1,
            },
        );
    }

    fn read_bgra(&self, device: &wgpu::Device) -> Vec<u8> {
        let slice = self.staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("poll readback");
        rx.recv().expect("map_async recv").expect("map_async ok");
        let mapped = slice.get_mapped_range().expect("get_mapped_range");
        let (w, h) = (self.size.0 as usize, self.size.1 as usize);
        let row_bytes = w * 4;
        let stride = self.padded_row as usize;
        let mut out = vec![0u8; row_bytes * h];
        for y in 0..h {
            out[y * row_bytes..(y + 1) * row_bytes]
                .copy_from_slice(&mapped[y * stride..y * stride + row_bytes]);
        }
        drop(mapped);
        self.staging.unmap();
        out
    }
}

fn dip_to_px_size(w_dip: f32, h_dip: f32) -> (u32, u32) {
    (
        (w_dip * SCALE).round().max(1.0) as u32,
        (h_dip * SCALE).round().max(1.0) as u32,
    )
}

#[inline]
fn px_bgra(buf: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
    let idx = ((y * w + x) * 4) as usize;
    [buf[idx], buf[idx + 1], buf[idx + 2], buf[idx + 3]]
}

fn count_nonzero_alpha(buf: &[u8]) -> usize {
    buf.as_chunks::<4>().0.iter().filter(|p| p[3] > 0).count()
}

fn measure_card_overlay_bgra(
    buf: &[u8],
    size: (u32, u32),
    margin_dip: f32,
    card_dip: (f32, f32),
    top_half_only: bool,
) -> PixelMetrics {
    let (w, h) = size;
    let nonzero_alpha = count_nonzero_alpha(buf);
    let mx = (margin_dip * SCALE).round() as u32;
    let my = (margin_dip * SCALE).round() as u32;
    let cw = (card_dip.0 * SCALE).round() as u32;
    let ch = (card_dip.1 * SCALE).round() as u32;
    let x0 = mx.min(w);
    let x1 = mx.saturating_add(cw).min(w);
    let y0 = my.min(h);
    let max_y = if top_half_only { (h / 2).max(1) } else { h };
    let y1 = my.saturating_add(ch).min(max_y);

    let mut optical_px = 0usize;
    let mut rune_interior_px = 0usize;

    for y in y0..y1 {
        for x in x0..x1 {
            let [b, g, r, a] = px_bgra(buf, w, x, y);
            if a == 0 {
                continue;
            }
            let near_edge =
                x < x0 + 3 || x + 3 >= x1 || y < y0 + 3 || y + 3 >= my.saturating_add(ch).min(h);
            if near_edge {
                optical_px += 1;
            }
            let in_text_box = x >= x0 + 18 && x + 18 < x1 && y >= y0 + 14 && y + 10 < y1;
            let bright_neutral = r >= 150 && g >= 150 && b >= 150 && a >= 140;
            let accent_blue = b >= 160 && r <= 110 && a >= 140;
            if in_text_box && (bright_neutral || accent_blue) {
                rune_interior_px += 1;
            }
        }
    }

    PixelMetrics {
        nonzero_alpha,
        optical_px,
        rune_interior_px,
    }
}

fn measure_launchpad_bgra<S: 'static>(
    buf: &[u8],
    size: (u32, u32),
    rt: &Runtime<S>,
    top_half_only: bool,
) -> PixelMetrics {
    let (w, h) = size;
    let nonzero_alpha = count_nonzero_alpha(buf);
    let y_limit = if top_half_only { (h / 2).max(1) } else { h };

    let to_px_rect = |r: [f32; 4]| -> (u32, u32, u32, u32) {
        let x0 = (r[0] * SCALE).floor().max(0.0) as u32;
        let y0 = (r[1] * SCALE).floor().max(0.0) as u32;
        let x1 = ((r[0] + r[2]) * SCALE).ceil().min(w as f32).max(0.0) as u32;
        let y1 = ((r[1] + r[3]) * SCALE).ceil().min(y_limit as f32).max(0.0) as u32;
        (x0.min(x1), y0.min(y1), x1, y1)
    };

    let pill_rect = rt
        .presented("launchpad-search-pill")
        .map(|(r, _)| to_px_rect(r))
        .unwrap_or((w / 4, 24, (w * 3) / 4, (h / 5).min(y_limit)));
    let grid_rect = rt
        .presented("launchpad-grid")
        .map(|(r, _)| to_px_rect(r))
        .unwrap_or((w / 8, h / 6, (w * 7) / 8, y_limit));

    let mut optical_px = 0usize;
    let mut rune_interior_px = 0usize;

    // 1. Saturated blue icon pixels & white icon-label glyph pixels inside `launchpad-grid`.
    for y in grid_rect.1..grid_rect.3 {
        for x in grid_rect.0..grid_rect.2 {
            let [b, g, r, a] = px_bgra(buf, w, x, y);
            if a == 0 {
                continue;
            }
            if b >= 120 && r <= 90 && a >= 140 {
                optical_px += 1;
            }
            let neutral_white = r >= 170
                && g >= 170
                && b >= 170
                && r.abs_diff(b) <= 35
                && a >= 140;
            if neutral_white {
                rune_interior_px += 1;
            }
        }
    }

    // 2. Non-zero alpha pixels inside `launchpad-search-pill` (Rune pill + text + border).
    for y in pill_rect.1..pill_rect.3 {
        for x in pill_rect.0..pill_rect.2 {
            if px_bgra(buf, w, x, y)[3] > 0 {
                rune_interior_px += 1;
            }
        }
    }

    // 3. Fullscreen Rune dark scrim in upper-left margin strictly outside search pill & grid.
    let corner_x = (w / 10).max(16).min(w);
    let corner_y = (y_limit / 6).max(16).min(y_limit);
    for y in 4..corner_y {
        for x in 4..corner_x {
            let in_pill =
                x >= pill_rect.0 && x < pill_rect.2 && y >= pill_rect.1 && y < pill_rect.3;
            let in_grid =
                x >= grid_rect.0 && x < grid_rect.2 && y >= grid_rect.1 && y < grid_rect.3;
            if !in_pill && !in_grid && px_bgra(buf, w, x, y)[3] > 0 {
                rune_interior_px += 1;
            }
        }
    }

    PixelMetrics {
        nonzero_alpha,
        optical_px,
        rune_interior_px,
    }
}

fn make_solid_icon(b: u8, g: u8, r: u8) -> MipmapIconHandle {
    let mut rgba = Vec::with_capacity(64 * 64 * 4);
    for _ in 0..(64 * 64) {
        rgba.extend_from_slice(&[r, g, b, 255]);
    }
    MipmapIconHandle::from_straight_rgba(64, 64, &rgba)
}

fn build_popover_state() -> PopoverState {
    let items = build_settings_menu_items(
        UiLocale::ZhCn,
        QuickSettingsMenuState {
            dock_magnify_enabled: true,
            launchpad_fullscreen: true,
            menubar_frosted: true,
            desktop_icons_visible: true,
            game_mode: true,
            ..Default::default()
        },
    );
    let content = PopoverContent::Menu {
        title: None,
        items,
    };
    let mut st = PopoverState::new(content.clone(), PopoverCallbacks::default());
    st.dark = true;
    st.set_reduce_transparency(false);
    st.set_locale(UiLocale::ZhCn);
    st.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
    st.open(content);
    st
}

fn build_launchpad_state(viewport_dip: (f32, f32)) -> AppsLauncherState {
    let apps: Vec<AppsLauncherItem> = (0..35)
        .map(|i| {
            let icon = make_solid_icon(240, 140, 20);
            AppsLauncherItem::new(
                format!("repro-app-{i}"),
                format!("App {i}"),
                AppsLauncherCategory::Productivity,
            )
            .with_pinned(i < 4)
            .with_gpu_icon(icon)
        })
        .collect();
    let recents = apps.iter().take(4).cloned().collect();
    let mut st = AppsLauncherState::new(AppsLauncherCallbacks::default());
    st.dark = true;
    st.set_reduce_transparency(false);
    st.set_locale(UiLocale::ZhCn);
    st.set_fullscreen_launchpad(true);
    st.set_viewport_size_dip(viewport_dip.0, viewport_dip.1);
    st.set_shadow_margin_dip(0.0);
    st.set_all_apps(apps);
    st.set_recent_apps(recents);
    st.reset_for_open();
    st
}

fn build_spotlight_state() -> SpotlightState {
    let mut st = SpotlightState::new(SpotlightCallbacks::default());
    st.dark = true;
    st.set_reduce_transparency(false);
    st.set_locale(UiLocale::ZhCn);
    st.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
    st.reset_for_open();
    st.set_query("24 * 24");
    st.set_results(
        vec![
            SpotlightResultItem::new("wx", "微信", "应用程序"),
            SpotlightResultItem::new("calc", "计算器", "应用程序"),
        ],
        Some("576".to_string()),
    );
    st
}

fn warm_menubar_renderer_a(gpu: &Gpu) -> (Renderer, Runtime<MenuBarState>) {
    let size_dip = (640.0, MENUBAR_HEIGHT_DIP);
    let size_px = dip_to_px_size(size_dip.0, size_dip.1);
    let st = MenuBarState {
        active_app_name: "GameViewer".into(),
        backdrop_mode: MenuBarBackdropMode::TahoeTransparent,
        light_wallpaper_top: false,
        dark: true,
        ..Default::default()
    };
    let mut rt = Runtime::new(st, menubar_view, size_dip, Env::new(true, SCALE));
    rt.poll = Some(menubar_poll);
    rt.set_transparent(true);
    rt.set_srgb_blend(true);

    let mut renderer = Renderer::new(&gpu.device, TARGET_FORMAT);
    renderer.set_srgb_blend(true);
    renderer.attach_text(&mut rt.text.atlas);

    let target = Offscreen::with_format(&gpu.device, size_px.0, size_px.1, TARGET_FORMAT);
    for _ in 0..5 {
        rt.frame(1.0 / 60.0);
        renderer.upload_images(&gpu.device, &gpu.queue, &mut rt.images);
        renderer.prepare_surfaces(&gpu.device, &gpu.queue, &rt.surfaces, size_px);
        renderer.set_fade_stops(rt.fade_stops());
        renderer.prepare_ui(
            &gpu.device,
            &gpu.queue,
            &mut rt.text.atlas,
            &rt.instances,
            size_px,
        );
        let mut enc = gpu.device.create_command_encoder(&Default::default());
        renderer.draw(&mut enc, &target.view, CLEAR_TRANSPARENT);
        target.copy(&mut enc);
        let _ = renderer.submit(&gpu.queue, enc);
        let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
    }
    let mb_bgra = target.read(&gpu.device);
    let mb_nz = count_nonzero_alpha(&mb_bgra);
    eprintln!("[repro] RendererA MenuBar (5 frames, Bgra8Unorm): nonzero_alpha={mb_nz}");
    assert!(mb_nz > 100, "MenuBar must render non-zero pixels");
    (renderer, rt)
}

fn run_path1_frames<S: 'static>(
    label: &str,
    gpu: &Gpu,
    rt: &mut Runtime<S>,
    initial_size_dip: (f32, f32),
    reopen_size_dip: (f32, f32),
    probe: impl Fn(&[u8], (u32, u32), &Runtime<S>) -> PixelMetrics,
    on_reopen: impl FnOnce(&mut Runtime<S>, (f32, f32)),
) {
    let mut renderer = Renderer::new(&gpu.device, TARGET_FORMAT);
    renderer.set_srgb_blend(true);
    renderer.attach_text(&mut rt.text.atlas);

    let size1 = dip_to_px_size(initial_size_dip.0, initial_size_dip.1);
    let target1 = Offscreen::with_format(&gpu.device, size1.0, size1.1, TARGET_FORMAT);
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
        render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target1, rt);
    }
    let px1 = target1.read(&gpu.device);
    let m1 = probe(&px1, size1, rt);
    eprintln!(
        "[repro] {label} Path1 pre-park ({size1:?}): nonzero_alpha={} optical={} rune_interior={}",
        m1.nonzero_alpha, m1.optical_px, m1.rune_interior_px
    );
    assert!(
        m1.optical_px > 0 && m1.rune_interior_px > 0,
        "{label} Path1 pre-park missing pixels: {m1:?}"
    );

    renderer.clear_for_park();
    drop(target1);
    rt.set_viewport(reopen_size_dip, SCALE);
    on_reopen(rt, reopen_size_dip);

    let size2 = dip_to_px_size(reopen_size_dip.0, reopen_size_dip.1);
    let target2 = Offscreen::with_format(&gpu.device, size2.0, size2.1, TARGET_FORMAT);
    for _ in 0..15 {
        rt.frame(1.0 / 30.0);
        render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target2, rt);
    }
    let px2 = target2.read(&gpu.device);
    let m2 = probe(&px2, size2, rt);
    eprintln!(
        "[repro] {label} Path1 post-park ({size2:?}): nonzero_alpha={} optical={} rune_interior={}",
        m2.nonzero_alpha, m2.optical_px, m2.rune_interior_px
    );
    assert!(
        m2.optical_px > 0 && m2.rune_interior_px > 0,
        "{label} Path1 post-park missing pixels: {m2:?}"
    );
}

fn step_path2_phase<S: 'static>(
    gpu: &Gpu,
    renderer: &mut Renderer,
    comp: &mut OpticalCompositor,
    rt: &mut Runtime<S>,
    size_px: (u32, u32),
    frames: usize,
    dt: f64,
) -> Vec<u8> {
    let target = ReadbackTarget::new(&gpu.device, size_px);
    let mut last_bgra = Vec::new();
    for frame_idx in 0..frames {
        rt.frame(dt);
        renderer.upload_images(&gpu.device, &gpu.queue, &mut rt.images);
        renderer.prepare_surfaces(&gpu.device, &gpu.queue, &rt.surfaces, size_px);
        renderer.arm_for_compositor(true);
        let damage_rect = if frame_idx < 2 {
            [0, 0, size_px.0, size_px.1]
        } else {
            [0, 0, size_px.0, (size_px.1 / 2).max(1)]
        };
        renderer.arm_damage_culled_with_synthetic(
            &gpu.device,
            &gpu.queue,
            &rt.instances,
            &[damage_rect],
            CLEAR_TRANSPARENT,
            size_px,
            TARGET_FORMAT,
            true,
            false,
        );
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        Compositor::render(
            comp,
            &mut Frame {
                device: &gpu.device,
                queue: &gpu.queue,
                encoder: &mut encoder,
                target: &target.view,
                format: TARGET_FORMAT,
                size: size_px,
                dt,
                update_ms: 0.0,
                rt,
                ui: renderer,
            },
        );
        let _ = renderer.damage_drawn();
        let read_this_frame = frame_idx + 1 == frames;
        if read_this_frame {
            target.encode_copy(&mut encoder);
        }
        let tracked = renderer.track_command_encoder(encoder);
        renderer.submit_tracked(&gpu.queue, tracked);
        if read_this_frame {
            last_bgra = target.read_bgra(&gpu.device);
        } else {
            let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
        }
    }
    last_bgra
}

fn run_path2_frames<S: 'static>(
    label: &str,
    gpu: &Gpu,
    rt: &mut Runtime<S>,
    initial_size_dip: (f32, f32),
    reopen_size_dip: (f32, f32),
    probe: impl Fn(&[u8], (u32, u32), &Runtime<S>, bool) -> PixelMetrics,
    on_reopen: impl FnOnce(&mut Runtime<S>, (f32, f32)),
) {
    let mut renderer = Renderer::new(&gpu.device, TARGET_FORMAT);
    renderer.set_srgb_blend(true);
    renderer.attach_text(&mut rt.text.atlas);
    let mut comp = OpticalCompositor::new();

    let size1 = dip_to_px_size(initial_size_dip.0, initial_size_dip.1);
    let px1 = step_path2_phase(gpu, &mut renderer, &mut comp, rt, size1, 30, 1.0 / 60.0);
    let m1 = probe(&px1, size1, rt, true);
    eprintln!(
        "[repro] {label} Path2 pre-park ({size1:?}): nonzero_alpha={} optical={} rune_interior={}",
        m1.nonzero_alpha, m1.optical_px, m1.rune_interior_px
    );
    assert!(
        m1.optical_px > 0 && m1.rune_interior_px > 0,
        "{label} Path2 pre-park missing pixels: {m1:?}"
    );

    Compositor::<S>::release_gpu(&mut comp);
    renderer.clear_for_park();
    rt.set_viewport(reopen_size_dip, SCALE);
    on_reopen(rt, reopen_size_dip);

    let size2 = dip_to_px_size(reopen_size_dip.0, reopen_size_dip.1);
    let px2 = step_path2_phase(gpu, &mut renderer, &mut comp, rt, size2, 15, 1.0 / 30.0);
    let m2 = probe(&px2, size2, rt, true);
    eprintln!(
        "[repro] {label} Path2 post-park ({size2:?}): nonzero_alpha={} optical={} rune_interior={}",
        m2.nonzero_alpha, m2.optical_px, m2.rune_interior_px
    );
    assert!(
        m2.optical_px > 0 && m2.rune_interior_px > 0,
        "{label} Path2 post-park missing pixels: {m2:?}"
    );
}

#[test]
fn optical_live_dx12_repro_popover_launchpad_spotlight() {
    set_gpu_memory_policy(GpuMemoryPolicy::Manual {
        block_size: (4 * 1024 * 1024)..(4 * 1024 * 1024),
    });

    let errors: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let diag_sink = Arc::clone(&errors);
    let _diag_guard = tap_diagnostics(move |d| {
        if let Ok(mut list) = diag_sink.lock() {
            list.push(format!(
                "[diag] severity={} code={} window={:?} msg={}",
                d.severity(),
                d.code(),
                d.window(),
                d.message()
            ));
        }
    });

    let Some(gpu) = Gpu::test_headless() else {
        eprintln!("[repro] skipping optical_live_repro (no hardware/test GPU adapter)");
        return;
    };
    let err_sink = Arc::clone(&errors);
    gpu.device.on_uncaptured_error(Arc::new(move |err| {
        if let Ok(mut list) = err_sink.lock() {
            list.push(format!("[uncaptured] {err:?}"));
        }
    }));

    prewarm_optical_pipelines(&gpu.device);
    let (_mb_renderer, _mb_rt) = warm_menubar_renderer_a(&gpu);

    // 1. Popover (Settings menu)
    let pop_init = build_popover_state();
    let pop_card = pop_init.card_size_dip();
    let pop_win = pop_init.window_size_dip();
    let pop_reopen_win = (pop_win.0 + 24.0, pop_win.1 + 36.0);
    let mut pop_rt1 = Runtime::new(pop_init, popover_view, pop_win, Env::new(true, SCALE));
    pop_rt1.poll = Some(popover_poll);
    pop_rt1.set_transparent(true);
    pop_rt1.set_srgb_blend(true);
    run_path1_frames(
        "Popover(Settings)",
        &gpu,
        &mut pop_rt1,
        pop_win,
        pop_reopen_win,
        |buf, sz, _| measure_card_overlay_bgra(buf, sz, POPOVER_SHADOW_MARGIN_DIP, pop_card, false),
        |rt, _| {
            rt.update(|s, _| {
                let items = build_settings_menu_items(
                    UiLocale::ZhCn,
                    QuickSettingsMenuState {
                        dock_magnify_enabled: true,
                        launchpad_fullscreen: true,
                        menubar_frosted: true,
                        desktop_icons_visible: true,
                        game_mode: true,
                        ..Default::default()
                    },
                );
                s.open(PopoverContent::Menu { title: None, items });
            });
        },
    );

    let mut pop_rt2 = Runtime::new(build_popover_state(), popover_view, pop_win, Env::new(true, SCALE));
    pop_rt2.poll = Some(popover_poll);
    pop_rt2.set_transparent(true);
    pop_rt2.set_srgb_blend(true);
    run_path2_frames(
        "Popover(Settings)",
        &gpu,
        &mut pop_rt2,
        pop_win,
        pop_reopen_win,
        |buf, sz, _, top_half| {
            measure_card_overlay_bgra(buf, sz, POPOVER_SHADOW_MARGIN_DIP, pop_card, top_half)
        },
        |rt, _| {
            rt.update(|s, _| {
                let items = build_settings_menu_items(
                    UiLocale::ZhCn,
                    QuickSettingsMenuState {
                        dock_magnify_enabled: true,
                        launchpad_fullscreen: true,
                        menubar_frosted: true,
                        desktop_icons_visible: true,
                        game_mode: true,
                        ..Default::default()
                    },
                );
                s.open(PopoverContent::Menu { title: None, items });
            });
        },
    );

    // 2. Launchpad (fullscreen + 35 real MipmapIconHandle icons)
    let lp_win1 = (1280.0, 720.0);
    let lp_win2 = (1440.0, 900.0);
    let mut lp_rt1 = Runtime::new(
        build_launchpad_state(lp_win1),
        apps_launcher_view,
        lp_win1,
        Env::new(true, SCALE),
    );
    lp_rt1.poll = Some(apps_launcher_poll);
    lp_rt1.set_transparent(true);
    lp_rt1.set_srgb_blend(true);
    run_path1_frames(
        "Launchpad(35-icons)",
        &gpu,
        &mut lp_rt1,
        lp_win1,
        lp_win2,
        |buf, sz, rt| measure_launchpad_bgra(buf, sz, rt, false),
        |rt, sz_dip| {
            rt.update(|s, _| {
                s.set_viewport_size_dip(sz_dip.0, sz_dip.1);
                s.reset_for_open();
            });
        },
    );

    let mut lp_rt2 = Runtime::new(
        build_launchpad_state(lp_win1),
        apps_launcher_view,
        lp_win1,
        Env::new(true, SCALE),
    );
    lp_rt2.poll = Some(apps_launcher_poll);
    lp_rt2.set_transparent(true);
    lp_rt2.set_srgb_blend(true);
    run_path2_frames(
        "Launchpad(35-icons)",
        &gpu,
        &mut lp_rt2,
        lp_win1,
        lp_win2,
        measure_launchpad_bgra,
        |rt, sz_dip| {
            rt.update(|s, _| {
                s.set_viewport_size_dip(sz_dip.0, sz_dip.1);
                s.reset_for_open();
            });
        },
    );

    // 3. Spotlight
    let sp_init = build_spotlight_state();
    let sp_card = sp_init.card_size_dip();
    let sp_win1 = sp_init.window_size_dip();
    let sp_win2 = (sp_win1.0 + 16.0, sp_win1.1 + 40.0);
    let mut sp_rt1 = Runtime::new(sp_init, spotlight_view, sp_win1, Env::new(true, SCALE));
    sp_rt1.set_transparent(true);
    sp_rt1.set_srgb_blend(true);
    run_path1_frames(
        "Spotlight",
        &gpu,
        &mut sp_rt1,
        sp_win1,
        sp_win2,
        |buf, sz, _| measure_card_overlay_bgra(buf, sz, POPOVER_SHADOW_MARGIN_DIP, sp_card, false),
        |rt, _| {
            rt.update(|s, _| {
                s.reset_for_open();
                s.set_query("24 * 24");
                s.set_results(
                    vec![
                        SpotlightResultItem::new("wx", "微信", "应用程序"),
                        SpotlightResultItem::new("calc", "计算器", "应用程序"),
                    ],
                    Some("576".to_string()),
                );
            });
        },
    );

    let mut sp_rt2 = Runtime::new(
        build_spotlight_state(),
        spotlight_view,
        sp_win1,
        Env::new(true, SCALE),
    );
    sp_rt2.set_transparent(true);
    sp_rt2.set_srgb_blend(true);
    run_path2_frames(
        "Spotlight",
        &gpu,
        &mut sp_rt2,
        sp_win1,
        sp_win2,
        |buf, sz, _, top_half| {
            measure_card_overlay_bgra(buf, sz, POPOVER_SHADOW_MARGIN_DIP, sp_card, top_half)
        },
        |rt, _| {
            rt.update(|s, _| {
                s.reset_for_open();
                s.set_query("24 * 24");
                s.set_results(
                    vec![
                        SpotlightResultItem::new("wx", "微信", "应用程序"),
                        SpotlightResultItem::new("calc", "计算器", "应用程序"),
                    ],
                    Some("576".to_string()),
                );
            });
        },
    );

    let misses = precompiled_misses(&gpu.device);
    let recorded = errors.lock().unwrap_or_else(|e| e.into_inner()).clone();
    eprintln!(
        "[repro] summary: precompiled_misses={misses:?} captured_errors={}",
        recorded.len()
    );
    for msg in &recorded {
        eprintln!("[repro] error: {msg}");
    }
    assert!(
        recorded.is_empty(),
        "expected zero diagnostics/GPU errors, got: {recorded:?}"
    );
}

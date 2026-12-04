//! Offscreen headless helper mirroring `Renderer::render_runtime_to_offscreen` with optical
//! compositor pass support.

use rune::wgpu;

use crate::compositor::{OpticalPass, shared_cache_for_offscreen};
use crate::spec::is_optical_effect_mark;

/// Renders `rt` into `target` using `renderer`, executing macOS 27 optical passes when any
/// optical `El::effect` slots are present.
pub fn render_runtime_to_offscreen<S: 'static>(
    renderer: &mut rune::render::Renderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    target: &rune::render::Offscreen,
    rt: &mut rune::Runtime<S>,
) {
    let has_optical = rt
        .effect_slots()
        .any(|slot| is_optical_effect_mark(slot.mark));
    if !has_optical {
        renderer.render_runtime_to_offscreen(device, queue, target, rt);
        return;
    }

    let size = (target.width, target.height);
    let fade_stops = rt.fade_stops();
    let clear = rt.clear_color();
    renderer.upload_images(device, queue, &mut rt.images);
    renderer.prepare_surfaces(device, queue, &rt.surfaces, size);
    renderer.set_fade_stops(fade_stops);
    renderer.prepare(device, queue, &mut rt.text.atlas, &rt.instances, size);

    let cache = shared_cache_for_offscreen(device);
    let mut pass = OpticalPass::new(device, cache);
    let sites = renderer.effect_sites();
    pass.prepare_sites(device, queue, &sites, size);

    let mut encoder = device.create_command_encoder(&Default::default());
    renderer.draw_with_backdrop(&mut encoder, &target.view, clear, &mut |phase, site| {
        pass.handle_phase(device, phase, site);
    });
    target.copy(&mut encoder);
    renderer.submit(queue, encoder);
    pass.end_frame();
}

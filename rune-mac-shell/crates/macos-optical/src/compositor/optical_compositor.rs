use rune::compose::{Compositor, DeviceKey, Frame};

use super::device_cache::{evict_device_cache_by_id, shared_cache_for_compositor};
use super::pass::OpticalPass;
use crate::dxbc::DeviceId;
use crate::spec::is_optical_effect_mark;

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

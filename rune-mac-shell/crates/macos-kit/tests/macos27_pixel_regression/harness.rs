use std::fs::File;
use std::io::BufWriter;
use std::path::PathBuf;

use macos_kit::tokens::colors::srgb_rgba;
use macos_kit::tokens::typography::{MACOS_KIT_FONT_MONO, MACOS_KIT_FONT_SANS};
use rune::render::{Gpu, Offscreen, Renderer};
use rune::{Color, Cx, El, Env, Runtime};

pub(super) const PAPER_WHITE_RGB: (u8, u8, u8) = (248, 247, 244);

pub(super) fn paper_white() -> Color {
    srgb_rgba(PAPER_WHITE_RGB.0, PAPER_WHITE_RGB.1, PAPER_WHITE_RGB.2, 1.0)
}

pub(super) fn sharp_blue() -> Color {
    srgb_rgba(0, 68, 255, 1.0)
}

pub(super) fn mid_slate() -> Color {
    srgb_rgba(58, 61, 69, 1.0)
}

pub(super) fn qa_output_dir() -> Option<PathBuf> {
    std::env::var("MACOS_KIT_QA_DIR")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
}

pub(super) fn maybe_save_png(name: &str, width: u32, height: u32, rgba: &[u8]) {
    let Some(dir) = qa_output_dir() else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("create MACOS_KIT_QA_DIR");
    let path = dir.join(name);
    let file = File::create(&path).expect("create regression png");
    let writer = BufWriter::new(file);
    let mut encoder = png::Encoder::new(writer, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut png_writer = encoder.write_header().expect("write regression png header");
    png_writer
        .write_image_data(rgba)
        .expect("write regression png data");
}

pub(super) struct RenderedFrame {
    pub(super) pw: u32,
    pub(super) ph: u32,
    pub(super) px: Vec<u8>,
}

impl RenderedFrame {
    pub(super) fn px_at(&self, x: u32, y: u32) -> [u8; 4] {
        let cx = x.min(self.pw.saturating_sub(1)) as usize;
        let cy = y.min(self.ph.saturating_sub(1)) as usize;
        let idx = (cy * self.pw as usize + cx) * 4;
        [
            self.px[idx],
            self.px[idx + 1],
            self.px[idx + 2],
            self.px[idx + 3],
        ]
    }
}

pub(super) fn luma(px: [u8; 4]) -> f32 {
    0.2126 * f32::from(px[0]) + 0.7152 * f32::from(px[1]) + 0.0722 * f32::from(px[2])
}

#[derive(Clone, Copy)]
pub(super) struct RenderOpts {
    pub(super) scale: f32,
    pub(super) dark: bool,
    pub(super) transparent: bool,
}

pub(super) fn render_offscreen<S: 'static>(
    gpu: &Gpu,
    renderer: &mut Renderer,
    state: S,
    view: fn(&S, &mut Cx<S>) -> El,
    size_dip: (f32, f32),
    opts: RenderOpts,
) -> RenderedFrame {
    let (w_dip, h_dip) = size_dip;
    let mut rt = Runtime::new(state, view, (w_dip, h_dip), Env::new(opts.dark, opts.scale));
    rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
    rt.set_transparent(opts.transparent);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    let pw = (w_dip * opts.scale).round() as u32;
    let ph = (h_dip * opts.scale).round() as u32;
    let target = Offscreen::new(&gpu.device, pw, ph);
    macos_optical::render_runtime_to_offscreen(
        renderer,
        &gpu.device,
        &gpu.queue,
        &target,
        &mut rt,
    );
    let px = target.read(&gpu.device);
    RenderedFrame { pw, ph, px }
}

pub(super) fn assert_perimeter_alpha_zero(frame: &RenderedFrame, label: &str) {
    let w = frame.pw as usize;
    let h = frame.ph as usize;
    for x in 0..w {
        let top_a = frame.px[x * 4 + 3];
        let bot_a = frame.px[((h - 1) * w + x) * 4 + 3];
        assert_eq!(top_a, 0, "{label}: top perimeter x={x} has alpha={top_a}");
        assert_eq!(
            bot_a, 0,
            "{label}: bottom perimeter x={x} has alpha={bot_a}"
        );
    }
    for y in 0..h {
        let left_a = frame.px[(y * w) * 4 + 3];
        let right_a = frame.px[(y * w + (w - 1)) * 4 + 3];
        assert_eq!(
            left_a, 0,
            "{label}: left perimeter y={y} has alpha={left_a}"
        );
        assert_eq!(
            right_a, 0,
            "{label}: right perimeter y={y} has alpha={right_a}"
        );
    }
}

pub(super) fn count_outer_shadow_pixels(frame: &RenderedFrame, inset_x: u32, inset_y: u32) -> usize {
    let mut count = 0usize;
    let x0 = inset_x.min(frame.pw);
    let x1 = frame.pw.saturating_sub(inset_x);
    let y0 = inset_y.min(frame.ph);
    let y1 = frame.ph.saturating_sub(inset_y);
    for y in 0..frame.ph {
        for x in 0..frame.pw {
            let outside_card = x < x0 || x >= x1 || y < y0 || y >= y1;
            if outside_card && frame.px_at(x, y)[3] > 2 {
                count += 1;
            }
        }
    }
    count
}

use std::fs::File;
use std::io::BufWriter;
use std::path::PathBuf;

use macos_kit::theme::MacTheme;
use macos_kit::tokens::typography::{
    MACOS_KIT_FONT_MONO, MACOS_KIT_FONT_SANS, MacTextRole, MacTypography,
};
use rune::render::{Gpu, Offscreen, Renderer};
use rune::{Cx, El, Env, Runtime, text};

pub(super) fn qa_output_dir() -> PathBuf {
    std::env::var("MACOS_KIT_QA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            std::env::temp_dir()
                .join("windowsex-test-artifacts")
                .join("macos-kit-visual-qa")
        })
}

pub(super) fn save_png(name: &str, width: u32, height: u32, rgba: &[u8]) -> PathBuf {
    let dir = qa_output_dir();
    std::fs::create_dir_all(&dir).expect("create visual_qa output dir");
    let path = dir.join(name);
    let file = File::create(&path).expect("create visual_qa png");
    let writer = BufWriter::new(file);
    let mut encoder = png::Encoder::new(writer, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut png_writer = encoder.write_header().expect("write png header");
    png_writer.write_image_data(rgba).expect("write png data");
    path
}

pub(super) fn assert_perimeter_transparent(px: &[u8], w: u32, h: u32, label: &str) {
    let w = w as usize;
    let h = h as usize;
    for x in 0..w {
        let top_a = px[x * 4 + 3];
        let bot_a = px[((h - 1) * w + x) * 4 + 3];
        assert_eq!(top_a, 0, "{label}: top border x={x} has alpha={top_a}");
        assert_eq!(bot_a, 0, "{label}: bottom border x={x} has alpha={bot_a}");
    }
    for y in 0..h {
        let left_a = px[(y * w) * 4 + 3];
        let right_a = px[(y * w + (w - 1)) * 4 + 3];
        assert_eq!(left_a, 0, "{label}: left border y={y} has alpha={left_a}");
        assert_eq!(
            right_a, 0,
            "{label}: right border y={y} has alpha={right_a}"
        );
    }
}

pub(super) struct RenderedFrame {
    pub(super) pw: u32,
    pub(super) ph: u32,
    pub(super) px: Vec<u8>,
}

pub(super) fn assert_soft_shadow_decay(
    frame: &RenderedFrame,
    scale: f32,
    margin: f32,
    card_size: (f32, f32),
    label: &str,
) {
    let RenderedFrame { pw, ph, px } = frame;
    let (pw, ph) = (*pw, *ph);
    let (card_w, card_h) = card_size;
    assert_perimeter_transparent(px, pw, ph, label);

    let sample_a = |x_dip: f32, y_dip: f32| -> u8 {
        let x = (x_dip * scale).round().clamp(0.0, (pw - 1) as f32) as usize;
        let y = (y_dip * scale).round().clamp(0.0, (ph - 1) as f32) as usize;
        px[(y * pw as usize + x) * 4 + 3]
    };

    let mid_x = margin + card_w * 0.5;
    let mid_y = margin + card_h * 0.5;

    let l2 = sample_a(margin - 2.0, mid_y);
    let l10 = sample_a(margin - 10.0, mid_y);
    let l22 = sample_a(margin - 22.0, mid_y);
    assert!(
        l2 > l10 && l10 > l22 && l22 <= 10,
        "{label}: left shadow decay failed: d2={l2}, d10={l10}, d22={l22}"
    );

    let rx = margin + card_w;
    let r2 = sample_a(rx + 2.0, mid_y);
    let r10 = sample_a(rx + 10.0, mid_y);
    let r22 = sample_a(rx + 22.0, mid_y);
    assert!(
        r2 > r10 && r10 > r22 && r22 <= 10,
        "{label}: right shadow decay failed: d2={r2}, d10={r10}, d22={r22}"
    );

    let t6 = sample_a(mid_x, margin - 6.0);
    let t8 = sample_a(mid_x, margin - 8.0);
    let t18 = sample_a(mid_x, margin - 18.0);
    assert!(
        t8 <= 16 && t18 <= 4,
        "{label}: top shadow smear too heavy: d8={t8}, d18={t18}"
    );

    let by = margin + card_h;
    let b2 = sample_a(mid_x, by + 2.0);
    let b6 = sample_a(mid_x, by + 6.0);
    let b12 = sample_a(mid_x, by + 12.0);
    let b24 = sample_a(mid_x, by + 24.0);
    assert!(
        b2 > b12 && b12 > b24 && b6 > t6,
        "{label}: bottom shadow weight/decay failed: b2={b2}, b6={b6}, b12={b12}, b24={b24}, t6={t6}"
    );
}

pub(super) fn render_offscreen<S: 'static>(
    gpu: &Gpu,
    renderer: &mut Renderer,
    state: S,
    view: fn(&S, &mut Cx<S>) -> El,
    size_dip: (f32, f32),
    opts: (f32, bool, bool),
) -> RenderedFrame {
    let (w_dip, h_dip) = size_dip;
    let (scale, dark, transparent) = opts;
    let mut rt = Runtime::new(state, view, (w_dip, h_dip), Env::new(dark, scale));
    rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
    rt.set_transparent(transparent);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    let pw = (w_dip * scale).round() as u32;
    let ph = (h_dip * scale).round() as u32;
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

pub(super) fn section_label(label: &str, theme: &MacTheme) -> El {
    let pal = theme.palette();
    text(label)
        .font(MacTypography::style(MacTextRole::Headline, false))
        .color(pal.label_primary)
}

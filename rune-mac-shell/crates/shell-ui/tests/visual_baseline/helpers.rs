use std::fs::File;
use std::io::BufWriter;
use std::path::PathBuf;

use shell_ui::DockItemState;

pub(crate) fn save_png(name: &str, width: u32, height: u32, rgba: &[u8]) {
    let dir = std::env::var("DOCK_P0_VISUAL_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            std::env::temp_dir()
                .join("windowsex-test-artifacts")
                .join("visual-baseline")
        });
    std::fs::create_dir_all(&dir).expect("create baseline_visuals dir");
    let path = dir.join(name);
    let file = File::create(&path).expect("create png");
    let writer = BufWriter::new(file);
    let mut encoder = png::Encoder::new(writer, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut png_writer = encoder.write_header().expect("png header");
    png_writer.write_image_data(rgba).expect("png data");
}

pub(crate) fn make_solid_square_rgba(size: u32, rgb: [u8; 3]) -> Vec<u8> {
    let mut buf = Vec::with_capacity((size * size * 4) as usize);
    for _ in 0..(size * size) {
        buf.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
    }
    buf
}

pub(crate) fn make_inset_square_rgba(size: u32, rgb: [u8; 3], inset_frac: f32) -> Vec<u8> {
    let mut buf = vec![0u8; (size * size * 4) as usize];
    let c = size as f32 * 0.5;
    let half = c * inset_frac;
    for y in 0..size {
        for x in 0..size {
            let dx = (x as f32 + 0.5 - c).abs();
            let dy = (y as f32 + 0.5 - c).abs();
            if dx <= half && dy <= half {
                let idx = ((y * size + x) * 4) as usize;
                buf[idx] = rgb[0];
                buf[idx + 1] = rgb[1];
                buf[idx + 2] = rgb[2];
                buf[idx + 3] = 255;
            }
        }
    }
    buf
}

/// Generates a non-square `width x height` transparent canvas containing an exact geometric circle
/// of radius `radius` at its center, painted in straight-alpha `rgb`.
pub(crate) fn make_nonsquare_circle_rgba(width: u32, height: u32, radius: f32, rgb: [u8; 3]) -> Vec<u8> {
    let mut buf = vec![0u8; (width * height * 4) as usize];
    let cx = width as f32 * 0.5;
    let cy = height as f32 * 0.5;
    for y in 0..height {
        for x in 0..width {
            let dx = x as f32 + 0.5 - cx;
            let dy = y as f32 + 0.5 - cy;
            if (dx * dx + dy * dy).sqrt() <= radius {
                let idx = ((y * width + x) * 4) as usize;
                buf[idx] = rgb[0];
                buf[idx + 1] = rgb[1];
                buf[idx + 2] = rgb[2];
                buf[idx + 3] = 255;
            }
        }
    }
    buf
}

pub(crate) fn build_dock_items_for_probe() -> Vec<DockItemState> {
    let specs = [
        ("finder", "Finder", true, true, [0, 210, 255]),
        ("cursor", "Cursor", true, false, [90, 120, 220]),
        ("edge", "Edge", true, false, [80, 180, 200]),
        ("terminal", "Terminal", true, false, [60, 200, 120]),
        ("notes", "Notes", true, false, [230, 190, 80]),
    ];
    specs
        .into_iter()
        .map(|(id, title, running, active, rgb)| {
            let mut item = DockItemState::with_straight_rgba(
                id,
                title,
                96,
                96,
                make_solid_square_rgba(96, rgb),
            );
            item.is_pinned = true;
            item.is_running = running;
            item.is_active = active;
            item
        })
        .collect()
}

pub(crate) fn scale_pct_tag(scale: f32) -> u32 {
    (scale * 100.0).round() as u32
}

pub(crate) fn assert_perimeter_transparent(px: &[u8], w: u32, h: u32, label: &str) {
    let w = w as usize;
    let h = h as usize;
    for x in 0..w {
        let top_a = px[(x) * 4 + 3];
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

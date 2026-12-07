use std::fs::File;
use std::io::BufWriter;
use std::path::PathBuf;

use rune::{El, el};
use shell_ui::colors::srgb_rgba;
use shell_ui::{DockItemState, TrayIconViewItem};

pub(crate) fn snapshot_output_dir(subdir: &str) -> PathBuf {
    std::env::var("SHELL_UI_SNAPSHOT_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir().join("windowsex-test-artifacts").join(subdir))
}

pub(crate) fn write_png(path: &std::path::Path, width: u32, height: u32, rgba: &[u8]) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create snapshot output dir");
    }
    let file = File::create(path).expect("create png file");
    let writer = BufWriter::new(file);
    let mut encoder = png::Encoder::new(writer, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut png_writer = encoder.write_header().expect("write png header");
    png_writer.write_image_data(rgba).expect("write png pixels");
}

/// Generates a crisp 96x96 straight-alpha RGBA8 macOS-style app icon tile with a subtle specular
/// inner highlight and centered geometric emblem for visual snapshots.
pub(crate) fn make_demo_icon_rgba(top: [u8; 3], bottom: [u8; 3], accent: [u8; 3], glyph_kind: u8) -> Vec<u8> {
    let size = 96usize;
    let mut buf = vec![0u8; size * size * 4];
    let half = (size as f32) * 0.5;
    let r = 22.0_f32;
    for y in 0..size {
        for x in 0..size {
            let fx = x as f32 + 0.5 - half;
            let fy = y as f32 + 0.5 - half;
            let qx = (fx.abs() - (half - 2.0 - r)).max(0.0);
            let qy = (fy.abs() - (half - 2.0 - r)).max(0.0);
            let d = (qx.powi(4) + qy.powi(4)).powf(0.25) - r;
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if cov <= 0.0 {
                continue;
            }
            let ty = y as f32 / (size - 1) as f32;
            let mut cr = top[0] as f32 * (1.0 - ty) + bottom[0] as f32 * ty;
            let mut cg = top[1] as f32 * (1.0 - ty) + bottom[1] as f32 * ty;
            let mut cb = top[2] as f32 * (1.0 - ty) + bottom[2] as f32 * ty;

            if d > -2.2 {
                let sheen = ((1.0 - ty).powf(2.0) * 0.35).clamp(0.0, 0.35);
                cr += (255.0 - cr) * sheen;
                cg += (255.0 - cg) * sheen;
                cb += (255.0 - cb) * sheen;
            }

            let nx = fx / half;
            let ny = fy / half;
            let dist = (nx * nx + ny * ny).sqrt();
            let in_emblem = match glyph_kind % 4 {
                0 => dist < 0.44 && dist > 0.24,
                1 => nx.abs() < 0.38 && ny.abs() < 0.28,
                2 => (nx + ny).abs() < 0.26 && dist < 0.52,
                _ => dist < 0.38 || (nx.abs() < 0.14 && ny < 0.48),
            };
            if in_emblem {
                cr = cr * 0.15 + accent[0] as f32 * 0.85;
                cg = cg * 0.15 + accent[1] as f32 * 0.85;
                cb = cb * 0.15 + accent[2] as f32 * 0.85;
            }

            let idx = (y * size + x) * 4;
            buf[idx] = cr.round().clamp(0.0, 255.0) as u8;
            buf[idx + 1] = cg.round().clamp(0.0, 255.0) as u8;
            buf[idx + 2] = cb.round().clamp(0.0, 255.0) as u8;
            buf[idx + 3] = (cov * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
    buf
}

pub(crate) fn demo_dock_items() -> Vec<DockItemState> {
    struct DemoSpec {
        id: &'static str,
        title: &'static str,
        running: bool,
        active: bool,
        top: [u8; 3],
        bot: [u8; 3],
        acc: [u8; 3],
        kind: u8,
    }
    let specs = [
        DemoSpec { id: "explorer", title: "Finder", running: true, active: false, top: [76, 178, 255], bot: [24, 108, 232], acc: [244, 248, 255], kind: 1 },
        DemoSpec { id: "cursor", title: "Cursor", running: true, active: true, top: [44, 48, 62], bot: [18, 20, 28], acc: [116, 210, 255], kind: 2 },
        DemoSpec { id: "edge", title: "Microsoft Edge", running: true, active: false, top: [66, 216, 198], bot: [26, 126, 234], acc: [245, 255, 252], kind: 0 },
        DemoSpec { id: "terminal", title: "Terminal", running: true, active: false, top: [52, 56, 68], bot: [24, 26, 32], acc: [108, 236, 146], kind: 1 },
        DemoSpec { id: "notes", title: "Notes", running: false, active: false, top: [255, 214, 78], bot: [242, 168, 28], acc: [255, 252, 240], kind: 3 },
        DemoSpec { id: "music", title: "Music", running: true, active: false, top: [255, 92, 122], bot: [218, 36, 78], acc: [255, 244, 248], kind: 0 },
        DemoSpec { id: "settings", title: "System Settings", running: false, active: false, top: [144, 152, 168], bot: [86, 92, 106], acc: [238, 242, 248], kind: 3 },
    ];
    specs
        .iter()
        .map(|s| {
            let mut item = DockItemState::with_straight_rgba(
                s.id,
                s.title,
                96,
                96,
                make_demo_icon_rgba(s.top, s.bot, s.acc, s.kind),
            );
            item.is_pinned = true;
            item.is_running = s.running;
            item.is_active = s.active;
            item
        })
        .collect()
}

pub(crate) fn demo_tray_items() -> Vec<TrayIconViewItem> {
    struct TraySpec {
        id: &'static str,
        tip: &'static str,
        top: [u8; 3],
        bot: [u8; 3],
        acc: [u8; 3],
        kind: u8,
    }
    let specs = [
        TraySpec { id: "onedrive", tip: "OneDrive", top: [56, 152, 255], bot: [22, 92, 214], acc: [244, 248, 255], kind: 0 },
        TraySpec { id: "discord", tip: "Discord", top: [112, 124, 255], bot: [76, 86, 218], acc: [244, 246, 255], kind: 3 },
        TraySpec { id: "steam", tip: "Steam", top: [44, 66, 108], bot: [22, 34, 58], acc: [164, 216, 255], kind: 0 },
        TraySpec { id: "clash", tip: "Network Proxy", top: [54, 196, 168], bot: [20, 126, 118], acc: [238, 255, 252], kind: 2 },
        TraySpec { id: "nvidia", tip: "NVIDIA Control", top: [118, 206, 54], bot: [62, 146, 22], acc: [242, 255, 232], kind: 1 },
        TraySpec { id: "defender", tip: "Windows Security", top: [68, 174, 255], bot: [32, 112, 214], acc: [245, 250, 255], kind: 3 },
        TraySpec { id: "wechat", tip: "WeChat", top: [86, 214, 112], bot: [38, 164, 72], acc: [244, 255, 246], kind: 1 },
        TraySpec { id: "input", tip: "Input Method", top: [132, 140, 158], bot: [78, 84, 98], acc: [242, 244, 248], kind: 2 },
    ];
    specs
        .into_iter()
        .map(|s| {
            TrayIconViewItem::with_straight_rgba(
                s.id,
                s.tip,
                96,
                96,
                make_demo_icon_rgba(s.top, s.bot, s.acc, s.kind),
            )
        })
        .collect()
}

/// Decorative macOS-Sequoia-like colorful wallpaper backdrop for visual verification snapshots.
pub(crate) fn wallpaper_backdrop() -> El {
    el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .linear_gradient(
            1.15,
            [
                (0.0, srgb_rgba(24, 34, 68, 1.0)),
                (0.32, srgb_rgba(68, 44, 118, 1.0)),
                (0.68, srgb_rgba(182, 74, 112, 1.0)),
                (1.0, srgb_rgba(232, 138, 76, 1.0)),
            ],
        )
        .child(
            el().absolute(120.0, -30.0)
                .size(460.0, 220.0)
                .radius(110.0)
                .fill(srgb_rgba(64, 184, 255, 0.28)),
        )
        .child(
            el().absolute(620.0, 20.0)
                .size(420.0, 180.0)
                .radius(90.0)
                .fill(srgb_rgba(255, 198, 92, 0.24)),
        )
}

/// Realistic dark Windows 11 IDE/terminal app backdrop (simulating the user's dark screen in Image 2).
pub(crate) fn dark_app_backdrop() -> El {
    el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .linear_gradient(
            1.6,
            [
                (0.0, srgb_rgba(9, 10, 14, 1.0)),
                (0.55, srgb_rgba(14, 16, 22, 1.0)),
                (1.0, srgb_rgba(18, 20, 28, 1.0)),
            ],
        )
        // Simulated subtle dark IDE window chrome & horizontal dividers behind the popover
        .child(
            el().absolute(0.0, 56.0)
                .w_full()
                .h(1.0)
                .fill(srgb_rgba(255, 255, 255, 0.05)),
        )
        .child(
            el().absolute(0.0, 148.0)
                .w(120.0)
                .h(1.0)
                .fill(srgb_rgba(255, 255, 255, 0.04)),
        )
        .child(
            el().absolute(16.0, 82.0)
                .size(180.0, 10.0)
                .radius(5.0)
                .fill(srgb_rgba(120, 148, 210, 0.08)),
        )
        .child(
            el().absolute(16.0, 104.0)
                .size(130.0, 10.0)
                .radius(5.0)
                .fill(srgb_rgba(255, 255, 255, 0.05)),
        )
}

/// Simulates the DWM `HostBackdrop` D2D1 `GaussianBlur + ColorMatrix` frosted layer clipped to
/// the exact `(x, y, w, h, radius)` continuous squircle underneath Rune's swapchain in headless mode.
pub(crate) fn simulated_host_backdrop(x: f32, y: f32, w: f32, h: f32, radius: f32, dark_scene: bool) -> El {
    let tint = if dark_scene {
        srgb_rgba(32, 35, 44, 0.72)
    } else {
        srgb_rgba(36, 38, 52, 0.44)
    };
    el().absolute(x, y)
        .size(w, h)
        .radius(radius)
        .continuous_corners()
        .fill(tint)
}

/// Generates a non-square tall (`128x256`) Recycle-Bin-style tapered wastebasket straight-alpha RGBA8
/// bitmap so tests prove non-square transparent icons stay centered at exact 1:1 aspect ratio.
pub(crate) fn make_tall_recycle_bin_rgba(w: u32, h: u32) -> Vec<u8> {
    let mut buf = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        let ny = y as f32 / (h - 1) as f32; // 0 = top, 1 = bottom
        // Tapered translucent frosted bin body with crumpled paper rim at top and blue recycle glyph.
        let half_w = if ny < 0.14 {
            0.46
        } else {
            0.46 - (ny - 0.14) * 0.12
        };
        for x in 0..w {
            let nx = (x as f32 + 0.5) / (w as f32) - 0.5;
            if nx.abs() > half_w || ny < 0.04 || ny > 0.96 {
                continue;
            }
            let idx = ((y * w + x) * 4) as usize;
            if ny < 0.14 {
                // White crumpled paper inside top opening
                buf[idx..idx + 4].copy_from_slice(&[235, 240, 246, 255]);
            } else {
                // Bright blue recycle emblem in center of translucent bin
                let dist_center = ((nx * 1.4).powi(2) + ((ny - 0.56) * 2.0).powi(2)).sqrt();
                if dist_center < 0.24 && dist_center > 0.10 {
                    buf[idx..idx + 4].copy_from_slice(&[34, 152, 248, 255]);
                } else {
                    let shade = (212.0 - nx.abs() * 90.0).clamp(130.0, 232.0) as u8;
                    buf[idx..idx + 4].copy_from_slice(&[shade, shade.saturating_add(4), shade.saturating_add(10), 235]);
                }
            }
        }
    }
    buf
}

/// Generates a non-square wide (`256x144`) terminal-style straight-alpha RGBA8 icon.
pub(crate) fn make_wide_terminal_rgba(w: u32, h: u32) -> Vec<u8> {
    let mut buf = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        let ny = y as f32 / (h - 1) as f32;
        for x in 0..w {
            let nx = x as f32 / (w - 1) as f32;
            let idx = ((y * w + x) * 4) as usize;
            if ny < 0.22 {
                buf[idx..idx + 4].copy_from_slice(&[96, 102, 114, 255]);
            } else if (0.14..=0.34).contains(&nx) && ((ny - 0.58).abs() < 0.06) {
                buf[idx..idx + 4].copy_from_slice(&[240, 245, 250, 255]);
            } else if (0.38..=0.60).contains(&nx) && (0.68..=0.76).contains(&ny) {
                buf[idx..idx + 4].copy_from_slice(&[110, 234, 154, 255]);
            } else {
                buf[idx..idx + 4].copy_from_slice(&[42, 46, 56, 255]);
            }
        }
    }
    buf
}

pub(crate) fn hstack_rgba(
    left: (u32, u32, &[u8]),
    right: (u32, u32, &[u8]),
    sep_w: u32,
    bg: [u8; 4],
) -> (u32, u32, Vec<u8>) {
    let (lw, lh, lpx) = left;
    let (rw, rh, rpx) = right;
    let out_w = lw + sep_w + rw;
    let out_h = lh.max(rh);
    let mut out = vec![0u8; (out_w * out_h * 4) as usize];
    for px in out.as_chunks_mut::<4>().0 {
        *px = bg;
    }
    for y in 0..lh {
        let src_start = (y * lw * 4) as usize;
        let dst_start = (y * out_w * 4) as usize;
        out[dst_start..dst_start + (lw * 4) as usize]
            .copy_from_slice(&lpx[src_start..src_start + (lw * 4) as usize]);
    }
    for y in 0..rh {
        let src_start = (y * rw * 4) as usize;
        let dst_start = ((y * out_w + lw + sep_w) * 4) as usize;
        out[dst_start..dst_start + (rw * 4) as usize]
            .copy_from_slice(&rpx[src_start..src_start + (rw * 4) as usize]);
    }
    (out_w, out_h, out)
}

pub(crate) fn vstack_rgba(
    top: &[u8],
    w: u32,
    th: u32,
    bot: &[u8],
    bh: u32,
    sep_h: u32,
    bg: [u8; 4],
) -> (u32, u32, Vec<u8>) {
    let out_h = th + sep_h + bh;
    let mut out = Vec::with_capacity((w * out_h * 4) as usize);
    out.extend_from_slice(top);
    for _ in 0..(w * sep_h) {
        out.extend_from_slice(&bg);
    }
    out.extend_from_slice(bot);
    (w, out_h, out)
}

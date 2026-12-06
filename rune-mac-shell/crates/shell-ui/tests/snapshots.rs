//! Unit tests and headless GPU visual snapshot verification for Phase 3 `shell-ui`
//! (macOS Sequoia Bento Control Center, ultra-clean MenuBar, zero HWND shadow clipping,
//! and full `zh-CN` <-> `en-US` localization).

use std::fs::File;
use std::io::BufWriter;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};
use rune::{App, AppSpec, Cx, El, Env, Key, KeyEvent, Runtime, el};
use shell_ui::colors::srgb_rgba;
use shell_ui::tokens::{
    CC_FULL_CARD_HEIGHT_DIP, CC_GAP_DIP, MENUBAR_SELECTION_CAPSULE_HEIGHT_DIP,
};
use shell_ui::{
    AboutPcState, CC_PAD_DIP, CONTROL_CENTER_TOTAL_HEIGHT_DIP, CONTROL_CENTER_WIDTH_DIP,
    ControlCenterState, DOCK_AUTO_HIDE_OFFSET_Y_DIP, DOCK_BOTTOM_MARGIN_DIP,
    DOCK_CORNER_RADIUS_DIP, DOCK_DIVIDER_EXTRA_SPAN_DIP, DOCK_DIVIDER_SIDE_MARGIN_DIP,
    DOCK_DIVIDER_WIDTH_DIP, DOCK_DOT_GAP_DIP, DOCK_DOT_SIZE_DIP, DOCK_ICON_BASE_SIZE_DIP,
    DOCK_ICON_GAP_DIP, DOCK_MAX_SCALE, DOCK_PAD_BOTTOM_DIP, DOCK_PAD_TOP_DIP, DOCK_PAD_X_DIP,
    DOCK_PILL_HEIGHT_DIP, DOCK_WINDOW_HEIGHT_DIP, DockBoundsDip, DockCallbacks, DockItemState,
    DockState, MENUBAR_HEIGHT_DIP, MenuBarBackdropMode, MenuBarCallbacks, MenuBarPopoverTrigger,
    MenuBarState, MenuBarTriggerKind, POPOVER_CORNER_RADIUS_DIP, POPOVER_MENU_CORNER_RADIUS_DIP,
    POPOVER_MENU_MAX_WIDTH_DIP, POPOVER_MENU_MIN_WIDTH_DIP, PopoverCallbacks, PopoverContent,
    PopoverState, RecycleBinViewState, SPOTLIGHT_CORNER_RADIUS_DIP, SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP,
    SPOTLIGHT_WIDTH_DIP, SpotlightCallbacks, SpotlightResultItem, SpotlightState, TrayClickEvent,
    TrayIconViewItem, UiLocale, build_apple_menu_items, build_trash_menu, build_window_menu_items,
    build_workspace_menu_items, compute_dock_fisheye, compute_dock_fisheye_with_trash,
    compute_dock_pill_bounds, compute_dock_pill_bounds_with_trash, compute_popover_size_dip,
    compute_spotlight_height_dip, dock_divider_offset_x, dock_poll, dock_slot_center_x, dock_view,
    format_localized_clock, gaussian_magnification, menubar_poll, menubar_view,
    pad_straight_rgba_to_square, popover_corner_radius_dip, popover_poll, popover_view,
    spotlight_view,
};

fn snapshot_output_dir(subdir: &str) -> PathBuf {
    std::env::var("SHELL_UI_SNAPSHOT_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir().join("windowsex-test-artifacts").join(subdir))
}

fn write_png(path: &std::path::Path, width: u32, height: u32, rgba: &[u8]) {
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
fn make_demo_icon_rgba(top: [u8; 3], bottom: [u8; 3], accent: [u8; 3], glyph_kind: u8) -> Vec<u8> {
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

fn demo_dock_items() -> Vec<DockItemState> {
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

fn demo_tray_items() -> Vec<TrayIconViewItem> {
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
fn wallpaper_backdrop() -> El {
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
fn dark_app_backdrop() -> El {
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
fn simulated_host_backdrop(x: f32, y: f32, w: f32, h: f32, radius: f32, dark_scene: bool) -> El {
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

#[test]
fn i18n_locale_toggle_codes_menus_trash_and_clock_formatting() {
    assert_eq!(UiLocale::default(), UiLocale::ZhCn);
    assert_eq!(UiLocale::ZhCn.toggle(), UiLocale::EnUs);
    assert_eq!(UiLocale::EnUs.toggle(), UiLocale::ZhCn);
    assert_eq!(UiLocale::ZhCn.code(), "zh");
    assert_eq!(UiLocale::EnUs.code(), "en");

    assert_eq!(UiLocale::from_code("zh"), Some(UiLocale::ZhCn));
    assert_eq!(UiLocale::from_code("ZH-CN"), Some(UiLocale::ZhCn));
    assert_eq!(UiLocale::from_code("中文"), Some(UiLocale::ZhCn));
    assert_eq!(UiLocale::from_code("en"), Some(UiLocale::EnUs));
    assert_eq!(UiLocale::from_code("en-US"), Some(UiLocale::EnUs));
    assert_eq!(UiLocale::from_code("fr"), None);

    assert_eq!(UiLocale::ZhCn.trash_label(true, 0), "废纸篓（空）");
    assert_eq!(UiLocale::ZhCn.trash_label(false, 5), "废纸篓（5 项）");
    assert_eq!(UiLocale::EnUs.trash_label(true, 0), "Trash (Empty)");
    assert_eq!(UiLocale::EnUs.trash_label(false, 1), "Trash (1 item)");
    assert_eq!(UiLocale::EnUs.trash_label(false, 5), "Trash (5 items)");

    assert_eq!(
        format_localized_clock(UiLocale::ZhCn, 11, 26, 4, 10, 31),
        "11月26日 周四 10:31"
    );
    assert_eq!(
        format_localized_clock(UiLocale::EnUs, 11, 26, 4, 10, 31),
        "Thu Nov 26  10:31"
    );

    let apple_zh = build_apple_menu_items(UiLocale::ZhCn, true);
    let apple_en = build_apple_menu_items(UiLocale::EnUs, true);
    assert_eq!(apple_zh.len(), apple_en.len());

    let win_zh = build_window_menu_items(UiLocale::ZhCn, true, true);
    let win_en = build_window_menu_items(UiLocale::EnUs, true, true);
    assert_eq!(win_zh.len(), win_en.len());

    let ws_zh = build_workspace_menu_items(UiLocale::ZhCn, "Alt+Space", true, false);
    let ws_en = build_workspace_menu_items(UiLocale::EnUs, "Alt+Space", true, false);
    assert_eq!(ws_zh.len(), ws_en.len());

    let (trash_title_zh, trash_items_zh) = build_trash_menu(UiLocale::ZhCn, false, 3);
    assert_eq!(trash_title_zh, "废纸篓（3 项）");
    assert_eq!(trash_items_zh.len(), 3);
}

#[test]
fn dock_pill_bounds_symmetry_and_dimensions() {
    assert_eq!(DOCK_ICON_BASE_SIZE_DIP, 44.0);
    assert_eq!(DOCK_PAD_TOP_DIP, 8.0);
    assert_eq!(DOCK_DOT_GAP_DIP, 4.0);
    assert_eq!(DOCK_DOT_SIZE_DIP, 4.0);
    assert_eq!(DOCK_PAD_BOTTOM_DIP, 4.0);
    assert_eq!(DOCK_PAD_X_DIP, 10.0);
    assert_eq!(DOCK_CORNER_RADIUS_DIP, 18.0);
    assert_eq!(DOCK_PILL_HEIGHT_DIP, 64.0);
    assert_eq!(DOCK_AUTO_HIDE_OFFSET_Y_DIP, 106.0);

    let b = compute_dock_pill_bounds(1000.0, DOCK_WINDOW_HEIGHT_DIP, 7);
    let expected_w =
        DOCK_PAD_X_DIP * 2.0 + 7.0 * DOCK_ICON_BASE_SIZE_DIP + 6.0 * DOCK_ICON_GAP_DIP;
    assert!((b.width - expected_w).abs() < 1e-4);
    assert!((b.height - DOCK_PILL_HEIGHT_DIP).abs() < 1e-4);
    assert!((b.radius - DOCK_CORNER_RADIUS_DIP).abs() < 1e-4);
    assert!((b.x - (1000.0 - expected_w) * 0.5).abs() < 1e-4);
    assert!((b.y + b.height + DOCK_BOTTOM_MARGIN_DIP - DOCK_WINDOW_HEIGHT_DIP).abs() < 1e-4);
    assert!(b.contains(500.0, b.y + 10.0));
    assert!(!b.contains(10.0, 10.0));

    let bt = compute_dock_pill_bounds_with_trash(1000.0, DOCK_WINDOW_HEIGHT_DIP, 7);
    let expected_wt = expected_w
        + DOCK_ICON_GAP_DIP
        + DOCK_DIVIDER_EXTRA_SPAN_DIP
        + DOCK_ICON_BASE_SIZE_DIP;
    assert!((bt.width - expected_wt).abs() < 1e-4);
    let trash_right = dock_slot_center_x(7, 7) + DOCK_ICON_BASE_SIZE_DIP * 0.5;
    assert!(((bt.width - trash_right) - DOCK_PAD_X_DIP).abs() < 1e-4);
}

/// Generates a non-square tall (`128x256`) Recycle-Bin-style tapered wastebasket straight-alpha RGBA8
/// bitmap so tests prove non-square transparent icons stay centered at exact 1:1 aspect ratio.
fn make_tall_recycle_bin_rgba(w: u32, h: u32) -> Vec<u8> {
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
fn make_wide_terminal_rgba(w: u32, h: u32) -> Vec<u8> {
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

#[test]
fn dock_non_square_icons_pad_to_square_and_respect_capsule_padding_metrics() {
    // 1. Direct padding verification on tall (128x256) and wide (256x144) straight-alpha icons.
    let tall_raw = make_tall_recycle_bin_rgba(128, 256);
    let (tw, th, tall_sq) = pad_straight_rgba_to_square(128, 256, tall_raw.clone());
    assert_eq!((tw, th), (256, 256));
    assert_eq!(tall_sq.len(), 256 * 256 * 4);
    // Left [0..64) and right [192..256) padding margins must be 100% transparent.
    for y in 0..256usize {
        for x in 0..64usize {
            assert_eq!(&tall_sq[(y * 256 + x) * 4..][..4], &[0, 0, 0, 0]);
        }
        for x in 192..256usize {
            assert_eq!(&tall_sq[(y * 256 + x) * 4..][..4], &[0, 0, 0, 0]);
        }
    }

    let wide_raw = make_wide_terminal_rgba(256, 144);
    let (ww, wh, wide_sq) = pad_straight_rgba_to_square(256, 144, wide_raw.clone());
    assert_eq!((ww, wh), (256, 256));
    // Top [0..56) and bottom [200..256) padding margins must be 100% transparent.
    for x in 0..256usize {
        for y in 0..56usize {
            assert_eq!(&wide_sq[(y * 256 + x) * 4..][..4], &[0, 0, 0, 0]);
        }
        for y in 200..256usize {
            assert_eq!(&wide_sq[(y * 256 + x) * 4..][..4], &[0, 0, 0, 0]);
        }
    }

    // 2. Verify DockItemState + RecycleBinViewState normalize non-square inputs into square Pixels
    //    and exact presented capsule padding metrics (top=8, icon=44, dot_gap=4, dot=4, bottom=4, x=10).
    let mut items = demo_dock_items();
    let mut wide_item = DockItemState::with_straight_rgba("wide-term", "Terminal Wide", 256, 144, wide_raw);
    wide_item.is_running = true;
    assert_eq!(wide_item.icon.size(), (256, 256));
    items[3] = wide_item;

    let mut trash = RecycleBinViewState {
        is_empty: false,
        item_count: 4,
        locale: UiLocale::ZhCn,
        ..Default::default()
    };
    trash.set_straight_rgba(128, 256, tall_raw);
    assert!(trash.has_icon);
    assert_eq!(trash.icon.size(), (256, 256));

    let mut state = DockState::new(items, DockCallbacks::default(), (1000.0, DOCK_WINDOW_HEIGHT_DIP));
    state.set_recycle_bin(trash);

    let mut rt = Runtime::new(
        state,
        dock_view,
        (1000.0, DOCK_WINDOW_HEIGHT_DIP),
        Env::new(true, 2.0),
    );
    rt.poll = Some(dock_poll);
    rt.frame(0.0);

    let pill = rt.presented("dock-pill-bg").expect("dock-pill-bg").0;
    let first_img = rt.presented("dock-img-explorer").expect("first icon").0;
    let first_dot = rt.presented("dock-dot-explorer").expect("first dot").0;
    let wide_img = rt.presented("dock-img-wide-term").expect("wide icon").0;
    let trash_img = rt.presented("dock-img-recycle-bin").expect("trash icon").0;
    let divider = rt.presented("dock-divider").expect("divider").0;

    assert!((pill[3] - 64.0).abs() < 0.1, "pill height must be 64.0, got {}", pill[3]);
    assert!((first_img[2] - 44.0).abs() < 0.1 && (first_img[3] - 44.0).abs() < 0.1);
    assert!((wide_img[2] - 44.0).abs() < 0.1 && (wide_img[3] - 44.0).abs() < 0.1);
    assert!((trash_img[2] - 44.0).abs() < 0.1 && (trash_img[3] - 44.0).abs() < 0.1);

    // Exact vertical padding budget: top=8, icon=44, dot_gap=4, dot=4, bottom=4.
    let top_pad = first_img[1] - pill[1];
    let dot_gap = first_dot[1] - (first_img[1] + first_img[3]);
    let bot_pad = (pill[1] + pill[3]) - (first_dot[1] + first_dot[3]);
    assert!((top_pad - 8.0).abs() < 0.1, "expected 8.0 top pad, got {top_pad}");
    assert!((dot_gap - 4.0).abs() < 0.1, "expected 4.0 dot gap, got {dot_gap}");
    assert!((first_dot[2] - 4.0).abs() < 0.1 && (first_dot[3] - 4.0).abs() < 0.1);
    assert!((bot_pad - 4.0).abs() < 0.1, "expected 4.0 bottom pad, got {bot_pad}");

    // Symmetric horizontal end-cap padding = 10.0 DIP.
    let left_pad = first_img[0] - pill[0];
    let right_pad = (pill[0] + pill[2]) - (trash_img[0] + trash_img[2]);
    assert!((left_pad - 10.0).abs() < 0.1, "expected 10.0 left pad, got {left_pad}");
    assert!((right_pad - 10.0).abs() < 0.1, "expected 10.0 right pad, got {right_pad}");

    // Divider vertically centered on the 44x44 icons.
    let icon_cy = first_img[1] + first_img[3] * 0.5;
    let div_cy = divider[1] + divider[3] * 0.5;
    assert!((icon_cy - div_cy).abs() < 0.1, "divider not centered with icons: {div_cy} vs {icon_cy}");
}

#[test]
fn gaussian_fisheye_curve_and_divider_non_overlapping_spread() {
    assert!((gaussian_magnification(0.0) - DOCK_MAX_SCALE).abs() < 1e-5);
    let near = gaussian_magnification(50.0);
    let far = gaussian_magnification(100.0);
    assert!(near < DOCK_MAX_SCALE && near > far && far > 1.0);
    assert!((gaussian_magnification(200.0) - 1.0).abs() < 1e-5);

    let rest = compute_dock_fisheye(7, None);
    assert_eq!(rest.len(), 7);
    assert!(
        rest.iter()
            .all(|&(s, ox, oy)| s == 1.0 && ox == 0.0 && oy == 0.0)
    );

    let trash_cx = dock_slot_center_x(7, 7);
    let mag = compute_dock_fisheye_with_trash(7, Some(trash_cx));
    assert_eq!(mag.len(), 8);
    // Continuous analytical integral averages magnification across the slot span, peaking just
    // below the point maximum and strictly above every neighbor.
    assert!(
        mag[7].0 > 1.44 && mag[7].0 <= DOCK_MAX_SCALE + 1e-5,
        "hovered trash integral scale out of range: {}",
        mag[7].0
    );
    assert!(mag[7].0 > mag[6].0 && mag[6].0 > mag[5].0);

    let div_ox = dock_divider_offset_x(&mag, 7);
    let div_rest_left = DOCK_PAD_X_DIP
        + 7.0 * (DOCK_ICON_BASE_SIZE_DIP + DOCK_ICON_GAP_DIP)
        + (DOCK_DIVIDER_SIDE_MARGIN_DIP - DOCK_ICON_GAP_DIP);
    let div_shifted_left = div_rest_left + div_ox;

    let last_app_right =
        dock_slot_center_x(6, 7) + mag[6].1 + 0.5 * DOCK_ICON_BASE_SIZE_DIP * mag[6].0;
    let trash_left =
        dock_slot_center_x(7, 7) + mag[7].1 - 0.5 * DOCK_ICON_BASE_SIZE_DIP * mag[7].0;

    let left_gap = div_shifted_left - last_app_right;
    let right_gap = trash_left - (div_shifted_left + DOCK_DIVIDER_WIDTH_DIP);
    assert!(
        left_gap > DOCK_DIVIDER_SIDE_MARGIN_DIP - 0.5 && right_gap > DOCK_DIVIDER_SIDE_MARGIN_DIP - 0.5,
        "divider must keep clean positive clearance on both sides under continuous integral: left={left_gap}, right={right_gap}"
    );
    assert!(
        (left_gap - right_gap).abs() < 2.5,
        "divider must stay centered inside its continuously expanded channel: left={left_gap}, right={right_gap}"
    );
}

#[test]
fn dock_click_context_anchor_recycle_bin_i18n_and_autohide_spring() {
    let clicked = Arc::new(Mutex::new(Vec::<String>::new()));
    let sec_clicked = Arc::new(Mutex::new(Vec::<(String, f32)>::new()));
    let trash_clicked = Arc::new(Mutex::new(Vec::<(bool, f32)>::new()));
    let bounds_log = Arc::new(Mutex::new(Vec::<DockBoundsDip>::new()));

    let clicked_cb = clicked.clone();
    let sec_cb = sec_clicked.clone();
    let trash_cb = trash_clicked.clone();
    let bounds_cb = bounds_log.clone();

    let callbacks = DockCallbacks {
        on_click_app: Some(Arc::new(move |id| {
            clicked_cb.lock().unwrap().push(id.to_string());
        })),
        on_secondary_click_app: Some(Arc::new(move |id, anchor_x| {
            sec_cb.lock().unwrap().push((id.to_string(), anchor_x));
        })),
        on_recycle_bin_click: Some(Arc::new(move |is_right, anchor_x| {
            trash_cb.lock().unwrap().push((is_right, anchor_x));
        })),
        on_bounds_changed: Some(Arc::new(move |b| {
            bounds_cb.lock().unwrap().push(b);
        })),
        ..Default::default()
    };

    let mut state = DockState::new(demo_dock_items(), callbacks, (1000.0, DOCK_WINDOW_HEIGHT_DIP));
    state.set_recycle_bin(RecycleBinViewState {
        is_empty: false,
        item_count: 3,
        locale: UiLocale::ZhCn,
        ..Default::default()
    });

    let mut spec = AppSpec::new(
        "Dock Test",
        (1000.0, DOCK_WINDOW_HEIGHT_DIP),
        DockState::default,
        dock_view,
    );
    spec.poll = Some(dock_poll);
    let mut rt =
        App::new(spec).headless_runtime((1000.0, DOCK_WINDOW_HEIGHT_DIP), Env::new(true, 2.0));
    rt.state = state;
    rt.frame(0.0);

    let (nx, ny) = rt.find("dock-btn-notes").expect("find notes dock button");
    rt.pointer_down(nx, ny);
    rt.pointer_up(nx, ny);
    rt.frame(1.0 / 60.0);
    assert_eq!(clicked.lock().unwrap().as_slice(), &["notes"]);
    assert!(
        !rt.state.has_active_bounce(),
        "UI press must defer launch bounce to shell-app on_cold_launch"
    );
    let notes_idx = rt
        .state
        .find_live_app_index("notes")
        .expect("notes live index");
    rt.state.trigger_launch_bounce(notes_idx);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.has_active_bounce());

    let (cx, cy) = rt.find("dock-btn-cursor").expect("find cursor dock button");
    rt.pointer_move(cx, cy);
    for _ in 0..45 {
        rt.frame(1.0 / 60.0);
    }
    let (cx_settled, cy_settled) = rt.find("dock-btn-cursor").expect("find settled cursor btn");
    rt.secondary_down(cx_settled, cy_settled);
    rt.secondary_up(cx_settled, cy_settled);
    rt.frame(1.0 / 60.0);
    let sec = sec_clicked.lock().unwrap().clone();
    assert_eq!(sec.len(), 1);
    assert_eq!(sec[0].0, "cursor");
    assert!((sec[0].1 - cx_settled).abs() < 2.0);

    // Hover Recycle Bin: verifies localized Chinese tooltip + live switch to English!
    let (rx, ry) = rt.find("dock-btn-recycle-bin").expect("find recycle bin");
    rt.pointer_move(rx, ry);
    for _ in 0..45 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.state.recycle_bin.tooltip_text(), "废纸篓（3 项）");
    rt.state.set_locale(UiLocale::EnUs);
    assert_eq!(rt.state.recycle_bin.tooltip_text(), "Trash (3 items)");

    let (rx_settled, ry_settled) = rt
        .find("dock-btn-recycle-bin")
        .expect("find settled recycle bin");
    rt.pointer_down(rx_settled, ry_settled);
    rt.pointer_up(rx_settled, ry_settled);
    rt.frame(1.0 / 60.0);
    rt.secondary_down(rx_settled, ry_settled);
    rt.secondary_up(rx_settled, ry_settled);
    rt.frame(1.0 / 60.0);
    let tc = trash_clicked.lock().unwrap().clone();
    assert_eq!(tc.len(), 2);
    assert!(!tc[0].0);
    assert!(tc[1].0);

    let rest_y = rt.state.current_resting_bounds().y;
    bounds_log.lock().unwrap().clear();
    rt.state.set_auto_hidden(true);
    for _ in 0..45 {
        rt.frame(1.0 / 60.0);
    }
    let hidden_bounds = rt.state.current_animated_bounds();
    assert!((hidden_bounds.y - (rest_y + DOCK_AUTO_HIDE_OFFSET_Y_DIP)).abs() < 0.25);
    assert!(bounds_log.lock().unwrap().len() >= 5);

    rt.state.set_auto_hidden(false);
    for _ in 0..45 {
        rt.frame(1.0 / 60.0);
    }
    assert!((rt.state.current_animated_bounds().y - rest_y).abs() < 0.25);
}

#[test]
fn dock_running_dots_stay_on_baseline_outer_hover_persists_and_pill_springs_incrementally() {
    let bounds_log = Arc::new(Mutex::new(Vec::<DockBoundsDip>::new()));
    let bounds_cb = bounds_log.clone();
    let callbacks = DockCallbacks {
        on_bounds_changed: Some(Arc::new(move |b| {
            bounds_cb.lock().unwrap().push(b);
        })),
        ..Default::default()
    };
    let state = DockState::new(demo_dock_items(), callbacks, (1000.0, DOCK_WINDOW_HEIGHT_DIP));
    let mut rt = Runtime::new(
        state,
        dock_view,
        (1000.0, DOCK_WINDOW_HEIGHT_DIP),
        Env::new(true, 2.0),
    );
    rt.poll = Some(dock_poll);
    rt.frame(0.0);

    let rest_bounds = rt.state.current_resting_bounds();
    let dot_rest_y = rt.presented("dock-dot-terminal").expect("terminal dot").0[1];
    bounds_log.lock().unwrap().clear();

    let (tx, ty) = rt.find("dock-btn-terminal").expect("find terminal icon");
    rt.pointer_move(tx, ty);
    for _ in 0..45 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.state.hovered_index, Some(3));
    assert!(!rt.state.is_pill_animating());

    let log = bounds_log.lock().unwrap().clone();
    assert!(log.len() >= 5);
    assert!(log.first().unwrap().width < log.last().unwrap().width - 10.0);
    assert!(log.last().unwrap().width > rest_bounds.width + 30.0);

    for key in [
        "dock-dot-explorer",
        "dock-dot-cursor",
        "dock-dot-edge",
        "dock-dot-terminal",
        "dock-dot-music",
    ] {
        let dot_y = rt.presented(key).expect(key).0[1];
        assert!(
            (dot_y - dot_rest_y).abs() < 0.05,
            "dot {key} lifted off baseline: rest={dot_rest_y}, hovered={dot_y}"
        );
    }

    let expanded_left_x = log.last().unwrap().x + 6.0;
    assert!(expanded_left_x < rest_bounds.x);
    rt.pointer_move(expanded_left_x, ty);
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.state.hovered_index, Some(0));

    rt.pointer_move(10.0, 10.0);
    for _ in 0..45 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.state.hovered_index, None);
    assert!((rt.state.current_animated_bounds().width - rest_bounds.width).abs() < 0.2);
}

#[test]
fn menubar_icon_only_right_cluster_tray_and_i18n() {
    let triggers = Arc::new(Mutex::new(Vec::<MenuBarPopoverTrigger>::new()));
    let tray_events = Arc::new(Mutex::new(Vec::<(String, TrayClickEvent)>::new()));

    let t_cb = triggers.clone();
    let tr_cb = tray_events.clone();

    let state = MenuBarState {
        active_app_name: "Cursor".to_string(),
        active_window_title: "shell-ui — menubar.rs".to_string(),
        active_trigger: None,
        tray_items: demo_tray_items(),
        tray_expanded: false,
        volume_percent: 60,
        is_muted: true,
        battery_percent: Some(88),
        is_charging: true,
        memory_percent: 42,
        clock_text: "11月26日 周四 10:31".to_string(),
        dark: true,
        locale: UiLocale::ZhCn,
        callbacks: MenuBarCallbacks {
            on_popover_trigger: Some(Arc::new(move |ev| t_cb.lock().unwrap().push(ev))),
            on_tray_click: Some(Arc::new(move |id, ev| {
                tr_cb.lock().unwrap().push((id.to_string(), ev))
            })),
            ..Default::default()
        },
        ..Default::default()
    };

    let mut rt = Runtime::new(
        state,
        menubar_view,
        (1440.0, MENUBAR_HEIGHT_DIP),
        Env::new(true, 2.0),
    );
    rt.poll = Some(menubar_poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);

    // Verify standalone Volume & MEM buttons are absent and Battery sits left of 28x25 Control Center.
    assert!(rt.find("menubar-volume").is_none());
    assert!(rt.find("menubar-volume-text").is_none());
    assert!(rt.find("menubar-mem").is_none());
    let batt_rect = rt.presented("menubar-battery").expect("battery rect").0;
    let cc_rect = rt
        .presented("menubar-control-center")
        .expect("cc rect")
        .0;
    assert!(
        (cc_rect[0] - (batt_rect[0] + batt_rect[2])).abs() < 0.1,
        "battery must sit immediately left of Control Center: batt={batt_rect:?}, cc={cc_rect:?}"
    );
    assert!(
        (cc_rect[2] - 28.0).abs() < 0.1
            && (cc_rect[3] - MENUBAR_SELECTION_CAPSULE_HEIGHT_DIP).abs() < 0.1
    );

    for key in [
        "menubar-shell-btn",
        "menubar-item-Window",
        "menubar-item-Workspace",
        "menubar-control-center",
        "menubar-clock",
    ] {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("find {key}"));
        if key == "menubar-clock" {
            assert!(rt.state.is_clock_hit_dip(x, y));
        }
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
    }
    assert!(
        triggers.lock().unwrap().is_empty(),
        "MenuBar popover triggers must be driven single-channel via Win32 MenuSessionFsm"
    );

    // Chevron expands >6 tray items.
    assert!(rt.find("menubar-tray-item-onedrive").is_none());
    let (cx, cy) = rt.find("menubar-tray-chevron").expect("find tray chevron");
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.state.tray_expanded);
    let (ox, oy) = rt
        .find("menubar-tray-item-onedrive")
        .expect("onedrive now visible");
    rt.pointer_down(ox, oy);
    rt.pointer_up(ox, oy);
    rt.frame(1.0 / 60.0);
    rt.secondary_down(ox, oy);
    rt.secondary_up(ox, oy);
    rt.frame(1.0 / 60.0);
    let te = tray_events.lock().unwrap().clone();
    assert_eq!(te[0], ("onedrive".to_string(), TrayClickEvent::LeftClick));
    assert_eq!(te[1], ("onedrive".to_string(), TrayClickEvent::RightClick));
}

#[test]
fn menubar_21_tray_icons_promoted_collapsed_and_expanded_overflow_guard() {
    // Build 21 tray icons: 15 unpromoted overflow icons [0..15] + 6 promoted icons at the tail [15..21]
    // (matching `UiIconStore::build_tray_items`'s reversed tail-promoted order).
    let mut tray_21 = Vec::with_capacity(21);
    for i in 0..15 {
        tray_21.push(TrayIconViewItem::new(
            format!("overflow-{i}"),
            format!("Overflow App {i}"),
        ));
    }
    for p in 0..6 {
        tray_21.push(TrayIconViewItem::new(
            format!("promoted-{p}"),
            format!("Promoted App {p}"),
        ));
    }

    for &bar_w in &[1280.0_f32, 1706.0_f32] {
        let state = MenuBarState {
            active_app_name: "Cursor".to_string(),
            active_window_title: "very_long_workspace_window_title_that_must_never_collide.rs"
                .to_string(),
            active_trigger: None,
            tray_items: tray_21.clone(),
            tray_expanded: false,
            volume_percent: 68,
            is_muted: false,
            battery_percent: Some(92),
            is_charging: true,
            memory_percent: 35,
            clock_text: "11月26日 周四 10:31".to_string(),
            dark: true,
            locale: UiLocale::ZhCn,
            ..Default::default()
        };

        let mut rt = Runtime::new(
            state,
            menubar_view,
            (bar_w, MENUBAR_HEIGHT_DIP),
            Env::new(true, 1.5),
        );
        rt.poll = Some(menubar_poll);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        assert!(
            (rt.state.window_width_dip - bar_w).abs() < 0.5,
            "on_layout must record window_width_dip={bar_w}, got {}",
            rt.state.window_width_dip
        );

        // 1. Collapsed: exact 6 promoted tail icons shown, 0..15 hidden!
        for i in 0..15 {
            assert!(
                rt.find(&format!("menubar-tray-item-overflow-{i}"))
                    .is_none(),
                "overflow-{i} should be collapsed on {bar_w}"
            );
        }
        for p in 0..6 {
            assert!(
                rt.find(&format!("menubar-tray-item-promoted-{p}"))
                    .is_some(),
                "promoted-{p} must be visible when collapsed on {bar_w}"
            );
        }

        // 2. Click `[ < ]` chevron to expand on `bar_w` (`1280.0` and `1706.0`) -> zero overlap!
        let (cx, cy) = rt.find("menubar-tray-chevron").expect("find chevron");
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.state.tray_expanded);

        let shell_rect = rt.presented("menubar-shell-btn").expect("shell btn").0;
        let app_rect = rt.presented("menubar-app-name").expect("app name").0;
        let win_rect = rt.presented("menubar-item-Window").expect("window btn").0;
        let ws_rect = rt
            .presented("menubar-item-Workspace")
            .expect("workspace btn")
            .0;
        let left_rect = rt.presented("menubar-left").expect("left cluster").0;
        let right_rect = rt.presented("menubar-right").expect("right cluster").0;

        assert!(shell_rect[2] >= 20.0 && app_rect[2] >= 30.0 && win_rect[2] >= 30.0 && ws_rect[2] >= 40.0);
        let workspace_right = ws_rect[0] + ws_rect[2];
        let left_cluster_right = left_rect[0] + left_rect[2];
        let right_cluster_left = right_rect[0];
        assert!(
            workspace_right <= right_cluster_left,
            "bar_w={bar_w}: workspace_right ({workspace_right}) overlapped right_cluster_left ({right_cluster_left})"
        );
        assert!(
            left_cluster_right <= right_cluster_left,
            "bar_w={bar_w}: left_cluster_right ({left_cluster_right}) overlapped right_cluster_left ({right_cluster_left})"
        );

        // Promoted icons remain visible when expanded too.
        for p in 0..6 {
            assert!(
                rt.find(&format!("menubar-tray-item-promoted-{p}"))
                    .is_some()
            );
        }
    }

    // 3. Stress-test 35 tray icons already expanded on a narrow 1280 DIP bar from frame 0 -> capped cleanly!
    let mut tray_35 = Vec::with_capacity(35);
    for i in 0..29 {
        tray_35.push(TrayIconViewItem::new(format!("ov-{i}"), format!("Ov {i}")));
    }
    for p in 0..6 {
        tray_35.push(TrayIconViewItem::new(format!("pr-{p}"), format!("Pr {p}")));
    }
    let narrow_expanded = MenuBarState {
        active_app_name: "Microsoft Edge".to_string(),
        active_window_title: "Super long document title in narrow 1280 DIP window".to_string(),
        tray_items: tray_35,
        tray_expanded: true,
        battery_percent: Some(100),
        is_charging: true,
        ..Default::default()
    };
    let mut rt_narrow = Runtime::new(
        narrow_expanded,
        menubar_view,
        (1280.0, MENUBAR_HEIGHT_DIP),
        Env::new(true, 1.5),
    );
    rt_narrow.frame(0.0);
    let ws_r = rt_narrow
        .presented("menubar-item-Workspace")
        .expect("ws")
        .0;
    let right_r = rt_narrow.presented("menubar-right").expect("right").0;
    assert!(ws_r[0] + ws_r[2] <= right_r[0]);
    assert!(rt_narrow.find("menubar-tray-item-ov-0").is_none());
    assert!(rt_narrow.find("menubar-tray-item-pr-5").is_some());
}

#[test]
fn popover_bento_control_center_exact_geometry_slider_and_locale_switch() {
    let menu_actions = Arc::new(Mutex::new(Vec::<String>::new()));
    let volumes = Arc::new(Mutex::new(Vec::<u8>::new()));
    let locales = Arc::new(Mutex::new(Vec::<UiLocale>::new()));
    let flags = Arc::new(Mutex::new(Vec::<&'static str>::new()));

    let m_cb = menu_actions.clone();
    let v_cb = volumes.clone();
    let l_cb = locales.clone();
    let f1 = flags.clone();
    let f2 = flags.clone();
    let f3 = flags.clone();

    let callbacks = PopoverCallbacks {
        on_menu_action: Some(Arc::new(move |id| m_cb.lock().unwrap().push(id.to_string()))),
        on_volume_change: Some(Arc::new(move |v| v_cb.lock().unwrap().push(v))),
        on_set_locale: Some(Arc::new(move |loc| l_cb.lock().unwrap().push(loc))),
        on_toggle_autohide: Some(Arc::new(move || f1.lock().unwrap().push("autohide"))),
        on_media_play_pause: Some(Arc::new(move || f2.lock().unwrap().push("play_pause"))),
        on_dismiss: Some(Arc::new(move || f3.lock().unwrap().push("dismiss"))),
        ..Default::default()
    };

    let cc_content = PopoverContent::ControlCenter(ControlCenterState {
        volume_percent: 0,
        is_muted: true,
        media_title: Some("we never beat".to_string()),
        media_artist: Some("秋落雨".to_string()),
        media_is_playing: false,
        cpu_percent: 2,
        memory_percent: 31,
        dock_auto_hide: true,
        desktop_icons_visible: false,
        locale: UiLocale::ZhCn,
        ..Default::default()
    });
    assert_eq!(popover_corner_radius_dip(&cc_content), POPOVER_CORNER_RADIUS_DIP);
    assert_eq!(POPOVER_CORNER_RADIUS_DIP, 20.0);

    let (cc_w, cc_h) = compute_popover_size_dip(&cc_content);
    assert_eq!(cc_w, CONTROL_CENTER_WIDTH_DIP);
    assert_eq!(cc_w, 320.0);
    assert_eq!(cc_h, CONTROL_CENTER_TOTAL_HEIGHT_DIP);
    assert_eq!(cc_h, 462.0);

    let mut state = PopoverState::new(cc_content.clone(), callbacks);
    state.open(cc_content);

    let mut rt = Runtime::new(state, popover_view, (cc_w, cc_h), Env::new(true, 2.0));
    rt.frame(0.0);
    for _ in 0..45 {
        rt.frame(1.0 / 60.0);
    }

    // 1. Exact pixel-budget verification: symmetric 10.0 DIP padding on all 4 sides, zero clipping/slack!
    let row1_rect = rt.presented("cc-bento-row1").expect("row1").0;
    let footer_rect = rt.presented("cc-footer-row").expect("footer").0;
    assert!(
        (row1_rect[0] - CC_PAD_DIP).abs() < 0.1 && (row1_rect[1] - CC_PAD_DIP).abs() < 0.1,
        "expected top-left inset ({CC_PAD_DIP}, {CC_PAD_DIP}), got ({}, {})",
        row1_rect[0],
        row1_rect[1]
    );
    assert!(
        ((row1_rect[0] + row1_rect[2]) - (cc_w - CC_PAD_DIP)).abs() < 0.1,
        "expected right edge {}, got {}",
        cc_w - CC_PAD_DIP,
        row1_rect[0] + row1_rect[2]
    );
    assert!(
        ((footer_rect[1] + footer_rect[3]) - (cc_h - CC_PAD_DIP)).abs() < 0.1,
        "expected bottom edge {} (cc_h - {CC_PAD_DIP}), got {}",
        cc_h - CC_PAD_DIP,
        footer_rect[1] + footer_rect[3]
    );

    // 2. At 0% volume, 20x20 thumb is concentrically inset 2.0 DIP inside left rounded cap!
    let slider_rect = rt.presented("cc-volume-slider").expect("slider").0;
    let thumb0_rect = rt.presented("cc-volume-thumb").expect("thumb at 0%").0;
    assert!(
        (thumb0_rect[0] - (slider_rect[0] + 2.0)).abs() < 0.1,
        "thumb at 0% poked out: thumb_x={} slider_x={}",
        thumb0_rect[0],
        slider_rect[0]
    );

    // 3. Drag volume slider to right end -> 100% thumb stays 2.0 DIP inside right rounded cap!
    let (sx, sy) = rt.find("cc-volume-slider").expect("find slider");
    rt.pointer_down(sx + 60.0, sy);
    rt.pointer_move(sx + 150.0, sy);
    rt.pointer_up(sx + 150.0, sy);
    rt.frame(1.0 / 60.0);
    assert_eq!(*volumes.lock().unwrap().last().unwrap(), 100);
    let thumb100_rect = rt.presented("cc-volume-thumb").expect("thumb at 100%").0;
    assert!(
        ((thumb100_rect[0] + thumb100_rect[2]) - (slider_rect[0] + slider_rect[2] - 2.0)).abs()
            < 0.1,
        "thumb at 100% poked out: thumb_right={} slider_right={}",
        thumb100_rect[0] + thumb100_rect[2],
        slider_rect[0] + slider_rect[2]
    );

    // 4. Click Play/Pause, Auto-Hide, and Language Switch (`EN` -> `中文`)!
    let (px, py) = rt.find("cc-media-play-pause").expect("find play/pause");
    rt.pointer_down(px, py);
    rt.pointer_up(px, py);
    let (ax, ay) = rt.find("cc-toggle-autohide").expect("find autohide");
    rt.pointer_down(ax, ay);
    rt.pointer_up(ax, ay);
    let (ex, ey) = rt.find("cc-lang-en").expect("find EN segment");
    rt.pointer_down(ex, ey);
    rt.pointer_up(ex, ey);
    rt.frame(1.0 / 60.0);

    assert!(flags.lock().unwrap().contains(&"play_pause"));
    assert!(flags.lock().unwrap().contains(&"autohide"));
    assert_eq!(locales.lock().unwrap().as_slice(), &[UiLocale::EnUs]);
    assert_eq!(rt.state.locale, UiLocale::EnUs);

    let (zx, zy) = rt.find("cc-lang-zh").expect("find ZH segment");
    rt.pointer_down(zx, zy);
    rt.pointer_up(zx, zy);
    rt.frame(1.0 / 60.0);
    assert_eq!(
        locales.lock().unwrap().as_slice(),
        &[UiLocale::EnUs, UiLocale::ZhCn]
    );

    // 5. Dropdown menu corner radius = 11.0 & confirmation flash + click dispatch.
    let menu_content = PopoverContent::Menu {
        title: Some("窗口".to_string()),
        items: build_window_menu_items(UiLocale::ZhCn, true, true),
    };
    assert_eq!(
        popover_corner_radius_dip(&menu_content),
        POPOVER_MENU_CORNER_RADIUS_DIP
    );
    let (mw, mh) = compute_popover_size_dip(&menu_content);
    assert!((POPOVER_MENU_MIN_WIDTH_DIP..=POPOVER_MENU_MAX_WIDTH_DIP).contains(&mw));
    let mut menu_state = PopoverState::new(menu_content.clone(), rt.state.callbacks.clone());
    menu_state.open(menu_content);
    let mut menu_rt = Runtime::new(menu_state, popover_view, (mw, mh), Env::new(true, 2.0));
    menu_rt.poll = Some(popover_poll);
    menu_rt.frame(0.0);
    for _ in 0..45 {
        menu_rt.frame(1.0 / 60.0);
    }
    let (fx, fy) = menu_rt
        .find("popover-item-win:force_quit")
        .expect("find force quit");
    menu_rt.pointer_down(fx, fy);
    menu_rt.pointer_up(fx, fy);
    for _ in 0..20 {
        menu_rt.frame(1.0 / 60.0);
    }
    assert_eq!(menu_actions.lock().unwrap().as_slice(), &["win:force_quit"]);

    // 6. AboutPc sizing sanity.
    let about_content = PopoverContent::AboutPc(AboutPcState::default());
    assert_eq!(popover_corner_radius_dip(&about_content), 20.0);
    let (aw, ah) = compute_popover_size_dip(&about_content);
    assert_eq!((aw, ah), (336.0, 264.0));
}

#[test]
fn spotlight_keyboard_navigation_calculator_i18n_and_dynamic_height() {
    let activated = Arc::new(Mutex::new(Vec::<String>::new()));
    let copied = Arc::new(Mutex::new(Vec::<String>::new()));
    let dismissed = Arc::new(Mutex::new(0usize));

    let a_cb = activated.clone();
    let c_cb = copied.clone();
    let d_cb = dismissed.clone();

    let mut state = SpotlightState::new(SpotlightCallbacks {
        on_activate_result: Some(Arc::new(move |id| a_cb.lock().unwrap().push(id.to_string()))),
        on_copy_calculator: Some(Arc::new(move |v| c_cb.lock().unwrap().push(v.to_string()))),
        on_dismiss: Some(Arc::new(move || *d_cb.lock().unwrap() += 1)),
        ..Default::default()
    });
    assert_eq!(state.locale, UiLocale::ZhCn);

    let empty_h = compute_spotlight_height_dip(&state);
    assert!((empty_h - (SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP + 2.0)).abs() < 0.1);

    state.set_query("24 * 24");
    state.set_results(Vec::new(), Some("576".to_string()));
    let calc_only_h = compute_spotlight_height_dip(&state);
    assert!(calc_only_h > empty_h + 40.0);

    let results = vec![
        SpotlightResultItem::new("calc", "计算器", "应用程序"),
        SpotlightResultItem::new("cursor", "Cursor", "打开的窗口"),
        SpotlightResultItem::new("lock", "锁定屏幕", "系统命令"),
    ];
    state.set_results(results, Some("576".to_string()));
    let full_h = compute_spotlight_height_dip(&state);
    assert!(full_h > calc_only_h + 100.0);

    let mut rt = Runtime::new(
        state,
        spotlight_view,
        (SPOTLIGHT_WIDTH_DIP, full_h),
        Env::new(true, 2.0),
    );
    rt.frame(0.0);

    // Calculator matches -> Down enters Result(0), second Down moves to Result(1) ("cursor").
    rt.key(KeyEvent::from(Key::Down));
    rt.frame(1.0 / 60.0);
    rt.key(KeyEvent::from(Key::Down));
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.selected_index, 1);

    rt.key(KeyEvent::from(Key::Enter));
    rt.frame(1.0 / 60.0);
    assert_eq!(activated.lock().unwrap().as_slice(), &["cursor"]);

    let (cx, cy) = rt.find("spotlight-calc-row").expect("find calc banner");
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(1.0 / 60.0);
    assert_eq!(copied.lock().unwrap().as_slice(), &["576"]);

    rt.key(KeyEvent::from(Key::Escape));
    rt.frame(1.0 / 60.0);
    assert_eq!(*dismissed.lock().unwrap(), 1);
}

fn hstack_rgba(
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

fn vstack_rgba(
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

#[test]
fn render_phase3_gpu_snapshots() {
    let Some(gpu) = Gpu::test_headless() else {
        eprintln!("shell-ui: skipping GPU snapshots (no headless GPU adapter)");
        return;
    };
    let out_dir = snapshot_output_dir("shell-ui-snapshots");
    let scale = 2.0_f32;
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);

    // =========================================================================
    // 1. p3_control_center_zh_dark.png
    //    Direct 1-to-1 comparison against user's Image 2 (`media_1795660320342_b6f9a746.jpg`):
    //    Top-right slice of dark Windows 11 screen with clean Chinese MenuBar +
    //    Sequoia Bento Control Center (`we never beat` / `秋落雨`, `CPU 2%`, `MEM 31%`).
    // =========================================================================
    {
        let cc_content = PopoverContent::ControlCenter(ControlCenterState {
            volume_percent: 68,
            is_muted: false,
            media_title: Some("we never beat".to_string()),
            media_artist: Some("秋落雨".to_string()),
            media_is_playing: false,
            cpu_percent: 2,
            memory_percent: 31,
            dock_auto_hide: true,
            desktop_icons_visible: false,
            locale: UiLocale::ZhCn,
            ..Default::default()
        });
        let (_, ch) = compute_popover_size_dip(&cc_content);

        let scene_w = 392.0_f32;
        let pw = (scene_w * scale) as u32;

        // Render full 1440 DIP MenuBar and crop rightmost 392 DIP (matching Image 2's top-right screen crop!)
        let full_bar_w_dip = 1440.0_f32;
        let full_bar_w_px = (full_bar_w_dip * scale) as u32;
        let bar_h_px = (MENUBAR_HEIGHT_DIP * scale) as u32;
        let bar_state = MenuBarState {
            active_app_name: "Cursor".to_string(),
            active_window_title: "rune-mac-shell".to_string(),
            active_trigger: Some(MenuBarTriggerKind::ControlCenter),
            tray_items: demo_tray_items(),
            tray_expanded: false,
            volume_percent: 68,
            is_muted: false,
            battery_percent: None,
            is_charging: false,
            memory_percent: 31,
            clock_text: "11月26日 周四 10:31".to_string(),
            dark: true,
            backdrop_mode: MenuBarBackdropMode::FrostedBar,
            locale: UiLocale::ZhCn,
            ..Default::default()
        };
        let bar_view = |s: &MenuBarState, cx: &mut Cx<MenuBarState>| {
            el().w_full()
                .h_full()
                .child(dark_app_backdrop())
                .child(menubar_view(s, cx))
        };
        let mut bar_rt = Runtime::new(
            bar_state,
            bar_view,
            (full_bar_w_dip, MENUBAR_HEIGHT_DIP),
            Env::new(true, scale),
        );
        let bar_target = Offscreen::new(&gpu.device, full_bar_w_px, bar_h_px);
        bar_rt.frame(0.0);
        macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &bar_target, &mut bar_rt);
        let full_bar_px = bar_target.read(&gpu.device);
        let mut bar_px = Vec::with_capacity((pw * bar_h_px * 4) as usize);
        let x_offset = (full_bar_w_px - pw) as usize;
        for y in 0..bar_h_px as usize {
            let row_start = (y * full_bar_w_px as usize + x_offset) * 4;
            bar_px.extend_from_slice(&full_bar_px[row_start..row_start + (pw as usize) * 4]);
        }

        // Below MenuBar: Control Center anchored at `right = 8 DIP`, `top = 6 DIP` over dark app screen
        let body_h_dip = 6.0 + ch + 20.0;
        let body_h_px = (body_h_dip * scale) as u32;
        let mut pop_state = PopoverState::new(cc_content, PopoverCallbacks::default());
        pop_state.snap_open_settled();

        fn dark_cc_view(s: &PopoverState, cx: &mut Cx<PopoverState>) -> El {
            let (cw, ch) = s.size_dip();
            let radius = s.corner_radius_dip();
            let cc_x = 392.0 - 8.0 - cw;
            el().w_full()
                .h_full()
                .child(dark_app_backdrop())
                .child(simulated_host_backdrop(cc_x, 6.0, cw, ch, radius, true))
                // Tight `(cw, ch)` PopoverWindow box — proves ZERO rectangular HWND shadow halo!
                .child(
                    el().absolute(cc_x, 6.0)
                        .size(cw, ch)
                        .child(popover_view(s, cx)),
                )
        }
        let mut pop_rt = Runtime::new(
            pop_state,
            dark_cc_view,
            (scene_w, body_h_dip),
            Env::new(true, scale),
        );
        let pop_target = Offscreen::new(&gpu.device, pw, body_h_px);
        pop_rt.frame(0.0);
        macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &pop_target, &mut pop_rt);
        let pop_px = pop_target.read(&gpu.device);

        let (out_w, out_h, combined) =
            vstack_rgba(&bar_px, pw, bar_h_px, &pop_px, body_h_px, 0, [9, 10, 14, 255]);
        write_png(
            &out_dir.join("p3_control_center_zh_dark.png"),
            out_w,
            out_h,
            &combined,
        );
    }

    // =========================================================================
    // 2. p3_control_center_en_wallpaper.png
    //    English Control Center over colorful Sequoia wallpaper:
    //    Left: Unmuted 72% + Playing ("Midnight City"), Right: Muted (72% dimmed fill) + Not Playing!
    // =========================================================================
    {
        fn wall_pop_view(s: &PopoverState, cx: &mut Cx<PopoverState>) -> El {
            const PAD: f32 = 22.0;
            let (cw, ch) = s.size_dip();
            let radius = s.corner_radius_dip();
            el().w_full()
                .h_full()
                .child(wallpaper_backdrop())
                .child(simulated_host_backdrop(PAD, PAD, cw, ch, radius, false))
                .child(
                    el().absolute(PAD, PAD)
                        .size(cw, ch)
                        .child(popover_view(s, cx)),
                )
        }

        let render_cc_panel = |renderer: &mut Renderer, state: ControlCenterState| -> (u32, u32, Vec<u8>) {
            let content = PopoverContent::ControlCenter(state);
            let (cw, ch) = compute_popover_size_dip(&content);
            const PAD: f32 = 22.0;
            let (w_dip, h_dip) = (cw + PAD * 2.0, ch + PAD * 2.0);
            let (pw, ph) = ((w_dip * scale) as u32, (h_dip * scale) as u32);
            let mut pop = PopoverState::new(content, PopoverCallbacks::default());
            pop.snap_open_settled();
            let mut rt = Runtime::new(pop, wall_pop_view, (w_dip, h_dip), Env::new(true, scale));
            let target = Offscreen::new(&gpu.device, pw, ph);
            rt.frame(0.0);
            macos_optical::render_runtime_to_offscreen(renderer, &gpu.device, &gpu.queue, &target, &mut rt);
            (pw, ph, target.read(&gpu.device))
        };

        let (lw, lh, left_px) = render_cc_panel(
            &mut renderer,
            ControlCenterState {
                volume_percent: 72,
                is_muted: false,
                media_title: Some("Midnight City".to_string()),
                media_artist: Some("M83 — Hurry Up, We're Dreaming".to_string()),
                media_is_playing: true,
                cpu_percent: 18,
                memory_percent: 42,
                dock_auto_hide: true,
                desktop_icons_visible: true,
                locale: UiLocale::EnUs,
                ..Default::default()
            },
        );
        let (rw, rh, right_px) = render_cc_panel(
            &mut renderer,
            ControlCenterState {
                volume_percent: 0,
                is_muted: true,
                media_title: None,
                media_artist: None,
                media_is_playing: false,
                cpu_percent: 6,
                memory_percent: 38,
                dock_auto_hide: false,
                desktop_icons_visible: false,
                locale: UiLocale::EnUs,
                ..Default::default()
            },
        );

        let (out_w, out_h, combined) =
            hstack_rgba((lw, lh, &left_px), (rw, rh, &right_px), 6, [18, 20, 28, 255]);
        write_png(
            &out_dir.join("p3_control_center_en_wallpaper.png"),
            out_w,
            out_h,
            &combined,
        );
    }

    // =========================================================================
    // 3. p3_menubar_zh.png
    //    Clean macOS MenuBar (`1440x28` @ 2x) stacked:
    //    Top = Chinese MenuBar over dark app backdrop (muted icon tint, zero grey boxes!)
    //    Bottom = Chinese MenuBar over Sequoia wallpaper (unmuted + battery, zero grey boxes!)
    // =========================================================================
    {
        let (w_dip, h_dip) = (1440.0_f32, MENUBAR_HEIGHT_DIP);
        let (pw, ph) = ((w_dip * scale) as u32, (h_dip * scale) as u32);
        let target = Offscreen::new(&gpu.device, pw, ph);

        let dark_bar = MenuBarState {
            active_app_name: "Cursor".to_string(),
            active_window_title: "rune-mac-shell — popover.rs".to_string(),
            active_trigger: None,
            tray_items: demo_tray_items(),
            tray_expanded: false,
            volume_percent: 68,
            is_muted: true,
            battery_percent: None,
            is_charging: false,
            memory_percent: 31,
            clock_text: "11月26日 周四 10:31".to_string(),
            dark: true,
            locale: UiLocale::ZhCn,
            ..Default::default()
        };
        let dark_view = |s: &MenuBarState, cx: &mut Cx<MenuBarState>| {
            el().w_full()
                .h_full()
                .child(dark_app_backdrop())
                .child(menubar_view(s, cx))
        };
        let mut rt_dark = Runtime::new(dark_bar, dark_view, (w_dip, h_dip), Env::new(true, scale));
        rt_dark.frame(0.0);
        macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt_dark);
        let top_px = target.read(&gpu.device);

        let wall_bar = MenuBarState {
            active_app_name: String::new(), // Renders localized "桌面"
            active_window_title: String::new(),
            active_trigger: Some(MenuBarTriggerKind::WindowMenu),
            tray_items: demo_tray_items(),
            tray_expanded: false,
            volume_percent: 72,
            is_muted: false,
            battery_percent: Some(88),
            is_charging: true,
            memory_percent: 31,
            clock_text: "11月26日 周四 10:31".to_string(),
            dark: true,
            locale: UiLocale::ZhCn,
            ..Default::default()
        };
        let wall_view = |s: &MenuBarState, cx: &mut Cx<MenuBarState>| {
            el().w_full()
                .h_full()
                .child(wallpaper_backdrop())
                .child(menubar_view(s, cx))
        };
        let mut rt_wall = Runtime::new(wall_bar, wall_view, (w_dip, h_dip), Env::new(true, scale));
        rt_wall.frame(0.0);
        macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt_wall);
        let bot_px = target.read(&gpu.device);

        let (out_w, out_h, combined) =
            vstack_rgba(&top_px, pw, ph, &bot_px, ph, 8, [8, 9, 12, 255]);
        write_png(&out_dir.join("p3_menubar_zh.png"), out_w, out_h, &combined);

        // 3b. p3_menubar_dnd_en.png — Do Not Disturb active moon glyph left of English clock
        let dnd_bar = MenuBarState {
            active_app_name: "Finder".to_string(),
            active_window_title: "Desktop".to_string(),
            tray_items: demo_tray_items(),
            volume_percent: 68,
            is_muted: false,
            memory_percent: 31,
            clock_text: "Thu Nov 26  10:31".to_string(),
            do_not_disturb: true,
            dark: true,
            locale: UiLocale::EnUs,
            ..Default::default()
        };
        let mut rt_dnd = Runtime::new(dnd_bar, wall_view, (w_dip, h_dip), Env::new(true, scale));
        rt_dnd.frame(0.0);
        assert!(rt_dnd.find("menubar-dnd-moon").is_some());
        macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt_dnd);
        let dnd_px = target.read(&gpu.device);
        write_png(&out_dir.join("p3_menubar_dnd_en.png"), pw, ph, &dnd_px);
    }

    // =========================================================================
    // 4. p3_popover_menu_zh.png
    //    Chinese Apple menu + Chinese Window menu side-by-side (`12 DIP` squircle,
    //    hover pill, checkmarks, shortcuts, `#FF5F57` destructive actions, zero truncation).
    // =========================================================================
    {
        fn menu_pop_view(s: &PopoverState, cx: &mut Cx<PopoverState>) -> El {
            const PAD: f32 = 22.0;
            let (mw, mh) = s.size_dip();
            let r = s.corner_radius_dip();
            el().w_full()
                .h_full()
                .child(wallpaper_backdrop())
                .child(simulated_host_backdrop(PAD, PAD, mw, mh, r, false))
                .child(
                    el().absolute(PAD, PAD)
                        .size(mw, mh)
                        .child(popover_view(s, cx)),
                )
        }

        let render_menu_panel = |renderer: &mut Renderer,
                                 content: PopoverContent,
                                 hover_key: Option<&'static str>,
                                 scene_h_dip: f32|
         -> (u32, u32, Vec<u8>) {
            let (mw, _) = compute_popover_size_dip(&content);
            const PAD: f32 = 22.0;
            let w_dip = mw + PAD * 2.0;
            let h_dip = scene_h_dip + PAD * 2.0;
            let (pw, ph) = ((w_dip * scale) as u32, (h_dip * scale) as u32);
            let mut pop = PopoverState::new(content, PopoverCallbacks::default());
            pop.snap_open_settled();
            let mut rt = Runtime::new(pop, menu_pop_view, (w_dip, h_dip), Env::new(true, scale));
            let target = Offscreen::new(&gpu.device, pw, ph);
            rt.frame(0.0);
            if let Some(key) = hover_key
                && let Some((hx, hy)) = rt.find(key)
            {
                rt.pointer_move(hx, hy);
                rt.frame(1.0 / 60.0);
            }
            macos_optical::render_runtime_to_offscreen(renderer, &gpu.device, &gpu.queue, &target, &mut rt);
            (pw, ph, target.read(&gpu.device))
        };

        let apple_menu = PopoverContent::Menu {
            title: None,
            items: build_apple_menu_items(UiLocale::ZhCn, true),
        };
        let window_menu = PopoverContent::Menu {
            title: Some("Cursor".to_string()),
            items: build_window_menu_items(UiLocale::ZhCn, true, true),
        };
        let (_, ah) = compute_popover_size_dip(&apple_menu);
        let (_, mh) = compute_popover_size_dip(&window_menu);
        let common_h = ah.max(mh);

        let (lw, lh, left_px) =
            render_menu_panel(&mut renderer, apple_menu, Some("popover-item-apple:settings"), common_h);
        let (rw, rh, right_px) =
            render_menu_panel(&mut renderer, window_menu, Some("popover-item-win:tile_right"), common_h);

        let (out_w, out_h, combined) =
            hstack_rgba((lw, lh, &left_px), (rw, rh, &right_px), 6, [18, 20, 28, 255]);
        write_png(
            &out_dir.join("p3_popover_menu_zh.png"),
            out_w,
            out_h,
            &combined,
        );
    }

    // =========================================================================
    // 5. p3_spotlight_zh.png
    //    Chinese Spotlight Search (`620 DIP`):
    //    Top: Empty focused search bar showing localized placeholder `聚焦搜索应用、窗口或计算...`
    //    Bottom: Active `24 * 24` -> `= 576` + `按 Enter 复制` + Chinese ranked categories!
    // =========================================================================
    {
        const PAD: f32 = 24.0;
        let w_dip = SPOTLIGHT_WIDTH_DIP + PAD * 2.0;
        let pw = (w_dip * scale) as u32;

        fn dark_spotlight_view(s: &SpotlightState, cx: &mut Cx<SpotlightState>) -> El {
            const PAD: f32 = 24.0;
            let h = s.height_dip();
            el().w_full()
                .h_full()
                .child(dark_app_backdrop())
                .child(simulated_host_backdrop(
                    PAD,
                    PAD,
                    SPOTLIGHT_WIDTH_DIP,
                    h,
                    SPOTLIGHT_CORNER_RADIUS_DIP,
                    true,
                ))
                .child(
                    el().absolute(PAD, PAD)
                        .size(SPOTLIGHT_WIDTH_DIP, h)
                        .child(spotlight_view(s, cx)),
                )
        }

        let empty_sp = SpotlightState::new(SpotlightCallbacks::default());
        let empty_h = compute_spotlight_height_dip(&empty_sp);
        let empty_total_h = empty_h + PAD * 2.0;
        let empty_ph = (empty_total_h * scale) as u32;
        let mut rt_empty = Runtime::new(
            empty_sp,
            dark_spotlight_view,
            (w_dip, empty_total_h),
            Env::new(true, scale),
        );
        let empty_target = Offscreen::new(&gpu.device, pw, empty_ph);
        rt_empty.frame(0.0);
        macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &empty_target, &mut rt_empty);
        let empty_px = empty_target.read(&gpu.device);

        let mut active_sp = SpotlightState::new(SpotlightCallbacks::default());
        active_sp.set_query("24 * 24");
        active_sp.set_results(
            vec![
                SpotlightResultItem::with_straight_rgba(
                    "cursor",
                    "Cursor",
                    "打开的窗口",
                    96,
                    96,
                    make_demo_icon_rgba([44, 48, 62], [18, 20, 28], [116, 210, 255], 2),
                ),
                SpotlightResultItem::with_straight_rgba(
                    "calc",
                    "计算器",
                    "应用程序",
                    96,
                    96,
                    make_demo_icon_rgba([255, 168, 54], [224, 118, 22], [255, 252, 244], 1),
                ),
                SpotlightResultItem::with_straight_rgba(
                    "terminal",
                    "Windows 终端",
                    "打开的窗口",
                    96,
                    96,
                    make_demo_icon_rgba([52, 56, 68], [24, 26, 32], [108, 236, 146], 1),
                ),
                SpotlightResultItem::with_straight_rgba(
                    "settings",
                    "系统设置",
                    "应用程序",
                    96,
                    96,
                    make_demo_icon_rgba([144, 152, 168], [86, 92, 106], [238, 242, 248], 3),
                ),
                SpotlightResultItem::new("lock", "锁定屏幕", "系统命令"),
            ],
            Some("576".to_string()),
        );
        let active_h = compute_spotlight_height_dip(&active_sp);
        let active_total_h = active_h + PAD * 2.0;
        let active_ph = (active_total_h * scale) as u32;
        let mut rt_active = Runtime::new(
            active_sp,
            dark_spotlight_view,
            (w_dip, active_total_h),
            Env::new(true, scale),
        );
        let active_target = Offscreen::new(&gpu.device, pw, active_ph);
        rt_active.frame(0.0);
        macos_optical::render_runtime_to_offscreen(&mut renderer, 
            &gpu.device,
            &gpu.queue,
            &active_target,
            &mut rt_active,
        );
        let active_px = active_target.read(&gpu.device);

        let (out_w, out_h, combined) =
            vstack_rgba(&empty_px, pw, empty_ph, &active_px, active_ph, 6, [8, 9, 12, 255]);
        write_png(&out_dir.join("p3_spotlight_zh.png"), out_w, out_h, &combined);
    }
}

#[test]
fn render_dock_bug3_gpu_snapshots() {
    let Some(gpu) = Gpu::test_headless() else {
        eprintln!("shell-ui: skipping Bug 3 Dock GPU snapshots (no headless GPU adapter)");
        return;
    };
    let out_dir = snapshot_output_dir("shell-ui-dock-bug3");
    let scale = 2.0_f32;
    let w_dip = 720.0_f32;
    let h_dip = DOCK_WINDOW_HEIGHT_DIP;
    let (pw, ph) = ((w_dip * scale) as u32, (h_dip * scale) as u32);
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);

    let build_state = || {
        let mut items = demo_dock_items();
        // Mix in a wide 256x144 Terminal icon so both wide and square icons render together.
        let mut wide_term = DockItemState::with_straight_rgba(
            "terminal",
            "Terminal",
            256,
            144,
            make_wide_terminal_rgba(256, 144),
        );
        wide_term.is_pinned = true;
        wide_term.is_running = true;
        items[3] = wide_term;

        let mut trash = RecycleBinViewState {
            is_empty: false,
            item_count: 5,
            locale: UiLocale::ZhCn,
            ..Default::default()
        };
        // Non-square tall 128x256 Recycle Bin icon — must render at 1:1 aspect ratio, centered!
        trash.set_straight_rgba(128, 256, make_tall_recycle_bin_rgba(128, 256));

        let mut st = DockState::new(items, DockCallbacks::default(), (w_dip, h_dip));
        st.set_recycle_bin(trash);
        st
    };

    fn dark_dock_scene_view(s: &DockState, cx: &mut Cx<DockState>) -> El {
        let b = s.current_resting_bounds();
        el().w_full()
            .h_full()
            .child(dark_app_backdrop())
            .child(
                simulated_host_backdrop(b.x, b.y, b.width, b.height, b.radius, true)
                    .live_rect(s.pill_rect_live()),
            )
            .child(dock_view(s, cx))
    }

    fn wallpaper_dock_scene_view(s: &DockState, cx: &mut Cx<DockState>) -> El {
        let b = s.current_resting_bounds();
        el().w_full()
            .h_full()
            .child(wallpaper_backdrop())
            .child(
                simulated_host_backdrop(b.x, b.y, b.width, b.height, b.radius, false)
                    .live_rect(s.pill_rect_live()),
            )
            .child(dock_view(s, cx))
    }

    type DockSceneViewFn = fn(&DockState, &mut Cx<DockState>) -> El;
    let scenes: [(bool, DockSceneViewFn, &str); 2] = [
        (true, dark_dock_scene_view, "dock_bug3_resting_and_hovered_dark.png"),
        (
            false,
            wallpaper_dock_scene_view,
            "dock_bug3_resting_and_hovered_wallpaper.png",
        ),
    ];

    for (dark_scene, scene_view, filename) in scenes {
        let target = Offscreen::new(&gpu.device, pw, ph);

        // Top panel: Resting Dock
        let mut rt_rest = Runtime::new(build_state(), scene_view, (w_dip, h_dip), Env::new(true, scale));
        rt_rest.poll = Some(dock_poll);
        rt_rest.frame(0.0);
        macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt_rest);
        let rest_px = target.read(&gpu.device);

        // Verify GPU-rendered tall 128x256 Recycle Bin did NOT stretch horizontally across the 44 DIP slot!
        if dark_scene {
            let trash_rect = rt_rest.presented("dock-img-recycle-bin").expect("trash rect").0;
            let x0 = (trash_rect[0] * scale).round() as u32;
            let y0 = (trash_rect[1] * scale).round() as u32;
            let rw = (trash_rect[2] * scale).round() as u32;
            let rh = (trash_rect[3] * scale).round() as u32;
            // Sample mid-height row of the rendered Recycle Bin slot: outer left/right 15% of slot
            // must remain dark glass background (not bright wastebasket white/grey!), while center
            // columns contain bright wastebasket pixels (proving 1:1 tall aspect ratio, zero stretch).
            let mid_y = y0 + rh / 2;
            let sample_luma = |px: u32| -> u32 {
                let idx = ((mid_y * pw + px) * 4) as usize;
                (rest_px[idx] as u32 + rest_px[idx + 1] as u32 + rest_px[idx + 2] as u32) / 3
            };
            let left_margin_luma = sample_luma(x0 + rw / 10);
            let right_margin_luma = sample_luma(x0 + rw - 1 - rw / 10);
            let center_luma = sample_luma(x0 + rw / 2);
            assert!(
                center_luma > left_margin_luma + 50 && center_luma > right_margin_luma + 50,
                "128x256 Recycle Bin appeared stretched across slot: left={left_margin_luma}, center={center_luma}, right={right_margin_luma}"
            );
        }

        // Bottom panel: Hovered fisheye Dock (hovering Terminal & Recycle Bin neighborhood)
        let mut rt_hov = Runtime::new(build_state(), scene_view, (w_dip, h_dip), Env::new(true, scale));
        rt_hov.poll = Some(dock_poll);
        rt_hov.frame(0.0);
        let rest_dot_y = rt_hov.presented("dock-dot-terminal").expect("dot rest").0[1];
        let (hx, hy) = rt_hov.find("dock-btn-music").expect("find music icon");
        rt_hov.pointer_move(hx, hy);
        for _ in 0..45 {
            rt_hov.frame(1.0 / 60.0);
        }
        // Verify straight running-dot baseline under fisheye hover.
        for key in [
            "dock-dot-explorer",
            "dock-dot-cursor",
            "dock-dot-edge",
            "dock-dot-terminal",
            "dock-dot-music",
        ] {
            let dot_y = rt_hov.presented(key).expect(key).0[1];
            assert!(
                (dot_y - rest_dot_y).abs() < 0.05,
                "running dot {key} shifted off flat baseline during fisheye: rest={rest_dot_y}, hovered={dot_y}"
            );
        }
        macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt_hov);
        let hov_px = target.read(&gpu.device);

        let (out_w, out_h, combined) =
            vstack_rgba(&rest_px, pw, ph, &hov_px, ph, 8, [10, 11, 16, 255]);
        write_png(&out_dir.join(filename), out_w, out_h, &combined);
    }
}

#[test]
fn menubar_fullscreen_slide_is_animated_not_instant() {
    let Some(gpu) = Gpu::test_headless() else {
        return;
    };
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);

    let bar_state = MenuBarState {
        active_app_name: "Finder".to_string(),
        active_window_title: "Documents".to_string(),
        volume_percent: 65,
        memory_percent: 42,
        clock_text: "11月26日 周四 10:31".to_string(),
        backdrop_mode: MenuBarBackdropMode::FrostedBar,
        dark: true,
        locale: UiLocale::ZhCn,
        ..Default::default()
    };

    let (w_dip, h_dip) = (1280.0_f32, MENUBAR_HEIGHT_DIP);
    let pw = w_dip as u32;
    let ph = h_dip as u32;
    let target = Offscreen::new(&gpu.device, pw, ph);
    let mut rt = Runtime::new(bar_state, menubar_view, (w_dip, h_dip), Env::new(true, 1.0));
    rt.set_transparent(true);
    rt.frame(0.0);

    let measure_alpha_and_centroid = |px: &[u8]| -> (f64, f64) {
        let mut sum_a = 0.0_f64;
        let mut sum_ya = 0.0_f64;
        for y in 0..ph {
            for x in 0..pw {
                let a = px[((y * pw + x) * 4 + 3) as usize] as f64;
                sum_a += a;
                sum_ya += (y as f64 + 0.5) * a;
            }
        }
        let centroid_y = if sum_a > 1e-3 { sum_ya / sum_a } else { -1.0 };
        (sum_a, centroid_y)
    };

    // 1. Resting bar occupies full 28 DIP band centered near y ~ 14.
    macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
    let (rest_alpha, rest_cy) = measure_alpha_and_centroid(&target.read(&gpu.device));
    assert!(rest_alpha > 1_000_000.0, "resting FrostedBar alpha unexpectedly low: {rest_alpha}");

    // 2. Enter fullscreen: at ~83ms (5 frames) MenuBar is mid-slide & mid-fade, not gone instantly.
    rt.update(|s, _| s.set_fullscreen_hidden(true));
    for _ in 0..5 {
        rt.frame(1.0 / 60.0);
    }
    macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
    let (mid_hide_alpha, mid_hide_cy) = measure_alpha_and_centroid(&target.read(&gpu.device));
    assert!(
        mid_hide_alpha > 10_000.0 && mid_hide_alpha < rest_alpha * 0.90,
        "fullscreen hide must animate rather than snap: rest={rest_alpha}, mid={mid_hide_alpha}"
    );
    assert!(
        mid_hide_cy < rest_cy - 1.5,
        "fullscreen hide must slide upward: rest_cy={rest_cy:.2}, mid_cy={mid_hide_cy:.2}"
    );

    // 3. Settled (~0.67s): MenuBar has slid out & faded away cleanly.
    for _ in 0..35 {
        rt.frame(1.0 / 60.0);
    }
    macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
    let (settled_hide_alpha, _) = measure_alpha_and_centroid(&target.read(&gpu.device));
    assert!(
        settled_hide_alpha < mid_hide_alpha * 0.10,
        "fullscreen hide did not settle near zero: mid={mid_hide_alpha}, settled={settled_hide_alpha}"
    );

    // 4. Exit fullscreen: mid-show (~83ms) slides/fades back in before settling to resting alpha.
    rt.update(|s, _| s.set_fullscreen_hidden(false));
    for _ in 0..5 {
        rt.frame(1.0 / 60.0);
    }
    macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
    let (mid_show_alpha, _) = measure_alpha_and_centroid(&target.read(&gpu.device));
    assert!(
        mid_show_alpha > settled_hide_alpha + 10_000.0 && mid_show_alpha < rest_alpha * 0.95,
        "fullscreen show must animate back in: settled={settled_hide_alpha}, mid_show={mid_show_alpha}, rest={rest_alpha}"
    );

    for _ in 0..35 {
        rt.frame(1.0 / 60.0);
    }
    macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
    let (settled_show_alpha, settled_show_cy) = measure_alpha_and_centroid(&target.read(&gpu.device));
    assert!(
        settled_show_alpha >= rest_alpha * 0.95 && (settled_show_cy - rest_cy).abs() < 0.5,
        "fullscreen show must settle cleanly at rest pose: rest=({rest_alpha}, {rest_cy:.2}), final=({settled_show_alpha}, {settled_show_cy:.2})"
    );
}

#[test]
fn dock_tooltip_hard_snaps_same_frame_and_preserves_hysteresis() {
    let items = ["finder", "cursor", "edge", "terminal"]
        .into_iter()
        .map(|id| {
            let mut it = DockItemState::new(id, id.to_uppercase());
            it.is_running = true;
            it
        })
        .collect();
    let state = DockState::new(items, DockCallbacks::default(), (900.0, DOCK_WINDOW_HEIGHT_DIP));
    let mut rt = Runtime::new(
        state,
        dock_view,
        (900.0, DOCK_WINDOW_HEIGHT_DIP),
        Env::new(true, 1.0),
    );
    rt.poll = Some(dock_poll);
    rt.frame(0.0);

    let tooltip_center_x = |rt: &Runtime<DockState>| -> f32 {
        let (rect, _) = rt
            .presented("dock-tooltip-capsule")
            .expect("dock-tooltip-capsule presented");
        rect[0] + rect[2] * 0.5
    };

    // 1. First show hard-snaps on Frame 0 directly to the hovered icon's solved center.
    let (x0, y0) = rt.find("dock-btn-finder").expect("find first dock icon");
    rt.pointer_move(x0, y0);
    rt.frame(1.0 / 60.0);
    let x_first = tooltip_center_x(&rt);
    let finder_cx = rt.state.slot_anchor_x_dip(0);
    assert!(
        (x_first - finder_cx).abs() < 0.01,
        "first tooltip show must 0ms hard-snap to hovered icon: x_first={x_first}, finder_cx={finder_cx}"
    );
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    let xa = tooltip_center_x(&rt);
    assert!(
        (xa - rt.state.slot_anchor_x_dip(0)).abs() < 0.01,
        "settled tooltip must stay locked to finder icon center: xa={xa}, finder_cx={}",
        rt.state.slot_anchor_x_dip(0)
    );

    // 2. Switching to Terminal's resting anchor hard-snaps in 0ms on the VERY SAME FRAME
    //    (zero horizontal glide lag).
    let rest0 = rt.state.current_resting_bounds();
    let x1 = rest0.x + dock_slot_center_x(3, 4);
    let y1 = rest0.y + rest0.height * 0.5;
    rt.pointer_move(x1, y1);
    rt.frame(1.0 / 60.0);
    let x_same_frame = tooltip_center_x(&rt);
    let term_cx_same_frame = rt.state.slot_anchor_x_dip(3);
    assert_eq!(rt.state.hovered_index, Some(3));
    assert!(
        (x_same_frame - term_cx_same_frame).abs() < 0.01,
        "tooltip must hard-snap in 0ms to new icon on the same frame: tooltip_cx={x_same_frame}, term_cx={term_cx_same_frame}"
    );
    assert!(
        x_same_frame > xa + 20.0,
        "same-frame tooltip must already be over terminal: xa={xa}, x_same_frame={x_same_frame}"
    );
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    let xb = tooltip_center_x(&rt);
    assert!((xb - rt.state.slot_anchor_x_dip(3)).abs() < 0.01);

    // 3. Hysteresis keeps tooltip & hover slot on current icon 1 DIP past the slot midpoint
    //    (|cur_dist - best_dist| = 2.0 < 3.0), and switches cleanly once gap delta exceeds 3 DIP.
    let (cur_x_left, _) = rt.find("dock-btn-edge").expect("find edge icon");
    let (_, cur_y_right) = rt.find("dock-btn-terminal").expect("find terminal icon");
    let rest = rt.state.current_resting_bounds();
    let resting_mid = (dock_slot_center_x(2, 4) + dock_slot_center_x(3, 4)) * 0.5;
    let wx_stay = rest.x + (resting_mid - 1.0);
    rt.pointer_move(wx_stay, cur_y_right);
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    let x_hyst = tooltip_center_x(&rt);
    assert_eq!(
        rt.state.hovered_index,
        Some(3),
        "3 DIP hysteresis must keep hover on terminal 1 DIP past midpoint (x_hyst={x_hyst})"
    );
    assert!(
        x_hyst > cur_x_left + 40.0 && (x_hyst - rt.state.slot_anchor_x_dip(3)).abs() < 0.01,
        "tooltip must stay hard-snapped to terminal under hysteresis: cur_x_left={cur_x_left}, term_cx={}, x_hyst={x_hyst}",
        rt.state.slot_anchor_x_dip(3)
    );

    let wx_switch = rest.x + (resting_mid - 3.5);
    rt.pointer_move(wx_switch, cur_y_right);
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(
        rt.state.hovered_index,
        Some(2),
        "crossing beyond 3 DIP hysteresis must switch hover to neighbor"
    );
    assert!(
        (tooltip_center_x(&rt) - rt.state.slot_anchor_x_dip(2)).abs() < 0.01,
        "switched tooltip must hard-snap to edge icon center"
    );
}

#[test]
fn menubar_tray_expand_animation_pins_fixed_and_overflow_clipped() {
    let mut items = Vec::with_capacity(22);
    for i in 0..16 {
        items.push(TrayIconViewItem::new(format!("ov-{i}"), format!("Overflow {i}")));
    }
    for p in 0..6 {
        items.push(TrayIconViewItem::new(format!("pin-{p}"), format!("Pinned {p}")));
    }

    let state = MenuBarState {
        active_app_name: "Cursor".to_string(),
        active_window_title: "tray-animation-test.rs".to_string(),
        tray_items: items,
        tray_expanded: false,
        volume_percent: 100,
        memory_percent: 25,
        clock_text: "11月26日 周四 18:45".to_string(),
        dark: true,
        locale: UiLocale::ZhCn,
        ..Default::default()
    };

    let mut rt = Runtime::new(
        state,
        menubar_view,
        (1920.0, MENUBAR_HEIGHT_DIP),
        Env::new(true, 1.5),
    );
    rt.poll = Some(menubar_poll);
    rt.frame(0.0);

    let baseline_pins: Vec<[f32; 4]> = (0..6)
        .map(|p| {
            rt.presented(&format!("menubar-tray-item-pin-{p}"))
                .expect("pinned rect")
                .0
        })
        .collect();
    let baseline_strip = rt.presented("menubar-tray-strip").expect("strip").0;
    let strip_right = baseline_strip[0] + baseline_strip[2];
    let pinned_left = baseline_pins[0][0];
    let baseline_cc = rt.presented("menubar-control-center").expect("cc").0;
    let baseline_clock = rt.presented("menubar-clock").expect("clock").0;

    let assert_frame_invariants = |rt: &Runtime<MenuBarState>, phase: &str, frame_idx: usize| {
        for (p, base) in baseline_pins.iter().enumerate() {
            let cur = rt
                .presented(&format!("menubar-tray-item-pin-{p}"))
                .expect("pinned rect during anim")
                .0;
            assert!(
                (cur[0] - base[0]).abs() <= 1e-3,
                "{phase} frame {frame_idx}: pin-{p} X drifted: base={}, cur={}",
                base[0],
                cur[0]
            );
        }
        for (key, base) in [
            ("menubar-control-center", baseline_cc),
            ("menubar-clock", baseline_clock),
        ] {
            let cur = rt.presented(key).expect("right control rect").0;
            assert!(
                (cur[0] - base[0]).abs() <= 1e-3 && (cur[2] - base[2]).abs() <= 1e-3,
                "{phase} frame {frame_idx}: {key} shifted: base={base:?}, cur={cur:?}"
            );
        }
        if let Some((vp, _)) = rt.presented("menubar-tray-overflow-viewport") {
            assert!(
                vp[0] + vp[2] <= pinned_left + 1e-3,
                "{phase} frame {frame_idx}: viewport right {} exceeded pinned_left {pinned_left}",
                vp[0] + vp[2]
            );
            assert!(
                vp[0] + vp[2] <= strip_right + 1e-3,
                "{phase} frame {frame_idx}: viewport right {} exceeded strip_right {strip_right}",
                vp[0] + vp[2]
            );
        }
    };

    // Expand via chevron click
    let (cx, cy) = rt.find("menubar-tray-chevron").expect("find chevron");
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    let mut saw_mid_expand = false;
    for f in 0..30 {
        rt.frame(1.0 / 60.0);
        let p = rt.state.tray_expand_progress();
        if p > 0.05 && p < 0.95 {
            saw_mid_expand = true;
        }
        assert_frame_invariants(&rt, "expand", f);
    }
    assert!(saw_mid_expand, "expand must animate through intermediate frames");
    assert_eq!(rt.state.tray_expand_progress(), 1.0);
    for i in 0..16 {
        assert!(
            rt.find(&format!("menubar-tray-item-ov-{i}")).is_some(),
            "ov-{i} should be mounted when expanded"
        );
    }

    // Collapse via chevron click
    let (cx2, cy2) = rt.find("menubar-tray-chevron").expect("find chevron after expand");
    rt.pointer_down(cx2, cy2);
    rt.pointer_up(cx2, cy2);
    let mut saw_mid_collapse = false;
    for f in 0..30 {
        rt.frame(1.0 / 60.0);
        let p = rt.state.tray_expand_progress();
        if p > 0.05 && p < 0.95 {
            saw_mid_collapse = true;
        }
        assert_frame_invariants(&rt, "collapse", f);
    }
    assert!(saw_mid_collapse, "collapse must animate through intermediate frames");
    assert_eq!(rt.state.tray_expand_progress(), 0.0);
    assert!(rt.find("menubar-tray-item-ov-0").is_none());
}

#[test]
fn menubar_tray_tooltip_sweep_never_opens_and_dwell_opens_centered() {
    let items: Vec<TrayIconViewItem> = (0..12)
        .map(|i| TrayIconViewItem::new(format!("t-{i}"), format!("App {i}")))
        .collect();
    let events = Arc::new(Mutex::new(Vec::<Option<(String, String, f32)>>::new()));
    let events_cb = Arc::clone(&events);

    let state = MenuBarState {
        active_app_name: "Finder".to_string(),
        tray_items: items,
        tray_expanded: true,
        volume_percent: 100,
        memory_percent: 25,
        clock_text: "11月26日 周四 18:45".to_string(),
        callbacks: MenuBarCallbacks {
            on_tray_hover: Some(Arc::new(move |ev| {
                events_cb
                    .lock()
                    .unwrap()
                    .push(ev.map(|(id, tip, ax)| (id.to_string(), tip.to_string(), ax)));
            })),
            ..Default::default()
        },
        ..Default::default()
    };

    let mut rt = Runtime::new(
        state,
        menubar_view,
        (1440.0, MENUBAR_HEIGHT_DIP),
        Env::new(true, 1.5),
    );
    rt.poll = Some(menubar_poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);

    // Sweep across 8 tray icons at 25ms/icon, then rest on Control Center for 500ms -> 0 tooltip opens!
    for i in 2..10 {
        let (x, y) = rt
            .find(&format!("menubar-tray-item-t-{i}"))
            .unwrap_or_else(|| panic!("find t-{i}"));
        rt.pointer_move(x, y);
        rt.frame(0.025);
    }
    let (ccx, ccy) = rt.find("menubar-control-center").expect("find control center");
    rt.pointer_move(ccx, ccy);
    for _ in 0..20 {
        rt.frame(0.025);
    }
    let show_count = events.lock().unwrap().iter().filter(|e| e.is_some()).count();
    assert_eq!(show_count, 0, "fast sweep to control center must produce 0 tooltip opens");

    // Dwell on an overflow icon (`t-1`) -> 0 opens at 400ms/525ms, then exactly 1 centered open at >= 550ms!
    let (tx, ty) = rt.find("menubar-tray-item-t-1").expect("find t-1");
    let expected_rect = rt.presented("menubar-tray-item-t-1").expect("t-1 rect").0;
    let expected_cx = expected_rect[0] + expected_rect[2] * 0.5;
    rt.pointer_move(tx, ty);
    rt.frame(0.0);
    for _ in 0..21 {
        rt.frame(0.025);
    }
    assert_eq!(
        events.lock().unwrap().iter().filter(|e| e.is_some()).count(),
        0,
        "built-in tooltip must stay hidden through 525ms (deliberately past Windows' 400ms hover time)"
    );
    rt.frame(0.025);
    rt.frame(0.025);
    let guard = events.lock().unwrap();
    let shows: Vec<_> = guard.iter().flatten().cloned().collect();
    assert_eq!(shows.len(), 1, "cold dwell 550ms should open tooltip once: {shows:?}");
    assert_eq!(shows[0].0, "t-1");
    assert!(
        (shows[0].2 - expected_cx).abs() < 0.5,
        "tooltip anchor {} must match icon center {expected_cx}",
        shows[0].2
    );
    drop(guard);

    // Slide to adjacent icon `t-2`: MUST immediately hide `t-1` (no 0ms/50ms scrub) and wait 480ms!
    let (t2x, t2y) = rt.find("menubar-tray-item-t-2").expect("find t-2");
    rt.pointer_move(t2x, t2y);
    rt.frame(0.0);
    assert_eq!(
        events.lock().unwrap().last(),
        Some(&None),
        "sliding onto adjacent tray icon must immediately hard-hide previous tooltip"
    );
    for _ in 0..18 {
        rt.frame(0.025);
    }
    assert_eq!(
        events.lock().unwrap().iter().filter(|e| e.is_some()).count(),
        1,
        "adjacent cross-icon slide must NOT scrub-open before 480ms (450ms elapsed)"
    );
    rt.frame(0.025);
    rt.frame(0.025);
    let shows_after: Vec<_> = events.lock().unwrap().iter().flatten().cloned().collect();
    assert_eq!(shows_after.len(), 2, "adjacent icon opens after 480ms: {shows_after:?}");
    assert_eq!(shows_after[1].0, "t-2");

    rt.pointer_leave();
    rt.frame(1.0 / 60.0);
    assert_eq!(events.lock().unwrap().last(), Some(&None));
}

#[test]
fn menubar_tray_tooltip_suppressed_during_expand_and_hover_rehit() {
    let items: Vec<TrayIconViewItem> = (0..12)
        .map(|i| TrayIconViewItem::new(format!("t-{i}"), format!("App {i}")))
        .collect();
    let events = Arc::new(Mutex::new(Vec::<Option<(String, String, f32)>>::new()));
    let events_cb = Arc::clone(&events);

    let state = MenuBarState {
        active_app_name: "Finder".to_string(),
        tray_items: items,
        tray_expanded: false,
        volume_percent: 100,
        memory_percent: 25,
        clock_text: "11月26日 周四 18:45".to_string(),
        callbacks: MenuBarCallbacks {
            on_tray_hover: Some(Arc::new(move |ev| {
                events_cb
                    .lock()
                    .unwrap()
                    .push(ev.map(|(id, tip, ax)| (id.to_string(), tip.to_string(), ax)));
            })),
            ..Default::default()
        },
        ..Default::default()
    };

    let mut rt = Runtime::new(
        state,
        menubar_view,
        (1440.0, MENUBAR_HEIGHT_DIP),
        Env::new(true, 1.5),
    );
    rt.poll = Some(menubar_poll);
    rt.frame(0.0);

    // Stationary pointer on chevron clicks to expand -> chevron moves away leftward;
    // tooltip stays suppressed during animation and hover re-hits the icon under the cursor.
    let (cx, cy) = rt.find("menubar-tray-chevron").expect("find chevron");
    rt.pointer_move(cx, cy);
    rt.frame(1.0 / 60.0);
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);

    for _ in 0..18 {
        rt.frame(1.0 / 60.0);
    }
    let mid_shows = events.lock().unwrap().iter().filter(|e| e.is_some()).count();
    assert_eq!(mid_shows, 0, "tooltip must stay suppressed during expand animation");

    let rehit_id = rt
        .state
        .hovered_tray_id()
        .expect("hover must re-hit the tray icon now under the stationary cursor")
        .to_string();

    for _ in 0..38 {
        rt.frame(1.0 / 60.0);
    }
    let shows: Vec<_> = events
        .lock()
        .unwrap()
        .iter()
        .flatten()
        .cloned()
        .collect();
    assert_eq!(shows.len(), 1);
    assert_eq!(shows[0].0, rehit_id);
}

#[test]
fn menubar_tray_midframes_never_pollute_right_cluster_pixels() {
    let Some(gpu) = Gpu::test_headless() else {
        eprintln!("shell-ui: skipping GPU tray midframe test (no headless GPU adapter)");
        return;
    };
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let out_dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));

    let mut items = Vec::with_capacity(22);
    for i in 0..16 {
        items.push(TrayIconViewItem::with_straight_rgba(
            format!("ov-{i}"),
            format!("Overflow {i}"),
            96,
            96,
            make_demo_icon_rgba([255, 72, 118], [190, 32, 74], [255, 240, 244], (i % 4) as u8),
        ));
    }
    for p in 0..6 {
        items.push(TrayIconViewItem::with_straight_rgba(
            format!("pin-{p}"),
            format!("Pinned {p}"),
            96,
            96,
            make_demo_icon_rgba([64, 156, 255], [22, 92, 214], [244, 248, 255], (p % 4) as u8),
        ));
    }

    for &scale in &[2.0_f32, 1.5_f32] {
        let bar_w_dip = 1920.0_f32;
        let pw = (bar_w_dip * scale).round() as u32;
        let ph = (MENUBAR_HEIGHT_DIP * scale).round() as u32;
        let target = Offscreen::new(&gpu.device, pw, ph);

        let bar_state = MenuBarState {
            active_app_name: "Cursor".to_string(),
            active_window_title: "WindowsEx".to_string(),
            tray_items: items.clone(),
            tray_expanded: false,
            volume_percent: 100,
            memory_percent: 25,
            clock_text: "11月26日 周四 18:45".to_string(),
            dark: true,
            backdrop_mode: MenuBarBackdropMode::FrostedBar,
            locale: UiLocale::ZhCn,
            ..Default::default()
        };
        let bar_view = |s: &MenuBarState, cx: &mut Cx<MenuBarState>| {
            el().w_full()
                .h_full()
                .child(dark_app_backdrop())
                .child(menubar_view(s, cx))
        };
        let mut rt = Runtime::new(
            bar_state,
            bar_view,
            (bar_w_dip, MENUBAR_HEIGHT_DIP),
            Env::new(true, scale),
        );
        rt.frame(0.0);

        let mut baseline_px: Option<Vec<u8>> = None;
        let pin0_rect = rt.presented("menubar-tray-item-pin-0").expect("pin-0").0;
        let strip_rect = rt.presented("menubar-tray-strip").expect("strip").0;
        let cc_rect = rt
            .presented("menubar-control-center")
            .expect("control center")
            .0;
        let pinned_left_px = (pin0_rect[0] * scale).floor() as u32;
        let strip_right_px = ((strip_rect[0] + strip_rect[2]) * scale).ceil() as u32;
        let cc_left_px = (cc_rect[0] * scale).floor() as u32;
        assert!(
            strip_right_px <= cc_left_px,
            "scale={scale}: tray strip right {strip_right_px}px must stay left of control center {cc_left_px}px"
        );

        for &p in &[0.0_f32, 0.25, 0.5, 1.0] {
            rt.update(|s, _| {
                s.tray_expanded = p > 0.0;
                s.set_tray_expand_progress(p);
            });
            rt.frame(0.0);
            macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
            let px = target.read(&gpu.device);
            write_png(
                &out_dir.join(format!("tray_strip_s{scale}_p{p}.png")),
                pw,
                ph,
                &px,
            );

            if let Some(ref base) = baseline_px {
                for y in 0..ph {
                    let row_start = ((y * pw + pinned_left_px) * 4) as usize;
                    let row_end = ((y * pw + pw) * 4) as usize;
                    assert_eq!(
                        &px[row_start..row_end],
                        &base[row_start..row_end],
                        "scale={scale}, progress={p}: pixel mismatch at y={y} for x >= {pinned_left_px}"
                    );
                }
            } else {
                baseline_px = Some(px);
            }
        }
    }
}

#[test]
fn menubar_tray_and_chevron_hover_capsule_matches_volume() {
    let Some(gpu) = Gpu::test_headless() else {
        eprintln!("shell-ui: skipping GPU tray hover capsule test (no headless GPU adapter)");
        return;
    };
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let out_dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let scale = 2.0_f32;
    let bar_w_dip = 1440.0_f32;
    let pw = (bar_w_dip * scale).round() as u32;
    let ph = (MENUBAR_HEIGHT_DIP * scale).round() as u32;
    let target = Offscreen::new(&gpu.device, pw, ph);

    let mut items = demo_tray_items();
    for i in 0..4 {
        items.push(TrayIconViewItem::with_straight_rgba(
            format!("extra-{i}"),
            format!("Extra {i}"),
            96,
            96,
            make_demo_icon_rgba([90, 180, 255], [30, 100, 210], [255, 255, 255], i as u8),
        ));
    }

    let state = MenuBarState {
        active_app_name: "Finder".to_string(),
        tray_items: items,
        tray_expanded: false,
        volume_percent: 100,
        memory_percent: 25,
        clock_text: "11月26日 周四 18:45".to_string(),
        dark: true,
        backdrop_mode: MenuBarBackdropMode::TahoeTransparent,
        locale: UiLocale::ZhCn,
        ..Default::default()
    };

    let mut rt = Runtime::new(
        state,
        menubar_view,
        (bar_w_dip, MENUBAR_HEIGHT_DIP),
        Env::new(true, scale),
    );
    rt.set_transparent(true);
    rt.poll = Some(menubar_poll);
    rt.frame(0.0);

    let sample_alpha_2x2 = |px: &[u8], dip_x: f32, dip_y: f32| -> f32 {
        let px_x = (dip_x * scale).round() as u32;
        let px_y = (dip_y * scale).round() as u32;
        let mut sum = 0.0_f32;
        for dy in 0..2 {
            for dx in 0..2 {
                let idx = (((px_y + dy).min(ph - 1) * pw + (px_x + dx).min(pw - 1)) * 4 + 3)
                    as usize;
                sum += px[idx] as f32;
            }
        }
        sum / 4.0
    };

    let chev_rect = rt.presented("menubar-tray-chevron").expect("chevron").0;
    let tray_rect = rt.presented("menubar-tray-item-extra-1").expect("tray item").0;
    let cc_rect = rt
        .presented("menubar-control-center")
        .expect("control center")
        .0;

    // 1. Resting baseline -> zero extra capsule alpha inside hover margins beyond uniform bar scrim.
    macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
    let rest_px = target.read(&gpu.device);
    let bar_mid_y = chev_rect[1] + chev_rect[3] * 0.5;
    let bar_scrim_alpha = sample_alpha_2x2(&rest_px, bar_w_dip * 0.5, bar_mid_y);
    assert!(
        (sample_alpha_2x2(&rest_px, chev_rect[0] + 2.5, bar_mid_y) - bar_scrim_alpha).abs() <= 1.0
    );
    assert!(
        (sample_alpha_2x2(&rest_px, tray_rect[0] + 2.0, bar_mid_y) - bar_scrim_alpha).abs() <= 1.0
    );
    assert!(
        (sample_alpha_2x2(&rest_px, cc_rect[0] + 2.0, bar_mid_y) - bar_scrim_alpha).abs() <= 1.0
    );

    // 2. Hover each button -> uniform capsule fill matching `menubar-control-center`.
    let mut hover_alphas = Vec::new();
    for (key, probe_dx, tag) in [
        ("menubar-tray-chevron", 2.5_f32, "chevron"),
        ("menubar-tray-item-extra-1", 2.0_f32, "tray"),
        ("menubar-control-center", 2.0_f32, "cc"),
    ] {
        let r = rt.presented(key).expect(key).0;
        rt.pointer_move(r[0] + r[2] * 0.5, r[1] + r[3] * 0.5);
        for _ in 0..18 {
            rt.frame(1.0 / 60.0);
        }
        macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
        let px = target.read(&gpu.device);
        write_png(&out_dir.join(format!("tray_hover_{tag}.png")), pw, ph, &px);
        let alpha = sample_alpha_2x2(&px, r[0] + probe_dx, r[1] + r[3] * 0.5);
        assert!(alpha > 20.0, "{key} hover capsule alpha unexpectedly low: {alpha}");
        hover_alphas.push((key, alpha));
    }
    let chev_alpha = hover_alphas[0].1;
    let tray_hover_alpha = hover_alphas[1].1;
    let cc_alpha = hover_alphas[2].1;
    assert!(
        (chev_alpha - tray_hover_alpha).abs() <= 6.0,
        "menubar-tray-chevron hover alpha {chev_alpha} must match tray item hover alpha {tray_hover_alpha}"
    );
    assert!(
        chev_alpha > cc_alpha + 10.0 && tray_hover_alpha > cc_alpha + 10.0,
        "tray/chevron hover alphas ({chev_alpha}, {tray_hover_alpha}) must exceed control center hover alpha ({cc_alpha}) by > 10"
    );

    // 3. Pressed state on tray item increases capsule alpha over hover.
    rt.pointer_move(tray_rect[0] + tray_rect[2] * 0.5, tray_rect[1] + tray_rect[3] * 0.5);
    for _ in 0..18 {
        rt.frame(1.0 / 60.0);
    }
    rt.pointer_down(tray_rect[0] + tray_rect[2] * 0.5, tray_rect[1] + tray_rect[3] * 0.5);
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
    let press_px = target.read(&gpu.device);
    write_png(&out_dir.join("tray_press_icon.png"), pw, ph, &press_px);
    let press_alpha = sample_alpha_2x2(&press_px, tray_rect[0] + 2.0, tray_rect[1] + tray_rect[3] * 0.5);
    assert!(
        press_alpha > tray_hover_alpha,
        "pressed alpha {press_alpha} must exceed hover alpha {tray_hover_alpha}"
    );
}

#[test]
fn p0_p1_visual_qa_snapshots() {
    let Some(gpu) = Gpu::test_headless() else {
        eprintln!("shell-ui: skipping P0/P1 visual QA GPU snapshots (no headless GPU adapter)");
        return;
    };
    let qa_dir = std::env::var_os("RUNE_QA_SNAPSHOT_DIR").map(PathBuf::from);
    let scale = 2.0_f32;
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);

    // 1. Dock with P0.2 red unread badges (3, 12, 99+) & P1.2 OLE drop highlight (top: app highlight, bottom: trash highlight)
    {
        let w_dip = 680.0_f32;
        let h_dip = DOCK_WINDOW_HEIGHT_DIP;
        let (pw, ph) = ((w_dip * scale) as u32, (h_dip * scale) as u32);
        let build_dock = |drop_idx: Option<usize>| {
            let mut items = demo_dock_items();
            items[0].unread_count = 3;
            items[1].unread_count = 12;
            items[3].unread_count = 128; // -> "99+"
            let mut st = DockState::new(items, DockCallbacks::default(), (w_dip, h_dip));
            if drop_idx == Some(usize::MAX) {
                let idx = st.recycle_bin_slot_index();
                st.set_drag_drop_hover_index(Some(idx));
            } else {
                st.set_drag_drop_hover_index(drop_idx);
            }
            st
        };
        fn dock_qa_view(s: &DockState, cx: &mut Cx<DockState>) -> El {
            let b = s.current_resting_bounds();
            el().w_full()
                .h_full()
                .child(wallpaper_backdrop())
                .child(
                    simulated_host_backdrop(b.x, b.y, b.width, b.height, b.radius, false)
                        .live_rect(s.pill_rect_live()),
                )
                .child(dock_view(s, cx))
        }
        let target = Offscreen::new(&gpu.device, pw, ph);

        let mut rt_top = Runtime::new(
            build_dock(Some(1)),
            dock_qa_view,
            (w_dip, h_dip),
            Env::new(true, scale),
        );
        rt_top.poll = Some(dock_poll);
        rt_top.frame(0.0);
        for _ in 0..8 {
            rt_top.frame(1.0 / 60.0);
        }
        assert!(rt_top.presented("dock-badge-explorer").is_some());
        assert!(rt_top.presented("dock-badge-cursor").is_some());
        assert!(rt_top.presented("dock-badge-terminal").is_some());
        macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt_top);
        let top_px = target.read(&gpu.device);

        let mut rt_bot = Runtime::new(
            build_dock(Some(usize::MAX)),
            dock_qa_view,
            (w_dip, h_dip),
            Env::new(true, scale),
        );
        rt_bot.poll = Some(dock_poll);
        rt_bot.frame(0.0);
        for _ in 0..8 {
            rt_bot.frame(1.0 / 60.0);
        }
        macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt_bot);
        let bot_px = target.read(&gpu.device);

        let (out_w, out_h, combined) =
            vstack_rgba(&top_px, pw, ph, &bot_px, ph, 8, [12, 14, 20, 255]);
        if let Some(ref dir) = qa_dir {
            write_png(&dir.join("qa_dock_badges_and_drop.png"), out_w, out_h, &combined);
        }
    }

    // 2. P1.1 Control Center (zh-CN + en-US) with native Wlanapi Wi-Fi SSID & \\.\LCD Brightness slider
    {
        const PAD: f32 = 22.0;
        let render_cc = |renderer: &mut Renderer, cc: ControlCenterState| -> (u32, u32, Vec<u8>) {
            let content = PopoverContent::ControlCenter(cc);
            let (cw, ch) = compute_popover_size_dip(&content);
            assert!(
                (ch - (CONTROL_CENTER_TOTAL_HEIGHT_DIP + CC_FULL_CARD_HEIGHT_DIP + CC_GAP_DIP))
                    .abs()
                    < 0.1
            );
            let w_dip = cw + PAD * 2.0;
            let h_dip = ch + PAD * 2.0;
            let (pw, ph) = ((w_dip * scale) as u32, (h_dip * scale) as u32);
            fn cc_qa_view(s: &PopoverState, cx: &mut Cx<PopoverState>) -> El {
                let (cw, ch) = s.size_dip();
                let radius = s.corner_radius_dip();
                el().w_full()
                    .h_full()
                    .child(wallpaper_backdrop())
                    .child(simulated_host_backdrop(22.0, 22.0, cw, ch, radius, true))
                    .child(
                        el().absolute(22.0, 22.0)
                            .size(cw, ch)
                            .child(popover_view(s, cx)),
                    )
            }
            let mut pop = PopoverState::new(content, PopoverCallbacks::default());
            pop.snap_open_settled();
            let mut rt = Runtime::new(pop, cc_qa_view, (w_dip, h_dip), Env::new(true, scale));
            rt.frame(0.0);
            assert!(rt.presented("cc-display-card").is_some());
            assert!(rt.presented("cc-brightness-label").is_some());
            let target = Offscreen::new(&gpu.device, pw, ph);
            macos_optical::render_runtime_to_offscreen(renderer, &gpu.device, &gpu.queue, &target, &mut rt);
            (pw, ph, target.read(&gpu.device))
        };

        let (lw, lh, zh_px) = render_cc(
            &mut renderer,
            ControlCenterState {
                volume_percent: 68,
                is_muted: false,
                wifi_connected: true,
                wifi_ssid: Some("Studio-5G".to_string()),
                brightness_percent: Some(72),
                media_title: Some("we never beat".to_string()),
                media_artist: Some("秋落雨".to_string()),
                media_is_playing: true,
                cpu_percent: 12,
                memory_percent: 42,
                dock_auto_hide: true,
                desktop_icons_visible: true,
                locale: UiLocale::ZhCn,
                ..Default::default()
            },
        );
        let (rw, rh, en_px) = render_cc(
            &mut renderer,
            ControlCenterState {
                volume_percent: 44,
                is_muted: true,
                wifi_connected: false,
                wifi_ssid: Some(String::new()),
                brightness_percent: Some(85),
                media_title: Some("Midnight City".to_string()),
                media_artist: Some("M83".to_string()),
                media_is_playing: false,
                cpu_percent: 8,
                memory_percent: 38,
                dock_auto_hide: false,
                desktop_icons_visible: false,
                locale: UiLocale::EnUs,
                ..Default::default()
            },
        );
        let (out_w, out_h, combined) =
            hstack_rgba((lw, lh, &zh_px), (rw, rh, &en_px), 10, [14, 16, 22, 255]);
        if let Some(ref dir) = qa_dir {
            write_png(
                &dir.join("qa_cc_brightness_wifi_zh_en.png"),
                out_w,
                out_h,
                &combined,
            );
        }
    }
}

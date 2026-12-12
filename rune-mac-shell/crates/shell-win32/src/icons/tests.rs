use super::*;
use crate::DockAppEntry;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[test]
fn bgra_to_premultiplied_rgba_premultiplies_and_swizzles() {
    // Pixel 0: BGRA(200, 100, 50, 255) -> RGBA(50, 100, 200, 255)
    // Pixel 1: BGRA(255, 128, 0, 128)  -> RGBA(0, 64, 128, 128)
    // Pixel 2: BGRA(255, 255, 255, 0)  -> RGBA(0, 0, 0, 0)
    let bgra = [
        200, 100, 50, 255, //
        255, 128, 0, 128, //
        255, 255, 255, 0,
    ];
    let rgba = bgra_to_premultiplied_rgba(&bgra, None);
    assert_eq!(
        rgba,
        vec![
            50, 100, 200, 255, //
            0, 64, 128, 128, //
            0, 0, 0, 0,
        ]
    );
}

#[test]
fn bgra_legacy_all_zero_alpha_with_mask_restores_transparency() {
    // Two pixels with alpha == 0; first has black mask (opaque), second white mask (transparent).
    let bgra = [
        10, 20, 30, 0, //
        40, 50, 60, 0,
    ];
    let mask = [
        0, 0, 0, 0, // opaque
        255, 255, 255, 0, // transparent
    ];
    let rgba = bgra_to_premultiplied_rgba(&bgra, Some(&mask));
    assert_eq!(rgba, vec![30, 20, 10, 255, 0, 0, 0, 0]);
}

#[test]
fn bgra_legacy_all_zero_alpha_without_mask_promotes_nonblack() {
    let bgra = [
        0, 0, 0, 0, // stays transparent
        10, 20, 30, 0, // promoted to opaque
    ];
    let rgba = bgra_to_premultiplied_rgba(&bgra, None);
    assert_eq!(rgba, vec![0, 0, 0, 0, 30, 20, 10, 255]);
}

#[test]
fn extract_256px_icon_from_system_exe_and_cache() {
    let _gui_serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let notepad = PathBuf::from(r"C:\Windows\System32\notepad.exe");
    if !notepad.exists() {
        return;
    }
    let icon = extract_icon_from_path(&notepad, DEFAULT_ICON_SIZE)
        .expect("notepad.exe icon extraction should succeed");
    assert!(icon.width >= 32 && icon.height >= 32);
    assert_eq!(
        icon.width, icon.height,
        "extracted icon must always be normalized to a square 1:1 canvas"
    );
    assert_eq!(icon.pixels.len(), (icon.width * icon.height * 4) as usize);
    // Verify valid premultiplied alpha invariant on every pixel (r,g,b <= a)
    for &[r, g, b, a] in icon.pixels.as_chunks::<4>().0 {
        assert!(r <= a && g <= a && b <= a);
    }

    let cache = IconCache::default();
    assert!(cache.is_empty());
    let entry = DockAppEntry {
        app_id: "test-notepad".into(),
        title: "Notepad".into(),
        exe_path: Some(notepad),
        launch_path: None,
        hwnds: vec![],
        windows: vec![],
        is_pinned: false,
        is_running: false,
        is_active: false,
        is_flashing: false,
        unread_count: 0,
        first_seen_seq: 0,
    };
    let first = cache.get_or_extract(&entry).expect("cache should extract");
    let second = cache.get("test-notepad").expect("cache should hit");
    assert!(Arc::ptr_eq(&first, &second));
    assert_eq!(cache.len(), 1);
}

#[test]
fn to_straight_rgba_unpremultiplies_cleanly() {
    let icon = IconRgba {
        width: 3,
        height: 1,
        pixels: vec![
            50, 100, 200, 255, // opaque
            0, 64, 128, 128, // ~50% alpha
            0, 0, 0, 0, // transparent
        ],
    };
    let straight = icon.to_straight_rgba();
    assert_eq!(&straight[0..4], &[50, 100, 200, 255]);
    assert_eq!(straight[4], 0);
    assert!((straight[5] as i16 - 128).abs() <= 1);
    assert!((straight[6] as i16 - 255).abs() <= 1);
    assert_eq!(straight[7], 128);
    assert_eq!(&straight[8..12], &[0, 0, 0, 0]);
}

fn pixel_at(icon: &IconRgba, x: u32, y: u32) -> [u8; 4] {
    let idx = ((y as usize) * (icon.width as usize) + (x as usize)) * 4;
    [
        icon.pixels[idx],
        icon.pixels[idx + 1],
        icon.pixels[idx + 2],
        icon.pixels[idx + 3],
    ]
}

#[test]
fn pad_rgba_to_square_centers_tall_128x256_icon_at_exact_aspect_ratio() {
    // Simulate a tall 128x256 icon (e.g. narrow Recycle Bin bitmap) with distinct encoded pixels.
    let (w, h) = (128u32, 256u32);
    let mut src = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let idx = ((y * w + x) * 4) as usize;
            // Valid premultiplied RGBA8 (alpha = 255).
            src[idx] = (x as u8).wrapping_mul(2);
            src[idx + 1] = y as u8;
            src[idx + 2] = 180;
            src[idx + 3] = 255;
        }
    }

    let squared = pad_rgba_to_square(w, h, src.clone());
    assert_eq!(squared.width, 256);
    assert_eq!(squared.height, 256);
    assert_eq!(squared.pixels.len(), 256 * 256 * 4);

    // Centered horizontally: left padding [0..64), content [64..192), right padding [192..256).
    for y in 0..256 {
        for x in 0..64 {
            assert_eq!(pixel_at(&squared, x, y), [0, 0, 0, 0]);
        }
        for x in 192..256 {
            assert_eq!(pixel_at(&squared, x, y), [0, 0, 0, 0]);
        }
        for sx in 0..128 {
            let expected = [(sx as u8).wrapping_mul(2), y as u8, 180, 255];
            assert_eq!(pixel_at(&squared, sx + 64, y), expected);
        }
    }

    // Verify straight-alpha conversion keeps transparent margins pure zero and content crisp.
    let straight = squared.to_straight_rgba();
    assert_eq!(&straight[0..4], &[0, 0, 0, 0]);
    let center_idx = (128 * 256 + 64 + 64) * 4;
    assert_eq!(&straight[center_idx..center_idx + 4], &[128, 128, 180, 255]);
}

#[test]
fn pad_rgba_to_square_centers_wide_256x128_icon_at_exact_aspect_ratio() {
    // Simulate a wide 256x128 banner/terminal-like icon.
    let (w, h) = (256u32, 128u32);
    let mut src = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let idx = ((y * w + x) * 4) as usize;
            src[idx] = x as u8;
            src[idx + 1] = (y as u8).wrapping_mul(2);
            src[idx + 2] = 90;
            src[idx + 3] = 255;
        }
    }

    let squared = IconRgba {
        width: w,
        height: h,
        pixels: src,
    }
    .pad_to_square();
    assert_eq!(squared.width, 256);
    assert_eq!(squared.height, 256);

    // Centered vertically: top padding [0..64), content [64..192), bottom padding [192..256).
    for x in 0..256 {
        for y in 0..64 {
            assert_eq!(pixel_at(&squared, x, y), [0, 0, 0, 0]);
        }
        for y in 192..256 {
            assert_eq!(pixel_at(&squared, x, y), [0, 0, 0, 0]);
        }
        for sy in 0..128 {
            let expected = [x as u8, (sy as u8).wrapping_mul(2), 90, 255];
            assert_eq!(pixel_at(&squared, x, sy + 64), expected);
        }
    }
}

#[test]
fn pad_rgba_to_square_handles_odd_dimensions_and_square_passthrough() {
    let odd_src = vec![255u8; 3 * 5 * 4];
    let odd_sq = pad_rgba_to_square(3, 5, odd_src);
    assert_eq!((odd_sq.width, odd_sq.height), (5, 5));
    // offset_x = (5 - 3) / 2 = 1 -> opaque columns are x = 1, 2, 3; transparent x = 0, 4.
    for y in 0..5 {
        assert_eq!(pixel_at(&odd_sq, 0, y), [0, 0, 0, 0]);
        assert_eq!(pixel_at(&odd_sq, 1, y), [255, 255, 255, 255]);
        assert_eq!(pixel_at(&odd_sq, 3, y), [255, 255, 255, 255]);
        assert_eq!(pixel_at(&odd_sq, 4, y), [0, 0, 0, 0]);
    }

    let sq_src = vec![42u8; 16 * 16 * 4];
    let sq = pad_rgba_to_square(16, 16, sq_src.clone());
    assert_eq!((sq.width, sq.height), (16, 16));
    assert_eq!(sq.pixels, sq_src);
}

#[test]
fn normalize_icon_to_square_rescues_top_left_legacy_icon_without_stretching() {
    // Simulate a Windows SHIL_JUMBO 256x256 canvas containing a tall 24x48 legacy orange icon
    // stuck in the top-left corner (0..24, 0..48). Branch B must crop out the empty 200px+
    // border, Lanczos3-upscale preserving the 1:2 aspect ratio to 74x148 (~66% of 224px plate),
    // and center it onto the 224x224 pale silver-mist (#F6F7FA -> #E5E8F0) squircle plate.
    let mut canvas = vec![0u8; 256 * 256 * 4];
    for y in 0..48usize {
        for x in 0..24usize {
            let idx = (y * 256 + x) * 4;
            canvas[idx..idx + 4].copy_from_slice(&[200, 120, 40, 255]);
        }
    }

    let normalized = normalize_icon_to_square(256, 256, canvas);
    assert_eq!((normalized.width, normalized.height), (256, 256));
    for &[r, g, b, a] in normalized.pixels.as_chunks::<4>().0 {
        assert!(r <= a && g <= a && b <= a);
    }

    // Top-left old stamp corner (0..16, 0..16) must be completely transparent now.
    assert_eq!(pixel_at(&normalized, 4, 4)[3], 0);
    assert_eq!(pixel_at(&normalized, 12, 12)[3], 0);

    // Measure the centered orange glyph bounding box (distinct from neutral silver-mist plate).
    let mut min_x = 256u32;
    let mut max_x = 0u32;
    let mut min_y = 256u32;
    let mut max_y = 0u32;
    for y in 0..256u32 {
        for x in 0..256u32 {
            let [r, g, b, a] = pixel_at(&normalized, x, y);
            if a > 200 && r > 170 && b < 80 && g < 150 {
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
        }
    }
    let gw = max_x.saturating_sub(min_x) + 1;
    let gh = max_y.saturating_sub(min_y) + 1;
    assert!(
        (140..=152).contains(&gh),
        "tall legacy glyph height should upscale to ~148px (>=140), got {gh}"
    );
    assert!(
        (70..=78).contains(&gw),
        "tall 1:2 legacy glyph width must preserve aspect ratio (~74px, never stretched), got {gw}"
    );
    // Side area on the squircle plate outside the tall glyph must show pale silver-mist gradient.
    let plate_top = pixel_at(&normalized, 48, 36);
    let plate_bot = pixel_at(&normalized, 48, 220);
    assert_eq!(plate_top[3], 255);
    assert_eq!(plate_bot[3], 255);
    assert!(plate_top[0] > plate_bot[0] + 8, "plate must grade #F6F7FA -> #E5E8F0");
}

#[test]
fn normalize_icon_to_square_preserves_centered_recycle_bin_optical_margin() {
    // Normal 256x256 Recycle Bin icon whose wastebasket occupies centered [44..212) x [16..240)
    // must keep its 256x256 optical canvas untouched without distorting or over-cropping!
    let mut canvas = vec![0u8; 256 * 256 * 4];
    for y in 16..240usize {
        for x in 44..212usize {
            let idx = (y * 256 + x) * 4;
            canvas[idx..idx + 4].copy_from_slice(&[180, 190, 200, 255]);
        }
    }

    let normalized = normalize_icon_to_square(256, 256, canvas);
    assert_eq!((normalized.width, normalized.height), (256, 256));
    assert_eq!(pixel_at(&normalized, 43, 128), [0, 0, 0, 0]);
    assert_eq!(pixel_at(&normalized, 44, 128), [180, 190, 200, 255]);
    assert_eq!(pixel_at(&normalized, 211, 128), [180, 190, 200, 255]);
    assert_eq!(pixel_at(&normalized, 212, 128), [0, 0, 0, 0]);
}

#[test]
fn dual_bg_alpha_recovers_opaque_black_translucent_and_transparent_pixels() {
    // Pixel 0: opaque black glyph -> (0,0,0) on black, (0,0,0) on white => alpha=255
    // Pixel 1: opaque red          -> (0,0,220) on black, (0,0,220) on white => alpha=255
    // Pixel 2: ~50% sky blue       -> (128,64,0) on black, (255,191,127) on white => diff=127 => alpha=128
    // Pixel 3: transparent         -> (0,0,0) on black, (255,255,255) on white => diff=255 => alpha=0
    let black = [
        0, 0, 0, 0, //
        0, 0, 220, 0, //
        128, 64, 0, 0, //
        0, 0, 0, 0,
    ];
    let white = [
        0, 0, 0, 255, //
        0, 0, 220, 255, //
        255, 191, 127, 255, //
        255, 255, 255, 255,
    ];
    let rgba = decode_dual_bg_premultiplied_rgba(&black, &white);
    assert_eq!(
        rgba,
        vec![
            0, 0, 0, 255, //
            220, 0, 0, 255, //
            0, 64, 128, 128, //
            0, 0, 0, 0,
        ]
    );
}

#[test]
fn parse_app_exec_link_buffer_decodes_three_utf16_strings() {
    let mut buf = Vec::new();
    buf.extend_from_slice(&0x8000_001Bu32.to_le_bytes()); // ReparseTag
    let payload_len_pos = buf.len();
    buf.extend_from_slice(&0u16.to_le_bytes()); // ReparseDataLength
    buf.extend_from_slice(&0u16.to_le_bytes()); // Reserved
    buf.extend_from_slice(&3u32.to_le_bytes()); // Version = 3
    for s in [
        "Microsoft.WindowsTerminal_8wekyb3d8bbwe",
        "Microsoft.WindowsTerminal_8wekyb3d8bbwe!App",
        r"C:\Program Files\WindowsApps\WT\WindowsTerminal.exe",
    ] {
        for u in s.encode_utf16().chain(std::iter::once(0)) {
            buf.extend_from_slice(&u.to_le_bytes());
        }
    }
    let data_len = (buf.len() - 8) as u16;
    buf[payload_len_pos..payload_len_pos + 2].copy_from_slice(&data_len.to_le_bytes());

    let parsed = parse_app_exec_link_buffer(&buf).expect("AppExecLink should parse");
    assert_eq!(
        parsed.package_family,
        "Microsoft.WindowsTerminal_8wekyb3d8bbwe"
    );
    assert_eq!(parsed.aumid, "Microsoft.WindowsTerminal_8wekyb3d8bbwe!App");
    assert_eq!(
        parsed.exe_path,
        PathBuf::from(r"C:\Program Files\WindowsApps\WT\WindowsTerminal.exe")
    );
}

#[test]
fn mrt_logo_candidate_prefers_altform_unplated_highest_targetsize() {
    let dir = std::env::temp_dir().join(format!("rune-mrt-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp mrt dir");
    for name in [
        "AppList.png",
        "AppList.targetsize-48_contrast-black.png",
        "AppList.targetsize-96_altform-lightunplated.png",
        "AppList.targetsize-32_altform-unplated.png",
        "AppList.targetsize-256_altform-unplated.png",
    ] {
        std::fs::write(dir.join(name), b"png").expect("write dummy mrt file");
    }
    let picked =
        select_best_mrt_logo_candidate(&dir.join("AppList.png")).expect("should pick asset");
    assert_eq!(
        picked.file_name().and_then(|n| n.to_str()),
        Some("AppList.targetsize-256_altform-unplated.png")
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn apply_squircle_tile_clips_full_bleed_square_and_preserves_premul_invariants() {
    // Solid crimson 128x128 full-bleed square (`aspect_diff == 0.0`, `fill == 1.0`).
    let mut pixels = vec![0u8; 128 * 128 * 4];
    for px in pixels.as_chunks_mut::<4>().0 {
        px.copy_from_slice(&[210, 30, 45, 255]);
    }
    let src = IconRgba {
        width: 128,
        height: 128,
        pixels,
    };
    let tiled = apply_squircle_tile(&src, 128);
    assert_eq!((tiled.width, tiled.height), (128, 128));
    assert_eq!(tiled.pixels.len(), 128 * 128 * 4);

    // Premultiplied alpha invariant holds for every pixel.
    for &[r, g, b, a] in tiled.pixels.as_chunks::<4>().0 {
        assert!(r <= a && g <= a && b <= a);
    }

    // All 4 outer canvas corners must remain fully transparent (continuous squircle cut + shadow margin).
    for (x, y) in [(0, 0), (127, 0), (0, 127), (127, 127)] {
        assert_eq!(pixel_at(&tiled, x, y)[3], 0, "corner ({x},{y}) must be Alpha==0");
    }

    // Center pixel keeps crimson fill (not replaced by white/gradient tile).
    let center = pixel_at(&tiled, 64, 62);
    assert_eq!(center[3], 255);
    assert!(center[0] >= 200 && center[1] <= 40 && center[2] <= 55);

    // Top specular rim along the squircle top edge (`y = 6` AA rim crest, `y = 7` opaque inner
    // edge of 1.5px rim) is visibly brighter than interior crimson, while deeper interior
    // (`y = 10`) stays unaffected by the 1.5px rim.
    let top_rim_crest = pixel_at(&tiled, 64, 6);
    let top_rim_inner = pixel_at(&tiled, 64, 7);
    let below_rim = pixel_at(&tiled, 64, 10);
    assert!(top_rim_crest[3] >= 200);
    assert_eq!(top_rim_inner[3], 255);
    assert!(
        top_rim_crest[1] > center[1] + 20 && top_rim_inner[1] > center[1],
        "top 1.5px specular rim should lift green/blue over crimson (crest={top_rim_crest:?}, inner={top_rim_inner:?}, center={center:?})"
    );
    assert_eq!(below_rim, center, "1.5px rim must not bleed into interior");
}

#[test]
fn apply_squircle_tile_synthesizes_dominant_hue_gradient_for_chromatic_irregular_glyph() {
    // Irregular bright-blue thin vertical cross inside 128x128 transparent canvas (fill < 0.40).
    let mut pixels = vec![0u8; 128 * 128 * 4];
    for y in 16..112usize {
        for x in 54..74usize {
            let idx = (y * 128 + x) * 4;
            pixels[idx..idx + 4].copy_from_slice(&[20, 90, 240, 255]);
        }
    }
    for y in 54..74usize {
        for x in 16..112usize {
            let idx = (y * 128 + x) * 4;
            pixels[idx..idx + 4].copy_from_slice(&[20, 90, 240, 255]);
        }
    }
    let src = IconRgba {
        width: 128,
        height: 128,
        pixels,
    };
    let tiled = apply_squircle_tile(&src, 128);
    assert_eq!((tiled.width, tiled.height), (128, 128));
    for &[r, g, b, a] in tiled.pixels.as_chunks::<4>().0 {
        assert!(r <= a && g <= a && b <= a);
    }

    // Outer corners transparent.
    assert_eq!(pixel_at(&tiled, 0, 0)[3], 0);
    assert_eq!(pixel_at(&tiled, 127, 127)[3], 0);

    // Background area inside the squircle away from the cross arms (e.g. top-left & bottom-left
    // interior of tile) must be opaque with blue-dominant soft gradient (bottom more tinted than top).
    let bg_top = pixel_at(&tiled, 30, 24);
    let bg_bot = pixel_at(&tiled, 30, 102);
    assert_eq!(bg_top[3], 255);
    assert_eq!(bg_bot[3], 255);
    assert!(
        bg_bot[2] > bg_bot[0] + 15,
        "chromatic blue glyph must tint tile background blue (got {bg_bot:?})"
    );
    assert!(
        (bg_bot[2] as i32 - bg_bot[0] as i32) > (bg_top[2] as i32 - bg_top[0] as i32),
        "bottom tint (26%) must be stronger than top tint (10%): top={bg_top:?}, bot={bg_bot:?}"
    );

    // Center pixel preserves the vibrant blue glyph composited at 76% scale.
    let center = pixel_at(&tiled, 64, 62);
    assert_eq!(center[3], 255);
    assert!(center[2] >= 220 && center[0] <= 40);
}

#[test]
fn apply_squircle_tile_uses_neutral_gradient_for_achromatic_irregular_glyph() {
    // Pure monochrome dark-gray cross (saturation == 0) -> falls back to `#FFFFFF -> #E6E7EC`.
    let mut pixels = vec![0u8; 128 * 128 * 4];
    for y in 16..112usize {
        for x in 56..72usize {
            let idx = (y * 128 + x) * 4;
            pixels[idx..idx + 4].copy_from_slice(&[40, 40, 40, 255]);
        }
    }
    for y in 56..72usize {
        for x in 16..112usize {
            let idx = (y * 128 + x) * 4;
            pixels[idx..idx + 4].copy_from_slice(&[40, 40, 40, 255]);
        }
    }
    let src = IconRgba {
        width: 128,
        height: 128,
        pixels,
    };
    let tiled = apply_squircle_tile(&src, 128);
    assert_eq!((tiled.width, tiled.height), (128, 128));

    let bg_top = pixel_at(&tiled, 30, 24);
    let bg_bot = pixel_at(&tiled, 30, 102);
    assert_eq!(bg_top[3], 255);
    assert_eq!(bg_bot[3], 255);
    // Near-neutral gray-white (`#FFFFFF -> #E6E7EC`) with top brighter than bottom.
    assert!((bg_top[0] as i16 - bg_top[1] as i16).abs() <= 4);
    assert!((bg_bot[0] as i16 - bg_bot[1] as i16).abs() <= 4);
    assert!(
        bg_top[0] > bg_bot[0] + 8,
        "neutral tile should grade top (#FFFFFF) brighter than bottom (#E6E7EC): top={bg_top:?}, bot={bg_bot:?}"
    );
    assert_eq!(pixel_at(&tiled, 0, 0)[3], 0);
}

#[test]
fn fit_custom_icon_trims_transparent_margins_centers_and_adds_no_tile_background() {
    // Wide 80x40 orange rectangle tucked off-center inside a 160x160 transparent canvas.
    let mut pixels = vec![0u8; 160 * 160 * 4];
    for y in 10..50usize {
        for x in 20..100usize {
            let idx = (y * 160 + x) * 4;
            pixels[idx..idx + 4].copy_from_slice(&[240, 140, 20, 255]);
        }
    }
    let src = IconRgba {
        width: 160,
        height: 160,
        pixels,
    };
    let fitted = fit_custom_icon(&src, 128);
    assert_eq!((fitted.width, fitted.height), (128, 128));
    for &[r, g, b, a] in fitted.pixels.as_chunks::<4>().0 {
        assert!(r <= a && g <= a && b <= a);
    }

    // Aspect 2:1 fitted into 128x128 -> occupies full width x=0..128, centered y=32..96.
    // Top & bottom transparent bands MUST remain pure transparent (no synthetic tile background!).
    assert_eq!(pixel_at(&fitted, 64, 10), [0, 0, 0, 0]);
    assert_eq!(pixel_at(&fitted, 64, 118), [0, 0, 0, 0]);
    // Left/right edges of centered band and center itself contain the orange glyph.
    assert_eq!(pixel_at(&fitted, 2, 64), [240, 140, 20, 255]);
    assert_eq!(pixel_at(&fitted, 64, 64), [240, 140, 20, 255]);
    assert_eq!(pixel_at(&fitted, 125, 64), [240, 140, 20, 255]);

    // Also test WIC PNG roundtrip via `load_custom_icon_from_path`.
    let tmp_dir = std::env::temp_dir().join(format!(
        "rune-mac-shell-custom-icon-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).expect("create custom icon tmp dir");
    let png_path = tmp_dir.join("custom.png");
    let png_bytes = crate::tray::encode_rgba_png_wic(
        src.width,
        src.height,
        &src.to_straight_rgba(),
    )
    .expect("encode test custom PNG");
    std::fs::write(&png_path, &png_bytes).expect("write test custom PNG");

    let loaded = load_custom_icon_from_path(&png_path, 64).expect("load custom PNG");
    assert_eq!((loaded.width, loaded.height), (64, 64));
    assert_eq!(pixel_at(&loaded, 32, 4)[3], 0, "custom PNG must not gain tile bg");
    assert_eq!(pixel_at(&loaded, 32, 32)[3], 255);
    assert!(pixel_at(&loaded, 32, 32)[0] >= 230);

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn build_apps_launcher_icon_renders_concentric_squircle_and_colorful_3x3_grid() {
    let icon = build_apps_launcher_icon(128);
    assert_eq!((icon.width, icon.height), (128, 128));
    assert_eq!(icon.pixels.len(), 128 * 128 * 4);

    // Premultiplied alpha invariant holds across every pixel.
    for &[r, g, b, a] in icon.pixels.as_chunks::<4>().0 {
        assert!(r <= a && g <= a && b <= a);
    }

    // All 4 outer canvas edges remain strictly transparent (Alpha == 0).
    for i in 0..128 {
        assert_eq!(pixel_at(&icon, i, 0)[3], 0);
        assert_eq!(pixel_at(&icon, i, 127)[3], 0);
        assert_eq!(pixel_at(&icon, 0, i)[3], 0);
        assert_eq!(pixel_at(&icon, 127, i)[3], 0);
    }

    // Sample the 3x3 cell centers (`cx = 64, cy = 62.5, step = 128 * 0.88 * 0.262 ≈ 29.5px`).
    let step = (128.0f32 * 0.88 * 0.262).round() as i32;
    let cx = 64i32;
    let cy = 62i32;
    let red_cell = pixel_at(&icon, (cx - step) as u32, (cy - step) as u32);
    let green_cell = pixel_at(&icon, (cx - step) as u32, cy as u32);
    let teal_center = pixel_at(&icon, cx as u32, cy as u32);
    let blue_cell = pixel_at(&icon, (cx + step) as u32, cy as u32);
    let pink_cell = pixel_at(&icon, (cx + step) as u32, (cy + step) as u32);

    assert_eq!(red_cell[3], 255);
    assert!(red_cell[0] > red_cell[2] + 100, "top-left cell should be red: {red_cell:?}");
    assert_eq!(green_cell[3], 255);
    assert!(green_cell[1] > green_cell[0] + 100, "mid-left cell should be green: {green_cell:?}");
    assert_eq!(teal_center[3], 255);
    assert!(teal_center[1] > 170 && teal_center[2] > 190, "center cell should be teal: {teal_center:?}");
    assert_eq!(blue_cell[3], 255);
    assert!(blue_cell[2] > blue_cell[0] + 150, "mid-right cell should be blue: {blue_cell:?}");
    assert_eq!(pink_cell[3], 255);
    assert!(pink_cell[0] > 200 && pink_cell[2] > 70, "bottom-right cell should be pink: {pink_cell:?}");
}

#[test]
fn normalize_shell_parsing_path_collapses_interior_separators_and_preserves_prefixes() {
    assert_eq!(
        normalize_shell_parsing_path(Path::new(r"C:\Program Files (x86)\bv11\\shortcut.ico")),
        r"C:\Program Files (x86)\bv11\shortcut.ico"
    );
    assert_eq!(
        normalize_shell_parsing_path(Path::new(r"C:\Program Files\AMD\CNext\CNext\\branding_rsx.ico")),
        r"C:\Program Files\AMD\CNext\CNext\branding_rsx.ico"
    );
    assert_eq!(
        normalize_shell_parsing_path(Path::new(r"\\server\share\\apps\\demo.ico")),
        r"\\server\share\apps\demo.ico"
    );
    assert_eq!(
        normalize_shell_parsing_path(Path::new(r"\\?\C:\Apps\\demo.exe")),
        r"\\?\C:\Apps\demo.exe"
    );
    assert_eq!(
        normalize_shell_parsing_path(Path::new(r"shell:AppsFolder\dev.argus.taskmanager")),
        r"shell:AppsFolder\dev.argus.taskmanager"
    );
}

#[test]
fn extract_icon_for_shortcut_handles_double_backslash_and_falls_back_to_launch_path() {
    let notepad_with_double_sep = Path::new(r"C:\Windows\\System32\\notepad.exe");
    let extracted = extract_icon_from_path(notepad_with_double_sep, 64)
        .expect("double-backslash path should normalize cleanly");
    assert_eq!((extracted.width, extracted.height), (64, 64));

    let missing = Path::new(r"C:\__nonexistent_rune_icon__\missing.ico");
    let fallback = extract_icon_for_shortcut(
        Some(missing),
        Some(Path::new(r"C:\Windows\System32\notepad.exe")),
        64,
    )
    .expect("missing icon_path must fall back cleanly to launch_path");
    assert_eq!((fallback.width, fallback.height), (64, 64));
}

#[test]
fn apply_squircle_tile_area_downsamples_high_frequency_glyph_and_supersamples_corners() {
    // 256x256 opaque 1px checkerboard (high-frequency Nyquist stress test).
    let w = 256u32;
    let h = 256u32;
    let mut pixels = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let v = if (x + y) % 2 == 0 { 240u8 } else { 20u8 };
            let idx = ((y * w + x) * 4) as usize;
            pixels[idx] = v;
            pixels[idx + 1] = v;
            pixels[idx + 2] = v;
            pixels[idx + 3] = 255;
        }
    }
    let src = IconRgba {
        width: w,
        height: h,
        pixels,
    };
    let tile = apply_squircle_tile(&src, 128);
    assert_eq!((tile.width, tile.height), (128, 128));

    // Interior samples must average cleanly around mid-grey (~130) with zero checkerboard moire.
    let mut min_luma = 255u8;
    let mut max_luma = 0u8;
    for y in 40..88 {
        for x in 40..88 {
            let idx = ((y * 128 + x) * 4) as usize;
            assert_eq!(tile.pixels[idx + 3], 255);
            let luma = tile.pixels[idx];
            min_luma = min_luma.min(luma);
            max_luma = max_luma.max(luma);
        }
    }
    assert!(
        min_luma >= 105 && max_luma <= 155,
        "expected smooth area-averaged interior in [105, 155], got [{min_luma}, {max_luma}]"
    );

    // Top-left curved corner region must have rich partial-alpha coverage levels from 4x4 AA.
    let mut partial_alphas = std::collections::BTreeSet::new();
    for y in 4..28 {
        for x in 4..28 {
            let a = tile.pixels[((y * 128 + x) * 4) as usize + 3];
            if a > 0 && a < 255 {
                partial_alphas.insert(a);
            }
        }
    }
    assert!(
        partial_alphas.len() >= 6,
        "expected smooth 4x4 supersampled corner coverage levels, got {:?}",
        partial_alphas
    );
}

#[test]
fn dock_icon_size_256_produces_full_hd_squircle_and_supersampled_launcher_icon() {
    assert_eq!(DOCK_ICON_SIZE, 256);

    let launcher = build_apps_launcher_icon(DOCK_ICON_SIZE);
    assert_eq!((launcher.width, launcher.height), (256, 256));
    assert_eq!(launcher.pixels.len(), 256 * 256 * 4);
    for i in 0..256 {
        assert_eq!(pixel_at(&launcher, i, 0)[3], 0);
        assert_eq!(pixel_at(&launcher, i, 255)[3], 0);
        assert_eq!(pixel_at(&launcher, 0, i)[3], 0);
        assert_eq!(pixel_at(&launcher, 255, i)[3], 0);
    }

    // Top-left curved squircle corner must exhibit smooth 4x4 supersampled partial alphas.
    let mut partial_alphas = std::collections::BTreeSet::new();
    for y in 8..56 {
        for x in 8..56 {
            let a = pixel_at(&launcher, x, y)[3];
            if a > 0 && a < 255 {
                partial_alphas.insert(a);
            }
        }
    }
    assert!(
        partial_alphas.len() >= 8,
        "expected smooth 4x4 supersampled launcher corner coverage levels, got {:?}",
        partial_alphas
    );

    let tiled = apply_squircle_tile(&launcher, DOCK_ICON_SIZE);
    assert_eq!((tiled.width, tiled.height), (256, 256));
    for &[r, g, b, a] in tiled.pixels.as_chunks::<4>().0 {
        assert!(r <= a && g <= a && b <= a);
    }
}

#[test]
fn wm_geticon_timeout_is_strictly_capped_at_40ms() {
    const {
        assert!(WM_GETICON_TIMEOUT_MS > 0 && WM_GETICON_TIMEOUT_MS <= 40);
    }
}

#[test]
fn downscale_2x2_box_rgba_averages_blocks_and_preserves_premul_invariants() {
    // 4x4 checkerboard of [200, 100, 40, 255] and [40, 20, 0, 127].
    // Each 2x2 cell contains two of each -> average = [(200*2+40*2+2)/4 = 120, 60, 20, 191].
    let mut pixels = vec![0u8; 4 * 4 * 4];
    for y in 0..4usize {
        for x in 0..4usize {
            let idx = (y * 4 + x) * 4;
            let px = if (x + y) % 2 == 0 {
                [200, 100, 40, 255]
            } else {
                [40, 20, 0, 127]
            };
            pixels[idx..idx + 4].copy_from_slice(&px);
        }
    }
    let half = downscale_2x2_box_rgba(4, 4, &pixels);
    assert_eq!((half.width, half.height), (2, 2));
    for &[r, g, b, a] in half.pixels.as_chunks::<4>().0 {
        assert_eq!([r, g, b, a], [120, 60, 20, 191]);
        assert!(r <= a && g <= a && b <= a);
    }
}

#[test]
fn downscale_icon_rgba_fast_handles_power_of_two_and_non_power_of_two() {
    // 256x256 -> 64x64 uses two pure 2x2 box passes.
    let mut src_256 = vec![0u8; 256 * 256 * 4];
    for (i, px) in src_256.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let v = if i % 2 == 0 { 220u8 } else { 20u8 };
        *px = [v, v / 2, v / 4, 255];
    }
    let out_64 = downscale_icon_rgba_fast(
        IconRgba {
            width: 256,
            height: 256,
            pixels: src_256,
        },
        64,
    );
    assert_eq!((out_64.width, out_64.height), (64, 64));
    for &[r, g, b, a] in out_64.pixels.as_chunks::<4>().0 {
        assert_eq!(a, 255);
        assert!(r <= a && g <= a && b <= a);
        assert!((r as i16 - 120).abs() <= 2);
    }

    // Non-power-of-two 192x96 -> 64x32 (2x2 box to 96x48 then 8.8 fixed bilinear to 64x32).
    let src_rect = vec![80, 120, 160, 200]
        .into_iter()
        .cycle()
        .take(192 * 96 * 4)
        .collect();
    let out_rect = downscale_icon_rgba_fast(
        IconRgba {
            width: 192,
            height: 96,
            pixels: src_rect,
        },
        64,
    );
    assert_eq!((out_rect.width, out_rect.height), (64, 32));
    for &[r, g, b, a] in out_rect.pixels.as_chunks::<4>().0 {
        assert_eq!([r, g, b, a], [80, 120, 160, 200]);
        assert!(r <= a && g <= a && b <= a);
    }
}

#[test]
fn default_placeholder_icons_are_valid_concentric_squircle_tiles() {
    let pm = default_placeholder_app_icon();
    assert_eq!(
        (pm.width, pm.height),
        (DEFAULT_PLACEHOLDER_ICON_SIZE, DEFAULT_PLACEHOLDER_ICON_SIZE)
    );
    assert_eq!(pm.pixels.len(), (pm.width * pm.height * 4) as usize);
    for &[r, g, b, a] in pm.pixels.as_chunks::<4>().0 {
        assert!(r <= a && g <= a && b <= a);
    }
    // Outer 1px border must be strictly transparent (`Alpha == 0`).
    for i in 0..pm.width {
        assert_eq!(pixel_at(pm, i, 0)[3], 0);
        assert_eq!(pixel_at(pm, i, pm.height - 1)[3], 0);
        assert_eq!(pixel_at(pm, 0, i)[3], 0);
        assert_eq!(pixel_at(pm, pm.width - 1, i)[3], 0);
    }
    // Center pixel is opaque slate-glass fill.
    assert_eq!(pixel_at(pm, pm.width / 2, pm.height / 2)[3], 255);

    let straight = default_placeholder_app_icon_straight();
    assert_eq!((straight.width, straight.height), (pm.width, pm.height));
    assert_eq!(straight.pixels.len(), pm.pixels.len());

    let trash = default_placeholder_recycle_bin_icon_straight();
    assert_eq!((trash.width, trash.height), (pm.width, pm.height));

    let folder = default_placeholder_folder_icon_straight();
    assert_eq!((folder.width, folder.height), (pm.width, pm.height));
    // Folder center should be predominantly vibrant blue (b > r + 40).
    let center_idx = ((folder.height / 2) * folder.width + (folder.width / 2)) as usize * 4;
    assert_eq!(folder.pixels[center_idx + 3], 255);
    assert!(folder.pixels[center_idx + 2] > folder.pixels[center_idx] + 40);
}

#[test]
fn straight_icon_rgba_roundtrips_with_premultiplied() {
    let orig = IconRgba {
        width: 2,
        height: 1,
        pixels: vec![
            120, 60, 30, 255, // opaque
            64, 32, 16, 128, // 50% alpha
        ],
    };
    let straight = StraightIconRgba::from_premultiplied(&orig);
    let back = straight.to_premultiplied();
    assert_eq!((back.width, back.height), (2, 1));
    for (&a, &b) in orig.pixels.iter().zip(back.pixels.iter()) {
        assert!((a as i16 - b as i16).abs() <= 1);
    }
}

#[test]
fn normalize_icons_batch_parallel_preserves_order_and_builds_mipmaps() {
    assert!(normalize_icons_batch_parallel(Vec::new()).is_empty());

    let mk_icon = |r: u8, g: u8, b: u8| -> IconRgba {
        let mut pixels = Vec::with_capacity(64 * 64 * 4);
        for _ in 0..(64 * 64) {
            pixels.extend_from_slice(&[r, g, b, 255]);
        }
        IconRgba {
            width: 64,
            height: 64,
            pixels,
        }
    };

    let colors = [(220u8, 40u8, 40u8), (40, 200, 60), (40, 90, 230), (210, 170, 30)];
    let items: Vec<RawIconBatchItem> = colors
        .iter()
        .enumerate()
        .map(|(i, &(r, g, b))| RawIconBatchItem {
            icon: mk_icon(r, g, b),
            target_px: 64,
            apply_squircle: i.is_multiple_of(2),
            build_mipmaps: true,
        })
        .collect();

    let expected: Vec<IconRgba> = items
        .iter()
        .map(|item| {
            let squared = normalize_icon_to_square(
                item.icon.width,
                item.icon.height,
                item.icon.pixels.clone(),
            );
            if item.apply_squircle {
                apply_squircle_tile(&squared, item.target_px)
            } else if squared.width != item.target_px || squared.height != item.target_px {
                downscale_icon_rgba_fast(squared, item.target_px)
            } else {
                squared
            }
        })
        .collect();

    let outputs = normalize_icons_batch_parallel(items);
    assert_eq!(outputs.len(), colors.len());
    for (idx, (out, exp)) in outputs.iter().zip(expected.iter()).enumerate() {
        assert_eq!(out.icon.width, 64, "item {idx} width");
        assert_eq!(out.icon.height, 64, "item {idx} height");
        assert_eq!(out.icon.pixels, exp.pixels, "item {idx} pixels match sequential");
        let dims: Vec<(u32, u32)> = out.mipmaps.iter().map(|m| (m.width, m.height)).collect();
        assert_eq!(
            dims,
            vec![(64, 64), (32, 32), (16, 16), (8, 8), (4, 4), (2, 2), (1, 1)],
            "item {idx} mipmap chain"
        );
    }
}

#[test]
fn ico_decoder_maps_zero_dimension_to_256px_over_32_and_48() {
    let mk_png = |dim: u32, r: u8, g: u8, b: u8| -> Vec<u8> {
        let mut straight = Vec::with_capacity((dim * dim * 4) as usize);
        for _ in 0..(dim * dim) {
            straight.extend_from_slice(&[r, g, b, 255]);
        }
        crate::tray::encode_rgba_png_wic(dim, dim, &straight).expect("encode PNG frame")
    };

    let f32_png = mk_png(32, 230, 30, 30);
    let f48_png = mk_png(48, 30, 220, 40);
    let f256_png = mk_png(256, 25, 95, 240);

    let frames: [(u8, &[u8]); 3] = [(32, &f32_png), (48, &f48_png), (0, &f256_png)];
    let mut ico = Vec::new();
    // ICONDIR header: reserved=0, type=1, count=3
    ico.extend_from_slice(&0u16.to_le_bytes());
    ico.extend_from_slice(&1u16.to_le_bytes());
    ico.extend_from_slice(&(frames.len() as u16).to_le_bytes());

    let mut offset = 6 + frames.len() * 16;
    for &(b_dim, payload) in &frames {
        ico.push(b_dim); // bWidth (0 == 256)
        ico.push(b_dim); // bHeight (0 == 256)
        ico.push(0); // bColorCount
        ico.push(0); // bReserved
        ico.extend_from_slice(&1u16.to_le_bytes()); // wPlanes
        ico.extend_from_slice(&32u16.to_le_bytes()); // wBitCount
        ico.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        ico.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += payload.len();
    }
    for &(_, payload) in &frames {
        ico.extend_from_slice(payload);
    }

    let decoded = decode_largest_ico_or_image_bytes(&ico).expect("decode synthetic multi-frame .ico");
    assert_eq!((decoded.width, decoded.height), (256, 256));
    let center = pixel_at(&decoded, 128, 128);
    assert_eq!(center[3], 255);
    assert!(
        center[2] > 220 && center[0] < 45 && center[1] < 120,
        "must select 0x0 (256x256) blue frame over 32x32 and 48x48, got {center:?}"
    );
}

fn nearest_upscale(native: &[u8], n: usize, side: usize, half_pixel: bool) -> Vec<u8> {
    let map = |x: usize| {
        if half_pixel {
            ((2 * x + 1) * n) / (2 * side)
        } else {
            (x * n) / side
        }
    };
    let mut out = vec![0u8; side * side * 4];
    for y in 0..side {
        for x in 0..side {
            let s = (map(y) * n + map(x)) * 4;
            let d = (y * side + x) * 4;
            out[d..d + 4].copy_from_slice(&native[s..s + 4]);
        }
    }
    out
}

fn legacy_native_icon(n: usize) -> Vec<u8> {
    // Opaque disc with a 1px transparent margin and a two-tone split so blocks differ.
    let mut px = vec![0u8; n * n * 4];
    let c = n as f32 * 0.5;
    for y in 0..n {
        for x in 0..n {
            let dx = x as f32 + 0.5 - c;
            let dy = y as f32 + 0.5 - c;
            if dx * dx + dy * dy <= (c - 1.0) * (c - 1.0) {
                let i = (y * n + x) * 4;
                let v = if x < n / 2 { [30, 140, 220, 255] } else { [240, 90, 40, 255] };
                px[i..i + 4].copy_from_slice(&v);
            }
        }
    }
    px
}

#[test]
fn collapse_nearest_upscale_recovers_integer_and_fractional_native_frames() {
    for (n, half) in [(32usize, false), (48, false), (48, true), (24, true)] {
        let native = legacy_native_icon(n);
        let big = nearest_upscale(&native, n, 256, half);
        let (side, small) =
            collapse_nearest_upscale(256, 256, &big).expect("nearest blow-up must be detected");
        assert_eq!(side as usize, n, "half_pixel={half}");
        assert_eq!(small, native, "native {n}px frame must round-trip exactly");
    }
}

#[test]
fn collapse_nearest_upscale_ignores_antialiased_high_res_icons() {
    // 256px anti-aliased disc: smooth edge coverage cannot be reproduced from any 16..64 grid.
    let side = 256usize;
    let mut px = vec![0u8; side * side * 4];
    let c = side as f32 * 0.5;
    for y in 0..side {
        for x in 0..side {
            let d = ((x as f32 + 0.5 - c).powi(2) + (y as f32 + 0.5 - c).powi(2)).sqrt();
            let a = (110.0 - d + 0.5).clamp(0.0, 1.0);
            let i = (y * side + x) * 4;
            let a_u8 = (a * 255.0).round() as u8;
            px[i..i + 4].copy_from_slice(&[a_u8, a_u8 / 2, a_u8 / 3, a_u8]);
        }
    }
    assert!(collapse_nearest_upscale(256, 256, &px).is_none());
}

#[test]
fn normalize_routes_nearest_upscaled_legacy_icon_through_lanczos_branch() {
    let native = legacy_native_icon(32);
    let big = nearest_upscale(&native, 32, 256, false);
    let out = normalize_icon_to_square(256, 256, big);
    assert_eq!((out.width, out.height), (256, 256));
    // Branch A would stretch the blue disc edge to x ~= 23; Branch B shrinks the glyph to 148px
    // on the silver plate, so (40, 128) must be plate, not blue glyph.
    let i = (128 * 256 + 40) * 4;
    let (r, g, a) = (out.pixels[i], out.pixels[i + 1], out.pixels[i + 3]);
    assert!(a > 200 && r > 180 && g > 180, "expected silver plate, got rgba[{i}]={:?}", &out.pixels[i..i + 4]);
}

#[test]
fn extract_icon_for_app_handles_non_ascii_launch_paths_crossing_byte_17() {
    let _gui_serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let notepad = PathBuf::from(r"C:\Windows\System32\notepad.exe");
    if !notepad.exists() {
        return;
    }

    // Paths whose byte offset 17 falls strictly inside a multi-byte UTF-8 CJK character.
    let cjk_paths = [
        r"C:\Users\张三丰\AppData\Roaming\Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar\QQ.lnk",
        r"D:\常用软件目录\QQ\QQ.exe",
        r"C:\Users\admin\桌面\app.lnk",
        r"SHELL:APPSFOLDER\NonExistent!App",
        r"shell:appsfolder\",
    ];

    for raw_launch in cjk_paths {
        let entry = DockAppEntry {
            app_id: "test.cjk.notepad".into(),
            title: "Notepad".into(),
            exe_path: Some(notepad.clone()),
            launch_path: Some(PathBuf::from(raw_launch)),
            hwnds: vec![],
            windows: vec![],
            is_pinned: true,
            is_running: false,
            is_active: false,
            is_flashing: false,
            unread_count: 0,
            first_seen_seq: 0,
        };
        let icon = extract_icon_for_app(&entry, DOCK_ICON_SIZE)
            .expect("non-ASCII launch_path must not panic and must fall back cleanly to exe_path");
        assert_eq!((icon.width, icon.height), (DOCK_ICON_SIZE, DOCK_ICON_SIZE));
    }
}

#[test]
fn shell_item_bgra_to_premultiplied_rgba_preserves_pargb32_and_interior_black() {
    // 1. Already-premultiplied PARGB32 (`b, g, r <= a` with partial alpha) must NOT be
    //    double-premultiplied (`100` at `a = 128` stays `100`, not darkened to `50`).
    let pargb = [
        20u8, 60, 100, 128, // premultiplied (R=100, G=60, B=20, A=128)
        40, 80, 200, 255, // opaque
    ];
    let out_pargb = shell_item_bgra_to_premultiplied_rgba(2, 1, 32, &pargb);
    assert_eq!(out_pargb, vec![100, 60, 20, 128, 200, 80, 40, 255]);

    // 2. Legacy 32bpp all-zero-alpha 3x3 icon with pure-black `[0,0,0,0]` border AND an enclosed
    //    pure-black `[0,0,0,0]` center inside an opaque colored ring: border stays transparent
    //    (`a = 0`), while the enclosed interior black pixel stays opaque black (`[0,0,0,255]`)!
    let mut legacy_3x3 = vec![0u8; 9 * 4];
    for &(x, y) in &[(1usize, 0usize), (0, 1), (2, 1), (1, 2)] {
        let i = (y * 3 + x) * 4;
        legacy_3x3[i..i + 4].copy_from_slice(&[30, 140, 240, 0]);
    }
    let out_legacy = shell_item_bgra_to_premultiplied_rgba(3, 3, 32, &legacy_3x3);
    assert_eq!(&out_legacy[0..4], &[0, 0, 0, 0], "outer corner transparent");
    let center = 4 * 4;
    assert_eq!(
        &out_legacy[center..center + 4],
        &[0, 0, 0, 255],
        "enclosed interior black pixel must remain opaque"
    );

    // 3. True 24bpp bitmap promoted via GetDIBits keeps every pixel opaque, even pure black.
    let bpp24 = [0u8, 0, 0, 0, 10, 20, 30, 0];
    let out_24 = shell_item_bgra_to_premultiplied_rgba(2, 1, 24, &bpp24);
    assert_eq!(out_24, vec![0, 0, 0, 255, 30, 20, 10, 255]);
}

use super::*;

fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT {
        left,
        top,
        right,
        bottom,
    }
}

#[test]
fn compute_visible_crop_strips_win11_7px_invisible_border() {
    // Standard Win11 window: 7px invisible resize shadow on left, right, bottom; 0px on top.
    let raw = rect(100, 100, 914, 707); // 814x607
    let vis = rect(107, 100, 907, 700); // 800x600
    assert_eq!(compute_visible_crop(raw, vis, 814, 607), Some((7, 0, 800, 600)));
}

#[test]
fn compute_visible_crop_handles_maximized_windows() {
    // Case 1: WGC delivers full GetWindowRect including 8px off-screen resize borders.
    let raw = rect(-8, 20, 1928, 1088); // 1936x1068
    let vis = rect(0, 28, 1920, 1080); // 1920x1052
    assert_eq!(
        compute_visible_crop(raw, vis, 1936, 1068),
        Some((8, 8, 1920, 1052))
    );

    // Case 2: WGC delivers an already extended-frame-trimmed surface matching vis_rc.
    assert_eq!(
        compute_visible_crop(raw, vis, 1920, 1052),
        Some((0, 0, 1920, 1052))
    );

    // Case 3: Borderless maximized window where raw == vis.
    let exact = rect(0, 28, 1920, 1080);
    assert_eq!(
        compute_visible_crop(exact, exact, 1920, 1052),
        Some((0, 0, 1920, 1052))
    );
}

#[test]
fn compute_visible_crop_clamps_bounds_during_resize() {
    // Window grew faster than pool recreated: content is smaller than vis_rc.
    let raw = rect(100, 100, 1114, 907); // 1014x807
    let vis = rect(107, 100, 1107, 900); // 1000x800
    assert_eq!(
        compute_visible_crop(raw, vis, 500, 400),
        Some((7, 0, 493, 400))
    );

    // Custom chrome where vis.left < raw.left clamps crop origin cleanly to 0.
    let raw_small = rect(105, 105, 905, 705);
    let vis_wide = rect(100, 100, 910, 710);
    assert_eq!(
        compute_visible_crop(raw_small, vis_wide, 800, 600),
        Some((0, 0, 800, 600))
    );

    // Crop offset strictly beyond texture bounds yields None.
    let raw_off = rect(0, 0, 200, 200);
    let vis_off = rect(50, 50, 150, 150);
    assert_eq!(compute_visible_crop(raw_off, vis_off, 32, 32), None);
}

#[test]
fn compute_visible_crop_rejects_invalid_rects() {
    assert_eq!(
        compute_visible_crop(rect(100, 100, 100, 500), rect(100, 100, 100, 500), 800, 600),
        None
    );
    assert_eq!(
        compute_visible_crop(rect(500, 100, 100, 500), rect(100, 100, 400, 400), 800, 600),
        None
    );
    assert_eq!(
        compute_visible_crop(rect(100, 100, 900, 700), rect(400, 400, 200, 200), 800, 600),
        None
    );
    assert_eq!(
        compute_visible_crop(rect(100, 100, 900, 700), rect(107, 100, 893, 693), 0, 600),
        None
    );
    assert_eq!(
        compute_visible_crop(rect(100, 100, 900, 700), rect(107, 100, 893, 693), 800, 0),
        None
    );
}

#[test]
fn mailbox_overwrites_unconsumed_frames_and_advances_seq_monotonically() {
    let mb = LatestFrameMailbox::<u32>::new();
    assert_eq!(mb.frame_seq(), 0);
    assert_eq!(mb.last_size(), (0, 0));
    assert_eq!(mb.take_latest(), None);

    // Publish 1 -> empty slot, nothing displaced.
    let (seq1, disp1) = mb.publish(101, 800, 600);
    assert_eq!(seq1, Some(1));
    assert_eq!(disp1, None);
    assert_eq!(mb.frame_seq(), 1);
    assert_eq!(mb.last_size(), (800, 600));

    // Publish 2 before consuming 1 -> frame 101 returned outside lock for immediate Close/Drop.
    let (seq2, disp2) = mb.publish(202, 1024, 768);
    assert_eq!(seq2, Some(2));
    assert_eq!(disp2, Some(101));
    assert_eq!(mb.frame_seq(), 2);
    assert_eq!(mb.last_size(), (1024, 768));

    // Publish 3 -> frame 202 displaced.
    let (seq3, disp3) = mb.publish(303, 1280, 720);
    assert_eq!(seq3, Some(3));
    assert_eq!(disp3, Some(202));
    assert_eq!(mb.frame_seq(), 3);
    assert_eq!(mb.last_size(), (1280, 720));

    // Consumer gets only the freshest frame (303); second take returns None while seq stays 3.
    assert_eq!(mb.take_latest(), Some(303));
    assert_eq!(mb.take_latest(), None);
    assert_eq!(mb.frame_seq(), 3);

    // Publish 4 then close_and_drain returns 404 and rejects subsequent publishes.
    let (seq4, disp4) = mb.publish(404, 1920, 1080);
    assert_eq!(seq4, Some(4));
    assert_eq!(disp4, None);
    assert_eq!(mb.close_and_drain(), Some(404));
    assert!(mb.is_closed());
    assert_eq!(mb.close_and_drain(), None);

    let (seq5, rejected) = mb.publish(505, 640, 480);
    assert_eq!(seq5, None);
    assert_eq!(rejected, Some(505));
    assert_eq!(mb.frame_seq(), 4);
}

#[test]
fn bgra_visibility_probe_distinguishes_empty_black_and_visible_pixels() {
    // Transparent all-zero frame -> false.
    let empty = vec![0u8; 4 * 4 * 4];
    assert!(!bgra_buffer_has_visible_content(&empty, 4, 4, 16));

    // Opaque pitch-black frame (R=G=B=0, A=255) -> false.
    let mut pitch_black = vec![0u8; 4 * 4 * 4];
    for px in pitch_black.as_chunks_mut::<4>().0 {
        px[3] = 255;
    }
    assert!(!bgra_buffer_has_visible_content(&pitch_black, 4, 4, 16));

    // Non-zero RGB with alpha == 0 (transparent uncomposited garbage) -> false.
    let mut ghost = vec![0u8; 4 * 4 * 4];
    ghost[0] = 200;
    ghost[1] = 180;
    ghost[2] = 160;
    ghost[3] = 0;
    assert!(!bgra_buffer_has_visible_content(&ghost, 4, 4, 16));

    // Padded row_pitch (32 bytes per row for 4px = 16 bytes) with 1 visible pixel on row 2.
    let mut padded = vec![0u8; 4 * 32];
    // Put bright bytes in padding region of row 0 (must be ignored!).
    padded[16] = 255;
    padded[17] = 255;
    padded[18] = 255;
    padded[19] = 255;
    assert!(!bgra_buffer_has_visible_content(&padded, 4, 4, 32));

    // Put a real visible dark-theme pixel (#1E1E22, A=255) inside valid pixel columns of row 2.
    let off = 2 * 32 + 2 * 4;
    padded[off] = 0x22;
    padded[off + 1] = 0x1E;
    padded[off + 2] = 0x1E;
    padded[off + 3] = 0xFF;
    assert!(bgra_buffer_has_visible_content(&padded, 4, 4, 32));
}

#[test]
fn start_and_single_capture_reject_zero_or_invalid_hwnd() {
    let err = LiveWindowCapture::start(0, None)
        .err()
        .expect("zero HWND must return Err");
    assert!(
        err.contains("HWND"),
        "expected descriptive HWND error, got: {err}"
    );

    let invalid_err = LiveWindowCapture::start(0x7FFF_0000_1234_isize, None)
        .err()
        .expect("invalid HWND must return Err");
    assert!(
        invalid_err.contains("HWND"),
        "expected descriptive invalid HWND error, got: {invalid_err}"
    );

    assert!(capture_single_bgra_frame(0, Duration::from_millis(50)).is_none());
}

#[test]
fn d3d11_gpu_staging_probe_detects_empty_and_visible_textures() {
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_BIND_SHADER_RESOURCE, D3D11_SUBRESOURCE_DATA, D3D11_USAGE_DEFAULT,
    };

    let (device, context) =
        create_bgra_d3d11_device().expect("D3D11 hardware or WARP device");

    let make_tex = |w: u32, h: u32, pixels: &[u8]| -> ID3D11Texture2D {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            ..Default::default()
        };
        let init = D3D11_SUBRESOURCE_DATA {
            pSysMem: pixels.as_ptr().cast(),
            SysMemPitch: w * 4,
            SysMemSlicePitch: 0,
        };
        let mut tex_opt = None;
        unsafe { device.CreateTexture2D(&desc, Some(&init), Some(&mut tex_opt)) }
            .expect("CreateTexture2D");
        tex_opt.expect("non-null texture")
    };

    // 1. Small 64x64 path: all-transparent -> false; visible pixel -> true.
    let mut small = vec![0u8; 64 * 64 * 4];
    let small_empty_tex = make_tex(64, 64, &small);
    assert!(!check_frame_has_visible_content(
        &device,
        &context,
        &small_empty_tex,
        64,
        64
    ));

    let mid = (32 * 64 + 32) * 4;
    small[mid] = 48;
    small[mid + 1] = 42;
    small[mid + 2] = 40;
    small[mid + 3] = 255;
    let small_vis_tex = make_tex(64, 64, &small);
    assert!(check_frame_has_visible_content(
        &device,
        &context,
        &small_vis_tex,
        64,
        64
    ));

    // 2. Large 1280x720 5-tile probe path: pitch-black opaque -> false; center tile pixel -> true.
    let mut large = vec![0u8; 1280 * 720 * 4];
    for px in large.as_chunks_mut::<4>().0 {
        px[3] = 255;
    }
    let large_black_tex = make_tex(1280, 720, &large);
    assert!(!check_frame_has_visible_content(
        &device,
        &context,
        &large_black_tex,
        1280,
        720
    ));

    let center = (360 * 1280 + 640) * 4;
    large[center] = 90;
    large[center + 1] = 90;
    large[center + 2] = 95;
    large[center + 3] = 255;
    let large_vis_tex = make_tex(1280, 720, &large);
    assert!(check_frame_has_visible_content(
        &device,
        &context,
        &large_vis_tex,
        1280,
        720
    ));
}

#[test]
fn mailbox_wait_does_not_lose_wakeup_when_publish_or_close_precedes_arm() {
    // Reproduce the exact lost-wakeup window where `publish()` runs while `waiters == 0`
    // (leaving `*signal.lock == 0`) right before the consumer arms the waiter.
    let mb = LatestFrameMailbox::<u32>::new();
    let (seq, _) = mb.publish(42, 640, 480);
    assert_eq!(seq, Some(1));
    assert_eq!(*mb.signal.lock.lock().unwrap(), 0);

    let started = Instant::now();
    let woke = mb.wait_for_frame_until_armed(0, started + Duration::from_secs(2));
    assert!(woke, "armed wait must detect already-published frame immediately");
    assert!(
        started.elapsed() < Duration::from_millis(200),
        "armed wait stalled instead of waking immediately: {:?}",
        started.elapsed()
    );
    assert_eq!(mb.signal.waiters.load(Ordering::SeqCst), 0);
    assert_eq!(mb.take_latest(), Some(42));

    // Same race window for `close_and_drain()` firing before arming.
    let mb_closed = LatestFrameMailbox::<u32>::new();
    let _ = mb_closed.close_and_drain();
    assert_eq!(*mb_closed.signal.lock.lock().unwrap(), 0);

    let started_close = Instant::now();
    let woke_close =
        mb_closed.wait_for_frame_until_armed(0, started_close + Duration::from_secs(2));
    assert!(woke_close, "armed wait must detect closed mailbox immediately");
    assert!(
        started_close.elapsed() < Duration::from_millis(200),
        "armed wait on closed mailbox stalled: {:?}",
        started_close.elapsed()
    );
    assert_eq!(mb_closed.signal.waiters.load(Ordering::SeqCst), 0);
}

#[test]
fn mailbox_concurrent_publish_and_wait_never_loses_wakeup() {
    const ROUNDS: u64 = 150;
    let mb = Arc::new(LatestFrameMailbox::<u64>::new());
    let step_gate = Arc::new((Mutex::new(0u64), Condvar::new()));

    let mb_prod = Arc::clone(&mb);
    let gate_prod = Arc::clone(&step_gate);
    let producer = std::thread::spawn(move || {
        for round in 1..=ROUNDS {
            let mut g = gate_prod.0.lock().unwrap_or_else(|e| e.into_inner());
            while *g < round {
                g = gate_prod.1.wait(g).unwrap_or_else(|e| e.into_inner());
            }
            drop(g);
            if round % 3 == 0 {
                std::thread::yield_now();
            }
            let (_seq, displaced) = mb_prod.publish(round, 800, 600);
            let _ = displaced;
        }
    });

    let mut seen_seq = 0u64;
    for round in 1..=ROUNDS {
        {
            let mut g = step_gate.0.lock().unwrap_or_else(|e| e.into_inner());
            *g = round;
            step_gate.1.notify_all();
        }
        if round % 2 == 0 {
            std::thread::yield_now();
        }
        let woke = mb.wait_for_frame_until(seen_seq, Instant::now() + Duration::from_millis(500));
        assert!(woke, "lost wakeup on round {round} (seen_seq={seen_seq})");
        let (seq, val) = mb
            .take_latest_with_seq()
            .expect("frame must be present after wake");
        assert_eq!(seq, round);
        assert_eq!(val, round);
        seen_seq = seq;
    }

    producer.join().expect("producer thread joined cleanly");
    assert_eq!(mb.signal.waiters.load(Ordering::SeqCst), 0);
}

#[test]
fn compute_thumbnail_target_size_preserves_aspect_without_upscaling() {
    assert_eq!(compute_thumbnail_target_size(0, 100, 384, 260), None);
    assert_eq!(compute_thumbnail_target_size(100, 0, 384, 260), None);
    assert_eq!(compute_thumbnail_target_size(100, 100, 0, 260), None);
    assert_eq!(compute_thumbnail_target_size(320, 200, 384, 260), Some((320, 200)));
    assert_eq!(compute_thumbnail_target_size(1920, 1080, 384, 260), Some((384, 216)));
    assert_eq!(compute_thumbnail_target_size(1000, 1000, 384, 260), Some((260, 260)));
}

#[test]
fn gpu_thumbnail_downscaler_converts_bgra_to_rgba_crops_border_and_rejects_empty() {
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_BIND_SHADER_RESOURCE, D3D11_SUBRESOURCE_DATA, D3D11_USAGE_DEFAULT,
    };

    let (device, _context) =
        create_bgra_d3d11_device().expect("D3D11 hardware or WARP device");
    let downscaler = WgcThumbnailDownscaler::new(&device, 384, 260).expect("downscaler init");

    let (w, h) = (1920u32, 1080u32);
    let mut pixels = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let off = ((y * w + x) * 4) as usize;
            let in_crop = (8..1912).contains(&x) && y < 1072;
            if in_crop {
                // BGRA interior: B=32, G=144, R=224, A=255 -> RGBA [224, 144, 32, 255]
                pixels[off] = 32;
                pixels[off + 1] = 144;
                pixels[off + 2] = 224;
                pixels[off + 3] = 255;
            } else {
                // Poisoned green border outside crop region (must never bleed in).
                pixels[off] = 0;
                pixels[off + 1] = 255;
                pixels[off + 2] = 0;
                pixels[off + 3] = 255;
            }
        }
    }

    let make_tex = |data: &[u8]| -> ID3D11Texture2D {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            ..Default::default()
        };
        let init = D3D11_SUBRESOURCE_DATA {
            pSysMem: data.as_ptr().cast(),
            SysMemPitch: w * 4,
            SysMemSlicePitch: 0,
        };
        let mut tex_opt = None;
        unsafe { device.CreateTexture2D(&desc, Some(&init), Some(&mut tex_opt)) }
            .expect("CreateTexture2D");
        tex_opt.expect("non-null texture")
    };

    let tex = make_tex(&pixels);
    let mut out = Vec::new();
    let (dw, dh) = downscaler
        .downscale_texture_crop_into(&tex, 8, 0, 1904, 1072, &mut out)
        .expect("downscaled crop");
    assert_eq!((dw, dh), (384, 216));
    for y in 0..dh {
        for x in 0..dw {
            let off = ((y * dw + x) * 4) as usize;
            let [r, g, b, a] = [out[off], out[off + 1], out[off + 2], out[off + 3]];
            assert!(
                (r as i32 - 224).abs() <= 2
                    && (g as i32 - 144).abs() <= 2
                    && (b as i32 - 32).abs() <= 2
                    && a == 255,
                "unexpected RGBA at ({x},{y}): [{r}, {g}, {b}, {a}]"
            );
        }
    }

    let empty = vec![0u8; (w * h * 4) as usize];
    let empty_tex = make_tex(&empty);
    let (ew, eh) = downscaler
        .downscale_texture_crop_into(&empty_tex, 8, 0, 1904, 1072, &mut out)
        .expect("downscaled empty");
    assert_eq!((ew, eh), (384, 216));
    assert!(out.as_chunks::<4>().0.iter().all(|px| px[3] == 0));
    assert!(shell_win32::window_snapshot_body_is_dead(
        ew,
        eh,
        1904,
        &out
    ));
}

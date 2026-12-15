use super::*;

#[test]
fn genie_mesh_rows_endpoints_and_monotonicity_hold() {
    let win = GenieRect {
        x: 120.0,
        y: 80.0,
        w: 1000.0,
        h: 700.0,
    };
    let icon = GenieRect {
        x: 900.0,
        y: 1360.0,
        w: 48.0,
        h: 48.0,
    };

    let at_start = compute_genie_mesh_rows(win, icon, 0.0);
    assert_eq!(at_start.len(), GENIE_MESH_ROWS + 1);
    assert!((at_start[0].0 - win.x).abs() < 1e-6);
    assert!((at_start[0].1 - win.right()).abs() < 1e-6);
    assert!((at_start[0].2 - win.y).abs() < 1e-6);
    assert!((at_start[GENIE_MESH_ROWS].2 - win.bottom()).abs() < 1e-6);

    let at_mid = compute_genie_mesh_rows(win, icon, 0.5);
    for pair in at_mid.windows(2) {
        assert!(pair[0].2 <= pair[1].2 + 1e-9);
        assert!(pair[0].0 < pair[0].1);
    }
    let top_w = at_mid[0].1 - at_mid[0].0;
    let bot_w = at_mid[GENIE_MESH_ROWS].1 - at_mid[GENIE_MESH_ROWS].0;
    assert!(top_w > bot_w, "funnel top must remain wider than pinched throat at p=0.5");

    let at_end = compute_genie_mesh_rows(win, icon, 1.0);
    for &(l, r, y) in &at_end {
        assert!(
            y >= icon.y && y <= icon.bottom(),
            "collapsed tail y={y} must stay inside icon [{}..{}]",
            icon.y,
            icon.bottom()
        );
        assert!(
            l >= icon.x && r <= icon.right() && l < r,
            "collapsed tail [{l}..{r}] must stay strictly inside icon [{}..{}]",
            icon.x,
            icon.right()
        );
    }
}

#[test]
fn genie_rect_union_and_look_flat_work_cleanly() {
    let a = GenieRect {
        x: 100.0,
        y: 200.0,
        w: 400.0,
        h: 300.0,
    };
    let b = GenieRect {
        x: 600.0,
        y: 900.0,
        w: 48.0,
        h: 48.0,
    };
    let u = a.union(&b);
    assert_eq!(u.x, 100.0);
    assert_eq!(u.y, 200.0);
    assert_eq!(u.w, 548.0);
    assert_eq!(u.h, 748.0);

    let flat = GenieLook::flat(800.0, 600.0);
    assert_eq!(flat.radius, 0.0);
    assert_eq!(flat.shadow, 0.0);
    assert_eq!(flat.margin, 0.0);
}

#[test]
fn placeholder_bgra_clamps_dimensions_and_composites_icon() {
    let (zw, zh, zbuf) = synthesize_genie_placeholder_bgra(0, 0, None);
    assert_eq!((zw, zh), (320, 220));
    assert_eq!(zbuf.len(), 320 * 220 * 4);

    let (sw, sh, _) = synthesize_genie_placeholder_bgra(40, 20, None);
    assert_eq!((sw, sh), (128, 96));

    let (lw, lh, plain_buf) = synthesize_genie_placeholder_bgra(1920, 1080, None);
    assert_eq!((lw, lh), (640, 360));
    assert_eq!(plain_buf.len(), 640 * 360 * 4);

    // Straight RGBA bright red icon (16x16) composited over center of the same card.
    let mut icon = Vec::with_capacity(16 * 16 * 4);
    for _ in 0..(16 * 16) {
        icon.extend_from_slice(&[240, 32, 48, 255]);
    }
    let (cw, ch, icon_buf) = synthesize_genie_placeholder_bgra(1920, 1080, Some((16, 16, &icon)));
    assert_eq!((cw, ch), (640, 360));
    let center_idx = ((ch as usize / 2) * cw as usize + (cw as usize / 2)) * 4;
    // Red R=240 (offset +2 in BGRA), G=32 (+1), B=48 (+0)
    assert_eq!(icon_buf[center_idx], 48);
    assert_eq!(icon_buf[center_idx + 1], 32);
    assert_eq!(icon_buf[center_idx + 2], 240);
    assert_eq!(icon_buf[center_idx + 3], 255);
    assert_ne!(
        &plain_buf[center_idx..center_idx + 3],
        &icon_buf[center_idx..center_idx + 3]
    );
}

fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    fn crc32(bytes: &[u8]) -> u32 {
        let mut c = 0xffff_ffffu32;
        for &b in bytes {
            c ^= u32::from(b);
            for _ in 0..8 {
                c = if c & 1 != 0 {
                    0xedb8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
        }
        !c
    }
    fn write_chunk(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend_from_slice(tag);
        out.extend_from_slice(data);
        let crc = crc32(&out[start..]);
        out.extend_from_slice(&crc.to_be_bytes());
    }

    let row_bytes = width as usize * 4;
    let mut raw = Vec::with_capacity((row_bytes + 1) * height as usize);
    for y in 0..height as usize {
        raw.push(0); // filter = None
        let s = y * row_bytes;
        raw.extend_from_slice(&rgba[s..s + row_bytes]);
    }

    let mut zlib = Vec::with_capacity(raw.len() + (raw.len() / 65535 + 2) * 5 + 6);
    zlib.extend_from_slice(&[0x78, 0x01]);
    let chunks: Vec<&[u8]> = if raw.is_empty() {
        vec![&[]]
    } else {
        raw.chunks(65535).collect()
    };
    for (idx, block) in chunks.iter().enumerate() {
        let last = u8::from(idx + 1 == chunks.len());
        zlib.push(last);
        let len = block.len() as u16;
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(block);
    }
    let mut s1 = 1u32;
    let mut s2 = 0u32;
    for &b in &raw {
        s1 = (s1 + u32::from(b)) % 65521;
        s2 = (s2 + s1) % 65521;
    }
    let adler = (s2 << 16) | s1;
    zlib.extend_from_slice(&adler.to_be_bytes());

    let mut png = Vec::with_capacity(zlib.len() + 64);
    png.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);
    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8;
    ihdr[9] = 6; // RGBA
    write_chunk(&mut png, b"IHDR", &ihdr);
    write_chunk(&mut png, b"IDAT", &zlib);
    write_chunk(&mut png, b"IEND", &[]);
    png
}

#[test]
fn render_genie_gpu_contact_sheet_and_verify_invariants() {
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_USAGE_STAGING,
    };

    let Ok(mut gpu) = GpuGenieOverlay::new() else {
        return;
    };

    let panel_w = 420u32;
    let panel_h = 460u32;
    let win = GenieRect {
        x: 36.0,
        y: 28.0,
        w: 320.0,
        h: 220.0,
    };
    let icon = GenieRect {
        x: 274.0,
        y: 392.0,
        w: 44.0,
        h: 44.0,
    };
    let look = GenieLook {
        w: win.w as f32,
        h: win.h as f32,
        margin: 0.0,
        radius: 10.0,
        sigma: 1.0,
        shadow: 0.0,
        drop_y: 0.0,
    };

    // Build a crisp realistic window BGRA texture (traffic lights + header + sidebar + cards).
    let tw = win.w as u32;
    let th = win.h as u32;
    let mut tex_bgra = vec![0u8; (tw * th * 4) as usize];
    for y in 0..th {
        for x in 0..tw {
            let (mut r, mut g, mut b) = if y < 28 {
                (46u8, 49u8, 58u8)
            } else if x < 76 {
                (34u8, 37u8, 46u8)
            } else if (y / 24 + x / 48) % 2 == 0 {
                (236u8, 240u8, 248u8)
            } else {
                (214u8, 224u8, 242u8)
            };
            if (x as i32 - 18).pow(2) + (y as i32 - 14).pow(2) <= 25 {
                (r, g, b) = (255, 95, 87);
            } else if (x as i32 - 34).pow(2) + (y as i32 - 14).pow(2) <= 25 {
                (r, g, b) = (254, 188, 46);
            } else if (x as i32 - 50).pow(2) + (y as i32 - 14).pow(2) <= 25 {
                (r, g, b) = (40, 200, 64);
            }
            if x <= 1 || y <= 1 || x + 2 >= tw || y + 2 >= th {
                (r, g, b) = (92, 146, 255);
            }
            let i = ((y * tw + x) * 4) as usize;
            tex_bgra[i] = b;
            tex_bgra[i + 1] = g;
            tex_bgra[i + 2] = r;
            tex_bgra[i + 3] = 255;
        }
    }

    gpu.set_area(0, 0, panel_w, panel_h, 0)
        .expect("set_area for offscreen Genie test");
    gpu.update_texture_bgra(&tex_bgra, tw, th)
        .expect("update_texture_bgra");

    let mut resolve_opt = None;
    let mut staging_opt = None;
    unsafe {
        gpu.pipeline
            .dev
            .CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
                    Width: panel_w,
                    Height: panel_h,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: SWAPCHAIN_FORMAT,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_DEFAULT,
                    ..Default::default()
                },
                None,
                Some(&mut resolve_opt),
            )
            .expect("CreateTexture2D resolve");
        gpu.pipeline
            .dev
            .CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
                    Width: panel_w,
                    Height: panel_h,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: SWAPCHAIN_FORMAT,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_STAGING,
                    CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut staging_opt),
            )
            .expect("CreateTexture2D staging");
    }
    let resolve_tex = resolve_opt.expect("resolve texture");
    let staging = staging_opt.expect("staging texture");

    let steps = [0.00_f64, 0.22, 0.42, 0.64, 0.82, 0.94];
    let cols = 3u32;
    let rows_grid = 2u32;
    let sheet_w = panel_w * cols;
    let sheet_h = panel_h * rows_grid;
    let mut sheet_rgba = vec![0u8; (sheet_w * sheet_h * 4) as usize];

    for (idx, &p) in steps.iter().enumerate() {
        let mesh_rows = compute_genie_mesh_rows(win, icon, p);
        let tail_alpha = smoothstep((1.0 - p) / 0.22) as f32;
        let mut frame_look = look;
        frame_look.radius =
            look.radius + (look.radius.max(12.0) - look.radius) * (p as f32);
        gpu.draw_active_frame(&mesh_rows, frame_look, (0.0, 0.0), tail_alpha)
            .expect("draw_active_frame");

        let mut panel_bgra = vec![0u8; (panel_w * panel_h * 4) as usize];
        unsafe {
            let msaa_tex = &gpu.surface.msaa.as_ref().expect("msaa target").0;
            gpu.pipeline
                .ctx
                .ResolveSubresource(&resolve_tex, 0, msaa_tex, 0, SWAPCHAIN_FORMAT);
            gpu.pipeline.ctx.CopyResource(&staging, &resolve_tex);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            gpu.pipeline
                .ctx
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .expect("Map staging");
            let pitch = mapped.RowPitch as usize;
            let src = std::slice::from_raw_parts(
                mapped.pData as *const u8,
                pitch * panel_h as usize,
            );
            for y in 0..panel_h as usize {
                let s = y * pitch;
                let d = y * panel_w as usize * 4;
                panel_bgra[d..d + panel_w as usize * 4]
                    .copy_from_slice(&src[s..s + panel_w as usize * 4]);
            }
            gpu.pipeline.ctx.Unmap(&staging, 0);
        }

        // Verify pixel-level invariants on the actual GPU output:
        if idx == 0 {
            // Frame p=0.0: mid-height left/right edges must match win.x=36, win.right()=356 within 1px.
            let mid_y = (win.y + win.h * 0.5) as u32;
            let first_x = (0..panel_w)
                .find(|&x| panel_bgra[((mid_y * panel_w + x) * 4 + 3) as usize] > 128)
                .expect("rendered window left edge");
            let last_x = (0..panel_w)
                .rev()
                .find(|&x| panel_bgra[((mid_y * panel_w + x) * 4 + 3) as usize] > 128)
                .expect("rendered window right edge");
            assert!(
                (first_x as i32 - win.x as i32).abs() <= 1,
                "p=0 left edge drift: got {first_x}, expected {}",
                win.x
            );
            assert!(
                (last_x as i32 + 1 - win.right() as i32).abs() <= 1,
                "p=0 right edge drift: got {}, expected {}",
                last_x + 1,
                win.right()
            );
        }
        if (p - 0.64).abs() < 1e-6 {
            // At p=0.64, top of funnel must still be a wide bell (> 2.8x icon width), NOT a thin stick!
            let top_w = mesh_rows[0].1 - mesh_rows[0].0;
            assert!(
                top_w > icon.w * 2.8,
                "p=0.64 funnel top collapsed into stick: width={top_w:.1}, icon.w={}",
                icon.w
            );
        }
        // No rendered pixel may ever protrude below icon.bottom() + 1px in ANY frame!
        let limit_y = (icon.bottom().ceil() as u32 + 1).min(panel_h);
        for y in limit_y..panel_h {
            for x in 0..panel_w {
                let a = panel_bgra[((y * panel_w + x) * 4 + 3) as usize];
                assert_eq!(
                    a, 0,
                    "Genie tail leaked below icon.bottom() at step p={p:.2} ({x},{y}) alpha={a}"
                );
            }
        }

        // Composite onto contact sheet (Genie layer UNDER translucent Dock capsule + icon!).
        let gx = (idx as u32 % cols) * panel_w;
        let gy = (idx as u32 / cols) * panel_h;
        for y in 0..panel_h {
            for x in 0..panel_w {
                // Wallpaper gradient
                let wy = y as f32 / panel_h as f32;
                let mut dr = 20.0 + 18.0 * (1.0 - wy);
                let mut dg = 26.0 + 24.0 * (1.0 - wy);
                let mut db = 42.0 + 38.0 * (1.0 - wy);
                // Panel border
                if x == 0 || y == 0 || x + 1 == panel_w || y + 1 == panel_h {
                    (dr, dg, db) = (58.0, 66.0, 86.0);
                }
                // Premultiplied Genie pixel over wallpaper
                let si = ((y * panel_w + x) * 4) as usize;
                let sb = f32::from(panel_bgra[si]);
                let sg = f32::from(panel_bgra[si + 1]);
                let sr = f32::from(panel_bgra[si + 2]);
                let sa = f32::from(panel_bgra[si + 3]) / 255.0;
                dr = sr + dr * (1.0 - sa);
                dg = sg + dg * (1.0 - sa);
                db = sb + db * (1.0 - sa);

                // Dock glass capsule (above Genie in Z-order!)
                let dock_l = 84.0_f32;
                let dock_r = 352.0_f32;
                let dock_t = 384.0_f32;
                let dock_b = 444.0_f32;
                let xf = x as f32;
                let yf = y as f32;
                if xf >= dock_l && xf <= dock_r && yf >= dock_t && yf <= dock_b {
                    let rim = xf <= dock_l + 1.0
                        || xf >= dock_r - 1.0
                        || yf <= dock_t + 1.0
                        || yf >= dock_b - 1.0;
                    let (cr, cg, cb, ca) = if rim {
                        (255.0, 255.0, 255.0, 0.22)
                    } else {
                        (18.0, 18.0, 22.0, 0.42)
                    };
                    dr = cr * ca + dr * (1.0 - ca);
                    dg = cg * ca + dg * (1.0 - ca);
                    db = cb * ca + db * (1.0 - ca);
                }
                // Target Dock icon rounded square (above Genie!)
                if xf >= icon.x as f32
                    && xf <= icon.right() as f32
                    && yf >= icon.y as f32
                    && yf <= icon.bottom() as f32
                {
                    let ca = 0.88_f32;
                    dr = 64.0 * ca + dr * (1.0 - ca);
                    dg = 156.0 * ca + dg * (1.0 - ca);
                    db = 255.0 * ca + db * (1.0 - ca);
                }

                let di = (((gy + y) * sheet_w + (gx + x)) * 4) as usize;
                sheet_rgba[di] = dr.round().clamp(0.0, 255.0) as u8;
                sheet_rgba[di + 1] = dg.round().clamp(0.0, 255.0) as u8;
                sheet_rgba[di + 2] = db.round().clamp(0.0, 255.0) as u8;
                sheet_rgba[di + 3] = 255;
            }
        }
    }

    if let Ok(out_path) = std::env::var("RUNE_GENIE_SNAPSHOT_PATH")
        && !out_path.trim().is_empty()
    {
        let png = encode_rgba_png(sheet_w, sheet_h, &sheet_rgba);
        std::fs::write(&out_path, png).expect("write RUNE_GENIE_SNAPSHOT_PATH");
    }
}

#[test]
fn genie_wall_clock_progress_is_monotonic_and_clamped_against_vrr_jitter() {
    assert_eq!(compute_genie_wall_progress(0.0, 0.495), 0.0);
    assert!((compute_genie_wall_progress(0.2475, 0.495) - 0.5).abs() < 1e-6);
    assert_eq!(compute_genie_wall_progress(1.2, 0.495), 1.0);
    assert_eq!(compute_genie_wall_progress(-0.05, 0.495), 0.0);
    assert_eq!(compute_genie_wall_progress(0.1, 0.0), 1.0);
    assert_eq!(compute_genie_wall_progress(f64::NAN, 0.495), 1.0);

    // Zero-allocation compute_genie_mesh_rows_into matches compute_genie_mesh_rows bit-for-bit.
    let win = GenieRect { x: 100.0, y: 60.0, w: 900.0, h: 640.0 };
    let icon = GenieRect { x: 800.0, y: 1200.0, w: 48.0, h: 48.0 };
    let mut scratch = Vec::new();
    for p in [0.0, 0.25, 0.5, 0.85, 1.0] {
        compute_genie_mesh_rows_into(win, icon, p, &mut scratch);
        assert_eq!(scratch, compute_genie_mesh_rows(win, icon, p));
    }

    // Apple asymmetric Bezier curve: minimize accelerates toward 1.0; restore launches briskly.
    assert_eq!(eval_genie_asymmetric_bezier(0.0, false), 0.0);
    assert_eq!(eval_genie_asymmetric_bezier(1.0, false), 1.0);
    assert_eq!(eval_genie_asymmetric_bezier(0.0, true), 0.0);
    assert_eq!(eval_genie_asymmetric_bezier(1.0, true), 1.0);
    assert!(
        eval_genie_asymmetric_bezier(0.25, true) > 0.50,
        "restore must launch briskly out of Dock (y@0.25={})",
        eval_genie_asymmetric_bezier(0.25, true)
    );
    assert!(
        eval_genie_asymmetric_bezier(0.25, false) < 0.20,
        "minimize must ease gently while funnel rails form (y@0.25={})",
        eval_genie_asymmetric_bezier(0.25, false)
    );
}

#[test]
fn handoff_hold_fsm_default_config_and_begin_hold_invariants() {
    let cfg = HandoffHoldConfig::default();
    // Mandatory Win11 DWM HostBackdrop / Acrylic re-attach cover (~267 ms) with margin.
    assert_eq!(cfg.min_cover_ms, HANDOFF_HOLD_DWM_ACRYLIC_COVER_MS);
    assert_eq!(cfg.min_cover_ms, 300);
    // Fallback residence (no fresh frame ever) must be >= the acrylic cover.
    assert!(cfg.max_hold_ms >= cfg.min_cover_ms);
    assert_eq!(cfg.max_hold_ms, 450);
    assert_eq!(cfg.effective_max_hold_ms(), 450);
    assert_eq!(cfg.dissolve_frames, 2);

    let mut fsm = HandoffHoldFsm::new(cfg);
    assert_eq!(fsm.phase(), HandoffPhase::Animating);
    assert_eq!(fsm.opacity(), 1.0);
    assert_eq!(fsm.config(), cfg);
    assert_eq!(fsm.release_reason(), HandoffReleaseReason::None);
    assert!(!fsm.fresh_frame_latched());
    assert!(!fsm.min_cover_elapsed());

    // At t = 1.0 when SC_RESTORE fires, begin_hold MUST enter Holding with opacity == 1.0
    // (never dropping to 0.0 or hiding prematurely).
    fsm.begin_hold();
    assert_eq!(fsm.phase(), HandoffPhase::Holding);
    assert_eq!(fsm.opacity(), 1.0);
    assert_eq!(fsm.flush_count(), 0);
    assert_eq!(fsm.elapsed_ms(), 0);
    assert_eq!(fsm.release_reason(), HandoffReleaseReason::None);

    // Premature advance_dissolve_frame during Holding must preserve Holding + opacity 1.0.
    assert_eq!(fsm.advance_dissolve_frame(), (1.0, HandoffPhase::Holding));
    assert_eq!(fsm.opacity(), 1.0);

    // A mis-ordered custom config (max < min) can never cut the acrylic cover short.
    let odd = HandoffHoldConfig {
        min_cover_ms: 300,
        max_hold_ms: 110,
        dissolve_frames: 2,
    };
    assert_eq!(odd.effective_max_hold_ms(), 300);
}

#[test]
fn handoff_hold_fsm_never_releases_on_flush_count_alone_only_at_max_hold() {
    let mut fsm = HandoffHoldFsm::new(HandoffHoldConfig::default());
    fsm.begin_hold();

    // VBlank ticks WITHOUT any brand-new WGC frame (silent GDI window): the old 2-flush
    // early release (~33-66ms) that exposed half-transparent GPU windows MUST never fire,
    // and neither may the bare flush count end the acrylic cover early.
    for (i, elapsed) in [16u32, 33, 66, 99, 150, 266, 299, 350, 449].into_iter().enumerate() {
        let flushes = i as u32 + 1;
        assert_eq!(
            fsm.on_hold_tick(false, true, elapsed),
            HandoffPhase::Holding,
            "flush #{flushes} at {elapsed}ms must not release the hold without a fresh frame"
        );
        assert_eq!(fsm.phase(), HandoffPhase::Holding);
        assert_eq!(fsm.opacity(), 1.0);
        assert_eq!(fsm.flush_count(), flushes);
        assert!(!fsm.fresh_frame_latched());
        assert_eq!(fsm.release_reason(), HandoffReleaseReason::None);
    }

    // At elapsed_ms >= effective_max_hold_ms (450): MUST transition to Dissolving so the
    // overlay never hangs on a window that never paints.
    assert_eq!(fsm.on_hold_tick(false, true, 450), HandoffPhase::Dissolving);
    assert_eq!(fsm.opacity(), 1.0);
    assert_eq!(fsm.elapsed_ms(), 450);
    assert_eq!(fsm.release_reason(), HandoffReleaseReason::MaxHoldElapsed);
    assert!(!fsm.fresh_frame_latched());

    // Linear 2-frame dissolve: 0.5 -> 0.0 -> Complete.
    assert_eq!(fsm.advance_dissolve_frame(), (0.5, HandoffPhase::Dissolving));
    assert_eq!(fsm.advance_dissolve_frame(), (0.0, HandoffPhase::Complete));
    assert_eq!(fsm.advance_dissolve_frame(), (0.0, HandoffPhase::Complete));
}

#[test]
fn handoff_hold_fsm_releases_only_when_fresh_frame_is_followed_by_dwm_flush() {
    let mut fsm = HandoffHoldFsm::new(HandoffHoldConfig::default());
    fsm.begin_hold();

    // Fresh frame observed on a tick whose DwmFlush failed (headless / RDP): latch it but keep
    // holding at opacity == 1.0 until DWM actually composes it.
    assert_eq!(fsm.on_hold_tick(true, false, 8), HandoffPhase::Holding);
    assert_eq!(fsm.opacity(), 1.0);
    assert!(fsm.fresh_frame_latched());
    assert_eq!(fsm.release_reason(), HandoffReleaseReason::None);

    // A later successful DwmFlush composes the frame, but the 300 ms acrylic cover still
    // wins: nothing releases before the cover has fully elapsed.
    assert_eq!(fsm.on_hold_tick(false, true, 24), HandoffPhase::Holding);
    assert_eq!(fsm.opacity(), 1.0);
    assert_eq!(fsm.release_reason(), HandoffReleaseReason::None);

    // First tick at / after 300 ms with (latched fresh frame + flush) releases.
    assert_eq!(fsm.on_hold_tick(false, true, 300), HandoffPhase::Dissolving);
    assert_eq!(fsm.opacity(), 1.0);
    assert_eq!(fsm.release_reason(), HandoffReleaseReason::FreshFrameComposed);

    let (a1, p1) = fsm.advance_dissolve_frame();
    assert!((a1 - 0.5).abs() < 1e-6);
    assert_eq!(p1, HandoffPhase::Dissolving);
    let (a2, p2) = fsm.advance_dissolve_frame();
    assert_eq!(a2, 0.0);
    assert_eq!(p2, HandoffPhase::Complete);
}

/// Argus-admin regression: `SC_RESTORE` at `t = 0`, the first brand-new WGC frame is
/// composed at `t = 30 ms` (crisp text, window alpha still `~0.70`), yet the Win11 DWM
/// `HostBackdrop` acrylic brush only re-attaches at `~267 ms`. The cover MUST stay at
/// `opacity == 1.0` for the full `300 ms` and only then dissolve over exactly 2 frames.
#[test]
fn handoff_hold_fsm_holds_full_opacity_300ms_acrylic_cover_despite_early_fresh_frame() {
    let mut fsm = HandoffHoldFsm::new(HandoffHoldConfig::default());
    fsm.begin_hold();
    assert_eq!(fsm.phase(), HandoffPhase::Holding);

    // t = 16 ms: a DwmFlush without any frame never releases.
    assert_eq!(fsm.on_hold_tick(false, true, 16), HandoffPhase::Holding);
    assert_eq!(fsm.opacity(), 1.0);

    // t = 30 ms: first brand-new WGC frame + DwmFlush. Latched, but NOT released.
    assert_eq!(fsm.on_hold_tick(true, true, 30), HandoffPhase::Holding, "fresh frame at 30 ms must not end the cover (DWM acrylic gap ~267 ms)");
    assert!(fsm.fresh_frame_latched());
    assert_eq!(fsm.opacity(), 1.0);
    assert_eq!(fsm.release_reason(), HandoffReleaseReason::None);

    // Every VBlank through 299 ms keeps full opacity.
    for elapsed in [46u32, 63, 80, 100, 133, 166, 200, 233, 266, 283, 299] {
        assert_eq!(
            fsm.on_hold_tick(false, true, elapsed),
            HandoffPhase::Holding,
            "cover must hold at {elapsed} ms"
        );
        assert_eq!(fsm.opacity(), 1.0, "opacity must stay 1.0 at {elapsed} ms");
        assert!(!fsm.min_cover_elapsed() || elapsed >= 300);
    }

    // t = 300 ms: the cover has elapsed AND the fresh frame is composed -> dissolve starts.
    assert_eq!(fsm.on_hold_tick(false, true, 300), HandoffPhase::Dissolving);
    assert_eq!(fsm.release_reason(), HandoffReleaseReason::FreshFrameComposed);
    assert_eq!(fsm.opacity(), 1.0, "the tick that starts the dissolve is still fully opaque");

    // Exactly 2 frames (~32 ms) of linear fade, then Complete.
    assert_eq!(fsm.advance_dissolve_frame(), (0.5, HandoffPhase::Dissolving));
    assert_eq!(fsm.advance_dissolve_frame(), (0.0, HandoffPhase::Complete));
    assert_eq!(fsm.advance_dissolve_frame(), (0.0, HandoffPhase::Complete));

    // Mirror the exact tick schedule above through the pure release predicate as well.
    let probe = HandoffHoldFsm::new(HandoffHoldConfig::default());
    assert_eq!(probe.release_reason_for(true, true, 30), HandoffReleaseReason::None);
    assert_eq!(probe.release_reason_for(true, true, 299), HandoffReleaseReason::None);
    assert_eq!(probe.release_reason_for(true, true, 300), HandoffReleaseReason::FreshFrameComposed);
    assert_eq!(probe.release_reason_for(false, true, 300), HandoffReleaseReason::None);
    assert_eq!(probe.release_reason_for(false, true, 450), HandoffReleaseReason::MaxHoldElapsed);
}

#[test]
fn handoff_hold_fsm_custom_dissolve_steps_and_reentry() {
    let mut fsm = HandoffHoldFsm::new(HandoffHoldConfig {
        min_cover_ms: 0,
        max_hold_ms: 60,
        dissolve_frames: 4,
    });
    fsm.begin_hold();
    assert_eq!(fsm.on_hold_tick(true, true, 16), HandoffPhase::Dissolving);
    let (a1, p1) = fsm.advance_dissolve_frame();
    let (a2, p2) = fsm.advance_dissolve_frame();
    let (a3, p3) = fsm.advance_dissolve_frame();
    let (a4, p4) = fsm.advance_dissolve_frame();
    assert!((a1 - 0.75).abs() < 1e-6 && p1 == HandoffPhase::Dissolving);
    assert!((a2 - 0.50).abs() < 1e-6 && p2 == HandoffPhase::Dissolving);
    assert!((a3 - 0.25).abs() < 1e-6 && p3 == HandoffPhase::Dissolving);
    assert_eq!((a4, p4), (0.0, HandoffPhase::Complete));

    // Re-entering begin_hold cleanly resets all counters and opacity to 1.0.
    fsm.begin_hold();
    assert_eq!(fsm.phase(), HandoffPhase::Holding);
    assert_eq!(fsm.opacity(), 1.0);
    assert_eq!(fsm.flush_count(), 0);
    assert_eq!(fsm.elapsed_ms(), 0);
    assert!(!fsm.fresh_frame_latched());
    assert_eq!(fsm.release_reason(), HandoffReleaseReason::None);

    // Zero dissolve frames completes immediately on first dissolve step.
    let mut zero_dissolve = HandoffHoldFsm::new(HandoffHoldConfig {
        min_cover_ms: 0,
        max_hold_ms: 16,
        dissolve_frames: 0,
    });
    zero_dissolve.begin_hold();
    assert_eq!(
        zero_dissolve.on_hold_tick(true, true, 1),
        HandoffPhase::Dissolving
    );
    assert_eq!(
        zero_dissolve.advance_dissolve_frame(),
        (0.0, HandoffPhase::Complete)
    );
}

/// The Genie cover HWND must be click-through + never-activating + layered so the user can
/// operate the real window the instant the Genie reaches `t = 1.0`, even while the opaque
/// acrylic cover is still held for `300 ms`.
#[test]
fn genie_overlay_ex_style_is_click_through_noactivate_and_layered() {
    let bits = GENIE_OVERLAY_EX_STYLE_BITS;
    assert_eq!(bits & WS_EX_TRANSPARENT.0, WS_EX_TRANSPARENT.0, "mouse / wheel must pass through");
    assert_eq!(bits & WS_EX_NOACTIVATE.0, WS_EX_NOACTIVATE.0, "cover must never take foreground");
    assert_eq!(bits & WS_EX_LAYERED.0, WS_EX_LAYERED.0, "layered + DComp alpha composition");
    assert_eq!(bits & WS_EX_TOPMOST.0, WS_EX_TOPMOST.0);
    assert_eq!(bits & WS_EX_TOOLWINDOW.0, WS_EX_TOOLWINDOW.0, "no taskbar button");
    assert_eq!(bits & WS_EX_NOREDIRECTIONBITMAP.0, WS_EX_NOREDIRECTIONBITMAP.0);
    // `WS_EX_APPWINDOW` (0x00040000): never a taskbar-eligible app window.
    assert_eq!(bits & 0x0004_0000, 0, "never a taskbar-eligible app window");
    assert_eq!(genie_overlay_ex_style().0, bits);
}

#[test]
fn resolve_texture_crop_handles_none_clamping_and_invalid_rects() {
    assert_eq!(resolve_texture_crop(1920, 1080, None), Some((0, 0, 1920, 1080)));
    assert_eq!(resolve_texture_crop(0, 1080, None), None);
    assert_eq!(resolve_texture_crop(1920, 0, None), None);
    assert_eq!(
        resolve_texture_crop(128, 96, Some((8, 4, 112, 88))),
        Some((8, 4, 112, 88))
    );
    // Oversized width/height clamped cleanly to texture bounds.
    assert_eq!(
        resolve_texture_crop(128, 96, Some((100, 80, 64, 64))),
        Some((100, 80, 28, 16))
    );
    // Out-of-bounds origin or zero extent rejected.
    assert_eq!(resolve_texture_crop(128, 96, Some((128, 0, 10, 10))), None);
    assert_eq!(resolve_texture_crop(128, 96, Some((0, 96, 10, 10))), None);
    assert_eq!(resolve_texture_crop(128, 96, Some((10, 10, 0, 10))), None);
    assert_eq!(resolve_texture_crop(128, 96, Some((10, 10, 10, 0))), None);
}

/// Only the two restore strategies expand from the Dock icon out to the window.
#[test]
fn genie_handoff_strategy_direction_flags() {
    assert!(!GenieHandoffStrategy::PathAMinimizeAtEnd.is_reverse());
    assert!(!GenieHandoffStrategy::PathBMinimizeImmediate.is_reverse());
    assert!(GenieHandoffStrategy::PathARestoreCloaked.is_reverse());
    assert!(
        GenieHandoffStrategy::PathBRestoreOverlapHold(HandoffHoldConfig::default()).is_reverse()
    );
}

/// GPU coverage for the live WGC hot-swap path: `ID3D10Multithread` protection is enabled
/// on the immediate context, a CPU BGRA snapshot seeds the sheet, a same-dimension D3D11
/// source texture hot-swaps it WITHOUT reallocating (same `ID3D11Texture2D`), a cropped
/// source is copied sub-rect into a right-sized sheet whose pixels read back exactly, and
/// the Path B opaque underlay takes over the live slot until the first live frame arrives.
#[test]
fn gpu_d3d11_multithread_and_live_texture_hotswap_reuse_and_crop() {
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_CPU_ACCESS_READ, D3D11_CPU_ACCESS_WRITE, D3D11_MAP_READ, D3D11_MAP_WRITE_DISCARD,
        D3D11_USAGE_DYNAMIC, D3D11_USAGE_STAGING,
    };
    let Ok(mut gpu) = GpuGenieOverlay::new() else {
        return;
    };

    // 1. Immediate-context multithread protection (WGC frames arrive from a worker thread).
    let mt: ID3D10Multithread = gpu
        .pipeline
        .ctx
        .cast()
        .expect("ID3D11DeviceContext -> ID3D10Multithread");
    unsafe {
        assert!(mt.SetMultithreadProtected(true).as_bool());
        assert!(mt.GetMultithreadProtected().as_bool());
    }

    let panel_w = 240u32;
    let panel_h = 160u32;
    gpu.set_area(0, 0, panel_w, panel_h, 0)
        .expect("set_area for offscreen Genie test");
    let win = GenieRect {
        x: 0.0,
        y: 0.0,
        w: panel_w as f64,
        h: panel_h as f64,
    };
    let icon = GenieRect {
        x: 98.0,
        y: 58.0,
        w: 44.0,
        h: 44.0,
    };
    let look = GenieLook::flat(win.w, win.h);
    let rows = compute_genie_mesh_rows(win, icon, 0.0);

    // 2. Seed with an opaque CPU snapshot.
    let mut seed = vec![0u8; (panel_w * panel_h * 4) as usize];
    for i in (0..seed.len()).step_by(4) {
        seed[i..i + 4].copy_from_slice(&[0x20, 0x40, 0xE0, 255]);
    }
    gpu.update_texture_bgra(&seed, panel_w, panel_h)
        .expect("update_texture_bgra");
    let seed_tex = gpu
        .surface
        .active_texture
        .as_ref()
        .expect("seed texture")
        .tex
        .clone();

    // 3. Same-dimension GPU source: hot-swap MUST reuse the sheet texture object.
    let dev = gpu.pipeline.dev.clone();
    let ctx = gpu.pipeline.ctx.clone();
    let make_src = |w: u32, h: u32, fill: [u8; 4]| -> ID3D11Texture2D {
        let mut opt = None;
        unsafe {
            dev.CreateTexture2D(
                    &D3D11_TEXTURE2D_DESC {
                        Width: w,
                        Height: h,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: SWAPCHAIN_FORMAT,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        Usage: D3D11_USAGE_DYNAMIC,
                        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                        ..Default::default()
                    },
                    None,
                    Some(&mut opt),
                )
                .expect("CreateTexture2D(src)");
        }
        let tex = opt.expect("src texture");
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            ctx.Map(&tex, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))
                .expect("Map(src)");
            let pitch = mapped.RowPitch as usize;
            let dst = std::slice::from_raw_parts_mut(
                mapped.pData as *mut u8,
                pitch * h as usize,
            );
            for y in 0..h as usize {
                for x in 0..w as usize {
                    dst[y * pitch + x * 4..y * pitch + x * 4 + 4].copy_from_slice(&fill);
                }
            }
            ctx.Unmap(&tex, 0);
        }
        tex
    };
    let live_full = make_src(panel_w, panel_h, [0x10, 0x90, 0x30, 255]);
    gpu.update_texture_from_d3d11(&live_full, None)
        .expect("hot-swap full frame");
    assert!(
        gpu.surface
            .active_texture
            .as_ref()
            .is_some_and(|t| t.tex == seed_tex && t.width == panel_w && t.height == panel_h),
        "same-dimension live frame MUST reuse the existing sheet texture"
    );

    // 4. Cropped source (Win11 invisible resize borders stripped): new sized sheet.
    let crop = (16u32, 8u32, 128u32, 96u32);
    let live_big = make_src(200, 140, [0xF0, 0x60, 0x20, 255]);
    gpu.update_texture_from_d3d11(&live_big, Some(crop))
        .expect("hot-swap cropped frame");
    let active = gpu
        .surface
        .active_texture
        .as_ref()
        .expect("cropped sheet texture");
    assert_eq!((active.width, active.height), (128, 96));
    assert_ne!(active.tex, seed_tex, "dimension change MUST reallocate the sheet");

    // 5. Read the sheet back: sampled pixels must be the cropped source fill.
    let mut staging_opt = None;
    unsafe {
        gpu.pipeline
            .dev
            .CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
                    Width: 128,
                    Height: 96,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: SWAPCHAIN_FORMAT,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_STAGING,
                    CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut staging_opt),
            )
            .expect("CreateTexture2D(staging)");
    }
    let staging = staging_opt.expect("staging texture");
    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    unsafe {
        // The sheet carries a full mip chain (`MipLevels = 0` + `GENERATE_MIPS`), so copy
        // mip level 0 explicitly (CopyResource would demand identical descriptions).
        gpu.pipeline
            .ctx
            .CopySubresourceRegion(&staging, 0, 0, 0, 0, &active.tex, 0, None);
        gpu.pipeline
            .ctx
            .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
            .expect("Map(staging)");
    }
    let pitch = mapped.RowPitch as usize;
    let readback = unsafe { std::slice::from_raw_parts(mapped.pData as *const u8, pitch * 96) };
    for y in [0usize, 48, 95] {
        for x in [0usize, 64, 127] {
            let i = y * pitch + x * 4;
            assert_eq!(
                &readback[i..i + 4],
                &[0xF0, 0x60, 0x20, 255],
                "hot-swapped pixel ({x},{y}) must match the cropped live source"
            );
        }
    }
    unsafe { gpu.pipeline.ctx.Unmap(&staging, 0) };

    // 6. Path B opaque underlay: the snapshot takes over the underlay slot, the live slot is
    //    vacated until the first live frame, and release_buffers drops everything again.
    gpu.update_texture_bgra(&seed, panel_w, panel_h)
        .expect("re-seed snapshot");
    assert!(gpu.begin_live_underlay(), "snapshot must become the underlay");
    assert!(gpu.live_underlay_active());
    assert!(
        !gpu.has_live_texture(),
        "live slot is vacated until the first live frame"
    );
    let translucent = make_src(panel_w, panel_h, [0x16, 0x2C, 0x9C, 178]);
    gpu.update_texture_from_d3d11(&translucent, None)
        .expect("translucent live frame");
    assert!(gpu.has_live_texture());
    gpu.draw_active_frame(&rows, look, (0.0, 0.0), 1.0)
        .expect("draw_active_frame over underlay");
    assert!(gpu.surface.underlay_texture.is_some());
    gpu.end_live_underlay();
    assert!(!gpu.live_underlay_active());
    gpu.release_buffers();
    assert!(
        gpu.surface.underlay_texture.is_none(),
        "release_buffers drops the underlay"
    );
}

#[test]
fn slot_pool_enforces_capacity_reuses_same_hwnd_and_recycles_idle_slots() {
    use super::pool::{
        DEFAULT_IDLE_POOL_CAPACITY, SlotAcquireError, SlotAcquireKind, SlotPool,
    };

    let mut next_id = 1u32;
    let mut released_ids = Vec::new();
    let mut pool: SlotPool<u32> = SlotPool::new(3);
    assert_eq!(pool.max_slots(), 3);
    assert_eq!(pool.active_len(), 0);
    assert_eq!(pool.idle_len(), 0);

    // Zero HWND is rejected cleanly.
    assert!(matches!(
        pool.acquire::<()>(0, || Ok(999)),
        Err(Ok(SlotAcquireError::InvalidHwnd))
    ));

    // Acquire up to capacity (3).
    for (hwnd, expected_id) in [(101isize, 1u32), (202, 2), (303, 3)] {
        let (slot, kind) = pool
            .acquire::<()>(hwnd, || {
                let id = next_id;
                next_id += 1;
                Ok(id)
            })
            .expect("acquire within capacity");
        assert_eq!(*slot, expected_id);
        assert_eq!(kind, SlotAcquireKind::CreatedFresh);
    }
    assert_eq!(pool.active_len(), 3);

    // Same HWND re-entry updates in place without consuming capacity.
    let (reused, kind) = pool
        .acquire::<()>(202, || panic!("same active HWND must not allocate"))
        .expect("reuse active HWND");
    assert_eq!(*reused, 2);
    assert_eq!(kind, SlotAcquireKind::ReusedActive);
    assert_eq!(pool.active_len(), 3);

    // 4th distinct HWND is rejected with CapacityReached while existing 3 stay intact.
    assert!(matches!(
        pool.acquire::<()>(404, || Ok(99)),
        Err(Ok(SlotAcquireError::CapacityReached { max_slots: 3 }))
    ));
    assert_eq!(pool.active_len(), 3);

    // Independent release of 101 moves surface #1 to idle pool without touching 202 or 303.
    assert!(pool.release(101, |id| released_ids.push(*id)));
    assert!(!pool.release(101, |_| panic!("double release must be no-op")));
    assert_eq!(released_ids, vec![1]);
    assert_eq!(pool.active_len(), 2);
    assert_eq!(pool.idle_len(), 1);
    assert_eq!(pool.get_active(202), Some(&2));
    assert_eq!(pool.get_active(303), Some(&3));

    // New HWND 404 pops recycled surface #1 from the idle pool with zero fresh allocation.
    let (recycled, kind) = pool
        .acquire::<()>(404, || panic!("should recycle idle surface"))
        .expect("acquire from idle pool");
    assert_eq!(*recycled, 1);
    assert_eq!(kind, SlotAcquireKind::ReusedIdle);
    assert_eq!(pool.active_len(), 3);
    assert_eq!(pool.idle_len(), 0);

    // Verify bounded idle pool capacity when releasing more than DEFAULT_IDLE_POOL_CAPACITY slots.
    let mut big_pool: SlotPool<usize> = SlotPool::new(MAX_CONCURRENT_GENIE_SLOTS);
    assert_eq!(big_pool.max_slots(), MAX_CONCURRENT_GENIE_SLOTS);
    for i in 1..=MAX_CONCURRENT_GENIE_SLOTS {
        let (_, kind) = big_pool.acquire::<()>(i as isize, || Ok(i)).unwrap();
        assert_eq!(kind, SlotAcquireKind::CreatedFresh);
    }
    for i in 1..=MAX_CONCURRENT_GENIE_SLOTS {
        assert!(big_pool.release(i as isize, |_| {}));
    }
    assert_eq!(big_pool.active_len(), 0);
    assert_eq!(big_pool.idle_len(), DEFAULT_IDLE_POOL_CAPACITY);

    let mut dropped = 0usize;
    big_pool.drain_idle(|_| dropped += 1);
    assert_eq!(dropped, DEFAULT_IDLE_POOL_CAPACITY);
    assert_eq!(big_pool.idle_len(), 0);

    // Clamp bounds: 0 -> 1, oversized -> MAX_CONCURRENT_GENIE_SLOTS.
    assert_eq!(SlotPool::<u8>::new(0).max_slots(), 1);
    assert_eq!(
        SlotPool::<u8>::new(99).max_slots(),
        MAX_CONCURRENT_GENIE_SLOTS
    );
}

#[test]
fn slot_area_and_fastest_refresh_period_selection_invariants() {
    use super::pool::{compute_slot_area, slot_area_covers_rect};

    let win = GenieRect {
        x: 100.0,
        y: 80.0,
        w: 600.0,
        h: 400.0,
    };
    let icon = GenieRect {
        x: 360.0,
        y: 900.0,
        w: 48.0,
        h: 48.0,
    };
    let (ox, oy, ow, oh) = compute_slot_area(win, icon);
    assert_eq!((ox, oy, ow, oh), (92, 72, 616, 884));
    assert!(slot_area_covers_rect((ox, oy), (ow, oh), icon));

    // Slightly shifted Dock icon still fits inside the 8px padded area -> zero swapchain resize.
    let nudged_icon = GenieRect {
        x: 364.0,
        y: 902.0,
        w: 48.0,
        h: 48.0,
    };
    assert!(slot_area_covers_rect((ox, oy), (ow, oh), nudged_icon));

    // Far-shifted Dock icon outside the slot surface bounds -> triggers per-slot expansion only.
    let far_icon = GenieRect {
        x: 920.0,
        y: 900.0,
        w: 48.0,
        h: 48.0,
    };
    assert!(!slot_area_covers_rect((ox, oy), (ow, oh), far_icon));

    // Tiny degenerate rects still satisfy DXGI 8x8 minimum extent.
    let tiny = GenieRect {
        x: 0.0,
        y: 0.0,
        w: 1.0,
        h: 1.0,
    };
    let (_, _, tw, th) = compute_slot_area(tiny, tiny);
    assert!(tw >= 8 && th >= 8);

    // Fastest monitor period selection across heterogeneous displays (60 Hz + 144 Hz + 240 Hz).
    let fastest = select_fastest_refresh_period_s([
        1.0 / 60.0,
        f64::NAN,
        0.0,
        -0.01,
        1.0 / 144.0,
        1.0 / 240.0,
    ])
    .expect("valid fastest period");
    assert!((fastest - 1.0 / 240.0).abs() < 1e-6);
    assert_eq!(select_fastest_refresh_period_s([f64::NAN, 0.0, -1.0]), None);
}

#[test]
fn gpu_compositor_concurrent_multi_slot_isolation_and_lifecycle() {
    use windows::Win32::Graphics::Direct3D11::{D3D11_CPU_ACCESS_WRITE, D3D11_USAGE_DYNAMIC};

    let Ok(mut comp) = GpuGenieCompositor::with_max_slots(3) else {
        return;
    };
    assert_eq!(comp.max_slots(), 3);
    assert_eq!(comp.active_slot_count(), 0);
    assert_eq!(comp.idle_slot_count(), 0);

    // Shared D3D11 device must have multithread protection enabled for zero-copy WGC capture.
    let mt: ID3D10Multithread = comp
        .d3d11_context()
        .cast()
        .expect("ID3D11DeviceContext -> ID3D10Multithread");
    unsafe {
        assert!(mt.GetMultithreadProtected().as_bool());
    }

    let make_bgra = |w: u32, h: u32, fill: [u8; 4]| -> Vec<u8> {
        let mut buf = vec![0u8; (w * h * 4) as usize];
        for px in buf.as_chunks_mut::<4>().0 {
            *px = fill;
        }
        buf
    };
    let bgra_a = make_bgra(160, 120, [0x20, 0x40, 0xE0, 255]);
    let bgra_b = make_bgra(200, 140, [0x20, 0xC0, 0x40, 255]);
    let bgra_c = make_bgra(120, 100, [0xE0, 0x80, 0x20, 255]);

    let win_a = GenieRect {
        x: 40.0,
        y: 40.0,
        w: 160.0,
        h: 120.0,
    };
    let icon_a = GenieRect {
        x: 100.0,
        y: 360.0,
        w: 44.0,
        h: 44.0,
    };
    let win_b = GenieRect {
        x: 320.0,
        y: 60.0,
        w: 200.0,
        h: 140.0,
    };
    let icon_b = GenieRect {
        x: 380.0,
        y: 360.0,
        w: 44.0,
        h: 44.0,
    };
    let win_c = GenieRect {
        x: 600.0,
        y: 80.0,
        w: 120.0,
        h: 100.0,
    };
    let icon_c = GenieRect {
        x: 640.0,
        y: 360.0,
        w: 44.0,
        h: 44.0,
    };

    // Open slot A.
    comp.open_slot(
        101,
        GenieSlotOpenParams {
            initial_bgra: &bgra_a,
            tex_w: 160,
            tex_h: 120,
            initial_live_texture: None,
            win: win_a,
            icon: icon_a,
            look: GenieLook::flat(win_a.w, win_a.h),
            initial_u: 0.0,
            style: GenieAnimationStyle::Genie,
            reduce_motion: false,
            insert_after_hwnd: 0,
        },
    )
    .expect("open slot A");
    assert_eq!(comp.active_slot_count(), 1);
    assert!(comp.has_slot(101));
    assert!(comp.slot_has_live_texture(101));
    let hwnd_a = comp.slot_overlay_hwnd(101).expect("slot A overlay HWND");
    let size_a_before = comp.slot_surface_size(101).expect("slot A size");

    // Open slot B concurrently: must get its own overlay HWND and never resize slot A.
    comp.open_slot(
        202,
        GenieSlotOpenParams {
            initial_bgra: &bgra_b,
            tex_w: 200,
            tex_h: 140,
            initial_live_texture: None,
            win: win_b,
            icon: icon_b,
            look: GenieLook::flat(win_b.w, win_b.h),
            initial_u: 1.0,
            style: GenieAnimationStyle::Genie,
            reduce_motion: false,
            insert_after_hwnd: 0,
        },
    )
    .expect("open slot B");
    assert_eq!(comp.active_slot_count(), 2);
    let hwnd_b = comp.slot_overlay_hwnd(202).expect("slot B overlay HWND");
    assert_ne!(hwnd_a, hwnd_b, "concurrent slots must own distinct overlay HWNDs");
    assert_eq!(
        comp.slot_surface_size(101),
        Some(size_a_before),
        "opening slot B must never resize slot A's swapchain"
    );

    let rects = comp.active_window_rects();
    assert_eq!(rects.len(), 2);
    assert!(rects.contains(&(40, 40, 200, 160)));
    assert!(rects.contains(&(320, 60, 520, 200)));

    // Render A (morphing) and B (entering HandoffHold -> reversing out before any WGC arrives).
    comp.draw_slot_frame(101, 0.35, 1.0, false, None, None)
        .expect("draw slot A morph");
    assert!(comp.set_slot_live_underlay(202, true));
    assert!(!comp.slot_has_live_texture(202));
    comp.draw_slot_frame(202, 0.0, 1.0, true, None, Some(0))
        .expect("draw slot B hold with underlay only");
    // Interrupt hold before any live WGC frame arrives: underlay snapshot is promoted back seamlessly.
    comp.draw_slot_frame(202, 0.25, 1.0, false, None, None)
        .expect("draw slot B after mid-hold reversal");
    assert!(comp.slot_has_live_texture(202));

    // Zero-copy live GPU texture update on slot A via shared device.
    let mut src_opt = None;
    unsafe {
        comp.d3d11_device()
            .CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
                    Width: 160,
                    Height: 120,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: SWAPCHAIN_FORMAT,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_DYNAMIC,
                    CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                    BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut src_opt),
            )
            .expect("CreateTexture2D live src");
    }
    comp.update_slot_live_texture(
        101,
        LiveTextureUpdate {
            texture: src_opt.expect("live src"),
            crop: None,
        },
    )
    .expect("update_slot_live_texture");

    // Open slot C (hits capacity 3), then 4th distinct window D must fail with capacity error.
    comp.open_slot(
        303,
        GenieSlotOpenParams {
            initial_bgra: &bgra_c,
            tex_w: 120,
            tex_h: 100,
            initial_live_texture: None,
            win: win_c,
            icon: icon_c,
            look: GenieLook::flat(win_c.w, win_c.h),
            initial_u: 0.0,
            style: GenieAnimationStyle::Genie,
            reduce_motion: true,
            insert_after_hwnd: 0,
        },
    )
    .expect("open slot C");
    assert_eq!(comp.active_slot_count(), 3);
    assert!(
        comp.open_slot(
            404,
            GenieSlotOpenParams {
                initial_bgra: &bgra_c,
                tex_w: 120,
                tex_h: 100,
                initial_live_texture: None,
                win: win_c,
                icon: icon_c,
                look: GenieLook::flat(win_c.w, win_c.h),
                initial_u: 0.0,
                style: GenieAnimationStyle::Genie,
                reduce_motion: false,
                insert_after_hwnd: 0,
            },
        )
        .is_err(),
        "exceeding max_slots must return Err"
    );

    // Close slot A independently -> B & C continue undisturbed, A's surface enters idle pool.
    comp.close_slot(101);
    assert_eq!(comp.active_slot_count(), 2);
    assert_eq!(comp.idle_slot_count(), 1);
    assert!(!comp.has_slot(101));
    assert_eq!(comp.slot_overlay_hwnd(202), Some(hwnd_b));
    comp.draw_slot_frame(202, 0.5, 1.0, false, None, None)
        .expect("slot B continues after A closes");
    comp.draw_slot_frame(303, 0.5, 1.0, false, None, None)
        .expect("slot C continues after A closes");

    // Opening slot D reuses A's pooled lightweight HWND/SwapChain without creating a new HWND.
    comp.open_slot(
        404,
        GenieSlotOpenParams {
            initial_bgra: &bgra_a,
            tex_w: 160,
            tex_h: 120,
            initial_live_texture: None,
            win: win_a,
            icon: icon_a,
            look: GenieLook::flat(win_a.w, win_a.h),
            initial_u: 0.0,
            style: GenieAnimationStyle::Genie,
            reduce_motion: false,
            insert_after_hwnd: 0,
        },
    )
    .expect("open slot D reusing idle pool");
    assert_eq!(comp.idle_slot_count(), 0);
    assert_eq!(comp.active_slot_count(), 3);
    assert_eq!(
        comp.slot_overlay_hwnd(404),
        Some(hwnd_a),
        "slot D should recycle slot A's pooled overlay HWND"
    );

    comp.pump_all_messages();
    comp.commit();

    // Closing every active slot releases timer guard and moves surfaces to idle pool.
    comp.close_slot(202);
    comp.close_slot(303);
    comp.close_slot(404);
    assert_eq!(comp.active_slot_count(), 0);
    assert_eq!(comp.idle_slot_count(), 3);

    comp.release_idle_slots();
    assert_eq!(comp.idle_slot_count(), 0);
}

#[test]
fn genie_scale_and_fade_styles_preserve_rectangular_geometry_and_alpha() {
    let win = GenieRect {
        x: 100.0,
        y: 80.0,
        w: 800.0,
        h: 600.0,
    };
    let icon = GenieRect {
        x: 480.0,
        y: 1020.0,
        w: 44.0,
        h: 44.0,
    };
    let mut rows = Vec::new();

    // Scale stays rectangular (constant row widths) and interpolates monotonically from win to icon.
    compute_animation_mesh_rows_into(GenieAnimationStyle::Scale, win, icon, 0.5, &mut rows);
    assert_eq!(rows.len(), GENIE_MESH_ROWS + 1);
    let first_w = rows[0].1 - rows[0].0;
    for &(l, r, _y) in &rows {
        assert!((r - l - first_w).abs() < 1e-6, "scale rows must be uniform");
    }
    assert!(first_w < win.w && first_w > icon.w);

    // Fade keeps gentle rectangular bounds around win and smoothly fades alpha across 0..=1.
    compute_animation_mesh_rows_into(GenieAnimationStyle::Fade, win, icon, 0.5, &mut rows);
    assert_eq!(rows.len(), GENIE_MESH_ROWS + 1);
    let fade_w = rows[0].1 - rows[0].0;
    assert!((fade_w - win.w * 0.97).abs() < 1e-4);
    for &(l, r, _y) in &rows {
        assert!((r - l - fade_w).abs() < 1e-6, "fade rows must stay rectangular");
    }

    let a0 = compute_animation_alpha(GenieAnimationStyle::Fade, 0.0, false, 1.0);
    let a_mid = compute_animation_alpha(GenieAnimationStyle::Fade, 0.5, false, 1.0);
    let a1 = compute_animation_alpha(GenieAnimationStyle::Fade, 1.0, false, 1.0);
    assert!((a0 - 1.0).abs() < 1e-6);
    assert!((a_mid - 0.5).abs() < 1e-6);
    assert!(a1.abs() < 1e-6);
}

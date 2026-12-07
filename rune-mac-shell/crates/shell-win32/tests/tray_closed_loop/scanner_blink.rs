use super::*;
use crate::common::*;

#[test]
fn tray_scanner_intentional_blank_blink_frame_never_falls_back_to_stage_c() {
    let mut scanner = TrayScanner::new(32);
    let wechat_key = (0x5001, 1);
    let green_icon = solid_rgba_icon(0x07, 0xC1, 0x60, 0xFF);
    let green_hash = compute_tray_frame_hash(Some(&green_icon));
    assert_ne!(green_hash, BLANK_FRAME_HASH);
    let fallback_exe_icon = solid_rgba_icon(0xAA, 0xBB, 0xCC, 0xFF);

    let mut stage_c_calls = 0usize;

    // Frame 1 (t = 0 ms): Visible green WeChat icon.
    let s1 = [make_slot_sample(
        wechat_key.0,
        wechat_key.1,
        0x1001,
        10,
        0,
        "微信",
        r"C:\Program Files\Tencent\WeChat\WeChat.exe",
    )];
    let r1 = scanner.poll_with_snapshot(
        0,
        &s1,
        |_| TrayIconFrame::Visible(green_icon.clone()),
        |_| {
            stage_c_calls += 1;
            Some(fallback_exe_icon.clone())
        },
    );
    assert!(r1.has_visual_change);
    assert_eq!(r1.gdi_decode_count, 1);
    assert_eq!(r1.stage_c_fallback_count, 0);
    assert_eq!(stage_c_calls, 0);
    assert_eq!(r1.entries.len(), 1);
    assert!(r1.entries[0].is_visible);
    assert!(!r1.entries[0].is_blank_frame);
    assert_eq!(r1.entries[0].frame_hash, green_hash);
    assert_eq!(r1.entries[0].frame_revision, 1);
    assert_eq!(r1.entries[0].icon, Some(green_icon.clone()));
    assert!(!r1.entries[0].is_blinking);

    // Frame 2 (t = 400 ms): Intentional transparent blink-off HICON -> MUST stay blank transparent,
    // NEVER invoke Stage C fallback, increment frame_revision, and keep slot in-place.
    let s2 = [make_slot_sample(
        wechat_key.0,
        wechat_key.1,
        0x1002,
        11,
        0,
        "微信",
        r"C:\Program Files\Tencent\WeChat\WeChat.exe",
    )];
    let r2 = scanner.poll_with_snapshot(
        400,
        &s2,
        |_| TrayIconFrame::IntentionalBlank,
        |_| {
            stage_c_calls += 1;
            Some(fallback_exe_icon.clone())
        },
    );
    assert!(r2.has_visual_change);
    assert_eq!(r2.gdi_decode_count, 1);
    assert_eq!(r2.stage_c_fallback_count, 0);
    assert_eq!(
        stage_c_calls, 0,
        "IntentionalBlank blink-off frame is strictly forbidden from triggering Stage C fallback"
    );
    assert_eq!(r2.entries.len(), 1, "slot must remain in-place during blank blink-off frame");
    assert!(r2.entries[0].is_visible);
    assert!(r2.entries[0].is_blank_frame);
    assert_eq!(r2.entries[0].icon, None);
    assert_eq!(r2.entries[0].frame_hash, BLANK_FRAME_HASH);
    assert_eq!(r2.entries[0].frame_revision, 2);
    assert_eq!(r2.changed_revisions, vec![(wechat_key, 2)]);
    assert!(!r2.entries[0].is_blinking, "1 transition is below the >=2 blink threshold");

    // Frame 3 (t = 800 ms): Returns to Visible green icon -> frame_revision increments to 3,
    // Stage C still never called, and 2nd switch within 1.6s sets is_blinking = true.
    let r3 = scanner.poll_with_snapshot(
        800,
        &s1,
        |_| TrayIconFrame::Visible(green_icon.clone()),
        |_| {
            stage_c_calls += 1;
            Some(fallback_exe_icon.clone())
        },
    );
    assert!(r3.has_visual_change);
    assert_eq!(stage_c_calls, 0);
    assert_eq!(r3.entries.len(), 1);
    assert!(!r3.entries[0].is_blank_frame);
    assert_eq!(r3.entries[0].icon, Some(green_icon));
    assert_eq!(r3.entries[0].frame_hash, green_hash);
    assert_eq!(r3.entries[0].frame_revision, 3);
    assert_eq!(r3.changed_revisions, vec![(wechat_key, 3)]);
    assert!(r3.entries[0].is_blinking);
    assert_eq!(r3.blinking_changes, vec![(wechat_key, true)]);
}


#[test]
fn tray_scanner_nis_hidden_blink_and_1200ms_in_place_ghost_hold() {
    let mut scanner = TrayScanner::new(32);
    let left_key = (0x6001, 1);
    let wechat_key = (0x6002, 1);
    let right_key = (0x6003, 1);

    let left_icon = solid_rgba_icon(0x10, 0x20, 0xFF, 0xFF);
    let wechat_icon = solid_rgba_icon(0x07, 0xC1, 0x60, 0xFF);
    let right_icon = solid_rgba_icon(0xFF, 0x80, 0x00, 0xFF);
    let wechat_hash = compute_tray_frame_hash(Some(&wechat_icon));
    let mut stage_c_calls = 0usize;

    let build_samples = |wechat_dw_state: u32| {
        vec![
            make_slot_sample(left_key.0, left_key.1, 0xA1, 1, 0, "Left", r"C:\Apps\Left.exe"),
            make_slot_sample(
                wechat_key.0,
                wechat_key.1,
                0xA2,
                2,
                wechat_dw_state,
                "WeChat",
                r"C:\Apps\WeChat.exe",
            ),
            make_slot_sample(right_key.0, right_key.1, 0xA3, 3, 0, "Right", r"C:\Apps\Right.exe"),
        ]
    };

    let decode_for = |sample: &RawToolbarSlotSample| match sample.owner_hwnd {
        x if x == left_key.0 => TrayIconFrame::Visible(left_icon.clone()),
        x if x == wechat_key.0 => TrayIconFrame::Visible(wechat_icon.clone()),
        _ => TrayIconFrame::Visible(right_icon.clone()),
    };

    // Initial visible frame at t = 0 ms: order [Left, WeChat, Right].
    let r0 = scanner.poll_with_snapshot(0, &build_samples(0), decode_for, |_| {
        stage_c_calls += 1;
        None
    });
    assert_eq!(r0.entries.len(), 3);
    assert_eq!(
        r0.entries.iter().map(|e| e.runtime_key()).collect::<Vec<_>>(),
        vec![left_key, wechat_key, right_key]
    );
    assert_eq!(stage_c_calls, 0);

    // Toggle NIS_HIDDEN every 450 ms across 3 full blink cycles: slot must NEVER vanish or reorder!
    for cycle in 0..3u64 {
        let hide_t = 450 + cycle * 900;
        let r_hide = scanner.poll_with_snapshot(
            hide_t,
            &build_samples(NIS_HIDDEN_FLAG),
            decode_for,
            |_| {
                stage_c_calls += 1;
                Some(wechat_icon.clone())
            },
        );
        assert_eq!(r_hide.entries.len(), 3, "cycle {cycle}: NIS_HIDDEN must hold in-place");
        assert_eq!(
            r_hide.entries.iter().map(|e| e.runtime_key()).collect::<Vec<_>>(),
            vec![left_key, wechat_key, right_key],
            "cycle {cycle}: slot order must stay strictly in-place during ghost hold"
        );
        assert!(r_hide.entries[1].is_visible);
        assert!(r_hide.entries[1].is_blank_frame);
        assert_eq!(r_hide.entries[1].icon, None);
        assert_eq!(r_hide.entries[1].frame_hash, BLANK_FRAME_HASH);
        assert!(r_hide.removed_slots.is_empty());
        assert_eq!(r_hide.gdi_decode_count, 0, "NIS_HIDDEN ghost hold needs 0 GDI decodes");
        assert_eq!(stage_c_calls, 0, "previously visible slot must never trigger Stage C");

        let show_t = hide_t + 450;
        let r_show = scanner.poll_with_snapshot(show_t, &build_samples(0), decode_for, |_| {
            stage_c_calls += 1;
            None
        });
        assert_eq!(r_show.entries.len(), 3);
        assert_eq!(
            r_show.entries.iter().map(|e| e.runtime_key()).collect::<Vec<_>>(),
            vec![left_key, wechat_key, right_key]
        );
        assert!(!r_show.entries[1].is_blank_frame);
        assert_eq!(r_show.entries[1].frame_hash, wechat_hash);
        assert!(r_show.entries[1].icon.is_some());
        assert!(r_show.entries[1].is_blinking);
    }

    // Continuous NIS_HIDDEN starting at t = 3500 ms:
    // - At t = 3500 + 1200 (4700 ms): still held in-place;
    // - At t = 3500 + 1201 (4701 ms): > 1200 ms elapsed -> permanently removed!
    let r_start_hide =
        scanner.poll_with_snapshot(3500, &build_samples(NIS_HIDDEN_FLAG), decode_for, |_| None);
    assert_eq!(r_start_hide.entries.len(), 3);
    assert!(r_start_hide.entries[1].is_blank_frame);

    let r_mid_hide = scanner.poll_with_snapshot(
        3500 + 600,
        &build_samples(NIS_HIDDEN_FLAG),
        decode_for,
        |_| None,
    );
    assert_eq!(r_mid_hide.entries.len(), 3);
    assert!(r_mid_hide.entries[1].is_blank_frame);
    assert_eq!(r_mid_hide.gdi_decode_count, 0);
    assert!(!r_mid_hide.has_visual_change, "steady ghost hold must not spuriously wake UI");

    let r_edge_hide = scanner.poll_with_snapshot(
        3500 + TRAY_GHOST_HOLD_MS,
        &build_samples(NIS_HIDDEN_FLAG),
        decode_for,
        |_| None,
    );
    assert_eq!(r_edge_hide.entries.len(), 3, "exact 1200 ms boundary stays held in-place");
    assert!(r_edge_hide.removed_slots.is_empty());

    let r_expired = scanner.poll_with_snapshot(
        3500 + TRAY_GHOST_HOLD_MS + 1,
        &build_samples(NIS_HIDDEN_FLAG),
        decode_for,
        |_| None,
    );
    assert!(r_expired.has_visual_change);
    assert_eq!(r_expired.removed_slots, vec![wechat_key]);
    assert_eq!(
        r_expired.entries.iter().map(|e| e.runtime_key()).collect::<Vec<_>>(),
        vec![left_key, right_key]
    );

    // Also verify `InvalidOrMissing` Stage C rule + transient absence recovery vs dead HWND prune:
    let mut scanner2 = TrayScanner::new(32);
    let fresh_key = (0x7001, 1);
    let fallback_icon = solid_rgba_icon(0x22, 0x88, 0xEE, 0xFF);
    let mut fresh_stage_c = 0usize;
    let r_fresh = scanner2.poll_with_snapshot(
        0,
        &[make_slot_sample(fresh_key.0, fresh_key.1, 0, 0, 0, "Fresh", r"C:\Apps\Fresh.exe")],
        |_| TrayIconFrame::InvalidOrMissing,
        |_| {
            fresh_stage_c += 1;
            Some(fallback_icon.clone())
        },
    );
    assert_eq!(fresh_stage_c, 1, "!has_ever_had_visible_icon must run Stage C fallback");
    assert_eq!(r_fresh.entries.len(), 1);
    assert_eq!(r_fresh.entries[0].icon, Some(fallback_icon));

    // Once visible icon arrives, transient disappearance (live HWND) enters 1200 ms Ghost Hold and
    // recovers cleanly even with identical `(raw_hicon, i_bitmap, dw_state)`, whereas `!IsWindow`
    // removes immediately.
    let live_sample = [make_slot_sample(
        fresh_key.0,
        fresh_key.1,
        0xB1,
        4,
        0,
        "Fresh",
        r"C:\Apps\Fresh.exe",
    )];
    let _ = scanner2.poll_with_snapshot(
        100,
        &live_sample,
        |_| TrayIconFrame::Visible(wechat_icon.clone()),
        |_| {
            fresh_stage_c += 1;
            None
        },
    );
    let r_absent = scanner2.poll_with_snapshot_and_liveness(
        500,
        &[],
        |_| TrayIconFrame::Visible(wechat_icon.clone()),
        |_| None,
        |_| true,
    );
    assert_eq!(r_absent.entries.len(), 1, "transient absence with live HWND must enter Ghost Hold");
    assert!(r_absent.entries[0].is_blank_frame);

    let r_recover = scanner2.poll_with_snapshot_and_liveness(
        950,
        &live_sample,
        |_| TrayIconFrame::Visible(wechat_icon.clone()),
        |_| None,
        |_| true,
    );
    assert_eq!(r_recover.entries.len(), 1);
    assert!(
        !r_recover.entries[0].is_blank_frame,
        "reappearing with identical (hicon, i_bitmap, dw_state) must recover from absence Ghost Hold"
    );
    assert_eq!(r_recover.entries[0].frame_hash, wechat_hash);

    let r_dead = scanner2.poll_with_snapshot_and_liveness(
        1070,
        &[],
        |_| TrayIconFrame::InvalidOrMissing,
        |_| None,
        |_| false,
    );
    assert!(r_dead.entries.is_empty(), "destroyed !IsWindow HWND must prune immediately");
    assert_eq!(r_dead.removed_slots, vec![fresh_key]);
    assert_eq!(fresh_stage_c, 1, "Stage C must never re-run once slot has had a visible icon");
}


#[test]
fn tray_scanner_blink_window_idle_zero_decode_360ms_recheck_and_click_clear() {
    let mut scanner = TrayScanner::new(32);
    let key = (0x8001, 5);
    let icon_a = solid_rgba_icon(0x11, 0xCC, 0x44, 0xFF);
    let icon_b = solid_rgba_icon(0xFF, 0x33, 0x22, 0xFF);
    let hash_a = compute_tray_frame_hash(Some(&icon_a));
    let hash_b = compute_tray_frame_hash(Some(&icon_b));
    assert_ne!(hash_a, hash_b);

    let sample_h1 = [make_slot_sample(key.0, key.1, 0x501, 1, 0, "QQ", r"C:\Apps\QQ.exe")];
    let sample_h2 = [make_slot_sample(key.0, key.1, 0x502, 2, 0, "QQ", r"C:\Apps\QQ.exe")];

    // 1. Initial discovery at t = 0 ms -> 1 decode, not blinking.
    let r0 = scanner.poll_with_snapshot(
        0,
        &sample_h1,
        |_| TrayIconFrame::Visible(icon_a.clone()),
        |_| None,
    );
    assert_eq!(r0.gdi_decode_count, 1);
    assert!(r0.has_visual_change);
    assert!(!r0.entries[0].is_blinking);

    // 2. Idle unchanged polls: 0 GDI allocations & 0 visual changes (0 fps idle).
    for step in 1..=5u64 {
        let r_idle = scanner.poll_with_snapshot(
            step * 120,
            &sample_h1,
            |_| panic!("decode_hicon must NOT be called when idle and unchanged"),
            |_| panic!("stage_c must NOT be called when idle"),
        );
        assert_eq!(r_idle.gdi_decode_count, 0);
        assert_eq!(r_idle.stage_c_fallback_count, 0);
        assert!(!r_idle.has_visual_change);
    }

    // 3. Slow transitions (> 1.6 s apart) must NOT set `is_blinking`.
    let r_slow1 = scanner.poll_with_snapshot(
        1_000,
        &sample_h2,
        |_| TrayIconFrame::Visible(icon_b.clone()),
        |_| None,
    );
    assert!(!r_slow1.entries[0].is_blinking);

    let r_slow2 = scanner.poll_with_snapshot(
        2_700, // 1700 ms > 1600 ms window
        &sample_h1,
        |_| TrayIconFrame::Visible(icon_a.clone()),
        |_| None,
    );
    assert!(
        !r_slow2.entries[0].is_blinking,
        "transitions > 1.6 s apart must not falsely activate is_blinking"
    );

    // 4. >= 2 transitions within 1.6 s -> `is_blinking == true` (start at 4_500 ms so the
    //    earlier 2_700 ms slow transition is outside the 1_600 ms window: 4_500 - 2_700 = 1_800).
    let r_fast1 = scanner.poll_with_snapshot(
        4_500,
        &sample_h2,
        |_| TrayIconFrame::IntentionalBlank,
        |_| None,
    );
    assert!(!r_fast1.entries[0].is_blinking);
    let r_fast2 = scanner.poll_with_snapshot(
        4_900,
        &sample_h1,
        |_| TrayIconFrame::Visible(icon_a.clone()),
        |_| None,
    );
    assert!(r_fast2.entries[0].is_blinking);
    assert_eq!(r_fast2.blinking_changes, vec![(key, true)]);
    let rev_before_recheck = r_fast2.entries[0].frame_revision;

    // 5. While `is_blinking == true` with unchanged `(raw_hicon, i_bitmap, dw_state)`:
    //    - < 360 ms -> 0 GDI decodes;
    //    - >= 360 ms -> 1 recheck decode that catches rare in-place shared-HICON mutation!
    let r_wait1 = scanner.poll_with_snapshot(
        5_020,
        &sample_h1,
        |_| panic!("must not recheck before 360 ms"),
        |_| None,
    );
    assert_eq!(r_wait1.gdi_decode_count, 0);
    assert!(!r_wait1.has_visual_change);

    let r_wait2 = scanner.poll_with_snapshot(
        5_140,
        &sample_h1,
        |_| panic!("must not recheck before 360 ms"),
        |_| None,
    );
    assert_eq!(r_wait2.gdi_decode_count, 0);
    assert!(!r_wait2.has_visual_change);

    let recheck_t = 4_900 + TRAY_BLINK_RECHECK_MS; // 5260 ms
    let r_recheck_mut = scanner.poll_with_snapshot(
        recheck_t,
        &sample_h1, // identical raw_hicon, i_bitmap, dw_state!
        |_| TrayIconFrame::Visible(icon_b.clone()), // shared HICON mutated in-place!
        |_| None,
    );
    assert_eq!(r_recheck_mut.gdi_decode_count, 1, "360 ms blink recheck must decode");
    assert!(r_recheck_mut.has_visual_change);
    assert_eq!(r_recheck_mut.entries[0].frame_hash, hash_b);
    assert_eq!(r_recheck_mut.entries[0].frame_revision, rev_before_recheck + 1);

    // Recheck at +360 ms with unchanged pixels -> 1 decode, 0 revision bump, has_visual_change == false.
    let r_recheck_same = scanner.poll_with_snapshot(
        recheck_t + TRAY_BLINK_RECHECK_MS,
        &sample_h1,
        |_| TrayIconFrame::Visible(icon_b.clone()),
        |_| None,
    );
    assert_eq!(r_recheck_same.gdi_decode_count, 1);
    assert!(!r_recheck_same.has_visual_change);
    assert_eq!(r_recheck_same.entries[0].frame_revision, rev_before_recheck + 1);

    // 6. 2.2 s (`2200 ms`) without frame_hash change -> `is_blinking` clears to `false`.
    let r_before_idle_clear = scanner.poll_with_snapshot(
        recheck_t + TRAY_BLINK_IDLE_CLEAR_MS - 1,
        &sample_h1,
        |_| TrayIconFrame::Visible(icon_b.clone()),
        |_| None,
    );
    assert!(r_before_idle_clear.entries[0].is_blinking);

    let r_idle_clear = scanner.poll_with_snapshot(
        recheck_t + TRAY_BLINK_IDLE_CLEAR_MS,
        &sample_h1,
        |_| TrayIconFrame::Visible(icon_b.clone()),
        |_| None,
    );
    assert!(!r_idle_clear.entries[0].is_blinking);
    assert_eq!(r_idle_clear.blinking_changes, vec![(key, false)]);
    assert!(r_idle_clear.has_visual_change);

    // After blinking stops, even > 360 ms later -> 0 GDI decodes & 0 visual changes.
    let r_post_idle = scanner.poll_with_snapshot(
        recheck_t + TRAY_BLINK_IDLE_CLEAR_MS + 600,
        &sample_h1,
        |_| panic!("0 GDI decodes expected once is_blinking returns to false"),
        |_| None,
    );
    assert_eq!(r_post_idle.gdi_decode_count, 0);
    assert!(!r_post_idle.has_visual_change);

    // 7. User click immediately clears `is_blinking = false`.
    let _ = scanner.poll_with_snapshot(
        9_000,
        &sample_h2,
        |_| TrayIconFrame::IntentionalBlank,
        |_| None,
    );
    let r_blink_again = scanner.poll_with_snapshot(
        9_400,
        &sample_h1,
        |_| TrayIconFrame::Visible(icon_a.clone()),
        |_| None,
    );
    assert!(r_blink_again.entries[0].is_blinking);

    assert!(scanner.notify_slot_clicked(key));
    assert!(!scanner.notify_slot_clicked(key), "second click is a no-op");
    assert!(!scanner.current_entries()[0].is_blinking);

    let r_after_click = scanner.poll_with_snapshot(
        9_520,
        &sample_h1,
        |_| panic!("click clear must not force GDI decode on unchanged slot"),
        |_| None,
    );
    assert!(!r_after_click.entries[0].is_blinking);
    assert_eq!(r_after_click.blinking_changes, vec![(key, false)]);
    assert!(r_after_click.has_visual_change);

    // A single follow-up switch right after click must NOT re-trigger `is_blinking` because
    // pre-click sliding window timestamps were cleared on click.
    let r_one_after_click = scanner.poll_with_snapshot(
        9_700,
        &sample_h2,
        |_| TrayIconFrame::Visible(icon_b.clone()),
        |_| None,
    );
    assert!(!r_one_after_click.entries[0].is_blinking);
}


#[test]
fn tray_decode_hicon_3state_distinguishes_visible_intentional_blank_and_invalid_gdi_handles() {
    use std::ffi::c_void;
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
    };
    use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, HICON, ICONINFO};
    use shell_win32::{OwnedHBitmap, OwnedHIcon, OwnedScreenDc};

    // 1. Null & invalid HICON -> InvalidOrMissing.
    assert_eq!(
        decode_tray_hicon_frame(HICON::default(), 32),
        TrayIconFrame::InvalidOrMissing
    );
    assert_eq!(
        decode_tray_hicon_frame(HICON(0xDEAD_BEEFusize as *mut c_void), 32),
        TrayIconFrame::InvalidOrMissing
    );

    let make_test_hicon = |fill_bgra: [u8; 4], all_transparent_mask: bool| -> OwnedHIcon {
        let screen_dc = OwnedScreenDc::acquire().expect("screen dc");
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: 16,
                biHeight: -16,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let color_bmp = OwnedHBitmap(
            unsafe { CreateDIBSection(Some(screen_dc.0), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) }
                .expect("CreateDIBSection"),
        );
        let slice = unsafe { std::slice::from_raw_parts_mut(bits as *mut u8, 16 * 16 * 4) };
        for px in slice.as_chunks_mut::<4>().0 {
            px.copy_from_slice(&fill_bgra);
        }
        let mask_bytes = [if all_transparent_mask { 0xFFu8 } else { 0x00u8 }; 16 * 2];
        let mask_bmp = OwnedHBitmap(unsafe {
            CreateBitmap(16, 16, 1, 1, Some(mask_bytes.as_ptr() as *const c_void))
        });
        let info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask_bmp.0,
            hbmColor: color_bmp.0,
        };
        OwnedHIcon(unsafe { CreateIconIndirect(&info) }.expect("CreateIconIndirect"))
    };

    // 2. Real fully transparent Win32 HICON (WeChat/QQ blink-off icon) -> IntentionalBlank!
    let blank_hicon = make_test_hicon([0, 0, 0, 0], true);
    assert_eq!(
        decode_tray_hicon_frame(blank_hicon.0, 32),
        TrayIconFrame::IntentionalBlank,
        "valid all-transparent Win32 HICON must classify as IntentionalBlank"
    );

    // 3. Real green Win32 HICON -> Visible with non-zero hash!
    let green_hicon = make_test_hicon([0x60, 0xC1, 0x07, 0xFF], false);
    match decode_tray_hicon_frame(green_hicon.0, 32) {
        TrayIconFrame::Visible(icon) => {
            assert_ne!(compute_tray_frame_hash(Some(&icon)), BLANK_FRAME_HASH);
        }
        other => panic!("expected TrayIconFrame::Visible for green HICON, got {other:?}"),
    }

    // 4. Zero GDI handle leak across 60 repeated 3-state decodes (both Visible & IntentionalBlank):
    let (gdi_before, _) = shell_win32::get_gui_resource_counts();
    for _ in 0..30 {
        assert_eq!(
            decode_tray_hicon_frame(blank_hicon.0, 32),
            TrayIconFrame::IntentionalBlank
        );
        assert!(matches!(
            decode_tray_hicon_frame(green_hicon.0, 32),
            TrayIconFrame::Visible(_)
        ));
    }
    let (gdi_after, _) = shell_win32::get_gui_resource_counts();
    assert!(
        gdi_after.saturating_sub(gdi_before) <= 2,
        "GDI handles leaked across 60 3-state tray decodes: before={gdi_before}, after={gdi_after}"
    );
}

use super::*;

#[test]
fn tray_app_scenario1_intentional_blank_forbids_stage_c_and_preserves_slot_width() {
    use shell_win32::{
        RawToolbarSlotSample, TRAY_POLL_INTERVAL_MS, TrayIconFrame, TrayScanner,
        TrayToolbarContainer,
    };

    assert_eq!(TRAY_POLL_INTERVAL_MS, 120);
    let store = UiIconStore::default();
    let mut scanner = TrayScanner::new(32);
    let green = make_solid_tray_icon(32, 32, [7, 193, 96, 255]);
    let blue = make_solid_tray_icon(32, 32, [0, 122, 255, 255]);

    let mk_sample = |hwnd: isize, uid: u32, hicon: isize, tip: &str, exe: &str| {
        RawToolbarSlotSample {
            container: TrayToolbarContainer::SysPagerPromoted,
            owner_hwnd: hwnd,
            uid,
            raw_hicon: hicon,
            tooltip: tip.into(),
            exe_path: exe.into(),
            hwnd_valid: true,
            is_promoted: true,
            ..Default::default()
        }
    };

    let sample_clash = mk_sample(0x4101, 1, 0xA001, "Clash", r"C:\Apps\clash.exe");
    let sample_wechat_on = mk_sample(0x4102, 2, 0xB001, "WeChat", r"C:\Apps\WeChat.exe");
    let sample_wechat_blank = mk_sample(0x4102, 2, 0xB002, "WeChat", r"C:\Apps\WeChat.exe");

    // 1. Visible frame (`green`).
    let r1 = scanner.poll_with_snapshot(
        1_000,
        &[sample_clash.clone(), sample_wechat_on.clone()],
        |s| match s.raw_hicon {
            0xA001 => TrayIconFrame::Visible(blue.clone()),
            0xB001 => TrayIconFrame::Visible(green.clone()),
            _ => TrayIconFrame::InvalidOrMissing,
        },
        |_| panic!("Stage C must NOT run when HICON decoded cleanly"),
    );
    assert_eq!(r1.stage_c_fallback_count, 0);
    let ui1 = store.build_tray_items(&r1.entries);
    assert_eq!(ui1.len(), 2);
    assert_eq!(store.tray_pixel_cache_len(), 2);
    let wechat_px_id = store
        .tray_pixel_signature((0x4102, 2), &ui1[1].id)
        .expect("wechat cached")
        .0;
    assert!(!ui1[1].is_blank_frame);
    assert!(ui1[1].has_icon);

    let mut rt = rune::Runtime::new(
        MenuBarState {
            active_app_name: "Finder".into(),
            clock_text: "10:00".into(),
            ..Default::default()
        },
        shell_ui::menubar_view,
        (1440.0, shell_ui::MENUBAR_HEIGHT_DIP),
        rune::Env::new(true, 1.5),
    );
    rt.poll = Some(shell_ui::menubar_poll);
    rt.update(|s, _| s.set_tray_items_explicit(ui1.clone()));
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    let key_clash = format!("menubar-tray-item-{}", ui1[0].id);
    let key_wechat = format!("menubar-tray-item-{}", ui1[1].id);
    let clash_rect_1 = rt.presented(&key_clash).expect("clash 1").0;
    let wechat_rect_1 = rt.presented(&key_wechat).expect("wechat 1").0;

    // 2. Intentional transparent blink-off frame (`raw_hicon = 0xB002`):
    //    Stage C fallback MUST NOT fire; slot stays in-place with blank transparent frame.
    let r2 = scanner.poll_with_snapshot(
        1_450,
        &[sample_clash.clone(), sample_wechat_blank],
        |s| match s.raw_hicon {
            0xA001 => TrayIconFrame::Visible(blue.clone()),
            0xB002 => TrayIconFrame::IntentionalBlank,
            _ => TrayIconFrame::InvalidOrMissing,
        },
        |_| panic!("Stage C MUST NOT be invoked on IntentionalBlank blink frame"),
    );
    assert_eq!(r2.stage_c_fallback_count, 0);
    assert_eq!(r2.entries.len(), 2);
    assert!(r2.entries[1].is_visible);
    assert!(r2.entries[1].is_blank_frame);
    assert_eq!(r2.entries[1].frame_hash, BLANK_FRAME_HASH);
    assert_eq!(r2.entries[1].frame_revision, r1.entries[1].frame_revision + 1);

    let ui2 = store.build_tray_items(&r2.entries);
    assert_eq!(store.tray_pixel_cache_len(), 2);
    assert_eq!(
        store
            .tray_pixel_signature((0x4102, 2), &ui2[1].id)
            .expect("wechat stays warm")
            .0,
        wechat_px_id,
        "IntentionalBlank must preserve the Pixels slot handle without reallocation"
    );
    assert!(ui2[1].is_blank_frame);
    assert!(ui2[1].is_effectively_blank());
    assert!(!ui2[1].has_icon);
    assert_eq!(ui2[1].frame_hash, BLANK_FRAME_HASH);

    rt.update(|s, _| s.set_tray_items_explicit(ui2.clone()));
    rt.frame(1.0 / 60.0);
    assert_eq!(
        rt.presented(&key_clash).expect("clash 2").0,
        clash_rect_1,
        "adjacent slot must have 0.0 px horizontal jitter during IntentionalBlank"
    );
    assert_eq!(
        rt.presented(&key_wechat).expect("wechat 2").0,
        wechat_rect_1,
        "blank tray slot must preserve exact fixed 22x22 DIP bounds"
    );

    // 3. Recovery back to Visible (`green`) reuses the exact same Pixels handle.
    let r3 = scanner.poll_with_snapshot(
        1_900,
        &[sample_clash, sample_wechat_on],
        |s| match s.raw_hicon {
            0xA001 => TrayIconFrame::Visible(blue.clone()),
            0xB001 => TrayIconFrame::Visible(green.clone()),
            _ => TrayIconFrame::InvalidOrMissing,
        },
        |_| panic!("Stage C must not fire on blink recovery"),
    );
    let ui3 = store.build_tray_items(&r3.entries);
    assert!(!ui3[1].is_blank_frame);
    assert!(ui3[1].has_icon);
    assert_eq!(ui3[1].frame_revision, r2.entries[1].frame_revision + 1);
    assert_eq!(
        store
            .tray_pixel_signature((0x4102, 2), &ui3[1].id)
            .expect("wechat recovered")
            .0,
        wechat_px_id
    );
}

#[test]
fn tray_app_scenario2_nis_hidden_450ms_ghost_hold_and_post_1200ms_eviction() {
    use shell_win32::{
        NIS_HIDDEN_FLAG, RawToolbarSlotSample, TRAY_GHOST_HOLD_MS, TrayIconFrame, TrayScanner,
        TrayToolbarContainer,
    };

    assert_eq!(TRAY_GHOST_HOLD_MS, 1_200);
    let (runtime, pw, s1w, s2w, cleanup_paths) = make_test_headless_runtime("nis_ghost");
    let mut scanner = TrayScanner::new(32);
    let green = make_solid_tray_icon(32, 32, [16, 200, 120, 255]);

    let mk = |dw_state: u32| {
        vec![RawToolbarSlotSample {
            container: TrayToolbarContainer::SysPagerPromoted,
            owner_hwnd: 0x5201,
            uid: 9,
            raw_hicon: 0xC001,
            dw_state,
            tooltip: "Feishu".into(),
            exe_path: r"C:\Apps\Feishu.exe".into(),
            hwnd_valid: true,
            is_promoted: true,
            ..Default::default()
        }]
    };

    // Initial visible frame at t=0.
    let p0 = scanner.poll_with_snapshot(
        0,
        &mk(0),
        |_| TrayIconFrame::Visible(green.clone()),
        |_| None,
    );
    assert!(runtime.dispatch_live_tray_snapshot(p0.entries));
    assert_eq!(runtime.icon_store.tray_pixel_cache_len(), 1);
    let slot_id = runtime.tray_entries.read().unwrap()[0].id.clone();
    let base_px_id = runtime
        .icon_store
        .tray_pixel_signature((0x5201, 9), &slot_id)
        .expect("cached")
        .0;

    // Toggle `NIS_HIDDEN_FLAG` every 450 ms (strictly within 1200 ms Ghost Hold).
    for &(now_ms, hidden) in &[
        (450u64, true),
        (900, false),
        (1_350, true),
        (1_800, false),
    ] {
        let res = scanner.poll_with_snapshot(
            now_ms,
            &mk(if hidden { NIS_HIDDEN_FLAG } else { 0 }),
            |_| TrayIconFrame::Visible(green.clone()),
            |_| panic!("Stage C must NOT fire during Ghost Hold"),
        );
        assert_eq!(res.entries.len(), 1, "slot must stay in-place at t={now_ms}");
        assert_eq!(res.entries[0].is_blank_frame, hidden);
        assert!(runtime.dispatch_live_tray_snapshot(res.entries));
        assert_eq!(runtime.tray_entries.read().unwrap().len(), 1);
        assert_eq!(runtime.icon_store.tray_pixel_cache_len(), 1);
        assert_eq!(
            runtime
                .icon_store
                .tray_pixel_signature((0x5201, 9), &slot_id)
                .expect("same handle during ghost hold")
                .0,
            base_px_id
        );
    }
    assert_eq!(pw.load(Ordering::Acquire), s1w.load(Ordering::Acquire));
    assert_eq!(pw.load(Ordering::Acquire), s2w.load(Ordering::Acquire));

    // Now keep `NIS_HIDDEN_FLAG` continuously for > 1200 ms (`2000 -> 3300 ms`).
    let p_hide = scanner.poll_with_snapshot(
        2_000,
        &mk(NIS_HIDDEN_FLAG),
        |_| TrayIconFrame::Visible(green.clone()),
        |_| None,
    );
    assert_eq!(p_hide.entries.len(), 1);
    assert!(p_hide.entries[0].is_blank_frame);
    assert!(runtime.dispatch_live_tray_snapshot(p_hide.entries));
    assert_eq!(runtime.icon_store.tray_pixel_cache_len(), 1);

    let p_expired = scanner.poll_with_snapshot(
        3_300,
        &mk(NIS_HIDDEN_FLAG),
        |_| TrayIconFrame::Visible(green.clone()),
        |_| None,
    );
    assert!(p_expired.entries.is_empty(), "must remove after > 1200 ms continuous hide");
    assert!(runtime.dispatch_live_tray_snapshot(p_expired.entries));
    assert!(runtime.tray_entries.read().unwrap().is_empty());
    assert_eq!(
        runtime.icon_store.tray_pixel_cache_len(),
        0,
        "evicted slot must drop Pixels handle immediately to prevent VRAM leak"
    );

    for p in cleanup_paths {
        let _ = fs::remove_file(p);
    }
}

#[test]
fn tray_app_scenario3_2000_frame_revisions_reuse_single_slot_zero_leak_across_all_monitors() {
    let store = UiIconStore::default();
    let runtime_id = (0x7001_isize, 7_u32);
    let mk_entry = |rev: u64, rgba: [u8; 4], is_blank: bool| TrayIconEntry {
        id: "wechat-runtime".into(),
        hwnd: runtime_id.0,
        uid: runtime_id.1,
        tooltip: "WeChat".into(),
        icon: (!is_blank).then(|| make_solid_tray_icon(32, 32, rgba)),
        is_visible: true,
        is_promoted: true,
        frame_hash: if is_blank {
            BLANK_FRAME_HASH
        } else {
            0x9E37_79B9_7F4A_7C15_u64.wrapping_mul(rev) | 1
        },
        frame_revision: rev,
        is_blank_frame: is_blank,
        is_blinking: true,
        ..Default::default()
    };

    // 3 independent MenuBar runtimes (primary @ 150% DPI + 2 secondaries @ 100% & 125% DPI).
    let mut monitor_rts: Vec<rune::Runtime<MenuBarState>> = [1.5_f32, 1.0_f32, 1.25_f32]
        .into_iter()
        .map(|scale| {
            let mut rt = rune::Runtime::new(
                MenuBarState {
                    active_app_name: "Finder".into(),
                    clock_text: "10:31".into(),
                    ..Default::default()
                },
                shell_ui::menubar_view,
                (1440.0, shell_ui::MENUBAR_HEIGHT_DIP),
                rune::Env::new(true, scale),
            );
            rt.poll = Some(shell_ui::menubar_poll);
            rt
        })
        .collect();

    let first_items = store.build_tray_items(&[mk_entry(1, [7, 193, 96, 255], false)]);
    assert_eq!(store.tray_pixel_cache_len(), 1);
    let initial_px_id = store
        .tray_pixel_signature(runtime_id, "wechat-runtime")
        .expect("cached")
        .0;
    let initial_px_handle = first_items[0].icon.clone();
    for rt in &mut monitor_rts {
        let items = first_items.clone();
        rt.update(move |s, _| s.set_tray_items_explicit(items));
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.images.pages.len(), 1);
    }
    let baseline_page_bytes: Vec<usize> = monitor_rts
        .iter()
        .map(|rt| rt.images.pages[0].pixel_bytes())
        .collect();

    // 2,000 consecutive frame_revision updates (visible + blank blink cycles).
    let mut expected_uploads: u64 = 1;
    for rev in 2..=2_000_u64 {
        let is_blank = rev % 4 == 0;
        let rgba = [
            ((rev * 29) % 250 + 1) as u8,
            ((rev * 53) % 250 + 1) as u8,
            ((rev * 97) % 250 + 1) as u8,
            255,
        ];
        let items = store.build_tray_items(&[mk_entry(rev, rgba, is_blank)]);
        if !is_blank {
            expected_uploads += 1;
        }

        assert_eq!(
            store.tray_pixel_cache_len(),
            1,
            "cache size must stay strictly constant at rev={rev}"
        );
        assert_eq!(
            store
                .tray_pixel_signature(runtime_id, "wechat-runtime")
                .expect("still cached")
                .0,
            initial_px_id,
            "Pixels handle ID must stay identical (in-place overwrite) at rev={rev}"
        );
        assert_eq!(store.tray_pixel_revision(runtime_id, "wechat-runtime"), Some(rev));

        // Periodically drive all 3 monitors' Rune renderers to prove every monitor's
        // ImageAtlas reuses the exact same slot with 0 page/byte growth.
        if rev <= 10 || rev % 100 == 0 || rev == 2_000 {
            for (m_idx, rt) in monitor_rts.iter_mut().enumerate() {
                let cloned = items.clone();
                rt.update(move |s, _| s.set_tray_items_explicit(cloned));
                rt.frame(1.0 / 60.0);
                assert_eq!(
                    rt.images.pages.len(),
                    1,
                    "monitor #{m_idx} atlas page count must not grow at rev={rev}"
                );
                assert_eq!(
                    rt.images.pages[0].pixel_bytes(),
                    baseline_page_bytes[m_idx],
                    "monitor #{m_idx} atlas bytes must remain constant at rev={rev}"
                );
            }
        }
    }
    assert_eq!(store.tray_pixel_upload_count(), expected_uploads);

    // Permanently removing the slot drops its Pixels handle everywhere (across ALL N monitors)
    // and reclaims atlas slots on every monitor.
    let empty = store.build_tray_items(&[]);
    assert!(empty.is_empty());
    assert_eq!(store.tray_pixel_cache_len(), 0);
    drop(first_items);
    drop(initial_px_handle);

    // Pass 1: broadcast the removal to ALL 3 monitors first so every monitor drops its
    // `TrayIconViewItem` clone of `Pixels` (`Arc<FrameInner>` strong_count -> 0).
    for rt in &mut monitor_rts {
        rt.update(|s, _| s.set_tray_items_explicit(Vec::new()));
        rt.frame(1.0 / 60.0);
    }
    // Pass 2: next frame / `end_frame` reclaims the freed atlas slots on all 3 monitors.
    for (m_idx, rt) in monitor_rts.iter_mut().enumerate() {
        rt.frame(1.0 / 60.0);
        rt.images.end_frame();
        assert!(
            rt.images.pages.is_empty(),
            "monitor #{m_idx} atlas must reclaim removed tray slot pages completely"
        );
    }
}

#[test]
fn tray_app_scenario4_collapsed_auto_peek_multimon_wakeup_click_clear_and_0fps_idle() {
    use shell_win32::{
        RawToolbarSlotSample, TRAY_BLINK_IDLE_CLEAR_MS, TrayIconFrame, TrayScanner,
        TrayToolbarContainer,
    };

    assert_eq!(TRAY_BLINK_IDLE_CLEAR_MS, 2_200);
    let (runtime, pw, s1w, s2w, cleanup_paths) =
        make_test_headless_runtime("auto_peek_multimon");
    let click_log: Arc<Mutex<Vec<(TrayRuntimeKey, String)>>> =
        Arc::new(Mutex::new(Vec::new()));
    let click_log_cb = Arc::clone(&click_log);
    runtime.set_tray_click_notify(Arc::new(move |key, id| {
        click_log_cb.lock().unwrap().push((key, id.to_string()));
    }));

    let mut scanner = TrayScanner::new(32);
    let pinned_icon = make_solid_tray_icon(32, 32, [0, 122, 255, 255]);
    let wx_icon = make_solid_tray_icon(32, 32, [7, 193, 96, 255]);

    let pinned_sample = RawToolbarSlotSample {
        container: TrayToolbarContainer::SysPagerPromoted,
        owner_hwnd: 0x6001,
        uid: 1,
        raw_hicon: 0xD001,
        tooltip: "Clash".into(),
        exe_path: r"C:\Apps\clash.exe".into(),
        hwnd_valid: true,
        is_promoted: true,
        ..Default::default()
    };
    let mk_wx_collapsible = |hicon: isize| RawToolbarSlotSample {
        container: TrayToolbarContainer::OverflowWindow,
        owner_hwnd: 0x6002,
        uid: 2,
        raw_hicon: hicon,
        tooltip: "WeChat".into(),
        exe_path: r"C:\Apps\WeChat.exe".into(),
        hwnd_valid: true,
        is_promoted: false,
        ..Default::default()
    };

    let decode = |s: &RawToolbarSlotSample| match s.raw_hicon {
        0xD001 => TrayIconFrame::Visible(pinned_icon.clone()),
        0xE001 => TrayIconFrame::Visible(wx_icon.clone()),
        0xE002 => TrayIconFrame::IntentionalBlank,
        _ => TrayIconFrame::InvalidOrMissing,
    };

    let mut mb_rt = rune::Runtime::new(
        MenuBarState {
            active_app_name: "Finder".into(),
            clock_text: "10:31".into(),
            tray_expanded: false,
            tray_zones_explicit: true,
            reduce_motion: true,
            ..Default::default()
        },
        shell_ui::menubar_view,
        (1440.0, shell_ui::MENUBAR_HEIGHT_DIP),
        rune::Env::new(true, 1.0),
    );
    mb_rt.poll = Some(shell_ui::menubar_poll);

    // 1. Initial steady poll at t=0 -> wakes all 3 monitors exactly once.
    let r0 = scanner.poll_with_snapshot(
        0,
        &[mk_wx_collapsible(0xE001), pinned_sample.clone()],
        decode,
        |_| None,
    );
    assert!(runtime.dispatch_live_tray_snapshot(r0.entries));
    assert_eq!((pw.load(Ordering::Acquire), s1w.load(Ordering::Acquire), s2w.load(Ordering::Acquire)), (1, 1, 1));

    // 2. Unchanged polls at t=120, 240 -> 0 wakeups across ALL 3 monitors (`0 fps` idle!).
    for now_ms in [120u64, 240] {
        let r_idle = scanner.poll_with_snapshot(
            now_ms,
            &[mk_wx_collapsible(0xE001), pinned_sample.clone()],
            decode,
            |_| None,
        );
        assert_eq!(r_idle.gdi_decode_count, 0, "idle 120ms tick must do 0 GDI decodes");
        assert!(!runtime.dispatch_live_tray_snapshot(r_idle.entries));
        assert_eq!(
            (pw.load(Ordering::Acquire), s1w.load(Ordering::Acquire), s2w.load(Ordering::Acquire)),
            (1, 1, 1),
            "unchanged snapshot at t={now_ms} must emit 0 MenuBar wakeups"
        );
    }

    // 3. 3 switches within 1.0 s (`400ms blank -> 700ms visible -> 1000ms blank`) ->
    //    `is_blinking == true`, wakes all 3 monitors, and auto-peeks in collapsed strip
    //    WITHOUT mutating persistent `is_promoted == false`.
    let mut last_ui_items = Vec::new();
    for &(now_ms, hicon) in &[(400u64, 0xE002_isize), (700, 0xE001), (1_000, 0xE002)] {
        let r = scanner.poll_with_snapshot(
            now_ms,
            &[mk_wx_collapsible(hicon), pinned_sample.clone()],
            decode,
            |_| None,
        );
        assert!(runtime.dispatch_live_tray_snapshot(r.entries));
        let entries = runtime.tray_entries.read().unwrap().clone();
        last_ui_items = runtime.icon_store.build_tray_items(&entries);
    }
    let wakes_after_blink = pw.load(Ordering::Acquire);
    assert_eq!(wakes_after_blink, 4);
    assert_eq!(s1w.load(Ordering::Acquire), wakes_after_blink);
    assert_eq!(s2w.load(Ordering::Acquire), wakes_after_blink);

    let wx_entry = runtime
        .tray_entries
        .read()
        .unwrap()
        .iter()
        .find(|e| e.hwnd == 0x6002)
        .cloned()
        .expect("wechat entry");
    assert!(wx_entry.is_blinking, "3 switches in 1.0 s must activate is_blinking");
    assert!(!wx_entry.is_promoted, "auto-peek must NOT mutate persistent Collapsible zone");

    mb_rt.update(|s, _| s.set_tray_items_explicit(last_ui_items.clone()));
    mb_rt.frame(0.0);
    mb_rt.frame(1.0 / 60.0);
    assert!(mb_rt.state.tray_has_auto_peek(), "collapsed MenuBar must auto-peek blinking icon");
    let wx_key = format!("menubar-tray-item-{}", wx_entry.id);
    assert!(
        mb_rt.presented(&wx_key).is_some(),
        "auto-peeking Collapsible icon must be rendered in collapsed strip"
    );

    // 4. 2.5 s idle (`t = 1000 -> 3500`, > 2200 ms) -> `is_blinking` clears, wakes all 3
    //    monitors once to retract, then subsequent ticks wake 0 monitors (`0 fps` idle).
    let r_clear = scanner.poll_with_snapshot(
        3_500,
        &[mk_wx_collapsible(0xE002), pinned_sample.clone()],
        decode,
        |_| None,
    );
    assert!(runtime.dispatch_live_tray_snapshot(r_clear.entries));
    let wakes_after_clear = pw.load(Ordering::Acquire);
    assert_eq!(wakes_after_clear, wakes_after_blink + 1);
    assert_eq!(s1w.load(Ordering::Acquire), wakes_after_clear);
    assert_eq!(s2w.load(Ordering::Acquire), wakes_after_clear);

    let retracted_items = runtime
        .icon_store
        .build_tray_items(&runtime.tray_entries.read().unwrap());
    assert!(!retracted_items.iter().find(|i| i.id == wx_entry.id).unwrap().is_blinking);
    mb_rt.update(|s, _| s.set_tray_items_explicit(retracted_items));
    mb_rt.frame(1.0 / 60.0);
    assert!(!mb_rt.state.tray_has_auto_peek(), "auto-peek must retract after 2.5 s idle");
    assert!(mb_rt.presented(&wx_key).is_none());

    // Subsequent unchanged polls after retraction emit ZERO wakeups across all 3 monitors.
    for now_ms in [3_620u64, 3_740] {
        let r_quiet = scanner.poll_with_snapshot(
            now_ms,
            &[mk_wx_collapsible(0xE002), pinned_sample.clone()],
            decode,
            |_| None,
        );
        assert!(!runtime.dispatch_live_tray_snapshot(r_quiet.entries));
        assert_eq!(pw.load(Ordering::Acquire), wakes_after_clear);
        assert_eq!(s1w.load(Ordering::Acquire), wakes_after_clear);
        assert_eq!(s2w.load(Ordering::Acquire), wakes_after_clear);
    }

    // 5. Re-trigger blinking and verify lock-free click-to-clear immediately notifies
    //    `TrayTracker` hook, clears `tray_entries.is_blinking`, and wakes all 3 monitors.
    for &(now_ms, hicon) in &[(4_000u64, 0xE001_isize), (4_300, 0xE002), (4_600, 0xE001)] {
        let r = scanner.poll_with_snapshot(
            now_ms,
            &[mk_wx_collapsible(hicon), pinned_sample.clone()],
            decode,
            |_| None,
        );
        let _ = runtime.dispatch_live_tray_snapshot(r.entries);
    }
    assert!(
        runtime
            .tray_entries
            .read()
            .unwrap()
            .iter()
            .find(|e| e.hwnd == 0x6002)
            .unwrap()
            .is_blinking
    );
    let wakes_before_click = pw.load(Ordering::Acquire);
    assert!(runtime.notify_tray_slot_clicked((0x6002, 2), &wx_entry.id));
    assert_eq!(
        *click_log.lock().unwrap(),
        vec![((0x6002, 2), wx_entry.id.clone())]
    );
    assert!(
        !runtime
            .tray_entries
            .read()
            .unwrap()
            .iter()
            .find(|e| e.hwnd == 0x6002)
            .unwrap()
            .is_blinking
    );
    assert_eq!(pw.load(Ordering::Acquire), wakes_before_click + 1);
    assert_eq!(s1w.load(Ordering::Acquire), wakes_before_click + 1);
    assert_eq!(s2w.load(Ordering::Acquire), wakes_before_click + 1);

    for p in cleanup_paths {
        let _ = fs::remove_file(p);
    }
}

#[test]
fn tray_tooltip_only_updates_suppress_menubar_wakeup_for_pixel_icons_but_wake_monograms() {
    let (runtime, pw, s1w, s2w, cleanup_paths) =
        make_test_headless_runtime("tray_tooltip_no_repaint");

    let pixel_icon = make_solid_tray_icon(16, 16, [0, 122, 255, 255]);
    let mk_pixel_entry = |tip: &str| TrayIconEntry {
        id: "hwnd:0x7701:uid:1".to_string(),
        hwnd: 0x7701,
        uid: 1,
        exe_name: r"C:\Apps\Argus.exe".to_string(),
        tooltip: tip.to_string(),
        icon: Some(pixel_icon.clone()),
        is_visible: true,
        is_promoted: true,
        frame_hash: 0x1234_5678_9abc_def0,
        frame_revision: 1,
        ..Default::default()
    };

    // Initial commit wakes all 3 monitors once.
    assert!(runtime.dispatch_live_tray_snapshot(vec![mk_pixel_entry("CPU 10%")]));
    assert_eq!(
        (pw.load(Ordering::Acquire), s1w.load(Ordering::Acquire), s2w.load(Ordering::Acquire)),
        (1, 1, 1)
    );

    // Tooltip-only update on a pixel-bearing icon updates `tray_entries` with 0 MenuBar wakeups.
    assert!(!runtime.dispatch_live_tray_snapshot(vec![mk_pixel_entry("CPU 11%")]));
    assert_eq!(
        (pw.load(Ordering::Acquire), s1w.load(Ordering::Acquire), s2w.load(Ordering::Acquire)),
        (1, 1, 1)
    );
    assert_eq!(runtime.tray_entries.read().unwrap()[0].tooltip, "CPU 11%");

    // Monogram fallback icon (`icon: None`) still wakes MenuBars when tooltip changes.
    let mk_mono_entry = |tip: &str| TrayIconEntry {
        id: "hwnd:0x7702:uid:2".to_string(),
        hwnd: 0x7702,
        uid: 2,
        exe_name: String::new(),
        tooltip: tip.to_string(),
        icon: None,
        is_visible: true,
        is_promoted: true,
        frame_hash: 0,
        frame_revision: 1,
        ..Default::default()
    };
    assert!(runtime.dispatch_live_tray_snapshot(vec![mk_pixel_entry("CPU 11%"), mk_mono_entry("Alpha")]));
    assert_eq!(
        (pw.load(Ordering::Acquire), s1w.load(Ordering::Acquire), s2w.load(Ordering::Acquire)),
        (2, 2, 2)
    );
    assert!(runtime.dispatch_live_tray_snapshot(vec![mk_pixel_entry("CPU 12%"), mk_mono_entry("Beta")]));
    assert_eq!(
        (pw.load(Ordering::Acquire), s1w.load(Ordering::Acquire), s2w.load(Ordering::Acquire)),
        (3, 3, 3)
    );

    for p in cleanup_paths {
        let _ = fs::remove_file(p);
    }
}


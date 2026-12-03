//! End-to-end Rune runtime, `TrayPixelCache`, and `ImageAtlas` tests for:
//! 1. Blank-frame fixed-width layout (`Visible -> Blank -> Visible`, `0.0 px` jitter, skips both
//!    image primitive and monogram fallback).
//! 2. Bounded in-place `TrayPixelCache` + Rune `ImageAtlas` reuse across `2,000` consecutive
//!    `frame_revision` updates (constant active entries `<= active_slots`, zero VRAM/atlas leak,
//!    immediate eviction on slot removal).
//! 3. Collapsed `[ ‹ ]` Auto-Peek for blinking `Collapsible` icons (projects between `[ ‹ ]` and
//!    `│` without mutating persistent zone, `0.0 px` drift on `Pinned`, clickable with accurate
//!    rect/anchor & click-to-clear, smooth retraction on `is_blinking = false`, `Reduce Motion`
//!    instant snap, and `0 fps` idle once settled).

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use rune::render::Kind;
use rune::{Env, Runtime};
use shell_ui::{
    BLANK_FRAME_HASH, MENUBAR_HEIGHT_DIP, MENUBAR_TRAY_ITEM_H_DIP, MENUBAR_TRAY_ITEM_W_DIP,
    MenuBarCallbacks, MenuBarState, TrayClickEvent, TrayIconViewItem, TrayPixelCache,
    TraySlotCacheKey, menubar_poll, menubar_view,
};

fn solid_rgba(w: u32, h: u32, rgba: [u8; 4]) -> Vec<u8> {
    let mut buf = Vec::with_capacity((w as usize) * (h as usize) * 4);
    for _ in 0..(w as usize * h as usize) {
        buf.extend_from_slice(&rgba);
    }
    buf
}

fn rect_contains_center(outer_dip: [f32; 4], inst_px: [f32; 4], scale: f32) -> bool {
    let cx = (inst_px[0] + inst_px[2] * 0.5) / scale;
    let cy = (inst_px[1] + inst_px[3] * 0.5) / scale;
    cx >= outer_dip[0] - 0.5
        && cx <= outer_dip[0] + outer_dip[2] + 0.5
        && cy >= outer_dip[1] - 0.5
        && cy <= outer_dip[1] + outer_dip[3] + 0.5
}

fn image_instances_inside(rt: &Runtime<MenuBarState>, slot_dip: [f32; 4], scale: f32) -> Vec<[f32; 4]> {
    let image_kind = Kind::Image as u8 as f32;
    rt.instances
        .iter()
        .filter(|inst| (inst.params[1] - image_kind).abs() < 0.5)
        .filter(|inst| rect_contains_center(slot_dip, inst.rect, scale))
        .map(|inst| inst.uv)
        .collect()
}

fn glyph_instances_inside(rt: &Runtime<MenuBarState>, slot_dip: [f32; 4], scale: f32) -> usize {
    let glyph_kind = Kind::Glyph as u8 as f32;
    rt.instances
        .iter()
        .filter(|inst| (inst.params[1] - glyph_kind).abs() < 0.5)
        .filter(|inst| rect_contains_center(slot_dip, inst.rect, scale))
        .count()
}

fn visible_fill_rects_inside(rt: &Runtime<MenuBarState>, slot_dip: [f32; 4], scale: f32) -> usize {
    let rect_kind = Kind::Rect as u8 as f32;
    rt.instances
        .iter()
        .filter(|inst| (inst.params[1] - rect_kind).abs() < 0.5)
        .filter(|inst| inst.fill[3] > 0.01)
        .filter(|inst| rect_contains_center(slot_dip, inst.rect, scale))
        .count()
}

#[test]
fn tray_blank_frame_skips_image_and_monogram_with_zero_layout_jitter() {
    let scale = 1.5_f32;
    let clicks = Arc::new(Mutex::new(Vec::<(String, TrayClickEvent)>::new()));
    let clicks_cb = Arc::clone(&clicks);

    let left_pin = TrayIconViewItem::with_straight_rgba(
        "clash",
        "Clash Verge",
        16,
        16,
        solid_rgba(16, 16, [40, 140, 255, 255]),
    )
    .with_promoted(true)
    .with_runtime_id((0x1001, 1))
    .with_frame_state(1, 0xAAAA_0001, false, false);

    let wechat = TrayIconViewItem::with_straight_rgba(
        "wechat",
        "WeChat",
        16,
        16,
        solid_rgba(16, 16, [7, 193, 96, 255]),
    )
    .with_promoted(true)
    .with_runtime_id((0x2002, 2))
    .with_frame_state(1, 0xBBBB_0001, false, false);

    let right_pin = TrayIconViewItem::with_straight_rgba(
        "security",
        "Security",
        16,
        16,
        solid_rgba(16, 16, [255, 190, 40, 255]),
    )
    .with_promoted(true)
    .with_runtime_id((0x3003, 3))
    .with_frame_state(1, 0xCCCC_0001, false, false);

    let mut state = MenuBarState {
        active_app_name: "Finder".to_string(),
        clock_text: "Thu Nov 26  10:31".to_string(),
        callbacks: MenuBarCallbacks {
            on_tray_click: Some(Arc::new(move |id, ev| {
                clicks_cb.lock().unwrap().push((id.to_string(), ev));
            })),
            ..Default::default()
        },
        ..Default::default()
    };
    state.set_tray_items_explicit(vec![left_pin, wechat, right_pin]);

    let mut rt = Runtime::new(
        state,
        menubar_view,
        (1440.0, MENUBAR_HEIGHT_DIP),
        Env::new(true, scale),
    );
    rt.poll = Some(menubar_poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);

    // 1. Visible frame baseline: exact fixed slot size, 1 image instance inside WeChat slot.
    let strip_v1 = rt.presented("menubar-tray-strip").expect("strip v1").0;
    let left_v1 = rt.presented("menubar-tray-item-clash").expect("clash v1").0;
    let wechat_v1 = rt.presented("menubar-tray-item-wechat").expect("wechat v1").0;
    let right_v1 = rt
        .presented("menubar-tray-item-security")
        .expect("security v1")
        .0;

    assert!((wechat_v1[2] - MENUBAR_TRAY_ITEM_W_DIP).abs() < 1e-5);
    assert!((wechat_v1[3] - MENUBAR_TRAY_ITEM_H_DIP).abs() < 1e-5);
    assert_eq!(
        image_instances_inside(&rt, wechat_v1, scale).len(),
        1,
        "visible WeChat tray slot must submit exactly 1 Kind::Image instance"
    );
    assert_eq!(glyph_instances_inside(&rt, wechat_v1, scale), 0);

    // 2. Toggle WeChat -> Intentional Blank blink-off frame (`BLANK_FRAME_HASH = 0`, `is_blank_frame = true`).
    rt.update(|s, _| {
        let mut next = s.tray_items.clone();
        next[1].set_blank_frame(2);
        next[1].is_blinking = true;
        assert_eq!(next[1].frame_hash, BLANK_FRAME_HASH);
        assert!(next[1].is_effectively_blank());
        s.set_tray_items_explicit(next);
    });
    rt.frame(1.0 / 60.0);

    let strip_blank = rt.presented("menubar-tray-strip").expect("strip blank").0;
    let left_blank = rt
        .presented("menubar-tray-item-clash")
        .expect("clash blank")
        .0;
    let wechat_blank = rt
        .presented("menubar-tray-item-wechat")
        .expect("wechat blank")
        .0;
    let right_blank = rt
        .presented("menubar-tray-item-security")
        .expect("security blank")
        .0;

    assert_eq!(strip_blank, strip_v1, "strip total width must have 0.0 px jitter on blank frame");
    assert_eq!(left_blank, left_v1, "left neighbor must have 0.0 px jitter on blank frame");
    assert_eq!(wechat_blank, wechat_v1, "WeChat blank slot must keep exact fixed box & position");
    assert_eq!(right_blank, right_v1, "right neighbor must have 0.0 px jitter on blank frame");

    assert!(
        image_instances_inside(&rt, wechat_blank, scale).is_empty(),
        "blank frame MUST skip submitting Kind::Image primitive"
    );
    assert_eq!(
        glyph_instances_inside(&rt, wechat_blank, scale),
        0,
        "blank frame MUST NOT fall back to monogram text"
    );
    assert_eq!(
        visible_fill_rects_inside(&rt, wechat_blank, scale),
        0,
        "blank frame MUST NOT render a monogram pill or white squircle plate"
    );
    assert_eq!(
        image_instances_inside(&rt, left_blank, scale).len(),
        1,
        "adjacent visible icons must continue rendering normally"
    );
    assert_eq!(image_instances_inside(&rt, right_blank, scale).len(), 1);

    // 3. Toggle WeChat -> Visible frame again (`rev = 3`): image returns with 0.0 px layout jitter.
    rt.update(|s, _| {
        let mut next = s.tray_items.clone();
        next[1].set_visible_rgba_frame(
            3,
            0xBBBB_0003,
            16,
            16,
            solid_rgba(16, 16, [255, 64, 64, 255]),
        );
        s.set_tray_items_explicit(next);
    });
    rt.frame(1.0 / 60.0);

    let strip_v2 = rt.presented("menubar-tray-strip").expect("strip v2").0;
    let left_v2 = rt.presented("menubar-tray-item-clash").expect("clash v2").0;
    let wechat_v2 = rt.presented("menubar-tray-item-wechat").expect("wechat v2").0;
    let right_v2 = rt
        .presented("menubar-tray-item-security")
        .expect("security v2")
        .0;

    assert_eq!(strip_v2, strip_v1);
    assert_eq!(left_v2, left_v1);
    assert_eq!(wechat_v2, wechat_v1);
    assert_eq!(right_v2, right_v1);
    assert_eq!(image_instances_inside(&rt, wechat_v2, scale).len(), 1);

    // 4. Toggle back to Blank frame and verify the blank slot remains hit-testable & clickable.
    rt.update(|s, _| {
        let mut next = s.tray_items.clone();
        next[1].set_blank_frame(4);
        s.set_tray_items_explicit(next);
    });
    rt.frame(1.0 / 60.0);
    let (wx, wy) = rt.find("menubar-tray-item-wechat").expect("find blank wechat");
    rt.pointer_down(wx, wy);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(wx, wy);
    rt.frame(1.0 / 60.0);
    assert_eq!(
        *clicks.lock().unwrap(),
        vec![("wechat".to_string(), TrayClickEvent::LeftClick)]
    );
}

#[test]
fn tray_pixel_cache_2000_revisions_constant_entries_and_zero_atlas_leak() {
    let scale = 1.5_f32;
    let mut cache = TrayPixelCache::new();
    let wechat_runtime = (0x4444_isize, 7_u32);
    let qq_runtime = (0x5555_isize, 9_u32);
    let wechat_key = TraySlotCacheKey::from_runtime_or_id(wechat_runtime, "wechat");
    let qq_key = TraySlotCacheKey::from_runtime_or_id(qq_runtime, "qq");

    let (qq_px, qq_has) = cache.sync_slot(
        qq_key.clone(),
        1,
        0x1010_0001,
        false,
        Some((16, 16, solid_rgba(16, 16, [30, 144, 255, 255]))),
    );
    assert!(qq_has);

    let (wx_px_init, wx_has_init) = cache.sync_slot(
        wechat_key.clone(),
        1,
        0x2020_0001,
        false,
        Some((16, 16, solid_rgba(16, 16, [1, 200, 100, 255]))),
    );
    assert!(wx_has_init);
    let initial_pixels_id = wx_px_init.signature().0;

    let make_item = |id: &str,
                     tip: &str,
                     runtime_id: (isize, u32),
                     px: rune::Pixels,
                     has_icon: bool,
                     rev: u64,
                     hash: u64,
                     blank: bool| {
        let mut item = TrayIconViewItem::new(id, tip)
            .with_promoted(true)
            .with_runtime_id(runtime_id)
            .with_frame_state(rev, hash, blank, rev > 1);
        item.icon = px;
        item.has_icon = has_icon;
        item
    };

    let mut state = MenuBarState {
        active_app_name: "Finder".to_string(),
        clock_text: "Thu Nov 26  10:31".to_string(),
        ..Default::default()
    };
    state.set_tray_items_explicit(vec![
        make_item("qq", "QQ", qq_runtime, qq_px.clone(), true, 1, 0x1010_0001, false),
        make_item(
            "wechat",
            "WeChat",
            wechat_runtime,
            wx_px_init.clone(),
            true,
            1,
            0x2020_0001,
            false,
        ),
    ]);

    let mut rt = Runtime::new(
        state,
        menubar_view,
        (1440.0, MENUBAR_HEIGHT_DIP),
        Env::new(true, scale),
    );
    rt.poll = Some(menubar_poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);

    let wechat_rect = rt.presented("menubar-tray-item-wechat").expect("wechat").0;
    let initial_uvs = image_instances_inside(&rt, wechat_rect, scale);
    assert_eq!(initial_uvs.len(), 1);
    let baseline_uv = initial_uvs[0];
    let baseline_pages = rt.images.pages.len();
    assert_eq!(baseline_pages, 1, "two 16px tray icons must fit in 1 atlas page");
    let baseline_page_bytes = rt.images.pages[0].pixel_bytes();

    let mut last_visible_rgb = [1u8, 200, 100];
    let active_both: HashSet<TraySlotCacheKey> =
        [wechat_key.clone(), qq_key.clone()].into_iter().collect();

    // Simulate 2,000 consecutive frame_revision updates (mixing distinct visible frames and
    // periodic blank blink-off frames).
    for rev in 2..=2_000_u64 {
        let is_blank = rev % 5 == 0;
        let frame_hash = if is_blank {
            BLANK_FRAME_HASH
        } else {
            0x9E37_79B9_7F4A_7C15_u64.wrapping_mul(rev) | 1
        };
        let rgba_opt = if is_blank {
            None
        } else {
            let rgb = [
                ((rev * 37) % 251 + 1) as u8,
                ((rev * 73) % 251 + 1) as u8,
                ((rev * 113) % 251 + 1) as u8,
            ];
            last_visible_rgb = rgb;
            Some((16, 16, solid_rgba(16, 16, [rgb[0], rgb[1], rgb[2], 255])))
        };

        let (wx_px, wx_has) =
            cache.sync_slot(wechat_key.clone(), rev, frame_hash, is_blank, rgba_opt);
        cache.retain_active(&active_both);

        // Cache size strictly bounded by active_slots (2), same Pixels ID reused in-place!
        assert_eq!(
            cache.len(),
            2,
            "cache entry count leaked at rev={rev}: {}",
            cache.len()
        );
        assert_eq!(cache.slot_revision(&wechat_key), Some(rev));
        assert_eq!(
            wx_px.signature().0,
            initial_pixels_id,
            "must reuse the same Pixels handle in-place at rev={rev}"
        );

        // Unchanged poll on QQ must be a 0-upload fast path.
        let uploads_before_qq = cache.upload_count();
        let (qq_px_again, _) = cache.sync_slot_lazy(qq_key.clone(), 1, 0x1010_0001, false, || {
            panic!("unchanged slot must NOT allocate or re-upload RGBA");
        });
        assert_eq!(cache.upload_count(), uploads_before_qq);

        // Sample periodic frames + final visible frame (`rev = 1999`, `rev = 2000` blank -> add 2001 visible check)
        // through the live Rune Runtime + ImageAtlas to verify zero atlas page/slot leak.
        if rev % 25 == 0 || rev >= 1_998 {
            rt.update(|s, _| {
                s.set_tray_items_explicit(vec![
                    make_item("qq", "QQ", qq_runtime, qq_px_again.clone(), true, 1, 0x1010_0001, false),
                    make_item(
                        "wechat",
                        "WeChat",
                        wechat_runtime,
                        wx_px.clone(),
                        wx_has,
                        rev,
                        frame_hash,
                        is_blank,
                    ),
                ]);
            });
            rt.frame(1.0 / 60.0);
            assert_eq!(
                rt.images.pages.len(),
                baseline_pages,
                "Rune ImageAtlas page count grew at rev={rev}"
            );
            assert_eq!(
                rt.images.pages[0].pixel_bytes(),
                baseline_page_bytes,
                "Rune ImageAtlas page byte footprint grew at rev={rev}"
            );
            if !is_blank {
                let uvs = image_instances_inside(&rt, wechat_rect, scale);
                assert_eq!(uvs.len(), 1);
                assert_eq!(
                    uvs[0], baseline_uv,
                    "Rune ImageAtlas must overwrite the exact same atlas rect in-place at rev={rev}"
                );
            }
        }
    }

    // Verify latest visible revision pixels were actually overwritten into the reused Pixels handle.
    let final_rgb = [222u8, 44, 188];
    let (wx_final_px, wx_final_has) = cache.sync_slot(
        wechat_key.clone(),
        2_001,
        0xDEAD_BEEF_2001,
        false,
        Some((16, 16, solid_rgba(16, 16, [final_rgb[0], final_rgb[1], final_rgb[2], 255]))),
    );
    assert!(wx_final_has);
    assert_eq!(cache.len(), 2);
    assert_eq!(cache.slot_revision(&wechat_key), Some(2_001));
    assert_eq!(wx_final_px.signature().0, initial_pixels_id);
    assert_ne!(last_visible_rgb, [0, 0, 0]);
    let (rw, rh, readback) = wx_final_px.to_rgba().expect("readback rgba");
    assert_eq!((rw, rh), (16, 16));
    assert_eq!(&readback[0..4], &[final_rgb[0], final_rgb[1], final_rgb[2], 255]);

    // Verify immediate eviction when WeChat exits (after 1200ms Ghost Hold expiry):
    let active_only_qq: HashSet<TraySlotCacheKey> = [qq_key.clone()].into_iter().collect();
    cache.retain_active(&active_only_qq);
    assert_eq!(cache.len(), 1);
    assert_eq!(cache.slot_revision(&wechat_key), None);
    drop(wx_px_init);
    drop(wx_final_px);

    rt.update(|s, _| {
        s.set_tray_items_explicit(vec![make_item(
            "qq",
            "QQ",
            qq_runtime,
            qq_px.clone(),
            true,
            1,
            0x1010_0001,
            false,
        )]);
    });
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);

    // Evict last slot too -> cache empties and ImageAtlas frees all pages on rest().
    cache.retain_active(&HashSet::new());
    assert!(cache.is_empty());
    drop(qq_px);
    rt.update(|s, _| s.set_tray_items_explicit(Vec::new()));
    rt.frame(1.0 / 60.0);
    rt.images.rest();
    assert_eq!(
        rt.images.pages.iter().filter(|p| p.is_active()).count(),
        0,
        "all ImageAtlas pages must become inactive once all tray slots are evicted"
    );
}

#[test]
fn tray_collapsed_auto_peek_projects_blinking_collapsible_without_mutating_zone_and_retracts() {
    let scale = 1.5_f32;
    let clicks = Arc::new(Mutex::new(Vec::<(String, TrayClickEvent)>::new()));
    let clicks_cb = Arc::clone(&clicks);
    let rect_events = Arc::new(Mutex::new(Vec::<(Option<String>, [f32; 4])>::new()));
    let rects_cb = Arc::clone(&rect_events);

    let make_items = |wechat_blinking: bool, wechat_rev: u64, wechat_blank: bool| {
        let mut steam = TrayIconViewItem::with_straight_rgba(
            "steam",
            "Steam",
            16,
            16,
            solid_rgba(16, 16, [40, 80, 140, 255]),
        )
        .with_promoted(false)
        .with_runtime_id((0x101, 1))
        .with_frame_state(1, 0x1111, false, false);
        let mut wechat = TrayIconViewItem::with_straight_rgba(
            "wechat",
            "WeChat",
            16,
            16,
            solid_rgba(16, 16, [7, 193, 96, 255]),
        )
        .with_promoted(false)
        .with_runtime_id((0x102, 2))
        .with_frame_state(
            wechat_rev,
            if wechat_blank { BLANK_FRAME_HASH } else { 0x2222 + wechat_rev },
            wechat_blank,
            wechat_blinking,
        );
        let mut qq = TrayIconViewItem::with_straight_rgba(
            "qq",
            "QQ",
            16,
            16,
            solid_rgba(16, 16, [25, 150, 250, 255]),
        )
        .with_promoted(false)
        .with_runtime_id((0x103, 3))
        .with_frame_state(1, 0x3333, false, false);
        let mut clash = TrayIconViewItem::with_straight_rgba(
            "clash",
            "Clash Verge",
            16,
            16,
            solid_rgba(16, 16, [120, 90, 255, 255]),
        )
        .with_promoted(true)
        .with_runtime_id((0x201, 1))
        .with_frame_state(1, 0x4444, false, false);
        let mut security = TrayIconViewItem::with_straight_rgba(
            "security",
            "Security",
            16,
            16,
            solid_rgba(16, 16, [255, 190, 40, 255]),
        )
        .with_promoted(true)
        .with_runtime_id((0x202, 2))
        .with_frame_state(1, 0x5555, false, false);
        // Keep compiler happy if flags change
        steam.is_promoted = false;
        wechat.is_promoted = false;
        qq.is_promoted = false;
        clash.is_promoted = true;
        security.is_promoted = true;
        vec![steam, wechat, qq, clash, security]
    };

    let mut state = MenuBarState {
        active_app_name: "Finder".to_string(),
        clock_text: "Thu Nov 26  10:31".to_string(),
        tray_expanded: false,
        reduce_motion: false,
        callbacks: MenuBarCallbacks {
            on_tray_click: Some(Arc::new(move |id, ev| {
                clicks_cb.lock().unwrap().push((id.to_string(), ev));
            })),
            on_tray_rect: Some(Arc::new(move |id, rect| {
                rects_cb
                    .lock()
                    .unwrap()
                    .push((id.map(str::to_string), rect));
            })),
            ..Default::default()
        },
        ..Default::default()
    };
    state.set_tray_items_explicit(make_items(false, 1, false));

    let mut rt = Runtime::new(
        state,
        menubar_view,
        (1440.0, MENUBAR_HEIGHT_DIP),
        Env::new(true, scale),
    );
    rt.poll = Some(menubar_poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);

    // 1. Baseline collapsed: none of steam/wechat/qq or divider are visible; record pinned X.
    assert!(!rt.state.tray_expanded);
    assert!(rt.presented("menubar-tray-divider").is_none());
    assert!(rt.presented("menubar-tray-item-steam").is_none());
    assert!(rt.presented("menubar-tray-item-wechat").is_none());
    assert!(rt.presented("menubar-tray-item-qq").is_none());
    let base_clash = rt.presented("menubar-tray-item-clash").expect("clash").0;
    let base_sec = rt
        .presented("menubar-tray-item-security")
        .expect("security")
        .0;

    // 2. Simulate 3 frame switches in 1.0s on Collapsible `wechat` -> `is_blinking == true`.
    for (step, (rev, blank, blinking)) in [
        (2_u64, true, false),
        (3_u64, false, true),
        (4_u64, true, true),
    ]
    .into_iter()
    .enumerate()
    {
        rt.update(|s, _| {
            s.set_tray_items_explicit(make_items(blinking, rev, blank));
        });
        for _ in 0..18 {
            rt.frame(1.0 / 60.0);
            // Pinned icons MUST remain strictly stationary (0.0 px drift) on EVERY single frame!
            let cur_clash = rt.presented("menubar-tray-item-clash").expect("clash").0;
            let cur_sec = rt
                .presented("menubar-tray-item-security")
                .expect("security")
                .0;
            assert!(
                (cur_clash[0] - base_clash[0]).abs() < 1e-4,
                "step {step}: pinned clash drifted {} -> {}",
                base_clash[0],
                cur_clash[0]
            );
            assert!(
                (cur_sec[0] - base_sec[0]).abs() < 1e-4,
                "step {step}: pinned security drifted {} -> {}",
                base_sec[0],
                cur_sec[0]
            );
        }
    }

    // Settle peek on a visible frame (`rev = 5, blank = false, blinking = true`).
    rt.update(|s, _| {
        s.set_tray_items_explicit(make_items(true, 5, false));
    });
    for _ in 0..24 {
        rt.frame(1.0 / 60.0);
    }

    assert!(!rt.state.tray_expanded, "auto-peek must NOT flip tray_expanded");
    assert!(!rt.state.tray_peek_animating(), "auto-peek spring must settle");
    assert_eq!(rt.state.tray_peek_progress(), 1.0);
    assert!(
        !rt.frame(1.0 / 60.0),
        "settled auto-peek must return to 0 idle wakeups (0 fps)"
    );

    // Verify persistent zone ownership was NEVER mutated!
    let (coll_part, pin_part) = rt.state.partitioned_tray_items(rt.state.tray_capacity());
    let coll_ids: Vec<&str> = coll_part.iter().map(|i| i.id.as_str()).collect();
    let pin_ids: Vec<&str> = pin_part.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(coll_ids, vec!["steam", "wechat", "qq"]);
    assert_eq!(pin_ids, vec!["clash", "security"]);
    assert!(
        !rt.state
            .tray_items
            .iter()
            .find(|i| i.id == "wechat")
            .unwrap()
            .is_promoted,
        "auto-peeking icon must retain persistent TrayZone::Collapsible (`is_promoted == false`)"
    );

    // Verify visual order: `[ ‹ ] [ wechat ] │ [ clash, security ]`, non-blinking steam/qq stay hidden!
    let chev = rt.presented("menubar-tray-chevron").expect("chevron").0;
    let wechat = rt
        .presented("menubar-tray-item-wechat")
        .expect("blinking collapsible wechat must auto-peek")
        .0;
    let div = rt
        .presented("menubar-tray-divider")
        .expect("divider must separate auto-peeking icons from pinned icons")
        .0;
    assert!(chev[0] + chev[2] <= wechat[0] + 0.5);
    assert!(wechat[0] + wechat[2] < div[0]);
    assert!(div[0] + div[2] < base_clash[0]);
    assert!(rt.presented("menubar-tray-item-steam").is_none());
    assert!(rt.presented("menubar-tray-item-qq").is_none());
    assert!(rt.presented("menubar-tray-empty-collapsible").is_none());
    assert!(rt.presented("menubar-tray-empty-pinned").is_none());

    // Anchor rect recorded in MenuBarState must match the exact rendered auto-peek position.
    let recorded_wechat = rt
        .state
        .tray_rects
        .get("wechat")
        .copied()
        .expect("auto-peeking icon must retain live tray_rect");
    assert!(
        (recorded_wechat[0] - wechat[0]).abs() <= 0.5,
        "recorded_wechat={recorded_wechat:?} != presented wechat={wechat:?}"
    );
    assert!(
        (recorded_wechat[2] - MENUBAR_TRAY_ITEM_W_DIP).abs() < 0.25,
        "recorded_wechat={recorded_wechat:?}"
    );

    // 3. Simulate 2.5s idle -> `is_blinking` returns to `false` -> smoothly retracts back behind `[ ‹ ]`.
    rect_events.lock().unwrap().clear();
    rt.update(|s, _| {
        s.set_tray_items_explicit(make_items(false, 5, false));
    });
    assert!(
        rt.state.tray_peek_animating(),
        "retraction must animate smoothly via SPRING_TRAY_EXPAND when reduce_motion is false"
    );
    let mut saw_intermediate = false;
    for _ in 0..36 {
        rt.frame(1.0 / 60.0);
        let p = rt.state.tray_peek_progress();
        if p > 0.05 && p < 0.95 {
            saw_intermediate = true;
        }
        let cur_clash = rt.presented("menubar-tray-item-clash").expect("clash").0;
        assert!(
            (cur_clash[0] - base_clash[0]).abs() < 1e-4,
            "pinned icon drifted during auto-peek retraction"
        );
    }
    assert!(saw_intermediate, "expected smooth intermediate retraction frames");
    assert!(!rt.state.tray_peek_animating());
    assert_eq!(rt.state.tray_peek_progress(), 0.0);
    assert!(rt.presented("menubar-tray-item-wechat").is_none());
    assert!(rt.presented("menubar-tray-divider").is_none());
    assert!(!rt.state.tray_rects.contains_key("wechat"));
    assert!(
        rect_events
            .lock()
            .unwrap()
            .iter()
            .any(|(id, r)| id.as_deref() == Some("wechat") && *r == [0.0; 4]),
        "retracting auto-peek must clear stale tray rect via on_tray_rect"
    );
    assert!(
        !rt.frame(1.0 / 60.0),
        "after retraction settles, MenuBar must return to 0 idle wakeups"
    );

    // 4. Clicking an auto-peeking icon fires LeftClick, clears `is_blinking`, and retracts cleanly!
    rt.update(|s, _| s.set_tray_items_explicit(make_items(true, 6, false)));
    for _ in 0..36 {
        rt.frame(1.0 / 60.0);
    }
    let (wx, wy) = rt.find("menubar-tray-item-wechat").expect("find peeking wechat");
    rt.pointer_down(wx, wy);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(wx, wy);
    for _ in 0..36 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(
        *clicks.lock().unwrap(),
        vec![("wechat".to_string(), TrayClickEvent::LeftClick)]
    );
    assert!(
        !rt.state
            .tray_items
            .iter()
            .find(|i| i.id == "wechat")
            .unwrap()
            .is_blinking,
        "clicking an auto-peeking icon must clear local is_blinking"
    );
    assert!(rt.presented("menubar-tray-item-wechat").is_none());

    // 5. Right-clicking an auto-peeking icon fires RightClick, clears `is_blinking`, and retracts!
    clicks.lock().unwrap().clear();
    rt.update(|s, _| s.set_tray_items_explicit(make_items(true, 7, false)));
    for _ in 0..36 {
        rt.frame(1.0 / 60.0);
    }
    let (wx2, wy2) = rt
        .find("menubar-tray-item-wechat")
        .expect("find peeking wechat for right-click");
    rt.secondary_down(wx2, wy2);
    rt.frame(1.0 / 60.0);
    rt.secondary_up(wx2, wy2);
    for _ in 0..36 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(
        *clicks.lock().unwrap(),
        vec![("wechat".to_string(), TrayClickEvent::RightClick)]
    );
    assert!(rt.presented("menubar-tray-item-wechat").is_none());

    // 6. Reduce Motion snaps auto-peek reveal and retraction immediately (0 spring frames).
    rt.update(|s, _| {
        s.reduce_motion = true;
        s.set_tray_items_explicit(make_items(true, 8, false));
    });
    assert!(!rt.state.tray_peek_animating());
    assert_eq!(rt.state.tray_peek_progress(), 1.0);
    rt.frame(1.0 / 60.0);
    assert!(rt.presented("menubar-tray-item-wechat").is_some());

    rt.update(|s, _| {
        s.set_tray_items_explicit(make_items(false, 8, false));
    });
    assert!(!rt.state.tray_peek_animating());
    assert_eq!(rt.state.tray_peek_progress(), 0.0);
    rt.frame(1.0 / 60.0);
    assert!(rt.presented("menubar-tray-item-wechat").is_none());
}

#![allow(unused_imports)]
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use rune::{Env, Key, KeyEvent, Runtime};

use std::sync::Arc;

use rune::{Color, Cx, TextEdit, el, icon};

use crate::i18n::UiLocale;

use super::super::icons::DND_MOON_ICON;
use super::super::*;

#[test]
fn dock_context_menu_click_and_mid_flash_dismiss_still_dispatch_hide_close_and_quit() {
    use std::sync::Mutex;

    let dispatched = Arc::new(Mutex::new(Vec::<String>::new()));
    let dispatched_cb = Arc::clone(&dispatched);

    let app_id = r"c:\program files\clash verge\clash-verge.exe";
    let make_menu = |id: &str| PopoverContent::Menu {
        title: Some("Clash Verge".to_string()),
        items: vec![
            PopoverMenuItem::action(format!("dock:hide:{id}"), "隐藏")
                .enabled(true)
                .alt(format!("dock:hide_others:{id}"), "隐藏其他"),
            PopoverMenuItem::action(format!("dock:close_all:{id}"), "关闭全部窗口")
                .enabled(true),
            PopoverMenuItem::action(format!("dock:quit:{id}"), "退出")
                .enabled(true)
                .alt(format!("dock:force_quit:{id}"), "强制退出")
                .alt_destructive(true),
        ],
    };

    let mut st = PopoverState::new(
        make_menu(app_id),
        PopoverCallbacks {
            on_menu_action: Some(Arc::new(move |id| {
                dispatched_cb.lock().unwrap().push(id.to_string());
            })),
            ..Default::default()
        },
    );
    st.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
    st.snap_open_settled();

    let win_sz = st.window_size_dip();
    let mut rt = rune::Runtime::new(st, popover_view, win_sz, rune::Env::new(true, 1.0));
    rt.frame(0.0);

    // 1. Click `dock:hide:...` and advance the real `popover_poll` through the 190ms confirm flash.
    let hide_key = format!("popover-item-dock:hide:{app_id}");
    let (hx, hy) = rt.find(&hide_key).expect("hide menu item rect");
    rt.pointer_move(hx, hy);
    rt.pointer_down(hx, hy);
    rt.pointer_up(hx, hy);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.active_confirm_flash().is_some());
    for step in 1..=25 {
        let t = 0.01 + step as f64 * 0.015;
        rt.update_if(|st, tx| popover_poll(st, t, tx));
        rt.frame(0.015);
    }
    assert_eq!(
        *dispatched.lock().unwrap(),
        vec![format!("dock:hide:{app_id}")]
    );

    // 2. Re-open menu via `rt.update`, click `dock:close_all:...`, then simulate an outside
    //    click mid-flash via `flush_confirm_flash_action()` — the action MUST still execute.
    rt.update(|st, _| {
        st.open(make_menu(app_id));
        st.snap_open_settled();
    });
    rt.frame(1.0 / 60.0);
    let close_key = format!("popover-item-dock:close_all:{app_id}");
    let (cx, cy) = rt.find(&close_key).expect("close_all menu item rect");
    rt.pointer_move(cx, cy);
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.active_confirm_flash().is_some());
    assert!(rt.state.flush_confirm_flash_action());
    assert!(rt.state.active_confirm_flash().is_none());
    assert_eq!(
        *dispatched.lock().unwrap(),
        vec![
            format!("dock:hide:{app_id}"),
            format!("dock:close_all:{app_id}"),
        ]
    );

    // 3. Action IDs containing `/` are key-sanitized for Rune path safety while preserving the
    //    exact original `action_id` payload passed to `on_menu_action`.
    let slash_id = "vendor/clash";
    rt.update(|st, _| {
        st.open(make_menu(slash_id));
        st.snap_open_settled();
    });
    rt.frame(1.0 / 60.0);
    let (qx, qy) = rt
        .find("popover-item-dock:quit:vendor_clash")
        .expect("sanitized quit item rect");
    rt.pointer_move(qx, qy);
    rt.pointer_down(qx, qy);
    rt.pointer_up(qx, qy);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.flush_confirm_flash_action());
    assert_eq!(
        dispatched.lock().unwrap().last().map(String::as_str),
        Some("dock:quit:vendor/clash")
    );
}

#[test]
fn popover_macos27_menu_radii_hover_key_and_cc_stadium_magnify_lens_thumbs() {
    // 1. Menu concentric 12/8 radii, 11pt separator slot, keycap shortcut grid, & live Hover+Key.
    let menu = PopoverContent::Menu {
        title: Some("Edit".to_string()),
        items: vec![
            PopoverMenuItem::Header("Clipboard".to_string()),
            PopoverMenuItem::action("copy", "Copy").shortcut("⌘C").checked(true),
            PopoverMenuItem::action("paste", "Paste and Match Style").shortcut("⇧⌘V"),
            PopoverMenuItem::Separator,
            PopoverMenuItem::action("close", "Close Window").shortcut("Alt+F4"),
        ],
    };
    assert_eq!(popover_corner_radius_dip(&menu), 12.0);
    assert_eq!(POPOVER_MENU_ROW_RADIUS_DIP, 8.0);
    assert_eq!(POPOVER_MENU_SEPARATOR_SLOT_HEIGHT_DIP, 11.0);

    let mut st = PopoverState::new(menu.clone(), PopoverCallbacks::default());
    st.open(menu);
    st.snap_open_settled();
    let sz = st.window_size_dip();
    let mut rt = rune::Runtime::new(st, popover_view, sz, rune::Env::new(true, 1.5));
    rt.frame(0.0);

    let sep_rect = rt.presented("popover-sep-3").expect("separator slot").0;
    assert!((sep_rect[3] - 11.0).abs() < 0.1);
    let (px, py) = rt.find("popover-item-paste").expect("paste item");
    rt.pointer_move(px, py);
    rt.frame(1.0 / 60.0);
    assert_eq!(
        rt.state.hovered_menu_index,
        Some(2),
        "pointer hover must activate Hover+Key row index for #0069F9 + white ink"
    );

    // 2. Control Center horizontal stadium capsule thumbs (28x18) + active MagnifyLens (36x26).
    let cc = PopoverContent::ControlCenter(ControlCenterState {
        volume_percent: 64,
        brightness_percent: Some(72),
        ..Default::default()
    });
    let mut cc_st = PopoverState::new(cc.clone(), PopoverCallbacks::default());
    cc_st.open(cc);
    cc_st.snap_open_settled();
    let cc_sz = cc_st.window_size_dip();
    let mut cc_rt = rune::Runtime::new(cc_st, popover_view, cc_sz, rune::Env::new(true, 1.5));
    cc_rt.frame(0.0);

    let vol_thumb_rest = cc_rt.presented("cc-volume-thumb").expect("volume thumb").0;
    let br_thumb_rest = cc_rt
        .presented("cc-brightness-thumb")
        .expect("brightness thumb")
        .0;
    assert!(
        vol_thumb_rest[2] > vol_thumb_rest[3] + 6.0
            && (vol_thumb_rest[2] - CC_SLIDER_THUMB_REST_W_DIP).abs() < 0.1
            && (vol_thumb_rest[3] - CC_SLIDER_THUMB_REST_H_DIP).abs() < 0.1,
        "volume thumb must be a horizontal stadium capsule at rest, got {vol_thumb_rest:?}"
    );
    assert!(
        (br_thumb_rest[2] - CC_SLIDER_THUMB_REST_W_DIP).abs() < 0.1
            && (br_thumb_rest[3] - CC_SLIDER_THUMB_REST_H_DIP).abs() < 0.1,
        "brightness thumb must be a horizontal stadium capsule at rest, got {br_thumb_rest:?}"
    );

    // Engaging Volume slider drag morphs ONLY volume thumb into MagnifyLens (36x26).
    cc_rt.update(|s, _| s.set_active_slider_drag(true));
    for step in 1..=36 {
        cc_rt.frame(step as f64 / 60.0);
    }
    let vol_thumb_drag = cc_rt.presented("cc-volume-thumb").expect("volume lens").0;
    let br_thumb_idle = cc_rt
        .presented("cc-brightness-thumb")
        .expect("brightness thumb stays resting")
        .0;
    assert!(
        (vol_thumb_drag[2] - CC_SLIDER_LENS_W_DIP).abs() < 0.25
            && (vol_thumb_drag[3] - CC_SLIDER_LENS_H_DIP).abs() < 0.25,
        "active volume drag must expand thumb into MagnifyLens, got {vol_thumb_drag:?}"
    );
    assert!(
        (br_thumb_idle[2] - CC_SLIDER_THUMB_REST_W_DIP).abs() < 0.1,
        "brightness thumb must stay at rest during volume drag"
    );

    // Reduce Transparency also keeps clean layout with opaque matte fallback (zero panic).
    cc_rt.update(|s, _| s.set_reduce_transparency(true));
    cc_rt.frame(37.0 / 60.0);
    let vol_thumb_rt = cc_rt.presented("cc-volume-thumb").expect("rt thumb").0;
    assert!((vol_thumb_rt[2] - CC_SLIDER_LENS_W_DIP).abs() < 0.25);
}

#[test]
fn dnd_moon_icon_is_centered_24x24_and_cc_circular_buttons_settle_monotonically() {
    assert_eq!(DND_MOON_ICON.view, 24.0);

    // 1. Verify exact rasterized bounding-box centering of `DND_MOON_ICON` on a 24×24 canvas @ 2x.
    if let Some(gpu) = rune::render::Gpu::test_headless() {
        let mut renderer =
            rune::render::Renderer::new(&gpu.device, rune::render::OFFSCREEN_FORMAT);
        let mut icon_rt = Runtime::new(
            (),
            |_: &(), _: &mut Cx<()>| {
                el().size(24.0, 24.0)
                    .center()
                    .child(icon(&DND_MOON_ICON, 24.0).color(Color::WHITE))
            },
            (24.0, 24.0),
            Env::new(true, 2.0),
        );
        icon_rt.set_transparent(true);
        icon_rt.frame(0.0);
        let target = rune::render::Offscreen::new(&gpu.device, 48, 48);
        macos_optical::render_runtime_to_offscreen(
            &mut renderer,
            &gpu.device,
            &gpu.queue,
            &target,
            &mut icon_rt,
        );
        let rgba = target.read(&gpu.device);
        let (mut x_min, mut x_max, mut y_min, mut y_max) = (48u32, 0u32, 48u32, 0u32);
        for y in 0..48u32 {
            for x in 0..48u32 {
                if rgba[((y * 48 + x) * 4 + 3) as usize] >= 16 {
                    x_min = x_min.min(x);
                    x_max = x_max.max(x);
                    y_min = y_min.min(y);
                    y_max = y_max.max(y);
                }
            }
        }
        assert!(x_max > x_min && y_max > y_min, "DND_MOON_ICON rendered empty");
        let cx = (x_min as f32 + x_max as f32 + 1.0) * 0.5;
        let cy = (y_min as f32 + y_max as f32 + 1.0) * 0.5;
        assert!(
            (cx - 24.0).abs() <= 0.5 && (cy - 24.0).abs() <= 0.5,
            "DND_MOON_ICON bbox center ({cx:.2}, {cy:.2}) deviated from (24.0, 24.0) (x={x_min}..={x_max}, y={y_min}..={y_max})"
        );
        assert!(
            ((x_max - x_min) as i32 - (y_max - y_min) as i32).abs() <= 1,
            "DND_MOON_ICON must be symmetric square bbox (x={x_min}..={x_max}, y={y_min}..={y_max})"
        );
    }

    // 2. Verify Control Center circular transport buttons & mute pill:
    //    - Click-through through isolated `.inert()` icon overlay fires callbacks cleanly
    //    - Fixed layout box size across press & release (zero Flex mutation)
    //    - Critically damped monotonic release (p[i+1] <= p[i], zero bounce) within <= 200ms
    //    - Isolated icon overlay stays strictly at scale == 1.0 and !moving throughout
    let play_hits = Arc::new(AtomicUsize::new(0));
    let mute_hits = Arc::new(AtomicUsize::new(0));
    let p_cb = Arc::clone(&play_hits);
    let m_cb = Arc::clone(&mute_hits);

    let mut st = PopoverState::new(
        PopoverContent::ControlCenter(ControlCenterState {
            volume_percent: 50,
            ..Default::default()
        }),
        PopoverCallbacks {
            on_media_play_pause: Some(Arc::new(move || {
                p_cb.fetch_add(1, Ordering::SeqCst);
            })),
            on_toggle_mute: Some(Arc::new(move || {
                m_cb.fetch_add(1, Ordering::SeqCst);
            })),
            ..Default::default()
        },
    );
    st.snap_open_settled();
    let sz = st.size_dip();
    let mut rt = Runtime::new(st, popover_view, sz, Env::new(true, 2.0));
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);

    for (wrap_key, btn_key, icon_key, expected_w, expected_h, counter) in [
        (
            "cc-media-play-pause-wrap",
            "cc-media-play-pause",
            "cc-media-play-pause-icon",
            28.0_f32,
            28.0_f32,
            &play_hits,
        ),
        (
            "cc-mute-btn-wrap",
            "cc-mute-btn",
            "cc-mute-btn-icon",
            26.0_f32,
            24.0_f32,
            &mute_hits,
        ),
    ] {
        let (bx, by) = rt.find(btn_key).unwrap_or_else(|| panic!("find {btn_key}"));
        let dt = 0.0166_f64;

        // PointerDown & hold 6 frames (~100ms)
        rt.pointer_down(bx, by);
        for _ in 0..6 {
            rt.frame(dt);
            let elems = rt.elements();
            let wrap = elems
                .iter()
                .find(|e| e.key.as_deref() == Some(wrap_key))
                .unwrap_or_else(|| panic!("element {wrap_key}"));
            let btn = elems
                .iter()
                .find(|e| e.key.as_deref() == Some(btn_key))
                .unwrap_or_else(|| panic!("element {btn_key}"));
            let ic = elems
                .iter()
                .find(|e| e.key.as_deref() == Some(icon_key))
                .unwrap_or_else(|| panic!("element {icon_key}"));
            assert!(
                (wrap.rect[2] - expected_w).abs() < 0.05
                    && (wrap.rect[3] - expected_h).abs() < 0.05
                    && (btn.target[2] - expected_w).abs() < 0.05
                    && (btn.target[3] - expected_h).abs() < 0.05,
                "{btn_key} layout box mutated during press: wrap={:?} target={:?}",
                wrap.rect,
                btn.target
            );
            assert!(
                (ic.scale - 1.0).abs() < 1e-5,
                "{icon_key} must stay unscaled during press, got {}",
                ic.scale
            );
        }

        // PointerUp -> step 0..500ms @ 16.6ms
        rt.pointer_up(bx, by);
        let mut prev_press = f32::INFINITY;
        let mut prev_scale = f32::INFINITY;
        let mut settled_ms: Option<f64> = None;
        let total_steps = (0.500 / dt).ceil() as usize;
        for step in 1..=total_steps {
            rt.frame(dt);
            if step == 1 {
                assert_eq!(
                    counter.load(Ordering::SeqCst),
                    1,
                    "{btn_key} click-through callback must fire cleanly on release"
                );
            }
            let elems = rt.elements();
            let wrap = elems
                .iter()
                .find(|e| e.key.as_deref() == Some(wrap_key))
                .unwrap();
            let btn = elems
                .iter()
                .find(|e| e.key.as_deref() == Some(btn_key))
                .unwrap();
            let ic = elems
                .iter()
                .find(|e| e.key.as_deref() == Some(icon_key))
                .unwrap();
            assert!(
                (wrap.rect[2] - expected_w).abs() < 0.05
                    && (wrap.rect[3] - expected_h).abs() < 0.05
                    && (btn.target[2] - expected_w).abs() < 0.05
                    && (btn.target[3] - expected_h).abs() < 0.05,
                "{btn_key} layout box mutated during release step={step}: wrap={:?} target={:?}",
                wrap.rect,
                btn.target
            );
            assert!(
                btn.press <= prev_press + 1e-6,
                "{btn_key} step={step}: press bounced upward (prev={prev_press}, now={})",
                btn.press
            );
            assert!(
                btn.scale >= 1.0 - 1e-5 && btn.scale <= prev_scale + 1e-5,
                "{btn_key} step={step}: scale bounced (prev={prev_scale}, now={})",
                btn.scale
            );
            assert!(
                (ic.scale - 1.0).abs() < 1e-5 && !ic.moving,
                "{icon_key} step={step}: isolated icon moved or scaled (scale={}, moving={})",
                ic.scale,
                ic.moving
            );
            prev_press = btn.press;
            prev_scale = btn.scale;

            if !btn.moving && btn.press == 0.0 && (btn.scale - 1.0).abs() < 1e-5 && settled_ms.is_none() {
                settled_ms = Some(step as f64 * dt * 1000.0);
            }
        }
        let ms = settled_ms.unwrap_or_else(|| panic!("{btn_key} did not settle within 500ms"));
        assert!(
            ms <= 200.0,
            "{btn_key} release settled in {ms:.2}ms (must be <= 200ms)"
        );
        assert!(
            rt.wake_deadline().is_none(),
            "{btn_key} left stale wake_deadline after settle"
        );
    }
}

#[test]
fn control_center_ios_hotzone_separation_pull_down_push_up_scrim_and_zero_settings_jump() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let wifi_toggles = Arc::new(AtomicUsize::new(0));
    let bt_toggles = Arc::new(AtomicUsize::new(0));
    let wired_toggles = Arc::new(AtomicUsize::new(0));
    let legacy_net_opens = Arc::new(AtomicUsize::new(0));
    let legacy_bt_opens = Arc::new(AtomicUsize::new(0));
    let eth_settings_opens = Arc::new(AtomicUsize::new(0));
    let wifi_settings_opens = Arc::new(AtomicUsize::new(0));
    let bt_settings_opens = Arc::new(AtomicUsize::new(0));
    let sound_settings_opens = Arc::new(AtomicUsize::new(0));
    let prev_clicks = Arc::new(AtomicUsize::new(0));
    let next_clicks = Arc::new(AtomicUsize::new(0));

    let callbacks = PopoverCallbacks {
        on_toggle_wired: Some(Arc::new({
            let c = Arc::clone(&wired_toggles);
            move |_, _| {
                c.fetch_add(1, Ordering::SeqCst);
            }
        })),
        on_toggle_wifi: Some(Arc::new({
            let c = Arc::clone(&wifi_toggles);
            move || {
                c.fetch_add(1, Ordering::SeqCst);
            }
        })),
        on_toggle_bluetooth: Some(Arc::new({
            let c = Arc::clone(&bt_toggles);
            move || {
                c.fetch_add(1, Ordering::SeqCst);
            }
        })),
        on_open_network: Some(Arc::new({
            let c = Arc::clone(&legacy_net_opens);
            move || {
                c.fetch_add(1, Ordering::SeqCst);
            }
        })),
        on_open_bluetooth: Some(Arc::new({
            let c = Arc::clone(&legacy_bt_opens);
            move || {
                c.fetch_add(1, Ordering::SeqCst);
            }
        })),
        on_open_ethernet_settings: Some(Arc::new({
            let c = Arc::clone(&eth_settings_opens);
            move || {
                c.fetch_add(1, Ordering::SeqCst);
            }
        })),
        on_open_wifi_settings: Some(Arc::new({
            let c = Arc::clone(&wifi_settings_opens);
            move || {
                c.fetch_add(1, Ordering::SeqCst);
            }
        })),
        on_open_bluetooth_settings: Some(Arc::new({
            let c = Arc::clone(&bt_settings_opens);
            move || {
                c.fetch_add(1, Ordering::SeqCst);
            }
        })),
        on_open_sound_settings: Some(Arc::new({
            let c = Arc::clone(&sound_settings_opens);
            move || {
                c.fetch_add(1, Ordering::SeqCst);
            }
        })),
        on_media_prev: Some(Arc::new({
            let c = Arc::clone(&prev_clicks);
            move || {
                c.fetch_add(1, Ordering::SeqCst);
            }
        })),
        on_media_next: Some(Arc::new({
            let c = Arc::clone(&next_clicks);
            move || {
                c.fetch_add(1, Ordering::SeqCst);
            }
        })),
        ..Default::default()
    };

    let mut st = PopoverState::new(
        PopoverContent::ControlCenter(ControlCenterState {
            ethernet_connected: true,
            ethernet_admin_enabled: true,
            ethernet_speed_label: Some("2.5 Gbps".into()),
            wifi_adapter_present: true,
            wifi_radio_on: false,
            wifi_connected: false,
            bluetooth_available: true,
            bluetooth_enabled: false,
            media_title: Some("Song".into()),
            media_can_prev: false,
            media_can_next: true,
            ..Default::default()
        }),
        callbacks,
    );
    st.snap_open_settled();
    let sz = st.size_dip();
    let mut rt = Runtime::new(st, popover_view, sz, Env::new(true, 1.0));
    rt.frame(0.0);

    let total_settings_opens = || {
        legacy_net_opens.load(Ordering::SeqCst)
            + legacy_bt_opens.load(Ordering::SeqCst)
            + eth_settings_opens.load(Ordering::SeqCst)
            + wifi_settings_opens.load(Ordering::SeqCst)
            + bt_settings_opens.load(Ordering::SeqCst)
            + sound_settings_opens.load(Ordering::SeqCst)
    };

    let settle_frames = |rt: &mut Runtime<PopoverState>, base_t: f64| {
        for i in 1..=60 {
            let t = base_t + i as f64 / 60.0;
            rt.update_if(|st, tx| popover_poll(st, t, tx));
            rt.frame(1.0 / 60.0);
        }
    };

    // 1. Click Wi-Fi CircleToggleZone (< 5 DIP travel): flips radio ONLY, never opens sheet or Settings!
    let (wx, wy) = rt.find("cc-circle-wifi").expect("find cc-circle-wifi");
    rt.pointer_down(wx, wy);
    rt.pointer_move(wx + 1.5, wy + 1.5);
    rt.pointer_up(wx + 1.5, wy + 1.5);
    rt.frame(0.02);
    assert_eq!(wifi_toggles.load(Ordering::SeqCst), 1);
    assert_eq!(rt.state.active_floating_sheet, None);
    assert!(matches!(
        &rt.state.content,
        PopoverContent::ControlCenter(cc) if cc.wifi_radio_on
    ));
    assert_eq!(total_settings_opens(), 0);

    // 2. Click Bluetooth CircleToggleZone: flips Bluetooth ONLY, never opens sheet or Settings!
    let (bx, by) = rt.find("cc-circle-bluetooth").expect("find cc-circle-bluetooth");
    rt.pointer_down(bx, by);
    rt.pointer_move(bx + 1.0, by + 1.0);
    rt.pointer_up(bx + 1.0, by + 1.0);
    rt.frame(0.04);
    assert_eq!(bt_toggles.load(Ordering::SeqCst), 1);
    assert_eq!(rt.state.active_floating_sheet, None);
    assert!(matches!(
        &rt.state.content,
        PopoverContent::ControlCenter(cc) if cc.bluetooth_enabled
    ));
    assert_eq!(total_settings_opens(), 0);

    // 3. Click Wi-Fi OuterExpandZone (< 5 DIP travel): opens Wi-Fi floating sheet WITHOUT toggling Wi-Fi!
    let (ox, oy) = rt.find("cc-outer-wifi").expect("find cc-outer-wifi");
    rt.pointer_down(ox, oy);
    rt.pointer_move(ox + 1.0, oy);
    rt.pointer_up(ox + 1.0, oy);
    settle_frames(&mut rt, 0.05);
    assert_eq!(
        rt.state.active_floating_sheet,
        Some(ControlCenterSheetKind::Wifi)
    );
    assert_eq!(
        wifi_toggles.load(Ordering::SeqCst),
        1,
        "clicking OuterExpandZone must NOT toggle Wi-Fi switch"
    );
    assert_eq!(total_settings_opens(), 0);

    // 4. Switch in place between `[ 无线网络 | 有线网络 ]` inside the Network floating sheet.
    let (tx, ty) = rt.find("cc-net-tab-wired").expect("find cc-net-tab-wired");
    rt.pointer_down(tx, ty);
    rt.pointer_up(tx, ty);
    rt.frame(0.75);
    assert_eq!(
        rt.state.active_floating_sheet,
        Some(ControlCenterSheetKind::Wired)
    );

    // 5. Dismiss Method ①: click dimmed backdrop scrim outside sheet (`(3.0, 3.0)`).
    rt.pointer_down(3.0, 3.0);
    rt.pointer_up(3.0, 3.0);
    settle_frames(&mut rt, 0.80);
    assert_eq!(rt.state.active_floating_sheet, None);
    assert!(rt.find("cc-floating-sheet").is_none());

    // 6. Pull-Down Gesture starting INSIDE CircleToggleZone (`dy = 16.0 >= 12.0`):
    //    MUST cancel toggle flip and expand Bluetooth floating sheet!
    let (bx, by) = rt.find("cc-circle-bluetooth").expect("find cc-circle-bluetooth");
    rt.pointer_down(bx, by);
    rt.pointer_move(bx, by + 6.0);
    rt.frame(1.50);
    assert!(
        rt.state.cc_pull_preview.is_some(),
        "0 < dy < 12 DIP should activate rubber-band pull preview"
    );
    rt.pointer_move(bx, by + 16.0);
    rt.pointer_up(bx, by + 16.0);
    settle_frames(&mut rt, 1.55);
    assert_eq!(
        rt.state.active_floating_sheet,
        Some(ControlCenterSheetKind::Bluetooth)
    );
    assert_eq!(
        bt_toggles.load(Ordering::SeqCst),
        1,
        "pull-down gesture starting on circle must cancel switch toggle"
    );

    // 7. Dismiss Method ②: push up >= 14 DIP on floating sheet top drag zone (`dy = -18.0`).
    let (dx, dy) = rt
        .find("cc-sheet-drag-zone")
        .expect("find cc-sheet-drag-zone");
    rt.pointer_down(dx, dy);
    rt.pointer_move(dx, dy - 18.0);
    rt.pointer_up(dx, dy - 18.0);
    settle_frames(&mut rt, 2.30);
    assert_eq!(rt.state.active_floating_sheet, None);

    // 8. Downward wheel scroll over Wired row expands Wired sheet; Escape dismisses sheet first.
    let (rx, ry) = rt.find("cc-row-wired").expect("find cc-row-wired");
    rt.wheel_event(rune::WheelEvent::new(0.0, -24.0).at(rx, ry));
    settle_frames(&mut rt, 3.10);
    assert_eq!(
        rt.state.active_floating_sheet,
        Some(ControlCenterSheetKind::Wired)
    );
    assert!(
        rt.state.handle_escape_key(None),
        "Escape must consume and close floating sheet first"
    );
    settle_frames(&mut rt, 3.80);
    assert_eq!(rt.state.active_floating_sheet, None);

    // 9. Verify disabled media_can_prev stays inert while media_can_next fires.
    let (px, py) = rt.find("cc-media-prev").expect("find cc-media-prev");
    rt.pointer_down(px, py);
    rt.pointer_up(px, py);
    rt.frame(4.60);
    assert_eq!(prev_clicks.load(Ordering::SeqCst), 0);
    let (nx, ny) = rt.find("cc-media-next").expect("find cc-media-next");
    rt.pointer_down(nx, ny);
    rt.pointer_up(nx, ny);
    rt.frame(4.62);
    assert_eq!(next_clicks.load(Ordering::SeqCst), 1);

    // Primary view MUST have triggered ZERO settings jumps throughout all interactions!
    assert_eq!(
        total_settings_opens(),
        0,
        "primary Control Center view must NEVER open ms-settings"
    );

    // 10. Only the bottom footer row inside an expanded sheet may launch Settings.
    rt.update(|st, _| {
        st.snap_cc_floating_sheet_settled(ControlCenterSheetKind::Wired);
    });
    rt.frame(4.70);
    let (fx, fy) = rt
        .find("cc-sheet-settings-footer")
        .expect("find cc-sheet-settings-footer");
    rt.pointer_down(fx, fy);
    rt.pointer_up(fx, fy);
    rt.frame(4.72);
    assert_eq!(eth_settings_opens.load(Ordering::SeqCst), 1);
}

#[test]
fn control_center_dual_network_coexistence_and_bluetooth_subtitle_and_bento_symmetry() {
    // Wired 1 Gbps connected + Wi-Fi on & unconnected + Bluetooth on with 0 connected devices
    // (even if legacy radio_name contains "蓝牙").
    let cc = ControlCenterState {
        ethernet_connected: true,
        ethernet_admin_enabled: true,
        ethernet_speed_label: Some("1 Gbps".into()),
        wifi_adapter_present: true,
        wifi_radio_on: true,
        wifi_connected: false,
        wifi_ssid: None,
        bluetooth_available: true,
        bluetooth_enabled: true,
        bluetooth_name: Some("蓝牙".into()),
        bluetooth_paired_devices: Vec::new(),
        energy_saver_enabled: Some(false),
        locale: UiLocale::ZhCn,
        ..Default::default()
    };
    assert_eq!(format_wired_subtitle(&cc), "已连接 · 1 Gbps");
    assert_eq!(format_wifi_subtitle(&cc), "未连接");
    assert_eq!(
        format_bluetooth_subtitle(&cc),
        "已开启",
        "Bluetooth subtitle with 0 connected devices must be '已开启' and NEVER '蓝牙'"
    );

    // Additional states: no Wi-Fi adapter, Wi-Fi connected, BT 1 & 2 connected devices.
    let mut cc2 = cc.clone();
    cc2.wifi_adapter_present = false;
    cc2.ethernet_connected = false;
    cc2.ethernet_admin_enabled = true;
    cc2.bluetooth_paired_devices = vec![BluetoothDeviceViewItem {
        id: "b1".into(),
        container_id: None,
        name: "AirPods Pro".into(),
        is_paired: true,
        is_connected: true,
        is_audio: true,
        is_connecting: false,
        battery_percent: None,
    }];
    assert_eq!(format_wired_subtitle(&cc2), "未插网线");
    assert_eq!(format_wifi_subtitle(&cc2), "无无线网卡");
    assert_eq!(format_bluetooth_subtitle(&cc2), "AirPods Pro");

    cc2.bluetooth_paired_devices.push(BluetoothDeviceViewItem {
        id: "b2".into(),
        container_id: None,
        name: "MX Master 3S".into(),
        is_paired: true,
        is_connected: true,
        is_audio: false,
        is_connecting: false,
        battery_percent: None,
    });
    assert_eq!(format_bluetooth_subtitle(&cc2), "已连接 2 台");

    // Verify Bento pixel-exact symmetry:
    // Left connectivity card height == Right 3 stacked tiles height (`178.0 DIP`),
    // Row 2 Reduce Motion width == Energy Saver width (`146.0 DIP`).
    let mut st = PopoverState::new(
        PopoverContent::ControlCenter(cc),
        PopoverCallbacks::default(),
    );
    st.snap_open_settled();
    let sz = st.size_dip();
    assert_eq!(sz, (CONTROL_CENTER_WIDTH_DIP, CONTROL_CENTER_TOTAL_HEIGHT_DIP));
    let mut rt = Runtime::new(st, popover_view, sz, Env::new(true, 1.0));
    rt.frame(0.0);
    let elems = rt.elements();
    let rect_of = |key: &str| {
        elems
            .iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing element {key}"))
            .rect
    };
    let conn_r = rect_of("cc-connectivity-card");
    let toggles_r = rect_of("cc-toggles-col");
    assert!(
        (conn_r[3] - toggles_r[3]).abs() < 0.01 && (conn_r[3] - 178.0).abs() < 0.01,
        "Row 1 left/right must be strictly equal height 178 DIP: left={conn_r:?}, right={toggles_r:?}"
    );
    let rm_r = rect_of("cc-toggle-reduce-motion");
    let es_r = rect_of("cc-toggle-energy-saver");
    assert!(
        (rm_r[2] - es_r[2]).abs() < 0.01 && (rm_r[2] - CC_BENTO_COL_W_DIP).abs() < 0.01,
        "Row 2 Reduce Motion & Energy Saver must be symmetric 2-column (146 DIP each): rm={rm_r:?}, es={es_r:?}"
    );
}

#[test]
fn stage_manager_bento_tile_registers_anchor_and_separates_circle_outer_hover() {
    let mut cc = ControlCenterState {
        locale: UiLocale::ZhCn,
        stage_manager: Some(StageManagerCcState::default()),
        night_light_enabled: None,
        ..Default::default()
    };
    cc.stage_manager.as_mut().unwrap().enabled = false;
    let mut st = PopoverState::new(
        PopoverContent::ControlCenter(cc),
        PopoverCallbacks::default(),
    );
    st.dark = true;
    st.snap_open_settled();
    let sz = st.size_dip();
    let mut rt = Runtime::new(st, popover_view, sz, Env::new(true, 1.0));
    rt.frame(0.0);
    // Advance one tick so queued `on_layout_tx` notifications flush into `PopoverState`.
    rt.frame(1.0 / 60.0);

    let full_w = CONTROL_CENTER_WIDTH_DIP - CC_PAD_DIP * 2.0;
    let anchored = rt
        .state
        .cc_row_rects_dip
        .get(&ControlCenterSheetKind::StageManager)
        .copied()
        .expect("StageManager tile registers cc_row_rects_dip");
    assert!(
        (anchored[2] - full_w).abs() < 0.5 && (anchored[3] - CC_TOGGLE_CARD_HEIGHT_DIP).abs() < 0.5,
        "full-width StageManager anchor must match card bounds {full_w}x{CC_TOGGLE_CARD_HEIGHT_DIP}: {anchored:?}"
    );

    let elems = rt.elements();
    let rect_of = |key: &str| {
        elems
            .iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing element {key}"))
            .rect
    };
    let rm_card = rect_of("cc-toggle-reduce-motion");
    let sm_circle = rect_of("cc-stage-circle-toggle");
    assert!(
        ((sm_circle[0] - rm_card[0]) - CC_TOGGLE_PAD_X_DIP).abs() < 0.5,
        "StageManager medallion must align horizontally with Reduce Motion (pad={CC_TOGGLE_PAD_X_DIP}): sm_circle={sm_circle:?}, rm_card={rm_card:?}"
    );

    let (tx, ty) = rt.find("cc-stage-circle-toggle").expect("circle toggle");
    let (ox, oy) = rt.find("cc-stage-expand-zone").expect("expand zone");
    rt.pointer_move(ox, oy);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.cc_hovered_outer, Some(ControlCenterSheetKind::StageManager));
    assert_eq!(rt.state.cc_hovered_circle, None);

    rt.pointer_move(tx, ty);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.cc_hovered_circle, Some(ControlCenterSheetKind::StageManager));
}

#[test]
fn control_center_renders_album_artwork_updates_cache_and_clears_on_close() {
    let make_cc = |rgba: Option<Vec<u8>>| ControlCenterState {
        locale: UiLocale::ZhCn,
        media_title: Some("夜曲".into()),
        media_artist: Some("周杰伦".into()),
        media_artwork: rgba.and_then(|buf| crate::popover::RgbaImage::new(2, 2, buf)),
        media_is_playing: true,
        ..Default::default()
    };

    let art_a = vec![
        255, 64, 64, 255, 64, 255, 64, 255, //
        64, 64, 255, 255, 255, 255, 64, 255,
    ];
    let mut st = PopoverState::new(
        PopoverContent::ControlCenter(make_cc(Some(art_a.clone()))),
        PopoverCallbacks::default(),
    );
    st.dark = true;
    st.snap_open_settled();
    let initial_hash = st.cc_media_artwork_hash;
    assert_ne!(initial_hash, 0);
    assert!(st.cc_media_artwork.is_some());

    let sz = st.size_dip();
    let mut rt = Runtime::new(st, popover_view, sz, Env::new(true, 1.0));
    rt.frame(0.0);
    assert!(rt.find("cc-media-artwork").is_some(), "should render album artwork tile");
    assert!(rt.find("cc-media-artwork-fallback").is_none());

    // Identical artwork keeps the same hash without invalidating.
    rt.update_if(|s, _| {
        s.update_control_center(make_cc(Some(art_a.clone())));
        true
    });
    rt.frame(0.016);
    assert_eq!(rt.state.cc_media_artwork_hash, initial_hash);

    // Changing pixels updates hash and keeps rendering album artwork tile.
    let art_b = [12, 34, 56, 255].repeat(4);
    rt.update_if(|s, _| {
        s.update_control_center(make_cc(Some(art_b)));
        true
    });
    rt.frame(0.016);
    assert_ne!(rt.state.cc_media_artwork_hash, 0);
    assert_ne!(rt.state.cc_media_artwork_hash, initial_hash);
    assert!(rt.find("cc-media-artwork").is_some());

    // Clearing artwork reverts to gradient + music note fallback and invalidates memo card.
    rt.update_if(|s, _| {
        s.update_control_center(make_cc(None));
        true
    });
    rt.frame(0.016);
    assert_eq!(rt.state.cc_media_artwork_hash, 0);
    assert!(rt.state.cc_media_artwork.is_none());
    assert!(rt.find("cc-media-artwork").is_none());
    assert!(rt.find("cc-media-artwork-fallback").is_some());

    // Re-arm and verify close() clears GPU texture handle.
    rt.update_if(|s, _| {
        s.update_control_center(make_cc(Some(art_a)));
        true
    });
    assert_ne!(rt.state.cc_media_artwork_hash, 0);
    rt.update_if(|s, _| {
        s.close();
        true
    });
    assert_eq!(rt.state.cc_media_artwork_hash, 0);
    assert!(rt.state.cc_media_artwork.is_none());
}


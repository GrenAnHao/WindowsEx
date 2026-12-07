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
fn downloads_stack_popover_caps_15_items_handles_empty_and_dispatches_clicks() {
    use std::sync::Mutex;

    // 1. Cap at 15 visible entries even if 20 are supplied, and verify concentric corner radius.
    let many_items: Vec<DownloadsStackItem> = (0..20)
        .map(|i| {
            DownloadsStackItem::new(
                format!("report-{i:02}.pdf"),
                format!(r"C:\Users\Demo\Downloads\report-{i:02}.pdf"),
                i % 3 == 0,
                format!("{}m", i + 1),
            )
        })
        .collect();
    let full_content = PopoverContent::DownloadsStack {
        folder_title: "下载".to_string(),
        folder_path: r"C:\Users\Demo\Downloads".to_string(),
        items: many_items,
        error_or_empty_hint: None,
        is_zh: true,
    };
    assert_eq!(
        popover_corner_radius_dip(&full_content),
        POPOVER_MENU_CORNER_RADIUS_DIP
    );
    let (fw, fh) = compute_popover_size_dip(&full_content);
    assert_eq!(fw, DOWNLOADS_STACK_POPOVER_WIDTH_DIP);
    let expected_15_h = POPOVER_MENU_PADDING_DIP * 2.0
        + DOWNLOADS_STACK_HEADER_HEIGHT_DIP
        + POPOVER_MENU_SEPARATOR_SLOT_HEIGHT_DIP * 2.0
        + 15.0 * DOWNLOADS_STACK_ROW_HEIGHT_DIP
        + DOWNLOADS_STACK_FOOTER_HEIGHT_DIP;
    assert!((fh - expected_15_h).abs() < 1e-4);

    // 2. Click item row & "Open in Explorer" footer -> emits canonical actions + dismisses.
    let actions = Arc::new(Mutex::new(Vec::<String>::new()));
    let actions_cb = Arc::clone(&actions);
    let dismissed = Arc::new(AtomicUsize::new(0));
    let dismissed_cb = Arc::clone(&dismissed);
    let mut st = PopoverState::new(
        full_content,
        PopoverCallbacks {
            on_menu_action: Some(Arc::new(move |id| {
                actions_cb.lock().unwrap().push(id.to_string());
            })),
            on_dismiss: Some(Arc::new(move || {
                dismissed_cb.fetch_add(1, Ordering::SeqCst);
            })),
            ..Default::default()
        },
    );
    st.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
    st.snap_open_settled();
    let win_sz = st.window_size_dip();
    let mut rt = rune::Runtime::new(st, popover_view, win_sz, rune::Env::new(true, 1.0));
    rt.frame(0.0);
    assert!(rt.presented("downloads-stack-item-0").is_some());
    assert!(rt.presented("downloads-stack-item-14").is_some());
    assert!(
        rt.presented("downloads-stack-item-15").is_none(),
        "DownloadsStack popover must cap displayed items at 15"
    );

    let (ix, iy) = rt.find("downloads-stack-item-0").expect("item 0");
    rt.pointer_move(ix, iy);
    rt.pointer_down(ix, iy);
    rt.pointer_up(ix, iy);
    rt.frame(0.016);
    let (fx, fy) = rt.find("downloads-stack-open-explorer").expect("footer");
    rt.pointer_move(fx, fy);
    rt.pointer_down(fx, fy);
    rt.pointer_up(fx, fy);
    rt.frame(0.016);

    let log = actions.lock().unwrap().clone();
    assert_eq!(log.len(), 2);
    assert_eq!(
        parse_downloads_stack_action(&log[0]),
        Some(DownloadsStackAction::OpenItem(
            r"C:\Users\Demo\Downloads\report-00.pdf".to_string()
        ))
    );
    assert_eq!(
        parse_downloads_stack_action(&log[1]),
        Some(DownloadsStackAction::OpenFolder(
            r"C:\Users\Demo\Downloads".to_string()
        ))
    );
    assert_eq!(dismissed.load(Ordering::SeqCst), 2);

    // 3. Empty / unreachable folder renders dimmed disabled empty row above Open in Explorer.
    let empty_content = PopoverContent::DownloadsStack {
        folder_title: "Downloads".to_string(),
        folder_path: r"Z:\Missing".to_string(),
        items: Vec::new(),
        error_or_empty_hint: Some("Folder is unavailable".to_string()),
        is_zh: false,
    };
    let empty_actions = Arc::new(Mutex::new(Vec::<String>::new()));
    let empty_actions_cb = Arc::clone(&empty_actions);
    let empty_dismisses = Arc::new(AtomicUsize::new(0));
    let empty_dismisses_cb = Arc::clone(&empty_dismisses);
    let mut empty_st = PopoverState::new(
        empty_content,
        PopoverCallbacks {
            on_menu_action: Some(Arc::new(move |id| {
                empty_actions_cb.lock().unwrap().push(id.to_string());
            })),
            on_dismiss: Some(Arc::new(move || {
                empty_dismisses_cb.fetch_add(1, Ordering::SeqCst);
            })),
            ..PopoverCallbacks::default()
        },
    );
    empty_st.snap_open_settled();
    let esz = empty_st.window_size_dip();
    let mut ert = rune::Runtime::new(empty_st, popover_view, esz, rune::Env::new(true, 1.0));
    ert.frame(0.0);
    let (empty_rect, _) = ert
        .presented("downloads-stack-empty")
        .expect("downloads-stack-empty must be presented");
    assert!(ert.presented("downloads-stack-open-explorer").is_some());
    assert!(
        ert.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("downloads-stack-empty") && el.inert),
        "downloads-stack-empty row must be marked inert"
    );
    let (ex, ey) = (
        empty_rect[0] + empty_rect[2] * 0.5,
        empty_rect[1] + empty_rect[3] * 0.5,
    );
    ert.pointer_move(ex, ey);
    ert.pointer_down(ex, ey);
    ert.pointer_up(ex, ey);
    ert.frame(0.0);
    assert!(
        empty_actions.lock().unwrap().is_empty(),
        "clicking inert empty row must not trigger actions"
    );
    assert_eq!(
        empty_dismisses.load(Ordering::SeqCst),
        0,
        "clicking inert empty row must not dismiss popover"
    );
}

#[test]
fn window_fan_popover_caps_8_cards_hit_tests_hydrates_thumbnails_and_dispatches_select() {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    // 1. Cap at 8 cards even if 11 windows are provided, keeping width <= WINDOW_FAN_MAX_WIDTH_DIP.
    let cards_11: Vec<WindowFanCard> = (0..11)
        .map(|i| WindowFanCard::new(1000 + i as isize, format!("Document {i}"), i == 0, i == 2))
        .collect();
    let fan_11 = PopoverContent::WindowFan {
        app_id: "code".to_string(),
        app_name: "VS Code".to_string(),
        windows: cards_11,
        is_zh: false,
    };
    let (w11, h11) = compute_popover_size_dip(&fan_11);
    assert!(w11 <= WINDOW_FAN_MAX_WIDTH_DIP + 1e-3);
    let expected_h = WINDOW_FAN_PADDING_DIP * 2.0
        + WINDOW_FAN_HEADER_HEIGHT_DIP
        + WINDOW_FAN_HEADER_GAP_DIP
        + WINDOW_FAN_CARD_HEIGHT_DIP;
    assert!((h11 - expected_h).abs() < 1e-4);
    assert_eq!(popover_corner_radius_dip(&fan_11), WINDOW_FAN_CORNER_RADIUS_DIP);

    // 2. Render 3-card fan (active, minimized, fallback), hydrate thumbnail in place,
    //    hit-test cards with shadow margin, and click both dedicated callback & fallback action.
    let sample_thumb = RgbaImage::new(160, 100, vec![90u8; 160 * 100 * 4]).unwrap();
    let sample_icon = RgbaImage::new(64, 64, vec![200u8; 64 * 64 * 4]).unwrap();
    let fan_3 = PopoverContent::WindowFan {
        app_id: "edge".to_string(),
        app_name: "Microsoft Edge".to_string(),
        windows: vec![
            WindowFanCard::new(101, "Main Workspace", true, false),
            WindowFanCard::new(102, "Minimized Notes", false, true)
                .with_thumbnail(Some(sample_thumb.clone())),
            WindowFanCard::new(103, "DRM Protected Video", false, false)
                .with_app_icon(Some(sample_icon)),
        ],
        is_zh: true,
    };

    let selected = Arc::new(Mutex::new(Vec::<(isize, bool)>::new()));
    let selected_cb = Arc::clone(&selected);
    let dismissed = Arc::new(AtomicUsize::new(0));
    let dismissed_cb = Arc::clone(&dismissed);

    let mut st = PopoverState::new(
        fan_3,
        PopoverCallbacks {
            on_dismiss: Some(Arc::new(move || {
                dismissed_cb.fetch_add(1, Ordering::SeqCst);
            })),
            ..Default::default()
        },
    );
    st.set_on_window_fan_select(Some(Arc::new(move |hwnd, is_min| {
        selected_cb.lock().unwrap().push((hwnd, is_min));
    })));
    st.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
    st.snap_open_settled();

    // Hydrate card 0 thumbnail dynamically without bumping open_generation.
    let gen_before = st.open_generation;
    assert!(st.update_window_fan_thumbnail(101, sample_thumb));
    assert_eq!(st.open_generation, gen_before);

    // Pure hit-testing accounts for shadow_margin_dip.
    let card1_x = POPOVER_SHADOW_MARGIN_DIP
        + WINDOW_FAN_PADDING_DIP
        + WINDOW_FAN_CARD_WIDTH_DIP
        + WINDOW_FAN_CARD_GAP_DIP
        + 20.0;
    let card_y = POPOVER_SHADOW_MARGIN_DIP
        + WINDOW_FAN_PADDING_DIP
        + WINDOW_FAN_HEADER_HEIGHT_DIP
        + WINDOW_FAN_HEADER_GAP_DIP
        + 40.0;
    let hit = st
        .hit_test_window_fan_card_at(card1_x, card_y)
        .expect("hit card 1");
    assert_eq!(hit.index, 1);
    assert_eq!(hit.hwnd, 102);
    assert!(hit.is_minimized);

    let win_sz = st.window_size_dip();
    let mut rt = rune::Runtime::new(st, popover_view, win_sz, rune::Env::new(true, 1.0));
    rt.frame(0.0);
    assert!(rt.presented("window-fan-card-0").is_some());
    assert!(rt.presented("window-fan-card-1").is_some());
    assert!(rt.presented("window-fan-card-2").is_some());
    assert!(rt.presented("window-fan-badge-active-0").is_some());
    assert!(rt.presented("window-fan-badge-min-1").is_some());
    assert!(rt.presented("window-fan-fallback-icon-2").is_some());

    let (c0x, c0y) = rt.find("window-fan-card-0").expect("card 0");
    rt.pointer_down(c0x, c0y);
    rt.pointer_up(c0x, c0y);
    rt.frame(1.0 / 60.0);
    let (c1x, c1y) = rt.find("window-fan-card-1").expect("card 1");
    rt.pointer_down(c1x, c1y);
    rt.pointer_up(c1x, c1y);
    rt.frame(1.0 / 60.0);

    assert_eq!(*selected.lock().unwrap(), vec![(101, false), (102, true)]);
    assert_eq!(dismissed.load(Ordering::SeqCst), 2);

    // Action ID parser fallback check.
    assert_eq!(
        parse_window_fan_action("window_fan:select:4242:1"),
        Some(WindowFanSelectAction {
            hwnd: 4242,
            is_minimized: true,
        })
    );
    assert_eq!(
        parse_window_fan_action("window_fan:select:4242:0"),
        Some(WindowFanSelectAction {
            hwnd: 4242,
            is_minimized: false,
        })
    );
}


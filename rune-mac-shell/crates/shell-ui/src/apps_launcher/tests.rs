use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use macos_kit::containers::scroll::SCROLLBAR_THUMB_EXPANDED_WIDTH_DIP;
use macos_kit::tokens::sizes::{SCROLLBAR_INSET_DIP, SCROLLBAR_THUMB_REST_WIDTH_DIP};

use super::*;

fn sample_catalog() -> Vec<AppsLauncherItem> {
    let cats = [
        AppsLauncherCategory::Productivity,
        AppsLauncherCategory::Utilities,
        AppsLauncherCategory::Developer,
        AppsLauncherCategory::Media,
        AppsLauncherCategory::Social,
        AppsLauncherCategory::Games,
        AppsLauncherCategory::System,
    ];
    (0..30)
        .map(|i| {
            let cat = cats[i % cats.len()];
            let kw = if i == 4 { "wx weixin" } else { "" };
            AppsLauncherItem::new(format!("app-{i:02}"), format!("App {i:02}"), cat)
                .with_keywords(kw)
                .with_pinned(i < 3)
        })
        .collect()
}

#[test]
fn apps_launcher_filtering_grid_navigation_wheel_scroll_and_pin_toggle() {
    let launched = Arc::new(Mutex::new(Vec::<String>::new()));
    let launched_cb = Arc::clone(&launched);
    let pinned_events = Arc::new(Mutex::new(Vec::<(String, bool)>::new()));
    let pinned_cb = Arc::clone(&pinned_events);
    let dismissed = Arc::new(AtomicUsize::new(0));
    let dismissed_cb = Arc::clone(&dismissed);

    let mut st = AppsLauncherState::new(AppsLauncherCallbacks {
        on_launch_app: Some(Arc::new(move |id| {
            launched_cb.lock().unwrap().push(id.to_string());
        })),
        on_toggle_pin_app: Some(Arc::new(move |id, pin| {
            pinned_cb.lock().unwrap().push((id.to_string(), pin));
        })),
        on_dismiss: Some(Arc::new(move || {
            dismissed_cb.fetch_add(1, Ordering::SeqCst);
        })),
        ..Default::default()
    });
    st.set_all_apps(sample_catalog());
    st.set_recent_apps(sample_catalog().into_iter().take(8).collect());
    assert_eq!(st.recent_apps.len(), APPS_LAUNCHER_MAX_RECENT);
    assert!(st.should_show_recent_row());
    assert_eq!(st.visible_apps().len(), 30);

    // Arrow-key 6-column navigation + auto-scroll when crossing below viewport.
    assert_eq!(st.selected_index, 0);
    st.move_right();
    assert_eq!(st.selected_index, 1);
    st.move_down();
    assert_eq!(st.selected_index, 1 + APPS_LAUNCHER_GRID_COLUMNS);
    st.move_down();
    st.move_down();
    st.move_down();
    assert!(st.scroll_offset_y > 0.0, "down-arrow navigation must auto-scroll grid");
    st.move_up();
    st.move_left();
    st.activate_selected();
    assert_eq!(launched.lock().unwrap().len(), 1);

    // Mouse-wheel scroll operates in DIPs (never 44x teleport) and clamps strictly to [0, max].
    let max_scroll = st.max_scroll_offset_y();
    st.scroll_by_wheel(-100.0);
    assert!(
        st.scroll_offset_y > 0.0 && st.scroll_offset_y <= max_scroll,
        "single 100 DIP wheel notch should move smoothly without exploding"
    );
    st.scroll_by_wheel(-5000.0);
    assert!((st.scroll_offset_y - max_scroll).abs() < 1e-3);
    st.scroll_by_wheel(5000.0);
    assert!(st.scroll_offset_y.abs() < 1e-3);

    // Category filtering narrows displayed apps & hides recent row.
    st.set_category(AppsLauncherCategory::Developer);
    assert!(!st.should_show_recent_row());
    assert!(
        st.visible_apps()
            .iter()
            .all(|it| it.category == AppsLauncherCategory::Developer)
    );
    assert!(!st.visible_apps().is_empty());

    // Instant query overrides category filter & matches keywords / Pinyin initials.
    st.set_query("wx");
    let vis = st.visible_apps();
    assert_eq!(vis.len(), 1);
    assert_eq!(vis[0].id, "app-04");

    // Reset to All + empty query -> render in Rune runtime and right-click pin toggle.
    st.set_category(AppsLauncherCategory::All);
    st.set_query("");
    st.snap_open_settled();
    let win_sz = st.window_size_dip();
    let mut rt = rune::Runtime::new(st, apps_launcher_view, win_sz, rune::Env::new(true, 1.0));
    rt.frame(0.0);
    assert!(rt.presented("apps-launcher-recent-row").is_some());
    assert!(rt.presented("apps-tile-app-04").is_some());

    // Right-click unpinned app-04 -> opens context menu -> click "Pin to Dock" without closing launcher.
    let (tx, ty) = rt.find("apps-tile-app-04").expect("tile app-04");
    rt.secondary_down(tx, ty);
    rt.secondary_up(tx, ty);
    rt.frame(1.0 / 60.0);
    assert!(rt.presented("apps-launcher-ctx-pin-toggle").is_some());
    let (mx, my) = rt.find("apps-launcher-ctx-pin-toggle").expect("pin toggle");
    rt.pointer_down(mx, my);
    rt.pointer_up(mx, my);
    rt.frame(1.0 / 60.0);

    assert_eq!(*pinned_events.lock().unwrap(), vec![("app-04".to_string(), true)]);
    assert!(rt.state.is_app_pinned("app-04"));
    assert_eq!(dismissed.load(Ordering::SeqCst), 0, "Pin to Dock must not close launcher");

    // Escape dismisses the Apps Launcher cleanly.
    rt.key(KeyEvent::from(Key::Escape));
    rt.frame(1.0 / 60.0);
    assert_eq!(dismissed.load(Ordering::SeqCst), 1);
}

#[test]
fn apps_launcher_reduce_motion_disables_scale_travel() {
    let mut st = AppsLauncherState::default();
    st.set_reduce_motion(true);
    st.reset_for_open();
    assert_eq!(st.enter_scale.get(), 1.0);
    assert_eq!(st.enter_opacity.get(), 0.0);
    assert!(st.motion_config.effective_reduce_motion_fade_ms() <= 80);
}

#[test]
fn apps_launcher_scroll_reports_visible_start_and_batch_updates_icons() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let last_vis = Arc::new(AtomicUsize::new(0));
    let vis_cb = Arc::clone(&last_vis);
    let mut st = AppsLauncherState::new(AppsLauncherCallbacks {
        on_visible_range_change: Some(Arc::new(move |idx| {
            vis_cb.store(idx, Ordering::SeqCst);
        })),
        ..AppsLauncherCallbacks::default()
    });
    let items: Vec<AppsLauncherItem> = (0..176)
        .map(|i| {
            AppsLauncherItem::new(
                format!("app-{i:03}"),
                format!("App {i}"),
                AppsLauncherCategory::Utilities,
            )
        })
        .collect();
    st.set_all_apps(items);
    assert_eq!(st.first_visible_item_index(), 0);

    // Scroll deeply toward the bottom (in DIPs) -> callback reports non-zero first visible grid index.
    st.scroll_by_wheel(-1200.0);
    let reported = last_vis.load(Ordering::SeqCst);
    assert!(
        reported >= APPS_LAUNCHER_GRID_COLUMNS * 10,
        "expected deep scroll visible index, got {reported}"
    );

    let applied = st.update_app_icons_batch(vec![
        ("app-170".into(), 2, 2, vec![255; 16]),
        ("app-175".into(), 2, 2, vec![255; 16]),
    ]);
    assert_eq!(applied, 2);
    assert!(st.all_apps[170].has_icon);
    assert!(st.all_apps[175].has_icon);
}

#[test]
fn apps_launcher_native_wheel_and_draggable_scrollbar_scroll_smoothly() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let last_vis = Arc::new(AtomicUsize::new(0));
    let vis_cb = Arc::clone(&last_vis);
    let mut st = AppsLauncherState::new(AppsLauncherCallbacks {
        on_visible_range_change: Some(Arc::new(move |idx| {
            vis_cb.store(idx, Ordering::SeqCst);
        })),
        ..AppsLauncherCallbacks::default()
    });
    let items: Vec<AppsLauncherItem> = (0..72)
        .map(|i| {
            AppsLauncherItem::new(
                format!("item-{i:03}"),
                format!("Item {i:03}"),
                AppsLauncherCategory::Utilities,
            )
        })
        .collect();
    st.set_all_apps(items);
    st.snap_open_settled();

    let win_sz = st.window_size_dip();
    let mut rt = rune::Runtime::new(st, apps_launcher_view, win_sz, rune::Env::new(true, 1.0));
    rt.frame(0.0);

    let initial_pos = *rt.state.live_scroll_pos.lock().unwrap();
    assert!(
        initial_pos.max[1] > 400.0,
        "72 items must overflow scroll viewport, got max_y={}",
        initial_pos.max[1]
    );
    assert!(
        rt.state.scrollbar_opacity.get() > 0.5,
        "overflowing grid must show interactive scrollbar"
    );

    // 1. Single Windows wheel notch (-100 DIP) scrolls smoothly to an intermediate offset,
    //    NEVER teleporting straight to `max_scroll` (which caused top/bottom strobing).
    let (gx, gy) = rt.find(APPS_LAUNCHER_SCROLL_KEY).expect("scroll viewport");
    rt.wheel_event(rune::WheelEvent::new(0.0, -100.0).at(gx, gy));
    for step in 1..=30 {
        rt.frame(step as f64 / 60.0);
    }
    let after_wheel = *rt.state.live_scroll_pos.lock().unwrap();
    assert!(
        after_wheel.offset[1] > 40.0 && after_wheel.offset[1] < initial_pos.max[1] * 0.5,
        "single wheel notch must move smoothly to an intermediate offset (got {}, max={})",
        after_wheel.offset[1],
        initial_pos.max[1]
    );

    // 2. Manual scrollbar drag from thumb down toward track bottom moves the viewport smoothly
    //    to the bottom and notifies `on_visible_range_change`.
    let (track_rect, _) = rt
        .presented("apps-launcher-scrollbar-track")
        .expect("draggable scrollbar track");
    let track_cx = track_rect[0] + track_rect[2] * 0.5;
    let thumb_rect = rt.state.scrollbar_thumb_rect.get();
    let thumb_grab_y = track_rect[1] + thumb_rect[1] + thumb_rect[3] * 0.5;
    let mid_y = track_rect[1] + track_rect[3] * 0.55;
    let bottom_y = track_rect[1] + track_rect[3] - 4.0;

    rt.pointer_down(track_cx, thumb_grab_y);
    rt.frame(31.0 / 60.0);
    rt.pointer_move(track_cx, mid_y);
    rt.frame(32.0 / 60.0);
    let after_mid_drag = *rt.state.live_scroll_pos.lock().unwrap();
    assert!(
        after_mid_drag.offset[1] > after_wheel.offset[1] + 80.0,
        "dragging scrollbar thumb down must scroll viewport further (was {}, now {})",
        after_wheel.offset[1],
        after_mid_drag.offset[1]
    );

    rt.pointer_move(track_cx, bottom_y);
    rt.frame(33.0 / 60.0);
    rt.pointer_up(track_cx, bottom_y);
    rt.frame(34.0 / 60.0);
    let after_bottom_drag = *rt.state.live_scroll_pos.lock().unwrap();
    assert!(
        (after_bottom_drag.offset[1] - initial_pos.max[1]).abs() <= 4.0,
        "dragging scrollbar thumb to bottom must reach max scroll (got {}, max={})",
        after_bottom_drag.offset[1],
        initial_pos.max[1]
    );
    assert!(
        last_vis.load(Ordering::SeqCst) > 0,
        "dragging scrollbar must update visible range for background icon hydration"
    );

    // 3. Clicking near the top of the scrollbar track jumps straight back toward the top.
    let top_click_y = track_rect[1] + 8.0;
    rt.pointer_down(track_cx, top_click_y);
    rt.frame(35.0 / 60.0);
    rt.pointer_up(track_cx, top_click_y);
    rt.frame(36.0 / 60.0);
    let after_top_click = *rt.state.live_scroll_pos.lock().unwrap();
    assert!(
        after_top_click.offset[1] < 40.0,
        "clicking top of scrollbar track must jump near 0.0 (got {})",
        after_top_click.offset[1]
    );
}

#[test]
fn apps_launcher_shares_canonical_macos27_scrollbar_width_and_inset() {
    assert_eq!(SCROLLBAR_THUMB_REST_WIDTH_DIP, 6.0);
    assert_eq!(SCROLLBAR_INSET_DIP, 3.0);
    assert_eq!(SCROLLBAR_THUMB_EXPANDED_WIDTH_DIP, 10.0);

    let rest = scrollbar_thumb_rect_for(SCROLLBAR_INSET_DIP, 48.0, false);
    assert!((rest[2] - 6.0).abs() < 1e-5);
    assert!((rest[0] - (APPS_LAUNCHER_SCROLLBAR_GUTTER_DIP - 3.0 - 6.0)).abs() < 1e-5);

    let active = scrollbar_thumb_rect_for(SCROLLBAR_INSET_DIP, 48.0, true);
    assert!((active[2] - 10.0).abs() < 1e-5);
    assert!((active[0] - (APPS_LAUNCHER_SCROLLBAR_GUTTER_DIP - 3.0 - 10.0)).abs() < 1e-5);
}

#[test]
fn apps_launcher_sync_query_updates_filtered_apps_before_immediate_enter() {
    let launched = Arc::new(Mutex::new(Vec::<String>::new()));
    let launched_cb = Arc::clone(&launched);

    let mut st = AppsLauncherState::new(AppsLauncherCallbacks {
        on_query_or_category_change_sync: Some(Arc::new(|q, _cat| match q {
            "steam" => vec![AppsLauncherItem::new(
                "app:steam",
                "Steam",
                AppsLauncherCategory::Games,
            )],
            _ => vec![AppsLauncherItem::new(
                "app:calc",
                "Calculator",
                AppsLauncherCategory::Utilities,
            )],
        })),
        on_launch_app: Some(Arc::new(move |id| {
            launched_cb.lock().unwrap().push(id.to_string());
        })),
        ..Default::default()
    });
    st.set_all_apps(vec![AppsLauncherItem::new(
        "app:calc",
        "Calculator",
        AppsLauncherCategory::Utilities,
    )]);
    st.set_query("steam");
    st.activate_selected();

    assert_eq!(launched.lock().unwrap().as_slice(), &["app:steam"]);
}

#[test]
fn fullscreen_launchpad_7x5_pagination_wheel_search_reset_and_esc() {
    let launched = Arc::new(Mutex::new(Vec::<String>::new()));
    let launched_cb = Arc::clone(&launched);
    let dismissed = Arc::new(AtomicUsize::new(0));
    let dismissed_cb = Arc::clone(&dismissed);

    let mut st = AppsLauncherState::new(AppsLauncherCallbacks {
        on_launch_app: Some(Arc::new(move |id| {
            launched_cb.lock().unwrap().push(id.to_string());
        })),
        on_dismiss: Some(Arc::new(move || {
            dismissed_cb.fetch_add(1, Ordering::SeqCst);
        })),
        ..Default::default()
    });
    st.set_fullscreen_launchpad(true);
    st.set_viewport_size_dip(1440.0, 900.0);
    st.set_launchpad_grid(7, 5);
    assert_eq!(st.launchpad_page_size(), 35);

    let catalog: Vec<AppsLauncherItem> = (0..42)
        .map(|i| {
            let title = if i == 38 {
                "Zebra Studio".to_string()
            } else {
                format!("App {i:02}")
            };
            AppsLauncherItem::new(format!("lp-{i:02}"), title, AppsLauncherCategory::Productivity)
        })
        .collect();
    st.set_all_apps(catalog);
    st.snap_open_settled();

    assert_eq!(st.launchpad_page_count(), 2);
    assert_eq!(st.current_page, 0);
    assert_eq!(st.launchpad_page_items().len(), 35);

    // Wheel notch crosses 60 DIP threshold and flips to page 2 (remaining 7 apps).
    assert!(!st.accumulate_launchpad_wheel(0.0, -30.0));
    assert!(st.accumulate_launchpad_wheel(0.0, -35.0));
    assert_eq!(st.current_page, 1);
    assert_eq!(st.launchpad_page_items().len(), 7);

    // Filtering via search resets page back to 0 cleanly.
    st.set_query("zebra");
    assert_eq!(st.current_page, 0);
    assert_eq!(st.launchpad_page_count(), 1);
    assert_eq!(st.launchpad_page_items().len(), 1);

    let mut rt = rune::Runtime::new(
        st,
        apps_launcher_view,
        (1440.0, 900.0),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    assert!(rt.presented("launchpad-search-pill").is_some());
    assert!(rt.presented("launchpad-tile-lp-38").is_some());

    // Pressing Escape dismisses Launchpad via `on_dismiss`.
    let (sx, sy) = rt.find("launchpad-backdrop-dismiss").expect("backdrop");
    rt.pointer_down(sx, sy);
    rt.pointer_up(sx, sy);
    rt.frame(1.0 / 60.0);
    assert_eq!(dismissed.load(Ordering::SeqCst), 1);
}

#[test]
fn fullscreen_launchpad_metrics_scale_responsively_across_1440p_and_900p() {
    let mut st = AppsLauncherState::new(AppsLauncherCallbacks::default());
    st.set_fullscreen_launchpad(true);
    st.set_launchpad_grid(7, 5);

    let m_900 = compute_launchpad_grid_metrics(&st, 1440.0, 900.0);
    assert!(m_900.grid_w >= 1440.0 * 0.68, "900p grid_w={}", m_900.grid_w);
    assert!(m_900.icon_sz >= 60.0, "900p icon_sz={}", m_900.icon_sz);
    assert!(m_900.header_h + m_900.grid_h + m_900.footer_h <= 900.0);

    let m_1440 = compute_launchpad_grid_metrics(&st, 2560.0, 1440.0);
    assert!(m_1440.grid_w >= 2560.0 * 0.68, "1440p grid_w={}", m_1440.grid_w);
    assert!(m_1440.grid_h >= 1440.0 * 0.68, "1440p grid_h={}", m_1440.grid_h);
    assert!(
        (84.0..=96.0).contains(&m_1440.icon_sz),
        "1440p icon_sz={}",
        m_1440.icon_sz
    );
    assert!(m_1440.grid_w + (56.0 + m_1440.arrow_gap) * 2.0 < 2560.0);

    st.set_viewport_size_dip(2560.0, 1440.0);
    st.set_all_apps(sample_catalog());
    st.snap_open_settled();

    let mut rt = rune::Runtime::new(
        st,
        apps_launcher_view,
        (2560.0, 1440.0),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    assert!(rt.presented("launchpad-search-pill").is_some());
    assert!(rt.presented("launchpad-grid").is_some());
}

#[test]
fn fullscreen_launchpad_paging_reports_visible_start_for_icon_hydration() {
    let reported = Arc::new(Mutex::new(Vec::<usize>::new()));
    let reported_cb = Arc::clone(&reported);
    let mut st = AppsLauncherState::new(AppsLauncherCallbacks {
        on_visible_range_change: Some(Arc::new(move |idx| {
            reported_cb.lock().unwrap().push(idx);
        })),
        ..Default::default()
    });
    st.set_fullscreen_launchpad(true);
    st.set_launchpad_grid(7, 5);
    let catalog: Vec<AppsLauncherItem> = (0..105)
        .map(|i| {
            AppsLauncherItem::new(
                format!("lp-{i:03}"),
                format!("App {i:03}"),
                AppsLauncherCategory::Utilities,
            )
        })
        .collect();
    st.set_all_apps(catalog);
    assert_eq!(st.first_visible_item_index(), 0);

    assert!(st.next_launchpad_page());
    assert_eq!(st.first_visible_item_index(), 35);
    assert!(st.accumulate_launchpad_wheel(0.0, -70.0));
    assert_eq!(st.first_visible_item_index(), 70);
    assert!(st.prev_launchpad_page());
    assert_eq!(st.first_visible_item_index(), 35);
    st.set_launchpad_page(0);
    assert_eq!(st.first_visible_item_index(), 0);

    // Standing on Page 2 (`70`), shrinking the list via `set_all_apps` / `set_filtered_apps`
    // clamps `current_page` and MUST notify `on_visible_range_change` with the new page start.
    st.set_launchpad_page(2);
    assert_eq!(st.first_visible_item_index(), 70);
    let two_pages: Vec<AppsLauncherItem> = (0..50)
        .map(|i| {
            AppsLauncherItem::new(
                format!("lp-{i:03}"),
                format!("App {i:03}"),
                AppsLauncherCategory::Utilities,
            )
        })
        .collect();
    st.set_all_apps(two_pages);
    assert_eq!(st.current_page, 1);
    assert_eq!(st.first_visible_item_index(), 35);

    let single_page: Vec<AppsLauncherItem> = (0..12)
        .map(|i| {
            AppsLauncherItem::new(
                format!("lp-{i:03}"),
                format!("App {i:03}"),
                AppsLauncherCategory::Utilities,
            )
        })
        .collect();
    st.set_filtered_apps(single_page);
    assert_eq!(st.current_page, 0);
    assert_eq!(st.first_visible_item_index(), 0);

    assert_eq!(
        reported.lock().unwrap().as_slice(),
        &[35, 70, 35, 0, 70, 35, 0]
    );
}

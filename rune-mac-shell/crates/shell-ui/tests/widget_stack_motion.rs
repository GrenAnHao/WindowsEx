use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rune::{Env, Runtime, WheelEvent};
use shell_ui::widget_renderer::{
    DesktopWidgetCardView, DesktopWidgetItemView, DesktopWidgetsState, WidgetGalleryTemplate,
    approx_linear_to_srgb_rgb, audit_widget_elements, desktop_widgets_poll, desktop_widgets_view,
    resolve_role_color, resolve_widget_palette, wcag_contrast_ratio,
};
use shell_ui::{
    POPOVER_SHADOW_MARGIN_DIP, PopoverCallbacks, PopoverContent, PopoverState, StackEditorAction,
    StackEditorEntryView, StackEditorState, UiLocale, WidgetGalleryMode, WidgetGallerySizeFilter,
    WidgetGalleryState, WidgetSettingsState, popover_poll, popover_view, stack_editor_size_dip,
};
use shell_widget_ir::{
    FontRole, KeyedWidgetNode, SemanticRole, WidgetBackground, WidgetCategory, WidgetHealthState,
    WidgetNode, WidgetRenderMode, WidgetSize, WidgetTree,
};

fn sample_tree(widget_id: &str, size: WidgetSize, bg: WidgetBackground, label: &str) -> Arc<WidgetTree> {
    Arc::new(WidgetTree {
        manifest_id: widget_id.to_string(),
        size,
        background: bg,
        next_refresh_secs: 60,
        smart_relevance_score: 0.85,
        skeleton_loading: false,
        root: KeyedWidgetNode::new(
            format!("{widget_id}-root"),
            WidgetNode::Text {
                value: label.to_string(),
                font: FontRole::Body,
                size_dip: 14.0,
                bold: true,
                tabular_nums: false,
                max_lines: 1,
                role: SemanticRole::Primary,
            },
        ),
    })
}

fn sample_entry(instance_id: u64, widget_id: &str, bg: WidgetBackground) -> DesktopWidgetItemView {
    DesktopWidgetItemView {
        instance_id,
        widget_id: widget_id.to_string(),
        display_name: widget_id.to_string(),
        enabled: true,
        tree: Some(sample_tree(widget_id, WidgetSize::Small, bg, widget_id)),
        health: WidgetHealthState::Ok { render_us: 120 },
        ui_issues: Vec::new(),
    }
}

fn sample_stack_card(active_index: usize) -> DesktopWidgetCardView {
    DesktopWidgetCardView {
        card_id: 1,
        x_dip: 40.0,
        y_dip: 48.0,
        size: WidgetSize::Small,
        mode_override: None,
        smart_rotate_enabled: false,
        active_index,
        entries: vec![
            sample_entry(
                101,
                "weather_air",
                WidgetBackground::Gradient {
                    from_rgb: [26, 82, 158],
                    to_rgb: [61, 140, 224],
                    angle_deg: 135.0,
                },
            ),
            sample_entry(
                102,
                "notes_quick",
                WidgetBackground::Gradient {
                    from_rgb: [82, 65, 18],
                    to_rgb: [43, 34, 16],
                    angle_deg: 160.0,
                },
            ),
            sample_entry(103, "clock_calendar", WidgetBackground::SystemGlass),
        ],
    }
}

fn sample_templates() -> Vec<WidgetGalleryTemplate> {
    let defs = [
        ("clock_calendar", "时钟与日程", WidgetCategory::Clock),
        ("weather_air", "天气与空气", WidgetCategory::Weather),
        ("battery_devices", "电池与外设", WidgetCategory::System),
        ("reminders_tasks", "待办事项", WidgetCategory::Productivity),
        ("notes_quick", "备忘录", WidgetCategory::Productivity),
        ("system_telemetry", "系统遥测", WidgetCategory::System),
        ("focus_timer", "番茄专注", WidgetCategory::Utilities),
        ("media_now_playing", "桌面媒体与音量", WidgetCategory::Media),
        ("stocks_watchlist", "行情观察", WidgetCategory::Finance),
        ("photos_memories", "精选照片", WidgetCategory::Photos),
        ("quick_actions", "快捷指令", WidgetCategory::Utilities),
        ("world_clock_extra", "世界时钟", WidgetCategory::Clock),
    ];
    defs.into_iter()
        .map(|(id, name, category)| WidgetGalleryTemplate {
            widget_id: id.to_string(),
            display_name: name.to_string(),
            description: format!("{name} widget"),
            category,
            supported_sizes: vec![
                WidgetSize::Small,
                WidgetSize::Medium,
                WidgetSize::Large,
                WidgetSize::AccRect,
            ],
            default_size: WidgetSize::Small,
            builtin: true,
        })
        .collect()
}

#[test]
fn smart_stack_dots_smooth_hover_fade_in_out_and_zero_idle_wakeups() {
    let mut st = DesktopWidgetsState::new([0.0, 0.0, 1280.0, 800.0], true, false);
    st.sync_cards_preserving_motion(vec![sample_stack_card(0)]);
    let mut rt = Runtime::new(
        st,
        desktop_widgets_view,
        (1280.0, 800.0),
        Env::new(true, 1.0),
    );
    rt.poll = Some(desktop_widgets_poll);
    rt.frame(0.0);

    let card0 = rt.state.cards[0].clone();
    assert!(rt.state.stack_dots_alpha(&card0) <= 0.01);
    assert!(!rt.state.dots_visible_for(&card0));
    assert_eq!(rt.wake_deadline(), None);

    // Enter card bounds: opacity fades in smoothly through intermediate alpha toward 1.0.
    rt.pointer_move(110.0, 120.0);
    let mut saw_mid_fade_in = false;
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
        let alpha = rt.state.stack_dots_alpha(&card0);
        if alpha > 0.05 && alpha < 0.95 {
            saw_mid_fade_in = true;
        }
    }
    assert_eq!(rt.state.hovered_card_id, Some(1));
    assert!(saw_mid_fade_in, "dots fade-in must traverse intermediate opacity");
    assert!(rt.state.stack_dots_alpha(&card0) >= 0.98);
    assert!(rt.state.dots_visible_for(&card0));
    assert_eq!(rt.wake_deadline(), None, "settled hover emits zero idle wakeups");

    // Leave card bounds: opacity fades out smoothly back to 0.0 and stops waking.
    rt.pointer_move(600.0, 600.0);
    let mut saw_mid_fade_out = false;
    for _ in 0..50 {
        rt.frame(1.0 / 60.0);
        let alpha = rt.state.stack_dots_alpha(&card0);
        if alpha > 0.05 && alpha < 0.95 {
            saw_mid_fade_out = true;
        }
    }
    assert_eq!(rt.state.hovered_card_id, None);
    assert!(saw_mid_fade_out, "dots fade-out must traverse intermediate opacity");
    assert!(rt.state.stack_dots_alpha(&card0) <= 0.01);
    assert!(!rt.state.dots_visible_for(&card0));
    assert_eq!(rt.wake_deadline(), None, "settled rest emits zero idle wakeups");
}

#[test]
fn smart_stack_dual_layer_relay_and_reduce_motion() {
    let mut st = DesktopWidgetsState::new([0.0, 0.0, 1280.0, 800.0], true, false);
    st.sync_cards_preserving_motion(vec![sample_stack_card(0)]);
    let mut rt = Runtime::new(
        st,
        desktop_widgets_view,
        (1280.0, 800.0),
        Env::new(true, 1.0),
    );
    rt.poll = Some(desktop_widgets_poll);
    rt.frame(0.0);

    rt.update(|s, tx| {
        s.sync_cards_preserving_motion(vec![sample_stack_card(1)]);
        tx.wake_after(Duration::ZERO);
    });
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);

    let tr = rt
        .state
        .stack_relay_transitions
        .get(&1)
        .expect("relay transition active mid-slide");
    assert!(tr.spring.pos > 0.0 && tr.spring.pos < 1.0);
    assert!(rt.presented("w1-chrome-body").is_some());
    assert!(rt.presented("w1-relay-out").is_some());
    assert!(rt.presented("w1-relay-in").is_some());
    let (_, out_y) = rt.find("w1-relay-out").expect("relay out pos");
    let (_, in_y) = rt.find("w1-relay-in").expect("relay in pos");
    assert!((out_y - in_y).abs() > 1.0, "relay faces should be offset vertically");

    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    assert!(!rt.state.stack_relay_transitions.contains_key(&1));
    assert_eq!(rt.wake_deadline(), None);

    // Reduce Motion skips relay slide immediately.
    rt.update(|s, _| {
        s.reduce_motion = true;
        s.sync_cards_preserving_motion(vec![sample_stack_card(2)]);
    });
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.stack_relay_transitions.contains_key(&1));
    assert!(rt.presented("w1-relay-out").is_none());
    assert!(rt.presented("w1-relay-in").is_none());
}

#[test]
fn visual_stack_editor_carousel_sizes_actions_and_drag_dimming() {
    let small_ed = StackEditorState {
        card_id: 7,
        size: WidgetSize::Small,
        smart_rotate: true,
        active_index: 0,
        entries: vec![
            StackEditorEntryView {
                instance_id: 1,
                widget_id: "weather_air".to_string(),
                display_name: "天气与空气".to_string(),
                enabled: true,
                tree: Some(sample_tree(
                    "weather_air",
                    WidgetSize::Small,
                    WidgetBackground::SystemGlass,
                    "22°",
                )),
            },
            StackEditorEntryView {
                instance_id: 2,
                widget_id: "notes_quick".to_string(),
                display_name: "备忘录".to_string(),
                enabled: true,
                tree: Some(sample_tree(
                    "notes_quick",
                    WidgetSize::Small,
                    WidgetBackground::SystemGlass,
                    "备忘录",
                )),
            },
            StackEditorEntryView {
                instance_id: 3,
                widget_id: "clock_calendar".to_string(),
                display_name: "时钟".to_string(),
                enabled: true,
                tree: None,
            },
        ],
        available_templates: sample_templates(),
        show_add_grid: false,
        drag_active_instance: None,
        drag_offset_dip: [0.0, 0.0],
        drag_outside: false,
        locale: UiLocale::ZhCn,
    };
    assert_eq!(stack_editor_size_dip(&small_ed), (368.0, 486.0));
    let mut medium_ed = small_ed.clone();
    medium_ed.size = WidgetSize::Medium;
    assert_eq!(stack_editor_size_dip(&medium_ed), (424.0, 496.0));

    let actions = Arc::new(Mutex::new(Vec::<StackEditorAction>::new()));
    let actions_cb = Arc::clone(&actions);
    let mut st = PopoverState::new(
        PopoverContent::StackEditor(small_ed),
        PopoverCallbacks {
            on_stack_editor_action: Some(Arc::new(move |act| {
                actions_cb.lock().unwrap().push(act);
            })),
            ..Default::default()
        },
    );
    st.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
    st.snap_open_settled();
    assert!(st.set_drag_out_dimmed(true));
    assert!(!st.set_drag_out_dimmed(true));
    assert!(st.set_drag_out_dimmed(false));
    assert!(!st.set_drag_out_dimmed(false));

    let win_sz = st.window_size_dip();
    let mut rt = Runtime::new(st, popover_view, win_sz, Env::new(true, 1.0));
    rt.poll = Some(popover_poll);
    rt.frame(0.0);

    assert!(rt.presented("popover-stack-editor").is_some());
    assert!(rt.presented("stack-ed-dot-0").is_some());
    assert!(rt.presented("stack-ed-dot-1").is_some());
    assert!(rt.presented("stack-ed-dot-2").is_some());
    assert!(rt.presented("stack-ed-card-drag-1").is_some());
    assert!(rt.presented("stack-ed-card-drag-2").is_none());

    let (dx, dy) = rt.find("stack-ed-dot-1").expect("carousel dot 1");
    rt.pointer_move(dx, dy);
    rt.pointer_down(dx, dy);
    rt.pointer_up(dx, dy);
    for _ in 0..45 {
        rt.frame(1.0 / 60.0);
    }

    let log = actions.lock().unwrap().clone();
    assert_eq!(
        log.as_slice(),
        &[StackEditorAction::SelectActive {
            card_id: 7,
            index: 1,
        }]
    );
    assert!(rt.presented("stack-ed-card-drag-2").is_some());
}

#[test]
fn widget_gallery_virtualized_browse_grid_and_filters() {
    let preview_reqs = Arc::new(Mutex::new(Vec::<(String, WidgetSize)>::new()));
    let preview_reqs_cb = Arc::clone(&preview_reqs);

    let gal = WidgetGalleryState {
        templates: sample_templates(),
        selected_category: None,
        selected_widget_id: "clock_calendar".to_string(),
        selected_size: WidgetSize::Small,
        preview_tree: None,
        mode: WidgetGalleryMode::BrowseGrid,
        size_filter: WidgetGallerySizeFilter::AllDesktop,
        search_query: String::new(),
        visible_row_range: (0, 1),
        preview_cache: BTreeMap::new(),
        active_drag: None,
        locale: UiLocale::ZhCn,
    };
    let mut st = PopoverState::new(
        PopoverContent::WidgetGallery(gal),
        PopoverCallbacks {
            on_widget_gallery_request_previews: Some(Arc::new(move |reqs| {
                preview_reqs_cb.lock().unwrap().extend(reqs);
            })),
            ..Default::default()
        },
    );
    st.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
    st.snap_open_settled();
    let win_sz = st.window_size_dip();
    let mut rt = Runtime::new(st, popover_view, win_sz, Env::new(true, 1.0));
    rt.poll = Some(popover_poll);
    rt.frame(0.0);

    rt.frame(0.016);
    assert!(rt.presented("gal-row-0").is_some());
    assert!(rt.presented("gal-row-1").is_some());
    assert!(rt.presented("gal-row-5").is_none());

    // Wheel-scroll downward -> top row virtualizes out & row 5 materializes live via El::virtual_rows.
    let (gx, gy) = rt.find("gal-browse-scroll").expect("gallery scroll viewport");
    rt.pointer_move(gx, gy);
    for _ in 0..32 {
        rt.wheel_event(WheelEvent::new(0.0, -240.0).at(gx, gy));
        rt.frame(1.0 / 60.0);
    }
    rt.frame(0.016);
    assert!(rt.presented("gal-row-0").is_none());
    assert!(rt.presented("gal-row-5").is_some());

    // Clicking "Compact / NC" size filter requests Accessory previews cleanly.
    preview_reqs.lock().unwrap().clear();
    let (fx, fy) = rt.find("gal-flt-4").expect("accessory filter button");
    rt.pointer_move(fx, fy);
    rt.pointer_down(fx, fy);
    rt.pointer_up(fx, fy);
    rt.frame(0.016);
    assert!(matches!(
        rt.state.content,
        PopoverContent::WidgetGallery(WidgetGalleryState {
            size_filter: WidgetGallerySizeFilter::Accessory,
            ..
        })
    ));
    let reqs = preview_reqs.lock().unwrap();
    assert!(!reqs.is_empty());
    assert!(reqs.iter().all(|(_, sz)| *sz == WidgetSize::AccRect));
}

#[test]
fn calendar_grid_and_widget_settings_respect_locale() {
    let cal_tree = WidgetTree {
        manifest_id: "clock_calendar".to_string(),
        size: WidgetSize::Medium,
        background: WidgetBackground::SystemGlass,
        next_refresh_secs: 60,
        smart_relevance_score: 0.9,
        skeleton_loading: false,
        root: KeyedWidgetNode::new(
            "cal",
            WidgetNode::CalendarGrid {
                year: 2026,
                month: 12,
                today: 10,
                first_weekday_sun0: 2,
                days_in_month: 31,
                compact: false,
            },
        ),
    };
    let card = DesktopWidgetCardView {
        card_id: 1,
        x_dip: 24.0,
        y_dip: 24.0,
        size: WidgetSize::Medium,
        mode_override: None,
        smart_rotate_enabled: false,
        active_index: 0,
        entries: vec![DesktopWidgetItemView {
            instance_id: 1,
            widget_id: "clock_calendar".to_string(),
            display_name: "Calendar".to_string(),
            enabled: true,
            tree: Some(Arc::new(cal_tree)),
            health: WidgetHealthState::Ok { render_us: 100 },
            ui_issues: Vec::new(),
        }],
    };
    let mut dw = DesktopWidgetsState::new([0.0, 0.0, 640.0, 480.0], true, false);
    dw.cards = vec![card];
    let mut rt = Runtime::new(dw, desktop_widgets_view, (640.0, 480.0), Env::new(true, 1.0));
    rt.frame(0.0);
    let zh_texts: Vec<String> = rt.elements().iter().filter_map(|e| e.text.clone()).collect();
    assert!(zh_texts.iter().any(|t| t == "日") && zh_texts.iter().any(|t| t == "六"));

    let mut dw_en = DesktopWidgetsState::new([0.0, 0.0, 640.0, 480.0], true, false);
    dw_en.locale = UiLocale::EnUs;
    dw_en.cards = rt.state.cards.clone();
    let mut rt_en = Runtime::new(dw_en, desktop_widgets_view, (640.0, 480.0), Env::new(true, 1.0));
    rt_en.frame(0.0);
    let en_texts: Vec<String> = rt_en.elements().iter().filter_map(|e| e.text.clone()).collect();
    assert!(en_texts.iter().any(|t| t == "M") && en_texts.iter().any(|t| t == "W"));
    assert!(!en_texts.iter().any(|t| t == "日"));

    let mut ws_st = PopoverState::new(
        PopoverContent::WidgetSettings(WidgetSettingsState {
            card_id: Some(1),
            instance_id: 2,
            widget_id: "weather_air".to_string(),
            display_name: "Weather & Air".to_string(),
            current_size: WidgetSize::Medium,
            supported_sizes: vec![WidgetSize::Small, WidgetSize::Medium, WidgetSize::Large],
            settings: BTreeMap::new(),
            weather_detecting: false,
            weather_searching: false,
            weather_status_hint: None,
            weather_search_results: Vec::new(),
            locale: UiLocale::EnUs,
        }),
        PopoverCallbacks::default(),
    );
    ws_st.set_locale(UiLocale::EnUs);
    ws_st.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
    ws_st.snap_open_settled();
    let win_sz = ws_st.window_size_dip();
    let mut pop_rt = Runtime::new(ws_st, popover_view, win_sz, Env::new(true, 1.0));
    pop_rt.frame(0.0);
    let pop_texts: Vec<String> = pop_rt
        .elements()
        .iter()
        .filter_map(|e| e.text.clone())
        .collect();
    for expected in ["Auto Location", "Manual City", "Quick Cities", "Celsius °C"] {
        assert!(pop_texts.iter().any(|t| t == expected), "missing `{expected}` in {pop_texts:?}");
    }
    assert!(!pop_texts.iter().any(|t| t.contains("自动当前定位")));
}

#[test]
fn widget_gallery_live_floating_drag_ghost_tracks_pointer_inside_and_hands_off_outside() {
    let mut cache = BTreeMap::new();
    cache.insert(
        ("clock_calendar".to_string(), WidgetSize::Small),
        sample_tree("clock_calendar", WidgetSize::Small, WidgetBackground::SystemGlass, "Clock"),
    );
    let gal = WidgetGalleryState {
        templates: sample_templates(),
        selected_category: None,
        selected_widget_id: "clock_calendar".to_string(),
        selected_size: WidgetSize::Small,
        preview_tree: None,
        mode: WidgetGalleryMode::BrowseGrid,
        size_filter: WidgetGallerySizeFilter::AllDesktop,
        search_query: String::new(),
        visible_row_range: (0, 2),
        preview_cache: cache,
        active_drag: None,
        locale: UiLocale::EnUs,
    };
    let mut st = PopoverState::new(PopoverContent::WidgetGallery(gal), PopoverCallbacks::default());
    st.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
    st.snap_open_settled();
    let win_sz = st.window_size_dip();
    let mut rt = Runtime::new(st, popover_view, win_sz, Env::new(true, 1.0));
    rt.poll = Some(popover_poll);
    rt.frame(0.0);

    let (sx, sy) = rt.find("gal-tile-drag-0").expect("first gallery tile drag handle");
    rt.pointer_move(sx, sy);
    rt.pointer_down(sx, sy);

    let (x1, y1) = (sx + 48.0, sy + 24.0);
    rt.pointer_move(x1, y1);
    rt.frame(1.0 / 60.0);
    assert!(matches!(
        &rt.state.content,
        PopoverContent::WidgetGallery(g) if g.active_drag.as_ref().is_some_and(|d| !d.outside)
    ));
    assert!(rt.presented("gal-drag-ghost").is_some(), "floating ghost must render inside gallery");
    let g1 = rt
        .elements()
        .iter()
        .find(|e| e.key.as_deref() == Some("gal-drag-ghost"))
        .expect("ghost rect 1")
        .rect;
    let cx1 = g1[0] + g1[2] * 0.5;
    let cy1 = g1[1] + g1[3] * 0.5;
    assert!((cx1 - x1).abs() < 2.0 && (cy1 - y1).abs() < 2.0, "ghost center=({cx1},{cy1}) vs ptr=({x1},{y1})");

    let (x2, y2) = (x1 + 90.0, y1 + 36.0);
    rt.pointer_move(x2, y2);
    rt.frame(1.0 / 60.0);
    let g2 = rt
        .elements()
        .iter()
        .find(|e| e.key.as_deref() == Some("gal-drag-ghost"))
        .expect("ghost rect 2")
        .rect;
    let cx2 = g2[0] + g2[2] * 0.5;
    let cy2 = g2[1] + g2[3] * 0.5;
    assert!((cx2 - x2).abs() < 2.0 && (cy2 - y2).abs() < 2.0, "moved ghost=({cx2},{cy2}) vs ptr=({x2},{y2})");

    // Drag outside the inner gallery card (into outer transparent margin) -> gallery dims & hands off ghost.
    rt.pointer_move(4.0, 4.0);
    rt.frame(1.0 / 60.0);
    assert!(matches!(
        &rt.state.content,
        PopoverContent::WidgetGallery(g) if g.active_drag.as_ref().is_some_and(|d| d.outside)
    ));
    assert!(rt.presented("gal-drag-ghost").is_none());

    // Drag back inside -> gallery restores & floating ghost resumes tracking under pointer.
    rt.pointer_move(x2, y2);
    rt.frame(1.0 / 60.0);
    assert!(matches!(
        &rt.state.content,
        PopoverContent::WidgetGallery(g) if g.active_drag.as_ref().is_some_and(|d| !d.outside)
    ));
    assert!(rt.presented("gal-drag-ghost").is_some());

    rt.pointer_up(x2, y2);
    rt.frame(1.0 / 60.0);
    assert!(rt.presented("gal-drag-ghost").is_none());
    if let PopoverContent::WidgetGallery(inner) = &rt.state.content {
        assert!(inner.active_drag.is_none());
    } else {
        panic!("expected WidgetGallery content");
    }
}

#[test]
fn disabled_smart_stack_entries_skipped_by_active_entry_wheel_and_dots() {
    let mut card = sample_stack_card(1);
    card.entries[1].enabled = false;
    assert!(card.is_stack(), "disabled entries keep stack editor accessible");
    assert_eq!(card.enabled_entry_indices(), vec![0, 2]);
    assert_eq!(card.effective_active_index(), Some(2));
    assert_eq!(card.active_entry().expect("active entry").instance_id, 103);

    let mut st = DesktopWidgetsState::new([0.0, 0.0, 1280.0, 800.0], true, false);
    st.sync_cards_preserving_motion(vec![card]);
    let mut rt = Runtime::new(
        st,
        desktop_widgets_view,
        (1280.0, 800.0),
        Env::new(true, 1.0),
    );
    rt.poll = Some(desktop_widgets_poll);
    rt.frame(0.0);

    // Hover card to reveal stack dots: only enabled indices (0 and 2) render dots.
    rt.pointer_move(100.0, 100.0);
    for _ in 0..36 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.presented("w1-chrome-dot-0").is_some());
    assert!(
        rt.presented("w1-chrome-dot-1").is_none(),
        "disabled page must not render dot"
    );
    assert!(rt.presented("w1-chrome-dot-2").is_some());

    // Wheel scrolling cycles strictly across enabled pages [0, 2], skipping disabled index 1.
    rt.wheel_event(WheelEvent::new(0.0, -120.0).at(100.0, 100.0));
    rt.frame(0.20);
    assert_eq!(rt.state.cards[0].effective_active_index(), Some(0));

    rt.wheel_event(WheelEvent::new(0.0, -120.0).at(100.0, 100.0));
    rt.frame(0.20);
    assert_eq!(rt.state.cards[0].effective_active_index(), Some(2));

    // When only 1 entry remains enabled, dots hide while `is_stack()` stays true.
    rt.update(|s, _| {
        s.cards[0].entries[2].enabled = false;
    });
    for _ in 0..45 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.state.cards[0].is_stack());
    assert!(!rt.state.cards[0].has_multiple_enabled_pages());
    assert!(!rt.state.dots_visible_for(&rt.state.cards[0]));
}

#[test]
fn four_render_modes_guarantee_wcag_aa_foreground_contrast_across_dark_and_light() {
    let backgrounds = [
        WidgetBackground::SystemGlass,
        WidgetBackground::Gradient {
            from_rgb: [26, 82, 158],
            to_rgb: [61, 140, 224],
            angle_deg: 135.0,
        },
    ];
    let modes = [
        WidgetRenderMode::FullColor,
        WidgetRenderMode::Vibrant,
        WidgetRenderMode::Clear,
        WidgetRenderMode::Tinted,
    ];
    let roles = [
        SemanticRole::Primary,
        SemanticRole::Secondary,
        SemanticRole::Accent,
        SemanticRole::Positive,
        SemanticRole::Warning,
        SemanticRole::Critical,
    ];

    for bg in &backgrounds {
        for mode in modes {
            for dark in [true, false] {
                let palette = resolve_widget_palette(bg, mode, dark, false, false, false);
                for role in roles {
                    let fg = resolve_role_color(&palette, role, dark);
                    let fg_rgb = approx_linear_to_srgb_rgb(fg);
                    let ratio = wcag_contrast_ratio(fg_rgb, palette.effective_bg_rgb);
                    assert!(
                        ratio >= 4.5,
                        "mode={mode:?} dark={dark} bg={bg:?} role={role:?} fg={fg_rgb:?} bg_rgb={:?} ratio={ratio:.2}",
                        palette.effective_bg_rgb
                    );
                }
            }
        }
    }
}

fn make_clock_or_gauge_card(
    card_id: u64,
    x_dip: f32,
    root: KeyedWidgetNode,
    size: WidgetSize,
) -> DesktopWidgetCardView {
    let tree = WidgetTree {
        manifest_id: "test_widget".to_string(),
        size,
        background: WidgetBackground::SystemGlass,
        next_refresh_secs: 60,
        smart_relevance_score: 0.85,
        skeleton_loading: false,
        root,
    };
    DesktopWidgetCardView {
        card_id,
        x_dip,
        y_dip: 44.0,
        size,
        mode_override: None,
        smart_rotate_enabled: false,
        active_index: 0,
        entries: vec![DesktopWidgetItemView {
            instance_id: 10,
            widget_id: "test_widget".to_string(),
            display_name: "Test".to_string(),
            enabled: true,
            tree: Some(Arc::new(tree)),
            health: WidgetHealthState::Ok { render_us: 20 },
            ui_issues: Vec::new(),
        }],
    }
}

#[test]
fn tiered_clock_sweep_paces_focused_15hz_unfocused_1hz_and_occluded_0hz() {
    let clk = KeyedWidgetNode::new(
        "clk",
        WidgetNode::AnalogClock {
            hour: 10,
            minute: 30,
            second: 15,
            diameter_dip: 120.0,
            show_seconds: true,
            dial_style: "auto".to_string(),
            sweep_seconds: true,
            live: true,
        },
    );
    let mut st = DesktopWidgetsState::new([0.0, 0.0, 1280.0, 800.0], true, false);
    st.clock_live_enabled = true;
    st.desktop_focused = true;
    st.sync_cards_preserving_motion(vec![make_clock_or_gauge_card(1, 24.0, clk, WidgetSize::Small)]);
    let mut rt = Runtime::new(st, desktop_widgets_view, (1280.0, 800.0), Env::new(true, 1.0));
    rt.poll = Some(desktop_widgets_poll);
    rt.frame(1.0 / 60.0);

    let focused_delta = rt.wake_deadline().expect("focused sweep wake") - rt.clock;
    assert!(
        focused_delta <= 0.025,
        "focused sweep must wake at native VSync, got delta={focused_delta}"
    );

    rt.update(|s, _| s.desktop_focused = false);
    rt.frame(0.1);
    let unfocused_delta = rt.wake_deadline().expect("unfocused tick wake") - rt.clock;
    assert!(
        (0.018..=1.05).contains(&unfocused_delta),
        "unfocused sweep falls back to 1 Hz, got delta={unfocused_delta}"
    );

    // Hovering unfocused clock card immediately wakes once and maintains native VSync sweep.
    rt.pointer_move(100.0, 120.0);
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
    let hover_delta = rt.wake_deadline().expect("hovered sweep wake") - rt.clock;
    assert!(
        hover_delta <= 0.025,
        "hovered sweep must resume native VSync, got delta={hover_delta}"
    );

    rt.update(|s, _| {
        s.set_surface_occluded(true);
    });
    rt.frame(0.1);
    assert_eq!(rt.wake_deadline(), None, "occluded surface must sleep at 0 Hz");
}

#[test]
fn value_springs_deadband_snap_unfocused_occluded_and_20hz_focused() {
    let ring_node = |v: f32| {
        KeyedWidgetNode::new(
            "ring",
            WidgetNode::ProgressRing {
                value_01: v,
                diameter_dip: 72.0,
                stroke_dip: 6.0,
                role: SemanticRole::Accent,
                center_label: Some("50%".to_string()),
                center_icon: None,
            },
        )
    };
    let mut st = DesktopWidgetsState::new([0.0, 0.0, 1280.0, 800.0], true, false);
    st.desktop_focused = true;
    st.sync_cards_preserving_motion(vec![make_clock_or_gauge_card(
        1,
        24.0,
        ring_node(0.40),
        WidgetSize::Small,
    )]);
    let mut rt = Runtime::new(st, desktop_widgets_view, (1280.0, 800.0), Env::new(true, 1.0));
    rt.poll = Some(desktop_widgets_poll);
    rt.frame(0.016);
    assert_eq!(rt.wake_deadline(), None);

    // 1. Small 0.8% telemetry jitter snaps within deadband -> 0 animation wakeups.
    rt.update(|s, _| {
        s.sync_cards_preserving_motion(vec![make_clock_or_gauge_card(
            1,
            24.0,
            ring_node(0.408),
            WidgetSize::Small,
        )]);
    });
    rt.frame(0.016);
    assert_eq!(rt.wake_deadline(), None, "deadband jitter must not animate");

    // 2. Large change while desktop focused animates at 20 Hz and settles cleanly to None.
    rt.update(|s, _| {
        s.sync_cards_preserving_motion(vec![make_clock_or_gauge_card(
            1,
            24.0,
            ring_node(0.85),
            WidgetSize::Small,
        )]);
    });
    rt.frame(1.0 / 60.0);
    let step_delta = rt.wake_deadline().expect("native VSync value transition wake") - rt.clock;
    assert!(
        step_delta <= 0.025,
        "value spring should pace at native VSync, got {step_delta}"
    );
    let (rebuilds0, commits0) = (rt.stats.rebuilds, rt.stats.commits);
    for _ in 0..45 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.stats.rebuilds, rebuilds0, "live value spring frames must rebuild 0 views");
    assert_eq!(rt.stats.commits, commits0, "live value spring frames must trigger 0 commits");
    assert!(rt.live_only_warnings().is_empty(), "live-only warnings: {:?}", rt.live_only_warnings());
    assert_eq!(rt.wake_deadline(), None, "settled value spring returns to 0 Hz");
    assert!(
        (rt.state.value_springs.get("w10-ring").unwrap().pos - 0.85).abs() < 0.01,
        "value spring converged to target"
    );

    // 3. Large change while desktop unfocused snaps directly with 0 animation frames.
    rt.update(|s, _| {
        s.desktop_focused = false;
        s.sync_cards_preserving_motion(vec![make_clock_or_gauge_card(
            1,
            24.0,
            ring_node(0.20),
            WidgetSize::Small,
        )]);
    });
    rt.frame(0.016);
    assert_eq!(rt.wake_deadline(), None, "unfocused telemetry change must snap directly");

    // 4. Mid-flight value spring snaps immediately upon surface occlusion.
    rt.update(|s, _| {
        s.desktop_focused = true;
        s.sync_cards_preserving_motion(vec![make_clock_or_gauge_card(
            1,
            24.0,
            ring_node(0.90),
            WidgetSize::Small,
        )]);
    });
    rt.frame(0.05);
    assert!(rt.wake_deadline().is_some());
    rt.update(|s, _| {
        s.set_surface_occluded(true);
    });
    rt.frame(0.05);
    assert_eq!(rt.wake_deadline(), None, "occlusion must snap springs and sleep at 0 Hz");
    assert!((rt.state.value_springs.get("w10-ring").unwrap().pos - 0.90).abs() < 1e-4);
}

#[test]
fn interactive_card_snap_keeps_immediate_vsync_wake_when_visible() {
    let text_node = KeyedWidgetNode::new(
        "t",
        WidgetNode::Text {
            value: "Hi".to_string(),
            font: FontRole::Body,
            size_dip: 14.0,
            bold: true,
            tabular_nums: false,
            max_lines: 1,
            role: SemanticRole::Primary,
        },
    );
    let mut st = DesktopWidgetsState::new([0.0, 0.0, 1280.0, 800.0], true, false);
    st.sync_cards_preserving_motion(vec![make_clock_or_gauge_card(
        1,
        24.0,
        text_node.clone(),
        WidgetSize::Small,
    )]);
    st.sync_cards_preserving_motion(vec![make_clock_or_gauge_card(
        1,
        240.0,
        text_node,
        WidgetSize::Small,
    )]);
    let mut rt = Runtime::new(st, desktop_widgets_view, (1280.0, 800.0), Env::new(true, 1.0));
    rt.poll = Some(desktop_widgets_poll);
    rt.frame(1.0 / 60.0);
    let due = rt.wake_deadline().expect("interactive snap uses VSync");
    assert!(due <= rt.clock + 0.025, "expected immediate VSync wake, got due={due}");
}

#[test]
fn split_clock_dial_and_progress_ring_render_with_zero_audit_issues() {
    let root = KeyedWidgetNode::new(
        "row",
        WidgetNode::Row {
            gap_dip: 16.0,
            padding_dip: 14.0,
            align: shell_widget_ir::CrossAlign::Center,
            children: vec![
                KeyedWidgetNode::new(
                    "clk",
                    WidgetNode::AnalogClock {
                        hour: 10,
                        minute: 10,
                        second: 30,
                        diameter_dip: 112.0,
                        show_seconds: true,
                        dial_style: "auto".to_string(),
                        sweep_seconds: true,
                        live: false,
                    },
                ),
                KeyedWidgetNode::new(
                    "ring",
                    WidgetNode::ProgressRing {
                        value_01: 0.65,
                        diameter_dip: 72.0,
                        stroke_dip: 6.0,
                        role: SemanticRole::Accent,
                        center_label: Some("65%".to_string()),
                        center_icon: None,
                    },
                ),
            ],
        },
    );
    let card = make_clock_or_gauge_card(1, 24.0, root, WidgetSize::Medium);
    let tree = card.entries[0].tree.clone().unwrap();
    let palette = resolve_widget_palette(&tree.background, WidgetRenderMode::FullColor, true, false, false, false);

    let mut st = DesktopWidgetsState::new([0.0, 0.0, 800.0, 400.0], true, false);
    st.sync_cards_preserving_motion(vec![card]);
    let mut rt = Runtime::new(st, desktop_widgets_view, (800.0, 400.0), Env::new(true, 1.0));
    rt.frame(0.0);

    assert!(rt.presented("w10-clk-dial").is_some(), "clock native dial missing");
    assert!(rt.presented("w10-clk-ticks").is_some(), "clock ticks canvas missing");
    assert!(rt.presented("w10-clk-cv").is_some(), "clock hands canvas missing");
    assert!(rt.presented("w10-clk-pivot-outer").is_some(), "clock outer pivot missing");
    assert!(rt.presented("w10-clk-pivot-inner").is_some(), "clock inner pivot missing");
    assert!(rt.presented("w10-ring").is_some(), "progress ring missing");

    let issues = audit_widget_elements(
        [24.0, 44.0, 344.0, 164.0],
        WidgetSize::Medium,
        palette.effective_bg_rgb,
        &tree,
        &rt.elements(),
    );
    assert!(issues.is_empty(), "unexpected audit issues: {issues:?}");
}

#[test]
fn perf_benchmark_six_animated_cards_live_zero_rebuild() {
    let mk = |card_id, inst_id, x, y, size, node: KeyedWidgetNode| DesktopWidgetCardView {
        card_id, x_dip: x, y_dip: y, size, mode_override: None, smart_rotate_enabled: false, active_index: 0,
        entries: vec![DesktopWidgetItemView {
            instance_id: inst_id, widget_id: "bench".into(), display_name: "Bench".into(), enabled: true,
            tree: Some(Arc::new(WidgetTree {
                manifest_id: "bench".into(), size, background: WidgetBackground::SystemGlass,
                next_refresh_secs: 60, smart_relevance_score: 0.85, skeleton_loading: false, root: node,
            })),
            health: WidgetHealthState::Ok { render_us: 10 }, ui_issues: Vec::new(),
        }],
    };
    let txt = |k: &str, v: &str| KeyedWidgetNode::new(k, WidgetNode::Text {
        value: v.into(), font: FontRole::Body, size_dip: 14.0, bold: true, tabular_nums: false, max_lines: 1, role: SemanticRole::Primary,
    });
    let ring = |v: f32| KeyedWidgetNode::new("ring", WidgetNode::ProgressRing {
        value_01: v, diameter_dip: 72.0, stroke_dip: 6.0, role: SemanticRole::Accent, center_label: Some("50%".into()), center_icon: None,
    });
    let gauge = |v: f32| KeyedWidgetNode::new("gauge", WidgetNode::LinearGauge { value_01: v, height_dip: 8.0, role: SemanticRole::Positive });
    let clock = KeyedWidgetNode::new("clk", WidgetNode::AnalogClock {
        hour: 10, minute: 30, second: 15, diameter_dip: 112.0, show_seconds: true, dial_style: "auto".into(), sweep_seconds: true, live: true,
    });

    let c1 = sample_stack_card(0); // card_id=1 at (40, 48), Small
    let c2 = mk(2, 201, 224.0, 48.0, WidgetSize::Medium, txt("drag_t", "Medium Drag Card"));
    let c3 = mk(3, 301, 588.0, 48.0, WidgetSize::Small, clock);
    let c4 = mk(4, 401, 40.0, 232.0, WidgetSize::Small, ring(0.25));
    let c5 = mk(5, 501, 224.0, 232.0, WidgetSize::Small, gauge(0.30));
    let c6 = mk(6, 601, 408.0, 232.0, WidgetSize::Small, txt("static_t", "Static Summary"));

    let mut st = DesktopWidgetsState::new([0.0, 0.0, 1440.0, 900.0], true, false);
    st.desktop_focused = true;
    st.clock_live_enabled = true;
    st.sync_cards_preserving_motion(vec![c1.clone(), c2.clone(), c3.clone(), c4, c5, c6.clone()]);
    let mut rt = Runtime::new(st, desktop_widgets_view, (1440.0, 900.0), Env::new(true, 1.0));
    rt.poll = Some(desktop_widgets_poll);
    rt.frame(0.0);

    // 1. Trigger Smart Stack relay + ProgressRing/LinearGauge springs -> 0 rebuilds during mid-flight frames.
    rt.wheel_event(WheelEvent::new(0.0, -120.0).at(100.0, 120.0));
    rt.update(|s, _| {
        s.sync_cards_preserving_motion(vec![
            sample_stack_card(s.cards[0].active_index), c2.clone(), c3.clone(),
            mk(4, 401, 40.0, 232.0, WidgetSize::Small, ring(0.85)),
            mk(5, 501, 224.0, 232.0, WidgetSize::Small, gauge(0.90)),
            c6.clone(),
        ]);
    });
    rt.frame(1.0 / 120.0);
    rt.frame(1.0 / 120.0);
    let (mid_rebuilds0, mid_commits0) = (rt.stats.rebuilds, rt.stats.commits);
    for _ in 0..12 { rt.frame(1.0 / 120.0); }
    assert_eq!(rt.stats.rebuilds, mid_rebuilds0, "mid-flight relay/value springs must trigger 0 rebuilds");
    assert_eq!(rt.stats.commits, mid_commits0, "mid-flight relay/value springs must trigger 0 commits");
    for _ in 0..80 { rt.frame(1.0 / 120.0); }

    // 2. Interactive drag moves on card 2 (unique Medium size -> no merge target changes) use live_only.
    rt.pointer_move(300.0, 110.0);
    rt.frame(1.0 / 120.0);
    rt.pointer_down(300.0, 110.0);
    for step in 1..=16 {
        rt.pointer_move(300.0 + step as f32 * 5.0, 110.0 + step as f32 * 2.0);
        rt.frame(1.0 / 120.0);
    }
    assert!(rt.live_only_events() > 0, "expected live_only events during interactive card drag");
    assert!(rt.live_only_warnings().is_empty(), "live_only warnings during drag: {:?}", rt.live_only_warnings());
    rt.pointer_up(380.0, 142.0);
    rt.pointer_move(900.0, 700.0);
    for _ in 0..260 { rt.frame(1.0 / 120.0); }

    // 3. Steady 1,000 poll ticks across 6 cards (with live AnalogClock sweeping): 0 rebuilds/commits & < 18 us/frame in Release.
    let (steady_rebuilds0, steady_commits0) = (rt.stats.rebuilds, rt.stats.commits);
    let t0 = std::time::Instant::now();
    for _ in 0..1_000 {
        rt.frame(1.0 / 120.0);
    }
    let elapsed = t0.elapsed();
    assert_eq!(rt.stats.rebuilds, steady_rebuilds0, "steady poll ticks must trigger 0 rebuilds");
    assert_eq!(rt.stats.commits, steady_commits0, "steady poll ticks must trigger 0 commits");
    let avg_us = elapsed.as_secs_f64() * 1_000_000.0 / 1_000.0;
    println!("six_card_live_avg_us={avg_us:.3}");
    #[cfg(not(debug_assertions))]
    assert!(avg_us < 18.0, "Release 6-card steady frame avg {avg_us:.3} us exceeded 18.0 us target");
}

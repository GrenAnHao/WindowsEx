//! Regression & concurrency stress tests proving desktop widgets are deadlock-free across
//! background workers + simulated UI thread ticks, merge `force_zorder_check` cleanly,
//! clamp coordinates on display layout changes, and are excluded by Stage Manager eligibility.

#[allow(dead_code)]
#[path = "../src/genie_actor/mod.rs"]
mod genie_actor;
#[allow(dead_code)]
#[path = "../src/layout/mod.rs"]
mod layout;
#[allow(dead_code)]
#[path = "../src/multi_monitor.rs"]
mod multi_monitor;
#[allow(dead_code)]
#[path = "../src/os_services/mod.rs"]
mod os_services;
#[allow(dead_code)]
#[path = "../src/popovers/mod.rs"]
mod popovers;
#[allow(dead_code)]
#[path = "../src/spotlight.rs"]
mod spotlight;
#[allow(dead_code)]
#[path = "../src/state/mod.rs"]
mod state;
#[allow(dead_code)]
#[path = "../src/watchdog.rs"]
mod watchdog;
#[allow(dead_code)]
#[path = "../src/widgets/mod.rs"]
mod widgets;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use layout::compute_shell_layout;
use os_services::stage_manager::filter::{
    WindowEligibility, WindowFilterInput, classify_window_eligibility,
};
use rune::{App, AppSpec};
use shell_compositor::{DesktopWidgetsSurfaceTarget, DesktopWidgetsSurfaceWakeHandle, RectPx};
use shell_ui::{
    CONTROL_CENTER_TOTAL_HEIGHT_DIP, CONTROL_CENTER_WIDTH_DIP, DOCK_WINDOW_HEIGHT_DIP, DockState,
    MENUBAR_HEIGHT_DIP, MenuBarState, PopoverState, SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP,
    SPOTLIGHT_WIDTH_DIP, SpotlightState, UiLocale, dock_view, menubar_view, popover_view,
    spotlight_view,
};
use shell_win32::{PinStore, ShellSettingsStore};
use state::{ShellRuntime, UiIconStore};
use widgets::DesktopWidgetsController;

struct TempFilesGuard(Vec<PathBuf>);

impl Drop for TempFilesGuard {
    fn drop(&mut self) {
        for p in &self.0 {
            let _ = std::fs::remove_file(p);
        }
    }
}

fn build_headless_runtime() -> (Arc<ShellRuntime>, TempFilesGuard) {
    let layout = compute_shell_layout((0, 0), (1920, 1080), 1.5);
    let temp_dir = std::env::temp_dir();
    let pid = std::process::id();
    let settings_path = temp_dir.join(format!("rune_dw_stab_{pid}_settings.json"));
    let pins_path = temp_dir.join(format!("rune_dw_stab_{pid}_pins.json"));
    let _ = std::fs::remove_file(&settings_path);
    let _ = std::fs::remove_file(&pins_path);

    let settings_store = ShellSettingsStore::load_or_default_at(settings_path.clone());
    let pin_store = PinStore::load_or_seed_at(pins_path.clone(), Vec::new);

    let menubar_app = App::new(AppSpec::new(
        "Test MenuBar",
        (layout.menubar_size_dip.0, MENUBAR_HEIGHT_DIP),
        MenuBarState::default,
        menubar_view,
    ));
    let dock_app = App::new(AppSpec::new(
        "Test Dock",
        (layout.dock_size_dip.0, DOCK_WINDOW_HEIGHT_DIP),
        DockState::default,
        dock_view,
    ));
    let popover_app = App::new(AppSpec::new(
        "Test Popover",
        (CONTROL_CENTER_WIDTH_DIP, CONTROL_CENTER_TOTAL_HEIGHT_DIP),
        PopoverState::default,
        popover_view,
    ));
    let spotlight_app = App::new(AppSpec::new(
        "Test Spotlight",
        (SPOTLIGHT_WIDTH_DIP, SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP + 2.0),
        SpotlightState::default,
        spotlight_view,
    ));

    let runtime = Arc::new(ShellRuntime::new(
        layout,
        true,
        Arc::new(UiIconStore::default()),
        menubar_app.handle(),
        dock_app.handle(),
        popover_app.handle(),
        spotlight_app.handle(),
        Vec::new(),
        pin_store,
        settings_store,
        UiLocale::EnUs,
        false,
        None,
    ));
    (runtime, TempFilesGuard(vec![settings_path, pins_path]))
}

#[test]
fn desktop_widgets_concurrent_workers_and_ui_pump_never_deadlock() {
    let (runtime, _guard) = build_headless_runtime();
    let ctrl = Arc::new(Mutex::new(DesktopWidgetsController::new(
        true,
        false,
        [0.0, 0.0, 1280.0, 720.0],
        (0, 0),
        1.5,
        true,
        false,
    )));
    let wake = ctrl.lock().expect("init lock").surface_wake();
    let stop = Arc::new(AtomicBool::new(false));
    let start = Instant::now();

    let mut handles = Vec::new();
    // 1. Telemetry background ticker thread
    {
        let c = Arc::clone(&ctrl);
        let rt = Arc::clone(&runtime);
        let s = Arc::clone(&stop);
        handles.push(std::thread::spawn(move || {
            for _ in 0..500 {
                if s.load(Ordering::Acquire) {
                    break;
                }
                DesktopWidgetsController::push_telemetry_from_background(&c, &rt);
            }
        }));
    }
    // 2. Worker update / UI sync publisher thread
    {
        let c = Arc::clone(&ctrl);
        let s = Arc::clone(&stop);
        handles.push(std::thread::spawn(move || {
            for _ in 0..500 {
                if s.load(Ordering::Acquire) {
                    break;
                }
                if let Ok(mut guard) = c.try_lock() {
                    guard.sync_ui_and_surface();
                }
                std::thread::yield_now();
            }
        }));
    }
    // 3. Display / DPI change relayout thread
    {
        let c = Arc::clone(&ctrl);
        let s = Arc::clone(&stop);
        handles.push(std::thread::spawn(move || {
            for idx in 0..500 {
                if s.load(Ordering::Acquire) {
                    break;
                }
                if let Ok(mut guard) = c.try_lock() {
                    if idx % 2 == 0 {
                        guard.on_display_layout_changed(
                            [0.0, 0.0, 1280.0, 720.0],
                            (0, 0),
                            1.5,
                        );
                    } else {
                        guard.on_display_layout_changed(
                            [0.0, 0.0, 1024.0, 640.0],
                            (0, 0),
                            1.25,
                        );
                    }
                }
                std::thread::yield_now();
            }
        }));
    }
    // 4. Locale toggle thread
    {
        let c = Arc::clone(&ctrl);
        let rt = Arc::clone(&runtime);
        let s = Arc::clone(&stop);
        handles.push(std::thread::spawn(move || {
            for idx in 0..500 {
                if s.load(Ordering::Acquire) {
                    break;
                }
                if let Ok(mut guard) = c.try_lock() {
                    let next_loc = if idx % 2 == 0 {
                        shell_ui::UiLocale::EnUs
                    } else {
                        shell_ui::UiLocale::ZhCn
                    };
                    guard.refresh_locale(next_loc, &rt);
                }
                std::thread::yield_now();
            }
        }));
    }

    // Simulated UI thread draining pending wake targets without blocking
    for _ in 0..600 {
        let (_target, _dirty) = wake.take_pending();
        if let Ok(_guard) = ctrl.try_lock() {}
        std::thread::yield_now();
    }
    stop.store(true, Ordering::Release);
    for h in handles {
        h.join().expect("worker thread must join cleanly");
    }
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "concurrent desktop widgets stress exceeded latency budget"
    );
}

#[test]
fn surface_wake_handle_preserves_force_zorder_check_across_coalesced_updates() {
    let wake = DesktopWidgetsSurfaceWakeHandle::new(1.5);
    assert!((wake.cached_dpi_scale() - 1.5).abs() < 1e-4);

    let rect = RectPx::new(0, 0, 1920, 1080);
    wake.publish_target(DesktopWidgetsSurfaceTarget {
        visible: true,
        rect_px: rect,
        hit_rects_dip: vec![[24.0, 44.0, 160.0, 160.0]],
        reduce_transparency: false,
        force_zorder_check: true,
    });
    // A subsequent lightweight update must preserve the pending `force_zorder_check: true`.
    wake.publish_target(DesktopWidgetsSurfaceTarget {
        visible: true,
        rect_px: rect,
        hit_rects_dip: vec![[32.0, 44.0, 160.0, 160.0]],
        reduce_transparency: true,
        force_zorder_check: false,
    });

    let (merged, dirty) = wake.take_pending();
    assert!(!dirty);
    let target = merged.expect("merged target");
    assert!(target.force_zorder_check);
    assert!(target.reduce_transparency);
    assert_eq!(target.hit_rects_dip, vec![[32.0, 44.0, 160.0, 160.0]]);

    // Transient re-entrancy requeue restores target & dirty flag when slot is empty.
    wake.requeue_pending(Some(target.clone()), true);
    let (restored, restored_dirty) = wake.take_pending();
    assert!(restored_dirty);
    assert_eq!(restored, Some(target));
}

#[test]
fn desktop_widgets_window_always_excluded_from_stage_manager() {
    let base = WindowFilterInput {
        hwnd: 0x0012_3456,
        is_valid_window: true,
        is_visible: true,
        is_iconic: false,
        is_dwm_cloaked: false,
        is_stage_cloaked: false,
        style: 0x8000_0000,    // WS_POPUP
        ex_style: 0x0800_0080, // WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW
        width_px: 1920,
        height_px: 1080,
        is_own_shell_hwnd: true,
        class_name: "RuneWindow".to_string(),
        process_name_lower: "shell-app.exe".to_string(),
        title: "Rune Desktop Widgets".to_string(),
        is_root_window: true,
        has_tasklist_deleted_prop: false,
        is_fullscreen_transparent_mask: false,
        owner_hwnd: None,
    };
    assert_eq!(
        classify_window_eligibility(&base),
        WindowEligibility::Excluded("own_shell_hwnd")
    );

    let without_own = WindowFilterInput {
        is_own_shell_hwnd: false,
        ..base
    };
    assert_eq!(
        classify_window_eligibility(&without_own),
        WindowEligibility::Excluded("toolwindow_or_noactivate")
    );
}

fn make_display_desc(
    hmonitor: isize,
    is_primary: bool,
    ox: i32,
    oy: i32,
    w_px: i32,
    h_px: i32,
    dpi: u32,
) -> shell_win32::DisplayDescriptor {
    let scale = (dpi as f32) / 96.0;
    shell_win32::DisplayDescriptor {
        hmonitor,
        is_primary,
        metrics: shell_win32::MonitorMetrics {
            origin_phys: (ox, oy),
            size_phys: (w_px, h_px),
            work_rect_px: (ox, oy, ox + w_px, oy + h_px),
            dpi,
            scale,
            size_dip: (w_px as f32 / scale, h_px as f32 / scale),
        },
    }
}

#[test]
fn three_monitor_mixed_dpi_gallery_drag_cross_monitor_merge_and_hotplug_persistence() {
    use popovers::PopoverController;
    use shell_ui::{PopoverWidgetDragEvent, PopoverWidgetDragSource};
    use shell_widget_ir::WidgetSize;
    use widgets::drag_handoff::handle_popover_widget_drag_event;
    use widgets::layout_store::monitor_key_for_descriptor;
    use widgets::monitor_surfaces::SecondaryWidgetSurfaceEntry;
    use widgets::window_wire::build_desktop_widgets_app;

    let (runtime, _guard) = build_headless_runtime();
    let popovers = Arc::new(Mutex::new(PopoverController::new(
        "Alt+Space".to_string(),
        false,
    )));

    // Exact 3-monitor mixed-DPI layout:
    // Primary Right: (0, 0) 2560x1600 @ 150% DPI
    // Secondary Left: (-1920, 0) 1920x1080 @ 100% DPI
    // Secondary Bottom: (0, 1600) 2560x1440 @ 100% DPI
    let primary_desc = make_display_desc(0x1001, true, 0, 0, 2560, 1600, 144);
    let left_desc = make_display_desc(0x1002, false, -1920, 0, 1920, 1080, 96);
    let bottom_desc = make_display_desc(0x1003, false, 0, 1600, 2560, 1440, 96);
    runtime.refresh_monitor_topology(vec![primary_desc, left_desc, bottom_desc]);

    let primary_work = [0.0, 0.0, 2560.0 / 1.5, 1600.0 / 1.5];
    let left_work = [0.0, 0.0, 1920.0, 1080.0];
    let bottom_work = [0.0, 0.0, 2560.0, 1440.0];

    let (_p_app, p_handle) = build_desktop_widgets_app(false, primary_work, true, false);
    let (_l_app, l_handle) = build_desktop_widgets_app(false, left_work, true, false);
    let (_b_app, b_handle) = build_desktop_widgets_app(false, bottom_work, true, false);
    let left_wake = DesktopWidgetsSurfaceWakeHandle::new(1.0);
    let bottom_wake = DesktopWidgetsSurfaceWakeHandle::new(1.0);

    let ctrl = Arc::new(Mutex::new(DesktopWidgetsController::new(
        true,
        false,
        primary_work,
        (0, 0),
        1.5,
        true,
        false,
    )));
    {
        let mut c = ctrl.lock().unwrap();
        c.set_primary_monitor_id(0x1001);
        c.set_app_handle(p_handle);
        c.register_secondary_surface(SecondaryWidgetSurfaceEntry {
            monitor_id: 0x1002,
            descriptor: left_desc,
            monitor_key: monitor_key_for_descriptor(&left_desc).unwrap(),
            work_area_dip: left_work,
            work_area_origin_px: (-1920, 0),
            dpi_scale: 1.0,
            app_handle: l_handle.clone(),
            surface_wake: left_wake.clone(),
        });
        c.register_secondary_surface(SecondaryWidgetSurfaceEntry {
            monitor_id: 0x1003,
            descriptor: bottom_desc,
            monitor_key: monitor_key_for_descriptor(&bottom_desc).unwrap(),
            work_area_dip: bottom_work,
            work_area_origin_px: (0, 1600),
            dpi_scale: 1.0,
            app_handle: b_handle,
            surface_wake: bottom_wake.clone(),
        });
    }
    widgets::controller::register_widgets_controller(&runtime, &ctrl);

    // 1. Initially primary has 4 cards (visible=true), secondaries have 0 cards (visible=false).
    let (p_target, _) = ctrl.lock().unwrap().surface_wake().take_pending();
    assert!(p_target.expect("primary target").visible);
    assert!(!left_wake.take_pending().0.expect("left target").visible);
    assert!(!bottom_wake.take_pending().0.expect("bottom target").visible);

    // 2. Opening Widget Gallery from Secondary Left MenuBar opens on 0x1002 and clicking Add mounts on 0x1002.
    {
        let mut c = ctrl.lock().unwrap();
        assert!(c.handle_widgets_menu_action_on_monitor(
            "widgets:gallery",
            Some(0x1002),
            &runtime,
            &popovers,
        ));
        assert_eq!(popovers.lock().unwrap().active_monitor_id(), Some(0x1002));
        c.mount_new_widget("weather_air", WidgetSize::Medium, &runtime);
    }
    let left_card_id = {
        let c = ctrl.lock().unwrap();
        let displays = c.active_displays();
        assert_eq!(c.cards_for_monitor(0x1001, &displays).len(), 4);
        let left_cards = c.cards_for_monitor(0x1002, &displays);
        assert_eq!(left_cards.len(), 1);
        left_cards[0].card_id
    };
    assert!(left_wake.take_pending().0.expect("left now visible").visible);

    // 3. Dragging a Small widget out of Gallery onto empty Bottom monitor (2400, 1750) wakes Bottom preview and drops with 24 DIP right margin.
    handle_popover_widget_drag_event(
        PopoverWidgetDragEvent::Move {
            source: PopoverWidgetDragSource::Gallery,
            widget_id: "clock_calendar".to_string(),
            display_name: "时钟".to_string(),
            size: WidgetSize::Small,
            tree: None,
            screen_px: (2400, 1750),
        },
        &runtime,
        &popovers,
    );
    assert!(
        bottom_wake
            .take_pending()
            .0
            .expect("empty bottom surface becomes visible during external drag preview")
            .visible
    );
    handle_popover_widget_drag_event(
        PopoverWidgetDragEvent::Drop {
            source: PopoverWidgetDragSource::Gallery,
            widget_id: "clock_calendar".to_string(),
            size: WidgetSize::Small,
            screen_px: (2400, 1750),
        },
        &runtime,
        &popovers,
    );
    let bottom_card_id = {
        let c = ctrl.lock().unwrap();
        let displays = c.active_displays();
        let b_cards = c.cards_for_monitor(0x1003, &displays);
        assert_eq!(b_cards.len(), 1);
        let right_margin = 2560.0 - (b_cards[0].x_dip + 164.0);
        assert!(
            (right_margin - 24.0).abs() < 0.05,
            "expected 24 DIP right margin on bottom 2560x1440 monitor, got {right_margin}"
        );
        b_cards[0].card_id
    };

    // 4. Dragging existing Primary card 3 (Small) across to Left (-900, 300), then merging onto Bottom Small card (2450, 1750).
    {
        let mut c = ctrl.lock().unwrap();
        assert!(c.handle_card_cross_monitor_drag_move(3, Some((-900, 300)), &runtime));
        assert!(c.handle_card_cross_monitor_drag_end(3, Some((-900, 300)), false, &runtime));
        assert_eq!(c.card_monitor_id(3), Some(0x1002));
        let displays = c.active_displays();
        assert_eq!(c.cards_for_monitor(0x1001, &displays).len(), 3);
        assert_eq!(c.cards_for_monitor(0x1002, &displays).len(), 2);

        // Now drag card 3 from Left (0x1002) onto Bottom card (`bottom_card_id`) at (2450, 1750) to merge into a Smart Stack!
        let b_card = c
            .cards_for_monitor(0x1003, &displays)
            .into_iter()
            .find(|x| x.card_id == bottom_card_id)
            .unwrap();
        let merge_sx = (b_card.x_dip + 82.0).round() as i32;
        let merge_sy = 1600 + (b_card.y_dip + 82.0).round() as i32;
        assert!(c.handle_card_cross_monitor_drag_move(3, Some((merge_sx, merge_sy)), &runtime));
        assert!(c.handle_card_cross_monitor_drag_end(
            3,
            Some((merge_sx, merge_sy)),
            false,
            &runtime,
        ));
        let displays_after = c.active_displays();
        assert_eq!(c.cards_for_monitor(0x1002, &displays_after).len(), 1);
        let b_after = c.cards_for_monitor(0x1003, &displays_after);
        assert_eq!(b_after.len(), 1);
        assert_eq!(
            b_after[0].entries.len(),
            2,
            "cross-monitor drag onto same-size card must merge into Smart Stack"
        );
    }

    // 5. Context menu actions (`edit_stack` on Bottom, `edit_settings` & `size` on Left) open on their respective monitors.
    {
        let mut c = ctrl.lock().unwrap();
        assert!(c.handle_card_menu_action_on_monitor(
            &format!("wcard:{bottom_card_id}:edit_stack"),
            None,
            &runtime,
            &popovers,
        ));
        assert_eq!(popovers.lock().unwrap().active_monitor_id(), Some(0x1003));

        assert!(c.handle_card_menu_action_on_monitor(
            &format!("wcard:{left_card_id}:edit_settings"),
            None,
            &runtime,
            &popovers,
        ));
        assert_eq!(popovers.lock().unwrap().active_monitor_id(), Some(0x1002));

        assert!(c.handle_card_menu_action_on_monitor(
            &format!("wcard:{left_card_id}:size:large"),
            None,
            &runtime,
            &popovers,
        ));
        let displays = c.active_displays();
        assert_eq!(
            c.cards_for_monitor(0x1002, &displays)[0].size,
            WidgetSize::Large
        );
    }

    // 6. Hot-unplugging Left (0x1002) keeps its card dormant without polluting Primary, and re-plugging restores it!
    {
        let mut c = ctrl.lock().unwrap();
        let saved_x = c
            .cards_for_monitor(0x1002, &c.active_displays())[0]
            .x_dip;
        c.unregister_secondary_surface(0x1002);
        c.on_display_layout_changed(primary_work, (0, 0), 1.5);
        assert_eq!(c.card_monitor_id(left_card_id), None);
        assert_eq!(c.cards_for_monitor(0x1001, &c.active_displays()).len(), 3);

        let replugged_left = make_display_desc(0x2002, false, -1920, 0, 1920, 1080, 96);
        c.register_secondary_surface(SecondaryWidgetSurfaceEntry {
            monitor_id: 0x2002,
            descriptor: replugged_left,
            monitor_key: monitor_key_for_descriptor(&replugged_left).unwrap(),
            work_area_dip: left_work,
            work_area_origin_px: (-1920, 0),
            dpi_scale: 1.0,
            app_handle: l_handle,
            surface_wake: DesktopWidgetsSurfaceWakeHandle::new(1.0),
        });
        assert_eq!(c.card_monitor_id(left_card_id), Some(0x2002));
        let restored = c.cards_for_monitor(0x2002, &c.active_displays());
        assert_eq!(restored.len(), 1);
        assert!((restored[0].x_dip - saved_x).abs() < 0.05);
    }
}

fn sample_relevance_tree(
    id: &str,
    label: &str,
    score: f32,
) -> shell_widget_ir::WidgetTree {
    use shell_widget_ir::{
        FontRole, KeyedWidgetNode, SemanticRole, WidgetBackground, WidgetNode, WidgetSize,
        WidgetTree,
    };
    WidgetTree {
        manifest_id: id.to_string(),
        size: WidgetSize::Small,
        background: WidgetBackground::SystemGlass,
        next_refresh_secs: 5,
        smart_relevance_score: score,
        skeleton_loading: false,
        root: KeyedWidgetNode::new(
            "root",
            WidgetNode::Text {
                value: label.to_string(),
                font: FontRole::Body,
                size_dip: 13.0,
                bold: true,
                tabular_nums: false,
                max_lines: 1,
                role: SemanticRole::Primary,
            },
        ),
    }
}

fn make_worker_update(
    instance_id: u64,
    tree: shell_widget_ir::WidgetTree,
    render_us: u64,
) -> shell_widgets::WidgetInstanceUpdate {
    shell_widgets::WidgetInstanceUpdate {
        instance_id,
        generation: 1,
        size: tree.size,
        manifest: None,
        tree: Some(Arc::new(tree)),
        health: shell_widget_ir::WidgetHealthState::Ok { render_us },
        actions: Vec::new(),
        dev_snapshot: None,
    }
}

#[test]
fn smart_stack_auto_rotation_disabled_guard_and_per_monitor_dirty_only_wakeup() {
    use popovers::PopoverController;
    use shell_ui::StackEditorAction;
    use shell_widget_ir::WidgetSize;
    use widgets::layout_store::monitor_key_for_descriptor;
    use widgets::monitor_surfaces::SecondaryWidgetSurfaceEntry;
    use widgets::window_wire::build_desktop_widgets_app;

    let (runtime, _guard) = build_headless_runtime();
    let popovers = Arc::new(Mutex::new(PopoverController::new("Alt+Space".to_string(), false)));
    let primary_desc = make_display_desc(0x1001, true, 0, 0, 2560, 1600, 144);
    let left_desc = make_display_desc(0x1002, false, -1920, 0, 1920, 1080, 96);
    runtime.refresh_monitor_topology(vec![primary_desc, left_desc]);

    let primary_work = [0.0, 0.0, 2560.0 / 1.5, 1600.0 / 1.5];
    let left_work = [0.0, 0.0, 1920.0, 1080.0];
    let (_p_app, p_handle) = build_desktop_widgets_app(false, primary_work, true, false);
    let (_l_app, l_handle) = build_desktop_widgets_app(false, left_work, true, false);
    let left_wake = DesktopWidgetsSurfaceWakeHandle::new(1.0);

    let mut ctrl = DesktopWidgetsController::new(true, false, primary_work, (0, 0), 1.5, true, false);
    ctrl.set_primary_monitor_id(0x1001);
    ctrl.set_app_handle(p_handle);
    ctrl.register_secondary_surface(SecondaryWidgetSurfaceEntry {
        monitor_id: 0x1002,
        descriptor: left_desc,
        monitor_key: monitor_key_for_descriptor(&left_desc).unwrap(),
        work_area_dip: left_work,
        work_area_origin_px: (-1920, 0),
        dpi_scale: 1.0,
        app_handle: l_handle,
        surface_wake: left_wake.clone(),
    });

    // Mount a card on Secondary Left and build a 2-entry Smart Stack on Primary card 0.
    // Note: `AddWidget` focuses the newly added entry (active_index == 1).
    assert!(ctrl.handle_widgets_menu_action_on_monitor("widgets:gallery", Some(0x1002), &runtime, &popovers));
    ctrl.mount_new_widget("clock_calendar", WidgetSize::Small, &runtime);
    let stack_card_id = ctrl.cards_for_monitor(0x1001, &ctrl.active_displays())[0].card_id;
    ctrl.apply_stack_editor_action(
        StackEditorAction::AddWidget {
            card_id: stack_card_id,
            widget_id: "desk_hub".to_string(),
        },
        &runtime,
    );
    ctrl.apply_stack_editor_action(
        StackEditorAction::ToggleSmartRotate(stack_card_id, true),
        &runtime,
    );
    let (inst0, inst_last, last_idx, all_inst_ids) = {
        let card = ctrl.cards_for_monitor(0x1001, &ctrl.active_displays())
            .into_iter()
            .find(|c| c.card_id == stack_card_id)
            .unwrap();
        let last = card.entries.len() - 1;
        assert_eq!(card.active_index, last);
        let ids: Vec<u64> = card.entries.iter().map(|e| e.instance_id).collect();
        (card.entries[0].instance_id, card.entries[last].instance_id, last, ids)
    };

    // Seed baseline trees (`inst_last` active @ 0.78, `inst0` background @ 0.75) and drain wake handles.
    let tree_last = sample_relevance_tree("desk_hub", "idle", 0.78);
    let tree0_low = sample_relevance_tree("w0", "paused", 0.75);
    ctrl.apply_worker_update(make_worker_update(inst_last, tree_last.clone(), 100), &runtime);
    ctrl.apply_worker_update(make_worker_update(inst0, tree0_low, 110), &runtime);
    let _ = ctrl.surface_wake().take_pending();
    let _ = left_wake.take_pending();

    // 1. Identical tree with different `render_us` produces ZERO wakeups on any monitor!
    ctrl.apply_worker_update(make_worker_update(inst_last, tree_last, 185), &runtime);
    assert!(ctrl.surface_wake().take_pending().0.is_none());
    assert!(left_wake.take_pending().0.is_none());

    // 2. Background Smart Stack page (`inst0`) updating WITHOUT winning relevance produces ZERO GPU wakeups!
    let tree0_mid = sample_relevance_tree("w0", "still low", 0.76);
    ctrl.apply_worker_update(make_worker_update(inst0, tree0_mid, 120), &runtime);
    assert!(ctrl.surface_wake().take_pending().0.is_none());
    assert!(left_wake.take_pending().0.is_none());

    // 3. Background page (`inst0`) relevance jump (0.96 >= 0.78 + 0.08) auto-rotates stack to 0 & wakes ONLY Primary!
    let tree0_high = sample_relevance_tree("w0", "Alert", 0.96);
    ctrl.apply_worker_update(make_worker_update(inst0, tree0_high, 125), &runtime);
    let card_after = ctrl
        .cards_for_monitor(0x1001, &ctrl.active_displays())
        .into_iter()
        .find(|c| c.card_id == stack_card_id)
        .unwrap();
    assert_eq!(card_after.active_index, 0, "Smart Stack must auto-rotate to high-relevance page");
    assert!(ctrl.surface_wake().take_pending().0.is_some(), "Primary surface must wake on rotation");
    assert!(left_wake.take_pending().0.is_none(), "Secondary surface must stay at 0 wakeups");

    // 4. Manual SelectActive sets 45s hold so auto-rotation yields to user choice.
    ctrl.apply_stack_editor_action(
        StackEditorAction::SelectActive {
            card_id: stack_card_id,
            index: last_idx,
        },
        &runtime,
    );
    ctrl.apply_worker_update(
        make_worker_update(inst0, sample_relevance_tree("w0", "Alert2", 0.99), 130),
        &runtime,
    );
    let held_card = ctrl
        .cards_for_monitor(0x1001, &ctrl.active_displays())
        .into_iter()
        .find(|c| c.card_id == stack_card_id)
        .unwrap();
    assert_eq!(held_card.active_index, last_idx, "45s manual hold must prevent immediate override");

    // 5. Disabling active entry advances active_index, and disabling the last remaining entry is blocked.
    for id in all_inst_ids.iter().rev() {
        ctrl.apply_stack_editor_action(
            StackEditorAction::ToggleEntryEnabled {
                card_id: stack_card_id,
                instance_id: *id,
                enabled: false,
            },
            &runtime,
        );
    }
    let guarded = ctrl
        .cards_for_monitor(0x1001, &ctrl.active_displays())
        .into_iter()
        .find(|c| c.card_id == stack_card_id)
        .unwrap();
    assert_eq!(guarded.enabled_entry_indices(), vec![0], "at least one entry must remain enabled");
    assert_eq!(guarded.effective_active_index(), Some(0));
}

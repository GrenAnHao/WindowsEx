//! Rune `WindowSpec`, `WindowOptions`, headless snapshot scenes, and interactive UI callback
//! wiring for the transparent `desktop_widgets` GPU window.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use rune::{AnyWindowSpec, App, AppHandle, AppSpec, WindowOptions, WindowSpec};
use shell_compositor::{
    DesktopWidgetsSurfaceController, DesktopWidgetsSurfaceWakeHandle, PopoverAnchor,
};
use shell_ui::widget_renderer::{
    DesktopWidgetCardView, DesktopWidgetItemView, DesktopWidgetsCallbacks, DesktopWidgetsState,
    WidgetGalleryTemplate, desktop_widgets_poll, desktop_widgets_view,
};
use shell_ui::{
    MENUBAR_HEIGHT_DIP, NotificationCenterState, NotificationItemView, PopoverContent,
    PopoverState, StackEditorEntryView, StackEditorState, UiLocale, WidgetDevInspectorState,
    WidgetGalleryActiveDrag, WidgetGalleryMode, WidgetGallerySizeFilter, WidgetGalleryState,
    WidgetInspectorTab, WidgetSettingsCityItem, WidgetSettingsState,
};
use shell_widget_ir::{WidgetDevAction, WidgetHealthState, WidgetSize, WidgetTree};
use shell_widgets::{
    BatteryDeviceTelemetry, HostLogBuffer, HostTelemetrySnapshot, SandboxEvalRequest,
    SwrNetService, WidgetKvStore, WidgetLocale, builtin_widgets, compile_widget_source,
    eval_widget_sandboxed, find_builtin_source, format_date_label, format_weekday_label,
    localize_builtin_widget_meta, localize_city_name,
};

use crate::popovers::{ActivePopoverSource, PopoverController};
use crate::state::ShellRuntime;

use super::actions::show_popover_content_safe;
use super::controller::{
    DesktopWidgetsController, default_item_view_with_locale, localized_widget_display_name,
    register_widgets_controller,
};
use super::layout_store::default_first_boot_layout;

fn default_widget_state() -> DesktopWidgetsState {
    DesktopWidgetsState::new([0.0, 0.0, 1280.0, 800.0], true, false)
}

/// Builds Win32 bottom-most transparent `WindowOptions` for the desktop widget canvas.
pub fn shell_desktop_widgets_window_options(
    pos_px: (i32, i32),
    size_px: Option<(u32, u32)>,
) -> WindowOptions {
    let mut opts = WindowOptions::default()
        .transparent(true)
        .borderless(true)
        .resizable(false)
        .always_on_top(false)
        .min_size((0.0, 0.0))
        .windows(|w| {
            w.no_activate(true)
                .tool_window(true)
                .composition_topmost(true)
        })
        .position(pos_px);
    if let Some(sz) = size_px {
        opts = opts.physical_size(sz);
    }
    opts
}

/// Constructs the Rune `App<DesktopWidgetsState>` with live polling and headless snapshot scenes.
pub fn build_desktop_widgets_app(
    dev_mode: bool,
    work_area_dip: [f32; 4],
    dark: bool,
    reduce_transparency: bool,
) -> (App<DesktopWidgetsState>, AppHandle<DesktopWidgetsState>) {
    let app_spec = AppSpec {
        scenes: &[
            ("dark", scene_dark),
            ("light", scene_light),
            ("reduce_transparency", scene_reduce_transparency),
            ("dark-en", scene_dark_en),
            ("dev_wireframe", scene_dev_wireframe),
            ("skeleton_dark", scene_skeleton_dark),
            ("skeleton_light", scene_skeleton_light),
            ("skeleton_rt", scene_skeleton_rt),
        ],
        poll: Some(desktop_widgets_poll),
        ..AppSpec::new(
            "Rune Desktop Widgets",
            (work_area_dip[2].max(800.0), work_area_dip[3].max(600.0)),
            default_widget_state,
            desktop_widgets_view,
        )
    };
    let app = App::new(app_spec)
        .compositor(macos_optical::OpticalCompositor::new())
        .frame_latency(1)
        .init(move || {
            let mut st = DesktopWidgetsState::new(work_area_dip, dark, reduce_transparency);
            st.dev_mode = dev_mode;
            st
        });
    let handle = app.handle();
    (app, handle)
}

/// Attaches HWND creation, DPI tracking, and frame-drawn DComp backdrop synchronization.
pub fn build_desktop_widgets_window_spec(
    is_headless: bool,
    use_layout_px: bool,
    mut app: App<DesktopWidgetsState>,
    runtime: &Arc<ShellRuntime>,
    controller: &Arc<Mutex<DesktopWidgetsController>>,
    extract_hwnd: fn(&rune::WindowHandle) -> Option<isize>,
) -> AnyWindowSpec {
    let surface_slot: Arc<Mutex<Option<DesktopWidgetsSurfaceController>>> =
        Arc::new(Mutex::new(None));
    let surface_wake = controller
        .lock()
        .map(|c| c.surface_wake())
        .unwrap_or_else(|_| DesktopWidgetsSurfaceWakeHandle::new(1.0));

    if !is_headless {
        let ctrl_drawn = Arc::clone(controller);
        let slot_drawn = Arc::clone(&surface_slot);
        let wake_drawn = surface_wake.clone();
        app = app.on_frame_drawn(move |rt| {
            DesktopWidgetsController::handle_desktop_widgets_frame_drawn(
                rt,
                &ctrl_drawn,
                &slot_drawn,
                &wake_drawn,
            );
        });
    }

    let (origin_px, win_rect_px) = if let Ok(ctrl) = controller.lock() {
        (ctrl.work_area_origin_px, ctrl.work_area_window_rect_px())
    } else {
        ((0, 0), shell_compositor::RectPx::new(0, 0, 1280, 800))
    };
    let size_px = (
        win_rect_px.width().max(1) as u32,
        win_rect_px.height().max(1) as u32,
    );

    let rt_created = Arc::clone(runtime);
    let ctrl_created = Arc::clone(controller);
    let slot_created = Arc::clone(&surface_slot);
    let wake_created = surface_wake;
    WindowSpec::from_app("desktop_widgets", app)
        .options(shell_desktop_widgets_window_options(
            origin_px,
            use_layout_px.then_some(size_px),
        ))
        .on_created(move |handle| {
            if !is_headless && let Some(hwnd) = extract_hwnd(&handle) {
                DesktopWidgetsController::attach_desktop_widgets_surface_on_ui_thread(
                    hwnd,
                    &rt_created,
                    &ctrl_created,
                    &slot_created,
                    &wake_created,
                );
            }
        })
        .boxed()
}

/// Initializes desktop widgets `App`, `AppHandle`, and `DesktopWidgetsController` for `ShellSurfaceApps`.
pub fn init_desktop_widgets_surface(
    is_headless: bool,
    is_virtual_desktop: bool,
    dev_mode: bool,
    layout: crate::layout::ShellWindowLayout,
    runtime: &Arc<ShellRuntime>,
) -> (
    App<DesktopWidgetsState>,
    AppHandle<DesktopWidgetsState>,
    Arc<Mutex<DesktopWidgetsController>>,
) {
    let scale = (layout.scale as f32).max(0.5);
    let work_area_dip = [
        0.0,
        0.0,
        (layout.monitor_size_px.0 as f32 / scale).max(800.0),
        (layout.monitor_size_px.1 as f32 / scale).max(600.0),
    ];
    let dark = runtime.effective_dark_theme();
    let rt_trans = runtime.effective_reduce_transparency();
    let ctrl = Arc::new(Mutex::new(DesktopWidgetsController::new(
        is_headless,
        dev_mode,
        work_area_dip,
        layout.monitor_origin,
        scale,
        dark,
        rt_trans,
    )));
    let (app, handle) = build_desktop_widgets_app(dev_mode, work_area_dip, dark, rt_trans);
    if !is_headless {
        if let Ok(mut c) = ctrl.lock() {
            c.locale = runtime.locale();
            c.rebuild_views_from_layout();
            c.set_app_handle(handle.clone());
            runtime.set_widget_summary(c.build_runtime_summary());
        }
        register_widgets_controller(runtime, &ctrl);
    } else if is_virtual_desktop {
        if let Ok(mut c) = ctrl.lock() {
            c.seed_virtual_desktop(dev_mode, handle.clone(), runtime);
        }
        register_widgets_controller(runtime, &ctrl);
    }
    (app, handle, ctrl)
}

/// Wires pointer drag, Smart Stack paging, context menus, and Dev Mode callbacks to the controller.
pub fn build_desktop_widgets_callbacks(
    runtime: Arc<ShellRuntime>,
    controller: Arc<Mutex<DesktopWidgetsController>>,
    popovers: Arc<Mutex<PopoverController>>,
) -> DesktopWidgetsCallbacks {
    let ctrl_node = Arc::clone(&controller);
    let on_node_action = Some(Arc::new(move |token| {
        let _stage = crate::watchdog::enter_ui_stage(crate::watchdog::UiStage::WindowLifecycle);
        if let Ok(ctrl) = ctrl_node.lock() {
            ctrl.invoke_callback(token);
        }
    }) as Arc<dyn Fn(shell_widget_ir::CallbackToken) + Send + Sync>);

    let ctrl_page = Arc::clone(&controller);
    let on_select_stack_page = Some(Arc::new(move |card_id, page_idx| {
        let _stage = crate::watchdog::enter_ui_stage(crate::watchdog::UiStage::WindowLifecycle);
        if let Ok(mut ctrl) = ctrl_page.lock() {
            ctrl.select_stack_page(card_id, page_idx);
        }
    }) as Arc<dyn Fn(u64, usize) + Send + Sync>);

    let ctrl_move = Arc::clone(&controller);
    let on_commit_card_move = Some(Arc::new(move |card_id, x, y, merge_target| {
        let _stage = crate::watchdog::enter_ui_stage(crate::watchdog::UiStage::WindowLifecycle);
        if let Ok(mut ctrl) = ctrl_move.lock() {
            ctrl.commit_card_move(card_id, x, y, merge_target);
        }
    }) as shell_ui::widget_renderer::WidgetMoveCommitCallback);

    let ctrl_ctx = Arc::clone(&controller);
    let rt_ctx = Arc::clone(&runtime);
    let pop_ctx = Arc::clone(&popovers);
    let on_open_context_menu = Some(Arc::new(move |card_id, x_dip: f32, y_dip: f32| {
        let _stage = crate::watchdog::enter_ui_stage(crate::watchdog::UiStage::WindowLifecycle);
        let locale = rt_ctx.locale();
        let content_opt = ctrl_ctx
            .lock()
            .ok()
            .and_then(|c| c.build_context_menu_for_card(card_id, locale));
        if let Some(content) = content_opt {
            let anchor = PopoverAnchor::BelowMenuBar {
                anchor_x_dip: x_dip.max(8.0),
                menubar_height_dip: y_dip.max(MENUBAR_HEIGHT_DIP),
            };
            show_popover_content_safe(
                ActivePopoverSource::WidgetCardMenu(card_id),
                anchor,
                content,
                &rt_ctx,
                &pop_ctx,
            );
        }
    }) as shell_ui::widget_renderer::WidgetContextMenuCallback);

    let ctrl_insp = Arc::clone(&controller);
    let rt_insp = Arc::clone(&runtime);
    let pop_insp = Arc::clone(&popovers);
    let on_open_inspector = Some(Arc::new(move |inst_id: u64| {
        let _stage = crate::watchdog::enter_ui_stage(crate::watchdog::UiStage::WindowLifecycle);
        let payload = ctrl_insp.lock().ok().and_then(|c| {
            c.dev_snapshot_for(inst_id)
                .map(|snap| (snap, c.wireframe_on, c.centered_anchor_for(440.0)))
        });
        if let Some((snapshot, wireframe_on, anchor)) = payload {
            let content = shell_ui::PopoverContent::WidgetInspector(WidgetDevInspectorState {
                snapshot,
                active_tab: WidgetInspectorTab::Diagnostics,
                wireframe_on,
                locale: rt_insp.locale(),
            });
            show_popover_content_safe(
                ActivePopoverSource::WidgetInspector(inst_id),
                anchor,
                content,
                &rt_insp,
                &pop_insp,
            );
        }
    }) as Arc<dyn Fn(u64) + Send + Sync>);

    let ctrl_retry = Arc::clone(&controller);
    let rt_retry = Arc::clone(&runtime);
    let on_retry_instance = Some(Arc::new(move |inst_id: u64| {
        let _stage = crate::watchdog::enter_ui_stage(crate::watchdog::UiStage::WindowLifecycle);
        if let Ok(mut ctrl) = ctrl_retry.lock() {
            ctrl.apply_dev_action(WidgetDevAction::ReloadScript(inst_id), &rt_retry);
        }
    }) as Arc<dyn Fn(u64) + Send + Sync>);

    DesktopWidgetsCallbacks {
        on_node_action,
        on_select_stack_page,
        on_commit_card_move,
        on_open_context_menu,
        on_open_inspector,
        on_retry_instance,
    }
}

fn scene_dark(st: &mut DesktopWidgetsState) {
    populate_scene_state(st, true, false, false, false, UiLocale::ZhCn);
}

fn scene_light(st: &mut DesktopWidgetsState) {
    populate_scene_state(st, false, false, false, false, UiLocale::ZhCn);
}

fn scene_reduce_transparency(st: &mut DesktopWidgetsState) {
    populate_scene_state(st, true, true, false, false, UiLocale::ZhCn);
}

fn scene_dark_en(st: &mut DesktopWidgetsState) {
    populate_scene_state(st, true, false, false, false, UiLocale::EnUs);
}

fn scene_dev_wireframe(st: &mut DesktopWidgetsState) {
    populate_scene_state(st, true, false, true, true, UiLocale::ZhCn);
}

fn scene_skeleton_dark(st: &mut DesktopWidgetsState) {
    populate_skeleton_scene_state(st, true, false);
}

fn scene_skeleton_light(st: &mut DesktopWidgetsState) {
    populate_skeleton_scene_state(st, false, false);
}

fn scene_skeleton_rt(st: &mut DesktopWidgetsState) {
    populate_skeleton_scene_state(st, true, true);
}

fn populate_skeleton_scene_state(
    st: &mut DesktopWidgetsState,
    dark: bool,
    reduce_transparency: bool,
) {
    st.dark = dark;
    st.reduce_transparency = reduce_transparency;
    st.desktop_focused = true;
    st.work_area = [0.0, 0.0, 800.0, 440.0];
    st.now_s = 0.4;
    let layout = default_first_boot_layout();
    st.cards = layout
        .cards
        .into_iter()
        .map(|card| {
            let entries = card
                .entries
                .into_iter()
                .map(|item| default_item_view_with_locale(item.instance_id, &item.widget_id, st.locale))
                .collect();
            DesktopWidgetCardView {
                card_id: card.card_id,
                x_dip: card.x_dip,
                y_dip: card.y_dip,
                size: card.size,
                mode_override: None,
                smart_rotate_enabled: card.smart_rotate_enabled,
                active_index: card.active_index,
                entries,
            }
        })
        .collect();
}

fn populate_scene_state(
    st: &mut DesktopWidgetsState,
    dark: bool,
    reduce_transparency: bool,
    dev_mode: bool,
    wireframe_on: bool,
    locale: UiLocale,
) {
    st.dark = dark;
    st.reduce_transparency = reduce_transparency;
    st.dev_mode = dev_mode;
    st.wireframe_on = wireframe_on;
    st.locale = locale;
    st.desktop_focused = true;
    st.work_area = [0.0, 0.0, 800.0, 440.0];
    st.now_s = 1.0;

    // Evaluate all 5 built-in scene scripts on an 8 MiB stack so deep unoptimized debug frames
    // inside `rune::headless` + `rune_script::Context` never hit Windows' 1 MiB main-thread guard.
    let (cards, elements) = std::thread::Builder::new()
        .name("widget-scene-eval".to_string())
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            let cards = build_scene_cards_on_worker(dev_mode, locale);
            let els = if wireframe_on {
                let mut probe = DesktopWidgetsState::new([0.0, 0.0, 800.0, 440.0], dark, reduce_transparency);
                probe.locale = locale;
                probe.desktop_focused = true;
                probe.cards = cards.clone();
                let mut rt = rune::Runtime::new(
                    probe,
                    |s: &DesktopWidgetsState, cx: &mut rune::Cx<DesktopWidgetsState>| {
                        desktop_widgets_view(s, cx)
                    },
                    (800.0, 440.0),
                    rune::Env::new(dark, 1.0),
                );
                rt.frame(0.0);
                rt.elements()
            } else {
                Vec::new()
            };
            (cards, els)
        })
        .ok()
        .and_then(|join_handle| join_handle.join().ok())
        .unwrap_or_default();
    st.cards = cards;
    st.last_elements = elements;
}

pub(super) fn build_scene_cards_on_worker(dev_mode: bool, locale: UiLocale) -> Vec<DesktopWidgetCardView> {
    let layout = default_first_boot_layout();
    let kv = Arc::new(WidgetKvStore::in_memory());
    let net = Arc::new(SwrNetService::new_headless());
    let tel = Arc::new(sample_scene_telemetry_for_locale(locale));
    let log_buf = HostLogBuffer::new(false);

    let mut cards = Vec::with_capacity(layout.cards.len());
    for card in layout.cards {
        let mut entries: Vec<DesktopWidgetItemView> = Vec::with_capacity(card.entries.len());
        for item in card.entries {
            let mut view = default_item_view_with_locale(item.instance_id, &item.widget_id, locale);
            if let Some(src) = find_builtin_source(&item.widget_id)
                && let Ok(compiled) = compile_widget_source(
                    &item.widget_id,
                    &item.widget_id,
                    src,
                    dev_mode,
                    Some(&log_buf),
                )
            {
                let res = eval_widget_sandboxed(SandboxEvalRequest {
                    compiled: &compiled,
                    instance_id: item.instance_id,
                    generation: 1,
                    size: card.size,
                    dev_mode,
                    stress_once: None,
                    telemetry: Arc::clone(&tel),
                    settings: Arc::new(BTreeMap::new()),
                    kv_store: Arc::clone(&kv),
                    net_service: Arc::clone(&net),
                    logs: log_buf.clone(),
                    action_slot: None,
                });
                view.tree = res.tree;
                view.health = WidgetHealthState::Ok {
                    render_us: res.render_us,
                };
            }
            entries.push(view);
        }
        cards.push(DesktopWidgetCardView {
            card_id: card.card_id,
            x_dip: card.x_dip,
            y_dip: card.y_dip,
            size: card.size,
            mode_override: None,
            smart_rotate_enabled: card.smart_rotate_enabled,
            active_index: card.active_index,
            entries,
        });
    }
    cards
}

/// Sample host telemetry localized for `locale` across offline snapshots and `--widget-audit` checks.
pub(crate) fn sample_scene_telemetry_for_locale(locale: UiLocale) -> HostTelemetrySnapshot {
    let wloc = WidgetLocale::from_tag(locale.code());
    HostTelemetrySnapshot {
        year: 2026,
        month: 12,
        day: 10,
        weekday_sun0: 4,
        hour: 10,
        minute: 30,
        second: 37,
        date_label: format_date_label(wloc, 12, 10),
        weekday_label: format_weekday_label(wloc, 4).to_string(),
        time_label: "10:30".to_string(),
        locale: locale.code().to_string(),
        unix_secs: 1_796_902_060,
        cpu_percent: 24,
        ram_percent: 48,
        ram_used_gb: 15.4,
        ram_total_gb: 32.0,
        disk_c_percent: 62,
        disk_c_used_gb: 312.4,
        disk_c_total_gb: 500.0,
        cpu_history: vec![18, 22, 31, 26, 24, 38, 34, 28, 21, 25, 29, 24],
        net_down_kbps: 2400,
        net_up_kbps: 480,
        batteries: vec![
            BatteryDeviceTelemetry {
                name: "MacBook Pro".to_string(),
                kind: "laptop".to_string(),
                percent: 88,
                charging: true,
            },
            BatteryDeviceTelemetry {
                name: "AirPods Pro".to_string(),
                kind: "airpods".to_string(),
                percent: 72,
                charging: false,
            },
        ],
        audio_volume_percent: 64,
        audio_muted: false,
        media_title: "Midnight City".to_string(),
        media_artist: "M83".to_string(),
        media_album: "Hurry Up, We're Dreaming".to_string(),
        media_playing: true,
        media_progress_01: 0.42,
        clipboard_char_count: 28,
        clipboard_preview: "cargo gc clippy --workspace".to_string(),
        clipboard_mime: "text/plain".to_string(),
        clipboard_seq: 1,
        desktop_focused: true,
        location_name: localize_city_name("上海", wloc),
    }
}

pub(super) fn build_scene_accessory_items_on_worker(locale: UiLocale) -> Vec<DesktopWidgetItemView> {
    std::thread::Builder::new()
        .name("nc-widget-scene-eval".to_string())
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            let layout = default_first_boot_layout();
            let kv = Arc::new(WidgetKvStore::in_memory());
            let net = Arc::new(SwrNetService::new_headless());
            let tel = Arc::new(sample_scene_telemetry_for_locale(locale));
            let log_buf = HostLogBuffer::new(false);
            let mut out = Vec::with_capacity(layout.accessory_slots.len());
            for slot in layout.accessory_slots {
                let mut view = default_item_view_with_locale(slot.instance_id, &slot.widget_id, locale);
                if let Some(src) = find_builtin_source(&slot.widget_id)
                    && let Ok(compiled) = compile_widget_source(
                        &slot.widget_id,
                        &slot.widget_id,
                        src,
                        false,
                        Some(&log_buf),
                    )
                {
                    let res = eval_widget_sandboxed(SandboxEvalRequest {
                        compiled: &compiled,
                        instance_id: slot.instance_id,
                        generation: 1,
                        size: WidgetSize::AccRect,
                        dev_mode: false,
                        stress_once: None,
                        telemetry: Arc::clone(&tel),
                        kv_store: Arc::clone(&kv),
                        net_service: Arc::clone(&net),
                        logs: log_buf.clone(),
                        action_slot: None,
                        settings: Arc::default(),
                    });
                    view.tree = res.tree;
                    view.health = WidgetHealthState::Ok {
                        render_us: res.render_us,
                    };
                }
                out.push(view);
            }
            out
        })
        .ok()
        .and_then(|join_handle| join_handle.join().ok())
        .unwrap_or_default()
}

fn apply_nc_widgets_scene(
    state: &mut PopoverState,
    dark: bool,
    reduce_transparency: bool,
    locale: UiLocale,
) {
    state.dark = dark;
    state.set_reduce_transparency(reduce_transparency);
    state.set_locale(locale);
    state.set_shadow_margin_dip(0.0);
    let nc = NotificationCenterState {
        items: vec![
            NotificationItemView {
                id: 101,
                group_key: "electron.app.antigravity".to_string(),
                app_name: "Antigravity".to_string(),
                attribution: String::new(),
                title: "Antigravity".to_string(),
                body: "Agent finished: Rune Mac Shell Plan".to_string(),
                relative_time: "5 分钟前".to_string(),
                icon_key: "app:antigravity".to_string(),
                icon: None,
            },
            NotificationItemView {
                id: 102,
                group_key: "electron.app.antigravity".to_string(),
                app_name: "Antigravity".to_string(),
                attribution: String::new(),
                title: "Antigravity".to_string(),
                body: "Builds & HIG checks ready".to_string(),
                relative_time: "25 分钟前".to_string(),
                icon_key: "app:antigravity".to_string(),
                icon: None,
            },
        ],
        expanded_groups: Vec::new(),
        do_not_disturb: false,
        accessory_widgets: build_scene_accessory_items_on_worker(locale),
        aod_mode: false,
        locale,
    };
    state.open(PopoverContent::NotificationCenter(nc));
    state.snap_open_settled();
}

pub fn popover_scene_nc_widgets_dark(state: &mut PopoverState) {
    apply_nc_widgets_scene(state, true, false, UiLocale::ZhCn);
}

pub fn popover_scene_nc_widgets_light(state: &mut PopoverState) {
    apply_nc_widgets_scene(state, false, false, UiLocale::ZhCn);
}

pub fn popover_scene_nc_widgets_rt(state: &mut PopoverState) {
    apply_nc_widgets_scene(state, true, true, UiLocale::ZhCn);
}

fn apply_widget_settings_scene(
    state: &mut PopoverState,
    dark: bool,
    reduce_transparency: bool,
    locale: UiLocale,
) {
    let wloc = WidgetLocale::from_tag(locale.code());
    state.dark = dark;
    state.set_reduce_transparency(reduce_transparency);
    state.set_locale(locale);
    state.set_shadow_margin_dip(0.0);
    let mut cfg = BTreeMap::new();
    let city_local = localize_city_name("上海", wloc);
    cfg.insert("location_mode".to_string(), "auto".to_string());
    cfg.insert("city".to_string(), city_local.clone());
    cfg.insert("lat".to_string(), "31.2304".to_string());
    cfg.insert("lon".to_string(), "121.4737".to_string());
    cfg.insert("unit".to_string(), "c".to_string());
    cfg.insert("show_details".to_string(), "true".to_string());
    let (display_name, status_hint, res1, res2) = match locale {
        UiLocale::EnUs => (
            "Weather & Air",
            format!("Auto-located: {city_local} (31.23, 121.47)"),
            ("Hangzhou", "Zhejiang · China"),
            ("Tokyo", "Tokyo · Japan"),
        ),
        UiLocale::ZhTw | UiLocale::ZhHk => (
            "天氣與空氣",
            format!("已自動偵測目前位置：{city_local} (31.23, 121.47)"),
            ("杭州", "浙江省 · 中國"),
            ("東京", "東京都 · 日本"),
        ),
        UiLocale::ZhCn => (
            "天气与空气",
            format!("已自动识别当前定位：{city_local} (31.23, 121.47)"),
            ("杭州", "浙江省 · 中国"),
            ("东京", "东京都 · 日本"),
        ),
    };
    state.open(PopoverContent::WidgetSettings(WidgetSettingsState {
        card_id: Some(2),
        instance_id: 103,
        widget_id: "weather_air".to_string(),
        display_name: localized_widget_display_name("weather_air", Some(display_name), locale),
        current_size: WidgetSize::Medium,
        supported_sizes: vec![WidgetSize::Small, WidgetSize::Medium, WidgetSize::Large],
        settings: cfg,
        weather_detecting: false,
        weather_searching: false,
        weather_status_hint: Some(status_hint),
        weather_search_results: vec![
            WidgetSettingsCityItem {
                name: res1.0.to_string(),
                subtitle: res1.1.to_string(),
                lat: 30.2741,
                lon: 120.1551,
            },
            WidgetSettingsCityItem {
                name: res2.0.to_string(),
                subtitle: res2.1.to_string(),
                lat: 35.6762,
                lon: 139.6503,
            },
        ],
        locale,
    }));
    state.snap_open_settled();
}

pub fn popover_scene_widget_settings_dark(state: &mut PopoverState) {
    apply_widget_settings_scene(state, true, false, UiLocale::ZhCn);
}

pub fn popover_scene_widget_settings_light(state: &mut PopoverState) {
    apply_widget_settings_scene(state, false, false, UiLocale::ZhCn);
}

pub fn popover_scene_widget_settings_rt(state: &mut PopoverState) {
    apply_widget_settings_scene(state, true, true, UiLocale::ZhCn);
}

pub fn popover_scene_widget_settings_en(state: &mut PopoverState) {
    apply_widget_settings_scene(state, true, false, UiLocale::EnUs);
}

struct ScenePopoverWidgetData {
    templates: Vec<WidgetGalleryTemplate>,
    preview_cache: BTreeMap<(String, WidgetSize), WidgetTree>,
    stack_entries: Vec<StackEditorEntryView>,
}

fn eval_scene_tree(
    compiled: &shell_widgets::CompiledWidget,
    instance_id: u64,
    size: WidgetSize,
    tel: &Arc<HostTelemetrySnapshot>,
    kv: &Arc<WidgetKvStore>,
    net: &Arc<SwrNetService>,
    logs: &HostLogBuffer,
) -> Option<WidgetTree> {
    eval_widget_sandboxed(SandboxEvalRequest {
        compiled,
        instance_id,
        generation: 1,
        size,
        dev_mode: false,
        stress_once: None,
        telemetry: Arc::clone(tel),
        kv_store: Arc::clone(kv),
        net_service: Arc::clone(net),
        logs: logs.clone(),
        action_slot: None,
        settings: Arc::default(),
    })
    .tree
}

fn build_scene_popover_widget_data(preview_limit: usize, locale: UiLocale) -> ScenePopoverWidgetData {
    std::thread::Builder::new()
        .name("widget-popover-scene-eval".to_string())
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            let kv = Arc::new(WidgetKvStore::in_memory());
            let net = Arc::new(SwrNetService::new_headless());
            let tel = Arc::new(sample_scene_telemetry_for_locale(locale));
            let log_buf = HostLogBuffer::new(false);

            let mut templates = Vec::new();
            let mut preview_cache = BTreeMap::new();
            let mut compiled_map = BTreeMap::new();

            for (idx, spec) in builtin_widgets().iter().enumerate() {
                let Ok(compiled) =
                    compile_widget_source(spec.id, spec.filename, spec.source, false, Some(&log_buf))
                else {
                    continue;
                };
                let desktop_sz = compiled
                    .manifest
                    .supported_sizes
                    .iter()
                    .copied()
                    .find(|s| !s.is_accessory())
                    .unwrap_or(spec.default_size);
                let (display_name, description) =
                    match localize_builtin_widget_meta(spec.id, locale.code()) {
                        Some((n, d)) => (n.to_string(), d.to_string()),
                        None => (
                            compiled.manifest.name.clone(),
                            compiled.manifest.description.clone(),
                        ),
                    };
                templates.push(WidgetGalleryTemplate {
                    widget_id: spec.id.to_string(),
                    display_name,
                    description,
                    category: compiled.manifest.category,
                    supported_sizes: compiled.manifest.supported_sizes.clone(),
                    default_size: spec.default_size,
                    builtin: true,
                });
                if idx < preview_limit
                    && let Some(tree) = eval_scene_tree(
                        &compiled,
                        400 + idx as u64,
                        desktop_sz,
                        &tel,
                        &kv,
                        &net,
                        &log_buf,
                    )
                {
                    preview_cache.insert((spec.id.to_string(), desktop_sz), tree);
                }
                compiled_map.insert(spec.id, compiled);
            }

            let stack_specs = [
                (201_u64, "weather_air"),
                (202_u64, "clock_calendar"),
                (203_u64, "notes_quick"),
            ];
            let mut stack_entries = Vec::with_capacity(stack_specs.len());
            for (inst_id, wid) in stack_specs {
                let tree = compiled_map.get(wid).and_then(|compiled| {
                    eval_scene_tree(compiled, inst_id, WidgetSize::Small, &tel, &kv, &net, &log_buf)
                });
                let manifest_name = compiled_map.get(wid).map(|c| c.manifest.name.as_str());
                stack_entries.push(StackEditorEntryView {
                    instance_id: inst_id,
                    widget_id: wid.to_string(),
                    display_name: localized_widget_display_name(wid, manifest_name, locale),
                    enabled: true,
                    tree,
                });
            }

            ScenePopoverWidgetData {
                templates,
                preview_cache,
                stack_entries,
            }
        })
        .ok()
        .and_then(|join_handle| join_handle.join().ok())
        .unwrap_or(ScenePopoverWidgetData {
            templates: Vec::new(),
            preview_cache: BTreeMap::new(),
            stack_entries: Vec::new(),
        })
}

fn apply_stack_editor_scene(state: &mut PopoverState, dark: bool, reduce_transparency: bool) {
    let data = build_scene_popover_widget_data(0, UiLocale::ZhCn);
    let available_templates = data
        .templates
        .into_iter()
        .filter(|t| t.supported_sizes.contains(&WidgetSize::Small))
        .collect();
    state.dark = dark;
    state.set_reduce_transparency(reduce_transparency);
    state.set_locale(UiLocale::ZhCn);
    state.set_shadow_margin_dip(0.0);
    state.open(PopoverContent::StackEditor(StackEditorState {
        card_id: 1,
        size: WidgetSize::Small,
        smart_rotate: true,
        active_index: 0,
        entries: data.stack_entries,
        available_templates,
        show_add_grid: false,
        drag_active_instance: None,
        drag_offset_dip: [0.0, 0.0],
        drag_outside: false,
        locale: UiLocale::ZhCn,
    }));
    state.snap_stack_editor_scroll(0.0);
    state.snap_open_settled();
}

pub fn popover_scene_stack_editor_dark(state: &mut PopoverState) {
    apply_stack_editor_scene(state, true, false);
}

pub fn popover_scene_stack_editor_light(state: &mut PopoverState) {
    apply_stack_editor_scene(state, false, false);
}

pub fn popover_scene_stack_editor_rt(state: &mut PopoverState) {
    apply_stack_editor_scene(state, true, true);
}

fn apply_widget_gallery_scene(
    state: &mut PopoverState,
    dark: bool,
    reduce_transparency: bool,
    locale: UiLocale,
) {
    let data = build_scene_popover_widget_data(6, locale);
    state.dark = dark;
    state.set_reduce_transparency(reduce_transparency);
    state.set_locale(locale);
    state.set_shadow_margin_dip(0.0);
    state.open(PopoverContent::WidgetGallery(WidgetGalleryState {
        templates: data.templates,
        selected_category: None,
        selected_widget_id: "clock_calendar".to_string(),
        selected_size: WidgetSize::Small,
        preview_tree: None,
        mode: WidgetGalleryMode::BrowseGrid,
        size_filter: WidgetGallerySizeFilter::AllDesktop,
        search_query: String::new(),
        visible_row_range: (0, 2),
        preview_cache: data.preview_cache,
        active_drag: None,
        locale,
    }));
    state.snap_open_settled();
}

pub fn popover_scene_widget_gallery_dark(state: &mut PopoverState) {
    apply_widget_gallery_scene(state, true, false, UiLocale::ZhCn);
}

pub fn popover_scene_widget_gallery_light(state: &mut PopoverState) {
    apply_widget_gallery_scene(state, false, false, UiLocale::ZhCn);
}

pub fn popover_scene_widget_gallery_rt(state: &mut PopoverState) {
    apply_widget_gallery_scene(state, true, true, UiLocale::ZhCn);
}

pub fn popover_scene_widget_gallery_en(state: &mut PopoverState) {
    apply_widget_gallery_scene(state, true, false, UiLocale::EnUs);
}

fn apply_widget_gallery_drag_scene(
    state: &mut PopoverState,
    dark: bool,
    reduce_transparency: bool,
) {
    let data = build_scene_popover_widget_data(6, UiLocale::ZhCn);
    let weather_tree = data
        .preview_cache
        .get(&("weather_air".to_string(), WidgetSize::Small))
        .cloned();
    state.dark = dark;
    state.set_reduce_transparency(reduce_transparency);
    state.set_locale(UiLocale::ZhCn);
    state.set_shadow_margin_dip(0.0);
    state.open(PopoverContent::WidgetGallery(WidgetGalleryState {
        templates: data.templates,
        selected_category: None,
        selected_widget_id: "weather_air".to_string(),
        selected_size: WidgetSize::Small,
        preview_tree: None,
        mode: WidgetGalleryMode::BrowseGrid,
        size_filter: WidgetGallerySizeFilter::AllDesktop,
        search_query: String::new(),
        visible_row_range: (0, 2),
        preview_cache: data.preview_cache,
        active_drag: Some(WidgetGalleryActiveDrag {
            widget_id: "weather_air".to_string(),
            display_name: localized_widget_display_name("weather_air", None, UiLocale::ZhCn),
            size: WidgetSize::Small,
            tree: weather_tree,
            pointer_window_dip: [490.0, 260.0],
            outside: false,
        }),
        locale: UiLocale::ZhCn,
    }));
    state.snap_open_settled();
}

pub fn popover_scene_widget_gallery_drag_dark(state: &mut PopoverState) {
    apply_widget_gallery_drag_scene(state, true, false);
}

pub fn popover_scene_widget_gallery_drag_light(state: &mut PopoverState) {
    apply_widget_gallery_drag_scene(state, false, false);
}

pub fn popover_scene_widget_gallery_drag_rt(state: &mut PopoverState) {
    apply_widget_gallery_drag_scene(state, true, true);
}

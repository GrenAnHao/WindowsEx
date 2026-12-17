//! Rune `WindowSpec`, `WindowOptions`, headless snapshot scenes, and interactive UI callback wiring.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use rune::{AnyWindowSpec, App, AppHandle, AppSpec, WindowOptions, WindowSpec};
use shell_compositor::{DesktopWidgetsSurfaceController, DesktopWidgetsSurfaceWakeHandle};
use shell_ui::widget_renderer::{DesktopWidgetCardView, DesktopWidgetItemView, DesktopWidgetsCallbacks, DesktopWidgetsState, WidgetGalleryTemplate, desktop_widgets_poll, desktop_widgets_view};
use shell_ui::{
    NotificationCenterState, NotificationItemView, PopoverContent, PopoverState, StackEditorEntryView, StackEditorState,
    UiLocale, WidgetGalleryActiveDrag, WidgetGalleryMode, WidgetGallerySizeFilter, WidgetGalleryState, WidgetSettingsCityItem, WidgetSettingsState,
};
use shell_widget_ir::{WidgetHealthState, WidgetSize, WidgetTree};
use shell_widgets::{BatteryDeviceTelemetry, HostLogBuffer, HostTelemetrySnapshot, SwrNetService, WidgetKvStore, WidgetLocale, format_date_label, format_weekday_label, localize_city_name};

use crate::popovers::PopoverController;
use crate::state::ShellRuntime;

use super::controller::{DesktopWidgetsController, default_item_view_with_locale, localized_widget_display_name, register_widgets_controller};
use super::frame_sync::{DesktopWidgetsFrameDrawnCache, handle_desktop_widgets_frame_drawn_cached};
use super::layout_store::default_first_boot_layout;
use super::popover_routing::build_desktop_widgets_callbacks_for_monitor;
use super::smart_stack::{collect_cached_builtin_templates, eval_builtin_headless_tree};

#[path = "desk_hub_scene.rs"]
mod desk_hub_scene;

fn default_widget_state() -> DesktopWidgetsState { DesktopWidgetsState::new([0.0, 0.0, 1280.0, 800.0], true, false) }

fn spawn_eval_thread<T: Send + 'static>(name: &str, f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    std::thread::Builder::new().name(name.into()).stack_size(8 * 1024 * 1024).spawn(f).ok().and_then(|jh| jh.join().ok())
}

pub(super) struct SceneEvalEnv { pub tel: Arc<HostTelemetrySnapshot>, pub kv: Arc<WidgetKvStore>, pub net: Arc<SwrNetService>, pub logs: HostLogBuffer, pub locale: UiLocale }

impl SceneEvalEnv {
    pub(super) fn new(locale: UiLocale, dark: bool, rt: bool, monday_override: bool) -> Self {
        let mut base_tel = sample_scene_telemetry_for_locale(locale);
        if monday_override { base_tel.weekday_sun0 = 1; }
        (base_tel.dark_mode, base_tel.reduce_transparency) = (dark, rt);
        Self { tel: Arc::new(base_tel), kv: Arc::new(WidgetKvStore::in_memory()), net: Arc::new(SwrNetService::new_headless()), logs: HostLogBuffer::new(false), locale }
    }
}

pub(super) fn eval_scene_entry(widget_id: &str, instance_id: u64, size: WidgetSize, dev_mode: bool, settings: Arc<BTreeMap<String, String>>, env: &SceneEvalEnv) -> DesktopWidgetItemView {
    let mut view = default_item_view_with_locale(instance_id, widget_id, env.locale);
    if let Some(res) = eval_builtin_headless_tree(widget_id, instance_id, size, dev_mode, Arc::clone(&env.tel), settings, Arc::clone(&env.kv), Arc::clone(&env.net), env.logs.clone()) {
        (view.tree, view.health) = (res.tree.map(Arc::new), WidgetHealthState::Ok { render_us: res.render_us });
    }
    view
}

pub fn shell_desktop_widgets_window_options(pos_px: (i32, i32), size_px: Option<(u32, u32)>) -> WindowOptions {
    let opts = WindowOptions::default().transparent(true).borderless(true).resizable(false).always_on_top(false)
        .min_size((0.0, 0.0)).windows(|w| w.no_activate(true).tool_window(true).composition_topmost(true)).position(pos_px);
    if let Some(sz) = size_px { opts.physical_size(sz) } else { opts }
}

pub fn build_desktop_widgets_app(dev_mode: bool, work_area_dip: [f32; 4], dark: bool, reduce_transparency: bool) -> (App<DesktopWidgetsState>, AppHandle<DesktopWidgetsState>) {
    let app_spec = AppSpec {
        scenes: &[
            ("dark", scene_dark), ("light", scene_light), ("reduce_transparency", scene_reduce_transparency), ("dark-en", scene_dark_en),
            ("desk-hub-dark", desk_hub_scene::scene_desk_hub_dark), ("desk-hub-light", desk_hub_scene::scene_desk_hub_light), ("desk-hub-rt", desk_hub_scene::scene_desk_hub_rt),
            ("widgets-v2-dark", desk_hub_scene::scene_widgets_v2_dark), ("widgets-v2-light", desk_hub_scene::scene_widgets_v2_light), ("widgets-v2-rt", desk_hub_scene::scene_widgets_v2_rt),
            ("dev_wireframe", scene_dev_wireframe), ("skeleton_dark", scene_skeleton_dark), ("skeleton_light", scene_skeleton_light), ("skeleton_rt", scene_skeleton_rt),
        ],
        poll: Some(desktop_widgets_poll),
        ..AppSpec::new("Rune Desktop Widgets", (work_area_dip[2].max(180.0), work_area_dip[3].max(180.0)), default_widget_state, desktop_widgets_view)
    };
    let app = App::new(app_spec).frame_latency(1).init(move || {
        let mut st = DesktopWidgetsState::new(work_area_dip, dark, reduce_transparency);
        st.dev_mode = dev_mode;
        st
    });
    let handle = app.handle();
    (app, handle)
}

pub fn build_desktop_widgets_window_spec(
    is_headless: bool, use_layout_px: bool, mut app: App<DesktopWidgetsState>,
    runtime: &Arc<ShellRuntime>, controller: &Arc<Mutex<DesktopWidgetsController>>, extract_hwnd: fn(&rune::WindowHandle) -> Option<isize>,
) -> AnyWindowSpec {
    let surface_slot: Arc<Mutex<Option<DesktopWidgetsSurfaceController>>> = Arc::new(Mutex::new(None));
    let surface_wake = controller.lock().map(|c| c.surface_wake()).unwrap_or_else(|_| DesktopWidgetsSurfaceWakeHandle::new(1.0));
    if !is_headless {
        let (ctrl_d, slot_d, wake_d, cache_d) = (Arc::clone(controller), Arc::clone(&surface_slot), surface_wake.clone(), Arc::new(Mutex::new(DesktopWidgetsFrameDrawnCache::default())));
        app = app.on_frame_drawn(move |rt| { handle_desktop_widgets_frame_drawn_cached(rt, &ctrl_d, &slot_d, &wake_d, &cache_d); });
    }
    let (origin_px, win_rect_px) = controller.lock().map_or_else(|_| ((0, 0), shell_compositor::RectPx::new(0, 0, 1280, 800)), |c| (c.work_area_origin_px, c.work_area_window_rect_px()));
    let size_px = (win_rect_px.width().max(1) as u32, win_rect_px.height().max(1) as u32);
    let (rt_c, ctrl_c, slot_c, wake_c) = (Arc::clone(runtime), Arc::clone(controller), Arc::clone(&surface_slot), surface_wake);
    WindowSpec::from_app("desktop_widgets", app)
        .options(shell_desktop_widgets_window_options(origin_px, use_layout_px.then_some(size_px)))
        .on_created(move |handle| if !is_headless && let Some(hwnd) = extract_hwnd(&handle) {
            DesktopWidgetsController::attach_desktop_widgets_surface_on_ui_thread(hwnd, &rt_c, &ctrl_c, &slot_c, &wake_c);
        }).boxed()
}

pub fn init_desktop_widgets_surface(
    is_headless: bool, is_virtual_desktop: bool, dev_mode: bool, layout: crate::layout::ShellWindowLayout, runtime: &Arc<ShellRuntime>,
) -> (App<DesktopWidgetsState>, AppHandle<DesktopWidgetsState>, Arc<Mutex<DesktopWidgetsController>>) {
    let scale = (layout.scale as f32).max(0.5);
    let work_area_dip = [0.0, 0.0, (layout.monitor_size_px.0 as f32 / scale).max(180.0), (layout.monitor_size_px.1 as f32 / scale).max(180.0)];
    let (dark, rt_trans) = (runtime.effective_dark_theme(), runtime.effective_reduce_transparency());
    let ctrl = Arc::new(Mutex::new(DesktopWidgetsController::new(is_headless, dev_mode, work_area_dip, layout.monitor_origin, scale, dark, rt_trans)));
    let (app, handle) = build_desktop_widgets_app(dev_mode, work_area_dip, dark, rt_trans);
    if !is_headless {
        if let Ok(mut c) = ctrl.lock() {
            c.locale = runtime.locale(); c.set_primary_monitor_id(runtime.primary_monitor_id());
            c.rebuild_views_from_layout(); c.set_app_handle(handle.clone());
            runtime.set_widget_summary(c.build_runtime_summary());
        }
        register_widgets_controller(runtime, &ctrl);
    } else if is_virtual_desktop {
        if let Ok(mut c) = ctrl.lock() { c.seed_virtual_desktop(dev_mode, handle.clone(), runtime); }
        register_widgets_controller(runtime, &ctrl);
    }
    (app, handle, ctrl)
}

pub fn build_desktop_widgets_callbacks(runtime: Arc<ShellRuntime>, controller: Arc<Mutex<DesktopWidgetsController>>, popovers: Arc<Mutex<PopoverController>>) -> DesktopWidgetsCallbacks {
    build_desktop_widgets_callbacks_for_monitor(None, runtime, controller, popovers)
}

fn scene_dark(st: &mut DesktopWidgetsState) { populate_scene_state(st, true, false, false, false, UiLocale::ZhCn); }
fn scene_light(st: &mut DesktopWidgetsState) { populate_scene_state(st, false, false, false, false, UiLocale::ZhCn); }
fn scene_reduce_transparency(st: &mut DesktopWidgetsState) { populate_scene_state(st, true, true, false, false, UiLocale::ZhCn); }
fn scene_dark_en(st: &mut DesktopWidgetsState) { populate_scene_state(st, true, false, false, false, UiLocale::EnUs); }
fn scene_dev_wireframe(st: &mut DesktopWidgetsState) { populate_scene_state(st, true, false, true, true, UiLocale::ZhCn); }
fn scene_skeleton_dark(st: &mut DesktopWidgetsState) { populate_skeleton_scene_state(st, true, false); }
fn scene_skeleton_light(st: &mut DesktopWidgetsState) { populate_skeleton_scene_state(st, false, false); }
fn scene_skeleton_rt(st: &mut DesktopWidgetsState) { populate_skeleton_scene_state(st, true, true); }

fn populate_skeleton_scene_state(st: &mut DesktopWidgetsState, dark: bool, reduce_transparency: bool) {
    (st.dark, st.reduce_transparency, st.desktop_focused, st.work_area, st.now_s) = (dark, reduce_transparency, true, [0.0, 0.0, 800.0, 440.0], 0.4);
    st.cards = default_first_boot_layout().cards.into_iter().map(|card| DesktopWidgetCardView {
        card_id: card.card_id, x_dip: card.x_dip, y_dip: card.y_dip, size: card.size, mode_override: None,
        smart_rotate_enabled: card.smart_rotate_enabled, active_index: card.active_index,
        entries: card.entries.into_iter().map(|i| default_item_view_with_locale(i.instance_id, &i.widget_id, st.locale)).collect(),
    }).collect();
}

fn populate_scene_state(st: &mut DesktopWidgetsState, dark: bool, reduce_transparency: bool, dev_mode: bool, wireframe_on: bool, locale: UiLocale) {
    (st.dark, st.reduce_transparency, st.dev_mode, st.wireframe_on, st.locale, st.desktop_focused, st.work_area, st.now_s) =
        (dark, reduce_transparency, dev_mode, wireframe_on, locale, true, [0.0, 0.0, 800.0, 440.0], 1.0);
    let (cards, elements) = spawn_eval_thread("widget-scene-eval", move || {
        let cards = build_scene_cards_on_worker(dev_mode, locale);
        let els = if wireframe_on {
            let mut probe = DesktopWidgetsState::new([0.0, 0.0, 800.0, 440.0], dark, reduce_transparency);
            (probe.locale, probe.desktop_focused, probe.cards) = (locale, true, cards.clone());
            let mut rt = rune::Runtime::new(probe, desktop_widgets_view, (800.0, 440.0), rune::Env::new(dark, 1.0));
            rt.frame(0.0); rt.elements()
        } else { Vec::new() };
        (cards, els)
    }).unwrap_or_default();
    (st.cards, st.last_elements) = (cards, elements);
}

pub(super) fn build_scene_cards_on_worker(dev_mode: bool, locale: UiLocale) -> Vec<DesktopWidgetCardView> {
    let (layout, env, empty_cfg) = (default_first_boot_layout(), SceneEvalEnv::new(locale, true, false, false), Arc::new(BTreeMap::new()));
    layout.cards.into_iter().map(|card| DesktopWidgetCardView {
        card_id: card.card_id, x_dip: card.x_dip, y_dip: card.y_dip, size: card.size, mode_override: None,
        smart_rotate_enabled: card.smart_rotate_enabled, active_index: card.active_index,
        entries: card.entries.into_iter().map(|item| eval_scene_entry(&item.widget_id, item.instance_id, card.size, dev_mode, Arc::clone(&empty_cfg), &env)).collect(),
    }).collect()
}

pub(crate) fn sample_scene_telemetry_for_locale(locale: UiLocale) -> HostTelemetrySnapshot {
    let (wloc, art) = (WidgetLocale::from_tag(locale.code()), crate::popovers::sample_media_artwork_for_snap());
    let cover_bg = crate::os_services::extract_soda_cover_palette(art.width, art.height, &art.rgba);
    HostTelemetrySnapshot {
        year: 2026, month: 12, day: 10, weekday_sun0: 4, hour: 10, minute: 30, second: 37,
        date_label: format_date_label(wloc, 12, 10), weekday_label: format_weekday_label(wloc, 4).into(),
        time_label: "10:30".into(), locale: locale.code().into(), unix_secs: 1_796_902_060, local_utc_offset_secs: 8 * 3600,
        cpu_percent: 24, ram_percent: 48, ram_used_gb: 15.4, ram_total_gb: 32.0, disk_c_percent: 62, disk_c_used_gb: 312.4, disk_c_total_gb: 500.0,
        cpu_history: vec![18, 22, 31, 26, 24, 38, 34, 28, 21, 25, 29, 24], net_down_kbps: 2400, net_up_kbps: 480,
        batteries: vec![
            BatteryDeviceTelemetry { name: match wloc { WidgetLocale::ZhCn => "工作站笔记本", WidgetLocale::ZhTw | WidgetLocale::ZhHk => "工作站筆電", WidgetLocale::EnUs => "Studio Laptop" }.into(), kind: "laptop".into(), percent: 88, charging: true },
            BatteryDeviceTelemetry { name: "MX Master 4".into(), kind: "mouse".into(), percent: 100, charging: false },
            BatteryDeviceTelemetry { name: "Keychron K10 Max".into(), kind: "keyboard".into(), percent: 68, charging: false },
        ],
        audio_volume_percent: 64, audio_muted: false, media_title: "Midnight City".into(), media_artist: "M83".into(), media_album: "Hurry Up, We're Dreaming".into(),
        media_playing: true, media_has_artwork: true, media_progress_01: 0.346, media_active: true,
        media_app_name: match wloc { WidgetLocale::ZhCn => "汽水音乐", WidgetLocale::ZhTw | WidgetLocale::ZhHk => "汽水音樂", WidgetLocale::EnUs => "Soda Music" }.into(),
        media_position_secs: 84, media_duration_secs: 243, media_can_prev: true, media_can_next: true, media_can_toggle: true,
        media_bg_top: cover_bg.map(|(t, _)| t), media_bg_bottom: cover_bg.map(|(_, b)| b),
        clipboard_char_count: 28, clipboard_preview: "cargo gc clippy --workspace".into(), clipboard_mime: "text/plain".into(),
        clipboard_seq: 1, desktop_focused: true, location_name: localize_city_name("上海", wloc), dark_mode: true, reduce_transparency: false,
    }
}

pub(super) fn build_scene_accessory_items_on_worker(locale: UiLocale) -> Vec<DesktopWidgetItemView> {
    spawn_eval_thread("nc-widget-scene-eval", move || {
        let (layout, env, empty_cfg) = (default_first_boot_layout(), SceneEvalEnv::new(locale, true, false, false), Arc::new(BTreeMap::new()));
        layout.accessory_slots.into_iter().map(|slot| eval_scene_entry(&slot.widget_id, slot.instance_id, WidgetSize::AccRect, false, Arc::clone(&empty_cfg), &env)).collect()
    }).unwrap_or_default()
}

fn init_popover_scene(state: &mut PopoverState, dark: bool, rt_trans: bool, locale: UiLocale) {
    state.dark = dark; state.set_reduce_transparency(rt_trans); state.set_locale(locale); state.set_shadow_margin_dip(0.0);
}

fn install_sample_artwork(state: &mut PopoverState) {
    let art = crate::popovers::sample_media_artwork_for_snap();
    state.set_photo_rgba(shell_widget_ir::MEDIA_ARTWORK_PHOTO_KEY.into(), art.width, art.height, art.rgba);
}

fn apply_nc_widgets_scene(state: &mut PopoverState, dark: bool, reduce_transparency: bool, locale: UiLocale) {
    init_popover_scene(state, dark, reduce_transparency, locale);
    let item = |id, body: &str, rel: &str| NotificationItemView {
        id, group_key: "electron.app.antigravity".into(), app_name: "Antigravity".into(), attribution: String::new(),
        title: "Antigravity".into(), body: body.into(), relative_time: rel.into(), icon_key: "app:antigravity".into(), icon: None,
    };
    state.open(PopoverContent::NotificationCenter(NotificationCenterState {
        items: vec![item(101, "Agent finished: Rune Mac Shell Plan", "5 分钟前"), item(102, "Builds & HIG checks ready", "25 分钟前")],
        expanded_groups: Vec::new(), do_not_disturb: false, accessory_widgets: build_scene_accessory_items_on_worker(locale), aod_mode: false, locale,
    }));
    install_sample_artwork(state); state.snap_open_settled();
}

pub fn popover_scene_nc_widgets_dark(state: &mut PopoverState) { apply_nc_widgets_scene(state, true, false, UiLocale::ZhCn); }
pub fn popover_scene_nc_widgets_light(state: &mut PopoverState) { apply_nc_widgets_scene(state, false, false, UiLocale::ZhCn); }
pub fn popover_scene_nc_widgets_rt(state: &mut PopoverState) { apply_nc_widgets_scene(state, true, true, UiLocale::ZhCn); }

fn apply_widget_settings_scene(state: &mut PopoverState, dark: bool, reduce_transparency: bool, locale: UiLocale) {
    init_popover_scene(state, dark, reduce_transparency, locale);
    let city_local = localize_city_name("上海", WidgetLocale::from_tag(locale.code()));
    let cfg = BTreeMap::from([("location_mode".into(), "auto".into()), ("city".into(), city_local.clone()), ("lat".into(), "31.2304".into()), ("lon".into(), "121.4737".into()), ("unit".into(), "c".into()), ("show_details".into(), "true".into())]);
    let (display_name, status_hint, res1, res2) = match locale {
        UiLocale::EnUs => ("Weather & Air", format!("Auto-located: {city_local} (31.23, 121.47)"), ("Hangzhou", "Zhejiang · China"), ("Tokyo", "Tokyo · Japan")),
        UiLocale::ZhTw | UiLocale::ZhHk => ("天氣與空氣", format!("已自動偵測目前位置：{city_local} (31.23, 121.47)"), ("杭州", "浙江省 · 中國"), ("東京", "東京都 · 日本")),
        UiLocale::ZhCn => ("天气与空气", format!("已自动识别当前定位：{city_local} (31.23, 121.47)"), ("杭州", "浙江省 · 中国"), ("东京", "东京都 · 日本")),
    };
    state.open(PopoverContent::WidgetSettings(WidgetSettingsState {
        card_id: Some(2), instance_id: 103, widget_id: "weather_air".into(),
        display_name: localized_widget_display_name("weather_air", Some(display_name), locale),
        current_size: WidgetSize::Medium, supported_sizes: vec![WidgetSize::Small, WidgetSize::Medium, WidgetSize::Large],
        settings: cfg, weather_detecting: false, weather_searching: false, weather_status_hint: Some(status_hint),
        weather_search_results: vec![
            WidgetSettingsCityItem { name: res1.0.into(), subtitle: res1.1.into(), lat: 30.2741, lon: 120.1551 },
            WidgetSettingsCityItem { name: res2.0.into(), subtitle: res2.1.into(), lat: 35.6762, lon: 139.6503 },
        ],
        locale,
    }));
    state.snap_open_settled();
}

pub fn popover_scene_widget_settings_dark(state: &mut PopoverState) { apply_widget_settings_scene(state, true, false, UiLocale::ZhCn); }
pub fn popover_scene_widget_settings_light(state: &mut PopoverState) { apply_widget_settings_scene(state, false, false, UiLocale::ZhCn); }
pub fn popover_scene_widget_settings_rt(state: &mut PopoverState) { apply_widget_settings_scene(state, true, true, UiLocale::ZhCn); }
pub fn popover_scene_widget_settings_en(state: &mut PopoverState) { apply_widget_settings_scene(state, true, false, UiLocale::EnUs); }

struct ScenePopoverWidgetData { templates: Vec<WidgetGalleryTemplate>, preview_cache: BTreeMap<(String, WidgetSize), Arc<WidgetTree>>, stack_entries: Vec<StackEditorEntryView> }

fn build_scene_popover_widget_data(preview_limit: usize, locale: UiLocale) -> ScenePopoverWidgetData {
    spawn_eval_thread("widget-popover-scene-eval", move || {
        let (env, empty_cfg, templates) = (SceneEvalEnv::new(locale, true, false, false), Arc::new(BTreeMap::new()), collect_cached_builtin_templates(locale));
        let mut preview_cache = BTreeMap::new();
        for (idx, t) in templates.iter().take(preview_limit).enumerate() {
            let desktop_sz = t.supported_sizes.iter().copied().find(|s| !s.is_accessory()).unwrap_or(t.default_size);
            if let Some(tree) = eval_scene_entry(&t.widget_id, 400 + idx as u64, desktop_sz, false, Arc::clone(&empty_cfg), &env).tree {
                preview_cache.insert((t.widget_id.clone(), desktop_sz), tree);
            }
        }
        let stack_entries = [(201_u64, "weather_air"), (202_u64, "clock_calendar"), (203_u64, "notes_quick")].into_iter().map(|(inst_id, wid)| {
            let item = eval_scene_entry(wid, inst_id, WidgetSize::Small, false, Arc::clone(&empty_cfg), &env);
            StackEditorEntryView { instance_id: inst_id, widget_id: wid.into(), display_name: item.display_name, enabled: true, tree: item.tree }
        }).collect();
        ScenePopoverWidgetData { templates, preview_cache, stack_entries }
    }).unwrap_or(ScenePopoverWidgetData { templates: Vec::new(), preview_cache: BTreeMap::new(), stack_entries: Vec::new() })
}

fn apply_stack_editor_scene(state: &mut PopoverState, dark: bool, reduce_transparency: bool) {
    let data = build_scene_popover_widget_data(0, UiLocale::ZhCn);
    let available_templates = data.templates.into_iter().filter(|t| t.supported_sizes.contains(&WidgetSize::Small)).collect();
    init_popover_scene(state, dark, reduce_transparency, UiLocale::ZhCn);
    state.open(PopoverContent::StackEditor(StackEditorState {
        card_id: 1, size: WidgetSize::Small, smart_rotate: true, active_index: 0, entries: data.stack_entries, available_templates,
        show_add_grid: false, drag_active_instance: None, drag_offset_dip: [0.0, 0.0], drag_outside: false, locale: UiLocale::ZhCn,
    }));
    state.snap_stack_editor_scroll(0.0); state.snap_open_settled();
}

pub fn popover_scene_stack_editor_dark(state: &mut PopoverState) { apply_stack_editor_scene(state, true, false); }
pub fn popover_scene_stack_editor_light(state: &mut PopoverState) { apply_stack_editor_scene(state, false, false); }
pub fn popover_scene_stack_editor_rt(state: &mut PopoverState) { apply_stack_editor_scene(state, true, true); }

fn apply_widget_gallery_scene(state: &mut PopoverState, dark: bool, reduce_transparency: bool, locale: UiLocale) {
    let data = build_scene_popover_widget_data(6, locale);
    init_popover_scene(state, dark, reduce_transparency, locale);
    state.open(PopoverContent::WidgetGallery(WidgetGalleryState {
        templates: data.templates, selected_category: None, selected_widget_id: "clock_calendar".into(), selected_size: WidgetSize::Small,
        preview_tree: None, mode: WidgetGalleryMode::BrowseGrid, size_filter: WidgetGallerySizeFilter::AllDesktop,
        search_query: String::new(), visible_row_range: (0, 2), preview_cache: data.preview_cache, active_drag: None, locale,
    }));
    install_sample_artwork(state); state.snap_open_settled();
}

pub fn popover_scene_widget_gallery_dark(state: &mut PopoverState) { apply_widget_gallery_scene(state, true, false, UiLocale::ZhCn); }
pub fn popover_scene_widget_gallery_light(state: &mut PopoverState) { apply_widget_gallery_scene(state, false, false, UiLocale::ZhCn); }
pub fn popover_scene_widget_gallery_rt(state: &mut PopoverState) { apply_widget_gallery_scene(state, true, true, UiLocale::ZhCn); }
pub fn popover_scene_widget_gallery_en(state: &mut PopoverState) { apply_widget_gallery_scene(state, true, false, UiLocale::EnUs); }

fn apply_widget_gallery_drag_scene(state: &mut PopoverState, dark: bool, reduce_transparency: bool) {
    let data = build_scene_popover_widget_data(6, UiLocale::ZhCn);
    let weather_tree = data.preview_cache.get(&("weather_air".into(), WidgetSize::Small)).cloned();
    init_popover_scene(state, dark, reduce_transparency, UiLocale::ZhCn);
    state.open(PopoverContent::WidgetGallery(WidgetGalleryState {
        templates: data.templates, selected_category: None, selected_widget_id: "weather_air".into(), selected_size: WidgetSize::Small,
        preview_tree: None, mode: WidgetGalleryMode::BrowseGrid, size_filter: WidgetGallerySizeFilter::AllDesktop,
        search_query: String::new(), visible_row_range: (0, 2), preview_cache: data.preview_cache,
        active_drag: Some(WidgetGalleryActiveDrag {
            widget_id: "weather_air".into(), display_name: localized_widget_display_name("weather_air", None, UiLocale::ZhCn),
            size: WidgetSize::Small, tree: weather_tree, pointer_window_dip: [490.0, 260.0], outside: false,
        }),
        locale: UiLocale::ZhCn,
    }));
    state.snap_open_settled();
}

pub fn popover_scene_widget_gallery_drag_dark(state: &mut PopoverState) { apply_widget_gallery_drag_scene(state, true, false); }
pub fn popover_scene_widget_gallery_drag_light(state: &mut PopoverState) { apply_widget_gallery_drag_scene(state, false, false); }
pub fn popover_scene_widget_gallery_drag_rt(state: &mut PopoverState) { apply_widget_gallery_drag_scene(state, true, true); }

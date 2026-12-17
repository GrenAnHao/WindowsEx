//! Secondary and transient Rune overlay `App` builders (`popover`, `spotlight`,
//! `apps_launcher`, `volume_hud`, and `toast_banner`).

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use rune::{App, AppHandle, AppSpec};
use shell_ui::{
    APPS_LAUNCHER_HEIGHT_DIP, APPS_LAUNCHER_WIDTH_DIP, AppsLauncherCallbacks, AppsLauncherState,
    CONTROL_CENTER_TOTAL_HEIGHT_DIP, CONTROL_CENTER_WIDTH_DIP, POPOVER_SHADOW_MARGIN_DIP,
    PopoverCallbacks, PopoverContent, PopoverState, QuickSettingsMenuState,
    SETTINGS_WINDOW_HEIGHT_DIP, SETTINGS_WINDOW_WIDTH_DIP, SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP,
    SPOTLIGHT_WIDTH_DIP, SettingsTab, SettingsWindowCallbacks, SettingsWindowState,
    SpotlightCallbacks, SpotlightState, TOAST_BANNER_DEFAULT_HEIGHT_DIP, TOAST_BANNER_WIDTH_DIP,
    ToastBannerCallbacks, ToastBannerState, UiLocale, VOLUME_HUD_HEIGHT_DIP, VOLUME_HUD_WIDTH_DIP,
    apps_launcher_view, build_settings_menu_items, popover_poll, popover_view,
    settings_window_view, spotlight_view, toast_banner_poll, toast_banner_view,
};

use crate::app::bootstrap::{
    popover_scene_apple_menu, popover_scene_apple_menu_light, popover_scene_apple_menu_power,
    popover_scene_apple_menu_rt, popover_scene_apple_menu_tools, popover_scene_battery_dark,
    popover_scene_battery_light, popover_scene_battery_rt, popover_scene_cc_bluetooth,
    popover_scene_cc_main, popover_scene_cc_main_light, popover_scene_cc_main_rt,
    popover_scene_cc_stage_manager_dark, popover_scene_cc_stage_manager_light,
    popover_scene_cc_stage_manager_rt, popover_scene_cc_visual_effects_dark,
    popover_scene_cc_visual_effects_light, popover_scene_cc_visual_effects_rt,
    popover_scene_cc_wifi, popover_scene_cc_wired,
    popover_scene_menubar_network_wifi, popover_scene_menubar_network_wired,
    popover_scene_window_fan_dark, popover_scene_window_fan_light, popover_scene_window_fan_rt,
};
use crate::popovers::{ToastBannerController, VolumeHudController};
use crate::widgets::{
    popover_scene_nc_widgets_dark, popover_scene_nc_widgets_light, popover_scene_nc_widgets_rt,
    popover_scene_widget_settings_dark, popover_scene_widget_settings_light,
    popover_scene_widget_settings_rt,
};

use super::host_bundle::ShellHostBundle;
use super::startup::StartupLaunchConfig;

pub(super) struct OverlayAppsBundle {
    pub(super) popover_app: App<PopoverState>,
    pub(super) popover_handle: AppHandle<PopoverState>,
    pub(super) popover_size_dip: (f32, f32),
    pub(super) spotlight_app: App<SpotlightState>,
    pub(super) spotlight_handle: AppHandle<SpotlightState>,
    pub(super) apps_launcher_app: App<AppsLauncherState>,
    pub(super) apps_launcher_handle: AppHandle<AppsLauncherState>,
    pub(super) settings_app: App<SettingsWindowState>,
    pub(super) settings_handle: AppHandle<SettingsWindowState>,
    pub(super) settings_callbacks_slot: Arc<Mutex<Option<SettingsWindowCallbacks>>>,
    pub(super) volume_hud_app: App<PopoverState>,
    pub(super) volume_hud_handle: AppHandle<PopoverState>,
    pub(super) volume_hud_controller: Arc<Mutex<VolumeHudController>>,
    pub(super) volume_hud_visible: Arc<AtomicBool>,
    pub(super) toast_banner_app: Option<App<ToastBannerState>>,
    pub(super) toast_banner_handle: Option<AppHandle<ToastBannerState>>,
    pub(super) toast_banner_controller: Option<Arc<Mutex<ToastBannerController>>>,
    pub(super) toast_banner_callbacks_slot: Option<Arc<Mutex<Option<ToastBannerCallbacks>>>>,
}

type PopoverSceneEntry = (&'static str, fn(&mut PopoverState));

const POPOVER_SCENES: &[PopoverSceneEntry] = &[
    ("cc-main", popover_scene_cc_main),
    ("cc-main-light", popover_scene_cc_main_light),
    ("cc-main-rt", popover_scene_cc_main_rt),
    ("cc-wired", popover_scene_cc_wired),
    ("cc-wifi", popover_scene_cc_wifi),
    ("cc-bluetooth", popover_scene_cc_bluetooth),
    ("cc-stage-manager-dark", popover_scene_cc_stage_manager_dark),
    ("cc-stage-manager-light", popover_scene_cc_stage_manager_light),
    ("cc-stage-manager-rt", popover_scene_cc_stage_manager_rt),
    ("cc-visual-effects-dark", popover_scene_cc_visual_effects_dark),
    ("cc-visual-effects-light", popover_scene_cc_visual_effects_light),
    ("cc-visual-effects-rt", popover_scene_cc_visual_effects_rt),
    ("menubar-network-wifi", popover_scene_menubar_network_wifi),
    ("menubar-network-wired", popover_scene_menubar_network_wired),
    ("apple-menu", popover_scene_apple_menu),
    ("apple-menu-tools", popover_scene_apple_menu_tools),
    ("apple-menu-power", popover_scene_apple_menu_power),
    ("apple-menu-light", popover_scene_apple_menu_light),
    ("apple-menu-rt", popover_scene_apple_menu_rt),
    ("settings-menu-dark", settings_menu_scene_dark),
    ("settings-menu-light", settings_menu_scene_light),
    ("settings-menu-rt", settings_menu_scene_rt),
    ("window-fan-dark", popover_scene_window_fan_dark),
    ("window-fan-light", popover_scene_window_fan_light),
    ("window-fan-rt", popover_scene_window_fan_rt),
    ("battery-dark", popover_scene_battery_dark),
    ("battery-light", popover_scene_battery_light),
    ("battery-rt", popover_scene_battery_rt),
    ("nc-widgets-dark", popover_scene_nc_widgets_dark),
    ("nc-widgets-light", popover_scene_nc_widgets_light),
    ("nc-widgets-rt", popover_scene_nc_widgets_rt),
    ("widget-settings-dark", popover_scene_widget_settings_dark),
    ("widget-settings-light", popover_scene_widget_settings_light),
    ("widget-settings-rt", popover_scene_widget_settings_rt),
    ("widget-settings-en", crate::widgets::popover_scene_widget_settings_en),
    ("stack-editor-dark", crate::widgets::popover_scene_stack_editor_dark),
    ("stack-editor-light", crate::widgets::popover_scene_stack_editor_light),
    ("stack-editor-rt", crate::widgets::popover_scene_stack_editor_rt),
    ("widget-gallery-dark", crate::widgets::popover_scene_widget_gallery_dark),
    ("widget-gallery-light", crate::widgets::popover_scene_widget_gallery_light),
    ("widget-gallery-rt", crate::widgets::popover_scene_widget_gallery_rt),
    ("widget-gallery-en", crate::widgets::popover_scene_widget_gallery_en),
    ("widget-gallery-drag-dark", crate::widgets::popover_scene_widget_gallery_drag_dark),
    ("widget-gallery-drag-light", crate::widgets::popover_scene_widget_gallery_drag_light),
    ("widget-gallery-drag-rt", crate::widgets::popover_scene_widget_gallery_drag_rt),
];

pub(super) fn resolve_headless_popover_size_dip(
    is_headless: bool,
    launch_cfg: &StartupLaunchConfig,
    initial_locale: UiLocale,
) -> (f32, f32) {
    if is_headless {
        if let Some(explicit) = launch_cfg.requested_size_dip {
            return explicit;
        }
        if !launch_cfg.is_virtual_desktop
            && launch_cfg
                .targeted_window
                .as_deref()
                .is_none_or(|w| w == "popover")
            && let Some(scene_name) = launch_cfg.targeted_scene.as_deref()
            && let Some((_, apply_scene)) =
                POPOVER_SCENES.iter().find(|(name, _)| *name == scene_name)
        {
            let mut st = PopoverState::new(PopoverContent::default(), PopoverCallbacks::default());
            st.set_locale(initial_locale);
            apply_scene(&mut st);
            let (w, h) = st.window_size_dip();
            if w.is_finite() && h.is_finite() && w > 1.0 && h > 1.0 {
                return (w.ceil(), h.ceil());
            }
        }
    }
    (CONTROL_CENTER_WIDTH_DIP, CONTROL_CENTER_TOTAL_HEIGHT_DIP)
}

pub(super) fn build_secondary_overlay_apps(
    is_headless: bool,
    launch_cfg: &StartupLaunchConfig,
    initial_locale: UiLocale,
    hosts: &ShellHostBundle,
) -> OverlayAppsBundle {
    let popover_size_dip =
        resolve_headless_popover_size_dip(is_headless, launch_cfg, initial_locale);
    let (popover_app, popover_handle) =
        build_popover_app(is_headless, initial_locale, popover_size_dip);
    let (spotlight_app, spotlight_handle) = build_spotlight_app(is_headless, initial_locale);
    let (apps_launcher_app, apps_launcher_handle) =
        build_apps_launcher_app(is_headless, initial_locale);
    let (settings_app, settings_handle, settings_callbacks_slot) =
        build_settings_window_app(is_headless, initial_locale);
    let (volume_hud_app, volume_hud_handle, volume_hud_controller, volume_hud_visible) =
        build_volume_hud_app_and_controller(is_headless, initial_locale, hosts);
    let (
        toast_banner_app,
        toast_banner_handle,
        toast_banner_controller,
        toast_banner_callbacks_slot,
    ) = build_toast_banner_app_and_controller(is_headless, launch_cfg, initial_locale);

    OverlayAppsBundle {
        popover_app,
        popover_handle,
        popover_size_dip,
        spotlight_app,
        spotlight_handle,
        apps_launcher_app,
        apps_launcher_handle,
        settings_app,
        settings_handle,
        settings_callbacks_slot,
        volume_hud_app,
        volume_hud_handle,
        volume_hud_controller,
        volume_hud_visible,
        toast_banner_app,
        toast_banner_handle,
        toast_banner_controller,
        toast_banner_callbacks_slot,
    }
}

fn build_popover_app(
    is_headless: bool,
    initial_locale: UiLocale,
    popover_size_dip: (f32, f32),
) -> (App<PopoverState>, AppHandle<PopoverState>) {
    // Popover window (lazily created & GPU-released on close in live mode, WS_EX_NOACTIVATE).
    let popover_spec = AppSpec {
        scenes: POPOVER_SCENES,
        poll: Some(popover_poll),
        ..AppSpec::new(
            "Rune Popover",
            popover_size_dip,
            PopoverState::default,
            popover_view,
        )
    };
    let popover_app = App::new(popover_spec)
        .compositor(macos_optical::OpticalCompositor::new())
        .frame_latency(1)
        .init(move || {
            let mut st = PopoverState::new(PopoverContent::default(), PopoverCallbacks::default());
            st.set_locale(initial_locale);
            if !is_headless {
                st.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
            }
            st
        });
    let popover_handle = popover_app.handle();
    (popover_app, popover_handle)
}

fn build_spotlight_app(
    is_headless: bool,
    initial_locale: UiLocale,
) -> (App<SpotlightState>, AppHandle<SpotlightState>) {
    // Spotlight window (lazily created & GPU-released on close in live mode, focusable).
    let spotlight_spec = AppSpec::new(
        "Rune Spotlight",
        (SPOTLIGHT_WIDTH_DIP, SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP + 2.0),
        SpotlightState::default,
        spotlight_view,
    );
    let spotlight_app = App::new(spotlight_spec)
        .compositor(macos_optical::OpticalCompositor::new())
        .frame_latency(1)
        .init(move || {
            let mut st = SpotlightState::new(SpotlightCallbacks::default());
            st.set_locale(initial_locale);
            if !is_headless {
                st.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
            }
            st
        });
    let spotlight_handle = spotlight_app.handle();
    (spotlight_app, spotlight_handle)
}

fn seed_launchpad_scene(state: &mut AppsLauncherState, dark: bool, reduce_transparency: bool) {
    let sample_names = [
        "Finder", "Safari", "Messages", "Mail", "Maps", "Photos", "Notes",
        "Reminders", "Calendar", "FaceTime", "Music", "TV", "Podcasts", "News",
        "App Store", "System Settings", "Terminal", "Visual Studio Code", "Slack",
        "Discord", "Spotify", "Chrome", "Edge", "Figma", "Notion", "Obsidian",
        "WeChat", "Steam", "Preview", "Calculator", "Clock", "Weather", "Stocks",
        "Home", "Books", "Freeform", "Passwords", "Activity Monitor", "Keynote", "Numbers",
    ];
    let items = sample_names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            shell_ui::AppsLauncherItem::new(
                format!("demo-{i}"),
                (*name).to_string(),
                shell_ui::AppsLauncherCategory::Productivity,
            )
            .with_pinned(i < 4)
        })
        .collect();
    state.dark = dark;
    state.set_reduce_transparency(reduce_transparency);
    state.set_shadow_margin_dip(0.0);
    state.set_fullscreen_launchpad(true);
    state.set_viewport_size_dip(1440.0, 900.0);
    state.set_launchpad_grid(7, 5);
    state.set_all_apps(items);
    state.snap_open_settled();
}

fn launchpad_scene_dark(state: &mut AppsLauncherState) {
    seed_launchpad_scene(state, true, false);
}

fn launchpad_scene_light(state: &mut AppsLauncherState) {
    seed_launchpad_scene(state, false, false);
}

fn launchpad_scene_rt(state: &mut AppsLauncherState) {
    seed_launchpad_scene(state, true, true);
}

fn launchpad_scene_2560_dark(state: &mut AppsLauncherState) {
    seed_launchpad_scene(state, true, false);
    state.set_viewport_size_dip(2560.0, 1440.0);
}

fn seed_settings_scene(
    state: &mut SettingsWindowState,
    dark: bool,
    reduce_transparency: bool,
    tab: SettingsTab,
) {
    state.dark = dark;
    state.reduce_transparency = reduce_transparency;
    state.shadow_margin_dip = 0.0;
    state.locale = UiLocale::ZhCn;
    state.glass_effect_style = shell_ui::GlassEffectStyle::LiquidGlass;
    state.select_tab(tab);
}

fn settings_scene_dark(state: &mut SettingsWindowState) {
    seed_settings_scene(state, true, false, SettingsTab::Appearance);
}

fn settings_scene_light(state: &mut SettingsWindowState) {
    seed_settings_scene(state, false, false, SettingsTab::Appearance);
}

fn settings_scene_rt(state: &mut SettingsWindowState) {
    seed_settings_scene(state, true, true, SettingsTab::Windows);
}

fn settings_dock_scene_dark(state: &mut SettingsWindowState) {
    seed_settings_scene(state, true, false, SettingsTab::Dock);
    state.dock_auto_hide = false;
    state.reserve_dock_workarea = false;
    state.dodge_maximized = true;
    state.dock_magnify_percent = 148;
}

fn settings_dock_scene_light(state: &mut SettingsWindowState) {
    seed_settings_scene(state, false, false, SettingsTab::Dock);
    state.dock_auto_hide = false;
    state.reserve_dock_workarea = false;
    state.dodge_maximized = false;
    state.dock_magnify_percent = 148;
}

fn settings_dock_scene_rt(state: &mut SettingsWindowState) {
    seed_settings_scene(state, true, true, SettingsTab::Dock);
    state.dock_auto_hide = false;
    state.reserve_dock_workarea = true;
    state.dodge_maximized = true;
    state.dock_magnify_percent = 100;
}

fn settings_windows_scene_dark(state: &mut SettingsWindowState) {
    seed_settings_scene(state, true, false, SettingsTab::Windows);
    state.game_mode = true;
    state.diag_status_text = Some(
        UiLocale::ZhCn
            .strings()
            .settings_diag_exported_status
            .to_string(),
    );
}

fn settings_windows_scene_light(state: &mut SettingsWindowState) {
    seed_settings_scene(state, false, false, SettingsTab::Windows);
    state.game_mode = true;
    state.diag_status_text = Some(
        UiLocale::ZhCn
            .strings()
            .settings_diag_copied_status
            .to_string(),
    );
}

fn settings_windows_scene_rt(state: &mut SettingsWindowState) {
    seed_settings_scene(state, true, true, SettingsTab::Windows);
    state.game_mode = false;
}

fn settings_menubar_scene_dark(state: &mut SettingsWindowState) {
    seed_settings_scene(state, true, false, SettingsTab::MenuBar);
}

fn settings_menubar_scene_light(state: &mut SettingsWindowState) {
    seed_settings_scene(state, false, false, SettingsTab::MenuBar);
}

fn settings_menubar_scene_rt(state: &mut SettingsWindowState) {
    seed_settings_scene(state, true, true, SettingsTab::MenuBar);
}

fn seed_settings_menu_scene(
    state: &mut PopoverState,
    dark: bool,
    reduce_transparency: bool,
) {
    state.dark = dark;
    state.set_reduce_transparency(reduce_transparency);
    state.set_locale(UiLocale::ZhCn);
    state.set_shadow_margin_dip(0.0);
    let items = build_settings_menu_items(
        UiLocale::ZhCn,
        QuickSettingsMenuState {
            dock_magnify_enabled: true,
            launchpad_fullscreen: true,
            menubar_frosted: true,
            desktop_icons_visible: true,
            game_mode: true,
            ..Default::default()
        },
    );
    state.open(PopoverContent::Menu { title: None, items });
    state.snap_open_settled();
}

fn settings_menu_scene_dark(state: &mut PopoverState) {
    seed_settings_menu_scene(state, true, false);
}

fn settings_menu_scene_light(state: &mut PopoverState) {
    seed_settings_menu_scene(state, false, false);
}

fn settings_menu_scene_rt(state: &mut PopoverState) {
    seed_settings_menu_scene(state, true, true);
}

fn build_settings_window_app(
    is_headless: bool,
    initial_locale: UiLocale,
) -> (
    App<SettingsWindowState>,
    AppHandle<SettingsWindowState>,
    Arc<Mutex<Option<SettingsWindowCallbacks>>>,
) {
    let settings_spec = AppSpec {
        scenes: &[
            ("settings-dark", settings_scene_dark),
            ("settings-light", settings_scene_light),
            ("settings-rt", settings_scene_rt),
            ("settings-dock-dark", settings_dock_scene_dark),
            ("settings-dock-light", settings_dock_scene_light),
            ("settings-dock-rt", settings_dock_scene_rt),
            ("settings-windows-dark", settings_windows_scene_dark),
            ("settings-windows-light", settings_windows_scene_light),
            ("settings-windows-rt", settings_windows_scene_rt),
            ("settings-menubar-dark", settings_menubar_scene_dark),
            ("settings-menubar-light", settings_menubar_scene_light),
            ("settings-menubar-rt", settings_menubar_scene_rt),
        ],
        ..AppSpec::new(
            "Rune Settings",
            (SETTINGS_WINDOW_WIDTH_DIP, SETTINGS_WINDOW_HEIGHT_DIP),
            SettingsWindowState::default,
            settings_window_view,
        )
    };
    let callbacks_slot: Arc<Mutex<Option<SettingsWindowCallbacks>>> = Arc::new(Mutex::new(None));
    let callbacks_init = Arc::clone(&callbacks_slot);
    let app = App::new(settings_spec)
        .compositor(macos_optical::OpticalCompositor::new())
        .frame_latency(1)
        .init(move || {
            let callbacks = callbacks_init
                .lock()
                .ok()
                .and_then(|mut s| s.take())
                .unwrap_or_default();
            let mut st = SettingsWindowState::new(callbacks);
            st.locale = initial_locale;
            if !is_headless {
                st.shadow_margin_dip = POPOVER_SHADOW_MARGIN_DIP;
            }
            st
        });
    let handle = app.handle();
    (app, handle, callbacks_slot)
}

fn build_apps_launcher_app(
    is_headless: bool,
    initial_locale: UiLocale,
) -> (App<AppsLauncherState>, AppHandle<AppsLauncherState>) {
    // Dock Apps Launcher window (lazily created & GPU-released on close in live mode, focusable).
    let apps_launcher_spec = AppSpec {
        scenes: &[
            ("launchpad-dark", launchpad_scene_dark),
            ("launchpad-light", launchpad_scene_light),
            ("launchpad-rt", launchpad_scene_rt),
            ("launchpad-2560-dark", launchpad_scene_2560_dark),
        ],
        poll: Some(shell_ui::apps_launcher_poll),
        ..AppSpec::new(
            "Rune Apps Launcher",
            (APPS_LAUNCHER_WIDTH_DIP, APPS_LAUNCHER_HEIGHT_DIP),
            AppsLauncherState::default,
            apps_launcher_view,
        )
    };
    let apps_launcher_app = App::new(apps_launcher_spec)
        .compositor(macos_optical::OpticalCompositor::new())
        .frame_latency(1)
        .init(move || {
            let mut st = AppsLauncherState::new(AppsLauncherCallbacks::default());
            st.set_locale(initial_locale);
            if !is_headless {
                st.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
            }
            st
        })
        .on_window_geometry(|state, geom, _| {
            let scale = if geom.scale_factor.is_finite() && geom.scale_factor > 0.0 {
                geom.scale_factor as f32
            } else {
                1.0
            };
            let width_dip = (geom.physical_size.0 as f32) / scale;
            let height_dip = (geom.physical_size.1 as f32) / scale;
            if state.fullscreen_launchpad
                && width_dip.is_finite()
                && height_dip.is_finite()
                && width_dip > 0.0
                && height_dip > 0.0
            {
                let prev = state.window_size_dip();
                let changed = (prev.0 - width_dip).abs() > 0.25
                    || (prev.1 - height_dip).abs() > 0.25;
                state.set_viewport_size_dip(width_dip, height_dip);
                changed
            } else {
                false
            }
        });
    let apps_launcher_handle = apps_launcher_app.handle();
    (apps_launcher_app, apps_launcher_handle)
}

#[allow(clippy::type_complexity)]
fn build_volume_hud_app_and_controller(
    is_headless: bool,
    initial_locale: UiLocale,
    hosts: &ShellHostBundle,
) -> (
    App<PopoverState>,
    AppHandle<PopoverState>,
    Arc<Mutex<VolumeHudController>>,
    Arc<AtomicBool>,
) {
    // Tahoe Mini Volume HUD window (lazily created, WS_EX_NOACTIVATE | WS_EX_TRANSPARENT).
    let volume_hud_spec = AppSpec {
        poll: Some(popover_poll),
        ..AppSpec::new(
            "Rune Volume HUD",
            (VOLUME_HUD_WIDTH_DIP, VOLUME_HUD_HEIGHT_DIP),
            PopoverState::default,
            popover_view,
        )
    };
    let volume_hud_app = App::new(volume_hud_spec)
        .compositor(macos_optical::OpticalCompositor::new())
        .frame_latency(1)
        .init(move || {
            let mut st = PopoverState::new(
                PopoverContent::VolumeHud {
                    level: 0,
                    muted: false,
                    locale: initial_locale,
                },
                PopoverCallbacks::default(),
            );
            st.set_locale(initial_locale);
            if !is_headless {
                st.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
            }
            st
        });
    let volume_hud_handle = volume_hud_app.handle();
    let volume_hud_init = VolumeHudController::new(volume_hud_handle.clone(), !is_headless);
    let volume_hud_visible = volume_hud_init.visible_flag();
    let volume_hud_controller = Arc::new(Mutex::new(volume_hud_init));
    if let Ok(mut pop) = hosts.popover_controller.lock() {
        pop.set_volume_hud(Arc::downgrade(&volume_hud_controller));
    }
    (
        volume_hud_app,
        volume_hud_handle,
        volume_hud_controller,
        volume_hud_visible,
    )
}

#[allow(clippy::type_complexity)]
fn build_toast_banner_app_and_controller(
    is_headless: bool,
    launch_cfg: &StartupLaunchConfig,
    initial_locale: UiLocale,
) -> (
    Option<App<ToastBannerState>>,
    Option<AppHandle<ToastBannerState>>,
    Option<Arc<Mutex<ToastBannerController>>>,
    Option<Arc<Mutex<Option<ToastBannerCallbacks>>>>,
) {
    // Floating top-right desktop Toast Notification Banner window (strictly omitted in
    // headless modes and when both `--no-wpn-takeover` and `--no-tray-tap` are active;
    // 0 cards => 0 fps & GPU released).
    if !is_headless && (launch_cfg.wpn_takeover_enabled || launch_cfg.tray_tap_enabled) {
        let toast_banner_spec = AppSpec {
            poll: Some(toast_banner_poll),
            ..AppSpec::new(
                "Rune Toast Banner",
                (
                    TOAST_BANNER_WIDTH_DIP + POPOVER_SHADOW_MARGIN_DIP * 2.0,
                    TOAST_BANNER_DEFAULT_HEIGHT_DIP + POPOVER_SHADOW_MARGIN_DIP * 2.0,
                ),
                ToastBannerState::default,
                toast_banner_view,
            )
        };
        // Populate real `ToastBannerCallbacks` once `runtime` is built (before factory
        // returns), so `ToastBannerState::new(...)` receives live callbacks on Frame 0
        // without relying on deferred `update()` drains while windowless.
        let tb_callbacks_slot: Arc<Mutex<Option<ToastBannerCallbacks>>> =
            Arc::new(Mutex::new(None));
        let tb_callbacks_init = Arc::clone(&tb_callbacks_slot);
        let app = App::new(toast_banner_spec)
            .compositor(macos_optical::OpticalCompositor::new())
            .frame_latency(1)
            .init(move || {
                let callbacks = tb_callbacks_init
                    .lock()
                    .ok()
                    .and_then(|mut slot| slot.take())
                    .unwrap_or_default();
                let mut st = ToastBannerState::new(callbacks);
                st.set_locale(initial_locale);
                st.shadow_margin_dip = POPOVER_SHADOW_MARGIN_DIP;
                st
            });
        let handle = app.handle();
        let ctrl = Arc::new(Mutex::new(ToastBannerController::new(handle.clone(), true)));
        (Some(app), Some(handle), Some(ctrl), Some(tb_callbacks_slot))
    } else {
        (None, None, None, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::ShellCliArgs;

    #[test]
    fn dynamic_headless_popover_size_adapts_to_submenus_gallery_and_explicit_override() {
        let cli_sub = ShellCliArgs::parse([
            "--window",
            "popover",
            "--scene",
            "apple-menu-tools",
            "--snap",
            "tools.png",
        ]);
        let cfg_sub = super::super::startup::resolve_launch_config(&cli_sub);
        let (sub_w, sub_h) = resolve_headless_popover_size_dip(true, &cfg_sub, UiLocale::ZhCn);
        assert!(
            sub_w > CONTROL_CENTER_WIDTH_DIP,
            "cascading submenu scene must expand canvas beyond 320 DIP (got {sub_w}x{sub_h})"
        );

        let cli_gal = ShellCliArgs::parse([
            "--window=popover",
            "--scene=widget-gallery-dark",
            "--snap=gal.png",
        ]);
        let cfg_gal = super::super::startup::resolve_launch_config(&cli_gal);
        let (gal_w, gal_h) = resolve_headless_popover_size_dip(true, &cfg_gal, UiLocale::ZhCn);
        assert!(gal_w > 500.0 && gal_h > 400.0, "gallery canvas got {gal_w}x{gal_h}");

        let cli_ov = ShellCliArgs::parse([
            "--window=popover",
            "--scene=apple-menu-tools",
            "--size=800x600",
            "--snap=ov.png",
        ]);
        let cfg_ov = super::super::startup::resolve_launch_config(&cli_ov);
        assert_eq!(
            resolve_headless_popover_size_dip(true, &cfg_ov, UiLocale::ZhCn),
            (800.0, 600.0)
        );
    }
}

//! Secondary and transient Rune overlay `App` builders (`popover`, `spotlight`,
//! `apps_launcher`, `volume_hud`, and `toast_banner`).

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use rune::{App, AppHandle, AppSpec};
use shell_ui::{
    APPS_LAUNCHER_HEIGHT_DIP, APPS_LAUNCHER_WIDTH_DIP, AppsLauncherCallbacks, AppsLauncherState,
    CONTROL_CENTER_TOTAL_HEIGHT_DIP, CONTROL_CENTER_WIDTH_DIP, POPOVER_SHADOW_MARGIN_DIP,
    PopoverCallbacks, PopoverContent, PopoverState, SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP,
    SPOTLIGHT_WIDTH_DIP, SpotlightCallbacks, SpotlightState, TOAST_BANNER_DEFAULT_HEIGHT_DIP,
    TOAST_BANNER_WIDTH_DIP, ToastBannerCallbacks, ToastBannerState, UiLocale,
    VOLUME_HUD_HEIGHT_DIP, VOLUME_HUD_WIDTH_DIP, apps_launcher_view, popover_poll, popover_view,
    spotlight_view, toast_banner_poll, toast_banner_view,
};

use crate::app::bootstrap::{
    popover_scene_apple_menu, popover_scene_apple_menu_light, popover_scene_apple_menu_power,
    popover_scene_apple_menu_rt, popover_scene_apple_menu_tools, popover_scene_battery_dark,
    popover_scene_battery_light, popover_scene_battery_rt, popover_scene_cc_bluetooth,
    popover_scene_cc_main, popover_scene_cc_main_light, popover_scene_cc_main_rt,
    popover_scene_cc_stage_manager_dark, popover_scene_cc_stage_manager_light,
    popover_scene_cc_stage_manager_rt, popover_scene_cc_wifi, popover_scene_cc_wired,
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
    ("menubar-network-wifi", popover_scene_menubar_network_wifi),
    ("menubar-network-wired", popover_scene_menubar_network_wired),
    ("apple-menu", popover_scene_apple_menu),
    ("apple-menu-tools", popover_scene_apple_menu_tools),
    ("apple-menu-power", popover_scene_apple_menu_power),
    ("apple-menu-light", popover_scene_apple_menu_light),
    ("apple-menu-rt", popover_scene_apple_menu_rt),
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

fn build_apps_launcher_app(
    is_headless: bool,
    initial_locale: UiLocale,
) -> (App<AppsLauncherState>, AppHandle<AppsLauncherState>) {
    // Dock Apps Launcher window (lazily created & GPU-released on close in live mode, focusable).
    let apps_launcher_spec = AppSpec::new(
        "Rune Apps Launcher",
        (APPS_LAUNCHER_WIDTH_DIP, APPS_LAUNCHER_HEIGHT_DIP),
        AppsLauncherState::default,
        apps_launcher_view,
    );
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

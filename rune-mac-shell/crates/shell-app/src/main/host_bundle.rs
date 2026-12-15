//! Shared runtime host controllers, compositors, and synchronization handles.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use crate::app::dock_compositor::DockCompositorState;
use crate::app::home_indicator_host::HomeIndicatorHost;
use crate::app::menubar_compositor::{MenuBarCompositorState, SecondaryMenuBarHost};
use crate::app::safety::{LiveServices, PostFrame0Gate};
use crate::apps_launcher::AppsLauncherController;
use crate::popovers::PopoverController;
use crate::settings_window::SettingsWindowController;
use crate::spotlight::SpotlightController;
use crate::widgets::SecondaryDesktopWidgetsHost;

/// Shared synchronization primitives and controller/compositor handles spanning
/// startup, the Rune event loop closure, and deterministic post-exit teardown.
///
/// Field declaration order matches the explicit dependency teardown order
/// after `rune::try_run_windows_with_args` exits.
#[derive(Clone)]
pub(super) struct ShellHostBundle {
    pub(super) live_services: Arc<Mutex<LiveServices>>,
    pub(super) secondary_menubar_host: Arc<Mutex<SecondaryMenuBarHost>>,
    pub(super) home_indicator_host: Arc<Mutex<HomeIndicatorHost>>,
    pub(super) secondary_desktop_widgets_host: Arc<Mutex<SecondaryDesktopWidgetsHost>>,
    pub(super) apps_launcher_controller: Arc<Mutex<AppsLauncherController>>,
    pub(super) settings_controller: Arc<Mutex<SettingsWindowController>>,
    pub(super) popover_controller: Arc<Mutex<PopoverController>>,
    pub(super) spotlight_controller: Arc<Mutex<SpotlightController>>,
    pub(super) dock_compositor: Arc<Mutex<DockCompositorState>>,
    pub(super) menubar_compositor: Arc<Mutex<MenuBarCompositorState>>,
    pub(super) frame0_gate: Arc<PostFrame0Gate>,
    pub(super) bootstrap_stop: Arc<AtomicBool>,
    pub(super) bootstrap_thread: Arc<Mutex<Option<JoinHandle<()>>>>,
}

impl ShellHostBundle {
    pub(super) fn new(hotkey_label: String, is_headless: bool) -> Self {
        Self {
            live_services: Arc::new(Mutex::new(LiveServices::empty())),
            secondary_menubar_host: Arc::new(Mutex::new(SecondaryMenuBarHost::default())),
            home_indicator_host: Arc::new(Mutex::new(HomeIndicatorHost::default())),
            secondary_desktop_widgets_host: Arc::new(Mutex::new(
                SecondaryDesktopWidgetsHost::default(),
            )),
            apps_launcher_controller: Arc::new(Mutex::new(AppsLauncherController::new(!is_headless))),
            settings_controller: Arc::new(Mutex::new(SettingsWindowController::new(!is_headless))),
            popover_controller: Arc::new(Mutex::new(PopoverController::new(
                hotkey_label,
                !is_headless,
            ))),
            spotlight_controller: Arc::new(Mutex::new(SpotlightController::new(!is_headless))),
            dock_compositor: Arc::new(Mutex::new(DockCompositorState::new())),
            menubar_compositor: Arc::new(Mutex::new(MenuBarCompositorState::new())),
            frame0_gate: Arc::new(PostFrame0Gate::new()),
            bootstrap_stop: Arc::new(AtomicBool::new(false)),
            bootstrap_thread: Arc::new(Mutex::new(None)),
        }
    }
}

//! State model, tabs, and callbacks for the global Settings window.

use std::sync::Arc;

use crate::appearance::{GlassEffectStyle, WindowAnimationStyle};
use crate::i18n::UiLocale;
use crate::tokens::{SETTINGS_WINDOW_HEIGHT_DIP, SETTINGS_WINDOW_WIDTH_DIP};

pub type SettingsSimpleCallback = Arc<dyn Fn() + Send + Sync>;
pub type SettingsBoolCallback = Arc<dyn Fn(bool) + Send + Sync>;
pub type SettingsU32Callback = Arc<dyn Fn(u32) + Send + Sync>;
pub type SettingsGridCallback = Arc<dyn Fn(u32, u32) + Send + Sync>;
pub type SettingsLocaleCallback = Arc<dyn Fn(UiLocale) + Send + Sync>;
pub type SettingsGlassStyleCallback = Arc<dyn Fn(GlassEffectStyle) + Send + Sync>;
pub type SettingsWindowAnimCallback = Arc<dyn Fn(WindowAnimationStyle) + Send + Sync>;

/// Sidebar categories in the macOS-style global Settings window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsTab {
    #[default]
    Appearance,
    Dock,
    MenuBar,
    Launchpad,
    Windows,
}

impl SettingsTab {
    pub const ALL: [Self; 5] = [
        Self::Appearance,
        Self::Dock,
        Self::MenuBar,
        Self::Launchpad,
        Self::Windows,
    ];

    pub const fn key_slug(self) -> &'static str {
        match self {
            Self::Appearance => "appearance",
            Self::Dock => "dock",
            Self::MenuBar => "menubar",
            Self::Launchpad => "launchpad",
            Self::Windows => "windows",
        }
    }

    pub fn label(self, locale: UiLocale) -> &'static str {
        let s = locale.strings();
        match self {
            Self::Appearance => s.settings_tab_appearance,
            Self::Dock => s.settings_tab_dock,
            Self::MenuBar => s.settings_tab_menubar,
            Self::Launchpad => s.settings_tab_launchpad,
            Self::Windows => s.settings_tab_windows,
        }
    }
}

/// Live action callbacks invoked when the user interacts with Settings controls.
#[derive(Clone, Default)]
pub struct SettingsWindowCallbacks {
    pub on_close: Option<SettingsSimpleCallback>,
    pub on_drag_titlebar: Option<SettingsSimpleCallback>,
    pub on_reset_defaults: Option<SettingsSimpleCallback>,
    pub on_set_locale: Option<SettingsLocaleCallback>,
    pub on_set_glass_style: Option<SettingsGlassStyleCallback>,
    pub on_set_blur_strength: Option<SettingsU32Callback>,
    pub on_set_refraction_strength: Option<SettingsU32Callback>,
    pub on_set_window_anim_style: Option<SettingsWindowAnimCallback>,
    pub on_toggle_reduce_motion: Option<SettingsSimpleCallback>,
    pub on_toggle_dock_autohide: Option<SettingsSimpleCallback>,
    pub on_toggle_dodge_maximized: Option<SettingsSimpleCallback>,
    pub on_set_dock_icon_size: Option<SettingsU32Callback>,
    pub on_set_dock_magnify_percent: Option<SettingsU32Callback>,
    pub on_toggle_show_recents: Option<SettingsSimpleCallback>,
    pub on_toggle_downloads_stack: Option<SettingsSimpleCallback>,
    pub on_toggle_show_apps_launcher: Option<SettingsSimpleCallback>,
    pub on_toggle_icon_tiles: Option<SettingsSimpleCallback>,
    pub on_toggle_secondary_docks: Option<SettingsSimpleCallback>,
    pub on_set_tray_spacing_dip: Option<SettingsU32Callback>,
    pub on_toggle_tray_hover_bg: Option<SettingsSimpleCallback>,
    pub on_toggle_menubar_frosted_bar: Option<SettingsSimpleCallback>,
    pub on_set_launchpad_fullscreen: Option<SettingsBoolCallback>,
    pub on_set_launchpad_grid: Option<SettingsGridCallback>,
    pub on_toggle_reserve_menubar_workarea: Option<SettingsSimpleCallback>,
    pub on_toggle_reserve_dock_workarea: Option<SettingsSimpleCallback>,
    pub on_toggle_stage_manager: Option<SettingsSimpleCallback>,
    pub on_toggle_desktop_icons: Option<SettingsSimpleCallback>,
    pub on_toggle_desktop_widgets: Option<SettingsSimpleCallback>,
    pub on_toggle_game_mode: Option<SettingsSimpleCallback>,
    pub on_export_diagnostics: Option<SettingsSimpleCallback>,
    pub on_copy_issue_summary: Option<SettingsSimpleCallback>,
    pub on_open_log_folder: Option<SettingsSimpleCallback>,
}

/// Declarative state rendered by [`super::settings_window_view`].
#[derive(Clone)]
pub struct SettingsWindowState {
    pub active_tab: SettingsTab,
    pub shadow_margin_dip: f32,
    pub dark: bool,
    pub reduce_transparency: bool,
    pub reduce_motion: bool,
    pub locale: UiLocale,
    pub glass_effect_style: GlassEffectStyle,
    pub glass_blur_strength: u32,
    pub glass_refraction_strength: u32,
    pub window_animation_style: WindowAnimationStyle,
    pub dock_auto_hide: bool,
    pub dodge_maximized: bool,
    pub dock_icon_size_dip: u32,
    pub dock_magnify_percent: u32,
    pub show_recents: bool,
    pub downloads_stack: bool,
    pub show_apps_launcher: bool,
    pub icon_tiles: bool,
    pub separate_spaces: bool,
    pub menubar_tray_spacing_dip: u32,
    pub menubar_tray_hover_bg: bool,
    pub menubar_frosted_bar: bool,
    pub launchpad_fullscreen: bool,
    pub launchpad_columns: u32,
    pub launchpad_rows: u32,
    pub reserve_menubar_workarea: bool,
    pub reserve_dock_workarea: bool,
    pub stage_manager_enabled: bool,
    pub desktop_icons_visible: bool,
    pub desktop_widgets_visible: bool,
    pub game_mode: bool,
    pub diag_status_text: Option<String>,
    pub callbacks: SettingsWindowCallbacks,
}

impl Default for SettingsWindowState {
    fn default() -> Self {
        Self::new(SettingsWindowCallbacks::default())
    }
}

impl SettingsWindowState {
    pub fn new(callbacks: SettingsWindowCallbacks) -> Self {
        Self {
            active_tab: SettingsTab::Appearance,
            shadow_margin_dip: 0.0,
            dark: true,
            reduce_transparency: false,
            reduce_motion: false,
            locale: UiLocale::default(),
            glass_effect_style: GlassEffectStyle::LiquidGlass,
            glass_blur_strength: 100,
            glass_refraction_strength: 100,
            window_animation_style: WindowAnimationStyle::Genie,
            dock_auto_hide: true,
            dodge_maximized: true,
            dock_icon_size_dip: 48,
            dock_magnify_percent: 148,
            show_recents: true,
            downloads_stack: true,
            show_apps_launcher: true,
            icon_tiles: true,
            separate_spaces: true,
            menubar_tray_spacing_dip: 6,
            menubar_tray_hover_bg: true,
            menubar_frosted_bar: false,
            launchpad_fullscreen: true,
            launchpad_columns: 7,
            launchpad_rows: 5,
            reserve_menubar_workarea: true,
            reserve_dock_workarea: true,
            stage_manager_enabled: false,
            desktop_icons_visible: true,
            desktop_widgets_visible: true,
            game_mode: false,
            diag_status_text: None,
            callbacks,
        }
    }

    /// Full logical window surface size in DIPs including soft panel shadow margins.
    #[inline]
    pub fn window_size_dip(&self) -> (f32, f32) {
        let m = self.shadow_margin_dip.max(0.0);
        (
            SETTINGS_WINDOW_WIDTH_DIP + m * 2.0,
            SETTINGS_WINDOW_HEIGHT_DIP + m * 2.0,
        )
    }

    #[inline]
    pub fn select_tab(&mut self, tab: SettingsTab) {
        self.active_tab = tab;
    }
}

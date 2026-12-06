//! `macos-kit-studio` — Interactive macOS 27 (Liquid Glass) Component Workbench & Motion Lab.
//!
//! Pure Rune + `macos-kit` workbench (`#![forbid(unsafe_code)]`, zero Win32 deps, zero PNG assets).

#![forbid(unsafe_code)]
#![cfg_attr(not(test), warn(clippy::too_many_lines))]

mod bench;
mod inspector;
mod pages;
mod stage;
mod state;

use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};

use macos_kit::chrome::window::{mac_toolbar_island_button, mac_toolbar_island_button_overlay};
use macos_kit::chrome::{
    MacSidebar, MacSidebarItem, MacSidebarSection, MacToolbar, MacTrafficLights,
    SidebarPresentationMode, SidebarRowDensity, TrafficLightSize,
};
use macos_kit::controls::{
    ButtonRole, MacButton, MacSearchField, MacSwitch, SearchFieldStyle, SegmentedStyle,
};
use macos_kit::icons::MacIcon;
use macos_kit::overlay_host::DualPlaneOverlayHost;
use macos_kit::overlays::{AlertAction, AlertLayout, MacAlert, MacSheet};
use macos_kit::tokens::colors::srgb_rgba;
use macos_kit::tokens::glass::ScrollEdgeStyle;
use macos_kit::tokens::typography::{
    MACOS_KIT_FONT_MONO, MACOS_KIT_FONT_SANS, MacTextRole, MacTypography,
};
use macos_kit::{ControlSize, ControlState, GlassBackdropMode, MacLanguage};
use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};
use rune::{
    App, AppSpec, Color, ColorScheme, Cx, El, Env, Key, KeyEvent, Mods, Runtime, Spring, Titlebar,
    Transition, Tx, col, el, row, text,
};

use state::{
    CompareMode, OverlayKind, STUDIO_SIDEBAR_WIDTH_DIP, STUDIO_TOPBAR_HEIGHT_DIP, StudioBackdrop,
    StudioPageId, StudioState, TIME_SCALE_PRESETS,
};
use shell_ui::optical_lab::{
    LabBackdropKind, LabSpecimenKind, PopoverArrowAlign, PopoverArrowSide, ShaderDebugView,
};

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

const STUDIO_WINDOW_SIZE: (f32, f32) = (1440.0, 900.0);

/// Parsed `macos-kit-studio` command-line options plus unconsumed Rune tooling flags.
#[derive(Clone, Debug, PartialEq)]
pub struct StudioCliConfig {
    pub page: StudioPageId,
    pub switch_from: Option<StudioPageId>,
    pub scroll_before_dip: Option<f32>,
    pub scroll_y_dip: Option<f32>,
    pub container_scroll_y_dip: Option<f32>,
    pub container_scroll_edge: Option<ScrollEdgeStyle>,
    pub scroll_targets: Vec<(String, f32)>,
    pub compare_mode: CompareMode,
    pub onion_opacity: f32,
    pub bench_idx: usize,
    pub seg_style: SegmentedStyle,
    pub dark: bool,
    pub high_contrast: bool,
    pub reduce_transparency: bool,
    pub reduce_motion: bool,
    pub backdrop: StudioBackdrop,
    pub size: ControlSize,
    pub window_size: (f32, f32),
    pub dpi_scale: f32,
    pub lang: MacLanguage,
    pub overlay: OverlayKind,
    pub initial_notification: bool,
    pub initial_hud: bool,
    pub trigger_overlay: Option<String>,
    pub focus_widget: Option<String>,
    pub caret_dt_secs: Option<f32>,
    pub search_query: Option<String>,
    pub chrome_tab: Option<usize>,
    pub click_keys: Vec<String>,
    pub click_points: Vec<(f32, f32)>,
    pub press_keys: Vec<String>,
    pub time_scale: Option<f32>,
    pub lab_specimen: Option<LabSpecimenKind>,
    pub lab_backdrop: Option<LabBackdropKind>,
    pub lab_lock: Option<Option<f32>>,
    pub lab_debug: Option<ShaderDebugView>,
    pub lab_popover_side: Option<PopoverArrowSide>,
    pub lab_popover_align: Option<PopoverArrowAlign>,
    pub lab_autoflick: bool,
    pub snap_path: Option<PathBuf>,
    pub at_secs: f64,
    pub inspector_open: bool,
    pub rune_args: Vec<String>,
}

impl Default for StudioCliConfig {
    fn default() -> Self {
        Self {
            page: StudioPageId::Overview,
            switch_from: None,
            scroll_before_dip: None,
            scroll_y_dip: None,
            container_scroll_y_dip: None,
            container_scroll_edge: None,
            scroll_targets: Vec::new(),
            compare_mode: CompareMode::SideBySide,
            onion_opacity: 0.50,
            bench_idx: 0,
            seg_style: SegmentedStyle::Accent,
            dark: true,
            high_contrast: false,
            reduce_transparency: false,
            reduce_motion: false,
            backdrop: StudioBackdrop::VividTahoeWallpaper,
            size: ControlSize::Medium,
            window_size: STUDIO_WINDOW_SIZE,
            dpi_scale: 1.5,
            lang: MacLanguage::En,
            overlay: OverlayKind::None,
            initial_notification: false,
            initial_hud: false,
            trigger_overlay: None,
            focus_widget: None,
            caret_dt_secs: None,
            search_query: None,
            chrome_tab: None,
            click_keys: Vec::new(),
            click_points: Vec::new(),
            press_keys: Vec::new(),
            time_scale: None,
            lab_specimen: None,
            lab_backdrop: None,
            lab_lock: None,
            lab_debug: None,
            lab_popover_side: None,
            lab_popover_align: None,
            lab_autoflick: false,
            snap_path: None,
            at_secs: 0.0,
            inspector_open: false,
            rune_args: Vec::new(),
        }
    }
}

fn parse_window_size_dim(raw: &str) -> Option<(f32, f32)> {
    let lower = raw.trim().to_ascii_lowercase();
    let (ws, hs) = lower.split_once('x')?;
    let w: f32 = ws.parse().ok()?;
    let h: f32 = hs.parse().ok()?;
    if w.is_finite() && h.is_finite() && w >= 640.0 && h >= 480.0 {
        Some((w, h))
    } else {
        None
    }
}

fn parse_control_size_slug(raw: &str) -> Option<ControlSize> {
    let s = raw.trim().to_ascii_lowercase().replace(['_', '-'], "");
    match s.as_str() {
        "mini" | "xs" => Some(ControlSize::Mini),
        "small" | "sm" | "s" => Some(ControlSize::Small),
        "medium" | "regular" | "md" | "m" => Some(ControlSize::Medium),
        "large" | "lg" | "l" => Some(ControlSize::Large),
        "xl" | "extralarge" => Some(ControlSize::ExtraLarge),
        _ => None,
    }
}

fn parse_overlay_slug(raw: &str) -> Option<OverlayKind> {
    let s = raw.trim().to_ascii_lowercase().replace(['_', '-'], "");
    match s.as_str() {
        "none" => Some(OverlayKind::None),
        "menu" => Some(OverlayKind::Menu),
        "popover" => Some(OverlayKind::Popover),
        "alert" => Some(OverlayKind::Alert),
        "save" | "savedialog" => Some(OverlayKind::SaveDialog),
        "sheet" => Some(OverlayKind::Sheet),
        "tooltip" | "tip" => Some(OverlayKind::Tooltip),
        "notification" | "notif" | "banner" => Some(OverlayKind::Notification),
        "hud" | "minihud" => Some(OverlayKind::MiniHud),
        _ => None,
    }
}

fn next_arg_value(args: &[String], idx: &mut usize, flag: &str) -> Result<String, String> {
    if *idx + 1 >= args.len() {
        return Err(format!("missing value for {flag}"));
    }
    *idx += 1;
    Ok(args[*idx].clone())
}

/// Parses `macos-kit-studio` CLI arguments, forwarding unknown Rune tooling flags in `rune_args`.
#[allow(clippy::too_many_lines)]
pub fn parse_cli_args(args: &[String]) -> Result<StudioCliConfig, String> {
    let mut cfg = StudioCliConfig::default();
    let mut i = 0usize;
    while i < args.len() {
        let arg = &args[i];
        match arg.as_str() {
            "--page" => {
                let val = next_arg_value(args, &mut i, "--page")?;
                cfg.page = StudioPageId::from_slug(&val)
                    .ok_or_else(|| format!("unknown --page '{val}'"))?;
            }
            "--switch-from" => {
                let val = next_arg_value(args, &mut i, "--switch-from")?;
                cfg.switch_from = Some(
                    StudioPageId::from_slug(&val)
                        .ok_or_else(|| format!("unknown --switch-from '{val}'"))?,
                );
            }
            "--scroll-before" => {
                let val = next_arg_value(args, &mut i, "--scroll-before")?;
                let parsed: f32 = val
                    .parse()
                    .map_err(|_| format!("invalid --scroll-before '{val}'"))?;
                if !parsed.is_finite() || parsed < 0.0 {
                    return Err(format!("invalid --scroll-before '{val}'"));
                }
                cfg.scroll_before_dip = Some(parsed);
            }
            "--scroll-y" => {
                let val = next_arg_value(args, &mut i, "--scroll-y")?;
                let parsed: f32 = val
                    .parse()
                    .map_err(|_| format!("invalid --scroll-y '{val}'"))?;
                if !parsed.is_finite() || parsed < 0.0 {
                    return Err(format!("invalid --scroll-y '{val}'"));
                }
                cfg.scroll_y_dip = Some(parsed);
            }
            "--container-scroll-y" => {
                let val = next_arg_value(args, &mut i, "--container-scroll-y")?;
                let parsed: f32 = val
                    .parse()
                    .map_err(|_| format!("invalid --container-scroll-y '{val}'"))?;
                if !parsed.is_finite() || parsed < 0.0 {
                    return Err(format!("invalid --container-scroll-y '{val}'"));
                }
                cfg.container_scroll_y_dip = Some(parsed);
            }
            "--container-scroll-edge" => {
                let val = next_arg_value(args, &mut i, "--container-scroll-edge")?;
                let norm = val.trim().to_ascii_lowercase().replace(['_', '-'], "");
                cfg.container_scroll_edge = Some(match norm.as_str() {
                    "sharp" | "hard" | "hardedge" | "crisp" => ScrollEdgeStyle::Hard,
                    "feather" | "soft" | "softfeather" => ScrollEdgeStyle::Soft,
                    _ => {
                        return Err(format!(
                            "unknown --container-scroll-edge '{val}' (expected sharp|hard|feather|soft)"
                        ));
                    }
                });
            }
            "--scroll-target" => {
                let val = next_arg_value(args, &mut i, "--scroll-target")?;
                let (key, y_raw) = val.rsplit_once(':').ok_or_else(|| {
                    format!("invalid --scroll-target '{val}' (expected <key>:<y>)")
                })?;
                if key.trim().is_empty() {
                    return Err(format!(
                        "invalid --scroll-target '{val}' (empty target key)"
                    ));
                }
                let parsed: f32 = y_raw
                    .trim()
                    .parse()
                    .map_err(|_| format!("invalid --scroll-target '{val}'"))?;
                if !parsed.is_finite() || parsed < 0.0 {
                    return Err(format!("invalid --scroll-target '{val}'"));
                }
                cfg.scroll_targets.push((key.trim().to_owned(), parsed));
            }
            "--compare" => {
                let val = next_arg_value(args, &mut i, "--compare")?;
                cfg.compare_mode = CompareMode::from_slug(&val)
                    .ok_or_else(|| format!("unknown --compare '{val}'"))?;
            }
            "--onion" => {
                let val = next_arg_value(args, &mut i, "--onion")?;
                let parsed: f32 = val.parse().map_err(|_| format!("invalid --onion '{val}'"))?;
                cfg.onion_opacity = parsed.clamp(0.0, 1.0);
            }
            "--bench" => {
                let val = next_arg_value(args, &mut i, "--bench")?.to_ascii_lowercase();
                cfg.bench_idx = match val.as_str() {
                    "switch" | "switches" | "toggles" | "0" => 0,
                    "slider" | "sliders" | "1" => 1,
                    "seg" | "segmented" | "2" => 2,
                    _ => return Err(format!("unknown --bench '{val}' (expected switch|sliders|segmented)")),
                };
            }
            "--seg-style" => {
                let val = next_arg_value(args, &mut i, "--seg-style")?.to_ascii_lowercase();
                cfg.seg_style = match val.as_str() {
                    "accent" | "blue" | "figma" => SegmentedStyle::Accent,
                    "elevated" | "capsule" | "standard" => SegmentedStyle::Elevated,
                    _ => return Err(format!("unknown --seg-style '{val}'")),
                };
            }
            "--theme" => {
                let val = next_arg_value(args, &mut i, "--theme")?.to_ascii_lowercase();
                match val.as_str() {
                    "dark" => cfg.dark = true,
                    "light" => cfg.dark = false,
                    _ => return Err(format!("unknown --theme '{val}' (expected dark|light)")),
                }
            }
            "--dark" => {
                cfg.dark = true;
            }
            "--light" => {
                cfg.dark = false;
            }
            "--hc" | "--high-contrast" => {
                cfg.high_contrast = true;
            }
            "--reduce-transparency" => {
                cfg.reduce_transparency = true;
            }
            "--reduce-motion" => {
                cfg.reduce_motion = true;
            }
            "--backdrop" => {
                let val = next_arg_value(args, &mut i, "--backdrop")?;
                cfg.backdrop = StudioBackdrop::from_slug(&val)
                    .ok_or_else(|| format!("unknown --backdrop '{val}'"))?;
            }
            "--window-size" => {
                let val = next_arg_value(args, &mut i, "--window-size")?;
                cfg.window_size = parse_window_size_dim(&val)
                    .ok_or_else(|| format!("invalid --window-size '{val}' (expected WxH)"))?;
            }
            "--size" => {
                let val = next_arg_value(args, &mut i, "--size")?;
                if let Some(dim) = parse_window_size_dim(&val) {
                    cfg.window_size = dim;
                } else {
                    cfg.size = parse_control_size_slug(&val)
                        .ok_or_else(|| format!("unknown --size '{val}'"))?;
                }
            }
            "--lab-specimen" => {
                let val = next_arg_value(args, &mut i, "--lab-specimen")?;
                cfg.lab_specimen = Some(
                    LabSpecimenKind::from_slug(&val)
                        .ok_or_else(|| format!("unknown --lab-specimen '{val}'"))?,
                );
            }
            "--lab-backdrop" => {
                let val = next_arg_value(args, &mut i, "--lab-backdrop")?;
                let lower = val.trim().to_ascii_lowercase().replace(['_', '-'], "");
                let parsed = if lower == "rainbow" || lower == "rainbowstripes" {
                    Some(LabBackdropKind::DiagonalStripesRuler)
                } else {
                    LabBackdropKind::from_slug(&val)
                };
                cfg.lab_backdrop =
                    Some(parsed.ok_or_else(|| format!("unknown --lab-backdrop '{val}'"))?);
            }
            "--lab-lock" => {
                let val = next_arg_value(args, &mut i, "--lab-lock")?.to_ascii_lowercase();
                cfg.lab_lock = Some(match val.as_str() {
                    "auto" | "none" | "off" => None,
                    "0.5" | "half" => Some(0.5),
                    "1" | "1.0" | "full" => Some(1.0),
                    _ => return Err(format!("unknown --lab-lock '{val}' (expected auto|0.5|1.0)")),
                });
            }
            "--lab-debug" => {
                let val = next_arg_value(args, &mut i, "--lab-debug")?;
                cfg.lab_debug = Some(
                    ShaderDebugView::from_slug(&val)
                        .ok_or_else(|| format!("unknown --lab-debug '{val}'"))?,
                );
            }
            "--lab-popover-side" => {
                let val = next_arg_value(args, &mut i, "--lab-popover-side")?.to_ascii_lowercase();
                cfg.lab_popover_side = Some(match val.as_str() {
                    "top" | "t" => PopoverArrowSide::Top,
                    "bottom" | "b" => PopoverArrowSide::Bottom,
                    "left" | "l" => PopoverArrowSide::Left,
                    "right" | "r" => PopoverArrowSide::Right,
                    "none" => PopoverArrowSide::None,
                    _ => return Err(format!("unknown --lab-popover-side '{val}'")),
                });
            }
            "--lab-popover-align" => {
                let val = next_arg_value(args, &mut i, "--lab-popover-align")?.to_ascii_lowercase();
                cfg.lab_popover_align = Some(match val.as_str() {
                    "start" | "s" => PopoverArrowAlign::Start,
                    "center" | "mid" | "c" => PopoverArrowAlign::Center,
                    "end" | "e" => PopoverArrowAlign::End,
                    _ => return Err(format!("unknown --lab-popover-align '{val}'")),
                });
            }
            "--lab-autoflick" => {
                cfg.lab_autoflick = true;
            }
            "--scale" => {
                let val = next_arg_value(args, &mut i, "--scale")?;
                let parsed: f32 = val
                    .parse()
                    .map_err(|_| format!("invalid --scale '{val}'"))?;
                if !parsed.is_finite() || parsed <= 0.0 {
                    return Err(format!("invalid --scale '{val}'"));
                }
                cfg.dpi_scale = parsed.clamp(1.0, 3.0);
            }
            "--lang" => {
                let val = next_arg_value(args, &mut i, "--lang")?.to_ascii_lowercase();
                match val.as_str() {
                    "en" => cfg.lang = MacLanguage::En,
                    "zh" => cfg.lang = MacLanguage::Zh,
                    _ => return Err(format!("unknown --lang '{val}' (expected en|zh)")),
                }
            }
            "--overlay" => {
                let val = next_arg_value(args, &mut i, "--overlay")?;
                let norm = val.trim().to_ascii_lowercase().replace('_', "-");
                if matches!(
                    norm.as_str(),
                    "notif+hud" | "notification+hud" | "notif-hud" | "notification-hud" | "both"
                ) {
                    cfg.initial_notification = true;
                    cfg.initial_hud = true;
                } else {
                    let parsed = parse_overlay_slug(&val)
                        .ok_or_else(|| format!("unknown --overlay '{val}'"))?;
                    match parsed {
                        OverlayKind::Notification => {
                            cfg.overlay = OverlayKind::Notification;
                            cfg.initial_notification = true;
                        }
                        OverlayKind::MiniHud => {
                            cfg.overlay = OverlayKind::MiniHud;
                            cfg.initial_hud = true;
                        }
                        other => cfg.overlay = other,
                    }
                }
            }
            "--trigger-overlay" => {
                let val = next_arg_value(args, &mut i, "--trigger-overlay")?;
                let norm = val.trim().to_ascii_lowercase().replace('_', "-");
                match norm.as_str() {
                    "menu" | "popover" | "alert" | "save" | "save-dialog" | "sheet"
                    | "tooltip" | "tip" | "notification" | "notif" | "hud" | "minihud"
                    | "notif+hud" | "notification+hud" | "notif-hud" | "notif-then-hud"
                    | "both" | "popup" | "save-popup" => {
                        cfg.trigger_overlay = Some(norm);
                    }
                    _ => return Err(format!("unknown --trigger-overlay '{val}'")),
                }
            }
            "--focus" => {
                let val = next_arg_value(args, &mut i, "--focus")?;
                cfg.focus_widget = Some(val);
            }
            "--caret-dt" => {
                let val = next_arg_value(args, &mut i, "--caret-dt")?;
                let parsed: f32 = val
                    .parse()
                    .map_err(|_| format!("invalid --caret-dt '{val}'"))?;
                if !parsed.is_finite() || parsed < 0.0 {
                    return Err(format!("invalid --caret-dt '{val}'"));
                }
                cfg.caret_dt_secs = Some(parsed);
            }
            "--search-query" => {
                let val = next_arg_value(args, &mut i, "--search-query")?;
                cfg.search_query = Some(val);
            }
            "--chrome-tab" => {
                let val = next_arg_value(args, &mut i, "--chrome-tab")?;
                let parsed: usize = val
                    .parse()
                    .map_err(|_| format!("invalid --chrome-tab '{val}' (expected 0..=3)"))?;
                if parsed > 3 {
                    return Err(format!("invalid --chrome-tab '{val}' (expected 0..=3)"));
                }
                cfg.chrome_tab = Some(parsed);
            }
            "--click" => {
                let val = next_arg_value(args, &mut i, "--click")?;
                cfg.click_keys.push(val);
            }
            "--click-xy" => {
                let val = next_arg_value(args, &mut i, "--click-xy")?;
                let (xs, ys) = val.split_once(',').ok_or_else(|| {
                    format!("invalid --click-xy '{val}' (expected <x>,<y>)")
                })?;
                let x: f32 = xs
                    .trim()
                    .parse()
                    .map_err(|_| format!("invalid --click-xy '{val}'"))?;
                let y: f32 = ys
                    .trim()
                    .parse()
                    .map_err(|_| format!("invalid --click-xy '{val}'"))?;
                if !x.is_finite() || !y.is_finite() {
                    return Err(format!("invalid --click-xy '{val}'"));
                }
                cfg.click_points.push((x, y));
            }
            "--press-key" => {
                let val = next_arg_value(args, &mut i, "--press-key")?;
                cfg.press_keys.push(val);
            }
            "--time-scale" => {
                let val = next_arg_value(args, &mut i, "--time-scale")?;
                let parsed: f32 = val
                    .parse()
                    .map_err(|_| format!("invalid --time-scale '{val}'"))?;
                cfg.time_scale = Some(parsed.clamp(0.0, 4.0));
            }
            "--snap" => {
                let val = next_arg_value(args, &mut i, "--snap")?;
                cfg.snap_path = Some(PathBuf::from(val));
            }
            "--at" => {
                let val = next_arg_value(args, &mut i, "--at")?;
                let parsed: f64 = val.parse().map_err(|_| format!("invalid --at '{val}'"))?;
                if !parsed.is_finite() || parsed < 0.0 {
                    return Err(format!("invalid --at '{val}'"));
                }
                cfg.at_secs = parsed;
            }
            "--no-inspector" => {
                cfg.inspector_open = false;
            }
            "--inspector" => {
                cfg.inspector_open = true;
            }
            _ => {
                cfg.rune_args.push(arg.clone());
            }
        }
        i += 1;
    }
    Ok(cfg)
}

/// Applies parsed CLI defaults onto a fresh [`StudioState`].
pub fn build_initial_state(cfg: &StudioCliConfig) -> StudioState {
    let mut state = StudioState::new();
    // When `--switch-from <src>` is set, boot on `<src>` so `--snap` performs a real interactive
    // sidebar click transition into `cfg.page` and captures Frame 1.
    state.active_page = cfg.switch_from.unwrap_or(cfg.page);
    state.compare_mode = cfg.compare_mode;
    state.onion_opacity = cfg.onion_opacity;
    state.active_bench_idx = cfg.bench_idx;
    state.bench_segmented_style = cfg.seg_style;
    state.backdrop = cfg.backdrop;
    state.inspector_open = cfg.inspector_open;
    if cfg.inspector_open {
        state.inspector_user_override = Some(true);
    }
    if let Some(tab) = cfg.chrome_tab {
        state.container_chrome_tab = tab.min(3);
    }
    if let Some(edge) = cfg.container_scroll_edge {
        state.container_scroll_edge = edge;
    }
    if let Some(ref query) = cfg.search_query {
        state.search_edit.replace_text(query);
        state.search_edit.set_caret(state.search_edit.text.len());
    }
    if let Some(ts) = cfg.time_scale {
        state.time_scale = ts;
    }
    state.set_dark(cfg.dark);
    state.theme = state
        .theme
        .with_high_contrast(cfg.high_contrast)
        .with_reduce_transparency(cfg.reduce_transparency)
        .with_reduce_motion(cfg.reduce_motion)
        .with_size(cfg.size)
        .with_dpi_scale(cfg.dpi_scale)
        .with_language(cfg.lang);
    state.window_width = cfg.window_size.0;
    state.window_height = cfg.window_size.1;
    if cfg.trigger_overlay.is_none() {
        if !matches!(cfg.overlay, OverlayKind::Notification | OverlayKind::MiniHud) {
            state.active_overlay = cfg.overlay;
        }
        if cfg.overlay == OverlayKind::Tooltip {
            state.tooltip_demo_open = true;
        }
        if cfg.overlay == OverlayKind::SaveDialog {
            let fn_id = state.modal_save_dialog.filename_id().as_str().to_owned();
            state.set_widget_focus(Some(&fn_id));
        }
        if cfg.initial_notification || cfg.overlay == OverlayKind::Notification {
            state.trigger_notification();
            state.notification_lane.snap_all_active();
        }
        if cfg.initial_hud || cfg.overlay == OverlayKind::MiniHud {
            state.trigger_system_hud();
            state.system_hud_slot.snap_active();
        }
    }

    if let Some(kind) = cfg.lab_specimen {
        state.select_lab_specimen(kind);
    }
    if let Some(bd) = cfg.lab_backdrop {
        state.lab_backdrop = bd;
    }
    if let Some(lock) = cfg.lab_lock {
        state.lab_spec.physics.active_lock = lock;
        state.lab_osc.active_spring.snap(lock.unwrap_or(0.0));
    }
    if let Some(dbg) = cfg.lab_debug {
        state.lab_debug_view = dbg;
    }
    if let Some(side) = cfg.lab_popover_side {
        state.lab_popover_side = side;
    }
    if let Some(align) = cfg.lab_popover_align {
        state.lab_popover_align = align;
    }
    if let Some(ts) = cfg.time_scale {
        state.lab_spec.physics.time_scale = ts.clamp(0.05, 4.0);
    }
    if cfg.lab_autoflick {
        if state.lab_specimen != LabSpecimenKind::FreeLens {
            // Start from 0.0 so Auto Flick produces a classic upward 0 -> 1 step-overshoot waveform.
            state.lab_osc.pos_spring.snap(0.0);
        }
        state.trigger_lab_auto_flick();
    }
    if let Some(ref focus_id) = cfg.focus_widget {
        state.set_widget_focus(Some(focus_id));
    }
    if let Some(dt_secs) = cfg.caret_dt_secs {
        state.caret_blink.set_deterministic_dt_secs(Some(dt_secs));
    }
    state
}

fn build_topbar(state: &StudioState, leading_inset: f32, trailing_inset: f32) -> El {
    let theme = &state.theme;
    let ui_theme = theme.with_size(ControlSize::Small);
    let theme_icon_overlay = state.theme_toggle_icon_overlay();

    // Standalone WWDC25 circular Liquid Glass island buttons (zero single-button Matryoshka capsules).
    // Uses physical Glass/Icon isolation + deterministic two-phase `80ms + 80ms` Sun/Moon swap with
    // `tx.color_motion(Spring::NONE)` so polarity never cross-fades through muddy grey.
    let theme_island = mac_toolbar_island_button_overlay(
        "tb-theme-toggle",
        theme_icon_overlay,
        ui_theme.tr("Toggle Light/Dark", "切换深浅外观"),
        false,
        state.window_active,
        |s: &mut StudioState, tx| {
            s.set_widget_focus_tx(None, tx);
            s.toggle_dark_with_transition(tx);
        },
        &ui_theme,
    );

    let leading_group = row()
        .key("studio-tb-leading-wrap")
        .gap(10.0)
        .center_y()
        .child(theme_island)
        .child(
            text(if state.active_page == StudioPageId::MotionLab {
                ui_theme.tr(
                    "macOS 27 · Optical & Physics Lab",
                    "macOS 27 · 光学与物理实验室",
                )
            } else {
                ui_theme.tr("macOS 27 · 1:1 Bench", "macOS 27 · 1:1 对账台")
            })
            .font(MacTypography::single_line(MacTextRole::Headline, false))
            .color(ui_theme.palette().label_primary),
        );

    let insp_island = mac_toolbar_island_button(
        "tb-inspector-toggle",
        &MacIcon::SIDEBAR_LEFT,
        ui_theme.tr("Toggle Inspector", "显隐检查器"),
        state.inspector_open,
        state.window_active,
        |s: &mut StudioState, tx| {
            s.set_widget_focus_tx(None, tx);
            s.toggle_inspector();
        },
        &ui_theme,
    );

    let bar = MacToolbar::new()
        .key("studio-main-toolbar")
        .height(STUDIO_TOPBAR_HEIGHT_DIP)
        .leading_inset(leading_inset)
        .trailing_inset(trailing_inset)
        .drag_window(true)
        .leading(leading_group)
        .trailing(insp_island)
        .build(&ui_theme);

    let (top_bg, bot_bg, sep) = if theme.reduce_transparency {
        if theme.dark {
            (
                srgb_rgba(24, 25, 32, 0.98),
                srgb_rgba(20, 21, 28, 0.98),
                Color::WHITE.alpha(0.14),
            )
        } else {
            (
                srgb_rgba(246, 247, 251, 0.98),
                srgb_rgba(240, 242, 247, 0.98),
                Color::BLACK.alpha(0.12),
            )
        }
    } else if theme.dark {
        (
            srgb_rgba(20, 24, 36, 0.48),
            srgb_rgba(14, 17, 26, 0.36),
            Color::WHITE.alpha(0.10),
        )
    } else {
        (
            srgb_rgba(255, 255, 255, 0.62),
            srgb_rgba(245, 248, 254, 0.48),
            Color::BLACK.alpha(0.08),
        )
    };

    // Pin strictly to the right of the full-height sidebar (`x >= STUDIO_SIDEBAR_WIDTH_DIP`) so
    // the content topbar bottom hairline NEVER cuts across the sidebar traffic-lights / SearchField zone.
    let mut host = el()
        .key("studio-topbar-glass")
        .pin(Some(STUDIO_SIDEBAR_WIDTH_DIP), Some(0.0), Some(0.0), None)
        .h(STUDIO_TOPBAR_HEIGHT_DIP)
        .gradient(top_bg, bot_bg)
        .border_sides([0.0, 0.0, ui_theme.hairline_dip(), 0.0], sep)
        .child(bar);
    if !theme.reduce_transparency && theme.backdrop_mode == GlassBackdropMode::InWindowBlur {
        host = host.backdrop_blur(24.0);
    }
    host
}

fn build_left_sidebar(state: &StudioState) -> El {
    let theme = &state.theme;
    let ui_theme = theme.with_size(ControlSize::Small);
    let palette = ui_theme.palette();

    // Official macOS 27 Full-Height Sidebar traffic lights inside dedicated `0..44 DIP` safe zone
    // (`x = 16 DIP`, vertically centered, wired to Win32 frameless window controls).
    let traffic_lights = MacTrafficLights::new()
        .key("studio-window-traffic-lights")
        .size(TrafficLightSize::Classic12)
        .window_active(state.window_active)
        .option_alt_held(state.option_alt_held)
        .on_close(|_: &mut StudioState, tx: &mut Tx| tx.close_window())
        .on_minimize(|_: &mut StudioState, tx: &mut Tx| tx.minimize())
        .on_zoom(|_: &mut StudioState, tx: &mut Tx| tx.toggle_maximized())
        .build(&ui_theme);

    // Module 1.1 Sidebar SearchField (`y = 48 DIP`, `12 DIP` L/R outer margin -> `w = sidebar_w - 24`,
    // `h = 28 DIP`, `r = 8 DIP` continuous squircle, zero horizontal divider below, pure `12 DIP` gap).
    let search_focused = state.focus.is_focused("studio-sidebar-search");
    let sidebar_search = MacSearchField::new(&state.search_edit)
        .key("studio-sidebar-search")
        .field_style(SearchFieldStyle::Sidebar)
        .width(None)
        .placeholder(ui_theme.tr("Filter 10 pages…", "搜索全部 10 个页面…"))
        .state(if search_focused {
            ControlState::Focus
        } else {
            ControlState::Rest
        })
        .window_active(state.window_active)
        .caret_blink(&state.caret_blink)
        .on_caret_blink(|s: &mut StudioState| &mut s.caret_blink)
        .on_edit(|s: &mut StudioState| &mut s.search_edit)
        .on_focus(|s: &mut StudioState, focused, _tx| {
            if focused {
                s.set_widget_focus(Some("studio-sidebar-search"));
            } else if s.focus.is_focused("studio-sidebar-search") {
                s.set_widget_focus(None);
            }
        })
        .build(&ui_theme);

    let matches = StudioPageId::filter_pages(&state.search_edit.text);
    let mut sb = MacSidebar::new()
        .key("studio-main-sidebar")
        .width(STUDIO_SIDEBAR_WIDTH_DIP)
        .mode(SidebarPresentationMode::EdgeToEdge)
        .density(SidebarRowDensity::Medium)
        .scroll_edge(ScrollEdgeStyle::Soft)
        .window_active(state.window_active)
        .traffic_lights(traffic_lights)
        .search_field(sidebar_search)
        .footer(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(
                    text("macOS 27.0.2")
                        .font(MacTypography::single_line(MacTextRole::Caption2, true))
                        .color(palette.label_secondary),
                )
                .child(
                    text(if theme.reduce_motion {
                        ui_theme.tr("Reduce Motion", "减弱动态")
                    } else if TIME_SCALE_PRESETS
                        .iter()
                        .any(|&p| (p - state.time_scale).abs() < 0.01)
                    {
                        ui_theme.tr("60fps Ready", "60fps 就绪")
                    } else {
                        ui_theme.tr("Custom Scale", "自定义倍率")
                    })
                    .font(MacTypography::single_line(MacTextRole::Caption2, false))
                    .color(palette.label_tertiary),
                ),
        );

    if matches.is_empty() {
        sb = sb.child(
            col()
                .w_full()
                .padding(12.0)
                .gap(4.0)
                .child(
                    text(ui_theme.tr("No matching pages", "未找到匹配页面"))
                        .font(MacTypography::style(MacTextRole::Subheadline, true))
                        .color(palette.label_secondary),
                )
                .child(
                    text(ui_theme.tr("Try \"glass\", \"lens\", or \"dock\".", "可尝试搜索 glass / lens / dock。"))
                        .font(MacTypography::style(MacTextRole::Footnote, false))
                        .color(palette.label_tertiary)
                        .wrap(),
                ),
        );
    } else {
        for sec_idx in 0..4usize {
            let section_pages: Vec<StudioPageId> = matches
                .iter()
                .copied()
                .filter(|p| p.section_index() == sec_idx)
                .collect();
            if section_pages.is_empty() {
                continue;
            }
            if sec_idx == 0 {
                // Mount top-level Overview & Foundations directly below the search bar without a
                // duplicate "1:1 Alignment Bench" section sub-header or redundant horizontal rule.
                for page in section_pages {
                    let selected = state.active_page == page;
                    sb = sb.item(
                        MacSidebarItem::new(
                            format!("sb-page-{}", page.slug()),
                            page.title(ui_theme.language),
                        )
                        .icon(page.icon())
                        .selected(selected)
                        .window_active(state.window_active)
                        .on_select_tx(move |s: &mut StudioState, tx: &mut Tx| {
                            s.select_page_tx(page, tx);
                        }),
                    );
                }
            } else {
                let mut section = MacSidebarSection::new(StudioPageId::section_title(
                    sec_idx,
                    ui_theme.language,
                ))
                .key(format!("studio-sb-sec-{sec_idx}"))
                .density(SidebarRowDensity::Medium)
                .window_active(state.window_active);
                for page in section_pages {
                    let selected = state.active_page == page;
                    section = section.item(
                        MacSidebarItem::new(
                            format!("sb-page-{}", page.slug()),
                            page.title(ui_theme.language),
                        )
                        .icon(page.icon())
                        .selected(selected)
                        .window_active(state.window_active)
                        .on_select_tx(move |s: &mut StudioState, tx: &mut Tx| {
                            s.select_page_tx(page, tx);
                        }),
                    );
                }
                sb = sb.section(section);
            }
        }
    }

    sb.build(&ui_theme)
}

#[allow(clippy::too_many_lines)]
fn populate_modal_overlays(state: &StudioState, host: &mut DualPlaneOverlayHost) {
    let theme = &state.theme;
    match state.active_overlay {
        OverlayKind::Alert => {
            // Native macOS modal Alert: `260 DIP` Tier-4 UltraThick glass, `56×56 DIP` app icon,
            // zero black full-screen scrim, HIG `[ Cancel ]` LEFT / `[ Save ]` (blue primary) RIGHT.
            let mut alert = MacAlert::new(
                theme.tr("Do you want to save changes?", "是否存储对文稿的更改？"),
                theme.tr(
                    "Your recent edits will be lost if you close without saving.",
                    "如果不存储，您最近所做的更改将会丢失。",
                ),
            )
            .key("studio-modal-alert")
            .key_prefix("studio-modal-alert")
            .icon(&MacIcon::SPARKLES)
            .layout(state.overlay_alert_layout)
            .overlay(false);

            if state.overlay_alert_layout == AlertLayout::Stacked {
                alert = alert
                    .action(AlertAction::primary(theme.tr("Save", "存储")).on_press(
                        |s: &mut StudioState| {
                            s.overlay_menu_last_action = "Alert: Save".to_owned();
                            s.active_overlay = OverlayKind::None;
                        },
                    ))
                    .action(
                        AlertAction::destructive(theme.tr("Don't Save", "不存储")).on_press(
                            |s: &mut StudioState| {
                                s.overlay_menu_last_action = "Alert: Don't Save".to_owned();
                                s.active_overlay = OverlayKind::None;
                            },
                        ),
                    )
                    .action(AlertAction::cancel(theme.tr("Cancel", "取消")).on_press(
                        |s: &mut StudioState| {
                            s.active_overlay = OverlayKind::None;
                        },
                    ));
            } else {
                alert = alert
                    .action(AlertAction::cancel(theme.tr("Cancel", "取消")).on_press(
                        |s: &mut StudioState| {
                            s.active_overlay = OverlayKind::None;
                        },
                    ))
                    .action(AlertAction::primary(theme.tr("Save", "存储")).on_press(
                        |s: &mut StudioState| {
                            s.overlay_menu_last_action = "Alert: Save".to_owned();
                            s.active_overlay = OverlayKind::None;
                        },
                    ));
            }

            // Explicit `Transition::none()` + `Spring::NONE` on the modal host wrapper guarantees
            // `MacAlert` never inherits Rune's default `300 ms` `0.0 -> 1.0` fade-in and renders
            // visibly at Frame 0 immediately upon clicking `ov-trig-alert`. Using `.modal(true, ...)`
            // directly on the `260 DIP` alert card (with `no_shadow_margin()`, since the centered
            // full-window host already provides > 300 DIP unclipped shadow headroom) ensures clicks
            // inside the alert body NEVER bubble to dismissal while outside clicks & Escape close it.
            host.push_dialog_modal(
                el().key("studio-modal-alert-host")
                    .w_full()
                    .h_full()
                    .center()
                    .transition(Transition::none())
                    .motion(Spring::NONE)
                    .child(
                        alert
                            .no_shadow_margin()
                            .build(theme)
                            .modal(true, |s: &mut StudioState| {
                                s.active_overlay = OverlayKind::None;
                            }),
                    ),
            );
        }
        OverlayKind::SaveDialog => {
            // Modal SaveDialog pushes its open File Format / Where PopUpButton menus into
            // Plane B (`TopmostFloatingLayer`), strictly ABOVE the modal dialog itself!
            let mut topmost_menus = Vec::new();
            let dlg = pages::overlays::build_interactive_save_dialog(
                state,
                true,
                &mut topmost_menus,
            );
            host.push_dialog_modal(dlg);
            host.extend_topmost(topmost_menus);
        }
        OverlayKind::Sheet => {
            // Plane A (`ContentModalLayer`, strictly clipped `y >= STUDIO_TOPBAR_HEIGHT_DIP = 46pt`):
            // MacSheet and its dimming scrim slide out below the topbar and NEVER darken or cover
            // the window titlebar or Red/Yellow/Green traffic lights!
            let sheet = MacSheet::new()
                .key("studio-modal-sheet")
                .title(theme.tr("Export Workspace Copy", "导出工作区副本"))
                .subtitle(theme.tr(
                    "Choose export options before saving a copy to your destination folder.",
                    "选择导出选项后即可将当前工作区副本存储至目标文件夹。",
                ))
                .width(420.0)
                .content_padding(20.0)
                .overlay(true)
                .motion_state(state.overlay_sheet_motion)
                .child(
                    row()
                        .w_full()
                        .justify_between()
                        .center_y()
                        .child(
                            text(theme.tr(
                                "Include Light & Dark variants",
                                "同时包含深色与浅色外观变体",
                            ))
                            .font(MacTypography::style(MacTextRole::Body, false))
                            .color(theme.palette().label_primary),
                        )
                        .child(
                            MacSwitch::new(state.overlay_sheet_include_variants)
                                .key("studio-sheet-variants-sw")
                                .size(ControlSize::Small)
                                .label(theme.tr(
                                    "Include Light & Dark variants",
                                    "包含深色与浅色变体",
                                ))
                                .hide_label()
                                .on_toggle(|s: &mut StudioState| {
                                    s.overlay_sheet_include_variants =
                                        !s.overlay_sheet_include_variants;
                                })
                                .build(theme),
                        ),
                )
                .footer(
                    row()
                        .w_full()
                        .justify_end()
                        .gap(8.0)
                        .child(
                            MacButton::new(theme.tr("Cancel", "取消"))
                                .key("studio-sheet-cancel")
                                .size(ControlSize::Large)
                                .on_press(|s: &mut StudioState| {
                                    s.overlay_sheet_motion
                                        .set_open(false, s.theme.reduce_motion);
                                    s.active_overlay = OverlayKind::None;
                                })
                                .build(theme),
                        )
                        .child(
                            MacButton::new(theme.tr("Export", "导出"))
                                .key("studio-sheet-done")
                                .size(ControlSize::Large)
                                .role(ButtonRole::Prominent)
                                .on_press(|s: &mut StudioState| {
                                    s.overlay_menu_last_action = "Exported Copy".to_owned();
                                    s.overlay_sheet_motion
                                        .set_open(false, s.theme.reduce_motion);
                                    s.active_overlay = OverlayKind::None;
                                })
                                .build(theme),
                        ),
                )
                .build(theme);
            host.push_content_modal(sheet);
        }
        _ => {}
    }
}

/// Top-level Rune view function for `macos-kit-studio`.
pub fn studio_view(state: &StudioState, cx: &mut Cx<StudioState>) -> El {
    let mut overlay_layer = Vec::new();
    let page_el = pages::render_page(state, &mut overlay_layer);

    let insets = cx.chrome_insets();
    let topbar = build_topbar(state, 12.0, insets.trailing.max(12.0));
    let left_sidebar = build_left_sidebar(state);
    let center_stage = stage::build_stage(state, page_el);

    // Full-height workspace row extends UNDER the floating `44pt` frosted glass topbar so scrolling
    // cards glide smoothly beneath it with real live GPU blur penetration.
    let mut body = row()
        .key("studio-workspace-row")
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(left_sidebar)
        .child(center_stage);

    if state.inspector_open {
        body = body.child(inspector::build_inspector(state));
    }

    // Window-level Dual-Plane OverlayHost:
    // - Plane A (`macos-overlay-content-modal`, `y >= 44pt`): MacSheet & scrim (never dims topbar!)
    // - DialogModalLayer (`macos-overlay-dialog-modal`): MacSaveDialog & scrimless MacAlert
    // - Plane B (`macos-overlay-topmost-floating`): MacMenu+submenu, PopUpButton menus (including
    //   those opened from inside modal SaveDialog!), MacPopover, MacTooltip, Notification, MiniHud.
    let mut overlay_host = DualPlaneOverlayHost::new(STUDIO_TOPBAR_HEIGHT_DIP)
        .time_scale(state.effective_time_scale());
    populate_modal_overlays(state, &mut overlay_host);
    overlay_host.extend_topmost(overlay_layer);
    pages::overlays::push_transient_lanes(state, &mut overlay_host);

    el().key("studio-root")
        .w_full()
        .h_full()
        .fill(state.theme.window_bg())
        .on_layout_tx(|s: &mut StudioState, rect, tx| {
            if !s.on_window_size_changed(rect[2], rect[3]) {
                tx.live_only();
            }
        })
        .on_background_press_tx(|s: &mut StudioState, tx: &mut Tx| {
            s.close_inputs_popups();
            s.set_widget_focus_tx(None, tx);
        })
        .on_key_preview(|s: &mut StudioState, ev: &KeyEvent, tx: &mut Tx| {
            if ev.key == Key::Escape {
                // Preserve MacSearchField Stage-1 Escape (clear text while keeping focus) when no
                // floating overlay is open above the search box.
                if !s.has_open_transient_overlay() && s.focused_search_has_text() {
                    return false;
                }
                let dismissed = s.dismiss_topmost_overlay();
                if dismissed && s.focus.focused().is_none() {
                    tx.blur();
                }
                dismissed
            } else if ev.key == Key::Tab {
                s.cycle_dialog_focus_tx(ev.mods.shift, tx)
            } else {
                false
            }
        })
        .child(stage::build_backdrop(
            StudioBackdrop::VividTahoeWallpaper,
            state.theme.dark,
        ))
        .child(body)
        .child(topbar)
        .children(overlay_host.build_layers())
}

fn on_poll_state(state: &mut StudioState, now_secs: f64, tx: &mut Tx) -> bool {
    state.poll(now_secs, tx)
}

fn on_modifiers_changed(state: &mut StudioState, mods: Mods, tx: &mut Tx) {
    if state.option_alt_held != mods.alt {
        state.option_alt_held = mods.alt;
        tx.instant();
    }
}

fn parse_cli_key_event(raw: &str) -> Result<KeyEvent, String> {
    let norm = raw.trim().to_ascii_lowercase().replace('_', "-");
    let (key, mods) = match norm.as_str() {
        "up" | "arrow-up" => (Key::Up, Mods::default()),
        "down" | "arrow-down" => (Key::Down, Mods::default()),
        "left" | "arrow-left" => (Key::Left, Mods::default()),
        "right" | "arrow-right" => (Key::Right, Mods::default()),
        "tab" => (Key::Tab, Mods::default()),
        "shift-tab" | "backtab" => (
            Key::Tab,
            Mods {
                shift: true,
                ..Mods::default()
            },
        ),
        "escape" | "esc" => (Key::Escape, Mods::default()),
        "enter" | "return" => (Key::Enter, Mods::default()),
        "backspace" => (Key::Backspace, Mods::default()),
        "delete" => (Key::Delete, Mods::default()),
        "home" => (Key::Home, Mods::default()),
        "end" => (Key::End, Mods::default()),
        "space" => (Key::Text(" ".to_owned()), Mods::default()),
        _ => return Err(format!("unknown --press-key '{raw}'")),
    };
    Ok(KeyEvent { key, mods })
}

fn click_runtime_key(rt: &mut Runtime<StudioState>, key: &str) -> Result<(), String> {
    let rect = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key))
        .map(|e| e.rect)
        .ok_or_else(|| format!("--snap interactive target element '{key}' not found in scene"))?;
    let (cx, cy) = (rect[0] + rect[2] * 0.5, rect[1] + rect[3] * 0.5);
    rt.pointer_move(cx, cy);
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    Ok(())
}

fn scroll_target_runtime(rt: &mut Runtime<StudioState>, key: &str, y_dip: f32) {
    let key_owned = key.to_owned();
    rt.update(move |s, tx| {
        tx.stop_scroll(&key_owned);
        tx.scroll_to_y(&key_owned, y_dip);
        if key_owned == "cont-scroll-viewport" {
            let max_y = s.container_scroll_state.max_scroll_y();
            let clamped = if max_y > 0.0 {
                y_dip.clamp(0.0, max_y)
            } else {
                y_dip.max(0.0)
            };
            s.container_scroll_state.sync_offset_y_hint(clamped);
        }
    });
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
}

fn scroll_stage_runtime(rt: &mut Runtime<StudioState>, y_dip: f32) {
    scroll_target_runtime(rt, "studio-stage-scroll", y_dip);
}

/// Renders a deterministic headless GPU PNG snapshot via `Gpu::test_headless()`, supporting
/// interactive route-switch Frame-1 (`--switch-from`), real overlay trigger Frame-0/settled
/// (`--trigger-overlay`), scroll positioning (`--scroll-y`), repeatable pointer clicks (`--click`),
/// keyboard navigation (`--press-key`), and deterministic caret phase (`--caret-dt`).
pub fn render_snapshot_to_png(cfg: &StudioCliConfig, out_path: &Path) -> Result<(u32, u32), String> {
    let gpu = Gpu::test_headless()
        .ok_or_else(|| "Gpu::test_headless() returned None (no compatible GPU adapter)".to_owned())?;
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let scale = cfg.dpi_scale;
    let (w_dip, h_dip) = cfg.window_size;
    let init_state = build_initial_state(cfg);
    let dark = init_state.theme.dark;

    let pw = (w_dip * scale).round().max(1.0) as u32;
    let ph = (h_dip * scale).round().max(1.0) as u32;
    let target = Offscreen::new(&gpu.device, pw, ph);

    let mut rt = Runtime::new(init_state, studio_view, (w_dip, h_dip), Env::new(dark, scale));
    rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
    rt.poll = Some(on_poll_state);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);

    if let Some(ref focus_id) = cfg.focus_widget
        && cfg.switch_from.is_none()
    {
        let id = focus_id.clone();
        rt.update(|_, tx| tx.focus(id, false));
        rt.frame(0.0);
    }

    // 1. Optional interactive route-switch capture (`--switch-from <src> --page <dst>`):
    //    Pre-render `<src>` onto the SAME GPU offscreen target, click `sb-page-<dst>`, and step
    //    exactly 1 frame (Frame 1) to expose any stale backdrop ghosting or cross-fade!
    if cfg.switch_from.is_some() {
        if let Some(pre_y) = cfg.scroll_before_dip {
            scroll_stage_runtime(&mut rt, pre_y);
        }
        macos_optical::render_runtime_to_offscreen(
        &mut renderer,
        &gpu.device,
        &gpu.queue,
        &target,
        &mut rt,
    );
        let nav_key = format!("sb-page-{}", cfg.page.slug());
        click_runtime_key(&mut rt, &nav_key)?;
        rt.frame(1.0 / 60.0);
    }

    // 2. Optional stage & named scroll container positioning before clicks / capture.
    if let Some(scroll_y) = cfg.scroll_y_dip {
        scroll_stage_runtime(&mut rt, scroll_y);
    }
    if let Some(container_y) = cfg.container_scroll_y_dip {
        scroll_target_runtime(&mut rt, "cont-scroll-viewport", container_y);
    }
    for (target_key, target_y) in &cfg.scroll_targets {
        scroll_target_runtime(&mut rt, target_key, *target_y);
    }

    // 3. Repeatable real pointer clicks (`--click <key>` / `--click-xy <x>,<y>`) and key presses.
    for key in &cfg.click_keys {
        click_runtime_key(&mut rt, key)?;
        rt.frame(1.0 / 60.0);
    }
    for &(px, py) in &cfg.click_points {
        rt.pointer_move(px, py);
        rt.pointer_down(px, py);
        rt.pointer_up(px, py);
        rt.frame(1.0 / 60.0);
    }
    for key_name in &cfg.press_keys {
        let ev = parse_cli_key_event(key_name)?;
        rt.key(ev);
        rt.frame(1.0 / 60.0);
    }

    // 4. Optional real overlay trigger click (`--trigger-overlay <kind>`):
    //    Pre-render the settled base page, click the live trigger button, and step `dt = 0.0`
    //    (exact Frame 0 of the newly mounted overlay).
    if let Some(ref trig) = cfg.trigger_overlay {
        macos_optical::render_runtime_to_offscreen(
        &mut renderer,
        &gpu.device,
        &gpu.queue,
        &target,
        &mut rt,
    );
        match trig.as_str() {
            "menu" => click_runtime_key(&mut rt, "ov-trig-menu")?,
            "popover" => click_runtime_key(&mut rt, "ov-trig-popover")?,
            "alert" => click_runtime_key(&mut rt, "ov-trig-alert")?,
            "save" | "save-dialog" => click_runtime_key(&mut rt, "ov-trig-save")?,
            "sheet" => click_runtime_key(&mut rt, "ov-trig-sheet")?,
            "tooltip" | "tip" => click_runtime_key(&mut rt, "ov-trig-tooltip")?,
            "notification" | "notif" => click_runtime_key(&mut rt, "ov-trig-notif")?,
            "hud" | "minihud" => click_runtime_key(&mut rt, "ov-trig-hud")?,
            "notif+hud" | "notification+hud" | "notif-hud" | "notif-then-hud" | "both" => {
                click_runtime_key(&mut rt, "ov-trig-notif")?;
                rt.frame(1.0 / 60.0);
                click_runtime_key(&mut rt, "ov-trig-hud")?;
            }
            "popup" => click_runtime_key(&mut rt, "inp-popup")?,
            "save-popup" => {
                click_runtime_key(&mut rt, "ov-trig-save")?;
                rt.frame(1.0 / 60.0);
                click_runtime_key(&mut rt, "modal-save-dialog::format-popup")?;
            }
            other => return Err(format!("unsupported --trigger-overlay '{other}'")),
        }
        rt.frame(0.0);
    }

    // 5. Optional deterministic timeline advance (`--at <secs>`, e.g. `0.4` for settled overlays).
    if cfg.at_secs > 0.0 {
        let step = 1.0 / 120.0;
        let mut elapsed = 0.0;
        while elapsed + step < cfg.at_secs {
            rt.frame(step);
            elapsed += step;
        }
        let rem = (cfg.at_secs - elapsed).max(0.0);
        if rem > 0.0 {
            rt.frame(rem);
        }
    } else if cfg.switch_from.is_none() && cfg.trigger_overlay.is_none() {
        rt.frame(1.0 / 60.0);
    }

    // Re-lock deterministic caret phase if an interactive `--click` triggered `notify_activity()`.
    if let Some(dt_secs) = cfg.caret_dt_secs
        && rt.state.caret_blink.deterministic_dt_secs() != Some(dt_secs)
    {
        rt.update(|s, _| s.caret_blink.set_deterministic_dt_secs(Some(dt_secs)));
        rt.frame(0.0);
    }

    macos_optical::render_runtime_to_offscreen(
        &mut renderer,
        &gpu.device,
        &gpu.queue,
        &target,
        &mut rt,
    );
    let rgba = target.read(&gpu.device);

    if let Some(parent) = out_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create parent directory: {e}"))?;
    }
    let file = File::create(out_path)
        .map_err(|e| format!("failed to create PNG '{}': {e}", out_path.display()))?;
    let writer = BufWriter::new(file);
    let mut encoder = png::Encoder::new(writer, pw, ph);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut png_writer = encoder
        .write_header()
        .map_err(|e| format!("failed to write PNG header: {e}"))?;
    png_writer
        .write_image_data(&rgba)
        .map_err(|e| format!("failed to write PNG pixels: {e}"))?;

    Ok((pw, ph))
}

fn main() {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    let cfg = match parse_cli_args(&raw_args) {
        Ok(c) => c,
        Err(err) => {
            eprintln!("macos-kit-studio: {err}");
            std::process::exit(2);
        }
    };

    if let Some(snap_path) = &cfg.snap_path {
        match render_snapshot_to_png(&cfg, snap_path) {
            Ok((pw, ph)) => {
                println!(
                    "Rendered {} ({}x{} px @ {:.2}x DPI) -> {}",
                    cfg.page.slug(),
                    pw,
                    ph,
                    cfg.dpi_scale,
                    snap_path.display()
                );
                return;
            }
            Err(err) => {
                eprintln!("macos-kit-studio --snap failed: {err}");
                std::process::exit(1);
            }
        }
    }

    let scheme = if cfg.dark {
        ColorScheme::Dark
    } else {
        ColorScheme::Light
    };
    let rune_args = cfg.rune_args.clone();
    let mut spec = AppSpec::new(
        "macOS 27 Component Studio",
        cfg.window_size,
        StudioState::new,
        studio_view,
    );
    spec.min_size = Some((1020.0, 680.0));
    spec.families = (MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
    spec.poll = Some(on_poll_state);

    if let Err(err) = App::new(spec)
        .compositor(macos_optical::OpticalCompositor::new())
        .init(move || {
            let mut st = build_initial_state(&cfg);
            st.load_saved_optical_presets_from_disk();
            st
        })
        .args(rune_args)
        .titlebar(Titlebar::new(STUDIO_TOPBAR_HEIGHT_DIP).controls(false))
        .color_scheme(scheme)
        .on_modifiers(on_modifiers_changed)
        .try_run()
    {
        eprintln!("macos-kit-studio error: {err}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests;

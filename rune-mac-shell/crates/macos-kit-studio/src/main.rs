//! `macos-kit-studio` — Interactive macOS 27 (Liquid Glass) Component Workbench & Motion Lab.
//!
//! Pure Rune + `macos-kit` workbench (`#![forbid(unsafe_code)]`, zero Win32 deps, zero PNG assets).

#![forbid(unsafe_code)]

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
        renderer.render_runtime_to_offscreen(&gpu.device, &gpu.queue, &target, &mut rt);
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
        renderer.render_runtime_to_offscreen(&gpu.device, &gpu.queue, &target, &mut rt);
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

    renderer.render_runtime_to_offscreen(&gpu.device, &gpu.queue, &target, &mut rt);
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
mod tests {
    use super::*;

    #[test]
    fn cli_parser_handles_all_studio_flags_and_forwards_rune_args() {
        let argv: Vec<String> = [
            "--page",
            "motion-lab",
            "--theme",
            "light",
            "--hc",
            "--backdrop",
            "white",
            "--size",
            "xl",
            "--scale",
            "2.0",
            "--lang",
            "zh",
            "--overlay",
            "menu",
            "--time-scale",
            "0.25",
            "--at",
            "0.5",
            "--snap",
            "out.png",
            "--tree",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();

        let cfg = parse_cli_args(&argv).expect("valid cli args");
        assert_eq!(cfg.page, StudioPageId::MotionLab);
        assert!(!cfg.dark);
        assert!(cfg.high_contrast);
        assert_eq!(cfg.backdrop, StudioBackdrop::PureWhite);
        assert_eq!(cfg.size, ControlSize::ExtraLarge);
        assert_eq!(cfg.dpi_scale, 2.0);
        assert_eq!(cfg.lang, MacLanguage::Zh);
        assert_eq!(cfg.overlay, OverlayKind::Menu);
        assert_eq!(cfg.time_scale, Some(0.25));
        assert_eq!(cfg.at_secs, 0.5);
        assert_eq!(cfg.snap_path, Some(PathBuf::from("out.png")));
        assert_eq!(cfg.rune_args, vec!["--tree".to_owned()]);

        let err = parse_cli_args(&["--page".to_owned(), "nonexistent".to_owned()]);
        assert!(err.is_err());
    }

    #[test]
    fn all_ten_pages_and_search_filtering_layout_cleanly_in_runtime() {
        for page in StudioPageId::ALL {
            let mut st = StudioState::new();
            st.select_page(page);
            let mut rt = Runtime::new(st, studio_view, STUDIO_WINDOW_SIZE, Env::new(true, 1.5));
            rt.frame(0.0);
            rt.frame(1.0 / 60.0);

            let expected_stage_key = format!("stage-body-{}", page.slug());
            assert!(
                rt.elements()
                    .iter()
                    .any(|e| e.key.as_deref() == Some(expected_stage_key.as_str())),
                "missing stage body element for page {:?}",
                page
            );
        }

        // Verify sidebar search filtering affects visible sidebar item keys cleanly.
        let mut st = StudioState::new();
        st.search_edit.replace_text("Dock");
        let mut rt = Runtime::new(st, studio_view, STUDIO_WINDOW_SIZE, Env::new(true, 1.5));
        rt.frame(0.0);
        let elems = rt.elements();
        assert!(
            elems
                .iter()
                .any(|e| e.key.as_deref() == Some("sb-page-motion-lab")),
            "Dock query must keep Motion Lab item in sidebar"
        );
        assert!(
            !elems
                .iter()
                .any(|e| e.key.as_deref() == Some("sb-page-buttons")),
            "Dock query should filter out unrelated Buttons item"
        );

        // Verify dual-plane modal isolation:
        // - Sheet mounts strictly inside Plane A (`macos-overlay-content-modal`, `y >= 46pt`) so
        //   topbar & traffic lights are NEVER covered or dimmed!
        // - Alert & SaveDialog mount in DialogModalLayer (`macos-overlay-dialog-modal`).
        for (ov, expected_host, min_y) in [
            (OverlayKind::Sheet, "macos-overlay-content-modal", STUDIO_TOPBAR_HEIGHT_DIP),
            (OverlayKind::Alert, "macos-overlay-dialog-modal", 0.0),
            (OverlayKind::SaveDialog, "macos-overlay-dialog-modal", 0.0),
        ] {
            let mut st = StudioState::new();
            st.select_page(StudioPageId::Overlays);
            st.active_overlay = ov;
            let mut rt = Runtime::new(st, studio_view, STUDIO_WINDOW_SIZE, Env::new(true, 1.5));
            rt.frame(0.0);
            let host = rt
                .elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some(expected_host))
                .unwrap_or_else(|| panic!("{expected_host} present for {ov:?}"));
            assert!(
                (host.rect[1] - min_y).abs() < 0.5,
                "{expected_host} must start at y={min_y}, got {:?}",
                host.rect
            );
            assert!(host.rect[2] >= 1300.0 && host.rect[3] >= 800.0);
        }
    }

    #[test]
    fn motion_lab_optical_1280x820_zero_overflow_hittest_and_switch_toggles_once() {
        let find_el = |rt: &Runtime<StudioState>, key: &str| -> Option<[f32; 4]> {
            rt.elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some(key))
                .map(|e| e.rect)
        };
        let click_key = |rt: &mut Runtime<StudioState>, key: &str| {
            let r = find_el(rt, key).unwrap_or_else(|| panic!("expected keyed element '{key}'"));
            let (cx, cy) = (r[0] + r[2] * 0.5, r[1] + r[3] * 0.5);
            rt.pointer_move(cx, cy);
            rt.pointer_down(cx, cy);
            rt.pointer_up(cx, cy);
        };

        // Dimension D1: Exact 1280x820 DIP box-model zero overflow & 100% hit-test accuracy
        let win = (1280.0_f32, 820.0_f32);
        let mut st = StudioState::new();
        st.select_page(StudioPageId::MotionLab);
        st.theme.language = MacLanguage::Zh;
        st.window_width = win.0;
        let mut rt = Runtime::new(st, studio_view, win, Env::new(true, 1.5));
        rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);

        // Verify key panel geometry fits strictly inside 1280x820 with zero overflow
        for panel_key in [
            "lab-center-topbar",
            "lab-stage-1x-card",
            "lab-loupe-4x-card",
            "lab-cross-section-card",
            "lab-oscilloscope-card",
            "lab-tuning-rack",
            "lab-rack-sticky-footer",
        ] {
            let r = find_el(&rt, panel_key)
                .unwrap_or_else(|| panic!("D1 missing lab panel '{panel_key}'"));
            assert!(
                r[0] >= -0.5
                    && r[1] >= -0.5
                    && r[0] + r[2] <= win.0 + 0.5
                    && r[1] + r[3] <= win.1 + 0.5
                    && r[2] > 20.0
                    && r[3] > 20.0,
                "D1 panel '{panel_key}' overflowed 1280x820 bounds: {r:?}"
            );
        }

        // Verify all 10 specimen capsules hit-test cleanly at 1280x820 with zero overlap
        assert_eq!(LabSpecimenKind::ALL.len(), 10);
        let mut t = 0.05;
        for kind in LabSpecimenKind::ALL {
            let key = format!("lab-spec-{}", kind.slug());
            click_key(&mut rt, &key);
            rt.frame(t);
            t += 1.0 / 60.0;
            assert_eq!(
                rt.state.lab_specimen, kind,
                "D1 specimen capsule '{key}' failed hit-test"
            );
        }

        // Verify Popover 12-Way inline 4x3 arrow buttons (all 12 combinations) hit-test 100%
        click_key(&mut rt, "lab-spec-popover-12way");
        rt.frame(t);
        t += 1.0 / 60.0;
        for (si, side) in PopoverArrowSide::SIDES_4.iter().copied().enumerate() {
            click_key(&mut rt, &format!("lab-pop-side-{si}"));
            rt.frame(t);
            t += 1.0 / 60.0;
            assert_eq!(rt.state.lab_popover_side, side);
            for (ai, align) in PopoverArrowAlign::ALL.iter().copied().enumerate() {
                click_key(&mut rt, &format!("lab-pop-align-{ai}"));
                rt.frame(t);
                t += 1.0 / 60.0;
                assert_eq!(rt.state.lab_popover_align, align);
            }
        }

        // Dimension D2: Double-click single parameter row resets ONLY that parameter to preset
        click_key(&mut rt, "lab-spec-switch");
        rt.frame(t);
        t += 1.0 / 60.0;
        let preset_ior = rt.state.lab_spec.optical.ior;
        rt.update(|s, _| {
            s.lab_spec.optical.ior = 1.92;
            s.lab_spec.optical.dispersion = 0.18;
            s.wall_clock_secs = 10.0;
        });
        rt.frame(t);
        t += 1.0 / 60.0;
        click_key(&mut rt, "lab-param-row-ior");
        rt.update(|s, _| s.wall_clock_secs = 10.18);
        rt.frame(t);
        t += 1.0 / 60.0;
        click_key(&mut rt, "lab-param-row-ior");
        rt.frame(t);
        assert!(
            (rt.state.lab_spec.optical.ior - preset_ior).abs() < 1e-5,
            "D2 double-clicking IOR row must reset IOR to {preset_ior}, got {}",
            rt.state.lab_spec.optical.ior
        );
        assert!(
            (rt.state.lab_spec.optical.dispersion - 0.18).abs() < 1e-5,
            "D2 double-clicking IOR must not alter unrelated dispersion"
        );

        // Dimension A3: Settled Optical Lab emits ZERO idle redraws across 2 seconds (120 polls)
        let mut idle_redraws = 0usize;
        for frame_idx in 0..120 {
            let now = 20.0 + frame_idx as f64 / 60.0;
            rt.update(|s, tx| {
                if s.poll(now, tx) {
                    idle_redraws += 1;
                }
            });
        }
        assert_eq!(
            idle_redraws, 0,
            "A3 settled Optical Lab must emit 0 idle GPU redraws over 2s, got {idle_redraws}"
        );

        // Verify clicking MacSwitch knob and track each toggle exactly once (no double-fire)
        // in standard 1440x900 workspace viewport where `live-sw-wifi` sits above the fold.
        let mut sw_st = StudioState::new();
        sw_st.select_page(StudioPageId::Toggles);
        sw_st.theme.control_size = ControlSize::Medium;
        sw_st.switch_wifi = false;
        let mut sw_rt = Runtime::new(sw_st, studio_view, STUDIO_WINDOW_SIZE, Env::new(true, 1.5));
        sw_rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
        sw_rt.frame(0.0);
        let sw = sw_rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("live-sw-wifi"))
            .expect("live-sw-wifi present");
        let (kx, ky) = (sw.rect[0] + 14.0, sw.rect[1] + sw.rect[3] * 0.5);
        sw_rt.pointer_move(kx, ky);
        sw_rt.pointer_down(kx, ky);
        sw_rt.pointer_up(kx, ky);
        sw_rt.frame(1.0 / 60.0);
        assert!(
            sw_rt.state.switch_wifi,
            "clicking MacSwitch knob must toggle Off -> On exactly once"
        );
        let (tx_x, tx_y) = (sw.rect[0] + 8.0, sw.rect[1] + sw.rect[3] * 0.5);
        sw_rt.pointer_move(tx_x, tx_y);
        sw_rt.pointer_down(tx_x, tx_y);
        sw_rt.pointer_up(tx_x, tx_y);
        sw_rt.frame(2.0 / 60.0);
        assert!(
            !sw_rt.state.switch_wifi,
            "clicking MacSwitch track must toggle On -> Off exactly once"
        );
    }

    #[test]
    fn headless_gpu_renders_overview_and_motion_lab_pngs() {
        if Gpu::test_headless().is_none() {
            eprintln!("macos-kit-studio: skipping headless PNG test (no GPU adapter)");
            return;
        }
        let dir = std::env::temp_dir().join("macos_kit_studio_unit_snaps");
        for (page, backdrop, dark, file) in [
            (
                StudioPageId::Overview,
                StudioBackdrop::VividTahoeWallpaper,
                true,
                "studio_test_overview.png",
            ),
            (
                StudioPageId::MotionLab,
                StudioBackdrop::SplitLightDark,
                false,
                "studio_test_motion_lab.png",
            ),
        ] {
            let cfg = StudioCliConfig {
                page,
                backdrop,
                dark,
                dpi_scale: 1.0,
                ..Default::default()
            };
            let out = dir.join(file);
            let (pw, ph) = render_snapshot_to_png(&cfg, &out).expect("render png");
            assert_eq!(pw, 1440);
            assert_eq!(ph, 900);
            let meta = std::fs::metadata(&out).expect("png file exists");
            assert!(meta.len() > 4_000, "png file unexpectedly tiny");
        }
    }

    #[test]
    fn phase_a_figma_reference_and_pixel_diff_compute_for_switches_sliders_segmented() {
        if Gpu::test_headless().is_none() {
            return;
        }
        for kind in [
            bench::BenchKind::Switches,
            bench::BenchKind::Sliders,
            bench::BenchKind::Segmented,
        ] {
            for dark in [false, true] {
                let theme = macos_kit::MacTheme::light().with_dark(dark);
                let diff = bench::compute_pixel_diff(kind, &theme, SegmentedStyle::Accent)
                    .unwrap_or_else(|e| panic!("pixel diff failed for {kind:?} dark={dark}: {e}"));
                eprintln!(
                    "[Phase A Diff] {kind:?} dark={dark}: MAE={:.2} LSB, <=8 LSB={:.1}%, >24 LSB={:.2}%, max={}",
                    diff.stats.mae_lsb,
                    diff.stats.within_8_pct,
                    diff.stats.hot_over_24_pct,
                    diff.stats.max_diff
                );
                assert!(
                    diff.stats.within_8_pct > 50.0,
                    "unexpectedly low alignment for {kind:?} dark={dark}: {:.1}%",
                    diff.stats.within_8_pct
                );
            }
        }
    }

    #[test]
    fn module5_eight_point_overlays_focus_dual_plane_and_layout_verification() {
        use macos_kit::overlay_host::SaveDialogPopupKind;
        use macos_kit::overlays::{POPOVER_SIDE_ARROW_MIN_HEIGHT_DIP, PopoverArrowAlignment, PopoverEdge};

        let find_el = |rt: &Runtime<StudioState>, key: &str| -> Option<[f32; 4]> {
            rt.elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some(key))
                .map(|e| e.rect)
        };
        let click_key = |rt: &mut Runtime<StudioState>, key: &str| {
            let r = find_el(rt, key).unwrap_or_else(|| panic!("expected keyed element '{key}'"));
            let (cx, cy) = (r[0] + r[2] * 0.5, r[1] + r[3] * 0.5);
            rt.pointer_move(cx, cy);
            rt.pointer_down(cx, cy);
            rt.pointer_up(cx, cy);
        };

        let mut st = StudioState::new();
        st.select_page(StudioPageId::Overlays);
        st.theme.language = MacLanguage::Zh;
        let mut rt = Runtime::new(st, studio_view, STUDIO_WINDOW_SIZE, Env::new(true, 1.5));
        rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);

        // Check 8: Clean topbar (zero duplicate EN button), scroll-under topbar blur penetration,
        // and native overlay scrollbar starting cleanly below the 46pt topbar.
        assert!(
            find_el(&rt, "tb-lang-toggle").is_none(),
            "duplicate EN/中文 button must be removed from topbar"
        );
        let topbar_r = find_el(&rt, "studio-topbar-glass").expect("floating topbar");
        let stage_r = find_el(&rt, "studio-stage").expect("stage viewport");
        let sb_r = find_el(&rt, "studio-stage-scroll-scrollbar").expect("overlay scrollbar");
        assert!((topbar_r[1]).abs() < 0.5 && (topbar_r[3] - STUDIO_TOPBAR_HEIGHT_DIP).abs() < 0.5);
        assert!(
            stage_r[1].abs() < 0.5 && stage_r[3] > 850.0,
            "stage must extend under topbar for blur penetration: {stage_r:?}"
        );
        let expected_sb_top =
            STUDIO_TOPBAR_HEIGHT_DIP + macos_kit::containers::scroll::OVERLAY_SCROLLBAR_END_MARGIN_DIP;
        assert!(
            (sb_r[1] - expected_sb_top).abs() < 1.0,
            "overlay scrollbar must start below 44pt topbar + 4pt end safety margin ({expected_sb_top}): {sb_r:?}"
        );

        // Check 1: 12-way Popover controls, side min-height guard (>= 88pt), and live anchored Popover.
        rt.update(|s, _| {
            s.overlay_popover_edge = PopoverEdge::Leading;
            s.overlay_popover_align = PopoverArrowAlignment::Start;
        });
        rt.frame(2.0 / 60.0);
        let inline_pop_r = find_el(&rt, "ov-inline-popover").expect("inline popover");
        assert!(
            inline_pop_r[3] >= POPOVER_SIDE_ARROW_MIN_HEIGHT_DIP - 0.5,
            "Left/Right popover must enforce >= 88pt min-height, got {inline_pop_r:?}"
        );
        click_key(&mut rt, "ov-trig-popover");
        rt.frame(3.0 / 60.0);
        assert_eq!(rt.state.active_overlay, OverlayKind::Popover);
        let trig_pop_r = find_el(&rt, "ov-trig-popover").expect("popover trigger");
        let live_pop_r = find_el(&rt, "ov-live-popover").expect("live popover");
        assert!(
            live_pop_r[1] >= trig_pop_r[1] + trig_pop_r[3],
            "live Popover must anchor cleanly below trigger: trig={trig_pop_r:?}, pop={live_pop_r:?}"
        );
        assert!(
            find_el(&rt, "ov-pop-dismiss").is_none(),
            "live Popover must not have old full-width blue close button"
        );
        // Press Escape -> dismisses live Popover via root `on_key_preview`.
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(4.0 / 60.0);
        assert_eq!(rt.state.active_overlay, OverlayKind::None);

        // Check 2: MacMenu cascading submenu, disabled item non-close, and popup/inline isolation.
        click_key(&mut rt, "ov-trig-menu");
        rt.frame(5.0 / 60.0);
        assert_eq!(rt.state.active_overlay, OverlayKind::Menu);
        assert!(find_el(&rt, "ov-popup-menu").is_some());
        // Clicking disabled Paste and Match Style MUST NOT close popup menu.
        click_key(&mut rt, "ov-popup-menu-item-paste-match-style");
        rt.frame(6.0 / 60.0);
        assert_eq!(
            rt.state.active_overlay,
            OverlayKind::Menu,
            "clicking disabled menu item must never close menu"
        );
        // Clicking Export Snapshot… parent opens cascading submenu WITHOUT closing parent menu.
        click_key(&mut rt, "ov-popup-menu-item-export-snapshot");
        rt.frame(7.0 / 60.0);
        assert_eq!(rt.state.active_overlay, OverlayKind::Menu);
        assert_eq!(
            rt.state.popup_menu.open_submenu_id.as_deref(),
            Some("export-snapshot")
        );
        assert!(
            find_el(&rt, "ov-popup-menu-submenu").is_some(),
            "cascading level-2 submenu must mount when parent is opened"
        );
        assert!(find_el(&rt, "ov-popup-menu-submenu-item-export-png-4x").is_some());
        assert!(find_el(&rt, "ov-popup-menu-submenu-item-export-svg").is_some());
        assert!(find_el(&rt, "ov-popup-menu-submenu-item-export-json").is_some());
        // Verify Escape closes layer-by-layer (submenu first, then popup menu).
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(8.0 / 60.0);
        assert!(rt.state.popup_menu.open_submenu_id.is_none());
        assert_eq!(rt.state.active_overlay, OverlayKind::Menu);
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(9.0 / 60.0);
        assert_eq!(rt.state.active_overlay, OverlayKind::None);
        // Inline menu stays permanently visible and toggles its own checked item independently.
        let popup_before = rt.state.popup_menu.is_checked("liquid-refraction");
        click_key(&mut rt, "ov-inline-menu-item-liquid-refraction");
        rt.frame(10.0 / 60.0);
        assert_ne!(
            rt.state.inline_menu.is_checked("liquid-refraction"),
            popup_before,
            "inline menu item must toggle its own isolated check state"
        );
        assert_eq!(
            rt.state.popup_menu.is_checked("liquid-refraction"),
            popup_before,
            "popup menu check state must stay isolated from inline menu"
        );
        assert!(
            find_el(&rt, "ov-inline-menu").is_some(),
            "inline menu must never disappear after clicking an item"
        );

        // Check 3 & 4: Modal SaveDialog real PopUpButtons floating in Plane B TopmostFloatingLayer
        // + real editable Save As / Tags MacTextFields + FocusManager Tab transfer + zero truncation.
        click_key(&mut rt, "ov-trig-save");
        rt.frame(11.0 / 60.0);
        assert_eq!(rt.state.active_overlay, OverlayKind::SaveDialog);
        assert!(rt.state.focus.is_focused("modal-save-dialog::filename"));
        let fn_rect = find_el(&rt, "modal-save-dialog::filename").expect("modal Save As field");
        assert!(
            fn_rect[2] >= 220.0,
            "Save As field must have ample width for Tahoe-27.tokens.json, got {fn_rect:?}"
        );
        // Cycle focus via real Tab -> moves exclusively to Tags field.
        rt.key(KeyEvent {
            key: Key::Tab,
            mods: Mods::default(),
        });
        rt.frame(12.0 / 60.0);
        assert!(!rt.state.modal_save_dialog.filename.focused);
        assert!(rt.state.modal_save_dialog.tags.focused);
        assert!(!rt.state.inline_save_dialog.tags.focused);
        // Open File Format PopUpButton inside modal SaveDialog -> mounts in TopmostFloatingLayer!
        click_key(&mut rt, "modal-save-dialog::format-popup");
        rt.frame(13.0 / 60.0);
        assert_eq!(
            rt.state.modal_save_dialog.open_popup,
            Some(SaveDialogPopupKind::FileFormat)
        );
        assert!(
            find_el(&rt, "macos-overlay-topmost-floating").is_some(),
            "modal SaveDialog PopUpButton menu must mount in Plane B TopmostFloatingLayer"
        );
        assert!(find_el(&rt, "modal-save-dialog::format-popup-menu").is_some());
        click_key(&mut rt, "popup-opt-1");
        rt.frame(14.0 / 60.0);
        assert_eq!(rt.state.modal_save_dialog.format_idx, 1);
        assert_eq!(rt.state.inline_save_dialog.format_idx, 0);
        assert!(rt.state.modal_save_dialog.open_popup.is_none());
        // Open Where PopUpButton inside modal SaveDialog -> selects Downloads independently.
        click_key(&mut rt, "modal-save-dialog::location-popup");
        rt.frame(15.0 / 60.0);
        assert!(find_el(&rt, "modal-save-dialog::location-popup-menu").is_some());
        click_key(&mut rt, "popup-opt-2");
        rt.frame(16.0 / 60.0);
        assert_eq!(rt.state.modal_save_dialog.location_idx, 2);
        assert_eq!(rt.state.inline_save_dialog.location_idx, 0);
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(17.0 / 60.0);
        assert_eq!(rt.state.active_overlay, OverlayKind::None);

        // Check 5: Tooltip (hover 650ms + click demo), physically isolated NotificationLane (top-right)
        // + SystemHudSlot (bottom-center) concurrency, and live MiniHud 2-line unclipped height.
        rt.update(|s, _| {
            s.tooltip_hovered = true;
            let _ = s.tooltip_pool.enter_target("ov-trig-tooltip", 1000);
            assert!(s.tooltip_pool.tick(1700).is_some());
        });
        rt.frame(16.0 / 60.0);
        assert!(rt.state.is_tooltip_visible());
        assert!(rt.state.active_overlay_count() >= 1);
        assert!(find_el(&rt, "ov-live-tooltip").is_some());
        rt.update(|s, _| {
            s.tooltip_hovered = false;
            s.tooltip_pool.leave_target(2000);
        });
        click_key(&mut rt, "ov-trig-notif");
        rt.frame(1.0 / 60.0);
        let notif_id = rt
            .state
            .notification_lane
            .instances()
            .last()
            .expect("live notification instance")
            .id;
        click_key(&mut rt, "ov-trig-hud");
        rt.frame(1.0 / 60.0);
        let hud_id = rt
            .state
            .system_hud_slot
            .active()
            .expect("live hud instance")
            .id;
        assert!(hud_id.raw() > notif_id.raw());
        // Advance both enter springs cleanly.
        for _ in 0..30 {
            rt.update(|s, tx| {
                s.poll(s.wall_clock_secs + 1.0 / 60.0, tx);
            });
            rt.frame(1.0 / 60.0);
        }
        let notif_key = notif_id.scoped_key("ov-live-notification");
        let hud_key = hud_id.scoped_key("ov-live-minihud");
        let hud_sub_key = format!("{hud_key}-subtitle");
        let notif_r = find_el(&rt, &notif_key).expect("live notification remains active alongside HUD");
        assert!(
            (notif_r[0] - (STUDIO_WINDOW_SIZE.0 - 344.0 - 16.0)).abs() < 1.5
                && (notif_r[1] - (STUDIO_TOPBAR_HEIGHT_DIP + 12.0)).abs() < 1.5
                && (notif_r[2] - 344.0).abs() < 1.0,
            "Notification must stay pinned to top-right when HUD triggers: {notif_r:?}"
        );
        let hud_r = find_el(&rt, &hud_key).expect("live minihud");
        let hud_sub = find_el(&rt, &hud_sub_key).expect("minihud line 2 subtitle");
        assert!(
            ((hud_r[0] + hud_r[2] * 0.5) - STUDIO_WINDOW_SIZE.0 * 0.5).abs() < 2.0
                && (STUDIO_WINDOW_SIZE.1 - (hud_r[1] + hud_r[3]) - 56.0).abs() < 2.0,
            "MiniHud must anchor bottom-center with 56pt bottom margin: {hud_r:?}"
        );
        assert!(
            hud_r[3] >= 64.0 && hud_sub[1] + hud_sub[3] <= hud_r[1] + hud_r[3] + 0.5,
            "MiniHud line 2 must sit unclipped inside HUD bounds: hud={hud_r:?}, sub={hud_sub:?}"
        );
        rt.update(|s, _| {
            s.notification_lane.clear_immediate();
            s.system_hud_slot.clear_immediate();
        });

        // Check 6: MacSheet strictly confined to Plane A (`y >= 46.0`) — traffic lights untouched!
        rt.update(|s, _| {
            s.overlay_sheet_motion.set_open(true, true);
            s.active_overlay = OverlayKind::Sheet;
        });
        rt.frame(19.0 / 60.0);
        let plane_a = find_el(&rt, "macos-overlay-content-modal").expect("Plane A ContentModalLayer");
        let tl_r = find_el(&rt, "studio-window-traffic-lights").expect("traffic lights");
        assert!(
            (plane_a[1] - STUDIO_TOPBAR_HEIGHT_DIP).abs() < 0.5
                && tl_r[1] + tl_r[3] < plane_a[1],
            "Plane A sheet scrim must stay strictly below traffic lights: plane_a={plane_a:?}, lights={tl_r:?}"
        );

        // Check 7: MacAlert HIG button order (`[ Cancel ]` LEFT, `[ Save ]` RIGHT), 64x64 icon, no black scrim.
        rt.update(|s, _| {
            s.overlay_alert_layout = AlertLayout::SideBySide;
            s.active_overlay = OverlayKind::Alert;
        });
        rt.frame(20.0 / 60.0);
        assert!(find_el(&rt, "studio-modal-alert-icon-badge").is_some());
        assert!(
            find_el(&rt, "mac-alert-overlay").is_none(),
            "Modal MacAlert must not cover screen in dark dim scrim"
        );
        let b_cancel = find_el(&rt, "studio-modal-alert-btn-0").expect("left cancel btn");
        let b_save = find_el(&rt, "studio-modal-alert-btn-1").expect("right save btn");
        assert!(
            b_cancel[0] < b_save[0],
            "Alert dual buttons must place Cancel left ({b_cancel:?}) and Save right ({b_save:?})"
        );
    }

    #[test]
    fn module5_render_visual_qa_suite_when_env_set() {
        let Ok(out_raw) = std::env::var("MACOS_KIT_STUDIO_QA_DIR") else {
            return;
        };
        let Some(gpu) = Gpu::test_headless() else {
            return;
        };
        use macos_kit::overlay_host::SaveDialogPopupKind;

        let out_dir = PathBuf::from(out_raw);
        let _ = std::fs::create_dir_all(&out_dir);
        let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
        let scale = 1.5_f32;
        let (w_dip, h_dip) = STUDIO_WINDOW_SIZE;
        let pw = (w_dip * scale).round() as u32;
        let ph = (h_dip * scale).round() as u32;

        type QaSetup = Box<dyn FnOnce(&mut Runtime<StudioState>)>;
        let mut capture = |name: &str, dark: bool, setup: QaSetup| {
            let mut st = StudioState::new();
            st.select_page(StudioPageId::Overlays);
            st.set_dark(dark);
            st.theme.language = MacLanguage::Zh;
            let mut rt = Runtime::new(st, studio_view, (w_dip, h_dip), Env::new(dark, scale));
            rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
            rt.frame(0.0);
            setup(&mut rt);
            rt.frame(0.5);
            rt.frame(1.0);
            let target = Offscreen::new(&gpu.device, pw, ph);
            renderer.render_runtime_to_offscreen(&gpu.device, &gpu.queue, &target, &mut rt);
            let rgba = target.read(&gpu.device);
            let file = File::create(out_dir.join(name)).expect("create qa png");
            let mut enc = png::Encoder::new(BufWriter::new(file), pw, ph);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut writer = enc.write_header().expect("png header");
            writer.write_image_data(&rgba).expect("png pixels");
        };

        capture("01_overlays_dark_clean.png", true, Box::new(|_| {}));
        capture("02_overlays_light_clean.png", false, Box::new(|_| {}));
        capture(
            "03_overlays_sheet_plane_a.png",
            true,
            Box::new(|rt| {
                rt.update(|s, _| {
                    s.overlay_sheet_motion.set_open(true, true);
                    s.active_overlay = OverlayKind::Sheet;
                });
            }),
        );
        capture(
            "04_overlays_menu_submenu.png",
            true,
            Box::new(|rt| {
                rt.update(|s, _| {
                    s.active_overlay = OverlayKind::Menu;
                    s.popup_menu.on_click_submenu_parent("export-snapshot");
                });
            }),
        );
        capture(
            "05_overlays_savedialog_popup.png",
            true,
            Box::new(|rt| {
                rt.update(|s, _| {
                    s.active_overlay = OverlayKind::SaveDialog;
                    let fn_id = s.modal_save_dialog.filename_id().as_str().to_owned();
                    s.set_widget_focus(Some(&fn_id));
                    s.modal_save_dialog.open_popup = Some(SaveDialogPopupKind::FileFormat);
                });
            }),
        );
        capture(
            "06_overlays_popover_anchored.png",
            true,
            Box::new(|rt| {
                rt.update(|s, _| {
                    s.active_overlay = OverlayKind::Popover;
                });
            }),
        );
        capture(
            "07_overlays_alert_icon_noscrim.png",
            true,
            Box::new(|rt| {
                rt.update(|s, _| {
                    s.overlay_alert_layout = AlertLayout::SideBySide;
                    s.active_overlay = OverlayKind::Alert;
                });
            }),
        );
        capture(
            "08_overlays_tooltip_notif_hud.png",
            true,
            Box::new(|rt| {
                rt.update(|s, _| {
                    s.tooltip_demo_open = true;
                    s.trigger_notification();
                    s.notification_lane.snap_all_active();
                    s.trigger_system_hud();
                    s.system_hud_slot.snap_active();
                });
            }),
        );
        capture(
            "09_overlays_minihud_and_scrolled.png",
            true,
            Box::new(|rt| {
                rt.update(|s, _| {
                    s.trigger_system_hud();
                    s.system_hud_slot.snap_active();
                    let fn_id = s.inline_save_dialog.filename_id().as_str().to_owned();
                    s.set_widget_focus(Some(&fn_id));
                });
                rt.frame(0.1);
                rt.pointer_move(720.0, 450.0);
                rt.wheel(720.0, 450.0, -760.0);
            }),
        );
        capture(
            "10_motion_lab_inspector_open.png",
            true,
            Box::new(|rt| {
                rt.update(|s, _| {
                    s.select_page(StudioPageId::MotionLab);
                    s.inspector_open = true;
                    s.inspector_user_override = Some(true);
                });
            }),
        );
    }

    #[test]
    fn optical_lab_live_edits_sync_into_theme_and_free_lens_jelly_settles_to_zero_idle() {
        use macos_kit::OpticalComponentKind;
        use shell_ui::optical_lab::ComponentTuningSpec;

        let mut st = StudioState::new();
        let default_sl = ComponentTuningSpec::official_preset(
            OpticalComponentKind::Slider,
            st.theme.control_size,
        );
        assert!(
            (st.theme
                .resolve_component_tuning(OpticalComponentKind::Slider)
                .optical
                .ior
                - default_sl.optical.ior)
                .abs()
                < 1e-6
        );

        st.select_lab_specimen(LabSpecimenKind::Slider);
        st.lab_spec.optical.ior = 1.94;
        st.sync_lab_spec_to_kit();
        assert!(
            (st.theme
                .resolve_component_tuning(OpticalComponentKind::Slider)
                .optical
                .ior
                - 1.94)
                .abs()
                < 1e-6
        );

        // Switching specimen preserves Slider edit in both per-specimen map & live theme registry.
        st.select_lab_specimen(LabSpecimenKind::FreeLens);
        assert!(
            (st.theme
                .resolve_component_tuning(OpticalComponentKind::Slider)
                .optical
                .ior
                - 1.94)
                .abs()
                < 1e-6
        );
        st.select_lab_specimen(LabSpecimenKind::Slider);
        assert!((st.lab_spec.optical.ior - 1.94).abs() < 1e-6);

        // Reset restores official default back into live theme.
        st.reset_lab_to_preset();
        assert!(
            (st.theme
                .resolve_component_tuning(OpticalComponentKind::Slider)
                .optical
                .ior
                - default_sl.optical.ior)
                .abs()
                < 1e-6
        );

        // FreeLens Auto Toss enters merge bridge, streams jelly waves, and settles to 0 idle redraws.
        st.select_lab_specimen(LabSpecimenKind::FreeLens);
        st.trigger_lab_auto_flick();
        let mut rt = Runtime::new(st, studio_view, (1280.0, 820.0), Env::new(true, 1.5));
        let mut peak_stretch = 1.0_f32;
        for step_idx in 1..=320 {
            let now = step_idx as f64 / 120.0;
            rt.update(|s, tx| {
                s.poll(now, tx);
                let [sx, sy, _, _] = s.lab_jelly.deform_uniform(false);
                peak_stretch = peak_stretch.max(sx.max(sy));
            });
        }
        assert!(
            peak_stretch > 1.05,
            "FreeLens toss should produce visible elastic jelly stretch (> 1.05), got {peak_stretch:.3}"
        );
        assert!(rt.state.lab_jelly.is_idle_settled());

        // Dimension A3: 120 subsequent idle polls produce ZERO active redraws.
        let mut idle_redraws = 0usize;
        for i in 1..=120 {
            let now = 3.0 + i as f64 / 60.0;
            rt.update(|s, tx| {
                if s.poll(now, tx) {
                    idle_redraws += 1;
                }
            });
        }
        assert_eq!(idle_redraws, 0);
    }

    #[test]
    fn optical_lab_autonomous_animation_without_mouse_movement_and_real_controls() {
        let find_el = |rt: &Runtime<StudioState>, key: &str| -> Option<[f32; 4]> {
            rt.elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some(key))
                .map(|e| e.rect)
        };
        let click_key = |rt: &mut Runtime<StudioState>, key: &str| {
            let r = find_el(rt, key).unwrap_or_else(|| panic!("expected keyed element '{key}'"));
            let (cx, cy) = (r[0] + r[2] * 0.5, r[1] + r[3] * 0.5);
            rt.pointer_move(cx, cy);
            rt.pointer_down(cx, cy);
            rt.pointer_up(cx, cy);
        };

        let mut st = StudioState::new();
        st.select_page(StudioPageId::MotionLab);
        st.window_width = 1280.0;
        let mut rt = Runtime::new(st, studio_view, (1280.0, 820.0), Env::new(true, 1.5));
        rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
        rt.poll = Some(on_poll_state);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        assert!(
            rt.wake_deadline().is_none(),
            "idle MotionLab must not keep a wakeup armed"
        );

        // 1. Real MacSwitch click triggers immediate toggle + autonomous spring & lens animation
        //    with ZERO subsequent mouse movement, then returns cleanly to 0 idle wakeups.
        assert!(rt.state.lab_switch_on);
        click_key(&mut rt, "lab-live-switch");
        rt.frame(1.0 / 60.0);
        assert!(
            !rt.state.lab_switch_on,
            "clicking real lab-live-switch must toggle On -> Off immediately"
        );
        assert!(
            rt.wake_deadline().is_some(),
            "Switch click animation must arm Rune wake_deadline automatically without mouse movement"
        );
        let pos_after_click = rt.state.lab_osc.pos_spring.value;
        // Advance frames with NO pointer events at all!
        let mut mid_pos = pos_after_click;
        for step in 0..90 {
            rt.frame(1.0 / 60.0);
            if step == 4 {
                mid_pos = rt.state.lab_osc.pos_spring.value;
            }
        }
        assert!(
            mid_pos < pos_after_click && mid_pos > 0.05,
            "Switch spring must advance autonomously mid-flight without mouse movement (start={pos_after_click:.3}, mid={mid_pos:.3})"
        );
        assert!(
            rt.state.lab_osc.is_idle_settled() && rt.wake_deadline().is_none(),
            "Switch click animation must settle cleanly back to 0 idle wakeups"
        );

        // 2. FreeLens Auto Toss + click-to-leap BOTH run autonomously without moving the mouse.
        click_key(&mut rt, "lab-spec-free-lens");
        rt.frame(1.0 / 60.0);
        assert!(
            (rt.state.lab_render_request().active_presence - 1.0).abs() < 1e-6,
            "FreeLens must keep active_presence == 1.0 even in Auto mode so glass lens stays visible"
        );
        click_key(&mut rt, "lab-auto-flick-btn");
        rt.frame(1.0 / 60.0);
        assert!(
            rt.wake_deadline().is_some(),
            "FreeLens Auto Toss must keep wake_deadline armed without mouse movement"
        );
        let mut peak_stretch = 1.0_f32;
        for _ in 0..220 {
            rt.frame(1.0 / 60.0);
            let [sx, sy, _, _] = rt.state.lab_jelly.deform_uniform(false);
            peak_stretch = peak_stretch.max(sx.max(sy));
        }
        assert!(
            peak_stretch > 1.04,
            "FreeLens Auto Toss must deform autonomously with zero mouse movement (peak={peak_stretch:.3})"
        );
        assert!(
            rt.state.lab_jelly.is_idle_settled() && rt.wake_deadline().is_none(),
            "FreeLens must settle back to 0 idle wakeups"
        );

        // Click-to-leap on non-center point of lab-1x-stage-canvas without dragging:
        let stage_r = find_el(&rt, "lab-1x-stage-canvas").expect("stage canvas");
        let click_x = stage_r[0] + stage_r[2] * 0.78;
        let click_y = stage_r[1] + stage_r[3] * 0.25;
        rt.pointer_move(click_x, click_y);
        rt.pointer_down(click_x, click_y);
        rt.pointer_up(click_x, click_y);
        rt.frame(1.0 / 60.0);
        assert!(
            rt.wake_deadline().is_some(),
            "FreeLens click-to-leap must arm autonomous animation wakeup without keeping mouse moving"
        );
        for _ in 0..200 {
            rt.frame(1.0 / 60.0);
        }
        let off = rt.state.lab_jelly.offset_dip();
        assert!(
            off[0] > 40.0 && off[1] < -40.0,
            "FreeLens must leap toward clicked quadrant autonomously, got offset={off:?}"
        );
        assert!(rt.state.lab_jelly.is_idle_settled() && rt.wake_deadline().is_none());

        // 3. New interactive SearchField, TextField, and FloatingBar Player specimens mount, hit-test,
        //    and animate playback autonomously without pointer input.
        click_key(&mut rt, "lab-spec-search-field");
        rt.frame(1.0 / 60.0);
        assert!(find_el(&rt, "lab-live-search").is_some());

        click_key(&mut rt, "lab-spec-text-field");
        rt.frame(1.0 / 60.0);
        assert!(find_el(&rt, "lab-live-textfield").is_some());

        click_key(&mut rt, "lab-spec-floating-bar");
        rt.frame(1.0 / 60.0);
        assert!(find_el(&rt, "lab-live-floating-bar").is_some());
        let p0 = rt.state.lab_player_progress;
        click_key(&mut rt, "lab-player-play");
        rt.frame(1.0 / 60.0);
        assert!(rt.state.lab_player_playing);
        assert!(rt.wake_deadline().is_some());
        for _ in 0..15 {
            rt.frame(1.0 / 60.0);
        }
        assert!(
            rt.state.lab_player_progress > p0 + 0.01,
            "Player scrubber must advance autonomously while playing (p0={p0:.3}, now={:.3})",
            rt.state.lab_player_progress
        );
    }

    #[test]
    fn module4_route_switch_atomic_zero_ms_resets_scroll_and_invalidates_backdrop() {
        let find_el = |rt: &Runtime<StudioState>, key: &str| -> Option<[f32; 4]> {
            rt.elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some(key))
                .map(|e| e.rect)
        };
        let click_key = |rt: &mut Runtime<StudioState>, key: &str| {
            let r = find_el(rt, key).unwrap_or_else(|| panic!("expected keyed element '{key}'"));
            let (cx, cy) = (r[0] + r[2] * 0.5, r[1] + r[3] * 0.5);
            rt.pointer_move(cx, cy);
            rt.pointer_down(cx, cy);
            rt.pointer_up(cx, cy);
        };

        let mut st = StudioState::new();
        st.active_page = StudioPageId::Foundations;
        let mut rt = Runtime::new(st, studio_view, STUDIO_WINDOW_SIZE, Env::new(true, 1.5));
        rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
        rt.poll = Some(on_poll_state);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        assert!(find_el(&rt, "stage-body-foundations").is_some());

        // Scroll Foundations down and open a transient overlay to prove both clear on switch.
        scroll_stage_runtime(&mut rt, 300.0);
        assert!(
            rt.state.stage_scroll.current_offset_y() > 100.0,
            "expected Foundations scroll offset > 100 DIP before switch, got {}",
            rt.state.stage_scroll.current_offset_y()
        );
        rt.update(|s, _| {
            s.trigger_notification();
            s.trigger_system_hud();
            s.set_widget_focus(Some("studio-sidebar-search"));
        });
        rt.frame(1.0 / 60.0);
        let prev_epoch = rt.state.backdrop_invalidation_epoch;

        // Click real left-sidebar navigation item `sb-page-overview` and advance 1 frame (Frame 1).
        click_key(&mut rt, "sb-page-overview");
        rt.frame(1.0 / 60.0);

        assert_eq!(rt.state.active_page, StudioPageId::Overview);
        assert!(
            find_el(&rt, "stage-body-overview").is_some(),
            "new page Overview must mount immediately on Frame 1"
        );
        assert!(
            find_el(&rt, "stage-body-foundations").is_none(),
            "old page Foundations must unmount atomically at 0 ms with ZERO cross-fade/exiting nodes"
        );
        assert_eq!(rt.state.active_overlay, OverlayKind::None);
        assert!(rt.state.notification_lane.is_empty());
        assert!(rt.state.system_hud_slot.is_empty());
        assert!(rt.state.focus.focused().is_none());
        assert!(
            rt.state.backdrop_invalidation_epoch > prev_epoch,
            "route switch must bump optical backdrop invalidation epoch ({} > {})",
            rt.state.backdrop_invalidation_epoch,
            prev_epoch
        );

        // Settle one frame -> scroll_y must be reset to 0.0 immediately.
        rt.frame(1.0 / 60.0);
        assert!(
            rt.state.stage_scroll.current_offset_y() <= 1.0,
            "route switch must immediately reset scroll_y to 0.0, got {}",
            rt.state.stage_scroll.current_offset_y()
        );
        // Let the left-sidebar active selection pill spring finish (~0.6s), then verify 0 idle wakeups.
        for _ in 0..45 {
            rt.frame(1.0 / 60.0);
        }
        assert!(
            rt.wake_deadline().is_none(),
            "settled page after route switch must emit 0 idle GPU wakeups"
        );
    }

    #[test]
    fn module1_1_sidebar_search_geometry_topbar_boundary_and_dual_escape() {
        let find_el = |rt: &Runtime<StudioState>, key: &str| -> Option<[f32; 4]> {
            rt.elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some(key))
                .map(|e| e.rect)
        };

        let mut st = StudioState::new();
        st.active_page = StudioPageId::Overview;
        let mut rt = Runtime::new(st, studio_view, STUDIO_WINDOW_SIZE, Env::new(true, 1.5));
        rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
        rt.poll = Some(on_poll_state);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);

        let sb = find_el(&rt, "studio-main-sidebar-panel").expect("full-height sidebar");
        let tl = find_el(&rt, "studio-window-traffic-lights").expect("sidebar traffic lights");
        let search = find_el(&rt, "studio-sidebar-search").expect("sidebar search field");
        let first_item = find_el(&rt, "sb-page-overview").expect("first sidebar nav item");
        let topbar = find_el(&rt, "studio-topbar-glass").expect("content topbar");
        let theme_btn = find_el(&rt, "tb-theme-toggle").expect("theme island button");
        let insp_btn = find_el(&rt, "tb-inspector-toggle").expect("inspector island button");

        assert!((sb[2] - STUDIO_SIDEBAR_WIDTH_DIP).abs() < 0.5, "sidebar width: {sb:?}");
        assert!(
            (tl[0] - 16.0).abs() < 0.6 && tl[1] > 0.0 && tl[1] + tl[3] < 44.0,
            "traffic lights must sit centered in 0..44 DIP at x=16: {tl:?}"
        );
        assert!(
            (search[0] - 12.0).abs() < 0.6
                && (search[1] - 48.0).abs() < 0.6
                && (search[2] - (STUDIO_SIDEBAR_WIDTH_DIP - 24.0)).abs() < 1.5
                && (search[3] - 28.0).abs() < 0.6,
            "sidebar SearchField must sit at [12, 48, sidebar_w-24, 28], got {search:?}"
        );
        assert!(
            (first_item[1] - (48.0 + 28.0 + 12.0)).abs() < 1.0,
            "pure 12 DIP gap between SearchField bottom (76) and first item (88), got {first_item:?}"
        );
        assert!(
            (topbar[0] - STUDIO_SIDEBAR_WIDTH_DIP).abs() < 0.6
                && (topbar[3] - STUDIO_TOPBAR_HEIGHT_DIP).abs() < 0.5,
            "topbar must start at x=sidebar_w so its bottom border never crosses sidebar: {topbar:?}"
        );
        assert!(
            (theme_btn[2] - 28.0).abs() < 0.6 && (insp_btn[2] - 28.0).abs() < 0.6,
            "topbar actions must be standalone 28x28 circular islands: theme={theme_btn:?}, insp={insp_btn:?}"
        );
        assert!(find_el(&rt, "studio-tb-theme-grp").is_none());
        assert!(find_el(&rt, "studio-tb-trailing-grp").is_none());

        // Dual-stage Escape in sidebar SearchField: 1st Escape clears text keeping focus; 2nd blurs!
        let (sx, sy) = (search[0] + search[2] * 0.5, search[1] + search[3] * 0.5);
        rt.pointer_move(sx, sy);
        rt.pointer_down(sx, sy);
        rt.pointer_up(sx, sy);
        rt.frame(1.0 / 60.0);
        rt.update(|s, _| s.search_edit.replace_text("Dock"));
        rt.frame(1.0 / 60.0);
        assert!(rt.state.focus.is_focused("studio-sidebar-search"));

        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1.0 / 60.0);
        assert!(
            rt.state.search_edit.text.is_empty(),
            "first Escape on non-empty SearchField must clear text"
        );
        assert!(
            rt.state.focus.is_focused("studio-sidebar-search"),
            "first Escape on non-empty SearchField must preserve focus"
        );

        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1.0 / 60.0);
        assert!(
            rt.state.focus.focused().is_none(),
            "second Escape on empty SearchField must blur focus"
        );
        // Allow the 120 ms focus-ring exit spring to settle, then verify strictly 0 idle wakeups.
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        assert!(
            rt.wake_deadline().is_none(),
            "blurring SearchField must leave 0 idle caret wakeups once focus-ring spring settles"
        );
    }

    #[test]
    fn module3_4_alert_trigger_frame0_visible_and_global_focus_manager_exclusivity() {
        let find_el = |rt: &Runtime<StudioState>, key: &str| -> Option<[f32; 4]> {
            rt.elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some(key))
                .map(|e| e.rect)
        };
        let click_key = |rt: &mut Runtime<StudioState>, key: &str| {
            let r = find_el(rt, key).unwrap_or_else(|| panic!("expected keyed element '{key}'"));
            let (cx, cy) = (r[0] + r[2] * 0.5, r[1] + r[3] * 0.5);
            rt.pointer_move(cx, cy);
            rt.pointer_down(cx, cy);
            rt.pointer_up(cx, cy);
        };

        // 1. Top trigger bar MacAlert click -> immediately mounted & centered on Frame 0 (`dt = 0.0`),
        //    56x56 app icon, 260 DIP width, body click does NOT dismiss, Cancel button DOES dismiss.
        let mut st = StudioState::new();
        st.active_page = StudioPageId::Overlays;
        let mut rt = Runtime::new(st, studio_view, STUDIO_WINDOW_SIZE, Env::new(true, 1.5));
        rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
        rt.poll = Some(on_poll_state);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);

        click_key(&mut rt, "ov-trig-alert");
        rt.frame(0.0);
        assert_eq!(rt.state.active_overlay, OverlayKind::Alert);
        // On exact Frame 0 (`dt = 0.0`), MacAlert mounts immediately at pre-composited `0.96x`
        // micro-scale (`260 * 0.96 = 249.6 DIP`) centered in the window (zero invisible fade!).
        let alert_f0 = find_el(&rt, "studio-modal-alert").expect("MacAlert mounted on Frame 0");
        assert!(
            (alert_f0[2] - 260.0 * 0.96).abs() < 2.0,
            "MacAlert Frame-0 width must reflect 0.96x reveal scale (~249.6 DIP), got {alert_f0:?}"
        );
        // Settle `110 ms` reveal spring -> exact `260 DIP` card width and `56×56 DIP` app icon!
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        let alert_r = find_el(&rt, "studio-modal-alert").expect("MacAlert settled");
        let icon_r = find_el(&rt, "studio-modal-alert-icon-badge").expect("MacAlert 56x56 icon");
        assert!(
            (alert_r[2] - 260.0).abs() < 0.6,
            "MacAlert settled width must be 260 DIP, got {alert_r:?}"
        );
        assert!(
            ((alert_r[0] + alert_r[2] * 0.5) - STUDIO_WINDOW_SIZE.0 * 0.5).abs() < 2.0
                && ((alert_r[1] + alert_r[3] * 0.5) - STUDIO_WINDOW_SIZE.1 * 0.5).abs() < 2.0,
            "MacAlert must be centered in window: {alert_r:?}"
        );
        assert!(
            (icon_r[2] - 56.0).abs() < 0.6 && (icon_r[3] - 56.0).abs() < 0.6,
            "MacAlert app icon must be 56x56 DIP, got {icon_r:?}"
        );
        // Clicking the alert card body (near icon/title) must NOT dismiss the modal alert.
        rt.pointer_move(alert_r[0] + alert_r[2] * 0.5, alert_r[1] + 40.0);
        rt.pointer_down(alert_r[0] + alert_r[2] * 0.5, alert_r[1] + 40.0);
        rt.pointer_up(alert_r[0] + alert_r[2] * 0.5, alert_r[1] + 40.0);
        rt.frame(1.0 / 60.0);
        assert_eq!(
            rt.state.active_overlay,
            OverlayKind::Alert,
            "clicking inside MacAlert body must not bubble to background dismiss"
        );
        click_key(&mut rt, "studio-modal-alert-btn-0");
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.active_overlay, OverlayKind::None);

        // 2. Global FocusManager exclusivity across Chrome & Containers lists + arrow navigation.
        click_key(&mut rt, "sb-page-containers");
        rt.frame(1.0 / 60.0);
        rt.frame(1.0 / 60.0);
        scroll_stage_runtime(&mut rt, 620.0);

        click_key(&mut rt, "macos-kit");
        rt.frame(1.0 / 60.0);
        assert!(rt.state.focus.is_focused("cont-outline"));
        assert!(!rt.state.focus.is_focused("cont-table"));
        assert!(!rt.state.focus.is_focused("cont-list"));
        assert!(!rt.state.is_any_text_field_focused());
        assert!(
            rt.wake_deadline().is_none(),
            "focused MacOutlineView must not trigger idle caret GPU redraws"
        );

        // Left collapses `macos-kit`, Right expands it again (main.rs never intercepts arrow keys).
        assert!(rt.state.container_outline_src_open);
        rt.key(KeyEvent {
            key: Key::Left,
            mods: Mods::default(),
        });
        rt.frame(1.0 / 60.0);
        assert!(!rt.state.container_outline_src_open);
        rt.key(KeyEvent {
            key: Key::Right,
            mods: Mods::default(),
        });
        rt.frame(1.0 / 60.0);
        assert!(rt.state.container_outline_src_open);

        // Clicking sidebar SearchField transfers focus exclusively out of `cont-outline`.
        click_key(&mut rt, "studio-sidebar-search");
        rt.frame(1.0 / 60.0);
        assert!(rt.state.focus.is_focused("studio-sidebar-search"));
        assert!(!rt.state.focus.is_focused("cont-outline"));
        assert!(rt.state.search_edit.focused);
    }

    #[test]
    fn module7_cli_parser_supports_deterministic_snap_automation_flags() {
        let argv: Vec<String> = [
            "--switch-from",
            "foundations",
            "--page",
            "overview",
            "--scroll-before",
            "260",
            "--scroll-y",
            "620",
            "--trigger-overlay",
            "alert",
            "--focus",
            "inp-text",
            "--caret-dt",
            "0.75",
            "--search-query",
            "Glass",
            "--chrome-tab",
            "2",
            "--lab-backdrop",
            "rainbow",
            "--click",
            "macos-kit",
            "--click",
            "outline-disc-macos-kit",
            "--press-key",
            "down",
            "--press-key",
            "left",
            "--at",
            "0.4",
            "--snap",
            "snap_test.png",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();

        let cfg = parse_cli_args(&argv).expect("parse automation flags");
        assert_eq!(cfg.switch_from, Some(StudioPageId::Foundations));
        assert_eq!(cfg.page, StudioPageId::Overview);
        assert_eq!(cfg.scroll_before_dip, Some(260.0));
        assert_eq!(cfg.scroll_y_dip, Some(620.0));
        assert_eq!(cfg.trigger_overlay.as_deref(), Some("alert"));
        assert_eq!(cfg.focus_widget.as_deref(), Some("inp-text"));
        assert_eq!(cfg.caret_dt_secs, Some(0.75));
        assert_eq!(cfg.search_query.as_deref(), Some("Glass"));
        assert_eq!(cfg.chrome_tab, Some(2));
        assert_eq!(cfg.lab_backdrop, Some(LabBackdropKind::DiagonalStripesRuler));
        assert_eq!(
            cfg.click_keys,
            vec!["macos-kit".to_owned(), "outline-disc-macos-kit".to_owned()]
        );
        assert_eq!(cfg.press_keys, vec!["down".to_owned(), "left".to_owned()]);

        let both_cfg = parse_cli_args(&[
            "--overlay".to_owned(),
            "notif+hud".to_owned(),
            "--trigger-overlay".to_owned(),
            "notif-then-hud".to_owned(),
        ])
        .expect("parse dual transient overlay flags");
        assert!(both_cfg.initial_notification && both_cfg.initial_hud);
        assert_eq!(both_cfg.trigger_overlay.as_deref(), Some("notif-then-hud"));
    }

    #[test]
    fn module1_notification_and_minihud_lanes_never_teleport_or_evict() {
        use macos_kit::overlay_host::{NOTIFICATION_LANE_HOST_KEY, SYSTEM_HUD_SLOT_HOST_KEY};

        let mut st = StudioState::new();
        st.active_page = StudioPageId::Overlays;
        st.theme.language = MacLanguage::Zh;
        let mut rt = Runtime::new(st, studio_view, STUDIO_WINDOW_SIZE, Env::new(true, 1.5));
        rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
        rt.poll = Some(on_poll_state);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);

        // Reproduce exact historical bug sequence: click Notification, then immediately click MiniHud.
        click_runtime_key(&mut rt, "ov-trig-notif").expect("click Notification");
        rt.frame(1.0 / 60.0);
        let n1_id = rt
            .state
            .notification_lane
            .instances()
            .first()
            .expect("notification spawned")
            .id;

        click_runtime_key(&mut rt, "ov-trig-hud").expect("click MiniHud");
        rt.frame(1.0 / 60.0);
        let h1_id = rt
            .state
            .system_hud_slot
            .active()
            .expect("hud spawned")
            .id;
        assert!(h1_id.raw() > n1_id.raw());

        let n1_key = n1_id.scoped_key("ov-live-notification");
        let h1_key = h1_id.scoped_key("ov-live-minihud");

        // Verify across t = 0..0.45s (including t = 0.05s) that both stay in separate physical lanes
        // with zero eviction and zero coordinate cross-talk.
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
            assert!(rt.presented(NOTIFICATION_LANE_HOST_KEY).is_some());
            assert!(rt.presented(SYSTEM_HUD_SLOT_HOST_KEY).is_some());
            let (nr, nop) = rt.presented(&n1_key).expect("notification stays mounted");
            let (hr, hop) = rt.presented(&h1_key).expect("hud stays mounted");
            assert!(nop >= 0.99 && hop >= 0.99);
            assert!(
                nr[0] >= STUDIO_WINDOW_SIZE.0 - 344.0 - 16.0 - 1.5
                    && (nr[1] - (STUDIO_TOPBAR_HEIGHT_DIP + 12.0)).abs() < 1.5,
                "Notification must stay locked at top-right: {nr:?}"
            );
            assert!(
                ((hr[0] + hr[2] * 0.5) - STUDIO_WINDOW_SIZE.0 * 0.5).abs() < 2.0
                    && hr[1] > STUDIO_WINDOW_SIZE.1 * 0.75,
                "MiniHud must stay locked at bottom-center: {hr:?}"
            );
        }

        // Now dismiss Notification while triggering a replacement HUD: dismissing Notification
        // MUST stay strictly at its frozen top-right rect until destroyed!
        rt.update(|s, _| {
            assert!(s.dismiss_notification(n1_id));
            let h2_id = s.trigger_system_hud();
            assert!(h2_id.raw() > h1_id.raw());
        });
        for _ in 0..40 {
            rt.frame(1.0 / 60.0);
            if let Some((nr, _)) = rt.presented(&n1_key) {
                assert!(
                    nr[0] >= STUDIO_WINDOW_SIZE.0 - 344.0 - 16.0 - 1.5
                        && (nr[1] - (STUDIO_TOPBAR_HEIGHT_DIP + 12.0)).abs() < 1.5,
                    "Dismissing Notification teleported away from top-right! rect={nr:?}"
                );
            }
        }
        assert!(rt.presented(&n1_key).is_none());
        assert!(rt.state.notification_lane.is_empty());
        assert!(rt.state.system_hud_slot.has_active());
    }

    #[test]
    fn module3_global_exclusive_focus_no_fake_showcase_and_handoff_to_popup_segmented_blank() {
        let mut st = StudioState::new();
        st.active_page = StudioPageId::Inputs;
        st.theme.language = MacLanguage::Zh;
        let mut rt = Runtime::new(st, studio_view, STUDIO_WINDOW_SIZE, Env::new(true, 1.5));
        rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
        rt.poll = Some(on_poll_state);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);

        let find_el = |rt: &Runtime<StudioState>, key: &str| -> Option<[f32; 4]> {
            rt.elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some(key))
                .map(|e| e.rect)
        };

        // 1. At rest on Inputs page: ZERO fake hardcoded focus on showcase cards
        //    (`Tahoe 2026 液态` / `Liquid Glass`) and ZERO active TextEdit carets.
        assert_eq!(rt.state.focus.focused(), None);
        assert_eq!(rt.state.focused_text_edit_count(), 0);
        assert!(!rt.state.demo_solid_edit.focused);
        assert!(!rt.state.demo_breath_edit.focused);
        assert!(!rt.state.combo_edit.focused);
        assert!(!rt.state.search_edit.focused);

        // 2. Click ComboBox text area (`inp-combo` left side) -> STRICTLY ONE focused control.
        let combo_r = find_el(&rt, "inp-combo").expect("inp-combo present");
        let (cx, cy) = (combo_r[0] + 40.0, combo_r[1] + combo_r[3] * 0.5);
        rt.pointer_move(cx, cy);
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.focus.is_focused("inp-combo"));
        assert!(rt.state.combo_edit.focused);
        assert_eq!(
            rt.state.focused_text_edit_count(),
            1,
            "strictly 1 TextEdit may be focused window-wide"
        );
        assert!(!rt.state.demo_solid_edit.focused);
        assert!(!rt.state.demo_breath_edit.focused);

        // 3. Click Sidebar SearchField -> focus transfers exclusively out of `inp-combo`.
        click_runtime_key(&mut rt, "studio-sidebar-search").expect("click sidebar search");
        rt.frame(1.0 / 60.0);
        assert!(rt.state.focus.is_focused("studio-sidebar-search"));
        assert!(rt.state.search_edit.focused);
        assert!(!rt.state.combo_edit.focused);
        assert_eq!(rt.state.focused_text_edit_count(), 1);

        // 4. Click `Tahoe 2026 液态` showcase card -> focus transfers exclusively to it.
        click_runtime_key(&mut rt, "inp-demo-focus-solid").expect("click demo solid");
        rt.frame(1.0 / 60.0);
        assert!(rt.state.focus.is_focused("inp-demo-focus-solid"));
        assert!(rt.state.demo_solid_edit.focused);
        assert!(!rt.state.search_edit.focused);
        assert!(!rt.state.demo_breath_edit.focused);
        assert_eq!(rt.state.focused_text_edit_count(), 1);

        // 5. Focus `inp-combo`, then click PopUpButton (`Matte Opaque`, `inp-popup`):
        //    `inp-combo` MUST lose focus immediately (zero simultaneous Input + Select highlight).
        rt.pointer_move(cx, cy);
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.focus.is_focused("inp-combo"));

        click_runtime_key(&mut rt, "inp-popup").expect("click Matte Opaque PopUpButton");
        rt.frame(1.0 / 60.0);
        assert!(rt.state.popup_open, "PopUpButton menu must open on click");
        assert_eq!(
            rt.state.focus.focused(),
            None,
            "clicking PopUpButton must immediately clear prior Input focus"
        );
        assert!(!rt.state.combo_edit.focused);
        assert_eq!(rt.state.focused_text_edit_count(), 0);
        // Dismiss popup menu cleanly via Escape before next step.
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1.0 / 60.0);
        assert!(!rt.state.popup_open);

        // 6. Focus `inp-text`, then click PullDownButton (`操作菜单`, `inp-pulldown`) -> blurs input.
        click_runtime_key(&mut rt, "inp-text").expect("focus inp-text");
        rt.frame(1.0 / 60.0);
        assert!(rt.state.focus.is_focused("inp-text"));
        assert_eq!(rt.state.focused_text_edit_count(), 1);

        click_runtime_key(&mut rt, "inp-pulldown").expect("click PullDownButton");
        rt.frame(1.0 / 60.0);
        assert!(rt.state.pulldown_open);
        assert_eq!(rt.state.focus.focused(), None);
        assert!(!rt.state.text_edit.focused);
        assert_eq!(rt.state.focused_text_edit_count(), 0);
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1.0 / 60.0);

        // 7. Focus `inp-text`, then click SegmentedControl (`inp-seg-select-segment-2`) -> blurs input.
        click_runtime_key(&mut rt, "inp-text").expect("focus inp-text");
        rt.frame(1.0 / 60.0);
        assert!(rt.state.focus.is_focused("inp-text"));

        click_runtime_key(&mut rt, "inp-seg-select-segment-2").expect("click SegmentedControl item");
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.seg_selected, 2);
        assert_eq!(rt.state.focus.focused(), None);
        assert!(!rt.state.text_edit.focused);
        assert_eq!(rt.state.focused_text_edit_count(), 0);

        // 8. Focus `inp-text`, then click blank canvas space -> blurs input immediately.
        click_runtime_key(&mut rt, "inp-text").expect("focus inp-text");
        rt.frame(1.0 / 60.0);
        assert!(rt.state.focus.is_focused("inp-text"));
        assert_eq!(rt.state.focused_text_edit_count(), 1);

        let header_r = find_el(&rt, "page-header-inputs").expect("inputs page header");
        let (bx, by) = (header_r[0] + header_r[2] * 0.65, header_r[1] + header_r[3] * 0.5);
        rt.pointer_move(bx, by);
        rt.pointer_down(bx, by);
        rt.pointer_up(bx, by);
        rt.frame(1.0 / 60.0);
        assert_eq!(
            rt.state.focus.focused(),
            None,
            "clicking blank stage canvas must blur focused input immediately"
        );
        assert!(!rt.state.text_edit.focused);
        assert_eq!(rt.state.focused_text_edit_count(), 0);
    }

    #[test]
    fn module3_cli_container_scroll_edge_and_scroll_target_automation() {
        let argv: Vec<String> = [
            "--page",
            "containers",
            "--lang",
            "zh",
            "--scroll-y",
            "2000",
            "--container-scroll-edge",
            "sharp",
            "--container-scroll-y",
            "440",
            "--scroll-target",
            "cont-scroll-viewport:440",
            "--click-xy",
            "640,80",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        let cfg = parse_cli_args(&argv).expect("parse Scene 2 CLI flags");
        assert_eq!(cfg.container_scroll_edge, Some(ScrollEdgeStyle::Hard));
        assert_eq!(cfg.container_scroll_y_dip, Some(440.0));
        assert_eq!(
            cfg.scroll_targets,
            vec![("cont-scroll-viewport".to_owned(), 440.0)]
        );
        assert_eq!(cfg.click_points, vec![(640.0, 80.0)]);

        let st = build_initial_state(&cfg);
        assert_eq!(st.container_scroll_edge, ScrollEdgeStyle::Hard);
        let mut rt = Runtime::new(st, studio_view, STUDIO_WINDOW_SIZE, Env::new(true, 1.5));
        rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
        rt.poll = Some(on_poll_state);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        scroll_stage_runtime(&mut rt, 2000.0);
        scroll_target_runtime(&mut rt, "cont-scroll-viewport", 440.0);
        assert_eq!(rt.state.container_scroll_edge, ScrollEdgeStyle::Hard);
        assert!(
            rt.state.container_scroll_state.current_offset_y() >= 435.0,
            "container scroll offset must reach 440 pt bottom, got {}",
            rt.state.container_scroll_state.current_offset_y()
        );
    }

    #[test]
    fn theme_toggle_button_monotonic_release_two_phase_swap_and_zero_idle_wake() {
        let mut st = StudioState::new();
        st.set_dark(true);
        let mut rt = Runtime::new(st, studio_view, STUDIO_WINDOW_SIZE, Env::new(true, 2.0));
        rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
        rt.poll = Some(on_poll_state);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);

        let info = |rt: &Runtime<StudioState>, key: &str| {
            rt.elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing element '{key}'"))
        };

        let dt = 0.0166_f64;
        for expected_dark_after in [false, true] {
            let rest = info(&rt, "tb-theme-toggle");
            assert!(
                (rest.rect[2] - 28.0).abs() < 0.1 && (rest.rect[3] - 28.0).abs() < 0.1,
                "tb-theme-toggle must stay locked at 28x28: {:?}",
                rest.rect
            );
            let (cx, cy) = (
                rest.rect[0] + rest.rect[2] * 0.5,
                rest.rect[1] + rest.rect[3] * 0.5,
            );

            // Press & hold 6 frames (~100ms) so press spring engages.
            rt.pointer_move(cx, cy);
            rt.pointer_down(cx, cy);
            for _ in 0..6 {
                rt.frame(dt);
            }
            let armed = info(&rt, "tb-theme-toggle");
            assert!(armed.press > 0.3, "expected engaged press > 0.3, got {}", armed.press);

            // Release -> toggles theme immediately and starts 80ms+80ms two-phase swap.
            rt.pointer_up(cx, cy);
            rt.frame(0.0);
            assert_eq!(rt.state.theme.dark, expected_dark_after);
            assert!(rt.state.theme_toggle_transition.is_active());
            // Phase 1 at t=0ms still renders OLD glyph in ORIGINAL polarity color!
            let s0 = rt
                .state
                .theme_toggle_transition
                .sample(rt.state.theme.dark);
            assert_eq!(s0.glyph_dark, !expected_dark_after);
            assert_eq!(s0.color_dark, !expected_dark_after);

            let mut prev_press = info(&rt, "tb-theme-toggle").press;
            let mut prev_scale = info(&rt, "tb-theme-toggle").scale;
            let mut saw_phase2 = false;
            let mut settled_ms: Option<f64> = None;

            for step in 1..=31 {
                rt.frame(dt);
                let elapsed_ms = step as f64 * dt * 1000.0;
                let frame = info(&rt, "tb-theme-toggle-frame");
                assert!(
                    (frame.rect[2] - 28.0).abs() < 0.05
                        && (frame.rect[3] - 28.0).abs() < 0.05
                        && (frame.rect[0] - rest.rect[0]).abs() < 0.05
                        && (frame.rect[1] - rest.rect[1]).abs() < 0.05,
                    "step={step}: locked 28x28 layout frame jittered: {:?} vs rest {:?}",
                    frame.rect,
                    rest.rect
                );
                let e = info(&rt, "tb-theme-toggle");
                let expected_side = 28.0 * e.scale;
                assert!(
                    (e.rect[2] - expected_side).abs() < 0.15
                        && (e.rect[3] - expected_side).abs() < 0.15,
                    "step={step}: scaled glass disc size {:?} diverged from 28*scale ({expected_side})",
                    e.rect
                );
                assert!(
                    e.press >= 0.0 && e.press <= prev_press + 1e-6,
                    "step={step} ({elapsed_ms:.1}ms): tb-theme-toggle press bounced ({prev_press} -> {})",
                    e.press
                );
                assert!(
                    e.scale <= 1.0 + 1e-6 && e.scale >= prev_scale - 1e-6,
                    "step={step} ({elapsed_ms:.1}ms): tb-theme-toggle scale overshot/regressed ({prev_scale} -> {})",
                    e.scale
                );
                if (95.0..=150.0).contains(&elapsed_ms) {
                    let s_mid = rt
                        .state
                        .theme_toggle_transition
                        .sample(rt.state.theme.dark);
                    assert_eq!(
                        s_mid.glyph_dark, expected_dark_after,
                        "Phase 2 ({elapsed_ms:.1}ms) must already have swapped to target glyph"
                    );
                    assert_eq!(
                        s_mid.color_dark, expected_dark_after,
                        "Phase 2 ({elapsed_ms:.1}ms) must use target polarity color"
                    );
                    saw_phase2 = true;
                }
                if elapsed_ms >= 165.0 {
                    assert!(
                        !rt.state.theme_toggle_transition.is_active(),
                        "2-phase swap must complete by 160ms (still active at {elapsed_ms:.1}ms)"
                    );
                }
                if elapsed_ms >= 182.0 {
                    assert!(
                        rt.wake_deadline().is_none(),
                        "after 180ms ({elapsed_ms:.1}ms), wake_deadline() must be None (0 idle GPU redraws)"
                    );
                }
                if e.press == 0.0
                    && (e.scale - 1.0).abs() < 1e-6
                    && !e.moving
                    && !rt.state.has_active_animations()
                    && rt.wake_deadline().is_none()
                    && settled_ms.is_none()
                {
                    settled_ms = Some(elapsed_ms);
                }
                prev_press = e.press;
                prev_scale = e.scale;
            }
            assert!(saw_phase2, "expected to observe Phase 2 between 95ms and 150ms");
            let ms = settled_ms.expect("tb-theme-toggle must settle within 500ms");
            assert!(
                ms <= 200.0,
                "tb-theme-toggle (dark->{expected_dark_after}) must reach exact rest within <= 200ms, got {ms:.1}ms"
            );
        }
    }

    #[test]
    fn theme_toggle_offscreen_timeline_capture_and_pixel_stability_qa() {
        let Some(gpu) = Gpu::test_headless() else {
            return;
        };
        let out_dir = std::env::var("MACOS_KIT_STUDIO_THEME_FRAME_QA_DIR")
            .ok()
            .map(PathBuf::from);
        if let Some(ref dir) = out_dir {
            let _ = std::fs::create_dir_all(dir);
        }

        let write_png = |path: &Path, w: u32, h: u32, rgba: &[u8]| {
            let file = File::create(path).expect("create timeline qa png");
            let mut enc = png::Encoder::new(BufWriter::new(file), w, h);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut writer = enc.write_header().expect("png header");
            writer.write_image_data(rgba).expect("png pixels");
        };

        let scale = 2.0_f32;
        let (w_dip, h_dip) = STUDIO_WINDOW_SIZE;
        let pw = (w_dip * scale).round() as u32;
        let ph = (h_dip * scale).round() as u32;
        let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
        let target = Offscreen::new(&gpu.device, pw, ph);

        let sample_ms: [u32; 6] = [0, 60, 120, 180, 240, 320];

        for (tag, start_dark) in [("dark_to_light", true), ("light_to_dark", false)] {
            let mut st = StudioState::new();
            st.set_dark(start_dark);
            st.theme.language = MacLanguage::Zh;
            let mut rt = Runtime::new(st, studio_view, (w_dip, h_dip), Env::new(start_dark, scale));
            rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
            rt.poll = Some(on_poll_state);
            rt.frame(0.0);
            rt.frame(1.0 / 60.0);

            let btn_rect = rt
                .elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some("tb-theme-toggle"))
                .map(|e| e.rect)
                .expect("tb-theme-toggle rect");
            let (cx, cy) = (
                btn_rect[0] + btn_rect[2] * 0.5,
                btn_rect[1] + btn_rect[3] * 0.5,
            );
            // Crop 44×44 DIP around the 28×28 button (8 DIP padding on all sides) -> 88×88 px @ 2x.
            let crop_x0 = ((btn_rect[0] - 8.0).max(0.0) * scale).round() as u32;
            let crop_y0 = ((btn_rect[1] - 8.0).max(0.0) * scale).round() as u32;
            let crop_w = (44.0 * scale).round() as u32;
            let crop_h = (44.0 * scale).round() as u32;

            // Press & hold 100ms, then release at t = 0ms.
            rt.pointer_move(cx, cy);
            rt.pointer_down(cx, cy);
            for _ in 0..5 {
                rt.frame(0.020);
            }
            rt.pointer_up(cx, cy);
            rt.frame(0.0);

            let mut crops: Vec<(u32, Vec<u8>)> = Vec::new();
            let mut current_ms = 0u32;

            for &t_ms in &sample_ms {
                while current_ms < t_ms {
                    let step_ms = (t_ms - current_ms).min(10);
                    rt.frame(step_ms as f64 / 1000.0);
                    current_ms += step_ms;
                }
                renderer.render_runtime_to_offscreen(&gpu.device, &gpu.queue, &target, &mut rt);
                let full_rgba = target.read(&gpu.device);

                let mut crop_rgba = vec![0u8; (crop_w * crop_h * 4) as usize];
                for y in 0..crop_h {
                    let src_y = (crop_y0 + y).min(ph - 1);
                    for x in 0..crop_w {
                        let src_x = (crop_x0 + x).min(pw - 1);
                        let si = ((src_y * pw + src_x) * 4) as usize;
                        let di = ((y * crop_w + x) * 4) as usize;
                        crop_rgba[di..di + 4].copy_from_slice(&full_rgba[si..si + 4]);
                    }
                }

                if let Some(ref dir) = out_dir {
                    write_png(
                        &dir.join(format!("{tag}_t{t_ms:03}ms_full.png")),
                        pw,
                        ph,
                        &full_rgba,
                    );
                    // 6× nearest-neighbor zoom crop for pixel-level inspection.
                    const ZOOM: u32 = 6;
                    let zw = crop_w * ZOOM;
                    let zh = crop_h * ZOOM;
                    let mut zoomed = vec![0u8; (zw * zh * 4) as usize];
                    for y in 0..zh {
                        let sy = y / ZOOM;
                        for x in 0..zw {
                            let sx = x / ZOOM;
                            let si = ((sy * crop_w + sx) * 4) as usize;
                            let di = ((y * zw + x) * 4) as usize;
                            zoomed[di..di + 4].copy_from_slice(&crop_rgba[si..si + 4]);
                        }
                    }
                    write_png(
                        &dir.join(format!("{tag}_t{t_ms:03}ms_zoom6x.png")),
                        zw,
                        zh,
                        &zoomed,
                    );
                }

                crops.push((t_ms, crop_rgba));
            }

            let crop_at = |ms: u32| -> &[u8] {
                crops
                    .iter()
                    .find(|(t, _)| *t == ms)
                    .map(|(_, buf)| buf.as_slice())
                    .expect("captured timestamp")
            };
            let max_diff = |a: &[u8], b: &[u8]| -> u8 {
                a.iter()
                    .zip(b.iter())
                    .map(|(&x, &y)| x.abs_diff(y))
                    .max()
                    .unwrap_or(0)
            };

            let c180 = crop_at(180);
            let c240 = crop_at(240);
            let c320 = crop_at(320);
            assert_eq!(
                max_diff(c180, c240),
                0,
                "{tag}: t=180ms vs t=240ms button crop must be pixel-identical (zero flicker/blur)"
            );
            assert_eq!(
                max_diff(c240, c320),
                0,
                "{tag}: t=240ms vs t=320ms button crop must be pixel-identical (zero idle drift)"
            );
        }
    }
}

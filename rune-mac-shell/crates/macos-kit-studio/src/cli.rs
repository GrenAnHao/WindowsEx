use std::path::PathBuf;

use macos_kit::controls::SegmentedStyle;
use macos_kit::tokens::glass::ScrollEdgeStyle;
use macos_kit::{ControlSize, MacLanguage};
use shell_ui::optical_lab::{
    LabBackdropKind, LabSpecimenKind, PopoverArrowAlign, PopoverArrowSide, ShaderDebugView,
};

use crate::STUDIO_WINDOW_SIZE;
use crate::state::{CompareMode, OverlayKind, StudioBackdrop, StudioPageId, StudioState};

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

fn parse_non_negative_f32(val: &str, flag: &str) -> Result<f32, String> {
    let parsed: f32 = val.parse().map_err(|_| format!("invalid {flag} '{val}'"))?;
    if !parsed.is_finite() || parsed < 0.0 {
        return Err(format!("invalid {flag} '{val}'"));
    }
    Ok(parsed)
}

fn parse_navigation_and_scroll_flag(
    arg: &str,
    args: &[String],
    i: &mut usize,
    cfg: &mut StudioCliConfig,
) -> Result<bool, String> {
    match arg {
        "--page" => {
            let val = next_arg_value(args, i, "--page")?;
            cfg.page =
                StudioPageId::from_slug(&val).ok_or_else(|| format!("unknown --page '{val}'"))?;
        }
        "--switch-from" => {
            let val = next_arg_value(args, i, "--switch-from")?;
            cfg.switch_from = Some(
                StudioPageId::from_slug(&val)
                    .ok_or_else(|| format!("unknown --switch-from '{val}'"))?,
            );
        }
        "--scroll-before" => {
            let val = next_arg_value(args, i, "--scroll-before")?;
            cfg.scroll_before_dip = Some(parse_non_negative_f32(&val, "--scroll-before")?);
        }
        "--scroll-y" => {
            let val = next_arg_value(args, i, "--scroll-y")?;
            cfg.scroll_y_dip = Some(parse_non_negative_f32(&val, "--scroll-y")?);
        }
        "--container-scroll-y" => {
            let val = next_arg_value(args, i, "--container-scroll-y")?;
            cfg.container_scroll_y_dip =
                Some(parse_non_negative_f32(&val, "--container-scroll-y")?);
        }
        "--container-scroll-edge" => {
            let val = next_arg_value(args, i, "--container-scroll-edge")?;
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
            let val = next_arg_value(args, i, "--scroll-target")?;
            let (key, y_raw) = val
                .rsplit_once(':')
                .ok_or_else(|| format!("invalid --scroll-target '{val}' (expected <key>:<y>)"))?;
            if key.trim().is_empty() {
                return Err(format!("invalid --scroll-target '{val}' (empty target key)"));
            }
            let parsed = parse_non_negative_f32(y_raw.trim(), "--scroll-target")?;
            cfg.scroll_targets.push((key.trim().to_owned(), parsed));
        }
        "--search-query" => {
            cfg.search_query = Some(next_arg_value(args, i, "--search-query")?);
        }
        "--chrome-tab" => {
            let val = next_arg_value(args, i, "--chrome-tab")?;
            let parsed: usize = val
                .parse()
                .map_err(|_| format!("invalid --chrome-tab '{val}' (expected 0..=3)"))?;
            if parsed > 3 {
                return Err(format!("invalid --chrome-tab '{val}' (expected 0..=3)"));
            }
            cfg.chrome_tab = Some(parsed);
        }
        _ => return Ok(false),
    }
    Ok(true)
}

fn parse_appearance_and_bench_flag(
    arg: &str,
    args: &[String],
    i: &mut usize,
    cfg: &mut StudioCliConfig,
) -> Result<bool, String> {
    match arg {
        "--compare" => {
            let val = next_arg_value(args, i, "--compare")?;
            cfg.compare_mode =
                CompareMode::from_slug(&val).ok_or_else(|| format!("unknown --compare '{val}'"))?;
        }
        "--onion" => {
            let val = next_arg_value(args, i, "--onion")?;
            let parsed: f32 = val.parse().map_err(|_| format!("invalid --onion '{val}'"))?;
            cfg.onion_opacity = parsed.clamp(0.0, 1.0);
        }
        "--bench" => {
            let val = next_arg_value(args, i, "--bench")?.to_ascii_lowercase();
            cfg.bench_idx = match val.as_str() {
                "switch" | "switches" | "toggles" | "0" => 0,
                "slider" | "sliders" | "1" => 1,
                "seg" | "segmented" | "2" => 2,
                _ => {
                    return Err(format!(
                        "unknown --bench '{val}' (expected switch|sliders|segmented)"
                    ));
                }
            };
        }
        "--seg-style" => {
            let val = next_arg_value(args, i, "--seg-style")?.to_ascii_lowercase();
            cfg.seg_style = match val.as_str() {
                "accent" | "blue" | "figma" => SegmentedStyle::Accent,
                "elevated" | "capsule" | "standard" => SegmentedStyle::Elevated,
                _ => return Err(format!("unknown --seg-style '{val}'")),
            };
        }
        "--theme" => {
            let val = next_arg_value(args, i, "--theme")?.to_ascii_lowercase();
            match val.as_str() {
                "dark" => cfg.dark = true,
                "light" => cfg.dark = false,
                _ => return Err(format!("unknown --theme '{val}' (expected dark|light)")),
            }
        }
        "--dark" => cfg.dark = true,
        "--light" => cfg.dark = false,
        "--hc" | "--high-contrast" => cfg.high_contrast = true,
        "--reduce-transparency" => cfg.reduce_transparency = true,
        "--reduce-motion" => cfg.reduce_motion = true,
        "--backdrop" => {
            let val = next_arg_value(args, i, "--backdrop")?;
            cfg.backdrop = StudioBackdrop::from_slug(&val)
                .ok_or_else(|| format!("unknown --backdrop '{val}'"))?;
        }
        "--window-size" => {
            let val = next_arg_value(args, i, "--window-size")?;
            cfg.window_size = parse_window_size_dim(&val)
                .ok_or_else(|| format!("invalid --window-size '{val}' (expected WxH)"))?;
        }
        "--size" => {
            let val = next_arg_value(args, i, "--size")?;
            if let Some(dim) = parse_window_size_dim(&val) {
                cfg.window_size = dim;
            } else {
                cfg.size =
                    parse_control_size_slug(&val).ok_or_else(|| format!("unknown --size '{val}'"))?;
            }
        }
        "--scale" => {
            let val = next_arg_value(args, i, "--scale")?;
            let parsed: f32 = val.parse().map_err(|_| format!("invalid --scale '{val}'"))?;
            if !parsed.is_finite() || parsed <= 0.0 {
                return Err(format!("invalid --scale '{val}'"));
            }
            cfg.dpi_scale = parsed.clamp(1.0, 3.0);
        }
        "--lang" => {
            let val = next_arg_value(args, i, "--lang")?.to_ascii_lowercase();
            match val.as_str() {
                "en" => cfg.lang = MacLanguage::En,
                "zh" => cfg.lang = MacLanguage::Zh,
                _ => return Err(format!("unknown --lang '{val}' (expected en|zh)")),
            }
        }
        "--no-inspector" => cfg.inspector_open = false,
        "--inspector" => cfg.inspector_open = true,
        _ => return Ok(false),
    }
    Ok(true)
}

fn parse_lab_flag(
    arg: &str,
    args: &[String],
    i: &mut usize,
    cfg: &mut StudioCliConfig,
) -> Result<bool, String> {
    match arg {
        "--lab-specimen" => {
            let val = next_arg_value(args, i, "--lab-specimen")?;
            cfg.lab_specimen = Some(
                LabSpecimenKind::from_slug(&val)
                    .ok_or_else(|| format!("unknown --lab-specimen '{val}'"))?,
            );
        }
        "--lab-backdrop" => {
            let val = next_arg_value(args, i, "--lab-backdrop")?;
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
            let val = next_arg_value(args, i, "--lab-lock")?.to_ascii_lowercase();
            cfg.lab_lock = Some(match val.as_str() {
                "auto" | "none" | "off" => None,
                "0.5" | "half" => Some(0.5),
                "1" | "1.0" | "full" => Some(1.0),
                _ => return Err(format!("unknown --lab-lock '{val}' (expected auto|0.5|1.0)")),
            });
        }
        "--lab-debug" => {
            let val = next_arg_value(args, i, "--lab-debug")?;
            cfg.lab_debug = Some(
                ShaderDebugView::from_slug(&val)
                    .ok_or_else(|| format!("unknown --lab-debug '{val}'"))?,
            );
        }
        "--lab-popover-side" => {
            let val = next_arg_value(args, i, "--lab-popover-side")?.to_ascii_lowercase();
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
            let val = next_arg_value(args, i, "--lab-popover-align")?.to_ascii_lowercase();
            cfg.lab_popover_align = Some(match val.as_str() {
                "start" | "s" => PopoverArrowAlign::Start,
                "center" | "mid" | "c" => PopoverArrowAlign::Center,
                "end" | "e" => PopoverArrowAlign::End,
                _ => return Err(format!("unknown --lab-popover-align '{val}'")),
            });
        }
        "--lab-autoflick" => cfg.lab_autoflick = true,
        _ => return Ok(false),
    }
    Ok(true)
}

fn parse_automation_and_snap_flag(
    arg: &str,
    args: &[String],
    i: &mut usize,
    cfg: &mut StudioCliConfig,
) -> Result<bool, String> {
    match arg {
        "--overlay" => {
            let val = next_arg_value(args, i, "--overlay")?;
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
            let val = next_arg_value(args, i, "--trigger-overlay")?;
            let norm = val.trim().to_ascii_lowercase().replace('_', "-");
            match norm.as_str() {
                "menu" | "popover" | "alert" | "save" | "save-dialog" | "sheet" | "tooltip"
                | "tip" | "notification" | "notif" | "hud" | "minihud" | "notif+hud"
                | "notification+hud" | "notif-hud" | "notif-then-hud" | "both" | "popup"
                | "save-popup" => {
                    cfg.trigger_overlay = Some(norm);
                }
                _ => return Err(format!("unknown --trigger-overlay '{val}'")),
            }
        }
        "--focus" => cfg.focus_widget = Some(next_arg_value(args, i, "--focus")?),
        "--caret-dt" => {
            let val = next_arg_value(args, i, "--caret-dt")?;
            cfg.caret_dt_secs = Some(parse_non_negative_f32(&val, "--caret-dt")?);
        }
        "--click" => cfg.click_keys.push(next_arg_value(args, i, "--click")?),
        "--click-xy" => {
            let val = next_arg_value(args, i, "--click-xy")?;
            let (xs, ys) = val
                .split_once(',')
                .ok_or_else(|| format!("invalid --click-xy '{val}' (expected <x>,<y>)"))?;
            let x: f32 = xs.trim().parse().map_err(|_| format!("invalid --click-xy '{val}'"))?;
            let y: f32 = ys.trim().parse().map_err(|_| format!("invalid --click-xy '{val}'"))?;
            if !x.is_finite() || !y.is_finite() {
                return Err(format!("invalid --click-xy '{val}'"));
            }
            cfg.click_points.push((x, y));
        }
        "--press-key" => cfg.press_keys.push(next_arg_value(args, i, "--press-key")?),
        "--time-scale" => {
            let val = next_arg_value(args, i, "--time-scale")?;
            let parsed: f32 = val.parse().map_err(|_| format!("invalid --time-scale '{val}'"))?;
            cfg.time_scale = Some(parsed.clamp(0.0, 4.0));
        }
        "--snap" => cfg.snap_path = Some(PathBuf::from(next_arg_value(args, i, "--snap")?)),
        "--at" => {
            let val = next_arg_value(args, i, "--at")?;
            let parsed: f64 = val.parse().map_err(|_| format!("invalid --at '{val}'"))?;
            if !parsed.is_finite() || parsed < 0.0 {
                return Err(format!("invalid --at '{val}'"));
            }
            cfg.at_secs = parsed;
        }
        _ => return Ok(false),
    }
    Ok(true)
}

/// Parses `macos-kit-studio` CLI arguments, forwarding unknown Rune tooling flags in `rune_args`.
pub fn parse_cli_args(args: &[String]) -> Result<StudioCliConfig, String> {
    let mut cfg = StudioCliConfig::default();
    let mut i = 0usize;
    while i < args.len() {
        let arg = &args[i];
        let handled = parse_navigation_and_scroll_flag(arg.as_str(), args, &mut i, &mut cfg)?
            || parse_appearance_and_bench_flag(arg.as_str(), args, &mut i, &mut cfg)?
            || parse_lab_flag(arg.as_str(), args, &mut i, &mut cfg)?
            || parse_automation_and_snap_flag(arg.as_str(), args, &mut i, &mut cfg)?;
        if !handled {
            cfg.rune_args.push(arg.clone());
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
